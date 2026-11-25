//! End-to-end CLI 1.0 release contract tests for the `leap` binary.
//!
//! Verifies:
//! 1. `leap --help` and `leap --version` succeed (exit 0). The `--help`
//!    release surface displays LEAP branding and the GPL-3.0-or-later notice
//!    and lists all 20 subcommands; `--version` reports the LEAP program
//!    identity and release version. clap's version template is only
//!    `<name> <version>`, so the license notice lives on the help surface, not
//!    on the one-line version output (see the comments on each test).
//! 2. Non-existent files, invalid CSVs and invalid arguments return non-zero
//!    exit codes with non-empty, readable stderr messages (never panics).
//! 3. Repeated invocations of `inspect`, `fit-ols` and `doe` produce
//!    byte-for-byte deterministic JSON output.

use std::path::Path;
use std::process::Command;

fn leap_bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_leap"))
}

fn run_leap(args: &[&str]) -> (i32, String, String) {
    let output = leap_bin().args(args).output().expect("run leap");
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    (code, stdout, stderr)
}

const SUBCOMMANDS: [&str; 20] = [
    "inspect",
    "fit-ols",
    "export-svg",
    "project",
    "ttest",
    "nonparametric",
    "contingency",
    "glm",
    "pca",
    "distribution",
    "formula",
    "graph-svg",
    "doe",
    "spc",
    "capability",
    "gage-rr",
    "survival",
    "lifetest",
    "cox",
    "alt",
];

// ---------------------------------------------------------------------------
// 1. Branding / help / version
// ---------------------------------------------------------------------------

#[test]
fn help_satisfies_release_banner_contract() {
    let (help_code, help, help_stderr) = run_leap(&["--help"]);
    assert_eq!(help_code, 0, "--help should exit 0 (stderr: {help_stderr})");
    assert!(
        help_stderr.is_empty(),
        "--help should not write to stderr: {help_stderr}"
    );
    assert!(
        help.contains("LEAP"),
        "--help should display LEAP branding: {help}"
    );
    assert!(
        help.contains("GPL-3.0-or-later"),
        "--help should display the GPL-3.0-or-later notice: {help}"
    );
    for sub in SUBCOMMANDS {
        assert!(
            help.contains(sub),
            "--help should list subcommand {sub:?}:\n{help}"
        );
    }
}

#[test]
fn version_reports_contract_identity() {
    // The shipped CLI 1.0 contract version is the workspace package version
    // 0.1.0 (Cargo.toml `[workspace.package] version`); "1.0" names the
    // release contract milestone, not the crate semver. State it explicitly
    // so a version regression is caught instead of merely mirroring whatever
    // the package currently declares.
    const CONTRACT_VERSION: &str = "0.1.0";
    assert_eq!(
        env!("CARGO_PKG_VERSION"),
        CONTRACT_VERSION,
        "the CLI 1.0 contract is pinned to workspace version {CONTRACT_VERSION}"
    );

    let (version_code, version, version_stderr) = run_leap(&["--version"]);
    assert_eq!(
        version_code, 0,
        "--version should exit 0 (stderr: {version_stderr})"
    );
    assert!(
        version_stderr.is_empty(),
        "--version should not write to stderr: {version_stderr}"
    );
    // clap emits exactly `<name> <version>` for --version. The LEAP branding
    // visible on this surface is the `leap` program name; the GPL-3.0-or-later
    // notice is part of the `--help` surface asserted above, because clap's
    // version template deliberately excludes `about`. Assert the exact line so
    // both a rename and a version regression fail this test.
    assert_eq!(
        version.trim(),
        format!("leap {CONTRACT_VERSION}"),
        "--version should report the LEAP program name and contract version: {version}"
    );
}

// ---------------------------------------------------------------------------
// 2. Failure handling: non-zero exit, non-empty readable stderr, no panics
// ---------------------------------------------------------------------------

fn assert_clean_failure(args: &[&str]) {
    let (code, _stdout, stderr) = run_leap(args);
    assert_ne!(code, 0, "args {args:?} should fail");
    assert!(
        !stderr.trim().is_empty(),
        "args {args:?} should produce a non-empty readable stderr message"
    );
    assert!(
        stderr.to_ascii_lowercase().contains("error"),
        "args {args:?} should report a readable error diagnostic: {stderr}"
    );
    assert!(
        !stderr.contains("panicked") && !stderr.contains("panic:"),
        "args {args:?} must never panic: {stderr}"
    );
}

#[test]
fn nonexistent_file_fails_cleanly() {
    assert_clean_failure(&["inspect", "definitely-does-not-exist-12345.csv"]);
}

#[test]
fn invalid_csv_fails_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.csv");
    std::fs::write(&bad, "not,a\nvalid,,,\n").unwrap();
    assert_clean_failure(&["inspect", bad.to_str().unwrap()]);
}

#[test]
fn invalid_arguments_fail_cleanly() {
    // Unknown subcommand argument should be rejected by clap.
    assert_clean_failure(&["inspect", "--definitely-bogus"]);
    // Unknown subcommand.
    assert_clean_failure(&["no-such-command"]);
}

// ---------------------------------------------------------------------------
// 3. Deterministic output
// ---------------------------------------------------------------------------

fn sample_csv(dir: &Path) -> std::path::PathBuf {
    let csv = dir.join("data.csv");
    let mut s = String::from("y,x1,x2\n");
    for i in 0..12 {
        let x1 = -2.0 + 0.4 * i as f64;
        let x2 = 0.5 + 0.2 * (i as f64).sin();
        let y = 2.0 + 3.0 * x1 - 1.5 * x2 + 0.3 * (i as f64 * 0.7).sin();
        s.push_str(&format!("{y},{x1},{x2}\n"));
    }
    std::fs::write(&csv, s).unwrap();
    csv
}

#[test]
fn inspect_is_deterministic() {
    let dir = tempfile::tempdir().unwrap();
    let csv = sample_csv(dir.path());
    let a = run_leap(&["inspect", csv.to_str().unwrap()]);
    let b = run_leap(&["inspect", csv.to_str().unwrap()]);
    assert_eq!(a.0, 0, "inspect should succeed: {}", a.2);
    assert_eq!(a.1, b.1, "inspect output must be byte-for-byte identical");
    serde_json::from_str::<serde_json::Value>(&a.1).expect("inspect output must be valid JSON");
}

#[test]
fn fit_ols_is_deterministic() {
    let dir = tempfile::tempdir().unwrap();
    let csv = sample_csv(dir.path());
    let args = ["fit-ols", csv.to_str().unwrap(), "--y", "y", "--x", "x1,x2"];
    let a = run_leap(&args);
    let b = run_leap(&args);
    assert_eq!(a.0, 0, "fit-ols should succeed: {}", a.2);
    assert_eq!(a.1, b.1, "fit-ols output must be byte-for-byte identical");
    // Output must be valid JSON.
    serde_json::from_str::<serde_json::Value>(&a.1).expect("fit-ols output must be valid JSON");
}

#[test]
fn doe_generate_is_deterministic() {
    let args = ["doe", "generate", "--type", "full", "--k", "3"];
    let a = run_leap(&args);
    let b = run_leap(&args);
    assert_eq!(a.0, 0, "doe generate should succeed: {}", a.2);
    assert_eq!(
        a.1, b.1,
        "doe generate output must be byte-for-byte identical"
    );
    serde_json::from_str::<serde_json::Value>(&a.1)
        .expect("doe generate output must be valid JSON");
}
