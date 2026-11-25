//! Leap desktop application entry point.
//!
//! Thin shim over the library crate: wires the `LeapApp` shell into
//! eframe and launches the native window. `leap-desktop` is the binary name
//! (see Cargo.toml).

use leap_app::LeapApp;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1024.0, 700.0])
            .with_title("Leap"),
        ..Default::default()
    };
    eframe::run_native(
        "Leap",
        options,
        Box::new(|_cc| Ok(Box::new(LeapApp::new()))),
    )
}
