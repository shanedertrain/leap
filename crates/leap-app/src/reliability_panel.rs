//! Reliability & Survival panel (GPL-3.0-or-later) — clean-room implementation.
//!
//! Three interactive views rendered with egui / egui_plot:
//! 1. Kaplan-Meier & Log-Rank — per-group step survival curves with `+`
//!    censoring markers, a median-survival table and a Log-Rank p-value.
//! 2. Parametric Life Test — Weibull / Lognormal / Exponential maximum-likelihood
//!    fits with AIC/BIC ranking and a B10/B50/B90 life table (95% CIs).
//! 3. Cox PH & ALT — hazard-ratio table (HR + 95% CI + concordance index) and an
//!    accelerated-life-test use-stress input computing the predicted use-level
//!    B10 life and acceleration factor.
//!
//! The entire panel is driven by a plain `ReliabilityState` so it can be rendered
//! in headless `egui::Context::run` tests. Only ASCII glyphs are used; no
//! proprietary icons or pictographs are referenced. All statistics are computed
//! in-module (the leap-stats survival/lifetest modules are stubs).

use egui::{Color32, RichText, Ui};
use egui_plot::{Line, MarkerShape, Plot, Points};

// ── types ────────────────────────────────────────────────────────────────

/// One reliability observation: time, whether it is a failure event, and the group.
#[derive(Debug, Clone)]
pub struct SurvivalObs {
    /// Observed time (strictly positive).
    pub time: f64,
    /// True when the observation is a failure event (not censored).
    pub event: bool,
    /// Group label (e.g. "A" / "B").
    pub group: String,
}

/// One concurrent-covariate record for the Cox PH view.
#[derive(Debug, Clone)]
pub struct CoxObs {
    /// Observed time.
    pub time: f64,
    /// True when the observation is a failure event.
    pub event: bool,
    /// Numeric covariate (e.g. use stress level).
    pub covariate: f64,
}

/// Which of the three reliability views is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReliabilityView {
    /// Kaplan-Meier & Log-Rank (default).
    #[default]
    KmLogRank,
    /// Parametric Life Test.
    LifeTest,
    /// Cox PH & ALT.
    CoxAlt,
}

impl ReliabilityView {
    pub const ALL: [ReliabilityView; 3] = [
        ReliabilityView::KmLogRank,
        ReliabilityView::LifeTest,
        ReliabilityView::CoxAlt,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ReliabilityView::KmLogRank => "KM / Log-Rank",
            ReliabilityView::LifeTest => "Life Test",
            ReliabilityView::CoxAlt => "Cox PH / ALT",
        }
    }
}

/// Parametric distribution selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LifeTestDist {
    /// Weibull (shape, scale).
    #[default]
    Weibull,
    /// Lognormal (mu, sigma).
    Lognormal,
    /// Exponential (rate).
    Exponential,
}

impl LifeTestDist {
    pub const ALL: [LifeTestDist; 3] = [
        LifeTestDist::Weibull,
        LifeTestDist::Lognormal,
        LifeTestDist::Exponential,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LifeTestDist::Weibull => "Weibull",
            LifeTestDist::Lognormal => "Lognormal",
            LifeTestDist::Exponential => "Exponential",
        }
    }

    fn param_count(self) -> usize {
        match self {
            LifeTestDist::Exponential => 1,
            _ => 2,
        }
    }
}

// ── pure statistics ─────────────────────────────────────────────────────

/// Abramowitz-Stegun 7.1.26 erf approximation (|err| < 1.5e-7).
fn erf_abst(x: f64) -> f64 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let x = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t)
            * (-x * x).exp();
    sign * y
}

/// Standard normal CDF.
fn norm_cdf(x: f64) -> f64 {
    0.5 * (1.0 + erf_abst(x / std::f64::consts::SQRT_2))
}

/// Inverse standard normal CDF by bisection on `norm_cdf`.
fn norm_ppf(p: f64) -> f64 {
    assert!(p > 0.0 && p < 1.0, "norm_ppf: p out of range");
    let mut lo = -8.0_f64;
    let mut hi = 8.0_f64;
    for _ in 0..100 {
        let mid = 0.5 * (lo + hi);
        if norm_cdf(mid) < p {
            lo = mid;
        } else {
            hi = mid;
        }
        if hi - lo < 1e-10 {
            break;
        }
    }
    0.5 * (lo + hi)
}

/// Kaplan-Meier step curve for a single group.
#[derive(Debug, Clone)]
pub struct KmCurve {
    /// Step polyline points `(time, survival)`, starting at `(0, 1.0)`.
    pub polyline: Vec<(f64, f64)>,
    /// Censoring marker positions `(time, survival_at_time)`.
    pub censored: Vec<(f64, f64)>,
    /// Survival at each distinct event time `(time, S)`.
    pub event_points: Vec<(f64, f64)>,
    /// Median survival time (first t with S(t) <= 0.5), if reached.
    pub median: Option<f64>,
    /// Number of events in the group.
    pub events: usize,
    /// Number of observations in the group.
    pub n: usize,
}

/// Compute the Kaplan-Meier step curve for one group's observations.
pub fn km_curve(obs: &[SurvivalObs]) -> KmCurve {
    let mut sorted: Vec<&SurvivalObs> = obs.iter().collect();
    sorted.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap());

    let mut event_times: Vec<f64> = Vec::new();
    for o in &sorted {
        if o.event && !event_times.contains(&o.time) {
            event_times.push(o.time);
        }
    }
    event_times.sort_by(|x, y| x.partial_cmp(y).unwrap());

    let mut polyline = vec![(0.0, 1.0)];
    let mut censored = Vec::new();
    let mut event_points = Vec::new();
    let mut s = 1.0_f64;
    let mut median = None;

    for &t in &event_times {
        let n_risk = sorted.iter().filter(|o| o.time >= t).count();
        let d = sorted.iter().filter(|o| o.event && o.time == t).count();
        if n_risk == 0 || d == 0 {
            continue;
        }
        let new_s = s * (1.0 - d as f64 / n_risk as f64);
        polyline.push((t, s));
        polyline.push((t, new_s));
        event_points.push((t, new_s));
        s = new_s;
        if median.is_none() && s <= 0.5 {
            median = Some(t);
        }
    }

    // Censoring markers at each censoring time (survival just after events at t).
    for o in &sorted {
        if !o.event {
            let s_now = event_points
                .iter()
                .filter(|(t, _)| *t <= o.time)
                .last()
                .map(|(_, sv)| *sv)
                .unwrap_or(1.0);
            censored.push((o.time, s_now));
        }
    }

    if let Some(&last) = sorted.last() {
        let last_t = last.time;
        if last_t > polyline.last().map(|p| p.0).unwrap_or(0.0) {
            polyline.push((last_t, s));
        }
    }

    KmCurve {
        polyline,
        censored,
        event_points,
        median,
        events: sorted.iter().filter(|o| o.event).count(),
        n: sorted.len(),
    }
}

/// Log-rank test between two groups. Delegates directly to
/// [`leap_stats::survival::log_rank_test`] for exact CLI/GUI parity.
/// Returns `(chi2, p_value)`.
pub fn log_rank_p(a: &[SurvivalObs], b: &[SurvivalObs]) -> (f64, f64) {
    let mut obs = Vec::with_capacity(a.len() + b.len());
    for o in a {
        obs.push(leap_core::CensoredObs {
            time: o.time,
            censor: if o.event {
                leap_core::CensorKind::Uncensored
            } else {
                leap_core::CensorKind::RightCensored
            },
            weight: 1.0,
            group: Some("A".to_string()),
        });
    }
    for o in b {
        obs.push(leap_core::CensoredObs {
            time: o.time,
            censor: if o.event {
                leap_core::CensorKind::Uncensored
            } else {
                leap_core::CensorKind::RightCensored
            },
            weight: 1.0,
            group: Some("B".to_string()),
        });
    }
    match leap_stats::survival::log_rank_test(&obs) {
        Ok(res) => (res.chi2, res.p_value),
        Err(_) => (0.0, 1.0),
    }
}

// ── parametric fits ──────────────────────────────────────────────────────

/// Result of a parametric fit.
#[derive(Debug, Clone)]
pub struct LifeFit {
    /// Distribution used for the fit.
    pub dist: LifeTestDist,
    /// Parameter names (index-aligned with `params`).
    pub param_names: Vec<String>,
    /// Parameter estimates.
    pub params: Vec<f64>,
    /// Standard errors (delta method from a numeric Hessian).
    pub se: Vec<f64>,
    /// Maximized log-likelihood.
    pub loglik: f64,
    /// Number of observations (events + censored).
    pub n: usize,
    /// Number of events.
    pub events: usize,
}

fn nll_weibull(theta: [f64; 2], obs: &[SurvivalObs]) -> f64 {
    // theta = [ln eta, ln k]
    let eta = theta[0].exp();
    let k = theta[1].exp();
    let mut nll = 0.0;
    for o in obs {
        let term = (o.time / eta).powf(k);
        if o.event {
            let ll = theta[1] + (k - 1.0) * o.time.ln() - k * theta[0] - term;
            nll -= ll;
        } else {
            nll += term;
        }
    }
    nll
}

fn nll_lognormal(theta: [f64; 2], obs: &[SurvivalObs]) -> f64 {
    // theta = [mu, ln sigma]
    let mu = theta[0];
    let sigma = theta[1].exp();
    let mut nll = 0.0;
    for o in obs {
        let z = (o.time.ln() - mu) / sigma;
        if o.event {
            let ll = -0.5 * z * z - 0.5 * (2.0 * std::f64::consts::PI).ln() - o.time.ln() - theta[1];
            nll -= ll;
        } else {
            let s = norm_cdf((mu - o.time.ln()) / sigma);
            let ll = s.max(1e-300).ln();
            nll -= ll;
        }
    }
    nll
}

/// Nelder-Mead simplex minimization (2 parameters).
fn nelder_mead(f: &dyn Fn([f64; 2]) -> f64, start: [f64; 2], steps: [f64; 2]) -> [f64; 2] {
    let step_a = if steps[0] > 0.0 { steps[0] } else { 0.1 };
    let step_b = if steps[1] > 0.0 { steps[1] } else { step_a };
    let mut p1 = start;
    p1[0] += step_a;
    let mut p2 = start;
    p2[1] += step_b;
    let mut simplex = vec![start, p1, p2];
    let mut vals: Vec<f64> = simplex.iter().map(|p| f(*p)).collect();

    for _ in 0..600 {
        let mut order = [0usize, 1, 2];
        order.sort_by(|&i, &j| vals[i].partial_cmp(&vals[j]).unwrap());
        let best = order[0];
        let mid = order[1];
        let worst = order[2];
        if (vals[worst] - vals[best]).abs() < 1e-12 {
            break;
        }
        let mut centroid = [0.0; 2];
        for &i in &[best, mid] {
            centroid[0] += simplex[i][0];
            centroid[1] += simplex[i][1];
        }
        centroid[0] *= 0.5;
        centroid[1] *= 0.5;
        let refl = [2.0 * centroid[0] - simplex[worst][0], 2.0 * centroid[1] - simplex[worst][1]];
        let f_refl = f(refl);
        if f_refl < vals[best] {
            let exp_point = [2.0 * refl[0] - centroid[0], 2.0 * refl[1] - centroid[1]];
            let f_exp = f(exp_point);
            if f_exp < f_refl {
                simplex[worst] = exp_point;
                vals[worst] = f_exp;
            } else {
                simplex[worst] = refl;
                vals[worst] = f_refl;
            }
            continue;
        }
        if f_refl < vals[mid] {
            simplex[worst] = refl;
            vals[worst] = f_refl;
            continue;
        }
        let contr = [
            centroid[0] + (refl[0] - centroid[0]) * 0.5,
            centroid[1] + (refl[1] - centroid[1]) * 0.5,
        ];
        let f_contr = f(contr);
        if f_contr < vals[worst] {
            simplex[worst] = contr;
            vals[worst] = f_contr;
            continue;
        }
        let best_point = simplex[best];
        for j in 0..3 {
            if j == best {
                continue;
            }
            simplex[j][0] = best_point[0] + (simplex[j][0] - best_point[0]) * 0.5;
            simplex[j][1] = best_point[1] + (simplex[j][1] - best_point[1]) * 0.5;
            vals[j] = f(simplex[j]);
        }
    }
    let mut best = 0usize;
    for i in 1..3 {
        if vals[i] < vals[best] {
            best = i;
        }
    }
    simplex[best]
}

/// Find the MLE parameters with the numeric simplex method.
fn fit_2_param(
    nll: impl Fn([f64; 2]) -> f64,
    start: [f64; 2],
    steps: [f64; 2],
) -> ([f64; 2], f64) {
    let theta = nelder_mead(&nll, start, steps);
    let val = nll(theta);
    (theta, val)
}

/// Delta-method standard errors from a numeric Hessian of the NLL.
fn hessian_se(nll: impl Fn([f64; 2]) -> f64, theta: [f64; 2]) -> [f64; 2] {
    let f00 = nll(theta);
    let h = 0.05;
    let f10 = nll([theta[0] + h, theta[1]]);
    let f1b = nll([theta[0] - h, theta[1]]);
    let f01 = nll([theta[0], theta[1] + h]);
    let f0b = nll([theta[0], theta[1] - h]);
    let f11 = nll([theta[0] + h, theta[1] + h]);
    let f1b1 = nll([theta[0] + h, theta[1] - h]);
    let f1b01 = nll([theta[0] - h, theta[1] + h]);
    let f1b1b = nll([theta[0] - h, theta[1] - h]);
    let d2_00 = (f10 - 2.0 * f00 + f1b) / (h * h);
    let d2_11 = (f01 - 2.0 * f00 + f0b) / (h * h);
    let d2_01 = (f11 - f1b1 - f1b01 + f1b1b) / (4.0 * h * h);
    let det = d2_00 * d2_11 - d2_01 * d2_01;
    if det <= 0.0 || !det.is_finite() {
        return [f64::NAN, f64::NAN];
    }
    let inv00 = d2_11 / det;
    let inv11 = d2_00 / det;
    [
        inv00.max(0.0).sqrt(),
        inv11.max(0.0).sqrt(),
    ]
}

fn median_of(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 1.0;
    }
    let mut v = values.to_vec();
    v.sort_by(|x, y| x.partial_cmp(y).unwrap());
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// Fit a parametric life model to right-censored observations.
pub fn fit_life_test(dist: LifeTestDist, obs: &[SurvivalObs]) -> Result<LifeFit, String> {
    if obs.is_empty() {
        return Err("no observations".to_string());
    }
    let events = obs.iter().filter(|o| o.event).count();
    if events == 0 {
        return Err("no events to fit".to_string());
    }
    let med = median_of(&obs.iter().map(|o| o.time).collect::<Vec<_>>());

    match dist {
        LifeTestDist::Weibull => {
            let start = [med.ln(), 1.0_f64];
            let (theta, nll) = fit_2_param(|t| nll_weibull(t, obs), start, [0.5, 0.2]);
            let se_raw = hessian_se(|t| nll_weibull(t, obs), theta);
            let eta = theta[0].exp();
            let k = theta[1].exp();
            // se in theta space (ln eta, ln k) -> absolute se for (k, eta)
            let se_k = k * se_raw[1];
            let se_eta = eta * se_raw[0];
            Ok(LifeFit {
                dist,
                param_names: vec!["shape k".to_string(), "scale eta".to_string()],
                params: vec![k, eta],
                se: vec![se_k, se_eta],
                loglik: -nll,
                n: obs.len(),
                events,
            })
        }
        LifeTestDist::Lognormal => {
            let start = [med.ln(), 0.0_f64];
            let (theta, nll) = fit_2_param(|t| nll_lognormal(t, obs), start, [0.5, 0.3]);
            let se_raw = hessian_se(|t| nll_lognormal(t, obs), theta);
            let sigma = theta[1].exp();
            Ok(LifeFit {
                dist,
                param_names: vec!["mu".to_string(), "sigma".to_string()],
                params: vec![theta[0], sigma],
                se: vec![se_raw[0], sigma * se_raw[1]],
                loglik: -nll,
                n: obs.len(),
                events,
            })
        }
        LifeTestDist::Exponential => {
            let sum_t: f64 = obs.iter().map(|o| o.time).sum();
            let lambda = events as f64 / sum_t;
            let ll = events as f64 * lambda.ln() - lambda * sum_t;
            let se_ln = (1.0 / events as f64).sqrt();
            let se = lambda * se_ln;
            Ok(LifeFit {
                dist,
                param_names: vec!["rate lambda".to_string()],
                params: vec![lambda],
                se: vec![se],
                loglik: ll,
                n: obs.len(),
                events,
            })
        }
    }
}

/// Log(time) at survival percentile p with a delta-method standard error.
/// Returns `(ln t, SE(ln t))`.
pub fn life_log_at_p_se(fit: &LifeFit, p: f64) -> (f64, f64) {
    match fit.dist {
        LifeTestDist::Weibull => {
            // ln t = ln eta + ln(-ln p)/k
            let eta = fit.params[1];
            let k = fit.params[0];
            let se_eta = fit.se[1].max(1e-12);
            let se_k = fit.se[0].max(1e-12);
            let log_t = eta.ln() + (-p.ln()).ln() / k;
            let d_d_eta = 1.0 / eta;
            let d_d_k = -(-p.ln()).ln() / (k * k);
            // independent delta method (covariances ignored)
            let var = (d_d_eta * se_eta).powi(2) + (d_d_k * se_k).powi(2);
            (log_t, var.sqrt())
        }
        LifeTestDist::Lognormal => {
            let mu = fit.params[0];
            let sigma = fit.params[1];
            let se_mu = fit.se[0].max(1e-12);
            let se_sigma = fit.se[1].max(1e-12);
            let z = norm_ppf(1.0 - p);
            let log_t = mu + sigma * z;
            let var = se_mu.powi(2) + (z * se_sigma).powi(2);
            (log_t, var.sqrt())
        }
        LifeTestDist::Exponential => {
            let lambda = fit.params[0];
            let se = fit.se[0].max(1e-12);
            let log_t = -p.ln() - lambda.ln();
            let var = (se / lambda).powi(2);
            (log_t, var.sqrt())
        }
    }
}

/// AIC / BIC for a fit (lower is better).
pub fn aic_bic(fit: &LifeFit) -> (f64, f64) {
    let k = fit.dist.param_count() as f64;
    let n = fit.n as f64;
    let aic = 2.0 * k - 2.0 * fit.loglik;
    let bic = k * n.ln() - 2.0 * fit.loglik;
    (aic, bic)
}

/// Indices of fits sorted by AIC (best first).
pub fn rank_by_aic(fits: &[LifeFit]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..fits.len()).collect();
    idx.sort_by(|&i, &j| {
        let (ai, _) = aic_bic(&fits[i]);
        let (aj, _) = aic_bic(&fits[j]);
        ai.partial_cmp(&aj).unwrap()
    });
    idx
}

// ── Cox PH ───────────────────────────────────────────────────────────────

/// Result of a Cox PH fit (single numeric covariate).
#[derive(Debug, Clone)]
pub struct CoxFit {
    /// Estimated coefficient beta for the covariate.
    pub beta: f64,
    /// Standard error of beta.
    pub se: f64,
    /// Hazard ratio = exp(beta).
    pub hr: f64,
    /// 95% CI lower bound for the HR.
    pub hr_lo: f64,
    /// 95% CI upper bound for the HR.
    pub hr_hi: f64,
    /// Concordance (C) index in [0, 1].
    pub c_index: f64,
    /// Number of events used.
    pub events: usize,
}

/// Fit Cox PH with a single numeric covariate by Newton-Raphson on the partial
/// log-likelihood with a numerically estimated information matrix.
pub fn fit_cox(obs: &[CoxObs]) -> Result<CoxFit, String> {
    let events = obs.iter().filter(|o| o.event).count();
    if events == 0 {
        return Err("no events".to_string());
    }
    let times: Vec<f64> = obs.iter().map(|o| o.time).collect();
    let xs: Vec<f64> = obs.iter().map(|o| o.covariate).collect();
    let is_event: Vec<bool> = obs.iter().map(|o| o.event).collect();

    fn partial_ll(beta: f64, times: &[f64], xs: &[f64], is_event: &[bool]) -> f64 {
        let mut ll = 0.0;
        for i in 0..times.len() {
            if !is_event[i] {
                continue;
            }
            let t = times[i];
            let mut sum_risk = 0.0;
            for j in 0..times.len() {
                if times[j] >= t {
                    sum_risk += (beta * xs[j]).exp();
                }
            }
            ll += beta * xs[i] - sum_risk.ln();
        }
        ll
    }

    let mut beta = 0.0_f64;
    let mut se = f64::NAN;
    for _ in 0..80 {
        let ll0 = partial_ll(beta, &times, &xs, &is_event);
        let eps = 1e-4_f64;
        let llp = partial_ll(beta + eps, &times, &xs, &is_event);
        let llm = partial_ll(beta - eps, &times, &xs, &is_event);
        let grad = (llp - llm) / (2.0 * eps);
        let neg_hess = -(llp - 2.0 * ll0 + llm) / (eps * eps);
        if neg_hess <= 0.0 || !neg_hess.is_finite() {
            se = f64::NAN;
            break;
        }
        let step = grad / neg_hess;
        beta += step;
        se = (1.0 / neg_hess).sqrt();
        if step.abs() < 1e-9 {
            break;
        }
    }

    let hr = beta.exp();
    let hr_lo = (beta - 1.959_964 * se).exp();
    let hr_hi = (beta + 1.959_964 * se).exp();

    // Concordance index: pairs where one fails before the other and both times differ.
    let mut concordant = 0usize;
    let mut discordant = 0usize;
    for i in 0..obs.len() {
        for j in 0..obs.len() {
            if i == j {
                continue;
            }
            let a = &obs[i];
            let b = &obs[j];
            if a.event && a.time < b.time && a.covariate != b.covariate {
                if a.covariate > b.covariate {
                    concordant += 1;
                } else {
                    discordant += 1;
                }
            }
        }
    }
    let total = concordant + discordant;
    let c_index = if total == 0 { 0.5 } else { concordant as f64 / total as f64 };

    Ok(CoxFit {
        beta,
        se,
        hr,
        hr_lo,
        hr_hi,
        c_index,
        events,
    })
}

// ── ALT ──────────────────────────────────────────────────────────────────

/// Accelerated-life-test prediction at a use-level stress.
#[derive(Debug, Clone)]
pub struct AltPrediction {
    /// Predicted B10 life at the use-level stress.
    pub predicted_b10: f64,
    /// Acceleration factor relative to the reference stress.
    pub acceleration_factor: f64,
}

/// ALT prediction: log(life) = const - (1/slope) * log(stress).
pub fn alt_predict(
    ref_stress: f64,
    ref_b10: f64,
    slope: f64,
    use_stress: f64,
) -> Option<AltPrediction> {
    if ref_stress <= 0.0 || use_stress <= 0.0 || ref_b10 <= 0.0 || slope <= 0.0 {
        return None;
    }
    let predicted_b10 = ref_b10 * (use_stress / ref_stress).powf(-1.0 / slope);
    let af = ref_b10 / predicted_b10;
    Some(AltPrediction {
        predicted_b10,
        acceleration_factor: af,
    })
}

/// Demo survival data used to render the panel out of the box.
pub fn demo_survival_data() -> Vec<SurvivalObs> {
    let group_a = [
        (12.0, true),
        (18.0, true),
        (25.0, true),
        (30.0, true),
        (40.0, true),
        (55.0, true),
        (70.0, true),
    ];
    let group_b = [
        (8.0, true),
        (11.0, true),
        (14.0, true),
        (20.0, true),
        (15.0, false),
        (24.0, true),
    ];
    let mut v = Vec::new();
    for (t, e) in group_a {
        v.push(SurvivalObs {
            time: t,
            event: e,
            group: "A".to_string(),
        });
    }
    for (t, e) in group_b {
        v.push(SurvivalObs {
            time: t,
            event: e,
            group: "B".to_string(),
        });
    }
    v
}

/// Demo Cox covariate data (stress level as the covariate).
pub fn demo_cox_data() -> Vec<CoxObs> {
    let obs = [
        (45.0, true, 0.9),
        (38.0, true, 1.1),
        (52.0, true, 0.8),
        (33.0, true, 1.2),
        (60.0, true, 0.7),
        (28.0, true, 1.3),
        (71.0, true, 0.6),
        (40.0, false, 1.0),
        (55.0, false, 0.75),
        (31.0, true, 1.15),
    ];
    obs.iter()
        .map(|&(t, e, x)| CoxObs {
            time: t,
            event: e,
            covariate: x,
        })
        .collect()
}

// ── panel state ──────────────────────────────────────────────────────────

/// GUI-agnostic state for the Reliability & Survival panel.
#[derive(Debug, Clone)]
pub struct ReliabilityState {
    /// Active view.
    pub view: ReliabilityView,
    /// Survival observations backing the KM / Life Test views.
    pub survival: Vec<SurvivalObs>,
    /// Cox PH observations.
    pub cox: Vec<CoxObs>,
    /// Selected parametric distribution.
    pub dist: LifeTestDist,
    /// ALT reference stress (units of use stress).
    pub alt_ref_stress: f64,
    /// ALT reference B10 life at the reference stress (numeric).
    pub alt_ref_b10: f64,
    /// ALT acceleration slope `m` (life ∝ stress^(-1/m)).
    pub alt_slope: f64,
    /// ALT use-level stress text input.
    pub alt_current: String,
    /// ALT reference B10 text input.
    pub alt_ref: String,
    /// ALT slope text input.
    pub alt_slope_text: String,
    /// Name of the active time column last loaded via
    /// [`ReliabilityState::load_table_columns`]. `None` means demo preset.
    pub active_source: Option<String>,
    /// Name of the optional active event-indicator column. `None` means none.
    pub active_event_col: Option<String>,
}

impl Default for ReliabilityState {
    fn default() -> Self {
        Self {
            view: ReliabilityView::KmLogRank,
            survival: demo_survival_data(),
            cox: demo_cox_data(),
            dist: LifeTestDist::Weibull,
            alt_ref_stress: 1.0,
            alt_ref_b10: 120.0,
            alt_slope: 2.5,
            alt_current: "1.5".to_string(),
            alt_ref: "120".to_string(),
            alt_slope_text: "2.5".to_string(),
            active_source: None,
            active_event_col: None,
        }
    }
}

// ── active-table binding ─────────────────────────────────────────────────

impl ReliabilityState {
    /// Load an active table time column (plus an optional 0/1 event indicator)
    /// into the KM / Life Test survival inputs.
    ///
    /// Returns `false` (leaving state unchanged) when `times` is empty, any time
    /// is non-finite or <= 0, or the event vector length mismatches the times.
    /// All observations are placed in the single "Table" group; without events
    /// every observation is treated as an event.
    pub fn load_table_columns(
        &mut self,
        time_col: &str,
        times: &[f64],
        events: Option<&[f64]>,
    ) -> bool {
        if times.is_empty() {
            return false;
        }
        if times.iter().any(|t| !t.is_finite() || *t <= 0.0) {
            return false;
        }
        if let Some(ev) = events {
            if ev.len() != times.len() {
                return false;
            }
            if ev.iter().any(|e| !e.is_finite()) {
                return false;
            }
        }
        let obs: Vec<SurvivalObs> = times
            .iter()
            .enumerate()
            .map(|(i, &t)| {
                let event = events.map(|ev| ev[i] > 0.5).unwrap_or(true);
                SurvivalObs {
                    time: t,
                    event,
                    group: "Table".to_string(),
                }
            })
            .collect();
        self.survival = obs;
        self.active_source = Some(time_col.to_string());
        true
    }
}

/// Compact "Data Source" bar above [`show`]. The bar picks between the demo
/// preset and an active Data Table column for Time (with an optional event
/// indicator column); choosing "Demo Preset" resets the panel to demo defaults.
pub fn show_with_table(
    ui: &mut Ui,
    panel: &mut ReliabilityState,
    numeric_cols: &[(String, Vec<f64>)],
) {
    let demo_label = "Demo Preset".to_string();
    let mut picked_time: Option<usize> = None;
    let mut picked_event: Option<usize> = None;
    let current_time = panel.active_source.clone().unwrap_or_else(|| demo_label.clone());
    let current_event = panel
        .active_event_col
        .clone()
        .unwrap_or_else(|| "(none)".to_string());
    ui.horizontal(|ui| {
        ui.label(RichText::new("Data Source:").strong().small());
        ui.label("Time:");
        let current_time_label = current_time.clone();
        egui::ComboBox::from_id_salt("rel_source_time")
            .selected_text(current_time_label.clone())
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(current_time_label == demo_label, &demo_label)
                    .clicked()
                {
                    picked_time = Some(0);
                }
                for (i, (name, _)) in numeric_cols.iter().enumerate() {
                    if ui.selectable_label(current_time_label == *name, name).clicked() {
                        picked_time = Some(i + 1);
                    }
                }
            });
        ui.label("Events:");
        let current_event_label = current_event.clone();
        egui::ComboBox::from_id_salt("rel_source_event")
            .selected_text(current_event_label.clone())
            .show_ui(ui, |ui| {
                if ui.selectable_label(current_event_label == "(none)", "(none)").clicked() {
                    picked_event = Some(0);
                }
                for (i, (name, _)) in numeric_cols.iter().enumerate() {
                    if ui.selectable_label(current_event_label == *name, name).clicked() {
                        picked_event = Some(i + 1);
                    }
                }
            });
    });

    let reload_with_current = |panel: &mut ReliabilityState| {
        if let Some(time_name) = panel.active_source.clone() {
            if let Some((_, times)) = numeric_cols.iter().find(|(n, _)| n == &time_name) {
                let events: Option<&[f64]> = panel
                    .active_event_col
                    .as_ref()
                    .and_then(|ev_name| numeric_cols.iter().find(|(n, _)| n == ev_name))
                    .map(|(_, v)| v.as_slice());
                panel.load_table_columns(&time_name, times, events);
            }
        }
    };

    if let Some(i) = picked_time {
        if i == 0 {
            *panel = ReliabilityState::default();
        } else if let Some((name, times)) = numeric_cols.get(i - 1) {
            let events = panel
                .active_event_col
                .as_ref()
                .and_then(|ev_name| numeric_cols.iter().find(|(n, _)| n == ev_name))
                .map(|(_, v)| v.as_slice());
            panel.load_table_columns(name, times, events);
            if panel.active_source.is_none() {
                // load_table_columns rejected; leave active_source untouched.
            }
        }
    }
    if let Some(i) = picked_event {
        let new_event_name = if i == 0 {
            None
        } else {
            numeric_cols.get(i - 1).map(|(n, _)| n.clone())
        };
        panel.active_event_col = new_event_name;
        reload_with_current(panel);
    }
    show(ui, panel);
}

// ── rendering ────────────────────────────────────────────────────────────

const COLOR_A: Color32 = Color32::from_rgb(0x2B, 0x4C, 0x9A);
const COLOR_B: Color32 = Color32::from_rgb(0xC0, 0x47, 0x2B);

/// Render the whole panel (view tabs + active view) into `ui`.
pub fn show(ui: &mut Ui, state: &mut ReliabilityState) {
    ui.heading("Reliability & Survival");
    ui.separator();

    ui.horizontal(|ui| {
        for view in ReliabilityView::ALL {
            let active = state.view == view;
            if ui.selectable_label(active, view.label()).clicked() {
                state.view = view;
            }
        }
    });
    ui.separator();

    match state.view {
        ReliabilityView::KmLogRank => render_km(ui, state),
        ReliabilityView::LifeTest => render_life_test(ui, state),
        ReliabilityView::CoxAlt => render_cox_alt(ui, state),
    }
}

fn render_km(ui: &mut Ui, state: &ReliabilityState) {
    ui.label("Kaplan-Meier survival curves and Log-Rank test");
    let mut groups: Vec<String> = state.survival.iter().map(|o| o.group.clone()).collect();
    groups.sort();
    groups.dedup();

    let mut curves = Vec::new();
    for g in &groups {
        let obs: Vec<SurvivalObs> = state.survival.iter().filter(|o| &o.group == g).cloned().collect();
        curves.push((g.clone(), km_curve(&obs)));
    }

    let mut any_points = false;
    let km_h = (ui.available_height() * 0.56).clamp(220.0, 680.0);
    Plot::new("km_plot")
        .height(km_h)
        .include_y(0.0)
        .include_y(1.0)
        .show(ui, |plot_ui| {
            for (gi, (g, curve)) in curves.iter().enumerate() {
                let color = if gi % 2 == 0 { COLOR_A } else { COLOR_B };
                let poly: Vec<[f64; 2]> = curve.polyline.iter().map(|&(t, s)| [t, s]).collect();
                if !poly.is_empty() {
                    any_points = true;
                    let line = Line::new(poly).stroke(egui::Stroke::new(2.0_f32, color)).name(g.clone());
                    plot_ui.line(line);
                }
                let cen: Vec<[f64; 2]> = curve.censored.iter().map(|&(t, s)| [t, s]).collect();
                if !cen.is_empty() {
                    any_points = true;
                    let pts = Points::new(cen)
                        .shape(MarkerShape::Plus)
                        .radius(4.0_f32)
                        .color(color)
                        .name(format!("{g} (+)"));
                    plot_ui.points(pts);
                }
            }
        });

    if !any_points {
        ui.weak("(no data)");
    }

    ui.label(RichText::new("Median survival by group").strong());
    egui::Grid::new("km_median_grid")
        .striped(true)
        .show(ui, |ui| {
            ui.strong("Group");
            ui.strong("n");
            ui.strong("Events");
            ui.strong("Median");
            ui.end_row();
            for (g, curve) in &curves {
                ui.label(g);
                ui.label(format!("{}", curve.n));
                ui.label(format!("{}", curve.events));
                ui.label(
                    curve
                        .median
                        .map(|m| format!("{m:.2}"))
                        .unwrap_or_else(|| "not reached".to_string()),
                );
                ui.end_row();
            }
        });

    if groups.len() >= 2 {
        let a: Vec<SurvivalObs> = state.survival.iter().filter(|o| o.group == groups[0]).cloned().collect();
        let b: Vec<SurvivalObs> = state.survival.iter().filter(|o| o.group == groups[1]).cloned().collect();
        let (chi2, p) = log_rank_p(&a, &b);
        ui.label(format!(
            "Log-Rank ({} vs {}): chi2 = {chi2:.3}, p = {p:.4}",
            groups[0], groups[1]
        ));
    } else {
        ui.weak("Log-Rank needs at least two groups");
    }
}

fn render_life_test(ui: &mut Ui, state: &mut ReliabilityState) {
    ui.label("Parametric Life Test (MLE)");
    egui::ComboBox::from_id_salt("life_test_dist")
        .selected_text(state.dist.label())
        .show_ui(ui, |ui| {
            for d in LifeTestDist::ALL {
                if ui.selectable_label(state.dist == d, d.label()).clicked() {
                    state.dist = d;
                }
            }
        });

    let fits: Vec<LifeFit> = LifeTestDist::ALL
        .iter()
        .filter_map(|&d| fit_life_test(d, &state.survival).ok())
        .collect();

    ui.label(RichText::new("AIC / BIC ranking (lower is better)").strong());
    egui::Grid::new("life_test_aic")
        .striped(true)
        .show(ui, |ui| {
            ui.strong("Rank");
            ui.strong("Distribution");
            ui.strong("AIC");
            ui.strong("BIC");
            ui.end_row();
            let ranking = rank_by_aic(&fits);
            for (rank_i, &fit_i) in ranking.iter().enumerate() {
                let fit = &fits[fit_i];
                let (aic, bic) = aic_bic(fit);
                ui.label(format!("{}", rank_i + 1));
                ui.label(fit.dist.label());
                ui.label(format!("{aic:.2}"));
                ui.label(format!("{bic:.2}"));
                ui.end_row();
            }
        });

    if let Some(fit) = fits.iter().find(|f| f.dist == state.dist) {
        ui.label(RichText::new("Fitted parameters").strong());
        egui::Grid::new("life_test_params")
            .striped(true)
            .show(ui, |ui| {
                ui.strong("Parameter");
                ui.strong("Estimate");
                ui.strong("SE");
                ui.end_row();
                for (i, name) in fit.param_names.iter().enumerate() {
                    ui.label(name);
                    ui.label(format!("{:.4}", fit.params[i]));
                    ui.label(if fit.se[i].is_finite() {
                        format!("{:.4}", fit.se[i])
                    } else {
                        "n/a".to_string()
                    });
                    ui.end_row();
                }
            });

        ui.label(RichText::new("B10 / B50 / B90 life (95% CI)").strong());
        egui::Grid::new("life_test_b")
            .striped(true)
            .show(ui, |ui| {
                ui.strong("Point");
                ui.strong("Life");
                ui.strong("95% CI");
                ui.end_row();
                for (label, p) in [("B10", 0.10), ("B50", 0.50), ("B90", 0.90)] {
                    let (log_t, se_log) = life_log_at_p_se(fit, p);
                    let t = log_t.exp();
                    let lo = (log_t - 1.959_964 * se_log).exp();
                    let hi = (log_t + 1.959_964 * se_log).exp();
                    ui.label(label);
                    ui.label(format!("{t:.2}"));
                    ui.label(format!("[{lo:.2}, {hi:.2}]"));
                    ui.end_row();
                }
            });
    } else {
        ui.weak("No fit available for this distribution");
    }
}

fn render_cox_alt(ui: &mut Ui, state: &mut ReliabilityState) {
    ui.label("Cox PH & ALT");

    if let Ok(fit) = fit_cox(&state.cox) {
        ui.label(RichText::new("Cox PH (stress as the covariate)").strong());
        egui::Grid::new("cox_hr_grid")
            .striped(true)
            .show(ui, |ui| {
                ui.strong("Covariate");
                ui.strong("HR");
                ui.strong("95% CI");
                ui.end_row();
                ui.label("stress");
                ui.label(format!("{:.3}", fit.hr));
                let ci = if fit.se.is_finite() {
                    format!("[{:.3}, {:.3}]", fit.hr_lo, fit.hr_hi)
                } else {
                    "n/a".to_string()
                };
                ui.label(ci);
                ui.end_row();
            });
        ui.label(format!("C-index (concordance): {:.3}", fit.c_index));
        ui.label(format!("beta = {:.4}, events = {}", fit.beta, fit.events));
    } else {
        ui.weak("Cox PH fit unavailable");
    }

    ui.separator();
    ui.label(RichText::new("ALT — use-stress input").strong());
    ui.label("Reference (used for the ALT extrapolation):");
    ui.horizontal(|ui| {
        ui.label("ref stress:");
        ui.add(egui::DragValue::new(&mut state.alt_ref_stress).speed(0.01));
    });
    ui.horizontal(|ui| {
        ui.label("ref B10 life (text):");
        ui.text_edit_singleline(&mut state.alt_ref);
    });
    ui.horizontal(|ui| {
        ui.label("slope (text):");
        ui.text_edit_singleline(&mut state.alt_slope_text);
    });
    ui.horizontal(|ui| {
        ui.label("use stress:");
        ui.text_edit_singleline(&mut state.alt_current);
    });

    let alt_ref = state.alt_ref.trim().parse::<f64>().ok();
    let alt_slope = state.alt_slope_text.trim().parse::<f64>().ok();
    let use_stress = state.alt_current.trim().parse::<f64>().ok();

    if let (Some(r), Some(m), Some(use_s)) = (alt_ref, alt_slope, use_stress) {
        state.alt_ref_b10 = r;
        state.alt_slope = m;
        if let Some(pred) = alt_predict(state.alt_ref_stress, r, m, use_s) {
            ui.separator();
            ui.label(RichText::new("Prediction").strong());
            ui.label(format!(
                "Predicted B10 life at stress {use_s:.3}: {:.2}",
                pred.predicted_b10
            ));
            ui.label(format!(
                "Acceleration factor (AF = life_ref / life_use): {:.3}",
                pred.acceleration_factor
            ));
        } else {
            ui.weak("Invalid ALT parameters");
        }
    } else {
        ui.weak("Invalid ALT numeric input");
    }
}

// ── tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(ctx: &egui::Context, state: &mut ReliabilityState, tick: f64) {
        let screen = egui::vec2(1024.0, 900.0);
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen)),
            time: Some(tick),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, state));
        });
    }

    #[test]
    fn km_curve_median_and_polyline() {
        let obs = vec![
            SurvivalObs { time: 10.0, event: true, group: "A".to_string() },
            SurvivalObs { time: 20.0, event: true, group: "A".to_string() },
            SurvivalObs { time: 30.0, event: true, group: "A".to_string() },
            SurvivalObs { time: 40.0, event: false, group: "A".to_string() },
        ];
        let curve = km_curve(&obs);
        assert_eq!(curve.events, 3);
        assert_eq!(curve.n, 4);
        // median: S at 10 = 0.75, S at 20 = 0.5, S at 30 = 0.333 -> median 20
        assert_eq!(curve.median, Some(20.0));
        assert!(curve.polyline.first().map(|p| p.0) == Some(0.0));
        assert_eq!(curve.censored.len(), 1);
        assert_eq!(curve.censored[0].0, 40.0);
    }

    #[test]
    fn km_censored_marker_at_group_time() {
        let obs = vec![
            SurvivalObs { time: 5.0, event: false, group: "A".to_string() },
            SurvivalObs { time: 10.0, event: true, group: "A".to_string() },
        ];
        let curve = km_curve(&obs);
        assert_eq!(curve.censored.len(), 1);
        assert_eq!(curve.censored[0].0, 5.0);
    }

    #[test]
    fn log_rank_p_between_clearly_separated_groups() {
        let a = vec![
            SurvivalObs { time: 50.0, event: true, group: "A".to_string() },
            SurvivalObs { time: 60.0, event: true, group: "A".to_string() },
            SurvivalObs { time: 70.0, event: true, group: "A".to_string() },
        ];
        let b = vec![
            SurvivalObs { time: 5.0, event: true, group: "B".to_string() },
            SurvivalObs { time: 6.0, event: true, group: "B".to_string() },
            SurvivalObs { time: 7.0, event: true, group: "B".to_string() },
        ];
        let (chi2, p) = log_rank_p(&a, &b);
        assert!(chi2 > 3.0, "chi2 = {chi2}");
        assert!(p < 0.05, "p = {p}");
    }

    #[test]
    fn exponential_fit_recovers_rate() {
        let times = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let obs = times
            .iter()
            .map(|&t| SurvivalObs { time: t, event: true, group: "A".to_string() })
            .collect::<Vec<_>>();
        let fit = fit_life_test(LifeTestDist::Exponential, &obs).unwrap();
        assert_eq!(fit.events, 6);
        // lambda = events / sum(t) = 6 / 21
        assert!((fit.params[0] - 6.0 / 21.0).abs() < 1e-10);
    }

    #[test]
    fn weibull_fit_recovers_scale() {
        // deterministic sine-wave-free recovery: simulate known data
        let mut obs = Vec::new();
        let eta = 10.0_f64;
        let k = 1.5_f64;
        let rng_seed = 0x1234_5678_9abc_def0_u64;
        // deterministic pseudo-random times from a simple LCG
        let mut state = rng_seed;
        fn next(state: &mut u64) -> f64 {
            *state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((*state >> 11) as f64) / (1u64 << 53) as f64
        }
        for _ in 0..200 {
            let u = next(&mut state).max(1e-12);
            // inverse-CDF transform: t = eta * (-ln(u))^(1/k)
            let t = eta * (-u.ln()).powf(1.0 / k);
            obs.push(SurvivalObs { time: t, event: true, group: "A".to_string() });
        }
        let fit = fit_life_test(LifeTestDist::Weibull, &obs).unwrap();
        assert!((fit.params[1] - eta).abs() < 1.5, "eta = {}", fit.params[1]);
        assert!((fit.params[0] - k).abs() < 0.4, "k = {}", fit.params[0]);
    }

    #[test]
    fn aic_bic_ranking_orders_fits() {
        let obs = demo_survival_data();
        let fits: Vec<LifeFit> = LifeTestDist::ALL
            .iter()
            .filter_map(|&d| fit_life_test(d, &obs).ok())
            .collect();
        assert!(fits.len() >= 2);
        let ranking = rank_by_aic(&fits);
        let (ai, _) = aic_bic(&fits[ranking[0]]);
        for &i in &ranking[1..] {
            let (aj, _) = aic_bic(&fits[i]);
            assert!(ai <= aj, "AIC ordering broken");
        }
    }

    #[test]
    fn cox_fit_recovers_direction_of_hr() {
        let obs = demo_cox_data();
        let fit = fit_cox(&obs).unwrap();
        // covariate stress: higher stress -> earlier failure -> HR > 1
        assert!(fit.hr > 1.0, "hr = {}", fit.hr);
        assert!(fit.c_index > 0.5 && fit.c_index <= 1.0);
        assert!(fit.hr_lo <= fit.hr && fit.hr <= fit.hr_hi);
    }

    #[test]
    fn alt_prediction_math() {
        let pred = alt_predict(1.0, 100.0, 2.5, 2.0).unwrap();
        // (2.0)^(-1/2.5) = 2^(-0.4)
        let expected = 100.0 * 2.0_f64.powf(-0.4);
        assert!((pred.predicted_b10 - expected).abs() < 1e-6);
        assert!((pred.acceleration_factor - 2.0_f64.powf(0.4)).abs() < 1e-6);
    }

    #[test]
    fn norm_ppf_round_trip() {
        for p in [0.01, 0.1, 0.5, 0.9, 0.975, 0.99] {
            let x = norm_ppf(p);
            assert!((norm_cdf(x) - p).abs() < 1e-6, "p={p} -> x={x}");
        }
    }

    #[test]
    fn headless_frame_km_view_renders() {
        let ctx = egui::Context::default();
        let mut state = ReliabilityState::default();
        state.view = ReliabilityView::KmLogRank;
        frame(&ctx, &mut state, 0.0);
    }

    #[test]
    fn headless_frame_life_test_view_renders() {
        let ctx = egui::Context::default();
        let mut state = ReliabilityState::default();
        state.view = ReliabilityView::LifeTest;
        for _ in 0..2 {
            frame(&ctx, &mut state, 0.0);
            frame(&ctx, &mut state, 0.1);
        }
    }

    #[test]
    fn headless_frame_cox_alt_view_renders() {
        let ctx = egui::Context::default();
        let mut state = ReliabilityState::default();
        state.view = ReliabilityView::CoxAlt;
        frame(&ctx, &mut state, 0.0);
    }

    #[test]
    fn headless_frame_all_views_render() {
        let ctx = egui::Context::default();
        let mut state = ReliabilityState::default();
        for view in ReliabilityView::ALL {
            state.view = view;
            frame(&ctx, &mut state, 0.0);
        }
    }
    #[test]
    fn load_table_columns_loads_survival_inputs() {
        let mut state = ReliabilityState::default();
        let times = vec![10.0, 20.0, 30.0, 40.0, 50.0, 60.0];
        let events = vec![1.0, 1.0, 0.0, 1.0, 1.0, 0.0];
        assert!(state.load_table_columns("time_col", &times, Some(&events)));
        assert_eq!(state.survival.len(), 6);
        assert!(state.survival[0].event);
        assert!(!state.survival[2].event);
        assert!(state.survival.iter().all(|o| o.group == "Table"));
        assert_eq!(state.active_source.as_deref(), Some("time_col"));
        // No events: all treated as events.
        assert!(state.load_table_columns("time_col", &times, None));
        assert!(state.survival.iter().all(|o| o.event));
        // Invalid loads are rejected and leave state unchanged.
        let before = state.survival.clone();
        assert!(!state.load_table_columns("bad", &[0.0, 1.0], None));
        assert!(!state.load_table_columns("bad", &times, Some(&events[..3])));
        assert_eq!(state.survival.len(), before.len());
        assert!(state.survival[0].time != 0.0);
    }

    #[test]
    fn show_with_table_renders_source_bar_and_panel() {
        let ctx = egui::Context::default();
        let mut state = ReliabilityState::default();
        let cols = vec![
            ("times".to_string(), vec![10.0, 20.0, 30.0, 40.0, 50.0, 60.0]),
            ("events".to_string(), vec![1.0, 0.0, 1.0, 1.0, 0.0, 1.0]),
        ];
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1024.0, 900.0))),
            time: Some(0.0),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show_with_table(ui, &mut state, &cols));
        });
        assert_eq!(state.active_source, None);
        assert!(!state.survival.is_empty());
    }
}
