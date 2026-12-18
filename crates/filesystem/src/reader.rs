use crate::FilesystemError;
use crate::bridge::FuseAsyncBridge;
use crate::stubs::{build_workspace_stub_bytes, is_workspace_stub_mime};
use clonedrive_storage::{
    AccountStateDb, ActiveHandleGuard, ActiveHandleRegistry, CacheEntryRecord, CacheEvictionPolicy,
    DEFAULT_SPARSE_BLOCK_SIZE, RemoteNodeRecord, SparseHydrationMap, StatvfsDiskSpaceProvider,
    allocate_sparse_blob, allocated_disk_bytes, blob_path_for_file, enforce_cache_bounds,
    read_sparse_range, write_sparse_range,
};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

/// Initial on-demand HTTP `Range` fetch window (`1 MiB`, `T7.2` / `VFS-03`).
pub const INITIAL_PREFETCH_BYTES: u64 = 1024 * 1024;

/// Maximum adaptive sequential HTTP `Range` fetch window (`32 MiB`, `T7.2` / `VFS-03`).
pub const MAX_PREFETCH_BYTES: u64 = 32 * 1024 * 1024;

/// Metadata about a detached inode (`unlink`-while-open or replaced by `rename`-over-open)
/// waiting for its last open handle to close (`VFS-08`).
#[derive(Debug, Clone)]
pub struct PendingUnlink {
    pub ino: u64,
    pub file_id: String,
    pub blob_path: PathBuf,
    pub node: RemoteNodeRecord,
    /// `true` for genuine `unlink`-while-open (trash cloud item on final close); `false` for
    /// old reader snapshots superseded by editor safe-save `rename`-over-open (keep cloud item!).
    pub trash_on_release: bool,
}

/// Summary returned by [`SparseRangeReader::release_handle`].
#[derive(Debug)]
pub struct ReleasedHandleInfo {
    pub ino: u64,
    pub file_id: String,
    pub dirty_written: bool,
    pub remaining_handles_for_ino: usize,
    pub pending_unlink: Option<PendingUnlink>,
}

#[derive(Debug)]
struct OpenHandle {
    ino: u64,
    file_id: String,
    writable: bool,
    dirty_written: bool,
    next_expected_offset: u64,
    prefetch_window: u64,
    /// Optional pinned OS file handle retained across `unlink`-while-open and editor safe-save
    /// `rename`-over-open (`VFS-08`) so active descriptors never break mid-read/write.
    pinned_file: Option<Arc<File>>,
    _active_guard: ActiveHandleGuard,
}

/// On-demand HTTP `Range` sparse streaming reader and Phase 07b staged local I/O manager
/// (`VFS-03`, `VFS-04`, `VFS-08`, `B-07`, `T7.2`, `T7.3`).
#[derive(Debug)]
pub struct SparseRangeReader {
    state_db: Arc<Mutex<AccountStateDb>>,
    blobs_dir: PathBuf,
    active_handles: ActiveHandleRegistry,
    eviction_policy: CacheEvictionPolicy,
    bridge: FuseAsyncBridge,
    open_handles: Mutex<HashMap<u64, OpenHandle>>,
    unlinked_inodes: Mutex<HashMap<u64, PendingUnlink>>,
    next_fh: AtomicU64,
    /// Per-`file_id` I/O lock serializing sparse writes & bitmap updates for the same file without
    /// blocking concurrent streaming of unrelated files.
    file_io_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl SparseRangeReader {
    /// Creates a new sparse range reader / staged blob manager bound to an isolated account cache.
    pub fn new(
        state_db: Arc<Mutex<AccountStateDb>>,
        blobs_dir: PathBuf,
        active_handles: ActiveHandleRegistry,
        eviction_policy: CacheEvictionPolicy,
        bridge: FuseAsyncBridge,
    ) -> Self {
        Self {
            state_db,
            blobs_dir,
            active_handles,
            eviction_policy,
            bridge,
            open_handles: Mutex::new(HashMap::new()),
            unlinked_inodes: Mutex::new(HashMap::new()),
            next_fh: AtomicU64::new(1),
            file_io_locks: Mutex::new(HashMap::new()),
        }
    }

    /// Returns the isolated per-account `0700` blobs directory.
    pub fn blobs_dir(&self) -> &Path {
        &self.blobs_dir
    }

    /// Returns a reference to the shared [`ActiveHandleRegistry`].
    pub const fn active_handles(&self) -> &ActiveHandleRegistry {
        &self.active_handles
    }

    /// Registers a new open FUSE file handle (`ro` or `rw`) and acquires an [`ActiveHandleGuard`]
    /// preventing LRU eviction while the file remains open.
    pub fn open_handle(
        &self,
        ino: u64,
        file_id: &str,
        writable: bool,
        pinned_file: Option<Arc<File>>,
    ) -> Result<u64, FilesystemError> {
        let fh = self.next_fh.fetch_add(1, Ordering::Relaxed);
        let guard = self.active_handles.acquire(file_id);
        let mut map = self
            .open_handles
            .lock()
            .map_err(|_| FilesystemError::Other("open_handles lock poisoned".into()))?;
        map.insert(
            fh,
            OpenHandle {
                ino,
                file_id: file_id.to_owned(),
                writable,
                dirty_written: false,
                next_expected_offset: 0,
                prefetch_window: INITIAL_PREFETCH_BYTES,
                pinned_file,
                _active_guard: guard,
            },
        );
        Ok(fh)
    }

    /// Pins the currently existing backing blob file onto every open handle for `ino` BEFORE an
    /// atomic `rename`-over-open or `unlink`-while-open replaces/detaches the path (`VFS-08`).
    pub fn pin_open_handles_for_ino(&self, ino: u64, blob_path: &Path) {
        let Ok(mut map) = self.open_handles.lock() else {
            return;
        };
        for h in map.values_mut() {
            if h.ino == ino && h.pinned_file.is_none() {
                let opened = if h.writable {
                    OpenOptions::new().read(true).write(true).open(blob_path)
                } else {
                    File::open(blob_path)
                };
                if let Ok(f) = opened {
                    h.pinned_file = Some(Arc::new(f));
                }
            }
        }
    }

    /// Returns `true` if `ino` has at least one currently open FUSE file handle.
    pub fn has_open_handles(&self, ino: u64) -> bool {
        self.open_handles
            .lock()
            .is_ok_and(|m| m.values().any(|h| h.ino == ino))
    }

    /// Records an inode as `unlink`ed-while-open (`VFS-08`): its open handles continue operating
    /// on the pinned backing file until the final `release()` returns the [`PendingUnlink`].
    pub fn mark_unlinked_while_open(&self, pending: PendingUnlink) {
        self.pin_open_handles_for_ino(pending.ino, &pending.blob_path);
        if let Ok(mut map) = self.unlinked_inodes.lock() {
            map.insert(pending.ino, pending);
        }
    }

    /// Looks up an unlinked-while-open inode so `getattr`/`read`/`write` keep succeeding until close.
    pub fn get_unlinked_inode(&self, ino: u64) -> Option<PendingUnlink> {
        self.unlinked_inodes
            .lock()
            .ok()
            .and_then(|m| m.get(&ino).cloned())
    }

    /// Updates the tracked size of an unlinked-while-open inode after `write`/`truncate`.
    pub fn update_unlinked_size(&self, ino: u64, new_size: u64) {
        if let Ok(mut map) = self.unlinked_inodes.lock()
            && let Some(p) = map.get_mut(&ino)
        {
            p.node.size_bytes = new_size;
        }
    }

    /// Marks `fh` as having performed staged local writes.
    pub fn mark_handle_dirty(&self, fh: u64) {
        if let Ok(mut map) = self.open_handles.lock()
            && let Some(h) = map.get_mut(&fh)
        {
            h.dirty_written = true;
        }
    }

    /// Releases a previously opened FUSE file handle, dropping its [`ActiveHandleGuard`] and
    /// returning any deferred [`PendingUnlink`] once the last handle for `ino` closes (`VFS-08`).
    pub fn release_handle(&self, fh: u64) -> Option<ReleasedHandleInfo> {
        let removed = {
            let mut map = self.open_handles.lock().ok()?;
            let handle = map.remove(&fh)?;
            let remaining = map.values().filter(|h| h.ino == handle.ino).count();
            (handle, remaining)
        };
        let (handle, remaining) = removed;
        let pending_unlink = if remaining == 0 {
            self.unlinked_inodes
                .lock()
                .ok()
                .and_then(|mut u| u.remove(&handle.ino))
        } else {
            None
        };
        Some(ReleasedHandleInfo {
            ino: handle.ino,
            file_id: handle.file_id,
            dirty_written: handle.dirty_written,
            remaining_handles_for_ino: remaining,
            pending_unlink,
        })
    }

    /// Materializes a remote binary file completely into its local cache blob before RW mutation
    /// so partial writes or truncations never lose unhydrated remote bytes (`VFS-04`, `T7.3`).
    pub fn materialize_full_blob(
        &self,
        node: &RemoteNodeRecord,
    ) -> Result<PathBuf, FilesystemError> {
        let file_id = node.file_id.as_str();
        let blob_path = blob_path_for_file(&self.blobs_dir, file_id);
        let file_lock = self.lock_for_file(file_id)?;
        let _io_guard = file_lock
            .lock()
            .map_err(|_| FilesystemError::Other("file I/O lock poisoned".into()))?;

        let (mut entry, mut bitmap) = self.load_or_init_sparse_entry(node, &blob_path)?;
        if node.size_bytes > 0 {
            let missing = bitmap.missing_ranges(0, node.size_bytes);
            if !missing.is_empty() {
                let blob_file = if blob_path.exists() {
                    OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&blob_path)
                        .map_err(|source| FilesystemError::Io {
                            path: blob_path.clone(),
                            source,
                        })?
                } else {
                    allocate_sparse_blob(&blob_path, node.size_bytes)?
                };
                for (start, end_excl) in missing {
                    let mut cursor = start;
                    while cursor < end_excl {
                        let chunk_len = (end_excl - cursor).min(MAX_PREFETCH_BYTES);
                        let end_incl = cursor.saturating_add(chunk_len).saturating_sub(1);
                        let bytes = self.bridge.fetch_range(file_id, cursor, end_incl)?;
                        if bytes.is_empty() {
                            break;
                        }
                        let written = bytes.len() as u64;
                        write_sparse_range(&blob_file, &blob_path, cursor, &bytes)?;
                        bitmap.mark_range_hydrated(cursor, written);
                        cursor = cursor.saturating_add(written);
                        if written < chunk_len {
                            break;
                        }
                    }
                }
            }
        }

        let phys = allocated_disk_bytes(&blob_path).unwrap_or(node.size_bytes);
        entry.size_bytes = phys.max(node.size_bytes);
        entry.hydrated_bitmap = bitmap.to_bytes();
        entry.last_accessed_at = unix_now_secs();
        let mut db = self
            .state_db
            .lock()
            .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
        db.upsert_cache_entry(&entry)?;
        Ok(blob_path)
    }

    /// Writes `data` at `offset` directly to the local staged blob (`dirty = 1`) at native disk
    /// speed with zero blocking cloud calls (`VFS-04`, `T7.3`).
    pub fn write_staged(
        &self,
        fh: u64,
        ino: u64,
        node: &RemoteNodeRecord,
        offset: u64,
        data: &[u8],
    ) -> Result<u64, FilesystemError> {
        let pinned = self
            .open_handles
            .lock()
            .ok()
            .and_then(|m| m.get(&fh).and_then(|h| h.pinned_file.clone()));

        if let Some(pinned_file) = pinned {
            pinned_file
                .write_all_at(data, offset)
                .map_err(|source| FilesystemError::Io {
                    path: self.blobs_dir.clone(),
                    source,
                })?;
            let new_len = pinned_file.metadata().map_or_else(
                |_| {
                    node.size_bytes
                        .max(offset.saturating_add(data.len() as u64))
                },
                |m| m.len(),
            );
            self.update_unlinked_size(ino, new_len);
            self.mark_handle_dirty(fh);
            return Ok(new_len);
        }

        let file_id = node.file_id.as_str();
        let blob_path = blob_path_for_file(&self.blobs_dir, file_id);
        let file_lock = self.lock_for_file(file_id)?;
        let _io_guard = file_lock
            .lock()
            .map_err(|_| FilesystemError::Other("file I/O lock poisoned".into()))?;

        let blob_file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(&blob_path)
            .map_err(|source| FilesystemError::Io {
                path: blob_path.clone(),
                source,
            })?;

        write_sparse_range(&blob_file, &blob_path, offset, data)?;
        let new_size = blob_file.metadata().map_or_else(
            |_| {
                node.size_bytes
                    .max(offset.saturating_add(data.len() as u64))
            },
            |m| m.len(),
        );
        let bitmap = SparseHydrationMap::fully_hydrated(new_size, DEFAULT_SPARSE_BLOCK_SIZE);
        let phys = allocated_disk_bytes(&blob_path).unwrap_or(new_size);

        {
            let mut db = self
                .state_db
                .lock()
                .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
            let existing = db.get_cache_entry(file_id)?;
            let base_rev = existing
                .as_ref()
                .and_then(|e| e.dirty_base_rev.clone())
                .or_else(|| node.head_revision_id.clone());
            db.upsert_cache_entry(&CacheEntryRecord {
                file_id: file_id.to_owned(),
                blob_path: blob_path.to_string_lossy().into_owned(),
                size_bytes: phys.max(new_size),
                hydrated_bitmap: bitmap.to_bytes(),
                pinned: existing.as_ref().is_some_and(|e| e.pinned),
                dirty: true,
                evicting: false,
                dirty_base_rev: base_rev,
                last_accessed_at: unix_now_secs(),
                verified_sha256: None,
            })?;
            let mut updated_node = node.clone();
            updated_node.size_bytes = new_size;
            updated_node.updated_at = unix_now_secs();
            db.upsert_remote_node(&updated_node)?;
        }

        self.mark_handle_dirty(fh);
        Ok(new_size)
    }

    /// Truncates or extends a staged local blob to `new_size` (`setattr(size)` / `O_TRUNC`).
    pub fn truncate_staged(
        &self,
        ino: u64,
        node: &RemoteNodeRecord,
        new_size: u64,
    ) -> Result<(), FilesystemError> {
        if new_size > 0 {
            let _ = self.materialize_full_blob(node)?;
        }
        let file_id = node.file_id.as_str();
        let blob_path = blob_path_for_file(&self.blobs_dir, file_id);
        let file_lock = self.lock_for_file(file_id)?;
        let _io_guard = file_lock
            .lock()
            .map_err(|_| FilesystemError::Other("file I/O lock poisoned".into()))?;

        let blob_file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(&blob_path)
            .map_err(|source| FilesystemError::Io {
                path: blob_path.clone(),
                source,
            })?;
        blob_file
            .set_len(new_size)
            .map_err(|source| FilesystemError::Io {
                path: blob_path.clone(),
                source,
            })?;
        let bitmap = SparseHydrationMap::fully_hydrated(new_size, DEFAULT_SPARSE_BLOCK_SIZE);
        let phys = allocated_disk_bytes(&blob_path).unwrap_or(new_size);

        let mut db = self
            .state_db
            .lock()
            .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
        let existing = db.get_cache_entry(file_id)?;
        let base_rev = existing
            .as_ref()
            .and_then(|e| e.dirty_base_rev.clone())
            .or_else(|| node.head_revision_id.clone());
        db.upsert_cache_entry(&CacheEntryRecord {
            file_id: file_id.to_owned(),
            blob_path: blob_path.to_string_lossy().into_owned(),
            size_bytes: phys.max(new_size),
            hydrated_bitmap: bitmap.to_bytes(),
            pinned: existing.as_ref().is_some_and(|e| e.pinned),
            dirty: true,
            evicting: false,
            dirty_base_rev: base_rev,
            last_accessed_at: unix_now_secs(),
            verified_sha256: None,
        })?;
        let mut updated_node = node.clone();
        updated_node.size_bytes = new_size;
        updated_node.updated_at = unix_now_secs();
        db.upsert_remote_node(&updated_node)?;
        self.update_unlinked_size(ino, new_size);
        Ok(())
    }

    /// Calls `sync_data()` on a staged blob (`fsync`).
    pub fn fsync_staged(&self, file_id: &str) -> Result<(), FilesystemError> {
        let blob_path = blob_path_for_file(&self.blobs_dir, file_id);
        if blob_path.exists() {
            let f = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&blob_path)
                .map_err(|source| FilesystemError::Io {
                    path: blob_path.clone(),
                    source,
                })?;
            f.sync_data().map_err(|source| FilesystemError::Io {
                path: blob_path,
                source,
            })?;
        }
        Ok(())
    }

    /// Reads `[offset .. offset + size)` for `node`, serving from pinned OS handle if unlinked or
    /// replaced mid-read (`VFS-08`), or hydrating missing sparse byte ranges on demand (`VFS-03`).
    pub fn read_node(
        &self,
        fh: u64,
        node: &RemoteNodeRecord,
        offset: u64,
        size: u32,
    ) -> Result<Vec<u8>, FilesystemError> {
        if is_workspace_stub_mime(&node.mime_type) {
            let stub = build_workspace_stub_bytes(
                node.file_id.as_str(),
                &node.name,
                &node.mime_type,
                node.web_view_link.as_deref(),
            )?;
            let start = usize::try_from(offset)
                .unwrap_or(stub.len())
                .min(stub.len());
            let end = start
                .saturating_add(usize::try_from(size).unwrap_or(0))
                .min(stub.len());
            return Ok(stub[start..end].to_vec());
        }

        // If this handle was pinned during `unlink`-while-open or editor safe-save `rename`-over-open,
        // serve directly from the original OS file descriptor (`VFS-08`).
        if let Some(pinned_file) = self
            .open_handles
            .lock()
            .ok()
            .and_then(|m| m.get(&fh).and_then(|h| h.pinned_file.clone()))
        {
            let read_usize = usize::try_from(size).unwrap_or(0);
            let data = read_sparse_range(&pinned_file, &self.blobs_dir, offset, read_usize)?;
            self.advance_handle_offset(fh, offset.saturating_add(data.len() as u64));
            return Ok(data);
        }

        if size == 0 || node.size_bytes == 0 || offset >= node.size_bytes {
            return Ok(Vec::new());
        }

        let file_id = node.file_id.as_str();
        let read_len = u64::from(size).min(node.size_bytes.saturating_sub(offset));
        let file_lock = self.lock_for_file(file_id)?;
        let _io_guard = file_lock
            .lock()
            .map_err(|_| FilesystemError::Other("file I/O lock poisoned".into()))?;

        let planned_prefetch = self.plan_prefetch_window(fh, offset);
        let blob_path = blob_path_for_file(&self.blobs_dir, file_id);
        let (mut entry, mut bitmap) = self.load_or_init_sparse_entry(node, &blob_path)?;

        let direct_missing = bitmap.missing_ranges(offset, read_len);
        if direct_missing.is_empty() {
            if let Ok(mut db) = self.state_db.lock() {
                let _ = db.touch_cache_entry_accessed(file_id);
            }
        } else {
            self.hydrate_missing_ranges(
                fh,
                node,
                &blob_path,
                &mut entry,
                &mut bitmap,
                offset,
                read_len,
                planned_prefetch,
            )?;
        }

        let read_usize = usize::try_from(read_len).unwrap_or(usize::MAX);
        let read_file = File::open(&blob_path).map_err(|source| FilesystemError::Io {
            path: blob_path.clone(),
            source,
        })?;
        let data = read_sparse_range(&read_file, &blob_path, offset, read_usize)?;
        self.advance_handle_offset(fh, offset.saturating_add(data.len() as u64));
        Ok(data)
    }

    #[allow(clippy::too_many_arguments)]
    fn hydrate_missing_ranges(
        &self,
        fh: u64,
        node: &RemoteNodeRecord,
        blob_path: &Path,
        entry: &mut CacheEntryRecord,
        bitmap: &mut SparseHydrationMap,
        offset: u64,
        read_len: u64,
        planned_prefetch: u64,
    ) -> Result<(), FilesystemError> {
        let file_id = node.file_id.as_str();
        let fetch_window = read_len.max(planned_prefetch);
        let target_ranges = bitmap.missing_ranges(offset, fetch_window);

        for (range_start, range_end_excl) in target_ranges {
            if range_end_excl <= range_start {
                continue;
            }
            let mut cursor = range_start;
            while cursor < range_end_excl {
                let chunk_len = (range_end_excl - cursor).min(MAX_PREFETCH_BYTES);
                let end_inclusive = cursor.saturating_add(chunk_len).saturating_sub(1);

                {
                    let mut db = self
                        .state_db
                        .lock()
                        .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
                    let _ = enforce_cache_bounds(
                        &mut db,
                        &self.blobs_dir,
                        self.eviction_policy,
                        &self.active_handles,
                        &StatvfsDiskSpaceProvider,
                        chunk_len,
                    )?;
                }

                let blob_file = if blob_path.exists() {
                    OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(blob_path)
                        .map_err(|source| FilesystemError::Io {
                            path: blob_path.to_path_buf(),
                            source,
                        })?
                } else {
                    allocate_sparse_blob(blob_path, node.size_bytes)?
                };

                let bytes = self.bridge.fetch_range(file_id, cursor, end_inclusive)?;
                if bytes.is_empty() {
                    break;
                }
                let written = bytes.len() as u64;
                write_sparse_range(&blob_file, blob_path, cursor, &bytes)?;
                bitmap.mark_range_hydrated(cursor, written);
                cursor = cursor.saturating_add(written);
                if written < chunk_len {
                    break;
                }
            }
        }

        let physical_bytes =
            allocated_disk_bytes(blob_path).unwrap_or_else(|_| bitmap.hydrated_bytes_estimate());
        entry.size_bytes = physical_bytes.max(1).min(node.size_bytes);
        entry.hydrated_bitmap = bitmap.to_bytes();
        entry.last_accessed_at = unix_now_secs();
        {
            let mut db = self
                .state_db
                .lock()
                .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
            db.upsert_cache_entry(entry)?;
        }

        self.record_cloud_fetch(fh, offset, planned_prefetch);
        Ok(())
    }

    fn load_or_init_sparse_entry(
        &self,
        node: &RemoteNodeRecord,
        blob_path: &Path,
    ) -> Result<(CacheEntryRecord, SparseHydrationMap), FilesystemError> {
        let file_id = node.file_id.as_str();
        let existing = {
            let db = self
                .state_db
                .lock()
                .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
            db.get_cache_entry(file_id)?
        };

        if let Some(ref entry) = existing
            && blob_path.exists()
        {
            let bitmap = SparseHydrationMap::from_bytes(&entry.hydrated_bitmap, node.size_bytes);
            let rev_matches = match (&entry.dirty_base_rev, &node.head_revision_id) {
                (Some(cached_rev), Some(remote_rev)) => cached_rev == remote_rev,
                _ => true,
            };
            if bitmap.total_size() == node.size_bytes && (entry.dirty || rev_matches) {
                return Ok((entry.clone(), bitmap));
            }
        }

        allocate_sparse_blob(blob_path, node.size_bytes)?;
        let bitmap = SparseHydrationMap::new(node.size_bytes, DEFAULT_SPARSE_BLOCK_SIZE);
        let entry = CacheEntryRecord {
            file_id: file_id.to_owned(),
            blob_path: blob_path.to_string_lossy().into_owned(),
            size_bytes: 0,
            hydrated_bitmap: bitmap.to_bytes(),
            pinned: existing.as_ref().is_some_and(|e| e.pinned),
            dirty: false,
            evicting: false,
            dirty_base_rev: node.head_revision_id.clone(),
            last_accessed_at: unix_now_secs(),
            verified_sha256: None,
        };
        let mut db = self
            .state_db
            .lock()
            .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
        db.upsert_cache_entry(&entry)?;
        Ok((entry, bitmap))
    }

    fn plan_prefetch_window(&self, fh: u64, offset: u64) -> u64 {
        let Ok(mut map) = self.open_handles.lock() else {
            return INITIAL_PREFETCH_BYTES;
        };
        let Some(handle) = map.get_mut(&fh) else {
            return INITIAL_PREFETCH_BYTES;
        };
        if offset == handle.next_expected_offset {
            handle.prefetch_window
        } else {
            handle.prefetch_window = INITIAL_PREFETCH_BYTES;
            INITIAL_PREFETCH_BYTES
        }
    }

    fn record_cloud_fetch(&self, fh: u64, offset: u64, used_window: u64) {
        if let Ok(mut map) = self.open_handles.lock()
            && let Some(handle) = map.get_mut(&fh)
        {
            if offset == handle.next_expected_offset {
                handle.prefetch_window = used_window.saturating_mul(2).min(MAX_PREFETCH_BYTES);
            } else {
                handle.prefetch_window = INITIAL_PREFETCH_BYTES
                    .saturating_mul(2)
                    .min(MAX_PREFETCH_BYTES);
            }
        }
    }

    fn advance_handle_offset(&self, fh: u64, new_offset: u64) {
        if let Ok(mut map) = self.open_handles.lock()
            && let Some(handle) = map.get_mut(&fh)
        {
            handle.next_expected_offset = new_offset;
        }
    }

    fn lock_for_file(&self, file_id: &str) -> Result<Arc<Mutex<()>>, FilesystemError> {
        let mut locks = self
            .file_io_locks
            .lock()
            .map_err(|_| FilesystemError::Other("file_io_locks poisoned".into()))?;
        Ok(Arc::clone(
            locks
                .entry(file_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        ))
    }
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
