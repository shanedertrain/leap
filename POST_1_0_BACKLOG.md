# Post-1.0.0 Agent Backlog

Planned workstreams captured after the `v1.0.0` public release for future agent
sessions. Every task below must preserve LEAP's core guarantees: **100% offline**
execution (`--offline --locked`, zero network/telemetry crates), **GPL-3.0-or-later**
license compatibility (`python3 scripts/audit_licenses.py --check`), **ADR-0006
clean-room** naming (zero third-party product names), and **HiDPI stability**
(`zoom_factor` only; never call `set_pixels_per_point`).

---

## 1. Live-Application Control MCP (`leap-mcp` / Local IPC)

**Goal:** Enable an AI coding/analysis agent to inspect and drive a *running*
`leap-desktop` instance directly over MCP (load datasets, open/save `.leapw`
workspaces, select/exclude/hide/label rows, launch & configure statistical
reports and Graph Builder, switch profiles/themes, query live numerical results
and UI state, capture screenshots, and export plots).

### Design & Security Contract (per `AI_INTEGRATION.md`)
- **Zero TCP listening ports / zero HTTP crates in `leap-desktop`:**
  - Opt-in local IPC transport only: Unix domain socket (`$XDG_RUNTIME_DIR/leap-<pid>.sock`,
    mode `0600`) on Linux/macOS and named pipe on Windows, enabled only when
    launched with an explicit flag (e.g., `--control-socket <PATH>` or
    `--enable-control-ipc`).
  - Provide a local stdio MCP server (`leap mcp --socket <PATH>` or a small
    `leap-mcp` binary) that speaks JSON-RPC MCP over stdio to the agent and
    forwards typed commands to the running `leap-desktop` process over the local
    socket.
  - Keep `crates/leap-app/tests/g6_release_audit.rs` (`g6_no_prohibited_network_or_telemetry_crates`)
    passing with zero HTTP/network dependencies.
- **Single deterministic command path:**
  - Reuse `LeapApp` methods, `HarnessStep` actions, and `LiveStateSnapshot` so
    GUI, CLI, automation scenarios, and MCP share identical validation, row
    eligibility, and numerical code paths.
  - Core MCP tools to expose:
    - `leap_status` / `leap_inspect_state` (live schema, row/state counts, open windows, active workspace)
    - `leap_open_dataset` / `leap_open_workspace` / `leap_save_workspace` / `leap_load_demo`
    - `leap_row_states` (select, clear, invert, exclude, hide, label, clear all)
    - `leap_launch_analysis` / `leap_list_reports` / `leap_get_report_results` / `leap_report_action`
    - `leap_configure_graph_builder` / `leap_open_engineering_tab`
    - `leap_set_view` (profile, theme, tile/cascade, focus/fullscreen window)
    - `leap_export_plot` (SVG/PNG) & `leap_screenshot`
- **Prompt-injection & safety guardrails:**
  - Treat dataset cell strings, column names, and table notes as untrusted data.
  - Require explicit opt-in/confirmation flags for destructive file overwrites or
    plugin execution; clean up the socket on exit.

### Key Files
- `crates/leap-app/src/ipc.rs` (new local IPC server + non-blocking frame-loop command drain)
- `crates/leap-app/src/main.rs` (`--enable-control-ipc` / `--control-socket`)
- `crates/leap-cli/src/main.rs` (or new `crates/leap-mcp/` crate for stdio MCP bridge)
- `crates/leap-app/tests/` (end-to-end live IPC + stdio MCP round-trip tests)

### Acceptance Criteria
- End-to-end test spawns `leap-desktop` with `--control-socket`, connects via
  stdio MCP, executes a full analysis + brushing + workspace save + export
  sequence, asserts exact numerical parity with `leap` CLI, and verifies clean
  socket removal on exit.
- `bash scripts/check.sh` and `python3 scripts/audit_licenses.py --check` pass
  with 0 warnings and 0 new network crates.

---

## 2. Resizable Child Windows & Fullscreen Focus for All Graphs / Charts

**Goal:** Every floating analysis report (`ReportWindow`), Interactive Graph
Builder (`InteractiveGraphBuilder`), and engineering workbench window (`DOE`,
`Quality`, `Reliability`, `Time Series & DSP`, `Bayesian & Mixed Models`)
should resize smoothly with responsive plot areas, plus support **fullscreen
focus** for any window or individual chart.

### Scope
- **Responsive plot sizing inside child windows:**
  - Audit every `egui_plot::Plot` in `crates/leap-app/src/report.rs`,
    `plots.rs`, `doe_panel.rs`, `quality_panel.rs`, `reliability_panel.rs`,
    `timeseries_panel.rs`, and `bayes_panel.rs`.
  - Ensure all child windows have `.resizable(true)` with sensible `.min_size(...)`
    and that plots scale smoothly to available window width and height instead
    of staying pinned to rigid small heights (while keeping sensible minimums
    for multi-section scrolled reports).
  - Preserve user-resized window geometry across frames without fighting
    `tile_open_reports()` (`report_layout_dirty` remains one-shot).
- **Fullscreen focus mode (window-level & per-plot):**
  - Add a **Fullscreen / Restore** toggle button in every report window header,
    Graph Builder toolbar, engineering workbench header, and individual chart
    header (plus keyboard shortcut, e.g., `F11` or `Ctrl+Shift+F`, shown in
    parentheses everywhere and documented in the profile-aware Keyboard
    Shortcuts modal).
  - Fullscreen focus expands the active chart/window to fill the full workbench
    canvas (with a clean `Restore (Esc)` control) and restores exact prior
    window size/position on exit.
  - Optional backward-compatible `#[serde(default)]` fields in `session.rs`
    (`.leapw`) to preserve focused/maximized state if useful.

### Key Files
- `crates/leap-app/src/lib.rs`, `report.rs`, `plots.rs`, `workspace.rs`
- `crates/leap-app/src/doe_panel.rs`, `quality_panel.rs`, `reliability_panel.rs`,
  `timeseries_panel.rs`, `bayes_panel.rs`
- `crates/leap-app/tests/ui_polish.rs` + `scripts/docs/scenarios/`

### Acceptance Criteria
- Headless tests verify fullscreen toggle + `Esc` restore for floating reports,
  Graph Builder, and engineering charts, and confirm plot bounding rects grow
  when the parent window is resized or maximized.
- Visual Xwayland screenshot check confirms crisp rendering at default,
  resized, and fullscreen sizes with HiDPI `stability OK`.

---

## 3. Universal Image Export (SVG & PNG) for Any Plot / Chart

**Goal:** Provide consistent **Export SVG** and **Export PNG** actions for
*every* plot and chart across LEAP (Core Statistical Reports, Interactive Graph
Builder, and all Engineering Workbenches), accessible from each chart's header
menu, Graph Builder toolbar, CLI parity where applicable, and live MCP.

### Scope
- **Universal SVG export (`leap-plot`):**
  - Extend `crates/leap-plot/src/svg.rs` so every chart family renders
    deterministic, publication-grade vector SVG (including titles, axis labels
    with units, legends, CI/PI bands, brushed selection colors, and optional
    print-friendly Light theme override):
    - Core reports: Distribution (histogram + box plot), Fit Y by X (scatter +
      OLS + CI/PI), Fit Model (actual-vs-predicted + residual-vs-fitted),
      Multivariate (scree + PC1/PC2 score scatter), Contingency (grouped/mosaic bars).
    - Interactive Graph Builder: all 6 layers (`Scatter`, `Line`, `Smooth`,
      `Box`, `Bar`, `Histogram`), Smoother overlay, `Color` grouping, `Wrap`
      faceting, `Hidden` omission, and `Labeled` point annotations.
    - Engineering workbenches: DOE Desirability curves, Quality SPC control
      charts / Capability histogram / Gage R&R, Reliability Kaplan–Meier /
      Life Test / Cox-ALT, Time Series decomposition / ACF / Welch PSD, and
      Bayesian posterior / MCMC trace plots.
- **Universal PNG export:**
  - Export crisp, high-DPI raster PNG for any plot at selectable scale
    (`1x` / `2x` / `3x` or custom `WxH`), either via a GPL-3.0-compatible
    offline rasterizer over the SVG/scene or cropped offscreen/framebuffer
    plot-rect capture — zero external runtime binaries required, strictly
    `--offline --locked`.
- **Unified Export Plot dialog:**
  - Format selector (`SVG` / `PNG`), destination path, PNG scale/dimensions,
    and Light/Dark theme option, with non-blocking status feedback.

### Key Files
- `crates/leap-plot/src/svg.rs` (plus optional raster helper if added)
- `crates/leap-app/src/report.rs`, `plots.rs`, `lib.rs`
- `crates/leap-app/src/doe_panel.rs`, `quality_panel.rs`, `reliability_panel.rs`,
  `timeseries_panel.rs`, `bayes_panel.rs`
- `crates/leap-app/tests/` (export verification suite)

### Acceptance Criteria
- Automated tests verify valid SVG (`<svg ...>` XML with deterministic bytes)
  and valid non-empty PNG (`\x89PNG` signature + expected dimensions) export
  across all core reports, Graph Builder layers, and engineering panels.
- `python3 scripts/audit_licenses.py --check`, `bash scripts/check.sh`, and
  `uvx --with mkdocs-material mkdocs build --strict` all pass cleanly.
