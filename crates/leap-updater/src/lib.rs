//! LEAP self-updater, GitHub Release discovery, OpenPGP Ed25519 verification,
//! and atomic cross-platform binary installer (GPL-3.0-or-later).

pub mod github;
pub mod install;
pub mod prefs;
pub mod verify;

use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use github::{
    format_aggregated_changelog, format_date_short, parse_releases_json, parse_semver,
    ReleaseAsset, ReleaseEntry, DEFAULT_RELEASES_API_URL, DEFAULT_RELEASES_PAGE_URL,
};
pub use install::{
    cleanup_stale_backups, detect_install_layout, open_url_in_browser, relaunch_updated,
    InstallCapability, InstallLayout, PlatformTarget,
};
pub use prefs::{
    default_prefs_path, now_unix, UpdaterPrefs, DEFAULT_CHECK_INTERVAL_HOURS,
    DEFAULT_REMIND_SNOOZE_SECS,
};
pub use verify::{
    parse_sha256sums, sha256_hex, verify_openpgp_ed25519_detached, verify_release_signature,
    RELEASE_SIGNING_ED25519_PUBKEY, RELEASE_SIGNING_KEY_FINGERPRINT,
};

/// Workspace version compiled into this binary.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Embedded repository `CHANGELOG.md` for offline "What's New" rendering.
pub const EMBEDDED_CHANGELOG_MD: &str = include_str!("../../../CHANGELOG.md");

/// Errors produced by update discovery, verification, or installation.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("network request failed: {0}")]
    Network(String),
    #[error("invalid JSON response: {0}")]
    Json(String),
    #[error("invalid semantic version {0}")]
    InvalidVersion(String),
    #[error("signature verification failed: {0}")]
    SignatureInvalid(String),
    #[error("SHA-256 checksum mismatch for {file}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        file: String,
        expected: String,
        actual: String,
    },
    #[error("missing required release asset: {0}")]
    MissingAsset(String),
    #[error("invalid release archive: {0}")]
    ArchiveInvalid(String),
    #[error("cannot self-update in read-only directory: {0}")]
    ReadOnlyInstall(String),
    #[error("config path is unavailable on this platform")]
    ConfigPathUnavailable,
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Configuration for running an update check or install.
#[derive(Debug, Clone)]
pub struct UpdaterConfig {
    pub current_version: String,
    pub api_url: String,
    pub platform: PlatformTarget,
    pub include_prereleases: bool,
    /// When `true` (default for production), `SHA256SUMS.txt.asc` MUST be present
    /// and verify against `signing_pubkey`.
    pub require_signature: bool,
    pub signing_pubkey: [u8; 32],
    /// Optional explicit executable path (defaults to `std::env::current_exe()`).
    pub current_exe: Option<PathBuf>,
}

impl Default for UpdaterConfig {
    fn default() -> Self {
        let api_url = std::env::var("LEAP_UPDATE_API_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_RELEASES_API_URL.to_string());
        Self {
            current_version: CURRENT_VERSION.to_string(),
            api_url,
            platform: PlatformTarget::current(),
            include_prereleases: false,
            require_signature: true,
            signing_pubkey: RELEASE_SIGNING_ED25519_PUBKEY,
            current_exe: None,
        }
    }
}

/// Summary of an available update, ready to present in Desktop UI or CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub latest_tag: String,
    pub title: String,
    pub published_at: String,
    pub release_url: String,
    pub releases: Vec<ReleaseEntry>,
    pub aggregated_changelog: String,
    pub target_asset: Option<ReleaseAsset>,
    pub sha256sums_url: Option<String>,
    pub sha256sums_sig_url: Option<String>,
    pub install_capability: InstallCapability,
}

impl UpdateInfo {
    /// Returns `true` when in-app self-update can download, verify, and swap binaries.
    pub fn can_self_update(&self) -> bool {
        matches!(
            self.install_capability,
            InstallCapability::SelfUpdateSupported { .. }
        ) && self.target_asset.is_some()
            && self.sha256sums_url.is_some()
    }
}

/// Live progress notifications emitted during download, verify, and install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateProgress {
    Checking,
    DownloadingChecksums,
    VerifyingSignature,
    DownloadingArchive {
        downloaded: u64,
        total: Option<u64>,
    },
    VerifyingChecksum,
    Extracting,
    Installing,
    ReadyToRestart {
        relaunch_path: PathBuf,
        new_version: String,
    },
}

/// Check GitHub Releases for versions newer than `config.current_version`.
/// Returns `Ok(None)` if already on the latest version.
pub fn check_for_updates(config: &UpdaterConfig) -> Result<Option<UpdateInfo>, UpdateError> {
    let releases = github::fetch_newer_releases(config)?;
    build_update_info(config, releases)
}

/// Convert a pre-fetched list of newer releases into an [`UpdateInfo`] with
/// platform asset resolution and install-capability probing.
pub fn build_update_info(
    config: &UpdaterConfig,
    releases: Vec<ReleaseEntry>,
) -> Result<Option<UpdateInfo>, UpdateError> {
    let Some(latest) = releases.first().cloned() else {
        return Ok(None);
    };

    let expected_archive = config.platform.archive_filename(&latest.version);
    let target_asset = expected_archive
        .as_deref()
        .and_then(|name| latest.assets.iter().find(|a| a.name == name).cloned());
    let sha256sums_url = latest
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .map(|a| a.browser_download_url.clone());
    let sha256sums_sig_url = latest
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt.asc")
        .map(|a| a.browser_download_url.clone());

    let install_capability = if expected_archive.is_none() {
        InstallCapability::ManualOnly {
            reason: format!(
                "No prebuilt release archive for platform `{}`.",
                config.platform.label()
            ),
        }
    } else if target_asset.is_none() || sha256sums_url.is_none() {
        InstallCapability::ManualOnly {
            reason: "Release assets or SHA256SUMS.txt are not yet attached to this release.".into(),
        }
    } else {
        let exe = config
            .current_exe
            .clone()
            .or_else(|| std::env::current_exe().ok());
        match exe {
            Some(p) => detect_install_layout(&p).capability(),
            None => InstallCapability::ManualOnly {
                reason: "Unable to resolve current executable path.".into(),
            },
        }
    };

    let aggregated_changelog = format_aggregated_changelog(&releases);
    Ok(Some(UpdateInfo {
        current_version: config.current_version.clone(),
        latest_version: latest.version,
        latest_tag: latest.tag_name,
        title: latest.title,
        published_at: latest.published_at,
        release_url: latest.html_url,
        releases,
        aggregated_changelog,
        target_asset,
        sha256sums_url,
        sha256sums_sig_url,
        install_capability,
    }))
}

/// Download `SHA256SUMS.txt` (+ `.asc`), verify Ed25519 signature, stream-download
/// the platform archive while hashing SHA-256, verify checksum, extract, and
/// atomically swap installed binaries. Returns the path to relaunch.
pub fn download_verify_and_install(
    config: &UpdaterConfig,
    info: &UpdateInfo,
    on_progress: &mut dyn FnMut(UpdateProgress),
) -> Result<PathBuf, UpdateError> {
    let exe_path = config
        .current_exe
        .clone()
        .or_else(|| std::env::current_exe().ok())
        .ok_or_else(|| UpdateError::ReadOnlyInstall("cannot resolve current executable".into()))?;
    let layout = detect_install_layout(&exe_path);
    if let InstallLayout::ReadOnly { reason, .. } = &layout {
        return Err(UpdateError::ReadOnlyInstall(reason.clone()));
    }

    let asset = info
        .target_asset
        .as_ref()
        .ok_or_else(|| UpdateError::MissingAsset("matching platform release archive".into()))?;
    let sums_url = info
        .sha256sums_url
        .as_ref()
        .ok_or_else(|| UpdateError::MissingAsset("SHA256SUMS.txt".into()))?;

    on_progress(UpdateProgress::DownloadingChecksums);
    let meta_agent = github::build_agent(&config.current_version, 30);
    let sums_bytes = download_bytes(&meta_agent, sums_url)?;

    if config.require_signature {
        let sig_url = info
            .sha256sums_sig_url
            .as_ref()
            .ok_or_else(|| UpdateError::MissingAsset("SHA256SUMS.txt.asc".into()))?;
        let sig_bytes = download_bytes(&meta_agent, sig_url)?;
        let sig_text = String::from_utf8(sig_bytes)
            .map_err(|_| UpdateError::SignatureInvalid("signature is not valid UTF-8".into()))?;
        on_progress(UpdateProgress::VerifyingSignature);
        verify_openpgp_ed25519_detached(&sums_bytes, &sig_text, &config.signing_pubkey)?;
    }

    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|_| UpdateError::ArchiveInvalid("SHA256SUMS.txt is not valid UTF-8".into()))?;
    let checksums = parse_sha256sums(&sums_text);
    let expected_sha256 = checksums
        .get(&asset.name)
        .ok_or_else(|| {
            UpdateError::MissingAsset(format!("{} entry in SHA256SUMS.txt", asset.name))
        })?
        .clone();

    let work_dir = tempfile::tempdir()?;
    let archive_path = work_dir.path().join(&asset.name);

    // Stream-download archive and compute SHA-256 on the fly.
    let dl_agent = github::build_agent(&config.current_version, 300);
    let mut resp = dl_agent
        .get(&asset.browser_download_url)
        .call()
        .map_err(|e| UpdateError::Network(e.to_string()))?;
    let total = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .or_else(|| (asset.size > 0).then_some(asset.size));

    let mut reader = resp.body_mut().as_reader();
    let mut out_file = File::create(&archive_path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;

    on_progress(UpdateProgress::DownloadingArchive { downloaded: 0, total });
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| UpdateError::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        out_file.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;
        on_progress(UpdateProgress::DownloadingArchive { downloaded, total });
    }
    out_file.flush()?;
    drop(out_file);

    on_progress(UpdateProgress::VerifyingChecksum);
    let actual_sha256 = format!("{:x}", hasher.finalize());
    if actual_sha256 != expected_sha256 {
        return Err(UpdateError::ChecksumMismatch {
            file: asset.name.clone(),
            expected: expected_sha256,
            actual: actual_sha256,
        });
    }

    on_progress(UpdateProgress::Extracting);
    let extracted_dir = work_dir.path().join("extracted");
    install::extract_archive_to(&archive_path, &extracted_dir, config.platform.is_zip())?;

    on_progress(UpdateProgress::Installing);
    let relaunch_path = install::apply_extracted_update(&layout, &extracted_dir)?;
    on_progress(UpdateProgress::ReadyToRestart {
        relaunch_path: relaunch_path.clone(),
        new_version: info.latest_version.clone(),
    });
    Ok(relaunch_path)
}

fn download_bytes(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, UpdateError> {
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| UpdateError::Network(e.to_string()))?;
    resp.body_mut()
        .read_to_vec()
        .map_err(|e| UpdateError::Network(e.to_string()))
}

/// Extract the Markdown section for a specific `version` (e.g. `"1.2.0"`) from
/// `CHANGELOG.md` (Keep a Changelog `## [X.Y.Z]` format).
pub fn extract_version_changelog(full_changelog_md: &str, version: &str) -> Option<String> {
    let clean_ver = version.trim().trim_start_matches('v');
    let needle = format!("## [{clean_ver}]");
    let mut collecting = false;
    let mut lines: Vec<&str> = Vec::new();
    for line in full_changelog_md.lines() {
        if line.starts_with("## [") {
            if collecting {
                break;
            }
            if line.starts_with(&needle) {
                collecting = true;
                lines.push(line);
            }
        } else if collecting {
            lines.push(line);
        }
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n").trim().to_string())
    }
}

/// Convenience helper returning the embedded changelog entry for the currently
/// running version (or the full embedded `CHANGELOG.md` if a section isn't found).
pub fn current_version_changelog() -> String {
    extract_version_changelog(EMBEDDED_CHANGELOG_MD, CURRENT_VERSION)
        .unwrap_or_else(|| EMBEDDED_CHANGELOG_MD.to_string())
}

/// Returns `true` if `LEAP_NO_UPDATE_CHECK` is set to a truthy value (`1`, `true`, `yes`).
pub fn update_check_disabled_by_env() -> bool {
    std::env::var("LEAP_NO_UPDATE_CHECK")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

/// Helper to check whether `a > b` using SemVer comparison.
pub fn is_newer_version(candidate: &str, baseline: &str) -> bool {
    match (parse_semver(candidate), parse_semver(baseline)) {
        (Ok(a), Ok(b)) => a > b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn extract_version_changelog_finds_v120_section() {
        let entry = extract_version_changelog(EMBEDDED_CHANGELOG_MD, "1.2.0")
            .expect("CHANGELOG.md must contain [1.2.0]");
        assert!(entry.starts_with("## [1.2.0]"));
        assert!(entry.contains("10M-Row"));
        assert!(!entry.contains("## [1.1.0]"));
    }

    #[test]
    fn loopback_end_to_end_check_download_verify_and_swap() {
        let dir = tempfile::tempdir().unwrap();
        let install_dir = dir.path().join("install");
        std::fs::create_dir_all(&install_dir).unwrap();

        let cli_name = if cfg!(windows) { "leap.exe" } else { "leap" };
        let desktop_name = if cfg!(windows) {
            "leap-desktop.exe"
        } else {
            "leap-desktop"
        };
        let installed_cli = install_dir.join(cli_name);
        let installed_desktop = install_dir.join(desktop_name);
        std::fs::write(&installed_cli, b"OLD_CLI").unwrap();
        std::fs::write(&installed_desktop, b"OLD_DESKTOP").unwrap();

        let archive_name = "leap-1.3.0-linux-x86_64.tar.gz";
        let mut archive_bytes = Vec::new();
        {
            let enc = GzEncoder::new(&mut archive_bytes, Compression::default());
            let mut builder = tar::Builder::new(enc);
            for (rel, body) in [
                (format!("leap-1.3.0-linux-x86_64/{cli_name}"), b"NEW_CLI_1_3_0".as_slice()),
                (
                    format!("leap-1.3.0-linux-x86_64/{desktop_name}"),
                    b"NEW_DESKTOP_1_3_0".as_slice(),
                ),
            ] {
                let mut hdr = tar::Header::new_gnu();
                hdr.set_size(body.len() as u64);
                hdr.set_mode(0o755);
                hdr.set_cksum();
                builder.append_data(&mut hdr, rel, body).unwrap();
            }
            builder.into_inner().unwrap().finish().unwrap();
        }
        let archive_sha = sha256_hex(&archive_bytes);
        let sums_body = format!("{archive_sha}  {archive_name}\n");

        // Spin up a local loopback HTTP server serving /releases, /SHA256SUMS.txt, and /archive.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");

        let releases_json = serde_json::json!([
            {
                "tag_name": "v1.3.0",
                "name": "LEAP v1.3.0",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-12-01T12:00:00Z",
                "html_url": "https://github.com/shanedertrain/leap/releases/tag/v1.3.0",
                "body": "## Highlights\n- In-app updater\n- Changelog viewer",
                "assets": [
                    {
                        "name": archive_name,
                        "browser_download_url": format!("{base_url}/archive"),
                        "size": archive_bytes.len()
                    },
                    {
                        "name": "SHA256SUMS.txt",
                        "browser_download_url": format!("{base_url}/sums"),
                        "size": sums_body.len()
                    }
                ]
            }
        ])
        .to_string();

        let archive_bytes = Arc::new(archive_bytes);
        let sums_bytes = Arc::new(sums_body.into_bytes());
        let releases_bytes = Arc::new(releases_json.into_bytes());

        let server = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                reader.read_line(&mut req_line).unwrap();
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if h.trim().is_empty() {
                        break;
                    }
                }
                let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                let (ctype, payload): (&str, &[u8]) = match path {
                    "/releases" => ("application/json", &releases_bytes),
                    "/sums" => ("text/plain", &sums_bytes),
                    "/archive" => ("application/octet-stream", &archive_bytes),
                    _ => ("text/plain", b"not found"),
                };
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    payload.len()
                );
                stream.write_all(header.as_bytes()).unwrap();
                stream.write_all(payload).unwrap();
                stream.flush().unwrap();
            }
        });

        let cfg = UpdaterConfig {
            current_version: "1.2.0".into(),
            api_url: format!("{base_url}/releases"),
            platform: PlatformTarget::LinuxX86_64,
            include_prereleases: false,
            require_signature: false, // signature verification tested separately in verify::tests
            signing_pubkey: RELEASE_SIGNING_ED25519_PUBKEY,
            current_exe: Some(installed_desktop.clone()),
        };

        let info = check_for_updates(&cfg)
            .unwrap()
            .expect("1.3.0 should be detected as newer than 1.2.0");
        assert_eq!(info.latest_version, "1.3.0");
        assert!(info.can_self_update());
        assert!(info.aggregated_changelog.contains("In-app updater"));

        let mut saw_download = false;
        let mut saw_ready = false;
        let relaunch = download_verify_and_install(&cfg, &info, &mut |p| match p {
            UpdateProgress::DownloadingArchive { .. } => saw_download = true,
            UpdateProgress::ReadyToRestart { .. } => saw_ready = true,
            _ => {}
        })
        .unwrap();

        server.join().unwrap();
        assert!(saw_download);
        assert!(saw_ready);
        assert_eq!(relaunch, installed_desktop);
        assert_eq!(std::fs::read(&installed_cli).unwrap(), b"NEW_CLI_1_3_0");
        assert_eq!(
            std::fs::read(&installed_desktop).unwrap(),
            b"NEW_DESKTOP_1_3_0"
        );
    }
}
