//! Only install a newer, signed build for this platform. The WebView can
//! confirm a build number, but never supplies a URL, checksum or destination.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Write, path::Path, time::Duration};
use tauri::{AppHandle, ipc::Channel};
use tempfile::NamedTempFile;
use tokio::sync::Mutex;

const RELEASES: &str = "https://github.com/Tarke4618/iptv/releases";
const PUBLIC: &str = include_str!("../../.github/scripts/update.pub");
const BUILD: &str = env!("IPTV_BUILD");
const AGENT: &str = concat!(
    "IPTV-Aggregator/",
    env!("CARGO_PKG_VERSION"),
    " (iptv.build.",
    env!("IPTV_BUILD"),
    "; updater)"
);
const LIMIT: u64 = 128 * 1024 * 1024;
static INSTALL: Mutex<bool> = Mutex::const_new(false);

fn target() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("iptv-app-linux-x86_64"),
        ("windows", "x86_64") => Some("iptv-app-windows-player-x86_64.zip"),
        ("android", "aarch64") => Some("iptv-app-android-arm64.apk"),
        _ => None,
    }
}

#[tauri::command]
pub fn app_build() -> serde_json::Value {
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"), "build": BUILD.parse::<u64>().unwrap(),
        "platform": std::env::consts::OS, "supported": target().is_some() && BUILD != "0"
    })
}

#[derive(Deserialize)]
struct Envelope {
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
struct Manifest {
    tag: String,
    build: u64,
    files: BTreeMap<String, Asset>,
}

#[derive(Deserialize)]
struct Asset {
    size: u64,
    sha256: String,
}

#[derive(Serialize)]
pub struct Update {
    tag: String,
    build: u64,
    size: u64,
    #[serde(skip)]
    sha256: String,
    #[serde(skip)]
    url: String,
}

fn verify(bytes: &[u8], key: &str, installed: u64, name: &str) -> Result<Option<Update>> {
    let signed: Envelope = serde_json::from_slice(bytes).context("Invalid update manifest")?;
    // Ed25519 SubjectPublicKeyInfo: 12-byte DER prefix and 32-byte public key.
    let der = STANDARD.decode(key.lines().nth(1).context("Missing public key")?)?;
    ensure!(der.len() == 44, "Invalid public key");
    signature::UnparsedPublicKey::new(&signature::ED25519, &der[12..])
        .verify(
            signed.payload.as_bytes(),
            &STANDARD.decode(signed.signature)?,
        )
        .map_err(|_| anyhow::anyhow!("Update signature verification failed"))?;
    let Manifest {
        tag,
        build,
        mut files,
    } = serde_json::from_str(&signed.payload)?;
    ensure!(
        tag.starts_with('v')
            && (2..=96).contains(&tag.len())
            && tag
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        "Invalid release tag"
    );
    if build <= installed {
        return Ok(None);
    }
    let Asset { size, sha256 } = files
        .remove(name)
        .context("No update available for this platform")?;
    ensure!(
        (1..=LIMIT).contains(&size)
            && sha256.len() == 64
            && sha256.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid update details"
    );
    Ok(Some(Update {
        url: format!("{RELEASES}/download/{tag}/{name}"),
        tag,
        build,
        size,
        sha256,
    }))
}

fn client() -> Result<reqwest::Client> {
    Ok(iptv_aggregator::http_client()
        .user_agent(AGENT)
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(25))
        .build()?)
}

async fn latest() -> Result<Option<Update>> {
    let name = target().context("No release for this platform")?;
    let mut response = client()?
        .get(format!("{RELEASES}/latest/download/update.json"))
        .timeout(Duration::from_secs(20))
        .header("Cache-Control", "no-cache")
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= 16384,
            "Unexpected update manifest size"
        );
        bytes.extend_from_slice(&chunk);
    }
    verify(&bytes, PUBLIC, BUILD.parse()?, name)
}

#[tauri::command]
pub async fn check_update() -> Result<Option<Update>, String> {
    latest().await.map_err(message)
}

fn message(err: anyhow::Error) -> String {
    if let Some(e) = err.downcast_ref::<reqwest::Error>() {
        // A redirect to release storage may carry a temporary query string.
        return match e.status() {
            Some(s) => format!("GitHub returned {s}. Try again later."),
            None => "Could not reach GitHub. Check your connection and try again.".into(),
        };
    }
    format!("{err:#}")
}

fn hex(digest: Sha256) -> String {
    use std::fmt::Write;
    let mut result = String::with_capacity(64);
    for byte in digest.finalize() {
        write!(result, "{byte:02x}").unwrap();
    }
    result
}

impl Update {
    fn check_file(&self, size: u64, digest: Sha256) -> Result<()> {
        ensure!(
            size == self.size && hex(digest) == self.sha256,
            "Incomplete or damaged update. Download it again."
        );
        Ok(())
    }

    async fn download(
        &self,
        directory: &Path,
        mut progress: impl FnMut(u64),
    ) -> Result<NamedTempFile> {
        let mut file = NamedTempFile::new_in(directory)
            .context("Cannot write here. Move the app to a writable folder and try again")?;
        let mut response = client()?
            .get(&self.url)
            .timeout(Duration::from_secs(600))
            .send()
            .await?
            .error_for_status()?;
        let mut digest = Sha256::new();
        let (mut size, mut percent) = (0, 0);
        while let Some(chunk) = response.chunk().await? {
            size += chunk.len() as u64;
            ensure!(size <= self.size, "Update is larger than expected");
            digest.update(&chunk);
            file.write_all(&chunk)?;
            let next = 100 * size / self.size;
            if percent != next {
                percent = next;
                progress(percent);
            }
        }
        self.check_file(size, digest)?;
        file.as_file().sync_all()?;
        Ok(file)
    }
}

#[cfg(target_os = "windows")]
use replace_windows as replace;

#[cfg(any(target_os = "windows", test))]
fn replace_windows(file: NamedTempFile, exe: &Path) -> Result<()> {
    use std::io::Read;
    use std::{fs, io};
    let dir = exe.parent().context("Missing application directory")?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut extract = |name: &str| -> Result<NamedTempFile> {
        let entry = archive.by_name(name)?;
        let expected = entry.size();
        ensure!(
            entry.is_file() && (1..=LIMIT).contains(&expected),
            "Unexpected player file"
        );
        let mut output = NamedTempFile::new_in(dir)?;
        let size = io::copy(&mut entry.take(expected + 1), &mut output)?;
        ensure!(size == expected, "Incomplete player file");
        output.as_file().sync_all()?;
        Ok(output)
    };
    // Extract only the two fixed filenames. Never expand arbitrary ZIP paths.
    let new_exe = extract("iptv-app-windows-x86_64.exe")?;
    let new_dll = extract("libmpv-2.dll")?;
    let dll = dir.join("libmpv-2.dll");
    let previous = exe.with_extension("exe.iptv-previous");
    ensure!(exe != dll, "Unexpected application name");
    // Windows locks the running image but permits a same-volume rename.
    // Retain the prior binary until the next upgrade. Restore it on failure.
    fs::rename(exe, &previous).context("Close other copies of IPTV and try again")?;
    if let Err(err) = new_exe.persist(exe) {
        fs::rename(&previous, exe)?;
        return Err(err.into());
    }
    if let Err(err) = new_dll.persist(&dll) {
        fs::rename(&previous, exe)?;
        return Err(err).context("Close the video player and try again");
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "android")))]
fn replace(file: NamedTempFile, exe: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = exe.metadata()?.permissions().mode() & 0o777;
    file.as_file()
        .set_permissions(std::fs::Permissions::from_mode(mode))?;
    file.persist(exe)?;
    Ok(())
}

#[cfg(not(target_os = "android"))]
async fn apply(app: AppHandle, update: Update, progress: Channel<u64>) -> Result<()> {
    let exe = std::env::current_exe()?;
    let dir = exe.parent().context("Missing application directory")?;
    let file = update
        .download(dir, |n| {
            let _ = progress.send(n);
        })
        .await?;
    tauri::async_runtime::spawn_blocking(move || replace(file, &exe)).await??;
    app.request_restart();
    Ok(())
}

#[cfg(target_os = "android")]
async fn apply(app: AppHandle, update: Update, progress: Channel<u64>) -> Result<()> {
    use tauri::Manager;
    let dir = app.path().app_cache_dir()?.join("updates");
    std::fs::create_dir_all(&dir)?;
    let file = update
        .download(&dir, |n| {
            let _ = progress.send(n);
        })
        .await?;
    file.persist(dir.join("update.apk"))?;
    crate::player::install_apk(&app).await
}

async fn install(app: AppHandle, build: u64, progress: Channel<u64>) -> Result<()> {
    let mut installed = INSTALL.try_lock().context("An update is in progress")?;
    ensure!(!*installed, "Restart to finish the update");
    ensure!(BUILD != "0", "Development builds cannot install updates");
    let update = latest()
        .await?
        .filter(|item| item.build == build)
        .context("The latest release changed. Check again before installing.")?;
    apply(app, update, progress).await?;
    *installed = !cfg!(target_os = "android");
    Ok(())
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    build: u64,
    progress: Channel<u64>,
) -> Result<(), String> {
    install(app, build, progress).await.map_err(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::json;

    #[test]
    fn signed_platform_and_build_only() {
        let signer = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
        let der = [&[0; 12][..], signer.public_key().as_ref()].concat();
        let key = format!("-----BEGIN PUBLIC KEY-----\n{}\n", STANDARD.encode(der));
        let asset = target().unwrap();
        let hash = hex(Sha256::new_with_prefix(b"app"));
        let signed = |tag: &str, size: u64| {
            let payload =
                json!({"tag":tag,"build":39,"files":{(asset):{"size":size,"sha256":hash}}})
                    .to_string();
            let signature = STANDARD.encode(signer.sign(payload.as_bytes()));
            json!({"payload":payload,"signature":signature}).to_string()
        };
        let good = signed("v20261222-100000-39", 3);
        let parsed = verify(good.as_bytes(), &key, 38, asset).unwrap().unwrap();
        assert_eq!(
            parsed.url,
            format!("{RELEASES}/download/v20261222-100000-39/{asset}")
        );
        assert!(
            parsed
                .check_file(3, Sha256::new_with_prefix(b"app"))
                .is_ok()
        );
        assert!(
            parsed
                .check_file(2, Sha256::new_with_prefix(b"app"))
                .is_err()
        );
        assert!(
            parsed
                .check_file(3, Sha256::new_with_prefix(b"bad"))
                .is_err()
        );
        for build in [39, 40] {
            assert!(
                verify(good.as_bytes(), &key, build, asset)
                    .unwrap()
                    .is_none()
            );
        }
        for invalid in [
            good.replace("39", "40"),
            signed("v../oops", 3),
            signed("v1", 0),
            signed("v1", LIMIT + 1),
        ] {
            assert!(verify(invalid.as_bytes(), &key, 38, asset).is_err());
        }
        assert!(verify(good.as_bytes(), &key, 38, "other").is_err());
        assert!(verify(good.as_bytes(), PUBLIC, 38, asset).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_install_preserves_executable_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("iptv");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o750)).unwrap();
        let mut file = NamedTempFile::new_in(&dir).unwrap();
        file.write_all(b"new").unwrap();
        replace(file, &path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o750);
    }

    #[test]
    fn player_zip_install_and_rollback() -> Result<()> {
        use std::fs;
        use zip::{ZipWriter, write::SimpleFileOptions};
        let dir = tempfile::tempdir()?;
        let exe = dir.path().join("My IPTV.exe");
        let dll = dir.path().join("libmpv-2.dll");
        let package = |include_dll| -> Result<NamedTempFile> {
            let mut archive = ZipWriter::new(NamedTempFile::new_in(&dir)?);
            let opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            archive.start_file("iptv-app-windows-x86_64.exe", opts)?;
            archive.write_all(b"new")?;
            if include_dll {
                archive.start_file("libmpv-2.dll", opts)?;
                archive.write_all(b"player")?;
            }
            archive.start_file("GUIDE.md", opts)?;
            archive.write_all(b"guide")?;
            Ok(archive.finish()?)
        };
        fs::write(&exe, b"old")?;
        assert!(replace_windows(package(false)?, &exe).is_err());
        assert_eq!(fs::read(&exe)?, b"old");
        fs::create_dir(&dll)?;
        assert!(replace_windows(package(true)?, &exe).is_err());
        assert_eq!(fs::read(&exe)?, b"old");
        fs::remove_dir(&dll)?;
        fs::write(&dll, b"old player")?;
        replace_windows(package(true)?, &exe)?;
        assert_eq!(fs::read(&exe)?, b"new");
        assert_eq!(fs::read(&dll)?, b"player");
        assert!(!dir.path().join("GUIDE.md").exists());
        replace_windows(package(true)?, &exe)?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires a published signed release and network access"]
    async fn public_update_download() {
        let update = latest().await.unwrap().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut pct = 0;
        let file = update.download(dir.path(), |n| pct = n).await.unwrap();
        assert_eq!(file.as_file().metadata().unwrap().len(), update.size);
        assert_eq!(pct, 100);
        println!("Verified {} ({} bytes)", update.tag, update.size);
    }
}
