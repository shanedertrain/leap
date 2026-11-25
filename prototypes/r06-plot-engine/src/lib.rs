//! r06-plot-engine: typed declarative plot spec, f64-origin precision transform,
//! exact full-data rectangular brushing and deterministic SVG export.
//!
//! G1 research prototype (not production rendering). Mirrors
//! `research/results/R06/plot_spec_schema.json` (spec_version = 1).

use serde::{Deserialize, Serialize};

/// Schema / spec version written by this prototype.
pub const SPEC_VERSION: u32 = 1;

// ---------------------------------------------------------------------------
// Typed spec
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlotSpec {
    pub spec_version: u32,
    pub dataset: DatasetRef,
    pub scope: Scope,
    pub layers: Vec<Layer>,
    pub scales: Scales,
    pub selection_contract: SelectionContract,
    pub precision: Precision,
    pub export: Export,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DatasetRef {
    pub dataset_id: String,
    pub version: u64,
    #[serde(default)]
    pub fingerprint: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Scope {
    /// Stable logical row IDs in display order; never positional.
    pub row_ids: Vec<String>,
    #[serde(default)]
    pub row_count_total: Option<u64>,
    #[serde(default)]
    pub filter_description: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub column: String,
    #[serde(default)]
    pub r#type: ChannelType,
    #[serde(default)]
    pub aggregate: Aggregate,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChannelType {
    #[default]
    Continuous,
    Categorical,
    Temporal,
    Ordinal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Aggregate {
    Mean,
    Median,
    Sum,
    Count,
    Min,
    Max,
    First,
    Last,
    #[default]
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub id: String,
    pub mark: Mark,
    pub x: Channel,
    pub y: Channel,
    #[serde(default)]
    pub max_marks: Option<u64>,
    #[serde(default)]
    pub decimation_policy: DecimationPolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    Scatter,
    Line,
    Bar,
    Histogram,
    #[serde(rename = "box")]
    Box_,
    Ecdf,
    Qq,
    Residual,
    Other,
}

impl Mark {
    /// Marks this prototype can render (typed subset of the schema enum).
    pub fn is_renderable(&self) -> bool {
        matches!(self, Mark::Scatter | Mark::Line)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DecimationPolicy {
    #[default]
    None,
    ExtremaPreserving,
    Uniform,
    Density,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scales {
    pub x: Scale,
    pub y: Scale,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scale {
    #[serde(rename = "type")]
    pub r#type: ScaleType,
    #[serde(default)]
    pub domain: Option<[f64; 2]>,
    #[serde(default = "default_tick_count")]
    pub tick_count: u32,
    #[serde(default)]
    pub invert: bool,
    #[serde(default)]
    pub units: Option<String>,
}

fn default_tick_count() -> u32 {
    5
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScaleType {
    Linear,
    Log,
    Symlog,
    Time,
    Band,
    Point,
    Sqrt,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SelectionContract {
    /// Stable row ID field; positional indices are forbidden.
    pub id_source: String,
    pub origin: Origin,
    pub semantics: SelectionSemantics,
    /// Must be `true` for exact full-data selection; enforced by validation.
    pub exact_against_full_data: bool,
    #[serde(default = "default_true")]
    pub dataset_version_bound: bool,
    #[serde(default = "default_true")]
    pub require_ack_for_expensive: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Origin {
    #[serde(default)]
    pub timestamp_origin_ns: Option<i64>,
    #[serde(default)]
    pub value_origin: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SelectionSemantics {
    Replace,
    Additive,
    Subtractive,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Precision {
    #[serde(default = "default_true")]
    pub origin_subtraction: bool,
    #[serde(default = "default_true")]
    pub retain_original: bool,
    #[serde(default = "default_tolerance")]
    pub selection_tolerance_f64: f64,
    #[serde(default)]
    pub timestamp_precision: TimestampPrecision,
}

fn default_tolerance() -> f64 {
    1e-12
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TimestampPrecision {
    #[default]
    Ns,
    Us,
    Ms,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Export {
    pub formats: Vec<ExportFormat>,
    #[serde(default)]
    pub dense_policy: DensePolicy,
    #[serde(default = "default_true")]
    pub vector_text: bool,
    #[serde(default = "default_true")]
    pub report_resolution: bool,
    #[serde(default = "default_true")]
    pub include_legends_units_uncertainty: bool,
    #[serde(default = "default_data_export")]
    pub data_export: Vec<DataExportFormat>,
    #[serde(default = "default_true")]
    pub accessible_labels: bool,
}

fn default_data_export() -> Vec<DataExportFormat> {
    vec![DataExportFormat::Csv]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Svg,
    Pdf,
    Png,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DensePolicy {
    #[default]
    Rasterize,
    Vector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DataExportFormat {
    Csv,
    Tsv,
    Json,
}

/// Errors produced by spec validation.
#[derive(Clone, Debug, PartialEq)]
pub struct SpecError(pub String);

impl std::fmt::Display for SpecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid plot spec: {}", self.0)
    }
}

impl std::error::Error for SpecError {}

impl PlotSpec {
    /// Validate against the schema's hard requirements (spec_version, layers,
    /// scales, exact_against_full_data, non-empty export formats).
    pub fn validate(&self) -> Result<(), SpecError> {
        if self.spec_version < 1 {
            return Err(SpecError("spec_version must be >= 1".into()));
        }
        if self.dataset.dataset_id.is_empty() {
            return Err(SpecError("dataset.dataset_id is empty".into()));
        }
        if self.layers.is_empty() {
            return Err(SpecError("layers must not be empty".into()));
        }
        for layer in &self.layers {
            if layer.id.is_empty() {
                return Err(SpecError("layers[].id is empty".into()));
            }
            if !layer.mark.is_renderable() {
                return Err(SpecError(format!(
                    "layer {:?} mark {:?} is not renderable by this prototype",
                    layer.id, layer.mark
                )));
            }
        }
        if !self.selection_contract.exact_against_full_data {
            return Err(SpecError(
                "selection_contract.exact_against_full_data must be true".into(),
            ));
        }
        if self.selection_contract.id_source.is_empty() {
            return Err(SpecError("selection_contract.id_source is empty".into()));
        }
        if self.export.formats.is_empty() {
            return Err(SpecError("export.formats must not be empty".into()));
        }
        if let Some([a, b]) = self.scales.x.domain
            && a.partial_cmp(&b)
                .is_none_or(|o| o != std::cmp::Ordering::Less)
        {
            return Err(SpecError(
                "scales.x.domain must be [min, max] with min < max".into(),
            ));
        }
        if let Some([a, b]) = self.scales.y.domain
            && a.partial_cmp(&b)
                .is_none_or(|o| o != std::cmp::Ordering::Less)
        {
            return Err(SpecError(
                "scales.y.domain must be [min, max] with min < max".into(),
            ));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Data model
// ---------------------------------------------------------------------------

/// A single record. `row_id` is the stable u64 ID (logical identity); `x`/`y`
/// are original values (never f32). Note: `x` is f64, so epoch-scale ns values
/// (> 2^53) lose sub-256-ns resolution; for exact integer-ns projection use
/// `OriginTransform::project_ns_timestamp_f32` with the raw `i64` ns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DataPoint {
    pub row_id: u64,
    pub x: f64,
    pub y: f64,
}

// ---------------------------------------------------------------------------
// f64-origin precision transform
// ---------------------------------------------------------------------------

/// Re-centers large offsets (e.g. `1e9 + tiny`, epoch-scale ns timestamps)
/// before any f32 screen projection, so no precision loss occurs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OriginTransform {
    pub origin_x: f64,
    pub origin_y: f64,
}

impl OriginTransform {
    pub fn new(origin_x: f64, origin_y: f64) -> Self {
        Self { origin_x, origin_y }
    }

    /// Build from a spec using its `selection_contract.origin` — the same
    /// origins that bind the selection scope and must not be re-derived.
    /// The x origin is re-centered on `timestamp_origin_ns` (when present) so
    /// epoch-scale ns timestamps leave the f64-lossy range before any f32 cast;
    /// the y origin is `value_origin`.
    pub fn from_spec(spec: &PlotSpec) -> Self {
        let value_origin = spec.selection_contract.origin.value_origin;
        let x_origin = spec
            .selection_contract
            .origin
            .timestamp_origin_ns
            .map(|ns| ns as f64)
            .unwrap_or(value_origin);
        Self::new(x_origin, value_origin)
    }

    /// Subtract origin and cast to f32 for screen projection.
    pub fn project_x_f32(&self, x: f64) -> f32 {
        (x - self.origin_x) as f32
    }

    /// Subtract origin and cast to f32 for screen projection.
    pub fn project_y_f32(&self, y: f64) -> f32 {
        (y - self.origin_y) as f32
    }

    /// Subtract `origin_ns` from epoch-scale ns timestamps (integer subtraction,
    /// exact), then cast to f32. The delta is thus retained exactly even though
    /// the raw epoch-scale ns values exceed f64's 53-bit mantissa.
    pub fn project_ns_timestamp_f32(ns: i64, origin_ns: i64) -> f32 {
        // Integer subtraction keeps the delta exact, even though the raw
        // epoch-scale ns values exceed f64's 53-bit mantissa.
        (ns - origin_ns) as f32
    }
}

// ---------------------------------------------------------------------------
// Exact rectangular brushing
// ---------------------------------------------------------------------------

/// Axis-aligned rectangle in ORIGINAL f64 coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushRect {
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
}

impl BrushRect {
    pub fn new(x_min: f64, x_max: f64, y_min: f64, y_max: f64) -> Self {
        Self {
            x_min: x_min.min(x_max),
            x_max: x_min.max(x_max),
            y_min: y_min.min(y_max),
            y_max: y_min.max(y_max),
        }
    }
}

/// Exact full-data rectangular brush: returns the sorted stable u64 row IDs
/// whose ORIGINAL f64 coordinates fall inside the rectangle. Never uses
/// decimated or f32-projected geometry. Exact comparison is on the f64
/// coordinates; `tolerance` (from the spec, `selection_tolerance_f64`) is a
/// half-width expansion of the rectangle.
pub fn brush_rows(points: &[DataPoint], rect: &BrushRect, tolerance: f64) -> Vec<u64> {
    let mut ids: Vec<u64> = points
        .iter()
        .filter(|p| {
            p.x >= rect.x_min - tolerance
                && p.x <= rect.x_max + tolerance
                && p.y >= rect.y_min - tolerance
                && p.y <= rect.y_max + tolerance
        })
        .map(|p| p.row_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

// ---------------------------------------------------------------------------
// Deterministic SVG export
// ---------------------------------------------------------------------------

/// Errors produced by SVG export.
#[derive(Debug)]
pub enum SvgError {
    EmptyData,
    EmptySelection,
    Backend(String),
}

impl std::fmt::Display for SvgError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SvgError::EmptyData => write!(f, "no data points to render"),
            SvgError::EmptySelection => write!(f, "selection contained no points"),
            SvgError::Backend(e) => write!(f, "svg backend error: {e}"),
        }
    }
}

impl std::error::Error for SvgError {}

/// Options for one SVG render.
#[derive(Clone, Debug)]
pub struct SvgRenderOptions<'a> {
    pub width: u32,
    pub height: u32,
    pub title: &'a str,
    /// Stable selected row IDs drawn in the highlight color (sorted assumed).
    pub selected: &'a [u64],
}

/// Render the spec (scatter & line marks) as a deterministic SVG string using
/// plotters' SVGBackend. Points are re-centered with the f64 origin transform
/// before f32 screen projection; selection is computed against original f64
/// coordinates so no decimated/f32 geometry is used for selection.
pub fn render_svg(
    spec: &PlotSpec,
    points: &[DataPoint],
    options: &SvgRenderOptions<'_>,
) -> Result<String, SvgError> {
    spec.validate()
        .map_err(|e| SvgError::Backend(e.to_string()))?;
    if points.is_empty() {
        return Err(SvgError::EmptyData);
    }

    let transform = OriginTransform::from_spec(spec);

    // Re-center in f64, then project to f32 for the screen path.
    let selected_set: std::collections::HashSet<u64> = options.selected.iter().copied().collect();
    let projected: Vec<(f64, f64, u64, bool)> = points
        .iter()
        .map(|p| {
            let px = (p.x - transform.origin_x) as f32 as f64;
            let py = (p.y - transform.origin_y) as f32 as f64;
            (px, py, p.row_id, selected_set.contains(&p.row_id))
        })
        .collect();

    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for &(px, py, _, _) in &projected {
        x_min = x_min.min(px);
        x_max = x_max.max(px);
        y_min = y_min.min(py);
        y_max = y_max.max(py);
    }
    if x_min == x_max {
        x_min -= 0.5;
        x_max += 0.5;
    }
    if y_min == y_max {
        y_min -= 0.5;
        y_max += 0.5;
    }

    let x_units = spec.scales.x.units.as_deref().unwrap_or("").to_string();
    let y_units = spec.scales.y.units.as_deref().unwrap_or("").to_string();

    let mut buffer = String::new();
    {
        use plotters::chart::ChartBuilder;
        use plotters::element::Circle;
        use plotters::prelude::*;
        use plotters::series::{LineSeries, PointSeries};
        use plotters::style::{FontStyle, RGBColor};

        let root = SVGBackend::with_string(&mut buffer, (options.width, options.height))
            .into_drawing_area();
        root.fill(&WHITE)
            .map_err(|e| SvgError::Backend(e.to_string()))?;

        let mut chart = ChartBuilder::on(&root)
            .caption(
                options.title,
                ("sans-serif", 14, FontStyle::Bold, &BLACK).into_text_style(&root),
            )
            .x_label_area_size(28)
            .y_label_area_size(56)
            .margin(8)
            .build_cartesian_2d(x_min..x_max, y_min..y_max)
            .map_err(|e| SvgError::Backend(e.to_string()))?;

        chart
            .configure_mesh()
            .x_desc(format!("x [{x_units}]"))
            .y_desc(format!("y [{y_units}]"))
            .x_labels(spec.scales.x.tick_count.max(2) as usize)
            .y_labels(spec.scales.y.tick_count.max(2) as usize)
            .draw()
            .map_err(|e| SvgError::Backend(e.to_string()))?;

        // Background geometry is drawn per layer according to its mark: an
        // ordered line connects points in display order, while a scatter mark
        // draws an unconnected point cloud (never a connecting line).
        let background: Vec<(f64, f64)> =
            projected.iter().map(|&(px, py, _, _)| (px, py)).collect();
        const LINE_COLOR: RGBColor = RGBColor(0x33, 0x66, 0xbb);
        const SCATTER_COLOR: RGBColor = RGBColor(0x22, 0x88, 0x44);
        for layer in &spec.layers {
            match layer.mark {
                Mark::Line => {
                    let style = ShapeStyle::from(LINE_COLOR).stroke_width(1);
                    chart
                        .draw_series(LineSeries::new(background.iter().copied(), style))
                        .map_err(|e| SvgError::Backend(e.to_string()))?;
                }
                Mark::Scatter => {
                    let style = SCATTER_COLOR.filled();
                    chart
                        .draw_series(PointSeries::of_element(
                            background.iter().copied(),
                            1,
                            style,
                            &|coord, size, style| Circle::new(coord, size, style),
                        ))
                        .map_err(|e| SvgError::Backend(e.to_string()))?;
                }
                // `validate` rejects other marks before rendering.
                _ => {}
            }
        }

        // Selection highlight over any mark: distinct color, drawn last.
        let selected: Vec<(f64, f64)> = projected
            .iter()
            .filter(|&&(_, _, _, sel)| sel)
            .map(|&(px, py, _, _)| (px, py))
            .collect();
        if !selected.is_empty() {
            chart
                .draw_series(PointSeries::of_element(
                    selected.iter().copied(),
                    3,
                    RGBColor(0xcc, 0x33, 0x22).filled(),
                    &|coord, size, style| Circle::new(coord, size, style),
                ))
                .map_err(|e| SvgError::Backend(e.to_string()))?;
        }
    }
    Ok(buffer)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn synthetic_points(n: usize, epoch_ns: i64, value_origin: f64) -> Vec<DataPoint> {
        // Deterministic LCG-derived synthetic data (no rand crate in scope).
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        (0..n)
            .map(|i| {
                let frac = next();
                let ts = epoch_ns + (i as f64 * 1_000_000.0) as i64; // 1ms apart
                let x = ts as f64;
                let y = value_origin + 1e-6 + frac * 2e-6; // tiny deltas around origin
                DataPoint {
                    row_id: i as u64,
                    x,
                    y,
                }
            })
            .collect()
    }

    fn base_spec() -> PlotSpec {
        PlotSpec {
            spec_version: SPEC_VERSION,
            dataset: DatasetRef {
                dataset_id: "synthetic".into(),
                version: 1,
                fingerprint: Some("deadbeef".into()),
            },
            scope: Scope {
                row_ids: vec!["row-1".into()],
                row_count_total: Some(100_000),
                filter_description: None,
            },
            layers: vec![Layer {
                id: "main".into(),
                mark: Mark::Line,
                x: Channel {
                    column: "ts".into(),
                    r#type: ChannelType::Temporal,
                    aggregate: Aggregate::None,
                },
                y: Channel {
                    column: "val".into(),
                    r#type: ChannelType::Continuous,
                    aggregate: Aggregate::None,
                },
                max_marks: None,
                decimation_policy: DecimationPolicy::None,
            }],
            scales: Scales {
                x: Scale {
                    r#type: ScaleType::Time,
                    domain: None,
                    tick_count: 5,
                    invert: false,
                    units: Some("ns".into()),
                },
                y: Scale {
                    r#type: ScaleType::Linear,
                    domain: None,
                    tick_count: 5,
                    invert: false,
                    units: Some("mV".into()),
                },
            },
            selection_contract: SelectionContract {
                id_source: "row_id".into(),
                origin: Origin {
                    timestamp_origin_ns: Some(1_700_000_000_000_000_000),
                    value_origin: 1e9,
                },
                semantics: SelectionSemantics::Replace,
                exact_against_full_data: true,
                dataset_version_bound: true,
                require_ack_for_expensive: true,
            },
            precision: Precision {
                origin_subtraction: true,
                retain_original: true,
                selection_tolerance_f64: 1e-12,
                timestamp_precision: TimestampPrecision::Ns,
            },
            export: Export {
                formats: vec![ExportFormat::Svg],
                dense_policy: DensePolicy::Rasterize,
                vector_text: true,
                report_resolution: true,
                include_legends_units_uncertainty: true,
                data_export: vec![DataExportFormat::Csv],
                accessible_labels: true,
            },
        }
    }

    #[test]
    fn spec_validates_and_round_trips() {
        let spec = base_spec();
        spec.validate().expect("spec should validate");
        let json = serde_json::to_string(&spec).unwrap();
        let back: PlotSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(spec, back);
    }

    #[test]
    fn spec_rejects_bad_exact_contract() {
        let mut spec = base_spec();
        spec.selection_contract.exact_against_full_data = false;
        assert!(spec.validate().is_err());
    }

    #[test]
    fn precision_transform_keeps_tiny_deltas_distinct() {
        // 1e9 + 1e-6 must remain distinguishable after re-centering.
        let t = OriginTransform::new(1e9, 1e9);
        let a = t.project_x_f32(1e9);
        let b = t.project_x_f32(1e9 + 1e-6);
        assert!((b - a) > 0.0);

        // epoch-scale ns timestamps with ns deltas
        let ns0 = 1_700_000_000_000_000_000i64;
        let f0 = OriginTransform::project_ns_timestamp_f32(ns0, ns0);
        let f1 = OriginTransform::project_ns_timestamp_f32(ns0 + 1, ns0);
        assert!(f1 - f0 >= 1.0); // integer ns deltas are exactly representable

        // Without the transform, f32 collapses the 1ns delta.
        assert_eq!(ns0 as f32, (ns0 + 1) as f32);
    }

    #[test]
    fn from_spec_recenters_x_on_timestamp_origin() {
        let spec = base_spec();
        let t = OriginTransform::from_spec(&spec);
        assert_eq!(t.origin_x, 1_700_000_000_000_000_000.0);
        assert_eq!(t.origin_y, 1e9);
        // Projecting one ms past the origin yields a finite, small f32 value.
        let px = t.project_x_f32(1_700_000_000_000_000_000.0 + 1_000_000.0);
        assert!(px.is_finite() && px > 0.0);
    }

    #[test]
    fn box_mark_serializes_and_deserializes_as_box() {
        let json = r#"{"id":"l1","mark":"box","x":{"column":"v"},"y":{"column":"v2"}}"#;
        let layer: Layer = serde_json::from_str(json).unwrap();
        assert_eq!(layer.mark, Mark::Box_);
        let back = serde_json::to_string(&layer).unwrap();
        assert!(back.contains(r#""mark":"box""#));
    }

    #[test]
    fn brush_matches_brute_force_and_is_sorted() {
        let points: Vec<DataPoint> = synthetic_points(5_000, 1_700_000_000_000_000_000, 1e9);
        let rect = BrushRect::new(
            1_700_000_005_000_000_000.0,
            1_700_000_009_000_000_000.0,
            1e9 + 1.5e-6,
            1e9 + 1.9e-6,
        );
        let selected = brush_rows(&points, &rect, 1e-12);

        // Brute-force reference applies the SAME tolerance expansion.
        let tol = 1e-12;
        let mut expected: Vec<u64> = points
            .iter()
            .filter(|p| {
                p.x >= rect.x_min - tol
                    && p.x <= rect.x_max + tol
                    && p.y >= rect.y_min - tol
                    && p.y <= rect.y_max + tol
            })
            .map(|p| p.row_id)
            .collect();
        expected.sort_unstable();

        assert_eq!(selected, expected);
        let mut sorted = selected.clone();
        sorted.sort_unstable();
        assert_eq!(selected, sorted);
    }

    #[test]
    fn brush_100k_accuracy_and_latency() {
        let n = 100_000;
        let points: Vec<DataPoint> = synthetic_points(n, 1_700_000_000_000_000_000, 1e9);
        // Deterministic brush window covering ~10% of points.
        let rect = BrushRect::new(
            1_700_000_020_000_000_000.0,
            1_700_000_050_000_000_000.0,
            1e9 + 1.2e-6,
            1e9 + 1.8e-6,
        );

        let t0 = Instant::now();
        let selected = brush_rows(&points, &rect, 1e-12);
        let elapsed = t0.elapsed();

        // Brute-force reference applies the SAME tolerance expansion.
        let tol = 1e-12;
        let mut expected: Vec<u64> = points
            .iter()
            .filter(|p| {
                p.x >= rect.x_min - tol
                    && p.x <= rect.x_max + tol
                    && p.y >= rect.y_min - tol
                    && p.y <= rect.y_max + tol
            })
            .map(|p| p.row_id)
            .collect();
        expected.sort_unstable();

        assert_eq!(selected, expected);
        assert!(!selected.is_empty());
        eprintln!("100k brush: {} selected in {:?}", selected.len(), elapsed);
        assert!(
            elapsed.as_millis() < 500,
            "100k brush took too long: {:?}",
            elapsed
        );
    }

    #[test]
    fn svg_export_is_deterministic_and_has_units() {
        let points = synthetic_points(1_000, 1_700_000_000_000_000_000, 1e9);
        let spec = base_spec();
        let selected = brush_rows(
            &points,
            &BrushRect::new(
                1_700_000_000_000_000_000.0,
                1_700_000_002_000_000_000.0,
                1e9,
                1e9 + 2e-6,
            ),
            spec.precision.selection_tolerance_f64,
        );
        let opts = SvgRenderOptions {
            width: 640,
            height: 480,
            title: "R06 prototype",
            selected: &selected,
        };
        let svg1 = render_svg(&spec, &points, &opts).unwrap();
        let svg2 = render_svg(&spec, &points, &opts).unwrap();
        assert_eq!(svg1, svg2, "SVG export must be deterministic");
        assert!(svg1.contains("<svg"));
        assert!(svg1.contains("x [ns]"));
        assert!(svg1.contains("y [mV]"));
        assert!(svg1.contains("R06 prototype"));
    }

    fn line_series_paths(svg: &str) -> usize {
        svg.lines()
            .filter(|line| line.contains("<polyline") && line.contains("stroke=\"#3366BB\""))
            .count()
    }

    fn scatter_point_marks(svg: &str) -> usize {
        svg.matches("fill=\"#228844\"").count()
    }

    #[test]
    fn scatter_mark_draws_points_without_connecting_line() {
        let points = synthetic_points(64, 1_700_000_000_000_000_000, 1e9);
        let mut spec = base_spec();
        spec.layers[0].mark = Mark::Scatter;
        let selected = [points[10].row_id];
        let opts = SvgRenderOptions {
            width: 320,
            height: 240,
            title: "scatter",
            selected: &selected,
        };
        let svg = render_svg(&spec, &points, &opts).unwrap();

        // Every background point is drawn as an unconnected point mark, and no
        // line-series path connects them.
        assert_eq!(scatter_point_marks(&svg), points.len());
        assert_eq!(
            line_series_paths(&svg),
            0,
            "scatter mark must not emit a connecting line path"
        );
        // The selected subset is still highlighted.
        assert_eq!(svg.matches("fill=\"#CC3322\"").count(), selected.len());
    }

    #[test]
    fn line_mark_draws_ordered_path_without_scatter_cloud() {
        let points = synthetic_points(64, 1_700_000_000_000_000_000, 1e9);
        let spec = base_spec(); // base mark is line
        assert_eq!(spec.layers[0].mark, Mark::Line);
        let selected = [points[10].row_id];
        let opts = SvgRenderOptions {
            width: 320,
            height: 240,
            title: "line",
            selected: &selected,
        };
        let svg = render_svg(&spec, &points, &opts).unwrap();

        assert_eq!(line_series_paths(&svg), 1);
        assert_eq!(scatter_point_marks(&svg), 0);
        assert_eq!(svg.matches("fill=\"#CC3322\"").count(), selected.len());
    }

    #[test]
    fn svg_export_rejects_empty_data() {
        let spec = base_spec();
        let opts = SvgRenderOptions {
            width: 320,
            height: 240,
            title: "t",
            selected: &[],
        };
        assert!(matches!(
            render_svg(&spec, &[], &opts),
            Err(SvgError::EmptyData)
        ));
    }
}
