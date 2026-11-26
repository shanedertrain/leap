//! DOE Workbench panel (GPL-3.0-or-later).
//!
//! Clean-room, ASCII-only implementation (no missing-glyph tofu). Provides:
//! 1. Design selector: 2^k Full Factorial, Fractional Factorial (half fraction),
//!    Plackett-Burman (Sylvester Hadamard construction), Central Composite RSM,
//!    Box-Behnken, D-Optimal (greedy variance-based selection).
//! 2. Factor count/bounds editor, center points and seed, plus a Generate
//!    button emitting a [`DesignTable`] previewed in a compact table.
//! 3. Alias / efficiency summary display (pairwise correlation aliases and
//!    D-efficiency relative to a reference full factorial).
//! 4. Interactive multi-response desirability profiler: dragging a factor
//!    slider re-evaluates predicted responses and composite desirability D
//!    live (egui_plot), plus a Maximize Desirability button.
//!
//! The panel state lives in [`DoePanel`] so every piece is exercisable in
//! headless `egui::Context::run` tests.

use egui::{Color32, RichText, Ui};
use egui_plot::{Line, Plot, Points};
use leap_core::{CellValue, ColumnMeta, ModelingType, Units};

// -- types ------------------------------------------------------------------

/// Supported classical / optimal design families.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesignKind {
    FullFactorial,
    FractionalFactorial,
    PlackettBurman,
    CentralComposite,
    BoxBehnken,
    DOptimal,
}

impl DesignKind {
    pub const ALL: [DesignKind; 6] = [
        DesignKind::FullFactorial,
        DesignKind::FractionalFactorial,
        DesignKind::PlackettBurman,
        DesignKind::CentralComposite,
        DesignKind::BoxBehnken,
        DesignKind::DOptimal,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            DesignKind::FullFactorial => "2^k Full Factorial",
            DesignKind::FractionalFactorial => "Fractional Factorial",
            DesignKind::PlackettBurman => "Plackett-Burman",
            DesignKind::CentralComposite => "Central Composite RSM",
            DesignKind::BoxBehnken => "Box-Behnken",
            DesignKind::DOptimal => "D-Optimal",
        }
    }

    /// Short code used in alias strings, e.g. "FF".
    pub fn short(&self) -> &'static str {
        match self {
            DesignKind::FullFactorial => "FF",
            DesignKind::FractionalFactorial => "XF",
            DesignKind::PlackettBurman => "PB",
            DesignKind::CentralComposite => "CC",
            DesignKind::BoxBehnken => "BB",
            DesignKind::DOptimal => "DO",
        }
    }
}

/// One continuous factor, in natural units.
#[derive(Debug, Clone, PartialEq)]
pub struct FactorDef {
    pub name: String,
    pub low: f64,
    pub high: f64,
}

impl FactorDef {
    pub fn range(&self) -> f64 {
        (self.high - self.low).max(1e-9)
    }
    pub fn mid(&self) -> f64 {
        (self.high + self.low) / 2.0
    }
}

/// Per-response target rule for the desirability profiler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseKind {
    Maximize,
    Minimize,
    Target,
}

impl ResponseKind {
    pub fn label(&self) -> &'static str {
        match self {
            ResponseKind::Maximize => "maximize",
            ResponseKind::Minimize => "minimize",
            ResponseKind::Target => "target",
        }
    }
}

/// A linear (in coded units) multi-response model with target rule.
#[derive(Debug, Clone, PartialEq)]
pub struct ResponseSpec {
    pub name: String,
    pub kind: ResponseKind,
    /// Goal value (used by `Target`; upper bound for `Maximize`).
    pub target: f64,
    /// Worst acceptable response (`Maximize`) / upper bound (`Minimize`).
    pub low: f64,
    /// Best acceptable response (`Maximize`) / lower bound (`Minimize`).
    pub high: f64,
    /// Intercept in natural units at the design center.
    pub intercept: f64,
    /// Per-factor linear coefficient in natural units per unit level (coded).
    pub coeffs: Vec<f64>,
}

impl ResponseSpec {
    /// Predicted response at natural factor values.
    pub fn predict(&self, natural: &[f64], factors: &[FactorDef]) -> f64 {
        let mut y = self.intercept;
        for (i, &x) in natural.iter().enumerate() {
            if i >= factors.len() || i >= self.coeffs.len() {
                continue;
            }
            let f = &factors[i];
            let coded = (x - f.mid()) / (f.range() / 2.0);
            y += self.coeffs[i] * coded;
        }
        y
    }

    /// Desirability of `y` under this rule, clamped to [0, 1].
    pub fn desirability(&self, y: f64) -> f64 {
        let range = (self.high - self.low).max(1e-9);
        match self.kind {
            ResponseKind::Maximize => ((y - self.low) / range).clamp(0.0, 1.0),
            ResponseKind::Minimize => ((self.high - y) / range).clamp(0.0, 1.0),
            ResponseKind::Target => {
                let half = range / 2.0;
                (1.0 - (y - self.target).abs() / half.max(1e-9)).clamp(0.0, 1.0)
            }
        }
    }
}

/// A generated design: coded + natural matrices, provenance and metrics.
#[derive(Debug, Clone)]
pub struct DesignTable {
    pub kind: DesignKind,
    pub factors: Vec<FactorDef>,
    /// Coded rows (-1..1 and above for CC star points).
    pub coded: Vec<Vec<f64>>,
    /// Natural-unit rows.
    pub natural: Vec<Vec<f64>>,
    pub center_points: usize,
    pub seed: u64,
    /// Run order (indices into coded/natural, shuffled per seed).
    pub run_order: Vec<usize>,
    /// Alias summary lines (human readable, ASCII).
    pub aliases: Vec<String>,
    /// D-efficiency relative to a reference full factorial (same center
    /// points and bounds), 0..=100.
    pub efficiency: f64,
    /// Numerical rank of [1, factors] matrix.
    pub rank: usize,
}

impl DesignTable {
    pub fn n_runs(&self) -> usize {
        self.coded.len()
    }

}

// -- math helpers -----------------------------------------------------------

/// log det(X'X + eps*I) for X = [1, c1..ck] over rows `coded` (n x (k+1)).
/// A small regularization keeps rank-deficient transient subsets usable.
fn matrix_logdet(coded: &[Vec<f64>], k: usize) -> Option<f64> {
    let p = k + 1;
    let mut g = vec![vec![0.0; p]; p];
    for row in coded {
        let mut v = Vec::with_capacity(p);
        v.push(1.0);
        for i in 0..k {
            let c = row.get(i).copied().unwrap_or(0.0);
            v.push(c);
        }
        for i in 0..p {
            for j in 0..p {
                g[i][j] += v[i] * v[j];
            }
        }
    }
    for i in 0..p {
        g[i][i] += 1e-9;
    }
    cholesky_logdet(&mut g)
}

fn cholesky_logdet(m: &mut Vec<Vec<f64>>) -> Option<f64> {
    let n = m.len();
    let mut d = m.clone();
    for i in 0..n {
        for j in 0..=i {
            let mut s = d[i][j];
            for k in 0..j {
                s -= d[i][k] * d[j][k];
            }
            if i == j {
                if s <= 0.0 || !s.is_finite() {
                    return None;
                }
                d[i][i] = s.sqrt();
            } else {
                d[i][j] = s / d[j][j];
            }
        }
    }
    let mut sum = 0.0;
    for i in 0..n {
        sum += 2.0 * d[i][i].ln();
    }
    Some(sum)
}

fn matrix_rank(coded: &[Vec<f64>], k: usize) -> usize {
    let p = k + 1;
    // Plain Gaussian elimination with partial pivoting on the column
    // concatenation [1, c1..ck]; returns rank.
    let mut m: Vec<Vec<f64>> = Vec::with_capacity(coded.len());
    for row in coded {
        let mut v = Vec::with_capacity(p);
        v.push(1.0);
        for i in 0..k {
            v.push(row.get(i).copied().unwrap_or(0.0));
        }
        m.push(v);
    }
    let mut rank = 0usize;
    for col in 0..p {
        let mut pivot = None;
        for r in rank..m.len() {
            if m[r][col].abs() > 1e-10 {
                pivot = Some(r);
                break;
            }
        }
        let Some(piv) = pivot else { continue };
        m.swap(rank, piv);
        let scale = m[rank][col];
        for cell in m[rank].iter_mut() {
            *cell /= scale;
        }
        for r in 0..m.len() {
            if r != rank && m[r][col].abs() > 1e-10 {
                let f = m[r][col];
                for c in col..p {
                    m[r][c] -= f * m[rank][c];
                }
            }
        }
        rank += 1;
        if rank >= p {
            break;
        }
    }
    rank
}

/// Pairwise column correlations over coded rows.
fn pairwise_corrs(coded: &[Vec<f64>], k: usize) -> Vec<(usize, usize, f64)> {
    let n = coded.len();
    if n < 2 {
        return Vec::new();
    }
    let mut cols: Vec<Vec<f64>> = Vec::with_capacity(k);
    for j in 0..k {
        let mut col: Vec<f64> = Vec::with_capacity(n);
        for row in coded {
            col.push(row.get(j).copied().unwrap_or(0.0));
        }
        cols.push(col);
    }
    let mut out = Vec::new();
    for i in 0..k {
        for j in (i + 1)..k {
            let (a, b) = (&cols[i], &cols[j]);
            let ma = a.iter().sum::<f64>() / n as f64;
            let mb = b.iter().sum::<f64>() / n as f64;
            let mut num = 0.0;
            let mut da = 0.0;
            let mut db = 0.0;
            for t in 0..n {
                let xa = a[t] - ma;
                let xb = b[t] - mb;
                num += xa * xb;
                da += xa * xa;
                db += xb * xb;
            }
            if da <= 1e-12 || db <= 1e-12 {
                continue;
            }
            let r = num / (da.sqrt() * db.sqrt());
            if r.abs() > 0.5 {
                out.push((i, j, r));
            }
        }
    }
    out
}

/// Deterministic xorshift64 RNG (seed treated as a u64).
struct XorShift(u64);

impl XorShift {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn shuffle(&mut self, n: usize) -> Vec<usize> {
        let mut idx: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            let j = (self.next_u64() % (i as u64 + 1)) as usize;
            idx.swap(i, j);
        }
        idx
    }
}

// -- design generators -----------------------------------------------------

fn full_factorial_coded(k: usize) -> Vec<Vec<f64>> {
    let n = 1usize << k;
    let mut rows = Vec::with_capacity(n);
    for bits in 0..n {
        let mut row = vec![0.0; k];
        for (i, c) in row.iter_mut().enumerate() {
            let b = (bits >> i) & 1;
            *c = if b == 0 { -1.0 } else { 1.0 };
        }
        rows.push(row);
    }
    rows
}

fn fractional_factorial_coded(k: usize) -> Vec<Vec<f64>> {
    // Half fraction of a 2^k design with generator I = F1*F2*...*Fk.
    // Keeps rows whose product of all levels is +1: 2^(k-1) runs.
    let mut rows = Vec::new();
    for bits in 0..(1usize << k) {
        let mut row = vec![0.0; k];
        for (i, c) in row.iter_mut().enumerate() {
            let b = (bits >> i) & 1;
            *c = if b == 0 { -1.0 } else { 1.0 };
        }
        let product: f64 = row.iter().product();
        if product > 0.0 {
            rows.push(row);
        }
    }
    rows
}

/// Sylvester Hadamard construction: columns 1..=k of size N = next power of
/// two >= k+1 (min 4). Center-normalized (first row is all +1, columns are
/// orthogonal to it after removing mean).
fn plackett_burman_coded(k: usize) -> Vec<Vec<f64>> {
    let n_needed = k + 1;
    let mut n = 4usize;
    while n < n_needed {
        n *= 2;
    }
    // Sylvester Hadamard matrix of order n.
    let mut h = vec![vec![1.0; n]; n];
    let mut size = 1usize;
    while size < n {
        let mut next = vec![vec![0.0; 2 * size]; 2 * size];
        for i in 0..size {
            for j in 0..size {
                next[i][j] = h[i][j];
                next[i][j + size] = h[i][j];
                next[i + size][j] = h[i][j];
                next[i + size][j + size] = -h[i][j];
            }
        }
        h = next;
        size *= 2;
    }
    // Drop the first column (constant +1); take the k next columns.
    let mut cols: Vec<Vec<f64>> = Vec::with_capacity(k);
    for c in 1..=k {
        let mut col = vec![0.0; n];
        for i in 0..n {
            col[i] = h[i][c];
        }
        cols.push(col);
    }
    let mut rows = Vec::with_capacity(n);
    for i in 0..n {
        let mut row = Vec::with_capacity(k);
        for c in 0..k {
            row.push(cols[c][i]);
        }
        rows.push(row);
    }
    rows
}

fn central_composite_coded(k: usize, n_centers: usize) -> Vec<Vec<f64>> {
    let alpha = (k as f64).sqrt();
    let mut rows = full_factorial_coded(k);
    // Star points: +-alpha on one axis.
    for j in 0..k {
        for sign in [-1.0, 1.0] {
            let mut row = vec![0.0; k];
            row[j] = sign * alpha;
            rows.push(row);
        }
    }
    // Centers (counted separately, also appended via center_points).
    let _ = n_centers;
    rows
}

fn box_behnken_coded(k: usize) -> Vec<Vec<f64>> {
    let mut rows = Vec::new();
    for i in 0..k {
        for j in (i + 1)..k {
            for a in [-1.0, 1.0] {
                for b in [-1.0, 1.0] {
                    let mut row = vec![0.0; k];
                    row[i] = a;
                    row[j] = b;
                    rows.push(row);
                }
            }
        }
    }
    rows
}

/// Greedy D-optimal: pick a minimal subset of the 2^k full-factorial rows
/// that maximizes log det of the [1, coded] Gram matrix.
fn d_optimal_coded(k: usize) -> Vec<Vec<f64>> {
    let pool = full_factorial_coded(k);
    let budget = (2 * (k + 1)).max(4).min(pool.len());
    let p = k + 1;
    let mut chosen: Vec<usize> = Vec::new();
    for _ in 0..budget {
        let mut best_score = f64::NEG_INFINITY;
        let mut best_idx = None;
        for (idx, row) in pool.iter().enumerate() {
            if chosen.contains(&idx) {
                continue;
            }
            let mut test_rows: Vec<Vec<f64>> =
                chosen.iter().map(|&i| pool[i].clone()).collect();
            test_rows.push(row.clone());
            let _ = p;
            let logdet = match matrix_logdet(&test_rows, k) {
                Some(v) => v,
                None => f64::NEG_INFINITY,
            };
            if logdet > best_score {
                best_score = logdet;
                best_idx = Some(idx);
            }
        }
        let Some(idx) = best_idx else { break };
        chosen.push(idx);
    }
    chosen.iter().map(|&i| pool[i].clone()).collect()
}

// -- panel state ------------------------------------------------------------

/// Interactive DOE Workbench panel state.
#[derive(Debug, Clone)]
pub struct DoePanel {
    pub kind: DesignKind,
    pub factors: Vec<FactorDef>,
    pub center_points: usize,
    pub seed: u64,
    pub design: Option<DesignTable>,
    /// Current desirability slider positions (natural units).
    pub factor_values: Vec<f64>,
    /// Multi-response models.
    pub responses: Vec<ResponseSpec>,
    /// Index of the factor shown on the desirability plot.
    pub profile_factor: usize,
    /// Predicted responses for current slider position (last render).
    pub last_predictions: Vec<f64>,
    /// Composite desirability D (0..=1) for current slider position.
    pub composite_desirability: f64,
    /// Screen rects of sliders on the last rendered frame (test aid).
    pub last_slider_rects: Vec<egui::Rect>,
    /// Screen rect of the Generate button on the last frame.
    pub last_generate_rect: Option<egui::Rect>,
    /// Screen rect of the Maximize button on the last frame.
    pub last_maximize_rect: Option<egui::Rect>,
    /// Screen rect of the Make Data Table button on the last frame.
    pub last_make_table_rect: Option<egui::Rect>,
    /// Set to `true` when the user clicked the Make Data Table button.
    /// Consumers should drain it with [`DoePanel::take_make_table_request`].
    pub make_table_requested: bool,
}

impl Default for DoePanel {
    fn default() -> Self {
        Self::new()
    }
}

impl DoePanel {
    pub fn new() -> Self {
        let factors = vec![
            FactorDef { name: "temperature".to_string(), low: 150.0, high: 300.0 },
            FactorDef { name: "pressure".to_string(), low: 1.0, high: 8.0 },
        ];
        let factor_values = factors.iter().map(|f| f.mid()).collect();
        let responses = vec![
            ResponseSpec {
                name: "yield_rate".to_string(),
                kind: ResponseKind::Maximize,
                target: 95.0,
                low: 40.0,
                high: 95.0,
                intercept: 60.0,
                coeffs: vec![10.0, 8.0],
            },
            ResponseSpec {
                name: "cycle_time".to_string(),
                kind: ResponseKind::Minimize,
                target: 5.0,
                low: 5.0,
                high: 20.0,
                intercept: 15.0,
                coeffs: vec![-6.0, -9.0],
            },
        ];
        Self {
            kind: DesignKind::FullFactorial,
            factors: factors.clone(),
            center_points: 2,
            seed: 42_u64,
            design: None,
            factor_values,
            responses,
            profile_factor: 0,
            last_predictions: Vec::new(),
            composite_desirability: 0.0,
            last_slider_rects: Vec::new(),
            last_generate_rect: None,
            last_maximize_rect: None,
            last_make_table_rect: None,
            make_table_requested: false,
        }
    }

    /// Drain the pending Make Data Table request.
    pub fn take_make_table_request(&mut self) -> bool {
        let v = self.make_table_requested;
        self.make_table_requested = false;
        v
    }

    /// Turn the currently generated design into a ready-to-load LEAP Data Table.
    ///
    /// Returns `(name, columns, rows)` where `columns` are:
    /// 1. `Run` (Ordinal / Int 1..=N),
    /// 2. `Pattern` (Nominal / Text, e.g. `+-+`),
    /// 3. one `Continuous` column per factor with actual uncoded factor levels,
    /// 4. one `Response` (`Continuous`, `CellValue::Null`) column ready for measurements.
    ///
    /// Returns `None` when no design has been generated yet.
    pub fn export_as_grid_data(&self) -> Option<(String, Vec<ColumnMeta>, Vec<Vec<CellValue>>)> {
        let d = self.design.as_ref()?;
        let k = d.factors.len();
        if k == 0 || d.n_runs() == 0 {
            return None;
        }
        let mut columns = Vec::with_capacity(2 + k + 1);
        columns.push(ColumnMeta {
            name: "Run".to_string(),
            modeling_type: ModelingType::Ordinal,
            units: Units::none(),
            nullable: false,
        });
        columns.push(ColumnMeta {
            name: "Pattern".to_string(),
            modeling_type: ModelingType::Nominal,
            units: Units::none(),
            nullable: false,
        });
        for f in &d.factors {
            columns.push(ColumnMeta {
                name: f.name.clone(),
                modeling_type: ModelingType::Continuous,
                units: Units::none(),
                nullable: false,
            });
        }
        columns.push(ColumnMeta {
            name: "Response".to_string(),
            modeling_type: ModelingType::Continuous,
            units: Units::none(),
            nullable: true,
        });

        let mut rows = Vec::with_capacity(d.n_runs());
        for (r, (coded, natural)) in d.coded.iter().zip(d.natural.iter()).enumerate() {
            let mut row = Vec::with_capacity(2 + k + 1);
            row.push(CellValue::Int((r + 1) as i64));
            let pattern: String = coded
                .iter()
                .map(|&c| if c > 0.0 { '+' } else if c < 0.0 { '-' } else { '0' })
                .collect();
            row.push(CellValue::Text(pattern));
            for v in natural {
                row.push(CellValue::Float(*v));
            }
            row.push(CellValue::Null);
            rows.push(row);
        }

        let name = format!("DOE {} ({})", d.kind.label(), d.n_runs());
        Some((name, columns, rows))
    }

    pub fn set_factor_count(&mut self, n: usize) {
        let n = n.clamp(1, 8);
        while self.factors.len() < n {
            let idx = self.factors.len() + 1;
            self.factors.push(FactorDef {
                name: format!("factor{idx}"),
                low: 0.0,
                high: 100.0,
            });
        }
        self.factors.truncate(n);
        self.factor_values = self.factors.iter().map(|f| f.mid()).collect();
        self.responses.iter_mut().for_each(|r| {
            r.coeffs.truncate(n);
            while r.coeffs.len() < n {
                r.coeffs.push(0.0);
            }
        });
        if self.profile_factor >= n {
            self.profile_factor = 0;
        }
    }

    pub fn generate(&mut self) -> DesignTable {
        let k = self.factors.len().clamp(1, 8);
        let centers = self.center_points;
        let mut coded = match self.kind {
            DesignKind::FullFactorial => full_factorial_coded(k),
            DesignKind::FractionalFactorial => fractional_factorial_coded(k),
            DesignKind::PlackettBurman => plackett_burman_coded(k),
            DesignKind::CentralComposite => central_composite_coded(k, centers),
            DesignKind::BoxBehnken => box_behnken_coded(k),
            DesignKind::DOptimal => d_optimal_coded(k),
        };
        for _ in 0..centers {
            coded.push(vec![0.0; k]);
        }

        let natural: Vec<Vec<f64>> = coded
            .iter()
            .map(|row| {
                row.iter()
                    .enumerate()
                    .map(|(i, &c)| {
                        let f = &self.factors[i];
                        f.mid() + c * (f.range() / 2.0)
                    })
                    .collect()
            })
            .collect();

        // Run order: shuffle with seed.
        let mut rng = XorShift::new(self.seed);
        let run_order = rng.shuffle(coded.len());

        let rank = matrix_rank(&coded, k);
        let aliases = self.alias_summary(&coded, k);

        // Efficiency relative to a reference full factorial with the same
        // center points.
        let ref_coded = full_factorial_coded(k);
        let mut ref_rows = ref_coded.clone();
        for _ in 0..centers {
            ref_rows.push(vec![0.0; k]);
        }
        let eff_self = design_efficiency(&coded, k);
        let eff_ref = design_efficiency(&ref_rows, k);
        let efficiency = match (eff_self, eff_ref) {
            (Some(a), Some(b)) if b > 0.0 => {
                (100.0 * ((a - b) / (k + 1) as f64).exp()).clamp(0.0, 100.0)
            }
            _ => 0.0,
        };

        let table = DesignTable {
            kind: self.kind,
            factors: self.factors.clone(),
            coded,
            natural,
            center_points: centers,
            seed: self.seed,
            run_order,
            aliases,
            efficiency,
            rank,
        };
        self.design = Some(table.clone());
        table
    }

    fn alias_summary(&self, coded: &[Vec<f64>], k: usize) -> Vec<String> {
        if matches!(self.kind, DesignKind::FractionalFactorial) {
            // Half-fraction with generator I = F1*F2*...*Fk.
            let mut out = Vec::new();
            let prod: Vec<String> = (0..k).map(|i| format!("F{}", i + 1)).collect();
            for i in 0..k {
                let others: Vec<&str> = prod
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| j != &i)
                    .map(|(_, s)| s.as_str())
                    .collect();
                out.push(format!("F{} ~ {}", i + 1, others.join("*")));
            }
            out.push(format!("generator I = {}", prod.join("*")));
            return out;
        }
        let corrs = pairwise_corrs(coded, k);
        if corrs.is_empty() {
            return vec!["no pairwise alias (|r| <= 0.50)".to_string()];
        }
        corrs
            .iter()
            .map(|&(i, j, r)| {
                format!("F{} vs F{} (r={:+.2})", i + 1, j + 1, r)
            })
            .collect()
    }

    /// Predicted responses at current slider positions.
    pub fn predict_responses(&self) -> Vec<f64> {
        self.responses
            .iter()
            .map(|r| r.predict(&self.factor_values, &self.factors))
            .collect()
    }

    pub fn composite_desirability_at(&self, natural: &[f64]) -> f64 {
        if self.responses.is_empty() {
            return 0.0;
        }
        let ds: Vec<f64> = self
            .responses
            .iter()
            .map(|r| r.desirability(r.predict(natural, &self.factors)))
            .collect();
        let prod = ds.iter().product::<f64>();
        (prod).powf(1.0 / ds.len() as f64)
    }

    /// Recompute predictions and composite D at the current slider position.
    pub fn recompute_desirability(&mut self) {
        self.last_predictions = self.predict_responses();
        self.composite_desirability = self.composite_desirability_at(&self.factor_values);
    }

    /// Coordinate descent over the factors for the composite desirability.
    pub fn maximize(&mut self) -> f64 {
        let mut current = self.factor_values.clone();
        for _ in 0..40 {
            let mut improved = false;
            for i in 0..self.factors.len() {
                let (low, range) = {
                    let f = &self.factors[i];
                    (f.low, f.range())
                };
                let mut best_d = self.composite_desirability_at(&current);
                let mut best_x = current[i];
                for step in 0..=20 {
                    let x = low + range * (step as f64 / 20.0);
                    let mut trial = current.clone();
                    trial[i] = x;
                    let d = self.composite_desirability_at(&trial);
                    if d > best_d + 1e-12 {
                        best_d = d;
                        best_x = x;
                    }
                }
                if (best_x - current[i]).abs() > 0.0 {
                    improved = true;
                }
                current[i] = best_x;
            }
            self.factor_values = current.clone();
            self.recompute_desirability();
            if !improved {
                break;
            }
        }
        self.recompute_desirability();
        self.composite_desirability
    }
}

fn design_efficiency(coded: &[Vec<f64>], k: usize) -> Option<f64> {
    matrix_logdet(coded, k)
}

// -- UI ---------------------------------------------------------------------

pub fn show(ui: &mut Ui, state: &mut DoePanel) {
    state.last_slider_rects.clear();

    ui.heading("DOE Workbench");

    // -- Design selector ------------------------------------------------
    ui.horizontal(|ui| {
        ui.label("Design:");
        egui::ComboBox::from_id_salt("doe_kind_combo")
            .selected_text(state.kind.label())
            .show_ui(ui, |ui| {
                for kind in DesignKind::ALL {
                    ui.selectable_value(&mut state.kind, kind, kind.label());
                }
            });
    });

    ui.horizontal(|ui| {
        ui.label("Factors:");
        let mut count = state.factors.len();
        ui.add(egui::DragValue::new(&mut count).range(1..=8));
        if count != state.factors.len() {
            state.set_factor_count(count);
        }
        ui.label("Center pts:");
        ui.add(egui::DragValue::new(&mut state.center_points).range(0..=8));
        ui.label("Seed:");
        ui.add(egui::DragValue::new(&mut state.seed).range(0..=999_999));
    });

    // Factor editor: name, low, high.
    ui.separator();
    ui.label(RichText::new("Factors").strong());
    for (i, f) in state.factors.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.label(format!("F{}", i + 1));
            ui.text_edit_singleline(&mut f.name);
            ui.label("low");
            ui.add(egui::DragValue::new(&mut f.low).speed(1.0));
            ui.label("high");
            ui.add(egui::DragValue::new(&mut f.high).speed(1.0));
        });
    }

    let mut gen_rect = None;
    let mut make_table_rect = None;
    ui.horizontal(|ui| {
        let gen_resp = ui.button("Generate Design");
        if gen_resp.clicked() {
            state.generate();
            state.make_table_requested = false;
        }
        gen_rect = Some(gen_resp.rect);
        if state.design.is_some() {
            let mt = ui.button("Make Data Table");
            if mt.clicked() {
                state.make_table_requested = true;
            }
            make_table_rect = Some(mt.rect);
        }
    });
    state.last_generate_rect = gen_rect;
    state.last_make_table_rect = make_table_rect;

    // -- Alias / efficiency ----------------------------------------------
    ui.separator();
    ui.label(RichText::new("Alias / efficiency").strong());
    if let Some(ref d) = state.design {
        ui.horizontal(|ui| {
            ui.label(format!("runs: {}", d.n_runs()));
            ui.label(format!("rank: {}", d.rank));
            ui.label(format!("D-efficiency: {:.1}%", d.efficiency));
        });
        ui.label(RichText::new("Aliases").small());
        for line in &d.aliases {
            ui.label(RichText::new(line).small().monospace());
        }
    } else {
        ui.weak("(no design yet -- click Generate Design)");
    }

    // -- Design preview table --------------------------------------------
    if let Some(ref d) = state.design {
        ui.separator();
        ui.label(RichText::new("Design preview").strong());
        let max_rows = 40usize;
        egui::ScrollArea::vertical()
            .max_height(140.0)
            .id_salt("doe_preview_scroll")
            .show(ui, |ui| {
                egui::Grid::new("doe_preview_grid")
                    .num_columns(1 + d.factors.len())
                    .show(ui, |ui| {
                        ui.label("#");
                        for f in &d.factors {
                            ui.label(f.name.as_str());
                        }
                        ui.end_row();
                        for (r, row) in d.coded.iter().take(max_rows).enumerate() {
                            ui.label(format!("{}", r + 1));
                            for c in row {
                                ui.label(format!("{:+.2}", c));
                            }
                            ui.end_row();
                        }
                        if d.n_runs() > max_rows {
                            ui.label("...");
                            ui.end_row();
                        }
                    });
            });
    }

    // -- Desirability profiler -------------------------------------------
    ui.separator();
    ui.label(RichText::new("Desirability profiler").strong());
    state.recompute_desirability();

    // Responses summary
    ui.label(RichText::new("Responses (predicted)").small());
    for (i, resp) in state.responses.iter().enumerate() {
        let y = state.last_predictions.get(i).copied().unwrap_or(0.0);
        let d = resp.desirability(y);
        ui.horizontal(|ui| {
            ui.label(resp.name.as_str());
            ui.label(format!("= {:.3}", y));
            ui.label(format!("d = {:.3}", d));
            ui.weak(resp.kind.label());
        });
    }
    ui.label(RichText::new(format!(
        "Composite D = {:.4}",
        state.composite_desirability
    )).strong());

    // Factor sliders
    let k = state.factors.len();
    for i in 0..k {
        let (name, low, high) = {
            let f = &state.factors[i];
            (f.name.clone(), f.low, f.high)
        };
        let range = (high - low).max(1e-9);
        let mut v = state.factor_values.get(i).copied().unwrap_or((low + high) / 2.0);
        let resp = ui.horizontal(|ui| {
            ui.label(RichText::new(format!("F{} {}", i + 1, name)).small());
            let resp = ui.add(
                egui::Slider::new(&mut v, low..=high)
                    .step_by((range / 200.0).max(0.001))
                    .show_value(true),
            );
            resp
        });
        let resp = resp.inner;
        if resp.dragged() || resp.changed() {
            state.factor_values[i] = v;
            state.profile_factor = i;
            state.recompute_desirability();
        }
        state.last_slider_rects.push(resp.rect);
    }

    let max_rect = ui
        .horizontal(|ui| {
            if ui.button("Maximize Desirability").clicked() {
                state.maximize();
            }
            ui.label("profile factor:");
            let mut pf = state.profile_factor;
            egui::ComboBox::from_id_salt("doe_profile_combo")
                .selected_text(format!("F{}", pf + 1))
                .show_ui(ui, |ui| {
                    for i in 0..state.factors.len() {
                        ui.selectable_value(&mut pf, i, format!("F{}", i + 1));
                    }
                });
            state.profile_factor = pf;
        })
        .response
        .rect;
    state.last_maximize_rect = Some(max_rect);

    // egui_plot: composite desirability along the profile factor + per-response lines
    let pf = state.profile_factor.min(state.factors.len().saturating_sub(1));
    let f = &state.factors[pf];
    let n_pts = 60;
    let mut points: Vec<[f64; 2]> = Vec::new();
    for i in 0..=n_pts {
        let x = f.low + f.range() * (i as f64 / n_pts as f64);
        let mut trial = state.factor_values.clone();
        trial[pf] = x;
        let d = state.composite_desirability_at(&trial);
        points.push([x, d]);
    }
    let color = Color32::from_rgb(0x22, 0x55, 0x99);
    let cur = state.factor_values.get(pf).copied().unwrap_or(f.mid());
    let cur_d = state.composite_desirability;
    let plot_h = (ui.available_height() * 0.58).clamp(210.0, 680.0);
    Plot::new("doe_desirability_plot")
        .height(plot_h)
        .include_y(0.0)
        .include_y(1.0)
        .show(ui, |p| {
            p.line(Line::new(points)
                .name("composite D")
                .stroke(egui::Stroke::new(2.0_f32, color)));
            let cur_pts: Vec<[f64; 2]> = vec![[cur, cur_d]];
            p.points(Points::new(cur_pts)
                .name("current")
                .radius(4.0_f32)
                .color(Color32::from_rgb(0xCC, 0x44, 0x44)));
        });
    ui.weak("Green markers show the current factor position on the desirability curve.");
}

// -- tests -----------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> egui::Vec2 {
        egui::vec2(1024.0, 1100.0)
    }

    fn frame(ctx: &egui::Context, state: &mut DoePanel, tick: f64) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
            time: Some(tick),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, state));
        });
    }

    fn frame_with_events(
        ctx: &egui::Context,
        state: &mut DoePanel,
        tick: f64,
        events: Vec<egui::Event>,
    ) {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::pos2(0.0, 0.0), screen())),
            time: Some(tick),
            events,
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| show(ui, state));
        });
    }

    #[test]
    fn full_factorial_generation_and_efficiency() {
        let mut panel = DoePanel::new();
        panel.set_factor_count(2);
        panel.center_points = 2;
        let table = panel.generate();
        assert_eq!(table.kind, DesignKind::FullFactorial);
        assert_eq!(table.n_runs(), 4 + 2);
        assert_eq!(table.rank, 3);
        assert!(table.efficiency > 95.0 && table.efficiency <= 100.0, "eff={}", table.efficiency);
        assert_eq!(table.seed, 42u64);
        assert_eq!(table.run_order.len(), table.n_runs());
    }

    #[test]
    fn fractional_factorial_has_aliases_and_half_runs() {
        let mut panel = DoePanel::new();
        panel.set_factor_count(3);
        panel.kind = DesignKind::FractionalFactorial;
        panel.center_points = 0;
        let table = panel.generate();
        assert_eq!(table.n_runs(), 4);
        assert!(table.aliases.iter().any(|a| a.contains("~")));
        assert!(table.aliases.iter().any(|a| a.contains("generator I")));
    }

    #[test]
    fn central_composite_and_box_behnken_counts() {
        let mut panel = DoePanel::new();
        panel.set_factor_count(3);
        panel.kind = DesignKind::CentralComposite;
        panel.center_points = 3;
        let cc = panel.generate();
        assert_eq!(cc.n_runs(), 8 + 6 + 3);
        panel.kind = DesignKind::BoxBehnken;
        panel.center_points = 2;
        let bb = panel.generate();
        assert_eq!(bb.n_runs(), 12 + 2);
    }

    #[test]
    fn d_optimal_and_plackett_burman_generate() {
        let mut panel = DoePanel::new();
        panel.set_factor_count(3);
        panel.center_points = 0;
        panel.kind = DesignKind::DOptimal;
        let dof = panel.generate();
        assert!(dof.n_runs() >= 4);
        assert!(dof.rank >= 1);
        panel.kind = DesignKind::PlackettBurman;
        let pb = panel.generate();
        assert!(pb.rank >= 1);
    }

    #[test]
    fn slider_drag_updates_desirability_live() {
        let mut panel = DoePanel::new();
        panel.set_factor_count(2);
        let ctx = egui::Context::default();
        frame(&ctx, &mut panel, 0.0);
        let rect = panel.last_slider_rects[0];
        let start = rect.center();
        let before = panel.composite_desirability;
        let end_x = rect.min.x + rect.width() * 0.9;
        let end_pos = egui::pos2(end_x, start.y);

        let press = egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        };
        frame_with_events(&ctx, &mut panel, 0.1, vec![press]);
        let move1 = egui::Event::PointerMoved(end_pos);
        frame_with_events(&ctx, &mut panel, 0.2, vec![move1]);
        let release = egui::Event::PointerButton {
            pos: end_pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        };
        frame_with_events(&ctx, &mut panel, 0.3, vec![release]);
        frame(&ctx, &mut panel, 0.4);

        assert_ne!(panel.factor_values[0], panel.factors[0].mid());
        assert_ne!(panel.composite_desirability, before);
        assert!(panel.composite_desirability >= 0.0 && panel.composite_desirability <= 1.0);
    }

    #[test]
    fn maximize_button_improves_desirability() {
        let mut panel = DoePanel::new();
        panel.set_factor_count(2);
        panel.factor_values = vec![
            panel.factors[0].low,
            panel.factors[1].low,
        ];
        panel.recompute_desirability();
        let before = panel.composite_desirability;
        let after = panel.maximize();
        assert!(after >= before - 1e-12);
        assert!(after > 0.0);
    }

    #[test]
    fn generate_button_click_produces_design_via_egui() {
        let mut panel = DoePanel::new();
        let ctx = egui::Context::default();
        frame(&ctx, &mut panel, 0.0);
        assert!(panel.design.is_none());
        let rect = panel.last_generate_rect.unwrap();
        let center = rect.center();
        let press = egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        };
        frame_with_events(&ctx, &mut panel, 0.1, vec![press]);
        let release = egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        };
        frame_with_events(&ctx, &mut panel, 0.2, vec![release]);
        frame(&ctx, &mut panel, 0.3);
        assert!(panel.design.is_some());
    }

    #[test]
    fn panel_is_ascii_and_trademark_free() {
        // Pure-ASCII source: no missing-glyph tofu.
        let full = include_str!("doe_panel.rs");
        assert!(
            full.chars().all(|c| c.is_ascii()),
            "panel source must be pure ASCII"
        );
        // Zero third-party trademarks in the production source (test module excluded).
        let src = &full[..full.find("#[cfg(test)]").unwrap()];
        let src_lc = src.to_lowercase();
        let words: Vec<&str> = src_lc
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        for bad in ["jmp", "minitab", "statistica", "instat", "mstat", "ffmpeg"] {
            let exact: Vec<&str> = words.iter().copied().filter(|w| *w == bad).collect();
            assert!(exact.is_empty(), "trademark or third-party word {bad:?} found");
        }
        assert!(
            !src_lc.contains("design-expert") && !src_lc.contains("design expert"),
            "third-party phrase found"
        );
    }
    #[test]
    fn export_as_grid_data_maps_design_to_table() {
        let mut panel = DoePanel::new();
        panel.set_factor_count(2);
        panel.center_points = 0;
        panel.generate();
        let (name, columns, rows) = panel.export_as_grid_data().expect("must export");
        assert!(!name.is_empty());
        assert_eq!(columns.len(), 2 + 2 + 1);
        assert_eq!(columns[0].name, "Run");
        assert_eq!(columns[0].modeling_type, ModelingType::Ordinal);
        assert_eq!(columns[1].name, "Pattern");
        assert_eq!(columns[1].modeling_type, ModelingType::Nominal);
        assert_eq!(columns[2].modeling_type, ModelingType::Continuous);
        assert_eq!(columns[4].name, "Response");
        assert_eq!(columns[4].modeling_type, ModelingType::Continuous);
        assert!(columns[4].nullable);
        assert_eq!(rows.len(), 4);
        let d = panel.design.as_ref().unwrap();
        for (r, row) in rows.iter().enumerate() {
            match &row[0] {
                CellValue::Int(v) => assert_eq!(*v, (r + 1) as i64),
                other => panic!("Run must be Int, got {other:?}"),
            }
            let pattern = match &row[1] {
                CellValue::Text(t) => t.clone(),
                other => panic!("Pattern must be Text, got {other:?}"),
            };
            assert_eq!(pattern.len(), 2);
            for (i, c) in d.coded[r].iter().enumerate() {
                let expected = if *c > 0.0 { '+' } else if *c < 0.0 { '-' } else { '0' };
                assert_eq!(pattern.chars().nth(i).unwrap(), expected);
                match &row[2 + i] {
                    CellValue::Float(v) => assert!((*v - d.natural[r][i]).abs() < 1e-12),
                    other => panic!("factor cell must be Float, got {other:?}"),
                }
            }
            assert!(matches!(row[4], CellValue::Null));
        }
    }

    #[test]
    fn export_as_grid_data_returns_none_without_design() {
        let panel = DoePanel::new();
        assert!(panel.export_as_grid_data().is_none());
    }

    #[test]
    fn take_make_table_request_drains_flag() {
        let mut panel = DoePanel::new();
        assert!(!panel.make_table_requested);
        assert!(!panel.take_make_table_request());
        panel.make_table_requested = true;
        assert!(panel.take_make_table_request());
        assert!(!panel.make_table_requested);
        assert!(!panel.take_make_table_request());
    }

    #[test]
    fn make_data_table_button_sets_request_flag() {
        let mut panel = DoePanel::new();
        let ctx = egui::Context::default();
        frame(&ctx, &mut panel, 0.0);
        assert!(panel.last_make_table_rect.is_none());
        panel.generate();
        frame(&ctx, &mut panel, 0.1);
        let rect = panel.last_make_table_rect.expect("button visible once design generated");
        let center = rect.center();
        let press = egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        };
        frame_with_events(&ctx, &mut panel, 0.2, vec![press]);
        let release = egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        };
        frame_with_events(&ctx, &mut panel, 0.3, vec![release]);
        frame(&ctx, &mut panel, 0.4);
        assert!(panel.make_table_requested);
        assert!(panel.take_make_table_request());
        assert!(!panel.make_table_requested);
    }
}
