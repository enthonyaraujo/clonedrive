use clonedrive_auth::{
    AuthMode, CredentialStore, MemoryCredentialStore, OAuthEndpoints, StoredCredentials,
};
use clonedrive_core::AppPaths;
use clonedrive_daemon::{DaemonOptions, start_daemon_with_orchestrator};
use clonedrive_drive_api::{DriveEndpoints, GOOGLE_DOC_MIME};
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_ipc::connect_files_proxy_at;
use clonedrive_storage::AccountRegistryDb;
use secrecy::SecretString;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::sync::oneshot;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn files_dbus_service_serves_shared_drives_permissions_revisions_and_workspace_export() {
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
        st.seed_shared_drive("0A_TeamDrive", "Team Drive");
        st.seed_file(
            "team_file_1",
            "Roadmap.pdf",
            "0A_TeamDrive",
            "application/pdf",
            b"roadmap-pdf-bytes".to_vec(),
            Some("0A_TeamDrive".to_owned()),
        );
        st.seed_workspace_doc(
            "ws_doc_1",
            "Design Doc",
            "root",
            GOOGLE_DOC_MIME,
            vec![(
                "application/pdf".to_owned(),
                b"%PDF-1.7-dbus-export".to_vec(),
            )],
        );
    });

    // Seed one authenticated account in accounts.sqlite + MemoryCredentialStore
    let registry = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let acct = registry
        .upsert_account(
            "google-sub-t32",
            "t32@example.com",
            "T32 User",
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
                client_id: "test-client-id.apps.googleusercontent.com".to_owned(),
                client_secret: None,
                access_token: SecretString::from("ya29.t32_valid_token".to_owned()),
                refresh_token: Some(SecretString::from("1//t32_refresh".to_owned())),
                token_type: "Bearer".to_owned(),
                expires_at_unix: i64::MAX / 2,
                scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            },
        )
        .await
        .expect("save creds");

    let bus_name = format!("org.clonedrive.TestFiles{}", std::process::id());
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

    let quota = files.get_quota(&acct_id, true).await.expect("get_quota");
    assert!(quota.has_limit);
    assert!(quota.limit_bytes > 0);

    let drives = files
        .list_shared_drives(&acct_id, true)
        .await
        .expect("list_shared_drives");
    assert_eq!(drives.len(), 1);
    assert_eq!(drives[0].name, "Team Drive");

    let items = files
        .list_folder(&acct_id, "0A_TeamDrive", "0A_TeamDrive", true)
        .await
        .expect("list_folder");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].name, "Roadmap.pdf");

    let dest = tmp.path().join("manual.pdf");
    let outcome = files
        .download_file(&acct_id, "team_file_1", dest.to_str().unwrap(), false)
        .await
        .expect("interactive download");
    assert!(outcome.downloaded);
    assert_eq!(std::fs::read(&dest).unwrap(), b"roadmap-pdf-bytes");
    let transfers = clonedrive_ipc::connect_transfers_proxy_at(&conn, &bus_name)
        .await
        .unwrap();
    let completed = transfers
        .list_transfers(&acct_id, "completed")
        .await
        .unwrap();
    assert!(
        completed
            .iter()
            .any(|j| j.file_id == "team_file_1" && j.transferred_bytes == outcome.bytes_written)
    );

    let perm = files
        .create_permission(
            &acct_id,
            "team_file_1",
            "reader",
            "user",
            "peer@example.com",
            false,
        )
        .await
        .expect("create_permission");
    assert_eq!(perm.role, "reader");
    assert_eq!(
        files
            .list_permissions(&acct_id, "team_file_1")
            .await
            .expect("list_permissions")
            .len(),
        1
    );

    let revs = files
        .list_revisions(&acct_id, "team_file_1")
        .await
        .expect("list_revisions");
    assert_eq!(revs.len(), 1);

    let export_dest = tmp.path().join("design.pdf");
    let exported = files
        .export_workspace_file(
            &acct_id,
            "ws_doc_1",
            "application/pdf",
            export_dest.to_str().expect("utf8 path"),
        )
        .await
        .expect("export_workspace_file");
    assert!(exported.exported);
    assert_eq!(exported.method, "files.export");
    assert_eq!(
        std::fs::read(&export_dest).expect("exported file"),
        b"%PDF-1.7-dbus-export"
    );

    let _ = shutdown_tx.send(());
    daemon_task.await.expect("join").expect("clean shutdown");
}
