//! Per-library search indexes. Readers see the last complete refresh during a sync.
use crate::{data_dir, read_file};
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use tauri::AppHandle;

#[derive(Deserialize, Serialize, Clone, Debug)]
pub(crate) struct Stream {
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    source: String,
    pub height: u32,
    score: u8,
    checks: u8,
    successes: u8,
    latency: u32,
}

#[derive(Deserialize)]
struct Station {
    id: String,
    name: String,
    tvg: String,
    language: String,
    country: String,
    category: String,
    logo: String,
    streams: Vec<Stream>,
}

pub(crate) fn path(app: &AppHandle, local: bool) -> Result<PathBuf, String> {
    let dir = data_dir(app)?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join(if local { "device.db" } else { "published.db" }))
}

fn open(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_secs(12))?;
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
        CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY,value TEXT);
        CREATE TABLE IF NOT EXISTS channels(id TEXT UNIQUE,name TEXT,language TEXT,country TEXT,
          category TEXT,logo TEXT,height INTEGER,score INTEGER,checks INTEGER,latency INTEGER,
          mirrors INTEGER,streams TEXT);
        CREATE VIRTUAL TABLE IF NOT EXISTS lookup USING fts5(
          name,language,country,category,sources,tvg,tokenize=\"unicode61 categories 'L* N* M*'\");
        CREATE VIRTUAL TABLE IF NOT EXISTS dictionary USING fts5vocab(lookup, 'row');
        CREATE TABLE IF NOT EXISTS shows(id TEXT,start INTEGER,stop INTEGER,title TEXT);
        CREATE INDEX IF NOT EXISTS by_station ON shows(id,start);
        CREATE INDEX IF NOT EXISTS by_time ON shows(start);
        CREATE VIRTUAL TABLE IF NOT EXISTS titles USING fts5(title,tokenize=\"unicode61 categories 'L* N* M*'\");")?;
    Ok(db)
}

fn version(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db
        .query_row("SELECT value FROM meta WHERE key=?", [key], |r| r.get(0))
        .optional()?)
}

fn index_channels(db: &Connection, bytes: &[u8]) -> Result<usize> {
    let mut raw = Vec::new();
    GzDecoder::new(bytes)
        .take(96 * 1024 * 1024)
        .read_to_end(&mut raw)?;
    let stations: Vec<Station> = serde_json::from_slice(&raw)?;
    drop(raw);
    let count = stations.len();
    db.execute_batch("DELETE FROM channels; DELETE FROM lookup;")?;
    let mut insert = db.prepare("INSERT INTO channels VALUES(?,?,?,?,?,?,?,?,?,?,?,?)")?;
    let mut fts = db.prepare("INSERT INTO lookup(rowid,name,language,country,category,sources,tvg) VALUES(?,?,?,?,?,?,?)")?;
    for station in stations {
        let first = station.streams.first().context("Missing stream")?;
        for s in &station.streams {
            let url = reqwest::Url::parse(&s.url)?;
            ensure!(
                matches!(url.scheme(), "http" | "https") && !s.url.contains(['\r', '\n', '\0']),
                "Invalid stream URL"
            );
            ensure!(
                s.headers.iter().all(|(k, v)| matches!(
                    k.as_str(),
                    "User-Agent" | "Referer" | "Origin" | "Cookie"
                ) && !v.contains(['\r', '\n', '\0'])),
                "Invalid stream header"
            );
        }
        let sources = station
            .streams
            .iter()
            .map(|s| s.source.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        insert.execute(params![
            station.id,
            station.name,
            station.language,
            station.country,
            station.category,
            station.logo,
            first.height,
            first.score,
            first.checks,
            first.latency,
            (station.streams.len() - 1) as i64,
            serde_json::to_string(&station.streams)?
        ])?;
        fts.execute(params![
            db.last_insert_rowid(),
            station.name,
            station.language,
            station.country,
            station.category,
            sources,
            station.tvg
        ])?;
    }
    Ok(count)
}

type Programs = (String, Vec<(i64, i64, String)>);

fn index_guide(db: &Connection, bytes: &[u8]) -> Result<usize> {
    db.execute_batch("DELETE FROM shows; DELETE FROM titles;")?;
    let mut add = db.prepare("INSERT INTO shows VALUES(?,?,?,?)")?;
    let mut title = db.prepare("INSERT INTO titles(rowid,title) VALUES(?,?)")?;
    let mut count = 0;
    for line in BufReader::new(GzDecoder::new(bytes).take(192 * 1024 * 1024)).lines() {
        let (id, events): Programs = serde_json::from_str(&line?)?;
        for (start, stop, name) in events {
            ensure!(start < stop && !name.is_empty(), "Invalid program");
            add.execute(params![id, start, stop, name])?;
            title.execute(params![db.last_insert_rowid(), name])?;
            count += 1;
        }
    }
    Ok(count)
}

fn install(db: &mut Connection, key: &str, sha: &str, count: usize, bytes: &[u8]) -> Result<()> {
    ensure!(
        iptv_aggregator::checksum(bytes) == sha,
        "Catalog changed during refresh. Try Refresh again."
    );
    let tx = db.transaction()?;
    let found = if key == "guide" {
        index_guide(&tx, bytes)?
    } else {
        index_channels(&tx, bytes)?
    };
    ensure!(found == count && count > 0, "Incomplete catalog");
    tx.execute("INSERT OR REPLACE INTO meta VALUES(?,?)", [key, sha])?;
    tx.commit()?;
    Ok(())
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub(crate) async fn sync_catalog(
    app: AppHandle,
    local: bool,
    guide: bool,
    sha: String,
    count: usize,
) -> Result<bool, String> {
    let file = path(&app, local)?;
    let (key, bundle) = if guide {
        ("guide", "guide.jsonl.gz")
    } else {
        ("channels", "channels.json.gz")
    };
    let old = blocking(move || version(&open(&file)?, key)).await?;
    if old.as_ref() == Some(&sha) {
        return Ok(true);
    }
    let update = async {
        let bytes = read_file(&app, bundle, local && !guide).await?;
        let file = path(&app, local)?;
        blocking(move || install(&mut open(&file)?, key, &sha, count, &bytes)).await
    }
    .await;
    match update {
        Ok(()) => Ok(true),
        Err(_) if old.is_some() && (!local || guide) => Ok(false),
        Err(e) => Err(e),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Query {
    text: String,
    language: String,
    country: String,
    category: String,
    height: u32,
    score: u8,
    ids: Option<Vec<String>>,
    offset: u32,
    start: i64,
    stop: i64,
    station: String,
}

fn words(q: &str) -> Vec<String> {
    q.split(|c: char| c.is_ascii() && !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .take(8)
        .map(|s| s.chars().take(50).collect::<String>().to_lowercase())
        .collect()
}

fn prefix(tokens: &[String]) -> String {
    tokens
        .iter()
        .map(|word| format!("\"{word}\"*"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn correction(db: &Connection, tokens: &mut [String]) -> Result<()> {
    let mut candidates = db.prepare("SELECT term FROM dictionary WHERE term>=?1 AND term<?2 AND length(term) BETWEEN ?3-1 AND ?3+1 ORDER BY doc DESC LIMIT 600")?;
    for term in tokens {
        let len = term.chars().count();
        if len < 4 {
            continue;
        }
        let first = term.chars().next().unwrap().to_string();
        let options = candidates.query_map(
            params![first, format!("{first}\u{10ffff}"), len as i64],
            |r| r.get::<_, String>(0),
        )?;
        let mut best = if len < 7 { 2 } else { 3 };
        let mut replacement = None;
        for option in options {
            let option = option?;
            if option.starts_with(term.as_str()) {
                replacement = None;
                break;
            }
            let distance = strsim::osa_distance(term, &option);
            if distance < best {
                replacement = Some(option);
                best = distance;
            }
        }
        if let Some(word) = replacement {
            *term = word;
        }
    }
    Ok(())
}

fn search(db: &Connection, q: Query) -> Result<Value> {
    let mut tokens = words(&q.text);
    let guide = q.stop > q.start;
    let mut clauses = Vec::new();
    let mut args = Vec::<rusqlite::types::Value>::new();
    let mut from = "channels c".to_string();
    let mut order = "c.rowid";
    if guide {
        from.push_str(" JOIN shows s ON s.id=c.id");
        clauses.push("s.start < ? AND s.stop > ?");
        args.extend([q.stop.into(), q.start.into()]);
        if !q.station.is_empty() {
            clauses.push("s.id=?");
            args.push(q.station.into());
        }
        order = "s.start,c.rowid";
    }
    for (key, text) in [
        ("c.language=?", q.language),
        ("c.country=?", q.country),
        ("c.category=?", q.category),
    ] {
        if !text.is_empty() {
            clauses.push(key);
            args.push(text.into());
        }
    }
    if q.height > 0 {
        clauses.push("c.height>=?");
        args.push(q.height.into());
    }
    if q.score > 0 {
        clauses.push("c.score>=?");
        args.push(q.score.into());
    }
    if let Some(ids) = q.ids {
        from.push_str(" JOIN json_each(?) list ON list.value=c.id");
        args.insert(0, serde_json::to_string(&ids)?.into());
        order = "list.key";
    }
    if !tokens.is_empty() {
        if guide {
            clauses.push("(s.rowid IN (SELECT rowid FROM titles WHERE titles MATCH ?) OR c.rowid IN (SELECT rowid FROM lookup WHERE lookup MATCH ?))");
            args.push(prefix(&tokens).into());
        } else {
            clauses.push("c.rowid IN (SELECT rowid FROM lookup WHERE lookup MATCH ?)");
        }
        args.push(prefix(&tokens).into());
    }
    if !clauses.is_empty() {
        from.push_str(&format!(" WHERE {}", clauses.join(" AND ")));
    }
    let mut count = db.prepare(&format!("SELECT COUNT(*) FROM {from}"))?;
    let mut total: i64 = count.query_row(rusqlite::params_from_iter(&args), |r| r.get(0))?;
    let mut suggestion = None;
    if total == 0 && !tokens.is_empty() && !guide {
        correction(db, &mut tokens)?;
        *args.last_mut().unwrap() = prefix(&tokens).into();
        total = count.query_row(rusqlite::params_from_iter(&args), |r| r.get(0))?;
        if total > 0 {
            suggestion = Some(tokens.join(" "));
        }
    }
    let show = if guide { ",s.start,s.stop,s.title" } else { "" };
    let mut query = db.prepare(&format!("SELECT c.id,c.name,c.language,c.country,c.category,c.logo,c.height,c.score,c.checks,c.latency,c.mirrors{show} FROM {from} ORDER BY {order} LIMIT 80 OFFSET ?"))?;
    args.push(q.offset.into());
    let rows = query
        .query_map(rusqlite::params_from_iter(&args), |r| {
            let mut row = json!({"id":r.get::<_,String>(0)?,"name":r.get::<_,String>(1)?,
            "language":r.get::<_,String>(2)?,"country":r.get::<_,String>(3)?,
            "category":r.get::<_,String>(4)?,"logo":r.get::<_,String>(5)?,
            "height":r.get::<_,u32>(6)?,"score":r.get::<_,u8>(7)?,"checks":r.get::<_,u8>(8)?,
            "latency":r.get::<_,u32>(9)?,"mirrors":r.get::<_,u32>(10)?});
            if guide {
                row["start"] = r.get::<_, i64>(11)?.into();
                row["stop"] = r.get::<_, i64>(12)?.into();
                row["title"] = r.get::<_, String>(13)?.into();
            }
            Ok(row)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"rows":rows,"total":total,"suggestion":suggestion}))
}

#[tauri::command]
pub(crate) async fn search_catalog(
    app: AppHandle,
    local: bool,
    query: Query,
) -> Result<Value, String> {
    let file = path(&app, local)?;
    blocking(move || search(&open(&file)?, query)).await
}

pub(crate) fn channel(db: &Connection, id: &str) -> Result<(String, Vec<Stream>)> {
    let (name, raw): (String, String) =
        db.query_row("SELECT name,streams FROM channels WHERE id=?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    Ok((name, serde_json::from_str(&raw)?))
}

#[tauri::command]
pub(crate) async fn channel_info(
    app: AppHandle,
    local: bool,
    id: String,
) -> Result<Vec<Stream>, String> {
    let file = path(&app, local)?;
    blocking(move || Ok(channel(&open(&file)?, &id)?.1)).await
}

pub(crate) fn export(path: &Path, ids: &[String]) -> Result<Vec<u8>> {
    use std::fmt::Write;
    let db = open(path)?;
    let mut file = String::from("#EXTM3U\n");
    let mut found = 0;
    for id in ids {
        if let Ok((name, streams)) = channel(&db, id) {
            let s = &streams[0];
            writeln!(file, "#EXTINF:-1,{}", name.replace(['\r', '\n'], " "))?;
            for (k, v) in &s.headers {
                writeln!(file, "#EXTVLCOPT:http-{}={v}", k.to_ascii_lowercase())?;
            }
            writeln!(file, "{}", s.url)?;
            found += 1;
        }
    }
    ensure!(found > 0, "No available channels in this list");
    Ok(file.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip(data: &str) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(data.as_bytes()).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn search_and_guide_survive_offline_and_failed_sync() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.db");
        let mut db = open(&path)?;
        let rows = zip(
            r#"[{"name":"World News తెలుగు","id":"one","tvg":"news.in","country":"IN","language":"Telugu","category":"News","logo":"","streams":[{"url":"https://example.org/channel","height":1080,"source":"Example","score":92,"checks":13,"successes":12,"latency":220}]}]"#,
        );
        let sha = iptv_aggregator::checksum(&rows);
        install(&mut db, "channels", &sha, 1, &rows)?;
        let shows = zip(r#"["one",[[100,120,"Afternoon broadcast"],[120,140,"Local weather"]]]"#);
        install(
            &mut db,
            "guide",
            &iptv_aggregator::checksum(&shows),
            2,
            &shows,
        )?;
        assert!(install(&mut db, "channels", &sha, 2, &rows).is_err());
        drop(db);
        let db = open(&path)?;
        for term in ["తెలు", "World Telugu", "Telgu", "Examp"] {
            let query = Query {
                text: term.into(),
                category: "News".into(),
                height: 720,
                score: 90,
                ..Default::default()
            };
            assert_eq!(search(&db, query)?["total"], 1, "{term}");
        }
        let query = Query {
            text: "weath".into(),
            start: 120,
            stop: 130,
            ..Default::default()
        };
        assert_eq!(search(&db, query)?["rows"][0]["name"], "World News తెలుగు");
        let list = vec!["one".to_owned()];
        let q = Query {
            ids: Some(list.clone()),
            country: "IN".into(),
            ..Default::default()
        };
        assert_eq!(search(&db, q)?["total"], 1);
        assert!(String::from_utf8(export(&path, &list)?)?.contains("https://example.org/channel"));
        Ok(())
    }

    #[test]
    #[ignore = "uses a generated v6 publication; set IPTV_BENCH_DIR to its playlists directory"]
    fn benchmark_catalog() -> Result<()> {
        let root = PathBuf::from(std::env::var("IPTV_BENCH_DIR")?);
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("bench.db");
        let index: Value = serde_json::from_slice(&std::fs::read(root.join("index.json"))?)?;
        let mut db = open(&file)?;
        for (key, bundle, field) in [
            ("channels", "channels.json.gz", "stations"),
            ("guide", "guide.jsonl.gz", "guide"),
        ] {
            let start = std::time::Instant::now();
            let meta = &index[field];
            install(
                &mut db,
                key,
                meta["sha256"].as_str().unwrap(),
                meta[if key == "guide" { "programs" } else { "count" }]
                    .as_u64()
                    .unwrap() as usize,
                &std::fs::read(root.join(bundle))?,
            )?;
            println!("{key}: {:?}", start.elapsed());
        }
        let mut elapsed = Vec::new();
        for term in [
            "India", "News", "DW", "TV9", "Telugu", "English", "Sports", "United", "Hindi", "Telgu",
        ] {
            let start = std::time::Instant::now();
            let result = search(
                &open(&file)?,
                Query {
                    text: term.into(),
                    ..Default::default()
                },
            )?;
            elapsed.push(start.elapsed());
            println!("{term}: {} rows, {:?}", result["total"], elapsed.last());
        }
        elapsed.sort();
        println!("Median: {:?}, max: {:?}", elapsed[5], elapsed[9]);
        Ok(())
    }
}
