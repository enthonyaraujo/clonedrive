use crate::{AccountStateDb, StorageError};
use rusqlite::OptionalExtension;
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// Persistent metadata row in `cache_entries` (`ARCHITECTURE.md` §4.2, `VFS-05`, `VFS-06`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntryRecord {
    pub file_id: String,
    pub blob_path: String,
    pub size_bytes: u64,
    pub hydrated_bitmap: Vec<u8>,
    pub pinned: bool,
    pub dirty: bool,
    pub evicting: bool,
    pub dirty_base_rev: Option<String>,
    pub last_accessed_at: i64,
    pub verified_sha256: Option<String>,
}

/// Aggregate disk usage breakdown across `cache_entries`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheUsageBreakdown {
    pub total_bytes: u64,
    pub unpinned_bytes: u64,
    pub pinned_bytes: u64,
    pub dirty_bytes: u64,
    pub entry_count: usize,
    pub pinned_count: usize,
    pub dirty_count: usize,
}

impl AccountStateDb {
    /// Durably inserts or replaces a `cache_entries` row under `PRAGMA synchronous = FULL`.
    pub fn upsert_cache_entry(&mut self, entry: &CacheEntryRecord) -> Result<(), StorageError> {
        let accessed = if entry.last_accessed_at > 0 {
            entry.last_accessed_at
        } else {
            unix_now_secs()
        };
        self.with_durable_transaction(|tx| {
            tx.execute(
                r"
                INSERT INTO cache_entries (
                    file_id, blob_path, size_bytes, hydrated_bitmap,
                    pinned, dirty, evicting, dirty_base_rev,
                    last_accessed_at, verified_sha256
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                ON CONFLICT(file_id) DO UPDATE SET
                    blob_path        = excluded.blob_path,
                    size_bytes       = excluded.size_bytes,
                    hydrated_bitmap  = excluded.hydrated_bitmap,
                    pinned           = excluded.pinned,
                    dirty            = excluded.dirty,
                    evicting         = excluded.evicting,
                    dirty_base_rev   = excluded.dirty_base_rev,
                    last_accessed_at = excluded.last_accessed_at,
                    verified_sha256  = excluded.verified_sha256
                ",
                rusqlite::params![
                    entry.file_id,
                    entry.blob_path,
                    i64::try_from(entry.size_bytes).unwrap_or(i64::MAX),
                    entry.hydrated_bitmap,
                    i32::from(entry.pinned),
                    i32::from(entry.dirty),
                    i32::from(entry.evicting),
                    entry.dirty_base_rev,
                    accessed,
                    entry.verified_sha256,
                ],
            )?;
            Ok(())
        })
    }

    /// Fetches a single `cache_entries` row by `file_id`.
    pub fn get_cache_entry(&self, file_id: &str) -> Result<Option<CacheEntryRecord>, StorageError> {
        let row = self
            .connection()
            .query_row(
                r"
                SELECT file_id, blob_path, size_bytes, hydrated_bitmap,
                       pinned, dirty, evicting, dirty_base_rev,
                       last_accessed_at, verified_sha256
                FROM cache_entries
                WHERE file_id = ?1
                ",
                [file_id],
                map_cache_entry_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Lists all `cache_entries` ordered by `last_accessed_at ASC, file_id ASC`.
    pub fn list_cache_entries(&self) -> Result<Vec<CacheEntryRecord>, StorageError> {
        let mut stmt = self.connection().prepare(
            r"
            SELECT file_id, blob_path, size_bytes, hydrated_bitmap,
                   pinned, dirty, evicting, dirty_base_rev,
                   last_accessed_at, verified_sha256
            FROM cache_entries
            ORDER BY last_accessed_at ASC, file_id ASC
            ",
        )?;
        let rows = stmt
            .query_map([], map_cache_entry_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Lists all `cache_entries` marked `pinned = 1` (`VFS-05`).
    pub fn list_pinned_cache_entries(&self) -> Result<Vec<CacheEntryRecord>, StorageError> {
        let mut stmt = self.connection().prepare(
            r"
            SELECT file_id, blob_path, size_bytes, hydrated_bitmap,
                   pinned, dirty, evicting, dirty_base_rev,
                   last_accessed_at, verified_sha256
            FROM cache_entries
            WHERE pinned = 1
            ORDER BY last_accessed_at DESC, file_id ASC
            ",
        )?;
        let rows = stmt
            .query_map([], map_cache_entry_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Lists evictable (`pinned = 0 AND dirty = 0`) entries ordered oldest-accessed first (LRU).
    pub fn list_evictable_cache_entries_lru(&self) -> Result<Vec<CacheEntryRecord>, StorageError> {
        let mut stmt = self.connection().prepare(
            r"
            SELECT file_id, blob_path, size_bytes, hydrated_bitmap,
                   pinned, dirty, evicting, dirty_base_rev,
                   last_accessed_at, verified_sha256
            FROM cache_entries
            WHERE pinned = 0 AND dirty = 0
            ORDER BY last_accessed_at ASC, file_id ASC
            ",
        )?;
        let rows = stmt
            .query_map([], map_cache_entry_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Updates `pinned` flag for an existing cache entry under `synchronous = FULL`.
    pub fn set_cache_entry_pinned(
        &mut self,
        file_id: &str,
        pinned: bool,
    ) -> Result<bool, StorageError> {
        self.with_durable_transaction(|tx| {
            let changed = tx.execute(
                "UPDATE cache_entries SET pinned = ?1 WHERE file_id = ?2",
                rusqlite::params![i32::from(pinned), file_id],
            )?;
            Ok(changed > 0)
        })
    }

    /// Marks or clears `evicting = 1` for two-phase LRU eviction under `synchronous = FULL`.
    pub fn mark_cache_entry_evicting(
        &mut self,
        file_id: &str,
        evicting: bool,
    ) -> Result<bool, StorageError> {
        self.with_durable_transaction(|tx| {
            let changed = tx.execute(
                "UPDATE cache_entries SET evicting = ?1 WHERE file_id = ?2",
                rusqlite::params![i32::from(evicting), file_id],
            )?;
            Ok(changed > 0)
        })
    }

    /// Updates `last_accessed_at` to current Unix timestamp (LRU refresh).
    pub fn touch_cache_entry_accessed(&mut self, file_id: &str) -> Result<bool, StorageError> {
        let now = unix_now_secs();
        let changed = self.connection().execute(
            "UPDATE cache_entries SET last_accessed_at = ?1 WHERE file_id = ?2",
            rusqlite::params![now, file_id],
        )?;
        Ok(changed > 0)
    }

    /// Deletes a `cache_entries` row under `synchronous = FULL`.
    pub fn delete_cache_entry(&mut self, file_id: &str) -> Result<bool, StorageError> {
        self.with_durable_transaction(|tx| {
            let changed = tx.execute("DELETE FROM cache_entries WHERE file_id = ?1", [file_id])?;
            Ok(changed > 0)
        })
    }

    /// Computes aggregate cache disk usage across pinned, unpinned, and dirty entries.
    pub fn sum_cache_usage_bytes(&self) -> Result<CacheUsageBreakdown, StorageError> {
        let entries = self.list_cache_entries()?;
        let mut usage = CacheUsageBreakdown::default();
        for entry in entries {
            usage.entry_count += 1;
            usage.total_bytes = usage.total_bytes.saturating_add(entry.size_bytes);
            if entry.pinned {
                usage.pinned_count += 1;
                usage.pinned_bytes = usage.pinned_bytes.saturating_add(entry.size_bytes);
            } else {
                usage.unpinned_bytes = usage.unpinned_bytes.saturating_add(entry.size_bytes);
            }
            if entry.dirty {
                usage.dirty_count += 1;
                usage.dirty_bytes = usage.dirty_bytes.saturating_add(entry.size_bytes);
            }
        }
        Ok(usage)
    }

    /// Returns `true` when `sha256_hex` matches a known clean baseline in `sync_state` or `remote_nodes`.
    pub fn is_sha256_known_clean(&self, sha256_hex: &str) -> Result<bool, StorageError> {
        let lower = sha256_hex.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return Ok(false);
        }
        let in_remote: i64 = self.connection().query_row(
            "SELECT COUNT(*) FROM remote_nodes WHERE LOWER(sha256_checksum) = ?1",
            [&lower],
            |row| row.get(0),
        )?;
        if in_remote > 0 {
            return Ok(true);
        }
        let in_sync: i64 = self.connection().query_row(
            "SELECT COUNT(*) FROM sync_state WHERE LOWER(base_local_sha256) = ?1",
            [&lower],
            |row| row.get(0),
        )?;
        Ok(in_sync > 0)
    }

    /// Lists local/staging paths associated with open (`queued`, `active`, `paused`) resumable transfer jobs.
    pub fn list_open_transfer_paths(&self) -> Result<HashSet<String>, StorageError> {
        let mut stmt = self.connection().prepare(
            "SELECT local_path FROM transfer_jobs WHERE state IN ('queued', 'active', 'paused')",
        )?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().collect())
    }

    /// Durably records a critical cache integrity incident (missing or corrupt dirty blob,
    /// or quarantined unknown orphan blob) into `conflicts` and `sync_audit_log` (`T-T05`, `TS-13`).
    ///
    /// Deduplicates by `(file_id, reason)` against existing unresolved conflicts for strict idempotency.
    pub fn record_cache_integrity_incident(
        &mut self,
        file_id: &str,
        blob_path: &str,
        quarantine_path: Option<&str>,
        reason: &str,
        detail: &str,
    ) -> Result<bool, StorageError> {
        let already_recorded: i64 = self.connection().query_row(
            "SELECT COUNT(*) FROM conflicts WHERE file_id = ?1 AND reason = ?2 AND resolved_at IS NULL",
            rusqlite::params![file_id, reason],
            |row| row.get(0),
        )?;
        if already_recorded > 0 {
            return Ok(false);
        }

        let now = unix_now_secs();
        let conflict_id = Uuid::new_v4().to_string();
        let copy_path = quarantine_path.unwrap_or(blob_path);
        self.with_durable_transaction(|tx| {
            tx.execute(
                r"
                INSERT INTO conflicts (
                    conflict_id, root_id, file_id, local_path, conflict_copy_path,
                    reason, detected_at
                ) VALUES (?1, '', ?2, ?3, ?4, ?5, ?6)
                ",
                rusqlite::params![conflict_id, file_id, blob_path, copy_path, reason, now],
            )?;
            tx.execute(
                r"
                INSERT INTO sync_audit_log (root_id, event_kind, file_id, relative_path, detail, created_at)
                VALUES ('cache', ?1, ?2, ?3, ?4, ?5)
                ",
                rusqlite::params![reason, file_id, blob_path, detail, now],
            )?;
            Ok(())
        })?;
        Ok(true)
    }
}

fn map_cache_entry_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<CacheEntryRecord> {
    let size_i64: i64 = row.get(2)?;
    Ok(CacheEntryRecord {
        file_id: row.get(0)?,
        blob_path: row.get(1)?,
        size_bytes: u64::try_from(size_i64).unwrap_or(0),
        hydrated_bitmap: row.get(3)?,
        pinned: row.get::<_, i32>(4)? != 0,
        dirty: row.get::<_, i32>(5)? != 0,
        evicting: row.get::<_, i32>(6)? != 0,
        dirty_base_rev: row.get(7)?,
        last_accessed_at: row.get(8)?,
        verified_sha256: row.get(9)?,
    })
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
