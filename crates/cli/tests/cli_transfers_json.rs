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
use std::fs;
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
async fn t43_cli_transfers_subcommands_emit_valid_json_and_control_queue() {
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
            "cli_xfer_file",
            "dataset.bin",
            "root",
            "application/octet-stream",
            vec![0xCD_u8; 256 * 1024],
            None,
        );
    });

    let registry = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let acct = registry
        .upsert_account(
            "google-sub-cli-t43",
            "cli-t43@example.com",
            "CLI T43 User",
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
                client_id: "cli-t43.apps.googleusercontent.com".to_owned(),
                client_secret: None,
                access_token: SecretString::from("ya29.cli_t43_token".to_owned()),
                refresh_token: Some(SecretString::from("1//cli_t43_refresh".to_owned())),
                token_type: "Bearer".to_owned(),
                expires_at_unix: i64::MAX / 2,
                scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            },
        )
        .await
        .expect("save creds");

    let bus_name = format!("org.clonedrive.TestCliTransfers{}", std::process::id());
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

    // 1. `transfers limit --upload-kib 1024 --download-kib 16`
    let limit_out = run_cli(
        &bus_name,
        &[
            "transfers",
            "limit",
            "--upload-kib",
            "1024",
            "--download-kib",
            "16",
        ],
    )
    .await;
    assert!(
        limit_out.status.success(),
        "transfers limit failed: {}",
        String::from_utf8_lossy(&limit_out.stderr)
    );
    let limit_json: serde_json::Value =
        serde_json::from_slice(&limit_out.stdout).expect("valid limit JSON");
    assert_eq!(limit_json["upload_limit_kib_s"], 1024);
    assert_eq!(limit_json["download_limit_kib_s"], 16);

    // 2. `transfers download` (throttled at 16 KiB/s so we can pause, resume, and cancel via CLI!)
    let dl_path = tmp.path().join("cli-throttled.bin");
    let dl_path_str = dl_path.to_string_lossy().into_owned();
    let dl_out = run_cli(
        &bus_name,
        &[
            "transfers",
            "download",
            "cli_xfer_file",
            "--out",
            &dl_path_str,
        ],
    )
    .await;
    assert!(
        dl_out.status.success(),
        "transfers download failed: {}",
        String::from_utf8_lossy(&dl_out.stderr)
    );
    let dl_json: serde_json::Value = serde_json::from_slice(&dl_out.stdout).expect("dl JSON");
    let job_id = dl_json["job_id"]
        .as_str()
        .expect("job_id present")
        .to_owned();

    tokio::time::sleep(Duration::from_millis(60)).await;

    // 3. `transfers pause <job_id>`
    let pause_out = run_cli(&bus_name, &["transfers", "pause", &job_id]).await;
    assert!(pause_out.status.success());
    let pause_json: serde_json::Value =
        serde_json::from_slice(&pause_out.stdout).expect("pause JSON");
    assert_eq!(pause_json["affected"], 1);

    // 4. `transfers list --state paused`
    let list_out = run_cli(&bus_name, &["transfers", "list", "--state", "paused"]).await;
    assert!(list_out.status.success());
    let list_json: serde_json::Value = serde_json::from_slice(&list_out.stdout).expect("list JSON");
    assert_eq!(list_json["summary"]["paused_count"], 1);
    assert_eq!(list_json["jobs"][0]["job_id"], job_id);

    // 5. `transfers resume <job_id>` then `transfers cancel <job_id>`
    let resume_out = run_cli(&bus_name, &["transfers", "resume", &job_id]).await;
    assert!(resume_out.status.success());
    let resume_json: serde_json::Value =
        serde_json::from_slice(&resume_out.stdout).expect("resume JSON");
    assert_eq!(resume_json["affected"], 1);

    tokio::time::sleep(Duration::from_millis(60)).await;

    let cancel_out = run_cli(&bus_name, &["transfers", "cancel", &job_id]).await;
    assert!(cancel_out.status.success());
    let cancel_json: serde_json::Value =
        serde_json::from_slice(&cancel_out.stdout).expect("cancel JSON");
    assert_eq!(cancel_json["cancelled"], true);

    // 6. Reset limits to unlimited and test `transfers upload` completion
    let _ = run_cli(
        &bus_name,
        &[
            "transfers",
            "limit",
            "--upload-kib",
            "0",
            "--download-kib",
            "0",
        ],
    )
    .await;
    let up_path = tmp.path().join("cli-upload.bin");
    fs::write(&up_path, b"hello cli resumable upload").expect("write");
    let up_path_str = up_path.to_string_lossy().into_owned();
    let up_out = run_cli(&bus_name, &["transfers", "upload", &up_path_str]).await;
    assert!(up_out.status.success());

    tokio::time::sleep(Duration::from_millis(300)).await;
    let final_list = run_cli(&bus_name, &["transfers", "list"]).await;
    assert!(final_list.status.success());
    let final_json: serde_json::Value =
        serde_json::from_slice(&final_list.stdout).expect("final list JSON");
    assert!(
        final_json["summary"]["completed_count"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );

    let _ = shutdown_tx.send(());
    daemon_task.await.expect("join").expect("clean shutdown");
}
