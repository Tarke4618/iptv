//! Shared desktop and Android application entry point.

mod catalog;
mod logos;
mod player;
mod updates;

use iptv_aggregator::{BuildOptions, Config, M3UParser, playlist_writer::PUBLIC_ROOT, run_build};
use serde_json::Value;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;
use tauri::{AppHandle, Manager, State, ipc::Channel};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_fs::{FsExt, OpenOptions};
use tokio::sync::Mutex;

#[derive(Default)]
struct BuilderLock(Mutex<()>);

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().app_local_data_dir().map_err(|e| e.to_string())
}

#[tauri::command]
fn get_app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[tauri::command]
async fn refresh_sources(
    app: AppHandle,
) -> Result<Vec<iptv_aggregator::config::ExternalSource>, String> {
    let config = Config::bundled().map_err(|e| e.to_string())?;
    Ok(M3UParser::new(config)
        .with_directory_cache(data_dir(&app)?.join("cache/source_directories"), true)
        .discover_feeds()
        .await)
}

#[tauri::command]
async fn build_playlist_cmd(
    app: AppHandle,
    lock: State<'_, BuilderLock>,
    progress: Channel<String>,
) -> Result<Value, String> {
    let _guard = lock
        .0
        .try_lock()
        .map_err(|_| "Another build is in progress")?;
    let mut config = Config::bundled().map_err(|e| e.to_string())?;
    // Leave headroom for the WebView and the rest of the device.
    config.max_workers = config.max_workers.min(if cfg!(mobile) { 24 } else { 96 });
    config.max_verify_seconds = 300;
    let options = BuildOptions {
        output_dir: data_dir(&app)?,
        ..Default::default()
    };
    run_build(config, options, None, |phase| {
        let _ = progress.send(phase.to_owned());
    })
    .await
    .map_err(|e| format!("{e:#}"))?;
    load_index(app, true).await
}

async fn read_file(app: &AppHandle, path: &str, local: bool) -> Result<Vec<u8>, String> {
    if local {
        return tokio::fs::read(data_dir(app)?.join("playlists").join(path))
            .await
            .map_err(|e| e.to_string());
    }
    let client = iptv_aggregator::http_client()
        .timeout(Duration::from_secs(40))
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client
        .get(format!("{PUBLIC_ROOT}{path}"))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if bytes.len() + chunk.len() > 64 * 1024 * 1024 {
            return Err("Playlist exceeds 64 MiB".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[tauri::command]
async fn load_index(app: AppHandle, local: bool) -> Result<Value, String> {
    let bytes = read_file(&app, "index.json", local).await?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

fn playlist_name(path: &str) -> Option<&str> {
    if path == "all.m3u" {
        return Some(path);
    }
    let (folder, name) = path.split_once('/')?;
    if !matches!(
        folder,
        "languages" | "countries" | "categories" | "special" | "searches"
    ) {
        return None;
    }
    let stem = name.strip_suffix(".m3u")?;
    (!stem.is_empty()
        && stem
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
    .then_some(name)
}

#[tauri::command]
async fn save_playlist(app: AppHandle, path: String, local: bool) -> Result<bool, String> {
    let name = playlist_name(&path).ok_or("Unknown playlist")?.to_owned();
    let content = read_file(&app, &path, local).await?;
    if !content.starts_with(b"#EXTM3U") {
        return Err("The downloaded file is not an M3U playlist".into());
    }
    save_file(app, name, content).await
}

#[tauri::command]
async fn save_custom(
    app: AppHandle,
    ids: Vec<String>,
    local: bool,
    telugu: bool,
    routes: std::collections::BTreeMap<String, usize>,
) -> Result<bool, String> {
    let path = catalog::path(&app, local)?;
    let content = catalog::blocking(move || catalog::export(&path, &ids, telugu, &routes)).await?;
    save_file(app, "my-channels.m3u".into(), content).await
}

async fn save_file(app: AppHandle, name: String, content: Vec<u8>) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(destination) = app
            .dialog()
            .file()
            .add_filter("M3U playlist", &["m3u"])
            .set_file_name(name)
            .blocking_save_file()
        else {
            return Ok(false);
        };
        // The Android system picker returns a content URI rather than a filesystem path.
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        app.fs()
            .open(destination, opts)
            .and_then(|mut file| file.write_all(&content))
            .map_err(|e| e.to_string())?;
        Ok(true)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(BuilderLock::default())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(player::plugin())
        .invoke_handler(tauri::generate_handler![
            get_app_version,
            updates::app_build,
            updates::check_update,
            updates::install_update,
            build_playlist_cmd,
            refresh_sources,
            load_index,
            save_playlist,
            save_custom,
            catalog::sync_catalog,
            catalog::search_catalog,
            catalog::resolve_ids,
            catalog::channel_info,
            catalog::backup_coverage,
            logos::logo,
            player::voice_search,
            player::preload_channel,
            player::play
        ])
        .run(tauri::generate_context!())
        .expect("failed to start IPTV Aggregator");
}

#[cfg(test)]
mod tests {
    use super::playlist_name;

    #[test]
    fn export_is_limited_to_playlist_files() {
        assert_eq!(
            playlist_name("languages/telugu_backups.m3u"),
            Some("telugu_backups.m3u")
        );
        for path in [
            "../config.json",
            "categories/../x.m3u",
            "countries/..\\x.m3u",
            "/tmp/file.m3u",
            "special/%2e%2e.m3u",
        ] {
            assert!(playlist_name(path).is_none());
        }
    }
}
