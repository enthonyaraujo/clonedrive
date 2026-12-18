#![forbid(unsafe_code)]

use clonedrive_storage::{
    AccountStateDb, ActiveHandleRegistry, BlobWriteSpec, CacheEvictionPolicy,
    DEFAULT_SPARSE_BLOCK_SIZE, DiskSpaceInfo, DiskSpaceProvider, JournalOpType, PunchHoleOutcome,
    RecoveryReport, SparseHydrationMap, StatvfsDiskSpaceProvider, StorageError,
    check_disk_headroom_for_pin, compute_bytes_sha256, enforce_cache_bounds,
    probe_sparse_filesystem_capabilities, query_disk_space, recover_storage_state_full,
    write_cache_blob_atomic,
};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use tempfile::TempDir;

struct MockDiskSpaceProvider {
    available_bytes: AtomicU64,
    total_bytes: u64,
}

impl MockDiskSpaceProvider {
    fn new(total_bytes: u64, available_bytes: u64) -> Self {
        Self {
            available_bytes: AtomicU64::new(available_bytes),
            total_bytes,
        }
    }
}

impl DiskSpaceProvider for MockDiskSpaceProvider {
    fn disk_space(&self, _path: &Path) -> Result<DiskSpaceInfo, StorageError> {
        let avail = self.available_bytes.load(Ordering::Relaxed);
        Ok(DiskSpaceInfo {
            total_bytes: self.total_bytes,
            available_bytes: avail,
            free_bytes: avail,
        })
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn perf09_continuous_read_load_keeps_cache_within_105_percent_and_protects_pinned_dirty_open() {
    let tmp = TempDir::new().expect("tempdir");
    let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
    let blobs = tmp.path().join("blobs");
    let staging = tmp.path().join("staging");
    let quarantine = tmp.path().join("quarantine");
    let handles = ActiveHandleRegistry::new();

    // Seed protected entries that MUST NEVER be evicted:
    // 1) pinned=1 (128 KiB), 2) dirty=1 (128 KiB), 3) open handle (128 KiB)
    let protected_payload = vec![0xAB_u8; 128 * 1024];
    let sha = compute_bytes_sha256(&protected_payload);

    write_cache_blob_atomic(
        &mut db,
        &blobs,
        &staging,
        &BlobWriteSpec {
            file_id: "pinned_doc".to_owned(),
            op_type: JournalOpType::CacheHydrate,
            expected_sha256: Some(sha.clone()),
            pinned: true,
            dirty: false,
            dirty_base_rev: None,
            hydrated_bitmap: SparseHydrationMap::fully_hydrated(
                protected_payload.len() as u64,
                DEFAULT_SPARSE_BLOCK_SIZE,
            )
            .to_bytes(),
        },
        &protected_payload[..],
    )
    .expect("seed pinned");

    write_cache_blob_atomic(
        &mut db,
        &blobs,
        &staging,
        &BlobWriteSpec {
            file_id: "dirty_edit".to_owned(),
            op_type: JournalOpType::CacheWriteDirty,
            expected_sha256: Some(sha.clone()),
            pinned: false,
            dirty: true,
            dirty_base_rev: Some("rev-1".to_owned()),
            hydrated_bitmap: vec![0xFF],
        },
        &protected_payload[..],
    )
    .expect("seed dirty");

    write_cache_blob_atomic(
        &mut db,
        &blobs,
        &staging,
        &BlobWriteSpec {
            file_id: "open_stream".to_owned(),
            op_type: JournalOpType::CacheHydrate,
            expected_sha256: Some(sha),
            pinned: false,
            dirty: false,
            dirty_base_rev: None,
            hydrated_bitmap: vec![0xFF],
        },
        &protected_payload[..],
    )
    .expect("seed open");

    let open_guard = handles.acquire("open_stream");
    // Make `open_stream` the oldest entry so LRU encounters it FIRST on every eviction pass
    // and proves active handles are strictly skipped while open!
    db.connection()
        .execute(
            "UPDATE cache_entries SET last_accessed_at = 10 WHERE file_id = 'open_stream'",
            [],
        )
        .expect("age open_stream");

    // Configure 512 KiB unpinned cache cap; stream 40 x 64 KiB clean blobs (2.5 MiB total > 5x cap!)
    let max_cache_bytes: u64 = 512 * 1024;
    let perf09_ceiling: u64 = (max_cache_bytes * 105) / 100;
    let policy = CacheEvictionPolicy {
        max_cache_bytes,
        min_free_space_bytes: 64 * 1024,
        low_water_percent: 85,
    };
    let disk = MockDiskSpaceProvider::new(10 * 1024 * 1024, 8 * 1024 * 1024);

    let mut peak_unpinned_bytes: u64 = 0;
    let mut total_evicted: usize = 0;
    let mut total_skipped_open: usize = 0;

    for i in 0..40_u32 {
        let mut payload = vec![u8::try_from(i % 251).unwrap_or(1); 64 * 1024];
        payload[0..4].copy_from_slice(&i.to_le_bytes());
        let incoming = payload.len() as u64;

        let ev_report = enforce_cache_bounds(&mut db, &blobs, policy, &handles, &disk, incoming)
            .expect("enforce bounds");
        total_evicted += ev_report.evicted_file_ids.len();
        total_skipped_open += ev_report.skipped_open_handles;

        let fid = format!("stream_blob_{i:02}");
        write_cache_blob_atomic(
            &mut db,
            &blobs,
            &staging,
            &BlobWriteSpec {
                file_id: fid.clone(),
                op_type: JournalOpType::CacheHydrate,
                expected_sha256: Some(compute_bytes_sha256(&payload)),
                pinned: false,
                dirty: false,
                dirty_base_rev: None,
                hydrated_bitmap: vec![0xFF],
            },
            &payload[..],
        )
        .expect("hydrate stream blob");

        // Ensure deterministic strictly monotonic LRU ordering in fast tests
        db.connection()
            .execute(
                "UPDATE cache_entries SET last_accessed_at = ?1 WHERE file_id = ?2",
                rusqlite::params![1_765_000_000_i64 + i64::from(i), fid],
            )
            .expect("set monotonic timestamp");

        let usage = db.sum_cache_usage_bytes().expect("usage");
        peak_unpinned_bytes = peak_unpinned_bytes.max(usage.unpinned_bytes);
        assert!(
            usage.unpinned_bytes <= perf09_ceiling,
            "PERF-09 violated at step {i}: unpinned={} > 105% cap ({perf09_ceiling})",
            usage.unpinned_bytes
        );

        // Hard invariants: pinned, dirty, and open handle blobs MUST ALWAYS survive!
        assert!(
            db.get_cache_entry("pinned_doc").expect("get").is_some(),
            "pinned blob must NEVER be evicted"
        );
        assert!(
            db.get_cache_entry("dirty_edit").expect("get").is_some(),
            "dirty blob must NEVER be evicted"
        );
        assert!(
            db.get_cache_entry("open_stream").expect("get").is_some(),
            "open FUSE handle blob must NEVER be evicted"
        );
    }

    assert!(total_evicted >= 30, "expected LRU to evict old blobs");
    assert!(
        total_skipped_open > 0,
        "expected LRU to skip open_stream while active handle held"
    );
    assert!(peak_unpinned_bytes <= perf09_ceiling);

    // Release active handle guard -> make open_stream oldest -> next eviction pass reclaims it!
    drop(open_guard);
    assert!(!handles.is_open("open_stream"));
    db.connection()
        .execute(
            "UPDATE cache_entries SET last_accessed_at = 1 WHERE file_id = 'open_stream'",
            [],
        )
        .expect("age open_stream");
    let after_release = enforce_cache_bounds(&mut db, &blobs, policy, &handles, &disk, 256 * 1024)
        .expect("evict after release");
    assert!(
        after_release
            .evicted_file_ids
            .iter()
            .any(|id| id == "open_stream"),
        "closed clean unpinned blob should become evictable once handle drops"
    );

    assert_eq!(db.list_journal_entries().expect("journal").len(), 0);
    assert_eq!(
        recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("recover"),
        RecoveryReport::default()
    );
}

#[test]
fn ts09_low_disk_space_guard_evicts_first_then_halts_before_enospc() {
    let tmp = TempDir::new().expect("tempdir");
    let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
    let blobs = tmp.path().join("blobs");
    let staging = tmp.path().join("staging");
    let handles = ActiveHandleRegistry::new();

    // Live statvfs sanity check on Fedora host
    let live_space = query_disk_space(tmp.path()).expect("live statvfs");
    assert!(live_space.total_bytes > 0);
    assert!(live_space.available_bytes <= live_space.total_bytes);

    let data = vec![0x42_u8; 256 * 1024];
    let sha = compute_bytes_sha256(&data);
    write_cache_blob_atomic(
        &mut db,
        &blobs,
        &staging,
        &BlobWriteSpec {
            file_id: "evictable_big".to_owned(),
            op_type: JournalOpType::CacheHydrate,
            expected_sha256: Some(sha.clone()),
            pinned: false,
            dirty: false,
            dirty_base_rev: None,
            hydrated_bitmap: vec![0xFF],
        },
        &data[..],
    )
    .expect("seed evictable");

    write_cache_blob_atomic(
        &mut db,
        &blobs,
        &staging,
        &BlobWriteSpec {
            file_id: "pinned_guard".to_owned(),
            op_type: JournalOpType::CacheHydrate,
            expected_sha256: Some(sha),
            pinned: true,
            dirty: false,
            dirty_base_rev: None,
            hydrated_bitmap: vec![0xFF],
        },
        &data[..],
    )
    .expect("seed pinned");

    let policy = CacheEvictionPolicy {
        max_cache_bytes: 10 * 1024 * 1024,
        min_free_space_bytes: 1024 * 1024, // 1 MiB reserve
        low_water_percent: 85,
    };

    // Case 1: Available space is 900 KiB; incoming 64 KiB -> evicting 256 KiB clean blob restores >= 1 MiB!
    let disk_recoverable = MockDiskSpaceProvider::new(10 * 1024 * 1024, 900 * 1024);
    let rep = enforce_cache_bounds(
        &mut db,
        &blobs,
        policy,
        &handles,
        &disk_recoverable,
        64 * 1024,
    )
    .expect("eviction recovers free-space reserve");
    assert_eq!(rep.evicted_file_ids, vec!["evictable_big"]);
    assert!(db.get_cache_entry("pinned_guard").expect("get").is_some());

    // Case 2: Only 512 KiB available and no evictable clean blobs left -> MUST fail cleanly with InsufficientDiskSpace!
    let disk_full = MockDiskSpaceProvider::new(10 * 1024 * 1024, 512 * 1024);
    let err = enforce_cache_bounds(&mut db, &blobs, policy, &handles, &disk_full, 64 * 1024)
        .expect_err("must halt before OS ENOSPC");
    assert!(matches!(err, StorageError::InsufficientDiskSpace { .. }));
    assert!(
        db.get_cache_entry("pinned_guard").expect("get").is_some(),
        "pinned entry must remain intact on InsufficientDiskSpace"
    );

    // Pin headroom check also rejects oversized folder pin cleanly (`T6.3` safeguard)
    let pin_err = check_disk_headroom_for_pin(
        &blobs,
        2 * 1024 * 1024,
        policy.min_free_space_bytes,
        &disk_full,
    )
    .expect_err("pin exceeding disk space must be rejected");
    assert!(matches!(
        pin_err,
        StorageError::InsufficientDiskSpace { .. }
    ));
}

#[test]
fn vfs03_sparse_hydration_bitmap_coalesces_missing_ranges_and_roundtrips() {
    let total = 2 * 1024 * 1024 + 100; // 2 MiB + 100 bytes (9 x 256 KiB blocks)
    let mut map = SparseHydrationMap::new(total, DEFAULT_SPARSE_BLOCK_SIZE);
    assert_eq!(map.block_count(), 9);
    assert!(!map.is_fully_hydrated());
    assert_eq!(map.hydrated_bytes_estimate(), 0);

    // Hydrate blocks 1..3 (256 KiB .. 768 KiB) and tail block 8
    map.mark_range_hydrated(256 * 1024, 512 * 1024);
    map.mark_range_hydrated(2 * 1024 * 1024, 100);
    assert!(map.is_block_hydrated(1));
    assert!(map.is_block_hydrated(2));
    assert!(map.is_block_hydrated(8));
    assert!(!map.is_block_hydrated(0));

    // Missing ranges across full file should coalesce cleanly into [0, 256 KiB) and [768 KiB, 2 MiB)
    let missing = map.missing_ranges(0, total);
    assert_eq!(
        missing,
        vec![(0, 256 * 1024), (768 * 1024, 2 * 1024 * 1024)]
    );

    // Roundtrip through SQLite BLOB serialization
    let encoded = map.to_bytes();
    let decoded = SparseHydrationMap::from_bytes(&encoded, total);
    assert_eq!(decoded, map);

    // Punching hole clears hydrated bits
    let mut punched = decoded;
    punched.clear_range_hydrated(256 * 1024, 256 * 1024);
    assert!(!punched.is_block_hydrated(1));
    assert!(punched.is_block_hydrated(2));

    // Legacy [0xFF] decodes as fully hydrated
    let legacy = SparseHydrationMap::from_bytes(&[0xFF], total);
    assert!(legacy.is_fully_hydrated());
    assert_eq!(legacy.hydrated_bytes_estimate(), total);
}

#[test]
fn h04_empirical_sparse_and_punch_hole_probe_on_host_filesystem() {
    let tmp = TempDir::new().expect("tempdir");
    let report = probe_sparse_filesystem_capabilities(tmp.path()).expect("probe sparse");
    eprintln!(
        "H-04 Host FS Probe (path={}): logical={} alloc_trunc={} written={} alloc_write={} punch={:?} alloc_punch={} reclaimed={}",
        tmp.path().display(),
        report.logical_size_bytes,
        report.allocated_after_truncate_bytes,
        report.written_bytes,
        report.allocated_after_write_bytes,
        report.punch_outcome,
        report.allocated_after_punch_bytes,
        report.hole_punch_reclaimed_bytes,
    );
    assert!(
        report.sparse_supported,
        "host Linux filesystem must support sparse allocation"
    );
    assert_eq!(
        report.punch_outcome,
        PunchHoleOutcome::Punched,
        "Fedora 45 Btrfs/tmpfs must support FALLOC_FL_PUNCH_HOLE"
    );
    assert!(
        report.hole_punch_reclaimed_bytes >= 1024 * 1024,
        "expected >= 1 MiB reclaimed after 2 MiB hole punch, got {}",
        report.hole_punch_reclaimed_bytes
    );

    // Also verify live StatvfsDiskSpaceProvider trait impl
    let provider = StatvfsDiskSpaceProvider;
    let info = provider.disk_space(tmp.path()).expect("statvfs provider");
    assert!(info.available_bytes > 0);
}
