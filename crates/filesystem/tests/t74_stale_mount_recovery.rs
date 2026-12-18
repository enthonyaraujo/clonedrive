#![forbid(unsafe_code)]

use clonedrive_auth::AuthError;
use clonedrive_core::AccountId;
use clonedrive_drive_api::{AccessTokenProvider, DriveClient, DriveEndpoints};
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_filesystem::{
    FilesystemError, FuseMountConfig, StaleMountRecoveryOutcome,
    is_clonedrive_mounted_in_mountinfo, mount_virtual_drive, recover_all_managed_stale_mounts,
    recover_stale_mountpoint,
};
use clonedrive_storage::AccountStateDb;
use secrecy::SecretString;
use std::fs;
use std::future::Future;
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
        Box::pin(async { Ok(SecretString::from("ya29.t74_token".to_owned())) })
    }

    fn on_unauthorized<'a>(
        &'a self,
        _rejected_token: &'a SecretString,
    ) -> Pin<Box<dyn Future<Output = Result<SecretString, AuthError>> + Send + 'a>> {
        Box::pin(async { Ok(SecretString::from("ya29.t74_token".to_owned())) })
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
async fn ts08_stale_mount_recovery_enforces_managed_root_and_cleanly_remounts() {
    let tmp = TempDir::new().expect("tempdir");
    let managed_root = tmp.path().join("Google Drive");
    let account_mnt = managed_root.join("acct-ts08");
    fs::create_dir_all(&account_mnt).expect("mkdir");

    // 1. Security guard: NEVER run `fusermount3 -uz` on `/` or paths outside `managed_root`!
    for forbidden in [
        Path::new("/"),
        managed_root.as_path(),
        tmp.path(),
        Path::new("/tmp"),
    ] {
        let err = recover_stale_mountpoint(forbidden, &managed_root)
            .expect_err("must refuse recovery outside managed_root");
        assert!(
            matches!(err, FilesystemError::InvalidMountpoint { .. }),
            "expected InvalidMountpoint for {}, got {err:?}",
            forbidden.display()
        );
    }

    // 2. Clean unmounted path returns `Clean` without touching anything.
    assert_eq!(
        recover_stale_mountpoint(&account_mnt, &managed_root).expect("clean check"),
        StaleMountRecoveryOutcome::Clean
    );

    if !fuse_available() {
        eprintln!("skipping live FUSE3 mount recovery portion: /dev/fuse unavailable");
        return;
    }

    let fake_drive = FakeDriveServer::start().await;
    fake_drive.with_state(|st| {
        st.seed_file(
            "ts08_doc",
            "hello-after-recovery.txt",
            "root",
            "text/plain",
            b"intact across recovery".to_vec(),
            None,
        );
    });

    let drive = DriveClient::new(
        DriveEndpoints::for_local_mock(&fake_drive.base_url()).expect("endpoints"),
        Arc::new(StaticTokenProvider),
    )
    .expect("drive client");
    let db_path = tmp.path().join("state.sqlite");
    let db = AccountStateDb::open(&db_path).expect("open db");
    let state_db = Arc::new(Mutex::new(db));
    let handle = tokio::runtime::Handle::current();

    // 3. Mount a live FUSE3 session and verify it appears in `/proc/self/mountinfo` as `fuse.clonedrive`
    let mut cfg1 = FuseMountConfig::read_only(AccountId::new(), account_mnt.clone());
    cfg1.blobs_dir = Some(tmp.path().join("blobs"));
    let drive_c = drive.clone();
    let db_c = Arc::clone(&state_db);
    let handle_c = handle.clone();
    let session1 =
        tokio::task::spawn_blocking(move || mount_virtual_drive(cfg1, &handle_c, drive_c, db_c))
            .await
            .expect("join mount1")
            .expect("mount1");

    let mountinfo = fs::read_to_string("/proc/self/mountinfo").expect("read mountinfo");
    assert!(
        is_clonedrive_mounted_in_mountinfo(&account_mnt, &mountinfo),
        "live FUSE3 mount must be visible in /proc/self/mountinfo as fuse.clonedrive"
    );

    // 4. Simulate boot-time recovery scanning `managed_root` and unmounting an orphaned mount via
    // `fusermount3 -uz`, then cleanly remounting and reading the file without errors (`TS-08`).
    let root_c = managed_root.clone();
    let mnt_c = account_mnt.clone();
    let recovered = tokio::task::spawn_blocking(move || recover_all_managed_stale_mounts(&root_c))
        .await
        .expect("join recovery")
        .expect("recovery ok");
    assert_eq!(
        recovered,
        vec![(
            mnt_c.clone(),
            StaleMountRecoveryOutcome::RecoveredStaleMount
        )]
    );

    // Join old session cleanly now that fusermount3 detached it.
    tokio::task::spawn_blocking(move || session1.unmount())
        .await
        .expect("drop old session");

    // 5. Remount on the exact same recovered mountpoint and verify intact reads!
    let mut cfg2 = FuseMountConfig::read_only(AccountId::new(), account_mnt.clone());
    cfg2.blobs_dir = Some(tmp.path().join("blobs"));
    let session2 =
        tokio::task::spawn_blocking(move || mount_virtual_drive(cfg2, &handle, drive, state_db))
            .await
            .expect("join mount2")
            .expect("remount after recovery");

    let mnt_verify = account_mnt.clone();
    let content = tokio::task::spawn_blocking(move || {
        fs::read(mnt_verify.join("My Drive/hello-after-recovery.txt"))
            .expect("read file after stale-mount recovery and remount")
    })
    .await
    .expect("join read");
    assert_eq!(content, b"intact across recovery");

    tokio::task::spawn_blocking(move || session2.unmount())
        .await
        .expect("clean final unmount");
}
