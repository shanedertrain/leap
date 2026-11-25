//! Reliability & survival SVG plots (GPL-3.0-or-later).
//!
//! Three plot renderers built on plotters:
//!
//! * [`render_kaplan_meier_svg`]: right-continuous multi-group step curves
//!   S(t) with a shaded 95% confidence band (log-log transform), `+`
//!   censoring tick marks, a legend and a Log-Rank p-value annotation.
//! * [`render_weibull_prob_svg`]: Weibull/Lognormal probability-paper plot
//!   (ln(life) vs ln(-ln(1-F))) with median-rank positions, a fitted straight
//!   line and 95% confidence bounds.
//! * [`render_alt_life_stress_svg`]: life vs transformed-stress plot showing
//!   failure/censored points at each stress level, fitted B10/B50 life lines
//!   and a use-stress extrapolation marker.
//!
//! All renderers return deterministic SVG strings (no timestamps, no
//! randomness).

use plotters::chart::ChartBuilder;
use plotters::element::{Circle, Polygon, Text};
#[cfg(test)]
use leap_core::Units;
use plotters::prelude::*;
use plotters::series::{DashedLineSeries, LineSeries, PointSeries};
use plotters::style::{FontStyle, RGBColor, ShapeStyle};

use crate::svg::SvgError;

// ---------------------------------------------------------------------------
// Shared types
// ---------------------------------------------------------------------------

/// Options shared by the reliability renderers.
#[derive(Debug, Clone)]
pub struct ReliabilityPlotOptions {
    pub width: u32,
    pub height: u32,
    pub title: Option<String>,
    pub x_label: Option<String>,
    pub y_label: Option<String>,
}

impl Default for ReliabilityPlotOptions {
    fn default() -> Self {
        Self {
            width: 720,
            height: 520,
            title: None,
            x_label: None,
            y_label: None,
        }
    }
}

/// One reliability observation: `time` (or `life`) and whether it is a
/// failure (`true`) or censored (`false`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReliabilityObs {
    pub time: f64,
    pub event: bool,
}

#[derive(Debug, Clone)]
pub struct KaplanMeierGroup {
    pub name: String,
    pub obs: Vec<ReliabilityObs>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeibullProbKind {
    Weibull,
    Lognormal,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StressTransform {
    /// Arrhenius: x = 1/stress (stress is temperature, e.g. K).
    Arrhenius,
    /// Inverse-power: x = stress^exponent.
    InversePower(f64),
}

impl StressTransform {
    pub fn x(&self, stress: f64) -> f64 {
        match self {
            StressTransform::Arrhenius => 1.0 / stress,
            StressTransform::InversePower(p) => stress.powf(*p),
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            StressTransform::Arrhenius => "1/T",
            StressTransform::InversePower(_) => "stress^p",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AltObservation {
    pub stress: f64,
    pub life: f64,
    pub event: bool,
}

#[derive(Debug, Clone)]
pub struct AltInput<'a> {
    pub obs: &'a [AltObservation],
    pub transform: StressTransform,
    /// Stress at which the product will be used. A marker is drawn on the
    /// fitted lines at this stress; if it is outside the observed range the
    /// marker is annotated as extrapolated.
    pub use_stress: f64,
}

// ---------------------------------------------------------------------------
// Colors
// ---------------------------------------------------------------------------

const FONT: &str = "sans-serif";
const PALETTE: [RGBColor; 6] = [
    RGBColor(0x33, 0x66, 0xbb), // blue
    RGBColor(0xcc, 0x33, 0x22), // red
    RGBColor(0x44, 0x88, 0x44), // green
    RGBColor(0x88, 0x44, 0xbb), // purple
    RGBColor(0xbb, 0x88, 0x22), // brown/gold
    RGBColor(0x22, 0x99, 0x99), // teal
];

fn group_color(i: usize) -> RGBColor {
    PALETTE[i % PALETTE.len()]
}

fn lighten(c: RGBColor, f: f64) -> RGBColor {
    let f = f.clamp(0.0, 1.0);
    RGBColor(
        (c.0 as f64 + (255.0 - c.0 as f64) * f) as u8,
        (c.1 as f64 + (255.0 - c.1 as f64) * f) as u8,
        (c.2 as f64 + (255.0 - c.2 as f64) * f) as u8,
    )
}

// ---------------------------------------------------------------------------
// Log-rank test (multi-group, ties handled)
// ---------------------------------------------------------------------------

/// Regularized upper incomplete gamma Q(a, x) (Numerical Recipes).
fn upper_incomplete_gamma(a: f64, x: f64) -> f64 {
    if a <= 0.0 || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return 1.0;
    }
    if x < a + 1.0 {
        // Series expansion for the lower regularized gamma P, return 1 - P.
        let ln_gamma_a = ln_gamma(a);
        let mut sum = 1.0 / a;
        let mut term = 1.0 / a;
        for i in 1..=400 {
            term *= x / (a + i as f64);
            sum += term;
            if term.abs() < sum.abs() * 1e-12 {
                break;
            }
        }
        let p = sum * (-x + a * x.ln() - ln_gamma_a).exp();
        (1.0 - p).clamp(0.0, 1.0)
    } else {
        // Continued fraction for the upper regularized gamma.
        let max_iter = 400;
        let eps = 1e-12;
        let fpg = -x + a * x.ln() - ln_gamma(a);
        let mut b = x + 1.0 - a;
        let mut c = 1.0 / 1e-300;
        let mut d = 1.0 / b;
        let mut h = d;
        for i in 1..=max_iter {
            let i = i as f64;
            let an = -i * (i - a);
            b += 2.0;
            d = an * d + b;
            if d.abs() < 1e-300 {
                d = 1e-300;
            }
            c = b + an / c;
            if c.abs() < 1e-300 {
                c = 1e-300;
            }
            d = 1.0 / d;
            let delta = d * c;
            h *= delta;
            if (delta - 1.0).abs() < eps {
                break;
            }
        }
        (h * (fpg).exp()).clamp(0.0, 1.0)
    }
}

/// ln(Gamma(a)) via Lanczos approximation (g = 7, 9 coefficients).
fn ln_gamma(x: f64) -> f64 {
    const LANCZOS: [f64; 9] = [
        0.99999999999980993,
        676.5203681218851,
        -1259.1392167224028,
        771.32342877765313,
        -176.61502916214059,
        12.507343278686905,
        -0.13857109526572012,
        9.9843695780195716e-6,
        1.5056327351493116e-7,
    ];
    if x < 0.5 {
        // Reflection formula: ln Γ(x) = ln(π / sin(πx)) - ln Γ(1 - x).
        return std::f64::consts::PI.ln()
            - (std::f64::consts::PI * x).sin().ln()
            - ln_gamma(1.0 - x);
    }
    let x = x - 1.0;
    let mut acc = LANCZOS[0];
    for (i, &c) in LANCZOS[1..].iter().enumerate() {
        acc += c / (x + (i + 1) as f64);
    }
    let t = x + 7.5;
    0.5 * (2.0 * std::f64::consts::PI).ln() + (x + 0.5) * t.ln()
        - t
        + acc.ln()
}

fn chi2_sf(chi2: f64, df: u32) -> f64 {
    if df == 0 {
        return if chi2 <= 0.0 { 1.0 } else { 0.0 };
    }
    if chi2 <= 0.0 {
        return 1.0;
    }
    upper_incomplete_gamma(df as f64 / 2.0, chi2 / 2.0)
}

/// Multi-group Log-Rank test. Returns `(chi2, p_value, df)`. Only groups with
/// at least one event count toward the test; `df = number_of_groups - 1`.
fn log_rank_test(groups: &[Vec<ReliabilityObs>]) -> (f64, f64, u32) {
    let k = groups.len();
    if k < 2 {
        return (0.0, f64::NAN, 0);
    }
    // Collect unique event times.
    let mut event_times: Vec<f64> = Vec::new();
    for g in groups {
        for o in g {
            if o.event {
                if !event_times.contains(&o.time) {
                    event_times.push(o.time);
                }
            }
        }
    }
    event_times.sort_by(|a, b| a.partial_cmp(b).unwrap());

    let mut o: Vec<f64> = vec![0.0; k]; // observed events
    let mut e: Vec<f64> = vec![0.0; k]; // expected events
    let mut v: Vec<f64> = vec![0.0; k]; // variance contributions

    for &t in &event_times {
        let n_i: usize = groups
            .iter()
            .map(|g| g.iter().filter(|o| o.time >= t).count())
            .sum();
        if n_i == 0 {
            continue;
        }
        let d_i: usize = groups
            .iter()
            .map(|g| g.iter().filter(|o| o.time == t && o.event).count())
            .sum::<usize>();
        if d_i == 0 {
            continue;
        }
        let shrink = if n_i > 1 {
            (n_i - d_i) as f64 / (n_i - 1) as f64
        } else {
            0.0
        };
        for (gi, g) in groups.iter().enumerate() {
            let n_ik = g.iter().filter(|o| o.time >= t).count();
            let d_ik = g.iter().filter(|o| o.time == t && o.event).count();
            if n_ik == 0 {
                continue;
            }
            let pi = n_ik as f64 / n_i as f64;
            o[gi] += d_ik as f64;
            e[gi] += d_i as f64 * pi;
            v[gi] += d_i as f64 * pi * (1.0 - pi) * shrink;
        }
    }

    let mut chi2 = 0.0;
    for gi in 0..k {
        if v[gi] > 0.0 {
            chi2 += (o[gi] - e[gi]).powi(2) / v[gi];
        }
    }
    let df = (k - 1) as u32;
    let p = chi2_sf(chi2, df);
    (chi2, p, df)
}

// ---------------------------------------------------------------------------
// Kaplan-Meier
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct KMPoint {
    pub time: f64,
    pub s: f64,
    pub lower: f64,
    pub upper: f64,
}

/// Compute the Kaplan-Meier estimate and its 95% log-log CI.
/// Returns one `KMPoint` per distinct event time (plus a unit step at t=0).
pub fn kaplan_meier(obs: &[ReliabilityObs]) -> Vec<KMPoint> {
    let mut times: Vec<f64> = obs.iter().map(|o| o.time).collect();
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());

    // Distinct event times.
    let mut event_times: Vec<f64> = Vec::new();
    for &t in &times {
        if !event_times.contains(&t)
            && obs.iter().any(|o| o.event && o.time == t)
        {
            event_times.push(t);
        }
    }
    if event_times.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut s = 1.0f64;
    let mut se_sq_sum = 0.0f64;
    for &t in &event_times {
        let n_i = obs.iter().filter(|o| o.time >= t).count() as f64;
        let d_i = obs.iter().filter(|o| o.time == t && o.event).count() as f64;
        if n_i <= 0.0 || d_i <= 0.0 {
            continue;
        }
        s *= 1.0 - d_i / n_i;
        if n_i > d_i {
            se_sq_sum += d_i / (n_i * (n_i - d_i));
        }
        let (lower, upper) = if s <= 0.0 {
            (0.0, 0.0)
        } else {
            let ln_s = s.ln();
            if ln_s >= 0.0 {
                (s, s)
            } else {
                // Standard log-log CI: ln(-ln S) is approximated normal with
                // se = sqrt(sum d_i / (n_i (n_i - d_i))).
                let se = se_sq_sum.sqrt();
                let l = (-ln_s).ln(); // ln(-ln S)
                let z = 1.959_964_f64;
                let l_lo = l - z * se;
                let l_hi = l + z * se;
                // Larger ln(-ln S) <=> smaller S.
                let upper_s = (-(l_lo).exp()).exp();
                let lower_s = (-(l_hi).exp()).exp();
                (lower_s.max(0.0), upper_s.min(1.0))
            }
        };
        out.push(KMPoint {
            time: t,
            s,
            lower,
            upper,
        });
    }
    out
}

/// Survival value at time `t` (right-continuous) for a KM point set.
fn s_at(points: &[KMPoint], t: f64) -> f64 {
    let mut s = 1.0;
    for p in points {
        if p.time <= t {
            s = p.s;
        } else {
            break;
        }
    }
    s
}

fn step_points(points: &[KMPoint], x_end: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    out.push((0.0, 1.0));
    let mut prev = 1.0;
    for p in points {
        out.push((p.time, prev));
        out.push((p.time, p.s));
        prev = p.s;
    }
    out.push((x_end, prev));
    out
}

fn band_polygon(points: &[KMPoint], x_end: f64) -> Vec<(f64, f64)> {
    let mut poly = Vec::new();
    poly.push((0.0, 1.0)); // upper at t=0
    let mut u = 1.0;
    for p in points {
        poly.push((p.time, u));
        poly.push((p.time, p.upper));
        u = p.upper;
    }
    poly.push((x_end, u));
    // Lower edge back in reverse.
    let mut l = points.last().map(|p| p.lower).unwrap_or(1.0);
    poly.push((x_end, l));
    for i in (0..points.len()).rev() {
        let p = &points[i];
        poly.push((p.time, l));
        let prev_lower = if i == 0 { 1.0 } else { points[i - 1].lower };
        poly.push((p.time, prev_lower));
        l = prev_lower;
    }
    poly.push((0.0, l));
    poly
}

/// Render a multi-group Kaplan-Meier step plot to SVG.
pub fn render_kaplan_meier_svg(
    groups: &[KaplanMeierGroup],
    options: &ReliabilityPlotOptions,
) -> Result<String, SvgError> {
    if groups.is_empty() {
        return Err(SvgError::InvalidSpec("kaplan-meier requires at least one group".into()));
    }
    for g in groups {
        if g.obs.is_empty() {
            return Err(SvgError::InvalidSpec("kaplan-meier group has no observations".into()));
        }
        for o in &g.obs {
            if !o.time.is_finite() || o.time < 0.0 {
                return Err(SvgError::InvalidSpec("kaplan-meier time must be finite and >= 0".into()));
            }
        }
    }

    let curves: Vec<Vec<KMPoint>> = groups.iter().map(|g| kaplan_meier(&g.obs)).collect();
    let x_max = groups
        .iter()
        .flat_map(|g| g.obs.iter())
        .map(|o| o.time)
        .fold(0.0_f64, f64::max);
    let x_end = x_max * 1.05 + 1e-9;

    // Log-rank test annotation.
    let flat: Vec<Vec<ReliabilityObs>> = groups.iter().map(|g| g.obs.clone()).collect();
    let (_, p, _) = log_rank_test(&flat);
    let annotation = if groups.len() >= 2 && p.is_finite() {
        format!("Log-Rank p = {p:.4}")
    } else {
        "Log-Rank n/a".to_string()
    };

    let title = options.title.as_deref().unwrap_or("Kaplan-Meier Survival").to_string();
    let x_label = options.x_label.as_deref().unwrap_or("Time").to_string();
    let y_label = options.y_label.as_deref().unwrap_or("Survival S(t)").to_string();

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&plotters::style::WHITE).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                &title,
                (FONT, 16, FontStyle::Bold, &plotters::style::BLACK)
                    .into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(64)
            .margin(8)
            .build_cartesian_2d(0.0..x_end, 0.0..1.0)
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc(&x_label)
            .y_desc(&y_label)
            .x_labels(5)
            .y_labels(5)
            .draw()
            .map_err(backend_err)?;

        // Confidence bands + step curves + censor ticks per group.
        for (gi, (g, pts)) in groups.iter().zip(curves.iter()).enumerate() {
            let color = group_color(gi);
            // Band.
            if !pts.is_empty() {
                let poly = band_polygon(pts, x_end);
                let style = ShapeStyle::from(lighten(color, 0.65)).filled().stroke_width(0);
                chart
                    .draw_series(std::iter::once(Polygon::new(poly, style)))
                    .map_err(backend_err)?;
            }
            // Step curve.
            let step = step_points(pts, x_end);
            let line_style = ShapeStyle::from(color).stroke_width(2);
            chart
                .draw_series(LineSeries::new(step, line_style))
                .map_err(backend_err)?;
            // `+` censoring ticks.
            let censored: Vec<(f64, f64)> = g
                .obs
                .iter()
                .filter(|o| !o.event && o.time <= x_end)
                .map(|o| (o.time, s_at(pts, o.time)))
                .collect();
            for (t, y) in censored {
                let t_draw = t.min(x_end);
                let tick_style = (FONT, 12, &color).into_text_style(&root);
                chart
                    .plotting_area()
                    .draw(&Text::new("+", (t_draw, y), tick_style))
                    .map_err(backend_err)?;
            }
        }

        // Log-rank annotation.
        let ann_style = (FONT, 13, FontStyle::Bold, &plotters::style::BLACK)
            .into_text_style(&root);
        chart
            .plotting_area()
            .draw(&Text::new(annotation, (x_end * 0.04, 0.93), ann_style))
            .map_err(backend_err)?;

        // Legend (root-level, like svg.rs).
        draw_reliability_legend(
            &root,
            options,
            &groups.iter().map(|g| g.name.clone()).collect::<Vec<_>>(),
            PALETTE,
        )?;
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// Weibull / Lognormal probability paper plot
// ---------------------------------------------------------------------------

/// Median-rank plotting position (Kaplan): F = (i - 0.3) / (n + 0.4).
fn median_rank_positions(n: usize) -> Vec<f64> {
    (1..=n)
        .map(|i| (i as f64 - 0.3) / (n as f64 + 0.4))
        .collect()
}

fn ln_1m_f(f: f64) -> f64 {
    (1.0 - f).ln()
}

fn transform_weibull(f: f64) -> f64 {
    (-ln_1m_f(f)).ln()
}

/// Standard normal CDF via Abramowitz & Stegun 7.1.26 (error <= 1.5e-7).
fn norm_cdf(x: f64) -> f64 {
    fn erf(z: f64) -> f64 {
        let sign = if z < 0.0 { -1.0 } else { 1.0 };
        let z = z.abs();
        let t = 1.0 / (1.0 + 0.3275911 * z);
        let poly = 0.254829592 * t
            - 0.284496736 * t.powi(2)
            + 1.421413741 * t.powi(3)
            - 1.453152027 * t.powi(4)
            + 1.061405429 * t.powi(5);
        sign * (1.0 - poly * (-z * z).exp())
    }
    0.5 * (1.0 + erf(x / std::f64::consts::SQRT_2))
}

fn norm_pdf(x: f64) -> f64 {
    (-0.5 * x * x).exp() / (2.0 * std::f64::consts::PI).sqrt()
}

/// Inverse standard normal CDF Φ^{-1}(p) by Newton-Raphson on the A&S
/// approximation. Accuracy ~1e-6, plenty for plotting positions.
fn inv_norm_cdf(p: f64) -> f64 {
    if p <= 0.0 {
        return f64::NEG_INFINITY;
    }
    if p >= 1.0 {
        return f64::INFINITY;
    }
    let (p, neg) = if p < 0.5 { (1.0 - p, true) } else { (p, false) };
    let mut x = 2.5 * (p - 0.5);
    for _ in 0..60 {
        let f = norm_cdf(x) - p;
        let fp = norm_pdf(x);
        if fp == 0.0 {
            break;
        }
        let dx = f / fp;
        x -= dx;
        if dx.abs() < 1e-12 {
            break;
        }
    }
    if neg { -x } else { x }
}

/// Fit y = a + b*x by least squares; returns (a, b, se_a, se_b, n, sxx, xbar).
fn lin_regression(xs: &[f64], ys: &[f64]) -> (f64, f64, f64, usize, f64, f64) {
    let n = xs.len();
    let xbar = xs.iter().sum::<f64>() / n as f64;
    let ybar = ys.iter().sum::<f64>() / n as f64;
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    for i in 0..n {
        let dx = xs[i] - xbar;
        sxx += dx * dx;
        sxy += dx * (ys[i] - ybar);
    }
    let b = if sxx > 0.0 { sxy / sxx } else { 0.0 };
    let a = ybar - b * xbar;
    let mut sse = 0.0;
    for i in 0..n {
        let r = ys[i] - (a + b * xs[i]);
        sse += r * r;
    }
    let mse = if n > 2 { sse / (n - 2) as f64 } else { 0.0 };
    (a, b, mse.sqrt(), n, sxx, xbar)
}

/// Render a Weibull/Lognormal probability paper plot.
pub fn render_weibull_prob_svg(
    obs: &[ReliabilityObs],
    kind: WeibullProbKind,
    options: &ReliabilityPlotOptions,
) -> Result<String, SvgError> {
    if obs.is_empty() {
        return Err(SvgError::InvalidSpec("weibull prob plot requires observations".into()));
    }
    for o in obs {
        if !o.time.is_finite() || o.time <= 0.0 {
            return Err(SvgError::InvalidSpec("weibull prob plot requires positive finite times".into()));
        }
    }

    let mut sorted: Vec<ReliabilityObs> = obs.to_vec();
    sorted.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap());
    let n = sorted.len();
    if n < 2 {
        return Err(SvgError::InvalidSpec("weibull prob plot requires at least 2 observations".into()));
    }

    let positions = median_rank_positions(n);
    let mut xs = Vec::with_capacity(n);
    let mut ys = Vec::with_capacity(n);
    for (i, o) in sorted.iter().enumerate() {
        let f = positions[i];
        // Weibull paper: x = ln(-ln(1-F)); Lognormal paper: x = Φ^{-1}(F).
        xs.push(match kind {
            WeibullProbKind::Weibull => transform_weibull(f),
            WeibullProbKind::Lognormal => inv_norm_cdf(f),
        });
        ys.push(o.time.ln());
    }

    let (a, b, sigma, _n, sxx, xbar) = lin_regression(&xs, &ys);
    let at = |x: f64| a + b * x;

    // 95% confidence band on the fitted mean line.
    let z = 1.959_964_f64;
    let band = |x: f64| -> (f64, f64) {
        let se = sigma * (1.0 / n as f64 + (x - xbar).powi(2) / sxx.max(f64::MIN_POSITIVE)).sqrt();
        (at(x) - z * se, at(x) + z * se)
    };

    let x_min = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let x_max = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let y_min_points = ys.iter().copied().fold(f64::INFINITY, f64::min);
    let y_max_points = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let (yb_lo_x, yb_hi_x) = band(x_max);
    let (yb0_lo_x, yb0_hi_x) = band(x_min);
    let y_min = y_min_points
        .min(yb0_lo_x)
        .min(yb_lo_x)
        - 0.1 * (y_max_points - y_min_points).max(0.1);
    let y_max = y_max_points
        .max(yb0_hi_x)
        .max(yb_hi_x)
        + 0.1 * (y_max_points - y_min_points).max(0.1);

    let (kind_name, x_var) = match kind {
        WeibullProbKind::Weibull => ("Weibull", "ln(-ln(1-F))"),
        WeibullProbKind::Lognormal => ("Lognormal", "Φ^{-1}(F)"),
    };
    let title = options.title.as_deref().unwrap_or("Probability Paper Plot").to_string();
    let x_label = options.x_label.as_deref().unwrap_or(x_var).to_string();
    let y_label = options.y_label.as_deref().unwrap_or("ln(life)").to_string();

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&plotters::style::WHITE).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                &title,
                (FONT, 16, FontStyle::Bold, &plotters::style::BLACK)
                    .into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(64)
            .margin(8)
            .build_cartesian_2d(x_min - 0.1..x_max + 0.1, y_min..y_max)
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc(&x_label)
            .y_desc(&y_label)
            .x_labels(5)
            .y_labels(5)
            .draw()
            .map_err(backend_err)?;

        // Confidence bounds (dashed).
        let probe_xs = vec![x_min, xbar, x_max];
        let upper: Vec<(f64, f64)> = probe_xs.iter().map(|&x| (x, band(x).1)).collect();
        let lower: Vec<(f64, f64)> = probe_xs.iter().map(|&x| (x, band(x).0)).collect();
        let dash = ShapeStyle::from(RGBColor(0x88, 0x44, 0xbb)).stroke_width(1);
        chart
            .draw_series(DashedLineSeries::new(upper, 4, 3, dash.clone()))
            .map_err(backend_err)?;
        chart
            .draw_series(DashedLineSeries::new(lower, 4, 3, dash))
            .map_err(backend_err)?;

        // Fitted line.
        let line = LineSeries::new(
            vec![(x_min, at(x_min)), (x_max, at(x_max))],
            ShapeStyle::from(RGBColor(0x33, 0x66, 0xbb)).stroke_width(2),
        );
        chart.draw_series(line).map_err(backend_err)?;

        // Points: failures as filled circles, censored as '+' ticks.
        let failure: Vec<(f64, f64)> = sorted
            .iter()
            .zip(xs.iter())
            .zip(ys.iter())
            .filter(|((o, _), _)| o.event)
            .map(|((_, x), y)| (*x, *y))
            .collect();
        if !failure.is_empty() {
            chart
                .draw_series(PointSeries::of_element(
                    failure,
                    3.0,
                    ShapeStyle::from(RGBColor(0xcc, 0x33, 0x22)).filled(),
                    &|coord, size, style| Circle::new(coord, size, style),
                ))
                .map_err(backend_err)?;
        }
        for (i, o) in sorted.iter().enumerate() {
            if !o.event {
                let tick_style = (FONT, 12, &RGBColor(0x22, 0x88, 0x44)).into_text_style(&root);
                chart
                    .plotting_area()
                    .draw(&Text::new("+", (xs[i], ys[i]), tick_style))
                    .map_err(backend_err)?;
            }
        }

        // Annotation with kind + fit info.
        let ann = format!("{kind_name} fit: ln(t) = {a:.3} + {b:.3}*{x_var}");
        let ann_style = (FONT, 11, FontStyle::Bold, &plotters::style::BLACK).into_text_style(&root);
        chart
            .plotting_area()
            .draw(&Text::new(ann, (x_min + 0.02 * (x_max - x_min).max(1.0), y_max - 0.04 * (y_max - y_min)), ann_style))
            .map_err(backend_err)?;

        // Legend.
        draw_reliability_legend_with_tick(
            &root,
            options,
            &[
                LegendEntry::Line { color: RGBColor(0x33, 0x66, 0xbb), label: "Fitted line".into() },
                LegendEntry::Dash { color: RGBColor(0x88, 0x44, 0xbb), label: "95% bounds".into() },
                LegendEntry::Point { color: RGBColor(0xcc, 0x33, 0x22), label: "Failure".into() },
                LegendEntry::Tick { color: RGBColor(0x22, 0x88, 0x44), label: "Censored".into() },
            ],
        )?;
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// ALT life-stress plot
// ---------------------------------------------------------------------------

/// Render an accelerated life testing plot.
pub fn render_alt_life_stress_svg(
    input: &AltInput<'_>,
    options: &ReliabilityPlotOptions,
) -> Result<String, SvgError> {
    let obs = input.obs;
    if obs.is_empty() {
        return Err(SvgError::InvalidSpec("alt life-stress plot requires observations".into()));
    }
    for o in obs {
        if !o.stress.is_finite() || o.stress <= 0.0 {
            return Err(SvgError::InvalidSpec("alt stress must be finite and > 0".into()));
        }
        if !o.life.is_finite() || o.life <= 0.0 {
            return Err(SvgError::InvalidSpec("alt life must be finite and > 0".into()));
        }
    }
    if !input.use_stress.is_finite() || input.use_stress <= 0.0 {
        return Err(SvgError::InvalidSpec("use stress must be finite and > 0".into()));
    }

    let xs: Vec<f64> = obs.iter().map(|o| input.transform.x(o.stress)).collect();
    let ys: Vec<f64> = obs.iter().map(|o| o.life.ln()).collect();

    let (a, b, sigma, n, sxx, xbar) = lin_regression(&xs, &ys);
    let _ = (sxx, xbar);
    let at = |x: f64| a + b * x;

    // B50 = fitted line; B10 = mu - 1.2816*sigma (lower tail, 10% failure).
    let z_b10 = 1.281_551_6f64;
    let sigma_eff = if n > 2 { sigma } else { 0.0 };
    let b10 = |x: f64| at(x) - z_b10 * sigma_eff;
    let b50 = |x: f64| at(x);

    let x_min = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let x_max = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let y_min = ys.iter().copied().fold(f64::INFINITY, f64::min).min(b10(x_min)).min(b10(x_max));
    let y_max = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max).max(b50(x_min)).max(b50(x_max));
    let pad = (y_max - y_min).max(0.5) * 0.12;
    let y_range = (y_min - pad)..(y_max + pad);

    let x_use = input.transform.x(input.use_stress);
    let x_range_pad = (x_max - x_min).max(1e-3) * 0.15;
    let x_range = (x_min - x_range_pad)..(x_max + x_range_pad);
    let extrapolated = x_use < x_min || x_use > x_max;

    let title = options.title.as_deref().unwrap_or("Accelerated Life Testing").to_string();
    let x_label = options
        .x_label
        .as_deref()
        .unwrap_or(input.transform.label())
        .to_string();
    let y_label = options.y_label.as_deref().unwrap_or("ln(life)").to_string();

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&plotters::style::WHITE).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                &title,
                (FONT, 16, FontStyle::Bold, &plotters::style::BLACK)
                    .into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(64)
            .margin(8)
            .build_cartesian_2d(x_range.clone(), y_range.clone())
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc(&x_label)
            .y_desc(&y_label)
            .x_labels(6)
            .y_labels(6)
            .draw()
            .map_err(backend_err)?;

        // B50 line (solid) and B10 line (dashed).
        let b50_series = LineSeries::new(
            vec![(x_range.start, b50(x_range.start)), (x_range.end, b50(x_range.end))],
            ShapeStyle::from(RGBColor(0x33, 0x66, 0xbb)).stroke_width(2),
        );
        chart.draw_series(b50_series).map_err(backend_err)?;
        let b10_series = DashedLineSeries::new(
            vec![(x_range.start, b10(x_range.start)), (x_range.end, b10(x_range.end))],
            6, 4,
            ShapeStyle::from(RGBColor(0xcc, 0x33, 0x22)).stroke_width(2),
        );
        chart.draw_series(b10_series).map_err(backend_err)?;

        // Points at each stress level: failures filled, censored '+'.
        let failure: Vec<(f64, f64)> = obs
            .iter()
            .zip(xs.iter())
            .zip(ys.iter())
            .filter(|((o, _), _)| o.event)
            .map(|((_, x), y)| (*x, *y))
            .collect();
        if !failure.is_empty() {
            chart
                .draw_series(PointSeries::of_element(
                    failure,
                    3.5,
                    ShapeStyle::from(RGBColor(0x33, 0x66, 0xbb)).filled(),
                    &|coord, size, style| Circle::new(coord, size, style),
                ))
                .map_err(backend_err)?;
        }
        for (i, o) in obs.iter().enumerate() {
            if !o.event {
                let tick_style = (FONT, 13, &RGBColor(0x44, 0x88, 0x44)).into_text_style(&root);
                chart
                    .plotting_area()
                    .draw(&Text::new("+", (xs[i], ys[i]), tick_style))
                    .map_err(backend_err)?;
            }
        }

        // Use-stress marker: vertical dashed line + diamond-ish marker.
        let use_x = x_use;
        let dash_vert = ShapeStyle::from(RGBColor(0x88, 0x44, 0xbb)).stroke_width(1);
        let vline = vec![(use_x, y_range.start), (use_x, y_range.end)];
        chart
            .draw_series(DashedLineSeries::new(vline, 3, 3, dash_vert))
            .map_err(backend_err)?;
        let marker_pt: (f64, f64) = (use_x, b50(use_x));
        chart
            .draw_series(PointSeries::of_element(
                vec![marker_pt],
                4.0,
                ShapeStyle::from(RGBColor(0x88, 0x44, 0xbb)).filled(),
                &|coord, size, style| Circle::new(coord, size, style),
            ))
            .map_err(backend_err)?;
        let use_label = if extrapolated {
            format!("use stress (extrapolated)")
        } else {
            "use stress".to_string()
        };
        let use_style = (FONT, 11, FontStyle::Bold, &RGBColor(0x88, 0x44, 0xbb)).into_text_style(&root);
        chart
            .plotting_area()
            .draw(&Text::new(use_label, (use_x, y_range.end - 0.02 * (y_range.end - y_range.start)), use_style))
            .map_err(backend_err)?;
        if extrapolated {
            let warn = "WARNING: use stress outside observed range — extrapolated".to_string();
            let warn_style = (FONT, 10, FontStyle::Bold, &RGBColor(0xcc, 0x22, 0x22)).into_text_style(&root);
            chart
                .plotting_area()
                .draw(&Text::new(warn, (x_range.start + 0.02 * (x_range.end - x_range.start), y_range.start + 0.03 * (y_range.end - y_range.start)), warn_style))
                .map_err(backend_err)?;
        }

        draw_reliability_legend_with_tick(
            &root,
            options,
            &[
                LegendEntry::Line { color: RGBColor(0x33, 0x66, 0xbb), label: "B50 line".into() },
                LegendEntry::Dash { color: RGBColor(0xcc, 0x33, 0x22), label: "B10 line".into() },
                LegendEntry::Point { color: RGBColor(0x33, 0x66, 0xbb), label: "Failure".into() },
                LegendEntry::Tick { color: RGBColor(0x44, 0x88, 0x44), label: "Censored".into() },
                LegendEntry::Line { color: RGBColor(0x88, 0x44, 0xbb), label: "Use stress".into() },
            ],
        )?;
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// Legend helpers
// ---------------------------------------------------------------------------

enum LegendEntry {
    Line { color: RGBColor, label: String },
    Dash { color: RGBColor, label: String },
    Point { color: RGBColor, label: String },
    Tick { color: RGBColor, label: String },
}

fn draw_reliability_legend(
    root: &DrawingArea<SVGBackend, plotters::coord::Shift>,
    options: &ReliabilityPlotOptions,
    group_names: &[String],
    palette: [RGBColor; 6],
) -> Result<(), SvgError> {
    let entries: Vec<LegendEntry> = group_names
        .iter()
        .enumerate()
        .map(|(i, name)| LegendEntry::Line {
            color: palette[i % palette.len()],
            label: name.clone(),
        })
        .collect();
    draw_reliability_legend_with_tick(root, options, &entries)
}

fn draw_reliability_legend_with_tick(
    root: &DrawingArea<SVGBackend, plotters::coord::Shift>,
    options: &ReliabilityPlotOptions,
    entries: &[LegendEntry],
) -> Result<(), SvgError> {
    use plotters::style::IntoTextStyle;
    let mut y = 30_i32;
    let x = (options.width as i32 - 150).max(8);
    for entry in entries {
        match entry {
            LegendEntry::Line { color, .. } => {
                let style = ShapeStyle::from(*color).stroke_width(2);
                root.draw(&plotters::element::PathElement::new(
                    vec![(x, y + 5), (x + 18, y + 5)],
                    style,
                )).map_err(backend_err)?;
            }
            LegendEntry::Dash { color, .. } => {
                let style = ShapeStyle::from(*color).stroke_width(2);
                for (dx0, dx1) in [(0_i32, 7_i32), (9, 14), (16, 18)] {
                    root.draw(&plotters::element::PathElement::new(
                        vec![(x + dx0, y + 5), (x + dx1, y + 5)],
                        style,
                    )).map_err(backend_err)?;
                }
            }
            LegendEntry::Point { color, .. } => {
                let rect = plotters::element::Rectangle::new(
                    [(x, y), (x + 12, y + 12)],
                    ShapeStyle::from(*color).filled(),
                );
                root.draw(&rect).map_err(backend_err)?;
            }
            LegendEntry::Tick { color, .. } => {
                let s = (FONT, 12, color).into_text_style(root);
                root.draw_text("+", &s, (x + 2, y)).map_err(backend_err)?;
            }
        }
        let label = match entry {
            LegendEntry::Line { label, .. }
            | LegendEntry::Dash { label, .. }
            | LegendEntry::Point { label, .. }
            | LegendEntry::Tick { label, .. } => label,
        };
        let label_style = (FONT, 10, &plotters::style::BLACK).into_text_style(root);
        root.draw_text(label, &label_style, (x + 24, y)).map_err(backend_err)?;
        y += 18;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Misc
// ---------------------------------------------------------------------------

fn backend_err<E: std::fmt::Display>(e: E) -> SvgError {
    SvgError::Backend(e.to_string())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(times: &[(f64, bool)]) -> Vec<ReliabilityObs> {
        times.iter().map(|&(t, e)| ReliabilityObs { time: t, event: e }).collect()
    }

    fn kfmt(s: &str) -> String {
        s.to_string()
    }

    #[test]
    fn km_curve_steps_and_bands() {
        let obs = obs(&[(1.0, true), (2.0, true), (3.0, false), (4.0, true)]);
        let pts = kaplan_meier(&obs);
        assert!(!pts.is_empty());
        let mut s_prev = 1.0;
        for p in &pts {
            assert!(p.s <= 1.0 && p.s >= 0.0);
            assert!(p.lower <= p.s && p.upper >= p.s);
            assert!(p.s <= s_prev + 1e-12, "S must be non-increasing: {s_prev} -> {}", p.s);
            s_prev = p.s;
        }
        let s_final = pts.last().unwrap().s;
        assert!(s_final.abs() < 1e-9, "final S = {s_final}");
    }

    #[test]
    fn km_svg_renders_and_annotates() {
        let groups = vec![
            KaplanMeierGroup { name: "A".into(), obs: obs(&[(1.0, true), (2.0, true), (3.0, false)]) },
            KaplanMeierGroup { name: "B".into(), obs: obs(&[(1.5, true), (2.5, true), (3.5, true)]) },
        ];
        let svg = render_kaplan_meier_svg(&groups, &ReliabilityPlotOptions::default()).unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.contains("Log-Rank p ="));
        assert!(svg.contains("A"));
        assert!(svg.contains("B"));
        assert!(svg.contains("Survival"));
        // Deterministic.
        let svg2 = render_kaplan_meier_svg(&groups, &ReliabilityPlotOptions::default()).unwrap();
        assert_eq!(svg, svg2);
    }

    #[test]
    fn km_svg_empty_group_rejected() {
        let groups = vec![KaplanMeierGroup { name: "empty".into(), obs: vec![] }];
        assert!(render_kaplan_meier_svg(&groups, &ReliabilityPlotOptions::default()).is_err());
    }

    #[test]
    fn log_rank_known_example() {
        // Two-group test; p-value must be finite and in [0, 1].
        let g1 = obs(&[(1.0, true), (2.0, true), (3.0, true), (4.0, false)]);
        let g2 = obs(&[(1.0, true), (2.0, false), (3.0, false), (4.0, false)]);
        let (_chi2, p, _df) = log_rank_test(&[g1, g2]);
        assert!(p.is_finite());
        assert!((0.0..=1.0).contains(&p));
    }

    #[test]
    fn weibull_prob_svg_renders() {
        let obs = obs(&[(1.0, true), (2.0, true), (3.0, false), (4.0, true), (5.0, true)]);
        let svg = render_weibull_prob_svg(&obs, WeibullProbKind::Weibull, &ReliabilityPlotOptions::default()).unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.contains("Weibull fit"));
        assert!(svg.contains("95% bounds"));
        assert!(svg.contains("Fitted line"));
        let svg2 = render_weibull_prob_svg(&obs, WeibullProbKind::Lognormal, &ReliabilityPlotOptions::default()).unwrap();
        assert!(svg2.contains("Lognormal fit"));
        assert!(svg2.contains("Φ^{-1}(F)"));
        assert!(!svg2.contains("ln(-ln(1-F)) *1"));
    }

    #[test]
    fn weibull_prob_rejects_bad_input() {
        assert!(render_weibull_prob_svg(&vec![], WeibullProbKind::Weibull, &ReliabilityPlotOptions::default()).is_err());
        assert!(render_weibull_prob_svg(&obs(&[(0.0, true)]), WeibullProbKind::Weibull, &ReliabilityPlotOptions::default()).is_err());
    }

    #[test]
    fn weibull_median_rank_positions() {
        let f = median_rank_positions(5);
        assert_eq!(f.len(), 5);
        assert!(f.windows(2).all(|w| w[0] < w[1]));
        assert!((f[2] - 2.7 / 5.4).abs() < 1e-9);
    }

    #[test]
    fn alt_svg_renders_with_extrapolation_warning() {
        let obs = vec![
            AltObservation { stress: 100.0, life: 10.0, event: true },
            AltObservation { stress: 100.0, life: 20.0, event: false },
            AltObservation { stress: 200.0, life: 2.0, event: true },
            AltObservation { stress: 200.0, life: 3.0, event: true },
            AltObservation { stress: 300.0, life: 0.5, event: true },
            AltObservation { stress: 300.0, life: 1.0, event: false },
        ];
        let input = AltInput {
            obs: &obs,
            transform: StressTransform::Arrhenius,
            use_stress: 120.0, // inside range
        };
        let svg = render_alt_life_stress_svg(&input, &ReliabilityPlotOptions::default()).unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.contains("use stress"));
        assert!(svg.contains("B50"));
        assert!(svg.contains("B10"));

        let mut input2 = input.clone();
        input2.use_stress = 50.0; // outside range -> extrapolated
        let svg2 = render_alt_life_stress_svg(&input2, &ReliabilityPlotOptions::default()).unwrap();
        assert!(svg2.contains("extrapolated"));
        assert!(svg2.contains("WARNING"));
    }

    #[test]
    fn alt_svg_rejects_bad_input() {
        assert!(render_alt_life_stress_svg(
            &AltInput { obs: &[], transform: StressTransform::Arrhenius, use_stress: 1.0 },
            &ReliabilityPlotOptions::default()
        )
        .is_err());
        let obs = vec![AltObservation { stress: 0.0, life: 1.0, event: true }];
        assert!(render_alt_life_stress_svg(
            &AltInput { obs: &obs, transform: StressTransform::Arrhenius, use_stress: 1.0 },
            &ReliabilityPlotOptions::default()
        )
        .is_err());
    }

    #[test]
    fn inv_norm_cdf_sane() {
        assert!((inv_norm_cdf(0.975) - 1.959964).abs() < 0.005, "{}", inv_norm_cdf(0.975));
        assert!((inv_norm_cdf(0.001) - (-3.090232)).abs() < 0.005, "{}", inv_norm_cdf(0.001));
        assert!((inv_norm_cdf(0.5) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn ln_gamma_and_chi2_sf_sane() {
        // Gamma(5) = 24, ln(24) ~ 3.178
        assert!((ln_gamma(5.0) - (24f64).ln()).abs() < 1e-8);
        // chi2_sf(0, 2) = 1
        assert!((chi2_sf(0.0, 2) - 1.0).abs() < 1e-6);
        // chi2_sf(3.841, 1) ~ 0.05
        let p = chi2_sf(3.841, 1);
        assert!((p - 0.05).abs() < 0.005, "p = {p}");
        // chi2_sf(5.991, 2) ~ 0.05
        let p2 = chi2_sf(5.991, 2);
        assert!((p2 - 0.05).abs() < 0.005, "p = {p2}");
    }

    #[test]
    fn weibull_prob_points_and_determinism() {
        let obs = obs(&[(1.0, true), (2.0, true), (3.0, false), (4.0, true), (5.0, true), (6.0, false)]);
        let svg1 = render_weibull_prob_svg(&obs, WeibullProbKind::Weibull, &ReliabilityPlotOptions::default()).unwrap();
        let svg2 = render_weibull_prob_svg(&obs, WeibullProbKind::Weibull, &ReliabilityPlotOptions::default()).unwrap();
        assert_eq!(svg1, svg2);
        assert!(svg1.len() > 1000);
        let _ = kfmt(svg1.as_str());
    }

    #[test]
    fn alt_uses_units_and_labels() {
        let _ = Units::new("K"); // units type referenced (kept for parity with other renderers)
        let obs = vec![
            AltObservation { stress: 5.0, life: 10.0, event: true },
            AltObservation { stress: 5.0, life: 12.0, event: false },
            AltObservation { stress: 10.0, life: 2.0, event: true },
        ];
        let input = AltInput { obs: &obs, transform: StressTransform::InversePower(0.5), use_stress: 7.5 };
        let svg = render_alt_life_stress_svg(&input, &ReliabilityPlotOptions::default()).unwrap();
        assert!(svg.contains("B50"));
    }
}
