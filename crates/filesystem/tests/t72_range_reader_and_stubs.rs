#![forbid(unsafe_code)]

use clonedrive_auth::AuthError;
use clonedrive_core::AccountId;
use clonedrive_drive_api::{AccessTokenProvider, DriveClient, DriveEndpoints};
use clonedrive_fake_drive::{FakeCapabilities, FakeDriveServer, FakeFile};
use clonedrive_filesystem::{
    FuseMountConfig, GOOGLE_DOC_MIME, GOOGLE_SHEET_MIME, GOOGLE_SLIDES_MIME, mount_virtual_drive,
    parse_and_validate_workspace_stub,
};
use clonedrive_storage::{
    AccountStateDb, ActiveHandleRegistry, CacheEvictionPolicy, StatvfsDiskSpaceProvider,
    allocated_disk_bytes, blob_path_for_file, enforce_cache_bounds,
};
use secrecy::SecretString;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::future::Future;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

#[derive(Debug)]
struct StaticTokenProvider;

impl AccessTokenProvider for StaticTokenProvider {
    fn access_token(
        &self,
    ) -> Pin<Box<dyn Future<Output = Result<SecretString, AuthError>> + Send + '_>> {
        Box::pin(async { Ok(SecretString::from("ya29.t72_fuse_token".to_owned())) })
    }

    fn on_unauthorized<'a>(
        &'a self,
        _rejected_token: &'a SecretString,
    ) -> Pin<Box<dyn Future<Output = Result<SecretString, AuthError>> + Send + 'a>> {
        Box::pin(async { Ok(SecretString::from("ya29.t72_fuse_token".to_owned())) })
    }
}

fn fuse_available() -> bool {
    Path::new("/dev/fuse").exists()
        && std::process::Command::new("fusermount3")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
}

fn parse_range_len(range_hdr: &str) -> Option<u64> {
    let rest = range_hdr.strip_prefix("bytes=")?;
    let (s, e) = rest.split_once('-')?;
    let start: u64 = s.parse().ok()?;
    let end: u64 = e.parse().ok()?;
    end.checked_sub(start)?.checked_add(1)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn b07_fuse3_500mib_random_seek_adaptive_range_and_open_handle_lru_protection() {
    const FILE_500_MIB: u64 = 500 * 1024 * 1024;
    if !fuse_available() {
        eprintln!("skipping live FUSE3 test: /dev/fuse or fusermount3 unavailable");
        return;
    }

    let tmp = TempDir::new().expect("tempdir");
    let fake_drive = FakeDriveServer::start().await;

    // Seed a 500 MiB virtual sparse-streamable file in FakeDriveServer (zero RAM bloat!)
    fake_drive.with_state(|st| {
        st.files.insert(
            "big_500m".to_owned(),
            FakeFile {
                id: "big_500m".to_owned(),
                drive_id: None,
                parents: vec!["root".to_owned()],
                name: "archive-500m.iso".to_owned(),
                mime_type: "application/octet-stream".to_owned(),
                content: Vec::new(),
                override_size: Some(FILE_500_MIB),
                override_md5: None,
                override_sha256: None,
                virtual_fill_byte: Some(0x5A),
                head_revision_id: Some("rev-500m-1".to_owned()),
                version: 1,
                modified_time: "2026-12-14T10:00:00Z".to_owned(),
                viewed_by_me_time: None,
                trashed: false,
                starred: false,
                shared_with_me: false,
                shortcut_details: None,
                web_view_link: None,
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
    let blobs_dir = tmp.path().join("blobs");
    let mountpoint = tmp.path().join("mnt");
    let active_handles = ActiveHandleRegistry::new();
    let state_db = Arc::new(Mutex::new(db));

    let mut cfg = FuseMountConfig::read_only(AccountId::new(), mountpoint.clone());
    cfg.blobs_dir = Some(blobs_dir.clone());
    cfg.active_handles = active_handles.clone();
    cfg.eviction_policy = CacheEvictionPolicy {
        max_cache_bytes: 64 * 1024 * 1024,
        min_free_space_bytes: 1024 * 1024,
        low_water_percent: 85,
    };

    let handle = tokio::runtime::Handle::current();
    let state_db_c = Arc::clone(&state_db);
    let session =
        tokio::task::spawn_blocking(move || mount_virtual_drive(cfg, &handle, drive, state_db_c))
            .await
            .expect("join mount")
            .expect("mount FUSE3");

    let mnt = mountpoint.clone();
    let blobs_c = blobs_dir.clone();
    let handles_c = active_handles.clone();
    let db_c = Arc::clone(&state_db);
    let elapsed = tokio::task::spawn_blocking(move || {
        let t0 = Instant::now();
        let file_path = mnt.join("My Drive/archive-500m.iso");
        let meta = fs::metadata(&file_path).expect("stat 500 MiB file");
        assert_eq!(meta.len(), FILE_500_MIB);

        let mut f = File::open(&file_path).expect("open 500 MiB file");
        // Verify active handle refcount protects open blob against LRU eviction (`T6.2` + `T7.2`)
        assert!(
            handles_c.is_open("big_500m"),
            "open FUSE file MUST hold ActiveHandleGuard"
        );

        let mut buf = vec![0_u8; 4096];
        // 1. Read start (offset 0) -> 1 MiB initial fetch
        f.read_exact(&mut buf).expect("read offset 0");
        assert!(buf.iter().all(|&b| b == 0x5A));

        // 2. Random seek to 250 MiB -> sparse range fetch
        f.seek(SeekFrom::Start(250 * 1024 * 1024))
            .expect("seek 250 MiB");
        f.read_exact(&mut buf).expect("read 250 MiB");
        assert!(buf.iter().all(|&b| b == 0x5A));

        // 3. Random seek to 499 MiB -> sparse range fetch near EOF
        f.seek(SeekFrom::Start(499 * 1024 * 1024))
            .expect("seek 499 MiB");
        f.read_exact(&mut buf).expect("read 499 MiB");
        assert!(buf.iter().all(|&b| b == 0x5A));

        // 4. Aggressive LRU eviction while file is STILL open MUST NOT unlink our blob!
        {
            let mut db = db_c.lock().expect("lock db");
            let report = enforce_cache_bounds(
                &mut db,
                &blobs_c,
                CacheEvictionPolicy {
                    max_cache_bytes: 1, // tiny cap forces eviction attempt
                    min_free_space_bytes: 1024,
                    low_water_percent: 50,
                },
                &handles_c,
                &StatvfsDiskSpaceProvider,
                0,
            )
            .expect("eviction check");
            assert!(
                report.evicted_file_ids.is_empty(),
                "LRU eviction MUST NOT evict an actively open FUSE file"
            );
            assert!(report.skipped_open_handles >= 1);
        }

        // 5. Sequential read starting at 100 MiB across 3.5 MiB -> triggers adaptive doubling
        // (1 MiB -> 2 MiB -> 4 MiB)
        f.seek(SeekFrom::Start(100 * 1024 * 1024))
            .expect("seek 100 MiB");
        let mut seq_buf = vec![0_u8; 256 * 1024];
        for _ in 0..14 {
            f.read_exact(&mut seq_buf).expect("sequential read");
            assert!(seq_buf.iter().all(|&b| b == 0x5A));
        }

        // 6. Verify physical disk usage of 500 MiB sparse blob stays tiny (`<< 500 MiB`)
        let blob_path = blob_path_for_file(&blobs_c, "big_500m");
        let phys = allocated_disk_bytes(&blob_path).expect("allocated_disk_bytes");
        assert!(
            phys < 32 * 1024 * 1024,
            "B-07 sparse blob physical allocation ({phys} bytes) must stay << 500 MiB"
        );

        drop(f);
        t0.elapsed()
    })
    .await
    .expect("blocking B-07 assertions");

    // Kernel release may arrive asynchronously right after close; poll briefly up to 1s.
    let deadline = Instant::now() + Duration::from_secs(1);
    while active_handles.is_open("big_500m") && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !active_handles.is_open("big_500m"),
        "closing FUSE file must release ActiveHandleGuard"
    );

    // Inspect HTTP Range requests sent to FakeDriveServer to confirm adaptive doubling (`1 MiB -> 2 MiB+`)
    let range_lengths: Vec<u64> = fake_drive.with_state(|st| {
        st.media_range_requests
            .iter()
            .filter(|(fid, _)| fid == "big_500m")
            .filter_map(|(_, hdr)| hdr.as_deref().and_then(parse_range_len))
            .collect()
    });
    assert!(
        !range_lengths.is_empty(),
        "expected HTTP Range requests for big_500m"
    );
    assert!(
        range_lengths.contains(&(1024 * 1024)),
        "expected initial 1 MiB Range request, got {range_lengths:?}"
    );
    assert!(
        range_lengths.iter().any(|&len| len >= 2 * 1024 * 1024),
        "expected adaptive doubled (>= 2 MiB) Range request during sequential read, got {range_lengths:?}"
    );
    eprintln!(
        "B-07 PASS: 500 MiB sparse seek + sequential doubling completed in {elapsed:?}, range chunks = {range_lengths:?}"
    );

    tokio::task::spawn_blocking(move || session.unmount())
        .await
        .expect("clean unmount");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn t72_workspace_stubs_zero_download_url_security_and_bounded_timeout() {
    if !fuse_available() {
        eprintln!("skipping live FUSE3 test: /dev/fuse or fusermount3 unavailable");
        return;
    }

    let tmp = TempDir::new().expect("tempdir");
    let fake_drive = FakeDriveServer::start().await;

    fake_drive.with_state(|st| {
        st.files.insert(
            "gdoc_1".to_owned(),
            make_workspace_file(
                "gdoc_1",
                "Architecture",
                GOOGLE_DOC_MIME,
                Some("https://docs.google.com/document/d/gdoc_1/edit"),
            ),
        );
        // Malicious webViewLink in cloud metadata MUST be rejected and replaced by safe canonical URL (`T-E03`)
        st.files.insert(
            "gsheet_evil".to_owned(),
            make_workspace_file(
                "gsheet_evil",
                "Q4 Budget",
                GOOGLE_SHEET_MIME,
                Some("javascript:alert(1)"),
            ),
        );
        st.files.insert(
            "gslides_1".to_owned(),
            make_workspace_file("gslides_1", "Launch Deck", GOOGLE_SLIDES_MIME, None),
        );
        st.seed_file(
            "slow_bin",
            "stalled.bin",
            "root",
            "application/octet-stream",
            vec![0xAB; 4096],
            None,
        );
        // Inject 1.5s server stall to test bounded FUSE timeout (`request_timeout = 250ms`)
        st.faults.download_delay_ms = Some(1500);
    });

    let drive = DriveClient::new(
        DriveEndpoints::for_local_mock(&fake_drive.base_url()).expect("endpoints"),
        Arc::new(StaticTokenProvider),
    )
    .expect("drive client");

    let db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");
    let mountpoint = tmp.path().join("mnt_stubs");
    let mut cfg = FuseMountConfig::read_only(AccountId::new(), mountpoint.clone());
    cfg.blobs_dir = Some(tmp.path().join("blobs"));
    cfg.request_timeout = Duration::from_millis(250);

    let handle = tokio::runtime::Handle::current();
    let state_db = Arc::new(Mutex::new(db));
    let session =
        tokio::task::spawn_blocking(move || mount_virtual_drive(cfg, &handle, drive, state_db))
            .await
            .expect("join mount")
            .expect("mount FUSE3");

    let mnt = mountpoint.clone();
    tokio::task::spawn_blocking(move || {
        // 1. Read .gdoc / .gsheet / .gslides stubs directly from FUSE3
        let gdoc_bytes =
            fs::read(mnt.join("My Drive/Architecture.gdoc")).expect("read Architecture.gdoc");
        let gdoc = parse_and_validate_workspace_stub(&gdoc_bytes).expect("valid gdoc stub");
        assert_eq!(gdoc.doc_id, "gdoc_1");
        assert_eq!(gdoc.url, "https://docs.google.com/document/d/gdoc_1/edit");
        assert!(gdoc.read_only);

        let gsheet_bytes =
            fs::read(mnt.join("My Drive/Q4 Budget.gsheet")).expect("read Q4 Budget.gsheet");
        let gsheet = parse_and_validate_workspace_stub(&gsheet_bytes).expect("valid safe gsheet");
        assert_eq!(
            gsheet.url, "https://docs.google.com/spreadsheets/d/gsheet_evil/edit",
            "T-E03: malicious javascript: link must NEVER appear in stub"
        );

        let gslides_path = mnt.join("My Drive/Launch Deck.gslides");
        let gslides_meta = fs::metadata(&gslides_path).expect("stat gslides");
        let gslides_bytes = fs::read(&gslides_path).expect("read gslides");
        assert_eq!(gslides_meta.len(), gslides_bytes.len() as u64);

        // 2. Bounded timeout test: stalled binary file MUST fail quickly (well under the 1.5s
        // server stall) without hanging! Note: Linux FUSE page-cache read maps ETIMEDOUT to EIO.
        let t0 = Instant::now();
        let err = fs::read(mnt.join("My Drive/stalled.bin"))
            .expect_err("stalled download must hit bounded FUSE timeout");
        assert!(
            t0.elapsed() < Duration::from_millis(900),
            "FUSE read must respect bounded 250ms timeout (server stall is 1500ms), took {:?}",
            t0.elapsed()
        );
        assert!(
            matches!(err.raw_os_error(), Some(libc::ETIMEDOUT | libc::EIO)),
            "expected ETIMEDOUT or kernel-mapped EIO on stalled download, got {err:?}"
        );
    })
    .await
    .expect("blocking stub & timeout assertions");

    // Verify ZERO media downloads occurred for Workspace stubs
    let stub_media_hits = fake_drive.with_state(|st| {
        st.media_range_requests
            .iter()
            .filter(|(fid, _)| {
                fid.starts_with("gdoc_")
                    || fid.starts_with("gsheet_")
                    || fid.starts_with("gslides_")
            })
            .count()
    });
    assert_eq!(
        stub_media_hits, 0,
        "Workspace stubs must NEVER trigger alt=media downloads"
    );

    tokio::task::spawn_blocking(move || session.unmount())
        .await
        .expect("clean unmount");
}

fn make_workspace_file(
    id: &str,
    name: &str,
    mime_type: &str,
    web_view_link: Option<&str>,
) -> FakeFile {
    FakeFile {
        id: id.to_owned(),
        drive_id: None,
        parents: vec!["root".to_owned()],
        name: name.to_owned(),
        mime_type: mime_type.to_owned(),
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
        web_view_link: web_view_link.map(str::to_owned),
        thumbnail_link: None,
        export_links: BTreeMap::new(),
        capabilities: FakeCapabilities::default(),
    }
}
