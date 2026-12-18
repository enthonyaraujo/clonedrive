use clonedrive_drive_api::{
    CreatePermissionRequest, DEFAULT_MAX_EXPORT_BYTES, DriveApiError, DriveClient, DriveEndpoints,
    ExportMethod, GOOGLE_DOC_MIME, StaticTokenProvider, UpdatePermissionRequest,
    supported_export_formats, validate_workspace_web_url,
};
use clonedrive_fake_drive::FakeDriveServer;
use std::sync::Arc;
use tempfile::TempDir;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn t32_shared_drives_views_permissions_and_revisions() {
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        st.seed_shared_drive("0A_EngDrive", "Engineering");
        st.seed_shared_drive("0A_DesignDrive", "Design");
        st.seed_file(
            "eng_spec",
            "Architecture.pdf",
            "0A_EngDrive",
            "application/pdf",
            b"eng-spec-v1".to_vec(),
            Some("0A_EngDrive".to_owned()),
        );
        st.seed_file(
            "shared_item",
            "Partner Deck.pdf",
            "root",
            "application/pdf",
            b"partner-bytes".to_vec(),
            None,
        );
        if let Some(f) = st.files.get_mut("shared_item") {
            f.shared_with_me = true;
            f.starred = true;
            f.capabilities.can_share = false;
        }
        st.faults
            .require_expansive_access_files
            .insert("eng_spec".to_owned());
    });

    let endpoints = DriveEndpoints::for_local_mock(&server.base_url()).expect("mock");
    let client =
        DriveClient::new(endpoints, Arc::new(StaticTokenProvider::new("tok"))).expect("client");

    // 1. Shared Drives listing + folder contents (`FM-10`)
    let drives = client.drives_list_all().await.expect("drives_list_all");
    assert_eq!(drives.len(), 2);

    let eng_files = client
        .list_folder("0A_EngDrive", Some("0A_EngDrive"))
        .await
        .expect("list shared drive");
    assert_eq!(eng_files.len(), 1);
    assert_eq!(eng_files[0].id, "eng_spec");

    // 2. Shared with me, Starred, Recents (`FM-08`, `FM-09`)
    let shared = client
        .list_shared_with_me()
        .await
        .expect("list_shared_with_me");
    assert_eq!(shared.len(), 1);
    assert_eq!(shared[0].id, "shared_item");

    let starred = client.list_starred().await.expect("list_starred");
    assert_eq!(starred.len(), 1);

    let recents = client.list_recents(10).await.expect("list_recents");
    assert!(!recents.is_empty() && recents.len() >= 2);

    // 3. Permissions CRUD + `capabilities.canShare` guard + `enforceExpansiveAccess` (`FM-11`)
    let denied_share = client
        .permissions_create(
            "shared_item",
            &CreatePermissionRequest {
                role: "reader".to_owned(),
                perm_type: "user".to_owned(),
                email_address: Some("bob@example.com".to_owned()),
                domain: None,
                allow_file_discovery: None,
                send_notification_email: Some(false),
                enforce_expansive_access: false,
            },
            Some(shared[0].capabilities.can_share),
        )
        .await
        .expect_err("must honor canShare=false");
    assert!(matches!(denied_share, DriveApiError::CapabilityDenied(_)));

    // Without enforceExpansiveAccess=true, server rejects public link
    let missing_expansive = client
        .permissions_create(
            "eng_spec",
            &CreatePermissionRequest {
                role: "reader".to_owned(),
                perm_type: "anyone".to_owned(),
                email_address: None,
                domain: None,
                allow_file_discovery: Some(false),
                send_notification_email: None,
                enforce_expansive_access: false,
            },
            Some(true),
        )
        .await
        .expect_err("requires enforceExpansiveAccess");
    assert_eq!(
        missing_expansive.api_reason(),
        Some("expansiveAccessRequired")
    );

    // With enforceExpansiveAccess=true, succeeds -> update -> list -> delete
    let created_perm = client
        .permissions_create(
            "eng_spec",
            &CreatePermissionRequest {
                role: "reader".to_owned(),
                perm_type: "anyone".to_owned(),
                email_address: None,
                domain: None,
                allow_file_discovery: Some(false),
                send_notification_email: None,
                enforce_expansive_access: true,
            },
            Some(true),
        )
        .await
        .expect("create permission");
    assert_eq!(created_perm.role, "reader");

    let updated_perm = client
        .permissions_update(
            "eng_spec",
            &created_perm.id,
            &UpdatePermissionRequest {
                role: "commenter".to_owned(),
            },
        )
        .await
        .expect("update permission");
    assert_eq!(updated_perm.role, "commenter");

    let perms = client.permissions_list("eng_spec").await.expect("list");
    assert_eq!(perms.len(), 1);

    client
        .permissions_delete("eng_spec", &created_perm.id)
        .await
        .expect("delete permission");
    assert_eq!(
        client
            .permissions_list("eng_spec")
            .await
            .expect("list empty")
            .len(),
        0
    );

    // 4. Revisions list & keepForever (`FM-12`)
    let revs = client.revisions_list("eng_spec").await.expect("revisions");
    assert_eq!(revs.len(), 1);
    assert!(!revs[0].keep_forever);

    let kept = client
        .revisions_set_keep_forever("eng_spec", &revs[0].id, true)
        .await
        .expect("keep_forever");
    assert!(kept.keep_forever);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn t32_workspace_exports_fallback_html_rejection_bomb_cap_and_url_allowlist() {
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        st.seed_workspace_doc(
            "ws_small",
            "Small Spec",
            "root",
            GOOGLE_DOC_MIME,
            vec![("application/pdf".to_owned(), b"%PDF-1.7 small ok".to_vec())],
        );
        st.seed_workspace_doc(
            "ws_large_ok",
            "Large Spec",
            "root",
            GOOGLE_DOC_MIME,
            vec![(
                "application/pdf".to_owned(),
                b"%PDF-1.7 streamed via exportLinks".to_vec(),
            )],
        );
        st.faults
            .export_size_limit_files
            .insert("ws_large_ok".to_owned());

        st.seed_workspace_doc(
            "ws_html_trap",
            "Domain Restricted Doc",
            "root",
            GOOGLE_DOC_MIME,
            vec![("application/pdf".to_owned(), b"unused".to_vec())],
        );
        st.faults
            .export_size_limit_files
            .insert("ws_html_trap".to_owned());
        st.faults
            .export_link_html_files
            .insert("ws_html_trap".to_owned());

        st.seed_workspace_doc(
            "ws_redirect_trap",
            "Login Redirect Doc",
            "root",
            GOOGLE_DOC_MIME,
            vec![("application/pdf".to_owned(), b"unused".to_vec())],
        );
        st.faults
            .export_size_limit_files
            .insert("ws_redirect_trap".to_owned());
        st.faults
            .export_link_redirect_files
            .insert("ws_redirect_trap".to_owned());
    });

    let endpoints = DriveEndpoints::for_local_mock(&server.base_url()).expect("mock");
    let client =
        DriveClient::new(endpoints, Arc::new(StaticTokenProvider::new("tok"))).expect("client");
    let tmp = TempDir::new().expect("tempdir");

    assert_ne!(supported_export_formats(GOOGLE_DOC_MIME), []);
    assert_eq!(
        supported_export_formats("application/vnd.google-apps.form"),
        []
    );

    // 1. Standard <=10 MiB files.export path
    let small_doc = client.files_get("ws_small").await.expect("get ws_small");
    let small_out = tmp.path().join("small.pdf");
    let outcome = client
        .export_workspace_to_path(
            &small_doc,
            "application/pdf",
            &small_out,
            DEFAULT_MAX_EXPORT_BYTES,
        )
        .await
        .expect("files.export succeeds");
    assert_eq!(outcome.method, ExportMethod::FilesExport);
    assert_eq!(
        std::fs::read(&small_out).expect("read small"),
        b"%PDF-1.7 small ok"
    );

    // 2. >10 MiB triggers best-effort streaming exportLinks fallback
    let large_doc = client
        .files_get("ws_large_ok")
        .await
        .expect("get ws_large_ok");
    let large_out = tmp.path().join("large.pdf");
    let fb_outcome = client
        .export_workspace_to_path(
            &large_doc,
            "application/pdf",
            &large_out,
            DEFAULT_MAX_EXPORT_BYTES,
        )
        .await
        .expect("exportLinks fallback succeeds");
    assert_eq!(fb_outcome.method, ExportMethod::ExportLinksFallback);
    assert_eq!(
        std::fs::read(&large_out).expect("read large"),
        b"%PDF-1.7 streamed via exportLinks"
    );

    // 3. HTML payload on exportLinks MUST be rejected (never saved as PDF!) -> browser fallback
    let html_doc = client
        .files_get("ws_html_trap")
        .await
        .expect("get ws_html_trap");
    let html_out = tmp.path().join("must_not_exist.pdf");
    let html_err = client
        .export_workspace_to_path(
            &html_doc,
            "application/pdf",
            &html_out,
            DEFAULT_MAX_EXPORT_BYTES,
        )
        .await
        .expect_err("must reject HTML error page");
    assert!(matches!(
        html_err,
        DriveApiError::ExportRequiresBrowserFallback { .. }
    ));
    assert!(
        !html_out.exists(),
        "HTML error must never be written to dest"
    );

    // 4. 302 redirect on exportLinks MUST be rejected -> browser fallback
    let redir_doc = client
        .files_get("ws_redirect_trap")
        .await
        .expect("get ws_redirect_trap");
    let redir_out = tmp.path().join("must_not_exist_redir.pdf");
    let redir_err = client
        .export_workspace_to_path(
            &redir_doc,
            "application/pdf",
            &redir_out,
            DEFAULT_MAX_EXPORT_BYTES,
        )
        .await
        .expect_err("must reject 302 login redirect");
    assert!(matches!(
        redir_err,
        DriveApiError::ExportRequiresBrowserFallback { .. }
    ));
    assert!(!redir_out.exists());

    // 5. Export bomb cap (`T-D06`)
    let bomb_out = tmp.path().join("bomb.pdf");
    let cap_err = client
        .export_workspace_to_path(&small_doc, "application/pdf", &bomb_out, 4)
        .await
        .expect_err("must enforce streaming cap");
    assert!(matches!(
        cap_err,
        DriveApiError::ExportSizeCapExceeded { .. }
    ));
    assert!(!bomb_out.exists());

    // 6. Browser webViewLink allowlist (`T-E03`)
    assert!(validate_workspace_web_url("https://docs.google.com/document/d/abc/edit").is_ok());
    assert!(validate_workspace_web_url("http://docs.google.com/document/d/abc/edit").is_err());
    assert!(validate_workspace_web_url("https://evil.example.com/x;rm -rf /").is_err());
}

#[tokio::test]
async fn t32_malware_flagged_download_requires_explicit_per_file_abuse_consent() {
    let server = FakeDriveServer::start().await;
    let payload = b"flagged-sample-payload";
    server.with_state(|st| {
        st.seed_file(
            "flagged_1",
            "sample.bin",
            "root",
            "application/octet-stream",
            payload.to_vec(),
            None,
        );
        st.faults.abusive_files.insert("flagged_1".to_owned());
    });

    let endpoints = DriveEndpoints::for_local_mock(&server.base_url()).expect("mock");
    let client =
        DriveClient::new(endpoints, Arc::new(StaticTokenProvider::new("tok"))).expect("client");
    let tmp = TempDir::new().expect("tempdir");
    let dest = tmp.path().join("sample.bin");

    // Default (`acknowledge_abuse = false`) MUST fail with AbuseConsentRequired (`T-I05`)
    let err = client
        .download_file_to_path("flagged_1", &dest, false, None)
        .await
        .expect_err("must not auto-acknowledge abuse");
    assert!(matches!(err, DriveApiError::AbuseConsentRequired { .. }));
    assert!(!dest.exists());

    // Explicit per-file user consent (`acknowledge_abuse = true`) succeeds with exact SHA-256
    let meta = client.files_get("flagged_1").await.expect("meta");
    let dl = client
        .download_file_to_path("flagged_1", &dest, true, meta.sha256_checksum.as_deref())
        .await
        .expect("download with explicit consent");
    assert_eq!(dl.bytes_written, payload.len() as u64);
    assert_eq!(std::fs::read(&dest).expect("read"), payload);
}
