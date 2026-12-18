use anyhow::{Context, Result, bail};
use clap::Subcommand;
use clonedrive_core::{AutostartManager, validate_drive_web_url};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Maximum permitted size of a `.gdoc`/`.gsheet`/`.gslides` JSON stub file (`T-D06`, `T-E03`).
const MAX_WORKSPACE_STUB_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, Subcommand)]
pub(crate) enum AutostartCommand {
    /// Show whether `clonedrived` login autostart is enabled (systemd --user or XDG fallback).
    Status,
    /// Enable unprivileged login autostart for `clonedrived`.
    Enable,
    /// Disable login autostart for `clonedrived`.
    Disable,
}

#[derive(Debug, Deserialize)]
struct WorkspaceStubFile {
    #[serde(default)]
    doc_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    mime_type: String,
    url: String,
}

#[derive(Debug, Serialize)]
struct OpenStubOutput {
    path: String,
    doc_id: String,
    name: String,
    mime_type: String,
    url: String,
    opened: bool,
}

pub(crate) fn handle_autostart_command(action: AutostartCommand, json: bool) -> Result<()> {
    let mgr = AutostartManager::resolve_default();
    let status = match action {
        AutostartCommand::Status => mgr.status(),
        AutostartCommand::Enable => mgr
            .set_enabled(true)
            .context("failed to enable clonedrived login autostart")?,
        AutostartCommand::Disable => mgr
            .set_enabled(false)
            .context("failed to disable clonedrived login autostart")?,
    };

    if !matches!(action, AutostartCommand::Status) {
        // Keep the explicit opt-out across daemon restarts.
        let path = clonedrive_core::AppPaths::resolve()?.config_file();
        let mut config = clonedrive_core::AppConfig::load_or_default(&path)?;
        config.desktop.autostart_enabled = status.enabled;
        config.save_atomic(&path)?;
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        println!(
            "Autostart: {} ({}) — {} [{}]",
            if status.enabled {
                "enabled"
            } else {
                "disabled"
            },
            status.backend.as_str(),
            status.detail,
            status.target
        );
    }
    Ok(())
}

/// Validates a Google Workspace stub file (`.gdoc`/`.gsheet`/`.gslides`/`.gdraw`/`.gform`)
/// strictly against `T-E03` (`https://docs.google.com/...` or `https://drive.google.com/...`)
/// and opens it in the default browser via `open::that_detached` (zero shell interpolation).
pub(crate) fn handle_open_stub(path: &Path, dry_run: bool, json: bool) -> Result<()> {
    let file = File::open(path)
        .with_context(|| format!("failed to read Workspace stub '{}'", path.display()))?;
    let mut raw = Vec::new();
    file.take((MAX_WORKSPACE_STUB_BYTES + 1) as u64)
        .read_to_end(&mut raw)
        .with_context(|| format!("failed to read Workspace stub '{}'", path.display()))?;
    if raw.len() > MAX_WORKSPACE_STUB_BYTES {
        bail!(
            "refusing oversized Workspace stub '{}' (exceeds {} bytes limit)",
            path.display(),
            MAX_WORKSPACE_STUB_BYTES
        );
    }
    let stub: WorkspaceStubFile = serde_json::from_slice(&raw)
        .with_context(|| format!("invalid Workspace stub JSON in '{}'", path.display()))?;

    if let Err(err) = validate_drive_web_url(&stub.url) {
        bail!("refusing to open untrusted Workspace stub URL (T-E03): {err}");
    }

    if !dry_run {
        open::that_detached(&stub.url)
            .with_context(|| format!("failed to launch default browser for '{}'", stub.url))?;
    }

    let out = OpenStubOutput {
        path: path.display().to_string(),
        doc_id: stub.doc_id,
        name: stub.name,
        mime_type: stub.mime_type,
        url: stub.url,
        opened: !dry_run,
    };

    if json {
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else if dry_run {
        println!("Validated Workspace stub URL (dry-run): {}", out.url);
    } else {
        println!("Opened Workspace document in default browser: {}", out.url);
    }
    Ok(())
}
