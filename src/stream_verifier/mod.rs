mod schedule;

use anyhow::{Result, ensure};
use regex::Regex;
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use std::collections::HashSet;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;
use tracing::{debug, info, warn};

use crate::geo_blocked::GeoBlockedManager;
use crate::health_cache::HealthCache;
use crate::models::Channel;

const DEFAULT_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub struct StreamVerifier {
    client: Client,
    max_workers: usize,
    max_verify_seconds: u64,
}

impl StreamVerifier {
    pub async fn new(max_workers: usize, max_verify_seconds: u64) -> Result<Self> {
        ensure!(max_workers > 0, "verification needs at least one worker");
        let client = Client::builder()
            .user_agent(DEFAULT_UA)
            .timeout(Duration::from_secs(6))
            .pool_max_idle_per_host(32)
            .pool_idle_timeout(Duration::from_secs(30))
            .tcp_keepalive(Duration::from_secs(30))
            .build()?;

        Ok(Self {
            client,
            max_workers,
            max_verify_seconds,
        })
    }

    pub async fn verify_all(
        &self,
        channels: Vec<Channel>,
        health_cache: Arc<HealthCache>,
        geo_manager: Arc<GeoBlockedManager>,
    ) -> Result<Vec<Channel>> {
        let total = channels.len();
        info!(
            "Starting verification of {} channels with {} workers",
            total, self.max_workers
        );

        // Previously published URLs are a scheduling hint, never a substitute for a fresh check.
        let previous: HashSet<String> = match tokio::fs::read_to_string("playlists/all.m3u").await {
            Ok(text) => text
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.starts_with('#'))
                .map(str::to_owned)
                .collect(),
            Err(e) => {
                info!("No previous playlist available for prioritization: {e}");
                HashSet::new()
            }
        };
        let mut schedule = schedule::Schedule::new(channels, &previous);
        let pb = indicatif::ProgressBar::new(total as u64);
        pb.set_style(indicatif::ProgressStyle::default_bar()
            .template("{spinner:.green} [{elapsed_precise}] [{bar:40.cyan/blue}] {pos}/{len} ({eta}) {msg}")
            .unwrap()
            .progress_chars("##-"));

        let mut verified = Vec::new();
        let mut checked = 0_usize;
        let mut jobs = JoinSet::new();
        let deadline = tokio::time::sleep(Duration::from_secs(self.max_verify_seconds));
        tokio::pin!(deadline);
        loop {
            while jobs.len() < self.max_workers {
                let Some((host, ch)) = schedule.next() else {
                    break;
                };
                let client = self.client.clone();
                let health_cache = health_cache.clone();
                let geo_manager = geo_manager.clone();
                jobs.spawn(async move {
                    (
                        host,
                        verify_channel(&client, ch, &health_cache, &geo_manager).await,
                    )
                });
            }
            tokio::select! {
                biased;
                _ = &mut deadline => {
                    warn!("Verification timed out after {} seconds", self.max_verify_seconds);
                    jobs.shutdown().await;
                    break;
                }
                joined = jobs.join_next() => {
                    let Some(joined) = joined else { break };
                    let (host, result) = joined?;
                    schedule.finished(host);
                    checked += 1;
                    if let Ok(Some(channel)) = result {
                        verified.push(channel);
                    }
                    if checked.is_multiple_of(50) || checked == total {
                        pb.set_position(checked as u64);
                        pb.set_message(format!("{} live", verified.len()));
                    }
                }
            }
        }
        info!(
            "Completed {checked}/{total} candidate checks; {} live",
            verified.len()
        );
        pb.finish_with_message(format!(
            "Verified: {} live / {checked} checked",
            verified.len()
        ));
        verified.sort_by_key(|ch| ch.name.to_lowercase());
        Ok(verified)
    }
}

async fn verify_channel(
    client: &Client,
    mut channel: Channel,
    health_cache: &HealthCache,
    geo_manager: &GeoBlockedManager,
) -> Result<Option<Channel>> {
    let start = Instant::now();
    let original_url = channel.stream_url.clone();

    // Follow redirects and get master playlist
    let origin = Url::parse(&original_url)?;
    let mut current_url = origin.clone();
    let mut segment = None;
    let mut max_height = 0;
    let mut audio_tracks = Vec::new();

    // Allow up to three master hops followed by the media playlist.
    for _ in 0..=3 {
        let req = stream_request(client, &channel, &origin, current_url);
        let resp = match tokio::time::timeout(Duration::from_millis(4500), req.send()).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                debug!("Request error for {}: {}", original_url, e);
                return Ok(None);
            }
            Err(_) => {
                debug!("Request timeout for {}", original_url);
                return Ok(None);
            }
        };

        let status = resp.status();
        let final_url = resp.url().clone();

        // Handle geo-blocked status codes
        if status == StatusCode::FORBIDDEN || status == StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS {
            // Don't mark as dead - preserve for geo-blocked playlists
            geo_manager.add_geo_blocked(&channel.country, original_url.clone());
            health_cache.mark_geo_blocked(&original_url);
            debug!("Geo-blocked (403/451): {}", original_url);
            return Ok(None);
        }

        if !status.is_success() {
            debug!("Non-success status {} for {}", status, original_url);
            return Ok(None);
        }

        let text = match tokio::time::timeout(
            Duration::from_secs(5),
            crate::m3u_parser::read_text(resp, 8 * 1024 * 1024),
        )
        .await
        {
            Ok(Ok(text)) => text,
            _ => return Ok(None),
        };
        let head = &text[..text.floor_char_boundary(text.len().min(300))];
        if !head.contains("#EXTM3U") {
            return Ok(None);
        }

        // Parse playlist for variants and audio tracks
        let (has_variant, best_variant, height, audio) = parse_master_playlist(&text, &final_url)?;
        max_height = max_height.max(height);
        if !audio.is_empty() {
            audio_tracks = audio;
        }

        if has_variant {
            current_url = Url::parse(&best_variant)?;
        } else {
            segment = first_media_segment(&text, &final_url);
            break;
        }
    }

    let Some(segment) = segment else {
        return Ok(None);
    };
    let req = stream_request(client, &channel, &origin, segment);
    let mut response = match tokio::time::timeout(Duration::from_secs(4), req.send()).await {
        Ok(Ok(r)) if r.status().is_success() => r,
        _ => return Ok(None),
    };
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if content_type.starts_with("text/html") || content_type.contains("mpegurl") {
        return Ok(None);
    }
    if !matches!(tokio::time::timeout(Duration::from_secs(2), response.chunk()).await,
        Ok(Ok(Some(bytes))) if !bytes.is_empty())
    {
        return Ok(None);
    }

    let latency_ms = start.elapsed().as_millis() as u64;
    let quality_tag = if max_height >= 1080 {
        "1080p"
    } else if max_height >= 720 {
        "720p"
    } else if max_height >= 480 {
        "480p"
    } else {
        ""
    }
    .to_string();

    channel.height = max_height;
    channel.quality_tag = quality_tag;
    channel.latency_ms = latency_ms;
    channel.is_master_m3u8 = true;
    channel.audio_tracks = audio_tracks;

    // Validate name
    if !valid_name(&channel.name) {
        channel.name = humanize_url(&channel.stream_url);
    }
    if !valid_name(&channel.name) {
        return Ok(None);
    }

    health_cache.mark_alive(&original_url);
    Ok(Some(channel))
}

fn stream_request(client: &Client, channel: &Channel, origin: &Url, target: Url) -> RequestBuilder {
    let same_origin = target.origin() == origin.origin();
    let mut request = client.get(target).header("Accept", "*/*");
    for (name, value) in &channel.extra_headers {
        if same_origin
            || !(name.eq_ignore_ascii_case("cookie") || name.eq_ignore_ascii_case("authorization"))
        {
            request = request.header(name, value);
        }
    }
    request
}

fn parse_master_playlist(
    text: &str,
    base_url: &reqwest::Url,
) -> Result<(bool, String, u32, Vec<crate::models::AudioTrack>)> {
    static RESOLUTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"RESOLUTION=\d+x(\d+)").unwrap());
    static BANDWIDTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"BANDWIDTH=(\d+)").unwrap());
    static MEDIA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"#EXT-X-MEDIA:TYPE=AUDIO[^\n]*").unwrap());
    static MEDIA_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"NAME="([^"]*)""#).unwrap());
    static MEDIA_LANG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"LANGUAGE="([^"]*)""#).unwrap());
    static MEDIA_URI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"URI="([^"]*)""#).unwrap());

    let mut best_variant = String::new();
    let mut best_bw = 0;
    let mut max_height = 0;
    let mut audio_tracks = Vec::new();

    // Parse audio tracks
    for caps in MEDIA.captures_iter(text) {
        let media_line = caps.get(0).map(|m| m.as_str()).unwrap_or("");
        let name = MEDIA_NAME
            .captures(media_line)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let language = MEDIA_LANG
            .captures(media_line)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let is_default = media_line.contains("DEFAULT=YES");
        let uri = MEDIA_URI
            .captures(media_line)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();

        if !uri.is_empty() {
            let resolved = base_url
                .join(&uri)
                .unwrap_or_else(|_| base_url.clone())
                .to_string();
            audio_tracks.push(crate::models::AudioTrack {
                name,
                language,
                is_default,
                uri: resolved,
            });
        }
    }

    // Parse video variants
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        if !line.starts_with("#EXT-X-STREAM-INF") {
            continue;
        }

        if let Some(caps) = RESOLUTION.captures(line)
            && let Ok(h) = caps[1].parse::<u32>()
        {
            max_height = max_height.max(h);
        }

        let mut bw = 0;
        if let Some(caps) = BANDWIDTH.captures(line) {
            bw = caps[1].parse().unwrap_or(0);
        }

        // Next line should be the variant URL
        if i + 1 < lines.len() && !lines[i + 1].starts_with('#') {
            let variant_url = lines[i + 1].trim();
            let resolved = base_url
                .join(variant_url)
                .unwrap_or_else(|_| base_url.clone())
                .to_string();
            if bw >= best_bw {
                best_bw = bw;
                best_variant = resolved;
            }
        }
    }

    Ok((
        !best_variant.is_empty(),
        best_variant,
        max_height,
        audio_tracks,
    ))
}

fn first_media_segment(text: &str, base: &Url) -> Option<Url> {
    // Media playlists can use signed, fragmented MP4, or extensionless segment URLs.
    // Preserve support for older TS lists without the HLS target-duration tag.
    let media_playlist = text
        .lines()
        .any(|line| line.trim_start().starts_with("#EXT-X-TARGETDURATION:"));
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| base.join(line).ok())
        .find(|url| {
            matches!(url.scheme(), "http" | "https")
                && (media_playlist || url.path().to_ascii_lowercase().ends_with(".ts"))
        })
}

fn valid_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let lower = name.to_lowercase();
    let low = lower.trim();
    if low.len() < 2 || low.len() > 80 {
        return false;
    }
    if low.contains(['<', '>', '{', '}', '\\']) || low.contains("//") {
        return false;
    }
    if low.starts_with("http:") || low.starts_with("https:") || low.starts_with("www.") {
        return false;
    }
    if low.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let re_hex = regex::Regex::new(r"^[a-f0-9]{12,}$").unwrap();
    let re_generic =
        regex::Regex::new(r"^(channel|stream|live|index|master|playlist|tracks)\s*\d*$").unwrap();
    !(re_hex.is_match(low) || re_generic.is_match(low))
}

fn humanize_url(url: &str) -> String {
    let Ok(parsed) = url::Url::parse(url) else {
        return String::new();
    };
    let parts: Vec<&str> = parsed.path().split('/').collect();

    let generic_parts = [
        "hls",
        "live",
        "stream",
        "streams",
        "index",
        "playlist",
        "master",
        "chunklist",
        "manifest",
        "tv",
        "iptv",
        "out",
        "v1",
        "v2",
        "v3",
        "cdn",
        "edge",
        "pub",
        "app",
        "smil",
        "ngrp",
        "amlst",
        "disk1",
        "liveevent",
        "bpk-tv",
        "tracks-v1a1",
    ];

    let re_hex = regex::Regex::new(r"^[a-f0-9]{12,}$").unwrap();

    for part in parts.iter().rev() {
        if part.is_empty() {
            continue;
        }
        let mut stem = *part;
        for ext in [".m3u8", ".m3u", ".mpd", ".ts", ".smil", ".sdp"] {
            if let Some(stripped) = stem.strip_suffix(ext) {
                stem = stripped;
                break;
            }
        }
        let low = stem.to_lowercase();
        if generic_parts.contains(&low.as_str()) || stem.len() < 2 || re_hex.is_match(&low) {
            continue;
        }
        let word = stem.replace(['_', '-'], " ").trim().to_string();
        if word.len() >= 2 {
            if word.len() <= 4 {
                return word.to_uppercase();
            }
            return title_case(&word);
        }
    }
    String::new()
}

fn title_case(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(first) => {
                    first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase()
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn reuses_the_media_playlist_and_requires_segment_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut paths = Vec::new();
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut lines = BufReader::new(&mut socket).lines();
                let request = lines.next_line().await.unwrap().unwrap();
                let path = request.split_whitespace().nth(1).unwrap();
                if path == "/done" {
                    break;
                }
                let mut referer = false;
                while let Some(line) = lines.next_line().await.unwrap() {
                    if line.is_empty() {
                        break;
                    }
                    referer |= line.eq_ignore_ascii_case("referer: https://station.test/player");
                }
                assert!(referer, "missing playback header on {path}");
                let body = match path {
                    "/master" => {
                        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=200,RESOLUTION=1280x720\nlive/media.m3u8\n"
                    }
                    "/live/media.m3u8" => {
                        "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXTINF:5,\nchunk.m4s?sig=AbC\n"
                    }
                    "/live/chunk.m4s?sig=AbC" => "media bytes",
                    "/empty" => "#EXTM3U\n#EXTINF:5,\nempty.ts\n",
                    "/empty.ts" => "",
                    _ => panic!("unexpected URL {path}"),
                };
                paths.push(path.to_owned());
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
            paths
        });
        let client = Client::new();
        let temp = tempfile::tempdir().unwrap();
        let health = HealthCache::new(temp.path().join("health.json").to_str().unwrap())
            .await
            .unwrap();
        let geo = GeoBlockedManager::new(temp.path().to_str().unwrap())
            .await
            .unwrap();
        let mut ch = Channel::new(
            format!("{base}/master"),
            "Station News".into(),
            String::new(),
        );
        ch.extra_headers
            .insert("Referer".into(), "https://station.test/player".into());
        let live = verify_channel(&client, ch.clone(), &health, &geo)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(live.stream_url, ch.stream_url);
        assert_eq!(live.height, 720);
        ch.stream_url = format!("{base}/empty");
        assert!(
            verify_channel(&client, ch, &health, &geo)
                .await
                .unwrap()
                .is_none()
        );
        let _ = client.get(format!("{base}/done")).send().await;
        assert_eq!(
            server.await.unwrap(),
            [
                "/master",
                "/live/media.m3u8",
                "/live/chunk.m4s?sig=AbC",
                "/empty",
                "/empty.ts"
            ]
        );
    }
}
