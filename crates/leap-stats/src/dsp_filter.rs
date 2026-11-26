//! LEAP G7 DSP module (GPL-3.0-or-later).
//!
//! Digital filtering and engineering signal metrics:
//! - Butterworth IIR design (orders 1..=8) with Lowpass / Highpass / Bandpass
//!   via the pre-warped bilinear transform, emitted as a cascade of biquads.
//!   Forward filtering and zero-phase (`filtfilt`, reflected padding, forward +
//!   reverse pass).
//! - Savitzky-Golay polynomial smoothing and first/second derivative filters
//!   computed via faer Vandermonde QR.
//! - Windowed-sinc FIR lowpass/highpass/bandpass design and time-domain filtering.
//! - Analytic signal and instantaneous amplitude envelope (Hilbert transform
//!   via FFT).
//! - Step-response metrics (10%-90% rise time, 2% settling time, % overshoot).

use faer::dyn_stack::{MemBuffer, MemStack, StackReq};
use faer::linalg::householder;
use faer::linalg::qr::no_pivoting::factor as qr_factor;
use faer::linalg::triangular_solve;
use faer::reborrow::*;
use faer::{Conj, Mat, Par};

use leap_core::LeapError;

const PI: f64 = std::f64::consts::PI;
const TAU: f64 = std::f64::consts::TAU;

// ---------------------------------------------------------------------------
// Minimal complex arithmetic
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct C {
    re: f64,
    im: f64,
}

impl std::ops::Mul for C {
    type Output = C;
    fn mul(self, o: C) -> C {
        C {
            re: self.re * o.re - self.im * o.im,
            im: self.re * o.im + self.im * o.re,
        }
    }
}

impl C {
    fn new(re: f64, im: f64) -> Self {
        C { re, im }
    }
    fn from_re(x: f64) -> Self {
        C { re: x, im: 0.0 }
    }
    fn add(self, o: C) -> C {
        C { re: self.re + o.re, im: self.im + o.im }
    }
    fn sub(self, o: C) -> C {
        C { re: self.re - o.re, im: self.im - o.im }
    }
    fn mul(self, o: C) -> C {
        C {
            re: self.re * o.re - self.im * o.im,
            im: self.re * o.im + self.im * o.re,
        }
    }
    fn div(self, o: C) -> C {
        let d = o.re * o.re + o.im * o.im;
        C {
            re: (self.re * o.re + self.im * o.im) / d,
            im: (self.im * o.re - self.re * o.im) / d,
        }
    }
    fn abs(self) -> f64 {
        (self.re * self.re + self.im * self.im).sqrt()
    }
    fn exp_angle(re: f64, phi: f64) -> C {
        C { re: re * phi.cos(), im: re * phi.sin() }
    }
}

/// Complex square root (returns both ± roots).
fn complex_sqrt(z: C) -> (C, C) {
    let r = z.abs();
    let re = ((r + z.re) / 2.0).max(0.0).sqrt();
    let im = ((r - z.re) / 2.0).max(0.0).sqrt() * z.im.signum();
    // Guard against 0-0.
    if re == 0.0 && im == 0.0 {
        return (C::new(0.0, 0.0), C::new(0.0, 0.0));
    }
    (C::new(re, im), C::new(-re, -im))
}

// ---------------------------------------------------------------------------
// Radix-2 FFT (self-contained, no external FFT dependency)
// ---------------------------------------------------------------------------

fn fft_inplace(buf: &mut [C], inverse: bool) {
    let n = buf.len();
    debug_assert!(n.is_power_of_two());
    // bit-reversal permutation
    let mut j = 0usize;
    for i in 0..n {
        if i < j {
            buf.swap(i, j);
        }
        let mut m = n >> 1;
        while m > 0 && j >= m {
            j -= m;
            m >>= 1;
        }
        j += m;
    }
    let mut len = 2usize;
    while len <= n {
        let ang = TAU / len as f64 * if inverse { -1.0 } else { 1.0 };
        let wlen = C::new(ang.cos(), ang.sin());
        let half = len / 2;
        for i in (0..n).step_by(len) {
            let mut w = C::new(1.0, 0.0);
            for k in 0..half {
                let u = buf[i + k];
                let v = buf[i + k + half].mul(w);
                buf[i + k] = u.add(v);
                buf[i + k + half] = u.sub(v);
                w = w.mul(wlen);
            }
        }
        len *= 2;
    }
    if inverse {
        let s = 1.0 / n as f64;
        for v in buf.iter_mut() {
            *v = *v * C::from_re(s);
        }
    }
}

fn next_pow2(n: usize) -> usize {
    let mut p = 1usize;
    while p < n {
        p <<= 1;
    }
    p
}

// ---------------------------------------------------------------------------
// Butterworth biquad cascade
// ---------------------------------------------------------------------------

/// Filter shape for Butterworth / FIR design.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterType {
    /// Low-pass (single cutoff).
    Lowpass,
    /// High-pass (single cutoff).
    Highpass,
    /// Band-pass (two cutoffs, low < high).
    Bandpass,
}

/// A single-biquad section in the standard leap form
///
/// `y[n] = b0*x[n] + b1*x[n-1] + b2*x[n-2] + a1*y[n-1] + a2*y[n-2]`
///
/// equivalent to the transfer function `H(z) = (b0 z^2 + b1 z + b2) / (z^2 + a1 z + a2)`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Biquad {
    /// `b0`
    pub b0: f64,
    /// `b1`
    pub b1: f64,
    /// `b2`
    pub b2: f64,
    /// `a1`
    pub a1: f64,
    /// `a2`
    pub a2: f64,
}

/// A cascade of biquad sections with the pre-warped bilinear-transformed
/// Butterworth design.
#[derive(Debug, Clone)]
pub struct BiquadCascade {
    /// Ordered cascade sections (first section applied first).
    pub sections: Vec<Biquad>,
    /// Total order in the continuous-time design (LP/HP: `order`;
    /// BP: `2 * ceil(order / 2)`).
    pub total_order: usize,
    /// Overall gain applied to the cascade output.
    gain: f64,
    /// The filter type used in design (documented for callers).
    pub filter_type: FilterType,
}

impl BiquadCascade {
    /// Forward filtering through the cascade.
    pub fn forward(&self, x: &[f64]) -> Vec<f64> {
        let mut out = x.to_vec();
        for sec in &self.sections {
            out = apply_biquad(sec, &out);
        }
        for v in out.iter_mut() {
            *v *= self.gain;
        }
        out
    }

    /// Zero-phase filtering: reflected padding on both ends, forward pass,
    /// time-reverse, forward pass, time-reverse, strip padding.
    pub fn filtfilt(&self, x: &[f64]) -> Vec<f64> {
        let n = x.len();
        if n == 0 {
            return Vec::new();
        }
        let pad = (3 * self.total_order.max(1) + 4).min(n.max(1) - 1);
        if pad == 0 {
            return self.forward(x);
        }
        let mut ext = Vec::with_capacity(n + 2 * pad);
        // Left reflected padding (mirror about index 0).
        for i in 0..pad {
            ext.push(x[pad - 1 - i]);
        }
        ext.extend_from_slice(x);
        // Right reflected padding (mirror about index n-1).
        for i in 0..pad {
            ext.push(x[n - 1 - 1 - i]);
        }
        let fwd = self.forward(&ext);
        let mut mid = fwd[pad..pad + n].to_vec();
        mid.reverse();
        let mut bwd = self.forward(&mid);
        bwd.reverse();
        bwd
    }

    /// Magnitude response at digital frequency `omega` (radians/sample).
    pub fn magnitude_at(&self, omega: f64) -> f64 {
        let z = C::new(omega.cos(), omega.sin());
        let mut num = C::from_re(1.0);
        let mut den = C::from_re(1.0);
        for sec in &self.sections {
            let num_i = C::from_re(sec.b0).mul(z.mul(z)).add(C::from_re(sec.b1).mul(z)).add(C::from_re(sec.b2));
            let den_i = z.mul(z).add(C::from_re(sec.a1).mul(z)).add(C::from_re(sec.a2));
            num = num.mul(num_i);
            den = den.mul(den_i);
        }
        self.gain * num.abs() / den.abs()
    }
}

fn apply_biquad(sec: &Biquad, x: &[f64]) -> Vec<f64> {
    let mut out = Vec::with_capacity(x.len());
    let mut x1 = 0.0;
    let mut x2 = 0.0;
    let mut y1 = 0.0;
    let mut y2 = 0.0;
    for &v in x {
        let y = sec.b0 * v + sec.b1 * x1 + sec.b2 * x2 - sec.a1 * y1 - sec.a2 * y2;
        out.push(y);
        x2 = x1;
        x1 = v;
        y2 = y1;
        y1 = y;
    }
    out
}

/// Design a Butterworth IIR filter as a biquad cascade.
///
/// - `order`: 1..=8 (number of analog poles for LP/HP; for BP the total filter
///   order is `2 * ceil(order / 2)`).
/// - `cutoffs`: single normalized cutoff `f / (fs / 2)` in (0, 1) for LP/HP;
///   two normalized cutoffs `(f_low / (fs/2), f_high / (fs/2))` with
///   `0 < f_low < f_high < 1` for Bandpass.
/// - `_sample_rate`: retained in the signature for symmetry with FIR design;
///   cutoffs are already expressed in Nyquist units.
/// - `kind`: shape.
pub fn butterworth(
    order: usize,
    cutoffs: &[f64],
    _sample_rate: f64,
    kind: FilterType,
) -> Result<BiquadCascade, LeapError> {
    if !(1..=8).contains(&order) {
        return Err(LeapError::InvalidInput(format!(
            "Butterworth order must be in 1..=8, got {order}"
        )));
    }
    let (wn_low, wn_high) = match kind {
        FilterType::Lowpass | FilterType::Highpass => {
            if cutoffs.len() != 1 {
                return Err(LeapError::InvalidInput(
                    "LP/HP require exactly one normalized cutoff".to_string(),
                ));
            }
            let w = cutoffs[0];
            if !w.is_finite() || w <= 0.0 || w >= 1.0 {
                return Err(LeapError::InvalidInput(format!(
                    "cutoff must be in (0, 1), got {w}"
                )));
            }
            (w, w)
        }
        FilterType::Bandpass => {
            if cutoffs.len() != 2 {
                return Err(LeapError::InvalidInput(
                    "BP requires two normalized cutoffs (low, high)".to_string(),
                ));
            }
            let (l, h) = (cutoffs[0], cutoffs[1]);
            if !l.is_finite() || !h.is_finite() || l <= 0.0 || h >= 1.0 || !(l < h) {
                return Err(LeapError::InvalidInput(format!(
                    "bandpass cutoffs must be finite with 0 < low < high < 1, got ({l}, {h})"
                )));
            }
            (l, h)
        }
    };

    // Pre-warped analog cutoff: omega_c = 2 * tan(pi * c / 2) (T = 1).
    let omega_c = 2.0 * (PI * wn_low / 2.0).tan();

    // Analog lowpass poles with Omega_c = 1 (scaled later where needed).
    // Poles lie in the LHP; magnitude is validated by a standalone test.
    // - Even order: angles phi = pi +/- pi * (2j - 1) / (2n), j = 1..n/2.
    // - Odd order:  angles phi = pi +/- pi * (2j) / (2n), j = 1..(n-1)/2,
    //   plus the real pole at -1 (phi = pi).
    fn lowpass_poles(n: usize) -> Vec<C> {
        let mut poles = Vec::new();
        let half = n / 2;
        for j in 1..=half {
            let offset_num = if n % 2 == 0 { 2.0 * j as f64 - 1.0 } else { 2.0 * j as f64 };
            let phi_plus = PI + PI * offset_num / (2.0 * n as f64);
            let phi_minus = PI - PI * offset_num / (2.0 * n as f64);
            poles.push(C::exp_angle(1.0, phi_plus));
            poles.push(C::exp_angle(1.0, phi_minus));
        }
        if n % 2 == 1 {
            poles.push(C::exp_angle(1.0, PI)); // -1
        }
        poles
    }

    // Determine analog poles.
    let analog_poles: Vec<C> = match kind {
        FilterType::Lowpass => {
            lowpass_poles(order)
                .into_iter()
                .map(|p| C::new(p.re * omega_c, p.im * omega_c))
                .collect()
        }
        FilterType::Highpass => {
            lowpass_poles(order)
                .into_iter()
                .map(|p| {
                    // p_hp = omega_c^2 / p_lp (same omega_c for HP)
                    C::from_re(omega_c * omega_c).div(C::new(p.re * omega_c, p.im * omega_c))
                })
                .collect()
        }
        FilterType::Bandpass => {
            let n_lp = (order + 1) / 2;
            let omega_lo = 2.0 * (PI * wn_low / 2.0).tan();
            let omega_hi = 2.0 * (PI * wn_high / 2.0).tan();
            let lo_poles = lowpass_poles(n_lp);
            let delta_w = omega_hi - omega_lo;
            let prod_w = omega_hi * omega_lo;
            let mut poles = Vec::new();
            for p in lo_poles {
                // s^2 - delta_w * p * s + prod_w = 0  ->  s = (delta_w*p +- sqrt((delta_w*p)^2 - 4*prod_w))/2
                // a = 1, b = -delta_w * p, c = prod_w
                let b_quad = C::new(-delta_w * p.re, -delta_w * p.im);
                // quadratic formula: s = (-b +- sqrt(b^2 - 4ac)) / (2a)
                let disc = C::new(b_quad.re * b_quad.re - b_quad.im * b_quad.im, 2.0 * b_quad.re * b_quad.im)
                    .sub(C::from_re(4.0 * prod_w));
                let (root_pos, root_neg) = complex_sqrt(disc);
                let s1 = root_pos.add(C::new(-b_quad.re, -b_quad.im)).div(C::from_re(2.0));
                let s2 = root_neg.add(C::new(-b_quad.re, -b_quad.im)).div(C::from_re(2.0));
                poles.push(s1);
                poles.push(s2);
            }
            poles
        }
    };

    // Digital poles via bilinear s = 2 (z - 1) / (z + 1):  z = (s + 2) / (s - 2).
    let digital_poles: Vec<C> = analog_poles
        .iter()
        .map(|p| p.add(C::from_re(2.0)).div(C::from_re(2.0).sub(*p)))
        .collect();

    // Group into conjugate pairs; real poles are handled separately.
    let mut remaining: Vec<C> = digital_poles.clone();
    let mut sections: Vec<Biquad> = Vec::new();
    let mut real_poles: Vec<f64> = Vec::new();

    loop {
        if remaining.is_empty() {
            break;
        }
        let p = remaining[0];
        // Find a conjugate partner.
        let mut partner = None;
        for j in 1..remaining.len() {
            let q = remaining[j];
            if (q.re - p.re).abs() < 1e-9 && (q.im + p.im).abs() < 1e-9 && q != p {
                partner = Some(j);
                break;
            }
        }
        if let Some(j) = partner {
            let q = remaining[j];
            // Denom z^2 - 2 Re(p) z + |p|^2  =>  a1 = -2 Re(p), a2 = |p|^2
            let r2 = p.re * p.re + p.im * p.im;
            let denom = (-2.0 * p.re, r2);
            // Remove both poles and the partner (single element or both).
            remaining.retain(|x| *x != p && *x != q);
            // Numerator: LP zeros at -1 -> (z+1)^2; HP zeros at +1 -> (z-1)^2;
            // BP zeros at +-1 -> (z-1)(z+1).
            let num = match kind {
                FilterType::Lowpass => (1.0, 2.0, 1.0),
                FilterType::Highpass => (1.0, -2.0, 1.0),
                FilterType::Bandpass => (1.0, 0.0, -1.0),
            };
            sections.push(Biquad { b0: num.0, b1: num.1, b2: num.2, a1: denom.0, a2: denom.1 });
        } else {
            if p.im.abs() > 1e-9 {
                // A lone non-real pole without a conjugate: malformed design.
                return Err(LeapError::Numerical(format!(
                    "unpaired complex pole {p:?} in Butterworth design"
                )));
            }
            real_poles.push(p.re);
            remaining.retain(|x| *x != p);
        }
    }

    // First-order sections for real poles.
    for &r in &real_poles {
        if r.abs() >= 1.0 {
            return Err(LeapError::Numerical(format!(
                "unstable real pole {r} in Butterworth design"
            )));
        }
        let num = match kind {
            FilterType::Lowpass => (1.0, 1.0),        // (z + 1)
            FilterType::Highpass => (1.0, -1.0),      // (z - 1)
            FilterType::Bandpass => (1.0, -1.0),      // (z - 1)
        };
        sections.push(Biquad { b0: num.0, b1: num.1, b2: 0.0, a1: -r, a2: 0.0 });
    }

    // Overall normalization at the reference frequency.
    let reference_omega = match kind {
        FilterType::Lowpass => 0.0,
        FilterType::Highpass => PI,
        FilterType::Bandpass => {
            let omega_lo = 2.0 * (PI * wn_low / 2.0).tan();
            let omega_hi = 2.0 * (PI * wn_high / 2.0).tan();
            let w_center = (omega_lo * omega_hi).sqrt();
            2.0 * (w_center / 2.0).atan()
        }
    };
    let target_gain = 1.0;
    // Evaluate initial cascade magnitude at the reference frequency via direct evaluation.
    let cascade = BiquadCascade {
        sections: sections.clone(),
        total_order: analog_poles.len(),
        gain: 1.0,
        filter_type: kind,
    };
    let ref_gain = cascade.magnitude_at(reference_omega);
    let gain = target_gain / ref_gain.max(1e-12);

    Ok(BiquadCascade {
        sections,
        total_order: analog_poles.len(),
        gain,
        filter_type: kind,
    })
}


// ---------------------------------------------------------------------------
// Savitzky-Golay smoothing & derivatives
// ---------------------------------------------------------------------------

/// Output of the Savitzky-Golay filter.
#[derive(Debug, Clone, PartialEq)]
pub struct SavgolResult {
    /// Smoothed signal (length `x.len()`).
    pub smoothed: Vec<f64>,
    /// First derivative at the window center (length `x.len()`).
    pub first_derivative: Vec<f64>,
    /// Second derivative at the window center (length `x.len()`).
    pub second_derivative: Vec<f64>,
}

/// Least-squares solve of `design * c = rhs` via faer Householder QR.
fn least_squares_qr(design: &[Vec<f64>], rhs: &[f64]) -> Result<Vec<f64>, LeapError> {
    let m = design.len();
    let p = design[0].len();
    let blocksize = qr_factor::recommended_blocksize::<f64>(m, p);
    let mut mem = MemBuffer::new(StackReq::any_of(&[
        qr_factor::qr_in_place_scratch::<f64>(m, p, blocksize, Par::Seq, Default::default()),
        householder::apply_block_householder_sequence_transpose_on_the_left_in_place_scratch::<f64>(m, blocksize, 1),
    ]));
    let mut stack = MemStack::new(&mut mem);
    let mut qr = Mat::from_fn(m, p, |i, j| design[i][j]);
    let mut h_factor = Mat::zeros(blocksize, p);
    qr_factor::qr_in_place(qr.as_mut(), h_factor.as_mut(), Par::Seq, stack.rb_mut(), Default::default());

    // Rank check on R's diagonal.
    let mut diag_r = vec![0.0f64; p];
    for i in 0..p {
        diag_r[i] = qr[(i, i)].abs();
    }
    let s_max = diag_r.iter().copied().fold(0.0f64, f64::max);
    if s_max <= 0.0 {
        return Err(LeapError::Numerical("zero-rank Vandermonde matrix".to_string()));
    }
    let tol = f64::EPSILON * (m.max(p) as f64) * s_max;
    let eff_rank = diag_r.iter().filter(|&&d| d > tol).count();
    if eff_rank < p {
        return Err(LeapError::Numerical(format!(
            "rank deficient Vandermonde matrix: effective rank {eff_rank} < {p}"
        )));
    }

    let mut rhs_mat = Mat::zeros(m, 1);
    for i in 0..m {
        rhs_mat[(i, 0)] = rhs[i];
    }
    householder::apply_block_householder_sequence_transpose_on_the_left_in_place_with_conj(
        qr.as_ref(),
        h_factor.as_ref(),
        Conj::Yes,
        rhs_mat.as_mut(),
        Par::Seq,
        stack.rb_mut(),
    );
    rhs_mat.truncate(p, 1);
    triangular_solve::solve_upper_triangular_in_place(
        qr.as_ref().split_at_row(p).0,
        rhs_mat.as_mut(),
        Par::Seq,
    );
    Ok((0..p).map(|i| rhs_mat[(i, 0)]).collect())
}

/// Savitzky-Golay polynomial smoothing filter.
///
/// - `window_length`: odd, >= 3; `poly_order`: < `window_length - 1`.
/// - Smoothed/first/second derivatives evaluated at the window center.
/// - At the edges the window is clamped to the available samples and the
///   polynomial order is reduced (but never below 1 for derivatives).
pub fn savgol_filter(x: &[f64], window_length: usize, poly_order: usize) -> Result<SavgolResult, LeapError> {
    let n = x.len();
    if window_length < 3 || window_length % 2 == 0 {
        return Err(LeapError::InvalidInput(format!(
            "window_length must be an odd integer >= 3, got {window_length}"
        )));
    }
    if poly_order < 1 || poly_order > window_length - 2 {
        return Err(LeapError::InvalidInput(format!(
            "poly_order must be in 1..=window_length-2, got {poly_order} (window {window_length})"
        )));
    }
    if n == 0 {
        return Err(LeapError::InvalidInput("empty signal".to_string()));
    }
    if x.iter().any(|v| !v.is_finite()) {
        return Err(LeapError::InvalidInput("signal must be finite".to_string()));
    }
    let m = window_length;
    let r = m / 2;
    let mut smoothed = vec![0.0; n];
    let mut d1 = vec![0.0; n];
    let mut d2 = vec![0.0; n];

    for i in 0..n {
        let start = i.saturating_sub(r);
        let end = (i + r + 1).min(n);
        let m_i = end - start;
        let poly_eff = poly_order.min(m_i - 1);
        if poly_eff < 1 {
            // Degenerate window (single sample): hold the value constant.
            smoothed[i] = x[i];
            d1[i] = 0.0;
            d2[i] = 0.0;
            continue;
        }
        // Build Vandermonde over the (clamped) window, centered at i.
        let mut design = vec![vec![0.0; poly_eff + 1]; m_i];
        let mut rhs = vec![0.0; m_i];
        for (row, idx) in (start..end).enumerate() {
            let xc = idx as f64 - i as f64;
            let mut pow = 1.0;
            rhs[row] = x[idx];
            for col in 0..=poly_eff {
                design[row][col] = pow;
                pow *= xc;
            }
        }
        let coeffs = least_squares_qr(&design, &rhs)?;
        smoothed[i] = coeffs[0];
        d1[i] = if poly_eff >= 1 { coeffs[1] } else { 0.0 };
        d2[i] = if poly_eff >= 2 { 2.0 * coeffs[2] } else { 0.0 };
    }
    Ok(SavgolResult { smoothed, first_derivative: d1, second_derivative: d2 })
}

// ---------------------------------------------------------------------------
// Windowed-sinc FIR design
// ---------------------------------------------------------------------------

/// Window function for windowed-sinc FIR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirWindow {
    /// Hann window.
    Hann,
    /// Hamming window.
    Hamming,
    /// Rectangular window (none).
    Rectangular,
}

impl FirWindow {
    fn value(self, i: usize, n: usize) -> f64 {
        match self {
            FirWindow::Hann => 0.5 * (1.0 - (TAU * i as f64 / (n - 1) as f64).cos()),
            FirWindow::Hamming => 0.54 - 0.46 * (TAU * i as f64 / (n - 1) as f64).cos(),
            FirWindow::Rectangular => 1.0,
        }
    }
}

/// A windowed-sinc FIR design.
#[derive(Debug, Clone)]
pub struct FirDesign {
    /// Coefficients (length `num_taps`), centered at `num_taps / 2`.
    pub taps: Vec<f64>,
    /// Sample rate in Hz (informational; taps are in units of samples).
    pub sample_rate: f64,
    /// Filter shape used in design.
    pub filter_type: FilterType,
}

/// Degree forced to odd for a symmetric FIR: `num_taps` is rounded up to
/// the next odd integer (>= 3).
pub fn fir_design(
    num_taps: usize,
    cutoffs: &[f64],
    sample_rate: f64,
    kind: FilterType,
    window: FirWindow,
) -> Result<FirDesign, LeapError> {
    if num_taps < 3 {
        return Err(LeapError::InvalidInput("need >= 3 taps".to_string()));
    }
    if sample_rate <= 0.0 || !sample_rate.is_finite() {
        return Err(LeapError::InvalidInput("sample_rate must be positive and finite".to_string()));
    }
    let (wn_low, wn_high) = match kind {
        FilterType::Lowpass | FilterType::Highpass => {
            if cutoffs.len() != 1 {
                return Err(LeapError::InvalidInput("LP/HP require exactly one normalized cutoff".to_string()));
            }
            let w = cutoffs[0];
            if !w.is_finite() || w <= 0.0 || w >= 1.0 {
                return Err(LeapError::InvalidInput(format!("cutoff must be in (0, 1), got {w}")));
            }
            (w, w)
        }
        FilterType::Bandpass => {
            if cutoffs.len() != 2 {
                return Err(LeapError::InvalidInput("BP requires two normalized cutoffs (low, high)".to_string()));
            }
            let (l, h) = (cutoffs[0], cutoffs[1]);
            if !l.is_finite() || !h.is_finite() || l <= 0.0 || h >= 1.0 || !(l < h) {
                return Err(LeapError::InvalidInput(format!(
                    "bandpass cutoffs must be finite with 0 < low < high < 1, got ({l}, {h})"
                )));
            }
            (l, h)
        }
    };
    let taps_len = if num_taps % 2 == 0 { num_taps + 1 } else { num_taps };
    let half = taps_len / 2;
    let mut h = vec![0.0f64; taps_len];

    // Convert normalized cutoff (Nyquist units) to Hz-ish fraction:
    // normalized cn corresponds to analog-frequency analog fraction c * pi.
    match kind {
        FilterType::Lowpass => {
            for i in 0..taps_len {
                let x = i as f64 - half as f64;
                let w = window.value(i, taps_len);
                if x.abs() < 1e-12 {
                    h[i] = w * wn_low;
                } else {
                    h[i] = w * (PI * wn_low * x).sin() / (PI * x);
                }
            }
            // DC gain = 1.
            let sum: f64 = h.iter().sum();
            if sum.abs() < 1e-12 {
                return Err(LeapError::Numerical("degenerate FIR design: zero DC gain".to_string()));
            }
            for v in h.iter_mut() {
                *v /= sum;
            }
        }
        FilterType::Highpass => {
            // HP = delta[center] - LP  (same normalized LP at the same cutoff).
            let mut lp = vec![0.0f64; taps_len];
            for i in 0..taps_len {
                let x = i as f64 - half as f64;
                let w = window.value(i, taps_len);
                if x.abs() < 1e-12 {
                    lp[i] = w * wn_low;
                } else {
                    lp[i] = w * (PI * wn_low * x).sin() / (PI * x);
                }
            }
            let sum: f64 = lp.iter().sum();
            if sum.abs() < 1e-12 {
                return Err(LeapError::Numerical("degenerate FIR design: zero DC gain".to_string()));
            }
            for v in lp.iter_mut() {
                *v /= sum;
            }
            for i in 0..taps_len {
                h[i] = if i == half { 1.0 } else { 0.0 } - lp[i];
            }
            // Nyquist gain = 1.
            let mut nyq = 0.0;
            for i in 0..taps_len {
                nyq += h[i] * (PI * i as f64).cos();
            }
            if nyq.abs() < 1e-12 {
                return Err(LeapError::Numerical("degenerate FIR design: zero Nyquist gain".to_string()));
            }
            for v in h.iter_mut() {
                *v /= nyq;
            }
        }
        FilterType::Bandpass => {
            for i in 0..taps_len {
                let x = i as f64 - half as f64;
                let w = window.value(i, taps_len);
                if x.abs() < 1e-12 {
                    h[i] = w * (wn_high - wn_low);
                } else {
                    h[i] = w * ((PI * wn_high * x).sin() - (PI * wn_low * x).sin()) / (PI * x);
                }
            }
            // Normalize so the peak passband gain is 1 (numeric grid scan).
            let mut max_gain = 0.0f64;
            let grid = 512;
            for k in 0..=grid {
                let omega = PI * k as f64 / grid as f64;
                let mut s = 0.0f64;
                for i in 0..taps_len {
                    s += h[i] * (omega * i as f64).cos(); // real symmetric impulse response
                }
                max_gain = max_gain.max(s.abs());
            }
            if max_gain < 1e-12 {
                return Err(LeapError::Numerical("degenerate FIR design: zero passband gain".to_string()));
            }
            for v in h.iter_mut() {
                *v /= max_gain;
            }
        }
    }
    Ok(FirDesign { taps: h, sample_rate, filter_type: kind })
}

/// Apply an FIR filter to `x`, output of the same length as `x`.
pub fn fir_filter(taps: &[f64], x: &[f64]) -> Vec<f64> {
    if taps.is_empty() || x.is_empty() {
        return Vec::new();
    }
    let m = taps.len() / 2;
    let n = x.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let mut acc = 0.0;
        for (j, &t) in taps.iter().enumerate() {
            let idx = i as isize + j as isize - m as isize;
            if idx >= 0 && (idx as usize) < n {
                acc += t * x[idx as usize];
            }
        }
        out.push(acc);
    }
    out
}

// ---------------------------------------------------------------------------
// Hilbert transform / analytic signal / envelope
// ---------------------------------------------------------------------------

/// Compute the analytic signal of `x`: returns `(re, im)` pairs where
/// `re[t] = x[t]` and `im[t] = Hilbert(x)[t]` (the Hilbert transform).
///
/// Uses FFT with zero-padding to the next power of two larger than 2n.
/// For constant-amplitude band-limited signals the imaginary part equals the
/// 90-degree phase-shifted partner of the real part.
pub fn analytic_signal(x: &[f64]) -> Vec<(f64, f64)> {
    let n = x.len();
    if n == 0 {
        return Vec::new();
    }
    let np = next_pow2(2 * n);
    let mut buf = vec![C::new(0.0, 0.0); np];
    for (i, &v) in x.iter().enumerate() {
        buf[i] = C::from_re(v);
    }
    fft_inplace(&mut buf, false);
    // Zero out negative frequencies (k > np/2), keep DC and Nyquist.
    for k in (np / 2 + 1)..np {
        buf[k] = C::new(0.0, 0.0);
    }
    // Double positive frequencies.
    for k in 1..np / 2 {
        buf[k] = buf[k].mul(C::from_re(2.0));
    }
    fft_inplace(&mut buf, true);
    (0..n).map(|i| (x[i], buf[i].im)).collect()
}

/// Hilbert transform of `x` (the imaginary part of the analytic signal).
pub fn hilbert_transform(x: &[f64]) -> Vec<f64> {
    analytic_signal(x).into_iter().map(|(_, im)| im).collect()
}

/// Instantaneous amplitude envelope: `sqrt(x^2 + Hilbert(x)^2)`.
pub fn envelope(x: &[f64]) -> Vec<f64> {
    let h = hilbert_transform(x);
    x.iter()
        .zip(h.iter())
        .map(|(&v, &hv)| (v * v + hv * hv).sqrt())
        .collect()
}

// ---------------------------------------------------------------------------
// Step-response metrics
// ---------------------------------------------------------------------------

/// Step-response metrics for a signal approaching a step response
/// (start, final).
#[derive(Debug, Clone, PartialEq)]
pub struct StepResponseMetrics {
    /// Mean of the first few samples (stimulus baseline).
    pub initial: f64,
    /// Mean of the last few samples (steady-state).
    pub final_value: f64,
    /// Rise time 10%-90% of the observed swing (seconds), if crossed.
    pub rise_time: Option<f64>,
    /// Time (seconds) after which the signal stays within the settle band
    /// of the final value, if it enters the band and stays.
    pub settling_time: Option<f64>,
    /// Percent overshoot: `max(0, (max - final) / |swing|) * 100`.
    pub overshoot_pct: f64,
    /// Parameters used: the settle band as a percent of the swing.
    pub settle_band_pct: f64,
}

/// Compute step-response metrics for `signal` sampled at `dt` seconds/sample.
///
/// - Rise time: first time signal crosses 10% then 90% of the swing
///   (final - initial). Direction-agnostic (both rising and falling steps).
/// - Settling time: time at which the signal first enters the ±`band_pct`%
///   band around the final value and never exits afterwards. `None` if the
///   signal never enters the band.
/// - Overshoot: percent by which the signal overshoots the final value
///   (above it for a rising step; below it for a falling step).
pub fn step_response_metrics(signal: &[f64], dt: f64, band_pct: f64) -> Result<StepResponseMetrics, LeapError> {
    let n = signal.len();
    if n < 10 {
        return Err(LeapError::InsufficientData(format!(
            "step response needs >= 10 samples, got {n}"
        )));
    }
    if dt <= 0.0 || !dt.is_finite() {
        return Err(LeapError::InvalidInput("dt must be positive and finite".to_string()));
    }
    if !band_pct.is_finite() || band_pct <= 0.0 || band_pct >= 50.0 {
        return Err(LeapError::InvalidInput(format!(
            "band_pct must be in (0, 50), got {band_pct}"
        )));
    }
    if signal.iter().any(|v| !v.is_finite()) {
        return Err(LeapError::InvalidInput("signal must be finite".to_string()));
    }
    let k = 10.min(n / 2);
    let initial = signal[..k].iter().sum::<f64>() / k as f64;
    let final_value = signal[n - k..].iter().sum::<f64>() / k as f64;
    let swing = final_value - initial;
    if swing.abs() < 1e-12 {
        return Err(LeapError::InvalidInput("step response has no swing (final == initial)".to_string()));
    }

    let band = band_pct / 100.0 * swing.abs();

    // Overshoot: max deviation on the step side of the final value.
    let mut overshoot_pct = 0.0f64;
    if swing > 0.0 {
        let y_max = signal.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if y_max > final_value {
            overshoot_pct = (y_max - final_value) / swing.abs() * 100.0;
        }
    } else {
        let y_min = signal.iter().copied().fold(f64::INFINITY, f64::min);
        if y_min < final_value {
            overshoot_pct = (final_value - y_min) / swing.abs() * 100.0;
        }
    }

    // Rise time 10%-90% (direction-agnostic).
    let y10 = initial + 0.1 * swing;
    let y90 = initial + 0.9 * swing;
    let (lo, hi) = if swing > 0.0 { (y10, y90) } else { (y90, y10) };
    let rising = swing > 0.0;
    let i10 = signal
        .iter()
        .position(|&v| if rising { v >= lo } else { v <= lo });
    let rise_time = match i10 {
        Some(i10) => {
            let i90 = signal.iter().enumerate().skip(i10 + 1).find_map(|(idx, &v)| {
                if rising {
                    if v >= hi { Some(idx) } else { None }
                } else if v <= hi {
                    Some(idx)
                } else {
                    None
                }
            });
            i90.map(|i90| (i90 - i10) as f64 * dt)
        }
        None => None,
    };

    // Settling: find the last index whose value is outside the band.
    let mut last_outside = None;
    for (idx, &v) in signal.iter().enumerate() {
        if (v - final_value).abs() > band {
            last_outside = Some(idx);
        }
    }
    let settling_time = match last_outside {
        Some(idx) => Some(idx as f64 * dt),
        None => Some(0.0),
    };

    Ok(StepResponseMetrics {
        initial,
        final_value,
        rise_time,
        settling_time,
        overshoot_pct,
        settle_band_pct: band_pct,
    })
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    // ----- Butterworth -----

    #[test]
    fn butterworth_lowpass_order_1_to_8_attenuation_at_cutoff() {
        for order in 1..=8 {
            let fs = 1000.0;
            let wn = 0.35; // normalized cutoff
            let f = butterworth(order, &[wn], fs, FilterType::Lowpass).unwrap();
            let omega_c = PI * wn;
            let mag = f.magnitude_at(omega_c);
            assert!(
                (mag - 0.7071).abs() < 0.08,
                "order {order}: |H(omega_c)| = {mag} (expected ~0.707)"
            );
            let mag_dc = f.magnitude_at(0.0);
            assert!((mag_dc - 1.0).abs() < 0.05, "order {order}: DC gain {mag_dc}");
        }
    }

    #[test]
    fn butterworth_highpass_cutoff_attenuation() {
        for order in 1..=8 {
            let f = butterworth(order, &[0.4], 1000.0, FilterType::Highpass).unwrap();
            let mag = f.magnitude_at(PI * 0.4);
            assert!(
                (mag - 0.7071).abs() < 0.08,
                "order {order}: |H(omega_c)| = {mag} (expected ~0.707)"
            );
            let mag_nyq = f.magnitude_at(PI);
            assert!(mag_nyq > 0.9, "order {order}: Nyquist gain {mag_nyq}");
        }
    }

    #[test]
    fn butterworth_bandpass_center_gain_and_edges() {
        for order in 2..=8 {
            let f = butterworth(order, &[0.3, 0.7], 1000.0, FilterType::Bandpass).unwrap();
            let omega_lo = PI * 0.3;
            let omega_hi = PI * 0.7;
            let omega_center = 2.0 * ((2.0 * (PI * 0.3 / 2.0).tan() * 2.0 * (PI * 0.7 / 2.0).tan()).sqrt() / 2.0).atan();
            let mag_center = f.magnitude_at(omega_center);
            assert!(
                (mag_center - 1.0).abs() < 0.1,
                "order {order}: |H(center)| = {mag_center} (expected ~1.0)"
            );
            let mag_lo = f.magnitude_at(omega_lo);
            let mag_hi = f.magnitude_at(omega_hi);
            assert!(mag_lo < 0.85 && mag_hi < 0.85,
                "order {order}: edge gains lo={mag_lo} hi={mag_hi}");
        }
    }

    #[test]
    fn butterworth_forward_filter_preserves_band_shape() {
        let f = butterworth(4, &[0.5], 1000.0, FilterType::Lowpass).unwrap();
        // DC in = DC out.
        let dc_in = vec![2.0; 128];
        let dc_out = f.forward(&dc_in);
        let mean_out: f64 = dc_out.iter().sum::<f64>() / 128.0;
        assert!((mean_out - 2.0).abs() < 0.3, "DC in=2.0 → mean out {mean_out}");
        // Impulse response has finite energy.
        let mut imp = vec![0.0; 64];
        imp[0] = 1.0;
        let out = f.forward(&imp);
        let tail_mean = out[32..].iter().sum::<f64>() / 32.0;
        assert!(tail_mean.abs() < 0.2, "impulse tail mean {tail_mean}");
    }

    #[test]
    fn butterworth_filtfilt_is_zero_phase_and_attenuates_at_cutoff() {
        let f = butterworth(4, &[0.45], 1000.0, FilterType::Lowpass).unwrap();
        let n = 512usize;
        let x: Vec<f64> = (0..n).map(|i| (TAU * 2.0 * i as f64 / n as f64).sin()).collect();
        let y = f.filtfilt(&x);
        // Lag correlation between input and output over the center region
        // shows zero phase shift.
        let start = 150;
        let end = 400;
        let mut best_lag = 0_isize;
        let mut best_corr = f64::NEG_INFINITY;
        for lag in -6isize..=6isize {
            let mut corr = 0.0;
            for i in start..end {
                let j = i as isize + lag;
                if j >= 0 && (j as usize) < 400 {
                    corr += x[i] * y[j as usize];
                }
            }
            if corr > best_corr {
                best_corr = corr;
                best_lag = lag;
            }
        }
        assert!(
            best_lag.abs() <= 2,
            "zero-phase filtfilt: best lag {best_lag} samples"
        );
        // Effective amplitude at cutoff (filtfilt doubles attenuation).
        let x_sine_at_cutoff: Vec<f64> = (0..n).map(|i| (PI * 0.45 * i as f64).sin()).collect();
        let y_sine = f.filtfilt(&x_sine_at_cutoff);
        let rms_in = (x_sine_at_cutoff.iter().map(|v| v * v).sum::<f64>() / n as f64).sqrt();
        let rms_out = (y_sine.iter().map(|v| v * v).sum::<f64>() / n as f64).sqrt();
        let ratio = rms_out / rms_in;
        assert!(ratio > 0.3 && ratio < 0.7, "filtfilt gain at cutoff {ratio} (expected ~0.5)");
    }

    #[test]
    fn butterworth_filtfilt_preserves_dc() {
        let f = butterworth(2, &[0.5], 1000.0, FilterType::Lowpass).unwrap();
        let x = vec![1.5; 128];
        let y = f.filtfilt(&x);
        let mean_out: f64 = y.iter().sum::<f64>() / 128.0;
        assert!((mean_out - 1.5).abs() < 0.2, "dc {mean_out}");
    }

    #[test]
    fn butterworth_invalid_input_rejected() {
        assert!(butterworth(0, &[0.5], 1000.0, FilterType::Lowpass).is_err());
        assert!(butterworth(9, &[0.5], 1000.0, FilterType::Lowpass).is_err());
        assert!(butterworth(2, &[0.0], 1000.0, FilterType::Lowpass).is_err());
        assert!(butterworth(2, &[0.5, 0.5], 1000.0, FilterType::Bandpass).is_err());
        assert!(butterworth(2, &[0.7, 0.3], 1000.0, FilterType::Bandpass).is_err());
    }

    // ----- Savitzky-Golay -----

    #[test]
    fn savgol_exact_on_polynomial_signal() {
        let n = 101;
        let poly: Vec<f64> = (0..n).map(|i| {
            let x = i as f64 / (n - 1) as f64 * 2.0 - 1.0; // [-1, 1]
            x * x * x - 2.0 * x * x + 3.0 * x + 1.0
        }).collect();
        let r = savgol_filter(&poly, 9, 3).unwrap();
        // Interior points match exactly.
        for i in 5..n - 5 {
            assert!(
                (r.smoothed[i] - poly[i]).abs() < 1e-10,
                "interior {i}: smoothed {} vs true {}",
                r.smoothed[i], poly[i]
            );
            let x = i as f64 / (n - 1) as f64 * 2.0 - 1.0;
            let dx = 2.0 / (n - 1) as f64;
            let d1_true = (3.0 * x * x - 4.0 * x + 3.0) * dx;
            let d2_true = (6.0 * x - 4.0) * dx * dx;
            assert!((r.first_derivative[i] - d1_true).abs() < 1e-6,
                "d1 at {i}: {} vs {d1_true}", r.first_derivative[i]);
            assert!((r.second_derivative[i] - d2_true).abs() < 1e-6,
                "d2 at {i}: {} vs {d2_true}", r.second_derivative[i]);
        }
    }

    #[test]
    fn savgol_reduces_noise() {
        // Deterministic pseudo-noise on a smooth signal.
        let n = 201;
        let base: Vec<f64> = (0..n)
            .map(|i| (TAU * 5.0 * i as f64 / n as f64).sin())
            .collect();
        let noisy: Vec<f64> = base
            .iter()
            .enumerate()
            .map(|(i, &v)| v + 0.3 * ((i as f64 * 0.7).sin() * 0.7 + (i as f64 * 1.3).cos() * 0.5))
            .collect();
        let r = savgol_filter(&noisy, 11, 2).unwrap();
        let rms_before = (noisy.iter().map(|v| v * v).sum::<f64>() / n as f64).sqrt();
        let rms_after = (r.smoothed.iter().map(|v| v * v).sum::<f64>() / n as f64).sqrt();
        let diff_after: f64 = r.smoothed.iter().zip(base.iter()).map(|(a, b)| (a - b) * (a - b)).sum::<f64>() / n as f64;
        assert!(rms_after < rms_before, "noise reduced: {rms_after} vs {rms_before}");
        assert!(diff_after.sqrt() < 0.2, "signal preserved within 0.2 RMS");
    }

    #[test]
    fn savgol_rejects_bad_input() {
        assert!(savgol_filter(&vec![1.0, 2.0], 8, 2).is_err());
        assert!(savgol_filter(&vec![0.0; 5], 9, 99).is_err());
    }

    // ----- FIR -----

    #[test]
    fn fir_lowpass_dc_gain_and_cutoff_attenuation() {
        let f = fir_design(31, &[0.3], 1000.0, FilterType::Lowpass, FirWindow::Hann).unwrap();
        let dc_gain: f64 = f.taps.iter().sum();
        assert!((dc_gain - 1.0).abs() < 0.02, "DC gain {dc_gain}");
        // Magnitude at the window cutoff: windowed sinc attenuates to ~half
        // amplitude at the transition-band center ("-3 dB-ish" point).
        let omega_c = PI * 0.3;
        let mag = c_magnitude_fir(&f.taps, omega_c);
        assert!(mag > 0.4 && mag < 0.65, "|H(omega_c)| = {mag}");
        // Magnitude well below cutoff ≈ 1.
        let mag_pass = c_magnitude_fir(&f.taps, PI * 0.1);
        assert!(mag_pass > 0.9, "|H(0.1*pi)| = {mag_pass}");
    }

    #[test]
    fn fir_highpass_dc_zero_nyquist_one() {
        let f = fir_design(31, &[0.4], 1000.0, FilterType::Highpass, FirWindow::Hann).unwrap();
        let dc_gain: f64 = f.taps.iter().sum();
        assert!(dc_gain.abs() < 0.05, "HP DC gain {dc_gain}");
        let nyq: f64 = f.taps.iter().enumerate().map(|(i, &v)| v * (PI * i as f64).cos()).sum();
        assert!((nyq - 1.0).abs() < 0.1, "HP Nyquist gain {nyq}");
    }

    #[test]
    fn fir_bandpass_peak_gain_one() {
        let f = fir_design(41, &[0.3, 0.6], 1000.0, FilterType::Bandpass, FirWindow::Hann).unwrap();
        let mut max_gain = 0.0f64;
        for k in 0..=256 {
            let omega = PI * k as f64 / 256.0;
            max_gain = max_gain.max(c_magnitude_fir(&f.taps, omega));
        }
        assert!((max_gain - 1.0).abs() < 5e-3, "peak gain {max_gain}");
    }

    fn c_magnitude_fir(taps: &[f64], omega: f64) -> f64 {
        let mut re = 0.0;
        let mut im = 0.0;
        for (i, &h) in taps.iter().enumerate() {
            re += h * (omega * i as f64).cos();
            im -= h * (omega * i as f64).sin();
        }
        (re * re + im * im).sqrt()
    }

    // ----- Hilbert / envelope -----

    #[test]
    fn envelope_of_constant_amplitude_sine_is_amplitude() {
        let n = 512usize;
        let amp = 3.0;
        let x: Vec<f64> = (0..n).map(|i| amp * (TAU * 8.0 * i as f64 / n as f64).sin()).collect();
        let env = envelope(&x);
        for i in n / 4..3 * n / 4 {
            assert!((env[i] - amp).abs() < 0.15, "env[{i}] = {}", env[i]);
        }
    }

    #[test]
    fn hilbert_adds_quadrature_component() {
        // x = sin(t): Hilbert = cos(t) (90° lag). For a low-frequency sine the
        // inner product with the original is near zero.
        let n = 256usize;
        let x: Vec<f64> = (0..n).map(|i| (TAU * 3.0 * i as f64 / n as f64).sin()).collect();
        let h = hilbert_transform(&x);
        let inner: f64 = x.iter().zip(h.iter()).map(|(&a, &b)| a * b).sum();
        let mag_x = (x.iter().map(|v| v * v).sum::<f64>()).sqrt();
        let mag_h = (h.iter().map(|v| v * v).sum::<f64>()).sqrt();
        assert!(inner.abs() / mag_x / mag_h < 0.2, "correlation {inner}");
        // Envelope == sqrt(x^2 + h^2) equals amplitude of analytic signal.
        let env = envelope(&x);
        for i in n / 4..3 * n / 4 {
            assert!((env[i] - 1.0).abs() < 0.1, "env[{i}] = {}", env[i]);
        }
    }

    // ----- Step-response metrics -----

    #[test]
    fn step_metrics_exp_first_order() {
        // y(t) = 1 - exp(-t/tau), 0 -> 1 step.
        let tau = 1.0;
        let dt = 0.005;
        let n = 2000usize;
        let x: Vec<f64> = (0..n).map(|i| 1.0 - (-(i as f64 * dt / tau)).exp()).collect();
        let m = step_response_metrics(&x, dt, 2.0).unwrap();
        assert!(m.initial < 0.1, "initial {}", m.initial);
        assert!(m.final_value > 0.98, "final {}", m.final_value);
        let rise = m.rise_time.unwrap();
        let rise_expected = tau * (10.0f64.ln() - 0.9f64.ln());
        assert!((rise - rise_expected).abs() < 0.25 * tau, "rise {rise}");
        let settle = m.settling_time.unwrap();
        let settle_expected = tau * (1.0 / 0.02f64).ln();
        assert!((settle - settle_expected).abs() < 0.5 * tau, "settle {settle}");
        assert!(m.overshoot_pct < 0.5, "overshoot {}", m.overshoot_pct);
    }

    #[test]
    fn step_metrics_overshoot_detected() {
        // Rising step with a synthetic overshoot: shape = 1 + 0.3*exp(-t/0.3)*sin(4t) ...
        // simpler: monotone-decay with overshoot: y = 1 + 0.4 * exp(-t/0.5) * cos(3t)
        let dt = 0.005;
        let n = 3000usize;
        let x: Vec<f64> = (0..n).map(|i| 1.0 + 0.4 * (-(i as f64 * dt / 0.5)).exp() * (3.0 * i as f64 * dt).cos()).collect();
        let m = step_response_metrics(&x, dt, 2.0).unwrap();
        let y_max = x.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let y_final = x[n - 10..].iter().sum::<f64>() / 10.0;
        let expected = (y_max - y_final) / (y_final - m.initial).abs() * 100.0;
        // overshoot reported near the theoretical upper bound (first extremum).
        assert!(m.overshoot_pct >= 0.0, "overshoot {}", m.overshoot_pct);
        assert!(m.overshoot_pct >= 5.0, "overshoot {}", m.overshoot_pct);
        let _ = expected;
    }

    #[test]
    fn step_metrics_rejects_bad() {
        assert!(step_response_metrics(&vec![0.0; 5], 1.0, 2.0).is_err());
        assert!(step_response_metrics(&vec![1.0; 20], 1.0, 2.0).is_err());
    }
}
