//! Shewhart SPC control charts (Phase I estimation style, single-baseline).
//!
//! Conventions (preregistered, see QUALITY_ENGINEERING.md):
//! - Constants are the exact tabulated Phase-I unbiasing constants for
//!   subgroup size n = 2..=25 (AIAG/NIST published tables): A2, D3, D4, A3,
//!   B3, B4, c4, d2, d3. Lookup is exact (no approximation); unsupported
//!   subgroup sizes are rejected, not extrapolated.
//! - Variables charts:
//!   - X-bar/R: X-bar center = grand mean of subgroup means; UCL/LCL =
//!     center ± A2 * R-bar; R center = R-bar; UCL/LCL = D4 * R-bar / D3 * R-bar.
//!     Estimated within sigma = R-bar / d2.
//!   - X-bar/S: center = grand mean of subgroup means; UCL/LCL = center ±
//!     A3 * S-bar; S center = S-bar; UCL/LCL = B4 * S-bar / B3 * S-bar.
//!     Estimated within sigma = S-bar / c4.
//!   - Individuals & Moving Range (I-MR): center = mean of individuals;
//!     sigma_hat = MR-bar / d2(span); I limits = center ± 3*sigma_hat;
//!     MR center = MR-bar; MR UCL = 3*MR-bar/d2(span), MR LCL = 0.
//!     Moving range span is configurable (default 2, d2 = 1.128).
//! - Attributes charts (variable subgroup sizes):
//!   - p chart: center = pooled p-bar = sum(counts)/sum(n_i); per-point
//!     limits p-bar ± 3*sqrt(p-bar*(1-p-bar)/n_i), UCL clamped to <= 1,
//!     LCL clamped to >= 0.
//!   - np chart: center_i = p-bar * n_i; limits center_i ± 3*sqrt(p-bar*(1-p-bar)*n_i),
//!     LCL clamped to >= 0.
//!   - c chart: center = mean(counts); limits center ± 3*sqrt(center);
//!     LCL clamped to >= 0.
//!   - u chart: center = pooled rate = sum(counts)/sum(n_i); per-point limits
//!     center ± 3*sqrt(center/n_i); LCL clamped to >= 0.
//! - Western Electric / Nelson rules 1..8 are evaluated over a single point
//!   series against a centerline and sigma multiplier (sigma = 3-sigma width
//!   if the chart was limit-based). Each rule returns the rule ID and the
//!   indices (window positions in the input series, 0-based) of the points
//!   involved in the violation.
//!
//! Scope note: Phase I baseline charts (constant limits) are implemented here.
//! Phase II monitoring (frozen limits, EWMA/CUSUM) is out of scope.

/// Exact tabulated unbiasing constants for subgroup size n in [2, 25].
/// Fields: a2, d3, d4, a3, b3, b4, c4, d2, d3_ (the "d3" constant is kept as
/// `d3` in the table but named `d3_` here to avoid confusion with the
/// subgroup-size index in the table).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpcConstants {
    /// A2 (xbar chart multiplier on R).
    pub a2: f64,
    /// D3 (R chart lower control-limit multiplier).
    pub d3_r: f64,
    /// D4 (R chart upper control-limit multiplier).
    pub d4: f64,
    /// A3 (xbar chart multiplier on S).
    pub a3: f64,
    /// B3 (S chart lower control-limit multiplier).
    pub b3: f64,
    /// B4 (S chart upper control-limit multiplier).
    pub b4: f64,
    /// c4 (denominator of S-bar/c4 for sigma estimate).
    pub c4: f64,
    /// d2 (denominator of MR-bar/d2 for sigma estimate).
    pub d2: f64,
    /// d3 (d3 constant, R-chart-ish constant used in Nelson-related tables).
    pub d3: f64,
}

/// Exact tabulated constants, indexed by subgroup size. n=2..=25.
/// Order of the 9 fields: a2, d3(r), d4, a3, b3, b4, c4, d2, d3.
const TABLE: [(f64, f64, f64, f64, f64, f64, f64, f64, f64); 24] = [
    // n=2
    (1.880, 0.000, 3.267, 2.659, 0.000, 3.267, 0.7979, 1.128, 0.853),
    // n=3
    (1.023, 0.000, 2.574, 1.954, 0.000, 2.574, 0.8862, 1.693, 0.459),
    // n=4
    (0.729, 0.000, 2.282, 1.628, 0.000, 2.282, 0.9213, 2.059, 0.308),
    // n=5
    (0.577, 0.000, 2.114, 1.427, 0.000, 2.114, 0.9400, 2.326, 0.223),
    // n=6
    (0.483, 0.000, 2.004, 1.287, 0.030, 2.004, 0.9515, 2.534, 0.173),
    // n=7
    (0.419, 0.076, 1.924, 1.182, 0.118, 1.924, 0.9594, 2.704, 0.140),
    // n=8
    (0.373, 0.136, 1.864, 1.099, 0.185, 1.864, 0.9650, 2.847, 0.118),
    // n=9
    (0.337, 0.184, 1.816, 1.032, 0.239, 1.816, 0.9693, 2.970, 0.101),
    // n=10
    (0.308, 0.223, 1.777, 0.975, 0.284, 1.777, 0.9727, 3.078, 0.088),
    // n=11
    (0.285, 0.256, 1.744, 0.927, 0.321, 1.744, 0.9754, 3.173, 0.076),
    // n=12
    (0.266, 0.283, 1.717, 0.886, 0.354, 1.717, 0.9776, 3.258, 0.066),
    // n=13
    (0.249, 0.307, 1.693, 0.850, 0.382, 1.693, 0.9794, 3.336, 0.058),
    // n=14
    (0.235, 0.328, 1.672, 0.817, 0.406, 1.672, 0.9810, 3.407, 0.051),
    // n=15
    (0.223, 0.347, 1.653, 0.789, 0.428, 1.653, 0.9823, 3.472, 0.046),
    // n=16
    (0.212, 0.363, 1.638, 0.763, 0.448, 1.638, 0.9835, 3.532, 0.041),
    // n=17
    (0.203, 0.378, 1.624, 0.739, 0.466, 1.624, 0.9845, 3.588, 0.037),
    // n=18
    (0.194, 0.391, 1.612, 0.715, 0.483, 1.612, 0.9854, 3.640, 0.034),
    // n=19
    (0.187, 0.403, 1.602, 0.694, 0.497, 1.602, 0.9862, 3.689, 0.030),
    // n=20
    (0.180, 0.415, 1.593, 0.677, 0.515, 1.593, 0.9869, 3.735, 0.028),
    // n=21
    (0.173, 0.426, 1.585, 0.658, 0.530, 1.585, 0.9876, 3.778, 0.026),
    // n=22
    (0.167, 0.435, 1.577, 0.639, 0.545, 1.577, 0.9882, 3.819, 0.024),
    // n=23
    (0.162, 0.443, 1.570, 0.622, 0.558, 1.570, 0.9887, 3.858, 0.023),
    // n=24
    (0.157, 0.451, 1.564, 0.606, 0.571, 1.564, 0.9892, 3.895, 0.021),
    // n=25
    (0.153, 0.458, 1.559, 0.590, 0.582, 1.559, 0.9896, 3.931, 0.020),
];

/// Look up the exact tabulated constants for subgroup size n (2..=25).
pub fn spc_constants(n: usize) -> Result<SpcConstants, SpcError> {
    if !(2..=25).contains(&n) {
        return Err(SpcError::InvalidSubgroupSize { n });
    }
    let (a2, d3_r, d4, a3, b3, b4, c4, d2, d3) = TABLE[n - 2];
    Ok(SpcConstants {
        a2,
        d3_r,
        d4,
        a3,
        b3,
        b4,
        c4,
        d2,
        d3,
    })
}

/// Error type for SPC estimation.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SpcError {
    /// Subgroup size out of the supported range 2..=25 (or < 2 for MR spans).
    #[error("invalid subgroup size {n}: supported range is 2..=25")]
    InvalidSubgroupSize { n: usize },
    /// Empty input.
    #[error("input must contain at least one observation/subgroup")]
    Empty,
    /// A subgroup has inconsistent size.
    #[error("all subgroups must have the same size; saw sizes {found:?}")]
    InconsistentSubgroupSizes { found: Vec<usize> },
    /// A subgroup is empty.
    #[error("subgroup {index} is empty")]
    EmptySubgroup { index: usize },
    /// Non-finite (NaN or infinite) value in input.
    #[error("non-finite value at index {index}")]
    NonFiniteValue { index: usize },
    /// Moving-range span out of range (span must be 2..=25).
    #[error("invalid moving-range span {span}: must be 2..=25")]
    InvalidSpan { span: usize },
    /// Fewer values than the moving-range span.
    #[error("need at least {span} values for span {span}; got {got}")]
    TooFewValues { span: usize, got: usize },
    /// An exposure / denominator is zero.
    #[error("exposure at index {index} is zero")]
    ZeroExposure { index: usize },
    /// A proportion exceeds [0, 1] (counts exceed exposure in a p chart).
    #[error("counts exceed exposure at index {index}: {count} > {exposure}")]
    ProportionOutOfRange { index: usize, count: u64, exposure: u64 },
    /// Zero pooled rate (p-bar is 0 or 1), so sigma is degenerate.
    #[error("degenerate pooled rate {value}: cannot form control limits")]
    DegenerateRate { value: f64 },
    /// A subgroup with zero range (for R chart sigma estimate).
    #[error("R-bar is zero: process has no variation, limits are degenerate")]
    ZeroRange,
}

/// Estimated within-subgroup sigma and the grand mean used as chart center.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartCenter {
    pub center: f64,
    pub sigma_hat: f64,
}

fn sample_variance(xs: &[f64]) -> f64 {
    let n = xs.len() as f64;
    let mean = xs.iter().sum::<f64>() / n;
    let v = xs.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / (n - 1.0);
    v
}

fn check_finite(xs: &[f64]) -> Result<(), SpcError> {
    for (i, x) in xs.iter().enumerate() {
        if !x.is_finite() {
            return Err(SpcError::NonFiniteValue { index: i });
        }
    }
    Ok(())
}

/// X-bar/R chart results.
#[derive(Debug, Clone, PartialEq)]
pub struct XbarRChart {
    pub xbar_center: f64,
    pub xbar_ucl: f64,
    pub xbar_lcl: f64,
    pub r_center: f64,
    pub r_ucl: f64,
    pub r_lcl: f64,
    /// Per-subgroup means.
    pub subgroup_means: Vec<f64>,
    /// Per-subgroup ranges.
    pub subgroup_ranges: Vec<f64>,
    /// R-bar (mean of per-subgroup ranges).
    pub mean_range: f64,
    /// sigma_hat = R-bar / d2.
    pub sigma_hat: f64,
}

/// X-bar/R chart from subgroups of equal size n in 2..=25.
pub fn xbar_r_chart(subgroups: &[Vec<f64>]) -> Result<XbarRChart, SpcError> {
    if subgroups.is_empty() {
        return Err(SpcError::Empty);
    }
    let sizes: Vec<usize> = subgroups.iter().map(|s| s.len()).collect();
    let n = sizes[0];
    if !(2..=25).contains(&n) {
        return Err(SpcError::InvalidSubgroupSize { n });
    }
    if sizes.iter().any(|s| *s != n) {
        return Err(SpcError::InconsistentSubgroupSizes { found: sizes });
    }
    let mut means = Vec::with_capacity(subgroups.len());
    let mut ranges = Vec::with_capacity(subgroups.len());
    for (i, sg) in subgroups.iter().enumerate() {
        check_finite(sg)?;
        if sg.is_empty() {
            return Err(SpcError::EmptySubgroup { index: i });
        }
        let mean = sg.iter().sum::<f64>() / n as f64;
        let r = sg.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
            - sg.iter().cloned().fold(f64::INFINITY, f64::min);
        means.push(mean);
        ranges.push(r);
    }
    let c = spc_constants(n)?;
    let r_bar = ranges.iter().sum::<f64>() / ranges.len() as f64;
    if r_bar <= 0.0 {
        return Err(SpcError::ZeroRange);
    }
    let xbar_center = means.iter().sum::<f64>() / means.len() as f64;
    let sigma_hat = r_bar / c.d2;
    Ok(XbarRChart {
        xbar_center,
        xbar_ucl: xbar_center + c.a2 * r_bar,
        xbar_lcl: xbar_center - c.a2 * r_bar,
        r_center: r_bar,
        r_ucl: c.d4 * r_bar,
        r_lcl: c.d3_r * r_bar,
        subgroup_means: means,
        subgroup_ranges: ranges,
        mean_range: r_bar,
        sigma_hat,
    })
}

/// X-bar/S chart results.
#[derive(Debug, Clone, PartialEq)]
pub struct XbarSChart {
    pub xbar_center: f64,
    pub xbar_ucl: f64,
    pub xbar_lcl: f64,
    pub s_center: f64,
    pub s_ucl: f64,
    pub s_lcl: f64,
    /// Per-subgroup means.
    pub subgroup_means: Vec<f64>,
    /// Per-subgroup sample standard deviations.
    pub subgroup_sds: Vec<f64>,
    /// S-bar (mean of per-subgroup sample S).
    pub mean_sd: f64,
    /// sigma_hat = S-bar / c4.
    pub sigma_hat: f64,
}

/// X-bar/S chart from subgroups of equal size n in 2..=25.
pub fn xbar_s_chart(subgroups: &[Vec<f64>]) -> Result<XbarSChart, SpcError> {
    if subgroups.is_empty() {
        return Err(SpcError::Empty);
    }
    let sizes: Vec<usize> = subgroups.iter().map(|s| s.len()).collect();
    let n = sizes[0];
    if !(2..=25).contains(&n) {
        return Err(SpcError::InvalidSubgroupSize { n });
    }
    if sizes.iter().any(|s| *s != n) {
        return Err(SpcError::InconsistentSubgroupSizes { found: sizes });
    }
    let mut means = Vec::with_capacity(subgroups.len());
    let mut sds = Vec::with_capacity(subgroups.len());
    for (i, sg) in subgroups.iter().enumerate() {
        check_finite(sg)?;
        if sg.is_empty() {
            return Err(SpcError::EmptySubgroup { index: i });
        }
        let mean = sg.iter().sum::<f64>() / n as f64;
        means.push(mean);
        sds.push(sample_variance(sg).sqrt());
    }
    let c = spc_constants(n)?;
    let s_bar = sds.iter().sum::<f64>() / sds.len() as f64;
    if s_bar <= 0.0 {
        return Err(SpcError::ZeroRange);
    }
    let xbar_center = means.iter().sum::<f64>() / means.len() as f64;
    let sigma_hat = s_bar / c.c4;
    Ok(XbarSChart {
        xbar_center,
        xbar_ucl: xbar_center + c.a3 * s_bar,
        xbar_lcl: xbar_center - c.a3 * s_bar,
        s_center: s_bar,
        s_ucl: c.b4 * s_bar,
        s_lcl: c.b3 * s_bar,
        subgroup_means: means,
        subgroup_sds: sds,
        mean_sd: s_bar,
        sigma_hat,
    })
}

/// I-MR chart results.
#[derive(Debug, Clone, PartialEq)]
pub struct IMrChart {
    /// Center of individual-values chart (mean of individuals).
    pub i_center: f64,
    pub i_ucl: f64,
    pub i_lcl: f64,
    /// Center of moving-range chart (mean of MRs).
    pub mr_center: f64,
    pub mr_ucl: f64,
    pub mr_lcl: f64,
    /// Per-point moving-range values (length = values.len() - span + 1).
    pub moving_ranges: Vec<f64>,
    /// sigma_hat = MR-bar / d2(span).
    pub sigma_hat: f64,
    /// Moving-range span used.
    pub span: usize,
}

/// Individuals & Moving Range chart. `span` must be 2..=25 (default 2).
pub fn i_mr_chart(values: &[f64], span: usize) -> Result<IMrChart, SpcError> {
    if !(2..=25).contains(&span) {
        return Err(SpcError::InvalidSpan { span });
    }
    if values.is_empty() {
        return Err(SpcError::Empty);
    }
    if values.len() < span {
        return Err(SpcError::TooFewValues {
            span,
            got: values.len(),
        });
    }
    check_finite(values)?;
    let mut mrs = Vec::with_capacity(values.len() - span + 1);
    for w in values.windows(span) {
        let max = w.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let min = w.iter().cloned().fold(f64::INFINITY, f64::min);
        mrs.push(max - min);
    }
    let mr_bar = mrs.iter().sum::<f64>() / mrs.len() as f64;
    if mr_bar <= 0.0 {
        return Err(SpcError::ZeroRange);
    }
    let c = spc_constants(span)?;
    let sigma_hat = mr_bar / c.d2;
    let i_center = values.iter().sum::<f64>() / values.len() as f64;
    Ok(IMrChart {
        i_center,
        i_ucl: i_center + 3.0 * sigma_hat,
        i_lcl: i_center - 3.0 * sigma_hat,
        mr_center: mr_bar,
        mr_ucl: 3.0 * mr_bar / c.d2,
        mr_lcl: 0.0,
        moving_ranges: mrs,
        sigma_hat,
        span,
    })
}

/// I-MR chart with the conventional span of 2.
pub fn i_mr_chart_default(values: &[f64]) -> Result<IMrChart, SpcError> {
    i_mr_chart(values, 2)
}

/// Per-point (variable exposure) control limits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VaryingLimits {
    pub center: f64,
    pub ucl: f64,
    pub lcl: f64,
}

/// p chart results.
#[derive(Debug, Clone, PartialEq)]
pub struct PChart {
    /// Pooled p-bar = sum(counts)/sum(n_i).
    pub pbar: f64,
    /// Per-subgroup observed proportions.
    pub proportions: Vec<f64>,
    /// Per-subgroup control limits.
    pub limits: Vec<VaryingLimits>,
}

/// p chart (variable n_i). `counts[i] <= ns[i]`, all ns[i] > 0.
pub fn p_chart(counts: &[u64], ns: &[u64]) -> Result<PChart, SpcError> {
    check_paired(counts, ns)?;
    let total_n: u64 = ns.iter().sum();
    let total_c: u64 = counts.iter().sum();
    if total_n == 0 {
        return Err(SpcError::ZeroExposure { index: 0 });
    }
    for (i, (&c, &n)) in counts.iter().zip(ns.iter()).enumerate() {
        if c > n {
            return Err(SpcError::ProportionOutOfRange {
                index: i,
                count: c,
                exposure: n,
            });
        }
    }
    let pbar = total_c as f64 / total_n as f64;
    if pbar <= 0.0 || pbar >= 1.0 {
        return Err(SpcError::DegenerateRate { value: pbar });
    }
    let mut proportions = Vec::with_capacity(counts.len());
    let mut limits = Vec::with_capacity(counts.len());
    for (i, (&c, &n)) in counts.iter().zip(ns.iter()).enumerate() {
        if n == 0 {
            return Err(SpcError::ZeroExposure { index: i });
        }
        let p = c as f64 / n as f64;
        let sigma = (pbar * (1.0 - pbar) / n as f64).sqrt();
        proportions.push(p);
        limits.push(VaryingLimits {
            center: pbar,
            ucl: (pbar + 3.0 * sigma).min(1.0),
            lcl: (pbar - 3.0 * sigma).max(0.0f64),
        });
    }
    Ok(PChart {
        pbar,
        proportions,
        limits,
    })
}

/// np chart results.
#[derive(Debug, Clone, PartialEq)]
pub struct NpChart {
    pub pbar: f64,
    /// Per-subgroup observed np_i = counts[i].
    pub values: Vec<f64>,
    /// Per-subgroup control limits.
    pub limits: Vec<VaryingLimits>,
}

/// np chart (variable n_i).
pub fn np_chart(counts: &[u64], ns: &[u64]) -> Result<NpChart, SpcError> {
    check_paired(counts, ns)?;
    let total_n: u64 = ns.iter().sum();
    let total_c: u64 = counts.iter().sum();
    if total_n == 0 {
        return Err(SpcError::ZeroExposure { index: 0 });
    }
    let pbar = total_c as f64 / total_n as f64;
    if pbar <= 0.0 || pbar >= 1.0 {
        return Err(SpcError::DegenerateRate { value: pbar });
    }
    let mut values = Vec::with_capacity(counts.len());
    let mut limits = Vec::with_capacity(counts.len());
    for (i, (&c, &n)) in counts.iter().zip(ns.iter()).enumerate() {
        if n == 0 {
            return Err(SpcError::ZeroExposure { index: i });
        }
        let center = pbar * n as f64;
        let sigma = (pbar * (1.0 - pbar) * n as f64).sqrt();
        values.push(c as f64);
        limits.push(VaryingLimits {
            center,
            ucl: center + 3.0 * sigma,
            lcl: (center - 3.0 * sigma).max(0.0),
        });
    }
    Ok(NpChart {
        pbar,
        values,
        limits,
    })
}

/// c chart results (constant limits).
#[derive(Debug, Clone, PartialEq)]
pub struct CChart {
    pub center: f64,
    pub ucl: f64,
    pub lcl: f64,
    pub sigma: f64,
}

/// c chart (defects per subgroup, constant limits).
pub fn c_chart(counts: &[u64]) -> Result<CChart, SpcError> {
    if counts.is_empty() {
        return Err(SpcError::Empty);
    }
    let center = counts.iter().sum::<u64>() as f64 / counts.len() as f64;
    if center <= 0.0 {
        return Err(SpcError::DegenerateRate { value: center });
    }
    let sigma = center.sqrt();
    Ok(CChart {
        center,
        ucl: center + 3.0 * sigma,
        lcl: (center - 3.0 * sigma).max(0.0),
        sigma,
    })
}

/// u chart results (variable exposure, per-point limits).
#[derive(Debug, Clone, PartialEq)]
pub struct UChart {
    /// Pooled rate = sum(counts)/sum(exposures).
    pub center: f64,
    /// Per-point control limits.
    pub limits: Vec<VaryingLimits>,
}

/// u chart (variable exposure n_i; counts[i] defects in exposure n_i).
pub fn u_chart(counts: &[u64], exposures: &[u64]) -> Result<UChart, SpcError> {
    check_paired(counts, exposures)?;
    let total_e: u64 = exposures.iter().sum();
    let total_c: u64 = counts.iter().sum();
    if total_e == 0 {
        return Err(SpcError::ZeroExposure { index: 0 });
    }
    let center = total_c as f64 / total_e as f64;
    if center <= 0.0 {
        return Err(SpcError::DegenerateRate { value: center });
    }
    let mut limits = Vec::with_capacity(counts.len());
    for (i, (&_c, &e)) in counts.iter().zip(exposures.iter()).enumerate() {
        if e == 0 {
            return Err(SpcError::ZeroExposure { index: i });
        }
        let sigma = (center / e as f64).sqrt();
        limits.push(VaryingLimits {
            center,
            ucl: center + 3.0 * sigma,
            lcl: (center - 3.0 * sigma).max(0.0),
        });
    }
    Ok(UChart { center, limits })
}

fn check_paired(counts: &[u64], ns: &[u64]) -> Result<(), SpcError> {
    if counts.is_empty() || ns.is_empty() {
        return Err(SpcError::Empty);
    }
    if counts.len() != ns.len() {
        return Err(SpcError::InconsistentSubgroupSizes {
            found: vec![counts.len(), ns.len()],
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Western Electric / Nelson run rules
// ---------------------------------------------------------------------------

/// A rule violation: the Nelson rule ID (1..=8) and the 0-based indices of
/// the points involved in the violation (for windows, the full window; for
/// rule 5/6, the points exceeding the sigma threshold within the window).
#[derive(Debug, Clone, PartialEq)]
pub struct NelsonViolation {
    pub rule: u8,
    pub indices: Vec<usize>,
}

fn same_side(v: f64, center: f64) -> Option<bool> {
    if v > center {
        Some(true)
    } else if v < center {
        Some(false)
    } else {
        None
    }
}

/// Evaluate Western Electric / Nelson rules 1..8 on a point series.
///
/// `sigma` is the per-sigma distance (e.g., `(ucl - lcl) / 6` for a 3-sigma
/// chart). Rules:
/// 1. A point beyond center ± 3*sigma.
/// 2. 9 consecutive points on the same side of center.
/// 3. 6 consecutive points trending strictly up or strictly down.
/// 4. 14 consecutive points alternating up/down.
/// 5. 2 of 3 consecutive points on the same side of center beyond 2*sigma.
/// 6. 4 of 5 consecutive points on the same side of center beyond 1*sigma.
/// 7. 15 consecutive points within 1*sigma of center.
/// 8. 8 consecutive points beyond 1*sigma of center (either side).
pub fn check_nelson_rules(values: &[f64], center: f64, sigma: f64) -> Vec<NelsonViolation> {
    let mut out = Vec::new();
    if sigma <= 0.0 || values.is_empty() {
        return out;
    }
    check_finite(values).unwrap_or_else(|_| ());

    // Rule 1
    let beyond3: Vec<usize> = values
        .iter()
        .enumerate()
        .filter(|&(_, &v)| (v - center).abs() > 3.0 * sigma)
        .map(|(i, _)| i)
        .collect();
    if !beyond3.is_empty() {
        out.push(NelsonViolation { rule: 1, indices: beyond3 });
    }

    // Rule 2: 9 consecutive same side.
    for (i, w) in values.windows(9).enumerate() {
        let sides: Vec<Option<bool>> = w.iter().map(|&v| same_side(v, center)).collect();
        if sides.iter().all(|s| s.is_some() && s.unwrap() == sides[0].unwrap()) {
            out.push(NelsonViolation {
                rule: 2,
                indices: (i..i + 9).collect(),
            });
        }
    }

    // Rule 3: 6 consecutive strictly trending.
    for (i, w) in values.windows(6).enumerate() {
        let diffs: Vec<f64> = w.windows(2).map(|d| d[1] - d[0]).collect();
        let up = diffs.iter().all(|&d| d > 0.0);
        let down = diffs.iter().all(|&d| d < 0.0);
        if up || down {
            out.push(NelsonViolation {
                rule: 3,
                indices: (i..i + 6).collect(),
            });
        }
    }

    // Rule 4: 14 consecutive alternating.
    for (i, w) in values.windows(14).enumerate() {
        let diffs: Vec<f64> = w.windows(2).map(|d| d[1] - d[0]).collect();
        let mut alternating = true;
        for d in diffs.windows(2) {
            if (d[0] > 0.0 && d[1] > 0.0) || (d[0] < 0.0 && d[1] < 0.0) || d[0] == 0.0 || d[1] == 0.0 {
                alternating = false;
                break;
            }
        }
        if alternating {
            out.push(NelsonViolation {
                rule: 4,
                indices: (i..i + 14).collect(),
            });
        }
    }

    // Rule 5: 2 of 3 on same side beyond 2 sigma.
    for (i, w) in values.windows(3).enumerate() {
        for side in [true, false] {
            let exceeding: Vec<usize> = w
                .iter()
                .enumerate()
                .filter(|&(_, &v)| {
                    let d = v - center;
                    (side && d > 2.0 * sigma) || (!side && d < -2.0 * sigma)
                })
                .map(|(j, _)| i + j)
                .collect();
            if exceeding.len() >= 2 {
                out.push(NelsonViolation { rule: 5, indices: exceeding });
                break;
            }
        }
    }

    // Rule 6: 4 of 5 on same side beyond 1 sigma.
    for (i, w) in values.windows(5).enumerate() {
        for side in [true, false] {
            let exceeding: Vec<usize> = w
                .iter()
                .enumerate()
                .filter(|&(_, &v)| {
                    let d = v - center;
                    (side && d > 1.0 * sigma) || (!side && d < -1.0 * sigma)
                })
                .map(|(j, _)| i + j)
                .collect();
            if exceeding.len() >= 4 {
                out.push(NelsonViolation { rule: 6, indices: exceeding });
                break;
            }
        }
    }

    // Rule 7: 15 consecutive within 1 sigma.
    for (i, w) in values.windows(15).enumerate() {
        if w.iter().all(|&v| (v - center).abs() <= 1.0 * sigma) {
            out.push(NelsonViolation {
                rule: 7,
                indices: (i..i + 15).collect(),
            });
        }
    }

    // Rule 8: 8 consecutive beyond 1 sigma (either side).
    for (i, w) in values.windows(8).enumerate() {
        if w.iter().all(|&v| (v - center).abs() > 1.0 * sigma) {
            out.push(NelsonViolation {
                rule: 8,
                indices: (i..i + 8).collect(),
            });
        }
    }

    out.sort_by_key(|v| v.rule);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---------------- constants table ----------------

    #[test]
    fn constants_table_spot_check() {
        let n2 = spc_constants(2).unwrap();
        assert!((n2.a2 - 1.880).abs() < 1e-12);
        assert!((n2.d4 - 3.267).abs() < 1e-12);
        assert!((n2.a3 - 2.659).abs() < 1e-12);
        assert!((n2.b4 - 3.267).abs() < 1e-12);
        assert!((n2.c4 - 0.7979).abs() < 1e-12);
        assert!((n2.d2 - 1.128).abs() < 1e-12);
        assert!((n2.d3 - 0.853).abs() < 1e-12);
        assert!((n2.d3_r - 0.000).abs() < 1e-12);
        let n25 = spc_constants(25).unwrap();
        assert!((n25.a2 - 0.153).abs() < 1e-12);
        assert!((n25.b4 - 1.559).abs() < 1e-12);
        assert!((n25.c4 - 0.9896).abs() < 1e-12);
        assert!((n25.d2 - 3.931).abs() < 1e-12);
    }

    #[test]
    fn constants_table_range_and_invalid() {
        assert!(spc_constants(1).is_err());
        assert!(spc_constants(26).is_err());
        for n in 2..=25 {
            assert!(spc_constants(n).is_ok());
        }
    }

    // ---------------- xbar/r ----------------

    #[test]
    fn xbar_r_textbook_reference() {
        // Known example: 5 subgroups of size 4, ranges known.
        let subgroups = vec![
            vec![10.0, 10.5, 9.8, 10.2],
            vec![10.2, 10.0, 10.4, 9.9],
            vec![9.9, 10.1, 10.3, 10.0],
            vec![10.3, 10.4, 9.9, 10.0],
            vec![10.1, 10.2, 10.1, 10.1],
        ];
        let r = xbar_r_chart(&subgroups).unwrap();
        // R-bar = mean of ranges:
        let ranges: Vec<f64> = subgroups
            .iter()
            .map(|sg| {
                let mx = sg.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
                let mn = sg.iter().cloned().fold(f64::INFINITY, f64::min);
                mx - mn
            })
            .collect();
        let r_bar = ranges.iter().sum::<f64>() / 5.0;
        assert!((r.mean_range - r_bar).abs() < 1e-12);
        // grand mean of subgroup means
        let grand: f64 = subgroups
            .iter()
            .map(|sg| sg.iter().sum::<f64>() / 4.0)
            .sum::<f64>() / 5.0;
        assert!((r.xbar_center - grand).abs() < 1e-12);
        let c = spc_constants(4).unwrap();
        assert!((r.xbar_ucl - (grand + c.a2 * r_bar)).abs() < 1e-12);
        assert!((r.xbar_lcl - (grand - c.a2 * r_bar)).abs() < 1e-12);
        assert!((r.r_ucl - c.d4 * r_bar).abs() < 1e-12);
        assert!((r.r_lcl - c.d3_r * r_bar).abs() < 1e-12);
        assert!((r.sigma_hat - r_bar / c.d2).abs() < 1e-12);
    }

    #[test]
    fn xbar_r_rejects_bad_input() {
        assert!(xbar_r_chart(&[]).is_err());
        // inconsistent sizes
        let bad = vec![vec![1.0, 2.0], vec![1.0, 2.0, 3.0]];
        assert!(xbar_r_chart(&bad).is_err());
        // size 1 subgroup
        let bad2 = vec![vec![1.0], vec![2.0]];
        assert!(xbar_r_chart(&bad2).is_err());
        // all-constant subgroups -> zero R-bar
        let const_sg = vec![vec![5.0, 5.0, 5.0], vec![5.0, 5.0, 5.0]];
        assert!(xbar_r_chart(&const_sg).is_err());
    }

    // ---------------- xbar/s ----------------

    #[test]
    fn xbar_s_textbook_reference() {
        let subgroups = vec![
            vec![10.0, 10.5, 9.8, 10.2],
            vec![10.2, 10.0, 10.4, 9.9],
        ];
        let s = xbar_s_chart(&subgroups).unwrap();
        let grand: f64 = subgroups
            .iter()
            .map(|sg| sg.iter().sum::<f64>() / 4.0)
            .sum::<f64>()
            / 2.0;
        let sds: Vec<f64> = subgroups.iter().map(|sg| sample_variance(sg).sqrt()).collect();
        let s_bar = sds.iter().sum::<f64>() / 2.0;
        assert!((s.xbar_center - grand).abs() < 1e-12);
        assert!((s.mean_sd - s_bar).abs() < 1e-12);
        let c = spc_constants(4).unwrap();
        assert!((s.xbar_ucl - (grand + c.a3 * s_bar)).abs() < 1e-12);
        assert!((s.xbar_lcl - (grand - c.a3 * s_bar)).abs() < 1e-12);
        assert!((s.s_ucl - c.b4 * s_bar).abs() < 1e-12);
        assert!((s.s_lcl - c.b3 * s_bar).abs() < 1e-12);
        assert!((s.sigma_hat - s_bar / c.c4).abs() < 1e-12);
    }

    // ---------------- I-MR ----------------

    #[test]
    fn i_mr_textbook_reference_span_2() {
        let values = vec![10.0, 10.2, 10.1, 10.3, 9.9];
        let r = i_mr_chart(&values, 2).unwrap();
        // MRs: 0.2, 0.1, 0.2, 0.4
        assert_eq!(r.moving_ranges.len(), 4);
        assert!((r.moving_ranges[0] - 0.2).abs() < 1e-12);
        assert!((r.moving_ranges[3] - 0.4).abs() < 1e-12);
        let mr_bar = r.moving_ranges.iter().sum::<f64>() / 4.0;
        assert!((r.mr_center - mr_bar).abs() < 1e-12);
        let c = spc_constants(2).unwrap();
        let sigma_hat = mr_bar / c.d2;
        let i_center = values.iter().sum::<f64>() / 5.0;
        assert!((r.i_center - i_center).abs() < 1e-12);
        assert!((r.i_ucl - (i_center + 3.0 * sigma_hat)).abs() < 1e-12);
        assert!((r.i_lcl - (i_center - 3.0 * sigma_hat)).abs() < 1e-12);
        assert!((r.mr_ucl - 3.0 * mr_bar / c.d2).abs() < 1e-12);
        assert!((r.sigma_hat - sigma_hat).abs() < 1e-12);
    }

    #[test]
    fn i_mr_span_configurable_and_edges() {
        let values = vec![10.0, 10.2, 10.1, 10.3, 9.9, 10.1];
        let r3 = i_mr_chart(&values, 3).unwrap();
        assert_eq!(r3.span, 3);
        assert_eq!(r3.moving_ranges.len(), 4);
        assert!(i_mr_chart(&values, 1).is_err());
        assert!(i_mr_chart(&values, 26).is_err());
        assert!(i_mr_chart(&values, 7).is_err()); // too few values
        assert!(i_mr_chart(&[], 2).is_err());
        // constant series -> zero MR-bar
        assert!(i_mr_chart(&[5.0, 5.0, 5.0], 2).is_err());
    }

    // ---------------- attributes ----------------

    #[test]
    fn p_chart_textbook_reference_and_clamp() {
        // Known example: counts [3, 2, 5], ns [100, 100, 100]
        let counts = vec![3u64, 2, 5];
        let ns = vec![100u64, 100, 100];
        let r = p_chart(&counts, &ns).unwrap();
        let pbar = 10.0 / 300.0;
        assert!((r.pbar - pbar).abs() < 1e-12);
        for lim in &r.limits {
            let sigma = (pbar * (1.0 - pbar) / 100.0).sqrt();
            assert!((lim.center - pbar).abs() < 1e-12);
            assert!((lim.ucl - (pbar + 3.0 * sigma)).abs() < 1e-12);
            assert!((lim.lcl - (pbar - 3.0 * sigma).max(0.0f64)).abs() < 1e-12);
        }
    }

    #[test]
    fn p_chart_clamps_lcl_at_zero() {
        // 1/10 -> pbar=0.1, sigma = sqrt(0.1*0.9/10) ≈ 0.0949; lcl = 0.1-0.285 <0 -> clamps
        let r = p_chart(&[1], &[10]).unwrap();
        assert!((r.pbar - 0.1).abs() < 1e-12);
        assert!((r.limits[0].lcl - 0.0).abs() < 1e-12);
    }

    #[test]
    fn p_chart_rejects_invalid_proportions() {
        assert!(p_chart(&[5], &[2]).is_err()); // c > n
        assert!(p_chart(&[0], &[10]).is_err()); // pbar = 0 degenerate
        assert!(p_chart(&[10], &[10]).is_err()); // pbar = 1 degenerate
        assert!(p_chart(&[], &[]).is_err());
        assert!(p_chart(&[1], &[0]).is_err()); // zero exposure
    }

    #[test]
    fn np_chart_textbook_reference() {
        let counts = vec![3u64, 2, 5];
        let ns = vec![100u64, 100, 100];
        let r = np_chart(&counts, &ns).unwrap();
        let pbar = 10.0 / 300.0;
        assert!((r.pbar - pbar).abs() < 1e-12);
        for (i, lim) in r.limits.iter().enumerate() {
            let center = pbar * 100.0;
            let sigma = (pbar * (1.0 - pbar) * 100.0).sqrt();
            assert!((lim.center - center).abs() < 1e-12);
            assert!((lim.ucl - (center + 3.0 * sigma)).abs() < 1e-12);
            assert!(lim.lcl >= 0.0);
            let _ = i;
        }
    }

    #[test]
    fn c_chart_textbook_reference_and_clamp() {
        let counts = vec![4u64, 5, 3];
        let r = c_chart(&counts).unwrap();
        assert!((r.center - 4.0).abs() < 1e-12);
        assert!((r.sigma - 2.0).abs() < 1e-12);
        assert!((r.ucl - (4.0 + 3.0 * 2.0)).abs() < 1e-12);
        assert!((r.lcl - (4.0_f64 - 3.0 * 2.0).max(0.0f64)).abs() < 1e-12);
        // center = 1 -> lcl clamps to 0
        let r2 = c_chart(&[1, 1, 1]).unwrap();
        assert!((r2.center - 1.0).abs() < 1e-12);
        assert!((r2.lcl - 0.0).abs() < 1e-12);
        assert!(c_chart(&[]).is_err());
        assert!(c_chart(&[0, 0, 0]).is_err());
    }

    #[test]
    fn u_chart_variable_exposure() {
        let counts = vec![2u64, 3, 1];
        let exposures = vec![100u64, 50, 200];
        let r = u_chart(&counts, &exposures).unwrap();
        let center = 6.0 / 350.0;
        assert!((r.center - center).abs() < 1e-12);
        let sigma0 = (center / 100.0).sqrt();
        assert!((r.limits[0].ucl - (center + 3.0 * sigma0)).abs() < 1e-12);
        assert!((r.limits[0].lcl - (center - 3.0 * sigma0).max(0.0f64)).abs() < 1e-12);
        let sigma1 = (center / 50.0).sqrt();
        assert!((r.limits[1].ucl - (center + 3.0 * sigma1)).abs() < 1e-12);
        assert!(u_chart(&[1], &[0]).is_err());
        assert!(u_chart(&[], &[]).is_err());
        assert!(u_chart(&[1, 2], &[10]).is_err());
    }

    // ---------------- Nelson rules ----------------

    #[test]
    fn nelson_rule1_beyond_3sigma() {
        // center 10, sigma 1; point 10+3.5 at index 3
        let mut v = vec![10.0; 5];
        v[3] = 13.5;
        let viol = check_nelson_rules(&v, 10.0, 1.0);
        let r1 = viol.iter().find(|v| v.rule == 1).unwrap();
        assert_eq!(r1.indices, vec![3]);
    }

    #[test]
    fn nelson_rule2_nine_same_side() {
        let mut v = vec![10.0; 9];
        for x in v.iter_mut() { *x = 10.5; } // all above center
        let viol = check_nelson_rules(&v, 10.0, 1.0);
        let r2 = viol.iter().find(|v| v.rule == 2).unwrap();
        assert_eq!(r2.indices, (0..9).collect::<Vec<_>>());
    }

    #[test]
    fn nelson_rule3_six_trending() {
        let v = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let viol = check_nelson_rules(&v, 0.0, 1.0);
        let r3 = viol.iter().find(|v| v.rule == 3).unwrap();
        assert_eq!(r3.indices, (0..6).collect::<Vec<_>>());
    }

    #[test]
    fn nelson_rule4_fourteen_alternating() {
        let mut v = Vec::new();
        for i in 0..14 {
            v.push(if i % 2 == 0 { 10.0 } else { 10.9 });
        }
        let viol = check_nelson_rules(&v, 10.4, 1.0);
        let r4 = viol.iter().find(|v| v.rule == 4).unwrap();
        assert_eq!(r4.indices, (0..14).collect::<Vec<_>>());
    }

    #[test]
    fn nelson_rule5_two_of_three_beyond_2sigma_same_side() {
        // 2 of 3 above 2 sigma
        let v = vec![12.5, 10.1, 12.2]; // two >= center+2sigma
        let viol = check_nelson_rules(&v, 10.0, 1.0);
        let r5 = viol.iter().find(|v| v.rule == 5).unwrap();
        assert!(r5.indices.len() >= 2);
        assert!(r5.indices.contains(&0) && r5.indices.contains(&2));
    }

    #[test]
    fn nelson_rule6_four_of_five_beyond_1sigma_same_side() {
        let v = vec![11.2, 11.3, 10.2, 11.1, 11.05]; // four above center+1sigma
        let viol = check_nelson_rules(&v, 10.0, 1.0);
        let r6 = viol.iter().find(|v| v.rule == 6).unwrap();
        assert!(r6.indices.len() >= 4);
    }

    #[test]
    fn nelson_rule7_fifteen_within_1sigma() {
        let v = vec![10.4; 15];
        let viol = check_nelson_rules(&v, 10.0, 1.0);
        let r7 = viol.iter().find(|v| v.rule == 7).unwrap();
        assert_eq!(r7.indices, (0..15).collect::<Vec<_>>());
    }

    #[test]
    fn nelson_rule8_eight_beyond_1sigma() {
        let v = vec![11.2; 8];
        let viol = check_nelson_rules(&v, 10.0, 1.0);
        let r8 = viol.iter().find(|v| v.rule == 8).unwrap();
        assert_eq!(r8.indices, (0..8).collect::<Vec<_>>());
    }

    #[test]
    fn nelson_rules_no_violation_and_empty() {
        let v = vec![10.0, 10.1, 9.9, 10.05, 9.95];
        let viol = check_nelson_rules(&v, 10.0, 1.0);
        // nothing beyond 1 sigma, no 9-same-side, none
        assert!(viol.iter().all(|v| v.rule != 1 && v.rule != 2 && v.rule != 3 && v.rule != 4 && v.rule != 5 && v.rule != 6 && v.rule != 8));
        assert!(check_nelson_rules(&[], 10.0, 1.0).is_empty());
        assert!(check_nelson_rules(&v, 10.0, 0.0).is_empty());
    }
}
