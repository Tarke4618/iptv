use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{StreamExt, stream};
use regex::Regex;
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use tracing::{info, warn};
use url::Url;

use super::{M3UParser, read_text};
use crate::config::ExternalSource;
use crate::language_classifier::LanguageClassifier;
use crate::models::{Channel, SourceStat};

const MAX_FEEDS_PER_DIRECTORY: usize = 384;
const CONCURRENT_FEEDS: usize = if cfg!(target_os = "android") { 4 } else { 10 };

/// Directory membership can be reused when a directory temporarily goes offline.
#[derive(Serialize, Deserialize)]
struct DirectoryListing {
    directory: Url,
    feeds: Vec<Url>,
}

impl DirectoryListing {
    fn save(&self, path: &Path) -> Result<()> {
        let parent = path.parent().context("missing directory cache parent")?;
        fs::create_dir_all(parent)?;
        let mut tmp = NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(tmp.as_file_mut(), self)?;
        tmp.persist(path)?;
        Ok(())
    }
}

impl M3UParser {
    async fn fetch_directory(&self, directory: &Url) -> Result<DirectoryListing> {
        let mut request = self.client.get(directory.clone());
        if directory
            .as_str()
            .starts_with("https://api.github.com/repos/")
            && let Ok(token) = std::env::var("GITHUB_TOKEN")
            && !token.is_empty()
        {
            request = request.bearer_auth(token);
        }
        let response = request.send().await?.error_for_status()?;
        let base = response.url().clone();
        let body = read_text(response, 2 * 1024 * 1024).await?;
        let urls = directory_urls(&base, &body)?;
        ensure!(!urls.is_empty(), "directory returned no playlist links");
        Ok(DirectoryListing {
            directory: directory.clone(),
            feeds: urls.into_iter().take(MAX_FEEDS_PER_DIRECTORY).collect(),
        })
    }

    async fn discover(&self, directory: &ExternalSource) -> Result<Vec<ExternalSource>> {
        let url = Url::parse(&directory.url)?;
        let cache_key = URL_SAFE_NO_PAD.encode(Sha256::digest(url.as_str().as_bytes()));
        let path = self.directory_cache.join(format!("{cache_key}.json"));
        let listing = match self.fetch_directory(&url).await {
            Ok(listing) => {
                if self.write_cache
                    && let Err(e) = listing.save(&path)
                {
                    warn!("Could not cache directory '{}': {e}", directory.name);
                }
                info!(
                    "{}: {} published playlist URLs",
                    directory.name,
                    listing.feeds.len()
                );
                listing
            }
            Err(error) => {
                let bytes = fs::read(&path)
                    .with_context(|| format!("{error}; no readable directory cache"))?;
                let cached: DirectoryListing = serde_json::from_slice(&bytes)
                    .with_context(|| format!("{error}; invalid directory cache"))?;
                ensure!(
                    cached.directory == url
                        && !cached.feeds.is_empty()
                        && cached.feeds.len() <= MAX_FEEDS_PER_DIRECTORY
                        && cached
                            .feeds
                            .iter()
                            .all(|u| matches!(u.scheme(), "https" | "http")),
                    "{error}; invalid cached listing for {url}"
                );
                warn!(
                    "{}: using {} cached feed URLs after directory failure: {error}",
                    directory.name,
                    cached.feeds.len()
                );
                cached
            }
        };
        Ok(listing
            .feeds
            .into_iter()
            .map(|url| ExternalSource {
                name: format!(
                    "{}: {}",
                    directory.name,
                    url.path_segments()
                        .and_then(|mut parts| parts.next_back())
                        .unwrap_or(url.path())
                ),
                url: url.into(),
                ..directory.clone()
            })
            .collect())
    }

    /// Resolve the same feed inventory for the source browser and the builder.
    pub async fn discover_feeds(&self) -> Vec<ExternalSource> {
        let mut feeds = self.config.external_m3u_sources.clone();
        let mut directories = stream::iter(self.config.playlist_directories.clone())
            .map(|directory| async move {
                let result = self.discover(&directory).await;
                (directory, result)
            })
            .buffered(4);
        while let Some((directory, result)) = directories.next().await {
            match result {
                Ok(discovered) => feeds.extend(discovered),
                Err(e) => warn!("Skipping directory '{}': {e}", directory.name),
            }
        }
        let mut seen = HashSet::new();
        feeds.retain(|s| seen.insert(s.url.clone()));
        feeds
    }

    /// Fetch configured and discovered feeds, then merge by stream URL before verification.
    pub async fn collect_sources(
        &self,
        classifier: &LanguageClassifier,
        eja_channels: Vec<Channel>,
    ) -> (Vec<Channel>, SourceInventory) {
        self.collect_parallel(classifier, false, async { Ok(eja_channels) })
            .await
            .expect("preloaded channels")
    }

    pub(crate) async fn collect_parallel(
        &self,
        classifier: &LanguageClassifier,
        include_routes: bool,
        crawler: impl Future<Output = Result<Vec<Channel>>>,
    ) -> Result<(Vec<Channel>, SourceInventory)> {
        let import = async {
            let feeds = self.discover_feeds().await;
            let mut channels = HashMap::new();
            let mut inventory = SourceInventory::default();
            // A slow publisher must not block other downloads. Reorder completed
            // batches only at merge time, where configuration precedence matters.
            let mut pending = std::collections::BTreeMap::new();
            let mut next = 0;
            let mut results = stream::iter(feeds.into_iter().enumerate())
                .map(|(i, feed)| async move {
                    let result = self.parse_source(&feed, classifier).await;
                    (i, feed, result)
                })
                .buffer_unordered(CONCURRENT_FEEDS);
            while let Some((i, feed, result)) = results.next().await {
                let rows = result.unwrap_or_else(|e| {
                    warn!("Skipping feed '{}': {e}", feed.name);
                    Vec::new()
                });
                pending.insert(i, (feed, rows));
                while let Some((feed, imported)) = pending.remove(&next) {
                    inventory.record(feed.name, feed.url, imported, &mut channels);
                    next += 1;
                }
            }
            (channels, inventory)
        };
        let routes = async {
            if !include_routes {
                return Vec::new();
            }
            crate::IPTVOrgCatalog::streams(self.config.skip_raw_ip_streams)
                .await
                .unwrap_or_else(|e| {
                    warn!("Structured stream directory unavailable: {e}");
                    Vec::new()
                })
        };
        let ((feeds, mut inventory), eja_channels, mut routes) =
            tokio::join!(import, crawler, routes);
        let mut channels = HashMap::with_capacity(feeds.len());
        inventory.record(
            "eja.tv".into(),
            "https://eja.tv/".into(),
            eja_channels.unwrap_or_else(|e| {
                warn!("EJA unavailable: {e}");
                Vec::new()
            }),
            &mut channels,
        );
        for (url, ch) in feeds {
            channels
                .entry(url)
                .and_modify(|old| old.merge(&ch))
                .or_insert(ch);
        }
        if include_routes {
            for ch in &mut routes {
                if let Some(existing) = channels.get(&ch.stream_url) {
                    ch.language.clone_from(&existing.language);
                } else {
                    classifier.classify_channel(ch);
                }
            }
            self.filter_languages(&mut routes);
            inventory.record(
                "IPTV-org stream directory".into(),
                "https://iptv-org.github.io/api/streams.json".into(),
                routes,
                &mut channels,
            );
        }

        let mut channels: Vec<_> = channels.into_values().collect();
        // The verifier round-robins hosts, retaining this order within each host.
        channels.sort_unstable_by(|a, b| {
            candidate_rank(b)
                .cmp(&candidate_rank(a))
                .then_with(|| a.stream_url.cmp(&b.stream_url))
        });
        Ok((channels, inventory))
    }
}

fn candidate_rank(ch: &Channel) -> (bool, bool, bool, bool) {
    let path = ch.stream_url.split(['?', '#']).next().unwrap_or_default();
    (
        path.rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("m3u8")),
        !ch.tvg_id.is_empty(),
        !ch.logo.is_empty(),
        ch.stream_url.starts_with("https://"),
    )
}

fn playlist_url(base: &Url, link: &str) -> Option<Url> {
    let mut url = base.join(link.trim()).ok()?;
    let path = url.path().to_ascii_lowercase();
    if !matches!(url.scheme(), "http" | "https")
        || url.origin() != base.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || !(path.ends_with(".m3u") || path.ends_with(".m3u8"))
    {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn directory_urls(base: &Url, body: &str) -> Result<BTreeSet<Url>> {
    if base.host_str() == Some("api.github.com") {
        // Only take published files from this repository's Contents API response.
        let parts: Vec<_> = base.path().trim_matches('/').split('/').collect();
        ensure!(
            parts.len() >= 4 && parts[0] == "repos" && parts[3] == "contents",
            "expected GitHub contents URL"
        );
        let raw_base = Url::parse(&format!(
            "https://raw.githubusercontent.com/{}/{}/",
            parts[1], parts[2]
        ))?;
        #[derive(Deserialize)]
        struct File {
            #[serde(rename = "type")]
            kind: String,
            download_url: Option<String>,
        }
        let files: Vec<File> = serde_json::from_str(body)?;
        return Ok(files
            .into_iter()
            .filter(|f| f.kind == "file")
            .filter_map(|f| {
                let url = playlist_url(&raw_base, &f.download_url?)?;
                url.path().starts_with(raw_base.path()).then_some(url)
            })
            .collect());
    }

    let html = Html::parse_document(body);
    let links = Selector::parse("a[href]").unwrap();
    let mut urls: BTreeSet<_> = html
        .select(&links)
        .filter_map(|a| playlist_url(base, a.attr("href")?))
        .collect();
    // Some publishers (notably APSATTV) print URLs as plain text instead of anchors.
    static PLAIN_URL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"https?://[^\s<>"']+"#).unwrap());
    for text in html.root_element().text() {
        urls.extend(
            PLAIN_URL
                .find_iter(text)
                .filter_map(|m| playlist_url(base, m.as_str().trim_end_matches(['.', ',', ')']))),
        );
    }
    Ok(urls)
}

#[derive(Default)]
pub struct SourceInventory {
    feeds: Vec<(String, String, HashSet<String>)>,
}

impl SourceInventory {
    fn record(
        &mut self,
        name: String,
        url: String,
        batch: Vec<Channel>,
        merged: &mut HashMap<String, Channel>,
    ) {
        let mut candidates = HashSet::new();
        for mut ch in batch {
            // The directory's attribution marker alone isn't another backup.
            // Retain it on new URLs; never strip signed or other query fields.
            if url.starts_with("https://www.m3u.cl/")
                && let Some(bare) = ch.stream_url.strip_suffix("?PlaylistM3UCL")
                && merged.contains_key(bare)
            {
                ch.stream_url = bare.to_owned();
            }
            candidates.insert(ch.stream_url.clone());
            merged
                .entry(ch.stream_url.clone())
                .and_modify(|existing| existing.merge(&ch))
                .or_insert(ch);
        }
        self.feeds.push((name, url, candidates));
    }

    /// Credit each feed that supplied a verified stream, even when several share the URL.
    pub fn stats(
        self,
        verified: &[Channel],
        verification_enabled: bool,
    ) -> HashMap<String, SourceStat> {
        let mut providers_per_url = HashMap::<&str, usize>::new();
        if verification_enabled {
            providers_per_url.extend(verified.iter().map(|ch| (ch.stream_url.as_str(), 0)));
            for (_, _, candidates) in &self.feeds {
                for url in candidates {
                    if let Some(count) = providers_per_url.get_mut(url.as_str()) {
                        *count += 1;
                    }
                }
            }
        }
        let mut stats = HashMap::new();
        for (mut name, url, candidates) in self.feeds {
            if stats.contains_key(&name) {
                name = format!("{name} ({url})");
            }
            let imported = candidates.len();
            let mut alive = 0;
            let mut exclusive = 0;
            for url in candidates {
                if let Some(&providers) = providers_per_url.get(url.as_str()) {
                    alive += 1;
                    if providers == 1 {
                        exclusive += 1;
                    }
                }
            }
            let verified_percent =
                (verification_enabled && imported > 0).then(|| (100 * alive / imported) as u8);
            stats.insert(
                name.clone(),
                SourceStat {
                    source: name,
                    url,
                    alive,
                    imported,
                    exclusive_verified: verification_enabled.then_some(exclusive),
                    verified_percent,
                },
            );
        }
        stats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, IPTVOrgCatalog};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    #[test]
    fn github_directory_only_accepts_playlists_in_the_published_repository() {
        let base =
            Url::parse("https://api.github.com/repos/Free-TV/IPTV/contents/playlists").unwrap();
        let files = r#"[
            {"type":"file","download_url":"https://raw.githubusercontent.com/Free-TV/IPTV/master/playlists/news.m3u8"},
            {"type":"file","download_url":"https://raw.githubusercontent.com/Other/IPTV/main/other.m3u"},
            {"type":"dir","download_url":null},
            {"type":"file","download_url":"https://raw.githubusercontent.com/Free-TV/IPTV/master/README.md"}
        ]"#;
        let urls = directory_urls(&base, files).unwrap();
        assert_eq!(urls.len(), 1);
        assert!(urls.first().unwrap().path().ends_with("/news.m3u8"));
    }

    #[tokio::test]
    async fn imports_directory_feeds_once_and_credits_shared_verified_urls() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let page = format!(
            r#"<a href="/one.m3u#section">One</a> {base}/two.m3u
            <a href="https://other.invalid/out.m3u">Other site</a>"#
        );
        let server_task = tokio::spawn(async move {
            let mut requests = Vec::new();
            let mut directory_reads = 0;
            loop {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut socket)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let path = line.split_whitespace().nth(1).unwrap();
                let (status, body) = match path {
                    "/index" => {
                        directory_reads += 1;
                        match directory_reads {
                            1 => ("200 OK", page.as_str()),
                            3 => ("200 OK", "<html>No links available</html>"),
                            4 => ("200 OK", r#"<a href="/two.m3u">Two</a>"#),
                            _ => ("403 Forbidden", ""),
                        }
                    }
                    "/one.m3u" => (
                        "200 OK",
                        "#EXTM3U\n#EXTINF:-1,Shared News\n/live.m3u8\n#EXTINF:-1,Duplicate\n/live.m3u8\n#EXTINF:-1,Extensionless TV\n/live\n",
                    ),
                    "/two.m3u" if directory_reads == 1 => {
                        ("200 OK", "#EXTM3U\n#EXTINF:-1,Shared News\n/live.m3u8\n")
                    }
                    "/two.m3u" => (
                        "200 OK",
                        "#EXTM3U\n#EXTINF:-1,Shared News\n/live.m3u8\n#EXTINF:-1,New News\n/new.m3u8\n",
                    ),
                    "/dead.m3u" | "/other-directory" => ("404 Not Found", ""),
                    "/done" => break,
                    _ => panic!("unexpected request {path}"),
                };
                requests.push(path.to_owned());
                socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
            requests
        });
        let feed = |name: &str, path: &str| ExternalSource {
            name: name.into(),
            url: format!("{base}/{path}"),
            always_keep: true,
            default_country: "Canada".into(),
            default_language: "English".into(),
            ..Default::default()
        };
        let mut config: Config = serde_json::from_str(include_str!("../../config.json")).unwrap();
        config.skip_raw_ip_streams = false;
        config.external_m3u_sources = vec![feed("One", "one.m3u"), feed("Dead", "dead.m3u")];
        config.playlist_directories = vec![feed("Directory", "index")];
        let classifier = LanguageClassifier::new(&IPTVOrgCatalog::default());
        let cache = tempfile::tempdir().unwrap();
        let mut parser = M3UParser::new(config.clone());
        parser.directory_cache = cache.path().into();
        let (channels, inventory) = parser.collect_sources(&classifier, Vec::new()).await;
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].stream_url, format!("{base}/live.m3u8"));
        assert_eq!(channels[0].country, "Canada");
        let stats = inventory.stats(&channels[..1], true);
        assert_eq!(
            (stats["One"].imported, stats["One"].verified_percent),
            (2, Some(50))
        );
        assert_eq!(stats["Directory: two.m3u"].verified_percent, Some(100));
        assert_eq!(stats["Directory: two.m3u"].exclusive_verified, Some(0));
        assert_eq!(stats["Dead"].verified_percent, None);

        // A fresh process sees the cached listing after a 403 but imports today's feed contents.
        let mut parser = M3UParser::new(config);
        parser.directory_cache = cache.path().into();
        let (channels, inventory) = parser.collect_sources(&classifier, Vec::new()).await;
        assert_eq!(channels.len(), 3);
        let stats = inventory.stats(&channels, true);
        assert_eq!(stats["One"].alive, 2);
        assert_eq!(stats["One"].exclusive_verified, Some(1));
        assert_eq!(stats["Directory: two.m3u"].exclusive_verified, Some(1));
        let directory = &parser.config.playlist_directories[0];
        assert_eq!(parser.discover(directory).await.unwrap().len(), 2); // Empty 200
        assert_eq!(parser.discover(directory).await.unwrap().len(), 1); // Publisher removed one
        assert_eq!(parser.discover(directory).await.unwrap().len(), 1); // Another 403
        assert!(
            parser
                .discover(&feed("Directory", "other-directory"))
                .await
                .is_err()
        );
        let _ = parser.client.get(format!("{base}/done")).send().await;
        let mut requests = server_task.await.unwrap();
        requests.sort();
        assert_eq!(
            requests,
            [
                "/dead.m3u",
                "/dead.m3u",
                "/index",
                "/index",
                "/index",
                "/index",
                "/index",
                "/one.m3u",
                "/one.m3u",
                "/other-directory",
                "/two.m3u",
                "/two.m3u"
            ]
        );
    }
}
