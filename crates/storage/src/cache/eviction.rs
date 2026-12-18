use crate::cache::fsync_parent_dir;
use crate::{AccountStateDb, JournalOpType, StorageError};
use rustix::fs::statvfs;
use std::collections::HashMap;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Thread-safe active handle reference counter preventing LRU eviction of open FUSE/reader blobs (`T6.2`).
#[derive(Debug, Clone, Default)]
pub struct ActiveHandleRegistry {
    counts: Arc<Mutex<HashMap<String, usize>>>,
}

impl ActiveHandleRegistry {
    /// Creates an empty handle registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Acquires an RAII guard marking `file_id` as actively open (`refcount += 1`).
    pub fn acquire(&self, file_id: &str) -> ActiveHandleGuard {
        if let Ok(mut map) = self.counts.lock() {
            *map.entry(file_id.to_owned()).or_insert(0) += 1;
        }
        ActiveHandleGuard {
            counts: Arc::clone(&self.counts),
            file_id: file_id.to_owned(),
        }
    }

    /// Returns the number of currently open handles on `file_id`.
    pub fn active_count(&self, file_id: &str) -> usize {
        self.counts
            .lock()
            .ok()
            .and_then(|m| m.get(file_id).copied())
            .unwrap_or(0)
    }

    /// Returns `true` if at least one handle is currently open on `file_id`.
    pub fn is_open(&self, file_id: &str) -> bool {
        self.active_count(file_id) > 0
    }
}

/// RAII handle guard automatically decrementing active open count on drop.
#[derive(Debug)]
pub struct ActiveHandleGuard {
    counts: Arc<Mutex<HashMap<String, usize>>>,
    file_id: String,
}

impl Drop for ActiveHandleGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.counts.lock()
            && let Some(cnt) = map.get_mut(&self.file_id)
        {
            if *cnt <= 1 {
                map.remove(&self.file_id);
            } else {
                *cnt -= 1;
            }
        }
    }
}

/// Filesystem capacity snapshot obtained safely via `rustix::fs::statvfs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskSpaceInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub free_bytes: u64,
}

/// Queries live Linux filesystem capacity for `path` via safe `statvfs` (`T-D04`, `TS-09`).
pub fn query_disk_space(path: &Path) -> Result<DiskSpaceInfo, StorageError> {
    let stat = statvfs(path).map_err(|errno| StorageError::Io {
        path: path.to_path_buf(),
        source: std::io::Error::from_raw_os_error(errno.raw_os_error()),
    })?;
    let frsize = if stat.f_frsize > 0 {
        stat.f_frsize
    } else {
        stat.f_bsize
    };
    Ok(DiskSpaceInfo {
        total_bytes: stat.f_blocks.saturating_mul(frsize),
        available_bytes: stat.f_bavail.saturating_mul(frsize),
        free_bytes: stat.f_bfree.saturating_mul(frsize),
    })
}

/// Injectable disk-space provider allowing deterministic `TS-09` low-disk testing alongside live `statvfs`.
pub trait DiskSpaceProvider: Send + Sync {
    fn disk_space(&self, path: &Path) -> Result<DiskSpaceInfo, StorageError>;
}

/// Default production disk-space provider backed by live Linux `statvfs(2)`.
#[derive(Debug, Clone, Copy, Default)]
pub struct StatvfsDiskSpaceProvider;

impl DiskSpaceProvider for StatvfsDiskSpaceProvider {
    fn disk_space(&self, path: &Path) -> Result<DiskSpaceInfo, StorageError> {
        query_disk_space(path)
    }
}

/// Bounded cache eviction policy (`PERF-09`, `VFS-06`, `TS-09`, `T-D04`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheEvictionPolicy {
    /// Maximum unpinned clean cache size in bytes.
    pub max_cache_bytes: u64,
    /// Minimum free disk space reserve required via `statvfs` before hydrating/pinning.
    pub min_free_space_bytes: u64,
    /// Eviction low-water target percentage (`1..=100`, default `85%`) preventing thrashing while
    /// keeping cache growth strictly `<= 105%` under continuous read load (`PERF-09`).
    pub low_water_percent: u8,
}

impl Default for CacheEvictionPolicy {
    fn default() -> Self {
        Self {
            max_cache_bytes: 5 * 1024 * 1024 * 1024,
            min_free_space_bytes: 1024 * 1024 * 1024,
            low_water_percent: 85,
        }
    }
}

/// Summary of one two-phase LRU eviction pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EvictionReport {
    pub evicted_file_ids: Vec<String>,
    pub bytes_reclaimed: u64,
    pub skipped_open_handles: usize,
    pub remaining_unpinned_bytes: u64,
    pub available_disk_bytes_after: u64,
}

/// Enforces `max_cache_bytes` and `min_free_space_bytes` using strict two-phase safe LRU eviction
/// (`storage_journal` `cache_evict` -> `evicting=1` -> `unlink` -> `fsync(dir)` -> SQLite delete).
///
/// Hard invariants (`T6.2`, `PERF-09`, `VFS-06`):
/// - NEVER evicts entries with `pinned == 1`.
/// - NEVER evicts entries with `dirty == 1`.
/// - NEVER evicts entries with `handles.active_count(file_id) > 0`.
/// - Returns `Err(StorageError::InsufficientDiskSpace)` if free disk space remains below
///   `policy.min_free_space_bytes` after evicting every eligible candidate.
pub fn enforce_cache_bounds(
    db: &mut AccountStateDb,
    blobs_dir: &Path,
    policy: CacheEvictionPolicy,
    handles: &ActiveHandleRegistry,
    disk_provider: &dyn DiskSpaceProvider,
    incoming_bytes: u64,
) -> Result<EvictionReport, StorageError> {
    let usage = db.sum_cache_usage_bytes()?;
    let disk_before = disk_provider.disk_space(blobs_dir)?;
    let mut unpinned_bytes = usage.unpinned_bytes;
    let mut available_bytes = disk_before.available_bytes;

    let over_cache_cap = unpinned_bytes.saturating_add(incoming_bytes) > policy.max_cache_bytes;
    let under_free_space =
        available_bytes.saturating_sub(incoming_bytes) < policy.min_free_space_bytes;

    if !over_cache_cap && !under_free_space {
        return Ok(EvictionReport {
            remaining_unpinned_bytes: unpinned_bytes,
            available_disk_bytes_after: available_bytes,
            ..EvictionReport::default()
        });
    }

    let low_water_pct = u64::from(policy.low_water_percent.clamp(1, 100));
    let target_unpinned = policy
        .max_cache_bytes
        .saturating_mul(low_water_pct)
        .saturating_div(100);

    // Strictly ordered oldest-accessed first (`WHERE pinned = 0 AND dirty = 0`).
    let candidates = db.list_evictable_cache_entries_lru()?;
    let mut report = EvictionReport::default();

    for entry in candidates {
        let still_over_cap = unpinned_bytes.saturating_add(incoming_bytes) > target_unpinned
            && unpinned_bytes.saturating_add(incoming_bytes) > policy.max_cache_bytes
            || (over_cache_cap && unpinned_bytes.saturating_add(incoming_bytes) > target_unpinned);
        let still_under_disk =
            available_bytes.saturating_sub(incoming_bytes) < policy.min_free_space_bytes;
        if !still_over_cap && !still_under_disk {
            break;
        }

        // Defense-in-depth invariant checks (never evict pinned, dirty, or open FUSE handle!).
        if entry.pinned || entry.dirty {
            continue;
        }
        if handles.is_open(&entry.file_id) {
            report.skipped_open_handles += 1;
            continue;
        }

        evict_single_entry_two_phase(db, &entry.file_id, Path::new(&entry.blob_path))?;

        let reclaimed = entry.size_bytes;
        unpinned_bytes = unpinned_bytes.saturating_sub(reclaimed);
        available_bytes = available_bytes.saturating_add(reclaimed);
        report.bytes_reclaimed = report.bytes_reclaimed.saturating_add(reclaimed);
        report.evicted_file_ids.push(entry.file_id);
    }

    report.remaining_unpinned_bytes = unpinned_bytes;
    report.available_disk_bytes_after = available_bytes;

    // Final free-space safety guard (`TS-09`, `T-D04`): refuse new hydration if disk remains tight!
    if available_bytes.saturating_sub(incoming_bytes) < policy.min_free_space_bytes {
        return Err(StorageError::InsufficientDiskSpace {
            available_bytes,
            required_bytes: incoming_bytes.saturating_add(policy.min_free_space_bytes),
        });
    }

    Ok(report)
}

/// Checks whether pinning `required_bytes` respects `min_free_space_bytes` (`T6.3`).
pub fn check_disk_headroom_for_pin(
    blobs_dir: &Path,
    required_bytes: u64,
    min_free_space_bytes: u64,
    disk_provider: &dyn DiskSpaceProvider,
) -> Result<DiskSpaceInfo, StorageError> {
    let info = disk_provider.disk_space(blobs_dir)?;
    let needed_total = required_bytes.saturating_add(min_free_space_bytes);
    if info.available_bytes < needed_total {
        return Err(StorageError::InsufficientDiskSpace {
            available_bytes: info.available_bytes,
            required_bytes: needed_total,
        });
    }
    Ok(info)
}

/// Executes strict two-phase eviction for one verified clean, unpinned, closed entry (`ARCHITECTURE.md` §4.2.1):
/// 1. Durable SQLite transaction (`synchronous = FULL`): insert `storage_journal(cache_evict)` + set `evicting = 1`.
/// 2. Idempotent `unlink(blob_path)` (`ENOENT` ignored) + `fsync(blobs_dir)`.
/// 3. Durable SQLite transaction (`synchronous = FULL`): delete `cache_entries` row + delete `storage_journal` row.
pub fn evict_single_entry_two_phase(
    db: &mut AccountStateDb,
    file_id: &str,
    blob_path: &Path,
) -> Result<(), StorageError> {
    let op_id = Uuid::new_v4().to_string();
    let now = unix_now_secs();
    let target_str = blob_path.to_string_lossy().into_owned();

    // Phase 1: Journal intent + mark `evicting = 1` atomically (`synchronous = FULL`).
    db.with_durable_transaction(|tx| {
        tx.execute(
            r"
            INSERT INTO storage_journal (
                op_id, op_type, file_id, staging_path, target_path,
                expected_sha256, state, created_at, updated_at
            ) VALUES (?1, ?2, ?3, NULL, ?4, NULL, 'preparing', ?5, ?5)
            ",
            rusqlite::params![
                op_id,
                JournalOpType::CacheEvict.as_str(),
                file_id,
                target_str,
                now
            ],
        )?;
        tx.execute(
            "UPDATE cache_entries SET evicting = 1 WHERE file_id = ?1 AND pinned = 0 AND dirty = 0",
            [file_id],
        )?;
        Ok(())
    })?;

    // Phase 2: Idempotent physical `unlink` + `fsync(parent_dir)`.
    match fs::remove_file(blob_path) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(source) => {
            return Err(StorageError::Io {
                path: blob_path.to_path_buf(),
                source,
            });
        }
    }
    let _ = fsync_parent_dir(blob_path);

    // Phase 3: Remove `cache_entries` and `storage_journal` rows atomically (`synchronous = FULL`).
    db.with_durable_transaction(|tx| {
        tx.execute("DELETE FROM cache_entries WHERE file_id = ?1", [file_id])?;
        tx.execute("DELETE FROM storage_journal WHERE op_id = ?1", [&op_id])?;
        Ok(())
    })?;

    Ok(())
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
