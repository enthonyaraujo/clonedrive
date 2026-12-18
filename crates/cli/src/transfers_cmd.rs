use anyhow::{Context, Result};
use clap::Subcommand;
use clonedrive_ipc::{
    BandwidthLimitsDto, DaemonProxy, TransferJobDto, TransferQueueSummaryDto, TransfersProxy,
};
use serde::Serialize;

#[derive(Debug, Subcommand)]
pub(crate) enum TransfersCommand {
    /// List transfer jobs and aggregate queue summary (`XFER-05`).
    List {
        /// Optional state filter: `all`, `active`, `queued`, `paused`, `completed`, `failed`, `cancelled`.
        #[arg(long, default_value = "all")]
        state: String,
    },
    /// Pause a specific transfer job or all open transfers (`XFER-05`).
    Pause {
        /// Optional transfer `job_id` UUID (omitting pauses all open jobs).
        job_id: Option<String>,
    },
    /// Resume a specific paused/failed job or all paused transfers (`XFER-05`).
    Resume {
        /// Optional transfer `job_id` UUID (omitting resumes all paused jobs).
        job_id: Option<String>,
    },
    /// Cancel a queued, active, or paused transfer job cleanly (`XFER-05`).
    Cancel {
        /// Transfer `job_id` UUID.
        job_id: String,
    },
    /// Get or update live upload/download bandwidth limits in KiB/s (`0` = unlimited, `XFER-06`).
    Limit {
        /// Upload ceiling in KiB/s (`0` = unlimited).
        #[arg(long = "upload-kib")]
        upload_kib_s: Option<u64>,
        /// Download ceiling in KiB/s (`0` = unlimited).
        #[arg(long = "download-kib")]
        download_kib_s: Option<u64>,
    },
    /// Enqueue a persistent resumable upload into the background transfer engine (`XFER-02`).
    Upload {
        /// Local file path to upload.
        local_path: String,
        /// Remote parent folder `file_id` (defaults to `root`).
        #[arg(long, default_value = "root")]
        parent: String,
        /// Scheduling priority (`40` FUSE, `30` Interactive, `20` Mirror, `10` `OfflinePin`).
        #[arg(long, default_value_t = 30)]
        priority: i32,
    },
    /// Enqueue a persistent resumable Range download into the background transfer engine (`XFER-03`).
    Download {
        /// Google Drive `file_id`.
        file_id: String,
        /// Destination local file path.
        #[arg(long = "out")]
        dest_path: String,
        /// Explicitly acknowledge Google malware/abuse warning (`T-I05`).
        #[arg(long)]
        acknowledge_abuse: bool,
        /// Scheduling priority (`40` FUSE, `30` Interactive, `20` Mirror, `10` `OfflinePin`).
        #[arg(long, default_value_t = 30)]
        priority: i32,
    },
}

#[derive(Debug, Serialize)]
struct TransfersListOutput {
    summary: TransferQueueSummaryDto,
    jobs: Vec<TransferJobDto>,
}

#[derive(Debug, Serialize)]
struct TransfersCountOutput {
    affected: u64,
}

#[derive(Debug, Serialize)]
struct TransferCancelOutput {
    job_id: String,
    cancelled: bool,
}

#[allow(clippy::too_many_lines)]
pub(crate) async fn handle_transfers_command(
    daemon: &DaemonProxy<'_>,
    transfers: &TransfersProxy<'_>,
    action: TransfersCommand,
    account: Option<&str>,
    json: bool,
) -> Result<()> {
    match action {
        TransfersCommand::List { state } => {
            let acct_filter = account.unwrap_or("");
            let summary = transfers
                .get_transfer_summary()
                .await
                .context("failed to query transfer summary over D-Bus")?;
            let jobs = transfers
                .list_transfers(acct_filter, &state)
                .await
                .context("failed to list transfer jobs over D-Bus")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&TransfersListOutput { summary, jobs })?
                );
            } else {
                println!(
                    "Active: {} | Queued: {} | Paused: {} | Completed: {} | Failed: {} | Speed: {} B/s | Limits: UL {} KiB/s, DL {} KiB/s",
                    summary.active_count,
                    summary.queued_count,
                    summary.paused_count,
                    summary.completed_count,
                    summary.failed_count,
                    summary.aggregate_speed_bytes_per_sec,
                    summary.upload_limit_kib_s,
                    summary.download_limit_kib_s,
                );
                for job in &jobs {
                    let pct = if job.total_bytes > 0 {
                        (job.transferred_bytes as f64 / job.total_bytes as f64) * 100.0
                    } else if job.state == "completed" {
                        100.0
                    } else {
                        0.0
                    };
                    println!(
                        "{}  [{}|{}]  {}  ({}/{} B, {:.0}%)",
                        job.job_id,
                        job.direction,
                        job.state,
                        job.name,
                        job.transferred_bytes,
                        job.total_bytes,
                        pct
                    );
                }
            }
        }
        TransfersCommand::Pause { job_id } => {
            let affected = transfers
                .pause_transfers(account.unwrap_or(""), job_id.as_deref().unwrap_or(""))
                .await
                .context("failed to pause transfers over D-Bus")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&TransfersCountOutput { affected })?
                );
            } else {
                println!("Paused {affected} transfer(s)");
            }
        }
        TransfersCommand::Resume { job_id } => {
            let affected = transfers
                .resume_transfers(account.unwrap_or(""), job_id.as_deref().unwrap_or(""))
                .await
                .context("failed to resume transfers over D-Bus")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&TransfersCountOutput { affected })?
                );
            } else {
                println!("Resumed {affected} transfer(s)");
            }
        }
        TransfersCommand::Cancel { job_id } => {
            let cancelled = transfers
                .cancel_transfer(account.unwrap_or(""), &job_id)
                .await
                .context("failed to cancel transfer over D-Bus")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&TransferCancelOutput { job_id, cancelled })?
                );
            } else {
                println!("cancelled={cancelled} job_id={job_id}");
            }
        }
        TransfersCommand::Limit {
            upload_kib_s,
            download_kib_s,
        } => {
            let current = transfers
                .get_bandwidth_limits()
                .await
                .context("failed to read bandwidth limits over D-Bus")?;
            let updated: BandwidthLimitsDto = if upload_kib_s.is_some() || download_kib_s.is_some()
            {
                transfers
                    .set_bandwidth_limits(
                        upload_kib_s.unwrap_or(current.upload_limit_kib_s),
                        download_kib_s.unwrap_or(current.download_limit_kib_s),
                    )
                    .await
                    .context("failed to update bandwidth limits over D-Bus")?
            } else {
                current
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&updated)?);
            } else {
                println!(
                    "upload_limit_kib_s={} download_limit_kib_s={}",
                    updated.upload_limit_kib_s, updated.download_limit_kib_s
                );
            }
        }
        TransfersCommand::Upload {
            local_path,
            parent,
            priority,
        } => {
            let acct = resolve_single_account(daemon, account).await?;
            let job = transfers
                .enqueue_upload(&acct, &parent, &local_path, priority)
                .await
                .context("failed to enqueue upload over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&job)?);
            } else {
                println!("Enqueued upload {} ({})", job.job_id, job.name);
            }
        }
        TransfersCommand::Download {
            file_id,
            dest_path,
            acknowledge_abuse,
            priority,
        } => {
            let acct = resolve_single_account(daemon, account).await?;
            let job = transfers
                .enqueue_download(&acct, &file_id, &dest_path, acknowledge_abuse, priority)
                .await
                .context("failed to enqueue download over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&job)?);
            } else {
                println!("Enqueued download {} ({})", job.job_id, job.name);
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
