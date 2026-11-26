# Post-1.0.0 Agent Backlog

All three post-`v1.0.0` workstreams below were **implemented and verified on
2026-11-26** while preserving LEAP's core guarantees: **100% offline**
execution (`--offline --locked`, zero network/telemetry crates), **GPL-3.0-or-later**
license compatibility (`python3 scripts/audit_licenses.py --check`), **ADR-0006
clean-room** naming (zero third-party product names), and **HiDPI stability**
(`zoom_factor` only; never call `set_pixels_per_point`).

---

## 1. Live-Application Control MCP (`leap mcp` / Local IPC) — **COMPLETED (2026-11-26)**

Implemented in `crates/leap-core/src/ipc.rs`, `crates/leap-app/src/ipc.rs`,
`crates/leap-app/src/main.rs` (`--enable-control-ipc` / `--control-socket`),
and `crates/leap-cli/src/mcp.rs` (`leap mcp [--socket <PATH>]`). Verified by
`crates/leap-app/tests/post_1_0_features.rs` (mode-`0600` socket, 16 tools,
exact `< 1e-10` OLS parity with `leap fit-ols`, overwrite guards, and socket
cleanup on exit) plus live Xwayland end-to-end screenshot & plot export.

---

## 2. Resizable Child Windows & Fullscreen Focus for All Graphs / Charts — **COMPLETED (2026-11-26)**

Implemented across `crates/leap-app/src/lib.rs`, `report.rs`, `plots.rs`,
`workspace.rs`, `session.rs`, `analysis.rs`, `doe_panel.rs`, `quality_panel.rs`,
`reliability_panel.rs`, `timeseries_panel.rs`, and `bayes_panel.rs`. Every
report window, Graph Builder canvas, and engineering workbench resizes with
responsive plot bounds and supports window-level and per-chart Fullscreen Focus
(`F11` / `Ctrl+Shift+F`, `Esc` to restore, optional `.leapw` persistence).
Verified by headless HiDPI tests and live Xwayland screenshot inspection.

---

## 3. Universal Image Export (SVG & PNG) for Any Plot / Chart — **COMPLETED (2026-11-26)**

Implemented in `crates/leap-plot/src/export.rs` (shared deterministic 2D scene
engine emitting vector SVG and pure-Rust anti-aliased `1x`–`4x` PNG with zero
external binaries), `crates/leap-app/src/plot_export.rs` (all core reports,
all 6 Graph Builder layers + Color + Wrap + Smoother + Labels, all engineering
workbenches, Modern Docked plots, and unified Export Plot modal), and
`leap graph-image` CLI parity. Verified across all 31 chart targets in
`crates/leap-app/tests/post_1_0_features.rs`.
