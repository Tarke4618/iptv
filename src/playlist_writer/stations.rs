//! Small, portable station index for the apps. One row per channel, with its
//! mirrors in playback order. Avoid parsing several MB of EXTINF on the UI thread.
use crate::{Channel, atomic_write, fingerprint};
use anyhow::Result;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::{BufReader, Read},
    path::Path,
};

#[derive(Serialize)]
pub(super) struct Bundle {
    count: usize,
    bytes: usize,
    sha256: String,
    with_backups: usize,
    multiple_hosts: usize,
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
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    audio: BTreeSet<&'a str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    probe_telugu: bool,
    prefer_low: bool,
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
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    aliases: BTreeSet<String>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    previous: BTreeSet<String>,
}

// Read just the fields needed for continuity. A provider can change a title,
// add a TVG ID, or correct a language between two visits to the app.
#[derive(Deserialize)]
struct PriorStation {
    id: String,
    tvg: String,
    streams: Vec<PriorStream>,
    #[serde(default)]
    previous: Vec<String>,
}

#[derive(Deserialize)]
struct PriorStream {
    url: String,
}

fn redirect(redirects: &mut HashMap<String, Option<String>>, old: &str, id: &str) {
    redirects
        .entry(old.into())
        .and_modify(|target| {
            if target.as_deref() != Some(id) {
                *target = None;
            }
        })
        .or_insert_with(|| Some(id.into()));
}

fn carry_redirects(
    previous: Vec<PriorStation>,
    stations: &BTreeMap<String, Station<'_>>,
    redirects: &mut HashMap<String, Option<String>>,
) {
    let routes: HashMap<_, _> = stations
        .values()
        .flat_map(|row| row.streams.iter().map(move |s| (s.url, row)))
        .collect();
    for old in previous {
        if !stations.contains_key(&old.id)
            && let Some(key) = crate::identity::guide_key(&old.tvg)
        {
            // A reused URL alone isn't evidence of identity. Require the same
            // edition and reject a split into more than one new station.
            for route in &old.streams {
                if let Some(row) = routes.get(route.url.as_str())
                    && crate::identity::guide_key(row.tvg).as_ref() == Some(&key)
                {
                    redirect(redirects, &old.id, &row.id);
                }
            }
        }
        let target = if stations.contains_key(&old.id) {
            old.id
        } else if let Some(Some(id)) = redirects.get(&old.id) {
            id.clone()
        } else {
            continue;
        };
        for alias in old.previous {
            redirect(redirects, &alias, &target);
        }
    }
}

pub(super) async fn write(
    root: &Path,
    main: &[Channel],
    extra: &[Channel],
    grouped: bool,
) -> Result<Bundle> {
    let mut stations = BTreeMap::new();
    let mut redirects = HashMap::new();
    for ch in main.iter().chain(extra) {
        let key = ch.dedup_key();
        let key = if !grouped || key.is_empty() {
            &ch.stream_url
        } else {
            &key
        };
        let id = if ch.station.id.is_empty() {
            fingerprint(format!("{key}\0{}\0{}", ch.language, ch.country).as_bytes())
        } else {
            ch.station.id.clone()
        };
        if !ch.station.legacy.is_empty() {
            redirect(&mut redirects, &ch.station.legacy, &id);
        }
        let station = stations.entry(id.clone()).or_insert_with(|| Station {
            id,
            name: &ch.name,
            tvg: &ch.tvg_id,
            language: &ch.language,
            country: &ch.country,
            category: &ch.category,
            logo: &ch.logo,
            streams: Vec::new(),
            aliases: BTreeSet::new(),
            previous: BTreeSet::new(),
        });
        for name in ch
            .station
            .aliases
            .iter()
            .map(String::as_str)
            .chain([station.name])
        {
            if name != station.name {
                station.aliases.insert(name.to_owned());
            }
            let latin = crate::identity::latin(name);
            if !latin.is_empty() {
                station.aliases.insert(latin);
            }
        }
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
            audio: ch
                .audio_tracks
                .iter()
                .map(|t| {
                    if t.language.is_empty() {
                        t.name.as_str()
                    } else {
                        t.language.as_str()
                    }
                })
                .filter(|s| !s.is_empty())
                .collect(),
            prefer_low: ch.station.prefer_low,
            probe_telugu: ch.probe_telugu || (ch.explicit_telugu && ch.language != "Telugu"),
        });
    }
    let path = root.join("channels.json.gz");
    if grouped && let Ok(bytes) = tokio::fs::read(&path).await {
        let data = BufReader::new(GzDecoder::new(&bytes[..]).take(96 * 1024 * 1024));
        if let Ok(previous) = serde_json::from_reader(data) {
            carry_redirects(previous, &stations, &mut redirects);
        }
    }
    for (old, id) in redirects {
        if let Some(id) = id
            && !stations.contains_key(&old)
            && let Some(row) = stations.get_mut(&id)
        {
            row.previous.insert(old);
        }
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
        with_backups: rows.iter().filter(|r| r.streams.len() > 1).count(),
        multiple_hosts: rows
            .iter()
            .filter(|r| {
                r.streams.len() > 1
                    && r.streams
                        .iter()
                        .filter_map(|s| url::Url::parse(s.url).ok()?.host_str().map(str::to_owned))
                        .collect::<BTreeSet<_>>()
                        .len()
                        > 1
            })
            .count(),
    };
    atomic_write(&path, bytes).await?;
    Ok(bundle)
}
