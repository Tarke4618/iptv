# IPTV Aggregator 6

To follow the automatic refreshes, paste the [all channels URL](https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/all.m3u) or [news URL](https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/categories/news.m3u) into a player that accepts an M3U subscription. Downloading a file saves a snapshot. A successful check means the manifest and a nonempty media segment responded from the build location at the time of the refresh. Availability can vary by region and time.

## Apps

Use the `iptv-app` files in [Releases](https://github.com/Tarke4618/iptv/releases) or the artifacts from a [successful build](https://github.com/Tarke4618/iptv/actions/workflows/release.yml).

- **Windows x64:** extract `iptv-app-windows-player-x86_64.zip` and run `iptv-app-windows-x86_64.exe` with WebView2 installed. Keep `libmpv-2.dll` next to the app. The smaller standalone EXE is sufficient for browsing, building and exporting playlists.
- **Linux x64:** install GTK 3, WebKitGTK 4.1 and libmpv (Ubuntu 24.04: `sudo apt install libgtk-3-0t64 libwebkit2gtk-4.1-0 libmpv2`), then `chmod +x iptv-app-linux-x86_64` and `./iptv-app-linux-x86_64`.
- **Android ARM64:** install [iptv-app-android-arm64.apk](https://github.com/Tarke4618/iptv/releases/latest/download/iptv-app-android-arm64.apk). If you have an older `-preview.apk`, export your saved lists before uninstalling it once. Uninstalling clears local app data. Future signed releases can update in place.

**Home** features channels available in the active library, recently watched channels, favorites and recommendations. Pick a home language in **Preferences**. The [cover photos](dist/art/CREDITS.md) are illustrative. Optional muted previews use live video on hover or keyboard focus in supported browsers and HLS-capable WebViews. Each preview stops after 15 seconds or when focus moves away.

**Playlists → Published** shows the online library. Use the star to save a playlist or feed, copy an address to your player, or download a file. **Languages → Include backups** adds extra verified mirrors. **Sources** shows the last refresh's checks, station backup coverage, recovery and failures. A feed’s yield is verified URLs divided by imported URLs, including a history of up to seven builds. **Discover sources** checks the configured feed directories.

**Build playlist** checks streams from your network using the bundled configuration. Keep the app open through discovery and verification. Output goes into the application's own data directory. Choose **On device** to access the last local build and use Download to export it with the system file picker.

### Watch and search

- Use the search bar on **Home** or **Live TV**. Press `/` to focus it, or use the microphone on Android and browsers with speech recognition. Searches include aliases, live program names and channel metadata. Native search indexes Unicode text and Latin transliterations in SQLite FTS5, suggests prefixes and tries spelling corrections when there are no hits.
- Try `Telugu news in HD`, `sports with 2 backups`, `country:IN music`, `language:English 1080p`, `audio:Spanish` or `event:football`. `event:` and `program:` open a seven-day title search. Put a whole channel name in quotes to skip filter parsing. Audio searches need a freshly generated catalog with declared HLS tracks; choose the desired track in the player.
- Press **Play** to watch or **…** to select a mirror, copy a stream URL, view upcoming programs or add a channel to a custom list. One channel may have multiple verified URLs. A percentage summarizes up to 50 recent checks of the primary stream, not guaranteed uptime. Check the sample count in **…**.
- A load error, unexpected end or sustained stall advances to a backup. The player remembers working routes and startup times locally for up to seven days, and deprioritizes failures for ten minutes. A manual mirror choice takes precedence. With no prior preference, the native app can race up to three manifests for 650 ms and reuse a recent preflight on focus. The browser can probe spare manifests while the buffer is low. Where available, the player can retry at a lower bitrate. Startup and recovery time depend on the stream and network.
- **Desktop:** F or Enter toggles fullscreen, P toggles the floating mini-player, A cycles audio, S cycles subtitles, Space pauses and Esc closes the player. **Android:** use the Media3 controls for tracks and subtitles, **Next** for a mirror, **PiP** where available, and Back to return to the library.
- **♥** saves a channel to **Favorites**. In **Live TV**, use the list selector to browse custom lists or recent channels. **Export list** saves the available channels in that list as an M3U file. In **…**, uncheck a channel to remove it from a list. Empty custom lists can be deleted.
- **TV guide** shows local times. Pick **On now**, a day or **Next 7 days**; search for a title or channel. The guide includes only listings matched to channels from current XMLTV data. Select a bell for an upcoming program. Reminders are saved locally and shown while the app is open.
- **Preferences** offers dark, light and AMOLED themes, a compact layout, TV mode with larger controls, low memory mode and low bandwidth playback. Use arrow keys or a directional remote to move between controls and Enter to select. Low memory skips artwork, logos, preloading and automatic guide searches. Low bandwidth disables previews and preloading. The native app saves the published catalog and previously opened guide locally and checks for updates in the background. The logo cache holds at most 800 images or 12 MiB of image data. Live video and fresh downloads require connectivity.

To preview the web library from a checkout, run `python3 -m http.server 8000 --bind 127.0.0.1` at the repository root and visit `http://127.0.0.1:8000/dist/`. It reads the checkout’s `playlists/index.json` and loads compressed bundles on demand. Playback uses browser HLS or an integrity-pinned hls.js build. When multiple audio tracks are available, use the track menu; `audio:es` or `audio:Spanish` also selects a matching track when possible. Browser codec, cross-origin and HTTP restrictions may prevent playback; **Save M3U** opens that channel in your preferred player. Local building, SQLite and directory discovery are native features.

## Watch in Telugu

Open **Live TV → Channel list → Telugu · Playback tested** or visit `http://127.0.0.1:8000/dist/#telugu` in the checkout preview. **Save Telugu M3U** exports [one tested stream per channel](playlists/special/telugu_tested.m3u). The app keeps the other passing streams as backups. Open **…** to see the last test time, host and available audio for each stream.

Set **Preferences → Home language → Telugu** to prefer Telugu audio automatically. Search `Telugu` to include both Telugu stations and channels with a Telugu audio option. `audio:Telugu` or `audio:te` requires a labelled track and can miss dedicated channels with unlabelled audio. If needed, change the track in the browser's **Audio track** menu, press **A** on desktop, or use the Android player's settings. Some browsers can't switch tracks embedded in the same video stream; use **Save M3U** with a player that supports them.

### Documentaries and other multilingual channels

Search `Sony BBC Earth`, `History TV 18`, `Discovery` or `NatGeo`, or open **Telugu TV providers** in the Telugu list. The numbers below are HD listings from [Airtel Digital TV](https://www.epgschedule.com/airtel-digital-tv-hd-4k-channels) and [Sun Direct](https://www.epgschedule.com/sun-direct-hd-4k-channels), checked 21 December 2026. Tune to the channel and choose **Audio → Telugu (తెలుగు)** on the TV receiver. Availability and numbering can change by package and region.

| HD channel | Airtel | Sun Direct | Telugu viewing online |
| --- | ---: | ---: | --- |
| Sony BBC Earth | 439 | 955 | [Sony LIV shows, on demand](https://www.sonyliv.com/listing/sony-bbc-earth-shows-in-telugu-55926_9853) |
| History TV18 | 429 | 960 | [JioTV live](https://www.jiotv.com/live-channel/history-tv18-hd-telugu/577) |
| Discovery | 421 | 951 | [JioTV HD](https://www.jiotv.com/live-channel/discovery-hd-telugu/3446) · [SD](https://www.jiotv.com/live-channel/discovery-telugu/576) |
| National Geographic | 423 | 953 | [National Geographic India clips, on demand](https://www.youtube.com/playlist?list=PLX88nCtzCgiSsobwKUGL-4oK8dkvGc7V8) |
| Nat Geo Wild | 435 | 959 | Check the provider's audio menu |
| Animal Planet | 427 | 957 | [JioTV live](https://www.jiotv.com/live-channel/animal-planet-hd-telugu/3182) |
| Sony PIX | 248 | 916 | — |
| Cartoon Network HD+ | 452 | 949 | [JioTV live](https://www.jiotv.com/live-channel/cartoon-network-hd--telugu/1080) |
| Disney Channel | 459 | — | — |
| Sansad TV 1 | 375 | 961 | — |
| Sansad TV 2 | — | 962 | — |

JioTV also lists [Pogo](https://www.jiotv.com/live-channel/pogo-telugu/1883), [Nick](https://www.jiotv.com/live-channel/nick-telugu/543) and [Sonic](https://www.jiotv.com/live-channel/sonic-telugu/1242) in Telugu. Provider pages open externally and may need the provider's app, sign-in and an eligible Indian plan. The scheduled checks do not test subscription playback. Only direct streams that pass the playback check enter the tested M3U.

### Check playback from your own network

With Python 3.10+ and FFmpeg (including `ffprobe`) installed, run the first command from the repository root to create a personal snapshot. Use the second instead to refresh a local checkout's tested list, app index and README.

```sh
python3 .github/scripts/telugu.py --output my-telugu.m3u
python3 .github/scripts/telugu.py --publish --readme README.md
```

The scheduled refresh runs this extra check after generating the main catalog. It requests a four-second sample and requires changing video frames and audio samples. Dedicated stations use their catalog language. For multilingual candidates the checker looks for a Telugu label on the actual stream and decodes that track with video from the same HLS program. This checks labels and playback, not spoken-language recognition. [Telugu Multi-Audio](playlists/special/telugu_multi_audio.m3u) requires another distinct language alongside Telugu and can be empty. The broader [Telugu Hub with backups](playlists/special/telugu_hub_backups.m3u) uses the lighter stream checks.

## Command line

The five `iptv-aggregator` executables are CLI builds: Linux GNU and musl, Windows MSVC and GNU, and Android ARM64. The ARM executable is for a terminal, not an installer. No separate config is required. An explicit `--config` wins over `./config.json`, which wins over the bundled configuration.

```sh
./iptv-aggregator --output-dir ./my-library
./iptv-aggregator --config ./config.json --max-workers 32 --max-verify-seconds 120 --dry-run
```

- Output lives under `playlists/` and `cache/` in the selected directory. `--write-readme` also generates a README and the compatibility health report.
- `--dry-run` skips all writes. `--no-verify` and `verify_streams: false` produce unverified imports. Use `--feeds-only` to skip EJA.tv and the IPTV-org metadata and stream APIs.
- All URLs are deduplicated before checking. When grouping is enabled, the main list contains up to three mirrors per station. Identity uses a scoped TVG ID when available, otherwise a normalized name. Language, region and non-quality feed suffixes distinguish editions. Unambiguous old IDs migrate favorites, custom lists, recents and reminders. Existing country subscription paths such as `countries/india.m3u` are kept alongside their ISO names. `special/with_backups.m3u` includes additional verified URLs.
- `cache/feeds/` holds compressed parsed metadata for publishers that support HTTP validators. Conditional requests reuse it only on `304 Not Modified` and a matching metadata revision and checksum. Every published stream still needs a fresh check. A hashed rolling history in `cache/health_cache.json` influences scheduling and mirror ranking. Repeated entry-point 404/410 responses trigger a temporary cooldown.
- Discovery combines the configured directories, seven M3U.cl regional playlists and, when `iptv_org_streams` is enabled, the public [IPTV-org stream directory](https://iptv-org.github.io/api/streams.json). It prioritizes alternate hosts for stations with one known host. A failed high rendition can be rescued by a fresh segment check on the lowest rendition. `prefer_low` records this result for the apps. HTTP 401/403 count as access denials; only 451 enters the regional restriction list.
- Per-host concurrency grows after fast successes and backs off on throttling. `max_workers` and `max_verify_seconds` are ceilings. The index reports actual checks, cache hits, time per phase and peak workers. The device builder uses lower worker limits. Feed yield is measured before grouping; overlapping feed counts cannot be added.
- `playlists/channels.json.gz` groups the same verified URLs for the apps. To generate the compact seven-day guide after a build, run `python3 .github/scripts/guide.py` from a directory containing the corresponding `config.json` and `playlists/` output, adjusting the script path if needed.
- The optional JioTV library adapter is separate from public playlist builds. It needs provider credentials (`JIO_CLIENT_SECRET`) and an interactive account login via `request_otp` followed by `login_otp`.

### Correct a station

In your `config.json`, add a `station_overrides` entry keyed by the **exact** `tvg-id` in the M3U. Supply only the fields to change. `name`, `country`, `language`, `category`, `logo` and `aliases` are supported. Rebuild the library to apply the correction. For example:

```json
{
  "station_overrides": {
    "Example.in@HD": {
      "name": "Example News",
      "country": "IN",
      "language": "Telugu",
      "category": "News",
      "aliases": ["Example TV", "ఉదాహరణ వార్తలు"]
    }
  }
}
```

## Development and automation

Use stable Rust, Cargo and the checked-in lockfile. The CLI has no GUI dependency.

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --release --bin iptv-aggregator
```

For desktop builds install [Tauri 2 prerequisites](https://v2.tauri.app/start/prerequisites/), then run `cargo run --locked -p iptv-app`. Test all packages with `cargo test --locked --workspace --all-targets`. Benchmark the current publication using `IPTV_BENCH_DIR="$PWD/playlists" cargo test --locked -p iptv-app --lib benchmark_catalog -- --ignored --nocapture`. Android uses the Tauri CLI, JDK 21, Android SDK 37 and NDK. Run `python3 src-tauri/android/install.py` after `cargo tauri android init` to add Media3; see [android.sh](.github/scripts/android.sh). Generated projects live under `src-tauri/gen/`.

To test desktop recovery, serve a playable HLS fixture with a missing `.missing` sibling, then run `IPTV_TEST_HLS=http://127.0.0.1:8000/index.m3u8 cargo test --locked -p iptv-app --lib mpv_recovers_on_backup -- --ignored`. This opens a libmpv window and closes it when the backup starts.

The Windows player ZIP includes the replaceable LGPL build of [libmpv at 412645e](https://github.com/mpv-player/mpv/tree/412645e6e2cec228d6f3360e0e88f1f6bcdeddb1), its license, and this guide. [Binary distribution, sources and build details](https://github.com/zhongfly/mpv-winbuild/releases/tag/2026-12-14-412645e6e2).

- [Playlist refresh](https://github.com/Tarke4618/iptv/actions/workflows/update_playlists.yml): scheduled every 12 hours. Manual `dry_run` builds and validates in the runner without pushing. `python3 .github/scripts/validate_playlists.py` checks generated output locally. Only the CI checkout prunes obsolete M3U files.
- A refresh needs at least 50 main streams, 80% of the previous main stream count and 70% of the previous News count. If it falls short, the workflow retries once with fewer workers and more verification time. If coverage is still low, the run finishes with a warning in the job summary and keeps the previous publication and history.
- [Platform builds](https://github.com/Tarke4618/iptv/actions/workflows/release.yml): Monday and Thursday at 00:00 UTC. The schedule compares app source, dependencies, UI, bundled config and packaging with the latest stable release. If those files are unchanged, it skips the platform builds and publication. Playlist-only refreshes don't trigger releases.
- To publish immediately, run **Build & Release IPTV Aggregator** on `main`, select **all** and enable **Publish**. Pushing a `v*` version tag uses that tag. Scheduled and manual publications generate a UTC timestamp and run number. Each release includes generated notes, a signed APK, desktop apps, CLI tools and `SHA256SUMS`. The workflow downloads and verifies all nine binaries and archives. Single-platform, pull request and test runs produce build artifacts only; preview APKs use temporary keys.
- [Performance and feed health](playlists/REPORT.md) records up to 30 published refreshes. The workflow warns on a 25% slowdown against the recent median and fails if playlist or bundle validation finds inconsistent data. Dependabot checks Cargo and Actions weekly; dependency pull requests run the build checks.

### Android release signing

The `android-release` GitHub environment permits the `main` branch and `v*` tags. Only the release job uses it, on a separate runner after all builds pass. Configure the environment secrets `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, and `ANDROID_KEY_PASSWORD`. Set the environment variable `ANDROID_CERT_SHA256` to the signing certificate's 64 hexadecimal SHA-256 digits without colons. Missing credentials or a certificate mismatch stop publication.

Keep the original keystore and its credentials backed up securely outside Git. GitHub does not allow downloading stored secrets. Android updates require the same signing key and a higher version code. The workflow derives the version code from the run number.
