# Migrating from JMP

LEAP (Linked Exploratory Analysis & Plotting) is an **independent, clean-room
project**. It is built from scratch, in Rust, under GPL-3.0-or-later. It does
**not** execute JMP's scripting language (JSL), does **not** read or write
proprietary JMP binary `.jmp` files, does **not** reproduce JMP's UI pixel-for-
pixel, and has no affiliation with or endorsement by SAS/JMP. The goal is
equivalent documented analytical capability with clean, explicit conventions —
not binary, scripting-language or visual compatibility.

## 1. Data import (the one hard prerequisite)

JMP `.jmp` files cannot be opened directly. Export your data to **CSV** or
**Parquet** first (JMP: *Save As → CSV Format* / *Save As → Parquet*, or a
`dt` object written via the built-in export), then in LEAP:

- Desktop: *File → Import CSV / Import Parquet* (or the CLI
  `leap inspect <file>`, `leap fit-ols <file> ...`).
- CLI: `leap inspect <file.csv|file.parquet>` prints a JSON summary; typed
  columns (Continuous / Ordinal / Nominal) and units are inferred/assigned by
  LEAP, not carried from the JMP file.

Do not expect row-state flags, launch history, or report trees to survive a
round-trip — they are LEAP-native and must be rebuilt in LEAP.

## 2. Workflow mapping

| JMP concept | LEAP equivalent | Notes |
|---|---|---|
| Data Table sidebar (columns, roles, row states) | 3-pane Table / Columns / Rows sidebar (`sidebar.rs`) | Columns show modeling-type glyphs ([C]/[O]/[N]) and units; clicking cycles type. Rows show live Total / Selected / Excluded / Hidden / Labeled counts plus actions (Clear/Invert selection, Exclude selected, Clear exclusions). Selection and exclusion are **never coupled** — a row can never be both selected and excluded. |
| Classic Workbench | `WorkspaceProfile::ClassicWorkbench` (top menu bar + table-first 3-pane sidebar) | Toggleable from the top menu; the alternative `ModernDocked` (tabbed view) is also available (`workspace.rs`). No third-party trademarks, icons or assets are used. |
| Role-Based Launch Dialogs | Role-based `AnalysisLaunchDialog` (`launch.rs`, ADR-0006) | Each analysis platform gets a typed drop-zone (`Y, Response`, `X, Factor`, `By`, `Weight`, `Freq`). Clicking a column assigns it to the active role zone; clicking a chip removes it. `Run` is only enabled when the required roles are satisfied. Platforms currently wired: Distribution, Fit Y By X, Fit Model, Multivariate, Contingency, Graph Builder, DOE Designer, SPC Control Chart, Process Capability, Gage R&R, Reliability Survival (`analysis.rs`). |
| Report Trees | Collapsible report tree (`report.rs`) | A root with one section node per line; actions are recorded via a sink (toggle CI/PI, save residuals, export SVG/JSON). Generated from the launch outcome, not copied from any other product. |
| Graph Builder | `GraphBuilderPanel` (`report.rs` + `leap-plot` engine) | X / Y / Color / Wrap layers, layer palette (scatter, line, histogram, etc.), validated `GraphSpec`, SVG export. On-screen and publication export share the same plot spec (no stats from display geometry). |
| DOE | DOE Workbench tab (`doe_panel.rs`) | Full/fractional factorial (2^k, 2^(k-p)), Plackett-Burman, central composite (CCD), deflated optimal designs, RSM quadratic fits, Derringer-Suich desirability optimization. Verified against closed-form analytics (see `g5_engineering_validation.rs`). |
| SPC | Quality & Process tab — SPC (`quality_panel.rs`) | Xbar-R, Xbar-S, I-MR, P/NP, C/U charts plus Nelson rule checks. Panel values are cross-checked against `leap-stats` (see `g5_parity.rs`). |
| Capability | Quality & Process tab — Capability | Cp/Cpk/Pp/Ppk/Cpm, PPM, within-subgroup and non-normal variants, spec limits. Cross-checked in `g5_parity.rs`. |
| Gage R&R | Quality & Process tab — Gage R&R | Crossed Part × Operator × Replicate (balanced ANOVA) and nested Parts-within-Operators. AIAG MSA 4th-ed. variance components. Balanced designs only (see LIMITATIONS.md). |
| Reliability | Reliability & Survival tab (`reliability_panel.rs`) | Kaplan-Meier + log-rank test, MLE fits (Weibull, lognormal, exponential) with right/interval censoring, Cox PH hazard ratios, Arrhenius Ea. Cross-checked in `g5_parity.rs`. |

## 3. What does NOT carry over

- **JSL scripts** — not interpretable, not translatable. Reimplement analyses
  in LEAP's typed UI or CLI.
- **Proprietary `.jmp` files** — not readable. Convert to CSV/Parquet first.
- **JMP-specific conventions** — LEAP follows documented textbook/NIST/AIAG
  conventions, which may differ from JMP option defaults; always inspect the
  method options and assumptions before comparing numeric output to JMP.
- **Reporting layouts, launch history, and saved project state** — LEAP has
  its own project format (SQLite + immutable objects, `.leap` directories),
  not JMP's proprietary format.

## 4. Migration checklist

1. Export data from JMP to CSV or Parquet (and from JMP Pro's `.jmp`/`.jrp`).
2. Import into LEAP; assign modeling types ([C]/[O]/[N]) and units.
3. Re-run the analysis through the equivalent LEAP workflow (Role-Based Launch
   Dialog, DOE Workbench, Quality & Process, Reliability & Survival) or via
   the CLI (`leap fit-ols`, `leap doe`, `leap spc`, `leap capability`,
   `leap gage-rr`, `leap survival`, `leap lifetest`, `leap cox`, `leap alt`).
4. Compare against known JMP/textbook values using documented tolerances —
   never by assuming identical defaults.
5. Save as a LEAP project; the file format is LEAP-native.

See `docs/SUPPORT_MATRIX.md` for verified platforms and methods, and
`docs/LIMITATIONS.md` for unsupported items.
