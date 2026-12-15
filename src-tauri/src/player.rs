use crate::catalog;
use tauri::{AppHandle, Manager, Wry, ipc::Channel, plugin::TauriPlugin};

#[cfg(not(target_os = "android"))]
mod desktop;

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

#[tauri::command]
pub async fn play(
    app: AppHandle,
    local: bool,
    id: String,
    mirror: usize,
    low: bool,
    progress: Channel<String>,
) -> Result<(), String> {
    let path = catalog::path(&app, local)?;
    let (name, mut streams) =
        catalog::blocking(move || catalog::channel(&rusqlite::Connection::open(path)?, &id))
            .await?;
    if mirror >= streams.len() {
        return Err("That mirror is no longer available".into());
    }
    // Manual selection goes first, then the remaining health-ranked mirrors.
    let chosen = streams.remove(mirror);
    streams.insert(0, chosen);
    #[cfg(target_os = "android")]
    {
        let handle = app.state::<Mobile>();
        let _: serde_json::Value = handle
            .0
            .run_mobile_plugin_async(
                "play",
                serde_json::json!({
                    "name":name,"streams":streams,"low":low
                }),
            )
            .await
            .map_err(|e| e.to_string())?;
        let _ = progress.send("Opening player".into());
        Ok(())
    }
    #[cfg(not(target_os = "android"))]
    {
        let player = app.state::<desktop::Player>().inner().clone();
        catalog::blocking(move || {
            player.run(&name, &streams, low, |event| {
                let _ = progress.send(event);
            })
        })
        .await
    }
}
