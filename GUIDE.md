# IPTV Aggregator 6

To follow the automatic refreshes, paste the [all channels URL](https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/all.m3u) or [news URL](https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/categories/news.m3u) into a player that accepts an M3U subscription. Downloading a file saves a snapshot. A successful check means the manifest and a nonempty media segment responded from the build location at the time of the refresh. Availability can vary by region and time.

## Apps

Use the `iptv-app` files in [Releases](https://github.com/Tarke4618/iptv/releases) or the artifacts from a [successful build](https://github.com/Tarke4618/iptv/actions/workflows/release.yml).

- **Windows x64:** extract `iptv-app-windows-player-x86_64.zip` and run `iptv-app-windows-x86_64.exe` with WebView2 installed. Keep `libmpv-2.dll` next to the app. The smaller standalone EXE is sufficient for browsing, building and exporting playlists.
- **Linux x64:** install GTK 3, WebKitGTK 4.1 and libmpv (Ubuntu 24.04: `sudo apt install libgtk-3-0t64 libwebkit2gtk-4.1-0 libmpv2`), then `chmod +x iptv-app-linux-x86_64` and `./iptv-app-linux-x86_64`.
- **Android ARM64:** install [iptv-app-android-arm64.apk](https://github.com/Tarke4618/iptv/releases/latest/download/iptv-app-android-arm64.apk). If you have an older `-preview.apk`, export your saved lists before uninstalling it once. Uninstalling clears local app data. Future signed releases can update in place.

**Home** features live channels, recently watched channels, favorites and recommendations. Use the sidebar on wide screens or the bottom bar on smaller screens. Select **View all** on a shelf to browse a collection. The [cover photos](dist/art/CREDITS.md) are illustrative. Optional muted previews use live video on hover or keyboard focus in supported browsers and HLS-capable WebViews. Each preview stops after 15 seconds or when focus moves away.

**Playlists → Published** shows the online library. Use the star to save a playlist or feed, copy an address to your player, or download a file. **Languages → Include backups** adds extra verified mirrors. **Sources** shows the last refresh's checks, station backup coverage, recovery and failures. A feed’s yield is verified URLs divided by imported URLs, including a history of up to seven builds. **Discover sources** checks the configured feed directories.

**Build playlist** checks streams from your network using the bundled configuration. Keep the app open through discovery and verification. Output goes into the application's own data directory. Choose **On device** to access the last local build and use Download to export it with the system file picker.

### Settings

Open the gear next to search. Changes are saved on this device as you make them.

- **General:** pick a startup page, home language and System, Dark, Light or AMOLED appearance. Enable compact rows, reduce motion or turn on TV mode for larger controls. Use arrow keys or a directional remote to move between controls and Enter to select.
- **Playback:** choose the starting picture size. **Player default** lets Android and the browser remember the last size; desktop starts in Smart. Low bandwidth favors smaller streams. Low memory skips artwork, logos and automatic guide searches. Both turn off previews and preloading.
- **Library:** refresh now or choose how often the published library is checked while open. **On startup** turns off periodic refreshes. Disable watch history to stop saving new channels. **Clear history** removes the recent list after confirmation and keeps favorites and custom lists.
- **Updates:** see the installed version and build, check for a new application release, or turn off automatic checks. Playlist refreshes run separately.

### Update the app

If your installed app has no **Settings → Updates** page, install the latest [release](https://github.com/Tarke4618/iptv/releases/latest) once using the instructions above. Keep the desktop app in its own writable folder. Close the player and finish any local playlist build before updating.

The installed app checks GitHub once a day while open by default. A dot on the gear indicates an available update. Select **Check for updates** to check at any time. The build number distinguishes releases that show the same version number.

- **Windows and Linux:** choose **Update & restart**. Windows also updates `libmpv-2.dll`. The app restarts after installation.
- **Android:** choose **Download & install** and confirm in the system installer. If Android requests permission to install apps from this source, review the prompt and allow IPTV Aggregator to proceed. You can revoke that permission afterward.

Every install checks a signed release manifest, the platform, a higher build number, file size and SHA-256 digest. Android also checks the package name, version code and signing certificate. Updates preserve app data. The checkout preview and development builds cannot install releases.

### Watch and search

- Use the search bar on **Home** or **Live TV**. Press `/` to focus it, or use the microphone on Android and browsers with speech recognition. Searches include aliases, live program names and channel metadata. Native search indexes Unicode text and Latin transliterations in SQLite FTS5, suggests prefixes and tries spelling corrections when there are no hits.
- Try `Telugu news in HD`, `sports with 2 backups`, `country:IN music`, `language:English 1080p`, `audio:Spanish` or `event:football`. `event:` and `program:` open a seven-day title search. Put a whole channel name in quotes to skip filter parsing. Audio searches need a freshly generated catalog with declared HLS tracks; choose the desired track in the player.
- Press **Play** to watch or **…** to select a mirror, copy a stream URL, view upcoming programs or add a channel to a custom list. One channel may have multiple verified URLs. A percentage summarizes up to 50 recent checks of the primary stream, not guaranteed uptime. Check the sample count in **…**.
- A load error, unexpected end or sustained stall advances to a backup. The player remembers working routes and startup times locally for up to seven days, and deprioritizes failures for ten minutes. A manual mirror choice takes precedence. With no prior preference, the native app can race up to three manifests for 650 ms and reuse a recent preflight on focus. The browser can probe spare manifests while the buffer is low. Where available, the player can retry at a lower bitrate. Startup and recovery time depend on the stream and network.
- **Desktop:** F or Enter toggles fullscreen, P toggles the floating mini-player, A cycles audio, S cycles subtitles, Z changes picture size, Space pauses and Esc closes the player. On channels that publish each translation separately, the player loads one video quality and one audio track together. Pressing A reconnects at the live point with the next language.
- **Android:** starting playback opens a landscape player that follows either horizontal orientation. **Audio** appears when multiple tracks are available. **Next** switches mirrors and **PiP** opens a floating window on supported devices. Close or press Back to return to the library. The library keeps its own orientation.
- **Picture size:** tap **Smart** to cycle through **Fit** (entire picture), **Fill** (crop to fill the screen) and **Smart**. Smart fills small gaps when it can crop at most 4% from each edge. With a wider difference, it shows the whole image. All modes preserve proportions. Android and the browser remember your choice.
- **Mobile browser:** playback requests landscape fullscreen. When the browser restricts rotation, the player rotates inside the page. Tap the picture to show controls. Use the live bar to seek within the available window, or **Live** to catch up.
- **♥** saves a channel to **Favorites**. In **Live TV**, use the list selector to browse custom lists or recent channels. **Export list** saves the available channels in that list as an M3U file. In **…**, uncheck a channel to remove it from a list. Empty custom lists can be deleted.
- **TV guide** shows local times. Pick **On now**, a day or **Next 7 days**; search for a title or channel. The guide includes only listings matched to channels from current XMLTV data. Select a bell for an upcoming program. Reminders are saved locally and shown while the app is open.
- In **Live TV**, open **Filters** for country, quality, pass rate and backup count. **Reset** clears the search and filters. The installed app saves the published catalog and previously opened guide locally. The logo cache holds at most 800 images or 12 MiB of image data. Live video and fresh downloads require connectivity.

To preview the web library from a checkout, run `python3 -m http.server 8000 --bind 127.0.0.1` at the repository root and visit `http://127.0.0.1:8000/dist/`. It reads the checkout’s `playlists/index.json` and loads compressed bundles on demand. Playback uses browser HLS or an integrity-pinned hls.js build. When multiple audio tracks are available, use the track menu; `audio:es` or `audio:Spanish` also selects a matching track when possible. Browser codec, cross-origin and HTTP restrictions may prevent playback; **Save M3U** opens that channel in your preferred player. Local building, SQLite and directory discovery are native features.

## Watch in Telugu

Open **Live TV → Channel list → Telugu · Playback tested** or visit `http://127.0.0.1:8000/dist/#telugu` in the checkout preview. **Save Telugu M3U** exports [one tested stream per channel](playlists/special/telugu_tested.m3u). The app keeps the other passing streams as backups. Open **…** to see the last test time, host and available audio for each stream.

Set **Settings → General → Home language → Telugu** to prefer Telugu audio automatically. Search `Telugu` to include both Telugu stations and channels with a Telugu audio option. `audio:Telugu` or `audio:te` requires a labelled track and can miss dedicated channels with unlabelled audio. If needed, use the browser's **Audio track** menu, press **A** on desktop, or tap **Audio** on Android. Some browsers can't switch tracks embedded in the same video stream; use **Save M3U** with a player that supports them.

### Documentaries and other multilingual channels

Use the **Published** library. Tap a channel on Home or choose a collection in **Live TV → Channel list**. Each plays directly in the app.

- **Switch audio language** / Multi-audio: search `multi audio` or `multi audio Telugu`. The [installed app collection](playlists/special/multilingual_native.m3u) includes the [HTTPS collection](playlists/special/multilingual_tested.m3u) and individually checked HTTP feeds. Each listed stream has at least two distinct, labelled languages in the same audio group. Open **…** to start with a specific language or use the audio control during playback. A channel may carry the same programme audio on several tracks at certain times.
- [Language editions](playlists/special/editions_tested.m3u): separate broadcasts such as TV9 and SVBC in Telugu and other languages. Programmes can differ. When a station has several editions under one name, such as History TV18 HD, select the edition under **…** before playing.
- **Live documentaries:** the [installed app collection](playlists/special/documentaries_native.m3u) includes the [HTTPS collection](playlists/special/documentaries_tested.m3u) plus selected unencrypted HTTP feeds that require a native player. The browser uses the HTTPS collection. Open **…** for each stream's audio labels and test time. A channel's directory language may differ from the live feed.

**Discovery Channel India:** In the installed app, open **Telugu TV** and search `Discovery`, or search `Discovery audio:Telugu` in Live TV. Open **… → Telugu** to choose it explicitly. On 28 December 2026 both the 1080p stream and the 576p backup passed the Telugu playback check without a login. Both use unencrypted HTTP on the same host, so a network outage can affect both. HD also carries English, Hindi and Tamil; the backup carries English, Hindi and Bengali. The Italian Discovery Channel HD entry is a separate broadcast.

The same refresh found English on Sony BBC Earth HD, Discovery Science and Discovery Turbo, and English and Hindi editions of History TV18 HD. National Geographic passed the general playback check without a language tag. Nat Geo Predators is a separate broadcast. No free live feed with verified Telugu audio was found for Sony BBC Earth, History TV18 or National Geographic.

The scheduled refresh checks these networks across countries every 12 hours, including aliases and guide IDs. To qualify for the Telugu collection, a stream from these networks must have a labelled Telugu track that decodes with video from the same program.

The `#multilingual`, `#editions` and `#documentaries` links in the checkout preview open these collections. Availability depends on the latest successful tests and your network. The broader **Alternate tracks** playlist can include commentary, audio description and multiple encodings of the same language.

### Check playback from your own network

With Python 3.10+ and FFmpeg (including `ffprobe`) installed, run the first command from the repository root to create a personal snapshot. To refresh the tested collections, the app index and the README in a checkout, run the second and third commands in order.

```sh
python3 .github/scripts/telugu.py --output my-telugu.m3u
python3 .github/scripts/telugu.py --publish --readme README.md
python3 .github/scripts/multilingual.py --readme README.md
```

The scheduled refresh requests four-second samples with changing video and audio. The multi-audio checker opens the video rendition and decodes each labelled audio track from its HLS group. The Telugu checker uses the catalog language for dedicated stations. For multilingual candidates it requires a Telugu label on the stream and decodes that track with video from the same HLS program. Neither check identifies speech. [Telugu Multi-Audio](playlists/special/telugu_multi_audio.m3u) requires another distinct language alongside Telugu and can be empty. The broader [Telugu Hub with backups](playlists/special/telugu_hub_backups.m3u) uses the lighter stream checks.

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

To test desktop recovery, serve a playable HLS fixture with a missing `.missing` sibling, then run `IPTV_TEST_HLS=http://127.0.0.1:8000/index.m3u8 cargo test --locked -p iptv-app --lib mpv_recovers_on_backup -- --ignored`. This opens a libmpv window and closes it when the backup starts. To test two audio tracks, set `IPTV_TEST_SPLIT_HLS` to an HTTPS master with separate audio renditions or a tested HTTP Telugu master with same-origin renditions. Set `IPTV_TEST_LANGUAGE` to a language code from its audio group (`tel` for Telugu). Run `cargo test --locked -p iptv-app --lib mpv_plays_two_languages -- --ignored --nocapture`.

Android includes a software MPEG Layer II audio decoder for devices without MP2 support. It uses the unmodified [Symphonia 0.6.1 source](https://github.com/pdeljanov/Symphonia/tree/v0.6.1) under the [Mozilla Public License 2.0](https://mozilla.org/MPL/2.0/). Cargo.lock identifies the exact packages used.

The Windows player ZIP includes the replaceable LGPL build of [libmpv at 412645e](https://github.com/mpv-player/mpv/tree/412645e6e2cec228d6f3360e0e88f1f6bcdeddb1), its license, and this guide. [Binary distribution, sources and build details](https://github.com/zhongfly/mpv-winbuild/releases/tag/2026-12-14-412645e6e2).

- [Playlist refresh](https://github.com/Tarke4618/iptv/actions/workflows/update_playlists.yml): scheduled every 12 hours. Manual `dry_run` builds and validates in the runner without pushing. `python3 .github/scripts/validate_playlists.py` checks generated output locally. Only the CI checkout prunes obsolete M3U files.
- A refresh needs at least 50 main streams, 80% of the previous main stream count and 70% of the previous News count. If it falls short, the workflow retries once with fewer workers and more verification time. If coverage is still low, the run finishes with a warning in the job summary and keeps the previous publication and history.
- [Platform builds](https://github.com/Tarke4618/iptv/actions/workflows/release.yml): Monday and Thursday at 00:00 UTC. The schedule compares app source, dependencies, UI, bundled config and packaging with the latest stable release. If those files are unchanged, it skips the platform builds and publication. Playlist-only refreshes don't trigger releases.
- To publish immediately, run **Build & Release IPTV Aggregator** on `main`, select **all** and enable **Publish**. Pushing a `v*` version tag uses that tag. Scheduled and manual publications generate a UTC timestamp and run number. Each release includes generated notes, a signed APK, desktop apps, CLI tools, signed `update.json` and `SHA256SUMS`. The workflow downloads and verifies all ten files covered by the checksums. Single-platform, pull request and test runs produce build artifacts only; preview APKs use temporary keys.
- [Performance and feed health](playlists/REPORT.md) records up to 30 published refreshes. The workflow warns on a 25% slowdown against the recent median and fails if playlist or bundle validation finds inconsistent data. Dependabot checks Cargo and Actions weekly; dependency pull requests run the build checks.

### Release signing

Published builds embed the workflow run number through `TAURI_IPTV_BUILD`. Development and preview builds use zero. The release job signs `update.json` with a separate Ed25519 key from the `IPTV_UPDATE_KEY` environment secret (base64-encoded PEM). The release job and installed apps verify signatures against [update.pub](.github/scripts/update.pub). Keep the private key backed up outside Git. Existing installations trust the public key embedded at build time.

The `android-release` GitHub environment permits the `main` branch and `v*` tags. Only the release job uses it, on a separate runner after all builds pass. Configure the environment secrets `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, and `ANDROID_KEY_PASSWORD`. Set the environment variable `ANDROID_CERT_SHA256` to the signing certificate's 64 hexadecimal SHA-256 digits without colons. Missing credentials or a certificate mismatch stop publication.

Keep the original keystore and its credentials backed up securely outside Git. GitHub does not allow downloading stored secrets. Android updates require the same signing key and a higher version code. The workflow derives the version code from the run number.
