#![forbid(unsafe_code)]

use std::fs;
use std::process::Command;
use tempfile::TempDir;

#[test]
fn t81_cli_autostart_and_workspace_open_stub_security() {
    let tmp = TempDir::new().expect("tempdir");
    let xdg_cfg = tmp.path().join("xdg_config");
    let cli = env!("CARGO_BIN_EXE_clonedrive-cli");

    // 1. Autostart status -> enable -> status -> disable (isolated XDG_CONFIG_HOME)
    let out_enable = Command::new(cli)
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .args(["--json", "autostart", "enable"])
        .output()
        .expect("run autostart enable");
    assert!(
        out_enable.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_enable.stderr)
    );
    let enabled_json: serde_json::Value =
        serde_json::from_slice(&out_enable.stdout).expect("parse enable json");
    assert_eq!(enabled_json["enabled"], true);

    let out_disable = Command::new(cli)
        .env("XDG_CONFIG_HOME", &xdg_cfg)
        .args(["--json", "autostart", "disable"])
        .output()
        .expect("run autostart disable");
    assert!(out_disable.status.success());
    let disabled_json: serde_json::Value =
        serde_json::from_slice(&out_disable.stdout).expect("parse disable json");
    assert_eq!(disabled_json["enabled"], false);

    // 2. Valid Workspace .gdoc stub -> validated cleanly via `--dry-run --json`
    let valid_stub = tmp.path().join("Architecture.gdoc");
    fs::write(
        &valid_stub,
        r#"{"doc_id":"doc_1","name":"Architecture","mime_type":"application/vnd.google-apps.document","url":"https://docs.google.com/document/d/doc_1/edit","read_only":true}"#,
    )
    .expect("write valid stub");
    let out_ok = Command::new(cli)
        .args(["--json", "open-stub", "--dry-run"])
        .arg(&valid_stub)
        .output()
        .expect("run open-stub valid");
    assert!(
        out_ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_ok.stderr)
    );
    let ok_json: serde_json::Value = serde_json::from_slice(&out_ok.stdout).expect("json");
    assert_eq!(
        ok_json["url"],
        "https://docs.google.com/document/d/doc_1/edit"
    );
    assert_eq!(ok_json["opened"], false);

    // 3. Malicious stub URL (`javascript:` / `file://` / untrusted host) MUST fail closed (`T-E03`)
    for evil_url in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "http://docs.google.com/document/d/1/edit",
        "https://evil.example.com/phish",
    ] {
        let evil_stub = tmp.path().join("evil.gdoc");
        fs::write(
            &evil_stub,
            format!(r#"{{"doc_id":"1","name":"x","url":"{evil_url}"}}"#),
        )
        .expect("write evil stub");
        let out_bad = Command::new(cli)
            .args(["open-stub", "--dry-run"])
            .arg(&evil_stub)
            .output()
            .expect("run open-stub evil");
        assert!(
            !out_bad.status.success(),
            "T-E03: malicious URL '{evil_url}' must be rejected"
        );
    }
}
