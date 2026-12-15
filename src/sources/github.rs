//! Public GitHub and HTTP playlist sources.

use anyhow::Result;
use async_trait::async_trait;
use reqwest::Client;
use std::time::Duration;

use super::source::{ChannelSource, SourceCategory, SourceMeta};
use crate::config::{Config, ExternalSource};
use crate::m3u_parser::{parse_m3u_text, read_text};
use crate::models::Channel;

#[derive(Debug, Clone)]
pub struct HttpSource {
    meta: SourceMeta,
    client: Client,
}

impl HttpSource {
    pub fn new(url: &str, name: &str, desc: &str) -> Self {
        Self {
            meta: SourceMeta {
                id: name.replace([' ', '-'], "").to_lowercase(),
                name: name.to_string(),
                description: desc.to_string(),
                url: url.to_string(),
                category: SourceCategory::Public,
                region: None,
                language: None,
                is_auth_required: false,
                update_interval_hours: 6,
                last_checked: None,
                channel_count: None,
                rating: None,
                tags: vec!["public".into()],
            },
            client: crate::http_client()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap(),
        }
    }
}

#[async_trait]
impl ChannelSource for HttpSource {
    fn id(&self) -> &str {
        &self.meta.id
    }
    fn name(&self) -> &str {
        &self.meta.name
    }
    fn metadata(&self) -> SourceMeta {
        self.meta.clone()
    }

    async fn fetch_channels(&self) -> Result<Vec<Channel>> {
        let response = self
            .client
            .get(&self.meta.url)
            .send()
            .await?
            .error_for_status()?;
        let base = response.url().clone();
        let text = read_text(response, 32 * 1024 * 1024).await?;
        if self.meta.category == SourceCategory::Community && !text.contains("#EXTINF:") {
            return Ok(Vec::new());
        }
        let source = ExternalSource {
            name: self.meta.id.clone(),
            url: self.meta.url.clone(),
            default_country: self.meta.region.clone().unwrap_or_default(),
            default_language: self
                .meta
                .language
                .clone()
                .unwrap_or_else(|| "Unknown".into()),
            is_fast: true,
            ..Default::default()
        };
        let mut channels = parse_m3u_text(&text, &base, &source, false)?;
        for ch in &mut channels {
            if ch.category.is_empty() {
                ch.category = "Unknown".into();
            }
            ch.group = Some(ch.category.clone());
            ch.logo_url = Some(ch.logo.clone());
            ch.is_master_m3u8 = false;
        }
        Ok(channels)
    }

    async fn is_alive(&self) -> bool {
        self.client
            .head(&self.meta.url)
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
    }
}

#[derive(Debug, Clone)]
pub struct GithubSource(HttpSource);

impl GithubSource {
    pub fn new(owner: &str, repo: &str, path: &str, description: &str) -> Self {
        let url = format!("https://raw.githubusercontent.com/{owner}/{repo}/{path}");
        let mut source = HttpSource::new(&url, &format!("{owner} - {repo}"), description);
        source.meta.id = format!("github-{owner}-{repo}");
        source.meta.category = SourceCategory::Community;
        source.meta.update_interval_hours = 24;
        source.meta.tags = vec!["community".into(), "github".into()];
        Self(source)
    }

    /// Use the same published raw playlists as the shipped aggregator configuration.
    pub fn discover_all() -> Vec<Self> {
        let config: Config = serde_json::from_str(include_str!("../../config.json"))
            .expect("invalid bundled source configuration");
        config
            .external_m3u_sources
            .into_iter()
            .filter_map(|feed| {
                let path = feed
                    .url
                    .strip_prefix("https://raw.githubusercontent.com/")?;
                let mut parts = path.splitn(3, '/');
                let mut source = Self::new(parts.next()?, parts.next()?, parts.next()?, &feed.name);
                source.0.meta.id = format!("github-{path}");
                source.0.meta.name = feed.name;
                source.0.meta.region =
                    (!feed.default_country.is_empty()).then_some(feed.default_country);
                source.0.meta.language =
                    (!feed.default_language.is_empty()).then_some(feed.default_language);
                Some(source)
            })
            .collect()
    }

    pub fn raw_url(&self) -> &str {
        &self.0.meta.url
    }
}

#[async_trait]
impl ChannelSource for GithubSource {
    fn id(&self) -> &str {
        self.0.id()
    }
    fn name(&self) -> &str {
        self.0.name()
    }
    fn metadata(&self) -> SourceMeta {
        self.0.metadata()
    }
    async fn fetch_channels(&self) -> Result<Vec<Channel>> {
        self.0.fetch_channels().await
    }
    async fn is_alive(&self) -> bool {
        self.0.is_alive().await
    }
}
