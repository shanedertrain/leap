//! G5 Engineering Beta headless integration tests.
//!
//! Covers:
//! - DOE / Quality / Reliability panels render headlessly,
//! - top-menu dispatch opens the right engineering tab with the right sub-view,
//! - harness `open_engineering_tab` scenario step parses and drives the app,
//! - HiDPI stability while engineering drawers are mounted.

use std::path::Path;

use egui::Context;
use leap_app::{EngineeringTab, LeapApp, MenuAction};

fn tempdir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn sample_app() -> LeapApp {
    let dir = tempdir();
    let path = dir.path().join("data.csv");
    std::fs::write(&path, "x,y\n1.0,2.0\n2.0,4.0\n3.0,6.0\n4.0,8.5\n").unwrap();
    let mut app = LeapApp::new();
    app.import_file(&path).expect("import CSV");
    app
}

fn render_once(app: &mut LeapApp) -> egui::FullOutput {
    let ctx = Context::default();
    let mut raw = egui::RawInput::default();
    raw.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 900.0)));
    ctx.run(raw, |ctx| {
        app.render(ctx);
    })
}

// ── panels render headlessly ─────────────────────────────────────────────

#[test]
fn doe_panel_renders_headlessly() {
    let mut app = sample_app();
    app.open_engineering_tab("doe");
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Doe));
    let output = render_once(&mut app);
    assert!(!output.shapes.is_empty());
}

#[test]
fn quality_panel_renders_and_serves_live_column() {
    let mut app = sample_app();
    app.open_engineering_tab("quality");
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Quality));
    // First numeric column ("x") is wired into the SPC values.
    assert_eq!(app.quality_panel().spc_values, vec![1.0, 2.0, 3.0, 4.0]);
    let output = render_once(&mut app);
    assert!(!output.shapes.is_empty());
}

#[test]
fn reliability_panel_renders_headlessly() {
    let mut app = sample_app();
    app.open_engineering_tab("reliability");
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Reliability));
    let output = render_once(&mut app);
    assert!(!output.shapes.is_empty());
}

// ── menu dispatch ────────────────────────────────────────────────────────

#[test]
fn menu_dispatch_opens_engineering_tabs() {
    let mut app = sample_app();

    app.dispatch_menu_action(MenuAction::DoeClassicalFactorial);
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Doe));
    assert_eq!(
        app.doe_panel().kind,
        leap_app::doe_panel::DesignKind::FullFactorial
    );

    app.dispatch_menu_action(MenuAction::DoeResponseSurface);
    assert_eq!(
        app.doe_panel().kind,
        leap_app::doe_panel::DesignKind::CentralComposite
    );

    app.dispatch_menu_action(MenuAction::DoeOptimalDesign);
    assert_eq!(app.doe_panel().kind, leap_app::doe_panel::DesignKind::DOptimal);

    app.dispatch_menu_action(MenuAction::DoeDesirabilityProfiler);
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Doe));

    app.dispatch_menu_action(MenuAction::QualitySpcControlChart);
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Quality));
    assert_eq!(app.quality_panel().tab, leap_app::quality_panel::QualityTab::Spc);

    app.dispatch_menu_action(MenuAction::QualityProcessCapability);
    assert_eq!(app.quality_panel().tab, leap_app::quality_panel::QualityTab::Capability);

    app.dispatch_menu_action(MenuAction::QualityGageRr);
    assert_eq!(app.quality_panel().tab, leap_app::quality_panel::QualityTab::GageRr);

    app.dispatch_menu_action(MenuAction::ReliabilityKaplanMeier);
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Reliability));
    assert_eq!(
        app.reliability_panel().view,
        leap_app::reliability_panel::ReliabilityView::KmLogRank
    );

    app.dispatch_menu_action(MenuAction::ReliabilityLifeTest);
    assert_eq!(
        app.reliability_panel().view,
        leap_app::reliability_panel::ReliabilityView::LifeTest
    );

    app.dispatch_menu_action(MenuAction::ReliabilityCoxAlt);
    assert_eq!(
        app.reliability_panel().view,
        leap_app::reliability_panel::ReliabilityView::CoxAlt
    );

    // "none" closes the drawer.
    app.open_engineering_tab("none");
    assert_eq!(app.engineering_tab(), None);
}

// ── harness scenario step ────────────────────────────────────────────────

#[test]
fn harness_open_engineering_tab_step_parses_and_drives_app() {
    let dir = tempdir();
    let path = dir.path().join("scenario.json");
    std::fs::write(
        &path,
        r#"{
            "name": "g5",
            "steps": [
                {"action": "load_demo"},
                {"action": "open_engineering_tab", "tab": "doe"},
                {"action": "open_engineering_tab", "tab": "quality"},
                {"action": "open_engineering_tab", "tab": "reliability"},
                {"action": "open_engineering_tab", "tab": "none"},
                {"action": "quit"}
            ]
        }"#,
    )
    .unwrap();

    let scenario = leap_app::harness::HarnessApp::load_scenario(Path::new(&path)).unwrap();
    assert_eq!(scenario.name, "g5");
    assert_eq!(scenario.steps.len(), 6);

    // The same step executions drive the app directly.
    let mut app = sample_app();
    app.open_engineering_tab("doe");
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Doe));
    app.open_engineering_tab("quality");
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Quality));
    app.open_engineering_tab("reliability");
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Reliability));
    app.open_engineering_tab("none");
    assert_eq!(app.engineering_tab(), None);
}

// ── HiDPI stability headlessly ───────────────────────────────────────────

#[test]
fn hidpi_stable_with_engineering_drawers_mounted() {
    let mut app = sample_app();
    app.open_engineering_tab("doe");
    let ctx = Context::default();
    let mut raw = egui::RawInput::default();
    raw.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1440.0, 900.0)));
    raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(2.0);
    let mut zooms = Vec::new();
    let mut ppps = Vec::new();
    for _ in 0..8 {
        let _ = ctx.run(raw.clone(), |ctx| app.render(ctx));
        zooms.push(ctx.zoom_factor());
        ppps.push(ctx.pixels_per_point());
    }
    for i in 1..ppps.len() {
        assert!((ppps[i] - 2.0).abs() < 1e-4, "frame {i} ppp={}", ppps[i]);
        assert!((zooms[i] - 1.0).abs() < 1e-4, "frame {i} zoom={}", zooms[i]);
    }

    app.open_engineering_tab("quality");
    for _ in 0..8 {
        let _ = ctx.run(raw.clone(), |ctx| app.render(ctx));
    }
    assert!((ctx.pixels_per_point() - 2.0).abs() < 1e-4);
    assert!((ctx.zoom_factor() - 1.0).abs() < 1e-4);
}
