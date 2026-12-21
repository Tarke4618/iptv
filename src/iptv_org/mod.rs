use anyhow::Result;
use reqwest::Client;
use serde::{Deserialize, de::DeserializeOwned};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tracing::{info, warn};

use crate::identity::title_key;
use crate::m3u_parser::read_text;
use crate::models::{CatalogEntry, Channel, RawIPTVChannel, RawIPTVLogo};

#[derive(Debug, Default, Clone)]
pub struct IPTVOrgCatalog {
    pub channels: HashMap<String, CatalogEntry>,
    pub logos: HashMap<String, String>,
    pub(crate) languages: HashMap<String, String>,
    pub(crate) revision: String,
    // Ambiguous names must not silently inherit a different station's metadata.
    names: HashMap<String, Option<String>>,
    aliases: HashMap<String, Vec<String>>,
    telugu_multilingual: HashSet<String>,
}

#[derive(Deserialize)]
struct Feed {
    channel: String,
    languages: Vec<String>,
    is_main: bool,
}

#[derive(Deserialize)]
struct Language {
    code: String,
    name: String,
}

#[derive(Deserialize)]
struct Route {
    channel: Option<String>,
    feed: Option<String>,
    title: Option<String>,
    url: String,
    user_agent: Option<String>,
    referrer: Option<String>,
}

async fn fetch_table<T: DeserializeOwned>(client: &Client, table: &str) -> Result<Vec<T>> {
    let response = client
        .get(format!("https://iptv-org.github.io/api/{table}.json"))
        .send()
        .await?
        .error_for_status()?;
    let body = read_text(response, 32 * 1024 * 1024).await?;
    Ok(serde_json::from_str(&body)?)
}

impl IPTVOrgCatalog {
    /// The structured public stream directory can contain feeds not yet listed
    /// in the regional M3Us. Route these through the normal URL/health checks.
    pub(crate) async fn streams(skip_ip: bool) -> Result<Vec<Channel>> {
        let client = crate::http_client()
            .timeout(Duration::from_secs(25))
            .build()?;
        let routes: Vec<Route> = fetch_table(&client, "streams").await?;
        Ok(routes
            .into_iter()
            .filter_map(|r| {
                let url = url::Url::parse(&r.url).ok()?;
                if !crate::m3u_parser::is_usable_hls_url(url.as_str(), skip_ip)
                    || !url.username().is_empty()
                    || url.password().is_some()
                {
                    return None;
                }
                let title = r.title.filter(|t| crate::m3u_parser::valid_name(t))?;
                let mut ch = Channel::new(url.into(), title, "IPTV-org stream directory".into());
                ch.is_external = true;
                if let Some(id) = r.channel {
                    ch.tvg_id = match r.feed {
                        Some(feed) if !feed.is_empty() => format!("{id}@{feed}"),
                        _ => id,
                    };
                }
                for (name, value) in [("User-Agent", r.user_agent), ("Referer", r.referrer)] {
                    if let Some(v) =
                        value.filter(|s| !s.is_empty() && !s.contains(['\r', '\n', '\0']))
                    {
                        ch.extra_headers.insert(name.into(), v);
                    }
                }
                Some(ch)
            })
            .collect())
    }

    pub async fn fetch() -> Result<Self> {
        let client = crate::http_client()
            .user_agent(concat!("IPTV-Aggregator/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()?;
        let (channels, logos, feeds, languages) = tokio::join!(
            fetch_table(&client, "channels"),
            fetch_table(&client, "logos"),
            fetch_table(&client, "feeds"),
            fetch_table(&client, "languages")
        );
        let catalog = Self::index(
            channels.unwrap_or_else(|e| {
                warn!("IPTV-org channels: {e}");
                vec![]
            }),
            logos.unwrap_or_else(|e| {
                warn!("IPTV-org logos: {e}");
                vec![]
            }),
            feeds.unwrap_or_else(|e| {
                warn!("IPTV-org feeds: {e}");
                vec![]
            }),
            languages.unwrap_or_else(|e| {
                warn!("IPTV-org languages: {e}");
                vec![]
            }),
        );
        info!(
            "IPTV-org: {} channels, {} logos, {} language hints",
            catalog.channels.len(),
            catalog.logos.len(),
            catalog
                .channels
                .values()
                .filter(|e| !e.language.is_empty())
                .count()
        );
        Ok(catalog)
    }

    fn index(
        channels: Vec<RawIPTVChannel>,
        logos: Vec<RawIPTVLogo>,
        feeds: Vec<Feed>,
        languages: Vec<Language>,
    ) -> Self {
        let mut catalog = Self::default();
        let mut revision = sha2::Sha256::default();
        use sha2::Digest;
        for c in &channels {
            revision.update(c.id.as_bytes());
            revision.update(c.name.as_bytes());
            revision.update(c.country.as_bytes());
            for alias in &c.alt_names {
                revision.update(alias.as_bytes());
            }
        }
        for f in feeds.iter().filter(|f| f.is_main) {
            revision.update(f.channel.as_bytes());
            revision.update(f.languages.join(";"));
        }
        for l in &languages {
            revision.update(l.name.as_bytes());
            revision.update(l.code.as_bytes());
        }
        catalog.revision = crate::fingerprint(&revision.finalize());
        // Only consider codes used by the provider. ISO 639-3 also contains thousands
        // of codes that overlap with country abbreviations and ordinary words.
        let used: std::collections::HashSet<_> = feeds.iter().flat_map(|f| &f.languages).collect();
        for Language { code, name } in languages {
            if used.contains(&code) && !matches!(code.as_str(), "und" | "mul" | "mis" | "zxx") {
                catalog.languages.insert(code, name);
            }
        }
        for logo in logos {
            if logo.channel.is_empty() || logo.url.is_empty() {
                continue;
            }
            let raster = matches!(logo.format.as_deref(), Some("PNG" | "WEBP" | "JPEG"));
            let existing = catalog.logos.entry(logo.channel).or_default();
            if existing.is_empty() || (raster && existing.ends_with(".svg")) {
                *existing = logo.url;
            }
        }
        let mut languages = HashMap::new();
        for feed in feeds {
            if feed.languages.len() > 1 && feed.languages.iter().any(|code| code == "tel") {
                catalog.telugu_multilingual.insert(feed.channel.clone());
            }
            if feed.is_main
                && let Some(language) = feed.languages.into_iter().next()
            {
                languages.insert(feed.channel, language);
            }
        }
        for ch in channels {
            if ch.id.is_empty() || ch.name.is_empty() || ch.closed.is_some() {
                continue;
            }
            for name in std::iter::once(&ch.name).chain(&ch.alt_names) {
                let key = title_key(name);
                if !key.is_empty() {
                    catalog
                        .names
                        .entry(key)
                        .and_modify(|id| {
                            if id.as_ref() != Some(&ch.id) {
                                *id = None;
                            }
                        })
                        .or_insert_with(|| Some(ch.id.clone()));
                }
            }
            let category = ch
                .categories
                .first()
                .map(|c| {
                    let mut text = c.clone();
                    if let Some(first) = text.get_mut(..1) {
                        first.make_ascii_uppercase();
                    }
                    text
                })
                .unwrap_or_default();
            if !ch.alt_names.is_empty() {
                catalog.aliases.insert(ch.id.clone(), ch.alt_names);
            }
            catalog.channels.insert(
                ch.id.clone(),
                CatalogEntry {
                    logo: catalog.logos.get(&ch.id).cloned().unwrap_or_default(),
                    language: languages.remove(&ch.id).unwrap_or_default(),
                    id: ch.id,
                    name: ch.name,
                    country_code: ch.country.to_uppercase(),
                    category,
                },
            );
        }
        catalog
    }

    pub(crate) fn lookup(&self, id: &str, name: &str, country: &str) -> Option<&CatalogEntry> {
        let id = id.split('@').next().unwrap_or_default();
        if let Some(entry) = self.channels.get(id) {
            return Some(entry);
        }
        let key = title_key(name);
        let entry = self.channels.get(self.names.get(&key)?.as_ref()?)?;
        let country = crate::identity::country(country);
        (country.len() != 2 || country.eq_ignore_ascii_case(&entry.country_code)).then_some(entry)
    }

    pub fn enrich_channel(&self, ch: &mut Channel) {
        if ch.logo.is_empty()
            && let Some(logo) = self.logos.get(&ch.tvg_id)
        {
            ch.logo.clone_from(logo);
        }
        if let Some(entry) = self.lookup(&ch.tvg_id, &ch.name, &ch.country) {
            // A broadcaster's language lineup is a hint for verification.
            // Only the selected URL can establish its actual audio options.
            ch.probe_telugu |= self.telugu_multilingual.contains(&entry.id);
            if ch.name != entry.name {
                ch.station.aliases.push(entry.name.clone());
            }
            if let Some(names) = self.aliases.get(&entry.id) {
                ch.station.aliases.extend(names.iter().take(12).cloned());
            }
            if ch.tvg_id.is_empty() {
                ch.tvg_id.clone_from(&entry.id);
            }
            if ch.logo.is_empty() {
                ch.logo.clone_from(&entry.logo);
            }
            if ch.category.is_empty() || ch.category.eq_ignore_ascii_case("undefined") {
                ch.category.clone_from(&entry.category);
            }
            if ch.country.is_empty() && entry.country_code != "XX" {
                ch.country.clone_from(&entry.country_code);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LanguageClassifier;

    #[test]
    fn exact_id_beats_a_name_match_and_nullable_logo_formats_are_supported() {
        let catalog = IPTVOrgCatalog::index(
            serde_json::from_str(r#"[{"id":"Hello.in","name":"Hello","alt_names":[],"categories":["news"],"country":"IN"},{"id":"Hello.de","name":"Hello","alt_names":[],"categories":[],"country":"DE"}]"#).unwrap(),
            serde_json::from_str(r#"[{"channel":"Hello.in","url":"https://img.test/logo.svg","format":null},{"channel":"Hello.in","url":"https://img.test/logo.png","format":"PNG"}]"#).unwrap(),
            serde_json::from_str(r#"[{"channel":"Hello.in","languages":["tel","eng","amh"],"is_main":true}]"#).unwrap(),
            serde_json::from_str(r#"[{"code":"amh","name":"Amharic"},{"code":"tel","name":"Telugu"}]"#).unwrap(),
        );
        assert!(catalog.lookup("", "Hello", "").is_none());
        let classifier = LanguageClassifier::from_catalog(catalog);
        let mut ch = Channel::new(String::new(), "Hello".into(), String::new());
        ch.tvg_id = "Hello.in@HD".into();
        classifier.classify_channel(&mut ch);
        classifier.enrich_channel(&mut ch);
        assert_eq!(ch.language, "Telugu");
        assert!(ch.probe_telugu);
        assert!(ch.audio_tracks.is_empty());
        assert_eq!(ch.country, "IN");
        assert_eq!(ch.category, "News");
        assert_eq!(ch.logo, "https://img.test/logo.png");
        ch.language = "eng;tel".into();
        classifier.classify_channel(&mut ch);
        assert_eq!(ch.language, "English");
        assert_eq!(classifier.classify("Example", "amh", "", "").0, "Amharic");
    }
}
