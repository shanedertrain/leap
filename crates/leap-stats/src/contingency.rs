//! LEAP G4 Alpha module: 2D contingency analysis (GPL-3.0-or-later).
//!
//! Supports observed/expected counts, proportions, Pearson chi-square,
//! likelihood-ratio G^2, Cramer's V, exact two-sided Fisher's exact test for
//! 2x2 tables (hypergeometric sum in log-space), and 2x2 odds ratio with
//! Woolf confidence interval (Haldane-Anscombe correction for zero cells).

use statrs::distribution::{ChiSquared, ContinuousCDF};
use statrs::function::gamma::ln_gamma;

/// Errors returned by contingency table construction and analysis.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ContingencyError {
    /// Table must have at least one row and one column.
    #[error("table must have at least one row and one column")]
    EmptyTable,
    /// All rows must have the same number of columns.
    #[error("ragged table: row 0 has {0} columns but row {1} has {2}")]
    RaggedTable(usize, usize, usize),
    /// Cells must be finite and non-negative.
    #[error("invalid cell at row {row}, col {col}: {value}")]
    InvalidCell { row: usize, col: usize, value: f64 },
    /// All counts must be zero.
    #[error("table has zero total count")]
    ZeroTotal,
    /// Table must be 2x2 for this operation.
    #[error("operation requires a 2x2 table, got {rows}x{cols}")]
    Not2x2 { rows: usize, cols: usize },
    /// Invalid degrees of freedom (e.g. table with a single row or column).
    #[error("degrees of freedom must be positive, got (rows-1)*(cols-1) = {0}")]
    NoDegreesOfFreedom(f64),
    /// Confidence level must be in (0, 1).
    #[error("confidence level must be in (0, 1), got {0}")]
    InvalidConfidenceLevel(f64),
}

/// A rectangular contingency table of observed counts.
#[derive(Debug, Clone, PartialEq)]
pub struct ContingencyTable {
    counts: Vec<Vec<f64>>,
}

/// Pearson chi-square result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChiSquaredResult {
    pub statistic: f64,
    pub df: f64,
    pub p_value: f64,
}

/// Likelihood-ratio G^2 result (same df convention as Pearson).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LikelihoodRatioResult {
    pub statistic: f64,
    pub df: f64,
    pub p_value: f64,
}

/// Result of a 2x2 exact Fisher test.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FisherExactResult {
    /// Two-sided p-value: sum of hypergeometric probabilities of all tables
    /// with probability <= that of the observed table.
    pub p_value: f64,
}

/// Odds ratio result with Woolf confidence interval.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OddsRatioResult {
    /// Odds ratio (Haldane-Anscombe corrected when a cell is zero).
    pub odds_ratio: f64,
    /// Standard error of the log-odds ratio.
    pub log_odds_se: f64,
    /// Woolf confidence interval (lower, upper) at the given confidence level.
    pub confidence_interval: (f64, f64),
    /// Whether the Haldane-Anscombe +0.5 correction was applied.
    pub haldane_anscombe_applied: bool,
}

fn ln_choose(n: f64, k: f64) -> f64 {
    if k < 0.0 || k > n {
        return f64::NEG_INFINITY;
    }
    ln_gamma(n + 1.0) - ln_gamma(k + 1.0) - ln_gamma(n - k + 1.0)
}

fn expected_counts(counts: &[Vec<f64>]) -> Vec<Vec<f64>> {
    let rows = counts.len();
    let cols = counts[0].len();
    let row_totals: Vec<f64> = counts.iter().map(|r| r.iter().sum()).collect();
    let col_totals: Vec<f64> = (0..cols)
        .map(|j| counts.iter().map(|r| r[j]).sum())
        .collect();
    let grand: f64 = row_totals.iter().sum();
    let mut exp = vec![vec![0.0; cols]; rows];
    if grand <= 0.0 {
        return exp;
    }
    for i in 0..rows {
        for j in 0..cols {
            exp[i][j] = row_totals[i] * col_totals[j] / grand;
        }
    }
    exp
}

fn chi_p_value(statistic: f64, df: f64) -> Result<f64, ContingencyError> {
    if df <= 0.0 {
        return Err(ContingencyError::NoDegreesOfFreedom(df));
    }
    let dist = ChiSquared::new(df)
        .map_err(|_| ContingencyError::NoDegreesOfFreedom(df))?;
    let p = 1.0 - dist.cdf(statistic);
    Ok(p.clamp(0.0, 1.0))
}

impl ContingencyTable {
    /// Builds a table. Cells must be finite and non-negative.
    pub fn new(counts: Vec<Vec<f64>>) -> Result<Self, ContingencyError> {
        if counts.is_empty() || counts[0].is_empty() {
            return Err(ContingencyError::EmptyTable);
        }
        let cols = counts[0].len();
        for (i, row) in counts.iter().enumerate() {
            if row.len() != cols {
                return Err(ContingencyError::RaggedTable(cols, i, row.len()));
            }
            for (j, &v) in row.iter().enumerate() {
                if !v.is_finite() || v < 0.0 {
                    return Err(ContingencyError::InvalidCell { row: i, col: j, value: v });
                }
            }
        }
        Ok(Self { counts })
    }

    pub fn rows(&self) -> usize {
        self.counts.len()
    }

    pub fn cols(&self) -> usize {
        self.counts[0].len()
    }

    pub fn counts(&self) -> &[Vec<f64>] {
        &self.counts
    }

    pub fn row_totals(&self) -> Vec<f64> {
        self.counts.iter().map(|r| r.iter().sum()).collect()
    }

    pub fn col_totals(&self) -> Vec<f64> {
        let cols = self.cols();
        (0..cols)
            .map(|j| self.counts.iter().map(|r| r[j]).sum())
            .collect()
    }

    pub fn grand_total(&self) -> f64 {
        self.row_totals().iter().sum()
    }

    /// Expected counts under independence (row_total * col_total / grand_total).
    pub fn expected(&self) -> Result<Vec<Vec<f64>>, ContingencyError> {
        if self.grand_total() <= 0.0 {
            return Err(ContingencyError::ZeroTotal);
        }
        Ok(expected_counts(&self.counts))
    }

    /// Cell proportions (fraction of the grand total).
    pub fn proportions(&self) -> Result<Vec<Vec<f64>>, ContingencyError> {
        let grand = self.grand_total();
        if grand <= 0.0 {
            return Err(ContingencyError::ZeroTotal);
        }
        Ok(self
            .counts
            .iter()
            .map(|r| r.iter().map(|&v| v / grand).collect())
            .collect())
    }

    /// Row proportions (row total / grand total).
    pub fn row_proportions(&self) -> Result<Vec<f64>, ContingencyError> {
        let grand = self.grand_total();
        if grand <= 0.0 {
            return Err(ContingencyError::ZeroTotal);
        }
        Ok(self.row_totals().iter().map(|&t| t / grand).collect())
    }

    /// Column proportions (col total / grand total).
    pub fn col_proportions(&self) -> Result<Vec<f64>, ContingencyError> {
        let grand = self.grand_total();
        if grand <= 0.0 {
            return Err(ContingencyError::ZeroTotal);
        }
        Ok(self.col_totals().iter().map(|&t| t / grand).collect())
    }

    fn degrees_of_freedom(&self) -> f64 {
        (self.rows() - 1) as f64 * (self.cols() - 1) as f64
    }

    /// Pearson chi-square statistic, df = (r-1)(c-1), and p-value.
    pub fn chi_square(&self) -> Result<ChiSquaredResult, ContingencyError> {
        let df = self.degrees_of_freedom();
        if df <= 0.0 {
            return Err(ContingencyError::NoDegreesOfFreedom(df));
        }
        let grand = self.grand_total();
        if grand <= 0.0 {
            return Err(ContingencyError::ZeroTotal);
        }
        let expected = expected_counts(&self.counts);
        let mut statistic = 0.0;
        for i in 0..self.rows() {
            for j in 0..self.cols() {
                let e = expected[i][j];
                if e > 0.0 {
                    let o = self.counts[i][j];
                    statistic += (o - e) * (o - e) / e;
                }
            }
        }
        let p_value = chi_p_value(statistic, df)?;
        Ok(ChiSquaredResult { statistic, df, p_value })
    }

    /// Likelihood-ratio G^2 statistic, same df convention, and p-value.
    pub fn likelihood_ratio(&self) -> Result<LikelihoodRatioResult, ContingencyError> {
        let df = self.degrees_of_freedom();
        if df <= 0.0 {
            return Err(ContingencyError::NoDegreesOfFreedom(df));
        }
        let grand = self.grand_total();
        if grand <= 0.0 {
            return Err(ContingencyError::ZeroTotal);
        }
        let expected = expected_counts(&self.counts);
        let mut statistic = 0.0;
        for i in 0..self.rows() {
            for j in 0..self.cols() {
                let o = self.counts[i][j];
                let e = expected[i][j];
                if o > 0.0 && e > 0.0 {
                    statistic += 2.0 * o * (o / e).ln();
                }
            }
        }
        let p_value = chi_p_value(statistic, df)?;
        Ok(LikelihoodRatioResult { statistic, df, p_value })
    }

    /// Cramer's V = sqrt(chi^2 / (n * (min(r, c) - 1))).
    pub fn cramer_v(&self) -> Result<f64, ContingencyError> {
        let chi = self.chi_square()?;
        let n = self.grand_total();
        let min_dim = self.rows().min(self.cols());
        if min_dim < 2 {
            return Err(ContingencyError::NoDegreesOfFreedom(0.0));
        }
        let denom = n * (min_dim - 1) as f64;
        if denom <= 0.0 {
            return Err(ContingencyError::ZeroTotal);
        }
        Ok((chi.statistic / denom).max(0.0).sqrt())
    }

    /// Exact two-sided Fisher's exact test for 2x2 tables.
    ///
    /// Uses the hypergeometric distribution over cell counts consistent with
    /// the margins; probabilities are computed in log-space. The two-sided
    /// p-value is the sum of probabilities of all tables with probability
    /// <= the observed table's probability.
    pub fn fisher_exact(&self) -> Result<FisherExactResult, ContingencyError> {
        if self.rows() != 2 || self.cols() != 2 {
            return Err(ContingencyError::Not2x2 {
                rows: self.rows(),
                cols: self.cols(),
            });
        }
        let a = self.counts[0][0];
        let b = self.counts[0][1];
        let c = self.counts[1][0];
        let d = self.counts[1][1];
        let total = a + b + c + d;
        if total <= 0.0 {
            return Err(ContingencyError::ZeroTotal);
        }
        let row1 = a + b;
        let row2 = c + d;
        let col1 = a + c;

        // Valid x (top-left count) range given fixed margins.
        let x_min = (col1 - row2).max(0.0).ceil();
        let x_max = row1.min(col1).floor();
        if x_min > x_max {
            return Err(ContingencyError::ZeroTotal);
        }

        let log_prob = |x: f64| -> f64 {
            ln_choose(row1, x) + ln_choose(row2, col1 - x) - ln_choose(total, col1)
        };

        let log_obs = log_prob(a);
        if !log_obs.is_finite() {
            return Err(ContingencyError::ZeroTotal);
        }

        // Log-sum-exp over cells with probability <= observed.
        let mut max_lp = f64::NEG_INFINITY;
        let mut sum = 0.0;
        let mut x = x_min;
        while x <= x_max {
            let lp = log_prob(x);
            if lp.is_finite() && lp <= log_obs {
                // Track max for stable sum.
                if lp > max_lp {
                    sum = sum * (max_lp - lp).exp() + 1.0;
                    max_lp = lp;
                } else {
                    sum += (lp - max_lp).exp();
                }
            }
            x += 1.0;
        }
        let p = if sum <= 0.0 { 0.0 } else { sum * max_lp.exp() };
        Ok(FisherExactResult { p_value: p.clamp(0.0, 1.0) })
    }

    /// 2x2 odds ratio with Woolf CI. When any cell is zero, the
    /// Haldane-Anscombe correction (+0.5 per cell) is applied.
    pub fn odds_ratio(
        &self,
        confidence: f64,
    ) -> Result<OddsRatioResult, ContingencyError> {
        if self.rows() != 2 || self.cols() != 2 {
            return Err(ContingencyError::Not2x2 {
                rows: self.rows(),
                cols: self.cols(),
            });
        }
        if !(0.0 < confidence && confidence < 1.0) || !confidence.is_finite() {
            return Err(ContingencyError::InvalidConfidenceLevel(confidence));
        }
        let (mut a, mut b, mut c, mut d) = (
            self.counts[0][0],
            self.counts[0][1],
            self.counts[1][0],
            self.counts[1][1],
        );
        let zero_cell = a == 0.0 || b == 0.0 || c == 0.0 || d == 0.0;
        if zero_cell {
            a += 0.5;
            b += 0.5;
            c += 0.5;
            d += 0.5;
        }
        let or: f64 = (a * d) / (b * c);
        let log_or = (a * d / (b * c)).ln();
        let se = (1.0 / a + 1.0 / b + 1.0 / c + 1.0 / d).sqrt();
        // Woolf interval: use standard normal quantile via inverse CDF approximation.
        let z = norm_quantile(0.5 + confidence / 2.0);
        let ci = (
            (log_or - z * se).exp(),
            (log_or + z * se).exp(),
        );
        Ok(OddsRatioResult {
            odds_ratio: or,
            log_odds_se: se,
            confidence_interval: ci,
            haldane_anscombe_applied: zero_cell,
        })
    }
}

/// Standard normal quantile via statrs (inverse CDF of the standard normal).
fn norm_quantile(p: f64) -> f64 {
    use statrs::distribution::Normal;
    Normal::new(0.0, 1.0).unwrap().inverse_cdf(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_validation_and_totals() {
        let t = ContingencyTable::new(vec![vec![1.0, 2.0], vec![3.0, 4.0]]).unwrap();
        assert_eq!(t.row_totals(), vec![3.0, 7.0]);
        assert_eq!(t.col_totals(), vec![4.0, 6.0]);
        assert_eq!(t.grand_total(), 10.0);
        assert!(ContingencyTable::new(vec![]).is_err());
        assert!(ContingencyTable::new(vec![vec![1.0], vec![1.0, 2.0]]).is_err());
        assert!(ContingencyTable::new(vec![vec![f64::NAN]]).is_err());
        assert!(ContingencyTable::new(vec![vec![-1.0]]).is_err());
    }

    #[test]
    fn expected_and_proportions() {
        let t = ContingencyTable::new(vec![vec![1.0, 2.0], vec![3.0, 4.0]]).unwrap();
        let e = t.expected().unwrap();
        assert!((e[0][0] - 3.0 * 4.0 / 10.0).abs() < 1e-12);
        assert!((e[1][1] - 7.0 * 6.0 / 10.0).abs() < 1e-12);
        let p = t.proportions().unwrap();
        assert!((p[0][0] - 0.1).abs() < 1e-12);
        assert!((t.row_proportions().unwrap()[1] - 0.7).abs() < 1e-12);
        assert!((t.col_proportions().unwrap()[0] - 0.4).abs() < 1e-12);
        let zero = ContingencyTable::new(vec![vec![0.0, 0.0], vec![0.0, 0.0]]).unwrap();
        assert!(zero.expected().is_err());
        assert!(zero.row_proportions().is_err());
    }

    #[test]
    fn chi_square_and_g2_against_reference() {
        // Reference: table [[13,7],[19,22]], n=61.
        let t = ContingencyTable::new(vec![vec![13.0, 7.0], vec![19.0, 22.0]]).unwrap();
        let chi = t.chi_square().unwrap();
        assert!((chi.statistic - 1.87651).abs() < 1e-4, "{}", chi.statistic);
        assert_eq!(chi.df, 1.0);
        assert!(chi.p_value > 0.15 && chi.p_value < 0.19);

        let g2 = t.likelihood_ratio().unwrap();
        assert!((g2.statistic - 1.90013).abs() < 1e-4, "{}", g2.statistic);
        assert_eq!(g2.df, 1.0);
        assert!(g2.p_value > 0.15 && g2.p_value < 0.20);

        let v = t.cramer_v().unwrap();
        assert!((v - (1.87651f64 / 61.0f64).sqrt()).abs() < 1e-4, "{v}");
    }

    #[test]
    fn fisher_exact_matches_reference() {
        // Same reference table; exact two-sided p ~ 0.1871 (hypergeometric
        // sum over tables with probability <= observed).
        let t = ContingencyTable::new(vec![vec![13.0, 7.0], vec![19.0, 22.0]]).unwrap();
        let r = t.fisher_exact().unwrap();
        assert!((r.p_value - 0.1871005).abs() < 5e-4, "{}", r.p_value);
    }

    #[test]
    fn fisher_exact_handles_zero_cell_and_perfect_association() {
        // Perfect association: all mass in one corner-diagonal.
        let t = ContingencyTable::new(vec![vec![4.0, 0.0], vec![0.0, 4.0]]).unwrap();
        let r = t.fisher_exact().unwrap();
        // Tables x=0 and x=4 both have probability 1/70; two-sided p = 2/70.
        assert!((r.p_value - 2.0 / 70.0).abs() < 1e-6, "{}", r.p_value);
    }

    #[test]
    fn fisher_exact_requires_2x2() {
        let t = ContingencyTable::new(vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0, 6.0]]).unwrap();
        assert!(matches!(t.fisher_exact(), Err(ContingencyError::Not2x2 { .. })));
    }

    #[test]
    fn odds_ratio_reference_and_ci() {
        let t = ContingencyTable::new(vec![vec![13.0, 7.0], vec![19.0, 22.0]]).unwrap();
        let r = t.odds_ratio(0.95).unwrap();
        let or = 13.0 * 22.0 / (7.0 * 19.0);
        assert!(!r.haldane_anscombe_applied);
        assert!((r.odds_ratio - or).abs() < 1e-12);
        let se = (1.0f64 / 13.0 + 1.0 / 7.0 + 1.0 / 19.0 + 1.0 / 22.0).sqrt();
        assert!((r.log_odds_se - se).abs() < 1e-12);
        let log_or = or.ln();
        let z = 1.959963984540054;
        let (lo, hi) = r.confidence_interval;
        assert!((lo - (log_or - z * se).exp()).abs() < 1e-3, "{lo}");
        assert!((hi - (log_or + z * se).exp()).abs() < 1e-3, "{hi}");
    }

    #[test]
    fn odds_ratio_haldane_anscombe_for_zero_cells() {
        let t = ContingencyTable::new(vec![vec![0.0, 5.0], vec![2.0, 10.0]]).unwrap();
        let r = t.odds_ratio(0.95).unwrap();
        assert!(r.haldane_anscombe_applied);
        let (a, b, c, d) = (0.5, 5.5, 2.5, 10.5);
        let or = a * d / (b * c);
        assert!((r.odds_ratio - or).abs() < 1e-12);
        let se = (1.0 / a + 1.0 / b + 1.0 / c + 1.0 / d).sqrt();
        assert!((r.log_odds_se - se).abs() < 1e-12);
        assert!(r.confidence_interval.0 < r.odds_ratio);
        assert!(r.confidence_interval.1 > r.odds_ratio);
    }

    #[test]
    fn invalid_confidence_level_rejected() {
        let t = ContingencyTable::new(vec![vec![1.0, 2.0], vec![3.0, 4.0]]).unwrap();
        assert!(t.odds_ratio(0.0).is_err());
        assert!(t.odds_ratio(1.0).is_err());
    }

    #[test]
    fn chi_square_requires_2d_and_df() {
        let t = ContingencyTable::new(vec![vec![1.0, 2.0]]).unwrap();
        assert!(matches!(t.chi_square(), Err(ContingencyError::NoDegreesOfFreedom(_))));
    }
}
