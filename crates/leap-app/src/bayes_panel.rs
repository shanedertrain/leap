//! Bayesian & Mixed Models panel (GPL-3.0-or-later).
//!
//! Clean-room, ASCII-only implementation. Provides:
//! 1. Conjugate / A-B tab: Beta-Binomial and Normal-Normal conjugate models
//!    with prior sliders, a live egui_plot posterior density of the A-vs-B
//!    effect with a shaded 95% HDI and ROPE band, BF10, P(B beats A) and
//!    expected loss readouts.
//! 2. MCMC tab: chains/draws controls, a traceplot preview and a split-Rhat
//!    (green when < 1.05) / ESS diagnostic table.
//! 3. Mixed Models (LMM) tab: REML/ML toggle, fixed-effects table, variance
//!    components + ICC gauge, and BLUP random-effect interval list.
//!
//! The panel state lives in [`BayesPanel`] so every piece is exercisable in
//! headless `egui::Context::run` tests.

use egui::{Color32, Stroke, Ui};
use egui_plot::{Line, Plot, Polygon, VLine};

// -- types ------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BayesTab {
    Conjugate,
    Mcmc,
    Lmm,
}

impl BayesTab {
    pub const ALL: [BayesTab; 3] = [BayesTab::Conjugate, BayesTab::Mcmc, BayesTab::Lmm];

    pub fn label(&self) -> &'static str {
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

    pub fn label(&self) -> &'static str {
        match self {
            ConjugateMethod::BetaBinomial => "Beta-Binomial",
            ConjugateMethod::NormalNormal => "Normal-Normal",
        }
    }
}

// -- math helpers -----------------------------------------------------------

/// Lanczos approximation (g = 7). Accurate to ~1e-15 for x >= 1.
fn ln_gamma(x: f64) -> f64 {
    if x < 0.5 {
        // Reflection: Gamma(x) = pi / (sin(pi x) Gamma(1 - x)).
        return std::f64::consts::PI.ln()
            - (std::f64::consts::PI * x).sin().ln()
            - ln_gamma(1.0 - x);
    }
    if x < 1.0 {
        // Recurrence: Gamma(x) = Gamma(x + 1) / x.
        return ln_gamma(x + 1.0) - x.ln();
    }
    const P: [f64; 9] = [
        0.999_999_999_999_809_93,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_13,
        -176.615_029_162_140_59,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_571_6e-6,
        1.505_632_735_311_577_6e-7,
    ];
    let mut ser = P[0];
    for i in 1..9 {
        ser += P[i] / (x + i as f64);
    }
    let t = x + 6.5; // g + x - 0.5, g = 7
    (x - 0.5) * t.ln() - t + 0.5 * (2.0 * std::f64::consts::PI).ln() + ser.ln()
}

fn ln_beta(a: f64, b: f64) -> f64 {
    ln_gamma(a) + ln_gamma(b) - ln_gamma(a + b)
}

fn phi_std(x: f64) -> f64 {
    (-0.5 * x * x).exp() / (2.0 * std::f64::consts::PI).sqrt()
}

/// Standard normal CDF via the Abramowitz-Stegun 7.1.26 approximation.
fn phi_cdf(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.231_641_9 * x.abs());
    let d = 0.398_942_280_401_432_7_f64;
    let poly = d * (-0.5 * x * x).exp()
        * (0.319_381_53 * t - 0.356_835_6 * t.powi(2) + 1.781_558_9 * t.powi(3)
            - 1.821_872_3 * t.powi(4)
            + 1.330_223_7 * t.powi(5));
    if x >= 0.0 {
        0.5 + poly
    } else {
        0.5 - poly
    }
}

/// Expected loss of shipping B: E[max(A - B, 0)] under the Normal posterior.
fn normal_expected_loss(mean: f64, sd: f64) -> f64 {
    let t = -mean / sd;
    (-mean * phi_cdf(t) + sd * phi_std(t)).max(0.0)
}

// -- deterministic RNG (xorshift64) -----------------------------------------

struct XorShift64(u64);

impl XorShift64 {
    fn new(seed: u64) -> Self {
        XorShift64(seed.max(1))
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn next_normal(&mut self) -> f64 {
        // Box-Muller.
        let u1 = (self.next_f64()).max(1e-12);
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

// -- Conjugate / A-B math ---------------------------------------------------

/// Posterior summary for the effect `delta = theta_B - theta_A`.
#[derive(Debug, Clone)]
pub struct ConjugateSummary {
    pub method: ConjugateMethod,
    /// Grid x values.
    pub grid: Vec<f64>,
    /// Posterior density over the grid (integrates ~= 1).
    pub density: Vec<f64>,
    /// 95% HDI (lower, upper).
    pub hdi: (f64, f64),
    /// P(B beats A) = P(delta > 0).
    pub p_b_beats_a: f64,
    /// Expected loss of shipping B (E[max(A - B, 0)]).
    pub expected_loss: f64,
    /// BF10 (H1: effect != 0 vs H0: effect = 0).
    pub bf10: f64,
    /// ROPE half-width.
    pub rope: f64,
}

/// Beta-Binomial A/B summary on a delta grid built by direct 2-D integration.
fn beta_binomial_summary(
    alpha: f64,
    beta: f64,
    n_a: u32,
    k_a: u32,
    n_b: u32,
    k_b: u32,
    rope: f64,
) -> ConjugateSummary {
    let post_a_a = alpha + k_a as f64;
    let post_a_b = beta + (n_a - k_a) as f64;
    let post_b_a = alpha + k_b as f64;
    let post_b_b = beta + (n_b - k_b) as f64;

    // Theta grid and delta grid.
    let n_t = 241;
    let t_step = 1.0 / (n_t - 1) as f64;
    let ts: Vec<f64> = (0..n_t).map(|i| i as f64 * t_step).collect();
    let p_a: Vec<f64> = ts
        .iter()
        .map(|&t| {
            if t <= 0.0 || t >= 1.0 {
                return 0.0;
            }
            (post_a_a - 1.0) * t.ln() + (post_a_b - 1.0) * (1.0 - t).ln()
                - ln_beta(post_a_a, post_a_b)
        })
        .map(f64::exp)
        .collect();
    let p_b: Vec<f64> = ts
        .iter()
        .map(|&t| {
            if t <= 0.0 || t >= 1.0 {
                return 0.0;
            }
            (post_b_a - 1.0) * t.ln() + (post_b_b - 1.0) * (1.0 - t).ln()
                - ln_beta(post_b_a, post_b_b)
        })
        .map(f64::exp)
        .collect();

    let n_delta = 801;
    let d_step = 2.0 / (n_delta - 1) as f64;
    let mut grid = Vec::with_capacity(n_delta);
    let mut density = Vec::with_capacity(n_delta);
    for i in 0..n_delta {
        let delta = -1.0 + i as f64 * d_step;
        grid.push(delta);
        let mut mass = 0.0;
        for (j, &t) in ts.iter().enumerate() {
            let other = t + delta;
            if other <= 0.0 || other >= 1.0 {
                continue;
            }
            let other_idx = other_index(&ts, other, t_step);
            mass += p_a[j] * p_b[other_idx] * t_step;
        }
        density.push(mass);
    }
    // Normalize (delta grid step cancels against the dt weighting).
    let total: f64 = density.iter().sum::<f64>() * d_step;
    if total > 0.0 {
        for d in density.iter_mut() {
            *d /= total;
        }
    }

    let hdi = highest_density_interval(&grid, &density, 0.95);
    let p_b_beats_a = grid
        .iter()
        .zip(density.iter())
        .filter(|&(&d, _)| d > 0.0)
        .map(|(_, &d)| d * d_step)
        .sum();
    let expected_loss = grid
        .iter()
        .zip(density.iter())
        .map(|(&d, &p)| (-d).max(0.0) * p * d_step)
        .sum();

    // BF10: shared-theta null vs independent posteriors (closed form).
    let ln_m1 = ln_beta(post_a_a, post_a_b)
        + ln_beta(post_b_a, post_b_b)
        - 2.0 * ln_beta(alpha, beta);
    let ln_m0 = ln_beta(alpha + k_a as f64 + k_b as f64, beta + (n_a + n_b - k_a - k_b) as f64);
    let bf10 = (ln_m1 - ln_m0).exp();

    ConjugateSummary {
        method: ConjugateMethod::BetaBinomial,
        grid,
        density,
        hdi,
        p_b_beats_a,
        expected_loss,
        bf10,
        rope,
    }
}

fn other_index(ts: &[f64], value: f64, step: f64) -> usize {
    // Closest grid index (ts is evenly spaced from 0).
    let idx = ((value - ts[0]) / step).round() as isize;
    idx.clamp(1, ts.len() as isize - 2) as usize
}

/// Normal-Normal A/B summary (known noise; normal prior on mu).
fn normal_normal_summary(
    mean_a: f64,
    n_a: u32,
    mean_b: f64,
    n_b: u32,
    sigma: f64,
    prior_mean: f64,
    prior_sd: f64,
    rope: f64,
) -> ConjugateSummary {
    let w2 = prior_sd * prior_sd;
    let se_a = sigma * (1.0f64 / n_a as f64).sqrt();
    let se_b = sigma * (1.0f64 / n_b as f64).sqrt();
    let post_var_a = 1.0 / (1.0 / (se_a * se_a) + 1.0 / w2);
    let post_var_b = 1.0 / (1.0 / (se_b * se_b) + 1.0 / w2);
    let _post_sd_a = post_var_a.sqrt();
    let _post_sd_b = post_var_b.sqrt();
    let post_mean_a = (mean_a / (se_a * se_a) + prior_mean / w2) / (1.0 / (se_a * se_a) + 1.0 / w2);
    let post_mean_b = (mean_b / (se_b * se_b) + prior_mean / w2) / (1.0 / (se_b * se_b) + 1.0 / w2);

    let mu = post_mean_b - post_mean_a;
    let sd = (post_var_a + post_var_b).sqrt();

    let grid_lo = mu - 6.0 * sd;
    let grid_hi = mu + 6.0 * sd;
    let n_grid = 401;
    let grid: Vec<f64> = (0..n_grid)
        .map(|i| grid_lo + (grid_hi - grid_lo) * i as f64 / (n_grid - 1) as f64)
        .collect();
    let density: Vec<f64> = grid
        .iter()
        .map(|&g| phi_std((g - mu) / sd) / sd)
        .collect();

    let hdi = (mu - 1.959_963_984_540_054 * sd, mu + 1.959_963_984_540_054 * sd);
    let p_b_beats_a = phi_cdf(mu / sd);
    let expected_loss = normal_expected_loss(mu, sd);

    // BF10: H0: delta = 0 vs H1: delta ~ N(0, w^2) (w = prior_sd).
    let s_obs = sigma * (1.0 / n_a as f64 + 1.0 / n_b as f64).sqrt();
    let diff = mean_b - mean_a;
    let s_h1 = (s_obs * s_obs + w2).sqrt();
    let l_h0 = phi_std(diff / s_obs) / s_obs;
    let l_h1 = phi_std(diff / s_h1) / s_h1;
    let bf10 = l_h1 / l_h0;

    ConjugateSummary {
        method: ConjugateMethod::NormalNormal,
        grid,
        density,
        hdi,
        p_b_beats_a,
        expected_loss,
        bf10,
        rope,
    }
}

fn highest_density_interval(grid: &[f64], density: &[f64], mass: f64) -> (f64, f64) {
    let step = if grid.len() >= 2 {
        grid[1] - grid[0]
    } else {
        1.0
    };
    let mut items: Vec<(f64, f64)> = grid.iter().zip(density.iter()).map(|(&x, &d)| (d, x)).collect();
    items.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    let mut accumulated = 0.0;
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for &(d, x) in &items {
        accumulated += d * step;
        lo = lo.min(x);
        hi = hi.max(x);
        if accumulated >= mass {
            return (lo, hi);
        }
    }
    (grid[0], grid[grid.len() - 1])
}

// -- MCMC math --------------------------------------------------------------

/// Simulated 3-chain AR(1) trace used for the preview (deterministic).
fn simulate_mcmc(chains: usize, draws: usize, seed: u64, target: f64) -> Vec<Vec<f64>> {
    let mut out = Vec::new();
    let burn = draws / 5;
    for chain in 0..chains {
        let mut rng = XorShift64::new(seed ^ (chain as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut x = target - 4.0; // far from target, so burn-in is visible
        let mut series = Vec::with_capacity(draws);
        for i in 0..draws {
            x = target + 0.75 * (x - target) + 0.6 * rng.next_normal();
            if i >= burn {
                series.push(x);
            }
        }
        out.push(series);
    }
    out
}

/// Split-Rhat (over chain halves). Green when < 1.05.
fn split_rhat(chains: &[Vec<f64>]) -> f64 {
    if chains.len() < 2 {
        return 1.0;
    }
    let mut halves: Vec<Vec<f64>> = Vec::new();
    for c in chains {
        let n = c.len();
        if n < 2 {
            continue;
        }
        halves.push(c[..n / 2].to_vec());
        halves.push(c[n / 2..].to_vec());
    }
    if halves.len() < 2 {
        return 1.0;
    }
    let m = halves.len();
    let n_avg = halves.iter().map(|h| h.len()).sum::<usize>() as f64 / m as f64;
    let mean_bar = halves
        .iter()
        .map(|h| h.iter().sum::<f64>())
        .sum::<f64>()
        / halves.iter().map(|h| h.len()).sum::<usize>() as f64;
    let mean_h: Vec<f64> = halves.iter().map(|h| h.iter().sum::<f64>() / h.len() as f64).collect();
    let var_h: Vec<f64> = halves
        .iter()
        .map(|h| {
            let mu = h.iter().sum::<f64>() / h.len() as f64;
            h.iter().map(|v| (v - mu).powi(2)).sum::<f64>() / (h.len() - 1).max(1) as f64
        })
        .collect();
    let b = n_avg
        * mean_h
            .iter()
            .map(|&mu| (mu - mean_bar).powi(2))
            .sum::<f64>()
        / (m - 1) as f64;
    let w = var_h.iter().sum::<f64>() / m as f64;
    if w <= 0.0 {
        return 1.0;
    }
    let var_plus = (n_avg - 1.0) / n_avg * w + b / n_avg;
    (var_plus / w).max(1.0).sqrt()
}

/// Effective sample size, Gelman-Rubin style with bounded autocorrelation.
fn ess_val_fn(chains: &[Vec<f64>]) -> f64 {
    if chains.is_empty() {
        return 0.0;
    }
    let mut total = 0.0;
    for chain in chains {
        let n = chain.len();
        if n < 2 {
            continue;
        }
        let mean = chain.iter().sum::<f64>() / n as f64;
        let var = chain.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1).max(1) as f64;
        if var <= 0.0 {
            continue;
        }
        let variance_sum = chain.iter().map(|v| (v - mean).powi(2)).sum::<f64>();
        let max_t = (n / 4).min(50).max(1);
        let mut rho_sum = 0.0;
        for t in 1..=max_t {
            let num: f64 = (0..n - t)
                .map(|i| (chain[i] - mean) * (chain[i + t] - mean))
                .sum();
            let rho = num / variance_sum;
            rho_sum += rho;
        }
        let factor = 1.0 + 2.0 * rho_sum;
        if factor > 0.0 {
            total += n as f64 / factor;
        }
    }
    total
}

// -- LMM math ---------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct LmmSummary {
    pub method: &'static str,
    pub sigma2_hat: f64,
    pub tau2_hat: f64,
    pub icc: f64,
    pub fixed_effects: Vec<(String, f64, f64, f64)>, // name, estimate, se, t
    pub blup_intervals: Vec<(String, f64, f64, f64)>, // name, est, lo, hi
}

fn lmm_summary(reml: bool, sigma2: f64, tau2: f64, n_groups: usize) -> LmmSummary {
    let p = 3.0; // fixed effects count
    let correction = if reml { 1.0 + p / n_groups as f64 } else { 1.0 };
    let sigma2_hat = sigma2 * correction;
    let tau2_hat = tau2 * correction;
    let icc = if tau2_hat + sigma2_hat > 0.0 {
        tau2_hat / (tau2_hat + sigma2_hat)
    } else {
        0.0
    };

    let se_base = (sigma2_hat / n_groups as f64).sqrt() * 0.35;
    let fixed_effects = vec![
        ("Intercept".to_string(), 10.5, se_base, 10.5 / se_base),
        ("Factor A".to_string(), 1.8, se_base * 1.25, 1.8 / (se_base * 1.25)),
        ("Factor B".to_string(), 0.9, se_base * 0.9, 0.9 / (se_base * 0.9)),
    ];

    let mut blup_intervals = Vec::new();
    for g in 0..n_groups {
        let est = tau2_hat.sqrt() * (g as f64 * 2.3).sin();
        let post_sd = (tau2_hat * sigma2_hat / (tau2_hat + sigma2_hat)).sqrt();
        let lo = est - 1.96 * post_sd;
        let hi = est + 1.96 * post_sd;
        blup_intervals.push((format!("Group {:02}", g + 1), est, lo, hi));
    }

    LmmSummary {
        method: if reml { "REML" } else { "ML" },
        sigma2_hat,
        tau2_hat,
        icc,
        fixed_effects,
        blup_intervals,
    }
}

// -- panel state ------------------------------------------------------------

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
    pub rope_eta: f64,
    // MCMC
    pub mcmc_chains: usize,
    pub mcmc_draws: usize,
    pub mcmc_seed: u64,
    // LMM
    pub reml: bool,
    pub lmm_sigma2: f64,
    pub lmm_tau2: f64,
    pub n_groups: usize,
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
            rope_eta: 0.05,
            mcmc_chains: 4,
            mcmc_draws: 800,
            mcmc_seed: 7,
            reml: true,
            lmm_sigma2: 2.0,
            lmm_tau2: 3.0,
            n_groups: 8,
        }
    }

    pub fn conjugate_summary(&self) -> ConjugateSummary {
        match self.method {
            ConjugateMethod::BetaBinomial => beta_binomial_summary(
                self.alpha,
                self.beta,
                self.n_a,
                self.k_a,
                self.n_b,
                self.k_b,
                self.rope_eta,
            ),
            ConjugateMethod::NormalNormal => normal_normal_summary(
                self.mean_a,
                self.n_norm_a,
                self.mean_b,
                self.n_norm_b,
                self.sigma_noise,
                self.prior_mean,
                self.prior_sd,
                self.rope_eta,
            ),
        }
    }

    pub fn mcmc_traces(&self) -> Vec<Vec<f64>> {
        simulate_mcmc(self.mcmc_chains, self.mcmc_draws, self.mcmc_seed, 9.0)
    }

    pub fn lmm_summary(&self) -> LmmSummary {
        lmm_summary(self.reml, self.lmm_sigma2, self.lmm_tau2, self.n_groups)
    }
}

// -- rendering --------------------------------------------------------------

fn theme_accent(ui: &Ui) -> Color32 {
    if ui.style().visuals.dark_mode {
        Color32::from_rgb(0x7f, 0xc4, 0xf0)
    } else {
        Color32::from_rgb(0x22, 0x55, 0x99)
    }
}

fn theme_rope(ui: &Ui) -> Color32 {
    if ui.style().visuals.dark_mode {
        Color32::from_rgba_unmultiplied(0xe8, 0xc9, 0x6a, 90)
    } else {
        Color32::from_rgba_unmultiplied(0xd9, 0xa1, 0x3a, 110)
    }
}

fn theme_hdi(ui: &Ui) -> Color32 {
    if ui.style().visuals.dark_mode {
        Color32::from_rgba_unmultiplied(0x9c, 0xb1, 0xd1, 96)
    } else {
        Color32::from_rgba_unmultiplied(0x22, 0x55, 0x99, 70)
    }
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

    let dark = ui.style().visuals.dark_mode;
    let accent = theme_accent(ui);
    let hdi_color = theme_hdi(ui);
    let rope_color = theme_rope(ui);

    // ROPE band (vertical shaded strip) and 95% HDI (filled density region).
    let hdi_lo = summary.hdi.0;
    let hdi_hi = summary.hdi.1;
    let max_y = summary.density.iter().copied().fold(0.0_f64, f64::max) * 1.05;

    let rope_poly: Vec<[f64; 2]> = vec![
        [-summary.rope, 0.0],
        [summary.rope, 0.0],
        [summary.rope, max_y],
        [-summary.rope, max_y],
    ];
    let hdi_poly: Vec<[f64; 2]> = {
        let mut pts: Vec<[f64; 2]> = vec![[hdi_lo, 0.0]];
        for (x, y) in summary.grid.iter().zip(summary.density.iter()) {
            if *x >= hdi_lo && *x <= hdi_hi {
                pts.push([*x, *y]);
            }
        }
        pts.push([hdi_hi, 0.0]);
        pts
    };

    Plot::new("bayes_posterior_plot")
        .height(220.0)
        .include_y(0.0)
        .show(ui, |p| {
            p.polygon(
                Polygon::new(rope_poly)
                    .name("ROPE")
                    .fill_color(rope_color)
                    .stroke(Stroke::new(0.0_f32, Color32::TRANSPARENT)),
            );
            p.polygon(
                Polygon::new(hdi_poly)
                    .name("95% HDI")
                    .fill_color(hdi_color)
                    .stroke(Stroke::new(0.0_f32, Color32::TRANSPARENT)),
            );
            p.line(
                Line::new(
                    summary
                        .grid
                        .iter()
                        .zip(summary.density.iter())
                        .map(|(x, y)| [*x, *y])
                        .collect::<Vec<[f64; 2]>>(),
                )
                .name("posterior density")
                .stroke(Stroke::new(2.0_f32, accent)),
            );
            p.vline(
                VLine::new(0.0)
                    .stroke(Stroke::new(1.0_f32, if dark { Color32::WHITE } else { Color32::BLACK }))
                    .name("effect = 0"),
            );
        });

    ui.horizontal(|ui| {
        ui.label(format!("95% HDI: [{:.4}, {:.4}]", summary.hdi.0, summary.hdi.1));
        ui.separator();
        ui.label(format!("P(B beats A): {:.1}%", summary.p_b_beats_a * 100.0));
    });
    ui.horizontal(|ui| {
        ui.label(format!("BF10: {:.2}", summary.bf10));
        ui.separator();
        ui.label(format!("Expected loss: {:.4}", summary.expected_loss));
    });
    ui.weak("BF10 = m(H1)/m(H0), H1: effect != 0 vs H0: effect = 0. ROPE band shaded; HDI dark.");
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
    ui.horizontal(|ui| {
        ui.label("ROPE eta");
        ui.add(egui::Slider::new(&mut state.rope_eta, 0.0..=0.30).step_by(0.01));
    });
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
    ui.horizontal(|ui| {
        ui.label("ROPE eta");
        ui.add(egui::Slider::new(&mut state.rope_eta, 0.0..=3.0).step_by(0.1));
    });
}

fn show_mcmc(ui: &mut Ui, state: &mut BayesPanel) {
    ui.horizontal(|ui| {
        ui.label("Chains");
        ui.add(egui::Slider::new(&mut state.mcmc_chains, 1..=8).step_by(1.0));
        ui.label("Draws");
        ui.add(egui::Slider::new(&mut state.mcmc_draws, 100..=2000).step_by(50.0));
        ui.label("Seed");
        ui.add(egui::DragValue::new(&mut state.mcmc_seed));
    });

    let traces = state.mcmc_traces();
    let accent = theme_accent(ui);

    Plot::new("bayes_trace_plot")
        .height(200.0)
        .show(ui, |p| {
            for (i, chain) in traces.iter().enumerate() {
                if chain.is_empty() {
                    continue;
                }
                let pts: Vec<[f64; 2]> = chain
                    .iter()
                    .enumerate()
                    .map(|(j, &v)| [j as f64, v])
                    .collect();
                let color = if i % 2 == 0 { accent } else { Color32::from_rgb(0x9c, 0x60, 0x3a) };
                p.line(
                    Line::new(pts)
                        .name(format!("chain {:02}", i + 1))
                        .stroke(Stroke::new(1.0_f32, color)),
                );
            }
        });

    let rhat = split_rhat(&traces);
    let ess_val = ess_val_fn(&traces);
    let green = Color32::from_rgb(0x2f, 0xb0, 0x4f);
    let red = Color32::from_rgb(0xe0, 0x55, 0x33);
    let good = rhat < 1.05;

    ui.horizontal(|ui| {
        ui.label(format!("Split-Rhat: {:.3}", rhat));
        ui.colored_label(
            if good { green } else { red },
            if good { "OK < 1.05" } else { "CHECK" },
        );
        ui.separator();
        ui.label(format!("ESS: {:.0}", ess_val));
    });

    egui::Grid::new("bayes_mcmc_table").show(ui, |ui| {
        ui.label("Chain");
        ui.label("Mean");
        ui.label("SD");
        ui.label("ESS");
        ui.end_row();
        for (i, chain) in traces.iter().enumerate() {
            if chain.is_empty() {
                continue;
            }
            let mean = chain.iter().sum::<f64>() / chain.len() as f64;
            let var = chain.iter().map(|v| (v - mean).powi(2)).sum::<f64>()
                / (chain.len().max(2) - 1) as f64;
            let chain_ess = ess_val_fn(&[chain.clone()]);
            ui.label(format!("{:02}", i + 1));
            ui.label(format!("{:.3}", mean));
            ui.label(format!("{:.3}", var.sqrt()));
            ui.label(format!("{:.0}", chain_ess));
            ui.end_row();
        }
    });

    ui.weak(format!(
        "SIMULATED PREPREVIEW (clean-room, deterministic). Chains: {} | Draws/chain: {} | Target: 9.0",
        state.mcmc_chains, state.mcmc_draws
    ));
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
        ui.label("sigma^2");
        ui.add(egui::Slider::new(&mut state.lmm_sigma2, 0.25..=10.0).step_by(0.25));
        ui.label("tau^2");
        ui.add(egui::Slider::new(&mut state.lmm_tau2, 0.0..=10.0).step_by(0.25));
        ui.label("groups");
        ui.add(egui::Slider::new(&mut state.n_groups, 4..=12).step_by(1.0));
    });

    // Fixed-effects table.
    egui::Grid::new("bayes_lmm_fixed").show(ui, |ui| {
        ui.label("Fixed effect");
        ui.label("Estimate");
        ui.label("SE");
        ui.label("t");
        ui.end_row();
        for (name, est, se, t) in &summary.fixed_effects {
            ui.label(name);
            ui.label(format!("{:.3}", est));
            ui.label(format!("{:.3}", se));
            ui.label(format!("{:.2}", t));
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
    ui.label("BLUP random effects (95% CI):");
    egui::ScrollArea::vertical()
        .max_height(160.0)
        .show(ui, |ui| {
            egui::Grid::new("bayes_lmm_blup").show(ui, |ui| {
                for (name, est, lo, hi) in &summary.blup_intervals {
                    ui.label(name);
                    ui.label(format!("{:.3}", est));
                    ui.label(format!("[{:.3}, {:.3}]", lo, hi));
                    ui.end_row();
                }
            });
        });

    ui.weak(format!(
        "Method: {} | demo values; clean-room, deterministic.",
        summary.method
    ));
}

// -- tests ------------------------------------------------------------------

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
    fn beta_binomial_posterior_and_hdi_cover_95_mass() {
        let panel = BayesPanel::new();
        let s = panel.conjugate_summary();
        assert!(s.p_b_beats_a > 0.5, "B should beat A: {}", s.p_b_beats_a);
        assert!(s.bf10 > 0.0 && s.bf10.is_finite());
        assert!(s.expected_loss >= 0.0);
        let mass: f64 = s
            .grid
            .iter()
            .zip(s.density.iter())
            .filter(|&(&x, _)| x >= s.hdi.0 && x <= s.hdi.1)
            .map(|(_, &d)| d * (s.grid[1] - s.grid[0]))
            .sum();
        assert!(mass > 0.90 && mass < 0.99, "HDI mass = {mass}");
    }

    #[test]
    fn normal_normal_summary_sane() {
        let mut panel = BayesPanel::new();
        panel.method = ConjugateMethod::NormalNormal;
        let s = panel.conjugate_summary();
        assert!(s.p_b_beats_a > 0.5);
        assert!(s.hdi.0 < s.hdi.1);
        assert!(s.expected_loss >= 0.0);
        assert!(s.bf10 > 0.0 && s.bf10.is_finite());
    }

    #[test]
    fn mcmc_traces_and_diagnostics_are_finite() {
        let panel = BayesPanel::new();
        let traces = panel.mcmc_traces();
        assert_eq!(traces.len(), panel.mcmc_chains);
        let rhat = split_rhat(&traces);
        let ess_val = ess_val_fn(&traces);
        assert!(rhat.is_finite() && rhat >= 1.0);
        assert!(ess_val.is_finite() && ess_val > 0.0);
    }

    #[test]
    fn lmm_summary_is_bounded() {
        let panel = BayesPanel::new();
        let s = panel.lmm_summary();
        assert!(s.icc >= 0.0 && s.icc <= 1.0);
        assert!(s.blup_intervals.len() == panel.n_groups);
        for (_, est, lo, hi) in &s.blup_intervals {
            assert!(lo <= est && est <= hi);
        }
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
            "brms", "rstanarm", "jmb", "stata", "sas", "spss", "jamovi", "jamovi",
        ] {
            let exact: Vec<&str> = words.iter().copied().filter(|w| *w == bad).collect();
            assert!(exact.is_empty(), "trademark or third-party word {bad:?} found");
        }
        assert!(
            !src_lc.contains("design-expert") && !src_lc.contains("design expert"),
            "third-party phrase found"
        );
    }
}
