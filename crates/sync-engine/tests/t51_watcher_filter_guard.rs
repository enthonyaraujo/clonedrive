#![forbid(unsafe_code)]

use clonedrive_core::FileId;
use clonedrive_sync_engine::{
    ExcludeFilter, INOTIFY_WATCH_LIMIT_HINT, LocalChangeKind, LocalSyncWatcher, RescanReason,
    SyncError, SyncPathGuard, WatchSignal, classify_debounce_result, map_notify_error,
};
use notify::event::{Event, EventKind, Flag};
use notify::{Error as NotifyError, ErrorKind};
use notify_debouncer_full::DebouncedEvent;
use proptest::prelude::*;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;

#[test]
fn ts03_deep_directory_tree_50_levels_iterative_scan() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("sync-root");
    fs::create_dir(&root).expect("create root");

    let mut cur = root.clone();
    for lvl in 1..=50 {
        cur = cur.join(format!("lvl-{lvl:02}"));
        fs::create_dir(&cur).expect("create nested dir");
    }
    let leaf = cur.join("deep-leaf.txt");
    fs::write(&leaf, b"deep-50-payload").expect("write deep leaf");

    let guard = SyncPathGuard::new(&root).expect("guard");
    let filter = ExcludeFilter::default();
    let report = guard.scan_tree_iterative(&filter).expect("iterative scan");

    assert_eq!(report.max_depth, 51, "50 directories + 1 leaf file");
    assert_eq!(report.entries.len(), 51);
    assert_eq!(report.skipped_symlinks.len(), 0);
    assert!(
        report
            .entries
            .iter()
            .any(|e| !e.is_dir && e.relative_path.ends_with("lvl-50/deep-leaf.txt"))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ts03_deep_directory_tree_30_levels_live_inotify_watch() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("watch-deep");
    fs::create_dir(&root).expect("create root");

    let mut cur = root.clone();
    for lvl in 1..=30 {
        cur = cur.join(format!("d{lvl:02}"));
        fs::create_dir(&cur).expect("mkdir");
    }

    let (_watcher, mut rx) =
        LocalSyncWatcher::start(&root, ExcludeFilter::default(), Duration::from_millis(120))
            .expect("start deep watcher");

    let deep_file = cur.join("watched-at-30.txt");
    fs::write(&deep_file, b"hello-depth-30").expect("write deep file");

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut saw_deep_file = false;
    while Instant::now() < deadline {
        if let Ok(Some(WatchSignal::Changes(changes))) =
            tokio::time::timeout(Duration::from_millis(400), rx.recv()).await
            && changes
                .iter()
                .any(|c| c.relative_path.ends_with("d30/watched-at-30.txt"))
        {
            saw_deep_file = true;
            break;
        }
    }
    assert!(
        saw_deep_file,
        "inotify recursive watch must detect edits 30 levels deep"
    );
}

#[test]
fn ts04_special_characters_unicode_and_duplicate_disambiguation() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("root");
    fs::create_dir(&root).expect("mkdir");
    let guard = SyncPathGuard::new(&root).expect("guard");

    let fid1 = FileId::new("1BxiMVs0XRA5nFMdKvBdBZjgmUUqptlbs").expect("fid1");
    let fid2 = FileId::new("9ZyiMVs0XRA5nFMdKvBdBZjgmUUqpt999").expect("fid2");

    // Valid Unicode, emoji, spaces, quotes, trailing dot
    for valid in [
        "Relatório 🚀 Final.pdf",
        "cafe\u{0301} (NFD).txt",
        "quote \"hello\" 'world'.md",
        "trailing-dot.",
    ] {
        let checked = SyncPathGuard::validate_remote_name(valid).expect("valid Linux name");
        assert_eq!(checked, valid);
        let resolved = guard.resolve_remote_segments(&[valid]).expect("contained");
        assert!(resolved.starts_with(guard.canonical_root()));
    }

    // Forbidden traversal / control names must be rejected by strict validator and safely
    // sanitized deterministically by `sanitize_remote_name_deterministic`.
    for hostile in [
        "",
        ".",
        "..",
        "../.ssh/authorized_keys",
        "a/b/c",
        "win\\path",
        "null\0byte",
        "ctrl\x07bell",
        &"x".repeat(300),
    ] {
        assert!(SyncPathGuard::validate_remote_name(hostile).is_err());
        let safe = SyncPathGuard::sanitize_remote_name_deterministic(hostile, &fid1);
        assert!(SyncPathGuard::validate_remote_name(&safe).is_ok());
        assert!(safe.len() <= 255);
        let resolved = guard.resolve_remote_segments(&[&safe]).expect("contained");
        assert!(resolved.starts_with(guard.canonical_root()));
    }

    // Duplicate siblings disambiguate deterministically by file_id
    let d1 = SyncPathGuard::disambiguate_sibling("report.pdf", &fid1);
    let d2 = SyncPathGuard::disambiguate_sibling("report.pdf", &fid2);
    assert_eq!(d1, "report (id-1BxiMVs0).pdf");
    assert_eq!(d2, "report (id-9ZyiMVs0).pdf");
    assert_ne!(d1, d2);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn proptest_path_sanitizer_never_escapes_sync_root(
        raw_seg1 in ".*",
        raw_seg2 in ".*",
    ) {
        let tmp = TempDir::new().expect("tempdir");
        let root = tmp.path().join("sync");
        fs::create_dir(&root).expect("mkdir");
        let guard = SyncPathGuard::new(&root).expect("guard");
        let fid = FileId::new("1FuzzTestFileId00001").expect("fid");

        let s1 = SyncPathGuard::sanitize_remote_name_deterministic(&raw_seg1, &fid);
        let s2 = SyncPathGuard::sanitize_remote_name_deterministic(&raw_seg2, &fid);

        prop_assert!(!s1.is_empty() && s1.len() <= 255);
        prop_assert!(!s2.is_empty() && s2.len() <= 255);
        prop_assert!(SyncPathGuard::validate_remote_name(&s1).is_ok());
        prop_assert!(SyncPathGuard::validate_remote_name(&s2).is_ok());

        let resolved = guard
            .resolve_remote_segments(&[s1.as_str(), s2.as_str()])
            .expect("sanitized segments must always resolve inside sync_root");
        prop_assert!(resolved.starts_with(guard.canonical_root()));
        prop_assert!(!resolved.components().any(|c| matches!(c, std::path::Component::ParentDir)));
    }
}

#[test]
fn tt02_symlink_escape_rejected_for_files_and_dirs_with_o_nofollow() {
    let tmp = TempDir::new().expect("tempdir");
    let outside_dir = tmp.path().join("outside-secret-dir");
    let sync_root = tmp.path().join("sync-root");
    fs::create_dir_all(&outside_dir).expect("mkdir outside");
    fs::create_dir_all(&sync_root).expect("mkdir root");

    let outside_secret = outside_dir.join("id_ed25519");
    fs::write(&outside_secret, b"TOP-SECRET-KEY-NEVER-EXFILTRATE").expect("write secret");

    // 1. Direct file symlink pointing outside sync_root
    let file_link = sync_root.join("steal-key.txt");
    symlink(&outside_secret, &file_link).expect("create file symlink");

    // 2. Intermediate directory symlink pointing outside sync_root
    let dir_link = sync_root.join("escape-dir");
    symlink(&outside_dir, &dir_link).expect("create dir symlink");

    // 3. Legitimate real file inside sync_root
    let legit_file = sync_root.join("notes.txt");
    fs::write(&legit_file, b"legit").expect("write legit");

    // 4. Symlinked sync root itself must be rejected
    let root_symlink = tmp.path().join("root-symlink");
    symlink(&sync_root, &root_symlink).expect("symlink root");
    assert!(matches!(
        SyncPathGuard::new(&root_symlink),
        Err(SyncError::SymlinkRejected { .. })
    ));

    let guard = SyncPathGuard::new(&sync_root).expect("guard");

    // Direct symlink file rejected by both resolve and O_NOFOLLOW open
    assert!(matches!(
        guard.resolve_contained_path(Path::new("steal-key.txt")),
        Err(SyncError::SymlinkRejected { .. })
    ));
    assert!(matches!(
        guard.open_file_nofollow(Path::new("steal-key.txt")),
        Err(SyncError::SymlinkRejected { .. })
    ));

    // Traversal through directory symlink rejected
    assert!(matches!(
        guard.resolve_contained_path(Path::new("escape-dir/id_ed25519")),
        Err(SyncError::SymlinkRejected { .. })
    ));
    assert!(matches!(
        guard.open_file_nofollow(Path::new("escape-dir/id_ed25519")),
        Err(SyncError::SymlinkRejected { .. })
    ));

    // Parent traversal rejected
    assert!(matches!(
        guard.resolve_contained_path(Path::new("../outside-secret-dir/id_ed25519")),
        Err(SyncError::PathTraversal { .. })
    ));

    // Legitimate file opens safely with O_NOFOLLOW
    let opened = guard
        .open_file_nofollow(Path::new("notes.txt"))
        .expect("real file opens");
    assert_eq!(opened.metadata().expect("meta").len(), 5);

    // Iterative scan skips BOTH symlinks and records them transparently
    let report = guard
        .scan_tree_iterative(&ExcludeFilter::default())
        .expect("scan");
    assert_eq!(report.entries.len(), 1);
    assert_eq!(report.entries[0].relative_path, PathBuf::from("notes.txt"));
    assert_eq!(report.skipped_symlinks.len(), 2);
}

#[test]
fn sync06_exclude_filter_defaults_gdriveignore_and_negations() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("root");
    fs::create_dir(&root).expect("mkdir");
    fs::write(
        root.join(".clonedriveignore"),
        "# Ignore build artifacts and logs\nnode_modules/\nbuild/**\n*.log\n!keep-me.log\n",
    )
    .expect("write .clonedriveignore");

    let filter = ExcludeFilter::load_for_sync_root(&root, &["*.bak"]).expect("load filter");

    // Built-in editor/temp/VCS defaults
    assert!(filter.is_excluded(Path::new("4913"), false));
    assert!(filter.is_excluded(Path::new(".report.md.swp"), false));
    assert!(filter.is_excluded(Path::new("draft.txt~"), false));
    assert!(filter.is_excluded(Path::new(".~lock.budget.ods#"), false));
    assert!(filter.is_excluded(Path::new(".goutputstream-A1B2C3"), false));
    assert!(filter.is_excluded(Path::new(".file.clonedrive.part"), false));
    assert!(filter.is_excluded(Path::new(".git/HEAD"), false));

    // User extra rule + .clonedriveignore rules
    assert!(filter.is_excluded(Path::new("old.bak"), false));
    assert!(filter.is_excluded(Path::new("node_modules"), true));
    assert!(filter.is_excluded(Path::new("node_modules/pkg/index.js"), false));
    assert!(filter.is_excluded(Path::new("build/out/app.bin"), false));
    assert!(filter.is_excluded(Path::new("debug.log"), false));

    // Negation override & normal files
    assert!(!filter.is_excluded(Path::new("keep-me.log"), false));
    assert!(!filter.is_excluded(Path::new("docs/architecture.md"), false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sync05_inotify_debouncer_coalesces_editor_atomic_save_bursts() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("editor-root");
    fs::create_dir(&root).expect("mkdir");

    let (_watcher, mut rx) =
        LocalSyncWatcher::start(&root, ExcludeFilter::default(), Duration::from_millis(160))
            .expect("start watcher");

    // Simulate Vim + LibreOffice + VS Code atomic save burst in rapid succession:
    // 1. Lock / swap / temp files created and removed
    let lo_lock = root.join(".~lock.proposal.odt#");
    let vim_probe = root.join("4913");
    let vim_swap = root.join(".proposal.odt.swp");
    let atomic_tmp = root.join("proposal.odt.tmp");
    let final_doc = root.join("proposal.odt");

    fs::write(&lo_lock, b"lock").expect("lock");
    fs::write(&vim_probe, b"").expect("4913");
    fs::write(&vim_swap, b"swap").expect("swap");
    fs::write(&atomic_tmp, b"v1").expect("tmp v1");
    fs::write(&atomic_tmp, b"v2-final-document").expect("tmp v2");
    fs::rename(&atomic_tmp, &final_doc).expect("atomic rename");
    let _ = fs::remove_file(&lo_lock);
    let _ = fs::remove_file(&vim_probe);
    let _ = fs::remove_file(&vim_swap);

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut collected = Vec::new();
    while Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(450), rx.recv()).await {
            Ok(Some(WatchSignal::Changes(batch))) => {
                collected.extend(batch);
                if collected
                    .iter()
                    .any(|c| c.relative_path == Path::new("proposal.odt"))
                {
                    break;
                }
            }
            Ok(Some(WatchSignal::RescanRequired(_))) => {}
            Ok(None) | Err(_) => break,
        }
    }

    assert!(
        collected
            .iter()
            .any(|c| c.relative_path == Path::new("proposal.odt")
                && matches!(
                    c.kind,
                    LocalChangeKind::CreatedOrModified | LocalChangeKind::Renamed
                )),
        "expected coalesced event for proposal.odt, got {collected:?}"
    );
    // Editor temp/lock/swap noise MUST NEVER leak into sync changes
    for noisy in [
        ".~lock.proposal.odt#",
        "4913",
        ".proposal.odt.swp",
        "proposal.odt.tmp",
    ] {
        assert!(
            !collected
                .iter()
                .any(|c| c.relative_path == Path::new(noisy)),
            "editor temp artifact '{noisy}' must be filtered out"
        );
    }
}

#[test]
fn sync05_enospc_watch_limit_and_in_q_overflow_trigger_actionable_rescan() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path().join("overflow-root");
    fs::create_dir(&root).expect("mkdir");
    let guard = SyncPathGuard::new(&root).expect("guard");
    let filter = ExcludeFilter::default();

    // 1. MaxFilesWatch / ENOSPC maps to WatchLimitExceeded with actionable sysctl hint
    let max_watch_err = NotifyError::new(ErrorKind::MaxFilesWatch);
    let mapped = map_notify_error(&max_watch_err);
    assert!(matches!(
        mapped,
        SyncError::WatchLimitExceeded { ref hint, .. } if hint.contains("fs.inotify.max_user_watches")
    ));

    let enospc_err = NotifyError::io(std::io::Error::from_raw_os_error(libc::ENOSPC));
    let signals_enospc = classify_debounce_result(Err(vec![enospc_err]), &guard, &filter);
    assert_eq!(
        signals_enospc,
        vec![WatchSignal::RescanRequired(
            RescanReason::WatchLimitExceeded {
                hint: INOTIFY_WATCH_LIMIT_HINT.to_owned()
            }
        )]
    );

    // 2. IN_Q_OVERFLOW (`Flag::Rescan`) schedules safety rescan
    let overflow_event = Event::new(EventKind::Other).set_flag(Flag::Rescan);
    let debounced = DebouncedEvent::new(overflow_event, Instant::now());
    let signals_overflow = classify_debounce_result(Ok(vec![debounced]), &guard, &filter);
    assert_eq!(
        signals_overflow,
        vec![WatchSignal::RescanRequired(RescanReason::QueueOverflow)]
    );
}
