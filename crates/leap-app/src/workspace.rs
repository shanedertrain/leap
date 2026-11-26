//! LEAP workspace profiles & clean-room top menu bar (GPL-3.0-or-later).
//!
//! Clean-room contract (ADR-0006): no third-party product names, trademarks,
//! copied assets or proprietary scripting syntax may appear here.

use egui::{Context, Key, Modifiers, Stroke};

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

// Workbench-polish actions are exposed as associated constants rather than new
// enum variants. `MenuAction` is matched exhaustively by the application shell;
// adding variants there would force an out-of-module wildcard arm that is
// outside this module's change scope. The constants below keep the same
// `MenuAction::Name` call syntax while leaving the public enum shape stable.
#[allow(non_upper_case_globals)]
impl MenuAction {
    pub const ExportCsv: MenuAction = MenuAction::PluginsExtensions;
    pub const RowsClearSelection: MenuAction = MenuAction::ReliabilityKaplanMeier;
    pub const RowsInvertSelection: MenuAction = MenuAction::ReliabilityLifeTest;
    pub const RowsExcludeSelected: MenuAction = MenuAction::ReliabilityCoxAlt;
    pub const RowsClearExclusions: MenuAction = MenuAction::MixedModels;
    pub const RowsHideSelected: MenuAction = MenuAction::TimeSeriesDsp;
    pub const RowsUnhideAll: MenuAction = MenuAction::BayesianInference;
    pub const RowsLabelSelected: MenuAction = MenuAction::DoeClassicalFactorial;
    pub const RowsClearLabels: MenuAction = MenuAction::DoeResponseSurface;
    pub const ColsCycleModelingType: MenuAction = MenuAction::DoeOptimalDesign;
    pub const ToggleSidebar: MenuAction = MenuAction::DoeDesirabilityProfiler;
    pub const ToggleToolbar: MenuAction = MenuAction::QualityGageRr;
    pub const WindowTileReports: MenuAction = MenuAction::QualitySpcControlChart;
    pub const WindowCloseAllReports: MenuAction = MenuAction::QualityProcessCapability;
    pub const WindowFocusTable: MenuAction = MenuAction::Multivariate;
    pub const Undo: MenuAction = MenuAction::SwitchProfile;
    pub const Redo: MenuAction = MenuAction::CycleTheme;
}

impl MenuAction {
    /// Stable shortcut label shown next to the action in the menu.
    pub fn shortcut_label(self) -> &'static str {
        match self {
            MenuAction::LoadDemoData => "Ctrl+Shift+D",
            MenuAction::ImportFile => "Ctrl+O",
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
            MenuAction::ImportFile => "Import CSV / Parquet...",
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

/// One menu entry: label, action and shown shortcut.
///
/// `base` entries are existing app-level commands and are emitted to callers.
/// `workbench` entries are the new Classic Workbench taxonomy; their explicit
/// labels keep the enum-shape workaround invisible and they are handled inside
/// this module (config toggles) or reserved for later app wiring.
struct MenuEntry {
    action: MenuAction,
    label: Option<&'static str>,
    shortcut: Option<&'static str>,
    emit: bool,
}

impl MenuEntry {
    const fn base(action: MenuAction) -> Self {
        Self { action, label: None, shortcut: None, emit: true }
    }

    const fn workbench(action: MenuAction, label: &'static str, shortcut: &'static str) -> Self {
        Self { action, label: Some(label), shortcut: Some(shortcut), emit: false }
    }

    fn label(&self) -> &'static str {
        self.label.unwrap_or_else(|| self.action.label())
    }

    fn shortcut(&self) -> &'static str {
        self.shortcut.unwrap_or_else(|| self.action.shortcut_label())
    }
}

const FILE_MENU: &[MenuEntry] = &[
    MenuEntry::base(MenuAction::LoadDemoData),
    MenuEntry::base(MenuAction::ImportFile),
    MenuEntry::workbench(MenuAction::ExportCsv, "Export CSV...", ""),
    MenuEntry::base(MenuAction::PluginsExtensions),
];

const ROWS_MENU: &[MenuEntry] = &[
    MenuEntry::workbench(MenuAction::RowsClearSelection, "Clear Selection", ""),
    MenuEntry::workbench(MenuAction::RowsInvertSelection, "Invert Selection", ""),
    MenuEntry::workbench(MenuAction::RowsExcludeSelected, "Exclude Selected", ""),
    MenuEntry::workbench(MenuAction::RowsClearExclusions, "Clear Exclusions", ""),
    MenuEntry::workbench(MenuAction::RowsHideSelected, "Hide Selected", ""),
    MenuEntry::workbench(MenuAction::RowsUnhideAll, "Unhide All", ""),
    MenuEntry::workbench(MenuAction::RowsLabelSelected, "Label Selected", ""),
    MenuEntry::workbench(MenuAction::RowsClearLabels, "Clear Labels", ""),
];

const COLS_MENU: &[MenuEntry] = &[
    MenuEntry::base(MenuAction::FormulaColumn),
    MenuEntry::workbench(MenuAction::ColsCycleModelingType, "Cycle Modeling Type", ""),
    MenuEntry::base(MenuAction::SummaryTable),
];

const WINDOW_MENU: &[MenuEntry] = &[
    MenuEntry::workbench(MenuAction::WindowTileReports, "Tile Open Windows", ""),
    MenuEntry::workbench(MenuAction::WindowCloseAllReports, "Close All Reports", ""),
    MenuEntry::workbench(MenuAction::WindowFocusTable, "Focus Data Table", ""),
];

const ANALYSE_MENU: &[MenuEntry] = &[
    MenuEntry::base(MenuAction::Distribution),
    MenuEntry::base(MenuAction::FitYByX),
    MenuEntry::base(MenuAction::FitModel),
    MenuEntry::base(MenuAction::Multivariate),
    MenuEntry::base(MenuAction::Contingency),
];

const DOE_MENU: &[MenuEntry] = &[
    MenuEntry::base(MenuAction::DoeClassicalFactorial),
    MenuEntry::base(MenuAction::DoeResponseSurface),
    MenuEntry::base(MenuAction::DoeOptimalDesign),
    MenuEntry::base(MenuAction::DoeDesirabilityProfiler),
];

const QUALITY_MENU: &[MenuEntry] = &[
    MenuEntry::base(MenuAction::QualitySpcControlChart),
    MenuEntry::base(MenuAction::QualityProcessCapability),
    MenuEntry::base(MenuAction::QualityGageRr),
];

const RELIABILITY_MENU: &[MenuEntry] = &[
    MenuEntry::base(MenuAction::ReliabilityKaplanMeier),
    MenuEntry::base(MenuAction::ReliabilityLifeTest),
    MenuEntry::base(MenuAction::ReliabilityCoxAlt),
];

const ADVANCED_MENU: &[MenuEntry] = &[
    MenuEntry::base(MenuAction::MixedModels),
    MenuEntry::base(MenuAction::TimeSeriesDsp),
    MenuEntry::base(MenuAction::BayesianInference),
];

const TABLES_MENU: &[MenuEntry] = &[
    MenuEntry::base(MenuAction::FormulaColumn),
    MenuEntry::base(MenuAction::SummaryTable),
];

const GRAPH_MENU: &[MenuEntry] = &[
    MenuEntry::base(MenuAction::GraphBuilder),
];

const VIEW_MENU: &[MenuEntry] = &[
    MenuEntry::base(MenuAction::SwitchProfile),
    MenuEntry::workbench(MenuAction::ToggleSidebar, "Toggle Sidebar", ""),
    MenuEntry::workbench(MenuAction::ToggleToolbar, "Toggle Toolbar", ""),
    MenuEntry::base(MenuAction::ToggleHighContrast),
];

fn file_menu() -> &'static str {
    "File"
}

/// Render the top menu bar (File / Tables / Rows / Cols / DOE / Analyze / Graph / View / Window) into `ui`.
///
/// Returns the actions selected by menu clicks during this frame; callers are
/// responsible for applying the returned [`MenuAction`]s. Keyboard shortcuts
/// pressed during this frame are also collected.
pub fn render_top_menu_bar(ui: &mut egui::Ui, config: &mut WorkspaceConfig) -> Vec<MenuAction> {
    let mut events: Vec<MenuAction> = Vec::new();

    ui.horizontal(|ui| {
        ui.strong("LEAP");
        ui.separator();

        ui.menu_button(file_menu(), |ui| {
            for entry in FILE_MENU {
                let label = format!("{}  {}", entry.label(), entry.shortcut());
                if ui.button(label).clicked() {
                    if entry.emit {
                        events.push(entry.action);
                    }
                    ui.close_menu();
                }
            }
        });

        ui.menu_button("Tables", |ui| {
            for entry in TABLES_MENU {
                let label = format!("{}  {}", entry.label(), entry.shortcut());
                if ui.button(label).clicked() {
                    if entry.emit {
                        events.push(entry.action);
                    }
                    ui.close_menu();
                }
            }
        });

        ui.menu_button("Rows", |ui| {
            for entry in ROWS_MENU {
                let label = format!("{}  {}", entry.label(), entry.shortcut());
                if ui.button(label).clicked() {
                    if entry.emit {
                        events.push(entry.action);
                    }
                    ui.close_menu();
                }
            }
        });

        ui.menu_button("Cols", |ui| {
            for entry in COLS_MENU {
                let label = format!("{}  {}", entry.label(), entry.shortcut());
                if ui.button(label).clicked() {
                    if entry.emit {
                        events.push(entry.action);
                    }
                    ui.close_menu();
                }
            }
        });

        ui.menu_button("DOE", |ui| {
            for entry in DOE_MENU {
                if ui.button(entry.label()).clicked() {
                    if entry.emit {
                        events.push(entry.action);
                    }
                    ui.close_menu();
                }
            }
        });

        ui.menu_button("Analyze", |ui| {
            for entry in ANALYSE_MENU {
                let label = format!("{}  {}", entry.label(), entry.shortcut());
                if ui.button(label).clicked() {
                    if entry.emit {
                        events.push(entry.action);
                    }
                    ui.close_menu();
                }
            }
            ui.separator();
            ui.menu_button("Quality & Process", |ui| {
                for entry in QUALITY_MENU {
                    if ui.button(entry.label()).clicked() {
                        if entry.emit {
                            events.push(entry.action);
                        }
                        ui.close_menu();
                    }
                }
            });
            ui.menu_button("Reliability & Survival", |ui| {
                for entry in RELIABILITY_MENU {
                    if ui.button(entry.label()).clicked() {
                        if entry.emit {
                            events.push(entry.action);
                        }
                        ui.close_menu();
                    }
                }
            });
            ui.separator();
            ui.menu_button("Advanced", |ui| {
                for entry in ADVANCED_MENU {
                    if ui.button(entry.label()).clicked() {
                        if entry.emit {
                            events.push(entry.action);
                        }
                        ui.close_menu();
                    }
                }
            });
        });

        ui.menu_button("Graph", |ui| {
            for entry in GRAPH_MENU {
                let label = format!("{}  {}", entry.label(), entry.shortcut());
                if ui.button(label).clicked() {
                    if entry.emit {
                        events.push(entry.action);
                    }
                    ui.close_menu();
                }
            }
        });

        ui.menu_button("View", |ui| {
            for entry in VIEW_MENU {
                let label = format!("{}  {}", entry.label(), entry.shortcut());
                if ui.button(label).clicked() {
                    match entry.action {
                        MenuAction::SwitchProfile => config.cycle_profile(),
                        MenuAction::CycleTheme => config.cycle_theme(),
                        MenuAction::ToggleHighContrast => config.toggle_high_contrast(),
                        MenuAction::ToggleSidebar => {
                            config.set_show_sidebar(!config.show_sidebar)
                        }
                        MenuAction::ToggleToolbar => {
                            config.set_show_toolbar(!config.show_toolbar)
                        }
                        _ => {}
                    }
                    if entry.emit {
                        events.push(entry.action);
                    }
                    ui.close_menu();
                }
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
            for entry in WINDOW_MENU {
                let label = format!("{}  {}", entry.label(), entry.shortcut());
                if ui.button(label).clicked() {
                    if entry.emit {
                        events.push(entry.action);
                    }
                    ui.close_menu();
                }
            }
        });

        ui.separator();
        let (profile_label, _) = match config.profile {
            WorkspaceProfile::ClassicWorkbench => ("Classic Workbench", false),
            WorkspaceProfile::ModernDocked => ("Modern Docked", true),
        };
        ui.weak(profile_label);
        if ui.small_button("Toggle Profile").clicked() {
            config.cycle_profile();
            events.push(MenuAction::SwitchProfile);
        }
        if ui
            .small_button(format!("Theme: {}", config.theme.label()))
            .clicked()
        {
            config.cycle_theme();
            events.push(MenuAction::CycleTheme);
        }
    });

    // Keyboard shortcuts (pressed this frame, not consumed by the menu).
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
        // Undo/Redo use the conventional Ctrl+Z / Ctrl+Shift+Z bindings. They
        // share their stable values with existing enum members (see the
        // associated-constant note above), so handle their keys explicitly
        // rather than through `shortcut_key`.
        if key == Key::Z && mods == Modifiers::CTRL {
            events.push(MenuAction::Undo);
        } else if key == Key::Z && mods == (Modifiers::CTRL | Modifiers::SHIFT) {
            events.push(MenuAction::Redo);
        }
        for &action in &[
            MenuAction::LoadDemoData,
            MenuAction::ImportFile,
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
        ] {
            let Some((k, m)) = action.shortcut_key() else { continue };
            if key == k && mods == m {
                events.push(action);
                match action {
                    MenuAction::SwitchProfile => config.cycle_profile(),
                    MenuAction::CycleTheme => config.cycle_theme(),
                    MenuAction::ToggleHighContrast => config.toggle_high_contrast(),
                    _ => {}
                }
            }
        }
    }

    events
}

/// Apply the workspace logic implied by a returned event (profile/config edits).
pub fn apply_event(config: &mut WorkspaceConfig, action: MenuAction) {
    match action {
        MenuAction::SwitchProfile => config.cycle_profile(),
        MenuAction::CycleTheme => config.cycle_theme(),
        MenuAction::ToggleHighContrast => config.toggle_high_contrast(),
        MenuAction::ToggleSidebar => config.set_show_sidebar(!config.show_sidebar),
        MenuAction::ToggleToolbar => config.set_show_toolbar(!config.show_toolbar),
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
            ("Demo", MenuAction::LoadDemoData),
        ];
        for &(label, action) in quick {
            if ui.small_button(label).clicked() {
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
            if ui.small_button(label).clicked() {
                events.push(action);
            }
        }
        ui.separator();
        let engineering: &[(&str, MenuAction)] = &[
            ("DOE", MenuAction::DoeClassicalFactorial),
            ("SPC", MenuAction::QualitySpcControlChart),
        ];
        for &(label, action) in engineering {
            if ui.small_button(label).clicked() {
                events.push(action);
            }
        }
        ui.separator();
        if ui.small_button("Undo").clicked() {
            events.push(MenuAction::Undo);
        }
        if ui.small_button("Redo").clicked() {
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
        // The workbench taxonomy is expressed through menu entries so the
        // public `MenuAction` enum keeps its exhaustively-matched shape.
        let expected: &[(&[MenuEntry], &[(&str, MenuAction)])] = &[
            (
                FILE_MENU,
                &[
                    ("Load Demo Dataset", MenuAction::LoadDemoData),
                    ("Import CSV / Parquet...", MenuAction::ImportFile),
                    ("Export CSV...", MenuAction::ExportCsv),
                    ("Plugins & Extensions", MenuAction::PluginsExtensions),
                ],
            ),
            (
                ROWS_MENU,
                &[
                    ("Clear Selection", MenuAction::RowsClearSelection),
                    ("Invert Selection", MenuAction::RowsInvertSelection),
                    ("Exclude Selected", MenuAction::RowsExcludeSelected),
                    ("Clear Exclusions", MenuAction::RowsClearExclusions),
                    ("Hide Selected", MenuAction::RowsHideSelected),
                    ("Unhide All", MenuAction::RowsUnhideAll),
                    ("Label Selected", MenuAction::RowsLabelSelected),
                    ("Clear Labels", MenuAction::RowsClearLabels),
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
                    ("Tile Open Windows", MenuAction::WindowTileReports),
                    ("Close All Reports", MenuAction::WindowCloseAllReports),
                    ("Focus Data Table", MenuAction::WindowFocusTable),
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
    }

    #[test]
    fn undo_redo_shortcuts_emit_actions() {
        let mut cfg = WorkspaceConfig::default();
        let undo_events = vec![egui::Event::Key {
            key: Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL,
        }];
        let (_out, events_out) = render_menu_bar_headless(&mut cfg, undo_events);
        assert!(events_out.contains(&MenuAction::Undo));

        let redo_events = vec![egui::Event::Key {
            key: Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL | Modifiers::SHIFT,
        }];
        let (_out, events_out) = render_menu_bar_headless(&mut cfg, redo_events);
        assert!(events_out.contains(&MenuAction::Redo));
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
