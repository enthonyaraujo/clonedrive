use clonedrive_core::{DriveId, FileId, sanitize_remote_filename};
use clonedrive_drive_api::{
    CopyFileRequest, DriveApiError, DriveClient, DriveEndpoints, DriveQuery, ListFilesParams,
    PermanentDeleteConfirmation, StaticTokenProvider,
};
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_storage::AccountStateDb;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tracing_subscriber::fmt::MakeWriter;

#[derive(Clone, Default)]
struct LogBuffer(Arc<Mutex<Vec<u8>>>);

impl LogBuffer {
    fn contents(&self) -> String {
        let guard = self.0.lock().expect("log lock");
        String::from_utf8_lossy(&guard).into_owned()
    }
}

struct BufWriter(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for BufWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("log lock").extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogBuffer {
    type Writer = BufWriter;
    fn make_writer(&'a self) -> Self::Writer {
        BufWriter(Arc::clone(&self.0))
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn t31_contract_crud_pagination_search_quota_trash_and_sqlite_cache() {
    let server = FakeDriveServer::start().await;
    let bearer_secret = "ya29.super_secret_t31_bearer_token_999";
    server.with_state(|st| {
        st.faults.expected_bearer = Some(bearer_secret.to_owned());
        st.seed_folder("fld_docs", "Documents", "root", None);
        for i in 1..=7 {
            st.seed_file(
                format!("doc_{i:02}"),
                format!("Report {i:02}.pdf"),
                "fld_docs",
                "application/pdf",
                format!("payload-{i}").into_bytes(),
                None,
            );
        }
        // Duplicate sibling name (`TS-04` / `T-T06`)
        st.seed_file(
            "doc_dup",
            "Report 01.pdf",
            "fld_docs",
            "application/pdf",
            b"duplicate-sibling-bytes".to_vec(),
            None,
        );
    });

    let endpoints = DriveEndpoints::for_local_mock(&server.base_url()).expect("mock endpoints");
    let token_provider = Arc::new(StaticTokenProvider::new(bearer_secret));
    let client = DriveClient::new(endpoints, token_provider).expect("drive client");

    // 1. Quota via about.get (`AUTH-07`)
    let about = client.about_get().await.expect("about.get");
    assert_eq!(about.user.email_address, "test.user@example.com");
    assert_eq!(about.storage_quota.limit, Some(15 * 1024 * 1024 * 1024));

    // 2. Paginated files.list (`pageSize = 3` across 8 siblings -> 3 pages)
    let mut params = ListFilesParams::all_drives();
    params.query = Some(
        DriveQuery::new()
            .in_parent("fld_docs")
            .trashed(false)
            .build(),
    );
    params.page_size = Some(3);
    let listed = client
        .files_list_all(&params, None)
        .await
        .expect("files_list_all");
    assert_eq!(listed.len(), 8);

    // Persist into SQLite `remote_nodes` and verify roundtrip
    let tmp = TempDir::new().expect("tempdir");
    let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open sqlite");
    let records: Vec<_> = listed
        .iter()
        .map(|f| f.to_storage_record().expect("to_storage_record"))
        .collect();
    db.upsert_remote_nodes_batch(&records)
        .expect("upsert batch");
    db.save_quota(about.storage_quota.to_storage_record())
        .expect("save quota");
    let cached = db
        .list_children(
            &DriveId::my_drive(),
            Some(&FileId::new("fld_docs").unwrap()),
            false,
        )
        .expect("list_children");
    assert_eq!(cached.len(), 8);

    // 3. Search (`FM-02`)
    let hits = client
        .search_files("Report 01", None)
        .await
        .expect("search");
    assert_eq!(hits.len(), 2, "both duplicate siblings returned by file_id");

    // 4. Create folder, upload file, rename, move, copy (`FM-04`)
    let created_folder = client
        .create_folder("Archive", Some("root".to_owned()))
        .await
        .expect("create folder");
    assert!(created_folder.is_folder());

    let uploaded = client
        .files_upload_multipart("notes.txt", Some("fld_docs"), "text/plain", b"hello drive")
        .await
        .expect("multipart upload");
    assert_eq!(uploaded.size, Some(11));
    assert!(uploaded.sha256_checksum.is_some());
    assert!(uploaded.md5_checksum.is_some());

    let renamed = client
        .rename_file(&uploaded.id, "notes-final.txt")
        .await
        .expect("rename");
    assert_eq!(renamed.name, "notes-final.txt");

    let moved = client
        .move_file(
            &uploaded.id,
            vec!["fld_docs".to_owned()],
            created_folder.id.clone(),
        )
        .await
        .expect("move");
    assert_eq!(moved.parents, vec![created_folder.id.clone()]);

    let copied = client
        .files_copy(
            &uploaded.id,
            &CopyFileRequest {
                name: Some("notes-copy.txt".to_owned()),
                parents: vec![created_folder.id.clone()],
            },
        )
        .await
        .expect("copy");
    assert_ne!(copied.id, uploaded.id);
    assert_eq!(copied.name, "notes-copy.txt");

    // 5. Trash (`trashed=true`), Restore (`trashed=false`), then confirmed permanent delete (`FM-06`)
    let trashed = client.trash_file(&copied.id).await.expect("trash");
    assert!(trashed.trashed);

    let restored = client.restore_file(&copied.id).await.expect("restore");
    assert!(!restored.trashed);

    let _ = client.trash_file(&copied.id).await.expect("trash again");
    client
        .files_delete_permanent(
            &copied.id,
            PermanentDeleteConfirmation::confirmed_trash_delete(),
        )
        .await
        .expect("confirmed permanent delete");
    assert!(
        client
            .files_get(&copied.id)
            .await
            .unwrap_err()
            .is_not_found(),
        "deleted file must return 404"
    );

    // Verify `fields=` mask was sent on listing & about requests
    server.with_state(|st| {
        assert!(
            st.requests
                .iter()
                .any(|r| r.target.starts_with("/drive/v3/files?") && r.target.contains("fields="))
        );
        assert!(
            st.requests
                .iter()
                .any(|r| r.target.starts_with("/drive/v3/about?") && r.target.contains("fields="))
        );
    });
}

#[tokio::test]
async fn t31_protects_against_shortcut_cycles_dangling_targets_and_untrusted_filenames() {
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        st.seed_file(
            "malicious_name_1",
            "../../etc/passwd",
            "root",
            "text/plain",
            b"not-escaped".to_vec(),
            None,
        );
        st.seed_shortcut("sc_a", "Link A", "root", "sc_b", None);
        st.seed_shortcut("sc_b", "Link B", "root", "sc_a", None);
        st.seed_shortcut(
            "sc_dangling",
            "Broken Link",
            "root",
            "missing_target_999",
            None,
        );
        st.seed_file(
            "real_target",
            "Target.pdf",
            "root",
            "application/pdf",
            b"ok".to_vec(),
            None,
        );
        st.seed_shortcut("sc_valid", "Good Link", "root", "real_target", None);
    });

    let endpoints = DriveEndpoints::for_local_mock(&server.base_url()).expect("mock endpoints");
    let client = DriveClient::new(endpoints, Arc::new(StaticTokenProvider::new("tok")))
        .expect("drive client");

    // Path traversal filename (`T-T01`)
    let evil = client
        .files_get("malicious_name_1")
        .await
        .expect("get evil file");
    assert!(sanitize_remote_filename(&evil.name).is_err());
    let safe = evil.safe_local_name();
    assert!(!safe.contains('/'));
    assert!(!safe.contains(".."));
    assert!(sanitize_remote_filename(&safe).is_ok());

    // Shortcut cycle guard (`T-D02`)
    let cycle_err = client
        .resolve_shortcut_chain("sc_a", 10)
        .await
        .expect_err("must detect cycle");
    assert!(matches!(cycle_err, DriveApiError::ShortcutCycle { .. }));

    // Dangling shortcut detection
    let dangling_err = client
        .resolve_shortcut_chain("sc_dangling", 10)
        .await
        .expect_err("must detect dangling target");
    assert!(matches!(
        dangling_err,
        DriveApiError::DanglingShortcut { .. }
    ));

    // Valid shortcut resolution
    let resolved = client
        .resolve_shortcut_chain("sc_valid", 10)
        .await
        .expect("valid shortcut resolves");
    assert_eq!(resolved.id, "real_target");
}

#[tokio::test]
async fn t31_zero_secret_leakage_in_trace_logs() {
    let log_buf = LogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(log_buf.clone())
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let secret_token = "ya29.TRACE_SECRET_MUST_NEVER_APPEAR_777";
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        st.faults.expected_bearer = Some(secret_token.to_owned());
    });

    let endpoints = DriveEndpoints::for_local_mock(&server.base_url()).expect("mock");
    let client = DriveClient::new(endpoints, Arc::new(StaticTokenProvider::new(secret_token)))
        .expect("client");

    let _ = client.about_get().await.expect("about_get");
    let logs = log_buf.contents();
    assert!(
        !logs.contains(secret_token),
        "bearer token leaked into TRACE logs!"
    );
}
