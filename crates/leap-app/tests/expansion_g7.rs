//! G7 Expansion integration tests: menu dispatch, panel rendering in both
//! Light and Dark themes, exact `leap-stats` parity for the delegated
//! computations, and ADR-0005 untrusted-plugin refusal (headless).

use leap_app::bayes_panel::{BayesPanel, BayesTab, ConjugateMethod};
use leap_app::plugin_panel::{demo_registry_root_with_tag, PluginPanel};
use leap_app::timeseries_panel::{
    acf, adf_test, butterworth_lowpass, compute_forecast, demo_signal, ljung_box, welch_psd,
    ForecastModel, WindowKind,
};
use leap_app::workspace::MenuAction;
use leap_app::{EngineeringTab, LeapApp};

fn approx(a: f64, b: f64, tol: f64, what: &str) {
    let scale = a.abs().max(b.abs()).max(1e-12);
    assert!(
        (a - b).abs() <= tol * scale,
        "{what}: panel={a} leap-stats={b} (tol={tol})"
    );
}

fn approx_vec(v1: &[f64], v2: &[f64], tol: f64, what: &str) {
    assert_eq!(v1.len(), v2.len(), "{what}: length mismatch {v1:?} vs {v2:?}");
    for (i, (a, b)) in v1.iter().zip(v2.iter()).enumerate() {
        approx(*a, *b, tol, &format!("{what}[{i}]"));
    }
}

fn frame(app: &mut LeapApp, ctx: &egui::Context, tick: f64) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1280.0, 900.0),
        )),
        time: Some(tick),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| app.render(ctx));
}

// ── menu dispatch ──────────────────────────────────────────────────

#[test]
fn menu_advanced_items_open_and_select_the_right_panel() {
    let mut app = LeapApp::new();

    app.dispatch_menu_action(MenuAction::MixedModels);
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Bayes));
    assert_eq!(app.bayes_panel().tab, BayesTab::Lmm);

    app.dispatch_menu_action(MenuAction::BayesianInference);
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Bayes));
    assert_eq!(app.bayes_panel().tab, BayesTab::Conjugate);

    app.dispatch_menu_action(MenuAction::TimeSeriesDsp);
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Timeseries));

    app.dispatch_menu_action(MenuAction::PluginsExtensions);
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Plugins));
}

#[test]
fn open_engineering_tab_parses_new_tab_names() {
    let mut app = LeapApp::new();
    app.open_engineering_tab("timeseries");
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Timeseries));
    app.open_engineering_tab("bayes");
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Bayes));
    app.open_engineering_tab("plugins");
    assert_eq!(app.engineering_tab(), Some(EngineeringTab::Plugins));
    // Plugins tab auto-mounts the untrusted demo registry so the panel is renderable.
    assert!(app.last_engineering_mount_error().is_none(), "mount error: {:?}", app.last_engineering_mount_error());
    assert!(!app.plugin_panel().plugins.is_empty());
    assert!(app.plugin_panel().plugins.iter().all(|p| !p.trust.is_trusted()));
    app.open_engineering_tab("none");
    assert_eq!(app.engineering_tab(), None);
}

// ── signed renders in Light & Dark ──────────────────────────────────

#[test]
fn all_three_panels_render_in_light_and_dark() {
    for (name, visuals) in [
        ("light", egui::Visuals::light()),
        ("dark", egui::Visuals::dark()),
    ] {
        let ctx = egui::Context::default();
        ctx.set_visuals(visuals);
        let mut app = LeapApp::new();
        let _ = app.load_demo_dataset();
        for tab in ["timeseries", "bayes", "plugins"] {
            app.open_engineering_tab(tab);
            frame(&mut app, &ctx, 0.0);
            frame(&mut app, &ctx, 0.1);
            frame(&mut app, &ctx, 0.2);
        }
        let _ = name;
    }
}

// ── time-series parity ──────────────────────────────────────────────

#[test]
fn timeseries_acf_and_adf_and_ljung_box_match_leap_stats() {
    let sig = demo_signal(12, 96);
    let panel_acf = acf(&sig, 20);
    let ref_acf = leap_stats::timeseries::acf(&sig, 20).unwrap();
    approx_vec(&panel_acf, &ref_acf, 1e-12, "acf");

    let (panel_tau, panel_reject) = adf_test(&sig);
    let ref_adf = leap_stats::timeseries::adf_test(&sig, leap_stats::timeseries::AdjModel::Constant).unwrap();
    approx(panel_tau, ref_adf.tau, 1e-10, "adf tau");
    assert_eq!(panel_reject, ref_adf.reject_unit_root_5pct, "adf 5% decision");

    let resid = vec![0.2, -0.1, 0.05, 0.3, -0.2, 0.1, -0.05, 0.15, -0.3, 0.25, 0.0, -0.1];
    let (panel_q, panel_df, panel_rej) = ljung_box(&resid, 6);
    let ref_lb = leap_stats::timeseries::ljung_box_test(&resid, 6).unwrap();
    approx(panel_q, ref_lb.q, 1e-12, "ljung-box Q");
    assert_eq!(panel_df, ref_lb.df, "ljung-box df");
    assert_eq!(panel_rej, ref_lb.p_value < 0.05, "ljung-box 5% decision");
}

#[test]
fn timeseries_holt_winters_matches_leap_stats() {
    let sig = demo_signal(12, 96);
    let panel = compute_forecast(&sig, ForecastModel::HoltWinters, 12, 10);
    let model = leap_stats::timeseries::HoltWintersModel::TripleAdditive;
    let ref_fit = leap_stats::timeseries::holt_winters(&sig, model, None, 12).unwrap();
    approx_vec(&panel.fitted, &ref_fit.fitted, 1e-10, "fitted values");
    let ref_forecast =
        leap_stats::timeseries::holt_winters_forecast(&ref_fit, model, 10, 12).unwrap();
    approx_vec(&panel.forecast, &ref_forecast, 1e-10, "forecast");
}

#[test]
fn timeseries_arima_matches_leap_stats() {
    let sig = demo_signal(12, 96);
    let panel = compute_forecast(&sig, ForecastModel::Arima11, 12, 8);
    let spec = leap_stats::arima::ArimaSpec::new(1, 1, 1).unwrap();
    let token = leap_core::CancelToken::new();
    let ref_fit = leap_stats::arima::fit_arima(&sig, &spec, &token).unwrap();
    let ref_points = leap_stats::arima::forecast(&ref_fit, 8, &token).unwrap();
    let ref_forecast: Vec<f64> = ref_points.iter().map(|p| p.mean).collect();
    approx_vec(&panel.forecast, &ref_forecast, 1e-8, "arima forecast mean");
    let ref_resid = ref_fit.residuals.clone();
    approx_vec(&panel.residuals, &ref_resid, 1e-10, "arima residuals");
}

#[test]
fn timeseries_welch_psd_matches_leap_stats() {
    let sig = demo_signal(12, 96);
    let panel_psd = welch_psd(&sig, 100.0, WindowKind::Hann, 32);
    let ref_psd = leap_stats::dsp_fft::welch_psd_db(&sig, 100.0, 32, 16, leap_stats::dsp_fft::Window::Hann);
    let ref_tuples: Vec<(f64, f64)> = ref_psd.iter().enumerate().map(|(k, &db)| (k as f64 * 100.0 / 32.0, db)).collect();
    assert_eq!(panel_psd.len(), ref_tuples.len());
    for (i, (p, r)) in panel_psd.iter().zip(ref_tuples.iter()).enumerate() {
        approx(p.0, r.0, 1e-12, &format!("welch freq[{i}]"));
        approx(p.1, r.1, 1e-10, &format!("welch dB[{i}]"));
    }
}

#[test]
fn timeseries_butterworth_matches_leap_stats_cascade() {
    let mut sig = Vec::new();
    for t in 0..128 {
        sig.push((2.0 * std::f64::consts::PI * 5.0 * t as f64 / 100.0).sin()
            + 0.5 * (2.0 * std::f64::consts::PI * 30.0 * t as f64 / 100.0).sin());
    }
    let panel = butterworth_lowpass(&sig, 100.0, 10.0, 2);
    let nyquist = 100.0 / 2.0;
    let cutoff = (10.0f64 / nyquist).clamp(1e-4f64, 0.999f64);
    let cas = leap_stats::dsp_filter::butterworth(
        2,
        &[cutoff],
        100.0,
        leap_stats::dsp_filter::FilterType::Lowpass,
    )
    .unwrap();
    let ref_out = cas.filtfilt(&sig);
    approx_vec(&panel, &ref_out, 1e-10, "butterworth filtfilt");
}

// ── bayes parity ────────────────────────────────────────────────────

#[test]
fn bayes_conjugate_matches_leap_stats_bayes_ab() {
    // Beta-Binomial (both arms)
    let panel = BayesPanel::new();
    let variants = [
        leap_stats::bayes_ab::BinomialVariant { successes: panel.k_a as u64, trials: panel.n_a as u64 },
        leap_stats::bayes_ab::BinomialVariant { successes: panel.k_b as u64, trials: panel.n_b as u64 },
    ];
    let ref_ab = leap_stats::bayes_ab::bayesian_ab_binomial(&variants, panel.alpha, panel.beta, 4000, 0xB5E5_C001).unwrap();
    let summary = panel.conjugate_summary().unwrap();
    approx(summary.mean_a, ref_ab.posterior_mean[0], 1e-12, "beta-binomial mean A");
    approx(summary.mean_b, ref_ab.posterior_mean[1], 1e-12, "beta-binomial mean B");
    approx(summary.p_b_beats_a, ref_ab.p_beats_control[1], 1e-12, "beta-binomial p(B beats A)");
    approx(summary.expected_loss_b, ref_ab.expected_loss[1], 1e-12, "beta-binomial expected loss B");
    let (lo, hi) = ref_ab.relative_uplift_hdi95[1];
    approx(summary.relative_uplift_hdi95.0, lo, 1e-12, "beta-binomial uplift HDI lo");
    approx(summary.relative_uplift_hdi95.1, hi, 1e-12, "beta-binomial uplift HDI hi");

    // Normal-Normal (with the panel's se convention)
    let mut panel = BayesPanel::new();
    panel.method = ConjugateMethod::NormalNormal;
    let se_a = panel.sigma_noise / (panel.n_norm_a.max(1) as f64).sqrt();
    let se_b = panel.sigma_noise / (panel.n_norm_b.max(1) as f64).sqrt();
    let variants = [
        leap_stats::bayes_ab::NormalVariant { mean: panel.mean_a, se: se_a },
        leap_stats::bayes_ab::NormalVariant { mean: panel.mean_b, se: se_b },
    ];
    let ref_ab = leap_stats::bayes_ab::bayesian_ab_normal(&variants, panel.prior_mean, panel.prior_sd, 4000, 0xB5E5_C002).unwrap();
    let summary = panel.conjugate_summary().unwrap();
    approx(summary.p_b_beats_a, ref_ab.p_beats_control[1], 1e-12, "normal p(B beats A)");
    approx(summary.relative_uplift, ref_ab.expected_relative_uplift[1], 1e-12, "normal expected uplift");
}

#[test]
fn bayes_lmm_matches_leap_stats_mixed() {
    // Reproduce the panel's exact demo inputs through its public fixture
    // helper, then run an independent `leap_stats::mixed::fit_mixed` here.
    // Comparing only against `panel.lmm_fit()` would be tautological, since
    // that method is the very delegated call the summary is built from.
    let panel_defaults = BayesPanel::new();
    let (y, x, groups) = leap_app::bayes_panel::demo_lmm_data(panel_defaults.n_groups);
    let spec = leap_stats::mixed::MixedSpec {
        y: &y,
        x: &x,
        groups: &groups,
        slopes: None,
        mode: leap_stats::mixed::EstimationMode::Reml,
    };
    let token = leap_core::CancelToken::new();
    let ref_fit = leap_stats::mixed::fit_mixed(&spec, &token).unwrap();

    let mut panel = BayesPanel::new();
    let s = panel.lmm_summary().unwrap();

    approx(s.sigma2_hat, ref_fit.sigma_e_sq, 1e-12, "residual variance sigma_e^2");
    approx(s.tau2_hat, ref_fit.sigma_u0_sq, 1e-12, "group variance sigma_u0^2");
    approx(s.icc, ref_fit.icc, 1e-12, "ICC");

    assert_eq!(
        s.fixed_effects.len(),
        ref_fit.beta_rows.len(),
        "fixed-effect row count"
    );
    for (i, (row, ref_row)) in s.fixed_effects.iter().zip(ref_fit.beta_rows.iter()).enumerate() {
        approx(row.estimate, ref_row.estimate, 1e-12, &format!("beta[{i}] estimate"));
        approx(row.std_error, ref_row.std_error, 1e-12, &format!("beta[{i}] SE"));
        approx(row.t_stat, ref_row.t_stat, 1e-12, &format!("beta[{i}] t"));
        approx(row.p_value, ref_row.p_value, 1e-10, &format!("beta[{i}] p"));
    }

    assert_eq!(
        s.blup_intervals.len(),
        ref_fit.blup_intercept.len(),
        "BLUP count"
    );
    for (i, (name, est)) in s.blup_intervals.iter().enumerate() {
        assert_eq!(name, &format!("Group {:02}", i + 1), "BLUP label {i}");
        approx(*est, ref_fit.blup_intercept[i], 1e-12, &format!("BLUP[{i}]"));
    }

    // A degenerate reference fit would make parity meaningless.
    assert!(ref_fit.sigma_e_sq > 0.0 && ref_fit.sigma_u0_sq > 0.0);
    assert!(ref_fit.icc > 0.0 && ref_fit.icc < 1.0);
    assert!(ref_fit.n_groups == panel_defaults.n_groups);
}

#[test]
fn bayes_mcmc_matches_leap_stats_fit_ols() {
    let mut panel = BayesPanel::new();
    let fit = panel.mcmc_fit().unwrap();
    // Re-run the exact call the panel makes, on the identical deterministic
    // demo data, and compare every statistic.
    let (x, y) = leap_app::bayes_panel::demo_mcmc_data(panel.mcmc_seed);
    let data = leap_stats::bayes_mcmc::RegressionData::new(x, y).unwrap();
    let config = leap_stats::bayes_mcmc::HmcConfig {
        chains: panel.mcmc_chains.max(2),
        warmup: 400,
        draws: panel.mcmc_draws.max(10),
        seed: panel.mcmc_seed,
        ..Default::default()
    };
    let ref_fit = leap_stats::bayes_mcmc::fit_ols(&data, &config).unwrap();
    assert_eq!(fit.param_names, ref_fit.param_names);
    approx_vec(&fit.mean, &ref_fit.mean, 1e-12, "mcmc mean");
    approx_vec(&fit.sd, &ref_fit.sd, 1e-12, "mcmc sd");
    for (a, b) in fit.hdi95.iter().zip(ref_fit.hdi95.iter()) {
        approx(a.0, b.0, 1e-12, "mcmc hdi95 lo");
        approx(a.1, b.1, 1e-12, "mcmc hdi95 hi");
    }
    approx_vec(&fit.rhat, &ref_fit.rhat, 1e-12, "mcmc rhat");
    approx(fit.lppd, ref_fit.lppd, 1e-12, "mcmc lppd");
    assert_eq!(fit.param_names.len(), ref_fit.param_names.len());
}

// ── plugins: ADR-0005 untrusted refusal (headless) ──────────────────

#[test]
fn plugin_panel_refuses_untrusted_run_headlessly() {
    let mut panel = PluginPanel::new();
    let demo = demo_registry_root_with_tag("expansion-refusal");
    panel.refresh_registry(&demo).unwrap();
    assert!(!panel.plugins.is_empty());
    assert!(panel.plugins.iter().all(|p| !p.trust.is_trusted()));

    let ran = panel.try_run_selected();
    assert!(!ran, "untrusted plugin run must be refused");
    let outcome = panel.last_run.clone().expect("outcome");
    let err = outcome.error.clone().unwrap();
    assert!(err.contains("untrusted"), "refusal reason must mention untrusted: {err}");
    // The plugin subprocess must not have been spawned: no latency from an
    // actual run (the refusal is immediate).
    assert!(outcome.duration_ms < 500, "refusal must be immediate, took {} ms", outcome.duration_ms);
}

#[test]
fn plugin_panel_untrusted_is_not_silently_trusted_by_any_menu_or_mount_path() {
    let mut app = LeapApp::new();
    app.dispatch_menu_action(MenuAction::PluginsExtensions);
    let plugins = app.plugin_panel();
    assert!(!plugins.plugins.is_empty());
    assert!(plugins.plugins.iter().all(|p| !p.trust.is_trusted()));
}
