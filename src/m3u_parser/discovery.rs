use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use anyhow::{Result, ensure};
use futures_util::{StreamExt, stream};
use regex::Regex;
use scraper::{Html, Selector};
use serde::Deserialize;
use tracing::{info, warn};
use url::Url;

use super::{M3UParser, read_text};
use crate::config::ExternalSource;
use crate::language_classifier::LanguageClassifier;
use crate::models::{Channel, SourceStat};

const MAX_FEEDS_PER_DIRECTORY: usize = 128;
const CONCURRENT_FEEDS: usize = 4;

impl M3UParser {
    async fn discover(&self, directory: &ExternalSource) -> Result<Vec<ExternalSource>> {
        let response = self
            .client
            .get(&directory.url)
            .send()
            .await?
            .error_for_status()?;
        let base = response.url().clone();
        let body = read_text(response, 2 * 1024 * 1024).await?;
        let urls = directory_urls(&base, &body)?;
        info!("{}: {} published playlist URLs", directory.name, urls.len());
        Ok(urls
            .into_iter()
            .take(MAX_FEEDS_PER_DIRECTORY)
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

    /// Fetch configured and discovered feeds, then merge by stream URL before verification.
    pub async fn collect_sources(
        &self,
        classifier: &LanguageClassifier,
        eja_channels: Vec<Channel>,
    ) -> (Vec<Channel>, SourceInventory) {
        let mut feeds = self.config.external_m3u_sources.clone();
        for directory in &self.config.playlist_directories {
            match self.discover(directory).await {
                Ok(discovered) => feeds.extend(discovered),
                Err(e) => warn!("Skipping directory '{}': {e}", directory.name),
            }
        }
        let mut seen = HashSet::new();
        feeds.retain(|s| seen.insert(s.url.clone()));

        let mut channels = HashMap::new();
        let mut inventory = SourceInventory::default();
        inventory.record(
            "eja.tv".into(),
            "https://eja.tv/".into(),
            eja_channels,
            &mut channels,
        );
        // Keep configuration order for metadata precedence, regardless of network latency.
        let mut results = stream::iter(feeds)
            .map(|feed| async move {
                let result = self.parse_source(&feed, classifier).await;
                (feed, result)
            })
            .buffered(CONCURRENT_FEEDS);
        while let Some((feed, result)) = results.next().await {
            let imported = result.unwrap_or_else(|e| {
                warn!("Skipping feed '{}': {e}", feed.name);
                Vec::new()
            });
            inventory.record(feed.name, feed.url, imported, &mut channels);
        }

        let mut channels: Vec<_> = channels.into_values().collect();
        // The verifier round-robins hosts, retaining this order within each host.
        channels.sort_unstable_by(|a, b| {
            candidate_rank(b)
                .cmp(&candidate_rank(a))
                .then_with(|| a.stream_url.cmp(&b.stream_url))
        });
        (channels, inventory)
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
        for ch in batch {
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
        let live: HashSet<&str> = verified.iter().map(|ch| ch.stream_url.as_str()).collect();
        let mut stats = HashMap::new();
        for (mut name, url, candidates) in self.feeds {
            if stats.contains_key(&name) {
                name = format!("{name} ({url})");
            }
            let imported = candidates.len();
            let alive = if verification_enabled {
                candidates
                    .iter()
                    .filter(|u| live.contains(u.as_str()))
                    .count()
            } else {
                0
            };
            let verified_percent =
                (verification_enabled && imported > 0).then(|| (100 * alive / imported) as u8);
            stats.insert(
                name.clone(),
                SourceStat {
                    source: name,
                    url,
                    alive,
                    imported,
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
            loop {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut line = String::new();
                BufReader::new(&mut socket)
                    .read_line(&mut line)
                    .await
                    .unwrap();
                let path = line.split_whitespace().nth(1).unwrap();
                let (status, body) = match path {
                    "/index" => ("200 OK", page.as_str()),
                    "/one.m3u" => (
                        "200 OK",
                        "#EXTM3U\n#EXTINF:-1,Shared News\n/live.m3u8\n#EXTINF:-1,Duplicate\n/live.m3u8\n#EXTINF:-1,Extensionless TV\n/live\n",
                    ),
                    "/two.m3u" => ("200 OK", "#EXTM3U\n#EXTINF:-1,Shared News\n/live.m3u8\n"),
                    "/dead.m3u" => ("404 Not Found", ""),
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
        let classifier = LanguageClassifier::new(&IPTVOrgCatalog {
            channels: HashMap::new(),
            logos: HashMap::new(),
        });
        let parser = M3UParser::new(config);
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
        assert_eq!(stats["Dead"].verified_percent, None);
        let _ = parser.client.get(format!("{base}/done")).send().await;
        let mut requests = server_task.await.unwrap();
        requests.sort();
        assert_eq!(requests, ["/dead.m3u", "/index", "/one.m3u", "/two.m3u"]);
    }
}
