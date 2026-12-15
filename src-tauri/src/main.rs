#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

fn main() {
    // GTK initializes LC_NUMERIC from the environment. libmpv requires the
    // C decimal format even on systems where "." is already the separator.
    // SAFETY: run before starting Tauri, GTK or any worker threads.
    #[cfg(target_os = "linux")]
    unsafe {
        if let Some(locale) = std::env::var_os("LC_ALL").filter(|v| !v.is_empty()) {
            std::env::set_var("LANG", locale);
            std::env::remove_var("LC_ALL");
        }
        std::env::set_var("LC_NUMERIC", "C");
    }
    iptv_app_lib::run();
}
