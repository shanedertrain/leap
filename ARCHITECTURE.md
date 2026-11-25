# Proposed system architecture

**Status:** baseline for research, freeze via ADRs after G2. Use a modular Cargo workspace; avoid premature micro-crates if boundaries can be enforced inside a crate. No mandatory network process.

```text
apps/desktop, apps/cli, apps/mcp
  -> application services (commands, projects, jobs, selection, workflow)
      -> analysis-runtime -> analysis-api, dataset-api, numerical providers
      -> plot-planner -> plot-model, query-api, analysis-api
      -> dataset -> Arrow, storage, expression, query-api
      -> persistence -> project schema, immutable data objects
ui components -> application API, plot-model (not numerical implementations)
adapters -> stable interfaces (DataFusion/Polars, rsplot, local Python/R)
```

## Workspace layout

```text
apps/{desktop,cli,mcp}/
crates/{app,dataset,query-api,expression,selection,project,workflow,scheduler}/
crates/{analysis-api,analysis-runtime,plot-model,plot-planner,plot-renderer}/
crates/{ui-grid,ui-workspace,ui-analysis,import-export}/
analyses/{descriptive,inference,regression,anova,doe,quality,reliability,dsp}/
adapters/{datafusion,polars,rsplot,densa,python,r}/
schemas/  validation/  benchmarks/  packaging/  docs/
```

Only create crates as needed. The canonical data model, result schema and project formats belong to us, not third-party libraries. UI-specific types stay in UI adapters. `analysis-api` and `dataset` must not depend on desktop crates, GUI runtimes, GPU frameworks or fleet components. Keep dependencies acyclic. Enforce layers via Cargo metadata and a machine-readable policy in CI; use the existing architecture-linter workflow if compatible, but do not require it for public builds. Restrict unsafe Rust to narrowly reviewed adapters, document invariants, and deny unsafe in ordinary first-party crates where practical.

## Execution model

- UI thread renders and dispatches commands only. Heavy imports, queries, models, selection evaluation and exports execute as cancellable jobs. Schedulers track queued/running/cancelled/failed/completed status and immutable input versions.
- Commands validate inputs, commit durable mutations transactionally, then publish typed events. UI previews and newest-frame visual snapshots may be coalesced; persistent edits, model results and job events cannot be silently dropped.
- Resource manager controls thread budgets, memory reservations, spill locations and GPU allocations. Rayon for bounded CPU work, asynchronous IO/runtime where justified; coordinate BLAS/provider thread counts. Never block UI waiting for a child process.
- Headless CLI and GUI execute the same application commands. No loopback HTTP requirement; in-process core plus local subprocess adapters. Optional MCP via stdio with explicit trust. A server deployment is not a product milestone.

## Versioned contracts

Stable identifiers and semantic versioning for dataset schema, analysis IDs, parameters, result documents, plot specs, project format, model artifact format and extension protocol. Use typed Rust structures and serialized JSON schemas at external boundaries; Arrow IPC for bulk data. No opaque Python pickle or native Rust ABI as portable artifacts. Validate sizes and versions. Migration operates on a copy and preserves previous readable data. Keep separate provider implementation versions and numerical conventions; do not silently substitute another method after upgrades.

## Architecture enforcement

Tests exercise the core with no GUI linked; CLI runs offline; adapters can be replaced without changing stable contracts. CI checks dependency cycles, prohibited edges, pinned lockfiles, platform feature flags and default network-free runtime. Use Rust formatting/linting, property tests and reproducible build commands. See ADR register and AGENT_INSTRUCTIONS.
