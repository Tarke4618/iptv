#!/usr/bin/env bash
set -euo pipefail

tools="$ANDROID_HOME/build-tools/37.0.0"
apk="$RUNNER_TEMP/iptv-unsigned.apk"
if [[ "$1" == build ]]; then
  export NDK_HOME="${ANDROID_NDK_LATEST_HOME:-$ANDROID_NDK_HOME}"
  export ANDROID_NDK_HOME="$NDK_HOME"
  mkdir -p artifacts
  cargo ndk -t arm64-v8a --platform 24 build --locked --profile dist --no-default-features --bin iptv-aggregator
  cp target/aarch64-linux-android/dist/iptv-aggregator artifacts/iptv-aggregator-android-phone-aarch64

  tool=cargo-tauri-x86_64-unknown-linux-gnu.tgz
  gh release download tauri-cli-v2.13.1 -R tauri-apps/tauri -p "$tool" -D "$RUNNER_TEMP"
  echo "a7ce5f42f83c7c6d943b64497969a36d496ca7a10f5be1c4e231e4c29684a245  $RUNNER_TEMP/$tool" | sha256sum -c -
  tar -xzf "$RUNNER_TEMP/$tool" -C "$HOME/.cargo/bin" cargo-tauri
  cargo tauri android init --ci --skip-targets-install
  python3 src-tauri/android/install.py
  cargo tauri icon src-tauri/icons/icon.png --output "$RUNNER_TEMP/icons"
  cp -R "$RUNNER_TEMP/icons/android/." src-tauri/gen/android/app/src/main/res/
  # Tauri writes both Gradle version properties only if `version` is set.
  # Otherwise the APK silently defaults to versionName=1.0 and versionCode=1.
  version=$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.packages[] | select(.name == "iptv-app") | .version')
  code=$((6000000 + GITHUB_RUN_NUMBER))
  config=$(jq -cn --arg version "$version" --argjson code "$code" \
    '{version: $version, bundle: {android: {versionCode: $code}}}')
  cargo tauri android build --ci --apk --target aarch64 --config "$config"
  git diff --exit-code -- Cargo.lock
  unsigned=$(find src-tauri/gen/android/app/build/outputs/apk -name '*-release-unsigned.apk' -print -quit)
  test -s "$unsigned"
  "$tools/zipalign" -P 16 -f 4 "$unsigned" "$apk"
  "$tools/aapt" dump badging "$apk" > "$RUNNER_TEMP/apk-badging.txt"
  grep -F "package: name='io.github.tarke4618.iptv' versionCode='$code' versionName='$version'" "$RUNNER_TEMP/apk-badging.txt"
  "$tools/aapt" dump xmltree "$apk" AndroidManifest.xml > "$RUNNER_TEMP/manifest.txt"
  grep -F 'android.permission.REQUEST_INSTALL_PACKAGES' "$RUNNER_TEMP/manifest.txt"
  grep -F 'io.github.tarke4618.iptv.updates' "$RUNNER_TEMP/manifest.txt"
  # Both sides of the MP2 JNI bridge must survive release packaging.
  python3 - "$apk" <<'PY'
import sys
import zipfile
with zipfile.ZipFile(sys.argv[1]) as apk:
    lib = apk.read("lib/arm64-v8a/libiptv_app_lib.so")
    if b"Java_io_github_tarke4618_iptv_Mp2Decoder_decodeFrame" not in lib:
        raise SystemExit("Missing MP2 decoder entry point")
    if not any(b"Lio/github/tarke4618/iptv/Mp2Decoder;" in apk.read(name)
               for name in apk.namelist() if name.endswith(".dex")):
        raise SystemExit("Missing MP2 renderer class")
PY
  exit 0
fi

[[ "$1" == sign || "$1" == preview ]]
umask 077
store="$RUNNER_TEMP/iptv.jks"
trap 'rm -f "$store"' EXIT
suffix=""
if [[ "$1" == sign ]]; then
  : "${KEYSTORE:?Missing release keystore in the android-release environment}"
  : "${KEY_ALIAS:?Missing Android key alias}" "${KEY_PASSWORD:?Missing Android key password}" "${STORE_PASSWORD:?Missing Android store password}"
  : "${ANDROID_CERT_SHA256:?Missing Android release certificate fingerprint}"
  printf '%s' "$KEYSTORE" | base64 --decode > "$store"
  unset KEYSTORE
else
  echo "Test build: creating a preview APK with a temporary key."
  suffix="-preview"
  KEY_ALIAS=preview
  STORE_PASSWORD=$(openssl rand -hex 24)
  KEY_PASSWORD=$STORE_PASSWORD
  export STORE_PASSWORD KEY_PASSWORD
  keytool -genkeypair -keystore "$store" -storepass:env STORE_PASSWORD -alias "$KEY_ALIAS" \
    -keyalg RSA -keysize 3072 -validity 365 -dname "CN=IPTV Aggregator Preview"
fi
out="artifacts/iptv-app-android-arm64${suffix}.apk"
"$tools/apksigner" sign --ks "$store" --ks-key-alias "$KEY_ALIAS" --ks-pass env:STORE_PASSWORD \
  --key-pass env:KEY_PASSWORD --v4-signing-enabled false --out "$out" "$apk"
unset STORE_PASSWORD KEY_PASSWORD
"$tools/apksigner" verify --verbose --print-certs "$out" | tee "$RUNNER_TEMP/apk-signers.txt"
if [[ "$1" == sign ]]; then
  # SDK 37 reports "V3.0 Signer:" instead of "Signer #1". Require a single
  # signer and the same certificate for every signature scheme it reports.
  actual=$(awk '/ certificate SHA-256 digest: / {print tolower($NF)}' "$RUNNER_TEMP/apk-signers.txt" | sort -u)
  if ! grep -Fxq 'Number of signers: 1' "$RUNNER_TEMP/apk-signers.txt" ||
     [[ ! "$actual" =~ ^[0-9a-f]{64}$ || "$actual" != "${ANDROID_CERT_SHA256,,}" ]]; then
    echo "::error::Android signing certificate differs from the expected release certificate."
    exit 1
  fi
fi
"$tools/zipalign" -c -P 16 4 "$out"
unzip -Z1 "$out" > "$RUNNER_TEMP/apk-files.txt"
grep -Fx 'lib/arm64-v8a/libiptv_app_lib.so' "$RUNNER_TEMP/apk-files.txt"
"$tools/aapt" dump xmltree "$out" AndroidManifest.xml > "$RUNNER_TEMP/manifest.txt"
grep -F PlayerActivity "$RUNNER_TEMP/manifest.txt"
unzip -tq "$out"
