//! Numerically stable univariate descriptives and deterministic histogram binning.
//!
//! Conventions (preregistered, see ADR-0004):
//! - Mean and sample variance via Welford/Chan online algorithm (stable for
//!   large-offset, low-variance series). Sample SD = sqrt(sample variance),
//!   degrees of freedom n - 1.
//! - Quantiles use the type-7 linear-interpolation rule (numpy default):
//!   position = (n - 1) * p, linear interpolation between bracketing order
//!   statistics. Q1 = p 0.25, Q3 = p 0.75, median = p 0.5, IQR = Q3 - Q1.
//! - Sample variance is None when fewer than 2 non-null observations.
//! - Lag-1 autocorrelation is computed over consecutive non-null observations
//!   in original row order: numerator = sum over adjacent pairs (x_i, x_{i+1})
//!   with both non-null of (x_i - mean) * (x_{i+1} - mean); denominator = sum of
//!   (x_j - mean)^2 over all non-null observations. None when fewer than 2
//!   non-null observations.
//! - Null cells are excluded from every statistic but counted as missing;
//!   non-null count = total - missing.
//! - Histogram binning is deterministic: bins are equally spaced over
//!   [min, max] from non-null values. Lower edge inclusive, upper edge
//!   exclusive, except the final bin which is upper-inclusive (so max lands
//!   in the last bin). RowId membership within a bin preserves input order.
//!
//! Bin-count rules:
//! - Freedman-Diaconis: h = 2 * IQR * n^(-1/3); bin count = ceil(range / h),
//!   clamped to [1, ...]. If IQR is 0 or h is non-finite/non-positive, fall
//!   back to Sturges.
//! - Sturges: k = ceil(log2(n)) + 1.
//! - Fixed(k): k bins. k is clamped to >= 1.
//! - Constant columns (range == 0): exactly one bin [min, min] containing
//!   all non-null points.

use leap_core::RowId;

/// One observation: a stable logical row id and an optional numeric value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeriesPoint {
    pub row_id: RowId,
    pub value: Option<f64>,
}

impl SeriesPoint {
    pub fn new(row_id: RowId, value: Option<f64>) -> Self {
        Self { row_id, value }
    }

    pub fn value(row_id: RowId, value: f64) -> Self {
        Self { row_id, value: Some(value) }
    }

    pub fn missing(row_id: RowId) -> Self {
        Self { row_id, value: None }
    }
}

/// Numerically stable univariate descriptives over one numeric column.
#[derive(Debug, Clone, PartialEq)]
pub struct UnivariateDescriptives {
    pub n_non_null: usize,
    pub n_missing: usize,
    pub mean: Option<f64>,
    /// Sample variance (ddof = 1). None if < 2 non-null observations.
    pub variance: Option<f64>,
    /// Sample standard deviation. None if < 2 non-null observations.
    pub sd: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub median: Option<f64>,
    pub q1: Option<f64>,
    pub q3: Option<f64>,
    pub iqr: Option<f64>,
    /// Lag-1 autocorrelation. None if < 2 non-null observations.
    pub lag1: Option<f64>,
}

/// Type-7 quantile interpolation on a sorted slice.
fn quantile_sorted(sorted: &[f64], p: f64) -> f64 {
    let n = sorted.len();
    debug_assert!(n >= 1);
    if n == 1 {
        return sorted[0];
    }
    let pos = (n - 1) as f64 * p;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        let frac = pos - lo as f64;
        sorted[lo] + frac * (sorted[hi] - sorted[lo])
    }
}

/// Compute univariate descriptives. NaN values in the input are treated as
/// missing (Leap never stores NaN in a Float cell; defensive here).
pub fn descriptives(points: &[SeriesPoint]) -> UnivariateDescriptives {
    let mut values: Vec<f64> = Vec::new();
    for p in points {
        match p.value {
            Some(v) if v.is_finite() => values.push(v),
            _ => {} // explicit null or non-finite cell: excluded from all stats
        }
    }
    let n = values.len();
    let total = points.len();
    let n_non_null = n;

    if n == 0 {
        return UnivariateDescriptives {
            n_non_null: 0,
            n_missing: total,
            mean: None,
            variance: None,
            sd: None,
            min: None,
            max: None,
            median: None,
            q1: None,
            q3: None,
            iqr: None,
            lag1: None,
        };
    }

    // Welford/Chan online algorithm: stable mean and M2 for large-offset
    // low-variance series.
    let mut mean = 0.0f64;
    let mut m2 = 0.0f64;
    for (i, &x) in values.iter().enumerate() {
        let i = i as f64 + 1.0;
        let d = x - mean;
        mean += d / i;
        m2 += d * (x - mean);
    }

    let variance = if n >= 2 { Some(m2 / (n - 1) as f64) } else { None };
    let sd = variance.map(|v| v.sqrt());

    let min = values.iter().cloned().fold(f64::INFINITY, f64::min);
    let max = values.iter().cloned().fold(f64::NEG_INFINITY, f64::max);

    let mut sorted = values.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

    let median = quantile_sorted(&sorted, 0.5);
    let q1 = quantile_sorted(&sorted, 0.25);
    let q3 = quantile_sorted(&sorted, 0.75);
    let iqr = Some(q3 - q1);

    // Two-pass lag-1 autocorrelation around the computed mean. Missing cells
    // break adjacency: a lag-1 pair requires both cells non-null.
    let denom: f64 = values.iter().map(|&x| {
        let d = x - mean;
        d * d
    }).sum();
    let mut num = 0.0f64;
    let mut prev: Option<f64> = None;
    for p in points {
        match p.value {
            Some(v) if v.is_finite() => {
                if let Some(pv) = prev {
                    num += (pv - mean) * (v - mean);
                }
                prev = Some(v);
            }
            _ => prev = None, // missing breaks adjacency
        }
    }
    let lag1 = if n >= 2 && denom > 0.0 { Some(num / denom) } else { None };

    UnivariateDescriptives {
        n_non_null,
        n_missing: total - n_non_null,
        mean: Some(mean),
        variance,
        sd,
        min: Some(min),
        max: Some(max),
        median: Some(median),
        q1: Some(q1),
        q3: Some(q3),
        iqr,
        lag1,
    }
}

/// Histogram bin-count rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinRule {
    /// Freedman-Diaconis: h = 2 * IQR * n^(-1/3); count = ceil(range / h).
    FreedmanDiaconis,
    /// Sturges: k = ceil(log2(n)) + 1.
    Sturges,
    /// Fixed number of bins k (clamped to >= 1).
    Fixed(usize),
}

/// One histogram bin with exact row-id membership (input order).
#[derive(Debug, Clone, PartialEq)]
pub struct HistogramBin {
    pub index: usize,
    pub lower: f64,
    pub upper: f64,
    pub count: usize,
    pub row_ids: Vec<RowId>,
}

/// Deterministic histogram result.
#[derive(Debug, Clone, PartialEq)]
pub struct Histogram {
    pub bins: Vec<HistogramBin>,
    pub rule: BinRule,
    pub n_non_null: usize,
    pub bin_width: f64,
}

impl Histogram {
    /// Total number of non-null rows assigned to bins.
    pub fn total_counted(&self) -> usize {
        self.bins.iter().map(|b| b.count).sum()
    }
}

/// Compute a deterministic histogram over non-null values.
pub fn histogram(points: &[SeriesPoint], rule: BinRule) -> Histogram {
    let values: Vec<(RowId, f64)> = points
        .iter()
        .filter_map(|p| match p.value {
            Some(v) if v.is_finite() => Some((p.row_id, v)),
            _ => None,
        })
        .collect();

    let n = values.len();
    if n == 0 {
        return Histogram { bins: Vec::new(), rule, n_non_null: 0, bin_width: 0.0 };
    }

    let min = values.iter().map(|&(_, v)| v).fold(f64::INFINITY, f64::min);
    let max = values.iter().map(|&(_, v)| v).fold(f64::NEG_INFINITY, f64::max);
    let range = max - min;

    let mut sorted_vals: Vec<f64> = values.iter().map(|&(_, v)| v).collect();
    sorted_vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let q1 = quantile_sorted(&sorted_vals, 0.25);
    let q3 = quantile_sorted(&sorted_vals, 0.75);
    let iqr = q3 - q1;

    // Exact per-bin RowId conservation requires every non-null point to land
    // in exactly one bin.
    let k: usize = if range == 0.0 {
        1
    } else {
        let k_count = match rule {
            BinRule::FreedmanDiaconis => {
                let h = 2.0 * iqr * (n as f64).powf(-1.0 / 3.0);
                if h.is_finite() && h > 0.0 {
                    ((range / h).ceil() as usize).max(1)
                } else {
                    // IQR == 0 or degenerate: fall back to Sturges.
                    sturges_count(n)
                }
            }
            BinRule::Sturges => sturges_count(n),
            BinRule::Fixed(k) => k.max(1),
        };
        k_count
    };

    let bin_width = if range == 0.0 {
        // Degenerate: single bin of zero width at [min, min].
        0.0
    } else {
        range / k as f64
    };

    let mut bins: Vec<HistogramBin> = (0..k)
        .map(|i| HistogramBin {
            index: i,
            lower: min + i as f64 * bin_width,
            upper: min + (i + 1) as f64 * bin_width,
            count: 0,
            row_ids: Vec::new(),
        })
        .collect();

    for (row_id, v) in &values {
        let idx = if range == 0.0 {
            0usize
        } else if *v >= max {
            k - 1 // max always lands in the final bin (upper-inclusive)
        } else {
            let rel = (v - min) / bin_width;
            let idx = rel.floor() as usize;
            idx.min(k - 1)
        };
        bins[idx].count += 1;
        bins[idx].row_ids.push(*row_id);
    }

    Histogram { bins, rule, n_non_null: n, bin_width }
}

fn sturges_count(n: usize) -> usize {
    if n < 2 {
        return 1;
    }
    ((n as f64).log2().ceil() as usize) + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(vals: &[Option<f64>]) -> Vec<SeriesPoint> {
        vals.iter()
            .enumerate()
            .map(|(i, v)| SeriesPoint::new(RowId(i as u64 + 1), *v))
            .collect()
    }

    // --- Basic descriptives ---

    #[test]
    fn basic_descriptives_known_values() {
        let pts = series(&[Some(2.0), Some(4.0), Some(4.0), Some(4.0), Some(5.0), Some(5.0), Some(7.0), Some(9.0)]);
        let d = descriptives(&pts);
        assert_eq!(d.n_non_null, 8);
        assert_eq!(d.n_missing, 0);
        assert!((d.mean.unwrap() - 5.0).abs() < 1e-12);
        // sample variance of this set = 4.5714285714...
        let var_expected = 32.0 / 7.0; // sum of squared deviations = 32
        assert!((d.variance.unwrap() - var_expected).abs() < 1e-12);
        assert!((d.sd.unwrap() - var_expected.sqrt()).abs() < 1e-12);
        assert_eq!(d.min, Some(2.0));
        assert_eq!(d.max, Some(9.0));
        assert!((d.median.unwrap() - 4.5).abs() < 1e-12);
        // type-7 quantiles on sorted [2,4,4,4,5,5,7,9]
        // pos Q1 = 7*0.25 = 1.75 -> 4 + 0.75*(4-4) = 4
        assert!((d.q1.unwrap() - 4.0).abs() < 1e-12);
        // pos Q3 = 7*0.75 = 5.25 -> 5 + 0.25*(7-5) = 5.5
        assert!((d.q3.unwrap() - 5.5).abs() < 1e-12);
        assert!((d.iqr.unwrap() - 1.5).abs() < 1e-12);
    }

    #[test]
    fn large_offset_low_variance_series() {
        // NumAcc4-like: huge offset (~2e6), tiny variance (0.1).
        // Standard deviation must be ~0.1, not catastrophically wrong.
        let base = 2_000_000.0f64;
        let mut pts = Vec::new();
        for i in 0..500usize {
            // deterministic pseudo-variation in [-1, 1]
            let v = base + 0.1 * ((i as f64 * 0.7).sin() + 0.1 * (i as f64 * 0.13).cos());
            pts.push(SeriesPoint::value(RowId(i as u64), v));
        }
        let d = descriptives(&pts);
        let expected_sd = {
            let mean = pts.iter().map(|p| p.value.unwrap()).sum::<f64>() / pts.len() as f64;
            let m2 = pts.iter().map(|p| {
                let v = p.value.unwrap();
                (v - mean) * (v - mean)
            }).sum::<f64>();
            (m2 / (pts.len() - 1) as f64).sqrt()
        };
        assert!((d.mean.unwrap() - base).abs() < 1.0);
        assert!((d.sd.unwrap() - expected_sd).abs() < 1e-8, "sd {} vs {}", d.sd.unwrap(), expected_sd);
        assert!((d.variance.unwrap() - expected_sd * expected_sd).abs() < 1e-6);
    }

    #[test]
    fn all_null_column() {
        let pts = series(&[None, None, None, None]);
        let d = descriptives(&pts);
        assert_eq!(d.n_non_null, 0);
        assert_eq!(d.n_missing, 4);
        assert_eq!(d.mean, None);
        assert_eq!(d.variance, None);
        assert_eq!(d.sd, None);
        assert_eq!(d.min, None);
        assert_eq!(d.max, None);
        assert_eq!(d.median, None);
        assert_eq!(d.q1, None);
        assert_eq!(d.q3, None);
        assert_eq!(d.iqr, None);
        assert_eq!(d.lag1, None);
    }

    #[test]
    fn constant_column() {
        let pts = series(&[Some(7.0), Some(7.0), Some(7.0), Some(7.0)]);
        let d = descriptives(&pts);
        assert!((d.mean.unwrap() - 7.0).abs() < 1e-12);
        assert!((d.variance.unwrap()).abs() < 1e-12);
        assert!((d.sd.unwrap()).abs() < 1e-12);
        assert_eq!(d.min, Some(7.0));
        assert_eq!(d.max, Some(7.0));
        assert_eq!(d.median, Some(7.0));
        assert_eq!(d.q1, Some(7.0));
        assert_eq!(d.q3, Some(7.0));
        assert_eq!(d.iqr, Some(0.0));
        // No variance -> no lag-1 (denominator 0)
        assert_eq!(d.lag1, None);
    }

    #[test]
    fn single_observation() {
        let pts = series(&[Some(3.5)]);
        let d = descriptives(&pts);
        assert_eq!(d.n_non_null, 1);
        assert_eq!(d.mean, Some(3.5));
        assert_eq!(d.sd, None);
        assert_eq!(d.variance, None);
        assert_eq!(d.median, Some(3.5));
        assert_eq!(d.q1, Some(3.5));
        assert_eq!(d.q3, Some(3.5));
        assert_eq!(d.lag1, None);
    }

    #[test]
    fn missing_exclusion_and_counts() {
        let pts = series(&[Some(1.0), None, Some(3.0), Some(5.0), None, Some(7.0)]);
        let d = descriptives(&pts);
        assert_eq!(d.n_non_null, 4);
        assert_eq!(d.n_missing, 2);
        assert!((d.mean.unwrap() - 4.0).abs() < 1e-12);
    }

    #[test]
    fn lag1_known_series() {
        // Alternating +1/-1 around zero mean: lag1 = -3/4.
        let pts = series(&[Some(1.0), Some(-1.0), Some(1.0), Some(-1.0)]);
        let d = descriptives(&pts);
        assert!((d.lag1.unwrap() + 0.75).abs() < 1e-12);
        // Constant series: no variance -> None
        let pts = series(&[Some(2.0), Some(2.0), Some(2.0)]);
        let d = descriptives(&pts);
        assert_eq!(d.lag1, None);
    }

    #[test]
    fn nan_treated_as_missing() {
        let pts = series(&[Some(1.0), Some(f64::NAN), Some(2.0)]);
        let d = descriptives(&pts);
        assert_eq!(d.n_non_null, 2);
        assert_eq!(d.n_missing, 1);
    }

    // --- Histogram ---

    #[test]
    fn histogram_fixed_bins_rowid_conservation() {
        let pts = series(&[
            Some(1.0), Some(2.5), Some(3.0), Some(4.5), Some(5.0), Some(5.5),
        ]);
        let h = histogram(&pts, BinRule::Fixed(2));
        assert_eq!(h.bins.len(), 2);
        assert_eq!(h.total_counted(), 6);
        let mut all_ids: Vec<RowId> = h.bins.iter().flat_map(|b| b.row_ids.iter().copied()).collect();
        all_ids.sort();
        let expected: Vec<RowId> = pts.iter().map(|p| p.row_id).collect();
        let mut expected = expected;
        expected.sort();
        assert_eq!(all_ids, expected);
        // every bin's row id count matches its count
        for b in &h.bins {
            assert_eq!(b.count, b.row_ids.len());
        }
        // bins are ordered and non-overlapping
        assert!(h.bins[0].upper <= h.bins[1].lower + 1e-12);
    }

    #[test]
    fn histogram_max_in_last_bin() {
        let pts = series(&[Some(0.0), Some(1.0), Some(2.0), Some(3.0)]);
        let h = histogram(&pts, BinRule::Fixed(2));
        // 3.0 must land in the final bin
        let last = h.bins.last().unwrap();
        assert!(last.row_ids.contains(&RowId(4)));
    }

    #[test]
    fn histogram_constant_column_single_bin() {
        let pts = series(&[Some(5.0), Some(5.0), Some(5.0)]);
        let h = histogram(&pts, BinRule::FreedmanDiaconis);
        assert_eq!(h.bins.len(), 1);
        assert_eq!(h.bins[0].count, 3);
        assert_eq!(h.bins[0].row_ids.len(), 3);
    }

    #[test]
    fn histogram_freedman_diaconis_power_law_like() {
        // 100 roughly exponential-ish points; Freedman-Diaconis must yield >= 1 bin.
        let mut pts = Vec::new();
        for i in 0..100usize {
            let v = 10.0_f64 + 100.0 * (i as f64 / 100.0).powi(3);
            pts.push(SeriesPoint::value(RowId(i as u64), v));
        }
        let h = histogram(&pts, BinRule::FreedmanDiaconis);
        assert!(!h.bins.is_empty());
        assert_eq!(h.total_counted(), 100);
        for b in &h.bins {
            assert_eq!(b.count, b.row_ids.len());
        }
    }

    #[test]
    fn histogram_sturges_known_count() {
        // n = 100 -> ceil(log2(100)) + 1 = 7 + 1 = 8
        let mut pts = Vec::new();
        for i in 0..100usize {
            pts.push(SeriesPoint::value(RowId(i as u64), (i as f64) * 0.5 + 1.0));
        }
        let h = histogram(&pts, BinRule::Sturges);
        assert_eq!(h.bins.len(), 8);
        assert_eq!(h.total_counted(), 100);
    }

    #[test]
    fn histogram_all_null() {
        let pts = series(&[None, None]);
        let h = histogram(&pts, BinRule::Sturges);
        assert!(h.bins.is_empty());
        assert_eq!(h.total_counted(), 0);
    }

    #[test]
    fn histogram_missing_excluded_from_membership() {
        let pts = series(&[Some(1.0), None, Some(2.0), Some(3.0)]);
        let h = histogram(&pts, BinRule::Fixed(2));
        assert_eq!(h.total_counted(), 3);
        let all_ids: Vec<RowId> = h.bins.iter().flat_map(|b| b.row_ids.iter().copied()).collect();
        assert_eq!(all_ids, vec![RowId(1), RowId(3), RowId(4)]);
    }

    #[test]
    fn histogram_fd_fallback_when_iqr_zero() {
        // Bimodal-ish data with IQR == 0? Rare; instead constant series with IQR 0
        // falls back through range==0 path -> single bin.
        let pts = series(&[Some(2.0), Some(2.0), Some(2.0), Some(2.0)]);
        let h = histogram(&pts, BinRule::FreedmanDiaconis);
        assert_eq!(h.bins.len(), 1);
    }
}
