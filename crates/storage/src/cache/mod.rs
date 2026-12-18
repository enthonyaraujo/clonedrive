//! Bounded local caches persisted inside each isolated per-account `0700` cache directory.

pub mod blob_store;
pub mod entries;
pub mod eviction;
pub mod sparse;
pub mod thumbnails;

pub use blob_store::{
    BlobWriteSpec, CleanBlobVerification, DirtyBlobCheck, JournalCrashPoint, blob_path_for_file,
    compute_bytes_sha256, compute_file_sha256, fsync_parent_dir, quarantine_blob_file,
    verify_clean_blob_or_auto_heal, verify_dirty_blob_before_upload, write_cache_blob_atomic,
    write_cache_blob_with_crash_point,
};
pub use entries::{CacheEntryRecord, CacheUsageBreakdown};
pub use eviction::{
    ActiveHandleGuard, ActiveHandleRegistry, CacheEvictionPolicy, DiskSpaceInfo, DiskSpaceProvider,
    EvictionReport, StatvfsDiskSpaceProvider, check_disk_headroom_for_pin, enforce_cache_bounds,
    evict_single_entry_two_phase, query_disk_space,
};
pub use sparse::{
    DEFAULT_SPARSE_BLOCK_SIZE, MIN_SPARSE_BLOCK_SIZE, PunchHoleOutcome, SparseHydrationMap,
    SparseProbeReport, allocate_sparse_blob, allocated_disk_bytes,
    probe_sparse_filesystem_capabilities, punch_hole_range, read_sparse_range, write_sparse_range,
};
pub use thumbnails::{
    DEFAULT_THUMBNAIL_MAX_BYTES, DEFAULT_THUMBNAIL_MAX_ENTRIES, ThumbnailCacheEntry,
    ThumbnailLruCache,
};
