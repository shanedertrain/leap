//! LEAP G4 Alpha — shared role-based AnalysisLaunchDialog (ADR-0006).
//!
//! Each `AnalysisPlatform` gets a typed drop-zone layout (`Y, Response`,
//! `X, Factor`, `By`, `Weight`, `Freq`). The left column picker shows the
//! imported columns with modeling-type badges and a search filter; clicking a
//! column assigns it to the active role zone, clicking an assigned chip
//! removes it. `validate()` reports missing required roles; `request()`
//! emits a typed `LaunchRequest` on Run (only when valid).
//!
//! GPL-3.0-or-later. Clean-room implementation; no third-party product names.


use std::collections::HashMap;

use egui::{Color32, FontId, RichText, Ui};
use leap_core::{AnalysisPlatform, AnalysisRole, ColumnMeta, ModelingType};
use serde::{Deserialize, Serialize};


// ── typed launch request ─────────────────────────────────────────────────

/// Typed analysis launch request emitted by the dialog on Run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchRequest {
    pub platform: AnalysisPlatform,
    pub y: Vec<String>,
    pub x: Vec<String>,
    pub by: Vec<String>,
    pub weight: Option<String>,
    pub freq: Option<String>,
}

impl LaunchRequest {
    /// Human-readable one-line summary of the request.
    pub fn summary(&self) -> String {
        let mut parts = vec![format!("{}", platform_label(self.platform))];
        if !self.y.is_empty() {
            parts.push(format!("Y={}", self.y.join(",")));
        }
        if !self.x.is_empty() {
            parts.push(format!("X={}", self.x.join(",")));
        }
        if !self.by.is_empty() {
            parts.push(format!("By={}", self.by.join(",")));
        }
        if let Some(w) = &self.weight {
            parts.push(format!("Weight={w}"));
        }
        if let Some(f) = &self.freq {
            parts.push(format!("Freq={f}"));
        }
        parts.join(" · ")
    }
}

/// Events emitted by [`AnalysisLaunchDialog::render_modal`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchDialogEvent {
    /// Nothing happened this frame.
    None,
    /// Run was clicked and the dialog is valid.
    Run(LaunchRequest),
    /// Cancel was clicked.
    Cancel,
}

// ── platform role layout ─────────────────────────────────────────────────

/// Spec for one role drop-zone on a platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoleSpec {
    pub role: AnalysisRole,
    pub label: &'static str,
    pub required: bool,
    pub multiple: bool,
}

/// Role layout for a platform (order matters: drop-zones render in this order).
pub fn role_layout(platform: AnalysisPlatform) -> Vec<RoleSpec> {
    let y = RoleSpec { role: AnalysisRole::YResponse, label: "Y, Response", required: true, multiple: false };
    let x = RoleSpec { role: AnalysisRole::XFactor, label: "X, Factor", required: true, multiple: false };
    let by = RoleSpec { role: AnalysisRole::By, label: "By", required: false, multiple: true };
    let weight = RoleSpec { role: AnalysisRole::Weight, label: "Weight", required: false, multiple: false };
    let freq = RoleSpec { role: AnalysisRole::Freq, label: "Freq", required: false, multiple: false };
    match platform {
        AnalysisPlatform::Distribution => vec![y, weight, freq],
        AnalysisPlatform::FitYByX => vec![y, x, by, weight, freq],
        AnalysisPlatform::FitModel => vec![
            RoleSpec { multiple: true, ..y },
            RoleSpec { multiple: true, ..x },
            by,
            weight,
            freq,
        ],
        AnalysisPlatform::Multivariate => vec![
            RoleSpec { multiple: true, ..y },
            by,
            weight,
            freq,
        ],
        AnalysisPlatform::Contingency => vec![y, x, by, weight, freq],
        AnalysisPlatform::GraphBuilder => Vec::new(),
        AnalysisPlatform::DoeDesigner
        | AnalysisPlatform::SpcControlChart
        | AnalysisPlatform::ProcessCapability
        | AnalysisPlatform::GageRr
        | AnalysisPlatform::ReliabilitySurvival
        | AnalysisPlatform::MixedModels
        | AnalysisPlatform::TimeSeriesDsp
        | AnalysisPlatform::BayesianInference
        | AnalysisPlatform::PluginRunner => Vec::new(),
    }
}

pub fn platform_label(platform: AnalysisPlatform) -> &'static str {
    match platform {
        AnalysisPlatform::Distribution => "Distribution",
        AnalysisPlatform::FitYByX => "Fit Y by X",
        AnalysisPlatform::FitModel => "Fit Model",
        AnalysisPlatform::Multivariate => "Multivariate",
        AnalysisPlatform::Contingency => "Contingency",
        AnalysisPlatform::GraphBuilder => "Graph Builder",
        AnalysisPlatform::DoeDesigner => "DOE Designer",
        AnalysisPlatform::SpcControlChart => "SPC Control Chart",
        AnalysisPlatform::ProcessCapability => "Process Capability",
        AnalysisPlatform::GageRr => "Gage R&R",
        AnalysisPlatform::ReliabilitySurvival => "Reliability / Survival",
        AnalysisPlatform::MixedModels => "Mixed Models",
        AnalysisPlatform::TimeSeriesDsp => "Time Series / DSP",
        AnalysisPlatform::BayesianInference => "Bayesian Inference",
        AnalysisPlatform::PluginRunner => "Plugin Runner",
    }
}

pub fn role_label(role: AnalysisRole) -> &'static str {
    match role {
        AnalysisRole::YResponse => "Y, Response",
        AnalysisRole::XFactor => "X, Factor",
        AnalysisRole::By => "By",
        AnalysisRole::Weight => "Weight",
        AnalysisRole::Freq => "Freq",
        _ => "Role",
    }
}

pub fn modeling_type_label(ty: ModelingType) -> &'static str {
    match ty {
        ModelingType::Continuous => "continuous",
        ModelingType::Nominal => "nominal",
        ModelingType::Ordinal => "ordinal",
    }
}

/// Badge colors (clean-room palette) for modeling types.
fn badge_color(ty: ModelingType) -> Color32 {
    match ty {
        ModelingType::Continuous => Color32::from_rgb(38, 150, 140),
        ModelingType::Ordinal => Color32::from_rgb(214, 158, 46),
        ModelingType::Nominal => Color32::from_rgb(140, 100, 200),
    }
}

/// Draw a vector-painted modeling-type badge (rounded chip + label text).
/// Clean-room teal / amber / violet palette; no third-party assets.
fn paint_badge(ui: &mut Ui, ty: ModelingType) {
    let label = modeling_type_label(ty);
    let size = egui::vec2(72.0, 16.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(rect, 4.0, badge_color(ty));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(9.0),
        Color32::WHITE,
    );
}

pub const LAUNCH_PLATFORMS: &[AnalysisPlatform] = &[
    AnalysisPlatform::Distribution,
    AnalysisPlatform::FitYByX,
    AnalysisPlatform::FitModel,
    AnalysisPlatform::Multivariate,
    AnalysisPlatform::Contingency,
];

// ── dialog state ─────────────────────────────────────────────────────────

/// Assigned columns per role zone. Only the roles a platform shows are ever used.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleAssignments {
    /// Y, Response (multiple for Fit Model / Multivariate, single otherwise).
    pub y: Vec<String>,
    /// X, Factor (multiple for Fit Model, single otherwise).
    pub x: Vec<String>,
    /// By (always multi).
    pub by: Vec<String>,
    /// Weight (single).
    pub weight: Option<String>,
    /// Freq (single).
    pub freq: Option<String>,
}

impl RoleAssignments {
    pub fn for_role(&self, role: AnalysisRole) -> Vec<String> {
        match role {
            AnalysisRole::YResponse => self.y.clone(),
            AnalysisRole::XFactor => self.x.clone(),
            AnalysisRole::By => self.by.clone(),
            AnalysisRole::Weight => self.weight.clone().into_iter().collect(),
            AnalysisRole::Freq => self.freq.clone().into_iter().collect(),
            _ => Vec::new(),
        }
    }

    fn is_empty_for(&self, role: AnalysisRole) -> bool {
        self.for_role(role).is_empty()
    }

    /// All currently assigned columns across zones.
    pub fn all_columns(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for c in &self.y { v.push(c.clone()); }
        for c in &self.x { v.push(c.clone()); }
        for c in &self.by { v.push(c.clone()); }
        if let Some(w) = &self.weight { v.push(w.clone()); }
        if let Some(f) = &self.freq { v.push(f.clone()); }
        v
    }
}

/// Hashable key for the per-platform last-run assignment cache.
///
/// [`AnalysisPlatform`] is defined in `leap-core`, which is outside this
/// change's allowed files and derives neither `Hash` nor `Ord` (only
/// `PartialEq, Eq, Serialize, Deserialize`). The orphan rule prevents this
/// crate from adding `impl Hash for AnalysisPlatform`, so the cache uses this
/// transparent newtype key instead of the ideally-shaped
/// `HashMap<AnalysisPlatform, RoleAssignments>`. It adds no state: the stable
/// discriminant below is the only hashed data and conversion is lossless both
/// ways. Callers that do not need the key can use
/// [`AnalysisLaunchDialog::last_assignments_for`] and never see this type.
/// If `leap-core` ever derives `Hash`, the field can become the requested map
/// without changing any lookup semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformKey(pub AnalysisPlatform);

impl std::hash::Hash for PlatformKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // Stable discriminant: the shared enum is not `Hash`, so hash a local
        // integer tag that cannot depend on field ordering or memory layout.
        platform_tag(self.0).hash(state);
    }
}

fn platform_tag(platform: AnalysisPlatform) -> u8 {
    match platform {
        AnalysisPlatform::Distribution => 0,
        AnalysisPlatform::FitYByX => 1,
        AnalysisPlatform::FitModel => 2,
        AnalysisPlatform::Multivariate => 3,
        AnalysisPlatform::Contingency => 4,
        AnalysisPlatform::GraphBuilder => 5,
        AnalysisPlatform::DoeDesigner => 6,
        AnalysisPlatform::SpcControlChart => 7,
        AnalysisPlatform::ProcessCapability => 8,
        AnalysisPlatform::GageRr => 9,
        AnalysisPlatform::ReliabilitySurvival => 10,
        AnalysisPlatform::MixedModels => 11,
        AnalysisPlatform::TimeSeriesDsp => 12,
        AnalysisPlatform::BayesianInference => 13,
        AnalysisPlatform::PluginRunner => 14,
    }
}

impl From<AnalysisPlatform> for PlatformKey {
    fn from(platform: AnalysisPlatform) -> Self {
        Self(platform)
    }
}

impl PlatformKey {
    pub fn platform(self) -> AnalysisPlatform {
        self.0
    }
}

/// Shared role-based launch dialog state.
#[derive(Debug, Clone)]
pub struct AnalysisLaunchDialog {
    pub platform: AnalysisPlatform,
    pub search: String,
    pub active_role: Option<AnalysisRole>,
    /// Role → assigned columns. A column occupies at most one zone.
    pub assignments: RoleAssignments,
    /// Last successful Run assignments per platform (exactly one entry per
    /// platform). See [`PlatformKey`] for why the key is wrapped rather than
    /// the shared [`AnalysisPlatform`] enum itself.
    pub last_assignments: HashMap<PlatformKey, RoleAssignments>,
}

impl AnalysisLaunchDialog {
    pub fn new(platform: AnalysisPlatform) -> Self {
        let mut d = Self {
            platform,
            search: String::new(),
            active_role: None,
            assignments: RoleAssignments::default(),
            last_assignments: HashMap::new(),
        };
        // Default the active role to the first zone of the platform.
        d.active_role = role_layout(platform).first().map(|s| s.role);
        d
    }

    pub fn set_platform(&mut self, platform: AnalysisPlatform) {
        self.platform = platform;
        let allowed: Vec<AnalysisRole> = role_layout(platform).iter().map(|s| s.role).collect();
        // Drop assignments whose role no longer exists on this platform.
        let mut fresh = RoleAssignments::default();
        if allowed.contains(&AnalysisRole::YResponse) { fresh.y = self.assignments.y.clone(); }
        if allowed.contains(&AnalysisRole::XFactor) { fresh.x = self.assignments.x.clone(); }
        if allowed.contains(&AnalysisRole::By) { fresh.by = self.assignments.by.clone(); }
        if allowed.contains(&AnalysisRole::Weight) { fresh.weight = self.assignments.weight.clone(); }
        if allowed.contains(&AnalysisRole::Freq) { fresh.freq = self.assignments.freq.clone(); }
        self.assignments = fresh;
        if !self.active_role.map(|r| allowed.contains(&r)).unwrap_or(false) {
            self.active_role = allowed.first().copied();
        }
    }

    /// Restore the last successful Run assignments for the active platform.
    /// Returns true when a stored assignment existed and was restored.
    pub fn recall_last(&mut self) -> bool {
        let allowed: Vec<AnalysisRole> = role_layout(self.platform).iter().map(|s| s.role).collect();
        let Some(saved) = self
            .last_assignments
            .get(&PlatformKey(self.platform))
            .cloned()
        else {
            return false;
        };
        let mut fresh = RoleAssignments::default();
        if allowed.contains(&AnalysisRole::YResponse) { fresh.y = saved.y.clone(); }
        if allowed.contains(&AnalysisRole::XFactor) { fresh.x = saved.x.clone(); }
        if allowed.contains(&AnalysisRole::By) { fresh.by = saved.by.clone(); }
        if allowed.contains(&AnalysisRole::Weight) { fresh.weight = saved.weight.clone(); }
        if allowed.contains(&AnalysisRole::Freq) { fresh.freq = saved.freq.clone(); }
        self.assignments = fresh;
        if !self.active_role.map(|r| allowed.contains(&r)).unwrap_or(false) {
            self.active_role = allowed.first().copied();
        }
        true
    }

    /// Record the current assignments as the last run for the active platform.
    pub fn record_last(&mut self) {
        self.last_assignments
            .insert(PlatformKey(self.platform), self.assignments.clone());
    }

    /// Read the last-run assignments for `platform` without constructing a
    /// [`PlatformKey`]. Returns `None` when that platform has never run.
    pub fn last_assignments_for(&self, platform: AnalysisPlatform) -> Option<&RoleAssignments> {
        self.last_assignments.get(&PlatformKey(platform))
    }

    pub fn set_search(&mut self, search: impl Into<String>) {
        self.search = search.into();
    }

    pub fn set_active_role(&mut self, role: AnalysisRole) {
        if role_layout(self.platform).iter().any(|s| s.role == role) {
            self.active_role = Some(role);
        }
    }

    pub fn assignments_for(&self, role: AnalysisRole) -> Vec<String> {
        self.assignments.for_role(role)
    }

    /// Assign a column to a role zone (respects `multiple` and uniqueness across zones —
    /// a column may occupy at most one zone). Returns false if the column is already there.
    pub fn assign_column(&mut self, role: AnalysisRole, column: &str) -> bool {
        let spec = role_layout(self.platform).into_iter().find(|s| s.role == role);
        let Some(spec) = spec else { return false };
        // Same column, same zone: no-op.
        if self.assignments.for_role(role).iter().any(|c| c == column) {
            return false;
        }
        // Remove from wherever it currently lives (one column, one zone).
        if self.assignments.all_columns().iter().any(|c| c == column) {
            let mut fresh = RoleAssignments::default();
            fresh.y = self.assignments.y.iter().filter(|c| *c != column).cloned().collect();
            fresh.x = self.assignments.x.iter().filter(|c| *c != column).cloned().collect();
            fresh.by = self.assignments.by.iter().filter(|c| *c != column).cloned().collect();
            fresh.weight = self.assignments.weight.clone().filter(|c| c != column);
            fresh.freq = self.assignments.freq.clone().filter(|c| c != column);
            self.assignments = fresh;
        }
        if !spec.multiple {
            // Single-role zone: assigning a new column replaces any existing
            // assignment (explicit, predictable — the user can also remove first).
            match role {
                AnalysisRole::YResponse => { self.assignments.y = vec![column.to_string()]; }
                AnalysisRole::XFactor => { self.assignments.x = vec![column.to_string()]; }
                AnalysisRole::Weight => { self.assignments.weight = Some(column.to_string()); }
                AnalysisRole::Freq => { self.assignments.freq = Some(column.to_string()); }
                _ => return false,
            }
            return true;
        }
        match role {
            AnalysisRole::YResponse => self.assignments.y.push(column.to_string()),
            AnalysisRole::XFactor => self.assignments.x.push(column.to_string()),
            AnalysisRole::By => self.assignments.by.push(column.to_string()),
            _ => return false,
        }
        true
    }

    /// Remove a column from a zone. Returns false if it was not present.
    pub fn remove_column(&mut self, role: AnalysisRole, column: &str) -> bool {
        match role {
            AnalysisRole::YResponse => {
                let before = self.assignments.y.len();
                self.assignments.y.retain(|c| c != column);
                self.assignments.y.len() != before
            }
            AnalysisRole::XFactor => {
                let before = self.assignments.x.len();
                self.assignments.x.retain(|c| c != column);
                self.assignments.x.len() != before
            }
            AnalysisRole::By => {
                let before = self.assignments.by.len();
                self.assignments.by.retain(|c| c != column);
                self.assignments.by.len() != before
            }
            AnalysisRole::Weight => {
                let had = self.assignments.weight.as_deref() == Some(column);
                if had { self.assignments.weight = None; }
                had
            }
            AnalysisRole::Freq => {
                let had = self.assignments.freq.as_deref() == Some(column);
                if had { self.assignments.freq = None; }
                had
            }
            _ => false,
        }
    }

    /// Columns visible in the picker after the search filter.
    pub fn picker_columns<'a>(&self, columns: &'a [ColumnMeta]) -> Vec<&'a ColumnMeta> {
        let needle = self.search.trim().to_lowercase();
        columns
            .iter()
            .filter(|c| {
                needle.is_empty()
                    || c.name.to_lowercase().contains(&needle)
                    || modeling_type_label(c.modeling_type).contains(&needle)
            })
            .collect()
    }

    /// Missing required roles (returns friendly label list).
    pub fn missing_required(&self) -> Vec<&'static str> {
        role_layout(self.platform)
            .iter()
            .filter(|s| s.required)
            .filter(|s| self.assignments.is_empty_for(s.role))
            .map(|s| s.label)
            .collect()
    }

    pub fn is_valid(&self) -> bool {
        self.missing_required().is_empty()
    }

    /// Validation message for the Run button (empty string when valid).
    pub fn validation_message(&self) -> String {
        let missing = self.missing_required();
        if missing.is_empty() {
            String::new()
        } else {
            format!("Required: {}", missing.join(", "))
        }
    }

    /// Emit the typed request when the dialog is valid; None otherwise.
    pub fn request(&self) -> Option<LaunchRequest> {
        if !self.is_valid() {
            return None;
        }
        Some(LaunchRequest {
            platform: self.platform,
            y: self.assignments.y.clone(),
            x: self.assignments.x.clone(),
            by: self.assignments.by.clone(),
            weight: self.assignments.weight.clone(),
            freq: self.assignments.freq.clone(),
        })
    }

    // ── egui rendering ────────────────────────────────────────────────────

    /// Render the dialog into `ui`. Returns `Some(request)` when Run is clicked and valid.
    pub fn render(&mut self, ui: &mut Ui, columns: &[ColumnMeta]) -> Option<LaunchRequest> {
        let plat_label = platform_label(self.platform);
        ui.heading(format!("{plat_label} — Launch"));

        // Platform selector.
        ui.horizontal(|ui| {
            ui.weak("Platform:");
            egui::ComboBox::from_id_salt("launch_platform")
                .selected_text(plat_label)
                .show_ui(ui, |ui| {
                    for &p in LAUNCH_PLATFORMS {
                        let label = platform_label(p);
                        if ui.selectable_label(self.platform == p, label).clicked() {
                            self.set_platform(p);
                        }
                    }
                });
        });
        ui.separator();

        let mut request = None;
        ui.columns(2, |cols| {
            // ── left: column picker ──
            self.draw_picker(&mut cols[0], columns, false);

            // ── right: role drop-zones ──
            let ui = &mut cols[1];
            self.draw_roles(ui);

            // Validation + Run.
            let missing = self.missing_required();
            if !missing.is_empty() {
                ui.colored_label(Color32::from_rgb(220, 90, 80), self.validation_message());
            } else {
                ui.weak("Ready to run.");
            }
            ui.add_space(6.0);
            let run_ready = self.is_valid();
            let run_btn = egui::Button::new("Run").min_size(egui::vec2(120.0, 28.0));
            if ui.add_enabled(run_ready, run_btn).clicked() {
                request = self.request();
            }
        });
        request
    }

    /// Render the modal variant of the dialog into `ui`.
    ///
    /// Uses vector-painted modeling-type badges and emits a typed
    /// [`LaunchDialogEvent`] instead of an `Option<LaunchRequest>`.
    pub fn render_modal(&mut self, ui: &mut Ui, columns: &[ColumnMeta]) -> LaunchDialogEvent {
        let plat_label = platform_label(self.platform);
        ui.heading(format!("{plat_label} — Launch"));

        // Platform selector.
        ui.horizontal(|ui| {
            ui.weak("Platform:");
            egui::ComboBox::from_id_salt("launch_platform_modal")
                .selected_text(plat_label)
                .show_ui(ui, |ui| {
                    for &p in LAUNCH_PLATFORMS {
                        let label = platform_label(p);
                        if ui.selectable_label(self.platform == p, label).clicked() {
                            self.set_platform(p);
                        }
                    }
                });
        });
        ui.separator();

        let mut event = LaunchDialogEvent::None;
        ui.columns(2, |cols| {
            // ── left: column picker (vector-painted badges) ──
            self.draw_picker(&mut cols[0], columns, true);

            // ── right: role drop-zones ──
            let ui = &mut cols[1];
            self.draw_roles(ui);

            // Validation + recall/clear/cancel/run footer.
            let missing = self.missing_required();
            if !missing.is_empty() {
                ui.colored_label(Color32::from_rgb(220, 90, 80), self.validation_message());
            } else {
                ui.weak("Ready to run.");
            }
            ui.add_space(6.0);
            ui.horizontal_centered(|ui| {
                if ui.button("Recall").clicked() {
                    self.recall_last();
                }
                if ui.button("Clear").clicked() {
                    self.assignments = RoleAssignments::default();
                }
                if ui.button("Cancel").clicked() {
                    event = LaunchDialogEvent::Cancel;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let run_ready = self.is_valid();
                    let accent = ui.visuals().selection.bg_fill;
                    let run_btn = egui::Button::new("Run")
                        .min_size(egui::vec2(150.0, 36.0))
                        .fill(accent)
                        .corner_radius(8.0);
                    if ui.add_enabled(run_ready, run_btn).clicked() {
                        self.record_last();
                        if let Some(req) = self.request() {
                            event = LaunchDialogEvent::Run(req);
                        }
                    }
                });
            });
        });
        event
    }

    /// Left column: search + scrollable column picker.
    fn draw_picker(&mut self, ui: &mut Ui, columns: &[ColumnMeta], painted_badges: bool) {
        ui.heading("Columns");
        let mut search = self.search.clone();
        egui::TextEdit::singleline(&mut search)
            .hint_text("Search columns…")
            .desired_width(f32::INFINITY)
            .show(ui);
        if search != self.search {
            self.set_search(search);
        }
        ui.add_space(4.0);
        let picker: Vec<(String, ModelingType)> = self
            .picker_columns(columns)
            .iter()
            .map(|c| (c.name.clone(), c.modeling_type))
            .collect();
        egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
            if picker.is_empty() {
                ui.weak("No columns match the filter.");
            }
            for (name, ty) in picker {
                let assigned = self.assignments.all_columns().iter().any(|c| c == &name);
                ui.horizontal(|ui| {
                    if painted_badges {
                        paint_badge(ui, ty);
                    } else {
                        let badge = modeling_type_label(ty);
                        ui.label(
                            RichText::new(badge)
                                .small()
                                .color(Color32::WHITE)
                                .background_color(badge_color(ty))
                                .monospace(),
                        );
                    }
                    let text = if assigned {
                        format!("{name}  ✓")
                    } else {
                        name.clone()
                    };
                    let rich = RichText::new(text).color(if assigned {
                        ui.visuals().selection.stroke.color
                    } else {
                        ui.visuals().text_color()
                    });
                    if ui.selectable_label(false, rich).clicked() {
                        if let Some(role) = self.active_role {
                            self.assign_column(role, &name);
                        }
                    }
                });
            }
        });
    }

    /// Right column: role drop-zones.
    fn draw_roles(&mut self, ui: &mut Ui) {
        ui.heading("Roles");
        let specs = role_layout(self.platform);
        for spec in specs {
            let active = self.active_role == Some(spec.role);
            let assigned = self.assignments_for(spec.role);
            let header = format!("{}{}", spec.label, if spec.required { " *" } else { "" });
            let frame = egui::Frame::new()
                .fill(if active {
                    ui.visuals().selection.bg_fill.gamma_multiply(0.35)
                } else {
                    Color32::TRANSPARENT
                })
                .stroke(egui::Stroke::new(
                    1.0_f32,
                    if active {
                        ui.visuals().selection.stroke.color
                    } else {
                        ui.visuals().widgets.inactive.bg_stroke.color
                    },
                ))
                .corner_radius(6.0)
                .inner_margin(6.0);
            frame.show(ui, |ui| {
                let clicked = ui
                    .selectable_label(active, RichText::new(header).strong())
                    .clicked();
                if clicked {
                    self.set_active_role(spec.role);
                }
                if assigned.is_empty() {
                    ui.weak(if spec.required {
                        "— assign via the picker —"
                    } else {
                        "— optional —"
                    });
                } else {
                    for name in assigned {
                        ui.horizontal(|ui| {
                            ui.label(format!("• {name}"));
                            if ui.small_button("×").clicked() {
                                self.remove_column(spec.role, &name);
                            }
                        });
                    }
                }
            });
            ui.add_space(2.0);
        }
    }
}

impl Default for AnalysisLaunchDialog {
    fn default() -> Self {
        Self::new(AnalysisPlatform::Distribution)
    }
}

// ── tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Pos2, RawInput, Rect, Shape, Vec2};

    fn sample_columns() -> Vec<ColumnMeta> {
        vec![
            ColumnMeta {
                name: "temperature".to_string(),
                modeling_type: ModelingType::Continuous,
                units: leap_core::Units::none(),
                nullable: true,
            },
            ColumnMeta {
                name: "group".to_string(),
                modeling_type: ModelingType::Nominal,
                units: leap_core::Units::none(),
                nullable: true,
            },
            ColumnMeta {
                name: "rank".to_string(),
                modeling_type: ModelingType::Ordinal,
                units: leap_core::Units::none(),
                nullable: true,
            },
        ]
    }

    fn headless(dialog: &mut AnalysisLaunchDialog, columns: &[ColumnMeta]) -> egui::FullOutput {
        let ctx = Context::default();
        let mut raw = RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 800.0)));
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = dialog.render(ui, columns);
            });
        })
    }

    fn texts(output: &egui::FullOutput) -> Vec<String> {
        output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.job.text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn dialog_defaults_active_first_zone() {
        let d = AnalysisLaunchDialog::new(AnalysisPlatform::FitYByX);
        assert_eq!(d.active_role, Some(AnalysisRole::YResponse));
        assert_eq!(d.platform, AnalysisPlatform::FitYByX);
    }

    #[test]
    fn assign_moves_column_between_zones() {
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::FitYByX);
        assert!(d.assign_column(AnalysisRole::YResponse, "temperature"));
        assert!(d.assign_column(AnalysisRole::XFactor, "rank"));
        // Same column assigned to a different zone moves it out of the source zone.
        assert!(d.assign_column(AnalysisRole::YResponse, "rank"));
        assert_eq!(d.assignments_for(AnalysisRole::YResponse), vec!["rank".to_string()]);
        assert!(d.assignments_for(AnalysisRole::XFactor).is_empty());
    }

    #[test]
    fn single_zone_replaces_existing_column() {
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::FitYByX);
        assert!(d.assign_column(AnalysisRole::YResponse, "temperature"));
        // Assigning a new column to a filled single zone replaces the old one.
        assert!(d.assign_column(AnalysisRole::YResponse, "rank"));
        assert_eq!(d.assignments_for(AnalysisRole::YResponse), vec!["rank".to_string()]);
        // Assigning the same column returns false (no-op), and removal works.
        assert!(!d.assign_column(AnalysisRole::YResponse, "rank"));
        assert!(d.remove_column(AnalysisRole::YResponse, "rank"));
        assert!(d.assignments_for(AnalysisRole::YResponse).is_empty());
    }

    #[test]
    fn missing_required_blocks_request_and_message() {
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::FitYByX);
        assert!(!d.is_valid());
        assert_eq!(d.missing_required(), vec!["Y, Response", "X, Factor"]);
        assert_eq!(d.request(), None);
        assert!(d.validation_message().contains("Y, Response"));

        d.assign_column(AnalysisRole::YResponse, "temperature");
        assert!(!d.is_valid());
        d.assign_column(AnalysisRole::XFactor, "group");
        assert!(d.is_valid());
        let req = d.request().unwrap();
        assert_eq!(req.platform, AnalysisPlatform::FitYByX);
        assert_eq!(req.y, vec!["temperature".to_string()]);
        assert_eq!(req.x, vec!["group".to_string()]);
    }

    #[test]
    fn search_filter_matches_name_and_modeling_type() {
        let cols = sample_columns();
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::Distribution);
        d.set_search("continuous");
        let names: Vec<&str> = d.picker_columns(&cols).iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["temperature"]);
        d.set_search("group");
        let names: Vec<&str> = d.picker_columns(&cols).iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["group"]);
        d.set_search("");
        assert_eq!(d.picker_columns(&cols).len(), 3);
    }

    #[test]
    fn platform_change_drops_incompatible_assignments() {
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::FitModel);
        d.assign_column(AnalysisRole::YResponse, "temperature");
        d.assign_column(AnalysisRole::XFactor, "group");
        d.assign_column(AnalysisRole::By, "rank");
        d.set_platform(AnalysisPlatform::Distribution);
        assert!(d.assignments_for(AnalysisRole::XFactor).is_empty());
        assert!(d.assignments_for(AnalysisRole::By).is_empty());
        assert_eq!(d.active_role, Some(AnalysisRole::YResponse));
    }

    #[test]
    fn request_carries_optional_roles_and_platform_layout() {
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::Multivariate);
        assert_eq!(role_layout(d.platform).len(), 4);
        d.assign_column(AnalysisRole::YResponse, "temperature");
        d.assign_column(AnalysisRole::YResponse, "rank");
        d.assign_column(AnalysisRole::Weight, "group");
        let req = d.request().unwrap();
        assert_eq!(req.y, vec!["temperature".to_string(), "rank".to_string()]);
        assert_eq!(req.weight.as_deref(), Some("group"));
        assert_eq!(req.x, Vec::<String>::new());
    }

    #[test]
    fn headless_render_shows_disabled_run_message() {
        let cols = sample_columns();
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::FitYByX);
        let output = headless(&mut d, &cols);
        let texts = texts(&output);
        assert!(texts.iter().any(|t| t.contains("Fit Y by X")), "platform header: {texts:?}");
        assert!(texts.iter().any(|t| t.contains("Columns")), "picker heading: {texts:?}");
        assert!(texts.iter().any(|t| t.contains("Roles")), "roles heading: {texts:?}");
        assert!(
            texts.iter().any(|t| t.contains("Required:")),
            "required-role message: {texts:?}"
        );
        assert!(!d.is_valid());
    }

    #[test]
    fn headless_render_shows_valid_state_and_run_enabled() {
        let cols = sample_columns();
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::Distribution);
        d.assign_column(AnalysisRole::YResponse, "temperature");
        let output = headless(&mut d, &cols);
        let texts = texts(&output);
        assert!(texts.iter().any(|t| t.contains("Ready to run")), "{texts:?}");
        assert!(d.is_valid());
    }

    #[test]
    fn headless_search_filters_visible_text() {
        let cols = sample_columns();
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::Distribution);
        d.set_search("continuous");
        let output = headless(&mut d, &cols);
        let texts = texts(&output);
        assert!(texts.iter().any(|t| t.contains("temperature")), "{texts:?}");
        assert!(texts.iter().all(|t| !t.contains("group") || t.contains("Roles")), "{texts:?}");
    }

    fn text_position(output: &egui::FullOutput, needle: &str) -> Option<Pos2> {
        for clipped in &output.shapes {
            if let Shape::Text(t) = &clipped.shape {
                if t.galley.job.text.contains(needle) {
                    return Some(t.pos);
                }
            }
        }
        None
    }

    fn rect_containing(output: &egui::FullOutput, pos: Pos2) -> Option<Rect> {
        let mut best: Option<Rect> = None;
        for clipped in &output.shapes {
            if let Shape::Rect(r) = &clipped.shape {
                if r.rect.contains(pos) {
                    let area = r.rect.width() * r.rect.height();
                    let better = best.map(|b| area < (b.width() * b.height())).unwrap_or(true);
                    if better {
                        best = Some(r.rect);
                    }
                }
            }
        }
        best
    }

    fn two_frame_click(
        d: &mut AnalysisLaunchDialog,
        columns: &[ColumnMeta],
        needle: &str,
    ) -> LaunchDialogEvent {
        let ctx = Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 800.0));

        // Pass 1: locate the button rect.
        let mut raw = RawInput::default();
        raw.screen_rect = Some(screen);
        let output = ctx.run(raw.clone(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = d.render_modal(ui, columns);
            });
        });
        let pos = text_position(&output, needle).unwrap_or_else(|| panic!("needle {needle:?} rendered"));
        let rect = rect_containing(&output, pos).unwrap_or_else(|| panic!("button rect for {needle:?}"));
        let center = rect.center();

        // Frame 1: press (click not committed yet).
        let mut raw_press = RawInput::default();
        raw_press.screen_rect = Some(screen);
        raw_press.events = vec![
            egui::Event::PointerMoved(center),
            egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        let _ = ctx.run(raw_press, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = d.render_modal(ui, columns);
            });
        });

        // Frame 2: release -> click commits and the event is returned.
        let mut raw_release = RawInput::default();
        raw_release.screen_rect = Some(screen);
        raw_release.events = vec![egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }];
        let mut event = LaunchDialogEvent::None;
        let _ = ctx.run(raw_release, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                event = d.render_modal(ui, columns);
            });
        });
        event
    }

    #[test]
    fn recall_last_and_record_last_round_trip() {
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::FitYByX);
        assert!(!d.recall_last(), "no stored assignments -> false");

        d.assign_column(AnalysisRole::YResponse, "temperature");
        d.assign_column(AnalysisRole::XFactor, "group");
        d.record_last();

        // Wipe and recall.
        d.assignments = RoleAssignments::default();
        assert!(d.recall_last());
        assert_eq!(d.assignments_for(AnalysisRole::YResponse), vec!["temperature".to_string()]);
        assert_eq!(d.assignments_for(AnalysisRole::XFactor), vec!["group".to_string()]);

        // record_last overwrites the previous entry (one entry per platform).
        d.remove_column(AnalysisRole::YResponse, "temperature");
        d.record_last();
        d.assignments = RoleAssignments::default();
        assert!(d.recall_last());
        assert!(d.assignments_for(AnalysisRole::YResponse).is_empty());
        let key = PlatformKey(AnalysisPlatform::FitYByX);
        assert_eq!(d.last_assignments.len(), 1);
        assert!(d.last_assignments.contains_key(&key));
        assert_eq!(d.last_assignments[&key].x, vec!["group".to_string()]);
    }

    #[test]
    fn last_assignments_are_readable_by_platform_without_the_key_wrapper() {
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::Distribution);
        d.assign_column(AnalysisRole::YResponse, "temperature");
        d.record_last();

        let saved = d
            .last_assignments_for(AnalysisPlatform::Distribution)
            .expect("stored assignments for the active platform");
        assert_eq!(saved.y, vec!["temperature".to_string()]);
        assert!(
            d.last_assignments_for(AnalysisPlatform::FitModel).is_none(),
            "platforms without a run must not see another platform's entry"
        );
    }

    #[test]
    fn last_assignments_are_isolated_per_platform() {
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::FitYByX);
        d.assign_column(AnalysisRole::YResponse, "temperature");
        d.assign_column(AnalysisRole::XFactor, "group");
        d.record_last();

        d.set_platform(AnalysisPlatform::Distribution);
        d.assignments = RoleAssignments::default();
        d.assign_column(AnalysisRole::YResponse, "rank");
        d.record_last();

        assert_eq!(d.last_assignments.len(), 2);
        assert!(d.recall_last(), "Distribution recall uses its own entry");
        assert_eq!(d.assignments_for(AnalysisRole::YResponse), vec!["rank".to_string()]);
        assert_eq!(d.last_assignments[&PlatformKey(AnalysisPlatform::FitYByX)].x, vec!["group".to_string()]);
        assert_eq!(d.last_assignments[&PlatformKey(AnalysisPlatform::Distribution)].y, vec!["rank".to_string()]);
    }

    #[test]
    fn modal_render_shows_recall_clear_cancel_and_run() {
        let cols = sample_columns();
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::Distribution);
        let ctx = Context::default();
        let mut raw = RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 800.0)));
        let output = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let event = d.render_modal(ui, &cols);
                assert_eq!(event, LaunchDialogEvent::None);
            });
        });
        let texts = texts(&output);
        for needle in ["Columns", "Roles", "Recall", "Clear", "Cancel", "Run"] {
            assert!(texts.iter().any(|t| t.contains(needle)), "missing {needle:?} in {texts:?}");
        }
        // Clean-room: no third-party trademarks anywhere in the modal.
        for banned in ["jmp", "minitab", "origin", "jamovi", "jasp", "rstudio", "excel", "orange", "jsL", "sas", "spss"] {
            assert!(
                !texts.iter().any(|t| t.to_lowercase().contains(banned)),
                "trademark/third-party text {banned:?} found in launch dialog modal"
            );
        }
    }

    #[test]
    fn modal_cancel_click_returns_cancel_event() {
        let cols = sample_columns();
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::FitYByX);
        let event = two_frame_click(&mut d, &cols, "Cancel");
        assert_eq!(event, LaunchDialogEvent::Cancel);
    }

    #[test]
    fn modal_run_click_returns_run_event_and_records_last() {
        let cols = sample_columns();
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::Distribution);
        d.assign_column(AnalysisRole::YResponse, "temperature");
        assert!(d.is_valid());

        let event = two_frame_click(&mut d, &cols, "Run");
        let LaunchDialogEvent::Run(req) = event else {
            panic!("expected Run event, got {event:?}");
        };
        assert_eq!(req.platform, AnalysisPlatform::Distribution);
        assert_eq!(req.y, vec!["temperature".to_string()]);
        // Run must record last assignments for the active platform.
        assert_eq!(d.last_assignments.len(), 1);
        let key = PlatformKey(AnalysisPlatform::Distribution);
        assert_eq!(d.last_assignments[&key].y, vec!["temperature".to_string()]);
        assert_eq!(key.platform(), AnalysisPlatform::Distribution);
    }

    #[test]
    fn modal_recall_click_restores_last_assignments() {
        let cols = sample_columns();
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::FitYByX);
        d.assign_column(AnalysisRole::YResponse, "temperature");
        d.assign_column(AnalysisRole::XFactor, "group");
        d.record_last();
        d.assignments = RoleAssignments::default();
        assert!(!d.is_valid());

        let event = two_frame_click(&mut d, &cols, "Recall");
        assert_eq!(event, LaunchDialogEvent::None);
        assert_eq!(d.assignments_for(AnalysisRole::YResponse), vec!["temperature".to_string()]);
        assert_eq!(d.assignments_for(AnalysisRole::XFactor), vec!["group".to_string()]);
        assert!(d.is_valid());
    }

    #[test]
    fn modal_clear_click_clears_assignments() {
        let cols = sample_columns();
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::Distribution);
        d.assign_column(AnalysisRole::YResponse, "temperature");
        assert!(d.is_valid());

        let event = two_frame_click(&mut d, &cols, "Clear");
        assert_eq!(event, LaunchDialogEvent::None);
        assert!(d.assignments.all_columns().is_empty());
        assert!(!d.is_valid());
    }

    #[test]
    fn picker_badges_are_vector_painted_in_clean_palette() {
        let cols = sample_columns();
        let mut d = AnalysisLaunchDialog::new(AnalysisPlatform::FitYByX);
        let ctx = Context::default();
        let mut raw = RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 800.0)));
        let output = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = d.render_modal(ui, &cols);
            });
        });
        let fills: Vec<Color32> = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Rect(r) => Some(r.fill),
                _ => None,
            })
            .collect();
        for ty in [ModelingType::Continuous, ModelingType::Ordinal, ModelingType::Nominal] {
            assert!(
                fills.contains(&badge_color(ty)),
                "missing vector badge fill for {ty:?}: {fills:?}"
            );
        }
        // Badges are painted shapes, not text-only decorations.
        assert!(
            output.shapes.iter().filter(|s| matches!(&s.shape, Shape::Rect(_))).count() >= 3,
            "expected painted badge rects"
        );
    }

    #[test]
    fn g5_stub_platforms_have_labels_and_no_role_zones() {
        for (platform, label) in [
            (AnalysisPlatform::DoeDesigner, "DOE Designer"),
            (AnalysisPlatform::SpcControlChart, "SPC Control Chart"),
            (AnalysisPlatform::ProcessCapability, "Process Capability"),
            (AnalysisPlatform::GageRr, "Gage R&R"),
            (AnalysisPlatform::ReliabilitySurvival, "Reliability / Survival"),
        ] {
            assert_eq!(platform_label(platform), label);
            assert!(role_layout(platform).is_empty());
            let d = AnalysisLaunchDialog::new(platform);
            assert_eq!(d.active_role, None);
        }
    }
}
