# Migrating Workflows

LEAP is an **independent, clean-room project**. It is built from scratch in Rust under GPL-3.0-or-later. It does **not** execute the scripting languages of commercial desktop packages, does **not** read or write proprietary binary data files, and is not pixel-for-pixel a clone of any other product. The goal is **equivalent documented analytical capability** with clean, explicit conventions — not binary, scripting-language or visual compatibility.

The guiding rule: match **concepts**, not file formats or menu labels, and never compare numbers assuming identical defaults.

## 1. Data import (the one hard prerequisite)

Proprietary binary data files cannot be opened directly. Export your data to **CSV** or **Parquet** first, then import:

- Desktop: *File → Import CSV / Import Parquet*
- CLI: `leap inspect <file.csv|file.parquet>` prints a JSON summary; typed columns (Continuous / Ordinal / Nominal) and units are inferred or assigned by LEAP, not carried from the source file.

Do not expect row-state flags, launch history or report trees to survive a round-trip — they are LEAP-native and must be rebuilt in LEAP.

## 2. Workflow mapping

| Concept | LEAP equivalent | Notes |
|---|---|---|
| Data-table sidebar (columns, roles, row states) | 3-pane Table / Columns / Rows sidebar | Columns show modeling-type glyphs ([C]/[O]/[N]) and units; clicking cycles type. Rows show live Total / Selected / Excluded / Hidden / Labeled counts plus actions (Clear/Invert selection, Exclude selected, Clear exclusions). Selection and exclusion are **never coupled** — a row can never be both selected and excluded. |
| Classic layout | `WorkspaceProfile::ClassicWorkbench` (top menu bar + table-first sidebar) | Toggleable from the top menu; the alternative `ModernDocked` tabbed layout is also available. No third-party trademarks, icons or assets are used. |
| Role-based launch dialogs | Role-based analysis launch dialogs | Each platform exposes a typed drop-zone (`Y, Response`, `X, Factor`, `By`, `Weight`, `Freq`). Clicking a column assigns it to the active role zone; clicking a chip removes it. `Run` is only enabled when required roles are satisfied. Platforms: Distribution, Fit Y by X, Fit Model, Multivariate, Contingency, Graph Builder plus DOE, SPC, Capability, Gage R&R and Reliability/Survival. |
| Collapsible report trees | Collapsible report tree | A root with one section node per line; actions are recorded through a sink (toggle CI/PI, save residuals, export SVG/JSON). Generated from the launch outcome, not copied from any other product. |
| Graph builder | Graph Builder panel | X / Y / Color / Wrap layers, layer palette (scatter, line, smooth, box, bar, histogram), validated spec, SVG export. On-screen and publication export share the same plot spec. |
| Design of experiments | DOE Workbench tab | Full/fractional factorial (2^k, 2^(k-p)), Plackett-Burman, central composite (CCD), Box-Behnken, deflated optimal designs, RSM quadratic fits, Derringer-Suich desirability optimization. Verified against closed-form analytics. |
| SPC charts | Quality & Process tab — SPC | x̄-R, x̄-S, I-MR, p/np, c/u charts plus Nelson rule checks. Panel values are cross-checked against the analysis engine. |
| Capability | Quality & Process tab — Capability | Cp/Cpk/Pp/Ppk/Cpm, PPM, within-subgroup and non-normal variants, spec limits. Cross-checked. |
| Gage R&R | Quality & Process tab — Gage R&R | Crossed Part × Operator × Replicate (balanced ANOVA) and nested Parts-within-Operators. AIAG MSA-style variance components. Balanced designs only. |
| Reliability | Reliability & Survival tab | Kaplan-Meier + log-rank test, MLE fits (Weibull, lognormal, exponential) with right/interval censoring, Cox PH hazard ratios, Arrhenius Ea. Cross-checked. |

## 3. What does NOT carry over

- **Scripting languages** — not interpretable, not translatable. Reimplement analyses in LEAP's typed UI or CLI.
- **Proprietary binary data files** — not readable. Convert to CSV/Parquet first.
- **Legacy defaults** — LEAP follows documented textbook/NIST/AIAG conventions, which may differ from legacy option defaults; always inspect the method options and assumptions before comparing numeric output.
- **Report layouts, launch history and saved project state** — LEAP has its own project format (SQLite + immutable objects, `.leap` directories), not a legacy proprietary format.

## 4. Migration checklist

1. Export data to CSV or Parquet (or another vendor's tabular export).
2. Import into LEAP; assign modeling types ([C]/[O]/[N]) and units.
3. Re-run the analysis through the equivalent LEAP workflow (role-based launch dialog, DOE Workbench, Quality & Process, Reliability & Survival) or via the CLI (`leap fit-ols`, `leap doe`, `leap spc`, `leap capability`, `leap gage-rr`, `leap survival`, `leap lifetest`, `leap cox`, `leap alt`).
4. Compare against known legacy/textbook values using documented tolerances — never by assuming identical defaults.
5. Save as a LEAP project; the file format is LEAP-native.

See [Support Matrix & Limitations](../reference/support-matrix.md) for verified platforms and methods.
