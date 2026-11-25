//! G4 Alpha headless integration tests.
//!
//! Covers the ADR-0006 workspace wiring in `LeapApp`:
//! - workspace profile switch (ClassicWorkbench <-> ModernDocked),
//! - 3-pane sidebar row-state independence,
//! - role-based analysis launch -> collapsible report tree,
//! - formula column creation,
//! - Graph Builder SVG export (headless).

use std::path::{Path, PathBuf};

use egui::Context;
use leap_app::{LeapApp, WorkspaceProfile};
use leap_core::AnalysisPlatform;

fn tempdir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn write_csv(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn sample_csv_text() -> String {
    let mut text = String::from("x,y,group\n");
    for i in 0..12u32 {
        let x = 2.0 * i as f64 + 1.0;
        let y = 2.0 * x + 0.5;
        let group = if i % 2 == 0 { "even" } else { "odd" };
        text.push_str(&format!("{x:.1},{y:.1},{group}\n"));
    }
    text
}

fn sample_app(dir: &Path) -> LeapApp {
    let path = write_csv(dir, "sample.csv", &sample_csv_text());
    let mut app = LeapApp::new();
    app.import_file(&path).expect("import CSV");
    app
}

// ── workspace profile switch ────────────────────────────────────────────────

#[test]
fn workspace_profile_switch_round_trips() {
    let dir = tempdir();
    let mut app = sample_app(dir.path());

    assert_eq!(app.workspace().profile, WorkspaceProfile::ClassicWorkbench);

    app.toggle_profile();
    assert_eq!(app.workspace().profile, WorkspaceProfile::ModernDocked);
    app.toggle_profile();
    assert_eq!(app.workspace().profile, WorkspaceProfile::ClassicWorkbench);

    app.set_profile(WorkspaceProfile::ModernDocked);
    assert_eq!(app.workspace().profile, WorkspaceProfile::ModernDocked);
    app.set_profile(WorkspaceProfile::ClassicWorkbench);
    assert_eq!(app.workspace().profile, WorkspaceProfile::ClassicWorkbench);

    // Render headlessly in both profiles without panicking.
    let ctx = Context::default();
    let _ = ctx.run(egui::RawInput::default(), |ctx| app.render(ctx));
    app.set_profile(WorkspaceProfile::ModernDocked);
    let _ = ctx.run(egui::RawInput::default(), |ctx| app.render(ctx));
}

// ── 3-pane sidebar row-state independence ───────────────────────────────────

#[test]
fn sidebar_row_state_counts_are_independent() {
    let dir = tempdir();
    let mut app = sample_app(dir.path());
    assert_eq!(app.sidebar().counts().total, 12);

    // Select some rows via the sidebar flags directly (row state lives in the
    // sidebar, independent of the G3 selection set).
    let mut flags = app.sidebar().flags().to_vec();
    flags[0] = leap_core::RowStateFlags::new(true, false, false, false, None, None).unwrap();
    flags[1] = leap_core::RowStateFlags::new(true, false, false, false, None, None).unwrap();
    flags[2] = leap_core::RowStateFlags::new(false, true, false, false, None, None).unwrap();
    flags[3] = leap_core::RowStateFlags::new(false, false, true, true, None, None).unwrap();
    app.set_sidebar_flags(flags);

    let counts = app.sidebar().counts();
    assert_eq!(counts.selected, 2);
    assert_eq!(counts.excluded, 1);
    assert_eq!(counts.hidden, 1);
    assert_eq!(counts.labeled, 1);

    // Independence: selected and excluded rows are disjoint; toggling the
    // excluded flag never implies the excluded flag implies a selection.
    for f in app.sidebar().flags() {
        if f.is_selected() {
            assert!(!f.is_excluded(), "selected rows can never be excluded");
        }
    }
}

// ── role-based launch -> report tree ────────────────────────────────────────

#[test]
fn launch_distribution_populates_report_tree() {
    let dir = tempdir();
    let mut app = sample_app(dir.path());
    let mut dialog = leap_app::AnalysisLaunchDialog::new(AnalysisPlatform::Distribution);
    dialog.assign_column(leap_core::AnalysisRole::YResponse, "y");
    assert!(dialog.is_valid());
    app.set_launch_dialog(dialog);
    let outcome = app.launch_analysis().unwrap();
    assert_eq!(outcome.platform, AnalysisPlatform::Distribution);
    assert!(outcome.title.contains("Distribution"), "{outcome:?}");
    assert!(outcome.summary_lines.iter().any(|l| l.starts_with("n =")), "{outcome:?}");
    // Report tree populated and collapsible.
    assert_eq!(app.report_tree().len(), 1);
    let root = &app.report_tree()[0];
    assert!(root.is_expanded());
    assert_eq!(root.children.len(), outcome.summary_lines.len());
}

#[test]
fn launch_ols_via_fit_y_by_x_populates_report_tree() {
    let dir = tempdir();
    let mut app = sample_app(dir.path());
    let mut dialog = leap_app::AnalysisLaunchDialog::new(AnalysisPlatform::FitYByX);
    dialog.assign_column(leap_core::AnalysisRole::YResponse, "y");
    dialog.assign_column(leap_core::AnalysisRole::XFactor, "x");
    assert!(dialog.is_valid());
    app.set_launch_dialog(dialog);
    let outcome = app.launch_analysis().unwrap();
    assert!(outcome.title.contains("Fit Y by X"), "{outcome:?}");
    assert!(outcome.summary_lines.iter().any(|l| l.contains("R²")), "{outcome:?}");
    // Collapsible tree: root + one child section per summary line.
    assert_eq!(app.report_tree().len(), 1);
    assert!(!app.report_tree()[0].children.is_empty());
}

#[test]
fn launch_rejects_invalid_dialog() {
    let dir = tempdir();
    let mut app = sample_app(dir.path());
    // No assignments: dialog is invalid, launch must fail.
    let result = app.launch_analysis();
    assert!(result.is_err(), "invalid dialog must not launch");
}

// ── formula column creation ─────────────────────────────────────────────────

#[test]
fn formula_column_creation_computes_from_data_columns() {
    let dir = tempdir();
    let mut app = sample_app(dir.path());
    app.add_formula_column("double_y", "y * 2").unwrap();
    assert!(app.columns().iter().any(|c| c.name == "double_y"));
    assert_eq!(app.formula_columns().len(), 1);
    assert_eq!(app.formula_columns()[0].0, "double_y");

    let idx = app.columns().iter().position(|c| c.name == "double_y").unwrap();
    let first = match &app.rows()[0][idx] {
        leap_core::CellValue::Float(v) => *v,
        other => panic!("expected float, got {other:?}"),
    };
    // y row 0 = 2 * 1.0 + 0.5 = 2.5 → double = 5.0
    assert!((first - 5.0).abs() < 1e-9, "double_y row 0 = {first}");

    // Error paths.
    assert!(app.add_formula_column("double_y", "y * 2").is_err(), "duplicate name rejected");
    assert!(app.add_formula_column("bad", "nope + 1").is_err(), "unknown column rejected");
}

// ── Graph Builder SVG export (headless) ─────────────────────────────────────

#[test]
fn graph_builder_svg_export_renders() {
    let dir = tempdir();
    let mut app = sample_app(dir.path());
    app.graph_builder_mut().set_x(Some("x".to_string()));
    app.graph_builder_mut().set_y(Some("y".to_string()));

    let path = dir.path().join("graph.svg");
    app.export_graph_svg(&path).unwrap();
    let svg = std::fs::read_to_string(&path).unwrap();
    assert!(svg.contains("<svg"), "graph SVG must render: {svg:?}");

    // Invalid: missing X/Y → error, no panic.
    let app2 = sample_app(dir.path());
    let empty = dir.path().join("empty.svg");
    assert!(app2.export_graph_svg(&empty).is_err(), "spec without X/Y must error");
}

// ── report rendering doesn't panic headlessly ───────────────────────────────

#[test]
fn render_classic_profile_with_populated_report_tree_does_not_panic() {
    let dir = tempdir();
    let mut app = sample_app(dir.path());
    let mut dialog = leap_app::AnalysisLaunchDialog::new(AnalysisPlatform::Distribution);
    dialog.assign_column(leap_core::AnalysisRole::YResponse, "y");
    app.set_launch_dialog(dialog);
    app.launch_analysis().unwrap();
    let ctx = Context::default();
    let _ = ctx.run(egui::RawInput::default(), |ctx| app.render(ctx));
    // The report tree was rendered with all sections visible.
    assert!(!app.report_tree().is_empty());
}
