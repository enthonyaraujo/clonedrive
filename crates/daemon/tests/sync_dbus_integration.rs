#![forbid(unsafe_code)]

use clonedrive_auth::{
    AuthMode, CredentialStore, MemoryCredentialStore, OAuthEndpoints, StoredCredentials,
};
use clonedrive_core::AppPaths;
use clonedrive_daemon::{DaemonOptions, start_daemon_with_orchestrator};
use clonedrive_drive_api::DriveEndpoints;
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_ipc::{SyncStateChanged, SyncStateChangedStream, connect_sync_proxy_at};
use clonedrive_storage::AccountRegistryDb;
use futures_core::Stream;
use secrecy::SecretString;
use std::fs;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Context as TaskContext;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;

async fn next_sync_signal(stream: &mut SyncStateChangedStream) -> Option<SyncStateChanged> {
    std::future::poll_fn(|cx: &mut TaskContext<'_>| Pin::new(&mut *stream).poll_next(cx)).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines)]
async fn t54_sync_dbus_end_to_end_selective_conflict_and_mass_delete_gate() {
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
    fake_drive.with_state(|st| {
        st.seed_folder("dir_docs", "Docs", "root", None);
        st.seed_folder("dir_archive", "Archive", "root", None);
        st.seed_file(
            "f_keep",
            "keep.txt",
            "dir_docs",
            "text/plain",
            b"initial docs content".to_vec(),
            None,
        );
        st.seed_file(
            "f_old",
            "old.txt",
            "dir_archive",
            "text/plain",
            b"archive payload untouched in cloud".to_vec(),
            None,
        );
        // Separate folder for mass-deletion circuit-breaker test (60 files)
        st.seed_folder("dir_bulk", "BulkRoot", "root", None);
        for i in 0..60 {
            st.seed_file(
                format!("bulk_{i:02}"),
                format!("item-{i:02}.txt"),
                "dir_bulk",
                "text/plain",
                format!("bulk payload {i}").into_bytes(),
                None,
            );
        }
    });

    let bus_name = format!("org.clonedrive.TestSyncDbus{}", std::process::id());
    let (opts, acct_str) = options(paths, &fake_drive, &bus_name).await;
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let (_orch, daemon_fut) = start_daemon_with_orchestrator(opts, async move {
        let _ = shutdown_rx.await;
    })
    .await
    .expect("start daemon");
    let daemon_task = tokio::spawn(daemon_fut);

    let conn = zbus::Connection::session().await.expect("session dbus");
    let sync = connect_sync_proxy_at(&conn, &bus_name)
        .await
        .expect("connect Sync1 proxy");

    let mut sync_stream = sync
        .receive_sync_state_changed()
        .await
        .expect("subscribe SyncStateChanged");

    // 1. Strictly ZERO idle D-Bus signals before any mutation
    let idle = tokio::time::timeout(
        Duration::from_millis(250),
        next_sync_signal(&mut sync_stream),
    )
    .await;
    assert!(
        idle.is_err(),
        "idle SyncService must emit ZERO SyncStateChanged signals"
    );

    // 2. Selective Sync (`SYNC-02`): add selective root with Docs + Archive
    let selective_dir = tmp.path().join("selective_sync");
    let root = sync
        .add_sync_root(
            &acct_str,
            "my_drive",
            "root",
            &selective_dir.to_string_lossy(),
            "selective",
            vec!["*.tmp".to_owned()],
            vec!["Docs".to_owned(), "Archive".to_owned()],
        )
        .await
        .expect("add selective root");
    assert_eq!(root.mode, "selective");

    // Verify reactive signal emitted on root addition
    let sig = tokio::time::timeout(Duration::from_secs(2), next_sync_signal(&mut sync_stream))
        .await
        .expect("signal timeout")
        .expect("signal present");
    assert_eq!(sig.args().expect("args").status.roots_total, 1);

    let initial_runs = sync
        .trigger_sync_now(&acct_str, &root.root_id)
        .await
        .expect("initial sync");
    assert_eq!(initial_runs.len(), 1);
    assert_eq!(initial_runs[0].downloaded, 2);
    assert!(selective_dir.join("Docs/keep.txt").exists());
    assert!(selective_dir.join("Archive/old.txt").exists());

    // Deselect `Archive` -> local copy removed ONLY, remote untouched in cloud!
    let updated_root = sync
        .update_sync_root_config(
            &acct_str,
            &root.root_id,
            "selective",
            vec!["*.tmp".to_owned()],
            vec!["Docs".to_owned()],
        )
        .await
        .expect("update selective subtrees");
    assert_eq!(updated_root.selected_subtrees, vec!["Docs"]);

    let deselect_runs = sync
        .trigger_sync_now(&acct_str, &root.root_id)
        .await
        .expect("deselect sync");
    assert_eq!(deselect_runs[0].deselected_local_only, 1);
    assert_eq!(deselect_runs[0].trashed_remote, 0);
    assert!(!selective_dir.join("Archive/old.txt").exists());
    assert!(selective_dir.join("Docs/keep.txt").exists());
    fake_drive.with_state(|st| {
        let old = st.files.get("f_old").expect("f_old still exists in cloud");
        assert!(
            !old.trashed,
            "SYNC-02: deselected file must NEVER be trashed in cloud"
        );
    });

    // 3. TOCTOU conflict detection & guided resolution (`SYNC-08`, `TS-05`)
    fs::write(
        selective_dir.join("Docs/keep.txt"),
        b"my precious unsynced local edit",
    )
    .expect("edit local keep.txt");
    fake_drive.with_state(|st| {
        st.faults.toctou_inject_on_upload.insert(
            "f_keep".to_owned(),
            b"concurrent remote edit from collaborator".to_vec(),
        );
    });

    let conflict_runs = sync
        .trigger_sync_now(&acct_str, &root.root_id)
        .await
        .expect("sync with TOCTOU");
    assert_eq!(conflict_runs[0].conflicts_recorded, 1);

    let conflicts = sync
        .list_conflicts(&acct_str, true)
        .await
        .expect("list conflicts");
    assert_eq!(conflicts.len(), 1);
    let cf = &conflicts[0];
    assert!(selective_dir.join(&cf.local_path).exists());
    assert!(selective_dir.join(&cf.conflict_copy_path).exists());

    let resolved = sync
        .resolve_conflict(&acct_str, &cf.conflict_id, "keep_both")
        .await
        .expect("resolve keep_both");
    assert!(resolved);
    assert_eq!(
        sync.list_conflicts(&acct_str, true)
            .await
            .expect("list unresolved")
            .len(),
        0
    );
    // Both versions still preserved on disk after keep_both!
    assert!(selective_dir.join(&cf.local_path).exists());
    assert!(selective_dir.join(&cf.conflict_copy_path).exists());

    // 4. Mass-deletion circuit breaker (`SYNC-09`, `T-D01`, `TS-12`)
    let bulk_dir = tmp.path().join("bulk_mirror");
    let bulk_root = sync
        .add_sync_root(
            &acct_str,
            "my_drive",
            "dir_bulk",
            &bulk_dir.to_string_lossy(),
            "mirror",
            Vec::new(),
            Vec::new(),
        )
        .await
        .expect("add bulk mirror root");

    let bulk_init = sync
        .trigger_sync_now(&acct_str, &bulk_root.root_id)
        .await
        .expect("bulk initial sync");
    assert_eq!(bulk_init[0].downloaded, 60);

    // Delete 55 of 60 files locally -> exceeds >50 and >20% thresholds
    for i in 0..55 {
        fs::remove_file(bulk_dir.join(format!("item-{i:02}.txt"))).expect("remove local");
    }

    let blocked = sync
        .trigger_sync_now(&acct_str, &bulk_root.root_id)
        .await
        .expect("sync blocked by mass-delete gate");
    assert_eq!(blocked[0].blocked_gate_ids.len(), 1);
    assert_eq!(blocked[0].trashed_remote, 0);

    let gates = sync
        .list_mass_delete_gates(&acct_str)
        .await
        .expect("list gates");
    assert_eq!(gates.len(), 1);
    assert_eq!(gates[0].delete_count, 55);
    assert_eq!(gates[0].total_tracked, 60);

    // 4a. Safe cancel (`confirm_delete = false`): pauses root and touches 0 cloud files!
    let cancel_summary = sync
        .confirm_mass_deletion(&acct_str, &gates[0].gate_id, false)
        .await
        .expect("cancel mass delete");
    assert!(cancel_summary.skipped_paused);
    fake_drive.with_state(|st| {
        let trashed_bulk = (0..60)
            .filter(|i| {
                st.files
                    .get(&format!("bulk_{i:02}"))
                    .is_some_and(|f| f.trashed)
            })
            .count();
        assert_eq!(trashed_bulk, 0, "cancel must trash ZERO cloud files");
    });

    // 4b. Resume, re-trigger gate, then explicitly confirm (`confirm_delete = true`) -> Trash only!
    let resumed = sync
        .set_sync_paused(&acct_str, &bulk_root.root_id, false)
        .await
        .expect("resume bulk root");
    assert_eq!(resumed, 1);

    let blocked_again = sync
        .trigger_sync_now(&acct_str, &bulk_root.root_id)
        .await
        .expect("re-trigger gate");
    assert_eq!(blocked_again[0].blocked_gate_ids.len(), 1);
    let gate_id_2 = blocked_again[0].blocked_gate_ids[0].clone();

    let confirm_summary = sync
        .confirm_mass_deletion(&acct_str, &gate_id_2, true)
        .await
        .expect("confirm mass delete");
    assert_eq!(confirm_summary.trashed_remote, 55);

    fake_drive.with_state(|st| {
        let trashed_bulk = (0..60)
            .filter(|i| {
                st.files
                    .get(&format!("bulk_{i:02}"))
                    .is_some_and(|f| f.trashed)
            })
            .count();
        assert_eq!(
            trashed_bulk, 55,
            "confirmed mass delete must move 55 items to Trash"
        );
        assert_eq!(
            st.files.keys().filter(|k| k.starts_with("bulk_")).count(),
            60,
            "AGENTS.md §3.10: sync deletions must NEVER permanently delete files"
        );
    });

    let _ = shutdown_tx.send(());
    daemon_task
        .await
        .expect("daemon join")
        .expect("daemon clean shutdown");
}

async fn options(
    paths: AppPaths,
    fake_drive: &FakeDriveServer,
    bus_name: &str,
) -> (DaemonOptions, String) {
    let registry = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let acct = registry
        .upsert_account(
            "google-sub-t54-dbus",
            "t54@example.com",
            "T54 Sync User",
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
                client_id: "t54-client.apps.googleusercontent.com".to_owned(),
                client_secret: None,
                access_token: SecretString::from("ya29.t54_valid_token".to_owned()),
                refresh_token: Some(SecretString::from("1//t54_refresh".to_owned())),
                token_type: "Bearer".to_owned(),
                expires_at_unix: i64::MAX / 2,
                scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            },
        )
        .await
        .expect("save creds");

    let mut opts = DaemonOptions::with_paths_and_bus(paths, bus_name.to_owned());
    opts.oauth_endpoints = OAuthEndpoints::for_local_mock(&fake_drive.base_url()).expect("oauth");
    opts.drive_endpoints = DriveEndpoints::for_local_mock(&fake_drive.base_url()).expect("drive");
    opts.credential_store = store;

    (opts, acct.account_id.to_string())
}

async fn eventually(step: &str, mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("automatic sync did not converge: {step}"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
#[allow(clippy::too_many_lines)]
async fn automatic_sync_works_without_gui_or_manual_trigger() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return;
    }
    let tmp = TempDir::new().unwrap();
    let paths = AppPaths::from_roots(
        tmp.path().join("config"),
        tmp.path().join("state"),
        tmp.path().join("cache"),
        tmp.path().join("runtime"),
    );
    paths.ensure_base_dirs().unwrap();
    let mut config = clonedrive_core::AppConfig::default();
    config.sync.poll_interval_secs = 2;
    config.save_atomic(&paths.config_file()).unwrap();
    let drive = FakeDriveServer::start().await;
    drive.with_state(|st| {
        st.seed_file(
            "remote",
            "remote.txt",
            "root",
            "text/plain",
            b"one".to_vec(),
            None,
        );
        st.seed_file(
            "ignored",
            "ignored.tmp",
            "root",
            "text/plain",
            b"ignore".to_vec(),
            None,
        );
    });
    let bus_name = format!("org.clonedrive.AutoSync{}", std::process::id());
    let (opts, account) = options(paths, &drive, &bus_name).await;
    let (stop, wait) = oneshot::channel();
    let (_, run) = start_daemon_with_orchestrator(opts.clone(), async move {
        let _ = wait.await;
    })
    .await
    .unwrap();
    let task = tokio::spawn(run);
    let connection = zbus::Connection::session().await.unwrap();
    let proxy = connect_sync_proxy_at(&connection, &bus_name).await.unwrap();
    let folder = tmp.path().join("mirror");
    let root = proxy
        .add_sync_root(
            &account,
            "my_drive",
            "root",
            folder.to_str().unwrap(),
            "mirror",
            vec![],
            vec![],
        )
        .await
        .unwrap();
    assert!(
        proxy
            .add_sync_root(
                &account,
                "my_drive",
                "root",
                folder.to_str().unwrap(),
                "mirror",
                vec![],
                vec![]
            )
            .await
            .is_err()
    );
    let remote = folder.join("remote.txt");
    eventually("initial download", || {
        fs::read(&remote).is_ok_and(|v| v == b"one")
    })
    .await;
    assert!(!folder.join("ignored.tmp").exists());
    let local = folder.join("created.txt");
    fs::write(&local, b"new").unwrap();
    let uploaded = |bytes: &[u8]| {
        drive.with_state(|st| {
            st.files
                .values()
                .any(|f| f.name == "created.txt" && f.content == bytes)
        })
    };
    eventually("local creation", || uploaded(b"new")).await;
    fs::write(&local, b"two").unwrap();
    tokio::time::timeout(
        Duration::from_millis(1800),
        eventually("local edit", || uploaded(b"two")),
    )
    .await
    .expect("a local edit must wake the watcher before the next scheduled poll");
    drive.with_state(|st| {
        st.update_file_content_remote("remote", b"edited".to_vec())
            .unwrap();
    });
    eventually("remote edit", || {
        fs::read(&remote).is_ok_and(|v| v == b"edited")
    })
    .await;
    proxy
        .set_sync_paused(&account, &root.root_id, true)
        .await
        .unwrap();
    fs::write(&local, b"paused").unwrap();
    tokio::time::sleep(Duration::from_millis(2400)).await;
    assert!(uploaded(b"two"));
    proxy
        .set_sync_paused(&account, &root.root_id, false)
        .await
        .unwrap();
    eventually("resume", || uploaded(b"paused")).await;
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    drop(proxy);
    fs::write(&local, b"during shutdown").unwrap();
    let (stop, wait) = oneshot::channel();
    let (_, run) = start_daemon_with_orchestrator(opts, async move {
        let _ = wait.await;
    })
    .await
    .unwrap();
    let proxy = connect_sync_proxy_at(&connection, &bus_name).await.unwrap();
    let mut events = proxy.receive_sync_state_changed().await.unwrap();
    let task = tokio::spawn(run);
    eventually("restart", || uploaded(b"during shutdown")).await;
    // Finish this pass before replacing its local input with a symlink.
    tokio::time::timeout(Duration::from_secs(5), next_sync_signal(&mut events))
        .await
        .expect("missing restart commit signal")
        .unwrap();
    let saved = tmp.path().join("outside");
    fs::rename(&local, &saved).unwrap();
    std::os::unix::fs::symlink(&saved, &local).unwrap();
    tokio::time::sleep(Duration::from_millis(2400)).await;
    assert_eq!(
        proxy.list_mass_delete_gates(&account).await.unwrap().len(),
        0
    );
    assert!(uploaded(b"during shutdown"));
    fs::remove_file(&local).unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    let gates = proxy.list_mass_delete_gates(&account).await.unwrap();
    assert_eq!(
        gates.len(),
        1,
        "exactly one gate must remain until explicit confirmation"
    );
    drive.with_state(|st| assert!(st.files.values().all(|f| !f.trashed)));
    proxy
        .remove_sync_root(&account, &root.root_id)
        .await
        .unwrap();
    fs::write(&local, b"unlinked").unwrap();
    tokio::time::sleep(Duration::from_millis(2200)).await;
    assert!(!uploaded(b"unlinked"));
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
}
