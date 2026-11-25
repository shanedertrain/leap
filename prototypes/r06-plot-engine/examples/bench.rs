//! Benchmark harness for the R06 prototype. Prints a JSON object with raw
//! timings to stdout; never used in CI gates.

use r06_plot_engine::*;
use std::time::Instant;

fn synthetic_points(n: usize, epoch_ns: i64, value_origin: f64) -> Vec<DataPoint> {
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
            let ts = epoch_ns + (i as f64 * 1_000_000.0) as i64; // 1 ms apart
            let x = ts as f64;
            let y = value_origin + 1e-6 + frac * 2e-6;
            DataPoint {
                row_id: i as u64,
                x,
                y,
            }
        })
        .collect()
}

fn base_spec(n_total: u64) -> PlotSpec {
    PlotSpec {
        spec_version: 1,
        dataset: DatasetRef {
            dataset_id: "synthetic".into(),
            version: 1,
            fingerprint: Some("bench".into()),
        },
        scope: Scope {
            row_ids: vec![],
            row_count_total: Some(n_total),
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

fn main() {
    let epoch_ns = 1_700_000_000_000_000_000i64;
    let n = 100_000usize;
    let points = synthetic_points(n, epoch_ns, 1e9);

    // Brushing: 10 iterations over the same rect; report each latency.
    let rect = BrushRect::new(
        epoch_ns as f64 + 20_000_000_000.0,
        epoch_ns as f64 + 50_000_000_000.0,
        1e9 + 1.2e-6,
        1e9 + 1.8e-6,
    );
    let mut brushes = Vec::new();
    for _ in 0..10 {
        let t0 = Instant::now();
        let ids = brush_rows(&points, &rect, 1e-12);
        brushes.push(serde_json::json!({
            "selected": ids.len(),
            "elapsed_ms": t0.elapsed().as_secs_f64() * 1000.0,
        }));
    }

    // Deterministic full-data selection check against brute force.
    let selected = brush_rows(&points, &rect, 1e-12);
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
    let accuracy_ok = selected == expected;

    // SVG export over a 1k-point subset.
    let small = &points[..1_000];
    let spec = base_spec(n as u64);
    let selected_small: Vec<u64> = brush_rows(
        small,
        &BrushRect::new(
            epoch_ns as f64,
            epoch_ns as f64 + 2_000_000_000.0,
            1e9,
            1e9 + 2e-6,
        ),
        spec.precision.selection_tolerance_f64,
    );
    let opts = SvgRenderOptions {
        width: 640,
        height: 480,
        title: "R06 prototype",
        selected: &selected_small,
    };
    let t0 = Instant::now();
    let svg = render_svg(&spec, small, &opts).expect("svg render");
    let svg_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let svg_bytes = svg.len();
    let svg_repeat = render_svg(&spec, small, &opts).expect("svg render repeat");
    let svg_deterministic = svg == svg_repeat;

    // Scatter export over the same 1k-point subset: point marks, no line path.
    let mut scatter_spec = base_spec(n as u64);
    scatter_spec.layers[0].mark = Mark::Scatter;
    let t0 = Instant::now();
    let scatter_svg = render_svg(&scatter_spec, small, &opts).expect("scatter svg render");
    let scatter_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let scatter_bytes = scatter_svg.len();
    let scatter_repeat = render_svg(&scatter_spec, small, &opts).expect("scatter svg repeat");
    let scatter_deterministic = scatter_svg == scatter_repeat;

    let report = serde_json::json!({
        "dataset": {
            "rows": n,
            "x": "epoch_ns + i * 1_000_000 ns (1 ms steps), stored as f64",
            "y": "value_origin + uniform(1e-6..3e-6) (i.e. 1e9 + 1e-6 .. 1e9 + 3e-6)",
            "generator": "deterministic LCG (6364136223846793005, 1442695040888963407)",
        },
        "brush_100k": {
            "iterations": brushes,
            "exact_match": accuracy_ok,
            "selected_rows": selected.len(),
        },
        "svg_export": {
            "mark": "line",
            "points": small.len(),
            "bytes": svg_bytes,
            "render_ms": svg_ms,
            "deterministic_repeat": svg_deterministic,
        },
        "svg_export_scatter": {
            "mark": "scatter",
            "points": small.len(),
            "bytes": scatter_bytes,
            "render_ms": scatter_ms,
            "deterministic_repeat": scatter_deterministic,
        },
        "environment": std::env::consts::OS,
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}
