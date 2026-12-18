#![forbid(unsafe_code)]

use clonedrive_auth::{
    AuthMode, CredentialStore, MemoryCredentialStore, OAuthEndpoints, StoredCredentials,
};
use clonedrive_core::AppPaths;
use clonedrive_daemon::{DaemonOptions, start_daemon_with_orchestrator};
use clonedrive_drive_api::DriveEndpoints;
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_ipc::{OfflineStateChanged, OfflineStateChangedStream, connect_offline_proxy_at};
use clonedrive_storage::{AccountRegistryDb, compute_bytes_sha256};
use futures_core::Stream;
use secrecy::SecretString;
use std::fs;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Context as TaskContext;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;

async fn next_offline_signal(
    stream: &mut OfflineStateChangedStream,
) -> Option<OfflineStateChanged> {
    std::future::poll_fn(|cx: &mut TaskContext<'_>| Pin::new(&mut *stream).poll_next(cx)).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines, clippy::similar_names)]
async fn t63_recursive_offline_pin_reads_intact_while_disconnected_protects_lru_and_refreshes_on_reconnect()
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

    let payload_a_v1 = b"Offline handbook v1 - guaranteed readable without internet".to_vec();
    let payload_b_v1 = b"Offline architecture diagram bytes - pinned recursively".to_vec();
    let payload_a_v2 = b"Offline handbook v2 - updated in cloud while disconnected!".to_vec();

    let fake_drive = FakeDriveServer::start().await;
    fake_drive.with_state(|st| {
        st.seed_folder("off_dir", "OfflineDocs", "root", None);
        st.seed_folder("off_sub", "Subdir", "off_dir", None);
        st.seed_file(
            "off_a",
            "handbook.txt",
            "off_dir",
            "text/plain",
            payload_a_v1.clone(),
            None,
        );
        st.seed_file(
            "off_b",
            "diagram.bin",
            "off_sub",
            "application/octet-stream",
            payload_b_v1.clone(),
            None,
        );
    });

    let registry = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let acct = registry
        .upsert_account(
            "google-sub-t63-offline",
            "t63@example.com",
            "T63 Offline User",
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
                client_id: "t63-client.apps.googleusercontent.com".to_owned(),
                client_secret: None,
                access_token: SecretString::from("ya29.t63_valid_token".to_owned()),
                refresh_token: Some(SecretString::from("1//t63_refresh".to_owned())),
                token_type: "Bearer".to_owned(),
                expires_at_unix: i64::MAX / 2,
                scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            },
        )
        .await
        .expect("save creds");

    let bus_name = format!("org.clonedrive.TestOfflineDbus{}", std::process::id());
    let mut opts = DaemonOptions::with_paths_and_bus(paths, bus_name.clone());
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
    let offline = connect_offline_proxy_at(&conn, &bus_name)
        .await
        .expect("connect Offline1 proxy");
    let acct_str = acct.account_id.to_string();

    let mut off_stream = offline
        .receive_offline_state_changed()
        .await
        .expect("subscribe OfflineStateChanged");

    // 1. Strictly ZERO idle D-Bus signals before any mutation
    let idle = tokio::time::timeout(
        Duration::from_millis(250),
        next_offline_signal(&mut off_stream),
    )
    .await;
    assert!(
        idle.is_err(),
        "idle OfflineService must emit ZERO OfflineStateChanged signals"
    );

    // 2. Recursively pin folder `off_dir` (contains `off_a` + nested `off_sub/off_b`)
    let pin_res = offline
        .set_offline_pin(&acct_str, "off_dir", true)
        .await
        .expect("pin folder recursively");
    assert!(pin_res.pinned);
    assert_eq!(pin_res.affected_files, 2);
    assert_eq!(pin_res.enqueued_jobs, 2);

    // Reactive signal arrived on pin mutation
    let sig = tokio::time::timeout(Duration::from_secs(2), next_offline_signal(&mut off_stream))
        .await
        .expect("signal timeout")
        .expect("signal present");
    assert_eq!(sig.args().expect("args").pinned_items.len(), 2);

    // Wait for background `TransferPriority::OfflinePin` hydration jobs to complete
    let mut hydrated_ready = false;
    for _ in 0..80 {
        let items = offline
            .list_pinned_items(&acct_str)
            .await
            .expect("list pinned");
        if items.len() == 2 && items.iter().all(|it| it.hydrated) {
            hydrated_ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        hydrated_ready,
        "both recursively pinned files must hydrate in background"
    );

    // 3. Aggressive LRU eviction MUST NEVER touch pinned blobs!
    let reclaimed_while_pinned = offline
        .evict_cache_now(&acct_str)
        .await
        .expect("evict while pinned");
    assert_eq!(reclaimed_while_pinned, 0);
    let usage = offline
        .get_cache_usage(&acct_str)
        .await
        .expect("cache usage");
    assert_eq!(usage.pinned_count, 2);
    assert_eq!(
        usage.pinned_bytes,
        (payload_a_v1.len() + payload_b_v1.len()) as u64
    );
    assert!(usage.available_disk_bytes > 0);

    // 4. Simulate COMPLETE network disconnection (verify ZERO HTTP requests during offline read!)
    let reqs_before_offline = fake_drive.with_state(|st| st.requests.len());
    let path_a = offline
        .read_offline_verified_path(&acct_str, "off_a")
        .await
        .expect("read off_a strictly offline");
    let path_b = offline
        .read_offline_verified_path(&acct_str, "off_b")
        .await
        .expect("read off_b strictly offline");
    let reqs_after_offline = fake_drive.with_state(|st| st.requests.len());
    assert_eq!(
        reqs_after_offline, reqs_before_offline,
        "VFS-05: reading pinned files offline MUST make ZERO network requests"
    );
    assert_eq!(fs::read(&path_a).expect("read a v1"), payload_a_v1);
    assert_eq!(fs::read(&path_b).expect("read b v1"), payload_b_v1);

    // 5. Modify `off_a` in cloud while offline -> reconnect -> `refresh_pinned_items` auto-updates!
    let expected_v2_sha = compute_bytes_sha256(&payload_a_v2);
    fake_drive.with_state(|st| {
        let f = st.files.get_mut("off_a").expect("off_a exists");
        f.content = payload_a_v2.clone();
        f.version += 1;
        f.head_revision_id = Some("rev-2".to_owned());
    });

    let re_enqueued = offline
        .refresh_pinned_items(&acct_str)
        .await
        .expect("refresh pinned on reconnect");
    assert_eq!(re_enqueued, 1);

    let mut updated_to_v2 = false;
    for _ in 0..80 {
        let items = offline
            .list_pinned_items(&acct_str)
            .await
            .expect("list pinned after refresh");
        if items
            .iter()
            .any(|it| it.file_id == "off_a" && it.verified_sha256 == expected_v2_sha)
        {
            updated_to_v2 = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        updated_to_v2,
        "pinned file must automatically update to v2 after network reconnect"
    );
    let path_a_v2 = offline
        .read_offline_verified_path(&acct_str, "off_a")
        .await
        .expect("read updated off_a offline");
    assert_eq!(fs::read(&path_a_v2).expect("read a v2"), payload_a_v2);

    // 6. Unpin recursively -> NEVER deletes cloud files, makes local blobs eligible for LRU eviction!
    let unpin_res = offline
        .set_offline_pin(&acct_str, "off_dir", false)
        .await
        .expect("unpin folder");
    assert!(!unpin_res.pinned);
    assert_eq!(unpin_res.affected_files, 2);
    assert_eq!(
        offline
            .list_pinned_items(&acct_str)
            .await
            .expect("list after unpin")
            .len(),
        0
    );
    fake_drive.with_state(|st| {
        assert!(
            !st.files.get("off_a").expect("off_a").trashed,
            "unpin must NEVER trash or delete cloud files"
        );
        assert!(
            !st.files.get("off_b").expect("off_b").trashed,
            "unpin must NEVER trash or delete cloud files"
        );
    });

    let reclaimed_after_unpin = offline
        .evict_cache_now(&acct_str)
        .await
        .expect("evict after unpin");
    assert_eq!(
        reclaimed_after_unpin,
        (payload_a_v2.len() + payload_b_v1.len()) as u64
    );

    let _ = shutdown_tx.send(());
    daemon_task
        .await
        .expect("daemon join")
        .expect("daemon clean shutdown");
}
