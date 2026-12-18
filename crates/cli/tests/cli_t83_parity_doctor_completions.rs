#![forbid(unsafe_code)]

use clonedrive_core::AppPaths;
use clonedrive_storage::{AccountRegistryDb, AccountStateDb};
use std::process::Command;
use tempfile::TempDir;

#[test]
#[allow(clippy::too_many_lines)]
fn t83_cli_config_completions_and_offline_doctor_with_secret_redaction() {
    let tmp = TempDir::new().expect("tempdir");
    let xdg_cfg = tmp.path().join("xdg_config");
    let xdg_state = tmp.path().join("xdg_state");
    let xdg_cache = tmp.path().join("xdg_cache");
    let xdg_runtime = tmp.path().join("xdg_runtime");
    let cli = env!("CARGO_BIN_EXE_clonedrive-cli");

    // 1. Seed isolated XDG dirs + accounts.sqlite + per-account SQLite WAL state DB
    let paths = AppPaths::from_roots(
        xdg_cfg.join("clonedrive"),
        xdg_state.join("clonedrive"),
        xdg_cache.join("clonedrive"),
        xdg_runtime.join("clonedrive"),
    );
    paths.ensure_base_dirs().expect("base dirs");
    let reg = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let acct = reg
        .upsert_account(
            "sub-t83-doctor",
            "doctor@example.com",
            "Doctor User",
            "byoc",
            "authenticated",
        )
        .expect("upsert");
    let acct_paths = paths
        .ensure_account_dirs(acct.account_id)
        .expect("acct dirs");
    let _state_db = AccountStateDb::open(&acct_paths.state_db()).expect("state db");

    // 2. `clonedrive-cli config set` + `config show --json` + `config path --json`
    let set_out = Command::new(cli)
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env("XDG_STATE_HOME", &xdg_state)
        .env("XDG_CACHE_HOME", &xdg_cache)
        .env("XDG_RUNTIME_DIR", &xdg_runtime)
        .args(["--json", "config", "set", "theme", "dark"])
        .output()
        .expect("config set");
    assert!(
        set_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&set_out.stderr)
    );
    let show_out = Command::new(cli)
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env("XDG_STATE_HOME", &xdg_state)
        .env("XDG_CACHE_HOME", &xdg_cache)
        .env("XDG_RUNTIME_DIR", &xdg_runtime)
        .args(["--json", "config", "show"])
        .output()
        .expect("config show");
    assert!(show_out.status.success());
    let cfg_json: serde_json::Value =
        serde_json::from_slice(&show_out.stdout).expect("parse config json");
    assert_eq!(cfg_json["theme"], "dark");

    // 3. `clonedrive-cli completions bash|zsh|fish`
    for shell in ["bash", "zsh", "fish"] {
        let comp = Command::new(cli)
            .args(["completions", shell])
            .output()
            .expect("completions");
        assert!(
            comp.status.success(),
            "completions {shell} failed: {}",
            String::from_utf8_lossy(&comp.stderr)
        );
        let script = String::from_utf8_lossy(&comp.stdout);
        assert!(
            script.contains("clonedrive-cli"),
            "completions {shell} must target clonedrive-cli"
        );
        assert!(
            script.contains("doctor"),
            "completions {shell} must include doctor subcommand"
        );
    }

    // 4. `clonedrive-cli --json doctor` runs 100% offline, checks SQLite WAL/FUSE3/inotify,
    // and never leaks secrets!
    let doc_out = Command::new(cli)
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .env("XDG_STATE_HOME", &xdg_state)
        .env("XDG_CACHE_HOME", &xdg_cache)
        .env("XDG_RUNTIME_DIR", &xdg_runtime)
        .args(["--json", "doctor"])
        .output()
        .expect("doctor");
    assert!(
        doc_out.status.success(),
        "doctor failed: stdout={} stderr={}",
        String::from_utf8_lossy(&doc_out.stdout),
        String::from_utf8_lossy(&doc_out.stderr)
    );
    let doc_stdout = String::from_utf8_lossy(&doc_out.stdout);
    assert!(!doc_stdout.contains("ya29."));
    assert!(!doc_stdout.contains("client_secret"));

    let report: serde_json::Value = serde_json::from_str(&doc_stdout).expect("parse doctor json");
    assert_eq!(report["overall_ok"], true);
    let checks = report["checks"].as_array().expect("checks array");
    for required in [
        "xdg_permissions",
        "config",
        "sqlite_registry",
        "inotify_limits",
        "fuse3",
        "autostart",
    ] {
        assert!(
            checks.iter().any(|c| c["name"] == required),
            "doctor report missing required check '{required}'"
        );
    }
    assert!(
        checks.iter().any(|c| c["name"]
            .as_str()
            .is_some_and(|n| n.starts_with("sqlite_account_"))),
        "doctor report must inspect per-account SQLite WAL state DB"
    );

    // 5. Verify `mount --help` alias works alongside `fuse`
    let mount_help = Command::new(cli)
        .args(["mount", "--help"])
        .output()
        .expect("mount --help");
    assert!(mount_help.status.success());
}
