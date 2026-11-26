//! G7 statistical & DSP engine validation (analytical).
//!
//! Each engine is checked against an independently derived analytical value or
//! textbook definition computed in this file from plain arithmetic: no
//! leap-stats internals are reused. Tolerances are predeclared and are not
//! widened to mask errors.

// -----------------------------------------------------------------------
// Shared helpers
// -----------------------------------------------------------------------

fn assert_close(what: &str, actual: f64, expected: f64, tol: f64) {
    assert!(
        (actual - expected).abs() <= tol,
        "{what}: actual {actual:.17} vs expected {expected:.17} (tol {tol:.3e})"
    );
}

fn assert_rel_close(what: &str, actual: f64, expected: f64, rtol: f64) {
    let tol = rtol * expected.abs().max(1e-12);
    assert_close(what, actual, expected, tol);
}

/// Deterministic 64-bit xorshift for test data (no external RNG).
struct XorShift(u64);

impl XorShift {
    fn new(seed: u64) -> Self { XorShift(seed.max(1)) }
    fn next_f64(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x >> 11) as f64 / (1u64 << 53) as f64
    }
    fn next_normal(&mut self) -> f64 {
        // Box-Muller from deterministic uniforms.
        let u1 = self.next_f64().max(1e-300);
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

// -----------------------------------------------------------------------
// 1) Balanced LMM (REML): closed-form variance components, ICC, BLUP shrinkage
// -----------------------------------------------------------------------

mod lmm_validation {
    use super::*;
    use leap_core::CancelToken;
    use leap_stats::mixed::{fit_mixed, EstimationMode, MixedSpec};

    fn balanced_spec<'a>(y: &'a Vec<f64>, groups: &'a Vec<usize>, x: &'a Vec<Vec<f64>>) -> MixedSpec<'a> {
        MixedSpec { y, x, groups, slopes: None, mode: EstimationMode::Reml }
    }

    #[test]
    fn lmm_no_between_group_effect_shrinks_fully() {
        // 6 groups x 5 obs, identical values within each group: true
        // sigma_u0^2 = 0. REML must collapse the random effect and all BLUPs
        // must shrink to ~0 (no borrowing of between-group signal).
        let n_groups = 6;
        let n_per = 5;
        let mut y = Vec::new();
        let mut groups = Vec::new();
        for g in 0..n_groups {
            for i in 0..n_per {
                // Same pattern in every group -> zero between-group variance.
                y.push(2.0 + 0.3 * (i as f64 * 1.1).sin());
                groups.push(g);
            }
        }
        let x: Vec<Vec<f64>> = y.iter().map(|_| vec![1.0]).collect();
        let spec = balanced_spec(&y, &groups, &x);
        let res = fit_mixed(&spec, &CancelToken::new()).unwrap();

        assert!(res.sigma_u0_sq < 1e-3, "sigma_u0_sq = {}", res.sigma_u0_sq);
        assert!(res.icc < 1e-2, "icc = {}", res.icc);
        for &u in &res.blup_intercept {
            assert!(u.abs() < 0.05, "blup = {u}");
        }
        assert!(res.sigma_e_sq > 0.0);
        // ICC identity: icc = sigma_u0^2 / (sigma_u0^2 + sigma_e^2)
        let icc_manual = res.sigma_u0_sq / (res.sigma_u0_sq + res.sigma_e_sq);
        assert_close("icc identity", res.icc, icc_manual, 1e-10);
    }

    #[test]
    fn lmm_balanced_known_separation_matches_moment_estimators() {
        // 3 groups x 10 obs; known between-group separation, deterministic data.
        let n_per = 10;
        let mut rng = XorShift::new(0x1234_5678);
        let offsets = [0.0f64, 1.5, -1.0];
        let mut y = Vec::new();
        let mut groups = Vec::new();
        for (g, &off) in offsets.iter().enumerate() {
            for _ in 0..n_per {
                y.push(3.0 + off + 1.0 * rng.next_normal());
                groups.push(g);
            }
        }

        // Classic balanced one-way ANOVA moment estimators (textbook).
        let g = offsets.len();
        let mut group_mean = vec![0.0f64; g];
        let mut ss_within = 0.0;
        for gg in 0..g {
            let vals: Vec<f64> = (0..y.len()).filter(|&i| groups[i] == gg).map(|i| y[i]).collect();
            let m = vals.iter().sum::<f64>() / vals.len() as f64;
            group_mean[gg] = m;
            for &v in &vals { ss_within += (v - m) * (v - m); }
        }
        let grand = y.iter().sum::<f64>() / y.len() as f64;
        let ss_between = n_per as f64 * group_mean.iter().map(|m| (m - grand) * (m - grand)).sum::<f64>();
        let ms_within = ss_within / (g * (n_per - 1)) as f64;
        let ms_between = ss_between / (g - 1) as f64;
        let sigma_e2_moment = ms_within;
        let sigma_u0_sq_moment = ((ms_between - ms_within) / n_per as f64).max(0.0);

        let x: Vec<Vec<f64>> = y.iter().map(|_| vec![1.0]).collect();
        let spec = balanced_spec(&y, &groups, &x);
        let res = fit_mixed(&spec, &CancelToken::new()).unwrap();

        // REML and moment estimators differ in general; assert loose agreement.
        assert_rel_close("sigma_e_sq vs moment", res.sigma_e_sq, sigma_e2_moment, 0.30);
        assert_rel_close(
            "sigma_u0_sq vs moment",
            res.sigma_u0_sq,
            sigma_u0_sq_moment,
            0.40,
        );

        // ICC identity.
        let icc_manual = res.sigma_u0_sq / (res.sigma_u0_sq + res.sigma_e_sq);
        assert_close("icc identity", res.icc, icc_manual, 1e-10);

        // Fixed intercept ≈ grand mean (balanced, intercept-only).
        assert_close("beta intercept", res.beta[0], grand, 0.3);

        // BLUP shrinkage toward 0: each BLUP is a shrunken deviation and
        // cannot exceed the raw group-mean deviation in magnitude.
        for (gg, &m) in group_mean.iter().enumerate() {
            let dev = m - grand;
            let u = res.blup_intercept[gg];
            assert!(
                u.abs() <= dev.abs() + 0.05,
                "blup[{gg}] = {u} exceeds |deviation| = {}", dev.abs()
            );
            if dev.abs() > 0.2 {
                assert!(u.signum() == dev.signum() || u.abs() < 0.05);
            }
        }
    }
}

// -----------------------------------------------------------------------
// 2) Repeated-measures ANOVA + Tukey HSD
// -----------------------------------------------------------------------

mod repeated_validation {
    use super::*;
    use leap_stats::repeated::{repeated_measures_anova, tukey_hsd};

    #[test]
    fn anova_exact_f_and_bounds() {
        // Deterministic balanced repeated-measures data.
        let n_subjects = 8;
        let k = 3;
        let mut rng = XorShift::new(0xABCDEF);
        let mut subjects = Vec::new();
        for _ in 0..n_subjects {
            let mut row = Vec::new();
            for c in 0..k {
                row.push(2.0 + c as f64 * 0.8 + 1.5 * rng.next_normal());
            }
            subjects.push(row);
        }
        let res = repeated_measures_anova(&subjects).unwrap();

        // Manual computation.
        let n = subjects.len();
        let mut grand = 0.0;
        for row in &subjects { grand += row.iter().sum::<f64>(); }
        grand /= (n * k) as f64;
        let mut col_mean = vec![0.0; k];
        let mut row_mean = vec![0.0; n];
        for i in 0..n {
            for j in 0..k { col_mean[j] += subjects[i][j]; }
            row_mean[i] = subjects[i].iter().sum::<f64>() / k as f64;
        }
        for j in 0..k { col_mean[j] /= n as f64; }
        let mut ss_conditions = 0.0;
        for j in 0..k { ss_conditions += n as f64 * (col_mean[j] - grand) * (col_mean[j] - grand); }
        let mut ss_subjects = 0.0;
        for i in 0..n { ss_subjects += k as f64 * (row_mean[i] - grand) * (row_mean[i] - grand); }
        let mut ss_error = 0.0;
        for i in 0..n {
            for j in 0..k {
                let resid = subjects[i][j] - row_mean[i] - col_mean[j] + grand;
                ss_error += resid * resid;
            }
        }
        let df_conditions = k - 1;
        let df_error = (n - 1) * (k - 1);
        let ms_conditions = ss_conditions / df_conditions as f64;
        let ms_error = ss_error / df_error as f64;
        let f_expected = ms_conditions / ms_error;

        assert_close("ss_conditions", res.ss_conditions, ss_conditions, 1e-6);
        assert_close("ss_subjects", res.ss_subjects, ss_subjects, 1e-6);
        assert_close("ss_error", res.ss_error, ss_error, 1e-6);
        assert_close("F statistic", res.f, f_expected, 1e-6);
        assert_eq!(res.df_conditions, df_conditions);
        assert_eq!(res.df_error, df_error);

        // GG/HF epsilon bounds: 1/(k-1) <= eps <= 1, and eps_gg <= eps_hf
        // (GG is the more conservative bound).
        let lo = 1.0 / (k - 1) as f64;
        assert!(res.epsilon_gg >= lo - 1e-12 && res.epsilon_gg <= 1.0 + 1e-12, "gg eps = {}", res.epsilon_gg);
        assert!(res.epsilon_hf >= lo - 1e-12 && res.epsilon_hf <= 1.0 + 1e-12, "hf eps = {}", res.epsilon_hf);
        assert!(res.epsilon_gg <= res.epsilon_hf + 1e-9, "gg {} > hf {}", res.epsilon_gg, res.epsilon_hf);
        assert!(res.epsilon_gg <= 1.0 + 1e-12);
        // Adjusted dfs consistent.
        assert_close("df_conditions_gg", res.df_conditions_gg, df_conditions as f64 * res.epsilon_gg, 1e-6);
        assert_close("df_error_gg", res.df_error_gg, df_error as f64 * res.epsilon_gg, 1e-4);
    }

    #[test]
    fn tukey_hsd_q_ordering_and_mse() {
        // Three groups along a clear ordering of means, low noise.
        let mut rng = XorShift::new(0x55AA_11CC);
        let groups: Vec<Vec<f64>> = vec![
            (0..12).map(|_| 1.0 + 1.0 * rng.next_normal()).collect(),
            (0..12).map(|_| 2.0 + 1.0 * rng.next_normal()).collect(),
            (0..12).map(|_| 3.0 + 1.0 * rng.next_normal()).collect(),
        ];
        let res = tukey_hsd(&groups).unwrap();

        // Manual MSE and q's.
        let k = groups.len();
        let total_n: usize = groups.iter().map(|g| g.len()).sum();
        let df_error = total_n - k;
        let mut means = Vec::new();
        let mut ss_within = 0.0;
        for g in &groups {
            let m = g.iter().sum::<f64>() / g.len() as f64;
            means.push(m);
            for &v in g { ss_within += (v - m) * (v - m); }
        }
        let mse_expected = ss_within / df_error as f64;
        assert_close("mse", res.mse, mse_expected, 1e-12);

        // q ordering matches |diff| ordering; pairwise diffs are 1.0 and 2.0.
        let mut q_by_pair: Vec<(usize, usize, f64, f64)> = res.comparisons.iter().map(|c| (c.group_i, c.group_j, c.q, c.p_value)).collect();
        q_by_pair.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap());
        let diffs: Vec<f64> = q_by_pair.iter().map(|&(i, j, _, _)| (means[i] - means[j]).abs()).collect();
        for w in diffs.windows(2) {
            assert!(w[0] <= w[1] + 1e-12, "diffs not ordered: {:?}", diffs);
        }
        // Pair (0,2) has the largest diff -> largest q, smallest p-value.
        let c02 = res.comparisons.iter().find(|c| c.group_i == 0 && c.group_j == 2).unwrap();
        let c01 = res.comparisons.iter().find(|c| c.group_i == 0 && c.group_j == 1).unwrap();
        assert!(c02.q > c01.q);
        assert!(c02.p_value < c01.p_value);

        // 95% simultaneous limits strictly ordered around the means.
        for c in &res.comparisons {
            assert!(c.conf_low < c.diff && c.diff < c.conf_high);
        }
    }
}

// -----------------------------------------------------------------------
// 3) ACF/PACF, Ljung-Box, Holt-Winters, ARIMA(1,0,0)
// -----------------------------------------------------------------------

mod timeseries_validation {
    use super::*;
    use leap_stats::timeseries::{
        acf, pacf, ljung_box_test, holt_winters, holt_winters_forecast, HoltWintersModel,
        HoltWintersParams,
    };
    use leap_stats::arima::{fit_arima, ArimaSpec};
    use leap_core::CancelToken;

    fn ar1_series(phi: f64, n: usize, seed: u64) -> Vec<f64> {
        let mut rng = XorShift::new(seed);
        let mut out = Vec::with_capacity(n);
        let mut x = 0.0f64;
        for _ in 0..n {
            x = phi * x + rng.next_normal();
            out.push(x);
        }
        out
    }

    #[test]
    fn acf_pacf_ar1_decay() {
        let phi = 0.7;
        let series = ar1_series(phi, 2000, 0x777);
        let ac = acf(&series, 4).unwrap();
        let pc = pacf(&series, 4).unwrap();

        assert_close("acf lag0", ac[0], 1.0, 1e-12);
        assert_close("acf lag1", ac[1], phi, 0.10);
        assert_close("acf lag2", ac[2], phi * phi, 0.12);
        assert_close("acf lag3", ac[3], phi * phi * phi, 0.15);

        assert_close("pacf lag1", pc[1], phi, 0.12);
        assert_close("pacf lag2", pc[2], 0.0, 0.12);
        assert_close("pacf lag3", pc[3], 0.0, 0.15);
    }

    #[test]
    fn ljung_box_whiteness_vs_correlated() {
        let mut rng = XorShift::new(0xDEAD);
        let white: Vec<f64> = (0..1500).map(|_| rng.next_normal()).collect();

        let phi = 0.85;
        let corr = ar1_series(phi, 1500, 0xBEEF);

        let q_white = ljung_box_test(&white, 12).unwrap();
        let q_corr = ljung_box_test(&corr, 12).unwrap();

        assert!(
            q_corr.q > q_white.q,
            "correlated series must exceed white noise: {} vs {}", q_corr.q, q_white.q
        );
        assert!(q_corr.p_value < 0.01, "correlated series p = {}", q_corr.p_value);
        assert!(q_white.p_value > q_corr.p_value);
    }

    #[test]
    fn holt_winters_exact_linear_trend_forecast() {
        // Exact linear data y_t = 5 + 0.75 * t. Holt with alpha = 0.5, beta = 0.5:
        // the Holt recurrence is a plain textbook formula; we re-derive the
        // expected level/trend and the h-step forecast independently here.
        let n = 30;
        let series: Vec<f64> = (0..n).map(|t| 5.0 + 0.75 * t as f64).collect();
        let params = HoltWintersParams { alpha: 0.5, beta: 0.5, gamma: 0.0 };

        let out = holt_winters(&series, HoltWintersModel::Holt, Some(params), 1).unwrap();

        // Independent one-pass Holt recurrence (textbook definition).
        let mut level = series[0];
        let mut trend = series[1] - series[0];
        for i in 1..n {
            let prev = level;
            level = params.alpha * series[i] + (1.0 - params.alpha) * (level + trend);
            trend = params.beta * (level - prev) + (1.0 - params.beta) * trend;
        }
        let forecast = holt_winters_forecast(&out, HoltWintersModel::Holt, 3, 1).unwrap();

        assert_close("level", out.level, level, 1e-12);
        assert_close("trend", out.trend, trend, 1e-12);
        // Forecast: level + h * trend, starting at h=1.
        assert_close("forecast h=1", forecast[0], level + trend, 1e-12);
        assert_close("forecast h=2", forecast[1], level + 2.0 * trend, 1e-12);
        assert_close("forecast h=3", forecast[2], level + 3.0 * trend, 1e-12);
        // Trend should be very close to the true slope 0.75 after 30 points.
        assert!((out.trend - 0.75).abs() < 0.05, "trend = {}", out.trend);
    }

    #[test]
    fn arima_ar1_parameter_recovery() {
        let phi_true = 0.6;
        let n = 400;
        let series = ar1_series(phi_true, n, 0x0BAD_F00D);

        let spec = ArimaSpec::new(1, 0, 0).unwrap();
        let fit = fit_arima(&series, &spec, &CancelToken::new()).unwrap();

        assert_eq!(fit.phi.len(), 1);
        assert!(
            (fit.phi[0] - phi_true).abs() < 0.15,
            "phi_hat = {} (true {phi_true})", fit.phi[0]
        );
        assert!(fit.ar_stationary, "AR(1) phi=0.6 must be stationary");
    }
}

// -----------------------------------------------------------------------
// 4) FFT / Welch / Butterworth / filtfilt / step response
// -----------------------------------------------------------------------

mod dsp_validation {
    use super::*;
    use leap_stats::dsp_fft::{fft, ifft, welch_psd, Window};
    use leap_stats::dsp_filter::{butterworth, step_response_metrics, FilterType};

    #[test]
    fn fft_parseval_energy_conservation() {
        // N=512 deterministic signal; unnormalized FFT. Parseval:
        // sum |x|^2 == (1/N) sum |X|^2.
        let mut rng = XorShift::new(0xABCD);
        let n = 512;
        let x: Vec<f64> = (0..n).map(|_| rng.next_normal()).collect();
        let spec = fft(&x);

        let sum_x2: f64 = x.iter().map(|v| v * v).sum();
        let sum_spec_sq: f64 = spec.iter().map(|c| c.norm_sqr()).sum();
        let recombined = sum_spec_sq / n as f64;

        assert!(
            (sum_x2 - recombined).abs() < 1e-11 * sum_x2,
            "Parseval violated: sum x^2 = {sum_x2}, recombined = {recombined}"
        );
    }

    #[test]
    fn fft_prime_length_round_trip() {
        // Prime N=97 exercises the Bluestein path.
        let mut rng = XorShift::new(0x1357);
        let n = 97;
        let x: Vec<f64> = (0..n).map(|_| rng.next_normal()).collect();
        let spec = fft(&x);
        let back = ifft(&spec);
        for i in 0..n {
            assert_close("round-trip sample", back[i], x[i], 1e-9);
        }
    }

    #[test]
    fn welch_psd_exact_sine_peak() {
        // Sine exactly on a bin frequency: peak must recover fs_peak.
        let fs = 1000.0;
        let seg = 256;
        let bin_k = 32;
        let f_true = bin_k as f64 * fs / seg as f64; // 125 Hz
        let n = 8192;
        let x: Vec<f64> = (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * f_true * i as f64 / fs).sin())
            .collect();
        let psd = welch_psd(&x, fs, seg, 0, Window::Rectangular);

        let mut peak_bin = 0;
        let mut peak_val = f64::NEG_INFINITY;
        for (k, &v) in psd.iter().enumerate().skip(2) {
            if v > peak_val { peak_val = v; peak_bin = k; }
        }
        let f_peak = peak_bin as f64 * fs / seg as f64;
        assert_close("peak frequency", f_peak, f_true, fs / seg as f64);
    }

    #[test]
    fn butterworth_minus_3db_and_filtfilt_zero_phase() {
        // Order 4 lowpass, normalized cutoff 0.2 (Nyquist units).
        let filt = butterworth(4, &[0.2], 1000.0, FilterType::Lowpass).unwrap();

        // Magnitude at the cutoff should be ~1/sqrt(2) (-3 dB).
        let omega = 0.2 * std::f64::consts::PI;
        let mag = filt.magnitude_at(omega);
        assert_close("-3 dB magnitude", mag, 1.0 / 2.0f64.sqrt(), 0.05);

        // Low-frequency magnitude should be ~1 (unity gain).
        let mag_low = filt.magnitude_at(0.02 * std::f64::consts::PI);
        assert_close("low-pass unity gain", mag_low, 1.0, 0.05);

        // filtfilt must introduce zero phase lag for a pure tone.
        let fs = 1000.0;
        let n = 2048;
        let sine_freq = 120.0;
        let x: Vec<f64> = (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * sine_freq * i as f64 / fs).sin())
            .collect();
        let y = filt.filtfilt(&x);

        // Cross-correlation peak lag.
        let max_lag = 20;
        let mut best_lag = 0;
        let mut best_score = f64::NEG_INFINITY;
        for lag in -max_lag..=max_lag {
            let mut score = 0.0;
            let mut cnt = 0;
            for i in 0..n {
                let j = i as isize + lag;
                if j >= 0 && (j as usize) < n {
                    score += y[i] * x[j as usize];
                    cnt += 1;
                }
            }
            score /= cnt as f64;
            if score > best_score { best_score = score; best_lag = lag; }
        }
        assert!(
            best_lag.abs() <= 2,
            "filtfilt phase lag = {best_lag} samples (expected ~0)"
        );
    }

    #[test]
    fn step_response_rise_time_first_order() {
        // First-order lag: y = 1 - exp(-t/tau). 10%->90% rise time
        // = tau * ln(9) (analytical).
        let tau = 2.0;
        let dt = 0.05;
        let n = 400; // t in [0, 20)
        let x: Vec<f64> = (0..n).map(|i| 1.0 - (-(i as f64 * dt) / tau).exp()).collect();

        let m = step_response_metrics(&x, dt, 5.0).unwrap();
        let rise_expected = tau * 9.0f64.ln(); // ~4.394
        assert_close(
            "rise time",
            m.rise_time.unwrap(),
            rise_expected,
            0.25 * dt + 0.02,
        );
        // First-order response has no overshoot.
        assert!(m.overshoot_pct < 1.0, "overshoot = {}", m.overshoot_pct);
    }

    #[test]
    fn step_response_overshoot_underdamped() {
        // Second-order underdamped response with zeta = 0.3:
        //   y(t) = 1 - e^{-a t} (cos(wn_d t) + (a / wn_d) sin(wn_d t)), a = zeta*wn
        // Overshoot = exp(-pi zeta / sqrt(1 - zeta^2)) (analytical).
        let zeta = 0.3;
        let wn = 1.0;
        let a = zeta * wn;
        let wn_d = wn * (1.0f64 - zeta * zeta).sqrt();
        let dt = 0.001;
        let t_max = 20.0; // a*t_max >= 6 so the tail is settled
        let n = (t_max / dt) as usize;
        let xs: Vec<f64> = (0..n)
            .map(|i| {
                let t = i as f64 * dt;
                1.0 - (-a * t).exp() * ((wn_d * t).cos() + (a / wn_d) * (wn_d * t).sin())
            })
            .collect();
        let m = step_response_metrics(&xs, dt, 2.0).unwrap();

        let overshoot_expected = (-std::f64::consts::PI * zeta / (1.0 - zeta * zeta).sqrt()).exp() * 100.0;
        assert_close("overshoot %", m.overshoot_pct, overshoot_expected, 2.5);
    }
}

// -----------------------------------------------------------------------
// 5) Bayesian conjugate, HMC, A/B, empirical Bayes
// -----------------------------------------------------------------------

mod bayes_validation {
    use super::*;
    use leap_stats::bayes_conjugate::{BetaBinomial, NormalNormal};
    use leap_stats::bayes_mcmc::{fit_ols, HmcConfig, RegressionData};
    use leap_stats::bayes_ab::{
        bayesian_ab_binomial, empirical_bayes_shrinkage, BinomialVariant, ShrinkageGroup,
    };

    #[test]
    fn beta_binomial_posterior_mean_hdi_bf10() {
        // Prior Beta(2, 3): posterior mean is (2 + s)/(2 + 3 + n) (exact).
        let bb = BetaBinomial::new(2.0, 3.0, 7, 20).unwrap();
        assert_close("posterior alpha", bb.posterior_alpha(), 9.0, 1e-12);
        assert_close("posterior beta", bb.posterior_beta(), 16.0, 1e-12);

        let summary = bb.summary(0.05).unwrap();
        let mean_expected = 9.0 / 25.0;
        assert_close("posterior mean", summary.mean.unwrap(), mean_expected, 1e-10);

        // 95% equal-tailed interval vs statrs inverse_cdf (independent).
        use statrs::distribution::{Beta as StatsBeta, ContinuousCDF};
        let post_ref = StatsBeta::new(9.0, 16.0).unwrap();
        let eq_low = post_ref.inverse_cdf(0.025);
        let eq_high = post_ref.inverse_cdf(0.975);
        let (et_low, et_high) = summary.equal_tailed;
        assert_close("equal-tailed low", et_low, eq_low, 1e-3);
        assert_close("equal-tailed high", et_high, eq_high, 1e-3);

        // 95% HDI: shortest interval with 95% mass for the unimodal Beta
        // posterior. Independent check via statrs: (a) HDI contains the mode,
        // (b) HDI must cover ~95% of the posterior mass, (c) HDI is no wider
        // than the equal-tailed interval, (d) HDI is bounded within the
        // equal-tailed interval.
        let (hdi_low, hdi_high) = summary.hdi;
        let mode = (9.0f64 - 1.0) / (9.0 + 16.0 - 2.0);
        assert!(
            hdi_low <= mode && mode <= hdi_high,
            "mode {mode} not in HDI ({hdi_low}, {hdi_high})"
        );
        let hdi_mass = post_ref.cdf(hdi_high) - post_ref.cdf(hdi_low);
        assert!(
            (hdi_mass - 0.95).abs() < 0.02,
            "HDI mass = {hdi_mass} (expected ~0.95)"
        );
        assert!(
            hdi_high - hdi_low <= (et_high - et_low) + 0.02,
            "HDI width {} exceeds equal-tailed width {}",
            hdi_high - hdi_low,
            et_high - et_low
        );
        assert!(hdi_low >= eq_low - 0.05 && hdi_high <= eq_high + 0.05);

        // BF10 (Savage-Dickey) = posterior.pdf(theta0) / prior.pdf(theta0),
        // evaluated with statrs independently of the crate.
        // Compute BF independently with statrs Beta.
        let theta0 = 0.5;
        let bf = bb.bayes_factor(theta0).unwrap();
        use statrs::distribution::{Beta, Continuous};
        let prior = Beta::new(2.0, 3.0).unwrap();
        let post = Beta::new(9.0, 16.0).unwrap();
        let bf_expected = post.pdf(theta0) / prior.pdf(theta0);
        assert_close("BF10", bf, bf_expected, 1e-10);
        assert!(bf.is_finite() && bf > 0.0);
    }

    #[test]
    fn normal_normal_closed_form() {
        // Normal-Normal with known sigma: posterior N(mu_n, tau_n^2).
        let nn = NormalNormal::new(0.0, 2.0, 1.0, 16, 0.5).unwrap();

        let tau0_sq = 4.0;
        let post_var_expected = 1.0 / (1.0 / tau0_sq + 16.0 / 1.0);
        let mu_expected = post_var_expected * (0.0 / tau0_sq + 16.0 * 0.5 / 1.0);

        assert_close("posterior variance", nn.posterior_variance(), post_var_expected, 1e-12);
        assert_close("posterior mean", nn.posterior_mean(), mu_expected, 1e-12);

        let summary = nn.summary(0.05).unwrap();
        assert_close("posterior mean (summary)", summary.mean.unwrap(), mu_expected, 1e-10);
        // For a symmetric normal, HDI == equal-tailed interval.
        let (equal_low, equal_high) = summary.equal_tailed;
        let (hdi_low, hdi_high) = summary.hdi;
        assert_close("equal-tailed low vs HDI low", hdi_low, equal_low, 0.05);
        assert_close("equal-tailed high vs HDI high", hdi_high, equal_high, 0.05);

        // BF10 (Savage-Dickey) vs posterior/prior pdf ratio.
        let bf = nn.bayes_factor(0.5).unwrap();
        use statrs::distribution::{Normal, Continuous};
        let prior = Normal::new(0.0, 2.0).unwrap();
        let post = Normal::new(nn.posterior_mean(), nn.posterior_variance().sqrt()).unwrap();
        let bf_expected = post.pdf(0.5) / prior.pdf(0.5);
        assert_close("BF10", bf, bf_expected, 1e-10);
    }

    #[test]
    fn hmc_multi_chain_rhat_and_posterior_mean_recovery() {
        // True model: y = 2.0 + 3.0 * x + eps (normal noise).
        let mut rng = XorShift::new(0x42);
        let n = 80;
        let mut x = Vec::new();
        let mut y = Vec::new();
        for i in 0..n {
            let xv = -1.0 + 2.0 * (i as f64 / (n - 1) as f64);
            x.push(vec![1.0, xv]);
            y.push(2.0 + 3.0 * xv + 0.5 * rng.next_normal());
        }
        let data = RegressionData::new(x, y).unwrap();
        let config = HmcConfig {
            chains: 3,
            warmup: 500,
            draws: 800,
            seed: 0xC0FF_EE00,
            target_accept: 0.8,
            leapfrog_steps: 4,
        };
        let res = fit_ols(&data, &config).unwrap();

        // Multi-chain split-Rhat < 1.05 for every parameter.
        for (j, &r) in res.rhat.iter().enumerate() {
            assert!(r < 1.05, "rhat[{j}] = {r} (expected < 1.05)");
        }
        // Posterior mean recovery for the slope (and intercept within a few SE).
        assert_close("beta_0 recovery", res.mean[0], 2.0, 0.5);
        assert_close("beta_1 recovery", res.mean[1], 3.0, 0.5);
    }

    #[test]
    fn bayes_ab_clear_lift() {
        // Clear separation: control 50/100 vs treatment 95/100.
        let variants = vec![
            BinomialVariant { successes: 50, trials: 100 }, // control (variant 0)
            BinomialVariant { successes: 95, trials: 100 },
        ];
        let res = bayesian_ab_binomial(&variants, 1.0, 1.0, 4000, 0xF00D).unwrap();
        assert!(
            res.p_beats_control[1] > 0.95,
            "P(B > A) = {} (expected > 0.95)", res.p_beats_control[1]
        );
        // Control wins with negligible probability.
        assert!(res.p_beats_control[0].abs() < 1e-12);
        assert!(res.p_best[1] > 0.95);
    }

    #[test]
    fn empirical_bayes_shrinkage_exact_formula() {
        // Two groups, exact Normal-Normal shrinkage.
        let groups = vec![
            ShrinkageGroup { mean: 1.0, se: Some(0.3), n: None, sample_sd: None },
            ShrinkageGroup { mean: 1.4, se: Some(0.3), n: None, sample_sd: None },
        ];
        let tau = 0.5;
        let res = empirical_bayes_shrinkage(&groups, Some(tau), Some(1.1)).unwrap();

        let tau_sq = tau * tau;
        let se_sq = 0.09;
        // Global mean supplied as 1.1.
        let w_i = 1.0 / se_sq;
        let w_mu = 1.0 / tau_sq;
        let denom = w_i + w_mu;

        let shrunk_0 = (w_i * 1.0 + w_mu * 1.1) / denom;
        let shrunk_1 = (w_i * 1.4 + w_mu * 1.1) / denom;

        assert_close("shrunk 0", res.shrunk[0], shrunk_0, 1e-12);
        assert_close("shrunk 1", res.shrunk[1], shrunk_1, 1e-12);

        let factor_expected = tau_sq / (tau_sq + se_sq);
        assert_close("shrinkage factor 0", res.shrinkage_factors[0], factor_expected, 1e-12);
        assert_close("shrinkage factor 1", res.shrinkage_factors[1], factor_expected, 1e-12);

        // Shrunk estimates lie strictly between group mean and global mean.
        for (i, &m) in [1.0f64, 1.4f64].iter().enumerate() {
            let s = res.shrunk[i];
            let lo = m.min(1.1);
            let hi = m.max(1.1);
            assert!(s >= lo - 1e-12 && s <= hi + 1e-12);
        }

        // Full shrinkage (tau=0) collapses to the global mean.
        let res_full = empirical_bayes_shrinkage(&groups, Some(0.0), Some(1.1)).unwrap();
        for &s in &res_full.shrunk {
            assert_close("tau=0 shrinkage", s, 1.1, 1e-12);
        }
        for &f in &res_full.shrinkage_factors {
            assert_close("tau=0 factor", f, 0.0, 1e-12);
        }
    }
}
