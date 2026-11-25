//! Multivariate analysis (GPL-3.0-or-later).
//!
//! Three deterministic procedures:
//! - [`correlation_matrix`]: Pearson correlations with pairwise two-sided
//!   p-values and pairwise sample counts (NaN counts as missing).
//! - [`pca`]: principal component analysis via faer thin SVD
//!   (Standardized or Centered), with eigenvalues, explained variance ratio,
//!   cumulative variance, loadings (eigenvectors) and scores.
//! - [`kmeans_plus_plus`]: k-means++ initialization with a deterministic
//!   SplitMix64-seeded PRNG, followed by Lloyd iterations; reports inertia
//!   (WCSS), cluster assignments, centroids and the mean silhouette score.
//!
//! Numerical conventions:
//! - Pairwise complete cases: each pair of columns uses rows where both are
//!   finite; sample counts are reported per cell.
//! - Pearson p-value: t = r * sqrt((n-2) / (1 - r^2)) with df = n - 2;
//!   two-sided p = 2 * P(T_df >= |t|) via statrs Student-t CDF.
//! - PCA eigenvalues: `s_j^2 / (n - 1)` (sample-covariance eigenvalues).
//! - Sign convention for loadings: for each component the sign is flipped so
//!   the loadings entry with the largest absolute value is positive. Scores
//!   are recomputed from the flipped loadings.
//! - k-means++: first centroid drawn uniformly from the data with the seeded
//!   PRNG; remaining centroids drawn with probability proportional to the
//!   squared distance to the nearest already-chosen centroid. Lloyd
//!   iterations run to convergence (max 300 iterations, 1e-12 inertia
//!   improvement threshold).

use faer::Mat;
use leap_core::LeapError;
use statrs::distribution::{ContinuousCDF, StudentsT};

// ---------------------------------------------------------------------------
// Correlation matrix
// ---------------------------------------------------------------------------

/// Result of a Pearson correlation matrix analysis.
#[derive(Debug, Clone, PartialEq)]
pub struct CorrelationMatrix {
    /// r[i][j] Pearson correlation coefficient (NaN when insufficient data).
    pub r: Vec<Vec<f64>>,
    /// p[i][j] pairwise two-sided p-value (NaN when insufficient data).
    pub p: Vec<Vec<f64>>,
    /// n[i][j] number of pairwise-complete observations used.
    pub n: Vec<Vec<usize>>,
}

/// Compute the Pearson correlation matrix of `columns` (one column per
/// variable). Entries are finite or NaN; NaN values are treated as missing
/// and excluded pairwise. All columns must be the same length and >= 1, and
/// there must be at least one variable.
pub fn correlation_matrix(columns: &[Vec<f64>]) -> Result<CorrelationMatrix, LeapError> {
    if columns.is_empty() {
        return Err(LeapError::InvalidInput(
            "at least one column is required".into(),
        ));
    }
    let n_rows = columns[0].len();
    if n_rows == 0 {
        return Err(LeapError::InvalidInput(
            "columns must not be empty".into(),
        ));
    }
    if columns.iter().any(|c| c.len() != n_rows) {
        return Err(LeapError::InvalidInput(
            "columns must have equal length".into(),
        ));
    }
    for col in columns {
        for &v in col {
            if v.is_infinite() {
                return Err(LeapError::InvalidInput(
                    "values must be finite or NaN (missing)".into(),
                ));
            }
        }
    }
    let nc = columns.len();
    let mut r = vec![vec![f64::NAN; nc]; nc];
    let mut p = vec![vec![f64::NAN; nc]; nc];
    let mut n = vec![vec![0usize; nc]; nc];
    for i in 0..nc {
        for j in 0..nc {
            let mut xs = Vec::new();
            let mut ys = Vec::new();
            for k in 0..n_rows {
                let a = columns[i][k];
                let b = columns[j][k];
                if a.is_finite() && b.is_finite() {
                    xs.push(a);
                    ys.push(b);
                }
            }
            let cnt = xs.len();
            n[i][j] = cnt;
            if i == j {
                r[i][j] = 1.0;
                p[i][j] = 0.0;
                continue;
            }
            if cnt < 3 {
                continue; // insufficient data: leave NaN
            }
            let mx = xs.iter().sum::<f64>() / cnt as f64;
            let my = ys.iter().sum::<f64>() / cnt as f64;
            let mut sxx = 0.0;
            let mut syy = 0.0;
            let mut sxy = 0.0;
            for (&a, &b) in xs.iter().zip(ys.iter()) {
                let da = a - mx;
                let db = b - my;
                sxx += da * da;
                syy += db * db;
                sxy += da * db;
            }
            if sxx <= 0.0 || syy <= 0.0 {
                continue; // zero variance: correlation undefined
            }
            let r_val = sxy / (sxx.sqrt() * syy.sqrt());
            let r_val = r_val.clamp(-1.0, 1.0);
            r[i][j] = r_val;
            let t_stat = r_val * ((cnt - 2) as f64 / (1.0 - r_val * r_val).max(1e-300)).sqrt();
            let df = (cnt - 2) as f64;
            let t_dist = StudentsT::new(0.0, 1.0, df).map_err(|e| {
                LeapError::Numerical(format!("invalid t distribution: {e}"))
            })?;
            let upper = 1.0 - t_dist.cdf(t_stat.abs());
            p[i][j] = (2.0 * upper).clamp(0.0, 1.0);
        }
    }
    Ok(CorrelationMatrix { r, p, n })
}

// ---------------------------------------------------------------------------
// PCA
// ---------------------------------------------------------------------------

/// Pre-processing mode for [`pca`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcaMode {
    /// Zero mean and unit sample SD per column (requires sd > 0).
    Standardized,
    /// Zero mean per column only.
    Centered,
}

/// Result of a PCA run.
#[derive(Debug, Clone, PartialEq)]
pub struct PcaResult {
    /// Eigenvalues of the (sample) covariance/correlation matrix, descending.
    pub eigenvalues: Vec<f64>,
    /// Proportion of total variance explained by each component.
    pub explained_variance_ratio: Vec<f64>,
    /// Running sum of `explained_variance_ratio`.
    pub cumulative_variance: Vec<f64>,
    /// `loadings[j]` is the j-th component's loadings vector (length `p`).
    pub loadings: Vec<Vec<f64>>,
    /// `scores[i]` is the i-th observation's scores (length `k`).
    pub scores: Vec<Vec<f64>>,
}

/// Run PCA via faer thin SVD of the pre-processed matrix.
///
/// `columns` is one column per variable, each of equal length n. Rows may
/// contain NaN; rows with any NaN are excluded. Requires n >= 2 and at least
/// one variable. In Standardized mode, zero-variance (sd == 0) columns are
/// rejected.
pub fn pca(columns: &[Vec<f64>], mode: PcaMode) -> Result<PcaResult, LeapError> {
    if columns.is_empty() {
        return Err(LeapError::InvalidInput(
            "at least one column is required".into(),
        ));
    }
    let p = columns.len();
    let n_orig = columns[0].len();
    if n_orig == 0 {
        return Err(LeapError::InvalidInput(
            "columns must not be empty".into(),
        ));
    }
    if columns.iter().any(|c| c.len() != n_orig) {
        return Err(LeapError::InvalidInput(
            "columns must have equal length".into(),
        ));
    }
    // Pairwise-complete: rows must have no NaN at all to enter the SVD.
    let mut keep = Vec::new();
    for k in 0..n_orig {
        if columns.iter().all(|c| c[k].is_finite()) {
            keep.push(k);
        }
    }
    let n = keep.len();
    if n < 2 {
        return Err(LeapError::InsufficientData(
            "need at least 2 complete rows".into(),
        ));
    }
    let mut means = vec![0.0; p];
    for (j, col) in columns.iter().enumerate() {
        means[j] = keep.iter().map(|&k| col[k]).sum::<f64>() / n as f64;
    }
    let mut sds = vec![0.0; p];
    for (j, col) in columns.iter().enumerate() {
        let ss = keep.iter().map(|&k| (col[k] - means[j]).powi(2)).sum::<f64>();
        sds[j] = (ss / (n - 1) as f64).sqrt();
    }
    if mode == PcaMode::Standardized && sds.iter().any(|&s| s <= 0.0) {
        return Err(LeapError::InvalidInput(
            "standardized PCA requires every column to have nonzero variance".into(),
        ));
    }
    let data = Mat::from_fn(n, p, |i, j| {
        let k = keep[i];
        let v = columns[j][k] - means[j];
        if mode == PcaMode::Standardized {
            v / sds[j]
        } else {
            v
        }
    });
    let svd = data.thin_svd().map_err(|e| {
        LeapError::Numerical(format!("faer thin SVD failed: {e:?}"))
    })?;
    let singular: Vec<f64> = svd.S().column_vector().iter().copied().collect();
    let k_max = singular.len();
    let eigenvalues: Vec<f64> = singular.iter().map(|s| s * s / (n - 1) as f64).collect();
    let total: f64 = eigenvalues.iter().sum();
    let mut explained_variance_ratio = Vec::with_capacity(k_max);
    let mut cumulative_variance = Vec::with_capacity(k_max);
    let mut running = 0.0;
    for &e in &eigenvalues {
        let ratio = if total > 0.0 { e / total } else { 0.0 };
        running += ratio;
        explained_variance_ratio.push(ratio);
        cumulative_variance.push(running);
    }
    // Loadings: right singular vectors (columns of V), sign-flipped.
    let v = svd.V();
    let mut loadings: Vec<Vec<f64>> = Vec::with_capacity(k_max);
    for j in 0..k_max {
        let mut col = vec![0.0; p];
        for (i, x) in col.iter_mut().enumerate() {
            *x = v[(i, j)];
        }
        if let Some((max_idx, _)) = col
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())
        {
            if col[max_idx] < 0.0 {
                for x in col.iter_mut() {
                    *x = -*x;
                }
            }
        }
        loadings.push(col);
    }
    // Scores: preprocessed data @ loadings.
    let mut scores = Vec::with_capacity(n);
    for i in 0..n {
        let mut row = Vec::with_capacity(k_max);
        for j in 0..k_max {
            let mut s = 0.0;
            for (col_j, &lj) in loadings[j].iter().enumerate() {
                let k = keep[i];
                let v = columns[col_j][k] - means[col_j];
                let scaled = if mode == PcaMode::Standardized {
                    v / sds[col_j]
                } else {
                    v
                };
                s += scaled * lj;
            }
            row.push(s);
        }
        scores.push(row);
    }
    Ok(PcaResult {
        eigenvalues,
        explained_variance_ratio,
        cumulative_variance,
        loadings,
        scores,
    })
}

// ---------------------------------------------------------------------------
// k-means++
// ---------------------------------------------------------------------------

/// Result of a k-means++ run.
#[derive(Debug, Clone, PartialEq)]
pub struct KMeansResult {
    /// Inertia (within-cluster sum of squares / WCSS).
    pub inertia: f64,
    /// Cluster assignment per row (index into `centroids`).
    pub assignments: Vec<usize>,
    /// Centroids as feature vectors.
    pub centroids: Vec<Vec<f64>>,
    /// Mean silhouette score (average of per-point silhouette, in [-1, 1]).
    pub mean_silhouette: f64,
}

/// Deterministic SplitMix64 PRNG.
struct SplitMix64(u64);

impl SplitMix64 {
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

    /// Uniform in [0, 1).
    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Run k-means++ with a deterministic PRNG seed.
///
/// `data` is one row per observation (each row a feature vector of equal
/// length). `k` is the number of clusters. Returns inertia, assignments,
/// centroids and the mean silhouette score. Deterministic for a fixed seed.
pub fn kmeans_plus_plus(data: &[Vec<f64>], k: usize, seed: u64) -> Result<KMeansResult, LeapError> {
    if k == 0 {
        return Err(LeapError::InvalidInput("k must be >= 1".into()));
    }
    if data.is_empty() {
        return Err(LeapError::InvalidInput("at least one observation is required".into()));
    }
    if k > data.len() {
        return Err(LeapError::InvalidInput(
            "k must not exceed the number of observations".into(),
        ));
    }
    let p = data[0].len();
    if p == 0 {
        return Err(LeapError::InvalidInput(
            "observations must have at least one feature".into(),
        ));
    }
    if data.iter().any(|row| row.len() != p) {
        return Err(LeapError::InvalidInput(
            "observations must have equal length".into(),
        ));
    }
    if data.iter().any(|row| row.iter().any(|v| !v.is_finite())) {
        return Err(LeapError::InvalidInput(
            "observations must contain finite values".into(),
        ));
    }
    let n = data.len();
    let mut rng = SplitMix64::new(seed);

    // k-means++ initialization.
    let mut centroids: Vec<Vec<f64>> = Vec::with_capacity(k);
    let first = (rng.next_f64() * n as f64) as usize;
    centroids.push(data[first.min(n - 1)].clone());
    let mut d2: Vec<f64> = data
        .iter()
        .map(|row| sq_dist(row, &centroids[0]))
        .collect();
    while centroids.len() < k {
        let total: f64 = d2.iter().sum();
        let next = if total <= 0.0 {
            // All points coincide with existing centroids; pick the first point.
            0usize
        } else {
            let mut threshold = rng.next_f64() * total;
            let mut idx = 0usize;
            for (i, &w) in d2.iter().enumerate() {
                threshold -= w;
                if threshold <= 0.0 {
                    idx = i;
                    break;
                }
                idx = i;
            }
            idx
        };
        centroids.push(data[next].clone());
        for i in 0..n {
            let d = sq_dist(&data[i], &centroids[centroids.len() - 1]);
            if d < d2[i] {
                d2[i] = d;
            }
        }
    }

    // Lloyd iterations.
    let mut assignments = vec![0usize; n];
    let mut inertia = f64::INFINITY;
    let mut prev_inertia = f64::INFINITY;
    for _ in 0..300 {
        // Assignment step.
        let mut sum_inertia = 0.0;
        for i in 0..n {
            let mut best_j = 0usize;
            let mut best_d = f64::INFINITY;
            for (j, c) in centroids.iter().enumerate() {
                let d = sq_dist(&data[i], c);
                if d < best_d {
                    best_d = d;
                    best_j = j;
                }
            }
            assignments[i] = best_j;
            sum_inertia += best_d;
        }
        // Update step; empty clusters keep their centroids.
        let mut counts = vec![0usize; k];
        let mut sums = vec![vec![0.0; p]; k];
        for i in 0..n {
            let j = assignments[i];
            counts[j] += 1;
            for (f, &v) in data[i].iter().enumerate() {
                sums[j][f] += v;
            }
        }
        for j in 0..k {
            if counts[j] > 0 {
                for f in 0..p {
                    centroids[j][f] = sums[j][f] / counts[j] as f64;
                }
            }
        }
        inertia = sum_inertia;
        if (prev_inertia - inertia).abs() < 1e-12 {
            break;
        }
        prev_inertia = inertia;
    }

    // Mean silhouette score.
    let mean_silhouette = silhouette_score(data, &assignments, &centroids, k);

    Ok(KMeansResult {
        inertia,
        assignments,
        centroids,
        mean_silhouette,
    })
}

fn sq_dist(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b.iter()).map(|(x, y)| (x - y) * (x - y)).sum()
}

fn silhouette_score(
    data: &[Vec<f64>],
    assignments: &[usize],
    centroids: &[Vec<f64>],
    _k: usize,
) -> f64 {
    let n = data.len();
    let mut total = 0.0;
    for i in 0..n {
        let ci = assignments[i];
        // a: mean distance to same-cluster points (excluding self).
        let mut a_sum = 0.0;
        let mut a_cnt = 0usize;
        for j in 0..n {
            if j != i && assignments[j] == ci {
                a_sum += sq_dist(&data[i], &data[j]).sqrt();
                a_cnt += 1;
            }
        }
        // b: mean distance to points in the nearest other cluster.
        let mut best_b = f64::INFINITY;
        for c in 0..centroids.len() {
            if c == ci {
                continue;
            }
            let mut b_sum = 0.0;
            let mut b_cnt = 0usize;
            for j in 0..n {
                if assignments[j] == c {
                    b_sum += sq_dist(&data[i], &data[j]).sqrt();
                    b_cnt += 1;
                }
            }
            if b_cnt > 0 {
                let mean_b = b_sum / b_cnt as f64;
                if mean_b < best_b {
                    best_b = mean_b;
                }
            }
        }
        let a = if a_cnt > 0 { a_sum / a_cnt as f64 } else { 0.0 };
        let s = if a_cnt == 0 || !best_b.is_finite() {
            // Single-point cluster or no other cluster has points: defined as 0.
            0.0
        } else {
            let m = a.max(best_b);
            if m > 0.0 { (best_b - a) / m } else { 0.0 }
        };
        total += s;
    }
    total / n as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    // ------------------------------- correlation ----------------------------

    #[test]
    fn correlation_perfect_positive() {
        let x = vec![1.0, 2.0, 3.0, 4.0, 5.0];
        let y = vec![2.0, 4.0, 6.0, 8.0, 10.0];
        let res = correlation_matrix(&[x, y]).unwrap();
        assert!((res.r[0][1] - 1.0).abs() < 1e-12);
        assert!(res.p[0][1] <= 1e-3);
        assert_eq!(res.n[0][1], 5);
        assert_eq!(res.n[1][0], 5);
    }

    #[test]
    fn correlation_known_answer() {
        // Hand-computed Pearson for a small sample.
        let x = vec![1.0, 2.0, 3.0, 4.0, 5.0];
        let y = vec![5.0, 4.0, 3.0, 2.0, 1.0];
        let res = correlation_matrix(&[x, y]).unwrap();
        assert!((res.r[0][1] - (-1.0)).abs() < 1e-12);
        assert_eq!(res.r[0][0], 1.0);
        assert_eq!(res.r[1][1], 1.0);
        assert_eq!(res.p[0][0], 0.0);
    }

    #[test]
    fn correlation_pairwise_complete_counts() {
        let x = vec![1.0, f64::NAN, 3.0, 4.0, 5.0];
        let y = vec![2.0, 4.0, f64::NAN, 8.0, 10.0];
        let res = correlation_matrix(&[x, y]).unwrap();
        // Only rows 0, 3 and 4 are complete.
        assert_eq!(res.n[0][1], 3);
        assert_eq!(res.n[1][0], 3);
        assert!((res.r[0][1] - 1.0).abs() < 1e-12);
        // Insufficient data: NaN correlation and p.
        let x = vec![1.0, f64::NAN, 3.0, 4.0];
        let y = vec![2.0, 4.0, f64::NAN, 8.0];
        let res = correlation_matrix(&[x, y]).unwrap();
        assert_eq!(res.n[0][1], 2);
        assert!(res.r[0][1].is_nan());
        assert!(res.p[0][1].is_nan());
    }

    #[test]
    fn correlation_errors_on_unequal_columns() {
        let err = correlation_matrix(&[vec![1.0, 2.0], vec![1.0, 2.0, 3.0]]).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
        let err = correlation_matrix(&[]).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
    }

    // --------------------------------- PCA ----------------------------------

    #[test]
    fn pca_recovers_known_two_component_data() {
        // Synthetic: data with a strong first and second component.
        let n = 50;
        let mut x = Vec::new();
        let mut y = Vec::new();
        let mut z = Vec::new();
        for i in 0..n {
            let t = i as f64;
            x.push(2.0 * t.sin() + 0.1 * i as f64);
            y.push(2.0 * t.sin() + 0.2 * (i % 3) as f64);
            z.push(0.5 * (i % 5) as f64);
        }
        let cols = vec![x, y, z];
        let res = pca(&cols, PcaMode::Centered).unwrap();
        assert_eq!(res.eigenvalues.len(), 3);
        // Eigenvalues descending.
        assert!(res.eigenvalues[0] >= res.eigenvalues[1]);
        assert!(res.eigenvalues[1] >= res.eigenvalues[2]);
        // Total explained variance equals sum of eigenvalues ratios = 1.
        let last = res.cumulative_variance.last().unwrap();
        assert!((last - 1.0).abs() < 1e-9);
        // Loadings orthonormal.
        for a in 0..3 {
            for b in 0..3 {
                let dot: f64 = res.loadings[a]
                    .iter()
                    .zip(res.loadings[b].iter())
                    .map(|(u, v)| u * v)
                    .sum();
                let expected = if a == b { 1.0 } else { 0.0 };
                assert!((dot - expected).abs() < 1e-9, "loadings not orthonormal at ({a},{b})");
            }
        }
        // Scores reproduce the pre-processed data (sum of full rank components).
        for i in 0..n {
            let orig_x = cols[0][i];
            let orig_y = cols[1][i];
            let orig_z = cols[2][i];
            let mx = cols[0].iter().sum::<f64>() / n as f64;
            let my = cols[1].iter().sum::<f64>() / n as f64;
            let mz = cols[2].iter().sum::<f64>() / n as f64;
            let mut rx = 0.0;
            let mut ry = 0.0;
            let mut rz = 0.0;
            for j in 0..3 {
                rx += res.scores[i][j] * res.loadings[j][0];
                ry += res.scores[i][j] * res.loadings[j][1];
                rz += res.scores[i][j] * res.loadings[j][2];
            }
            assert!((rx - (orig_x - mx)).abs() < 1e-8);
            assert!((ry - (orig_y - my)).abs() < 1e-8);
            assert!((rz - (orig_z - mz)).abs() < 1e-8);
        }
    }

    #[test]
    fn pca_standardized_mode() {
        let cols = vec![
            vec![1.0, 2.0, 3.0, 4.0, 5.0],
            vec![10.0, 20.0, 30.0, 40.0, 50.0],
        ];
        let res = pca(&cols, PcaMode::Standardized).unwrap();
        // Identical standardized columns: second eigenvalue ~ 0.
        assert!(res.eigenvalues[1] < 1e-8);
        // Deterministic sign convention: largest-|entry| loading positive.
        for j in 0..res.loadings.len() {
            let col = &res.loadings[j];
            let max_abs = col.iter().map(|v| v.abs()).fold(0.0, f64::max);
            if max_abs < 1e-10 {
                continue; // degenerate zero-variance component
            }
            let idx = col.iter().position(|v| v.abs() == max_abs).unwrap();
            assert!(col[idx] > 0.0, "sign convention violated at component {j}");
        }
    }

    #[test]
    fn pca_rejects_zero_variance_standard_mode() {
        let cols = vec![vec![3.0, 3.0, 3.0], vec![1.0, 2.0, 3.0]];
        let err = pca(&cols, PcaMode::Standardized).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
    }

    #[test]
    fn pca_significance_recovery() {
        // Data manufactured from a known single direction.
        let n = 40;
        let mut x = Vec::new();
        let mut y = Vec::new();
        for i in 0..n {
            let v = i as f64 - n as f64 / 2.0;
            x.push(2.0 * v);
            y.push(v);
        }
        let cols = vec![x, y];
        let res = pca(&cols, PcaMode::Centered).unwrap();
        // First eigenvalue equals total variance (perfect collinearity).
        let total_var: f64 = cols
            .iter()
            .map(|c| {
                let m = c.iter().sum::<f64>() / n as f64;
                c.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (n - 1) as f64
            })
            .sum();
        assert!((res.eigenvalues[0] - total_var).abs() < 1e-8);
        // Second eigenvalue ~ 0.
        assert!(res.eigenvalues[1] < 1e-8);
    }

    // -------------------------------- k-means -------------------------------

    fn separated_data() -> Vec<Vec<f64>> {
        let mut data = Vec::new();
        for i in 0..3 {
            for _ in 0..5 {
                data.push(vec![i as f64 * 100.0 + 0.1 * i as f64, 0.0]);
            }
        }
        data
    }

    #[test]
    fn kmeans_deterministic_for_seed() {
        let data = separated_data();
        let r1 = kmeans_plus_plus(&data, 3, 42).unwrap();
        let r2 = kmeans_plus_plus(&data, 3, 42).unwrap();
        assert_eq!(r1.assignments, r2.assignments);
        assert_eq!(r1.inertia, r2.inertia);
        assert_eq!(r1.centroids, r2.centroids);
        assert_eq!(r1.mean_silhouette, r2.mean_silhouette);
    }

    #[test]
    fn kmeans_recovers_clusters() {
        let data = separated_data();
        let res = kmeans_plus_plus(&data, 3, 7).unwrap();
        // Perfect separation: each point's cluster should correspond to its block.
        for i in 0..15 {
            let expected_cluster = i / 5;
            let cluster = res.assignments[i];
            let cx = res.centroids[cluster][0];
            let block_center = ((expected_cluster) as f64) * 100.0 + 0.1 * (expected_cluster as f64);
            assert!((cx - block_center).abs() < 1.0, "cluster {} center {cx}", res.assignments[i]);
        }
        assert!(res.inertia < 1e-6);
        assert!(res.mean_silhouette > 0.5);
    }

    #[test]
    fn kmeans_invalid_inputs() {
        let data = separated_data();
        let err = kmeans_plus_plus(&data, 0, 1).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
        let err = kmeans_plus_plus(&data, 100, 1).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
        let err = kmeans_plus_plus(&[], 2, 1).unwrap_err();
        assert!(matches!(err, LeapError::InvalidInput(_)));
    }
}
