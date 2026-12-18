use clonedrive_storage::{AccountStateDb, TransferJobState, TransferPriority};
use clonedrive_transfer_engine::{
    AtomicStagingWriter, ChecksumExpectation, StagingFaultPoint, TransferError,
    hash_file_streaming, new_download_job, new_upload_job, recover_transfer_queue_on_boot,
};
use std::fs;
use tempfile::TempDir;

#[test]
fn ts07_crash_before_and_after_rename_recovers_cleanly_and_idempotently() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("state.sqlite");
    let staging_dir = tmp.path().join("staging");
    let quarantine_dir = tmp.path().join("quarantine");
    fs::create_dir_all(&staging_dir).expect("staging");

    let payload = b"critical-sync-file-bytes-v2";
    let ref_file = tmp.path().join("ref.bin");
    fs::write(&ref_file, payload).expect("write ref");
    let digests = hash_file_streaming(&ref_file).expect("hash ref");

    let mut db = AccountStateDb::open(&db_path).expect("open db");

    // Case A: Crash after Phase 2 (`staged`) BEFORE atomic `rename`
    let target_a = tmp.path().join("target_a.bin");
    let mut writer_a = AtomicStagingWriter::open_or_resume(
        &mut db,
        "file_a",
        &target_a,
        None,
        Some(&digests.sha256_hex),
    )
    .expect("open writer_a")
    .with_fault_point(StagingFaultPoint::CrashAfterStagedBeforeRename);
    writer_a.write_chunk(payload).expect("write_a");
    let part_a = writer_a.part_path().to_path_buf();
    let res_a = writer_a.commit(
        &mut db,
        &ChecksumExpectation::Binary {
            expected_sha256: Some(digests.sha256_hex.clone()),
            expected_md5: Some(digests.md5_hex.clone()),
        },
        &quarantine_dir,
    );
    assert!(matches!(res_a, Err(TransferError::Cancelled)));
    assert!(part_a.exists());
    assert!(!target_a.exists());

    // Case B: Crash AFTER atomic `rename` and BEFORE SQLite WAL commit
    let target_b = tmp.path().join("target_b.bin");
    let mut writer_b = AtomicStagingWriter::open_or_resume(
        &mut db,
        "file_b",
        &target_b,
        None,
        Some(&digests.sha256_hex),
    )
    .expect("open writer_b")
    .with_fault_point(StagingFaultPoint::CrashAfterRenameBeforeWalCommit);
    writer_b.write_chunk(payload).expect("write_b");
    let res_b = writer_b.commit(
        &mut db,
        &ChecksumExpectation::Binary {
            expected_sha256: Some(digests.sha256_hex.clone()),
            expected_md5: Some(digests.md5_hex.clone()),
        },
        &quarantine_dir,
    );
    assert!(matches!(res_b, Err(TransferError::Cancelled)));
    assert!(target_b.exists());
    drop(db);

    // Simulated daemon restart: recover_transfer_queue_on_boot replays both entries atomically!
    let mut reopened = AccountStateDb::open(&db_path).expect("reopen db");
    let recovery = recover_transfer_queue_on_boot(&mut reopened, &staging_dir).expect("recover");
    assert_eq!(recovery.storage_journal.staged_detected, 2);
    assert_eq!(recovery.storage_journal.staged_replayed, 2);
    assert_eq!(recovery.storage_journal.staged_rolled_back, 0);
    assert_eq!(fs::read(&target_a).expect("read a"), payload);
    assert_eq!(fs::read(&target_b).expect("read b"), payload);
    assert!(!part_a.exists());

    // Idempotent second pass does zero work
    let second = recover_transfer_queue_on_boot(&mut reopened, &staging_dir).expect("recover 2");
    assert_eq!(second.storage_journal.staged_detected, 0);
    assert_eq!(second.jobs_requeued, 0);
}

#[test]
fn ts09_enospc_pauses_queue_without_corrupting_db_or_existing_target() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("state.sqlite");
    let staging_dir = tmp.path().join("staging");
    fs::create_dir_all(&staging_dir).expect("staging");

    let target = tmp.path().join("important.docx");
    fs::write(&target, b"existing-good-version").expect("seed existing");

    let mut db = AccountStateDb::open(&db_path).expect("open db");
    let job = new_download_job(
        "file_enospc",
        target.display().to_string(),
        1024,
        None,
        None,
        Some("important.docx".to_owned()),
        Some("application/octet-stream".to_owned()),
        false,
        false,
        TransferPriority::Interactive,
    );
    db.insert_transfer_job(&job).expect("insert job");
    let _claimed = db.claim_next_queued_job(i64::MAX).expect("claim");

    let mut writer =
        AtomicStagingWriter::open_or_resume(&mut db, "file_enospc", &target, None, None)
            .expect("open writer")
            .with_fault_point(StagingFaultPoint::InjectEnospcOnWrite);
    let err = writer
        .write_chunk(b"incoming-bytes")
        .expect_err("must surface ENOSPC");
    assert!(err.is_no_space());

    // Pause entire queue cleanly on ENOSPC and abort staging without touching target
    writer.abort(&mut db, false).expect("abort");
    let paused = db
        .pause_all_open_transfers("ENOSPC: local disk full")
        .expect("pause queue");
    assert_eq!(paused, 1);

    // Existing target file MUST remain intact & untruncated
    assert_eq!(
        fs::read(&target).expect("read target"),
        b"existing-good-version"
    );

    // SQLite WAL integrity check MUST pass
    let integrity: String = db
        .connection()
        .pragma_query_value(None, "integrity_check", |r| r.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");
    assert_eq!(
        db.get_transfer_job(job.job_id)
            .expect("get")
            .expect("exists")
            .state,
        TransferJobState::Paused
    );
}

#[test]
fn checksum_mismatch_quarantines_corrupt_download_and_workspace_export_skips_server_hash() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("state.sqlite");
    let quarantine_dir = tmp.path().join("quarantine");

    let target = tmp.path().join("binary.bin");
    fs::write(&target, b"original-clean-data").expect("seed");

    let mut db = AccountStateDb::open(&db_path).expect("open db");

    // 1. SHA-256 mismatch -> quarantined, original untouched
    let mut writer = AtomicStagingWriter::open_or_resume(
        &mut db,
        "bin_corrupt_sha",
        &target,
        None,
        Some("0000000000000000000000000000000000000000000000000000000000000000"),
    )
    .expect("open");
    writer.write_chunk(b"tampered-bytes").expect("write");
    let err = writer
        .commit(
            &mut db,
            &ChecksumExpectation::Binary {
                expected_sha256: Some(
                    "0000000000000000000000000000000000000000000000000000000000000000".to_owned(),
                ),
                expected_md5: None,
            },
            &quarantine_dir,
        )
        .expect_err("must reject SHA-256 mismatch");
    match err {
        TransferError::ChecksumMismatch {
            algorithm,
            quarantine_path,
            ..
        } => {
            assert_eq!(algorithm, "SHA-256");
            assert!(quarantine_path.is_file());
            assert_eq!(fs::read(&quarantine_path).expect("q"), b"tampered-bytes");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(
        fs::read(&target).expect("original intact"),
        b"original-clean-data"
    );

    // 2. MD5 mismatch -> quarantined too
    let mut writer_md5 =
        AtomicStagingWriter::open_or_resume(&mut db, "bin_corrupt_md5", &target, None, None)
            .expect("open md5");
    writer_md5.write_chunk(b"bad-md5-bytes").expect("write");
    let err_md5 = writer_md5
        .commit(
            &mut db,
            &ChecksumExpectation::Binary {
                expected_sha256: None,
                expected_md5: Some("ffffffffffffffffffffffffffffffff".to_owned()),
            },
            &quarantine_dir,
        )
        .expect_err("must reject MD5 mismatch");
    assert!(matches!(
        err_md5,
        TransferError::ChecksumMismatch {
            algorithm: "MD5",
            ..
        }
    ));

    // 3. Google Workspace export explicitly declares WorkspaceNoServerChecksum (`XFER-08`)
    let ws_target = tmp.path().join("doc.pdf");
    let mut ws_writer =
        AtomicStagingWriter::open_or_resume(&mut db, "ws_doc_1", &ws_target, None, None)
            .expect("open ws");
    ws_writer
        .write_chunk(b"%PDF-1.7-exported")
        .expect("write ws");
    let ws_hashes = ws_writer
        .commit(
            &mut db,
            &ChecksumExpectation::WorkspaceNoServerChecksum,
            &quarantine_dir,
        )
        .expect("workspace export commits cleanly");
    assert_eq!(ws_hashes.bytes_hashed, 17);
    assert_eq!(fs::read(&ws_target).expect("ws read"), b"%PDF-1.7-exported");
}

#[test]
fn perf10_recovers_100_interrupted_active_jobs_well_under_3_seconds() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("state.sqlite");
    let staging_dir = tmp.path().join("staging");
    fs::create_dir_all(&staging_dir).expect("staging");

    let mut db = AccountStateDb::open(&db_path).expect("open db");
    for idx in 0..100 {
        let mut job = new_upload_job(
            format!("/tmp/file-{idx:03}.bin"),
            Some("root".to_owned()),
            format!("file-{idx:03}.bin"),
            "application/octet-stream",
            None,
            10 * 1024 * 1024,
            8 * 1024 * 1024,
            if idx % 4 == 0 {
                TransferPriority::FuseOnDemand
            } else {
                TransferPriority::MirrorSync
            },
        );
        job.state = TransferJobState::Active;
        job.transferred_bytes = 2 * 1024 * 1024;
        job.resumable_session_uri =
            Some(format!("https://www.googleapis.com/upload/session/{idx}"));
        db.insert_transfer_job(&job).expect("insert active job");
    }
    drop(db);

    let mut reopened = AccountStateDb::open(&db_path).expect("reopen");
    let report = recover_transfer_queue_on_boot(&mut reopened, &staging_dir).expect("recover");
    assert_eq!(report.jobs_requeued, 100);
    assert!(
        report.elapsed_ms <= 3_000,
        "PERF-10 violated: recovery took {} ms (> 3000 ms)",
        report.elapsed_ms
    );

    // Priority ordering verified: FuseOnDemand (40) claimed before MirrorSync (20)
    let first = reopened
        .claim_next_queued_job(i64::MAX)
        .expect("claim")
        .expect("some job");
    assert_eq!(first.priority, TransferPriority::FuseOnDemand);
    assert_eq!(first.transferred_bytes, 2 * 1024 * 1024);
    assert!(first.resumable_session_uri.is_some());
}

#[test]
fn queue_prefers_short_downloads_without_starving_older_jobs_or_bypassing_priority() {
    let tmp = TempDir::new().unwrap();
    let mut db = AccountStateDb::open(&tmp.path().join("priority.sqlite")).unwrap();
    for (id, size, created, priority) in [
        ("large", 9_000_000, 91, TransferPriority::MirrorSync),
        ("small", 1024, 92, TransferPriority::MirrorSync),
        ("older", 9_000_000, 60, TransferPriority::MirrorSync),
        ("manual", 9_000_000, 99, TransferPriority::Interactive),
    ] {
        let mut job =
            new_download_job(id, id, size, None, None, None, None, false, false, priority);
        job.created_at = created;
        db.insert_transfer_job(&job).unwrap();
    }
    for id in ["manual", "older", "small", "large"] {
        assert_eq!(db.claim_next_queued_job(100).unwrap().unwrap().file_id, id);
    }
}

#[test]
fn mirror_resume_stays_with_reconciler_and_respects_user_pause() {
    let tmp = TempDir::new().unwrap();
    let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).unwrap();
    let mut job = new_upload_job(
        "/mirror/test",
        Some("root".into()),
        "test",
        "text/plain",
        None,
        1024,
        262_144,
        TransferPriority::MirrorSync,
    );
    job.expected_sha256 = Some("a".repeat(64));
    let saved = db.claim_sync_upload(job.clone()).unwrap().unwrap();
    db.update_transfer_progress(saved.job_id, 512, 1024, Some("test-session"))
        .unwrap();
    assert_eq!(db.recover_interrupted_transfer_jobs().unwrap(), 1);
    assert!(db.claim_next_queued_job(i64::MAX).unwrap().is_none());
    job.job_id = clonedrive_core::JobId::new();
    let resumed = db.claim_sync_upload(job.clone()).unwrap().unwrap();
    assert_eq!(resumed.job_id, saved.job_id);
    assert_eq!(resumed.transferred_bytes, 512);
    assert_eq!(
        resumed.resumable_session_uri.as_deref(),
        Some("test-session")
    );
    db.pause_all_open_transfers("user").unwrap();
    assert!(db.claim_sync_upload(job.clone()).unwrap().is_none());
    db.resume_all_paused_transfers().unwrap();
    job.expected_sha256 = Some("b".repeat(64));
    let changed = db.claim_sync_upload(job).unwrap().unwrap();
    assert_ne!(changed.job_id, saved.job_id);
    assert!(changed.resumable_session_uri.is_none());
    assert_eq!(
        db.get_transfer_job(saved.job_id).unwrap().unwrap().state,
        TransferJobState::Cancelled
    );
}
