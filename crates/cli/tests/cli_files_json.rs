use clonedrive_auth::{
    AuthMode, CredentialStore, MemoryCredentialStore, OAuthEndpoints, StoredCredentials,
};
use clonedrive_core::AppPaths;
use clonedrive_daemon::{DaemonOptions, start_daemon_with_orchestrator};
use clonedrive_drive_api::{DriveEndpoints, GOOGLE_DOC_MIME};
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_storage::AccountRegistryDb;
use secrecy::SecretString;
use std::process::Command;
use std::sync::Arc;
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
async fn t34_cli_cloud_subcommands_emit_valid_json_and_handle_partial_batch_failures() {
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
            "cli_f1",
            "Quarterly Report.pdf",
            "root",
            "application/pdf",
            b"pdf-content-1".to_vec(),
            None,
        );
        st.seed_workspace_doc(
            "cli_ws1",
            "Team Notes",
            "root",
            GOOGLE_DOC_MIME,
            vec![("application/pdf".to_owned(), b"%PDF-1.7-cli".to_vec())],
        );
    });

    let registry = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let acct = registry
        .upsert_account(
            "google-sub-cli-t34",
            "cli@example.com",
            "CLI User",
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
                client_id: "cli-client.apps.googleusercontent.com".to_owned(),
                client_secret: None,
                access_token: SecretString::from("ya29.cli_token".to_owned()),
                refresh_token: Some(SecretString::from("1//cli_refresh".to_owned())),
                token_type: "Bearer".to_owned(),
                expires_at_unix: i64::MAX / 2,
                scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            },
        )
        .await
        .expect("save creds");

    let bus_name = format!("org.clonedrive.TestCli{}", std::process::id());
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

    // 1. quota --json
    let out = run_cli(&bus_name, &["quota", "--refresh"]).await;
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let quota_json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("quota json");
    assert_eq!(quota_json["has_limit"], true);

    // 2. ls --json
    let out = run_cli(&bus_name, &["ls", "--refresh"]).await;
    assert!(out.status.success());
    let ls_json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("ls json");
    assert_eq!(ls_json.as_array().map(Vec::len), Some(2));

    // 3. search --json
    let out = run_cli(&bus_name, &["search", "Quarterly"]).await;
    assert!(out.status.success());
    let search_json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("search json");
    assert_eq!(search_json.as_array().map(Vec::len), Some(1));

    // 4. mkdir --json
    let out = run_cli(&bus_name, &["mkdir", "Archive"]).await;
    assert!(out.status.success());
    let mkdir_json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("mkdir json");
    let folder_id = mkdir_json["file_id"]
        .as_str()
        .expect("folder_id")
        .to_owned();

    // 5. info --json
    let out = run_cli(&bus_name, &["info", "cli_f1", "--refresh"]).await;
    assert!(out.status.success());
    let info_json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("info json");
    assert_eq!(info_json["file"]["name"], "Quarterly Report.pdf");
    assert_eq!(info_json["revisions"].as_array().map(Vec::len), Some(1));

    // 6. export --json
    let exp_path = tmp.path().join("notes.pdf");
    let out = run_cli(
        &bus_name,
        &[
            "export",
            "cli_ws1",
            "--mime",
            "application/pdf",
            "--out",
            exp_path.to_str().expect("utf8"),
        ],
    )
    .await;
    assert!(out.status.success());
    let exp_json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("export json");
    assert_eq!(exp_json["exported"], true);
    assert_eq!(std::fs::read(&exp_path).expect("exported"), b"%PDF-1.7-cli");

    // 7. cp --json
    let out = run_cli(&bus_name, &["cp", "cli_f1", "--to", &folder_id]).await;
    assert!(out.status.success());
    let cp_json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("cp json");
    assert_eq!(cp_json["succeeded"], 1);

    // 8. mv partial failure --json (1 valid + 1 missing -> non-zero exit + full JSON per-item report)
    let out = run_cli(
        &bus_name,
        &["mv", "--to", &folder_id, "cli_f1", "missing_404"],
    )
    .await;
    assert!(
        !out.status.success(),
        "partial batch failure must return non-zero exit code"
    );
    let mv_json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("mv json");
    assert_eq!(mv_json["total"], 2);
    assert_eq!(mv_json["succeeded"], 1);
    assert_eq!(mv_json["failed"], 1);

    // 9. trash & restore --json
    let out = run_cli(&bus_name, &["trash", "cli_f1"]).await;
    assert!(out.status.success());
    let out = run_cli(&bus_name, &["restore", "cli_f1"]).await;
    assert!(out.status.success());

    let _ = shutdown_tx.send(());
    daemon_task.await.expect("join").expect("shutdown");
}
