use crate::{AccountStateDb, StorageError};
use clonedrive_core::FileId;
use clonedrive_core::xdg::{SECURE_FILE_MODE, ensure_secure_dir};
use rusqlite::OptionalExtension;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Default disk ceiling for per-account thumbnail cache (`64 MiB`, `FM-15`).
pub const DEFAULT_THUMBNAIL_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Default maximum number of cached thumbnails per account (`FM-15`).
pub const DEFAULT_THUMBNAIL_MAX_ENTRIES: usize = 500;

/// Cached thumbnail metadata entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbnailCacheEntry {
    pub file_id: FileId,
    pub blob_path: PathBuf,
    pub mime_type: String,
    pub size_bytes: u64,
    pub last_accessed_at: i64,
}

/// Bounded LRU disk cache for Drive thumbnails (`FM-15`), storing files strictly inside an
/// isolated `0700` per-account directory with `0600` atomic `.part` -> `fsync` -> `rename` writes.
#[derive(Debug, Clone)]
pub struct ThumbnailLruCache {
    dir: PathBuf,
    max_bytes: u64,
    max_entries: usize,
}

impl ThumbnailLruCache {
    /// Creates a bounded LRU thumbnail cache rooted at `cache_dir/thumbnails`.
    pub fn new(account_cache_dir: &Path, max_bytes: u64, max_entries: usize) -> Self {
        Self {
            dir: account_cache_dir.join("thumbnails"),
            max_bytes: max_bytes.max(1024),
            max_entries: max_entries.max(1),
        }
    }

    /// Creates a cache using the default `64 MiB` / `500`-entry limits.
    pub fn with_defaults(account_cache_dir: &Path) -> Self {
        Self::new(
            account_cache_dir,
            DEFAULT_THUMBNAIL_MAX_BYTES,
            DEFAULT_THUMBNAIL_MAX_ENTRIES,
        )
    }

    /// Returns the root directory storing thumbnail blobs.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Looks up a cached thumbnail by `file_id`, updating its `last_accessed_at` timestamp on hit.
    ///
    /// Automatically removes stale DB metadata if the backing blob was deleted externally.
    pub fn get(
        &self,
        db: &AccountStateDb,
        file_id: &FileId,
    ) -> Result<Option<ThumbnailCacheEntry>, StorageError> {
        let row: Option<(String, String, i64, i64)> = db
            .connection()
            .query_row(
                "SELECT blob_path, mime_type, size_bytes, last_accessed_at FROM thumbnail_cache WHERE file_id = ?1",
                [file_id.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;

        let Some((blob_path_str, mime_type, size_bytes, _)) = row else {
            return Ok(None);
        };
        let blob_path = PathBuf::from(&blob_path_str);
        if !blob_path.is_file() {
            let _ = db.connection().execute(
                "DELETE FROM thumbnail_cache WHERE file_id = ?1",
                [file_id.as_str()],
            );
            return Ok(None);
        }

        let now = monotonic_unix_nanos();
        db.connection().execute(
            "UPDATE thumbnail_cache SET last_accessed_at = ?1 WHERE file_id = ?2",
            rusqlite::params![now, file_id.as_str()],
        )?;

        Ok(Some(ThumbnailCacheEntry {
            file_id: file_id.clone(),
            blob_path,
            mime_type,
            size_bytes: size_bytes.max(0) as u64,
            last_accessed_at: now,
        }))
    }

    /// Writes a thumbnail atomically (`0600` `.part` -> `fsync` -> `rename`), records metadata in
    /// SQLite `thumbnail_cache`, and evicts least-recently-used entries until both `max_bytes` and
    /// `max_entries` ceilings are respected.
    pub fn put(
        &self,
        db: &AccountStateDb,
        file_id: &FileId,
        mime_type: &str,
        bytes: &[u8],
    ) -> Result<ThumbnailCacheEntry, StorageError> {
        ensure_secure_dir(&self.dir)?;

        let ext = match mime_type {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/webp" => "webp",
            _ => "bin",
        };
        let final_path = self.dir.join(format!("{}.{ext}", file_id.as_str()));
        let part_path = self.dir.join(format!(".{}.{ext}.part", file_id.as_str()));

        let write_res: Result<(), std::io::Error> = (|| {
            let mut f = File::create(&part_path)?;
            f.set_permissions(fs::Permissions::from_mode(SECURE_FILE_MODE))?;
            f.write_all(bytes)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&part_path, &final_path)?;
            if let Ok(dir_handle) = File::open(&self.dir) {
                let _ = dir_handle.sync_all();
            }
            Ok(())
        })();

        if let Err(source) = write_res {
            let _ = fs::remove_file(&part_path);
            return Err(StorageError::Io {
                path: final_path,
                source,
            });
        }

        let now = monotonic_unix_nanos();
        let size_bytes = bytes.len() as u64;
        db.connection().execute(
            r"
            INSERT INTO thumbnail_cache (file_id, blob_path, mime_type, size_bytes, last_accessed_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(file_id) DO UPDATE SET
                blob_path        = excluded.blob_path,
                mime_type        = excluded.mime_type,
                size_bytes       = excluded.size_bytes,
                last_accessed_at = excluded.last_accessed_at
            ",
            rusqlite::params![
                file_id.as_str(),
                final_path.to_string_lossy().as_ref(),
                mime_type,
                i64::try_from(size_bytes).unwrap_or(i64::MAX),
                now,
            ],
        )?;

        self.evict_lru_if_needed(db, file_id)?;

        Ok(ThumbnailCacheEntry {
            file_id: file_id.clone(),
            blob_path: final_path,
            mime_type: mime_type.to_owned(),
            size_bytes,
            last_accessed_at: now,
        })
    }

    /// Returns `(entry_count, total_bytes)` currently tracked in `thumbnail_cache`.
    pub fn stats(&self, db: &AccountStateDb) -> Result<(usize, u64), StorageError> {
        let (count, total): (i64, i64) = db.connection().query_row(
            "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM thumbnail_cache",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((count.max(0) as usize, total.max(0) as u64))
    }

    fn evict_lru_if_needed(
        &self,
        db: &AccountStateDb,
        keep_file_id: &FileId,
    ) -> Result<(), StorageError> {
        let (mut count, mut total_bytes) = self.stats(db)?;
        if count <= self.max_entries && total_bytes <= self.max_bytes {
            return Ok(());
        }

        let mut stmt = db.connection().prepare(
            "SELECT file_id, blob_path, size_bytes FROM thumbnail_cache ORDER BY last_accessed_at ASC, file_id ASC",
        )?;
        let rows: Vec<(String, String, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        for (fid, blob_path, sz) in rows {
            if count <= self.max_entries && total_bytes <= self.max_bytes {
                break;
            }
            if fid == keep_file_id.as_str() {
                continue;
            }
            let _ = fs::remove_file(&blob_path);
            let _ = db
                .connection()
                .execute("DELETE FROM thumbnail_cache WHERE file_id = ?1", [&fid]);
            count = count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(sz.max(0) as u64);
        }
        Ok(())
    }
}

fn monotonic_unix_nanos() -> i64 {
    static LAST: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX));
    let mut prev = LAST.load(std::sync::atomic::Ordering::Relaxed);
    loop {
        let next = now.max(prev.saturating_add(1));
        match LAST.compare_exchange_weak(
            prev,
            next,
            std::sync::atomic::Ordering::SeqCst,
            std::sync::atomic::Ordering::Relaxed,
        ) {
            Ok(_) => return next,
            Err(observed) => prev = observed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn thumbnail_lru_cache_enforces_byte_and_entry_caps_in_lru_order() {
        let tmp = TempDir::new().expect("tempdir");
        let db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
        let cache = ThumbnailLruCache::new(&tmp.path().join("cache"), 2048, 2);

        let f1 = FileId::new("thumb_1").unwrap();
        let f2 = FileId::new("thumb_2").unwrap();
        let f3 = FileId::new("thumb_3").unwrap();

        let e1 = cache
            .put(&db, &f1, "image/png", &vec![1_u8; 900])
            .expect("put f1");
        let e2 = cache
            .put(&db, &f2, "image/png", &vec![2_u8; 900])
            .expect("put f2");

        // Touch f1 so f2 becomes least-recently-used
        assert!(cache.get(&db, &f1).expect("get f1").is_some());

        // Inserting f3 exceeds both entry cap (2) and byte cap (2048) -> must evict f2, keep f1 & f3
        let e3 = cache
            .put(&db, &f3, "image/png", &vec![3_u8; 900])
            .expect("put f3");

        assert!(e1.blob_path.is_file(), "MRU f1 must remain cached");
        assert!(!e2.blob_path.exists(), "LRU f2 must be evicted from disk");
        assert!(e3.blob_path.is_file(), "newly inserted f3 must exist");
        assert!(cache.get(&db, &f2).expect("get f2").is_none());

        let (count, bytes) = cache.stats(&db).expect("stats");
        assert_eq!(count, 2);
        assert!(bytes <= 2048);

        let mode = fs::metadata(&e3.blob_path)
            .expect("meta")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }
}
