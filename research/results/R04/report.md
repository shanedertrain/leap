# R04 — Desktop prototypes: egui/eframe+wgpu vs Densa vs GPUI

Mission: R04 (Desktop prototypes). Evidence labels used throughout: `documented` (from repo docs), `source_inspected` (not done here — no sources available offline), `prototype_tested` (not done — blocked), `independently_verified` (not done).

## Question and scope
Equivalent minimal desktop prototypes of the same vertical UX workflow (import/grid/edit, docking, linked plots, selection, accessibility, DPI, software fallback, offline build) for three candidates: egui/eframe+wgpu, Densa, GPUI. Deliver: rubric.json and the exact prototype harness spec. This report does NOT contain measured results: the sandbox has no network access and no `cargo`/`rustc`/`rustup` toolchain, so no source fetch, no build, and no benchmark execution is possible. Everything requiring a toolchain or network is explicitly **blocked/deferred** with exact next steps (see below).

## Scope of data and harness
- Shared synthetic dataset: 1,000 rows x 4 float64 columns + 2 string columns, deterministic seed 20261123 (per BENCHMARK_PROTOCOL.md fixture discipline; actual generator not built here — deferred).
- Workflow (identical across candidates): launch -> load synthetic dataset -> virtual grid with typed headers -> edit 3 cells -> undo/redo -> multi-select rows -> linked scatter plot with region brushing -> docked views (tree/data/plots/status) -> TSV copy -> keyboard-only navigation pass -> DPI/scale pass -> software-fallback rendering pass -> build (offline, pinned).

## Candidate versions/links/licenses
Per repo UPSTREAM_REUSE.md (documented):
- [egui](https://github.com/emilk/egui) — Desktop immediate-mode UI; repo calls it the leading candidate (documented; MIT license per upstream docs, but license file content **not fetched/inspected here**).
- [Densa](https://github.com/densa-rs/densa) — Arrow adapters, GridSource/GridModel, paged grid, incremental views, M4 time series, frame handoff; distinct UI toolkit; inspect boundaries/maturity (documented; license not inspected here).
- [GPUI Component](https://github.com/duo/gpui-component) — docking, desktop components, keyboard editing; check current repo redirects, GPU interoperability (documented; license not inspected here).
- Related (not in rubric scope, noted for R06): rsplot, rerun egui crates.
Exact versions/revisions/licenses: **blocked offline** — requires network fetch of repos/manifests; see deferred items.

## Source files and dependency graph
Not inspectable offline. Expected graph (documented as hypothesis, not verified):
- egui/eframe: `eframe` -> `egui` -> `wgpu`/`glow` render backend, `egui-wgpu`; grid/plot via companion crates or custom widgets; rsplot adapter for plots (TECHNOLOGY_SELECTION.md: rsplot/egui/wgpu leading candidate).
- Densa: grid kernel (GridSource/GridModel) + Arrow adapter + desktop shell; dependency graph unverified.
- GPUI: `gpui` + `gpui-component` + render stack; dependency graph unverified.
No source files were read or hashed; no provenance hashes recorded. Do not treat any of this as source_inspected.

## Commands and environments
Environment (this sandbox, verified): Linux x86_64 (g481, kernel 7.2.8-9-omarchy), no `cargo`, no `rustc`, no `rustup` (checked in PATH), no network. Therefore:
- `cargo --version` → not found (documented via `which`)
- `rustc --version` → not found (documented via `which`)
No prototype build or run was executed. No benchmark was run. No numeric results exist.

## Results with raw artifacts
None — blocked. Per the evidence policy, **no numeric scores, FPS, latency, or build times are reported**. The rubric (rubric.json) lists every criterion with score `null` and status `not_measured_blocked_offline`, plus documented notes and mandatory pass/fail constraints left `not_verified_blocked_offline`. Any future run must append raw CSV/JSON artifacts under `research/results/R04/` (per BENCHMARK_PROTOCOL.md: hardware, OS/driver, power mode, viewport, DPI, build flags, dependency versions, warm-up, sample counts, median/p95/p99) before a score can be reported.

## Prototype harness spec (exact, for a future networked run)
Repository shape (isolated, disposable; not merged): `research/results/R04/prototype/` (created only on the executing machine; it is deliberately absent here).

1. Workspace: one crate per candidate — `prototype/egui_app`, `prototype/densa_app`, `prototype/gpui_app` — all pinning the same shared `dataset_core` crate (fixture schema: rows, columns, stable IDs, timestamps; seed 20261123; 1,000x4 f64 + 2 strings, plus a 10k/100k variant).
2. Common harness trait (pseudo-contract): `fn build_ui(dataset: &Dataset, scenario: &Scenario) -> App`; scenarios: `grid_scroll`, `grid_edit_undo_paste`, `dock_layout`, `scatter_linked_selection`, `keyboard_only`, `dpi_scale_200`, `software_fallback`, `offline_build`.
3. Build (per candidate, from a clean checkout with a vendored offline registry):
   `cargo build --release --offline` (pinned `Cargo.lock`, `[patch]`/vendored sources, no network). Record compile wall-time (cold and warm), `target/` size, dependency count/size from `cargo tree --prefix none | wc -l` and `du -sh target/release`.
4. Run (release binary) under: `RUST_BACKTRACE=1`, capture stdout/stderr, wall-clock to first visible frame (startup, cold and warm), then scenario timed runs. For `grid_scroll`/`scatter_linked_selection`: record ≥1,000 frames/events; report median/p95/p99 (per PERFORMANCE_REQUIREMENTS.md: p95 frame ≤16.7 ms, cached linked selection ≤50 ms p95, input-to-visible ≤100 ms). For `offline_build`: verify zero network calls (e.g. unshare/no network namespace or blocked egress), record build success and artifact size.
5. Correctness comparison: identical dataset hash + identical expected selection set across candidates (row-ID sets must match exactly; do not ship unmatched selection).
6. Artifacts: `results/<candidate>/<scenario>.{json,csv}` with machine details, OS/driver/power, viewport/DPI, versions, flags, warm-up state, sample counts, p50/p95/p99, failures. No cherry-picking.
7. Harness must be run on target-class hardware (reference: 8 cores/16 GiB/integrated graphics); results from a non-target machine must be labeled nonrepresentative.

## Alternatives and tradeoffs
(documented in TECHNOLOGY_SELECTION.md / DESKTOP_UI.md)
- egui/eframe+wgpu: leading candidate; fast iteration, wgpu fallback; requires custom grid/plot/dock composition; accessibility/screen-reader coverage unverified.
- Densa: built for grid-centric desktop data work; distinct toolkit may reduce prototype cost for grid/editing but plots/docking need adapters; maturity/redirects unverified.
- GPUI: GPU-first retained-mode; strong desktop-component ambitions; grid/plot capability unverified; build burden typically higher; repo redirects and maintenance unverified.
Tradeoffs documented by the repo only; tradeoff quantification requires measured prototypes.

## Failures and uncertainty
- Sandbox has no network and no Rust toolchain → no fetch, no source inspection, no build, no run, no license inspection, no benchmark. Every claim above is `documented` from repo docs only; everything else is `blocked/deferred`.
- Densa/GPUI repo redirects and maturity are explicitly flagged unverified in UPSTREAM_REUSE.md.
- Screen-reader support, DPI behavior, graphics fallback, and offline build feasibility are **unverified by any measurement here**.
- Weight sensitivity: TECHNOLOGY_SELECTION.md weights 25/25/15/15/15/5; without measured scores, weight sensitivity cannot be computed. Do not interpret null totals as a winner.

## Risk/maintenance
- Toolkit abandonment or repo reorganization — mitigate via R03 license/provenance audit and pinned revisions; do not copy large upstream code.
- Copyleft incompatibility — unverified; license files not inspected here.
- Maintenance burden for grid/editing/accessibility in any toolkit — must be measured in prototype, not from READMEs.

## Recommended decision and proposed ADR
No selection is made by this report. The repository already carries `egui/eframe+wgpu` as the leading candidate (MASTER_PLAN.md, TECHNOLOGY_SELECTION.md, ADR_TEMPLATE.md: "Proposed egui, pending"). Recommend: do NOT freeze the GUI choice on this evidence. Proceed to:
- R03 license/provenance audit (Densa, GPUI, egui) — must complete before any production dependency lands.
- A networked, pinned prototype run (harness spec above) on target-class hardware to produce real measurements and rubric scores.
- ADR-001 (GUI toolkit and graphics fallback) only after prototype evidence lands; owner approval required (G2).

## Follow-up tasks with allowed paths and acceptance
| Task | Allowed path | Acceptance |
|---|---|---|
| R04-a (networked): fetch source revisions + licenses; rerun harness; record raw artifacts | research/results/R04/ | rubric.json scores filled with measured values; report updated with artifacts; ADR proposed |
| R03: license/provenance audit for the three candidates | research/results/R03/ | pinned revisions, license files, notices; adopt/adapt/study/reject per candidate |
| R11 (after R04): synthesize GUI decision | architecture-decisions/ | ADR-001 approved by owner |

## Deferred items (exact next steps)
All items requiring online docs/crates/source fetch:
1. Fetch exact egui/eframe/wgpu, Densa, GPUI repos and manifests (raw URLs from UPSTREAM_REUSE.md); record revisions and LICENSE files. Next step: networked machine with git; record `git rev-parse HEAD` and license text under `research/results/R04/`.
2. Build pinned prototypes (`cargo build --release --offline` once deps are vendored) — requires Rust toolchain + vendored crates; not possible in this sandbox.
3. Run scenario suite and fill rubric scores — requires target-class hardware (8 cores/16 GiB/integrated graphics) and release binaries.
4. Accessibility/screen-reader and DPI validation — requires a display + assistive tech; must not be inferred from code.
5. Offline build proof — requires a clean OS with network disabled; run R10/B12-style proof.
