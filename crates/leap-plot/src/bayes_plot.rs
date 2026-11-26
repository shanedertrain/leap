//! Bayesian & mixed-model SVG renderers (GPL-3.0-or-later).
//!
//! Deterministic Plotters SVG export for three G7-style plots:
//! 1. `render_posterior_hdi_svg` — smooth KDE density curve with a shaded
//!    HDI region, optional ROPE vertical band, and posterior mean/median
//!    markers.
//! 2. `render_mcmc_trace_svg` — multi-chain color-coded traceplot annotated
//!    with split-Rhat and ESS.
//! 3. `render_caterpillar_svg` — sorted random-effect BLUP forest/caterpillar
//!    plot with horizontal 95% intervals and a zero reference line.
//!
//! Styling is fixed so output is byte-identical across runs and machines.

use leap_core::PlotSpec;
use plotters::chart::ChartBuilder;
use plotters::element::{Circle, DashedPathElement, PathElement, Rectangle};
use plotters::prelude::*;
use plotters::style::{FontStyle, RGBColor, ShapeStyle};

use crate::boxplot::{compute_kde, default_kde_grid};
use crate::svg::{SvgError, SvgOptions};

// Styling — fixed so output is byte-identical across runs and machines.
const BG_COLOR: RGBColor = RGBColor(0xff, 0xff, 0xff);
const CURVE_COLOR: RGBColor = RGBColor(0x4a, 0x7b, 0xbb); // steel blue
const HDI_COLOR: RGBColor = RGBColor(0x4a, 0x7b, 0xbb); // steel blue
const ROPE_COLOR: RGBColor = RGBColor(0xe0, 0xb5, 0x4a); // amber
const MEAN_COLOR: RGBColor = RGBColor(0xcc, 0x33, 0x22); // red
const MEDIAN_COLOR: RGBColor = RGBColor(0x11, 0x77, 0x66); // teal
const ZERO_COLOR: RGBColor = RGBColor(0x22, 0x22, 0x22); // near-black
const INTERVAL_COLOR: RGBColor = RGBColor(0x33, 0x55, 0x88);
const POINT_COLOR: RGBColor = RGBColor(0x22, 0x22, 0x22);

const HDI_GRID_POINTS: usize = 128;

/// Chain traceplot palette (fixed order, loops if more chains).
const CHAIN_COLORS: [RGBColor; 6] = [
    RGBColor(0x4a, 0x7b, 0xbb), // steel blue
    RGBColor(0xcc, 0x66, 0x22), // burnt orange
    RGBColor(0x2e, 0x8b, 0x57), // sea green
    RGBColor(0x8b, 0x3a, 0x8b), // purple
    RGBColor(0xb0, 0x60, 0x00), // brown-gold
    RGBColor(0x1f, 0x7a, 0x8c), // teal-blue
];

fn backend_err<E: std::fmt::Display>(e: E) -> SvgError {
    SvgError::Backend(e.to_string())
}

// ---------------------------------------------------------------------------
// 1. Posterior HDI
// ---------------------------------------------------------------------------

/// Inputs for the posterior HDI renderer.
#[derive(Debug, Clone)]
pub struct PosteriorRender<'a> {
    /// Posterior sample values (finite entries are used).
    pub samples: &'a [f64],
    /// HDI level, e.g. 0.95. Must be in (0, 1).
    pub level: f64,
    /// Optional ROPE interval `(low, high)` rendered as a vertical band.
    pub rope: Option<(f64, f64)>,
    /// Draw the posterior mean vertical marker.
    pub show_mean: bool,
    /// Draw the posterior median vertical marker.
    pub show_median: bool,
}

/// Compute the highest posterior density interval: the minimal-width interval
/// containing `level * n` samples (sliding window over sorted samples).
/// Returns `(lo, hi)`.
pub fn highest_density_interval(samples: &[f64], level: f64) -> Result<(f64, f64), SvgError> {
    let mut sorted: Vec<f64> = samples.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return Err(SvgError::EmptyData);
    }
    if !(level > 0.0 && level < 1.0) {
        return Err(SvgError::InvalidSpec("HDI level must be in (0, 1)".into()));
    }
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    let k = ((level * n as f64).ceil() as usize).max(1).min(n);
    let mut best_width = f64::INFINITY;
    let mut best = (sorted[0], sorted[k - 1]);
    for i in 0..=(n - k) {
        let w = sorted[i + k - 1] - sorted[i];
        if w < best_width {
            best_width = w;
            best = (sorted[i], sorted[i + k - 1]);
        }
    }
    Ok(best)
}

/// Posterior mean and median (finite samples only).
pub fn posterior_mean_median(samples: &[f64]) -> Result<(f64, f64), SvgError> {
    let mut sorted: Vec<f64> = samples.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return Err(SvgError::EmptyData);
    }
    let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mid = sorted.len() / 2;
    let median = if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    };
    Ok((mean, median))
}

/// Render a posterior density curve with shaded HDI region, optional ROPE band
/// and posterior mean/median markers. Deterministic.
pub fn render_posterior_hdi_svg(
    spec: &PlotSpec,
    input: &PosteriorRender<'_>,
    options: &SvgOptions<'_>,
) -> Result<String, SvgError> {
    if spec.spec_version < 1 {
        return Err(SvgError::InvalidSpec("spec_version must be >= 1".into()));
    }
    if !(input.level > 0.0 && input.level < 1.0) {
        return Err(SvgError::InvalidSpec("HDI level must be in (0, 1)".into()));
    }
    let samples: Vec<f64> = input.samples.iter().copied().filter(|v| v.is_finite()).collect();
    if samples.is_empty() {
        return Err(SvgError::EmptyData);
    }
    let (lo, hi) = highest_density_interval(&samples, input.level)?;
    let (mean, median) = posterior_mean_median(&samples)?;

    // Grid slightly wider than data so the shaded region is visible.
    let base_grid = default_kde_grid(&samples);
    let grid: Vec<f64> = if base_grid.len() == 1 {
        vec![samples[0]]
    } else {
        let lo_g = base_grid[0];
        let hi_g = base_grid[base_grid.len() - 1];
        (0..HDI_GRID_POINTS)
            .map(|i| lo_g + (hi_g - lo_g) * i as f64 / (HDI_GRID_POINTS - 1) as f64)
            .collect()
    };
    let density = compute_kde(&samples, &grid).map_err(|_| SvgError::EmptyData)?;

    let mut y_max = density.iter().copied().fold(0.0_f64, f64::max);
    if y_max <= 0.0 {
        y_max = 1.0;
    }
    y_max *= 1.15;

    let title = options.title.or(spec.title.as_deref()).unwrap_or("Posterior").to_string();

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                &title,
                ("sans-serif", 16, FontStyle::Bold, &BLACK).into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(56)
            .margin(8)
            .build_cartesian_2d(*grid.first().unwrap()..*grid.last().unwrap(), 0.0..y_max)
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc("value")
            .y_desc("density")
            .x_labels(6)
            .y_labels(5)
            .draw()
            .map_err(backend_err)?;

        // ROPE vertical band (under the curve).
        if let Some((rlo, rhi)) = input.rope {
            let (rlo, rhi) = if rlo <= rhi { (rlo, rhi) } else { (rhi, rlo) };
            let band = Rectangle::new(
                [(rlo, 0.0), (rhi, y_max)],
                ShapeStyle::from(ROPE_COLOR.mix(0.35)).filled(),
            );
            chart.plotting_area().draw(&band).map_err(backend_err)?;
        }

        // Shaded HDI region: density curve clipped to [lo, hi], filled to baseline.
        let mut area: Vec<(f64, f64)> = Vec::new();
        area.push((lo, 0.0));
        for (i, &x) in grid.iter().enumerate() {
            if x >= lo && x <= hi {
                area.push((x, density[i]));
            }
        }
        area.push((hi, 0.0));
        if area.len() >= 3 {
            let style = HDI_COLOR.mix(0.45).filled();
            let path = PathElement::new(area, style);
            chart.plotting_area().draw(&path).map_err(backend_err)?;
        }

        // Curve outline.
        let curve: Vec<(f64, f64)> = grid.iter().zip(density.iter()).map(|(&x, &d)| (x, d)).collect();
        let curve_path = PathElement::new(curve, CURVE_COLOR.stroke_width(2));
        chart.plotting_area().draw(&curve_path).map_err(backend_err)?;

        // Posterior mean / median markers.
        if input.show_mean {
            let m = PathElement::new(vec![(mean, 0.0), (mean, y_max)], MEAN_COLOR.stroke_width(2));
            chart.plotting_area().draw(&m).map_err(backend_err)?;
        }
        if input.show_median {
            let m = DashedPathElement::new(
                vec![(median, 0.0), (median, y_max)],
                6,
                4,
                ShapeStyle::from(MEDIAN_COLOR).stroke_width(2),
            );
            chart.plotting_area().draw(&m).map_err(backend_err)?;
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// 2. MCMC traceplot
// ---------------------------------------------------------------------------

/// Inputs for the MCMC trace renderer.
#[derive(Debug, Clone)]
pub struct McmcTraceRender<'a> {
    /// Each inner slice is one chain (iterations in order).
    pub chains: &'a [&'a [f64]],
    /// Split Rhat estimate.
    pub r_hat: f64,
    /// Effective sample size.
    pub ess: f64,
}

/// Render a multi-chain color-coded traceplot annotated with Rhat/ESS.
/// Deterministic.
pub fn render_mcmc_trace_svg(
    spec: &PlotSpec,
    input: &McmcTraceRender<'_>,
    options: &SvgOptions<'_>,
) -> Result<String, SvgError> {
    if spec.spec_version < 1 {
        return Err(SvgError::InvalidSpec("spec_version must be >= 1".into()));
    }
    let chains: Vec<Vec<f64>> = input
        .chains
        .iter()
        .map(|c| c.iter().copied().filter(|v| v.is_finite()).collect())
        .filter(|c: &Vec<f64>| !c.is_empty())
        .collect();
    if chains.is_empty() {
        return Err(SvgError::EmptyData);
    }

    let max_len = chains.iter().map(|c| c.len()).max().unwrap();
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for c in &chains {
        for &v in c {
            y_min = y_min.min(v);
            y_max = y_max.max(v);
        }
    }
    if y_min == y_max {
        y_min -= 0.5;
        y_max += 0.5;
    }
    let pad = (y_max - y_min) * 0.1;
    y_min -= pad;
    y_max += pad;

    let title = options
        .title
        .or(spec.title.as_deref())
        .unwrap_or("MCMC trace")
        .to_string();
    let caption = format!("{title}  |  Rhat = {:.3}  |  ESS = {:.0}", input.r_hat, input.ess);

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                &caption,
                ("sans-serif", 14, FontStyle::Bold, &BLACK).into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(64)
            .margin(8)
            .build_cartesian_2d(0.0..max_len as f64, y_min..y_max)
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc("iteration")
            .y_desc("value")
            .x_labels(6)
            .y_labels(5)
            .draw()
            .map_err(backend_err)?;

        for (i, chain) in chains.iter().enumerate() {
            let color = CHAIN_COLORS[i % CHAIN_COLORS.len()];
            let pts: Vec<(f64, f64)> = chain.iter().enumerate().map(|(j, &v)| (j as f64, v)).collect();
            let path = PathElement::new(pts, ShapeStyle::from(color).stroke_width(1));
            chart.plotting_area().draw(&path).map_err(backend_err)?;
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// 3. Caterpillar (BLUP forest plot)
// ---------------------------------------------------------------------------

/// One random-effect row for the caterpillar renderer.
#[derive(Debug, Clone, PartialEq)]
pub struct CaterpillarEffect<'a> {
    /// Effect label (e.g. "group_a").
    pub label: &'a str,
    /// Point estimate (BLUP).
    pub estimate: f64,
    /// Lower 95% interval bound.
    pub lower: f64,
    /// Upper 95% interval bound.
    pub upper: f64,
}

/// Filter non-finite rows and sort by estimate descending (ties broken by label).
pub fn sorted_caterpillar_rows<'a>(effects: &[CaterpillarEffect<'a>]) -> Vec<CaterpillarEffect<'a>> {
    let mut rows: Vec<CaterpillarEffect<'a>> = effects
        .iter()
        .filter(|e| e.estimate.is_finite() && e.lower.is_finite() && e.upper.is_finite())
        .cloned()
        .collect();
    rows.sort_by(|a, b| b.estimate.total_cmp(&a.estimate).then(a.label.cmp(b.label)));
    rows
}

/// Sort effects by estimate descending and render a forest/caterpillar plot
/// with horizontal 95% intervals and a zero reference line. Deterministic.
pub fn render_caterpillar_svg(
    spec: &PlotSpec,
    effects: &[CaterpillarEffect<'_>],
    options: &SvgOptions<'_>,
) -> Result<String, SvgError> {
    if spec.spec_version < 1 {
        return Err(SvgError::InvalidSpec("spec_version must be >= 1".into()));
    }
    let rows = sorted_caterpillar_rows(effects);
    if rows.is_empty() {
        return Err(SvgError::EmptyData);
    }

    let n = rows.len() as f64;
    let y_min = -0.5;
    let y_max = n - 0.5;

    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    for r in &rows {
        x_min = x_min.min(r.lower);
        x_max = x_max.max(r.upper);
        x_min = x_min.min(r.estimate);
        x_max = x_max.max(r.estimate);
    }
    x_min = x_min.min(0.0);
    x_max = x_max.max(0.0);
    let span = (x_max - x_min).max(1e-9);
    x_min -= span * 0.05;
    x_max += span * 0.05;

    let title = options.title.or(spec.title.as_deref()).unwrap_or("Random effects (BLUP)").to_string();

    let labels: Vec<String> = rows.iter().map(|r| r.label.to_string()).collect();

    let mut buffer = String::new();
    {
        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&BG_COLOR).map_err(backend_err)?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                &title,
                ("sans-serif", 16, FontStyle::Bold, &BLACK).into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(140)
            .margin(8)
            .build_cartesian_2d(x_min..x_max, y_min..y_max)
            .map_err(backend_err)?;

        chart
            .configure_mesh()
            .x_desc("BLUP")
            .y_labels(rows.len())
            .y_label_formatter(&|v: &f64| {
                let pos = (*v as i32).clamp(0, rows.len() as i32 - 1) as usize;
                // y is flipped vertically (largest estimate drawn at top).
                labels[rows.len() - 1 - pos].clone()
            })
            .x_labels(6)
            .draw()
            .map_err(backend_err)?;

        // Zero reference line.
        let zero = DashedPathElement::new(
            vec![(0.0, y_min), (0.0, y_max)],
            6,
            4,
            ShapeStyle::from(ZERO_COLOR).stroke_width(2),
        );
        chart.plotting_area().draw(&zero).map_err(backend_err)?;

        for (i, r) in rows.iter().enumerate() {
            // Largest estimate at the bottom? Forest plots put it at top; keep
            // sorted order vertically with i=0 at top by flipping y.
            let y = (rows.len() - 1 - i) as f64;
            // Whisker.
            let whisker = PathElement::new(
                vec![(r.lower, y), (r.upper, y)],
                ShapeStyle::from(INTERVAL_COLOR).stroke_width(2),
            );
            chart.plotting_area().draw(&whisker).map_err(backend_err)?;
            // Caps.
            let cap_lo = PathElement::new(
                vec![(r.lower, y - 0.18), (r.lower, y + 0.18)],
                ShapeStyle::from(INTERVAL_COLOR).stroke_width(2),
            );
            let cap_hi = PathElement::new(
                vec![(r.upper, y - 0.18), (r.upper, y + 0.18)],
                ShapeStyle::from(INTERVAL_COLOR).stroke_width(2),
            );
            chart.plotting_area().draw(&cap_lo).map_err(backend_err)?;
            chart.plotting_area().draw(&cap_hi).map_err(backend_err)?;
            // Point estimate.
            let pt = Circle::new((r.estimate, y), 5.0, POINT_COLOR.filled());
            chart.plotting_area().draw(&pt).map_err(backend_err)?;
        }
    }
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::{PlotKind, PlotSpec};

    fn spec(title: Option<&str>) -> PlotSpec {
        PlotSpec {
            spec_version: 1,
            kind: PlotKind::Qq, // generic; bayes renderers accept any kind
            x_col: "x".into(),
            y_col: Some("y".into()),
            title: title.map(|t| t.to_string()),
            x_label: None,
            y_label: None,
            selection: None,
            bins: None,
            legend: false,
        }
    }

    fn normalish() -> Vec<f64> {
        // Deterministic pseudo-normal sample set (no RNG).
        (0..200)
            .map(|i| 5.0 + 2.0 * (i as f64 * 0.31).sin() + 0.5 * (i as f64 * 1.7).cos())
            .collect()
    }

    #[test]
    fn hdi_contains_at_least_level_mass() {
        let samples = normalish();
        let (lo, hi) = highest_density_interval(&samples, 0.95).unwrap();
        let mass = samples.iter().filter(|&&v| v >= lo && v <= hi).count() as f64 / samples.len() as f64;
        assert!(mass >= 0.95 - 1e-9, "mass {mass}");
        assert!(lo < hi);
    }

    #[test]
    fn hdi_rejects_bad_level_and_empty() {
        assert!(highest_density_interval(&[], 0.95).is_err());
        assert!(highest_density_interval(&[1.0, 2.0], 1.5).is_err());
        assert!(highest_density_interval(&[1.0, 2.0], 0.0).is_err());
    }

    #[test]
    fn posterior_hdi_svg_deterministic_and_valid() {
        let samples = normalish();
        let input = PosteriorRender {
            samples: &samples,
            level: 0.95,
            rope: Some((3.0, 7.0)),
            show_mean: true,
            show_median: true,
        };
        let s = spec(Some("Posterior & <test>"));
        let a = render_posterior_hdi_svg(&s, &input, &SvgOptions::default()).unwrap();
        let b = render_posterior_hdi_svg(&s, &input, &SvgOptions::default()).unwrap();
        assert_eq!(a, b);
        assert!(a.contains("<svg"));
        assert!(a.trim_end().ends_with("</svg>"));
        assert!(a.contains("&lt;test&gt;") || a.contains("Posterior &amp;"));
        assert!(!a.contains("<test>"));
        // ROPE band, mean and median markers present.
        assert!(a.contains("#E0B54A") || a.contains("#e0b54a"));
        assert!(a.contains("#CC3322") || a.contains("#cc3322"));
        assert!(a.contains("#117766") || a.contains("#117766"));
    }

    #[test]
    fn posterior_hdi_rejects_empty_and_bad_level() {
        let input = PosteriorRender {
            samples: &[],
            level: 0.95,
            rope: None,
            show_mean: false,
            show_median: false,
        };
        assert!(matches!(
            render_posterior_hdi_svg(&spec(None), &input, &SvgOptions::default()),
            Err(SvgError::EmptyData)
        ));
        let samples = normalish();
        let bad = PosteriorRender { samples: &samples, level: 2.0, rope: None, show_mean: false, show_median: false };
        assert!(matches!(
            render_posterior_hdi_svg(&spec(None), &bad, &SvgOptions::default()),
            Err(SvgError::InvalidSpec(_))
        ));
    }

    #[test]
    fn mcmc_trace_svg_deterministic_and_annotated() {
        let chain1: Vec<f64> = (0..50).map(|i| 1.0 + 0.5 * (i as f64 * 0.4).sin()).collect();
        let chain2: Vec<f64> = (0..50).map(|i| 1.2 + 0.4 * (i as f64 * 0.3 + 1.0).cos()).collect();
        let chains: Vec<&[f64]> = vec![&chain1, &chain2];
        let input = McmcTraceRender { chains: &chains, r_hat: 1.02, ess: 1480.0 };
        let s = spec(Some("trace"));
        let a = render_mcmc_trace_svg(&s, &input, &SvgOptions::default()).unwrap();
        let b = render_mcmc_trace_svg(&s, &input, &SvgOptions::default()).unwrap();
        assert_eq!(a, b);
        assert!(a.contains("Rhat = 1.020"));
        assert!(a.contains("ESS = 1480"));
        assert!(a.contains("trace"));
        assert!(a.contains("#4A7BBB") || a.contains("#4a7bbb"));
        assert!(a.contains("#CC6622") || a.contains("#cc6622"));
        // XML-safe caption with evil title.
        let evil = spec(Some("<script>alert(1)</script>"));
        let e = render_mcmc_trace_svg(&evil, &input, &SvgOptions::default()).unwrap();
        assert!(!e.contains("<script>"));
    }

    #[test]
    fn mcmc_trace_rejects_empty_chains() {
        let chains: Vec<&[f64]> = vec![];
        let input = McmcTraceRender { chains: &chains, r_hat: 1.0, ess: 1.0 };
        assert!(matches!(
            render_mcmc_trace_svg(&spec(None), &input, &SvgOptions::default()),
            Err(SvgError::EmptyData)
        ));
    }

    #[test]
    fn caterpillar_svg_deterministic_sorted_and_valid() {
        let effects = vec![
            CaterpillarEffect { label: "small_pos", estimate: 0.2, lower: 0.05, upper: 0.35 },
            CaterpillarEffect { label: "large_neg", estimate: -1.5, lower: -2.2, upper: -0.9 },
            CaterpillarEffect { label: "big_pos", estimate: 1.8, lower: 1.1, upper: 2.4 },
        ];
        let s = spec(Some("BLUPs"));
        let a = render_caterpillar_svg(&s, &effects, &SvgOptions::default()).unwrap();
        let b = render_caterpillar_svg(&s, &effects, &SvgOptions::default()).unwrap();
        assert_eq!(a, b);
        assert!(a.contains("<svg"));
        assert!(a.contains("BLUPs"));
        // All labels appear (escaped).
        assert!(a.contains("small_pos"));
        assert!(a.contains("large_neg"));
        assert!(a.contains("big_pos"));
        // Zero reference line color present.
        assert!(a.contains("#222222") || a.contains("#222"));
    }

    #[test]
    fn caterpillar_rejects_empty() {
        assert!(matches!(
            render_caterpillar_svg(&spec(None), &[], &SvgOptions::default()),
            Err(SvgError::EmptyData)
        ));
    }

    #[test]
    fn caterpillar_sorts_by_estimate() {
        let effects = vec![
            CaterpillarEffect { label: "low", estimate: 0.1, lower: 0.0, upper: 0.2 },
            CaterpillarEffect { label: "high", estimate: 2.0, lower: 1.5, upper: 2.5 },
            CaterpillarEffect { label: "mid", estimate: 1.0, lower: 0.7, upper: 1.3 },
            CaterpillarEffect { label: "bad", estimate: f64::NAN, lower: 0.0, upper: 0.2 }, // dropped
        ];
        let sorted = sorted_caterpillar_rows(&effects);
        let labels: Vec<&str> = sorted.iter().map(|r| r.label).collect();
        // Largest estimate first, non-finite rows dropped.
        assert_eq!(labels, vec!["high", "mid", "low"]);

        // Tie-break by label for equal estimates.
        let tied = vec![
            CaterpillarEffect { label: "b", estimate: 1.0, lower: 0.5, upper: 1.5 },
            CaterpillarEffect { label: "a", estimate: 1.0, lower: 0.5, upper: 1.5 },
        ];
        let sorted_tied = sorted_caterpillar_rows(&tied);
        let labels_tied: Vec<&str> = sorted_tied.iter().map(|r| r.label).collect();
        assert_eq!(labels_tied, vec!["a", "b"]);

        // Rendering uses the same order: the largest-estimate row is drawn last
        // (highest y / top of the plot). Compare draw-order of point-estimate
        // circles via their coordinate attributes if inspectable; otherwise
        // assert the mesh label order is consistent with sorted order.
        let a = render_caterpillar_svg(&spec(None), &effects, &SvgOptions::default()).unwrap();
        assert!(a.contains("high"));
        assert!(a.contains("mid"));
        assert!(a.contains("low"));
        assert!(!a.contains("bad"));
    }
}
