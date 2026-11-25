# Upstream reuse research inventory

Candidate descriptions reflect prior investigation and are not verified compatibility findings. Inspect source/manifests and pin revisions in R03; repository names may move. Reuse directly where appropriate, contribute improvements upstream, adapt narrowly when required, fork only with maintenance plan. Own dataset semantics, analysis contract and plot spec. Never maximize copied code or original code as a metric.

| Project | Candidate use / specific audit |
|---|---|
| [Octa](https://github.com/thorstenfoltz/octa) | File adapters, spreadsheet UX, undo, CLI, packaging; inspect row-major CellValue and Glow backend coupling; do not inherit canonical model blindly |
| [Densa](https://github.com/densa-rs/densa) | Arrow adapters, GridSource/GridModel, paged grid, incremental views, M4 time series, frame handoff; distinct UI toolkit, inspect crate boundaries and maturity |
| [Rerun](https://github.com/rerun-io/rerun) | Cargo-layer checks, blueprints, view registry, selection and GPU architecture; domain-specific temporal entity store not canonical table |
| [Rerun egui crates](https://github.com/rerun-io/egui_crates) | Virtualized table, sticky columns, resizing and integration |
| [rsplot](https://github.com/physwkim/rsplot) | Scientific plot model, wgpu renderer, dirty updates, axes; verify precision, licensing and egui/wgpu compatibility |
| [GPUI Component](https://github.com/duo/gpui-component) | Docking, desktop components, keyboard editing; check current repo redirects, GPU interoperability |
| [egui](https://github.com/emilk/egui) | Desktop immediate-mode UI, accessibility and rendering features |
| [jamovi](https://github.com/jamovi/jamovi), [JASP](https://github.com/jasp-stats/jasp-desktop) | Statistical descriptors and reactive report UX; audit copyleft before copying code |
| [NIST Dataplot](https://github.com/usnistgov/dataplot) | Engineering statistics, published numerical references; verify file-level rights |
| [Vega-Lite](https://github.com/vega/vega-lite), [VegaFusion](https://github.com/vega/vegafusion) | Declarative graph grammar, query-backed transforms and interactions |
| [Datashader](https://github.com/holoviz/datashader), [Plotters](https://github.com/plotters-rs/plotters), [ImPlot](https://github.com/epezent/implot) | Density aggregation, vector export, plot interactions |
| [Arrow Rust](https://github.com/apache/arrow-rs), [DataFusion](https://github.com/apache/datafusion), [Polars](https://github.com/pola-rs/polars) | Canonical buffers, query engines; compare version compatibility and copies |
| [faer](https://github.com/faer-rs/faer-rs), [statrs](https://github.com/statrs-dev/statrs), [argmin](https://github.com/argmin-rs/argmin) | Numerical foundations; method-level verification |
| [anofox-regression](https://github.com/sipemu/anofox-regression), [anofox-statistics-rs](https://github.com/sipemu/anofox-statistics-rs), [inferust](https://docs.rs/inferust/) | Statistical inference coverage, algorithms, test/reference independence |
| [RustFFT](https://github.com/ejmahler/RustFFT), [realfft](https://github.com/HEnquist/realfft) | DSP |
| [PyDOE](https://github.com/pydoe/pydoe), [PyOptEx](https://pyoptex.readthedocs.io/), [AlgDesign](https://cran.r-project.org/package=AlgDesign) | DOE coverage and algorithms |
| [SciPy](https://github.com/scipy/scipy), [statsmodels](https://github.com/statsmodels/statsmodels), [scikit-learn](https://github.com/scikit-learn/scikit-learn), [R](https://www.r-project.org/) | Mature providers and independent references (specific packages audited) |
| [python-build-standalone](https://github.com/astral-sh/python-build-standalone) | Redistributable local Python runtime candidate |

For each: record tree and exact dependency graph; summarize internal data ownership, public interfaces, UI/render dependencies, lifecycle/concurrency, test quality and release cadence; identify candidate files and coupling; run a small integration proof; record build targets and licensing/provenance. Mark adopt/adapt/study/reject with reasons and maintenance burden. A README feature does not establish our compatibility. Do not combine toolkits without proof or fork a full application just because it already has generic features. See templates/PROVENANCE.md.
