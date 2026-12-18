#![forbid(unsafe_code)]

use clonedrive_auth::{
    AuthMode, CredentialStore, MemoryCredentialStore, OAuthEndpoints, StoredCredentials,
};
use clonedrive_core::AppPaths;
use clonedrive_daemon::{DaemonOptions, start_daemon_with_orchestrator};
use clonedrive_drive_api::DriveEndpoints;
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_storage::AccountRegistryDb;
use secrecy::SecretString;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;

async fn run_cli(bus_name: &str, args: &[&str]) -> std::process::Output {
    let bus = bus_name.to_owned();
    let owned_args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    tokio::task::spawn_blocking(move || {
        let bin = env!("CARGO_BIN_EXE_clonedrive-cli");
        Command::new(bin)
            .arg("--bus-name")
            .arg(bus)
            .arg("--json")
            .args(owned_args)
            .output()
            .expect("spawn clonedrive-cli")
    })
    .await
    .expect("join cli blocking task")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines)]
async fn t63_cli_offline_subcommands_pin_list_stats_and_unpin_emit_valid_json() {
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
        st.seed_file(
            "cli_off_1",
            "manual.pdf",
            "root",
            "application/pdf",
            vec![0xEF_u8; 32 * 1024],
            None,
        );
    });

    let registry = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let acct = registry
        .upsert_account(
            "google-sub-cli-t63",
            "cli-t63@example.com",
            "CLI T63 User",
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
                client_id: "cli-t63.apps.googleusercontent.com".to_owned(),
                client_secret: None,
                access_token: SecretString::from("ya29.cli_t63_token".to_owned()),
                refresh_token: Some(SecretString::from("1//cli_t63_refresh".to_owned())),
                token_type: "Bearer".to_owned(),
                expires_at_unix: i64::MAX / 2,
                scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            },
        )
        .await
        .expect("save creds");

    let bus_name = format!("org.clonedrive.TestCliOffline{}", std::process::id());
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

    // 1. `offline pin cli_off_1`
    let pin_out = run_cli(&bus_name, &["offline", "pin", "cli_off_1"]).await;
    assert!(
        pin_out.status.success(),
        "offline pin failed: {}",
        String::from_utf8_lossy(&pin_out.stderr)
    );
    let pin_json: serde_json::Value =
        serde_json::from_slice(&pin_out.stdout).expect("valid pin JSON");
    assert_eq!(pin_json["pinned"], true);
    assert_eq!(pin_json["affected_files"], 1);

    // Wait briefly for hydration
    let mut hydrated = false;
    for _ in 0..40 {
        let list_out = run_cli(&bus_name, &["offline", "list"]).await;
        assert!(list_out.status.success());
        let list_json: serde_json::Value =
            serde_json::from_slice(&list_out.stdout).expect("valid list JSON");
        if list_json[0]["hydrated"] == true {
            hydrated = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(hydrated, "pinned CLI item must hydrate offline");

    // 2. `offline cache-stats`
    let stats_out = run_cli(&bus_name, &["offline", "cache-stats"]).await;
    assert!(stats_out.status.success());
    let stats_json: serde_json::Value =
        serde_json::from_slice(&stats_out.stdout).expect("valid cache-stats JSON");
    assert_eq!(stats_json["pinned_count"], 1);
    assert_eq!(stats_json["pinned_bytes"], 32 * 1024);

    // 3. `offline unpin cli_off_1` + `offline evict`
    let unpin_out = run_cli(&bus_name, &["offline", "unpin", "cli_off_1"]).await;
    assert!(unpin_out.status.success());
    let evict_out = run_cli(&bus_name, &["offline", "evict"]).await;
    assert!(evict_out.status.success());
    let evict_json: serde_json::Value =
        serde_json::from_slice(&evict_out.stdout).expect("valid evict JSON");
    assert_eq!(evict_json["bytes_reclaimed"], 32 * 1024);

    let _ = shutdown_tx.send(());
    daemon_task
        .await
        .expect("daemon join")
        .expect("daemon clean shutdown");
}
