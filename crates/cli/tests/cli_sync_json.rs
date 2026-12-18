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
async fn t54_cli_sync_subcommands_validate_selective_conflicts_and_td01_mass_delete_gate() {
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
        st.seed_folder("cli_docs", "Docs", "root", None);
        st.seed_folder("cli_arch", "Archive", "root", None);
        st.seed_file(
            "cli_f1",
            "notes.md",
            "cli_docs",
            "text/markdown",
            b"# Initial Notes".to_vec(),
            None,
        );
        st.seed_file(
            "cli_f2",
            "legacy.txt",
            "cli_arch",
            "text/plain",
            b"keep in cloud".to_vec(),
            None,
        );
        st.seed_folder("cli_bulk", "CliBulk", "root", None);
        for i in 0..6 {
            st.seed_file(
                format!("cb_{i}"),
                format!("doc-{i}.txt"),
                "cli_bulk",
                "text/plain",
                format!("payload {i}").into_bytes(),
                None,
            );
        }
    });

    let registry = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let acct = registry
        .upsert_account(
            "google-sub-cli-t54",
            "cli-t54@example.com",
            "CLI T54 User",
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
                client_id: "cli-t54.apps.googleusercontent.com".to_owned(),
                client_secret: None,
                access_token: SecretString::from("ya29.cli_t54_token".to_owned()),
                refresh_token: Some(SecretString::from("1//cli_t54_refresh".to_owned())),
                token_type: "Bearer".to_owned(),
                expires_at_unix: i64::MAX / 2,
                scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            },
        )
        .await
        .expect("save creds");

    let bus_name = format!("org.clonedrive.TestCliSync{}", std::process::id());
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

    // 1. `sync roots add` (selective mode)
    let sync_dir = tmp.path().join("cli_sync_root");
    let sync_dir_str = sync_dir.to_string_lossy().into_owned();
    let add_out = run_cli(
        &bus_name,
        &[
            "sync",
            "roots",
            "add",
            "--local",
            &sync_dir_str,
            "--mode",
            "selective",
            "--subtree",
            "Docs",
            "--subtree",
            "Archive",
        ],
    )
    .await;
    assert!(
        add_out.status.success(),
        "sync roots add failed: {}",
        String::from_utf8_lossy(&add_out.stderr)
    );
    let root_json: serde_json::Value =
        serde_json::from_slice(&add_out.stdout).expect("valid root JSON");
    let root_id = root_json["root_id"].as_str().expect("root_id").to_owned();

    // 2. `sync now` + `sync status`
    let now_out = run_cli(&bus_name, &["sync", "now", &root_id]).await;
    assert!(
        now_out.status.success(),
        "sync now failed: {}",
        String::from_utf8_lossy(&now_out.stderr)
    );
    let runs_json: serde_json::Value =
        serde_json::from_slice(&now_out.stdout).expect("valid sync now JSON");
    assert_eq!(runs_json[0]["downloaded"], 2);

    let status_out = run_cli(&bus_name, &["sync", "status"]).await;
    assert!(status_out.status.success());
    let status_json: serde_json::Value =
        serde_json::from_slice(&status_out.stdout).expect("valid sync status JSON");
    assert_eq!(status_json["roots_total"], 1);

    // 3. `sync pause` and `sync resume`
    let pause_out = run_cli(&bus_name, &["sync", "pause", &root_id]).await;
    assert!(pause_out.status.success());
    let pause_json: serde_json::Value =
        serde_json::from_slice(&pause_out.stdout).expect("valid pause JSON");
    assert_eq!(pause_json["affected"], 1);

    let resume_out = run_cli(&bus_name, &["sync", "resume", &root_id]).await;
    assert!(resume_out.status.success());

    // 4. `sync roots selective` deselecting Archive -> local removed only, cloud untouched
    let sel_out = run_cli(
        &bus_name,
        &[
            "sync",
            "roots",
            "selective",
            &root_id,
            "--mode",
            "selective",
            "--subtree",
            "Docs",
        ],
    )
    .await;
    assert!(sel_out.status.success());
    let desel_now = run_cli(&bus_name, &["sync", "now", &root_id]).await;
    assert!(desel_now.status.success());
    let desel_json: serde_json::Value =
        serde_json::from_slice(&desel_now.stdout).expect("valid deselect now JSON");
    assert_eq!(desel_json[0]["deselected_local_only"], 1);
    assert!(!sync_dir.join("Archive/legacy.txt").exists());
    fake_drive.with_state(|st| {
        assert!(!st.files.get("cli_f2").expect("cli_f2").trashed);
    });

    // 5. Conflict detection + `sync conflicts list` + `sync conflicts resolve --strategy keep_both`
    fs::write(sync_dir.join("Docs/notes.md"), b"# Local CLI edit").expect("edit notes");
    fake_drive.with_state(|st| {
        st.faults
            .toctou_inject_on_upload
            .insert("cli_f1".to_owned(), b"# Remote race edit".to_vec());
    });
    let cf_now = run_cli(&bus_name, &["sync", "now", &root_id]).await;
    assert!(cf_now.status.success());

    let cf_list = run_cli(&bus_name, &["sync", "conflicts", "list"]).await;
    assert!(cf_list.status.success());
    let cf_json: serde_json::Value =
        serde_json::from_slice(&cf_list.stdout).expect("valid conflicts JSON");
    let conflict_id = cf_json[0]["conflict_id"]
        .as_str()
        .expect("conflict_id")
        .to_owned();

    let cf_res = run_cli(
        &bus_name,
        &[
            "sync",
            "conflicts",
            "resolve",
            &conflict_id,
            "--strategy",
            "keep_both",
        ],
    )
    .await;
    assert!(cf_res.status.success());
    let cf_res_json: serde_json::Value =
        serde_json::from_slice(&cf_res.stdout).expect("valid resolve JSON");
    assert_eq!(cf_res_json["resolved"], true);

    // 6. Mass-deletion gate (`T-D01`): 3/6 files (>20% threshold) triggers gate;
    // CLI `confirm-delete` without `--confirm`/`--cancel` MUST fail closed!
    let bulk_dir = tmp.path().join("cli_bulk_root");
    let bulk_dir_str = bulk_dir.to_string_lossy().into_owned();
    let add_bulk = run_cli(
        &bus_name,
        &[
            "sync",
            "roots",
            "add",
            "--local",
            &bulk_dir_str,
            "--remote",
            "cli_bulk",
            "--mode",
            "mirror",
        ],
    )
    .await;
    assert!(add_bulk.status.success());
    let bulk_root_id = serde_json::from_slice::<serde_json::Value>(&add_bulk.stdout)
        .expect("bulk root json")["root_id"]
        .as_str()
        .expect("bulk root_id")
        .to_owned();

    let bulk_sync1 = run_cli(&bus_name, &["sync", "now", &bulk_root_id]).await;
    assert!(bulk_sync1.status.success());
    for i in 0..3 {
        fs::remove_file(bulk_dir.join(format!("doc-{i}.txt"))).expect("rm bulk file");
    }

    let bulk_blocked = run_cli(&bus_name, &["sync", "now", &bulk_root_id]).await;
    assert!(bulk_blocked.status.success());
    let blocked_json: serde_json::Value =
        serde_json::from_slice(&bulk_blocked.stdout).expect("blocked JSON");
    let gate_id = blocked_json[0]["blocked_gate_ids"][0]
        .as_str()
        .expect("gate_id")
        .to_owned();

    // T-D01 fail-closed check: omitting both --confirm and --cancel MUST error!
    let missing_flag = run_cli(&bus_name, &["sync", "confirm-delete", &gate_id]).await;
    assert!(
        !missing_flag.status.success(),
        "T-D01: `sync confirm-delete` must fail closed without explicit --confirm or --cancel"
    );

    // Explicit `--confirm` succeeds and moves 3 remote items to Trash!
    let confirmed = run_cli(
        &bus_name,
        &["sync", "confirm-delete", &gate_id, "--confirm"],
    )
    .await;
    assert!(
        confirmed.status.success(),
        "sync confirm-delete --confirm failed: {}",
        String::from_utf8_lossy(&confirmed.stderr)
    );
    let conf_json: serde_json::Value =
        serde_json::from_slice(&confirmed.stdout).expect("confirm JSON");
    assert_eq!(conf_json["trashed_remote"], 3);

    let _ = shutdown_tx.send(());
    daemon_task
        .await
        .expect("daemon join")
        .expect("daemon clean shutdown");
}
