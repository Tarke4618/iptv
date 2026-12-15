# IPTV Aggregator

To follow the automatic refreshes, paste the [all channels URL](https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/all.m3u) or [news URL](https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/categories/news.m3u) into a player that accepts an M3U subscription. Downloading a file saves a snapshot. A successful check means the manifest and a nonempty media segment responded from the build location at the time of the refresh. Availability can vary by region and time.

## Apps

Use the `iptv-app` files in [Releases](https://github.com/Tarke4618/iptv/releases) or the artifacts from a [successful build](https://github.com/Tarke4618/iptv/actions/workflows/release.yml).

- **Windows x64:** run `iptv-app-windows-x86_64.exe` with WebView2 installed.
- **Linux x64:** install GTK 3 and WebKitGTK 4.1 (Ubuntu 24.04: `sudo apt install libgtk-3-0t64 libwebkit2gtk-4.1-0`), then `chmod +x iptv-app-linux-x86_64` and `./iptv-app-linux-x86_64`.
- **Android ARM64:** install the `.apk`. A `-preview.apk` uses a one-time testing key. Uninstall an older preview first, exporting any local playlists you want to keep.

**Published** shows the online library. Use the star to save a playlist or feed, copy an address to your player, or download a file. **Languages → Include backups** adds extra verified mirrors. **Sources** shows the last refresh's yield; **Discover sources** checks the configured feed directories.

**Build playlist** checks streams from your network using the bundled configuration. Keep the app open through discovery and verification. Output goes into the application's own data directory. Choose **On device** to access the last local build and use Download to export it with the system file picker.

To use the web library from a checkout, run `python3 -m http.server 8000 --bind 127.0.0.1` at the repository root and visit `http://127.0.0.1:8000/dist/`. It reads the checkout’s `playlists/index.json`. Building and directory discovery are native commands.

## Command line

The five `iptv-aggregator` executables are CLI builds: Linux GNU and musl, Windows MSVC and GNU, and Android ARM64. The ARM executable is for a terminal, not an installer. No separate config is required. An explicit `--config` wins over `./config.json`, which wins over the bundled configuration.

```sh
./iptv-aggregator --output-dir ./my-library
./iptv-aggregator --config ./config.json --max-workers 32 --max-verify-seconds 120 --dry-run
```

- Output lives under `playlists/` and `cache/` in the selected directory. `--write-readme` also generates a README and the compatibility health report.
- `--dry-run` skips all writes. `--no-verify` and `verify_streams: false` produce unverified imports. Use `--feeds-only` to skip EJA.tv and IPTV-org metadata requests.
- All URLs are deduplicated before checking. The main list contains up to three mirrors per normalized name, language and country when grouping is enabled. `special/with_backups.m3u` includes additional verified URLs. Feed yield is measured before grouping. Counts from overlapping feeds cannot be added.
- The optional JioTV library adapter is separate from public playlist builds. It needs provider credentials (`JIO_CLIENT_SECRET`) and an interactive account login via `request_otp` followed by `login_otp`.

## Development and automation

Use stable Rust, Cargo and the checked-in lockfile. The CLI has no GUI dependency.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --release --bin iptv-aggregator
```

For desktop builds install [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/), then run `cargo run --locked -p iptv-app`. Test all packages with `cargo test --locked --workspace --all-targets`. Android uses the Tauri CLI, JDK 21, Android SDK 37 and NDK; see [android.sh](.github/scripts/android.sh) for reproducible commands. Generated Android projects live under `src-tauri/gen/`.

- [Playlist refresh](https://github.com/Tarke4618/iptv/actions/workflows/update_playlists.yml): scheduled every 12 hours. Manual `dry_run` builds and validates in the runner without pushing. `python3 .github/scripts/validate_playlists.py` checks generated output locally. Only the CI checkout prunes obsolete M3U files.
- [Platform builds](https://github.com/Tarke4618/iptv/actions/workflows/release.yml): scheduled Monday and Thursday at 00:00 UTC. Manual runs can target one platform or all. Only a `v*` tag or an all-platform dispatch with **Publish** selected creates a release. Each release includes `SHA256SUMS`.
- For upgradeable Android releases set the repository secrets `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, and `ANDROID_KEY_PASSWORD` using the same private signing key for every version.
