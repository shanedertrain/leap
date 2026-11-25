# Technology selection and decision gates

Rust is the primary application language. Select libraries by correctness, fit, maintenance, measured performance, licenses and portability; do not set a quota for Rust code. Rust is not intrinsically faster than optimized C++ or compiled Python numerical kernels.

| Layer | Candidates | Proposed direction |
|---|---|---|
| GUI | egui/eframe, Densa, GPUI/GPUI Kit | egui leading; equivalent prototypes |
| GPU | wgpu, framework-specific renderer | wgpu leading, evaluate supported backends/fallback |
| Plotting | rsplot, Rerun components, Densa, Plotters | own plot spec; adapter and export prototypes |
| Data model | arrow-rs | canonical typed buffers; own semantics |
| Query | DataFusion, Polars; DuckDB comparison if justified | choose one default; test versions and adapters |
| Storage | Parquet, Arrow IPC, SQLite | immutable content objects + transactional manifest |
| Numerical | faer, ndarray, nalgebra, statrs, argmin, sprs | select by method and benchmarks |
| Inference | Anofox, inferust, rs-stats, survival, existing SciPy/R | audit per method; reference tests |
| DSP | RustFFT, realfft, rubato | native candidates |
| Providers | Rust, isolated Python, optional R, vetted native libraries | only bundle needed methods; CPU required |
| Packaging | native installers, python-build-standalone if needed | offline clean machine test |
| Plugins | compiled Rust registry, versioned subprocess, later WASI | defer native dynamic ABI; Wasmtime candidate |

## Evaluation method

Record exact upstream commit/tag, license files and notices, dependency tree, release cadence, API maturity, supported targets, CI coverage, issues relevant to our use and a minimal reproducible proof. For GUI, implement same data core and full workflow; for query engine, use same logical dataset and operations; for statistics, compare exact conventions and independent reference cases. No score based solely on README promises or stars.

Use mandatory pass/fail constraints first: offline operation; legal compatibility; no data loss; correctness; local CPU analytical path; accessible basic workflow; target OS feasibility; replaceable boundary. Then score on 0–5 scale with evidence: correctness/fit 25%, performance/resource use 25%, maintenance/upstream stability 15%, implementation and integration effort 15%, cross-platform UX 15%, build/package burden 5%. Adjust weights in an ADR before collecting results if needed; record raw scores and rationale, and sensitivity to weights. For non-UI components replace UX weight with relevant interoperability/ergonomics criteria. Do not fabricate numeric scores for untested candidates.

## Specific experiments

- Arrow: compare actual Rust crate versions, feature flags, C Data Interface ownership and lifetime, IPC memory mapping, null/dictionary/nested types, timestamp precision, allocations/copies. Arrow compatibility is not guaranteed by name alone.
- GUI: spreadsheet editing, linked plot brushing, dock layout, native dialogs, DPI, keyboard navigation, screen readers, graphics fallback and headless testing. Record build times, dependency sizes, maintenance burden.
- Queries: cold/warm filters, joins, group-by, sorts, streaming import, bounded-memory spill and cancellation. Include repeated small edits, large static data and realistic sensor tables. Verify result equality.
- Statistical providers: numerical coverage, algorithm and assumptions, p-value tails, conditioning, memory, concurrency, reproducibility and license. Use established independent implementations; never prefer Rust if it is less correct.
- Plot: scatter vs line data, density aggregation vs exact selection, zoom/pan latency, SVG/PDF fidelity and high-resolution timestamps. Test integrated GPU and fallback.

## Decision outcome

R11 synthesizes the evidence and ADRs; record rejected alternatives, exit strategy and migration trigger. A candidate may win for one narrow component without being adopted as the entire framework. Default to a new workspace with selective reuse; revisit only if evidence shows a fork substantially reduces effort without compromising canonical semantics, licensing or maintainability.
