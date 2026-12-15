//! Cache only visible channel logos. Keep image traffic off the search connection.
use crate::{catalog, data_dir};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::LazyLock;
use std::time::Duration;
use tauri::AppHandle;
use tokio::sync::Semaphore;

static REQUESTS: Semaphore = Semaphore::const_new(4);
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    iptv_aggregator::http_client()
        .https_only(true)
        .timeout(Duration::from_secs(7))
        .build()
        .expect("HTTPS client")
});

fn data_url(mime: &str, data: &[u8]) -> String {
    format!("data:{mime};base64,{}", STANDARD.encode(data))
}

async fn download(url: &str) -> Result<(String, Vec<u8>)> {
    let mut response = CLIENT.get(url).send().await?.error_for_status()?;
    let mime = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|s| s.to_str().ok())
        .and_then(|s| s.split(';').next())
        .unwrap_or("")
        .to_string();
    ensure!(
        matches!(
            mime.as_str(),
            "image/png"
                | "image/webp"
                | "image/jpeg"
                | "image/svg+xml"
                | "image/gif"
                | "image/avif"
        ),
        "Unknown logo type"
    );
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(data.len() + chunk.len() <= 256 * 1024, "Oversized logo");
        data.extend_from_slice(&chunk);
    }
    Ok((mime, data))
}

#[tauri::command]
pub(crate) async fn logo(app: AppHandle, local: bool, id: String) -> Result<String, String> {
    let channels = catalog::path(&app, local)?;
    let path = data_dir(&app)?.join("logos.db");
    let file = path.clone();
    let (url, prev) = catalog::blocking(move || {
        let url: String = Connection::open(channels)?.query_row(
            "SELECT logo FROM channels WHERE id=?", [id], |row| row.get(0)
        )?;
        let db = Connection::open(file)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS logos(url TEXT PRIMARY KEY, mime TEXT, bytes BLOB, stamp INTEGER)")?;
        let cached = db.query_row(
            "SELECT mime,bytes,stamp>unixepoch()-604800 FROM logos WHERE url=?",
            [&url], |r| {
                let mime: String = r.get(0)?;
                let bytes: Vec<u8> = r.get(1)?;
                Ok((data_url(&mime, &bytes), r.get::<_,bool>(2)?))
            }
        ).optional()?;
        Ok((url, cached))
    }).await?;
    if let Some((value, true)) = prev {
        return Ok(value);
    }
    let _permit = REQUESTS.acquire().await.map_err(|e| e.to_string())?;
    let (mime, bytes) = match download(&url).await {
        Ok(result) => result,
        Err(e) => return prev.map(|(value, _)| value).ok_or_else(|| e.to_string()),
    };
    catalog::blocking(move || {
        let db = Connection::open(path)?;
        db.execute(
            "INSERT OR REPLACE INTO logos VALUES(?,?,?,unixepoch())",
            params![url, mime, bytes],
        )?;
        // Evict the oldest images first. Limit both the number of entries and total bytes.
        db.execute(
            "DELETE FROM logos WHERE rowid IN (SELECT rowid FROM
            (SELECT rowid, sum(length(bytes)) OVER (ORDER BY rowid DESC) AS size,
             row_number() OVER (ORDER BY rowid DESC) AS n FROM logos)
             WHERE size>12582912 OR n>800)",
            [],
        )?;
        Ok(data_url(&mime, &bytes))
    })
    .await
}
