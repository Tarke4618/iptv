//! Only parsed metadata is cached. A cached URL never skips verification.
use super::{Channel, ExternalSource, LanguageClassifier, M3UParser};
use anyhow::Result;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use reqwest::{StatusCode, header};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::PathBuf, sync::atomic::Ordering};
use tracing::warn;

#[derive(Serialize, Deserialize)]
struct Validators {
    etag: Option<String>,
    modified: Option<String>,
    revision: String,
    digest: String,
}

#[cfg(test)]
#[tokio::test]
async fn revalidates_metadata_and_retries_corrupt_payload() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let source = ExternalSource {
        url: format!("http://{}/feed", socket.local_addr().unwrap()),
        always_keep: true,
        ..Default::default()
    };
    let server = tokio::spawn(async move {
        for conditional in [false, true, true, false] {
            let (mut conn, _) = socket.accept().await.unwrap();
            let mut lines = BufReader::new(&mut conn).lines();
            let mut headers = Vec::new();
            while let Some(line) = lines.next_line().await.unwrap() {
                if line.is_empty() {
                    break;
                }
                headers.push(line.to_lowercase());
            }
            assert_eq!(
                headers.iter().any(|line| line == "if-none-match: \"rev1\""),
                conditional
            );
            assert_eq!(
                headers
                    .iter()
                    .any(|line| line.starts_with("if-modified-since: ")),
                conditional
            );
            let response = if conditional {
                "HTTP/1.1 304 Not Modified\r\n\r\n"
            } else {
                "HTTP/1.1 200 OK\r\nETag: \"rev1\"\r\nLast-Modified: Tue, 15 Dec 2026 11:30:00 GMT\r\nConnection: close\r\n\r\n#EXTM3U\n#EXTINF:-1,Example News\n/station.m3u8\n"
            };
            conn.write_all(response.as_bytes()).await.unwrap();
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let parser =
        M3UParser::new(crate::Config::bundled().unwrap()).with_feed_cache(dir.path().into());
    let classifier = LanguageClassifier::from_catalog(Default::default());
    for i in 0..3 {
        if i == 2 {
            let key = crate::fingerprint(source.url.as_bytes());
            std::fs::write(dir.path().join(format!("{key}.gz")), b"broken").unwrap();
        }
        assert_eq!(
            parser
                .parse_source(&source, &classifier)
                .await
                .unwrap()
                .len(),
            1
        );
    }
    assert_eq!(parser.cache_hits(), 1);
    server.await.unwrap();
}

impl M3UParser {
    pub fn with_feed_cache(mut self, dir: PathBuf) -> Self {
        self.feed_cache = Some(dir);
        self
    }

    pub fn cache_hits(&self) -> usize {
        self.hits.load(Ordering::Relaxed)
    }

    pub(super) async fn fetch_feed(
        &self,
        source: &ExternalSource,
        classifier: &LanguageClassifier,
    ) -> Result<Vec<Channel>> {
        let mut request = self.client.get(&source.url);
        let Some(dir) = &self.feed_cache else {
            return self
                .parse_response(source, classifier, request.send().await?)
                .await;
        };
        let key = crate::fingerprint(source.url.as_bytes());
        let revision = crate::fingerprint(&serde_json::to_vec(&(
            env!("CARGO_PKG_VERSION"),
            4, // parser and language classification revision
            source,
            self.config.skip_raw_ip_streams,
            classifier.revision(),
        ))?);
        let meta = dir.join(format!("{key}.json"));
        let file = dir.join(format!("{key}.gz"));
        let validators = tokio::fs::read(&meta)
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<Validators>(&b).ok())
            .filter(|v| v.revision == revision);
        if let Some(v) = &validators {
            if let Some(tag) = &v.etag {
                request = request.header(header::IF_NONE_MATCH, tag);
            }
            if let Some(date) = &v.modified {
                request = request.header(header::IF_MODIFIED_SINCE, date);
            }
        }
        let mut response = request.send().await?;
        if response.status() == StatusCode::NOT_MODIFIED {
            if let Some(v) = validators
                && let Ok(bytes) = tokio::fs::read(&file).await
                && crate::fingerprint(&bytes) == v.digest
                && let Ok(Some(rows)) = tokio::task::spawn_blocking(move || {
                    let mut buf = Vec::new();
                    GzDecoder::new(&bytes[..])
                        .take(128 * 1024 * 1024)
                        .read_to_end(&mut buf)
                        .ok()?;
                    serde_json::from_slice::<Vec<Channel>>(&buf).ok()
                })
                .await
            {
                self.hits.fetch_add(1, Ordering::Relaxed);
                return Ok(rows);
            }
            // Interrupted cache writes or a damaged payload: recover with a full GET.
            response = self.client.get(&source.url).send().await?;
        }
        let get = |k| response.headers().get(k)?.to_str().ok().map(str::to_owned);
        let etag = get(header::ETAG);
        let modified = get(header::LAST_MODIFIED);
        let rows = self.parse_response(source, classifier, response).await?;
        if !self.write_cache || rows.is_empty() || (etag.is_none() && modified.is_none()) {
            return Ok(rows);
        }
        let (rows, bytes) = tokio::task::spawn_blocking(move || -> Result<_> {
            let mut zip = GzEncoder::new(Vec::new(), Compression::fast());
            serde_json::to_writer(&mut zip, &rows)?;
            Ok((rows, zip.finish()?))
        })
        .await??;
        let validators = Validators {
            etag,
            modified,
            revision,
            digest: crate::fingerprint(&bytes),
        };
        if let Err(err) = async {
            crate::atomic_write(&file, bytes).await?;
            crate::atomic_write(&meta, serde_json::to_vec(&validators)?).await
        }
        .await
        {
            warn!("Feed cache unavailable: {err}");
        }
        Ok(rows)
    }
}
