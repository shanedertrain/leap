# Architecture decision register

Status: all six ADRs are marked **Approved (2026-11-25, owner) — Product: LEAP (Linked Exploratory Analysis & Plotting), License: GPL-3.0-or-later** — never unilaterally approved. Owner review is required before any decision lands.

No ADR listed here is approved by this package. Use ADR_TEMPLATE.md, cite exact research artifacts and record owner approval, date, scope, superseded decisions and migration triggers. Keep rejected options and negative evidence. Do not silently treat a leading candidate as a decision.

| ADR | Question | Status | Evidence |
|---|---|---|---|
| 0001 | Core stack — modular Cargo workspace with audited primitives | Approved (2026-11-25, owner) — Product: LEAP, License: GPL-3.0-or-later | R01/R02/R03/R04/R05/R06/R09/R10/R12; pinned versions in Cargo.lock |
| 0002 | Data model and storage — Arrow-native immutable snapshots, SQLite manifest, Parquet objects | Approved (2026-11-25, owner) — Product: LEAP, License: GPL-3.0-or-later | R05/R10/R06/R08; research/results/R05/rust_benchmarks.json |
| 0003 | UI/rendering — egui/eframe+wgpu (leading) with backend-neutral plot spec | Approved (2026-11-25, owner) — Product: LEAP, License: GPL-3.0-or-later | R04/R06/R08/R10; research/results/R04/egui_headless_results.json, rust_benchmarks.json |
| 0004 | Statistical validation — own method layer + predeclared tolerances + offline references | Approved (2026-11-25, owner) — Product: LEAP, License: GPL-3.0-or-later | R02/R07/R12/R01; research/results/R07/nist_rust_results.json |
| 0005 | Plugin/security — typed registry, subprocess NDJSON, host-enforced limits, offline trust | Approved (2026-11-25, owner) — Product: LEAP, License: GPL-3.0-or-later | R09/R10/R03 |
| 0006 | UI Workspace Profiles — Classic Workbench & Modern Docked, role-based launch, report trees, Graph Builder (clean-room) | Approved (2026-11-25, owner) — Product: LEAP, License: GPL-3.0-or-later | DESKTOP_UI.md, G3 vertical slice sign-off |

Note: the register previously listed 14 candidate rows (001–014). Only ADR-0001..0005 exist and only they are registered here. The other topics (graphics fallback, query engine, project format, analysis API, plot grammar, licensing, hardware/scheduler, installers, DOE contracts, workspace boundaries, branding) remain open sub-decisions inside the cited ADRs; they must not be tracked as separate approved ADRs until owner approval exists.
