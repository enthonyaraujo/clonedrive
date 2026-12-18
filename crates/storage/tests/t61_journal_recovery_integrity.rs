#![forbid(unsafe_code)]

use clonedrive_storage::{
    AccountStateDb, BlobWriteSpec, CacheEntryRecord, CleanBlobVerification, DirtyBlobCheck,
    JournalCrashPoint, JournalOpType, JournalState, RecoveryReport, RemoteNodeRecord,
    TransferDirection, TransferJobRecord, TransferJobState, TransferPriority, blob_path_for_file,
    compute_bytes_sha256, recover_storage_state_full, verify_clean_blob_or_auto_heal,
    verify_dirty_blob_before_upload, write_cache_blob_atomic, write_cache_blob_with_crash_point,
};
use std::fs;
use std::io::{self, ErrorKind, Read};
use std::time::{Duration, Instant};
use tempfile::TempDir;

struct EnospcReader {
    emitted: bool,
}

impl Read for EnospcReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.emitted {
            Err(io::Error::new(
                ErrorKind::StorageFull,
                "simulated ENOSPC during staging",
            ))
        } else {
            self.emitted = true;
            let chunk = b"partial bytes before disk full";
            let n = chunk.len().min(buf.len());
            buf[..n].copy_from_slice(&chunk[..n]);
            Ok(n)
        }
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn ts07_sigkill_crash_between_every_4_phase_journal_transition_recovers_idempotently() {
    let tmp = TempDir::new().expect("tempdir");
    let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
    let blobs = tmp.path().join("blobs");
    let staging = tmp.path().join("staging");
    let quarantine = tmp.path().join("quarantine");

    // 1. Crash after Phase 1 (`preparing`) -> clean rollback, no blob committed
    let payload_p1 = b"phase-1 payload";
    let spec_p1 = BlobWriteSpec {
        file_id: "f_p1".to_owned(),
        op_type: JournalOpType::CacheHydrate,
        expected_sha256: Some(compute_bytes_sha256(payload_p1)),
        pinned: false,
        dirty: false,
        dirty_base_rev: None,
        hydrated_bitmap: vec![0xFF],
    };
    assert!(
        write_cache_blob_with_crash_point(
            &mut db,
            &blobs,
            &staging,
            &spec_p1,
            &payload_p1[..],
            JournalCrashPoint::AfterPreparing,
        )
        .expect("crash p1")
        .is_none()
    );
    let rep1 = recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("rec 1");
    assert_eq!(rep1.preparing_cleaned, 1);
    assert!(db.get_cache_entry("f_p1").expect("get").is_none());
    assert!(!blob_path_for_file(&blobs, "f_p1").exists());
    assert_eq!(
        recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("rec 1b"),
        RecoveryReport::default()
    );

    // 2. Crash after staging bytes written, BEFORE `staged` commit -> partial `.part` deleted
    let payload_p2 = b"phase-2-pre-staged payload";
    let spec_p2 = BlobWriteSpec {
        file_id: "f_p2".to_owned(),
        op_type: JournalOpType::CacheHydrate,
        expected_sha256: Some(compute_bytes_sha256(payload_p2)),
        pinned: false,
        dirty: false,
        dirty_base_rev: None,
        hydrated_bitmap: vec![0xFF],
    };
    assert!(
        write_cache_blob_with_crash_point(
            &mut db,
            &blobs,
            &staging,
            &spec_p2,
            &payload_p2[..],
            JournalCrashPoint::AfterStagingWriteBeforeStaged,
        )
        .expect("crash p2")
        .is_none()
    );
    let rep2 = recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("rec 2");
    assert_eq!(rep2.preparing_cleaned, 1);
    assert!(db.get_cache_entry("f_p2").expect("get").is_none());
    assert_eq!(fs::read_dir(&staging).expect("read staging").count(), 0);

    // 3. Crash after Phase 2 (`staged`), BEFORE atomic `rename` -> recovery replays rename + DB commit!
    let payload_p3 = b"phase-2-staged-pre-rename payload";
    let sha_p3 = compute_bytes_sha256(payload_p3);
    let spec_p3 = BlobWriteSpec {
        file_id: "f_p3".to_owned(),
        op_type: JournalOpType::CacheHydrate,
        expected_sha256: Some(sha_p3.clone()),
        pinned: false,
        dirty: false,
        dirty_base_rev: None,
        hydrated_bitmap: vec![0xFF],
    };
    assert!(
        write_cache_blob_with_crash_point(
            &mut db,
            &blobs,
            &staging,
            &spec_p3,
            &payload_p3[..],
            JournalCrashPoint::AfterStagedBeforeRename,
        )
        .expect("crash p3")
        .is_none()
    );
    let rep3 = recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("rec 3");
    assert_eq!(rep3.staged_detected, 1);
    assert_eq!(rep3.staged_replayed, 1);
    let entry_p3 = db
        .get_cache_entry("f_p3")
        .expect("get")
        .expect("f_p3 committed");
    assert_eq!(entry_p3.verified_sha256.as_deref(), Some(sha_p3.as_str()));
    assert_eq!(fs::read(&entry_p3.blob_path).expect("read p3"), payload_p3);

    // 4. Crash after atomic `rename` + `fsync(dir)`, BEFORE SQLite WAL commit -> recovery commits SQLite!
    let payload_p4 = b"phase-3-post-rename-pre-commit payload";
    let sha_p4 = compute_bytes_sha256(payload_p4);
    let spec_p4 = BlobWriteSpec {
        file_id: "f_p4".to_owned(),
        op_type: JournalOpType::CacheWriteDirty,
        expected_sha256: Some(sha_p4.clone()),
        pinned: false,
        dirty: true,
        dirty_base_rev: Some("rev-1".to_owned()),
        hydrated_bitmap: vec![0xFF],
    };
    assert!(
        write_cache_blob_with_crash_point(
            &mut db,
            &blobs,
            &staging,
            &spec_p4,
            &payload_p4[..],
            JournalCrashPoint::AfterRenameBeforeCommit,
        )
        .expect("crash p4")
        .is_none()
    );
    let rep4 = recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("rec 4");
    assert_eq!(rep4.staged_detected, 1);
    assert_eq!(rep4.staged_replayed, 1);
    let entry_p4 = db
        .get_cache_entry("f_p4")
        .expect("get")
        .expect("f_p4 committed");
    assert!(entry_p4.dirty);
    assert_eq!(entry_p4.verified_sha256.as_deref(), Some(sha_p4.as_str()));

    // 5. Crash after Phase 3 (`committed`), BEFORE Phase 4 (`cleaning`) -> journal row cleaned!
    let payload_p5 = b"phase-4-post-commit-pre-clean payload";
    let spec_p5 = BlobWriteSpec {
        file_id: "f_p5".to_owned(),
        op_type: JournalOpType::CacheHydrate,
        expected_sha256: Some(compute_bytes_sha256(payload_p5)),
        pinned: true,
        dirty: false,
        dirty_base_rev: None,
        hydrated_bitmap: vec![0xFF],
    };
    assert!(
        write_cache_blob_with_crash_point(
            &mut db,
            &blobs,
            &staging,
            &spec_p5,
            &payload_p5[..],
            JournalCrashPoint::AfterCommitBeforeCleaning,
        )
        .expect("crash p5")
        .is_none()
    );
    let rep5 = recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("rec 5");
    assert_eq!(rep5.committed_cleaned, 1);
    assert!(db.get_cache_entry("f_p5").expect("get").expect("p5").pinned);

    // 6. Crash mid two-phase eviction (`cache_evict`) -> idempotently completes unlink + DB delete!
    let target_p3 = blob_path_for_file(&blobs, "f_p3");
    db.insert_journal_preparing(
        "evict-p3",
        JournalOpType::CacheEvict,
        "f_p3",
        None,
        &target_p3.to_string_lossy(),
        None,
    )
    .expect("insert evict journal");
    db.mark_cache_entry_evicting("f_p3", true)
        .expect("mark evicting");

    let rep6 = recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("rec 6");
    assert_eq!(rep6.cache_evictions_completed, 1);
    assert!(!target_p3.exists());
    assert!(db.get_cache_entry("f_p3").expect("get").is_none());

    // Strict idempotence: second recovery pass is a complete zero-op!
    let rep_idle =
        recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("rec idle");
    assert_eq!(rep_idle, RecoveryReport::default());
    assert_eq!(db.list_journal_entries().expect("journal").len(), 0);
}

#[test]
fn ts09_enospc_write_failure_preserves_existing_blob_and_sqlite_state() {
    let tmp = TempDir::new().expect("tempdir");
    let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
    let blobs = tmp.path().join("blobs");
    let staging = tmp.path().join("staging");
    let quarantine = tmp.path().join("quarantine");

    // Seed intact v1 blob
    let v1 = b"intact version 1 bytes";
    let sha_v1 = compute_bytes_sha256(v1);
    let spec_v1 = BlobWriteSpec {
        file_id: "f_enospc".to_owned(),
        op_type: JournalOpType::CacheHydrate,
        expected_sha256: Some(sha_v1.clone()),
        pinned: true,
        dirty: false,
        dirty_base_rev: None,
        hydrated_bitmap: vec![0xFF],
    };
    let committed =
        write_cache_blob_atomic(&mut db, &blobs, &staging, &spec_v1, &v1[..]).expect("commit v1");
    assert_eq!(committed.verified_sha256.as_deref(), Some(sha_v1.as_str()));

    // Attempt v2 write that hits ENOSPC mid-stream
    let spec_v2 = BlobWriteSpec {
        file_id: "f_enospc".to_owned(),
        op_type: JournalOpType::CacheHydrate,
        expected_sha256: None,
        pinned: true,
        dirty: false,
        dirty_base_rev: None,
        hydrated_bitmap: vec![0xFF],
    };
    let err = write_cache_blob_atomic(
        &mut db,
        &blobs,
        &staging,
        &spec_v2,
        EnospcReader { emitted: false },
    )
    .expect_err("must fail with ENOSPC");
    assert!(err.to_string().contains("ENOSPC"));

    // Existing v1 blob and SQLite row MUST remain 100% intact!
    let still_v1 = db
        .get_cache_entry("f_enospc")
        .expect("get")
        .expect("v1 row intact");
    assert_eq!(still_v1.verified_sha256.as_deref(), Some(sha_v1.as_str()));
    assert_eq!(fs::read(&still_v1.blob_path).expect("read v1"), v1);
    assert_eq!(db.list_journal_entries().expect("journal").len(), 0);
    assert_eq!(
        recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("recover"),
        RecoveryReport::default()
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn ts13_bitflip_corruption_auto_heals_clean_quarantines_dirty_and_halts_missing_dirty() {
    let tmp = TempDir::new().expect("tempdir");
    let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
    let blobs = tmp.path().join("blobs");
    let staging = tmp.path().join("staging");
    let quarantine = tmp.path().join("quarantine");

    // 1. Clean blob bit-flip -> online read auto-heals!
    let clean_bytes = b"clean verified bytes";
    let clean_entry = write_cache_blob_atomic(
        &mut db,
        &blobs,
        &staging,
        &BlobWriteSpec {
            file_id: "f_clean_read".to_owned(),
            op_type: JournalOpType::CacheHydrate,
            expected_sha256: Some(compute_bytes_sha256(clean_bytes)),
            pinned: false,
            dirty: false,
            dirty_base_rev: None,
            hydrated_bitmap: vec![0xFF],
        },
        &clean_bytes[..],
    )
    .expect("write clean");
    // Corrupt 1 byte on disk (bit-rot)
    fs::write(&clean_entry.blob_path, b"Xlean verified bytes").expect("bit-flip clean");
    let check =
        verify_clean_blob_or_auto_heal(&mut db, &quarantine, "f_clean_read").expect("verify clean");
    assert!(matches!(
        check,
        CleanBlobVerification::CorruptAutoHealed { .. }
    ));
    assert!(db.get_cache_entry("f_clean_read").expect("get").is_none());
    assert!(!fs::exists(&clean_entry.blob_path).unwrap_or(true));

    // 2. Clean blob bit-flip caught during boot recovery
    let clean_boot_bytes = b"clean boot check";
    let clean_boot = write_cache_blob_atomic(
        &mut db,
        &blobs,
        &staging,
        &BlobWriteSpec {
            file_id: "f_clean_boot".to_owned(),
            op_type: JournalOpType::CacheHydrate,
            expected_sha256: Some(compute_bytes_sha256(clean_boot_bytes)),
            pinned: false,
            dirty: false,
            dirty_base_rev: None,
            hydrated_bitmap: vec![0xFF],
        },
        &clean_boot_bytes[..],
    )
    .expect("write clean boot");
    fs::write(&clean_boot.blob_path, b"CORRUPTED CLEAN!").expect("corrupt clean boot");

    // 3. Dirty blob bit-flip -> quarantined & upload halted!
    let dirty_bytes = b"precious unsynced user edit";
    let dirty_entry = write_cache_blob_atomic(
        &mut db,
        &blobs,
        &staging,
        &BlobWriteSpec {
            file_id: "f_dirty_corrupt".to_owned(),
            op_type: JournalOpType::CacheWriteDirty,
            expected_sha256: Some(compute_bytes_sha256(dirty_bytes)),
            pinned: false,
            dirty: true,
            dirty_base_rev: Some("rev-7".to_owned()),
            hydrated_bitmap: vec![0xFF],
        },
        &dirty_bytes[..],
    )
    .expect("write dirty");
    fs::write(&dirty_entry.blob_path, b"TRUNCATED DIRTY").expect("corrupt dirty");

    // 4. Dirty entry with MISSING physical blob -> critical incident, NEVER fabricates empty upload!
    let missing_blob_path = blob_path_for_file(&blobs, "f_dirty_missing");
    db.upsert_cache_entry(&CacheEntryRecord {
        file_id: "f_dirty_missing".to_owned(),
        blob_path: missing_blob_path.to_string_lossy().into_owned(),
        size_bytes: 128,
        hydrated_bitmap: vec![0xFF],
        pinned: false,
        dirty: true,
        evicting: false,
        dirty_base_rev: Some("rev-9".to_owned()),
        last_accessed_at: 1_765_000_000,
        verified_sha256: Some("abc123".to_owned()),
    })
    .expect("seed missing dirty");

    // 5. Orphan physical blobs: 1 clean (known in remote_nodes) + 1 unknown (quarantined!)
    let known_clean_orphan = b"known remote clean blob";
    let known_clean_sha = compute_bytes_sha256(known_clean_orphan);
    db.upsert_remote_node(&RemoteNodeRecord {
        file_id: clonedrive_core::FileId::new("f_remote_known").expect("file_id"),
        drive_id: clonedrive_core::DriveId::my_drive(),
        parent_id: Some(clonedrive_core::FileId::new("root").expect("root")),
        name: "known.bin".to_owned(),
        mime_type: "application/octet-stream".to_owned(),
        size_bytes: known_clean_orphan.len() as u64,
        md5_checksum: None,
        sha256_checksum: Some(known_clean_sha),
        head_revision_id: Some("rev-1".to_owned()),
        version: 1,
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
        updated_at: 1_765_000_000,
    })
    .expect("seed remote node");
    let clean_orphan_path = blobs.join("orphan_clean.blob");
    let dirty_orphan_path = blobs.join("orphan_unknown.blob");
    fs::write(&clean_orphan_path, known_clean_orphan).expect("write clean orphan");
    fs::write(&dirty_orphan_path, b"uncommitted mystery user bytes").expect("write dirty orphan");

    // 6. Orphan staging file vs active resumable transfer `.part`
    let orphan_part = staging.join("abandoned.part");
    let active_part = staging.join("resumable-job-1.part");
    fs::write(&orphan_part, b"junk").expect("orphan part");
    fs::write(&active_part, b"resumable").expect("active part");
    db.insert_transfer_job(&TransferJobRecord {
        job_id: clonedrive_core::JobId::new(),
        direction: TransferDirection::Download,
        file_id: "f_dl".to_owned(),
        local_path: active_part.to_string_lossy().into_owned(),
        remote_parent_id: None,
        remote_name: Some("dl.bin".to_owned()),
        mime_type: None,
        is_workspace_doc: false,
        acknowledge_abuse: false,
        total_bytes: 1024,
        transferred_bytes: 9,
        chunk_size: 256 * 1024,
        resumable_session_uri: None,
        expected_sha256: None,
        expected_md5: None,
        priority: TransferPriority::Interactive,
        state: TransferJobState::Paused,
        attempt_count: 0,
        next_retry_at: None,
        last_error: None,
        created_at: 1_765_000_000,
        updated_at: 1_765_000_000,
    })
    .expect("seed resumable job");

    // Run mandatory boot-time recovery!
    let report =
        recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("boot recovery");
    assert_eq!(report.clean_corrupted_healed, 1);
    assert_eq!(report.dirty_corrupted_quarantined, 1);
    assert_eq!(report.missing_dirty_incidents, 1);
    assert_eq!(report.orphan_clean_removed, 1);
    assert_eq!(report.orphan_dirty_quarantined, 1);
    assert_eq!(report.orphan_staging_cleaned, 1);

    assert!(!orphan_part.exists());
    assert!(
        active_part.exists(),
        "resumable transfer .part MUST be preserved"
    );
    assert!(!clean_orphan_path.exists());
    assert!(!dirty_orphan_path.exists());
    assert_eq!(
        fs::read_dir(&quarantine).expect("read quarantine").count(),
        2,
        "both corrupt dirty blob and unknown orphan blob must be preserved in quarantine/"
    );

    let incidents = db.list_conflicts(true).expect("list incidents");
    assert!(
        incidents
            .iter()
            .any(|c| c.reason == "corrupt_dirty_cache_blob")
    );
    assert!(
        incidents
            .iter()
            .any(|c| c.reason == "missing_dirty_cache_blob")
    );
    assert!(
        incidents
            .iter()
            .any(|c| c.reason == "orphan_dirty_cache_blob")
    );

    // Pre-upload check on missing dirty entry also halts safely if invoked directly
    let dirty_direct = write_cache_blob_atomic(
        &mut db,
        &blobs,
        &staging,
        &BlobWriteSpec {
            file_id: "f_direct_dirty".to_owned(),
            op_type: JournalOpType::CacheWriteDirty,
            expected_sha256: Some(compute_bytes_sha256(b"direct edit")),
            pinned: false,
            dirty: true,
            dirty_base_rev: None,
            hydrated_bitmap: vec![0xFF],
        },
        &b"direct edit"[..],
    )
    .expect("direct dirty");
    fs::remove_file(&dirty_direct.blob_path).expect("remove direct dirty blob");
    assert_eq!(
        verify_dirty_blob_before_upload(&mut db, &quarantine, "f_direct_dirty").expect("check"),
        DirtyBlobCheck::MissingHalted
    );

    // Strictly idempotent second recovery pass!
    let second =
        recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("second pass");
    assert_eq!(second, RecoveryReport::default());
}

#[test]
fn perf10_recovers_100_unfinished_journal_entries_under_3_seconds() {
    let tmp = TempDir::new().expect("tempdir");
    let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
    let blobs = tmp.path().join("blobs");
    let staging = tmp.path().join("staging");
    let quarantine = tmp.path().join("quarantine");
    fs::create_dir_all(&blobs).expect("blobs");
    fs::create_dir_all(&staging).expect("staging");

    for i in 0..100 {
        let fid = format!("perf10_file_{i:03}");
        let payload = format!("payload-{i:03}").into_bytes();
        let sha = compute_bytes_sha256(&payload);
        let stage_path = staging.join(format!("op-{i:03}.part"));
        let target_path = blob_path_for_file(&blobs, &fid);

        match i % 4 {
            0 => {
                fs::write(&stage_path, &payload).expect("write part");
                db.insert_journal_preparing(
                    &format!("op-{i:03}"),
                    JournalOpType::CacheHydrate,
                    &fid,
                    Some(&stage_path.to_string_lossy()),
                    &target_path.to_string_lossy(),
                    Some(&sha),
                )
                .expect("preparing");
            }
            1 => {
                fs::write(&stage_path, &payload).expect("write staged part");
                db.insert_journal_preparing(
                    &format!("op-{i:03}"),
                    JournalOpType::CacheHydrate,
                    &fid,
                    Some(&stage_path.to_string_lossy()),
                    &target_path.to_string_lossy(),
                    Some(&sha),
                )
                .expect("preparing");
                db.update_journal_state(&format!("op-{i:03}"), JournalState::Staged)
                    .expect("staged");
            }
            2 => {
                fs::write(&target_path, &payload).expect("write post-rename target");
                db.insert_journal_preparing(
                    &format!("op-{i:03}"),
                    JournalOpType::CacheHydrate,
                    &fid,
                    Some(&stage_path.to_string_lossy()),
                    &target_path.to_string_lossy(),
                    Some(&sha),
                )
                .expect("preparing");
                db.update_journal_state(&format!("op-{i:03}"), JournalState::Staged)
                    .expect("staged");
            }
            _ => {
                fs::write(&target_path, &payload).expect("write evict target");
                db.insert_journal_preparing(
                    &format!("op-{i:03}"),
                    JournalOpType::CacheEvict,
                    &fid,
                    None,
                    &target_path.to_string_lossy(),
                    None,
                )
                .expect("evict");
            }
        }
    }

    let started = Instant::now();
    let report =
        recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("perf10 recover");
    let elapsed = started.elapsed();

    assert_eq!(report.preparing_cleaned, 25);
    assert_eq!(report.staged_replayed, 50);
    assert_eq!(report.cache_evictions_completed, 25);
    assert!(
        elapsed < Duration::from_secs(3),
        "PERF-10 requires <= 3.0s recovery for 100 entries, took {elapsed:?}"
    );
    assert_eq!(
        recover_storage_state_full(&mut db, &blobs, &staging, &quarantine).expect("idempotent"),
        RecoveryReport::default()
    );
}
