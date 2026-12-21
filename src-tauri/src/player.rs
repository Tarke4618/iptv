use crate::catalog;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, Wry, ipc::Channel, plugin::TauriPlugin};

static REQUEST: AtomicUsize = AtomicUsize::new(0);
static WARM: Mutex<Option<(Instant, String)>> = Mutex::new(None);

// Cold tune only. Race a small number of entry manifests, never the media
// segments. Dropping the JoinSet cancels losers, including stalled connections.
async fn fastest(streams: &[catalog::Stream]) -> Option<usize> {
    let client = iptv_aggregator::http_client()
        .timeout(Duration::from_millis(650))
        .user_agent("Mozilla/5.0")
        .build()
        .ok()?;
    let mut jobs = tokio::task::JoinSet::new();
    for (index, stream) in streams.iter().take(3).enumerate() {
        let mut request = client.get(&stream.url);
        for (key, value) in &stream.headers {
            request = request.header(key, value);
        }
        jobs.spawn(async move {
            let mut response = request.send().await.ok()?.error_for_status().ok()?;
            let mut prefix = Vec::new();
            while prefix.len() < 128 {
                let bytes = response.chunk().await.ok()??;
                prefix.extend_from_slice(&bytes[..bytes.len().min(128 - prefix.len())]);
                let text = String::from_utf8_lossy(&prefix);
                let first = text.trim_start_matches('\u{feff}').trim_start();
                if first.starts_with("#EXTM3U") {
                    return Some(index);
                }
                if first.len() >= 7 {
                    break;
                }
            }
            None
        });
    }
    while let Some(job) = jobs.join_next().await {
        if let Ok(Some(index)) = job {
            return Some(index);
        }
    }
    None
}

// Dwell on a selection preflights that channel only. Match the actual URL
// again at tune time in case a catalog refresh has changed its mirror order.
#[tauri::command]
pub async fn preload_channel(app: AppHandle, local: bool, id: String) -> Result<(), String> {
    let path = catalog::path(&app, local)?;
    let (_, streams) =
        catalog::blocking(move || catalog::channel(&rusqlite::Connection::open(path)?, &id))
            .await?;
    if streams.len() > 1
        && let Some(i) = fastest(&streams).await
    {
        *WARM.lock().unwrap() = Some((Instant::now(), streams[i].url.clone()));
    }
    Ok(())
}

#[tauri::command]
pub async fn voice_search(app: AppHandle) -> Result<Value, String> {
    #[cfg(target_os = "android")]
    {
        app.state::<Mobile>()
            .0
            .run_mobile_plugin_async("listen", json!({}))
            .await
            .map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("Voice search requires system speech recognition".into())
    }
}

#[cfg(not(target_os = "android"))]
mod desktop;

/// Open provider pages outside the WebView, where a viewer can use their
/// existing subscription. Limit this to the guide's two collections and
/// JioTV channel pages with a slug and numeric identifier.
fn provider_page(url: &str) -> bool {
    let Some(channel) = url.strip_prefix("https://www.jiotv.com/live-channel/") else {
        return matches!(
            url,
            "https://www.sonyliv.com/listing/sony-bbc-earth-shows-in-telugu-55926_9853"
                | "https://www.youtube.com/playlist?list=PLX88nCtzCgiSsobwKUGL-4oK8dkvGc7V8"
        );
    };
    let Some((slug, id)) = channel.split_once('/') else {
        return false;
    };
    (1..=80).contains(&slug.len())
        && slug
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && (1..=8).contains(&id.len())
        && id.bytes().all(|c| c.is_ascii_digit())
}

#[tauri::command]
pub async fn open_provider(app: AppHandle, url: String) -> Result<(), String> {
    if !provider_page(&url) {
        return Err("Unknown provider page".into());
    }
    #[cfg(target_os = "android")]
    {
        app.state::<Mobile>()
            .0
            .run_mobile_plugin_async::<Value>("openGuide", json!({"url":url}))
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        let launcher = if cfg!(windows) {
            "explorer.exe"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        catalog::blocking(move || {
            let status = std::process::Command::new(launcher).arg(url).status()?;
            anyhow::ensure!(status.success() || cfg!(windows), "Unable to open provider");
            Ok(())
        })
        .await
    }
}

#[cfg(target_os = "android")]
struct Mobile(tauri::plugin::PluginHandle<Wry>);

pub fn plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new("player")
        .setup(|app, _api| {
            #[cfg(target_os = "android")]
            app.manage(Mobile(_api.register_android_plugin(
                "io.github.tarke4618.iptv",
                "PlayerPlugin",
            )?));
            #[cfg(not(target_os = "android"))]
            app.manage(desktop::Player::default());
            Ok(())
        })
        .build()
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayOptions {
    order: Option<Vec<usize>>,
    manual: bool,
    low: bool,
    telugu: bool,
    require_dub: bool,
}

#[tauri::command]
pub async fn play(
    app: AppHandle,
    local: bool,
    id: String,
    options: PlayOptions,
    progress: Channel<Value>,
) -> Result<(), String> {
    let PlayOptions {
        order,
        manual,
        low,
        telugu,
        require_dub,
    } = options;
    let request = REQUEST.fetch_add(1, Ordering::SeqCst) + 1;
    let path = catalog::path(&app, local)?;
    let (name, streams) =
        catalog::blocking(move || catalog::channel(&rusqlite::Connection::open(path)?, &id))
            .await?;
    // Keep all learned preferences through failover, including when the user
    // explicitly picks a different first stream. Never accept URLs over IPC.
    let mut order = if let Some(order) = order {
        let mut indices = order.clone();
        indices.sort_unstable();
        if !indices.into_iter().eq(0..streams.len()) {
            return Err("The available streams changed. Please try again.".into());
        }
        order
    } else if streams.len() > 1 && !low && !manual {
        let warmed = WARM.lock().unwrap().take().and_then(|(at, url)| {
            if at.elapsed() > Duration::from_secs(10) {
                return None;
            }
            streams.iter().position(|s| s.url == url)
        });
        let first = match warmed {
            Some(i) => i,
            None => fastest(&streams).await.unwrap_or(0),
        };
        let mut order: Vec<_> = (0..streams.len()).collect();
        order[..=first].rotate_right(1);
        order
    } else {
        (0..streams.len()).collect()
    };
    if require_dub && !manual {
        order.retain(|&i| streams[i].audio.iter().any(|t| t == "Telugu"));
        if order.is_empty() {
            return Err("Telugu audio is no longer available on this station.".into());
        }
    }
    if REQUEST.load(Ordering::SeqCst) != request {
        return Ok(());
    }
    let streams: Vec<_> = order.iter().map(|&i| streams[i].clone()).collect();
    #[cfg(target_os = "android")]
    {
        let handle = app.state::<Mobile>();
        let _: serde_json::Value = handle
            .0
            .run_mobile_plugin_async(
                "play",
                json!({
                    "name":name,"streams":streams,"low":low,"manual":manual,"telugu":telugu
                }),
            )
            .await
            .map_err(|e| e.to_string())?;
        let _ = progress.send(json!({"message":"Opening player","state":"opened"}));
        Ok(())
    }
    #[cfg(not(target_os = "android"))]
    {
        let player = app.state::<desktop::Player>().inner().clone();
        catalog::blocking(move || {
            player.run(&name, &streams, low, telugu, |index, state, message| {
                let original = order[index];
                let _ = progress.send(json!({"message":message,"index":original,"state":state}));
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stream(url: &str) -> catalog::Stream {
        serde_json::from_value(
            json!({"url":url,"height":720,"score":100,"checks":3,"successes":3,"latency":200}),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn preflight_ignores_fast_html_and_does_not_wait_for_a_hung_mirror() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let routes = ["stuck", "html", "live"].map(|s| stream(&format!("{url}/{s}")));
        let handle = tokio::spawn(async move {
            loop {
                let (mut socket, _) = server.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut line = String::new();
                    BufReader::new(&mut socket)
                        .read_line(&mut line)
                        .await
                        .unwrap();
                    let body = match line.split_whitespace().nth(1) {
                        Some("/stuck") => {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            return;
                        }
                        Some("/live") => "\u{feff}#EXTM3U\n",
                        _ => "<html>no</html>",
                    };
                    let _ = socket
                        .write_all(
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await;
                });
            }
        });
        assert_eq!(fastest(&routes).await, Some(2));
        handle.abort();
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    #[ignore = "requires a display, libmpv and a local HLS fixture at IPTV_TEST_HLS"]
    fn mpv_recovers_on_backup() {
        let url = std::env::var("IPTV_TEST_HLS").unwrap();
        let routes = [stream(&format!("{url}.missing")), stream(&url)];
        let player = desktop::Player::default();
        let mut events = Vec::new();
        let result = player.run("Recovery test", &routes, false, true, |i, state, _| {
            events.push((i, state.to_owned()));
            if state == "playing" {
                player.cancel();
            }
        });
        result.unwrap();
        assert!(events.contains(&(0, "failed".to_string())));
        assert!(events.contains(&(1, "playing".to_string())));
    }
}
