//! Desktop updater state, background worker thread, and egui changelog /
//! update-prompt dialogs (GPL-3.0-or-later).

use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

use egui::text::LayoutJob;
use egui::{Color32, Context, FontId, RichText, TextFormat, Ui};
use leap_updater::{
    check_for_updates, cleanup_stale_backups, current_version_changelog, default_prefs_path,
    download_verify_and_install, is_newer_version, now_unix, open_url_in_browser,
    relaunch_updated, update_check_disabled_by_env, InstallCapability, UpdateInfo, UpdateProgress,
    UpdaterConfig, UpdaterPrefs, CURRENT_VERSION, DEFAULT_RELEASES_PAGE_URL,
    DEFAULT_REMIND_SNOOZE_SECS, RELEASE_SIGNING_KEY_FINGERPRINT,
};

/// Current lifecycle state of the in-app updater UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdaterStatus {
    Idle,
    Checking,
    UpToDate {
        checked_version: String,
    },
    Available(UpdateInfo),
    Installing(UpdateProgress),
    ReadyToRestart {
        relaunch_path: PathBuf,
        new_version: String,
    },
    Error(String),
}

enum WorkerMessage {
    CheckFinished {
        result: Result<Option<UpdateInfo>, String>,
        manual: bool,
    },
    InstallProgress(UpdateProgress),
    InstallFinished {
        result: Result<(PathBuf, String), String>,
    },
}

/// Complete state for Desktop update checks, downloads, and What's New dialog.
pub struct UpdaterUiState {
    pub prefs: UpdaterPrefs,
    prefs_path: Option<PathBuf>,
    pub dialog_open: bool,
    pub whats_new_open: bool,
    pub whats_new_from_version: Option<String>,
    pub whats_new_markdown: String,
    pub status: UpdaterStatus,
    pub available_update: Option<UpdateInfo>,
    pub unsaved_warning_confirmed: bool,
    pub restart_requested: bool,
    rx: Option<mpsc::Receiver<WorkerMessage>>,
}

impl Default for UpdaterUiState {
    fn default() -> Self {
        Self::new_inert()
    }
}

impl UpdaterUiState {
    /// Construct an inert updater state with zero disk I/O and zero background
    /// network threads (default for `LeapApp::new()` and headless tests).
    pub fn new_inert() -> Self {
        Self {
            prefs: UpdaterPrefs::default(),
            prefs_path: None,
            dialog_open: false,
            whats_new_open: false,
            whats_new_from_version: None,
            whats_new_markdown: current_version_changelog(),
            status: UpdaterStatus::Idle,
            available_update: None,
            unsaved_warning_confirmed: false,
            restart_requested: false,
            rx: None,
        }
    }

    /// Initialize updater preferences, clean up stale `.old` binaries, open
    /// "What's New" if LEAP just updated, and trigger a non-blocking startup
    /// check if the 24-hour cooldown has elapsed.
    pub fn init_interactive(&mut self, just_updated_from: Option<String>) {
        if let Ok(exe) = std::env::current_exe() {
            cleanup_stale_backups(&exe);
        }
        let path = default_prefs_path();
        let mut prefs = path
            .as_ref()
            .and_then(|p| UpdaterPrefs::load_from(p).ok())
            .unwrap_or_default();

        let upgraded_from = just_updated_from.or_else(|| {
            prefs
                .last_seen_version
                .as_deref()
                .filter(|prev| is_newer_version(CURRENT_VERSION, prev))
                .map(str::to_string)
        });
        if let Some(prev) = upgraded_from {
            self.whats_new_from_version = Some(prev);
            self.whats_new_markdown = current_version_changelog();
            self.whats_new_open = true;
            // Clear any previous skip/snooze once upgraded.
            prefs.skipped_version = None;
            prefs.remind_after_unix = None;
        }
        if prefs.last_seen_version.as_deref() != Some(CURRENT_VERSION) {
            prefs.last_seen_version = Some(CURRENT_VERSION.to_string());
            if let Some(ref p) = path {
                let _ = prefs.save_to(p);
            }
        }

        self.prefs = prefs;
        self.prefs_path = path;

        if !update_check_disabled_by_env() && self.prefs.should_auto_check(now_unix()) {
            self.start_check(None, false);
        }
    }

    /// Update the auto-check preference and persist it immediately.
    pub fn set_auto_check(&mut self, enabled: bool) {
        self.prefs.auto_check = enabled;
        self.save_prefs();
    }

    /// Override prefs path (primarily for deterministic unit tests).
    pub fn set_prefs_path(&mut self, path: Option<PathBuf>) {
        self.prefs_path = path;
    }

    fn save_prefs(&self) {
        if let Some(ref p) = self.prefs_path {
            let _ = self.prefs.save_to(p);
        }
    }

    /// Open the "What's New" dialog for the currently installed version.
    pub fn open_whats_new(&mut self) {
        self.whats_new_markdown = current_version_changelog();
        self.whats_new_open = true;
    }

    /// Kick off a background update check against GitHub Releases.
    /// When `manual` is `true`, opens the Update dialog immediately and bypasses
    /// the 24-hour cooldown and skipped-version filter.
    pub fn start_check(&mut self, ctx: Option<Context>, manual: bool) {
        if matches!(
            self.status,
            UpdaterStatus::Checking | UpdaterStatus::Installing(_)
        ) {
            if manual {
                self.dialog_open = true;
            }
            return;
        }

        if manual {
            self.dialog_open = true;
        }
        self.status = UpdaterStatus::Checking;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);

        let mut config = UpdaterConfig::default();
        config.include_prereleases = self.prefs.include_prereleases;

        thread::spawn(move || {
            let res = check_for_updates(&config).map_err(|e| e.to_string());
            let _ = tx.send(WorkerMessage::CheckFinished {
                result: res,
                manual,
            });
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    /// Start downloading, cryptographically verifying, and atomically installing
    /// `info` on a background thread.
    pub fn start_install(&mut self, ctx: Option<Context>, info: UpdateInfo) {
        if matches!(self.status, UpdaterStatus::Installing(_)) {
            return;
        }
        self.status = UpdaterStatus::Installing(UpdateProgress::DownloadingChecksums);
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);

        let config = UpdaterConfig::default();
        thread::spawn(move || {
            let new_ver = info.latest_version.clone();
            let tx_prog = tx.clone();
            let ctx_prog = ctx.clone();
            let res = download_verify_and_install(&config, &info, &mut |progress| {
                let _ = tx_prog.send(WorkerMessage::InstallProgress(progress));
                if let Some(ref c) = ctx_prog {
                    c.request_repaint();
                }
            })
            .map(|relaunch_path| (relaunch_path, new_ver))
            .map_err(|e| e.to_string());
            let _ = tx.send(WorkerMessage::InstallFinished { result: res });
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
    }

    /// Drain any completed background messages on the UI thread.
    pub fn poll(&mut self, ctx: &Context) {
        let mut drained = Vec::new();
        let mut disconnected = false;
        if let Some(ref rx) = self.rx {
            loop {
                match rx.try_recv() {
                    Ok(msg) => drained.push(msg),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.rx = None;
        }

        for msg in drained {
            match msg {
                WorkerMessage::CheckFinished { result, manual } => {
                    let now = now_unix();
                    self.prefs.record_checked(now);
                    self.save_prefs();
                    match result {
                        Ok(Some(info)) => {
                            let should_popup =
                                manual || self.prefs.should_prompt_for(&info.latest_version, now);
                            self.available_update = Some(info.clone());
                            self.status = UpdaterStatus::Available(info);
                            if should_popup {
                                self.dialog_open = true;
                            }
                        }
                        Ok(None) => {
                            self.available_update = None;
                            self.status = UpdaterStatus::UpToDate {
                                checked_version: CURRENT_VERSION.to_string(),
                            };
                        }
                        Err(err) => {
                            if manual {
                                self.status = UpdaterStatus::Error(err);
                            } else {
                                // Silent when offline during automatic startup checks.
                                self.status = UpdaterStatus::Idle;
                            }
                        }
                    }
                    ctx.request_repaint();
                }
                WorkerMessage::InstallProgress(p) => {
                    self.status = UpdaterStatus::Installing(p);
                    ctx.request_repaint();
                }
                WorkerMessage::InstallFinished { result } => {
                    match result {
                        Ok((relaunch_path, new_version)) => {
                            self.status = UpdaterStatus::ReadyToRestart {
                                relaunch_path,
                                new_version,
                            };
                            self.dialog_open = true;
                        }
                        Err(err) => {
                            self.status = UpdaterStatus::Error(err);
                            self.dialog_open = true;
                        }
                    }
                    ctx.request_repaint();
                }
            }
        }
    }

    /// Label for the subtle top-bar pill button when an update is available.
    pub fn top_bar_badge(&self) -> Option<String> {
        match &self.status {
            UpdaterStatus::ReadyToRestart { new_version, .. } => {
                Some(format!("Restart for v{new_version}"))
            }
            UpdaterStatus::Installing(_) => Some("Updating...".to_string()),
            _ => {
                let info = self.available_update.as_ref()?;
                if self
                    .prefs
                    .skipped_version
                    .as_deref()
                    .is_some_and(|s| s == info.latest_version)
                {
                    return None;
                }
                Some(format!("Update v{}", info.latest_version))
            }
        }
    }

    /// Snooze prompts for the currently available update for 24 hours.
    pub fn remind_later(&mut self) {
        self.prefs
            .remind_later(now_unix(), DEFAULT_REMIND_SNOOZE_SECS);
        self.save_prefs();
        self.dialog_open = false;
    }

    /// Permanently skip prompts for the currently available version.
    pub fn skip_available_version(&mut self) {
        if let Some(ref info) = self.available_update {
            self.prefs.skip_version(&info.latest_version);
            self.save_prefs();
        }
        self.dialog_open = false;
    }

    /// Inject a deterministic mock update result for headless UI tests (zero network).
    pub fn inject_available_update_for_test(&mut self, info: UpdateInfo, open_dialog: bool) {
        self.available_update = Some(info.clone());
        self.status = UpdaterStatus::Available(info);
        self.dialog_open = open_dialog;
    }

    /// Render the body of the Update dialog (caller provides window / viewport wrapper).
    pub fn render_update_dialog_contents(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        has_unsaved_changes: bool,
    ) {
        let dark = ui.style().visuals.dark_mode;
        let ok_color = if dark {
            Color32::from_rgb(100, 215, 135)
        } else {
            Color32::from_rgb(24, 130, 62)
        };
        let warn_color = if dark {
            Color32::from_rgb(245, 195, 85)
        } else {
            Color32::from_rgb(175, 110, 10)
        };
        let err_color = if dark {
            Color32::from_rgb(240, 110, 110)
        } else {
            Color32::from_rgb(185, 35, 35)
        };

        let status_snapshot = self.status.clone();
        match status_snapshot {
            UpdaterStatus::Idle => {
                ui.heading("LEAP Software Update");
                ui.add_space(6.0);
                ui.label(format!("Installed version: v{CURRENT_VERSION}"));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Check for Updates Now").clicked() {
                        self.start_check(Some(ctx.clone()), true);
                    }
                    if ui.button("Close").clicked() {
                        self.dialog_open = false;
                    }
                });
            }
            UpdaterStatus::Checking => {
                ui.heading("Checking for Updates...");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!(
                        "Contacting GitHub Releases (current: v{CURRENT_VERSION})..."
                    ));
                });
                ui.add_space(10.0);
                if ui.button("Hide").clicked() {
                    self.dialog_open = false;
                }
            }
            UpdaterStatus::UpToDate { checked_version } => {
                ui.heading("LEAP is Up to Date");
                ui.add_space(6.0);
                ui.colored_label(
                    ok_color,
                    format!("You are running the latest release (v{checked_version})."),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("View What's New").clicked() {
                        self.dialog_open = false;
                        self.open_whats_new();
                    }
                    if ui.button("View Releases on GitHub").clicked() {
                        let _ = open_url_in_browser(DEFAULT_RELEASES_PAGE_URL);
                    }
                    if ui.button("Close").clicked() {
                        self.dialog_open = false;
                    }
                });
            }
            UpdaterStatus::Available(info) => {
                ui.horizontal(|ui| {
                    ui.heading(format!(
                        "LEAP v{} Available",
                        info.latest_version
                    ));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let date = leap_updater::format_date_short(&info.published_at);
                        if !date.is_empty() {
                            ui.weak(format!("Published {date}"));
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(format!(
                        "Installed: v{}  ->  Latest: v{}",
                        info.current_version, info.latest_version
                    ));
                    ui.separator();
                    if info.sha256sums_sig_url.is_some() {
                        ui.colored_label(ok_color, "Verified: SHA-256 + Ed25519 Signed")
                            .on_hover_text(format!(
                                "Release signing key: {RELEASE_SIGNING_KEY_FINGERPRINT}"
                            ));
                    } else if info.sha256sums_url.is_some() {
                        ui.colored_label(warn_color, "SHA-256 Checksum");
                    }
                });

                if let InstallCapability::ManualOnly { ref reason } = info.install_capability {
                    ui.add_space(4.0);
                    ui.colored_label(warn_color, format!("Manual install required: {reason}"));
                }

                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt("leap_updater_changelog_scroll")
                    .max_height(340.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        render_markdown_changelog(ui, &info.aggregated_changelog);
                    });
                ui.separator();

                if has_unsaved_changes && info.can_self_update() {
                    ui.colored_label(
                        warn_color,
                        "You have unsaved edits. Save your workspace before restarting, or confirm below.",
                    );
                    ui.checkbox(
                        &mut self.unsaved_warning_confirmed,
                        "I understand LEAP will restart after installing the update",
                    );
                    ui.add_space(4.0);
                }

                ui.horizontal(|ui| {
                    if info.can_self_update() {
                        let ready = !has_unsaved_changes || self.unsaved_warning_confirmed;
                        if ui
                            .add_enabled(ready, egui::Button::new("Update & Restart"))
                            .clicked()
                        {
                            self.start_install(Some(ctx.clone()), info.clone());
                        }
                    } else if ui.button("Open Release Page").clicked() {
                        let _ = open_url_in_browser(&info.release_url);
                    }

                    if ui.button("Remind Me Later").clicked() {
                        self.remind_later();
                    }
                    if ui.button("Skip This Version").clicked() {
                        self.skip_available_version();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("View on GitHub").clicked() {
                            let _ = open_url_in_browser(&info.release_url);
                        }
                    });
                });
            }
            UpdaterStatus::Installing(progress) => {
                ui.heading("Installing LEAP Update...");
                ui.add_space(8.0);
                let (label, frac) = match progress {
                    UpdateProgress::Checking => ("Checking release metadata...".into(), 0.05),
                    UpdateProgress::DownloadingChecksums => {
                        ("Downloading SHA256SUMS.txt and Ed25519 signature...".into(), 0.10)
                    }
                    UpdateProgress::VerifyingSignature => (
                        "Verifying OpenPGP Ed25519 release signature...".into(),
                        0.15,
                    ),
                    UpdateProgress::DownloadingArchive { downloaded, total } => {
                        let dl_mb = downloaded as f64 / (1024.0 * 1024.0);
                        match total {
                            Some(t) if t > 0 => {
                                let tot_mb = t as f64 / (1024.0 * 1024.0);
                                let f = 0.15 + 0.70 * (downloaded as f32 / t as f32).clamp(0.0, 1.0);
                                (format!("Downloading archive: {dl_mb:.1} / {tot_mb:.1} MB"), f)
                            }
                            _ => (format!("Downloading archive: {dl_mb:.1} MB"), 0.50),
                        }
                    }
                    UpdateProgress::VerifyingChecksum => {
                        ("Verifying SHA-256 archive checksum...".into(), 0.88)
                    }
                    UpdateProgress::Extracting => ("Extracting release binaries...".into(), 0.93),
                    UpdateProgress::Installing => {
                        ("Swapping binaries atomically...".into(), 0.97)
                    }
                    UpdateProgress::ReadyToRestart { .. } => ("Update ready!".into(), 1.0),
                };
                ui.label(label);
                ui.add_space(6.0);
                ui.add(egui::ProgressBar::new(frac).show_percentage().animate(true));
                ui.add_space(6.0);
                ui.weak("Please keep LEAP open while the update is verified and staged.");
            }
            UpdaterStatus::ReadyToRestart {
                relaunch_path,
                new_version,
            } => {
                ui.heading(format!("LEAP v{new_version} Installed"));
                ui.add_space(6.0);
                ui.colored_label(
                    ok_color,
                    "Signature and SHA-256 verified. Binaries have been updated.",
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Restart LEAP Now").clicked() {
                        match relaunch_updated(&relaunch_path, CURRENT_VERSION) {
                            Ok(()) => {
                                self.restart_requested = true;
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                            Err(e) => {
                                self.status = UpdaterStatus::Error(format!(
                                    "Update installed, but relaunch failed ({e}). Please restart LEAP manually."
                                ));
                            }
                        }
                    }
                    if ui.button("Restart Later").clicked() {
                        self.dialog_open = false;
                    }
                });
            }
            UpdaterStatus::Error(err) => {
                ui.heading("Update Check / Install Failed");
                ui.add_space(6.0);
                ui.colored_label(err_color, err);
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Retry").clicked() {
                        self.start_check(Some(ctx.clone()), true);
                    }
                    let url = self
                        .available_update
                        .as_ref()
                        .map(|i| i.release_url.as_str())
                        .unwrap_or(DEFAULT_RELEASES_PAGE_URL);
                    if ui.button("Open GitHub Releases").clicked() {
                        let _ = open_url_in_browser(url);
                    }
                    if ui.button("Close").clicked() {
                        self.dialog_open = false;
                    }
                });
            }
        }
    }

    /// Render the body of the "What's New" dialog for the installed version.
    pub fn render_whats_new_contents(&mut self, ui: &mut Ui) {
        if let Some(ref prev) = self.whats_new_from_version {
            ui.heading(format!(
                "LEAP Updated: v{prev} -> v{CURRENT_VERSION}"
            ));
        } else {
            ui.heading(format!("What's New in LEAP v{CURRENT_VERSION}"));
        }
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("leap_whats_new_scroll")
            .max_height(360.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                render_markdown_changelog(ui, &self.whats_new_markdown);
            });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("Close").clicked() {
                self.whats_new_open = false;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("View Releases on GitHub").clicked() {
                    let _ = open_url_in_browser(DEFAULT_RELEASES_PAGE_URL);
                }
            });
        });
    }
}

/// Lightweight, clean-room Markdown renderer for release notes and changelogs.
/// Supports `#`/`##`/`###` headings, `---` dividers, bullet lists, inline
/// `**bold**` and `` `code` `` spans, and GFM Markdown tables.
pub fn render_markdown_changelog(ui: &mut Ui, markdown: &str) {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut i = 0;
    let mut table_idx = 0usize;

    while i < lines.len() {
        let line = lines[i].trim_end();
        let trimmed = line.trim();

        if trimmed.is_empty() {
            ui.add_space(4.0);
            i += 1;
            continue;
        }
        if trimmed == "---" || trimmed == "***" {
            ui.separator();
            i += 1;
            continue;
        }
        if let Some(h1) = trimmed.strip_prefix("# ") {
            ui.add_space(4.0);
            ui.label(RichText::new(h1.trim()).size(18.0).strong());
            ui.add_space(2.0);
            i += 1;
            continue;
        }
        if let Some(h2) = trimmed.strip_prefix("## ") {
            ui.add_space(6.0);
            ui.label(RichText::new(h2.trim()).size(15.5).strong());
            ui.add_space(2.0);
            i += 1;
            continue;
        }
        if let Some(h3) = trimmed.strip_prefix("### ") {
            ui.add_space(4.0);
            ui.label(RichText::new(h3.trim()).size(13.5).strong());
            i += 1;
            continue;
        }

        // GFM table block: header row starting with `|` followed by separator `|---`.
        if trimmed.starts_with('|')
            && i + 1 < lines.len()
            && is_markdown_table_sep(lines[i + 1].trim())
        {
            let header = parse_table_row(trimmed);
            let mut body_rows = Vec::new();
            i += 2;
            while i < lines.len() && lines[i].trim().starts_with('|') {
                body_rows.push(parse_table_row(lines[i].trim()));
                i += 1;
            }
            table_idx += 1;
            ui.add_space(4.0);
            egui::Grid::new(("leap_md_table", table_idx))
                .striped(true)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    for cell in &header {
                        ui.strong(cell);
                    }
                    ui.end_row();
                    for row in &body_rows {
                        for cell in row {
                            render_inline_markdown(ui, cell);
                        }
                        ui.end_row();
                    }
                });
            ui.add_space(6.0);
            continue;
        }

        // Bullet list item (`- ` or `* `).
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            // Collect wrapped continuation lines belonging to this bullet.
            let mut full = rest.to_string();
            i += 1;
            while i < lines.len() {
                let next = lines[i];
                let nt = next.trim();
                if nt.is_empty()
                    || nt.starts_with("- ")
                    || nt.starts_with("* ")
                    || nt.starts_with('#')
                    || nt.starts_with('|')
                    || nt == "---"
                {
                    break;
                }
                if next.starts_with("  ") || next.starts_with('\t') {
                    full.push(' ');
                    full.push_str(nt);
                    i += 1;
                } else {
                    break;
                }
            }
            ui.horizontal_top(|ui| {
                ui.add_space(6.0);
                ui.label("•");
                render_inline_markdown(ui, &full);
            });
            continue;
        }

        // Fenced code block.
        if trimmed.starts_with("```") {
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            let block = code_lines.join("\n");
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(RichText::new(block).monospace().size(12.0));
            });
            continue;
        }

        // Plain paragraph (join consecutive plain lines).
        let mut para = trimmed.to_string();
        i += 1;
        while i < lines.len() {
            let nt = lines[i].trim();
            if nt.is_empty()
                || nt.starts_with('#')
                || nt.starts_with("- ")
                || nt.starts_with("* ")
                || nt.starts_with('|')
                || nt.starts_with("```")
                || nt == "---"
            {
                break;
            }
            para.push(' ');
            para.push_str(nt);
            i += 1;
        }
        render_inline_markdown(ui, &para);
    }
}

fn is_markdown_table_sep(line: &str) -> bool {
    line.starts_with('|')
        && line.contains("---")
        && line
            .bytes()
            .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
}

fn parse_table_row(line: &str) -> Vec<String> {
    let trimmed = line.trim().trim_start_matches('|').trim_end_matches('|');
    trimmed
        .split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

fn render_inline_markdown(ui: &mut Ui, text: &str) {
    let fg = ui.style().visuals.text_color();
    let code_bg = ui.style().visuals.extreme_bg_color;
    let body_font = FontId::proportional(13.0);
    let mono_font = FontId::monospace(12.0);
    let bold_color = if ui.style().visuals.dark_mode {
        Color32::from_rgb(245, 248, 255)
    } else {
        Color32::from_rgb(15, 20, 30)
    };

    let mut job = LayoutJob::default();
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut start = 0;

    let flush_plain = |job: &mut LayoutJob, slice: &str| {
        if !slice.is_empty() {
            job.append(
                slice,
                0.0,
                TextFormat {
                    font_id: body_font.clone(),
                    color: fg,
                    ..Default::default()
                },
            );
        }
    };

    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'*' {
            if let Some(rel_end) = text[i + 2..].find("**") {
                flush_plain(&mut job, &text[start..i]);
                let inner = &text[i + 2..i + 2 + rel_end];
                job.append(
                    inner,
                    0.0,
                    TextFormat {
                        font_id: FontId::proportional(13.2),
                        color: bold_color,
                        ..Default::default()
                    },
                );
                i = i + 2 + rel_end + 2;
                start = i;
                continue;
            }
        }
        if bytes[i] == b'`' {
            if let Some(rel_end) = text[i + 1..].find('`') {
                flush_plain(&mut job, &text[start..i]);
                let inner = &text[i + 1..i + 1 + rel_end];
                job.append(
                    inner,
                    0.0,
                    TextFormat {
                        font_id: mono_font.clone(),
                        color: fg,
                        background: code_bg,
                        ..Default::default()
                    },
                );
                i = i + 1 + rel_end + 1;
                start = i;
                continue;
            }
        }
        i += 1;
    }
    flush_plain(&mut job, &text[start..]);
    ui.label(job);
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_updater::ReleaseEntry;

    fn sample_update_info() -> UpdateInfo {
        UpdateInfo {
            current_version: "1.2.0".into(),
            latest_version: "1.3.0".into(),
            latest_tag: "v1.3.0".into(),
            title: "LEAP v1.3.0".into(),
            published_at: "2026-12-01T12:00:00Z".into(),
            release_url: "https://github.com/shanedertrain/leap/releases/tag/v1.3.0".into(),
            releases: vec![ReleaseEntry {
                version: "1.3.0".into(),
                tag_name: "v1.3.0".into(),
                title: "LEAP v1.3.0".into(),
                published_at: "2026-12-01T12:00:00Z".into(),
                html_url: "https://github.com/shanedertrain/leap/releases/tag/v1.3.0".into(),
                body_markdown: "## Highlights\n- **Updater** with `SHA-256` & Ed25519\n\n| Metric | Value |\n|---|---|\n| Speed | Fast |".into(),
                assets: vec![],
            }],
            aggregated_changelog: "## Highlights\n- **Updater** with `SHA-256` & Ed25519\n\n| Metric | Value |\n|---|---|\n| Speed | Fast |".into(),
            target_asset: None,
            sha256sums_url: None,
            sha256sums_sig_url: None,
            install_capability: InstallCapability::ManualOnly {
                reason: "Test fixture".into(),
            },
        }
    }

    #[test]
    fn badge_skip_and_remind_later_transitions() {
        let dir = tempfile::tempdir().unwrap();
        let prefs_path = dir.path().join("updater.json");

        let mut state = UpdaterUiState::new_inert();
        state.set_prefs_path(Some(prefs_path.clone()));
        assert_eq!(state.top_bar_badge(), None);

        state.inject_available_update_for_test(sample_update_info(), true);
        assert_eq!(state.top_bar_badge().as_deref(), Some("Update v1.3.0"));
        assert!(state.dialog_open);

        // Remind me later closes the dialog, keeps badge visible, and saves snooze.
        state.remind_later();
        assert!(!state.dialog_open);
        assert_eq!(state.top_bar_badge().as_deref(), Some("Update v1.3.0"));
        assert!(UpdaterPrefs::load_from(&prefs_path)
            .unwrap()
            .remind_after_unix
            .is_some());

        // Skipping hides the badge and persists skipped_version.
        state.skip_available_version();
        assert_eq!(state.top_bar_badge(), None);
        assert_eq!(
            UpdaterPrefs::load_from(&prefs_path)
                .unwrap()
                .skipped_version
                .as_deref(),
            Some("1.3.0")
        );
    }

    #[test]
    fn markdown_changelog_renders_headless_without_panic() {
        let ctx = Context::default();
        let mut state = UpdaterUiState::new_inert();
        state.inject_available_update_for_test(sample_update_info(), true);

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.render_update_dialog_contents(ui, ctx, false);
                state.render_whats_new_contents(ui);
            });
        });
    }
}
