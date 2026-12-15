//! IPTV Aggregator Library
//!
//! This library provides the core functionality for the IPTV Aggregator,
//! including M3U parsing, channel discovery, and stream verification.

// Public modules for library consumers
pub mod config;
pub mod deduplicator;
pub mod eja_tv;
pub mod geo_blocked;
pub mod health_cache;
pub mod iptv_org;
pub mod jio_service;
pub mod language_classifier;
pub mod m3u_parser;
pub mod models;
pub mod playlist_writer;
pub mod sources;
pub mod stream_verifier;

// Re-export commonly used types
pub use config::Config;
pub use deduplicator::Deduplicator;
pub use eja_tv::EjaTvCrawler;
pub use geo_blocked::GeoBlockedManager;
pub use health_cache::HealthCache;
pub use iptv_org::IPTVOrgCatalog;
pub use language_classifier::LanguageClassifier;
pub use m3u_parser::M3UParser;
pub use models::{AudioTrack, Channel, SourceStat};
pub use playlist_writer::PlaylistWriter;
pub use sources::{
    ChannelSource, GithubSource, HttpSource, SourceCategory, SourceQuery, SourceRegistry,
};
pub use stream_verifier::StreamVerifier;

use anyhow::{Context, Result, ensure};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tracing::info;

/// Android's platform verifier needs a JVM bridge that is unavailable to the
/// standalone ARM CLI. Use the Mozilla trust store for both Android entry points.
pub fn http_client() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder();
    #[cfg(target_os = "android")]
    let builder =
        builder.tls_certs_only(webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().map(|der| {
            reqwest::Certificate::from_der(der.as_ref()).expect("valid bundled CA certificate")
        }));
    builder
}

/// Replace a complete file in one rename, including when the destination already exists.
async fn atomic_write(path: &Path, content: String) -> Result<()> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(content.as_bytes())?;
        temp.persist(&path)
            .with_context(|| format!("Cannot update {}", path.display()))?;
        Ok(())
    })
    .await?
}

#[derive(Default)]
pub struct BuildOptions {
    /// Root containing playlists/ and cache/. Empty means the current directory.
    pub output_dir: PathBuf,
    pub dry_run: bool,
    /// Only use configured feeds and directories, without external catalog or crawler requests.
    pub feeds_only: bool,
    pub write_readme: bool,
}

/// Backwards-compatible library entry point.
pub async fn build_playlist(
    mut config: Config,
    health_cache: Option<HealthCache>,
    verify_streams: bool,
    max_workers: usize,
    max_verify_seconds: Duration,
) -> Result<PlaylistBuildResult> {
    config.verify_streams = verify_streams;
    config.max_workers = max_workers;
    config.max_verify_seconds = max_verify_seconds.as_secs();
    let options = BuildOptions {
        write_readme: true,
        ..Default::default()
    };
    run_build(config, options, health_cache, |_| {}).await
}

/// Shared by the CLI and native apps. Paths are per build; never change process-wide cwd.
pub async fn run_build(
    config: Config,
    options: BuildOptions,
    health_cache: Option<HealthCache>,
    progress: impl Fn(&str) + Sync,
) -> Result<PlaylistBuildResult> {
    let start_time = std::time::Instant::now();
    let root = &options.output_dir;
    let verifier = if config.verify_streams {
        Some(
            StreamVerifier::new(config.max_workers, config.max_verify_seconds)
                .await?
                .with_previous_playlist(root.join("playlists/all.m3u")),
        )
    } else {
        None
    };
    let health_cache = match health_cache {
        Some(c) => Arc::new(c),
        None => Arc::new(HealthCache::new(root.join("cache/health_cache.json")).await?),
    };
    let geo_manager = Arc::new(GeoBlockedManager::new(root.join("playlists/geoblocked")).await?);
    let catalog = if options.feeds_only {
        IPTVOrgCatalog::default()
    } else {
        progress("Loading channel guides and logos");
        IPTVOrgCatalog::fetch().await.unwrap_or_else(|e| {
            tracing::warn!("Catalog unavailable: {e}");
            IPTVOrgCatalog::default()
        })
    };
    let classifier = Arc::new(LanguageClassifier::from_catalog(catalog));
    let eja_channels = if options.feeds_only {
        Vec::new()
    } else {
        progress("Discovering stations on EJA.tv");
        EjaTvCrawler::new(config.clone(), classifier.clone())
            .crawl_all()
            .await?
    };
    progress("Importing playlists and directories");
    let parser = M3UParser::new(config.clone())
        .with_directory_cache(root.join("cache/source_directories"), !options.dry_run);
    let (mut channels, inventory) = parser.collect_sources(&classifier, eja_channels).await;
    for channel in &mut channels {
        classifier.enrich_channel(channel);
    }
    drop(classifier);
    if let Some(verifier) = verifier {
        channels.retain(|ch| !health_cache.should_skip(&ch.stream_url));
        progress(&format!(
            "Checking {} streams (up to {} seconds)",
            channels.len(),
            config.max_verify_seconds
        ));
        channels = verifier
            .verify_all(channels, health_cache.clone(), geo_manager.clone())
            .await?;
    }
    ensure!(
        !channels.is_empty(),
        "No usable streams found. Previous playlists were kept."
    );
    let source_stats = inventory.stats(&channels, config.verify_streams);
    progress("Grouping channels and backup streams");
    let (deduplicated, backups) = Deduplicator::new(config.deduplicate_channels).group(channels);
    ensure!(!deduplicated.is_empty(), "No channels to publish");
    if !options.dry_run {
        progress("Saving playlists");
        if config.verify_streams {
            health_cache.save().await?;
        }
        PlaylistWriter::new(config)
            .write_build(
                &deduplicated,
                &backups,
                &source_stats,
                &geo_manager,
                &options,
                start_time,
            )
            .await?;
    }
    let elapsed = start_time.elapsed();
    info!("Build completed in {:.2}s", elapsed.as_secs_f64());

    Ok(PlaylistBuildResult {
        channels: deduplicated,
        source_stats,
        geo_blocked: geo_manager.playlists(),
        elapsed,
    })
}

/// Result of building a playlist
pub struct PlaylistBuildResult {
    /// Unique live channels
    pub channels: Vec<Channel>,
    /// Source statistics
    pub source_stats: HashMap<String, SourceStat>,
    pub geo_blocked: HashMap<String, Vec<String>>,
    /// Build duration
    pub elapsed: Duration,
}
