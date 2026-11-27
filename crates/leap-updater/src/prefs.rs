//! Persistent user preferences for update checking, snoozing, skipping, and
//! "What's New" tracking (GPL-3.0-or-later).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::UpdateError;

/// Default cooldown between automatic startup update checks (24 hours).
pub const DEFAULT_CHECK_INTERVAL_HOURS: u64 = 24;

/// Default snooze duration when the user clicks "Remind Me Later" (24 hours).
pub const DEFAULT_REMIND_SNOOZE_SECS: u64 = 24 * 60 * 60;

fn default_true() -> bool {
    true
}

fn default_interval_hours() -> u64 {
    DEFAULT_CHECK_INTERVAL_HOURS
}

/// Persisted updater preferences stored in the user's platform config directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdaterPrefs {
    /// Whether LEAP automatically checks GitHub Releases on startup.
    #[serde(default = "default_true")]
    pub auto_check: bool,
    /// Minimum hours between automatic startup checks.
    #[serde(default = "default_interval_hours")]
    pub check_interval_hours: u64,
    /// Unix timestamp (seconds) of the last update check attempt.
    #[serde(default)]
    pub last_checked_unix: Option<u64>,
    /// Version string the user explicitly chose to skip (e.g. `"1.3.0"`).
    #[serde(default)]
    pub skipped_version: Option<String>,
    /// Unix timestamp before which the automatic prompt stays snoozed.
    #[serde(default)]
    pub remind_after_unix: Option<u64>,
    /// Last LEAP version the user acknowledged (drives post-update "What's New").
    #[serde(default)]
    pub last_seen_version: Option<String>,
    /// Whether prereleases (e.g. `1.3.0-rc.1`) are included in update checks.
    #[serde(default)]
    pub include_prereleases: bool,
}

impl Default for UpdaterPrefs {
    fn default() -> Self {
        Self {
            auto_check: true,
            check_interval_hours: DEFAULT_CHECK_INTERVAL_HOURS,
            last_checked_unix: None,
            skipped_version: None,
            remind_after_unix: None,
            last_seen_version: None,
            include_prereleases: false,
        }
    }
}

impl UpdaterPrefs {
    /// Load preferences from the default platform path, returning defaults if
    /// missing or unreadable.
    pub fn load_default() -> Self {
        default_prefs_path()
            .and_then(|p| Self::load_from(&p).ok())
            .unwrap_or_default()
    }

    /// Save preferences to the default platform path.
    pub fn save_default(&self) -> Result<(), UpdateError> {
        let Some(path) = default_prefs_path() else {
            return Err(UpdateError::ConfigPathUnavailable);
        };
        self.save_to(&path)
    }

    /// Load preferences from an explicit JSON file path.
    pub fn load_from(path: &Path) -> Result<Self, UpdateError> {
        let raw = std::fs::read_to_string(path)?;
        serde_json::from_str(&raw).map_err(|e| UpdateError::Json(e.to_string()))
    }

    /// Atomically write preferences to `path` (creating parent directories).
    pub fn save_to(&self, path: &Path) -> Result<(), UpdateError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body =
            serde_json::to_string_pretty(self).map_err(|e| UpdateError::Json(e.to_string()))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, body)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Returns `true` if an automatic startup check is due at `now_unix`.
    pub fn should_auto_check(&self, now_unix: u64) -> bool {
        if !self.auto_check {
            return false;
        }
        let cooldown_secs = self.check_interval_hours.saturating_mul(3600);
        match self.last_checked_unix {
            None => true,
            Some(last) => now_unix.saturating_sub(last) >= cooldown_secs,
        }
    }

    /// Returns `true` if the automatic update dialog should be shown for `latest_version`.
    /// Manual "Check for Updates" bypasses this filter.
    pub fn should_prompt_for(&self, latest_version: &str, now_unix: u64) -> bool {
        if self
            .skipped_version
            .as_deref()
            .is_some_and(|s| s.trim_start_matches('v') == latest_version.trim_start_matches('v'))
        {
            return false;
        }
        if let Some(until) = self.remind_after_unix {
            if now_unix < until {
                return false;
            }
        }
        true
    }

    /// Record a completed check timestamp.
    pub fn record_checked(&mut self, now_unix: u64) {
        self.last_checked_unix = Some(now_unix);
    }

    /// Snooze automatic prompts for `snooze_secs` seconds.
    pub fn remind_later(&mut self, now_unix: u64, snooze_secs: u64) {
        self.remind_after_unix = Some(now_unix.saturating_add(snooze_secs));
    }

    /// Permanently skip prompts for `version` (until a newer version ships).
    pub fn skip_version(&mut self, version: &str) {
        self.skipped_version = Some(version.trim_start_matches('v').to_string());
    }
}

/// Current UTC time as whole seconds since UNIX_EPOCH.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Resolve the cross-platform config path for `updater.json` without extra crates.
pub fn default_prefs_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("LEAP_UPDATER_CONFIG") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return Some(PathBuf::from(appdata).join("LEAP").join("updater.json"));
        }
        None
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return Some(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("LEAP")
                    .join("updater.json"),
            );
        }
        None
    }

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed).join("leap").join("updater.json"));
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            return Some(
                PathBuf::from(home)
                    .join(".config")
                    .join("leap")
                    .join("updater.json"),
            );
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_and_cooldown_logic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("updater.json");

        let mut prefs = UpdaterPrefs::default();
        assert!(prefs.should_auto_check(10_000));
        prefs.record_checked(10_000);
        assert!(!prefs.should_auto_check(10_000 + 3600));
        assert!(prefs.should_auto_check(10_000 + 24 * 3600));

        prefs.remind_later(20_000, DEFAULT_REMIND_SNOOZE_SECS);
        assert!(!prefs.should_prompt_for("1.3.0", 20_000 + 100));
        assert!(prefs.should_prompt_for("1.3.0", 20_000 + DEFAULT_REMIND_SNOOZE_SECS));

        prefs.skip_version("v1.3.0");
        assert!(!prefs.should_prompt_for("1.3.0", 20_000 + DEFAULT_REMIND_SNOOZE_SECS + 1));
        assert!(prefs.should_prompt_for("1.4.0", 20_000 + DEFAULT_REMIND_SNOOZE_SECS + 1));

        prefs.save_to(&path).unwrap();
        let loaded = UpdaterPrefs::load_from(&path).unwrap();
        assert_eq!(loaded, prefs);
    }

    #[test]
    fn opt_out_disables_auto_check() {
        let prefs = UpdaterPrefs {
            auto_check: false,
            ..UpdaterPrefs::default()
        };
        assert!(!prefs.should_auto_check(999_999));
    }
}
