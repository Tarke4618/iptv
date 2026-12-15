//! Small, portable station index for the apps. One row per channel, with its
//! mirrors in playback order. Avoid parsing several MB of EXTINF on the UI thread.
use crate::{Channel, atomic_write, fingerprint};
use anyhow::Result;
use flate2::{Compression, write::GzEncoder};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};

#[derive(Serialize)]
pub(super) struct Bundle {
    count: usize,
    bytes: usize,
    sha256: String,
}

#[derive(Serialize)]
struct Stream<'a> {
    url: &'a str,
    source: &'a str,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    headers: BTreeMap<&'a str, &'a str>,
    height: u32,
    checks: u8,
    successes: u8,
    score: u8,
    latency: u64,
}

#[derive(Serialize)]
struct Station<'a> {
    id: String,
    name: &'a str,
    tvg: &'a str,
    language: &'a str,
    country: &'a str,
    category: &'a str,
    logo: &'a str,
    streams: Vec<Stream<'a>>,
}

pub(super) async fn write(
    root: &Path,
    main: &[Channel],
    extra: &[Channel],
    grouped: bool,
) -> Result<Bundle> {
    let mut stations = BTreeMap::new();
    for ch in main.iter().chain(extra) {
        let key = ch.dedup_key();
        let key = if !grouped || key.is_empty() {
            &ch.stream_url
        } else {
            &key
        };
        let id = fingerprint(format!("{key}\0{}\0{}", ch.language, ch.country).as_bytes());
        let station = stations.entry(id.clone()).or_insert_with(|| Station {
            id,
            name: &ch.name,
            tvg: &ch.tvg_id,
            language: &ch.language,
            country: &ch.country,
            category: &ch.category,
            logo: &ch.logo,
            streams: Vec::new(),
        });
        let headers = ch
            .extra_headers
            .iter()
            .filter_map(|(k, v)| {
                (matches!(k.as_str(), "Referer" | "User-Agent" | "Origin" | "Cookie")
                    && !v.contains(['\r', '\n', '\0']))
                .then_some((k.as_str(), v.as_str()))
            })
            .collect();
        station.streams.push(Stream {
            url: &ch.stream_url,
            source: &ch.source_name,
            headers,
            height: ch.height,
            checks: ch.health.map_or(0, |s| s.checks),
            successes: ch.health.map_or(0, |s| s.successes),
            score: ch.health.map_or(0, |s| s.percent()),
            latency: ch.health.map_or(ch.latency_ms, |s| s.latency as u64),
        });
    }
    let mut rows: Vec<_> = stations.into_values().collect();
    rows.sort_by_cached_key(|row| row.name.to_lowercase());
    let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
    serde_json::to_writer(&mut gz, &rows)?;
    let bytes = gz.finish()?;
    let bundle = Bundle {
        count: rows.len(),
        bytes: bytes.len(),
        sha256: crate::checksum(&bytes),
    };
    atomic_write(&root.join("channels.json.gz"), bytes).await?;
    Ok(bundle)
}
