use anyhow::{Context, Result};
use clap::Subcommand;
use clonedrive_ipc::{DaemonProxy, SyncProxy};
use serde::Serialize;

/// Bidirectional sync CLI subcommands (`T5.4`, `SYNC-02/07/08/09`, `T-D01`).
#[derive(Debug, Subcommand)]
pub(crate) enum SyncCommand {
    /// Show aggregate sync roots, unresolved conflicts, and pending mass-deletion gates (`SYNC-07`).
    Status,
    /// Pause one sync root or all configured sync roots (`SYNC-07`).
    Pause {
        /// Optional `root_id` UUID (omitting pauses all sync roots).
        root_id: Option<String>,
    },
    /// Resume one sync root or all configured sync roots (`SYNC-07`).
    Resume {
        /// Optional `root_id` UUID (omitting resumes all sync roots).
        root_id: Option<String>,
    },
    /// Trigger an immediate 3-way reconciliation pass (`SYNC-07`).
    Now {
        /// Optional `root_id` UUID (omitting reconciles all active sync roots).
        root_id: Option<String>,
    },
    /// Manage mirrored/selective sync roots and `.clonedriveignore` exclude rules (`SYNC-01`, `SYNC-02`, `SYNC-06`).
    Roots {
        #[command(subcommand)]
        action: SyncRootsAction,
    },
    /// Inspect and resolve preserved sync conflicts (`SYNC-08`, `T-T03`).
    Conflicts {
        #[command(subcommand)]
        action: SyncConflictsAction,
    },
    /// Confirm or cancel a pending mass-deletion circuit-breaker gate (`SYNC-09`, `T-D01`).
    ConfirmDelete {
        /// Pending mass-deletion `gate_id` UUID.
        gate_id: String,
        /// Explicitly confirm executing the blocked deletions (remote deletes move to Trash).
        #[arg(long, conflicts_with = "cancel")]
        confirm: bool,
        /// Safely cancel the blocked deletions and pause the affected sync root.
        #[arg(long, conflicts_with = "confirm")]
        cancel: bool,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum SyncRootsAction {
    /// List configured sync roots.
    List,
    /// Add a new mirrored or selective local sync root.
    Add {
        /// Local absolute directory path to synchronize.
        #[arg(long = "local")]
        local_path: String,
        /// Remote folder `file_id` (defaults to `root`).
        #[arg(long = "remote", default_value = "root")]
        remote_folder_id: String,
        /// Drive ID (`my_drive` or a Shared Drive ID).
        #[arg(long = "drive", default_value = "my_drive")]
        drive_id: String,
        /// Sync mode: `mirror` or `selective`.
        #[arg(long, default_value = "mirror")]
        mode: String,
        /// Selective sync relative subtree paths (repeatable, used in `selective` mode).
        #[arg(long = "subtree")]
        subtrees: Vec<String>,
        /// Custom `.clonedriveignore` exclude pattern (repeatable).
        #[arg(long = "exclude")]
        excludes: Vec<String>,
    },
    /// Unlink a sync root (never deletes local or remote files).
    Remove {
        /// Sync `root_id` UUID.
        root_id: String,
    },
    /// Update mode (`mirror` or `selective`) and selected subtrees for a sync root (`SYNC-02`).
    Selective {
        /// Sync `root_id` UUID.
        root_id: String,
        /// Sync mode: `mirror` or `selective`.
        #[arg(long, default_value = "selective")]
        mode: String,
        /// Selected relative subtrees (repeatable; omitting all deselects local subtrees without touching cloud).
        #[arg(long = "subtree")]
        subtrees: Vec<String>,
    },
    /// Update custom `.clonedriveignore` exclude patterns for a sync root (`SYNC-06`).
    Excludes {
        /// Sync `root_id` UUID.
        root_id: String,
        /// Custom exclude patterns (repeatable).
        #[arg(long = "exclude")]
        excludes: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum SyncConflictsAction {
    /// List recorded sync conflicts (`SYNC-08`).
    List {
        /// Include already-resolved conflicts as well.
        #[arg(long)]
        all: bool,
    },
    /// Resolve a conflict using `keep_both`, `keep_local`, or `keep_remote`.
    Resolve {
        /// Conflict UUID.
        conflict_id: String,
        /// Resolution strategy: `keep_both`, `keep_local`, or `keep_remote`.
        #[arg(long, default_value = "keep_both")]
        strategy: String,
    },
}

#[derive(Debug, Serialize)]
struct SyncCountOutput {
    affected: u64,
}

#[derive(Debug, Serialize)]
struct SyncRemoveOutput {
    root_id: String,
    removed: bool,
}

#[derive(Debug, Serialize)]
struct ConflictResolveOutput {
    conflict_id: String,
    strategy: String,
    resolved: bool,
}

#[allow(clippy::too_many_lines)]
pub(crate) async fn handle_sync_command(
    daemon: &DaemonProxy<'_>,
    sync: &SyncProxy<'_>,
    action: SyncCommand,
    account: Option<&str>,
    json: bool,
) -> Result<()> {
    match action {
        SyncCommand::Status => {
            let status = sync
                .get_sync_status(account.unwrap_or(""))
                .await
                .context("failed to query sync status over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&status)?);
            } else {
                println!(
                    "Sync Roots: {} (paused: {}) | Unresolved Conflicts: {} | Pending Mass-Delete Gates: {}",
                    status.roots_total,
                    status.roots_paused,
                    status.unresolved_conflicts,
                    status.pending_mass_deletions,
                );
                for root in &status.roots {
                    let state = if root.paused { "paused" } else { "active" };
                    println!(
                        "  {} [{}|{}] {} -> {}:{} ({} tracked)",
                        root.root_id,
                        root.mode,
                        state,
                        root.local_path,
                        root.drive_id,
                        root.remote_folder_id,
                        root.tracked_count,
                    );
                }
                for gate in &status.mass_delete_gates {
                    println!(
                        "  [GATE {}] root={} direction={} delete={}/{}",
                        gate.gate_id,
                        gate.root_id,
                        gate.direction,
                        gate.delete_count,
                        gate.total_tracked,
                    );
                }
            }
        }
        SyncCommand::Pause { root_id } => {
            let affected = sync
                .set_sync_paused(
                    account.unwrap_or(""),
                    root_id.as_deref().unwrap_or(""),
                    true,
                )
                .await
                .context("failed to pause sync over D-Bus")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&SyncCountOutput { affected })?
                );
            } else {
                println!("Paused {affected} sync root(s)");
            }
        }
        SyncCommand::Resume { root_id } => {
            let affected = sync
                .set_sync_paused(
                    account.unwrap_or(""),
                    root_id.as_deref().unwrap_or(""),
                    false,
                )
                .await
                .context("failed to resume sync over D-Bus")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&SyncCountOutput { affected })?
                );
            } else {
                println!("Resumed {affected} sync root(s)");
            }
        }
        SyncCommand::Now { root_id } => {
            let runs = sync
                .trigger_sync_now(account.unwrap_or(""), root_id.as_deref().unwrap_or(""))
                .await
                .context("failed to trigger manual sync over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&runs)?);
            } else {
                for r in &runs {
                    println!(
                        "root={} up={} down={} moved={} trashed_remote={} deleted_local={} deselected={} conflicts={} gates={} paused={}",
                        r.root_id,
                        r.uploaded,
                        r.downloaded,
                        r.moved_or_renamed,
                        r.trashed_remote,
                        r.deleted_local,
                        r.deselected_local_only,
                        r.conflicts_recorded,
                        r.blocked_gate_ids.len(),
                        r.skipped_paused,
                    );
                }
            }
        }
        SyncCommand::Roots { action } => match action {
            SyncRootsAction::List => {
                let status = sync
                    .get_sync_status(account.unwrap_or(""))
                    .await
                    .context("failed to list sync roots over D-Bus")?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&status.roots)?);
                } else {
                    for root in &status.roots {
                        println!(
                            "{}  [{}|paused={}]  {} -> {}:{}",
                            root.root_id,
                            root.mode,
                            root.paused,
                            root.local_path,
                            root.drive_id,
                            root.remote_folder_id,
                        );
                    }
                }
            }
            SyncRootsAction::Add {
                local_path,
                remote_folder_id,
                drive_id,
                mode,
                subtrees,
                excludes,
            } => {
                let acct = resolve_single_account(daemon, account).await?;
                let root = sync
                    .add_sync_root(
                        &acct,
                        &drive_id,
                        &remote_folder_id,
                        &local_path,
                        &mode,
                        excludes,
                        subtrees,
                    )
                    .await
                    .context("failed to add sync root over D-Bus")?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&root)?);
                } else {
                    println!("Added sync root {} ({})", root.root_id, root.local_path);
                }
            }
            SyncRootsAction::Remove { root_id } => {
                let acct = resolve_single_account(daemon, account).await?;
                let removed = sync
                    .remove_sync_root(&acct, &root_id)
                    .await
                    .context("failed to remove sync root over D-Bus")?;
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&SyncRemoveOutput { root_id, removed })?
                    );
                } else {
                    println!("removed={removed} root_id={root_id}");
                }
            }
            SyncRootsAction::Selective {
                root_id,
                mode,
                subtrees,
            } => {
                let acct = resolve_single_account(daemon, account).await?;
                let current = sync
                    .get_sync_status(&acct)
                    .await
                    .context("failed to read existing sync root config")?
                    .roots
                    .into_iter()
                    .find(|r| r.root_id == root_id)
                    .ok_or_else(|| anyhow::anyhow!("sync root '{root_id}' was not found"))?;
                let updated = sync
                    .update_sync_root_config(
                        &acct,
                        &root_id,
                        &mode,
                        current.exclude_rules,
                        subtrees,
                    )
                    .await
                    .context("failed to update selective sync subtrees over D-Bus")?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&updated)?);
                } else {
                    println!(
                        "Updated sync root {} mode={} subtrees={:?}",
                        updated.root_id, updated.mode, updated.selected_subtrees
                    );
                }
            }
            SyncRootsAction::Excludes { root_id, excludes } => {
                let acct = resolve_single_account(daemon, account).await?;
                let current = sync
                    .get_sync_status(&acct)
                    .await
                    .context("failed to read existing sync root config")?
                    .roots
                    .into_iter()
                    .find(|r| r.root_id == root_id)
                    .ok_or_else(|| anyhow::anyhow!("sync root '{root_id}' was not found"))?;
                let updated = sync
                    .update_sync_root_config(
                        &acct,
                        &root_id,
                        &current.mode,
                        excludes,
                        current.selected_subtrees,
                    )
                    .await
                    .context("failed to update exclude rules over D-Bus")?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&updated)?);
                } else {
                    println!(
                        "Updated sync root {} excludes={:?}",
                        updated.root_id, updated.exclude_rules
                    );
                }
            }
        },
        SyncCommand::Conflicts { action } => match action {
            SyncConflictsAction::List { all } => {
                let conflicts = sync
                    .list_conflicts(account.unwrap_or(""), !all)
                    .await
                    .context("failed to list sync conflicts over D-Bus")?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&conflicts)?);
                } else if conflicts.is_empty() {
                    println!("No conflicts found.");
                } else {
                    for c in &conflicts {
                        println!(
                            "{}  [{}]  {}  <->  {}  (resolution={})",
                            c.conflict_id,
                            c.reason,
                            c.local_path,
                            c.conflict_copy_path,
                            if c.resolution.is_empty() {
                                "unresolved"
                            } else {
                                &c.resolution
                            }
                        );
                    }
                }
            }
            SyncConflictsAction::Resolve {
                conflict_id,
                strategy,
            } => {
                let acct = resolve_single_account(daemon, account).await?;
                let resolved = sync
                    .resolve_conflict(&acct, &conflict_id, &strategy)
                    .await
                    .context("failed to resolve conflict over D-Bus")?;
                if json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&ConflictResolveOutput {
                            conflict_id,
                            strategy,
                            resolved,
                        })?
                    );
                } else {
                    println!("resolved={resolved} conflict_id={conflict_id} strategy={strategy}");
                }
            }
        },
        SyncCommand::ConfirmDelete {
            gate_id,
            confirm,
            cancel,
        } => {
            // T-D01 invariant: NEVER default to destructive confirmation!
            if !confirm && !cancel {
                anyhow::bail!(
                    "explicit safety choice required (T-D01): pass `--confirm` to execute deletions (remote files move to Trash) or `--cancel` to abort and pause sync"
                );
            }
            let acct = resolve_single_account(daemon, account).await?;
            let summary = sync
                .confirm_mass_deletion(&acct, &gate_id, confirm)
                .await
                .context("failed to process mass-deletion confirmation over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&summary)?);
            } else if confirm {
                println!(
                    "Confirmed mass-deletion gate {gate_id}: trashed_remote={} deleted_local={}",
                    summary.trashed_remote, summary.deleted_local
                );
            } else {
                println!(
                    "Cancelled mass-deletion gate {gate_id}: sync root {} paused and files kept safe",
                    summary.root_id
                );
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
