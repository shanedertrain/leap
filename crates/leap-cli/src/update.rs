//! `leap update` CLI subcommand — check, display changelog, verify SHA-256 &
//! Ed25519 signature, and atomically self-update LEAP binaries (GPL-3.0-or-later).

use std::io::{self, Write};

use clap::Args;
use leap_core::LeapError;
use leap_updater::{
    check_for_updates, download_verify_and_install, format_date_short, InstallCapability,
    UpdateProgress, UpdaterConfig, CURRENT_VERSION, RELEASE_SIGNING_KEY_FINGERPRINT,
};

#[derive(Args, Debug)]
pub struct UpdateArgs {
    /// Only check whether a newer release is available; do not download or install.
    #[arg(long)]
    pub check: bool,
    /// Emit machine-readable JSON output (implies `--check` unless installing).
    #[arg(long)]
    pub json: bool,
    /// Skip interactive confirmation prompt and install immediately.
    #[arg(short = 'y', long)]
    pub yes: bool,
    /// Include prereleases when checking GitHub Releases.
    #[arg(long)]
    pub prerelease: bool,
    /// Override current version for testing update discovery against live releases.
    #[arg(long, hide = true)]
    pub simulate_current_version: Option<String>,
}

pub fn run_update_command(args: UpdateArgs) -> Result<String, LeapError> {
    let mut config = UpdaterConfig::default();
    config.include_prereleases = args.prerelease;
    if let Some(sim) = args.simulate_current_version {
        config.current_version = sim;
    }

    let maybe_info = check_for_updates(&config).map_err(|e| LeapError::Storage(e.to_string()))?;

    let Some(info) = maybe_info else {
        if args.json {
            let out = serde_json::json!({
                "status": "up_to_date",
                "current_version": config.current_version,
                "latest_version": config.current_version,
            });
            return Ok(serde_json::to_string_pretty(&out).unwrap_or_default());
        }
        return Ok(format!(
            "LEAP v{} is already up to date.",
            config.current_version
        ));
    };

    if args.check {
        if args.json {
            let out = serde_json::json!({
                "status": "update_available",
                "current_version": info.current_version,
                "latest_version": info.latest_version,
                "latest_tag": info.latest_tag,
                "published_at": info.published_at,
                "release_url": info.release_url,
                "can_self_update": info.can_self_update(),
                "install_capability": info.install_capability,
                "changelog": info.aggregated_changelog,
            });
            return Ok(serde_json::to_string_pretty(&out).unwrap_or_default());
        }
        let date = format_date_short(&info.published_at);
        let mut msg = format!(
            "Update available: LEAP v{} -> v{} ({})\nRelease: {}\n\n{}\n",
            info.current_version,
            info.latest_version,
            if date.is_empty() { "published" } else { date },
            info.release_url,
            info.aggregated_changelog
        );
        if !info.can_self_update() {
            if let InstallCapability::ManualOnly { ref reason } = info.install_capability {
                msg.push_str(&format!("\nNote: {reason}\nDownload manually: {}\n", info.release_url));
            }
        } else {
            msg.push_str("\nRun `leap update` to download, verify, and install.\n");
        }
        return Ok(msg);
    }

    // Print changelog before asking confirmation / installing.
    eprintln!(
        "LEAP update available: v{} -> v{}",
        info.current_version, info.latest_version
    );
    eprintln!("Release URL: {}", info.release_url);
    eprintln!(
        "Verification: SHA-256 + Ed25519 signature (key {})",
        RELEASE_SIGNING_KEY_FINGERPRINT
    );
    eprintln!("\n--- Changelog ---\n{}\n-----------------\n", info.aggregated_changelog);

    if !info.can_self_update() {
        let reason = match &info.install_capability {
            InstallCapability::ManualOnly { reason } => reason.as_str(),
            _ => "No matching prebuilt platform archive found.",
        };
        return Err(LeapError::Storage(format!(
            "cannot self-update automatically: {reason}\nDownload manually from: {}",
            info.release_url
        )));
    }

    if !args.yes {
        eprint!(
            "Download, verify, and install LEAP v{}? [y/N]: ",
            info.latest_version
        );
        let _ = io::stderr().flush();
        let mut line = String::new();
        io::stdin()
            .read_line(&mut line)
            .map_err(|e| LeapError::Storage(e.to_string()))?;
        let answer = line.trim().to_ascii_lowercase();
        if answer != "y" && answer != "yes" {
            return Ok("Update cancelled.".to_string());
        }
    }

    let mut last_pct: u8 = 255;
    let relaunch_path = download_verify_and_install(&config, &info, &mut |progress| match progress {
        UpdateProgress::DownloadingChecksums => {
            eprintln!("[1/5] Downloading SHA256SUMS.txt and Ed25519 signature...");
        }
        UpdateProgress::VerifyingSignature => {
            eprintln!("[2/5] Verifying OpenPGP Ed25519 release signature...");
        }
        UpdateProgress::DownloadingArchive { downloaded, total } => {
            if let Some(t) = total {
                if t > 0 {
                    let pct = ((downloaded.saturating_mul(100)) / t).min(100) as u8;
                    if last_pct == 255 || pct >= last_pct.saturating_add(10) || pct == 100 {
                        last_pct = pct;
                        eprintln!(
                            "[3/5] Downloading archive: {:.1} / {:.1} MB ({pct}%)",
                            downloaded as f64 / (1024.0 * 1024.0),
                            t as f64 / (1024.0 * 1024.0)
                        );
                    }
                }
            }
        }
        UpdateProgress::VerifyingChecksum => {
            eprintln!("[4/5] Verifying SHA-256 checksum...");
        }
        UpdateProgress::Extracting => {
            eprintln!("[5/5] Extracting and atomically swapping binaries...");
        }
        UpdateProgress::Installing | UpdateProgress::Checking | UpdateProgress::ReadyToRestart { .. } => {}
    })
    .map_err(|e| LeapError::Storage(e.to_string()))?;

    if args.json {
        let out = serde_json::json!({
            "status": "updated",
            "previous_version": CURRENT_VERSION,
            "installed_version": info.latest_version,
            "binary_path": relaunch_path.display().to_string(),
        });
        Ok(serde_json::to_string_pretty(&out).unwrap_or_default())
    } else {
        Ok(format!(
            "Successfully updated LEAP to v{} at {}.",
            info.latest_version,
            relaunch_path.display()
        ))
    }
}
