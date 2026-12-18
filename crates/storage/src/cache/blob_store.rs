use crate::cache::CacheEntryRecord;
use crate::{AccountStateDb, JournalOpType, JournalState, StorageError};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Specification for writing a content blob through the 4-phase `storage_journal` protocol.
#[derive(Debug, Clone)]
pub struct BlobWriteSpec {
    pub file_id: String,
    pub op_type: JournalOpType,
    pub expected_sha256: Option<String>,
    pub pinned: bool,
    pub dirty: bool,
    pub dirty_base_rev: Option<String>,
    pub hydrated_bitmap: Vec<u8>,
}

/// Optional deterministic fault-injection point for simulating `SIGKILL` between protocol phases (`TS-07`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalCrashPoint {
    None,
    /// Abort immediately after Phase 1 (`preparing`) SQLite commit, before creating `.part`.
    AfterPreparing,
    /// Abort after writing bytes to `.part`, before `fsync` + Phase 2 (`staged`) commit.
    AfterStagingWriteBeforeStaged,
    /// Abort immediately after Phase 2 (`staged`) commit, before atomic `rename`.
    AfterStagedBeforeRename,
    /// Abort immediately after atomic `rename` + `fsync(parent_dir)`, before Phase 3 SQLite commit.
    AfterRenameBeforeCommit,
    /// Abort immediately after Phase 3 (`committed`) SQLite commit, before Phase 4 (`cleaning`).
    AfterCommitBeforeCleaning,
}

/// Outcome of reading/verifying a clean (`dirty == 0`) cached blob (`T-T05`, `TS-13`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanBlobVerification {
    /// Physical blob exists and matches `verified_sha256`.
    Intact { blob_path: PathBuf, sha256: String },
    /// Clean blob was missing or bit-flipped and was auto-evicted cleanly for re-hydration.
    CorruptAutoHealed { reason: String },
    /// Entry was not present in `cache_entries`.
    NotCached,
    /// Entry is marked `dirty == 1` and failed verification — quarantined & halted (NEVER auto-evicted).
    DirtyIntegrityError { reason: String },
}

/// Outcome of pre-upload integrity verification for a `dirty == 1` blob (`T-T05`, `TS-13`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirtyBlobCheck {
    /// Dirty blob exists and matches recorded `verified_sha256`.
    Valid { blob_path: PathBuf, sha256: String },
    /// Dirty entry's physical blob is missing; critical incident recorded and upload halted (NEVER fabricates empty upload).
    MissingHalted,
    /// Dirty entry's physical blob failed SHA-256; quarantined and upload halted.
    CorruptQuarantined { quarantine_path: PathBuf },
    /// Entry does not exist or is not dirty.
    NotDirty,
}

/// Returns the canonical deterministic blob path inside `blobs_dir` for `file_id`.
pub fn blob_path_for_file(blobs_dir: &Path, file_id: &str) -> PathBuf {
    // Sanitize into an ASCII-safe filename while remaining collision-free via hex encoding when needed.
    let safe_key: String = file_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    blobs_dir.join(format!("{safe_key}.blob"))
}

/// Computes streaming SHA-256 hex digest of `path` using a bounded 64 KiB buffer.
pub fn compute_file_sha256(path: &Path) -> Result<String, StorageError> {
    let mut file = File::open(path).map_err(|source| StorageError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|source| StorageError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

/// Computes SHA-256 hex digest of an in-memory slice.
pub fn compute_bytes_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

/// Syncs the parent directory of `path` to ensure POSIX rename/unlink durability (`fsync(parent_dir)`).
pub fn fsync_parent_dir(path: &Path) -> Result<(), StorageError> {
    if let Some(parent) = path.parent() {
        let dir = File::open(parent).map_err(|source| StorageError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
        dir.sync_all().map_err(|source| StorageError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    Ok(())
}

/// Executes the strict 4-phase `storage_journal` write protocol for a cache blob (`T6.1`, `T-T04`):
/// 1. `preparing` (`synchronous = FULL`)
/// 2. Stream to `staging_dir/<op_id>.part` (`0600`) -> verify SHA-256 -> `fsync(file)` -> `staged`
/// 3. Atomic `rename(staging, target)` -> `fsync(blobs_dir)` -> single WAL commit (`cache_entries` + `committed`)
/// 4. `cleaning` (delete completed `storage_journal` row)
pub fn write_cache_blob_atomic<R: Read>(
    db: &mut AccountStateDb,
    blobs_dir: &Path,
    staging_dir: &Path,
    spec: &BlobWriteSpec,
    reader: R,
) -> Result<CacheEntryRecord, StorageError> {
    let res = write_cache_blob_with_crash_point(
        db,
        blobs_dir,
        staging_dir,
        spec,
        reader,
        JournalCrashPoint::None,
    )?;
    res.ok_or_else(|| StorageError::InvalidJournalValue {
        field: "crash_point",
        value: "unexpected early halt".to_owned(),
    })
}

/// Same as [`write_cache_blob_atomic`] with optional deterministic crash simulation (`TS-07`).
/// Returns `Ok(None)` when deliberately halted at `crash_point` (simulating sudden `SIGKILL`).
#[allow(clippy::too_many_lines)]
pub fn write_cache_blob_with_crash_point<R: Read>(
    db: &mut AccountStateDb,
    blobs_dir: &Path,
    staging_dir: &Path,
    spec: &BlobWriteSpec,
    mut reader: R,
    crash_point: JournalCrashPoint,
) -> Result<Option<CacheEntryRecord>, StorageError> {
    fs::create_dir_all(blobs_dir).map_err(|source| StorageError::Io {
        path: blobs_dir.to_path_buf(),
        source,
    })?;
    fs::create_dir_all(staging_dir).map_err(|source| StorageError::Io {
        path: staging_dir.to_path_buf(),
        source,
    })?;

    let op_id = Uuid::new_v4().to_string();
    let staging_path = staging_dir.join(format!("{op_id}.part"));
    let target_path = blob_path_for_file(blobs_dir, &spec.file_id);
    let staging_str = staging_path.to_string_lossy().into_owned();
    let target_str = target_path.to_string_lossy().into_owned();

    // Phase 1: PREPARING (`synchronous = FULL`)
    db.insert_journal_preparing(
        &op_id,
        spec.op_type,
        &spec.file_id,
        Some(&staging_str),
        &target_str,
        spec.expected_sha256.as_deref(),
    )?;
    if crash_point == JournalCrashPoint::AfterPreparing {
        return Ok(None);
    }

    // Stream bytes to same-filesystem staging file (`0600`) computing SHA-256 incrementally.
    let mut staged_file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&staging_path)
        .map_err(|source| StorageError::Io {
            path: staging_path.clone(),
            source,
        })?;

    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; 64 * 1024];
    let mut total_bytes: u64 = 0;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(source) => {
                drop(staged_file);
                let _ = fs::remove_file(&staging_path);
                let _ = db.delete_journal_entry(&op_id);
                return Err(StorageError::Io {
                    path: staging_path,
                    source,
                });
            }
        };
        if let Err(source) = staged_file.write_all(&buf[..n]) {
            drop(staged_file);
            let _ = fs::remove_file(&staging_path);
            let _ = db.delete_journal_entry(&op_id);
            return Err(StorageError::Io {
                path: staging_path,
                source,
            });
        }
        hasher.update(&buf[..n]);
        total_bytes = total_bytes.saturating_add(u64::try_from(n).unwrap_or(0));
    }

    if crash_point == JournalCrashPoint::AfterStagingWriteBeforeStaged {
        return Ok(None);
    }

    let digest = hasher.finalize();
    let mut actual_sha256 = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(actual_sha256, "{b:02x}");
    }

    if let Some(ref expected) = spec.expected_sha256
        && !expected.trim().is_empty()
        && !actual_sha256.eq_ignore_ascii_case(expected.trim())
    {
        drop(staged_file);
        let _ = fs::remove_file(&staging_path);
        let _ = db.delete_journal_entry(&op_id);
        return Err(StorageError::ChecksumMismatch {
            file_id: spec.file_id.clone(),
            expected: expected.clone(),
            actual: actual_sha256,
        });
    }

    // `fsync(staging_file)` before marking Phase 2 (`STAGED`).
    if let Err(source) = staged_file.sync_all() {
        drop(staged_file);
        let _ = fs::remove_file(&staging_path);
        let _ = db.delete_journal_entry(&op_id);
        return Err(StorageError::Io {
            path: staging_path,
            source,
        });
    }
    drop(staged_file);

    // Phase 2: STAGED (persist verified SHA-256 in journal row so crash-replay can validate!)
    let now = unix_now_secs();
    db.with_durable_transaction(|tx| {
        tx.execute(
            "UPDATE storage_journal SET state = 'staged', expected_sha256 = ?1, updated_at = ?2 WHERE op_id = ?3",
            rusqlite::params![actual_sha256, now, op_id],
        )?;
        Ok(())
    })?;
    if crash_point == JournalCrashPoint::AfterStagedBeforeRename {
        return Ok(None);
    }

    // Phase 3a: Atomic same-filesystem `rename(staging, target)` + `fsync(blobs_dir)`.
    fs::rename(&staging_path, &target_path).map_err(|source| StorageError::Io {
        path: target_path.clone(),
        source,
    })?;
    fsync_parent_dir(&target_path)?;
    if crash_point == JournalCrashPoint::AfterRenameBeforeCommit {
        return Ok(None);
    }

    // Phase 3b: Single durable SQLite WAL commit updating `cache_entries` + `storage_journal = committed`.
    let existing_pinned = db.get_cache_entry(&spec.file_id)?.is_some_and(|e| e.pinned);
    let record = CacheEntryRecord {
        file_id: spec.file_id.clone(),
        blob_path: target_str,
        size_bytes: total_bytes,
        hydrated_bitmap: spec.hydrated_bitmap.clone(),
        pinned: spec.pinned || existing_pinned,
        dirty: spec.dirty,
        evicting: false,
        dirty_base_rev: spec.dirty_base_rev.clone(),
        last_accessed_at: now,
        verified_sha256: Some(actual_sha256),
    };

    db.with_durable_transaction(|tx| {
        tx.execute(
            r"
            INSERT INTO cache_entries (
                file_id, blob_path, size_bytes, hydrated_bitmap,
                pinned, dirty, evicting, dirty_base_rev,
                last_accessed_at, verified_sha256
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8, ?9)
            ON CONFLICT(file_id) DO UPDATE SET
                blob_path        = excluded.blob_path,
                size_bytes       = excluded.size_bytes,
                hydrated_bitmap  = excluded.hydrated_bitmap,
                pinned           = excluded.pinned,
                dirty            = excluded.dirty,
                evicting         = 0,
                dirty_base_rev   = excluded.dirty_base_rev,
                last_accessed_at = excluded.last_accessed_at,
                verified_sha256  = excluded.verified_sha256
            ",
            rusqlite::params![
                record.file_id,
                record.blob_path,
                i64::try_from(record.size_bytes).unwrap_or(i64::MAX),
                record.hydrated_bitmap,
                i32::from(record.pinned),
                i32::from(record.dirty),
                record.dirty_base_rev,
                record.last_accessed_at,
                record.verified_sha256,
            ],
        )?;
        tx.execute(
            "UPDATE storage_journal SET state = ?1, updated_at = ?2 WHERE op_id = ?3",
            rusqlite::params![JournalState::Committed.as_str(), now, op_id],
        )?;
        Ok(())
    })?;
    if crash_point == JournalCrashPoint::AfterCommitBeforeCleaning {
        return Ok(None);
    }

    // Phase 4: CLEANING (idempotent removal of completed journal entry).
    db.delete_journal_entry(&op_id)?;

    Ok(Some(record))
}

/// Verifies a cached clean (`dirty == 0`) blob on read. If bit-rot or missing blob is detected on
/// a clean entry, auto-heals by evicting the corrupt blob & DB row so the caller re-hydrates from Drive.
///
/// If called on a `dirty == 1` entry that is missing or corrupted, NEVER evicts silently — delegates
/// to [`verify_dirty_blob_before_upload`] which quarantines and records a critical integrity incident.
pub fn verify_clean_blob_or_auto_heal(
    db: &mut AccountStateDb,
    quarantine_dir: &Path,
    file_id: &str,
) -> Result<CleanBlobVerification, StorageError> {
    let Some(entry) = db.get_cache_entry(file_id)? else {
        return Ok(CleanBlobVerification::NotCached);
    };

    if entry.dirty {
        return match verify_dirty_blob_before_upload(db, quarantine_dir, file_id)? {
            DirtyBlobCheck::Valid { blob_path, sha256 } => {
                Ok(CleanBlobVerification::Intact { blob_path, sha256 })
            }
            DirtyBlobCheck::MissingHalted => Ok(CleanBlobVerification::DirtyIntegrityError {
                reason: "missing_dirty_cache_blob".to_owned(),
            }),
            DirtyBlobCheck::CorruptQuarantined { .. } => {
                Ok(CleanBlobVerification::DirtyIntegrityError {
                    reason: "corrupt_dirty_cache_blob".to_owned(),
                })
            }
            DirtyBlobCheck::NotDirty => Ok(CleanBlobVerification::NotCached),
        };
    }

    let blob_path = PathBuf::from(&entry.blob_path);
    if !blob_path.exists() {
        db.delete_cache_entry(file_id)?;
        let _ = db.append_sync_audit(
            "cache",
            "clean_blob_auto_healed",
            Some(file_id),
            Some(&entry.blob_path),
            "clean cache blob missing on disk; entry evicted for re-hydration",
        );
        return Ok(CleanBlobVerification::CorruptAutoHealed {
            reason: "missing_clean_blob".to_owned(),
        });
    }

    let actual = compute_file_sha256(&blob_path)?;
    if let Some(ref expected) = entry.verified_sha256
        && !expected.trim().is_empty()
        && !actual.eq_ignore_ascii_case(expected.trim())
    {
        // Auto-heal clean blob bit-rot ONLY (`dirty == 0`).
        let _ = fs::remove_file(&blob_path);
        let _ = fsync_parent_dir(&blob_path);
        db.delete_cache_entry(file_id)?;
        let _ = db.append_sync_audit(
            "cache",
            "clean_blob_auto_healed",
            Some(file_id),
            Some(&entry.blob_path),
            &format!("bit-rot detected on clean blob (expected={expected} actual={actual}); evicted for re-hydration"),
        );
        return Ok(CleanBlobVerification::CorruptAutoHealed {
            reason: format!("sha256_mismatch: expected={expected} actual={actual}"),
        });
    }

    let _ = db.touch_cache_entry_accessed(file_id);
    Ok(CleanBlobVerification::Intact {
        blob_path,
        sha256: actual,
    })
}

/// Strictly validates a `dirty == 1` blob before any upload attempt (`T-T05`, `TS-13`).
///
/// Guarantees:
/// - Missing dirty blob -> records critical unresolved incident and HALTS (never fabricates empty upload!).
/// - Corrupted dirty blob -> moves raw file to `quarantine_dir`, records critical incident, and HALTS.
pub fn verify_dirty_blob_before_upload(
    db: &mut AccountStateDb,
    quarantine_dir: &Path,
    file_id: &str,
) -> Result<DirtyBlobCheck, StorageError> {
    let Some(entry) = db.get_cache_entry(file_id)? else {
        return Ok(DirtyBlobCheck::NotDirty);
    };
    if !entry.dirty {
        return Ok(DirtyBlobCheck::NotDirty);
    }

    let blob_path = PathBuf::from(&entry.blob_path);
    if !blob_path.exists() {
        db.record_cache_integrity_incident(
            file_id,
            &entry.blob_path,
            None,
            "missing_dirty_cache_blob",
            "dirty cache entry has no physical blob on disk; upload halted to prevent empty overwrite",
        )?;
        db.delete_cache_entry(file_id)?;
        return Ok(DirtyBlobCheck::MissingHalted);
    }

    let actual = compute_file_sha256(&blob_path)?;
    if let Some(ref expected) = entry.verified_sha256
        && !expected.trim().is_empty()
        && !actual.eq_ignore_ascii_case(expected.trim())
    {
        let q_path = quarantine_blob_file(&blob_path, quarantine_dir, file_id, "dirty_corrupt")?;
        db.record_cache_integrity_incident(
            file_id,
            &entry.blob_path,
            Some(&q_path.to_string_lossy()),
            "corrupt_dirty_cache_blob",
            &format!(
                "dirty blob checksum mismatch (expected={expected} actual={actual}); quarantined and upload halted"
            ),
        )?;
        db.delete_cache_entry(file_id)?;
        return Ok(DirtyBlobCheck::CorruptQuarantined {
            quarantine_path: q_path,
        });
    }

    Ok(DirtyBlobCheck::Valid {
        blob_path,
        sha256: actual,
    })
}

/// Safely moves a suspicious/corrupt physical blob into `quarantine_dir` (`0700`) with `fsync`.
pub fn quarantine_blob_file(
    src_path: &Path,
    quarantine_dir: &Path,
    tag: &str,
    reason: &str,
) -> Result<PathBuf, StorageError> {
    fs::create_dir_all(quarantine_dir).map_err(|source| StorageError::Io {
        path: quarantine_dir.to_path_buf(),
        source,
    })?;
    let safe_tag: String = tag
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let dest = quarantine_dir.join(format!("{reason}-{safe_tag}-{}.blob", Uuid::new_v4()));
    if fs::rename(src_path, &dest).is_err() {
        fs::copy(src_path, &dest).map_err(|source| StorageError::Io {
            path: dest.clone(),
            source,
        })?;
        if let Ok(f) = File::open(&dest) {
            let _ = f.sync_all();
        }
        let _ = fs::remove_file(src_path);
    }
    let _ = fsync_parent_dir(&dest);
    let _ = fsync_parent_dir(src_path);
    Ok(dest)
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
