//! Nonparametric survival analysis (GPL-3.0-or-later).
//!
//! Implements the classical right-censored methods:
//! - `kaplan_meier`: product-limit survival estimate, n_at_risk / n_events /
//!   n_censored at each distinct event time, Greenwood SE, log-log transformed
//!   95% pointwise confidence interval bounded in [0, 1], and median / Q1 / Q3
//!   survival times with Brookmeyer-Crowley-style intervals (log-log band on
//!   S(t) inverted onto the time axis).
//! - `nelson_aalen`: cumulative hazard estimate with Aalen variance SE.
//! - `log_rank_test` / `wilcoxon_breslow_test`: k-group (k >= 2) contrasts
//!   with exact observed/expected counts per group, a variance-covariance
//!   matrix (faer Cholesky), chi-square statistic with df = k - 1 and
//!   right-tail p-value from statrs.
//!
//! Conventions:
//! - Only `Uncensored` (event) and `RightCensored` observations are used;
//!   `LeftCensored` / `IntervalCensored` observations are rejected with
//!   `InvalidInput` (interval-censored survival analysis is out of scope).
//! - At each distinct event time t, n_at_risk = number of observations with
//!   time >= t; n_events = events at t; n_censored = right-censored at t.
//! - Censor weights are validated for finiteness but not applied.
//! - Censored observations at exactly t count in the at-risk set at t and
//!   reduce the at-risk set for later event times.
//! - For the k-group tests, the covariance matrix is built over all groups;
//!   the chi-square statistic is computed from the full-rank (k-1) submatrix
//!   after dropping the last (sorted) group, with df = k - 1.

use statrs::distribution::{ChiSquared, ContinuousCDF};

use leap_core::{CensorKind, CensoredObs, LeapError};

use faer::dyn_stack::{MemBuffer, MemStack, StackReq};
use faer::linalg::cholesky::llt::factor::{cholesky_in_place, LltRegularization};
use faer::linalg::cholesky::llt::inverse::{inverse as cholesky_inverse, inverse_scratch};
use faer::linalg::cholesky::llt::factor::cholesky_in_place_scratch;
use faer::reborrow::*;
use faer::{Mat, Par, Spec};

const Z_95: f64 = 1.959_963_984_540_054; // Phi^{-1}(0.975)

// ---------------------------------------------------------------------------
// Input validation & shared statistics
// ---------------------------------------------------------------------------

fn check_observations(obs: &[CensoredObs], name: &str) -> Result<(), LeapError> {
    if obs.is_empty() {
        return Err(LeapError::InsufficientData(format!("{name}: no observations")));
    }
    for o in obs {
        if !o.time.is_finite() {
            return Err(LeapError::InvalidInput(format!("{name}: time must be finite")));
        }
        if !o.weight.is_finite() {
            return Err(LeapError::InvalidInput(format!("{name}: weight must be finite")));
        }
        match o.censor {
            CensorKind::Uncensored | CensorKind::RightCensored => {}
            CensorKind::LeftCensored | CensorKind::IntervalCensored { .. } => {
                return Err(LeapError::InvalidInput(format!(
                    "{name}: only uncensored / right-censored observations are supported"
                )));
            }
        }
    }
    Ok(())
}

/// Per-distinct-event-time counts shared by `kaplan_meier` and `nelson_aalen`.
struct EventTimeStats {
    times: Vec<f64>,
    at_risk: Vec<usize>,
    events: Vec<usize>,
    censored: Vec<usize>,
}

fn event_time_stats(obs: &[CensoredObs]) -> EventTimeStats {
    let mut times: Vec<f64> = obs
        .iter()
        .filter(|o| o.censor == CensorKind::Uncensored)
        .map(|o| o.time)
        .collect();
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    times.dedup();

    let mut at_risk = Vec::with_capacity(times.len());
    let mut events = Vec::with_capacity(times.len());
    let mut censored = Vec::with_capacity(times.len());
    for &t in &times {
        at_risk.push(obs.iter().filter(|o| o.time >= t).count());
        events.push(
            obs.iter()
                .filter(|o| o.time == t && o.censor == CensorKind::Uncensored)
                .count(),
        );
        censored.push(
            obs.iter()
                .filter(|o| o.time == t && o.censor == CensorKind::RightCensored)
                .count(),
        );
    }
    EventTimeStats { times, at_risk, events, censored }
}

/// Accumulated Greenwood sum over events <= i (infinite if any time with
/// n == d occurs, i.e. all remaining at-risk observations evented).
fn greenwood_sum_upto(stats: &EventTimeStats, upto: usize) -> f64 {
    let mut sum = 0.0;
    for j in 0..=upto {
        let n = stats.at_risk[j];
        let d = stats.events[j];
        if n > 0 && n > d {
            sum += d as f64 / (n as f64 * (n - d) as f64);
        } else if n > 0 && n == d {
            return f64::INFINITY;
        }
    }
    sum
}

// ---------------------------------------------------------------------------
// Kaplan-Meier
// ---------------------------------------------------------------------------

/// Quantile-time estimate (time at which S(time) <= q) with Brookmeyer-Crowley CI.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct QuantileTime {
    /// Time where S first <= q (`None` if never reached).
    pub time: Option<f64>,
    /// Lower time bound of the CI (`None` if undefined).
    pub lower: Option<f64>,
    /// Upper time bound of the CI (`None` if never reached).
    pub upper: Option<f64>,
}

/// Result of a Kaplan-Meier fit.
#[derive(Debug, Clone)]
pub struct KaplanMeierResult {
    /// Distinct event times.
    pub times: Vec<f64>,
    /// Product-limit survival S(t) at each distinct event time.
    pub survival: Vec<f64>,
    /// Greenwood standard error of S(t).
    pub se: Vec<f64>,
    /// Log-log 95% CI lower bound (bounded in [0, 1]).
    pub ci_lower: Vec<f64>,
    /// Log-log 95% CI upper bound (bounded in [0, 1]).
    pub ci_upper: Vec<f64>,
    /// Number at risk at each distinct event time.
    pub at_risk: Vec<usize>,
    /// Number of events at each distinct event time.
    pub events: Vec<usize>,
    /// Number censored at each distinct event time.
    pub censored: Vec<usize>,
    /// (time, lower, upper) at S = 0.5 (median).
    pub median: QuantileTime,
    /// (time, lower, upper) at S = 0.75 (Q1).
    pub q1: QuantileTime,
    /// (time, lower, upper) at S = 0.25 (Q3).
    pub q3: QuantileTime,
}

/// Log-log transformed 95% CI for S, bounded in [0, 1].
fn log_log_ci(s: f64, greenwood_sum: f64) -> (f64, f64) {
    if s <= 0.0 || s >= 1.0 || !greenwood_sum.is_finite() || greenwood_sum <= 0.0 {
        return (0.0, 1.0);
    }
    let log_s = s.ln();
    if log_s == 0.0 {
        return (0.0, 1.0);
    }
    let theta = (-log_s).ln();
    let var_theta = greenwood_sum / (log_s * log_s);
    if !var_theta.is_finite() || var_theta <= 0.0 {
        return (0.0, 1.0);
    }
    let se_theta = var_theta.sqrt();
    let theta_lo = theta - Z_95 * se_theta;
    let theta_hi = theta + Z_95 * se_theta;
    // S = exp(-exp(theta)); smaller theta => larger S.
    let s_hi = (-(theta_lo).exp()).exp().clamp(0.0, 1.0);
    let s_lo = (-(theta_hi).exp()).exp().clamp(0.0, 1.0);
    (s_lo.min(s_hi), s_hi.max(s_lo))
}

/// Quantile time with Brookmeyer-Crowley-style CI (log-log band on S inverted
/// onto the time axis).
fn quantile_time(stats: &EventTimeStats, survival: &[f64], q: f64) -> QuantileTime {
    let mut t_q: Option<f64> = None;
    let mut idx: Option<usize> = None;
    for (i, &s) in survival.iter().enumerate() {
        if s <= q {
            t_q = Some(stats.times[i]);
            idx = Some(i);
            break;
        }
    }
    let Some(t_q) = t_q else {
        return QuantileTime::default();
    };
    let i = idx.unwrap();

    let ci = log_log_ci(survival[i], greenwood_sum_upto(stats, i));
    let (lo, hi) = ci;

    // Lower time bound: first time with S <= hi (earlier crossing => smaller time).
    let lower = if hi >= 1.0 {
        Some(0.0)
    } else {
        let mut found = None;
        for (j, &sj) in survival.iter().enumerate() {
            if sj <= hi {
                found = Some(stats.times[j]);
                break;
            }
        }
        found
    };
    // Upper time bound: first time with S <= lo.
    let upper = if lo <= 0.0 {
        None
    } else {
        let mut found = None;
        for (j, &sj) in survival.iter().enumerate() {
            if sj <= lo {
                found = Some(stats.times[j]);
                break;
            }
        }
        found
    };

    QuantileTime { time: Some(t_q), lower, upper }
}

/// Compute the Kaplan-Meier estimate with CIs and median / Q1 / Q3 times.
pub fn kaplan_meier(obs: &[CensoredObs]) -> Result<KaplanMeierResult, LeapError> {
    check_observations(obs, "kaplan_meier")?;

    let stats = event_time_stats(obs);
    if stats.times.is_empty() {
        return Err(LeapError::InsufficientData(
            "kaplan_meier: no observed events".to_string(),
        ));
    }

    let mut survival = Vec::with_capacity(stats.times.len());
    let mut se = Vec::with_capacity(stats.times.len());
    let mut ci_lower = Vec::with_capacity(stats.times.len());
    let mut ci_upper = Vec::with_capacity(stats.times.len());

    let mut s = 1.0;
    for i in 0..stats.times.len() {
        let n = stats.at_risk[i];
        let d = stats.events[i];
        if n > 0 && d > 0 {
            s *= 1.0 - d as f64 / n as f64;
        }
        let acc = greenwood_sum_upto(&stats, i);
        let var_s = s * s * acc;
        let se_s = if var_s.is_finite() { var_s.sqrt() } else { f64::INFINITY };
        let (lo, hi) = log_log_ci(s, acc);
        survival.push(s);
        se.push(se_s);
        ci_lower.push(lo);
        ci_upper.push(hi);
    }

    let median = quantile_time(&stats, &survival, 0.5);
    let q1 = quantile_time(&stats, &survival, 0.75);
    let q3 = quantile_time(&stats, &survival, 0.25);

    Ok(KaplanMeierResult {
        times: stats.times.clone(),
        survival,
        se,
        ci_lower,
        ci_upper,
        at_risk: stats.at_risk.clone(),
        events: stats.events.clone(),
        censored: stats.censored.clone(),
        median,
        q1,
        q3,
    })
}

// ---------------------------------------------------------------------------
// Nelson-Aalen
// ---------------------------------------------------------------------------

/// Result of a Nelson-Aalen cumulative hazard estimate.
#[derive(Debug, Clone)]
pub struct NelsonAalenResult {
    pub times: Vec<f64>,
    /// Cumulative hazard H(t) at each distinct event time.
    pub hazard: Vec<f64>,
    /// Aalen variance standard error of H(t).
    pub se: Vec<f64>,
    pub at_risk: Vec<usize>,
    pub events: Vec<usize>,
}

/// Compute the Nelson-Aalen cumulative hazard estimate.
pub fn nelson_aalen(obs: &[CensoredObs]) -> Result<NelsonAalenResult, LeapError> {
    check_observations(obs, "nelson_aalen")?;

    let stats = event_time_stats(obs);
    if stats.times.is_empty() {
        return Err(LeapError::InsufficientData(
            "nelson_aalen: no observed events".to_string(),
        ));
    }

    let mut hazard = Vec::with_capacity(stats.times.len());
    let mut se = Vec::with_capacity(stats.times.len());
    let mut h = 0.0;
    let mut var_h = 0.0;
    for i in 0..stats.times.len() {
        let n = stats.at_risk[i];
        let d = stats.events[i];
        if n > 0 && d > 0 {
            h += d as f64 / n as f64;
            if n > d {
                var_h += d as f64 / (n as f64 * (n - d) as f64);
            } else if n == d {
                var_h = f64::INFINITY;
            }
        }
        hazard.push(h);
        se.push(if var_h.is_finite() { var_h.sqrt() } else { f64::INFINITY });
    }

    Ok(NelsonAalenResult {
        times: stats.times,
        hazard,
        se,
        at_risk: stats.at_risk,
        events: stats.events,
    })
}

// ---------------------------------------------------------------------------
// Log-rank / Wilcoxon (Breslow) k-group tests
// ---------------------------------------------------------------------------

/// Result of a k-group log-rank / Wilcoxon test.
#[derive(Debug, Clone)]
pub struct GroupTestResult {
    /// Sorted group names.
    pub groups: Vec<String>,
    /// Observed events per group.
    pub observed: Vec<f64>,
    /// Expected events per group.
    pub expected: Vec<f64>,
    /// Variance-covariance matrix (k x k) over all groups.
    pub covariance: Vec<Vec<f64>>,
    /// Number of degrees of freedom (k - 1).
    pub df: usize,
    /// Chi-square statistic.
    pub chi2: f64,
    /// Right-tail p-value.
    pub p_value: f64,
}

fn collect_groups(obs: &[CensoredObs]) -> Result<Vec<String>, LeapError> {
    let mut groups: Vec<String> = Vec::new();
    for o in obs {
        match &o.group {
            Some(g) => {
                if !groups.contains(g) {
                    groups.push(g.clone());
                }
            }
            None => {
                return Err(LeapError::InvalidInput(
                    "log_rank_test/wilcoxon_breslow_test: every observation must carry a group".to_string(),
                ));
            }
        }
    }
    groups.sort();
    Ok(groups)
}

fn obs_index(o: &CensoredObs, groups: &[String]) -> usize {
    let g = o.group.as_ref().unwrap();
    groups.iter().position(|x| x == g).unwrap()
}

struct GroupAcc {
    observed: Vec<f64>,
    expected: Vec<f64>,
    cov: Vec<Vec<f64>>,
}

/// Accumulate observed/expected and covariance.
///
/// `breslow` selects Breslow's half-adjusted at-risk counts n_i(t) - d_i(t)/2
/// vs. plain log-rank counts n_i(t).
fn accumulate(obs: &[CensoredObs], groups: &[String], breslow: bool) -> GroupAcc {
    let k = groups.len();
    let mut observed = vec![0.0; k];
    let mut expected = vec![0.0; k];
    let mut cov = vec![vec![0.0; k]; k];

    let mut times: Vec<f64> = obs
        .iter()
        .filter(|o| o.censor == CensorKind::Uncensored)
        .map(|o| o.time)
        .collect();
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    times.dedup();

    for &t in &times {
        let mut at_risk = vec![0.0; k];
        let mut events = vec![0usize; k];
        let mut total_events = 0usize;
        for o in obs {
            let gi = obs_index(o, groups);
            if o.time >= t {
                at_risk[gi] += 1.0;
            }
            if o.time == t && o.censor == CensorKind::Uncensored {
                events[gi] += 1;
                total_events += 1;
            }
        }
        if breslow {
            for i in 0..k {
                at_risk[i] -= events[i] as f64 * 0.5;
            }
        }
        let total_at_risk: f64 = at_risk.iter().sum();
        if total_at_risk <= 0.0 {
            continue;
        }
        for i in 0..k {
            let p_i = at_risk[i] / total_at_risk;
            expected[i] += total_events as f64 * p_i;
            observed[i] += events[i] as f64;
        }
        if total_at_risk - 1.0 > 1e-12 {
            let denom = total_at_risk * total_at_risk * (total_at_risk - 1.0);
            for i in 0..k {
                for j in 0..k {
                    let delta_term = if i == j { total_at_risk } else { 0.0 };
                    let numer = total_events as f64
                        * at_risk[i]
                        * (delta_term - at_risk[j])
                        * (total_at_risk - total_events as f64);
                    cov[i][j] += numer / denom;
                }
            }
        }
    }

    GroupAcc { observed, expected, cov }
}

fn tail_p_value(df: usize, chi2: f64) -> f64 {
    let dist = ChiSquared::new(df as f64).expect("df is positive");
    let p = 1.0 - dist.cdf(chi2);
    p.clamp(0.0, 1.0)
}

/// Finish the k-group test: invert the full-rank (k-1) covariance submatrix
/// (drop the last group) via faer Cholesky and form chi2 = delta^T V^{-1} delta.
fn finish_test(groups: Vec<String>, acc: &GroupAcc, df: usize) -> Result<GroupTestResult, LeapError> {
    let k = groups.len();
    let m = k - 1;
    let mut v = Mat::zeros(m, m);
    for i in 0..m {
        for j in 0..m {
            v[(i, j)] = acc.cov[i][j];
        }
    }
    let mut delta = vec![0.0; m];
    for i in 0..m {
        delta[i] = acc.observed[i] - acc.expected[i];
    }

    let params = Spec::default();
    let mut mem = MemBuffer::new(StackReq::any_of(&[
        cholesky_in_place_scratch::<f64>(m, Par::Seq, params),
        inverse_scratch::<f64>(m, Par::Seq),
    ]));
    let mut stack = MemStack::new(&mut mem);

    cholesky_in_place(v.rb_mut(), LltRegularization::default(), Par::Seq, &mut stack, params)
        .map_err(|e| {
            LeapError::Numerical(format!(
                "variance-covariance matrix is singular or not positive-definite: {e}"
            ))
        })?;

    let mut inv = Mat::zeros(m, m);
    cholesky_inverse(inv.rb_mut(), v.rb(), Par::Seq, &mut stack);

    let mut chi2 = 0.0;
    for i in 0..m {
        let mut row_sum = 0.0;
        for j in 0..m {
            row_sum += inv[(i, j)] * delta[j];
        }
        chi2 += delta[i] * row_sum;
    }
    if !chi2.is_finite() {
        chi2 = f64::INFINITY;
    }

    let p = tail_p_value(df, chi2);

    Ok(GroupTestResult {
        groups,
        observed: acc.observed.clone(),
        expected: acc.expected.clone(),
        covariance: acc.cov.clone(),
        df,
        chi2,
        p_value: p,
    })
}

/// Log-rank test comparing k >= 2 groups.
pub fn log_rank_test(obs: &[CensoredObs]) -> Result<GroupTestResult, LeapError> {
    check_observations(obs, "log_rank_test")?;
    let groups = collect_groups(obs)?;
    if groups.len() < 2 {
        return Err(LeapError::InvalidInput(
            "log_rank_test: need at least two groups".to_string(),
        ));
    }
    let acc = accumulate(obs, &groups, false);
    let df = groups.len() - 1;
    finish_test(groups.clone(), &acc, df)
}

/// Wilcoxon (Breslow) test comparing k >= 2 groups.
///
/// Breslow's half-adjusted at-risk counts: n_i'(t) = n_i(t) - d_i(t)/2,
/// with the standard covariance formula applied to these adjusted counts.
pub fn wilcoxon_breslow_test(obs: &[CensoredObs]) -> Result<GroupTestResult, LeapError> {
    check_observations(obs, "wilcoxon_breslow_test")?;
    let groups = collect_groups(obs)?;
    if groups.len() < 2 {
        return Err(LeapError::InvalidInput(
            "wilcoxon_breslow_test: need at least two groups".to_string(),
        ));
    }
    let acc = accumulate(obs, &groups, true);
    let df = groups.len() - 1;
    finish_test(groups.clone(), &acc, df)
}

// ---------------------------------------------------------------------------
// Tests (textbook examples)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(time: f64, censor: CensorKind) -> CensoredObs {
        CensoredObs { time, censor, weight: 1.0, group: None }
    }

    fn obs_grouped(time: f64, censor: CensorKind, group: &str) -> CensoredObs {
        CensoredObs { time, censor, weight: 1.0, group: Some(group.to_string()) }
    }

    fn approx(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol * b.abs().max(1.0)
    }

    #[test]
    fn kaplan_meier_constant_events() {
        let data = vec![
            obs(1.0, CensorKind::Uncensored),
            obs(2.0, CensorKind::Uncensored),
            obs(3.0, CensorKind::Uncensored),
        ];
        let r = kaplan_meier(&data).unwrap();
        assert_eq!(r.times, vec![1.0, 2.0, 3.0]);
        assert!(approx(r.survival[0], 2.0 / 3.0, 1e-12));
        assert!(approx(r.survival[1], 1.0 / 3.0, 1e-12));
        assert!(approx(r.survival[2], 0.0, 1e-12));
        assert_eq!(r.at_risk, vec![3, 2, 1]);
        assert_eq!(r.events, vec![1, 1, 1]);
    }

    #[test]
    fn kaplan_meier_with_censoring() {
        let data = vec![
            obs(1.0, CensorKind::Uncensored),
            obs(2.0, CensorKind::Uncensored),
            obs(2.0, CensorKind::Uncensored),
            obs(3.0, CensorKind::RightCensored),
        ];
        let r = kaplan_meier(&data).unwrap();
        assert!(approx(r.survival[0], 0.75, 1e-12));
        assert!(approx(r.survival[1], 0.25, 1e-12));
        assert!(approx(r.censored[1] as f64, 0.0, 1e-12));
        // Greenwood SE at t=2.
        let var = 0.25f64.powi(2) * (1.0 / (4.0 * 3.0) + 2.0 / (3.0 * 1.0));
        assert!(approx(r.se[1], var.sqrt(), 1e-10));
        assert!(r.ci_lower[1] >= 0.0 && r.ci_upper[1] <= 1.0);
        assert!(r.ci_lower[1] <= r.survival[1] && r.survival[1] <= r.ci_upper[1]);
        // Median time = 2 (first crossing of 0.5).
        assert_eq!(r.median.time, Some(2.0));
        assert!(r.median.lower.unwrap() <= r.median.time.unwrap());
    }

    #[test]
    fn kaplan_meier_no_events_is_error() {
        let data = vec![
            obs(1.0, CensorKind::RightCensored),
            obs(2.0, CensorKind::RightCensored),
        ];
        assert!(kaplan_meier(&data).is_err());
    }

    #[test]
    fn nelson_aalen_constant_events() {
        let data = vec![
            obs(1.0, CensorKind::Uncensored),
            obs(2.0, CensorKind::Uncensored),
            obs(3.0, CensorKind::Uncensored),
        ];
        let r = nelson_aalen(&data).unwrap();
        assert!(approx(r.hazard[0], 1.0 / 3.0, 1e-12));
        assert!(approx(r.hazard[1], 1.0 / 3.0 + 1.0 / 2.0, 1e-12));
        assert!(approx(r.hazard[2], 1.0 / 3.0 + 1.0 / 2.0 + 1.0, 1e-12));
    }

    #[test]
    fn log_rank_textbook_example() {
        // Group A = [2, 3, 4], Group B = [1, 1, 1]. Hand-computed:
        // O_A = 3, E_A = 4.5; V_AA = 0.45; chi2 = 2.25 / 0.45 = 5.
        let data = vec![
            obs_grouped(2.0, CensorKind::Uncensored, "A"),
            obs_grouped(3.0, CensorKind::Uncensored, "A"),
            obs_grouped(4.0, CensorKind::Uncensored, "A"),
            obs_grouped(1.0, CensorKind::Uncensored, "B"),
            obs_grouped(1.0, CensorKind::Uncensored, "B"),
            obs_grouped(1.0, CensorKind::Uncensored, "B"),
        ];
        let r = log_rank_test(&data).unwrap();
        assert_eq!(r.df, 1);
        assert!(approx(r.observed[0], 3.0, 1e-12)); // A
        assert!(approx(r.expected[0], 4.5, 1e-10));
        assert!(approx(r.chi2, 5.0, 1e-6));
        let chi2_d1 = statrs::distribution::ChiSquared::new(1.0).unwrap();
        let expected_p = 1.0 - chi2_d1.cdf(5.0);
        assert!(approx(r.p_value, expected_p, 1e-10));
    }

    #[test]
    fn log_rank_identical_groups_has_zero_statistic() {
        let data = vec![
            obs_grouped(1.0, CensorKind::Uncensored, "A"),
            obs_grouped(2.0, CensorKind::Uncensored, "A"),
            obs_grouped(1.0, CensorKind::Uncensored, "B"),
            obs_grouped(2.0, CensorKind::Uncensored, "B"),
        ];
        let r = log_rank_test(&data).unwrap();
        assert!(approx(r.chi2, 0.0, 1e-10));
        assert!(r.p_value > 0.9);
    }

    #[test]
    fn wilcoxon_breslow_known_example() {
        // Same data as log-rank test; Breslow statistic is larger but same sign.
        let data = vec![
            obs_grouped(2.0, CensorKind::Uncensored, "A"),
            obs_grouped(3.0, CensorKind::Uncensored, "A"),
            obs_grouped(4.0, CensorKind::Uncensored, "A"),
            obs_grouped(1.0, CensorKind::Uncensored, "B"),
            obs_grouped(1.0, CensorKind::Uncensored, "B"),
            obs_grouped(1.0, CensorKind::Uncensored, "B"),
        ];
        let r = wilcoxon_breslow_test(&data).unwrap();
        assert_eq!(r.df, 1);
        // O_A = 3, E_A = 5.0, V = 0.2857.. -> chi2 = 4 / 0.2857 = 14.0
        assert!(approx(r.observed[0], 3.0, 1e-12));
        assert!(approx(r.expected[0], 5.0, 1e-10));
        assert!(approx(r.chi2, 14.0, 1e-2));
        assert!(r.p_value < 0.01);
    }

    #[test]
    fn wilcoxon_k_groups() {
        let data = vec![
            obs_grouped(1.0, CensorKind::Uncensored, "A"),
            obs_grouped(1.5, CensorKind::Uncensored, "B"),
            obs_grouped(2.0, CensorKind::Uncensored, "C"),
            obs_grouped(2.5, CensorKind::RightCensored, "A"),
            obs_grouped(3.0, CensorKind::Uncensored, "C"),
            obs_grouped(4.0, CensorKind::RightCensored, "C"),
        ];
        let r = wilcoxon_breslow_test(&data).unwrap();
        assert_eq!(r.df, 2);
        assert!(r.p_value >= 0.0 && r.p_value <= 1.0);
        assert_eq!(r.groups.len(), 3);
    }

    #[test]
    fn log_rank_requires_two_groups() {
        let data = vec![obs_grouped(1.0, CensorKind::Uncensored, "A")];
        assert!(log_rank_test(&data).is_err());
    }
}
