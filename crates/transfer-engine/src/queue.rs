use crate::error::TransferError;
use clonedrive_core::JobId;
use clonedrive_storage::{
    AccountStateDb, RecoveryReport, TransferDirection, TransferJobRecord, TransferJobState,
    TransferPriority, recover_storage_state,
};
use std::path::Path;
use std::time::Instant;

/// Default resumable upload chunk size (8 MiB, multiple of 256 KiB).
pub const DEFAULT_UPLOAD_CHUNK_BYTES: u64 = 8 * 1024 * 1024;

/// Mandatory Google Drive resumable upload alignment granularity (256 KiB).
pub const UPLOAD_CHUNK_ALIGNMENT_BYTES: u64 = 256 * 1024;

/// Summary returned by [`recover_transfer_queue_on_boot`] (`PERF-10`, `TS-07`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootRecoveryReport {
    pub storage_journal: RecoveryReport,
    pub jobs_requeued: usize,
    pub elapsed_ms: u64,
}

/// Validates and aligns an upload chunk size to a multiple of 256 KiB (`XFER-02`).
pub const fn align_chunk_size(requested: u64) -> u64 {
    if requested < UPLOAD_CHUNK_ALIGNMENT_BYTES {
        UPLOAD_CHUNK_ALIGNMENT_BYTES
    } else {
        (requested / UPLOAD_CHUNK_ALIGNMENT_BYTES) * UPLOAD_CHUNK_ALIGNMENT_BYTES
    }
}

/// Executes full idempotent boot recovery on an account's `state.sqlite` (`TS-07`, `PERF-10`):
/// 1. Replays or rolls back unfinished `storage_journal` entries (`recover_storage_state`).
/// 2. Transitions every interrupted `active` transfer job back to `queued` so transfers resume
///    automatically from their persisted byte offsets / resumable session URIs.
pub fn recover_transfer_queue_on_boot(
    db: &mut AccountStateDb,
    staging_dir: &Path,
) -> Result<BootRecoveryReport, TransferError> {
    let started = Instant::now();
    let storage_journal = recover_storage_state(db, staging_dir)?;
    let jobs_requeued = db.recover_interrupted_transfer_jobs()?;
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

    tracing::info!(
        preparing_cleaned = storage_journal.preparing_cleaned,
        staged_replayed = storage_journal.staged_replayed,
        staged_rolled_back = storage_journal.staged_rolled_back,
        committed_cleaned = storage_journal.committed_cleaned,
        jobs_requeued,
        elapsed_ms,
        "completed persistent transfer queue boot recovery"
    );

    Ok(BootRecoveryReport {
        storage_journal,
        jobs_requeued,
        elapsed_ms,
    })
}

/// Helper builder for creating a new persistent download job.
#[allow(clippy::too_many_arguments)]
pub fn new_download_job(
    file_id: impl Into<String>,
    local_path: impl Into<String>,
    total_bytes: u64,
    expected_sha256: Option<String>,
    expected_md5: Option<String>,
    remote_name: Option<String>,
    mime_type: Option<String>,
    is_workspace_doc: bool,
    acknowledge_abuse: bool,
    priority: TransferPriority,
) -> TransferJobRecord {
    TransferJobRecord {
        job_id: JobId::new(),
        direction: if is_workspace_doc {
            TransferDirection::Export
        } else {
            TransferDirection::Download
        },
        file_id: file_id.into(),
        local_path: local_path.into(),
        total_bytes,
        transferred_bytes: 0,
        chunk_size: DEFAULT_UPLOAD_CHUNK_BYTES,
        resumable_session_uri: None,
        expected_sha256,
        expected_md5,
        remote_parent_id: None,
        remote_name,
        mime_type,
        is_workspace_doc,
        acknowledge_abuse,
        priority,
        state: TransferJobState::Queued,
        attempt_count: 0,
        next_retry_at: None,
        last_error: None,
        created_at: 0,
        updated_at: 0,
    }
}

/// Helper builder for creating a new persistent resumable upload job.
#[allow(clippy::too_many_arguments)]
pub fn new_upload_job(
    local_path: impl Into<String>,
    remote_parent_id: Option<String>,
    remote_name: impl Into<String>,
    mime_type: impl Into<String>,
    existing_file_id: Option<String>,
    total_bytes: u64,
    chunk_size: u64,
    priority: TransferPriority,
) -> TransferJobRecord {
    TransferJobRecord {
        job_id: JobId::new(),
        direction: TransferDirection::Upload,
        file_id: existing_file_id.unwrap_or_default(),
        local_path: local_path.into(),
        total_bytes,
        transferred_bytes: 0,
        chunk_size: align_chunk_size(chunk_size),
        resumable_session_uri: None,
        expected_sha256: None,
        expected_md5: None,
        remote_parent_id,
        remote_name: Some(remote_name.into()),
        mime_type: Some(mime_type.into()),
        is_workspace_doc: false,
        acknowledge_abuse: false,
        priority,
        state: TransferJobState::Queued,
        attempt_count: 0,
        next_retry_at: None,
        last_error: None,
        created_at: 0,
        updated_at: 0,
    }
}
