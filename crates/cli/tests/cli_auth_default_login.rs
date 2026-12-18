#![forbid(unsafe_code)]

//! End-to-end integration test verifying `clonedrive-cli auth login` with user-supplied BYOC
//! credentials uses OAuth 2.0 + PKCE (`S256`) over session D-Bus and fails cleanly when
//! `--client-id` is omitted.

use clonedrive_auth::{MemoryCredentialStore, OAuthEndpoints};
use clonedrive_core::AppPaths;
use clonedrive_daemon::{BrowserLaunchHook, DaemonOptions, start_daemon_with_orchestrator};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

const TEST_BYOC_CLIENT_ID: &str = "user-byoc-test.apps.googleusercontent.com";

async fn spawn_minimal_oauth_mock() -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock oauth listener");
    let addr = listener.local_addr().expect("local addr");
    let base_url = format!("http://{addr}");

    let handle = tokio::spawn(async move {
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut buf = vec![0u8; 8192];
            let Ok(n) = stream.read(&mut buf).await else {
                continue;
            };
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or_default();

            let (status, body) = if first_line.starts_with("POST /token ") {
                assert!(
                    req.contains(TEST_BYOC_CLIENT_ID),
                    "token exchange must use user-supplied BYOC client_id: {req}"
                );
                assert!(
                    req.contains("code_verifier="),
                    "token exchange must include PKCE code_verifier"
                );
                (
                    "200 OK",
                    r#"{"access_token":"ya29.cli-byoc-access","refresh_token":"1//0gCliByocRefresh","expires_in":3600,"token_type":"Bearer"}"#,
                )
            } else if first_line.starts_with("GET /v1/userinfo ") {
                (
                    "200 OK",
                    r#"{"sub":"google-sub-cli-byoc","email":"cli.byoc@example.com","name":"CLI BYOC User"}"#,
                )
            } else {
                ("404 Not Found", r#"{"error":"not_found"}"#)
            };

            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    (base_url, handle)
}

async fn run_cli(bus_name: &str, args: &[&str]) -> std::process::Output {
    let bus = bus_name.to_owned();
    let owned_args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    tokio::task::spawn_blocking(move || {
        let bin = env!("CARGO_BIN_EXE_clonedrive-cli");
        Command::new(bin)
            .arg("--bus-name")
            .arg(bus)
            .arg("--json")
            .env("CLONEDRIVE_TEST_SECRET", "byoc-secret-via-env")
            .args(owned_args)
            .output()
            .expect("spawn clonedrive-cli")
    })
    .await
    .expect("join cli blocking task")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_auth_login_requires_client_id_and_completes_byoc_flow() {
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return;
    }

    let (mock_base, _mock_task) = spawn_minimal_oauth_mock().await;

    let browser_hook: BrowserLaunchHook = Arc::new(move |auth_url| {
        let pairs: std::collections::HashMap<_, _> = auth_url.query_pairs().into_owned().collect();
        assert_eq!(
            pairs.get("client_id").map(String::as_str),
            Some(TEST_BYOC_CLIENT_ID)
        );
        assert_eq!(
            pairs.get("code_challenge_method").map(String::as_str),
            Some("S256")
        );
        let redirect_uri = pairs.get("redirect_uri").cloned().expect("redirect_uri");
        let state = pairs.get("state").cloned().expect("state");

        tokio::spawn(async move {
            let port: u16 = redirect_uri
                .split(':')
                .nth(2)
                .and_then(|rest| rest.split('/').next())
                .and_then(|p| p.parse().ok())
                .expect("ephemeral loopback port");
            let mut stream = TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connect loopback");
            let req = format!(
                "GET /callback?code=cli-byoc-code&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
            );
            stream.write_all(req.as_bytes()).await.expect("write cb");
            let mut resp = String::new();
            let _ = stream.read_to_string(&mut resp).await;
        });
        Ok(())
    });

    let tmp = TempDir::new().expect("tempdir");
    let paths = AppPaths::from_roots(
        tmp.path().join("config"),
        tmp.path().join("state"),
        tmp.path().join("cache"),
        tmp.path().join("runtime"),
    );

    let bus_name = format!("org.clonedrive.TestCliAuthByoc_{}", std::process::id());
    let store = Arc::new(MemoryCredentialStore::new());
    let mut opts = DaemonOptions::with_paths_and_bus(paths, bus_name.clone());
    opts.oauth_endpoints = OAuthEndpoints::for_local_mock(&mock_base).expect("mock endpoints");
    opts.credential_store = store;
    opts.loopback_timeout = Some(Duration::from_secs(10));
    opts.browser_hook = Some(browser_hook);

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let (_orch, run_fut) = start_daemon_with_orchestrator(opts, async move {
        let _ = shutdown_rx.await;
    })
    .await
    .expect("start daemon");
    let daemon_task = tokio::spawn(run_fut);

    // 1. Omitting --client-id must fail cleanly via clap.
    let missing_id = run_cli(&bus_name, &["auth", "login"]).await;
    assert!(
        !missing_id.status.success(),
        "auth login without --client-id must fail"
    );

    // 2. Supplying user BYOC --client-id + --client-secret-env succeeds over D-Bus.
    let out = run_cli(
        &bus_name,
        &[
            "auth",
            "login",
            "--mode",
            "byoc",
            "--client-id",
            TEST_BYOC_CLIENT_ID,
            "--client-secret-env",
            "CLONEDRIVE_TEST_SECRET",
        ],
    )
    .await;
    assert!(
        out.status.success(),
        "cli auth login failed: stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("valid AccountSummary JSON");
    assert_eq!(parsed["email"], "cli.byoc@example.com");
    assert_eq!(parsed["auth_mode"], "byoc");
    assert_eq!(parsed["auth_state"], "authenticated");
    assert_eq!(parsed["testing_mode_hint"], false);

    let _ = shutdown_tx.send(());
    daemon_task
        .await
        .expect("join daemon")
        .expect("clean shutdown");
}
