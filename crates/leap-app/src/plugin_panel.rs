//! Plugins & Extensions panel (GPL-3.0-or-later).
//!
//! Clean-room panel (ADR-0006). All plugin operations are delegated to
//! `leap-data` (`plugin_registry::{discover, load_plugin, TrustStore}` and
//! `plugin_host::run_plugin`) - the panel never spawns processes itself and
//! never re-implements trust or invocation logic.
//!
//! ADR-0005 default-deny: `run_plugin` refuses anything whose trust state is
//! not `TrustedPinned`; the panel surfaces that refusal as a warning and
//! never bypasses it.
//!
//! The panel is rendered through egui and exercised headlessly via
//! `egui::Context::run` tests.

use std::path::PathBuf;

use egui::{Color32, Ui};

use leap_data::plugin_host::run_plugin;
use leap_data::plugin_registry::{discover, load_plugin, sha256_file, TrustStore, TRUST_STORE_FILE};
use leap_core::{PluginCapability, PluginManifest, PluginRequest, PluginTrustState};

// -- types ------------------------------------------------------------------

/// Display-side capability tag (mirrors `leap_core::PluginCapability`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    ReadTable,
    EmitTable,
    EmitMetrics,
}

impl Capability {
    pub const ALL: [Capability; 3] = [
        Capability::ReadTable,
        Capability::EmitTable,
        Capability::EmitMetrics,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Capability::ReadTable => "read_table",
            Capability::EmitTable => "emit_table",
            Capability::EmitMetrics => "emit_metrics",
        }
    }

    fn from_core(c: &PluginCapability) -> Option<Self> {
        match c {
            PluginCapability::ReadTable => Some(Capability::ReadTable),
            PluginCapability::EmitTable => Some(Capability::EmitTable),
            PluginCapability::EmitMetrics => Some(Capability::EmitMetrics),
        }
    }
}

/// Display-side trust state (mirrors `leap_core::PluginTrustState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrustStatus {
    #[default]
    Untrusted,
    Trusted,
}

impl TrustStatus {
    pub fn label(self) -> &'static str {
        match self {
            TrustStatus::Untrusted => "untrusted",
            TrustStatus::Trusted => "trusted",
        }
    }

    pub fn is_trusted(self) -> bool {
        matches!(self, TrustStatus::Trusted)
    }

    fn from_state(s: PluginTrustState) -> Self {
        match s {
            PluginTrustState::Untrusted => TrustStatus::Untrusted,
            PluginTrustState::TrustedPinned => TrustStatus::Trusted,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PluginEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub sha256_prefix: String,
    pub capabilities: Vec<Capability>,
    pub timeout_cap_ms: u64,
    pub trust: TrustStatus,
    pub(crate) manifest: PluginManifest,
    pub(crate) sha256: String,
    pub(crate) root: PathBuf,
}

impl PluginEntry {
    pub fn display_name(&self) -> &str {
        &self.name
    }
}

/// Result of a single plugin invocation, surfaced as a warning badge or an
/// error banner in the UI.
#[derive(Debug, Clone)]
pub struct RunOutcome {
    pub plugin_name: String,
    pub duration_ms: u64,
    pub metrics_json: Option<String>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginFilter {
    All,
    Trusted,
    Untrusted,
}

impl PluginFilter {
    pub const ALL: [PluginFilter; 3] = [
        PluginFilter::All,
        PluginFilter::Trusted,
        PluginFilter::Untrusted,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PluginFilter::All => "All",
            PluginFilter::Trusted => "Trusted only",
            PluginFilter::Untrusted => "Untrusted only",
        }
    }
}

// -- panel state ------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct PluginPanel {
    /// Registry directory in use; None means no directory has been loaded.
    pub registry_dir: Option<PathBuf>,
    pub plugins: Vec<PluginEntry>,
    /// Loaded trust store for the current registry.
    trust_store: Option<TrustStore>,
    pub selected: usize,
    pub filter: PluginFilter,
    pub last_run: Option<RunOutcome>,
    pub status_message: Option<String>,
    /// Latest last-run / trust-action result UI hints (headless test hooks).
    pub(crate) last_run_button_rect: Option<egui::Rect>,
    pub(crate) last_trust_button_rect: Option<egui::Rect>,
    pub(crate) last_trust_button_label: Option<String>,
}

impl Default for PluginPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PluginPanel {
    fn drop(&mut self) {
        if let Some(ref dir) = self.registry_dir {
            let tmp = std::env::temp_dir();
            // Only remove our own isolated `leap-demo-registry-*` scratch dirs.
            let candidate = dir
                .parent()
                .filter(|p| {
                    p.parent() == Some(tmp.as_path())
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with("leap-demo-registry-"))
                })
                .or_else(|| {
                    (dir.parent() == Some(tmp.as_path())
                        && dir
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with("leap-demo-registry-")))
                    .then_some(dir.as_path())
                });
            if let Some(root) = candidate {
                let _ = std::fs::remove_dir_all(root);
            }
        }
    }
}

impl PluginPanel {
    /// Empty panel; `refresh_registry` populates it.
    pub fn new() -> Self {
        PluginPanel {
            registry_dir: None,
            plugins: Vec::new(),
            trust_store: None,
            selected: 0,
            filter: PluginFilter::All,
            last_run: None,
            status_message: None,
            last_run_button_rect: None,
            last_trust_button_rect: None,
            last_trust_button_label: None,
        }
    }

    /// Load a registry directory (plugins + trust store) via `leap-data`.
    pub fn refresh_registry(&mut self, dir: &std::path::Path) -> Result<(), String> {
        let discovered = discover(dir).map_err(|e| format!("discover: {e}"))?;
        let store = TrustStore::load(dir.join(TRUST_STORE_FILE))
            .map_err(|e| format!("trust store load: {e}"))?;
        self.registry_dir = Some(dir.to_path_buf());
        self.trust_store = Some(store);

        let mut entries = Vec::with_capacity(discovered.len());
        for loaded in discovered {
            let trust = match self.trust_store.as_ref() {
                Some(store) => TrustStatus::from_state(store.trust_state(&loaded.manifest.id, &loaded.sha256)),
                None => TrustStatus::Untrusted,
            };
            let capabilities = loaded
                .manifest
                .capabilities
                .iter()
                .filter_map(Capability::from_core)
                .collect();
            entries.push(PluginEntry {
                id: loaded.manifest.id.clone(),
                name: loaded.manifest.name.clone(),
                version: loaded.manifest.version.clone(),
                sha256_prefix: loaded.sha256.chars().take(8).collect(),
                capabilities,
                timeout_cap_ms: loaded.manifest.timeout_ms,
                trust,
                manifest: loaded.manifest.clone(),
                sha256: loaded.sha256.clone(),
                root: loaded.root.clone(),
            });
        }
        entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        self.plugins = entries;
        // Keep selection valid.
        if self.selected >= self.plugins.len() {
            self.selected = self.plugins.len().saturating_sub(1);
        }
        self.status_message = Some(format!("Loaded {} plugin(s) from {}", self.plugins.len(), dir.display()));
        Ok(())
    }

    /// Surface a status message to the UI (used by the host to report a
    /// failed demo-registry mount).
    pub fn set_status_message(&mut self, msg: String) {
        self.status_message = Some(msg);
    }

    /// Reload a single plugin by id (used after trust changes).
    fn reload_one(&mut self, id: &str) {
        if let Some(root) = self.plugins.iter().find(|p| p.id == id).map(|p| p.root.clone()) {
            if let Ok(loaded) = load_plugin(&root) {
                if let Some(entry) = self.plugins.iter_mut().find(|p| p.id == id) {
                    entry.trust = match self.trust_store.as_ref() {
                        Some(store) => TrustStatus::from_state(store.trust_state(id, &loaded.sha256)),
                        None => TrustStatus::Untrusted,
                    };
                    entry.manifest = loaded.manifest.clone();
                    entry.sha256 = loaded.sha256.clone();
                    entry.sha256_prefix = loaded.sha256.chars().take(8).collect();
                }
            }
        }
    }

    pub fn selected_plugin(&self) -> Option<&PluginEntry> {
        self.plugins.get(self.selected)
    }

    pub fn trust_selected(&mut self) {
        let Some(idx) = self.plugins.get(self.selected).map(|_| self.selected) else {
            return;
        };
        let id = self.plugins[idx].id.clone();
        let sha = self.manifest_sha256(idx);
        let Some(store) = self.trust_store.as_mut() else {
            self.status_message = Some("No registry loaded; nothing to trust.".to_string());
            return;
        };
        store.trust(&id, &sha);
        if let Err(e) = store.save() {
            self.status_message = Some(format!("Trust save failed: {e}"));
            return;
        }
        let name = self.plugins[idx].name.clone();
        self.reload_one(&id);
        self.status_message = Some(format!("Trusted {name} (stored in trust.json, state = trusted-pinned)."));
    }

    pub fn revoke_selected(&mut self) {
        let Some(idx) = self.plugins.get(self.selected).map(|_| self.selected) else {
            return;
        };
        let id = self.plugins[idx].id.clone();
        let sha = self.manifest_sha256(idx);
        let Some(store) = self.trust_store.as_mut() else {
            self.status_message = Some("No registry loaded; nothing to revoke.".to_string());
            return;
        };
        store.revoke(&id, Some(&sha));
        if let Err(e) = store.save() {
            self.status_message = Some(format!("Revoke save failed: {e}"));
            return;
        }
        let name = self.plugins[idx].name.clone();
        self.reload_one(&id);
        self.status_message = Some(format!("Revoked {name} (untrusted again)."));
    }

    fn manifest_sha256(&self, idx: usize) -> String {
        self.plugins[idx].sha256.clone()
    }

    /// Build the request and invoke the host. Trust is enforced by the host.
    pub fn try_run_selected(&mut self) -> bool {
        let Some(idx) = self.plugins.get(self.selected).map(|_| self.selected) else {
            self.status_message = Some("No plugin selected.".to_string());
            return false;
        };

        let entry = self.plugins[idx].clone();
        let start = std::time::Instant::now();
        let request = PluginRequest {
            protocol_version: 1,
            plugin_id: entry.id.clone(),
            method: "run".to_string(),
            params: serde_json::json!({}),
            rows: Vec::new(),
            columns: Vec::new(),
        };
        let trust_state = match self.trust_store.as_ref() {
            Some(store) => store.trust_state(&entry.id, &entry.sha256),
            None => PluginTrustState::Untrusted,
        };
        let run_result = run_plugin(&entry.manifest, &request, trust_state);
        let duration_ms = start.elapsed().as_millis() as u64;

        match run_result {
            Ok(resp) => {
                self.last_run = Some(RunOutcome {
                    plugin_name: entry.name.clone(),
                    duration_ms,
                    metrics_json: Some(serde_json::to_string(&resp.metrics).unwrap_or_default()),
                    warnings: resp.warnings.clone(),
                    error: resp.error.clone(),
                });
                self.status_message = Some(format!("{} completed in {} ms.", entry.name, duration_ms));
                true
            }
            Err(leap_data::plugin_host::PluginHostError::Untrusted) => {
                let msg = format!("plugin {} refused: untrusted; grant trust before running", entry.id);
                self.last_run = Some(RunOutcome {
                    plugin_name: entry.name.clone(),
                    duration_ms,
                    metrics_json: None,
                    warnings: vec![msg.clone()],
                    error: Some(msg.clone()),
                });
                self.status_message = Some(msg);
                false
            }
            Err(e) => {
                let msg = e.to_string();
                self.last_run = Some(RunOutcome {
                    plugin_name: entry.name.clone(),
                    duration_ms,
                    metrics_json: None,
                    warnings: vec![msg.clone()],
                    error: Some(msg.clone()),
                });
                self.status_message = Some(msg);
                false
            }
        }
    }
}

// -- demo registry (for screenshot/inspection only) --------------------------
//
// A tiny, deterministic demo registry keeps the panel renderable without the
// user supplying a real plugin directory. The demo plugin produces metrics
// via python3, which is available in the dev sandbox.

/// Deterministic demo registry root. Pass a unique tag (e.g. per test) to get
/// an isolated registry; the un-tagged form shares a per-process directory
/// for back-compat.
pub fn demo_registry_root() -> PathBuf {
    demo_registry_root_with_tag("default")
}

pub fn demo_registry_root_with_tag(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("leap-demo-registry-{}-{}", std::process::id(), tag));
    let _ = std::fs::create_dir_all(&dir);
    let script_dir = dir.join("hello");
    let _ = std::fs::create_dir_all(&script_dir);
    let script_path = script_dir.join("hello.py");
    if !script_path.exists() {
        let _ = std::fs::write(
            &script_path,
            "#!/usr/bin/env python3\nimport sys, json\nprint(json.dumps({'protocol_version':1,'plugin_id':'hello','method':'run','ok':True,'metrics':{'greeting':'hello from leap','rows_seen':7},'table':None,'warnings':[],'error':None}))\n",
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(&script_path, perms);
        }
    }
    let manifest_path = script_dir.join("plugin.json");
    if !manifest_path.exists() {
        let sha = sha256_file(&script_path).unwrap_or_else(|_| "0".repeat(64));
        let body = format!(
            "{{\n  \"id\": \"hello\",\n  \"name\": \"Hello Metrics\",\n  \"version\": \"0.1.0\",\n  \"command\": \"hello.py\",\n  \"args\": [],\n  \"capabilities\": [\"read_table\", \"emit_metrics\"],\n  \"timeout_ms\": 5000,\n  \"max_output_bytes\": 65536,\n  \"sha256\": \"{}\"\n}}\n",
            sha,
        );
        let _ = std::fs::write(&manifest_path, body);
    }
    script_dir
}

// -- rendering ---------------------------------------------------------------

fn theme_accent() -> Color32 {
    Color32::from_rgb(0x5b, 0x67, 0x7a)
}

pub fn show(ui: &mut Ui, panel: &mut PluginPanel) {
    // Registry dir input + refresh button.
    ui.horizontal(|ui| {
        ui.label("Registry:");
        let text = panel.registry_dir.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "<none>".to_string());
        ui.label(text);
        if ui.button("Refresh").clicked() {
            if let Some(dir) = panel.registry_dir.clone() {
                let _ = panel.refresh_registry(&dir);
            }
        }
        if ui.button("Load demo").clicked() {
            let dir = demo_registry_root();
            // Trusting the demo plugin requires a click too; keep it untrusted.
            let _ = panel.refresh_registry(&dir);
            // Ensure the demo plugin is untrusted (do not grant trust silently).
            panel.status_message = Some("Demo registry loaded; the demo plugin is intentionally untrusted (ADR-0005).".to_string());
        }
        if ui.button("Reload").clicked() {
            if let Some(dir) = panel.registry_dir.clone() {
                let _ = panel.refresh_registry(&dir);
            }
        }
    });

    ui.separator();

    // Filter buttons.
    ui.horizontal(|ui| {
        for f in PluginFilter::ALL {
            let selected = panel.filter == f;
            if ui.selectable_label(selected, f.label()).clicked() {
                panel.filter = f;
            }
        }
        ui.separator();
        ui.weak(format!("{} plugin(s)", panel.plugins.len()));
    });

    ui.separator();

    // Plugin list (two-column: name / trust).
    let accent = theme_accent();
    let mut selected_idx: Option<usize> = None;
    egui::ScrollArea::vertical()
        .id_salt("plugin_list")
        .max_height(180.0)
        .show(ui, |ui| {
            let mut i = 0usize;
            let mut visible = 0usize;
            while i < panel.plugins.len() {
                let plugin = &panel.plugins[i];
                let keep = match panel.filter {
                    PluginFilter::All => true,
                    PluginFilter::Trusted => plugin.trust.is_trusted(),
                    PluginFilter::Untrusted => !plugin.trust.is_trusted(),
                };
                if keep {
                    let row = i;
                    let is_selected = panel.selected == row;
                    if ui
                        .add(egui::SelectableLabel::new(
                            is_selected,
                            format!("{}  [{:8}]  {}", plugin.name, plugin.sha256_prefix, plugin.trust.label()),
                        ))
                        .clicked()
                    {
                        panel.selected = row;
                        selected_idx = Some(row);
                    }
                    visible += 1;
                }
                i += 1;
            }
            if visible == 0 {
                ui.weak("No plugins match the current filter.");
            }
            let _ = accent;
        });

    let _ = selected_idx;
    ui.separator();

    // Action buttons for the selected plugin.
    if let Some(entry) = panel.selected_plugin().cloned() {
        let trust_btn_label = if entry.trust.is_trusted() { "Revoke trust" } else { "Trust" };
        ui.horizontal(|ui| {
            ui.label(format!(
                "Selected: {} v{} (sha256 {}..., {} capabilities, timeout {} ms)",
                entry.name,
                entry.version,
                entry.sha256_prefix,
                entry.capabilities.len(),
                entry.timeout_cap_ms,
            ));
        });
        ui.horizontal(|ui| {
            let trust_btn = ui.button(trust_btn_label);
            panel.last_trust_button_rect = Some(trust_btn.rect);
            panel.last_trust_button_label = Some(trust_btn_label.to_string());
            if trust_btn.clicked() {
                if entry.trust.is_trusted() {
                    panel.revoke_selected();
                } else {
                    panel.trust_selected();
                }
            }
            let run_btn = ui.button("Run");
            panel.last_run_button_rect = Some(run_btn.rect);
            if run_btn.clicked() {
                panel.try_run_selected();
            }
        });
        ui.horizontal(|ui| {
            let cap_labels: Vec<&str> = entry.capabilities.iter().map(|c| c.label()).collect();
            ui.label(format!("capabilities: {}", cap_labels.join(", ")));
            ui.separator();
            ui.label(format!("trust: {}", entry.trust.label()));
        });
    } else {
        ui.weak("No plugins loaded. Use Load demo (or a real registry directory).");
        panel.last_run_button_rect = None;
        panel.last_trust_button_rect = None;
        panel.last_trust_button_label = None;
    }

    // Last run outcome.
    if let Some(outcome) = panel.last_run.clone() {
        ui.separator();
        ui.label(format!("Last run: {} ({} ms)", outcome.plugin_name, outcome.duration_ms));
        if let Some(err) = &outcome.error {
            ui.colored_label(Color32::from_rgb(0xe0, 0x55, 0x33), format!("error: {err}"));
        }
        if let Some(metrics) = &outcome.metrics_json {
            ui.monospace(metrics);
        }
        for warn in &outcome.warnings {
            ui.colored_label(Color32::from_rgb(0xe0, 0xb0, 0x33), format!("warning: {warn}"));
        }
    }

    // Status.
    if let Some(msg) = panel.status_message.clone() {
        ui.separator();
        ui.weak(msg);
    }
}

// -- headless helpers --------------------------------------------------------
// (exposed under #[cfg(test)])

// -- tests --------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> egui::Vec2 {
        egui::vec2(1400.0, 1100.0)
    }

    fn frame(ctx: &egui::Context, panel: &mut PluginPanel, tick: f64) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
            time: Some(tick),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, panel));
        });
    }

    #[test]
    fn plugin_panel_has_trust_untrusted_default_and_demo_is_untrusted() {
        let panel = PluginPanel::new();
        assert!(panel.plugins.is_empty());

        let mut panel = PluginPanel::new();
        let demo = demo_registry_root_with_tag("unit-untrusted");
        panel.refresh_registry(&demo).unwrap();
        for entry in &panel.plugins {
            assert!(!entry.trust.is_trusted(), "demo plugin must not be trusted silently: {entry:?}");
        }
    }

    #[test]
    fn plugin_panel_untrusted_refuses_run_without_revoking_trust() {
        // Untrusted demo plugin: run must be refused (ADR-0005).
        let mut panel = PluginPanel::new();
        let demo = demo_registry_root_with_tag("unit-refusal");
        panel.refresh_registry(&demo).unwrap();
        let ran = panel.try_run_selected();
        assert!(!ran, "untrusted plugin run must be refused");
        let Some(outcome) = panel.last_run.clone() else {
            panic!("last_run outcome expected");
        };
        assert!(outcome.error.is_some(), "error message expected");
        assert!(
            outcome.error.as_deref().unwrap().contains("untrusted"),
            "refusal message should mention untrusted: {:?}",
            outcome.error
        );
    }

    #[test]
    fn menu_dispatch_plugin_panel_opens_and_renders_in_light_and_dark() {
        for (name, visuals) in [
            ("light", egui::Visuals::light()),
            ("dark", egui::Visuals::dark()),
        ] {
            let ctx = egui::Context::default();
            ctx.set_visuals(visuals);
            let mut panel = PluginPanel::new();
            let demo = demo_registry_root_with_tag("unit-render");
            panel.refresh_registry(&demo).unwrap();
            frame(&ctx, &mut panel, 0.0);
            frame(&ctx, &mut panel, 0.1);
            let _ = name;
        }
    }

    #[test]
    fn panel_is_ascii_and_trademark_free() {
        let full = include_str!("plugin_panel.rs");
        assert!(full.chars().all(|c| c.is_ascii()), "panel source must be pure ASCII");
        let src = &full[..full.find("#[cfg(test)]").unwrap()];
        let src_lc = src.to_lowercase();
        let words: Vec<&str> = src_lc
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        for bad in [
            "jmp", "minitab", "statistica", "instat", "mstat", "ffmpeg", "stan",
            "brms", "rstanarm", "jmb", "stata", "sas", "spss", "jamovi",
        ] {
            let exact: Vec<&str> = words.iter().copied().filter(|w| *w == bad).collect();
            assert!(exact.is_empty(), "trademark or third-party word {bad:?} found");
        }
        assert!(
            !src_lc.contains("design-expert") && !src_lc.contains("design expert"),
            "third-party phrase found"
        );
    }
}
