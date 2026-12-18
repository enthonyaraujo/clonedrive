#![forbid(unsafe_code)]

use clonedrive_core::{DriveId, FileId};
use clonedrive_drive_api::{DriveClient, DriveEndpoints, StaticTokenProvider};
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_storage::AccountStateDb;
use clonedrive_sync_engine::{
    AdaptivePollScheduler, DriveChangesPoller, PollSchedulerConfig, PollTrigger, RemoteDeltaKind,
    WEBHOOK_LIMITATION_NOTE,
};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

fn make_poller(server: &FakeDriveServer, page_size: u32) -> DriveChangesPoller {
    let endpoints =
        DriveEndpoints::for_local_mock(&server.base_url()).expect("valid mock endpoints");
    let client = DriveClient::new(
        endpoints,
        Arc::new(StaticTokenProvider::new("fake-t52-token")),
    )
    .expect("drive client");
    DriveChangesPoller::new(client, page_size)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines)]
async fn t52_isolated_cursors_my_drive_and_two_shared_drives_with_pagination_trash_remove_and_moves()
 {
    let server = FakeDriveServer::start().await;
    let tmp = TempDir::new().expect("tempdir");
    let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite3")).expect("open db");

    // Seed My Drive + 2 Shared Drives
    server.with_state(|st| {
        st.seed_shared_drive("0A_DriveAlpha", "Alpha Team");
        st.seed_shared_drive("0A_DriveBeta", "Beta Team");

        st.seed_folder("my_sub", "Archive", "root", None);
        st.seed_file(
            "my_f1",
            "Budget.xlsx",
            "root",
            "application/octet-stream",
            b"v1-budget".to_vec(),
            None,
        );
        st.seed_file(
            "alpha_f1",
            "Specs.md",
            "0A_DriveAlpha",
            "text/markdown",
            b"alpha-v1".to_vec(),
            Some("0A_DriveAlpha".to_owned()),
        );
        st.seed_file(
            "beta_f1",
            "Metrics.csv",
            "0A_DriveBeta",
            "text/csv",
            b"beta-v1".to_vec(),
            Some("0A_DriveBeta".to_owned()),
        );
    });

    let my_drive = DriveId::my_drive();
    let drive_alpha = DriveId::new("0A_DriveAlpha").expect("alpha id");
    let drive_beta = DriveId::new("0A_DriveBeta").expect("beta id");
    let drives = vec![my_drive.clone(), drive_alpha.clone(), drive_beta.clone()];

    // Small page_size = 2 to force multi-page incremental pagination!
    let poller = make_poller(&server, 2);

    // 1. Cold boot: bootstraps all 3 drives with independent cursors and initial snapshots
    let init_outcomes = poller
        .poll_all_drives(&drives, &mut db)
        .await
        .expect("initial bootstrap");
    assert_eq!(init_outcomes.len(), 3);
    assert!(
        init_outcomes
            .iter()
            .all(|o| o.full_reconcile_stats.is_some())
    );

    let cursors = db.list_change_cursors().expect("cursors");
    assert_eq!(cursors.len(), 3);

    // 2. Apply distinct remote mutations across all 3 drives:
    //    - My Drive: pure rename+move (zero content change), new file, trash file, permanent remove
    //    - Alpha: content update + 2 new files (forcing 2 pages at page_size=2)
    //    - Beta: untouched (cursor must stay quiet with 0 deltas)
    server.with_state(|st| {
        assert!(st.rename_or_move_file_remote("my_f1", Some("Budget-2026.xlsx"), Some("my_sub")));
        st.seed_file(
            "my_f2",
            "ToTrash.txt",
            "root",
            "text/plain",
            b"trash-me".to_vec(),
            None,
        );
        assert!(st.trash_file_remote("my_f2", true));
        st.seed_file(
            "my_f3",
            "Revoked.txt",
            "root",
            "text/plain",
            b"revoked".to_vec(),
            None,
        );
        assert!(st.revoke_or_remove_file("my_f3"));

        assert!(
            st.update_file_content_remote("alpha_f1", b"alpha-v2".to_vec())
                .is_some()
        );
        st.seed_file(
            "alpha_f2",
            "Alpha2.txt",
            "0A_DriveAlpha",
            "text/plain",
            b"a2".to_vec(),
            Some("0A_DriveAlpha".to_owned()),
        );
        st.seed_file(
            "alpha_f3",
            "Alpha3.txt",
            "0A_DriveAlpha",
            "text/plain",
            b"a3".to_vec(),
            Some("0A_DriveAlpha".to_owned()),
        );
    });

    let poll2 = poller
        .poll_all_drives(&drives, &mut db)
        .await
        .expect("incremental poll");

    // My Drive: multi-page, detected pure MovedOrRenamed, Trashed, and Removed cleanly
    let my_out = &poll2[0];
    assert!(my_out.pages_fetched >= 2, "expected paginated changes.list");
    assert!(my_out.deltas.iter().any(|d| {
        d.file_id.as_str() == "my_f1"
            && matches!(
                d.kind,
                RemoteDeltaKind::MovedOrRenamed {
                    ref new_name,
                    ref new_parent_id,
                    ..
                } if new_name == "Budget-2026.xlsx" && new_parent_id.as_deref() == Some("my_sub")
            )
    }));
    assert!(
        my_out
            .deltas
            .iter()
            .any(|d| d.file_id.as_str() == "my_f2" && d.kind == RemoteDeltaKind::Trashed)
    );
    assert!(
        my_out
            .deltas
            .iter()
            .any(|d| d.file_id.as_str() == "my_f3" && d.kind == RemoteDeltaKind::Removed)
    );

    // Verify SQLite distinguishes `trashed=true` (kept with trashed=1) vs `removed=true` (deleted)!
    let trashed_node = db
        .get_remote_node(&FileId::new("my_f2").expect("id"))
        .expect("get")
        .expect("trashed file metadata preserved");
    assert!(trashed_node.trashed);
    let removed_node = db
        .get_remote_node(&FileId::new("my_f3").expect("id"))
        .expect("get");
    assert!(
        removed_node.is_none(),
        "removed=true must delete node from remote_nodes"
    );

    // Alpha Shared Drive: paginated (>= 2 pages), isolated from My Drive & Beta
    let alpha_out = &poll2[1];
    assert!(alpha_out.pages_fetched >= 2);
    assert_eq!(alpha_out.deltas.len(), 3);

    // Beta Shared Drive: untouched, 0 deltas, untouched node still intact
    let beta_out = &poll2[2];
    assert_eq!(beta_out.deltas.len(), 0);
    assert!(
        db.get_remote_node(&FileId::new("beta_f1").expect("id"))
            .expect("get")
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn t52_expired_page_token_triggers_full_reconcile_and_heals_drift() {
    let server = FakeDriveServer::start().await;
    let tmp = TempDir::new().expect("tempdir");
    let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite3")).expect("open db");

    server.with_state(|st| {
        st.seed_shared_drive("0A_OtherDrive", "Other");
        st.seed_file(
            "my_keep",
            "Keep.txt",
            "root",
            "text/plain",
            b"keep".to_vec(),
            None,
        );
        st.seed_file(
            "my_orphan",
            "Orphan.txt",
            "root",
            "text/plain",
            b"orphan".to_vec(),
            None,
        );
        st.seed_file(
            "other_keep",
            "OtherKeep.txt",
            "0A_OtherDrive",
            "text/plain",
            b"other".to_vec(),
            Some("0A_OtherDrive".to_owned()),
        );
    });

    let my_drive = DriveId::my_drive();
    let other_drive = DriveId::new("0A_OtherDrive").expect("id");
    let poller = make_poller(&server, 50);

    let _ = poller
        .poll_drive(&my_drive, &mut db)
        .await
        .expect("init my");
    let _ = poller
        .poll_drive(&other_drive, &mut db)
        .await
        .expect("init other");

    let current_my_token = db
        .get_change_cursor("my_drive")
        .expect("cursor")
        .expect("exists")
        .start_page_token;

    // Expire My Drive's cursor and mutate server state silently (simulating missed drift)
    server.with_state(|st| {
        st.faults.expired_page_tokens.insert(current_my_token);
        st.files.remove("my_orphan");
        st.seed_file(
            "my_new_after_drift",
            "Recovered.txt",
            "root",
            "text/plain",
            b"recovered".to_vec(),
            None,
        );
    });

    let recovered = poller
        .poll_drive(&my_drive, &mut db)
        .await
        .expect("expired token recovers automatically");
    assert!(recovered.recovered_from_expired_token);
    let stats = recovered
        .full_reconcile_stats
        .expect("full reconcile stats present");
    assert_eq!(stats.removed_orphans, 1);

    // My Drive drift is healed...
    assert!(
        db.get_remote_node(&FileId::new("my_orphan").expect("id"))
            .expect("get")
            .is_none()
    );
    assert!(
        db.get_remote_node(&FileId::new("my_new_after_drift").expect("id"))
            .expect("get")
            .is_some()
    );
    // ...while the Shared Drive snapshot remains completely untouched!
    assert!(
        db.get_remote_node(&FileId::new("other_keep").expect("id"))
            .expect("get")
            .is_some()
    );
}

#[test]
fn t52_adaptive_poll_scheduler_transitions_active_idle_triggers_and_periodic_audit() {
    let mut sched = AdaptivePollScheduler::new(PollSchedulerConfig {
        active_interval: Duration::from_secs(30),
        idle_interval: Duration::from_secs(180),
        full_reconcile_interval: Duration::from_secs(3600),
        idle_after_empty_polls: 2,
    });

    assert_eq!(sched.next_poll_delay(), Duration::from_secs(30));
    sched.record_poll_outcome(0);
    assert_eq!(sched.next_poll_delay(), Duration::from_secs(30));
    sched.record_poll_outcome(0);
    assert_eq!(sched.next_poll_delay(), Duration::from_secs(180));

    // Immediate wake trigger resets delay to 0 and returns to active cadence
    sched.notify_trigger(PollTrigger::NetworkReconnected);
    assert_eq!(sched.next_poll_delay(), Duration::ZERO);
    sched.record_poll_outcome(1);
    assert_eq!(sched.next_poll_delay(), Duration::from_secs(30));

    // Periodic reconciliation audit check (`SYNC-12`)
    assert!(sched.needs_full_reconcile(None, 10_000));
    assert!(!sched.needs_full_reconcile(Some(9_500), 10_000));
    assert!(sched.needs_full_reconcile(Some(6_000), 10_000));

    // Explicit SYNC-04 documentation string
    assert!(WEBHOOK_LIMITATION_NOTE.contains("SYNC-04"));
}
