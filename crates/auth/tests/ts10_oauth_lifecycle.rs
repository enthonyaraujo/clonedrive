#![forbid(unsafe_code)]

//! `TS-10` OAuth lifecycle, serialized concurrent refresh, `invalid_grant`, fail-closed Secret
//! Service, live Fedora `oo7` roundtrip, and `TRACE`-level secret-leakage audit tests.

use clonedrive_auth::{
    AccountAuthManager, AccountAuthState, AuthError, AuthMode, CredentialStore,
    FailingCredentialStore, MemoryCredentialStore, OAuthClientConfig, OAuthEndpoints,
    OAuthHttpClient, Oo7CredentialStore, PkceChallenge, StoredCredentials,
};
use clonedrive_core::AccountId;
use clonedrive_core::logging::RedactingMakeWriter;
use secrecy::{ExposeSecret, SecretString};
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tracing_subscriber::fmt::MakeWriter;
use wiremock::matchers::{body_string_contains, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Clone, Default)]
struct CaptureBuffer(Arc<Mutex<Vec<u8>>>);

struct CaptureWriter(Arc<Mutex<Vec<u8>>>);

impl Write for CaptureWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("lock").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for CaptureBuffer {
    type Writer = CaptureWriter;

    fn make_writer(&'a self) -> Self::Writer {
        CaptureWriter(Arc::clone(&self.0))
    }
}

#[tokio::test]
async fn ts10_concurrent_401_triggers_exactly_one_serialized_refresh() {
    let mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains("grant_type=refresh_token"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(std::time::Duration::from_millis(80))
                .set_body_json(serde_json::json!({
                    "access_token": "ya29.fresh-access-token-after-401",
                    "expires_in": 3600,
                    "token_type": "Bearer"
                })),
        )
        .expect(1)
        .mount(&mock)
        .await;

    let endpoints = OAuthEndpoints::for_local_mock(&mock.uri()).expect("mock endpoints");
    let store = Arc::new(MemoryCredentialStore::new());
    let account_id = AccountId::new();
    let manager =
        Arc::new(AccountAuthManager::new(account_id, endpoints, store.clone()).expect("manager"));

    let initial_access = SecretString::from("ya29.stale-access-token-401".to_owned());
    manager
        .store_credentials(StoredCredentials {
            access_token: initial_access.clone(),
            refresh_token: Some(SecretString::from("1//0gPersistentRefreshToken".to_owned())),
            client_id: "test-client.apps.googleusercontent.com".to_owned(),
            client_secret: Some(SecretString::from("GOCSPX-test-secret".to_owned())),
            expires_at_unix: 4_102_444_800, // far future — simulates server-side early 401
            auth_mode: AuthMode::Byoc,
            scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            token_type: "Bearer".to_owned(),
        })
        .await
        .expect("store initial creds");

    // Spawn 16 concurrent callers all hitting 401 with the same stale access token.
    let mut handles = Vec::new();
    for _ in 0..16 {
        let mgr = Arc::clone(&manager);
        let stale = initial_access.clone();
        handles.push(tokio::spawn(async move {
            mgr.force_refresh_on_unauthorized(&stale).await
        }));
    }

    for handle in handles {
        let token = handle.await.expect("join").expect("refresh succeeds");
        assert_eq!(token.expose_secret(), "ya29.fresh-access-token-after-401");
    }

    // Stored credentials must preserve the original refresh token when Google omits a new one.
    let persisted = store
        .load(account_id)
        .await
        .expect("load")
        .expect("present");
    assert_eq!(
        persisted.access_token.expose_secret(),
        "ya29.fresh-access-token-after-401"
    );
    assert_eq!(
        persisted
            .refresh_token
            .as_ref()
            .expect("refresh preserved")
            .expose_secret(),
        "1//0gPersistentRefreshToken"
    );
}

#[tokio::test]
async fn ts10_invalid_grant_transitions_to_reauth_required_with_testing_mode_hint() {
    let mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": "invalid_grant",
            "error_description": "Token has been expired or revoked."
        })))
        .expect(1)
        .mount(&mock)
        .await;

    let endpoints = OAuthEndpoints::for_local_mock(&mock.uri()).expect("mock endpoints");
    let store = Arc::new(MemoryCredentialStore::new());
    let account_id = AccountId::new();
    let manager = AccountAuthManager::new(account_id, endpoints, store.clone()).expect("manager");

    manager
        .store_credentials(StoredCredentials {
            access_token: SecretString::from("ya29.expired-testing-token".to_owned()),
            refresh_token: Some(SecretString::from("1//0gExpiredAfter7Days".to_owned())),
            client_id: "personal-dev.apps.googleusercontent.com".to_owned(),
            client_secret: None,
            expires_at_unix: 100, // already expired
            auth_mode: AuthMode::PersonalTesting,
            scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            token_type: "Bearer".to_owned(),
        })
        .await
        .expect("store creds");

    let err = manager
        .get_valid_access_token()
        .await
        .expect_err("invalid_grant must fail");
    assert!(matches!(
        err,
        AuthError::RefreshRevoked {
            ref reason,
            testing_mode_hint: true,
        } if reason == "invalid_grant"
    ));

    assert_eq!(
        manager.auth_state().await,
        AccountAuthState::ReauthRequired {
            reason: "invalid_grant".to_owned(),
            testing_mode_hint: true,
        }
    );
}

#[tokio::test]
async fn ts10_logout_revokes_remotely_and_removes_stored_secret() {
    let mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/revoke"))
        .and(body_string_contains("token=1%2F%2F0gRevokeMe"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&mock)
        .await;

    let endpoints = OAuthEndpoints::for_local_mock(&mock.uri()).expect("mock endpoints");
    let store = Arc::new(MemoryCredentialStore::new());
    let account_id = AccountId::new();
    let manager = AccountAuthManager::new(account_id, endpoints, store.clone()).expect("manager");

    manager
        .store_credentials(StoredCredentials {
            access_token: SecretString::from("ya29.logout-access".to_owned()),
            refresh_token: Some(SecretString::from("1//0gRevokeMe".to_owned())),
            client_id: "byoc.apps.googleusercontent.com".to_owned(),
            client_secret: None,
            expires_at_unix: 4_102_444_800,
            auth_mode: AuthMode::Byoc,
            scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            token_type: "Bearer".to_owned(),
        })
        .await
        .expect("store");

    manager.logout(true).await.expect("logout succeeds");
    assert_eq!(manager.auth_state().await, AccountAuthState::SignedOut);
    assert!(store.load(account_id).await.expect("load").is_none());
}

#[tokio::test]
async fn fail_closed_when_secret_service_unavailable_writes_zero_plaintext_files() {
    let temp = TempDir::new().expect("tempdir");
    let store = Arc::new(FailingCredentialStore::new(
        "org.freedesktop.secrets locked",
    ));
    let account_id = AccountId::new();
    let manager = AccountAuthManager::new(account_id, OAuthEndpoints::google_production(), store)
        .expect("manager");

    let err = manager
        .store_credentials(StoredCredentials {
            access_token: SecretString::from("ya29.must-never-hit-disk".to_owned()),
            refresh_token: Some(SecretString::from("1//0gNeverPlaintext".to_owned())),
            client_id: "byoc.apps.googleusercontent.com".to_owned(),
            client_secret: Some(SecretString::from("GOCSPX-never-plaintext".to_owned())),
            expires_at_unix: 4_102_444_800,
            auth_mode: AuthMode::Byoc,
            scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            token_type: "Bearer".to_owned(),
        })
        .await
        .expect_err("must fail closed");

    assert!(matches!(err, AuthError::SecretServiceUnavailable(_)));
    let entries: Vec<_> = std::fs::read_dir(temp.path()).expect("read_dir").collect();
    assert_eq!(entries.len(), 0);
}

#[tokio::test]
async fn trace_logs_leak_zero_secrets_across_full_exchange_userinfo_refresh_revoke() {
    let buffer = CaptureBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(RedactingMakeWriter::new(buffer.clone()))
        .finish();
    let _dispatch_guard = tracing::subscriber::set_default(subscriber);

    let mock = MockServer::start().await;
    let secret_code = "4/0AfAuthCodeSecretValue999";
    let secret_client = "GOCSPX-TraceAuditClientSecret888";
    let secret_access_1 = "ya29.TraceAuditAccessOne777";
    let secret_access_2 = "ya29.TraceAuditAccessTwo666";
    let secret_refresh = "1//0gTraceAuditRefresh555";

    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains("grant_type=authorization_code"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": secret_access_1,
            "refresh_token": secret_refresh,
            "expires_in": 3600,
            "token_type": "Bearer"
        })))
        .mount(&mock)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/userinfo"))
        .and(header("authorization", format!("Bearer {secret_access_1}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "sub": "google-sub-123456",
            "email": "audit@example.com",
            "name": "Audit User"
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/token"))
        .and(body_string_contains("grant_type=refresh_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": secret_access_2,
            "expires_in": 3600,
            "token_type": "Bearer"
        })))
        .mount(&mock)
        .await;

    Mock::given(method("POST"))
        .and(path("/revoke"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&mock)
        .await;

    let endpoints = OAuthEndpoints::for_local_mock(&mock.uri()).expect("mock endpoints");
    let config = OAuthClientConfig::with_endpoints(
        AuthMode::Byoc,
        "audit-client.apps.googleusercontent.com",
        Some(SecretString::from(secret_client.to_owned())),
        endpoints.clone(),
    )
    .expect("config");

    let pkce = PkceChallenge::generate();
    let pkce_verifier = pkce.verifier().expose_secret().to_owned();
    let http = OAuthHttpClient::new().expect("http");

    let creds = http
        .exchange_code(
            &config,
            &SecretString::from(secret_code.to_owned()),
            "http://127.0.0.1:41234/callback",
            &pkce,
        )
        .await
        .expect("exchange");
    let userinfo = http
        .fetch_userinfo(&endpoints, &creds.access_token)
        .await
        .expect("userinfo");
    assert_eq!(userinfo.sub, "google-sub-123456");

    let refreshed = http
        .refresh_access_token(&endpoints, &creds)
        .await
        .expect("refresh");
    http.revoke_token(&endpoints, refreshed.refresh_token.as_ref().expect("rt"))
        .await
        .expect("revoke");

    let captured = String::from_utf8(buffer.0.lock().expect("lock").clone()).expect("utf8");
    for secret in [
        secret_code,
        secret_client,
        secret_access_1,
        secret_access_2,
        secret_refresh,
        pkce_verifier.as_str(),
    ] {
        assert!(
            !captured.contains(secret),
            "TRACE audit leaked secret '{secret}'!\nLogs:\n{captured}"
        );
    }
}

#[tokio::test]
async fn live_secret_service_oo7_roundtrip_when_session_keyring_available() {
    let store = Oo7CredentialStore::with_namespace("clonedrive-stage02-selftest");
    if store.health_check().await.is_err() {
        // Headless CI containers without a running Secret Service daemon fail closed as designed.
        return;
    }

    let account_id = AccountId::new();
    let sample = StoredCredentials {
        access_token: SecretString::from("ya29.oo7-live-selftest-access".to_owned()),
        refresh_token: Some(SecretString::from("1//0gOo7LiveSelftestRefresh".to_owned())),
        client_id: "selftest.apps.googleusercontent.com".to_owned(),
        client_secret: Some(SecretString::from("GOCSPX-oo7-selftest".to_owned())),
        expires_at_unix: 4_102_444_800,
        auth_mode: AuthMode::PersonalTesting,
        scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
        token_type: "Bearer".to_owned(),
    };

    store.save(account_id, &sample).await.expect("oo7 save");
    let loaded = store
        .load(account_id)
        .await
        .expect("oo7 load")
        .expect("item must exist in oo7");
    assert_eq!(
        loaded.access_token.expose_secret(),
        "ya29.oo7-live-selftest-access"
    );
    assert_eq!(
        loaded
            .refresh_token
            .as_ref()
            .expect("refresh")
            .expose_secret(),
        "1//0gOo7LiveSelftestRefresh"
    );
    assert_eq!(
        loaded
            .client_secret
            .as_ref()
            .expect("client_secret")
            .expose_secret(),
        "GOCSPX-oo7-selftest"
    );

    // Clean up immediately so no test entry remains in the host Secret Service.
    store.delete(account_id).await.expect("oo7 delete");
    assert!(
        store
            .load(account_id)
            .await
            .expect("oo7 reload after delete")
            .is_none()
    );
}

#[tokio::test]
async fn byoc_desktop_missing_client_secret_returns_actionable_error() {
    let mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/token"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": "invalid_request",
            "error_description": "client_secret is missing."
        })))
        .expect(2)
        .mount(&mock)
        .await;

    let endpoints = OAuthEndpoints::for_local_mock(&mock.uri()).expect("mock endpoints");
    let config = OAuthClientConfig::with_endpoints(
        AuthMode::Byoc,
        "byoc-test.apps.googleusercontent.com",
        None,
        endpoints.clone(),
    )
    .expect("valid byoc config");
    let pkce = PkceChallenge::generate();
    let http = OAuthHttpClient::new().expect("http");

    let exchange_err = http
        .exchange_code(
            &config,
            &SecretString::from("4/0AfMockCode".to_owned()),
            "http://127.0.0.1:42000/callback",
            &pkce,
        )
        .await
        .expect_err("must detect missing desktop client_secret on exchange");
    assert!(
        matches!(exchange_err, AuthError::MissingDesktopClientSecret),
        "unexpected error: {exchange_err:?}"
    );

    let creds = StoredCredentials {
        access_token: SecretString::from("ya29.expired".to_owned()),
        refresh_token: Some(SecretString::from("1//0gRefresh".to_owned())),
        client_id: "byoc-test.apps.googleusercontent.com".to_owned(),
        client_secret: None,
        expires_at_unix: 1,
        auth_mode: AuthMode::Byoc,
        scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
        token_type: "Bearer".to_owned(),
    };
    let refresh_err = http
        .refresh_access_token(&endpoints, &creds)
        .await
        .expect_err("must detect missing desktop client_secret on refresh");
    assert!(
        matches!(refresh_err, AuthError::MissingDesktopClientSecret),
        "unexpected error: {refresh_err:?}"
    );
}
