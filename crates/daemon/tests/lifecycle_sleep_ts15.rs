#![forbid(unsafe_code)]

use clonedrive_auth::{
    AuthMode, CredentialStore, MemoryCredentialStore, OAuthEndpoints, StoredCredentials,
};
use clonedrive_core::{AppPaths, DriveId, FileId, TransferConfig};
use clonedrive_daemon::{MultiAccountOrchestrator, SleepEventOutcome, SystemLifecycleCoordinator};
use clonedrive_drive_api::DriveEndpoints;
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_storage::AccountRegistryDb;
use clonedrive_sync_engine::DriveChangesPoller;
use secrecy::SecretString;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ts15_prepare_for_sleep_suspends_checkpoints_and_polls_changes_on_resume() {
    let tmp = TempDir::new().expect("tempdir");
    let fake_drive = FakeDriveServer::start().await;

    // Seed initial remote file before sleep
    fake_drive.with_state(|st| {
        st.seed_file(
            "before_sleep",
            "initial.txt",
            "root",
            "text/plain",
            b"before sleep".to_vec(),
            None,
        );
    });

    let paths = AppPaths::from_roots(
        tmp.path().join("config"),
        tmp.path().join("state"),
        tmp.path().join("cache"),
        tmp.path().join("runtime"),
    );
    paths.ensure_base_dirs().expect("base dirs");

    let registry = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let acct = registry
        .upsert_account(
            "sub-ts15",
            "sleep@example.com",
            "Sleep User",
            AuthMode::Byoc.as_str(),
            "authenticated",
        )
        .expect("upsert account");

    let creds: Arc<dyn CredentialStore> = Arc::new(MemoryCredentialStore::default());
    creds
        .save(
            acct.account_id,
            &StoredCredentials {
                auth_mode: AuthMode::Byoc,
                client_id: "ts15-client.apps.googleusercontent.com".to_owned(),
                client_secret: None,
                access_token: SecretString::from("ya29.ts15_access".to_owned()),
                refresh_token: Some(SecretString::from("1//ts15_refresh".to_owned())),
                token_type: "Bearer".to_owned(),
                expires_at_unix: i64::MAX / 2,
                scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            },
        )
        .await
        .expect("save creds");

    let orchestrator = Arc::new(MultiAccountOrchestrator::with_transfer_config(
        paths,
        OAuthEndpoints::google_production(),
        DriveEndpoints::for_local_mock(&fake_drive.base_url()).expect("mock endpoints"),
        creds,
        Arc::new(Mutex::new(registry)),
        None,
        None,
        &TransferConfig::default(),
    ));
    orchestrator
        .bootstrap_existing_accounts()
        .await
        .expect("bootstrap");

    let rt = orchestrator
        .runtime_for(acct.account_id)
        .await
        .expect("runtime");

    // Initialize the changes cursor baseline BEFORE sleep so post-resume incremental poll picks up
    // strictly the changes that arrived while suspended.
    let poller = DriveChangesPoller::new(rt.drive.clone(), 100);
    poller
        .poll_drive_shared(&DriveId::my_drive(), &rt.state_db)
        .await
        .expect("initial cursor baseline");

    let lifecycle = SystemLifecycleCoordinator::new(Arc::clone(&orchestrator), None);
    assert!(!lifecycle.is_sleeping());
    assert!(orchestrator.transfer_engine().network_is_online());

    // 1. System announces PrepareForSleep(true) -> suspend transfers & checkpoint SQLite WAL
    let sleep_out = lifecycle.handle_prepare_for_sleep(true).await;
    assert_eq!(
        sleep_out,
        SleepEventOutcome::GoingToSleep {
            accounts_checkpointed: 1,
            transfers_suspended: true,
        }
    );
    assert!(lifecycle.is_sleeping());
    assert!(orchestrator.transfer_engine().is_system_suspended());
    assert!(!orchestrator.transfer_engine().network_is_online());

    // 2. While the laptop is asleep, a remote file is created in Google Drive
    fake_drive.with_state(|st| {
        st.seed_file(
            "arrived_during_sleep",
            "cloud-edit-while-asleep.txt",
            "root",
            "text/plain",
            b"edited remotely during suspend".to_vec(),
            None,
        );
    });

    // 3. System announces PrepareForSleep(false) -> resume transfers & immediately poll changes.list
    let wake_out = lifecycle.handle_prepare_for_sleep(false).await;
    assert_eq!(
        wake_out,
        SleepEventOutcome::WokeFromSleep {
            accounts_polled: 1,
            changes_detected: 1,
            transfers_resumed: true,
        }
    );
    assert!(!lifecycle.is_sleeping());
    assert!(!orchestrator.transfer_engine().is_system_suspended());
    assert!(orchestrator.transfer_engine().network_is_online());

    // 4. Verify the new cloud file arrived in the account's SQLite `remote_nodes` immediately on wake!
    let node = {
        let db = rt.state_db.lock().expect("db lock");
        db.get_remote_node(&FileId::new("arrived_during_sleep").expect("fid"))
            .expect("query")
            .expect("post-sleep file must be present in SQLite immediately after wake")
    };
    assert_eq!(node.name, "cloud-edit-while-asleep.txt");
}
