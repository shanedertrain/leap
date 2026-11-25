# ADR-0006: UI Workspace Profiles & Clean-Room UX Contract

- **Status:** Approved (2026-11-25, owner) — Product: **LEAP (Linked Exploratory Analysis & Plotting)**, License: **GPL-3.0-or-later**
- **Scope:** `crates/leap-core`, `crates/leap-plot`, `crates/leap-app` (G4 Alpha onward)
- **Related:** `ADR-0001`, `ADR-0003`, `DESKTOP_UI.md`, `MASTER_PLAN.md`

## Context

Many target users of **LEAP** are engineers and scientists migrating from commercial interactive statistical workbenches (such as JMP). Those users rely on specific high-productivity interaction patterns:
1. A table-first 3-pane sidebar showing table notes, typed columns (continuous / ordinal / nominal), and live row-state counts (total / selected / excluded / hidden).
2. Role-based analysis launch dialogs (`Y, Response`, `X, Factor`, `By`, `Weight`, `Freq`) rather than command-only or rigid wizard forms.
3. Collapsible report trees where each analytical section exposes a contextual action menu (e.g., toggle CI/PI bands, save residuals, export SVG/JSON).
4. Drag-to-zone exploratory charting (Graph Builder) with live linked brushing across views.

At the same time, LEAP is a free, open-source (`GPL-3.0-or-later`) clean-room Rust application. We must provide instant ergonomic familiarity without copying any third-party trademarks, icons, copyrighted copy, or proprietary scripting syntax.

## Decision

1. **Dual Workspace Profiles (`WorkspaceProfile`):**
   - `ClassicWorkbench` — table-first 3-pane left sidebar (Table / Columns / Rows), top menu taxonomy (`File`, `Tables`, `Analyze`, `Graph`, `View`), role-based launch dialogs, and collapsible report outline trees.
   - `ModernDocked` — tabbed multi-panel docked layout (the G3 baseline) with the same underlying widgets and keyboard shortcuts.
   - Users can switch profiles live in Settings; the active profile is persisted in user preferences and never alters analytical results.
2. **Explicit Row States (Non-Coupled):**
   - Every row carries independent flags: `selected`, `excluded`, `hidden`, `labeled`, plus optional `color` and `marker`.
   - Selecting rows in a table or plot **never** implicitly excludes them from analyses (preserving G3's invariant).
3. **Role-Based Launch Dialog (`AnalysisLaunchDialog`):**
   - Shared widget mapping columns to typed roles (`Y`, `X`, `By`, `Weight`, `Freq`) across Distribution, Fit Y by X, Fit Model (OLS/GLM), Multivariate/PCA, Contingency, and future G5 DOE/Quality/Reliability platforms.
4. **Collapsible Report Tree with Clean-Room Action Menus:**
   - Every report section renders as a collapsible outline node with a clean-room per-section **Action Menu** button (original chevron/menu glyph — never a copied proprietary red-triangle icon).
5. **Declarative Graph Builder:**
   - `leap-plot::builder` defines a backend-neutral `GraphSpec` (`x`, `y`, `color`, `size`, `wrap`, `overlay`, layers) rendered interactively in `leap-app` and exported deterministically to SVG via Plotters.
6. **Clean-Room & Trademark Guardrail:**
   - No third-party product names, trademarks, copied bitmap/SVG assets, or proprietary scripting syntax (e.g. JSL) may appear in LEAP source code, UI labels, or workspace preset names. Migration guides live only in documentation.

## Consequences

- **Positive:** Engineers switching from commercial statistical workbenches get immediate muscle-memory ergonomics while LEAP remains 100% clean-room, offline, and `GPL-3.0-or-later`.
- **Trade-off:** Maintaining two workspace presets requires keeping layout state strictly separated from analytical and data state (enforced by `leap-core` / `leap-app::workspace`).
