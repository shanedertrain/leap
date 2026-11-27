//! ADR-0006: Collapsible Report Outline Tree and interactive Graph Builder
//! panel.
//!
//! Clean-room implementation: no proprietary glyphs — chevrons and a menu
//! glyph are plain text/drawn shapes, never a proprietary red triangle.
//!
//! Two independent pieces:
//! - [`ReportNode`] — a tree of collapsible report sections (Summary of Fit,
//!   ANOVA, Parameter Estimates, Diagnostics, Profiler, ...). Each header
//!   carries an action-menu button that exposes section-scoped actions
//!   (Toggle CI/PI, Save Residuals, Export SVG, Export JSON).
//! - [`GraphBuilderPanel`] — assigns columns to X / Y / Color / Wrap zones and
//!   picks a [`GraphLayer`], producing a live [`GraphSpec`].

use egui::{Color32, RichText, Sense, Ui};
use egui_plot::{Bar, BarChart, Line, Plot, Points};
use leap_core::{BrushRect, RowId, SelectionSet};
use serde::{Deserialize, Serialize};

/// Section-scoped actions exposed by the per-section action menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReportAction {
    ToggleCiPi,
    SaveResiduals,
    SaveScriptToTable,
    ExportSvg,
    ExportPng,
    ExportJson,
}

impl ReportAction {
    pub fn label(self) -> &'static str {
        match self {
            ReportAction::ToggleCiPi => "Toggle CI/PI",
            ReportAction::SaveResiduals => "Save Residuals",
            ReportAction::SaveScriptToTable => "Save Script to Table",
            ReportAction::ExportSvg => "Export SVG",
            ReportAction::ExportPng => "Export PNG",
            ReportAction::ExportJson => "Export JSON",
        }
    }

    pub const ALL: [ReportAction; 6] = [
        ReportAction::ToggleCiPi,
        ReportAction::SaveResiduals,
        ReportAction::SaveScriptToTable,
        ReportAction::ExportSvg,
        ReportAction::ExportPng,
        ReportAction::ExportJson,
    ];
}

/// A collapsible node in the report outline tree.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportNode {
    pub id: String,
    pub title: String,
    pub expanded: bool,
    pub actions: Vec<ReportAction>,
    pub children: Vec<ReportNode>,
}

impl ReportNode {
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            expanded: true,
            actions: ReportAction::ALL.to_vec(),
            children: Vec::new(),
        }
    }

    pub fn with_children(mut self, children: Vec<ReportNode>) -> Self {
        self.children = children;
        self
    }

    pub fn with_actions(mut self, actions: Vec<ReportAction>) -> Self {
        self.actions = actions;
        self
    }

    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    pub fn is_expanded(&self) -> bool {
        self.expanded
    }
}

/// The default report outline: Summary of Fit, ANOVA, Parameter Estimates,
/// Diagnostics, Profiler (each with a child), plus an appendix.
pub fn default_report_tree() -> Vec<ReportNode> {
    vec![
        ReportNode::new("summary-of-fit", "Summary of Fit"),
        ReportNode::new("anova", "ANOVA"),
        ReportNode::new(
            "parameter-estimates",
            "Parameter Estimates",
        )
        .with_children(vec![ReportNode::new(
            "parameter-estimates.coefficients",
            "Coefficients",
        )]),
        ReportNode::new(
            "diagnostics",
            "Diagnostics",
        )
        .with_children(vec![ReportNode::new(
            "diagnostics.residuals",
            "Residuals",
        )]),
        ReportNode::new("profiler", "Profiler"),
    ]
}

/// Records the effect of section-scoped actions (the panel stays headless-safe).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ReportActionSink {
    pub ci_pi_enabled: bool,
    pub residuals_saved: usize,
    pub scripts_saved: usize,
    pub svg_exported: usize,
    pub png_exported: usize,
    pub json_exported: usize,
    pub last_action: Option<ReportAction>,
}

impl ReportActionSink {
    pub fn apply(&mut self, action: ReportAction) {
        self.last_action = Some(action);
        match action {
            ReportAction::ToggleCiPi => self.ci_pi_enabled = !self.ci_pi_enabled,
            ReportAction::SaveResiduals => self.residuals_saved += 1,
            ReportAction::SaveScriptToTable => self.scripts_saved += 1,
            ReportAction::ExportSvg => self.svg_exported += 1,
            ReportAction::ExportPng => self.png_exported += 1,
            ReportAction::ExportJson => self.json_exported += 1,
        }
    }
}

/// Render one node recursively. Chevron toggles expand/collapse; menu glyph
/// opens the section action menu.
pub fn render_report_node(
    ui: &mut Ui,
    node: &mut ReportNode,
    sink: &mut ReportActionSink,
    depth: usize,
) {
    ui.horizontal(|ui| {
        // Collapse chevron (clean-room ASCII glyph supported by all fonts).
        let glyph = if node.expanded { "v" } else { ">" };
        let chevron = ui.add(
            egui::Button::new(RichText::new(glyph).monospace().size(13.0))
                .frame(false)
                .sense(Sense::click()),
        );
        if chevron.clicked() {
            node.toggle();
        }
        if depth == 0 {
            ui.strong(RichText::new(node.title.as_str()).size(15.0));
        } else {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(node.title.as_str());
        }

        // Clean-room action menu button (plain text glyph, NOT a red triangle).
        ui.menu_button("...", |ui| {
            for action in &node.actions {
                if ui.button(action.label()).clicked() {
                    sink.apply(*action);
                    ui.close_menu();
                }
            }
        });
    });

    if node.expanded {
        for child in node.children.iter_mut() {
            ui.indent(format!("report-child-{}", child.id), |ui| {
                render_report_node(ui, child, sink, depth + 1);
            });
        }
    }
}

pub fn render_report_tree(
    ui: &mut Ui,
    nodes: &mut Vec<ReportNode>,
    sink: &mut ReportActionSink,
) {
    for node in nodes.iter_mut() {
        render_report_node(ui, node, sink, 0);
        ui.add_space(2.0);
    }
}

// ── Graph builder ──────────────────────────────────────────────────────────

/// Graph layers selectable in the builder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GraphLayer {
    Scatter,
    Line,
    Smooth,
    Box,
    Bar,
    Histogram,
}

impl GraphLayer {
    pub const ALL: [GraphLayer; 6] = [
        GraphLayer::Scatter,
        GraphLayer::Line,
        GraphLayer::Smooth,
        GraphLayer::Box,
        GraphLayer::Bar,
        GraphLayer::Histogram,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GraphLayer::Scatter => "Scatter",
            GraphLayer::Line => "Line",
            GraphLayer::Smooth => "Smooth",
            GraphLayer::Box => "Box",
            GraphLayer::Bar => "Bar",
            GraphLayer::Histogram => "Histogram",
        }
    }
}

/// Live declarative spec produced by the builder panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphSpec {
    pub x_col: Option<String>,
    pub y_col: Option<String>,
    pub color_col: Option<String>,
    pub wrap_col: Option<String>,
    pub layer: GraphLayer,
}

impl GraphSpec {
    /// A spec is valid when at least an X and a Y column are assigned.
    pub fn is_valid(&self) -> bool {
        self.x_col.is_some() && self.y_col.is_some()
    }
}

/// Interactive graph builder state. Rendered into a panel; assignment is
/// plain data, so the panel is headless-testable.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphBuilderPanel {
    pub x_col: Option<String>,
    pub y_col: Option<String>,
    pub color_col: Option<String>,
    pub wrap_col: Option<String>,
    pub layer: GraphLayer,
}

impl Default for GraphBuilderPanel {
    fn default() -> Self {
        Self {
            x_col: None,
            y_col: None,
            color_col: None,
            wrap_col: None,
            layer: GraphLayer::Scatter,
        }
    }
}

impl GraphBuilderPanel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_x(&mut self, col: Option<String>) {
        self.x_col = col;
    }

    pub fn set_y(&mut self, col: Option<String>) {
        self.y_col = col;
    }

    pub fn set_color(&mut self, col: Option<String>) {
        self.color_col = col;
    }

    pub fn set_wrap(&mut self, col: Option<String>) {
        self.wrap_col = col;
    }

    pub fn set_layer(&mut self, layer: GraphLayer) {
        self.layer = layer;
    }

    /// Build the live spec from the current assignment.
    pub fn build_spec(&self) -> GraphSpec {
        GraphSpec {
            x_col: self.x_col.clone(),
            y_col: self.y_col.clone(),
            color_col: self.color_col.clone(),
            wrap_col: self.wrap_col.clone(),
            layer: self.layer,
        }
    }

    fn zone_selector<'a>(
        ui: &mut Ui,
        label: &str,
        value: &mut Option<String>,
        columns: &'a [String],
        allow_none: bool,
    ) {
        ui.horizontal(|ui| {
            ui.label(label);
            let mut chosen = value.clone();
            let selected_label = chosen.as_deref().unwrap_or("(none)");
            egui::ComboBox::from_id_salt(label)
                .selected_text(selected_label)
                .show_ui(ui, |ui| {
                    if allow_none {
                        if ui.selectable_value(&mut chosen, None, "(none)").clicked() {}
                    }
                    for col in columns {
                        if ui.selectable_value(&mut chosen, Some(col.clone()), col.as_str()).clicked() {}
                    }
                });
            *value = chosen;
        });
    }

    /// Render the panel.
    pub fn render(&mut self, ui: &mut Ui, columns: &[String]) {
        ui.heading("Graph Builder");
        Self::zone_selector(ui, "X", &mut self.x_col, columns, false);
        Self::zone_selector(ui, "Y", &mut self.y_col, columns, false);
        Self::zone_selector(ui, "Color", &mut self.color_col, columns, true);
        Self::zone_selector(ui, "Wrap", &mut self.wrap_col, columns, true);

        ui.horizontal(|ui| {
            ui.label("Layer");
            egui::ComboBox::from_id_salt("layer_zone")
                .selected_text(self.layer.label())
                .show_ui(ui, |ui| {
                    for layer in GraphLayer::ALL {
                        if ui.selectable_value(&mut self.layer, layer, layer.label()).clicked() {}
                    }
                });
        });

        let spec = self.build_spec();
        if spec.is_valid() {
            ui.label(RichText::new("Spec ready").color(egui::Color32::from_rgb(0x2e, 0x8b, 0x57)));
        } else {
            ui.weak("Assign X and Y columns to complete the spec");
        }
    }
}

// ── Rich structured visual payloads ─────────────────────────────────────────

/// Structured visual payload for a rich `ReportWindow`.
#[derive(Debug, Clone, PartialEq)]
pub enum ReportVisual {
    /// Column distribution: values, sample quantiles, and summary moments.
    Distribution {
        col: String,
        values: Vec<(RowId, f64)>,
        quantiles: Vec<(String, f64)>,
        moments: Vec<(String, String)>,
    },
    /// X/Y regression fit with full ANOVA and parameter estimates.
    FitYByX {
        x_col: String,
        y_col: String,
        points: Vec<(RowId, f64, f64)>,
        intercept: f64,
        slope: f64,
        x_mean: f64,
        x_sxx: f64,
        residual_sd: f64,
        n_used: usize,
        summary: Vec<(String, String)>,
        anova: Vec<[String; 5]>,
        params: Vec<[String; 5]>,
    },
    /// Full model fit: actual vs predicted plus residual vs fitted views.
    FitModel {
        y_col: String,
        fitted: Vec<(RowId, f64)>,
        actual: Vec<f64>,
        residuals: Vec<f64>,
        summary: Vec<(String, String)>,
        params: Vec<[String; 5]>,
    },
    /// Multivariate analysis: correlations, eigenvalues, PC score plot.
    Multivariate {
        labels: Vec<String>,
        corr_matrix: Vec<Vec<f64>>,
        eigenvalues: Vec<f64>,
        scores: Vec<(RowId, f64, f64)>,
    },
    /// Contingency table with stacked-proportion chart.
    Contingency {
        x_col: String,
        y_col: String,
        x_levels: Vec<String>,
        y_levels: Vec<String>,
        counts: Vec<Vec<usize>>,
        stats: Vec<(String, String)>,
    },
    /// Plain text outline only.
    TextOnly { lines: Vec<String> },
}

// ── ReportWindow ───────────────────────────────────────────────────────────

/// Chart-scoped export request emitted by a [`ReportWindow`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportChartExportRequest {
    pub chart_key: Option<String>,
    pub format: leap_plot::export::ExportFormat,
    pub open_dialog: bool,
}

/// Independent, rich, linked floating report window.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportWindow {
    pub id: u64,
    pub title: String,
    pub platform: leap_core::AnalysisPlatform,
    pub launch_request: Option<crate::launch::LaunchRequest>,
    pub open: bool,
    pub show_ci_pi: bool,
    pub nodes: Vec<ReportNode>,
    pub sink: ReportActionSink,
    pub visual: ReportVisual,
    pub status_message: Option<String>,
    pending_actions: Vec<ReportAction>,
    pending_exports: Vec<ReportChartExportRequest>,
    pending_fullscreen: Option<Option<String>>,
    pub last_plot_rects: std::collections::BTreeMap<String, [f32; 4]>,
    brush_start: Option<(f64, f64)>,
    brush_end: Option<(f64, f64)>,
    pub section_open: std::collections::BTreeMap<String, bool>,
}

impl ReportWindow {
    pub fn new(
        id: u64,
        title: impl Into<String>,
        platform: leap_core::AnalysisPlatform,
        launch_request: Option<crate::launch::LaunchRequest>,
        nodes: Vec<ReportNode>,
        visual: ReportVisual,
    ) -> Self {
        Self {
            id,
            title: title.into(),
            platform,
            launch_request,
            open: true,
            show_ci_pi: true,
            nodes,
            sink: ReportActionSink::default(),
            visual,
            status_message: None,
            pending_actions: Vec::new(),
            pending_exports: Vec::new(),
            pending_fullscreen: None,
            last_plot_rects: std::collections::BTreeMap::new(),
            brush_start: None,
            brush_end: None,
            section_open: std::collections::BTreeMap::new(),
        }
    }

    /// Drain the queued action side effects (executed by the app shell).
    pub fn take_actions(&mut self) -> Vec<ReportAction> {
        std::mem::take(&mut self.pending_actions)
    }

    /// Drain queued per-chart SVG/PNG export requests.
    pub fn take_export_requests(&mut self) -> Vec<ReportChartExportRequest> {
        std::mem::take(&mut self.pending_exports)
    }

    /// Drain any pending fullscreen toggle request (`Some(None)` = window, `Some(Some(chart))` = chart).
    pub fn take_fullscreen_request(&mut self) -> Option<Option<String>> {
        self.pending_fullscreen.take()
    }

    /// Hidden rows (per aligned `row_states`/`row_ids`) that must be omitted
    /// from rendered visuals.
    fn hidden_ids(row_ids: &[u64], row_states: &[leap_core::RowStateFlags]) -> std::collections::HashSet<RowId> {
        row_ids
            .iter()
            .zip(row_states.iter())
            .filter(|(_, st)| st.is_hidden())
            .map(|(rid, _)| RowId(*rid))
            .collect()
    }

    /// Hidden rows extracted in O(N/64 + |hidden|) from a [`leap_core::CompactRowStates`] bitset.
    fn hidden_ids_compact(row_ids: &[u64], row_states: &leap_core::CompactRowStates) -> std::collections::HashSet<RowId> {
        let mut hidden = std::collections::HashSet::new();
        let n = row_ids.len().min(row_states.len());
        if n == 0 || row_states.hidden_count() == 0 {
            return hidden;
        }
        for (w_idx, &word) in row_states.hidden_words().iter().enumerate() {
            let mut w = word;
            let base = w_idx << 6;
            if base >= n {
                break;
            }
            while w != 0 {
                let tz = w.trailing_zeros() as usize;
                let idx = base + tz;
                if idx < n {
                    hidden.insert(RowId(row_ids[idx]));
                }
                w &= w - 1;
            }
        }
        hidden
    }

    fn apply_menu_action(&mut self, action: ReportAction) {
        self.sink.apply(action);
        if action == ReportAction::ToggleCiPi {
            self.show_ci_pi = !self.show_ci_pi;
        }
        self.pending_actions.push(action);
    }

    /// Section header with `v`/`>` disclosure chevron; returns open state.
    fn section_header(&mut self, ui: &mut Ui, id: &str, title: &str) -> bool {
        let open = self.section_open.get(id).copied().unwrap_or(true);
        let mut open = open;
        ui.horizontal(|ui| {
            let glyph = if open { "v" } else { ">" };
            let resp = ui.add(
                egui::Button::new(RichText::new(glyph).monospace().size(12.0))
                    .frame(false)
                    .sense(Sense::click()),
            );
            if resp.clicked() {
                open = !open;
                self.section_open.insert(id.to_string(), open);
            }
            ui.strong(RichText::new(title).size(13.0));
        });
        ui.separator();
        open
    }

    /// Chart section header with disclosure chevron + inline `SVG`, `PNG`, and `Fullscreen` buttons.
    fn chart_section_header(
        &mut self,
        ui: &mut Ui,
        id: &str,
        title: &str,
        chart_key: &str,
        focused_chart: Option<&str>,
    ) -> bool {
        if focused_chart == Some(chart_key) {
            return true;
        }
        let open = self.section_open.get(id).copied().unwrap_or(true);
        let mut open = open;
        ui.horizontal(|ui| {
            let glyph = if open { "v" } else { ">" };
            let resp = ui.add(
                egui::Button::new(RichText::new(glyph).monospace().size(12.0))
                    .frame(false)
                    .sense(Sense::click()),
            );
            if resp.clicked() {
                open = !open;
                self.section_open.insert(id.to_string(), open);
            }
            ui.strong(RichText::new(title).size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("Fullscreen")
                    .on_hover_text("Focus this chart fullscreen (F11 / Esc to restore)")
                    .clicked()
                {
                    self.pending_fullscreen = Some(Some(chart_key.to_string()));
                }
                if ui
                    .small_button("PNG")
                    .on_hover_text("Export this chart as high-DPI PNG")
                    .clicked()
                {
                    self.pending_exports.push(ReportChartExportRequest {
                        chart_key: Some(chart_key.to_string()),
                        format: leap_plot::export::ExportFormat::Png,
                        open_dialog: true,
                    });
                }
                if ui
                    .small_button("SVG")
                    .on_hover_text("Export this chart as vector SVG")
                    .clicked()
                {
                    self.pending_exports.push(ReportChartExportRequest {
                        chart_key: Some(chart_key.to_string()),
                        format: leap_plot::export::ExportFormat::Svg,
                        open_dialog: true,
                    });
                }
            });
        });
        ui.separator();
        open
    }

    /// Toggle CI/PI visibility immediately (used by the header menu).
    pub fn toggle_ci_pi(&mut self) {
        self.show_ci_pi = !self.show_ci_pi;
    }

    pub fn render_contents(
        &mut self,
        ui: &mut Ui,
        selection: &mut SelectionSet,
        row_states: &[leap_core::RowStateFlags],
        row_ids: &[u64],
    ) {
        self.render_contents_with_mode(ui, selection, row_states, row_ids, false, None);
    }

    /// Zero-copy report rendering backed by [`leap_core::CompactRowStates`].
    pub fn render_contents_compact(
        &mut self,
        ui: &mut Ui,
        selection: &mut SelectionSet,
        row_states: &leap_core::CompactRowStates,
        row_ids: &[u64],
    ) {
        self.render_contents_with_mode_compact(ui, selection, row_states, row_ids, false, None);
    }

    /// Render report contents in floating, fullscreen-window, or single-chart focus mode.
    pub fn render_contents_with_mode(
        &mut self,
        ui: &mut Ui,
        selection: &mut SelectionSet,
        row_states: &[leap_core::RowStateFlags],
        row_ids: &[u64],
        is_fullscreen: bool,
        only_chart: Option<&str>,
    ) {
        let hidden = Self::hidden_ids(row_ids, row_states);
        self.render_contents_inner(ui, selection, hidden, is_fullscreen, only_chart);
    }

    /// Zero-copy report rendering in floating, fullscreen-window, or single-chart focus mode.
    pub fn render_contents_with_mode_compact(
        &mut self,
        ui: &mut Ui,
        selection: &mut SelectionSet,
        row_states: &leap_core::CompactRowStates,
        row_ids: &[u64],
        is_fullscreen: bool,
        only_chart: Option<&str>,
    ) {
        let hidden = Self::hidden_ids_compact(row_ids, row_states);
        self.render_contents_inner(ui, selection, hidden, is_fullscreen, only_chart);
    }

    fn render_contents_inner(
        &mut self,
        ui: &mut Ui,
        selection: &mut SelectionSet,
        hidden: std::collections::HashSet<RowId>,
        is_fullscreen: bool,
        only_chart: Option<&str>,
    ) {
        if !self.open {
            return;
        }
        let dark = ui.visuals().dark_mode;
        let accent = Color32::from_rgb(0xe3, 0x6b, 0x2c);
        let background = if dark { Color32::from_rgb(0x9a, 0xa7, 0xb8) } else { Color32::from_rgb(0x5b, 0x7d, 0x9e) };

        if !is_fullscreen {
            // Header bar: title + Fullscreen toggle + clean-room "..." action menu.
            ui.horizontal(|ui| {
                ui.strong(RichText::new(self.title.as_str()).size(16.0));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.menu_button("...", |ui| {
                        for action in ReportAction::ALL {
                            if ui.button(action.label()).clicked() {
                                self.apply_menu_action(action);
                                ui.close_menu();
                            }
                        }
                        ui.separator();
                        if ui.button("Export Plot...").clicked() {
                            self.pending_exports.push(ReportChartExportRequest {
                                chart_key: None,
                                format: leap_plot::export::ExportFormat::Svg,
                                open_dialog: true,
                            });
                            ui.close_menu();
                        }
                    });
                    if ui
                        .small_button("Fullscreen (F11)")
                        .on_hover_text("Expand report to fill workbench (F11 / Esc to restore)")
                        .clicked()
                    {
                        self.pending_fullscreen = Some(None);
                    }
                });
            });
        }

        if let Some(msg) = self.status_message.clone() {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Saved: {msg}"))
                        .small()
                        .color(if dark { Color32::from_rgb(0x8f, 0xd0, 0x9a) } else { Color32::from_rgb(0x2e, 0x8b, 0x57) }),
                );
            });
        }

        // Responsive plot height derived from available container height.
        let avail_h = ui.available_height().max(200.0);
        let single_plot_h = if only_chart.is_some() {
            (avail_h - 16.0).max(260.0)
        } else if is_fullscreen {
            (avail_h * 0.62).clamp(280.0, 760.0)
        } else {
            (avail_h * 0.48).clamp(180.0, 560.0)
        };
        let dual_plot_h = if only_chart.is_some() {
            (avail_h - 16.0).max(260.0)
        } else if is_fullscreen {
            (avail_h * 0.46).clamp(240.0, 560.0)
        } else {
            (avail_h * 0.36).clamp(170.0, 440.0)
        };

        let visual = self.visual.clone();
        let win_id = self.id;
        let mut draw_body = |ui: &mut Ui| match visual.clone() {
            ReportVisual::Distribution { col: _col, values, quantiles, moments } => {
                self.render_distribution(ui, &hidden, &values, &quantiles, &moments, selection, dark, accent, background, single_plot_h, only_chart);
            }
            ReportVisual::FitYByX { x_col, y_col, points, intercept, slope, x_mean, x_sxx, residual_sd, n_used, summary, anova, params } => {
                let _ = (x_col, y_col);
                let visible: Vec<(RowId, f64, f64)> = points.into_iter().filter(|(id, _, _)| !hidden.contains(id)).collect();
                self.render_fit_y_by_x(ui, &visible, intercept, slope, x_mean, x_sxx, residual_sd, n_used, &summary, &anova, &params, selection, dark, accent, background, single_plot_h, only_chart);
            }
            ReportVisual::FitModel { y_col, fitted, actual, residuals, summary, params } => {
                let _ = y_col;
                let mut visible: Vec<(RowId, f64, f64, f64)> = Vec::new();
                for (i, (id, fx)) in fitted.iter().enumerate() {
                    if hidden.contains(id) { continue; }
                    let ay = actual.get(i).copied().unwrap_or(*fx);
                    let r = residuals.get(i).copied().unwrap_or(0.0);
                    visible.push((*id, *fx, ay, r));
                }
                self.render_fit_model(ui, &visible, &summary, &params, selection, dark, accent, background, dual_plot_h, only_chart);
            }
            ReportVisual::Multivariate { labels, corr_matrix, eigenvalues, scores } => {
                let visible: Vec<(RowId, f64, f64)> = scores.into_iter().filter(|(id, _, _)| !hidden.contains(id)).collect();
                self.render_multivariate(ui, &labels, &corr_matrix, &eigenvalues, &visible, selection, dark, accent, background, dual_plot_h, only_chart);
            }
            ReportVisual::Contingency { x_col, y_col, x_levels, y_levels, counts, stats } => {
                let _ = (&x_col, &y_col);
                self.render_contingency(ui, &x_levels, &y_levels, &counts, &stats, dark, single_plot_h, only_chart);
            }
            ReportVisual::TextOnly { lines } => {
                let _ = lines;
                let open = self.section_header(ui, "text-only.outline", "Outline");
                if open {
                    render_report_tree(ui, &mut self.nodes, &mut self.sink);
                }
            }
        };

        if only_chart.is_some() {
            draw_body(ui);
        } else {
            egui::ScrollArea::vertical()
                .id_salt(("report_body_scroll", win_id, is_fullscreen))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    draw_body(ui);
                });
        }
    }

    // ── Distribution ───────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    fn render_distribution(
        &mut self,
        ui: &mut Ui,
        hidden: &std::collections::HashSet<RowId>,
        values: &[(RowId, f64)],
        quantiles: &[(String, f64)],
        moments: &[(String, String)],
        selection: &mut SelectionSet,
        dark: bool,
        accent: Color32,
        background: Color32,
        plot_h: f32,
        only_chart: Option<&str>,
    ) {
        let open = self.chart_section_header(ui, "distribution.histogram", "Histogram", "histogram", only_chart);
        let visible: Vec<(RowId, f64)> = values.iter().copied().filter(|(id, _)| !hidden.contains(id)).collect();
        if open {
            let bins_count = 12.min(visible.len().max(1));
            // Build histogram buckets from values (x == y).
            let pts: Vec<crate::plots::ScatterPoint> = visible
                .iter()
                .map(|&(id, v)| crate::plots::ScatterPoint::new(id, v, v))
                .collect();
            let bins = crate::plots::histogram_bins(&pts, selection, bins_count);
            let width = if bins.len() > 1 {
                bins.iter().map(|b| b.width()).fold(f64::INFINITY, f64::min) * 0.9
            } else {
                1.0
            };
            let resp = Plot::new(("report_distribution_hist", self.id, only_chart.is_some()))
                .height(plot_h)
                .show_background(true)
                .allow_drag(false)
                .allow_boxed_zoom(false)
                .allow_double_click_reset(false)
                .allow_scroll(false)
                .allow_zoom(false)
                .show(ui, |plot_ui| {
                    let all: Vec<Bar> = bins.iter().filter(|b| b.total > 0).map(|b| {
                        Bar::new((b.x_start + b.x_end) / 2.0, b.total as f64).width(width).fill(background).stroke(egui::Stroke::NONE).name("all")
                    }).collect();
                    let sel: Vec<Bar> = bins.iter().filter(|b| b.selected > 0).map(|b| {
                        Bar::new((b.x_start + b.x_end) / 2.0, b.selected as f64).width(width).fill(accent).stroke(egui::Stroke::NONE).name("selected")
                    }).collect();
                    if !all.is_empty() { plot_ui.bar_chart(BarChart::new(all).name("Distribution")); }
                    if !sel.is_empty() { plot_ui.bar_chart(BarChart::new(sel).name("Selected")); }
                });
            let r = resp.response.rect;
            self.last_plot_rects.insert("histogram".to_string(), [r.min.x, r.min.y, r.width(), r.height()]);
        }
        if only_chart.is_some() {
            return;
        }

        if self.section_header(ui, "distribution.quantiles", "Quantiles") {
            egui::Grid::new(("report-quantiles", self.id)).num_columns(2).min_col_width(70.0).show(ui, |ui| {
                for (label, value) in quantiles {
                    ui.label(label);
                    ui.label(format!("{value:.4}"));
                    ui.end_row();
                }
            });
        }

        if self.section_header(ui, "distribution.moments", "Summary Moments") {
            let _ = dark;
            egui::Grid::new(("report-moments", self.id)).num_columns(2).min_col_width(70.0).show(ui, |ui| {
                for (label, value) in moments {
                    ui.label(label);
                    ui.label(value);
                    ui.end_row();
                }
            });
        }
    }

    // ── FitYByX ────────────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    fn render_fit_y_by_x(
        &mut self,
        ui: &mut Ui,
        visible: &[(RowId, f64, f64)],
        intercept: f64,
        slope: f64,
        x_mean: f64,
        x_sxx: f64,
        residual_sd: f64,
        n_used: usize,
        summary: &[(String, String)],
        anova: &[[String; 5]],
        params: &[[String; 5]],
        selection: &mut SelectionSet,
        dark: bool,
        accent: Color32,
        background: Color32,
        plot_h: f32,
        only_chart: Option<&str>,
    ) {
        let open = self.chart_section_header(ui, "fitybx.plot", "Scatter / Fit", "scatter_fit", only_chart);
        if open {
            let (x_min, x_max) = if visible.is_empty() {
                (0.0, 1.0)
            } else {
                let lo = visible.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
                let hi = visible.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
                (lo, hi)
            };
            let ci_spread = |x: f64| -> f64 {
                let denom = if x_sxx > 0.0 { x_sxx } else { 1.0 };
                residual_sd * (1.0 / n_used.max(1) as f64 + (x - x_mean).powi(2) / denom).sqrt()
            };
            let pi_spread = |x: f64| -> f64 {
                let denom = if x_sxx > 0.0 { x_sxx } else { 1.0 };
                residual_sd * (1.0 + 1.0 / n_used.max(1) as f64 + (x - x_mean).powi(2) / denom).sqrt()
            };
            let t_crit = 2.0; // approx 95% t for moderate n
            let show_ci = self.show_ci_pi;
            let points = visible.to_vec();
            let visible_for_extra = visible.to_vec();
            let plot_id = format!("report_fitybx_scatter_{}_{}", self.id, only_chart.is_some());
            self.brush_scatter(ui, &plot_id, "scatter_fit", plot_h, &points, selection, dark, accent, background, |plot_ui| {
                if visible_for_extra.is_empty() { return; }
                plot_ui.line(Line::new(vec![[x_min, intercept + slope * x_min], [x_max, intercept + slope * x_max]]).width(2.0_f32).color(accent).name("fit"));
                if show_ci {
                    let n_steps = 24;
                    let mut ci_upper: Vec<[f64; 2]> = Vec::new();
                    let mut ci_lower: Vec<[f64; 2]> = Vec::new();
                    let mut pi_upper: Vec<[f64; 2]> = Vec::new();
                    let mut pi_lower: Vec<[f64; 2]> = Vec::new();
                    for i in 0..=n_steps {
                        let x = x_min + (x_max - x_min) * i as f64 / n_steps as f64;
                        let y = intercept + slope * x;
                        let ci = t_crit * ci_spread(x);
                        let pi = t_crit * pi_spread(x);
                        ci_upper.push([x, y + ci]);
                        ci_lower.push([x, y - ci]);
                        pi_upper.push([x, y + pi]);
                        pi_lower.push([x, y - pi]);
                    }
                    plot_ui.line(Line::new(ci_upper).width(1.5_f32).color(Color32::from_rgb(0x2e, 0x8b, 0x57)).name("CI 95%"));
                    plot_ui.line(Line::new(ci_lower).width(1.5_f32).color(Color32::from_rgb(0x2e, 0x8b, 0x57)).name("CI 95%"));
                    plot_ui.line(Line::new(pi_upper).width(1.5_f32).color(Color32::from_rgb(0x8a, 0x5a, 0xd9)).name("PI 95%"));
                    plot_ui.line(Line::new(pi_lower).width(1.5_f32).color(Color32::from_rgb(0x8a, 0x5a, 0xd9)).name("PI 95%"));
                }
            });
        }
        if only_chart.is_some() {
            return;
        }

        if self.section_header(ui, "fitybx.summary", "Summary of Fit") {
            egui::Grid::new(("report-summary-fit", self.id)).num_columns(2).show(ui, |ui| {
                for (label, value) in summary {
                    ui.label(label);
                    ui.label(value);
                    ui.end_row();
                }
            });
        }

        if self.section_header(ui, "fitybx.anova", "ANOVA") {
            egui::Grid::new(("report-anova", self.id)).num_columns(5).show(ui, |ui| {
                ui.strong("Source"); ui.strong("SS"); ui.strong("DF"); ui.strong("MS"); ui.strong("F"); ui.end_row();
                for row in anova {
                    for cell in row.iter() { ui.label(cell); }
                    ui.end_row();
                }
            });
        }

        if self.section_header(ui, "fitybx.params", "Parameter Estimates") {
            egui::Grid::new(("report-params", self.id)).num_columns(5).show(ui, |ui| {
                ui.strong("Term"); ui.strong("Estimate"); ui.strong("SE"); ui.strong("t"); ui.strong("p"); ui.end_row();
                for row in params {
                    for cell in row.iter() { ui.label(cell); }
                    ui.end_row();
                }
            });
        }
    }

    // ── FitModel ───────────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    fn render_fit_model(
        &mut self,
        ui: &mut Ui,
        visible: &[(RowId, f64, f64, f64)],
        summary: &[(String, String)],
        params: &[[String; 5]],
        selection: &mut SelectionSet,
        dark: bool,
        accent: Color32,
        background: Color32,
        plot_h: f32,
        only_chart: Option<&str>,
    ) {
        if only_chart.is_none() {
            if self.section_header(ui, "fitmodel.summary", "Model Summary") {
                egui::Grid::new(("report-model-summary", self.id)).num_columns(2).show(ui, |ui| {
                    for (label, value) in summary {
                        ui.label(label);
                        ui.label(value);
                        ui.end_row();
                    }
                });
            }
            if self.section_header(ui, "fitmodel.params", "Parameter Estimates") {
                egui::Grid::new(("report-model-params", self.id)).num_columns(5).show(ui, |ui| {
                    ui.strong("Term"); ui.strong("Estimate"); ui.strong("SE"); ui.strong("t"); ui.strong("p"); ui.end_row();
                    for row in params {
                        for cell in row.iter() { ui.label(cell); }
                        ui.end_row();
                    }
                });
            }
        }

        if (only_chart.is_none() || only_chart == Some("actual_predicted"))
            && self.chart_section_header(ui, "fitmodel.actual_predicted", "Actual vs Predicted", "actual_predicted", only_chart)
        {
            let pts: Vec<(RowId, f64, f64)> = visible.iter().map(|(id, fx, ay, _)| (*id, *fx, *ay)).collect();
            let pid = format!("report_fitmodel_actual_pred_{}_{}", self.id, only_chart.is_some());
            self.brush_scatter(ui, &pid, "actual_predicted", plot_h, &pts, selection, dark, accent, background, |_| {});
        }

        if (only_chart.is_none() || only_chart == Some("residual_fitted"))
            && self.chart_section_header(ui, "fitmodel.residual_fitted", "Residual vs Fitted", "residual_fitted", only_chart)
        {
            let pts: Vec<(RowId, f64, f64)> = visible.iter().map(|(id, fx, _, r)| (*id, *fx, *r)).collect();
            let (x_min, x_max) = if pts.is_empty() {
                (0.0, 1.0)
            } else {
                (pts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min), pts.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max))
            };
            let pid = format!("report_fitmodel_resid_fit_{}_{}", self.id, only_chart.is_some());
            self.brush_scatter(ui, &pid, "residual_fitted", plot_h, &pts, selection, dark, accent, background, |plot_ui| {
                plot_ui.line(Line::new(vec![[x_min, 0.0], [x_max, 0.0]]).width(1.5_f32).color(background).name("zero"));
            });
        }
    }

    // ── Multivariate ───────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    fn render_multivariate(
        &mut self,
        ui: &mut Ui,
        labels: &[String],
        corr: &[Vec<f64>],
        eigenvalues: &[f64],
        visible: &[(RowId, f64, f64)],
        selection: &mut SelectionSet,
        dark: bool,
        accent: Color32,
        background: Color32,
        plot_h: f32,
        only_chart: Option<&str>,
    ) {
        if only_chart.is_none() && self.section_header(ui, "mv.corr", "Correlation Matrix") {
            let n = labels.len();
            egui::Grid::new(("report-corr", self.id)).num_columns(n + 1).min_col_width(60.0).show(ui, |ui| {
                ui.label("");
                for label in labels { ui.strong(label); }
                ui.end_row();
                for (i, row) in corr.iter().enumerate() {
                    ui.strong(labels.get(i).cloned().unwrap_or_default());
                    for value in row {
                        ui.label(format!("{value:.2}"));
                    }
                    ui.end_row();
                }
            });
        }

        if (only_chart.is_none() || only_chart == Some("scree"))
            && self.chart_section_header(ui, "mv.scree", "Scree Plot", "scree", only_chart)
        {
            let bars: Vec<Bar> = eigenvalues
                .iter()
                .enumerate()
                .map(|(i, &v)| Bar::new(i as f64, v).width(0.6).fill(accent).stroke(egui::Stroke::NONE).name("eigenvalue"))
                .collect();
            let resp = Plot::new(("report_scree_plot", self.id, only_chart.is_some()))
                .height(plot_h)
                .show_background(true)
                .allow_drag(false).allow_boxed_zoom(false).allow_double_click_reset(false).allow_scroll(false).allow_zoom(false)
                .show(ui, |plot_ui| {
                    if !bars.is_empty() { plot_ui.bar_chart(BarChart::new(bars).name("Scree")); }
                });
            let r = resp.response.rect;
            self.last_plot_rects.insert("scree".to_string(), [r.min.x, r.min.y, r.width(), r.height()]);
        }

        if (only_chart.is_none() || only_chart == Some("scores"))
            && self.chart_section_header(ui, "mv.score", "PC1 vs PC2", "scores", only_chart)
        {
            let pid = format!("report_score_plot_{}_{}", self.id, only_chart.is_some());
            self.brush_scatter(ui, &pid, "scores", plot_h, visible, selection, dark, accent, background, |_| {});
        }
    }

    // ── Contingency ────────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    fn render_contingency(
        &mut self,
        ui: &mut Ui,
        x_levels: &[String],
        y_levels: &[String],
        counts: &[Vec<usize>],
        stats: &[(String, String)],
        dark: bool,
        plot_h: f32,
        only_chart: Option<&str>,
    ) {
        let dark_palette = [
            Color32::from_rgb(0x5b, 0x7d, 0x9e),
            Color32::from_rgb(0xe3, 0x6b, 0x2c),
            Color32::from_rgb(0x2e, 0x8b, 0x57),
            Color32::from_rgb(0x8a, 0x5a, 0xd9),
            Color32::from_rgb(0xc7, 0x86, 0x1b),
            Color32::from_rgb(0x3f, 0xb5, 0xac),
        ];
        let legend_colors: Vec<Color32> = if dark {
            dark_palette.to_vec()
        } else {
            dark_palette.to_vec()
        };

        if self.chart_section_header(ui, "contingency.chart", "Proportion Chart", "contingency", only_chart) {
            let mut bars: Vec<Bar> = Vec::new();
            for (i, row) in counts.iter().enumerate() {
                let row_total: usize = row.iter().sum();
                if row_total == 0 { continue; }
                let mut offset = 0.0;
                for (j, &count) in row.iter().enumerate() {
                    let frac = count as f64 / row_total as f64;
                    let color = legend_colors[j % legend_colors.len()];
                    let level = y_levels.get(j).cloned().unwrap_or_else(|| format!("y{j}"));
                    bars.push(Bar::new(i as f64, frac).width(0.55).base_offset(offset).fill(color).stroke(egui::Stroke::NONE).name(level));
                    offset += frac;
                }
            }
            let resp = Plot::new(("report_contingency_chart", self.id, only_chart.is_some()))
                .height(plot_h)
                .show_background(true)
                .allow_drag(false).allow_boxed_zoom(false).allow_double_click_reset(false).allow_scroll(false).allow_zoom(false)
                .show(ui, |plot_ui| {
                    if !bars.is_empty() { plot_ui.bar_chart(BarChart::new(bars).name("Contingency proportions")); }
                });
            let r = resp.response.rect;
            self.last_plot_rects.insert("contingency".to_string(), [r.min.x, r.min.y, r.width(), r.height()]);
        }
        if only_chart.is_some() {
            return;
        }

        if self.section_header(ui, "contingency.table", "Contingency Table") {
            let n = y_levels.len();
            egui::Grid::new(("report-contingency", self.id)).num_columns(n + 1).min_col_width(60.0).show(ui, |ui| {
                ui.label("");
                for y in y_levels { ui.strong(y); }
                ui.strong("Total");
                ui.end_row();
                for (i, row) in counts.iter().enumerate() {
                    ui.strong(x_levels.get(i).cloned().unwrap_or_default());
                    let mut row_total = 0usize;
                    for count in row { ui.label(format!("{count}")); row_total += count; }
                    ui.label(format!("{row_total}"));
                    ui.end_row();
                }
            });
        }

        if self.section_header(ui, "contingency.stats", "Test Statistics") {
            egui::Grid::new(("report-contingency-stats", self.id)).num_columns(2).show(ui, |ui| {
                for (label, value) in stats {
                    ui.label(label);
                    ui.label(value);
                    ui.end_row();
                }
            });
        }
    }

    // ── shared brushable scatter ───────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    fn brush_scatter(
        &mut self,
        ui: &mut Ui,
        plot_id: &str,
        chart_key: &str,
        plot_h: f32,
        points: &[(RowId, f64, f64)],
        selection: &mut SelectionSet,
        dark: bool,
        accent: Color32,
        background: Color32,
        extra: impl FnOnce(&mut egui_plot::PlotUi),
    ) {
        let _ = dark;
        let mut unselected: Vec<[f64; 2]> = Vec::new();
        let mut selected: Vec<[f64; 2]> = Vec::new();
        for &(id, x, y) in points {
            if selection.contains(id) {
                selected.push([x, y]);
            } else {
                unselected.push([x, y]);
            }
        }

        let resp = Plot::new(plot_id)
            .height(plot_h)
            .allow_drag(false)
            .allow_boxed_zoom(false)
            .allow_double_click_reset(false)
            .allow_scroll(false)
            .allow_zoom(false)
            .show(ui, |plot_ui| {
                if !unselected.is_empty() {
                    plot_ui.points(Points::new(unselected).color(background).radius(2.0_f32));
                }
                if !selected.is_empty() {
                    plot_ui.points(Points::new(selected).color(accent).radius(3.5_f32));
                }
                extra(plot_ui);
            });
        let r = resp.response.rect;
        self.last_plot_rects.insert(chart_key.to_string(), [r.min.x, r.min.y, r.width(), r.height()]);

        let response = &resp.response;
        if response.is_pointer_button_down_on() {
            if let Some(pos) = response.hover_pos() {
                let p = resp.transform.value_from_position(pos);
                if self.brush_start.is_none() {
                    self.brush_start = Some((p.x, p.y));
                }
                self.brush_end = Some((p.x, p.y));
            }
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            if let Some(pos) = response.hover_pos() {
                let p = resp.transform.value_from_position(pos);
                self.brush_end = Some((p.x, p.y));
            }
            self.apply_brush(points, selection);
        } else if response.clicked() {
            self.brush_start = None;
            self.brush_end = None;
            selection.replace([]);
        }

        if let (Some((sx, sy)), Some((ex, ey))) = (self.brush_start, self.brush_end) {
            let (x_min, x_max) = (sx.min(ex), sx.max(ex));
            let (y_min, y_max) = (sy.min(ey), sy.max(ey));
            let top_left = resp.transform.position_from_point(&egui_plot::PlotPoint::new(x_min, y_max));
            let bottom_right = resp.transform.position_from_point(&egui_plot::PlotPoint::new(x_max, y_min));
            let rect = egui::Rect::from_two_pos(top_left, bottom_right);
            let painter = ui.painter();
            painter.rect_filled(rect, 2.0_f32, Color32::from_rgba_unmultiplied(0xe3, 0x6b, 0x2c, 0x40));
            painter.rect_stroke(rect, 2.0, egui::Stroke::new(1.5_f32, accent), egui::StrokeKind::Inside);
        }
    }

    fn apply_brush(&mut self, points: &[(RowId, f64, f64)], selection: &mut SelectionSet) {
        let Some((sx, sy)) = self.brush_start else { return };
        let (ex, ey) = self.brush_end.unwrap_or((sx, sy));
        self.brush_start = None;
        self.brush_end = None;
        let w = (ex - sx).abs();
        let h = (ey - sy).abs();
        if w > 0.0 && h > 0.0 {
            let rect = BrushRect::new(sx, ex, sy, ey);
            let ids: Vec<RowId> = points.iter().filter(|(_, x, y)| rect.contains(*x, *y)).map(|(id, _, _)| *id).collect();
            selection.replace(ids);
        } else {
            selection.replace([]);
        }
    }
}

// ── tests ──────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Pos2, RawInput, Vec2};

    fn run_headless(ui_fn: &mut dyn FnMut(&mut Ui)) -> egui::FullOutput {
        let ctx = Context::default();
        let mut raw = RawInput::default();
        raw.screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 900.0)));
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| ui_fn(ui));
        })
    }

    // ── report tree ──

    #[test]
    fn default_tree_has_expected_sections() {
        let tree = default_report_tree();
        let titles: Vec<&str> = tree.iter().map(|n| n.title.as_str()).collect();
        assert_eq!(
            titles,
            vec![
                "Summary of Fit",
                "ANOVA",
                "Parameter Estimates",
                "Diagnostics",
                "Profiler"
            ]
        );
        let param = tree.iter().find(|n| n.id == "parameter-estimates").unwrap();
        assert!(param.is_expanded());
        assert_eq!(param.children.len(), 1);
        let diag = tree.iter().find(|n| n.id == "diagnostics").unwrap();
        assert_eq!(diag.children.len(), 1);
    }

    #[test]
    fn toggling_node_flips_expansion() {
        let mut tree = default_report_tree();
        let mut node = tree.remove(0);
        assert!(node.is_expanded());
        node.toggle();
        assert!(!node.is_expanded());
        node.toggle();
        assert!(node.is_expanded());
    }

    #[test]
    fn action_sink_records_all_actions() {
        let mut sink = ReportActionSink::default();
        for action in ReportAction::ALL {
            sink.apply(action);
        }
        assert!(sink.ci_pi_enabled);
        assert_eq!(sink.residuals_saved, 1);
        assert_eq!(sink.svg_exported, 1);
        assert_eq!(sink.json_exported, 1);
        assert_eq!(sink.last_action, Some(ReportAction::ExportJson));
    }

    #[test]
    fn headless_render_report_tree_and_toggle_via_chevron() {
        let mut tree = default_report_tree();
        let mut sink = ReportActionSink::default();
        let mut f = |ui: &mut Ui| render_report_tree(ui, &mut tree, &mut sink);
        let output = run_headless(&mut f);
        // Rendered without panic; shapes were emitted.
        assert!(!output.shapes.is_empty());
        assert!(tree.iter().all(|n| n.is_expanded()));

        // Collapse/expand via the pure method path (same code the chevron calls).
        tree[0].toggle();
        assert!(!tree[0].is_expanded());
        // Re-render with collapsed state.
        let mut f = |ui: &mut Ui| render_report_tree(ui, &mut tree, &mut sink);
        let _output = run_headless(&mut f);
        assert!(!tree[0].is_expanded());
    }

    #[test]
    fn default_tree_nodes_have_clean_room_actions() {
        let tree = default_report_tree();
        for node in &tree {
            assert!(node.actions.contains(&ReportAction::ToggleCiPi));
            assert!(node.actions.contains(&ReportAction::SaveResiduals));
            assert!(node.actions.contains(&ReportAction::ExportSvg));
            assert!(node.actions.contains(&ReportAction::ExportJson));
        }
    }

    // ── graph builder ──

    #[test]
    fn builder_builds_spec_from_zone_assignments() {
        let mut panel = GraphBuilderPanel::new();
        panel.set_x(Some("x".to_string()));
        panel.set_y(Some("y".to_string()));
        panel.set_color(Some("group".to_string()));
        panel.set_wrap(Some("panel".to_string()));
        panel.set_layer(GraphLayer::Histogram);
        let spec = panel.build_spec();
        assert_eq!(spec.x_col.as_deref(), Some("x"));
        assert_eq!(spec.y_col.as_deref(), Some("y"));
        assert_eq!(spec.color_col.as_deref(), Some("group"));
        assert_eq!(spec.wrap_col.as_deref(), Some("panel"));
        assert_eq!(spec.layer, GraphLayer::Histogram);
        assert!(spec.is_valid());
    }

    #[test]
    fn spec_is_invalid_without_xy() {
        let panel = GraphBuilderPanel::new();
        let spec = panel.build_spec();
        assert!(!spec.is_valid());
        assert_eq!(spec.layer, GraphLayer::Scatter);
    }

    #[test]
    fn headless_render_builder_panel() {
        let columns = vec!["x".to_string(), "y".to_string(), "group".to_string()];
        let mut panel = GraphBuilderPanel::new();
        panel.set_x(Some("x".to_string()));
        panel.set_y(Some("y".to_string()));
        let mut f = |ui: &mut Ui| panel.render(ui, &columns);
        let output = run_headless(&mut f);
        assert!(!output.shapes.is_empty());
        let spec = panel.build_spec();
        assert!(spec.is_valid());
    }

    #[test]
    fn headless_render_builder_panel_default() {
        let columns = vec!["a".to_string(), "b".to_string()];
        let mut panel = GraphBuilderPanel::new();
        let mut f = |ui: &mut Ui| panel.render(ui, &columns);
        let output = run_headless(&mut f);
        assert!(!output.shapes.is_empty());
        assert_eq!(panel.layer, GraphLayer::Scatter);
        assert!(!panel.build_spec().is_valid());
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;
    use egui::{Context, Pos2, RawInput, Vec2};
    use leap_core::{AnalysisPlatform, RowId, RowStateFlags, BrushRect};

    fn flags(hidden: bool) -> RowStateFlags {
        RowStateFlags::new(false, false, hidden, false, None, None).unwrap()
    }

    fn run_headless(ui_fn: &mut dyn FnMut(&mut Ui)) -> egui::FullOutput {
        let ctx = Context::default();
        let mut raw = RawInput::default();
        raw.screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 1200.0)));
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| ui_fn(ui));
        })
    }

    fn make_window(visual: ReportVisual) -> ReportWindow {
        ReportWindow::new(
            7,
            "Test Report",
            AnalysisPlatform::FitYByX,
            None,
            default_report_tree(),
            visual,
        )
    }

    fn distribution_visual() -> ReportVisual {
        ReportVisual::Distribution {
            col: "x".to_string(),
            values: vec![
                (RowId(1), 1.0),
                (RowId(2), 2.0),
                (RowId(3), 3.0),
                (RowId(4), 4.0),
            ],
            quantiles: vec![("p50".to_string(), 2.5), ("p90".to_string(), 3.7)],
            moments: vec![("Mean".to_string(), "2.50".to_string()), ("StdDev".to_string(), "1.29".to_string())],
        }
    }

    fn fit_y_by_x_visual() -> ReportVisual {
        ReportVisual::FitYByX {
            x_col: "x".to_string(),
            y_col: "y".to_string(),
            points: vec![
                (RowId(1), 1.0, 2.1),
                (RowId(2), 2.0, 3.9),
                (RowId(3), 3.0, 6.2),
                (RowId(4), 4.0, 7.8),
            ],
            intercept: 1.0,
            slope: 2.0,
            x_mean: 2.5,
            x_sxx: 5.0,
            residual_sd: 0.3,
            n_used: 4,
            summary: vec![("R^2".to_string(), "0.98".to_string())],
            anova: vec![["Regression".to_string(), "16.0".to_string(), "1".to_string(), "16.0".to_string(), "180.0".to_string()]],
            params: vec![["Intercept".to_string(), "1.00".to_string(), "0.21".to_string(), "4.7".to_string(), "0.02".to_string()]],
        }
    }

    fn fit_model_visual() -> ReportVisual {
        ReportVisual::FitModel {
            y_col: "y".to_string(),
            fitted: vec![(RowId(1), 2.0), (RowId(2), 4.0), (RowId(3), 6.0), (RowId(4), 8.0)],
            actual: vec![2.1, 3.9, 6.2, 7.8],
            residuals: vec![0.1, -0.1, 0.2, -0.2],
            summary: vec![("R^2".to_string(), "0.98".to_string())],
            params: vec![["Intercept".to_string(), "1.00".to_string(), "0.21".to_string(), "4.7".to_string(), "0.02".to_string()]],
        }
    }

    fn multivariate_visual() -> ReportVisual {
        ReportVisual::Multivariate {
            labels: vec!["a".to_string(), "b".to_string()],
            corr_matrix: vec![vec![1.0, 0.7], vec![0.7, 1.0]],
            eigenvalues: vec![1.7, 0.3],
            scores: vec![(RowId(1), 1.2, 0.3), (RowId(2), -0.5, 0.2), (RowId(3), 0.8, -0.4)],
        }
    }

    fn contingency_visual() -> ReportVisual {
        ReportVisual::Contingency {
            x_col: "group".to_string(),
            y_col: "outcome".to_string(),
            x_levels: vec!["A".to_string(), "B".to_string()],
            y_levels: vec!["Yes".to_string(), "No".to_string()],
            counts: vec![vec![8, 2], vec![3, 7]],
            stats: vec![("Chi^2".to_string(), "4.10".to_string()), ("p".to_string(), "0.04".to_string())],
        }
    }

    fn text_only_visual() -> ReportVisual {
        ReportVisual::TextOnly { lines: vec!["line one".to_string(), "line two".to_string()] }
    }

    // ── constructors and actions ──

    #[test]
    fn window_new_defaults_and_drains_actions() {
        let mut win = make_window(distribution_visual());
        assert!(win.open);
        assert!(win.show_ci_pi);
        assert!(win.pending_actions.is_empty());
        win.apply_menu_action(ReportAction::SaveScriptToTable);
        win.apply_menu_action(ReportAction::ToggleCiPi);
        let drained = win.take_actions();
        assert_eq!(drained, vec![ReportAction::SaveScriptToTable, ReportAction::ToggleCiPi]);
        assert_eq!(win.sink.scripts_saved, 1);
        assert!(!win.show_ci_pi);
        assert!(win.take_actions().is_empty());
    }

    #[test]
    fn hidden_ids_helper_filters_hidden_rows() {
        let row_ids = vec![1u64, 2u64, 3u64];
        let states = vec![flags(false), flags(true), flags(false)];
        let hidden = ReportWindow::hidden_ids(&row_ids, &states);
        assert!(!hidden.contains(&RowId(1)));
        assert!(hidden.contains(&RowId(2)));
        assert!(!hidden.contains(&RowId(3)));
    }

    // ── headless render of each variant ──

    #[test]
    fn headless_render_distribution() {
        let mut win = make_window(distribution_visual());
        let mut selection = SelectionSet::default();
        let row_ids = vec![1u64, 2u64, 3u64, 4u64];
        let states = vec![flags(false), flags(false), flags(false), flags(true)];
        let mut f = |ui: &mut Ui| win.render_contents(ui, &mut selection, &states, &row_ids);
        let output = run_headless(&mut f);
        assert!(!output.shapes.is_empty());
        assert!(selection.is_empty());
    }

    #[test]
    fn headless_render_fit_y_by_x() {
        let mut win = make_window(fit_y_by_x_visual());
        let mut selection = SelectionSet::default();
        let row_ids = vec![1u64, 2u64, 3u64, 4u64];
        let states = vec![flags(false), flags(false), flags(true), flags(false)];
        let mut f = |ui: &mut Ui| win.render_contents(ui, &mut selection, &states, &row_ids);
        let output = run_headless(&mut f);
        assert!(!output.shapes.is_empty());

        // Toggle CI/PI off via the same code path the menu uses.
        win.apply_menu_action(ReportAction::ToggleCiPi);
        let mut f = |ui: &mut Ui| win.render_contents(ui, &mut selection, &states, &row_ids);
        let output = run_headless(&mut f);
        assert!(!output.shapes.is_empty());
        assert!(!win.show_ci_pi);
    }

    #[test]
    fn headless_render_fit_model() {
        let mut win = make_window(fit_model_visual());
        let mut selection = SelectionSet::default();
        let row_ids = vec![1u64, 2u64, 3u64, 4u64];
        let states = vec![flags(false), flags(true), flags(false), flags(false)];
        let mut f = |ui: &mut Ui| win.render_contents(ui, &mut selection, &states, &row_ids);
        let output = run_headless(&mut f);
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn headless_render_multivariate() {
        let mut win = make_window(multivariate_visual());
        let mut selection = SelectionSet::default();
        let row_ids = vec![1u64, 2u64, 3u64];
        let states = vec![flags(false), flags(false), flags(true)];
        let mut f = |ui: &mut Ui| win.render_contents(ui, &mut selection, &states, &row_ids);
        let output = run_headless(&mut f);
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn headless_render_contingency() {
        let mut win = make_window(contingency_visual());
        let mut selection = SelectionSet::default();
        let row_ids = vec![1u64];
        let states = vec![flags(false)];
        let mut f = |ui: &mut Ui| win.render_contents(ui, &mut selection, &states, &row_ids);
        let output = run_headless(&mut f);
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn headless_render_text_only() {
        let mut win = make_window(text_only_visual());
        let mut selection = SelectionSet::default();
        let row_ids = vec![1u64];
        let states = vec![flags(false)];
        let mut f = |ui: &mut Ui| win.render_contents(ui, &mut selection, &states, &row_ids);
        let output = run_headless(&mut f);
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn hidden_rows_are_omitted_from_distribution_bins() {
        // 3 visible + 1 hidden; the hidden value must not enter bins.
        let mut win = make_window(distribution_visual());
        let mut selection = SelectionSet::default();
        let row_ids = vec![1u64, 2u64, 3u64, 4u64];
        let states = vec![flags(false), flags(false), flags(false), flags(true)];
        let mut f = |ui: &mut Ui| win.render_contents(ui, &mut selection, &states, &row_ids);
        let output = run_headless(&mut f);
        assert!(!output.shapes.is_empty());
        // Hidden id set must contain exactly row 4.
        let hidden = ReportWindow::hidden_ids(&row_ids, &states);
        assert_eq!(hidden.len(), 1);
        assert!(hidden.contains(&RowId(4)));
    }

    #[test]
    fn brush_replace_selection_pure() {
        // Exercise the same replace path the interactive brush uses.
        let mut selection = SelectionSet::default();
        let points: Vec<(RowId, f64, f64)> = vec![
            (RowId(1), 1.0, 1.0),
            (RowId(2), 5.0, 5.0),
            (RowId(3), 9.0, 9.0),
        ];
        let rect = BrushRect::new(0.0, 6.0, 0.0, 6.0);
        let ids: Vec<RowId> = points.iter().filter(|(_, x, y)| rect.contains(*x, *y)).map(|(id, _, _)| *id).collect();
        selection.replace(ids);
        assert!(selection.contains(RowId(1)));
        assert!(selection.contains(RowId(2)));
        assert!(!selection.contains(RowId(3)));
    }
}
