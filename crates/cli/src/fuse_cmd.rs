use anyhow::{Context, Result};
use clap::Subcommand;
use clonedrive_ipc::{DaemonProxy, FuseProxy};
use serde::Serialize;

/// Unprivileged FUSE3 virtual drive CLI subcommands (`VFS-01`, `T7.1`–`T7.4`).
#[derive(Debug, Subcommand)]
pub(crate) enum FuseCommand {
    /// Mount the account's virtual Google Drive over unprivileged FUSE3.
    Mount {
        /// Optional custom absolute mountpoint path (defaults to `~/Google Drive/<account>`).
        #[arg(long)]
        mountpoint: Option<String>,
        /// Mount strictly read-only (Phase 07a default).
        #[arg(long, default_value_t = true)]
        read_only: bool,
    },
    /// Cleanly unmount the account's virtual Google Drive.
    Unmount,
    /// List FUSE3 mount status across all linked accounts.
    Status,
}

#[derive(Debug, Serialize)]
struct UnmountOutput {
    account_id: String,
    unmounted: bool,
}

pub(crate) async fn handle_fuse_command(
    daemon: &DaemonProxy<'_>,
    fuse: &FuseProxy<'_>,
    action: FuseCommand,
    account: Option<&str>,
    json: bool,
) -> Result<()> {
    match action {
        FuseCommand::Mount {
            mountpoint,
            read_only,
        } => {
            let acct = resolve_single_account(daemon, account).await?;
            let status = fuse
                .mount_drive(&acct, mountpoint.as_deref().unwrap_or(""), read_only)
                .await
                .context("failed to mount FUSE3 virtual drive over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!(
                    "Mounted {} at {} (mode={})",
                    status.account_id, status.mountpoint, status.mode
                );
            }
        }
        FuseCommand::Unmount => {
            let acct = resolve_single_account(daemon, account).await?;
            let unmounted = fuse
                .unmount_drive(&acct)
                .await
                .context("failed to unmount FUSE3 virtual drive over D-Bus")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&UnmountOutput {
                        account_id: acct,
                        unmounted,
                    })?
                );
            } else {
                println!("unmounted={unmounted}");
            }
        }
        FuseCommand::Status => {
            let mounts = fuse
                .list_mounts()
                .await
                .context("failed to query FUSE3 mount status over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&mounts)?);
            } else if mounts.is_empty() {
                println!("No linked accounts.");
            } else {
                for m in &mounts {
                    let state = if m.mounted { "mounted" } else { "unmounted" };
                    println!("{}  [{}|{}]  {}", m.account_id, state, m.mode, m.mountpoint);
                }
            }
        }
    }
    Ok(())
}

async fn resolve_single_account(
    daemon: &DaemonProxy<'_>,
    explicit: Option<&str>,
) -> Result<String> {
    if let Some(id) = explicit {
        return Ok(id.to_owned());
    }
    let accounts = daemon
        .list_accounts()
        .await
        .context("failed to list linked accounts")?;
    if accounts.len() == 1 {
        Ok(accounts[0].account_id.clone())
    } else if accounts.is_empty() {
        anyhow::bail!("no Google accounts linked; run `clonedrive-cli auth login` first")
    } else {
        anyhow::bail!("multiple accounts linked; pass `--account <account_id>`")
    }
}
