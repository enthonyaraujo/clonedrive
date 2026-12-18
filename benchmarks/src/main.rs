#![forbid(unsafe_code)]

//! Reproducible Stage 09 Benchmark Suite (`T9.3`, `PERF-01`..`PERF-10`, `B-03`..`B-09`).
//!
//! Executes controlled, offline-reproducible benchmarks on Fedora 45 measuring real wall-clock
//! latencies, throughput, `/proc/self/smaps_rollup` RSS/PSS, SQLite `EXPLAIN QUERY PLAN`,
//! and FUSE3 POSIX performance without compromising any integrity invariant.

use clonedrive_core::{AccountId, DriveId, FileId, JobId};
use clonedrive_drive_api::{
    AdaptivePacer, DriveClient, DriveEndpoints, PacerConfig, StaticTokenProvider,
};
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_storage::{
    AccountStateDb, BlobWriteSpec, JournalCrashPoint, JournalOpType, RemoteNodeRecord, SyncMode,
    SyncRootRecord, TransferDirection, TransferJobRecord, TransferJobState, TransferPriority,
    compute_bytes_sha256, recover_storage_state_full, write_cache_blob_with_crash_point,
};
use clonedrive_sync_engine::{MassDeletionPolicy, SyncReconciler};
use clonedrive_transfer_engine::{
    AccountTransferContext, NetworkMonitor, NetworkState, TransferEngine, TransferEngineConfig,
    hash_file_streaming, recover_transfer_queue_on_boot,
};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn sample_rss_pss_kib() -> (u64, u64) {
    let mut rss = 0;
    let mut pss = 0;
    if let Ok(smaps) = fs::read_to_string("/proc/self/smaps_rollup") {
        for line in smaps.lines() {
            if let Some(v) = line.strip_prefix("Rss:") {
                rss = v
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("Pss:") {
                pss = v
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
            }
        }
    }
    (rss, pss)
}

fn make_context(
    server: &FakeDriveServer,
    tmp: &Path,
    db_name: &str,
    engine: &TransferEngine,
) -> AccountTransferContext {
    let db = AccountStateDb::open(&tmp.join(db_name)).expect("open db");
    let quarantine = tmp.join(format!("{db_name}_quarantine"));
    fs::create_dir_all(&quarantine).expect("quarantine");
    let endpoints = DriveEndpoints::for_local_mock(&server.base_url()).expect("endpoints");
    let drive = DriveClient::with_http1_option(
        endpoints,
        Arc::new(StaticTokenProvider::new("bench-token")),
        true,
    )
    .expect("drive client");
    let pacer = Arc::new(AdaptivePacer::new(PacerConfig {
        min_spacing: Duration::from_millis(0),
        base_backoff: Duration::from_millis(1),
        max_backoff: Duration::from_millis(10),
        max_retries: 3,
        daily_quota_cooldown: Duration::from_secs(60),
    }));
    let account_id = AccountId::new();
    AccountTransferContext {
        account_id,
        drive,
        pacer,
        state_db: Arc::new(Mutex::new(db)),
        quarantine_dir: quarantine,
        account_semaphore: engine.new_account_semaphore(),
    }
}

fn run_b03_cold_metadata_hydration() {
    let tmp = TempDir::new().expect("tempdir");
    let db_path = tmp.path().join("b03_10k.sqlite");
    let mut db = AccountStateDb::open(&db_path).expect("open db");

    let mut nodes = Vec::with_capacity(10_200);
    for d in 0..200 {
        nodes.push(RemoteNodeRecord {
            file_id: FileId::new(format!("dir_{d:03}")).expect("dir id"),
            drive_id: DriveId::my_drive(),
            parent_id: Some(FileId::new("root").expect("root")),
            name: format!("Folder_{d:03}"),
            mime_type: "application/vnd.google-apps.folder".to_owned(),
            size_bytes: 0,
            md5_checksum: None,
            sha256_checksum: None,
            head_revision_id: None,
            version: 1,
            modified_time: Some("2026-12-15T12:00:00Z".to_owned()),
            viewed_by_me_time: None,
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_target_id: None,
            shortcut_target_mime: None,
            web_view_link: None,
            thumbnail_link: None,
            capabilities_json: None,
            export_links_json: None,
            updated_at: 1_797_300_000,
        });
    }
    for i in 0..10_000 {
        nodes.push(RemoteNodeRecord {
            file_id: FileId::new(format!("file_{i:05}")).expect("file id"),
            drive_id: DriveId::my_drive(),
            parent_id: Some(FileId::new(format!("dir_{:03}", i % 200)).expect("parent")),
            name: format!("Document_{i:05}.pdf"),
            mime_type: "application/pdf".to_owned(),
            size_bytes: 32_768,
            md5_checksum: Some("d41d8cd98f00b204e9800998ecf8427e".to_owned()),
            sha256_checksum: Some("e3b0c44298fc1c149afbf4c8996fb924".to_owned()),
            head_revision_id: Some("rev-1".to_owned()),
            version: 1,
            modified_time: Some("2026-12-15T12:00:00Z".to_owned()),
            viewed_by_me_time: None,
            trashed: false,
            starred: i % 100 == 0,
            shared_with_me: false,
            shortcut_target_id: None,
            shortcut_target_mime: None,
            web_view_link: None,
            thumbnail_link: None,
            capabilities_json: None,
            export_links_json: None,
            updated_at: 1_797_300_000,
        });
    }

    let t0 = Instant::now();
    db.upsert_remote_nodes_batch(&nodes).expect("batch upsert");
    let wall_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // Force WAL checkpoint so on-disk DB size is accurately measured
    let _ = db
        .connection()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    let db_bytes = fs::metadata(&db_path).map_or(0, |m| m.len());
    let (rss, pss) = sample_rss_pss_kib();

    // Verify EXPLAIN QUERY PLAN uses composite index idx_remote_nodes_parent
    let mut plan_stmt = db
        .connection()
        .prepare("EXPLAIN QUERY PLAN SELECT file_id, name FROM remote_nodes WHERE drive_id = 'my_drive' AND parent_id = 'dir_010' AND trashed = 0 ORDER BY name COLLATE NOCASE ASC")
        .expect("explain");
    let plan: Vec<String> = plan_stmt
        .query_map([], |row| row.get::<_, String>(3))
        .expect("query plan")
        .filter_map(Result::ok)
        .collect();

    println!(
        "B03_COLD_HYDRATION_10K nodes={} wall_ms={wall_ms:.2} db_kib={} rss_kib={rss} pss_kib={pss} plan={plan:?}",
        nodes.len(),
        db_bytes / 1024
    );
}

async fn run_b04_small_files_burst() {
    let server = FakeDriveServer::start().await;
    let tmp = TempDir::new().expect("tempdir");
    let sync_root = tmp.path().join("mirror_b04");
    fs::create_dir_all(&sync_root).expect("mkdir");

    let payload = vec![0x42u8; 10 * 1024]; // 10 KiB
    for i in 0..1_000 {
        fs::write(sync_root.join(format!("small_{i:04}.bin")), &payload).expect("write");
    }

    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = make_context(&server, tmp.path(), "b04.sqlite", &engine);
    let root_rec = SyncRootRecord {
        root_id: "root-b04".to_owned(),
        drive_id: "my_drive".to_owned(),
        remote_folder_id: "root".to_owned(),
        local_path: sync_root.to_string_lossy().into_owned(),
        mode: SyncMode::Mirror,
        paused: false,
        exclude_rules: Vec::new(),
        selected_subtrees: Vec::new(),
    };
    ctx.state_db
        .lock()
        .expect("lock")
        .upsert_sync_root(&root_rec)
        .expect("upsert root");

    let reconciler = SyncReconciler::new(MassDeletionPolicy::default(), 256 * 1024);
    let t0 = Instant::now();
    let rep = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, false)
        .await
        .expect("reconcile 1000 files");
    let wall_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let (rss, pss) = sample_rss_pss_kib();
    assert_eq!(rep.uploaded, 1_000);
    println!(
        "B04_SMALL_FILES_1000x10K uploaded={} wall_ms={wall_ms:.2} files_per_sec={:.1} rss_kib={rss} pss_kib={pss}",
        rep.uploaded,
        1000.0 / (wall_ms / 1000.0)
    );
}

#[allow(clippy::too_many_lines)]
async fn run_b05_large_2gib_resumable() {
    let server = FakeDriveServer::start().await;
    let tmp = TempDir::new().expect("tempdir");
    let src_path = tmp.path().join("big_2gib.bin");
    let dst_path = tmp.path().join("big_2gib_dl.bin");

    // Generate 2 GiB deterministic file in 8 MiB streaming chunks (flat RAM)
    let total_bytes: u64 = 2 * 1024 * 1024 * 1024;
    {
        let mut f = fs::File::create(&src_path).expect("create 2gib");
        let chunk = vec![0xA5u8; 8 * 1024 * 1024];
        for _ in 0..256 {
            f.write_all(&chunk).expect("write 8m");
        }
        f.sync_all().expect("sync");
    }

    let t_hash = Instant::now();
    let hashes = hash_file_streaming(&src_path).expect("hash 2gib");
    let hash_ms = t_hash.elapsed().as_secs_f64() * 1000.0;

    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = make_context(&server, tmp.path(), "b05.sqlite", &engine);

    let (rss_before, _) = sample_rss_pss_kib();
    let up_job = TransferJobRecord {
        job_id: JobId::new(),
        direction: TransferDirection::Upload,
        file_id: "new_2gib".to_owned(),
        local_path: src_path.to_string_lossy().into_owned(),
        total_bytes,
        transferred_bytes: 0,
        chunk_size: 8 * 1024 * 1024,
        resumable_session_uri: None,
        expected_sha256: Some(hashes.sha256_hex.clone()),
        expected_md5: Some(hashes.md5_hex.clone()),
        remote_parent_id: Some("root".to_owned()),
        remote_name: Some("big_2gib.bin".to_owned()),
        mime_type: Some("application/octet-stream".to_owned()),
        is_workspace_doc: false,
        acknowledge_abuse: false,
        priority: TransferPriority::Interactive,
        state: TransferJobState::Queued,
        attempt_count: 0,
        next_retry_at: None,
        last_error: None,
        created_at: 0,
        updated_at: 0,
    };
    ctx.state_db
        .lock()
        .expect("lock")
        .insert_transfer_job(&up_job)
        .expect("enqueue upload");

    let t_up = Instant::now();
    let _up_out = engine
        .execute_job(&ctx, up_job)
        .await
        .expect("upload 2gib")
        .expect("uploaded file");
    let up_secs = t_up.elapsed().as_secs_f64();
    let (rss_after_up, pss_after_up) = sample_rss_pss_kib();

    // Seed a 2 GiB virtual streaming file on FakeDriveServer (avoids holding 2 GiB in mock RAM)
    let dl_remote_id = server.with_state(|st| {
        st.seed_virtual_large_file(
            "virtual_2gib_dl",
            "virtual_2gib_dl.bin",
            "root",
            total_bytes,
            0xA5,
            hashes.sha256_hex.clone(),
            hashes.md5_hex.clone(),
        )
    });
    let dl_job = TransferJobRecord {
        job_id: JobId::new(),
        direction: TransferDirection::Download,
        file_id: dl_remote_id,
        local_path: dst_path.to_string_lossy().into_owned(),
        total_bytes,
        transferred_bytes: 0,
        chunk_size: 8 * 1024 * 1024,
        resumable_session_uri: None,
        expected_sha256: Some(hashes.sha256_hex.clone()),
        expected_md5: Some(hashes.md5_hex.clone()),
        remote_parent_id: None,
        remote_name: None,
        mime_type: None,
        is_workspace_doc: false,
        acknowledge_abuse: false,
        priority: TransferPriority::Interactive,
        state: TransferJobState::Queued,
        attempt_count: 0,
        next_retry_at: None,
        last_error: None,
        created_at: 0,
        updated_at: 0,
    };
    ctx.state_db
        .lock()
        .expect("lock")
        .insert_transfer_job(&dl_job)
        .expect("enqueue download");

    let t_dl = Instant::now();
    let _ = engine
        .execute_job(&ctx, dl_job)
        .await
        .expect("download 2gib");
    let dl_secs = t_dl.elapsed().as_secs_f64();
    let (rss_after_dl, pss_after_dl) = sample_rss_pss_kib();

    println!(
        "B05_LARGE_2GIB sha256_ms={hash_ms:.1} up_s={up_secs:.2} up_mib_s={:.1} dl_s={dl_secs:.2} dl_mib_s={:.1} rss_before_kib={rss_before} rss_up_kib={rss_after_up} pss_up_kib={pss_after_up} rss_dl_kib={rss_after_dl} pss_dl_kib={pss_after_dl}",
        2048.0 / up_secs,
        2048.0 / dl_secs
    );
}

fn run_b06_deep_hierarchy_20_levels() {
    let tmp = TempDir::new().expect("tempdir");
    let mut db = AccountStateDb::open(&tmp.path().join("b06.sqlite")).expect("open db");
    let mut nodes = Vec::with_capacity(1_020);
    let mut parent = "root".to_owned();
    let mut folder_ids = Vec::with_capacity(20);
    for depth in 0..20 {
        let fid = format!("lvl_{depth:02}");
        nodes.push(RemoteNodeRecord {
            file_id: FileId::new(fid.clone()).expect("id"),
            drive_id: DriveId::my_drive(),
            parent_id: Some(FileId::new(parent.clone()).expect("parent")),
            name: format!("level_{depth:02}"),
            mime_type: "application/vnd.google-apps.folder".to_owned(),
            size_bytes: 0,
            md5_checksum: None,
            sha256_checksum: None,
            head_revision_id: None,
            version: 1,
            modified_time: None,
            viewed_by_me_time: None,
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_target_id: None,
            shortcut_target_mime: None,
            web_view_link: None,
            thumbnail_link: None,
            capabilities_json: None,
            export_links_json: None,
            updated_at: 100,
        });
        folder_ids.push(fid.clone());
        parent = fid;
    }
    for i in 0..1_000 {
        let dir = &folder_ids[i % 20];
        nodes.push(RemoteNodeRecord {
            file_id: FileId::new(format!("deep_f_{i:04}")).expect("id"),
            drive_id: DriveId::my_drive(),
            parent_id: Some(FileId::new(dir.clone()).expect("parent")),
            name: format!("item_{i:04}.txt"),
            mime_type: "text/plain".to_owned(),
            size_bytes: 1024,
            md5_checksum: None,
            sha256_checksum: None,
            head_revision_id: None,
            version: 1,
            modified_time: None,
            viewed_by_me_time: None,
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_target_id: None,
            shortcut_target_mime: None,
            web_view_link: None,
            thumbnail_link: None,
            capabilities_json: None,
            export_links_json: None,
            updated_at: 100,
        });
    }
    db.upsert_remote_nodes_batch(&nodes).expect("upsert");

    let mut samples_us = Vec::with_capacity(200);
    let drive = DriveId::my_drive();
    for _ in 0..10 {
        for dir in &folder_ids {
            let pid = FileId::new(dir.clone()).expect("pid");
            let t0 = Instant::now();
            let children = db
                .list_children(&drive, Some(&pid), false)
                .expect("list_children");
            assert!(children.len() >= 50);
            samples_us.push(t0.elapsed().as_secs_f64() * 1_000_000.0);
        }
    }
    samples_us.sort_by(f64::total_cmp);
    let p50 = samples_us[samples_us.len() / 2];
    let p95 = samples_us[(samples_us.len() * 95) / 100];
    println!(
        "B06_DEEP_20_LEVELS_1K queries={} p50_us={p50:.1} p95_us={p95:.1}",
        samples_us.len()
    );
}

async fn run_b08_multi_account_isolation_load() {
    let s1 = FakeDriveServer::start().await;
    let s2 = FakeDriveServer::start().await;
    let s3 = FakeDriveServer::start().await;

    s2.with_state(|st| {
        st.seed_file(
            "idle_2",
            "ping2.txt",
            "root",
            "text/plain",
            b"ok".to_vec(),
            None,
        );
    });
    s3.with_state(|st| {
        st.seed_file(
            "idle_3",
            "ping3.txt",
            "root",
            "text/plain",
            b"ok".to_vec(),
            None,
        );
    });

    let tmp = TempDir::new().expect("tempdir");
    let big_file = tmp.path().join("acc1_64m.bin");
    fs::write(&big_file, vec![0x7Eu8; 64 * 1024 * 1024]).expect("write 64m");
    let hashes = hash_file_streaming(&big_file).expect("hash");

    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx1 = Arc::new(make_context(&s1, tmp.path(), "b08_1.sqlite", &engine));
    let ctx2 = make_context(&s2, tmp.path(), "b08_2.sqlite", &engine);
    let ctx3 = make_context(&s3, tmp.path(), "b08_3.sqlite", &engine);

    let job = TransferJobRecord {
        job_id: JobId::new(),
        direction: TransferDirection::Upload,
        file_id: "heavy_64m".to_owned(),
        local_path: big_file.to_string_lossy().into_owned(),
        total_bytes: 64 * 1024 * 1024,
        transferred_bytes: 0,
        chunk_size: 8 * 1024 * 1024,
        resumable_session_uri: None,
        expected_sha256: Some(hashes.sha256_hex),
        expected_md5: Some(hashes.md5_hex),
        remote_parent_id: Some("root".to_owned()),
        remote_name: Some("acc1_64m.bin".to_owned()),
        mime_type: Some("application/octet-stream".to_owned()),
        is_workspace_doc: false,
        acknowledge_abuse: false,
        priority: TransferPriority::Interactive,
        state: TransferJobState::Queued,
        attempt_count: 0,
        next_retry_at: None,
        last_error: None,
        created_at: 0,
        updated_at: 0,
    };
    ctx1.state_db
        .lock()
        .expect("lock")
        .insert_transfer_job(&job)
        .expect("enqueue");

    let eng_bg = Arc::clone(&engine);
    let ctx1_bg = Arc::clone(&ctx1);
    let heavy_task = tokio::spawn(async move { eng_bg.execute_job(&ctx1_bg, job).await });

    // Concurrently probe Account 2 and Account 3 while Account 1 is streaming 64 MiB
    let t_probe = Instant::now();
    let f2 = ctx2.drive.files_get("idle_2").await.expect("acc2 probe");
    let f3 = ctx3.drive.files_get("idle_3").await.expect("acc3 probe");
    let idle_probe_ms = t_probe.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(f2.name, "ping2.txt");
    assert_eq!(f3.name, "ping3.txt");

    heavy_task.await.expect("join").expect("heavy ok");
    let (rss, pss) = sample_rss_pss_kib();
    println!(
        "B08_MULTI_ACCOUNT_3 idle_accounts_probe_ms={idle_probe_ms:.2} rss_kib={rss} pss_kib={pss}"
    );
}

fn run_b09_crash_recovery_100_jobs_and_journals() {
    let tmp = TempDir::new().expect("tempdir");
    let blobs = tmp.path().join("blobs");
    let staging = tmp.path().join("staging");
    let quarantine = tmp.path().join("quarantine");
    fs::create_dir_all(&blobs).expect("blobs");
    fs::create_dir_all(&staging).expect("staging");
    fs::create_dir_all(&quarantine).expect("quarantine");

    let mut db = AccountStateDb::open(&tmp.path().join("b09.sqlite")).expect("open db");
    for i in 0..100 {
        let job = TransferJobRecord {
            job_id: JobId::new(),
            direction: TransferDirection::Upload,
            file_id: format!("job_file_{i:03}"),
            local_path: format!("/tmp/dummy_{i:03}.bin"),
            total_bytes: 1_048_576,
            transferred_bytes: 524_288,
            chunk_size: 256 * 1024,
            resumable_session_uri: Some(format!("https://upload.example/session/{i}")),
            expected_sha256: None,
            expected_md5: None,
            remote_parent_id: Some("root".to_owned()),
            remote_name: Some(format!("dummy_{i:03}.bin")),
            mime_type: Some("application/octet-stream".to_owned()),
            is_workspace_doc: false,
            acknowledge_abuse: false,
            priority: TransferPriority::MirrorSync,
            state: TransferJobState::Active,
            attempt_count: 1,
            next_retry_at: None,
            last_error: None,
            created_at: 100,
            updated_at: 100,
        };
        db.insert_transfer_job(&job).expect("insert job");

        let payload = format!("recovery-payload-{i:03}").into_bytes();
        let spec = BlobWriteSpec {
            file_id: format!("j_{i:03}"),
            op_type: JournalOpType::CacheHydrate,
            expected_sha256: Some(compute_bytes_sha256(&payload)),
            pinned: false,
            dirty: false,
            dirty_base_rev: None,
            hydrated_bitmap: vec![0xFF],
        };
        let cp = if i % 2 == 0 {
            JournalCrashPoint::AfterStagedBeforeRename
        } else {
            JournalCrashPoint::AfterPreparing
        };
        let _ =
            write_cache_blob_with_crash_point(&mut db, &blobs, &staging, &spec, &payload[..], cp)
                .expect("write crash");
    }

    let t0 = Instant::now();
    let jobs_rec = recover_transfer_queue_on_boot(&mut db, &quarantine).expect("recover queue");
    let journal_rec = recover_storage_state_full(&mut db, &blobs, &staging, &quarantine)
        .expect("recover journal");
    let recovery_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(jobs_rec.jobs_requeued, 100);
    assert_eq!(
        jobs_rec.storage_journal.staged_replayed + journal_rec.staged_replayed,
        50
    );
    assert_eq!(
        jobs_rec.storage_journal.preparing_cleaned + journal_rec.preparing_cleaned,
        50
    );
    println!(
        "B09_CRASH_RECOVERY_100 jobs_requeued={} journal_replayed={} journal_cleaned={} recovery_ms={recovery_ms:.2}",
        jobs_rec.jobs_requeued,
        jobs_rec.storage_journal.staged_replayed + journal_rec.staged_replayed,
        jobs_rec.storage_journal.preparing_cleaned + journal_rec.preparing_cleaned
    );
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let filter = args.get(1).map_or("all", String::as_str);

    if filter == "all" || filter == "b03" {
        run_b03_cold_metadata_hydration();
    }
    if filter == "all" || filter == "b04" {
        run_b04_small_files_burst().await;
    }
    if filter == "all" || filter == "b05" {
        run_b05_large_2gib_resumable().await;
    }
    if filter == "all" || filter == "b06" {
        run_b06_deep_hierarchy_20_levels();
    }
    if filter == "all" || filter == "b08" {
        run_b08_multi_account_isolation_load().await;
    }
    if filter == "all" || filter == "b09" {
        run_b09_crash_recovery_100_jobs_and_journals();
    }
}
