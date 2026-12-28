mod schedule;

use anyhow::{Result, ensure};
use regex::Regex;
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use tokio::task::JoinSet;
use tracing::{info, warn};

use crate::geo_blocked::GeoBlockedManager;
use crate::health_cache::HealthCache;
use crate::language_classifier::telugu_label;
use crate::m3u_parser::{humanize_url, valid_name};
use crate::models::{AudioTrack, Channel};

const DEFAULT_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub struct StreamVerifier {
    client: Client,
    max_workers: usize,
    max_verify_seconds: u64,
    previous_playlist: PathBuf,
}

impl StreamVerifier {
    pub async fn new(max_workers: usize, max_verify_seconds: u64) -> Result<Self> {
        ensure!(max_workers > 0, "verification needs at least one worker");
        ensure!(
            max_verify_seconds > 0,
            "verification needs at least one second"
        );
        let client = crate::http_client()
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
            previous_playlist: "playlists/all.m3u".into(),
        })
    }

    pub fn with_previous_playlist(mut self, path: PathBuf) -> Self {
        self.previous_playlist = path;
        self
    }

    pub async fn verify_all(
        &self,
        channels: Vec<Channel>,
        health_cache: Arc<HealthCache>,
        geo_manager: Arc<GeoBlockedManager>,
    ) -> Result<Vec<Channel>> {
        self.verify_measured(
            channels,
            health_cache,
            geo_manager,
            &mut Default::default(),
            &|_| {},
        )
        .await
    }

    pub(crate) async fn verify_measured(
        &self,
        channels: Vec<Channel>,
        health_cache: Arc<HealthCache>,
        geo_manager: Arc<GeoBlockedManager>,
        metrics: &mut crate::BuildMetrics,
        progress: &(impl Fn(&str) + Sync),
    ) -> Result<Vec<Channel>> {
        let total = channels.len();
        info!(
            "Starting verification of {} channels with {} workers",
            total, self.max_workers
        );

        // Previously published URLs are a scheduling hint, never a substitute for a fresh check.
        let mut previous: HashSet<String> =
            match tokio::fs::read_to_string(&self.previous_playlist).await {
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
        // Include backups and recently recovered stations, even after a run
        // from a region where some of them were unavailable.
        for ch in &channels {
            if !previous.contains(&ch.stream_url) && health_cache.recently_live(&ch.stream_url) {
                previous.insert(ch.stream_url.clone());
            }
        }
        let mut schedule = schedule::Schedule::new(channels, &previous);
        metrics.backup_candidates = schedule.backup_candidates;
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
        let mut workers = self.max_workers.min(128);
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tick.tick().await;
        let mut completed = 0usize;
        let mut throttles = 0usize;
        let mut seconds = 0;
        loop {
            while jobs.len() < workers {
                let Some((host, ch)) = schedule.next() else {
                    break;
                };
                let client = self.client.clone();
                let health_cache = health_cache.clone();
                let geo_manager = geo_manager.clone();
                jobs.spawn(async move {
                    let url = ch.stream_url.clone();
                    let was_offline = health_cache.was_offline(&url);
                    let result = verify_channel(&client, ch, &health_cache, &geo_manager).await;
                    if !matches!(result, Ok(Some(_))) {
                        health_cache.observe(&url, None);
                    }
                    (host, result, was_offline)
                });
            }
            metrics.peak_workers = metrics.peak_workers.max(jobs.len());
            tokio::select! {
                biased;
                _ = &mut deadline => {
                    warn!("Verification timed out after {} seconds", self.max_verify_seconds);
                    jobs.shutdown().await;
                    break;
                }
                at = tick.tick() => {
                    // Slow task wakeups indicate local CPU contention. Rate limits
                    // and a low memory watermark also reduce the next batch.
                    let overloaded = at.elapsed() > Duration::from_millis(150)
                        || (completed > 12 && throttles * 5 > completed)
                        || memory_pressure();
                    workers = if overloaded {
                        (workers * 3 / 4).max(8).min(self.max_workers)
                    } else {
                        (workers + workers / 3 + 1).min(self.max_workers)
                    };
                    completed = 0;
                    throttles = 0;
                    seconds += 1;
                    if seconds % 5 == 0 {
                        progress(&format!("Checked {checked}/{total} · {} live · {} active", verified.len(), jobs.len()));
                    }
                }
                joined = jobs.join_next() => {
                    let Some(joined) = joined else { break };
                    let (host, result, was_offline) = joined?;
                    let fast = matches!(&result, Ok(Some(ch)) if ch.latency_ms < 2500);
                    let status = result.as_ref().err()
                        .and_then(|e| e.downcast_ref::<reqwest::Error>())
                        .and_then(|e| e.status())
                        .map(|s| s.as_u16());
                    let throttled = matches!(status, Some(429 | 503));
                    metrics.throttled += usize::from(throttled);
                    metrics.missing += usize::from(matches!(status, Some(404 | 410)));
                    metrics.restricted += usize::from(matches!(status, Some(401 | 403 | 451)));
                    schedule.finished(host, fast, throttled);
                    completed += 1;
                    throttles += usize::from(throttled);
                    checked += 1;
                    if let Ok(Some(channel)) = result {
                        metrics.discovered_urls += usize::from(!was_offline && !previous.contains(&channel.stream_url));
                        metrics.recovered_urls += usize::from(was_offline);
                        metrics.repaired += usize::from(channel.station.prefer_low);
                        verified.push(channel);
                    }
                    if checked.is_multiple_of(50) || checked == total {
                        pb.set_position(checked as u64);
                        pb.set_message(format!("{} live", verified.len()));
                    }
                }
            }
        }
        metrics.checked = checked;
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

fn memory_pressure() -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if let Ok(info) = std::fs::read_to_string("/proc/meminfo") {
        return info
            .lines()
            .find_map(|line| line.strip_prefix("MemAvailable:"))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
            .is_some_and(|kb| kb < 192 * 1024);
    }
    false
}

async fn verify_channel(
    client: &Client,
    mut channel: Channel,
    health_cache: &HealthCache,
    geo_manager: &GeoBlockedManager,
) -> Result<Option<Channel>> {
    let start = Instant::now();
    let original_url = channel.stream_url.clone();
    let origin = Url::parse(&original_url)?;
    if expired(&origin, chrono::Utc::now().timestamp()) {
        return Ok(None);
    }
    let mut fallback = None;
    let entry = Variant {
        url: origin.clone(),
        tracks: Arc::default(),
        height: channel.height,
        bandwidth: 0,
    };
    let mut result = probe(client, &mut channel, &origin, entry, &mut fallback).await;
    // A broken highest rendition should not take a healthy lower stream
    // offline. Try at most one alternative and respect origin backpressure.
    let status = |result: &Result<bool>| {
        result
            .as_ref()
            .err()
            .and_then(|e| e.downcast_ref::<reqwest::Error>())
            .and_then(|e| e.status())
    };
    if !matches!(result, Ok(true))
        && let Some(low) = fallback
        && !matches!(
            status(&result),
            Some(
                StatusCode::TOO_MANY_REQUESTS
                    | StatusCode::SERVICE_UNAVAILABLE
                    | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS
            )
        )
    {
        channel.station.prefer_low = true;
        result = probe(client, &mut channel, &origin, low, &mut None).await;
    }
    if let Some(code) = status(&result) {
        if code == StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS {
            geo_manager.add_geo_blocked(&channel.country, original_url.clone());
            health_cache.mark_geo_blocked(&original_url);
        } else if matches!(code, StatusCode::NOT_FOUND | StatusCode::GONE)
            && result
                .as_ref()
                .err()
                .and_then(|e| e.downcast_ref::<reqwest::Error>())
                .and_then(|e| e.url())
                == Some(&origin)
        {
            health_cache.mark_dead(&original_url);
        }
    }
    if !result? {
        return Ok(None);
    }
    let latency_ms = start.elapsed().as_millis() as u64;
    channel.quality_tag = [2160, 1440, 1080, 720, 480]
        .into_iter()
        .find(|&h| channel.height >= h)
        .map_or_else(String::new, |h| format!("{h}p"));
    channel.latency_ms = latency_ms;
    channel.is_master_m3u8 = true;
    channel.verified_at = Some(chrono::Utc::now());
    if !valid_name(&channel.name) {
        channel.name = humanize_url(&channel.stream_url);
        if !valid_name(&channel.name) {
            return Ok(None);
        }
    }
    channel.health = Some(health_cache.observe(&original_url, Some(latency_ms)));
    Ok(Some(channel))
}

fn expired(url: &Url, now: i64) -> bool {
    url.query_pairs().any(|(key, value)| {
        let expires = match key.to_ascii_lowercase().as_str() {
            "exp" | "expires" | "expiry" => Some(value.as_ref()),
            "hdnts" | "hdnea" => value.split('~').find_map(|part| part.strip_prefix("exp=")),
            _ => None,
        };
        expires.is_some_and(|s| s.len() == 10 && s.parse::<i64>().is_ok_and(|expiry| expiry <= now))
    })
}

async fn manifest(
    client: &Client,
    channel: &Channel,
    origin: &Url,
    target: Url,
) -> Result<(Url, String)> {
    let request = stream_request(client, channel, origin, target);
    let response = tokio::time::timeout(Duration::from_millis(4500), request.send())
        .await??
        .error_for_status()?;
    let base = response.url().clone();
    let text = crate::m3u_parser::read_text(response, 8 * 1024 * 1024).await?;
    ensure!(
        text.trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with("#EXTM3U"),
        "Not an HLS playlist"
    );
    Ok((base, text))
}

async fn probe(
    client: &Client,
    channel: &mut Channel,
    origin: &Url,
    mut selected: Variant,
    fallback: &mut Option<Variant>,
) -> Result<bool> {
    // Allow up to three master hops followed by the media playlist.
    for _ in 0..=3 {
        let (base, text) = manifest(client, channel, origin, selected.url).await?;
        let (mut variants, audio) = parse_master_playlist(&text, &base);
        if let Some(mut high) = variants.pop() {
            // The dub might exist only on a different rendition. In that
            // case have the decoder check it before adding it to the catalog.
            channel.probe_telugu |= variants
                .iter()
                .any(|v| v.tracks.iter().any(|t| t.language == "Telugu"));
            if high.tracks.is_empty() {
                high.tracks.clone_from(&selected.tracks);
            }
            if fallback.is_none()
                && let Some(low) = variants.first()
                && low.url != high.url
            {
                let mut low = low.clone();
                if low.tracks.is_empty() {
                    low.tracks = selected.tracks;
                }
                *fallback = Some(low);
            }
            high.height = high.height.max(selected.height);
            selected = high;
        } else {
            channel.height = selected.height;
            if !media_available(client, channel, origin, &base, &text).await? {
                return Ok(false);
            }
            // Split HLS (e.g. PiShow and EKTV) can have a perfectly healthy
            // video playlist while the default audio stream is missing.
            let mut tracks = if selected.tracks.is_empty() {
                audio
            } else {
                Arc::unwrap_or_clone(selected.tracks)
            };
            let default = tracks
                .iter()
                .find(|t| t.is_default)
                .or_else(|| tracks.first());
            if let Some(track) = default.filter(|t| !t.uri.is_empty())
                && !audio_available(client, channel, origin, &track.uri).await?
            {
                return Ok(false);
            }
            // Do not advertise a broken Telugu alternative just because the
            // English default works. A missing alternative needn't remove TV
            // from the primary-language list.
            if let Some(track) = tracks
                .iter()
                .find(|t| t.language == "Telugu" && !t.uri.is_empty())
                && default.is_none_or(|d| d.uri != track.uri)
                && !audio_available(client, channel, origin, &track.uri)
                    .await
                    .unwrap_or(false)
            {
                tracks.retain(|t| t.language != "Telugu" || t.uri.is_empty());
            }
            channel.audio_tracks = tracks;
            return Ok(true);
        }
    }
    Ok(false)
}

async fn audio_available(
    client: &Client,
    channel: &Channel,
    origin: &Url,
    uri: &str,
) -> Result<bool> {
    let (base, text) = manifest(client, channel, origin, Url::parse(uri)?).await?;
    media_available(client, channel, origin, &base, &text).await
}

async fn media_available(
    client: &Client,
    channel: &Channel,
    origin: &Url,
    base: &Url,
    text: &str,
) -> Result<bool> {
    let Some(segment) = first_media_segment(text, base) else {
        return Ok(false);
    };
    if let Some(map) = text
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("#EXT-X-MAP:"))
    {
        let Some(uri) = MEDIA_URI.captures(map) else {
            return Ok(false);
        };
        if !sample(client, channel, origin, base.join(&uri[1])?).await? {
            return Ok(false);
        }
    }
    sample(client, channel, origin, segment).await
}

async fn sample(client: &Client, channel: &Channel, origin: &Url, url: Url) -> Result<bool> {
    let req = stream_request(client, channel, origin, url);
    let mut response = match tokio::time::timeout(Duration::from_secs(4), req.send()).await {
        Ok(Ok(r)) => r.error_for_status()?,
        _ => return Ok(false),
    };
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if content_type.starts_with("text/")
        || content_type.starts_with("image/")
        || content_type.contains("mpegurl")
        || content_type.contains("json")
        || content_type.contains("xml")
    {
        return Ok(false);
    }
    // Require at least one TS packet's worth of bytes, including across
    // partial reads. Some CDNs return an error page with a binary MIME type.
    let mut prefix = Vec::with_capacity(188);
    let read = async {
        while prefix.len() < 188 {
            let Some(bytes) = response.chunk().await? else {
                return Ok(false);
            };
            prefix.extend_from_slice(&bytes[..bytes.len().min(188 - prefix.len())]);
        }
        let bytes = prefix.trim_ascii_start();
        Ok(!bytes.starts_with(b"#EXTM3U") && !matches!(bytes.first(), Some(b'<' | b'{')))
    };
    tokio::time::timeout(Duration::from_secs(2), read).await?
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

#[derive(Clone)]
pub struct Variant {
    pub bandwidth: u64,
    pub url: Url,
    height: u32,
    pub tracks: Arc<Vec<AudioTrack>>,
}

/// Return only complete, independent HLS audio groups in bitrate order.
/// Leave in-band audio, alternate camera angles and subtitle groups to
/// the player's original master so that no associated tracks are lost.
pub async fn split_audio_variants(response: reqwest::Response) -> Result<Vec<Variant>> {
    let response = response.error_for_status()?;
    let base = response.url().clone();
    let text = crate::m3u_parser::read_text(response, 256 * 1024).await?;
    split_audio(&text, &base)
}

fn split_audio(text: &str, base: &Url) -> Result<Vec<Variant>> {
    ensure!(
        text.trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with("#EXTM3U")
            && ![
                "#EXT-X-SESSION-KEY:",
                "#EXT-X-KEY:",
                "#EXT-X-DEFINE:",
                "SUBTITLES=",
                "VIDEO="
            ]
            .iter()
            .any(|tag| text.contains(tag)),
        "Use the original master"
    );
    // Never downgrade an HTTPS master. A cleartext master may only pair
    // renditions from its own origin, without credentials or redirects.
    let allowed = |url: &Url| {
        url.username().is_empty()
            && url.password().is_none()
            && match base.scheme() {
                "https" => url.scheme() == "https",
                "http" => url.origin() == base.origin(),
                _ => false,
            }
    };
    Ok(parse_master_playlist(text, base)
        .0
        .into_iter()
        .filter(|v| {
            v.bandwidth > 0
                && allowed(&v.url)
                && v.tracks.len() >= 2
                && v.tracks
                    .iter()
                    .all(|track| Url::parse(&track.uri).is_ok_and(|u| allowed(&u)))
        })
        .collect())
}

static MEDIA_URI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"URI="([^"]*)""#).unwrap());

fn parse_master_playlist(text: &str, base_url: &reqwest::Url) -> (Vec<Variant>, Vec<AudioTrack>) {
    static RESOLUTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"RESOLUTION=\d+x(\d+)").unwrap());
    static BANDWIDTH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"BANDWIDTH=(\d+)").unwrap());
    static AUDIO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:^|,)\s*TYPE=AUDIO(?:,|$)").unwrap());
    static MEDIA_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"NAME="([^"]*)""#).unwrap());
    static MEDIA_LANG: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?:^|,)\s*LANGUAGE="([^"]*)""#).unwrap());
    static GROUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"GROUP-ID="([^"]+)""#).unwrap());
    static AUDIO_GROUP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"[:,]\s*AUDIO="([^"]+)""#).unwrap());

    let mut variants = Vec::new();
    let mut audio_tracks = Vec::new();
    let mut groups: HashMap<String, Arc<Vec<AudioTrack>>> = HashMap::new();

    // Parse audio tracks
    for media_line in text
        .lines()
        .filter_map(|line| line.strip_prefix("#EXT-X-MEDIA:"))
    {
        if !AUDIO.is_match(media_line) {
            continue;
        }
        let name = MEDIA_NAME
            .captures(media_line)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let mut language = MEDIA_LANG
            .captures(media_line)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let code = language.trim().to_ascii_lowercase();
        if telugu_label(&code)
            || (matches!(code.as_str(), "" | "und" | "unknown") && telugu_label(&name))
        {
            language = "Telugu".into();
        }
        let is_default = media_line.contains("DEFAULT=YES");
        let uri = MEDIA_URI
            .captures(media_line)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let target = (!uri.is_empty())
            .then(|| base_url.join(&uri).ok())
            .flatten();
        if !uri.is_empty()
            && !target
                .as_ref()
                .is_some_and(|u| matches!(u.scheme(), "http" | "https"))
        {
            continue;
        }
        // In-band tracks have no separate URI.
        if !uri.is_empty() || !language.is_empty() || !name.is_empty() {
            let track = AudioTrack {
                name,
                language,
                is_default,
                uri: target.map(String::from).unwrap_or_default(),
            };
            if let Some(group) = GROUP.captures(media_line) {
                Arc::make_mut(groups.entry(group[1].to_owned()).or_default()).push(track.clone());
            }
            audio_tracks.push(track);
        }
    }

    // Parse video variants
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        if !line.starts_with("#EXT-X-STREAM-INF") {
            continue;
        }

        let height = RESOLUTION
            .captures(line)
            .and_then(|c| c[1].parse().ok())
            .unwrap_or(0);

        let mut bw = 0;
        if let Some(caps) = BANDWIDTH.captures(line) {
            bw = caps[1].parse().unwrap_or(0);
        }

        // Next line should be the variant URL
        if i + 1 < lines.len() && !lines[i + 1].starts_with('#') {
            let variant_url = lines[i + 1].trim();
            if !variant_url.is_empty()
                && let Ok(url) = base_url.join(variant_url)
                && matches!(url.scheme(), "http" | "https")
            {
                let tracks = AUDIO_GROUP
                    .captures(line)
                    .and_then(|c| groups.get(&c[1]).cloned())
                    .unwrap_or_default();
                variants.push(Variant {
                    bandwidth: bw,
                    url,
                    height,
                    tracks,
                });
            }
        }
    }

    variants.sort_by_key(|v| (v.bandwidth, v.height));
    (variants, audio_tracks)
}

fn first_media_segment(text: &str, base: &Url) -> Option<Url> {
    // Media playlists can use signed, fragmented MP4, or extensionless segment URLs.
    // Preserve support for older TS lists without the HLS target-duration tag.
    let media_playlist = text
        .lines()
        .any(|line| line.trim_start().starts_with("#EXT-X-TARGETDURATION:"));
    text.lines()
        .rev()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| base.join(line).ok())
        .find(|url| {
            matches!(url.scheme(), "http" | "https")
                && (media_playlist || url.path().to_ascii_lowercase().ends_with(".ts"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[test]
    fn split_audio_keeps_quality_and_audio_groups_together() {
        let base = Url::parse("https://example.test/live/master.m3u8").unwrap();
        let master = r#"#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="main",LANGUAGE="en",URI="en.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="main",LANGUAGE="te",URI="/te.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="other",LANGUAGE="hi",URI="hi.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=54000,AUDIO="main"
hd.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=16000,AUDIO="other"
other.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=12000,AUDIO="main"
sd.m3u8
"#;
        let variants = split_audio(master, &base).unwrap();
        assert_eq!(variants.len(), 2);
        assert_eq!(variants[0].url.path(), "/live/sd.m3u8");
        assert_eq!(variants[1].tracks.len(), 2);
        assert_eq!(variants[1].tracks[1].uri, "https://example.test/te.m3u8");
        for uri in ["http://other.test/te.m3u8", "file:///tmp/te.m3u8", ""] {
            assert!(
                split_audio(&master.replace("/te.m3u8", uri), &base)
                    .unwrap()
                    .is_empty()
            );
        }
        let subtitles = master.replace("BANDWIDTH=", "SUBTITLES=\"cc\",BANDWIDTH=");
        assert!(split_audio(&subtitles, &base).is_err());
    }

    #[test]
    fn cleartext_pairing_is_limited_to_the_original_origin() {
        let base = Url::parse("http://example.test:8096/live/index.m3u8").unwrap();
        let master = r#"#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac",LANGUAGE="eng",URI="tracks-a1/mono.m3u8"
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID="aac",LANGUAGE="tel",URI="tracks-a4/mono.m3u8"
#EXT-X-STREAM-INF:BANDWIDTH=2900000,AUDIO="aac"
tracks-v1a1/mono.m3u8
"#;
        let variants = split_audio(master, &base).unwrap();
        assert_eq!(variants.len(), 1);
        assert_eq!(variants[0].tracks[1].language, "Telugu");
        for path in ["tracks-v1a1", "tracks-a4"] {
            for target in [
                "//other.test:8096",
                "//example.test:8097",
                "//user@example.test:8096",
                "https://example.test:8096",
                "file:///tmp",
            ] {
                assert!(
                    split_audio(&master.replace(path, target), &base)
                        .unwrap()
                        .is_empty()
                );
            }
        }
        assert!(split_audio(&format!("{master}#EXT-X-KEY:METHOD=AES-128"), &base).is_err());
    }

    #[test]
    fn expired_signed_entry_urls_do_not_pass_on_cached_media() {
        let now = 1_800_000_000;
        for (query, stale) in [
            ("hdnts=st=1700000000~exp=1799999999~acl=/*", true),
            ("hdnea=exp%3D1799999999%7Eacl%3D%2F*", true),
            ("Expires=1800000001", false),
            ("exp=600", false),
            ("channel=1700000000", false),
        ] {
            let url = Url::parse(&format!("https://cdn.test/live?{query}")).unwrap();
            assert_eq!(expired(&url, now), stale);
        }
    }

    #[tokio::test]
    async fn rescues_broken_rendition_and_counts_access_denials_separately() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let packet = "G".repeat(188);
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut socket)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let (status, body) = match line.split_whitespace().nth(1).unwrap() {
                    "/master" => (
                        "200 OK",
                        "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=20,RESOLUTION=1920x1080\nhi\n#EXT-X-STREAM-INF:BANDWIDTH=10,RESOLUTION=640x360\nlo\n",
                    ),
                    "/hi" => ("404 Not Found", ""),
                    "/lo" => ("200 OK", "#EXTM3U\n#EXTINF:1,\nold.ts\n#EXTINF:1,\nnew.ts"),
                    "/new.ts" => ("200 OK", packet.as_str()),
                    "/denied" => ("403 Forbidden", ""),
                    _ => panic!("unexpected request"),
                };
                socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        let tmp = tempfile::tempdir().unwrap();
        let health = Arc::new(HealthCache::new(tmp.path().join("cache")).await.unwrap());
        let geo = Arc::new(GeoBlockedManager::new(tmp.path()).await.unwrap());
        let mut metrics = crate::BuildMetrics::default();
        let routes = ["master", "denied"]
            .map(|path| Channel::new(format!("{base}/{path}"), "Example".into(), String::new()));
        health.mark_alive(&routes[0].stream_url);
        health.observe(&routes[0].stream_url, None);
        let verified = StreamVerifier::new(2, 5)
            .await
            .unwrap()
            .with_previous_playlist(tmp.path().join("before"))
            .verify_measured(routes.into(), health, geo.clone(), &mut metrics, &|_| {})
            .await
            .unwrap();
        assert_eq!(verified.len(), 1);
        assert_eq!(verified[0].height, 360);
        assert_eq!(
            (metrics.recovered_urls, metrics.repaired, metrics.restricted),
            (1, 1, 1)
        );
        assert!(geo.playlists().is_empty());
        server.abort();
    }

    #[tokio::test]
    async fn reuses_the_media_playlist_and_requires_segment_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut paths = Vec::new();
            let packet = "G".repeat(188);
            let error = "<html>expired</html>".repeat(15);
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
                        "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"main\",URI=\"unused.m3u8\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"main\",DEFAULT=YES,URI=\"audio.m3u8\"\n#EXT-X-STREAM-INF:BANDWIDTH=200,RESOLUTION=1280x720,AUDIO=\"main\"\nlive/media.m3u8\n"
                    }
                    "/live/media.m3u8" => {
                        "#EXTM3U\n#EXT-X-TARGETDURATION:5\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:5,\nchunk.m4s?sig=AbC\n"
                    }
                    "/audio.m3u8" => "#EXTM3U\n#EXTINF:5,\naudio.ts\n",
                    "/live/chunk.m4s?sig=AbC" | "/live/init.mp4" | "/audio.ts" => packet.as_str(),
                    "/broken-audio" => {
                        "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"bad\",DEFAULT=YES,URI=\"empty\"\n#EXT-X-STREAM-INF:BANDWIDTH=200,AUDIO=\"bad\"\nlive/media.m3u8\n"
                    }
                    "/broken-dub" => {
                        "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",LANGUAGE=\"eng\",DEFAULT=YES\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"తెలుగు\",URI=\"empty\"\n#EXT-X-STREAM-INF:BANDWIDTH=200,AUDIO=\"a\"\nlive/media.m3u8\n"
                    }
                    "/broken-map" => "#EXTM3U\n#EXT-X-MAP:URI=\"html\"\n#EXTINF:5,\nvideo.ts\n",
                    "/html" => error.as_str(),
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
        ch.stream_url = format!("{base}/broken-dub");
        let live = verify_channel(&client, ch.clone(), &health, &geo)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(live.audio_tracks.len(), 1);
        assert_eq!(live.audio_tracks[0].language, "eng");
        for path in ["broken-audio", "broken-map"] {
            ch.stream_url = format!("{base}/{path}");
            assert!(
                verify_channel(&client, ch.clone(), &health, &geo)
                    .await
                    .unwrap()
                    .is_none()
            );
        }
        let _ = client.get(format!("{base}/done")).send().await;
        assert_eq!(
            server.await.unwrap(),
            [
                "/master",
                "/live/media.m3u8",
                "/live/init.mp4",
                "/live/chunk.m4s?sig=AbC",
                "/audio.m3u8",
                "/audio.ts",
                "/broken-dub",
                "/live/media.m3u8",
                "/live/init.mp4",
                "/live/chunk.m4s?sig=AbC",
                "/empty",
                "/empty.ts",
                "/broken-audio",
                "/live/media.m3u8",
                "/live/init.mp4",
                "/live/chunk.m4s?sig=AbC",
                "/empty",
                "/empty.ts",
                "/broken-map",
                "/html",
            ]
        );
    }
}
