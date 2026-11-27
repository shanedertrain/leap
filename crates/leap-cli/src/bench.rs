// SPDX-License-Identifier: GPL-3.0-or-later
//
// Copyright (C) 2026 LEAP Contributors
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.

//! Scale benchmark generator and runner (`leap bench generate|run`).
//!
//! Exercises LEAP's columnar ingestion, compact bitset row states, typed
//! sort/filter, O(1) sparse cell edits, GPU relative-`f32` vertex packing,
//! M4 line decimation, 2D pixel-grid density binning, and dense PNG/SVG export.

use std::fmt::Write as _;
use std::fs::File;
use std::hint::black_box;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use clap::{Subcommand, ValueEnum};
use leap_core::{CellValue, ColumnMeta, CompactRowStates, LeapError, ModelingType, Units};
use leap_data::io::{export_parquet, import_csv, import_parquet, ROW_ID_COLUMN};
use leap_data::query::SortOrder;
use leap_data::table::ColumnarTable;
use leap_plot::export::{
    padded_bounds, write_scene_file, ChartFrame, ExportFormat, FrameConfig, PlotScene, PlotTheme,
};
use leap_plot::lod::{
    bin_scatter_2d_iter, decimate_line_m4_slices, pack_relative_vertices_iter, pack_rgba_u32,
    render_density_rgba,
};
use serde::Serialize;

const BYTES_PER_MIB: f64 = 1024.0 * 1024.0;
const BYTES_PER_KIB: f64 = 1024.0;
const CSV_WRITE_CHUNK_BYTES: usize = 1 << 20;
const M4_PIXEL_WIDTH: usize = 1600;
const DENSE_WIDTH: u32 = 1200;
const DENSE_HEIGHT: u32 = 800;

const NUMERIC_BASE_NAMES: [&str; 8] = [
    "x", "y", "z", "w", "temp", "pressure", "current", "voltage",
];
const GROUP_LABELS: [&str; 8] = ["G0", "G1", "G2", "G3", "G4", "G5", "G6", "G7"];
const CLUSTER_X: [f64; 8] = [-6.0, -3.5, -1.5, 0.5, 2.5, 4.5, 6.5, 8.5];
const CLUSTER_Y: [f64; 8] = [-4.0, 2.5, -2.0, 4.0, -1.0, 3.0, -3.0, 5.0];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Subcommands under `leap bench`.
#[derive(Debug, Subcommand)]
pub enum BenchCommand {
    /// Generate deterministic multi-million-row CSV and/or Parquet benchmark fixtures.
    Generate {
        /// Number of rows to generate.
        #[arg(long, default_value_t = 1_000_000)]
        rows: usize,
        /// Number of columns to generate (minimum 2).
        #[arg(long, default_value_t = 10)]
        cols: usize,
        /// Optional output path for the deterministic CSV fixture.
        #[arg(long)]
        csv: Option<PathBuf>,
        /// Optional output path for the deterministic Parquet fixture.
        #[arg(long)]
        parquet: Option<PathBuf>,
    },
    /// Execute scale benchmarks and emit structured JSON metrics.
    Run {
        /// Row count to generate if neither --csv nor --parquet is supplied.
        #[arg(long, default_value_t = 100_000)]
        rows: usize,
        /// Optional CSV fixture path to benchmark.
        #[arg(long)]
        csv: Option<PathBuf>,
        /// Optional Parquet fixture path to benchmark.
        #[arg(long)]
        parquet: Option<PathBuf>,
        /// Optional directory for dense PNG and SVG export outputs.
        #[arg(long)]
        export_dir: Option<PathBuf>,
        /// Optional file path to write the structured JSON report alongside stdout.
        #[arg(long)]
        json_out: Option<PathBuf>,
        /// Run only one isolated stage for clean peak-RSS measurement.
        #[arg(long, value_enum, default_value_t = BenchStage::All)]
        only: BenchStage,
    },
}

/// Isolated benchmark stage selector (`--only`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum BenchStage {
    All,
    Csv,
    Parquet,
    Ops,
    Export,
}

impl BenchStage {
    #[must_use]
    const fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Csv => "csv",
            Self::Parquet => "parquet",
            Self::Ops => "ops",
            Self::Export => "export",
        }
    }
}

#[derive(Debug, Serialize)]
struct GenerateSummary {
    rows: usize,
    cols: usize,
    csv_path: Option<String>,
    csv_mb: Option<f64>,
    csv_ms: Option<f64>,
    parquet_path: Option<String>,
    parquet_mb: Option<f64>,
    parquet_ms: Option<f64>,
}

#[derive(Debug, Serialize)]
struct ImportMetrics {
    path: String,
    file_mb: f64,
    time_ms: f64,
    throughput_rows_per_sec: f64,
    table_heap_mb: f64,
    vm_rss_mb: Option<f64>,
    vm_hwm_mb: Option<f64>,
}

#[derive(Debug, Serialize)]
struct RowStatesMetrics {
    time_ms: f64,
    heap_mb: f64,
    selected_after_range: usize,
}

#[derive(Debug, Serialize)]
struct SortMetrics {
    column: String,
    time_ms: f64,
}

#[derive(Debug, Serialize)]
struct FilterMetrics {
    column: String,
    threshold: f64,
    time_ms: f64,
    matched_rows: usize,
}

#[derive(Debug, Serialize)]
struct CellEditMetrics {
    row: usize,
    column: String,
    time_us: f64,
    verified_value: Option<f64>,
}

#[derive(Debug, Serialize)]
struct GpuVertexPackMetrics {
    time_ms: f64,
    vertex_count: usize,
    vram_mb: f64,
}

#[derive(Debug, Serialize)]
struct M4DecimateMetrics {
    pixel_width: usize,
    time_ms: f64,
    output_vertices: usize,
}

#[derive(Debug, Serialize)]
struct Density2dMetrics {
    width: usize,
    height: usize,
    time_ms: f64,
    max_bin_count: u32,
}

#[derive(Debug, Serialize)]
struct DenseExportMetrics {
    width: u32,
    height: u32,
    png_ms: f64,
    png_kb: f64,
    svg_ms: f64,
    svg_kb: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    png_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    svg_path: Option<String>,
}

#[derive(Debug, Serialize)]
struct BenchRunReport {
    rows: usize,
    cols: usize,
    stage: &'static str,
    table_heap_mb: f64,
    process_vm_rss_mb: Option<f64>,
    process_vm_hwm_mb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    csv_import: Option<ImportMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parquet_import: Option<ImportMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    row_states: Option<RowStatesMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sort_numeric: Option<SortMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    filter_numeric: Option<FilterMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cell_edit_o1: Option<CellEditMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_vertex_pack: Option<GpuVertexPackMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    m4_decimate: Option<M4DecimateMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    density_2d: Option<Density2dMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dense_export: Option<DenseExportMetrics>,
}

/// Execute `leap bench <subcommand>`.
pub fn run_bench_command(cmd: BenchCommand) -> Result<String, LeapError> {
    match cmd {
        BenchCommand::Generate {
            rows,
            cols,
            csv,
            parquet,
        } => cmd_generate(rows, cols, csv.as_deref(), parquet.as_deref()),
        BenchCommand::Run {
            rows,
            csv,
            parquet,
            export_dir,
            json_out,
            only,
        } => cmd_run(
            rows,
            csv.as_deref(),
            parquet.as_deref(),
            export_dir.as_deref(),
            json_out.as_deref(),
            only,
        ),
    }
}

/// Read current Linux process `VmRSS` and peak `VmHWM` in MiB from `/proc/self/status`.
///
/// Returns `(None, None)` on non-Linux platforms or if `/proc/self/status` is unavailable.
#[must_use]
pub fn read_linux_memory_mb() -> (Option<f64>, Option<f64>) {
    #[cfg(target_os = "linux")]
    {
        let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
            return (None, None);
        };
        let mut vm_rss_mb = None;
        let mut vm_hwm_mb = None;
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                vm_rss_mb = parse_proc_kb_to_mb(rest);
            } else if let Some(rest) = line.strip_prefix("VmHWM:") {
                vm_hwm_mb = parse_proc_kb_to_mb(rest);
            }
        }
        (vm_rss_mb, vm_hwm_mb)
    }
    #[cfg(not(target_os = "linux"))]
    {
        (None, None)
    }
}

#[cfg(target_os = "linux")]
fn parse_proc_kb_to_mb(rest: &str) -> Option<f64> {
    let kb: f64 = rest.split_whitespace().next()?.parse().ok()?;
    Some(kb / 1024.0)
}

// ---------------------------------------------------------------------------
// Deterministic synthetic data kernel
// ---------------------------------------------------------------------------

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[inline]
fn uniform01(row: u64, salt: u64) -> f64 {
    let bits = splitmix64(row.wrapping_mul(0x517c_c1b7_2722_0a95).wrapping_add(salt));
    ((bits >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
}

#[inline]
fn bell_noise(row: u64, salt: u64) -> f64 {
    let u1 = uniform01(row, salt);
    let u2 = uniform01(row, salt.wrapping_add(0x243f_6a88_85a3_08d3));
    let u3 = uniform01(row, salt.wrapping_add(0x1319_8a2e_0370_7344));
    (u1 + u2 + u3) - 1.5
}

#[inline]
fn row_x(row: usize) -> f64 {
    let grp = row & 7;
    CLUSTER_X[grp] + 1.8 * bell_noise(row as u64, 1)
}

#[inline]
fn row_y(row: usize, x: f64) -> f64 {
    let grp = row & 7;
    CLUSTER_Y[grp] + 0.55 * x + 1.4 * bell_noise(row as u64, 2)
}

#[inline]
fn row_numeric_col(row: usize, col: usize, x: f64, y: f64) -> f64 {
    let r = row as u64;
    let grp = row & 7;
    match col {
        0 => x,
        1 => y,
        2 => (row as f64) * 0.001 + 0.25 * bell_noise(r, 3),
        3 => 0.3 * x - 0.2 * y + bell_noise(r, 4),
        4 => 25.0 + 12.0 * (grp as f64) + 4.5 * bell_noise(r, 5),
        5 => 101.325 + 2.5 * bell_noise(r, 6),
        6 => 5.0 + 0.4 * (grp as f64) + 0.8 * bell_noise(r, 7),
        7 => 3.3 + 0.25 * (grp as f64) + 0.15 * bell_noise(r, 8),
        k => 10.0 * uniform01(r, 100 + k as u64) - 5.0,
    }
}

#[inline]
fn row_group(row: usize) -> &'static str {
    GROUP_LABELS[row & 7]
}

#[inline]
fn row_batch(row: usize) -> i64 {
    ((row / 1000) % 100) as i64
}

fn column_names(cols: usize) -> Vec<String> {
    let mut names = Vec::with_capacity(cols);
    for &base in NUMERIC_BASE_NAMES.iter().take(cols) {
        names.push(base.to_string());
    }
    if cols >= 9 {
        names.push("group".to_string());
    }
    if cols >= 10 {
        names.push("batch".to_string());
    }
    for c in 10..cols {
        names.push(format!("c{c}"));
    }
    names
}

fn ensure_parent_dir(path: &Path) -> Result<(), LeapError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(LeapError::Io)?;
    }
    Ok(())
}

fn file_size_mb(path: &Path) -> Result<f64, LeapError> {
    let len = std::fs::metadata(path).map_err(LeapError::Io)?.len();
    Ok(len as f64 / BYTES_PER_MIB)
}

/// RAII temporary file guard that removes the file on drop.
struct TempFileGuard {
    path: PathBuf,
}

impl TempFileGuard {
    fn new(prefix: &str, ext: &str) -> Self {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "leap-bench-{prefix}-{}-{nanos}-{seq}.{ext}",
            std::process::id()
        ));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// RAII temporary directory guard that removes the directory on drop.
struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Result<Self, LeapError> {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "leap-bench-dir-{prefix}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).map_err(LeapError::Io)?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

// ---------------------------------------------------------------------------
// Fixture writers (CSV + zero-row-alloc Parquet)
// ---------------------------------------------------------------------------

fn write_bench_csv(path: &Path, rows: usize, cols: usize) -> Result<f64, LeapError> {
    let t0 = Instant::now();
    ensure_parent_dir(path)?;
    let mut file = File::create(path).map_err(LeapError::Io)?;
    let names = column_names(cols);
    let mut buf = String::with_capacity(CSV_WRITE_CHUNK_BYTES);

    for (idx, name) in names.iter().enumerate() {
        if idx > 0 {
            buf.push(',');
        }
        buf.push_str(name);
    }
    buf.push('\n');

    for i in 0..rows {
        let x = row_x(i);
        let y = row_y(i, x);
        let _ = write!(buf, "{x:.5},{y:.5}");
        for c in 2..cols {
            if c == 8 {
                buf.push(',');
                buf.push_str(row_group(i));
            } else if c == 9 {
                let _ = write!(buf, ",{}", row_batch(i));
            } else {
                let v = row_numeric_col(i, c, x, y);
                let _ = write!(buf, ",{v:.5}");
            }
        }
        buf.push('\n');

        if buf.len() >= CSV_WRITE_CHUNK_BYTES - 4096 {
            file.write_all(buf.as_bytes()).map_err(LeapError::Io)?;
            buf.clear();
        }
    }

    if !buf.is_empty() {
        file.write_all(buf.as_bytes()).map_err(LeapError::Io)?;
    }
    file.flush().map_err(LeapError::Io)?;
    Ok(t0.elapsed().as_secs_f64() * 1000.0)
}

fn build_bench_columnar_table(rows: usize, cols: usize) -> Result<ColumnarTable, LeapError> {
    if rows == 0 {
        let metas: Vec<ColumnMeta> = column_names(cols)
            .into_iter()
            .enumerate()
            .map(|(c, name)| ColumnMeta {
                name,
                modeling_type: if c == 8 {
                    ModelingType::Nominal
                } else if c == 9 {
                    ModelingType::Ordinal
                } else {
                    ModelingType::Continuous
                },
                units: Units::none(),
                nullable: false,
            })
            .collect();
        return ColumnarTable::from_rows(metas, &[], Vec::new());
    }

    // Seed a ColumnarTable of length `rows` without allocating row-major Vec<Vec<CellValue>>:
    // - cols <= 8: tiny 1-col `row_id` CSV (stripped into `ids` by `from_import_outcome`).
    // - cols == 9: tiny 1-col `group` CSV (Utf8).
    // - cols >= 10: tiny 2-col `group,batch` CSV (Utf8 + Int64).
    let seed = TempFileGuard::new("seed", "csv");
    {
        let mut file = File::create(seed.path()).map_err(LeapError::Io)?;
        let mut buf = String::with_capacity(CSV_WRITE_CHUNK_BYTES);
        if cols <= 8 {
            buf.push_str(ROW_ID_COLUMN);
            buf.push('\n');
            for i in 0..rows {
                let _ = writeln!(buf, "{i}");
                if buf.len() >= CSV_WRITE_CHUNK_BYTES - 1024 {
                    file.write_all(buf.as_bytes()).map_err(LeapError::Io)?;
                    buf.clear();
                }
            }
        } else if cols == 9 {
            buf.push_str("group\n");
            for i in 0..rows {
                buf.push_str(row_group(i));
                buf.push('\n');
                if buf.len() >= CSV_WRITE_CHUNK_BYTES - 1024 {
                    file.write_all(buf.as_bytes()).map_err(LeapError::Io)?;
                    buf.clear();
                }
            }
        } else {
            buf.push_str("group,batch\n");
            for i in 0..rows {
                let _ = writeln!(buf, "{},{}", row_group(i), row_batch(i));
                if buf.len() >= CSV_WRITE_CHUNK_BYTES - 1024 {
                    file.write_all(buf.as_bytes()).map_err(LeapError::Io)?;
                    buf.clear();
                }
            }
        }
        if !buf.is_empty() {
            file.write_all(buf.as_bytes()).map_err(LeapError::Io)?;
        }
        file.flush().map_err(LeapError::Io)?;
    }

    let seed_outcome = import_csv(seed.path())?;
    drop(seed);
    let mut table = ColumnarTable::from_import_outcome(seed_outcome)?;

    // Append numeric columns directly in O(N) via `add_numeric_column`.
    let numeric_count = cols.min(NUMERIC_BASE_NAMES.len());
    let mut xs_buf: Vec<f64> = Vec::with_capacity(rows);
    let mut ys_buf: Vec<f64> = Vec::with_capacity(rows);

    for (c, &col_name) in NUMERIC_BASE_NAMES.iter().enumerate().take(numeric_count) {
        let mut vals: Vec<Option<f64>> = Vec::with_capacity(rows);
        match c {
            0 => {
                for i in 0..rows {
                    let x = row_x(i);
                    xs_buf.push(x);
                    vals.push(Some(x));
                }
            }
            1 => {
                for (i, &x) in xs_buf.iter().enumerate() {
                    let y = row_y(i, x);
                    ys_buf.push(y);
                    vals.push(Some(y));
                }
            }
            _ => {
                for (i, (&x, &y)) in xs_buf.iter().zip(ys_buf.iter()).enumerate() {
                    vals.push(Some(row_numeric_col(i, c, x, y)));
                }
            }
        }
        table.add_numeric_column(
            ColumnMeta {
                name: col_name.to_string(),
                modeling_type: ModelingType::Continuous,
                units: Units::none(),
                nullable: false,
            },
            vals,
        )?;
    }

    // Release temporary x/y caches before any extra c10.. columns.
    drop(xs_buf);
    drop(ys_buf);

    for c in 10..cols {
        let mut vals: Vec<Option<f64>> = Vec::with_capacity(rows);
        for i in 0..rows {
            vals.push(Some(row_numeric_col(i, c, 0.0, 0.0)));
        }
        table.add_numeric_column(
            ColumnMeta {
                name: format!("c{c}"),
                modeling_type: ModelingType::Continuous,
                units: Units::none(),
                nullable: false,
            },
            vals,
        )?;
    }

    Ok(table)
}

fn write_bench_parquet(path: &Path, rows: usize, cols: usize) -> Result<f64, LeapError> {
    let t0 = Instant::now();
    ensure_parent_dir(path)?;
    let table = build_bench_columnar_table(rows, cols)?;
    let batch = table.to_record_batch(ROW_ID_COLUMN)?;
    export_parquet(&batch, path)?;
    Ok(t0.elapsed().as_secs_f64() * 1000.0)
}

// ---------------------------------------------------------------------------
// `leap bench generate`
// ---------------------------------------------------------------------------

fn cmd_generate(
    rows: usize,
    cols: usize,
    csv: Option<&Path>,
    parquet: Option<&Path>,
) -> Result<String, LeapError> {
    if cols < 2 {
        return Err(LeapError::InvalidInput(
            "--cols must be at least 2".to_string(),
        ));
    }
    if csv.is_none() && parquet.is_none() {
        return Err(LeapError::InvalidInput(
            "specify at least one of --csv or --parquet".to_string(),
        ));
    }

    let (csv_path, csv_mb, csv_ms) = if let Some(path) = csv {
        let ms = write_bench_csv(path, rows, cols)?;
        let mb = file_size_mb(path)?;
        (Some(path.display().to_string()), Some(mb), Some(ms))
    } else {
        (None, None, None)
    };

    let (parquet_path, parquet_mb, parquet_ms) = if let Some(path) = parquet {
        let ms = write_bench_parquet(path, rows, cols)?;
        let mb = file_size_mb(path)?;
        (Some(path.display().to_string()), Some(mb), Some(ms))
    } else {
        (None, None, None)
    };

    let summary = GenerateSummary {
        rows,
        cols,
        csv_path,
        csv_mb,
        csv_ms,
        parquet_path,
        parquet_mb,
        parquet_ms,
    };
    let mut json = serde_json::to_string(&summary)
        .map_err(|e| LeapError::Storage(format!("failed to serialize generate summary: {e}")))?;
    json.push('\n');
    Ok(json)
}

// ---------------------------------------------------------------------------
// `leap bench run`
// ---------------------------------------------------------------------------

fn benchmark_csv_import(path: &Path) -> Result<(ColumnarTable, ImportMetrics), LeapError> {
    let file_mb = file_size_mb(path)?;
    let t0 = Instant::now();
    let outcome = import_csv(path)?;
    let table = ColumnarTable::from_import_outcome(outcome)?;
    let elapsed_secs = t0.elapsed().as_secs_f64();
    let time_ms = elapsed_secs * 1000.0;
    let throughput = if elapsed_secs > 0.0 {
        table.row_count() as f64 / elapsed_secs
    } else {
        0.0
    };
    let table_heap_mb = table.estimated_heap_bytes() as f64 / BYTES_PER_MIB;
    let (vm_rss_mb, vm_hwm_mb) = read_linux_memory_mb();
    let metrics = ImportMetrics {
        path: path.display().to_string(),
        file_mb,
        time_ms,
        throughput_rows_per_sec: throughput,
        table_heap_mb,
        vm_rss_mb,
        vm_hwm_mb,
    };
    Ok((table, metrics))
}

fn benchmark_parquet_import(path: &Path) -> Result<(ColumnarTable, ImportMetrics), LeapError> {
    let file_mb = file_size_mb(path)?;
    let t0 = Instant::now();
    let outcome = import_parquet(path)?;
    let table = ColumnarTable::from_import_outcome(outcome)?;
    let elapsed_secs = t0.elapsed().as_secs_f64();
    let time_ms = elapsed_secs * 1000.0;
    let throughput = if elapsed_secs > 0.0 {
        table.row_count() as f64 / elapsed_secs
    } else {
        0.0
    };
    let table_heap_mb = table.estimated_heap_bytes() as f64 / BYTES_PER_MIB;
    let (vm_rss_mb, vm_hwm_mb) = read_linux_memory_mb();
    let metrics = ImportMetrics {
        path: path.display().to_string(),
        file_mb,
        time_ms,
        throughput_rows_per_sec: throughput,
        table_heap_mb,
        vm_rss_mb,
        vm_hwm_mb,
    };
    Ok((table, metrics))
}

fn resolve_xy_columns(table: &ColumnarTable) -> Result<(usize, usize), LeapError> {
    let x_col = table
        .column_index("x")
        .or_else(|| (table.column_count() > 0).then_some(0))
        .ok_or_else(|| LeapError::InvalidInput("benchmark table has no columns".to_string()))?;
    let y_col = table
        .column_index("y")
        .or_else(|| (table.column_count() > 1).then_some(1))
        .ok_or_else(|| {
            LeapError::InvalidInput("benchmark table requires at least 2 columns".to_string())
        })?;
    Ok((x_col, y_col))
}

fn compute_xy_bounds(table: &ColumnarTable, x_col: usize, y_col: usize) -> (f64, f64, f64, f64, usize) {
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    let mut count = 0usize;
    table.for_each_finite_xy(x_col, y_col, None, |_, x, y| {
        if x < x_min {
            x_min = x;
        }
        if x > x_max {
            x_max = x;
        }
        if y < y_min {
            y_min = y;
        }
        if y > y_max {
            y_max = y;
        }
        count += 1;
    });
    if count == 0 {
        (0.0, 1.0, 0.0, 1.0, 0)
    } else {
        (x_min, x_max, y_min, y_max, count)
    }
}

fn benchmark_row_states(n: usize) -> RowStatesMetrics {
    let t0 = Instant::now();
    let mut states = CompactRowStates::new(n);
    let heap_mb = states.estimated_heap_bytes() as f64 / BYTES_PER_MIB;
    let selected_after_range = if n > 0 {
        let range_end = (n / 4).min(n - 1);
        states.select_range(0, range_end);
        let sel_count = black_box(states.selected_count());
        states.invert_selected();
        let _ = black_box(states.selected_count());
        states.exclude_selected();
        let _ = black_box(states.excluded_count());
        states.clear_all();
        sel_count
    } else {
        0
    };
    let time_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let _ = black_box(&states);
    RowStatesMetrics {
        time_ms,
        heap_mb,
        selected_after_range,
    }
}

struct OpsBenchMetrics {
    row_states: RowStatesMetrics,
    sort_numeric: SortMetrics,
    filter_numeric: FilterMetrics,
    cell_edit_o1: CellEditMetrics,
    gpu_vertex_pack: GpuVertexPackMetrics,
    m4_decimate: M4DecimateMetrics,
    density_2d: Density2dMetrics,
}

fn benchmark_ops(table: &ColumnarTable) -> Result<OpsBenchMetrics, LeapError> {
    let n = table.row_count();
    let (x_col, y_col) = resolve_xy_columns(table)?;
    let x_name = table.columns()[x_col].name.clone();

    // 3. CompactRowStates
    let row_states = benchmark_row_states(n);

    // 4. Sort numeric
    let t_sort = Instant::now();
    let sorted = table.sorted_row_indices(x_col, SortOrder::Ascending);
    let sort_ms = t_sort.elapsed().as_secs_f64() * 1000.0;
    let _ = black_box(sorted.len());
    drop(sorted);
    let sort_numeric = SortMetrics {
        column: x_name.clone(),
        time_ms: sort_ms,
    };

    // Bounds for filter midpoint & density binning.
    let (x_min, x_max, y_min, y_max, _finite_count) = compute_xy_bounds(table, x_col, y_col);
    let mid = if x_min.is_finite() && x_max.is_finite() {
        0.5 * (x_min + x_max)
    } else {
        0.0
    };

    // 5. Filter numeric
    let t_filter = Instant::now();
    let matched = table.filter_row_indices_numeric(x_col, |v| v > mid);
    let filter_ms = t_filter.elapsed().as_secs_f64() * 1000.0;
    let matched_rows = black_box(matched.len());
    drop(matched);
    let filter_numeric = FilterMetrics {
        column: x_name.clone(),
        threshold: mid,
        time_ms: filter_ms,
        matched_rows,
    };

    // 7. GPU vertex pack (2-pass bounds via for_each_finite_xy + pack_relative_vertices_iter)
    let default_rgba = pack_rgba_u32(0x4a, 0x7b, 0xbb, 0xd8);
    let t_pack = Instant::now();
    let (bx_min, bx_max, by_min, by_max, finite_n) = compute_xy_bounds(table, x_col, y_col);
    let vbuf = if let (Some(xs), Some(ys)) = (
        table.f64_slice_if_dense(x_col),
        table.f64_slice_if_dense(y_col),
    ) {
        pack_relative_vertices_iter(
            (bx_min, bx_max, by_min, by_max),
            finite_n,
            xs.iter()
                .copied()
                .zip(ys.iter().copied())
                .map(|(x, y)| (x, y, default_rgba)),
        )
    } else {
        pack_relative_vertices_iter(
            (bx_min, bx_max, by_min, by_max),
            finite_n,
            (0..n).filter_map(|i| {
                let x = table.cell_f64(i, x_col)?;
                let y = table.cell_f64(i, y_col)?;
                Some((x, y, default_rgba))
            }),
        )
    };
    let pack_ms = t_pack.elapsed().as_secs_f64() * 1000.0;
    let vertex_count = black_box(vbuf.count);
    let vram_mb = vbuf.bytes.len() as f64 / BYTES_PER_MIB;
    drop(vbuf);
    let gpu_vertex_pack = GpuVertexPackMetrics {
        time_ms: pack_ms,
        vertex_count,
        vram_mb,
    };

    // 8. M4 line decimation (1600 px width)
    let t_m4 = Instant::now();
    let decimated = if let (Some(xs), Some(ys)) = (
        table.f64_slice_if_dense(x_col),
        table.f64_slice_if_dense(y_col),
    ) {
        decimate_line_m4_slices(xs, ys, M4_PIXEL_WIDTH)
    } else {
        let (xs, ys) = table.extract_f64_pair_all(x_col, y_col);
        decimate_line_m4_slices(&xs, &ys, M4_PIXEL_WIDTH)
    };
    let m4_ms = t_m4.elapsed().as_secs_f64() * 1000.0;
    let output_vertices = black_box(decimated.len());
    drop(decimated);
    let m4_decimate = M4DecimateMetrics {
        pixel_width: M4_PIXEL_WIDTH,
        time_ms: m4_ms,
        output_vertices,
    };

    // 9. 2D density binning + RGBA rasterization (1200x800)
    let t_dens = Instant::now();
    let grid = if let (Some(xs), Some(ys)) = (
        table.f64_slice_if_dense(x_col),
        table.f64_slice_if_dense(y_col),
    ) {
        bin_scatter_2d_iter(
            xs.iter()
                .copied()
                .zip(ys.iter().copied())
                .map(|(x, y)| (x, y, false)),
            (x_min, x_max),
            (y_min, y_max),
            DENSE_WIDTH as usize,
            DENSE_HEIGHT as usize,
        )
    } else {
        bin_scatter_2d_iter(
            (0..n).filter_map(|i| {
                let x = table.cell_f64(i, x_col)?;
                let y = table.cell_f64(i, y_col)?;
                Some((x, y, false))
            }),
            (x_min, x_max),
            (y_min, y_max),
            DENSE_WIDTH as usize,
            DENSE_HEIGHT as usize,
        )
    };
    let rgba = render_density_rgba(&grid, false, [0x4a, 0x7b, 0xbb], [0xe3, 0x6b, 0x2c]);
    let density_ms = t_dens.elapsed().as_secs_f64() * 1000.0;
    let _ = black_box(rgba.len());
    let max_bin_count = black_box(grid.max_count);
    drop(rgba);
    let density_2d = Density2dMetrics {
        width: DENSE_WIDTH as usize,
        height: DENSE_HEIGHT as usize,
        time_ms: density_ms,
        max_bin_count,
    };

    // 6. O(1) sparse cell edit (on O(1) Arc-cloned table so the primary table stays unedited)
    let edit_row = n / 2;
    let mut editable = table.clone();
    let (edit_us, verified_value) = if n > 0 {
        let t_edit = Instant::now();
        let _ = editable.set_cell(edit_row, x_col, CellValue::Float(123.456))?;
        let val = black_box(editable.cell_f64(edit_row, x_col));
        let us = t_edit.elapsed().as_secs_f64() * 1_000_000.0;
        (us, val)
    } else {
        (0.0, None)
    };
    let cell_edit_o1 = CellEditMetrics {
        row: edit_row,
        column: x_name,
        time_us: edit_us,
        verified_value,
    };

    Ok(OpsBenchMetrics {
        row_states,
        sort_numeric,
        filter_numeric,
        cell_edit_o1,
        gpu_vertex_pack,
        m4_decimate,
        density_2d,
    })
}

fn build_dense_scatter_scene(
    table: &ColumnarTable,
    x_col: usize,
    y_col: usize,
    x_range: (f64, f64),
    y_range: (f64, f64),
) -> PlotScene {
    let mut scene = PlotScene::new(DENSE_WIDTH, DENSE_HEIGHT, PlotTheme::Light);
    let pal = scene.palette;
    let x_name = &table.columns()[x_col].name;
    let y_name = &table.columns()[y_col].name;
    let frame = ChartFrame::begin(
        &mut scene,
        &FrameConfig {
            x: 0.0,
            y: 0.0,
            w: f64::from(DENSE_WIDTH),
            h: f64::from(DENSE_HEIGHT),
            title: format!("{y_name} vs {x_name} (n={})", table.row_count()),
            x_label: x_name.clone(),
            y_label: y_name.clone(),
            x_range,
            y_range,
            x_categories: None,
            y_categories: None,
            compact: false,
        },
    );
    frame.push_clip(&mut scene);
    if let (Some(xs), Some(ys)) = (
        table.f64_slice_if_dense(x_col),
        table.f64_slice_if_dense(y_col),
    ) {
        frame.draw_dense_scatter_iter(
            &mut scene,
            xs.iter()
                .copied()
                .zip(ys.iter().copied())
                .map(|(x, y)| (x, y, false)),
            pal.primary,
            pal.accent,
        );
    } else {
        let n = table.row_count();
        frame.draw_dense_scatter_iter(
            &mut scene,
            (0..n).filter_map(|i| {
                let x = table.cell_f64(i, x_col)?;
                let y = table.cell_f64(i, y_col)?;
                Some((x, y, false))
            }),
            pal.primary,
            pal.accent,
        );
    }
    frame.pop_clip(&mut scene);
    scene
}

fn benchmark_dense_export(
    table: &ColumnarTable,
    export_dir: Option<&Path>,
) -> Result<DenseExportMetrics, LeapError> {
    let (x_col, y_col) = resolve_xy_columns(table)?;
    let (x_min, x_max, y_min, y_max, finite_n) = compute_xy_bounds(table, x_col, y_col);
    if finite_n == 0 {
        return Err(LeapError::InsufficientData(
            "no finite (x, y) points for dense export benchmark".to_string(),
        ));
    }
    let x_range = padded_bounds([x_min, x_max], 0.04);
    let y_range = padded_bounds([y_min, y_max], 0.06);

    let temp_dir_guard = if export_dir.is_none() {
        Some(TempDirGuard::new("export")?)
    } else {
        None
    };
    let out_dir = export_dir
        .or_else(|| temp_dir_guard.as_ref().map(TempDirGuard::path))
        .expect("export directory resolved");
    std::fs::create_dir_all(out_dir).map_err(LeapError::Io)?;

    let n = table.row_count();
    let png_path = out_dir.join(format!("dense_scatter_{n}.png"));
    let svg_path = out_dir.join(format!("dense_scatter_{n}.svg"));

    // PNG 1200x800 @ 1x
    let t_png = Instant::now();
    let png_scene = build_dense_scatter_scene(table, x_col, y_col, x_range, y_range);
    let png_res = write_scene_file(&png_path, &png_scene, ExportFormat::Png, 1)
        .map_err(|e| LeapError::Storage(format!("dense PNG export failed: {e}")))?;
    let png_ms = t_png.elapsed().as_secs_f64() * 1000.0;
    let png_kb = png_res.bytes as f64 / BYTES_PER_KIB;

    // SVG 1200x800
    let t_svg = Instant::now();
    let svg_scene = build_dense_scatter_scene(table, x_col, y_col, x_range, y_range);
    let svg_res = write_scene_file(&svg_path, &svg_scene, ExportFormat::Svg, 1)
        .map_err(|e| LeapError::Storage(format!("dense SVG export failed: {e}")))?;
    let svg_ms = t_svg.elapsed().as_secs_f64() * 1000.0;
    let svg_kb = svg_res.bytes as f64 / BYTES_PER_KIB;

    let (reported_png, reported_svg) = if export_dir.is_some() {
        (
            Some(png_path.display().to_string()),
            Some(svg_path.display().to_string()),
        )
    } else {
        (None, None)
    };

    Ok(DenseExportMetrics {
        width: DENSE_WIDTH,
        height: DENSE_HEIGHT,
        png_ms,
        png_kb,
        svg_ms,
        svg_kb,
        png_path: reported_png,
        svg_path: reported_svg,
    })
}

fn load_table_for_stage(
    rows: usize,
    csv: Option<&Path>,
    parquet: Option<&Path>,
) -> Result<ColumnarTable, LeapError> {
    if let Some(pq_path) = parquet {
        let outcome = import_parquet(pq_path)?;
        return ColumnarTable::from_import_outcome(outcome);
    }
    if let Some(csv_path) = csv {
        let outcome = import_csv(csv_path)?;
        return ColumnarTable::from_import_outcome(outcome);
    }
    build_bench_columnar_table(rows, 10)
}

fn cmd_run(
    rows: usize,
    csv: Option<&Path>,
    parquet: Option<&Path>,
    export_dir: Option<&Path>,
    json_out: Option<&Path>,
    only: BenchStage,
) -> Result<String, LeapError> {
    let mut temp_csv_guard: Option<TempFileGuard> = None;
    let mut temp_pq_guard: Option<TempFileGuard> = None;

    let mut csv_import = None;
    let mut parquet_import = None;
    let mut row_states = None;
    let mut sort_numeric = None;
    let mut filter_numeric = None;
    let mut cell_edit_o1 = None;
    let mut gpu_vertex_pack = None;
    let mut m4_decimate = None;
    let mut density_2d = None;
    let mut dense_export = None;

    let table: ColumnarTable = match only {
        BenchStage::Csv => {
            let csv_path = if let Some(p) = csv {
                p.to_path_buf()
            } else {
                let g = TempFileGuard::new("auto", "csv");
                write_bench_csv(g.path(), rows, 10)?;
                let p = g.path().to_path_buf();
                temp_csv_guard = Some(g);
                p
            };
            let (t, m) = benchmark_csv_import(&csv_path)?;
            csv_import = Some(m);
            t
        }
        BenchStage::Parquet => {
            let pq_path = if let Some(p) = parquet {
                p.to_path_buf()
            } else {
                let g = TempFileGuard::new("auto", "parquet");
                write_bench_parquet(g.path(), rows, 10)?;
                let p = g.path().to_path_buf();
                temp_pq_guard = Some(g);
                p
            };
            let (t, m) = benchmark_parquet_import(&pq_path)?;
            parquet_import = Some(m);
            t
        }
        BenchStage::Ops => {
            let t = load_table_for_stage(rows, csv, parquet)?;
            let ops = benchmark_ops(&t)?;
            row_states = Some(ops.row_states);
            sort_numeric = Some(ops.sort_numeric);
            filter_numeric = Some(ops.filter_numeric);
            cell_edit_o1 = Some(ops.cell_edit_o1);
            gpu_vertex_pack = Some(ops.gpu_vertex_pack);
            m4_decimate = Some(ops.m4_decimate);
            density_2d = Some(ops.density_2d);
            t
        }
        BenchStage::Export => {
            let t = load_table_for_stage(rows, csv, parquet)?;
            dense_export = Some(benchmark_dense_export(&t, export_dir)?);
            t
        }
        BenchStage::All => {
            let auto_both = csv.is_none() && parquet.is_none();
            let csv_path_opt = if let Some(p) = csv {
                Some(p.to_path_buf())
            } else if auto_both {
                let g = TempFileGuard::new("auto", "csv");
                write_bench_csv(g.path(), rows, 10)?;
                let p = g.path().to_path_buf();
                temp_csv_guard = Some(g);
                Some(p)
            } else {
                None
            };
            let pq_path_opt = if let Some(p) = parquet {
                Some(p.to_path_buf())
            } else if auto_both {
                let g = TempFileGuard::new("auto", "parquet");
                write_bench_parquet(g.path(), rows, 10)?;
                let p = g.path().to_path_buf();
                temp_pq_guard = Some(g);
                Some(p)
            } else {
                None
            };

            let mut active_table: Option<ColumnarTable> = None;
            if let Some(ref p) = csv_path_opt {
                let (t, m) = benchmark_csv_import(p)?;
                csv_import = Some(m);
                active_table = Some(t);
            }
            if let Some(ref p) = pq_path_opt {
                // Drop any prior table before timing Parquet import so heap isn't doubled.
                drop(active_table.take());
                let (t, m) = benchmark_parquet_import(p)?;
                parquet_import = Some(m);
                active_table = Some(t);
            }
            let t = match active_table {
                Some(t) => t,
                None => build_bench_columnar_table(rows, 10)?,
            };

            let ops = benchmark_ops(&t)?;
            row_states = Some(ops.row_states);
            sort_numeric = Some(ops.sort_numeric);
            filter_numeric = Some(ops.filter_numeric);
            cell_edit_o1 = Some(ops.cell_edit_o1);
            gpu_vertex_pack = Some(ops.gpu_vertex_pack);
            m4_decimate = Some(ops.m4_decimate);
            density_2d = Some(ops.density_2d);
            dense_export = Some(benchmark_dense_export(&t, export_dir)?);
            t
        }
    };

    drop(temp_csv_guard);
    drop(temp_pq_guard);

    let (process_vm_rss_mb, process_vm_hwm_mb) = read_linux_memory_mb();
    let report = BenchRunReport {
        rows: table.row_count(),
        cols: table.column_count(),
        stage: only.as_str(),
        table_heap_mb: table.estimated_heap_bytes() as f64 / BYTES_PER_MIB,
        process_vm_rss_mb,
        process_vm_hwm_mb,
        csv_import,
        parquet_import,
        row_states,
        sort_numeric,
        filter_numeric,
        cell_edit_o1,
        gpu_vertex_pack,
        m4_decimate,
        density_2d,
        dense_export,
    };

    let mut json = serde_json::to_string_pretty(&report)
        .map_err(|e| LeapError::Storage(format!("failed to serialize bench report: {e}")))?;
    json.push('\n');

    if let Some(out_path) = json_out {
        ensure_parent_dir(out_path)?;
        std::fs::write(out_path, &json).map_err(LeapError::Io)?;
    }

    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bench_generate_and_run_10k_rows() {
        let dir = tempfile::tempdir().expect("tempdir");
        let csv_path = dir.path().join("bench_10k.csv");
        let pq_path = dir.path().join("bench_10k.parquet");
        let export_dir = dir.path().join("exports");
        let json_out = dir.path().join("report.json");

        // 1. Generate 10k rows x 10 cols (CSV + Parquet).
        let gen_out = run_bench_command(BenchCommand::Generate {
            rows: 10_000,
            cols: 10,
            csv: Some(csv_path.clone()),
            parquet: Some(pq_path.clone()),
        })
        .expect("bench generate should succeed");
        let gen_val: serde_json::Value =
            serde_json::from_str(&gen_out).expect("generate output is valid JSON");
        assert_eq!(gen_val["rows"], 10_000);
        assert_eq!(gen_val["cols"], 10);
        assert!(csv_path.exists());
        assert!(pq_path.exists());
        assert!(gen_val["csv_mb"].as_f64().unwrap() > 0.0);
        assert!(gen_val["parquet_mb"].as_f64().unwrap() > 0.0);

        // 2. Run full benchmark suite against the generated fixtures.
        let run_out = run_bench_command(BenchCommand::Run {
            rows: 10_000,
            csv: Some(csv_path.clone()),
            parquet: Some(pq_path.clone()),
            export_dir: Some(export_dir.clone()),
            json_out: Some(json_out.clone()),
            only: BenchStage::All,
        })
        .expect("bench run all should succeed");
        let val: serde_json::Value =
            serde_json::from_str(&run_out).expect("run output is valid JSON");
        assert_eq!(val["rows"], 10_000);
        assert_eq!(val["cols"], 10);
        assert_eq!(val["stage"], "all");
        assert!(val["csv_import"]["time_ms"].as_f64().unwrap() >= 0.0);
        assert!(val["parquet_import"]["time_ms"].as_f64().unwrap() >= 0.0);
        assert_eq!(val["row_states"]["selected_after_range"], 2_501);
        assert!(val["sort_numeric"]["time_ms"].as_f64().unwrap() >= 0.0);
        assert!(val["filter_numeric"]["matched_rows"].as_u64().unwrap() > 0);
        assert_eq!(val["cell_edit_o1"]["verified_value"], 123.456);
        assert_eq!(val["gpu_vertex_pack"]["vertex_count"], 10_000);
        assert!(val["m4_decimate"]["output_vertices"].as_u64().unwrap() <= (M4_PIXEL_WIDTH * 4) as u64);
        assert!(val["density_2d"]["max_bin_count"].as_u64().unwrap() >= 1);
        assert!(val["dense_export"]["png_kb"].as_f64().unwrap() > 0.0);
        assert!(val["dense_export"]["svg_kb"].as_f64().unwrap() > 0.0);
        assert!(export_dir.join("dense_scatter_10000.png").exists());
        assert!(export_dir.join("dense_scatter_10000.svg").exists());
        assert!(json_out.exists());

        // 3. Isolated stages work independently.
        for stage in [
            BenchStage::Csv,
            BenchStage::Parquet,
            BenchStage::Ops,
            BenchStage::Export,
        ] {
            let out = run_bench_command(BenchCommand::Run {
                rows: 10_000,
                csv: Some(csv_path.clone()),
                parquet: Some(pq_path.clone()),
                export_dir: None,
                json_out: None,
                only: stage,
            })
            .expect("isolated stage should succeed");
            let v: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
            assert_eq!(v["stage"], stage.as_str());
            assert_eq!(v["rows"], 10_000);
        }
    }

    #[test]
    fn bench_generate_rejects_invalid_args() {
        let dir = tempfile::tempdir().expect("tempdir");
        let csv = dir.path().join("bad.csv");
        assert!(run_bench_command(BenchCommand::Generate {
            rows: 100,
            cols: 1,
            csv: Some(csv),
            parquet: None,
        })
        .is_err());
        assert!(run_bench_command(BenchCommand::Generate {
            rows: 100,
            cols: 4,
            csv: None,
            parquet: None,
        })
        .is_err());
    }

    #[test]
    fn bench_generate_extra_cols_and_minimal_cols() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pq_min = dir.path().join("min2.parquet");
        let pq_wide = dir.path().join("wide12.parquet");

        run_bench_command(BenchCommand::Generate {
            rows: 128,
            cols: 2,
            csv: None,
            parquet: Some(pq_min.clone()),
        })
        .expect("2-col parquet");
        let t_min = ColumnarTable::from_import_outcome(import_parquet(&pq_min).unwrap()).unwrap();
        assert_eq!(t_min.row_count(), 128);
        assert_eq!(t_min.column_count(), 2);
        assert_eq!(t_min.columns()[0].name, "x");
        assert_eq!(t_min.columns()[1].name, "y");

        run_bench_command(BenchCommand::Generate {
            rows: 128,
            cols: 12,
            csv: None,
            parquet: Some(pq_wide.clone()),
        })
        .expect("12-col parquet");
        let t_wide =
            ColumnarTable::from_import_outcome(import_parquet(&pq_wide).unwrap()).unwrap();
        assert_eq!(t_wide.row_count(), 128);
        assert_eq!(t_wide.column_count(), 12);
        assert!(t_wide.column_index("c10").is_some());
        assert!(t_wide.column_index("c11").is_some());
        assert!(t_wide.column_index("group").is_some());
        assert!(t_wide.column_index("batch").is_some());
    }
}
