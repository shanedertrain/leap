//! Leap desktop application — the G3 vertical-slice wiring.
//!
//! Architecture notes (read before extending):
//! - The production `.leap` project format and the immutable-snapshot engine
//!   live in `leap-data` and are built on the `arrow` data engine. This crate
//!   deliberately keeps no direct dependency on `arrow`; the batch is therefore
//!   never named or mutated here. Instead:
//!     - every import is validated and typed through `leap_data::io`
//!       (CSV/Parquet), which also produces the authoritative column metadata,
//!     - cells reach the grid through a stable CSV bridge (the engine's own
//!       export + a plain-text re-parse), which never alters values,
//!     - edits live in the application's authoritative in-memory state,
//!     - persistence rebuilds the batch from the current state through the
//!       same CSV bridge (`leap_data::io::import_csv` of a CSV the application
//!       writes) and saves it through `leap_data::project` — the crash-safe
//!       `.leap` format.
//! - Undo/redo is driven by bounded full-state snapshots in the application;
//!   the versioning audit trail comes from `leap_data::history::History`.
//! - Sort/filter are view operations (they never reorder the underlying rows,
//!   so record identity is invariant across them); edits mutate the underlying rows.
//!
//! Invariants:
//! - `rows` and `ids` are parallel; record identity is the stable import-time
//!   index stored in `ids`.
//! - `history.current_version()` is the application's current dataset version.
//! - The grid and the linked plots always render the same underlying data.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use std::collections::HashMap;

use egui::Context;
use leap_core::{
    AnalysisPlatform, CellValue, ColumnMeta, CompactRowStates, DatasetVersion, EditOp, LeapError,
    ModelingType, RowId, SelectionSet, Units,
};
use leap_data::formula::{FormulaSet, Value as FormulaValue};
use leap_data::history::History;
use leap_data::project::{AnalysisRecord, CrashPoint, Project, ProjectStore, SelectionRecord};
use leap_data::query::SortOrder;
use leap_data::table::ColumnarTable;

pub mod analysis;
pub mod bayes_panel;
pub mod doe_panel;
pub mod gpu_plot;
pub mod grid;
pub mod harness;
pub mod ipc;
pub mod launch;
pub mod plot_export;
pub mod plots;
pub mod plugin_panel;
pub mod quality_panel;
pub mod reliability_panel;
pub mod report;
pub mod session;
pub mod sidebar;
pub mod timeseries_panel;
pub mod updater_ui;
pub mod workspace;

pub use analysis::AnalysisState;
pub use grid::Grid;
pub use plots::{LinkedPlots, ScatterPoint};

pub use doe_panel::DoePanel;
pub use quality_panel::QualityPanel;
pub use reliability_panel::ReliabilityState;
pub use launch::{AnalysisLaunchDialog, LaunchRequest};
pub use report::{default_report_tree, GraphBuilderPanel, ReportAction, ReportActionSink, ReportNode};
pub use sidebar::{Sidebar, SidebarAction, RowCounts};
pub use workspace::{MenuAction, WorkspaceConfig, WorkspaceProfile};

/// Stable identity column appended by the save path (never a grid column).
pub const STABLE_ID_COLUMN: &str = "id";

/// Resolve the documentation landing target.
///
/// When a local offline docs bundle ships next to the executable
/// (`<exe_dir>/docs/index.html` or `<exe_dir>/../share/leap/docs/index.html`)
/// it is used and returned as a `file://` URL (100% offline-safe). Otherwise
/// the canonical HTTPS docs URL is returned.
pub fn documentation_target() -> String {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            for candidate in [
                exe_dir.join("docs").join("index.html"),
                exe_dir.join("..").join("share").join("leap").join("docs").join("index.html"),
            ] {
                if candidate.is_file() {
                    let abs = std::path::absolute(&candidate).unwrap_or(candidate);
                    let abs_str = abs.to_string_lossy().replace('\\', "/");
                    return format!("file://{abs_str}");
                }
            }
        }
    }
    workspace::DOCS_URL.to_string()
}
/// Maximum undo-history depth retained per mutation chain.
pub const MAX_UNDO_DEPTH: usize = 100;
/// Number of bins used for the OLS profiler summary grid.
pub const PROFILER_BINS: usize = 4;

/// Spawn the OS opener for a URL/file path in a fire-and-forget manner.
///
/// Pure `std::process::Command` (never a network crate); errors are ignored
/// by the caller — the status message already shows the URL.
#[allow(unused_variables)]
fn spawn_browser_opener(target: &str) {
    #[cfg(target_os = "linux")]
    let mut cmd = std::process::Command::new("xdg-open");
    #[cfg(target_os = "macos")]
    let mut cmd = std::process::Command::new("open");
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.arg("/C").arg("start").arg("");
        c
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    return;
    cmd.arg(target);
    let _ = cmd.spawn();
}

/// O(1) delta undo/redo entry (never clones multi-million-row datasets).
#[derive(Debug, Clone)]
enum UndoEntry {
    SetCell {
        row: usize,
        col: usize,
        prev_value: CellValue,
        prev_history: History,
    },
    SetColumnMeta {
        col: usize,
        prev_meta: ColumnMeta,
        prev_history: History,
    },
    AddColumn {
        prev_history: History,
    },
    ReplaceTable {
        table: Arc<ColumnarTable>,
        history: History,
    },
}

impl UndoEntry {
    /// Apply this entry to `app` and return the inverse entry for the opposite stack.
    fn apply_and_invert(self, app: &mut LeapApp) -> Self {
        match self {
            UndoEntry::SetCell {
                row,
                col,
                prev_value,
                prev_history,
            } => {
                let current_val = Arc::make_mut(&mut app.table)
                    .set_cell(row, col, prev_value)
                    .unwrap_or(CellValue::Null);
                let old_history = std::mem::replace(&mut app.history, prev_history);
                UndoEntry::SetCell {
                    row,
                    col,
                    prev_value: current_val,
                    prev_history: old_history,
                }
            }
            UndoEntry::SetColumnMeta {
                col,
                prev_meta,
                prev_history,
            } => {
                let current_meta = Arc::make_mut(&mut app.table)
                    .set_column_meta(col, prev_meta.clone())
                    .unwrap_or(prev_meta);
                let old_history = std::mem::replace(&mut app.history, prev_history);
                UndoEntry::SetColumnMeta {
                    col,
                    prev_meta: current_meta,
                    prev_history: old_history,
                }
            }
            UndoEntry::AddColumn { prev_history } => {
                let old_table = Arc::clone(&app.table);
                let old_history = std::mem::replace(&mut app.history, prev_history);
                let _ = Arc::make_mut(&mut app.table).remove_last_column();
                UndoEntry::ReplaceTable {
                    table: old_table,
                    history: old_history,
                }
            }
            UndoEntry::ReplaceTable { table, history } => {
                let old_table = std::mem::replace(&mut app.table, table);
                let old_history = std::mem::replace(&mut app.history, history);
                UndoEntry::ReplaceTable {
                    table: old_table,
                    history: old_history,
                }
            }
        }
    }
}

/// Render a child window as either a true movable native OS viewport
/// (`ctx.show_viewport_immediate`) or an embedded `egui::Window`.
///
/// Automatically falls back to `egui::Window` when `detached == false` or when
/// running under a headless/embedded backend (`ViewportClass::Embedded`).
#[allow(clippy::too_many_arguments)]
fn show_detachable_window<R>(
    ctx: &egui::Context,
    viewport_id: egui::ViewportId,
    window_id: egui::Id,
    title: &str,
    default_size: egui::Vec2,
    default_pos: Option<egui::Pos2>,
    force_pos: bool,
    min_size: egui::Vec2,
    detached: bool,
    open: &mut bool,
    mut add_contents: impl FnMut(&mut egui::Ui, bool) -> R,
) -> Option<R> {
    if !*open {
        return None;
    }
    let mut result: Option<R> = None;
    if detached {
        let mut builder = egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(default_size)
            .with_min_inner_size(min_size);
        if let Some(pos) = default_pos {
            builder = builder.with_position(pos);
        }
        ctx.show_viewport_immediate(viewport_id, builder, |vp_ctx, class| {
            if class == egui::ViewportClass::Embedded {
                let mut win = egui::Window::new(title)
                    .id(window_id)
                    .open(open)
                    .collapsible(false)
                    .resizable(true)
                    .min_size(min_size)
                    .default_size(default_size);
                if let Some(pos) = default_pos {
                    win = if force_pos {
                        win.current_pos(pos)
                    } else {
                        win.default_pos(pos)
                    };
                }
                win.show(vp_ctx, |ui| {
                    result = Some(add_contents(ui, false));
                });
            } else {
                egui::CentralPanel::default().show(vp_ctx, |ui| {
                    result = Some(add_contents(ui, true));
                });
                if vp_ctx.input(|i| i.viewport().close_requested()) {
                    *open = false;
                }
            }
        });
    } else {
        let mut win = egui::Window::new(title)
            .id(window_id)
            .open(open)
            .collapsible(false)
            .resizable(true)
            .min_size(min_size)
            .default_size(default_size);
        if let Some(pos) = default_pos {
            win = if force_pos {
                win.current_pos(pos)
            } else {
                win.default_pos(pos)
            };
        }
        win.show(ctx, |ui| {
            result = Some(add_contents(ui, false));
        });
    }
    result
}

/// Outcome of one role-based launch: title, summary lines and the collapsible
/// report tree the launch populates.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchOutcome {
    pub platform: AnalysisPlatform,
    pub title: String,
    pub summary_lines: Vec<String>,
    /// Collapsible outline tree (one section node per line).
    pub tree: Vec<report::ReportNode>,
}

/// Build a collapsible report tree: a root node with one child per summary line.
fn launch_report_tree(headline: String, lines: &[String]) -> Vec<report::ReportNode> {
    let children: Vec<report::ReportNode> = lines
        .iter()
        .enumerate()
        .map(|(i, line)| report::ReportNode::new(format!("launch.section.{i}"), line.clone()))
        .collect();
    vec![report::ReportNode::new("launch", headline).with_children(children)]
}

/// Which engineering workbench tab is open (None = closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineeringTab {
    Doe,
    Quality,
    Reliability,
    Timeseries,
    Bayes,
    Plugins,
}

impl EngineeringTab {
    pub fn label(self) -> &'static str {
        match self {
            EngineeringTab::Doe => "DOE Workbench",
            EngineeringTab::Quality => "Quality & Process",
            EngineeringTab::Reliability => "Reliability & Survival",
            EngineeringTab::Timeseries => "Time Series & DSP",
            EngineeringTab::Bayes => "Bayesian & Mixed Models",
            EngineeringTab::Plugins => "Plugins & Extensions",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_lowercase().as_str() {
            "doe" | "design_of_experiments" | "doe_workbench" => Some(EngineeringTab::Doe),
            "quality" | "quality_process" | "quality&process" => Some(EngineeringTab::Quality),
            "reliability" | "reliability_survival" | "reliability&survival" => {
                Some(EngineeringTab::Reliability)
            }
            "timeseries" | "time_series" | "time-series" | "time_series_dsp" | "timeseries&dsp" => {
                Some(EngineeringTab::Timeseries)
            }
            "bayes" | "bayesian" | "bayesian_inference" | "bayes_inference" | "bayesian_mixed_models" => {
                Some(EngineeringTab::Bayes)
            }
            "plugins" | "plugin" | "plugins_extensions" | "plugins&extensions" => {
                Some(EngineeringTab::Plugins)
            }
            _ => None,
        }
    }
}

/// Eligible row set used for analysis and plots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Eligibility {
    /// Row indices into `rows`/`ids` that are eligible.
    pub indices: Vec<usize>,
    /// Stable ids of the eligible records.
    pub row_ids: Vec<RowId>,
    /// True when the selection is a non-empty explicit subset of rows.
    pub selected_only: bool,
}

/// Report returned by `fit_ols`, summarizing what the panel will show.
#[derive(Debug, Clone, PartialEq)]
pub struct FitReport {
    /// Number of eligible rows that yielded a finite x/y pair.
    pub n_used: usize,
    /// Total rows eligible for the fit (before finite filtering).
    pub n_eligible: usize,
    /// Number of eligible rows dropped because x/y was missing or non-finite.
    pub n_dropped: usize,
    /// Coefficients (intercept first).
    pub coefficients: Vec<leap_core::CoefficientRow>,
    pub r_squared: f64,
    pub adjusted_r_squared: f64,
    pub residual_sd: f64,
    pub rss: f64,
    pub tss: f64,
    /// True when an explicit selection restricted the fit.
    pub selected_only: bool,
}

/// Monotonic per-process counter for unique demo-registry mount tags.
static PLUGIN_MOUNT_SEQ: AtomicU32 = AtomicU32::new(0);

/// Leap desktop application: the G3 vertical-slice wiring.
///
/// The type is the single authority for import, edits, selections, sorts,
/// filters, fit results and persistence. It is deliberately `!Send`-free and
/// avoids any direct `arrow` dependency (see module docs).
pub struct LeapApp {
    dataset_id: String,
    source_path: Option<PathBuf>,
    table: Arc<ColumnarTable>,
    /// Lazy compatibility cache for legacy external tests calling `app.rows() -> &[Vec<CellValue>]`.
    /// Never populated by internal `leap-app` code; cleared on every table mutation (`sync_grid`).
    legacy_rows_cache: std::sync::OnceLock<Vec<Vec<CellValue>>>,
    history: History,
    undo_stack: Vec<UndoEntry>,
    redo_stack: Vec<UndoEntry>,
    selection: SelectionSet,
    grid: Grid,
    linked: LinkedPlots,
    analysis: AnalysisState,
    x_col: Option<String>,
    y_col: Option<String>,
    saved_analyses: Vec<AnalysisRecord>,
    sort_view: Option<(String, SortOrder)>,
    filter_view: Option<(String, CmpOp, f64)>,
    // ── G4 Alpha wiring ───────────────────────────────────────────────────
    workspace: workspace::WorkspaceConfig,
    sidebar: sidebar::Sidebar,
    report_tree: Vec<report::ReportNode>,
    report_sink: report::ReportActionSink,
    launch_dialog: launch::AnalysisLaunchDialog,
    launch_open: bool,
    graph_builder: report::GraphBuilderPanel,
    show_graph_builder: bool,
    formula_columns: Vec<(String, String)>,
    formula_open: bool,
    formula_name: String,
    formula_src: String,
    summary_open: bool,
    import_open: bool,
    import_path_input: String,
    import_error: Option<String>,
    sidebar_synced_key: (u64, usize, usize),
    last_launch: Option<LaunchOutcome>,
    // ── G5 Engineering Beta wiring ───────────────────────────────────────
    engineering_tab: Option<EngineeringTab>,
    doe_panel: doe_panel::DoePanel,
    quality_panel: quality_panel::QualityPanel,
    reliability_panel: reliability_panel::ReliabilityState,
    // -- G7 Expansion wiring --
    timeseries_panel: timeseries_panel::TimeSeriesPanel,
    bayes_panel: bayes_panel::BayesPanel,
    plugin_panel: plugin_panel::PluginPanel,
    /// Unique per-instance tag for the demo-registry mount path.
    plugins_mount_tag: u32,
    /// Last demo-registry mount failure (if any), surfaced to tests/users.
    last_engineering_mount_error: Option<String>,
    // -- WS1-WS5 upgrades --
    /// Canonical bitset-backed per-row state flags, shared zero-copy via `Arc`
    /// with `sidebar` and `grid`.
    row_states: Arc<CompactRowStates>,
    /// Floating, independently-rendered multi-window reports.
    report_windows: Vec<report::ReportWindow>,
    /// Next report-window id (monotonic, avoids reuse).
    next_report_window_id: u64,
    /// Interactive Graph Builder floating window state.
    interactive_gb: plots::InteractiveGraphBuilder,
    /// Stacking mode for open report windows (cascade or tiled).
    report_layout: ReportLayout,
    /// One-shot flag telling `render_report_windows` to force `current_pos`
    /// so `tile_open_reports()` repositions already-open windows side-by-side.
    report_layout_dirty: bool,
    /// Report window id most recently focused via the quick toolbar.
    focused_report: Option<u64>,
    /// Optional dataset label (e.g. DOE design name) shown in the sidebar.
    dataset_label: Option<String>,
    /// Status line shown in the classic footer.
    status_message: Option<String>,
    /// Quick Search command palette modal (`Ctrl+,`).
    quick_search_open: bool,
    quick_search_query: String,
    /// Keyboard Shortcuts reference modal (`F1` / `Ctrl+/`).
    shortcuts_open: bool,
    shortcuts_filter: String,
    // ── Single-file `.leapw` workspace persistence ───────────────────────
    /// True when the active table comes from the built-in `--demo` generator.
    is_demo_dataset: bool,
    /// Path of the currently associated `.leapw` workspace file (if saved/opened).
    workspace_path: Option<PathBuf>,
    save_workspace_open: bool,
    save_workspace_input: String,
    save_workspace_error: Option<String>,
    missing_dataset_open: bool,
    missing_dataset_workspace_path: Option<PathBuf>,
    missing_dataset_doc: Option<session::WorkspaceFile>,
    missing_dataset_input: String,
    missing_dataset_error: Option<String>,
    // ── Fullscreen Focus & Universal Plot Export ─────────────────────────
    fullscreen_target: Option<FullscreenTarget>,
    export_dialog: plot_export::ExportPlotDialogState,
    // ── Opt-in Local IPC Control Server ──────────────────────────────────
    ipc_server: Option<ipc::IpcServer>,
    // ── In-App Updater & Changelog Viewer ────────────────────────────────
    updater: updater_ui::UpdaterUiState,
}

/// Target currently expanded in Fullscreen Focus mode (`F11` / `Ctrl+Shift+F`, `Esc` to restore).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FullscreenTarget {
    ReportWindow {
        window_id: u64,
    },
    ReportChart {
        window_id: u64,
        chart_key: String,
    },
    GraphBuilder,
    EngineeringTab {
        tab: String,
    },
    EngineeringChart {
        tab: String,
        chart_key: String,
    },
    LinkedPlot {
        chart_key: String,
    },
}

/// Stacking mode for open floating report windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ReportLayout {
    #[default]
    Cascade,
    Tiled,
}

/// Comparison operator for the view filter (numeric only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Gt,
    Lt,
    Gte,
    Lte,
    Eq,
    Ne,
}

impl CmpOp {
    fn eval(&self, value: f64, expected: f64) -> bool {
        match self {
            CmpOp::Gt => value > expected,
            CmpOp::Lt => value < expected,
            CmpOp::Gte => value >= expected,
            CmpOp::Lte => value <= expected,
            CmpOp::Eq => (value - expected).abs() < f64::EPSILON,
            CmpOp::Ne => (value - expected).abs() >= f64::EPSILON,
        }
    }
}

// ── helpers ────────────────────────────────────────────────────────────────

fn parse_report_action(s: &str) -> Option<report::ReportAction> {
    match s.to_lowercase().as_str() {
        "toggle_ci_pi" | "togglecipi" => Some(report::ReportAction::ToggleCiPi),
        "save_residuals" | "saveresiduals" => Some(report::ReportAction::SaveResiduals),
        "save_script_to_table" | "savescripttotable" => Some(report::ReportAction::SaveScriptToTable),
        "export_svg" | "exportsvg" => Some(report::ReportAction::ExportSvg),
        "export_png" | "exportpng" => Some(report::ReportAction::ExportPng),
        "export_json" | "exportjson" => Some(report::ReportAction::ExportJson),
        _ => None,
    }
}

fn platform_str_for(p: AnalysisPlatform) -> &'static str {
    match p {
        AnalysisPlatform::Distribution => "distribution",
        AnalysisPlatform::FitYByX => "fit_y_by_x",
        AnalysisPlatform::FitModel => "fit_model",
        AnalysisPlatform::Multivariate => "multivariate",
        AnalysisPlatform::Contingency => "contingency",
        AnalysisPlatform::GraphBuilder => "graph_builder",
        AnalysisPlatform::DoeDesigner => "doe_designer",
        AnalysisPlatform::SpcControlChart => "quality_spc",
        AnalysisPlatform::ProcessCapability => "process_capability",
        AnalysisPlatform::GageRr => "gage_rr",
        AnalysisPlatform::ReliabilitySurvival => "reliability",
        AnalysisPlatform::MixedModels => "mixed_models",
        AnalysisPlatform::TimeSeriesDsp => "timeseries",
        AnalysisPlatform::BayesianInference => "bayes",
        AnalysisPlatform::PluginRunner => "plugins",
    }
}


impl LeapApp {
    /// Construct a fresh, empty Leap application.
    pub fn new() -> Self {
        Self {
            dataset_id: format!("dataset-{}", random_hex()),
            source_path: None,
            table: Arc::new(ColumnarTable::empty()),
            legacy_rows_cache: std::sync::OnceLock::new(),
            history: History::new(DatasetVersion(1)),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            selection: SelectionSet::new(),
            grid: Grid::new(grid::GridData::default()),
            linked: LinkedPlots::new(),
            analysis: AnalysisState::new(DatasetVersion(1)),
            x_col: None,
            y_col: None,
            saved_analyses: Vec::new(),
            sort_view: None,
            filter_view: None,
            workspace: workspace::WorkspaceConfig::default(),
            sidebar: sidebar::Sidebar::new("no data", 1, Vec::new(), 0),
            report_tree: Vec::new(),
            report_sink: report::ReportActionSink::default(),
            launch_dialog: launch::AnalysisLaunchDialog::new(AnalysisPlatform::Distribution),
            launch_open: false,
            graph_builder: report::GraphBuilderPanel::new(),
            show_graph_builder: false,
            formula_columns: Vec::new(),
            formula_open: false,
            formula_name: String::new(),
            formula_src: String::new(),
            summary_open: false,
            import_open: false,
            import_path_input: String::new(),
            import_error: None,
            sidebar_synced_key: (0, 0, 0),
            last_launch: None,
            engineering_tab: None,
            doe_panel: doe_panel::DoePanel::new(),
            quality_panel: quality_panel::QualityPanel::default(),
            reliability_panel: reliability_panel::ReliabilityState::default(),
            timeseries_panel: timeseries_panel::TimeSeriesPanel::new(),
            bayes_panel: bayes_panel::BayesPanel::new(),
            plugin_panel: plugin_panel::PluginPanel::new(),
            plugins_mount_tag: PLUGIN_MOUNT_SEQ.fetch_add(1, Ordering::Relaxed),
            last_engineering_mount_error: None,
            row_states: Arc::new(CompactRowStates::new(0)),
            report_windows: Vec::new(),
            next_report_window_id: 1,
            interactive_gb: plots::InteractiveGraphBuilder::new(),
            report_layout: ReportLayout::default(),
            report_layout_dirty: false,
            focused_report: None,
            dataset_label: None,
            status_message: None,
            quick_search_open: false,
            quick_search_query: String::new(),
            shortcuts_open: false,
            shortcuts_filter: String::new(),
            is_demo_dataset: false,
            workspace_path: None,
            save_workspace_open: false,
            save_workspace_input: String::new(),
            save_workspace_error: None,
            missing_dataset_open: false,
            missing_dataset_workspace_path: None,
            missing_dataset_doc: None,
            missing_dataset_input: String::new(),
            missing_dataset_error: None,
            fullscreen_target: None,
            export_dialog: plot_export::ExportPlotDialogState::default(),
            ipc_server: None,
            updater: updater_ui::UpdaterUiState::new_inert(),
        }
    }

    /// Read-only access to the in-app updater UI state.
    pub fn updater(&self) -> &updater_ui::UpdaterUiState {
        &self.updater
    }

    /// Mutable access to the in-app updater UI state (for tests and interactive launch).
    pub fn updater_mut(&mut self) -> &mut updater_ui::UpdaterUiState {
        &mut self.updater
    }

    /// Enable startup update checking, stale backup cleanup, and post-update
    /// "What's New" display. Only called by interactive `leap-desktop` launches
    /// (never in headless tests or `--script` harness runs).
    pub fn init_interactive_updater(&mut self, just_updated_from: Option<String>) {
        self.updater.init_interactive(just_updated_from);
        self.workspace
            .set_auto_check_updates(self.updater.prefs.auto_check);
    }

    // ── accessors ─────────────────────────────────────────────────────────

    pub fn title(&self) -> &'static str {
        "LEAP — Linked Exploratory Analysis & Plotting"
    }

    pub fn dataset_id(&self) -> &str {
        &self.dataset_id
    }

    /// The application's current dataset version (history-driven).
    pub fn version(&self) -> DatasetVersion {
        self.history.current_version()
    }

    /// Shared handle to the zero-copy Arrow-backed table.
    pub fn table(&self) -> &Arc<ColumnarTable> {
        &self.table
    }

    /// Shared handle to the compact bitset-backed row states.
    pub fn compact_row_states(&self) -> &Arc<CompactRowStates> {
        &self.row_states
    }

    /// Number of rows in the active dataset (O(1)).
    pub fn row_count(&self) -> usize {
        self.table.row_count()
    }

    /// Latest GPU plot renderer telemetry (Graph Builder or Linked Scatter).
    pub fn gpu_telemetry(&self) -> gpu_plot::GpuPlotTelemetry {
        let gb = self.interactive_gb.gpu_telemetry();
        if gb.gpu_active || gb.vertex_count > 0 {
            return gb;
        }
        self.linked.gpu_telemetry()
    }

    pub fn columns(&self) -> &[ColumnMeta] {
        self.table.columns()
    }

    /// Materialize row-major `CellValue` rows lazily (compatibility helper for legacy tests;
    /// internal `leap-app` paths always read `self.table` directly so this stays empty in production).
    pub fn rows(&self) -> &[Vec<CellValue>] {
        self.legacy_rows_cache
            .get_or_init(|| self.table.to_rows())
            .as_slice()
    }

    /// Stable row identity (import-time row order), parallel to `table` rows.
    pub fn ids(&self) -> &[u64] {
        self.table.ids()
    }

    pub fn source_path(&self) -> Option<&Path> {
        self.source_path.as_deref()
    }

    /// The current explicit selection (never implies exclusion).
    pub fn selection(&self) -> SelectionSet {
        self.selection.clone()
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    pub fn undo_depth(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_depth(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    pub fn linked(&self) -> &LinkedPlots {
        &self.linked
    }

    pub fn analysis(&self) -> &AnalysisState {
        &self.analysis
    }

    pub fn x_col(&self) -> Option<&str> {
        self.x_col.as_deref()
    }

    pub fn y_col(&self) -> Option<&str> {
        self.y_col.as_deref()
    }

    pub fn saved_analyses(&self) -> &[AnalysisRecord] {
        &self.saved_analyses
    }

    pub fn sort_view(&self) -> Option<(String, SortOrder)> {
        self.sort_view.as_ref().map(|(c, o)| (c.clone(), *o))
    }

    /// Current view filter: (column, op, value).
    pub fn filter_view(&self) -> Option<(String, CmpOp, f64)> {
        self.filter_view.as_ref().map(|(c, o, v)| (c.clone(), *o, *v))
    }

    /// True once an import has populated the application.
    pub fn is_ready(&self) -> bool {
        self.table.row_count() > 0
    }

    /// Row indices after view sort+filter (never mutates underlying data).
    pub fn visible_rows(&self) -> Vec<usize> {
        match (&self.sort_view, &self.filter_view) {
            (None, None) => (0..self.table.row_count()).collect(),
            (Some((col, order_dir)), None) => {
                if let Some(col_idx) = self.column_index(col) {
                    self.table.sorted_row_indices(col_idx, *order_dir)
                } else {
                    (0..self.table.row_count()).collect()
                }
            }
            (None, Some((col, op, value))) => {
                if let Some(col_idx) = self.column_index(col) {
                    let limit = *value;
                    let op = *op;
                    self.table
                        .filter_row_indices_numeric(col_idx, |v| op.eval(v, limit))
                } else {
                    (0..self.table.row_count()).collect()
                }
            }
            (Some((sort_col, order_dir)), Some((filter_col, op, value))) => {
                let mut order = if let Some(col_idx) = self.column_index(sort_col) {
                    self.table.sorted_row_indices(col_idx, *order_dir)
                } else {
                    (0..self.table.row_count()).collect()
                };
                if let Some(f_idx) = self.column_index(filter_col) {
                    let limit = *value;
                    let op = *op;
                    order.retain(|&i| {
                        self.table
                            .cell_f64(i, f_idx)
                            .is_some_and(|v| !v.is_nan() && op.eval(v, limit))
                    });
                }
                order
            }
        }
    }

    // ── data operations ───────────────────────────────────────────────────

    /// Import a CSV or Parquet file directly into a zero-copy Arrow [`ColumnarTable`].
    ///
    /// On success the application is fresh at the given version with
    /// undo/redo cleared, the analysis reset and the selection cleared.
    pub fn import_file<P: AsRef<Path>>(&mut self, path: P) -> Result<DatasetVersion, LeapError> {
        let path = path.as_ref().to_path_buf();
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        let outcome = match ext.as_str() {
            "csv" => leap_data::io::import_csv(&path)?,
            "parquet" | "pq" => leap_data::io::import_parquet(&path)?,
            other => {
                return Err(LeapError::InvalidInput(format!(
                    "unsupported import format: {other:?} (expected csv, parquet or pq)"
                )))
            }
        };

        let table = ColumnarTable::from_import_outcome(outcome)?;
        let n_rows = table.row_count();

        self.dataset_id = format!("dataset-{}", &random_hex()[..8]);
        self.source_path = Some(path);
        self.is_demo_dataset = false;
        self.table = Arc::new(table);
        self.history = History::new(DatasetVersion(1));
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.selection = SelectionSet::new();
        self.linked = LinkedPlots::new();
        self.analysis = AnalysisState::new(DatasetVersion(1));
        self.x_col = None;
        self.y_col = None;
        self.saved_analyses.clear();
        self.sort_view = None;
        self.filter_view = None;
        self.dataset_label = None;
        self.row_states = Arc::new(CompactRowStates::new(n_rows));
        self.report_windows.clear();
        self.focused_report = None;
        self.report_layout = ReportLayout::default();
        self.status_message = None;
        self.refresh_sidebar();
        self.report_tree = Vec::new();
        self.report_sink = report::ReportActionSink::default();
        self.formula_columns.clear();
        self.last_launch = None;
        self.sync_grid();
        self.commit_row_states();

        Ok(self.history.current_version())
    }

    /// Assign units / modeling type to one column. Metadata-only edit.
    pub fn assign_column_meta(&mut self, column: &str, new_meta: ColumnMeta) -> Result<(), LeapError> {
        let idx = self.column_index(column).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {column:?}"))
        })?;
        let old = self.table.columns()[idx].clone();
        if old == new_meta {
            return Err(LeapError::InvalidInput("column metadata unchanged".to_string()));
        }
        let op = EditOp::SetColumnMeta {
            col: column.to_string(),
            old: old.clone(),
            new: new_meta.clone(),
        };
        let undo_entry = UndoEntry::SetColumnMeta {
            col: idx,
            prev_meta: old,
            prev_history: self.history.clone(),
        };
        self.undo_stack.push(undo_entry);
        self.redo_stack.clear();
        self.history
            .apply(vec![op])
            .inspect_err(|_| { self.undo_stack.pop(); })?;
        if self.undo_stack.len() > MAX_UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        Arc::make_mut(&mut self.table).set_column_meta(idx, new_meta);
        self.sync_grid();
        Ok(())
    }

    /// Edit one cell. `raw` is the typed input: ints/floats/text/empty (null).
    ///
    /// Returns `false` (no-op) when the cell value is unchanged.
    pub fn edit_cell(&mut self, row_idx: usize, column: &str, raw: &str) -> Result<bool, LeapError> {
        let col_idx = self.column_index(column).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {column:?}"))
        })?;
        if row_idx >= self.table.row_count() {
            return Err(LeapError::InvalidInput(format!(
                "row index {row_idx} out of range ({} rows)",
                self.table.row_count()
            )));
        }
        let old_value = self.table.cell(row_idx, col_idx);
        let new_value = parse_cell_text(raw);
        if old_value == new_value {
            return Ok(false);
        }

        let op = EditOp::SetCell {
            row_id: RowId(self.table.ids()[row_idx]),
            col: column.to_string(),
            old: Some(old_value.clone()),
            new: new_value.clone(),
        };
        let undo_entry = UndoEntry::SetCell {
            row: row_idx,
            col: col_idx,
            prev_value: old_value,
            prev_history: self.history.clone(),
        };
        self.undo_stack.push(undo_entry);
        self.redo_stack.clear();
        self.history
            .apply(vec![op])
            .inspect_err(|_| { self.undo_stack.pop(); })?;
        if self.undo_stack.len() > MAX_UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        Arc::make_mut(&mut self.table).set_cell(row_idx, col_idx, new_value)?;

        // If the edited column is the one the current analysis fitted against,
        // staleness is already derived from the version bump in `history`.
        self.sync_grid();
        Ok(true)
    }

    /// Set the x and y columns used for the linked plots and OLS fit.
    pub fn set_xy(&mut self, x_col: &str, y_col: &str) {
        if self.column_index(x_col).is_some() {
            self.x_col = Some(x_col.to_string());
        }
        if self.column_index(y_col).is_some() {
            self.y_col = Some(y_col.to_string());
        }
    }

    /// Scatter points for the linked plots. Linked plots show every visible
    /// record; the explicit selection only highlights records, it never
    /// excludes records from rendering (no implicit exclusion).
    pub fn plot_points(&self) -> Vec<ScatterPoint> {
        let x_col = self.x_col.as_deref().unwrap_or("x");
        let y_col = self.y_col.as_deref().unwrap_or("y");
        let x_idx = self.column_index(x_col);
        let y_idx = self.column_index(y_col);
        let mut out = Vec::new();
        let (Some(x_idx), Some(y_idx)) = (x_idx, y_idx) else {
            return out;
        };
        let ids = self.table.ids();
        if self.sort_view.is_none() && self.filter_view.is_none() {
            out.reserve(self.table.row_count());
            self.table.for_each_finite_xy(x_idx, y_idx, None, |i, x, y| {
                out.push(ScatterPoint::new(RowId(ids[i]), x, y));
            });
            return out;
        }
        for i in self.visible_rows() {
            if let (Some(x), Some(y)) = (self.table.cell_f64(i, x_idx), self.table.cell_f64(i, y_idx))
                && x.is_finite()
                && y.is_finite()
            {
                out.push(ScatterPoint::new(RowId(ids[i]), x, y));
            }
        }
        out
    }

    /// Replace the selection (never implies exclusion).
    pub fn set_selection(&mut self, sel: SelectionSet) {
        self.selection = sel.clone();
        self.linked.selection = sel.clone();
        self.grid.selection = sel;
        // Mirror selection flags into the row-state canonical set + sidebar
        // (preserving excluded/hidden/labeled flags; excluded rows never selected).
        self.sync_flags_from_selection();
    }

    pub fn clear_selection(&mut self) {
        self.set_selection(SelectionSet::new());
    }

    /// Invert selection (excluding rows stay excluded).
    pub fn invert_selection(&mut self) {
        self.sidebar.invert_selection();
        self.row_states = Arc::clone(self.sidebar.compact_flags());
        self.commit_row_states();
    }

    /// Exclude the selected rows.
    pub fn exclude_selected(&mut self) {
        self.sidebar.exclude_selected();
        self.row_states = Arc::clone(self.sidebar.compact_flags());
        self.commit_row_states();
    }

    /// Clear all exclusion flags.
    pub fn clear_exclusions(&mut self) {
        self.sidebar.clear_exclusions();
        self.row_states = Arc::clone(self.sidebar.compact_flags());
        self.commit_row_states();
    }

    /// Clear all labeled flags.
    pub fn clear_labels(&mut self) {
        self.sidebar.clear_labels();
        self.row_states = Arc::clone(self.sidebar.compact_flags());
        self.commit_row_states();
    }

    /// Sort the view by column (never mutates rows — identity invariant).
    pub fn set_sort_view(&mut self, column: &str, order: SortOrder) {
        if self.column_index(column).is_some() {
            self.sort_view = Some((column.to_string(), order));
        }
    }

    /// Filter the view by a numeric predicate (never mutates rows).
    pub fn set_filter_view(&mut self, column: &str, op: CmpOp, value: f64) {
        if self.column_index(column).is_some() {
            self.filter_view = Some((column.to_string(), op, value));
        }
    }

    pub fn clear_sort(&mut self) {
        self.sort_view = None;
    }

    pub fn clear_filter(&mut self) {
        self.filter_view = None;
    }

    /// Undo the most recent edit batch in O(1). Returns false when nothing is undoable.
    pub fn undo(&mut self) -> bool {
        let Some(entry) = self.undo_stack.pop() else {
            return false;
        };
        let inverse = entry.apply_and_invert(self);
        self.redo_stack.push(inverse);
        self.sync_grid();
        true
    }

    /// Redo the most recently undone edit batch in O(1). Returns false when nothing is redoable.
    pub fn redo(&mut self) -> bool {
        let Some(entry) = self.redo_stack.pop() else {
            return false;
        };
        let inverse = entry.apply_and_invert(self);
        self.undo_stack.push(inverse);
        self.sync_grid();
        true
    }

    // ── derived state ─────────────────────────────────────────────────────

    fn column_index(&self, column: &str) -> Option<usize> {
        self.table.column_index(column)
    }

    fn sync_grid(&mut self) {
        self.legacy_rows_cache = std::sync::OnceLock::new();
        let data = grid::GridData::from_table(Arc::clone(&self.table));
        let mut g = Grid::new(data);
        g.selection = self.selection.clone();
        g.set_compact_row_states(Arc::clone(&self.row_states));
        // cells' raw form is what the editor shows; cursor is always reset on
        // structural change.
        g.cursor = grid::GridCursor::default();
        self.grid = g;
        self.analysis.current_version = self.version();
    }

    /// Eligible rows for analysis and plots: visible (sort/filter) rows that
    /// are explicitly selected when a selection exists.
    pub fn eligible_rows(&self) -> Eligibility {
        let ids = self.table.ids();
        let has_excluded = self.row_states.excluded_count() > 0;
        let visible: Vec<usize> = if has_excluded {
            self.visible_rows()
                .into_iter()
                .filter(|&i| !self.row_states.is_excluded(i))
                .collect()
        } else {
            self.visible_rows()
        };
        if self.selection.is_empty() {
            let row_ids = visible.iter().map(|&i| RowId(ids[i])).collect();
            Eligibility { indices: visible, row_ids, selected_only: false }
        } else {
            let filtered: Vec<usize> = visible
                .into_iter()
                .filter(|&i| self.selection.contains(RowId(ids[i])))
                .collect();
            let row_ids = filtered.iter().map(|&i| RowId(ids[i])).collect();
            Eligibility { indices: filtered, row_ids, selected_only: true }
        }
    }

    /// Numeric columns and their eligible-row values (finite, eligible rows).
    /// Used to table-couple the engineering workbenches.
    pub fn active_numeric_columns(&self) -> Vec<(String, Vec<f64>)> {
        let eligible = self.eligible_rows().indices;
        let mut out = Vec::new();
        for (ci, col) in self.table.columns().iter().enumerate() {
            let vals = self.table.extract_f64_column(ci, &eligible);
            if !vals.is_empty() {
                out.push((col.name.clone(), vals));
            }
        }
        out
    }

    /// Eligible rows with finite (x, y) values — the analysis scope.
    fn eligible_points(&self, x_col: &str, y_col: &str) -> (Vec<f64>, Vec<f64>, Vec<u64>, Vec<usize>) {
        let x_idx = self.column_index(x_col);
        let y_idx = self.column_index(y_col);
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        let mut ids_out = Vec::new();
        let mut indices = Vec::new();
        let (Some(x_idx), Some(y_idx)) = (x_idx, y_idx) else {
            return (xs, ys, ids_out, indices);
        };
        let ids = self.table.ids();
        for i in self.eligible_rows().indices {
            if let (Some(x), Some(y)) = (self.table.cell_f64(i, x_idx), self.table.cell_f64(i, y_idx))
                && x.is_finite()
                && y.is_finite()
            {
                xs.push(x);
                ys.push(y);
                ids_out.push(ids[i]);
                indices.push(i);
            }
        }
        (xs, ys, ids_out, indices)
    }

    /// Fit OLS on the eligible subset and populate the analysis state.
    pub fn fit_ols(&mut self, x_col: &str, y_col: &str) -> Result<FitReport, LeapError> {
        let eligible = self.eligible_rows();
        let (xs, ys, ids, _) = self.eligible_points(x_col, y_col);
        if xs.is_empty() {
            return Err(LeapError::InsufficientData(format!(
                "no eligible rows with numeric ({x_col}, {y_col})"
            )));
        }
        let x_mat: Vec<Vec<f64>> = xs.iter().map(|&x| vec![x]).collect();
        let selected_only = eligible.selected_only;
        let token = leap_core::CancelToken::new();
        let spec = leap_stats::ols::OlsSpec {
            y: &ys,
            x: &x_mat,
            selection: None,
            intercept: true,
            basis: leap_stats::ols::Basis::Linear,
            x_names: Some(&[x_col.to_string()]),
        };
        let stats = leap_stats::ols::fit_ols(&spec, &token)?;

        let version = self.history.current_version();
        let coefficients: Vec<leap_core::CoefficientRow> = stats
            .coefficients
            .iter()
            .map(|c| leap_core::CoefficientRow {
                name: c.name.clone(),
                estimate: c.estimate,
                std_error: c.std_error,
                t_stat: c.t_stat,
                p_value: c.p_value,
            })
            .collect();
        let result = leap_core::OlsResult {
            dataset_version: version,
            n_used: stats.n_used,
            selected_only,
            coefficients,
            r_squared: stats.r_squared,
            residual_sd: stats.residual_sd,
            rss: stats.rss,
            tss: stats.tss,
        };

        // Residual diagnostics (full design matrix with intercept first).
        let design: Vec<Vec<f64>> = xs.iter().map(|&x| vec![1.0, x]).collect();
        let diag_input = leap_stats::diagnostics::DiagnosticsInput {
            row_ids: ids.iter().map(|&id| RowId(id)).collect(),
            y: ys.clone(),
            design,
        };
        let residual_diags = leap_stats::diagnostics::residual_diagnostics(&diag_input)?;
        let diagnostics = diagnostics_from_residual(&residual_diags);

        // Profiler grid: PROFILER_BINS evenly spaced x bins (summary stats).
        let x_min = xs.iter().copied().fold(f64::INFINITY, f64::min);
        let x_max = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let x_mean = xs.iter().sum::<f64>() / xs.len() as f64;
        let x_sxx = xs.iter().map(|&x| (x - x_mean).powi(2)).sum::<f64>();
        let profiler_grid = build_profiler_grid(&xs, &ys, x_col, PROFILER_BINS);

        self.analysis = AnalysisState {
            current_version: version,
            result: Some(result.clone()),
            diagnostics: Some(diagnostics),
            profiler_grid: Some(profiler_grid),
            x_col: x_col.to_string(),
            y_col: y_col.to_string(),
            x_mean,
            x_sxx,
            x_min,
            x_max,
            include_ci: true,
            include_pi: true,
            refit_requested: false,
            banner_present: false,
            profiler_points_rendered: 0,
            last_refit_button_rect: None,
        };
        self.x_col = Some(x_col.to_string());
        self.y_col = Some(y_col.to_string());

        let record = AnalysisRecord {
            id: format!("ols-{}", &random_hex()[..8]),
            kind: "ols".to_string(),
            dataset_version: version,
            spec: serde_json::json!({"x": x_col, "y": y_col, "intercept": true, "basis": "linear"}),
            result: Some(serde_json::to_value(&result).unwrap_or(serde_json::Value::Null)),
        };
        self.saved_analyses.push(record);

        let adjusted_r_squared = analysis::adjusted_r_squared(
            result.r_squared,
            result.n_used,
            result.coefficients.len(),
        )
        .unwrap_or(f64::NAN);

        Ok(FitReport {
            n_used: result.n_used,
            n_eligible: eligible.indices.len(),
            n_dropped: eligible.indices.len().saturating_sub(result.n_used),
            coefficients: result.coefficients.clone(),
            r_squared: result.r_squared,
            adjusted_r_squared,
            residual_sd: result.residual_sd,
            rss: result.rss,
            tss: result.tss,
            selected_only,
        })
    }

    /// True when the displayed result was fitted against an earlier dataset
    /// version (source data or metadata changed since the fit).
    pub fn is_stale(&self) -> bool {
        self.analysis.is_stale()
    }

    // ── G4 Alpha wiring ──────────────────────────────────────────────────

    /// Refresh the sidebar's identity/metadata against current state
    /// (preserves per-row state flags and scripts by stable row index).
    fn refresh_sidebar(&mut self) {
        self.ensure_row_states();
        let name = self
            .dataset_label
            .clone()
            .or_else(|| {
                self.source_path
                    .as_ref()
                    .and_then(|p| p.file_stem())
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| "no data".to_string());
        let old_note = self.sidebar.note.clone();
        let old_scripts = self.sidebar.scripts.clone();
        let version = self.version().0;
        let columns = self.table.columns().to_vec();
        let row_count = self.table.row_count();
        let flags = Arc::clone(&self.row_states);
        let mut new_sidebar =
            sidebar::Sidebar::new(name, version, columns, row_count).with_compact_flags(flags);
        new_sidebar.note = old_note;
        new_sidebar.scripts = old_scripts;
        self.sidebar = new_sidebar;
    }

    /// Resize the compact bitset row-state store to match the table length.
    fn ensure_row_states(&mut self) {
        let n = self.table.row_count();
        if self.row_states.len() != n {
            Arc::make_mut(&mut self.row_states).resize(n);
        }
    }

    /// Mirror the canonical `row_states` into the 3-pane sidebar, the grid
    /// gutter and the selection sets in O(1) Arc clones + O(N/64) selection extraction.
    fn commit_row_states(&mut self) {
        self.ensure_row_states();
        let set = self.row_states.to_selection_set(self.table.ids());
        self.selection = set.clone();
        self.linked.selection = set.clone();
        self.grid.selection = set;
        self.grid.set_compact_row_states(Arc::clone(&self.row_states));
        self.sidebar.set_compact_flags(Arc::clone(&self.row_states));
    }

    /// After an explicit selection change (grid click, brush, harness step),
    /// sync the selected bits of `row_states` (excluded rows never hold selected).
    fn sync_flags_from_selection(&mut self) {
        self.ensure_row_states();
        Arc::make_mut(&mut self.row_states).apply_selection_set(&self.selection, self.table.ids());
        self.grid.set_compact_row_states(Arc::clone(&self.row_states));
        self.sidebar.set_compact_flags(Arc::clone(&self.row_states));
    }

    // ── workspace profiles ──────────────────────────────────────────────

    /// The active workspace configuration (ADR-0006 dual profile).
    pub fn workspace(&self) -> &workspace::WorkspaceConfig {
        &self.workspace
    }

    /// Mutable access to workspace configuration (harness / settings).
    pub fn workspace_mut(&mut self) -> &mut workspace::WorkspaceConfig {
        &mut self.workspace
    }

    /// Show or hide the Graph Builder panel.
    pub fn set_show_graph_builder(&mut self, open: bool) {
        self.show_graph_builder = open;
    }

    /// Open the role-based launch dialog for `platform`.
    pub fn open_launch_dialog_public(&mut self, platform: AnalysisPlatform) {
        self.open_launch_dialog(platform);
    }

    /// Close all open modal dialogs.
    pub fn close_dialogs(&mut self) {
        self.launch_open = false;
        self.formula_open = false;
        self.summary_open = false;
        self.import_open = false;
        self.quick_search_open = false;
        self.shortcuts_open = false;
        self.save_workspace_open = false;
    }

    /// Load a built-in deterministic 48-row engineering demo dataset
    /// (`process_yield`) 100% offline so users, tests, and promo recordings
    /// can explore LEAP immediately.
    pub fn load_demo_dataset(&mut self) -> Result<(), LeapError> {
        let csv_tmp = temp_file("leap-demo");
        let mut csv = String::from(
            "temperature_c,pressure_bar,catalyst,batch,yield_pct,defect_flag,defect_count\n",
        );
        let catalysts = ["Alpha", "Beta", "Gamma"];
        let batches = ["B1", "B2", "B3", "B4"];
        for i in 0..48usize {
            let temp = 150.0 + (i % 12) as f64 * 5.0;
            let press = 2.0 + (i / 12) as f64 * 0.75;
            let cat = catalysts[i % catalysts.len()];
            let batch = batches[(i / 3) % batches.len()];
            let cat_bonus = match cat {
                "Alpha" => 0.0,
                "Beta" => 3.4,
                _ => -1.8,
            };
            let ripple = ((i as f64 * 1.37).sin()) * 1.45;
            let yield_pct = 58.0 + 0.16 * (temp - 150.0) + 2.8 * (press - 2.0) + cat_bonus + ripple;
            let defect_flag = if yield_pct < 66.5 { 1 } else { 0 };
            let defect_count = ((78.0 - yield_pct).max(0.0) / 4.5).round() as i64;
            csv.push_str(&format!(
                "{temp:.1},{press:.2},{cat},{batch},{yield_pct:.3},{defect_flag},{defect_count}\n"
            ));
        }
        std::fs::write(&csv_tmp, csv)
            .map_err(|e| LeapError::Storage(format!("cannot write demo CSV: {e}")))?;
        let res = self.import_file(&csv_tmp);
        let _ = std::fs::remove_file(&csv_tmp);
        res?;
        self.source_path = Some(PathBuf::from("process_yield_demo.csv"));
        self.is_demo_dataset = true;
        for col in Arc::make_mut(&mut self.table).columns_mut() {
            match col.name.as_str() {
                "temperature_c" => col.units = Units::new("C"),
                "pressure_bar" => col.units = Units::new("bar"),
                "yield_pct" => col.units = Units::new("%"),
                "catalyst" | "batch" | "defect_flag" => col.modeling_type = ModelingType::Nominal,
                _ => {}
            }
        }
        self.x_col = Some("temperature_c".to_string());
        self.y_col = Some("yield_pct".to_string());
        self.sync_grid();
        // Seed the 3-pane sidebar with 3 clickable table scripts (clean-room).
        let y_col = self.y_col.clone().unwrap_or_else(|| "yield_pct".to_string());
        let x_col = self.x_col.clone().unwrap_or_else(|| "temperature_c".to_string());
        let scripts = vec![
            sidebar::TableScript {
                id: "script-distribution".to_string(),
                label: "Distribution (y)".to_string(),
                kind: "distribution".to_string(),
                payload_json: serde_json::json!({"platform":"distribution","y":[y_col]}).to_string(),
            },
            sidebar::TableScript {
                id: "script-fit-y-by-x".to_string(),
                label: "Fit Y by X (y vs x)".to_string(),
                kind: "fit_y_by_x".to_string(),
                payload_json: serde_json::json!({"platform":"fit_y_by_x","y":[y_col],"x":[x_col]}).to_string(),
            },
            sidebar::TableScript {
                id: "script-graph-builder".to_string(),
                label: "Graph Builder (y vs x)".to_string(),
                kind: "graph_builder".to_string(),
                payload_json: serde_json::json!({"platform":"graph_builder","x":[x_col],"y":[y_col]}).to_string(),
            },
        ];
        self.sidebar.set_scripts(scripts);
        self.refresh_sidebar();
        self.sidebar_synced_key = (
            self.version().0,
            self.table.row_count(),
            self.table.column_count(),
        );
        Ok(())
    }

    /// Capture a structured snapshot of live UI + data state for automated
    /// verification harnesses.
    pub fn live_state_snapshot(
        &self,
        ctx: &Context,
        frame_count: u64,
        last_error: Option<String>,
    ) -> harness::LiveStateSnapshot {
        let rect = ctx.screen_rect();
        let gpu = self.gpu_telemetry();
        harness::LiveStateSnapshot {
            frame_count,
            pixels_per_point: ctx.pixels_per_point(),
            zoom_factor: ctx.zoom_factor(),
            native_pixels_per_point: ctx.native_pixels_per_point(),
            screen_width: rect.width(),
            screen_height: rect.height(),
            profile: self.workspace.profile,
            high_contrast: self.workspace.high_contrast,
            ready: self.is_ready(),
            dataset_name: self.sidebar.dataset_name.clone(),
            version: self.version().0,
            row_count: self.table.row_count(),
            column_count: self.table.column_count(),
            selected_count: self.row_states.selected_count().max(self.selection.len()),
            excluded_count: self.row_states.excluded_count(),
            report_nodes: self.report_tree.iter().map(|n| n.title.clone()).collect(),
            launch_open: self.launch_open,
            graph_builder_open: self.show_graph_builder,
            is_stale: self.is_stale(),
            has_ols_fit: self.analysis.result.is_some(),
            last_error,
            open_report_count: self.report_windows.iter().filter(|w| w.open).count(),
            hidden_count: self.row_states.hidden_count(),
            labeled_count: self.row_states.labeled_count(),
            table_script_count: self.sidebar.scripts.len(),
            table_heap_bytes: self.table.estimated_heap_bytes(),
            row_states_heap_bytes: self.row_states.estimated_heap_bytes(),
            gpu_active: gpu.gpu_active,
            gpu_vram_bytes: gpu.vram_bytes,
            gpu_upload_ms: gpu.last_upload_ms,
        }
    }

    /// Flip between ClassicWorkbench and ModernDocked.
    pub fn toggle_profile(&mut self) {
        self.workspace.cycle_profile();
    }

    /// Set the workspace profile explicitly.
    pub fn set_profile(&mut self, profile: workspace::WorkspaceProfile) {
        self.workspace.profile = profile;
    }

    // ── sidebar / report / graph builder ────────────────────────────────

    /// Convenience accessor for the floating report windows.
    pub fn report_windows(&self) -> &Vec<report::ReportWindow> {
        &self.report_windows
    }

    /// Materialize per-row state flags (compatibility helper for tests;
    /// internal hot paths always use [`Self::compact_row_states`]).
    pub fn row_states(&self) -> Vec<leap_core::RowStateFlags> {
        self.row_states.to_vec()
    }

    /// Whether the Graph Builder floating window is shown.
    pub fn is_graph_builder_open(&self) -> bool {
        self.show_graph_builder
    }

    /// The currently focused report window id (if any).
    pub fn focused_report(&self) -> Option<u64> {
        self.focused_report
    }

    /// Focus an open report window by id (or clear focus with `None`).
    pub fn set_focused_report(&mut self, window_id: Option<u64>) {
        self.focused_report = window_id;
    }

    /// Switch floating report windows back to cascaded stacking.
    pub fn cascade_open_reports(&mut self) {
        self.report_layout = ReportLayout::Cascade;
        self.report_layout_dirty = true;
    }

    /// Attach an opt-in local IPC control server to this [`LeapApp`] instance.
    pub fn attach_ipc(&mut self, server: ipc::IpcServer) {
        self.ipc_server = Some(server);
    }

    /// Drain pending local IPC commands and complete any pending viewport screenshot.
    pub fn drain_ipc(&mut self, ctx: &Context) {
        let Some(mut server) = self.ipc_server.take() else {
            return;
        };
        server.bind_context(ctx);
        server.handle_screenshot_events(ctx);
        let pending = server.try_recv_all();
        for cmd in pending {
            if let Some(shot) = ipc::execute_ipc_command(self, ctx, cmd.request, &cmd.reply) {
                server.set_pending_screenshot(shot);
            }
            ctx.request_repaint();
        }
        self.ipc_server = Some(server);
    }

    /// Number of open floating report windows.
    pub fn open_report_count(&self) -> usize {
        self.report_windows.iter().filter(|w| w.open).count()
    }

    pub fn sidebar(&self) -> &sidebar::Sidebar {
        &self.sidebar
    }

    pub fn report_tree(&self) -> &[report::ReportNode] {
        &self.report_tree
    }

    pub fn graph_builder(&self) -> &report::GraphBuilderPanel {
        &self.graph_builder
    }

    pub fn graph_builder_mut(&mut self) -> &mut report::GraphBuilderPanel {
        &mut self.graph_builder
    }

    pub fn launch_dialog(&self) -> &launch::AnalysisLaunchDialog {
        &self.launch_dialog
    }

    /// Replace the launch dialog state outright (tests / embedding).
    pub fn set_launch_dialog(&mut self, dialog: launch::AnalysisLaunchDialog) {
        self.launch_dialog = dialog;
    }

    /// Mutable access to the 3-pane sidebar.
    pub fn sidebar_mut(&mut self) -> &mut sidebar::Sidebar {
        &mut self.sidebar
    }

    /// Replace the sidebar's per-row state flags (aligned by stable row index).
    /// Sidebar metadata (name, version, columns, note) is preserved.
    pub fn set_sidebar_flags(&mut self, flags: Vec<leap_core::RowStateFlags>) {
        self.row_states = Arc::new(CompactRowStates::from_vec(&flags));
        self.commit_row_states();
    }

    pub fn launch_dialog_mut(&mut self) -> &mut launch::AnalysisLaunchDialog {
        &mut self.launch_dialog
    }

    pub fn last_launch(&self) -> Option<&LaunchOutcome> {
        self.last_launch.as_ref()
    }

    pub fn formula_columns(&self) -> &[(String, String)] {
        &self.formula_columns
    }

    /// Create a formula column computed from existing data columns
    /// (deterministic, offline, via `leap_data::formula`).
    pub fn add_formula_column(&mut self, name: &str, formula: &str) -> Result<(), LeapError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(LeapError::InvalidInput("formula column name is empty".to_string()));
        }
        if name == STABLE_ID_COLUMN {
            return Err(LeapError::InvalidInput(format!(
                "formula column name {name:?} is reserved"
            )));
        }
        if self.column_index(name).is_some() {
            return Err(LeapError::InvalidInput(format!(
                "column {name:?} already exists"
            )));
        }
        let set = FormulaSet::build(&[(name.to_string(), formula.to_string())]).map_err(|e| {
            LeapError::FormulaError(format!("invalid formula: {e}"))
        })?;
        let dep_cols: Vec<(String, usize)> = set
            .required_data_columns()
            .into_iter()
            .map(|dep| {
                let idx = self.column_index(dep).ok_or_else(|| {
                    LeapError::InvalidInput(format!("unknown column {dep:?} in formula"))
                })?;
                Ok((dep.to_string(), idx))
            })
            .collect::<Result<Vec<_>, LeapError>>()?;

        let n_rows = self.table.row_count();
        let mut opt_vals: Vec<Option<f64>> = Vec::with_capacity(n_rows);
        let mut any_bool = false;
        let mut raw_cells: Vec<CellValue> = Vec::new();

        for r in 0..n_rows {
            let mut env = HashMap::with_capacity(dep_cols.len());
            for (dep_name, col_idx) in &dep_cols {
                let value = match self.table.cell_f64(r, *col_idx) {
                    Some(n) if n.is_finite() => FormulaValue::Number(n),
                    _ => FormulaValue::Missing,
                };
                env.insert(dep_name.clone(), value);
            }
            let evaluated = set.evaluate(name, &env).map_err(|e| {
                LeapError::FormulaError(format!("formula evaluation failed: {e}"))
            })?;
            match evaluated {
                FormulaValue::Number(n) => {
                    if any_bool {
                        raw_cells.push(CellValue::Float(n));
                    } else {
                        opt_vals.push(Some(n));
                    }
                }
                FormulaValue::Missing => {
                    if any_bool {
                        raw_cells.push(CellValue::Null);
                    } else {
                        opt_vals.push(None);
                    }
                }
                FormulaValue::Bool(b) => {
                    if !any_bool {
                        any_bool = true;
                        raw_cells = opt_vals
                            .drain(..)
                            .map(|v| v.map(CellValue::Float).unwrap_or(CellValue::Null))
                            .collect();
                    }
                    raw_cells.push(CellValue::Text(b.to_string()));
                }
            }
        }
        let meta = ColumnMeta {
            name: name.to_string(),
            modeling_type: if any_bool {
                ModelingType::Nominal
            } else {
                ModelingType::Continuous
            },
            units: Units::none(),
            nullable: true,
        };
        if !any_bool {
            Arc::make_mut(&mut self.table).add_numeric_column(meta, opt_vals)?;
        } else {
            let mut cols = self.table.columns().to_vec();
            cols.push(meta);
            let mut rows = self.table.to_rows();
            for (i, row) in rows.iter_mut().enumerate() {
                row.push(raw_cells[i].clone());
            }
            let new_table = ColumnarTable::from_rows(cols, &rows, self.table.ids().to_vec())?;
            self.table = Arc::new(new_table);
        }
        self.formula_columns.push((name.to_string(), formula.to_string()));
        self.sidebar.columns = self.table.columns().to_vec();
        self.sync_grid();
        Ok(())
    }

    /// Run the analysis launch dialog's request and wire the result into a
    /// collapsible report tree.
    pub fn launch_analysis(&mut self) -> Result<LaunchOutcome, LeapError> {
        let request = self.launch_dialog.request().ok_or_else(|| {
            LeapError::InvalidInput("launch dialog is not valid — missing required roles".to_string())
        })?;
        self.run_launch(request)
    }

    /// Execute one role-based launch and populate the report tree.
    pub fn run_launch(&mut self, request: LaunchRequest) -> Result<LaunchOutcome, LeapError> {
        let platform = request.platform;
        let (title, lines) = self.execute_launch(&request)?;
        let visual = self
            .build_visual(&request)
            .unwrap_or_else(|_| report::ReportVisual::TextOnly { lines: lines.clone() });
        let tree = launch_report_tree(title.clone(), &lines);
        let outcome = LaunchOutcome {
            platform,
            title: title.clone(),
            summary_lines: lines,
            tree: tree.clone(),
        };
        self.report_tree = tree.clone();
        self.report_sink = report::ReportActionSink::default();
        self.last_launch = Some(outcome.clone());
        // Append a real, floating report window (cascaded position).
        let id = self.next_report_window_id;
        self.next_report_window_id += 1;
        let window = report::ReportWindow::new(
            id,
            title,
            platform,
            Some(request),
            tree.clone(),
            visual,
        );
        self.report_windows.push(window);
        Ok(outcome)
    }

    /// Eligible single-column values paired with stable row ids.
    fn eligible_col_with_ids(&self, col: &str) -> Vec<(RowId, f64)> {
        let mut out = Vec::new();
        let Some(idx) = self.column_index(col) else { return out };
        let ids = self.table.ids();
        for &i in &self.eligible_rows().indices {
            if let Some(v) = self.table.cell_f64(i, idx)
                && v.is_finite()
            {
                out.push((RowId(ids[i]), v));
            }
        }
        out
    }

    /// Build a real structured visual payload for the floating report window.
    fn build_visual(&self, request: &LaunchRequest) -> Result<report::ReportVisual, LeapError> {
        match request.platform {
            AnalysisPlatform::Distribution => {
                let y = request.y.first().ok_or_else(|| {
                    LeapError::InvalidInput("Distribution launch requires a y column".to_string())
                })?;
                let values = self.eligible_col_with_ids(y);
                let raw: Vec<f64> = values.iter().map(|&(_, v)| v).collect();
                if raw.len() < 2 {
                    return Err(LeapError::InsufficientData("need >= 2 finite values for distribution".to_string()));
                }
                let q = leap_stats::distribution::empirical_quantiles(&raw)?;
                let mean = raw.iter().sum::<f64>() / raw.len() as f64;
                let var = raw.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / (raw.len() - 1) as f64;
                let sd = var.max(0.0).sqrt();
                let min = raw.iter().copied().fold(f64::INFINITY, f64::min);
                let max = raw.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let moments = vec![
                    ("n".to_string(), raw.len().to_string()),
                    ("Mean".to_string(), format!("{mean:.4}")),
                    ("StdDev".to_string(), format!("{sd:.4}")),
                    ("Min".to_string(), format!("{min:.4}")),
                    ("Max".to_string(), format!("{max:.4}")),
                ];
                Ok(report::ReportVisual::Distribution {
                    col: y.clone(),
                    values,
                    quantiles: vec![
                        ("p5".to_string(), q.p5),
                        ("p25".to_string(), q.p25),
                        ("p50".to_string(), q.p50),
                        ("p75".to_string(), q.p75),
                        ("p95".to_string(), q.p95),
                    ],
                    moments,
                })
            }
            AnalysisPlatform::FitYByX => {
                if request.by.is_empty() {
                    self.build_fit_y_by_x_visual(request)
                } else {
                    Err(LeapError::InvalidInput("t-test visual not supported yet".to_string()))
                }
            }
            AnalysisPlatform::FitModel => self.build_fit_model_visual(request),
            AnalysisPlatform::Multivariate => self.build_multivariate_visual(request),
            AnalysisPlatform::Contingency => self.build_contingency_visual(request),
            _ => Err(LeapError::InvalidInput("no visual for this launch".to_string())),
        }
    }

    fn build_fit_y_by_x_visual(&self, request: &LaunchRequest) -> Result<report::ReportVisual, LeapError> {
        let x = request.x.first().ok_or_else(|| {
            LeapError::InvalidInput("Fit Y by X launch requires an x column".to_string())
        })?;
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("Fit Y by X launch requires a y column".to_string())
        })?;
        let (xs, ys, ids, _) = self.eligible_points(x, y);
        if xs.len() < 3 {
            return Err(LeapError::InsufficientData("need >= 3 finite (x, y) points".to_string()));
        }
        let x_mat: Vec<Vec<f64>> = xs.iter().map(|&v| vec![v]).collect();
        let token = leap_core::CancelToken::new();
        let stats = leap_stats::ols::fit_ols(
            &leap_stats::ols::OlsSpec {
                y: &ys,
                x: &x_mat,
                selection: None,
                intercept: true,
                basis: leap_stats::ols::Basis::Linear,
                x_names: Some(&[x.clone()]),
            },
            &token,
        )?;
        let n = xs.len();
        let x_mean = xs.iter().sum::<f64>() / n as f64;
        let x_sxx = xs.iter().map(|&v| (v - x_mean).powi(2)).sum::<f64>();
        let y_mean = ys.iter().sum::<f64>() / n as f64;
        let y_var = ys.iter().map(|&v| (v - y_mean).powi(2)).sum::<f64>();
        let slope = if x_sxx > 0.0 {
            xs.iter().zip(ys.iter()).map(|(&a, &b)| (a - x_mean) * (b - y_mean)).sum::<f64>() / x_sxx
        } else {
            0.0
        };
        let intercept = y_mean - slope * x_mean;
        // ANOVA from total / residual SS.
        let tss = y_var;
        let rss = (tss - (slope * slope * x_sxx)).max(0.0);
        let ss_reg = (tss - rss).max(0.0);
        let df_reg = 1usize;
        let df_res = n.saturating_sub(2);
        let ms_reg = if df_reg > 0 { ss_reg / df_reg as f64 } else { f64::NAN };
        let ms_res = if df_res > 0 { rss / df_res as f64 } else { f64::NAN };
        let f_stat = if ms_res.is_finite() && ms_res > 0.0 { ms_reg / ms_res } else { f64::NAN };
        let anova = vec![
            ["Regression".to_string(), format!("{ss_reg:.4}"), df_reg.to_string(), format!("{ms_reg:.4}"), format!("{f_stat:.2}")],
            ["Residual".to_string(), format!("{rss:.4}"), df_res.to_string(), format!("{ms_res:.4}"), String::new()],
        ];
        let mut params = Vec::new();
        for c in &stats.coefficients {
            params.push([
                c.name.clone(),
                format!("{:.4}", c.estimate),
                format!("{:.4}", c.std_error),
                format!("{:.2}", c.t_stat),
                format!("{:.4}", c.p_value),
            ]);
        }
        let points: Vec<(RowId, f64, f64)> = ids.iter().zip(xs.iter()).zip(ys.iter()).map(|((&id, &xx), &yy)| (RowId(id), xx, yy)).collect();
        let summary = vec![
            ("n".to_string(), n.to_string()),
            ("R²".to_string(), format!("{:.4}", stats.r_squared)),
            ("Residual SD".to_string(), format!("{:.4}", stats.residual_sd)),
            ("Slope".to_string(), format!("{:.4}", slope)),
            ("Intercept".to_string(), format!("{:.4}", intercept)),
        ];
        Ok(report::ReportVisual::FitYByX {
            x_col: x.clone(),
            y_col: y.clone(),
            points,
            intercept,
            slope,
            x_mean,
            x_sxx,
            residual_sd: stats.residual_sd,
            n_used: stats.n_used,
            summary,
            anova,
            params,
        })
    }

    fn build_fit_model_visual(&self, request: &LaunchRequest) -> Result<report::ReportVisual, LeapError> {
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("GLM launch requires a y column".to_string())
        })?;
        if request.x.is_empty() {
            return Err(LeapError::InvalidInput("GLM launch requires at least one x column".to_string()));
        }
        let y_idx = self.column_index(y).ok_or_else(|| LeapError::InvalidInput(format!("unknown column {y:?}")))?;
        let x_idxs: Vec<usize> = request.x.iter().map(|c| self.column_index(c)).collect::<Option<Vec<_>>>()
            .ok_or_else(|| LeapError::InvalidInput(format!("unknown column among x: {:?}", request.x)))?;
        let mut ys = Vec::new();
        let mut design: Vec<Vec<f64>> = Vec::new();
        let mut row_ids: Vec<RowId> = Vec::new();
        let ids = self.table.ids();
        for &i in &self.eligible_rows().indices {
            let yval = self.table.cell_f64(i, y_idx);
            let mut xrow = Vec::with_capacity(x_idxs.len());
            let mut ok = true;
            for &xi in &x_idxs {
                match self.table.cell_f64(i, xi) {
                    Some(v) if v.is_finite() => xrow.push(v),
                    _ => { ok = false; break; }
                }
            }
            if ok {
                if let Some(v) = yval {
                    if v.is_finite() {
                        ys.push(v);
                        design.push(xrow);
                        row_ids.push(RowId(ids[i]));
                    }
                }
            }
        }
        if ys.is_empty() {
            return Err(LeapError::InsufficientData("no eligible rows with finite (y, x)".to_string()));
        }
        let all_binary = ys.iter().all(|v| *v == 0.0 || *v == 1.0);
        let all_counts = ys.iter().all(|v| *v >= 0.0 && v.fract() == 0.0);
        let family = if all_binary {
            leap_stats::glm::Family::Binomial
        } else if all_counts {
            leap_stats::glm::Family::Poisson
        } else {
            return Err(LeapError::InvalidInput("GLM launch accepts binary (0/1) or non-negative integer y".to_string()));
        };
        let x_names = request.x.clone();
        let token = leap_core::CancelToken::new();
        let spec = leap_stats::glm::GlmSpec {
            y: &ys,
            x: &design,
            selection: None,
            intercept: true,
            family,
            x_names: Some(&x_names),
            max_iter: 100,
            tol: 1e-6,
        };
        let res = leap_stats::glm::fit_glm(&spec, &token)?;
        let mut fitted: Vec<(RowId, f64)> = Vec::with_capacity(res.predicted.len());
        let mut actual: Vec<f64> = Vec::with_capacity(res.predicted.len());
        let mut residuals: Vec<f64> = Vec::with_capacity(res.predicted.len());
        for (j, &p) in res.predicted.iter().enumerate() {
            let idx = res.predicted_indices.get(j).copied().unwrap_or(j);
            let id = row_ids.get(idx).cloned().unwrap_or(RowId(0));
            let a = ys.get(idx).copied().unwrap_or(f64::NAN);
            fitted.push((id, p));
            actual.push(a);
            residuals.push(a - p);
        }
        let summary = vec![
            ("family".to_string(), format!("{:?}", res.family)),
            ("n".to_string(), res.n_used.to_string()),
            ("AIC".to_string(), format!("{:.2}", res.aic)),
            ("BIC".to_string(), format!("{:.2}", res.bic)),
            ("deviance".to_string(), format!("{:.4}", res.deviance_residual)),
        ];
        let params: Vec<[String; 5]> = res
            .coefficients
            .iter()
            .map(|c| [
                c.name.clone(),
                format!("{:.4}", c.estimate),
                format!("{:.4}", c.std_error),
                format!("{:.2}", c.z_stat),
                format!("{:.4}", c.p_value),
            ])
            .collect();
        Ok(report::ReportVisual::FitModel {
            y_col: y.clone(),
            fitted,
            actual,
            residuals,
            summary,
            params,
        })
    }

    fn build_multivariate_visual(&self, request: &LaunchRequest) -> Result<report::ReportVisual, LeapError> {
        if request.y.len() < 2 {
            return Err(LeapError::InvalidInput("Multivariate (PCA) requires at least two Y columns".to_string()));
        }
        let indices = self.eligible_rows().indices;
        let ids = self.table.ids();
        let mut cols: Vec<Vec<f64>> = Vec::with_capacity(request.y.len());
        for v in &request.y {
            let idx = self.column_index(v).ok_or_else(|| LeapError::InvalidInput(format!("unknown column {v:?}")))?;
            let mut col = Vec::with_capacity(indices.len());
            for &i in &indices {
                col.push(self.table.cell_f64(i, idx).unwrap_or(f64::NAN));
            }
            cols.push(col);
        }
        let res = leap_stats::multivariate::pca(&cols, leap_stats::multivariate::PcaMode::Standardized)?;
        let corr = leap_stats::multivariate::correlation_matrix(&cols)
            .map(|m| m.r)
            .unwrap_or_else(|_| Vec::new());
        let mut scores: Vec<(RowId, f64, f64)> = Vec::new();
        // PCA drops rows with NaN; scores align with the surviving rows of the
        // pre-processed (NaN-dropped) matrix — align approximately by skipping
        // rows that have any non-finite value.
        let mut surviving: Vec<usize> = Vec::new();
        for (j, &i) in indices.iter().enumerate() {
            let all_finite = cols.iter().all(|c| c.get(j).is_some_and(|&v| v.is_finite()));
            if all_finite {
                surviving.push(i);
            }
        }
        for (k, &i) in surviving.iter().enumerate() {
            let s = res.scores.get(k);
            let p1 = s.map(|v| v.first().copied().unwrap_or(0.0)).unwrap_or(0.0);
            let p2 = s.map(|v| v.get(1).copied().unwrap_or(0.0)).unwrap_or(0.0);
            scores.push((RowId(ids[i]), p1, p2));
        }
        Ok(report::ReportVisual::Multivariate {
            labels: request.y.clone(),
            corr_matrix: corr,
            eigenvalues: res.eigenvalues.clone(),
            scores,
        })
    }

    fn build_contingency_visual(&self, request: &LaunchRequest) -> Result<report::ReportVisual, LeapError> {
        let y = request.y.first().ok_or_else(|| LeapError::InvalidInput("Contingency launch requires a y column".to_string()))?;
        let x = request.x.first().ok_or_else(|| LeapError::InvalidInput("Contingency launch requires an x column".to_string()))?;
        let y_idx = self.column_index(y).ok_or_else(|| LeapError::InvalidInput(format!("unknown column {y:?}")))?;
        let x_idx = self.column_index(x).ok_or_else(|| LeapError::InvalidInput(format!("unknown column {x:?}")))?;
        let mut counts: HashMap<(String, String), usize> = HashMap::new();
        for i in self.eligible_rows().indices {
            let xl = self.table.cell_text(i, x_idx).unwrap_or_default();
            let yl = self.table.cell_text(i, y_idx).unwrap_or_default();
            if xl.is_empty() || yl.is_empty() { continue; }
            *counts.entry((xl, yl)).or_insert(0) += 1;
        }
        if counts.is_empty() {
            return Err(LeapError::InsufficientData("no eligible rows with labels for contingency table".to_string()));
        }
        let mut x_labels: Vec<String> = counts.keys().map(|(x, _)| x.clone()).collect();
        x_labels.sort(); x_labels.dedup();
        let mut y_labels: Vec<String> = counts.keys().map(|(_, y)| y.clone()).collect();
        y_labels.sort(); y_labels.dedup();
        let mut matrix = vec![vec![0usize; y_labels.len()]; x_labels.len()];
        for (i, x) in x_labels.iter().enumerate() {
            for (j, yl) in y_labels.iter().enumerate() {
                matrix[i][j] = counts.get(&(x.clone(), yl.clone())).copied().unwrap_or(0);
            }
        }
        let n_total: usize = matrix.iter().map(|r| r.iter().sum::<usize>()).sum();
        let mut stats: Vec<(String, String)> = vec![
            ("n".to_string(), n_total.to_string()),
            ("table".to_string(), format!("{} x {}", x_labels.len(), y_labels.len())),
        ];
        let matrix_f: Vec<Vec<f64>> = matrix.iter().map(|r| r.iter().map(|&v| v as f64).collect()).collect();
        if let Ok(table) = leap_stats::contingency::ContingencyTable::new(matrix_f) {
            if let Ok(chi) = table.chi_square() {
                stats.push(("Chi^2".to_string(), format!("{:.4}", chi.statistic)));
                stats.push(("df".to_string(), format!("{:.1}", chi.df)));
                stats.push(("p".to_string(), format!("{:.4}", chi.p_value)));
            }
        }
        Ok(report::ReportVisual::Contingency {
            x_col: x.clone(),
            y_col: y.clone(),
            x_levels: x_labels,
            y_levels: y_labels,
            counts: matrix,
            stats,
        })
    }

    fn eligible_f64(&self, col: &str) -> Result<Vec<f64>, LeapError> {
        let idx = self.column_index(col).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {col:?}"))
        })?;
        let eligible = self.eligible_rows().indices;
        Ok(self.table.extract_f64_column(idx, &eligible))
    }

    fn execute_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        match request.platform {
            AnalysisPlatform::Distribution => self.execute_distribution(request),
            AnalysisPlatform::FitYByX => {
                if request.by.is_empty() {
                    self.execute_ols_launch(request)
                } else {
                    self.execute_ttest_launch(request)
                }
            }
            AnalysisPlatform::FitModel => self.execute_glm_launch(request),
            AnalysisPlatform::Multivariate => self.execute_pca_launch(request),
            AnalysisPlatform::Contingency => self.execute_contingency_launch(request),
            AnalysisPlatform::GraphBuilder => Err(LeapError::InvalidInput(
                "Graph Builder is not an analysis launcher".to_string(),
            )),
            AnalysisPlatform::DoeDesigner => Err(LeapError::InvalidInput(
                "DOE Designer is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::SpcControlChart => Err(LeapError::InvalidInput(
                "SPC Control Chart is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::ProcessCapability => Err(LeapError::InvalidInput(
                "Process Capability is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::GageRr => Err(LeapError::InvalidInput(
                "Gage R&R is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::ReliabilitySurvival => Err(LeapError::InvalidInput(
                "Reliability / Survival is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::MixedModels => Err(LeapError::InvalidInput(
                "Mixed Models is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::TimeSeriesDsp => Err(LeapError::InvalidInput(
                "Time Series / DSP is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::BayesianInference => Err(LeapError::InvalidInput(
                "Bayesian Inference is not an analysis launcher yet".to_string(),
            )),
            AnalysisPlatform::PluginRunner => Err(LeapError::InvalidInput(
                "Plugin Runner is not an analysis launcher yet".to_string(),
            )),
        }
    }

    fn execute_distribution(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("Distribution launch requires a y column".to_string())
        })?;
        let data = self.eligible_f64(y)?;
        let fit = leap_stats::distribution::fit_normal(&data)?;
        let mut lines = vec![format!("n = {}", fit.n)];
        if let leap_stats::distribution::FittedParams::Normal { mean, sd } = fit.params {
            lines.push(format!("mean = {mean:.4}"));
            lines.push(format!("sd = {sd:.4}"));
        }
        lines.push(format!("AIC = {:.2}", fit.aic));
        lines.push(format!("BIC = {:.2}", fit.bic));
        if let Ok(ad) = leap_stats::distribution::anderson_darling_normality(&data) {
            lines.push(format!(
                "Anderson-Darling A² = {:.4} (p = {:.4})",
                ad.adjusted_statistic, ad.p_value
            ));
        }
        Ok((format!("Distribution — {y}"), lines))
    }

    fn execute_ols_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        let x = request.x.first().ok_or_else(|| {
            LeapError::InvalidInput("Fit Y by X launch requires an x column".to_string())
        })?;
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("Fit Y by X launch requires a y column".to_string())
        })?;
        // In-memory fit only: the G3-tested `fit_ols` path stays untouched here.
        let (xs, ys, _, _) = self.eligible_points(x, y);
        if xs.is_empty() {
            return Err(LeapError::InsufficientData(format!(
                "no eligible rows with numeric ({x}, {y})"
            )));
        }
        let x_mat: Vec<Vec<f64>> = xs.iter().map(|&v| vec![v]).collect();
        let token = leap_core::CancelToken::new();
        let stats = leap_stats::ols::fit_ols(
            &leap_stats::ols::OlsSpec {
                y: &ys,
                x: &x_mat,
                selection: None,
                intercept: true,
                basis: leap_stats::ols::Basis::Linear,
                x_names: Some(&[x.clone()]),
            },
            &token,
        )?;
        let mut lines = vec![
            format!("n = {}", stats.n_used),
            format!("R² = {:.4}", stats.r_squared),
            format!("residual SD = {:.4}", stats.residual_sd),
        ];
        for c in &stats.coefficients {
            lines.push(format!("{} = {:.4} ± {:.4}", c.name, c.estimate, c.std_error));
        }
        Ok((format!("Fit Y by X — {y} vs {x}"), lines))
    }

    fn execute_ttest_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("t-test launch requires a y column".to_string())
        })?;
        let by = request.by.first().ok_or_else(|| {
            LeapError::InvalidInput("t-test launch requires a By split column".to_string())
        })?;
        let y_idx = self.column_index(y).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {y:?}"))
        })?;
        let by_idx = self.column_index(by).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {by:?}"))
        })?;
        let mut groups: HashMap<String, Vec<Option<f64>>> = HashMap::new();
        for i in self.eligible_rows().indices {
            let label = self.table.cell_text(i, by_idx).unwrap_or_default();
            if label.is_empty() {
                continue;
            }
            let yval = self.table.cell_f64(i, y_idx);
            groups.entry(label).or_default().push(yval);
        }
        if groups.len() != 2 {
            return Err(LeapError::InvalidInput(format!(
                "t-test requires exactly two groups over {by:?}, found {:?}",
                groups.keys().cloned().collect::<Vec<_>>()
            )));
        }
        let mut keys: Vec<String> = groups.keys().cloned().collect();
        keys.sort();
        let a = groups.remove(&keys[0]).unwrap();
        let b = groups.remove(&keys[1]).unwrap();
        let res = leap_stats::ttest::two_sample_ttest(
            &a,
            &b,
            false,
            0.05,
            leap_stats::ttest::Alternative::TwoSided,
        )?;
        let df = res.df.unwrap_or(f64::NAN);
        let lines = vec![
            format!("group {}: n = {}", keys[0], res.n),
            format!("group {}: n = {}", keys[1], b.iter().filter(|v| v.is_some()).count()),
            format!("t = {:.4}, df = {df:.1}", res.t),
            format!("p = {:.4}", res.p_value),
            format!("Cohen's d = {:.3}", res.cohens_d.unwrap_or(f64::NAN)),
        ];
        Ok((format!("t-test — {y} by {by}"), lines))
    }

    fn execute_glm_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("GLM launch requires a y column".to_string())
        })?;
        if request.x.is_empty() {
            return Err(LeapError::InvalidInput("GLM launch requires at least one x column".to_string()));
        }
        let y_idx = self.column_index(y).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {y:?}"))
        })?;
        let x_idxs: Vec<usize> = request
            .x
            .iter()
            .map(|c| self.column_index(c))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                LeapError::InvalidInput(format!(
                    "unknown column among x: {:?}",
                    request.x
                ))
            })?;
        let mut ys = Vec::new();
        let mut design: Vec<Vec<f64>> = Vec::new();
        for i in self.eligible_rows().indices {
            let yval = self.table.cell_f64(i, y_idx);
            let mut xrow = Vec::with_capacity(x_idxs.len());
            let mut ok = true;
            for &xi in &x_idxs {
                match self.table.cell_f64(i, xi) {
                    Some(v) if v.is_finite() => xrow.push(v),
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                if let Some(v) = yval {
                    if v.is_finite() {
                        ys.push(v);
                        design.push(xrow);
                    }
                }
            }
        }
        if ys.is_empty() {
            return Err(LeapError::InsufficientData("no eligible rows with finite (y, x)".to_string()));
        }
        let all_binary = ys.iter().all(|v| *v == 0.0 || *v == 1.0);
        let all_counts = ys.iter().all(|v| *v >= 0.0 && v.fract() == 0.0);
        let family = if all_binary {
            leap_stats::glm::Family::Binomial
        } else if all_counts {
            leap_stats::glm::Family::Poisson
        } else {
            return Err(LeapError::InvalidInput(
                "GLM launch accepts a binary (0/1) or non-negative integer y column; use Fit Y by X for OLS".to_string(),
            ));
        };
        let x_names: Vec<String> = request.x.clone();
        let token = leap_core::CancelToken::new();
        let spec = leap_stats::glm::GlmSpec {
            y: &ys,
            x: &design,
            selection: None,
            intercept: true,
            family,
            x_names: Some(&x_names),
            max_iter: 100,
            tol: 1e-6,
        };
        let res = leap_stats::glm::fit_glm(&spec, &token)?;
        let mut lines = vec![
            format!("family = {:?}", res.family),
            format!("n = {} (excluded missing = {})", res.n_used, res.n_excluded_missing),
            format!("AIC = {:.2}", res.aic),
            format!("BIC = {:.2}", res.bic),
            format!("deviance = {:.4}", res.deviance_residual),
        ];
        for c in &res.coefficients {
            lines.push(format!("{} = {:.4} (SE {:.4})", c.name, c.estimate, c.std_error));
        }
        Ok((format!("Fit Model — GLM ({y})"), lines))
    }

    fn execute_pca_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        if request.y.len() < 2 {
            return Err(LeapError::InvalidInput(
                "Multivariate (PCA) requires at least two Y columns".to_string(),
            ));
        }
        let indices = self.eligible_rows().indices;
        let mut cols: Vec<Vec<f64>> = Vec::with_capacity(request.y.len());
        for v in &request.y {
            let idx = self.column_index(v).ok_or_else(|| {
                LeapError::InvalidInput(format!("unknown column {v:?}"))
            })?;
            let mut col = Vec::with_capacity(indices.len());
            for &i in &indices {
                col.push(self.table.cell_f64(i, idx).unwrap_or(f64::NAN));
            }
            cols.push(col);
        }
        let res = leap_stats::multivariate::pca(&cols, leap_stats::multivariate::PcaMode::Standardized)?;
        let mut lines = vec![
            format!("n = {}", res.scores.len()),
            format!("components = {}", res.eigenvalues.len()),
        ];
        for (i, (eigenvalue, ratio)) in res
            .eigenvalues
            .iter()
            .zip(res.explained_variance_ratio.iter())
            .enumerate()
        {
            let cumulative = res.cumulative_variance.get(i).copied().unwrap_or(f64::NAN);
            lines.push(format!(
                "PC{}: λ = {:.4}, variance = {:.1}%, cumulative = {:.1}%",
                i + 1,
                eigenvalue,
                ratio * 100.0,
                cumulative * 100.0
            ));
        }
        Ok((format!("Multivariate — PCA ({})", request.y.join(", ")), lines))
    }

    fn execute_contingency_launch(&self, request: &LaunchRequest) -> Result<(String, Vec<String>), LeapError> {
        let y = request.y.first().ok_or_else(|| {
            LeapError::InvalidInput("Contingency launch requires a y column".to_string())
        })?;
        let x = request.x.first().ok_or_else(|| {
            LeapError::InvalidInput("Contingency launch requires an x column".to_string())
        })?;
        let y_idx = self.column_index(y).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {y:?}"))
        })?;
        let x_idx = self.column_index(x).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown column {x:?}"))
        })?;
        let mut counts: HashMap<(String, String), f64> = HashMap::new();
        for i in self.eligible_rows().indices {
            let xl = self.table.cell_text(i, x_idx).unwrap_or_default();
            let yl = self.table.cell_text(i, y_idx).unwrap_or_default();
            if xl.is_empty() || yl.is_empty() {
                continue;
            }
            *counts.entry((xl, yl)).or_insert(0.0) += 1.0;
        }
        if counts.is_empty() {
            return Err(LeapError::InsufficientData("no eligible rows with labels for contingency table".to_string()));
        }
        let mut x_labels: Vec<String> = counts.keys().map(|(x, _)| x.clone()).collect();
        x_labels.sort();
        x_labels.dedup();
        let mut y_labels: Vec<String> = counts.keys().map(|(_, y)| y.clone()).collect();
        y_labels.sort();
        y_labels.dedup();
        let mut matrix = vec![vec![0.0; y_labels.len()]; x_labels.len()];
        for (i, x) in x_labels.iter().enumerate() {
            for (j, y) in y_labels.iter().enumerate() {
                matrix[i][j] = counts.get(&(x.clone(), y.clone())).copied().unwrap_or(0.0);
            }
        }
        let table = leap_stats::contingency::ContingencyTable::new(matrix)
            .map_err(|e| LeapError::InvalidInput(format!("contingency table invalid: {e}")))?;
        let nn: f64 = table.row_totals().iter().sum();
        let mut lines = vec![
            format!("n = {:.0}", nn),
            format!("table = {} × {}", x_labels.len(), y_labels.len()),
        ];
        if let Ok(chi) = table.chi_square() {
            lines.push(format!("χ² = {:.4}, df = {:.1}, p = {:.4}", chi.statistic, chi.df, chi.p_value));
        }
        Ok((format!("Contingency — {x} × {y}"), lines))
    }

    /// Map the active graph-builder spec to a deterministic SVG export.
    /// Export the active table to a real CSV file.
    pub fn export_csv(&self, path: &Path) -> Result<(), LeapError> {
        let mut out = String::new();
        let cols = self.table.columns();
        out.push_str(&cols.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(","));
        out.push('\n');
        let n_rows = self.table.row_count();
        let n_cols = cols.len();
        for r in 0..n_rows {
            for c in 0..n_cols {
                if c > 0 {
                    out.push(',');
                }
                match self.table.cell(r, c) {
                    CellValue::Float(n) => out.push_str(&format!("{n}")),
                    CellValue::Int(n) => out.push_str(&format!("{n}")),
                    CellValue::Text(t) => out.push_str(&t),
                    CellValue::Null => {}
                }
            }
            out.push('\n');
        }
        std::fs::write(path, out).map_err(|e| {
            LeapError::Storage(format!("cannot write CSV {}: {e}", path.display()))
        })?;
        Ok(())
    }

    pub fn export_graph_svg(&self, path: &Path) -> Result<(), LeapError> {
        let spec = self.graph_builder.build_spec();
        let x_name = spec.x_col.clone().ok_or_else(|| {
            LeapError::InvalidInput("Graph Builder: assign an X column first".to_string())
        })?;
        let y_name = spec.y_col.clone().ok_or_else(|| {
            LeapError::InvalidInput("Graph Builder: assign a Y column first".to_string())
        })?;
        let x_idx = self.column_index(&x_name).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown X column {x_name:?}"))
        })?;
        let y_idx = self.column_index(&y_name).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown Y column {y_name:?}"))
        })?;
        let eligible = self.eligible_rows().indices;
        let mut x_vals: Vec<f64> = Vec::with_capacity(eligible.len());
        let mut y_vals: Vec<f64> = Vec::with_capacity(eligible.len());
        for &i in &eligible {
            x_vals.push(self.table.cell_f64(i, x_idx).unwrap_or(f64::NAN));
            y_vals.push(self.table.cell_f64(i, y_idx).unwrap_or(f64::NAN));
        }
        let mut data = leap_plot::builder::GraphData::new()
            .numeric(x_name.clone(), x_vals)
            .numeric(y_name.clone(), y_vals);
        if let Some(color) = &spec.color_col {
            let ci = self.column_index(color).ok_or_else(|| {
                LeapError::InvalidInput(format!("unknown color column {color:?}"))
            })?;
            let labels: Vec<String> = eligible
                .iter()
                .map(|&i| self.table.cell_text(i, ci).unwrap_or_default())
                .collect();
            data = data.categorical(color.clone(), labels);
        }
        if let Some(wrap) = &spec.wrap_col {
            let wi = self.column_index(wrap).ok_or_else(|| {
                LeapError::InvalidInput(format!("unknown wrap column {wrap:?}"))
            })?;
            let labels: Vec<String> = eligible
                .iter()
                .map(|&i| self.table.cell_text(i, wi).unwrap_or_default())
                .collect();
            data = data.categorical(wrap.clone(), labels);
        }
        let layer = match spec.layer {
            report::GraphLayer::Scatter => leap_core::GraphLayer::Scatter,
            report::GraphLayer::Line => leap_core::GraphLayer::Line,
            report::GraphLayer::Smooth => leap_core::GraphLayer::Smooth,
            report::GraphLayer::Box => leap_core::GraphLayer::Box,
            report::GraphLayer::Bar => leap_core::GraphLayer::Bar,
            report::GraphLayer::Histogram => leap_core::GraphLayer::Histogram,
        };
        let lspec = leap_plot::builder::GraphSpec {
            title: format!("{x_name} vs {y_name}"),
            x: x_name.clone(),
            y: Some(y_name.clone()),
            color: spec.color_col.clone(),
            size: None,
            wrap: spec.wrap_col.clone(),
            overlay: None,
            layers: vec![layer],
            show_legend: true,
        };
        let options = leap_plot::builder::GraphExportOptions::default();
        let svg = leap_plot::builder::render_graph_svg(&lspec, &data, &options).map_err(|e| {
            LeapError::InvalidInput(format!("graph svg render failed: {e}"))
        })?;
        std::fs::write(path, svg).map_err(|e| {
            LeapError::Storage(format!("cannot write SVG {}: {e}", path.display()))
        })?;
        Ok(())
    }

    // ── G5 engineering workbench ───────────────────────────────────────────

    pub fn engineering_tab(&self) -> Option<EngineeringTab> {
        self.engineering_tab
    }

    pub fn doe_panel(&self) -> &doe_panel::DoePanel {
        &self.doe_panel
    }

    pub fn quality_panel(&self) -> &quality_panel::QualityPanel {
        &self.quality_panel
    }

    pub fn reliability_panel(&self) -> &reliability_panel::ReliabilityState {
        &self.reliability_panel
    }

    pub fn quality_panel_mut(&mut self) -> &mut quality_panel::QualityPanel {
        &mut self.quality_panel
    }

    pub fn reliability_panel_mut(&mut self) -> &mut reliability_panel::ReliabilityState {
        &mut self.reliability_panel
    }

    pub fn doe_panel_mut(&mut self) -> &mut doe_panel::DoePanel {
        &mut self.doe_panel
    }

    pub fn timeseries_panel(&self) -> &timeseries_panel::TimeSeriesPanel {
        &self.timeseries_panel
    }

    pub fn timeseries_panel_mut(&mut self) -> &mut timeseries_panel::TimeSeriesPanel {
        &mut self.timeseries_panel
    }

    pub fn bayes_panel(&self) -> &bayes_panel::BayesPanel {
        &self.bayes_panel
    }

    pub fn bayes_panel_mut(&mut self) -> &mut bayes_panel::BayesPanel {
        &mut self.bayes_panel
    }

    pub fn plugin_panel(&self) -> &plugin_panel::PluginPanel {
        &self.plugin_panel
    }

    pub fn plugin_panel_mut(&mut self) -> &mut plugin_panel::PluginPanel {
        &mut self.plugin_panel
    }

    /// Err (if any) from the most recent demo-registry mount in
    /// [`open_engineering_tab`](Self::open_engineering_tab). Surfaced so the
    /// acceptance path cannot silently no-op.
    pub fn last_engineering_mount_error(&self) -> Option<&str> {
        self.last_engineering_mount_error.as_deref()
    }

    /// Open (or close with "none") an engineering tab. When opening, the
    /// Quality panel is re-fed from the live dataset's first numeric column
    /// (demo presets are retained when no numeric column exists).
    pub fn open_engineering_tab(&mut self, tab: &str) {
        let key = tab.trim().to_lowercase();
        if key == "none" || key == "off" || key == "close" || key == "closed" {
            self.engineering_tab = None;
            return;
        }
        let Some(tab) = EngineeringTab::parse(&key) else { return };
        self.engineering_tab = Some(tab);
        if tab == EngineeringTab::Quality {
            self.sync_quality_panel_from_dataset();
        }
        if tab == EngineeringTab::Plugins && self.plugin_panel.plugins.is_empty() {
            // Mount the deterministic demo registry (intentionally untrusted)
            // so the panel is renderable and inspectable out of the box.
            // Each app instance gets its own isolated registry directory so
            // parallel tests/users never race on the same files.
            let tag = format!("app-{}", self.plugins_mount_tag);
            let dir = plugin_panel::demo_registry_root_with_tag(&tag);
            if let Err(e) = self.plugin_panel.refresh_registry(&dir) {
                self.last_engineering_mount_error = Some(e.clone());
                self.plugin_panel.set_status_message(format!("Demo registry mount failed: {e}"));
            } else {
                self.last_engineering_mount_error = None;
            }
        }
    }

    /// Reset the three engineering panels to their built-in demo presets.
    pub fn load_engineering_demo_presets(&mut self) {
        self.doe_panel = doe_panel::DoePanel::new();
        self.quality_panel = quality_panel::QualityPanel::default();
        self.reliability_panel = reliability_panel::ReliabilityState::default();
        self.timeseries_panel = timeseries_panel::TimeSeriesPanel::new();
        self.bayes_panel = bayes_panel::BayesPanel::new();
        self.plugin_panel = plugin_panel::PluginPanel::new();
    }

    /// Copy the first numeric dataset column into the Quality panel's
    /// SPC / capability value lists (no-op when there is no numeric column).
    fn sync_quality_panel_from_dataset(&mut self) {
        let mut vals: Option<Vec<f64>> = None;
        let all_idx: Vec<usize> = (0..self.table.row_count()).collect();
        for ci in 0..self.table.column_count() {
            let col = self.table.extract_f64_column(ci, &all_idx);
            if col.len() >= 3 {
                vals = Some(col);
                break;
            }
        }
        if let Some(v) = vals {
            self.quality_panel.spc_values = v.clone();
            self.quality_panel.capability_values = v;
        }
    }

    // ── menu dispatch ─────────────────────────────────────────────────────

    /// Apply a top menu action (opens dialogs / toggles panels). The workspace
    /// bar itself already cycles the profile / high-contrast state, so those
    /// are no-ops here.
    pub fn dispatch_menu_action(&mut self, action: MenuAction) {
        match action {
            MenuAction::LoadDemoData => {
                let _ = self.load_demo_dataset();
            }
            MenuAction::ImportFile => {
                self.import_open = true;
                self.import_error = None;
            }
            MenuAction::SaveWorkspace => {
                if let Some(path) = self.workspace_path.clone() {
                    if let Err(e) = self.save_workspace(&path) {
                        self.save_workspace_open = true;
                        self.save_workspace_input = path.display().to_string();
                        self.save_workspace_error = Some(e.to_string());
                    }
                } else {
                    self.open_save_workspace_dialog();
                }
            }
            MenuAction::SaveWorkspaceAs => {
                self.open_save_workspace_dialog();
            }
            MenuAction::Distribution => self.open_launch_dialog(AnalysisPlatform::Distribution),
            MenuAction::FitYByX => self.open_launch_dialog(AnalysisPlatform::FitYByX),
            MenuAction::FitModel => self.open_launch_dialog(AnalysisPlatform::FitModel),
            MenuAction::Multivariate => self.open_launch_dialog(AnalysisPlatform::Multivariate),
            MenuAction::Contingency => self.open_launch_dialog(AnalysisPlatform::Contingency),
            MenuAction::GraphBuilder => self.show_graph_builder = !self.show_graph_builder,
            MenuAction::ToggleSidebar => {} // workspace.apply_event handles it
            MenuAction::ToggleToolbar => {}
            MenuAction::ToggleDetachedWindows => {}
            MenuAction::RowsSelectAll => self.select_all_rows(),
            MenuAction::RowsClearSelection => self.clear_selection(),
            MenuAction::RowsInvertSelection => self.invert_selection(),
            MenuAction::RowsExcludeSelected => self.exclude_selected(),
            MenuAction::RowsHideAndExcludeSelected => self.hide_and_exclude_selected(),
            MenuAction::RowsClearExclusions => self.clear_exclusions(),
            MenuAction::RowsHideSelected => self.hide_selected(),
            MenuAction::RowsUnhideAll => self.unhide_all(),
            MenuAction::RowsLabelSelected => self.label_selected(),
            MenuAction::RowsClearLabels => self.clear_labels(),
            MenuAction::RowsClearAllStates => self.clear_all_row_states(),
            MenuAction::ColsCycleModelingType => {
                // Cycle the modeling type of the grid cursor column.
                let n_cols = self.table.column_count();
                let col = self.grid.cursor.col.min(n_cols.saturating_sub(1));
                if col < n_cols {
                    let cols_mut = Arc::make_mut(&mut self.table).columns_mut();
                    let old = cols_mut[col].modeling_type;
                    cols_mut[col].modeling_type = sidebar::next_type(old);
                    // Also mirror into the sidebar so the badge repaints.
                    self.sidebar.columns = self.table.columns().to_vec();
                    self.sync_grid();
                }
            }
            MenuAction::ExportCsv => {
                if let Some(path) = self.source_path.clone() {
                    let out = path.with_file_name("export.csv");
                    let _ = self.export_csv(&out);
                }
            }
            MenuAction::WindowTileReports => self.tile_open_reports(),
            MenuAction::WindowToggleFullscreen => self.toggle_fullscreen_active(),
            MenuAction::WindowCloseActive => self.close_active_window(),
            MenuAction::WindowCloseAllReports => self.close_all_reports(),
            MenuAction::WindowFocusTable => self.focus_table(),
            MenuAction::QuickSearch => {
                self.quick_search_open = !self.quick_search_open;
                if self.quick_search_open {
                    self.quick_search_query.clear();
                }
            }
            MenuAction::KeyboardShortcuts => {
                self.shortcuts_open = !self.shortcuts_open;
                if self.shortcuts_open {
                    self.shortcuts_filter.clear();
                }
            }
            MenuAction::OpenDocumentation => self.open_documentation(),
            MenuAction::CheckForUpdates => {
                if self.updater.available_update.is_some()
                    || matches!(
                        self.updater.status,
                        updater_ui::UpdaterStatus::Installing(_)
                            | updater_ui::UpdaterStatus::ReadyToRestart { .. }
                    )
                {
                    self.updater.dialog_open = true;
                } else {
                    self.updater.start_check(None, true);
                }
            }
            MenuAction::WhatsNew => self.updater.open_whats_new(),
            MenuAction::ToggleAutoUpdateCheck => {
                self.updater
                    .set_auto_check(self.workspace.auto_check_updates);
            }
            MenuAction::Undo => { let _ = self.undo(); }
            MenuAction::Redo => { let _ = self.redo(); }
            MenuAction::FormulaColumn => {
                self.formula_open = true;
                self.formula_name.clear();
                self.formula_src.clear();
            }
            MenuAction::SummaryTable => self.summary_open = true,
            MenuAction::SwitchProfile => {}
            MenuAction::CycleTheme => {}
            MenuAction::ToggleHighContrast => {}
            // New workbench taxonomy actions are emitted for app-level wiring
            // in WS6; the exhaustive match keeps dispatch total meanwhile.
            // Workspace visibility is already applied by the menu bar via
            // `workspace::apply_event`.
            MenuAction::DoeClassicalFactorial => {
                self.doe_panel.kind = doe_panel::DesignKind::FullFactorial;
                self.open_engineering_tab("doe");
            }
            MenuAction::DoeResponseSurface => {
                self.doe_panel.kind = doe_panel::DesignKind::CentralComposite;
                self.open_engineering_tab("doe");
            }
            MenuAction::DoeOptimalDesign => {
                self.doe_panel.kind = doe_panel::DesignKind::DOptimal;
                self.open_engineering_tab("doe");
            }
            MenuAction::DoeDesirabilityProfiler => {
                self.open_engineering_tab("doe");
            }
            MenuAction::QualitySpcControlChart => {
                self.quality_panel.tab = quality_panel::QualityTab::Spc;
                self.open_engineering_tab("quality");
            }
            MenuAction::QualityProcessCapability => {
                self.quality_panel.tab = quality_panel::QualityTab::Capability;
                self.open_engineering_tab("quality");
            }
            MenuAction::QualityGageRr => {
                self.quality_panel.tab = quality_panel::QualityTab::GageRr;
                self.open_engineering_tab("quality");
            }
            MenuAction::ReliabilityKaplanMeier => {
                self.reliability_panel.view = reliability_panel::ReliabilityView::KmLogRank;
                self.open_engineering_tab("reliability");
            }
            MenuAction::ReliabilityLifeTest => {
                self.reliability_panel.view = reliability_panel::ReliabilityView::LifeTest;
                self.open_engineering_tab("reliability");
            }
            MenuAction::ReliabilityCoxAlt => {
                self.reliability_panel.view = reliability_panel::ReliabilityView::CoxAlt;
                self.open_engineering_tab("reliability");
            }
            MenuAction::MixedModels => {
                self.bayes_panel.tab = bayes_panel::BayesTab::Lmm;
                self.open_engineering_tab("bayes");
            }
            MenuAction::TimeSeriesDsp => {
                self.open_engineering_tab("timeseries");
            }
            MenuAction::BayesianInference => {
                self.bayes_panel.tab = bayes_panel::BayesTab::Conjugate;
                self.open_engineering_tab("bayes");
            }
            MenuAction::PluginsExtensions => {
                self.open_engineering_tab("plugins");
            }
        }
    }

    fn open_launch_dialog(&mut self, platform: AnalysisPlatform) {
        self.launch_dialog.set_platform(platform);
        self.launch_open = true;
    }

    // ── persistence ───────────────────────────────────────────────────────

    /// Persist the current state to a `.leap` project directory.
    pub fn save_project(&self, path: &Path) -> Result<DatasetVersion, LeapError> {
        self.save_project_with_crash_point(path, None)
    }

    /// Persist with a simulated crash point (used by crash-recovery tests).
    pub fn save_project_with_crash_point(
        &self,
        path: &Path,
        crash_point: Option<CrashPoint>,
    ) -> Result<DatasetVersion, LeapError> {
        if self.table.row_count() == 0 {
            return Err(LeapError::InvalidInput(
                "nothing to save — no data imported".to_string(),
            ));
        }
        let snapshot = self.table.to_record_batch(STABLE_ID_COLUMN)?;

        let columns: std::collections::BTreeMap<String, ColumnMeta> = self
            .table
            .columns()
            .iter()
            .map(|c| (c.name.clone(), c.clone()))
            .collect();
        let selections: Vec<SelectionRecord> = if self.selection.is_empty() {
            Vec::new()
        } else {
            vec![SelectionRecord {
                name: "selection".to_string(),
                selection: self.selection.clone(),
            }]
        };
        let project = Project {
            dataset_id: self.dataset_id.clone(),
            version: self.version(),
            snapshot,
            columns,
            selections,
            analyses: self.saved_analyses.clone(),
        };
        let store = ProjectStore::new(path);
        match store.save_with_crash_point(&project, crash_point) {
            Ok(v) => Ok(v),
            Err(e) => Err(LeapError::Storage(format!("save failed: {e}"))),
        }
    }

    /// Reopen a `.leap` project directly into a zero-copy [`ColumnarTable`].
    pub fn reopen_project(&mut self, path: &Path) -> Result<(), LeapError> {
        let store = ProjectStore::new(path);
        let project = store
            .open()
            .map_err(|e| LeapError::Storage(format!("cannot open project at {}: {e}", path.display())))?;

        let outcome = leap_data::io::ImportOutcome {
            batch: project.snapshot,
            columns: project.columns.values().cloned().collect(),
        };
        let table = ColumnarTable::from_import_outcome(outcome)?;
        let n_rows = table.row_count();

        let selection = project
            .selections
            .first()
            .map(|s| s.selection.clone())
            .unwrap_or_default();
        let analyses = project.analyses.clone();
        let version = project.version;

        self.dataset_id = project.dataset_id.clone();
        self.source_path = Some(path.to_path_buf());
        self.is_demo_dataset = false;
        self.table = Arc::new(table);
        self.history = History::new(version);
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.selection = selection.clone();
        self.linked = LinkedPlots::new();
        self.linked.selection = selection;
        self.analysis = AnalysisState::new(version);
        self.saved_analyses = analyses;
        self.x_col = None;
        self.y_col = None;
        self.sort_view = None;
        self.filter_view = None;
        self.formula_columns.clear();
        self.row_states = Arc::new(CompactRowStates::new(n_rows));
        self.sync_flags_from_selection();
        self.refresh_sidebar();
        self.report_tree = Vec::new();
        self.report_sink = report::ReportActionSink::default();
        self.last_launch = None;
        self.sync_grid();

        Ok(())
    }

    // ── single-file `.leapw` workspace persistence (relative data ref) ────

    /// Path of the currently saved/opened `.leapw` workspace file, if any.
    pub fn workspace_path(&self) -> Option<&Path> {
        self.workspace_path.as_deref()
    }

    /// Whether the Save Workspace modal is open.
    pub fn is_save_workspace_open(&self) -> bool {
        self.save_workspace_open
    }

    /// Whether the Locate Missing Dataset recovery modal is open.
    pub fn is_missing_dataset_open(&self) -> bool {
        self.missing_dataset_open
    }

    /// Open a `.leapw` workspace, a `.leap/` project directory, or a CSV/Parquet file.
    pub fn open_any_path(&mut self, path: &Path) -> Result<(), LeapError> {
        if path.is_dir() {
            self.reopen_project(path)
        } else if session::is_workspace_file(path) {
            self.open_workspace(path)
        } else {
            self.import_file(path).map(|_| ())
        }
    }

    fn open_save_workspace_dialog(&mut self) {
        self.save_workspace_open = true;
        self.save_workspace_error = None;
        if let Some(ref existing) = self.workspace_path {
            self.save_workspace_input = existing.display().to_string();
        } else if self.is_demo_dataset {
            self.save_workspace_input = "process_yield_demo.leapw".to_string();
        } else if let Some(ref src) = self.source_path {
            self.save_workspace_input = src.with_extension(session::WORKSPACE_EXTENSION).display().to_string();
        } else {
            self.save_workspace_input = "workspace.leapw".to_string();
        }
    }

    /// Build a versioned `.leapw` workspace document referencing the active
    /// dataset via a portable relative path from `target_workspace_path`.
    pub fn build_workspace_file(
        &self,
        target_workspace_path: &Path,
    ) -> Result<session::WorkspaceFile, LeapError> {
        if self.table.row_count() == 0 {
            return Err(LeapError::InvalidInput(
                "nothing to save — no dataset loaded".to_string(),
            ));
        }
        let mut dataset = if self.is_demo_dataset {
            session::DatasetRef::demo(
                self.dataset_label
                    .clone()
                    .or_else(|| Some("process_yield_demo.csv".to_string())),
            )
        } else if let Some(ref src) = self.source_path {
            session::DatasetRef::from_paths(target_workspace_path, src)
        } else {
            return Err(LeapError::InvalidInput(
                "active table has no backing file on disk — export to CSV first before saving a relative-reference .leapw workspace".to_string(),
            ));
        };
        dataset.expected_rows = Some(self.table.row_count());
        // Record base column count (excluding derived formula columns re-evaluated on open).
        let formula_names: std::collections::HashSet<&str> = self
            .formula_columns
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        let base_col_count = self
            .table
            .columns()
            .iter()
            .filter(|c| !formula_names.contains(c.name.as_str()))
            .count();
        dataset.expected_columns = Some(base_col_count);

        let mut doc = session::WorkspaceFile::new(dataset);

        // Column modeling-type & unit overrides.
        doc.columns = self
            .table
            .columns()
            .iter()
            .map(|c| session::ColumnOverride {
                name: c.name.clone(),
                modeling_type: match c.modeling_type {
                    ModelingType::Continuous => "continuous".to_string(),
                    ModelingType::Nominal => "nominal".to_string(),
                    ModelingType::Ordinal => "ordinal".to_string(),
                },
                units: c.units.0.clone(),
            })
            .collect();

        // Derived formula column specs.
        doc.formulas = self
            .formula_columns
            .iter()
            .map(|(name, expression)| session::FormulaSpec {
                name: name.clone(),
                expression: expression.clone(),
            })
            .collect();

        // Sort & filter views.
        doc.sort_view = self.sort_view.as_ref().map(|(col, ord)| session::SortViewSpec {
            column: col.clone(),
            ascending: *ord == SortOrder::Ascending,
        });
        doc.filter_view = self.filter_view.as_ref().map(|(col, op, value)| session::FilterViewSpec {
            column: col.clone(),
            op: match op {
                CmpOp::Gt => "gt",
                CmpOp::Lt => "lt",
                CmpOp::Gte => "ge",
                CmpOp::Lte => "le",
                CmpOp::Eq => "eq",
                CmpOp::Ne => "ne",
            }
            .to_string(),
            value: *value,
        });

        // Sparse row states keyed by stable row ID (O(N/64 + |set bits|)).
        let mut rs = session::RowStatesSpec::default();
        let ids = self.table.ids();
        let n_rs = self.row_states.len().min(ids.len());
        let collect_word_ids = |words: &[u64], out: &mut Vec<u64>| {
            for (w_idx, &word) in words.iter().enumerate() {
                let mut w = word;
                let base = w_idx << 6;
                if base >= n_rs {
                    break;
                }
                while w != 0 {
                    let tz = w.trailing_zeros() as usize;
                    let idx = base + tz;
                    if idx < n_rs {
                        out.push(ids[idx]);
                    }
                    w &= w - 1;
                }
            }
        };
        if self.row_states.selected_count() > 0 {
            collect_word_ids(self.row_states.selected_words(), &mut rs.selected);
        }
        if self.row_states.excluded_count() > 0 {
            collect_word_ids(self.row_states.excluded_words(), &mut rs.excluded);
        }
        if self.row_states.hidden_count() > 0 {
            collect_word_ids(self.row_states.hidden_words(), &mut rs.hidden);
        }
        if self.row_states.labeled_count() > 0 {
            collect_word_ids(self.row_states.labeled_words(), &mut rs.labeled);
        }
        for (&idx, &color) in self.row_states.sparse_colors() {
            if idx < n_rs {
                rs.colors.push((ids[idx], color));
            }
        }
        for (&idx, &marker) in self.row_states.sparse_markers() {
            if idx < n_rs {
                rs.markers.push((ids[idx], marker));
            }
        }
        doc.row_states = rs;

        // Sidebar note and table scripts.
        doc.sidebar = session::SidebarSpec {
            note: self.sidebar.note.clone(),
            scripts: self
                .sidebar
                .scripts
                .iter()
                .map(session::TableScriptSpec::from)
                .collect(),
        };

        // Open floating analysis report windows & layout.
        let mut focused_idx: Option<usize> = None;
        for w in self.report_windows.iter().filter(|w| w.open) {
            let Some(ref req) = w.launch_request else {
                continue;
            };
            let platform_key = match w.platform {
                AnalysisPlatform::Distribution => "distribution",
                AnalysisPlatform::FitYByX => "fit_y_by_x",
                AnalysisPlatform::FitModel => "fit_model",
                AnalysisPlatform::Multivariate => "multivariate",
                AnalysisPlatform::Contingency => "contingency",
                _ => continue,
            };
            let out_idx = doc.reports.len();
            if self.focused_report == Some(w.id) {
                focused_idx = Some(out_idx);
            }
            doc.reports.push(session::ReportWindowSpec {
                platform: platform_key.to_string(),
                y: req.y.clone(),
                x: req.x.clone(),
                by: req.by.clone(),
                weight: req.weight.clone(),
                freq: req.freq.clone(),
                show_ci_pi: w.show_ci_pi,
                section_open: w.section_open.clone(),
            });
        }
        doc.report_layout = match self.report_layout {
            ReportLayout::Cascade => "cascade".to_string(),
            ReportLayout::Tiled => "tiled".to_string(),
        };
        doc.focused_report_index = focused_idx;

        // Interactive Graph Builder state.
        doc.graph_builder = session::GraphBuilderSpec {
            open: self.show_graph_builder,
            x_col: self.graph_builder.x_col.clone(),
            y_col: self.graph_builder.y_col.clone(),
            color_col: self.graph_builder.color_col.clone(),
            wrap_col: self.graph_builder.wrap_col.clone(),
            layer: match self.graph_builder.layer {
                report::GraphLayer::Scatter => "scatter",
                report::GraphLayer::Line => "line",
                report::GraphLayer::Smooth => "smooth",
                report::GraphLayer::Box => "box",
                report::GraphLayer::Bar => "bar",
                report::GraphLayer::Histogram => "histogram",
            }
            .to_string(),
            show_smoother: self.interactive_gb.show_smoother,
        };

        // Engineering workbench state.
        doc.engineering = session::EngineeringSpec {
            active_tab: self.engineering_tab.map(|t| match t {
                EngineeringTab::Doe => "doe",
                EngineeringTab::Quality => "quality",
                EngineeringTab::Reliability => "reliability",
                EngineeringTab::Timeseries => "timeseries",
                EngineeringTab::Bayes => "bayes",
                EngineeringTab::Plugins => "plugins",
            }
            .to_string()),
            quality_col: self.quality_panel.active_source.clone(),
            ..Default::default()
        };

        // Workspace chrome & Modern Docked column selections.
        doc.workspace = self.workspace.clone();
        doc.modern_x_col = self.x_col.clone();
        doc.modern_y_col = self.y_col.clone();
        doc.fullscreen = self.fullscreen_target.clone();

        Ok(doc)
    }

    /// Save the entire open session (reports, Graph Builder, row states,
    /// formulas, scripts, engineering tab, profile, and relative dataset ref)
    /// into a single `.leapw` file.
    pub fn save_workspace(&mut self, path: &Path) -> Result<(), LeapError> {
        let doc = self.build_workspace_file(path)?;
        session::write_workspace_file(path, &doc).map_err(LeapError::Storage)?;
        self.workspace_path = Some(path.to_path_buf());
        self.status_message = Some(format!("Saved workspace: {}", path.display()));
        Ok(())
    }

    /// Open a `.leapw` workspace file, resolving its relative dataset reference
    /// and restoring all charts, statistical analyses, row states, formulas,
    /// scripts, and chrome settings.
    pub fn open_workspace(&mut self, path: &Path) -> Result<(), LeapError> {
        let doc = session::read_workspace_file(path).map_err(LeapError::Storage)?;
        match session::resolve_dataset_path(path, &doc.dataset) {
            Ok(resolved) => self.apply_workspace_doc(path, doc, resolved.as_deref()),
            Err(err_msg) => {
                // Stage GUI recovery so the user can point to a relocated dataset
                // without losing any charts, formulas, or reports in the workspace.
                self.missing_dataset_open = true;
                self.missing_dataset_workspace_path = Some(path.to_path_buf());
                self.missing_dataset_input = session::primary_dataset_path(path, &doc.dataset)
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.missing_dataset_doc = Some(doc);
                self.missing_dataset_error = Some(err_msg.clone());
                Err(LeapError::Storage(err_msg))
            }
        }
    }

    /// Open a `.leapw` workspace file while overriding its dataset path (used
    /// when relocating a moved CSV/Parquet via the Locate Dataset modal).
    pub fn open_workspace_with_dataset(
        &mut self,
        workspace_path: &Path,
        dataset_override: &Path,
    ) -> Result<(), LeapError> {
        let doc = session::read_workspace_file(workspace_path).map_err(LeapError::Storage)?;
        self.apply_workspace_doc(workspace_path, doc, Some(dataset_override))
    }

    fn apply_workspace_doc(
        &mut self,
        workspace_path: &Path,
        doc: session::WorkspaceFile,
        resolved_dataset: Option<&Path>,
    ) -> Result<(), LeapError> {
        // 1. Load the referenced dataset.
        match resolved_dataset {
            None => {
                self.load_demo_dataset()?;
            }
            Some(data_path) => {
                if data_path.is_dir() {
                    self.reopen_project(data_path)?;
                } else {
                    self.import_file(data_path)?;
                }
            }
        }

        // 2. Check for non-blocking dataset drift against saved dimensions.
        let drift_notice = session::check_dataset_drift(
            &doc.dataset,
            self.table.row_count(),
            self.table.column_count(),
        );

        // 3. Apply column modeling-type & unit overrides.
        {
            let cols_mut = Arc::make_mut(&mut self.table).columns_mut();
            for ov in &doc.columns {
                if let Some(col) = cols_mut.iter_mut().find(|c| c.name == ov.name) {
                    col.modeling_type = match ov.modeling_type.to_lowercase().as_str() {
                        "nominal" => ModelingType::Nominal,
                        "ordinal" => ModelingType::Ordinal,
                        _ => ModelingType::Continuous,
                    };
                    col.units = match ov.units {
                        Some(ref u) if !u.is_empty() => Units::new(u.clone()),
                        _ => Units::none(),
                    };
                }
            }
        }
        self.sync_grid();

        // 4. Re-evaluate saved formula columns.
        for f in &doc.formulas {
            let _ = self.add_formula_column(&f.name, &f.expression);
        }

        // 5. Restore sort & filter views.
        if let Some(ref sv) = doc.sort_view {
            let order = if sv.ascending {
                SortOrder::Ascending
            } else {
                SortOrder::Descending
            };
            self.set_sort_view(&sv.column, order);
        }
        if let Some(ref fv) = doc.filter_view {
            let op = match fv.op.to_lowercase().as_str() {
                "gt" => Some(CmpOp::Gt),
                "lt" => Some(CmpOp::Lt),
                "ge" | "gte" => Some(CmpOp::Gte),
                "le" | "lte" => Some(CmpOp::Lte),
                "eq" => Some(CmpOp::Eq),
                "ne" => Some(CmpOp::Ne),
                _ => None,
            };
            if let Some(cmp) = op {
                self.set_filter_view(&fv.column, cmp, fv.value);
            }
        }

        // 6. Restore excluded/hidden/labeled/color/marker flags BEFORE running
        //    analyses so exclusions filter reports cleanly; apply explicit
        //    `selected` highlights AFTER reports launch so having 1-2 rows
        //    clicked when saving never starves OLS of degrees of freedom.
        self.ensure_row_states();
        let sel_set: std::collections::HashSet<u64> = doc.row_states.selected.iter().copied().collect();
        let excl_set: std::collections::HashSet<u64> = doc.row_states.excluded.iter().copied().collect();
        let hid_set: std::collections::HashSet<u64> = doc.row_states.hidden.iter().copied().collect();
        let lab_set: std::collections::HashSet<u64> = doc.row_states.labeled.iter().copied().collect();
        let color_map: HashMap<u64, [u8; 3]> = doc.row_states.colors.iter().copied().collect();
        let marker_map: HashMap<u64, u8> = doc.row_states.markers.iter().copied().collect();
        {
            let rs = Arc::make_mut(&mut self.row_states);
            rs.clear_all();
            let ids = self.table.ids();
            if !excl_set.is_empty()
                || !hid_set.is_empty()
                || !lab_set.is_empty()
                || !color_map.is_empty()
                || !marker_map.is_empty()
            {
                for (i, &rid) in ids.iter().enumerate().take(rs.len()) {
                    if excl_set.contains(&rid) {
                        let _ = rs.set_excluded(i, true);
                    }
                    if hid_set.contains(&rid) {
                        rs.set_hidden(i, true);
                    }
                    if lab_set.contains(&rid) {
                        rs.set_labeled(i, true);
                    }
                    if let Some(&color) = color_map.get(&rid) {
                        rs.set_color(i, Some(color));
                    }
                    if let Some(&marker) = marker_map.get(&rid) {
                        rs.set_marker(i, Some(marker));
                    }
                }
            }
        }
        self.commit_row_states();

        // 7. Restore sidebar note and scripts verbatim.
        self.sidebar.note = doc.sidebar.note.clone();
        self.sidebar.set_scripts(
            doc.sidebar
                .scripts
                .iter()
                .map(sidebar::TableScript::from)
                .collect(),
        );
        self.refresh_sidebar();
        self.sidebar_synced_key = (
            self.version().0,
            self.table.row_count(),
            self.table.column_count(),
        );

        // 8. Re-launch saved floating analysis reports & restore layout/flags.
        self.report_windows.clear();
        self.focused_report = None;
        let mut launched_ids: Vec<u64> = Vec::new();
        for rep in &doc.reports {
            let platform = match rep.platform.to_lowercase().as_str() {
                "distribution" => Some(AnalysisPlatform::Distribution),
                "fit_y_by_x" => Some(AnalysisPlatform::FitYByX),
                "fit_model" => Some(AnalysisPlatform::FitModel),
                "multivariate" => Some(AnalysisPlatform::Multivariate),
                "contingency" => Some(AnalysisPlatform::Contingency),
                _ => None,
            };
            let Some(platform) = platform else { continue };
            let req = LaunchRequest {
                platform,
                y: rep.y.clone(),
                x: rep.x.clone(),
                by: rep.by.clone(),
                weight: rep.weight.clone(),
                freq: rep.freq.clone(),
            };
            if self.run_launch(req).is_ok() {
                if let Some(win) = self.report_windows.last_mut() {
                    win.show_ci_pi = rep.show_ci_pi;
                    if !rep.section_open.is_empty() {
                        win.section_open = rep.section_open.clone();
                    }
                    launched_ids.push(win.id);
                }
            }
        }
        if doc.report_layout.eq_ignore_ascii_case("tiled") {
            self.tile_open_reports();
        } else {
            self.report_layout = ReportLayout::Cascade;
            self.report_layout_dirty = false;
        }
        if let Some(fidx) = doc.focused_report_index {
            self.focused_report = launched_ids.get(fidx).copied();
        }

        // 8b. Now restore explicit row selection highlights (excluded rows stay unselected).
        if !sel_set.is_empty() {
            let selection = SelectionSet::from_ids(sel_set.into_iter().map(RowId));
            Arc::make_mut(&mut self.row_states).apply_selection_set(&selection, self.table.ids());
            self.commit_row_states();
        }

        // 9. Restore Interactive Graph Builder state.
        self.show_graph_builder = doc.graph_builder.open;
        self.graph_builder.x_col = doc.graph_builder.x_col.clone();
        self.graph_builder.y_col = doc.graph_builder.y_col.clone();
        self.graph_builder.color_col = doc.graph_builder.color_col.clone();
        self.graph_builder.wrap_col = doc.graph_builder.wrap_col.clone();
        self.graph_builder.layer = match doc.graph_builder.layer.to_lowercase().as_str() {
            "line" => report::GraphLayer::Line,
            "smooth" => report::GraphLayer::Smooth,
            "box" => report::GraphLayer::Box,
            "bar" => report::GraphLayer::Bar,
            "histogram" => report::GraphLayer::Histogram,
            _ => report::GraphLayer::Scatter,
        };
        self.interactive_gb.show_smoother = doc.graph_builder.show_smoother;

        // 10. Restore engineering workbench tab & quality binding.
        if let Some(ref tab) = doc.engineering.active_tab {
            self.open_engineering_tab(tab);
        } else {
            self.engineering_tab = None;
        }
        if let Some(ref qcol) = doc.engineering.quality_col {
            if let Some(vals) = self.numeric_column_values(qcol) {
                let _ = self.quality_panel.load_table_column(qcol, &vals);
            }
        }

        // 11. Restore workspace chrome & Modern Docked axes.
        self.workspace = doc.workspace;
        if let Some(ref mx) = doc.modern_x_col {
            if self.column_index(mx).is_some() {
                self.x_col = Some(mx.clone());
            }
        }
        if let Some(ref my) = doc.modern_y_col {
            if self.column_index(my).is_some() {
                self.y_col = Some(my.clone());
            }
        }
        self.fullscreen_target = doc.fullscreen;
        if let (Some(x), Some(y)) = (self.x_col.clone(), self.y_col.clone()) {
            let _ = self.fit_ols(&x, &y);
        }

        // 12. Record active workspace path & clear recovery modal.
        self.workspace_path = Some(workspace_path.to_path_buf());
        self.missing_dataset_open = false;
        self.missing_dataset_workspace_path = None;
        self.missing_dataset_doc = None;
        self.missing_dataset_error = None;
        self.import_open = false;
        self.import_error = None;
        self.status_message = Some(match drift_notice {
            Some(notice) => format!(
                "Opened workspace: {} ({notice})",
                workspace_path.display()
            ),
            None => format!("Opened workspace: {}", workspace_path.display()),
        });
        Ok(())
    }

    fn numeric_column_values(&self, name: &str) -> Option<Vec<f64>> {
        let col_idx = self.column_index(name)?;
        let all_idx: Vec<usize> = (0..self.table.row_count()).collect();
        let vals = self.table.extract_f64_column(col_idx, &all_idx);
        if vals.is_empty() { None } else { Some(vals) }
    }

    // ── exports ───────────────────────────────────────────────────────────

    /// Export a scatter figure of the eligible rows (selection highlighted).
    pub fn export_scatter_svg(&self, path: &Path, x_col: &str, y_col: &str) -> Result<(), LeapError> {
        let (xs, ys, ids, _) = self.eligible_points(x_col, y_col);
        if xs.is_empty() {
            return Err(LeapError::InsufficientData("no eligible points to export".to_string()));
        }
        let points: Vec<leap_plot::svg::PlotPoint> = xs
            .iter()
            .zip(ys.iter())
            .zip(ids.iter())
            .map(|((&x, &y), &id)| leap_plot::svg::PlotPoint {
                row_id: RowId(id),
                x,
                y,
            })
            .collect();
        let spec = leap_core::PlotSpec {
            spec_version: 1,
            kind: leap_core::PlotKind::Scatter,
            x_col: x_col.to_string(),
            y_col: Some(y_col.to_string()),
            title: Some(format!("{x_col} vs {y_col}")),
            x_label: Some(x_col.to_string()),
            y_label: Some(y_col.to_string()),
            selection: Some(self.selection.clone()),
            bins: None,
            legend: true,
        };
        let options = leap_plot::svg::SvgOptions {
            title: Some(x_col),
            x_label: Some(x_col),
            y_label: Some(y_col),
            ..Default::default()
        };
        let svg = leap_plot::svg::render_svg(&spec, &points, &options)
            .map_err(|e| LeapError::InvalidInput(format!("svg render failed: {e}")))?;
        leap_plot::svg::write_svg_file(path, &svg).map_err(|e| {
            LeapError::Storage(format!("cannot write SVG {}: {e}", path.display()))
        })?;
        Ok(())
    }

    /// Export a histogram of the eligible rows' y values.
    pub fn export_histogram_svg(&self, path: &Path, y_col: &str) -> Result<(), LeapError> {
        let y_idx = self
            .column_index(y_col)
            .ok_or_else(|| LeapError::InvalidInput(format!("unknown column {y_col:?}")))?;
        let mut values: Vec<leap_plot::svg::HistogramValue> = Vec::new();
        let ids = self.table.ids();
        for i in self.eligible_rows().indices {
            if let Some(value) = self.table.cell_f64(i, y_idx)
                && value.is_finite()
            {
                values.push(leap_plot::svg::HistogramValue {
                    row_id: RowId(ids[i]),
                    value,
                });
            }
        }
        if values.is_empty() {
            return Err(LeapError::InsufficientData("no eligible values to export".to_string()));
        }
        let spec = leap_core::PlotSpec {
            spec_version: 1,
            kind: leap_core::PlotKind::Histogram,
            x_col: y_col.to_string(),
            y_col: None,
            title: Some(format!("Histogram of {y_col}")),
            x_label: Some(y_col.to_string()),
            y_label: Some("count".to_string()),
            selection: Some(self.selection.clone()),
            bins: Some(20),
            legend: true,
        };
        let options = leap_plot::svg::SvgOptions::default();
        let svg = leap_plot::svg::render_histogram_svg(&spec, &values, &options).map_err(|e| {
            LeapError::InvalidInput(format!("histogram svg render failed: {e}"))
        })?;
        leap_plot::svg::write_svg_file(path, &svg).map_err(|e| {
            LeapError::Storage(format!("cannot write SVG {}: {e}", path.display()))
        })?;
        Ok(())
    }

    /// Re-fit when stale (used by the refit button).
    pub fn refit_if_stale(&mut self) -> Result<bool, LeapError> {
        if !self.is_stale() {
            return Ok(false);
        }
        let (x_col, y_col) = match (self.x_col.clone(), self.y_col.clone()) {
            (Some(x), Some(y)) => (x, y),
            _ => {
                return Err(LeapError::InvalidInput(
                    "no x/y columns selected for refit".to_string(),
                ))
            }
        };
        self.fit_ols(&x_col, &y_col)?;
        Ok(true)
    }

    // ── app lifecycle ─────────────────────────────────────────────────────

    /// Run one headless step: apply discrete events, then render.
    pub fn headless_step(&mut self, ctx: &Context, _screen: &str, _tick: u64, events: &[egui::Event]) {
        let mut raw = egui::RawInput::default();
        raw.events = events.to_vec();
        let _ = ctx.run(raw, |ctx| self.render(ctx));
    }

    /// Render the full UI into the current egui context (headless-safe).
    pub fn render(&mut self, ctx: &Context) {
        self.drain_ipc(ctx);
        self.updater.poll(ctx);
        if matches!(
            self.updater.status,
            updater_ui::UpdaterStatus::Checking | updater_ui::UpdaterStatus::Installing(_)
        ) {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        self.workspace.apply_to_ctx(ctx);

        // Top menu bar (File / Tables / Analyze / Graph / View / Window / Help + Update badge).
        let badge = self.updater.top_bar_badge();
        let mut events = Vec::new();
        egui::TopBottomPanel::top("leap_top_menu_bar").show(ctx, |ui| {
            events.append(&mut workspace::render_top_menu_bar_with_badge(
                ui,
                &mut self.workspace,
                badge.as_deref(),
            ));
        });
        for action in events {
            self.dispatch_menu_action(action);
        }

        if !self.is_ready() {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(120.0);
                    ui.heading("LEAP — Linked Exploratory Analysis & Plotting");
                    ui.add_space(6.0);
                    ui.weak("Free, open-source, 100% offline statistical workbench (GPL-3.0-or-later).");
                    ui.add_space(18.0);
                    if ui.button("Load Demo Engineering Dataset").clicked() {
                        let _ = self.load_demo_dataset();
                    }
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.label("Open workspace (.leapw) or dataset (.csv / .parquet):");
                        ui.text_edit_singleline(&mut self.import_path_input);
                        if ui.button("Open").clicked() {
                            let p = PathBuf::from(self.import_path_input.trim());
                            match self.open_any_path(&p) {
                                Ok(()) => self.import_error = None,
                                Err(e) => self.import_error = Some(e.to_string()),
                            }
                        }
                    });
                    if let Some(ref err) = self.import_error {
                        ui.colored_label(egui::Color32::from_rgb(220, 90, 90), err);
                    }
                });
            });
            self.render_import_dialog(ctx);
            self.render_missing_dataset_dialog(ctx);
            self.render_updater_dialogs(ctx);
            return;
        }

        match self.workspace.profile {
            WorkspaceProfile::ClassicWorkbench => self.render_classic(ctx),
            WorkspaceProfile::ModernDocked => self.render_modern(ctx),
        }

        self.render_import_dialog(ctx);
        self.render_save_workspace_dialog(ctx);
        self.render_missing_dataset_dialog(ctx);
        self.render_quick_search_modal(ctx);
        self.render_shortcuts_modal(ctx);
        self.render_updater_dialogs(ctx);

        // Escape dismisses open dialogs first, then restores fullscreen focus.
        let esc_pressed = ctx.input(|i| {
            i.events.iter().any(|e| matches!(
                e,
                egui::Event::Key { key: egui::Key::Escape, pressed: true, repeat: false, .. }
            ))
        });
        if esc_pressed && self.grid.editing.is_none() {
            if self.updater.dialog_open
                && !matches!(self.updater.status, updater_ui::UpdaterStatus::Installing(_))
            {
                self.updater.dialog_open = false;
            } else if self.updater.whats_new_open {
                self.updater.whats_new_open = false;
            } else if self.export_dialog.open {
                self.export_dialog.open = false;
            } else if self.quick_search_open {
                self.quick_search_open = false;
            } else if self.shortcuts_open {
                self.shortcuts_open = false;
            } else if self.save_workspace_open {
                self.save_workspace_open = false;
            } else if self.missing_dataset_open {
                self.missing_dataset_open = false;
            } else if self.launch_open {
                self.launch_open = false;
            } else if self.import_open {
                self.import_open = false;
            } else if self.formula_open {
                self.formula_open = false;
            } else if self.summary_open {
                self.summary_open = false;
            } else if self.fullscreen_target.is_some() {
                self.exit_fullscreen();
            }
        }

        self.render_engineering_workbench(ctx);
        self.render_fullscreen_overlay(ctx);

        let ui_dark = ctx.style().visuals.dark_mode;
        if self.export_dialog.open {
            let mut open = self.export_dialog.open;
            let mut submit = None;
            let mut close_now = false;
            let title = format!("Export Plot — {}", self.export_dialog.target.display_name());
            show_detachable_window(
                ctx,
                egui::ViewportId::from_hash_of("leap_export_plot_win"),
                egui::Id::new("leap_export_plot_dialog"),
                &title,
                egui::vec2(500.0, 310.0),
                None,
                false,
                egui::vec2(440.0, 260.0),
                self.workspace.detached_windows,
                &mut open,
                |ui, _| {
                    let (s, c) =
                        plot_export::render_export_dialog_contents(ui, &mut self.export_dialog, ui_dark);
                    submit = s;
                    close_now = c;
                },
            );
            self.export_dialog.open = open && !close_now;
            if let Some((target, path, format, options)) = submit {
                match self.export_plot(&target, &path, format, options) {
                    Ok(out) => {
                        self.export_dialog.open = false;
                        self.export_dialog.error = None;
                        self.status_message = Some(format!(
                            "Exported {} ({}x{} px, {} bytes) -> {}",
                            target.display_name(),
                            out.width_px,
                            out.height_px,
                            out.bytes,
                            path.display()
                        ));
                    }
                    Err(e) => {
                        self.export_dialog.error = Some(e.to_string());
                    }
                }
            }
        }

        // ── G4 Alpha tool dialogs (detachable native OS windows when enabled) ──

        if self.launch_open {
            let cols: Vec<ColumnMeta> = self.table.columns().to_vec();
            let mut open = self.launch_open;
            let mut close_launch = false;
            let mut pending_req: Option<LaunchRequest> = None;
            show_detachable_window(
                ctx,
                egui::ViewportId::from_hash_of("leap_launch_win"),
                egui::Id::new("leap_launch_dialog"),
                "Launch Analysis",
                egui::vec2(540.0, 420.0),
                None,
                false,
                egui::vec2(420.0, 300.0),
                self.workspace.detached_windows,
                &mut open,
                |ui, _| match self.launch_dialog.render_modal(ui, &cols) {
                    launch::LaunchDialogEvent::Run(req) => {
                        pending_req = Some(req);
                        close_launch = true;
                    }
                    launch::LaunchDialogEvent::Cancel => close_launch = true,
                    launch::LaunchDialogEvent::None => {}
                },
            );
            if let Some(req) = pending_req {
                let _ = self.run_launch(req);
            }
            self.launch_open = open && !close_launch;
        }

        if self.formula_open {
            let mut open = self.formula_open;
            let mut create_req: Option<(String, String)> = None;
            let mut close_now = false;
            show_detachable_window(
                ctx,
                egui::ViewportId::from_hash_of("leap_formula_win"),
                egui::Id::new("leap_formula_dialog"),
                "Formula Column",
                egui::vec2(420.0, 220.0),
                None,
                false,
                egui::vec2(340.0, 180.0),
                self.workspace.detached_windows,
                &mut open,
                |ui, _| {
                    ui.label("Column name");
                    ui.text_edit_singleline(&mut self.formula_name);
                    ui.label("Formula (e.g. x * 2)");
                    ui.text_edit_multiline(&mut self.formula_src);
                    ui.horizontal(|ui| {
                        if ui.button("Create").clicked() {
                            create_req = Some((self.formula_name.clone(), self.formula_src.clone()));
                        }
                        if ui.button("Cancel").clicked() {
                            close_now = true;
                        }
                    });
                },
            );
            if let Some((name, src)) = create_req {
                if self.add_formula_column(&name, &src).is_ok() {
                    close_now = true;
                }
            }
            self.formula_open = open && !close_now;
        }

        if self.summary_open {
            let mut open = self.summary_open;
            let mut close_now = false;
            let table = Arc::clone(&self.table);
            show_detachable_window(
                ctx,
                egui::ViewportId::from_hash_of("leap_summary_win"),
                egui::Id::new("leap_summary_dialog"),
                "Summary Table",
                egui::vec2(540.0, 360.0),
                None,
                false,
                egui::vec2(380.0, 220.0),
                self.workspace.detached_windows,
                &mut open,
                |ui, _| {
                    ui.heading("Columns — summary statistics");
                    egui::ScrollArea::vertical()
                        .id_salt("summary_table_scroll")
                        .show(ui, |ui| {
                            let n_rows = table.row_count();
                            for (i, col) in table.columns().iter().enumerate() {
                                let mut n = 0usize;
                                let mut sum = 0.0_f64;
                                let mut min = f64::INFINITY;
                                let mut max = f64::NEG_INFINITY;
                                if let Some(slice) = table.f64_slice_if_dense(i) {
                                    for &v in slice {
                                        if v.is_finite() {
                                            n += 1;
                                            sum += v;
                                            if v < min { min = v; }
                                            if v > max { max = v; }
                                        }
                                    }
                                } else {
                                    for r in 0..n_rows {
                                        if let Some(v) = table.cell_f64(r, i)
                                            && v.is_finite()
                                        {
                                            n += 1;
                                            sum += v;
                                            if v < min { min = v; }
                                            if v > max { max = v; }
                                        }
                                    }
                                }
                                let line = if n == 0 {
                                    format!("{}  (non-numeric)", col.name)
                                } else {
                                    let mean = sum / n as f64;
                                    let mut var_sum = 0.0_f64;
                                    if let Some(slice) = table.f64_slice_if_dense(i) {
                                        for &v in slice {
                                            if v.is_finite() {
                                                let d = v - mean;
                                                var_sum += d * d;
                                            }
                                        }
                                    } else {
                                        for r in 0..n_rows {
                                            if let Some(v) = table.cell_f64(r, i)
                                                && v.is_finite()
                                            {
                                                let d = v - mean;
                                                var_sum += d * d;
                                            }
                                        }
                                    }
                                    let sd = (var_sum / n as f64).sqrt();
                                    format!(
                                        "{}  n={}  mean={:.4}  sd={:.4}  min={:.4}  max={:.4}",
                                        col.name, n, mean, sd, min, max
                                    )
                                };
                                ui.label(line);
                            }
                        });
                    if ui.button("Close").clicked() {
                        close_now = true;
                    }
                },
            );
            self.summary_open = open && !close_now;
        }
    }

    /// Mount the active G5/G7 engineering workbench tab as a detachable native OS
    /// or resizable child window with export and fullscreen focus controls.
    fn render_engineering_workbench(&mut self, ctx: &Context) {
        let Some(tab) = self.engineering_tab else { return };
        if matches!(
            &self.fullscreen_target,
            Some(FullscreenTarget::EngineeringTab { .. } | FullscreenTarget::EngineeringChart { .. })
        ) {
            return;
        }
        let numeric_cols = self.active_numeric_columns();
        let mut make_table = false;
        let mut open = true;
        let mut close_now = false;
        let mut export_req: Option<(plot_export::PlotExportTarget, leap_plot::export::ExportFormat, bool)> = None;
        let mut toggle_fs = false;
        let mut toggle_detach = false;
        let detached = self.workspace.detached_windows;
        let active_target = self.active_engineering_export_target(tab);
        show_detachable_window(
            ctx,
            egui::ViewportId::from_hash_of(("leap_engineering_win", tab.label())),
            egui::Id::new(("engineering_workbench", tab.label())),
            tab.label(),
            egui::vec2(640.0, 640.0),
            None,
            false,
            egui::vec2(480.0, 380.0),
            detached,
            &mut open,
            |ui, _is_native| {
                ui.horizontal_wrapped(|ui| {
                    ui.weak("Engineering Workbench");
                    if ui.button("Demo preset").clicked() {
                        self.load_engineering_demo_presets();
                    }
                    if let Some(ref target) = active_target {
                        if ui.small_button("Export SVG").clicked() {
                            export_req = Some((target.clone(), leap_plot::export::ExportFormat::Svg, false));
                        }
                        if ui.small_button("Export PNG").clicked() {
                            export_req = Some((target.clone(), leap_plot::export::ExportFormat::Png, false));
                        }
                        if ui.small_button("Export...").clicked() {
                            export_req = Some((target.clone(), leap_plot::export::ExportFormat::Svg, true));
                        }
                    }
                    if ui
                        .small_button(if detached { "Dock" } else { "Pop Out" })
                        .clicked()
                    {
                        toggle_detach = true;
                    }
                    if ui
                        .small_button("Fullscreen (F11)")
                        .on_hover_text("Expand engineering workbench to full canvas (F11 / Esc to restore)")
                        .clicked()
                    {
                        toggle_fs = true;
                    }
                    if ui.button("Close").clicked() {
                        close_now = true;
                        return;
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt(("eng_scroll", tab.label()))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        make_table = self.render_engineering_body(ui, tab, &numeric_cols);
                    });
            },
        );
        if toggle_detach {
            self.workspace.set_detached_windows(!detached);
        }
        if !open || close_now {
            self.engineering_tab = None;
        }
        if toggle_fs {
            self.set_fullscreen(Some(FullscreenTarget::EngineeringTab {
                tab: Self::engineering_tab_key(tab).to_string(),
            }));
        }
        if let Some((target, format, open_dlg)) = export_req {
            if open_dlg {
                self.open_export_plot_dialog(target, format);
            } else {
                let path = self.default_export_dir().join(format!(
                    "{}.{}",
                    target.filename_stem(),
                    format.extension()
                ));
                let _ = self.export_plot(&target, &path, format, leap_plot::export::ExportOptions::default());
            }
        }
        if make_table {
            self.doe_make_table();
        }
    }

    fn engineering_tab_key(tab: EngineeringTab) -> &'static str {
        match tab {
            EngineeringTab::Doe => "doe",
            EngineeringTab::Quality => "quality",
            EngineeringTab::Reliability => "reliability",
            EngineeringTab::Timeseries => "timeseries",
            EngineeringTab::Bayes => "bayes",
            EngineeringTab::Plugins => "plugins",
        }
    }

    fn active_engineering_export_target(&self, tab: EngineeringTab) -> Option<plot_export::PlotExportTarget> {
        match tab {
            EngineeringTab::Doe => Some(plot_export::PlotExportTarget::DoeDesirability),
            EngineeringTab::Quality => Some(match self.quality_panel.tab {
                quality_panel::QualityTab::Spc => plot_export::PlotExportTarget::QualitySpc,
                quality_panel::QualityTab::Capability => plot_export::PlotExportTarget::QualityCapability,
                quality_panel::QualityTab::GageRr => plot_export::PlotExportTarget::QualityGageRr,
            }),
            EngineeringTab::Reliability => Some(match self.reliability_panel.view {
                reliability_panel::ReliabilityView::KmLogRank => plot_export::PlotExportTarget::ReliabilityKm,
                reliability_panel::ReliabilityView::LifeTest => plot_export::PlotExportTarget::ReliabilityLifeTest,
                reliability_panel::ReliabilityView::CoxAlt => plot_export::PlotExportTarget::ReliabilityCoxAlt,
            }),
            EngineeringTab::Timeseries => Some(match self.timeseries_panel.tab {
                timeseries_panel::TimeSeriesTab::Forecast => plot_export::PlotExportTarget::TsForecast,
                timeseries_panel::TimeSeriesTab::AcfPacf => plot_export::PlotExportTarget::TsAcf,
                timeseries_panel::TimeSeriesTab::Spectral => plot_export::PlotExportTarget::TsPsd,
            }),
            EngineeringTab::Bayes => Some(match self.bayes_panel.tab {
                bayes_panel::BayesTab::Conjugate => plot_export::PlotExportTarget::BayesConjugate,
                bayes_panel::BayesTab::Mcmc => plot_export::PlotExportTarget::BayesMcmc,
                bayes_panel::BayesTab::Lmm => plot_export::PlotExportTarget::BayesLmm,
            }),
            EngineeringTab::Plugins => None,
        }
    }

    fn render_engineering_body(
        &mut self,
        ui: &mut egui::Ui,
        tab: EngineeringTab,
        numeric_cols: &[(String, Vec<f64>)],
    ) -> bool {
        let mut make_table = false;
        match tab {
            EngineeringTab::Doe => {
                doe_panel::show(ui, &mut self.doe_panel);
                make_table = self.doe_panel.take_make_table_request();
            }
            EngineeringTab::Quality => {
                quality_panel::show_with_table(ui, &mut self.quality_panel, numeric_cols);
            }
            EngineeringTab::Reliability => {
                reliability_panel::show_with_table(ui, &mut self.reliability_panel, numeric_cols);
            }
            EngineeringTab::Timeseries => {
                timeseries_panel::show_with_table(ui, &mut self.timeseries_panel, numeric_cols);
            }
            EngineeringTab::Bayes => {
                bayes_panel::show_with_table(ui, &mut self.bayes_panel, numeric_cols);
            }
            EngineeringTab::Plugins => {
                plugin_panel::show(ui, &mut self.plugin_panel);
            }
        }
        make_table
    }

    /// Render the full-canvas Fullscreen Focus overlay when `fullscreen_target` is active.
    fn render_fullscreen_overlay(&mut self, ctx: &Context) {
        let Some(target) = self.fullscreen_target.clone() else {
            return;
        };
        let screen = ctx.screen_rect();
        let top_y = 28.0_f32;
        let area_rect = egui::Rect::from_min_max(
            egui::pos2(screen.min.x, (screen.min.y + top_y).min(screen.max.y - 120.0)),
            screen.max,
        );
        let mut restore = false;
        let mut export_req: Option<(plot_export::PlotExportTarget, leap_plot::export::ExportFormat, bool)> = None;
        let mut make_table = false;

        let (title, export_target) = match &target {
            FullscreenTarget::ReportWindow { window_id } => {
                let t = self
                    .report_windows
                    .iter()
                    .find(|w| w.id == *window_id)
                    .map(|w| w.title.clone())
                    .unwrap_or_else(|| format!("Report #{window_id}"));
                (
                    format!("Fullscreen — {t}"),
                    Some(plot_export::PlotExportTarget::Report {
                        window_id: *window_id,
                        chart: None,
                    }),
                )
            }
            FullscreenTarget::ReportChart { window_id, chart_key } => {
                let t = self
                    .report_windows
                    .iter()
                    .find(|w| w.id == *window_id)
                    .map(|w| w.title.clone())
                    .unwrap_or_else(|| format!("Report #{window_id}"));
                (
                    format!("Fullscreen — {t} ({chart_key})"),
                    Some(plot_export::PlotExportTarget::Report {
                        window_id: *window_id,
                        chart: Some(chart_key.clone()),
                    }),
                )
            }
            FullscreenTarget::GraphBuilder => (
                "Fullscreen — Graph Builder".to_string(),
                Some(plot_export::PlotExportTarget::GraphBuilder),
            ),
            FullscreenTarget::EngineeringTab { tab } => {
                let parsed = EngineeringTab::parse(tab);
                let label = parsed.map(EngineeringTab::label).unwrap_or("Engineering");
                (
                    format!("Fullscreen — {label}"),
                    parsed.and_then(|t| self.active_engineering_export_target(t)),
                )
            }
            FullscreenTarget::EngineeringChart { tab, chart_key } => (
                format!("Fullscreen — {tab} ({chart_key})"),
                plot_export::PlotExportTarget::parse_str(chart_key),
            ),
            FullscreenTarget::LinkedPlot { chart_key } => {
                let tgt = match chart_key.as_str() {
                    "histogram" => plot_export::PlotExportTarget::LinkedHistogram,
                    "profiler" => plot_export::PlotExportTarget::AnalysisProfiler,
                    _ => plot_export::PlotExportTarget::LinkedScatter,
                };
                (format!("Fullscreen — {}", tgt.display_name()), Some(tgt))
            }
        };

        egui::Area::new(egui::Id::new("leap_fullscreen_focus"))
            .fixed_pos(area_rect.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::window(ui.style())
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_min_size(area_rect.size() - egui::vec2(20.0, 20.0));
                        ui.set_max_size(area_rect.size() - egui::vec2(20.0, 20.0));
                        ui.horizontal(|ui| {
                            ui.strong(egui::RichText::new(&title).size(16.0));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Restore (Esc)").clicked() {
                                    restore = true;
                                }
                                if let Some(ref et) = export_target {
                                    if ui.button("Export...").clicked() {
                                        export_req = Some((et.clone(), leap_plot::export::ExportFormat::Svg, true));
                                    }
                                    if ui.button("Export PNG").clicked() {
                                        export_req = Some((et.clone(), leap_plot::export::ExportFormat::Png, false));
                                    }
                                    if ui.button("Export SVG").clicked() {
                                        export_req = Some((et.clone(), leap_plot::export::ExportFormat::Svg, false));
                                    }
                                }
                            });
                        });
                        ui.separator();

                        match &target {
                            FullscreenTarget::ReportWindow { window_id } => {
                                if let Some(idx) = self.report_windows.iter().position(|w| w.id == *window_id && w.open) {
                                    let mut sel = self.selection.clone();
                                    let states = Arc::clone(&self.row_states);
                                    let table = Arc::clone(&self.table);
                                    self.report_windows[idx].render_contents_with_mode_compact(
                                        ui,
                                        &mut sel,
                                        &states,
                                        table.ids(),
                                        true,
                                        None,
                                    );
                                    self.sync_brushed_selection(ctx, sel);
                                    let actions = self.report_windows[idx].take_actions();
                                    for a in actions {
                                        let _ = self.apply_report_action(idx, a);
                                    }
                                    for req in self.report_windows[idx].take_export_requests() {
                                        export_req = Some((
                                            plot_export::PlotExportTarget::Report {
                                                window_id: *window_id,
                                                chart: req.chart_key,
                                            },
                                            req.format,
                                            req.open_dialog,
                                        ));
                                    }
                                    if let Some(sub) = self.report_windows[idx].take_fullscreen_request() {
                                        match sub {
                                            Some(ck) => {
                                                self.fullscreen_target = Some(FullscreenTarget::ReportChart {
                                                    window_id: *window_id,
                                                    chart_key: ck,
                                                });
                                            }
                                            None => restore = true,
                                        }
                                    }
                                } else {
                                    restore = true;
                                }
                            }
                            FullscreenTarget::ReportChart { window_id, chart_key } => {
                                if let Some(idx) = self.report_windows.iter().position(|w| w.id == *window_id && w.open) {
                                    let mut sel = self.selection.clone();
                                    let states = Arc::clone(&self.row_states);
                                    let table = Arc::clone(&self.table);
                                    self.report_windows[idx].render_contents_with_mode_compact(
                                        ui,
                                        &mut sel,
                                        &states,
                                        table.ids(),
                                        true,
                                        Some(chart_key.as_str()),
                                    );
                                    self.sync_brushed_selection(ctx, sel);
                                } else {
                                    restore = true;
                                }
                            }
                            FullscreenTarget::GraphBuilder => {
                                let table = Arc::clone(&self.table);
                                let version = self.version().0;
                                let mut selection = self.selection.clone();
                                self.interactive_gb.is_fullscreen = true;
                                self.interactive_gb.is_detached = self.workspace.detached_windows;
                                let mutated = self.interactive_gb.render_window_contents_columnar_arc(
                                    ui,
                                    &mut self.graph_builder,
                                    &table,
                                    version,
                                    &mut self.row_states,
                                    &mut selection,
                                );
                                self.interactive_gb.is_fullscreen = false;
                                if mutated {
                                    self.commit_row_states();
                                    ctx.request_repaint();
                                } else {
                                    self.sync_brushed_selection(ctx, selection);
                                }
                                let actions = self.interactive_gb.take_actions();
                                for action in actions {
                                    match action {
                                        plots::GraphBuilderAction::ExportSvg => self.export_interactive_graph_svg(),
                                        plots::GraphBuilderAction::ExportPng => self.export_interactive_graph_png(),
                                        plots::GraphBuilderAction::ExportDialog => {
                                            export_req = Some((
                                                plot_export::PlotExportTarget::GraphBuilder,
                                                leap_plot::export::ExportFormat::Svg,
                                                true,
                                            ));
                                        }
                                        plots::GraphBuilderAction::ToggleFullscreen => restore = true,
                                        plots::GraphBuilderAction::ToggleDetached => {
                                            let next = !self.workspace.detached_windows;
                                            self.workspace.set_detached_windows(next);
                                        }
                                        plots::GraphBuilderAction::SaveScriptToTable => self.add_script_from_graph_builder(),
                                        plots::GraphBuilderAction::Reset => {}
                                        plots::GraphBuilderAction::Close => {
                                            restore = true;
                                            self.show_graph_builder = false;
                                        }
                                    }
                                }
                            }
                            FullscreenTarget::EngineeringTab { tab }
                            | FullscreenTarget::EngineeringChart { tab, .. } => {
                                if let Some(parsed) = EngineeringTab::parse(tab) {
                                    let numeric_cols = self.active_numeric_columns();
                                    egui::ScrollArea::vertical()
                                        .id_salt(("eng_fs_scroll", tab.as_str()))
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            make_table = self.render_engineering_body(ui, parsed, &numeric_cols);
                                        });
                                } else {
                                    restore = true;
                                }
                            }
                            FullscreenTarget::LinkedPlot { chart_key } => {
                                if chart_key == "profiler" {
                                    self.analysis.current_version = self.version();
                                    analysis::show(ui, &mut self.analysis);
                                } else {
                                    let table = Arc::clone(&self.table);
                                    let version = self.version().0;
                                    let x_col = self.x_col.clone().unwrap_or_else(|| "x".to_string());
                                    let y_col = self.y_col.clone().unwrap_or_else(|| "y".to_string());
                                    let mutated = self.linked.render_columnar_arc(
                                        ui,
                                        &table,
                                        version,
                                        &x_col,
                                        &y_col,
                                        &mut self.row_states,
                                        12,
                                    );
                                    if mutated {
                                        self.commit_row_states();
                                        ctx.request_repaint();
                                    }
                                }
                            }
                        }
                    });
            });

        if restore {
            self.exit_fullscreen();
        }
        if make_table {
            self.doe_make_table();
        }
        if let Some((et, fmt, open_dlg)) = export_req {
            if open_dlg {
                self.open_export_plot_dialog(et, fmt);
            } else {
                let path = self.default_export_dir().join(format!(
                    "{}.{}",
                    et.filename_stem(),
                    fmt.extension()
                ));
                let _ = self.export_plot(&et, &path, fmt, leap_plot::export::ExportOptions::default());
            }
        }
    }

    fn sync_brushed_selection(&mut self, ctx: &Context, sel: SelectionSet) {
        if sel != self.selection {
            self.selection = sel.clone();
            self.linked.selection = sel.clone();
            self.grid.selection = sel;
            self.sync_flags_from_selection();
            self.commit_row_states();
            ctx.request_repaint();
        }
    }

    fn render_import_dialog(&mut self, ctx: &Context) {
        if !self.import_open {
            return;
        }
        egui::Window::new("Open Workspace / Data")
            .collapsible(false)
            .default_width(480.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label("File path (.leapw workspace, .csv, .parquet, or .leap project directory)");
                ui.add(
                    egui::TextEdit::singleline(&mut self.import_path_input)
                        .desired_width(f32::INFINITY)
                        .hint_text("/path/to/analysis.leapw or dataset.csv"),
                );
                if let Some(ref err) = self.import_error {
                    ui.colored_label(egui::Color32::from_rgb(220, 90, 90), err);
                }
                ui.horizontal(|ui| {
                    if ui.button("Open").clicked() {
                        let p = PathBuf::from(self.import_path_input.trim());
                        match self.open_any_path(&p) {
                            Ok(()) => {
                                self.import_error = None;
                                self.import_open = false;
                            }
                            Err(e) => {
                                if self.missing_dataset_open {
                                    // Hand off cleanly to the Locate Dataset modal.
                                    self.import_open = false;
                                    self.import_error = None;
                                } else {
                                    self.import_error = Some(e.to_string());
                                }
                            }
                        }
                    }
                    if ui.button("Cancel (Esc)").clicked() {
                        self.import_open = false;
                    }
                });
            });
    }

    fn render_save_workspace_dialog(&mut self, ctx: &Context) {
        if !self.save_workspace_open {
            return;
        }
        egui::Window::new("Save Workspace (.leapw)")
            .id(egui::Id::new("leap_save_workspace_modal"))
            .collapsible(false)
            .default_width(500.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label("Workspace path (.leapw):");
                ui.weak("Saves open reports, Graph Builder, row states, formulas, scripts, and a relative reference to your dataset (dataset is not duplicated).");
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.save_workspace_input)
                        .desired_width(f32::INFINITY)
                        .hint_text("/path/to/analysis.leapw"),
                );
                if let Some(ref err) = self.save_workspace_error {
                    ui.colored_label(egui::Color32::from_rgb(220, 90, 90), err);
                }
                ui.horizontal(|ui| {
                    if ui.button("Save Workspace").clicked() {
                        let raw = self.save_workspace_input.trim();
                        if raw.is_empty() {
                            self.save_workspace_error =
                                Some("please enter a destination .leapw path".to_string());
                        } else {
                            let mut p = PathBuf::from(raw);
                            if p.extension().is_none() {
                                p.set_extension(session::WORKSPACE_EXTENSION);
                            }
                            match self.save_workspace(&p) {
                                Ok(()) => {
                                    self.save_workspace_error = None;
                                    self.save_workspace_open = false;
                                }
                                Err(e) => self.save_workspace_error = Some(e.to_string()),
                            }
                        }
                    }
                    if ui.button("Cancel (Esc)").clicked() {
                        self.save_workspace_open = false;
                    }
                });
            });
    }

    fn render_missing_dataset_dialog(&mut self, ctx: &Context) {
        if !self.missing_dataset_open {
            return;
        }
        let mut apply_override = false;
        let mut close_now = false;
        egui::Window::new("Locate Referenced Dataset")
            .id(egui::Id::new("leap_missing_dataset_modal"))
            .collapsible(false)
            .default_width(520.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label("The dataset referenced by this workspace file could not be found:");
                if let Some(ref err) = self.missing_dataset_error {
                    ui.colored_label(egui::Color32::from_rgb(220, 90, 90), err);
                }
                ui.add_space(4.0);
                ui.label("Provide the dataset path (.csv or .parquet) to restore all reports & charts:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.missing_dataset_input)
                        .desired_width(f32::INFINITY)
                        .hint_text("/path/to/dataset.csv"),
                );
                ui.horizontal(|ui| {
                    if ui.button("Open with Dataset").clicked() {
                        apply_override = true;
                    }
                    if ui.button("Cancel (Esc)").clicked() {
                        close_now = true;
                    }
                });
            });
        if apply_override {
            let ds = PathBuf::from(self.missing_dataset_input.trim());
            if let (Some(ws_path), Some(doc)) = (
                self.missing_dataset_workspace_path.clone(),
                self.missing_dataset_doc.clone(),
            ) {
                match self.apply_workspace_doc(&ws_path, doc, Some(&ds)) {
                    Ok(()) => {}
                    Err(e) => self.missing_dataset_error = Some(e.to_string()),
                }
            }
        } else if close_now {
            self.missing_dataset_open = false;
            self.missing_dataset_workspace_path = None;
            self.missing_dataset_doc = None;
            self.missing_dataset_error = None;
        }
    }

    fn apply_sidebar_actions(&mut self) {
        let actions = self.sidebar.take_actions();
        for action in actions {
            match action {
                sidebar::SidebarAction::ModelingTypeCycled { column, new, .. } => {
                    if let Some(col) = Arc::make_mut(&mut self.table).columns_mut().get_mut(column) {
                        col.modeling_type = new;
                        self.sync_grid();
                    }
                }
                sidebar::SidebarAction::ClearSelection => {
                    self.clear_selection();
                }
                sidebar::SidebarAction::InvertSelection
                | sidebar::SidebarAction::ExcludeSelected
                | sidebar::SidebarAction::ClearExclusions
                | sidebar::SidebarAction::HideSelected
                | sidebar::SidebarAction::UnhideAll
                | sidebar::SidebarAction::LabelSelected
                | sidebar::SidebarAction::ClearLabels => {
                    // The sidebar already applied the flag change in O(N/64); share its Arc zero-copy.
                    self.row_states = Arc::clone(self.sidebar.compact_flags());
                    self.commit_row_states();
                }
                sidebar::SidebarAction::RunScript(id) => {
                    let _ = self.run_table_script(&id);
                }
                sidebar::SidebarAction::NoteChanged(_) => {}
            }
        }
    }

    /// Run a sidebar table script by id; see [`sidebar::TableScript`].
    ///
    /// - `distribution` / `fit_y_by_x`: execute a real analysis launch (opens
    ///   a real report window).
    /// - `graph_builder`: assign the script's X/Y columns and open the Graph Builder.
    pub fn run_table_script(&mut self, id: &str) -> Result<(), LeapError> {
        let script = self
            .sidebar
            .scripts
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or_else(|| LeapError::InvalidInput(format!("unknown table script {id:?}")))?;
        let payload: serde_json::Value = serde_json::from_str(&script.payload_json)
            .map_err(|e| LeapError::InvalidInput(format!("bad script payload: {e}")))?;
        let platform = payload.get("platform").and_then(|v| v.as_str()).unwrap_or("");
        let y: Vec<String> = payload.get("y").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        let x: Vec<String> = payload.get("x").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        let by: Vec<String> = payload.get("by").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        match platform {
            "graph_builder" => {
                let gb = &mut self.graph_builder;
                gb.x_col = x.first().cloned();
                gb.y_col = y.first().cloned();
                self.show_graph_builder = true;
                self.focused_report = None;
                Ok(())
            }
            "distribution" => {
                let req = LaunchRequest { platform: AnalysisPlatform::Distribution, y: y.clone(), x: vec![], by: vec![], weight: None, freq: None };
                self.run_launch(req)?;
                Ok(())
            }
            "fit_y_by_x" => {
                let req = LaunchRequest { platform: AnalysisPlatform::FitYByX, y: y.clone(), x: x.clone(), by: by.clone(), weight: None, freq: None };
                self.run_launch(req)?;
                Ok(())
            }
            "fit_model" => {
                let req = LaunchRequest { platform: AnalysisPlatform::FitModel, y: y.clone(), x: x.clone(), by: vec![], weight: None, freq: None };
                self.run_launch(req)?;
                Ok(())
            }
            "multivariate" => {
                let req = LaunchRequest { platform: AnalysisPlatform::Multivariate, y: y.clone(), x: vec![], by: vec![], weight: None, freq: None };
                self.run_launch(req)?;
                Ok(())
            }
            "contingency" => {
                let req = LaunchRequest { platform: AnalysisPlatform::Contingency, y: y.clone(), x: x.clone(), by: vec![], weight: None, freq: None };
                self.run_launch(req)?;
                Ok(())
            }
            _ => Err(LeapError::InvalidInput(format!("unhandled table script platform {platform:?}"))),
        }
    }

    /// Hide the selected rows (sidebar-side guard).
    pub fn hide_selected(&mut self) {
        self.sidebar.hide_selected();
        self.row_states = Arc::clone(self.sidebar.compact_flags());
        self.commit_row_states();
    }

    /// Unhide all rows.
    pub fn unhide_all(&mut self) {
        self.sidebar.unhide_all();
        self.row_states = Arc::clone(self.sidebar.compact_flags());
        self.commit_row_states();
    }

    /// Label the selected rows.
    pub fn label_selected(&mut self) {
        self.sidebar.label_selected();
        self.row_states = Arc::clone(self.sidebar.compact_flags());
        self.commit_row_states();
    }

    /// Trigger a report action on the first open report window.
    pub fn trigger_report_action(&mut self, action: &str) -> Result<(), LeapError> {
        let action = parse_report_action(action).ok_or_else(|| {
            LeapError::InvalidInput(format!("unknown report action {action:?}"))
        })?;
        let idx = self
            .report_windows
            .iter()
            .position(|w| w.open)
            .ok_or_else(|| LeapError::InvalidInput("no open report window".to_string()))?;
        self.apply_report_action(idx, action)
    }

    /// Materialize the current DOE design as the active dataset.
    pub fn doe_make_table(&mut self) -> bool {
        if self.doe_panel.design.is_none() {
            self.doe_panel.generate();
        }
        let Some((name, columns, rows)) = self.doe_panel.export_as_grid_data() else {
            return false;
        };
        // Clear the one-shot flag as well so the next render doesn't re-fire.
        let _ = self.doe_panel.take_make_table_request();
        self.load_dataset_cells(name, columns, rows);
        true
    }

    /// Arrange open report windows side-by-side (tiled).
    pub fn tile_open_reports(&mut self) {
        self.report_layout = ReportLayout::Tiled;
        self.report_layout_dirty = true;
    }

    /// Close every open floating report window.
    pub fn close_all_reports(&mut self) {
        for w in &mut self.report_windows {
            w.open = false;
        }
        self.focused_report = None;
    }

    /// Execute a report action for the given window (side effects).
    fn apply_report_action(&mut self, window_idx: usize, action: report::ReportAction) -> Result<(), LeapError> {
        match action {
            report::ReportAction::ToggleCiPi => Ok(()), // window already toggled `show_ci_pi`
            report::ReportAction::SaveResiduals => self.save_residuals_for_window(window_idx),
            report::ReportAction::SaveScriptToTable => self.save_script_for_window(window_idx),
            report::ReportAction::ExportSvg => self.export_report_svg(window_idx),
            report::ReportAction::ExportPng => self.export_report_png(window_idx),
            report::ReportAction::ExportJson => self.export_report_json(window_idx),
        }
    }

    /// Compute residuals for a Fit-Y-by-X / FitModel report and append them as
    /// a real numeric column `Residual(<y>)` to the active table.
    fn save_residuals_for_window(&mut self, window_idx: usize) -> Result<(), LeapError> {
        let visual = self.report_windows[window_idx].visual.clone();
        let mut residuals: Vec<(RowId, f64)> = Vec::new();
        let col_name: String = match visual {
            report::ReportVisual::FitYByX { points, intercept, slope, y_col, .. } => {
                for &(id, x, y) in &points {
                    let fit = intercept + slope * x;
                    residuals.push((id, y - fit));
                }
                format!("Residual({y_col})")
            }
            report::ReportVisual::FitModel { fitted, residuals: stored, y_col, .. } => {
                for (j, (id, _fx)) in fitted.iter().enumerate() {
                    let r = stored.get(j).copied().unwrap_or(0.0);
                    residuals.push((*id, r));
                }
                format!("Residual({y_col})")
            }
            _ => {
                self.report_windows[window_idx].status_message =
                    Some("no residuals available for this report".to_string());
                return Ok(());
            }
        };
        if residuals.is_empty() {
            self.report_windows[window_idx].status_message = Some("no points available for residuals".to_string());
            return Ok(());
        }
        // Unique column name if one already exists.
        let mut final_name = col_name.clone();
        let mut n = 2;
        while self.column_index(&final_name).is_some() {
            final_name = format!("{col_name} ({n})");
            n += 1;
        }
        let residual_map: HashMap<RowId, f64> = residuals.iter().copied().collect();
        let undo = UndoEntry::AddColumn {
            prev_history: self.history.clone(),
        };
        let ids = self.table.ids();
        let vals: Vec<Option<f64>> = ids
            .iter()
            .map(|&rid| residual_map.get(&RowId(rid)).copied())
            .collect();
        let meta = ColumnMeta {
            name: final_name.clone(),
            modeling_type: ModelingType::Continuous,
            units: Units::none(),
            nullable: true,
        };
        Arc::make_mut(&mut self.table).add_numeric_column(meta, vals)?;
        self.undo_stack.push(undo);
        self.redo_stack.clear();
        if self.undo_stack.len() > MAX_UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        self.history = History::new(DatasetVersion(self.version().0 + 1));
        self.sync_grid();
        self.commit_row_states();
        self.report_windows[window_idx].status_message = Some(format!(
            "saved residual column {final_name} ({} residuals)",
            residual_map.len()
        ));
        self.status_message = Some(format!("saved column {final_name}"));
        Ok(())
    }

    /// Append a runnable table script built from the window's launch request.
    fn save_script_for_window(&mut self, window_idx: usize) -> Result<(), LeapError> {
        let window = self.report_windows[window_idx].clone();
        let platform_str = platform_str_for(window.platform);
        let (label, payload) = match &window.launch_request {
            Some(req) => (
                window.title.clone(),
                serde_json::json!({
                    "platform": platform_str,
                    "y": req.y,
                    "x": req.x,
                    "by": req.by,
                    "weight": req.weight,
                    "freq": req.freq,
                }),
            ),
            None => match &window.visual {
                report::ReportVisual::FitYByX { x_col, y_col, .. } => (
                    window.title.clone(),
                    serde_json::json!({"platform": "fit_y_by_x", "y":[y_col], "x":[x_col]}),
                ),
                report::ReportVisual::Distribution { col, .. } => (
                    window.title.clone(),
                    serde_json::json!({"platform": "distribution", "y":[col]}),
                ),
                report::ReportVisual::FitModel { y_col, .. } => (
                    window.title.clone(),
                    serde_json::json!({"platform": "fit_model", "y":[y_col]}),
                ),
                report::ReportVisual::Multivariate { labels, .. } => (
                    window.title.clone(),
                    serde_json::json!({"platform": "multivariate", "y": labels}),
                ),
                report::ReportVisual::Contingency { x_col, y_col, .. } => (
                    window.title.clone(),
                    serde_json::json!({"platform": "contingency", "y":[y_col], "x":[x_col]}),
                ),
                report::ReportVisual::TextOnly { .. } => (window.title.clone(), serde_json::json!({"platform": platform_str})),
            },
        };
        let id = format!("script-{platform_str}-{}", window.id);
        let script = sidebar::TableScript {
            id: id.clone(),
            label,
            kind: platform_str.to_string(),
            payload_json: payload.to_string(),
        };
        self.sidebar.add_script(script);
        self.report_windows[window_idx].status_message = Some(format!("saved script {id} to table"));
        Ok(())
    }

    /// Write a publication-grade SVG file next to `source_path` (or the temp dir).
    fn export_report_svg(&mut self, window_idx: usize) -> Result<(), LeapError> {
        let window = self.report_windows[window_idx].clone();
        let path = self.report_export_path(&window, "svg");
        let target = plot_export::PlotExportTarget::Report {
            window_id: window.id,
            chart: None,
        };
        let _ = self.export_plot(
            &target,
            &path,
            leap_plot::export::ExportFormat::Svg,
            leap_plot::export::ExportOptions::default(),
        )?;
        self.report_windows[window_idx].status_message =
            Some(format!("exported SVG to {}", path.display()));
        Ok(())
    }

    /// Write a crisp 2x high-DPI PNG file next to `source_path` (or the temp dir).
    fn export_report_png(&mut self, window_idx: usize) -> Result<(), LeapError> {
        let window = self.report_windows[window_idx].clone();
        let path = self.report_export_path(&window, "png");
        let target = plot_export::PlotExportTarget::Report {
            window_id: window.id,
            chart: None,
        };
        let _ = self.export_plot(
            &target,
            &path,
            leap_plot::export::ExportFormat::Png,
            leap_plot::export::ExportOptions::default(),
        )?;
        self.report_windows[window_idx].status_message =
            Some(format!("exported PNG to {}", path.display()));
        Ok(())
    }

    /// Public structured JSON summary of an open report window (reused by MCP).
    #[must_use]
    pub fn report_results_json(&self, window_id: u64) -> Option<serde_json::Value> {
        let win = self.report_windows.iter().find(|w| w.id == window_id)?;
        Some(self.render_report_json(win))
    }

    /// Currently active fullscreen focus target (if any).
    #[must_use]
    pub fn fullscreen_target(&self) -> Option<&FullscreenTarget> {
        self.fullscreen_target.as_ref()
    }

    /// Enter or exit fullscreen focus mode explicitly.
    pub fn set_fullscreen(&mut self, target: Option<FullscreenTarget>) {
        self.fullscreen_target = target;
    }

    /// Exit fullscreen focus mode, restoring the original floating window geometry.
    pub fn exit_fullscreen(&mut self) {
        self.fullscreen_target = None;
    }

    /// Toggle fullscreen focus on the active engineering tab, Graph Builder, focused report, or linked scatter.
    pub fn toggle_fullscreen_active(&mut self) {
        if self.fullscreen_target.is_some() {
            self.fullscreen_target = None;
            return;
        }
        if let Some(tab) = self.engineering_tab {
            self.fullscreen_target = Some(FullscreenTarget::EngineeringTab {
                tab: Self::engineering_tab_key(tab).to_string(),
            });
            return;
        }
        if self.show_graph_builder {
            self.fullscreen_target = Some(FullscreenTarget::GraphBuilder);
            return;
        }
        if let Some(fid) = self.focused_report {
            if self.report_windows.iter().any(|w| w.id == fid && w.open) {
                self.fullscreen_target = Some(FullscreenTarget::ReportWindow { window_id: fid });
                return;
            }
        }
        if let Some(last) = self.report_windows.iter().rev().find(|w| w.open) {
            self.fullscreen_target = Some(FullscreenTarget::ReportWindow { window_id: last.id });
            return;
        }
        if self.workspace.profile == WorkspaceProfile::ModernDocked && self.is_ready() {
            self.fullscreen_target = Some(FullscreenTarget::LinkedPlot {
                chart_key: "scatter".to_string(),
            });
        }
    }

    /// Access the interactive Graph Builder UI state.
    #[must_use]
    pub fn interactive_graph_builder(&self) -> &plots::InteractiveGraphBuilder {
        &self.interactive_gb
    }

    /// Mutable access to the interactive Graph Builder UI state.
    pub fn interactive_graph_builder_mut(&mut self) -> &mut plots::InteractiveGraphBuilder {
        &mut self.interactive_gb
    }

    /// Default directory used for one-click SVG/PNG exports.
    #[must_use]
    pub fn default_export_dir(&self) -> PathBuf {
        if let Some(ref wp) = self.workspace_path {
            if let Some(parent) = wp.parent().filter(|p| !p.as_os_str().is_empty()) {
                return parent.to_path_buf();
            }
        }
        if let Some(ref src) = self.source_path {
            if let Some(parent) = src.parent().filter(|p| !p.as_os_str().is_empty()) {
                return parent.to_path_buf();
            }
        }
        std::env::temp_dir()
    }

    /// Open the unified Export Plot dialog for `target` and `format`.
    pub fn open_export_plot_dialog(
        &mut self,
        target: plot_export::PlotExportTarget,
        format: leap_plot::export::ExportFormat,
    ) {
        let dir = self.default_export_dir();
        self.export_dialog.open_for(target, format, &dir);
    }

    /// Export any LEAP chart/plot to SVG or high-DPI PNG.
    pub fn export_plot(
        &mut self,
        target: &plot_export::PlotExportTarget,
        path: &Path,
        format: leap_plot::export::ExportFormat,
        options: leap_plot::export::ExportOptions,
    ) -> Result<leap_plot::export::ExportOutcome, LeapError> {
        let out = plot_export::export_plot_to_file(self, target, path, format, options)?;
        self.status_message = Some(format!(
            "Exported {} ({:?}, {}x{} px) -> {}",
            target.display_name(),
            out.format,
            out.width_px,
            out.height_px,
            path.display()
        ));
        Ok(out)
    }

    /// Write a real JSON file next to `source_path` (or the temp dir).
    fn export_report_json(&mut self, window_idx: usize) -> Result<(), LeapError> {
        let window = self.report_windows[window_idx].clone();
        let path = self.report_export_path(&window, "json");
        let json = self.render_report_json(&window);
        let text = serde_json::to_string_pretty(&json)
            .map_err(|e| LeapError::InvalidInput(format!("cannot serialize report JSON: {e}")))?;
        std::fs::write(&path, text).map_err(|e| LeapError::Storage(format!("cannot write JSON {}: {e}", path.display())))?;
        self.report_windows[window_idx].status_message = Some(format!("exported JSON to {}", path.display()));
        Ok(())
    }

    fn report_export_path(&self, window: &report::ReportWindow, suffix: &str) -> PathBuf {
        let safe: String = window.title.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
        let safe: String = safe.chars().take(48).collect();
        let name = format!("report_{}_{safe}.{suffix}", window.id);
        if let Some(source) = self.source_path.as_ref() {
            if let Some(parent) = source.parent() {
                if !parent.as_os_str().is_empty() {
                    return parent.join(&name);
                }
            }
        }
        std::env::temp_dir().join(name)
    }

    fn render_report_json(&self, window: &report::ReportWindow) -> serde_json::Value {
        let mut obj = serde_json::json!({
            "title": window.title,
            "platform": format!("{:?}", window.platform),
            "window_id": window.id,
        });
        let visual = &window.visual;
        match visual {
            report::ReportVisual::Distribution { col, values, quantiles, moments } => {
                obj["visual"] = serde_json::json!({
                    "kind": "distribution",
                    "col": col,
                    "n": values.len(),
                    "quantiles": quantiles,
                    "moments": moments,
                });
            }
            report::ReportVisual::FitYByX { x_col, y_col, points, intercept, slope, n_used, summary, anova, params, .. } => {
                obj["visual"] = serde_json::json!({
                    "kind": "fit_y_by_x",
                    "x_col": x_col,
                    "y_col": y_col,
                    "n": n_used,
                    "intercept": intercept,
                    "slope": slope,
                    "summary": summary,
                    "anova": anova,
                    "params": params,
                    "points": points.iter().map(|(id, x, y)| serde_json::json!({"id": id.0, "x": x, "y": y})).collect::<Vec<_>>(),
                });
            }
            report::ReportVisual::FitModel { y_col, fitted, actual, residuals, summary, params } => {
                obj["visual"] = serde_json::json!({
                    "kind": "fit_model",
                    "y_col": y_col,
                    "n": actual.len(),
                    "summary": summary,
                    "params": params,
                    "fitted": fitted.iter().map(|(id, fx)| serde_json::json!({"id": id.0, "fitted": fx})).collect::<Vec<_>>(),
                    "actual": actual,
                    "residuals": residuals,
                });
            }
            report::ReportVisual::Multivariate { labels, corr_matrix, eigenvalues, scores } => {
                obj["visual"] = serde_json::json!({
                    "kind": "multivariate",
                    "labels": labels,
                    "corr_matrix": corr_matrix,
                    "eigenvalues": eigenvalues,
                    "scores": scores.iter().map(|(id, p1, p2)| serde_json::json!({"id": id.0, "pc1": p1, "pc2": p2})).collect::<Vec<_>>(),
                });
            }
            report::ReportVisual::Contingency { x_col, y_col, x_levels, y_levels, counts, stats } => {
                obj["visual"] = serde_json::json!({
                    "kind": "contingency",
                    "x_col": x_col,
                    "y_col": y_col,
                    "x_levels": x_levels,
                    "y_levels": y_levels,
                    "counts": counts,
                    "stats": stats,
                });
            }
            report::ReportVisual::TextOnly { lines } => {
                obj["visual"] = serde_json::json!({
                    "kind": "text_only",
                    "lines": lines,
                });
            }
        }
        obj
    }

    /// Select every non-excluded row in O(N/64) (strictly preserving `!(selected && excluded)`).
    pub fn select_all_rows(&mut self) {
        self.ensure_row_states();
        let rs = Arc::make_mut(&mut self.row_states);
        if !rs.is_empty() {
            rs.select_range(0, rs.len() - 1);
        }
        self.commit_row_states();
    }

    /// Hide AND exclude every currently selected row in one step in O(N/64) (`Ctrl+Shift+E`).
    pub fn hide_and_exclude_selected(&mut self) {
        self.ensure_row_states();
        let rs = Arc::make_mut(&mut self.row_states);
        rs.hide_selected();
        rs.exclude_selected();
        self.commit_row_states();
    }

    /// Clear exclusions, hidden flags, and labels across all rows in O(N/64) (`Ctrl+Shift+U`).
    pub fn clear_all_row_states(&mut self) {
        self.ensure_row_states();
        let rs = Arc::make_mut(&mut self.row_states);
        rs.clear_excluded();
        rs.clear_hidden();
        rs.clear_labeled();
        self.commit_row_states();
    }

    /// Close the active modal, topmost report window, Graph Builder, or engineering tab (`Ctrl+W`).
    pub fn close_active_window(&mut self) {
        if self.quick_search_open {
            self.quick_search_open = false;
        } else if self.shortcuts_open {
            self.shortcuts_open = false;
        } else if self.save_workspace_open {
            self.save_workspace_open = false;
        } else if self.missing_dataset_open {
            self.missing_dataset_open = false;
        } else if self.launch_open {
            self.launch_open = false;
        } else if self.import_open {
            self.import_open = false;
        } else if self.formula_open {
            self.formula_open = false;
        } else if self.summary_open {
            self.summary_open = false;
        } else if let Some(fid) = self.focused_report.take() {
            if let Some(w) = self.report_windows.iter_mut().find(|w| w.id == fid && w.open) {
                w.open = false;
                return;
            }
            if let Some(w) = self.report_windows.iter_mut().rev().find(|w| w.open) {
                w.open = false;
            }
        } else if let Some(w) = self.report_windows.iter_mut().rev().find(|w| w.open) {
            w.open = false;
        } else if self.show_graph_builder {
            self.show_graph_builder = false;
        } else if self.engineering_tab.is_some() {
            self.engineering_tab = None;
        }
    }

    /// Whether the Quick Search command palette is open.
    pub fn is_quick_search_open(&self) -> bool {
        self.quick_search_open
    }

    /// Whether the Keyboard Shortcuts reference modal is open.
    pub fn is_shortcuts_open(&self) -> bool {
        self.shortcuts_open
    }

    /// Last status message emitted by the application, if any.
    pub fn status_message(&self) -> Option<&str> {
        self.status_message.as_deref()
    }

    /// Open or close the Quick Search command palette.
    pub fn set_quick_search_open(&mut self, open: bool) {
        self.quick_search_open = open;
        if open {
            self.quick_search_query.clear();
        }
    }

    /// Open or close the Keyboard Shortcuts reference modal.
    pub fn set_shortcuts_open(&mut self, open: bool) {
        self.shortcuts_open = open;
        if open {
            self.shortcuts_filter.clear();
        }
    }

    /// Open or close the Save Workspace modal.
    pub fn set_save_workspace_open(&mut self, open: bool) {
        if open {
            self.open_save_workspace_dialog();
        } else {
            self.save_workspace_open = false;
        }
    }

    /// Show or hide the Graph Builder smoother layer.
    pub fn set_graph_builder_smoother(&mut self, show: bool) {
        self.interactive_gb.show_smoother = show;
    }

    /// Resolve the documentation landing target and (in non-test builds) open
    /// the OS browser. Never blocks; browser-spawn errors are ignored while
    /// the status message always shows the resolved URL.
    fn open_documentation(&mut self) {
        let target = documentation_target();
        self.status_message = Some(format!("Documentation: {target}"));
        if cfg!(not(test)) && std::env::var_os("LEAP_NO_BROWSER_OPEN").is_none() {
            spawn_browser_opener(&target);
        }
    }



    fn render_quick_search_modal(&mut self, ctx: &Context) {
        if !self.quick_search_open {
            return;
        }
        let mut chosen_action: Option<MenuAction> = None;
        let mut chosen_script: Option<String> = None;
        let mut close_now = false;
        let scripts = self.sidebar.scripts.clone();
        egui::Window::new("Quick Search")
            .id(egui::Id::new("leap_quick_search_modal"))
            .collapsible(false)
            .resizable(true)
            .default_width(460.0)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 90.0))
            .show(ctx, |ui| {
                let edit = ui.add(
                    egui::TextEdit::singleline(&mut self.quick_search_query)
                        .desired_width(f32::INFINITY)
                        .hint_text("Type a platform, action, or table script... (Enter to run)"),
                );
                edit.request_focus();
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.separator();

                let needle = self.quick_search_query.trim().to_lowercase();
                let mut first_action: Option<MenuAction> = None;
                let mut first_script: Option<String> = None;

                egui::ScrollArea::vertical()
                    .id_salt("quick_search_results")
                    .max_height(320.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        for script in &scripts {
                            if !needle.is_empty()
                                && !script.label.to_lowercase().contains(&needle)
                                && !script.kind.to_lowercase().contains(&needle)
                            {
                                continue;
                            }
                            if first_script.is_none() && first_action.is_none() {
                                first_script = Some(script.id.clone());
                            }
                            let label = format!("[Script] {}", script.label);
                            if ui.button(label).clicked() {
                                chosen_script = Some(script.id.clone());
                                close_now = true;
                            }
                        }
                        for &action in workspace::QUICK_SEARCH_ACTIONS {
                            let name = action.display_label();
                            let chord = action.shortcut_label();
                            if !needle.is_empty()
                                && !name.to_lowercase().contains(&needle)
                                && !chord.to_lowercase().contains(&needle)
                            {
                                continue;
                            }
                            if first_action.is_none() && first_script.is_none() {
                                first_action = Some(action);
                            }
                            let row_label = if chord.is_empty() {
                                name.to_string()
                            } else {
                                format!("{name} ({chord})")
                            };
                            if ui.button(row_label).clicked() {
                                chosen_action = Some(action);
                                close_now = true;
                            }
                        }
                    });

                if enter && chosen_action.is_none() && chosen_script.is_none() {
                    if let Some(sid) = first_script {
                        chosen_script = Some(sid);
                        close_now = true;
                    } else if let Some(act) = first_action {
                        chosen_action = Some(act);
                        close_now = true;
                    }
                }
                ui.separator();
                if ui.button("Close (Esc)").clicked() {
                    close_now = true;
                }
            });
        if close_now {
            self.quick_search_open = false;
        }
        if let Some(sid) = chosen_script {
            let _ = self.run_table_script(&sid);
        } else if let Some(action) = chosen_action {
            workspace::apply_event(&mut self.workspace, action);
            self.dispatch_menu_action(action);
        }
    }

    fn render_shortcuts_modal(&mut self, ctx: &Context) {
        if !self.shortcuts_open {
            return;
        }
        let profile = self.workspace.profile;
        let profile_name = match profile {
            WorkspaceProfile::ClassicWorkbench => "Classic Workbench",
            WorkspaceProfile::ModernDocked => "Modern Docked",
        };
        let entries = workspace::shortcut_reference_for_profile(profile);
        let mut open = self.shortcuts_open;
        let mut switch_profile = false;
        egui::Window::new(format!("Keyboard Shortcuts — {profile_name}"))
            .id(egui::Id::new("leap_shortcuts_modal"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .min_width(520.0)
            .min_height(260.0)
            .default_width(620.0)
            .default_height(500.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(format!("Active profile: {profile_name}"));
                    ui.separator();
                    if ui.small_button("Switch Profile (Ctrl+Shift+P)").clicked() {
                        switch_profile = true;
                    }
                });
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.shortcuts_filter)
                        .desired_width(f32::INFINITY)
                        .hint_text("Filter shortcuts by key or action... (F1 / Ctrl+/) to toggle, (Esc) to close"),
                );
                ui.separator();
                let needle = self.shortcuts_filter.trim().to_lowercase();
                // Pin a solid scrollbar to the absolute right edge of the popup.
                ui.style_mut().spacing.scroll = egui::style::ScrollStyle::solid();
                egui::ScrollArea::vertical()
                    .id_salt(("shortcuts_ref_scroll", profile_name))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let mut current_cat = "";
                        let mut shown = 0usize;
                        for &(cat, chord, desc) in entries {
                            if !needle.is_empty()
                                && !cat.to_lowercase().contains(&needle)
                                && !chord.to_lowercase().contains(&needle)
                                && !desc.to_lowercase().contains(&needle)
                            {
                                continue;
                            }
                            if cat != current_cat {
                                if !current_cat.is_empty() {
                                    ui.add_space(8.0);
                                }
                                ui.strong(cat);
                                current_cat = cat;
                            }
                            shown += 1;
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    egui::vec2(226.0, 18.0),
                                    egui::Label::new(
                                        egui::RichText::new(format!("({chord})")).monospace().strong(),
                                    ),
                                );
                                ui.label(desc);
                            });
                        }
                        if shown == 0 {
                            ui.weak("No shortcuts match that filter in the active profile.");
                        }
                    });
            });
        self.shortcuts_open = open;
        if switch_profile {
            self.workspace.cycle_profile();
        }
    }

    /// Focus Data Table (`Ctrl+1`): dismiss floating modals and graph builder.
    pub fn focus_table(&mut self) {
        self.show_graph_builder = false;
        self.launch_open = false;
        self.summary_open = false;
        self.formula_open = false;
        self.quick_search_open = false;
        self.shortcuts_open = false;
        self.save_workspace_open = false;
        self.missing_dataset_open = false;
    }

    /// Export the interactive Graph Builder canvas to a publication-grade SVG file.
    fn export_interactive_graph_svg(&mut self) {
        let path = self.default_export_dir().join("leap_graph_builder.svg");
        match self.export_plot(
            &plot_export::PlotExportTarget::GraphBuilder,
            &path,
            leap_plot::export::ExportFormat::Svg,
            leap_plot::export::ExportOptions::default(),
        ) {
            Ok(_) => {
                self.interactive_gb.status_message =
                    Some(format!("SVG exported to {}", path.display()));
            }
            Err(e) => {
                self.interactive_gb.status_message = Some(format!("SVG export failed: {e}"));
            }
        }
    }

    /// Export the interactive Graph Builder canvas to a crisp 2x high-DPI PNG file.
    fn export_interactive_graph_png(&mut self) {
        let path = self.default_export_dir().join("leap_graph_builder.png");
        match self.export_plot(
            &plot_export::PlotExportTarget::GraphBuilder,
            &path,
            leap_plot::export::ExportFormat::Png,
            leap_plot::export::ExportOptions::default(),
        ) {
            Ok(_) => {
                self.interactive_gb.status_message =
                    Some(format!("PNG exported to {}", path.display()));
            }
            Err(e) => {
                self.interactive_gb.status_message = Some(format!("PNG export failed: {e}"));
            }
        }
    }

    /// Append a runnable side-panel script built from the current Graph Builder panel.
    fn add_script_from_graph_builder(&mut self) {
        let x = self.graph_builder.x_col.clone().unwrap_or_default();
        let y = self.graph_builder.y_col.clone().unwrap_or_default();
        let payload = serde_json::json!({"platform": "graph_builder", "x": [x], "y": [y]}).to_string();
        let id = format!("script-graph-builder-{}", self.next_report_window_id);
        self.next_report_window_id += 1;
        let script = sidebar::TableScript {
            id: id.clone(),
            label: format!("Graph Builder ({y} vs {x})"),
            kind: "graph_builder".to_string(),
            payload_json: payload,
        };
        self.sidebar.add_script(script);
        self.interactive_gb.status_message = Some(format!("saved script {id} to table"));
    }

    /// Replace the active dataset with `(name, columns, rows)` — used by the DOE design export.
    fn load_dataset_cells(&mut self, name: String, columns: Vec<ColumnMeta>, rows: Vec<Vec<CellValue>>) {
        let new_version = DatasetVersion(self.version().0 + 1);
        let n_rows = rows.len();
        let ids: Vec<u64> = (0..n_rows as u64).collect();
        let table = ColumnarTable::from_rows(columns.clone(), &rows, ids)
            .unwrap_or_else(|_| ColumnarTable::empty());
        self.table = Arc::new(table);
        self.row_states = Arc::new(CompactRowStates::new(n_rows));
        self.selection = SelectionSet::new();
        self.linked = LinkedPlots::new();
        self.analysis = AnalysisState::new(new_version);
        self.saved_analyses.clear();
        self.sort_view = None;
        self.filter_view = None;
        self.dataset_id = format!("dataset-{}", &random_hex()[..8]);
        self.source_path = None;
        self.is_demo_dataset = false;
        self.dataset_label = Some(name.clone());
        self.formula_columns.clear();
        self.report_windows.clear();
        self.focused_report = None;
        self.report_layout = ReportLayout::default();
        self.report_tree = Vec::new();
        self.last_launch = None;
        self.history = History::new(new_version);
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.x_col = None;
        self.y_col = None;
        self.sidebar = sidebar::Sidebar::new(name, new_version.0, columns, n_rows)
            .with_compact_flags(Arc::clone(&self.row_states));
        self.sidebar.scripts = Vec::new();
        self.sync_grid();
        self.commit_row_states();
        self.sidebar_synced_key = (
            self.version().0,
            self.table.row_count(),
            self.table.column_count(),
        );
        self.status_message = Some(format!(
            "DOE design materialized: {} rows",
            self.table.row_count()
        ));
    }

    /// Classic Workbench profile: table-first layout. Left 3-pane sidebar +
    /// full-width virtualized grid; analysis output lives in floating multi
    /// windows; the Graph Builder is a dedicated floating window.
    fn render_classic(&mut self, ctx: &Context) {
        // Rebuild the sidebar only on dataset shape/version changes (avoids
        // discarding widget focus/scroll every frame).
        let sync_key = (
            self.version().0,
            self.table.row_count(),
            self.table.column_count(),
        );
        if self.sidebar_synced_key != sync_key {
            self.refresh_sidebar();
            self.sidebar_synced_key = sync_key;
        }
        // Propagate gutter badges in O(1) via Arc pointer equality check.
        if !Arc::ptr_eq(&self.grid.row_states, &self.row_states) {
            self.grid.set_compact_row_states(Arc::clone(&self.row_states));
        }
        self.sidebar.render_panes(ctx);
        self.apply_sidebar_actions();

        // Quick-launch toolbar (rendered directly under the top menu bar).
        let open_titles: Vec<(u64, String)> = self
            .report_windows
            .iter()
            .filter(|w| w.open)
            .map(|w| (w.id, w.title.clone()))
            .collect();
        let mut quick_events = Vec::new();
        let mut quick_focus: Option<u64> = None;
        if self.workspace.show_toolbar {
            egui::TopBottomPanel::top("quick_toolbar").show(ctx, |ui| {
                let (events, focus_report) = workspace::render_quick_toolbar(
                    ui,
                    &self.workspace,
                    &open_titles,
                    self.show_graph_builder,
                );
                quick_events = events;
                quick_focus = focus_report;
            });
        }
        for action in quick_events {
            self.dispatch_menu_action(action);
        }
        if let Some(id) = quick_focus {
            self.focused_report = Some(id);
        }

        // Full-width central grid (no permanent right rail; Undo/Redo live in Quick Toolbar).
        egui::CentralPanel::default().show(ctx, |ui| {
            if self.analysis.refit_requested {
                let _ = self.refit_if_stale();
                self.analysis.reset_refit_request();
            }
            if let Some(ref msg) = self.status_message {
                ui.horizontal(|ui| {
                    ui.weak(msg);
                });
                ui.separator();
            }
            self.grid.show_in_ui(ui);
        });
        self.sync_after_grid(ctx);

        self.render_report_windows(ctx);
        self.render_graph_builder_window(ctx);
    }

    /// Propagate Data Grid row-selection changes and column-header menu actions
    /// back into the app's canonical selection, row states, and 3-pane sidebar.
    fn sync_after_grid(&mut self, ctx: &Context) {
        if self.grid.selection != self.selection {
            let next_sel = self.grid.selection.clone();
            self.set_selection(next_sel);
            // Enforce the strict !(selected && excluded) invariant across all views.
            self.commit_row_states();
            ctx.request_repaint();
        }
        let header_actions = self.grid.take_header_actions();
        if !header_actions.is_empty() {
            for action in header_actions {
                match action {
                    grid::GridHeaderAction::SortAsc(col) => {
                        if let Some(c) = self.table.columns().get(col) {
                            let name = c.name.clone();
                            self.set_sort_view(&name, SortOrder::Ascending);
                        }
                    }
                    grid::GridHeaderAction::SortDesc(col) => {
                        if let Some(c) = self.table.columns().get(col) {
                            let name = c.name.clone();
                            self.set_sort_view(&name, SortOrder::Descending);
                        }
                    }
                    grid::GridHeaderAction::ClearSort => {
                        self.clear_sort();
                    }
                    grid::GridHeaderAction::CycleModelingType(col) => {
                        if let Some(c) = Arc::make_mut(&mut self.table).columns_mut().get_mut(col) {
                            c.modeling_type = match c.modeling_type {
                                ModelingType::Continuous => ModelingType::Nominal,
                                ModelingType::Nominal => ModelingType::Ordinal,
                                ModelingType::Ordinal => ModelingType::Continuous,
                            };
                            self.sync_grid();
                            self.refresh_sidebar();
                        }
                    }
                    grid::GridHeaderAction::NewFormulaColumn => {
                        self.formula_open = true;
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    /// Render detachable Update Available and What's New dialogs.
    fn render_updater_dialogs(&mut self, ctx: &Context) {
        let detached = self.workspace.detached_windows;
        let has_unsaved = !self.undo_stack.is_empty();

        if self.updater.dialog_open {
            let mut open = self.updater.dialog_open;
            let title = match &self.updater.status {
                updater_ui::UpdaterStatus::Available(info) => {
                    format!("LEAP Update Available — v{}", info.latest_version)
                }
                updater_ui::UpdaterStatus::ReadyToRestart { new_version, .. } => {
                    format!("LEAP v{new_version} Ready to Restart")
                }
                _ => "LEAP Software Update".to_string(),
            };
            let dialog_ctx = ctx.clone();
            show_detachable_window(
                ctx,
                egui::ViewportId::from_hash_of("leap_updater_dialog_win"),
                egui::Id::new("leap_updater_dialog"),
                &title,
                egui::vec2(640.0, 520.0),
                None,
                false,
                egui::vec2(480.0, 320.0),
                detached,
                &mut open,
                |ui, _| {
                    self.updater
                        .render_update_dialog_contents(ui, &dialog_ctx, has_unsaved);
                },
            );
            if !open && !matches!(self.updater.status, updater_ui::UpdaterStatus::Installing(_)) {
                self.updater.dialog_open = false;
            }
        }

        if self.updater.whats_new_open {
            let mut open = self.updater.whats_new_open;
            let title = format!("What's New in LEAP v{}", leap_updater::CURRENT_VERSION);
            show_detachable_window(
                ctx,
                egui::ViewportId::from_hash_of("leap_whats_new_win"),
                egui::Id::new("leap_whats_new_dialog"),
                &title,
                egui::vec2(620.0, 480.0),
                None,
                false,
                egui::vec2(460.0, 300.0),
                detached,
                &mut open,
                |ui, _| {
                    self.updater.render_whats_new_contents(ui);
                },
            );
            if !open {
                self.updater.whats_new_open = false;
            }
        }
    }

    /// Floating Multi-Window Reports (detachable native OS windows or docked floating windows).
    fn render_report_windows(&mut self, ctx: &Context) {
        if self.report_windows.is_empty() { return; }
        let screen = ctx.screen_rect();
        let open_count = self.report_windows.iter().filter(|w| w.open).count().max(1);
        let left_margin = 268.0_f32.min(screen.width() * 0.24);
        let avail_w = (screen.width() - left_margin - 24.0).max(400.0);
        let gap = 16.0_f32;
        let tile_w = ((avail_w - gap * (open_count.saturating_sub(1)) as f32) / open_count as f32)
            .clamp(380.0, 580.0);
        let w_width = match self.report_layout {
            ReportLayout::Tiled => tile_w,
            ReportLayout::Cascade => (screen.width() * 0.34).clamp(420.0, 620.0),
        };
        let w_height = (screen.height() * 0.62).clamp(380.0, 560.0);
        let force_pos = self.report_layout_dirty;
        let detached = self.workspace.detached_windows;
        let ids: Vec<u64> = self.report_windows.iter().filter(|w| w.open).map(|w| w.id).collect();
        let mut toggle_detach = false;
        for (i, id) in ids.iter().enumerate() {
            if matches!(
                &self.fullscreen_target,
                Some(
                    FullscreenTarget::ReportWindow { window_id }
                        | FullscreenTarget::ReportChart { window_id, .. }
                ) if window_id == id
            ) {
                continue;
            }
            let idx = self.report_windows.iter().position(|w| w.id == *id).unwrap();
            let (x, y) = match self.report_layout {
                ReportLayout::Tiled => (left_margin + i as f32 * (tile_w + gap), 84.0),
                ReportLayout::Cascade => (left_margin + i as f32 * 36.0, 84.0 + i as f32 * 36.0),
            };
            let title_for_window = self.report_windows[idx].title.clone();
            let mut open = self.report_windows[idx].open;
            let mut sel = self.selection.clone();
            let states = Arc::clone(&self.row_states);
            let table = Arc::clone(&self.table);
            let mut focus_after: Option<u64> = None;
            show_detachable_window(
                ctx,
                egui::ViewportId::from_hash_of(("leap_report_win", *id)),
                egui::Id::new(("report_window", *id)),
                &title_for_window,
                egui::vec2(w_width, w_height),
                Some(egui::pos2(x, y)),
                force_pos,
                egui::vec2(340.0, 260.0),
                detached,
                &mut open,
                |ui, _is_native| {
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button(if detached { "Dock" } else { "Pop Out" })
                                .on_hover_text("Toggle between movable native OS window and docked window")
                                .clicked()
                            {
                                toggle_detach = true;
                            }
                        });
                    });
                    self.report_windows[idx].render_contents_compact(
                        ui,
                        &mut sel,
                        &states,
                        table.ids(),
                    );
                    if ui.response().clicked() {
                        focus_after = Some(*id);
                    }
                },
            );
            self.sync_brushed_selection(ctx, sel);
            if let Some(fid) = focus_after {
                self.focused_report = Some(fid);
            }
            self.report_windows[idx].open = open;
            let actions = self.report_windows[idx].take_actions();
            for action in actions {
                let _ = self.apply_report_action(idx, action);
            }
            let exports = self.report_windows[idx].take_export_requests();
            for req in exports {
                let target = plot_export::PlotExportTarget::Report {
                    window_id: *id,
                    chart: req.chart_key,
                };
                if req.open_dialog {
                    self.open_export_plot_dialog(target, req.format);
                } else {
                    let path = self.default_export_dir().join(format!(
                        "{}.{}",
                        target.filename_stem(),
                        req.format.extension()
                    ));
                    let _ = self.export_plot(&target, &path, req.format, leap_plot::export::ExportOptions::default());
                }
            }
            if let Some(chart_opt) = self.report_windows[idx].take_fullscreen_request() {
                self.focused_report = Some(*id);
                self.fullscreen_target = Some(match chart_opt {
                    Some(chart_key) => FullscreenTarget::ReportChart {
                        window_id: *id,
                        chart_key,
                    },
                    None => FullscreenTarget::ReportWindow { window_id: *id },
                });
            }
        }
        if toggle_detach {
            self.workspace.set_detached_windows(!detached);
        }
        self.report_layout_dirty = false;
    }

    /// Dedicated Interactive Graph Builder window (detachable native OS window or docked).
    fn render_graph_builder_window(&mut self, ctx: &Context) {
        if !self.show_graph_builder || matches!(self.fullscreen_target, Some(FullscreenTarget::GraphBuilder)) {
            return;
        }
        let screen = ctx.screen_rect();
        let w_width = 940.0f32.min((screen.width() - 60.0).max(640.0));
        let w_height = 540.0f32.min((screen.height() - 100.0).max(380.0));
        let x = ((screen.width() - w_width) * 0.5).max(20.0);
        let y = ((screen.height() - w_height) * 0.22).max(84.0);
        let table = Arc::clone(&self.table);
        let version = self.version().0;
        let mut selection = self.selection.clone();
        let mut open = self.show_graph_builder;
        let detached = self.workspace.detached_windows;
        self.interactive_gb.is_fullscreen = false;
        self.interactive_gb.is_detached = detached;
        let mut mutated_row_states = false;

        show_detachable_window(
            ctx,
            egui::ViewportId::from_hash_of("leap_graph_builder_win"),
            egui::Id::new("interactive_graph_builder"),
            "Graph Builder",
            egui::vec2(w_width, w_height),
            Some(egui::pos2(x, y)),
            false,
            egui::vec2(640.0, 380.0),
            detached,
            &mut open,
            |ui, _is_native| {
                mutated_row_states = self.interactive_gb.render_window_contents_columnar_arc(
                    ui,
                    &mut self.graph_builder,
                    &table,
                    version,
                    &mut self.row_states,
                    &mut selection,
                );
            },
        );
        self.show_graph_builder = open;
        if mutated_row_states {
            self.commit_row_states();
            ctx.request_repaint();
        } else {
            self.sync_brushed_selection(ctx, selection);
        }
        let actions = self.interactive_gb.take_actions();
        for action in actions {
            match action {
                plots::GraphBuilderAction::ExportSvg => self.export_interactive_graph_svg(),
                plots::GraphBuilderAction::ExportPng => self.export_interactive_graph_png(),
                plots::GraphBuilderAction::ExportDialog => {
                    self.open_export_plot_dialog(
                        plot_export::PlotExportTarget::GraphBuilder,
                        leap_plot::export::ExportFormat::Svg,
                    );
                }
                plots::GraphBuilderAction::ToggleFullscreen => {
                    self.set_fullscreen(Some(FullscreenTarget::GraphBuilder));
                }
                plots::GraphBuilderAction::ToggleDetached => {
                    self.workspace.set_detached_windows(!detached);
                }
                plots::GraphBuilderAction::SaveScriptToTable => self.add_script_from_graph_builder(),
                plots::GraphBuilderAction::Reset => {}
                plots::GraphBuilderAction::Close => self.show_graph_builder = false,
            }
        }
    }
    /// Modern Docked profile (G3 baseline): top chrome + linked plots left +
    /// analysis right + central grid.
    fn render_modern(&mut self, ctx: &Context) {
        egui::TopBottomPanel::bottom("leap_chrome").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.weak(if self.is_ready() {
                    format!(
                        "{} rows · v{} · {} cols",
                        self.table.row_count(),
                        self.version().0,
                        self.table.column_count()
                    )
                } else {
                    "no data".to_string()
                });
                ui.add_space(8.0);
                if ui.button("Undo").clicked() {
                    self.undo();
                }
                if ui.button("Redo").clicked() {
                    self.redo();
                }
                if ui.button("Fit OLS").clicked() {
                    if let (Some(x), Some(y)) = (self.x_col.clone(), self.y_col.clone()) {
                        let _ = self.fit_ols(&x, &y);
                    }
                }
                if self.analysis.refit_requested {
                    let _ = self.refit_if_stale();
                    self.analysis.reset_refit_request();
                }
            });
        });

        let left_screen_w = ctx.screen_rect().width().max(640.0);
        let left_default = (left_screen_w * 0.28).clamp(200.0, 340.0);
        let left_max = (left_screen_w * 0.36).max(220.0);
        let mut linked_mutated = false;
        egui::SidePanel::left("left_panel")
            .resizable(true)
            .default_width(left_default)
            .min_width(170.0)
            .max_width(left_max)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("modern_left_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.heading("Linked plots");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("Fullscreen").clicked() {
                                    self.set_fullscreen(Some(FullscreenTarget::LinkedPlot {
                                        chart_key: "scatter".to_string(),
                                    }));
                                }
                                if ui.small_button("PNG").clicked() {
                                    self.open_export_plot_dialog(
                                        plot_export::PlotExportTarget::LinkedScatter,
                                        leap_plot::export::ExportFormat::Png,
                                    );
                                }
                                if ui.small_button("SVG").clicked() {
                                    self.open_export_plot_dialog(
                                        plot_export::PlotExportTarget::LinkedScatter,
                                        leap_plot::export::ExportFormat::Svg,
                                    );
                                }
                            });
                        });
                        let table = Arc::clone(&self.table);
                        let version = self.version().0;
                        let x_col = self.x_col.clone().unwrap_or_else(|| "x".to_string());
                        let y_col = self.y_col.clone().unwrap_or_else(|| "y".to_string());
                        linked_mutated = self.linked.render_columnar_arc(
                            ui,
                            &table,
                            version,
                            &x_col,
                            &y_col,
                            &mut self.row_states,
                            12,
                        );
                    });
            });
        if linked_mutated {
            self.commit_row_states();
            ctx.request_repaint();
        }

        let screen_w = ctx.screen_rect().width().max(640.0);
        let right_default = (screen_w * 0.30).clamp(210.0, 360.0);
        let right_max = (screen_w * 0.38).max(230.0);
        egui::SidePanel::right("right_panel")
            .resizable(true)
            .default_width(right_default)
            .min_width(180.0)
            .max_width(right_max)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("modern_right_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.heading("Analysis");
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if self.analysis.result.is_some() {
                                    if ui.small_button("Fullscreen").clicked() {
                                        self.set_fullscreen(Some(FullscreenTarget::LinkedPlot {
                                            chart_key: "profiler".to_string(),
                                        }));
                                    }
                                    if ui.small_button("PNG").clicked() {
                                        self.open_export_plot_dialog(
                                            plot_export::PlotExportTarget::AnalysisProfiler,
                                            leap_plot::export::ExportFormat::Png,
                                        );
                                    }
                                    if ui.small_button("SVG").clicked() {
                                        self.open_export_plot_dialog(
                                            plot_export::PlotExportTarget::AnalysisProfiler,
                                            leap_plot::export::ExportFormat::Svg,
                                        );
                                    }
                                }
                            });
                        });
                        self.analysis.current_version = self.version();
                        analysis::show(ui, &mut self.analysis);
                    });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            self.grid.show_in_ui(ui);
        });
        self.sync_after_grid(ctx);
    }

}

impl Default for LeapApp {
    fn default() -> Self {
        Self::new()
    }
}

impl eframe::App for LeapApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.render(ctx);
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        if let Some(gl) = gl {
            self.interactive_gb.destroy_gpu(gl);
            self.linked.destroy_gpu(gl);
        }
    }
}

// ── file helpers ─────────────────────────────────────────────────────────

fn random_hex() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    let seed = nanos ^ (pid << 64);
    format!("{seed:032x}")
}

fn temp_file(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("leap-{tag}-{}-{nanos}.csv", std::process::id()))
}

fn parse_cell_text(raw: &str) -> CellValue {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return CellValue::Null;
    }
    let is_int_shape = if let Some(rest) = trimmed.strip_prefix('-') {
        !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
    } else {
        trimmed.chars().all(|c| c.is_ascii_digit())
    };
    if is_int_shape {
        if let Ok(v) = trimmed.parse::<i64>() {
            return CellValue::Int(v);
        }
    }
    if let Ok(v) = trimmed.parse::<f64>() {
        if v.is_finite() {
            return CellValue::Float(v);
        }
    }
    CellValue::Text(trimmed.to_string())
}

fn diagnostics_from_residual(d: &leap_stats::diagnostics::ResidualDiagnostics) -> leap_core::DiagnosticsResult {
    let mut residuals: Vec<f64> = d.rows.iter().map(|r| r.raw_residual).collect();
    let n = residuals.len().max(1);
    let mean = residuals.iter().copied().sum::<f64>() / residuals.len().max(1) as f64;
    for r in residuals.iter_mut() {
        *r -= mean;
    }
    let var = residuals.iter().map(|r| r * r).sum::<f64>() / n as f64;
    let sd = var.sqrt();
    let mean_abs = residuals.iter().map(|r| r.abs()).sum::<f64>() / n as f64;
    let skew = if var > 0.0 {
        let m3 = residuals.iter().map(|r| r * r * r).sum::<f64>() / n as f64;
        m3 / (var.powf(1.5))
    } else {
        0.0
    };
    let kurtosis = if var > 0.0 {
        let m4 = residuals.iter().map(|r| r * r * r * r).sum::<f64>() / n as f64;
        m4 / (var * var)
    } else {
        0.0
    };
    leap_core::DiagnosticsResult {
        n_used: d.n_used,
        mean_residual: mean,
        residual_sd: sd,
        skewness: skew,
        kurtosis,
        mean_abs_residual: mean_abs,
    }
}

fn build_profiler_grid(
    xs: &[f64],
    ys: &[f64],
    x_col: &str,
    bin_count: usize,
) -> leap_core::ProfilerGrid {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for &x in xs {
        if x < lo {
            lo = x;
        }
        if x > hi {
            hi = x;
        }
    }
    if !lo.is_finite() || !hi.is_finite() || lo >= hi {
        return leap_core::ProfilerGrid::default();
    }
    let step = (hi - lo) / bin_count as f64;
    let mut slices = Vec::new();
    let mut factor_order = Vec::new();
    for i in 0..bin_count {
        let bin_lo = lo + i as f64 * step;
        let bin_hi = if i + 1 == bin_count { hi } else { lo + (i + 1) as f64 * step };
        let pairs: Vec<(f64, f64)> = xs
            .iter()
            .zip(ys.iter())
            .map(|(&x, &y)| (x, y))
            .filter(|&(x, _)| x >= bin_lo && (i + 1 == bin_count || x < bin_hi))
            .collect();
        if pairs.is_empty() {
            continue;
        }
        let mean_y = pairs.iter().map(|&(_, y)| y).sum::<f64>() / pairs.len() as f64;
        let var = pairs.iter().map(|&(_, y)| (y - mean_y).powi(2)).sum::<f64>() / pairs.len() as f64;
        let sd = var.sqrt();
        factor_order.push(x_col.to_string());
        slices.push(leap_core::ProfilerSlice {
            factor: x_col.to_string(),
            level: format!("{x_col}\u{2265}{bin_lo:.2},{bin_hi:.2})"),
            mean: mean_y,
            sd,
            n: pairs.len(),
        });
    }
    leap_core::ProfilerGrid { slices, factor_order }
}

// ── tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn write_sample_csv(dir: &Path) -> PathBuf {
        let path = dir.join("data.csv");
        std::fs::write(&path, "x,y\n1.0,2.0\n2.0,4.0\n3.0,6.0\n").unwrap();
        path
    }

    #[test]
    fn import_csv_populates_grid_and_columns() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_sample_csv(dir.path());
        let mut app = LeapApp::new();
        app.import_file(&path).unwrap();
        assert_eq!(app.rows().len(), 3);
        assert_eq!(app.columns().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["x", "y"]);
        assert_eq!(app.ids(), &[0u64, 1, 2]);
        assert!(app.is_ready());
    }

    #[test]
    fn edit_cell_round_trips_through_undo_and_redo() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_sample_csv(dir.path());
        let mut app = LeapApp::new();
        app.import_file(&path).unwrap();
        assert!(app.edit_cell(0, "x", "3.5").unwrap());
        assert!(matches!(app.rows()[0][0], CellValue::Float(v) if (v - 3.5).abs() < 1e-12));
        assert!(app.undo());
        assert!(matches!(app.rows()[0][0], CellValue::Float(v) if (v - 1.0).abs() < 1e-12));
        assert!(app.redo());
        assert!(matches!(app.rows()[0][0], CellValue::Float(v) if (v - 3.5).abs() < 1e-12));
    }

    #[test]
    fn fit_ols_populates_analysis_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = write_sample_csv(dir.path());
        let mut app = LeapApp::new();
        app.import_file(&path).unwrap();
        let report = app.fit_ols("x", "y").unwrap();
        assert_eq!(report.n_used, 3);
        assert!(report.coefficients.len() >= 2);
        assert!(app.analysis().result.is_some());
    }

    #[test]
    fn csv_import_handles_quotes_and_empty_cells_zero_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("quoted.csv");
        std::fs::write(&path, "a,b\n\"1,5\",y\n,\n").unwrap();
        let mut app = LeapApp::new();
        app.import_file(&path).unwrap();
        assert_eq!(app.row_count(), 2);
        assert_eq!(app.columns().iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        assert_eq!(app.table().cell(0, 0), CellValue::Text("1,5".to_string()));
        assert_eq!(app.table().cell(0, 1), CellValue::Text("y".to_string()));
        assert_eq!(app.table().cell(1, 0), CellValue::Null);
        assert_eq!(app.table().cell(1, 1), CellValue::Null);
        assert!(Arc::ptr_eq(app.table(), app.grid().data.table()));
    }

    #[test]
    fn columnar_delta_undo_detached_fallback_and_gpu_staging_10k() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("points_10k.csv");
        let n = 10_000usize;
        let mut csv = String::with_capacity(n * 24);
        csv.push_str("x,y\n");
        for i in 0..n {
            let x = i as f64 * 0.01;
            let y = (x * 0.3).sin() * 10.0 + x * 0.5;
            csv.push_str(&format!("{x:.4},{y:.4}\n"));
        }
        std::fs::write(&path, csv).unwrap();

        let mut app = LeapApp::new();
        app.import_file(&path).unwrap();
        assert_eq!(app.row_count(), n);
        assert!(app.workspace().detached_windows, "detached_windows must default to true");
        assert!(
            Arc::ptr_eq(app.table(), app.grid().data.table()),
            "grid must share ColumnarTable zero-copy"
        );
        assert!(
            Arc::ptr_eq(app.compact_row_states(), app.grid().compact_row_states()),
            "grid must share CompactRowStates zero-copy"
        );

        // O(1) delta cell edit + undo + redo without rebuilding Arrow buffers.
        let orig = app.table().cell(42, 0);
        assert!(app.edit_cell(42, "x", "999.25").unwrap());
        assert_eq!(app.table().cell(42, 0), CellValue::Float(999.25));
        assert!(app.undo());
        assert_eq!(app.table().cell(42, 0), orig);
        assert!(app.redo());
        assert_eq!(app.table().cell(42, 0), CellValue::Float(999.25));
        assert!(app.undo());

        // Open Graph Builder with detached_windows=true and render headless:
        // must seamlessly fall back via ViewportClass::Embedded and stage 10k vertices onto GPU canvas.
        app.set_show_graph_builder(true);
        app.graph_builder_mut().set_x(Some("x".to_string()));
        app.graph_builder_mut().set_y(Some("y".to_string()));
        app.set_graph_builder_smoother(true);

        let ctx = Context::default();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::Vec2::new(1280.0, 800.0),
        ));
        let out1 = ctx.run(raw.clone(), |ctx| app.render(ctx));
        assert!(!out1.shapes.is_empty(), "headless detached fallback must render");
        assert_eq!(
            app.gpu_telemetry().vertex_count,
            n,
            "10k scatter points must stage onto GpuScatterCanvas"
        );

        // Pan/zoom viewport bounds and re-render: cached key must NOT trigger re-upload.
        let before_bounds = app.interactive_graph_builder().gpu_canvas().view_bounds();
        let zoomed = before_bounds.pan(1.0, -0.5).zoom_about(50.0, 25.0, 0.5);
        app.interactive_graph_builder_mut()
            .gpu_canvas_mut()
            .set_view_bounds(zoomed);
        let key = gpu_plot::GpuPlotKey {
            dataset_version: app.version().0,
            x_col: "x".to_string(),
            y_col: "y".to_string(),
            color_col: None,
            wrap_level: None,
            state_gen: app.compact_row_states().generation(),
        };
        assert!(
            !app.interactive_graph_builder().gpu_canvas().needs_upload(&key),
            "pan/zoom must not invalidate staged GPU payload"
        );
        let out2 = ctx.run(raw.clone(), |ctx| app.render(ctx));
        assert!(!out2.shapes.is_empty());
        assert_eq!(
            app.interactive_graph_builder().gpu_canvas().view_bounds(),
            zoomed,
            "view bounds must persist across frames without resetting"
        );

        // Toggle to docked mode and verify rendering stays clean.
        app.workspace_mut().set_detached_windows(false);
        let out3 = ctx.run(raw, |ctx| app.render(ctx));
        assert!(!out3.shapes.is_empty());
    }

    #[test]
    fn g5_launch_platforms_report_not_wired() {
        let mut app = LeapApp::new();
        for platform in [
            AnalysisPlatform::DoeDesigner,
            AnalysisPlatform::SpcControlChart,
            AnalysisPlatform::ProcessCapability,
            AnalysisPlatform::GageRr,
            AnalysisPlatform::ReliabilitySurvival,
            AnalysisPlatform::MixedModels,
            AnalysisPlatform::TimeSeriesDsp,
            AnalysisPlatform::BayesianInference,
            AnalysisPlatform::PluginRunner,
        ] {
            let request = LaunchRequest {
                platform,
                y: Vec::new(),
                x: Vec::new(),
                by: Vec::new(),
                weight: None,
                freq: None,
            };
            let err = app.run_launch(request).unwrap_err();
            assert!(matches!(err, LeapError::InvalidInput(_)));
        }
    }

    #[test]
    fn updater_ui_starts_inert_and_renders_changelog_dialogs_headless() {
        let mut app = LeapApp::new();
        assert_eq!(app.updater().status, updater_ui::UpdaterStatus::Idle);
        assert_eq!(app.updater().top_bar_badge(), None);
        assert!(!app.updater().dialog_open);
        assert!(!app.updater().whats_new_open);

        // Toggle auto-check preference through MenuAction.
        app.workspace_mut().set_auto_check_updates(false);
        app.dispatch_menu_action(MenuAction::ToggleAutoUpdateCheck);
        assert!(!app.updater().prefs.auto_check);

        // Open What's New via Help menu action.
        app.dispatch_menu_action(MenuAction::WhatsNew);
        assert!(app.updater().whats_new_open);
        assert!(app
            .updater()
            .whats_new_markdown
            .contains(leap_updater::CURRENT_VERSION));

        // Inject a mock available update (zero network) and render headless.
        let mock_info = leap_updater::UpdateInfo {
            current_version: "1.2.0".into(),
            latest_version: "1.3.0".into(),
            latest_tag: "v1.3.0".into(),
            title: "LEAP v1.3.0".into(),
            published_at: "2026-12-01T12:00:00Z".into(),
            release_url: "https://github.com/shanedertrain/leap/releases/tag/v1.3.0".into(),
            releases: vec![],
            aggregated_changelog: "## Highlights\n- **In-app updater** with `SHA-256` & Ed25519 verification".into(),
            target_asset: None,
            sha256sums_url: None,
            sha256sums_sig_url: None,
            install_capability: leap_updater::InstallCapability::ManualOnly {
                reason: "Unit test fixture".into(),
            },
        };
        app.updater_mut()
            .inject_available_update_for_test(mock_info, true);
        assert_eq!(
            app.updater().top_bar_badge().as_deref(),
            Some("Update v1.3.0")
        );

        let ctx = Context::default();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        ));
        // Welcome screen path (no dataset loaded) renders both dialogs cleanly.
        let out_welcome = ctx.run(raw.clone(), |ctx| app.render(ctx));
        assert!(!out_welcome.shapes.is_empty());

        // Loaded dataset path also renders both dialogs cleanly.
        app.load_demo_dataset().unwrap();
        let out_ready = ctx.run(raw, |ctx| app.render(ctx));
        assert!(!out_ready.shapes.is_empty());
    }
}
