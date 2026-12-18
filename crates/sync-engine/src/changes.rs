use crate::SyncError;
use clonedrive_core::{DriveId, FileId};
use clonedrive_drive_api::{
    DriveChange, DriveClient, DriveFile, ListFilesParams, is_expired_change_token_error,
};
use clonedrive_storage::{AccountStateDb, FullReconcileStats, RemoteNodeRecord};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Transparent explanation of `SYNC-04`: Google Drive push webhooks (`changes.watch`) require a
/// publicly reachable HTTPS webhook relay server, which violates our direct-to-Google,
/// zero-intermediary-server privacy architecture (`AGENTS.md` §1). Adaptive polling with instant
/// wake triggers replaces push notifications cleanly on Linux.
pub const WEBHOOK_LIMITATION_NOTE: &str = "Google Drive push webhooks (changes.watch) require an intermediary public HTTPS server and are intentionally omitted; native Linux adaptive polling with instant network/wake/UI/manual triggers is used instead (SYNC-04).";

/// Default active polling interval when changes were observed recently (`30–60 s`, `T5.2`).
pub const DEFAULT_ACTIVE_POLL_INTERVAL: Duration = Duration::from_secs(45);

/// Default idle polling interval when the drive is quiescent (`2–5 min`, `T5.2`).
pub const DEFAULT_IDLE_POLL_INTERVAL: Duration = Duration::from_secs(180);

/// Default interval between full periodic reconciliation audits (`SYNC-12`).
pub const DEFAULT_FULL_RECONCILE_INTERVAL: Duration = Duration::from_hours(6);

/// Event that wakes [`AdaptivePollScheduler`] immediately without waiting for the idle interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollTrigger {
    NetworkReconnected,
    SystemWake,
    UiFocused,
    ManualSync,
    LocalChange,
}

/// Configuration for [`AdaptivePollScheduler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PollSchedulerConfig {
    pub active_interval: Duration,
    pub idle_interval: Duration,
    pub full_reconcile_interval: Duration,
    /// Number of consecutive empty polls before transitioning from active to idle cadence.
    pub idle_after_empty_polls: u32,
}

impl Default for PollSchedulerConfig {
    fn default() -> Self {
        Self {
            active_interval: DEFAULT_ACTIVE_POLL_INTERVAL,
            idle_interval: DEFAULT_IDLE_POLL_INTERVAL,
            full_reconcile_interval: DEFAULT_FULL_RECONCILE_INTERVAL,
            idle_after_empty_polls: 3,
        }
    }
}

/// Adaptive polling cadence state machine (`SYNC-03`, `SYNC-04`, `SYNC-12`).
#[derive(Debug, Clone)]
pub struct AdaptivePollScheduler {
    config: PollSchedulerConfig,
    consecutive_empty_polls: u32,
    pending_immediate_trigger: Option<PollTrigger>,
}

impl AdaptivePollScheduler {
    /// Creates a new scheduler starting in active mode.
    pub fn new(config: PollSchedulerConfig) -> Self {
        Self {
            config,
            consecutive_empty_polls: 0,
            pending_immediate_trigger: None,
        }
    }

    /// Requests an immediate poll cycle (network reconnect, system wake, UI focus, manual sync).
    pub fn notify_trigger(&mut self, trigger: PollTrigger) {
        self.pending_immediate_trigger = Some(trigger);
        self.consecutive_empty_polls = 0;
    }

    /// Records the outcome of a completed poll cycle to adapt the next polling interval.
    pub fn record_poll_outcome(&mut self, changes_detected: usize) {
        self.pending_immediate_trigger = None;
        if changes_detected > 0 {
            self.consecutive_empty_polls = 0;
        } else {
            self.consecutive_empty_polls = self.consecutive_empty_polls.saturating_add(1);
        }
    }

    /// Computes the next wait duration (`Duration::ZERO` when an immediate trigger is pending).
    pub fn next_poll_delay(&self) -> Duration {
        if self.pending_immediate_trigger.is_some() {
            return Duration::ZERO;
        }
        if self.consecutive_empty_polls >= self.config.idle_after_empty_polls {
            self.config.idle_interval
        } else {
            self.config.active_interval
        }
    }

    /// Returns `true` when a drive's `last_full_reconcile_at` timestamp is older than
    /// `full_reconcile_interval` (or has never been reconciled).
    pub fn needs_full_reconcile(&self, last_full_reconcile_at: Option<i64>, now_unix: i64) -> bool {
        let Some(last) = last_full_reconcile_at else {
            return true;
        };
        let elapsed = now_unix.saturating_sub(last);
        elapsed >= i64::try_from(self.config.full_reconcile_interval.as_secs()).unwrap_or(i64::MAX)
    }
}

/// Semantic remote change classified while ingesting a `changes.list` page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteDeltaKind {
    /// Access revoked or permanently deleted (`change.removed == true`).
    Removed,
    /// File moved to Google Drive Trash (`file.trashed == true`, metadata preserved).
    Trashed,
    /// File restored from Google Drive Trash (`file.trashed == false`).
    Restored,
    /// File renamed and/or moved between parents without content modification (zero re-upload/download!).
    MovedOrRenamed {
        old_parent_id: Option<String>,
        new_parent_id: Option<String>,
        old_name: String,
        new_name: String,
    },
    /// New file created or existing file content/metadata updated.
    Upserted,
}

/// One classified remote delta event produced by [`DriveChangesPoller`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteChangeDelta {
    pub drive_id: DriveId,
    pub file_id: FileId,
    pub kind: RemoteDeltaKind,
}

/// Outcome of polling a single drive (`My Drive` or one Shared Drive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrivePollOutcome {
    pub drive_id: DriveId,
    pub pages_fetched: usize,
    pub deltas: Vec<RemoteChangeDelta>,
    pub new_start_page_token: String,
    pub recovered_from_expired_token: bool,
    pub full_reconcile_stats: Option<FullReconcileStats>,
}

/// Per-drive Google Drive Changes API v3 poller & periodic reconciler (`T5.2`, `SYNC-03`, `FM-10`, `SYNC-12`).
#[derive(Debug, Clone)]
pub struct DriveChangesPoller {
    drive: DriveClient,
    page_size: u32,
}

impl DriveChangesPoller {
    /// Creates a new poller using `drive` with page size clamped to `1..=1000`.
    pub fn new(drive: DriveClient, page_size: u32) -> Self {
        Self {
            drive,
            page_size: page_size.clamp(1, 1000),
        }
    }

    /// Polls incremental changes for one drive using a shared `Arc<Mutex<AccountStateDb>>`,
    /// strictly dropping the mutex guard BEFORE every network `.await` (zero lock-across-await).
    pub async fn poll_drive_shared(
        &self,
        drive_id: &DriveId,
        state_db: &Arc<Mutex<AccountStateDb>>,
    ) -> Result<DrivePollOutcome, SyncError> {
        let drive_key = drive_id.as_str();
        let cursor_opt = {
            let db = state_db
                .lock()
                .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
            db.get_change_cursor(drive_key)?
        };
        let Some(cursor) = cursor_opt else {
            let stats = self.full_reconcile_drive_shared(drive_id, state_db).await?;
            let token = {
                let db = state_db
                    .lock()
                    .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
                db.get_change_cursor(drive_key)?
                    .map_or_else(String::new, |c| c.start_page_token)
            };
            return Ok(DrivePollOutcome {
                drive_id: drive_id.clone(),
                pages_fetched: 1,
                deltas: Vec::new(),
                new_start_page_token: token,
                recovered_from_expired_token: false,
                full_reconcile_stats: Some(stats),
            });
        };

        let api_drive_id = (!drive_id.is_my_drive()).then_some(drive_id.as_str());
        let mut page_token = cursor.start_page_token;
        let mut pages_fetched = 0_usize;
        let mut all_deltas = Vec::new();

        loop {
            let page = match self
                .drive
                .changes_list(&page_token, api_drive_id, self.page_size)
                .await
            {
                Ok(p) => p,
                Err(err) if is_expired_change_token_error(&err) => {
                    let stats = self.full_reconcile_drive_shared(drive_id, state_db).await?;
                    let refreshed_token = {
                        let db = state_db.lock().map_err(|_| {
                            SyncError::InvalidConfig("state DB lock poisoned".into())
                        })?;
                        db.get_change_cursor(drive_key)?
                            .map_or_else(String::new, |c| c.start_page_token)
                    };
                    return Ok(DrivePollOutcome {
                        drive_id: drive_id.clone(),
                        pages_fetched,
                        deltas: all_deltas,
                        new_start_page_token: refreshed_token,
                        recovered_from_expired_token: true,
                        full_reconcile_stats: Some(stats),
                    });
                }
                Err(err) => return Err(SyncError::DriveApi(err)),
            };

            pages_fetched += 1;
            let now = unix_now_secs();
            let (advance_token, is_last_page) = if let Some(next) = page.next_page_token {
                (next, false)
            } else if let Some(new_start) = page.new_start_page_token {
                (new_start, true)
            } else {
                (page_token.clone(), true)
            };

            {
                let mut db = state_db
                    .lock()
                    .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
                let mut upserts = Vec::new();
                let mut removals = Vec::new();
                for change in &page.changes {
                    classify_and_collect_change(
                        drive_id,
                        change,
                        &db,
                        now,
                        &mut upserts,
                        &mut removals,
                        &mut all_deltas,
                    )?;
                }
                db.apply_changes_page_atomic(drive_key, &upserts, &removals, &advance_token, now)?;
            }

            page_token = advance_token;
            if is_last_page {
                break;
            }
        }

        Ok(DrivePollOutcome {
            drive_id: drive_id.clone(),
            pages_fetched,
            deltas: all_deltas,
            new_start_page_token: page_token,
            recovered_from_expired_token: false,
            full_reconcile_stats: None,
        })
    }

    /// Full drive reconciliation variant using `Arc<Mutex<AccountStateDb>>` without holding locks across `.await`.
    pub async fn full_reconcile_drive_shared(
        &self,
        drive_id: &DriveId,
        state_db: &Arc<Mutex<AccountStateDb>>,
    ) -> Result<FullReconcileStats, SyncError> {
        let drive_key = drive_id.as_str();
        let api_drive_id = (!drive_id.is_my_drive()).then_some(drive_id.as_str());
        let fresh_token = self
            .drive
            .changes_get_start_page_token(api_drive_id)
            .await?;

        let mut params = ListFilesParams {
            drive_id: api_drive_id.map(ToOwned::to_owned),
            corpora: Some(if api_drive_id.is_some() {
                "drive".to_owned()
            } else {
                "user".to_owned()
            }),
            include_items_from_all_drives: api_drive_id.is_some(),
            supports_all_drives: true,
            page_size: Some(self.page_size),
            ..ListFilesParams::default()
        };
        let mut all_files = Vec::new();
        loop {
            let page = self.drive.files_list(&params).await?;
            all_files.extend(page.files);
            if let Some(next) = page.next_page_token {
                params.page_token = Some(next);
            } else {
                break;
            }
        }

        let now = unix_now_secs();
        let mut records = Vec::with_capacity(all_files.len());
        for file in &all_files {
            if let Some(rec) = drive_file_to_record(drive_id, file, now) {
                records.push(rec);
            }
        }

        let mut db = state_db
            .lock()
            .map_err(|_| SyncError::InvalidConfig("state DB lock poisoned".into()))?;
        let stats = db.replace_drive_snapshot_atomic(drive_key, &records, &fresh_token, now)?;
        Ok(stats)
    }

    /// Polls incremental changes for one drive (`DriveId::my_drive()` or a Shared Drive).
    ///
    /// - On cold boot (no persisted cursor), performs an initial full drive snapshot + cursor bootstrap.
    /// - Commits every `changes.list` page atomically with its cursor advance (`apply_changes_page_atomic`)
    ///   so `startPageToken` NEVER advances before durable SQLite WAL persistence.
    /// - Automatically recovers from expired `startPageToken` (`410 Gone` / `invalidPageToken`) via
    ///   [`Self::full_reconcile_drive`].
    pub async fn poll_drive(
        &self,
        drive_id: &DriveId,
        db: &mut AccountStateDb,
    ) -> Result<DrivePollOutcome, SyncError> {
        let drive_key = drive_id.as_str();
        let cursor_opt = db.get_change_cursor(drive_key)?;
        let Some(cursor) = cursor_opt else {
            let stats = self.full_reconcile_drive(drive_id, db).await?;
            let token = db
                .get_change_cursor(drive_key)?
                .map_or_else(String::new, |c| c.start_page_token);
            return Ok(DrivePollOutcome {
                drive_id: drive_id.clone(),
                pages_fetched: 1,
                deltas: Vec::new(),
                new_start_page_token: token,
                recovered_from_expired_token: false,
                full_reconcile_stats: Some(stats),
            });
        };

        let api_drive_id = (!drive_id.is_my_drive()).then_some(drive_id.as_str());
        let mut page_token = cursor.start_page_token;
        let mut pages_fetched = 0_usize;
        let mut all_deltas = Vec::new();

        loop {
            let page = match self
                .drive
                .changes_list(&page_token, api_drive_id, self.page_size)
                .await
            {
                Ok(p) => p,
                Err(err) if is_expired_change_token_error(&err) => {
                    tracing::warn!(
                        drive_id = drive_key,
                        error = %err,
                        "changes.list pageToken expired; triggering full drive reconciliation"
                    );
                    let stats = self.full_reconcile_drive(drive_id, db).await?;
                    let refreshed_token = db
                        .get_change_cursor(drive_key)?
                        .map_or_else(String::new, |c| c.start_page_token);
                    return Ok(DrivePollOutcome {
                        drive_id: drive_id.clone(),
                        pages_fetched,
                        deltas: all_deltas,
                        new_start_page_token: refreshed_token,
                        recovered_from_expired_token: true,
                        full_reconcile_stats: Some(stats),
                    });
                }
                Err(err) => return Err(SyncError::DriveApi(err)),
            };

            pages_fetched += 1;
            let now = unix_now_secs();
            let mut upserts = Vec::new();
            let mut removals = Vec::new();

            for change in &page.changes {
                classify_and_collect_change(
                    drive_id,
                    change,
                    db,
                    now,
                    &mut upserts,
                    &mut removals,
                    &mut all_deltas,
                )?;
            }

            let (advance_token, is_last_page) = if let Some(next) = page.next_page_token {
                (next, false)
            } else if let Some(new_start) = page.new_start_page_token {
                (new_start, true)
            } else {
                (page_token.clone(), true)
            };

            // Atomic durable commit: upserts + removals + cursor advance in ONE transaction!
            db.apply_changes_page_atomic(drive_key, &upserts, &removals, &advance_token, now)?;
            page_token = advance_token;

            if is_last_page {
                break;
            }
        }

        Ok(DrivePollOutcome {
            drive_id: drive_id.clone(),
            pages_fetched,
            deltas: all_deltas,
            new_start_page_token: page_token,
            recovered_from_expired_token: false,
            full_reconcile_stats: None,
        })
    }

    /// Polls every configured drive (`My Drive` + enabled Shared Drives) using isolated cursors.
    pub async fn poll_all_drives(
        &self,
        drive_ids: &[DriveId],
        db: &mut AccountStateDb,
    ) -> Result<Vec<DrivePollOutcome>, SyncError> {
        let mut outcomes = Vec::with_capacity(drive_ids.len());
        for drive_id in drive_ids {
            outcomes.push(self.poll_drive(drive_id, db).await?);
        }
        Ok(outcomes)
    }

    /// Executes a full periodic reconciliation audit for a single drive (`SYNC-12`, expired cursor recovery):
    /// 1. Captures `changes.getStartPageToken` FIRST so changes arriving during the full listing are
    ///    replayed safely on the next incremental poll without race gaps.
    /// 2. Paginates all files belonging strictly to `drive_id`.
    /// 3. Atomically replaces `remote_nodes` for that drive only and persists `startPageToken` +
    ///    `last_full_reconcile_at`.
    pub async fn full_reconcile_drive(
        &self,
        drive_id: &DriveId,
        db: &mut AccountStateDb,
    ) -> Result<FullReconcileStats, SyncError> {
        let drive_key = drive_id.as_str();
        let api_drive_id = (!drive_id.is_my_drive()).then_some(drive_id.as_str());

        // Capture startPageToken BEFORE enumerating files to guarantee zero missed concurrent edits!
        let fresh_token = self
            .drive
            .changes_get_start_page_token(api_drive_id)
            .await?;

        let mut params = ListFilesParams {
            drive_id: api_drive_id.map(ToOwned::to_owned),
            corpora: Some(if api_drive_id.is_some() {
                "drive".to_owned()
            } else {
                "user".to_owned()
            }),
            include_items_from_all_drives: api_drive_id.is_some(),
            supports_all_drives: true,
            page_size: Some(self.page_size),
            ..ListFilesParams::default()
        };
        let mut all_files = Vec::new();
        loop {
            let page = self.drive.files_list(&params).await?;
            all_files.extend(page.files);
            if let Some(next) = page.next_page_token {
                params.page_token = Some(next);
            } else {
                break;
            }
        }

        let now = unix_now_secs();
        let mut records = Vec::with_capacity(all_files.len());
        for file in &all_files {
            if let Some(rec) = drive_file_to_record(drive_id, file, now) {
                records.push(rec);
            }
        }

        let stats = db.replace_drive_snapshot_atomic(drive_key, &records, &fresh_token, now)?;
        Ok(stats)
    }
}

fn classify_and_collect_change(
    drive_id: &DriveId,
    change: &DriveChange,
    db: &AccountStateDb,
    now: i64,
    upserts: &mut Vec<RemoteNodeRecord>,
    removals: &mut Vec<FileId>,
    deltas: &mut Vec<RemoteChangeDelta>,
) -> Result<(), SyncError> {
    let raw_file_id = change
        .file_id
        .as_deref()
        .or_else(|| change.file.as_ref().map(|f| f.id.as_str()));
    let Some(raw_id) = raw_file_id else {
        return Ok(());
    };
    let Ok(file_id) = FileId::new(raw_id) else {
        tracing::warn!(raw_id, "skipping change with invalid file_id");
        return Ok(());
    };

    // Case 1: Access revoked or permanently deleted (`removed == true`)
    if change.removed || change.file.is_none() {
        removals.push(file_id.clone());
        deltas.push(RemoteChangeDelta {
            drive_id: drive_id.clone(),
            file_id,
            kind: RemoteDeltaKind::Removed,
        });
        return Ok(());
    }

    let Some(ref file) = change.file else {
        return Ok(());
    };
    let Some(new_record) = drive_file_to_record(drive_id, file, now) else {
        return Ok(());
    };

    let prev_opt = db.get_remote_node(&file_id)?;
    let kind = match prev_opt {
        Some(prev) if !prev.trashed && new_record.trashed => RemoteDeltaKind::Trashed,
        None if new_record.trashed => RemoteDeltaKind::Trashed,
        Some(prev) if prev.trashed && !new_record.trashed => RemoteDeltaKind::Restored,
        Some(prev) if !new_record.trashed && is_pure_move_or_rename(&prev, &new_record) => {
            RemoteDeltaKind::MovedOrRenamed {
                old_parent_id: prev.parent_id.map(|p| p.as_str().to_owned()),
                new_parent_id: new_record.parent_id.clone().map(|p| p.as_str().to_owned()),
                old_name: prev.name,
                new_name: new_record.name.clone(),
            }
        }
        _ => RemoteDeltaKind::Upserted,
    };

    upserts.push(new_record);
    deltas.push(RemoteChangeDelta {
        drive_id: drive_id.clone(),
        file_id,
        kind,
    });
    Ok(())
}

/// Detects a pure remote rename or parent move where content checksum & revision did NOT change
/// (enabling zero-bandwidth local rename/move without re-download/re-upload!).
fn is_pure_move_or_rename(prev: &RemoteNodeRecord, next: &RemoteNodeRecord) -> bool {
    let location_changed = prev.name != next.name || prev.parent_id != next.parent_id;
    let content_unchanged = prev.head_revision_id == next.head_revision_id
        && prev.sha256_checksum == next.sha256_checksum
        && prev.md5_checksum == next.md5_checksum
        && prev.size_bytes == next.size_bytes;
    location_changed && content_unchanged
}

/// Converts a Drive API v3 [`DriveFile`] into a persistent [`RemoteNodeRecord`].
pub fn drive_file_to_record(
    drive_id: &DriveId,
    file: &DriveFile,
    now: i64,
) -> Option<RemoteNodeRecord> {
    let file_id = FileId::new(&file.id).ok()?;
    let parent_id = file.parents.first().and_then(|p| FileId::new(p).ok());
    let shortcut_target_id = file
        .shortcut_details
        .as_ref()
        .and_then(|s| FileId::new(&s.target_id).ok());
    let shortcut_target_mime = file
        .shortcut_details
        .as_ref()
        .and_then(|s| s.target_mime_type.clone());
    let capabilities_json = serde_json::to_string(&file.capabilities).ok();
    let export_links_json = (!file.export_links.is_empty())
        .then(|| serde_json::to_string(&file.export_links).ok())
        .flatten();

    let resolved_drive = file
        .drive_id
        .as_deref()
        .and_then(|d| DriveId::new(d).ok())
        .unwrap_or_else(|| drive_id.clone());

    Some(RemoteNodeRecord {
        file_id,
        drive_id: resolved_drive,
        parent_id,
        name: file.name.clone(),
        mime_type: file.mime_type.clone(),
        size_bytes: file.size.unwrap_or(0),
        md5_checksum: file.md5_checksum.clone(),
        sha256_checksum: file.sha256_checksum.clone(),
        head_revision_id: file.head_revision_id.clone(),
        version: file.version,
        modified_time: file.modified_time.clone(),
        viewed_by_me_time: file.viewed_by_me_time.clone(),
        trashed: file.trashed,
        starred: file.starred,
        shared_with_me: file.shared,
        shortcut_target_id,
        shortcut_target_mime,
        web_view_link: file.web_view_link.clone(),
        thumbnail_link: file.thumbnail_link.clone(),
        capabilities_json,
        export_links_json,
        updated_at: now,
    })
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
