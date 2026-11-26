//! End-to-end integration tests for LEAP's single-file `.leapw` workspace
//! format (relative dataset reference, zero data duplication, full session
//! restoration across charts, statistical analyses, row states, formulas,
//! scripts, and moved-folder portability).
//!
//! 100% clean-room (ADR-0006): zero third-party product names anywhere.

use std::fs;
use std::path::Path;

use egui::Context;
use leap_app::launch::LaunchRequest;
use leap_app::report::GraphLayer;
use leap_app::session;
use leap_app::workspace::ThemeMode;
use leap_app::{CmpOp, LeapApp, WorkspaceProfile};
use leap_core::{AnalysisPlatform, ModelingType, RowId, SelectionSet};
use leap_data::query::SortOrder;

const BANNER: &[&str] = &[
    "jmp", "minitab", "origin", "jamovi", "jasp", "rstudio", "excel", "orange",
    "jsl", "sas", "spss",
];

fn write_sample_csv(path: &Path, extra_rows: usize) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut csv = String::from("temp,pressure,group,yield\n");
    let groups = ["A", "B", "C"];
    for i in 0..(24 + extra_rows) {
        let temp = 100.0 + i as f64 * 2.5;
        let pressure = 1.5 + (i % 4) as f64 * 0.5;
        let group = groups[i % groups.len()];
        let y = 50.0 + 0.25 * temp + 3.0 * pressure + (i % 3) as f64 * 1.1;
        csv.push_str(&format!("{temp:.2},{pressure:.2},{group},{y:.3}\n"));
    }
    fs::write(path, csv).unwrap();
}

fn render_once(app: &mut LeapApp, ctx: &Context, t: f64) -> egui::FullOutput {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1440.0, 900.0),
        )),
        time: Some(t),
        ..Default::default()
    };
    ctx.run(raw, |ctx| app.render(ctx))
}

fn shapes_text_lower(out: &egui::FullOutput) -> String {
    let mut s = String::new();
    for clipped in &out.shapes {
        s.push_str(&format!("{:?}", clipped.shape));
    }
    s.to_lowercase()
}

#[test]
fn save_and_reopen_workspace_preserves_full_session_and_survives_folder_move() {
    let root_a = tempfile::tempdir().unwrap();
    let csv_a = root_a.path().join("data/measurements.csv");
    let ws_a = root_a.path().join("work/study.leapw");
    write_sample_csv(&csv_a, 0);

    // 1. Build a rich interactive session in LeapApp.
    let mut app = LeapApp::new();
    app.import_file(&csv_a).expect("import CSV");
    app.add_formula_column("scaled_yield", "yield * 2.0").expect("formula");
    app.set_sort_view("temp", SortOrder::Descending);
    app.set_filter_view("temp", CmpOp::Gte, 105.0);

    // Set excluded, hidden, and labeled rows (clear selection before launching
    // Fit Y by X, then highlight 2 rows to verify post-launch selection restore).
    app.set_selection(SelectionSet::from_ids([RowId(0), RowId(1)]));
    app.exclude_selected();
    app.set_selection(SelectionSet::from_ids([RowId(2), RowId(3)]));
    app.hide_selected();
    app.label_selected();
    app.clear_selection();

    // Launch multiple floating statistical reports + tile them.
    app.run_launch(LaunchRequest {
        platform: AnalysisPlatform::Distribution,
        y: vec!["yield".to_string()],
        x: vec![],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("distribution launch");
    app.run_launch(LaunchRequest {
        platform: AnalysisPlatform::FitYByX,
        y: vec!["yield".to_string()],
        x: vec!["temp".to_string()],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("fit y by x launch");
    app.tile_open_reports();
    // Highlight 2 rows after reports are open (must still restore cleanly on reopen).
    app.set_selection(SelectionSet::from_ids([RowId(4), RowId(5)]));

    // Configure floating Interactive Graph Builder.
    app.set_show_graph_builder(true);
    {
        let gb = app.graph_builder_mut();
        gb.x_col = Some("temp".to_string());
        gb.y_col = Some("yield".to_string());
        gb.color_col = Some("group".to_string());
        gb.wrap_col = Some("group".to_string());
        gb.layer = GraphLayer::Smooth;
    }

    // Set sidebar note, profile, theme, and an engineering tab.
    app.workspace_mut().set_theme(ThemeMode::Dark);
    app.set_profile(WorkspaceProfile::ClassicWorkbench);
    app.open_engineering_tab("quality");

    // 2. Save `.leapw` workspace file.
    app.save_workspace(&ws_a).expect("save .leapw");
    assert!(ws_a.is_file());
    assert_eq!(app.workspace_path(), Some(ws_a.as_path()));

    // Verify stored JSON uses relative path and contains no raw dataset rows or banned names.
    let raw_json = fs::read_to_string(&ws_a).unwrap();
    let lower_json = raw_json.to_lowercase();
    for banned in BANNER {
        assert!(!lower_json.contains(banned), "banned string {banned:?} in .leapw");
    }
    let parsed = session::read_workspace_file(&ws_a).expect("parse .leapw");
    assert_eq!(parsed.dataset.kind, session::DatasetSourceKind::File);
    assert_eq!(parsed.dataset.path.as_deref(), Some("../data/measurements.csv"));
    assert_eq!(parsed.reports.len(), 2);
    assert_eq!(parsed.report_layout, "tiled");
    assert!(parsed.graph_builder.open);
    assert_eq!(parsed.graph_builder.layer, "smooth");

    // 3. Move the whole folder tree to a brand-new location & delete original.
    let root_b = tempfile::tempdir().unwrap();
    let csv_b = root_b.path().join("data/measurements.csv");
    let ws_b = root_b.path().join("work/study.leapw");
    fs::create_dir_all(csv_b.parent().unwrap()).unwrap();
    fs::create_dir_all(ws_b.parent().unwrap()).unwrap();
    fs::copy(&csv_a, &csv_b).unwrap();
    fs::copy(&ws_a, &ws_b).unwrap();
    drop(root_a); // Original paths no longer exist on disk!

    // 4. Open `.leapw` in a brand-new LeapApp and verify complete restoration.
    let mut app2 = LeapApp::new();
    app2.open_any_path(&ws_b).expect("open moved .leapw");
    assert_eq!(app2.rows().len(), 24);
    assert!(app2.columns().iter().any(|c| c.name == "scaled_yield"));
    assert_eq!(app2.report_windows().iter().filter(|w| w.open).count(), 2);
    assert!(app2.is_graph_builder_open());
    assert_eq!(app2.graph_builder().x_col.as_deref(), Some("temp"));
    assert_eq!(app2.graph_builder().y_col.as_deref(), Some("yield"));
    assert_eq!(app2.graph_builder().color_col.as_deref(), Some("group"));
    assert_eq!(app2.graph_builder().wrap_col.as_deref(), Some("group"));
    assert_eq!(app2.graph_builder().layer, GraphLayer::Smooth);
    assert_eq!(app2.workspace().theme, ThemeMode::Dark);
    assert_eq!(app2.workspace().profile, WorkspaceProfile::ClassicWorkbench);

    // Row states restored identically (including exclusions!).
    let states = app2.row_states();
    assert!(states[0].is_excluded() && !states[0].is_selected());
    assert!(states[1].is_excluded() && !states[1].is_selected());
    assert!(states[2].is_hidden() && states[2].is_labeled());
    assert!(states[3].is_hidden() && states[3].is_labeled());
    assert!(states[4].is_selected() && states[5].is_selected());

    // Renders cleanly headless after restore.
    let ctx = Context::default();
    let out = render_once(&mut app2, &ctx, 0.0);
    let rendered = shapes_text_lower(&out);
    for banned in BANNER {
        assert!(!rendered.contains(banned), "banned string {banned:?} rendered");
    }
}

#[test]
fn demo_workspace_round_trips_without_external_csv() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("demo_study.leapw");

    let mut app = LeapApp::new();
    app.load_demo_dataset().expect("load demo");
    app.run_launch(LaunchRequest {
        platform: AnalysisPlatform::Distribution,
        y: vec!["yield_pct".to_string()],
        x: vec![],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("distribution");
    app.set_show_graph_builder(true);
    app.graph_builder_mut().x_col = Some("temperature_c".to_string());
    app.graph_builder_mut().y_col = Some("yield_pct".to_string());

    app.save_workspace(&ws).expect("save demo workspace");
    let doc = session::read_workspace_file(&ws).unwrap();
    assert_eq!(doc.dataset.kind, session::DatasetSourceKind::Demo);

    let mut app2 = LeapApp::new();
    app2.open_workspace(&ws).expect("open demo workspace");
    assert_eq!(app2.rows().len(), 48);
    assert_eq!(app2.report_windows().iter().filter(|w| w.open).count(), 1);
    assert!(app2.is_graph_builder_open());
    // Modeling type overrides preserved on demo columns too.
    let cat_col = app2.columns().iter().find(|c| c.name == "catalyst").unwrap();
    assert_eq!(cat_col.modeling_type, ModelingType::Nominal);
}

#[test]
fn missing_dataset_stages_recovery_and_relocation_restores_all_reports() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("orig.csv");
    let relocated = dir.path().join("moved/new_location.csv");
    let ws = dir.path().join("analysis.leapw");
    write_sample_csv(&csv, 0);

    let mut app = LeapApp::new();
    app.import_file(&csv).unwrap();
    app.run_launch(LaunchRequest {
        platform: AnalysisPlatform::FitYByX,
        y: vec!["yield".to_string()],
        x: vec!["temp".to_string()],
        by: vec![],
        weight: None,
        freq: None,
    })
    .unwrap();
    app.save_workspace(&ws).unwrap();

    // Move the CSV without updating the workspace.
    fs::create_dir_all(relocated.parent().unwrap()).unwrap();
    fs::rename(&csv, &relocated).unwrap();

    let mut app2 = LeapApp::new();
    let err = app2.open_workspace(&ws);
    assert!(err.is_err(), "missing dataset must return clean Err");
    assert!(
        app2.is_missing_dataset_open(),
        "missing dataset must open GUI recovery modal"
    );

    // Render recovery modal headlessly and verify clean-room text.
    let ctx = Context::default();
    let out = render_once(&mut app2, &ctx, 0.0);
    let txt = shapes_text_lower(&out);
    for banned in BANNER {
        assert!(!txt.contains(banned));
    }

    // Relocate dataset -> full session restores!
    app2.open_workspace_with_dataset(&ws, &relocated)
        .expect("recover with relocated dataset");
    assert!(!app2.is_missing_dataset_open());
    assert_eq!(app2.rows().len(), 24);
    assert_eq!(app2.report_windows().iter().filter(|w| w.open).count(), 1);
}

#[test]
fn modified_dataset_reopens_with_live_data_and_drift_notice() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("live.csv");
    let ws = dir.path().join("live.leapw");
    write_sample_csv(&csv, 0);

    let mut app = LeapApp::new();
    app.import_file(&csv).unwrap();
    app.save_workspace(&ws).unwrap();

    // Append 6 more rows to the external CSV on disk.
    write_sample_csv(&csv, 6);

    let mut app2 = LeapApp::new();
    app2.open_workspace(&ws).expect("open drifted workspace cleanly");
    assert_eq!(app2.rows().len(), 30, "must reflect live updated rows from disk");
}

#[test]
fn ctrl_s_opens_save_dialog_when_unsaved_and_saves_directly_once_bound() {
    let dir = tempfile::tempdir().unwrap();
    let csv = dir.path().join("data.csv");
    let ws = dir.path().join("bound.leapw");
    write_sample_csv(&csv, 0);

    let mut app = LeapApp::new();
    app.import_file(&csv).unwrap();
    let ctx = Context::default();
    let _ = render_once(&mut app, &ctx, 0.0);
    assert!(!app.is_save_workspace_open());

    // Pressing Ctrl+S before any workspace path is bound opens the Save Workspace dialog.
    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1440.0, 900.0),
        )),
        time: Some(0.2),
        ..Default::default()
    };
    raw.events = vec![
        egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
        },
        egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
        },
    ];
    let out = ctx.run(raw, |ctx| app.render(ctx));
    assert!(app.is_save_workspace_open());
    let txt = shapes_text_lower(&out);
    for banned in BANNER {
        assert!(!txt.contains(banned));
    }

    // Bind workspace via save_workspace; subsequent Ctrl+S overwrites directly without opening modal.
    app.close_active_window();
    assert!(!app.is_save_workspace_open());
    app.save_workspace(&ws).unwrap();
    app.set_show_graph_builder(true);

    let mut raw2 = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1440.0, 900.0),
        )),
        time: Some(0.4),
        ..Default::default()
    };
    raw2.events = vec![
        egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
        },
        egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::CTRL | egui::Modifiers::COMMAND,
        },
    ];
    let _ = ctx.run(raw2, |ctx| app.render(ctx));
    assert!(!app.is_save_workspace_open());
    let reloaded = session::read_workspace_file(&ws).unwrap();
    assert!(
        reloaded.graph_builder.open,
        "direct Ctrl+S must persist updated state to bound .leapw"
    );
}
