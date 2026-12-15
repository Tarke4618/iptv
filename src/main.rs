//! IPTV Aggregator CLI. Uses the same pipeline as the desktop and Android apps.
use anyhow::Result;
use clap::Parser;
use iptv_aggregator::{BuildOptions, Config, run_build};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tracing::info;

#[cfg(feature = "mimalloc")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Config file (defaults to ./config.json, then the built-in feed list)
    #[arg(short, long)]
    config: Option<PathBuf>,
    /// Directory containing playlists/ and cache/
    #[arg(short, long, default_value = ".")]
    output_dir: PathBuf,
    /// Run without writing any files or changing caches
    #[arg(long)]
    dry_run: bool,
    /// Import without checking streams; label the output as unverified
    #[arg(long)]
    no_verify: bool,
    /// Use only configured M3U feeds and directories; skip the catalog and EJA.tv
    #[arg(long)]
    feeds_only: bool,
    /// Also generate README.md in the output directory
    #[arg(long)]
    write_readme: bool,
    /// Verification time budget in seconds
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    max_verify_seconds: Option<u64>,
    /// Maximum concurrent checks
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    max_workers: Option<u32>,
    #[arg(short, long)]
    verbose: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    tracing_subscriber::fmt()
        .with_env_filter(if args.verbose { "debug" } else { "info" })
        .init();

    let mut config = match args.config.as_deref() {
        Some(path) => Config::load(path).await?,
        None if Path::new("config.json").try_exists()? => {
            Config::load(Path::new("config.json")).await?
        }
        None => Config::bundled()?,
    };
    if let Some(max) = args.max_workers {
        config.max_workers = max as usize;
    }
    if let Some(seconds) = args.max_verify_seconds {
        config.max_verify_seconds = seconds;
    }
    config.verify_streams &= !args.no_verify;
    let verified = config.verify_streams;
    let options = BuildOptions {
        output_dir: args.output_dir,
        dry_run: args.dry_run,
        feeds_only: args.feeds_only,
        write_readme: args.write_readme,
    };
    let result = run_build(config, options, None, |phase| info!("{phase}")).await?;
    let label = if verified { "verified" } else { "unverified" };
    println!(
        "IPTV Aggregator {}: {} {label} streams in {:.1}s",
        env!("CARGO_PKG_VERSION"),
        result.channels.len(),
        result.elapsed.as_secs_f32()
    );
    let mut languages = BTreeMap::new();
    let mut countries = BTreeMap::new();
    for ch in &result.channels {
        *languages.entry(&ch.language).or_insert(0) += 1;
        *countries.entry(&ch.country).or_insert(0) += 1;
    }
    println!("Languages: {languages:?}");
    println!("Countries: {countries:?}");
    for (country, urls) in result.geo_blocked {
        println!("{country}: {} restricted streams", urls.len());
    }
    let mut stats: Vec<_> = result.source_stats.into_values().collect();
    stats.sort_by(|a, b| a.source.cmp(&b.source));
    for stat in stats {
        let live = if verified {
            format!(" ({} verified)", stat.alive)
        } else {
            String::new()
        };
        println!("{}: {} imported{live}", stat.source, stat.imported);
    }
    Ok(())
}
