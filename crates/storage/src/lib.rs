#![forbid(unsafe_code)]

//! SQLite WAL persistence, versioned migrations, `storage_journal`, and bounded content cache.

pub mod cache;
pub mod change_cursors;
pub mod db;
pub mod error;
pub mod fuse_inodes;
pub mod journal;
pub mod migrations;
pub mod remote_nodes;
pub mod sync_state;
pub mod transfer_jobs;

pub use cache::{
    ActiveHandleGuard, ActiveHandleRegistry, BlobWriteSpec, CacheEntryRecord, CacheEvictionPolicy,
    CacheUsageBreakdown, CleanBlobVerification, DEFAULT_SPARSE_BLOCK_SIZE,
    DEFAULT_THUMBNAIL_MAX_BYTES, DEFAULT_THUMBNAIL_MAX_ENTRIES, DirtyBlobCheck, DiskSpaceInfo,
    DiskSpaceProvider, EvictionReport, JournalCrashPoint, MIN_SPARSE_BLOCK_SIZE, PunchHoleOutcome,
    SparseHydrationMap, SparseProbeReport, StatvfsDiskSpaceProvider, ThumbnailCacheEntry,
    ThumbnailLruCache, allocate_sparse_blob, allocated_disk_bytes, blob_path_for_file,
    check_disk_headroom_for_pin, compute_bytes_sha256, compute_file_sha256, enforce_cache_bounds,
    evict_single_entry_two_phase, fsync_parent_dir, probe_sparse_filesystem_capabilities,
    punch_hole_range, quarantine_blob_file, query_disk_space, read_sparse_range,
    verify_clean_blob_or_auto_heal, verify_dirty_blob_before_upload, write_cache_blob_atomic,
    write_cache_blob_with_crash_point, write_sparse_range,
};
pub use change_cursors::{ChangeCursorRecord, FullReconcileStats};
pub use db::{AccountRecord, AccountRegistryDb, AccountStateDb, DurabilityMode};
pub use error::StorageError;
pub use fuse_inodes::{
    FUSE_FIRST_DYNAMIC_INO, FUSE_MY_DRIVE_INO, FUSE_ROOT_INO, FUSE_SHARED_DRIVES_INO,
    FUSE_SHARED_WITH_ME_INO, FuseInodeRecord,
};
pub use journal::{
    JournalOpType, JournalState, RecoveryReport, StorageJournalEntry, recover_storage_state,
    recover_storage_state_full,
};
pub use migrations::{ACCOUNT_STATE_MIGRATIONS, Migration, REGISTRY_MIGRATIONS};
pub use remote_nodes::{QuotaRecord, RemoteNodeRecord, SharedDriveRecord};
pub use sync_state::{
    ConflictRecord, MassDeleteDirection, MassDeletionGateRecord, SyncAuditRecord, SyncMode,
    SyncNodeStatus, SyncRootRecord, SyncStateRecord,
};
pub use transfer_jobs::{TransferDirection, TransferJobRecord, TransferJobState, TransferPriority};

/// Storage crate version.
pub const STORAGE_VERSION: &str = env!("CARGO_PKG_VERSION");
