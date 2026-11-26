//! LEAP G7 ADR-0005 offline plugin registry and trust store (GPL-3.0-or-later).
//!
//! Discovers and validates `plugin.json` manifests in a directory, pins the
//! plugin command payload by SHA-256, and persists an explicit opt-in trust
//! store (`trust.json`). Default is deny: a plugin is `Untrusted` unless its
//! exact `(plugin_id, sha256)` pair is present in the trust store. Any hash
//! change immediately revokes trust.

use std::fs;
use std::path::{Component, Path, PathBuf};

use leap_core::{PluginManifest, PluginTrustState};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Maximum accepted `max_output_bytes` cap (64 MiB).
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// File name expected inside a plugin root directory.
pub const MANIFEST_FILE: &str = "plugin.json";

/// Name of the trust-store file (relative to the registry root, or explicit path).
pub const TRUST_STORE_FILE: &str = "trust.json";

#[derive(Debug, Error)]
pub enum RegistryError {
    #[error("io error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid manifest JSON {path}: {reason}")]
    ManifestJson { path: PathBuf, reason: String },
    #[error("invalid manifest: {0}")]
    InvalidManifest(String),
    #[error("path traversal rejected: {0}")]
    PathTraversal(String),
    #[error("hash mismatch for plugin '{id}': manifest expects {expected}, actual {actual}")]
    HashMismatch {
        id: String,
        expected: String,
        actual: String,
    },
    #[error("no plugin.json found under {0}")]
    NoManifest(PathBuf),
}

/// A plugin discovered and validated from disk.
#[derive(Debug, Clone)]
pub struct LoadedPlugin {
    pub root: PathBuf,
    pub manifest: PluginManifest,
    /// Computed SHA-256 hex of the command payload, verified against the manifest.
    pub sha256: String,
}

/// A single persisted trust entry.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct TrustEntry {
    pub plugin_id: String,
    pub sha256: String,
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct TrustStoreFile {
    #[serde(default)]
    entries: Vec<TrustEntry>,
}

/// Validate an id (no separators, no traversal, sane charset).
fn validate_id(id: &str) -> Result<(), RegistryError> {
    if id.is_empty() {
        return Err(RegistryError::InvalidManifest("id must not be empty".into()));
    }
    if id.len() > 128 {
        return Err(RegistryError::InvalidManifest("id too long".into()));
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    {
        return Err(RegistryError::PathTraversal(format!("id '{id}' contains disallowed characters")));
    }
    if id.contains("..") {
        return Err(RegistryError::PathTraversal(format!("id '{id}' contains '..'")));
    }
    Ok(())
}

/// Validate a command path: must be relative, normalized, and stay inside the plugin root.
fn validate_command(command: &str) -> Result<(), RegistryError> {
    if command.is_empty() {
        return Err(RegistryError::InvalidManifest("command must not be empty".into()));
    }
    let p = Path::new(command);
    if p.is_absolute() {
        return Err(RegistryError::PathTraversal(format!("absolute command '{command}' rejected")));
    }
    for comp in p.components() {
        match comp {
            Component::Normal(_) => {}
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(RegistryError::PathTraversal(format!("command '{command}' contains '..'")));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(RegistryError::PathTraversal(format!("command '{command}' is not a relative path")));
            }
        }
    }
    Ok(())
}

/// Validate declared capabilities: reject duplicates. Unknown capabilities are
/// rejected at deserialization time by serde.
fn validate_capabilities(manifest: &PluginManifest) -> Result<(), RegistryError> {
    for i in 0..manifest.capabilities.len() {
        if manifest.capabilities[..i].contains(&manifest.capabilities[i]) {
            return Err(RegistryError::InvalidManifest("duplicate capabilities".into()));
        }
    }
    Ok(())
}

/// Validate a manifest's structural and security constraints.
pub fn validate_manifest(manifest: &PluginManifest) -> Result<(), RegistryError> {
    validate_id(&manifest.id)?;
    if manifest.command.is_empty() {
        return Err(RegistryError::InvalidManifest("command must not be empty".into()));
    }
    validate_command(&manifest.command)?;
    if manifest.timeout_ms == 0 {
        return Err(RegistryError::InvalidManifest("timeout_ms must be greater than zero".into()));
    }
    if manifest.max_output_bytes == 0 {
        return Err(RegistryError::InvalidManifest("max_output_bytes must be greater than zero".into()));
    }
    if manifest.max_output_bytes > MAX_OUTPUT_BYTES {
        return Err(RegistryError::InvalidManifest(format!(
            "max_output_bytes {} exceeds cap {}",
            manifest.max_output_bytes, MAX_OUTPUT_BYTES
        )));
    }
    if manifest.sha256.len() != 64
        || !manifest.sha256.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Err(RegistryError::InvalidManifest("sha256 must be 64 hex chars".into()));
    }
    validate_capabilities(manifest)?;
    Ok(())
}

/// Compute lowercase hex SHA-256 of a file.
pub fn sha256_file(path: &Path) -> Result<String, RegistryError> {
    let bytes = fs::read(path).map_err(|e| RegistryError::Io {
        path: path.to_path_buf(),
        source: e,
    })?;
    let mut h = Sha256::new();
    h.update(&bytes);
    Ok(hex_encode(&h.finalize()))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Validate a directory as a single plugin root (must contain plugin.json + command).
pub fn load_plugin(root: &Path) -> Result<LoadedPlugin, RegistryError> {
    let manifest_path = root.join(MANIFEST_FILE);
    let text = fs::read_to_string(&manifest_path).map_err(|e| RegistryError::Io {
        path: manifest_path.clone(),
        source: e,
    })?;
    let manifest: PluginManifest = serde_json::from_str(&text).map_err(|e| RegistryError::ManifestJson {
        path: manifest_path.clone(),
        reason: e.to_string(),
    })?;
    validate_manifest(&manifest)?;

    let command_path = root.join(&manifest.command);
    // Defense in depth: normalized resolution must stay under root.
    let canonical_root = root.canonicalize().map_err(|e| RegistryError::Io {
        path: root.to_path_buf(),
        source: e,
    })?;
    let canonical_cmd = command_path.canonicalize().map_err(|e| RegistryError::Io {
        path: command_path.clone(),
        source: e,
    })?;
    if !canonical_cmd.starts_with(&canonical_root) {
        return Err(RegistryError::PathTraversal(format!(
            "command '{}' escapes plugin root",
            manifest.command
        )));
    }

    let computed = sha256_file(&canonical_cmd)?;
    if !computed.eq_ignore_ascii_case(&manifest.sha256) {
        return Err(RegistryError::HashMismatch {
            id: manifest.id.clone(),
            expected: manifest.sha256.clone(),
            actual: computed,
        });
    }

    Ok(LoadedPlugin {
        root: root.to_path_buf(),
        manifest,
        sha256: computed.to_lowercase(),
    })
}

/// Discover plugins under a directory. The root itself may be a single plugin
/// (containing plugin.json), or contain immediate subdirectories each holding
/// one plugin.json.
pub fn discover(dir: &Path) -> Result<Vec<LoadedPlugin>, RegistryError> {
    let mut roots = Vec::new();
    if dir.join(MANIFEST_FILE).is_file() {
        roots.push(dir.to_path_buf());
    } else {
        let mut entries: Vec<PathBuf> = fs::read_dir(dir)
            .map_err(|e| RegistryError::Io {
                path: dir.to_path_buf(),
                source: e,
            })?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir() && p.join(MANIFEST_FILE).is_file())
            .collect();
        entries.sort();
        roots.extend(entries);
    }
    if roots.is_empty() {
        return Err(RegistryError::NoManifest(dir.to_path_buf()));
    }
    roots.into_iter().map(|r| load_plugin(&r)).collect()
}

/// Offline trust store persisted as JSON. Plugins are `Untrusted` by default;
/// only an explicit `(plugin_id, sha256)` entry grants trust. Any hash change
/// produces a new hash and therefore revokes trust automatically.
#[derive(Debug, Clone)]
pub struct TrustStore {
    path: PathBuf,
    entries: Vec<TrustEntry>,
}

impl TrustStore {
    /// Load from path; a missing file yields an empty (default-deny) store.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, RegistryError> {
        let path = path.as_ref().to_path_buf();
        if !path.exists() {
            return Ok(Self {
                path,
                entries: Vec::new(),
            });
        }
        let text = fs::read_to_string(&path).map_err(|e| RegistryError::Io {
            path: path.clone(),
            source: e,
        })?;
        let file: TrustStoreFile = serde_json::from_str(&text).map_err(|e| RegistryError::ManifestJson {
            path: path.clone(),
            reason: e.to_string(),
        })?;
        Ok(Self {
            path,
            entries: file.entries,
        })
    }

    /// Default path: `<registry_root>/trust.json`.
    pub fn for_registry(root: &Path) -> Self {
        Self {
            path: root.join(TRUST_STORE_FILE),
            entries: Vec::new(),
        }
    }

    pub fn entries(&self) -> &[TrustEntry] {
        &self.entries
    }

    /// True only when the exact (plugin_id, sha256) pair is trusted.
    pub fn is_trusted(&self, plugin_id: &str, sha256: &str) -> bool {
        let sha = sha256.to_lowercase();
        self.entries
            .iter()
            .any(|e| e.plugin_id == plugin_id && e.sha256.to_lowercase() == sha)
    }

    pub fn trust_state(&self, plugin_id: &str, sha256: &str) -> PluginTrustState {
        if self.is_trusted(plugin_id, sha256) {
            PluginTrustState::TrustedPinned
        } else {
            PluginTrustState::Untrusted
        }
    }

    /// Explicitly opt in a plugin. Re-adding is idempotent.
    pub fn trust(&mut self, plugin_id: &str, sha256: &str) {
        let sha = sha256.to_lowercase();
        self.entries.retain(|e| e.plugin_id != plugin_id || e.sha256.to_lowercase() != sha);
        self.entries.push(TrustEntry {
            plugin_id: plugin_id.to_string(),
            sha256: sha,
        });
    }

    /// Revoke trust for a specific (id, hash) or every hash of an id with `None`.
    pub fn revoke(&mut self, plugin_id: &str, sha256: Option<&str>) {
        match sha256 {
            Some(h) => {
                let h = h.to_lowercase();
                self.entries.retain(|e| !(e.plugin_id == plugin_id && e.sha256.to_lowercase() == h));
            }
            None => self.entries.retain(|e| e.plugin_id != plugin_id),
        }
    }

    pub fn save(&self) -> Result<(), RegistryError> {
        let file = TrustStoreFile {
            entries: self.entries.clone(),
        };
        let text = serde_json::to_string_pretty(&file).map_err(|e| RegistryError::ManifestJson {
            path: self.path.clone(),
            reason: e.to_string(),
        })?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| RegistryError::Io {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }
        fs::write(&self.path, text).map_err(|e| RegistryError::Io {
            path: self.path.clone(),
            source: e,
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leap_core::PluginCapability;
    use std::io::Write;

    fn sha256_hex(bytes: &[u8]) -> String {
        let mut h = Sha256::new();
        h.update(bytes);
        hex_encode(&h.finalize())
    }

    fn write_plugin(root: &Path, id: &str, command: &str, capabilities: &[&str]) -> (PathBuf, PluginManifest) {
        fs::create_dir_all(root).unwrap();
        let script_path = root.join(command);
        if let Some(parent) = script_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let payload = format!("#!/bin/sh\n# plugin {id}\n");
        fs::write(&script_path, &payload).unwrap();
        let manifest = PluginManifest {
            id: id.to_string(),
            name: id.to_string(),
            version: "0.1.0".to_string(),
            command: command.to_string(),
            args: vec![],
            capabilities: capabilities
                .iter()
                .map(|c| match *c {
                    "read_table" => PluginCapability::ReadTable,
                    "emit_table" => PluginCapability::EmitTable,
                    "emit_metrics" => PluginCapability::EmitMetrics,
                    _ => unreachable!(),
                })
                .collect(),
            timeout_ms: 1000,
            max_output_bytes: 1024 * 1024,
            sha256: sha256_hex(payload.as_bytes()),
        };
        fs::write(
            root.join(MANIFEST_FILE),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        (root.to_path_buf(), manifest)
    }

    #[test]
    fn rejects_traversal_id_and_command() {
        let _dir = tempfile::tempdir().unwrap();
        let mut manifest = PluginManifest {
            id: "../evil".into(),
            name: "x".into(),
            version: "1".into(),
            command: "run.sh".into(),
            args: vec![],
            capabilities: vec![PluginCapability::ReadTable],
            timeout_ms: 1000,
            max_output_bytes: 1024,
            sha256: "0".repeat(64),
        };
        assert!(matches!(validate_manifest(&manifest), Err(RegistryError::PathTraversal(_))));
        manifest.id = "good".into();
        manifest.command = "../escape.sh".into();
        assert!(matches!(validate_manifest(&manifest), Err(RegistryError::PathTraversal(_))));
        manifest.command = "/abs/run.sh".into();
        assert!(matches!(validate_manifest(&manifest), Err(RegistryError::PathTraversal(_))));
    }

    #[test]
    fn rejects_zero_timeout_and_huge_output_cap() {
        let mut manifest = PluginManifest {
            id: "ok".into(),
            name: "x".into(),
            version: "1".into(),
            command: "run.sh".into(),
            args: vec![],
            capabilities: vec![PluginCapability::ReadTable],
            timeout_ms: 0,
            max_output_bytes: 1024,
            sha256: "0".repeat(64),
        };
        assert!(matches!(validate_manifest(&manifest), Err(RegistryError::InvalidManifest(_))));
        manifest.timeout_ms = 1000;
        manifest.max_output_bytes = MAX_OUTPUT_BYTES + 1;
        assert!(matches!(validate_manifest(&manifest), Err(RegistryError::InvalidManifest(_))));
    }

    #[test]
    fn discover_validates_and_hashes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("demo");
        write_plugin(&root, "demo", "run.sh", &["read_table"]);
        let plugins = discover(dir.path()).unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].manifest.id, "demo");
        assert_eq!(plugins[0].sha256, plugins[0].manifest.sha256);
    }

    #[test]
    fn tamper_breaks_hash() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("demo");
        write_plugin(&root, "demo", "run.sh", &["read_table"]);
        // Tamper after pinning.
        fs::write(root.join("run.sh"), "#!/bin/sh\nevil\n").unwrap();
        let err = load_plugin(&root).unwrap_err();
        assert!(matches!(err, RegistryError::HashMismatch { .. }));
    }

    #[test]
    fn trust_default_deny_and_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let store_path = dir.path().join("trust.json");
        let mut store = TrustStore::load(&store_path).unwrap();
        assert!(!store.is_trusted("demo", &"a".repeat(64)));
        assert_eq!(
            store.trust_state("demo", &"a".repeat(64)),
            PluginTrustState::Untrusted
        );
        store.trust("demo", &"a".repeat(64));
        store.save().unwrap();

        let reloaded = TrustStore::load(&store_path).unwrap();
        assert!(reloaded.is_trusted("demo", &"a".repeat(64)));
        // Different hash -> revoked.
        assert_eq!(
            reloaded.trust_state("demo", &"b".repeat(64)),
            PluginTrustState::Untrusted
        );
    }

    #[test]
    fn trust_revoked_on_hash_change_after_reload() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("demo");
        write_plugin(&root, "demo", "run.sh", &["emit_metrics"]);
        let loaded = load_plugin(&root).unwrap();
        let store_path = dir.path().join("trust.json");
        let mut store = TrustStore::load(&store_path).unwrap();
        store.trust(&loaded.manifest.id, &loaded.sha256);
        store.save().unwrap();
        assert!(TrustStore::load(&store_path).unwrap().is_trusted("demo", &loaded.sha256));

        // Tamper with the script; hash changes -> trust must not apply.
        let mut f = fs::OpenOptions::new().append(true).open(root.join("run.sh")).unwrap();
        writeln!(f, "# tampered").unwrap();
        let err = load_plugin(&root).unwrap_err();
        assert!(matches!(err, RegistryError::HashMismatch { .. }));
    }
}
