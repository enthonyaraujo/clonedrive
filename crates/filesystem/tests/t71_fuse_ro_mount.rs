#![forbid(unsafe_code)]

use clonedrive_auth::AuthError;
use clonedrive_core::{AccountId, DriveId, FileId};
use clonedrive_drive_api::{AccessTokenProvider, DriveClient, DriveEndpoints};
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_filesystem::{FuseMountConfig, mount_virtual_drive};
use clonedrive_storage::{AccountStateDb, RemoteNodeRecord, SharedDriveRecord};
use secrecy::SecretString;
use std::fs;
use std::future::Future;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

#[derive(Debug)]
struct StaticTokenProvider;

impl AccessTokenProvider for StaticTokenProvider {
    fn access_token(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<SecretString, AuthError>> + Send + '_>> {
        Box::pin(async { Ok(SecretString::from("ya29.t71_fuse_token".to_owned())) })
    }

    fn on_unauthorized<'a>(
        &'a self,
        _rejected_token: &'a SecretString,
    ) -> Pin<Box<dyn Future<Output = Result<SecretString, AuthError>> + Send + 'a>> {
        Box::pin(async { Ok(SecretString::from("ya29.t71_fuse_token".to_owned())) })
    }
}

fn fuse_available() -> bool {
    Path::new("/dev/fuse").exists()
        && std::process::Command::new("fusermount3")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn ts02_fuse3_ro_browses_10000_items_with_zero_media_downloads_and_enforces_ro() {
    if !fuse_available() {
        eprintln!("skipping live FUSE3 test: /dev/fuse or fusermount3 unavailable");
        return;
    }

    let tmp = TempDir::new().expect("tempdir");
    let fake_drive = FakeDriveServer::start().await;
    let drive = DriveClient::new(
        DriveEndpoints::for_local_mock(&fake_drive.base_url()).expect("endpoints"),
        Arc::new(StaticTokenProvider),
    )
    .expect("drive client");

    let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");

    // Seed 10,000 items + 2 duplicate siblings (`TS-02`, `TS-04`) + 1 Shared Drive + 1 Shared with me item
    let mut batch = Vec::with_capacity(10_004);
    for i in 0..10_000_u32 {
        batch.push(RemoteNodeRecord {
            file_id: FileId::new(format!("ts02_f_{i:05}")).expect("fid"),
            drive_id: DriveId::my_drive(),
            parent_id: Some(FileId::new("root").expect("root")),
            name: format!("item-{i:05}.bin"),
            mime_type: "application/octet-stream".to_owned(),
            size_bytes: 1024 + u64::from(i),
            md5_checksum: None,
            sha256_checksum: None,
            head_revision_id: Some("rev-1".to_owned()),
            version: 1,
            modified_time: Some("2026-12-10T12:00:00Z".to_owned()),
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_target_id: None,
            shortcut_target_mime: None,
            web_view_link: None,
            thumbnail_link: None,
            viewed_by_me_time: None,
            capabilities_json: None,
            export_links_json: None,
            updated_at: 1_765_000_000,
        });
    }
    for dup_id in ["dup_aaa111", "dup_bbb222"] {
        batch.push(RemoteNodeRecord {
            file_id: FileId::new(dup_id).expect("fid"),
            drive_id: DriveId::my_drive(),
            parent_id: Some(FileId::new("root").expect("root")),
            name: "report.pdf".to_owned(),
            mime_type: "application/pdf".to_owned(),
            size_bytes: 4096,
            md5_checksum: None,
            sha256_checksum: None,
            head_revision_id: Some("rev-1".to_owned()),
            version: 1,
            modified_time: Some("2026-12-10T12:00:00Z".to_owned()),
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_target_id: None,
            shortcut_target_mime: None,
            web_view_link: None,
            thumbnail_link: None,
            viewed_by_me_time: None,
            capabilities_json: None,
            export_links_json: None,
            updated_at: 1_765_000_000,
        });
    }
    // Shared with me item
    batch.push(RemoteNodeRecord {
        file_id: FileId::new("shared_item_1").expect("fid"),
        drive_id: DriveId::my_drive(),
        parent_id: None,
        name: "shared-notes.txt".to_owned(),
        mime_type: "text/plain".to_owned(),
        size_bytes: 512,
        md5_checksum: None,
        sha256_checksum: None,
        head_revision_id: Some("rev-1".to_owned()),
        version: 1,
        modified_time: Some("2026-12-10T12:00:00Z".to_owned()),
        trashed: false,
        starred: false,
        shared_with_me: true,
        shortcut_target_id: None,
        shortcut_target_mime: None,
        web_view_link: None,
        thumbnail_link: None,
        viewed_by_me_time: None,
        capabilities_json: None,
        export_links_json: None,
        updated_at: 1_765_000_000,
    });
    // Shared Drive child
    batch.push(RemoteNodeRecord {
        file_id: FileId::new("sd_child_1").expect("fid"),
        drive_id: DriveId::new("sd_eng").expect("sd"),
        parent_id: Some(FileId::new("sd_eng").expect("sd root")),
        name: "roadmap.md".to_owned(),
        mime_type: "text/markdown".to_owned(),
        size_bytes: 2048,
        md5_checksum: None,
        sha256_checksum: None,
        head_revision_id: Some("rev-1".to_owned()),
        version: 1,
        modified_time: Some("2026-12-10T12:00:00Z".to_owned()),
        trashed: false,
        starred: false,
        shared_with_me: false,
        shortcut_target_id: None,
        shortcut_target_mime: None,
        web_view_link: None,
        thumbnail_link: None,
        viewed_by_me_time: None,
        capabilities_json: None,
        export_links_json: None,
        updated_at: 1_765_000_000,
    });
    db.upsert_remote_nodes_batch(&batch).expect("seed batch");
    db.replace_shared_drives(&[SharedDriveRecord {
        drive_id: DriveId::new("sd_eng").expect("sd"),
        name: "Engineering".to_owned(),
        updated_at: 1_765_000_000,
    }])
    .expect("seed shared drive");

    let mountpoint = tmp.path().join("Google Drive").join("test-account");
    let cfg = FuseMountConfig::read_only(AccountId::new(), mountpoint.clone());
    let state_db = Arc::new(Mutex::new(db));
    let handle = tokio::runtime::Handle::current();

    let session =
        tokio::task::spawn_blocking(move || mount_virtual_drive(cfg, &handle, drive, state_db))
            .await
            .expect("join mount")
            .expect("mount FUSE3 RO");

    let mnt = mountpoint.clone();
    tokio::task::spawn_blocking(move || {
        // Verify root permissions are strictly owner-only (0500 RO mounted)
        let root_mode = fs::metadata(&mnt).expect("root stat").permissions().mode() & 0o777;
        assert_eq!(root_mode, 0o500);

        // Verify top-level virtual layout
        let mut root_names: Vec<String> = fs::read_dir(&mnt)
            .expect("readdir root")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        root_names.sort();
        assert_eq!(
            root_names,
            vec!["My Drive", "Shared Drives", "Shared with me"]
        );

        // Browse all 10,002 entries in My Drive via POSIX readdir (`TS-02`, `TS-04`)
        let entries: Vec<String> = fs::read_dir(mnt.join("My Drive"))
            .expect("readdir My Drive")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries.len(), 10_002);
        assert!(entries.iter().any(|n| n == "report.pdf"));
        assert!(
            entries
                .iter()
                .any(|n| n.starts_with("report (id-") && n.ends_with(").pdf")),
            "duplicate sibling must be deterministically disambiguated"
        );

        // Verify exact size metadata on sample file without downloading bytes
        let sample_meta =
            fs::metadata(mnt.join("My Drive/item-09999.bin")).expect("stat item-09999");
        assert_eq!(sample_meta.len(), 1024 + 9999);

        // Verify Shared Drives & Shared with me browsing
        let sd_meta =
            fs::metadata(mnt.join("Shared Drives/Engineering/roadmap.md")).expect("stat sd file");
        assert_eq!(sd_meta.len(), 2048);
        let swm_meta =
            fs::metadata(mnt.join("Shared with me/shared-notes.txt")).expect("stat swm file");
        assert_eq!(swm_meta.len(), 512);

        // Verify Phase 07a Read-Only invariant (`EROFS`)
        let write_err = fs::write(mnt.join("My Drive/should_fail.txt"), b"nope")
            .expect_err("Phase 07a RO mount MUST reject writes");
        assert_eq!(
            write_err.raw_os_error(),
            Some(libc::EROFS),
            "expected EROFS on read-only FUSE3 mount, got {write_err:?}"
        );
    })
    .await
    .expect("blocking fs assertions");

    // Verify ZERO file media downloads occurred during 10,000-file browse!
    let media_requests = fake_drive.with_state(|st| {
        st.requests
            .iter()
            .filter(|r| r.target.contains("alt=media"))
            .count()
    });
    assert_eq!(
        media_requests, 0,
        "VFS-02: metadata browsing must download ZERO file content"
    );

    tokio::task::spawn_blocking(move || session.unmount())
        .await
        .expect("clean unmount");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ts03_fuse3_ro_navigates_25_level_deep_tree_via_lazy_bridge_refresh() {
    if !fuse_available() {
        eprintln!("skipping live FUSE3 test: /dev/fuse or fusermount3 unavailable");
        return;
    }

    let tmp = TempDir::new().expect("tempdir");
    let fake_drive = FakeDriveServer::start().await;

    // Seed 25 nested folders strictly in FakeDriveServer (SQLite starts completely empty!)
    fake_drive.with_state(|st| {
        let mut parent = "root".to_owned();
        for depth in 0..25 {
            let fid = format!("depth_dir_{depth:02}");
            let name = format!("L{depth:02}");
            st.seed_folder(&fid, &name, &parent, None);
            parent = fid;
        }
        st.seed_file(
            "deep_leaf",
            "leaf.txt",
            &parent,
            "text/plain",
            b"deeply nested content".to_vec(),
            None,
        );
    });

    let drive = DriveClient::new(
        DriveEndpoints::for_local_mock(&fake_drive.base_url()).expect("endpoints"),
        Arc::new(StaticTokenProvider),
    )
    .expect("drive client");

    let db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
    let mountpoint = tmp.path().join("deep_mount");
    let cfg = FuseMountConfig::read_only(AccountId::new(), mountpoint.clone());
    let state_db = Arc::new(Mutex::new(db));
    let handle = tokio::runtime::Handle::current();

    let session =
        tokio::task::spawn_blocking(move || mount_virtual_drive(cfg, &handle, drive, state_db))
            .await
            .expect("join mount")
            .expect("mount FUSE3");

    let mnt = mountpoint.clone();
    tokio::task::spawn_blocking(move || {
        let mut path = mnt.join("My Drive");
        for depth in 0..25 {
            path = path.join(format!("L{depth:02}"));
        }
        let leaf = path.join("leaf.txt");
        let meta = fs::metadata(&leaf).expect("stat 25-level deep leaf via lazy FUSE refresh");
        assert_eq!(meta.len(), b"deeply nested content".len() as u64);
    })
    .await
    .expect("blocking deep traversal");

    tokio::task::spawn_blocking(move || session.unmount())
        .await
        .expect("clean unmount");
}
