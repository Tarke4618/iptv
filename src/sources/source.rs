//! Dynamic Source Discovery Module

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tracing::{debug, info};

use crate::models::Channel;

/// Source metadata for discovery
#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct SourceMeta {
    pub id: String,
    pub name: String,
    pub description: String,
    pub url: String,
    pub category: SourceCategory,
    pub region: Option<String>,
    pub language: Option<String>,
    pub is_auth_required: bool,
    pub update_interval_hours: u8,
    pub last_checked: Option<chrono::DateTime<chrono::Utc>>,
    pub channel_count: Option<usize>,
    pub rating: Option<f32>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SourceCategory {
    #[default]
    Public,
    Community,
    GeoBlocked,
    Authentication,
}

impl SourceCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            SourceCategory::Public => "public",
            SourceCategory::Community => "community",
            SourceCategory::GeoBlocked => "geo-blocked",
            SourceCategory::Authentication => "authentication",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SourceQuery {
    pub region: Option<String>,
    pub language: Option<String>,
    pub categories: Vec<SourceCategory>,
    pub search_terms: Vec<String>,
    pub min_channels: Option<usize>,
    pub exclude_tags: Vec<String>,
}

impl SourceQuery {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_region(region: impl Into<String>) -> Self {
        Self {
            region: Some(region.into()),
            ..Default::default()
        }
    }

    pub fn with_language(language: impl Into<String>) -> Self {
        Self {
            language: Some(language.into()),
            ..Default::default()
        }
    }

    pub fn with_categories(mut self, categories: Vec<String>) -> Self {
        self.categories = categories
            .into_iter()
            .filter_map(|c| match c.to_lowercase().as_str() {
                "public" => Some(SourceCategory::Public),
                "community" => Some(SourceCategory::Community),
                "geo-blocked" => Some(SourceCategory::GeoBlocked),
                "authentication" => Some(SourceCategory::Authentication),
                _ => None,
            })
            .collect();
        self
    }

    pub fn only_available(mut self) -> Self {
        self.min_channels = Some(1);
        self
    }

    pub fn with_search(mut self, terms: Vec<String>) -> Self {
        self.search_terms = terms;
        self
    }

    pub fn excludes_tags(mut self, tags: Vec<String>) -> Self {
        self.exclude_tags = tags;
        self
    }
}

/// Trait for channel sources
#[async_trait]
pub trait ChannelSource: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    async fn fetch_channels(&self) -> Result<Vec<Channel>>;
    fn metadata(&self) -> SourceMeta;
    async fn is_alive(&self) -> bool;
}

impl SourceQuery {
    fn matches(&self, meta: &SourceMeta) -> bool {
        self.region
            .as_ref()
            .is_none_or(|v| meta.region.as_ref() == Some(v))
            && self
                .language
                .as_ref()
                .is_none_or(|v| meta.language.as_ref() == Some(v))
            && (self.categories.is_empty() || self.categories.contains(&meta.category))
            && self
                .min_channels
                .is_none_or(|n| meta.channel_count.unwrap_or(0) >= n)
            && !self.exclude_tags.iter().any(|t| meta.tags.contains(t))
            && (self.search_terms.is_empty() || {
                let text = format!("{} {} {}", meta.name, meta.description, meta.tags.join(" "))
                    .to_lowercase();
                self.search_terms
                    .iter()
                    .any(|term| text.contains(&term.to_lowercase()))
            })
    }
}

/// Snapshot the registry before invoking a source; network I/O never holds the lock.
#[derive(Default)]
pub struct SourceRegistry {
    sources: Mutex<BTreeMap<String, Arc<dyn ChannelSource>>>,
}

impl SourceRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn snapshot(&self) -> Vec<Arc<dyn ChannelSource>> {
        self.sources.lock().unwrap().values().cloned().collect()
    }

    pub fn register(&self, source: Box<dyn ChannelSource>) {
        let id = source.id().to_string();
        info!("Registering source: {}", id);
        self.sources.lock().unwrap().insert(id, source.into());
    }

    pub fn unregister(&self, id: &str) {
        self.sources.lock().unwrap().remove(id);
    }

    pub fn get_by_category(&self, category: SourceCategory) -> Vec<SourceMeta> {
        self.get_metadata()
            .into_iter()
            .filter(|m| m.category == category)
            .collect()
    }

    pub fn query(&self, filters: SourceQuery) -> Vec<SourceMeta> {
        self.get_metadata()
            .into_iter()
            .filter(|m| filters.matches(m))
            .collect()
    }

    pub async fn fetch_all_channels(&self, filters: Option<SourceQuery>) -> Result<Vec<Channel>> {
        let mut all_channels = Vec::new();

        for source in self.snapshot() {
            if filters
                .as_ref()
                .is_some_and(|query| !query.matches(&source.metadata()))
            {
                continue;
            }
            let id = source.id();
            debug!("Fetching from source: {}", id);
            match source.fetch_channels().await {
                Ok(channels) => {
                    info!("  [{}] -> {} channels", id, channels.len());
                    all_channels.extend(channels);
                }
                Err(e) => {
                    tracing::warn!("Failed to fetch from {}: {}", id, e);
                }
            }
        }

        Ok(all_channels)
    }

    /// Refresh health of sources
    pub async fn refresh_health(&self) -> Result<()> {
        for source in self.snapshot() {
            let alive = source.is_alive().await;
            debug!(
                "Source {} is {}",
                source.id(),
                if alive { "alive" } else { "dead" }
            );
        }

        Ok(())
    }

    /// Get metadata for all sources
    pub fn get_metadata(&self) -> Vec<SourceMeta> {
        self.snapshot().iter().map(|s| s.metadata()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HttpSource;

    #[test]
    fn queries_track_replacements_and_exclude_tagged_sources() {
        let registry = SourceRegistry::new();
        for desc in ["Sports", "Regional News"] {
            registry.register(Box::new(HttpSource::new(
                "https://example.org/",
                "Test",
                desc,
            )));
        }
        assert_eq!(registry.query(SourceQuery::new()).len(), 1);
        assert_eq!(
            registry
                .query(SourceQuery::new().with_search(vec!["news".into()]))
                .len(),
            1
        );
        assert!(
            registry
                .query(SourceQuery::new().excludes_tags(vec!["public".into()]))
                .is_empty()
        );
        registry.unregister("test");
        assert!(registry.get_metadata().is_empty());
    }
}
