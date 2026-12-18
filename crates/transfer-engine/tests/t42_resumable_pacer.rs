#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clonedrive_core::{AccountId, JobId};
use clonedrive_drive_api::{
    AdaptivePacer, DriveClient, DriveEndpoints, PacerConfig, StaticTokenProvider,
};
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_storage::{
    AccountStateDb, TransferDirection, TransferJobRecord, TransferJobState, TransferPriority,
};
use clonedrive_transfer_engine::{
    AccountTransferContext, NetworkMonitor, NetworkState, StreamingDualHasher, TransferEngine,
    TransferEngineConfig, TransferError,
};
use tempfile::TempDir;

const TWO_GIB: u64 = 2 * 1024 * 1024 * 1024;

fn fast_pacer() -> Arc<AdaptivePacer> {
    Arc::new(AdaptivePacer::new(PacerConfig {
        min_spacing: Duration::ZERO,
        base_backoff: Duration::from_millis(5),
        max_backoff: Duration::from_millis(25),
        max_retries: 8,
        daily_quota_cooldown: Duration::from_secs(60),
    }))
}

fn build_context(
    server: &FakeDriveServer,
    tmp: &TempDir,
    engine: &TransferEngine,
    force_http1: bool,
) -> Arc<AccountTransferContext> {
    let endpoints =
        DriveEndpoints::for_local_mock(&server.base_url()).expect("valid fake drive endpoints");
    let drive = DriveClient::with_http1_option(
        endpoints,
        Arc::new(StaticTokenProvider::new("fake-access-token")),
        force_http1,
    )
    .expect("build drive client");
    let db_path = tmp.path().join(format!(
        "state-{}.sqlite3",
        if force_http1 { "h1" } else { "h2" }
    ));
    let db = AccountStateDb::open(&db_path).expect("open state db");
    let quarantine_dir = tmp.path().join("quarantine");
    Arc::new(AccountTransferContext {
        account_id: AccountId::new(),
        drive,
        state_db: Arc::new(Mutex::new(db)),
        pacer: fast_pacer(),
        account_semaphore: engine.new_account_semaphore(),
        quarantine_dir,
    })
}

#[allow(clippy::too_many_arguments)]
fn enqueue_job(
    ctx: &AccountTransferContext,
    direction: TransferDirection,
    file_id: impl Into<String>,
    local_path: &Path,
    priority: TransferPriority,
    total_bytes: u64,
    chunk_size: u64,
    expected_sha256: Option<String>,
    expected_md5: Option<String>,
    remote_name: Option<String>,
) -> TransferJobRecord {
    let rec = TransferJobRecord {
        job_id: JobId::new(),
        direction,
        file_id: file_id.into(),
        local_path: local_path.to_string_lossy().into_owned(),
        total_bytes,
        transferred_bytes: 0,
        chunk_size,
        resumable_session_uri: None,
        expected_sha256,
        expected_md5,
        remote_parent_id: (direction == TransferDirection::Upload).then(|| "root".to_owned()),
        remote_name,
        mime_type: (direction == TransferDirection::Upload)
            .then(|| "application/octet-stream".to_owned()),
        is_workspace_doc: false,
        acknowledge_abuse: false,
        priority,
        state: TransferJobState::Queued,
        attempt_count: 0,
        next_retry_at: None,
        last_error: None,
        created_at: 0,
        updated_at: 0,
    };
    let mut db = ctx.state_db.lock().expect("db lock");
    db.insert_transfer_job(&rec).expect("insert job");
    rec
}

fn hash_bytes(data: &[u8]) -> (String, String) {
    let mut h = StreamingDualHasher::new();
    h.update(data);
    let digest = h.finalize();
    (digest.sha256_hex, digest.md5_hex)
}

fn hash_file(path: &Path) -> (String, String) {
    let digest = clonedrive_transfer_engine::hash_file_streaming(path).expect("hash file");
    (digest.sha256_hex, digest.md5_hex)
}

fn read_process_rss_kib() -> Option<u64> {
    let content = fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("Rss:") {
            let num = rest.split_whitespace().next()?;
            return num.parse::<u64>().ok();
        }
    }
    None
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts01_edge_sizes_upload_and_download_roundtrip() {
    let server = FakeDriveServer::start().await;
    let tmp = TempDir::new().expect("temp dir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_context(&server, &tmp, &engine, false);

    // 0 B, 1 B, 4 KiB, 256 KiB - 1 (unaligned), 5 MiB boundary
    let sizes: &[usize] = &[0, 1, 4 * 1024, 256 * 1024 - 1, 5 * 1024 * 1024];

    for (idx, &size) in sizes.iter().enumerate() {
        let src_path = tmp.path().join(format!("upload-{idx}-{size}.bin"));
        let mut payload = Vec::with_capacity(size);
        for i in 0..size {
            payload.push(((i.wrapping_mul(31).wrapping_add(idx)) & 0xFF) as u8);
        }
        fs::write(&src_path, &payload).expect("write source file");
        let (expected_sha256, expected_md5) = hash_bytes(&payload);

        let upload_job = enqueue_job(
            &ctx,
            TransferDirection::Upload,
            "",
            &src_path,
            TransferPriority::Interactive,
            size as u64,
            256 * 1024,
            Some(expected_sha256.clone()),
            Some(expected_md5.clone()),
            Some(format!("edge-{size}.bin")),
        );

        let uploaded = engine
            .execute_job(&ctx, upload_job)
            .await
            .expect("upload succeeds")
            .expect("drive file metadata");
        assert_eq!(uploaded.size, Some(size as u64));
        assert_eq!(
            uploaded.sha256_checksum.as_deref(),
            Some(expected_sha256.as_str())
        );
        assert_eq!(
            uploaded.md5_checksum.as_deref(),
            Some(expected_md5.as_str())
        );

        let dst_path = tmp.path().join(format!("download-{idx}-{size}.bin"));
        let dl_job = enqueue_job(
            &ctx,
            TransferDirection::Download,
            uploaded.id.clone(),
            &dst_path,
            TransferPriority::Interactive,
            size as u64,
            256 * 1024,
            Some(expected_sha256.clone()),
            Some(expected_md5.clone()),
            Some(format!("edge-{size}.bin")),
        );

        engine
            .execute_job(&ctx, dl_job)
            .await
            .expect("download succeeds");
        let (dl_sha256, dl_md5) = hash_file(&dst_path);
        assert_eq!(dl_sha256, expected_sha256, "SHA-256 mismatch for {size} B");
        assert_eq!(dl_md5, expected_md5, "MD5 mismatch for {size} B");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts01_two_gib_streaming_upload_and_download_flat_rss() {
    let server = FakeDriveServer::start().await;
    let tmp = TempDir::new().expect("temp dir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_context(&server, &tmp, &engine, false);

    // Sparse 2 GiB zero-filled file: allocates ~0 disk blocks while streaming full 2 GiB bytes.
    let src_path = tmp.path().join("sparse-2gib.bin");
    let f = File::create(&src_path).expect("create sparse 2 GiB file");
    f.set_len(TWO_GIB).expect("set_len 2 GiB");
    drop(f);

    // Compute exact expected SHA-256 & MD5 of 2 GiB of 0x00 in constant 64 KiB RAM.
    let zero_block = vec![0_u8; 64 * 1024];
    let mut hasher = StreamingDualHasher::new();
    let blocks = TWO_GIB / (zero_block.len() as u64);
    for _ in 0..blocks {
        hasher.update(&zero_block);
    }
    let expected = hasher.finalize();

    let rss_before_upload = read_process_rss_kib().unwrap_or(0);

    let upload_job = enqueue_job(
        &ctx,
        TransferDirection::Upload,
        "",
        &src_path,
        TransferPriority::MirrorSync,
        TWO_GIB,
        8 * 1024 * 1024,
        Some(expected.sha256_hex.clone()),
        Some(expected.md5_hex.clone()),
        Some("huge-2gib.bin".to_owned()),
    );

    let uploaded = engine
        .execute_job(&ctx, upload_job)
        .await
        .expect("2 GiB upload succeeds")
        .expect("drive file");
    assert_eq!(uploaded.size, Some(TWO_GIB));
    assert_eq!(
        uploaded.sha256_checksum.as_deref(),
        Some(expected.sha256_hex.as_str())
    );

    let rss_after_upload = read_process_rss_kib().unwrap_or(0);
    let upload_rss_delta_mib = rss_after_upload.saturating_sub(rss_before_upload) / 1024;
    eprintln!("TS-01 2 GiB upload RSS delta: {upload_rss_delta_mib} MiB");
    assert!(
        upload_rss_delta_mib < 128,
        "2 GiB upload must keep flat RSS (<128 MiB delta), observed {upload_rss_delta_mib} MiB"
    );

    // Streaming 2 GiB download from virtual large file with flat RAM.
    {
        let state = server.state();
        let mut st = state.lock().expect("server lock");
        st.seed_virtual_large_file(
            "virtual-2gib",
            "virtual-2gib.bin",
            "root",
            TWO_GIB,
            0x00,
            expected.sha256_hex.clone(),
            expected.md5_hex.clone(),
        );
    }

    let rss_before_dl = read_process_rss_kib().unwrap_or(0);
    let dst_path = tmp.path().join("downloaded-2gib.bin");
    let dl_job = enqueue_job(
        &ctx,
        TransferDirection::Download,
        "virtual-2gib",
        &dst_path,
        TransferPriority::MirrorSync,
        TWO_GIB,
        8 * 1024 * 1024,
        Some(expected.sha256_hex.clone()),
        Some(expected.md5_hex.clone()),
        Some("virtual-2gib.bin".to_owned()),
    );

    engine
        .execute_job(&ctx, dl_job)
        .await
        .expect("2 GiB download succeeds");
    assert_eq!(fs::metadata(&dst_path).expect("dst meta").len(), TWO_GIB);

    let rss_after_dl = read_process_rss_kib().unwrap_or(0);
    let dl_rss_delta_mib = rss_after_dl.saturating_sub(rss_before_dl) / 1024;
    eprintln!("TS-01 2 GiB download RSS delta: {dl_rss_delta_mib} MiB");
    assert!(
        dl_rss_delta_mib < 128,
        "2 GiB download must keep flat RSS (<128 MiB delta), observed {dl_rss_delta_mib} MiB"
    );
    let _ = fs::remove_file(&dst_path);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts06_mid_chunk_upload_tcp_drop_probes_308_and_resumes() {
    let server = FakeDriveServer::start().await;
    {
        let state = server.state();
        let mut st = state.lock().expect("server lock");
        st.faults.drop_tcp_after_upload_chunks = 2;
    }

    let tmp = TempDir::new().expect("temp dir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_context(&server, &tmp, &engine, false);

    let payload: Vec<u8> = (0..(1024 * 1024)).map(|i| (i % 251) as u8).collect();
    let (expected_sha256, expected_md5) = hash_bytes(&payload);
    let src_path = tmp.path().join("drop-upload.bin");
    fs::write(&src_path, &payload).expect("write payload");

    let job = enqueue_job(
        &ctx,
        TransferDirection::Upload,
        "",
        &src_path,
        TransferPriority::Interactive,
        payload.len() as u64,
        256 * 1024,
        Some(expected_sha256.clone()),
        Some(expected_md5.clone()),
        Some("drop-upload.bin".to_owned()),
    );

    let uploaded = engine
        .execute_job(&ctx, job)
        .await
        .expect("resumable upload recovers after TCP drop")
        .expect("drive file");
    assert_eq!(
        uploaded.sha256_checksum.as_deref(),
        Some(expected_sha256.as_str())
    );
    assert_eq!(
        uploaded.md5_checksum.as_deref(),
        Some(expected_md5.as_str())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts06_expired_session_410_restarts_and_completes() {
    let server = FakeDriveServer::start().await;
    {
        let state = server.state();
        let mut st = state.lock().expect("server lock");
        st.faults
            .expired_session_ids
            .insert("sess-expired-410".to_owned());
    }

    let tmp = TempDir::new().expect("temp dir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_context(&server, &tmp, &engine, false);

    let payload = vec![0xAB_u8; 300_000];
    let (expected_sha256, _) = hash_bytes(&payload);
    let src_path = tmp.path().join("expired-410.bin");
    fs::write(&src_path, &payload).expect("write payload");

    let rec = enqueue_job(
        &ctx,
        TransferDirection::Upload,
        "",
        &src_path,
        TransferPriority::Interactive,
        payload.len() as u64,
        256 * 1024,
        Some(expected_sha256.clone()),
        None,
        Some("expired-410.bin".to_owned()),
    );
    let job = {
        let db = ctx.state_db.lock().expect("db lock");
        let stale_uri = format!("{}/upload/session/sess-expired-410", server.base_url());
        db.update_transfer_progress(
            rec.job_id,
            256 * 1024,
            payload.len() as u64,
            Some(&stale_uri),
        )
        .expect("seed stale session uri");
        db.get_transfer_job(rec.job_id)
            .expect("reload")
            .expect("job exists")
    };

    let uploaded = engine
        .execute_job(&ctx, job)
        .await
        .expect("restarts cleanly on 410 Gone")
        .expect("drive file");
    assert_eq!(
        uploaded.sha256_checksum.as_deref(),
        Some(expected_sha256.as_str())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts06_mid_download_tcp_drop_resumes_via_http_range_206() {
    let server = FakeDriveServer::start().await;
    let payload: Vec<u8> = (0..(1024 * 1024)).map(|i| ((i * 7) % 256) as u8).collect();
    let (expected_sha256, expected_md5) = hash_bytes(&payload);
    {
        let state = server.state();
        let mut st = state.lock().expect("server lock");
        st.seed_file(
            "range-drop-file",
            "range-drop.bin",
            "root",
            "application/octet-stream",
            payload.clone(),
            None,
        );
        st.faults.drop_tcp_after_download_bytes = Some(300_000);
    }

    let tmp = TempDir::new().expect("temp dir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_context(&server, &tmp, &engine, false);

    let dst_path = tmp.path().join("range-resumed.bin");
    let job = enqueue_job(
        &ctx,
        TransferDirection::Download,
        "range-drop-file",
        &dst_path,
        TransferPriority::FuseOnDemand,
        payload.len() as u64,
        256 * 1024,
        Some(expected_sha256.clone()),
        Some(expected_md5.clone()),
        Some("range-drop.bin".to_owned()),
    );

    engine
        .execute_job(&ctx, job)
        .await
        .expect("download resumes cleanly via HTTP Range");
    let (actual_sha256, actual_md5) = hash_file(&dst_path);
    assert_eq!(actual_sha256, expected_sha256);
    assert_eq!(actual_md5, expected_md5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts06_network_manager_offline_pauses_and_resumes_cleanly() {
    let server = FakeDriveServer::start().await;
    let payload = b"offline resume payload".to_vec();
    let (expected_sha256, _) = hash_bytes(&payload);
    {
        let state = server.state();
        let mut st = state.lock().expect("server lock");
        st.seed_file(
            "offline-file",
            "offline.txt",
            "root",
            "text/plain",
            payload.clone(),
            None,
        );
    }

    let tmp = TempDir::new().expect("temp dir");
    let (net, ctrl) = NetworkMonitor::manual(NetworkState::Offline);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_context(&server, &tmp, &engine, false);

    let dst_path = tmp.path().join("offline.txt");
    let job = enqueue_job(
        &ctx,
        TransferDirection::Download,
        "offline-file",
        &dst_path,
        TransferPriority::Interactive,
        payload.len() as u64,
        256 * 1024,
        Some(expected_sha256.clone()),
        None,
        Some("offline.txt".to_owned()),
    );

    let err = engine
        .drain_account_queue(Arc::clone(&ctx))
        .await
        .expect_err("offline must pause queue");
    assert!(matches!(err, TransferError::NetworkOffline));

    {
        let mut db = ctx.state_db.lock().expect("db lock");
        let rec = db
            .get_transfer_job(job.job_id)
            .expect("get")
            .expect("exists");
        assert_eq!(rec.state, TransferJobState::Paused);
        ctrl.set_state(NetworkState::Online);
        let resumed = db.resume_all_paused_transfers().expect("resume");
        assert_eq!(resumed, 1);
    }

    let completed = engine
        .drain_account_queue(Arc::clone(&ctx))
        .await
        .expect("drains once online");
    assert_eq!(completed, 1);
    assert_eq!(fs::read(&dst_path).expect("read"), payload);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts11_rate_limit_storm_429_403_503_recovers_without_loss() {
    let server = FakeDriveServer::start().await;
    {
        let state = server.state();
        let mut st = state.lock().expect("server lock");
        st.faults.force_rate_limit_count = 2;
        st.faults.rate_limit_retry_after_secs = 0;
        st.faults.force_403_rate_limit_count = 1;
        st.faults.force_503_count = 1;
    }

    let tmp = TempDir::new().expect("temp dir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_context(&server, &tmp, &engine, false);

    let payload = vec![0x42_u8; 300_000];
    let (expected_sha256, _) = hash_bytes(&payload);
    let src_path = tmp.path().join("storm.bin");
    fs::write(&src_path, &payload).expect("write");

    let job = enqueue_job(
        &ctx,
        TransferDirection::Upload,
        "",
        &src_path,
        TransferPriority::Interactive,
        payload.len() as u64,
        256 * 1024,
        Some(expected_sha256.clone()),
        None,
        Some("storm.bin".to_owned()),
    );

    let uploaded = engine
        .execute_job(&ctx, job)
        .await
        .expect("recovers cleanly from 429 + 403 + 503 storm")
        .expect("drive file");
    assert_eq!(
        uploaded.sha256_checksum.as_deref(),
        Some(expected_sha256.as_str())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts11_daily_750gb_upload_quota_pauses_queue_without_retry_storm() {
    let server = FakeDriveServer::start().await;
    {
        let state = server.state();
        let mut st = state.lock().expect("server lock");
        st.faults.force_daily_upload_quota_error = true;
    }

    let tmp = TempDir::new().expect("temp dir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_context(&server, &tmp, &engine, false);

    let src_path = tmp.path().join("quota-limit.bin");
    fs::write(&src_path, vec![1_u8; 4096]).expect("write");

    let job1 = enqueue_job(
        &ctx,
        TransferDirection::Upload,
        "",
        &src_path,
        TransferPriority::Interactive,
        4096,
        256 * 1024,
        None,
        None,
        Some("quota-1.bin".to_owned()),
    );
    let _job2 = enqueue_job(
        &ctx,
        TransferDirection::Upload,
        "",
        &src_path,
        TransferPriority::MirrorSync,
        4096,
        256 * 1024,
        None,
        None,
        Some("quota-2.bin".to_owned()),
    );

    let err = engine
        .drain_account_queue(Arc::clone(&ctx))
        .await
        .expect_err("daily upload limit pauses queue");
    assert!(matches!(err, TransferError::DailyUploadQuotaExceeded));

    let request_count = {
        let state = server.state();
        let st = state.lock().expect("lock");
        st.requests.len()
    };
    assert!(
        request_count <= 2,
        "daily upload quota error must NOT trigger retry storm; got {request_count} requests"
    );

    let db = ctx.state_db.lock().expect("db lock");
    let all_jobs = db.list_transfer_jobs(None).expect("list");
    assert_eq!(all_jobs.len(), 2);
    assert!(all_jobs.iter().all(|j| j.state == TransferJobState::Paused));
    let j1 = db
        .get_transfer_job(job1.job_id)
        .expect("get")
        .expect("exists");
    assert!(
        j1.last_error
            .as_deref()
            .unwrap_or("")
            .contains("750 GB/day")
    );
}

#[allow(clippy::too_many_lines)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn xfer_priority_bandwidth_limit_and_cancellation() {
    let server = FakeDriveServer::start().await;
    let small_payload = vec![0x55_u8; 4096];
    let big_payload = vec![0x99_u8; 256 * 1024];
    {
        let state = server.state();
        let mut st = state.lock().expect("server lock");
        for id in ["p-low", "p-mirror", "p-inter", "p-fuse"] {
            st.seed_file(
                id,
                format!("{id}.bin"),
                "root",
                "application/octet-stream",
                small_payload.clone(),
                None,
            );
        }
        st.seed_file(
            "throttled-file",
            "throttled.bin",
            "root",
            "application/octet-stream",
            big_payload.clone(),
            None,
        );
    }

    let tmp = TempDir::new().expect("temp dir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_context(&server, &tmp, &engine, false);

    // 1. Priority lane ordering: FuseOnDemand > Interactive > MirrorSync > OfflinePin
    let mut rx = engine.subscribe_progress();
    for (id, prio) in [
        ("p-low", TransferPriority::OfflinePin),
        ("p-mirror", TransferPriority::MirrorSync),
        ("p-inter", TransferPriority::Interactive),
        ("p-fuse", TransferPriority::FuseOnDemand),
    ] {
        enqueue_job(
            &ctx,
            TransferDirection::Download,
            id,
            &tmp.path().join(format!("{id}.bin")),
            prio,
            small_payload.len() as u64,
            256 * 1024,
            None,
            None,
            Some(format!("{id}.bin")),
        );
    }

    let drained = engine
        .drain_account_queue(Arc::clone(&ctx))
        .await
        .expect("drain");
    assert_eq!(drained, 4);

    let mut completed_order = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if ev.state == TransferJobState::Completed {
            completed_order.push(ev.file_id);
        }
    }
    assert_eq!(
        completed_order,
        vec!["p-fuse", "p-inter", "p-mirror", "p-low"]
    );

    // 2. Live bandwidth throttling (512 KiB/s on 256 KiB -> noticeably > 150ms)
    engine.set_bandwidth_limits(0, 512);
    let throttled_job = enqueue_job(
        &ctx,
        TransferDirection::Download,
        "throttled-file",
        &tmp.path().join("throttled.bin"),
        TransferPriority::Interactive,
        big_payload.len() as u64,
        256 * 1024,
        None,
        None,
        Some("throttled.bin".to_owned()),
    );
    let start = Instant::now();
    engine
        .execute_job(&ctx, throttled_job)
        .await
        .expect("throttled download succeeds");
    assert!(
        start.elapsed() >= Duration::from_millis(150),
        "bandwidth limiter must throttle download; elapsed = {:?}",
        start.elapsed()
    );

    // 3. Cancellation via CancellationToken while heavily throttled (16 KiB/s)
    engine.set_bandwidth_limits(0, 16);
    let cancel_job = enqueue_job(
        &ctx,
        TransferDirection::Download,
        "throttled-file",
        &tmp.path().join("cancelled.bin"),
        TransferPriority::Interactive,
        big_payload.len() as u64,
        256 * 1024,
        None,
        None,
        Some("cancelled.bin".to_owned()),
    );
    let job_id = cancel_job.job_id;
    let engine_bg = Arc::clone(&engine);
    let ctx_bg = Arc::clone(&ctx);
    let handle = tokio::spawn(async move { engine_bg.execute_job(&ctx_bg, cancel_job).await });
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(engine.cancel_job(job_id), "active job must cancel");
    let res = handle.await.expect("join");
    assert!(matches!(res, Err(TransferError::Cancelled)));

    let rec = ctx
        .state_db
        .lock()
        .expect("lock")
        .get_transfer_job(job_id)
        .expect("get")
        .expect("exists");
    assert_eq!(rec.state, TransferJobState::Cancelled);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn h02_http2_vs_http1_controlled_experiment() {
    let server = FakeDriveServer::start().await;
    let tmp = TempDir::new().expect("temp dir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));

    // 32 MiB real file for H-02 comparison (`force_http1 = false` vs `force_http1 = true`)
    let size_bytes: u64 = 32 * 1024 * 1024;
    let src_path = tmp.path().join("h02-32mib.bin");
    {
        let mut f = File::create(&src_path).expect("create");
        let block = vec![0x3C_u8; 1024 * 1024];
        for _ in 0..32 {
            f.write_all(&block).expect("write");
        }
    }

    for (label, force_http1) in [("http2_auto", false), ("http1_only", true)] {
        let ctx = build_context(&server, &tmp, &engine, force_http1);
        let job = enqueue_job(
            &ctx,
            TransferDirection::Upload,
            "",
            &src_path,
            TransferPriority::Interactive,
            size_bytes,
            8 * 1024 * 1024,
            None,
            None,
            Some(format!("h02-{label}.bin")),
        );
        let t0 = Instant::now();
        let file = engine
            .execute_job(&ctx, job)
            .await
            .expect("upload succeeds")
            .expect("drive file");
        let elapsed = t0.elapsed();
        let mib_s = 32.0 / elapsed.as_secs_f64().max(0.0001);
        assert_eq!(file.size, Some(size_bytes));
        eprintln!(
            "H-02 experiment [{label}]: 32 MiB resumable upload (8 MiB chunks) in {:.2} ms ({:.1} MiB/s)",
            elapsed.as_secs_f64() * 1000.0,
            mib_s
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parallel_ranges_verify_order_recover_drops_and_reject_bad_digests() {
    let server = FakeDriveServer::start().await;
    let mut data = vec![1; 16 * 1024 * 1024 + 17];
    data[8 * 1024 * 1024..].fill(2);
    let (sha, md5) = hash_bytes(&data);
    server.with_state(|st| {
        st.seed_file(
            "segmented",
            "part.bin",
            "root",
            "application/octet-stream",
            data.clone(),
            None,
        );
    });
    let tmp = TempDir::new().expect("tempdir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine =
        TransferEngine::new(TransferEngineConfig::default(), net).with_test_pressure(false);
    let ctx = build_context(&server, &tmp, &engine, false);
    let dest = tmp.path().join("file.bin");
    for mode in ["ok", "drop", "corrupt"] {
        server.with_state(|st| {
            st.media_range_requests.clear();
            st.faults.drop_tcp_after_download_bytes = (mode == "drop").then_some(1234);
        });
        fs::write(&dest, b"original").expect("seed destination");
        let job = clonedrive_transfer_engine::new_download_job(
            "segmented",
            dest.to_string_lossy(),
            data.len() as u64,
            Some(if mode == "corrupt" {
                "0".repeat(64)
            } else {
                sha.clone()
            }),
            Some(md5.clone()),
            None,
            None,
            false,
            false,
            TransferPriority::Interactive,
        );
        let result = engine.download_now(&ctx, job).await;
        if mode == "corrupt" {
            assert!(matches!(
                result,
                Err(TransferError::ChecksumMismatch { .. })
            ));
            assert_eq!(fs::read(&dest).unwrap(), b"original");
        } else {
            assert_eq!(result.expect("download").sha256_hex, sha);
            assert_eq!(fs::read(&dest).unwrap(), data);
        }
        if mode == "ok" {
            let ranges = server.with_state(|st| st.media_range_requests.clone());
            for expected in [
                "bytes=0-8388607",
                "bytes=8388608-16777215",
                "bytes=16777216-",
            ] {
                assert!(ranges.iter().any(|(_, r)| r.as_deref() == Some(expected)));
            }
        }
    }
}

#[tokio::test]
async fn editing_a_destination_during_download_preserves_local_content() {
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        st.seed_file(
            "race",
            "file",
            "root",
            "text/plain",
            b"remote".to_vec(),
            None,
        );
        st.faults.download_delay_ms = Some(150);
    });
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("file");
    fs::write(&dest, b"before").unwrap();
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = TransferEngine::new(TransferEngineConfig::default(), net);
    let ctx = build_context(&server, &tmp, &engine, false);
    let job = clonedrive_transfer_engine::new_download_job(
        "race",
        dest.to_string_lossy(),
        6,
        Some(hash_bytes(b"remote").0),
        None,
        None,
        None,
        false,
        false,
        TransferPriority::Interactive,
    );
    let edit = async {
        tokio::time::timeout(Duration::from_secs(3), async {
            while server.with_state(|st| st.media_range_requests.is_empty()) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            ctx.state_db
                .lock()
                .unwrap()
                .claim_next_queued_job(i64::MAX)
                .unwrap()
                .is_none()
        );
        let mut duplicate = job.clone();
        duplicate.job_id = JobId::new();
        assert!(engine.download_now(&ctx, duplicate).await.is_err());
        fs::write(&dest, b"edited").unwrap();
    };
    let (result, ()) = tokio::join!(engine.download_now(&ctx, job.clone()), edit);
    assert!(result.is_err());
    assert_eq!(fs::read(dest).unwrap(), b"edited");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_read_ahead_releases_slots_and_resume_only_consumes_verified_prefix() {
    let server = FakeDriveServer::start().await;
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("large.bin");
    let size = 36 * 1024 * 1024 + 37;
    let mut data = vec![0_u8; size];
    for (n, block) in data.chunks_mut(4 * 1024 * 1024).enumerate() {
        block.fill(n as u8);
    }
    let (sha, md5) = hash_bytes(&data);
    fs::write(&dest, b"previous contents").unwrap();
    fs::write(
        clonedrive_transfer_engine::default_part_path(&dest),
        &data[..12345],
    )
    .unwrap();
    server.with_state(|st| {
        st.seed_file(
            "large",
            "large.bin",
            "root",
            "application/octet-stream",
            data.clone(),
            None,
        );
        st.faults.download_delay_ms = Some(300);
    });
    let (net, _controller) = NetworkMonitor::manual(NetworkState::Online);
    let engine = TransferEngine::new(
        TransferEngineConfig {
            global_concurrency: 3,
            per_account_concurrency: 4,
            ..Default::default()
        },
        net,
    )
    .with_test_pressure(false);
    let ctx = build_context(&server, &tmp, &engine, false);
    let mut job = clonedrive_transfer_engine::new_download_job(
        "large",
        dest.to_string_lossy(),
        size as u64,
        Some(sha),
        Some(md5),
        None,
        None,
        false,
        false,
        TransferPriority::Interactive,
    );
    let id = job.job_id;
    let interrupt = async {
        tokio::time::timeout(Duration::from_secs(4), async {
            while server.with_state(|st| st.media_range_requests.is_empty()) {
                tokio::time::sleep(Duration::from_millis(3)).await;
            }
        })
        .await
        .unwrap();
        assert!(engine.cancel_job(id));
    };
    let (result, ()) = tokio::join!(engine.download_now(&ctx, job.clone()), interrupt);
    assert!(matches!(result, Err(TransferError::Cancelled)));
    assert_eq!(fs::read(&dest).unwrap(), b"previous contents");
    assert_eq!(ctx.account_semaphore.available_permits(), 4);
    server.with_state(|st| {
        assert!(st.media_range_requests.len() <= 3);
        st.faults.download_delay_ms = Some(10);
        st.media_range_requests.clear();
    });
    job.job_id = JobId::new();
    engine.download_now(&ctx, job).await.unwrap();
    assert_eq!(fs::read(&dest).unwrap(), data);
    assert_eq!(ctx.account_semaphore.available_permits(), 4);
    assert!(
        server.with_state(|st| st.media_range_requests.iter().any(|(_, range)| range
            .as_deref()
            .is_some_and(|r| r.starts_with("bytes=12345-"))))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines)]
async fn service_restart_resumes_partial_download_and_acknowledged_upload() {
    const BLOCK: u64 = 256 * 1024;
    let server = FakeDriveServer::start().await;
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("source.bin");
    let dest = tmp.path().join("target.bin");
    let data = (0..4 * BLOCK).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    let (sha, md5) = hash_bytes(&data);
    fs::write(&src, &data).unwrap();
    fs::write(&dest, b"previous version").unwrap();
    server.with_state(|s| {
        s.seed_file(
            "restart",
            "target.bin",
            "root",
            "application/octet-stream",
            data.clone(),
            None,
        )
    });
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = TransferEngine::new(
        TransferEngineConfig {
            upload_limit_kib_s: 256,
            download_limit_kib_s: 256,
            ..Default::default()
        },
        net,
    );
    let ctx = build_context(&server, &tmp, &engine, false);
    let mut jobs = Vec::new();
    for (dir, id, path) in [
        (TransferDirection::Download, "restart", &dest),
        (TransferDirection::Upload, "", &src),
    ] {
        enqueue_job(
            &ctx,
            dir,
            id,
            path,
            TransferPriority::Interactive,
            4 * BLOCK,
            BLOCK,
            Some(sha.clone()),
            Some(md5.clone()),
            None,
        );
        jobs.push(
            ctx.state_db
                .lock()
                .unwrap()
                .claim_next_queued_job(i64::MAX / 2)
                .unwrap()
                .unwrap(),
        );
    }
    let part = clonedrive_transfer_engine::default_part_path(&dest);
    let stop = async {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let sent = ctx
                    .state_db
                    .lock()
                    .unwrap()
                    .get_transfer_job(jobs[1].job_id)
                    .unwrap()
                    .unwrap()
                    .transferred_bytes;
                if sent >= BLOCK && part.metadata().is_ok_and(|m| m.len() > 0) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        engine.shutdown();
    };
    let (dl, ul, ()) = tokio::join!(
        engine.execute_job(&ctx, jobs[0].clone()),
        engine.execute_job(&ctx, jobs[1].clone()),
        stop
    );
    assert!(matches!(dl, Err(TransferError::Cancelled)));
    assert!(matches!(ul, Err(TransferError::Cancelled)));
    let prefix = part.metadata().unwrap().len();
    assert!((1..4 * BLOCK).contains(&prefix));
    assert_eq!(fs::read(&dest).unwrap(), b"previous version");
    drop(ctx);
    drop(engine);

    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = TransferEngine::new(TransferEngineConfig::default(), net);
    let ctx = build_context(&server, &tmp, &engine, false);
    {
        let mut db = ctx.state_db.lock().unwrap();
        clonedrive_storage::recover_storage_state_full(
            &mut db,
            &tmp.path().join("blobs"),
            &tmp.path().join("stage"),
            &ctx.quarantine_dir,
        )
        .unwrap();
        db.recover_interrupted_transfer_jobs().unwrap();
        let queued = db
            .list_transfer_jobs(Some(TransferJobState::Queued))
            .unwrap();
        assert_eq!(
            queued.len(),
            2,
            "service shutdown must not cancel transfers"
        );
        let saved = db.get_transfer_job(jobs[1].job_id).unwrap().unwrap();
        assert!(saved.resumable_session_uri.is_some());
        assert!(saved.transferred_bytes >= BLOCK);
        // Simulate loss of the last SQLite acknowledgement before restart.
        db.update_transfer_progress(saved.job_id, 0, saved.total_bytes, None)
            .unwrap();
    }
    for _ in 0..2 {
        let job = ctx
            .state_db
            .lock()
            .unwrap()
            .claim_next_queued_job(i64::MAX / 2)
            .unwrap()
            .unwrap();
        engine.execute_job(&ctx, job).await.unwrap();
    }
    assert_eq!(fs::read(&dest).unwrap(), data);
    server.with_state(|s| {
        assert_eq!(
            s.media_range_requests.last().unwrap().1,
            Some(format!("bytes={prefix}-"))
        );
        assert_eq!(s.upload_sessions.len(), 1);
        assert!(
            s.files
                .values()
                .any(|f| f.id != "restart" && f.content == data)
        );
    });
    assert_eq!(
        ctx.state_db
            .lock()
            .unwrap()
            .list_transfer_jobs(Some(TransferJobState::Completed))
            .unwrap()
            .len(),
        2
    );
}
