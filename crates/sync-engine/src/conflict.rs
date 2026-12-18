use crate::{SyncError, SyncPathGuard};
use clonedrive_core::JobId;
use clonedrive_drive_api::{DriveFile, DriveRevision};
use clonedrive_storage::{
    AccountStateDb, ConflictRecord, TransferDirection, TransferJobRecord, TransferJobState,
    TransferPriority,
};
use clonedrive_transfer_engine::{
    AccountTransferContext, AtomicStagingWriter, ChecksumExpectation, TransferEngine,
    hash_file_streaming,
};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const LINUX_NAME_MAX: usize = 255;

/// Outcome of the mandatory 2-stage non-atomic `headRevisionId` upload defense (`T-T03`, `TS-05`, `AGENTS.md` §3.7).
#[derive(Debug, Clone)]
pub enum TwoStageUploadOutcome {
    /// Clean commit with zero intervening server revisions between `base_head_rev` and the uploaded revision.
    CleanCommit { file: DriveFile },
    /// Stage 1 pre-flight detected remote divergence BEFORE uploading; local edit preserved as conflict copy
    /// and remote latest version downloaded atomically.
    PreFlightConflict {
        remote_head_rev: String,
        local_conflict_copy: PathBuf,
        conflict_id: String,
    },
    /// Stage 2 post-upload `revisions.list` lineage verification detected an intervening remote revision
    /// written during the TOCTOU window; concurrent revision preserved in a local conflict copy and pinned
    /// via `keepForever=true` where permitted.
    PostUploadToctouConflict {
        uploaded_file: DriveFile,
        intervening_revision_ids: Vec<String>,
        remote_conflict_copies: Vec<PathBuf>,
        keep_forever_pinned: bool,
        conflict_ids: Vec<String>,
    },
    /// Network ambiguity occurred mid/post-upload; local edit conservatively uploaded as a new
    /// conflict-suffixed file instead of risking a silent overwrite (`TS-06`).
    AmbiguousUploadPreservedAsCopy {
        conflict_file: DriveFile,
        conflict_id: String,
    },
}

/// Builds a deterministic conflict-copy relative path preserving parent directory and file extension
/// while clamping the filename strictly to Linux `NAME_MAX` (255 bytes).
pub fn build_conflict_copy_rel_path(original_rel: &Path, tag: &str) -> PathBuf {
    let parent = original_rel.parent().unwrap_or_else(|| Path::new(""));
    let orig_name = original_rel
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let safe_tag: String = tag
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let suffix = format!(" (conflict {safe_tag})");

    let final_name = if let Some((stem, ext)) = orig_name.rsplit_once('.')
        && !stem.is_empty()
        && !ext.is_empty()
    {
        let max_stem = LINUX_NAME_MAX.saturating_sub(suffix.len() + 1 + ext.len());
        let trimmed = truncate_utf8(stem, max_stem);
        format!("{trimmed}{suffix}.{ext}")
    } else {
        let max_base = LINUX_NAME_MAX.saturating_sub(suffix.len());
        let trimmed = truncate_utf8(orig_name, max_base);
        format!("{trimmed}{suffix}")
    };

    parent.join(final_name)
}

/// Inspects an ordered `revisions.list` slice to detect ANY intervening server revision committed
/// strictly between `base_head_rev` and `uploaded_head_rev` (`T-T03`, `TS-05`).
pub fn find_intervening_revisions(
    revisions: &[DriveRevision],
    base_head_rev: &str,
    uploaded_head_rev: &str,
) -> Vec<String> {
    if base_head_rev.is_empty()
        || uploaded_head_rev.is_empty()
        || base_head_rev == uploaded_head_rev
    {
        return Vec::new();
    }
    let Some(base_idx) = revisions.iter().position(|r| r.id == base_head_rev) else {
        return Vec::new();
    };
    let Some(up_idx) = revisions.iter().position(|r| r.id == uploaded_head_rev) else {
        return Vec::new();
    };
    if up_idx <= base_idx + 1 {
        return Vec::new();
    }
    revisions[(base_idx + 1)..up_idx]
        .iter()
        .map(|r| r.id.clone())
        .collect()
}

/// Executes a 2-stage non-atomic TOCTOU-protected upload update for an existing remote `file_id`
/// (`AGENTS.md` §3.7, `T-T03`, `TS-05`, `T-R01`):
///
/// 1. **Stage 1 (Pre-Flight):** Verifies live `headRevisionId` against `base_head_rev`. If diverged
///    with differing checksum, aborts overwrite, saves local edit into a conflict copy, downloads
///    remote latest atomically, and records conflict + audit log.
/// 2. **Stage 2 (Post-Upload Lineage):** Uploads via `TransferEngine`, then queries `revisions.list`
///    for any intervening revision created during the TOCTOU upload window. If found, marks
///    `keepForever=true` (best-effort), downloads the intervening revision into an atomic conflict
///    copy, and records conflict + audit log — **zero silent overwrites**.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub async fn upload_with_two_stage_conflict_defense(
    engine: &TransferEngine,
    ctx: &AccountTransferContext,
    guard: &SyncPathGuard,
    root_id: &str,
    file_id: &str,
    relative_path: &Path,
    base_head_rev: Option<&str>,
    local_sha256: &str,
    parent_folder_id: &str,
    chunk_size: u64,
) -> Result<TwoStageUploadOutcome, SyncError> {
    let abs_local = guard.resolve_contained_path(relative_path)?;
    // Verify file is not a symlink right before upload (`T-T02`, `O_NOFOLLOW`)
    let _ = guard.open_file_nofollow(relative_path)?;
    let local_meta = fs::symlink_metadata(&abs_local).map_err(|e| SyncError::io(&abs_local, e))?;
    let total_bytes = local_meta.len();
    let local_mtime = local_meta.mtime();
    let remote_name = relative_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_owned();

    // --- STAGE 1: Pre-Flight headRevisionId Check ---
    if let Some(expected_rev) = base_head_rev {
        let live = ctx.drive.files_get(file_id).await?;
        let live_rev = live.head_revision_id.as_deref().unwrap_or("");
        let live_sha = live.sha256_checksum.as_deref().unwrap_or("");
        if !live_rev.is_empty() && live_rev != expected_rev && live_sha != local_sha256 {
            // Remote changed before upload! Preserve local edit in conflict copy and fetch remote.
            let conflict_rel =
                build_conflict_copy_rel_path(relative_path, &format!("local-{}", unix_now_secs()));
            let conflict_abs = guard.resolve_contained_path(&conflict_rel)?;
            if let Some(parent) = conflict_abs.parent() {
                fs::create_dir_all(parent).map_err(|e| SyncError::io(parent, e))?;
            }
            fs::copy(&abs_local, &conflict_abs).map_err(|e| SyncError::io(&conflict_abs, e))?;

            // Atomically download remote version into original path via TransferEngine
            let dl_job = TransferJobRecord {
                job_id: JobId::new(),
                direction: TransferDirection::Download,
                file_id: file_id.to_owned(),
                local_path: abs_local.to_string_lossy().into_owned(),
                total_bytes: live.size.unwrap_or(0),
                transferred_bytes: 0,
                chunk_size,
                resumable_session_uri: None,
                expected_sha256: live.sha256_checksum.clone(),
                expected_md5: live.md5_checksum.clone(),
                remote_parent_id: None,
                remote_name: Some(live.name.clone()),
                mime_type: None,
                is_workspace_doc: false,
                acknowledge_abuse: false,
                priority: TransferPriority::MirrorSync,
                state: TransferJobState::Queued,
                attempt_count: 0,
                next_retry_at: None,
                last_error: None,
                created_at: unix_now_secs(),
                updated_at: unix_now_secs(),
            };
            {
                let mut db = ctx
                    .state_db
                    .lock()
                    .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
                db.insert_transfer_job(&dl_job)?;
            }
            engine.execute_job(ctx, dl_job).await?;

            let conflict_id = Uuid::new_v4().to_string();
            let remote_digest =
                hash_file_streaming(&abs_local).map_err(|e| SyncError::io(&abs_local, e))?;
            let remote_mtime = fs::symlink_metadata(&abs_local).map_or(0, |m| m.mtime());
            {
                let mut db = ctx
                    .state_db
                    .lock()
                    .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
                db.insert_conflict(&ConflictRecord {
                    conflict_id: conflict_id.clone(),
                    root_id: root_id.to_owned(),
                    file_id: file_id.to_owned(),
                    local_path: abs_local.to_string_lossy().into_owned(),
                    conflict_copy_path: conflict_abs.to_string_lossy().into_owned(),
                    reason: format!(
                        "Pre-flight conflict: remote headRevisionId changed from {expected_rev} to {live_rev}"
                    ),
                    local_sha256: Some(remote_digest.sha256_hex),
                    conflict_copy_sha256: Some(local_sha256.to_owned()),
                    local_mtime: Some(remote_mtime),
                    conflict_copy_mtime: Some(local_mtime),
                    detected_at: unix_now_secs(),
                    resolved_at: None,
                    resolution: None,
                })?;
                db.append_sync_audit(
                    root_id,
                    "preflight_conflict",
                    Some(file_id),
                    Some(&relative_path.to_string_lossy()),
                    &format!(
                        "Preserved local edit at {} (base {expected_rev} vs remote {live_rev})",
                        conflict_rel.display()
                    ),
                )?;
            }

            return Ok(TwoStageUploadOutcome::PreFlightConflict {
                remote_head_rev: live_rev.to_owned(),
                local_conflict_copy: conflict_rel,
                conflict_id,
            });
        }
    }

    // --- STAGE 2: Resumable Upload + Post-Upload revisions.list Lineage Verification ---
    let upload_job = TransferJobRecord {
        job_id: JobId::new(),
        direction: TransferDirection::Upload,
        file_id: file_id.to_owned(),
        local_path: abs_local.to_string_lossy().into_owned(),
        total_bytes,
        transferred_bytes: 0,
        chunk_size,
        resumable_session_uri: None,
        expected_sha256: Some(local_sha256.to_owned()),
        expected_md5: None,
        remote_parent_id: Some(parent_folder_id.to_owned()),
        remote_name: Some(remote_name.clone()),
        mime_type: Some("application/octet-stream".to_owned()),
        is_workspace_doc: false,
        acknowledge_abuse: false,
        priority: TransferPriority::MirrorSync,
        state: TransferJobState::Queued,
        attempt_count: 0,
        next_retry_at: None,
        last_error: None,
        created_at: unix_now_secs(),
        updated_at: unix_now_secs(),
    };
    {
        let mut db = ctx
            .state_db
            .lock()
            .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
        db.insert_transfer_job(&upload_job)?;
    }

    let uploaded_file = match engine.execute_job(ctx, upload_job).await {
        Ok(Some(file)) => file,
        Ok(None) => {
            return Err(SyncError::InvalidConfig(
                "resumable upload returned no DriveFile metadata".into(),
            ));
        }
        Err(err) => {
            // Conservative ambiguity defense (`TS-06`): if update failed due to ambiguous transport,
            // upload local edit as a brand-new conflict copy instead of overwriting blindly.
            if matches!(
                err,
                clonedrive_transfer_engine::TransferError::DriveApi(
                    clonedrive_drive_api::DriveApiError::Http(_)
                )
            ) {
                let copy_rel = build_conflict_copy_rel_path(
                    relative_path,
                    &format!("local-ambiguous-{}", unix_now_secs()),
                );
                let copy_name = copy_rel
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("conflict-upload")
                    .to_owned();
                let copy_job = TransferJobRecord {
                    job_id: JobId::new(),
                    direction: TransferDirection::Upload,
                    file_id: String::new(),
                    local_path: abs_local.to_string_lossy().into_owned(),
                    total_bytes,
                    transferred_bytes: 0,
                    chunk_size,
                    resumable_session_uri: None,
                    expected_sha256: Some(local_sha256.to_owned()),
                    expected_md5: None,
                    remote_parent_id: Some(parent_folder_id.to_owned()),
                    remote_name: Some(copy_name),
                    mime_type: Some("application/octet-stream".to_owned()),
                    is_workspace_doc: false,
                    acknowledge_abuse: false,
                    priority: TransferPriority::MirrorSync,
                    state: TransferJobState::Queued,
                    attempt_count: 0,
                    next_retry_at: None,
                    last_error: None,
                    created_at: unix_now_secs(),
                    updated_at: unix_now_secs(),
                };
                {
                    let mut db = ctx
                        .state_db
                        .lock()
                        .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
                    db.insert_transfer_job(&copy_job)?;
                }
                if let Ok(Some(conflict_file)) = engine.execute_job(ctx, copy_job).await {
                    let conflict_id = Uuid::new_v4().to_string();
                    let mut db = ctx
                        .state_db
                        .lock()
                        .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
                    db.insert_conflict(&ConflictRecord {
                        conflict_id: conflict_id.clone(),
                        root_id: root_id.to_owned(),
                        file_id: file_id.to_owned(),
                        local_path: abs_local.to_string_lossy().into_owned(),
                        conflict_copy_path: copy_rel.to_string_lossy().into_owned(),
                        reason: format!(
                            "Ambiguous upload response ({err}); preserved local edit as remote conflict copy {}",
                            conflict_file.id
                        ),
                        local_sha256: Some(local_sha256.to_owned()),
                        conflict_copy_sha256: Some(local_sha256.to_owned()),
                        local_mtime: Some(local_mtime),
                        conflict_copy_mtime: Some(local_mtime),
                        detected_at: unix_now_secs(),
                        resolved_at: None,
                        resolution: None,
                    })?;
                    db.append_sync_audit(
                        root_id,
                        "ambiguous_upload_preserved",
                        Some(file_id),
                        Some(&relative_path.to_string_lossy()),
                        &format!("Created remote conflict copy {}", conflict_file.id),
                    )?;
                    return Ok(TwoStageUploadOutcome::AmbiguousUploadPreservedAsCopy {
                        conflict_file,
                        conflict_id,
                    });
                }
            }
            return Err(SyncError::Transfer(err));
        }
    };

    // Post-upload `revisions.list` lineage verification!
    if let (Some(base_rev), Some(new_rev)) =
        (base_head_rev, uploaded_file.head_revision_id.as_deref())
    {
        let revisions = ctx.drive.revisions_list(file_id).await?;
        let intervening = find_intervening_revisions(&revisions, base_rev, new_rev);
        if !intervening.is_empty() {
            let mut keep_forever_pinned = false;
            let mut remote_conflict_copies = Vec::new();
            let mut conflict_ids = Vec::new();

            for rev_id in &intervening {
                // Best-effort `keepForever=true` so Google Drive does not auto-purge the raced revision
                if ctx
                    .drive
                    .revisions_set_keep_forever(file_id, rev_id, true)
                    .await
                    .is_ok()
                {
                    keep_forever_pinned = true;
                }

                // Download the raced concurrent revision bytes and stage atomically to a conflict copy
                let raced_bytes = ctx.drive.revisions_download_bytes(file_id, rev_id).await?;
                let copy_rel =
                    build_conflict_copy_rel_path(relative_path, &format!("remote-{rev_id}"));
                let copy_abs = guard.resolve_contained_path(&copy_rel)?;

                let copy_digest = {
                    let mut db = ctx
                        .state_db
                        .lock()
                        .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
                    let mut writer = AtomicStagingWriter::open_or_resume(
                        &mut db, file_id, &copy_abs, None, None,
                    )?;
                    writer.write_chunk(&raced_bytes)?;
                    writer.commit(
                        &mut db,
                        &ChecksumExpectation::Binary {
                            expected_sha256: None,
                            expected_md5: None,
                        },
                        &ctx.quarantine_dir,
                    )?
                };

                let copy_mtime =
                    fs::symlink_metadata(&copy_abs).map_or_else(|_| unix_now_secs(), |m| m.mtime());
                let conflict_id = Uuid::new_v4().to_string();
                {
                    let mut db = ctx
                        .state_db
                        .lock()
                        .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
                    db.insert_conflict(&ConflictRecord {
                        conflict_id: conflict_id.clone(),
                        root_id: root_id.to_owned(),
                        file_id: file_id.to_owned(),
                        local_path: abs_local.to_string_lossy().into_owned(),
                        conflict_copy_path: copy_abs.to_string_lossy().into_owned(),
                        reason: format!(
                            "TOCTOU post-upload race detected: concurrent remote revision {rev_id} landed between base {base_rev} and upload {new_rev}"
                        ),
                        local_sha256: Some(local_sha256.to_owned()),
                        conflict_copy_sha256: Some(copy_digest.sha256_hex),
                        local_mtime: Some(local_mtime),
                        conflict_copy_mtime: Some(copy_mtime),
                        detected_at: unix_now_secs(),
                        resolved_at: None,
                        resolution: None,
                    })?;
                    db.append_sync_audit(
                        root_id,
                        "toctou_race_preserved",
                        Some(file_id),
                        Some(&relative_path.to_string_lossy()),
                        &format!(
                            "Detected intervening revision {rev_id} between {base_rev} and {new_rev}; saved copy at {} (keepForever={keep_forever_pinned})",
                            copy_rel.display()
                        ),
                    )?;
                }

                remote_conflict_copies.push(copy_rel);
                conflict_ids.push(conflict_id);
            }

            return Ok(TwoStageUploadOutcome::PostUploadToctouConflict {
                uploaded_file,
                intervening_revision_ids: intervening,
                remote_conflict_copies,
                keep_forever_pinned,
                conflict_ids,
            });
        }
    }

    Ok(TwoStageUploadOutcome::CleanCommit {
        file: uploaded_file,
    })
}

/// Records a local-vs-remote divergence conflict into SQLite + audit trail (`T-R01`).
#[allow(clippy::too_many_arguments)]
pub fn record_divergence_conflict(
    db: &mut AccountStateDb,
    root_id: &str,
    file_id: &str,
    abs_local: &Path,
    abs_conflict_copy: &Path,
    reason: &str,
    local_sha256: Option<String>,
    conflict_copy_sha256: Option<String>,
) -> Result<String, SyncError> {
    let conflict_id = Uuid::new_v4().to_string();
    let local_mtime = fs::symlink_metadata(abs_local).ok().map(|m| m.mtime());
    let copy_mtime = fs::symlink_metadata(abs_conflict_copy)
        .ok()
        .map(|m| m.mtime());

    db.insert_conflict(&ConflictRecord {
        conflict_id: conflict_id.clone(),
        root_id: root_id.to_owned(),
        file_id: file_id.to_owned(),
        local_path: abs_local.to_string_lossy().into_owned(),
        conflict_copy_path: abs_conflict_copy.to_string_lossy().into_owned(),
        reason: reason.to_owned(),
        local_sha256,
        conflict_copy_sha256,
        local_mtime,
        conflict_copy_mtime: copy_mtime,
        detected_at: unix_now_secs(),
        resolved_at: None,
        resolution: None,
    })?;
    db.append_sync_audit(
        root_id,
        "conflict_detected",
        Some(file_id),
        Some(&abs_local.to_string_lossy()),
        reason,
    )?;
    Ok(conflict_id)
}

fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
