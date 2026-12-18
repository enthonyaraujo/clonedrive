use anyhow::{Context, Result, bail};
use clonedrive_ipc::{
    BatchItemOutcomeDto, DaemonProxy, DriveNodeDto, FilesProxy, PermissionDto, RevisionDto,
    StorageQuotaDto,
};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize)]
struct FileInfoOutput {
    file: DriveNodeDto,
    revisions: Vec<RevisionDto>,
    permissions: Vec<PermissionDto>,
}

#[derive(Debug, Serialize)]
struct BatchSummaryOutput {
    total: usize,
    succeeded: usize,
    failed: usize,
    items: Vec<BatchItemOutcomeDto>,
}

/// Resolves the active `AccountId`: uses `--account` when supplied, or auto-selects when exactly
/// one account is linked in `clonedrived`.
pub(crate) async fn resolve_account_id(
    daemon: &DaemonProxy<'_>,
    explicit: Option<&str>,
) -> Result<String> {
    if let Some(id) = explicit
        && !id.trim().is_empty()
    {
        return Ok(id.trim().to_owned());
    }
    let accounts = daemon
        .list_accounts()
        .await
        .context("failed to query linked accounts from clonedrived")?;
    match accounts.as_slice() {
        [] => bail!("no Google accounts linked; run `clonedrive-cli auth login` first"),
        [single] => Ok(single.account_id.clone()),
        many => {
            let ids: Vec<String> = many
                .iter()
                .map(|a| format!("{} ({})", a.account_id, a.email))
                .collect();
            bail!(
                "multiple accounts linked; pass --account <UUID>. Available: {}",
                ids.join(", ")
            );
        }
    }
}

pub(crate) async fn cmd_ls(
    files: &FilesProxy<'_>,
    account_id: &str,
    folder_id: Option<&str>,
    view: &str,
    drive_id: &str,
    refresh: bool,
    json: bool,
) -> Result<()> {
    let normalized = view.trim().to_ascii_lowercase();
    if normalized == "shared-drives" || normalized == "drives" {
        let drives = files
            .list_shared_drives(account_id, refresh)
            .await
            .context("failed to list Shared Drives")?;
        if json {
            println!("{}", serde_json::to_string_pretty(&drives)?);
        } else if drives.is_empty() {
            println!("No Shared Drives found.");
        } else {
            for drv in &drives {
                println!("{} | {}", drv.drive_id, drv.name);
            }
        }
        return Ok(());
    }

    let items = match normalized.as_str() {
        "my-drive" | "folder" => {
            let folder = folder_id.unwrap_or(if drive_id == "my_drive" {
                "root"
            } else {
                drive_id
            });
            files
                .list_folder(account_id, drive_id, folder, refresh)
                .await
                .context("failed to list folder")?
        }
        "shared" | "recents" | "starred" | "trash" => files
            .list_view(account_id, &normalized, refresh)
            .await
            .with_context(|| format!("failed to list view '{normalized}'"))?,
        other => bail!(
            "unsupported --view '{other}' (expected my-drive|shared|shared-drives|recents|starred|trash)"
        ),
    };

    print_node_list(&items, json)
}

pub(crate) async fn cmd_search(
    files: &FilesProxy<'_>,
    account_id: &str,
    query: &str,
    local_only: bool,
    json: bool,
) -> Result<()> {
    let items = files
        .search_files(account_id, query, local_only)
        .await
        .context("search failed")?;
    print_node_list(&items, json)
}

pub(crate) async fn cmd_mkdir(
    files: &FilesProxy<'_>,
    account_id: &str,
    name: &str,
    parent_id: &str,
    json: bool,
) -> Result<()> {
    let node = files
        .create_folder(account_id, parent_id, name)
        .await
        .context("failed to create folder")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&node)?);
    } else {
        println!("created folder {} ({})", node.name, node.file_id);
    }
    Ok(())
}

pub(crate) async fn cmd_mv(
    files: &FilesProxy<'_>,
    account_id: &str,
    file_ids: Vec<String>,
    target_parent_id: &str,
    json: bool,
) -> Result<()> {
    let outcomes = files
        .batch_move(account_id, file_ids, target_parent_id)
        .await
        .context("batch move failed")?;
    print_batch_outcomes(&outcomes, json)
}

pub(crate) async fn cmd_cp(
    files: &FilesProxy<'_>,
    account_id: &str,
    file_ids: Vec<String>,
    target_parent_id: &str,
    new_name: Option<&str>,
    json: bool,
) -> Result<()> {
    if file_ids.len() == 1 && new_name.is_some() {
        let copied = files
            .copy_file(
                account_id,
                &file_ids[0],
                target_parent_id,
                new_name.unwrap_or(""),
            )
            .await
            .context("copy failed")?;
        if json {
            println!("{}", serde_json::to_string_pretty(&copied)?);
        } else {
            println!("copied {} ({})", copied.name, copied.file_id);
        }
        return Ok(());
    }

    let outcomes = files
        .batch_copy(account_id, file_ids, target_parent_id)
        .await
        .context("batch copy failed")?;
    print_batch_outcomes(&outcomes, json)
}

pub(crate) async fn cmd_trash(
    files: &FilesProxy<'_>,
    account_id: &str,
    file_ids: Vec<String>,
    json: bool,
) -> Result<()> {
    let outcomes = files
        .batch_trash(account_id, file_ids)
        .await
        .context("batch trash failed")?;
    print_batch_outcomes(&outcomes, json)
}

pub(crate) async fn cmd_restore(
    files: &FilesProxy<'_>,
    account_id: &str,
    file_ids: Vec<String>,
    json: bool,
) -> Result<()> {
    let outcomes = files
        .batch_restore(account_id, file_ids)
        .await
        .context("batch restore failed")?;
    print_batch_outcomes(&outcomes, json)
}

pub(crate) async fn cmd_info(
    files: &FilesProxy<'_>,
    account_id: &str,
    file_id: &str,
    refresh: bool,
    json: bool,
) -> Result<()> {
    let file = files
        .get_file_info(account_id, file_id, refresh)
        .await
        .context("failed to get file info")?;
    let revisions = files
        .list_revisions(account_id, file_id)
        .await
        .unwrap_or_default();
    let permissions = files
        .list_permissions(account_id, file_id)
        .await
        .unwrap_or_default();

    let out = FileInfoOutput {
        file,
        revisions,
        permissions,
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        println!("id: {}", out.file.file_id);
        println!("name: {}", out.file.name);
        println!("mime: {}", out.file.mime_type);
        println!("size: {} B", out.file.size_bytes);
        println!(
            "trashed: {} | starred: {}",
            out.file.trashed, out.file.starred
        );
        if !out.file.sha256_checksum.is_empty() {
            println!("sha256: {}", out.file.sha256_checksum);
        }
        if !out.file.md5_checksum.is_empty() {
            println!("md5: {}", out.file.md5_checksum);
        }
        println!(
            "revisions: {} | permissions: {}",
            out.revisions.len(),
            out.permissions.len()
        );
    }
    Ok(())
}

pub(crate) async fn cmd_export(
    files: &FilesProxy<'_>,
    account_id: &str,
    file_id: &str,
    export_mime: &str,
    dest_path: &str,
    json: bool,
) -> Result<()> {
    let outcome = files
        .export_workspace_file(account_id, file_id, export_mime, dest_path)
        .await
        .context("Workspace export failed")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&outcome)?);
    } else if outcome.exported {
        println!(
            "exported {} ({} bytes via {})",
            outcome.output_path, outcome.bytes_written, outcome.method
        );
    } else {
        println!(
            "export unavailable via API ({}); open in browser: {}",
            outcome.message, outcome.fallback_web_url
        );
    }
    if !outcome.exported {
        bail!("Workspace export requires browser fallback");
    }
    Ok(())
}

pub(crate) async fn cmd_quota(
    files: &FilesProxy<'_>,
    account_id: &str,
    refresh: bool,
    json: bool,
) -> Result<()> {
    let quota: StorageQuotaDto = files
        .get_quota(account_id, refresh)
        .await
        .context("failed to query storage quota")?;
    if json {
        println!("{}", serde_json::to_string_pretty(&quota)?);
    } else if quota.has_limit {
        println!(
            "usage={} B / limit={} B (drive={} B, trash={} B)",
            quota.usage_bytes,
            quota.limit_bytes,
            quota.usage_in_drive_bytes,
            quota.usage_in_trash_bytes
        );
    } else {
        println!(
            "usage={} B / unlimited (drive={} B, trash={} B)",
            quota.usage_bytes, quota.usage_in_drive_bytes, quota.usage_in_trash_bytes
        );
    }
    Ok(())
}

pub(crate) async fn cmd_download(
    files: &FilesProxy<'_>,
    account_id: &str,
    file_ids: Vec<String>,
    out_path: &str,
    acknowledge_abuse: bool,
    json: bool,
) -> Result<()> {
    if file_ids.len() == 1 && !Path::new(out_path).is_dir() {
        let dl = files
            .download_file(account_id, &file_ids[0], out_path, acknowledge_abuse)
            .await
            .context("download failed")?;
        if json {
            println!("{}", serde_json::to_string_pretty(&dl)?);
        } else if dl.downloaded {
            println!(
                "downloaded {} ({} bytes, sha256={})",
                dl.output_path, dl.bytes_written, dl.sha256_hex
            );
        } else {
            println!("download blocked: {}", dl.message);
        }
        if !dl.downloaded {
            bail!("{}", dl.message);
        }
        return Ok(());
    }

    let outcomes = files
        .batch_download(account_id, file_ids, out_path, acknowledge_abuse)
        .await
        .context("batch download failed")?;
    print_batch_outcomes(&outcomes, json)
}

pub(crate) async fn cmd_upload(
    files: &FilesProxy<'_>,
    account_id: &str,
    local_paths: Vec<String>,
    parent_id: &str,
    json: bool,
) -> Result<()> {
    let outcomes = files
        .batch_upload(account_id, local_paths, parent_id)
        .await
        .context("batch upload failed")?;
    print_batch_outcomes(&outcomes, json)
}

fn print_node_list(items: &[DriveNodeDto], json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(items)?);
    } else if items.is_empty() {
        println!("(empty)");
    } else {
        for item in items {
            let kind = if item.is_folder {
                "DIR "
            } else if item.is_workspace_doc {
                "DOC "
            } else if item.is_shortcut {
                "LINK"
            } else {
                "FILE"
            };
            println!(
                "{kind} | {:<20} | {:>10} B | {}",
                item.file_id, item.size_bytes, item.name
            );
        }
    }
    Ok(())
}

fn print_batch_outcomes(outcomes: &[BatchItemOutcomeDto], json: bool) -> Result<()> {
    let succeeded = outcomes.iter().filter(|o| o.ok).count();
    let failed = outcomes.len().saturating_sub(succeeded);
    let summary = BatchSummaryOutput {
        total: outcomes.len(),
        succeeded,
        failed,
        items: outcomes.to_vec(),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        for item in outcomes {
            let tag = if item.ok { "OK " } else { "ERR" };
            println!(
                "{tag} | {} | {} | {}",
                item.item_id, item.result_id, item.message
            );
        }
        println!(
            "summary: total={} succeeded={} failed={}",
            summary.total, summary.succeeded, summary.failed
        );
    }
    if failed > 0 {
        bail!(
            "batch completed with {failed} failure(s) out of {}",
            outcomes.len()
        );
    }
    Ok(())
}
