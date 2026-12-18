#![forbid(unsafe_code)]

//! Stage 09 Mandatory 16-Scenario Resilience Audit & Fault-Injection Soak Tests (`T9.2`, `REL-01`).

use clonedrive_resilience::{SoakConfig, run_fault_injection_soak};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

/// Programmatically verifies that every one of the 16 mandatory test scenarios (`TS-01`..`TS-16`)
/// in `docs/TEST_STRATEGY.md` §2 maps to concrete automated test functions in the workspace.
#[test]
fn ts_01_through_ts_16_mandatory_scenario_coverage_audit() {
    let root = workspace_root();
    let scenario_map: &[(&str, &str, &str)] = &[
        (
            "TS-01",
            "crates/transfer-engine/tests/t42_resumable_pacer.rs",
            "ts01_two_gib_streaming_upload_and_download_flat_rss",
        ),
        (
            "TS-02",
            "crates/filesystem/tests/t71_fuse_ro_mount.rs",
            "ts02_fuse3_ro_browses_10000_items_with_zero_media_downloads_and_enforces_ro",
        ),
        (
            "TS-03",
            "crates/sync-engine/tests/t51_watcher_filter_guard.rs",
            "ts03_deep_directory_tree_50_levels_iterative_scan",
        ),
        (
            "TS-04",
            "crates/sync-engine/tests/t53_reconciler_toctou_proptest.rs",
            "ts04_duplicate_siblings_disambiguated_and_local_rename_avoids_reupload",
        ),
        (
            "TS-05",
            "crates/sync-engine/tests/t53_reconciler_toctou_proptest.rs",
            "ts05_toctou_mid_upload_race_detected_by_revisions_list_and_both_versions_preserved",
        ),
        (
            "TS-06",
            "crates/transfer-engine/tests/t42_resumable_pacer.rs",
            "ts06_mid_chunk_upload_tcp_drop_probes_308_and_resumes",
        ),
        (
            "TS-07",
            "crates/storage/tests/t61_journal_recovery_integrity.rs",
            "ts07_sigkill_crash_between_every_4_phase_journal_transition_recovers_idempotently",
        ),
        (
            "TS-08",
            "crates/filesystem/tests/t74_stale_mount_recovery.rs",
            "ts08_stale_mount_recovery_enforces_managed_root_and_cleanly_remounts",
        ),
        (
            "TS-09",
            "crates/storage/tests/t61_journal_recovery_integrity.rs",
            "ts09_enospc_write_failure_preserves_existing_blob_and_sqlite_state",
        ),
        (
            "TS-10",
            "crates/auth/tests/ts10_oauth_lifecycle.rs",
            "ts10_concurrent_401_triggers_exactly_one_serialized_refresh",
        ),
        (
            "TS-11",
            "crates/transfer-engine/tests/t42_resumable_pacer.rs",
            "ts11_rate_limit_storm_429_403_503_recovers_without_loss",
        ),
        (
            "TS-12",
            "crates/sync-engine/tests/t53_reconciler_toctou_proptest.rs",
            "ts12_mass_deletion_circuit_breaker_halts_over_50_files_until_explicit_confirmation",
        ),
        (
            "TS-13",
            "crates/storage/tests/t61_journal_recovery_integrity.rs",
            "ts13_bitflip_corruption_auto_heals_clean_quarantines_dirty_and_halts_missing_dirty",
        ),
        (
            "TS-14",
            "crates/filesystem/tests/t73_vfs08_rw_staging.rs",
            "t73_conflict_preservation_and_ts14_multithreaded_concurrency",
        ),
        (
            "TS-15",
            "crates/daemon/tests/lifecycle_sleep_ts15.rs",
            "ts15_prepare_for_sleep_suspends_checkpoints_and_polls_changes_on_resume",
        ),
        (
            "TS-16",
            "crates/daemon/tests/multi_account_isolation.rs",
            "ts16_two_concurrent_accounts_are_strictly_isolated_end_to_end",
        ),
    ];

    assert_eq!(scenario_map.len(), 16, "must cover all 16 TS scenarios");
    for (id, rel_path, fn_name) in scenario_map {
        let full = root.join(rel_path);
        let src = fs::read_to_string(&full)
            .unwrap_or_else(|e| panic!("{id}: missing test file {}: {e}", full.display()));
        assert!(
            src.contains(&format!("fn {fn_name}")),
            "{id}: expected automated test `{fn_name}` in {}",
            full.display()
        );
    }
}

/// Fault-injection soak test executed in CI and local verification (`CLONEDRIVE_SOAK_SECS` overrideable).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resilience_fault_injection_soak_ci() {
    let duration_secs = std::env::var("CLONEDRIVE_SOAK_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(2);
    let max_rounds = std::env::var("CLONEDRIVE_SOAK_MAX_ROUNDS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok());

    let report = run_fault_injection_soak(SoakConfig {
        duration: Duration::from_secs(duration_secs),
        min_rounds: 8,
        max_rounds,
        account_count: 2,
    })
    .await;

    eprintln!(
        "SOAK_RESULT rounds={} elapsed_ms={} uploads={} downloads={} toctou_preserved={} journal_recovered={} clean_healed={} dirty_quarantined={} lru_evicted={} integrity_checks={} rss_start_kib={} rss_end_kib={} rss_peak_kib={}",
        report.rounds_completed,
        report.elapsed_ms,
        report.sync_uploads,
        report.sync_downloads,
        report.toctou_conflicts_preserved,
        report.journal_crashes_recovered,
        report.clean_bitflips_healed,
        report.dirty_bitflips_quarantined,
        report.lru_evictions,
        report.integrity_checks_passed,
        report.rss_start_kib,
        report.rss_end_kib,
        report.rss_peak_kib,
    );

    assert!(report.rounds_completed >= 8);
    assert!(report.sync_uploads > 0);
    assert!(report.sync_downloads > 0);
    assert!(report.toctou_conflicts_preserved > 0);
    assert!(report.journal_crashes_recovered >= 12);
    assert!(report.clean_bitflips_healed > 0);
    assert!(report.dirty_bitflips_quarantined > 0);
    assert!(report.integrity_checks_passed >= 12);
}

/// Full 24-hour wall-clock fault-injection soak test (`REL-01` overnight burn-in).
///
/// Invoke via `scripts/run-soak-24h.sh` or:
/// `CLONEDRIVE_SOAK_SECS=86400 cargo test --release -p clonedrive-resilience --test soak_and_matrix resilience_fault_injection_soak_24h -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "24-hour wall-clock soak test; run via scripts/run-soak-24h.sh"]
async fn resilience_fault_injection_soak_24h() {
    let duration_secs = std::env::var("CLONEDRIVE_SOAK_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(86_400);

    let report = run_fault_injection_soak(SoakConfig {
        duration: Duration::from_secs(duration_secs),
        min_rounds: 100,
        max_rounds: None,
        account_count: 3,
    })
    .await;

    eprintln!(
        "SOAK_24H_RESULT rounds={} elapsed_ms={} uploads={} downloads={} toctou_preserved={} journal_recovered={} clean_healed={} dirty_quarantined={} lru_evicted={} integrity_checks={} rss_start_kib={} rss_end_kib={} rss_peak_kib={}",
        report.rounds_completed,
        report.elapsed_ms,
        report.sync_uploads,
        report.sync_downloads,
        report.toctou_conflicts_preserved,
        report.journal_crashes_recovered,
        report.clean_bitflips_healed,
        report.dirty_bitflips_quarantined,
        report.lru_evictions,
        report.integrity_checks_passed,
        report.rss_start_kib,
        report.rss_end_kib,
        report.rss_peak_kib,
    );

    assert!(report.rounds_completed >= 100);
    assert!(report.toctou_conflicts_preserved > 0);
    assert!(report.integrity_checks_passed >= report.rounds_completed * 3);
}
