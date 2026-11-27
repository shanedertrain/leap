//! Cross-platform archive extraction, writeability detection, atomic binary
//! replacement, relaunch, and browser fallback (GPL-3.0-or-later).

use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use tar::Archive;

use crate::UpdateError;

/// Supported release target platforms matching `.github/workflows/release.yml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlatformTarget {
    LinuxX86_64,
    MacOsArm64,
    WindowsX86_64,
    Unsupported,
}

impl PlatformTarget {
    /// Detect the compiled binary's target platform.
    pub fn current() -> Self {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            Self::LinuxX86_64
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Self::MacOsArm64
        }
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            Self::WindowsX86_64
        }
        #[cfg(not(any(
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "windows", target_arch = "x86_64")
        )))]
        {
            Self::Unsupported
        }
    }

    /// Expected GitHub Release archive filename for `version` (without leading `v`).
    pub fn archive_filename(self, version: &str) -> Option<String> {
        let v = version.trim_start_matches('v');
        match self {
            Self::LinuxX86_64 => Some(format!("leap-{v}-linux-x86_64.tar.gz")),
            Self::MacOsArm64 => Some(format!("leap-{v}-macos-arm64.tar.gz")),
            Self::WindowsX86_64 => Some(format!("leap-{v}-windows-x86_64.zip")),
            Self::Unsupported => None,
        }
    }

    pub fn is_zip(self) -> bool {
        matches!(self, Self::WindowsX86_64)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "linux-x86_64",
            Self::MacOsArm64 => "macos-arm64",
            Self::WindowsX86_64 => "windows-x86_64",
            Self::Unsupported => "unsupported",
        }
    }
}

/// Whether this installation can be self-updated in place or requires manual download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallCapability {
    SelfUpdateSupported {
        install_dir: PathBuf,
    },
    ManualOnly {
        reason: String,
    },
}

/// Concrete local filesystem layout detected for the running executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallLayout {
    /// Standalone binaries (`leap` and/or `leap-desktop`) in a writable directory.
    StandaloneDir {
        exe_dir: PathBuf,
        current_exe_name: String,
        has_cli: bool,
        has_desktop: bool,
    },
    /// macOS `.app` bundle (`.../LEAP.app/Contents/MacOS/leap-desktop`).
    MacOsAppBundle {
        app_dir: PathBuf,
        parent_dir: PathBuf,
    },
    /// Read-only install path (e.g. `/usr/bin`, system package) — use browser fallback.
    ReadOnly {
        exe_path: PathBuf,
        reason: String,
    },
}

impl InstallLayout {
    pub fn capability(&self) -> InstallCapability {
        match self {
            Self::StandaloneDir { exe_dir, .. } => InstallCapability::SelfUpdateSupported {
                install_dir: exe_dir.clone(),
            },
            Self::MacOsAppBundle { app_dir, .. } => InstallCapability::SelfUpdateSupported {
                install_dir: app_dir.clone(),
            },
            Self::ReadOnly { reason, .. } => InstallCapability::ManualOnly {
                reason: reason.clone(),
            },
        }
    }
}

/// Inspect `current_exe` to determine how binaries should be replaced (and whether
/// the directory is writable by the current user).
pub fn detect_install_layout(current_exe: &Path) -> InstallLayout {
    let resolved = fs::canonicalize(current_exe).unwrap_or_else(|_| current_exe.to_path_buf());
    let Some(exe_dir) = resolved.parent() else {
        return InstallLayout::ReadOnly {
            exe_path: resolved,
            reason: "Unable to determine installation directory.".into(),
        };
    };

    // Detect macOS `.app` bundle layout: `.../LEAP.app/Contents/MacOS/leap-desktop`.
    if exe_dir.file_name().and_then(|n| n.to_str()) == Some("MacOS") {
        if let Some(contents) = exe_dir.parent() {
            if contents.file_name().and_then(|n| n.to_str()) == Some("Contents") {
                if let Some(app_dir) = contents.parent() {
                    if app_dir.extension().and_then(|e| e.to_str()) == Some("app") {
                        if let Some(parent_dir) = app_dir.parent() {
                            if probe_dir_writable(parent_dir) {
                                return InstallLayout::MacOsAppBundle {
                                    app_dir: app_dir.to_path_buf(),
                                    parent_dir: parent_dir.to_path_buf(),
                                };
                            }
                            let reason = format!(
                                "Application bundle folder {} is not writable by this user.",
                                parent_dir.display()
                            );
                            return InstallLayout::ReadOnly {
                                exe_path: resolved,
                                reason,
                            };
                        }
                    }
                }
            }
        }
    }

    if !probe_dir_writable(exe_dir) {
        let reason = format!(
            "Install directory {} is read-only (likely managed by a system package manager).",
            exe_dir.display()
        );
        return InstallLayout::ReadOnly {
            exe_path: resolved,
            reason,
        };
    }

    let current_exe_name = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("leap-desktop")
        .to_string();
    let cli_name = if cfg!(windows) { "leap.exe" } else { "leap" };
    let desktop_name = if cfg!(windows) {
        "leap-desktop.exe"
    } else {
        "leap-desktop"
    };

    InstallLayout::StandaloneDir {
        exe_dir: exe_dir.to_path_buf(),
        has_cli: exe_dir.join(cli_name).exists() || current_exe_name == cli_name,
        has_desktop: exe_dir.join(desktop_name).exists() || current_exe_name == desktop_name,
        current_exe_name,
    }
}

/// Probe write access in `dir` by creating and immediately removing a uniquely named file.
fn probe_dir_writable(dir: &Path) -> bool {
    let probe_name = format!(".leap-update-probe-{}", std::process::id());
    let probe_path = dir.join(probe_name);
    match File::create(&probe_path) {
        Ok(_) => {
            let _ = fs::remove_file(&probe_path);
            true
        }
        Err(_) => false,
    }
}

/// Safely extract a `.tar.gz` or `.zip` release archive into `dest_dir`,
/// rejecting any path traversal (`..` or absolute paths).
pub fn extract_archive_to(
    archive_path: &Path,
    dest_dir: &Path,
    is_zip: bool,
) -> Result<(), UpdateError> {
    fs::create_dir_all(dest_dir)?;
    if is_zip {
        extract_zip(archive_path, dest_dir)
    } else {
        extract_tar_gz(archive_path, dest_dir)
    }
}

fn sanitize_archive_rel_path(rel: &Path) -> Result<PathBuf, UpdateError> {
    let mut clean = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(UpdateError::ArchiveInvalid(format!(
                    "unsafe path inside release archive: {}",
                    rel.display()
                )));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(UpdateError::ArchiveInvalid("empty archive entry path".into()));
    }
    Ok(clean)
}

fn extract_tar_gz(archive_path: &Path, dest_dir: &Path) -> Result<(), UpdateError> {
    let file = File::open(archive_path)?;
    let gz = GzDecoder::new(file);
    let mut tar = Archive::new(gz);
    for entry_res in tar.entries()? {
        let mut entry = entry_res?;
        let rel = entry
            .path()
            .map_err(|e| UpdateError::ArchiveInvalid(e.to_string()))?
            .into_owned();
        if rel.as_os_str().is_empty() || rel == Path::new(".") {
            continue;
        }
        let clean = sanitize_archive_rel_path(&rel)?;
        let out_path = dest_dir.join(&clean);
        let entry_type = entry.header().entry_type();
        if entry_type.is_dir() {
            fs::create_dir_all(&out_path)?;
        } else if entry_type.is_file() {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&out_path)?;
            io::copy(&mut entry, &mut out)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(mode) = entry.header().mode() {
                    let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(mode));
                }
            }
        }
        // Intentionally skip symlinks/special device files for defense in depth.
    }
    Ok(())
}

fn extract_zip(archive_path: &Path, dest_dir: &Path) -> Result<(), UpdateError> {
    let file = File::open(archive_path)?;
    let mut zip =
        zip::ZipArchive::new(file).map_err(|e| UpdateError::ArchiveInvalid(e.to_string()))?;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| UpdateError::ArchiveInvalid(e.to_string()))?;
        let raw_name = entry.name().to_string();
        let rel = Path::new(&raw_name);
        if raw_name.ends_with('/') {
            let clean = sanitize_archive_rel_path(rel)?;
            fs::create_dir_all(dest_dir.join(clean))?;
            continue;
        }
        let clean = sanitize_archive_rel_path(rel)?;
        let out_path = dest_dir.join(clean);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&out_path)?;
        io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

/// Locate the extracted release root (handles archives containing a single
/// top-level `leap-<ver>-<arch>/` directory).
fn find_release_root(extracted_dir: &Path) -> PathBuf {
    if let Ok(mut entries) = fs::read_dir(extracted_dir) {
        if let Some(Ok(first)) = entries.next() {
            if first.path().is_dir() && entries.next().is_none() {
                return first.path();
            }
        }
    }
    extracted_dir.to_path_buf()
}

/// Atomically replace installed binaries from `extracted_dir` according to `layout`.
/// Returns the executable (or `.app`) path to relaunch.
pub fn apply_extracted_update(
    layout: &InstallLayout,
    extracted_dir: &Path,
) -> Result<PathBuf, UpdateError> {
    let release_root = find_release_root(extracted_dir);

    match layout {
        InstallLayout::ReadOnly { reason, .. } => Err(UpdateError::ReadOnlyInstall(reason.clone())),
        InstallLayout::MacOsAppBundle {
            app_dir,
            parent_dir,
        } => {
            let new_app_src = release_root.join("LEAP.app");
            if !new_app_src.is_dir() {
                return Err(UpdateError::ArchiveInvalid(
                    "macOS release archive does not contain LEAP.app".into(),
                ));
            }
            let staged_app = parent_dir.join(".LEAP.app.new");
            let backup_app = parent_dir.join(".LEAP.app.old");
            let _ = fs::remove_dir_all(&staged_app);
            let _ = fs::remove_dir_all(&backup_app);
            copy_dir_recursive(&new_app_src, &staged_app)?;

            fs::rename(app_dir, &backup_app)?;
            if let Err(e) = fs::rename(&staged_app, app_dir) {
                let _ = fs::rename(&backup_app, app_dir);
                return Err(UpdateError::Io(e));
            }
            let _ = fs::remove_dir_all(&backup_app);
            Ok(app_dir.clone())
        }
        InstallLayout::StandaloneDir {
            exe_dir,
            current_exe_name,
            has_cli,
            has_desktop,
        } => {
            let cli_name = if cfg!(windows) { "leap.exe" } else { "leap" };
            let desktop_name = if cfg!(windows) {
                "leap-desktop.exe"
            } else {
                "leap-desktop"
            };

            let mut to_install: Vec<&str> = Vec::new();
            if *has_desktop {
                to_install.push(desktop_name);
            }
            if *has_cli {
                to_install.push(cli_name);
            }
            if to_install.is_empty() {
                to_install.push(current_exe_name.as_str());
            }

            // First copy every target binary into a staged file inside `exe_dir`
            // (same filesystem guarantees atomic rename).
            let mut staged_pairs: Vec<(PathBuf, PathBuf, PathBuf)> = Vec::new();
            for bin in &to_install {
                let src = release_root.join(bin);
                if !src.is_file() {
                    return Err(UpdateError::ArchiveInvalid(format!(
                        "release archive is missing expected binary {bin}"
                    )));
                }
                let dest = exe_dir.join(bin);
                let staged = exe_dir.join(format!(".{bin}.leap-new"));
                let backup = exe_dir.join(format!("{bin}.old"));
                let _ = fs::remove_file(&staged);
                fs::copy(&src, &staged)?;
                set_executable(&staged)?;
                staged_pairs.push((staged, dest, backup));
            }

            // Swap each binary with rollback protection.
            let mut swapped: Vec<(PathBuf, PathBuf)> = Vec::new();
            for (staged, dest, backup) in &staged_pairs {
                if let Err(e) = swap_single_binary(staged, dest, backup) {
                    // Roll back any previously swapped binaries.
                    for (prev_dest, prev_backup) in swapped.iter().rev() {
                        if prev_backup.exists() {
                            let _ = fs::rename(prev_backup, prev_dest);
                        }
                    }
                    // Clean up remaining staged files.
                    for (s, _, _) in &staged_pairs {
                        let _ = fs::remove_file(s);
                    }
                    return Err(e);
                }
                swapped.push((dest.clone(), backup.clone()));
            }

            // On Unix we can unlink backups immediately; on Windows a running `.exe.old`
            // stays until cleaned up on the next startup.
            #[cfg(unix)]
            for (_, backup) in &swapped {
                let _ = fs::remove_file(backup);
            }

            Ok(exe_dir.join(current_exe_name))
        }
    }
}

fn swap_single_binary(staged: &Path, dest: &Path, backup: &Path) -> Result<(), UpdateError> {
    let _ = fs::remove_file(backup);
    if dest.exists() {
        fs::rename(dest, backup)?;
    }
    if let Err(e) = fs::rename(staged, dest) {
        if backup.exists() {
            let _ = fs::rename(backup, dest);
        }
        return Err(UpdateError::Io(e));
    }
    Ok(())
}

fn set_executable(path: &Path) -> Result<(), UpdateError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), UpdateError> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else if ty.is_file() {
            fs::copy(entry.path(), &dst_path)?;
            #[cfg(unix)]
            {
                if let Ok(meta) = entry.metadata() {
                    let _ = fs::set_permissions(&dst_path, meta.permissions());
                }
            }
        }
    }
    Ok(())
}

/// Remove any leftover `*.old` / `*.leap-new` artifacts from a previous update.
/// Safe to call unconditionally on startup; errors are ignored.
pub fn cleanup_stale_backups(current_exe: &Path) {
    let resolved = fs::canonicalize(current_exe).unwrap_or_else(|_| current_exe.to_path_buf());
    let Some(dir) = resolved.parent() else {
        return;
    };
    for name in [
        "leap.old",
        "leap-desktop.old",
        "leap.exe.old",
        "leap-desktop.exe.old",
        ".leap.leap-new",
        ".leap-desktop.leap-new",
        ".leap.exe.leap-new",
        ".leap-desktop.exe.leap-new",
    ] {
        let _ = fs::remove_file(dir.join(name));
    }
}

/// Spawn the newly installed LEAP Desktop binary with `--just-updated-from <previous_version>`.
pub fn relaunch_updated(relaunch_path: &Path, previous_version: &str) -> Result<(), UpdateError> {
    #[cfg(target_os = "macos")]
    {
        if relaunch_path.extension().and_then(|e| e.to_str()) == Some("app") {
            Command::new("open")
                .arg("-n")
                .arg(relaunch_path)
                .arg("--args")
                .arg("--just-updated-from")
                .arg(previous_version)
                .spawn()?;
            return Ok(());
        }
    }

    Command::new(relaunch_path)
        .arg("--just-updated-from")
        .arg(previous_version)
        .spawn()?;
    Ok(())
}

/// Open an `https://` URL in the user's default web browser.
pub fn open_url_in_browser(url: &str) -> Result<(), UpdateError> {
    if !url.starts_with("https://") {
        return Err(UpdateError::InvalidUrl(format!(
            "refusing to open non-HTTPS URL: {url}"
        )));
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(url).spawn()?;
    }
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd").args(["/C", "start", "", url]).spawn()?;
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        Command::new("xdg-open").arg(url).spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    #[test]
    fn tar_gz_extraction_and_atomic_swap_updates_both_binaries() {
        let dir = tempfile::tempdir().unwrap();
        let install_dir = dir.path().join("bin");
        fs::create_dir_all(&install_dir).unwrap();

        let cli_name = if cfg!(windows) { "leap.exe" } else { "leap" };
        let desktop_name = if cfg!(windows) {
            "leap-desktop.exe"
        } else {
            "leap-desktop"
        };

        let installed_cli = install_dir.join(cli_name);
        let installed_desktop = install_dir.join(desktop_name);
        fs::write(&installed_cli, b"OLD_CLI_1_1_0").unwrap();
        fs::write(&installed_desktop, b"OLD_DESKTOP_1_1_0").unwrap();

        // Build a mock release .tar.gz archive.
        let archive_path = dir.path().join("leap-1.2.0-test.tar.gz");
        {
            let file = File::create(&archive_path).unwrap();
            let enc = GzEncoder::new(file, Compression::default());
            let mut builder = tar::Builder::new(enc);

            for (name, payload) in [
                (format!("leap-1.2.0-test/{cli_name}"), b"NEW_CLI_1_2_0".as_slice()),
                (
                    format!("leap-1.2.0-test/{desktop_name}"),
                    b"NEW_DESKTOP_1_2_0".as_slice(),
                ),
            ] {
                let mut hdr = tar::Header::new_gnu();
                hdr.set_size(payload.len() as u64);
                hdr.set_mode(0o755);
                hdr.set_cksum();
                builder.append_data(&mut hdr, name, payload).unwrap();
            }
            builder.into_inner().unwrap().finish().unwrap();
        }

        let extracted = dir.path().join("extracted");
        extract_archive_to(&archive_path, &extracted, false).unwrap();

        let layout = detect_install_layout(&installed_desktop);
        assert!(matches!(layout, InstallLayout::StandaloneDir { has_cli: true, has_desktop: true, .. }));

        let relaunch = apply_extracted_update(&layout, &extracted).unwrap();
        assert_eq!(relaunch, installed_desktop);
        assert_eq!(fs::read(&installed_cli).unwrap(), b"NEW_CLI_1_2_0");
        assert_eq!(fs::read(&installed_desktop).unwrap(), b"NEW_DESKTOP_1_2_0");
    }

    #[test]
    fn zip_extraction_works_and_blocks_zip_slip() {
        let dir = tempfile::tempdir().unwrap();
        let good_zip = dir.path().join("good.zip");
        {
            let f = File::create(&good_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("leap-1.2.0-windows-x86_64/leap.exe", opts).unwrap();
            zw.write_all(b"WIN_CLI").unwrap();
            zw.finish().unwrap();
        }
        let out = dir.path().join("out");
        extract_archive_to(&good_zip, &out, true).unwrap();
        assert_eq!(
            fs::read(out.join("leap-1.2.0-windows-x86_64/leap.exe")).unwrap(),
            b"WIN_CLI"
        );

        let evil_zip = dir.path().join("evil.zip");
        {
            let f = File::create(&evil_zip).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("../escape.txt", opts).unwrap();
            zw.write_all(b"nope").unwrap();
            zw.finish().unwrap();
        }
        let err = extract_archive_to(&evil_zip, &dir.path().join("out2"), true).unwrap_err();
        assert!(matches!(err, UpdateError::ArchiveInvalid(_)));
    }

    #[cfg(unix)]
    #[test]
    fn readonly_directory_returns_manual_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let ro_dir = dir.path().join("ro_bin");
        fs::create_dir_all(&ro_dir).unwrap();
        let exe = ro_dir.join("leap-desktop");
        fs::write(&exe, b"bin").unwrap();
        fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();

        let layout = detect_install_layout(&exe);
        // Restore permissions before assertions so tempdir cleanup always succeeds.
        let _ = fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755));
        assert!(matches!(layout, InstallLayout::ReadOnly { .. }));
        assert!(matches!(
            layout.capability(),
            InstallCapability::ManualOnly { .. }
        ));
    }
}
