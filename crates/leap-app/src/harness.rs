//! Scriptable UI automation, live state inspection, stability verification,
//! lossless screenshot capture, and frame-by-frame video recording harness for
//! `leap-desktop` (GPL-3.0-or-later).
//!
//! Designed for two jobs:
//! 1. **Automated GUI verification**: drive the live native window through real
//!    workflows, assert frame-to-frame stability (`pixels_per_point`,
//!    `zoom_factor`, `screen_rect`), dump structured state JSON, and capture
//!    lossless PNG screenshots for visual inspection.
//! 2. **Promo & demo video capture**: step through a scripted tour with
//!    `--record-frames <dir>` and stitch with `ffmpeg` (`scripts/record_demo.sh`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

use egui::{ColorImage, Context, Event, UserData, ViewportCommand};
use leap_core::{AnalysisPlatform, RowId, SelectionSet};
use serde::{Deserialize, Serialize};

use crate::launch::LaunchRequest;
use crate::report::GraphLayer;
use crate::workspace::WorkspaceProfile;
use crate::LeapApp;

/// Structured live state snapshot dumped by `dump_state` for verification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiveStateSnapshot {
    pub frame_count: u64,
    pub pixels_per_point: f32,
    pub zoom_factor: f32,
    pub native_pixels_per_point: Option<f32>,
    pub screen_width: f32,
    pub screen_height: f32,
    pub profile: WorkspaceProfile,
    pub high_contrast: bool,
    pub ready: bool,
    pub dataset_name: String,
    pub version: u64,
    pub row_count: usize,
    pub column_count: usize,
    pub selected_count: usize,
    pub excluded_count: usize,
    pub report_nodes: Vec<String>,
    pub launch_open: bool,
    pub graph_builder_open: bool,
    pub is_stale: bool,
    pub has_ols_fit: bool,
    pub last_error: Option<String>,
    #[serde(default)]
    pub open_report_count: usize,
    #[serde(default)]
    pub hidden_count: usize,
    #[serde(default)]
    pub labeled_count: usize,
    #[serde(default)]
    pub table_script_count: usize,
}

/// Top-level JSON scenario file passed via `--script <path>`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Scenario {
    #[serde(default)]
    pub name: String,
    pub steps: Vec<HarnessStep>,
}

/// One deterministic step in a UI automation / promo scenario.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum HarnessStep {
    LoadDemo,
    OpenFile {
        path: String,
    },
    SaveWorkspace {
        path: String,
    },
    OpenWorkspace {
        path: String,
    },
    WaitFrames {
        count: u32,
    },
    SwitchProfile {
        profile: String,
    },
    SetTheme {
        theme: String,
    },
    ToggleHighContrast,
    SelectRows {
        rows: Vec<u64>,
    },
    ClearSelection,
    ExcludeSelected,
    ClearExclusions,
    FitOls {
        x: String,
        y: String,
    },
    OpenLaunchDialog {
        platform: String,
    },
    RunLaunch {
        platform: String,
        #[serde(default)]
        y: Vec<String>,
        #[serde(default)]
        x: Vec<String>,
        #[serde(default)]
        by: Vec<String>,
    },
    CloseDialogs,
    HideSelected,
    UnhideAll,
    LabelSelected,
    RunTableScript {
        id: String,
    },
    TriggerReportAction {
        /// The report action to trigger (e.g. "save_residuals", "save_script_to_table",
        /// "export_svg", "export_json", "toggle_ci_pi").
        ///
        /// NOTE: the brief's example field `action: String` cannot be used here — the
        /// enum serializes with `#[serde(tag = "action")]`, so a field named `action`
        /// conflicts with the internal tag and does not compile ("variant field name
        /// `action` conflicts with internal tag"). The variant therefore uses the
        /// documented alternative name `action_name`; the scenario JSON keeps the
        /// `"action": "trigger_report_action"` tag and an `action_name` field.
        action_name: String,
    },
    DoeMakeTable,
    TileWindows,
    CloseReports,
    /// Open (or close with "none") a G5 engineering workbench tab.
    OpenEngineeringTab { tab: String },
    SetGraphBuilder {
        open: bool,
        #[serde(default)]
        x: Option<String>,
        #[serde(default)]
        y: Option<String>,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        layer: Option<String>,
        #[serde(default)]
        wrap: Option<String>,
        #[serde(default)]
        show_smoother: Option<bool>,
    },
    OpenQuickSearch,
    OpenShortcuts,
    OpenSaveWorkspace,
    AddFormula {
        name: String,
        formula: String,
    },
    EditCell {
        row: usize,
        column: String,
        value: String,
    },
    Undo,
    Redo,
    /// Verify `pixels_per_point`, `zoom_factor`, and `screen_rect` do not drift
    /// or oscillate over `frames` consecutive frames.
    AssertStable {
        frames: u32,
    },
    /// Capture a lossless PNG of the live application framebuffer.
    Screenshot {
        path: String,
    },
    /// Write a structured [`LiveStateSnapshot`] JSON file.
    DumpState {
        path: String,
    },
    Quit,
}

/// Runtime options for wrapping [`LeapApp`] in [`HarnessApp`].
#[derive(Debug, Clone, Default)]
pub struct HarnessOptions {
    pub scenario: Option<Scenario>,
    pub record_frames_dir: Option<PathBuf>,
    pub record_every: u32,
}

struct StabilityWatch {
    remaining: u32,
    baseline_ppp: f32,
    baseline_zoom: f32,
    baseline_w: f32,
    baseline_h: f32,
}

/// `eframe::App` driver wrapping [`LeapApp`] with scripted step execution,
/// screenshot saving, stability checking, and frame-by-frame recording.
pub struct HarnessApp {
    pub app: LeapApp,
    steps: Vec<HarnessStep>,
    step_idx: usize,
    wait_remaining: u32,
    stability: Option<StabilityWatch>,
    pending_screenshot: Option<PathBuf>,
    record_frames_dir: Option<PathBuf>,
    record_every: u32,
    recorded_frames: u64,
    pending_record_frame: Option<PathBuf>,
    frame_count: u64,
    exit_code: Arc<AtomicI32>,
    last_error: Option<String>,
    quitting: bool,
}

impl HarnessApp {
    pub fn new(app: LeapApp, opts: HarnessOptions, exit_code: Arc<AtomicI32>) -> Self {
        let steps = opts.scenario.map(|s| s.steps).unwrap_or_default();
        if let Some(ref dir) = opts.record_frames_dir {
            let _ = std::fs::create_dir_all(dir);
        }
        Self {
            app,
            steps,
            step_idx: 0,
            wait_remaining: 0,
            stability: None,
            pending_screenshot: None,
            record_frames_dir: opts.record_frames_dir,
            record_every: opts.record_every.max(1),
            recorded_frames: 0,
            pending_record_frame: None,
            frame_count: 0,
            exit_code,
            last_error: None,
            quitting: false,
        }
    }

    pub fn load_scenario(path: &Path) -> Result<Scenario, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read scenario {}: {e}", path.display()))?;
        serde_json::from_str(&raw)
            .map_err(|e| format!("invalid scenario JSON {}: {e}", path.display()))
    }

    fn fail(&mut self, ctx: &Context, msg: String) {
        eprintln!("[leap-harness] FAIL: {msg}");
        self.last_error = Some(msg);
        self.exit_code.store(1, Ordering::SeqCst);
        self.quitting = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn handle_screenshot_events(&mut self, ctx: &Context) {
        let images: Vec<Arc<ColorImage>> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    Event::Screenshot { image, .. } => Some(Arc::clone(image)),
                    _ => None,
                })
                .collect()
        });
        for image in images {
            if let Some(path) = self.pending_screenshot.take() {
                if let Err(e) = save_color_image_png(&image, &path) {
                    self.fail(ctx, format!("screenshot {}: {e}", path.display()));
                    return;
                }
                eprintln!(
                    "[leap-harness] saved screenshot {} ({}x{})",
                    path.display(),
                    image.size[0],
                    image.size[1]
                );
            } else if let Some(path) = self.pending_record_frame.take() {
                if let Err(e) = save_color_image_png(&image, &path) {
                    self.fail(ctx, format!("record frame {}: {e}", path.display()));
                    return;
                }
            }
        }
    }

    fn advance_script(&mut self, ctx: &Context) {
        if self.quitting || self.pending_screenshot.is_some() || self.pending_record_frame.is_some()
        {
            return;
        }

        if let Some(ref mut watch) = self.stability {
            let rect = ctx.screen_rect();
            let ppp = ctx.pixels_per_point();
            let zoom = ctx.zoom_factor();
            let drifted = (ppp - watch.baseline_ppp).abs() > 1e-4
                || (zoom - watch.baseline_zoom).abs() > 1e-4
                || (rect.width() - watch.baseline_w).abs() > 0.5
                || (rect.height() - watch.baseline_h).abs() > 0.5;
            if drifted {
                let msg = format!(
                    "UI instability detected on frame {}: baseline (ppp={}, zoom={}, size={}x{}) != current (ppp={}, zoom={}, size={}x{})",
                    self.frame_count,
                    watch.baseline_ppp,
                    watch.baseline_zoom,
                    watch.baseline_w,
                    watch.baseline_h,
                    ppp,
                    zoom,
                    rect.width(),
                    rect.height()
                );
                self.stability = None;
                self.fail(ctx, msg);
                return;
            }
            watch.remaining = watch.remaining.saturating_sub(1);
            if watch.remaining == 0 {
                eprintln!(
                    "[leap-harness] stability OK (ppp={ppp:.3}, zoom={zoom:.3}, size={}x{})",
                    rect.width(),
                    rect.height()
                );
                self.stability = None;
            }
            ctx.request_repaint();
            return;
        }

        if self.wait_remaining > 0 {
            self.wait_remaining -= 1;
            ctx.request_repaint();
            return;
        }

        if self.step_idx >= self.steps.len() {
            return;
        }

        let step = self.steps[self.step_idx].clone();
        self.step_idx += 1;
        self.execute_step(ctx, step);
        ctx.request_repaint();
    }

    fn execute_step(&mut self, ctx: &Context, step: HarnessStep) {
        match step {
            HarnessStep::LoadDemo => {
                if let Err(e) = self.app.load_demo_dataset() {
                    self.fail(ctx, format!("load_demo failed: {e}"));
                }
            }
            HarnessStep::OpenFile { path } => {
                let p = Path::new(&path);
                let res = if p.is_dir() {
                    self.app.reopen_project(p)
                } else if crate::session::is_workspace_file(p) {
                    self.app.open_workspace(p)
                } else {
                    self.app.import_file(p).map(|_| ())
                };
                if let Err(e) = res {
                    self.fail(ctx, format!("open_file {path:?} failed: {e}"));
                }
            }
            HarnessStep::SaveWorkspace { path } => {
                if let Err(e) = self.app.save_workspace(Path::new(&path)) {
                    self.fail(ctx, format!("save_workspace {path:?} failed: {e}"));
                }
            }
            HarnessStep::OpenWorkspace { path } => {
                if let Err(e) = self.app.open_workspace(Path::new(&path)) {
                    self.fail(ctx, format!("open_workspace {path:?} failed: {e}"));
                }
            }
            HarnessStep::WaitFrames { count } => {
                self.wait_remaining = count;
            }
            HarnessStep::SwitchProfile { profile } => match profile.to_lowercase().as_str() {
                "classic" | "classic_workbench" | "classicworkbench" => {
                    self.app.set_profile(WorkspaceProfile::ClassicWorkbench);
                }
                "modern" | "modern_docked" | "moderndocked" => {
                    self.app.set_profile(WorkspaceProfile::ModernDocked);
                }
                other => {
                    self.fail(ctx, format!("unknown workspace profile {other:?}"));
                }
            },
            HarnessStep::SetTheme { theme } => {
                use crate::workspace::ThemeMode;
                match theme.to_lowercase().as_str() {
                    "system" => self.app.workspace_mut().set_theme(ThemeMode::System),
                    "light" => self.app.workspace_mut().set_theme(ThemeMode::Light),
                    "dark" => self.app.workspace_mut().set_theme(ThemeMode::Dark),
                    "high_contrast" | "highcontrast" | "hc" => {
                        self.app.workspace_mut().set_theme(ThemeMode::HighContrast);
                    }
                    other => self.fail(ctx, format!("unknown theme mode {other:?}")),
                }
            }
            HarnessStep::ToggleHighContrast => {
                self.app.workspace_mut().toggle_high_contrast();
            }
            HarnessStep::SelectRows { rows } => {
                let set = SelectionSet::from_ids(rows.into_iter().map(RowId));
                self.app.set_selection(set);
            }
            HarnessStep::ClearSelection => {
                self.app.clear_selection();
            }
            HarnessStep::ExcludeSelected => {
                self.app.exclude_selected();
            }
            HarnessStep::ClearExclusions => {
                self.app.clear_exclusions();
            }
            HarnessStep::FitOls { x, y } => {
                if let Err(e) = self.app.fit_ols(&x, &y) {
                    self.fail(ctx, format!("fit_ols({x}, {y}) failed: {e}"));
                }
            }
            HarnessStep::OpenLaunchDialog { platform } => match parse_platform(&platform) {
                Ok(p) => self.app.open_launch_dialog_public(p),
                Err(e) => self.fail(ctx, e),
            },
            HarnessStep::RunLaunch {
                platform,
                y,
                x,
                by,
            } => match parse_platform(&platform) {
                Ok(p) => {
                    let req = LaunchRequest {
                        platform: p,
                        y,
                        x,
                        by,
                        weight: None,
                        freq: None,
                    };
                    if let Err(e) = self.app.run_launch(req) {
                        self.fail(ctx, format!("run_launch failed: {e}"));
                    }
                }
                Err(e) => self.fail(ctx, e),
            },
            HarnessStep::CloseDialogs => {
                self.app.close_dialogs();
            }
            HarnessStep::HideSelected => {
                self.app.hide_selected();
            }
            HarnessStep::UnhideAll => {
                self.app.unhide_all();
            }
            HarnessStep::LabelSelected => {
                self.app.label_selected();
            }
            HarnessStep::RunTableScript { id } => {
                if let Err(e) = self.app.run_table_script(&id) {
                    self.fail(ctx, format!("run_table_script {id:?} failed: {e}"));
                }
            }
            HarnessStep::TriggerReportAction { action_name: action } => {
                if let Err(e) = self.app.trigger_report_action(&action) {
                    self.fail(ctx, format!("trigger_report_action {action:?} failed: {e}"));
                }
            }
            HarnessStep::DoeMakeTable => {
                if !self.app.doe_make_table() {
                    self.fail(ctx, "doe_make_table failed (no design available)".to_string());
                }
            }
            HarnessStep::TileWindows => {
                self.app.tile_open_reports();
            }
            HarnessStep::CloseReports => {
                self.app.close_all_reports();
            }
            HarnessStep::OpenEngineeringTab { tab } => {
                let known = matches!(
                    tab.to_lowercase().as_str(),
                    "doe" | "quality" | "reliability" | "timeseries" | "bayes" | "plugins"
                        | "time_series" | "time_series_dsp" | "bayesian" | "bayesian_inference"
                        | "plugins_extensions" | "none" | "off" | "close" | "closed"
                );
                if !known {
                    self.fail(ctx, format!("unknown engineering tab {tab:?}"));
                } else {
                    self.app.open_engineering_tab(&tab);
                }
            }
            HarnessStep::SetGraphBuilder {
                open,
                x,
                y,
                color,
                layer,
                wrap,
                show_smoother,
            } => {
                self.app.set_show_graph_builder(open);
                let gb = self.app.graph_builder_mut();
                if x.is_some() {
                    gb.x_col = x;
                }
                if y.is_some() {
                    gb.y_col = y;
                }
                gb.color_col = color;
                if let Some(l) = layer {
                    gb.layer = match l.to_lowercase().as_str() {
                        "line" => GraphLayer::Line,
                        "smooth" => GraphLayer::Smooth,
                        "box" => GraphLayer::Box,
                        "bar" => GraphLayer::Bar,
                        "histogram" => GraphLayer::Histogram,
                        _ => GraphLayer::Scatter,
                    };
                }
                gb.wrap_col = wrap;
                self.app.set_graph_builder_smoother(show_smoother.unwrap_or(false));
            }
            HarnessStep::OpenQuickSearch => {
                self.app.set_quick_search_open(true);
            }
            HarnessStep::OpenShortcuts => {
                self.app.set_shortcuts_open(true);
            }
            HarnessStep::OpenSaveWorkspace => {
                self.app.set_save_workspace_open(true);
            }
            HarnessStep::AddFormula { name, formula } => {
                if let Err(e) = self.app.add_formula_column(&name, &formula) {
                    self.fail(ctx, format!("add_formula {name:?} failed: {e}"));
                }
            }
            HarnessStep::EditCell { row, column, value } => {
                if let Err(e) = self.app.edit_cell(row, &column, &value) {
                    self.fail(ctx, format!("edit_cell({row}, {column}) failed: {e}"));
                }
            }
            HarnessStep::Undo => {
                self.app.undo();
            }
            HarnessStep::Redo => {
                self.app.redo();
            }
            HarnessStep::AssertStable { frames } => {
                let rect = ctx.screen_rect();
                self.stability = Some(StabilityWatch {
                    remaining: frames.max(1),
                    baseline_ppp: ctx.pixels_per_point(),
                    baseline_zoom: ctx.zoom_factor(),
                    baseline_w: rect.width(),
                    baseline_h: rect.height(),
                });
            }
            HarnessStep::Screenshot { path } => {
                let out = PathBuf::from(path);
                if let Some(parent) = out.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                self.pending_screenshot = Some(out);
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::default()));
            }
            HarnessStep::DumpState { path } => {
                let out = PathBuf::from(path);
                if let Some(parent) = out.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                let snap = self
                    .app
                    .live_state_snapshot(ctx, self.frame_count, self.last_error.clone());
                match serde_json::to_string_pretty(&snap) {
                    Ok(json) => {
                        if let Err(e) = std::fs::write(&out, json) {
                            self.fail(ctx, format!("cannot write state {}: {e}", out.display()));
                        }
                    }
                    Err(e) => self.fail(ctx, format!("serialize state failed: {e}")),
                }
            }
            HarnessStep::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }
}

impl eframe::App for HarnessApp {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.frame_count += 1;
        self.handle_screenshot_events(ctx);

        // Render the application UI.
        self.app.render(ctx);

        // Advance scripted steps after the first warm-up frame so viewport size
        // and native DPI have settled.
        if self.frame_count >= 2 {
            self.advance_script(ctx);
        } else if !self.steps.is_empty() || self.record_frames_dir.is_some() {
            ctx.request_repaint();
        }

        // Optional frame-by-frame video capture (skipped while a named
        // screenshot is in flight so events stay paired 1:1).
        if !self.quitting
            && self.pending_screenshot.is_none()
            && self.pending_record_frame.is_none()
            && self.frame_count >= 2
            && self.frame_count % u64::from(self.record_every) == 0
        {
            if let Some(ref dir) = self.record_frames_dir {
                self.recorded_frames += 1;
                let path = dir.join(format!("frame_{:06}.png", self.recorded_frames));
                self.pending_record_frame = Some(path);
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::default()));
            }
        }
        // Keep driving frames until the scenario finishes and all pending
        // screenshots/recorded frames have been flushed.
        let active = !self.quitting
            && (self.pending_screenshot.is_some()
                || self.pending_record_frame.is_some()
                || self.stability.is_some()
                || self.wait_remaining > 0
                || self.step_idx < self.steps.len());
        if active {
            ctx.request_repaint();
        }
    }
}

fn parse_platform(raw: &str) -> Result<AnalysisPlatform, String> {
    match raw.to_lowercase().as_str() {
        "distribution" => Ok(AnalysisPlatform::Distribution),
        "fit_y_by_x" | "fitybyx" | "ols" | "ttest" => Ok(AnalysisPlatform::FitYByX),
        "fit_model" | "fitmodel" | "glm" => Ok(AnalysisPlatform::FitModel),
        "multivariate" | "pca" => Ok(AnalysisPlatform::Multivariate),
        "contingency" => Ok(AnalysisPlatform::Contingency),
        "graph_builder" | "graphbuilder" => Ok(AnalysisPlatform::GraphBuilder),
        other => Err(format!("unknown analysis platform {other:?}")),
    }
}

/// Encode an `egui::ColorImage` to a lossless RGBA PNG file.
pub fn save_color_image_png(image: &ColorImage, path: &Path) -> Result<(), String> {
    let width = u32::try_from(image.size[0]).map_err(|_| "image width overflow")?;
    let height = u32::try_from(image.size[1]).map_err(|_| "image height overflow")?;
    let file = std::fs::File::create(path)
        .map_err(|e| format!("create {}: {e}", path.display()))?;
    let w = std::io::BufWriter::new(file);
    let mut encoder = png::Encoder::new(w, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder
        .write_header()
        .map_err(|e| format!("png header error: {e}"))?;
    let mut rgba = Vec::with_capacity(image.pixels.len() * 4);
    for px in &image.pixels {
        rgba.extend_from_slice(&px.to_array());
    }
    writer
        .write_image_data(&rgba)
        .map_err(|e| format!("png write error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenario_json_roundtrips() {
        let json = r#"{
            "name": "smoke",
            "steps": [
                {"action": "load_demo"},
                {"action": "assert_stable", "frames": 5},
                {"action": "fit_ols", "x": "temperature_c", "y": "yield_pct"},
                {"action": "switch_profile", "profile": "modern"},
                {"action": "screenshot", "path": "out.png"},
                {"action": "dump_state", "path": "state.json"},
                {"action": "quit"}
            ]
        }"#;
        let parsed: Scenario = serde_json::from_str(json).expect("parse scenario");
        assert_eq!(parsed.name, "smoke");
        assert_eq!(parsed.steps.len(), 7);
    }

    #[test]
    fn save_png_writes_valid_signature() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("frame.png");
        let img = ColorImage::new([4, 3], egui::Color32::from_rgb(30, 80, 160));
        save_color_image_png(&img, &path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn hidpi_apply_to_ctx_is_stable_across_frames() {
        let ctx = Context::default();
        let cfg = crate::workspace::WorkspaceConfig::default();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1440.0, 900.0),
        ));
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(2.0);
        let mut ppps = Vec::new();
        let mut zooms = Vec::new();
        for _ in 0..10 {
            let _ = ctx.run(raw.clone(), |ctx| {
                cfg.apply_to_ctx(ctx);
                ppps.push(ctx.pixels_per_point());
                zooms.push(ctx.zoom_factor());
            });
        }
        // Every frame must keep native 2.0 HiDPI scale with zoom 1.0 (zero oscillation).
        for i in 1..ppps.len() {
            assert!(
                (ppps[i] - 2.0).abs() < 1e-4,
                "frame {i} ppp drifted to {}",
                ppps[i]
            );
            assert!(
                (zooms[i] - 1.0).abs() < 1e-4,
                "frame {i} zoom drifted to {}",
                zooms[i]
            );
        }
    }
}
