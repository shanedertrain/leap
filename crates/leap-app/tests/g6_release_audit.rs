//! G6 Release Audit — non-waivable Stable 1.0+ invariants.
//!
//! (1) Zero prohibited telemetry/analytics/RPC crates in Cargo.lock, and the sole
//!     permitted HTTP client (`ureq`, used exclusively for opt-out GitHub Releases
//!     update checks) is strictly isolated to `leap-updater` (never depended on by
//!     core/data/stats/plot/app/cli directly).
//! (2) Root LICENSE exists and is GNU GPL v3.
//! (3) Every workspace (product) crate declares license.workspace = true or GPL-3.0-or-later.
//! (4) Headless render of LeapApp across all ThemeModes x WorkspaceProfiles x
//!     engineering tabs on a simulated 2x HiDPI viewport: zero panics, zero
//!     zoom/ppp drift, zero third-party trademark strings in rendered text.

use std::path::{Path, PathBuf};

use egui::Context;
use leap_app::workspace::{ThemeMode, WorkspaceProfile};
use leap_app::{EngineeringTab, LeapApp};

const PROHIBITED: &[&str] = &[
    "reqwest",
    "hyper",
    "curl",
    "surf",
    "isahc",
    "tonic",
    "sentry",
    "opentelemetry",
];

const TRADEMARKS: &[&str] = &[
    "jmp", "minitab", "origin", "jamovi", "jasp", "rstudio", "excel", "orange",
    "jsl", "sas", "spss", "statistica", "instat", "mstat", "design-expert",
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .unwrap()
}

fn load_demo() -> LeapApp {
    let mut app = LeapApp::new();
    app.load_demo_dataset().expect("demo dataset loads offline");
    app
}

// ── (1) Offline dependency graph ─────────────────────────────────────────

#[test]
fn g6_no_prohibited_network_or_telemetry_crates() {
    let lock = std::fs::read_to_string(repo_root().join("Cargo.lock")).unwrap();
    let mut names = Vec::new();
    for block in lock.split("[[package]]").skip(1) {
        if let Some(line) = block.lines().find(|l| l.trim_start().starts_with("name = ")) {
            let v = line.split('"').nth(1).unwrap_or("").to_string();
            names.push(v);
        }
    }
    assert!(!names.is_empty(), "Cargo.lock must contain packages");
    for banned in PROHIBITED {
        assert!(
            !names.iter().any(|n| n.eq_ignore_ascii_case(banned)),
            "prohibited crate {banned:?} found in Cargo.lock graph"
        );
    }

    // Verify `ureq` is strictly isolated to `leap-updater` (no core/data/stats/plot/app/cli crate
    // may depend on `ureq` directly).
    for block in lock.split("[[package]]").skip(1) {
        let pkg_name = block
            .lines()
            .find(|l| l.trim_start().starts_with("name = "))
            .and_then(|l| l.split('"').nth(1))
            .unwrap_or("");
        if pkg_name.starts_with("leap-") && pkg_name != "leap-updater" {
            assert!(
                !block.contains("\"ureq\""),
                "crate {pkg_name:?} must not depend on `ureq` directly; network access is isolated to `leap-updater`"
            );
        }
    }
}

// ── (2) GPL-3.0 LICENSE ──────────────────────────────────────────────────

#[test]
fn g6_root_license_is_gpl_v3() {
    let text = std::fs::read_to_string(repo_root().join("LICENSE")).unwrap();
    assert!(
        text.contains("GNU GENERAL PUBLIC LICENSE"),
        "LICENSE missing GNU GENERAL PUBLIC LICENSE banner"
    );
    assert!(
        text.contains("Version 3"),
        "LICENSE missing Version 3"
    );
}

// ── (3) Workspace crates declare GPL-3.0-or-later ────────────────────────

#[test]
fn g6_workspace_crates_declare_gpl_license() {
    let crates_dir = repo_root().join("crates");
    let mut checked = 0usize;
    for entry in std::fs::read_dir(&crates_dir).unwrap() {
        let dir = entry.unwrap().path();
        let manifest = dir.join("Cargo.toml");
        if !manifest.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&manifest).unwrap();
        let ok = text.contains("license.workspace = true")
            || text.contains("license = \"GPL-3.0-or-later\"")
            || text.contains("license.workspace=true");
        assert!(
            ok,
            "{} must use license.workspace = true or GPL-3.0-or-later",
            manifest.display()
        );
        checked += 1;
    }
    assert!(checked >= 6, "expected >= 6 product crates, found {checked}");
}

// ── (4) Headless render across themes x profiles x tabs (2x HiDPI) ───────

fn all_shapes_text(output: &egui::FullOutput) -> String {
    let mut text = String::new();
    for clipped in &output.shapes {
        text.push_str(&format!("{:?}", clipped.shape));
    }
    text
}

#[test]
fn g6_headless_render_all_themes_profiles_tabs_hidpi() {
    let profiles = [WorkspaceProfile::ClassicWorkbench, WorkspaceProfile::ModernDocked];
    let themes = [
        ThemeMode::System,
        ThemeMode::Light,
        ThemeMode::Dark,
        ThemeMode::HighContrast,
    ];
    let tabs = ["doe", "quality", "reliability"];

    for profile in profiles {
        for theme in themes {
            for tab in tabs {
                let mut app = load_demo();
                app.set_profile(profile);
                app.workspace_mut().set_theme(theme);
                app.open_engineering_tab(tab);
                assert_eq!(app.engineering_tab(), Some(EngineeringTab::parse(tab).unwrap()));

                let ctx = Context::default();
                let mut raw = egui::RawInput::default();
                raw.screen_rect = Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440.0, 900.0),
                ));
                raw.viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .native_pixels_per_point = Some(2.0);

                let mut zooms = Vec::new();
                let mut ppps = Vec::new();
                let mut output = None;
                for _ in 0..4 {
                    output = Some(ctx.run(raw.clone(), |ctx| app.render(ctx)));
                    zooms.push(ctx.zoom_factor());
                    ppps.push(ctx.pixels_per_point());
                }

                for (i, p) in ppps.iter().enumerate() {
                    assert!(
                        (*p - 2.0).abs() < 1e-4,
                        "profile={profile:?} theme={theme:?} tab={tab} frame {i}: ppp drifted to {p}"
                    );
                }
                for (i, z) in zooms.iter().enumerate() {
                    assert!(
                        (*z - 1.0).abs() < 1e-4,
                        "profile={profile:?} theme={theme:?} tab={tab} frame {i}: zoom drifted to {z}"
                    );
                }

                let output = output.unwrap();
                assert!(
                    !output.shapes.is_empty(),
                    "profile={profile:?} theme={theme:?} tab={tab} rendered nothing"
                );
                let text = all_shapes_text(&output).to_lowercase();
                for bad in TRADEMARKS {
                    assert!(
                        !text.contains(bad),
                        "profile={profile:?} theme={theme:?} tab={tab}: trademark {bad:?} in UI text"
                    );
                }
            }
        }
    }
}
