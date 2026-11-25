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

use egui::{RichText, Sense, Ui};
use serde::{Deserialize, Serialize};

/// Section-scoped actions exposed by the per-section action menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReportAction {
    ToggleCiPi,
    SaveResiduals,
    ExportSvg,
    ExportJson,
}

impl ReportAction {
    pub fn label(self) -> &'static str {
        match self {
            ReportAction::ToggleCiPi => "Toggle CI/PI",
            ReportAction::SaveResiduals => "Save Residuals",
            ReportAction::ExportSvg => "Export SVG",
            ReportAction::ExportJson => "Export JSON",
        }
    }

    pub const ALL: [ReportAction; 4] = [
        ReportAction::ToggleCiPi,
        ReportAction::SaveResiduals,
        ReportAction::ExportSvg,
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
    pub svg_exported: usize,
    pub json_exported: usize,
    pub last_action: Option<ReportAction>,
}

impl ReportActionSink {
    pub fn apply(&mut self, action: ReportAction) {
        self.last_action = Some(action);
        match action {
            ReportAction::ToggleCiPi => self.ci_pi_enabled = !self.ci_pi_enabled,
            ReportAction::SaveResiduals => self.residuals_saved += 1,
            ReportAction::ExportSvg => self.svg_exported += 1,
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
