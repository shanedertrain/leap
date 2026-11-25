//! G6 robustness tests: determinism, HTML/XML escaping and edge cases
//! across all G3/G4/G5 SVG renderers in leap-plot.

use leap_core::{
    DesirabilityGoal, DesirabilitySpec, GraphLayer, PlotKind, PlotSpec, RowId,
};
use leap_plot::boxplot::{render_boxplot_svg, BoxGroup};
use leap_plot::builder::{render_graph_svg, GraphData, GraphExportOptions, GraphSpec};
use leap_plot::doe_plot::{
    render_desirability_profiler_svg, render_effects_pareto_svg, render_interaction_svg,
    render_rsm_contour_svg, ContourGrid, DoePlotOptions, EffectTerm, InteractionSeries,
    ProfilerResponse,
};
use leap_plot::matrix::{
    render_heatmap_svg, render_mosaic_svg, render_splom_svg, CorrelationMatrix, HeatmapOptions,
    MosaicOptions, MosaicTable, SplomOptions,
};
use leap_plot::reliability_plot::{
    render_alt_life_stress_svg, render_kaplan_meier_svg, render_weibull_prob_svg, AltInput,
    AltObservation, KaplanMeierGroup, ReliabilityObs, ReliabilityPlotOptions, StressTransform,
    WeibullProbKind,
};
use leap_plot::spc_plot::{
    render_capability_svg, render_control_chart_svg, CapabilityData, ControlChartData,
};
use leap_plot::svg::{render_histogram_svg, render_svg, HistogramValue, PlotPoint, SvgOptions};

const EVIL: &str = "<script>alert(1)</script> & \"'";

fn assert_clean_svg(svg: &str) {
    assert!(svg.contains("<svg"), "missing <svg> root: {}", &svg[..svg.len().min(200)]);
    assert!(svg.trim_end().ends_with("</svg>"), "missing </svg>: {}", &svg[..svg.len().min(200)]);
    assert!(!svg.contains("<script"), "raw <script> tag present");
    assert!(!svg.contains("alert(1)</script>"), "raw script body present");
}

fn spec(kind: PlotKind, title: Option<&str>) -> PlotSpec {
    PlotSpec {
        spec_version: 1,
        kind,
        x_col: "x".into(),
        y_col: Some("y".into()),
        title: title.map(|t| t.to_string()),
        x_label: Some(EVIL.into()),
        y_label: Some(EVIL.into()),
        selection: None,
        bins: Some(8),
        legend: true,
    }
}

fn points() -> Vec<PlotPoint> {
    (0..8)
        .map(|i| PlotPoint { row_id: RowId(i), x: i as f64 * 1.5, y: (i % 4) as f64 * 2.0 })
        .collect()
}

// ---------------- svg ----------------

#[test]
fn svg_determinism() {
    let s = spec(PlotKind::Scatter, Some("T"));
    let a = render_svg(&s, &points(), &SvgOptions::default()).unwrap();
    let b = render_svg(&s, &points(), &SvgOptions::default()).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);
}

#[test]
fn svg_escaping() {
    let s = spec(PlotKind::Scatter, Some(EVIL));
    let svg = render_svg(&s, &points(), &SvgOptions::default()).unwrap();
    assert_clean_svg(&svg);
    let s = spec(PlotKind::Line, Some(EVIL));
    let svg = render_svg(&s, &points(), &SvgOptions::default()).unwrap();
    assert_clean_svg(&svg);
    let vals: Vec<HistogramValue> = points().iter().map(|p| HistogramValue { row_id: p.row_id, value: p.y }).collect();
    let s = spec(PlotKind::Histogram, Some(EVIL));
    let svg = render_histogram_svg(&s, &vals, &SvgOptions::default()).unwrap();
    assert_clean_svg(&svg);
}

#[test]
fn svg_edge_cases() {
    // Constant x/y (zero span).
    let s = spec(PlotKind::Scatter, Some("T"));
    let pts = vec![PlotPoint { row_id: RowId(0), x: 2.0, y: 3.0 }; 5];
    let svg = render_svg(&s, &pts, &SvgOptions::default()).unwrap();
    assert_clean_svg(&svg);
    // Single point.
    let pts = vec![PlotPoint { row_id: RowId(0), x: 7.0, y: 9.0 }];
    let svg = render_svg(&s, &pts, &SvgOptions::default()).unwrap();
    assert_clean_svg(&svg);
    // Extreme magnitudes.
    let pts = vec![
        PlotPoint { row_id: RowId(0), x: 1e300, y: -1e300 },
        PlotPoint { row_id: RowId(1), x: 1e301, y: 1e301 },
    ];
    let svg = render_svg(&s, &pts, &SvgOptions::default()).unwrap();
    assert_clean_svg(&svg);
    // Empty series → clean error, no panic.
    assert!(render_svg(&s, &[], &SvgOptions::default()).is_err());
    // All non-finite → clean error.
    let pts = vec![PlotPoint { row_id: RowId(0), x: f64::NAN, y: 1.0 }];
    assert!(render_svg(&s, &pts, &SvgOptions::default()).is_err());
}

// ---------------- boxplot ----------------

#[test]
fn boxplot_determinism_and_escaping() {
    let s = spec(PlotKind::Box, Some(EVIL));
    let groups = vec![BoxGroup { label: EVIL, values: vec![(RowId(0), 1.0), (RowId(1), 2.0), (RowId(2), 3.0), (RowId(3), 4.0), (RowId(4), 5.0)] }];
    let a = render_boxplot_svg(&s, &groups, &SvgOptions::default()).unwrap();
    let b = render_boxplot_svg(&s, &groups, &SvgOptions::default()).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);
}

#[test]
fn boxplot_edge_cases() {
    let s = spec(PlotKind::Box, Some("T"));
    // Constant values.
    let groups = vec![BoxGroup { label: "g", values: vec![(RowId(0), 2.0); 4] }];
    assert_clean_svg(&render_boxplot_svg(&s, &groups, &SvgOptions::default()).unwrap());
    // Single point.
    let groups = vec![BoxGroup { label: "g", values: vec![(RowId(0), 2.0)] }];
    assert_clean_svg(&render_boxplot_svg(&s, &groups, &SvgOptions::default()).unwrap());
    // Extreme magnitudes.
    let groups = vec![BoxGroup { label: "g", values: vec![(RowId(0), 1e290), (RowId(1), 2e290), (RowId(2), 3e290)] }];
    assert_clean_svg(&render_boxplot_svg(&s, &groups, &SvgOptions::default()).unwrap());
    // Empty groups and empty values → clean error.
    assert!(render_boxplot_svg(&s, &[], &SvgOptions::default()).is_err());
    let groups = vec![BoxGroup { label: "g", values: vec![] }];
    assert!(render_boxplot_svg(&s, &groups, &SvgOptions::default()).is_err());
}

// ---------------- matrix ----------------

#[test]
fn matrix_determinism_and_escaping() {
    let labels = vec![EVIL.to_string(), "b".to_string()];
    let m = CorrelationMatrix { labels: labels.clone(), values: vec![vec![1.0, 0.5], vec![0.5, 1.0]] };
    let opts = HeatmapOptions { title: Some(EVIL), ..Default::default() };
    let a = render_heatmap_svg(&m, &opts).unwrap();
    let b = render_heatmap_svg(&m, &opts).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);

    let cols = vec![(EVIL.to_string(), vec![1.0, 2.0, 3.0, 4.0]), ("y".to_string(), vec![0.5, 1.5, 2.5, 3.5])];
    let opts = SplomOptions { title: Some(EVIL), ..Default::default() };
    let a = render_splom_svg(&cols, &opts).unwrap();
    let b = render_splom_svg(&cols, &opts).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);

    let t = MosaicTable {
        row_labels: vec![EVIL.to_string(), "r2".to_string()],
        col_labels: vec!["c1".to_string(), "c2".to_string()],
        counts: vec![vec![3, 1], vec![2, 4]],
    };
    let opts = MosaicOptions { title: Some(EVIL), ..Default::default() };
    let a = render_mosaic_svg(&t, &opts).unwrap();
    let b = render_mosaic_svg(&t, &opts).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);
}

#[test]
fn matrix_edge_cases() {
    // Heatmap single-cell.
    let m = CorrelationMatrix { labels: vec!["a".to_string()], values: vec![vec![1.0]] };
    assert_clean_svg(&render_heatmap_svg(&m, &HeatmapOptions::default()).unwrap());
    // Empty heatmap → clean error.
    let m = CorrelationMatrix { labels: vec![], values: vec![] };
    assert!(render_heatmap_svg(&m, &HeatmapOptions::default()).is_err());
    // Splom single constant column (zero span).
    let cols = vec![("a".to_string(), vec![2.0; 5]), ("b".to_string(), vec![1.0; 5])];
    assert_clean_svg(&render_splom_svg(&cols, &SplomOptions::default()).unwrap());
    // Extreme magnitudes.
    let cols = vec![("a".to_string(), vec![1e290, 2e290, 3e290, 4e290]), ("b".to_string(), vec![1e10, 2e10, 3e10, 4e10])];
    assert_clean_svg(&render_splom_svg(&cols, &SplomOptions::default()).unwrap());
    // Too few rows → clean error.
    let cols = vec![("a".to_string(), vec![1.0])];
    assert!(render_splom_svg(&cols, &SplomOptions::default()).is_err());
    // Empty splom → clean error.
    assert!(render_splom_svg(&[], &SplomOptions::default()).is_err());
    // Mosaic single cell.
    let t = MosaicTable { row_labels: vec!["r".to_string()], col_labels: vec!["c".to_string()], counts: vec![vec![5]] };
    assert_clean_svg(&render_mosaic_svg(&t, &MosaicOptions::default()).unwrap());
    // All-zero mosaic counts → clean error.
    let t = MosaicTable { row_labels: vec!["r".to_string()], col_labels: vec!["c".to_string()], counts: vec![vec![0]] };
    assert!(render_mosaic_svg(&t, &MosaicOptions::default()).is_err());
}

// ---------------- builder ----------------

#[test]
fn builder_determinism_and_escaping() {
    let mut spec = GraphSpec::new(EVIL, "x");
    spec.y = Some("y".into());
    spec.layers = vec![GraphLayer::Scatter];
    spec.show_legend = true;
    let data = GraphData::new()
        .numeric("x", vec![1.0, 2.0, 3.0, 4.0])
        .numeric("y", vec![2.0, 1.0, 3.0, 2.5])
        .categorical("color", vec![EVIL.to_string(), "b".to_string(), "a".to_string(), "b".to_string()]);
    let a = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
    let b = render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);

    // Legend with evil category.
    let mut spec2 = spec.clone();
    spec2.color = Some("color".into());
    let c = render_graph_svg(&spec2, &data, &GraphExportOptions::default()).unwrap();
    assert_clean_svg(&c);
}

#[test]
fn builder_edge_cases() {
    // Constant x and y.
    let mut spec = GraphSpec::new("T", "x");
    spec.y = Some("y".into());
    spec.layers = vec![GraphLayer::Scatter];
    spec.show_legend = false;
    let data = GraphData::new().numeric("x", vec![2.0; 4]).numeric("y", vec![3.0; 4]);
    assert_clean_svg(&render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap());
    // Single row.
    let data = GraphData::new().numeric("x", vec![5.0]).numeric("y", vec![7.0]);
    assert_clean_svg(&render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap());
    // Extreme magnitudes.
    let data = GraphData::new().numeric("x", vec![1e290, 2e290, 3e290]).numeric("y", vec![1e290, 2e290, 3e290]);
    assert_clean_svg(&render_graph_svg(&spec, &data, &GraphExportOptions::default()).unwrap());
    // Empty data → clean error.
    let data = GraphData::new();
    assert!(render_graph_svg(&spec, &data, &GraphExportOptions::default()).is_err());
}

// ---------------- spc_plot ----------------

fn control_data() -> ControlChartData {
    ControlChartData {
        primary: vec![10.0, 10.1, 9.9, 10.0, 10.05, 9.95, 10.2, 10.0, 9.98, 10.1],
        secondary: Some(vec![0.8, 0.7, 0.9, 0.75, 0.85, 0.7, 0.8, 0.75, 0.8, 0.9]),
        center_line: 10.0,
        ucl: 10.5,
        lcl: 9.5,
        ucl_steps: None,
        lcl_steps: None,
        secondary_center_line: Some(0.8),
        secondary_ucl: Some(1.2),
        secondary_lcl: Some(0.3),
        primary_title: EVIL.to_string(),
        secondary_title: Some(EVIL.to_string()),
        violations: vec![leap_plot::spc_plot::NelsonViolation { index: 6, rule: "R1" }],
    }
}

#[test]
fn spc_determinism_and_escaping() {
    let s = spec(PlotKind::Line, Some(EVIL));
    let d = control_data();
    let a = render_control_chart_svg(&s, &d, &SvgOptions::default()).unwrap();
    let b = render_control_chart_svg(&s, &d, &SvgOptions::default()).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);

    let cd = CapabilityData {
        observations: vec![9.0, 9.5, 10.0, 9.8, 10.2, 9.7, 10.1, 9.9],
        lsl: Some(8.0),
        target: Some(9.9),
        usl: Some(11.0),
        within_sigma: None,
        overall_sigma: None,
    };
    let s = spec(PlotKind::Histogram, Some(EVIL));
    let a = render_capability_svg(&s, &cd, &SvgOptions::default()).unwrap();
    let b = render_capability_svg(&s, &cd, &SvgOptions::default()).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);
}

#[test]
fn spc_edge_cases() {
    let s = spec(PlotKind::Line, Some("T"));
    // Single point.
    let mut d = control_data();
    d.primary = vec![10.0];
    d.secondary = None;
    assert_clean_svg(&render_control_chart_svg(&s, &d, &SvgOptions::default()).unwrap());
    // Constant series.
    let mut d = control_data();
    d.primary = vec![10.0; 6];
    d.secondary = None;
    assert_clean_svg(&render_control_chart_svg(&s, &d, &SvgOptions::default()).unwrap());
    // Extreme magnitudes.
    let mut d = control_data();
    d.primary = vec![1e290, 1.1e290, 1.2e290, 1.3e290];
    d.secondary = None;
    d.center_line = 1.05e290;
    d.ucl = 1.5e290;
    d.lcl = 0.5e290;
    assert_clean_svg(&render_control_chart_svg(&s, &d, &SvgOptions::default()).unwrap());
    // Empty primary → clean error.
    let mut d = control_data();
    d.primary = vec![];
    d.secondary = None;
    assert!(render_control_chart_svg(&s, &d, &SvgOptions::default()).is_err());

    // Capability: constant observations → clean error (zero sd).
    let cd = CapabilityData { observations: vec![5.0; 8], lsl: None, target: None, usl: None, within_sigma: None, overall_sigma: None };
    let s = spec(PlotKind::Histogram, Some("T"));
    assert!(render_capability_svg(&s, &cd, &SvgOptions::default()).is_err());
    // Empty observations → clean error.
    let cd = CapabilityData { observations: vec![], lsl: None, target: None, usl: None, within_sigma: None, overall_sigma: None };
    assert!(render_capability_svg(&s, &cd, &SvgOptions::default()).is_err());
    // Extreme magnitudes (non-constant).
    let cd = CapabilityData { observations: vec![1e8, 2e8, 1.5e8, 3e8], lsl: None, target: None, usl: None, within_sigma: None, overall_sigma: None };
    assert_clean_svg(&render_capability_svg(&s, &cd, &SvgOptions::default()).unwrap());
}

// ---------------- doe_plot ----------------

#[test]
fn doe_determinism_and_escaping() {
    let opts = DoePlotOptions { title: EVIL.to_string(), ..Default::default() };
    let effects = vec![
        EffectTerm { name: EVIL.to_string(), standardized: 0.5 },
        EffectTerm { name: "b".to_string(), standardized: -0.3 },
        EffectTerm { name: "c".to_string(), standardized: 1.2 },
    ];
    let a = render_effects_pareto_svg(&effects, 0.05, &opts).unwrap();
    let b = render_effects_pareto_svg(&effects, 0.05, &opts).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);

    let series = vec![InteractionSeries { label: EVIL.to_string(), y: vec![1.0, 2.0, 3.0] }];
    let x_cats = vec!["a".to_string(), "b".to_string(), "c".to_string()];
    let a = render_interaction_svg(&x_cats, &series, "X", "Y", &opts).unwrap();
    let b = render_interaction_svg(&x_cats, &series, "X", "Y", &opts).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);

    let grid = ContourGrid {
        x_range: (0.0, 1.0),
        y_range: (0.0, 1.0),
        nx: 3,
        ny: 3,
        values: vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9],
    };
    let a = render_rsm_contour_svg(&grid, Some((0.5, 0.5)), "x", "y", &opts).unwrap();
    let b = render_rsm_contour_svg(&grid, Some((0.5, 0.5)), "x", "y", &opts).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);

    let responses = vec![ProfilerResponse {
        name: EVIL.to_string(),
        spec: DesirabilitySpec {
            response_name: EVIL.to_string(),
            goal: DesirabilityGoal::Maximize,
            low: 0.0,
            high: 1.0,
            weight: 1.0,
            s: 0.0,
            t: 1.0,
        },
        points: vec![(0.0, 0.1), (0.5, 0.8), (1.0, 1.0)],
    }];
    let a = render_desirability_profiler_svg(&responses, (0.0, 1.0), "t", &opts).unwrap();
    let b = render_desirability_profiler_svg(&responses, (0.0, 1.0), "t", &opts).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);
}

#[test]
fn doe_edge_cases() {
    let opts = DoePlotOptions::default();
    // Effects pareto: single effect; constant effects; extreme magnitudes.
    let one = vec![EffectTerm { name: "a".to_string(), standardized: 1.5 }];
    assert_clean_svg(&render_effects_pareto_svg(&one, 0.05, &opts).unwrap());
    let const_eff = vec![
        EffectTerm { name: "a".to_string(), standardized: 0.5 },
        EffectTerm { name: "b".to_string(), standardized: 0.5 },
    ];
    assert_clean_svg(&render_effects_pareto_svg(&const_eff, 0.05, &opts).unwrap());
    let extreme = vec![EffectTerm { name: "a".to_string(), standardized: 1e290 }];
    assert_clean_svg(&render_effects_pareto_svg(&extreme, 0.05, &opts).unwrap());
    // Empty effects → clean error.
    assert!(render_effects_pareto_svg(&[], 0.05, &opts).is_err());

    // Interaction: single category; constant y; extreme magnitudes.
    let x_cats = vec!["a".to_string()];
    let series = vec![InteractionSeries { label: "s".to_string(), y: vec![1.0] }];
    assert_clean_svg(&render_interaction_svg(&x_cats, &series, "x", "y", &opts).unwrap());
    let x_cats = vec!["a".to_string(), "b".to_string()];
    let series = vec![InteractionSeries { label: "s".to_string(), y: vec![3.0, 3.0] }];
    assert_clean_svg(&render_interaction_svg(&x_cats, &series, "x", "y", &opts).unwrap());
    let series = vec![InteractionSeries { label: "s".to_string(), y: vec![1e290, 2e290] }];
    assert_clean_svg(&render_interaction_svg(&x_cats, &series, "x", "y", &opts).unwrap());
    // Empty x → clean error.
    assert!(render_interaction_svg(&[], &series, "x", "y", &opts).is_err());
    // Mismatched series length → clean error.
    let series = vec![InteractionSeries { label: "s".to_string(), y: vec![1.0] }];
    assert!(render_interaction_svg(&x_cats, &series, "x", "y", &opts).is_err());

    // Contour: 1x1 grid; extreme values.
    let grid = ContourGrid { x_range: (0.0, 1.0), y_range: (0.0, 1.0), nx: 1, ny: 1, values: vec![42.0] };
    assert_clean_svg(&render_rsm_contour_svg(&grid, None, "x", "y", &opts).unwrap());
    let grid = ContourGrid { x_range: (0.0, 1.0), y_range: (0.0, 1.0), nx: 2, ny: 2, values: vec![1e290, 2e290, 3e290, 4e290] };
    assert_clean_svg(&render_rsm_contour_svg(&grid, Some((0.5, 0.5)), "x", "y", &opts).unwrap());
    // Invalid ranges → clean error.
    let grid = ContourGrid { x_range: (1.0, 1.0), y_range: (0.0, 1.0), nx: 2, ny: 2, values: vec![1.0; 4] };
    assert!(render_rsm_contour_svg(&grid, None, "x", "y", &opts).is_err());

    // Profiler: single response single point.
    let responses = vec![ProfilerResponse {
        name: "r".to_string(),
        spec: DesirabilitySpec {
            response_name: "r".to_string(),
            goal: DesirabilityGoal::Target { target: 0.5 },
            low: 0.0,
            high: 1.0,
            weight: 1.0,
            s: 0.0,
            t: 1.0,
        },
        points: vec![(0.5, 0.5)],
    }];
    assert_clean_svg(&render_desirability_profiler_svg(&responses, (0.0, 1.0), "t", &opts).unwrap());
    // Empty responses → clean error.
    assert!(render_desirability_profiler_svg(&[], (0.0, 1.0), "t", &opts).is_err());
    // Invalid t_range → clean error.
    assert!(render_desirability_profiler_svg(&responses, (1.0, 1.0), "t", &opts).is_err());
}

// ---------------- reliability_plot ----------------

fn km_groups() -> Vec<KaplanMeierGroup> {
    vec![
        KaplanMeierGroup {
            name: EVIL.to_string(),
            obs: vec![
                ReliabilityObs { time: 1.0, event: true },
                ReliabilityObs { time: 2.0, event: true },
                ReliabilityObs { time: 3.0, event: false },
                ReliabilityObs { time: 4.0, event: true },
            ],
        },
        KaplanMeierGroup {
            name: "control".to_string(),
            obs: vec![
                ReliabilityObs { time: 1.5, event: true },
                ReliabilityObs { time: 2.5, event: false },
                ReliabilityObs { time: 3.5, event: true },
            ],
        },
    ]
}

#[test]
fn reliability_determinism_and_escaping() {
    let groups = km_groups();
    let opts = ReliabilityPlotOptions { title: Some(EVIL.to_string()), x_label: Some(EVIL.to_string()), y_label: Some(EVIL.to_string()), ..Default::default() };
    let a = render_kaplan_meier_svg(&groups, &opts).unwrap();
    let b = render_kaplan_meier_svg(&groups, &opts).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);

    let obs = vec![
        ReliabilityObs { time: 1.0, event: true },
        ReliabilityObs { time: 2.0, event: true },
        ReliabilityObs { time: 3.5, event: true },
        ReliabilityObs { time: 5.0, event: false },
    ];
    let a = render_weibull_prob_svg(&obs, WeibullProbKind::Weibull, &opts).unwrap();
    let b = render_weibull_prob_svg(&obs, WeibullProbKind::Weibull, &opts).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);
    let a = render_weibull_prob_svg(&obs, WeibullProbKind::Lognormal, &opts).unwrap();
    assert_clean_svg(&a);

    let alt_obs = vec![
        AltObservation { stress: 100.0, life: 1000.0, event: true },
        AltObservation { stress: 150.0, life: 500.0, event: true },
        AltObservation { stress: 200.0, life: 200.0, event: false },
    ];
    let input = AltInput { obs: &alt_obs, transform: StressTransform::Arrhenius, use_stress: 125.0 };
    let a = render_alt_life_stress_svg(&input, &opts).unwrap();
    let b = render_alt_life_stress_svg(&input, &opts).unwrap();
    assert_eq!(a, b);
    assert_clean_svg(&a);
}

#[test]
fn reliability_edge_cases() {
    let opts = ReliabilityPlotOptions::default();
    // KM single group single event.
    let groups = vec![KaplanMeierGroup {
        name: "g".to_string(),
        obs: vec![ReliabilityObs { time: 1.0, event: true }],
    }];
    assert_clean_svg(&render_kaplan_meier_svg(&groups, &opts).unwrap());
    // KM extreme magnitudes.
    let groups = vec![KaplanMeierGroup {
        name: "g".to_string(),
        obs: vec![ReliabilityObs { time: 1e290, event: true }, ReliabilityObs { time: 2e290, event: true }],
    }];
    assert_clean_svg(&render_kaplan_meier_svg(&groups, &opts).unwrap());
    // Empty groups → clean error.
    assert!(render_kaplan_meier_svg(&[], &opts).is_err());
    // Group with no obs → clean error.
    let groups = vec![KaplanMeierGroup { name: "g".to_string(), obs: vec![] }];
    assert!(render_kaplan_meier_svg(&groups, &opts).is_err());

    // Weibull single obs → clean error (needs >= 2).
    let obs = vec![ReliabilityObs { time: 1.0, event: true }];
    assert!(render_weibull_prob_svg(&obs, WeibullProbKind::Weibull, &opts).is_err());
    // Constant times → no panic (ok or clean error).
    let obs = vec![ReliabilityObs { time: 2.0, event: true }, ReliabilityObs { time: 2.0, event: true }];
    let _ = render_weibull_prob_svg(&obs, WeibullProbKind::Weibull, &opts);
    // Extreme magnitudes.
    let obs = vec![ReliabilityObs { time: 1e10, event: true }, ReliabilityObs { time: 2e10, event: true }, ReliabilityObs { time: 3e10, event: false }];
    assert_clean_svg(&render_weibull_prob_svg(&obs, WeibullProbKind::Lognormal, &opts).unwrap());

    // ALTS: single obs → no panic; invalid stress → clean error.
    let alt_obs = vec![AltObservation { stress: 100.0, life: 1000.0, event: true }];
    let input = AltInput { obs: &alt_obs, transform: StressTransform::Arrhenius, use_stress: 100.0 };
    let _ = render_alt_life_stress_svg(&input, &opts);
    let alt_obs = vec![AltObservation { stress: 0.0, life: 1000.0, event: true }];
    let input = AltInput { obs: &alt_obs, transform: StressTransform::Arrhenius, use_stress: 100.0 };
    assert!(render_alt_life_stress_svg(&input, &opts).is_err());
    let alt_obs = vec![AltObservation { stress: 100.0, life: 1000.0, event: true }];
    let input = AltInput { obs: &alt_obs, transform: StressTransform::InversePower(2.0), use_stress: 1e300 };
    let _ = render_alt_life_stress_svg(&input, &opts);
}
