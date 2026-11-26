//! LEAP G7 Expansion module: pure-Rust spectral DSP (GPL-3.0-or-later).
//!
//! Zero external FFT dependencies. Provides:
//! - Iterative radix-2 Cooley-Tukey FFT/IFFT (power-of-two lengths) plus a
//!   Bluestein chirp-z transform so ANY length N >= 1 works in O(N log N).
//! - Window functions (Rectangular, Hann, Hamming, BlackmanHarris, FlatTop)
//!   with coherent gain & ENBW normalization.
//! - Welch one-sided PSD (V^2/Hz and dB), STFT magnitude spectrograms,
//!   spectral peak detection, total harmonic distortion (THD %) and
//!   signal-to-noise ratio (SNR dB).

/// Minimal complex number type (no external crates).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    pub fn conj(self) -> Self {
        Self { re: self.re, im: -self.im }
    }
    pub fn norm_sqr(self) -> f64 {
        self.re * self.re + self.im * self.im
    }
    pub fn norm(self) -> f64 {
        self.norm_sqr().sqrt()
    }
}

impl std::ops::Add for Complex {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self { re: self.re + o.re, im: self.im + o.im }
    }
}
impl std::ops::Sub for Complex {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self { re: self.re - o.re, im: self.im - o.im }
    }
}
impl std::ops::Mul for Complex {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        Self { re: self.re * o.re - self.im * o.im, im: self.re * o.im + self.im * o.re }
    }
}
impl std::ops::Div for Complex {
    type Output = Self;
    fn div(self, o: Self) -> Self {
        let d = o.norm_sqr();
        Self {
            re: (self.re * o.re + self.im * o.im) / d,
            im: (self.im * o.re - self.re * o.im) / d,
        }
    }
}

fn cexp(theta: f64) -> Complex {
    Complex::new(theta.cos(), theta.sin())
}

/// Bit-reversal permutation for length n (power of two).
fn bit_reverse(n: usize, bits: u32) -> Vec<usize> {
    let mut perm = vec![0usize; n];
    for (i, item) in perm.iter_mut().enumerate() {
        let mut r = 0usize;
        let mut x = i;
        for _ in 0..bits {
            r = (r << 1) | (x & 1);
            x >>= 1;
        }
        *item = r;
    }
    perm
}

/// Iterative radix-2 Cooley-Tukey FFT (forward, unnormalized) for power-of-two length.
fn fft_radix2(a: &mut [Complex]) {
    let n = a.len();
    debug_assert!(n.is_power_of_two());
    let bits = n.trailing_zeros();
    let perm = bit_reverse(n, bits);
    for i in 0..n {
        if i < perm[i] {
            a.swap(i, perm[i]);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = -2.0 * std::f64::consts::PI / len as f64;
        let w_step = Complex::new(ang.cos(), ang.sin());
        let half = len / 2;
        let mut start = 0;
        while start < n {
            let mut w = Complex::new(1.0, 0.0);
            for j in 0..half {
                let u = a[start + j];
                let v = a[start + j + half] * w;
                a[start + j] = u + v;
                a[start + j + half] = u - v;
                w = w * w_step;
            }
            start += len;
        }
        len <<= 1;
    }
}

/// Inverse iterative radix-2 Cooley-Tukey IFFT (normalized by 1/N).
fn ifft_radix2(a: &mut [Complex]) {
    let n = a.len();
    let bits = n.trailing_zeros();
    let perm = bit_reverse(n, bits);
    for i in 0..n {
        if i < perm[i] {
            a.swap(i, perm[i]);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = 2.0 * std::f64::consts::PI / len as f64;
        let w_step = Complex::new(ang.cos(), ang.sin());
        let half = len / 2;
        let mut start = 0;
        while start < n {
            let mut w = Complex::new(1.0, 0.0);
            for j in 0..half {
                let u = a[start + j];
                let v = a[start + j + half] * w;
                a[start + j] = u + v;
                a[start + j + half] = u - v;
                w = w * w_step;
            }
            start += len;
        }
        len <<= 1;
    }
    for v in a.iter_mut() {
        *v = *v / Complex::new(n as f64, 0.0);
    }
}

/// Bluestein chirp-z transform for arbitrary length N >= 1 (O(N log N)).
fn fft_bluestein(signal: &[f64]) -> Vec<Complex> {
    let n = signal.len();
    let m = (2 * n - 1).next_power_of_two().max(1);
    // b[k] = x[k] * e^{+i pi k^2 / N}, k = 0..N-1
    let mut b = vec![Complex::new(0.0, 0.0); m];
    for (k, &x) in signal.iter().enumerate() {
        let phase = std::f64::consts::PI * (k * k) as f64 / n as f64;
        b[k] = Complex::new(x, 0.0) * cexp(phase);
    }
    // c[j] = e^{-i pi (j - (N-1))^2 / N}, j = 0..2N-2
    let mut c = vec![Complex::new(0.0, 0.0); m];
    for j in 0..(2 * n - 1) {
        let d = j as i64 - (n as i64 - 1);
        let phase = -std::f64::consts::PI * (d * d) as f64 / n as f64;
        c[j] = cexp(phase);
    }
    let mut fb = b;
    let mut fc = c;
    fft_radix2(&mut fb);
    fft_radix2(&mut fc);
    for i in 0..m {
        fb[i] = fb[i] * fc[i];
    }
    // ifft_radix2(fb)[i] = (1/m) sum_l fb[l] e^{+2 pi i l i / m} = (b (*) c)[i]
    // by the convolution theorem for zero-padded circular convolution.
    let mut conv = fb;
    ifft_radix2(&mut conv);
    // X[k] = e^{+i pi k^2 / N} * conv[k + N - 1]
    let mut out = vec![Complex::new(0.0, 0.0); n];
    for k in 0..n {
        let phase = std::f64::consts::PI * (k * k) as f64 / n as f64;
        out[k] = cexp(phase) * conv[k + n - 1];
    }
    out
}

/// Forward FFT (unnormalized). Supports any length N >= 1.
pub fn fft(signal: &[f64]) -> Vec<Complex> {
    let n = signal.len();
    assert!(n >= 1, "fft requires at least one sample");
    if n == 1 {
        return vec![Complex::new(signal[0], 0.0)];
    }
    if n.is_power_of_two() {
        let mut a: Vec<Complex> = signal.iter().map(|&x| Complex::new(x, 0.0)).collect();
        fft_radix2(&mut a);
        a
    } else {
        fft_bluestein(signal)
    }
}

/// Inverse FFT (normalized by 1/N). Supports any length N >= 1.
/// Returns the real part; for spectra of a real signal this is the full result.
pub fn ifft(spectrum: &[Complex]) -> Vec<f64> {
    let n = spectrum.len();
    assert!(n >= 1, "ifft requires at least one sample");
    if n == 1 {
        return vec![spectrum[0].re];
    }
    if n.is_power_of_two() {
        let mut a = spectrum.to_vec();
        ifft_radix2(&mut a);
        a.iter().map(|c| c.re).collect()
    } else {
        // IFFT = (1/N) conj(FFT(conj(X))). Split conj(X) into real data parts:
        // conj(X) = a + i b with a = Re(X), b = -Im(X). Then
        // FFT(conj(X))[k] = FFT(a)[k] + i FFT(b)[k], and
        // conj(FFT(conj(X)))[k].re = FFT(a)[k].re - FFT(b)[k].im.
        let a: Vec<f64> = spectrum.iter().map(|c| c.re).collect();
        let b: Vec<f64> = spectrum.iter().map(|c| -c.im).collect();
        let fa = fft(&a);
        let fb = fft(&b);
        let mut out = vec![0.0f64; n];
        for k in 0..n {
            out[k] = (fa[k].re - fb[k].im) / n as f64;
        }
        out
    }
}

/// Number of one-sided bins (0..=floor(n/2)) for a signal of length n.
fn one_sided_bins(n: usize) -> usize {
    n / 2 + 1
}

/// One-sided periodogram magnitudes (volts), index 0 = DC.
fn periodogram_magnitudes(signal: &[f64]) -> Vec<f64> {
    let mut spec = fft(signal);
    let n = signal.len();
    let half = one_sided_bins(n);
    spec.truncate(half);
    let mut mag = vec![0.0; half];
    for (k, c) in spec.iter().enumerate() {
        let amp = if k == 0 || (n % 2 == 0 && k == n / 2) {
            c.norm() / n as f64
        } else {
            2.0 * c.norm() / n as f64
        };
        mag[k] = amp;
    }
    mag
}

/// Window functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    Rectangular,
    Hann,
    Hamming,
    BlackmanHarris,
    FlatTop,
}

/// Window coefficients of length n (n >= 1).
pub fn window_coeffs(window: Window, n: usize) -> Vec<f64> {
    assert!(n >= 1, "window requires n >= 1");
    if n == 1 {
        return vec![1.0];
    }
    let mut w = vec![0.0; n];
    for (i, item) in w.iter_mut().enumerate() {
        let x = 2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64;
        *item = match window {
            Window::Rectangular => 1.0,
            Window::Hann => 0.5 * (1.0 - x.cos()),
            Window::Hamming => 0.54 - 0.46 * x.cos(),
            Window::BlackmanHarris => {
                let a0 = 0.35875;
                let a1 = 0.48829;
                let a2 = 0.14128;
                let a3 = 0.01168;
                a0 - a1 * x.cos() + a2 * (2.0 * x).cos() - a3 * (3.0 * x).cos()
            }
            Window::FlatTop => {
                // Harris (1978) flat-top, 5 terms
                let a0 = 0.21557895;
                let a1 = 0.41663158;
                let a2 = 0.27726323;
                let a3 = 0.08357895;
                let a4 = 0.00694764;
                a0 - a1 * x.cos() + a2 * (2.0 * x).cos() - a3 * (3.0 * x).cos() + a4 * (4.0 * x).cos()
            }
        };
    }
    w
}

/// Coherent gain (amplitude scale factor): mean of the window.
pub fn coherent_gain(window: Window, n: usize) -> f64 {
    if n == 0 {
        return 0.0;
    }
    let w = window_coeffs(window, n);
    w.iter().sum::<f64>() / n as f64
}

/// Equivalent noise bandwidth in bins: N * sum(w^2) / (sum w)^2.
pub fn enbw_bins(window: Window, n: usize) -> f64 {
    if n == 0 {
        return 0.0;
    }
    let w = window_coeffs(window, n);
    let s1: f64 = w.iter().sum();
    let s2: f64 = w.iter().map(|v| v * v).sum();
    if s1 == 0.0 {
        return 0.0;
    }
    n as f64 * s2 / (s1 * s1)
}

/// Equivalent noise bandwidth in Hz.
pub fn enbw_hz(window: Window, n: usize, fs: f64) -> f64 {
    enbw_bins(window, n) * fs / n as f64
}

/// Welch one-sided PSD with segment length & overlap (samples), V^2/Hz.
pub fn welch_psd(signal: &[f64], fs: f64, segment_len: usize, overlap: usize, window: Window) -> Vec<f64> {
    assert!(fs > 0.0, "fs must be positive");
    assert!(segment_len >= 1, "segment length must be >= 1");
    assert!(overlap < segment_len, "overlap must be smaller than segment length");
    let n_sig = signal.len();
    assert!(segment_len <= n_sig, "segment length must not exceed signal length");
    let step = segment_len - overlap;
    let n_seg = (n_sig - segment_len) / step + 1;
    let half = one_sided_bins(segment_len);
    let mut psd = vec![0.0; half];
    let mut count = 0usize;
    let w = window_coeffs(window, segment_len);
    let sum_w2: f64 = w.iter().map(|v| v * v).sum();
    for s in 0..n_seg {
        let start = s * step;
        let seg = &signal[start..start + segment_len];
        let tapered: Vec<f64> = seg.iter().zip(w.iter()).map(|(x, wv)| x * wv).collect();
        let spec = fft(&tapered);
        for (k, &c_spec) in spec.iter().enumerate().take(half) {
            let p = c_spec.norm_sqr() / (fs * sum_w2);
            let is_edge = k == 0 || (segment_len % 2 == 0 && k == segment_len / 2);
            psd[k] += if is_edge { p } else { 2.0 * p };
        }
        count += 1;
    }
    for p in psd.iter_mut() {
        *p /= count as f64;
    }
    psd
}

/// Welch PSD in dB (10*log10(V^2/Hz)); non-positive bins floored at 1e-30.
pub fn welch_psd_db(signal: &[f64], fs: f64, segment_len: usize, overlap: usize, window: Window) -> Vec<f64> {
    const FLOOR: f64 = 1e-30;
    welch_psd(signal, fs, segment_len, overlap, window)
        .iter()
        .map(|p| 10.0 * p.max(FLOOR).log10())
        .collect()
}

/// STFT result: `magnitudes[frame][bin]`, columns are one-sided frequency bins.
#[derive(Debug, Clone)]
pub struct StftResult {
    pub times: Vec<f64>,
    pub frequencies: Vec<f64>,
    pub magnitudes: Vec<Vec<f64>>,
}

/// Short-time Fourier transform magnitude matrix (one-sided, volts).
pub fn stft_spectrogram(signal: &[f64], fs: f64, segment_len: usize, hop: usize, window: Window) -> StftResult {
    assert!(fs > 0.0, "fs must be positive");
    assert!(segment_len >= 1 && hop >= 1, "segment length and hop must be >= 1");
    let n_sig = signal.len();
    assert!(segment_len <= n_sig, "segment length must not exceed signal length");
    let w = window_coeffs(window, segment_len);
    let sum_w: f64 = w.iter().sum();
    assert!(sum_w > 0.0, "window has zero sum");
    let half = one_sided_bins(segment_len);
    let mut times = Vec::new();
    let mut mags = Vec::new();
    let mut start = 0;
    while start + segment_len <= n_sig {
        let seg = &signal[start..start + segment_len];
        let tapered: Vec<f64> = seg.iter().zip(w.iter()).map(|(x, wv)| x * wv).collect();
        let spec = fft(&tapered);
        let mut row = vec![0.0; half];
        for (k, c) in spec.iter().enumerate().take(half) {
            let is_edge = k == 0 || (segment_len % 2 == 0 && k == segment_len / 2);
            row[k] = if is_edge {
                c.norm() / sum_w
            } else {
                2.0 * c.norm() / sum_w
            };
        }
        times.push(start as f64 / fs + segment_len as f64 / (2.0 * fs));
        mags.push(row);
        start += hop;
    }
    let frequencies: Vec<f64> = (0..half).map(|k| k as f64 * fs / segment_len as f64).collect();
    StftResult { times, frequencies, magnitudes: mags }
}

/// Detected spectral peak.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peak {
    pub freq_hz: f64,
    pub magnitude: f64,
    pub power: f64,
}

/// Detect local maxima in the one-sided magnitude spectrum.
/// Only bins above `threshold_frac` of the global max are reported (exclusive DC).
pub fn spectral_peaks(signal: &[f64], fs: f64, threshold_frac: f64) -> Vec<Peak> {
    let n = signal.len();
    assert!(n >= 1, "signal must be non-empty");
    let mag = periodogram_magnitudes(signal);
    if mag.is_empty() {
        return Vec::new();
    }
    let max = mag.iter().cloned().fold(0.0f64, f64::max);
    if max <= 0.0 {
        return Vec::new();
    }
    let threshold = max * threshold_frac;
    let mut peaks = Vec::new();
    for k in 1..mag.len() {
        let is_local = (k == 1 || mag[k] > mag[k - 1]) && (k + 1 >= mag.len() || mag[k] >= mag[k + 1]);
        if is_local && mag[k] >= threshold {
            let freq = k as f64 * fs / n as f64;
            let power = mag[k] * mag[k] / 2.0;
            peaks.push(Peak { freq_hz: freq, magnitude: mag[k], power });
        }
    }
    peaks.sort_by(|a, b| b.magnitude.partial_cmp(&a.magnitude).unwrap_or(std::cmp::Ordering::Equal));
    peaks
}

/// Estimate the fundamental peak bin (excluding DC).
fn fundamental_bin(signal: &[f64]) -> Option<usize> {
    let spec = fft(signal);
    let half = one_sided_bins(signal.len());
    let mut best = None;
    let mut best_mag = 0.0;
    for k in 1..half {
        let m = spec[k].norm();
        if m > best_mag {
            best_mag = m;
            best = Some(k);
        }
    }
    best
}

/// Total harmonic distortion (THD %):
/// sqrt(sum of power in bins around harmonics 2..M) / sqrt(power at fundamental) * 100.
pub fn total_harmonic_distortion(signal: &[f64], _fs: f64) -> f64 {
    let n = signal.len();
    assert!(n >= 1);
    let spec = fft(signal);
    let half = one_sided_bins(n);
    let fund = match fundamental_bin(signal) {
        Some(k) => k,
        None => return 0.0,
    };
    let fund_power = spec[fund].norm_sqr();
    if fund_power <= 0.0 {
        return 0.0;
    }
    let mut harm_power = 0.0;
    let mut m = 2usize;
    loop {
        let target = fund * m;
        if target >= half {
            break;
        }
        let lo = target.saturating_sub(1);
        let hi = (target + 1).min(half - 1);
        let mut sum = 0.0;
        for k in lo..=hi {
            sum += spec[k].norm_sqr();
        }
        harm_power += sum;
        m += 1;
    }
    100.0 * (harm_power / fund_power).sqrt()
}

/// Signal-to-noise ratio in dB.
/// Signal power = power in bins within +/-2 of the fundamental peak.
/// Noise = total power - signal power. SNR = 10*log10(P_signal/P_noise);
/// returns f64::INFINITY if noise is ~0.
pub fn signal_to_noise_ratio(signal: &[f64], _fs: f64) -> f64 {
    let n = signal.len();
    assert!(n >= 1);
    let spec = fft(signal);
    let half = one_sided_bins(n);
    let mut total = 0.0;
    for k in 0..half {
        let factor = if k == 0 || (n % 2 == 0 && k == n / 2) { 1.0 } else { 2.0 };
        total += spec[k].norm_sqr() * factor;
    }
    let fund = match fundamental_bin(signal) {
        Some(k) => k,
        None => return f64::INFINITY,
    };
    let lo = fund.saturating_sub(2);
    let hi = (fund + 2).min(half - 1);
    let mut sig = 0.0;
    for k in lo..=hi {
        let factor = if k == 0 || (n % 2 == 0 && k == n / 2) { 1.0 } else { 2.0 };
        sig += spec[k].norm_sqr() * factor;
    }
    let noise = total - sig;
    if noise <= 0.0 {
        return f64::INFINITY;
    }
    10.0 * (sig / noise).log10()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(n: usize, freq: f64, fs: f64, amp: f64) -> Vec<f64> {
        (0..n).map(|i| amp * (2.0 * std::f64::consts::PI * freq * i as f64 / fs).sin()).collect()
    }

    fn parseval_error(signal: &[f64]) -> f64 {
        let n = signal.len() as f64;
        let spec = fft(signal);
        let time_energy: f64 = signal.iter().map(|v| v * v).sum();
        let spec_energy: f64 = spec.iter().map(|c| c.norm_sqr()).sum::<f64>() / n;
        let denom = time_energy.abs().max(1e-300);
        (time_energy - spec_energy).abs() / denom
    }

    fn lcg(seed: &mut u64) -> f64 {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (*seed >> 33) as f64 / (1u64 << 31) as f64 // [0,1)
    }

    #[test]
    fn fft_radix2_parseval_and_tone() {
        let fs = 1000.0;
        let n = 256usize;
        let freq = (fs / n as f64) * 10.0; // bin-aligned
        let sig = tone(n, freq, fs, 1.5);
        let spec = fft(&sig);
        let peak = spec.iter().enumerate().skip(1).take(n / 2)
            .max_by(|a, b| a.1.norm().partial_cmp(&b.1.norm()).unwrap()).unwrap();
        let mag = 2.0 * peak.1.norm() / n as f64;
        assert!((mag - 1.5).abs() < 1e-10, "amplitude {mag}");
        let peak_freq = peak.0 as f64 * fs / n as f64;
        assert!((peak_freq - freq).abs() < 1e-9);
        assert!(parseval_error(&sig) < 1e-11);
    }

    #[test]
    fn fft_bluestein_arbitrary_lengths_parseval() {
        for &n in &[1usize, 3, 7, 100, 1000, 777, 1023] {
            let mut sig = vec![0.0f64; n];
            let mut seed = 12345u64;
            for v in sig.iter_mut() {
                *v = lcg(&mut seed) - 0.5;
            }
            let err = parseval_error(&sig);
            assert!(err < 1e-11, "n={n} parseval err {err}");
            let spec = fft(&sig);
            let rec = ifft(&spec);
            let max_err = sig.iter().zip(rec.iter()).map(|(a, b)| (a - b).abs()).fold(0.0f64, f64::max);
            assert!(max_err < 1e-10, "n={n} ifft max err {max_err}");
        }
    }

    #[test]
    fn ifft_roundtrip_radix2() {
        let n = 128usize;
        let sig = tone(n, 50.0, 1000.0, 0.7);
        let spec = fft(&sig);
        let rec = ifft(&spec);
        let max_err = sig.iter().zip(rec.iter()).map(|(a, b)| (a - b).abs()).fold(0.0f64, f64::max);
        assert!(max_err < 1e-12);
    }

    #[test]
    fn windows_gain_and_enbw() {
        let n = 256;
        for w in [Window::Rectangular, Window::Hann, Window::Hamming, Window::BlackmanHarris, Window::FlatTop] {
            let cg = coherent_gain(w, n);
            assert!(cg > 0.0 && cg <= 1.0, "{w:?} coherent gain {cg}");
            let enbw = enbw_bins(w, n);
            assert!(enbw >= 0.9 && enbw < 4.5, "{w:?} ENBW {enbw}");
        }
        assert!((coherent_gain(Window::Rectangular, n) - 1.0).abs() < 1e-12);
        let _ = enbw_hz(Window::Hann, n, 1000.0);
    }

    #[test]
    fn welch_psd_tone_peak_and_integrated_power() {
        let fs = 1000.0;
        let n = 2048usize;
        let seg = 256usize;
        let overlap = 128;
        let freq = 100.0; // off-bin tone (100 / (1000/256) = 25.6 bins)
        let sig = tone(n, freq, fs, 1.0);
        let psd = welch_psd(&sig, fs, seg, overlap, Window::Hann);
        let peak = psd.iter().enumerate().skip(1)
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap()).unwrap();
        let peak_freq = peak.0 as f64 * fs / seg as f64;
        assert!((peak_freq - freq).abs() < fs / seg as f64);
        let df = fs / seg as f64;
        let integrated: f64 = psd.iter().sum::<f64>() * df;
        assert!((integrated - 0.5).abs() < 0.1, "integrated {integrated}");
        let db = welch_psd_db(&sig, fs, seg, overlap, Window::Hann);
        assert_eq!(db.len(), psd.len());
        assert!(db.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn stft_spectrogram_shape_and_peak_time() {
        let fs = 2000.0;
        let n = 1000usize;
        let freq = 200.0;
        let sig = tone(n, freq, fs, 2.0);
        let seg = 128usize;
        let hop = 32usize;
        let stft = stft_spectrogram(&sig, fs, seg, hop, Window::Hann);
        assert_eq!(stft.magnitudes.len(), (n - seg) / hop + 1);
        assert_eq!(stft.magnitudes[0].len(), one_sided_bins(seg));
        assert_eq!(stft.frequencies.len(), one_sided_bins(seg));
        for row in stft.magnitudes.iter() {
            let peak = row.iter().enumerate().skip(1)
                .max_by(|a, b| a.1.partial_cmp(b.1).unwrap()).unwrap();
            let peak_freq = stft.frequencies[peak.0];
            assert!((peak_freq - freq).abs() < fs / seg as f64);
            assert!(*peak.1 > 1.0);
        }
        assert!(stft.times.windows(2).all(|w| w[1] > w[0]));
    }

    #[test]
    fn spectral_peaks_tone() {
        let fs = 1000.0;
        let n = 512usize;
        let freq = 100.0;
        let sig = tone(n, freq, fs, 2.0);
        let peaks = spectral_peaks(&sig, fs, 0.5);
        assert!(!peaks.is_empty());
        let top = peaks[0];
        assert!((top.freq_hz - freq).abs() < fs / n as f64);
        assert!((top.magnitude - 2.0).abs() < 0.2);
    }

    #[test]
    fn thd_pure_tone_zero_and_harmonic_known() {
        let fs = 10000.0;
        let n = 2048usize;
        let fund = 200.0;
        let sig = tone(n, fund, fs, 1.0);
        let thd = total_harmonic_distortion(&sig, fs);
        assert!(thd < 1.0, "pure-tone THD {thd}");
        let sig2: Vec<f64> = (0..n)
            .map(|i| 1.0 * (2.0 * std::f64::consts::PI * fund * i as f64 / fs).sin()
                + 0.1 * (2.0 * std::f64::consts::PI * 5.0 * fund * i as f64 / fs).sin())
            .collect();
        let thd2 = total_harmonic_distortion(&sig2, fs);
        assert!((thd2 - 10.0).abs() < 2.5, "THD {thd2}");
    }

    #[test]
    fn snr_tone_plus_noise() {
        let fs = 2000.0;
        let n = 8192usize;
        let fund = 200.0;
        let amp = 1.0;
        let noise_sigma = 0.1;
        let mut seed = 424242u64;
        let mut sig = vec![0.0; n];
        for (i, v) in sig.iter_mut().enumerate() {
            let tone = amp * (2.0 * std::f64::consts::PI * fund * i as f64 / fs).sin();
            let u1 = lcg(&mut seed).max(1e-300);
            let u2 = lcg(&mut seed);
            let g = (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos();
            *v = tone + noise_sigma * g;
        }
        let snr = signal_to_noise_ratio(&sig, fs);
        let ref_snr = 10.0 * ((amp * amp / 2.0) / (noise_sigma * noise_sigma)).log10();
        assert!((snr - ref_snr).abs() < 4.0, "snr {snr} ref {ref_snr}");
    }
}
