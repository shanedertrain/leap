# Roadmap and sequencing

Dates and durations are intentionally not committed before measured fleet throughput and review effort. Priorities indicate desired sequencing, not promises. A release can ship a documented subset of priority features; registry status and acceptance define actual scope.

| Milestone | Main outputs | Depends on | Exit |
|---|---|---|---|
| M0 Research | R01–R12, candidate prototypes, source audit, evidence | Charter | G1 |
| M1 Architecture | Approved ADRs, canonical schemas, Cargo layering, CI, validation harness | M0 | G2 |
| M2 Vertical slice | CSV/Parquet, edit/sort/filter, linked plots, OLS, profiler, persistence, CLI, offline package | M1 | G3 |
| M3 Core alpha | Data transforms/formulas, distributions/inference, ANOVA, graph builder, workflows/reports | M2 | G4 |
| M4 DOE | Classical designs, design evaluation, feasible optimal subset, model and profiler | M3 | DOE workflow acceptance |
| M5 Quality | SPC phase I/II, capability, crossed Gage R&R, exports | M3 | Quality workflow acceptance |
| M6 Reliability | KM, censored Weibull, probability plots and uncertainty | M3 | Reliability workflow acceptance |
| M7 Engineering beta | Integrate M4–M6, representative users and cross-platform packaging | M4–M6 | G5 |
| M8 Stable | Security/recovery/validation, docs, releases and source notices | M7 | G6 |
| M9 Expansion | Advanced DOE, mixed models, ML, multivariate, DSP, time series, plugins/AI, consumer research | Stable contracts | G7 per feature |

M4–M6 can run in parallel once shared model/plot/dataset contracts are validated. Prioritize end-to-end workflows; do not release isolated algorithms without coherent UX. Packaging/security/validation run throughout, not only M8. For each milestone derive tasks from feature IDs, dependency DAG and acceptance scenarios. Estimate task size after prototype results; track first-pass validation, rework, independent review queue, performance and scope drift rather than lines of code. Release notes specify exactly supported variants, platforms and limitations.

## Post-1.0.0 Delivered Capabilities (2026-11-26)

Tracked in [POST_1_0_BACKLOG.md](POST_1_0_BACKLOG.md):

1. **Live-Application Control MCP (`leap mcp` / Local IPC):** opt-in local mode-`0600` Unix-socket / Windows mailbox IPC (`leap-desktop --enable-control-ipc` / `--control-socket`) + stdio MCP bridge (`leap mcp`) exposing 16 live-control tools (zero network ports, zero HTTP crates).
2. **Resizable Child Windows & Fullscreen Focus for All Graphs / Charts:** smooth resizing with responsive plot scaling plus one-click and hotkey (`F11` / `Ctrl+Shift+F`, `Esc` to restore) fullscreen focus across every floating report, individual chart, Graph Builder, and engineering workbench.
3. **Universal Plot Image Export (SVG & PNG):** deterministic vector SVG and pure-Rust high-DPI (`1x`–`4x`) PNG export for every plot across core reports, Interactive Graph Builder, engineering workbenches, Modern Docked views, CLI (`leap graph-image`), and live MCP.
