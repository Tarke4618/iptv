fn main() {
    println!("cargo:rerun-if-env-changed=TAURI_IPTV_BUILD");
    let build = std::env::var("TAURI_IPTV_BUILD").unwrap_or_else(|_| "0".into());
    println!(
        "cargo:rustc-env=IPTV_BUILD={}",
        build.parse::<u64>().unwrap()
    );
    tauri_build::build()
}
