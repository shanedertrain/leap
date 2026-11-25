# Desktop UX and user workflows

Native project workspace: menu/command palette, project tree, dockable data and analysis views, variable assignment/analysis options, results, jobs and status. Study JMP linked exploration, Minitab guided method selection, Origin scientific figures, JASP/jamovi reactive analyses, Excel keyboard behavior, Orange workflows and RStudio reproducibility. Do not clone trademarks or proprietary visuals. Design system: accessible typography, spacing, themes, consistent terminology and status indicators. Keyboard-first navigation, selection, undo/redo, clipboard TSV, text editing, native dialogs, multi-monitor/DPI, screen readers and contrast. No task should require color alone or pointer-only operations. Localize numbers/dates without changing stored values.

Data grid: virtual rows AND columns, headers and typed metadata, visible-cell fetch, frozen columns, multi-cell paste with atomic validation, edit/undo, sort/filter, column rename, row states, selection counts, missing/error display. Out-of-core data must disclose loaded subset vs total; never claim an analysis of full data if only preview loaded. Import wizard previews encoding, delimiters, locale, timezones, parse errors, types, missing codes and row count. No destructive implicit coercion.

Analysis UI generated from typed descriptors where practical; custom panels for DOE/profiler. Guided method suggestions use deterministic rules and show reasoning/assumptions, not unsupported recommendations. Show result status, sample size, confidence level, warnings, method options, stale state and provenance; tables copy/export with full precision option. Jobs show progress when measurable, cancellation, resource-limit errors and recovery. Keep exploratory selection distinct from analytical scope. Default results are reproducible and stable; reactive recalculation is explicit.

## Acceptance journeys

| User | Scenario | Evidence |
|---|---|---|
| Beginner | Import measurements, guided distribution/t-test, export report | No code; warning and method explanation |
| R&D | Specify factors/constraints, design, enter response, fit, optimize, confirmation run | Design evaluation and feasible optimizer |
| Manufacturing | Subgroup data, control charts, capability, compare baseline | Correct limits and phase distinction |
| Measurement | Operator/part/replicate Gage R&R | Correct crossed/nested design and variance conventions |
| Reliability | Failures and censored units, Weibull/survival | Censoring-aware fit and uncertainty |
| Firmware | Multichannel data, time alignment, PSD and anomaly inspection | Preserve timing and units |
| Advanced | Save workflow and rerun via CLI | Equivalent structured results |

G3 tests full import/edit/select/OLS/profile/save/reopen/CLI journey on clean offline OS. R04 prototypes must use same dataset/backend and equivalent UI flows, including clipboard, undo, accessibility, scaling and fallback. Obtain feedback from representative engineers before freezing interaction contracts; record usability failures and fixes rather than selecting purely by FPS.
