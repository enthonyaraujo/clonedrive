use crate::cache::{CacheEntryRecord, compute_file_sha256, fsync_parent_dir, quarantine_blob_file};
use crate::{AccountStateDb, StorageError};
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Operation kinds recorded in `storage_journal` (`ARCHITECTURE.md` §4.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalOpType {
    DownloadCommit,
    CacheHydrate,
    CacheWriteDirty,
    CacheEvict,
    MirrorMaterialize,
}

impl JournalOpType {
    /// Returns the canonical SQLite string representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::DownloadCommit => "download_commit",
            Self::CacheHydrate => "cache_hydrate",
            Self::CacheWriteDirty => "cache_write_dirty",
            Self::CacheEvict => "cache_evict",
            Self::MirrorMaterialize => "mirror_materialize",
        }
    }

    /// Parses a persisted SQLite operation type.
    pub fn parse(raw: &str) -> Result<Self, StorageError> {
        match raw {
            "download_commit" => Ok(Self::DownloadCommit),
            "cache_hydrate" => Ok(Self::CacheHydrate),
            "cache_write_dirty" => Ok(Self::CacheWriteDirty),
            "cache_evict" => Ok(Self::CacheEvict),
            "mirror_materialize" => Ok(Self::MirrorMaterialize),
            other => Err(StorageError::InvalidJournalValue {
                field: "op_type",
                value: other.to_owned(),
            }),
        }
    }
}

/// 4-phase crash-recovery states in `storage_journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalState {
    Preparing,
    Staged,
    Committed,
    Cleaning,
}

impl JournalState {
    /// Returns the canonical SQLite string representation.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::Staged => "staged",
            Self::Committed => "committed",
            Self::Cleaning => "cleaning",
        }
    }

    /// Parses a persisted SQLite journal state.
    pub fn parse(raw: &str) -> Result<Self, StorageError> {
        match raw {
            "preparing" => Ok(Self::Preparing),
            "staged" => Ok(Self::Staged),
            "committed" => Ok(Self::Committed),
            "cleaning" => Ok(Self::Cleaning),
            other => Err(StorageError::InvalidJournalValue {
                field: "state",
                value: other.to_owned(),
            }),
        }
    }
}

/// A persisted row in `storage_journal`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageJournalEntry {
    pub op_id: String,
    pub op_type: JournalOpType,
    pub file_id: String,
    pub staging_path: Option<String>,
    pub target_path: String,
    pub expected_sha256: Option<String>,
    pub state: JournalState,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Summary returned by [`recover_storage_state`] and [`recover_storage_state_full`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// `preparing` entries rolled back and cleaned.
    pub preparing_cleaned: usize,
    /// `staged` entries detected during crash recovery.
    pub staged_detected: usize,
    /// `staged` entries safely replayed/finalized (atomic rename or post-rename WAL commit).
    pub staged_replayed: usize,
    /// `staged` entries rolled back due to missing or checksum-mismatched staging files.
    pub staged_rolled_back: usize,
    /// `committed`/`cleaning` entries finalized and removed.
    pub committed_cleaned: usize,
    /// Interrupted two-phase cache evictions (`cache_evict` or `evicting=1`) completed idempotently.
    pub cache_evictions_completed: usize,
    /// Unreferenced `.part` files removed from `staging_dir`.
    pub orphan_staging_cleaned: usize,
    /// Clean (`dirty=0`) `cache_entries` pointing to missing blobs evicted for re-hydration.
    pub missing_clean_evicted: usize,
    /// Dirty (`dirty=1`) `cache_entries` with missing blobs converted to critical incidents (never uploaded empty).
    pub missing_dirty_incidents: usize,
    /// Clean (`dirty=0`) blobs with bit-rot auto-healed (evicted for re-hydration).
    pub clean_corrupted_healed: usize,
    /// Dirty (`dirty=1`) blobs with bit-rot quarantined and halted (never uploaded corrupt).
    pub dirty_corrupted_quarantined: usize,
    /// Orphan physical blobs in `blobs_dir` matching known clean hashes removed safely.
    pub orphan_clean_removed: usize,
    /// Orphan physical blobs in `blobs_dir` with unknown/potentially dirty data moved to `quarantine_dir`.
    pub orphan_dirty_quarantined: usize,
}

impl AccountStateDb {
    /// Records Phase 1 (`preparing`) in `storage_journal` using `synchronous = FULL`.
    pub fn insert_journal_preparing(
        &mut self,
        op_id: &str,
        op_type: JournalOpType,
        file_id: &str,
        staging_path: Option<&str>,
        target_path: &str,
        expected_sha256: Option<&str>,
    ) -> Result<(), StorageError> {
        let now = unix_timestamp_secs();
        self.with_durable_transaction(|tx| {
            tx.execute(
                r"
                INSERT INTO storage_journal (
                    op_id, op_type, file_id, staging_path, target_path,
                    expected_sha256, state, created_at, updated_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'preparing', ?7, ?7)
                ",
                rusqlite::params![
                    op_id,
                    op_type.as_str(),
                    file_id,
                    staging_path,
                    target_path,
                    expected_sha256,
                    now
                ],
            )?;
            Ok(())
        })
    }

    /// Transitions an existing `storage_journal` entry to a new phase under `synchronous = FULL`.
    pub fn update_journal_state(
        &mut self,
        op_id: &str,
        state: JournalState,
    ) -> Result<(), StorageError> {
        let now = unix_timestamp_secs();
        self.with_durable_transaction(|tx| {
            tx.execute(
                "UPDATE storage_journal SET state = ?1, updated_at = ?2 WHERE op_id = ?3",
                rusqlite::params![state.as_str(), now, op_id],
            )?;
            Ok(())
        })
    }

    /// Deletes a completed or rolled-back `storage_journal` row under `synchronous = FULL`.
    pub fn delete_journal_entry(&mut self, op_id: &str) -> Result<(), StorageError> {
        self.with_durable_transaction(|tx| {
            tx.execute("DELETE FROM storage_journal WHERE op_id = ?1", [op_id])?;
            Ok(())
        })
    }

    /// Lists all unfinished entries in `storage_journal` ordered by creation timestamp.
    pub fn list_journal_entries(&self) -> Result<Vec<StorageJournalEntry>, StorageError> {
        let mut stmt = self.connection().prepare(
            r"
            SELECT op_id, op_type, file_id, staging_path, target_path,
                   expected_sha256, state, created_at, updated_at
            FROM storage_journal
            ORDER BY created_at ASC, op_id ASC
            ",
        )?;

        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })?;

        let mut entries = Vec::new();
        for row in rows {
            let (
                op_id,
                op_type_raw,
                file_id,
                staging_path,
                target_path,
                expected_sha256,
                state_raw,
                created_at,
                updated_at,
            ) = row?;

            entries.push(StorageJournalEntry {
                op_id,
                op_type: JournalOpType::parse(&op_type_raw)?,
                file_id,
                staging_path,
                target_path,
                expected_sha256,
                state: JournalState::parse(&state_raw)?,
                created_at,
                updated_at,
            });
        }

        Ok(entries)
    }
}

/// Idempotent startup recovery harness for `storage_journal` entries (`ARCHITECTURE.md` §4.2.1).
///
/// For complete Stage 06 cache blob reconciliation (orphan staging cleanup, missing/corrupt dirty
/// blob quarantine, clean bit-rot auto-healing, and orphan physical blob reconciliation), call
/// [`recover_storage_state_full`].
pub fn recover_storage_state(
    db: &mut AccountStateDb,
    staging_dir: &Path,
) -> Result<RecoveryReport, StorageError> {
    reconcile_journal_rows(db, staging_dir, false)
}

/// Complete mandatory boot-time SQLite <-> physical cache consistency reconciler (`T6.1`, `TS-07`, `TS-13`).
///
/// Executed on every daemon startup BEFORE starting sync workers, transfer queues, or FUSE mounts.
/// Strictly idempotent: repeated crashes during recovery converge cleanly to a zero-op second run.
#[allow(clippy::too_many_lines)]
pub fn recover_storage_state_full(
    db: &mut AccountStateDb,
    blobs_dir: &Path,
    staging_dir: &Path,
    quarantine_dir: &Path,
) -> Result<RecoveryReport, StorageError> {
    let mut report = reconcile_journal_rows(db, staging_dir, true)?;

    // Step 2: Finish any `cache_entries` left mid-eviction (`evicting = 1`).
    let all_entries = db.list_cache_entries()?;
    for entry in all_entries {
        if entry.evicting {
            let blob_path = Path::new(&entry.blob_path);
            remove_file_if_exists(blob_path)?;
            let _ = fsync_parent_dir(blob_path);
            db.delete_cache_entry(&entry.file_id)?;
            report.cache_evictions_completed += 1;
        }
    }

    // Step 3: Remove unreferenced orphan staging files in `staging_dir` (preserving open resumable transfer jobs).
    let open_transfer_paths = db.list_open_transfer_paths()?;
    if staging_dir.exists() {
        let dir_entries = fs::read_dir(staging_dir).map_err(|source| StorageError::Io {
            path: staging_dir.to_path_buf(),
            source,
        })?;
        for item in dir_entries {
            let item = item.map_err(|source| StorageError::Io {
                path: staging_dir.to_path_buf(),
                source,
            })?;
            let path = item.path();
            if path.is_file() {
                let path_str = path.to_string_lossy();
                let is_referenced = open_transfer_paths.iter().any(|p| {
                    p == path_str.as_ref()
                        || path_str.starts_with(&format!("{p}."))
                        || p.starts_with(path_str.as_ref())
                });
                if !is_referenced {
                    remove_file_if_exists(&path)?;
                    report.orphan_staging_cleaned += 1;
                }
            }
        }
    }

    // Step 4: Audit every `cache_entries` row against physical `blobs_dir` (`T-T05`, `TS-13`).
    let active_entries = db.list_cache_entries()?;
    let mut referenced_blob_paths: HashSet<PathBuf> = HashSet::new();

    for entry in active_entries {
        let blob_path = PathBuf::from(&entry.blob_path);
        if !blob_path.exists() {
            if entry.dirty {
                // CRITICAL (`T-T05`): NEVER fabricate an empty upload! Record incident & halt upload.
                db.record_cache_integrity_incident(
                    &entry.file_id,
                    &entry.blob_path,
                    None,
                    "missing_dirty_cache_blob",
                    "startup recovery detected dirty cache entry with missing physical blob; upload halted",
                )?;
                db.delete_cache_entry(&entry.file_id)?;
                report.missing_dirty_incidents += 1;
            } else {
                db.delete_cache_entry(&entry.file_id)?;
                report.missing_clean_evicted += 1;
            }
            continue;
        }

        // Physical blob exists: verify SHA-256 when recorded.
        let mut keep_referenced = true;
        if let Some(ref expected) = entry.verified_sha256
            && !expected.trim().is_empty()
        {
            let actual = compute_file_sha256(&blob_path)?;
            if !actual.eq_ignore_ascii_case(expected.trim()) {
                keep_referenced = false;
                if entry.dirty {
                    // Dirty bit-rot: quarantine raw bytes & alert user — NEVER silently upload corrupt data!
                    let q_path = quarantine_blob_file(
                        &blob_path,
                        quarantine_dir,
                        &entry.file_id,
                        "dirty_corrupt",
                    )?;
                    db.record_cache_integrity_incident(
                        &entry.file_id,
                        &entry.blob_path,
                        Some(&q_path.to_string_lossy()),
                        "corrupt_dirty_cache_blob",
                        &format!(
                            "startup SHA-256 mismatch on dirty blob (expected={expected} actual={actual}); quarantined"
                        ),
                    )?;
                    db.delete_cache_entry(&entry.file_id)?;
                    report.dirty_corrupted_quarantined += 1;
                } else {
                    // Clean bit-rot: auto-heal by evicting corrupt blob for re-hydration.
                    remove_file_if_exists(&blob_path)?;
                    let _ = fsync_parent_dir(&blob_path);
                    db.delete_cache_entry(&entry.file_id)?;
                    let _ = db.append_sync_audit(
                        "cache",
                        "clean_blob_auto_healed",
                        Some(&entry.file_id),
                        Some(&entry.blob_path),
                        &format!(
                            "startup SHA-256 mismatch on clean blob (expected={expected} actual={actual}); evicted for re-hydration"
                        ),
                    );
                    report.clean_corrupted_healed += 1;
                }
            }
        }

        if keep_referenced {
            referenced_blob_paths.insert(blob_path);
        }
    }

    // Step 5: Reconcile orphan physical blobs in `blobs_dir` absent from `cache_entries` (`TS-13`).
    if blobs_dir.exists() {
        let dir_entries = fs::read_dir(blobs_dir).map_err(|source| StorageError::Io {
            path: blobs_dir.to_path_buf(),
            source,
        })?;
        for item in dir_entries {
            let item = item.map_err(|source| StorageError::Io {
                path: blobs_dir.to_path_buf(),
                source,
            })?;
            let path = item.path();
            if !path.is_file() || referenced_blob_paths.contains(&path) {
                continue;
            }
            let sha256 = compute_file_sha256(&path)?;
            if db.is_sha256_known_clean(&sha256)? {
                remove_file_if_exists(&path)?;
                let _ = fsync_parent_dir(&path);
                report.orphan_clean_removed += 1;
            } else {
                let stem = path
                    .file_stem()
                    .map_or_else(|| "orphan".to_owned(), |s| s.to_string_lossy().into_owned());
                let q_path = quarantine_blob_file(&path, quarantine_dir, &stem, "orphan_dirty")?;
                db.record_cache_integrity_incident(
                    &stem,
                    &path.to_string_lossy(),
                    Some(&q_path.to_string_lossy()),
                    "orphan_dirty_cache_blob",
                    &format!(
                        "unreferenced physical blob with unknown sha256={sha256} moved to quarantine"
                    ),
                )?;
                report.orphan_dirty_quarantined += 1;
            }
        }
    }

    Ok(report)
}

#[allow(clippy::too_many_lines)]
fn reconcile_journal_rows(
    db: &mut AccountStateDb,
    staging_dir: &Path,
    commit_cache_entries: bool,
) -> Result<RecoveryReport, StorageError> {
    let entries = db.list_journal_entries()?;
    let open_transfers = if commit_cache_entries {
        db.list_open_transfer_paths()?
    } else {
        HashSet::new()
    };
    let mut report = RecoveryReport::default();

    for entry in entries {
        // Interrupted two-phase cache eviction completes idempotently regardless of phase!
        if entry.op_type == JournalOpType::CacheEvict {
            let target_path = Path::new(&entry.target_path);
            remove_file_if_exists(target_path)?;
            let _ = fsync_parent_dir(target_path);
            db.with_durable_transaction(|tx| {
                tx.execute(
                    "DELETE FROM cache_entries WHERE file_id = ?1",
                    [&entry.file_id],
                )?;
                tx.execute(
                    "DELETE FROM storage_journal WHERE op_id = ?1",
                    [&entry.op_id],
                )?;
                Ok(())
            })?;
            report.cache_evictions_completed += 1;
            continue;
        }

        match entry.state {
            JournalState::Preparing => {
                if let Some(ref staging_str) = entry.staging_path {
                    let staging_path = Path::new(staging_str);
                    let target_parent = Path::new(&entry.target_path).parent();
                    let in_allowed_dir = staging_path.starts_with(staging_dir)
                        || target_parent.is_some_and(|p| staging_path.parent() == Some(p));
                    let is_resumable_transfer = open_transfers.contains(staging_str)
                        || open_transfers.contains(&entry.target_path);
                    if in_allowed_dir && !is_resumable_transfer {
                        remove_file_if_exists(staging_path)?;
                    }
                }
                db.delete_journal_entry(&entry.op_id)?;
                report.preparing_cleaned += 1;
            }
            JournalState::Staged => {
                report.staged_detected += 1;
                let target_path = Path::new(&entry.target_path);
                let staging_opt = entry.staging_path.as_deref().map(Path::new);

                let replayed_sha = match staging_opt {
                    Some(staging_path) if staging_path.exists() => {
                        let actual_sha = compute_file_sha256(staging_path)?;
                        let valid = matches_expected(&actual_sha, entry.expected_sha256.as_deref());
                        if valid {
                            if let Some(parent) = target_path.parent() {
                                fs::create_dir_all(parent).map_err(|source| StorageError::Io {
                                    path: parent.to_path_buf(),
                                    source,
                                })?;
                            }
                            fs::rename(staging_path, target_path).map_err(|source| {
                                StorageError::Io {
                                    path: target_path.to_path_buf(),
                                    source,
                                }
                            })?;
                            let _ = fsync_parent_dir(target_path);
                            Some(actual_sha)
                        } else {
                            let _ = fs::remove_file(staging_path);
                            None
                        }
                    }
                    _ => {
                        // Crash occurred after atomic `rename` and before SQLite WAL commit.
                        if target_path.exists() {
                            let actual_sha = compute_file_sha256(target_path)?;
                            if matches_expected(&actual_sha, entry.expected_sha256.as_deref()) {
                                Some(actual_sha)
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    }
                };

                if let Some(verified_sha) = replayed_sha {
                    if commit_cache_entries
                        && matches!(
                            entry.op_type,
                            JournalOpType::CacheHydrate | JournalOpType::CacheWriteDirty
                        )
                    {
                        let size_bytes = fs::metadata(target_path).map_or(0, |m| m.len());
                        let existing = db.get_cache_entry(&entry.file_id)?;
                        let rec = CacheEntryRecord {
                            file_id: entry.file_id.clone(),
                            blob_path: entry.target_path.clone(),
                            size_bytes,
                            hydrated_bitmap: existing
                                .as_ref()
                                .map_or_else(Vec::new, |e| e.hydrated_bitmap.clone()),
                            pinned: existing.as_ref().is_some_and(|e| e.pinned),
                            dirty: entry.op_type == JournalOpType::CacheWriteDirty,
                            evicting: false,
                            dirty_base_rev: existing.and_then(|e| e.dirty_base_rev),
                            last_accessed_at: unix_timestamp_secs(),
                            verified_sha256: Some(verified_sha),
                        };
                        db.upsert_cache_entry(&rec)?;
                    }
                    db.delete_journal_entry(&entry.op_id)?;
                    report.staged_replayed += 1;
                } else {
                    db.delete_journal_entry(&entry.op_id)?;
                    report.staged_rolled_back += 1;
                }
            }
            JournalState::Committed | JournalState::Cleaning => {
                db.delete_journal_entry(&entry.op_id)?;
                report.committed_cleaned += 1;
            }
        }
    }

    Ok(report)
}

fn matches_expected(actual_sha: &str, expected: Option<&str>) -> bool {
    let Some(expected_hex) = expected.filter(|s| !s.trim().is_empty()) else {
        return true;
    };
    actual_sha.eq_ignore_ascii_case(expected_hex.trim())
}

fn remove_file_if_exists(path: &Path) -> Result<(), StorageError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(source) => Err(StorageError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn unix_timestamp_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn storage_journal_lifecycle_and_idempotent_recovery() {
        let temp = TempDir::new().expect("tempdir");
        let db_path = temp.path().join("state.sqlite");
        let staging_dir = temp.path().join("staging");
        fs::create_dir_all(&staging_dir).expect("create staging dir");

        let partial = staging_dir.join("op-1.part");
        fs::write(&partial, b"incomplete bytes").expect("write partial");

        let mut db = AccountStateDb::open(&db_path).expect("open db");
        db.insert_journal_preparing(
            "op-1",
            JournalOpType::DownloadCommit,
            "file-123",
            Some(partial.to_str().expect("utf8 path")),
            "/tmp/target-1",
            Some("deadbeef"),
        )
        .expect("insert preparing");

        db.insert_journal_preparing(
            "op-2",
            JournalOpType::CacheHydrate,
            "file-456",
            None,
            "/tmp/target-2",
            None,
        )
        .expect("insert op-2");
        db.update_journal_state("op-2", JournalState::Committed)
            .expect("mark committed");

        let first = recover_storage_state(&mut db, &staging_dir).expect("first recovery");
        assert_eq!(first.preparing_cleaned, 1);
        assert_eq!(first.committed_cleaned, 1);
        assert_eq!(first.staged_detected, 0);
        assert!(!partial.exists());

        // Second recovery pass must be a clean no-op (strictly idempotent).
        let second = recover_storage_state(&mut db, &staging_dir).expect("second recovery");
        assert_eq!(second, RecoveryReport::default());
        assert_eq!(db.list_journal_entries().expect("list").len(), 0);
    }
}
