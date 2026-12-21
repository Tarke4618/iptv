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
pub mod identity;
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
use sha2::{Digest, Sha256};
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
async fn atomic_write(path: &Path, content: impl AsRef<[u8]> + Send + 'static) -> Result<()> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(content.as_ref())?;
        temp.persist(&path)
            .with_context(|| format!("Cannot update {}", path.display()))?;
        Ok(())
    })
    .await?
}

fn fingerprint(value: &[u8]) -> String {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    URL_SAFE_NO_PAD.encode(&Sha256::digest(value)[..16])
}

pub fn checksum(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

#[derive(Default, serde::Serialize)]
pub struct BuildMetrics {
    pub candidates: usize,
    pub checked: usize,
    pub live: usize,
    pub skipped: usize,
    pub cached_feeds: usize,
    pub import_ms: u64,
    pub verify_ms: u64,
    pub peak_workers: usize,
    pub discovered_urls: usize,
    pub recovered_urls: usize,
    pub restricted: usize,
    pub throttled: usize,
    pub missing: usize,
    pub repaired: usize,
    pub backup_candidates: usize,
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
    progress("Discovering stations and importing playlists");
    let parser = M3UParser::new(config.clone())
        .with_directory_cache(root.join("cache/source_directories"), !options.dry_run)
        .with_feed_cache(root.join("cache/feeds"));
    let crawler = EjaTvCrawler::new(config.clone(), classifier.clone());
    let (mut channels, inventory) = parser
        .collect_parallel(
            &classifier,
            config.iptv_org_streams && !options.feeds_only,
            async {
                if options.feeds_only {
                    Ok(Vec::new())
                } else {
                    crawler.crawl_all().await
                }
            },
        )
        .await?;
    for channel in &mut channels {
        classifier.enrich_channel(channel);
    }
    let mut corrections = config.station_overrides.clone();
    for fix in corrections.values_mut() {
        fix.language = classifier.normalize_language(&fix.language);
    }
    identity::prepare(&mut channels, &corrections, config.deduplicate_channels);
    let mut metrics = BuildMetrics {
        import_ms: start_time.elapsed().as_millis() as u64,
        cached_feeds: parser.cache_hits(),
        ..Default::default()
    };
    drop(parser);
    drop(crawler);
    if let Some(verifier) = verifier {
        let before = channels.len();
        channels.retain(|ch| !health_cache.should_skip(&ch.stream_url));
        metrics.skipped = before - channels.len();
        metrics.candidates = channels.len();
        progress(&format!(
            "Checking {} streams (up to {} seconds)",
            channels.len(),
            config.max_verify_seconds
        ));
        let start = std::time::Instant::now();
        channels = verifier
            .verify_measured(
                channels,
                health_cache.clone(),
                geo_manager.clone(),
                &mut metrics,
                &progress,
            )
            .await?;
        metrics.verify_ms = start.elapsed().as_millis() as u64;
        metrics.live = channels.len();
        for ch in &mut channels {
            for track in &mut ch.audio_tracks {
                if !track.language.is_empty() {
                    track.language = classifier.normalize_language(&track.language);
                }
            }
        }
    }
    drop(classifier);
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
            .with_metrics(metrics)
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
