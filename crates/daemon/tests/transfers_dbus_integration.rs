#![forbid(unsafe_code)]

use clonedrive_auth::{
    AuthMode, CredentialStore, MemoryCredentialStore, OAuthEndpoints, StoredCredentials,
};
use clonedrive_core::AppPaths;
use clonedrive_daemon::{DaemonOptions, start_daemon_with_orchestrator};
use clonedrive_drive_api::DriveEndpoints;
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_ipc::{TransferProgress, TransferProgressStream, connect_transfers_proxy_at};
use clonedrive_storage::AccountRegistryDb;
use futures_core::Stream;
use secrecy::SecretString;
use std::fs;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Context as TaskContext;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::sync::oneshot;

async fn next_signal(stream: &mut TransferProgressStream) -> Option<TransferProgress> {
    std::future::poll_fn(|cx: &mut TaskContext<'_>| Pin::new(&mut *stream).poll_next(cx)).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines)]
async fn transfers_dbus_service_batches_signals_under_10hz_and_supports_pause_resume_cancel_limits()
{
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return;
    }

    let tmp = TempDir::new().expect("tempdir");
    let paths = AppPaths::from_roots(
        tmp.path().join("config"),
        tmp.path().join("state"),
        tmp.path().join("cache"),
        tmp.path().join("runtime"),
    );
    paths.ensure_base_dirs().expect("base dirs");

    let fake_drive = FakeDriveServer::start().await;
    let dl_payload = vec![0x6A_u8; 512 * 1024];
    let throttled_payload = vec![0x7B_u8; 256 * 1024];
    fake_drive.with_state(|st| {
        st.seed_file(
            "xfer_dl_1",
            "archive-1.bin",
            "root",
            "application/octet-stream",
            dl_payload.clone(),
            None,
        );
        st.seed_file(
            "xfer_dl_2",
            "archive-2.bin",
            "root",
            "application/octet-stream",
            dl_payload.clone(),
            None,
        );
        st.seed_file(
            "xfer_throttled",
            "slow-video.bin",
            "root",
            "application/octet-stream",
            throttled_payload.clone(),
            None,
        );
    });

    let registry = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let acct = registry
        .upsert_account(
            "google-sub-t43-dbus",
            "t43@example.com",
            "T43 User",
            AuthMode::Byoc.as_str(),
            "authenticated",
        )
        .expect("upsert account");
    drop(registry);

    let store: Arc<dyn CredentialStore> = Arc::new(MemoryCredentialStore::default());
    store
        .save(
            acct.account_id,
            &StoredCredentials {
                auth_mode: AuthMode::Byoc,
                client_id: "t43-client.apps.googleusercontent.com".to_owned(),
                client_secret: None,
                access_token: SecretString::from("ya29.t43_valid_token".to_owned()),
                refresh_token: Some(SecretString::from("1//t43_refresh".to_owned())),
                token_type: "Bearer".to_owned(),
                expires_at_unix: i64::MAX / 2,
                scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            },
        )
        .await
        .expect("save creds");

    let bus_name = format!("org.clonedrive.TestTransfers{}", std::process::id());
    let mut opts = DaemonOptions::with_paths_and_bus(paths.clone(), bus_name.clone());
    opts.oauth_endpoints = OAuthEndpoints::for_local_mock(&fake_drive.base_url()).expect("oauth");
    opts.drive_endpoints = DriveEndpoints::for_local_mock(&fake_drive.base_url()).expect("drive");
    opts.credential_store = store;

    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let (_orch, daemon_fut) = start_daemon_with_orchestrator(opts, async move {
        let _ = shutdown_rx.await;
    })
    .await
    .expect("start daemon");
    let daemon_task = tokio::spawn(daemon_fut);

    let conn = zbus::Connection::session().await.expect("session dbus");
    let xfer = connect_transfers_proxy_at(&conn, &bus_name)
        .await
        .expect("connect Transfers1 proxy");

    let mut progress_stream = xfer
        .receive_transfer_progress()
        .await
        .expect("subscribe TransferProgress");

    // 1. Verify ZERO D-Bus TransferProgress signals while idle!
    let idle_signal = tokio::time::timeout(
        Duration::from_millis(300),
        next_signal(&mut progress_stream),
    )
    .await;
    assert!(
        idle_signal.is_err(),
        "idle daemon must emit ZERO TransferProgress signals"
    );

    // 2. Verify live bandwidth limit update + persistence to config.toml
    let limits = xfer
        .set_bandwidth_limits(2048, 4096)
        .await
        .expect("set limits");
    assert_eq!(limits.upload_limit_kib_s, 2048);
    assert_eq!(limits.download_limit_kib_s, 4096);
    let read_back = xfer.get_bandwidth_limits().await.expect("get limits");
    assert_eq!(read_back, limits);
    // Reset to unlimited for fast 4-transfer batch
    let _ = xfer.set_bandwidth_limits(0, 0).await.expect("reset limits");

    // Drain any signal emitted from the bandwidth limit state change.
    while tokio::time::timeout(
        Duration::from_millis(160),
        next_signal(&mut progress_stream),
    )
    .await
    .is_ok()
    {}

    // 3. Enqueue 4 concurrent transfers (2 uploads + 2 downloads) and measure signal cadence (<= 10 Hz)
    let up1 = tmp.path().join("upload-1.bin");
    let up2 = tmp.path().join("upload-2.bin");
    fs::write(&up1, vec![0x11_u8; 512 * 1024]).expect("write up1");
    fs::write(&up2, vec![0x22_u8; 512 * 1024]).expect("write up2");
    let dl1 = tmp.path().join("download-1.bin");
    let dl2 = tmp.path().join("download-2.bin");

    let acct_str = acct.account_id.to_string();
    let j1 = xfer
        .enqueue_upload(&acct_str, "root", &up1.to_string_lossy(), 30)
        .await
        .expect("enqueue up1");
    let j2 = xfer
        .enqueue_upload(&acct_str, "root", &up2.to_string_lossy(), 30)
        .await
        .expect("enqueue up2");
    let j3 = xfer
        .enqueue_download(&acct_str, "xfer_dl_1", &dl1.to_string_lossy(), false, 30)
        .await
        .expect("enqueue dl1");
    let j4 = xfer
        .enqueue_download(&acct_str, "xfer_dl_2", &dl2.to_string_lossy(), false, 30)
        .await
        .expect("enqueue dl2");
    assert_eq!(j1.direction, "upload");
    assert_eq!(j3.direction, "download");

    // Observe batched TransferProgress signals until all 4 finish
    let mut signal_timestamps: Vec<Instant> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        assert!(
            Instant::now() <= deadline,
            "timed out waiting for 4 concurrent transfers to complete"
        );
        if let Ok(Some(sig)) = tokio::time::timeout(
            Duration::from_millis(250),
            next_signal(&mut progress_stream),
        )
        .await
        {
            signal_timestamps.push(Instant::now());
            let args = sig.args().expect("signal args");
            if args.summary.completed_count >= 4 {
                break;
            }
        } else {
            let summary = xfer.get_transfer_summary().await.expect("summary");
            if summary.completed_count >= 4 {
                break;
            }
        }
    }

    assert!(
        !signal_timestamps.is_empty(),
        "expected at least one TransferProgress signal during 4 transfers"
    );
    // Verify <= 10 Hz batching between consecutive signal emissions (allowing minor scheduler jitter)
    for pair in signal_timestamps.windows(2) {
        let gap = pair[1].saturating_duration_since(pair[0]);
        assert!(
            gap >= Duration::from_millis(75),
            "TransferProgress signal exceeded ~10 Hz batch ceiling: gap = {gap:?}"
        );
    }

    assert_eq!(fs::read(&dl1).expect("read dl1"), dl_payload);
    assert_eq!(fs::read(&dl2).expect("read dl2"), dl_payload);

    // 4. Verify return to ZERO D-Bus TransferProgress signals after completion!
    tokio::time::sleep(Duration::from_millis(150)).await;
    while tokio::time::timeout(Duration::from_millis(50), next_signal(&mut progress_stream))
        .await
        .is_ok()
    {}
    let post_idle = tokio::time::timeout(
        Duration::from_millis(350),
        next_signal(&mut progress_stream),
    )
    .await;
    assert!(
        post_idle.is_err(),
        "daemon must emit ZERO TransferProgress signals after all transfers complete"
    );

    // 5. Verify Pause -> Resume and Cancel on throttled (16 KiB/s) transfers
    let _ = xfer
        .set_bandwidth_limits(0, 16)
        .await
        .expect("throttle download to 16 KiB/s");
    let slow_dl = tmp.path().join("slow-download.bin");
    let slow_job = xfer
        .enqueue_download(
            &acct_str,
            "xfer_throttled",
            &slow_dl.to_string_lossy(),
            false,
            30,
        )
        .await
        .expect("enqueue slow download");
    tokio::time::sleep(Duration::from_millis(80)).await;

    let paused_n = xfer
        .pause_transfers(&acct_str, &slow_job.job_id)
        .await
        .expect("pause job");
    assert_eq!(paused_n, 1);

    let paused_jobs = xfer
        .list_transfers(&acct_str, "paused")
        .await
        .expect("list paused");
    assert!(paused_jobs.iter().any(|j| j.job_id == slow_job.job_id));

    // Re-enqueuing a paused destination must preserve the explicit pause and history.
    let duplicate = xfer
        .enqueue_download(
            &acct_str,
            "xfer_throttled",
            &slow_dl.to_string_lossy(),
            false,
            30,
        )
        .await
        .unwrap();
    assert_eq!(duplicate.job_id, slow_job.job_id);
    assert_eq!(duplicate.state, "paused");
    let summary = xfer.get_transfer_summary().await.unwrap();
    assert_eq!(summary.completed_count, 4);
    assert_eq!(summary.paused_count, 1);
    assert_eq!(summary.queued_count, 0);
    assert_eq!(summary.active_count, 0);

    let resumed_n = xfer
        .resume_transfers(&acct_str, &slow_job.job_id)
        .await
        .expect("resume job");
    assert_eq!(resumed_n, 1);
    tokio::time::sleep(Duration::from_millis(80)).await;

    let cancelled = xfer
        .cancel_transfer(&acct_str, &slow_job.job_id)
        .await
        .expect("cancel job");
    assert!(cancelled);

    let all_jobs = xfer
        .list_transfers(&acct_str, "all")
        .await
        .expect("list all");
    assert!(
        all_jobs
            .iter()
            .any(|j| j.job_id == j2.job_id && j.state == "completed")
    );
    assert!(
        all_jobs
            .iter()
            .any(|j| j.job_id == j4.job_id && j.state == "completed")
    );
    assert!(
        all_jobs
            .iter()
            .any(|j| j.job_id == slow_job.job_id && j.state == "cancelled")
    );

    let _ = shutdown_tx.send(());
    daemon_task.await.expect("join").expect("clean shutdown");
}
