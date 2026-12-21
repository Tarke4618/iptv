mod discovery;
mod feed_cache;

pub use discovery::SourceInventory;

use anyhow::{Result, ensure};
use reqwest::{Client, Response, Url};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::LazyLock;
use tracing::{info, warn};

use crate::config::{Config, ExternalSource};
use crate::language_classifier::LanguageClassifier;
use crate::models::Channel;

const DEFAULT_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub(crate) async fn read_text(mut response: Response, limit: usize) -> Result<String> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            chunk.len() <= limit - bytes.len(),
            "source exceeds {limit} bytes"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub struct M3UParser {
    config: Config,
    client: Client,
    directory_cache: PathBuf,
    write_cache: bool,
    feed_cache: Option<PathBuf>,
    hits: std::sync::atomic::AtomicUsize,
}

impl M3UParser {
    pub fn new(config: Config) -> Self {
        let client = crate::http_client()
            .user_agent(DEFAULT_UA)
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("Failed to create HTTP client");

        Self {
            config,
            client,
            directory_cache: PathBuf::from("cache/source_directories"),
            write_cache: true,
            feed_cache: None,
            hits: Default::default(),
        }
    }

    pub fn with_directory_cache(mut self, path: PathBuf, write: bool) -> Self {
        self.directory_cache = path;
        self.write_cache = write;
        self
    }

    pub async fn parse_source(
        &self,
        source: &ExternalSource,
        lang_classifier: &LanguageClassifier,
    ) -> Result<Vec<Channel>> {
        let mut channels = self.fetch_feed(source, lang_classifier).await?;
        // Apply language filtering after loading the cached entries. A user can
        // change their filters without re-fetching the source.
        if !source.telugu_only && !source.always_keep {
            self.filter_languages(&mut channels);
        }
        info!("Parsed {} channels from {}", channels.len(), source.name);
        Ok(channels)
    }

    fn filter_languages(&self, channels: &mut Vec<Channel>) {
        if self.config.only_matching_external_languages {
            let allowed_langs: Vec<_> = self
                .config
                .languages
                .iter()
                .map(|l| l.to_lowercase())
                .collect();
            channels.retain(|ch| {
                let lang_blob =
                    format!("{} {} {}", ch.language, ch.category, ch.name).to_lowercase();
                allowed_langs.is_empty() || allowed_langs.iter().any(|l| lang_blob.contains(l))
            });
        }
    }

    async fn parse_response(
        &self,
        source: &ExternalSource,
        lang_classifier: &LanguageClassifier,
        resp: Response,
    ) -> Result<Vec<Channel>> {
        if !resp.status().is_success() {
            warn!(
                "Failed to fetch M3U source '{}': {}",
                source.name,
                resp.status()
            );
            return Ok(Vec::new());
        }

        let base = resp.url().clone();
        let body = read_text(resp, 32 * 1024 * 1024).await?;
        let skip = self.config.skip_raw_ip_streams;
        let source = source.clone();
        let mut channels =
            tokio::task::spawn_blocking(move || parse_m3u_text(&body, &base, &source, skip))
                .await??;
        for ch in &mut channels {
            lang_classifier.classify_channel(ch);
        }

        Ok(channels)
    }
}

pub(crate) fn parse_m3u_text(
    text: &str,
    base: &Url,
    source: &ExternalSource,
    skip_raw_ip: bool,
) -> Result<Vec<Channel>> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    ensure!(
        text.starts_with('#')
            && !text
                .lines()
                .any(|line| line.starts_with("#EXT-X-TARGETDURATION:")
                    || line.starts_with("#EXT-X-STREAM-INF:")),
        "expected an M3U channel list, not a webpage or HLS playback manifest"
    );
    let mut channels = Vec::new();
    let mut current: Option<Channel> = None;
    let mut current_headers = HashMap::new();

    let re_extinf_id = regex::Regex::new(r#"(?i)tvg-id="([^"]*)""#).unwrap();
    let re_extinf_name = regex::Regex::new(r#"(?i)tvg-name="([^"]*)""#).unwrap();
    let re_number = regex::Regex::new(r#"(?i)tvg-chno="(\d+)""#).unwrap();
    let re_extinf_logo = regex::Regex::new(r#"(?i)tvg-logo="([^"]*)""#).unwrap();
    let re_extinf_lang = regex::Regex::new(r#"(?i)tvg-language="([^"]*)""#).unwrap();
    let re_extinf_cntry = regex::Regex::new(r#"(?i)tvg-country="([^"]*)""#).unwrap();
    let re_extinf_grp = regex::Regex::new(r#"(?i)group-title="([^"]*)""#).unwrap();
    let re_extinf_ua = regex::Regex::new(r#"(?i)user-agent="([^"]*)""#).unwrap();
    let re_extinf_ref = regex::Regex::new(r#"(?i)referer="([^"]*)""#).unwrap();
    let re_bracket = regex::Regex::new(r"\[[^\]]*\]|\([^\)]*\)").unwrap();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        if line.starts_with("#EXTINF:") {
            current_headers.clear();

            let tvg_id = re_extinf_id
                .captures(line)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().trim().to_string())
                .unwrap_or_default();
            let logo = re_extinf_logo
                .captures(line)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().trim().to_string())
                .unwrap_or_default();
            let language = re_extinf_lang
                .captures(line)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| source.default_language.clone());
            let mut country = re_extinf_cntry
                .captures(line)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| source.default_country.clone());
            let group = re_extinf_grp
                .captures(line)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().trim().to_string())
                .unwrap_or_default();

            if let Some(m) = re_extinf_ua.captures(line).and_then(|c| c.get(1)) {
                current_headers.insert("User-Agent".to_string(), m.as_str().trim().to_string());
            }
            if let Some(m) = re_extinf_ref.captures(line).and_then(|c| c.get(1)) {
                current_headers.insert("Referer".to_string(), m.as_str().trim().to_string());
            }

            // The first comma outside a quoted attribute separates the title.
            let mut quoted = false;
            let title = line
                .split_once(|c| {
                    if c == '"' {
                        quoted = !quoted;
                    }
                    c == ',' && !quoted
                })
                .map_or("", |(_, title)| title.trim());
            // LG India and YuppTV prefix the display name with a channel
            // number. Keep real station names like "10 TV" and "99TV".
            let title = if let Some((number, name)) = title.split_once(' ')
                && !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
                && ((source.name == "APSATTV LG Channels India" && number.len() == 3)
                    || re_number.captures(line).is_some_and(|c| {
                        &c[1] == number
                            && re_extinf_name.captures(line).is_some_and(|n| &n[1] == name)
                    })) {
                name
            } else {
                title
            };
            // M3U.cl repeats a few channels across regions and marks the
            // actual country in the title, e.g. "Rewind ✪ | CL".
            let title = if base.host_str() == Some("www.m3u.cl")
                && let Some((station, region)) = title.rsplit_once(" | ")
                && region.len() == 2
                && region.bytes().all(|c| c.is_ascii_uppercase())
            {
                country = region.into();
                station.trim_end_matches('✪').trim_end()
            } else {
                title
            };
            let mut clean_title = clean_text(&re_bracket.replace_all(title, ""));
            if !valid_name(&clean_title)
                && let Some(name) = re_extinf_name.captures(line).and_then(|caps| caps.get(1))
            {
                clean_title = clean_text(name.as_str());
            }

            current = Some(Channel {
                station: Default::default(),
                stream_url: String::new(),
                name: clean_title,
                tvg_id,
                logo,
                country,
                language,
                category: group,
                extra_headers: current_headers.clone(),
                source_name: source.name.clone(),
                is_external: true,
                is_fast: source.is_fast,
                explicit_telugu: source.telugu_only,
                probe_telugu: false,
                height: 0,
                quality_tag: String::new(),
                latency_ms: 0,
                health: None,
                watch_url: String::new(),
                is_master_m3u8: true,
                audio_tracks: Vec::new(),
                logo_url: None,
                group: None,
                is_drm: None,
                channel_number: None,
                epg_id: None,
                categories: None,
                quality: None,
                last_updated: None,
                verified_at: None,
                verification_error: None,
            });
        } else if let Some(opt) = line.strip_prefix("#EXTVLCOPT:") {
            if let Some((key, value)) = opt.split_once('=') {
                match key.trim().to_ascii_lowercase().as_str() {
                    "http-user-agent" => {
                        current_headers.insert("User-Agent".into(), value.trim().into());
                    }
                    "http-referrer" | "http-referer" => {
                        current_headers.insert("Referer".into(), value.trim().into());
                    }
                    "http-origin" => {
                        current_headers.insert("Origin".into(), value.trim().into());
                    }
                    "http-cookie" => {
                        current_headers.insert("Cookie".into(), value.trim().into());
                    }
                    _ => {}
                }
            }
        } else if let Some(group) = line.strip_prefix("#EXTGRP:")
            && let Some(ch) = current.as_mut()
            && ch.category.is_empty()
        {
            ch.category = group.trim().to_string();
        } else if line.starts_with("#EXTHTTP:") && current.is_some() {
            let json_str = line.strip_prefix("#EXTHTTP:").unwrap().trim();
            if let Ok(map) = serde_json::from_str::<HashMap<String, String>>(json_str) {
                for (k, v) in map {
                    match k.to_lowercase().as_str() {
                        "user-agent" => current_headers.insert("User-Agent".to_string(), v),
                        "referer" | "referrer" => current_headers.insert("Referer".to_string(), v),
                        "origin" => current_headers.insert("Origin".into(), v),
                        "cookie" => current_headers.insert("Cookie".into(), v),
                        _ => None,
                    };
                }
            }
        } else if !line.starts_with('#') && current.is_some() {
            // This is a stream URL
            let (clean_url, pipe_headers) = split_pipe_headers(line);
            let mut merged_headers = current_headers.clone();
            for (k, v) in pipe_headers {
                merged_headers.insert(k, v);
            }

            if !clean_url.is_empty()
                && let Ok(url) = base.join(&clean_url)
                && is_usable_hls_url(url.as_str(), skip_raw_ip)
            {
                let mut ch = current.take().unwrap();
                ch.stream_url = url.into();
                if let Some(ua) = merged_headers.get_mut("User-Agent")
                    && let Some(value) = ua.strip_prefix("#EXTVLCOPT:http-user-agent=")
                {
                    *ua = value.trim().to_owned();
                }
                ch.extra_headers = merged_headers;

                // Validate name
                if !valid_name(&ch.name) {
                    ch.name = humanize_url(&ch.stream_url);
                }

                if valid_name(&ch.name) {
                    channels.push(ch);
                }
            }

            current = None;
            current_headers.clear();
        }
    }

    Ok(channels)
}

fn split_pipe_headers(raw: &str) -> (String, HashMap<String, String>) {
    let mut headers = HashMap::new();
    if let Some(idx) = raw.find('|') {
        let base = raw[..idx].trim().to_string();
        let pipe_part = &raw[idx + 1..];
        for pair in pipe_part.split(['&', '|']) {
            if let Some(eq_idx) = pair.find('=') {
                let key = pair[..eq_idx].trim().to_lowercase();
                let mut val = pair[eq_idx + 1..].trim().to_string();
                // URL decode
                val = urlencoding::decode(&val.clone())
                    .unwrap_or_else(|_| val.into())
                    .into_owned();
                val = val.trim_matches(|c| c == '"' || c == '\'').to_string();
                if val.is_empty() {
                    continue;
                }
                match key.as_str() {
                    "user-agent" | "http-user-agent" => {
                        headers.insert("User-Agent".to_string(), val)
                    }
                    "referer" | "referrer" | "http-referrer" | "http-referer" => {
                        headers.insert("Referer".to_string(), val)
                    }
                    "origin" => headers.insert("Origin".to_string(), val),
                    "cookie" => headers.insert("Cookie".to_string(), val),
                    _ => None,
                };
            }
        }
        (base, headers)
    } else {
        (raw.trim().to_string(), headers)
    }
}

pub(crate) fn is_usable_hls_url(url: &str, skip_raw_ip: bool) -> bool {
    let low = url.to_lowercase();
    if !low.starts_with("http://") && !low.starts_with("https://") {
        return false;
    }
    let path_part = low.split('?').next().unwrap_or("");
    if path_part.contains(".mpd") {
        return false; // Widevine DRM
    }
    for bad in [
        "youtube.com/",
        "youtu.be/",
        "twitch.tv/",
        "dailymotion.com/",
    ] {
        if low.contains(bad) {
            return false;
        }
    }
    if skip_raw_ip {
        static IP: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"(?i)^https?://\d{1,3}(?:\.\d{1,3}){3}(?::\d+)?/").unwrap()
        });
        if IP.is_match(url) {
            return false;
        }
    }
    true
}

pub(crate) fn valid_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let lower = name.to_lowercase();
    let low = lower.trim();
    if !(2..=80).contains(&low.chars().count()) {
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
    static HEX: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^[a-f0-9]{12,}$").unwrap());
    static GENERIC: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^(channel|stream|live|index|master|playlist|tracks)\s*\d*$").unwrap()
    });
    !HEX.is_match(low) && !GENERIC.is_match(low)
}

pub(crate) fn humanize_url(url: &str) -> String {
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

    static HEX: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^[a-f0-9]{12,}$").unwrap());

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
        if generic_parts.contains(&low.as_str()) || stem.len() < 2 || HEX.is_match(&low) {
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

fn clean_text(text: &str) -> String {
    static HTML: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"<[^>]*>").unwrap());
    static SPACE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"\s+").unwrap());

    let t = HTML.replace_all(text, " ");
    SPACE.replace_all(&t, " ").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_telugu_first_language_list_is_still_a_probe_hint_after_caching() {
        let base = Url::parse("https://example.org/channel-list").unwrap();
        let text = "#EXTM3U\n#EXTINF:-1 tvg-language=\"tel-IN;eng\",Nature\n/live.m3u8\n";
        let mut rows = parse_m3u_text(text, &base, &Default::default(), false).unwrap();
        LanguageClassifier::from_catalog(Default::default()).classify_channel(&mut rows[0]);
        let cached: Channel =
            serde_json::from_slice(&serde_json::to_vec(&rows[0]).unwrap()).unwrap();
        assert_eq!(cached.language, "Telugu");
        assert!(cached.probe_telugu);
        assert!(cached.audio_tracks.is_empty());
    }

    #[test]
    fn provider_numbers_do_not_split_telugu_mirrors() {
        let base = Url::parse("https://example.org/tv.m3u").unwrap();
        let feed = ExternalSource {
            name: "APSATTV LG Channels India".into(),
            ..Default::default()
        };
        let text = "#EXTM3U\n#EXTINF:-1,220 TV9 Telugu\n/a\n#EXTINF:-1,10 TV\n/b\n";
        let rows = parse_m3u_text(text, &base, &feed, false).unwrap();
        assert_eq!(rows[0].name, "TV9 Telugu");
        assert_eq!(rows[1].name, "10 TV");
        let text = "#EXTM3U\n#EXTINF:-1 tvg-chno=\"92\" tvg-name=\"Tolly TV\",92 Tolly TV\n\
            #EXTVLCOPT:http-user-agent=#EXTVLCOPT:http-user-agent=MyPlayer\n/c\n";
        let rows = parse_m3u_text(text, &base, &Default::default(), false).unwrap();
        assert_eq!(rows[0].name, "Tolly TV");
        assert_eq!(rows[0].extra_headers["User-Agent"], "MyPlayer");
    }

    #[test]
    fn regional_titles_override_directory_country_without_changing_other_feeds() {
        let source = ExternalSource {
            default_country: "PE".into(),
            ..Default::default()
        };
        let text = "#EXTM3U\n#EXTINF:-1, Rewind ✪ | CL\nhttps://cdn.test/live.m3u8?PlaylistM3UCL\n";
        for (host, name, region) in [
            ("www.m3u.cl", "Rewind", "CL"),
            ("example.org", "Rewind ✪ | CL", "PE"),
        ] {
            let base = Url::parse(&format!("https://{host}/lista/PE.m3u")).unwrap();
            let rows = parse_m3u_text(text, &base, &source, false).unwrap();
            assert_eq!(rows[0].name, name);
            assert_eq!(rows[0].country, region);
            assert!(rows[0].stream_url.ends_with("?PlaylistM3UCL"));
        }
    }

    #[test]
    fn reads_quoted_metadata_relative_streams_and_case_sensitive_headers() {
        let base = Url::parse("https://example.org/lists/current.m3u").unwrap();
        let source = ExternalSource {
            default_country: "India".into(),
            ..Default::default()
        };
        let m3u = "\u{feff}#EXTM3U\n#EXTINF:-1 tvg-id=\"news,local\" tvg-country=\"\",Local News, East\n\
            #EXTGRP:News\n#EXTVLCOPT:HTTP-REFERRER=https://Example.org/Watch/ABC\n\
            ../stream.m3u8?key=AbC|User-Agent=My%20Player\n\
            #EXTINF:-1,Plugin Channel\nplugin://player/watch\n";
        let channels = parse_m3u_text(m3u, &base, &source, false).unwrap();
        assert_eq!(channels.len(), 1);
        let ch = &channels[0];
        assert_eq!(ch.name, "Local News, East");
        assert_eq!(ch.tvg_id, "news,local");
        assert_eq!(ch.country, "India");
        assert_eq!(ch.category, "News");
        assert_eq!(ch.stream_url, "https://example.org/stream.m3u8?key=AbC");
        assert_eq!(ch.extra_headers["Referer"], "https://Example.org/Watch/ABC");
        assert_eq!(ch.extra_headers["User-Agent"], "My Player");
        let hls = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXTINF:6,\nsegment.ts";
        assert!(parse_m3u_text(hls, &base, &source, false).is_err());
        assert!(parse_m3u_text("<html>Not a list</html>", &base, &source, false).is_err());
    }
}
