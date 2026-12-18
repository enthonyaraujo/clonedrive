use crate::{AccountStateDb, StorageError};
use clonedrive_core::JobId;
use rusqlite::OptionalExtension;
use std::time::{SystemTime, UNIX_EPOCH};

/// Direction of a persistent transfer job (`transfer_jobs.direction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirection {
    Upload,
    Download,
    Export,
}

impl TransferDirection {
    /// Canonical SQLite string representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::Download => "download",
            Self::Export => "export",
        }
    }

    /// Parses a persisted SQLite direction string.
    pub fn parse(raw: &str) -> Result<Self, StorageError> {
        match raw {
            "upload" => Ok(Self::Upload),
            "download" => Ok(Self::Download),
            "export" => Ok(Self::Export),
            other => Err(StorageError::InvalidJournalValue {
                field: "direction",
                value: other.to_owned(),
            }),
        }
    }
}

/// Persistent lifecycle state of a transfer job (`transfer_jobs.state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferJobState {
    Queued,
    Active,
    Paused,
    Failed,
    Completed,
    Cancelled,
}

impl TransferJobState {
    /// Canonical SQLite string representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Failed => "failed",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Parses a persisted SQLite transfer state string.
    pub fn parse(raw: &str) -> Result<Self, StorageError> {
        match raw {
            "queued" => Ok(Self::Queued),
            "active" => Ok(Self::Active),
            "paused" => Ok(Self::Paused),
            "failed" => Ok(Self::Failed),
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(StorageError::InvalidJournalValue {
                field: "state",
                value: other.to_owned(),
            }),
        }
    }
}

/// Priority lanes for transfer scheduling (`ARCHITECTURE.md` §4.4, `T4.2`).
///
/// Higher integer value = scheduled first:
/// `FuseOnDemand (40) > Interactive (30) > MirrorSync (20) > OfflinePin (10)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TransferPriority {
    OfflinePin = 10,
    MirrorSync = 20,
    Interactive = 30,
    FuseOnDemand = 40,
}

impl TransferPriority {
    /// Returns the numeric priority stored in SQLite (`ORDER BY priority DESC`).
    pub const fn as_i32(self) -> i32 {
        self as i32
    }

    /// Maps an arbitrary stored integer into the nearest priority lane.
    pub const fn from_i32(val: i32) -> Self {
        if val >= 40 {
            Self::FuseOnDemand
        } else if val >= 30 {
            Self::Interactive
        } else if val >= 20 {
            Self::MirrorSync
        } else {
            Self::OfflinePin
        }
    }
}

/// Persistent transfer queue job stored in per-account `state.sqlite` (`transfer_jobs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferJobRecord {
    pub job_id: JobId,
    pub direction: TransferDirection,
    pub file_id: String,
    pub local_path: String,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub chunk_size: u64,
    pub resumable_session_uri: Option<String>,
    pub expected_sha256: Option<String>,
    pub expected_md5: Option<String>,
    pub remote_parent_id: Option<String>,
    pub remote_name: Option<String>,
    pub mime_type: Option<String>,
    pub is_workspace_doc: bool,
    pub acknowledge_abuse: bool,
    pub priority: TransferPriority,
    pub state: TransferJobState,
    pub attempt_count: u32,
    pub next_retry_at: Option<i64>,
    pub last_error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

const SELECT_JOB_COLS: &str = r"
    job_id, direction, file_id, local_path, total_bytes, transferred_bytes,
    chunk_size, resumable_session_uri, expected_sha256, expected_md5,
    remote_parent_id, remote_name, mime_type, is_workspace_doc, acknowledge_abuse,
    priority, state, attempt_count, next_retry_at, last_error, created_at, updated_at
";

impl AccountStateDb {
    /// Persists a newly enqueued transfer job under `PRAGMA synchronous = FULL` (`XFER-04`).
    pub fn insert_transfer_job(&mut self, job: &TransferJobRecord) -> Result<(), StorageError> {
        self.insert_owned_job(job, false)
    }

    /// Called under the account mutex after the reconciler checked the remote revision.
    /// Only the reconciler may resume these uploads and commit their sync baseline.
    pub fn claim_sync_upload(
        &mut self,
        mut job: TransferJobRecord,
    ) -> Result<Option<TransferJobRecord>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_JOB_COLS} FROM transfer_jobs
            WHERE sync_owned = 1 AND state IN ('queued', 'active', 'paused')
            AND local_path = ?1 LIMIT 1"
        );
        let previous = self
            .connection()
            .query_row(&sql, [&job.local_path], map_raw_job)
            .optional()?;
        if let Some(raw) = previous {
            let mut saved = parse_raw_job(raw)?;
            if saved.state != TransferJobState::Queued {
                return Ok(None);
            }
            if saved.file_id == job.file_id
                && saved.remote_name == job.remote_name
                && saved.remote_parent_id == job.remote_parent_id
                && saved.total_bytes == job.total_bytes
                && saved.expected_sha256.is_some()
                && saved.expected_sha256 == job.expected_sha256
            {
                saved.state = TransferJobState::Active;
                self.mark_transfer_state(
                    saved.job_id,
                    saved.state,
                    None,
                    saved.attempt_count,
                    None,
                )?;
                return Ok(Some(saved));
            }
            self.mark_transfer_state(
                saved.job_id,
                TransferJobState::Cancelled,
                Some("superseded by a new sync version"),
                saved.attempt_count,
                None,
            )?;
        }
        job.state = TransferJobState::Active;
        self.insert_owned_job(&job, true)?;
        Ok(Some(job))
    }

    /// Bind the job to the observed local file, including a missing destination.
    /// A different identity on restart requires a new reconciliation or user action.
    pub fn check_transfer_version(
        &self,
        job_id: JobId,
        version: &str,
    ) -> Result<bool, StorageError> {
        let id = job_id.to_string();
        self.connection().execute(
            "UPDATE transfer_jobs SET local_version = ?1 WHERE job_id = ?2 AND local_version IS NULL",
            rusqlite::params![version, id],
        )?;
        Ok(self.connection().query_row(
            "SELECT local_version = ?1 FROM transfer_jobs WHERE job_id = ?2",
            rusqlite::params![version, id],
            |row| row.get(0),
        )?)
    }

    fn insert_owned_job(
        &mut self,
        job: &TransferJobRecord,
        sync_owned: bool,
    ) -> Result<(), StorageError> {
        let now = unix_now_secs();
        let created = if job.created_at > 0 {
            job.created_at
        } else {
            now
        };
        let updated = if job.updated_at > 0 {
            job.updated_at
        } else {
            now
        };
        self.with_durable_transaction(|tx| {
            tx.execute(
                r"
                INSERT INTO transfer_jobs (
                    job_id, direction, file_id, local_path, total_bytes, transferred_bytes,
                    chunk_size, resumable_session_uri, expected_sha256, expected_md5,
                    remote_parent_id, remote_name, mime_type, is_workspace_doc, acknowledge_abuse,
                    priority, state, attempt_count, next_retry_at, last_error, created_at, updated_at, sync_owned
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6,
                    ?7, ?8, ?9, ?10,
                    ?11, ?12, ?13, ?14, ?15,
                    ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23
                )
                ",
                rusqlite::params![
                    job.job_id.to_string(),
                    job.direction.as_str(),
                    job.file_id,
                    job.local_path,
                    i64::try_from(job.total_bytes).unwrap_or(i64::MAX),
                    i64::try_from(job.transferred_bytes).unwrap_or(i64::MAX),
                    i64::try_from(job.chunk_size).unwrap_or(i64::MAX),
                    job.resumable_session_uri,
                    job.expected_sha256,
                    job.expected_md5,
                    job.remote_parent_id,
                    job.remote_name,
                    job.mime_type,
                    i32::from(job.is_workspace_doc),
                    i32::from(job.acknowledge_abuse),
                    job.priority.as_i32(),
                    job.state.as_str(),
                    i64::from(job.attempt_count),
                    job.next_retry_at,
                    job.last_error,
                    created,
                    updated,
                    sync_owned,
                ],
            )?;
            Ok(())
        })
    }

    /// Fetches a single transfer job by `JobId`.
    pub fn get_transfer_job(
        &self,
        job_id: JobId,
    ) -> Result<Option<TransferJobRecord>, StorageError> {
        let sql = format!("SELECT {SELECT_JOB_COLS} FROM transfer_jobs WHERE job_id = ?1");
        let raw = self
            .connection()
            .query_row(&sql, [job_id.to_string()], map_raw_job)
            .optional()?;
        raw.map(parse_raw_job).transpose()
    }

    /// Caller holds the account DB mutex through lookup and job insertion.
    pub fn open_download_at(&self, path: &str) -> Result<Option<TransferJobRecord>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_JOB_COLS} FROM transfer_jobs
            WHERE state IN ('active', 'queued', 'paused') AND direction IN ('download','export')
              AND local_path = ?1 LIMIT 1"
        );
        self.connection()
            .prepare_cached(&sql)?
            .query_row([path], map_raw_job)
            .optional()?
            .map(parse_raw_job)
            .transpose()
    }

    /// Queue totals from the state index without decoding paths or history records.
    pub fn transfer_state_counts(&self) -> Result<Vec<(TransferJobState, u64)>, StorageError> {
        let mut stmt = self
            .connection()
            .prepare_cached("SELECT state, count(*) FROM transfer_jobs GROUP BY state")?;
        let mut rows = stmt.query([])?;
        let mut counts = Vec::with_capacity(6);
        while let Some(row) = rows.next()? {
            counts.push((
                TransferJobState::parse(&row.get::<_, String>(0)?)?,
                row.get::<_, i64>(1)?.unsigned_abs(),
            ));
        }
        Ok(counts)
    }

    /// Lists transfer jobs, optionally filtered by state, ordered by priority DESC then creation ASC.
    pub fn list_transfer_jobs(
        &self,
        state_filter: Option<TransferJobState>,
    ) -> Result<Vec<TransferJobRecord>, StorageError> {
        let mut out = Vec::new();
        if let Some(state) = state_filter {
            let sql = format!(
                "SELECT {SELECT_JOB_COLS} FROM transfer_jobs WHERE state = ?1 ORDER BY priority DESC, created_at ASC, job_id ASC"
            );
            let mut stmt = self.connection().prepare_cached(&sql)?;
            let rows = stmt.query_map([state.as_str()], map_raw_job)?;
            for row in rows {
                out.push(parse_raw_job(row?)?);
            }
        } else {
            let sql = format!(
                "SELECT {SELECT_JOB_COLS} FROM transfer_jobs ORDER BY priority DESC, created_at ASC, job_id ASC"
            );
            let mut stmt = self.connection().prepare_cached(&sql)?;
            let rows = stmt.query_map([], map_raw_job)?;
            for row in rows {
                out.push(parse_raw_job(row?)?);
            }
        }
        Ok(out)
    }

    /// Atomically claims the highest-priority eligible `queued` job (`next_retry_at IS NULL OR <= now`)
    /// and transitions it to `active`.
    pub fn claim_next_queued_job(
        &mut self,
        now_unix: i64,
    ) -> Result<Option<TransferJobRecord>, StorageError> {
        self.with_durable_transaction(|tx| {
            let sql = format!(
                r"
                SELECT {SELECT_JOB_COLS}
                FROM transfer_jobs
                WHERE state = 'queued' AND sync_owned = 0 AND (next_retry_at IS NULL OR next_retry_at <= ?1)
                ORDER BY priority DESC,
                    CASE WHEN created_at <= ?1 - 30 THEN 0
                         WHEN direction = 'download' AND total_bytes BETWEEN 1 AND 1048576 THEN 1
                         ELSE 2 END,
                    created_at ASC, job_id ASC
                LIMIT 1
                "
            );
            let raw = tx.query_row(&sql, [now_unix], map_raw_job).optional()?;
            let Some(raw_row) = raw else {
                return Ok(None);
            };
            let mut job = parse_raw_job(raw_row)?;
            tx.execute(
                "UPDATE transfer_jobs SET state = 'active', updated_at = ?1 WHERE job_id = ?2",
                rusqlite::params![now_unix, job.job_id.to_string()],
            )?;
            job.state = TransferJobState::Active;
            job.updated_at = now_unix;
            Ok(Some(job))
        })
    }

    /// Updates transferred byte offset, total size, and optional resumable session URI for a job.
    pub fn update_transfer_progress(
        &self,
        job_id: JobId,
        transferred_bytes: u64,
        total_bytes: u64,
        resumable_session_uri: Option<&str>,
    ) -> Result<(), StorageError> {
        let now = unix_now_secs();
        self.connection().execute(
            r"
            UPDATE transfer_jobs
            SET transferred_bytes = ?1,
                total_bytes = ?2,
                resumable_session_uri = COALESCE(?3, resumable_session_uri),
                updated_at = ?4
            WHERE job_id = ?5
            ",
            rusqlite::params![
                i64::try_from(transferred_bytes).unwrap_or(i64::MAX),
                i64::try_from(total_bytes).unwrap_or(i64::MAX),
                resumable_session_uri,
                now,
                job_id.to_string(),
            ],
        )?;
        Ok(())
    }

    /// Updates `file_id` (e.g. after a newly created Drive upload commits its remote `file_id`).
    pub fn update_transfer_file_id(
        &self,
        job_id: JobId,
        file_id: &str,
    ) -> Result<(), StorageError> {
        let now = unix_now_secs();
        self.connection().execute(
            "UPDATE transfer_jobs SET file_id = ?1, updated_at = ?2 WHERE job_id = ?3",
            rusqlite::params![file_id, now, job_id.to_string()],
        )?;
        Ok(())
    }

    /// Clears a persisted resumable upload session URI (e.g. after `404`/`410` expiry).
    pub fn clear_resumable_session_uri(&self, job_id: JobId) -> Result<(), StorageError> {
        let now = unix_now_secs();
        self.connection().execute(
            "UPDATE transfer_jobs SET resumable_session_uri = NULL, transferred_bytes = 0, updated_at = ?1 WHERE job_id = ?2",
            rusqlite::params![now, job_id.to_string()],
        )?;
        Ok(())
    }

    /// Durably transitions a transfer job's state, error message, attempt counter, and retry schedule.
    pub fn mark_transfer_state(
        &mut self,
        job_id: JobId,
        state: TransferJobState,
        last_error: Option<&str>,
        attempt_count: u32,
        next_retry_at: Option<i64>,
    ) -> Result<(), StorageError> {
        let now = unix_now_secs();
        self.with_durable_transaction(|tx| {
            tx.execute(
                r"
                UPDATE transfer_jobs
                SET state = ?1,
                    last_error = ?2,
                    attempt_count = ?3,
                    next_retry_at = ?4,
                    updated_at = ?5
                WHERE job_id = ?6
                ",
                rusqlite::params![
                    state.as_str(),
                    last_error,
                    i64::from(attempt_count),
                    next_retry_at,
                    now,
                    job_id.to_string(),
                ],
            )?;
            Ok(())
        })
    }

    /// Pauses all `active` and `queued` transfer jobs (e.g. on `ENOSPC`, daily upload quota, or
    /// network offline) under `PRAGMA synchronous = FULL` (`TS-09`, `TS-11`, `XFER-09`).
    pub fn pause_all_open_transfers(&mut self, reason: &str) -> Result<usize, StorageError> {
        let now = unix_now_secs();
        self.with_durable_transaction(|tx| {
            let affected = tx.execute(
                r"
                UPDATE transfer_jobs
                SET state = 'paused', last_error = ?1, updated_at = ?2
                WHERE state IN ('active', 'queued')
                ",
                rusqlite::params![reason, now],
            )?;
            Ok(affected)
        })
    }

    /// Resumes all `paused` transfer jobs back to `queued` under `PRAGMA synchronous = FULL`.
    pub fn resume_all_paused_transfers(&mut self) -> Result<usize, StorageError> {
        let now = unix_now_secs();
        self.with_durable_transaction(|tx| {
            let affected = tx.execute(
                r"
                UPDATE transfer_jobs
                SET state = 'queued', next_retry_at = NULL, updated_at = ?1
                WHERE state = 'paused'
                ",
                rusqlite::params![now],
            )?;
            Ok(affected)
        })
    }

    /// Boot recovery (`PERF-10`, `XFER-04`): transitions every interrupted `active` transfer job
    /// back to `queued` inside a single durable WAL transaction so interrupted uploads/downloads
    /// resume automatically from their persisted offsets/session URIs.
    pub fn recover_interrupted_transfer_jobs(&mut self) -> Result<usize, StorageError> {
        let now = unix_now_secs();
        self.with_durable_transaction(|tx| {
            let affected = tx.execute(
                "UPDATE transfer_jobs SET state = 'queued', updated_at = ?1 WHERE state = 'active'",
                rusqlite::params![now],
            )?;
            Ok(affected)
        })
    }
}

struct RawJobRow {
    job_id: String,
    direction: String,
    file_id: String,
    local_path: String,
    total_bytes: i64,
    transferred_bytes: i64,
    chunk_size: i64,
    resumable_session_uri: Option<String>,
    expected_sha256: Option<String>,
    expected_md5: Option<String>,
    remote_parent_id: Option<String>,
    remote_name: Option<String>,
    mime_type: Option<String>,
    is_workspace_doc: i32,
    acknowledge_abuse: i32,
    priority: i32,
    state: String,
    attempt_count: i64,
    next_retry_at: Option<i64>,
    last_error: Option<String>,
    created_at: i64,
    updated_at: i64,
}

fn map_raw_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawJobRow> {
    Ok(RawJobRow {
        job_id: row.get(0)?,
        direction: row.get(1)?,
        file_id: row.get(2)?,
        local_path: row.get(3)?,
        total_bytes: row.get(4)?,
        transferred_bytes: row.get(5)?,
        chunk_size: row.get(6)?,
        resumable_session_uri: row.get(7)?,
        expected_sha256: row.get(8)?,
        expected_md5: row.get(9)?,
        remote_parent_id: row.get(10)?,
        remote_name: row.get(11)?,
        mime_type: row.get(12)?,
        is_workspace_doc: row.get(13)?,
        acknowledge_abuse: row.get(14)?,
        priority: row.get(15)?,
        state: row.get(16)?,
        attempt_count: row.get(17)?,
        next_retry_at: row.get(18)?,
        last_error: row.get(19)?,
        created_at: row.get(20)?,
        updated_at: row.get(21)?,
    })
}

fn parse_raw_job(raw: RawJobRow) -> Result<TransferJobRecord, StorageError> {
    let uuid =
        uuid::Uuid::parse_str(&raw.job_id).map_err(|_| StorageError::InvalidJournalValue {
            field: "job_id",
            value: raw.job_id.clone(),
        })?;
    Ok(TransferJobRecord {
        job_id: JobId::from_uuid(uuid),
        direction: TransferDirection::parse(&raw.direction)?,
        file_id: raw.file_id,
        local_path: raw.local_path,
        total_bytes: raw.total_bytes.max(0) as u64,
        transferred_bytes: raw.transferred_bytes.max(0) as u64,
        chunk_size: raw.chunk_size.max(0) as u64,
        resumable_session_uri: raw.resumable_session_uri,
        expected_sha256: raw.expected_sha256,
        expected_md5: raw.expected_md5,
        remote_parent_id: raw.remote_parent_id,
        remote_name: raw.remote_name,
        mime_type: raw.mime_type,
        is_workspace_doc: raw.is_workspace_doc != 0,
        acknowledge_abuse: raw.acknowledge_abuse != 0,
        priority: TransferPriority::from_i32(raw.priority),
        state: TransferJobState::parse(&raw.state)?,
        attempt_count: u32::try_from(raw.attempt_count.max(0)).unwrap_or(u32::MAX),
        next_retry_at: raw.next_retry_at,
        last_error: raw.last_error,
        created_at: raw.created_at,
        updated_at: raw.updated_at,
    })
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
