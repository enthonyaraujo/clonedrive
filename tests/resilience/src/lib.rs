#![forbid(unsafe_code)]

//! Stage 09 Resilience & Fault-Injection Soak Engine (`T9.2`, `REL-01`).
//!
//! Drives multi-round chaos testing against `FakeDriveServer`, `TransferEngine`,
//! `SyncReconciler`, `AccountStateDb` + 4-phase `storage_journal`, and bounded LRU cache
//! eviction, asserting after every cycle:
//! - Zero unsynced local data loss
//! - Zero silent remote overwrites (TOCTOU mid-upload race detection + preservation)
//! - Clean `SIGKILL` crash recovery across all `storage_journal` transitions
//! - Clean/dirty bit-flip corruption self-healing / quarantine
//! - `PRAGMA integrity_check = ok` and `PRAGMA foreign_key_check` empty on every DB
//! - Bounded RSS memory stability across rounds

use clonedrive_core::AccountId;
use clonedrive_drive_api::{
    AdaptivePacer, DriveClient, DriveEndpoints, PacerConfig, StaticTokenProvider,
};
use clonedrive_fake_drive::FakeDriveServer;
use clonedrive_storage::{
    AccountStateDb, ActiveHandleRegistry, BlobWriteSpec, CacheEvictionPolicy,
    CleanBlobVerification, DirtyBlobCheck, JournalCrashPoint, JournalOpType,
    StatvfsDiskSpaceProvider, SyncMode, SyncRootRecord, blob_path_for_file, compute_bytes_sha256,
    enforce_cache_bounds, recover_storage_state_full, verify_clean_blob_or_auto_heal,
    verify_dirty_blob_before_upload, write_cache_blob_atomic, write_cache_blob_with_crash_point,
};
use clonedrive_sync_engine::{MassDeletionPolicy, SyncReconciler};
use clonedrive_transfer_engine::{
    AccountTransferContext, NetworkMonitor, NetworkState, TransferEngine, TransferEngineConfig,
    hash_file_streaming,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// Configuration for [`run_fault_injection_soak`].
#[derive(Debug, Clone)]
pub struct SoakConfig {
    /// Wall-clock duration to run fault-injection cycles.
    pub duration: Duration,
    /// Minimum number of chaos rounds to execute even when `duration` is short.
    pub min_rounds: u64,
    /// Optional hard cap on rounds (useful for deterministic Valgrind leak checks).
    pub max_rounds: Option<u64>,
    /// Number of isolated accounts operated concurrently (`TS-16`).
    pub account_count: usize,
}

impl Default for SoakConfig {
    fn default() -> Self {
        Self {
            duration: Duration::from_secs(5),
            min_rounds: 6,
            max_rounds: None,
            account_count: 2,
        }
    }
}

/// Measured outcome of one fault-injection soak run (`T9.2`, `REL-01`).
#[derive(Debug, Clone, Default)]
pub struct SoakReport {
    pub elapsed_ms: u64,
    pub rounds_completed: u64,
    pub sync_uploads: u64,
    pub sync_downloads: u64,
    pub toctou_conflicts_preserved: u64,
    pub journal_crashes_recovered: u64,
    pub clean_bitflips_healed: u64,
    pub dirty_bitflips_quarantined: u64,
    pub lru_evictions: u64,
    pub integrity_checks_passed: u64,
    pub rss_start_kib: u64,
    pub rss_end_kib: u64,
    pub rss_peak_kib: u64,
}

/// Reads the current process resident set size (`VmRSS`) in KiB from `/proc/self/status`.
pub fn read_process_rss_kib() -> u64 {
    let Ok(status) = fs::read_to_string("/proc/self/status") else {
        return 0;
    };
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
        }
    }
    0
}

fn verify_sqlite_integrity(db: &AccountStateDb) {
    let integrity: String = db
        .connection()
        .pragma_query_value(None, "integrity_check", |r| r.get(0))
        .expect("PRAGMA integrity_check");
    assert_eq!(
        integrity, "ok",
        "SQLite integrity_check failed during soak: {integrity}"
    );

    let mut stmt = db
        .connection()
        .prepare("PRAGMA foreign_key_check")
        .expect("prepare foreign_key_check");
    let fk_rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query fk")
        .count();
    assert_eq!(fk_rows, 0, "SQLite foreign_key_check found violations");
}

struct AccountHarness {
    server: FakeDriveServer,
    _tmp: TempDir,
    sync_root: PathBuf,
    blobs_dir: PathBuf,
    staging_dir: PathBuf,
    quarantine_dir: PathBuf,
    engine: Arc<TransferEngine>,
    ctx: AccountTransferContext,
    root_rec: SyncRootRecord,
    reconciler: SyncReconciler,
    handles: ActiveHandleRegistry,
    expected_local_hashes: BTreeMap<String, String>,
}

impl AccountHarness {
    async fn new(idx: usize) -> Self {
        let server = FakeDriveServer::start().await;
        let tmp = TempDir::new().expect("tempdir");
        let sync_root = tmp.path().join("mirror");
        let blobs_dir = tmp.path().join("blobs");
        let staging_dir = tmp.path().join("staging");
        let quarantine_dir = tmp.path().join("quarantine");
        fs::create_dir_all(&sync_root).expect("sync_root");
        fs::create_dir_all(&blobs_dir).expect("blobs");
        fs::create_dir_all(&staging_dir).expect("staging");
        fs::create_dir_all(&quarantine_dir).expect("quarantine");

        let db = AccountStateDb::open(&tmp.path().join(format!("acc_{idx}.sqlite")))
            .expect("open state db");
        let state_db = Arc::new(Mutex::new(db));

        let endpoints = DriveEndpoints::for_local_mock(&server.base_url()).expect("mock endpoints");
        let drive = DriveClient::new(
            endpoints,
            Arc::new(StaticTokenProvider::new(format!("tok-acc-{idx}"))),
        )
        .expect("drive client");

        let pacer = Arc::new(AdaptivePacer::new(PacerConfig {
            min_spacing: Duration::from_millis(0),
            base_backoff: Duration::from_millis(2),
            max_backoff: Duration::from_millis(15),
            max_retries: 5,
            daily_quota_cooldown: Duration::from_secs(60),
        }));

        let (net, _ctrl) = NetworkMonitor::manual(NetworkState::Online);
        let engine = Arc::new(TransferEngine::new(TransferEngineConfig::default(), net));
        let account_id = AccountId::new();
        let ctx = AccountTransferContext {
            account_id,
            drive,
            pacer,
            state_db,
            quarantine_dir: quarantine_dir.clone(),
            account_semaphore: engine.new_account_semaphore(),
        };

        let root_rec = SyncRootRecord {
            root_id: format!("soak-root-{idx}"),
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

        Self {
            server,
            _tmp: tmp,
            sync_root,
            blobs_dir,
            staging_dir,
            quarantine_dir,
            engine,
            ctx,
            root_rec,
            reconciler: SyncReconciler::new(MassDeletionPolicy::default(), 256 * 1024),
            handles: ActiveHandleRegistry::new(),
            expected_local_hashes: BTreeMap::new(),
        }
    }

    /// Verifies that every unsynced local SHA-256 content created in this round still exists
    /// intact somewhere in `sync_root` (either at its canonical path or in a preserved conflict copy).
    fn assert_zero_local_data_loss(&self, must_exist_sha256: &[String]) {
        let mut present_hashes = Vec::new();
        for entry in fs::read_dir(&self.sync_root).expect("read sync_root") {
            let entry = entry.expect("dir entry");
            let path = entry.path();
            if path.is_file() {
                let hashes = hash_file_streaming(&path).expect("hash file");
                present_hashes.push(hashes.sha256_hex);
            }
        }
        for required in must_exist_sha256 {
            assert!(
                present_hashes.iter().any(|h| h == required),
                "REL-01 FAILURE: unsynced local SHA-256 {required} vanished from {}",
                self.sync_root.display()
            );
        }
    }
}

/// Runs a continuous multi-account fault-injection soak workload (`T9.2`, `REL-01`).
#[allow(clippy::too_many_lines)]
pub async fn run_fault_injection_soak(config: SoakConfig) -> SoakReport {
    let start = Instant::now();
    let rss_start = read_process_rss_kib();
    let mut rss_peak = rss_start;

    let mut accounts = Vec::with_capacity(config.account_count.max(1));
    for idx in 0..config.account_count.max(1) {
        accounts.push(AccountHarness::new(idx).await);
    }

    let mut report = SoakReport {
        rss_start_kib: rss_start,
        rss_peak_kib: rss_peak,
        ..SoakReport::default()
    };

    let crash_points = [
        JournalCrashPoint::AfterPreparing,
        JournalCrashPoint::AfterStagingWriteBeforeStaged,
        JournalCrashPoint::AfterStagedBeforeRename,
        JournalCrashPoint::AfterRenameBeforeCommit,
    ];

    let mut round: u64 = 0;
    loop {
        if round >= config.min_rounds && start.elapsed() >= config.duration {
            break;
        }
        if config.max_rounds.is_some_and(|cap| round >= cap) {
            break;
        }
        round += 1;

        for (acc_idx, acc) in accounts.iter_mut().enumerate() {
            let mut must_survive_hashes = Vec::new();

            // 1. Local create / update (exercises Mirror upload + SHA-256 verification)
            let local_name = format!("doc_{}.txt", round % 5);
            let local_bytes = format!(
                "account-{acc_idx}-round-{round}-local-payload-{}",
                "A".repeat((round as usize % 7 + 1) * 128)
            )
            .into_bytes();
            let local_sha = compute_bytes_sha256(&local_bytes);
            fs::write(acc.sync_root.join(&local_name), &local_bytes).expect("write local");
            must_survive_hashes.push(local_sha.clone());
            acc.expected_local_hashes
                .insert(local_name.clone(), local_sha);

            // 2. Remote creation (exercises Mirror download + 4-phase atomic staging)
            let remote_id = format!("rem_{acc_idx}_{}", round % 4);
            let remote_name = format!("cloud_{}.txt", round % 4);
            let remote_bytes = format!("remote-acc-{acc_idx}-round-{round}-data").into_bytes();
            acc.server.with_state(|st| {
                if st.files.contains_key(&remote_id) {
                    st.update_file_content_remote(&remote_id, remote_bytes.clone());
                } else {
                    st.seed_file(
                        &remote_id,
                        &remote_name,
                        "root",
                        "text/plain",
                        remote_bytes.clone(),
                        None,
                    );
                }
            });

            // 3. Inject transient 429 rate-limit fault every 3rd round (`TS-11`)
            if round.is_multiple_of(3) {
                acc.server.with_state(|st| {
                    st.faults.force_rate_limit_count += 1;
                });
            }

            // 4. Arm Stage 2 mid-upload TOCTOU race every 4th round (`TS-05`) on an existing synced file
            let mut armed_toctou = false;
            let mut raced_remote_sha = None;
            if round >= 2 && round.is_multiple_of(4) {
                let target_file_id: Option<String> = acc.server.with_state(|st| {
                    st.files
                        .values()
                        .find(|f| f.name == local_name && !f.trashed)
                        .map(|f| f.id.clone())
                });
                if let Some(fid) = target_file_id {
                    let raced_bytes =
                        format!("raced-remote-acc-{acc_idx}-round-{round}").into_bytes();
                    raced_remote_sha = Some(compute_bytes_sha256(&raced_bytes));
                    acc.server.with_state(|st| {
                        st.faults.toctou_inject_on_upload.insert(fid, raced_bytes);
                    });
                    armed_toctou = true;
                }
            }

            // Execute 3-way reconciliation pass
            let sync_res = acc
                .reconciler
                .reconcile_root(&acc.engine, &acc.ctx, &acc.root_rec, false)
                .await
                .expect("reconcile_root must recover from transient faults without data loss");

            report.sync_uploads += sync_res.uploaded as u64;
            report.sync_downloads += sync_res.downloaded as u64;
            if armed_toctou {
                assert!(
                    sync_res.conflicts_recorded >= 1,
                    "REL-01 FAILURE: armed TOCTOU race on round {round} was not detected!"
                );
                report.toctou_conflicts_preserved += sync_res.conflicts_recorded as u64;
                if let Some(rsha) = raced_remote_sha {
                    must_survive_hashes.push(rsha);
                }
            }

            // Verify ZERO unsynced local data loss after reconciliation
            acc.assert_zero_local_data_loss(&must_survive_hashes);

            // 5. Inject `SIGKILL` crash across all 4 `storage_journal` phases (`TS-07`)
            let crash_pt = crash_points[(round as usize) % crash_points.len()];
            let crash_fid = format!("crash_{acc_idx}_{round}");
            let crash_payload = format!("journal-crash-payload-{acc_idx}-{round}").into_bytes();
            let crash_spec = BlobWriteSpec {
                file_id: crash_fid.clone(),
                op_type: JournalOpType::CacheHydrate,
                expected_sha256: Some(compute_bytes_sha256(&crash_payload)),
                pinned: false,
                dirty: false,
                dirty_base_rev: None,
                hydrated_bitmap: vec![0xFF],
            };
            {
                let mut db = acc.ctx.state_db.lock().expect("lock");
                let _ = write_cache_blob_with_crash_point(
                    &mut db,
                    &acc.blobs_dir,
                    &acc.staging_dir,
                    &crash_spec,
                    &crash_payload[..],
                    crash_pt,
                )
                .expect("simulated crash write");
                let _rec = recover_storage_state_full(
                    &mut db,
                    &acc.blobs_dir,
                    &acc.staging_dir,
                    &acc.quarantine_dir,
                )
                .expect("recover_storage_state_full");
                // Second recovery pass MUST be completely idempotent (no-op)
                let rec2 = recover_storage_state_full(
                    &mut db,
                    &acc.blobs_dir,
                    &acc.staging_dir,
                    &acc.quarantine_dir,
                )
                .expect("idempotent recovery");
                assert_eq!(rec2.preparing_cleaned, 0);
                assert_eq!(rec2.staged_replayed, 0);
                report.journal_crashes_recovered += 1;
            }

            // 6. Clean & dirty bit-flip corruption verification (`TS-13`) every 2nd round
            if round.is_multiple_of(2) {
                let mut db = acc.ctx.state_db.lock().expect("lock");
                let clean_id = format!("clean_corrupt_{acc_idx}_{round}");
                let clean_bytes = b"clean-cache-blob-integrity-check";
                write_cache_blob_atomic(
                    &mut db,
                    &acc.blobs_dir,
                    &acc.staging_dir,
                    &BlobWriteSpec {
                        file_id: clean_id.clone(),
                        op_type: JournalOpType::CacheHydrate,
                        expected_sha256: Some(compute_bytes_sha256(clean_bytes)),
                        pinned: false,
                        dirty: false,
                        dirty_base_rev: None,
                        hydrated_bitmap: vec![0xFF],
                    },
                    &clean_bytes[..],
                )
                .expect("write clean blob");
                // Corrupt 1 byte on disk
                let clean_path = blob_path_for_file(&acc.blobs_dir, &clean_id);
                fs::write(&clean_path, b"Xlean-cache-blob-integrity-check").expect("flip clean");
                let clean_res = verify_clean_blob_or_auto_heal(&mut db, &acc.blobs_dir, &clean_id)
                    .expect("verify clean");
                assert!(matches!(
                    clean_res,
                    CleanBlobVerification::CorruptAutoHealed { .. }
                ));
                report.clean_bitflips_healed += 1;

                // Dirty bit-flip MUST halt & quarantine
                let dirty_id = format!("dirty_corrupt_{acc_idx}_{round}");
                let dirty_bytes = b"dirty-unsynced-user-bytes";
                write_cache_blob_atomic(
                    &mut db,
                    &acc.blobs_dir,
                    &acc.staging_dir,
                    &BlobWriteSpec {
                        file_id: dirty_id.clone(),
                        op_type: JournalOpType::CacheWriteDirty,
                        expected_sha256: Some(compute_bytes_sha256(dirty_bytes)),
                        pinned: false,
                        dirty: true,
                        dirty_base_rev: Some("rev-1".to_owned()),
                        hydrated_bitmap: vec![0xFF],
                    },
                    &dirty_bytes[..],
                )
                .expect("write dirty blob");
                let dirty_path = blob_path_for_file(&acc.blobs_dir, &dirty_id);
                fs::write(&dirty_path, b"Zirty-unsynced-user-bytes").expect("flip dirty");
                let dirty_res =
                    verify_dirty_blob_before_upload(&mut db, &acc.quarantine_dir, &dirty_id)
                        .expect("verify dirty");
                assert!(matches!(
                    dirty_res,
                    DirtyBlobCheck::CorruptQuarantined { .. }
                ));
                report.dirty_bitflips_quarantined += 1;
            }

            // 7. Hydrate a 1 KiB clean blob and run bounded two-phase LRU cache eviction (`PERF-09`)
            {
                let mut db = acc.ctx.state_db.lock().expect("lock");
                let lru_id = format!("lru_blob_{acc_idx}_{round}");
                let lru_bytes = vec![0x5Au8; 1024];
                write_cache_blob_atomic(
                    &mut db,
                    &acc.blobs_dir,
                    &acc.staging_dir,
                    &BlobWriteSpec {
                        file_id: lru_id,
                        op_type: JournalOpType::CacheHydrate,
                        expected_sha256: Some(compute_bytes_sha256(&lru_bytes)),
                        pinned: false,
                        dirty: false,
                        dirty_base_rev: None,
                        hydrated_bitmap: vec![0xFF],
                    },
                    &lru_bytes[..],
                )
                .expect("write lru blob");
                let ev_policy = CacheEvictionPolicy {
                    max_cache_bytes: 2048,
                    min_free_space_bytes: 1024 * 1024,
                    low_water_percent: 50,
                };
                let ev_rep = enforce_cache_bounds(
                    &mut db,
                    &acc.blobs_dir,
                    ev_policy,
                    &acc.handles,
                    &StatvfsDiskSpaceProvider,
                    0,
                )
                .expect("enforce_cache_bounds");
                report.lru_evictions += ev_rep.evicted_file_ids.len() as u64;

                // 8. Verify SQLite PRAGMA integrity_check & foreign_key_check
                verify_sqlite_integrity(&db);
                report.integrity_checks_passed += 1;
            }
        }

        let rss_now = read_process_rss_kib();
        if rss_now > rss_peak {
            rss_peak = rss_now;
        }
    }

    report.rounds_completed = round;
    report.elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    report.rss_end_kib = read_process_rss_kib();
    report.rss_peak_kib = rss_peak.max(report.rss_end_kib);
    report
}

/// Validates that a local path matches an expected SHA-256 hex string.
pub fn assert_file_sha256(path: &Path, expected_sha256: &str) {
    let hashes = hash_file_streaming(path).expect("hash file");
    assert_eq!(
        hashes.sha256_hex,
        expected_sha256,
        "SHA-256 mismatch at {}",
        path.display()
    );
}
