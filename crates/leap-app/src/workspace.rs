//! LEAP workspace profiles & clean-room top menu bar (GPL-3.0-or-later).
//!
//! Clean-room contract (ADR-0006): no third-party product names, trademarks,
//! copied assets or proprietary scripting syntax may appear here.

use egui::{Context, Key, Modifiers, Stroke};

/// Canonical documentation landing page (clean-room ADR-0006).
pub const DOCS_URL: &str = "https://shanedertrain.github.io/leap/";

/// Identifies the active workspace layout preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WorkspaceProfile {
    /// Table-first 3-pane left sidebar + top menu taxonomy.
    ClassicWorkbench,
    /// Tabbed multi-panel docked layout (G3 baseline).
    ModernDocked,
}

/// Color theme preference (follows OS by default, or user-overridden).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
    HighContrast,
}

impl ThemeMode {
    pub fn label(self) -> &'static str {
        match self {
            ThemeMode::System => "System",
            ThemeMode::Light => "Light",
            ThemeMode::Dark => "Dark",
            ThemeMode::HighContrast => "High Contrast",
        }
    }

    pub fn next(self) -> Self {
        match self {
            ThemeMode::System => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::HighContrast,
            ThemeMode::HighContrast => ThemeMode::System,
        }
    }
}

/// Typed events emitted by the top menu bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    LoadDemoData,
    ImportFile,
    SaveWorkspace,
    SaveWorkspaceAs,
    Distribution,
    FitYByX,
    FitModel,
    Multivariate,
    Contingency,
    GraphBuilder,
    FormulaColumn,
    SummaryTable,
    SwitchProfile,
    CycleTheme,
    ToggleHighContrast,
    // ── Classic Workbench polish (menu taxonomy + quick actions) ────────
    ExportCsv,
    RowsSelectAll,
    RowsClearSelection,
    RowsInvertSelection,
    RowsExcludeSelected,
    RowsHideAndExcludeSelected,
    RowsClearExclusions,
    RowsHideSelected,
    RowsUnhideAll,
    RowsLabelSelected,
    RowsClearLabels,
    RowsClearAllStates,
    ColsCycleModelingType,
    ToggleSidebar,
    ToggleToolbar,
    ToggleDetachedWindows,
    WindowTileReports,
    WindowToggleFullscreen,
    WindowCloseActive,
    WindowCloseAllReports,
    WindowFocusTable,
    QuickSearch,
    KeyboardShortcuts,
    OpenDocumentation,
    CheckForUpdates,
    WhatsNew,
    ToggleAutoUpdateCheck,
    Undo,
    Redo,
    // ── G5 Engineering Beta ────────────────────────────────────────────
    DoeClassicalFactorial,
    DoeResponseSurface,
    DoeOptimalDesign,
    DoeDesirabilityProfiler,
    QualitySpcControlChart,
    QualityProcessCapability,
    QualityGageRr,
    ReliabilityKaplanMeier,
    ReliabilityLifeTest,
    ReliabilityCoxAlt,
    // -- G7 Expansion ─────────────────────────────────────────────────
    MixedModels,
    TimeSeriesDsp,
    BayesianInference,
    PluginsExtensions,
}

impl MenuAction {
    /// Stable shortcut label shown next to the action in the menu.
    pub fn shortcut_label(self) -> &'static str {
        match self {
            MenuAction::LoadDemoData => "Ctrl+Shift+D",
            MenuAction::ImportFile => "Ctrl+O",
            MenuAction::SaveWorkspace => "Ctrl+S",
            MenuAction::SaveWorkspaceAs => "Ctrl+Alt+W",
            MenuAction::Distribution => "Ctrl+D",
            MenuAction::FitYByX => "Ctrl+F",
            MenuAction::FitModel => "Ctrl+M",
            MenuAction::Multivariate => "Ctrl+Alt+M",
            MenuAction::Contingency => "Ctrl+Alt+C",
            MenuAction::GraphBuilder => "Ctrl+G",
            MenuAction::FormulaColumn => "Ctrl+Alt+L",
            MenuAction::SummaryTable => "Ctrl+Alt+S",
            MenuAction::SwitchProfile => "Ctrl+Shift+P",
            MenuAction::CycleTheme => "Ctrl+Shift+T",
            MenuAction::ToggleHighContrast => "Ctrl+Shift+H",
            MenuAction::ExportCsv => "Ctrl+Shift+S",
            MenuAction::RowsSelectAll => "Ctrl+A",
            MenuAction::RowsClearSelection => "Ctrl+Shift+A",
            MenuAction::RowsInvertSelection => "Ctrl+Shift+I",
            MenuAction::RowsExcludeSelected => "Ctrl+E",
            MenuAction::RowsHideAndExcludeSelected => "Ctrl+Shift+E",
            MenuAction::RowsClearExclusions => "",
            MenuAction::RowsHideSelected => "Ctrl+H",
            MenuAction::RowsUnhideAll => "",
            MenuAction::RowsLabelSelected => "Ctrl+L",
            MenuAction::RowsClearLabels => "",
            MenuAction::RowsClearAllStates => "Ctrl+Shift+U",
            MenuAction::ColsCycleModelingType => "",
            MenuAction::ToggleSidebar => "Ctrl+B",
            MenuAction::ToggleToolbar => "",
            MenuAction::ToggleDetachedWindows => "",
            MenuAction::WindowTileReports => "Ctrl+2",
            MenuAction::WindowToggleFullscreen => "F11",
            MenuAction::WindowCloseActive => "Ctrl+W",
            MenuAction::WindowCloseAllReports => "Ctrl+Shift+W",
            MenuAction::WindowFocusTable => "Ctrl+1",
            MenuAction::QuickSearch => "Ctrl+,",
            MenuAction::KeyboardShortcuts => "F1",
            MenuAction::OpenDocumentation => "",
            MenuAction::CheckForUpdates => "",
            MenuAction::WhatsNew => "",
            MenuAction::ToggleAutoUpdateCheck => "",
            MenuAction::Undo => "Ctrl+Z",
            MenuAction::Redo => "Ctrl+Shift+Z",
            MenuAction::DoeClassicalFactorial => "",
            MenuAction::DoeResponseSurface => "",
            MenuAction::DoeOptimalDesign => "",
            MenuAction::DoeDesirabilityProfiler => "",
            MenuAction::QualitySpcControlChart => "",
            MenuAction::QualityProcessCapability => "",
            MenuAction::QualityGageRr => "",
            MenuAction::ReliabilityKaplanMeier => "",
            MenuAction::ReliabilityLifeTest => "",
            MenuAction::ReliabilityCoxAlt => "",
            MenuAction::MixedModels => "",
            MenuAction::TimeSeriesDsp => "",
            MenuAction::BayesianInference => "",
            MenuAction::PluginsExtensions => "",
        }
    }

    fn shortcut_key(self) -> Option<(Key, Modifiers)> {
        let key = match self {
            MenuAction::LoadDemoData => Some((Key::D, Modifiers::CTRL | Modifiers::SHIFT)),
            MenuAction::ImportFile => Some((Key::O, Modifiers::CTRL)),
            MenuAction::SaveWorkspace => Some((Key::S, Modifiers::CTRL)),
            MenuAction::SaveWorkspaceAs => Some((Key::W, Modifiers::CTRL | Modifiers::ALT)),
            MenuAction::Distribution => Some((Key::D, Modifiers::CTRL)),
            MenuAction::FitYByX => Some((Key::F, Modifiers::CTRL)),
            MenuAction::FitModel => Some((Key::M, Modifiers::CTRL)),
            MenuAction::Multivariate => Some((Key::M, Modifiers::CTRL | Modifiers::ALT)),
            MenuAction::Contingency => Some((Key::C, Modifiers::CTRL | Modifiers::ALT)),
            MenuAction::GraphBuilder => Some((Key::G, Modifiers::CTRL)),
            MenuAction::FormulaColumn => Some((Key::L, Modifiers::CTRL | Modifiers::ALT)),
            MenuAction::SummaryTable => Some((Key::S, Modifiers::CTRL | Modifiers::ALT)),
            MenuAction::SwitchProfile => Some((Key::P, Modifiers::CTRL | Modifiers::SHIFT)),
            MenuAction::CycleTheme => Some((Key::T, Modifiers::CTRL | Modifiers::SHIFT)),
            MenuAction::ToggleHighContrast => Some((Key::H, Modifiers::CTRL | Modifiers::SHIFT)),
            MenuAction::ExportCsv => Some((Key::S, Modifiers::CTRL | Modifiers::SHIFT)),
            MenuAction::RowsSelectAll => Some((Key::A, Modifiers::CTRL)),
            MenuAction::RowsClearSelection => Some((Key::A, Modifiers::CTRL | Modifiers::SHIFT)),
            MenuAction::RowsInvertSelection => Some((Key::I, Modifiers::CTRL | Modifiers::SHIFT)),
            MenuAction::RowsExcludeSelected => Some((Key::E, Modifiers::CTRL)),
            MenuAction::RowsHideAndExcludeSelected => Some((Key::E, Modifiers::CTRL | Modifiers::SHIFT)),
            MenuAction::RowsHideSelected => Some((Key::H, Modifiers::CTRL)),
            MenuAction::RowsLabelSelected => Some((Key::L, Modifiers::CTRL)),
            MenuAction::RowsClearAllStates => Some((Key::U, Modifiers::CTRL | Modifiers::SHIFT)),
            MenuAction::ToggleSidebar => Some((Key::B, Modifiers::CTRL)),
            MenuAction::WindowFocusTable => Some((Key::Num1, Modifiers::CTRL)),
            MenuAction::WindowTileReports => Some((Key::Num2, Modifiers::CTRL)),
            MenuAction::WindowToggleFullscreen => Some((Key::F11, Modifiers::NONE)),
            MenuAction::WindowCloseActive => Some((Key::W, Modifiers::CTRL)),
            MenuAction::WindowCloseAllReports => Some((Key::W, Modifiers::CTRL | Modifiers::SHIFT)),
            MenuAction::QuickSearch => Some((Key::Comma, Modifiers::CTRL)),
            MenuAction::KeyboardShortcuts => Some((Key::F1, Modifiers::NONE)),
            MenuAction::RowsClearExclusions
            | MenuAction::RowsUnhideAll
            | MenuAction::RowsClearLabels
            | MenuAction::ColsCycleModelingType
            | MenuAction::ToggleToolbar
            | MenuAction::ToggleDetachedWindows
            // Undo/Redo are wired explicitly below so Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y
            // stay distinct and respect text-editor focus.
            | MenuAction::Undo
            | MenuAction::Redo
            | MenuAction::OpenDocumentation
            | MenuAction::CheckForUpdates
            | MenuAction::WhatsNew
            | MenuAction::ToggleAutoUpdateCheck => None,
            MenuAction::DoeClassicalFactorial => Some((Key::F, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::DoeResponseSurface => Some((Key::R, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::DoeOptimalDesign => Some((Key::O, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::DoeDesirabilityProfiler => Some((Key::P, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::QualitySpcControlChart => Some((Key::C, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::QualityProcessCapability => Some((Key::K, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::QualityGageRr => Some((Key::G, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::ReliabilityKaplanMeier => Some((Key::M, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::ReliabilityLifeTest => Some((Key::L, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::ReliabilityCoxAlt => Some((Key::X, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::MixedModels => Some((Key::N, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::TimeSeriesDsp => Some((Key::S, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::BayesianInference => Some((Key::B, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
            MenuAction::PluginsExtensions => Some((Key::E, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT)),
        };
        key
    }

    fn label(self) -> &'static str {
        match self {
            MenuAction::LoadDemoData => "Load Demo Dataset",
            MenuAction::ImportFile => "Open Workspace / Data...",
            MenuAction::SaveWorkspace => "Save Workspace",
            MenuAction::SaveWorkspaceAs => "Save Workspace As...",
            MenuAction::Distribution => "Distribution",
            MenuAction::FitYByX => "Fit Y by X",
            MenuAction::FitModel => "Fit Model",
            MenuAction::Multivariate => "Multivariate",
            MenuAction::Contingency => "Contingency",
            MenuAction::GraphBuilder => "Graph Builder",
            MenuAction::FormulaColumn => "Formula Column",
            MenuAction::SummaryTable => "Summary Table",
            MenuAction::SwitchProfile => "Switch Profile",
            MenuAction::CycleTheme => "Cycle Theme (System/Light/Dark)",
            MenuAction::ToggleHighContrast => "Toggle High Contrast",
            MenuAction::ExportCsv => "Export CSV...",
            MenuAction::RowsSelectAll => "Select All Rows",
            MenuAction::RowsClearSelection => "Clear Selection",
            MenuAction::RowsInvertSelection => "Invert Selection",
            MenuAction::RowsExcludeSelected => "Exclude Selected",
            MenuAction::RowsHideAndExcludeSelected => "Hide & Exclude Selected",
            MenuAction::RowsClearExclusions => "Clear Exclusions",
            MenuAction::RowsHideSelected => "Hide Selected",
            MenuAction::RowsUnhideAll => "Unhide All",
            MenuAction::RowsLabelSelected => "Label Selected",
            MenuAction::RowsClearLabels => "Clear Labels",
            MenuAction::RowsClearAllStates => "Clear All Row States",
            MenuAction::ColsCycleModelingType => "Cycle Modeling Type",
            MenuAction::ToggleSidebar => "Toggle Sidebar",
            MenuAction::ToggleToolbar => "Toggle Toolbar",
            MenuAction::ToggleDetachedWindows => "Detach Child Windows (Native OS)",
            MenuAction::WindowTileReports => "Tile Open Windows",
            MenuAction::WindowToggleFullscreen => "Fullscreen Focus",
            MenuAction::WindowCloseActive => "Close Active Window",
            MenuAction::WindowCloseAllReports => "Close All Reports",
            MenuAction::WindowFocusTable => "Focus Data Table",
            MenuAction::QuickSearch => "Quick Search...",
            MenuAction::KeyboardShortcuts => "Keyboard Shortcuts...",
            MenuAction::OpenDocumentation => "Documentation...",
            MenuAction::CheckForUpdates => "Check for Updates...",
            MenuAction::WhatsNew => "What's New (Changelog)...",
            MenuAction::ToggleAutoUpdateCheck => "Check for Updates Automatically",
            MenuAction::Undo => "Undo",
            MenuAction::Redo => "Redo",
            MenuAction::DoeClassicalFactorial => "Classical Factorial",
            MenuAction::DoeResponseSurface => "Response Surface",
            MenuAction::DoeOptimalDesign => "Optimal Design",
            MenuAction::DoeDesirabilityProfiler => "Desirability Profiler",
            MenuAction::QualitySpcControlChart => "SPC Control Chart",
            MenuAction::QualityProcessCapability => "Process Capability",
            MenuAction::QualityGageRr => "Gage R&R",
            MenuAction::ReliabilityKaplanMeier => "Kaplan-Meier",
            MenuAction::ReliabilityLifeTest => "Life Test",
            MenuAction::ReliabilityCoxAlt => "Cox PH / ALT",
            MenuAction::MixedModels => "Mixed Models",
            MenuAction::TimeSeriesDsp => "Time Series & DSP",
            MenuAction::BayesianInference => "Bayesian Inference",
            MenuAction::PluginsExtensions => "Plugins & Extensions",
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_true_detached() -> bool {
    true
}

/// Workspace-level configuration persisted in user preferences.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceConfig {
    pub profile: WorkspaceProfile,
    #[serde(default)]
    pub theme: ThemeMode,
    pub high_contrast: bool,
    pub font_scale: f32,
    pub show_sidebar: bool,
    #[serde(default = "default_true")]
    pub show_toolbar: bool,
    #[serde(default = "default_true_detached")]
    pub detached_windows: bool,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
}

impl WorkspaceConfig {
    pub fn new(profile: WorkspaceProfile) -> Self {
        Self {
            profile,
            theme: ThemeMode::System,
            high_contrast: false,
            font_scale: 1.0,
            show_sidebar: true,
            show_toolbar: true,
            detached_windows: true,
            auto_check_updates: true,
        }
    }

    /// Flip between ClassicWorkbench and ModernDocked.
    pub fn cycle_profile(&mut self) {
        self.profile = match self.profile {
            WorkspaceProfile::ClassicWorkbench => WorkspaceProfile::ModernDocked,
            WorkspaceProfile::ModernDocked => WorkspaceProfile::ClassicWorkbench,
        };
    }

    pub fn set_theme(&mut self, theme: ThemeMode) {
        self.theme = theme;
        self.high_contrast = theme == ThemeMode::HighContrast;
    }

    pub fn cycle_theme(&mut self) {
        self.set_theme(self.theme.next());
    }

    pub fn set_high_contrast(&mut self, on: bool) {
        self.high_contrast = on;
        self.theme = if on {
            ThemeMode::HighContrast
        } else if self.theme == ThemeMode::HighContrast {
            ThemeMode::System
        } else {
            self.theme
        };
    }

    pub fn toggle_high_contrast(&mut self) {
        self.set_high_contrast(!self.high_contrast);
    }

    pub fn set_font_scale(&mut self, scale: f32) {
        self.font_scale = scale.clamp(0.5, 3.0);
    }

    pub fn set_show_sidebar(&mut self, show: bool) {
        self.show_sidebar = show;
    }

    pub fn set_show_toolbar(&mut self, show: bool) {
        self.show_toolbar = show;
    }

    pub fn set_detached_windows(&mut self, detached: bool) {
        self.detached_windows = detached;
    }

    pub fn set_auto_check_updates(&mut self, enabled: bool) {
        self.auto_check_updates = enabled;
    }

    /// Apply visuals for this config to an egui context (headless-safe).
    ///
    /// Uses `zoom_factor` (never `set_pixels_per_point`) so HiDPI displays with
    /// `native_pixels_per_point != 1.0` stay rock-steady without per-frame scale
    /// oscillation.
    pub fn apply_to_ctx(&self, ctx: &Context) {
        let target_zoom = self.font_scale.clamp(0.5, 3.0);
        if (ctx.zoom_factor() - target_zoom).abs() > 1e-4 {
            ctx.set_zoom_factor(target_zoom);
        }
        let effective = if self.high_contrast {
            ThemeMode::HighContrast
        } else {
            self.theme
        };
        let hc_fg = egui::Color32::from_rgb(0xfa, 0xf0, 0x40);
        let currently_hc = ctx.style().visuals.widgets.noninteractive.fg_stroke.color == hc_fg;
        match effective {
            ThemeMode::System => {
                ctx.set_theme(egui::ThemePreference::System);
                if currently_hc {
                    let mut style = egui::Style::default();
                    style.visuals = if ctx.system_theme() == Some(egui::Theme::Light) {
                        egui::Visuals::light()
                    } else {
                        egui::Visuals::dark()
                    };
                    ctx.set_style(style);
                }
            }
            ThemeMode::Light => {
                ctx.set_theme(egui::ThemePreference::Light);
                if currently_hc || ctx.style().visuals.dark_mode {
                    ctx.set_visuals(egui::Visuals::light());
                }
            }
            ThemeMode::Dark => {
                ctx.set_theme(egui::ThemePreference::Dark);
                if currently_hc || !ctx.style().visuals.dark_mode {
                    ctx.set_visuals(egui::Visuals::dark());
                }
            }
            ThemeMode::HighContrast => {
                ctx.set_theme(egui::ThemePreference::Dark);
                if !currently_hc {
                    let mut style = egui::Style::default();
                    style.visuals = egui::Visuals::dark();
                    style.visuals.widgets.noninteractive.bg_fill =
                        egui::Color32::from_rgb(0x1a, 0x1a, 0x1a);
                    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(2.0_f32, hc_fg);
                    ctx.set_style(style);
                }
            }
        }

        // Workbench polish: crisp separators, softer light panel vs pure-white
        // grid contrast, legible dark-mode text/stroke hierarchy. Tweaks are
        // applied on top of the resolved theme; `zoom_factor` stays untouched.
        ctx.style_mut(|style| {
            let visuals = &mut style.visuals;
            match effective {
                ThemeMode::Light => {
                    visuals.panel_fill = egui::Color32::from_rgb(0xf4, 0xf5, 0xf7);
                    visuals.window_stroke = Stroke::new(1.0_f32, egui::Color32::from_rgb(0xd8, 0xdb, 0xe0));
                    visuals.window_corner_radius = egui::CornerRadius::same(6);
                    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, egui::Color32::from_rgb(0xc6, 0xca, 0xd1));
                    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, egui::Color32::from_rgb(0x9a, 0xa0, 0xae));
                    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, egui::Color32::from_rgb(0x3d, 0x46, 0x54));
                }
                ThemeMode::Dark => {
                    visuals.panel_fill = egui::Color32::from_rgb(0x1e, 0x21, 0x26);
                    visuals.window_stroke = Stroke::new(1.0_f32, egui::Color32::from_rgb(0x3a, 0x3f, 0x48));
                    visuals.window_corner_radius = egui::CornerRadius::same(6);
                    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, egui::Color32::from_rgb(0x3a, 0x3f, 0x48));
                    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, egui::Color32::from_rgb(0x6a, 0x72, 0x84));
                    visuals.widgets.active.bg_stroke = Stroke::new(1.5_f32, egui::Color32::from_rgb(0x9a, 0xa8, 0xbd));
                }
                ThemeMode::HighContrast => {
                    // High contrast stays aggressive and legible; only crisp up lines.
                    visuals.window_corner_radius = egui::CornerRadius::same(4);
                    visuals.window_stroke = Stroke::new(2.0_f32, hc_fg);
                }
                ThemeMode::System => {
                    // System: leave theme colors alone, just crisp the window frame.
                    visuals.window_corner_radius = egui::CornerRadius::same(6);
                }
            }
        });
    }
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        Self::new(WorkspaceProfile::ClassicWorkbench)
    }
}

/// One menu entry: a typed action with its canonical label and shortcut.
///
/// Every entry is emitted to callers. Config-only actions (profile, theme,
/// sidebar/toolbar visibility) are also applied here through [`apply_event`]
/// so the menu stays self-consistent even when the caller ignores the event.
struct MenuEntry {
    action: MenuAction,
}

impl MenuEntry {
    const fn new(action: MenuAction) -> Self {
        Self { action }
    }

    fn label(&self) -> &'static str {
        self.action.label()
    }

    fn shortcut(&self) -> &'static str {
        self.action.shortcut_label()
    }
}

const FILE_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::LoadDemoData),
    MenuEntry::new(MenuAction::ImportFile),
    MenuEntry::new(MenuAction::SaveWorkspace),
    MenuEntry::new(MenuAction::SaveWorkspaceAs),
    MenuEntry::new(MenuAction::ExportCsv),
    MenuEntry::new(MenuAction::PluginsExtensions),
];

const ROWS_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::RowsSelectAll),
    MenuEntry::new(MenuAction::RowsClearSelection),
    MenuEntry::new(MenuAction::RowsInvertSelection),
    MenuEntry::new(MenuAction::RowsExcludeSelected),
    MenuEntry::new(MenuAction::RowsHideAndExcludeSelected),
    MenuEntry::new(MenuAction::RowsClearExclusions),
    MenuEntry::new(MenuAction::RowsHideSelected),
    MenuEntry::new(MenuAction::RowsUnhideAll),
    MenuEntry::new(MenuAction::RowsLabelSelected),
    MenuEntry::new(MenuAction::RowsClearLabels),
    MenuEntry::new(MenuAction::RowsClearAllStates),
];

const COLS_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::FormulaColumn),
    MenuEntry::new(MenuAction::ColsCycleModelingType),
    MenuEntry::new(MenuAction::SummaryTable),
];

const WINDOW_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::WindowFocusTable),
    MenuEntry::new(MenuAction::WindowTileReports),
    MenuEntry::new(MenuAction::WindowToggleFullscreen),
    MenuEntry::new(MenuAction::WindowCloseActive),
    MenuEntry::new(MenuAction::WindowCloseAllReports),
];

const HELP_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::QuickSearch),
    MenuEntry::new(MenuAction::KeyboardShortcuts),
    MenuEntry::new(MenuAction::OpenDocumentation),
    MenuEntry::new(MenuAction::WhatsNew),
    MenuEntry::new(MenuAction::CheckForUpdates),
];

/// Clean-room keyboard shortcut reference for `ClassicWorkbench` (table-first
/// 3-pane sidebar + floating linked report windows + floating Graph Builder).
/// Each entry is `(category, chord, description)`.
pub const SHORTCUT_REFERENCE_CLASSIC: &[(&str, &str, &str)] = &[
    ("Classic Workbench & Windows", "Ctrl+,", "Quick Search / Command Palette (platforms & scripts)"),
    ("Classic Workbench & Windows", "F1 / Ctrl+/", "Keyboard Shortcuts reference (this menu)"),
    ("Classic Workbench & Windows", "Ctrl+1", "Focus Data Table (dismiss modals & Graph Builder)"),
    ("Classic Workbench & Windows", "Ctrl+2", "Tile Open Floating Report Windows Side-by-Side"),
    ("Classic Workbench & Windows", "F11 / Ctrl+Shift+F", "Toggle Fullscreen Focus on Active Chart or Window (Esc to restore)"),
    ("Classic Workbench & Windows", "Ctrl+W", "Close Active Report, Graph Builder, or Dialog"),
    ("Classic Workbench & Windows", "Ctrl+Shift+W", "Close All Floating Report Windows"),
    ("Classic Workbench & Windows", "Ctrl+B", "Toggle 3-Pane Data Table Sidebar"),
    ("Classic Workbench & Windows", "Ctrl+G", "Open / Toggle Floating Graph Builder"),
    ("Classic Workbench & Windows", "Ctrl+Shift+P", "Switch Profile (Classic Workbench <-> Modern Docked)"),
    ("Classic Workbench & Windows", "Ctrl+Shift+T", "Cycle Theme (System / Light / Dark / High Contrast)"),
    ("Classic Workbench & Windows", "Ctrl+Shift+H", "Toggle High Contrast"),
    ("Row States & Selection", "Ctrl+A", "Select All Eligible Rows"),
    ("Row States & Selection", "Ctrl+Shift+A", "Clear Row Selection"),
    ("Row States & Selection", "Ctrl+Shift+I", "Invert Row Selection"),
    ("Row States & Selection", "Ctrl+E", "Exclude Selected Rows"),
    ("Row States & Selection", "Ctrl+Shift+E", "Hide & Exclude Selected Rows"),
    ("Row States & Selection", "Ctrl+H", "Hide Selected Rows"),
    ("Row States & Selection", "Ctrl+L", "Label Selected Rows"),
    ("Row States & Selection", "Ctrl+Shift+U", "Clear All Row States (Exclusions / Hide / Labels)"),
    ("Data Table Navigation", "Arrows / Tab / Shift+Tab", "Move active cell cursor"),
    ("Data Table Navigation", "Ctrl+Left / Ctrl+Right", "Jump to first / last column in row"),
    ("Data Table Navigation", "Ctrl+Up / Ctrl+Down", "Jump to top / bottom row in column"),
    ("Data Table Navigation", "Ctrl+Home / Ctrl+End", "Jump to top-left / bottom-right table corner"),
    ("Data Table Navigation", "PageUp / PageDown", "Jump 20 rows up / down"),
    ("Data Table Navigation", "Shift+Up / Shift+Down", "Extend contiguous row selection"),
    ("Data Table Navigation", "Space / Enter / Esc", "Toggle row / Edit cell / Cancel edit or clear"),
    ("Analyses & Graphs", "Ctrl+D", "Distribution (floating report)"),
    ("Analyses & Graphs", "Ctrl+F", "Fit Y by X (floating report)"),
    ("Analyses & Graphs", "Ctrl+M", "Fit Model (floating report)"),
    ("Analyses & Graphs", "Ctrl+Alt+M", "Multivariate (floating report)"),
    ("Analyses & Graphs", "Ctrl+Alt+C", "Contingency (floating report)"),
    ("Engineering Workbenches", "Ctrl+Alt+Shift+F / R / O", "DOE: Factorial / Response Surface / D-Optimal"),
    ("Engineering Workbenches", "Ctrl+Alt+Shift+C / K / G", "Quality: SPC / Capability / Gage R&R"),
    ("Engineering Workbenches", "Ctrl+Alt+Shift+M / L / X", "Reliability: Kaplan-Meier / Life Test / Cox-ALT"),
    ("Engineering Workbenches", "Ctrl+Alt+Shift+N / S / B", "Advanced: Mixed Models / Time Series-DSP / Bayesian"),
    ("Engineering Workbenches", "Ctrl+Alt+Shift+E", "Plugins & Extensions"),
    ("File & Tables", "Ctrl+O", "Open Workspace (.leapw) / CSV / Parquet"),
    ("File & Tables", "Ctrl+S", "Save Workspace (.leapw, relative data ref)"),
    ("File & Tables", "Ctrl+Alt+W", "Save Workspace As... (.leapw)"),
    ("File & Tables", "Ctrl+Shift+D", "Load Demo Dataset"),
    ("File & Tables", "Ctrl+Shift+S", "Export CSV"),
    ("File & Tables", "Ctrl+Alt+L", "New Formula Column"),
    ("File & Tables", "Ctrl+Alt+S", "Summary Table"),
    ("File & Tables", "Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z", "Undo / Redo"),
];

/// Clean-room keyboard shortcut reference for `ModernDocked` (single-window
/// tiled layout: Linked Plots left + Data Grid center + Analysis & Profiler right).
pub const SHORTCUT_REFERENCE_MODERN: &[(&str, &str, &str)] = &[
    ("Modern Docked Layout", "Ctrl+,", "Quick Search / Command Palette"),
    ("Modern Docked Layout", "F1 / Ctrl+/", "Keyboard Shortcuts reference (this menu)"),
    ("Modern Docked Layout", "Drag Left Scatter", "Brush-select rows across Linked Plots & Data Grid"),
    ("Modern Docked Layout", "Click Left Scatter", "Clear brushed row selection"),
    ("Modern Docked Layout", "Ctrl+1", "Focus Docked Data Grid (close dialogs)"),
    ("Modern Docked Layout", "F11 / Ctrl+Shift+F", "Toggle Fullscreen Focus on Active Chart or Workbench (Esc to restore)"),
    ("Modern Docked Layout", "Ctrl+W", "Close Active Modal or Engineering Drawer"),
    ("Modern Docked Layout", "Ctrl+Shift+P", "Switch Profile (Modern Docked <-> Classic Workbench)"),
    ("Modern Docked Layout", "Ctrl+Shift+T", "Cycle Theme (System / Light / Dark / High Contrast)"),
    ("Modern Docked Layout", "Ctrl+Shift+H", "Toggle High Contrast"),
    ("Row States & Selection", "Ctrl+A", "Select All Eligible Rows"),
    ("Row States & Selection", "Ctrl+Shift+A", "Clear Row Selection"),
    ("Row States & Selection", "Ctrl+Shift+I", "Invert Row Selection"),
    ("Row States & Selection", "Ctrl+E", "Exclude Selected Rows"),
    ("Row States & Selection", "Ctrl+Shift+E", "Hide & Exclude Selected Rows"),
    ("Row States & Selection", "Ctrl+H", "Hide Selected Rows"),
    ("Row States & Selection", "Ctrl+L", "Label Selected Rows"),
    ("Row States & Selection", "Ctrl+Shift+U", "Clear All Row States (Exclusions / Hide / Labels)"),
    ("Data Table Navigation", "Arrows / Tab / Shift+Tab", "Move active cell cursor"),
    ("Data Table Navigation", "Ctrl+Left / Ctrl+Right", "Jump to first / last column in row"),
    ("Data Table Navigation", "Ctrl+Up / Ctrl+Down", "Jump to top / bottom row in column"),
    ("Data Table Navigation", "Ctrl+Home / Ctrl+End", "Jump to top-left / bottom-right table corner"),
    ("Data Table Navigation", "PageUp / PageDown", "Jump 20 rows up / down"),
    ("Data Table Navigation", "Shift+Up / Shift+Down", "Extend contiguous row selection"),
    ("Data Table Navigation", "Space / Enter / Esc", "Toggle row / Edit cell / Cancel edit or clear"),
    ("Analyses & Drawers", "Ctrl+D / Ctrl+F / Ctrl+M", "Distribution / Fit Y by X / Fit Model dialog"),
    ("Analyses & Drawers", "Ctrl+Alt+M / Ctrl+Alt+C", "Multivariate / Contingency dialog"),
    ("Analyses & Drawers", "Ctrl+Alt+Shift+F / R / O", "DOE Drawer: Factorial / RSM / D-Optimal"),
    ("Analyses & Drawers", "Ctrl+Alt+Shift+C / K / G", "Quality Drawer: SPC / Capability / Gage R&R"),
    ("Analyses & Drawers", "Ctrl+Alt+Shift+M / L / X", "Reliability Drawer: KM / Life Test / Cox-ALT"),
    ("Analyses & Drawers", "Ctrl+Alt+Shift+N / S / B", "Advanced Drawer: Mixed / Time Series-DSP / Bayes"),
    ("File & Tables", "Ctrl+O", "Open Workspace (.leapw) / CSV / Parquet"),
    ("File & Tables", "Ctrl+S", "Save Workspace (.leapw, relative data ref)"),
    ("File & Tables", "Ctrl+Alt+W", "Save Workspace As... (.leapw)"),
    ("File & Tables", "Ctrl+Shift+D", "Load Demo Dataset"),
    ("File & Tables", "Ctrl+Shift+S", "Export CSV"),
    ("File & Tables", "Ctrl+Alt+L", "New Formula Column"),
    ("File & Tables", "Ctrl+Alt+S", "Summary Table"),
    ("File & Tables", "Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z", "Undo / Redo"),
];

/// Default keyboard shortcut reference (Classic Workbench).
pub const SHORTCUT_REFERENCE: &[(&str, &str, &str)] = SHORTCUT_REFERENCE_CLASSIC;

/// Return the profile-specific keyboard shortcut reference table.
pub fn shortcut_reference_for_profile(
    profile: WorkspaceProfile,
) -> &'static [(&'static str, &'static str, &'static str)] {
    match profile {
        WorkspaceProfile::ClassicWorkbench => SHORTCUT_REFERENCE_CLASSIC,
        WorkspaceProfile::ModernDocked => SHORTCUT_REFERENCE_MODERN,
    }
}

/// Every action exposed in the Quick Search command palette (clean-room).
pub const QUICK_SEARCH_ACTIONS: &[MenuAction] = &[
    MenuAction::Distribution,
    MenuAction::FitYByX,
    MenuAction::FitModel,
    MenuAction::Multivariate,
    MenuAction::Contingency,
    MenuAction::GraphBuilder,
    MenuAction::DoeClassicalFactorial,
    MenuAction::DoeResponseSurface,
    MenuAction::DoeOptimalDesign,
    MenuAction::DoeDesirabilityProfiler,
    MenuAction::QualitySpcControlChart,
    MenuAction::QualityProcessCapability,
    MenuAction::QualityGageRr,
    MenuAction::ReliabilityKaplanMeier,
    MenuAction::ReliabilityLifeTest,
    MenuAction::ReliabilityCoxAlt,
    MenuAction::MixedModels,
    MenuAction::TimeSeriesDsp,
    MenuAction::BayesianInference,
    MenuAction::PluginsExtensions,
    MenuAction::FormulaColumn,
    MenuAction::SummaryTable,
    MenuAction::ImportFile,
    MenuAction::SaveWorkspace,
    MenuAction::SaveWorkspaceAs,
    MenuAction::ExportCsv,
    MenuAction::LoadDemoData,
    MenuAction::RowsSelectAll,
    MenuAction::RowsClearSelection,
    MenuAction::RowsInvertSelection,
    MenuAction::RowsExcludeSelected,
    MenuAction::RowsHideAndExcludeSelected,
    MenuAction::RowsHideSelected,
    MenuAction::RowsLabelSelected,
    MenuAction::RowsClearAllStates,
    MenuAction::WindowFocusTable,
    MenuAction::WindowTileReports,
    MenuAction::WindowToggleFullscreen,
    MenuAction::WindowCloseActive,
    MenuAction::WindowCloseAllReports,
    MenuAction::ToggleSidebar,
    MenuAction::ToggleToolbar,
    MenuAction::ToggleDetachedWindows,
    MenuAction::SwitchProfile,
    MenuAction::CycleTheme,
    MenuAction::KeyboardShortcuts,
    MenuAction::OpenDocumentation,
    MenuAction::WhatsNew,
    MenuAction::CheckForUpdates,
];

impl MenuAction {
    /// Human-readable label exposed for menus and the Quick Search palette.
    pub fn display_label(self) -> &'static str {
        self.label()
    }
}

const ANALYSE_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::Distribution),
    MenuEntry::new(MenuAction::FitYByX),
    MenuEntry::new(MenuAction::FitModel),
    MenuEntry::new(MenuAction::Multivariate),
    MenuEntry::new(MenuAction::Contingency),
];

const DOE_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::DoeClassicalFactorial),
    MenuEntry::new(MenuAction::DoeResponseSurface),
    MenuEntry::new(MenuAction::DoeOptimalDesign),
    MenuEntry::new(MenuAction::DoeDesirabilityProfiler),
];

const QUALITY_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::QualitySpcControlChart),
    MenuEntry::new(MenuAction::QualityProcessCapability),
    MenuEntry::new(MenuAction::QualityGageRr),
];

const RELIABILITY_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::ReliabilityKaplanMeier),
    MenuEntry::new(MenuAction::ReliabilityLifeTest),
    MenuEntry::new(MenuAction::ReliabilityCoxAlt),
];

const ADVANCED_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::MixedModels),
    MenuEntry::new(MenuAction::TimeSeriesDsp),
    MenuEntry::new(MenuAction::BayesianInference),
];

const TABLES_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::FormulaColumn),
    MenuEntry::new(MenuAction::SummaryTable),
];

const GRAPH_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::GraphBuilder),
];

const VIEW_MENU: &[MenuEntry] = &[
    MenuEntry::new(MenuAction::SwitchProfile),
    MenuEntry::new(MenuAction::ToggleSidebar),
    MenuEntry::new(MenuAction::ToggleToolbar),
    MenuEntry::new(MenuAction::ToggleHighContrast),
];

/// Render one flat list of menu buttons, applying config-side effects and
/// emitting every action the user clicks.
fn render_menu_entries(
    ui: &mut egui::Ui,
    entries: &[MenuEntry],
    config: &mut WorkspaceConfig,
    events: &mut Vec<MenuAction>,
) {
    for entry in entries {
        let shortcut = entry.shortcut();
        let label = if shortcut.is_empty() {
            entry.label().to_string()
        } else {
            format!("{} ({shortcut})", entry.label())
        };
        if ui.button(label).clicked() {
            apply_event(config, entry.action);
            events.push(entry.action);
            ui.close_menu();
        }
    }
}
fn file_menu() -> &'static str {
    "File"
}

/// Render the top menu bar (File / Tables / Rows / Cols / DOE / Analyze / Graph / View / Window) into `ui`.
///
/// Returns the actions selected by menu clicks during this frame; callers are
/// responsible for applying the returned [`MenuAction`]s. Keyboard shortcuts
/// pressed during this frame are also collected.
pub fn render_top_menu_bar(ui: &mut egui::Ui, config: &mut WorkspaceConfig) -> Vec<MenuAction> {
    render_top_menu_bar_with_badge(ui, config, None)
}

/// Same as [`render_top_menu_bar`], with an optional clickable update-available
/// pill rendered on the right edge of the menu bar.
pub fn render_top_menu_bar_with_badge(
    ui: &mut egui::Ui,
    config: &mut WorkspaceConfig,
    update_badge: Option<&str>,
) -> Vec<MenuAction> {
    let mut events: Vec<MenuAction> = Vec::new();

    ui.horizontal(|ui| {
        ui.strong("LEAP");
        ui.separator();

        ui.menu_button(file_menu(), |ui| {
            render_menu_entries(ui, FILE_MENU, config, &mut events);
        });

        ui.menu_button("Tables", |ui| {
            render_menu_entries(ui, TABLES_MENU, config, &mut events);
        });

        ui.menu_button("Rows", |ui| {
            render_menu_entries(ui, ROWS_MENU, config, &mut events);
        });

        ui.menu_button("Cols", |ui| {
            render_menu_entries(ui, COLS_MENU, config, &mut events);
        });

        ui.menu_button("DOE", |ui| {
            render_menu_entries(ui, DOE_MENU, config, &mut events);
        });

        ui.menu_button("Analyze", |ui| {
            render_menu_entries(ui, ANALYSE_MENU, config, &mut events);
            ui.separator();
            ui.menu_button("Quality & Process", |ui| {
                render_menu_entries(ui, QUALITY_MENU, config, &mut events);
            });
            ui.menu_button("Reliability & Survival", |ui| {
                render_menu_entries(ui, RELIABILITY_MENU, config, &mut events);
            });
            ui.separator();
            ui.menu_button("Advanced", |ui| {
                render_menu_entries(ui, ADVANCED_MENU, config, &mut events);
            });
        });

        ui.menu_button("Graph", |ui| {
            render_menu_entries(ui, GRAPH_MENU, config, &mut events);
        });

        ui.menu_button("View", |ui| {
            render_menu_entries(ui, VIEW_MENU, config, &mut events);
            ui.separator();
            let mut detached = config.detached_windows;
            if ui
                .checkbox(&mut detached, "Detach Child Windows (Native OS)")
                .on_hover_text("Open reports, Graph Builder, and engineering windows as movable native OS windows")
                .changed()
            {
                config.set_detached_windows(detached);
                events.push(MenuAction::ToggleDetachedWindows);
                ui.close_menu();
            }
            ui.separator();
            ui.menu_button(format!("Theme: {}", config.theme.label()), |ui| {
                for mode in [
                    ThemeMode::System,
                    ThemeMode::Light,
                    ThemeMode::Dark,
                    ThemeMode::HighContrast,
                ] {
                    if ui
                        .selectable_label(config.theme == mode, mode.label())
                        .clicked()
                    {
                        config.set_theme(mode);
                        events.push(MenuAction::CycleTheme);
                        ui.close_menu();
                    }
                }
            });
        });

        ui.menu_button("Window", |ui| {
            render_menu_entries(ui, WINDOW_MENU, config, &mut events);
        });

        ui.menu_button("Help", |ui| {
            render_menu_entries(ui, HELP_MENU, config, &mut events);
            ui.separator();
            let mut auto_check = config.auto_check_updates;
            if ui
                .checkbox(&mut auto_check, "Check for Updates Automatically")
                .on_hover_text("Check GitHub Releases once per day on startup (silent when offline)")
                .changed()
            {
                config.set_auto_check_updates(auto_check);
                events.push(MenuAction::ToggleAutoUpdateCheck);
                ui.close_menu();
            }
            ui.separator();
            let active_name = match config.profile {
                WorkspaceProfile::ClassicWorkbench => "Classic Workbench",
                WorkspaceProfile::ModernDocked => "Modern Docked",
            };
            ui.weak(format!("Active profile: {active_name}"));
        });

        ui.separator();
        let (profile_label, _) = match config.profile {
            WorkspaceProfile::ClassicWorkbench => ("Classic Workbench", false),
            WorkspaceProfile::ModernDocked => ("Modern Docked", true),
        };
        ui.weak(profile_label);
        if ui
            .small_button("Toggle Profile")
            .on_hover_text("Switch Profile (Ctrl+Shift+P)")
            .clicked()
        {
            config.cycle_profile();
            events.push(MenuAction::SwitchProfile);
        }
        if ui
            .small_button(format!("Theme: {}", config.theme.label()))
            .on_hover_text("Cycle Theme (Ctrl+Shift+T)")
            .clicked()
        {
            config.cycle_theme();
            events.push(MenuAction::CycleTheme);
        }
        if ui.small_button("Hotkeys (F1)").clicked() {
            events.push(MenuAction::KeyboardShortcuts);
        }
        if let Some(badge) = update_badge {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let dark = ui.style().visuals.dark_mode;
                let fill = if dark {
                    egui::Color32::from_rgb(28, 92, 54)
                } else {
                    egui::Color32::from_rgb(212, 242, 222)
                };
                let text_col = if dark {
                    egui::Color32::from_rgb(230, 255, 238)
                } else {
                    egui::Color32::from_rgb(16, 86, 42)
                };
                let btn = egui::Button::new(
                    egui::RichText::new(badge).color(text_col).strong().small(),
                )
                .fill(fill)
                .corner_radius(egui::CornerRadius::same(10));
                if ui
                    .add(btn)
                    .on_hover_text("Click to view changelog and install update")
                    .clicked()
                {
                    events.push(MenuAction::CheckForUpdates);
                }
            });
        }
    });

    // Keyboard shortcuts (pressed this frame, not consumed by a text editor).
    let text_focused = ui.ctx().wants_keyboard_input();
    let pressed: Vec<(Key, Modifiers)> = ui
        .ctx()
        .input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key { key, pressed: true, modifiers, repeat: false, .. } => {
                        Some((*key, *modifiers))
                    }
                    _ => None,
                })
                .collect()
        });

    for (key, mods) in pressed {
        // Global help / command palette chords work even while a text box has focus.
        if key == Key::F1 && mods_match(mods, Modifiers::NONE) {
            events.push(MenuAction::KeyboardShortcuts);
            continue;
        }
        if key == Key::Slash && mods_match(mods, Modifiers::CTRL) {
            events.push(MenuAction::KeyboardShortcuts);
            continue;
        }
        if key == Key::Comma && mods_match(mods, Modifiers::CTRL) {
            events.push(MenuAction::QuickSearch);
            continue;
        }
        if (key == Key::F11 && mods_match(mods, Modifiers::NONE))
            || (key == Key::F && mods_match(mods, Modifiers::CTRL | Modifiers::SHIFT))
        {
            events.push(MenuAction::WindowToggleFullscreen);
            continue;
        }
        if text_focused {
            continue;
        }
        // Undo/Redo: Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y.
        if key == Key::Z && mods_match(mods, Modifiers::CTRL) {
            events.push(MenuAction::Undo);
            continue;
        } else if (key == Key::Z && mods_match(mods, Modifiers::CTRL | Modifiers::SHIFT))
            || (key == Key::Y && mods_match(mods, Modifiers::CTRL))
        {
            events.push(MenuAction::Redo);
            continue;
        }
        for &action in &[
            MenuAction::LoadDemoData,
            MenuAction::ImportFile,
            MenuAction::SaveWorkspace,
            MenuAction::SaveWorkspaceAs,
            MenuAction::ExportCsv,
            MenuAction::Distribution,
            MenuAction::FitYByX,
            MenuAction::FitModel,
            MenuAction::Multivariate,
            MenuAction::Contingency,
            MenuAction::GraphBuilder,
            MenuAction::FormulaColumn,
            MenuAction::SummaryTable,
            MenuAction::SwitchProfile,
            MenuAction::CycleTheme,
            MenuAction::ToggleHighContrast,
            MenuAction::ToggleSidebar,
            MenuAction::RowsSelectAll,
            MenuAction::RowsClearSelection,
            MenuAction::RowsInvertSelection,
            MenuAction::RowsExcludeSelected,
            MenuAction::RowsHideAndExcludeSelected,
            MenuAction::RowsHideSelected,
            MenuAction::RowsLabelSelected,
            MenuAction::RowsClearAllStates,
            MenuAction::WindowFocusTable,
            MenuAction::WindowTileReports,
            MenuAction::WindowCloseActive,
            MenuAction::WindowCloseAllReports,
            MenuAction::DoeClassicalFactorial,
            MenuAction::DoeResponseSurface,
            MenuAction::DoeOptimalDesign,
            MenuAction::DoeDesirabilityProfiler,
            MenuAction::QualitySpcControlChart,
            MenuAction::QualityProcessCapability,
            MenuAction::QualityGageRr,
            MenuAction::ReliabilityKaplanMeier,
            MenuAction::ReliabilityLifeTest,
            MenuAction::ReliabilityCoxAlt,
            MenuAction::MixedModels,
            MenuAction::TimeSeriesDsp,
            MenuAction::BayesianInference,
            MenuAction::PluginsExtensions,
        ] {
            let Some((k, m)) = action.shortcut_key() else { continue };
            if key == k && mods_match(mods, m) {
                apply_event(config, action);
                events.push(action);
            }
        }
    }

    events
}

/// Match modifiers across Linux/Windows (`ctrl + command`), macOS (`command`),
/// and synthetic headless `RawInput` (`ctrl` only).
fn mods_match(actual: Modifiers, expected: Modifiers) -> bool {
    let actual_ctrl = actual.ctrl || actual.command;
    let expected_ctrl = expected.ctrl || expected.command;
    actual_ctrl == expected_ctrl && actual.shift == expected.shift && actual.alt == expected.alt
}

/// Apply the workspace logic implied by a returned event (profile/config edits).
pub fn apply_event(config: &mut WorkspaceConfig, action: MenuAction) {
    match action {
        MenuAction::SwitchProfile => config.cycle_profile(),
        MenuAction::CycleTheme => config.cycle_theme(),
        MenuAction::ToggleHighContrast => config.toggle_high_contrast(),
        MenuAction::ToggleSidebar => config.set_show_sidebar(!config.show_sidebar),
        MenuAction::ToggleToolbar => config.set_show_toolbar(!config.show_toolbar),
        MenuAction::ToggleDetachedWindows => config.set_detached_windows(!config.detached_windows),
        _ => {}
    }
}

/// Compact single-row quick-launch bar rendered directly under the top menu bar.
///
/// Returns the list of [`MenuAction`]s clicked this frame plus an optional
/// report id when a window pill was clicked (to bring that report to front).
pub fn render_quick_toolbar(
    ui: &mut egui::Ui,
    config: &WorkspaceConfig,
    open_reports: &[(u64, String)],
    graph_builder_open: bool,
) -> (Vec<MenuAction>, Option<u64>) {
    let mut events: Vec<MenuAction> = Vec::new();
    let mut focus_report: Option<u64> = None;
    if !config.show_toolbar {
        return (events, focus_report);
    }

    ui.horizontal(|ui| {
        ui.strong("Quick");
        ui.separator();
        let quick: &[(&str, MenuAction)] = &[
            ("Open", MenuAction::ImportFile),
            ("Save", MenuAction::SaveWorkspace),
            ("Demo", MenuAction::LoadDemoData),
        ];
        for &(label, action) in quick {
            let mut resp = ui.small_button(label);
            let sc = action.shortcut_label();
            if !sc.is_empty() {
                resp = resp.on_hover_text(format!("{} ({sc})", action.display_label()));
            }
            if resp.clicked() {
                events.push(action);
            }
        }
        ui.separator();
        let analyses: &[(&str, MenuAction)] = &[
            ("Distribution", MenuAction::Distribution),
            ("Fit Y by X", MenuAction::FitYByX),
            ("Fit Model", MenuAction::FitModel),
            ("Graph Builder", MenuAction::GraphBuilder),
        ];
        for &(label, action) in analyses {
            let mut resp = ui.small_button(label);
            let sc = action.shortcut_label();
            if !sc.is_empty() {
                resp = resp.on_hover_text(format!("{} ({sc})", action.display_label()));
            }
            if resp.clicked() {
                events.push(action);
            }
        }
        ui.separator();
        let engineering: &[(&str, MenuAction)] = &[
            ("DOE", MenuAction::DoeClassicalFactorial),
            ("SPC", MenuAction::QualitySpcControlChart),
        ];
        for &(label, action) in engineering {
            let mut resp = ui.small_button(label);
            let sc = action.shortcut_label();
            if !sc.is_empty() {
                resp = resp.on_hover_text(format!("{} ({sc})", action.display_label()));
            }
            if resp.clicked() {
                events.push(action);
            }
        }
        ui.separator();
        if ui.small_button("Undo").on_hover_text("Undo (Ctrl+Z)").clicked() {
            events.push(MenuAction::Undo);
        }
        if ui
            .small_button("Redo")
            .on_hover_text("Redo (Ctrl+Shift+Z)")
            .clicked()
        {
            events.push(MenuAction::Redo);
        }

        // Right side (after a separator): compact open-report pills + Graph
        // Builder active indicator.
        ui.separator();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if graph_builder_open {
                let (rect, _) = ui.allocate_at_least(egui::vec2(14.0, 14.0), egui::Sense::hover());
                let center = rect.center();
                ui.painter().circle_filled(center, 6.0, egui::Color32::from_rgb(38, 150, 140));
                ui.painter().circle_stroke(center, 6.0, Stroke::new(1.5_f32, egui::Color32::WHITE));
            }
            for (id, title) in open_reports.iter().rev() {
                if ui.small_button(format!("{title}  >")).clicked() {
                    focus_report = Some(*id);
                }
            }
        });
    });

    (events, focus_report)
}

/// Workspace chrome: top menu bar plus an optional sidebar slot.
///
/// `ui_sidebar` receives a fresh sidebar area when `config.show_sidebar` is set.
pub fn render_workspace_chrome(
    ctx: &Context,
    config: &mut WorkspaceConfig,
    ui_sidebar: &mut dyn FnMut(&mut egui::Ui),
) -> Vec<MenuAction> {
    let mut events = Vec::new();
    egui::TopBottomPanel::top("leap_top_menu_bar").show(ctx, |ui| {
        events.append(&mut render_top_menu_bar(ui, config));
    });
    if config.show_sidebar {
        match config.profile {
            WorkspaceProfile::ClassicWorkbench => {
                egui::SidePanel::left("leap_classic_sidebar")
                    .resizable(true)
                    .default_width(280.0)
                    .show(ctx, ui_sidebar);
            }
            WorkspaceProfile::ModernDocked => {
                egui::SidePanel::left("leap_modern_sidebar")
                    .resizable(true)
                    .default_width(240.0)
                    .show(ctx, ui_sidebar);
            }
        }
    }
    events
}

// ── tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, Vec2};

    fn render_menu_bar_headless(
        config: &mut WorkspaceConfig,
        raw_events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Vec<MenuAction>) {
        let ctx = Context::default();
        config.apply_to_ctx(&ctx);
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100.0, 400.0)));
        raw.events = raw_events;
        let mut events = Vec::new();
        let output = ctx.run(raw, |ctx| {
            egui::TopBottomPanel::top("bar").show(ctx, |ui| {
                events.append(&mut render_top_menu_bar(ui, config));
            });
        });
        (output, events)
    }

    /// Collect all text-bearing shapes for trademark/label inspection.
    fn all_text(output: &egui::FullOutput) -> String {
        let mut text = String::new();
        for clipped in &output.shapes {
            text.push_str(&format!("{:?}", clipped.shape));
        }
        text
    }

    const BANNER: &[&str] = &[
        "jmp", "minitab", "origin", "jamovi", "jasp", "rstudio", "excel", "orange", "jsL",
        "sas", "spss",
    ];

    fn assert_clean_and_labeled(output: &egui::FullOutput) {
        let text = all_text(output).to_lowercase();
        for banned in BANNER {
            assert!(
                !text.contains(&banned.to_lowercase()),
                "trademark/third-party text {banned:?} found in workspace render"
            );
        }
        // Menu captions from the clean-room contract.
        for menu in ["File", "Tables", "Analyze", "Graph", "View"] {
            assert!(text.contains(&menu.to_lowercase()), "missing top menu {menu:?}");
        }
    }

    #[test]
    fn config_defaults_and_toggles() {
        let mut cfg = WorkspaceConfig::new(WorkspaceProfile::ClassicWorkbench);
        assert_eq!(cfg.profile, WorkspaceProfile::ClassicWorkbench);
        assert!(!cfg.high_contrast);
        assert!((cfg.font_scale - 1.0).abs() < 1e-6);
        assert!(cfg.show_sidebar);
        cfg.toggle_high_contrast();
        assert!(cfg.high_contrast);
        cfg.cycle_profile();
        assert_eq!(cfg.profile, WorkspaceProfile::ModernDocked);
        cfg.cycle_profile();
        assert_eq!(cfg.profile, WorkspaceProfile::ClassicWorkbench);
        cfg.set_font_scale(2.5);
        assert!((cfg.font_scale - 2.5).abs() < 1e-6);
        cfg.set_font_scale(10.0);
        assert!((cfg.font_scale - 3.0).abs() < 1e-6, "font scale clamped");
    }

    #[test]
    fn classic_workbench_renders_clean() {
        let mut cfg = WorkspaceConfig::new(WorkspaceProfile::ClassicWorkbench);
        let (output, _events) = render_menu_bar_headless(&mut cfg, Vec::new());
        assert!(!output.shapes.is_empty(), "classic profile must render");
        assert_clean_and_labeled(&output);
    }

    #[test]
    fn modern_docked_renders_clean() {
        let mut cfg = WorkspaceConfig::new(WorkspaceProfile::ModernDocked);
        let (output, _events) = render_menu_bar_headless(&mut cfg, Vec::new());
        assert!(!output.shapes.is_empty(), "modern profile must render");
        assert_clean_and_labeled(&output);
    }

    #[test]
    fn keyboard_shortcut_emits_action() {
        let mut cfg = WorkspaceConfig::new(WorkspaceProfile::ClassicWorkbench);
        let events = vec![egui::Event::Key {
            key: Key::D,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }];
        let (_out, events_out) = render_menu_bar_headless(&mut cfg, events);
        assert!(events_out.contains(&MenuAction::Distribution));
    }

    #[test]
    fn keyboard_shortcut_toggles_high_contrast() {
        let mut cfg = WorkspaceConfig::new(WorkspaceProfile::ModernDocked);
        let before = cfg.high_contrast;
        let events = vec![egui::Event::Key {
            key: Key::H,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL | Modifiers::SHIFT,
        }];
        let (_out, events_out) = render_menu_bar_headless(&mut cfg, events);
        assert!(events_out.contains(&MenuAction::ToggleHighContrast));
        assert_ne!(cfg.high_contrast, before);
    }

    #[test]
    fn show_toolbar_defaults_true_and_serde_default() {
        let cfg = WorkspaceConfig::default();
        assert!(cfg.show_toolbar);

        let json = r#"{"profile":"ClassicWorkbench","theme":"System","high_contrast":false,"font_scale":1.0,"show_sidebar":true}"#;
        let de: WorkspaceConfig = serde_json::from_str(json).unwrap();
        assert!(de.show_toolbar, "missing show_toolbar must default to true");

        let json2 = r#"{"profile":"ModernDocked","theme":"Dark","high_contrast":false,"font_scale":1.5,"show_sidebar":true,"show_toolbar":false}"#;
        let de2: WorkspaceConfig = serde_json::from_str(json2).unwrap();
        assert!(!de2.show_toolbar);

        let mut cfg = WorkspaceConfig::default();
        cfg.set_show_toolbar(false);
        assert!(!cfg.show_toolbar);
        cfg.set_show_toolbar(true);
        assert!(cfg.show_toolbar);
    }

    #[test]
    fn toggle_sidebar_and_toolbar_applied_in_apply_event() {
        let mut cfg = WorkspaceConfig::default();
        let before = cfg.show_sidebar;
        apply_event(&mut cfg, MenuAction::ToggleSidebar);
        assert_eq!(cfg.show_sidebar, !before);
        assert!(cfg.show_toolbar, "sidebar toggle must not touch toolbar");

        let before = cfg.show_toolbar;
        apply_event(&mut cfg, MenuAction::ToggleToolbar);
        assert_eq!(cfg.show_toolbar, !before);

        // And the reverse direction works.
        apply_event(&mut cfg, MenuAction::ToggleSidebar);
        apply_event(&mut cfg, MenuAction::ToggleToolbar);
        assert!(cfg.show_sidebar);
        assert!(cfg.show_toolbar);
    }

    fn top_bar_texts(output: &egui::FullOutput) -> String {
        let mut text = String::new();
        for clipped in &output.shapes {
            match &clipped.shape {
                egui::Shape::Text(t) => text.push_str(&format!("{} ", t.galley.job.text)),
                _ => {}
            }
        }
        text
    }

    #[test]
    fn menu_taxonomy_renders() {
        let mut cfg = WorkspaceConfig::new(WorkspaceProfile::ClassicWorkbench);
        let (output, _events) = render_menu_bar_headless(&mut cfg, Vec::new());
        let text = top_bar_texts(&output);
        for menu in ["File", "Tables", "Rows", "Cols", "DOE", "Analyze", "Graph", "View", "Window"] {
            assert!(text.contains(menu), "missing top menu {menu:?} in {text:?}");
        }
    }

    #[test]
    fn new_menu_actions_and_labels() {
        // The workbench taxonomy is backed by real, distinct `MenuAction`
        // variants so every click is emitted to the application shell.
        let expected: &[(&[MenuEntry], &[(&str, MenuAction)])] = &[
            (
                FILE_MENU,
                &[
                    ("Load Demo Dataset", MenuAction::LoadDemoData),
                    ("Open Workspace / Data...", MenuAction::ImportFile),
                    ("Save Workspace", MenuAction::SaveWorkspace),
                    ("Save Workspace As...", MenuAction::SaveWorkspaceAs),
                    ("Export CSV...", MenuAction::ExportCsv),
                    ("Plugins & Extensions", MenuAction::PluginsExtensions),
                ],
            ),
            (
                ROWS_MENU,
                &[
                    ("Select All Rows", MenuAction::RowsSelectAll),
                    ("Clear Selection", MenuAction::RowsClearSelection),
                    ("Invert Selection", MenuAction::RowsInvertSelection),
                    ("Exclude Selected", MenuAction::RowsExcludeSelected),
                    ("Hide & Exclude Selected", MenuAction::RowsHideAndExcludeSelected),
                    ("Clear Exclusions", MenuAction::RowsClearExclusions),
                    ("Hide Selected", MenuAction::RowsHideSelected),
                    ("Unhide All", MenuAction::RowsUnhideAll),
                    ("Label Selected", MenuAction::RowsLabelSelected),
                    ("Clear Labels", MenuAction::RowsClearLabels),
                    ("Clear All Row States", MenuAction::RowsClearAllStates),
                ],
            ),
            (
                COLS_MENU,
                &[
                    ("Formula Column", MenuAction::FormulaColumn),
                    ("Cycle Modeling Type", MenuAction::ColsCycleModelingType),
                    ("Summary Table", MenuAction::SummaryTable),
                ],
            ),
            (
                VIEW_MENU,
                &[
                    ("Switch Profile", MenuAction::SwitchProfile),
                    ("Toggle Sidebar", MenuAction::ToggleSidebar),
                    ("Toggle Toolbar", MenuAction::ToggleToolbar),
                    ("Toggle High Contrast", MenuAction::ToggleHighContrast),
                ],
            ),
            (
                WINDOW_MENU,
                &[
                    ("Focus Data Table", MenuAction::WindowFocusTable),
                    ("Tile Open Windows", MenuAction::WindowTileReports),
                    ("Fullscreen Focus", MenuAction::WindowToggleFullscreen),
                    ("Close Active Window", MenuAction::WindowCloseActive),
                    ("Close All Reports", MenuAction::WindowCloseAllReports),
                ],
            ),
            (
                HELP_MENU,
                &[
                    ("Quick Search...", MenuAction::QuickSearch),
                    ("Keyboard Shortcuts...", MenuAction::KeyboardShortcuts),
                    ("Documentation...", MenuAction::OpenDocumentation),
                    ("What's New (Changelog)...", MenuAction::WhatsNew),
                    ("Check for Updates...", MenuAction::CheckForUpdates),
                ],
            ),
        ];
        for (menu, items) in expected {
            assert_eq!(menu.len(), items.len(), "menu entry count");
            for (entry, (label, action)) in menu.iter().zip(items.iter()) {
                assert_eq!(entry.label(), *label);
                assert_eq!(entry.action, *action);
            }
        }
        assert_ne!(MenuAction::Undo, MenuAction::Redo);
        assert_ne!(MenuAction::Undo, MenuAction::SwitchProfile);
        assert_ne!(MenuAction::Redo, MenuAction::CycleTheme);
        assert_ne!(MenuAction::ExportCsv, MenuAction::PluginsExtensions);
        assert_ne!(MenuAction::ToggleSidebar, MenuAction::DoeDesirabilityProfiler);
        assert_ne!(MenuAction::WindowFocusTable, MenuAction::Multivariate);
    }

    fn menu_entry_click(entries: &[MenuEntry], needle: &str) -> Vec<MenuAction> {
        let ctx = Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(600.0, 400.0));
        let mut cfg = WorkspaceConfig::default();
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(screen);
        let output = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut events = Vec::new();
                render_menu_entries(ui, entries, &mut cfg, &mut events);
            });
        });
        let pos = text_position(&output, needle)
            .unwrap_or_else(|| panic!("needle {needle:?} rendered"));
        let rect = rect_containing(&output, pos)
            .unwrap_or_else(|| panic!("entry rect for {needle:?}"));
        let center = rect.center();

        let mut press = egui::RawInput::default();
        press.screen_rect = Some(screen);
        press.events = vec![
            egui::Event::PointerMoved(center),
            egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ];
        let _ = ctx.run(press, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let mut events = Vec::new();
                render_menu_entries(ui, entries, &mut cfg, &mut events);
            });
        });

        let mut release = egui::RawInput::default();
        release.screen_rect = Some(screen);
        release.events = vec![egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }];
        let mut clicked = Vec::new();
        let _ = ctx.run(release, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                render_menu_entries(ui, entries, &mut cfg, &mut clicked);
            });
        });
        clicked
    }

    #[test]
    fn workbench_menu_clicks_emit_real_actions() {
        for (entries, needle, expected) in [
            (FILE_MENU, "Export CSV... (Ctrl+Shift+S)", MenuAction::ExportCsv),
            (ROWS_MENU, "Invert Selection (Ctrl+Shift+I)", MenuAction::RowsInvertSelection),
            (WINDOW_MENU, "Focus Data Table (Ctrl+1)", MenuAction::WindowFocusTable),
        ] {
            let events = menu_entry_click(entries, needle);
            assert_eq!(events, vec![expected], "clicking {needle:?}");
        }
    }

    #[test]
    fn undo_redo_shortcuts_emit_actions() {
        let mut cfg = WorkspaceConfig::default();
        let profile_before = cfg.profile;
        let theme_before = cfg.theme;
        let undo_events = vec![egui::Event::Key {
            key: Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }];
        let (_out, events_out) = render_menu_bar_headless(&mut cfg, undo_events);
        assert!(events_out.contains(&MenuAction::Undo));
        assert_eq!(cfg.profile, profile_before, "Undo must not cycle the profile");
        assert_eq!(cfg.theme, theme_before, "Undo must not cycle the theme");

        let redo_events = vec![egui::Event::Key {
            key: Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL | Modifiers::SHIFT,
        }];
        let (_out, events_out) = render_menu_bar_headless(&mut cfg, redo_events);
        assert!(events_out.contains(&MenuAction::Redo));
        assert_eq!(cfg.profile, profile_before, "Redo must not cycle the profile");
        assert_eq!(cfg.theme, theme_before, "Redo must not cycle the theme");
    }

    fn render_quick_toolbar_headless(
        cfg: &mut WorkspaceConfig,
        reports: &[(u64, String)],
        graph_open: bool,
    ) -> (egui::FullOutput, Vec<MenuAction>, Option<u64>) {
        let ctx = Context::default();
        cfg.apply_to_ctx(&ctx);
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 200.0)));
        let mut captured: Option<(Vec<MenuAction>, Option<u64>)> = None;
        let output = ctx.run(raw, |ctx| {
            let mut out = (Vec::new(), None);
            egui::TopBottomPanel::top("quickbar").show(ctx, |ui| {
                out = render_quick_toolbar(ui, cfg, reports, graph_open);
            });
            captured = Some(out);
        });
        let (events, focus) = captured.unwrap();
        (output, events, focus)
    }

    #[test]
    fn quick_toolbar_renders_when_enabled_and_hidden_when_disabled() {
        let reports = vec![(7u64, "Report A".to_string()), (9u64, "Report B".to_string())];

        let mut cfg = WorkspaceConfig::new(WorkspaceProfile::ClassicWorkbench);
        cfg.set_show_toolbar(true);
        let (output, events, focus) = render_quick_toolbar_headless(&mut cfg, &reports, true);
        assert!(!output.shapes.is_empty(), "quick toolbar must render");
        let text = top_bar_texts(&output);
        for label in ["Open", "Demo", "Distribution", "Fit Y by X", "Fit Model", "Graph Builder", "DOE", "SPC", "Undo", "Redo"] {
            assert!(text.contains(label), "missing quick button {label:?} in {text:?}");
        }
        assert!(text.contains("Report A"), "missing pill: {text:?}");
        assert!(text.contains("Report B"), "missing pill: {text:?}");
        assert!(events.is_empty());
        assert!(focus.is_none());
        // Active Graph Builder indicator (vector circle shape) is present.
        assert!(output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Circle(_))));

        let mut cfg2 = WorkspaceConfig::new(WorkspaceProfile::ClassicWorkbench);
        cfg2.set_show_toolbar(false);
        let (output2, events2, focus2) = render_quick_toolbar_headless(&mut cfg2, &reports, true);
        assert!(!top_bar_texts(&output2).contains("Undo"));
        assert!(events2.is_empty());
        assert!(focus2.is_none());
    }

    fn text_position(output: &egui::FullOutput, needle: &str) -> Option<Pos2> {
        for clipped in &output.shapes {
            if let egui::Shape::Text(t) = &clipped.shape {
                if t.galley.job.text.contains(needle) {
                    return Some(t.pos);
                }
            }
        }
        None
    }

    fn rect_containing(output: &egui::FullOutput, pos: Pos2) -> Option<Rect> {
        let mut best: Option<Rect> = None;
        for clipped in &output.shapes {
            if let egui::Shape::Rect(r) = &clipped.shape {
                if r.rect.contains(pos) {
                    let area = r.rect.width() * r.rect.height();
                    let better = best.map(|b| area < (b.width() * b.height())).unwrap_or(true);
                    if better {
                        best = Some(r.rect);
                    }
                }
            }
        }
        best
    }

    fn quick_toolbar_click(
        needle: &str,
        cfg: &mut WorkspaceConfig,
        reports: &[(u64, String)],
    ) -> (Vec<MenuAction>, Option<u64>) {
        let ctx = Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 200.0));
        let mut raw = egui::RawInput::default();
        raw.screen_rect = Some(screen);

        let output = ctx.run(raw.clone(), |ctx| {
            egui::TopBottomPanel::top("quickbar").show(ctx, |ui| {
                let _ = render_quick_toolbar(ui, cfg, reports, false);
            });
        });
        // Some text/button shapes may sit inside a scroll or panel; find the needle.
        let pos = text_position(&output, needle).unwrap_or_else(|| panic!("needle {needle:?} rendered"));
        let rect = rect_containing(&output, pos).unwrap_or_else(|| panic!("button rect for {needle:?}"));
        let center = rect.center();

        // Frame 1: press.
        let mut raw_press = egui::RawInput::default();
        raw_press.screen_rect = Some(screen);
        raw_press.events = vec![
            egui::Event::PointerMoved(center),
            egui::Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
        ];
        let _ = ctx.run(raw_press, |ctx| {
            egui::TopBottomPanel::top("quickbar").show(ctx, |ui| {
                let _ = render_quick_toolbar(ui, cfg, reports, false);
            });
        });

        // Frame 2: release -> click commits.
        let mut raw_release = egui::RawInput::default();
        raw_release.screen_rect = Some(screen);
        raw_release.events = vec![egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        }];
        let mut captured = (Vec::new(), None);
        let _ = ctx.run(raw_release, |ctx| {
            egui::TopBottomPanel::top("quickbar").show(ctx, |ui| {
                captured = render_quick_toolbar(ui, cfg, reports, false);
            });
        });
        captured
    }

    #[test]
    fn quick_toolbar_pill_click_returns_report_id() {
        let reports = vec![(42u64, "Alpha Report".to_string())];
        let mut cfg = WorkspaceConfig::default();
        let (_events, focus) = quick_toolbar_click("Alpha Report", &mut cfg, &reports);
        assert_eq!(focus, Some(42u64));
    }

    #[test]
    fn undo_quick_button_click_emits_undo_action() {
        let mut cfg = WorkspaceConfig::default();
        let reports: Vec<(u64, String)> = Vec::new();
        let (events, _) = quick_toolbar_click("Undo", &mut cfg, &reports);
        assert!(events.contains(&MenuAction::Undo), "events: {events:?}");
    }

    #[test]
    fn quick_toolbar_renders_clean_room() {
        const QUICK_BANNER: &[&str] = &[
            "jmp", "minitab", "origin", "jamovi", "jasp", "rstudio", "excel", "orange", "jsL",
            "sas", "spss",
        ];
        let reports = vec![(1u64, "Alpha".to_string())];
        let mut cfg = WorkspaceConfig::default();
        let (output, _, _) = render_quick_toolbar_headless(&mut cfg, &reports, false);
        let text = all_text(&output).to_lowercase();
        for banned in QUICK_BANNER {
            assert!(
                !text.contains(&banned.to_lowercase()),
                "trademark/third-party text {banned:?} found in quick toolbar"
            );
        }
    }

    #[test]
    fn sidebar_config_controls_panel_mounting() {
        let ctx = Context::default();
        let mut cfg = WorkspaceConfig::new(WorkspaceProfile::ClassicWorkbench);
        cfg.set_show_sidebar(false);
        let events = {
            let mut e = Vec::new();
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                e.append(&mut render_workspace_chrome(ctx, &mut cfg, &mut |_ui| {}));
            });
            e
        };
        let _ = events;

        let mut cfg2 = WorkspaceConfig::new(WorkspaceProfile::ModernDocked);
        cfg2.set_show_sidebar(true);
        let mut sidebar_called = false;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let _ = render_workspace_chrome(ctx, &mut cfg2, &mut |_ui| {
                sidebar_called = true;
            });
        });
        assert!(sidebar_called, "sidebar must mount when show_sidebar is true");
    }
}
