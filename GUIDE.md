# IPTV Aggregator 6

To follow the automatic refreshes, paste the [all channels URL](https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/all.m3u) or [news URL](https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/categories/news.m3u) into a player that accepts an M3U subscription. Downloading a file saves a snapshot. A successful check means the manifest and a nonempty media segment responded from the build location at the time of the refresh. Availability can vary by region and time.

## Apps

Use the `iptv-app` files in [Releases](https://github.com/Tarke4618/iptv/releases) or the artifacts from a [successful build](https://github.com/Tarke4618/iptv/actions/workflows/release.yml).

- **Windows x64:** extract `iptv-app-windows-player-x86_64.zip` and run `iptv-app-windows-x86_64.exe` with WebView2 installed. Keep `libmpv-2.dll` next to the app. The smaller standalone EXE is sufficient for browsing, building and exporting playlists.
- **Linux x64:** install GTK 3, WebKitGTK 4.1 and libmpv (Ubuntu 24.04: `sudo apt install libgtk-3-0t64 libwebkit2gtk-4.1-0 libmpv2`), then `chmod +x iptv-app-linux-x86_64` and `./iptv-app-linux-x86_64`.
- **Android ARM64:** install the `.apk`. A `-preview.apk` uses a one-time testing key. Uninstall an older preview first, exporting any local playlists you want to keep.

**Published** shows the online library. Use the star to save a playlist or feed, copy an address to your player, or download a file. **Languages → Include backups** adds extra verified mirrors. **Sources** shows the last refresh's yield; **Discover sources** checks the configured feed directories.

**Build playlist** checks streams from your network using the bundled configuration. Keep the app open through discovery and verification. Output goes into the application's own data directory. Choose **On device** to access the last local build and use Download to export it with the system file picker.

### Watch and search

- Choose **Watch live → Channels**. Search by channel, source, language, category or country. Combine filters like **Telugu**, **News** and **HD+**. Native search indexes Unicode text in SQLite FTS5, suggests prefixes and tries spelling corrections when there are no hits.
- Press **Play** to watch or **…** to select a mirror, copy a stream URL, view upcoming programs or add a channel to a custom list. One channel may have multiple verified URLs. A percentage summarizes up to 50 recent checks of the primary stream, not guaranteed uptime. Check the sample count in **…**.
- A load error, unexpected end or sustained stall advances to the next health-ranked stream. When all mirrors fail, the player can retry at the lowest available bitrate. Availability, track selection and picture-in-picture depend on the stream, device and window manager.
- **Desktop:** F or Enter toggles fullscreen, P toggles the floating mini-player, A cycles audio, S cycles subtitles, Space pauses and Esc closes the player. **Android:** use the Media3 controls for tracks and subtitles, **Next** for a mirror, **PiP** where available, and Back to return to the library.
- **★** saves a channel. In **Channels**, use the list selector to browse favorites, custom lists or recent channels. **Export list** saves the available channels in that list as an M3U file. In **…**, uncheck a channel to remove it from a list. Empty custom lists can be deleted.
- **TV guide** shows local times. Pick **On now**, a day or **Next 7 days**; search for a title or channel. The guide includes only listings matched to channels from current XMLTV data. Select a bell for an upcoming program. Reminders are saved locally and shown while the app is open.
- **Preferences** offers dark, light and AMOLED themes, low memory mode and a low bandwidth playback option. The native app saves the published catalog and previously opened guide locally, loads cached data first and checks for updates in the background. The logo cache holds at most 800 images or 12 MiB of image data. Low memory mode skips logos and defers channel indexing until needed. Live video and fresh downloads require connectivity.

To preview the web library from a checkout, run `python3 -m http.server 8000 --bind 127.0.0.1` at the repository root and visit `http://127.0.0.1:8000/dist/`. It reads the checkout’s `playlists/index.json` and loads compressed bundles on demand. Playback uses browser HLS or an integrity-pinned hls.js light build when needed. Browser codec, cross-origin and HTTP restrictions may prevent playback; **Save M3U** opens that channel in your preferred player. Local building, SQLite and directory discovery are native features.

## Command line

The five `iptv-aggregator` executables are CLI builds: Linux GNU and musl, Windows MSVC and GNU, and Android ARM64. The ARM executable is for a terminal, not an installer. No separate config is required. An explicit `--config` wins over `./config.json`, which wins over the bundled configuration.

```sh
./iptv-aggregator --output-dir ./my-library
./iptv-aggregator --config ./config.json --max-workers 32 --max-verify-seconds 120 --dry-run
```

- Output lives under `playlists/` and `cache/` in the selected directory. `--write-readme` also generates a README and the compatibility health report.
- `--dry-run` skips all writes. `--no-verify` and `verify_streams: false` produce unverified imports. Use `--feeds-only` to skip EJA.tv and IPTV-org metadata requests.
- All URLs are deduplicated before checking. The main list contains up to three mirrors per normalized name, language and country when grouping is enabled. `special/with_backups.m3u` includes additional verified URLs. Feed yield is measured before grouping. Counts from overlapping feeds cannot be added.
- `cache/feeds/` holds compressed parsed metadata for publishers that support HTTP validators. Conditional requests reuse it only on `304 Not Modified` and a matching metadata revision and checksum. Every published stream still needs a fresh check. A hashed rolling history in `cache/health_cache.json` influences scheduling and mirror ranking. Repeated entry-point 404/410 responses trigger a temporary cooldown.
- Discovery reads the configured directories (APSATTV, Free-TV, IPTV-org and FAST regional feeds). Per-host concurrency grows after fast successes and backs off on throttling. `max_workers` and `max_verify_seconds` are ceilings. The index reports actual checks, cache hits, time per phase and peak workers. The device builder uses lower worker limits.
- `playlists/channels.json.gz` groups the same verified URLs for the apps. To generate the compact seven-day guide after a build, run `python3 .github/scripts/guide.py` from a directory containing the corresponding `config.json` and `playlists/` output, adjusting the script path if needed.
- The optional JioTV library adapter is separate from public playlist builds. It needs provider credentials (`JIO_CLIENT_SECRET`) and an interactive account login via `request_otp` followed by `login_otp`.

## Development and automation

Use stable Rust, Cargo and the checked-in lockfile. The CLI has no GUI dependency.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --release --bin iptv-aggregator
```

For desktop builds install [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/), then run `cargo run --locked -p iptv-app`. Test all packages with `cargo test --locked --workspace --all-targets`. Benchmark the current publication using `IPTV_BENCH_DIR="$PWD/playlists" cargo test --locked -p iptv-app --lib benchmark_catalog -- --ignored --nocapture`. Android uses the Tauri CLI, JDK 21, Android SDK 37 and NDK. Run `python3 src-tauri/android/install.py` after `cargo tauri android init` to add Media3; see [android.sh](.github/scripts/android.sh). Generated projects live under `src-tauri/gen/`.

The Windows player ZIP includes the replaceable LGPL build of [libmpv at 412645e](https://github.com/mpv-player/mpv/tree/412645e6e2cec228d6f3360e0e88f1f6bcdeddb1), its license, and this guide. [Binary distribution, sources and build details](https://github.com/zhongfly/mpv-winbuild/releases/tag/2026-12-14-412645e6e2).

- [Playlist refresh](https://github.com/Tarke4618/iptv/actions/workflows/update_playlists.yml): scheduled every 12 hours. Manual `dry_run` builds and validates in the runner without pushing. `python3 .github/scripts/validate_playlists.py` checks generated output locally. Only the CI checkout prunes obsolete M3U files.
- A refresh needs at least 50 main streams, 80% of the previous main stream count and 70% of the previous News count. If it falls short, the workflow retries once with fewer workers and more verification time. If coverage is still low, the run finishes with a warning in the job summary and keeps the previous publication and history.
- [Platform builds](https://github.com/Tarke4618/iptv/actions/workflows/release.yml): scheduled Monday and Thursday at 00:00 UTC. Manual runs can target one platform or all. Only a `v*` tag or an all-platform dispatch with **Publish** selected creates a release. Each release includes `SHA256SUMS`.
- [Performance and feed health](playlists/REPORT.md) records up to 30 published refreshes. The workflow warns on a 25% slowdown against the recent median and fails if playlist or bundle validation finds inconsistent data. Dependabot checks Cargo and Actions weekly; dependency pull requests run the build checks.
- For upgradeable Android releases set the repository secrets `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, and `ANDROID_KEY_PASSWORD` using the same private signing key for every version.
