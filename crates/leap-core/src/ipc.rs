//! Local-only IPC wire protocol shared between `leap-desktop` and `leap mcp`
//! (GPL-3.0-or-later).
//!
//! Zero network crates, zero TCP ports: uses a `0600` Unix domain socket on
//! Linux/macOS (`$XDG_RUNTIME_DIR/leap-<pid>.sock`) and a local user-scoped
//! mailbox directory on Windows.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Wire protocol version for local LEAP control IPC.
pub const IPC_PROTOCOL_VERSION: u32 = 1;

/// Default local control socket path for process `pid`.
#[must_use]
pub fn default_control_socket_path(pid: u32) -> PathBuf {
    #[cfg(unix)]
    {
        if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
            let trimmed = dir.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join(format!("leap-{pid}.sock"));
            }
        }
        std::env::temp_dir().join(format!("leap-{pid}.sock"))
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join(format!("leap-ipc-{pid}"))
    }
}

/// Discover the most recently created active `leap-*.sock` endpoint in the
/// default runtime directory (used by `leap mcp` when `--socket` is omitted).
#[must_use]
pub fn discover_default_socket() -> Option<PathBuf> {
    let base = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let entries = std::fs::read_dir(base).ok()?;
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        #[cfg(unix)]
        let matches = name.starts_with("leap-") && name.ends_with(".sock");
        #[cfg(not(unix))]
        let matches = name.starts_with("leap-ipc-") && path.is_dir();
        if !matches {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        if best.as_ref().is_none_or(|(t, _)| mtime > *t) {
            best = Some((mtime, path));
        }
    }
    best.map(|(_, p)| p)
}

/// Envelope sent from a local MCP client to a running `leap-desktop` instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpcRequest {
    pub id: u64,
    pub command: IpcCommand,
}

/// Envelope returned from `leap-desktop` for each [`IpcRequest`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IpcResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl IpcResponse {
    #[must_use]
    pub fn ok(id: u64, data: Value) -> Self {
        Self {
            id,
            ok: true,
            data: Some(data),
            error: None,
        }
    }

    #[must_use]
    pub fn err(id: u64, message: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            data: None,
            error: Some(message.into()),
        }
    }
}

/// Typed command set executed on the live `LeapApp` frame loop.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum IpcCommand {
    /// Quick health & session status summary.
    Status,
    /// Detailed schema, row-state counts, open windows, Graph Builder, and engineering state.
    InspectState,
    /// Load the built-in offline engineering demo dataset.
    LoadDemo,
    /// Open a CSV, Parquet, or `.leap` project directory.
    OpenDataset { path: String },
    /// Open a `.leapw` workspace file.
    OpenWorkspace { path: String },
    /// Save the active session as a `.leapw` workspace file.
    SaveWorkspace {
        path: String,
        #[serde(default)]
        overwrite: bool,
    },
    /// Mutate row states (`select`, `select_all`, `clear_selection`, `invert_selection`,
    /// `exclude_selected`, `hide_and_exclude_selected`, `clear_exclusions`,
    /// `hide_selected`, `unhide_all`, `label_selected`, `clear_labels`, `clear_all`).
    RowStates {
        action: String,
        #[serde(default)]
        rows: Vec<u64>,
    },
    /// Launch a statistical analysis report (`distribution`, `fit_y_by_x`, `fit_model`,
    /// `multivariate`, `contingency`).
    LaunchAnalysis {
        platform: String,
        #[serde(default)]
        y: Vec<String>,
        #[serde(default)]
        x: Vec<String>,
        #[serde(default)]
        by: Vec<String>,
    },
    /// List open floating report windows and their available chart keys.
    ListReports,
    /// Fetch structured numerical results for an open report window (or the focused report).
    GetReportResults {
        #[serde(default)]
        window_id: Option<u64>,
    },
    /// Execute a report action (`toggle_ci_pi`, `save_residuals`, `save_script_to_table`,
    /// `export_svg`, `export_png`, `export_json`, `close`).
    ReportAction {
        #[serde(default)]
        window_id: Option<u64>,
        action: String,
    },
    /// Open/close and configure the Interactive Graph Builder.
    ConfigureGraphBuilder {
        #[serde(default)]
        open: Option<bool>,
        #[serde(default)]
        x: Option<String>,
        #[serde(default)]
        y: Option<String>,
        #[serde(default)]
        color: Option<String>,
        #[serde(default)]
        wrap: Option<String>,
        #[serde(default)]
        layer: Option<String>,
        #[serde(default)]
        show_smoother: Option<bool>,
    },
    /// Open (or close with `"none"`) an engineering workbench tab.
    OpenEngineeringTab {
        tab: String,
        #[serde(default)]
        subtab: Option<String>,
        #[serde(default)]
        demo_preset: bool,
    },
    /// Adjust profile, theme, report tiling, or fullscreen focus.
    SetView {
        #[serde(default)]
        profile: Option<String>,
        #[serde(default)]
        theme: Option<String>,
        #[serde(default)]
        layout: Option<String>,
        #[serde(default)]
        fullscreen: Option<Value>,
    },
    /// Export any LEAP chart/plot to deterministic SVG or high-DPI PNG.
    ExportPlot {
        target: String,
        path: String,
        #[serde(default = "default_svg_fmt")]
        format: String,
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
        #[serde(default)]
        scale: Option<u32>,
        #[serde(default)]
        theme: Option<String>,
        #[serde(default)]
        overwrite: bool,
    },
    /// Capture a lossless PNG screenshot of the running desktop viewport.
    Screenshot {
        path: String,
        #[serde(default)]
        overwrite: bool,
    },
    /// Request a graceful shutdown of `leap-desktop`.
    Shutdown,
}

fn default_svg_fmt() -> String {
    "svg".to_string()
}

/// Send one [`IpcRequest`] to a running `leap-desktop` endpoint and read its [`IpcResponse`].
///
/// # Errors
/// Returns an error string if the socket cannot be connected or the response is invalid.
pub fn send_request(socket_path: &Path, request: &IpcRequest) -> Result<IpcResponse, String> {
    #[cfg(unix)]
    {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;
        use std::time::Duration;

        let mut stream = UnixStream::connect(socket_path).map_err(|e| {
            format!(
                "cannot connect to leap-desktop control socket {}: {e}",
                socket_path.display()
            )
        })?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

        let mut line = serde_json::to_string(request)
            .map_err(|e| format!("failed to serialize IPC request: {e}"))?;
        line.push('\n');
        stream
            .write_all(line.as_bytes())
            .map_err(|e| format!("failed to write IPC request: {e}"))?;
        stream
            .flush()
            .map_err(|e| format!("failed to flush IPC request: {e}"))?;

        let mut reader = BufReader::new(stream);
        let mut resp_line = String::new();
        let n = reader
            .read_line(&mut resp_line)
            .map_err(|e| format!("failed to read IPC response: {e}"))?;
        if n == 0 {
            return Err("leap-desktop closed control connection without a response".to_string());
        }
        serde_json::from_str(resp_line.trim())
            .map_err(|e| format!("invalid IPC response JSON: {e}"))
    }
    #[cfg(not(unix))]
    {
        use std::time::{Duration, Instant};

        if !socket_path.is_dir() {
            return Err(format!(
                "leap-desktop control mailbox {} is not active",
                socket_path.display()
            ));
        }
        let req_id = format!("{}-{}", std::process::id(), request.id);
        let req_tmp = socket_path.join(format!("req-{req_id}.tmp"));
        let req_file = socket_path.join(format!("req-{req_id}.json"));
        let resp_file = socket_path.join(format!("resp-{req_id}.json"));
        let payload = serde_json::to_string(request)
            .map_err(|e| format!("failed to serialize IPC request: {e}"))?;
        std::fs::write(&req_tmp, payload)
            .map_err(|e| format!("failed to write IPC request: {e}"))?;
        std::fs::rename(&req_tmp, &req_file)
            .map_err(|e| format!("failed to submit IPC request: {e}"))?;

        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if resp_file.is_file() {
                let raw = std::fs::read_to_string(&resp_file)
                    .map_err(|e| format!("failed to read IPC response: {e}"))?;
                let _ = std::fs::remove_file(&resp_file);
                return serde_json::from_str(raw.trim())
                    .map_err(|e| format!("invalid IPC response JSON: {e}"));
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let _ = std::fs::remove_file(&req_file);
        Err("timed out waiting for leap-desktop IPC response".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_request_response_json_roundtrip() {
        let req = IpcRequest {
            id: 42,
            command: IpcCommand::LaunchAnalysis {
                platform: "fit_y_by_x".to_string(),
                y: vec!["yield_pct".to_string()],
                x: vec!["temperature_c".to_string()],
                by: Vec::new(),
            },
        };
        let text = serde_json::to_string(&req).expect("serialize");
        let back: IpcRequest = serde_json::from_str(&text).expect("deserialize");
        assert_eq!(back, req);

        let resp = IpcResponse::ok(42, serde_json::json!({"window_id": 1}));
        let rtext = serde_json::to_string(&resp).expect("serialize resp");
        let rback: IpcResponse = serde_json::from_str(&rtext).expect("deserialize resp");
        assert_eq!(rback, resp);
    }

    #[test]
    fn default_socket_path_contains_pid() {
        let p = default_control_socket_path(12345);
        assert!(p.to_string_lossy().contains("12345"));
    }
}
