use anyhow::{Result, ensure};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::path::Path;
use std::sync::LazyLock;
use std::time::Instant;
mod stations;

use crate::{
    BuildOptions, Channel, Config, GeoBlockedManager, LanguageClassifier, SourceStat, atomic_write,
};

pub const PUBLIC_ROOT: &str = "https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/";

pub struct PlaylistWriter {
    config: Config,
    metrics: crate::BuildMetrics,
}

#[derive(Serialize)]
struct Playlist {
    title: String,
    path: String,
    url: String,
    count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    backups_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    backups_count: Option<usize>,
}

impl Playlist {
    fn new(title: &str, path: String, count: usize) -> Self {
        Self {
            title: title.to_owned(),
            url: format!("{PUBLIC_ROOT}{path}"),
            path,
            count,
            backups_url: None,
            backups_count: None,
        }
    }
}

type Listings = BTreeMap<String, Playlist>;

#[derive(Serialize)]
struct Index<'a> {
    version: &'static str,
    generated_at: chrono::DateTime<chrono::Utc>,
    verified: bool,
    total_channels: usize,
    stations: stations::Bundle,
    metrics: &'a crate::BuildMetrics,
    languages: Listings,
    countries: Listings,
    categories: Listings,
    searches: Listings,
    special: Listings,
    geoblocked: Listings,
    sources: BTreeMap<&'a str, &'a SourceStat>,
}

// Group by the actual on-disk slug, not the publisher's capitalization or punctuation.
// Otherwise "News" and "NEWS" overwrite one another while claiming separate counts.
#[derive(Default)]
struct Group<'a> {
    title: String,
    main: Vec<&'a Channel>,
    extra: Vec<&'a Channel>,
}

type Groups<'a> = BTreeMap<String, Group<'a>>;

fn add<'a>(groups: &mut Groups<'a>, name: &str, ch: &'a Channel, extra: bool) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    let group = groups.entry(safe_filename(name)).or_default();
    let title = ["News", "Movies", "Music", "Sports"]
        .into_iter()
        .find(|title| name.eq_ignore_ascii_case(title))
        .unwrap_or(name);
    if group.title.is_empty() || title < group.title.as_str() {
        group.title = title.into();
    }
    if extra {
        group.extra.push(ch);
    } else {
        group.main.push(ch);
    }
}

impl PlaylistWriter {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            metrics: Default::default(),
        }
    }

    pub(crate) fn with_metrics(mut self, metrics: crate::BuildMetrics) -> Self {
        self.metrics = metrics;
        self
    }

    pub async fn write_all(
        &self,
        channels: &[Channel],
        source_stats: &HashMap<String, SourceStat>,
        _lang_classifier: &LanguageClassifier,
        geo_manager: &GeoBlockedManager,
        config: &Config,
    ) -> Result<()> {
        let options = BuildOptions {
            write_readme: true,
            ..Default::default()
        };
        Self::new(config.clone())
            .write_build(
                channels,
                &[],
                source_stats,
                geo_manager,
                &options,
                Instant::now(),
            )
            .await
    }

    pub(crate) async fn write_build(
        &self,
        channels: &[Channel],
        extra: &[Channel],
        source_stats: &HashMap<String, SourceStat>,
        geo_manager: &GeoBlockedManager,
        options: &BuildOptions,
        start: Instant,
    ) -> Result<()> {
        ensure!(
            !channels.is_empty(),
            "Refusing to replace playlists with an empty build"
        );
        let root = options.output_dir.join("playlists");
        let mut languages = Groups::new();
        let mut countries = Groups::new();
        let mut categories = Groups::new();
        let mut searches = Groups::new();
        let terms: Vec<_> = self
            .config
            .custom_searches
            .iter()
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        let mut all: Vec<_> = channels.iter().collect();
        all.sort_by_cached_key(|ch| (ch.name.to_lowercase(), &ch.stream_url));
        let mut fast = Vec::new();
        let mut sports = Vec::new();
        let mut hd = Vec::new();
        let mut audio = Vec::new();
        let mut india = Vec::new();
        let mut telugu = Vec::new();
        let mut telugu_audio = Vec::new();
        let mut external = Vec::new();
        for &ch in &all {
            add(&mut languages, &ch.language, ch, false);
            add(&mut countries, &ch.country, ch, false);
            add(&mut categories, &ch.category, ch, false);
            let text = format!("{} {}", ch.name, ch.category).to_lowercase();
            for term in &terms {
                if text.contains(term) {
                    add(&mut searches, term, ch, false);
                }
            }
            if ch.is_external {
                external.push(ch);
            }
            if ch.country.eq_ignore_ascii_case("IN") || ch.country.eq_ignore_ascii_case("India") {
                india.push(ch);
            }
            if ch.language == "Telugu" {
                telugu.push(ch);
                if ch.audio_tracks.len() > 1 {
                    telugu_audio.push(ch);
                }
            }
            // Preserve the combined URL and include each explicit subcategory too.
            if ch.category.contains([';', ',']) {
                for category in ch.category.split([';', ',']) {
                    add(&mut categories, category, ch, false);
                }
            }
            if ch.is_fast {
                fast.push(ch);
            }
            if is_sports_channel(ch) {
                sports.push(ch);
            }
            if ch.height >= 720 {
                hd.push(ch);
            }
            if ch.audio_tracks.len() > 1 {
                audio.push(ch);
            }
        }
        for ch in extra {
            add(&mut languages, &ch.language, ch, true);
        }

        let languages = self.write_groups(&root, "languages", languages).await?;
        let countries = self.write_groups(&root, "countries", countries).await?;
        let categories = self.write_groups(&root, "categories", categories).await?;
        let searches = self.write_groups(&root, "searches", searches).await?;
        let mut telugu_backups = telugu.clone();
        telugu_backups.extend(extra.iter().filter(|ch| ch.language == "Telugu"));
        let mut special = Listings::new();
        for (key, title, list) in [
            ("external_verified", "External Feeds", external),
            ("india_all", "India", india),
            ("telugu_hub", "Telugu Hub", telugu),
            ("telugu_hub_backups", "Telugu Hub + Backups", telugu_backups),
            ("telugu_multi_audio", "Telugu Multi-Audio", telugu_audio),
            ("fast_movies_tv", "FAST Movies & Live TV", fast),
            ("sports_live", "Live Sports", sports),
            ("hd_1080p", "HD & 4K", hd),
            ("multi_audio", "Multi-Audio Tracks", audio),
        ] {
            let path = format!("special/{key}.m3u");
            let count = self.write_m3u(&root.join(&path), &list).await?;
            special.insert(key.into(), Playlist::new(title, path, count));
        }
        let total_channels = self.write_m3u(&root.join("all.m3u"), &all).await?;
        special.insert(
            "all".into(),
            Playlist::new("All Channels", "all.m3u".into(), total_channels),
        );
        all.extend(extra);
        let path = "special/with_backups.m3u";
        let count = self.write_m3u(&root.join(path), &all).await?;
        special.insert(
            "with_backups".into(),
            Playlist::new("All Channels + Backups", path.into(), count),
        );

        geo_manager.write_playlists().await?;
        let geoblocked = geo_manager
            .playlists()
            .into_iter()
            .map(|(country, urls)| {
                let path = format!("geoblocked/{}.m3u", country.to_lowercase());
                let playlist = Playlist::new(&country, path, urls.len());
                (country, playlist)
            })
            .collect();
        let index = Index {
            version: env!("CARGO_PKG_VERSION"),
            generated_at: chrono::Utc::now(),
            verified: self.config.verify_streams,
            total_channels,
            stations: stations::write(&root, channels, extra, self.config.deduplicate_channels)
                .await?,
            metrics: &self.metrics,
            languages,
            countries,
            categories,
            searches,
            special,
            geoblocked,
            sources: source_stats
                .iter()
                .map(|(name, stats)| (name.as_str(), stats))
                .collect(),
        };
        if options.write_readme {
            atomic_write(&options.output_dir.join("README.md"), index.readme()?).await?;
            // Keep the legacy health endpoint in sync with the same counts.
            let mut totals: BTreeMap<_, _> = index
                .special
                .iter()
                .map(|(k, p)| (k.as_str(), p.count))
                .collect();
            totals.insert("telugu_backups", index.special["telugu_hub_backups"].count);
            let ids = channels.iter().filter(|ch| !ch.tvg_id.is_empty()).count();
            totals.insert("epg_match_percent", ids * 100 / channels.len());
            let health = serde_json::json!({
                "engine": concat!("IPTV Aggregator Rust ", env!("CARGO_PKG_VERSION")),
                "elapsed_seconds": start.elapsed().as_secs(),
                "verified": index.verified,
                "last_synced_ist": (index.generated_at + chrono::Duration::minutes(330)).format("%d %b %Y, %I:%M %p IST").to_string(),
                "sources": index.sources.values().collect::<Vec<_>>(), "totals": totals
            });
            atomic_write(
                &root.join("health.json"),
                serde_json::to_string_pretty(&health)?,
            )
            .await?;
        }
        atomic_write(
            &root.join("index.json"),
            serde_json::to_string_pretty(&index)?,
        )
        .await
    }

    async fn write_groups(
        &self,
        root: &Path,
        folder: &str,
        groups: Groups<'_>,
    ) -> Result<Listings> {
        let mut listings = Listings::new();
        for (slug, mut group) in groups {
            let path = format!("{folder}/{slug}.m3u");
            let count = self.write_m3u(&root.join(&path), &group.main).await?;
            let mut row = Playlist::new(&group.title, path, count);
            if folder == "languages" {
                let backup = format!("{folder}/{slug}_backups.m3u");
                group.main.append(&mut group.extra);
                row.backups_count = Some(self.write_m3u(&root.join(&backup), &group.main).await?);
                row.backups_url = Some(format!("{PUBLIC_ROOT}{backup}"));
            }
            listings.insert(group.title, row);
        }
        Ok(listings)
    }

    async fn write_m3u(&self, path: &Path, channels: &[&Channel]) -> Result<usize> {
        let mut content = String::from("#EXTM3U");
        if !self.config.epg_urls.is_empty() {
            let epg = attribute(&self.config.epg_urls.join(","));
            write!(content, " url-tvg=\"{epg}\" x-tvg-url=\"{epg}\"")?;
        }
        content.push('\n');
        let mut seen = HashSet::new();
        for ch in channels {
            if !seen.insert(&ch.stream_url) {
                continue;
            }
            let id = if ch.tvg_id.is_empty() {
                generate_tvg_id(&ch.name)
            } else {
                attribute(&ch.tvg_id)
            };
            let group = if ch.category.is_empty() {
                &ch.country
            } else {
                &ch.category
            };
            write!(
                content,
                "#EXTINF:-1 tvg-id=\"{}\" tvg-name=\"{}\" tvg-logo=\"{}\" tvg-country=\"{}\" tvg-language=\"{}\" group-title=\"{}\",{}",
                id,
                attribute(&ch.name),
                attribute(&ch.logo),
                attribute(&ch.country),
                attribute(&ch.language),
                attribute(group),
                ch.name.replace(['\n', '\r'], " ")
            )?;
            if self.config.tag_stream_info && !ch.quality_tag.is_empty() {
                write!(content, " [{}]", attribute(&ch.quality_tag))?;
            }
            content.push('\n');
            let mut kodi = Vec::new();
            for (header, option) in [
                ("User-Agent", "user-agent"),
                ("Referer", "referrer"),
                ("Origin", "origin"),
                ("Cookie", "cookie"),
            ] {
                if let Some(value) = ch.extra_headers.get(header)
                    && !value.contains(['\r', '\n'])
                {
                    writeln!(content, "#EXTVLCOPT:http-{option}={value}")?;
                    kodi.push(format!("{header}={}", urlencoding::encode(value)));
                }
            }
            if !kodi.is_empty() {
                let headers = kodi.join("&");
                writeln!(
                    content,
                    "#EXTKODIPROP:inputstream.adaptive.manifest_headers={headers}"
                )?;
                writeln!(
                    content,
                    "#EXTKODIPROP:inputstream.adaptive.stream_headers={headers}"
                )?;
            }
            ensure!(!ch.stream_url.contains(['\r', '\n']), "Invalid stream URL");
            writeln!(content, "{}", ch.stream_url)?;
        }
        atomic_write(path, content).await?;
        Ok(seen.len())
    }
}

impl Index<'_> {
    fn readme(&self) -> Result<String> {
        let label = if self.verified {
            "Verified"
        } else {
            "Unverified"
        };
        let mut out = format!(
            "# {label} Multi-Source Global IPTV Playlists (Rust v{})\n\n**Last synced:** `{}` · **Streams:** `{}`\n\n",
            self.version,
            self.generated_at.format("%d %b %Y, %H:%M UTC"),
            self.total_channels
        );
        writeln!(
            out,
            "[All channels]({PUBLIC_ROOT}all.m3u) · [News]({PUBLIC_ROOT}categories/news.m3u) · [Performance & feed health](playlists/REPORT.md) · [Coverage history](playlists/coverage.json) · [App & CLI guide](GUIDE.md) · [Downloads](https://github.com/Tarke4618/iptv/releases/latest)\n"
        )?;
        for (heading, listings) in [
            ("By Language", &self.languages),
            ("By Country", &self.countries),
            ("Special Playlists", &self.special),
        ] {
            writeln!(
                out,
                "## {heading}\n\n| Playlist | {label} streams | Raw M3U | With backups |\n| :--- | ---: | :--- | :--- |"
            )?;
            for row in listings.values() {
                let backup = match (&row.backups_url, row.backups_count) {
                    (Some(url), Some(n)) => format!("[{n} streams]({url})"),
                    _ => "—".into(),
                };
                writeln!(
                    out,
                    "| {} | {} | [M3U]({}) | {backup} |",
                    row.title.replace('|', "\\|"),
                    row.count,
                    row.url
                )?;
            }
            out.push('\n');
        }
        out.push_str("## Source Statistics\n\n");
        if self.verified {
            out.push_str("Ranked by verified URLs supplied by no other feed before mirror grouping. Shared URLs count toward each source’s yield (verified / distinct imported URLs).\n\n");
        } else {
            out.push_str("Stream verification was disabled for this build.\n\n");
        }
        out.push_str("| Source | Exclusive verified URLs | Verified / Imported | Verified yield |\n| :--- | ---: | ---: | ---: |\n");
        let mut ranked: Vec<_> = self.sources.values().collect();
        ranked.sort_by_key(|s| {
            (
                Reverse(s.exclusive_verified),
                Reverse(s.verified_percent),
                Reverse(s.alive),
                &s.source,
            )
        });
        for stat in ranked {
            writeln!(
                out,
                "| [{}]({}) | {} | {} / {} | {} |",
                stat.source.replace('|', "\\|"),
                stat.url,
                stat.exclusive_verified
                    .map_or_else(|| "—".into(), |n| n.to_string()),
                if self.verified {
                    stat.alive.to_string()
                } else {
                    "—".into()
                },
                stat.imported,
                stat.verified_percent
                    .map_or_else(|| "—".into(), |n| format!("{n}%"))
            )?;
        }
        out.push_str("\n---\nGenerated by [IPTV Aggregator](https://github.com/Tarke4618/iptv). Refreshes are scheduled every 12 hours.\n");
        Ok(out)
    }
}

fn safe_filename(name: &str) -> String {
    static INVALID: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[^a-zA-Z0-9_-]+").unwrap());
    static RESERVED: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^(con|prn|aux|nul|com[1-9]|lpt[1-9])$").unwrap());
    let slug = INVALID.replace_all(name, "_").to_lowercase();
    if slug.trim_matches('_').is_empty() || slug.len() > 128 {
        use sha2::{Digest, Sha256};
        let hash = Sha256::digest(name.as_bytes());
        return format!(
            "group_{:016x}",
            u64::from_be_bytes(hash[..8].try_into().unwrap())
        );
    }
    if RESERVED.is_match(&slug) {
        format!("_{slug}")
    } else {
        slug
    }
}

fn attribute(s: &str) -> String {
    s.replace(['\n', '\r'], " ").replace('"', "&quot;")
}

fn generate_tvg_id(name: &str) -> String {
    static SEP: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[^\pL\pN\pM]+").unwrap());
    SEP.replace_all(&name.to_lowercase(), ".")
        .trim_matches('.')
        .to_owned()
}

fn is_sports_channel(ch: &Channel) -> bool {
    let blob = format!("{} {} {}", ch.name, ch.category, ch.source_name).to_lowercase();
    [
        "sport", "cricket", "football", "soccer", "tennis", "f1", "racing", "boxing", "ufc", "wwe",
        "espn", "dazn",
    ]
    .iter()
    .any(|kw| blob.contains(kw))
}
