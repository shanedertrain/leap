//! Bayesian & Mixed Models panel (GPL-3.0-or-later).
//!
//! Clean-room panel (ADR-0006). Every statistical computation - conjugate
//! Beta-Binomial / Normal-Normal A/B comparison (multi-arm, Monte Carlo),
//! multi-chain HMC posterior inference, and the LMM fit - is delegated to
//! the shared `leap-stats` engine for exact CLI/GUI parity. The panel only
//! holds deterministic demo inputs and renders the results.
//!
//! Tabs:
//! 1. Conjugate / A-B: Beta-Binomial and Normal-Normal models with live
//!    posterior decision summaries (P(B beats A), expected loss, relative
//!    uplift with 95% HDI, per-arm posterior mean/sd).
//! 2. MCMC: chains/draws/seed controls, a per-parameter posterior summary
//!    table (mean, sd, HDI, split-Rhat, ESS) computed by `leap-stats` HMC.
//! 3. Mixed Models (LMM): REML/ML toggle, fixed-effects table, variance
//!    components + ICC gauge, BLUP random-intercept list.
//!
//! Font-safe ASCII glyphs only. Theme-aware through egui (dark_mode). Renders
//! through egui and is exercised headlessly via `egui::Context::run` tests.

use egui::{Color32, RichText, Ui};
use egui_plot::{Bar, BarChart, Line, Plot, Points};
use leap_stats::bayes_ab::{bayesian_ab_binomial, bayesian_ab_normal, BinomialVariant, NormalVariant};
use leap_stats::bayes_mcmc::{fit_ols, HmcConfig};
use leap_stats::mixed::{fit_mixed, EstimationMode, MixedSpec};

// -- types ----------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BayesTab {
    Conjugate,
    Mcmc,
    Lmm,
}

impl BayesTab {
    pub const ALL: [BayesTab; 3] = [BayesTab::Conjugate, BayesTab::Mcmc, BayesTab::Lmm];

    pub fn label(self) -> &'static str {
        match self {
            BayesTab::Conjugate => "Conjugate / A-B",
            BayesTab::Mcmc => "MCMC",
            BayesTab::Lmm => "Mixed Models (LMM)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConjugateMethod {
    BetaBinomial,
    NormalNormal,
}

impl ConjugateMethod {
    pub const ALL: [ConjugateMethod; 2] = [
        ConjugateMethod::BetaBinomial,
        ConjugateMethod::NormalNormal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ConjugateMethod::BetaBinomial => "Beta-Binomial",
            ConjugateMethod::NormalNormal => "Normal-Normal",
        }
    }
}

// -- deterministic demo data (data only; no math here) --------------------

/// Deterministic uniform/normal generator for demo fixtures (NOT used for any
/// statistical computation).
struct DemoRng(u64);

impl DemoRng {
    fn new(seed: u64) -> Self {
        DemoRng(seed.max(1))
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn next_f64(&mut self) -> f64 {
        loop {
            let v = (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64;
            if v > 0.0 && v < 1.0 {
                return v;
            }
        }
    }
    fn next_normal(&mut self) -> f64 {
        let u1 = self.next_f64();
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

/// Deterministic synthetic regression data for the MCMC preview. The model
/// fit is performed by `leap_stats`; this only fabricates the demo inputs.
/// Exposed for integration tests to verify exact parity with `fit_ols`.
pub fn demo_mcmc_data(seed: u64) -> (Vec<Vec<f64>>, Vec<f64>) {
    let mut rng = DemoRng::new(seed ^ 0x51A7_E11D_0001);
    let mut x = Vec::new();
    let mut y = Vec::new();
    for _ in 0..120 {
        let x1 = rng.next_f64() * 2.0 - 1.0;
        let x2 = rng.next_f64() * 2.0 - 1.0;
        let mu = 1.5 + 0.8 * x1 - 0.6 * x2;
        y.push(mu + 0.4 * rng.next_normal());
        x.push(vec![1.0, x1, x2]);
    }
    (x, y)
}

/// Deterministic synthetic LMM data for the Mixed Models preview. This only
/// fabricates inputs; `leap_stats` performs the fit. Exposed for integration
/// tests to verify exact parity with `fit_mixed`.
pub fn demo_lmm_data(n_groups: usize) -> (Vec<f64>, Vec<Vec<f64>>, Vec<usize>) {
    let m = 6;
    let mut rng = DemoRng::new(0x0F2B_55A1_0003);
    let mut y = Vec::new();
    let mut x = Vec::new();
    let mut groups = Vec::new();
    for g in 0..n_groups {
        let u_g = 0.9 * (g as f64 * 1.37 + 0.7).sin();
        for _ in 0..m {
            let x1 = rng.next_f64() * 2.0 - 1.0;
            let x2 = rng.next_f64() * 2.0 - 1.0;
            let mu = 10.0 + 1.8 * x1 + 0.9 * x2 + u_g;
            y.push(mu + 1.4 * rng.next_normal());
            x.push(vec![1.0, x1, x2]);
            groups.push(g);
        }
    }
    (y, x, groups)
}

// -- result types ------------------------------

/// Posterior decision summary for the effect between arms A (control) and B.
/// Every number comes from `leap-stats` (`bayes_ab`).
#[derive(Debug, Clone)]
pub struct ConjugateSummary {
    pub method: ConjugateMethod,
    /// Posterior mean of arm A / arm B.
    pub mean_a: f64,
    pub mean_b: f64,
    /// Posterior sd of arm A / arm B.
    pub sd_a: f64,
    pub sd_b: f64,
    /// P(A is the best arm).
    pub p_best_a: f64,
    /// P(B is the best arm).
    pub p_best_b: f64,
    /// P(B beats control A).
    pub p_b_beats_a: f64,
    /// Expected loss of choosing B: E[max_k theta_k - theta_B].
    pub expected_loss_b: f64,
    /// Expected relative uplift of B over A: E[(theta_B - theta_A)/|theta_A|].
    pub relative_uplift: f64,
    /// 95% HDI of the relative uplift.
    pub relative_uplift_hdi95: (f64, f64),
}

/// Fixed-effect row in the LMM table (name comes from the panel-side layout).
#[derive(Debug, Clone)]
pub struct LmmFixedEffect {
    pub name: String,
    pub estimate: f64,
    pub std_error: f64,
    pub t_stat: f64,
    pub p_value: f64,
}

/// LMM decision summary (all numbers from `leap-stats` `mixed`).
#[derive(Debug, Clone)]
pub struct LmmSummary {
    pub method: &'static str,
    pub sigma2_hat: f64,
    pub tau2_hat: f64,
    pub icc: f64,
    pub fixed_effects: Vec<LmmFixedEffect>,
    pub blup_intervals: Vec<(String, f64)>, // name, BLUP intercept
}

// -- panel state --------------------

/// Posterior MCMC fit (owned, from `leap_stats::bayes_mcmc::fit_ols`).
pub type McmcFitResult = leap_stats::bayes_mcmc::FitResult;

#[derive(Debug, Clone)]
pub struct BayesPanel {
    pub tab: BayesTab,
    // Conjugate / A-B
    pub method: ConjugateMethod,
    pub alpha: f64,
    pub beta: f64,
    pub n_a: u32,
    pub k_a: u32,
    pub n_b: u32,
    pub k_b: u32,
    pub mean_a: f64,
    pub mean_b: f64,
    pub n_norm_a: u32,
    pub n_norm_b: u32,
    pub sigma_noise: f64,
    pub prior_mean: f64,
    pub prior_sd: f64,
    // MCMC
    pub mcmc_chains: usize,
    pub mcmc_draws: usize,
    pub mcmc_seed: u64,
    // LMM
    pub reml: bool,
    pub n_groups: usize,
    /// Active table binding for the MCMC OLS fit: (y_name, x_name, y, x).
    /// `None` means the deterministic demo data is used.
    pub table_xy: Option<(String, String, Vec<f64>, Vec<f64>)>,
    /// Memoized MCMC fit keyed on (chains, draws, seed, data hash).
    mcmc_cache: Option<(usize, usize, u64, u64, McmcFitResult)>,
    /// Memoized LMM summary keyed on (reml, n_groups).
    lmm_cache: Option<(bool, usize, LmmSummary)>,
}

impl Default for BayesPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl BayesPanel {
    pub fn new() -> Self {
        BayesPanel {
            tab: BayesTab::Conjugate,
            method: ConjugateMethod::BetaBinomial,
            alpha: 2.0,
            beta: 2.0,
            n_a: 200,
            k_a: 60,
            n_b: 200,
            k_b: 90,
            mean_a: 8.0,
            mean_b: 9.5,
            n_norm_a: 40,
            n_norm_b: 40,
            sigma_noise: 2.0,
            prior_mean: 9.0,
            prior_sd: 3.0,
            mcmc_chains: 4,
            mcmc_draws: 800,
            mcmc_seed: 7,
            reml: true,
            n_groups: 8,
            table_xy: None,
            mcmc_cache: None,
            lmm_cache: None,
        }
    }

    /// Multi-arm Bayesian A/B comparison via leap-stats. Returns None when the
    /// inputs are invalid (caller shows the weak note).
    pub fn conjugate_summary(&self) -> Option<ConjugateSummary> {
        match self.method {
            ConjugateMethod::BetaBinomial => {
                let variants = [
                    BinomialVariant { successes: self.k_a as u64, trials: self.n_a as u64 },
                    BinomialVariant { successes: self.k_b as u64, trials: self.n_b as u64 },
                ];
                let ab = bayesian_ab_binomial(&variants, self.alpha, self.beta, 4000, 0xB5E5_C001).ok()?;
                Some(self.summary_from_ab(ab))
            }
            ConjugateMethod::NormalNormal => {
                let se_a = self.sigma_noise / (self.n_norm_a.max(1) as f64).sqrt();
                let se_b = self.sigma_noise / (self.n_norm_b.max(1) as f64).sqrt();
                let variants = [
                    NormalVariant { mean: self.mean_a, se: se_a },
                    NormalVariant { mean: self.mean_b, se: se_b },
                ];
                let ab = bayesian_ab_normal(&variants, self.prior_mean, self.prior_sd, 4000, 0xB5E5_C002).ok()?;
                Some(self.summary_from_ab(ab))
            }
        }
    }

    fn summary_from_ab(&self, ab: leap_stats::bayes_ab::AbResult) -> ConjugateSummary {
        ConjugateSummary {
            method: self.method,
            mean_a: ab.posterior_mean.first().copied().unwrap_or(f64::NAN),
            mean_b: ab.posterior_mean.get(1).copied().unwrap_or(f64::NAN),
            sd_a: ab.posterior_sd.first().copied().unwrap_or(f64::NAN),
            sd_b: ab.posterior_sd.get(1).copied().unwrap_or(f64::NAN),
            p_best_a: ab.p_best.first().copied().unwrap_or(f64::NAN),
            p_best_b: ab.p_best.get(1).copied().unwrap_or(f64::NAN),
            p_b_beats_a: ab.p_beats_control.get(1).copied().unwrap_or(f64::NAN),
            expected_loss_b: ab.expected_loss.get(1).copied().unwrap_or(f64::NAN),
            relative_uplift: ab.expected_relative_uplift.get(1).copied().unwrap_or(f64::NAN),
            relative_uplift_hdi95: ab.relative_uplift_hdi95.get(1).copied().unwrap_or((f64::NAN, f64::NAN)),
        }
    }

    /// Multi-chain HMC posterior fit (via `leap-stats`) on the bound table
    /// data when present, otherwise on the deterministic demo regression data.
    pub fn mcmc_fit(&mut self) -> Option<McmcFitResult> {
        let data_hash = self
            .table_xy
            .as_ref()
            .map(|(_, _, y, x)| {
                let mut h = 0x243F_6A88_85A3_08D3u64;
                for v in y.iter().chain(x.iter()) {
                    h = h.wrapping_mul(0x100_0000_01b3).wrapping_add(v.to_bits());
                }
                h
            })
            .unwrap_or(0);
        let key = (self.mcmc_chains, self.mcmc_draws, self.mcmc_seed, data_hash);
        if let Some((c, d, s, h, fit)) = &self.mcmc_cache {
            if (*c, *d, *s, *h) == key {
                return Some(fit.clone());
            }
        }
        let (x, y) = match &self.table_xy {
            Some((_, _, ys, xs)) => {
                let x: Vec<Vec<f64>> = xs.iter().map(|&v| vec![1.0, v]).collect();
                (x, ys.clone())
            }
            None => demo_mcmc_data(self.mcmc_seed),
        };
        let data = leap_stats::bayes_mcmc::RegressionData::new(x, y).ok()?;
        let config = HmcConfig {
            chains: self.mcmc_chains.max(2),
            warmup: 400,
            draws: self.mcmc_draws.max(10),
            seed: self.mcmc_seed,
            ..Default::default()
        };
        let fit = fit_ols(&data, &config).ok()?;
        self.mcmc_cache = Some((key.0, key.1, key.2, key.3, fit.clone()));
        Some(fit)
    }

    /// Load active table columns into the MCMC OLS / Normal comparison inputs.
    ///
    /// `y` (response) and `x` (covariate) must be the same length, >= 8, and
    /// contain only finite values; otherwise `false` is returned and the panel
    /// is left unchanged. The fitted covariate becomes the single x
    /// covariate of the regression; the Normal comparison arms are derived by
    /// splitting on the median of `x` (lower/upper half), setting `mean_a`,
    /// `n_norm_a`, `mean_b`, `n_norm_b` and a pooled `sigma_noise`.
    pub fn load_table_xy(&mut self, y_name: &str, y: &[f64], x_name: &str, x: &[f64]) -> bool {
        if y.len() != x.len() || y.len() < 8 {
            return false;
        }
        let mut pairs: Vec<(f64, f64)> = Vec::with_capacity(y.len());
        for (&yi, &xi) in y.iter().zip(x.iter()) {
            if !yi.is_finite() || !xi.is_finite() {
                return false;
            }
            pairs.push((yi, xi));
        }
        let mut xs: Vec<f64> = pairs.iter().map(|p| p.1).collect();
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let med_x = xs[xs.len() / 2];
        let (mut lo_y, mut hi_y): (Vec<f64>, Vec<f64>) = (Vec::new(), Vec::new());
        for (yi, xi) in &pairs {
            if *xi < med_x {
                lo_y.push(*yi);
            } else {
                hi_y.push(*yi);
            }
        }
        if lo_y.is_empty() || hi_y.is_empty() {
            let mid = pairs.len() / 2;
            lo_y = pairs[..mid].iter().map(|p| p.0).collect();
            hi_y = pairs[mid..].iter().map(|p| p.0).collect();
        }
        let mean = |v: &Vec<f64>| v.iter().sum::<f64>() / v.len() as f64;
        let pooled_var = {
            let all_mean = mean(&pairs.iter().map(|p| p.0).collect::<Vec<f64>>());
            pairs.iter().map(|p| (p.0 - all_mean) * (p.0 - all_mean)).sum::<f64>() / pairs.len().max(1) as f64
        };
        self.n_norm_a = lo_y.len() as u32;
        self.mean_a = mean(&lo_y);
        self.n_norm_b = hi_y.len() as u32;
        self.mean_b = mean(&hi_y);
        self.sigma_noise = pooled_var.sqrt().max(1e-3);
        let ys: Vec<f64> = pairs.iter().map(|p| p.0).collect();
        let xs: Vec<f64> = pairs.iter().map(|p| p.1).collect();
        self.table_xy = Some((y_name.to_string(), x_name.to_string(), ys, xs));
        true
    }

    /// LMM fit (via `leap-stats`) on deterministic demo group data.
    pub fn lmm_fit(&self) -> Option<leap_stats::mixed::MixedResult> {
        let (y, x, groups) = demo_lmm_data(self.n_groups);
        let spec = MixedSpec {
            y: &y,
            x: &x,
            groups: &groups,
            slopes: None,
            mode: if self.reml { EstimationMode::Reml } else { EstimationMode::Ml },
        };
        let token = leap_core::CancelToken::new();
        fit_mixed(&spec, &token).ok()
    }

    /// LMM decision summary (all numbers from `leap-stats`).
    pub fn lmm_summary(&mut self) -> Option<LmmSummary> {
        let key = (self.reml, self.n_groups);
        if let Some((mode, groups, s)) = &self.lmm_cache {
            if (*mode, *groups) == key {
                return Some(s.clone());
            }
        }
        let Some(fit) = self.lmm_fit() else {
            return None;
        };
        let names = ["Intercept", "x1", "x2"];
        let fixed_effects = fit
            .beta_rows
            .iter()
            .enumerate()
            .map(|(i, row)| LmmFixedEffect {
                name: names.get(i).map(|s| s.to_string()).unwrap_or_else(|| format!("beta_{i}")),
                estimate: row.estimate,
                std_error: row.std_error,
                t_stat: row.t_stat,
                p_value: row.p_value,
            })
            .collect();
        let blup_intervals = fit
            .blup_intercept
            .iter()
            .enumerate()
            .map(|(g, &b)| (format!("Group {:02}", g + 1), b))
            .collect();
        let summary = LmmSummary {
            method: if self.reml { "REML" } else { "ML" },
            sigma2_hat: fit.sigma_e_sq,
            tau2_hat: fit.sigma_u0_sq,
            icc: fit.icc,
            fixed_effects,
            blup_intervals,
        };
        self.lmm_cache = Some((key.0, key.1, summary.clone()));
        Some(summary)
    }
}

// -- rendering --------------------

fn theme_accent(ui: &Ui) -> Color32 {
    if ui.style().visuals.dark_mode {
        Color32::from_rgb(0x7f, 0xc4, 0xf0)
    } else {
        Color32::from_rgb(0x22, 0x55, 0x99)
    }
}

fn theme_muted() -> Color32 {
    Color32::from_rgb(0x8a, 0x91, 0x9f)
}

/// Compact "Data Source" bar above [`show`]. The bar selects between the demo
/// preset and active Data Table columns; choosing "Demo Preset" resets the
/// panel to its demo defaults. When the table is active, `Y` and `X` combos
/// pick the active columns (bound via [`BayesPanel::load_table_xy`]).
pub fn show_with_table(
    ui: &mut Ui,
    panel: &mut BayesPanel,
    numeric_cols: &[(String, Vec<f64>)],
) {
    let demo_label = "Demo Preset".to_string();
    let demo_active = panel.table_xy.is_none();
    let current_label = match &panel.table_xy {
        Some((y_name, x_name, _, _)) => format!("Active Table ({y_name} ~ {x_name})"),
        None => demo_label.clone(),
    };
    let mut picked_demo: Option<bool> = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Data Source:").strong().small());
        let demo_active_clone = demo_active;
        let demo_label_clone = demo_label.clone();
        egui::ComboBox::from_id_salt("bayes_source_bar")
            .selected_text(current_label)
            .show_ui(ui, |ui| {
                if ui.selectable_label(demo_active_clone, &demo_label_clone).clicked() {
                    picked_demo = Some(true);
                }
                if ui.selectable_label(!demo_active_clone, "Active Table").clicked() {
                    picked_demo = Some(false);
                }
            });
    });

    let current_y = panel
        .table_xy
        .as_ref()
        .map(|(y, _, _, _)| y.clone())
        .unwrap_or_else(|| numeric_cols.first().map(|(n, _)| n.clone()).unwrap_or_default());
    let current_x = panel
        .table_xy
        .as_ref()
        .map(|(_, x, _, _)| x.clone())
        .unwrap_or_else(|| {
            numeric_cols
                .get(1)
                .map(|(n, _)| n.clone())
                .or_else(|| numeric_cols.first().map(|(n, _)| n.clone()))
                .unwrap_or_default()
        });

    let picked_y = pick_column_combo(ui, "bayes_source_y", "Y:", numeric_cols, &current_y);
    let picked_x = pick_column_combo(ui, "bayes_source_x", "X:", numeric_cols, &current_x);

    if picked_demo == Some(true) {
        *panel = BayesPanel::new();
    } else {
        let default_y = numeric_cols.first().map(|(n, _)| n.clone()).unwrap_or_default();
        let default_x = numeric_cols
            .get(1)
            .map(|(n, _)| n.clone())
            .or_else(|| numeric_cols.first().map(|(n, _)| n.clone()))
            .unwrap_or_else(|| default_y.clone());
        let should_load = picked_y.is_some()
            || picked_x.is_some()
            || (picked_demo == Some(false) && panel.table_xy.is_none());
        let y_name = picked_y
            .or_else(|| panel.table_xy.as_ref().map(|(y, _, _, _)| y.clone()))
            .unwrap_or(default_y);
        let x_name = picked_x
            .or_else(|| panel.table_xy.as_ref().map(|(_, x, _, _)| x.clone()))
            .unwrap_or(default_x);
        if should_load && !y_name.is_empty() && !x_name.is_empty() {
            if let Some((_, y_values)) = numeric_cols.iter().find(|(n, _)| n == &y_name) {
                if let Some((_, x_values)) = numeric_cols.iter().find(|(n, _)| n == &x_name) {
                    panel.load_table_xy(&y_name, y_values, &x_name, x_values);
                }
            }
        }
    }
    show(ui, panel);
}

fn pick_column_combo(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    numeric_cols: &[(String, Vec<f64>)],
    current: &str,
) -> Option<String> {
    let mut picked: Option<String> = None;
    ui.horizontal(|ui| {
        ui.label(label);
        let current_label = current.to_string();
        egui::ComboBox::from_id_salt(salt)
            .selected_text(current_label.clone())
            .show_ui(ui, |ui| {
                for (name, _) in numeric_cols {
                    if ui.selectable_label(current_label == *name, name).clicked() {
                        picked = Some(name.clone());
                    }
                }
            });
    });
    picked
}

/// Show the Bayesian & Mixed Models panel.
pub fn show(ui: &mut Ui, state: &mut BayesPanel) {
    ui.horizontal(|ui| {
        for tab in BayesTab::ALL {
            let selected = state.tab == tab;
            if ui.selectable_label(selected, tab.label()).clicked() {
                state.tab = tab;
            }
        }
    });
    ui.separator();

    match state.tab {
        BayesTab::Conjugate => show_conjugate(ui, state),
        BayesTab::Mcmc => show_mcmc(ui, state),
        BayesTab::Lmm => show_lmm(ui, state),
    }
}

fn show_conjugate(ui: &mut Ui, state: &mut BayesPanel) {
    let summary = state.conjugate_summary();

    ui.horizontal(|ui| {
        ui.label("Model:");
        egui::ComboBox::from_id_salt("bayes_method_combo")
            .selected_text(state.method.label())
            .show_ui(ui, |ui| {
                for m in ConjugateMethod::ALL {
                    ui.selectable_value(&mut state.method, m, m.label());
                }
            });
    });

    match state.method {
        ConjugateMethod::BetaBinomial => show_conjugate_beta(ui, state),
        ConjugateMethod::NormalNormal => show_conjugate_normal(ui, state),
    }

    ui.separator();

    let Some(summary) = summary else {
        ui.weak("Invalid A/B inputs; check the sliders.");
        return;
    };

    // Posterior decision summary (every number from leap-stats bayes_ab).
    egui::Grid::new("bayes_ab_table").show(ui, |ui| {
        ui.label("Quantity");
        ui.label("Arm A");
        ui.label("Arm B");
        ui.end_row();
        ui.label("Posterior mean");
        ui.label(format!("{:.4}", summary.mean_a));
        ui.label(format!("{:.4}", summary.mean_b));
        ui.end_row();
        ui.label("Posterior sd");
        ui.label(format!("{:.4}", summary.sd_a));
        ui.label(format!("{:.4}", summary.sd_b));
        ui.end_row();
        ui.label("P(best arm)");
        ui.label(format!("{:.1}%", summary.p_best_a * 100.0));
        ui.label(format!("{:.1}%", summary.p_best_b * 100.0));
        ui.end_row();
    });

    ui.separator();

    ui.horizontal(|ui| {
        ui.label(RichText::new("P(B beats A):").strong());
        ui.label(format!("{:.1}%", summary.p_b_beats_a * 100.0));
    });
    let pct = summary.p_b_beats_a.clamp(0.0, 1.0) as f32;
    ui.add(egui::ProgressBar::new(pct).desired_width(240.0).text(format!("{:.1}%", summary.p_b_beats_a * 100.0)));

    ui.horizontal(|ui| {
        ui.label(format!("Expected loss of shipping B: {:.4}", summary.expected_loss_b));
    });
    ui.horizontal(|ui| {
        ui.label(format!("Expected relative uplift: {:.2}%", summary.relative_uplift * 100.0));
        ui.separator();
        ui.label(format!(
            "HDI95: [{:.2}%, {:.2}%]",
            summary.relative_uplift_hdi95.0 * 100.0,
            summary.relative_uplift_hdi95.1 * 100.0
        ));
    });
    ui.weak("Multi-arm Bayesian A/B (control = A) computed by leap-stats; deterministic MC draws.");

    // Responsive posterior density plot for Arm A vs Arm B.
    let sd_a = summary.sd_a.max(1e-6);
    let sd_b = summary.sd_b.max(1e-6);
    let mut lo = (summary.mean_a - 4.0 * sd_a).min(summary.mean_b - 4.0 * sd_b);
    let mut hi = (summary.mean_a + 4.0 * sd_a).max(summary.mean_b + 4.0 * sd_b);
    if state.method == ConjugateMethod::BetaBinomial {
        lo = lo.clamp(0.0, 1.0);
        hi = hi.clamp(0.0, 1.0);
    }
    let pdf = |x: f64, mu: f64, sd: f64| -> f64 {
        let z = (x - mu) / sd;
        (-0.5 * z * z).exp() / (sd * (2.0 * std::f64::consts::PI).sqrt())
    };
    let n = 80usize;
    let pts_a: Vec<[f64; 2]> = (0..=n)
        .map(|i| {
            let x = lo + (hi - lo) * (i as f64 / n as f64);
            [x, pdf(x, summary.mean_a, sd_a)]
        })
        .collect();
    let pts_b: Vec<[f64; 2]> = (0..=n)
        .map(|i| {
            let x = lo + (hi - lo) * (i as f64 / n as f64);
            [x, pdf(x, summary.mean_b, sd_b)]
        })
        .collect();
    let plot_h = (ui.available_height() * 0.55).clamp(180.0, 560.0);
    Plot::new("bayes_conjugate_plot")
        .height(plot_h)
        .legend(egui_plot::Legend::default())
        .show(ui, |plot_ui| {
            plot_ui.line(Line::new(pts_a).name("Arm A").color(Color32::from_rgb(0x4a, 0x7b, 0xbb)).width(2.0_f32));
            plot_ui.line(Line::new(pts_b).name("Arm B").color(Color32::from_rgb(0xe3, 0x6b, 0x2c)).width(2.0_f32));
        });
}

fn show_conjugate_beta(ui: &mut Ui, state: &mut BayesPanel) {
    ui.horizontal(|ui| {
        ui.label("Prior:");
        ui.horizontal(|ui| {
            ui.label("alpha");
            ui.add(egui::Slider::new(&mut state.alpha, 0.5..=20.0).step_by(0.5));
        });
        ui.horizontal(|ui| {
            ui.label("beta");
            ui.add(egui::Slider::new(&mut state.beta, 0.5..=20.0).step_by(0.5));
        });
    });
    ui.horizontal(|ui| {
        ui.label("A:");
        ui.label("n");
        ui.add(egui::Slider::new(&mut state.n_a, 10..=500).step_by(10.0));
        ui.label("k");
        ui.add(egui::Slider::new(&mut state.k_a, 0..=state.n_a).step_by(1.0));
        ui.label("B:");
        ui.label("n");
        ui.add(egui::Slider::new(&mut state.n_b, 10..=500).step_by(10.0));
        ui.label("k");
        ui.add(egui::Slider::new(&mut state.k_b, 0..=state.n_b).step_by(1.0));
    });
    if state.k_a > state.n_a {
        state.k_a = state.n_a;
    }
    if state.k_b > state.n_b {
        state.k_b = state.n_b;
    }
    ui.weak("Binomial arms; prior Beta(alpha, beta).");
}

fn show_conjugate_normal(ui: &mut Ui, state: &mut BayesPanel) {
    ui.horizontal(|ui| {
        ui.label("A:");
        ui.label("mean");
        ui.add(egui::Slider::new(&mut state.mean_a, 0.0..=20.0).step_by(0.1));
        ui.label("n");
        ui.add(egui::Slider::new(&mut state.n_norm_a, 5..=200).step_by(1.0));
        ui.label("B:");
        ui.label("mean");
        ui.add(egui::Slider::new(&mut state.mean_b, 0.0..=20.0).step_by(0.1));
        ui.label("n");
        ui.add(egui::Slider::new(&mut state.n_norm_b, 5..=200).step_by(1.0));
    });
    ui.horizontal(|ui| {
        ui.label("sigma");
        ui.add(egui::Slider::new(&mut state.sigma_noise, 0.5..=6.0).step_by(0.1));
        ui.label("prior mean");
        ui.add(egui::Slider::new(&mut state.prior_mean, 0.0..=20.0).step_by(0.1));
        ui.label("prior sd");
        ui.add(egui::Slider::new(&mut state.prior_sd, 0.5..=10.0).step_by(0.1));
    });
    ui.weak("Normal arms (known sigma); prior Normal(prior_mean, prior_sd).");
}

fn show_mcmc(ui: &mut Ui, state: &mut BayesPanel) {
    ui.horizontal(|ui| {
        ui.label("Chains");
        ui.add(egui::Slider::new(&mut state.mcmc_chains, 2..=8).step_by(1.0));
        ui.label("Draws");
        ui.add(egui::Slider::new(&mut state.mcmc_draws, 100..=2000).step_by(50.0));
        ui.label("Seed");
        ui.add(egui::DragValue::new(&mut state.mcmc_seed));
    });

    let accent = theme_accent(ui);
    let muted = theme_muted();

    let Some(fit) = state.mcmc_fit() else {
        ui.weak("MCMC fit failed for these settings.");
        return;
    };

    egui::Grid::new("bayes_mcmc_table").show(ui, |ui| {
        ui.label("Parameter");
        ui.label("Mean");
        ui.label("SD");
        ui.label("HDI95");
        ui.label("Split-Rhat");
        ui.label("ESS");
        ui.end_row();
        for (i, name) in fit.param_names.iter().enumerate() {
            let rhat = fit.rhat.get(i).copied().unwrap_or(f64::NAN);
            let ess = fit.ess.get(i).copied().unwrap_or(f64::NAN);
            let (hlo, hhi) = fit.hdi95.get(i).copied().unwrap_or((f64::NAN, f64::NAN));
            ui.label(name);
            ui.label(format!("{:.3}", fit.mean.get(i).copied().unwrap_or(f64::NAN)));
            ui.label(format!("{:.3}", fit.sd.get(i).copied().unwrap_or(f64::NAN)));
            ui.label(format!("[{:.2}, {:.2}]", hlo, hhi));
            ui.colored_label(if rhat < 1.05 && rhat >= 1.0 { Color32::from_rgb(0x2f, 0xb0, 0x4f) } else { Color32::from_rgb(0xe0, 0x55, 0x33) }, format!("{:.3}", rhat));
            ui.label(format!("{:.0}", ess));
            ui.end_row();
        }
    });

    ui.separator();
    ui.horizontal(|ui| {
        ui.label(format!("lppd: {:.1}", fit.lppd));
        ui.separator();
        ui.label(format!("WAIC: {:.1}", fit.waic));
        ui.separator();
        ui.label(format!("draws/chain: {}", fit.draws_per_chain));
        ui.separator();
        let divergences: usize = fit.divergences.iter().sum();
        ui.label(format!("divergences: {}", divergences));
    });
    let fallback = fit.used_fallback.iter().any(|&b| b);
    ui.weak(format!(
        "HMC via leap-stats (deterministic demo data, seeded). {}",
        if fallback { "Random-walk fallback used for at least one chain." } else { "HMC only." }
    ));

    // Responsive 95% HDI interval plot for MCMC parameters.
    let plot_h = (ui.available_height() * 0.52).clamp(180.0, 540.0);
    Plot::new("bayes_mcmc_hdi_plot")
        .height(plot_h)
        .legend(egui_plot::Legend::default())
        .show(ui, |plot_ui| {
            for (i, name) in fit.param_names.iter().enumerate() {
                let y = i as f64;
                if let Some(&(lo, hi)) = fit.hdi95.get(i) {
                    plot_ui.line(Line::new(vec![[lo, y], [hi, y]]).color(accent).width(3.0_f32).name(format!("{name} 95% HDI")));
                }
                if let Some(&m) = fit.mean.get(i) {
                    plot_ui.points(Points::new(vec![[m, y]]).color(Color32::from_rgb(0xe3, 0x6b, 0x2c)).radius(4.5_f32).name(name.clone()));
                }
            }
        });
    let _ = muted;
}

fn show_lmm(ui: &mut Ui, state: &mut BayesPanel) {
    let summary = state.lmm_summary();

    ui.horizontal(|ui| {
        ui.label("Method:");
        if ui.selectable_label(!state.reml, "ML").clicked() {
            state.reml = false;
        }
        if ui.selectable_label(state.reml, "REML").clicked() {
            state.reml = true;
        }
        ui.separator();
        ui.label("groups");
        ui.add(egui::Slider::new(&mut state.n_groups, 4..=12).step_by(1.0));
    });

    let Some(summary) = summary else {
        ui.weak("LMM fit failed for these settings.");
        return;
    };

    // Fixed-effects table.
    egui::Grid::new("bayes_lmm_fixed").show(ui, |ui| {
        ui.label("Fixed effect");
        ui.label("Estimate");
        ui.label("SE");
        ui.label("t");
        ui.label("p");
        ui.end_row();
        for (name, est, se, t, p_val) in summary.fixed_effects.iter().map(|r| (&r.name, r.estimate, r.std_error, r.t_stat, r.p_value)) {
            ui.label(name);
            ui.label(format!("{:.3}", est));
            ui.label(format!("{:.3}", se));
            ui.label(format!("{:.2}", t));
            ui.label(format!("{:.3}", p_val));
            ui.end_row();
        }
    });

    ui.separator();

    // Variance components + ICC gauge.
    ui.horizontal(|ui| {
        ui.label(format!("sigma^2 (residual): {:.3}", summary.sigma2_hat));
        ui.separator();
        ui.label(format!("tau^2 (group): {:.3}", summary.tau2_hat));
    });
    ui.horizontal(|ui| {
        ui.label("ICC:");
        let icc_f = summary.icc.clamp(0.0, 1.0) as f32;
        ui.add(
            egui::ProgressBar::new(icc_f)
                .text(format!("{:.3}", summary.icc))
                .desired_width(240.0),
        );
    });

    ui.separator();

    // BLUP list.
    ui.label("BLUP random effects:");
    egui::ScrollArea::vertical()
        .max_height(160.0)
        .show(ui, |ui| {
            egui::Grid::new("bayes_lmm_blup").show(ui, |ui| {
                for (name, est) in &summary.blup_intervals {
                    ui.label(name);
                    ui.label(format!("{:.3}", est));
                    ui.end_row();
                }
            });
        });

    ui.weak(format!("Method: {} | fit via leap-stats (deterministic demo data).", summary.method));

    // Responsive BLUP random-intercept bar chart.
    let plot_h = (ui.available_height() * 0.50).clamp(170.0, 520.0);
    Plot::new("bayes_lmm_blup_plot")
        .height(plot_h)
        .show(ui, |plot_ui| {
            let bars: Vec<Bar> = summary
                .blup_intervals
                .iter()
                .enumerate()
                .map(|(i, (name, est))| {
                    let col = if *est >= 0.0 {
                        Color32::from_rgb(0x4a, 0x7b, 0xbb)
                    } else {
                        Color32::from_rgb(0xe3, 0x6b, 0x2c)
                    };
                    Bar::new(i as f64, *est).width(0.6).fill(col).name(name.clone())
                })
                .collect();
            plot_ui.bar_chart(BarChart::new(bars).name("BLUP intercepts"));
        });
}

// -- tests ------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> egui::Vec2 {
        egui::vec2(1100.0, 1100.0)
    }

    fn frame(ctx: &egui::Context, state: &mut BayesPanel, tick: f64) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
            time: Some(tick),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, state));
        });
    }

    #[test]
    fn beta_binomial_summary_is_sane() {
        let panel = BayesPanel::new();
        let s = panel.conjugate_summary().expect("summary");
        assert!(s.p_b_beats_a > 0.5, "B should beat A: {}", s.p_b_beats_a);
        assert!(s.expected_loss_b >= 0.0);
        assert!(s.p_best_a + s.p_best_b > 0.0 && s.p_best_a + s.p_best_b <= 1.0 + 1e-6);
        assert!(s.mean_b > s.mean_a);
    }

    #[test]
    fn normal_normal_summary_sane() {
        let mut panel = BayesPanel::new();
        panel.method = ConjugateMethod::NormalNormal;
        let s = panel.conjugate_summary().expect("summary");
        assert!(s.p_b_beats_a > 0.5);
        assert!(s.p_b_beats_a.is_finite());
        assert!(s.expected_loss_b >= 0.0);
        assert!(s.relative_uplift_hdi95.0 <= s.relative_uplift_hdi95.1);
    }

    #[test]
    fn mcmc_fit_has_finite_diagnostics() {
        let mut panel = BayesPanel::new();
        let fit = panel.mcmc_fit().expect("fit");
        assert!(fit.param_names.len() >= 2);
        for (i, _) in fit.rhat.iter().enumerate() {
            assert!(fit.rhat[i].is_finite() && fit.rhat[i] < 1.5, "rhat {i}");
        }
        for (i, _) in fit.ess.iter().enumerate() {
            assert!(fit.ess[i].is_finite() && fit.ess[i] > 0.0, "ess {i}");
        }
        assert!(fit.lppd.is_finite());
    }

    #[test]
    fn lmm_fit_is_bounded_and_groups_match() {
        let mut panel = BayesPanel::new();
        let n_groups = panel.n_groups;
        let s = panel.lmm_summary().expect("summary");
        assert!(s.icc >= 0.0 && s.icc <= 1.0, "icc {}", s.icc);
        assert_eq!(s.fixed_effects.len(), 3);
        assert_eq!(s.blup_intervals.len(), n_groups);
        assert!(s.sigma2_hat > 0.0 && s.tau2_hat >= 0.0);
    }

    #[test]
    fn renders_all_tabs_light_and_dark() {
        for (name, visuals) in [
            ("light", egui::Visuals::light()),
            ("dark", egui::Visuals::dark()),
        ] {
            let ctx = egui::Context::default();
            ctx.set_visuals(visuals);
            for tab in BayesTab::ALL {
                let mut panel = BayesPanel::new();
                panel.tab = tab;
                frame(&ctx, &mut panel, 0.0);
                frame(&ctx, &mut panel, 0.1);
            }
            let _ = name;
        }
    }

    #[test]
    fn panel_is_ascii_and_trademark_free() {
        let full = include_str!("bayes_panel.rs");
        assert!(
            full.chars().all(|c| c.is_ascii()),
            "panel source must be pure ASCII"
        );
        let src = &full[..full.find("#[cfg(test)]").unwrap()];
        let src_lc = src.to_lowercase();
        let words: Vec<&str> = src_lc
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        for bad in [
            "jmp", "minitab", "statistica", "instat", "mstat", "ffmpeg", "stan",
            "brms", "rstanarm", "jmb", "stata", "sas", "spss", "jamovi",
        ] {
            let exact: Vec<&str> = words.iter().copied().filter(|w| *w == bad).collect();
            assert!(exact.is_empty(), "trademark or third-party word {bad:?} found");
        }
        assert!(
            !src_lc.contains("design-expert") && !src_lc.contains("design expert"),
            "third-party phrase found"
        );
    }
    #[test]
    fn load_table_xy_binds_mcmc_and_normal_inputs() {
        let mut panel = BayesPanel::new();
        let y: Vec<f64> = (0..40).map(|i| 1.0 + 0.002 * i as f64 * (i as f64).sin().abs()).collect();
        let x: Vec<f64> = (0..40).map(|i| (i as f64) / 40.0 * 2.0 - 1.0).collect();
        assert!(panel.load_table_xy("y_col", &y, "x_col", &x));
        let (y_name, x_name, ys, xs) = panel.table_xy.clone().unwrap();
        assert_eq!(y_name, "y_col");
        assert_eq!(x_name, "x_col");
        assert_eq!(ys, y);
        assert_eq!(xs, x);
        assert_eq!(panel.n_norm_a as usize + panel.n_norm_b as usize, 40);
        let mean_a = panel.mean_a;
        let mean_b = panel.mean_b;
        assert!(mean_a.is_finite() && mean_b.is_finite());
        assert!(panel.sigma_noise > 0.0);
        // Normal comparison summary is computable with the bound inputs.
        assert!(panel.conjugate_summary().is_some());
        // Rejecting: length mismatch / wrong length / non-finite.
        let mut bad = panel.clone();
        assert!(!bad.load_table_xy("a", &y[..20], "b", &x));
        assert!(!bad.load_table_xy("a", &y[..5], "b", &x[..5]));
        let mut nonfinite = y.clone();
        nonfinite[3] = f64::NAN;
        assert!(!bad.load_table_xy("a", &nonfinite, "b", &x));
    }

    #[test]
    fn mcmc_fit_uses_bound_table_data() {
        let mut panel = BayesPanel::new();
        panel.mcmc_chains = 2;
        panel.mcmc_draws = 100;
        let y: Vec<f64> = (0..40).map(|i| 1.5 + 0.8 * ((i as f64) / 40.0 - 0.5)).collect();
        let x: Vec<f64> = (0..40).map(|i| (i as f64) / 40.0 * 2.0 - 1.0).collect();
        assert!(panel.load_table_xy("y", &y, "x", &x));
        let fit = panel.mcmc_fit().expect("mcmc fit should work on bound data");
        assert_eq!(fit.param_names.len(), 3); // intercept + beta + log_sigma
        assert!(fit.mean.first().map(|m| m.is_finite()).unwrap_or(false));
    }

    #[test]
    fn show_with_table_renders_source_bar_and_panel() {
        let ctx = egui::Context::default();
        let mut panel = BayesPanel::new();
        let cols = vec![
            ("y_col".to_string(), (0..40).map(|i| 1.0 + 0.05 * i as f64).collect::<Vec<f64>>()),
            ("x_col".to_string(), (0..40).map(|i| (i as f64) / 40.0 * 2.0 - 1.0).collect::<Vec<f64>>()),
        ];
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
            time: Some(0.0),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show_with_table(ui, &mut panel, &cols));
        });
        assert!(panel.table_xy.is_none());
    }
}
