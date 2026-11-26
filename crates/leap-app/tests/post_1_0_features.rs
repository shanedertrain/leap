//! Integration tests covering all 3 Post-1.0.0 workstreams:
//! 1. Universal SVG & high-DPI PNG export across every core report, Graph
//!    Builder layer/facet, engineering workbench chart, and Modern Docked plot.
//! 2. Resizable child windows, responsive plot growth, and Fullscreen Focus
//!    (`F11` / `Ctrl+Shift+F` / `Esc` restore) with HiDPI stability.
//! 3. Opt-in local IPC control server (`0600` socket + cleanup on drop) and
//!    end-to-end stdio MCP (`leap mcp`) round-trip with exact numerical parity
//!    against `leap fit-ols`.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use egui::Context;
use leap_app::ipc::IpcServer;
use leap_app::launch::LaunchRequest;
use leap_app::plot_export::PlotExportTarget;
use leap_app::report::GraphLayer;
use leap_app::{FullscreenTarget, LeapApp, WorkspaceProfile};
use leap_core::{AnalysisPlatform, RowId, SelectionSet};
use leap_plot::export::{ExportFormat, ExportOptions, PlotTheme};

fn demo_app() -> LeapApp {
    let mut app = LeapApp::new();
    app.load_demo_dataset().expect("load demo dataset");
    app
}

fn render_frame(
    app: &mut LeapApp,
    ctx: &Context,
    w: f32,
    h: f32,
    ppp: f32,
    events: Vec<egui::Event>,
    tick: f64,
) -> egui::FullOutput {
    let mut raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(w, h),
        )),
        events,
        time: Some(tick),
        ..Default::default()
    };
    raw.viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .native_pixels_per_point = Some(ppp);
    ctx.run(raw, |ctx| app.render(ctx))
}

fn verify_png_dimensions(bytes: &[u8], expected_w: u32, expected_h: u32) {
    assert!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "output must begin with valid PNG signature"
    );
    let dec = png::Decoder::new(std::io::Cursor::new(bytes));
    let reader = dec.read_info().expect("valid PNG header");
    assert_eq!(reader.info().width, expected_w);
    assert_eq!(reader.info().height, expected_h);
}

// ── 1. Universal SVG & PNG Export across EVERY chart family ─────────────────

#[test]
fn universal_svg_and_png_export_covers_all_chart_families() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut app = demo_app();

    // Launch all 5 core statistical report platforms on full eligible rows first.
    app.run_launch(LaunchRequest {
        platform: AnalysisPlatform::Distribution,
        y: vec!["yield_pct".into()],
        x: vec![],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("distribution");
    let dist_id = app.report_windows().last().unwrap().id;

    app.run_launch(LaunchRequest {
        platform: AnalysisPlatform::FitYByX,
        y: vec!["yield_pct".into()],
        x: vec!["temperature_c".into()],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("fit_y_by_x");
    let fity_id = app.report_windows().last().unwrap().id;

    app.run_launch(LaunchRequest {
        platform: AnalysisPlatform::FitModel,
        y: vec!["defect_count".into()],
        x: vec!["temperature_c".into(), "pressure_bar".into()],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("fit_model");
    let glm_id = app.report_windows().last().unwrap().id;

    app.run_launch(LaunchRequest {
        platform: AnalysisPlatform::Multivariate,
        y: vec!["temperature_c".into(), "pressure_bar".into(), "yield_pct".into()],
        x: vec![],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("multivariate");
    let mv_id = app.report_windows().last().unwrap().id;

    app.run_launch(LaunchRequest {
        platform: AnalysisPlatform::Contingency,
        y: vec!["defect_flag".into()],
        x: vec!["catalyst".into()],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("contingency");
    let cont_id = app.report_windows().last().unwrap().id;

    // Fit OLS for Modern Docked profiler & linked plots, then brush-select & label rows
    // so selection highlights and point labels appear across all exported charts.
    app.fit_ols("temperature_c", "yield_pct").expect("fit_ols");
    app.set_selection(SelectionSet::from_ids([RowId(0), RowId(1), RowId(2)]));
    app.label_selected();

    // Configure Graph Builder with Color + Wrap + Smoother.
    app.graph_builder_mut().set_x(Some("temperature_c".into()));
    app.graph_builder_mut().set_y(Some("yield_pct".into()));
    app.graph_builder_mut().set_color(Some("catalyst".into()));
    app.graph_builder_mut().set_wrap(Some("batch".into()));
    app.interactive_graph_builder_mut().show_smoother = true;

    let opts_light = ExportOptions {
        width: 640,
        height: 400,
        scale: 2,
        theme: PlotTheme::Light,
    };

    // Verify all 6 Graph Builder layers export cleanly to SVG & PNG.
    for layer in GraphLayer::ALL {
        app.graph_builder_mut().set_layer(layer);
        let svg_p = dir.path().join(format!("gb_{}.svg", layer.label().to_lowercase()));
        let png_p = dir.path().join(format!("gb_{}.png", layer.label().to_lowercase()));
        app.export_plot(&PlotExportTarget::GraphBuilder, &svg_p, ExportFormat::Svg, opts_light)
            .expect("gb svg");
        app.export_plot(&PlotExportTarget::GraphBuilder, &png_p, ExportFormat::Png, opts_light)
            .expect("gb png");

        let svg = std::fs::read_to_string(&svg_p).unwrap();
        assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>\n"));
        verify_png_dimensions(&std::fs::read(&png_p).unwrap(), 1280, 800);
    }

    // Verify every single report chart, engineering chart, and modern plot.
    let targets = vec![
        PlotExportTarget::Report { window_id: dist_id, chart: Some("histogram".into()) },
        PlotExportTarget::Report { window_id: fity_id, chart: Some("scatter_fit".into()) },
        PlotExportTarget::Report { window_id: glm_id, chart: Some("actual_predicted".into()) },
        PlotExportTarget::Report { window_id: glm_id, chart: Some("residual_fitted".into()) },
        PlotExportTarget::Report { window_id: mv_id, chart: Some("scree".into()) },
        PlotExportTarget::Report { window_id: mv_id, chart: Some("scores".into()) },
        PlotExportTarget::Report { window_id: cont_id, chart: Some("contingency".into()) },
        PlotExportTarget::DoeDesirability,
        PlotExportTarget::QualitySpc,
        PlotExportTarget::QualityCapability,
        PlotExportTarget::QualityGageRr,
        PlotExportTarget::ReliabilityKm,
        PlotExportTarget::ReliabilityLifeTest,
        PlotExportTarget::ReliabilityCoxAlt,
        PlotExportTarget::TsForecast,
        PlotExportTarget::TsAcf,
        PlotExportTarget::TsPacf,
        PlotExportTarget::TsPsd,
        PlotExportTarget::TsFilter,
        PlotExportTarget::BayesConjugate,
        PlotExportTarget::BayesMcmc,
        PlotExportTarget::BayesLmm,
        PlotExportTarget::LinkedScatter,
        PlotExportTarget::LinkedHistogram,
        PlotExportTarget::AnalysisProfiler,
    ];

    for (i, target) in targets.iter().enumerate() {
        let svg_a = dir.path().join(format!("t{i}_a.svg"));
        let svg_b = dir.path().join(format!("t{i}_b.svg"));
        let png_p = dir.path().join(format!("t{i}.png"));

        app.export_plot(target, &svg_a, ExportFormat::Svg, opts_light)
            .unwrap_or_else(|e| panic!("SVG export failed for {target:?}: {e}"));
        app.export_plot(target, &svg_b, ExportFormat::Svg, opts_light)
            .unwrap_or_else(|e| panic!("SVG repeat failed for {target:?}: {e}"));
        let bytes_a = std::fs::read(&svg_a).unwrap();
        let bytes_b = std::fs::read(&svg_b).unwrap();
        assert_eq!(bytes_a, bytes_b, "SVG must be deterministic for {target:?}");
        let svg_str = String::from_utf8(bytes_a).unwrap();
        assert!(svg_str.starts_with("<svg ") && svg_str.contains("</svg>"));

        let out = app
            .export_plot(target, &png_p, ExportFormat::Png, opts_light)
            .unwrap_or_else(|e| panic!("PNG export failed for {target:?}: {e}"));
        assert_eq!(out.width_px, 1280);
        assert_eq!(out.height_px, 800);
        verify_png_dimensions(&std::fs::read(&png_p).unwrap(), 1280, 800);
    }

    // Dark theme produces distinct SVG bytes.
    let dark_opts = ExportOptions {
        theme: PlotTheme::Dark,
        ..opts_light
    };
    let dark_svg = dir.path().join("fity_dark.svg");
    app.export_plot(
        &PlotExportTarget::Report { window_id: fity_id, chart: None },
        &dark_svg,
        ExportFormat::Svg,
        dark_opts,
    )
    .expect("dark svg");
    assert!(std::fs::read_to_string(&dark_svg).unwrap().contains("#161b22"));
}

// ── 2. Resizable Child Windows & Fullscreen Focus ───────────────────────────

#[test]
fn fullscreen_focus_esc_restore_and_responsive_plot_growth() {
    let mut app = demo_app();
    let ctx = Context::default();

    // Launch a Fit Y by X report and render in floating mode (1440x900 @ 2x HiDPI).
    app.run_launch(LaunchRequest {
        platform: AnalysisPlatform::FitYByX,
        y: vec!["yield_pct".into()],
        x: vec!["temperature_c".into()],
        by: vec![],
        weight: None,
        freq: None,
    })
    .expect("launch fit_y_by_x");
    let win_id = app.report_windows()[0].id;

    let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 2.0, vec![], 0.1);
    let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 2.0, vec![], 0.2);
    let floating_rect = app.report_windows()[0]
        .last_plot_rects
        .get("scatter_fit")
        .copied()
        .expect("floating scatter_fit rect recorded");
    assert!(floating_rect[2] > 100.0 && floating_rect[3] >= 170.0);

    // Press F11 to enter Fullscreen Focus on the report window.
    let f11 = vec![egui::Event::Key {
        key: egui::Key::F11,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }];
    let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 2.0, f11, 0.3);
    assert_eq!(
        app.fullscreen_target(),
        Some(&FullscreenTarget::ReportWindow { window_id: win_id })
    );
    let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 2.0, vec![], 0.4);
    let fs_rect = app.report_windows()[0]
        .last_plot_rects
        .get("scatter_fit")
        .copied()
        .expect("fullscreen scatter_fit rect");
    assert!(
        fs_rect[2] > floating_rect[2] * 1.4 && fs_rect[3] > floating_rect[3] * 1.2,
        "fullscreen plot ({fs_rect:?}) must grow substantially over floating ({floating_rect:?})"
    );

    // Focus single chart fullscreen and assert plot fills almost full height.
    app.set_fullscreen(Some(FullscreenTarget::ReportChart {
        window_id: win_id,
        chart_key: "scatter_fit".into(),
    }));
    let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 2.0, vec![], 0.5);
    let chart_fs_rect = app.report_windows()[0]
        .last_plot_rects
        .get("scatter_fit")
        .copied()
        .expect("single-chart fullscreen rect");
    assert!(
        chart_fs_rect[3] > fs_rect[3],
        "single-chart fullscreen height ({}) must exceed full-report height ({})",
        chart_fs_rect[3],
        fs_rect[3]
    );

    // Press & release Esc to restore from fullscreen focus.
    let esc = vec![
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
    ];
    let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 2.0, esc, 0.6);
    assert_eq!(app.fullscreen_target(), None, "Esc must restore from fullscreen");

    // Verify Graph Builder responsive growth in fullscreen.
    app.set_show_graph_builder(true);
    app.graph_builder_mut().set_x(Some("temperature_c".into()));
    app.graph_builder_mut().set_y(Some("yield_pct".into()));
    let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 2.0, vec![], 0.7);
    let gb_float = app
        .interactive_graph_builder()
        .last_plot_rect
        .expect("floating gb plot rect");

    // Ctrl+Shift+F toggles fullscreen on Graph Builder.
    let ctrl_shift_f = vec![egui::Event::Key {
        key: egui::Key::F,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
    }];
    let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 2.0, ctrl_shift_f, 0.8);
    assert_eq!(app.fullscreen_target(), Some(&FullscreenTarget::GraphBuilder));
    let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 2.0, vec![], 0.9);
    let gb_fs = app
        .interactive_graph_builder()
        .last_plot_rect
        .expect("fullscreen gb plot rect");
    assert!(
        gb_fs[2] > gb_float[2] * 1.25 && gb_fs[3] > gb_float[3] * 1.25,
        "Graph Builder fullscreen ({gb_fs:?}) must expand over floating ({gb_float:?})"
    );

    // Verify HiDPI stability across all fullscreen transitions.
    assert!((ctx.pixels_per_point() - 2.0).abs() < 1e-4);
    assert!((ctx.zoom_factor() - 1.0).abs() < 1e-4);

    // Engineering tab fullscreen + Esc restore.
    app.exit_fullscreen();
    app.open_engineering_tab("quality");
    app.set_fullscreen(Some(FullscreenTarget::EngineeringTab {
        tab: "quality".into(),
    }));
    let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 2.0, vec![], 1.0);
    assert_eq!(
        app.fullscreen_target(),
        Some(&FullscreenTarget::EngineeringTab {
            tab: "quality".into()
        })
    );
    let esc2 = vec![
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
        egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        },
    ];
    let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 2.0, esc2, 1.1);
    assert_eq!(app.fullscreen_target(), None);

    // Modern Docked profile + workspace .leapw round-trip with fullscreen field.
    app.set_profile(WorkspaceProfile::ModernDocked);
    app.set_fullscreen(Some(FullscreenTarget::GraphBuilder));
    let dir = tempfile::tempdir().expect("tempdir");
    let ws_path = dir.path().join("fullscreen_session.leapw");
    app.save_workspace(&ws_path).expect("save .leapw");

    let mut restored = LeapApp::new();
    restored.open_workspace(&ws_path).expect("open .leapw");
    assert_eq!(
        restored.fullscreen_target(),
        Some(&FullscreenTarget::GraphBuilder)
    );
}

// ── 3. Live IPC Control Socket + Stdio MCP Bridge + Numerical CLI Parity ────

fn leap_cli_bin() -> PathBuf {
    // Cargo builds workspace binaries under target/debug (or target/release).
    let cur = std::env::current_exe().expect("current_exe");
    let target_dir = cur
        .parent()
        .and_then(|p| p.parent())
        .expect("target profile dir");
    let name = if cfg!(windows) { "leap.exe" } else { "leap" };
    let candidate = target_dir.join(name);
    if candidate.is_file() {
        return candidate;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/debug")
        .join(name)
}

#[test]
fn live_ipc_and_stdio_mcp_roundtrip_with_cli_parity_and_clean_teardown() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sock_path = if cfg!(unix) {
        dir.path().join("leap-live-test.sock")
    } else {
        dir.path().join("leap-live-test-ipc")
    };

    let server = IpcServer::bind(sock_path.clone()).expect("bind local IPC");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&sock_path)
            .expect("socket metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "control socket must be locked to mode 0600");
    }

    // Drive a live headless LeapApp frame loop on a background thread.
    let stop = Arc::new(AtomicBool::new(false));
    let stop_ui = Arc::clone(&stop);
    let ui_thread = std::thread::spawn(move || {
        let mut app = LeapApp::new();
        app.attach_ipc(server);
        let ctx = Context::default();
        let mut tick = 0.0_f64;
        while !stop_ui.load(Ordering::Relaxed) {
            tick += 0.016;
            let _ = render_frame(&mut app, &ctx, 1440.0, 900.0, 1.0, vec![], tick);
            std::thread::sleep(Duration::from_millis(8));
        }
        // Dropping `app` drops `IpcServer`, removing the socket cleanly.
    });

    // Spawn the real `leap mcp --socket <sock_path>` stdio bridge!
    let leap_bin = leap_cli_bin();
    assert!(
        leap_bin.is_file(),
        "expected built leap CLI binary at {}",
        leap_bin.display()
    );
    let mut child = Command::new(&leap_bin)
        .arg("mcp")
        .arg("--socket")
        .arg(&sock_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn leap mcp");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut rpc = |payload: serde_json::Value| -> serde_json::Value {
        let line = serde_json::to_string(&payload).unwrap();
        writeln!(stdin, "{line}").expect("write rpc");
        stdin.flush().expect("flush rpc");
        let mut resp_line = String::new();
        let n = stdout.read_line(&mut resp_line).expect("read rpc response");
        assert!(n > 0, "leap mcp exited unexpectedly");
        serde_json::from_str(resp_line.trim()).expect("valid JSON-RPC response")
    };

    let call_tool = |rpc: &mut dyn FnMut(serde_json::Value) -> serde_json::Value,
                     id: u64,
                     name: &str,
                     args: serde_json::Value|
     -> (bool, serde_json::Value) {
        let resp = rpc(serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        }));
        let is_err = resp["result"]["isError"].as_bool().unwrap_or(false);
        let text = resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string();
        if is_err {
            (true, serde_json::Value::String(text))
        } else {
            (
                false,
                serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)),
            )
        }
    };

    // 1. Handshake & tool catalog.
    let init = rpc(serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18" }
    }));
    assert_eq!(init["result"]["serverInfo"]["name"], "leap-desktop");

    let list = rpc(serde_json::json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}
    }));
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 16);

    // 2. Load a deterministic CSV dataset via MCP so we can compare exact OLS parity with `leap fit-ols`.
    let csv_path = dir.path().join("parity_data.csv");
    std::fs::write(
        &csv_path,
        "x,y,grp\n\
         1.0,3.1,A\n\
         2.0,5.2,A\n\
         3.0,6.8,A\n\
         4.0,9.1,B\n\
         5.0,11.0,B\n\
         6.0,13.2,B\n\
         7.0,14.9,B\n\
         8.0,17.1,A\n",
    )
    .unwrap();

    let (err, opened) = call_tool(
        &mut rpc,
        3,
        "leap_open_dataset",
        serde_json::json!({ "path": csv_path.display().to_string() }),
    );
    assert!(!err, "open_dataset error: {opened}");
    assert_eq!(opened["rows"], 8);

    // 3. Brush-select rows [0, 1] and verify live counts, then clear selection.
    let (err, rs) = call_tool(
        &mut rpc,
        4,
        "leap_row_states",
        serde_json::json!({ "action": "select", "rows": [0, 1] }),
    );
    assert!(!err, "row_states select error: {rs}");
    assert_eq!(rs["selected"], 2);

    let (err, rs) = call_tool(
        &mut rpc,
        5,
        "leap_row_states",
        serde_json::json!({ "action": "clear_selection" }),
    );
    assert!(!err && rs["selected"] == 0);

    // 4. Launch Fit Y by X via MCP and inspect numerical results.
    let (err, launched) = call_tool(
        &mut rpc,
        6,
        "leap_launch_analysis",
        serde_json::json!({ "platform": "fit_y_by_x", "y": ["y"], "x": ["x"] }),
    );
    assert!(!err, "launch_analysis error: {launched}");
    let win_id = launched["window_id"].as_u64().expect("window_id");
    let mcp_slope = launched["results"]["visual"]["slope"]
        .as_f64()
        .expect("mcp slope");
    let mcp_intercept = launched["results"]["visual"]["intercept"]
        .as_f64()
        .expect("mcp intercept");

    // Compare against `leap fit-ols` CLI directly on the exact same CSV!
    let cli_out = Command::new(&leap_bin)
        .args(["fit-ols", csv_path.to_str().unwrap(), "--y", "y", "--x", "x", "--json"])
        .output()
        .expect("run leap fit-ols");
    assert!(cli_out.status.success(), "leap fit-ols failed");
    let cli_json: serde_json::Value =
        serde_json::from_slice(&cli_out.stdout).expect("parse cli json");
    let coefs = cli_json["coefficients"].as_array().expect("coefficients");
    let cli_intercept = coefs[0]["estimate"].as_f64().unwrap();
    let cli_slope = coefs[1]["estimate"].as_f64().unwrap();
    assert!(
        (mcp_intercept - cli_intercept).abs() < 1e-10,
        "intercept parity: mcp={mcp_intercept} cli={cli_intercept}"
    );
    assert!(
        (mcp_slope - cli_slope).abs() < 1e-10,
        "slope parity: mcp={mcp_slope} cli={cli_slope}"
    );

    // 5. Configure Graph Builder + fullscreen view toggle via MCP.
    let (err, gb) = call_tool(
        &mut rpc,
        7,
        "leap_configure_graph_builder",
        serde_json::json!({
            "open": true, "x": "x", "y": "y", "color": "grp", "layer": "scatter", "show_smoother": true
        }),
    );
    assert!(!err && gb["open"] == true);

    let (err, view) = call_tool(
        &mut rpc,
        8,
        "leap_set_view",
        serde_json::json!({
            "theme": "dark",
            "fullscreen": { "kind": "report_chart", "window_id": win_id, "chart_key": "scatter_fit" }
        }),
    );
    assert!(!err, "set_view error: {view}");
    assert_eq!(view["fullscreen"]["kind"], "report_chart");

    // 6. Save `.leapw` workspace & verify overwrite guardrail.
    let ws_path = dir.path().join("mcp_session.leapw");
    let (err, saved) = call_tool(
        &mut rpc,
        9,
        "leap_save_workspace",
        serde_json::json!({ "path": ws_path.display().to_string() }),
    );
    assert!(!err && saved["saved"] == true);
    assert!(ws_path.is_file());

    let (err_dup, msg_dup) = call_tool(
        &mut rpc,
        10,
        "leap_save_workspace",
        serde_json::json!({ "path": ws_path.display().to_string() }),
    );
    assert!(err_dup, "overwrite without flag must be refused: {msg_dup}");

    // 7. Export report plot to SVG & 2x PNG via MCP.
    let svg_out = dir.path().join("mcp_plot.svg");
    let png_out = dir.path().join("mcp_plot.png");
    let (err, sv) = call_tool(
        &mut rpc,
        11,
        "leap_export_plot",
        serde_json::json!({
            "target": format!("report:{win_id}:scatter_fit"),
            "path": svg_out.display().to_string(),
            "format": "svg",
            "width": 720,
            "height": 440
        }),
    );
    assert!(!err, "export svg error: {sv}");
    assert!(std::fs::read_to_string(&svg_out).unwrap().starts_with("<svg "));

    let (err, pn) = call_tool(
        &mut rpc,
        12,
        "leap_export_plot",
        serde_json::json!({
            "target": "graph_builder",
            "path": png_out.display().to_string(),
            "format": "png",
            "width": 600,
            "height": 400,
            "scale": 2
        }),
    );
    assert!(!err, "export png error: {pn}");
    verify_png_dimensions(&std::fs::read(&png_out).unwrap(), 1200, 800);

    // 8. Close stdin so `leap mcp` exits cleanly, then stop UI loop and verify socket removal.
    drop(stdin);
    let status = child.wait().expect("wait leap mcp");
    assert!(status.success(), "leap mcp should exit 0 on EOF");

    stop.store(true, Ordering::SeqCst);
    ui_thread.join().expect("join ui thread");
    assert!(
        !sock_path.exists(),
        "control socket {} must be removed cleanly on exit",
        sock_path.display()
    );
}
