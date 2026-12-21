use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Channel {
    #[serde(skip)]
    pub station: crate::identity::StationKey,
    pub stream_url: String,
    pub name: String,
    pub tvg_id: String,
    pub logo: String,
    pub country: String,
    pub language: String,
    pub category: String,
    pub extra_headers: HashMap<String, String>,
    pub source_name: String,
    pub is_external: bool,
    pub is_fast: bool,
    pub explicit_telugu: bool,
    /// A multilingual directory entry is a reason to probe this URL, not
    /// evidence of a Telugu track. Persist the hint in the parsed feed cache.
    #[serde(default)]
    pub probe_telugu: bool,
    pub height: u32,
    pub quality_tag: String,
    pub latency_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<crate::health_cache::Score>,
    pub watch_url: String,
    pub is_master_m3u8: bool,
    pub audio_tracks: Vec<AudioTrack>,
    // Additional metadata fields for extended functionality
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logo_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_drm: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_number: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub epg_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub categories: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quality: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_updated: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verification_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioTrack {
    pub name: String,
    pub language: String,
    pub is_default: bool,
    pub uri: String,
}

impl Channel {
    #[allow(dead_code)]
    pub fn new(stream_url: String, name: String, source_name: String) -> Self {
        Self {
            station: Default::default(),
            stream_url,
            name,
            tvg_id: String::new(),
            logo: String::new(),
            country: String::new(),
            language: String::new(),
            category: String::new(),
            extra_headers: HashMap::new(),
            source_name,
            is_external: false,
            is_fast: false,
            explicit_telugu: false,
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
            last_updated: Some(chrono::Utc::now()),
            verified_at: None,
            verification_error: None,
        }
    }

    pub fn merge(&mut self, other: &Channel) {
        if self.name.is_empty() && !other.name.is_empty() {
            self.name = other.name.clone();
        }
        if self.tvg_id.is_empty() && !other.tvg_id.is_empty() {
            self.tvg_id = other.tvg_id.clone();
        }
        if self.logo.is_empty() && !other.logo.is_empty() {
            self.logo = other.logo.clone();
        }
        if self.country.is_empty() && !other.country.is_empty() {
            self.country = other.country.clone();
        }
        // A dedicated feed can identify a route that was guessed from the
        // country alone. A multilingual feed's first language can still be
        // different, even when the list also includes Telugu.
        if self.language.is_empty()
            || (other.explicit_telugu
                && !other.probe_telugu
                && other.language == "Telugu"
                && !self.explicit_telugu
                && matches!(self.language.as_str(), "Unknown" | "Hindi")
                && self.dedup_key() == other.dedup_key())
        {
            self.language = other.language.clone();
        }
        if self.category.is_empty() && !other.category.is_empty() {
            self.category = other.category.clone();
        }
        if self.extra_headers.is_empty() && !other.extra_headers.is_empty() {
            self.extra_headers = other.extra_headers.clone();
        }
        if other.explicit_telugu {
            self.explicit_telugu = true;
        }
        self.probe_telugu |= other.probe_telugu;
        if other.is_fast {
            self.is_fast = true;
        }
        if other.height > self.height {
            self.height = other.height;
        }
        if let Some(ref other_logo) = other.logo_url
            && self.logo_url.is_none()
        {
            self.logo_url = Some(other_logo.clone());
        }
        if let Some(ref other_group) = other.group
            && self.group.is_none()
        {
            self.group = Some(other_group.clone());
        }
        if self.is_drm.is_none() {
            self.is_drm = other.is_drm;
        }
        if self.channel_number.is_none() {
            self.channel_number = other.channel_number;
        }
        if self.epg_id.is_none() {
            self.epg_id = other.epg_id.clone();
        }
        if self.categories.is_none()
            && other
                .categories
                .as_ref()
                .map(|c| !c.is_empty())
                .unwrap_or(false)
        {
            self.categories = other.categories.clone();
        }
        if self.quality.is_none() {
            self.quality = other.quality.clone();
        }
        if !other.audio_tracks.is_empty() {
            self.audio_tracks = other.audio_tracks.clone();
        }
    }

    #[allow(dead_code)]
    pub fn dedup_key(&self) -> String {
        normalize_channel_key(&self.name)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogEntry {
    pub id: String,
    pub name: String,
    pub logo: String,
    pub country_code: String,
    #[serde(default)]
    pub language: String,
    pub category: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceStat {
    pub source: String,
    #[serde(default)]
    pub url: String,
    pub alive: usize,
    pub imported: usize,
    /// Verified URLs that no other imported feed supplied in this refresh.
    #[serde(default)]
    pub exclusive_verified: Option<usize>,
    /// Percent of distinct URLs from this feed verified during this refresh.
    #[serde(default)]
    pub verified_percent: Option<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawIPTVChannel {
    pub id: String,
    pub name: String,
    pub alt_names: Vec<String>,
    pub country: String,
    pub categories: Vec<String>,
    pub closed: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawIPTVLogo {
    pub channel: String,
    pub url: String,
    pub format: Option<String>,
}

pub fn normalize_channel_key(name: &str) -> String {
    // Keep letters and combining marks from all scripts, including Indic vowel signs.
    static BRACKETS: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\[[^\]]*\]|\([^)]*\)").unwrap());
    static NOISE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"\b(hd|fhd|uhd|sd|4k|tv|live|channel|india)\b").unwrap()
    });
    static SYMBOLS: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[^\pL\pN\pM]+").unwrap());
    let lower = name.to_lowercase();
    let title = BRACKETS.replace_all(&lower, "");
    let title = NOISE.replace_all(&title, "");
    let key = SYMBOLS.replace_all(&title, "");
    if key.is_empty() {
        SYMBOLS.replace_all(&lower, "").into_owned()
    } else {
        key.into_owned()
    }
}

pub fn name_quality_score(name: &str) -> i32 {
    let mut score = 0;
    let lower = name.to_lowercase();
    let low = lower.trim();

    // Prefer names with distinguishing tokens (News, Movies, HD, etc.)
    for token in [
        "news",
        "movies",
        "cinema",
        "music",
        "kids",
        "sports",
        "gold",
        "plus",
        "bhakti",
        "hd",
        "fhd",
        "4k",
        "uhd",
        "max",
        "premium",
        "select",
        "action",
        "comedy",
        "drama",
        "life",
        "world",
        "entertainment",
        "india",
        "bharat",
    ] {
        if low.contains(token) {
            score += 10;
        }
    }

    // Penalize generic names
    if low.contains("channel") || low.contains("tv live") {
        score -= 5;
    }

    // Prefer shorter, cleaner names
    score -= name.len() as i32 / 2;

    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedicated_telugu_feed_corrects_country_fallback_on_the_same_route() {
        let mut general = Channel::new(
            "https://cdn.test/live".into(),
            "Mojo TV".into(),
            "global".into(),
        );
        general.language = "Hindi".into();
        let mut dedicated = general.clone();
        dedicated.explicit_telugu = true;
        dedicated.language = "Telugu".into();
        general.merge(&dedicated);
        assert_eq!(general.language, "Telugu");
        general.language = "Tamil".into();
        general.explicit_telugu = false;
        general.merge(&dedicated);
        assert_eq!(general.language, "Tamil");
    }

    #[test]
    fn test_normalize_preserves_distinguishing_tokens() {
        // These should NOT collide
        assert_ne!(
            normalize_channel_key("Zee Telugu"),
            normalize_channel_key("Zee Telugu News")
        );
        assert_ne!(
            normalize_channel_key("Star Sports"),
            normalize_channel_key("Star Sports Hindi")
        );
        assert_ne!(
            normalize_channel_key("Sony Max"),
            normalize_channel_key("Sony Max 2")
        );
        assert_ne!(
            normalize_channel_key("ETV Telugu"),
            normalize_channel_key("ETV Andhra Pradesh")
        );
    }

    #[test]
    fn test_normalize_strips_noise() {
        assert_eq!(
            normalize_channel_key("Zee Telugu HD"),
            normalize_channel_key("Zee Telugu")
        );
        assert_eq!(
            normalize_channel_key("Star Sports [Live]"),
            normalize_channel_key("Star Sports")
        );
    }
}
