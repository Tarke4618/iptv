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

#[cfg(any(target_os = "android", test))]
mod mp2;

#[cfg(target_os = "android")]
struct Mobile(tauri::plugin::PluginHandle<Wry>);

#[cfg(target_os = "android")]
pub async fn install_apk(app: &AppHandle) -> anyhow::Result<()> {
    let _: Value = app
        .state::<Mobile>()
        .0
        .run_mobile_plugin_async("installUpdate", json!({}))
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(())
}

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
    audio: String,
    codes: Vec<String>,
    require_dub: bool,
    #[serde(default)]
    picture: String,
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
        audio,
        mut codes,
        require_dub,
        picture,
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
    if require_dub {
        order.retain(|&i| streams[i].audio.contains(&audio));
        if order.is_empty() {
            return Err(format!(
                "{audio} audio is no longer available on this station."
            ));
        }
    }
    codes.retain(|s| {
        (2..=12).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_alphabetic() || c == b'-')
    });
    codes.truncate(8);
    if !audio.is_empty() && audio.chars().all(|c| c.is_alphabetic() || c == ' ') {
        codes.push(audio.clone());
    }
    if audio == "Telugu" {
        codes.push("తెలుగు".into());
    }
    if REQUEST.load(Ordering::SeqCst) != request {
        return Ok(());
    }
    let streams: Vec<_> = order.iter().map(|&i| streams[i].clone()).collect();
    #[cfg(target_os = "android")]
    {
        let handle = app.state::<Mobile>();
        // Keep the tested multi-audio stream ahead of single-language mirrors
        // even if Android has a faster tune recorded for another mirror.
        let preserve_order = manual || streams.first().is_some_and(|s| s.audio.len() > 1);
        let _: serde_json::Value = handle
            .0
            .run_mobile_plugin_async(
                "play",
                json!({
                    "name":name,"streams":streams,"low":low,"preserveOrder":preserve_order,"codes":codes,
                    "requireDub":require_dub,"picture":picture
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
            player.run(
                &name,
                &streams,
                low,
                &codes,
                &picture,
                |index, state, message| {
                    let original = order[index];
                    let _ =
                        progress.send(json!({"message":message,"index":original,"state":state}));
                },
            )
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
        let result = player.run(
            "Recovery test",
            &routes,
            false,
            &["tel".into()],
            "Smart",
            |i, state, _| {
                events.push((i, state.to_owned()));
                if state == "playing" {
                    player.cancel();
                }
            },
        );
        result.unwrap();
        assert!(events.contains(&(0, "failed".to_string())));
        assert!(events.contains(&(1, "playing".to_string())));
    }
}
