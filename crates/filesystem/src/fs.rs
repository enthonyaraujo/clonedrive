use crate::reader::{PendingUnlink, SparseRangeReader};
use crate::stubs::{
    apply_workspace_stub_extension, build_workspace_stub_bytes, is_workspace_stub_mime,
};
use crate::writer::{
    FuseMassDeletionGuard, FuseWriteBackCoordinator, is_provisional_file_id,
    new_provisional_file_id,
};
use crate::{FilesystemError, FuseAsyncBridge, FuseMountMode};
use clonedrive_core::{DriveId, FileId, disambiguate_filename, sanitize_remote_filename};
pub use clonedrive_drive_api::GOOGLE_FOLDER_MIME;
use clonedrive_storage::{
    AccountStateDb, ActiveHandleRegistry, CacheEntryRecord, CacheEvictionPolicy,
    DEFAULT_SPARSE_BLOCK_SIZE, FUSE_MY_DRIVE_INO, FUSE_ROOT_INO, FUSE_SHARED_DRIVES_INO,
    FUSE_SHARED_WITH_ME_INO, RemoteNodeRecord, SharedDriveRecord, SparseHydrationMap,
    allocated_disk_bytes, blob_path_for_file, fsync_parent_dir,
};
use clonedrive_sync_engine::MassDeletionPolicy;
use fuser::{
    BsdFileFlags, Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags, Generation,
    INodeNo, LockOwner, OpenFlags, Owner, RenameFlags, ReplyAttr, ReplyCreate, ReplyData,
    ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyOpen, ReplyStatfs, ReplyWrite, Request, TimeOrNow,
    WriteFlags,
};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const MY_DRIVE_DIR_NAME: &str = "My Drive";
pub const SHARED_DRIVES_DIR_NAME: &str = "Shared Drives";
pub const SHARED_WITH_ME_DIR_NAME: &str = "Shared with me";
const SHARED_DRIVE_FILE_ID_PREFIX: &str = "__shared_drive__:";
const STATFS_BLOCK_SIZE: u32 = 4096;

/// Resolved directory entry prepared for `lookup` and `readdir`.
#[derive(Debug, Clone)]
struct DirChild {
    ino: u64,
    generation: u64,
    name: String,
    kind: FileType,
    attr: FileAttr,
}

#[derive(Debug, Clone)]
struct CachedDirListing {
    fetched_at: Instant,
    children: Arc<Vec<DirChild>>,
}

/// Native Linux FUSE3 virtual drive implementation (`T7.1` Phase 07a Read-Only metadata engine).
///
/// Serves `lookup`, `getattr`, `readdir`, and `statfs` directly from isolated per-account SQLite
/// (`fuse_inodes` + `remote_nodes` + `shared_drives` + `account_quota`), triggering bounded lazy
/// metadata refreshes over [`FuseAsyncBridge`] on cache miss or TTL expiry without ever
/// downloading file content.
#[derive(Debug)]
pub struct CloneDriveFuseFs {
    state_db: Arc<Mutex<AccountStateDb>>,
    bridge: FuseAsyncBridge,
    reader: SparseRangeReader,
    writer: FuseWriteBackCoordinator,
    mass_delete_guard: FuseMassDeletionGuard,
    mode: FuseMountMode,
    show_shared_with_me: bool,
    metadata_ttl: Duration,
    owner_uid: u32,
    owner_gid: u32,
    mount_time: SystemTime,
    /// Per-directory last refresh timestamp (`ino -> Instant`) so repeated `readdir`/`lookup`
    /// hits stay 100% in SQLite without hammering Drive API.
    refreshed_dirs: Mutex<HashMap<u64, Instant>>,
    /// Short-lived materialized directory listing cache so multi-page kernel `readdir` calls
    /// over 10,000+ item directories (`TS-02`) do not re-query SQLite per 4 KiB buffer.
    dir_cache: Mutex<HashMap<u64, CachedDirListing>>,
}

impl CloneDriveFuseFs {
    /// Creates a new [`CloneDriveFuseFs`] instance bound to one isolated account.
    #[allow(clippy::similar_names, clippy::too_many_arguments)]
    pub fn new(
        state_db: Arc<Mutex<AccountStateDb>>,
        bridge: FuseAsyncBridge,
        writer: FuseWriteBackCoordinator,
        blobs_dir: PathBuf,
        active_handles: ActiveHandleRegistry,
        eviction_policy: CacheEvictionPolicy,
        mass_deletion_policy: MassDeletionPolicy,
        mode: FuseMountMode,
        show_shared_with_me: bool,
        metadata_ttl: Duration,
        owner_uid: u32,
        owner_gid: u32,
    ) -> Self {
        let reader = SparseRangeReader::new(
            Arc::clone(&state_db),
            blobs_dir,
            active_handles,
            eviction_policy,
            bridge.clone(),
        );
        Self {
            state_db,
            bridge,
            reader,
            writer,
            mass_delete_guard: FuseMassDeletionGuard::new(mass_deletion_policy),
            mode,
            show_shared_with_me,
            metadata_ttl,
            owner_uid,
            owner_gid,
            mount_time: SystemTime::now(),
            refreshed_dirs: Mutex::new(HashMap::new()),
            dir_cache: Mutex::new(HashMap::new()),
        }
    }

    fn invalidate_dir_cache(&self, parent_ino: u64) {
        if let Ok(mut cache) = self.dir_cache.lock() {
            cache.remove(&parent_ino);
        }
    }

    fn resolve_writable_parent(
        &self,
        parent_ino: u64,
    ) -> Result<(DriveId, FileId), FilesystemError> {
        match parent_ino {
            FUSE_ROOT_INO | FUSE_SHARED_DRIVES_INO | FUSE_SHARED_WITH_ME_INO => {
                Err(FilesystemError::ReadOnly)
            }
            FUSE_MY_DRIVE_INO => Ok((DriveId::my_drive(), FileId::new("root")?)),
            _ => {
                let db = self
                    .state_db
                    .lock()
                    .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
                let Some(mapping) = db.get_fuse_inode_by_ino(parent_ino)? else {
                    return Err(FilesystemError::NotFound(format!("inode {parent_ino}")));
                };
                if let Some(sd_id) = mapping.file_id.strip_prefix(SHARED_DRIVE_FILE_ID_PREFIX) {
                    return Ok((DriveId::new(sd_id)?, FileId::new(sd_id)?));
                }
                let fid = FileId::new(&mapping.file_id)?;
                let Some(node) = db.get_remote_node(&fid)? else {
                    return Err(FilesystemError::NotFound(mapping.file_id));
                };
                if node.mime_type != GOOGLE_FOLDER_MIME || node.trashed {
                    return Err(FilesystemError::NotFound(mapping.file_id));
                }
                Ok((node.drive_id, node.file_id))
            }
        }
    }

    /// Returns the active mount mode (`ReadOnly` in Phase 07a).
    pub const fn mode(&self) -> FuseMountMode {
        self.mode
    }

    fn dir_perm(&self) -> u16 {
        match self.mode {
            FuseMountMode::ReadOnly => 0o500,
            FuseMountMode::ReadWrite => 0o700,
        }
    }

    fn file_perm(&self) -> u16 {
        match self.mode {
            FuseMountMode::ReadOnly => 0o400,
            FuseMountMode::ReadWrite => 0o600,
        }
    }

    fn synthetic_dir_attr(&self, ino: u64, nlink: u32) -> FileAttr {
        FileAttr {
            ino: INodeNo(ino),
            size: 0,
            blocks: 0,
            atime: self.mount_time,
            mtime: self.mount_time,
            ctime: self.mount_time,
            crtime: self.mount_time,
            kind: FileType::Directory,
            perm: self.dir_perm(),
            nlink,
            uid: self.owner_uid,
            gid: self.owner_gid,
            rdev: 0,
            blksize: STATFS_BLOCK_SIZE,
            flags: 0,
        }
    }

    fn remote_node_attr(&self, ino: u64, node: &RemoteNodeRecord) -> FileAttr {
        let is_dir = node.mime_type == GOOGLE_FOLDER_MIME;
        let is_stub = is_workspace_stub_mime(&node.mime_type);
        let ts = node
            .modified_time
            .as_deref()
            .and_then(parse_rfc3339_secs)
            .map_or(self.mount_time, |s| {
                UNIX_EPOCH + Duration::from_secs(u64::try_from(s.max(0)).unwrap_or(0))
            });
        let size = if is_dir {
            0
        } else if is_stub {
            build_workspace_stub_bytes(
                node.file_id.as_str(),
                &node.name,
                &node.mime_type,
                node.web_view_link.as_deref(),
            )
            .map_or(0, |b| b.len() as u64)
        } else {
            node.size_bytes
        };
        let blocks = size.div_ceil(512);
        let perm = if is_dir {
            self.dir_perm()
        } else if is_stub {
            0o400
        } else {
            self.file_perm()
        };
        FileAttr {
            ino: INodeNo(ino),
            size,
            blocks,
            atime: ts,
            mtime: ts,
            ctime: ts,
            crtime: ts,
            kind: if is_dir {
                FileType::Directory
            } else {
                FileType::RegularFile
            },
            perm,
            nlink: if is_dir { 2 } else { 1 },
            uid: self.owner_uid,
            gid: self.owner_gid,
            rdev: 0,
            blksize: STATFS_BLOCK_SIZE,
            flags: 0,
        }
    }

    fn needs_refresh(&self, dir_ino: u64) -> bool {
        let Ok(guard) = self.refreshed_dirs.lock() else {
            return false;
        };
        guard
            .get(&dir_ino)
            .is_none_or(|ts| ts.elapsed() >= self.metadata_ttl)
    }

    fn mark_refreshed(&self, dir_ino: u64) {
        if let Ok(mut guard) = self.refreshed_dirs.lock() {
            guard.insert(dir_ino, Instant::now());
        }
    }

    fn resolve_attr_by_ino(&self, ino: u64) -> Result<FileAttr, FilesystemError> {
        match ino {
            FUSE_ROOT_INO => {
                let nlink = if self.show_shared_with_me { 5 } else { 4 };
                Ok(self.synthetic_dir_attr(FUSE_ROOT_INO, nlink))
            }
            FUSE_MY_DRIVE_INO => Ok(self.synthetic_dir_attr(FUSE_MY_DRIVE_INO, 2)),
            FUSE_SHARED_DRIVES_INO => Ok(self.synthetic_dir_attr(FUSE_SHARED_DRIVES_INO, 2)),
            FUSE_SHARED_WITH_ME_INO if self.show_shared_with_me => {
                Ok(self.synthetic_dir_attr(FUSE_SHARED_WITH_ME_INO, 2))
            }
            _ => {
                if let Some(unlinked) = self.reader.get_unlinked_inode(ino) {
                    return Ok(self.remote_node_attr(ino, &unlinked.node));
                }
                let db = self
                    .state_db
                    .lock()
                    .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
                let Some(mapping) = db.get_fuse_inode_by_ino(ino)? else {
                    return Err(FilesystemError::NotFound(format!("inode {ino}")));
                };
                if mapping.file_id.starts_with(SHARED_DRIVE_FILE_ID_PREFIX) {
                    return Ok(self.synthetic_dir_attr(ino, 2));
                }
                let fid = FileId::new(&mapping.file_id)
                    .map_err(|e| FilesystemError::NotFound(e.to_string()))?;
                let Some(node) = db.get_remote_node(&fid)? else {
                    return Err(FilesystemError::NotFound(mapping.file_id));
                };
                if node.trashed {
                    return Err(FilesystemError::NotFound(mapping.file_id));
                }
                Ok(self.remote_node_attr(ino, &node))
            }
        }
    }

    fn list_children_for_dir(
        &self,
        parent_ino: u64,
    ) -> Result<Arc<Vec<DirChild>>, FilesystemError> {
        if let Ok(cache) = self.dir_cache.lock()
            && let Some(entry) = cache.get(&parent_ino)
            && entry.fetched_at.elapsed() < self.metadata_ttl
        {
            return Ok(Arc::clone(&entry.children));
        }

        let computed = match parent_ino {
            FUSE_ROOT_INO => {
                let mut entries = vec![
                    DirChild {
                        ino: FUSE_MY_DRIVE_INO,
                        generation: 1,
                        name: MY_DRIVE_DIR_NAME.to_owned(),
                        kind: FileType::Directory,
                        attr: self.synthetic_dir_attr(FUSE_MY_DRIVE_INO, 2),
                    },
                    DirChild {
                        ino: FUSE_SHARED_DRIVES_INO,
                        generation: 1,
                        name: SHARED_DRIVES_DIR_NAME.to_owned(),
                        kind: FileType::Directory,
                        attr: self.synthetic_dir_attr(FUSE_SHARED_DRIVES_INO, 2),
                    },
                ];
                if self.show_shared_with_me {
                    entries.push(DirChild {
                        ino: FUSE_SHARED_WITH_ME_INO,
                        generation: 1,
                        name: SHARED_WITH_ME_DIR_NAME.to_owned(),
                        kind: FileType::Directory,
                        attr: self.synthetic_dir_attr(FUSE_SHARED_WITH_ME_INO, 2),
                    });
                }
                entries
            }
            FUSE_SHARED_DRIVES_INO => self.list_shared_drives_children()?,
            FUSE_SHARED_WITH_ME_INO if self.show_shared_with_me => {
                self.list_shared_with_me_children()?
            }
            FUSE_MY_DRIVE_INO => {
                self.list_cloud_folder_children(FUSE_MY_DRIVE_INO, DriveId::MY_DRIVE, "root")?
            }
            _ => {
                let (drive_id, folder_id) = {
                    let db = self
                        .state_db
                        .lock()
                        .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
                    let Some(mapping) = db.get_fuse_inode_by_ino(parent_ino)? else {
                        return Err(FilesystemError::NotFound(format!("inode {parent_ino}")));
                    };
                    if let Some(sd_id) = mapping.file_id.strip_prefix(SHARED_DRIVE_FILE_ID_PREFIX) {
                        (sd_id.to_owned(), sd_id.to_owned())
                    } else {
                        let fid = FileId::new(&mapping.file_id)
                            .map_err(|e| FilesystemError::NotFound(e.to_string()))?;
                        let Some(node) = db.get_remote_node(&fid)? else {
                            return Err(FilesystemError::NotFound(mapping.file_id));
                        };
                        (node.drive_id.as_str().to_owned(), mapping.file_id)
                    }
                };
                self.list_cloud_folder_children(parent_ino, &drive_id, &folder_id)?
            }
        };

        let arc = Arc::new(computed);
        if let Ok(mut cache) = self.dir_cache.lock() {
            cache.insert(
                parent_ino,
                CachedDirListing {
                    fetched_at: Instant::now(),
                    children: Arc::clone(&arc),
                },
            );
        }
        Ok(arc)
    }

    fn list_shared_drives_children(&self) -> Result<Vec<DirChild>, FilesystemError> {
        let mut drives: Vec<SharedDriveRecord> = {
            let db = self
                .state_db
                .lock()
                .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
            db.list_shared_drives()?
        };

        if drives.is_empty() && self.needs_refresh(FUSE_SHARED_DRIVES_INO) {
            if let Err(err) = self.bridge.refresh_shared_drives() {
                tracing::debug!(error = %err, "lazy Shared Drives refresh failed; serving cached rows");
            } else {
                self.mark_refreshed(FUSE_SHARED_DRIVES_INO);
                let db = self
                    .state_db
                    .lock()
                    .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
                drives = db.list_shared_drives()?;
            }
        } else {
            self.mark_refreshed(FUSE_SHARED_DRIVES_INO);
        }

        let disambiguated = disambiguate_shared_drives(&drives);
        let mut db = self
            .state_db
            .lock()
            .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
        let mut out = Vec::with_capacity(drives.len());
        for drv in drives {
            let entry_name = disambiguated
                .get(drv.drive_id.as_str())
                .cloned()
                .unwrap_or_else(|| sanitize_or_fallback(&drv.name, drv.drive_id.as_str()));
            let key = format!("{SHARED_DRIVE_FILE_ID_PREFIX}{}", drv.drive_id.as_str());
            let inode = db.get_or_assign_fuse_inode(&key, FUSE_SHARED_DRIVES_INO, &entry_name)?;
            out.push(DirChild {
                ino: inode.ino,
                generation: inode.generation,
                name: entry_name,
                kind: FileType::Directory,
                attr: self.synthetic_dir_attr(inode.ino, 2),
            });
        }
        Ok(out)
    }

    fn list_shared_with_me_children(&self) -> Result<Vec<DirChild>, FilesystemError> {
        let mut nodes = {
            let db = self
                .state_db
                .lock()
                .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
            db.list_shared_with_me_nodes()?
        };

        if nodes.is_empty() && self.needs_refresh(FUSE_SHARED_WITH_ME_INO) {
            if let Err(err) = self.bridge.refresh_shared_with_me() {
                tracing::debug!(error = %err, "lazy Shared with me refresh failed; serving cached rows");
            } else {
                self.mark_refreshed(FUSE_SHARED_WITH_ME_INO);
                let db = self
                    .state_db
                    .lock()
                    .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
                nodes = db.list_shared_with_me_nodes()?;
            }
        } else {
            self.mark_refreshed(FUSE_SHARED_WITH_ME_INO);
        }

        self.materialize_dir_children(FUSE_SHARED_WITH_ME_INO, nodes)
    }

    fn list_cloud_folder_children(
        &self,
        parent_ino: u64,
        drive_id: &str,
        folder_id: &str,
    ) -> Result<Vec<DirChild>, FilesystemError> {
        let d_id = if drive_id == DriveId::MY_DRIVE {
            DriveId::my_drive()
        } else {
            DriveId::new(drive_id)?
        };
        let p_id = FileId::new(folder_id)?;

        let mut nodes = {
            let db = self
                .state_db
                .lock()
                .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
            db.list_children(&d_id, Some(&p_id), false)?
        };

        // Lazy refresh on cache miss (empty folder never refreshed yet) or expired TTL.
        if nodes.is_empty() && self.needs_refresh(parent_ino) {
            if let Err(err) = self.bridge.refresh_folder(drive_id, folder_id) {
                tracing::debug!(
                    drive_id,
                    folder_id,
                    error = %err,
                    "lazy folder refresh failed; serving cached SQLite rows"
                );
            } else {
                self.mark_refreshed(parent_ino);
                let db = self
                    .state_db
                    .lock()
                    .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
                nodes = db.list_children(&d_id, Some(&p_id), false)?;
            }
        } else {
            self.mark_refreshed(parent_ino);
        }

        self.materialize_dir_children(parent_ino, nodes)
    }

    fn materialize_dir_children(
        &self,
        parent_ino: u64,
        nodes: Vec<RemoteNodeRecord>,
    ) -> Result<Vec<DirChild>, FilesystemError> {
        let disambiguated = disambiguate_sibling_names(&nodes);
        let active_nodes: Vec<RemoteNodeRecord> =
            nodes.into_iter().filter(|n| !n.trashed).collect();
        let batch_pairs: Vec<(String, String)> = active_nodes
            .iter()
            .map(|node| {
                let fid_str = node.file_id.as_str();
                let entry_name = disambiguated
                    .get(fid_str)
                    .cloned()
                    .unwrap_or_else(|| sanitize_or_fallback(&node.name, fid_str));
                (fid_str.to_owned(), entry_name)
            })
            .collect();

        let inodes_by_fid = {
            let mut db = self
                .state_db
                .lock()
                .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
            db.get_or_assign_fuse_inodes_batch(parent_ino, &batch_pairs)?
        };

        let mut out = Vec::with_capacity(active_nodes.len());
        for (node, (fid_str, entry_name)) in active_nodes.into_iter().zip(batch_pairs) {
            let Some(inode) = inodes_by_fid.get(&fid_str) else {
                continue;
            };
            let attr = self.remote_node_attr(inode.ino, &node);
            out.push(DirChild {
                ino: inode.ino,
                generation: inode.generation,
                name: entry_name,
                kind: attr.kind,
                attr,
            });
        }
        Ok(out)
    }
    fn resolve_remote_node_by_ino(&self, ino: u64) -> Result<RemoteNodeRecord, FilesystemError> {
        if let Some(unlinked) = self.reader.get_unlinked_inode(ino) {
            return Ok(unlinked.node);
        }
        let db = self
            .state_db
            .lock()
            .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
        let Some(mapping) = db.get_fuse_inode_by_ino(ino)? else {
            return Err(FilesystemError::NotFound(format!("inode {ino}")));
        };
        if mapping.file_id.starts_with(SHARED_DRIVE_FILE_ID_PREFIX) {
            return Err(FilesystemError::NotFound(mapping.file_id));
        }
        let fid =
            FileId::new(&mapping.file_id).map_err(|e| FilesystemError::NotFound(e.to_string()))?;
        let Some(node) = db.get_remote_node(&fid)? else {
            return Err(FilesystemError::NotFound(mapping.file_id));
        };
        if node.trashed {
            return Err(FilesystemError::NotFound(mapping.file_id));
        }
        Ok(node)
    }

    fn lookup_child_ino_and_node(
        &self,
        parent_ino: u64,
        name: &str,
    ) -> Result<Option<(u64, RemoteNodeRecord)>, FilesystemError> {
        let children = self.list_children_for_dir(parent_ino)?;
        let Some(child) = children.iter().find(|c| c.name == name) else {
            return Ok(None);
        };
        let node = self.resolve_remote_node_by_ino(child.ino)?;
        Ok(Some((child.ino, node)))
    }

    fn finalize_trash_and_cleanup(
        &self,
        ino: u64,
        file_id: &str,
        blob_path: &std::path::Path,
    ) -> Result<(), FilesystemError> {
        self.writer.cancel_pending(ino);
        if !is_provisional_file_id(file_id) {
            // Strictly Drive Trash (`trashed = true`), NEVER permanent `files.delete` (`AGENTS.md` §3.10).
            let _ = self.bridge.trash_item(file_id)?;
        }
        if let Ok(mut db) = self.state_db.lock() {
            let _ = db.delete_fuse_inode(ino);
            let _ = db.delete_cache_entry(file_id);
            if let Ok(fid) = FileId::new(file_id) {
                let _ = db.delete_remote_node(&fid);
            }
        }
        let _ = fs::remove_file(blob_path);
        Ok(())
    }

    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    fn perform_safe_save_replace(
        &self,
        parent_ino: u64,
        newparent_ino: u64,
        dst_name: &str,
        src_ino: u64,
        src_node: &RemoteNodeRecord,
        dst_ino: u64,
        dst_node: &RemoteNodeRecord,
    ) -> Result<(), FilesystemError> {
        let src_fid = src_node.file_id.as_str();
        let dst_fid = dst_node.file_id.as_str();
        if is_workspace_stub_mime(&dst_node.mime_type) {
            return Err(FilesystemError::ReadOnly);
        }

        // Cancel any pending upload for the temporary source file before absorbing its content.
        self.writer.cancel_pending(src_ino);
        self.writer.cancel_pending(dst_ino);

        let src_blob = if blob_path_for_file(self.reader.blobs_dir(), src_fid).exists() {
            blob_path_for_file(self.reader.blobs_dir(), src_fid)
        } else {
            self.reader.materialize_full_blob(src_node)?
        };
        let dst_blob = blob_path_for_file(self.reader.blobs_dir(), dst_fid);

        // Pin existing open handles on `dst_ino` AND park `dst_ino` as a read-only snapshot
        // (`trash_on_release = false`) so active readers keep reading v1 cleanly without torn
        // reads and NEVER trash `dst_fid` on close (`VFS-08` rename-over-open POSIX guarantee).
        if self.reader.has_open_handles(dst_ino) {
            self.reader.mark_unlinked_while_open(PendingUnlink {
                ino: dst_ino,
                file_id: dst_fid.to_owned(),
                blob_path: dst_blob.clone(),
                node: dst_node.clone(),
                trash_on_release: false,
            });
        }

        // Atomically stage replacement into a fresh same-dir temp file, fsync, then rename onto `dst_blob`.
        let swap_path = self
            .reader
            .blobs_dir()
            .join(format!("safesave_{}.part", Uuid::new_v4().simple()));
        fs::copy(&src_blob, &swap_path).map_err(|source| FilesystemError::Io {
            path: swap_path.clone(),
            source,
        })?;
        if let Ok(f) = fs::File::open(&swap_path) {
            let _ = f.sync_all();
        }
        fs::rename(&swap_path, &dst_blob).map_err(|source| FilesystemError::Io {
            path: dst_blob.clone(),
            source,
        })?;
        let _ = fsync_parent_dir(&dst_blob);

        let new_size = fs::metadata(&dst_blob)
            .map_err(|source| FilesystemError::Io {
                path: dst_blob.clone(),
                source,
            })?
            .len();
        let bitmap = SparseHydrationMap::fully_hydrated(new_size, DEFAULT_SPARSE_BLOCK_SIZE);
        let phys = allocated_disk_bytes(&dst_blob).unwrap_or(new_size);

        {
            let mut db = self
                .state_db
                .lock()
                .map_err(|_| FilesystemError::Other("state DB lock poisoned".into()))?;
            let existing_dst_cache = db.get_cache_entry(dst_fid)?;
            let base_rev = existing_dst_cache
                .as_ref()
                .and_then(|e| e.dirty_base_rev.clone())
                .or_else(|| dst_node.head_revision_id.clone());
            db.upsert_cache_entry(&CacheEntryRecord {
                file_id: dst_fid.to_owned(),
                blob_path: dst_blob.to_string_lossy().into_owned(),
                size_bytes: phys.max(new_size),
                hydrated_bitmap: bitmap.to_bytes(),
                pinned: existing_dst_cache.as_ref().is_some_and(|e| e.pinned),
                dirty: true,
                evicting: false,
                dirty_base_rev: base_rev,
                last_accessed_at: unix_now_secs(),
                verified_sha256: None,
            })?;
            let mut updated_dst = dst_node.clone();
            updated_dst.size_bytes = new_size;
            updated_dst.updated_at = unix_now_secs();
            db.upsert_remote_node(&updated_dst)?;

            // Align `fuse_inodes` with Linux kernel VFS dcache: `rename(src, dst)` moves `src_ino`
            // onto `(newparent_ino, dst_name)` and evicts `dst_ino` from dcache. Rebind `src_ino`
            // to `dst_fid` so subsequent opens hit `dst_fid` with zero stale-inode ENOENT (`VFS-08`)!
            let _ = db.delete_fuse_inode(dst_ino);
            let _ = db.rebind_fuse_inode_file_id(src_ino, dst_fid);
            let _ = db.rename_fuse_inode(src_ino, newparent_ino, dst_name);

            let _ = db.delete_cache_entry(src_fid);
            let _ = db.delete_remote_node(&src_node.file_id);
        }

        if !is_provisional_file_id(src_fid) {
            let _ = self.bridge.trash_item(src_fid);
        }
        let _ = fs::remove_file(&src_blob);

        self.invalidate_dir_cache(parent_ino);
        self.invalidate_dir_cache(newparent_ino);
        self.writer.schedule_upload(src_ino);
        Ok(())
    }
}

impl Filesystem for CloneDriveFuseFs {
    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let Some(name_str) = name.to_str() else {
            reply.error(Errno::ENOENT);
            return;
        };

        // Fast path: check already-mapped inode in SQLite before scanning whole directory
        if parent.0 >= FUSE_MY_DRIVE_INO && !self.needs_refresh(parent.0) {
            let fast = self
                .state_db
                .lock()
                .ok()
                .and_then(|db| db.lookup_fuse_child(parent.0, name_str).ok().flatten());
            if let Some(rec) = fast
                && let Ok(attr) = self.resolve_attr_by_ino(rec.ino)
            {
                reply.entry(&self.metadata_ttl, &attr, Generation(rec.generation));
                return;
            }
        }

        match self.list_children_for_dir(parent.0) {
            Ok(children) => {
                if let Some(child) = children.iter().find(|c| c.name == name_str) {
                    reply.entry(
                        &self.metadata_ttl,
                        &child.attr,
                        Generation(child.generation),
                    );
                } else {
                    reply.error(Errno::ENOENT);
                }
            }
            Err(err) => reply.error(err.to_errno()),
        }
    }

    fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
        match self.resolve_attr_by_ino(ino.0) {
            Ok(attr) => reply.attr(&self.metadata_ttl, &attr),
            Err(err) => reply.error(err.to_errno()),
        }
    }

    fn readdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let children = match self.list_children_for_dir(ino.0) {
            Ok(c) => c,
            Err(err) => {
                reply.error(err.to_errno());
                return;
            }
        };

        // Virtual entries: index 0 = ".", index 1 = "..", index >= 2 = children
        let total = children.len().saturating_add(2);
        let start = usize::try_from(offset).unwrap_or(total);
        for idx in start..total {
            let next_offset = (idx as u64).saturating_add(1);
            let full = match idx {
                0 => reply.add(ino, next_offset, FileType::Directory, "."),
                1 => reply.add(
                    INodeNo(FUSE_ROOT_INO),
                    next_offset,
                    FileType::Directory,
                    "..",
                ),
                n => {
                    let child = &children[n - 2];
                    reply.add(INodeNo(child.ino), next_offset, child.kind, &child.name)
                }
            };
            if full {
                break;
            }
        }
        reply.ok();
    }

    fn statfs(&self, _req: &Request, _ino: INodeNo, reply: ReplyStatfs) {
        let quota_opt = self
            .state_db
            .lock()
            .ok()
            .and_then(|db| db.load_quota().ok().flatten());
        let quota = quota_opt.or_else(|| self.bridge.refresh_quota().ok());

        let bsize = u64::from(STATFS_BLOCK_SIZE);
        let (total_bytes, used_bytes) = if let Some(q) = quota {
            let limit = q
                .limit_bytes
                .unwrap_or_else(|| q.usage_bytes.saturating_add(1024 * 1024 * 1024 * 100));
            (limit, q.usage_bytes)
        } else {
            (15_u64 * 1024 * 1024 * 1024, 0)
        };
        let free_bytes = total_bytes.saturating_sub(used_bytes);
        let blocks = total_bytes / bsize;
        let bfree = free_bytes / bsize;

        reply.statfs(
            blocks,
            bfree,
            bfree,
            1_000_000,
            900_000,
            STATFS_BLOCK_SIZE,
            255,
            STATFS_BLOCK_SIZE,
        );
    }

    fn destroy(&self) {
        self.writer.flush_all_blocking();
    }

    fn open(
        &self,
        _req: &Request,
        ino: INodeNo,
        flags: OpenFlags,
        _kill_suid_gid: bool,
        reply: ReplyOpen,
    ) {
        let accmode = flags.0 & libc::O_ACCMODE;
        let writable = accmode != libc::O_RDONLY;
        if self.mode == FuseMountMode::ReadOnly && writable {
            reply.error(Errno::EROFS);
            return;
        }
        match self.resolve_remote_node_by_ino(ino.0) {
            Ok(node) if node.mime_type == GOOGLE_FOLDER_MIME => {
                reply.error(Errno::EISDIR);
            }
            Ok(node) => {
                if is_workspace_stub_mime(&node.mime_type) && writable {
                    reply.error(Errno::EROFS);
                    return;
                }
                if writable {
                    if (flags.0 & libc::O_TRUNC) != 0 {
                        if let Err(err) = self.reader.truncate_staged(ino.0, &node, 0) {
                            reply.error(err.to_errno());
                            return;
                        }
                    } else if node.size_bytes > 0
                        && let Err(err) = self.reader.materialize_full_blob(&node)
                    {
                        reply.error(err.to_errno());
                        return;
                    }
                }
                match self
                    .reader
                    .open_handle(ino.0, node.file_id.as_str(), writable, None)
                {
                    Ok(fh) => reply.opened(FileHandle(fh), FopenFlags::empty()),
                    Err(err) => reply.error(err.to_errno()),
                }
            }
            Err(err) => reply.error(err.to_errno()),
        }
    }

    fn flush(
        &self,
        _req: &Request,
        _ino: INodeNo,
        _fh: FileHandle,
        _lock_owner: LockOwner,
        reply: ReplyEmpty,
    ) {
        reply.ok();
    }

    fn fsync(
        &self,
        _req: &Request,
        ino: INodeNo,
        _fh: FileHandle,
        _datasync: bool,
        reply: ReplyEmpty,
    ) {
        if self.mode == FuseMountMode::ReadOnly {
            reply.ok();
            return;
        }
        match self.resolve_remote_node_by_ino(ino.0) {
            Ok(node) => {
                if let Err(err) = self.reader.fsync_staged(node.file_id.as_str()) {
                    reply.error(err.to_errno());
                    return;
                }
                if self.reader.get_unlinked_inode(ino.0).is_none() {
                    self.writer.schedule_upload(ino.0);
                }
                reply.ok();
            }
            Err(err) => reply.error(err.to_errno()),
        }
    }

    fn release(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        if let Some(released) = self.reader.release_handle(fh.0) {
            if let Some(pending) = released.pending_unlink {
                if pending.trash_on_release {
                    // Final handle on an unlinked-while-open file closed -> move to Drive Trash cleanly (`VFS-08`).
                    let _ = self.finalize_trash_and_cleanup(
                        pending.ino,
                        &pending.file_id,
                        &pending.blob_path,
                    );
                }
            } else if self.mode == FuseMountMode::ReadWrite
                && released.dirty_written
                && released.remaining_handles_for_ino == 0
            {
                self.writer.schedule_upload(ino.0);
            }
        }
        reply.ok();
    }

    fn read(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyData,
    ) {
        let node = match self.resolve_remote_node_by_ino(ino.0) {
            Ok(n) => n,
            Err(err) => {
                reply.error(err.to_errno());
                return;
            }
        };
        match self.reader.read_node(fh.0, &node, offset, size) {
            Ok(bytes) => reply.data(&bytes),
            Err(err) => reply.error(err.to_errno()),
        }
    }

    fn setattr(
        &self,
        _req: &Request,
        ino: INodeNo,
        _mode: Option<u32>,
        _uid: Option<u32>,
        _gid: Option<u32>,
        size: Option<u64>,
        _atime: Option<TimeOrNow>,
        _mtime: Option<TimeOrNow>,
        _ctime: Option<SystemTime>,
        _fh: Option<FileHandle>,
        _crtime: Option<SystemTime>,
        _chgtime: Option<SystemTime>,
        _bkuptime: Option<SystemTime>,
        _flags: Option<BsdFileFlags>,
        _kill_suid_gid: bool,
        reply: ReplyAttr,
    ) {
        if self.mode == FuseMountMode::ReadOnly {
            reply.error(Errno::EROFS);
            return;
        }
        if let Some(new_size) = size {
            let node = match self.resolve_remote_node_by_ino(ino.0) {
                Ok(n) => n,
                Err(err) => {
                    reply.error(err.to_errno());
                    return;
                }
            };
            if is_workspace_stub_mime(&node.mime_type) {
                reply.error(Errno::EROFS);
                return;
            }
            if let Err(err) = self.reader.truncate_staged(ino.0, &node, new_size) {
                reply.error(err.to_errno());
                return;
            }
            if self.reader.get_unlinked_inode(ino.0).is_none() {
                self.writer.schedule_upload(ino.0);
            }
        }
        match self.resolve_attr_by_ino(ino.0) {
            Ok(attr) => reply.attr(&self.metadata_ttl, &attr),
            Err(err) => reply.error(err.to_errno()),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn create(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        _mode: u32,
        _umask: u32,
        flags: i32,
        _kill_suid_gid: bool,
        _owner: Owner,
        reply: ReplyCreate,
    ) {
        if self.mode == FuseMountMode::ReadOnly {
            reply.error(Errno::EROFS);
            return;
        }
        let Some(name_str) = name.to_str() else {
            reply.error(Errno::EINVAL);
            return;
        };
        let Ok(clean_name) = sanitize_remote_filename(name_str) else {
            reply.error(Errno::EINVAL);
            return;
        };

        let (drive_id, parent_file_id) = match self.resolve_writable_parent(parent.0) {
            Ok(ids) => ids,
            Err(err) => {
                reply.error(err.to_errno());
                return;
            }
        };

        if let Ok(Some((existing_ino, existing_node))) =
            self.lookup_child_ino_and_node(parent.0, &clean_name)
        {
            if (flags & libc::O_EXCL) != 0 {
                reply.error(Errno::EEXIST);
                return;
            }
            if is_workspace_stub_mime(&existing_node.mime_type) {
                reply.error(Errno::EROFS);
                return;
            }
            if (flags & libc::O_TRUNC) != 0
                && let Err(err) = self.reader.truncate_staged(existing_ino, &existing_node, 0)
            {
                reply.error(err.to_errno());
                return;
            }
            match self
                .reader
                .open_handle(existing_ino, existing_node.file_id.as_str(), true, None)
            {
                Ok(fh) => {
                    let attr = self.remote_node_attr(existing_ino, &existing_node);
                    reply.created(
                        &self.metadata_ttl,
                        &attr,
                        Generation(1),
                        FileHandle(fh),
                        FopenFlags::empty(),
                    );
                }
                Err(err) => reply.error(err.to_errno()),
            }
            return;
        }

        let provisional_id = new_provisional_file_id();
        let Ok(fid) = FileId::new(&provisional_id) else {
            reply.error(Errno::EIO);
            return;
        };
        let blob_path = blob_path_for_file(self.reader.blobs_dir(), &provisional_id);
        if let Err(err) = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(&blob_path)
            .map_err(|source| FilesystemError::Io {
                path: blob_path.clone(),
                source,
            })
        {
            reply.error(err.to_errno());
            return;
        }

        let now = unix_now_secs();
        let node = RemoteNodeRecord {
            file_id: fid,
            drive_id,
            parent_id: Some(parent_file_id),
            name: clean_name.clone(),
            mime_type: "application/octet-stream".to_owned(),
            size_bytes: 0,
            md5_checksum: None,
            sha256_checksum: None,
            head_revision_id: None,
            version: 0,
            modified_time: None,
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_target_id: None,
            shortcut_target_mime: None,
            web_view_link: None,
            thumbnail_link: None,
            viewed_by_me_time: None,
            capabilities_json: None,
            export_links_json: None,
            updated_at: now,
        };
        let bitmap = SparseHydrationMap::fully_hydrated(0, DEFAULT_SPARSE_BLOCK_SIZE);

        let inode = {
            let Ok(mut db) = self.state_db.lock() else {
                reply.error(Errno::EIO);
                return;
            };
            if let Err(err) = db.upsert_remote_node(&node) {
                reply.error(FilesystemError::from(err).to_errno());
                return;
            }
            if let Err(err) = db.upsert_cache_entry(&CacheEntryRecord {
                file_id: provisional_id.clone(),
                blob_path: blob_path.to_string_lossy().into_owned(),
                size_bytes: 0,
                hydrated_bitmap: bitmap.to_bytes(),
                pinned: false,
                dirty: true,
                evicting: false,
                dirty_base_rev: None,
                last_accessed_at: now,
                verified_sha256: None,
            }) {
                reply.error(FilesystemError::from(err).to_errno());
                return;
            }
            match db.get_or_assign_fuse_inode(&provisional_id, parent.0, &clean_name) {
                Ok(rec) => rec,
                Err(err) => {
                    reply.error(FilesystemError::from(err).to_errno());
                    return;
                }
            }
        };

        self.invalidate_dir_cache(parent.0);
        match self
            .reader
            .open_handle(inode.ino, &provisional_id, true, None)
        {
            Ok(fh) => {
                self.reader.mark_handle_dirty(fh);
                let attr = self.remote_node_attr(inode.ino, &node);
                reply.created(
                    &self.metadata_ttl,
                    &attr,
                    Generation(inode.generation),
                    FileHandle(fh),
                    FopenFlags::empty(),
                );
            }
            Err(err) => reply.error(err.to_errno()),
        }
    }

    fn write(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        data: &[u8],
        _write_flags: WriteFlags,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyWrite,
    ) {
        if self.mode == FuseMountMode::ReadOnly {
            reply.error(Errno::EROFS);
            return;
        }
        let node = match self.resolve_remote_node_by_ino(ino.0) {
            Ok(n) => n,
            Err(err) => {
                reply.error(err.to_errno());
                return;
            }
        };
        if is_workspace_stub_mime(&node.mime_type) {
            reply.error(Errno::EROFS);
            return;
        }
        match self.reader.write_staged(fh.0, ino.0, &node, offset, data) {
            Ok(_) => reply.written(u32::try_from(data.len()).unwrap_or(u32::MAX)),
            Err(err) => reply.error(err.to_errno()),
        }
    }

    fn mkdir(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        _mode: u32,
        _umask: u32,
        _owner: Owner,
        reply: ReplyEntry,
    ) {
        if self.mode == FuseMountMode::ReadOnly {
            reply.error(Errno::EROFS);
            return;
        }
        let Some(name_str) = name.to_str() else {
            reply.error(Errno::EINVAL);
            return;
        };
        let Ok(clean_name) = sanitize_remote_filename(name_str) else {
            reply.error(Errno::EINVAL);
            return;
        };
        let (_drive_id, parent_file_id) = match self.resolve_writable_parent(parent.0) {
            Ok(ids) => ids,
            Err(err) => {
                reply.error(err.to_errno());
                return;
            }
        };

        let created = match self
            .bridge
            .create_folder(parent_file_id.as_str(), &clean_name)
        {
            Ok(f) => f,
            Err(err) => {
                reply.error(err.to_errno());
                return;
            }
        };
        let record = match created.to_storage_record() {
            Ok(r) => r,
            Err(err) => {
                reply.error(FilesystemError::from(err).to_errno());
                return;
            }
        };
        let inode = {
            let Ok(mut db) = self.state_db.lock() else {
                reply.error(Errno::EIO);
                return;
            };
            if let Err(err) = db.upsert_remote_node(&record) {
                reply.error(FilesystemError::from(err).to_errno());
                return;
            }
            match db.get_or_assign_fuse_inode(record.file_id.as_str(), parent.0, &clean_name) {
                Ok(rec) => rec,
                Err(err) => {
                    reply.error(FilesystemError::from(err).to_errno());
                    return;
                }
            }
        };

        self.invalidate_dir_cache(parent.0);
        let attr = self.remote_node_attr(inode.ino, &record);
        reply.entry(&self.metadata_ttl, &attr, Generation(inode.generation));
    }

    fn unlink(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        if self.mode == FuseMountMode::ReadOnly {
            reply.error(Errno::EROFS);
            return;
        }
        let Some(name_str) = name.to_str() else {
            reply.error(Errno::ENOENT);
            return;
        };
        let (child_ino, child_node) = match self.lookup_child_ino_and_node(parent.0, name_str) {
            Ok(Some(v)) => v,
            Ok(None) => {
                reply.error(Errno::ENOENT);
                return;
            }
            Err(err) => {
                reply.error(err.to_errno());
                return;
            }
        };
        if child_node.mime_type == GOOGLE_FOLDER_MIME {
            reply.error(Errno::EISDIR);
            return;
        }

        if !is_provisional_file_id(child_node.file_id.as_str())
            && let Err(err) = self
                .mass_delete_guard
                .check_and_record_delete(&self.state_db)
        {
            reply.error(err.to_errno());
            return;
        }

        let blob_path = blob_path_for_file(self.reader.blobs_dir(), child_node.file_id.as_str());
        if self.reader.has_open_handles(child_ino) {
            self.writer.cancel_pending(child_ino);
            self.reader.mark_unlinked_while_open(PendingUnlink {
                ino: child_ino,
                file_id: child_node.file_id.as_str().to_owned(),
                blob_path,
                node: child_node.clone(),
                trash_on_release: true,
            });
            if let Ok(mut db) = self.state_db.lock() {
                let _ = db.delete_fuse_inode(child_ino);
                let mut trashed = child_node;
                trashed.trashed = true;
                let _ = db.upsert_remote_node(&trashed);
            }
            self.invalidate_dir_cache(parent.0);
            reply.ok();
            return;
        }

        match self.finalize_trash_and_cleanup(child_ino, child_node.file_id.as_str(), &blob_path) {
            Ok(()) => {
                self.invalidate_dir_cache(parent.0);
                reply.ok();
            }
            Err(err) => reply.error(err.to_errno()),
        }
    }

    fn rmdir(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEmpty) {
        if self.mode == FuseMountMode::ReadOnly {
            reply.error(Errno::EROFS);
            return;
        }
        let Some(name_str) = name.to_str() else {
            reply.error(Errno::ENOENT);
            return;
        };
        let (child_ino, child_node) = match self.lookup_child_ino_and_node(parent.0, name_str) {
            Ok(Some(v)) => v,
            Ok(None) => {
                reply.error(Errno::ENOENT);
                return;
            }
            Err(err) => {
                reply.error(err.to_errno());
                return;
            }
        };
        if child_node.mime_type != GOOGLE_FOLDER_MIME {
            reply.error(Errno::ENOTDIR);
            return;
        }
        if let Ok(children) = self.list_children_for_dir(child_ino)
            && !children.is_empty()
        {
            reply.error(Errno::ENOTEMPTY);
            return;
        }

        if let Err(err) = self
            .mass_delete_guard
            .check_and_record_delete(&self.state_db)
        {
            reply.error(err.to_errno());
            return;
        }

        let blob_path = blob_path_for_file(self.reader.blobs_dir(), child_node.file_id.as_str());
        match self.finalize_trash_and_cleanup(child_ino, child_node.file_id.as_str(), &blob_path) {
            Ok(()) => {
                self.invalidate_dir_cache(parent.0);
                self.invalidate_dir_cache(child_ino);
                reply.ok();
            }
            Err(err) => reply.error(err.to_errno()),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn rename(
        &self,
        _req: &Request,
        parent: INodeNo,
        name: &OsStr,
        newparent: INodeNo,
        newname: &OsStr,
        flags: RenameFlags,
        _owner: Option<Owner>,
        reply: ReplyEmpty,
    ) {
        if self.mode == FuseMountMode::ReadOnly {
            reply.error(Errno::EROFS);
            return;
        }
        let raw_flags = flags.bits();
        if (raw_flags & libc::RENAME_EXCHANGE) != 0 {
            reply.error(Errno::EINVAL);
            return;
        }
        let (Some(src_name), Some(dst_name_raw)) = (name.to_str(), newname.to_str()) else {
            reply.error(Errno::EINVAL);
            return;
        };
        let Ok(dst_name) = sanitize_remote_filename(dst_name_raw) else {
            reply.error(Errno::EINVAL);
            return;
        };

        let (src_ino, src_node) = match self.lookup_child_ino_and_node(parent.0, src_name) {
            Ok(Some(v)) => v,
            Ok(None) => {
                reply.error(Errno::ENOENT);
                return;
            }
            Err(err) => {
                reply.error(err.to_errno());
                return;
            }
        };

        let (_new_drive_id, new_parent_fid) = match self.resolve_writable_parent(newparent.0) {
            Ok(ids) => ids,
            Err(err) => {
                reply.error(err.to_errno());
                return;
            }
        };

        if let Ok(Some((dst_ino, dst_node))) =
            self.lookup_child_ino_and_node(newparent.0, &dst_name)
        {
            if (raw_flags & libc::RENAME_NOREPLACE) != 0 {
                reply.error(Errno::EEXIST);
                return;
            }
            if src_ino == dst_ino {
                reply.ok();
                return;
            }
            if src_node.mime_type != GOOGLE_FOLDER_MIME && dst_node.mime_type != GOOGLE_FOLDER_MIME
            {
                match self.perform_safe_save_replace(
                    parent.0,
                    newparent.0,
                    &dst_name,
                    src_ino,
                    &src_node,
                    dst_ino,
                    &dst_node,
                ) {
                    Ok(()) => reply.ok(),
                    Err(err) => reply.error(err.to_errno()),
                }
                return;
            }
            reply.error(Errno::EEXIST);
            return;
        }

        let old_parent_fid = src_node.parent_id.as_ref().map(FileId::as_str);
        if !is_provisional_file_id(src_node.file_id.as_str()) {
            let new_name_arg = (src_node.name != dst_name).then_some(dst_name.as_str());
            let new_parent_arg = (old_parent_fid != Some(new_parent_fid.as_str()))
                .then_some(new_parent_fid.as_str());
            if let Err(err) = self.bridge.rename_or_move(
                src_node.file_id.as_str(),
                new_name_arg,
                old_parent_fid,
                new_parent_arg,
            ) {
                reply.error(err.to_errno());
                return;
            }
        }

        if let Ok(mut db) = self.state_db.lock() {
            let _ = db.rename_fuse_inode(src_ino, newparent.0, &dst_name);
            let mut updated = src_node;
            updated.name = dst_name;
            updated.parent_id = Some(new_parent_fid);
            updated.updated_at = unix_now_secs();
            let _ = db.upsert_remote_node(&updated);
        }
        self.invalidate_dir_cache(parent.0);
        self.invalidate_dir_cache(newparent.0);
        reply.ok();
    }
}

/// Deterministically sanitizes and disambiguates duplicate sibling names in one folder (`TS-04`, `T-T06`).
pub fn disambiguate_sibling_names(nodes: &[RemoteNodeRecord]) -> HashMap<String, String> {
    let mut by_sanitized: HashMap<String, Vec<&RemoteNodeRecord>> = HashMap::new();
    for node in nodes {
        if node.trashed {
            continue;
        }
        let base = sanitize_or_fallback(&node.name, node.file_id.as_str());
        let clean = apply_workspace_stub_extension(&base, &node.mime_type);
        by_sanitized.entry(clean).or_default().push(node);
    }

    let mut out = HashMap::with_capacity(nodes.len());
    for (clean_name, mut group) in by_sanitized {
        if group.len() == 1 {
            out.insert(group[0].file_id.as_str().to_owned(), clean_name);
        } else {
            group.sort_by(|a, b| a.file_id.as_str().cmp(b.file_id.as_str()));
            for (idx, node) in group.into_iter().enumerate() {
                if idx == 0 {
                    out.insert(node.file_id.as_str().to_owned(), clean_name.clone());
                } else {
                    let dis = disambiguate_filename(&clean_name, &node.file_id);
                    out.insert(node.file_id.as_str().to_owned(), dis);
                }
            }
        }
    }
    out
}

fn disambiguate_shared_drives(drives: &[SharedDriveRecord]) -> HashMap<String, String> {
    let mut by_name: HashMap<String, Vec<&SharedDriveRecord>> = HashMap::new();
    for drv in drives {
        let clean = sanitize_or_fallback(&drv.name, drv.drive_id.as_str());
        by_name.entry(clean).or_default().push(drv);
    }
    let mut out = HashMap::with_capacity(drives.len());
    for (clean, mut group) in by_name {
        if group.len() == 1 {
            out.insert(group[0].drive_id.as_str().to_owned(), clean);
        } else {
            group.sort_by(|a, b| a.drive_id.as_str().cmp(b.drive_id.as_str()));
            for (idx, drv) in group.into_iter().enumerate() {
                if idx == 0 {
                    out.insert(drv.drive_id.as_str().to_owned(), clean.clone());
                } else {
                    let short = &drv.drive_id.as_str()[..drv.drive_id.as_str().len().min(6)];
                    out.insert(
                        drv.drive_id.as_str().to_owned(),
                        format!("{clean} (id-{short})"),
                    );
                }
            }
        }
    }
    out
}

fn sanitize_or_fallback(raw: &str, id: &str) -> String {
    if let Ok(valid) = sanitize_remote_filename(raw) {
        return valid;
    }
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c == '\0' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        format!("unnamed-{id}")
    } else {
        trimmed.to_owned()
    }
}

/// Minimal dependency-free RFC 3339 timestamp parser (`YYYY-MM-DDTHH:MM:SS...Z`) -> Unix seconds.
fn parse_rfc3339_secs(raw: &str) -> Option<i64> {
    let bytes = raw.as_bytes();
    if bytes.len() < 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year: i64 = raw.get(0..4)?.parse().ok()?;
    let month: i64 = raw.get(5..7)?.parse().ok()?;
    let day: i64 = raw.get(8..10)?.parse().ok()?;
    let hour: i64 = raw.get(11..13)?.parse().ok()?;
    let minute: i64 = raw.get(14..16)?.parse().ok()?;
    let second: i64 = raw.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// Howard Hinnant's civil-date to Unix-epoch days conversion (strictly pure arithmetic).
const fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
