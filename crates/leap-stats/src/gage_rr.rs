//! ANOVA Measurement System Analysis — Gage R&R (GPL-3.0-or-later).
//!
//! Implements AIAG MSA 4th ed. variance-component Gage R&R:
//!
//! - `crossed_gage_rr`: balanced Part x Operator x Replicate three-way
//!   crossed two-way ANOVA (Part x Operator interaction). When the
//!   Part x Operator interaction is not significant (p > alpha_pool,
//!   default 0.25) the interaction is pooled into repeatability. Negative
//!   variance components are clamped to 0 (AIAG MSA 4th ed.).
//! - `nested_gage_rr`: Parts nested within Operators (destructive
//!   testing). No interaction is estimated.
//!
//! Numerical conventions:
//! - All means/sums of squares use two-pass centered computation.
//! - Fisher-Snedecor F p-values are right-tail survival functions via
//!   statrs `FisherSnedecor`.
//! - Zero residual MS with zero numerator MS yields F = 0 and p = 1
//!   (no evidence of variation); zero residual MS with nonzero numerator
//!   yields F = +inf and p = 0.
//!
//! AIAG MSA 4th ed. variance components (crossed, not pooled):
//! - sigma2_Part     = max(0, (MS_Part - MS_Interaction - MS_Residual) / (b*n))
//! - sigma2_Operator = max(0, (MS_Operator - MS_Interaction - MS_Residual) / (a*n))
//! - sigma2_Interaction = max(0, (MS_Interaction - MS_Residual) / n)
//! - sigma2_EV (Repeatability) = MS_Residual
//! - sigma2_AV (Reproducibility) = sigma2_Operator + sigma2_Interaction
//! - sigma2_GRR = sigma2_EV + sigma2_AV
//! - sigma2_TV (Total Variation) = sigma2_GRR + sigma2_Part
//!
//! When pooled (interaction p > alpha_pool):
//! - sigma2_EV = (MS_Residual*df_Residual + MS_Interaction*df_Interaction) /
//!   (df_Residual + df_Interaction)
//! - sigma2_Operator = max(0, (MS_Operator - sigma2_EV) / (a*n))
//! - sigma2_AV = sigma2_Operator
//! - sigma2_Part = max(0, (MS_Part - sigma2_EV) / (b*n))
//! - The interaction row still reports sigma2_Interaction = max(0,
//!   (MS_Interaction - MS_Residual) / n) but is NOT included in sigma2_GRR.
//!
//! Nested (Parts nested within Operators):
//! - sigma2_EV = MS_Residual
//! - sigma2_Part = max(0, (MS_PartOp - MS_Residual) / n)
//! - sigma2_Operator = max(0, (MS_Operator - MS_Residual
//!   - n * sigma2_Part) / (a*n))
//! - sigma2_AV = sigma2_Operator; sigma2_GRR = sigma2_EV + sigma2_AV
//! - sigma2_TV = sigma2_GRR + sigma2_Part
//!
//! Metrics per row (AIAG MSA 4th ed.):
//! - StudyVar = 6 * sigma
//! - %Contribution  = sigma2_row / sigma2_TV * 100
//! - %StudyVar      = sigma_row / (6 * sigma_Part) * 100
//! - %Tolerance     = 6 * sigma_row / (USL - LSL) * 100 (optional)
//! - ndc = floor(1.41 * sigma_Part / sigma_GRR)
//!
//! Edge cases:
//! - Constant data (zero total variance) yields F = 0, p = 1 for every
//!   source; all variance components clamp to 0.
//! - If sigma_GRR == 0 then ndc is +inf (infinitely many distinct categories).
//! - Input must be rectangular: all cells have the same replicate count,
//!   all operators have the same number of parts (nested) etc.

use leap_core::LeapError;
use statrs::distribution::{ContinuousCDF, FisherSnedecor};

/// Which variance source a summary row refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarianceSource {
    /// Repeatability (EV).
    Repeatability,
    /// Reproducibility (AV).
    Reproducibility,
    /// Operator main effect variance component.
    Operator,
    /// Part x Operator interaction variance component (crossed only).
    Interaction,
    /// Total Gage R&R (EV + AV).
    TotalGageRr,
    /// Part-to-Part (PV).
    PartToPart,
    /// Total Variation (TV = GRR + PV).
    TotalVariation,
}

impl VarianceSource {
    /// Stable, human-readable label.
    pub fn label(&self) -> &'static str {
        match self {
            VarianceSource::Repeatability => "Repeatability (EV)",
            VarianceSource::Reproducibility => "Reproducibility (AV)",
            VarianceSource::Operator => "Operator",
            VarianceSource::Interaction => "Operator*Part Interaction",
            VarianceSource::TotalGageRr => "Total Gage R&R",
            VarianceSource::PartToPart => "Part-to-Part (PV)",
            VarianceSource::TotalVariation => "Total Variation (TV)",
        }
    }
}

/// One row of the variance table.
#[derive(Debug, Clone, PartialEq)]
pub struct GageRrVarianceRow {
    /// Which source this row refers to.
    pub source: VarianceSource,
    /// Variance component (sigma^2), clamped to 0.
    pub variance: f64,
    /// Standard deviation (sigma).
    pub sd: f64,
    /// Study variation: 6 * sigma.
    pub study_var: f64,
    /// %Contribution to variation: variance / sigma2_TV * 100.
    pub pct_contribution: f64,
    /// %StudyVar: sigma / (6 * sigma_Part) * 100.
    pub pct_study_var: f64,
    /// %Tolerance: 6 * sigma / (USL - LSL) * 100; `None` if no tolerance.
    pub pct_tolerance: Option<f64>,
}

/// An ANOVA table entry for one source of variation.
#[derive(Debug, Clone, PartialEq)]
pub struct GageRrAnovaRow {
    /// Row label (e.g. "Part", "Operator", "Part*Operator", "Residual").
    pub source: &'static str,
    /// Degrees of freedom.
    pub df: i64,
    /// Sum of squares.
    pub ss: f64,
    /// Mean square.
    pub ms: f64,
    /// F statistic; `None` for Residual.
    pub f: Option<f64>,
    /// Right-tail p-value; `None` for Residual.
    pub p_value: Option<f64>,
}

/// Options for Gage R&R computations.
#[derive(Debug, Clone, PartialEq)]
pub struct GageRrOptions {
    /// Alpha threshold for pooling the Part x Operator interaction into
    /// repeatability. Interaction with p > alpha_pool is pooled.
    /// Default 0.25 (AIAG MSA 4th ed.).
    pub alpha_pool: f64,
    /// Optional tolerance (USL, LSL); enables the %Tolerance column.
    pub tolerance: Option<(f64, f64)>,
}

impl Default for GageRrOptions {
    fn default() -> Self {
        Self {
            alpha_pool: 0.25,
            tolerance: None,
        }
    }
}

/// Full result of a Gage R&R analysis.
#[derive(Debug, Clone, PartialEq)]
pub struct GageRrResult {
    /// True for crossed (Part x Operator), false for nested.
    pub crossed: bool,
    /// Number of parts.
    pub n_parts: usize,
    /// Number of operators.
    pub n_operators: usize,
    /// Number of replicates per cell.
    pub n_replicates: usize,
    /// ANOVA table rows.
    pub anova: Vec<GageRrAnovaRow>,
    /// Whether the Part x Operator interaction was pooled into repeatability.
    pub pooled_interaction: bool,
    /// p-value of the Part x Operator interaction test (crossed only).
    pub interaction_p_value: Option<f64>,
    /// Variance table rows (EV, AV, Operator, Interaction, GRR, PV, TV).
    pub rows: Vec<GageRrVarianceRow>,
    /// sigma_GRR.
    pub sigma_grr: f64,
    /// sigma_Part (PV).
    pub sigma_part: f64,
    /// sigma_Total Variation.
    pub sigma_tv: f64,
    /// ndc = floor(1.41 * sigma_Part / sigma_GRR). `f64::INFINITY` if GRR = 0.
    pub ndc: f64,
}

/// Build the variance rows from the component variances.
fn build_rows(
    crossed: bool,
    sigma2_ev: f64,
    sigma2_av: f64,
    sigma2_operator: f64,
    sigma2_interaction: Option<f64>,
    sigma2_part: f64,
    tolerance: Option<(f64, f64)>,
) -> (Vec<GageRrVarianceRow>, f64, f64, f64) {
    let sigma2_grr = sigma2_ev + sigma2_av;
    let sigma2_tv = sigma2_grr + sigma2_part;
    let sigma_grr = sigma2_grr.max(0.0).sqrt();
    let sigma_part = sigma2_part.max(0.0).sqrt();
    let sigma_tv = sigma2_tv.max(0.0).sqrt();

    let sigma_study = 6.0 * sigma_part;
    let tol_width = tolerance.map(|(usl, lsl)| usl - lsl);

    let mut rows: Vec<GageRrVarianceRow> = Vec::new();

    let mut push = |source: VarianceSource, variance: f64| {
        let variance = variance.max(0.0);
        let sd = variance.sqrt();
        let study_var = 6.0 * sd;
        let pct_contribution = if sigma2_tv > 0.0 {
            100.0 * variance / sigma2_tv
        } else {
            0.0
        };
        let pct_study_var = if sigma_study > 0.0 {
            100.0 * sd / sigma_study
        } else {
            0.0
        };
        let pct_tolerance = tol_width.filter(|w| *w > 0.0).map(|w| 100.0 * study_var / w);
        rows.push(GageRrVarianceRow {
            source,
            variance,
            sd,
            study_var,
            pct_contribution,
            pct_study_var,
            pct_tolerance,
        });
    };

    push(VarianceSource::Repeatability, sigma2_ev);
    push(VarianceSource::Reproducibility, sigma2_av);
    push(VarianceSource::Operator, sigma2_operator);
    if crossed && let Some(sigma2_i) = sigma2_interaction {
        push(VarianceSource::Interaction, sigma2_i);
    }
    push(VarianceSource::TotalGageRr, sigma2_grr);
    push(VarianceSource::PartToPart, sigma2_part);
    push(VarianceSource::TotalVariation, sigma2_tv);

    (rows, sigma_grr, sigma_part, sigma_tv)
}

/// f-test helper: returns (F, p); F = 0/p = 1 for zero ms_with and zero ms_between,
/// F = +inf/p = 0 for zero ms_with and positive ms_between.
fn f_test(ms_num: f64, df_num: i64, ms_den: f64, df_den: i64) -> (f64, f64) {
    if df_num <= 0 || df_den <= 0 {
        return (f64::NAN, f64::NAN);
    }
    if ms_den == 0.0 {
        if ms_num == 0.0 {
            return (0.0, 1.0);
        }
        return (f64::INFINITY, 0.0);
    }
    let f = ms_num / ms_den;
    let dist = FisherSnedecor::new(df_num as f64, df_den as f64)
        .expect("degrees of freedom are positive");
    let p = dist.sf(f);
    (f, p)
}

/// Validate a rectangular cell of replicates.
fn validate_cells(cells: &[&[f64]], what: &str) -> Result<(), LeapError> {
    for (i, c) in cells.iter().enumerate() {
        if c.is_empty() {
            return Err(LeapError::InvalidInput(format!("{what} cell {i} has no replicates")));
        }
        if let Some(v) = c.iter().find(|v| !v.is_finite()) {
            return Err(LeapError::InvalidInput(format!(
                "{what} cell {i} contains non-finite value {v}"
            )));
        }
    }
    Ok(())
}

/// Crossed Part x Operator x Replicate Gage R&R (balanced).
///
/// `parts`: outer index = part, middle index = operator, innermost index = replicate.
/// Must be rectangular (all parts x operators have the same replicate count).
///
/// Errors:
/// - `LeapError::InvalidInput` if < 2 parts, < 2 operators, < 2 replicates,
///   non-rectangular input, or non-finite values.
/// - `LeapError::InsufficientData` if the replicates are constant per cell
///   (df_residual == 0).
pub fn crossed_gage_rr(
    parts: &[Vec<Vec<f64>>],
    options: &GageRrOptions,
) -> Result<GageRrResult, LeapError> {
    if parts.len() < 2 {
        return Err(LeapError::InvalidInput(format!(
            "crossed Gage R&R requires at least 2 parts, got {}",
            parts.len()
        )));
    }
    let a = parts.len();
    let b = parts[0].len();
    if b < 2 {
        return Err(LeapError::InvalidInput(format!(
            "crossed Gage R&R requires at least 2 operators, got {b}"
        )));
    }
    let n = parts[0][0].len();
    if n < 2 {
        return Err(LeapError::InvalidInput(format!(
            "crossed Gage R&R requires at least 2 replicates per cell, got {n}"
        )));
    }
    // Validate rectangular shape.
    for (i, p) in parts.iter().enumerate() {
        if p.len() != b {
            return Err(LeapError::InvalidInput(format!(
                "part {i} has {} operators, expected {b}",
                p.len()
            )));
        }
        for (j, cell) in p.iter().enumerate() {
            if cell.len() != n {
                return Err(LeapError::InvalidInput(format!(
                    "part {i} operator {j} has {} replicates, expected {n}",
                    cell.len()
                )));
            }
        }
        let cells: Vec<&[f64]> = p.iter().map(|c| c.as_slice()).collect();
        validate_cells(&cells, &format!("part {i}"))?;
    }
    if let Some((usl, lsl)) = options.tolerance
        && (!(usl.is_finite() && lsl.is_finite()) || usl <= lsl)
    {
        return Err(LeapError::InvalidInput(format!(
            "tolerance (USL, LSL) must satisfy USL > LSL and be finite, got ({usl}, {lsl})"
        )));
    }
    if !(options.alpha_pool > 0.0 && options.alpha_pool < 1.0) {
        return Err(LeapError::InvalidInput(format!(
            "alpha_pool must be in (0, 1), got {}",
            options.alpha_pool
        )));
    }

    let an = a as f64 * n as f64;
    let bn = b as f64 * n as f64;
    let nn = n as f64;

    // Grand mean.
    let mut grand_sum = 0.0;
    let mut grand_sq_sum = 0.0;
    for p in parts.iter() {
        for cell in p.iter() {
            for &v in cell.iter() {
                grand_sum += v;
            }
        }
    }
    let grand_mean = grand_sum / (a * b * n) as f64;
    for p in parts.iter() {
        for cell in p.iter() {
            for &v in cell.iter() {
                grand_sq_sum += (v - grand_mean).powi(2);
            }
        }
    }

    // Cell means.
    let mut cell_mean = vec![vec![0.0; b]; a];
    for (i, p) in parts.iter().enumerate() {
        for (j, cell) in p.iter().enumerate() {
            let m: f64 = cell.iter().sum::<f64>() / nn;
            cell_mean[i][j] = m;
        }
    }
    // Part means (over all operators and replicates).
    let mut part_mean = vec![0.0; a];
    for (i, p) in parts.iter().enumerate() {
        let mut s = 0.0;
        for cell in p.iter() {
            s += cell.iter().sum::<f64>();
        }
        part_mean[i] = s / bn;
    }
    // Operator means (over all parts and replicates).
    let mut op_mean = vec![0.0; b];
    for j in 0..b {
        let mut s = 0.0;
        for p in parts.iter() {
            s += p[j].iter().sum::<f64>();
        }
        op_mean[j] = s / an;
    }

    // Sum of squares.
    let mut ss_part = 0.0;
    for (i, &m) in part_mean.iter().enumerate() {
        ss_part += b as f64 * n as f64 * (m - grand_mean).powi(2);
        let _ = i;
    }
    let mut ss_operator = 0.0;
    for &m in &op_mean {
        ss_operator += an * (m - grand_mean).powi(2);
    }
    let mut ss_interaction = 0.0;
    for (i, p) in parts.iter().enumerate() {
        for (j, _cell) in p.iter().enumerate() {
            let m = cell_mean[i][j];
            ss_interaction += n as f64
                * (m - part_mean[i] - op_mean[j] + grand_mean).powi(2);
        }
    }
    let mut ss_residual = 0.0;
    for (i, p) in parts.iter().enumerate() {
        for (j, cell) in p.iter().enumerate() {
            for &v in cell.iter() {
                ss_residual += (v - cell_mean[i][j]).powi(2);
            }
        }
    }
    let total_ss = grand_sq_sum;

    let df_part = a as i64 - 1;
    let df_operator = b as i64 - 1;
    let df_interaction = (a as i64 - 1) * (b as i64 - 1);
    let df_residual = (a * b * (n - 1)) as i64;
    if df_residual <= 0 {
        return Err(LeapError::InsufficientData(format!(
            "no residual degrees of freedom (n_replicates={n})"
        )));
    }

    let ms_part = ss_part / df_part as f64;
    let ms_operator = ss_operator / df_operator as f64;
    let ms_interaction = ss_interaction / df_interaction as f64;
    let ms_residual = ss_residual / df_residual as f64;

    let (f_part, p_part) = f_test(ms_part, df_part, ms_residual, df_residual);
    let (f_operator, p_operator) = f_test(ms_operator, df_operator, ms_residual, df_residual);
    let (f_interaction, p_interaction) = f_test(ms_interaction, df_interaction, ms_residual, df_residual);

    // Moment estimators (then clamped).
    let raw_part_var = (ms_part - ms_interaction - ms_residual) / bn;
    let raw_op_var = (ms_operator - ms_interaction - ms_residual) / an;
    let raw_interaction_var = (ms_interaction - ms_residual) / nn;

    let pooled = p_interaction > options.alpha_pool;

    // Variance components.
    let (sigma2_ev, sigma2_operator, sigma2_interaction, sigma2_part, sigma2_av) = if pooled {
        let sigma2_ev = (ms_residual * df_residual as f64
            + ms_interaction * df_interaction as f64)
            / (df_residual + df_interaction) as f64;
        let sigma2_operator = ((ms_operator - sigma2_ev) / an).max(0.0);
        let sigma2_part = ((ms_part - sigma2_ev) / bn).max(0.0);
        let sigma2_interaction = raw_interaction_var.max(0.0);
        (sigma2_ev, sigma2_operator, Some(sigma2_interaction), sigma2_part, sigma2_operator)
    } else {
        let sigma2_operator = raw_op_var.max(0.0);
        let sigma2_interaction = raw_interaction_var.max(0.0);
        let sigma2_av = sigma2_operator + sigma2_interaction;
        let sigma2_part = raw_part_var.max(0.0);
        (
            ms_residual,
            sigma2_operator,
            Some(sigma2_interaction),
            sigma2_part,
            sigma2_av,
        )
    };

    let (rows, sigma_grr, sigma_part, sigma_tv) = build_rows(
        true,
        sigma2_ev,
        sigma2_av,
        sigma2_operator,
        sigma2_interaction,
        sigma2_part,
        options.tolerance,
    );

    let ndc = if sigma_grr > 0.0 {
        (1.41 * sigma_part / sigma_grr).floor()
    } else {
        f64::INFINITY
    };

    let anova = vec![
        GageRrAnovaRow {
            source: "Part",
            df: df_part,
            ss: ss_part,
            ms: ms_part,
            f: Some(f_part),
            p_value: Some(p_part),
        },
        GageRrAnovaRow {
            source: "Operator",
            df: df_operator,
            ss: ss_operator,
            ms: ms_operator,
            f: Some(f_operator),
            p_value: Some(p_operator),
        },
        GageRrAnovaRow {
            source: "Part*Operator",
            df: df_interaction,
            ss: ss_interaction,
            ms: ms_interaction,
            f: Some(f_interaction),
            p_value: Some(p_interaction),
        },
        GageRrAnovaRow {
            source: "Residual",
            df: df_residual,
            ss: ss_residual,
            ms: ms_residual,
            f: None,
            p_value: None,
        },
    ];

    let _ = total_ss; // total variance is captured by components

    Ok(GageRrResult {
        crossed: true,
        n_parts: a,
        n_operators: b,
        n_replicates: n,
        anova,
        pooled_interaction: pooled,
        interaction_p_value: Some(p_interaction),
        rows,
        sigma_grr,
        sigma_part,
        sigma_tv,
        ndc,
    })
}

/// Nested Parts-within-Operators Gage R&R (destructive testing).
///
/// `parts_per_operator`: outer index = operator, middle index = part within that
/// operator, innermost index = replicate. Must be rectangular (each operator
/// has the same number of parts and replicates per cell).
pub fn nested_gage_rr(
    parts_per_operator: &[Vec<Vec<f64>>],
    options: &GageRrOptions,
) -> Result<GageRrResult, LeapError> {
    if parts_per_operator.len() < 2 {
        return Err(LeapError::InvalidInput(format!(
            "nested Gage R&R requires at least 2 operators, got {}",
            parts_per_operator.len()
        )));
    }
    let b = parts_per_operator.len();
    let a = parts_per_operator[0].len();
    if a < 2 {
        return Err(LeapError::InvalidInput(format!(
            "nested Gage R&R requires at least 2 parts per operator, got {a}"
        )));
    }
    let n = parts_per_operator[0][0].len();
    if n < 2 {
        return Err(LeapError::InvalidInput(format!(
            "nested Gage R&R requires at least 2 replicates per cell, got {n}"
        )));
    }
    let an = a as f64 * n as f64;
    let mut total = 0.0;
    for (i, op) in parts_per_operator.iter().enumerate() {
        if op.len() != a {
            return Err(LeapError::InvalidInput(format!(
                "operator {i} has {} parts, expected {a}",
                op.len()
            )));
        }
        for (j, cell) in op.iter().enumerate() {
            if cell.len() != n {
                return Err(LeapError::InvalidInput(format!(
                    "operator {i} part {j} has {} replicates, expected {n}",
                    cell.len()
                )));
            }
        }
        let cells: Vec<&[f64]> = op.iter().map(|c| c.as_slice()).collect();
        validate_cells(&cells, &format!("operator {i}"))?;
        total += op.iter().flatten().sum::<f64>();
    }
    let grand_mean = total / (b * a * n) as f64;

    // Operator means.
    let mut op_mean = vec![0.0; b];
    for (i, op) in parts_per_operator.iter().enumerate() {
        let s: f64 = op.iter().flatten().sum();
        op_mean[i] = s / an;
    }
    // Cell means.
    let mut cell_mean = vec![vec![0.0; a]; b];
    for (i, op) in parts_per_operator.iter().enumerate() {
        for (j, cell) in op.iter().enumerate() {
            cell_mean[i][j] = cell.iter().sum::<f64>() / n as f64;
        }
    }

    let mut ss_operator = 0.0;
    for &m in &op_mean {
        ss_operator += an * (m - grand_mean).powi(2);
    }
    let mut ss_part_op = 0.0;
    for (i, op_mean_i) in op_mean.iter().enumerate() {
        for &m in &cell_mean[i] {
            ss_part_op += n as f64 * (m - op_mean_i).powi(2);
        }
    }
    let mut ss_residual = 0.0;
    for (i, op) in parts_per_operator.iter().enumerate() {
        for (j, cell) in op.iter().enumerate() {
            for &v in cell.iter() {
                ss_residual += (v - cell_mean[i][j]).powi(2);
            }
        }
    }

    let df_operator = b as i64 - 1;
    let df_part_op = (b * (a - 1)) as i64;
    let df_residual = (b * a * (n - 1)) as i64;
    if df_residual <= 0 {
        return Err(LeapError::InsufficientData(format!(
            "no residual degrees of freedom (n_replicates={n})"
        )));
    }

    let ms_operator = ss_operator / df_operator as f64;
    let ms_part_op = ss_part_op / df_part_op as f64;
    let ms_residual = ss_residual / df_residual as f64;

    let (f_operator, p_operator) = f_test(ms_operator, df_operator, ms_residual, df_residual);
    let (f_part_op, p_part_op) = f_test(ms_part_op, df_part_op, ms_residual, df_residual);

    let sigma2_ev = ms_residual;
    let sigma2_part = ((ms_part_op - ms_residual) / n as f64).max(0.0);
    let sigma2_operator = ((ms_operator - ms_residual - n as f64 * sigma2_part) / an).max(0.0);
    let sigma2_av = sigma2_operator;

    let (rows, sigma_grr, sigma_part, sigma_tv) = build_rows(
        false,
        sigma2_ev,
        sigma2_av,
        sigma2_operator,
        None,
        sigma2_part,
        options.tolerance,
    );

    let ndc = if sigma_grr > 0.0 {
        (1.41 * sigma_part / sigma_grr).floor()
    } else {
        f64::INFINITY
    };

    let anova = vec![
        GageRrAnovaRow {
            source: "Operator",
            df: df_operator,
            ss: ss_operator,
            ms: ms_operator,
            f: Some(f_operator),
            p_value: Some(p_operator),
        },
        GageRrAnovaRow {
            source: "Part(Operator)",
            df: df_part_op,
            ss: ss_part_op,
            ms: ms_part_op,
            f: Some(f_part_op),
            p_value: Some(p_part_op),
        },
        GageRrAnovaRow {
            source: "Residual",
            df: df_residual,
            ss: ss_residual,
            ms: ms_residual,
            f: None,
            p_value: None,
        },
    ];

    if let Some((usl, lsl)) = options.tolerance
        && (!(usl.is_finite() && lsl.is_finite()) || usl <= lsl)
    {
        return Err(LeapError::InvalidInput(format!(
            "tolerance (USL, LSL) must satisfy USL > LSL and be finite, got ({usl}, {lsl})"
        )));
    }
    if !(options.alpha_pool > 0.0 && options.alpha_pool < 1.0) {
        return Err(LeapError::InvalidInput(format!(
            "alpha_pool must be in (0, 1), got {}",
            options.alpha_pool
        )));
    }

    Ok(GageRrResult {
        crossed: false,
        n_parts: a * b,
        n_operators: b,
        n_replicates: n,
        anova,
        pooled_interaction: false,
        interaction_p_value: None,
        rows,
        sigma_grr,
        sigma_part,
        sigma_tv,
        ndc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> GageRrOptions {
        GageRrOptions::default()
    }

    #[test]
    fn crossed_basic_structure() {
        // 2 parts x 2 operators x 3 replicates, balanced.
        let data = vec![
            vec![vec![1.0, 1.1, 0.9], vec![2.0, 2.1, 1.9]],
            vec![vec![3.0, 3.1, 2.9], vec![4.0, 3.9, 4.1]],
        ];
        let res = crossed_gage_rr(&data, &opts()).unwrap();
        assert!(res.crossed);
        assert_eq!(res.n_parts, 2);
        assert_eq!(res.n_operators, 2);
        assert_eq!(res.n_replicates, 3);
        // ANOVA df sums: part df 1, op df 1, interaction df 1, residual df 4.
        let df_total: i64 = res.anova.iter().map(|r| r.df).sum();
        assert_eq!(df_total, 2 * 2 * 3 - 1);
        // Rows present.
        let sources: Vec<_> = res.rows.iter().map(|r| r.source).collect();
        assert!(sources.contains(&VarianceSource::Repeatability));
        assert!(sources.contains(&VarianceSource::Reproducibility));
        assert!(sources.contains(&VarianceSource::Operator));
        assert!(sources.contains(&VarianceSource::Interaction));
        assert!(sources.contains(&VarianceSource::TotalGageRr));
        assert!(sources.contains(&VarianceSource::PartToPart));
        assert!(sources.contains(&VarianceSource::TotalVariation));
        assert_eq!(sources.len(), 7);
        // Consistency: TV = GRR + PV; GRR = EV + AV.
        let find = |s: VarianceSource| res.rows.iter().find(|r| r.source == s).unwrap().variance;
        let (ev, av, op, i, grr, pv, tv) = (
            find(VarianceSource::Repeatability),
            find(VarianceSource::Reproducibility),
            find(VarianceSource::Operator),
            find(VarianceSource::Interaction),
            find(VarianceSource::TotalGageRr),
            find(VarianceSource::PartToPart),
            find(VarianceSource::TotalVariation),
        );
        assert!((grr - (ev + av)).abs() < 1e-12);
        assert!((tv - (grr + pv)).abs() < 1e-12);
        // Nonnegative.
        for v in [ev, av, op, i, grr, pv, tv] {
            assert!(v >= 0.0);
        }
        // sigma consistency.
        assert!((res.sigma_grr - res.rows.iter().find(|r| r.source == VarianceSource::TotalGageRr).unwrap().sd).abs() < 1e-12);
        assert!((res.sigma_part - pv.sqrt()).abs() < 1e-12);
        assert!((res.sigma_tv - tv.sqrt()).abs() < 1e-12);
        // %Contribution sums: EV + AV + PV = TV.
        let pct_sum = res.rows.iter()
            .filter(|r| matches!(r.source, VarianceSource::Repeatability | VarianceSource::Reproducibility | VarianceSource::PartToPart))
            .map(|r| r.pct_contribution)
            .sum::<f64>();
        assert!((pct_sum - 100.0).abs() < 1e-6);
        // ndc formula.
        let expected_ndc = if res.sigma_grr > 0.0 { (1.41 * res.sigma_part / res.sigma_grr).floor() } else { f64::INFINITY };
        assert!((res.ndc - expected_ndc).abs() < 1e-12);
    }

    #[test]
    fn crossed_interaction_pooled() {
        // No interaction (operator offset identical across parts): pool.
        let data = vec![
            vec![vec![1.00, 1.01, 0.99], vec![1.02, 1.01, 1.03]],
            vec![vec![1.04, 1.05, 1.03], vec![1.06, 1.07, 1.05]],
        ];
        let res = crossed_gage_rr(&data, &opts()).unwrap();
        assert!(res.pooled_interaction);
        // Pooled EV is a df-weighted average of residual and interaction MS.
        let ev = res.rows.iter().find(|r| r.source == VarianceSource::Repeatability).unwrap().variance;
        let ms_r = res.anova.iter().find(|r| r.source == "Residual").unwrap().ms;
        let ms_i = res.anova.iter().find(|r| r.source == "Part*Operator").unwrap().ms;
        let df_r = res.anova.iter().find(|r| r.source == "Residual").unwrap().df;
        let df_i = res.anova.iter().find(|r| r.source == "Part*Operator").unwrap().df;
        let expected = (ms_r as f64 * df_r as f64 + ms_i as f64 * df_i as f64) / (df_r + df_i) as f64;
        assert!((ev - expected).abs() < 1e-12);
    }

    #[test]
    fn crossed_interaction_not_pooled_when_significant() {
        // Large structured interaction: part 1 operator 2 much higher.
        let data = vec![
            vec![vec![1.0, 1.0, 1.0], vec![1.5, 1.5, 1.5]],
            vec![vec![1.0, 1.0, 1.0], vec![3.0, 3.0, 3.0]],
        ];
        let res = crossed_gage_rr(&data, &opts()).unwrap();
        // Strong interaction: should not pool.
        assert!(!res.pooled_interaction);
        assert!(res.interaction_p_value.unwrap() <= 0.25);
        // Interaction variance component > 0.
        let i = res.rows.iter().find(|r| r.source == VarianceSource::Interaction).unwrap().variance;
        assert!(i > 0.0);
    }

    #[test]
    fn crossed_clamped_negatives() {
        // All replicates identical within each cell: residual MS = 0 but interaction large.
        // Part means: part 0: op1 1.0, op2 1.5; part 1: op1 1.0, op2 1.5.
        let data = vec![
            vec![vec![1.0, 1.0, 1.0], vec![1.5, 1.5, 1.5]],
            vec![vec![1.0, 1.0, 1.0], vec![1.5, 1.5, 1.5]],
        ];
        let res = crossed_gage_rr(&data, &opts()).unwrap();
        // sigma2_EV = 0 (residual); sigma2_part = 0, sigma2_operator likely 0;
        // all components >= 0.
        for r in &res.rows {
            assert!(r.variance >= 0.0);
        }
    }

    #[test]
    fn nested_basic_structure() {
        let data = vec![
            // operator 0: two parts x 3 replicates
            vec![vec![1.0, 1.05, 0.95], vec![2.0, 2.1, 1.9]],
            // operator 1
            vec![vec![3.0, 3.1, 2.9], vec![4.0, 3.95, 4.05]],
        ];
        let res = nested_gage_rr(&data, &opts()).unwrap();
        assert!(!res.crossed);
        assert_eq!(res.n_operators, 2);
        assert_eq!(res.n_replicates, 3);
        // ANOVA df: operator df 1, part(op) df 2, residual df 4 => 7 = 2*2*3 - 1.
        let df_total: i64 = res.anova.iter().map(|r| r.df).sum();
        assert_eq!(df_total, 2 * 2 * 3 - 1);
        let sources: Vec<_> = res.rows.iter().map(|r| r.source).collect();
        assert!(sources.contains(&VarianceSource::Repeatability));
        assert!(sources.contains(&VarianceSource::Reproducibility));
        assert!(sources.contains(&VarianceSource::TotalGageRr));
        assert!(sources.contains(&VarianceSource::PartToPart));
        assert!(sources.contains(&VarianceSource::TotalVariation));
        assert!(!sources.contains(&VarianceSource::Interaction));
        let find = |s: VarianceSource| res.rows.iter().find(|r| r.source == s).unwrap().variance;
        let ev = find(VarianceSource::Repeatability);
        let av = find(VarianceSource::Reproducibility);
        let grr = find(VarianceSource::TotalGageRr);
        let pv = find(VarianceSource::PartToPart);
        let tv = find(VarianceSource::TotalVariation);
        assert!((grr - (ev + av)).abs() < 1e-12);
        assert!((tv - (grr + pv)).abs() < 1e-12);
        assert!(av >= 0.0 && pv >= 0.0);
        assert!(res.sigma_tv >= res.sigma_grr);
    }

    #[test]
    fn tolerance_and_study_var() {
        let data = vec![
            vec![vec![1.0, 1.0, 1.0], vec![1.2, 1.2, 1.2]],
            vec![vec![5.0, 5.0, 5.0], vec![5.2, 5.2, 5.2]],
        ];
        let mut o = opts();
        o.tolerance = Some((5.0, 0.0));
        let res = crossed_gage_rr(&data, &o).unwrap();
        for r in &res.rows {
            let tol = r.pct_tolerance.unwrap();
            let expected = 100.0 * r.study_var / 5.0;
            assert!((tol - expected).abs() < 1e-9);
        }
        // %StudyVar for any row = sd / (6*sigma_part) * 100.
        for r in &res.rows {
            let expected = 100.0 * r.sd / (6.0 * res.sigma_part);
            assert!((r.pct_study_var - expected).abs() < 1e-9, "row {:?}", r.source);
        }
        // PV row is 100/6% of study variation by definition.
        let pv = res.rows.iter().find(|r| r.source == VarianceSource::PartToPart).unwrap();
        assert!((pv.pct_study_var - 100.0 / 6.0).abs() < 1e-9);
    }

    #[test]
    fn ndc_infinite_when_grr_zero() {
        // Fully constant cells: zero GRR.
        let data = vec![
            vec![vec![1.0, 1.0, 1.0], vec![1.0, 1.0, 1.0]],
            vec![vec![1.0, 1.0, 1.0], vec![1.0, 1.0, 1.0]],
        ];
        let res = crossed_gage_rr(&data, &opts()).unwrap();
        assert!(res.sigma_grr == 0.0);
        assert!(res.ndc.is_infinite());
    }

    #[test]
    fn invalid_inputs() {
        // Too few parts.
        let one = vec![vec![vec![1.0, 1.1], vec![2.0, 2.1]]];
        assert!(crossed_gage_rr(&one, &opts()).is_err());
        // Non-rectangular.
        let bad = vec![
            vec![vec![1.0, 1.1], vec![2.0]],
            vec![vec![3.0, 3.1], vec![4.0, 4.1]],
        ];
        assert!(crossed_gage_rr(&bad, &opts()).is_err());
        // Non-finite.
        let nan = vec![
            vec![vec![1.0, f64::NAN], vec![2.0, 2.1]],
            vec![vec![3.0, 3.1], vec![4.0, 4.1]],
        ];
        assert!(crossed_gage_rr(&nan, &opts()).is_err());
        // Tolerance inverted.
        let mut o = opts();
        o.tolerance = Some((1.0, 2.0));
        let good = vec![
            vec![vec![1.0, 1.1], vec![2.0, 2.1]],
            vec![vec![3.0, 3.1], vec![4.0, 4.1]],
        ];
        assert!(crossed_gage_rr(&good, &o).is_err());
    }
}
