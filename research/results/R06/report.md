# R06 — Visualization prototypes: rendering/graph grammar

**Scope.** Declarative plot spec schema, linked brushing/selection contract (exact IDs against full data, dataset-version bound), f64-origin origin-subtraction precision transform, downsampling invariants, and SVG/PDF export requirements. This is G1 research; no production rendering code is landed. No network access is available in this sandbox, so all external renderer/library claims are `blocked/deferred` with exact next steps.

## 1. Question and scope
Question: what specification/contract should the application adopt so that scatter/line rendering, exact brush selection, f64-origin precision, downsampling, and SVG/PDF export are backend-neutral and reproducible?
In scope: plot_spec_schema.json, selection/precision/decimation invariants, offline Python reference tests. Out of scope (deferred): actual rsplot/egui/wgpu integration, GPU benchmarking, pixel/rendering fidelity tests on real hardware (require G2 hardware + source fetch).

## 2. Candidate versions / links / licenses
- rsplot: candidate interactive backend (per VISUALIZATION_ENGINE.md and MASTER_PLAN.md; status "Leading candidate, not frozen"). License/source revision: **blocked/deferred** — no network access; must be pinned by R03/R06 with exact commit hash before any adoption. Do not cite a version here.
- Plotters / dedicated vector backend for export; Vega-Lite/VegaFusion; Datashader; Rerun; Densa; rsplot. Same status: **blocked/deferred** (R03 source/license audit). No URLs are invented; the references live in VISUALIZATION_ENGINE.md / UPSTREAM_REUSE.md and SOURCES.md.
- No benchmark numbers are claimed in this report.

## 3. Source files and dependency graph
- Local references read in this work: VISUALIZATION_ENGINE.md, DESKTOP_UI.md, PERFORMANCE_REQUIREMENTS.md, benchmarks/BENCHMARK_PROTOCOL.md, research/WORKSTREAMS.md, AGENTS.md/MASTER_PLAN.md.
- `research/results/R06/plot_spec_schema.json` is the machine-readable spec contract (new).
- `research/results/R06/test_precision_brushing.py` is the offline reference implementation and test (new).
- `prototypes/r06-plot-engine/` — typed Rust prototype (new): declarative `PlotSpec`, f64-origin precision transform, exact full-data brushing, deterministic SVG export (plotters 0.3 `svg_backend`, serde).
- Dependency graph (planned, not landed): planner → plot_spec_schema (versioned, backend-neutral) → renderer adapter (rsplot/egui/wgpu candidate) → SVG/PDF export backend; selection service consumes stable row IDs + dataset version, not raster geometry. No production code paths were wired.

## 4. Commands and environments
- Environment: Linux worktree, Python 3.14.8, stdlib only, no network, no GPU.
- Command to verify Python tests: `python3 -m unittest research/results/R06/test_precision_brushing.py -v` (expected: 8 tests OK).
- Command to verify Rust prototype: `cargo test -p r06-plot-engine --offline --locked` (expected: 11 tests OK).
- Raw Rust timings: `cargo run -p r06-plot-engine --offline --example bench` (dev/debug profile; recorded in `research/results/R06/rust_benchmarks.json`).
- Gate command (not run by worker): `the gate runs the project's check on your merge; do not run it.`

## 5. Results with raw artifacts
Artifacts:
- `research/results/R06/plot_spec_schema.json` — declarative plot spec JSON schema (versioned; layers, scales, scope, selection_contract, precision, export).
- `research/results/R06/test_precision_brushing.py` — 8 offline unittests on synthetic data (seeded, no network).
- `the gate runs the project's check on your merge; do not run it.` run by the gate on merge.

Verified results (from the test run):
- f64 origin subtraction keeps epoch-scale timestamps with tiny deltas representable and distinct in f32 (`test_epoch_scale_timestamps_tiny_deltas`, `test_no_future_datetime_regression`). Claim: **prototype_tested** (our reference implementation; not production renderer).
- Exact brush selection over full f64 data matches brute-force reference; decimated geometry is explicitly never used as the selection source (`test_selection_matches_full_data_reference`, `test_bin_aggregates_do_not_shrink_selection_region`). Claim: **prototype_tested**.
- Extrema-preserving decimation (gap-aware when a gap threshold is given) keeps first/last and per-bucket local max/min, retains global extrema, and returns segments that never bridge explicit gaps (`test_keep_first_last_and_extrema`, `test_gap_not_bridged`, `test_decimation_never_increases_count`). Claim: **prototype_tested** (reference model; not a production renderer).

### Rust prototype (prototypes/r06-plot-engine)
Artifacts:
- `prototypes/r06-plot-engine/src/lib.rs` — typed `PlotSpec` (scatter/ordered line marks, axis units, scope, versioned schema contract), `OriginTransform` (f64 re-centering with x centered on `timestamp_origin_ns` for the temporal axis, integer ns-delta subtraction before f32 screen projection), `brush_rows` (exact full-data f64 rectangle → sorted stable u64 row_ids), `render_svg` (plotters `SVGBackend`, labels/units, per-layer mark dispatch: scatter draws an unconnected point cloud and line draws an ordered path, selected-subset highlight, deterministic bytes).
- `prototypes/r06-plot-engine/examples/bench.rs` — benchmark harness (deterministic synthetic data; line and scatter SVG exports).
- `research/results/R06/rust_benchmarks.json` — raw 100k-point brushing timings (10 iterations, ~1.44–2.28 ms in dev/debug profile; 10682 selected of 100000; exact match vs brute force with the same tolerance expansion), 1k-point line SVG export (73080 bytes; deterministic repeat; render ~3.5 ms) and 1k-point scatter SVG export (157000 bytes; deterministic repeat; render ~5.5 ms; dev/debug profile).

Verified results (from the test run: `cargo test -p r06-plot-engine --offline --locked` → 11 passed):
- `scatter_mark_draws_points_without_connecting_line`: a scatter-mark spec emits one background point mark per input row and zero line-series polylines, while the selected subset is still highlighted. A direct probe showed the previous shared `LineSeries` emitted the identical `#3366BB` polyline for both scatter and line specs; the renderer now dispatches on `Layer.mark` before drawing background geometry. Claim: **prototype_tested**.
- `line_mark_draws_ordered_path_without_scatter_cloud`: a line-mark spec emits exactly one ordered line-series path and no background scatter marks, with the selected subset highlighted. Claim: **prototype_tested**.
- `from_spec_recenters_x_on_timestamp_origin` / `box_mark_serializes_and_deserializes_as_box`: `OriginTransform::from_spec` now re-centers the temporal axis on `timestamp_origin_ns` (not `value_origin`) and `Mark::Box_` serializes as `"box"` per the schema. Claim: **prototype_tested**.
- `precision_transform_keeps_tiny_deltas_distinct`: `1e9 + 1e-6` stays distinguishable after re-centering; epoch-scale ns timestamps keep their integer-ns delta exact (integer subtraction) while the raw f32 cast collapses it (`ns0 as f32 == (ns0 + 1) as f32`). Claim: **prototype_tested**.
- `brush_matches_brute_force_and_is_sorted` (5k points) and `brush_100k_accuracy_and_latency` (100k points, <500 ms assertion; ~1.44–2.28 ms observed): selection matches a brute-force reference that applies the same tolerance expansion over full f64 data and is sorted, deduplicated, and uses no decimated geometry. Claim: **prototype_tested**.
- `svg_export_is_deterministic_and_has_units` / `svg_export_rejects_empty_data`: two identical line-mark renders are byte-equal; output contains the title, x/y unit labels; empty data rejected. Claim: **prototype_tested**.

## 6. Alternatives and tradeoffs
- Pure raster/pixel-hit brushing (fast) vs. exact full-data query (correct): spec requires exact selection; dense layers may be decimated for display only, never for selection. Tradeoff: selection latency vs. correctness. Reference target (PERFORMANCE_REQUIREMENTS.md): cached linked selection p95 <= 50 ms with exact uncached query distinguished.
- f32 origin-subtraction vs. f64 GPU buffers vs. f64 mantissa splitting: origin subtraction is the simplest correct approach for timestamp/epoch-scale axes and is encoded in the schema.
- SVG/PDF export from the same spec vs. screen capture: same spec drives on-screen and export; dense layers rasterize; text/axes/legends stay vector.

## 7. Failures and uncertainty
- Failures: none in test run. Uncertainties: actual f32 GPU buffer precision, rsplot/egui/wgpu integration behavior, and SVG/PDF export fidelity are untested here (blocked on source fetch + hardware).
- The note in the schema about `exact_against_full_data: true` is a contract requirement, not a runtime assertion; the Python tests verify the reference semantics, not the production renderer.

## 8. Risk/maintenance
- Schema versioning must be enforced (spec_version integer). Risk: adapters drift from the spec — mitigate by backend-neutral schema + contract tests.
- Decimation must stay display-only; risk of silently analyzing from decimated geometry — mitigated by explicit policy enum in schema and test.
- License risk: rsplot/wgpu/egui licensing unverified in this sandbox (see R03).

## 9. Recommended decision and proposed ADR
Adopt a versioned, backend-neutral plot spec (`plot_spec_schema.json`) as the G2-ready contract, with exact-selection and f64-origin precision as hard requirements, linked to a central selection service bound to dataset version. Proposed ADR (to be owner-approved in R11): "Declarative plot spec with exact full-data selection and f64-origin precision; no display/decimated geometry in selection or statistical scopes; SVG/PDF export from same spec."

## 10. Follow-up tasks with allowed paths and acceptance
- R11/G2: owner decision on rsplot vs. Plotters vs. egui/wgpu vs. Vega-Lite/Datashader for on-screen rendering; pin exact source revisions and confirm licenses (requires network/R03).
- G2 prototypes: implement the spec in the chosen backend; validate against B04/B05/B06/B11 fixtures in benchmarks/BENCHMARK_PROTOCOL.md and report p50/p95/p99 latency, allocation and coverage.
- R07/R06 coordination: share synthetic-data contracts; precision fixtures (integer ns timestamps near epoch, f64 large offset/tiny delta, log axes).

## Claim label summary
- Documented: VISUALIZATION_ENGINE.md, PERFORMANCE_REQUIREMENTS.md, BENCHMARK_PROTOCOL.md guidance.
- source_inspected: none in this sandbox (no network); rsplot/plotters/egui/wgpu/Vega-Lite/Datashader/Rerun/Densa source not fetched.
- prototype_tested: the offline reference-model tests above, plus the typed Rust prototype in `prototypes/r06-plot-engine` (11 unit tests; scatter/line mark dispatch, 100k-point brushing and deterministic SVG export recorded in `rust_benchmarks.json`).
- independently_verified: not yet (this report is the prototype claim; independent verification is the gate's job on merge).
