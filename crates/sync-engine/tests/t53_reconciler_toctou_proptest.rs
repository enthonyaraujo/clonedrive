#![forbid(unsafe_code)]

use clonedrive_core::AccountId;
use clonedrive_drive_api::{
    AdaptivePacer, DriveClient, DriveEndpoints, PacerConfig, StaticTokenProvider,
};
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_storage::{AccountStateDb, MassDeleteDirection, SyncMode, SyncRootRecord};
use clonedrive_sync_engine::{
    BaseSnapshotNode, LocalSnapshotNode, MassDeletionPolicy, RemoteSnapshotNode, SyncAction,
    SyncReconciler, plan_three_way_sync,
};
use clonedrive_transfer_engine::{
    AccountTransferContext, NetworkMonitor, NetworkState, StreamingDualHasher, TransferEngine,
    TransferEngineConfig,
};
use proptest::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;

fn hash_str(s: &[u8]) -> String {
    let mut h = StreamingDualHasher::new();
    h.update(s);
    h.finalize().sha256_hex
}

fn build_transfer_ctx(
    server: &FakeDriveServer,
    tmp: &TempDir,
    db_name: &str,
    engine: &TransferEngine,
) -> Arc<AccountTransferContext> {
    let endpoints =
        DriveEndpoints::for_local_mock(&server.base_url()).expect("valid mock endpoints");
    let drive = DriveClient::new(
        endpoints,
        Arc::new(StaticTokenProvider::new("fake-t53-token")),
    )
    .expect("drive client");
    let db = AccountStateDb::open(&tmp.path().join(db_name)).expect("open db");
    let pacer = Arc::new(AdaptivePacer::new(PacerConfig {
        min_spacing: Duration::ZERO,
        base_backoff: Duration::from_millis(2),
        max_backoff: Duration::from_millis(10),
        max_retries: 4,
        daily_quota_cooldown: Duration::from_secs(60),
    }));
    Arc::new(AccountTransferContext {
        account_id: AccountId::new(),
        drive,
        state_db: Arc::new(Mutex::new(db)),
        pacer,
        account_semaphore: engine.new_account_semaphore(),
        quarantine_dir: tmp.path().join("quarantine"),
    })
}

/// Action generator for the 10,000-case `proptest` mathematical oracle (`TEST_STRATEGY.md` §3).
#[derive(Debug, Clone)]
enum FileMutation {
    Unchanged,
    Edit(u8),
    Delete,
}

fn mutation_strategy() -> impl Strategy<Value = FileMutation> {
    prop_oneof![
        4 => Just(FileMutation::Unchanged),
        3 => (1_u8..=40_u8).prop_map(FileMutation::Edit),
        2 => Just(FileMutation::Delete),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(10_000))]

    #[test]
    fn proptest_10000_cases_sync_oracle_four_mathematical_invariants(
        existing in prop::collection::vec((mutation_strategy(), mutation_strategy()), 0..=8),
        local_new in prop::collection::vec(100_u8..=130_u8, 0..=3),
        remote_new in prop::collection::vec(200_u8..=230_u8, 0..=3),
        same_path_collision in any::<bool>(),
    ) {
        let mut base = Vec::new();
        let mut local_map: BTreeMap<PathBuf, LocalSnapshotNode> = BTreeMap::new();
        let mut remote_map: BTreeMap<String, RemoteSnapshotNode> = BTreeMap::new();
        let mut unsynced_local_hashes: BTreeSet<String> = BTreeSet::new();

        for (idx, (loc_mut, rem_mut)) in existing.iter().enumerate() {
            let fid = format!("fid_{idx}");
            let rel = PathBuf::from(format!("file_{idx}.txt"));
            let base_sha = format!("sha_base_{idx}");
            let inode = 1000 + idx as u64;

            base.push(BaseSnapshotNode {
                file_id: fid.clone(),
                relative_path: rel.clone(),
                local_inode: Some(inode),
                local_dev: Some(1),
                sha256: base_sha.clone(),
                head_revision_id: Some("rev-1".to_owned()),
                remote_parent_id: Some("root".to_owned()),
                remote_name: format!("file_{idx}.txt"),
            });

            match loc_mut {
                FileMutation::Unchanged => {
                    local_map.insert(rel.clone(), LocalSnapshotNode {
                        relative_path: rel.clone(),
                        sha256: base_sha.clone(),
                        size_bytes: 16,
                        inode,
                        dev: 1,
                    });
                }
                FileMutation::Edit(tag) => {
                    let sha = format!("sha_local_{idx}_{tag}");
                    unsynced_local_hashes.insert(sha.clone());
                    local_map.insert(rel.clone(), LocalSnapshotNode {
                        relative_path: rel.clone(),
                        sha256: sha,
                        size_bytes: 24,
                        inode,
                        dev: 1,
                    });
                }
                FileMutation::Delete => {}
            }

            match rem_mut {
                FileMutation::Unchanged => {
                    remote_map.insert(fid.clone(), RemoteSnapshotNode {
                        file_id: fid.clone(),
                        relative_path: rel.clone(),
                        sha256: base_sha,
                        head_revision_id: Some("rev-1".to_owned()),
                        parent_id: Some("root".to_owned()),
                        remote_name: format!("file_{idx}.txt"),
                        trashed: false,
                    });
                }
                FileMutation::Edit(tag) => {
                    let sha = format!("sha_remote_{idx}_{tag}");
                    remote_map.insert(fid.clone(), RemoteSnapshotNode {
                        file_id: fid.clone(),
                        relative_path: rel.clone(),
                        sha256: sha,
                        head_revision_id: Some("rev-2".to_owned()),
                        parent_id: Some("root".to_owned()),
                        remote_name: format!("file_{idx}.txt"),
                        trashed: false,
                    });
                }
                FileMutation::Delete => {}
            }
        }

        for (i, tag) in local_new.iter().enumerate() {
            let rel = PathBuf::from(format!("local_new_{i}.txt"));
            let sha = format!("sha_lnew_{i}_{tag}");
            unsynced_local_hashes.insert(sha.clone());
            local_map.insert(rel.clone(), LocalSnapshotNode {
                relative_path: rel,
                sha256: sha,
                size_bytes: 32,
                inode: 5000 + i as u64,
                dev: 1,
            });
        }

        for (i, tag) in remote_new.iter().enumerate() {
            let fid = format!("rnew_{i}");
            let rel = if same_path_collision && i == 0 && !local_new.is_empty() {
                PathBuf::from("local_new_0.txt")
            } else {
                PathBuf::from(format!("remote_new_{i}.txt"))
            };
            let sha = format!("sha_rnew_{i}_{tag}");
            remote_map.insert(fid.clone(), RemoteSnapshotNode {
                file_id: fid,
                relative_path: rel.clone(),
                sha256: sha,
                head_revision_id: Some("rev-1".to_owned()),
                parent_id: Some("root".to_owned()),
                remote_name: rel.to_string_lossy().into_owned(),
                trashed: false,
            });
        }

        let local_vec: Vec<LocalSnapshotNode> = local_map.values().cloned().collect();
        let remote_vec: Vec<RemoteSnapshotNode> = remote_map.values().cloned().collect();
        let plan = plan_three_way_sync(
            &base,
            &local_vec,
            &remote_vec,
            SyncMode::Mirror,
            &[],
            MassDeletionPolicy::default(),
            false,
        );

        // Apply planned actions to simulated model state
        let mut next_base: BTreeMap<String, BaseSnapshotNode> =
            base.into_iter().map(|b| (b.file_id.clone(), b)).collect();
        let mut next_local = local_map;
        let mut next_remote = remote_map;
        let mut next_id_seq = 900_usize;
        let mut had_conflict = false;
        let has_blocked_mass_del = !plan.blocked_mass_deletions.is_empty();

        for action in &plan.actions {
            // Invariant 4 (Containment): every planned relative path is strictly contained
            let check_rel = |p: &PathBuf| {
                !p.is_absolute()
                    && !p.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir))
                    && !p.to_string_lossy().contains('\0')
            };

            match action {
                SyncAction::AdoptSynced { file_id, relative_path, sha256, head_revision_id } => {
                    prop_assert!(check_rel(relative_path));
                    let ino = next_local.get(relative_path).map(|l| l.inode);
                    next_base.insert(file_id.clone(), BaseSnapshotNode {
                        file_id: file_id.clone(),
                        relative_path: relative_path.clone(),
                        local_inode: ino,
                        local_dev: Some(1),
                        sha256: sha256.clone(),
                        head_revision_id: head_revision_id.clone(),
                        remote_parent_id: Some("root".to_owned()),
                        remote_name: relative_path.to_string_lossy().into_owned(),
                    });
                }
                SyncAction::UploadCreate { relative_path } => {
                    prop_assert!(check_rel(relative_path));
                    let loc = next_local.get(relative_path).expect("local exists").clone();
                    let fid = format!("up_{next_id_seq}");
                    next_id_seq += 1;
                    next_remote.insert(fid.clone(), RemoteSnapshotNode {
                        file_id: fid.clone(),
                        relative_path: relative_path.clone(),
                        sha256: loc.sha256.clone(),
                        head_revision_id: Some("rev-1".to_owned()),
                        parent_id: Some("root".to_owned()),
                        remote_name: relative_path.to_string_lossy().into_owned(),
                        trashed: false,
                    });
                    next_base.insert(fid.clone(), BaseSnapshotNode {
                        file_id: fid,
                        relative_path: relative_path.clone(),
                        local_inode: Some(loc.inode),
                        local_dev: Some(loc.dev),
                        sha256: loc.sha256,
                        head_revision_id: Some("rev-1".to_owned()),
                        remote_parent_id: Some("root".to_owned()),
                        remote_name: relative_path.to_string_lossy().into_owned(),
                    });
                }
                SyncAction::UploadUpdate { file_id, relative_path, local_sha256, .. } => {
                    prop_assert!(check_rel(relative_path));
                    let loc = next_local.get(relative_path).expect("local exists").clone();
                    if let Some(rem) = next_remote.get_mut(file_id) {
                        rem.sha256.clone_from(local_sha256);
                        rem.head_revision_id = Some("rev-3".to_owned());
                    }
                    next_base.insert(file_id.clone(), BaseSnapshotNode {
                        file_id: file_id.clone(),
                        relative_path: relative_path.clone(),
                        local_inode: Some(loc.inode),
                        local_dev: Some(loc.dev),
                        sha256: local_sha256.clone(),
                        head_revision_id: Some("rev-3".to_owned()),
                        remote_parent_id: Some("root".to_owned()),
                        remote_name: relative_path.to_string_lossy().into_owned(),
                    });
                }
                SyncAction::DownloadCreate { file_id, relative_path, expected_sha256 }
                | SyncAction::DownloadUpdate { file_id, relative_path, expected_sha256 } => {
                    prop_assert!(check_rel(relative_path));
                    let ino = 7000 + next_id_seq as u64;
                    next_id_seq += 1;
                    next_local.insert(relative_path.clone(), LocalSnapshotNode {
                        relative_path: relative_path.clone(),
                        sha256: expected_sha256.clone(),
                        size_bytes: 20,
                        inode: ino,
                        dev: 1,
                    });
                    let rev = next_remote.get(file_id).and_then(|r| r.head_revision_id.clone());
                    next_base.insert(file_id.clone(), BaseSnapshotNode {
                        file_id: file_id.clone(),
                        relative_path: relative_path.clone(),
                        local_inode: Some(ino),
                        local_dev: Some(1),
                        sha256: expected_sha256.clone(),
                        head_revision_id: rev,
                        remote_parent_id: Some("root".to_owned()),
                        remote_name: relative_path.to_string_lossy().into_owned(),
                    });
                }
                SyncAction::TrashRemote { file_id, relative_path } => {
                    prop_assert!(check_rel(relative_path));
                    next_remote.remove(file_id);
                    next_base.remove(file_id);
                }
                SyncAction::DeleteLocal { file_id, relative_path }
                | SyncAction::DeselectLocalOnly { file_id, relative_path } => {
                    prop_assert!(check_rel(relative_path));
                    next_local.remove(relative_path);
                    next_base.remove(file_id);
                }
                SyncAction::ConflictPreserveBoth { file_id, relative_path, local_sha256, remote_sha256, conflict_copy_rel } => {
                    had_conflict = true;
                    prop_assert!(check_rel(relative_path));
                    prop_assert!(check_rel(conflict_copy_rel));
                    // Preserve local version in conflict_copy_rel and download remote into relative_path
                    let ino_copy = 8000 + next_id_seq as u64;
                    next_id_seq += 1;
                    next_local.insert(conflict_copy_rel.clone(), LocalSnapshotNode {
                        relative_path: conflict_copy_rel.clone(),
                        sha256: local_sha256.clone(),
                        size_bytes: 24,
                        inode: ino_copy,
                        dev: 1,
                    });
                    let ino_rem = 8500 + next_id_seq as u64;
                    next_id_seq += 1;
                    next_local.insert(relative_path.clone(), LocalSnapshotNode {
                        relative_path: relative_path.clone(),
                        sha256: remote_sha256.clone(),
                        size_bytes: 24,
                        inode: ino_rem,
                        dev: 1,
                    });
                    next_base.insert(file_id.clone(), BaseSnapshotNode {
                        file_id: file_id.clone(),
                        relative_path: relative_path.clone(),
                        local_inode: Some(ino_rem),
                        local_dev: Some(1),
                        sha256: remote_sha256.clone(),
                        head_revision_id: Some("rev-2".to_owned()),
                        remote_parent_id: Some("root".to_owned()),
                        remote_name: relative_path.to_string_lossy().into_owned(),
                    });
                }
                SyncAction::ConflictLocalModifiedRemoteDeleted { file_id, relative_path, local_sha256 } => {
                    had_conflict = true;
                    prop_assert!(check_rel(relative_path));
                    let loc = next_local.get(relative_path).expect("local exists").clone();
                    next_base.remove(file_id);
                    let new_fid = format!("reup_{next_id_seq}");
                    next_id_seq += 1;
                    next_remote.insert(new_fid.clone(), RemoteSnapshotNode {
                        file_id: new_fid.clone(),
                        relative_path: relative_path.clone(),
                        sha256: local_sha256.clone(),
                        head_revision_id: Some("rev-1".to_owned()),
                        parent_id: Some("root".to_owned()),
                        remote_name: relative_path.to_string_lossy().into_owned(),
                        trashed: false,
                    });
                    next_base.insert(new_fid.clone(), BaseSnapshotNode {
                        file_id: new_fid,
                        relative_path: relative_path.clone(),
                        local_inode: Some(loc.inode),
                        local_dev: Some(loc.dev),
                        sha256: local_sha256.clone(),
                        head_revision_id: Some("rev-1".to_owned()),
                        remote_parent_id: Some("root".to_owned()),
                        remote_name: relative_path.to_string_lossy().into_owned(),
                    });
                }
                SyncAction::RemoteMoveOrRename { .. } | SyncAction::LocalMoveOrRename { .. } => {}
            }
        }

        // Remove base entries where both local and remote were deleted cleanly
        next_base.retain(|fid, b| {
            next_local.contains_key(&b.relative_path) || next_remote.contains_key(fid)
        });

        // INVARIANT 1 (Zero Unsynced Local Data Loss): EVERY unsynced local SHA-256 MUST still exist locally!
        let surviving_local_hashes: BTreeSet<String> =
            next_local.values().map(|l| l.sha256.clone()).collect();
        for must_keep in &unsynced_local_hashes {
            prop_assert!(
                surviving_local_hashes.contains(must_keep),
                "UNSYNCED LOCAL EDIT LOST! missing hash {must_keep}"
            );
        }

        // INVARIANT 2 & 3 (Idempotence & Convergence when no unresolved conflict/mass-delete block):
        if !had_conflict && !has_blocked_mass_del {
            let local_tuples: BTreeSet<(PathBuf, String)> = next_local
                .values()
                .map(|l| (l.relative_path.clone(), l.sha256.clone()))
                .collect();
            let remote_tuples: BTreeSet<(PathBuf, String)> = next_remote
                .values()
                .map(|r| (r.relative_path.clone(), r.sha256.clone()))
                .collect();
            prop_assert_eq!(local_tuples, remote_tuples, "local and remote must converge");

            let base_v: Vec<_> = next_base.values().cloned().collect();
            let local_v: Vec<_> = next_local.values().cloned().collect();
            let remote_v: Vec<_> = next_remote.values().cloned().collect();
            let pass2 = plan_three_way_sync(
                &base_v,
                &local_v,
                &remote_v,
                SyncMode::Mirror,
                &[],
                MassDeletionPolicy::default(),
                false,
            );
            prop_assert!(
                pass2.actions.is_empty(),
                "second reconciliation pass must be idempotent (0 actions), got {:?}",
                pass2.actions
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts05_toctou_mid_upload_race_detected_by_revisions_list_and_both_versions_preserved() {
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        st.seed_file(
            "f_toctou",
            "report.txt",
            "root",
            "text/plain",
            b"initial-v1".to_vec(),
            None,
        );
    });

    let tmp = TempDir::new().expect("tempdir");
    let sync_root = tmp.path().join("mirror");
    fs::create_dir(&sync_root).expect("mkdir");

    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_transfer_ctx(&server, &tmp, "toctou.sqlite3", &engine);

    let root_rec = SyncRootRecord {
        root_id: "root-toctou".to_owned(),
        drive_id: "my_drive".to_owned(),
        remote_folder_id: "root".to_owned(),
        local_path: sync_root.to_string_lossy().into_owned(),
        mode: SyncMode::Mirror,
        paused: false,
        exclude_rules: Vec::new(),
        selected_subtrees: Vec::new(),
    };
    ctx.state_db
        .lock()
        .expect("lock")
        .upsert_sync_root(&root_rec)
        .expect("upsert root");

    let reconciler = SyncReconciler::new(MassDeletionPolicy::default(), 256 * 1024);

    // 1. Initial sync downloads `report.txt` (rev-1)
    let r1 = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, false)
        .await
        .expect("initial sync");
    assert_eq!(r1.downloaded, 1);
    assert_eq!(
        fs::read(sync_root.join("report.txt")).expect("read"),
        b"initial-v1"
    );

    // 2. Edit locally AND arm FakeDrive TOCTOU hook so a concurrent remote edit (`rev-2`) lands
    //    AFTER Stage 1 pre-flight check passes and BEFORE Stage 2 resumable upload finalizes!
    let local_v2 = b"local-v2-content-must-survive".to_vec();
    let remote_raced_v2 = b"concurrent-remote-v2-raced-in-toctou-window".to_vec();
    fs::write(sync_root.join("report.txt"), &local_v2).expect("local edit");
    server.with_state(|st| {
        st.faults
            .toctou_inject_on_upload
            .insert("f_toctou".to_owned(), remote_raced_v2.clone());
    });

    let r2 = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, false)
        .await
        .expect("toctou sync");
    assert_eq!(r2.uploaded, 1);
    assert_eq!(
        r2.conflicts_recorded, 1,
        "Stage 2 post-upload revisions.list MUST detect the TOCTOU race!"
    );

    // 3. Verify BOTH versions exist intact on disk, `keepForever=true` was set on rev-2,
    //    and both ConflictRecord + sync_audit_log (`toctou_race_preserved`) were recorded!
    assert_eq!(
        fs::read(sync_root.join("report.txt")).expect("local intact"),
        local_v2
    );
    let conflict_copy = sync_root.join("report (conflict remote-rev-2).txt");
    assert!(conflict_copy.exists(), "raced remote rev-2 copy must exist");
    assert_eq!(
        fs::read(&conflict_copy).expect("read raced"),
        remote_raced_v2
    );

    let rev2_pinned = server.with_state(|st| {
        st.revisions
            .get("f_toctou")
            .and_then(|list| list.iter().find(|r| r.id == "rev-2"))
            .is_some_and(|r| r.keep_forever)
    });
    assert!(
        rev2_pinned,
        "intervening rev-2 must be pinned with keepForever=true"
    );

    let db = ctx.state_db.lock().expect("lock");
    let conflicts = db.list_conflicts(true).expect("list conflicts");
    assert_eq!(conflicts.len(), 1);
    assert_eq!(
        conflicts[0].local_sha256.as_deref(),
        Some(hash_str(&local_v2).as_str())
    );
    assert_eq!(
        conflicts[0].conflict_copy_sha256.as_deref(),
        Some(hash_str(&remote_raced_v2).as_str())
    );
    let audit = db.list_sync_audit(20).expect("audit");
    assert!(
        audit
            .iter()
            .any(|a| a.event_kind == "toctou_race_preserved")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts05_preflight_conflict_and_remote_delete_of_locally_modified_preserve_both() {
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        st.seed_file(
            "f_div",
            "doc.txt",
            "root",
            "text/plain",
            b"v1".to_vec(),
            None,
        );
        st.seed_file(
            "f_rdel",
            "notes.txt",
            "root",
            "text/plain",
            b"n1".to_vec(),
            None,
        );
    });

    let tmp = TempDir::new().expect("tempdir");
    let sync_root = tmp.path().join("mirror");
    fs::create_dir(&sync_root).expect("mkdir");

    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_transfer_ctx(&server, &tmp, "preflight.sqlite3", &engine);
    let root_rec = SyncRootRecord {
        root_id: "root-pf".to_owned(),
        drive_id: "my_drive".to_owned(),
        remote_folder_id: "root".to_owned(),
        local_path: sync_root.to_string_lossy().into_owned(),
        mode: SyncMode::Mirror,
        paused: false,
        exclude_rules: Vec::new(),
        selected_subtrees: Vec::new(),
    };
    ctx.state_db
        .lock()
        .expect("lock")
        .upsert_sync_root(&root_rec)
        .expect("upsert");

    let reconciler = SyncReconciler::new(MassDeletionPolicy::default(), 256 * 1024);
    let _ = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, false)
        .await
        .expect("init");

    // Diverge doc.txt on both sides; trash notes.txt remotely while editing locally
    fs::write(sync_root.join("doc.txt"), b"local-diverged").expect("edit doc");
    fs::write(sync_root.join("notes.txt"), b"local-unsynced-notes").expect("edit notes");
    server.with_state(|st| {
        let _ = st.update_file_content_remote("f_div", b"remote-diverged".to_vec());
        let _ = st.trash_file_remote("f_rdel", true);
    });

    let r2 = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, false)
        .await
        .expect("reconcile conflicts");
    assert_eq!(r2.conflicts_recorded, 2);

    // doc.txt has remote version, while local-edit conflict copy holds local-diverged!
    assert_eq!(
        fs::read(sync_root.join("doc.txt")).expect("doc"),
        b"remote-diverged"
    );
    assert_eq!(
        fs::read(sync_root.join("doc (conflict local-edit).txt")).expect("copy"),
        b"local-diverged"
    );
    // notes.txt was NEVER discarded despite remote trash — preserved locally and re-uploaded!
    assert_eq!(
        fs::read(sync_root.join("notes.txt")).expect("notes"),
        b"local-unsynced-notes"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts04_duplicate_siblings_disambiguated_and_local_rename_avoids_reupload() {
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        st.seed_file(
            "dup_aaaa1111",
            "notes.txt",
            "root",
            "text/plain",
            b"first".to_vec(),
            None,
        );
        st.seed_file(
            "dup_bbbb2222",
            "notes.txt",
            "root",
            "text/plain",
            b"second".to_vec(),
            None,
        );
        st.seed_file(
            "ren_file",
            "original.txt",
            "root",
            "text/plain",
            b"move-me-no-reupload".to_vec(),
            None,
        );
    });

    let tmp = TempDir::new().expect("tempdir");
    let sync_root = tmp.path().join("mirror");
    fs::create_dir(&sync_root).expect("mkdir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_transfer_ctx(&server, &tmp, "dup.sqlite3", &engine);
    let root_rec = SyncRootRecord {
        root_id: "root-dup".to_owned(),
        drive_id: "my_drive".to_owned(),
        remote_folder_id: "root".to_owned(),
        local_path: sync_root.to_string_lossy().into_owned(),
        mode: SyncMode::Mirror,
        paused: false,
        exclude_rules: Vec::new(),
        selected_subtrees: Vec::new(),
    };
    ctx.state_db
        .lock()
        .expect("lock")
        .upsert_sync_root(&root_rec)
        .expect("upsert");

    let reconciler = SyncReconciler::new(MassDeletionPolicy::default(), 256 * 1024);
    let r1 = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, false)
        .await
        .expect("initial");
    assert_eq!(r1.downloaded, 3);
    assert_eq!(
        fs::read(sync_root.join("notes (id-dup_aaaa).txt")).expect("dup1"),
        b"first"
    );
    assert_eq!(
        fs::read(sync_root.join("notes (id-dup_bbbb).txt")).expect("dup2"),
        b"second"
    );

    // Rename `original.txt` -> `renamed.txt` locally (preserving inode); must NOT re-upload!
    fs::rename(
        sync_root.join("original.txt"),
        sync_root.join("renamed.txt"),
    )
    .expect("rename");
    let uploads_before = server.with_state(|st| {
        st.requests
            .iter()
            .filter(|r| r.target.starts_with("/upload/"))
            .count()
    });
    let r2 = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, false)
        .await
        .expect("rename sync");
    let uploads_after = server.with_state(|st| {
        st.requests
            .iter()
            .filter(|r| r.target.starts_with("/upload/"))
            .count()
    });
    assert_eq!(r2.moved_or_renamed, 1);
    assert_eq!(r2.uploaded, 0);
    assert_eq!(
        uploads_before, uploads_after,
        "rename must use metadata PATCH, zero re-upload"
    );
    assert_eq!(
        server.with_state(|st| st.files.get("ren_file").map(|f| f.name.clone())),
        Some("renamed.txt".to_owned())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sync02_selective_subtree_deselection_never_deletes_cloud() {
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        st.seed_folder("fld_work", "work", "root", None);
        st.seed_folder("fld_personal", "personal", "root", None);
        st.seed_file(
            "f_work",
            "spec.txt",
            "fld_work",
            "text/plain",
            b"work-spec".to_vec(),
            None,
        );
        st.seed_file(
            "f_pers",
            "diary.txt",
            "fld_personal",
            "text/plain",
            b"private-diary".to_vec(),
            None,
        );
    });

    let tmp = TempDir::new().expect("tempdir");
    let sync_root = tmp.path().join("selective");
    fs::create_dir(&sync_root).expect("mkdir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_transfer_ctx(&server, &tmp, "sel.sqlite3", &engine);

    let mut root_rec = SyncRootRecord {
        root_id: "root-sel".to_owned(),
        drive_id: "my_drive".to_owned(),
        remote_folder_id: "root".to_owned(),
        local_path: sync_root.to_string_lossy().into_owned(),
        mode: SyncMode::Selective,
        paused: false,
        exclude_rules: Vec::new(),
        selected_subtrees: vec!["work".to_owned(), "personal".to_owned()],
    };
    ctx.state_db
        .lock()
        .expect("lock")
        .upsert_sync_root(&root_rec)
        .expect("upsert");

    let reconciler = SyncReconciler::new(MassDeletionPolicy::default(), 256 * 1024);
    let r1 = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, false)
        .await
        .expect("initial selective");
    assert_eq!(r1.downloaded, 2);
    assert!(sync_root.join("personal/diary.txt").exists());

    // Deselect `personal`: must remove local copy ONLY and NEVER trash/delete in cloud!
    root_rec.selected_subtrees = vec!["work".to_owned()];
    ctx.state_db
        .lock()
        .expect("lock")
        .upsert_sync_root(&root_rec)
        .expect("update subtrees");

    let r2 = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, false)
        .await
        .expect("deselect sync");
    assert_eq!(r2.deselected_local_only, 1);
    assert_eq!(r2.trashed_remote, 0);
    assert!(!sync_root.join("personal/diary.txt").exists());
    assert!(sync_root.join("work/spec.txt").exists());
    assert!(server.with_state(|st| st.files.get("f_pers").is_some_and(|f| !f.trashed)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts12_mass_deletion_circuit_breaker_halts_over_50_files_until_explicit_confirmation() {
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        for i in 0..60 {
            st.seed_file(
                format!("md_{i:02}"),
                format!("item_{i:02}.txt"),
                "root",
                "text/plain",
                format!("payload-{i}").into_bytes(),
                None,
            );
        }
    });

    let tmp = TempDir::new().expect("tempdir");
    let sync_root = tmp.path().join("mass-del");
    fs::create_dir(&sync_root).expect("mkdir");
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx = build_transfer_ctx(&server, &tmp, "massdel.sqlite3", &engine);

    let root_rec = SyncRootRecord {
        root_id: "root-md".to_owned(),
        drive_id: "my_drive".to_owned(),
        remote_folder_id: "root".to_owned(),
        local_path: sync_root.to_string_lossy().into_owned(),
        mode: SyncMode::Mirror,
        paused: false,
        exclude_rules: Vec::new(),
        selected_subtrees: Vec::new(),
    };
    ctx.state_db
        .lock()
        .expect("lock")
        .upsert_sync_root(&root_rec)
        .expect("upsert");

    let reconciler = SyncReconciler::new(MassDeletionPolicy::default(), 256 * 1024);
    let r1 = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, false)
        .await
        .expect("initial 60 files");
    assert_eq!(r1.downloaded, 60);

    // Delete 55 local files (>50 AND >20%) in one burst!
    for i in 0..55 {
        fs::remove_file(sync_root.join(format!("item_{i:02}.txt"))).expect("rm local");
    }

    // Circuit breaker MUST halt remote deletions and persist pending gate + audit entry
    let r2 = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, false)
        .await
        .expect("blocked pass");
    assert_eq!(
        r2.trashed_remote, 0,
        "circuit breaker must block ALL 55 remote deletions"
    );
    assert_eq!(r2.mass_delete_gates_created.len(), 1);

    let gates = ctx
        .state_db
        .lock()
        .expect("lock")
        .list_pending_mass_deletion_gates()
        .expect("gates");
    assert_eq!(gates.len(), 1);
    assert_eq!(gates[0].direction, MassDeleteDirection::LocalToRemote);
    assert_eq!(gates[0].delete_count, 55);
    assert_eq!(gates[0].total_tracked, 60);

    // Verify ZERO files were trashed remotely before confirmation
    let trashed_before = server.with_state(|st| st.files.values().filter(|f| f.trashed).count());
    assert_eq!(trashed_before, 0);

    // Explicit user confirmation allows propagation strictly to Trash (`trashed=true`, NEVER permanent delete)
    let r3 = reconciler
        .reconcile_root(&engine, &ctx, &root_rec, true)
        .await
        .expect("confirmed pass");
    assert_eq!(r3.trashed_remote, 55);
    let trashed_after = server.with_state(|st| st.files.values().filter(|f| f.trashed).count());
    assert_eq!(trashed_after, 55);
    // All 60 files still exist in FakeDrive (55 in Trash, 5 active — ZERO permanent deletes!)
    assert_eq!(server.with_state(|st| st.files.len() - 1), 60);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts14_and_ts07_concurrent_sync_roots_and_restart_idempotence() {
    let server = FakeDriveServer::start().await;
    server.with_state(|st| {
        st.seed_folder("root_a", "RootA", "root", None);
        st.seed_folder("root_b", "RootB", "root", None);
        st.seed_file(
            "fa_1",
            "a.txt",
            "root_a",
            "text/plain",
            b"alpha".to_vec(),
            None,
        );
        st.seed_file(
            "fb_1",
            "b.txt",
            "root_b",
            "text/plain",
            b"beta".to_vec(),
            None,
        );
    });

    let tmp = TempDir::new().expect("tempdir");
    let dir_a = tmp.path().join("sync-a");
    let dir_b = tmp.path().join("sync-b");
    fs::create_dir(&dir_a).expect("mkdir a");
    fs::create_dir(&dir_b).expect("mkdir b");

    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
    let ctx_a = build_transfer_ctx(&server, &tmp, "a.sqlite3", &engine);
    let ctx_b = build_transfer_ctx(&server, &tmp, "b.sqlite3", &engine);

    let root_a = SyncRootRecord {
        root_id: "r-a".to_owned(),
        drive_id: "my_drive".to_owned(),
        remote_folder_id: "root_a".to_owned(),
        local_path: dir_a.to_string_lossy().into_owned(),
        mode: SyncMode::Mirror,
        paused: false,
        exclude_rules: Vec::new(),
        selected_subtrees: Vec::new(),
    };
    let root_b = SyncRootRecord {
        root_id: "r-b".to_owned(),
        drive_id: "my_drive".to_owned(),
        remote_folder_id: "root_b".to_owned(),
        local_path: dir_b.to_string_lossy().into_owned(),
        mode: SyncMode::Mirror,
        paused: false,
        exclude_rules: Vec::new(),
        selected_subtrees: Vec::new(),
    };
    ctx_a
        .state_db
        .lock()
        .expect("a")
        .upsert_sync_root(&root_a)
        .expect("a");
    ctx_b
        .state_db
        .lock()
        .expect("b")
        .upsert_sync_root(&root_b)
        .expect("b");

    let rec_a = SyncReconciler::new(MassDeletionPolicy::default(), 256 * 1024);
    let rec_b = SyncReconciler::new(MassDeletionPolicy::default(), 256 * 1024);

    // Run both sync roots concurrently (`TS-14`)
    let (out_a, out_b) = tokio::join!(
        rec_a.reconcile_root(&engine, &ctx_a, &root_a, false),
        rec_b.reconcile_root(&engine, &ctx_b, &root_b, false),
    );
    assert_eq!(out_a.expect("a ok").downloaded, 1);
    assert_eq!(out_b.expect("b ok").downloaded, 1);
    assert_eq!(fs::read(dir_a.join("a.txt")).expect("read a"), b"alpha");
    assert_eq!(fs::read(dir_b.join("b.txt")).expect("read b"), b"beta");

    // Re-open DB from disk (simulating daemon restart) and assert 0-op idempotence (`TS-07`)
    let ctx_a_restarted = build_transfer_ctx(&server, &tmp, "a.sqlite3", &engine);
    let pass2 = rec_a
        .reconcile_root(&engine, &ctx_a_restarted, &root_a, false)
        .await
        .expect("idempotent restart pass");
    assert_eq!(pass2.uploaded, 0);
    assert_eq!(pass2.downloaded, 0);
    assert_eq!(pass2.conflicts_recorded, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mirror_downloads_overlap_within_account_limit_and_converge() {
    // A shared CI host can be under pressure even when the test process is idle.
    for (concurrency, busy, expected_peak) in [(1, false, 1), (3, false, 3), (3, true, 1)] {
        let server = FakeDriveServer::start().await;
        server.with_state(|st| {
            st.faults.download_delay_ms = Some(100);
            for i in 0..6 {
                st.seed_file(
                    format!("id{i}"),
                    format!("file{i}"),
                    "root",
                    "text/plain",
                    vec![i; 1024],
                    None,
                );
            }
        });
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("mirror");
        fs::create_dir(&dir).unwrap();
        let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
        let engine = TransferEngine::new(
            TransferEngineConfig {
                per_account_concurrency: concurrency,
                ..Default::default()
            },
            net,
        )
        .with_test_pressure(busy);
        let ctx = build_transfer_ctx(&server, &tmp, "sync.sqlite3", &engine);
        let root = SyncRootRecord {
            root_id: "parallel".into(),
            drive_id: "my_drive".into(),
            remote_folder_id: "root".into(),
            local_path: dir.to_string_lossy().into_owned(),
            mode: SyncMode::Mirror,
            paused: false,
            exclude_rules: Vec::new(),
            selected_subtrees: Vec::new(),
        };
        ctx.state_db
            .lock()
            .unwrap()
            .upsert_sync_root(&root)
            .unwrap();
        let reconciler = SyncReconciler::default();
        let start = std::time::Instant::now();
        let mut progress = engine.subscribe_progress();
        let report = reconciler
            .reconcile_root(&engine, &ctx, &root, false)
            .await
            .unwrap();
        eprintln!(
            "mirror concurrency={concurrency} busy={busy} elapsed={:?}",
            start.elapsed()
        );
        assert_eq!(report.downloaded, 6);
        let mut active = BTreeSet::new();
        let mut peak = 0;
        while let Ok(event) = progress.try_recv() {
            if event.state == clonedrive_storage::TransferJobState::Active {
                active.insert(event.job_id.to_string());
            } else {
                active.remove(&event.job_id.to_string());
            }
            peak = peak.max(active.len());
        }
        assert_eq!(peak, expected_peak);
        assert!(active.is_empty());
        for i in 0..6 {
            assert_eq!(
                fs::read(dir.join(format!("file{i}"))).unwrap(),
                vec![i; 1024]
            );
        }
        assert_eq!(
            reconciler
                .reconcile_root(&engine, &ctx, &root, false)
                .await
                .unwrap()
                .downloaded,
            0
        );
        assert_eq!(server.with_state(|st| st.media_range_requests.len()), 6);
    }
}

async fn mirror_fixture() -> (
    FakeDriveServer,
    TempDir,
    TransferEngine,
    Arc<AccountTransferContext>,
    SyncRootRecord,
) {
    let server = FakeDriveServer::start().await;
    server.with_state(|s| {
        s.seed_file(
            "binary",
            "binary",
            "root",
            "text/plain",
            b"original".to_vec(),
            None,
        )
    });
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("mirror");
    fs::create_dir(&dir).unwrap();
    let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
    let engine = TransferEngine::new(TransferEngineConfig::default(), net);
    let ctx = build_transfer_ctx(&server, &tmp, "mirror.sqlite3", &engine);
    let root = SyncRootRecord {
        root_id: "mirror".into(),
        drive_id: "my_drive".into(),
        remote_folder_id: "root".into(),
        local_path: dir.to_string_lossy().into_owned(),
        mode: SyncMode::Mirror,
        paused: false,
        exclude_rules: Vec::new(),
        selected_subtrees: Vec::new(),
    };
    ctx.state_db
        .lock()
        .unwrap()
        .upsert_sync_root(&root)
        .unwrap();
    (server, tmp, engine, ctx, root)
}

#[tokio::test]
async fn mirror_md5_only_cache_converges_and_rechecks_new_revisions() {
    let (server, _tmp, engine, ctx, root) = mirror_fixture().await;
    let sync = SyncReconciler::default();
    assert_eq!(
        sync.reconcile_root(&engine, &ctx, &root, false)
            .await
            .unwrap()
            .downloaded,
        1
    );
    let mut node = ctx
        .state_db
        .lock()
        .unwrap()
        .get_remote_node(&clonedrive_core::FileId::new("binary").unwrap())
        .unwrap()
        .unwrap();
    node.sha256_checksum = None;
    ctx.state_db
        .lock()
        .unwrap()
        .upsert_remote_node(&node)
        .unwrap();
    for _ in 0..3 {
        assert_eq!(
            sync.reconcile_root(&engine, &ctx, &root, false)
                .await
                .unwrap()
                .downloaded,
            0
        );
    }
    assert_eq!(server.with_state(|s| s.media_range_requests.len()), 1);
    node.head_revision_id = Some("rev-2".into());
    ctx.state_db
        .lock()
        .unwrap()
        .upsert_remote_node(&node)
        .unwrap();
    assert_eq!(
        sync.reconcile_root(&engine, &ctx, &root, false)
            .await
            .unwrap()
            .downloaded,
        1
    );
    assert_eq!(
        sync.reconcile_root(&engine, &ctx, &root, false)
            .await
            .unwrap()
            .downloaded,
        0
    );
    node.md5_checksum = Some("0".repeat(32));
    ctx.state_db
        .lock()
        .unwrap()
        .upsert_remote_node(&node)
        .unwrap();
    assert!(
        sync.reconcile_root(&engine, &ctx, &root, false)
            .await
            .is_err()
    );
    assert_eq!(
        fs::read(PathBuf::from(&root.local_path).join("binary")).unwrap(),
        b"original"
    );
}

#[tokio::test]
async fn mirror_defers_to_recovered_writer_without_a_second_job() {
    use clonedrive_storage::{TransferJobState, TransferPriority};
    let (server, _tmp, engine, ctx, root) = mirror_fixture().await;
    let sync = SyncReconciler::default();
    let dest = PathBuf::from(&root.local_path).join("binary");
    let mut job = clonedrive_transfer_engine::new_download_job(
        "binary",
        dest.to_string_lossy(),
        8,
        Some(hash_str(b"original")),
        None,
        None,
        None,
        false,
        false,
        TransferPriority::MirrorSync,
    );
    job.state = TransferJobState::Active;
    {
        let mut db = ctx.state_db.lock().unwrap();
        db.insert_transfer_job(&job).unwrap();
        assert_eq!(db.recover_interrupted_transfer_jobs().unwrap(), 1);
    }
    for state in [
        TransferJobState::Queued,
        TransferJobState::Paused,
        TransferJobState::Active,
    ] {
        ctx.state_db
            .lock()
            .unwrap()
            .mark_transfer_state(job.job_id, state, None, 0, None)
            .unwrap();
        assert_eq!(
            sync.reconcile_root(&engine, &ctx, &root, false)
                .await
                .unwrap()
                .downloaded,
            0
        );
        assert_eq!(
            ctx.state_db
                .lock()
                .unwrap()
                .list_transfer_jobs(None)
                .unwrap()
                .len(),
            1
        );
        assert!(!dest.exists());
    }
    engine.execute_job(&ctx, job).await.unwrap();
    assert_eq!(
        sync.reconcile_root(&engine, &ctx, &root, false)
            .await
            .unwrap()
            .downloaded,
        0
    );
    assert_eq!(server.with_state(|s| s.media_range_requests.len()), 1);
    assert_eq!(fs::read(dest).unwrap(), b"original");
}
