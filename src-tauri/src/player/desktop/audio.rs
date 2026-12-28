//! FFmpeg can open every quality and every translation before delivering a
//! frame. Give it one synchronized HLS pair and keep the group for the A key.
use super::Stream;
use iptv_aggregator::stream_verifier::{Variant, split_audio_variants};
use iptv_aggregator::{AudioTrack, http_client};
use std::time::Duration;

pub(super) struct Program {
    variant: Variant,
    index: usize,
}

fn matches(track: &AudioTrack, codes: &[String]) -> bool {
    if track.language == "Telugu" {
        return codes
            .iter()
            .any(|s| matches!(s.as_str(), "te" | "tel" | "Telugu" | "తెలుగు"));
    }
    let code = track.language.split('-').next().unwrap_or_default();
    if matches!(code, "" | "und" | "unknown") {
        return codes
            .iter()
            .any(|s| !s.is_empty() && s.eq_ignore_ascii_case(&track.name));
    }
    codes
        .iter()
        .any(|s| s.eq_ignore_ascii_case(code) || s.eq_ignore_ascii_case(&track.language))
}

impl Program {
    pub(super) fn open(stream: &Stream, low: bool, codes: &[String]) -> Option<Self> {
        let clear = stream.url.starts_with("http://");
        if stream.audio.len() < 2
            || (clear && !stream.audio.iter().any(|lang| lang == "Telugu"))
            || stream.headers.keys().any(|key| key != "User-Agent")
        {
            return None;
        }
        // Called only on the blocking libmpv worker. Resolve short-lived
        // rendition URLs on demand; never write them to the station database.
        let agent = stream
            .headers
            .get("User-Agent")
            .map_or("Mozilla/5.0", String::as_str);
        let mut variants = tauri::async_runtime::block_on(async {
            let client = if clear {
                http_client().redirect(reqwest::redirect::Policy::none())
            } else {
                http_client().https_only(true)
            }
            .user_agent(agent)
            .timeout(Duration::from_secs(5))
            .build()
            .ok()?;
            let response = client.get(&stream.url).send().await.ok()?;
            if !response.status().is_success() {
                return None;
            }
            split_audio_variants(response).await.ok()
        })?;
        if !low {
            variants.reverse();
        }
        variants.into_iter().find_map(|variant| {
            let index = if codes.is_empty() {
                variant
                    .tracks
                    .iter()
                    .position(|t| t.is_default)
                    .unwrap_or(0)
            } else {
                variant.tracks.iter().position(|t| matches(t, codes))?
            };
            Some(Self { variant, index })
        })
    }

    pub(super) fn track(&self) -> &AudioTrack {
        &self.variant.tracks[self.index]
    }

    pub(super) fn next(&mut self) {
        self.index = (self.index + 1) % self.variant.tracks.len();
    }

    pub(super) fn language(&self) -> &str {
        match self.track().language.as_str() {
            "Telugu" => "tel",
            tag if !tag.is_empty()
                && tag.len() <= 32
                && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
            {
                tag
            }
            _ => "und",
        }
    }

    pub(super) fn demux_options(&self) -> &'static str {
        if self.variant.url.scheme() == "http" {
            // These short live windows can drop the third-last segment
            // while the alternate audio is still being opened.
            "protocol_whitelist=[http,tcp],http_multiple=0,live_start_index=-2"
        } else {
            "protocol_whitelist=[https,tls,tcp],http_multiple=0"
        }
    }

    pub(super) fn manifest(&self) -> String {
        // Only the parsed URLs, a language tag and a numeric bitrate
        // enter the generated playlist. Labels can contain quotes or commas.
        let language = self.language();
        format!(
            "memory://#EXTM3U\n#EXT-X-VERSION:6\n\
             #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",LANGUAGE=\"{language}\",NAME=\"Audio\",DEFAULT=YES,AUTOSELECT=YES,URI=\"{}\"\n\
             #EXT-X-STREAM-INF:BANDWIDTH={},AUDIO=\"a\"\n{}\n",
            self.track().uri,
            self.variant.bandwidth,
            self.variant.url
        )
    }
}

#[test]
fn explicit_language_wins_over_display_name() {
    let mut track = AudioTrack {
        language: "en-US".into(),
        name: "Telugu".into(),
        is_default: true,
        uri: "https://cdn.example/english.m3u8".into(),
    };
    assert!(matches(&track, &["en".into()]));
    assert!(!matches(&track, &["Telugu".into()]));
    track.language = "und".into();
    assert!(matches(&track, &["Telugu".into()]));
    track.language = "Telugu".into();
    assert!(matches(&track, &["tel".into()]));
    assert!(!matches(&track, &["eng".into()]));
}
