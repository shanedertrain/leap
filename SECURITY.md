# Local security, privacy and integrity

Assets: user datasets, experiment designs, model/results, project history, optional credentials and release signing keys. Trust boundaries: file import/archive, formula parser, project schema, plugin/subprocess, optional AI/MCP, GPU/native dependencies, installer/update channel. Default is no network, no telemetry, no auto-executed script. No user data sent outside device without explicit opt-in and scope disclosure. Do not hardcode development service endpoints or credentials.

| Threat | Required mitigation/test |
|---|---|
| Malformed CSV/Excel/Parquet/IPC and parser bugs | Bound size/nesting/allocation, fuzz parser and validate types; cancel safely |
| Archive traversal/symlink/zip bomb | Canonical containment, reject absolute/parent paths and links, size/file-count/ratio limits |
| Untrusted project or model | Versioned schema, no pickle/executable payloads, never autorun, reject incompatible content |
| Formula or SQL misuse | Restricted AST/function allowlist; read-only scoped SQL by default, no file/network/extension loading without explicit permission |
| Plugin access or hang | Trust prompt, capability checks, controlled env, bounded IPC, timeout, isolation as actually supported |
| AI prompt injection | Treat data as data, user approval for destructive/external actions, no ambient secrets |
| Resource exhaustion | Memory/thread/disk budgets, cancellation, reject oversized messages and unbounded joins |
| Data loss / corruption | Immutable snapshots, durable manifest commit, recovery tests, backups and migration copies |
| Supply-chain compromise | Pinned lockfiles, review updates, SBOM, vulnerability/license audit, signed releases and provenance |
| Sensitive logs/exports | Redact raw data and credentials by default; warn on spreadsheet formula injection in text CSV exports; offer explicit safe export option |

Run threat-model review at G2; adversarial file corpus, fuzzing and crash tests before alpha. Treat subprocesses as trusted code unless OS sandbox verified; do not claim portable isolation by merely spawning child processes. Separate signing secrets from CI tasks, restricted release authorization and dependency update review. Provide SECURITY.md public reporting contact and disclosure procedure in real repository; do not invent contact details until governance assigns them.
