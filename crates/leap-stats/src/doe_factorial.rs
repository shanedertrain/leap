//! LEAP G5 Engineering Beta: classical screening & factorial design of experiments.
//!
//! Implements:
//! - [`full_factorial_2k`]: 2^k full factorial designs with optional replicates,
//!   center points, blocking, and a deterministic randomization seed.
//! - [`fractional_factorial_2kp`]: 2^(k-p) fractional factorials with standard
//!   max-resolution-style generators for k=3..8, p=1..4, plus a defining-relation
//!   / resolution classification.
//! - [`plackett_burman`]: N=12 and N=20 Hadamard-based Plackett-Burman screening
//!   designs (up to 11 and 19 factors, respectively).
//! - [`alias_matrix`]: exact `(X1'X1)^{-1} X1'X2` confounding matrix via faer
//!   Householder QR, with human-readable alias chains.
//! - [`lenth_effects`]: standardized effects analysis with Lenth's PSE.
//!
//! Conventions:
//! - All designs are ±1 coded (−1 low, +1 high, 0 for center points).
//! - Natural values are mapped linearly: −1 -> low, +1 -> high, 0 -> midpoint.
//! - Standard order is the natural generation order (1..N); a randomized run
//!   order is a deterministic splitmix64 Fisher–Yates permutation of it seeded
//!   with the caller's seed.
//! - Blocking assigns each non-center run a block from the first log2(blocks)
//!   factors (block = binary expansion of those factors' signs). Center points
//!   get block 0. This is the usual "confound the blocks with a subset of the
//!   factors" convention, documented rather than silent.
//! - Rank deficiency of the X1-side QR in [`alias_matrix`] is a structured
//!   error, never a silent pseudoinverse.
//! - The Plackett-Burman matrices are hard-coded after one-time offline
//!   verification (column sums and pairwise orthogonality are asserted in the
//!   unit tests; CI of the crate re-verifies them on every run).

use faer::dyn_stack::{MemBuffer, MemStack, StackReq};
use faer::linalg::qr::no_pivoting::factor as qr_factor;
use faer::linalg::triangular_inverse;
use faer::reborrow::*;
use faer::{Mat, Par};

use leap_core::{
    CellValue, DesignFactor, DesignRun, DesignTable, FactorType, LeapError, Units,
};

// ---------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------

/// Options shared by the full and fractional factorial designs.
#[derive(Debug, Clone)]
pub struct FactorialOptions {
    /// Number of replicates per standard run (>= 1).
    pub replicates: usize,
    /// Number of center points appended (0 = none).
    pub center_points: usize,
    /// Number of blocks (1 = unblocked; otherwise a power of 2, at most 2^k).
    pub blocks: usize,
    /// Randomization seed (deterministic); ignored when `randomize` is false.
    pub seed: u64,
    /// Whether to randomize the run order deterministically.
    pub randomize: bool,
    /// Low natural value (coded -1). Default -1.0.
    pub low: f64,
    /// High natural value (coded +1). Default +1.0.
    pub high: f64,
}

impl Default for FactorialOptions {
    fn default() -> Self {
        Self {
            replicates: 1,
            center_points: 0,
            blocks: 1,
            seed: 0,
            randomize: false,
            low: -1.0,
            high: 1.0,
        }
    }
}

impl FactorialOptions {
    fn validate(&self, k: usize) -> Result<(), LeapError> {
        if self.replicates == 0 {
            return Err(LeapError::InvalidInput(
                "replicates must be >= 1".to_string(),
            ));
        }
        let blocks_ok = self.blocks == 1
            || (self.blocks.is_power_of_two() && self.blocks <= (1usize << k));
        if !blocks_ok {
            return Err(LeapError::InvalidInput(format!(
                "blocks must be 1 or a power of 2 <= 2^k (k={k}), got {}",
                self.blocks
            )));
        }
        if !(self.low.is_finite() && self.high.is_finite()) {
            return Err(LeapError::InvalidInput(
                "low/high must be finite".to_string(),
            ));
        }
        if self.low >= self.high {
            return Err(LeapError::InvalidInput(
                "low must be < high".to_string(),
            ));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Deterministic RNG (splitmix64 + Fisher-Yates)
// ---------------------------------------------------------------------------

fn next_u64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn shuffle_deterministic(order: &mut [usize], seed: u64) {
    let mut s = seed;
    for i in (1..order.len()).rev() {
        let j = (next_u64(&mut s) % (i as u64 + 1)) as usize;
        order.swap(i, j);
    }
}

// ---------------------------------------------------------------------------
// Table assembly
// ---------------------------------------------------------------------------

struct BuiltRun {
    coded: Vec<f64>,
    is_center_point: bool,
    block: usize,
}

fn make_factors(k: usize, options: &FactorialOptions) -> Vec<DesignFactor> {
    (0..k)
        .map(|j| DesignFactor {
            name: format!("X{}", j + 1),
            units: Units(None),
            factor_type: FactorType::Continuous {
                low: options.low,
                high: options.high,
            },
        })
        .collect()
}

fn natural_value(coded: f64, low: f64, high: f64) -> CellValue {
    let half = (high - low) / 2.0;
    let mid = (high + low) / 2.0;
    CellValue::Float(mid + coded * half)
}

fn build_table(
    design_name: String,
    k: usize,
    runs: Vec<BuiltRun>,
    options: &FactorialOptions,
) -> Result<DesignTable, LeapError> {
    let n = runs.len();
    let mut order: Vec<usize> = (0..n).collect();
    if options.randomize {
        shuffle_deterministic(&mut order, options.seed);
    }
    let mut std_order = vec![0usize; n];
    let mut run_order = vec![0usize; n];
    for (i, &j) in order.iter().enumerate() {
        std_order[j] = j + 1;
        run_order[j] = i + 1;
    }
    let factors = make_factors(k, options);
    let runs: Vec<DesignRun> = runs
        .into_iter()
        .enumerate()
        .map(|(i, rb)| DesignRun {
            run_order: run_order[i],
            std_order: std_order[i],
            block: rb.block,
            is_center_point: rb.is_center_point,
            coded: rb.coded.clone(),
            natural: rb
                .coded
                .iter()
                .map(|&c| natural_value(c, options.low, options.high))
                .collect(),
        })
        .collect();
    Ok(DesignTable {
        design_name,
        factors,
        runs,
        seed: options.seed,
    })
}

/// Block assignment: block = binary expansion of the first log2(blocks)
/// factors' signs. Center points get block 0.
fn assign_blocks(coded: &[Vec<f64>], blocks: usize) -> Vec<usize> {
    if blocks <= 1 {
        return vec![0usize; coded.len()];
    }
    let nbits = blocks.trailing_zeros() as usize;
    coded
        .iter()
        .map(|run| {
            let mut b = 0usize;
            for j in 0..nbits {
                if run.len() > j && run[j] > 0.0 {
                    b |= 1 << j;
                }
            }
            b
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Full factorial
// ---------------------------------------------------------------------------

/// Full factorial 2^k design.
///
/// Runs are ±1 coded; natural values are mapped linearly from `low`/`high`.
/// `blocks` (power of 2) assigns blocks by the first log2(blocks) factors;
/// center points are appended after the replicated standard runs and get
/// block 0. Randomization is a deterministic splitmix64 Fisher–Yates of the
/// run order, seeded with `options.seed`.
pub fn full_factorial_2k(
    k: usize,
    options: &FactorialOptions,
) -> Result<DesignTable, LeapError> {
    if k == 0 || k > 20 {
        return Err(LeapError::InvalidInput(format!(
            "k must be in 1..=20, got {k}"
        )));
    }
    options.validate(k)?;
    let total = 1usize << k;
    let mut base: Vec<Vec<f64>> = Vec::with_capacity(total);
    for i in 0..total {
        // Binary reflected (Gray-like) code order.
        let bits = i ^ (i >> 1);
        let mut run = vec![0.0; k];
        for j in 0..k {
            let bit = (bits >> (k - 1 - j)) & 1;
            run[j] = if bit == 0 { -1.0 } else { 1.0 };
        }
        base.push(run);
    }
    // Expand replicates.
    let mut coded: Vec<Vec<f64>> = Vec::new();
    for _rep in 0..options.replicates {
        coded.extend(base.iter().cloned());
    }
    // Append center points.
    let n_center_start = coded.len();
    for _ in 0..options.center_points {
        coded.push(vec![0.0; k]);
    }
    let blocks = assign_blocks(&coded, options.blocks);
    let mut runs_vec = Vec::with_capacity(coded.len());
    for (i, c) in coded.into_iter().enumerate() {
        runs_vec.push(BuiltRun {
            coded: c,
            is_center_point: i >= n_center_start,
            block: blocks[i],
        });
    }
    build_table(format!("2^{k} factorial"), k, runs_vec, options)
}

// ---------------------------------------------------------------------------
// Fractional factorial
// ---------------------------------------------------------------------------

/// Defining relation / resolution of a fractional factorial design.
#[derive(Debug, Clone, PartialEq)]
pub struct DefiningRelation {
    /// Defining words (table letter indices), excluding identity. The identity
    /// word is excluded by construction; the identity word is implicit.
    pub words: Vec<Vec<usize>>,
    /// Resolution = smallest word length.
    pub resolution: usize,
    /// Human-readable label: "II", "III", "IV", "V", ...
    pub resolution_label: String,
    /// Human-readable defining relation strings, sorted and deduplicated.
    pub defining_words_text: Vec<String>,
}

fn word_text(word: &[usize]) -> String {
    let mut s = String::from("I=");
    for &i in word {
        s.push((b'A' + i as u8) as char);
    }
    s
}

fn resolution_label(res: usize) -> String {
    let roman = [
        "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X",
    ];
    if res == usize::MAX {
        "full".to_string()
    } else if res >= 1 && res < roman.len() {
        roman[res - 1].to_string()
    } else {
        format!("R{res}")
    }
}

/// Standard-style max-resolution generators for k=3..8, p=1..4.
///
/// Returns a list of `(dependent_letter, generator_word)` pairs where the
/// free factors are the first `k - p` letters, and each dependent letter's
/// value is the product of its generator word. Resolution and the exact
/// classification are computed numerically by [`defining_relation`].
fn standard_generators(
    k: usize,
    p: usize,
) -> Result<Vec<(usize, Vec<usize>)>, LeapError> {
    if k < 3 || k > 8 {
        return Err(LeapError::InvalidInput(format!(
            "fractional factorial k must be in 3..=8, got {k}"
        )));
    }
    if p < 1 || p > 4 || k - p < 1 {
        return Err(LeapError::InvalidInput(format!(
            "fractional factorial p must be in 1..=4 with k-p >= 1, got k={k} p={p}"
        )));
    }
    let free = k - p;
    let mk = |dependent: usize, word: &[usize]| -> Result<(usize, Vec<usize>), LeapError> {
        for &w in word {
            if w >= free {
                return Err(LeapError::InvalidInput(format!(
                    "generator word {word:?} references a dependent letter (free letters are 0..{free})"
                )));
            }
        }
        Ok((dependent, word.to_vec()))
    };
    let mut generators = Vec::with_capacity(p);
    match (k, p) {
        (3, 1) => generators.push(mk(2, &[0, 1])?),
        (3, 2) => {
            generators.push(mk(1, &[0])?);
            generators.push(mk(2, &[0])?);
        }
        (4, 1) => generators.push(mk(3, &[0, 1, 2])?),
        (4, 2) => {
            generators.push(mk(2, &[0, 1])?);
            generators.push(mk(3, &[0])?);
        }
        (4, 3) => {
            generators.push(mk(1, &[0])?);
            generators.push(mk(2, &[0])?);
            generators.push(mk(3, &[0])?);
        }
        (5, 1) => generators.push(mk(4, &[0, 1, 2, 3])?),
        (5, 2) => {
            generators.push(mk(3, &[0, 1])?);
            generators.push(mk(4, &[0, 2])?);
        }
        (5, 3) => {
            generators.push(mk(2, &[0, 1])?);
            generators.push(mk(3, &[0])?);
            generators.push(mk(4, &[1])?);
        }
        (5, 4) => {
            generators.push(mk(1, &[0])?);
            generators.push(mk(2, &[0])?);
            generators.push(mk(3, &[0])?);
            generators.push(mk(4, &[0])?);
        }
        (6, 1) => generators.push(mk(5, &[0, 1, 2, 3, 4])?),
        (6, 2) => {
            generators.push(mk(4, &[0, 1, 2])?);
            generators.push(mk(5, &[0, 2, 3])?);
        }
        (6, 3) => {
            generators.push(mk(3, &[0, 1])?);
            generators.push(mk(4, &[0, 2])?);
            generators.push(mk(5, &[1, 2])?);
        }
        (6, 4) => {
            generators.push(mk(2, &[0, 1])?);
            generators.push(mk(3, &[0])?);
            generators.push(mk(4, &[1])?);
            generators.push(mk(5, &[0, 1])?);
        }
        (7, 1) => generators.push(mk(6, &[0, 1, 2, 3, 4, 5])?),
        (7, 2) => {
            generators.push(mk(5, &[0, 1, 2])?);
            generators.push(mk(6, &[0, 3, 4])?);
        }
        (7, 3) => {
            generators.push(mk(4, &[0, 1])?);
            generators.push(mk(5, &[2, 3])?);
            generators.push(mk(6, &[0, 2])?);
        }
        (7, 4) => {
            generators.push(mk(3, &[0, 1])?);
            generators.push(mk(4, &[1, 2])?);
            generators.push(mk(5, &[0, 2])?);
            generators.push(mk(6, &[0, 1, 2])?);
        }
        (8, 1) => generators.push(mk(7, &[0, 1, 2, 3, 4, 5, 6])?),
        (8, 2) => {
            generators.push(mk(6, &[0, 1, 2])?);
            generators.push(mk(7, &[0, 3, 4])?);
        }
        (8, 3) => {
            generators.push(mk(5, &[0, 1, 2])?);
            generators.push(mk(6, &[3, 4])?);
            generators.push(mk(7, &[1, 2, 3])?);
        }
        (8, 4) => {
            generators.push(mk(4, &[0, 1])?);
            generators.push(mk(5, &[2, 3])?);
            generators.push(mk(6, &[0, 2])?);
            generators.push(mk(7, &[1, 3])?);
        }
        _ => {
            return Err(LeapError::InvalidInput(format!(
                "unsupported (k, p) = ({k}, {p})"
            )))
        }
    };
    Ok(generators)
}

/// Compute the defining relation for a fractional factorial design.
///
/// Each defining word is the symmetric difference (XOR) of a subset of the
/// generator words (each generator word = its defining letter + its free
/// letters). The identity word is excluded by construction.
pub fn defining_relation(k: usize, p: usize) -> Result<DefiningRelation, LeapError> {
    let generators = standard_generators(k, p)?;
    let n_gen = generators.len();
    let mut words: Vec<Vec<usize>> = Vec::with_capacity(1usize << n_gen);
    for mask in 1..(1usize << n_gen) {
        let mut used = vec![false; k];
        for (i, &(dependent, ref gword)) in generators.iter().enumerate() {
            if mask & (1 << i) != 0 {
                for &c in gword {
                    used[c] = !used[c];
                }
                used[dependent] = !used[dependent];
            }
        }
        let letters: Vec<usize> = (0..k).filter(|&j| used[j]).collect();
        if !letters.is_empty() {
            words.push(letters);
        }
    }
    let resolution = words.iter().map(|w| w.len()).min().unwrap_or(usize::MAX);
    let defining_words_text: Vec<String> = {
        let mut v: Vec<String> = words.iter().map(|w| word_text(w)).collect();
        v.sort();
        v
    };
    Ok(DefiningRelation {
        words,
        resolution,
        resolution_label: resolution_label(resolution),
        defining_words_text,
    })
}

/// Build the fractional factorial design: 2^(k-p) runs.
///
/// Same `options` semantics as [`full_factorial_2k`]. Free factors are the
/// first `k - p` letters; dependent letters are computed sequentially in
/// letter order.
pub fn fractional_factorial_2kp(
    k: usize,
    p: usize,
    options: &FactorialOptions,
) -> Result<DesignTable, LeapError> {
    options.validate(k)?;
    let generators = standard_generators(k, p)?;
    let free = k - p;
    let total_runs = 1usize << free;
    let mut base: Vec<Vec<f64>> = Vec::with_capacity(total_runs);
    for i in 0..total_runs {
        let bits = i ^ (i >> 1);
        let mut run = vec![0.0; k];
        for j in 0..free {
            let bit = (bits >> (free - 1 - j)) & 1;
            run[j] = if bit == 0 { -1.0 } else { 1.0 };
        }
        for &(dependent, ref word) in &generators {
            let mut v = 1.0f64;
            for &w in word {
                v *= run[w];
            }
            run[dependent] = v;
        }
        base.push(run);
    }
    // Replicates.
    let mut coded: Vec<Vec<f64>> = Vec::new();
    for _rep in 0..options.replicates {
        coded.extend(base.iter().cloned());
    }
    // Center points appended once (not per replication).
    let n_center_start = coded.len();
    for _ in 0..options.center_points {
        coded.push(vec![0.0; k]);
    }
    let blocks = assign_blocks(&coded, options.blocks);
    let runs_vec: Vec<BuiltRun> = coded
        .into_iter()
        .enumerate()
        .map(|(i, c)| BuiltRun {
            coded: c,
            is_center_point: i >= n_center_start,
            block: blocks[i],
        })
        .collect();
    build_table(
        format!("2^({k}-{p}) factorial"),
        k,
        runs_vec,
        options,
    )
}

// ---------------------------------------------------------------------------
// Plackett-Burman (N = 12, 20) — Hadamard-based
// ---------------------------------------------------------------------------

/// 12x12 Hadamard with first column = all +1 (DC). Verified offline by the
/// one-time generation script (column sums and pairwise orthogonality asserted
/// in the unit tests).
const H12: [[i8; 12]; 12] = [
    [1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    [1, -1, -1, -1, -1, -1, -1, 1, 1, 1, 1, 1],
    [1, -1, -1, -1, 1, 1, 1, -1, -1, -1, 1, 1],
    [1, -1, -1, 1, -1, 1, 1, -1, 1, 1, -1, -1],
    [1, -1, 1, -1, 1, -1, 1, 1, -1, 1, -1, -1],
    [1, -1, 1, 1, -1, 1, -1, 1, -1, -1, -1, 1],
    [1, -1, 1, 1, 1, -1, -1, -1, 1, -1, 1, -1],
    [1, 1, -1, -1, 1, 1, -1, 1, 1, -1, -1, -1],
    [1, 1, -1, 1, -1, -1, 1, 1, -1, -1, 1, -1],
    [1, 1, -1, 1, 1, -1, -1, -1, -1, 1, -1, 1],
    [1, 1, 1, -1, -1, -1, 1, -1, 1, -1, -1, 1],
    [1, 1, 1, -1, -1, 1, -1, -1, -1, 1, 1, -1],
];

/// 20x20 Hadamard with first column = all +1 (DC). Verified offline.
const H20: [[i8; 20]; 20] = [
    [1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    [1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    [1, -1, -1, -1, -1, -1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1, 1, 1, 1, 1],
    [1, -1, -1, -1, 1, 1, -1, -1, 1, 1, 1, -1, -1, 1, 1, 1, -1, -1, -1, 1],
    [1, -1, -1, -1, 1, 1, 1, 1, -1, -1, 1, 1, 1, -1, -1, 1, -1, -1, 1, -1],
    [1, -1, -1, 1, -1, -1, 1, 1, 1, 1, -1, 1, 1, 1, 1, -1, -1, -1, -1, -1],
    [1, -1, 1, -1, 1, 1, -1, -1, 1, 1, -1, 1, 1, -1, -1, -1, 1, 1, -1, -1],
    [1, -1, 1, 1, -1, 1, -1, 1, -1, -1, 1, -1, 1, -1, 1, -1, -1, 1, -1, 1],
    [1, -1, 1, 1, -1, 1, -1, 1, -1, 1, -1, -1, -1, 1, -1, 1, 1, -1, 1, -1],
    [1, -1, 1, 1, 1, -1, 1, -1, -1, -1, 1, 1, -1, 1, -1, -1, 1, -1, -1, 1],
    [1, -1, 1, 1, 1, -1, 1, -1, 1, -1, -1, -1, -1, -1, 1, 1, -1, 1, 1, -1],
    [1, 1, -1, -1, 1, 1, 1, 1, -1, -1, -1, -1, -1, 1, 1, -1, 1, 1, -1, -1],
    [1, 1, -1, 1, -1, 1, -1, -1, 1, -1, 1, 1, -1, -1, 1, -1, 1, -1, 1, -1],
    [1, 1, -1, 1, -1, 1, 1, -1, -1, 1, -1, 1, -1, -1, -1, 1, -1, 1, -1, 1],
    [1, 1, -1, 1, 1, -1, -1, -1, -1, 1, 1, -1, 1, 1, -1, -1, -1, 1, 1, -1],
    [1, 1, -1, 1, 1, -1, -1, 1, 1, -1, -1, -1, 1, -1, -1, 1, 1, -1, -1, 1],
    [1, 1, 1, -1, -1, -1, -1, 1, 1, -1, 1, 1, -1, 1, -1, 1, -1, 1, -1, -1],
    [1, 1, 1, -1, -1, -1, 1, -1, -1, 1, 1, -1, 1, -1, 1, 1, 1, -1, -1, -1],
    [1, 1, 1, -1, -1, 1, 1, -1, 1, -1, -1, -1, 1, 1, -1, -1, -1, -1, 1, 1],
    [1, 1, 1, -1, 1, -1, -1, 1, -1, 1, -1, 1, -1, -1, 1, -1, -1, -1, 1, 1],
];

/// Plackett-Burman screening designs (Hadamard-based).
///
/// `n` is the number of runs (12 or 20). `factors` selects the first
/// `factors` factor columns (up to 11 for N=12 and up to 19 for N=20):
/// rows are runs, the first column of the Hadamard matrix is the DC column and
/// is not a factor. Every column sums to zero and columns are mutually
/// orthogonal. No replication, center points, or blocking are defined by
/// Plackett-Burman; run order equals generation order.
pub fn plackett_burman(n: usize, factors: usize) -> Result<DesignTable, LeapError> {
    let (hadamard, max_factors) = match n {
        12 => (H12.iter().map(|r| r.to_vec()).collect::<Vec<Vec<i8>>>(), 11usize),
        20 => (H20.iter().map(|r| r.to_vec()).collect::<Vec<Vec<i8>>>(), 19usize),
        _ => {
            return Err(LeapError::InvalidInput(format!(
                "Plackett-Burman supports n=12 or n=20 runs, got {n}"
            )))
        }
    };
    if factors == 0 || factors > max_factors {
        return Err(LeapError::InvalidInput(format!(
            "factors must be in 1..={max_factors}, got {factors}"
        )));
    }
    let mut runs = Vec::with_capacity(n);
    for i in 0..n {
        let mut coded = Vec::with_capacity(factors);
        let mut natural = Vec::with_capacity(factors);
        for j in 1..=factors {
            let coded_val = hadamard[i][j] as f64;
            coded.push(coded_val);
            natural.push(CellValue::Float(coded_val));
        }
        runs.push(DesignRun {
            run_order: i + 1,
            std_order: i + 1,
            block: 0,
            is_center_point: false,
            coded,
            natural,
        });
    }
    let factors_vec: Vec<DesignFactor> = (0..factors)
        .map(|j| DesignFactor {
            name: format!("X{}", j + 1),
            units: Units(None),
            factor_type: FactorType::Continuous {
                low: -1.0,
                high: 1.0,
            },
        })
        .collect();
    Ok(DesignTable {
        design_name: format!("Plackett-Burman N={n}"),
        factors: factors_vec,
        runs,
        seed: 0,
    })
}

// ---------------------------------------------------------------------------
// Alias matrix
// ---------------------------------------------------------------------------

/// Exact alias (confounding) matrix between two term sets.
#[derive(Debug, Clone, PartialEq)]
pub struct AliasMatrix {
    /// `coefficients[i][j]` = coefficient of x2 column j expressed as a
    /// linear combination of x1 columns:
    /// `x2[j] ~ sum_i coefficients[i][j] * x1[i]`.
    pub coefficients: Vec<Vec<f64>>,
    /// Human-readable chains, one per x2 column, e.g. `AB ≡ C`.
    pub chains: Vec<String>,
    /// Effective rank of the X1 side used.
    pub x1_rank: usize,
}

/// Compute the exact confounding matrix C = (X1'X1)^{-1} X1'X2.
///
/// `x1` and `x2` are column-major term sets (each column has length `n`). The
/// solve uses a Householder QR (faer) with explicit rank checking; rank-deficient
/// X1 is a structured error.
pub fn alias_matrix(
    x1: &[Vec<f64>],
    x2: &[Vec<f64>],
    x1_names: &[String],
    x2_names: &[String],
) -> Result<AliasMatrix, LeapError> {
    if x1.is_empty() {
        return Err(LeapError::InvalidInput(
            "x1 must contain at least one column".to_string(),
        ));
    }
    if x1_names.len() != x1.len() {
        return Err(LeapError::InvalidInput(format!(
            "x1_names length {} != x1 columns {}",
            x1_names.len(),
            x1.len()
        )));
    }
    if x2_names.len() != x2.len() {
        return Err(LeapError::InvalidInput(format!(
            "x2_names length {} != x2 columns {}",
            x2_names.len(),
            x2.len()
        )));
    }
    let n = x1[0].len();
    if n == 0 {
        return Err(LeapError::InvalidInput("empty X1".to_string()));
    }
    if x1.iter().any(|c| c.len() != n) {
        return Err(LeapError::InvalidInput(
            "x1 columns must have equal length".to_string(),
        ));
    }
    if x2.iter().any(|c| c.len() != n) {
        return Err(LeapError::InvalidInput(
            "x2 columns must have equal length".to_string(),
        ));
    }
    if x1.iter().any(|c| c.iter().any(|v| !v.is_finite()))
        || x2.iter().any(|c| c.iter().any(|v| !v.is_finite()))
    {
        return Err(LeapError::InvalidInput(
            "non-finite entries in X1/X2".to_string(),
        ));
    }
    let i_params = x1.len();
    let j_params = x2.len();

    // QR of X1 (n x I).
    let blocksize = qr_factor::recommended_blocksize::<f64>(n, i_params);
    let mut mem = MemBuffer::new(StackReq::any_of(&[
        qr_factor::qr_in_place_scratch::<f64>(n, i_params, blocksize, Par::Seq, Default::default()),
    ]));
    let mut stack = MemStack::new(&mut mem);
    let mut qr = Mat::from_fn(n, i_params, |i, j| x1[j][i]);
    let mut h_factor = Mat::zeros(blocksize, i_params);
    qr_factor::qr_in_place(
        qr.as_mut(),
        h_factor.as_mut(),
        Par::Seq,
        stack.rb_mut(),
        Default::default(),
    );
    let mut diag_r: Vec<f64> = Vec::with_capacity(i_params);
    for i in 0..i_params {
        diag_r.push(qr[(i, i)].abs());
    }
    let s_max = diag_r.iter().copied().fold(0.0f64, f64::max);
    if s_max <= 0.0 {
        return Err(LeapError::Numerical(
            "zero-rank X1 design matrix".to_string(),
        ));
    }
    let tol_rank = f64::EPSILON * (n.max(i_params) as f64) * s_max;
    let eff_rank = diag_r.iter().filter(|&&d| d > tol_rank).count();
    if eff_rank < i_params {
        return Err(LeapError::Numerical(format!(
            "rank-deficient X1 design matrix: effective rank {} < {} parameters",
            eff_rank, i_params
        )));
    }

    // Invert R (upper triangular).
    let mut r_upper = Mat::zeros(i_params, i_params);
    for i in 0..i_params {
        for j in 0..i_params {
            r_upper[(i, j)] = qr[(i, j)];
        }
    }
    let mut r_inv = Mat::zeros(i_params, i_params);
    triangular_inverse::invert_upper_triangular(
        r_inv.as_mut(),
        r_upper.as_ref().split_at_row(i_params).0,
        Par::Seq,
    );

    // H = X1' X2 (I x J).
    let mut h = vec![vec![0.0f64; j_params]; i_params];
    for (a, xcol) in x1.iter().enumerate() {
        for (b, ycol) in x2.iter().enumerate() {
            let mut acc = 0.0;
            for i in 0..n {
                acc += xcol[i] * ycol[i];
            }
            h[a][b] = acc;
        }
    }

    // Solve (X1'X1) u = h_j for each column j; G = R'R, so
    // u = R^{-1} (R^{-T} h).
    let mut coefficients = vec![vec![0.0f64; j_params]; i_params];
    for j in 0..j_params {
        // y = R^{-T} h (y_i = sum_{k<=i} r_inv[k][i] * h[k])
        let mut ut = vec![0.0f64; i_params];
        for i in 0..i_params {
            let mut acc = 0.0;
            for k in 0..=i {
                acc += r_inv[(k, i)] * h[k][j];
            }
            ut[i] = acc;
        }
        // u = R^{-1} ut (u_i = sum_{k>=i} r_inv[i][k] * ut[k])
        for i in 0..i_params {
            let mut acc = 0.0;
            for k in i..i_params {
                acc += r_inv[(i, k)] * ut[k];
            }
            coefficients[i][j] = acc;
        }
    }

    // Human-readable alias chains: collect contributing x1 columns.
    let tol = 0.5;
    let mut chains = Vec::with_capacity(j_params);
    for j in 0..j_params {
        let mut aliases: Vec<String> = Vec::new();
        for i in 0..i_params {
            if coefficients[i][j].abs() >= tol {
                aliases.push(x1_names[i].clone());
            }
        }
        if aliases.is_empty() {
            chains.push(format!("{} ≡ (unconfounded)", x2_names[j]));
        } else {
            chains.push(format!("{} ≡ {}", x2_names[j], aliases.join("+")));
        }
    }

    Ok(AliasMatrix {
        coefficients,
        chains,
        x1_rank: eff_rank,
    })
}

/// Build the main-effects columns of a design plus all interaction terms of
/// order 2..=`max_order` (capped at the design's factor count). Returns
/// `(mains, interactions)`; each entry is `(name, column)`.
pub fn alias_terms(
    design: &DesignTable,
    max_order: usize,
) -> (Vec<(String, Vec<f64>)>, Vec<(String, Vec<f64>)>) {
    let n = design.runs.len();
    let k = design.factors.len();
    let coded_of: Vec<Vec<f64>> = design.runs.iter().map(|r| r.coded.clone()).collect();
    let letters: Vec<String> = (0..k)
        .map(|j| ((b'A' + j as u8) as char).to_string())
        .collect();
    let mut mains: Vec<(String, Vec<f64>)> = Vec::with_capacity(k);
    for j in 0..k {
        let mut col = vec![0.0; n];
        for (i, run) in coded_of.iter().enumerate() {
            col[i] = run[j];
        }
        mains.push((letters[j].clone(), col));
    }
    let mut interactions: Vec<(String, Vec<f64>)> = Vec::new();
    let max_order = max_order.min(k);
    for order in 2..=max_order {
        // Combos of `order` factors, strictly increasing indices.
        let mut stack: Vec<(usize, usize, Vec<usize>)> = vec![(0, 0, Vec::new())];
        while let Some((start, count, combo)) = stack.pop() {
            if count == order {
                let name: String = combo.iter().map(|&j| letters[j].clone()).collect();
                let mut col = vec![0.0; n];
                for (i, run) in coded_of.iter().enumerate() {
                    let mut v = 1.0;
                    for &j in &combo {
                        v *= run[j];
                    }
                    col[i] = v;
                }
                interactions.push((name, col));
                continue;
            }
            for j in start..k {
                let mut new_combo = combo.clone();
                new_combo.push(j);
                stack.push((j + 1, count + 1, new_combo));
            }
        }
    }
    (mains, interactions)
}

// ---------------------------------------------------------------------------
// Lenth PSE / standardized effects
// ---------------------------------------------------------------------------

/// Result of the standardized-effects analysis.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectsResult {
    /// Effects (mean high − mean low), one per factor. Center points and rows
    /// excluded by `selection` are excluded from the estimate.
    pub effects: Vec<f64>,
    /// Lenth's PSE: sqrt(mean of squared effects).
    pub pseudo_se: f64,
    /// Standardized effects z_i = effect_i / PSE.
    pub standardized_effects: Vec<f64>,
    /// Factors with |z_i| > threshold.
    pub active: Vec<usize>,
    /// Number of factorial rows used.
    pub n_used: usize,
}

/// Estimate effects and standardized effects for the given design, with
/// Lenth's PSE. Only factorial rows (not center points) are used; center points
/// remain in the table but are excluded from the effect sums.
pub fn lenth_effects(
    design: &DesignTable,
    y: &[f64],
    selection: Option<&[bool]>,
    threshold: f64,
) -> Result<EffectsResult, LeapError> {
    let k = design.factors.len();
    if k == 0 {
        return Err(LeapError::InvalidInput(
            "design has no factors".to_string(),
        ));
    }
    if y.len() != design.runs.len() {
        return Err(LeapError::InvalidInput(format!(
            "y length {} != runs {}",
            y.len(),
            design.runs.len()
        )));
    }
    if let Some(s) = selection {
        if s.len() != y.len() {
            return Err(LeapError::InvalidInput(format!(
                "selection length {} != runs {}",
                s.len(),
                y.len()
            )));
        }
    }
    let n_rows = design.runs.len();
    let mut uses_row = vec![false; n_rows];
    for i in 0..n_rows {
        let run = &design.runs[i];
        if run.is_center_point {
            continue;
        }
        let selected = selection.map(|s| s[i]).unwrap_or(true);
        if !selected || !y[i].is_finite() {
            continue;
        }
        uses_row[i] = true;
    }
    if uses_row.iter().all(|&u| !u) {
        return Err(LeapError::InsufficientData(
            "no eligible rows for effect estimation".to_string(),
        ));
    }
    let mut effects = Vec::with_capacity(k);
    for j in 0..k {
        let (mut hi_sum, mut hi_n, mut lo_sum, mut lo_n) = (0.0, 0usize, 0.0, 0usize);
        for i in 0..n_rows {
            if !uses_row[i] {
                continue;
            }
            let c = design.runs[i].coded[j];
            if c > 0.0 {
                hi_sum += y[i];
                hi_n += 1;
            } else if c < 0.0 {
                lo_sum += y[i];
                lo_n += 1;
            }
        }
        if hi_n == 0 || lo_n == 0 {
            effects.push(0.0);
            continue;
        }
        effects.push(hi_sum / hi_n as f64 - lo_sum / lo_n as f64);
    }
    let n_used = uses_row.iter().filter(|&&u| u).count();
    let m = k.max(1);
    let mean_sq = effects.iter().map(|e| e * e).sum::<f64>() / m as f64;
    let pse = mean_sq.sqrt();
    let standardized: Vec<f64> = if pse > 0.0 {
        effects.iter().map(|e| e / pse).collect()
    } else {
        vec![0.0; k]
    };
    let active: Vec<usize> = standardized
        .iter()
        .enumerate()
        .filter(|&(_, &z)| z.abs() > threshold)
        .map(|(i, _)| i)
        .collect();
    Ok(EffectsResult {
        effects,
        pseudo_se: pse,
        standardized_effects: standardized,
        active,
        n_used,
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // ---- helpers ----
    fn assert_ortho(cols: &[Vec<f64>], tol: f64) {
        if cols.is_empty() {
            return;
        }
        let n = cols[0].len();
        for a in 0..cols.len() {
            let mut norm = 0.0;
            for v in &cols[a] {
                norm += v * v;
            }
            assert!((norm - n as f64).abs() < tol, "norm off: {norm} vs {n}");
            for b in 0..cols.len() {
                if a == b {
                    continue;
                }
                let mut dot = 0.0;
                for i in 0..n {
                    dot += cols[a][i] * cols[b][i];
                }
                assert!(dot.abs() < tol, "cols {a},{b} dot = {dot}");
            }
        }
    }

    fn factor_cols(design: &DesignTable) -> Vec<Vec<f64>> {
        let k = design.factors.len();
        let mut cols = vec![Vec::new(); k];
        for run in &design.runs {
            if run.is_center_point {
                continue;
            }
            for j in 0..k {
                cols[j].push(run.coded[j]);
            }
        }
        cols
    }

    // ---- full factorial ----
    #[test]
    fn full_factorial_2k_shape_and_orthogonality() {
        let table = full_factorial_2k(3, &FactorialOptions::default()).unwrap();
        assert_eq!(table.runs.len(), 8);
        assert_eq!(table.factors.len(), 3);
        assert_ortho(&factor_cols(&table), 1e-9);
        for run in &table.runs {
            assert!(run.coded.iter().all(|&c| c == -1.0 || c == 1.0));
            assert!(!run.is_center_point);
        }
    }

    #[test]
    fn full_factorial_2k_replicates_and_center() {
        let mut opts = FactorialOptions::default();
        opts.replicates = 2;
        opts.center_points = 3;
        let table = full_factorial_2k(3, &opts).unwrap();
        assert_eq!(table.runs.len(), 16 + 3);
        assert_eq!(table.runs.iter().filter(|r| r.is_center_point).count(), 3);
        let center = table
            .runs
            .iter()
            .find(|r| r.is_center_point)
            .unwrap();
        assert!(center.coded.iter().all(|&c| c == 0.0));
        // Natural values: coded 0 -> midpoint (0.0 for [-1, 1]).
        assert!(matches!(
            center.natural[0],
            CellValue::Float(v) if (v - 0.0).abs() < 1e-12
        ));
        // Center points get block 0.
        assert_eq!(center.block, 0);
    }

    #[test]
    fn full_factorial_2k_blocking() {
        let mut opts = FactorialOptions::default();
        opts.blocks = 2;
        let table = full_factorial_2k(3, &opts).unwrap();
        for run in &table.runs {
            let expected = if run.coded[0] > 0.0 { 1 } else { 0 };
            assert_eq!(run.block, expected);
        }
        let mut opts = FactorialOptions::default();
        opts.blocks = 4;
        let table = full_factorial_2k(3, &opts).unwrap();
        for run in &table.runs {
            let expected = (run.coded[0] > 0.0) as usize
                | ((run.coded[1] > 0.0) as usize) << 1;
            assert_eq!(run.block, expected);
        }
    }

    #[test]
    fn full_factorial_2k_randomized_deterministic() {
        let mut opts = FactorialOptions::default();
        opts.randomize = true;
        opts.seed = 42;
        let t1 = full_factorial_2k(4, &opts).unwrap();
        let t2 = full_factorial_2k(4, &opts).unwrap();
        assert_eq!(
            t1.runs.iter().map(|r| r.run_order).collect::<Vec<_>>(),
            t2.runs.iter().map(|r| r.run_order).collect::<Vec<_>>()
        );
        let mut opts2 = FactorialOptions::default();
        opts2.randomize = true;
        opts2.seed = 99;
        let t3 = full_factorial_2k(4, &opts2).unwrap();
        let order_1: Vec<usize> = t1.runs.iter().map(|r| r.run_order).collect();
        let order_2: Vec<usize> = t3.runs.iter().map(|r| r.run_order).collect();
        let mut a = order_1.clone();
        let mut b = order_2.clone();
        a.sort();
        b.sort();
        assert_eq!(a, b);
        assert_eq!(a, (1..=16usize).collect::<Vec<usize>>());
    }

    #[test]
    fn full_factorial_2k_natural_values() {
        let mut opts = FactorialOptions::default();
        opts.low = 20.0;
        opts.high = 80.0;
        let table = full_factorial_2k(2, &opts).unwrap();
        let mut values = Vec::new();
        for run in &table.runs {
            for v in &run.natural {
                if let CellValue::Float(x) = v {
                    values.push(*x);
                }
            }
        }
        assert!(values.iter().any(|&v| (v - 20.0).abs() < 1e-9));
        assert!(values.iter().any(|&v| (v - 80.0).abs() < 1e-9));
    }

    // ---- fractional factorial ----
    #[test]
    fn fractional_factorial_defining_relation_resolution() {
        for k in 3..=8usize {
            let d = defining_relation(k, 1).unwrap();
            assert_eq!(d.resolution, k, "k={k}");
            assert_eq!(d.resolution_label, resolution_label(k));
        }
        assert_eq!(defining_relation(4, 2).unwrap().resolution_label, "II");
        assert_eq!(defining_relation(5, 2).unwrap().resolution_label, "III");
        assert_eq!(defining_relation(6, 2).unwrap().resolution_label, "IV");
        assert_eq!(defining_relation(7, 2).unwrap().resolution_label, "IV");
        assert_eq!(defining_relation(8, 2).unwrap().resolution_label, "IV");
        assert_eq!(defining_relation(6, 3).unwrap().resolution_label, "III");
        assert_eq!(defining_relation(7, 3).unwrap().resolution_label, "III");
        assert_eq!(defining_relation(8, 3).unwrap().resolution_label, "III");
        assert_eq!(defining_relation(5, 4).unwrap().resolution_label, "II");
        assert_eq!(defining_relation(6, 4).unwrap().resolution_label, "II");
        assert_eq!(defining_relation(7, 4).unwrap().resolution_label, "III");
        assert_eq!(defining_relation(8, 4).unwrap().resolution_label, "III");
    }

    #[test]
    fn fractional_factorial_runs_and_orthogonality() {
        for k in 3..=8usize {
            for p in 1..=4usize {
                if p > k || k - p < 1 {
                    continue;
                }
                let d = defining_relation(k, p).unwrap();
                let table =
                    fractional_factorial_2kp(k, p, &FactorialOptions::default()).unwrap();
                assert_eq!(table.runs.len(), 1usize << (k - p));
                // All columns are ±1.
                assert!(table
                    .runs
                    .iter()
                    .all(|r| r.coded.iter().all(|&c| c == -1.0 || c == 1.0)));
                // Resolution >= 3 designs have orthogonal main-effect columns.
                if d.resolution >= 3 {
                    assert_ortho(&factor_cols(&table), 1e-9);
                }
            }
        }
    }

    #[test]
    fn fractional_factorial_defining_relation_strings() {
        let d = defining_relation(3, 1).unwrap();
        assert!(d.words.iter().any(|w| w == &vec![0usize, 1, 2]));
        assert!(d.defining_words_text.iter().any(|t| t == "I=ABC"));
        let d = defining_relation(6, 2).unwrap();
        assert!(d.defining_words_text.iter().any(|t| t == "I=ABCE"));
        assert!(d.defining_words_text.iter().any(|t| t == "I=ACDF"));
    }

    #[test]
    fn fractional_factorial_alias_chains() {
        // k=3, p=1: I=ABC → AB ≡ C, AC ≡ B, BC ≡ A.
        let table = fractional_factorial_2kp(3, 1, &FactorialOptions::default()).unwrap();
        let (mains, interactions) = alias_terms(&table, 2);
        let x1: Vec<Vec<f64>> = mains.iter().map(|(_, c)| c.clone()).collect();
        let x1_names: Vec<String> = mains.iter().map(|(n, _)| n.clone()).collect();
        let x2: Vec<Vec<f64>> = interactions.iter().map(|(_, c)| c.clone()).collect();
        let x2_names: Vec<String> = interactions.iter().map(|(n, _)| n.clone()).collect();
        let am = alias_matrix(&x1, &x2, &x1_names, &x2_names).unwrap();
        let chain = |name: &str| -> String {
            let j = x2_names.iter().position(|n| n == name).unwrap();
            am.chains[j].clone()
        };
        assert_eq!(chain("AB"), "AB ≡ C");
        assert_eq!(chain("AC"), "AC ≡ B");
        assert_eq!(chain("BC"), "BC ≡ A");
        let j = x2_names.iter().position(|n| n == "AB").unwrap();
        let c_idx = x1_names.iter().position(|n| n == "C").unwrap();
        assert!((am.coefficients[c_idx][j] - 1.0).abs() < 1e-9);
        // k=5, p=2: I=ABD, ACE → AB ≡ D, AC ≡ E.
        let table = fractional_factorial_2kp(5, 2, &FactorialOptions::default()).unwrap();
        let (mains, interactions) = alias_terms(&table, 2);
        let x1: Vec<Vec<f64>> = mains.iter().map(|(_, c)| c.clone()).collect();
        let x1_names: Vec<String> = mains.iter().map(|(n, _)| n.clone()).collect();
        let x2: Vec<Vec<f64>> = interactions.iter().map(|(_, c)| c.clone()).collect();
        let x2_names: Vec<String> = interactions.iter().map(|(n, _)| n.clone()).collect();
        let am = alias_matrix(&x1, &x2, &x1_names, &x2_names).unwrap();
        let d_idx = x1_names.iter().position(|n| n == "D").unwrap();
        let ab_j = x2_names.iter().position(|n| n == "AB").unwrap();
        assert!((am.coefficients[d_idx][ab_j] - 1.0).abs() < 1e-9);
        assert!(am.chains[ab_j].contains("D"));
        let e_idx = x1_names.iter().position(|n| n == "E").unwrap();
        let ac_j = x2_names.iter().position(|n| n == "AC").unwrap();
        assert!((am.coefficients[e_idx][ac_j] - 1.0).abs() < 1e-9);
        assert!(am.chains[ac_j].contains("E"));
    }

    // ---- Plackett-Burman ----
    #[test]
    fn plackett_burman_orthogonality() {
        for (n, max_factors) in &[(12usize, 11usize), (20usize, 19usize)] {
            let t = plackett_burman(*n, *max_factors).unwrap();
            assert_eq!(t.runs.len(), *n);
            assert_eq!(t.factors.len(), *max_factors);
            let cols = factor_cols(&t);
            for col in &cols {
                let s: f64 = col.iter().sum();
                assert!(s.abs() < 1e-9, "column sum {s}");
            }
            assert_ortho(&cols, 1e-9);
        }
    }

    #[test]
    fn plackett_burman_factor_restriction() {
        let t = plackett_burman(12, 5).unwrap();
        assert_eq!(t.factors.len(), 5);
        assert_eq!(t.runs.len(), 12);
        let err = plackett_burman(12, 12).unwrap_err();
        assert!(err.to_string().contains("1..=11"));
        let err = plackett_burman(13, 2).unwrap_err();
        assert!(err.to_string().contains("12 or n=20"));
    }

    // ---- alias matrix ----
    #[test]
    fn alias_matrix_matches_explicit_solve() {
        let table = full_factorial_2k(3, &FactorialOptions::default()).unwrap();
        let (mains, interactions) = alias_terms(&table, 2);
        let x1: Vec<Vec<f64>> = mains.iter().map(|(_, c)| c.clone()).collect();
        let x1_names: Vec<String> = mains.iter().map(|(n, _)| n.clone()).collect();
        let x2: Vec<Vec<f64>> = interactions.iter().map(|(_, c)| c.clone()).collect();
        let x2_names: Vec<String> = interactions.iter().map(|(n, _)| n.clone()).collect();
        let am = alias_matrix(&x1, &x2, &x1_names, &x2_names).unwrap();
        // Full factorial: interactions orthogonal to mains → ~0 coefficients.
        for row in &am.coefficients {
            for &v in row {
                assert!(v.abs() < 1e-9);
            }
        }
        assert!(am.chains.iter().all(|c| c.contains("unconfounded")));
    }

    #[test]
    fn alias_matrix_known_solution_synthetic() {
        let n = 8usize;
        let x1 = vec![
            (0..n).map(|_| 1.0).collect::<Vec<f64>>(),
            (0..n).map(|i| if i % 2 == 0 { 1.0 } else { -1.0 }).collect::<Vec<f64>>(),
        ];
        let x2 = vec![
            (0..n).map(|_| 1.0).collect::<Vec<f64>>(),
            (0..n).map(|i| if i % 2 == 0 { 2.0 } else { -2.0 }).collect::<Vec<f64>>(),
        ];
        let am = alias_matrix(
            &x1,
            &x2,
            &vec!["a".to_string(), "b".to_string()],
            &vec!["x".to_string(), "y".to_string()],
        )
        .unwrap();
        assert!((am.coefficients[0][0] - 1.0).abs() < 1e-9);
        assert!(am.coefficients[1][0].abs() < 1e-9);
        assert!((am.coefficients[1][1] - 2.0).abs() < 1e-9);
        assert!(am.coefficients[0][1].abs() < 1e-9);
    }

    // ---- Lenth effects ----
    #[test]
    fn lenth_effects_known_effects() {
        let table = full_factorial_2k(3, &FactorialOptions::default()).unwrap();
        let mut y = Vec::new();
        for run in &table.runs {
            let a = run.coded[0];
            let b = run.coded[1];
            let c = run.coded[2];
            y.push(5.0 * a + 4.0 * b + 1.0 * c);
        }
        let res = lenth_effects(&table, &y, None, 1.0).unwrap();
        assert!((res.effects[0] - 10.0).abs() < 1e-9);
        assert!((res.effects[1] - 8.0).abs() < 1e-9);
        assert!((res.effects[2] - 2.0).abs() < 1e-9);
        assert_eq!(res.n_used, 8);
        // PSE = sqrt((100+64+4)/3) = sqrt(56).
        assert!((res.pseudo_se - 56.0f64.sqrt()).abs() < 1e-9);
        assert!(res.active.contains(&0));
        assert!(res.active.contains(&1));
        assert!(!res.active.contains(&2));
    }

    #[test]
    fn lenth_effects_selection_and_center_points() {
        let mut opts = FactorialOptions::default();
        opts.center_points = 2;
        let table = full_factorial_2k(2, &opts).unwrap();
        let mut y = vec![0.0; table.runs.len()];
        for (i, run) in table.runs.iter().enumerate() {
            if !run.is_center_point {
                y[i] = run.coded[0] * 3.0;
            }
        }
        let res = lenth_effects(&table, &y, None, 2.0).unwrap();
        assert_eq!(res.n_used, 4);
        assert!((res.effects[0] - 6.0).abs() < 1e-9);
    }

    #[test]
    fn alias_terms_helper_counts() {
        let table = full_factorial_2k(3, &FactorialOptions::default()).unwrap();
        let (mains, interactions) = alias_terms(&table, 2);
        assert_eq!(mains.len(), 3);
        assert_eq!(interactions.len(), 3);
        let names: Vec<&str> = interactions.iter().map(|(n, _)| n.as_str()).collect();
        assert!(names.contains(&"AB"));
        assert!(names.contains(&"BC"));
        assert!(names.contains(&"AC"));
    }

    #[test]
    fn build_table_orders_are_consistent() {
        let table = full_factorial_2k(4, &FactorialOptions::default()).unwrap();
        let mut std: Vec<usize> = table.runs.iter().map(|r| r.std_order).collect();
        std.sort();
        assert_eq!(std, (1..=16usize).collect::<Vec<usize>>());
        let mut run: Vec<usize> = table.runs.iter().map(|r| r.run_order).collect();
        run.sort();
        assert_eq!(run, (1..=16usize).collect::<Vec<usize>>());
    }
}
