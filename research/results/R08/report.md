# R08 — User experience research (G1)

Question: What are the representative engineer workflows, interaction patterns, keyboard/accessibility requirements, terminology and acceptance criteria for the G3 vertical slice and later gates, and which UX decisions need to be locked before G2/G3?

Scope (non-goals): no GUI implementation, no code prototype, no benchmark numbers. Only research/results/R08/ is modified. No claim that any of this is prototype_tested — no prototype exists in this mission; journeys are derived from project documents and are labeled `documented`.

## Candidate versions / links / licenses

- Documentary references (in-repo, `documented`): PROJECT_VISION.md, DESKTOP_UI.md, MASTER_PLAN.md (G3 vertical slice), VISUALIZATION_ENGINE.md, FEATURE_PARITY.md, templates/IMPLEMENTATION_TASK.md.
- External tools to consult for interaction-pattern evidence (blocked/deferred, no network): JMP/JMP Pro docs, Minitab, Origin, JASP/jamovi (dev.jamovi.org), Excel keyboard behavior, Orange, RStudio, egui/GPUI/rsplot docs. Do **not** invent URLs or version numbers; fetching requires network access that this sandbox does not have. Exact next step: in a network-enabled environment, pin each tool's current docs/version with retrieval date into the R08 follow-up, and mark those claims `source_inspected` or `independently_verified` before the G3 freeze.

## Source files and dependency graph

Primary sources read: PROJECT_VISION.md, DESKTOP_UI.md, MASTER_PLAN.md, VISUALIZATION_ENGINE.md, AGENT_INSTRUCTIONS.md, research/WORKSTREAMS.md, research/SOURCES.md, FEATURE_PARITY.md, templates/MISSION.md.

Dependency graph (textual): G1 R08 -> R04/R06 (prototypes consume these journeys) -> R11 (synthesis) -> G2 ADRs -> G3 vertical slice -> G4 accessibility checks.

## Commands and environments

No commands executed that produce quantitative output (no prototypes). Verification = file existence check and JSON parse. Environment: local worktree, offline, no network.

## Results

### Representative engineer workflows (documented from G3/G4)
- Journey J1 Importers/beginner: import CSV/Parquet -> previews encoding/delimiters/locale/types/missing codes/row count -> assign units/modeling type -> early exploration. No implicit destructive coercion; preview must disclose loaded subset vs total when out-of-core.
- J2 Explore: sort/filter/edit a cell, undo/redo, linked scatter + histogram, exact selection distinct from exclusion/hiding.
- J3 Select without implicit exclusion: brush/lasso/point selection by stable record IDs; additive/subtractive selection; sort/filter/compaction must never silently remap selections; exclusion is a separate explicit action.
- J4 Fit OLS: explicit fit on selected subset; show coefficients, uncertainty, residual diagnostics; method options/defaults explicit; result status, sample size, confidence level, warnings, provenance shown.
- J5 Profiler: simple prediction profiler on the fitted model; display inputs over range, predicted means + uncertainty; no statistical calculations from decimated display geometry.
- J6 Stale-result detection: change source data -> linked results marked stale, provenance shows dataset version; reactive recalculation is explicit, never silent.
- J7 Save/reopen: save project (immutable snapshot, atomic), crash during save recovers valid old or new version; reopen restores project, selection, analysis state.
- J8 CLI parity: same analysis via headless CLI with equivalent structured results (same IDs, same options, same output schema) as the desktop path.
- J9 Export: figure export (SVG/PDF/PNG high-DPI) and structured results export; same plot spec drives screen and export; accessible labels and data/table export.

Raw artifacts: acceptance_journeys.json (machine-readable), this report.

### Interaction pattern tradeoffs (documented)
- JMP-style linked exploration: high density, power-user fit; risk of clutter, requires strong selection model.
- Minitab-style guided method selection: novice-friendly; less expressive for advanced workflows.
- Excel-style keyboard behavior: familiar but grid-centric; needs explicit selection/exclusion semantics.
- JASP/jamovi reactive analysis: reactive but must be explicit/opt-in per DESKTOP_UI.md ("reactive recalculation is explicit").
- Orange workflows: typed node composition; overkill for G3 but informs later P1.
- RStudio: reproduce/script workflow; informs CLI parity and provenance.
Recommendation: desktop-first hybrid — guided method selection + linked exploration + Excel-like keyboard grid, with explicit recalculation. Do not clone JMP visuals or trademarks.

### Keyboard / accessibility requirements (documented, DESKTOP_UI.md + G3)
- Keyboard-first navigation for menu/command palette, grid (including frozen columns, sort/filter), and results.
- No task may require color alone or pointer-only operation.
- Screen-reader labels on all controls, plots, results tables; contrast-checked themes.
- Undo/redo, clipboard TSV, native dialogs, multi-monitor/DPI scaling, visible selection counts, row states.
- Every plot needs keyboard-equivalent selection (brush/lasso/point) and accessible labels/data export.
- TSV copy with full precision option; localized numbers/dates without mutating stored values.

### Terminology consistency
- Use one vocabulary: dataset, record (row), column, variable, selection, exclusion, scope, fit, result, stale, provenance, recalculation. Define synonyms and forbid mixing (e.g., "row" vs "record", "excluded" vs "hidden" vs "filtered").
- "Selection" vs "scope": selection is a transient record set for exploration/analysis; scope is the analytical inclusion set; exclusion is an explicit flag; hiding/filtering is a view concern. Never conflate.
- Stale-result wording: "Stale — data changed since fit" (not "out of date").

### G3/G4 UX acceptance criteria (documented)
- G3: clean offline OS, import CSV + Parquet, assign units/modeling type, sort/filter/edit a cell, undo/redo, linked scatter+histogram, select without implicit exclusion, explicit OLS on subset, coefficients/uncertainty/residual diagnostics/prediction profiler, stale indication, save/reopen, CLI parity, figure+results export, immutable snapshots/row identity after sort/compaction, crash-recovery during save.
- G4: accessibility checks pass (keyboard-only walkthrough, screen-reader smoke test, color-contrast, no color-only signals); representative engineer feedback loop recorded; no critical correctness/data-loss/security issues.

## Alternatives and tradeoffs
- Guided vs free-form: guided (Minitab/JASP) vs dense (JMP). Choose guided with power-user escape hatch.
- Reactive vs explicit recalculation: choose explicit (matches DESKTOP_UI.md) at G3; reactive kan later opt-in.
- Native toolkit (egui/GPUI) vs webview: documented decision deferred to R04/R11; UX requirements identical regardless.

## Failures and uncertainty
- This mission cannot verify real-user feedback (needs human evaluations) — blocked/deferred; G3/G4 should require recorded usability feedback from representative engineers before freezing interaction contracts.
- No interaction-pattern claim is `prototype_tested`; all are `documented` from project docs.
- External tool comparisons (JMP/Minitab/JASP/Excel behaviors) are blocked by no network; treat as `documented` from project docs only.

## Risk / maintenance
- Journey drift between desktop and CLI: mitigate with shared contracts and CLI parity acceptance tests.
- Terminology leakage in UI strings: mitigate with a terminology table owned by the design system.
- Accessibility regressions: mitigate with automated keyboard-only walkthrough in CI.

## Recommended decision & proposed ADR
- Adopt the journey set above as the G3 acceptance contract (R08 proposes; R11 consolidates into ADR).
- ADR-worthy: "Explicit selection/exclusion/scope semantics" and "Explicit recalculation / stale-result policy" before G2.
- Do not freeze interaction contracts at G1; G4 still requires usability feedback.

## Follow-up tasks
- R04: consume these journeys in prototypes (same dataset/backend/equivalent flows).
- R06: consume plot selection/exclusion semantics and plot keyboard equivalents.
- G4: usability feedback from representative engineers; accessibility audit; record failures/fixes.
- Blocked/deferred: external tool comparison pending network access or owner-provided source.
