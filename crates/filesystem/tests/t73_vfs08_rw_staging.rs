#![forbid(unsafe_code)]

use clonedrive_auth::AuthError;
use clonedrive_core::AccountId;
use clonedrive_drive_api::{AccessTokenProvider, DriveClient, DriveEndpoints};
use clonedrive_fake_drive::{FakeCapabilities, FakeDriveServer, FakeFile};
use clonedrive_filesystem::{FuseMountConfig, GOOGLE_DOC_MIME, mount_virtual_drive};
use clonedrive_storage::{
    AccountStateDb, CacheEvictionPolicy, StatvfsDiskSpaceProvider, enforce_cache_bounds,
};
use secrecy::SecretString;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

#[derive(Debug)]
struct StaticTokenProvider;

impl AccessTokenProvider for StaticTokenProvider {
    fn access_token(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<SecretString, AuthError>> + Send + '_>> {
        Box::pin(async { Ok(SecretString::from("ya29.t73_rw_token".to_owned())) })
    }

    fn on_unauthorized<'a>(
        &'a self,
        _rejected_token: &'a SecretString,
    ) -> Pin<Box<dyn Future<Output = Result<SecretString, AuthError>> + Send + 'a>> {
        Box::pin(async { Ok(SecretString::from("ya29.t73_rw_token".to_owned())) })
    }
}

fn fuse_available() -> bool {
    Path::new("/dev/fuse").exists()
        && std::process::Command::new("fusermount3")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
}

async fn wait_until<F>(timeout: Duration, mut pred: F) -> bool
where
    F: FnMut() -> bool,
{
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    pred()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn t73_rw_create_write_truncate_mkdir_rename_trash_and_dirty_lru_protection() {
    if !fuse_available() {
        eprintln!("skipping live FUSE3 RW test: /dev/fuse unavailable");
        return;
    }

    let tmp = TempDir::new().expect("tempdir");
    let fake_drive = Arc::new(FakeDriveServer::start().await);
    seed_delete_fixture(&fake_drive);
    fake_drive.with_state(|st| {
        st.seed_file(
            "to_trash",
            "delete-me.txt",
            "root",
            "text/plain",
            b"move to drive trash".to_vec(),
            None,
        );
        st.files.insert(
            "ro_doc".to_owned(),
            FakeFile {
                id: "ro_doc".to_owned(),
                drive_id: None,
                parents: vec!["root".to_owned()],
                name: "Spec".to_owned(),
                mime_type: GOOGLE_DOC_MIME.to_owned(),
                content: Vec::new(),
                override_size: None,
                override_md5: None,
                override_sha256: None,
                virtual_fill_byte: None,
                head_revision_id: None,
                version: 1,
                modified_time: "2026-12-14T10:00:00Z".to_owned(),
                viewed_by_me_time: None,
                trashed: false,
                starred: false,
                shared_with_me: false,
                shortcut_details: None,
                web_view_link: Some("https://docs.google.com/document/d/ro_doc/edit".to_owned()),
                thumbnail_link: None,
                export_links: BTreeMap::new(),
                capabilities: FakeCapabilities::default(),
            },
        );
    });

    let drive = DriveClient::new(
        DriveEndpoints::for_local_mock(&fake_drive.base_url()).expect("endpoints"),
        Arc::new(StaticTokenProvider),
    )
    .expect("drive client");
    let db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
    let state_db = Arc::new(Mutex::new(db));
    let blobs_dir = tmp.path().join("blobs");
    let mountpoint = tmp.path().join("mnt_rw_basic");

    let mut cfg = FuseMountConfig::read_write(AccountId::new(), mountpoint.clone());
    cfg.blobs_dir = Some(blobs_dir.clone());
    cfg.writeback_debounce = Duration::from_millis(120);
    let handles = cfg.active_handles.clone();
    let handle = tokio::runtime::Handle::current();

    let state_db_c = Arc::clone(&state_db);
    let session =
        tokio::task::spawn_blocking(move || mount_virtual_drive(cfg, &handle, drive, state_db_c))
            .await
            .expect("join mount")
            .expect("mount FUSE3 RW");

    let mnt = mountpoint.clone();
    let db_c = Arc::clone(&state_db);
    let blobs_c = blobs_dir.clone();
    tokio::task::spawn_blocking(move || {
        // 1. Workspace stubs MUST remain read-only (`EROFS`) even on RW mount
        let stub_err = fs::write(mnt.join("My Drive/Spec.gdoc"), b"hack")
            .expect_err("Workspace stub must reject writes in RW mode");
        assert_eq!(stub_err.raw_os_error(), Some(libc::EROFS));

        // 2. mkdir + create + write + truncate
        let sub = mnt.join("My Drive/Projects");
        fs::create_dir(&sub).expect("mkdir Projects");

        let note = sub.join("draft.txt");
        {
            let mut f = File::create(&note).expect("create draft.txt");
            f.write_all(b"hello world extra tail").expect("write");
            f.sync_data().expect("fsync");
        }
        // Aggressive LRU eviction while dirty=1 MUST NOT evict uncommitted local blob!
        {
            let mut db = db_c.lock().expect("db lock");
            let report = enforce_cache_bounds(
                &mut db,
                &blobs_c,
                CacheEvictionPolicy {
                    max_cache_bytes: 1,
                    min_free_space_bytes: 1024,
                    low_water_percent: 50,
                },
                &handles,
                &StatvfsDiskSpaceProvider,
                0,
            )
            .expect("eviction run");
            assert!(
                report.evicted_file_ids.is_empty(),
                "dirty=1 FUSE blob must never be evicted before upload"
            );
        }

        // Truncate to "hello world" (11 bytes)
        {
            let f = OpenOptions::new().write(true).open(&note).expect("open rw");
            f.set_len(11).expect("truncate");
        }
        assert_eq!(fs::read(&note).expect("read truncated"), b"hello world");

        // 3. Rename within folder
        let renamed = sub.join("final.txt");
        fs::rename(&note, &renamed).expect("rename draft -> final");
        assert_eq!(fs::read(&renamed).expect("read renamed"), b"hello world");

        // 4. Unlink existing cloud file -> MUST move to Drive Trash (trashed=true), NEVER permanent delete!
        fs::remove_file(mnt.join("My Drive/delete-me.txt")).expect("unlink delete-me.txt");
        assert!(!mnt.join("My Drive/delete-me.txt").exists());
    })
    .await
    .expect("blocking rw ops");

    // Wait for debounced write-back to upload `final.txt` cleanly
    let uploaded_ok = wait_until(Duration::from_secs(4), || {
        fake_drive.with_state(|st| {
            st.files
                .values()
                .any(|f| f.name == "final.txt" && f.content == b"hello world" && !f.trashed)
        })
    })
    .await;
    assert!(
        uploaded_ok,
        "debounced write-back must upload created/truncated/renamed file to Drive"
    );

    // Confirm `delete-me.txt` was moved to Trash (`trashed == true`), NEVER permanently deleted!
    let trash_verified = fake_drive.with_state(|st| {
        st.files
            .get("to_trash")
            .is_some_and(|f| f.trashed && f.content == b"move to drive trash")
    });
    assert!(
        trash_verified,
        "AGENTS.md §3.10: FUSE unlink MUST set trashed=true, never files.delete"
    );

    tokio::task::spawn_blocking(move || session.unmount())
        .await
        .expect("clean unmount");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn t73_vfs08_unlink_while_open_and_editor_safe_save_rename_over_open() {
    if !fuse_available() {
        eprintln!("skipping live FUSE3 VFS-08 test: /dev/fuse unavailable");
        return;
    }

    let tmp = TempDir::new().expect("tempdir");
    let fake_drive = Arc::new(FakeDriveServer::start().await);
    seed_delete_fixture(&fake_drive);
    fake_drive.with_state(|st| {
        st.seed_file(
            "ephemeral_id",
            "ephemeral.txt",
            "root",
            "text/plain",
            b"initial-ephemeral-bytes".to_vec(),
            None,
        );
        st.seed_file(
            "doc_original_id",
            "document.txt",
            "root",
            "text/plain",
            b"version-1-original-content".to_vec(),
            None,
        );
    });

    let drive = DriveClient::new(
        DriveEndpoints::for_local_mock(&fake_drive.base_url()).expect("endpoints"),
        Arc::new(StaticTokenProvider),
    )
    .expect("drive client");
    let db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
    let state_db = Arc::new(Mutex::new(db));
    let mountpoint = tmp.path().join("mnt_vfs08");

    let mut cfg = FuseMountConfig::read_write(AccountId::new(), mountpoint.clone());
    cfg.blobs_dir = Some(tmp.path().join("blobs"));
    cfg.writeback_debounce = Duration::from_millis(120);
    let handle = tokio::runtime::Handle::current();

    let session =
        tokio::task::spawn_blocking(move || mount_virtual_drive(cfg, &handle, drive, state_db))
            .await
            .expect("join mount")
            .expect("mount FUSE3 RW");

    let mnt = mountpoint.clone();
    let fd_state = Arc::clone(&fake_drive);
    tokio::task::spawn_blocking(move || {
        // --- Part A: VFS-08 Unlink-While-Open ---
        let eph_path = mnt.join("My Drive/ephemeral.txt");
        let mut eph_fd = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&eph_path)
            .expect("open ephemeral rw");
        // Unlink while descriptor is STILL open!
        fs::remove_file(&eph_path).expect("unlink while open");
        assert!(
            !eph_path.exists(),
            "unlinked-while-open entry must immediately disappear from directory"
        );
        // Must STILL NOT be trashed in cloud while descriptor remains open!
        assert!(
            !fd_state.with_state(|st| st.files["ephemeral_id"].trashed),
            "cloud trash must wait until final open descriptor closes"
        );
        // Open descriptor keeps reading & writing cleanly!
        let mut buf = String::new();
        eph_fd
            .read_to_string(&mut buf)
            .expect("read unlinked-while-open fd");
        assert_eq!(buf, "initial-ephemeral-bytes");
        eph_fd.seek(SeekFrom::End(0)).expect("seek end");
        eph_fd
            .write_all(b"+appended")
            .expect("write unlinked-while-open fd");
        eph_fd.seek(SeekFrom::Start(0)).expect("seek start");
        let mut buf2 = String::new();
        eph_fd
            .read_to_string(&mut buf2)
            .expect("re-read unlinked-while-open fd");
        assert_eq!(buf2, "initial-ephemeral-bytes+appended");
        drop(eph_fd);

        // --- Part B: VFS-08 Editor Safe-Save (`rename` temp over open existing file) ---
        let doc_path = mnt.join("My Drive/document.txt");
        let mut reader_fd = File::open(&doc_path).expect("open reader on document.txt");
        // Trigger initial read so backing blob exists & is populated
        let mut prefix = [0_u8; 9];
        reader_fd.read_exact(&mut prefix).expect("read v1 prefix");
        assert_eq!(&prefix, b"version-1");

        // Simulate LibreOffice / Vim / VS Code atomic safe-save: create temp file + write v2 + rename over doc
        let tmp_save = mnt.join("My Drive/.document.txt.swp.tmp");
        fs::write(&tmp_save, b"version-2-saved-atomically-by-editor").expect("write temp file");
        fs::rename(&tmp_save, &doc_path).expect("atomic safe-save rename over open file");
        assert!(!tmp_save.exists());

        // Old open reader fd MUST still read the remaining v1 bytes cleanly without corruption!
        let mut rest = String::new();
        reader_fd
            .read_to_string(&mut rest)
            .expect("old reader continues reading v1");
        assert_eq!(rest, "-original-content");
        drop(reader_fd);

        // New opens MUST immediately see v2!
        assert_eq!(
            fs::read(&doc_path).expect("new open reads v2"),
            b"version-2-saved-atomically-by-editor"
        );
    })
    .await
    .expect("blocking vfs08 assertions");

    // Verify ephemeral_id moved to Drive Trash after final fd closed
    let eph_trashed = wait_until(Duration::from_secs(3), || {
        fake_drive.with_state(|st| st.files["ephemeral_id"].trashed)
    })
    .await;
    assert!(
        eph_trashed,
        "VFS-08: unlinked-while-open file must be trashed in Drive after final release()"
    );

    // Verify editor safe-save updated the EXACT ORIGINAL `doc_original_id` (preserving cloud lineage!)
    let doc_updated = wait_until(Duration::from_secs(4), || {
        fake_drive.with_state(|st| {
            st.files
                .get("doc_original_id")
                .is_some_and(|f| !f.trashed && f.content == b"version-2-saved-atomically-by-editor")
        })
    })
    .await;
    assert!(
        doc_updated,
        "VFS-08: editor safe-save must upload v2 onto the ORIGINAL file_id preserving revision history"
    );

    tokio::task::spawn_blocking(move || session.unmount())
        .await
        .expect("clean unmount");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn t73_conflict_preservation_and_ts14_multithreaded_concurrency() {
    if !fuse_available() {
        eprintln!("skipping live FUSE3 TS-14 test: /dev/fuse unavailable");
        return;
    }

    let tmp = TempDir::new().expect("tempdir");
    let fake_drive = Arc::new(FakeDriveServer::start().await);
    fake_drive.with_state(|st| {
        st.seed_file(
            "shared_doc",
            "shared.txt",
            "root",
            "text/plain",
            b"v1-shared-base".to_vec(),
            None,
        );
    });

    let drive = DriveClient::new(
        DriveEndpoints::for_local_mock(&fake_drive.base_url()).expect("endpoints"),
        Arc::new(StaticTokenProvider),
    )
    .expect("drive client");
    let db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
    let state_db = Arc::new(Mutex::new(db));
    let mountpoint = tmp.path().join("mnt_ts14");

    let mut cfg = FuseMountConfig::read_write(AccountId::new(), mountpoint.clone());
    cfg.blobs_dir = Some(tmp.path().join("blobs"));
    cfg.writeback_debounce = Duration::from_millis(120);
    let handle = tokio::runtime::Handle::current();

    let state_db_c = Arc::clone(&state_db);
    let session =
        tokio::task::spawn_blocking(move || mount_virtual_drive(cfg, &handle, drive, state_db_c))
            .await
            .expect("join mount")
            .expect("mount FUSE3 RW");

    // 1. Read shared.txt so local SQLite caches base headRevisionId = rev_1
    let mnt = mountpoint.clone();
    let initial = tokio::task::spawn_blocking(move || {
        fs::read(mnt.join("My Drive/shared.txt")).expect("read shared v1")
    })
    .await
    .expect("join");
    assert_eq!(initial, b"v1-shared-base");

    // 2. Inject a concurrent remote edit in FakeDriveServer BEFORE local FUSE write commits (`T-T03`)
    fake_drive.with_state(|st| {
        st.update_file_content_remote("shared_doc", b"v2-remote-concurrent-edit".to_vec());
    });

    // 3. Perform local FUSE edit + 8 concurrent OS threads creating/writing/reading (`TS-14`)
    let mnt_c = mountpoint.clone();
    tokio::task::spawn_blocking(move || {
        fs::write(mnt_c.join("My Drive/shared.txt"), b"v2-local-fuse-edit")
            .expect("write local conflicting edit");

        let mut workers = Vec::new();
        for tid in 0..8_usize {
            let dir = mnt_c.join("My Drive");
            workers.push(thread::spawn(move || {
                let p = dir.join(format!("worker-{tid}.dat"));
                let payload = format!("thread-{tid}-payload-{}", "X".repeat(4096));
                fs::write(&p, payload.as_bytes()).expect("concurrent write");
                let read_back = fs::read(&p).expect("concurrent read");
                assert_eq!(read_back, payload.as_bytes());
                let listing_count = fs::read_dir(&dir).expect("concurrent readdir").count();
                assert!(listing_count >= 1);
            }));
        }
        for w in workers {
            w.join().expect("worker thread must not panic or deadlock");
        }
    })
    .await
    .expect("blocking ts14 + conflict writes");

    // 4. Verify conflict preservation: remote v2 intact + local edit uploaded as conflict copy + SQLite ConflictRecord
    let conflict_saved = wait_until(Duration::from_secs(5), || {
        fake_drive.with_state(|st| {
            let remote_intact = st
                .files
                .get("shared_doc")
                .is_some_and(|f| f.content == b"v2-remote-concurrent-edit");
            let conflict_copy_exists = st
                .files
                .values()
                .any(|f| f.name.contains("(conflict fuse-") && f.content == b"v2-local-fuse-edit");
            remote_intact && conflict_copy_exists
        })
    })
    .await;
    assert!(
        conflict_saved,
        "T-T03: concurrent remote edit must never be overwritten; local FUSE edit must be preserved as conflict copy"
    );

    let db_conflicts = {
        let db = state_db.lock().expect("db lock");
        db.list_conflicts(true).expect("list conflicts")
    };
    assert!(
        !db_conflicts.is_empty(),
        "FUSE conflict must be persisted into SQLite conflicts table"
    );

    // 5. Verify all 8 concurrent worker files uploaded intact to Drive (`TS-14`)
    let all_workers_uploaded = wait_until(Duration::from_secs(5), || {
        fake_drive.with_state(|st| {
            (0..8_usize).all(|tid| {
                let name = format!("worker-{tid}.dat");
                let expected = format!("thread-{tid}-payload-{}", "X".repeat(4096));
                st.files
                    .values()
                    .any(|f| f.name == name && f.content == expected.as_bytes())
            })
        })
    })
    .await;
    assert!(
        all_workers_uploaded,
        "TS-14: all 8 concurrent FUSE worker files must upload intact with zero corruption"
    );

    tokio::task::spawn_blocking(move || session.unmount())
        .await
        .expect("clean unmount");
}

// Exercise normal unlink below the 20% circuit breaker, even in a small test drive.
fn seed_delete_fixture(server: &FakeDriveServer) {
    server.with_state(|st| {
        for n in 0..5 {
            let id = format!("retained-{n}");
            st.seed_file(&id, &id, "root", "text/plain", vec![1], None);
        }
    });
}

#[test]
fn tiny_mount_still_blocks_a_delete_above_twenty_percent() {
    let tmp = TempDir::new().unwrap();
    let db = AccountStateDb::open(&tmp.path().join("state.sqlite")).unwrap();
    let db = Arc::new(Mutex::new(db));
    let guard = clonedrive_filesystem::FuseMassDeletionGuard::new(
        clonedrive_sync_engine::MassDeletionPolicy::default(),
    );
    assert!(matches!(
        guard.check_and_record_delete(&db),
        Err(
            clonedrive_filesystem::FilesystemError::MassDeletionBlocked {
                delete_count: 1,
                total_tracked: 1
            }
        )
    ));
    let pending = db
        .lock()
        .unwrap()
        .list_pending_mass_deletion_gates()
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].root_id, "fuse");
}
