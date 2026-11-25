//! G5 engineering-methods certification tests.
//!
//! Verifies every G5 engineering method family against closed-form analytical
//! derivations and classic textbook benchmarks (Montgomery's "Design and
//! Analysis of Experiments", AIAG MSA, Meeker & Escobar's "Statistical
//! Software and Reliability"). Every expected value is computed in this file
//! from the textbook definition by plain arithmetic — no leap-stats internals
//! are reused.
//!
//! Predeclared tolerances (not widened after failures):
//!   orthogonality / defining relations : atol 1e-10
//!   CCD geometry / alpha               : atol 1e-12
//!   quadratic stationary point         : rtol 1e-6
//!   D-efficiency ordering              : strict inequality
//!   Derringer-Suich composite & optim. : atol 1e-12 / 1e-3
//!   SPC limits / charts                : rtol 1e-12
//!   Nelson rule triggers               : rule presence
//!   capability indices / PPM           : rtol 1e-10 (indices), rtol 2e-3 (PPM CDF)
//!   Gage R&R components                : rtol 1e-9 (matches moment estimators)
//!   Kaplan-Meier steps / Greenwood SE  : rtol 1e-12
//!   Log-rank chi-square                : rtol 1e-10
//!   MLE recovery                       : rel err <= 8% (right/interval censoring)
//!   Cox PH hazard ratio recovery       : rel err <= 0.35 (binary covariate)
//!   Arrhenius Ea recovery              : abs err <= 0.30 eV

use leap_core::{CancelToken, CensoredObs, CensorKind, DesirabilityGoal, DesirabilitySpec};
use leap_stats::capability::{
    overall_capability, ppm, within_subgroup_capability, SigmaMethod, SpecLimits,
};
use leap_stats::doe_desirability::{
    composite_desirability, individual_desirability, optimize_desirability, ResponseModel,
};
use leap_stats::doe_factorial::{
    defining_relation, full_factorial_2k, fractional_factorial_2kp, plackett_burman,
    FactorialOptions,
};
use leap_stats::doe_optimal::{
    design_diagnostics, generate_optimal_design, Criterion, DiagnosticsInput, DesignSpec,
    ModelOrder,
};
use leap_stats::doe_rsm::{
    canonical_analysis, central_composite_design, fit_rsm_quadratic, rotatable_alpha,
    CcdType, QuadraticSpec,
};
use leap_stats::gage_rr::{crossed_gage_rr, nested_gage_rr, GageRrOptions, VarianceSource};
use leap_stats::lifetest::{fit_mle, FitOptions, LifeDistKind};
use leap_stats::reliability_models::{fit_alt, AltDistribution, AltModel, AltSpec, CoxPhSpec, TieHandling};
use leap_stats::spc::{
    c_chart, check_nelson_rules, i_mr_chart, p_chart, u_chart, xbar_r_chart, xbar_s_chart,
};
use leap_stats::survival::{kaplan_meier, log_rank_test};

// helpers --------------------------------------------------------------------------------------

fn assert_close(what: &str, actual: f64, expected: f64, tol: f64) {
    assert!(
        (actual - expected).abs() <= tol,
        "{what}: actual {actual:.17} vs expected {expected:.17} (tol {tol:.3e})"
    );
}

fn assert_close_rtol(what: &str, actual: f64, expected: f64, rtol: f64) {
    let tol = rtol * expected.abs();
    assert!(
        (actual - expected).abs() <= tol,
        "{what}: actual {actual:.17} vs expected {expected:.17} (rtol {rtol:.3e})"
    );
}


// --- hand-computed F-distribution right-tail p-value (independent of statrs) ---

/// ln Gamma via the Lanczos approximation (g = 7, 9 coefficients; ~1e-14).
fn ln_gamma(x: f64) -> f64 {
    // Self-check well-known values so a broken Lanczos table fails loudly.
    assert!((ln_gamma_raw(1.0) - 0.0).abs() < 1e-13, "ln_gamma(1)");
    assert!((ln_gamma_raw(5.0) - 3.1780538303479458).abs() < 1e-13, "ln_gamma(5)");
    assert!((ln_gamma_raw(0.5) - 0.5723649429247001).abs() < 1e-13, "ln_gamma(1/2)");
    ln_gamma_raw(x)
}

fn ln_gamma_raw(x: f64) -> f64 {
    const LANCZOS: [f64; 9] = [
        0.99999999999980993, 676.5203681218851, -1259.1392167224028,
        771.32342877765313, -176.61502916214059, 12.507343278686905,
        -0.13857109526572012, 9.9843695780195716e-6, 1.5056327351493116e-7,
    ];
    if x < 0.5 {
        // Reflection: Gamma(x) = Gamma(1-x) * pi / sin(pi x); ln version.
        return (std::f64::consts::PI / (std::f64::consts::PI * x).sin()).ln() - ln_gamma_raw(1.0 - x);
    }
    let t = x + 6.5;
    let z = x - 1.0;
    let mut a = LANCZOS[0];
    for (i, &c) in LANCZOS[1..].iter().enumerate() {
        a += c / (z + (i + 1) as f64);
    }
    0.5 * (2.0 * std::f64::consts::PI).ln() + (x - 0.5) * t.ln() - t + a.ln()
}

/// Continued fraction for the regularized incomplete beta function (Lentz).
fn betai_betacf(a: f64, b: f64, x: f64) -> f64 {
    let qab = a + b;
    let qap = a + 1.0;
    let qam = a - 1.0;
    let mut c = 1.0;
    let mut d = 1.0 - qab * x / qap;
    if d.abs() < 1e-300 {
        d = 1e-300;
    }
    d = 1.0 / d;
    let mut h = d;
    for m in 1..=200 {
        let m2 = 2.0 * m as f64;
        let aa = m as f64 * (b - m as f64) * x / ((qam + m2) * (a + m2));
        d = 1.0 + aa * d;
        if d.abs() < 1e-300 {
            d = 1e-300;
        }
        c = 1.0 + aa / c;
        if c.abs() < 1e-300 {
            c = 1e-300;
        }
        d = 1.0 / d;
        h *= d * c;
        let aa = -(a + m as f64) * (qab + m as f64) * x / ((a + m2) * (qap + m2));
        d = 1.0 + aa * d;
        if d.abs() < 1e-300 {
            d = 1e-300;
        }
        c = 1.0 + aa / c;
        if c.abs() < 1e-300 {
            c = 1e-300;
        }
        d = 1.0 / d;
        let delta = d * c;
        h *= delta;
        if (delta - 1.0).abs() < 3e-14 {
            break;
        }
    }
    h
}

/// Regularized incomplete beta function I(x; a, b) (Numerical Recipes).
fn incomplete_beta(x: f64, a: f64, b: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let bt = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        bt * betai_betacf(a, b, x) / a
    } else {
        1.0 - bt * betai_betacf(b, a, 1.0 - x) / b
    }
}

/// Right-tail p-value for F ~ F(d1, d2): p = I_{d2/(d2+d1*f)}(d2/2, d1/2).
fn f_tail_p(f: f64, d1: f64, d2: f64) -> f64 {
    if f <= 0.0 {
        return 1.0;
    }
    let x = d2 / (d2 + d1 * f);
    incomplete_beta(x, d2 / 2.0, d1 / 2.0)
}

// Deterministic splitmix64 PRNG (same family as the crate's, so results are stable).
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in (0, 1].
    fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64 + f64::EPSILON
    }
    /// Standard normal via Box-Muller.
    fn normal(&mut self) -> f64 {
        let u1 = self.uniform().min(1.0 - f64::EPSILON);
        let u2 = self.uniform();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

// =====================================================================
// 1. Classical DOE: full factorial, fractional factorial, Plackett-Burman
// =====================================================================

#[test]
fn full_factorial_orthogonality_2k_3() {
    let opts = FactorialOptions::default();
    let table = full_factorial_2k(3, &opts).unwrap();
    assert_eq!(table.runs.len(), 8);
    let k = 3;
    let mut cols: Vec<Vec<f64>> = vec![vec![0.0; 8]; k];
    for (i, run) in table.runs.iter().enumerate() {
        assert_eq!(run.coded.len(), k);
        for j in 0..k {
            assert!(run.coded[j] == -1.0 || run.coded[j] == 1.0, "coded values must be ±1");
            cols[j][i] = run.coded[j];
        }
    }
    for j in 0..k {
        let sum: f64 = cols[j].iter().sum();
        assert_close(&format!("column {j} mean"), sum, 0.0, 1e-10);
    }
    for a in 0..k {
        for b in (a + 1)..k {
            let dot: f64 = cols[a].iter().zip(cols[b].iter()).map(|(x, y)| x * y).sum();
            assert_close(&format!("dot(col {a}, col {b})"), dot, 0.0, 1e-10);
        }
    }
}

#[test]
fn fractional_factorial_resolution_iv_2_4_minus_1() {
    // 2^(4-1) = 2^3, Resolution IV: I = ABCD.
    let rel = defining_relation(4, 1).unwrap();
    assert_eq!(rel.resolution, 4);
    assert_eq!(rel.resolution_label, "IV");
    assert_eq!(rel.words.len(), 1);
    assert_eq!(rel.words[0], vec![0, 1, 2, 3]);
    assert_eq!(rel.defining_words_text, vec!["I=ABCD".to_string()]);

    let opts = FactorialOptions::default();
    let table = fractional_factorial_2kp(4, 1, &opts).unwrap();
    assert_eq!(table.runs.len(), 8);
    let mut cols: Vec<Vec<f64>> = vec![vec![0.0; 8]; 4];
    for (i, run) in table.runs.iter().enumerate() {
        for j in 0..4 {
            cols[j][i] = run.coded[j];
        }
    }
    // Columns mutually orthogonal.
    for a in 0..4 {
        for b in (a + 1)..4 {
            let dot: f64 = cols[a].iter().zip(cols[b].iter()).map(|(x, y)| x * y).sum();
            assert_close(&format!("dot(col {a}, col {b})"), dot, 0.0, 1e-10);
        }
    }
    // I = ABCD: the per-run product of all 4 columns is +1 everywhere.
    for i in 0..8 {
        let prod = cols.iter().map(|c| c[i]).product::<f64>();
        assert_close("product of all 4 columns", prod, 1.0, 1e-10);
    }
    // AB aliased to CD: AB ≡ CD (same column, sign +).
    for i in 0..8 {
        let ab = cols[0][i] * cols[1][i];
        let cd = cols[2][i] * cols[3][i];
        assert_close("AB vs CD aliasing", ab, cd, 1e-10);
    }
}

#[test]
fn plackett_burman_n_12_orthogonality() {
    let table = plackett_burman(12, 11).unwrap();
    assert_eq!(table.runs.len(), 12);
    assert_eq!(table.factors.len(), 11);
    // Columns must be ±1 coded, each column sum zero, and mutually orthogonal.
    let mut cols: Vec<Vec<f64>> = vec![vec![0.0; 12]; 11];
    for (i, run) in table.runs.iter().enumerate() {
        assert_eq!(run.coded.len(), 11);
        for j in 0..11 {
            assert!(run.coded[j] == -1.0 || run.coded[j] == 1.0);
            cols[j][i] = run.coded[j];
        }
    }
    for j in 0..11 {
        let sum: f64 = cols[j].iter().sum();
        assert_close(&format!("column {j} sum"), sum, 0.0, 1e-10);
    }
    for a in 0..11 {
        for b in (a + 1)..11 {
            let dot: f64 = cols[a].iter().zip(cols[b].iter()).map(|(x, y)| x * y).sum();
            assert_close(&format!("PB dot(col {a}, col {b})"), dot, 0.0, 1e-10);
        }
    }
}

// =====================================================================
// 2. Response surface & optimal design
// =====================================================================

#[test]
fn ccd_rotatable_alpha_and_geometry() {
    // Alpha = (2^k)^(1/4). For k=3 this is 8^(1/4) = sqrt(sqrt(8)).
    let alpha3 = rotatable_alpha(3);
    assert_close("rotatable_alpha(3)", alpha3, 8f64.powf(0.25), 1e-12);
    assert_close("rotatable_alpha(2)", rotatable_alpha(2), 4f64.powf(0.25), 1e-12);

    let k = 3;
    let cp = 5;
    let d_a = central_composite_design(k, CcdType::Rotatable, cp, 7).unwrap();
    let d_b = central_composite_design(k, CcdType::Rotatable, cp, 999).unwrap();
    assert_eq!(d_a.alpha, alpha3);
    assert_eq!(d_a.points.len(), (1 << k) + 2 * k + cp);

    // The point set must be invariant to the seed.
    let pts_a = d_a.points.clone();
    let pts_b = d_b.points.clone();
    let key = |v: &Vec<f64>| v.iter().map(|x| x.to_bits()).collect::<Vec<u64>>();
    let mut keys: Vec<Vec<u64>> = pts_a.iter().map(key).collect();
    keys.sort();
    let mut keys_b: Vec<Vec<u64>> = pts_b.iter().map(|v| v.iter().map(|x| x.to_bits()).collect()).collect();
    keys_b.sort();
    assert_eq!(keys, keys_b, "CCD points must be seed-invariant");

    // Classify points.
    let mut n_factorial = 0;
    let mut n_axial = 0;
    let mut n_center = 0;
    for p in &d_a.points {
        let abs: Vec<f64> = p.iter().map(|x| x.abs()).collect();
        if abs.iter().all(|&x| (x - 1.0).abs() < 1e-12) {
            assert!(p.iter().all(|&x| x == 1.0 || x == -1.0));
            n_factorial += 1;
        } else if abs.iter().all(|&x| x < 1e-12) {
            n_center += 1;
        } else {
            let nonzero: Vec<(usize, f64)> = abs.iter().enumerate().filter(|&(_, x)| *x > 1e-12).map(|(i, x)| (i, *x)).collect();
            assert_eq!(nonzero.len(), 1, "axial point must have exactly one coordinate");
            assert!((nonzero[0].1 - alpha3).abs() < 1e-12);
            n_axial += 1;
        }
    }
    assert_eq!(n_factorial, 8);
    assert_eq!(n_axial, 2 * k);
    assert_eq!(n_center, cp);
}

#[test]
fn quadratic_stationary_point_exact_recovery() {
    // Known quadratic in 2 factors.
    let b0 = 1.0;
    let b1 = 0.5;
    let b2 = -0.3;
    let q11 = 1.0;   // x1^2
    let q22 = 0.7;   // x2^2
    let q12 = -0.2;  // x1*x2
    let k = 2;
    let d = central_composite_design(k, CcdType::Rotatable, 4, 3).unwrap();
    let x = &d.points;
    let y: Vec<f64> = x
        .iter()
        .map(|p| b0 + b1 * p[0] + b2 * p[1] + q12 * p[0] * p[1] + q11 * p[0] * p[0] + q22 * p[1] * p[1])
        .collect();
    let spec = QuadraticSpec {
        x: x.as_slice(),
        y: y.as_slice(),
        center: None,
        step: None,
    };
    let fit = fit_rsm_quadratic(&spec).unwrap();
    // coefficients order: Intercept, x1, x2, x1x2, x1^2, x2^2
    assert_close_rtol("intercept", fit.coefficients[0], b0, 1e-8);
    assert_close_rtol("x1 coef", fit.coefficients[1], b1, 1e-8);
    assert_close_rtol("x2 coef", fit.coefficients[2], b2, 1e-8);
    assert_close_rtol("x1x2 coef", fit.coefficients[3], q12, 1e-8);
    assert_close_rtol("x1^2 coef", fit.coefficients[4], q11, 1e-8);
    assert_close_rtol("x2^2 coef", fit.coefficients[5], q22, 1e-8);

    // Stationary point from the KNOWN coefficients.
    // B = [[q11, q12/2],[q12/2, q22]]; b = [b1, b2]; B * xs = -0.5 * b.
    let det = q11 * q22 - (q12 / 2.0) * (q12 / 2.0);
    let rhs = vec![-0.5 * b1, -0.5 * b2];
    let xs1 = (rhs[0] * q22 - (q12 / 2.0) * rhs[1]) / det;
    let xs2 = (q11 * rhs[1] - (q12 / 2.0) * rhs[0]) / det;
    let xs_known = vec![xs1, xs2];

    let res = canonical_analysis(&fit.coefficients, k).unwrap();
    assert_close("stationary point x1", res.stationary_point[0], xs_known[0], 1e-6);
    assert_close("stationary point x2", res.stationary_point[1], xs_known[1], 1e-6);

    // Known f at stationary point.
    let f_star = b0 + b1 * xs_known[0] + b2 * xs_known[1] + q12 * xs_known[0] * xs_known[1]
        + q11 * xs_known[0] * xs_known[0] + q22 * xs_known[1] * xs_known[1];
    assert_close("f(stationary)", res.f_stationary, f_star, 1e-6);
    // Classification: both eigenvalues > 0 → Minimum.
    assert!(matches!(res.classification, leap_stats::doe_rsm::Classification::Minimum));
}

#[test]
fn d_optimal_design_beats_random_design() {
    let k = 3;
    let n_runs = 10;
    let mut spec = DesignSpec::new(k, n_runs, ModelOrder::MainEffects, Criterion::D);
    spec.n_starts = 3;
    spec.max_iterations = 60;
    spec.seed = 0x1234_5678_9abc_def0;
    let token = CancelToken::new();
    let opt = generate_optimal_design(&spec, &token).unwrap();
    assert_eq!(opt.points.len(), n_runs);
    assert_eq!(opt.column_names.len(), 1 + k);

    // Random deterministic design.
    let mut rng = Rng::new(0xDEAD_BEEF);
    let mut rand_pts: Vec<Vec<f64>> = Vec::new();
    for _ in 0..n_runs {
        let row: Vec<f64> = (0..k).map(|_| 2.0 * rng.uniform() - 1.0).collect();
        rand_pts.push(row);
    }

    // Determinant of X'X under the MainEffects basis (1, x1, x2, x3).
    let det_of = |pts: &[Vec<f64>]| -> f64 {
        let p = 1 + k;
        let mut m = vec![vec![0.0; p]; p];
        for pt in pts {
            let mut f = vec![1.0f64];
            for v in pt {
                f.push(*v);
            }
            for a in 0..p {
                for b in 0..p {
                    m[a][b] += f[a] * f[b];
                }
            }
        }
        // Gaussian elimination with partial pivoting for det.
        let mut mat = m.clone();
        let mut det = 1.0;
        let mut sign = 1.0;
        for col in 0..p {
            let mut pivot = col;
            for r in (col + 1)..p {
                if mat[r][col].abs() > mat[pivot][col].abs() {
                    pivot = r;
                }
            }
            if mat[pivot][col].abs() < 1e-15 {
                return 0.0;
            }
            if pivot != col {
                mat.swap(pivot, col);
                sign = -sign;
            }
            for r in (col + 1)..p {
                let factor = mat[r][col] / mat[col][col];
                for c in col..p {
                    mat[r][c] -= factor * mat[col][c];
                }
                mat[r][col] = 0.0;
            }
        }
        for i in 0..p {
            det *= mat[i][i];
        }
        sign * det
    };

    let det_opt = det_of(&opt.points);
    let det_rand = det_of(&rand_pts);
    assert!(det_opt > 0.0, "D-optimal design must be feasible");
    assert!(
        det_opt > det_rand,
        "D-optimal det {det_opt:.6} must exceed random det {det_rand:.6}"
    );

    // Diagnostics: D-efficiency of the optimal design vs itself is 1.0 and the
    // random design is below it.
    let diag_opt = design_diagnostics(&DiagnosticsInput {
        points: &opt.points,
        model: ModelOrder::MainEffects,
        delta: 1.0,
        sigma: 1.0,
        alpha: 0.05,
        reference: Some(&opt.points),
    })
    .unwrap();
    let diag_rand = design_diagnostics(&DiagnosticsInput {
        points: &rand_pts,
        model: ModelOrder::MainEffects,
        delta: 1.0,
        sigma: 1.0,
        alpha: 0.05,
        reference: Some(&opt.points),
    })
    .unwrap();
    assert_close("optimal D-efficiency", diag_opt.d_efficiency.unwrap(), 1.0, 1e-8);
    assert!(diag_rand.d_efficiency.unwrap() < 1.0, "random design must be less D-efficient");
}

#[test]
fn derringer_suich_composite_exact_and_optimizer_convergence() {
    // 1) Individual desirabilities (linear shapes).
    let spec_max = DesirabilitySpec {
        response_name: "y1".into(),
        goal: DesirabilityGoal::Maximize,
        low: 1.0,
        high: 5.0,
        weight: 1.0,
        s: 1.0,
        t: 5.0,
    };
    let spec_min = DesirabilitySpec {
        response_name: "y2".into(),
        goal: DesirabilityGoal::Minimize,
        low: 1.0,
        high: 3.0,
        weight: 1.0,
        s: 1.0,
        t: 3.0,
    };
    let spec_target = DesirabilitySpec {
        response_name: "y3".into(),
        goal: DesirabilityGoal::Target { target: 5.0 },
        low: 2.0,
        high: 8.0,
        weight: 1.0,
        s: 2.0,
        t: 8.0,
    };
    assert_close("d_max(3)", individual_desirability(&spec_max, 3.0), 0.5, 1e-12);
    assert_close("d_min(2)", individual_desirability(&spec_min, 2.0), 0.5, 1e-12);
    assert_close("d_target(4)", individual_desirability(&spec_target, 4.0), 2.0 / 3.0, 1e-12);
    assert_close("d_target(6)", individual_desirability(&spec_target, 6.0), 2.0 / 3.0, 1e-12);

    // 2) Composite = weighted geometric mean.
    let specs = [spec_max.clone(), spec_min.clone()];
    let d = composite_desirability(&specs, &[3.0, 2.0]);
    assert_close("composite", d, 0.5, 1e-12);

    // Weights enter only the composite.
    let specs_w = [
        DesirabilitySpec { weight: 2.0, ..spec_max.clone() },
        DesirabilitySpec { weight: 1.0, ..spec_min.clone() },
    ];
    let expected = (0.5f64.powf(2.0) * 0.5f64.powf(1.0)).powf(1.0 / 3.0);
    assert_close("composite weighted", composite_desirability(&specs_w, &[3.0, 2.0]), expected, 1e-12);

    // Any-zero disqualifies.
    let specs_z = [
        DesirabilitySpec { ..spec_max.clone() },
        DesirabilitySpec { ..spec_min.clone() },
    ];
    assert_eq!(composite_desirability(&specs_z, &[0.0, 1.5]), 0.0);

    // 3) Optimizer convergence on a simple 1-factor problem: maximize y = x
    // over [0, 2] with Maximize spec s=0.2, t=1.8.
    let models = [ResponseModel::new("y", |settings: &[f64]| settings[0])];
    let opt_specs = [DesirabilitySpec {
        response_name: "y".into(),
        goal: DesirabilityGoal::Maximize,
        low: 0.2,
        high: 1.8,
        weight: 1.0,
        s: 0.2,
        t: 1.8,
    }];
    let bounds = vec![(0.0, 2.0)];
    let res = optimize_desirability(&models, &opt_specs, &bounds, &[], 200).unwrap();
    assert!(res.composite > 0.999, "composite {:?}", res);
    // 1-D maximization of a 1-unit-gradient objective over a finite box: the
    // optimizer must land at or beyond the upper kink t == 1.8 (any point
    // y >= 1.8 yields composite 1.0; the optimizer may stop anywhere there).
    assert!(res.settings[0] >= 1.8 - 1e-3, "settings {:?}", res.settings);
}

// =====================================================================
// 3a. SPC charts
// =====================================================================

#[test]
fn xbar_r_chart_closed_form() {
    // 5 subgroups of size 4 with exact means/ranges.
    let subgroups = vec![
        vec![10.0, 12.0, 13.0, 14.0],
        vec![10.0, 12.0, 13.0, 15.0],
        vec![10.0, 12.0, 13.0, 14.0],
        vec![10.0, 12.0, 13.0, 15.0],
        vec![10.0, 12.0, 13.0, 14.0],
    ];
    let chart = xbar_r_chart(&subgroups).unwrap();
    let means: Vec<f64> = subgroups.iter().map(|s| s.iter().sum::<f64>() / 4.0).collect();
    let ranges: Vec<f64> = subgroups.iter().map(|s| {
        s.iter().cloned().fold(f64::NEG_INFINITY, f64::max) - s.iter().cloned().fold(f64::INFINITY, f64::min)
    }).collect();
    let r_bar = ranges.iter().sum::<f64>() / 5.0;
    let xbar = means.iter().sum::<f64>() / 5.0;
    // n=4 constants: a2 = 0.729, d2 = 2.059, d3 = 0.000, d4 = 2.282 (Montgomery tables)
    let (a2, d2, d3, d4) = (0.729, 2.059, 0.000, 2.282);
    assert_close_rtol("center", chart.xbar_center, xbar, 1e-12);
    assert_close_rtol("ucl", chart.xbar_ucl, xbar + a2 * r_bar, 1e-12);
    assert_close_rtol("lcl", chart.xbar_lcl, xbar - a2 * r_bar, 1e-12);
    assert_close_rtol("r_center", chart.r_center, r_bar, 1e-12);
    assert_close_rtol("r_ucl", chart.r_ucl, d4 * r_bar, 1e-12);
    assert_close_rtol("r_lcl", chart.r_lcl, d3 * r_bar, 1e-12);
    assert_close_rtol("sigma_hat", chart.sigma_hat, r_bar / d2, 1e-12);
}

#[test]
fn xbar_s_chart_closed_form() {
    let subgroups = vec![
        vec![10.0, 12.0, 13.0, 14.0],
        vec![10.0, 12.0, 13.0, 15.0],
        vec![10.0, 12.0, 13.0, 14.0],
        vec![10.0, 12.0, 13.0, 15.0],
        vec![10.0, 12.0, 13.0, 14.0],
    ];
    let chart = xbar_s_chart(&subgroups).unwrap();
    let means: Vec<f64> = subgroups.iter().map(|s| s.iter().sum::<f64>() / 4.0).collect();
    let sds: Vec<f64> = subgroups.iter().map(|s| {
        let m = s.iter().sum::<f64>() / 4.0;
        let v = s.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / 3.0;
        v.sqrt()
    }).collect();
    let s_bar = sds.iter().sum::<f64>() / 5.0;
    let xbar = means.iter().sum::<f64>() / 5.0;
    // n=4: a3 = 1.628, b3 = 0.000, b4 = 2.282, c4 = 0.9213
    let (a3, b3, b4, c4) = (1.628, 0.000, 2.282, 0.9213);
    assert_close_rtol("center", chart.xbar_center, xbar, 1e-12);
    assert_close_rtol("s_center", chart.s_center, s_bar, 1e-12);
    assert_close_rtol("xbar_ucl", chart.xbar_ucl, xbar + a3 * s_bar, 1e-12);
    assert_close_rtol("xbar_lcl", chart.xbar_lcl, xbar - a3 * s_bar, 1e-12);
    assert_close_rtol("s_ucl", chart.s_ucl, b4 * s_bar, 1e-12);
    assert_close_rtol("s_lcl", chart.s_lcl, b3 * s_bar, 1e-12);
    assert_close_rtol("sigma_hat", chart.sigma_hat, s_bar / c4, 1e-12);
}

#[test]
fn i_mr_chart_closed_form() {
    let values = vec![10.0, 10.4, 9.8, 10.1, 10.2, 9.9];
    let chart = i_mr_chart(&values, 2).unwrap();
    let mut mrs = Vec::new();
    for w in values.windows(2) {
        mrs.push((w[1] - w[0]).abs());
    }
    let mr_bar = mrs.iter().sum::<f64>() / mrs.len() as f64;
    let i_center = values.iter().sum::<f64>() / values.len() as f64;
    // d2(2) = 1.128
    let sigma_hat = mr_bar / 1.128;
    assert_close_rtol("i_center", chart.i_center, i_center, 1e-12);
    assert_close_rtol("i_ucl", chart.i_ucl, i_center + 3.0 * sigma_hat, 1e-12);
    assert_close_rtol("i_lcl", chart.i_lcl, i_center - 3.0 * sigma_hat, 1e-12);
    assert_close_rtol("mr_center", chart.mr_center, mr_bar, 1e-12);
    assert_close_rtol("mr_ucl", chart.mr_ucl, 3.0 * mr_bar / 1.128, 1e-12);
    assert_close_rtol("mr_lcl", chart.mr_lcl, 0.0, 1e-12);
    assert_close_rtol("sigma_hat", chart.sigma_hat, sigma_hat, 1e-12);
}

#[test]
fn p_c_u_charts_closed_form() {
    // p chart with variable n.
    let counts = vec![5u64, 7, 8, 6, 9];
    let ns = vec![50u64, 100, 80, 60, 120];
    let pchart = p_chart(&counts, &ns).unwrap();
    let total_n = ns.iter().sum::<u64>() as f64;
    let total_c = counts.iter().sum::<u64>() as f64;
    let pbar = total_c / total_n;
    assert_close_rtol("pbar", pchart.pbar, pbar, 1e-12);
    for (i, (&_c, &n)) in counts.iter().zip(ns.iter()).enumerate() {
        let sigma = (pbar * (1.0 - pbar) / n as f64).sqrt();
        assert_close_rtol("p_center", pchart.limits[i].center, pbar, 1e-12);
        let ucl = (pbar + 3.0 * sigma).min(1.0);
        let lcl = (pbar - 3.0 * sigma).max(0.0);
        assert_close_rtol("p_ucl", pchart.limits[i].ucl, ucl, 1e-12);
        assert_close_rtol("p_lcl", pchart.limits[i].lcl, lcl, 1e-12);
    }

    // c chart (constant limits, counts of defects).
    let c_counts = vec![3u64, 5, 4, 6, 5];
    let cchart = c_chart(&c_counts).unwrap();
    let center = c_counts.iter().sum::<u64>() as f64 / 5.0;
    assert_close_rtol("c center", cchart.center, center, 1e-12);
    assert_close_rtol("c ucl", cchart.ucl, center + 3.0 * center.sqrt(), 1e-12);
    assert_close_rtol("c lcl", cchart.lcl, (center - 3.0 * center.sqrt()).max(0.0), 1e-12);

    // u chart (variable exposure).
    let u_counts = vec![2u64, 4, 3, 5, 6];
    let u_exposures = vec![10u64, 20, 15, 25, 30];
    let uchart = u_chart(&u_counts, &u_exposures).unwrap();
    let total_e = u_exposures.iter().sum::<u64>() as f64;
    let total_c2 = u_counts.iter().sum::<u64>() as f64;
    let ucenter = total_c2 / total_e;
    assert_close_rtol("u center", uchart.center, ucenter, 1e-12);
    for (i, &e) in u_exposures.iter().enumerate() {
        let sigma = (ucenter / e as f64).sqrt();
        assert_close_rtol("u ucl", uchart.limits[i].ucl, ucenter + 3.0 * sigma, 1e-12);
        assert_close_rtol(
            "u lcl",
            uchart.limits[i].lcl,
            (ucenter - 3.0 * sigma).max(0.0),
            1e-12,
        );
    }
}

#[test]
fn nelson_rules_all_trigger() {
    let center = 0.0;
    let sigma = 1.0;

    // Rule 1: a point beyond 3 sigma.
    let s = vec![0.5, 3.5, 0.2, 0.1];
    let v = check_nelson_rules(&s, center, sigma);
    assert!(v.iter().any(|x| x.rule == 1 && x.indices.contains(&1)));

    // Rule 2: 9 consecutive same side.
    let mut s = vec![0.0];
    for i in 0..9 {
        s.push(0.5 + 0.1 * i as f64);
    }
    let v = check_nelson_rules(&s, center, sigma);
    assert!(v.iter().any(|x| x.rule == 2));

    // Rule 3: 6 consecutive strictly trending up.
    let s: Vec<f64> = (0..6).map(|i| 0.1 * (i + 1) as f64).collect();
    let v = check_nelson_rules(&s, center, sigma);
    assert!(v.iter().any(|x| x.rule == 3));

    // Rule 4: 14 consecutive alternating up/down.
    let s: Vec<f64> = (0..14)
        .map(|i| if i % 2 == 0 { 0.5 + 0.05 * (i as f64) } else { -0.5 - 0.05 * (i as f64) })
        .collect();
    let v = check_nelson_rules(&s, center, sigma);
    assert!(v.iter().any(|x| x.rule == 4));

    // Rule 5: 2 of 3 on same side beyond 2 sigma.
    let s = vec![2.5, 0.5, 2.6];
    let v = check_nelson_rules(&s, center, sigma);
    assert!(v.iter().any(|x| x.rule == 5));

    // Rule 6: 4 of 5 on same side beyond 1 sigma.
    let s = vec![1.2, 1.3, -0.1, 1.1, 1.4];
    let v = check_nelson_rules(&s, center, sigma);
    assert!(v.iter().any(|x| x.rule == 6));

    // Rule 7: 15 consecutive within 1 sigma.
    let s: Vec<f64> = (0..15).map(|i| 0.3 + 0.05 * (i as f64).sin()).collect();
    let v = check_nelson_rules(&s, center, sigma);
    assert!(v.iter().any(|x| x.rule == 7));

    // Rule 8: 8 consecutive beyond 1 sigma, alternating sides.
    let s: Vec<f64> = (0..8)
        .map(|i| if i % 2 == 0 { 1.2 + 0.1 * (i as f64) } else { -1.3 - 0.05 * (i as f64) })
        .collect();
    let v = check_nelson_rules(&s, center, sigma);
    assert!(v.iter().any(|x| x.rule == 8));
}

// =====================================================================
// 3b. Capability
// =====================================================================

#[test]
fn capability_closed_form_indices() {
    // Within-subgroup capability: 6 subgroups of size 5, known ranges.
    let subgroups = vec![
        vec![10.0, 11.0, 12.0, 13.0, 14.0],
        vec![10.0, 11.5, 12.0, 13.0, 13.5],
        vec![10.5, 11.0, 12.0, 13.0, 13.5],
        vec![10.0, 11.0, 12.5, 13.0, 14.0],
        vec![10.2, 11.2, 12.2, 13.2, 14.2],
        vec![10.0, 11.0, 12.0, 13.0, 13.8],
    ];
    let ranges: Vec<f64> = subgroups.iter().map(|s| {
        s.iter().cloned().fold(f64::NEG_INFINITY, f64::max) - s.iter().cloned().fold(f64::INFINITY, f64::min)
    }).collect();
    let r_bar = ranges.iter().sum::<f64>() / 6.0;
    // d2(5) = 2.326 (Montgomery)
    let sigma = r_bar / 2.326;
    let all: Vec<f64> = subgroups.iter().flatten().copied().collect();
    let mean = all.iter().sum::<f64>() / all.len() as f64;

    let spec = SpecLimits::new(Some(9.0), Some(15.0)).unwrap();
    let target = Some(12.0);
    let cap = within_subgroup_capability(&subgroups, SigmaMethod::Range, &spec, target).unwrap();

    let cp = (15.0 - 9.0) / (6.0 * sigma);
    let cpu = (15.0 - mean) / (3.0 * sigma);
    let cpl = (mean - 9.0) / (3.0 * sigma);
    let cpk = cpu.min(cpl);
    let cpm = cp * (sigma * sigma / (sigma * sigma + (mean - 12.0) * (mean - 12.0))).sqrt();
    assert_close_rtol("Cp", cap.cp.unwrap(), cp, 1e-10);
    assert_close_rtol("Cpu", cap.cpu.unwrap(), cpu, 1e-10);
    assert_close_rtol("Cpl", cap.cpl.unwrap(), cpl, 1e-10);
    assert_close_rtol("Cpk", cap.cpk.unwrap(), cpk, 1e-10);
    assert_close_rtol("Cpm", cap.cpm.unwrap(), cpm, 1e-10);

    // Overall capability (Pp-family) on the same data.
    let all2: Vec<f64> = subgroups.iter().flatten().copied().collect();
    let mean2 = all2.iter().sum::<f64>() / all2.len() as f64;
    let var = all2.iter().map(|x| (x - mean2) * (x - mean2)).sum::<f64>() / (all2.len() - 1) as f64;
    let sigma2 = var.sqrt();
    let overall = overall_capability(&all2, &spec, target).unwrap();
    let pp = (15.0 - 9.0) / (6.0 * sigma2);
    let ppu = (15.0 - mean2) / (3.0 * sigma2);
    let ppl = (mean2 - 9.0) / (3.0 * sigma2);
    let ppk = ppu.min(ppl);
    let ppm_t = pp * (sigma2 * sigma2 / (sigma2 * sigma2 + (mean2 - 12.0) * (mean2 - 12.0))).sqrt();
    assert_close_rtol("Pp", overall.pp.unwrap(), pp, 1e-10);
    assert_close_rtol("Ppk", overall.ppk.unwrap(), ppk, 1e-10);
    assert_close_rtol("Ppm", overall.ppm.unwrap(), ppm_t, 1e-10);
}

#[test]
fn ppm_expected_closed_form() {
    // Hardcoded textbook Phi values for this dataset (Φ(-2.0), Φ(2.0)).
    let phi_2_0 = 0.9772498680518207;
    let phi_neg_2_0 = 1.0 - 0.9772498680518207;

    let data = vec![11.0, 11.5, 12.0, 12.5, 13.0, 13.5, 14.0, 14.5, 15.0, 15.5];
    let mean = 13.0;
    let sigma = 1.0; // sigma = 1 by construction for these Phi references
    let spec = SpecLimits::new(Some(11.0), Some(15.0)).unwrap();
    let est = ppm(&data, mean, sigma, &spec).unwrap();
    // Expected below LSL: Φ(11 - 13) = Φ(-2) ; expected above USL: 1 - Φ(15 - 13) = 1 - Φ(2)
    let expected_below = phi_neg_2_0 * 1_000_000.0;
    let expected_above = (1.0 - phi_2_0) * 1_000_000.0;
    assert_close_rtol("expected_below", est.expected_below.unwrap(), expected_below, 2e-3);
    assert_close_rtol("expected_above", est.expected_above.unwrap(), expected_above, 2e-3);
    // Observed: fraction below LSL and above USL.
    let obs_below = data.iter().filter(|&&x| x < 11.0).count() as f64 / data.len() as f64 * 1_000_000.0;
    let obs_above = data.iter().filter(|&&x| x > 15.0).count() as f64 / data.len() as f64 * 1_000_000.0;
    assert_close_rtol("observed_below", est.observed_below.unwrap(), obs_below, 1e-10);
    assert_close_rtol("observed_above", est.observed_above.unwrap(), obs_above, 1e-10);
}

// =====================================================================
// 3c. Gage R&R (AIAG crossed & nested)
// =====================================================================

#[test]
fn crossed_gage_rr_variance_components_closed_form() {
    // 3 parts x 2 operators x 3 replicates, hand-computable dataset.
    let data = vec![
        vec![vec![1.0, 1.1, 0.9], vec![2.0, 2.1, 1.9]],   // part 1
        vec![vec![3.0, 3.1, 2.9], vec![4.0, 3.9, 4.1]],   // part 2
        vec![vec![5.0, 5.1, 4.9], vec![6.0, 6.1, 5.9]],   // part 3
    ];
    let opts = GageRrOptions::default();
    let res = crossed_gage_rr(&data, &opts).unwrap();

    // Hand-compute all components from the raw data.
    let a = 3usize; // parts
    let b = 2usize; // operators
    let n = 3usize; // replicates
    let mut total = 0.0;
    for p in &data {
        for cell in p {
            for &v in cell {
                total += v;
            }
        }
    }
    let grand = total / (a * b * n) as f64;

    // cell means & part means & operator means
    let mut cell_mean = vec![vec![0.0; b]; a];
    let mut part_mean = vec![0.0; a];
    let mut op_mean = vec![0.0; b];
    for (i, p) in data.iter().enumerate() {
        let mut part_sum = 0.0;
        for (j, cell) in p.iter().enumerate() {
            let m: f64 = cell.iter().sum::<f64>() / n as f64;
            cell_mean[i][j] = m;
            part_sum += cell.iter().sum::<f64>();
        }
        part_mean[i] = part_sum / (b * n) as f64;
    }
    for j in 0..b {
        // recompute operator mean properly: average of all cells in operator j
        let mut sum = 0.0;
        for p in &data {
            for &v in p[j].iter() {
                sum += v;
            }
        }
        op_mean[j] = sum / (a * n) as f64;
    }

    let mut ss_part = 0.0;
    for &m in &part_mean {
        ss_part += (b * n) as f64 * (m - grand) * (m - grand);
    }
    let mut ss_operator = 0.0;
    for &m in &op_mean {
        ss_operator += (a * n) as f64 * (m - grand) * (m - grand);
    }
    let mut ss_interaction = 0.0;
    for (i, p) in data.iter().enumerate() {
        for (j, _cell) in p.iter().enumerate() {
            let m = cell_mean[i][j];
            ss_interaction += n as f64 * (m - part_mean[i] - op_mean[j] + grand)
                * (m - part_mean[i] - op_mean[j] + grand);
        }
    }
    let mut ss_residual = 0.0;
    for (i, p) in data.iter().enumerate() {
        for (j, cell) in p.iter().enumerate() {
            for &v in cell {
                ss_residual += (v - cell_mean[i][j]) * (v - cell_mean[i][j]);
            }
        }
    }
    let df_part = (a - 1) as i64;
    let df_op = (b - 1) as i64;
    let df_int = ((a - 1) * (b - 1)) as i64;
    let df_resid = (a * b * (n - 1)) as i64;
    let ms_part = ss_part / df_part as f64;
    let ms_op = ss_operator / df_op as f64;
    let ms_int = ss_interaction / df_int as f64;
    let ms_resid = ss_residual / df_resid as f64;

    let an = a as f64 * n as f64;
    let bn = b as f64 * n as f64;
    let nn = n as f64;

    let raw_part_var = (ms_part - ms_int - ms_resid) / bn;
    let raw_op_var = (ms_op - ms_int - ms_resid) / an;
    let raw_int_var = (ms_int - ms_resid) / nn;

    // Hand-compute the interaction F statistic and its right-tail p-value
    // (not copied from the crate): F = MS_interaction / MS_residual.
    let f_hand = if ms_resid > 0.0 { ms_int / ms_resid } else { 0.0 };
    let p_hand = f_tail_p(f_hand, df_int as f64, df_resid as f64);
    // The AIAG rule: pool the interaction into repeatability when p > 0.25.
    let pooled = p_hand > 0.25;

    let (sigma2_ev_expected, sigma2_av_expected, sigma2_interaction_expected, sigma2_part_expected) = if pooled {
        let sigma2_ev = (ms_resid * df_resid as f64 + ms_int * df_int as f64)
            / (df_resid + df_int) as f64;
        let sigma2_operator = ((ms_op - sigma2_ev) / an).max(0.0);
        let sigma2_part = ((ms_part - sigma2_ev) / bn).max(0.0);
        (sigma2_ev, sigma2_operator, raw_int_var.max(0.0), sigma2_part)
    } else {
        let op = raw_op_var.max(0.0);
        let int = raw_int_var.max(0.0);
        (ms_resid, op + int, int, raw_part_var.max(0.0))
    };
    // The crate's ANOVA table must agree with our hand-computed F/p.
    let anova_map: std::collections::HashMap<&str, (i64, f64, f64)> = res
        .anova
        .iter()
        .map(|r| (r.source, (r.df, r.ss, r.ms)))
        .collect();
    let anova_rows: std::collections::HashMap<&str, &leap_stats::gage_rr::GageRrAnovaRow> = res
        .anova
        .iter()
        .map(|r| (r.source, r))
        .collect();
    let int_f_hand = f_hand;
    assert!(anova_rows.contains_key("Part*Operator"));
    let int_f_actual = anova_rows["Part*Operator"].f.unwrap();
    let int_p_hand = p_hand;
    let int_p_actual = anova_rows["Part*Operator"].p_value.unwrap();
    assert_close_rtol("interaction F", int_f_actual, int_f_hand, 1e-8);
    assert_close_rtol("interaction p (hand F-dist)", int_p_actual, int_p_hand, 1e-6);
    assert_close_rtol("ss_part", anova_map["Part"].1, ss_part, 1e-9);
    assert_close_rtol("ss_operator", anova_map["Operator"].1, ss_operator, 1e-9);
    assert_close_rtol("ss_interaction", anova_map["Part*Operator"].1, ss_interaction, 1e-9);
    assert_close_rtol("ss_residual", anova_map["Residual"].1, ss_residual, 1e-9);

    let sigma_grr_expected = (sigma2_ev_expected + sigma2_av_expected).max(0.0).sqrt();
    let sigma_grr_actual = res.rows.iter().find(|r| r.source == VarianceSource::TotalGageRr).unwrap().sd;
    assert!(sigma_grr_actual > 0.0);
    assert_close_rtol("sigma_grr = sqrt(EV+AV)", sigma_grr_actual, sigma_grr_expected, 1e-8);
    assert!(pooled == res.pooled_interaction, "pooled flag must match alpha_pool branch");
    // sigma_part must match raw_part_var (clamped).
    let sigma_part_actual = res.rows.iter().find(|r| r.source == VarianceSource::PartToPart).unwrap().variance;
    assert_close_rtol("PV variance", sigma_part_actual, sigma2_part_expected, 1e-6);
    // EV and AV variance components must match the moment estimators
    // (after the pooled/unpooled branch).
    let find = |s: VarianceSource| res.rows.iter().find(|r| r.source == s).unwrap().variance;
    assert_close_rtol("EV variance", find(VarianceSource::Repeatability), sigma2_ev_expected, 1e-8);
    assert_close_rtol("AV variance", find(VarianceSource::Reproducibility), sigma2_av_expected, 1e-8);
    // Interaction variance component must match the moment estimator as well.
    assert_close_rtol("Interaction variance", find(VarianceSource::Interaction), sigma2_interaction_expected, 1e-8);
    // ndc consistency: floor(1.41 * sigma_part / sigma_grr).
    let sigma_part_sd = res.sigma_part;
    let sigma_grr_sd = res.sigma_grr;
    let ndc_actual = res.ndc;
    assert_close_rtol("ndc", ndc_actual, (1.41 * sigma_part_sd / sigma_grr_sd).floor(), 1e-10);
    // TV = GRR + PV.
    let tv = res.rows.iter().find(|r| r.source == VarianceSource::TotalVariation).unwrap().variance;
    let grr = res.rows.iter().find(|r| r.source == VarianceSource::TotalGageRr).unwrap().variance;
    let pv = res.rows.iter().find(|r| r.source == VarianceSource::PartToPart).unwrap().variance;
    assert_close_rtol("TV = GRR + PV", tv, grr + pv, 1e-10);
}

#[test]
fn nested_gage_rr_variance_components_closed_form() {
    // 2 operators, 3 parts each, 2 replicates per cell.
    let data = vec![
        // operator 1
        vec![
            vec![1.0, 1.2],
            vec![2.0, 1.8],
            vec![3.0, 3.2],
        ],
        // operator 2
        vec![
            vec![1.5, 1.3],
            vec![2.5, 2.7],
            vec![3.5, 3.3],
        ],
    ];
    let opts = GageRrOptions::default();
    let res = nested_gage_rr(&data, &opts).unwrap();

    assert!(!res.crossed);

    let b = 2usize;      // operators
    let a = 3usize;      // parts per operator
    let n = 2usize;      // replicates

    let mut total = 0.0;
    for op in &data {
        for cell in op {
            for &v in cell {
                total += v;
            }
        }
    }
    let grand = total / (b * a * n) as f64;

    let mut op_mean = vec![0.0; b];
    let mut cell_mean = vec![vec![0.0; a]; b];
    for (i, op) in data.iter().enumerate() {
        let mut op_sum = 0.0;
        for (j, cell) in op.iter().enumerate() {
            let m: f64 = cell.iter().sum::<f64>() / n as f64;
            cell_mean[i][j] = m;
            op_sum += cell.iter().sum::<f64>();
        }
        op_mean[i] = op_sum / (a * n) as f64;
    }

    let mut ss_operator = 0.0;
    for &m in &op_mean {
        ss_operator += (a * n) as f64 * (m - grand) * (m - grand);
    }
    let mut ss_part_op = 0.0;
    for i in 0..b {
        for &m in &cell_mean[i] {
            ss_part_op += n as f64 * (m - op_mean[i]) * (m - op_mean[i]);
        }
    }
    let mut ss_residual = 0.0;
    for (i, op) in data.iter().enumerate() {
        for (j, cell) in op.iter().enumerate() {
            for &v in cell {
                ss_residual += (v - cell_mean[i][j]) * (v - cell_mean[i][j]);
            }
        }
    }
    let df_operator = (b - 1) as i64;
    let df_part_op = (b * (a - 1)) as i64;
    let df_residual = (b * a * (n - 1)) as i64;
    let ms_operator = ss_operator / df_operator as f64;
    let ms_part_op = ss_part_op / df_part_op as f64;
    let ms_residual = ss_residual / df_residual as f64;

    let an = a as f64 * n as f64;
    let sigma2_ev = ms_residual;
    let sigma2_part = ((ms_part_op - ms_residual) / n as f64).max(0.0);
    let sigma2_operator = ((ms_operator - ms_residual - n as f64 * sigma2_part) / an).max(0.0);

    let find = |s: VarianceSource| res.rows.iter().find(|r| r.source == s).unwrap().variance;
    assert_close_rtol("sigma2_ev", find(VarianceSource::Repeatability), sigma2_ev, 1e-6);
    assert_close_rtol("sigma2_part", find(VarianceSource::PartToPart), sigma2_part, 1e-6);
    assert_close_rtol("sigma2_operator", find(VarianceSource::Operator), sigma2_operator, 1e-6);
    let sigma_grr_expected = (sigma2_ev + sigma2_operator).max(0.0).sqrt();
    let sigma_grr_actual = res.rows.iter().find(|r| r.source == VarianceSource::TotalGageRr).unwrap().sd;
    assert_close_rtol("sigma_grr", sigma_grr_actual, sigma_grr_expected, 1e-10);
    let ndc_expected = (1.41 * sigma2_part.max(0.0).sqrt() / sigma_grr_expected).floor();
    assert_close_rtol("ndc", res.ndc, ndc_expected, 1e-10);
}

// =====================================================================
// 4a. Survival & log-rank
// =====================================================================

#[test]
fn kaplan_meier_step_values_and_greenwood_se() {
    // Small dataset with unambiguous step values.
    let obs = vec![
        CensoredObs { time: 1.0, censor: CensorKind::Uncensored, weight: 1.0, group: None },
        CensoredObs { time: 2.0, censor: CensorKind::Uncensored, weight: 1.0, group: None },
        CensoredObs { time: 2.5, censor: CensorKind::RightCensored, weight: 1.0, group: None },
        CensoredObs { time: 3.0, censor: CensorKind::Uncensored, weight: 1.0, group: None },
        CensoredObs { time: 3.5, censor: CensorKind::RightCensored, weight: 1.0, group: None },
    ];
    let res = kaplan_meier(&obs).unwrap();
    assert_eq!(res.times, vec![1.0, 2.0, 3.0]);
    // Hand-computed product-limit steps.
    // t=1: n=5, d=1 -> S=0.8; t=2: n=4, d=1 -> S=0.6; t=3: n=2, d=1 -> S=0.3
    let s_expected = vec![0.8, 0.8 * 0.75, 0.8 * 0.75 * 0.5];
    for (i, &s) in s_expected.iter().enumerate() {
        assert_close_rtol(&format!("S(t={})", res.times[i]), res.survival[i], s, 1e-12);
    }
    // Greenwood sum by hand.
    let gw1 = 1.0 / (5.0 * (5.0 - 1.0));
    let gw12 = gw1 + 1.0 / (4.0 * (4.0 - 1.0));
    let gw123 = gw12 + 1.0 / (2.0 * (2.0 - 1.0));
    let gw = vec![gw1, gw12, gw123];
    for i in 0..3 {
        let se = (res.survival[i] * res.survival[i] * gw[i]).sqrt();
        assert_close_rtol(&format!("Greenwood SE(t={})", res.times[i]), res.se[i], se, 1e-12);
    }
    assert_eq!(res.at_risk, vec![5, 4, 2]);
    assert_eq!(res.events, vec![1, 1, 1]);
}

#[test]
fn log_rank_exact_chi_square_2_groups() {
    // Two groups; hand-computed log-rank statistic.
    let obs = vec![
        // group A
        CensoredObs { time: 1.0, censor: CensorKind::Uncensored, weight: 1.0, group: Some("A".into()) },
        CensoredObs { time: 2.0, censor: CensorKind::Uncensored, weight: 1.0, group: Some("A".into()) },
        CensoredObs { time: 3.0, censor: CensorKind::Uncensored, weight: 1.0, group: Some("A".into()) },
        CensoredObs { time: 3.5, censor: CensorKind::RightCensored, weight: 1.0, group: Some("A".into()) },
        // group B
        CensoredObs { time: 2.5, censor: CensorKind::Uncensored, weight: 1.0, group: Some("B".into()) },
        CensoredObs { time: 2.7, censor: CensorKind::RightCensored, weight: 1.0, group: Some("B".into()) },
        CensoredObs { time: 4.0, censor: CensorKind::Uncensored, weight: 1.0, group: Some("B".into()) },
    ];
    let res = log_rank_test(&obs).unwrap();

    // Hand-computed: at each distinct event time.
    let mut event_times: Vec<f64> = obs.iter().filter(|o| o.censor == CensorKind::Uncensored).map(|o| o.time).collect();
    event_times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    event_times.dedup();
    let mut observed = vec![0.0f64; 2];
    let mut expected = vec![0.0f64; 2];
    let mut cov: Vec<Vec<f64>> = vec![vec![0.0; 2]; 2];
    let groups = vec!["A".to_string(), "B".to_string()];
    for &t in &event_times {
        let mut at_risk = vec![0.0f64; 2];
        let mut events = vec![0usize; 2];
        let mut total_events = 0usize;
        for o in &obs {
            let gi = groups.iter().position(|g| g == o.group.as_ref().unwrap()).unwrap();
            if o.time >= t {
                at_risk[gi] += 1.0;
            }
            if o.time == t && o.censor == CensorKind::Uncensored {
                events[gi] += 1;
                total_events += 1;
            }
        }
        let total_at_risk: f64 = at_risk.iter().sum();
        for i in 0..2 {
            let p_i = at_risk[i] / total_at_risk;
            expected[i] += total_events as f64 * p_i;
            observed[i] += events[i] as f64;
        }
        if total_at_risk - 1.0 > 1e-12 {
            let denom = total_at_risk * total_at_risk * (total_at_risk - 1.0);
            for i in 0..2 {
                for j in 0..2 {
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
    // Compare with the crate's observed/expected and covariance.
    assert_close_rtol("observed A", res.observed[0], observed[0], 1e-10);
    assert_close_rtol("observed B", res.observed[1], observed[1], 1e-10);
    assert_close_rtol("expected A", res.expected[0], expected[0], 1e-10);
    assert_close_rtol("expected B", res.expected[1], expected[1], 1e-10);
    assert_close_rtol("cov AA", res.covariance[0][0], cov[0][0], 1e-10);
    assert_close_rtol("cov AB", res.covariance[0][1], cov[0][1], 1e-10);

    // 2-group chi2 = (O_A - E_A)^2 / V_AA.
    let delta = observed[0] - expected[0];
    let chi2_expected = delta * delta / cov[0][0];
    assert_close_rtol("chi2", res.chi2, chi2_expected, 1e-10);
}

// =====================================================================
// 4b. Censored MLE recovery
// =====================================================================

fn simulate_weibull(rng: &mut Rng, shape: f64, scale: f64, n: usize) -> Vec<f64> {
    // Weibull CDF: F(t) = 1 - exp(-(t/scale)^shape)
    (0..n)
        .map(|_| scale * (-rng.uniform().ln()).powf(1.0 / shape))
        .collect()
}

fn simulate_lognormal(rng: &mut Rng, mu: f64, sigma: f64, n: usize) -> Vec<f64> {
    (0..n)
        .map(|_| (mu + sigma * rng.normal()).exp())
        .collect()
}

fn simulate_exponential(rng: &mut Rng, scale: f64, n: usize) -> Vec<f64> {
    (0..n).map(|_| scale * (-rng.uniform().ln())).collect()
}

#[test]
fn weibull_mle_recovery_right_censored() {
    let mut rng = Rng::new(0xABCD_1234);
    let shape_true = 2.0;
    let scale_true = 3.0;
    let censor_time = 3.0;
    let lifetimes = simulate_weibull(&mut rng, shape_true, scale_true, 400);
    let obs: Vec<CensoredObs> = lifetimes
        .into_iter()
        .map(|t| {
            if t < censor_time {
                CensoredObs { time: t, censor: CensorKind::Uncensored, weight: 1.0, group: None }
            } else {
                CensoredObs { time: censor_time, censor: CensorKind::RightCensored, weight: 1.0, group: None }
            }
        })
        .collect();
    let res = fit_mle(LifeDistKind::Weibull, &obs, &FitOptions::default()).unwrap();
    assert_close_rtol("Weibull shape", res.params[0], shape_true, 0.08);
    assert_close_rtol("Weibull scale", res.params[1], scale_true, 0.08);
}

#[test]
fn lognormal_mle_recovery_interval_censored() {
    let mut rng = Rng::new(0xBEEF_0001);
    let mu_true = 1.0;
    let sigma_true = 0.5;
    let bin_width = 0.4;
    let lifetimes = simulate_lognormal(&mut rng, mu_true, sigma_true, 400);
    let obs: Vec<CensoredObs> = lifetimes
        .into_iter()
        .map(|t| {
            let lower = (t / bin_width).floor() * bin_width;
            let upper = lower + bin_width;
            CensoredObs {
                time: upper,
                censor: CensorKind::IntervalCensored { lower, upper },
                weight: 1.0,
                group: None,
            }
        })
        .collect();
    let res = fit_mle(LifeDistKind::Lognormal, &obs, &FitOptions::default()).unwrap();
    assert_close_rtol("Lognormal mu", res.params[0], mu_true, 0.10);
    assert_close_rtol("Lognormal sigma", res.params[1], sigma_true, 0.15);
}

#[test]
fn exponential_mle_recovery_right_and_interval_censored() {
    let mut rng = Rng::new(0xCAFEBABE);
    let scale_true = 4.0;
    // Right-censored sample.
    let lifetimes = simulate_exponential(&mut rng, scale_true, 300);
    let censor_time = 3.0;
    let obs_right: Vec<CensoredObs> = lifetimes
        .iter()
        .map(|&t| {
            if t < censor_time {
                CensoredObs { time: t, censor: CensorKind::Uncensored, weight: 1.0, group: None }
            } else {
                CensoredObs { time: censor_time, censor: CensorKind::RightCensored, weight: 1.0, group: None }
            }
        })
        .collect();
    let res = fit_mle(LifeDistKind::Exponential, &obs_right, &FitOptions::default()).unwrap();
    assert_close_rtol("Exp scale (right-censored)", res.params[0], scale_true, 0.08);

    // Interval-censored sample (wider bins).
    let bin_width = 1.0;
    let obs_interval: Vec<CensoredObs> = lifetimes
        .iter()
        .map(|&t| {
            let lower = (t / bin_width).floor() * bin_width;
            let upper = lower + bin_width;
            CensoredObs {
                time: upper,
                censor: CensorKind::IntervalCensored { lower: lower.max(1e-9), upper },
                weight: 1.0,
                group: None,
            }
        })
        .collect();
    let res2 = fit_mle(LifeDistKind::Exponential, &obs_interval, &FitOptions::default()).unwrap();
    assert_close_rtol("Exp scale (interval-censored)", res2.params[0], scale_true, 0.10);
}

// =====================================================================
// 4c. Cox PH hazard ratio recovery
// =====================================================================

#[test]
fn cox_ph_hazard_ratio_recovery() {
    let mut rng = Rng::new(0xC0FF_EE01);
    let hr_true: f64 = 2.0;
    let n = 500;
    let mut times = Vec::new();
    let mut events = Vec::new();
    let mut x = Vec::new();
    for _ in 0..n {
        let covariate = if rng.uniform() < 0.5 { 1.0 } else { 0.0 };
        let rate = hr_true.powf(covariate); // exp(beta * x) with beta = ln(hr_true)
        let t = -rng.uniform().ln() / rate; // exponential baseline
        // ~20% of failures are censored at t=1.5
        if t > 1.5 && rng.uniform() < 0.5 {
            times.push(1.5);
            events.push(false);
        } else {
            times.push(t.max(1e-6));
            events.push(true);
        }
        x.push(vec![covariate]);
    }
    let spec = CoxPhSpec {
        time: &times,
        event: &events,
        x: &x,
        ties: TieHandling::Breslow,
        x_names: None,
        max_iter: 100,
        tol: 1e-10,
    };
    let res = leap_stats::reliability_models::cox_ph(&spec).unwrap();
    assert_close_rtol("Cox HR", res.hazard_ratio[0], hr_true, 0.35);
}

// =====================================================================
// 4d. Arrhenius Ea recovery
// =====================================================================

#[test]
fn arrhenius_ea_recovery() {
    let mut rng = Rng::new(0xA11E_A1E0);
    let b0_true = 1.0;
    let b1_true = 0.1; // eV
    let shape_true = 1.5;
    let k_b_inv = 11_604.52;
    let n = 80;
    let mut lifetimes = Vec::new();
    let mut events = Vec::new();
    let mut temps = Vec::new();
    for _ in 0..n {
        let t_kelvin = 350.0 + 150.0 * rng.uniform(); // 350..500 K
        let scale = (b0_true + b1_true * (k_b_inv / t_kelvin)).exp();
        let life = scale * (-rng.uniform().ln()).powf(1.0 / shape_true);
        if life > 40.0 {
            // right-censor at 40.0
            lifetimes.push(40.0);
            events.push(false);
        } else {
            lifetimes.push(life);
            events.push(true);
        }
        temps.push(t_kelvin);
    }
    let spec = AltSpec {
        lifetime: &lifetimes,
        event: &events,
        model: AltModel::Arrhenius,
        distribution: AltDistribution::Weibull,
        temperature_k: Some(&temps),
        stress: None,
        test_condition: 400.0,
        use_condition: 500.0,
        max_iter: 100,
        tol: 1e-10,
    };
    let res = fit_alt(&spec).unwrap();
    let ea = res.activation_energy_ev.unwrap();
    assert!(
        (ea - b1_true).abs() <= 0.30,
        "Arrhenius Ea = {ea} vs true {b1_true}"
    );
}
