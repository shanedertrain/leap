# Architecture decision register

No ADR listed here is approved by this package. Use ADR_TEMPLATE.md, cite exact research artifacts and record owner approval, date, scope, superseded decisions and migration triggers. Keep rejected options and negative evidence. Do not silently treat a leading candidate as a decision.

| ADR | Question | Status | Evidence |
|---|---|---|---|
| 0001 | Core stack — modular Cargo workspace with audited primitives | Proposed — awaiting owner G2 approval | R01/R02/R03/R04/R05/R06/R09/R10/R12 |
| 0002 | Data model and storage — Arrow-native immutable snapshots, SQLite manifest, Parquet objects | Proposed — awaiting owner G2 approval | R05/R10/R06/R08 |
| 0003 | UI/rendering — egui/eframe+wgpu (leading) with backend-neutral plot spec | Proposed — awaiting owner G2 approval | R04/R06/R08/R10 |
| 0004 | Statistical validation — own method layer + predeclared tolerances + offline references | Proposed — awaiting owner G2 approval | R02/R07/R12/R01 |
| 0005 | Plugin/security — typed registry, subprocess NDJSON, host-enforced limits, offline trust | Proposed — awaiting owner G2 approval | R09/R10/R03 |

Note: the register previously listed 14 candidate rows (001–014). Only ADR-0001..0005 exist and only they are registered here. The other topics (graphics fallback, query engine, project format, analysis API, plot grammar, licensing, hardware/scheduler, installers, DOE contracts, workspace boundaries, branding) remain open sub-decisions inside the cited ADRs; they must not be tracked as separate approved ADRs until owner approval exists.
