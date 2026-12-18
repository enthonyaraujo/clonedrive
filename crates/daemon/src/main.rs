#![forbid(unsafe_code)]

//! Headless Linux user daemon entry point (`clonedrived`).

use anyhow::{Context, Result};
use clonedrive_core::{AppConfig, init_logging};
use clonedrive_daemon::{DaemonOptions, run_daemon};
use tokio::signal::unix::{SignalKind, signal};

#[tokio::main]
async fn main() -> Result<()> {
    let mut options = DaemonOptions::resolve_default()?;

    // Allow optional bus-name override for isolated development/test sessions.
    if let Ok(custom_bus) = std::env::var("GDRIVE_LINUX_BUS_NAME")
        && !custom_bus.trim().is_empty()
    {
        options.bus_name = custom_bus;
    }

    let config = AppConfig::load_or_default(&options.paths.config_file()).unwrap_or_default();
    let _log_guard = init_logging(&config.logging.level, config.logging.journald);

    run_daemon(options, wait_for_shutdown_signal()).await
}

async fn wait_for_shutdown_signal() {
    let mut sigterm = signal(SignalKind::terminate())
        .context("install SIGTERM handler")
        .ok();
    let mut sigint = signal(SignalKind::interrupt())
        .context("install SIGINT handler")
        .ok();

    tokio::select! {
        () = async {
            if let Some(ref mut s) = sigterm {
                s.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        } => {
            tracing::info!("received SIGTERM");
        }
        () = async {
            if let Some(ref mut s) = sigint {
                s.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        } => {
            tracing::info!("received SIGINT");
        }
    }
}
