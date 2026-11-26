# SVG Export & Table Scripts

Two export paths in the Graph Builder and reports: deterministic vector SVG export and **Save Script to Table**.

![Tiled reports with linked brushing](../assets/screenshots/06_tiled_reports_brushing.png)

![Graph Builder scatter with smoother](../assets/screenshots/12_graph_builder_scatter_smooth.png)

## Deterministic vector SVG export

**Export SVG** (Graph Builder toolbar, or the report action menu) renders the live `GraphSpec` through `leap-plot::builder::render_graph_svg` using deterministic defaults (`GraphExportOptions::default()`). It:

- Requires X and Y to be assigned (`"Graph Builder: assign an X column first"` / Y).
- Uses the current eligibility rules (eligible rows only, hidden rows omitted, excluded rows excluded from summary math).
- Writes a pure-vector SVG file to the chosen path (atomic via normal file write); no pixels, no rasterization.

Exported SVG honors the live layer choice (Scatter / Line / Smooth / Box / Bar / Histogram), the Color and Wrap assignments, and a legend.

The CLI offers the same path via `leap graph-svg` (file, kind, x, y, column, bins, out, `--selected`), and `leap export-svg` (file, x, y, out).

## Sidebar `TableScript`s

Each saved script is a `TableScript` (`crates/leap-app/src/sidebar.rs`) with `id`, `label`, `kind`, and an opaque `payload_json` string. The sidebar lists them under the Table pane with a **Run** button per entry; pressing **Run** emits `RunScript(<id>)`, which the app dispatches (e.g. re-opening the report or re-rendering).

Scripts are persisted in the `.leapw` workspace document under `sidebar.scripts` and are restored on open.

## Save Script to Table from reports

Report windows expose a per-section action menu (section title, chevron, action menu) that includes **Save Script to Table**. The script is derived from the report's state (`save_script_for_window`):

- Multi-row / launch-request reports — payload `{"platform": <platform>, "y": [...], "x": [...], "by": [...], "weight": ..., "freq": ...}` (platform-specific).
- Fit Y by X — payload `{"platform": "fit_y_by_x", "y": [y], "x": [x]}`.
- Distribution — `{"platform": "distribution", "y": [col]}`.
- Fit Model — `{"platform": "fit_model", "y": [y]}`.
- Multivariate — `{"platform": "multivariate", "y": [labels]}`.
- Contingency — `{"platform": "contingency", "y": [y], "x": [x]}`.
- Text-only — `{"platform": <platform>}`.

The `id` is `script-<platform>-<window_id>`; the `kind` is the platform id; the label is the report title.

## Save Script to Table from Graph Builder

The Graph Builder's **Save Script to Table** button appends a script with:

- id `script-graph-builder-<next_id>`
- label `Graph Builder (<y> vs <x>)`
- kind `graph_builder`
- payload `{"platform": "graph_builder", "x": [x], "y": [y]}`

Related pages:

- [Graph Builder](graph-builder.md)
- [Formulas & Summary](../workbench/formulas-summary.md)
- [Workspaces](../workbench/workspaces.md)
