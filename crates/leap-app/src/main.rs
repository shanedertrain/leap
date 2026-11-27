//! LEAP (Linked Exploratory Analysis & Plotting) desktop entry point
//! (GPL-3.0-or-later).
//!
//! Supports direct interactive use as well as deterministic UI automation,
//! live state inspection, lossless screenshot capture, and frame-by-frame
//! video recording for verification and promo tours.

use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

use leap_app::harness::{HarnessApp, HarnessOptions};
use leap_app::LeapApp;

/// Window title set by ADR-0006 (LEAP product identity).
const WINDOW_TITLE: &str = "LEAP — Linked Exploratory Analysis & Plotting";

struct CliArgs {
    open_path: Option<PathBuf>,
    demo: bool,
    script_path: Option<PathBuf>,
    record_frames_dir: Option<PathBuf>,
    record_every: u32,
    width: f32,
    height: f32,
    enable_control_ipc: bool,
    control_socket: Option<PathBuf>,
    no_vsync: bool,
    no_update_check: bool,
    just_updated_from: Option<String>,
}

fn print_help() {
    println!(
        "LEAP — Linked Exploratory Analysis & Plotting (GPL-3.0-or-later)\n\n\
         Usage: leap-desktop [OPTIONS]\n\n\
         Options:\n  \
           --demo                    Load the built-in engineering demo dataset on startup\n  \
           --open <PATH>             Open a .leapw workspace, CSV, Parquet, or .leap project on startup\n  \
           --script <JSON>           Drive the live UI via a deterministic scenario JSON\n  \
           --record-frames <DIR>     Save lossless PNG frames to DIR for ffmpeg video export\n  \
           --record-every <N>        Capture every Nth frame when recording (default: 1)\n  \
           --size <W>x<H>            Initial window size in points (default: 1440x900)\n  \
           --enable-control-ipc      Enable opt-in local control IPC socket (mode 0600, zero TCP)\n  \
           --control-socket <PATH>   Enable local control IPC at an explicit socket path\n  \
           --no-vsync                Disable vertical sync (for uncapped GPU frame benchmarks)\n  \
           --no-update-check         Disable automatic startup update check for this session\n  \
           --just-updated-from <VER> Show the What's New dialog after an in-app update from VER\n  \
           -h, --help                Print this help message"
    );
}

fn parse_args() -> Result<CliArgs, String> {
    let mut args = CliArgs {
        open_path: None,
        demo: false,
        script_path: None,
        record_frames_dir: None,
        record_every: 1,
        width: 1440.0,
        height: 900.0,
        enable_control_ipc: false,
        control_socket: None,
        no_vsync: false,
        no_update_check: false,
        just_updated_from: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                std::process::exit(0);
            }
            "--demo" => args.demo = true,
            "--no-vsync" => args.no_vsync = true,
            "--no-update-check" => args.no_update_check = true,
            "--just-updated-from" => {
                let v = it
                    .next()
                    .ok_or("--just-updated-from requires a version string")?;
                args.just_updated_from = Some(v);
            }
            "--enable-control-ipc" => args.enable_control_ipc = true,
            "--control-socket" => {
                let v = it.next().ok_or("--control-socket requires a socket path")?;
                args.enable_control_ipc = true;
                args.control_socket = Some(PathBuf::from(v));
            }
            "--open" => {
                let v = it.next().ok_or("--open requires a file path")?;
                args.open_path = Some(PathBuf::from(v));
            }
            "--script" => {
                let v = it.next().ok_or("--script requires a scenario JSON path")?;
                args.script_path = Some(PathBuf::from(v));
            }
            "--record-frames" => {
                let v = it.next().ok_or("--record-frames requires a directory path")?;
                args.record_frames_dir = Some(PathBuf::from(v));
            }
            "--record-every" => {
                let v = it.next().ok_or("--record-every requires an integer")?;
                args.record_every = v
                    .parse::<u32>()
                    .map_err(|_| format!("invalid --record-every value {v:?}"))?
                    .max(1);
            }
            "--size" => {
                let v = it.next().ok_or("--size requires WxH (e.g. 1920x1080)")?;
                let (w, h) = v
                    .split_once('x')
                    .or_else(|| v.split_once('X'))
                    .ok_or_else(|| format!("invalid --size {v:?}; expected WxH"))?;
                args.width = w
                    .parse::<f32>()
                    .map_err(|_| format!("invalid width {w:?}"))?;
                args.height = h
                    .parse::<f32>()
                    .map_err(|_| format!("invalid height {h:?}"))?;
            }
            other if !other.starts_with('-') && args.open_path.is_none() => {
                args.open_path = Some(PathBuf::from(other));
            }
            other => return Err(format!("unknown argument {other:?} (try --help)")),
        }
    }
    Ok(args)
}

fn main() -> eframe::Result<()> {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("leap-desktop: {e}");
            std::process::exit(2);
        }
    };

    let scenario = match &args.script_path {
        Some(path) => match HarnessApp::load_scenario(path) {
            Ok(s) => Some(s),
            Err(e) => {
                eprintln!("leap-desktop: {e}");
                std::process::exit(2);
            }
        },
        None => None,
    };

    let mut app = LeapApp::new();
    if args.demo {
        if let Err(e) = app.load_demo_dataset() {
            eprintln!("leap-desktop: failed to load demo dataset: {e}");
            std::process::exit(1);
        }
    }
    if let Some(ref path) = args.open_path {
        let res = if path.is_dir() {
            app.reopen_project(path)
        } else if leap_app::session::is_workspace_file(path) {
            app.open_workspace(path)
        } else {
            app.import_file(path).map(|_| ())
        };
        if let Err(e) = res {
            eprintln!("leap-desktop: cannot open {}: {e}", path.display());
            std::process::exit(1);
        }
    }

    if args.enable_control_ipc {
        let sock_path = args
            .control_socket
            .unwrap_or_else(|| leap_core::ipc::default_control_socket_path(std::process::id()));
        match leap_app::ipc::IpcServer::bind(sock_path.clone()) {
            Ok(server) => {
                eprintln!(
                    "[leap-ipc] listening on {} (local only, mode 0600)",
                    server.socket_path().display()
                );
                app.attach_ipc(server);
            }
            Err(e) => {
                eprintln!("leap-desktop: cannot start control IPC: {e}");
                std::process::exit(1);
            }
        }
    }

    let use_harness = scenario.is_some() || args.record_frames_dir.is_some();
    if !use_harness && !args.no_update_check {
        app.init_interactive_updater(args.just_updated_from.clone());
    }
    let exit_code = Arc::new(AtomicI32::new(0));
    let exit_code_run = Arc::clone(&exit_code);
    let harness_opts = HarnessOptions {
        scenario,
        record_frames_dir: args.record_frames_dir,
        record_every: args.record_every,
    };

    let options = eframe::NativeOptions {
        vsync: !args.no_vsync,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([args.width, args.height])
            .with_min_inner_size([960.0, 640.0])
            .with_title(WINDOW_TITLE),
        ..Default::default()
    };

    let run_res = eframe::run_native(
        WINDOW_TITLE,
        options,
        Box::new(move |_cc| {
            if use_harness {
                Ok(Box::new(HarnessApp::new(app, harness_opts, exit_code_run)))
            } else {
                Ok(Box::new(app))
            }
        }),
    );

    if let Err(e) = run_res {
        return Err(e);
    }
    let code = exit_code.load(Ordering::SeqCst);
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}
