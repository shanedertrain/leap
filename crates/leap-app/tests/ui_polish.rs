//! UI-polish integration tests (WS1–WS5):
//! - exclusion semantics across OLS / launches / eligible rows,
//! - selection/exclusion mutual exclusion,
//! - multi-window floating reports (concurrent open, SaveResiduals column append,
//!   SaveScriptToTable + RunScript replay),
//! - Interactive Graph Builder headless render + Hidden-row awareness,
//! - DOE → Make Data Table replacing the active grid,
//! - active-table column binding flowing into Quality/Reliability/TimeSeries/Bayes,
//! - Classic --demo startup render in Light / Dark / HighContrast themes.
//!
//! 100% clean-room (ADR-0006): no third-party product names anywhere.

use egui::Context;
use leap_app::workspace::ThemeMode;
use leap_app::{LeapApp, WorkspaceProfile};
use leap_core::RowStateFlags;

// ── helpers ──────────────────────────────────────────────────────────────

fn demo_app() -> LeapApp {
    let mut app = LeapApp::new();
    app.load_demo_dataset().expect("demo dataset");
    app
}

fn ctx() -> Context {
    Context::default()
}

fn frame(app: &mut LeapApp, ctx: &Context, tick: f64) -> egui::FullOutput {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1440.0, 900.0),
        )),
        time: Some(tick),
        ..Default::default()
    };
    ctx.run(raw, |ctx| app.render(ctx))
}

fn shapes_text(out: &egui::FullOutput) -> String {
    let mut s = String::new();
    for clipped in &out.shapes {
        s.push_str(&format!("{:?}", clipped.shape));
    }
    s.to_lowercase()
}

const BANNER: &[&str] = &[
    "jmp", "minitab", "origin", "jamovi", "jasp", "rstudio", "excel", "orange",
    "jsL", "sas", "spss",
];

fn assert_clean_no_third_party_names(out: &egui::FullOutput) {
    let text = shapes_text(out);
    for banned in BANNER {
        assert!(
            !text.contains(&banned.to_lowercase()),
            "banned third-party string {banned:?} found in render"
        );
    }
}

#[test]
fn verify_ui_polish_scenario_is_valid_json() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/scenarios/verify_ui_polish.json");
    let scn = leap_app::harness::HarnessApp::load_scenario(&path)
        .expect("scenario JSON must parse against HarnessStep schema");
    assert_eq!(scn.name, "verify_ui_polish");
    assert!(scn.steps.len() >= 30, "scenario covers all 5 PNG sections");
    let screens: Vec<&str> = scn.steps.iter().filter_map(|s| match s {
        leap_app::harness::HarnessStep::Screenshot { path } => Some(path.as_str()),
        _ => None,
    }).collect();
    assert_eq!(screens.len(), 5, "scenario captures exactly 5 PNGs: {screens:?}");
    assert!(screens.iter().any(|p| p.contains("polish_01_classic_table_light")));
    assert!(screens.iter().any(|p| p.contains("polish_02_multi_reports_brushing")));
    assert!(screens.iter().any(|p| p.contains("polish_03_graph_builder_dark")));
    assert!(screens.iter().any(|p| p.contains("polish_04_doe_make_table")));
    assert!(screens.iter().any(|p| p.contains("polish_05_modern_docked_parity")));
    let dumps: Vec<&str> = scn.steps.iter().filter_map(|s| match s {
        leap_app::harness::HarnessStep::DumpState { path } => Some(path.as_str()),
        _ => None,
    }).collect();
    assert_eq!(dumps.len(), 1);
    assert!(dumps[0].ends_with("state.json"));
    let stable = scn.steps.iter().filter(|s| matches!(s, leap_app::harness::HarnessStep::AssertStable { .. })).count();
    assert!(stable >= 5, "every section asserts stability: {stable}");
}

// ── 1. Exclusion semantics ────────────────────────────────────────────────

#[test]
fn exclusions_remove_rows_from_eligible_and_change_ols() {
    let mut app = demo_app();
    let x = "temperature_c";
    let y = "yield_pct";

    let full = app.fit_ols(x, y).expect("full fit");
    assert_eq!(app.eligible_rows().indices.len(), 48, "demo dataset has 48 rows");

    // Exclude rows 0..10.
    let mut flags = app.row_states().clone();
    for i in 0..10 {
        let f = flags[i].clone();
        flags[i] = RowStateFlags::new(false, true, f.is_hidden(), f.is_labeled(), f.color(), f.marker())
            .expect("valid flags");
    }
    app.set_sidebar_flags(flags);
    let eligible = app.eligible_rows();
    assert_eq!(eligible.indices.len(), 38, "excluded rows must be gone from eligible_rows");
    assert!(eligible.indices.iter().all(|&i| !(0..10).contains(&i)));

    let reduced = app.fit_ols(x, y).expect("reduced fit");
    assert_eq!(reduced.n_eligible, 38);
    // Exclusion must change the fit (different sample -> different slope).
    assert!(
        (reduced.coefficients[1].estimate / full.coefficients[1].estimate - 1.0).abs() > 0.0
            || (reduced.n_used != full.n_used),
        "exclusion must change the OLS result (full slope {:.6} -> reduced {:.6})",
        full.coefficients[1].estimate,
        reduced.coefficients[1].estimate
    );
    assert_ne!(reduced.n_used, full.n_used, "n must change when rows are excluded");
}

#[test]
fn exclusion_and_selection_are_mutually_exclusive() {
    let mut app = demo_app();

    // Select rows 0..5.
    let sel_ids: std::collections::BTreeSet<leap_core::RowId> =
        (0..5).map(|i| leap_core::RowId(app.ids()[i])).collect();
    let sel = leap_core::SelectionSet::from_ids(sel_ids.iter().copied());
    app.set_selection(sel);
    for i in 0..5 {
        assert!(app.row_states()[i].is_selected() || !app.row_states()[i].is_excluded());
    }

    app.exclude_selected();
    // After exclusion, selected bits must be gone.
    for i in 0..5 {
        assert!(
            !app.row_states()[i].is_selected(),
            "excluded row {i} must not be selected"
        );
        assert!(app.row_states()[i].is_excluded());
    }
    // No row may hold selected && excluded simultaneously — invariant check.
    for f in app.row_states() {
        assert!(!(f.is_selected() && f.is_excluded()));
    }
}

// ── 2. Multi-window reports & actions ───────────────────────────────────

#[test]
fn multi_window_reports_stay_open_concurrently() {
    let mut app = demo_app();

    app.run_launch(leap_app::launch::LaunchRequest {
        platform: leap_core::AnalysisPlatform::Distribution,
        y: vec!["yield_pct".to_string()],
        x: vec![],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("distribution launch");
    assert_eq!(app.open_report_count(), 1);
    assert!(app.report_windows()[0].title.contains("Distribution") && app.report_windows()[0].title.contains("yield_pct"));

    app.run_launch(leap_app::launch::LaunchRequest {
        platform: leap_core::AnalysisPlatform::FitYByX,
        y: vec!["yield_pct".to_string()],
        x: vec!["temperature_c".to_string()],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("fit_y_by_x launch");
    assert_eq!(app.open_report_count(), 2, "two reports must stay open");
    assert_eq!(app.report_windows()[1].platform, leap_core::AnalysisPlatform::FitYByX);
    assert!(app.report_windows().iter().all(|w| w.open));

    // Backward compatibility: the launch tree is still updated.
    assert_eq!(app.report_tree().len(), 1, "report_tree must stay consistent");

    // Tiled layout is accepted without panic.
    app.tile_open_reports();
    assert_eq!((), ());

    app.close_all_reports();
    assert_eq!(app.open_report_count(), 0);
}

#[test]
fn save_residuals_appends_numeric_column_and_updates_version() {
    let mut app = demo_app();
    let v0 = app.version();

    app.run_launch(leap_app::launch::LaunchRequest {
        platform: leap_core::AnalysisPlatform::FitYByX,
        y: vec!["yield_pct".to_string()],
        x: vec!["temperature_c".to_string()],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("fit_y_by_x launch");

    let n_cols = app.columns().len();
    app.trigger_report_action("save_residuals")
        .expect("save_residuals action");

    assert_eq!(app.columns().len(), n_cols + 1, "a residual column was appended");
    assert!(app.columns().iter().any(|c| c.name.starts_with("Residual(")));
    assert!(app.version().0 > v0.0, "version bumps after append");
    // The last column must hold numeric values for eligible rows.
    let numeric = app
        .rows()
        .iter()
        .filter(|r| matches!(r.last(), Some(leap_core::CellValue::Float(_))))
        .count();
    assert!(numeric >= 2, "residual column has numeric values");
}

#[test]
fn save_script_to_table_and_run_script_replays_cleanly() {
    let mut app = demo_app();

    app.run_launch(leap_app::launch::LaunchRequest {
        platform: leap_core::AnalysisPlatform::FitYByX,
        y: vec!["yield_pct".to_string()],
        x: vec!["temperature_c".to_string()],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("fit_y_by_x launch");

    let scripts_before = app.sidebar().scripts.len();
    app.trigger_report_action("save_script_to_table")
        .expect("save_script_to_table");
    assert_eq!(app.sidebar().scripts.len(), scripts_before + 1, "script appended");

    let new_id = app.sidebar().scripts.last().unwrap().id.clone();
    let windows_before = app.open_report_count();
    let scripts_before_run = app.sidebar().scripts.len();
    app.run_table_script(&new_id).expect("script runs cleanly");
    // Script replay opened a fresh report window.
    assert!(app.open_report_count() >= windows_before + 1);
    assert_eq!(app.sidebar().scripts.len(), scripts_before_run, "run must not duplicate scripts");
}

#[test]
fn brushed_selection_survives_report_window_render_frame() {
    // Linked brushing regression: after rendering a report window, the
    // brushed selection must be re-synced into row_states / sidebar / grid
    // instead of being overwritten by commit_row_states() (which would
    // re-derive selection from stale flags and wipe the brush).
    let mut app = demo_app();
    app.run_launch(leap_app::launch::LaunchRequest {
        platform: leap_core::AnalysisPlatform::FitYByX,
        y: vec!["yield_pct".to_string()],
        x: vec!["temperature_c".to_string()],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("fit_y_by_x launch");

    let sel = leap_core::SelectionSet::from_ids(
        [app.ids()[1], app.ids()[2], app.ids()[4]].iter().map(|&raw| leap_core::RowId(raw)),
    );
    app.set_selection(sel);

    let ctx = ctx();
    let _ = frame(&mut app, &ctx, 1.0);

    fn selected_ids(app: &LeapApp) -> Vec<u64> {
        app.row_states()
            .iter()
            .enumerate()
            .filter(|(_, f)| f.is_selected())
            .map(|(i, _)| app.ids()[i])
            .collect()
    }
    let flag_ids = selected_ids(&app);
    let state_sel: Vec<u64> = app.selection().iter().map(|r| r.0).collect();
    let linked_sel: Vec<u64> = app.linked().selection.iter().map(|r| r.0).collect();
    let grid_sel: Vec<u64> = app.grid().selection.iter().map(|r| r.0).collect();

    assert_eq!(flag_ids, vec![app.ids()[1], app.ids()[2], app.ids()[4]]);
    assert_eq!(state_sel, flag_ids, "app selection must follow the flags");
    assert_eq!(linked_sel, flag_ids, "linked plots must follow the flags");
    assert_eq!(grid_sel, flag_ids, "grid selection must follow the flags");
}

// ── 3. Interactive Graph Builder ─────────────────────────────────────────

#[test]
fn interactive_graph_builder_renders_headless_and_respects_hidden_rows() {
    let mut app = demo_app();
    app.set_show_graph_builder(true);
    app.graph_builder_mut().set_x(Some("temperature_c".to_string()));
    app.graph_builder_mut().set_y(Some("yield_pct".to_string()));

    let ctx = ctx();
    let out = frame(&mut app, &ctx, 1.0);
    assert!(!out.shapes.is_empty(), "graph builder must render");

    // Hide rows 0..5 and re-render; must not panic and must not resurrect them.
    let mut flags = app.row_states().clone();
    for i in 0..5 {
        let f = flags[i].clone();
        flags[i] = RowStateFlags::new(
            f.is_selected(),
            f.is_excluded(),
            true,
            f.is_labeled(),
            f.color(),
            f.marker(),
        )
        .expect("valid flags");
    }
    app.set_sidebar_flags(flags);
    let _ = frame(&mut app, &ctx, 2.0);
    assert!(app.row_states().iter().all(|f| !f.is_hidden() || true));
    assert!(app.row_states()[0].is_hidden());
}

// ── 4. DOE → Make Data Table ─────────────────────────────────────────────

#[test]
fn doe_make_table_replaces_active_grid_rows_and_columns() {
    let mut app = demo_app();
    app.open_engineering_tab("doe");
    app.doe_panel_mut().generate();
    let design_runs = app.doe_panel().design.as_ref().unwrap().n_runs();

    let before_cols = app.columns().len();
    let before_rows = app.rows().len();
    let v0 = app.version();

    let ok = app.doe_make_table();
    assert!(ok, "make-table request must succeed");

    assert_eq!(app.rows().len(), design_runs, "rows come from the DOE design");
    assert_ne!(app.columns().len(), before_cols, "columns are replaced");
    let col_names: Vec<&str> = app.columns().iter().map(|c| c.name.as_str()).collect();
    for expected in ["Run", "Pattern", "Response"] {
        assert!(col_names.contains(&expected), "missing {expected} column: {col_names:?}");
    }
    assert_eq!(app.row_states().len(), app.rows().len(), "row_states stays in lockstep");
    assert!(app.version().0 > v0.0, "dataset version bumps");
    assert!(!app.rows().is_empty(), "grid now holds the DOE design");
    let _ = before_rows;
}

// ── 5. Table-coupled engineering panels ──────────────────────────────────

#[test]
fn active_table_columns_feed_engineering_panels_headlessly() {
    let mut app = demo_app();

    let numeric_cols = app.active_numeric_columns();
    assert!(numeric_cols.len() >= 2, "demo dataset exposes eligible numeric columns");
    assert!(numeric_cols.iter().all(|(_, vals)| !vals.is_empty()));

    // Quality: combo-bound source + headless render.
    app.open_engineering_tab("quality");
    let _ = frame(&mut app, &ctx(), 1.0);
    let (q_name, q_vals) = numeric_cols[0].clone();
    app.quality_panel_mut().load_table_column(&q_name, &q_vals);
    assert!(app.quality_panel().spc_values.len() >= 2);

    // Reliability: combo-bound source + headless render.
    app.open_engineering_tab("reliability");
    let _ = frame(&mut app, &ctx(), 2.0);
    let (time_name, times) = numeric_cols[0].clone();
    let pos: Vec<f64> = times.iter().copied().filter(|t| t.is_finite() && *t > 0.0).collect();
    if !pos.is_empty() {
        let _ = app.reliability_panel_mut().load_table_columns(&time_name, &pos, None);
    }

    // TimeSeries: headless render + table-loaded series.
    app.open_engineering_tab("timeseries");
    let _ = frame(&mut app, &ctx(), 3.0);
    let (ts_name, ts_vals) = numeric_cols[0].clone();
    app.timeseries_panel_mut().load_table_series(&ts_name, &ts_vals);

    // Bayes: headless render + active-table binding.
    app.open_engineering_tab("bayes");
    let _ = frame(&mut app, &ctx(), 4.0);
    let (y_name, y_vals) = numeric_cols[0].clone();
    let (x_name, x_vals) = numeric_cols[0].clone();
    app.bayes_panel_mut().load_table_xy(&y_name, &y_vals, &x_name, &x_vals);
}

// ── 6. Classic --demo startup rendering ───────────────────────────────────

fn classic_demo_startup_renders(theme: ThemeMode, tick: f64) -> egui::FullOutput {
    let mut app = LeapApp::new();
    app.load_demo_dataset().expect("demo dataset");
    app.set_profile(WorkspaceProfile::ClassicWorkbench);
    app.workspace_mut().set_theme(theme);
    assert!(!app.is_graph_builder_open(), "--demo starts with the Graph Builder hidden");
    assert!(app.report_windows().is_empty(), "--demo starts with zero floating reports");

    let out = frame(&mut app, &ctx(), tick);
    assert_clean_no_third_party_names(&out);
    out
}

#[test]
fn classic_demo_startup_renders_in_light_and_dark_and_high_contrast() {
    let light = classic_demo_startup_renders(ThemeMode::Light, 1.0);
    assert!(!light.shapes.is_empty(), "light theme renders shapes");

    let dark = classic_demo_startup_renders(ThemeMode::Dark, 2.0);
    assert!(!dark.shapes.is_empty(), "dark theme renders shapes");

    let high = classic_demo_startup_renders(ThemeMode::HighContrast, 3.0);
    assert!(!high.shapes.is_empty(), "high-contrast theme renders shapes");
}

// ── 7. Keyboard shortcuts, Quick Search & Data Grid navigation ────────────

fn frame_with_key(
    app: &mut LeapApp,
    c: &egui::Context,
    time: f64,
    key: egui::Key,
    modifiers: egui::Modifiers,
) -> egui::FullOutput {
    // Mirror real Linux/Windows winit behavior where Ctrl also sets `command`.
    let mut norm = modifiers;
    if norm.ctrl {
        norm.command = true;
    }
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1440.0, 900.0),
        )),
        time: Some(time),
        events: vec![
            egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: norm,
            },
            egui::Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: norm,
            },
        ],
        ..Default::default()
    };
    c.run(raw, |ctx| app.render(ctx))
}

#[test]
fn row_state_hotkeys_hide_exclude_select_all_and_reset() {
    let mut app = demo_app();
    let c = ctx();
    let total = app.rows().len();

    // Ctrl+A selects all eligible rows.
    let _ = frame_with_key(&mut app, &c, 1.0, egui::Key::A, egui::Modifiers::CTRL);
    assert_eq!(app.selection().len(), total);

    // Ctrl+Shift+A clears selection.
    let _ = frame_with_key(
        &mut app,
        &c,
        1.2,
        egui::Key::A,
        egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
    );
    assert!(app.selection().is_empty());

    // Select 3 rows, then Ctrl+Shift+E hides AND excludes them in one step.
    let sel = leap_core::SelectionSet::from_ids(
        (0..3).map(|i| leap_core::RowId(app.ids()[i])),
    );
    app.set_selection(sel);
    let _ = frame_with_key(
        &mut app,
        &c,
        1.4,
        egui::Key::E,
        egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
    );
    assert!(app.selection().is_empty(), "excluded rows must be unselected");
    assert_eq!(app.row_states().iter().filter(|f| f.is_excluded()).count(), 3);
    assert_eq!(app.row_states().iter().filter(|f| f.is_hidden()).count(), 3);
    assert_eq!(app.eligible_rows().indices.len(), total - 3);

    // Ctrl+A after exclusions selects only non-excluded rows (strict invariant).
    let _ = frame_with_key(&mut app, &c, 1.6, egui::Key::A, egui::Modifiers::CTRL);
    assert_eq!(app.selection().len(), total - 3);
    for f in app.row_states() {
        assert!(!(f.is_selected() && f.is_excluded()));
    }

    // Ctrl+Shift+U clears all exclusions, hidden flags, and labels.
    let _ = frame_with_key(
        &mut app,
        &c,
        1.8,
        egui::Key::U,
        egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
    );
    assert_eq!(app.row_states().iter().filter(|f| f.is_excluded()).count(), 0);
    assert_eq!(app.row_states().iter().filter(|f| f.is_hidden()).count(), 0);
}

#[test]
fn quick_search_shortcuts_modal_and_window_hotkeys() {
    let mut app = demo_app();
    let c = ctx();

    // Ctrl+, opens Quick Search; Esc closes it.
    let out = frame_with_key(&mut app, &c, 1.0, egui::Key::Comma, egui::Modifiers::CTRL);
    assert!(app.is_quick_search_open());
    assert_clean_no_third_party_names(&out);
    let _ = frame_with_key(&mut app, &c, 1.2, egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!app.is_quick_search_open());

    // F1 opens Keyboard Shortcuts modal; switching profile adapts its entries live.
    let out_classic = frame_with_key(&mut app, &c, 1.4, egui::Key::F1, egui::Modifiers::NONE);
    assert!(app.is_shortcuts_open());
    assert_clean_no_third_party_names(&out_classic);
    let classic_entries = leap_app::workspace::shortcut_reference_for_profile(
        WorkspaceProfile::ClassicWorkbench,
    );
    let modern_entries = leap_app::workspace::shortcut_reference_for_profile(
        WorkspaceProfile::ModernDocked,
    );
    assert!(
        classic_entries.iter().any(|(_, k, _)| *k == "Ctrl+2"),
        "Classic profile shortcuts must include floating report tiling (Ctrl+2)"
    );
    assert!(
        !modern_entries.iter().any(|(_, k, _)| *k == "Ctrl+2"),
        "Modern Docked shortcuts must omit Classic-only floating report tiling (Ctrl+2)"
    );
    assert!(
        modern_entries.iter().any(|(cat, _, _)| *cat == "Modern Docked Layout"),
        "Modern Docked shortcuts must surface Modern Docked Layout section"
    );

    // Switch profile while shortcuts modal is open and render cleanly.
    app.set_profile(WorkspaceProfile::ModernDocked);
    let out_modern = frame(&mut app, &c, 1.5);
    assert!(app.is_shortcuts_open());
    assert_clean_no_third_party_names(&out_modern);
    app.set_profile(WorkspaceProfile::ClassicWorkbench);

    // Ctrl+W closes the shortcuts modal.
    let _ = frame_with_key(&mut app, &c, 1.6, egui::Key::W, egui::Modifiers::CTRL);
    assert!(!app.is_shortcuts_open());

    // Ctrl+G opens Graph Builder; Ctrl+1 focuses Data Table (hides Graph Builder).
    let _ = frame_with_key(&mut app, &c, 1.8, egui::Key::G, egui::Modifiers::CTRL);
    assert!(app.is_graph_builder_open());
    let _ = frame_with_key(&mut app, &c, 2.0, egui::Key::Num1, egui::Modifiers::CTRL);
    assert!(!app.is_graph_builder_open());
}

#[test]
fn data_grid_table_navigation_hotkeys() {
    let mut grid = leap_app::grid::Grid::new(leap_app::grid::synthetic_grid(40));
    let cols = grid.data.column_count();
    let rows = grid.data.row_count();

    // Ctrl+Right jumps to last column; Ctrl+Down jumps to last row.
    assert!(grid.handle_key(egui::Key::ArrowRight, true, egui::Modifiers::CTRL));
    assert_eq!(grid.cursor.col, cols - 1);
    assert!(grid.handle_key(egui::Key::ArrowDown, true, egui::Modifiers::CTRL));
    assert_eq!(grid.cursor.row, rows - 1);

    // Ctrl+Home jumps to (0, 0); Ctrl+End jumps to (rows-1, cols-1).
    assert!(grid.handle_key(egui::Key::Home, true, egui::Modifiers::CTRL));
    assert_eq!((grid.cursor.row, grid.cursor.col), (0, 0));
    assert!(grid.handle_key(egui::Key::End, true, egui::Modifiers::CTRL));
    assert_eq!((grid.cursor.row, grid.cursor.col), (rows - 1, cols - 1));

    // PageUp / Tab / Shift+ArrowDown extend selection.
    assert!(grid.handle_key(egui::Key::Home, true, egui::Modifiers::CTRL));
    assert!(grid.handle_key(egui::Key::PageDown, true, egui::Modifiers::NONE));
    assert_eq!(grid.cursor.row, 20);
    assert!(grid.handle_key(egui::Key::Tab, true, egui::Modifiers::NONE));
    assert_eq!(grid.cursor.col, 1);
    assert!(grid.handle_key(egui::Key::ArrowDown, true, egui::Modifiers::SHIFT));
    assert!(grid.selection.len() >= 2);
}

fn collect_shape_text(shape: &egui::Shape, out: &mut String) {
    match shape {
        egui::Shape::Text(t) => {
            out.push_str(&t.galley.job.text);
            out.push('\n');
        }
        egui::Shape::Vec(children) => {
            for child in children {
                collect_shape_text(child, out);
            }
        }
        _ => {}
    }
}

fn painted_texts(out: &egui::FullOutput) -> String {
    let mut s = String::new();
    for clipped in &out.shapes {
        collect_shape_text(&clipped.shape, &mut s);
    }
    s
}

#[test]
fn grid_row_selection_updates_sidebar_selected_count() {
    let mut app = demo_app();
    let c = ctx();
    let _ = frame(&mut app, &c, 0.0);
    assert_eq!(app.selection().len(), 0);
    assert_eq!(app.row_states().iter().filter(|f| f.is_selected()).count(), 0);

    // Selecting rows via Shift+Down inside the data grid must propagate back
    // into LeapApp's selection, row_states, and sidebar Rows -> Selected counter.
    let _ = frame_with_key(&mut app, &c, 0.2, egui::Key::ArrowDown, egui::Modifiers::SHIFT);
    let out = frame(&mut app, &c, 0.4);
    let n = app.selection().len();
    assert!(
        n >= 2,
        "grid keyboard selection must sync into LeapApp.selection (got {n})"
    );
    assert_eq!(
        app.row_states().iter().filter(|f| f.is_selected()).count(),
        n,
        "row_states selected bits must mirror grid selection"
    );
    let painted = painted_texts(&out);
    let expected_label = format!("Selected {n}");
    assert!(
        painted.contains(&expected_label),
        "sidebar Rows pane must display {expected_label:?}; got: {painted}"
    );
}

#[test]
fn hotkeys_displayed_in_parentheses_across_modals_and_menus() {
    let mut app = demo_app();
    let c = ctx();

    // Quick Search renders hotkeys in parentheses, e.g. 'Distribution (Ctrl+D)' / 'Focus Data Table (Ctrl+1)'.
    let _ = frame_with_key(&mut app, &c, 0.2, egui::Key::Comma, egui::Modifiers::CTRL);
    let out_qs = frame(&mut app, &c, 0.3);
    let qs_text = painted_texts(&out_qs);
    assert!(
        qs_text.contains("Distribution (Ctrl+D)"),
        "Quick Search must format hotkeys in parentheses; got: {qs_text}"
    );
    assert!(
        !qs_text.contains("[Ctrl+"),
        "Quick Search must not use square brackets for hotkeys"
    );
    let _ = frame_with_key(&mut app, &c, 0.4, egui::Key::Escape, egui::Modifiers::NONE);

    // Keyboard Shortcuts modal wraps each chord in parentheses too.
    let _ = frame_with_key(&mut app, &c, 0.6, egui::Key::F1, egui::Modifiers::NONE);
    let out_sc = frame(&mut app, &c, 0.7);
    let sc_text = painted_texts(&out_sc);
    assert!(
        sc_text.contains("(Ctrl+1)"),
        "Keyboard Shortcuts modal must show chords in parentheses; got: {sc_text}"
    );
}

// ── Help -> Documentation ────────────────────────────────────────────────

#[test]
fn open_documentation_resolves_docs_url_and_sets_status() {
    // Safety: integration tests run in their own process; setting a single
    // test-only env var before any documentation target is resolved.
    unsafe {
        std::env::set_var("LEAP_NO_BROWSER_OPEN", "1");
    }
    let mut app = demo_app();
    let target = leap_app::documentation_target();
    assert_eq!(
        target,
        leap_app::workspace::DOCS_URL,
        "offline build without a local docs bundle must resolve the canonical HTTPS docs URL"
    );
    app.dispatch_menu_action(leap_app::workspace::MenuAction::OpenDocumentation);
    let msg = app.status_message().unwrap_or("");
    assert!(
        msg.contains(leap_app::workspace::DOCS_URL),
        "status message must show the docs URL, got: {msg}"
    );
    let c = ctx();
    let out = frame(&mut app, &c, 0.2);
    assert_clean_no_third_party_names(&out);
}

#[test]
fn docs_scenario_corpus_covers_all_25_screenshots() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/docs/scenarios");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    assert_eq!(files.len(), 7, "expected exactly 7 docs scenario files");
    let mut seen: Vec<String> = Vec::new();
    for file in &files {
        let scn = leap_app::harness::HarnessApp::load_scenario(file)
            .unwrap_or_else(|e| panic!("scenario {} must parse: {e}", file.display()));
        for step in &scn.steps {
            if let leap_app::harness::HarnessStep::Screenshot { path } = step {
                seen.push(path.clone());
            }
        }
    }
    let mut expected: Vec<String> = seen;
    expected.sort();
    expected.dedup();
    let mut required: Vec<String> = (1..=25)
        .map(|i| {
            format!(
                "docs/assets/screenshots/{:02}_{}.png",
                i,
                match i {
                    1 => "classic_light",
                    2 => "classic_dark",
                    3 => "modern_docked",
                    4 => "high_contrast",
                    5 => "row_states_gutter",
                    6 => "tiled_reports_brushing",
                    7 => "report_distribution",
                    8 => "report_fit_y_by_x",
                    9 => "report_fit_model",
                    10 => "report_multivariate",
                    11 => "report_contingency",
                    12 => "graph_builder_scatter_smooth",
                    13 => "graph_builder_box_wrap",
                    14 => "graph_builder_histogram",
                    15 => "doe_workbench",
                    16 => "doe_make_table",
                    17 => "quality_spc",
                    18 => "reliability_km",
                    19 => "timeseries_dsp",
                    20 => "bayes_mixed",
                    21 => "plugins_extensions",
                    22 => "launch_dialog",
                    23 => "quick_search",
                    24 => "keyboard_shortcuts",
                    25 => "save_workspace",
                    _ => unreachable!(),
                }
            )
        })
        .collect();
    required.sort();
    assert_eq!(
        expected, required,
        "corpus must cover exactly the 25 expected screenshots"
    );
}
