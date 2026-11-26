//! LEAP G7 Expansion module: host-enforced NDJSON subprocess runner (GPL-3.0-or-later).
//!
//! Implements ADR-0005: plugins run as subprocesses, never in-process.
//! The host enforces:
//! * trust gate (`PluginTrustState::TrustedPinned` only),
//! * a clean environment (`env_clear()` + minimal PATH/LANG),
//! * strict wall-clock `manifest.timeout_ms` (kill + typed error),
//! * strict `manifest.max_output_bytes` stdout cap (kill + typed error),
//! * single-line NDJSON `PluginResponse` parsing with bounded stderr excerpt.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use leap_core::{PluginManifest, PluginRequest, PluginResponse, PluginTrustState};

/// Minimal PATH exposed to plugins. Deliberately excludes user and host paths
/// that may contain secrets or privileged tooling.
const MINIMAL_PATH: &str = "/usr/bin:/bin";
/// Default locale for plugin subprocesses.
const MINIMAL_LANG: &str = "C.UTF-8";
/// Bound on stderr excerpts returned with errors.
const MAX_STDERR_EXCERPT: usize = 512;

/// Errors returned by [`run_plugin`].
#[derive(Debug, thiserror::Error)]
pub enum PluginHostError {
    /// Plugin is not in `TrustedPinned` state; refused before spawning.
    #[error("plugin refused: trust state must be TrustedPinned")]
    Untrusted,
    /// Failed to spawn the subprocess.
    #[error("failed to spawn plugin `{id}`: {source}")]
    Spawn {
        id: String,
        source: std::io::Error,
    },
    /// Wall-clock timeout exceeded; the child was killed.
    #[error("plugin `{id}` timed out after {timeout_ms} ms")]
    Timeout { id: String, timeout_ms: u64 },
    /// Subprocess produced more than `max_output_bytes` stdout bytes; killed.
    #[error("plugin `{id}` exceeded output cap of {max_output_bytes} bytes")]
    OutputExceeded { id: String, max_output_bytes: usize },
    /// Subprocess exited non-zero or stdout was not a valid single-line NDJSON response.
    #[error("plugin `{id}` failed: {reason}")]
    BadResponse { id: String, reason: String },
    /// Spawned process could not be waited on / read.
    #[error("plugin `{id}` I/O error: {source}")]
    Io {
        id: String,
        source: std::io::Error,
    },
}

/// Run `manifest`'s plugin subprocess with `request` as a single-line JSON
/// `PluginRequest` on stdin. The plugin is expected to write a single-line
/// JSON `PluginResponse` on stdout.
///
/// Refuses to spawn unless `trust_state == PluginTrustState::TrustedPinned`.
pub fn run_plugin(
    manifest: &PluginManifest,
    request: &PluginRequest,
    trust_state: PluginTrustState,
) -> Result<PluginResponse, PluginHostError> {
    if trust_state != PluginTrustState::TrustedPinned {
        return Err(PluginHostError::Untrusted);
    }

    let mut child = Command::new(&manifest.command)
        .args(&manifest.args)
        .env_clear()
        .env("PATH", MINIMAL_PATH)
        .env("LANG", MINIMAL_LANG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| PluginHostError::Spawn {
            id: manifest.id.clone(),
            source,
        })?;

    // Write the request line and close stdin so the child sees EOF.
    let mut stdin = child.stdin.take().ok_or_else(|| PluginHostError::Io {
        id: manifest.id.clone(),
        source: std::io::Error::new(std::io::ErrorKind::BrokenPipe, "stdin unavailable"),
    })?;
    let request_line = serde_json::to_string(request).map_err(|e| PluginHostError::BadResponse {
        id: manifest.id.clone(),
        reason: format!("failed to serialize request: {e}"),
    })?;
    let write_result = stdin
        .write_all(request_line.as_bytes())
        .and_then(|_| stdin.write_all(b"\n"))
        .and_then(|_| stdin.flush());
    drop(stdin); // close stdin
    if let Err(e) = write_result {
        // Child may have exited early; kill and reap, then report.
        let _ = child.kill();
        let _ = child.wait();
        return Err(PluginHostError::Io {
            id: manifest.id.clone(),
            source: e,
        });
    }

    // Read stdout (capped) and stderr (bounded excerpt) on threads so total
    // output cannot deadlock the child against a full pipe buffer.
    let max_output = manifest.max_output_bytes;
    let mut stdout_handle = child.stdout.take().ok_or_else(|| PluginHostError::Io {
        id: manifest.id.clone(),
        source: std::io::Error::new(std::io::ErrorKind::BrokenPipe, "stdout unavailable"),
    })?;
    let stdout_thread = std::thread::spawn(move || -> (Vec<u8>, bool) {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stdout_handle.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > max_output {
                        return (buf, true);
                    }
                }
                Err(_) => break,
            }
        }
        (buf, false)
    });

    let mut stderr_handle = child.stderr.take().ok_or_else(|| PluginHostError::Io {
        id: manifest.id.clone(),
        source: std::io::Error::new(std::io::ErrorKind::BrokenPipe, "stderr unavailable"),
    })?;
    let stderr_thread = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            match stderr_handle.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let remaining = MAX_STDERR_EXCERPT.saturating_sub(buf.len());
                    if remaining > 0 {
                        buf.extend_from_slice(&chunk[..n.min(remaining)]);
                    }
                }
                Err(_) => break,
            }
        }
        buf
    });

    // Wait with strict wall-clock deadline.
    let deadline = Instant::now() + Duration::from_millis(manifest.timeout_ms);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    break None;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(PluginHostError::Io {
                    id: manifest.id.clone(),
                    source: e,
                });
            }
        }
    };

    if timed_out {
        kill_and_reap(&mut child);
        let _ = stdout_thread.join();
        let _ = stderr_thread.join();
        return Err(PluginHostError::Timeout {
            id: manifest.id.clone(),
            timeout_ms: manifest.timeout_ms,
        });
    }

    // Transport errors while reading threads are rare; join first so the
    // child is reaped before we return.
    let (stdout_bytes, exceeded) = stdout_thread.join().unwrap_or_default();
    let stderr_bytes = stderr_thread.join().unwrap_or_default();

    if exceeded {
        kill_and_reap(&mut child);
        // Drain already happened in the reader thread; keep it simple.
        return Err(PluginHostError::OutputExceeded {
            id: manifest.id.clone(),
            max_output_bytes: max_output,
        });
    }

    let status = match status {
        Some(s) => s,
        None => {
            kill_and_reap(&mut child);
            return Err(PluginHostError::Timeout {
                id: manifest.id.clone(),
                timeout_ms: manifest.timeout_ms,
            });
        }
    };

    if !status.success() {
        let excerpt = excerpt(&stderr_bytes);
        let reason = if excerpt.is_empty() {
            format!("exited with status {status}")
        } else {
            format!("exited with status {status}: {excerpt}")
        };
        return Err(PluginHostError::BadResponse {
            id: manifest.id.clone(),
            reason,
        });
    }

    let first_line = String::from_utf8_lossy(&stdout_bytes)
        .lines()
        .next()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .ok_or_else(|| PluginHostError::BadResponse {
            id: manifest.id.clone(),
            reason: "empty stdout".to_string(),
        })?;

    let response: PluginResponse = serde_json::from_str(&first_line).map_err(|e| {
        PluginHostError::BadResponse {
            id: manifest.id.clone(),
            reason: format!("invalid NDJSON response: {e}"),
        }
    })?;

    Ok(response)
}

fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn excerpt(bytes: &[u8]) -> String {
    let lossy = String::from_utf8_lossy(bytes);
    let one_line: String = lossy.lines().next().unwrap_or("").chars().take(MAX_STDERR_EXCERPT).collect();
    one_line.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::{PluginCapability, CellValue};
    use std::process::Command as SyncCommand;

    fn has_python3() -> bool {
        SyncCommand::new("python3")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }

    fn has_sh() -> bool {
        std::path::Path::new("/bin/sh").exists()
    }

    fn sample_request() -> PluginRequest {
        PluginRequest {
            protocol_version: 1,
            plugin_id: "test-plugin".to_string(),
            method: "run".to_string(),
            params: serde_json::json!({"k": "v"}),
            rows: vec![vec![CellValue::Int(1), CellValue::Text("a".to_string())]],
            columns: vec!["a".to_string(), "b".to_string()],
        }
    }

    fn manifest(command: &str, args: Vec<String>, timeout_ms: u64, max_output_bytes: usize) -> PluginManifest {
        PluginManifest {
            id: "test-plugin".to_string(),
            name: "Test".to_string(),
            version: "0.1.0".to_string(),
            command: command.to_string(),
            args,
            capabilities: vec![PluginCapability::ReadTable],
            timeout_ms,
            max_output_bytes,
            sha256: "0".repeat(64),
        }
    }

    #[test]
    fn success_python3() {
        if !has_python3() {
            eprintln!("python3 unavailable, skipping");
            return;
        }
        let script = r#"
import sys, json
req = sys.stdin.read()
assert req.strip().endswith('}')
resp = {'ok': True, 'metrics': {'echoed_bytes': len(req)}, 'table': None, 'warnings': [], 'error': None}
sys.stdout.write(json.dumps(resp) + '\n')
"#;
        let m = manifest("python3", vec!["-c".into(), script.into()], 5_000, 64 * 1024);
        let resp = run_plugin(&m, &sample_request(), PluginTrustState::TrustedPinned).unwrap();
        assert!(resp.ok);
        assert_eq!(resp.metrics["echoed_bytes"].as_u64().unwrap() > 0, true);
    }

    #[test]
    fn success_sh() {
        if !has_sh() {
            eprintln!("/bin/sh unavailable, skipping");
            return;
        }
        let script = r#"cat >/dev/null; echo '{"ok":true,"metrics":{},"table":null,"warnings":[],"error":null}'"#;
        let m = manifest("/bin/sh", vec!["-c".into(), script.into()], 5_000, 64 * 1024);
        let resp = run_plugin(&m, &sample_request(), PluginTrustState::TrustedPinned).unwrap();
        assert!(resp.ok);
    }

    #[test]
    fn refuses_untrusted_before_spawn() {
        // A command that does nothing must still be refused without spawning.
        let m = manifest("/bin/sh", vec!["-c".into(), "echo should-never-run".into()], 1_000, 1024);
        let err = run_plugin(&m, &sample_request(), PluginTrustState::Untrusted).unwrap_err();
        assert!(matches!(err, PluginHostError::Untrusted));
    }

    #[test]
    fn timeout_kills_child() {
        if has_python3() {
            let m = manifest("python3", vec!["-c".into(), "import time; time.sleep(30)".into()], 200, 64 * 1024);
            let start = Instant::now();
            let err = run_plugin(&m, &sample_request(), PluginTrustState::TrustedPinned).unwrap_err();
            assert!(matches!(err, PluginHostError::Timeout { .. }), "got {err}");
            assert!(start.elapsed() < Duration::from_millis(5_000));
        } else if has_sh() {
            let m = manifest("/bin/sh", vec!["-c".into(), "sleep 30".into()], 200, 64 * 1024);
            let err = run_plugin(&m, &sample_request(), PluginTrustState::TrustedPinned).unwrap_err();
            assert!(matches!(err, PluginHostError::Timeout { .. }), "got {err}");
        } else {
            eprintln!("no interpreter, skipping");
        }
    }

    #[test]
    fn oversized_output_rejected() {
        if has_python3() {
            let m = manifest(
                "python3",
                vec!["-c".into(), "import sys; sys.stdout.write('x' * 100000)".into()],
                5_000,
                256,
            );
            let err = run_plugin(&m, &sample_request(), PluginTrustState::TrustedPinned).unwrap_err();
            assert!(matches!(err, PluginHostError::OutputExceeded { .. }), "got {err}");
        } else if has_sh() {
            let m = manifest("/bin/sh", vec!["-c".into(), "head -c 100000 /dev/zero | tr '\\0' 'x'".into()], 5_000, 256);
            let err = run_plugin(&m, &sample_request(), PluginTrustState::TrustedPinned).unwrap_err();
            assert!(matches!(err, PluginHostError::OutputExceeded { .. }), "got {err}");
        } else {
            eprintln!("no interpreter, skipping");
        }
    }

    #[test]
    fn nonzero_exit_is_bad_response() {
        if has_sh() {
            let m = manifest("/bin/sh", vec!["-c".into(), "echo boom >&2; exit 3".into()], 5_000, 64 * 1024);
            let err = run_plugin(&m, &sample_request(), PluginTrustState::TrustedPinned).unwrap_err();
            match err {
                PluginHostError::BadResponse { reason, .. } => assert!(reason.contains("boom"), "reason: {reason}"),
                other => panic!("expected BadResponse, got {other}"),
            }
        }
    }

    #[test]
    fn env_is_cleared() {
        if !has_python3() {
            eprintln!("python3 unavailable, skipping");
            return;
        }
        // Host secret is deliberately never set: env_clear() means nothing
        // inherited should appear in the plugin env.
        let script = r#"
import sys, json, os
env_keys = sorted(os.environ.keys())
resp = {'ok': True, 'metrics': {'env_keys': env_keys}, 'table': None, 'warnings': [], 'error': None}
sys.stdout.write(json.dumps(resp) + '\n')
"#;
        let m = manifest("python3", vec!["-c".into(), script.into()], 5_000, 64 * 1024);
        let resp = run_plugin(&m, &sample_request(), PluginTrustState::TrustedPinned).unwrap();
        let keys = resp.metrics["env_keys"].as_array().unwrap();
        for k in keys {
            let name = k.as_str().unwrap_or("");
            assert!(
                name == "PATH" || name == "LANG",
                "unexpected env var leaked into plugin env: {name} (all: {keys:?})"
            );
        }
        assert!(keys.iter().any(|k| k.as_str() == Some("PATH")), "PATH missing: {keys:?}");
        assert!(keys.iter().any(|k| k.as_str() == Some("LANG")), "LANG missing: {keys:?}");
    }

    #[test]
    fn invalid_json_response_rejected() {
        if !has_sh() {
            eprintln!("/bin/sh unavailable, skipping");
            return;
        }
        let m = manifest("/bin/sh", vec!["-c".into(), "echo 'not json'".into()], 5_000, 64 * 1024);
        let err = run_plugin(&m, &sample_request(), PluginTrustState::TrustedPinned).unwrap_err();
        assert!(matches!(err, PluginHostError::BadResponse { .. }), "got {err}");
    }

}
