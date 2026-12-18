use anyhow::{Context, Result};
use clap::Subcommand;
use clonedrive_ipc::{DaemonProxy, OfflineProxy};
use serde::Serialize;

/// Selective offline availability & bounded cache CLI subcommands (`T6.3`, `VFS-05`, `VFS-06`).
#[derive(Debug, Subcommand)]
pub(crate) enum OfflineCommand {
    /// Pin a cloud file or folder (recursively) for guaranteed offline availability (`VFS-05`).
    Pin {
        /// Google Drive `file_id` (file or folder).
        file_id: String,
    },
    /// Remove offline pin (makes local blob eligible for LRU eviction; NEVER deletes cloud files!).
    Unpin {
        /// Google Drive `file_id` (file or folder).
        file_id: String,
    },
    /// List all items pinned for offline availability.
    List,
    /// Show bounded local cache usage, pinned bytes, ceiling, and free disk space (`VFS-06`).
    CacheStats,
    /// Check pinned items for remote cloud updates and queue background re-hydration.
    Refresh,
    /// Evict eligible clean unpinned cache blobs (never touches pinned, dirty, or open files).
    Evict,
}

#[derive(Debug, Serialize)]
struct RefreshOutput {
    re_enqueued: u64,
}

#[derive(Debug, Serialize)]
struct EvictOutput {
    bytes_reclaimed: u64,
}

#[allow(clippy::too_many_lines)]
pub(crate) async fn handle_offline_command(
    daemon: &DaemonProxy<'_>,
    offline: &OfflineProxy<'_>,
    action: OfflineCommand,
    account: Option<&str>,
    json: bool,
) -> Result<()> {
    match action {
        OfflineCommand::Pin { file_id } => {
            let acct = resolve_single_account(daemon, account).await?;
            let res = offline
                .set_offline_pin(&acct, &file_id, true)
                .await
                .context("failed to pin item offline over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else {
                println!(
                    "Pinned {} file(s) offline ({} bytes, {} hydration job(s) queued)",
                    res.affected_files, res.total_bytes, res.enqueued_jobs
                );
            }
        }
        OfflineCommand::Unpin { file_id } => {
            let acct = resolve_single_account(daemon, account).await?;
            let res = offline
                .set_offline_pin(&acct, &file_id, false)
                .await
                .context("failed to unpin item over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&res)?);
            } else {
                println!(
                    "Unpinned {} file(s) (eligible for LRU eviction; cloud untouched)",
                    res.affected_files
                );
            }
        }
        OfflineCommand::List => {
            let items = offline
                .list_pinned_items(account.unwrap_or(""))
                .await
                .context("failed to list pinned offline items over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&items)?);
            } else if items.is_empty() {
                println!("No offline pinned items.");
            } else {
                for it in &items {
                    let status = if it.hydrated {
                        "offline-ready"
                    } else {
                        "hydrating"
                    };
                    println!(
                        "{}  [{}]  {}  ({} B)",
                        it.file_id, status, it.name, it.size_bytes
                    );
                }
            }
        }
        OfflineCommand::CacheStats => {
            let stats = offline
                .get_cache_usage(account.unwrap_or(""))
                .await
                .context("failed to query cache usage over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&stats)?);
            } else {
                println!(
                    "Total: {} B | Unpinned: {} B / {} B cap | Pinned: {} B ({} items) | Dirty: {} B ({} items) | Free Disk: {} B (min reserve {} B)",
                    stats.total_bytes,
                    stats.unpinned_bytes,
                    stats.max_cache_bytes,
                    stats.pinned_bytes,
                    stats.pinned_count,
                    stats.dirty_bytes,
                    stats.dirty_count,
                    stats.available_disk_bytes,
                    stats.min_free_space_bytes,
                );
            }
        }
        OfflineCommand::Refresh => {
            let re_enqueued = offline
                .refresh_pinned_items(account.unwrap_or(""))
                .await
                .context("failed to refresh pinned items over D-Bus")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&RefreshOutput { re_enqueued })?
                );
            } else {
                println!("Queued {re_enqueued} pinned offline item(s) for update");
            }
        }
        OfflineCommand::Evict => {
            let bytes_reclaimed = offline
                .evict_cache_now(account.unwrap_or(""))
                .await
                .context("failed to run cache eviction over D-Bus")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&EvictOutput { bytes_reclaimed })?
                );
            } else {
                println!("Reclaimed {bytes_reclaimed} bytes of unpinned clean cache");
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
