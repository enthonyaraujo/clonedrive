#![forbid(unsafe_code)]

//! Native Linux GUI client (`clonedrive-gui`) built with `egui`/`eframe`.
//!
//! Hard architectural invariant: communicates exclusively with `clonedrived` over session
//! D-Bus (`crates/ipc`) and renders strictly reactively (zero repaints/sec when idle).

mod accounts_view;
mod app;
mod components;
mod dbus_bridge;
mod diagnostics;
mod files_view;
mod icons;
mod sync_view;
mod theme;
mod transfers_view;
mod upload_picker;
mod welcome;

use crate::app::DesktopApp;
use crate::diagnostics::AuditMode;
use anyhow::Result;
use clonedrive_core::{AppConfig, AppPaths, init_logging};
use clonedrive_ipc::BUS_NAME;
use std::time::Instant;

fn main() -> Result<()> {
    let process_start = Instant::now();

    let args: Vec<String> = std::env::args().collect();
    let mut bus_name = BUS_NAME.to_owned();
    let mut audit_mode = AuditMode::None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--bus-name" if i + 1 < args.len() => {
                bus_name.clone_from(&args[i + 1]);
                i += 2;
            }
            "--audit-idle-secs" if i + 1 < args.len() => {
                let secs = args[i + 1].parse::<u64>().unwrap_or(3);
                audit_mode = AuditMode::Idle { idle_secs: secs };
                i += 2;
            }
            "--audit-scroll-frames" if i + 1 < args.len() => {
                let frames = args[i + 1].parse::<u64>().unwrap_or(120);
                audit_mode = AuditMode::ScrollStress { frames };
                i += 2;
            }
            "--audit-files-10k" if i + 1 < args.len() => {
                let frames = args[i + 1].parse::<u64>().unwrap_or(120);
                audit_mode = AuditMode::Files10kBench { frames };
                i += 2;
            }
            "--audit-transfers-4" if i + 1 < args.len() => {
                let frames = args[i + 1].parse::<u64>().unwrap_or(120);
                audit_mode = AuditMode::Transfers4Bench { frames };
                i += 2;
            }
            _ => i += 1,
        }
    }

    let log_level = AppPaths::resolve()
        .ok()
        .and_then(|p| AppConfig::load_or_default(&p.config_file()).ok())
        .map_or_else(|| "info".to_owned(), |c| c.logging.level);
    let _log_guard = init_logging(&log_level, false);

    let backend_label = if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        "wayland".to_owned()
    } else if std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) {
        "x11".to_owned()
    } else {
        "unknown".to_owned()
    };

    let icon =
        eframe::icon_data::from_png_bytes(include_bytes!("../../../assets/icons/clonedrive.png"))?;
    let logo = egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    );
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("CloneDrive")
            .with_icon(icon)
            .with_app_id("org.clonedrive.CloneDrive")
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([520.0, 420.0]),
        ..eframe::NativeOptions::default()
    };

    eframe::run_native(
        "CloneDrive",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(DesktopApp::new(
                cc,
                logo,
                bus_name,
                process_start,
                audit_mode,
                backend_label,
            )))
        }),
    )
    .map_err(|err| anyhow::anyhow!("eframe failed to launch desktop window: {err}"))
}
