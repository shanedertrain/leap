# R09 — Extension & automation research

**Question/scope.** How should the application expose typed extension/automation boundaries: a typed local plugin registry, a subprocess JSON-RPC/NDJSON handshake, cancellation, timeout/memory limits, an offline CLI contract, and an optional local MCP (stdio) contract? WASI feasibility is noted as non-mandatory. Out of scope: actual production implementation, desktop UI coupling, remote endpoints.

**Scope labels.** Every claim is labeled `documented` (from project files), `source_inspected` (from local files), `prototype_tested` (ran the prototype), or `independently_verified` (not done here — gate must verify). No network was available; no external URLs, crate versions or benchmark numbers are invented. Items requiring online docs/crates/source fetch are marked blocked/deferred below.

## Sources inspected (local, documented)
- `PLUGIN_ARCHITECTURE.md` (documented): P0 built-in Rust registry + declarative descriptors; P1 versioned local subprocess protocol and Python SDK, optional MCP stdio; P2 evaluate WASI/Wasmtime; no stable arbitrary dylib ABI; manifest fields (ID/version, protocol/schema versions, descriptors, capabilities, resource estimates, OS, license, provenance); handshake fails clearly; framed control messages with request ID/method/options/dataset scope/resources/cancellation; validated Arrow IPC bulk; crash cannot corrupt project; no plugin modifies dataset except via explicit validated command; subprocess is not a sandbox; OS-specific isolation only as actually supported; WASM bounded memory/fuel/time with granted WASI preopens; results treated as untrusted data; never autoexecute embedded scripts; compatibility/upgrade policy; acceptance checks (add method without GUI, CLI invocation, cancel hung worker, reject malformed/oversized result, mismatched version, unauthorized file/network attempts).
- `AI_INTEGRATION.md` (documented): all analyses work without AI; optional local tools; MCP stdio with explicit trust, no listening port; dataset text/reports untrusted prompt content; preview + explicit approval for destructive edits; least-privilege; external APIs default off; accept offline core workflows.
- `SECURITY.md` (documented): trust boundaries include plugin/subprocess and optional AI/MCP; default no network/no telemetry/no auto-executed script; untrusted project never autoruns; plugin access/hang → trust prompt, capability checks, controlled env, bounded IPC, timeout, isolation as actually supported; resource exhaustion → budgets/cancellation/oversized-message rejection; subprocesses treated as trusted unless OS sandbox verified.
- `ARCHITECTURE.md` (documented): modular Cargo workspace with apps/{desktop,cli,mcp}; application services own commands/projects/jobs; headless CLI + GUI execute same commands; no loopback HTTP; in-process core plus local subprocess adapters; optional MCP stdio with explicit trust; no mandatory network process; versioned contracts (typed Rust structures, JSON schemas at external boundaries, Arrow IPC bulk, no opaque pickles/native ABIs); stable IDs/semver; resource manager (threads/memory/spill); cancellation-first execution.
- `MASTER_PLAN.md` risk register (documented): untrusted project/code execution → R09/R10, no autorun, trust model, hostile-file tests.

## Candidate versions / links / licenses
Blocked/deferred (network unavailable): MCP spec exact version and release notes, JSON-RPC 2.0 spec confirmation, WASI/Wasmtime crate versions, Arrow IPC framing spec, Python SDK licensing. Exact next steps: fetch `https://modelcontextprotocol.io/` docs and the JSON-RPC 2.0 spec (and pin versions/commits) when network is available; verify Arrow IPC framing from upstream docs before G2. No external links are invented here.

## Source files and dependency graph (prototype)
```text
research/results/R09/ipc_contract.json   (typed contract, machine-readable)
research/results/R09/host.py             (offline host: subprocess spawn, handshake, timeout/cancel, size/validation)
research/results/R09/plugin_worker.py    (offline worker:NDJSON handshake, ping, describe, run, cancel; crash modes)
research/results/R09/test_ipc.py         (unittest: handshake, mismatch, roundtrip, timeout, cancel, crash, oversized)
```
Dependency graph: tests → host → plugin_worker (subprocess, stdin/stdout only). No third-party packages; stdlib only (`subprocess`, `signal`, `threading`, `json`). Host kills via process-group (`start_new_session` + `killpg`) — crash-isolation/cancellation semantics are documented by POSIX process groups and are prototype_tested here.

## Commands and environments
- Environment: sandbox, Python 3.14.8, no network, CPU-only.
- Command: `python3 -m unittest research/results/R09/test_ipc.py -v`
- Raw result: `Ran 9 tests in 0.954s / OK` (9 tests, 0 failures). All claim-bearing tests are `prototype_tested`.

## Results (raw)
| Test | Claim | Label |
|---|---|---|
| handshake_success | compatible protocol handshake returns manifest + capabilities | prototype_tested |
| handshake_protocol_mismatch | major-version mismatch fails closed with `protocol_mismatch` | prototype_tested |
| ping_roundtrip / describe_registry / run_echo | typed methods roundtrip over NDJSON | prototype_tested |
| timeout_kills_hung_worker | hung worker is killed after deadline | prototype_tested |
| explicit_cancel_terminates_process_tree | host-side kill leaves no live worker process | prototype_tested |
| crash_isolation | crashing worker closes stdout; host raises `crashed`; no hang | prototype_tested |
| oversized_message_rejected | >1 MiB line rejected with `oversized_message` | prototype_tested |

## Alternatives and tradeoffs
- In-process Rust plugins vs subprocess: in-process is faster but untrusted native code cannot be sandboxed without OS help; subprocess is simple, offline, and crash-isolates, at the cost of IPC plumbing and weaker isolation (documented in SECURITY.md). Recommended: subprocess for third-party, in-process for trusted/bundled.
- Message framing: length-prefixed binary framing vs NDJSON — NDJSON is human-readable, debuggable, rejects malformed lines cleanly; binary framing is more compact for bulk data. Recommended: NDJSON for control plane (control messages only), validated Arrow IPC for bulk data (per PLUGIN_ARCHITECTURE.md).
- Cancellation: explicit cancel message vs host-owned kill — explicit message is polite but cannot be trusted (malicious/hung worker ignores it); host kill is authoritative. Recommended: host-owned kill as fallback, cancel message as best-effort.
- MCP transport: stdio with explicit trust (documented in AI_INTEGRATION.md) vs loopback HTTP — stdio is chosen; no listening port by default. No loopback HTTP requirement (ARCHITECTURE.md).

## Failures and uncertainty
- Subprocess isolation is NOT a security sandbox (documented in SECURITY.md/PLUGIN_ARCHITECTURE.md); the prototype demonstrates crash isolation and timeout enforcement only, not privilege confinement. Full claim: `documented`.
- No WASI/Wasmtime prototype was built (out of mandatory scope, no download available). Blocked/deferred with exact next step: add a Wasmtime crate + WASI preopen sandbox prototype once network/registry access is available.
- No resource-limit memory enforcement prototype (host-side byte/line limits only; OS memory cgroup limits not verified). Blocked/deferred: verify via `ulimit`/cgroup in a controlled environment.
- Python SDK licensing not audited. Blocked/deferred: audit exact Python SDK license before G2.
- Result documents are JSON; bulk Arrow IPC is not implemented in the prototype (deferred to production).

## Risk/maintenance
- Manifests must pin provenance and never autoexecute embedded scripts (documented). Compatibility/upgrade policy must cover removal and migration (documented). Test matrix must include hostile/oversized/malformed payloads before alpha (SECURITY.md).

## Recommended decision & proposed ADR
ADR-R09-1 (proposed, owner approval required): Adopt typed JSON manifest registry + subprocess NDJSON control-plane protocol + validated Arrow IPC bulk + host-enforced timeout/cancel + offline CLI/MCP-stdio boundaries. Do not rely on subprocess for privilege isolation; pair with OS-level sandbox only when actually enforced, and keep WASI evaluation for a later dedicated mission. This matches PLUGIN_ARCHITECTURE.md, AI_INTEGRATION.md, SECURITY.md and ARCHITECTURE.md.

## Follow-up tasks
- R09-follow-up-1: WASI/Wasmtime feasibility prototype — blocked on network; acceptance: bounded memory/fuel/time, granted WASI preopens, demo crash/timeout.
- R09-follow-up-2: Arrow IPC bulk framing + memory measurement — requires Arrow dependency, blocked on registry access.
- R09-follow-up-3: OS-level sandbox spike (Linux namespaces / seccomp, macOS sandbox, Windows AppContainer equivalents) — blocked on inspection of local OS support; acceptance: verified isolation claims, not just subprocess.
- R09-follow-up-4: Python SDK licensing audit — blocked on network; acceptance: license verified and recorded before SDK lands.
