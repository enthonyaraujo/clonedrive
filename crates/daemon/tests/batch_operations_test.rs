use clonedrive_auth::{
    AuthMode, CredentialStore, MemoryCredentialStore, OAuthEndpoints, StoredCredentials,
};
use clonedrive_core::AppPaths;
use clonedrive_daemon::{DaemonOptions, start_daemon_with_orchestrator};
use clonedrive_drive_api::DriveEndpoints;
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_ipc::connect_files_proxy_at;
use clonedrive_storage::AccountRegistryDb;
use secrecy::SecretString;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::sync::oneshot;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn t34_batch_operations_report_full_success_and_partial_failures_per_item() {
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
        st.seed_folder("dest_folder", "Destination", "root", None);
        st.seed_file(
            "b_1",
            "alpha.txt",
            "root",
            "text/plain",
            b"alpha".to_vec(),
            None,
        );
        st.seed_file(
            "b_2",
            "beta.txt",
            "root",
            "text/plain",
            b"beta".to_vec(),
            None,
        );
        st.seed_file(
            "b_flagged",
            "flagged.bin",
            "root",
            "application/octet-stream",
            b"bad".to_vec(),
            None,
        );
        st.faults.abusive_files.insert("b_flagged".to_owned());
    });

    let registry = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let acct = registry
        .upsert_account(
            "google-sub-t34-batch",
            "batch@example.com",
            "Batch User",
            AuthMode::Byoc.as_str(),
            "authenticated",
        )
        .expect("upsert");
    drop(registry);

    let store: Arc<dyn CredentialStore> = Arc::new(MemoryCredentialStore::default());
    store
        .save(
            acct.account_id,
            &StoredCredentials {
                auth_mode: AuthMode::Byoc,
                client_id: "batch-client.apps.googleusercontent.com".to_owned(),
                client_secret: None,
                access_token: SecretString::from("ya29.batch_token".to_owned()),
                refresh_token: Some(SecretString::from("1//batch_refresh".to_owned())),
                token_type: "Bearer".to_owned(),
                expires_at_unix: i64::MAX / 2,
                scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            },
        )
        .await
        .expect("save creds");

    let bus_name = format!("org.clonedrive.TestBatch{}", std::process::id());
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
    let files = connect_files_proxy_at(&conn, &bus_name)
        .await
        .expect("files proxy");
    let acct_id = acct.account_id.to_string();

    // 1. Full success batch copy
    let copied = files
        .batch_copy(
            &acct_id,
            vec!["b_1".to_owned(), "b_2".to_owned()],
            "dest_folder",
        )
        .await
        .expect("batch_copy");
    assert_eq!(copied.len(), 2);
    assert!(copied.iter().all(|o| o.ok && !o.result_id.is_empty()));

    // 2. Partial failure batch move: 2 valid + 1 missing file -> valid items MUST still succeed!
    let moved = files
        .batch_move(
            &acct_id,
            vec![
                "b_1".to_owned(),
                "nonexistent_999".to_owned(),
                "b_2".to_owned(),
            ],
            "dest_folder",
        )
        .await
        .expect("batch_move");
    assert_eq!(moved.len(), 3);
    assert!(moved[0].ok, "b_1 must succeed");
    assert!(!moved[1].ok, "missing item must report error");
    assert!(moved[2].ok, "b_2 must succeed despite earlier item failure");

    // 3. Partial failure batch trash + restore
    let trashed = files
        .batch_trash(&acct_id, vec!["b_1".to_owned(), "missing_trash".to_owned()])
        .await
        .expect("batch_trash");
    assert!(trashed[0].ok);
    assert!(!trashed[1].ok);

    let restored = files
        .batch_restore(&acct_id, vec!["b_1".to_owned()])
        .await
        .expect("batch_restore");
    assert!(restored[0].ok);

    // 4. Partial failure batch download: normal file succeeds, malware-flagged file rejected without consent
    let dl_dir = tmp.path().join("downloads");
    let dls = files
        .batch_download(
            &acct_id,
            vec!["b_1".to_owned(), "b_flagged".to_owned()],
            dl_dir.to_str().expect("utf8"),
            false,
        )
        .await
        .expect("batch_download");
    assert!(dls[0].ok);
    assert!(!dls[1].ok, "flagged file must fail without consent");
    assert_eq!(
        std::fs::read(dl_dir.join("alpha.txt")).expect("dl"),
        b"alpha"
    );

    // 5. Partial failure batch upload: 1 valid local file + 1 missing local path
    let up_file = tmp.path().join("local_up.txt");
    std::fs::write(&up_file, b"uploaded-batch-body").expect("write local");
    let ups = files
        .batch_upload(
            &acct_id,
            vec![
                up_file.display().to_string(),
                tmp.path().join("does_not_exist.txt").display().to_string(),
            ],
            "dest_folder",
        )
        .await
        .expect("batch_upload");
    assert!(ups[0].ok);
    assert!(!ups[1].ok);

    let _ = shutdown_tx.send(());
    daemon_task.await.expect("join").expect("shutdown");
}
