# LEAP User Guide

LEAP (Linked Exploratory Analysis & Plotting, GPL-3.0-or-later) is a native statistical application with a desktop UI (`leap-desktop`) and a scriptable CLI (`leap`). This guide covers the desktop application; see `docs/CLI_REFERENCE.md` for the command-line tool.

## Launching the desktop app

Build the binary (debug) with `cargo build -p leap-app`, then run:

```
leap-desktop [--demo] [--open <PATH>] [--size <WxH>] [--script <JSON>] [--record-frames <DIR>] [--record-every <N>]
```

Flags (from `crates/leap-app/src/main.rs`):

- `--demo` — load the built-in engineering demo dataset on startup.
- `--open <PATH>` — open a CSV, Parquet or `.leap` project directory on startup (a positional path argument is also accepted when no flag is given).
- `--size <W>x<H>` — initial window size in points (default `1440x900`, minimum `960x640`).
- `--script <JSON>` — drive the live UI through a deterministic scenario JSON file (see "Scripted UI verification").
- `--record-frames <DIR>` — save lossless PNG frames to `DIR` for lossless frame-by-frame video recording.
- `--record-every <N>` — capture every Nth frame when recording (default `1`, minimum `1`).
- `-h`, `--help` — print usage.

An invalid argument prints an error and exits with code 2; a dataset that fails to open exits with code 1.

## Workspace profiles

Two layout presets are offered in the View menu ("Switch Profile", `Ctrl+Shift+P`, plus a "Toggle Profile" button and a `Theme:` cycle button in the top bar):

- **Classic Workbench** — table-first 3-pane sidebar (default 280 px) with the top menu taxonomy.
- **Modern Docked** — tabbed multi-panel docked layout (default sidebar 240 px), linked plots on the left.

## Themes

The View menu ("Theme" submenu and the top-bar "Theme" button) and `Ctrl+Shift+T` cycle through **System** (follows OS, default), **Light**, **Dark** and **High Contrast**. `Ctrl+Shift+H` toggles High Contrast. The theme is applied headless-safely via `zoom_factor` (not page style hacks), so HiDPI displays stay stable.

## Data Table sidebar (3 panes)

The left sidebar shows three panes (see `crates/leap-app/src/sidebar.rs`):

- Column list — modeling type per column (continuous/nominal/ordinal, with type-cycle button).
- Note/count pane — live row-state counts (total / selected / excluded).
- Actions — e.g. clear selection, invert selection, exclude selected, clear exclusions.

**Select vs Exclude are deliberately non-coupled.** A row that is excluded can never be selected (strict invariant): excluding a selected row un-selects it; selecting an excluded row does not select it. Selection only affects what analyses see (when configured); exclusion forces rows out of every computation. Rows not selected are still counted in totals; the selection never implies exclusion. `invert_selection` leaves excluded rows alone.

The Data Table supports sorting/filtering views, cell editing (commit/cancel), row selection (toggle/select-only/range), and undo/redo over edits and operations.

## Linked Brushing

Linked plots (scatter + histogram, `crates/leap-app/src/plots.rs`) always render the same underlying data and the same shared selection. Brush by dragging a rectangle on the scatter plot (or by programmatic `brush_select`); a plain click clears the selection; Escape cancels an in-flight brush. Both panels reflect the selection instantly.

## Formula Columns

Add a derived column with the table formula editor (Tables → "Formula Column", `Ctrl+Alt+L`) or the harness `add_formula` step. Formulas are `name = expression` strings over numeric columns (e.g. `yield_per_bar = yield_pct / pressure_bar`). Column expressions are validated at build time (unknown columns, invalid syntax are rejected) and evaluated row-wise; non-finite/missing values resolve to null.

## Role-Based Launch Dialogs

Analysis dialogs are role-based, not free-form forms (`crates/leap-app/src/launch.rs`). Each platform exposes a fixed set of drop-zone roles — e.g. Distribution: `Y, Response` (required, single), `Weight`, `Freq`; Fit Y by X: `Y, Response`, `X, Factor`, `By` (multi), `Weight`, `Freq`; Fit Model / Multivariate / Contingency use multi-select `Y`/`X` roles with `By`, `Weight`, `Freq` where applicable; Graph Builder has no role layout. The launch platform list is: Distribution, Fit Y by X, Fit Model, Multivariate, Contingency, Graph Builder. G5 engineering workbenches (DOE / SPC / Capability / Gage R&R / Reliability & Survival) are separate tabbed panels rather than launch dialogs.

## Collapsible Report Trees

The report outline is a collapsible tree (`crates/leap-app/src/report.rs`). The default outline contains sections such as Summary of Fit, ANOVA, Parameter Estimates, Diagnostics, Profiler, plus an appendix; each node has a chevron toggle and a section-scoped action menu. Section actions are recorded through a sink; the panel is headless-testable.

## Graph Builder

Graph Builder (`Graph` → "Graph Builder", `Ctrl+G`, or `set_graph_builder`) is a live declarative panel. Assign columns: `X`, `Y`, `Color`, `Wrap`, and a layer (scatter, line, smooth, box, bar, histogram). A spec is valid only when at least X and Y are assigned. Builds live spec; the linked plots and the graph builder share state.

## DOE Workbench & Desirability Profiler

The Engineering tabs (`DOE` menu):

- **Classical Factorial** — full / fractional / Plackett-Burman / CCD / Box-Behnken / optimal design generation (coded or natural units, blocks, replicates, center points, randomization seed, and (optional) diagnostics for optimal designs).
- **Response Surface** — RSM quadratic fit, canonical analysis, CCD/BB design support.
- **Optimal Design** — optimal designs (D/I criterion) with model-order selection.
- **Desirability Profiler** — response-surface desirability-style profiling over fitted quadratic models.

## Quality & Process

Nested under Analyze → "Quality & Process" (`DOE`-adjacent menu area):

- **SPC Control Chart** — xbar-r, xbar-s, i-mr, p, np, c, u charts, with optional Nelson rule (1..8) evaluation and optional SVG export.
- **Process Capability** — overall / within-subgroup / non-normal Cp, Cpk, Cpm, Pp, Ppk, PPM; non-normal models (empirical / Weibull / lognormal); optional SVG export.
- **Gage R&R** — crossed or nested ANOVA MSA; optional tolerance-based pooling diagnostics and SVG export.

## Reliability & Survival

Nested under Analyze → "Reliability & Survival":

- **Kaplan-Meier** — KM + Nelson-Aalen cumulative hazard; Log-Rank / Wilcoxon-Breslow tests when a group column is present.
- **Life Test** — parametric MLE (Weibull / lognormal / exponential / all) with B10/B50 (and other) life quantiles.
- **Cox PH / ALT** — Cox proportional hazards regression (Breslow or Efron ties) and accelerated life testing (Arrhenius with temperature in Kelvin, or Inverse Power Law with stress; Weibull or lognormal distribution) with condition-vs-use extrapolation.

## `.leap` crash-safe projects

Projects are `.leap` directories saved through `leap_data::project::ProjectStore` (`leap save/open` CLI verbs and the in-app save). Save order is crash-safe: Parquet bytes are written to a `tmp/` area, fsynced, and only then committed — a simulated crash mid-commit (`AfterObjectsBeforeCommit` / `InsideTransaction` are used by tests) leaves any previous committed state intact. Orphaned temp objects are cleaned on open. Open re-validates and re-reads the project; save records the dataset snapshot, column metadata, selections and analyses.

## Scripted UI verification / screenshots / promo video recording

The desktop executable supports a deterministic automation harness (`crates/leap-app/src/harness.rs`):

- `--script <JSON>` runs a **scenario JSON** — a `name` plus an ordered `steps` array of typed actions (see below).
- `--record-frames <DIR>` captures one lossless PNG per frame to `DIR` (every Nth frame with `--record-every`).
- `scripts/record_demo.sh [scenario.json] [output.mp4] [fps] [WxH]` builds `leap-desktop`, runs the scenario with `--record-frames` into a temp directory, then encodes `frame_%06d.png` to H.264 MP4 with `ffmpeg` (default fps 15, default `1440x900`). The repo ships `scripts/scenarios/promo_tour.json` (default of the script) and verify scenarios (e.g. `verify_ui.json`, `verify_g5_and_themes.json`).

Supported step actions (`"action": "..."`, snake_case):

- `load_demo`, `open_file { path }`, `wait_frames { count }`
- `switch_profile { profile: "classic"|"modern" }`, `set_theme { theme: "system"|"light"|"dark"|"high_contrast" }`, `toggle_high_contrast`
- `select_rows { rows: [u64, ...] }`, `clear_selection`, `exclude_selected`, `clear_exclusions`
- `fit_ols { x, y }`
- `open_launch_dialog { platform }`, `run_launch { platform, y?, x?, by? }` — platform: `distribution | fit_y_by_x | fit_model | multivariate | contingency | graph_builder`
- `close_dialogs`
- `open_engineering_tab { tab: "doe"|"quality"|"reliability"|"none" }`
- `set_graph_builder { open, x?, y?, color?, layer? }` — layer: `scatter|line|smooth|box|bar|histogram`
- `add_formula { name, formula }`, `edit_cell { row, column, value }`, `undo`, `redo`
- `assert_stable { frames }` — verify `pixels_per_point`, `zoom_factor` and screen rect do not drift over N frames
- `screenshot { path }` — lossless PNG of the live framebuffer
- `dump_state { path }` — structured live-state JSON (frame count, ppp, zoom, screen size, profile, theme, ready, dataset/version/rows/columns, selected/excluded counts, report nodes, launch/graph-builder/stale flags, OLS-fit flag, last error)
- `quit`

On failure (e.g. stability drift, bad scenario action) the harness prints `[leap-harness] FAIL: ...`, exits with code 1, and closes the window. `scripts/verify_ui.json` exercises stability + screenshots + state dump end-to-end.
