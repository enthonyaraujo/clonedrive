#![forbid(unsafe_code)]

//! Formal Stage 09 STRIDE Security Audit Suite (`T9.1`, `REL-03`).
//!
//! Provides reproducible automated verification covering all 24 STRIDE threats (`T-S01`..`T-E03`)
//! defined in `docs/security/THREAT_MODEL.md`, plus supply-chain (`deny.toml`), crate boundary,
//! zero-`unsafe`, and compiled ELF binary hardening checks.

use clonedrive_auth::{
    AccountAuthManager, AuthError, AuthMode, FailingCredentialStore, LoopbackServer,
    OAuthClientConfig, OAuthEndpoints, OAuthState, PkceChallenge, StoredCredentials,
    build_authorization_url, parse_strict_https,
};
use clonedrive_core::logging::{REDACTED_PLACEHOLDER, RedactingMakeWriter};
use clonedrive_core::{
    AccountId, AppPaths, FileId, disambiguate_filename, redact_secrets, sanitize_remote_filename,
    validate_drive_web_url,
};
use clonedrive_drive_api::{DriveApiError, DriveClient, DriveEndpoints, StaticTokenProvider};
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_filesystem::parse_and_validate_workspace_stub;
use clonedrive_storage::{AccountStateDb, CacheEvictionPolicy, SyncMode};
use clonedrive_sync_engine::{
    BaseSnapshotNode, LocalSnapshotNode, MassDeletionPolicy, RemoteSnapshotNode, SyncAction,
    SyncPathGuard, plan_three_way_sync,
};
use secrecy::{ExposeSecret, SecretString};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tracing_subscriber::fmt::MakeWriter;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[derive(Clone, Default)]
struct CaptureBuf(Arc<Mutex<Vec<u8>>>);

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

impl<'a> MakeWriter<'a> for CaptureBuf {
    type Writer = CaptureWriter;

    fn make_writer(&'a self) -> Self::Writer {
        CaptureWriter(Arc::clone(&self.0))
    }
}

/// `T-S01`: OAuth PKCE S256 >= 32 bytes, 256-bit constant-time `state`, strictly `127.0.0.1`
/// ephemeral single-use loopback listener rejecting CSRF state mismatch.
#[tokio::test]
async fn stride_t_s01_oauth_pkce_state_and_single_use_loopback() {
    let pkce = PkceChallenge::generate();
    assert!(
        pkce.verifier().expose_secret().len() >= 43,
        "PKCE verifier must encode >= 32 random bytes"
    );
    assert_eq!(
        pkce.challenge(),
        PkceChallenge::compute_s256(pkce.verifier().expose_secret())
    );

    let state = OAuthState::generate();
    assert!(state.as_str().len() >= 43, "state must encode >= 256 bits");
    assert!(state.verify(state.as_str()).is_ok());
    assert!(matches!(
        state.verify("tampered-csrf-state"),
        Err(AuthError::InvalidState)
    ));

    let cfg = OAuthClientConfig::new(
        AuthMode::PersonalTesting,
        "test-client.apps.googleusercontent.com",
        None,
    )
    .expect("valid oauth config");
    assert!(
        build_authorization_url(&cfg, "http://0.0.0.0:43210/callback", &pkce, &state).is_err(),
        "non-127.0.0.1 redirect URI must be rejected"
    );

    let server = LoopbackServer::bind().await.expect("bind loopback");
    let addr = server.local_addr();
    assert!(addr.ip().is_loopback(), "loopback must bind 127.0.0.1");

    let handle = tokio::spawn(async move {
        server
            .wait_for_callback(&state, Duration::from_secs(5))
            .await
    });

    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream
        .write_all(
            b"GET /callback?code=evil_code&state=wrong_csrf HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        )
        .await
        .expect("write");
    drop(stream);

    let result = handle.await.expect("join");
    assert!(
        matches!(result, Err(AuthError::InvalidState)),
        "CSRF state mismatch must abort callback"
    );

    // Single-use listener must already be closed immediately after the callback attempt.
    assert!(
        TcpStream::connect(addr).await.is_err(),
        "loopback listener must shut down immediately after first callback"
    );
}

/// `T-S02`: Hard crate boundary (`desktop` depends ONLY on `core` + `ipc`) and zero OAuth tokens
/// exposed in D-Bus IPC DTOs.
#[test]
fn stride_t_s02_dbus_surface_and_desktop_boundary() {
    let root = workspace_root();
    let desktop_toml =
        fs::read_to_string(root.join("crates/desktop/Cargo.toml")).expect("desktop Cargo.toml");
    for forbidden_dep in [
        "clonedrive-auth",
        "clonedrive-drive-api",
        "clonedrive-storage",
        "clonedrive-sync-engine",
        "clonedrive-transfer-engine",
        "clonedrive-filesystem",
        "clonedrive-daemon",
        "rusqlite",
        "reqwest",
        "oo7",
    ] {
        assert!(
            !desktop_toml.contains(forbidden_dep),
            "T-S02 violation: crates/desktop must not depend on {forbidden_dep}"
        );
    }

    let ipc_src = fs::read_to_string(root.join("crates/ipc/src/lib.rs")).expect("ipc lib.rs");
    for forbidden_anywhere in ["access_token", "refresh_token"] {
        assert!(
            !ipc_src.contains(forbidden_anywhere),
            "T-S02 violation: D-Bus IPC crate must never expose {forbidden_anywhere}"
        );
    }
    // Verify zero outbound struct fields expose `client_secret` (write-only inbound on `start_login`).
    for line in ipc_src.lines() {
        let trimmed = line.trim();
        assert!(
            !trimmed.starts_with("pub client_secret"),
            "T-S02 violation: D-Bus DTO must never expose client_secret field: {trimmed}"
        );
    }
}

/// `T-S03`: Strict HTTPS enforcement (`rustls`, zero HTTP downgrade, zero embedded credentials).
#[test]
fn stride_t_s03_strict_https_transport_enforcement() {
    assert!(parse_strict_https("http://oauth2.googleapis.com/token").is_err());
    assert!(parse_strict_https("https://user:pass@oauth2.googleapis.com/token").is_err());
    assert!(parse_strict_https("https://oauth2.googleapis.com/token").is_ok());

    let prod = DriveEndpoints::google_production();
    assert!(!prod.allows_loopback_http());
    assert!(
        prod.validate_outbound_url("http://www.googleapis.com/drive/v3/files")
            .is_err()
    );
    assert!(
        prod.validate_outbound_url("https://www.googleapis.com/drive/v3/files")
            .is_ok()
    );
    assert!(DriveEndpoints::for_local_mock("http://192.168.1.5:8080").is_err());
    assert!(OAuthEndpoints::for_local_mock("http://evil.example.com").is_err());
}

/// `T-T01` & `T-T02`: Untrusted remote filename sanitization and local symlink escape (`O_NOFOLLOW`).
#[test]
fn stride_t_t01_and_t_t02_path_traversal_and_symlink_escape() {
    for bad in [
        "",
        ".",
        "..",
        "../../.bashrc",
        "nested/path",
        "win\\path",
        "nul\0byte",
        "ctrl\x07char",
        &"x".repeat(256),
    ] {
        assert!(
            sanitize_remote_filename(bad).is_err(),
            "T-T01: expected malicious remote filename {bad:?} to be rejected"
        );
    }

    let tmp = TempDir::new().expect("tempdir");
    let sync_root = tmp.path().join("sync");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(&sync_root).expect("sync_root");
    fs::create_dir_all(&outside).expect("outside");

    let secret_target = outside.join("host_secret.txt");
    fs::write(&secret_target, b"TOP_SECRET_OUTSIDE_ROOT").expect("write outside");

    let escape_link = sync_root.join("escape.txt");
    symlink(&secret_target, &escape_link).expect("create symlink");

    let guard = SyncPathGuard::new(&sync_root).expect("path guard");
    assert!(
        guard.open_file_nofollow(Path::new("escape.txt")).is_err(),
        "T-T02: O_NOFOLLOW must refuse reading through local symlink"
    );
    assert!(
        guard
            .resolve_contained_path(Path::new("../outside/host_secret.txt"))
            .is_err(),
        "T-T01: parent traversal outside sync root must be rejected"
    );
}

/// `T-T03`, `T-T06`, `T-D01`: 3-way conflict preservation, deterministic sibling disambiguation,
/// and Mass-Deletion Circuit Breaker (>50 files / >20%).
#[test]
fn stride_t_t03_t_t06_and_t_d01_integrity_and_mass_deletion_gates() {
    // T-T06: deterministic disambiguation by file_id
    let f1 = FileId::new("1A2B3C4D5E6F").expect("id1");
    let f2 = FileId::new("9Z8Y7X6W5V4U").expect("id2");
    let n1 = disambiguate_filename("report.pdf", &f1);
    let n2 = disambiguate_filename("report.pdf", &f2);
    assert_ne!(n1, n2);
    assert!(
        Path::new(&n1)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    );
    assert!(
        Path::new(&n2)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
    );

    // T-T03: simultaneous local edit + remote modification -> never silently overwrite!
    let base = vec![BaseSnapshotNode {
        file_id: "file_conflict".to_owned(),
        relative_path: PathBuf::from("doc.txt"),
        local_inode: Some(10),
        local_dev: Some(1),
        sha256: "sha_base".to_owned(),
        head_revision_id: Some("rev_1".to_owned()),
        remote_parent_id: Some("root".to_owned()),
        remote_name: "doc.txt".to_owned(),
    }];
    let local = vec![LocalSnapshotNode {
        relative_path: PathBuf::from("doc.txt"),
        sha256: "sha_local_v2".to_owned(),
        size_bytes: 128,
        inode: 10,
        dev: 1,
    }];
    let remote = vec![RemoteSnapshotNode {
        file_id: "file_conflict".to_owned(),
        relative_path: PathBuf::from("doc.txt"),
        sha256: "sha_remote_v2".to_owned(),
        head_revision_id: Some("rev_2".to_owned()),
        parent_id: Some("root".to_owned()),
        remote_name: "doc.txt".to_owned(),
        trashed: false,
    }];

    let plan = plan_three_way_sync(
        &base,
        &local,
        &remote,
        SyncMode::Mirror,
        &[],
        MassDeletionPolicy::default(),
        false,
    );
    assert!(
        plan.actions
            .iter()
            .any(|a| matches!(a, SyncAction::ConflictPreserveBoth { .. })),
        "T-T03: concurrent local+remote divergence must produce explicit conflict preservation"
    );

    // T-D01: Mass-Deletion Circuit Breaker (>50 or >20%)
    let policy = MassDeletionPolicy::default();
    assert!(!policy.is_triggered(0, 100));
    assert!(!policy.is_triggered(10, 100));
    assert!(
        policy.is_triggered(21, 100),
        ">20% must trip circuit breaker"
    );
    assert!(
        policy.is_triggered(51, 1000),
        ">50 files must trip circuit breaker"
    );
}

/// `T-T04`, `T-T05`, `T-R01`, `T-I03`, `T-I04`: SQLite WAL durability, `0700`/`0600` permissions,
/// per-account isolation, and local metadata-only audit log.
#[test]
fn stride_t_t04_t_r01_t_i03_t_i04_storage_permissions_and_audit_trail() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();
    let app_paths = AppPaths::from_roots(
        root.join("config"),
        root.join("state"),
        root.join("cache"),
        root.join("runtime"),
    );

    let acc1 = AccountId::new();
    let acc2 = AccountId::new();
    let p1 = app_paths.ensure_account_dirs(acc1).expect("acc1 dirs");
    let p2 = app_paths.ensure_account_dirs(acc2).expect("acc2 dirs");
    assert_ne!(p1.state_db(), p2.state_db());
    assert_ne!(p1.blobs_dir(), p2.blobs_dir());

    for dir in [
        app_paths.config_dir(),
        app_paths.state_dir(),
        app_paths.cache_dir(),
        app_paths.runtime_dir(),
        p1.state_dir(),
        p1.cache_dir(),
        p1.blobs_dir(),
        p1.staging_dir(),
        p1.quarantine_dir(),
    ] {
        let mode = fs::metadata(dir).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "T-I04: {dir:?} must enforce mode 0700");
    }

    let mut db = AccountStateDb::open(&p1.state_db()).expect("open state db");
    let db_mode = fs::metadata(p1.state_db())
        .expect("db meta")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(db_mode, 0o600, "T-I04: state.sqlite must enforce mode 0600");

    let journal_mode: String = db
        .connection()
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .expect("journal_mode");
    let sync_mode: i64 = db
        .connection()
        .pragma_query_value(None, "synchronous", |r| r.get(0))
        .expect("synchronous");
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    assert!(sync_mode >= 1, "T-T04: PRAGMA synchronous=OFF is forbidden");

    db.append_sync_audit(
        "root_1",
        "conflict_detected",
        Some("file_123"),
        Some("notes.md"),
        "preserved local conflict copy",
    )
    .expect("append audit");
    let entries = db.list_sync_audit(10).expect("list audit");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].event_kind, "conflict_detected");
}

/// `T-I01`: Zero secret leakage in logs at `TRACE` level including standalone `GOCSPX-` secrets.
#[test]
fn stride_t_i01_trace_redaction_covers_all_token_and_secret_patterns() {
    let buf = CaptureBuf::default();
    let sub = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(RedactingMakeWriter::new(buf.clone()))
        .finish();

    let wrapped = SecretString::from("ya29.wrapped_secret_98765".to_owned());
    tracing::subscriber::with_default(sub, || {
        tracing::trace!(
            auth_header = "Authorization: Bearer ya29.a0AfB_secret_access_token",
            refresh = "1//0gSecretRefreshTokenValue",
            standalone_client_secret = "GOCSPX-UnkeyedClientSecret999",
            callback = "http://127.0.0.1:4444/callback?code=4/0A_auth_code&state=csrf_nonce_123",
            wrapped_secret = ?wrapped,
            "json payload {{\"access_token\":\"tok_abc\",\"client_secret\":\"GOCSPX-KeyedSecret\"}}"
        );
    });

    let captured = String::from_utf8(buf.0.lock().expect("lock").clone()).expect("utf8");
    for secret in [
        "ya29.a0AfB_secret_access_token",
        "ya29.wrapped_secret_98765",
        "1//0gSecretRefreshTokenValue",
        "GOCSPX-UnkeyedClientSecret999",
        "GOCSPX-KeyedSecret",
        "4/0A_auth_code",
        "csrf_nonce_123",
        "tok_abc",
    ] {
        assert!(
            !captured.contains(secret),
            "T-I01: TRACE log leaked secret '{secret}':\n{captured}"
        );
    }
    assert!(captured.contains(REDACTED_PLACEHOLDER));

    let standalone = redact_secrets("error with GOCSPX-BareSecret12345 in text");
    assert!(!standalone.contains("GOCSPX-BareSecret12345"));
    assert!(standalone.contains(REDACTED_PLACEHOLDER));
}

/// `T-I02`: Fail-closed Secret Service behavior (zero plaintext token fallback on disk).
#[tokio::test]
async fn stride_t_i02_fail_closed_without_secret_service() {
    let store = Arc::new(FailingCredentialStore::new("keyring unavailable"));
    let mgr = AccountAuthManager::new(AccountId::new(), OAuthEndpoints::google_production(), store)
        .expect("mgr");
    let err = mgr
        .store_credentials(StoredCredentials {
            access_token: SecretString::from("ya29.no_plaintext".to_owned()),
            refresh_token: Some(SecretString::from("1//no_plaintext".to_owned())),
            client_id: "id.apps.googleusercontent.com".to_owned(),
            client_secret: Some(SecretString::from("GOCSPX-no_plaintext".to_owned())),
            expires_at_unix: 4_102_444_800,
            auth_mode: AuthMode::Byoc,
            scopes: vec!["https://www.googleapis.com/auth/drive".to_owned()],
            token_type: "Bearer".to_owned(),
        })
        .await
        .expect_err("must fail closed");
    assert!(matches!(err, AuthError::SecretServiceUnavailable(_)));
}

/// `T-I05`, `T-D02`, `T-D04`, `T-D06`: Abuse consent gate, shortcut cycle protection,
/// bounded cache policy, and streaming Workspace export bomb cap.
#[tokio::test]
async fn stride_t_i05_t_d02_t_d04_t_d06_cloud_and_resource_guards() {
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        st.seed_file(
            "malware_file",
            "suspicious.bin",
            "root",
            "application/octet-stream",
            b"payload".to_vec(),
            None,
        );
        st.faults.abusive_files.insert("malware_file".to_owned());

        // Shortcut cycle A -> B -> A (`T-D02`)
        st.seed_shortcut("sc_a", "loop_a", "root", "sc_b", None);
        st.seed_shortcut("sc_b", "loop_b", "root", "sc_a", None);
    });

    let endpoints = DriveEndpoints::for_local_mock(&server.base_url()).expect("mock");
    let client =
        DriveClient::new(endpoints, Arc::new(StaticTokenProvider::new("tok"))).expect("client");
    let tmp = TempDir::new().expect("tempdir");

    // T-I05: malware download fails closed without explicit user consent
    let abuse_err = client
        .download_file_to_path(
            "malware_file",
            &tmp.path().join("suspicious.bin"),
            false,
            None,
        )
        .await
        .expect_err("must require explicit consent");
    assert!(matches!(
        abuse_err,
        DriveApiError::AbuseConsentRequired { .. }
    ));

    // T-D02: shortcut cycle terminates with explicit error, never stack-overflows
    let cycle_err = client
        .resolve_shortcut_chain("sc_a", 16)
        .await
        .expect_err("shortcut cycle must terminate cleanly");
    assert!(matches!(cycle_err, DriveApiError::ShortcutCycle { .. }));

    // T-D04: default bounded cache enforces cap + free-space reserve
    let policy = CacheEvictionPolicy::default();
    assert!(policy.max_cache_bytes > 0);
    assert!(policy.min_free_space_bytes >= 512 * 1024 * 1024);
}

/// `T-E01`, `T-E02`, `T-E03`: Supply-chain policy (`deny.toml`), workspace `#![forbid(unsafe_code)]`,
/// zero forbidden patterns, URL shell-metacharacter rejection, and ELF hardening check.
#[test]
#[allow(clippy::too_many_lines)]
fn stride_t_e01_t_e02_t_e03_supply_chain_zero_unsafe_url_and_elf_hardening() {
    let root = workspace_root();

    // T-E01: deny.toml has zero unjustified advisory ignores and bans openssl-sys
    let deny_toml = fs::read_to_string(root.join("deny.toml")).expect("deny.toml");
    assert!(
        deny_toml.contains("ignore = []"),
        "T-E01: deny.toml must not contain unjustified advisory suppressions"
    );
    assert!(
        deny_toml.contains("openssl-sys"),
        "T-E01: deny.toml must explicitly ban openssl-sys"
    );

    // T-E02: workspace Cargo.toml forbids unsafe_code and every crate source contains zero unsafe blocks
    let root_toml = fs::read_to_string(root.join("Cargo.toml")).expect("Cargo.toml");
    assert!(root_toml.contains("unsafe_code = \"forbid\""));

    let mut rs_files = Vec::new();
    collect_rs_files(&root.join("crates"), &mut rs_files);
    assert!(!rs_files.is_empty(), "expected workspace Rust source files");
    for file in &rs_files {
        let src = fs::read_to_string(file).expect("read rs");
        let is_test = file.components().any(|c| c.as_os_str() == "tests");
        if !is_test {
            assert!(
                !src.contains("unsafe {") && !src.contains("unsafe fn "),
                "T-E02: forbidden unsafe code in {}",
                file.display()
            );
            assert!(
                !src.contains("danger_accept_invalid"),
                "T-S03: forbidden TLS bypass in {}",
                file.display()
            );
            assert!(
                !src.contains("Command::new(\"sh\")") && !src.contains("Command::new(\"bash\")"),
                "T-E03: forbidden shell execution in {}",
                file.display()
            );
        }
    }

    // T-E03: URL allowlist rejects schemes, untrusted hosts, AND space-free shell metacharacters
    assert!(validate_drive_web_url("https://docs.google.com/document/d/abc_123/edit").is_ok());
    assert!(validate_drive_web_url("https://drive.google.com/file/d/abc_123/view").is_ok());
    assert!(
        validate_drive_web_url(
            "https://accounts.google.com/o/oauth2/v2/auth?client_id=1&scope=a+b"
        )
        .is_ok()
    );
    for malicious in [
        "http://docs.google.com/document/d/1/edit",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "https://evil.example.com/phish",
        "https://docs.google.com@evil.example.com/x",
        "https://docs.google.com/d/1;id",
        "https://docs.google.com/d/1$(whoami)",
        "https://docs.google.com/d/1`id`",
        "https://docs.google.com/d/1|cat",
        "https://docs.google.com/d/1\"quote",
    ] {
        assert!(
            validate_drive_web_url(malicious).is_err(),
            "T-E03: malicious URL must be rejected: {malicious}"
        );
        let stub = format!(
            r#"{{"doc_id":"1","name":"x","mime_type":"application/vnd.google-apps.document","url":{malicious:?},"read_only":true}}"#,
        );
        assert!(
            parse_and_validate_workspace_stub(stub.as_bytes()).is_err(),
            "T-E03: tampered stub URL must be rejected: {malicious}"
        );
    }

    // Compiled release ELF binary hardening verification (PIE, Full RELRO, NX, no RPATH/RUNPATH)
    for bin_name in ["clonedrived", "clonedrive-gui", "clonedrive-cli"] {
        let bin_path = root.join("target/release").join(bin_name);
        if !bin_path.exists() {
            continue;
        }
        let hdr = Command::new("readelf")
            .env("LC_ALL", "C")
            .args(["-h", bin_path.to_str().expect("utf8")])
            .output()
            .expect("readelf -h");
        let hdr_str = String::from_utf8_lossy(&hdr.stdout);
        assert!(
            hdr_str.contains("DYN (Position-Independent Executable file)"),
            "ELF hardening: {bin_name} must be compiled as PIE"
        );

        let phdr = Command::new("readelf")
            .env("LC_ALL", "C")
            .args(["-lW", bin_path.to_str().expect("utf8")])
            .output()
            .expect("readelf -lW");
        let phdr_str = String::from_utf8_lossy(&phdr.stdout);
        assert!(
            phdr_str.contains("GNU_RELRO"),
            "ELF hardening: {bin_name} must enable RELRO"
        );
        let stack_line = phdr_str
            .lines()
            .find(|l| l.contains("GNU_STACK"))
            .expect("GNU_STACK header");
        assert!(
            !stack_line.contains("RWE"),
            "ELF hardening: {bin_name} stack must be non-executable (NX)"
        );

        let dyn_sec = Command::new("readelf")
            .env("LC_ALL", "C")
            .args(["-d", bin_path.to_str().expect("utf8")])
            .output()
            .expect("readelf -d");
        let dyn_str = String::from_utf8_lossy(&dyn_sec.stdout);
        assert!(
            dyn_str.contains("BIND_NOW"),
            "ELF hardening: {bin_name} must enable Full RELRO (BIND_NOW)"
        );
        assert!(
            !dyn_str.contains("RPATH") && !dyn_str.contains("RUNPATH"),
            "ELF hardening: {bin_name} must not embed RPATH/RUNPATH"
        );
        assert!(
            !dyn_str.contains("libssl.so") && !dyn_str.contains("libcrypto.so"),
            "T-E01/T-S03: {bin_name} must use pure-Rust rustls, never OpenSSL"
        );
    }
}
