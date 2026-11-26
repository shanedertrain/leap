//! Headless multi-frame egui tests for the R04 desktop slice.
//!
//! All frames run without a windowing system (`egui::Context::run` with
//! explicit `RawInput`). Latency numbers recorded here are headless CPU and
//! are explicitly NOT representative of GPU wgpu frame pacing.

use r04_desktop_ui::{
    headless_frame, headless_frame_with_events, key_event, key_event_with_modifiers, App, ROW_COUNT,
};

fn screen() -> egui::Vec2 {
    egui::vec2(1280.0, 800.0)
}

#[test]
fn multi_frame_headless_passes_run_and_persist_state() {
    let ctx = egui::Context::default();
    let mut app = App::new(ROW_COUNT);
    for i in 0..5 {
        headless_frame(&ctx, &mut app, screen(), i as f64 / 60.0);
    }
    // State persists across frames (egui context is reused).
    assert!(app.frame_stats.rows_rendered > 0);
    assert!(app.frame_stats.cells_rendered > 0);
    // Virtualization: only the visible window is rendered.
    assert!(app.frame_stats.rows_rendered <= 50, "rows_rendered={}", app.frame_stats.rows_rendered);
    assert!(app.frame_stats.cells_rendered <= 50 * 6);
}

#[test]
fn virtualized_grid_renders_bounded_window_of_100k_rows() {
    let ctx = egui::Context::default();
    let mut app = App::new(ROW_COUNT);
    headless_frame(&ctx, &mut app, screen(), 0.0);
    let rendered = app.frame_stats.rows_rendered;
    assert!(rendered >= 1);
    assert!(rendered <= 60, "rendered {rendered} rows; expected a bounded window");
}

#[test]
fn edit_undo_redo_marks_model_stale_and_refits() {
    let ctx = egui::Context::default();
    let mut app = App::new(1_000);
    app.refit_model();
    assert!(!app.model_stale);
    let before_fit = app.model.unwrap();
    let before_n = before_fit.n;

    app.start_edit(3, 0);
    app.editing.as_mut().unwrap().text = "123.5".to_string();
    app.commit_edit().unwrap();
    assert!(app.model_stale);
    assert!((app.data.x[3] - 123.5).abs() < 1e-12);

    // Multiple frames keep the stale indicator visible.
    for i in 0..3 {
        headless_frame(&ctx, &mut app, screen(), i as f64 / 60.0);
        assert!(app.model_stale);
    }

    app.undo();
    assert!(app.model_stale);
    assert!(!app.can_undo());

    // Refit clears staleness and recomputes.
    app.refit_model();
    assert!(!app.model_stale);
    let after_fit = app.model.unwrap();
    assert_eq!(after_fit.n, before_n);
}

#[test]
fn keyboard_navigation_injected_events() {
    let ctx = egui::Context::default();
    let mut app = App::new(1_000);
    headless_frame(&ctx, &mut app, screen(), 0.0);

    for (i, key) in [egui::Key::ArrowDown, egui::Key::ArrowDown, egui::Key::ArrowRight].into_iter().enumerate() {
        let events = vec![key_event(key, true)];
        headless_frame_with_events(&ctx, &mut app, screen(), 0.1 + i as f64 / 100.0, events);
    }
    assert_eq!(app.cursor.cursor_row, 2);
    assert_eq!(app.cursor.cursor_col, 1);

    // Enter opens edit; Escape cancels.
    let events = vec![key_event(egui::Key::Enter, true)];
    headless_frame_with_events(&ctx, &mut app, screen(), 0.2, events);
    assert!(app.editing.is_some());
    let events = vec![key_event(egui::Key::Escape, true)];
    headless_frame_with_events(&ctx, &mut app, screen(), 0.3, events);
    assert!(app.editing.is_none());
    // Cursor retained at position after cancel.
    assert_eq!(app.cursor.cursor_row, 2);
}

#[test]
fn ctrl_z_undo_and_ctrl_shift_z_redo_via_events() {
    let ctx = egui::Context::default();
    let mut app = App::new(1_000);
    headless_frame(&ctx, &mut app, screen(), 0.0);
    app.start_edit(0, 0);
    app.editing.as_mut().unwrap().text = "99.0".to_string();
    app.commit_edit().unwrap();
    assert!(app.can_undo());

    let before = app.data.x[0];
    let events = vec![key_event_with_modifiers(egui::Key::Z, egui::Modifiers { command: true, ..Default::default() })];
    headless_frame_with_events(&ctx, &mut app, screen(), 0.1, events);
    assert!(!app.can_undo());
    assert!(app.data.x[0] != before);

    let events = vec![key_event_with_modifiers(egui::Key::Z, egui::Modifiers { command: true, shift: true, ..Default::default() })];
    headless_frame_with_events(&ctx, &mut app, screen(), 0.2, events);
    assert!(app.can_undo());
    assert!((app.data.x[0] - 99.0).abs() < 1e-12);
}

#[test]
fn linked_scatter_histogram_render_selected_rows_without_exclusion() {
    let ctx = egui::Context::default();
    let mut app = App::new(1_000);
    app.select_only(5);
    app.select_only(7); // explicit, replace selection
    headless_frame(&ctx, &mut app, screen(), 0.0);
    assert_eq!(app.frame_stats.selected_points_rendered, 1);
    assert_eq!(app.selected, [7].into_iter().collect());

    // Multi-select: no implicit exclusion — all selected rows render.
    app.clear_selection();
    app.range_select(10, 19);
    headless_frame(&ctx, &mut app, screen(), 0.1);
    assert_eq!(app.frame_stats.selected_points_rendered, 10);
    assert!(app.selected.len() == 10);
}

#[test]
fn accessibility_labels_present_in_output() {
    // Verify that accessibility labels were actually registered by the egui
    // pass: enable egui's debug widget-info capture and collect every
    // `WidgetInfo` label produced during the frame, then check that the
    // expected accessibility labels are present (egui stores these only in
    // debug builds, where widget_info() is meaningful).
    let ctx = egui::Context::default();
    ctx.style_mut(|style| style.debug.show_interactive_widgets = true);
    let mut app = App::new(500);

    let mut labels: Vec<String> = Vec::new();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
        time: Some(0.0),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        app.ui(ctx);
        ctx.viewport(|vp| {
            for (_layer, rects) in vp.this_pass.widgets.layers() {
                for w in rects {
                    if let Some(info) = vp.this_pass.widgets.info(w.id)
                        && let Some(label) = &info.label
                    {
                        labels.push(label.clone());
                    }
                }
            }
        });
    });

    // The labels our app explicitly asks egui to register.
    let expected = [
        "Model status:",
        "Refit the linear model",
        "Selected rows:",
        "Keyboard cursor position",
        "Undo availability",
        "Redo availability",
        "Virtualized data grid",
        "Linked plots",
        "Selection model: explicit row-ID set",
    ];
    for needle in expected {
        assert!(
            labels.iter().any(|l| l.contains(needle)),
            "expected accessibility label containing {needle:?}; got labels: {labels:?}"
        );
    }
    // The column-header widgets are also accessibility-labeled.
    assert!(
        labels.iter().any(|l| l.contains("Column ")),
        "expected column header label; got labels: {labels:?}"
    );

    // Labeling headless output is deterministic enough to bound: at least 10
    // labeled widgets were produced in a single frame.
    assert!(
        labels.len() >= 10,
        "expected >= 10 labeled widgets; got {} ({labels:?})",
        labels.len()
    );
}

#[test]
fn headless_100k_row_frame_latency_over_100_frames() {
    // Measuring raw latency is the point of this test; it is labeled headless
    // CPU / nonrepresentative of GPU wgpu frame pacing in the JSON artifact.
    let mut app = App::new(ROW_COUNT);
    let latencies = r04_desktop_ui::measure_latency(&mut app, 100, 10);
    assert_eq!(latencies.len(), 100);
    let stats = r04_desktop_ui::summarize_latencies(&latencies, 10);
    let out_path = if std::env::var_os("LEAP_UPDATE_RESEARCH_RESULTS").is_some() {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("research")
            .join("results")
            .join("R04")
            .join("egui_headless_results.json")
    } else {
        std::env::temp_dir().join("leap_r04_egui_headless_results.json")
    };
    let json = serde_json::to_string_pretty(&stats).unwrap();
    std::fs::write(&out_path, json).unwrap();

    // Sanity: headless frames complete in a sane time (< 5 s each).
    for &l in &latencies {
        assert!(l < 5000.0, "frame latency {l} ms");
    }
}
