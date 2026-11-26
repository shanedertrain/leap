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

    fn shortcut_key(self) -> (Key, Modifiers) {
        match self {
            MenuAction::LoadDemoData => (Key::D, Modifiers::CTRL | Modifiers::SHIFT),
            MenuAction::ImportFile => (Key::O, Modifiers::CTRL),
            MenuAction::Distribution => (Key::D, Modifiers::CTRL),
            MenuAction::FitYByX => (Key::F, Modifiers::CTRL),
            MenuAction::FitModel => (Key::M, Modifiers::CTRL),
            MenuAction::Multivariate => (Key::M, Modifiers::CTRL | Modifiers::ALT),
            MenuAction::Contingency => (Key::C, Modifiers::CTRL | Modifiers::ALT),
            MenuAction::GraphBuilder => (Key::G, Modifiers::CTRL),
            MenuAction::FormulaColumn => (Key::L, Modifiers::CTRL | Modifiers::ALT),
            MenuAction::SummaryTable => (Key::S, Modifiers::CTRL | Modifiers::ALT),
            MenuAction::SwitchProfile => (Key::P, Modifiers::CTRL | Modifiers::SHIFT),
            MenuAction::CycleTheme => (Key::T, Modifiers::CTRL | Modifiers::SHIFT),
            MenuAction::ToggleHighContrast => (Key::H, Modifiers::CTRL | Modifiers::SHIFT),
            MenuAction::DoeClassicalFactorial => (Key::F, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::DoeResponseSurface => (Key::R, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::DoeOptimalDesign => (Key::O, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::DoeDesirabilityProfiler => (Key::P, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::QualitySpcControlChart => (Key::C, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::QualityProcessCapability => (Key::K, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::QualityGageRr => (Key::G, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::ReliabilityKaplanMeier => (Key::M, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::ReliabilityLifeTest => (Key::L, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::ReliabilityCoxAlt => (Key::X, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::MixedModels => (Key::N, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::TimeSeriesDsp => (Key::S, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::BayesianInference => (Key::B, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
            MenuAction::PluginsExtensions => (Key::E, Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT),
        }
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

/// Workspace-level configuration persisted in user preferences.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceConfig {
    pub profile: WorkspaceProfile,
    #[serde(default)]
    pub theme: ThemeMode,
    pub high_contrast: bool,
    pub font_scale: f32,
    pub show_sidebar: bool,
}

impl WorkspaceConfig {
    pub fn new(profile: WorkspaceProfile) -> Self {
        Self {
            profile,
            theme: ThemeMode::System,
            high_contrast: false,
            font_scale: 1.0,
            show_sidebar: true,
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
    }
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        Self::new(WorkspaceProfile::ClassicWorkbench)
    }
}

/// One menu entry: label, action and shown shortcut.
struct MenuEntry {
    action: MenuAction,
}

const FILE_MENU: &[MenuEntry] = &[
    MenuEntry { action: MenuAction::LoadDemoData },
    MenuEntry { action: MenuAction::ImportFile },
    MenuEntry { action: MenuAction::PluginsExtensions },
];

const ANALYSE_MENU: &[MenuEntry] = &[
    MenuEntry { action: MenuAction::Distribution },
    MenuEntry { action: MenuAction::FitYByX },
    MenuEntry { action: MenuAction::FitModel },
    MenuEntry { action: MenuAction::Multivariate },
    MenuEntry { action: MenuAction::Contingency },
];

const DOE_MENU: &[MenuEntry] = &[
    MenuEntry { action: MenuAction::DoeClassicalFactorial },
    MenuEntry { action: MenuAction::DoeResponseSurface },
    MenuEntry { action: MenuAction::DoeOptimalDesign },
    MenuEntry { action: MenuAction::DoeDesirabilityProfiler },
];

const QUALITY_MENU: &[MenuEntry] = &[
    MenuEntry { action: MenuAction::QualitySpcControlChart },
    MenuEntry { action: MenuAction::QualityProcessCapability },
    MenuEntry { action: MenuAction::QualityGageRr },
];

const RELIABILITY_MENU: &[MenuEntry] = &[
    MenuEntry { action: MenuAction::ReliabilityKaplanMeier },
    MenuEntry { action: MenuAction::ReliabilityLifeTest },
    MenuEntry { action: MenuAction::ReliabilityCoxAlt },
];

const ADVANCED_MENU: &[MenuEntry] = &[
    MenuEntry { action: MenuAction::MixedModels },
    MenuEntry { action: MenuAction::TimeSeriesDsp },
    MenuEntry { action: MenuAction::BayesianInference },
];

const TABLES_MENU: &[MenuEntry] = &[
    MenuEntry { action: MenuAction::FormulaColumn },
    MenuEntry { action: MenuAction::SummaryTable },
];

const GRAPH_MENU: &[MenuEntry] = &[
    MenuEntry { action: MenuAction::GraphBuilder },
];

const VIEW_MENU: &[MenuEntry] = &[
    MenuEntry { action: MenuAction::SwitchProfile },
    MenuEntry { action: MenuAction::ToggleHighContrast },
];

fn file_menu() -> &'static str {
    "File"
}

/// Render the top menu bar (File / DOE / Tables / Analyze / Graph / View) into `ui`.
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
                let label = format!("{}  {}", entry.action.label(), entry.action.shortcut_label());
                if ui.button(label).clicked() {
                    events.push(entry.action);
                    ui.close_menu();
                }
            }
        });

        ui.menu_button("DOE", |ui| {
            for entry in DOE_MENU {
                let label = entry.action.label();
                if ui.button(label).clicked() {
                    events.push(entry.action);
                    ui.close_menu();
                }
            }
        });

        ui.menu_button("Tables", |ui| {
            for entry in TABLES_MENU {
                let label = format!("{}  {}", entry.action.label(), entry.action.shortcut_label());
                if ui.button(label).clicked() {
                    events.push(entry.action);
                    ui.close_menu();
                }
            }
        });

        ui.menu_button("Analyze", |ui| {
            for entry in ANALYSE_MENU {
                let label = format!("{}  {}", entry.action.label(), entry.action.shortcut_label());
                if ui.button(label).clicked() {
                    events.push(entry.action);
                    ui.close_menu();
                }
            }
            ui.separator();
            ui.menu_button("Quality & Process", |ui| {
                for entry in QUALITY_MENU {
                    if ui.button(entry.action.label()).clicked() {
                        events.push(entry.action);
                        ui.close_menu();
                    }
                }
            });
            ui.menu_button("Reliability & Survival", |ui| {
                for entry in RELIABILITY_MENU {
                    if ui.button(entry.action.label()).clicked() {
                        events.push(entry.action);
                        ui.close_menu();
                    }
                }
            });
            ui.separator();
            ui.menu_button("Advanced", |ui| {
                for entry in ADVANCED_MENU {
                    if ui.button(entry.action.label()).clicked() {
                        events.push(entry.action);
                        ui.close_menu();
                    }
                }
            });
        });

        ui.menu_button("Graph", |ui| {
            for entry in GRAPH_MENU {
                let label = format!("{}  {}", entry.action.label(), entry.action.shortcut_label());
                if ui.button(label).clicked() {
                    events.push(entry.action);
                    ui.close_menu();
                }
            }
        });

        ui.menu_button("View", |ui| {
            for entry in VIEW_MENU {
                let label = format!("{}  {}", entry.action.label(), entry.action.shortcut_label());
                if ui.button(label).clicked() {
                    events.push(entry.action);
                    match entry.action {
                        MenuAction::SwitchProfile => config.cycle_profile(),
                        MenuAction::CycleTheme => config.cycle_theme(),
                        MenuAction::ToggleHighContrast => config.toggle_high_contrast(),
                        _ => {}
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
            let (k, m) = action.shortcut_key();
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
        _ => {}
    }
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
