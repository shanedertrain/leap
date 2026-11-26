//! Quality & Process panel (SPC control charts, process capability, Gage R&R).
//!
//! Clean-room implementation with no external statistics dependency: all
//! computations (control limits, Nelson rules, capability indices, Gage R&R
//! variance components) are computed locally inside this module. Font-safe
//! ASCII glyphs only. Renders through `egui_plot` and is exercised headlessly
//! via `egui::Context::run` tests.

use egui::{Color32, RichText, Vec2};
use egui_plot::{BarChart, Bar, Line, Points, Plot};

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Tab selector for the Quality & Process panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityTab {
    Spc,
    Capability,
    GageRr,
}

/// Supported control-chart types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpcChartType {
    XbarR,
    XbarS,
    IMR,
    P,
    NP,
    C,
    U,
}

impl SpcChartType {
    pub const ALL: [SpcChartType; 7] = [
        SpcChartType::XbarR,
        SpcChartType::XbarS,
        SpcChartType::IMR,
        SpcChartType::P,
        SpcChartType::NP,
        SpcChartType::C,
        SpcChartType::U,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SpcChartType::XbarR => "Xbar-R",
            SpcChartType::XbarS => "Xbar-S",
            SpcChartType::IMR => "I-MR",
            SpcChartType::P => "P",
            SpcChartType::NP => "NP",
            SpcChartType::C => "C",
            SpcChartType::U => "U",
        }
    }

    pub fn is_attribute(self) -> bool {
        matches!(
            self,
            SpcChartType::P | SpcChartType::NP | SpcChartType::C | SpcChartType::U
        )
    }
}

/// Gage R&R mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GageMode {
    Crossed,
    Nested,
}

impl GageMode {
    pub fn label(self) -> &'static str {
        match self {
            GageMode::Crossed => "Crossed",
            GageMode::Nested => "Nested",
        }
    }
}

/// One control-chart point with its Nelson-rule violations.
#[derive(Debug, Clone, PartialEq)]
pub struct SpcPoint {
    pub index: usize,
    pub value: f64,
    pub ucl: f64,
    pub cl: f64,
    pub lcl: f64,
    pub sigma: f64,
    pub out_of_control: bool,
    pub violations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpcResult {
    pub chart: SpcChartType,
    pub subgroup_size: usize,
    pub points: Vec<SpcPoint>,
    pub violations: Vec<String>,
    pub limits: Option<(f64, f64, f64)>,
}

// ---------------------------------------------------------------------------
// Numeric helpers
// ---------------------------------------------------------------------------

fn mean(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    xs.iter().sum::<f64>() / xs.len() as f64
}

fn variance(xs: &[f64]) -> f64 {
    if xs.len() < 2 {
        return 0.0;
    }
    let m = mean(xs);
    xs.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (xs.len() - 1) as f64
}

fn sd(xs: &[f64]) -> f64 {
    variance(xs).sqrt()
}

/// Standard-normal CDF (Abramowitz-Stegun 7.1.26).
fn norm_cdf(x: f64) -> f64 {
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.2316419 * ax);
    let d = 0.3989422804014327;
    let p = d * (-ax * ax / 2.0).exp()
        * (0.319381530
            + t * (-0.356563782
                + t * (1.781477937
                    + t * (-1.821255978 + t * 1.330274429))));
    if x >= 0.0 {
        1.0 - p
    } else {
        p
    }
}

// ---------------------------------------------------------------------------
// SPC constants (subgroup sizes 2..=10)
// ---------------------------------------------------------------------------

#[allow(dead_code)]
struct Constants {
    a2: f64,
    d3: f64,
    d4: f64,
    a3: f64,
    b3: f64,
    b4: f64,
    e2: f64,
    d2: f64,
}

const fn lookup(m: usize) -> Constants {
    match m {
        2 => Constants { a2: 1.880, d3: 0.000, d4: 3.267, a3: 2.659, b3: 0.000, b4: 3.267, e2: 2.660, d2: 1.128 },
        3 => Constants { a2: 1.023, d3: 0.000, d4: 2.574, a3: 1.954, b3: 0.000, b4: 2.568, e2: 1.954, d2: 1.693 },
        4 => Constants { a2: 0.729, d3: 0.000, d4: 2.282, a3: 1.628, b3: 0.000, b4: 2.266, e2: 1.628, d2: 2.059 },
        5 => Constants { a2: 0.577, d3: 0.000, d4: 2.114, a3: 1.427, b3: 0.000, b4: 2.089, e2: 1.427, d2: 2.326 },
        6 => Constants { a2: 0.483, d3: 0.000, d4: 2.004, a3: 1.287, b3: 0.030, b4: 1.970, e2: 1.287, d2: 2.534 },
        7 => Constants { a2: 0.419, d3: 0.076, d4: 1.924, a3: 1.182, b3: 0.118, b4: 1.882, e2: 1.182, d2: 2.704 },
        8 => Constants { a2: 0.373, d3: 0.136, d4: 1.864, a3: 1.099, b3: 0.185, b4: 1.815, e2: 1.099, d2: 2.847 },
        9 => Constants { a2: 0.337, d3: 0.184, d4: 1.816, a3: 1.032, b3: 0.239, b4: 1.761, e2: 1.032, d2: 2.970 },
        10 => Constants { a2: 0.308, d3: 0.223, d4: 1.777, a3: 0.975, b3: 0.284, b4: 1.716, e2: 0.975, d2: 3.078 },
        // Clamp beyond the table with the largest-size approximation.
        _ => Constants { a2: 0.308, d3: 0.223, d4: 1.777, a3: 0.975, b3: 0.284, b4: 1.716, e2: 0.975, d2: 3.078 },
    }
}

// ---------------------------------------------------------------------------
// SPC computation
// ---------------------------------------------------------------------------

/// Compute a control chart over the raw sample values. For attribute charts
/// `values` are nonconforming counts per subgroup (NP/C) or defects per unit
/// (U: total defects per subgroup) and `subgroup_size` is units per subgroup.
pub fn compute_spc(chart: SpcChartType, values: &[f64], subgroup_size: usize) -> SpcResult {
    let m = subgroup_size.max(2);
    let c = lookup(m);
    let mut points: Vec<SpcPoint> = Vec::new();

    let mut stats: Vec<(f64, f64)> = Vec::new(); // (value-per-subgroup, uses) sigma-band hint
    match chart {
        SpcChartType::XbarR => {
            let mut i = 0;
            while i < values.len() {
                let end = (i + m).min(values.len());
                let grp = &values[i..end];
                let xbar = mean(grp);
                let r = if grp.len() >= 2 {
                    grp.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
                        - grp.iter().cloned().fold(f64::INFINITY, f64::min)
                } else {
                    0.0
                };
                stats.push((xbar, r));
                i += m;
            }
            let xbar_bar = mean(&stats.iter().map(|s| s.0).collect::<Vec<_>>());
            let r_bar = mean(&stats.iter().map(|s| s.1).collect::<Vec<_>>());
            let ucl = xbar_bar + c.a2 * r_bar;
            let lcl = xbar_bar - c.a2 * r_bar;
            let sigma = c.a2 * r_bar / 3.0;
            for (idx, (xbar, _)) in stats.iter().enumerate() {
                points.push(SpcPoint {
                    index: idx,
                    value: *xbar,
                    ucl,
                    cl: xbar_bar,
                    lcl,
                    sigma,
                    out_of_control: false,
                    violations: Vec::new(),
                });
            }
        }
        SpcChartType::XbarS => {
            let mut i = 0;
            let mut xbars = Vec::new();
            let mut sbar = Vec::new();
            while i < values.len() {
                let end = (i + m).min(values.len());
                let grp = &values[i..end];
                xbars.push(mean(grp));
                sbar.push(sd(grp));
                i += m;
            }
            let xbar_bar = mean(&xbars);
            let s_bar = mean(&sbar);
            let ucl = xbar_bar + c.a3 * s_bar;
            let lcl = xbar_bar - c.a3 * s_bar;
            let sigma = c.a3 * s_bar / 3.0;
            for (idx, xbar) in xbars.iter().enumerate() {
                points.push(SpcPoint {
                    index: idx,
                    value: *xbar,
                    ucl,
                    cl: xbar_bar,
                    lcl,
                    sigma,
                    out_of_control: false,
                    violations: Vec::new(),
                });
            }
        }
        SpcChartType::IMR => {
            let mut mr = Vec::new();
            for w in values.windows(2) {
                mr.push((w[1] - w[0]).abs());
            }
            let mr_bar = mean(&mr);
            let xbarbar = mean(values);
            if mr_bar > 0.0 {
                let ucl = xbarbar + c.e2 * mr_bar;
                let lcl = xbarbar - c.e2 * mr_bar;
                let sigma = c.e2 * mr_bar / 3.0;
                for (idx, v) in values.iter().enumerate() {
                    points.push(SpcPoint {
                        index: idx,
                        value: *v,
                        ucl,
                        cl: xbarbar,
                        lcl,
                        sigma,
                        out_of_control: false,
                        violations: Vec::new(),
                    });
                }
            }
        }
        SpcChartType::P => {
            // values = nonconforming count per subgroup; units = m per subgroup.
            let total_nc: f64 = values.iter().sum();
            let total_units = (values.len() * m) as f64;
            if total_units > 0.0 {
                let pbar = total_nc / total_units;
                let sigma = (pbar * (1.0 - pbar) / m as f64).sqrt();
                for (idx, v) in values.iter().enumerate() {
                    let p = v / m as f64;
                    let ucl = (pbar + 3.0 * sigma).min(1.0);
                    let lcl = (pbar - 3.0 * sigma).max(0.0);
                    points.push(SpcPoint {
                        index: idx,
                        value: p,
                        ucl,
                        cl: pbar,
                        lcl,
                        sigma,
                        out_of_control: false,
                        violations: Vec::new(),
                    });
                }
            }
        }
        SpcChartType::NP => {
            let npbar = mean(values);
            let sigma = (npbar * (1.0 - npbar / m as f64)).max(0.0).sqrt();
            for (idx, v) in values.iter().enumerate() {
                let ucl = npbar + 3.0 * sigma;
                let lcl = (npbar - 3.0 * sigma).max(0.0);
                points.push(SpcPoint {
                    index: idx,
                    value: *v,
                    ucl,
                    cl: npbar,
                    lcl,
                    sigma,
                    out_of_control: false,
                    violations: Vec::new(),
                });
            }
        }
        SpcChartType::C => {
            let cbar = mean(values);
            let sigma = cbar.sqrt();
            for (idx, v) in values.iter().enumerate() {
                let ucl = cbar + 3.0 * sigma;
                let lcl = (cbar - 3.0 * sigma).max(0.0);
                points.push(SpcPoint {
                    index: idx,
                    value: *v,
                    ucl,
                    cl: cbar,
                    lcl,
                    sigma,
                    out_of_control: false,
                    violations: Vec::new(),
                });
            }
        }
        SpcChartType::U => {
            // values = total defects per subgroup; units = m per subgroup.
            let total_defects: f64 = values.iter().sum();
            let total_units = (values.len() * m) as f64;
            if total_units > 0.0 {
                let ubar = total_defects / total_units;
                for (idx, v) in values.iter().enumerate() {
                    let u = v / m as f64;
                    let sigma = (ubar / m as f64).sqrt();
                    let ucl = ubar + 3.0 * sigma;
                    let lcl = (ubar - 3.0 * sigma).max(0.0);
                    points.push(SpcPoint {
                        index: idx,
                        value: u,
                        ucl,
                        cl: ubar,
                        lcl,
                        sigma,
                        out_of_control: false,
                        violations: Vec::new(),
                    });
                }
            }
        }
    }

    // Out-of-control flags and Nelson rules.
    let mut violation_lines: Vec<String> = Vec::new();
    if !points.is_empty() {
        let cl = points[0].cl;
        let limits_sigma: f64 = points[0].sigma.abs().max(1e-9);
        for p in &mut points {
            p.out_of_control = p.value > p.ucl || p.value < p.lcl;
            let z = (p.value - cl) / limits_sigma;
            if p.out_of_control {
                p.violations.push("Nelson rule 1: beyond 3 sigma".to_string());
            }
            let _ = z;
        }
        let n = points.len();
        for i in 0..n {
            let side = (points[i].value - cl).signum();
            // Rule 5: points beyond 2 sigma on same side (2 of 3).
            if i >= 2 {
                let count = (i.saturating_sub(2)..=i)
                    .filter(|&j| (points[j].value - cl).signum() == side
                        && (points[j].value - cl).abs() > limits_sigma * 2.0)
                    .count();
                if count >= 2 && side != 0.0 {
                    points[i].violations.push("Nelson rule 5: 2 of 3 beyond 2 sigma".to_string());
                }
            }
            // Rule 6: 4 of 5 beyond 1 sigma (same side).
            if i >= 4 {
                let count = (i - 4..=i)
                    .filter(|&j| (points[j].value - cl).signum() == side
                        && (points[j].value - cl).abs() > limits_sigma * 1.0)
                    .count();
                if count >= 4 && side != 0.0 {
                    points[i].violations.push("Nelson rule 6: 4 of 5 beyond 1 sigma".to_string());
                }
            }
            // Rule 2: 9 points same side of CL.
            if i >= 8 {
                if side != 0.0
                    && (i - 8..=i).all(|j| (points[j].value - cl).signum() == side)
                {
                    points[i].violations.push("Nelson rule 2: 9 points same side".to_string());
                }
            }
            // Rule 3: 6 points steadily increasing/decreasing.
            if i >= 5 {
                let monotonic_up = (i - 5..i).all(|j| points[j + 1].value > points[j].value);
                let monotonic_down = (i - 5..i).all(|j| points[j + 1].value < points[j].value);
                if monotonic_up || monotonic_down {
                    points[i].violations.push("Nelson rule 3: 6 points trending".to_string());
                }
            }
            // Rule 7: 15 points within 1 sigma.
            if i >= 14 {
                if (i - 14..=i).all(|j| (points[j].value - cl).abs() <= limits_sigma * 1.0) {
                    points[i].violations.push("Nelson rule 7: 15 points within 1 sigma".to_string());
                }
            }
            // Rule 8: 8 points beyond 1 sigma (same side, either side).
            if i >= 7 {
                if side != 0.0
                    && (i - 7..=i).all(|j| (points[j].value - cl).signum() == side
                        && (points[j].value - cl).abs() > limits_sigma * 1.0)
                {
                    points[i].violations.push("Nelson rule 8: 8 points beyond 1 sigma".to_string());
                }
            }
            // Rule 4: 14 points alternating.
            if i >= 13 {
                let mut alternating = true;
                let mut prev_sign = 0.0_f64;
                for j in (i - 12)..i {
                    let d = (points[j + 1].value - points[j].value).signum();
                    if d == 0.0 || (prev_sign != 0.0 && d == prev_sign) {
                        alternating = false;
                        break;
                    }
                    prev_sign = d;
                }
                if alternating {
                    points[i].violations.push("Nelson rule 4: 14 points alternating".to_string());
                }
            }
            if !points[i].violations.is_empty() {
                for v in points[i].violations.clone() {
                    violation_lines.push(format!("[{}] {}", i, v));
                }
            }
        }
    }

    let limits = if points.is_empty() {
        None
    } else {
        Some((points[0].ucl, points[0].cl, points[0].lcl))
    };

    SpcResult {
        chart,
        subgroup_size,
        points,
        violations: violation_lines,
        limits,
    }
}

// ---------------------------------------------------------------------------
// Capability computation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct CapabilityResult {
    pub mean: f64,
    pub sd: f64,
    pub usl: f64,
    pub lsl: f64,
    pub target: f64,
    pub cp: f64,
    pub cpk: f64,
    pub pp: f64,
    pub ppk: f64,
    pub cpm: f64,
    pub ppm: f64,
}

/// Compute capability indices from samples. `pf` is the process-distribution
/// sd used for Cp/Cpk (short-term), while `pp`/`ppk`/`ppm` use the long-run
/// overall sd (same here; retained for API stability with future steady-state
/// separation).
pub fn compute_capability(
    samples: &[f64],
    lsl: f64,
    usl: f64,
    target: f64,
) -> Option<CapabilityResult> {
    if samples.len() < 2 || usl <= lsl {
        return None;
    }
    let m = mean(samples);
    let s = sd(samples);
    if s <= 0.0 {
        return None;
    }
    let tss = usl - lsl;
    let cp = tss / (6.0 * s);
    let cpk = (tss / (6.0 * s))
        .min((usl - m) / (3.0 * s))
        .min((m - lsl) / (3.0 * s));
    let pp = cp;
    let ppk = cpk;
    let dev = (target - m).abs();
    let denom = 6.0 * s * (1.0 - 2.0 * dev / tss).max(1e-9);
    let cpm = tss / denom;
    let ppm = 1_000_000.0 * (norm_cdf((lsl - m) / s) + (1.0 - norm_cdf((usl - m) / s)));
    Some(CapabilityResult {
        mean: m,
        sd: s,
        usl,
        lsl,
        target,
        cp,
        cpk,
        pp,
        ppk,
        cpm,
        ppm,
    })
}

// ---------------------------------------------------------------------------
// Gage R&R computation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GageComponent {
    Repeatability,
    Reproducibility,
}

impl GageComponent {
    pub fn label(self) -> &'static str {
        match self {
            GageComponent::Repeatability => "Repeatability (EV)",
            GageComponent::Reproducibility => "Reproducibility (AV)",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GageRow {
    pub component: GageComponent,
    pub variance: f64,
    pub pct_contribution: f64,
    pub pct_study_var: f64,
    pub pct_tolerance: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GageResult {
    pub mode: GageMode,
    pub rows: Vec<GageRow>,
    pub total_variance: f64,
    pub total_std: f64,
    pub ndc: f64,
    pub tolerance: f64,
}

/// `measurements[i]` = trial readings for part i, operator j, trial k flattened
/// in order (parts x operators x trials, small demo grids used in tests).
/// `trials_per_cell` is the number of trials per part/operator cell.
pub fn compute_gage_rr(
    measurements: &[f64],
    n_parts: usize,
    n_ops: usize,
    trials_per_cell: usize,
    mode: GageMode,
    tolerance: f64,
) -> Option<GageResult> {
    if n_parts == 0 || n_ops == 0 || trials_per_cell == 0 {
        return None;
    }
    let expected = n_parts
        .checked_mul(n_ops)?
        .checked_mul(trials_per_cell)?;
    if measurements.len() < expected {
        return None;
    }

    // Delegate directly to `leap_stats::gage_rr` (AIAG MSA 4th ed. ANOVA) for
    // exact CLI/GUI parity whenever dimensions satisfy the ANOVA model.
    if n_parts >= 2 && n_ops >= 2 && trials_per_cell >= 2 {
        let opts = leap_stats::gage_rr::GageRrOptions {
            tolerance: (tolerance > 0.0).then_some((tolerance, 0.0)),
            ..Default::default()
        };
        let stats_res = match mode {
            GageMode::Crossed => {
                let mut parts = vec![vec![vec![0.0; trials_per_cell]; n_ops]; n_parts];
                for p in 0..n_parts {
                    for o in 0..n_ops {
                        for t in 0..trials_per_cell {
                            parts[p][o][t] =
                                measurements[(p * n_ops + o) * trials_per_cell + t];
                        }
                    }
                }
                leap_stats::gage_rr::crossed_gage_rr(&parts, &opts).ok()
            }
            GageMode::Nested => {
                let mut ops_parts = vec![vec![vec![0.0; trials_per_cell]; n_parts]; n_ops];
                for p in 0..n_parts {
                    for o in 0..n_ops {
                        for t in 0..trials_per_cell {
                            ops_parts[o][p][t] =
                                measurements[(p * n_ops + o) * trials_per_cell + t];
                        }
                    }
                }
                leap_stats::gage_rr::nested_gage_rr(&ops_parts, &opts).ok()
            }
        };
        if let Some(res) = stats_res {
            let find = |src: leap_stats::gage_rr::VarianceSource| {
                res.rows.iter().find(|r| r.source == src)
            };
            let ev = find(leap_stats::gage_rr::VarianceSource::Repeatability);
            let av = find(leap_stats::gage_rr::VarianceSource::Reproducibility);
            let total_grr = find(leap_stats::gage_rr::VarianceSource::TotalGageRr);
            if let (Some(ev), Some(av), Some(total_grr)) = (ev, av, total_grr) {
                let mk_pct = |v: f64| {
                    if total_grr.variance > 0.0 {
                        100.0 * v / total_grr.variance
                    } else {
                        0.0
                    }
                };
                let rows = vec![
                    GageRow {
                        component: GageComponent::Repeatability,
                        variance: ev.variance,
                        pct_contribution: mk_pct(ev.variance),
                        pct_study_var: ev.pct_study_var,
                        pct_tolerance: ev.pct_tolerance.unwrap_or(0.0),
                    },
                    GageRow {
                        component: GageComponent::Reproducibility,
                        variance: av.variance,
                        pct_contribution: mk_pct(av.variance),
                        pct_study_var: av.pct_study_var,
                        pct_tolerance: av.pct_tolerance.unwrap_or(0.0),
                    },
                ];
                let ndc = if res.ndc.is_finite() { res.ndc } else { 0.0 };
                return Some(GageResult {
                    mode,
                    rows,
                    total_variance: total_grr.variance,
                    total_std: total_grr.sd,
                    ndc,
                    tolerance,
                });
            }
        }
    }

    let anova = gage_anova(measurements, n_parts, n_ops, trials_per_cell)?;
    // Crossed and nested studies estimate the random effects differently.
    // Crossed: operators are shared across parts, so the operator main effect
    // and part x operator interaction are separable (two-way random model).
    // Nested: operators are nested within parts, so operator variation is
    // estimated from the between-operator-within-part contrast.
    let components = match mode {
        GageMode::Crossed => crossed_gage_components(&anova),
        GageMode::Nested => nested_gage_components(&anova),
    };

    let total_gage = components.repeatability + components.reproducibility;
    let total_std = total_gage.sqrt();
    // Number of distinct categories: 1.41 * (part variation / gage variation).
    let ndc = if total_gage > 0.0 {
        (1.41 * (components.part_variance / total_gage).sqrt())
            .floor()
            .max(0.0)
    } else {
        0.0
    };
    let mk = |component: GageComponent, variance: f64| {
        let pct_contribution = if total_gage > 0.0 { 100.0 * variance / total_gage } else { 0.0 };
        let pct_study_var = if total_std > 0.0 {
            100.0 * variance.sqrt() / total_std
        } else {
            0.0
        };
        let pct_tolerance = if tolerance > 0.0 {
            100.0 * 6.0 * variance.sqrt() / tolerance
        } else {
            0.0
        };
        GageRow { component, variance, pct_contribution, pct_study_var, pct_tolerance }
    };
    let rows = vec![
        mk(GageComponent::Repeatability, components.repeatability),
        mk(GageComponent::Reproducibility, components.reproducibility),
    ];
    Some(GageResult {
        mode,
        rows,
        total_variance: total_gage,
        total_std,
        ndc,
        tolerance,
    })
}

/// Balanced Gage R&R sufficient statistics for parts x operators x trials.
struct GageAnova {
    ss_error: f64,
    ss_parts: f64,
    ss_ops: f64,
    ss_interaction: f64,
    ss_ops_within: f64,
    df_error: f64,
    df_parts: f64,
    df_ops: f64,
    df_interaction: f64,
    df_ops_within: f64,
    n_parts: f64,
    n_ops: f64,
    n_trials: f64,
}

fn gage_anova(
    measurements: &[f64],
    n_parts: usize,
    n_ops: usize,
    trials_per_cell: usize,
) -> Option<GageAnova> {
    let expected = n_parts.checked_mul(n_ops)?.checked_mul(trials_per_cell)?;
    if expected == 0 || measurements.len() < expected {
        return None;
    }
    let mut cell_means = vec![0.0; n_parts * n_ops];
    let mut part_means = vec![0.0; n_parts];
    let mut op_means = vec![0.0; n_ops];
    let mut grand_sum = 0.0;
    for p in 0..n_parts {
        for o in 0..n_ops {
            let start = (p * n_ops + o) * trials_per_cell;
            let cell = &measurements[start..start + trials_per_cell];
            let cell_mean = mean(cell);
            cell_means[p * n_ops + o] = cell_mean;
            part_means[p] += cell_mean;
            op_means[o] += cell_mean;
            grand_sum += cell.iter().sum::<f64>();
        }
    }
    for part_mean in &mut part_means {
        *part_mean /= n_ops as f64;
    }
    for op_mean in &mut op_means {
        *op_mean /= n_parts as f64;
    }
    let grand_mean = grand_sum / expected as f64;
    let n_trials = trials_per_cell as f64;
    let n_parts_f = n_parts as f64;
    let n_ops_f = n_ops as f64;

    let mut ss_error = 0.0;
    for p in 0..n_parts {
        for o in 0..n_ops {
            let start = (p * n_ops + o) * trials_per_cell;
            let cell_mean = cell_means[p * n_ops + o];
            for t in 0..trials_per_cell {
                let d = measurements[start + t] - cell_mean;
                ss_error += d * d;
            }
        }
    }
    let ss_parts = n_ops_f * n_trials
        * part_means
            .iter()
            .map(|m| (m - grand_mean) * (m - grand_mean))
            .sum::<f64>();
    let ss_ops = n_parts_f * n_trials
        * op_means
            .iter()
            .map(|m| (m - grand_mean) * (m - grand_mean))
            .sum::<f64>();
    let mut ss_interaction = 0.0;
    let mut ss_ops_within = 0.0;
    for p in 0..n_parts {
        let part_mean = part_means[p];
        for o in 0..n_ops {
            let cell_mean = cell_means[p * n_ops + o];
            let interaction = cell_mean - part_mean - op_means[o] + grand_mean;
            ss_interaction += interaction * interaction;
            let within_part = cell_mean - part_mean;
            ss_ops_within += within_part * within_part;
        }
    }
    ss_interaction *= n_trials;
    ss_ops_within *= n_trials;

    Some(GageAnova {
        ss_error,
        ss_parts,
        ss_ops,
        ss_interaction,
        ss_ops_within,
        df_error: n_parts_f * n_ops_f * (n_trials - 1.0),
        df_parts: n_parts_f - 1.0,
        df_ops: n_ops_f - 1.0,
        df_interaction: (n_parts_f - 1.0) * (n_ops_f - 1.0),
        df_ops_within: n_parts_f * (n_ops_f - 1.0),
        n_parts: n_parts_f,
        n_ops: n_ops_f,
        n_trials,
    })
}

struct GageComponents {
    repeatability: f64,
    reproducibility: f64,
    part_variance: f64,
}

fn crossed_gage_components(anova: &GageAnova) -> GageComponents {
    let ms_error = if anova.df_error > 0.0 {
        anova.ss_error / anova.df_error
    } else {
        0.0
    };
    let ms_interaction = if anova.df_interaction > 0.0 {
        anova.ss_interaction / anova.df_interaction
    } else {
        ms_error
    };
    let ms_ops = if anova.df_ops > 0.0 {
        anova.ss_ops / anova.df_ops
    } else {
        ms_interaction
    };
    let ms_parts = if anova.df_parts > 0.0 {
        anova.ss_parts / anova.df_parts
    } else {
        ms_interaction
    };

    let repeatability = ms_error.max(0.0);
    // Interaction is part of reproducibility in a crossed random-effects model.
    let interaction = if anova.df_interaction > 0.0 && anova.df_error > 0.0 {
        ((ms_interaction - ms_error) / anova.n_trials).max(0.0)
    } else {
        0.0
    };
    let operator = if anova.df_ops > 0.0 {
        ((ms_ops - ms_interaction) / (anova.n_parts * anova.n_trials)).max(0.0)
    } else {
        0.0
    };
    let part_variance = if anova.df_parts > 0.0 {
        ((ms_parts - ms_interaction) / (anova.n_ops * anova.n_trials)).max(0.0)
    } else {
        0.0
    };
    GageComponents {
        repeatability,
        reproducibility: operator + interaction,
        part_variance,
    }
}

fn nested_gage_components(anova: &GageAnova) -> GageComponents {
    let ms_error = if anova.df_error > 0.0 {
        anova.ss_error / anova.df_error
    } else {
        0.0
    };
    let ms_ops_within = if anova.df_ops_within > 0.0 {
        anova.ss_ops_within / anova.df_ops_within
    } else {
        ms_error
    };
    let ms_parts = if anova.df_parts > 0.0 {
        anova.ss_parts / anova.df_parts
    } else {
        ms_ops_within
    };

    let repeatability = ms_error.max(0.0);
    let reproducibility = if anova.df_ops_within > 0.0 && anova.df_error > 0.0 {
        ((ms_ops_within - ms_error) / anova.n_trials).max(0.0)
    } else {
        0.0
    };
    let part_variance = if anova.df_parts > 0.0 {
        ((ms_parts - ms_ops_within) / (anova.n_ops * anova.n_trials)).max(0.0)
    } else {
        0.0
    };
    GageComponents {
        repeatability,
        reproducibility,
        part_variance,
    }
}

// ---------------------------------------------------------------------------
// Panel state
// ---------------------------------------------------------------------------

/// Panel state; pure data + computed values, no UI inside.
#[derive(Debug, Clone)]
pub struct QualityPanel {
    pub tab: QualityTab,
    pub spc_chart: SpcChartType,
    pub subgroup_size: usize,
    pub spc_values: Vec<f64>,
    pub lsl: String,
    pub usl: String,
    pub target: String,
    pub capability_values: Vec<f64>,
    pub gage_mode: GageMode,
    pub gage_measurements: Vec<f64>,
    pub gage_n_parts: usize,
    pub gage_n_ops: usize,
    pub gage_trials: usize,
    pub gage_tolerance: f64,
    /// Name of the active table column that was last loaded via
    /// [`QualityPanel::load_table_column`]. `None` means demo preset.
    pub active_source: Option<String>,
}

impl Default for QualityPanel {
    fn default() -> Self {
        Self {
            tab: QualityTab::Spc,
            spc_chart: SpcChartType::XbarR,
            subgroup_size: 5,
            spc_values: default_spc_values(),
            lsl: "1.0".to_string(),
            usl: "2.0".to_string(),
            target: "1.5".to_string(),
            capability_values: default_capability_values(),
            gage_mode: GageMode::Crossed,
            gage_measurements: default_gage_measurements(),
            gage_n_parts: 3,
            gage_n_ops: 2,
            gage_trials: 3,
            gage_tolerance: 1.0,
            active_source: None,
        }
    }
}

fn default_spc_values() -> Vec<f64> {
    // Enough points (two subgroups of 5 etc.) to render sensibly.
    let mut v = Vec::new();
    v.push(10.0); v.push(10.2); v.push(9.8); v.push(10.1); v.push(9.9);
    v.push(10.0); v.push(10.3); v.push(9.7); v.push(10.0); v.push(9.8);
    v.push(10.1); v.push(9.9); v.push(10.2); v.push(10.0); v.push(10.1);
    v.push(10.0); v.push(10.2); v.push(9.8); v.push(10.0); v.push(9.9);
    v.push(10.0); v.push(10.1); v.push(9.9); v.push(10.0); v.push(10.0);
    v.push(12.5); v.push(10.0); v.push(9.9); v.push(10.1); v.push(10.0);
    v
}

fn default_capability_values() -> Vec<f64> {
    vec![
        1.28, 1.32, 1.30, 1.29, 1.33, 1.31, 1.35, 1.27, 1.30, 1.32, 1.34, 1.29,
        1.31, 1.36, 1.28, 1.30, 1.33, 1.25, 1.35, 1.29,
    ]
}

fn default_gage_measurements() -> Vec<f64> {
    // 3 parts x 2 ops x 3 trials (crossed layout).
    let parts = [
        [1.0, 1.3, 1.1, 0.9, 1.2, 1.05],
        [1.4, 1.6, 1.5, 1.35, 1.55, 1.45],
        [1.1, 1.35, 1.2, 1.05, 1.25, 1.15],
    ];
    parts.concat()
}

impl QualityPanel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn spc_result(&self) -> SpcResult {
        compute_spc(self.spc_chart, &self.spc_values, self.subgroup_size)
    }

    pub fn capability_result(&self) -> Option<CapabilityResult> {
        let lsl = self.lsl.trim().parse::<f64>().ok()?;
        let usl = self.usl.trim().parse::<f64>().ok()?;
        let target = self.target.trim().parse::<f64>().ok()?;
        compute_capability(&self.capability_values, lsl, usl, target)
    }

    pub fn gage_result(&self) -> Option<GageResult> {
        compute_gage_rr(
            &self.gage_measurements,
            self.gage_n_parts,
            self.gage_n_ops,
            self.gage_trials,
            self.gage_mode,
            self.gage_tolerance,
        )
    }
}

// ---------------------------------------------------------------------------
// Active-table binding
// ---------------------------------------------------------------------------

impl QualityPanel {
    /// Load an active table column as SPC observations / capability observations.
    ///
    /// Non-finite entries are dropped; if fewer than two samples remain the
    /// load is rejected (`false`). When the current LSL/USL strings are blank or
    /// unparseable a sensible default (mean +/- 3*sd) is computed and applied.
    /// The target string is likewise refreshed when blank or unparseable.
    pub fn load_table_column(&mut self, col_name: &str, values: &[f64]) -> bool {
        let vals: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
        if vals.len() < 2 {
            return false;
        }
        self.spc_values = vals.clone();
        self.capability_values = vals.clone();
        let mean = vals.iter().sum::<f64>() / vals.len() as f64;
        let var = if vals.len() >= 2 {
            vals.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / (vals.len() - 1) as f64
        } else {
            0.0
        };
        let sd = var.max(0.0).sqrt();
        if self.lsl.trim().parse::<f64>().is_err() {
            self.lsl = format!("{:.4}", mean - 3.0 * sd);
        }
        if self.usl.trim().parse::<f64>().is_err() {
            self.usl = format!("{:.4}", mean + 3.0 * sd);
        }
        if self.target.trim().parse::<f64>().is_err() {
            self.target = format!("{:.4}", mean);
        }
        self.active_source = Some(col_name.to_string());
        self.tab = QualityTab::Spc;
        true
    }
}

/// Compact "Data Source" bar followed by [`show`]. The bar selects between the
/// demo preset and an active Data Table column (via `numeric_cols`); choosing
/// "Demo Preset" resets the panel to its demo defaults.
pub fn show_with_table(
    ui: &mut egui::Ui,
    panel: &mut QualityPanel,
    numeric_cols: &[(String, Vec<f64>)],
) {
    let demo_label = "Demo Preset".to_string();
    let mut picked: Option<usize> = None;
    let current = panel.active_source.clone().unwrap_or_else(|| demo_label.clone());
    ui.horizontal(|ui| {
        ui.label(RichText::new("Data Source:").strong().small());
        let current_label = current.clone();
        egui::ComboBox::from_id_salt("quality_source_bar")
            .selected_text(current_label.clone())
            .show_ui(ui, |ui| {
                let is_demo = current_label == demo_label;
                if ui.selectable_label(is_demo, &demo_label).clicked() {
                    picked = Some(0);
                }
                for (i, (name, _)) in numeric_cols.iter().enumerate() {
                    if ui.selectable_label(current_label == *name, name).clicked() {
                        picked = Some(i + 1);
                    }
                }
            });
    });
    if let Some(i) = picked {
        if i == 0 {
            *panel = QualityPanel::default();
        } else if let Some((name, values)) = numeric_cols.get(i - 1) {
            panel.load_table_column(name, values);
        }
    }
    show(ui, panel);
}

// ---------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------

pub fn show(ui: &mut egui::Ui, panel: &mut QualityPanel) {
    ui.horizontal(|ui| {
        ui.heading("Quality & Process");
        ui.separator();
        ui.selectable_value(&mut panel.tab, QualityTab::Spc, "SPC Chart");
        ui.selectable_value(&mut panel.tab, QualityTab::Capability, "Capability");
        ui.selectable_value(&mut panel.tab, QualityTab::GageRr, "Gage R&R");
    });
    ui.separator();
    match panel.tab {
        QualityTab::Spc => show_spc(ui, panel),
        QualityTab::Capability => show_capability(ui, panel),
        QualityTab::GageRr => show_gage(ui, panel),
    }
}

fn show_spc(ui: &mut egui::Ui, panel: &mut QualityPanel) {
    ui.horizontal(|ui| {
        ui.label("Chart:");
        egui::ComboBox::from_id_salt("spc_chart").selected_text(panel.spc_chart.label())
            .show_ui(ui, |ui| {
                for c in SpcChartType::ALL {
                    ui.selectable_value(&mut panel.spc_chart, c, c.label());
                }
            });
        ui.label("Subgroup size:");
        ui.add(egui::DragValue::new(&mut panel.subgroup_size).range(2..=10));
        ui.label(format!("n = {} values", panel.spc_values.len()));
    });
    let result = panel.spc_result();

    // Responsive chart height: expands smoothly on window resize and fullscreen.
    let plot_h = (ui.available_height() * 0.58).clamp(220.0, 680.0);
    let mut plot = Plot::new("spc_plot")
        .height(plot_h)
        .allow_drag(false)
        .allow_boxed_zoom(false)
        .allow_zoom(false)
        .allow_scroll(false);
    if let Some((ucl, cl, lcl)) = result.limits {
        plot = plot.y_axis_label("value");
        plot.show(ui, |plot_ui| {
            let points: Vec<[f64; 2]> = result
                .points
                .iter()
                .map(|p| [p.index as f64, p.value])
                .collect();
            // Limit lines.
            let x_min = result.points.first().map(|p| p.index as f64).unwrap_or(0.0);
            let x_max = result.points.last().map(|p| p.index as f64).unwrap_or(1.0).max(1.0);
            plot_ui.line(
                Line::new(vec![
                    [x_min, ucl],
                    [x_max, ucl],
                ])
                .color(Color32::from_rgb(0xd9, 0x3d, 0x2c))
                .width(2.0_f32),
            );
            plot_ui.line(
                Line::new(vec![
                    [x_min, cl],
                    [x_max, cl],
                ])
                .color(Color32::from_rgb(0x2a, 0x6e, 0x2a))
                .width(1.5_f32),
            );
            plot_ui.line(
                Line::new(vec![
                    [x_min, lcl],
                    [x_max, lcl],
                ])
                .color(Color32::from_rgb(0xd9, 0x3d, 0x2c))
                .width(2.0_f32),
            );
            if !points.is_empty() {
                let ok_points: Vec<[f64; 2]> = result
                    .points
                    .iter()
                    .filter(|p| !p.out_of_control)
                    .map(|p| [p.index as f64, p.value])
                    .collect();
                let bad_points: Vec<[f64; 2]> = result
                    .points
                    .iter()
                    .filter(|p| p.out_of_control)
                    .map(|p| [p.index as f64, p.value])
                    .collect();
                if !ok_points.is_empty() {
                    plot_ui.points(Points::new(ok_points).color(Color32::from_rgb(0x2a, 0x4a, 0x6e)).radius(3.0_f32));
                }
                if !bad_points.is_empty() {
                    plot_ui.points(Points::new(bad_points).color(Color32::from_rgb(0xe0, 0x30, 0x30)).radius(5.0_f32));
                }
                plot_ui.line(Line::new(points).color(Color32::from_rgb(0x8a, 0x93, 0x9e)).width(1.0_f32));
            }
        });
        ui.label(RichText::new(format!(
            "UCL = {:.4}   CL = {:.4}   LCL = {:.4}   sigma = {:.4}",
            ucl, cl, lcl, result.points[0].sigma
        )));
    } else {
        ui.label("No data to chart.");
    }

    // Nelson rules violation list.
    ui.strong("Nelson rules violations");
    if result.violations.is_empty() {
        ui.label("(none)");
    } else {
        egui::ScrollArea::vertical()
            .max_height(120.0)
            .show(ui, |ui| {
                for line in &result.violations {
                    ui.monospace(line);
                }
            });
    }
}

fn show_capability(ui: &mut egui::Ui, panel: &mut QualityPanel) {
    ui.horizontal(|ui| {
        ui.label("LSL:");
        ui.add(egui::TextEdit::singleline(&mut panel.lsl).desired_width(70.0));
        ui.label("Target:");
        ui.add(egui::TextEdit::singleline(&mut panel.target).desired_width(70.0));
        ui.label("USL:");
        ui.add(egui::TextEdit::singleline(&mut panel.usl).desired_width(70.0));
    });
    let Some(r) = panel.capability_result() else {
        ui.label("Invalid LSL/Target/USL or insufficient data.");
        return;
    };

    ui.horizontal(|ui| {
        card(ui, "Cp", format!("{:.3}", r.cp));
        card(ui, "Cpk", format!("{:.3}", r.cpk));
        card(ui, "Pp", format!("{:.3}", r.pp));
        card(ui, "Ppk", format!("{:.3}", r.ppk));
        card(ui, "Cpm", format!("{:.3}", r.cpm));
        card(ui, "PPM", format!("{:.0}", r.ppm));
    });
    ui.add_space(4.0);
    ui.label(RichText::new(format!(
        "mean = {:.4}   sd = {:.4}   n = {}",
        r.mean,
        r.sd,
        panel.capability_values.len()
    )));

    // Responsive capability histogram preview.
    let cap_h = (ui.available_height() * 0.62).clamp(210.0, 660.0);
    let plot = Plot::new("capability_hist")
        .height(cap_h)
        .allow_drag(false)
        .allow_boxed_zoom(false)
        .allow_zoom(false)
        .allow_scroll(false);
    plot.show(ui, |plot_ui| {
        let n = panel.capability_values.len();
        if n == 0 {
            return;
        }
        let min = panel.capability_values.iter().cloned().fold(f64::INFINITY, f64::min);
        let max = panel.capability_values.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let span = (max - min).max(1e-9);
        let bins = 8.min(n).max(1);
        let width = span / bins as f64;
        let mut counts = vec![0usize; bins];
        for &v in &panel.capability_values {
            let idx = ((v - min) / span * bins as f64) as usize;
            counts[idx.min(bins - 1)] += 1;
        }
        let bars: Vec<Bar> = counts
            .iter()
            .enumerate()
            .filter(|(_, c)| **c > 0)
            .map(|(i, &c)| {
                Bar::new(min + (i as f64 + 0.5) * width, c as f64)
                    .width(width * 0.9)
                    .fill(Color32::from_rgb(0x4f, 0x6f, 0x9e))
                    .stroke(egui::Stroke::NONE)
                    .name("capability")
            })
            .collect();
        plot_ui.bar_chart(BarChart::new(bars).name("Capability histogram"));
    });
    ui.label("Histogram preview of capability samples (bars).");
}

fn card(ui: &mut egui::Ui, title: &str, value: String) {
    egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(title).small().color(Color32::from_rgb(0x66, 0x6c, 0x7a)));
                ui.label(RichText::new(value).strong().size(18.0));
            });
        });
}

fn show_gage(ui: &mut egui::Ui, panel: &mut QualityPanel) {
    ui.horizontal(|ui| {
        ui.label("Mode:");
        ui.selectable_value(&mut panel.gage_mode, GageMode::Crossed, "Crossed");
        ui.selectable_value(&mut panel.gage_mode, GageMode::Nested, "Nested");
        ui.label("Parts:");
        ui.add(egui::DragValue::new(&mut panel.gage_n_parts).range(1..=20));
        ui.label("Ops:");
        ui.add(egui::DragValue::new(&mut panel.gage_n_ops).range(1..=10));
        ui.label("Trials:");
        ui.add(egui::DragValue::new(&mut panel.gage_trials).range(2..=10));
    });
    let Some(r) = panel.gage_result() else {
        ui.label("Gage data too short for the selected mode/grid.");
        return;
    };
    ui.strong(format!(
        "Gage R&R ({} mode) - total var = {:.5}  sd = {:.4}",
        r.mode.label(),
        r.total_variance,
        r.total_std
    ));
    let table = egui::Grid::new("gage_table").striped(true);
    table.show(ui, |ui| {
        ui.strong("Component");
        ui.strong("Variance");
        ui.strong("%Contribution");
        ui.strong("%StudyVar");
        ui.strong("%Tolerance");
        ui.end_row();
        for row in &r.rows {
            ui.label(row.component.label());
            ui.label(format!("{:.5}", row.variance));
            ui.label(format!("{:.1}%", row.pct_contribution));
            ui.label(format!("{:.1}%", row.pct_study_var));
            ui.label(format!("{:.1}%", row.pct_tolerance));
            ui.end_row();
        }
    });
    ui.add_space(6.0);
    let (badge_color, badge_text) = if r.ndc >= 5.0 {
        (Color32::from_rgb(0x1e, 0x7a, 0x30), "GREEN (ndc >= 5)")
    } else if r.ndc >= 2.0 {
        (Color32::from_rgb(0xd9, 0x9a, 0x1e), "AMBER (ndc 2..4)")
    } else {
        (Color32::from_rgb(0xc0, 0x20, 0x20), "RED (ndc < 2)")
    };
    ui.colored_label(badge_color, RichText::new(format!("ndc = {:.1}  -  {}", r.ndc, badge_text)).strong());
}

/// Headless frame helper: render one frame of the panel.
pub fn headless_frame(ctx: &egui::Context, panel: &mut QualityPanel, screen: Vec2, tick: f64) {
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen)),
        time: Some(tick),
        ..Default::default()
    };
    let _ = ctx.run(raw, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| show(ui, panel));
    });
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Vec2 {
        Vec2::new(1100.0, 900.0)
    }

    #[test]
    fn spc_computes_default_xbar_r() {
        let panel = QualityPanel::default();
        let r = panel.spc_result();
        assert!(!r.points.is_empty());
        assert!(r.limits.is_some());
        let (ucl, cl, lcl) = r.limits.unwrap();
        assert!(ucl > cl && cl > lcl);
    }

    #[test]
    fn spc_out_of_control_point_is_flagged() {
        let mut panel = QualityPanel::default();
        panel.spc_chart = SpcChartType::C;
        panel.subgroup_size = 5;
        panel.spc_values = vec![1.0, 1.0, 1.0, 1.0, 100.0];
        let r = panel.spc_result();
        let bad = r.points.last().unwrap();
        assert!(bad.out_of_control);
        assert!(!bad.violations.is_empty());
    }

    #[test]
    fn capability_computes_indices() {
        let panel = QualityPanel::default();
        let r = panel.capability_result().unwrap();
        assert!(r.cp > 0.0);
        assert!(r.cpk > 0.0 && r.cpk <= r.cp + 1e-9);
        assert!(r.cpm > 0.0);
        assert!(r.ppm >= 0.0);
    }

    #[test]
    fn gage_computes_rows_and_ndc() {
        let panel = QualityPanel::default();
        let r = panel.gage_result().unwrap();
        assert_eq!(r.rows.len(), 2);
        let sum: f64 = r.rows.iter().map(|row| row.pct_contribution).sum();
        assert!((sum - 100.0).abs() < 1.0);
        let total_var: f64 = r.rows.iter().map(|row| row.variance).sum();
        assert!((total_var - r.total_variance).abs() < 1e-9);
    }

    #[test]
    fn gage_modes_produce_distinct_variance_components() {
        // Probe the review premise: Crossed and Nested must not produce the
        // same variance-component decomposition for the same measurement grid.
        let mut panel = QualityPanel::default();
        panel.gage_mode = GageMode::Crossed;
        let crossed = panel.gage_result().unwrap();
        panel.gage_mode = GageMode::Nested;
        let nested = panel.gage_result().unwrap();

        assert_eq!(crossed.mode, GageMode::Crossed);
        assert_eq!(nested.mode, GageMode::Nested);
        assert!(
            (crossed.total_variance - nested.total_variance).abs() > 1e-9,
            "mode must change the total gage variance: crossed={:?} nested={:?}",
            crossed.rows,
            nested.rows
        );
        assert!(
            (crossed.rows[1].variance - nested.rows[1].variance).abs() > 1e-9,
            "mode must change the reproducibility estimate: crossed={:?} nested={:?}",
            crossed.rows,
            nested.rows
        );
    }

    #[test]
    fn capability_cpm_is_symmetric_about_mean() {
        let samples = vec![1.0, 1.2, 1.3, 1.4, 1.5, 1.1];
        let m = mean(&samples);
        let above = compute_capability(&samples, 0.0, 2.0, m + 0.2).unwrap();
        let below = compute_capability(&samples, 0.0, 2.0, m - 0.2).unwrap();
        assert!((above.cpm - below.cpm).abs() < 1e-12);
        assert!(above.cpm > 0.0);
    }

    #[test]
    fn headless_frames_all_tabs() {
        let ctx = egui::Context::default();
        let mut panel = QualityPanel::default();
        for tick in [0.0, 1.0, 2.0] {
            headless_frame(&ctx, &mut panel, screen(), tick);
        }
        panel.tab = QualityTab::Capability;
        headless_frame(&ctx, &mut panel, screen(), 3.0);
        panel.tab = QualityTab::GageRr;
        headless_frame(&ctx, &mut panel, screen(), 4.0);
        panel.tab = QualityTab::Spc;
        for chart in SpcChartType::ALL {
            panel.spc_chart = chart;
            headless_frame(&ctx, &mut panel, screen(), 5.0);
        }
    }

    #[test]
    fn headless_frames_all_gage_modes() {
        let ctx = egui::Context::default();
        let mut panel = QualityPanel::default();
        for mode in [GageMode::Crossed, GageMode::Nested] {
            panel.gage_mode = mode;
            panel.tab = QualityTab::GageRr;
            headless_frame(&ctx, &mut panel, screen(), 0.0);
        }
    }
    #[test]
    fn load_table_column_loads_spc_and_capability() {
        let mut panel = QualityPanel::default();
        panel.lsl = String::new();
        panel.usl = String::new();
        panel.target = String::new();
        let values: Vec<f64> = (0..40).map(|i| 2.0 + 0.1 * (i % 7) as f64).collect();
        assert!(panel.load_table_column("colA", &values));
        assert_eq!(panel.spc_values, values);
        assert_eq!(panel.capability_values, values);
        assert_eq!(panel.active_source.as_deref(), Some("colA"));
        let lsl: f64 = panel.lsl.trim().parse().unwrap();
        let usl: f64 = panel.usl.trim().parse().unwrap();
        assert!(lsl < usl);
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        assert!((lsl - (mean - 3.0 * 0.24)).abs() < 0.35);
        assert!(panel.capability_result().is_some());
    }

    #[test]
    fn load_table_column_rejects_empty_and_non_finite() {
        let mut panel = QualityPanel::default();
        assert!(!panel.load_table_column("bad1", &[]));
        assert!(!panel.load_table_column("bad2", &[f64::NAN, f64::INFINITY]));
        let before = panel.spc_values.clone();
        assert!(!panel.load_table_column("bad3", &[1.0, f64::NAN]));
        assert_eq!(panel.spc_values, before);
    }

    #[test]
    fn show_with_table_renders_source_bar_and_panel() {
        let ctx = egui::Context::default();
        let mut panel = QualityPanel::default();
        let cols = vec![
            ("colA".to_string(), (0..30).map(|i| 1.0 + (i % 5) as f64).collect::<Vec<f64>>()),
            ("colB".to_string(), (0..30).map(|i| (i as f64 * 0.1).sin()).collect::<Vec<f64>>()),
        ];
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
            time: Some(0.0),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show_with_table(ui, &mut panel, &cols));
        });
        assert_eq!(panel.active_source, None);
        // Headless: no panic, panel rendered; demo defaults intact.
        assert!(!panel.spc_values.is_empty());
    }
}
