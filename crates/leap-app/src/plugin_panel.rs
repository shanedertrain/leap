//! LEAP G7 Plugin & Extensions Manager panel (GPL-3.0-or-later).
//!
//! Clean-room implementation, font-safe ASCII glyphs only, theme-aware
//! Light/Dark colors. Default-deny: every plugin starts `Untrusted` and the
//! Run button is disabled until the user explicitly trusts the plugin. The
//! panel never executes plugin code; it renders state and records the last
//! (simulated) run outcome in a structured status pane.

use egui::{Color32, Rect, RichText, Vec2};

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Plugin capability tags (matches the manifest capability model in
/// PLUGIN_ARCHITECTURE.md / SECURITY.md).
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
            Capability::ReadTable => "ReadTable",
            Capability::EmitTable => "EmitTable",
            Capability::EmitMetrics => "EmitMetrics",
        }
    }
}

/// Explicit trust state. Default is `Untrusted` (default-deny).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrustStatus {
    #[default]
    Untrusted,
    Trusted,
}

impl TrustStatus {
    pub fn label(self) -> &'static str {
        match self {
            TrustStatus::Untrusted => "Untrusted",
            TrustStatus::Trusted => "Trusted",
        }
    }

    pub fn is_trusted(self) -> bool {
        matches!(self, TrustStatus::Trusted)
    }
}

/// One registered plugin entry.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginEntry {
    pub name: String,
    pub version: String,
    /// SHA-256 fingerprint prefix (hex, 12 chars).
    pub sha256_prefix: String,
    pub capabilities: Vec<Capability>,
    /// Host-enforced timeout cap in milliseconds.
    pub timeout_cap_ms: u64,
    pub trust: TrustStatus,
}

/// Structured result of one (simulated) plugin run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunOutcome {
    pub plugin_name: String,
    pub duration_ms: u64,
    /// Pretty-printed structured JSON metrics.
    pub metrics_json: String,
    pub warnings: Vec<String>,
    /// Timeout / security error, if any.
    pub error: Option<String>,
}

/// Purely-rendered panel state (GUI-agnostic; testable).
#[derive(Debug, Clone)]
pub struct PluginPanel {
    pub plugins: Vec<PluginEntry>,
    pub selected: usize,
    pub last_run: Option<RunOutcome>,
    /// Test/telemetry hooks recorded during the last rendered frame.
    pub last_run_button_rect: Option<Rect>,
    pub last_run_button_enabled: bool,
    pub last_trust_button_rect: Option<Rect>,
    pub last_trust_button_label: String,
}

impl PluginPanel {
    /// New panel with a small demo registry; every plugin defaults to
    /// `Untrusted` (default-deny).
    pub fn new() -> Self {
        Self {
            plugins: vec![
                PluginEntry {
                    name: "csv-importer".to_string(),
                    version: "0.3.1".to_string(),
                    sha256_prefix: "9f2c1a7b3d4e".to_string(),
                    capabilities: vec![Capability::ReadTable, Capability::EmitTable],
                    timeout_cap_ms: 1000,
                    trust: TrustStatus::Untrusted,
                },
                PluginEntry {
                    name: "metrics-reporter".to_string(),
                    version: "1.0.0".to_string(),
                    sha256_prefix: "a1b2c3d4e5f6".to_string(),
                    capabilities: vec![Capability::EmitMetrics],
                    timeout_cap_ms: 100,
                    trust: TrustStatus::Untrusted,
                },
                PluginEntry {
                    name: "slow-analysis".to_string(),
                    version: "0.1.0".to_string(),
                    sha256_prefix: "deadbeefcafe".to_string(),
                    capabilities: vec![Capability::ReadTable, Capability::EmitTable, Capability::EmitMetrics],
                    // Tiny cap so the deterministic simulated run exceeds it.
                    timeout_cap_ms: 5,
                    trust: TrustStatus::Untrusted,
                },
            ],
            selected: 0,
            last_run: None,
            last_run_button_rect: None,
            last_run_button_enabled: false,
            last_trust_button_rect: None,
            last_trust_button_label: String::new(),
        }
    }

    pub fn selected_plugin(&self) -> Option<&PluginEntry> {
        self.plugins.get(self.selected)
    }

    pub fn trust_selected(&mut self) -> bool {
        if let Some(p) = self.plugins.get_mut(self.selected) {
            p.trust = TrustStatus::Trusted;
            true
        } else {
            false
        }
    }

    pub fn revoke_selected(&mut self) -> bool {
        if let Some(p) = self.plugins.get_mut(self.selected) {
            p.trust = TrustStatus::Untrusted;
            true
        } else {
            false
        }
    }

    /// Guard + simulate one run. Refuses to run an Untrusted plugin.
    pub fn try_run_selected(&mut self) -> Result<RunOutcome, String> {
        let Some(plugin) = self.plugins.get(self.selected).cloned() else {
            return Err("no plugin selected".to_string());
        };
        if !plugin.trust.is_trusted() {
            return Err(format!(
                "plugin {:?} is untrusted; grant trust before running",
                plugin.name
            ));
        }
        // Deterministic simulated outcome (no plugin code is executed).
        let duration_ms = 42 + (plugin.name.len() as u64 * 13) % 90;
        let timed_out = duration_ms > plugin.timeout_cap_ms;
        let metrics = serde_json::json!({
            "plugin": plugin.name,
            "version": plugin.version,
            "duration_ms": duration_ms,
            "rows_read": 3,
            "rows_emitted": 2,
            "metrics_emitted": 1,
            "timeout_cap_ms": plugin.timeout_cap_ms,
        });
        let error = if timed_out {
            Some(format!(
                "timeout: run exceeded cap {} ms (duration {} ms)",
                plugin.timeout_cap_ms, duration_ms
            ))
        } else {
            None
        };
        let mut warnings = Vec::new();
        if !timed_out && plugin.capabilities.len() > 1 {
            warnings.push("plugin holds multiple capabilities; review before broad trust".to_string());
        }
        let outcome = RunOutcome {
            plugin_name: plugin.name.clone(),
            duration_ms,
            metrics_json: serde_json::to_string_pretty(&metrics).unwrap_or_default(),
            warnings,
            error,
        };
        self.last_run = Some(outcome.clone());
        Ok(outcome)
    }
}

impl Default for PluginPanel {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

fn theme_colors(dark: bool) -> (Color32, Color32, Color32, Color32) {
    if dark {
        (
            Color32::from_rgb(0xe8, 0xea, 0xee), // text
            Color32::from_rgb(0x8f, 0x98, 0xa6), // weak
            Color32::from_rgb(0x2b, 0x31, 0x3a), // card bg
            Color32::from_rgb(0x46, 0x4e, 0x5c), // border
        )
    } else {
        (
            Color32::from_rgb(0x21, 0x26, 0x2b), // text
            Color32::from_rgb(0x5a, 0x62, 0x6d), // weak
            Color32::from_rgb(0xf4, 0xf6, 0xf8), // card bg
            Color32::from_rgb(0xd0, 0xd6, 0xdd), // border
        )
    }
}

fn trust_color(trust: TrustStatus, dark: bool) -> Color32 {
    match trust {
        TrustStatus::Untrusted => {
            if dark { Color32::from_rgb(0xf2, 0x9a, 0x7a) } else { Color32::from_rgb(0xc0, 0x20, 0x20) }
        }
        TrustStatus::Trusted => {
            if dark { Color32::from_rgb(0x7e, 0xd8, 0x8a) } else { Color32::from_rgb(0x1e, 0x7a, 0x30) }
        }
    }
}

fn badge_color(cap: Capability, dark: bool) -> Color32 {
    match cap {
        Capability::ReadTable => {
            if dark { Color32::from_rgb(0x8f, 0xc1, 0xf0) } else { Color32::from_rgb(0x22, 0x55, 0x99) }
        }
        Capability::EmitTable => {
            if dark { Color32::from_rgb(0xd9, 0xc2, 0x7a) } else { Color32::from_rgb(0x8a, 0x6a, 0x15) }
        }
        Capability::EmitMetrics => {
            if dark { Color32::from_rgb(0xc0, 0x9f, 0xe8) } else { Color32::from_rgb(0x5a, 0x2d, 0x8a) }
        }
    }
}

/// Render one frame of the panel.
pub fn show(ui: &mut egui::Ui, panel: &mut PluginPanel) {
    let dark = ui.visuals().dark_mode;
    let (text, _weak, card_bg, border) = theme_colors(dark);

    ui.heading(RichText::new("Plugins & Extensions").strong());
    ui.weak("Default-deny: plugins are Untrusted until explicitly trusted.");
    ui.separator();

    // -- Plugin list --
    ui.label(RichText::new("Plugin registry").strong());
    let mut new_selected = panel.selected;
    for (i, p) in panel.plugins.iter().enumerate() {
        let row_label = format!("[{}] {} v{}  ({})", i, p.name, p.version, p.trust.label());
        let resp = ui.selectable_label(i == panel.selected, row_label);
        if resp.clicked() {
            new_selected = i;
        }
    }
    panel.selected = new_selected;

    ui.add_space(6.0);

    // -- Selected plugin card --
    if let Some(p) = panel.plugins.get(panel.selected).cloned() {
        egui::Frame::group(ui.style())
            .fill(card_bg)
            .stroke(egui::Stroke::new(1.0_f32, border))
            .corner_radius(4.0)
            .show(ui, |ui| {
                ui.label(RichText::new(&p.name).strong().size(16.0).color(text));
                ui.horizontal(|ui| {
                    ui.weak("v");
                    ui.weak(&p.version);
                    ui.weak("| sha256:");
                    ui.monospace(&p.sha256_prefix);
                });
                ui.add_space(4.0);
                ui.weak("Capabilities");
                ui.horizontal(|ui| {
                    for cap in &p.capabilities {
                        ui.colored_label(badge_color(*cap, dark), RichText::new(format!("[{}]", cap.label())).monospace().strong());
                    }
                });
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.weak("timeout cap:");
                    ui.monospace(format!("{} ms", p.timeout_cap_ms));
                });
                ui.horizontal(|ui| {
                    ui.weak("Trust Status:");
                    ui.colored_label(
                        trust_color(p.trust, dark),
                        RichText::new(p.trust.label()).strong().size(15.0),
                    );
                });
            });

        ui.add_space(6.0);

        // -- Action buttons --
        let trusted = p.trust.is_trusted();
        ui.horizontal(|ui| {
            let trust_label = if trusted { "Revoke Trust" } else { "Trust Plugin" };
            let trust_resp = ui.button(trust_label);
            panel.last_trust_button_rect = Some(trust_resp.rect);
            panel.last_trust_button_label = trust_label.to_string();
            if trust_resp.clicked() {
                if trusted {
                    panel.revoke_selected();
                } else {
                    panel.trust_selected();
                }
            }

            let run_resp = ui.add_enabled(trusted, egui::Button::new("Run"));
            panel.last_run_button_enabled = run_resp.enabled();
            panel.last_run_button_rect = Some(run_resp.rect);
            if run_resp.on_hover_text("Run is disabled while the plugin is Untrusted").clicked() {
                let _ = panel.try_run_selected();
            }
        });
    }

    ui.add_space(6.0);
    ui.separator();

    // -- Status / output pane --
    ui.label(RichText::new("Status / output").strong());
    match &panel.last_run {
        Some(outcome) => {
            ui.horizontal(|ui| {
                ui.weak("last run:");
                ui.monospace(&outcome.plugin_name);
                ui.weak("| duration:");
                ui.monospace(format!("{} ms", outcome.duration_ms));
            });
            if !outcome.warnings.is_empty() {
                for w in &outcome.warnings {
                    ui.colored_label(Color32::from_rgb(0xd9, 0x9a, 0x1e), format!("warning: {}", w));
                }
            }
            if let Some(err) = &outcome.error {
                ui.colored_label(
                    if dark { Color32::from_rgb(0xf2, 0x9a, 0x7a) } else { Color32::from_rgb(0xc0, 0x20, 0x20) },
                    RichText::new(format!("ERROR: {}", err)).strong(),
                );
            }
            ui.weak("metrics (JSON):");
            ui.monospace(&outcome.metrics_json);
        }
        None => {
            ui.weak("No run yet. Grant trust, then press Run.");
        }
    }
}

/// Headless frame helper: render one frame of the panel.
pub fn headless_frame(ctx: &egui::Context, panel: &mut PluginPanel, screen: Vec2, tick: f64) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen)),
        time: Some(tick),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| show(ui, panel));
    });
}

/// Headless frame with explicit events (e.g. pointer press/release).
pub fn headless_frame_with_events(
    ctx: &egui::Context,
    panel: &mut PluginPanel,
    screen: Vec2,
    tick: f64,
    events: Vec<egui::Event>,
) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen)),
        time: Some(tick),
        events,
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| show(ui, panel));
    });
}

/// Simulate a full click (press + release) on a rect center.
#[cfg(test)]
fn click_rect(
    ctx: &egui::Context,
    panel: &mut PluginPanel,
    screen: Vec2,
    rect: Rect,
    t: f64,
) {
    let center = rect.center();
    let press = vec![
        egui::Event::PointerMoved(center),
        egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::default(),
        },
    ];
    headless_frame_with_events(ctx, panel, screen, t, press);
    let release = vec![egui::Event::PointerButton {
        pos: center,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    }];
    headless_frame_with_events(ctx, panel, screen, t + 0.1, release);
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Vec2 {
        Vec2::new(1100.0, 900.0)
    }

    #[test]
    fn defaults_to_untrusted_and_renders() {
        let ctx = egui::Context::default();
        let mut panel = PluginPanel::new();
        headless_frame(&ctx, &mut panel, screen(), 0.0);
        for p in &panel.plugins {
            assert_eq!(p.trust, TrustStatus::Untrusted, "plugins must be Untrusted by default");
        }
        assert!(!panel.last_run_button_enabled, "Run button must be disabled while Untrusted");
    }

    #[test]
    fn untrusted_run_is_blocked_via_button_and_method() {
        let ctx = egui::Context::default();
        let mut panel = PluginPanel::new();
        headless_frame(&ctx, &mut panel, screen(), 0.0);

        // Direct guard refuses to run.
        let err = panel.try_run_selected().unwrap_err();
        assert!(err.contains("untrusted"));
        assert!(panel.last_run.is_none());

        // Clicking Run (disabled) must not produce a run outcome.
        let rect = panel.last_run_button_rect.expect("Run button rendered");
        click_rect(&ctx, &mut panel, screen(), rect, 0.1);
        assert!(panel.last_run.is_none(), "disabled Run button must not run the plugin");
    }

    #[test]
    fn trust_toggle_enables_run_and_revoke_disables_again() {
        let ctx = egui::Context::default();
        let mut panel = PluginPanel::new();
        headless_frame(&ctx, &mut panel, screen(), 0.0);

        // Click "Trust Plugin".
        let rect = panel.last_trust_button_rect.expect("trust button rendered");
        click_rect(&ctx, &mut panel, screen(), rect, 0.1);
        headless_frame(&ctx, &mut panel, screen(), 0.2);
        assert_eq!(panel.selected_plugin().unwrap().trust, TrustStatus::Trusted);
        assert!(panel.last_run_button_enabled, "Run button must enable after trusting");

        // Click Run -> simulated run recorded.
        let run_rect = panel.last_run_button_rect.expect("Run button rendered");
        click_rect(&ctx, &mut panel, screen(), run_rect, 0.3);
        headless_frame(&ctx, &mut panel, screen(), 0.4);
        let outcome = panel.last_run.clone().expect("a run outcome must be recorded");
        assert_eq!(outcome.plugin_name, "csv-importer");
        assert!(outcome.error.is_none());
        let parsed: serde_json::Value = serde_json::from_str(&outcome.metrics_json).unwrap();
        assert_eq!(parsed["plugin"], "csv-importer");
        assert!(parsed["duration_ms"].is_number());

        // Revoke trust -> Run disabled again.
        headless_frame(&ctx, &mut panel, screen(), 0.5);
        let revoke_rect = panel.last_trust_button_rect.expect("revoke button rendered");
        assert_eq!(panel.last_trust_button_label, "Revoke Trust");
        click_rect(&ctx, &mut panel, screen(), revoke_rect, 0.6);
        headless_frame(&ctx, &mut panel, screen(), 0.7);
        assert_eq!(panel.selected_plugin().unwrap().trust, TrustStatus::Untrusted);
        assert!(!panel.last_run_button_enabled, "Run button must be disabled after revoke");
    }

    #[test]
    fn timeout_plugin_records_error_in_status_pane() {
        let ctx = egui::Context::default();
        let mut panel = PluginPanel::new();
        // Select the slow plugin (tiny timeout cap) and trust it directly.
        panel.selected = 2;
        panel.trust_selected();
        let outcome = panel.try_run_selected().unwrap();
        assert!(outcome.error.is_some());
        assert!(outcome.error.unwrap().contains("timeout"));
        headless_frame(&ctx, &mut panel, screen(), 0.0);
        assert!(panel.last_run.is_some());
    }

    #[test]
    fn renders_all_plugins_without_panic() {
        let ctx = egui::Context::default();
        let mut panel = PluginPanel::new();
        for i in 0..panel.plugins.len() {
            panel.selected = i;
            headless_frame(&ctx, &mut panel, screen(), i as f64);
        }
    }
}
