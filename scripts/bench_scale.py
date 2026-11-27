#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Copyright (C) 2026 LEAP Contributors
#
# This program is free software: you can redistribute it and/or modify
# it under the terms of the GNU General Public License as published by
# the Free Software Foundation, either version 3 of the License, or
# (at your option) any later version.
"""Reusable scale benchmark orchestrator and Markdown report generator for LEAP.

Runs deterministic fixture generation, isolated CLI stage benchmarks (with exact
subprocess Peak RSS via os.wait4 + /proc/<pid>/status VmHWM polling), and optional
live `leap-desktop` GPU frame benchmarks across configurable row scales.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_SCALES = [100_000, 1_000_000, 10_000_000]
DEFAULT_COLS = 10
DEFAULT_WORKDIR = Path("/tmp/leap-scale-bench")
DEFAULT_GUI_FRAMES = 60


def format_scale_label(n: int) -> str:
    if n >= 1_000_000 and n % 1_000_000 == 0:
        return f"{n // 1_000_000}M"
    if n >= 1_000 and n % 1_000 == 0:
        return f"{n // 1_000}k"
    return f"{n:,}"


def fmt_num(val: Any, decimals: int = 2, suffix: str = "") -> str:
    if val is None:
        return "—"
    try:
        return f"{float(val):.{decimals}f}{suffix}"
    except (TypeError, ValueError):
        return "—"


def read_proc_vm_hwm_mb(pid: int) -> float | None:
    status_path = Path(f"/proc/{pid}/status")
    try:
        text = status_path.read_text(encoding="utf-8", errors="ignore")
    except OSError:
        return None
    for line in text.splitlines():
        if line.startswith("VmHWM:"):
            parts = line.split()
            if len(parts) >= 2:
                try:
                    return float(parts[1]) / 1024.0
                except ValueError:
                    return None
    return None


def rusage_maxrss_to_mb(ru_maxrss: int) -> float:
    # On Linux ru_maxrss is in KiB; on macOS it is in bytes.
    if sys.platform == "darwin":
        return float(ru_maxrss) / (1024.0 * 1024.0)
    return float(ru_maxrss) / 1024.0


def run_measured_subprocess(
    cmd: list[str],
    *,
    env: dict[str, str] | None = None,
    timeout: float | None = None,
    cwd: Path | None = None,
) -> dict[str, Any]:
    """Run a subprocess in isolation, returning exit code, stdout, stderr, wall_ms, and peak_rss_mb."""
    with (
        tempfile.TemporaryFile(mode="w+t", encoding="utf-8", errors="replace") as out_f,
        tempfile.TemporaryFile(mode="w+t", encoding="utf-8", errors="replace") as err_f,
    ):
        t0 = time.perf_counter()
        proc = subprocess.Popen(
            cmd,
            stdout=out_f,
            stderr=err_f,
            env=env,
            cwd=str(cwd) if cwd is not None else None,
        )

        stop_event = threading.Event()
        peak_hwm = [0.0]

        def poll_proc() -> None:
            while not stop_event.is_set():
                hwm = read_proc_vm_hwm_mb(proc.pid)
                if hwm is not None and hwm > peak_hwm[0]:
                    peak_hwm[0] = hwm
                stop_event.wait(0.01)

        poller: threading.Thread | None = None
        if sys.platform.startswith("linux"):
            poller = threading.Thread(target=poll_proc, daemon=True)
            poller.start()

        timed_out = False
        ru_maxrss_mb: float | None = None
        returncode = -1

        try:
            if hasattr(os, "wait4"):
                deadline = (t0 + timeout) if timeout is not None else None
                while True:
                    if deadline is None:
                        _, status, rusage = os.wait4(proc.pid, 0)
                        returncode = os.waitstatus_to_exitcode(status)
                        ru_maxrss_mb = rusage_maxrss_to_mb(rusage.ru_maxrss)
                        break
                    pid_done, status, rusage = os.wait4(proc.pid, os.WNOHANG)
                    if pid_done == proc.pid:
                        returncode = os.waitstatus_to_exitcode(status)
                        ru_maxrss_mb = rusage_maxrss_to_mb(rusage.ru_maxrss)
                        break
                    if time.perf_counter() >= deadline:
                        timed_out = True
                        proc.kill()
                        _, status, rusage = os.wait4(proc.pid, 0)
                        returncode = os.waitstatus_to_exitcode(status)
                        ru_maxrss_mb = rusage_maxrss_to_mb(rusage.ru_maxrss)
                        break
                    time.sleep(0.01)
                proc.returncode = returncode
            else:
                try:
                    returncode = proc.wait(timeout=timeout)
                except subprocess.TimeoutExpired:
                    timed_out = True
                    proc.kill()
                    returncode = proc.wait()
        finally:
            stop_event.set()
            if poller is not None:
                poller.join(timeout=0.5)

        wall_ms = (time.perf_counter() - t0) * 1000.0
        out_f.seek(0)
        err_f.seek(0)
        stdout = out_f.read()
        stderr = err_f.read()

    candidates = [v for v in (peak_hwm[0] if peak_hwm[0] > 0.0 else None, ru_maxrss_mb) if v is not None]
    peak_rss_mb = max(candidates) if candidates else None
    return {
        "returncode": returncode,
        "timed_out": timed_out,
        "wall_ms": wall_ms,
        "peak_rss_mb": peak_rss_mb,
        "stdout": stdout,
        "stderr": stderr,
    }


def detect_system_info() -> dict[str, Any]:
    info: dict[str, Any] = {
        "timestamp_utc": dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "platform": platform.platform(),
        "machine": platform.machine(),
        "cpu_count": os.cpu_count(),
        "cpu_model": platform.processor() or "unknown",
        "ram_gb": None,
        "gpu": None,
        "git_commit": None,
    }
    cpuinfo = Path("/proc/cpuinfo")
    if cpuinfo.exists():
        try:
            for line in cpuinfo.read_text(encoding="utf-8", errors="ignore").splitlines():
                if line.lower().startswith("model name"):
                    info["cpu_model"] = line.split(":", 1)[1].strip()
                    break
        except OSError:
            pass
    meminfo = Path("/proc/meminfo")
    if meminfo.exists():
        try:
            for line in meminfo.read_text(encoding="utf-8", errors="ignore").splitlines():
                if line.startswith("MemTotal:"):
                    kb = float(line.split()[1])
                    info["ram_gb"] = round(kb / (1024.0 * 1024.0), 1)
                    break
        except (OSError, ValueError):
            pass
    if shutil.which("git"):
        try:
            rev = subprocess.check_output(
                ["git", "rev-parse", "--short", "HEAD"],
                cwd=str(REPO_ROOT),
                stderr=subprocess.DEVNULL,
                text=True,
                timeout=5,
            ).strip()
            info["git_commit"] = rev
        except (subprocess.SubprocessError, OSError):
            pass
    if shutil.which("lspci"):
        try:
            out = subprocess.check_output(["lspci"], stderr=subprocess.DEVNULL, text=True, timeout=5)
            for line in out.splitlines():
                if "VGA compatible controller" in line or "3D controller" in line:
                    info["gpu"] = line.split(":", 2)[-1].strip()
                    break
        except (subprocess.SubprocessError, OSError):
            pass
    return info


def build_binaries(no_gui: bool) -> None:
    cmd = ["cargo", "build", "--release", "--offline", "--locked", "-p", "leap-cli"]
    if not no_gui:
        cmd.extend(["-p", "leap-app"])
    print(f"[bench_scale] building release binaries: {' '.join(cmd)}", file=sys.stderr)
    res = subprocess.run(cmd, cwd=str(REPO_ROOT), check=False)
    if res.returncode != 0:
        raise RuntimeError(f"cargo build failed with exit code {res.returncode}")


def ensure_fixtures(
    leap_bin: Path,
    workdir: Path,
    rows: int,
    cols: int,
) -> dict[str, Any]:
    workdir.mkdir(parents=True, exist_ok=True)
    csv_path = workdir / f"bench_{rows}.csv"
    pq_path = workdir / f"bench_{rows}.parquet"
    stamp_path = workdir / f"bench_{rows}.meta.json"

    need_gen = True
    if csv_path.exists() and pq_path.exists() and stamp_path.exists():
        try:
            meta = json.loads(stamp_path.read_text(encoding="utf-8"))
            if (
                meta.get("rows") == rows
                and meta.get("cols") == cols
                and csv_path.stat().st_size > 0
                and pq_path.stat().st_size > 0
            ):
                need_gen = False
        except (OSError, json.JSONDecodeError):
            need_gen = True

    gen_summary: dict[str, Any] = {}
    if need_gen:
        print(f"[bench_scale] generating fixtures for rows={rows:,} cols={cols}...", file=sys.stderr)
        res = run_measured_subprocess(
            [
                str(leap_bin),
                "bench",
                "generate",
                "--rows",
                str(rows),
                "--cols",
                str(cols),
                "--csv",
                str(csv_path),
                "--parquet",
                str(pq_path),
            ]
        )
        if res["returncode"] != 0:
            raise RuntimeError(
                f"leap bench generate failed (code {res['returncode']}): {res['stderr'].strip()}"
            )
        gen_summary = json.loads(res["stdout"])
        stamp_path.write_text(
            json.dumps({"rows": rows, "cols": cols, "generated": gen_summary}, indent=2) + "\n",
            encoding="utf-8",
        )

    return {
        "csv_path": str(csv_path),
        "parquet_path": str(pq_path),
        "csv_mb": csv_path.stat().st_size / (1024.0 * 1024.0),
        "parquet_mb": pq_path.stat().st_size / (1024.0 * 1024.0),
        "generate": gen_summary or None,
    }


def run_cli_stage(
    leap_bin: Path,
    *,
    rows: int,
    stage: str,
    csv_path: str | None = None,
    parquet_path: str | None = None,
    export_dir: Path | None = None,
) -> tuple[dict[str, Any], float | None]:
    cmd = [str(leap_bin), "bench", "run", "--rows", str(rows), "--only", stage]
    if csv_path is not None:
        cmd.extend(["--csv", csv_path])
    if parquet_path is not None:
        cmd.extend(["--parquet", parquet_path])
    if export_dir is not None:
        cmd.extend(["--export-dir", str(export_dir)])

    res = run_measured_subprocess(cmd)
    if res["returncode"] != 0:
        raise RuntimeError(
            f"leap bench run --only {stage} failed (code {res['returncode']}): {res['stderr'].strip()}"
        )
    payload = json.loads(res["stdout"])
    # Reconcile subprocess Peak RSS (wait4 + /proc VmHWM) with self-reported VmHWM.
    self_hwm = payload.get("process_vm_hwm_mb")
    peak_candidates = [v for v in (res["peak_rss_mb"], self_hwm) if isinstance(v, (int, float))]
    peak_rss_mb = max(peak_candidates) if peak_candidates else None
    return payload, peak_rss_mb


def run_gui_gpu_benchmark(
    desktop_bin: Path,
    *,
    workdir: Path,
    rows: int,
    parquet_path: str,
    gui_frames: int,
    no_gui: bool,
) -> dict[str, Any]:
    if no_gui:
        return {"skipped": True, "reason": "--no-gui specified"}
    if not desktop_bin.exists():
        return {"skipped": True, "reason": f"binary not found: {desktop_bin}"}
    if sys.platform.startswith("linux") and not (
        os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY")
    ):
        return {"skipped": True, "reason": "no DISPLAY or WAYLAND_DISPLAY in environment"}

    scenario_path = workdir / f"gpu_bench_{rows}.scenario.json"
    out_json_path = workdir / f"gpu_bench_{rows}.out.json"
    if out_json_path.exists():
        out_json_path.unlink()

    scenario = {
        "name": f"gpu_bench_{rows}",
        "steps": [
            {
                "action": "set_graph_builder",
                "open": True,
                "x": "x",
                "y": "y",
                "layer": "scatter",
            },
            {"action": "wait_frames", "count": 5},
            {
                "action": "bench_plot_frames",
                "count": gui_frames,
                "pan_zoom": True,
                "out_path": str(out_json_path),
            },
            {"action": "quit"},
        ],
    }
    scenario_path.write_text(json.dumps(scenario, indent=2) + "\n", encoding="utf-8")

    gui_env = os.environ.copy()
    if sys.platform.startswith("linux") and gui_env.get("DISPLAY"):
        # X11/XWayland + --no-vsync drives real hardware OpenGL even when Wayland
        # monitors are in DPMS sleep and measures uncapped GPU frame rates.
        gui_env.setdefault("WINIT_UNIX_BACKEND", "x11")

    res = run_measured_subprocess(
        [str(desktop_bin), "--no-vsync", "--open", parquet_path, "--script", str(scenario_path)],
        env=gui_env,
        timeout=180.0,
    )
    if res["timed_out"]:
        return {
            "skipped": True,
            "reason": "leap-desktop timed out after 180s",
            "desktop_peak_rss_mb": res["peak_rss_mb"],
        }
    if res["returncode"] != 0 or not out_json_path.exists():
        err_line = (res["stderr"].strip().splitlines() or ["no output file produced"])[-1]
        return {
            "skipped": True,
            "reason": f"leap-desktop exited {res['returncode']}: {err_line}",
            "desktop_peak_rss_mb": res["peak_rss_mb"],
        }

    raw = json.loads(out_json_path.read_text(encoding="utf-8"))
    gpu_tel = raw.get("gpu_telemetry") if isinstance(raw.get("gpu_telemetry"), dict) else {}

    def pick(*keys: str) -> Any:
        for k in keys:
            if k in raw and raw[k] is not None:
                return raw[k]
            if k in gpu_tel and gpu_tel[k] is not None:
                return gpu_tel[k]
        return None

    vram_mb = pick("vram_mb", "gpu_vram_mb")
    if vram_mb is None:
        vram_bytes = pick("vram_bytes", "gpu_vram_bytes")
        if isinstance(vram_bytes, (int, float)):
            vram_mb = float(vram_bytes) / (1024.0 * 1024.0)

    open_upload_ms = pick(
        "open_upload_ms",
        "last_upload_ms",
        "upload_ms",
        "gpu_upload_ms",
        "first_upload_ms",
    )
    if open_upload_ms is None:
        open_ms = pick("open_ms", "import_ms")
        upload_ms = pick("pack_and_upload_ms", "vbo_upload_ms")
        if isinstance(open_ms, (int, float)) and isinstance(upload_ms, (int, float)):
            open_upload_ms = float(open_ms) + float(upload_ms)

    p50_ms = pick("p50_ms", "frame_p50_ms", "median_frame_ms")
    p95_ms = pick("p95_ms", "frame_p95_ms")
    p99_ms = pick("p99_ms", "frame_p99_ms")
    fps = pick("fps", "mean_fps", "effective_fps")
    if fps is None and isinstance(p50_ms, (int, float)) and p50_ms > 0:
        fps = 1000.0 / float(p50_ms)
    backend = pick("gl_renderer", "backend", "gpu_backend", "renderer")
    gpu_active = pick("gpu_active")
    uploads_during_bench = pick("uploads_during_bench")
    last_draw_ms = pick("last_draw_ms")
    vm_rss_mb = pick("vm_rss_mb")

    return {
        "skipped": False,
        "frames": pick("frames", "frame_count") or gui_frames,
        "open_upload_ms": open_upload_ms,
        "last_draw_ms": last_draw_ms,
        "vram_mb": vram_mb,
        "gpu_active": gpu_active,
        "uploads_during_bench": uploads_during_bench,
        "desktop_rss_mb": vm_rss_mb,
        "desktop_peak_rss_mb": max(
            v for v in (res["peak_rss_mb"], pick("vm_hwm_mb")) if isinstance(v, (int, float))
        ) if any(isinstance(v, (int, float)) for v in (res["peak_rss_mb"], pick("vm_hwm_mb"))) else None,
        "wall_ms": res["wall_ms"],
        "p50_ms": p50_ms,
        "p95_ms": p95_ms,
        "p99_ms": p99_ms,
        "fps": fps,
        "backend": backend,
        "raw": raw,
    }


def benchmark_scale(
    leap_bin: Path,
    desktop_bin: Path,
    *,
    workdir: Path,
    rows: int,
    cols: int,
    gui_frames: int,
    no_gui: bool,
) -> dict[str, Any]:
    fixtures = ensure_fixtures(leap_bin, workdir, rows, cols)
    csv_path = fixtures["csv_path"]
    pq_path = fixtures["parquet_path"]
    export_dir = workdir / "exports"

    print(f"[bench_scale] [{format_scale_label(rows)}] running isolated CSV import...", file=sys.stderr)
    csv_payload, csv_peak_rss = run_cli_stage(leap_bin, rows=rows, stage="csv", csv_path=csv_path)

    print(f"[bench_scale] [{format_scale_label(rows)}] running isolated Parquet import...", file=sys.stderr)
    pq_payload, pq_peak_rss = run_cli_stage(leap_bin, rows=rows, stage="parquet", parquet_path=pq_path)

    print(f"[bench_scale] [{format_scale_label(rows)}] running isolated core ops...", file=sys.stderr)
    ops_payload, ops_peak_rss = run_cli_stage(leap_bin, rows=rows, stage="ops", parquet_path=pq_path)

    print(f"[bench_scale] [{format_scale_label(rows)}] running isolated dense export...", file=sys.stderr)
    export_payload, export_peak_rss = run_cli_stage(
        leap_bin,
        rows=rows,
        stage="export",
        parquet_path=pq_path,
        export_dir=export_dir,
    )

    print(f"[bench_scale] [{format_scale_label(rows)}] running live leap-desktop GPU bench...", file=sys.stderr)
    gui_metrics = run_gui_gpu_benchmark(
        desktop_bin,
        workdir=workdir,
        rows=rows,
        parquet_path=pq_path,
        gui_frames=gui_frames,
        no_gui=no_gui,
    )

    csv_imp = csv_payload.get("csv_import") or {}
    pq_imp = pq_payload.get("parquet_import") or {}
    row_states = ops_payload.get("row_states") or {}
    sort_m = ops_payload.get("sort_numeric") or {}
    filter_m = ops_payload.get("filter_numeric") or {}
    edit_m = ops_payload.get("cell_edit_o1") or {}
    pack_m = ops_payload.get("gpu_vertex_pack") or {}
    m4_m = ops_payload.get("m4_decimate") or {}
    dens_m = ops_payload.get("density_2d") or {}
    exp_m = export_payload.get("dense_export") or {}

    return {
        "rows": rows,
        "label": format_scale_label(rows),
        "cols": cols,
        "files": {
            "csv_mb": fixtures["csv_mb"],
            "parquet_mb": fixtures["parquet_mb"],
        },
        "csv_import": {
            **csv_imp,
            "peak_rss_mb": csv_peak_rss,
        },
        "parquet_import": {
            **pq_imp,
            "peak_rss_mb": pq_peak_rss,
        },
        "resident_table_mb": pq_payload.get("table_heap_mb"),
        "ops_peak_rss_mb": ops_peak_rss,
        "export_peak_rss_mb": export_peak_rss,
        "row_states": row_states,
        "sort_numeric": sort_m,
        "filter_numeric": filter_m,
        "cell_edit_o1": edit_m,
        "gpu_vertex_pack": pack_m,
        "m4_decimate": m4_m,
        "density_2d": dens_m,
        "dense_export": exp_m,
        "gui_gpu": gui_metrics,
    }


def extract_metric(entry: dict[str, Any], path: tuple[str, ...]) -> float | None:
    cur: Any = entry
    for key in path:
        if not isinstance(cur, dict) or key not in cur:
            return None
        cur = cur[key]
    if isinstance(cur, (int, float)):
        return float(cur)
    return None


def render_comparison_table(
    current_results: list[dict[str, Any]],
    baseline_doc: dict[str, Any],
) -> list[str]:
    base_list = baseline_doc.get("results")
    if not isinstance(base_list, list):
        return []
    base_by_rows = {int(r["rows"]): r for r in base_list if isinstance(r, dict) and "rows" in r}
    metrics_spec: list[tuple[str, tuple[str, ...], str, str]] = [
        ("CSV Import (ms)", ("csv_import", "time_ms"), "ms", "faster"),
        ("CSV Peak RSS (MB)", ("csv_import", "peak_rss_mb"), "MB", "less RAM"),
        ("Parquet Import (ms)", ("parquet_import", "time_ms"), "ms", "faster"),
        ("Parquet Peak RSS (MB)", ("parquet_import", "peak_rss_mb"), "MB", "less RAM"),
        ("Resident Table (MB)", ("resident_table_mb",), "MB", "less RAM"),
        ("Row-State Bitset (MB)", ("row_states", "heap_mb"), "MB", "less RAM"),
        ("Sort Numeric (ms)", ("sort_numeric", "time_ms"), "ms", "faster"),
        ("Filter Numeric (ms)", ("filter_numeric", "time_ms"), "ms", "faster"),
        ("Dense PNG Export (ms)", ("dense_export", "png_ms"), "ms", "faster"),
        ("Dense SVG Export (ms)", ("dense_export", "svg_ms"), "ms", "faster"),
        ("Desktop Peak RSS (MB)", ("gui_gpu", "desktop_peak_rss_mb"), "MB", "less RAM"),
        ("Desktop Frame p50 (ms)", ("gui_gpu", "p50_ms"), "ms", "faster"),
    ]

    lines = [
        "## Before vs After Comparison",
        "",
        "| Scale | Metric | Baseline | Current | Ratio | Reduction |",
        "|---:|---|---:|---:|---:|---:|",
    ]
    any_rows = False
    for cur in current_results:
        base = base_by_rows.get(int(cur["rows"]))
        if base is None:
            continue
        label = cur["label"]
        for name, path, unit, verb in metrics_spec:
            b_val = extract_metric(base, path)
            c_val = extract_metric(cur, path)
            if b_val is None or c_val is None or b_val <= 0 or c_val <= 0:
                continue
            any_rows = True
            ratio = b_val / c_val
            reduction_pct = (1.0 - (c_val / b_val)) * 100.0
            lines.append(
                f"| {label} | {name} | {b_val:.2f} {unit} | {c_val:.2f} {unit} "
                f"| {ratio:.2f}x {verb} | {reduction_pct:+.1f}% |"
            )
    if not any_rows:
        return []
    lines.append("")
    return lines


def render_markdown(
    report: dict[str, Any],
    baseline_doc: dict[str, Any] | None = None,
) -> str:
    sys_info = report["system"]
    results: list[dict[str, Any]] = report["results"]

    lines: list[str] = [
        "# LEAP Scale Benchmark Report",
        "",
        f"- **Timestamp (UTC):** {sys_info.get('timestamp_utc')}",
        f"- **Git Commit:** `{sys_info.get('git_commit') or 'unknown'}`",
        f"- **Host:** {sys_info.get('platform')} ({sys_info.get('cpu_model')}, {sys_info.get('cpu_count')} threads, {sys_info.get('ram_gb') or '?'} GiB RAM)",
    ]
    if sys_info.get("gpu"):
        lines.append(f"- **GPU:** {sys_info['gpu']}")
    lines.extend(
        [
            f"- **Columns:** {report['cols']}",
            "",
            "## 1. Ingestion & Memory Footprint",
            "",
            "| Scale | CSV (MB) | Parquet (MB) | CSV Import (ms) | CSV Peak RSS (MB) | Parquet Import (ms) | Parquet Peak RSS (MB) | Resident Table (MB) | Row-State Bitset (MB) |",
            "|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
        ]
    )
    for r in results:
        lines.append(
            "| {scale} | {csv_mb} | {pq_mb} | {csv_ms} | {csv_rss} | {pq_ms} | {pq_rss} | {res_mb} | {rs_mb} |".format(
                scale=r["label"],
                csv_mb=fmt_num(r["files"].get("csv_mb"), 2),
                pq_mb=fmt_num(r["files"].get("parquet_mb"), 2),
                csv_ms=fmt_num(r["csv_import"].get("time_ms"), 1),
                csv_rss=fmt_num(r["csv_import"].get("peak_rss_mb"), 1),
                pq_ms=fmt_num(r["parquet_import"].get("time_ms"), 1),
                pq_rss=fmt_num(r["parquet_import"].get("peak_rss_mb"), 1),
                res_mb=fmt_num(r.get("resident_table_mb"), 2),
                rs_mb=fmt_num(r["row_states"].get("heap_mb"), 3),
            )
        )

    lines.extend(
        [
            "",
            "## 2. Table Operations, LOD & Dense Export",
            "",
            "| Scale | Sort (ms) | Filter (ms) | O(1) Cell Edit (us) | GPU Vertex Pack (ms) | M4 Line Decim (ms) | 2D Density (ms) | Dense PNG (ms / KB) | Dense SVG (ms / KB) |",
            "|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
        ]
    )
    for r in results:
        de = r["dense_export"]
        png_cell = f"{fmt_num(de.get('png_ms'), 1)} / {fmt_num(de.get('png_kb'), 1)}"
        svg_cell = f"{fmt_num(de.get('svg_ms'), 1)} / {fmt_num(de.get('svg_kb'), 1)}"
        lines.append(
            "| {scale} | {sort_ms} | {filt_ms} | {edit_us} | {pack_ms} | {m4_ms} | {dens_ms} | {png} | {svg} |".format(
                scale=r["label"],
                sort_ms=fmt_num(r["sort_numeric"].get("time_ms"), 2),
                filt_ms=fmt_num(r["filter_numeric"].get("time_ms"), 2),
                edit_us=fmt_num(r["cell_edit_o1"].get("time_us"), 2),
                pack_ms=fmt_num(r["gpu_vertex_pack"].get("time_ms"), 2),
                m4_ms=fmt_num(r["m4_decimate"].get("time_ms"), 2),
                dens_ms=fmt_num(r["density_2d"].get("time_ms"), 2),
                png=png_cell,
                svg=svg_cell,
            )
        )

    lines.extend(
        [
            "",
            "## 3. Live Desktop GPU Plot (`leap-desktop`)",
            "",
            "| Scale | Open+Upload (ms) | VRAM (MB) | Desktop Peak RSS (MB) | p50 (ms) | p95 (ms) | p99 (ms) | FPS | GPU Backend |",
            "|---:|---:|---:|---:|---:|---:|---:|---:|---|",
        ]
    )
    for r in results:
        g = r["gui_gpu"]
        if g.get("skipped"):
            reason = g.get("reason") or "skipped"
            lines.append(
                f"| {r['label']} | — | — | {fmt_num(g.get('desktop_peak_rss_mb'), 1)} | — | — | — | — | skipped ({reason}) |"
            )
        else:
            lines.append(
                "| {scale} | {up} | {vram} | {rss} | {p50} | {p95} | {p99} | {fps} | {backend} |".format(
                    scale=r["label"],
                    up=fmt_num(g.get("open_upload_ms"), 1),
                    vram=fmt_num(g.get("vram_mb"), 2),
                    rss=fmt_num(g.get("desktop_peak_rss_mb"), 1),
                    p50=fmt_num(g.get("p50_ms"), 2),
                    p95=fmt_num(g.get("p95_ms"), 2),
                    p99=fmt_num(g.get("p99_ms"), 2),
                    fps=fmt_num(g.get("fps"), 1),
                    backend=g.get("backend") or "unknown",
                )
            )
    lines.append("")

    if baseline_doc is not None:
        lines.extend(render_comparison_table(results, baseline_doc))

    return "\n".join(lines)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Run LEAP scale benchmarks and emit JSON + Markdown tables.",
    )
    parser.add_argument(
        "--scales",
        nargs="+",
        type=int,
        default=list(DEFAULT_SCALES),
        metavar="N",
        help="Row counts to benchmark (default: 100000 1000000 10000000).",
    )
    parser.add_argument(
        "--cols",
        type=int,
        default=DEFAULT_COLS,
        help="Number of columns per fixture (default: 10, minimum: 2).",
    )
    parser.add_argument(
        "--workdir",
        type=Path,
        default=DEFAULT_WORKDIR,
        help="Fixture cache and scratch directory (default: /tmp/leap-scale-bench).",
    )
    parser.add_argument(
        "--no-build",
        action="store_true",
        help="Skip `cargo build --release --offline --locked`.",
    )
    parser.add_argument(
        "--no-gui",
        action="store_true",
        help="Skip live `leap-desktop` GPU frame benchmark (e.g. headless CI).",
    )
    parser.add_argument(
        "--gui-frames",
        type=int,
        default=DEFAULT_GUI_FRAMES,
        help="Number of GPU frames to benchmark per scale (default: 60).",
    )
    parser.add_argument(
        "--compare-baseline",
        type=Path,
        default=None,
        help="Optional baseline JSON report for Before/After speedup and RAM reduction ratios.",
    )
    parser.add_argument(
        "--json-out",
        type=Path,
        default=None,
        help="Write full structured JSON results to PATH.",
    )
    parser.add_argument(
        "--md-out",
        type=Path,
        default=None,
        help="Write formatted Markdown metrics report to PATH.",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    if args.cols < 2:
        print("error: --cols must be at least 2", file=sys.stderr)
        return 2
    if any(n <= 0 for n in args.scales):
        print("error: all --scales values must be positive integers", file=sys.stderr)
        return 2

    if not args.no_build:
        build_binaries(args.no_gui)

    exe_suffix = ".exe" if sys.platform == "win32" else ""
    leap_bin = REPO_ROOT / "target" / "release" / f"leap{exe_suffix}"
    desktop_bin = REPO_ROOT / "target" / "release" / f"leap-desktop{exe_suffix}"
    if not leap_bin.exists():
        print(
            f"error: release binary not found at {leap_bin} (omit --no-build to build it)",
            file=sys.stderr,
        )
        return 1

    baseline_doc: dict[str, Any] | None = None
    if args.compare_baseline is not None:
        baseline_doc = json.loads(args.compare_baseline.read_text(encoding="utf-8"))

    results: list[dict[str, Any]] = []
    for n in args.scales:
        entry = benchmark_scale(
            leap_bin,
            desktop_bin,
            workdir=args.workdir,
            rows=n,
            cols=args.cols,
            gui_frames=max(1, args.gui_frames),
            no_gui=args.no_gui,
        )
        results.append(entry)

    report = {
        "schema_version": 1,
        "system": detect_system_info(),
        "cols": args.cols,
        "gui_frames": args.gui_frames,
        "results": results,
    }

    md = render_markdown(report, baseline_doc)
    print(md)

    if args.json_out is not None:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    if args.md_out is not None:
        args.md_out.parent.mkdir(parents=True, exist_ok=True)
        args.md_out.write_text(md + "\n", encoding="utf-8")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
