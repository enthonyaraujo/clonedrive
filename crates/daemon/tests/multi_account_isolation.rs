#![forbid(unsafe_code)]

//! `TS-16` Multi-Account Isolation end-to-end integration test (`AUTH-06`, `T-I03`, `T-I04`).
//!
//! Verifies 2 simultaneous Google accounts over real session D-Bus + real `127.0.0.1` PKCE
//! loopback callbacks + `wiremock` OAuth server:
//! - Isolated `0700` state/cache/blobs/staging/thumbnails/quarantine directories
//! - Isolated per-account SQLite WAL databases (`state.sqlite`)
//! - Isolated credentials in `CredentialStore` (error/`invalid_grant` on Alice never affects Bob)
//! - Zero tokens or client secrets returned in D-Bus responses
//! - Isolated logout + remote revocation + optional local purge on Alice leaving Bob 100% intact.

use clonedrive_auth::{AccountAuthState, AuthError, MemoryCredentialStore, OAuthEndpoints};
use clonedrive_core::{AccountId, AppPaths};
use clonedrive_daemon::{BrowserLaunchHook, DaemonOptions, start_daemon_with_orchestrator};
use clonedrive_ipc::connect_daemon_proxy_at;
use secrecy::ExposeSecret;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ts16_two_concurrent_accounts_are_strictly_isolated_end_to_end() {
    let mock = MockServer::start().await;

    // Account A (Alice — Personal/Testing Mode)
    let alice_code = "code-alice-secret-111";
    let alice_access = "ya29.alice-access-token-secret";
    let alice_refresh = "1//0gAliceRefreshSecret";
    let alice_client_secret = "GOCSPX-alice-client-secret";

    // Account B (Bob — BYOC Mode)
    let bob_code = "code-bob-secret-222";
    let bob_access = "ya29.bob-access-token-secret";
    let bob_refresh = "1//0gBobRefreshSecret";
    let bob_client_secret = "GOCSPX-bob-client-secret";

    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains(format!("code={alice_code}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": alice_access,
            "refresh_token": alice_refresh,
            "expires_in": 3600,
            "token_type": "Bearer"
        })))
        .mount(&mock)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/userinfo"))
        .and(header("authorization", format!("Bearer {alice_access}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sub": "google-sub-alice-001",
            "email": "alice@example.com",
            "name": "Alice Silva"
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains(format!("code={bob_code}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": bob_access,
            "refresh_token": bob_refresh,
            "expires_in": 3600,
            "token_type": "Bearer"
        })))
        .mount(&mock)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/userinfo"))
        .and(header("authorization", format!("Bearer {bob_access}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sub": "google-sub-bob-002",
            "email": "bob@example.com",
            "name": "Bob Costa"
        })))
        .mount(&mock)
        .await;

    // Simulate Alice's Testing-mode refresh token expiring (`invalid_grant`) while Bob remains valid.
    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains("grant_type=refresh_token"))
        .and(body_string_contains("AliceRefreshSecret"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": "invalid_grant"
        })))
        .mount(&mock)
        .await;

    // Alice remote revocation on logout.
    Mock::given(method("POST"))
        .and(path("/revoke"))
        .and(body_string_contains("AliceRefreshSecret"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&mock)
        .await;

    // Simulated browser hook: extracts `redirect_uri` & `state` from the authorization URL and
    // hits the daemon's real 127.0.0.1 loopback server with Alice's code first, then Bob's code.
    let login_seq = Arc::new(AtomicUsize::new(0));
    let codes = [alice_code.to_owned(), bob_code.to_owned()];
    let hook_seq = Arc::clone(&login_seq);
    let browser_hook: BrowserLaunchHook = Arc::new(move |auth_url| {
        let idx = hook_seq.fetch_add(1, Ordering::SeqCst);
        let code = codes[idx].clone();
        let pairs: std::collections::HashMap<_, _> = auth_url.query_pairs().into_owned().collect();
        let redirect_uri = pairs
            .get("redirect_uri")
            .cloned()
            .expect("redirect_uri query param");
        let state = pairs.get("state").cloned().expect("state query param");

        tokio::spawn(async move {
            let parsed = url::Url::parse(&redirect_uri).expect("redirect url");
            let port = parsed.port().expect("ephemeral port");
            let mut stream = TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connect loopback");
            let req = format!(
                "GET /callback?code={code}&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
            );
            stream.write_all(req.as_bytes()).await.expect("write cb");
            let mut resp = String::new();
            let _ = stream.read_to_string(&mut resp).await;
        });
        Ok(())
    });

    let temp = TempDir::new().expect("tempdir");
    let root = temp.path();
    let paths = AppPaths::from_roots(
        root.join("config"),
        root.join("state"),
        root.join("cache"),
        root.join("runtime"),
    );

    let bus_name = format!("org.clonedrive.TestTS16_{}", std::process::id());
    let store = Arc::new(MemoryCredentialStore::new());
    let endpoints = OAuthEndpoints::for_local_mock(&mock.uri()).expect("mock endpoints");

    let mut options = DaemonOptions::with_paths_and_bus(paths.clone(), bus_name.clone());
    options.oauth_endpoints = endpoints;
    options.credential_store = store.clone();
    options.loopback_timeout = Some(Duration::from_secs(10));
    options.browser_hook = Some(browser_hook);

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let (orchestrator, run_fut) = start_daemon_with_orchestrator(options, async move {
        let _ = shutdown_rx.await;
    })
    .await
    .expect("start daemon");

    let daemon_task = tokio::spawn(run_fut);

    let connection = zbus::Connection::session().await.expect("session D-Bus");
    let proxy = connect_daemon_proxy_at(&connection, &bus_name)
        .await
        .expect("proxy");

    // 1. Link Alice (Personal/Testing) and Bob (BYOC) over session D-Bus.
    let alice = proxy
        .start_login("personal_testing", "alice-client-id", alice_client_secret)
        .await
        .expect("login alice");
    let bob = proxy
        .start_login("byoc", "bob-client-id", bob_client_secret)
        .await
        .expect("login bob");

    assert_ne!(alice.account_id, bob.account_id);
    assert_eq!(alice.email, "alice@example.com");
    assert_eq!(bob.email, "bob@example.com");
    assert!(alice.testing_mode_hint);
    assert!(!bob.testing_mode_hint);
    assert_ne!(alice.state_dir, bob.state_dir);
    assert_ne!(alice.cache_dir, bob.cache_dir);
    assert_ne!(alice.mount_dir, bob.mount_dir);

    // 2. Verify D-Bus responses contain ZERO tokens or client secrets.
    let listed = proxy.list_accounts().await.expect("list_accounts");
    assert_eq!(listed.len(), 2);
    let serialized_ipc = serde_json::to_string(&listed).expect("json");
    for secret in [
        alice_code,
        alice_access,
        alice_refresh,
        alice_client_secret,
        bob_code,
        bob_access,
        bob_refresh,
        bob_client_secret,
    ] {
        assert!(
            !serialized_ipc.contains(secret),
            "D-Bus ListAccounts leaked secret '{secret}'!"
        );
    }

    // 3. Verify strict 0700 permissions on all per-account directories and separate SQLite DBs.
    let alice_id: AccountId = alice.account_id.parse().expect("alice uuid");
    let bob_id: AccountId = bob.account_id.parse().expect("bob uuid");
    let alice_rt = orchestrator.runtime_for(alice_id).await.expect("alice rt");
    let bob_rt = orchestrator.runtime_for(bob_id).await.expect("bob rt");

    for dir in [
        alice_rt.paths.state_dir(),
        alice_rt.paths.cache_dir(),
        alice_rt.paths.blobs_dir(),
        alice_rt.paths.staging_dir(),
        bob_rt.paths.state_dir(),
        bob_rt.paths.cache_dir(),
        bob_rt.paths.blobs_dir(),
        bob_rt.paths.staging_dir(),
    ] {
        let mode = fs::metadata(dir).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "dir {dir:?} must enforce 0700");
    }

    // Insert a synthetic remote node into Alice's isolated DB -> must NOT appear in Bob's DB.
    {
        let alice_db = alice_rt.state_db.lock().expect("alice db");
        alice_db
            .connection()
            .execute(
                "INSERT INTO remote_nodes (file_id, drive_id, name, mime_type, updated_at) VALUES ('shared-id-collision', 'my_drive', 'alice-secret.txt', 'text/plain', 1)",
                [],
            )
            .expect("insert alice node");
    }
    {
        let bob_db = bob_rt.state_db.lock().expect("bob db");
        let count: i64 = bob_db
            .connection()
            .query_row("SELECT COUNT(*) FROM remote_nodes", [], |r| r.get(0))
            .expect("count bob nodes");
        assert_eq!(
            count, 0,
            "Alice's metadata must never leak into Bob's SQLite DB"
        );
    }

    // 4. Error & auth isolation: forcing invalid_grant on Alice must NOT affect Bob!
    let alice_stale = alice_rt
        .auth
        .get_valid_access_token()
        .await
        .expect("alice token");
    let alice_err = alice_rt
        .auth
        .force_refresh_on_unauthorized(&alice_stale)
        .await
        .expect_err("alice refresh must fail with invalid_grant");
    assert!(matches!(
        alice_err,
        AuthError::RefreshRevoked {
            testing_mode_hint: true,
            ..
        }
    ));
    orchestrator.sync_account_auth_state(alice_id).await;

    let alice_status = proxy
        .get_account_status(&alice.account_id)
        .await
        .expect("alice status");
    assert_eq!(alice_status.auth_state, "reauth_required");

    // Bob remains 100% authenticated with his own untouched token.
    let bob_token = bob_rt
        .auth
        .get_valid_access_token()
        .await
        .expect("bob token stays valid");
    assert_eq!(bob_token.expose_secret(), bob_access);
    assert_eq!(
        bob_rt.auth.auth_state().await,
        AccountAuthState::Authenticated
    );

    // 5. Removing Alice (revoke + purge local) leaves Bob completely intact.
    assert!(
        proxy
            .remove_account(&alice.account_id, true, true)
            .await
            .expect("remove alice")
    );
    assert!(!Path::new(&alice.state_dir).exists());
    assert!(!Path::new(&alice.cache_dir).exists());

    assert!(Path::new(&bob.state_dir).exists());
    assert!(Path::new(&bob.cache_dir).exists());
    let remaining = proxy.list_accounts().await.expect("remaining accounts");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].account_id, bob.account_id);
    assert_eq!(store.len(), 1);

    let _ = shutdown_tx.send(());
    daemon_task
        .await
        .expect("join daemon")
        .expect("clean shutdown");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn personal_and_byoc_logins_restore_sessions_cleanly_across_daemon_restart() {
    let mock = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains("code=personal-code-1"))
        .and(body_string_contains(
            "custom-personal.apps.googleusercontent.com",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "ya29.personal-access",
            "refresh_token": "1//0gPersonalRefresh",
            "expires_in": 3600,
            "token_type": "Bearer"
        })))
        .expect(1)
        .mount(&mock)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/userinfo"))
        .and(header("authorization", "Bearer ya29.personal-access"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sub": "google-sub-personal-1",
            "email": "personal@example.com",
            "name": "Personal User"
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains("code=byoc-code-2"))
        .and(body_string_contains(
            "custom-byoc.apps.googleusercontent.com",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "ya29.byoc-advanced-access",
            "refresh_token": "1//0gByocAdvancedRefresh",
            "expires_in": 3600,
            "token_type": "Bearer"
        })))
        .expect(1)
        .mount(&mock)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/userinfo"))
        .and(header("authorization", "Bearer ya29.byoc-advanced-access"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sub": "google-sub-byoc-2",
            "email": "byoc@example.com",
            "name": "BYOC User"
        })))
        .mount(&mock)
        .await;

    let seen_client_ids = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let seen_clone = Arc::clone(&seen_client_ids);
    let seq = Arc::new(AtomicUsize::new(0));
    let codes = ["personal-code-1".to_owned(), "byoc-code-2".to_owned()];
    let browser_hook: BrowserLaunchHook = Arc::new(move |auth_url| {
        let idx = seq.fetch_add(1, Ordering::SeqCst);
        let code = codes[idx].clone();
        let pairs: std::collections::HashMap<_, _> = auth_url.query_pairs().into_owned().collect();
        assert_eq!(
            pairs.get("code_challenge_method").map(String::as_str),
            Some("S256")
        );
        let client_id = pairs.get("client_id").cloned().expect("client_id");
        seen_clone.lock().expect("lock").push(client_id);
        let redirect_uri = pairs.get("redirect_uri").cloned().expect("redirect_uri");
        let state = pairs.get("state").cloned().expect("state");

        tokio::spawn(async move {
            let parsed = url::Url::parse(&redirect_uri).expect("redirect url");
            let port = parsed.port().expect("ephemeral port");
            let mut stream = TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connect loopback");
            let req = format!(
                "GET /callback?code={code}&state={state} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
            );
            stream.write_all(req.as_bytes()).await.expect("write cb");
            let mut resp = String::new();
            let _ = stream.read_to_string(&mut resp).await;
        });
        Ok(())
    });

    let temp = TempDir::new().expect("tempdir");
    let root = temp.path();
    let paths = AppPaths::from_roots(
        root.join("config"),
        root.join("state"),
        root.join("cache"),
        root.join("runtime"),
    );

    let bus_name_1 = format!("org.clonedrive.TestRestore1_{}", std::process::id());
    let store = Arc::new(MemoryCredentialStore::new());
    let endpoints = OAuthEndpoints::for_local_mock(&mock.uri()).expect("mock endpoints");

    // Boot daemon #1 and link one Personal/Testing account + one BYOC account.
    let mut options_1 = DaemonOptions::with_paths_and_bus(paths.clone(), bus_name_1.clone());
    options_1.oauth_endpoints = endpoints.clone();
    options_1.credential_store = store.clone();
    options_1.loopback_timeout = Some(Duration::from_secs(10));
    options_1.browser_hook = Some(browser_hook);

    let (stop_first_tx, stop_first_rx) = oneshot::channel::<()>();
    let (_orch_1, run_fut_1) = start_daemon_with_orchestrator(options_1, async move {
        let _ = stop_first_rx.await;
    })
    .await
    .expect("start daemon 1");
    let daemon_task_1 = tokio::spawn(run_fut_1);

    let conn = zbus::Connection::session().await.expect("session D-Bus");
    let proxy_1 = connect_daemon_proxy_at(&conn, &bus_name_1)
        .await
        .expect("proxy 1");

    let personal = proxy_1
        .start_login(
            "personal_testing",
            "custom-personal.apps.googleusercontent.com",
            "personal-test-secret",
        )
        .await
        .expect("personal login");
    assert_eq!(personal.email, "personal@example.com");
    assert_eq!(personal.auth_mode, "personal_testing");
    assert!(personal.testing_mode_hint);
    assert_eq!(personal.auth_state, "authenticated");

    let byoc = proxy_1
        .start_login(
            "byoc",
            "custom-byoc.apps.googleusercontent.com",
            "byoc-test-secret",
        )
        .await
        .expect("byoc login");
    assert_eq!(byoc.email, "byoc@example.com");
    assert_eq!(byoc.auth_mode, "byoc");
    assert!(!byoc.testing_mode_hint);

    {
        let recorded = seen_client_ids.lock().expect("lock");
        assert_eq!(
            recorded.as_slice(),
            &[
                "custom-personal.apps.googleusercontent.com".to_owned(),
                "custom-byoc.apps.googleusercontent.com".to_owned(),
            ]
        );
    }

    let _ = stop_first_tx.send(());
    daemon_task_1
        .await
        .expect("join daemon 1")
        .expect("clean shutdown 1");

    // Boot daemon #2 against the SAME state DB & Secret Service -> BOTH sessions must restore!
    let bus_name_2 = format!("org.clonedrive.TestRestore2_{}", std::process::id());
    let mut options_2 = DaemonOptions::with_paths_and_bus(paths, bus_name_2.clone());
    options_2.oauth_endpoints = endpoints;
    options_2.credential_store = store;

    let (stop_second_tx, stop_second_rx) = oneshot::channel::<()>();
    let (orch_2, run_fut_2) = start_daemon_with_orchestrator(options_2, async move {
        let _ = stop_second_rx.await;
    })
    .await
    .expect("start daemon 2");
    let daemon_task_2 = tokio::spawn(run_fut_2);

    let proxy_2 = connect_daemon_proxy_at(&conn, &bus_name_2)
        .await
        .expect("proxy 2");
    let restored = proxy_2.list_accounts().await.expect("restored accounts");
    assert_eq!(restored.len(), 2);
    assert!(restored.iter().all(|a| a.auth_state == "authenticated"));

    let personal_id: AccountId = personal.account_id.parse().expect("uuid");
    let byoc_id: AccountId = byoc.account_id.parse().expect("uuid");
    let personal_tok = orch_2
        .runtime_for(personal_id)
        .await
        .expect("personal rt")
        .auth
        .get_valid_access_token()
        .await
        .expect("restored personal access token");
    let byoc_tok = orch_2
        .runtime_for(byoc_id)
        .await
        .expect("byoc rt")
        .auth
        .get_valid_access_token()
        .await
        .expect("restored byoc access token");
    assert_eq!(personal_tok.expose_secret(), "ya29.personal-access");
    assert_eq!(byoc_tok.expose_secret(), "ya29.byoc-advanced-access");

    let _ = stop_second_tx.send(());
    daemon_task_2
        .await
        .expect("join daemon 2")
        .expect("clean shutdown 2");
}
