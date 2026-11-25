# Scientific visualization

## Architecture

Own a versioned grammar/specification independent of backend: dataset/version, column roles, scope, statistical transformations, marks, layers, scales, axis bounds/units, categorical order, facets, aesthetic channels, legends, uncertainty, annotations and interaction policy. The planner resolves projections/filters and computes transformations on full intended data. Produce a backend-neutral scene or render-ready geometry with row identity/aggregate lineage. Use rsplot/egui/wgpu as candidate interactive backend, Plotters or dedicated vector backend for export, study Vega-Lite/VegaFusion, Datashader, Rerun and Densa. Avoid embedding a browser as the default rendering strategy. Do not couple analysis results to widget types.

## Interaction

Central selection service operates on stable IDs with dataset version and origin; linked tables and plots subscribe without feedback loops. Brush/lasso/point selection, additive/subtractive selection, hover, zoom, pan, reset, axis linking, tooltip and keyboard equivalents. Exact region membership is evaluated against underlying data, not raster pixels alone; show progress and cancel for expensive queries. A plot's aggregated bin can map to many records. Hiding, selecting and excluding remain independent. Sort/filter/compaction cannot silently remap selections. Distinguish displayed sample/density from full-data analysis.

## Rendering and precision

Small datasets: individual marks. Dense scatter: persistent GPU buffers or tiled density aggregation; exact selection via query/index. Dense ordered lines: min/max/first/last or validated extrema-preserving decimation, no line across missing gaps; irregular timestamps preserved. Adaptive level of detail depends on zoom and budget; disclose approximation for display. Use f64/integer origin subtraction before conversion to f32, retain original coordinates for tooltips and exact selection; high-precision timestamp and near-equal-value fixtures required. Handle logarithmic/nonpositive values, axis inversion, clipping and categorical order explicitly. GPU buffers have allocation budgets, dirty updates, release on close/device loss and supported fallback path.

## Required plot families

P0: scatter, line, bar, histogram, box, ECDF/Q-Q, correlation, residual/fit plots. P1: control charts, Pareto, probability plots, prediction profiler, interaction/effects, contour/response surface, DOE diagnostics. P2: violin/density, parallel coordinates, scatter matrix, PCA/biplot, survival, 3D, spectrograms, uncertainty overlays. Layer composition supports fit/confidence bands, reference lines, target/spec limits and facets. Full registry is separate.

## Export

Same plot specification and data scope drive on-screen and publication export. SVG/PDF vector marks/text where feasible, PNG high DPI, explicitly rasterize dense layers when appropriate; report resolution and preserve axes, legends, units and uncertainty. Export should not use a screen capture as the sole implementation. Include accessible labels and data/table export for charts. Test rendering fidelity with stable semantic scene tests and platform-tolerant screenshots, not pixel-perfect cross-platform GPU comparisons.

## Acceptance

Create two linked scatter plots and histogram; brush a region, confirm exact IDs against CPU reference, change sort/zoom, export and reopen. Compare 10M independent scatter points separately from 20M ordered samples. Test gaps, tiny deltas near epoch timestamps, DPI, color-blind palettes, legends, labels and SVG text/geometry. Record p50/p95/p99 frame and selection latency, allocation and visible data coverage; no statistical calculations from decimated geometry.
