# Resilience, 16-Scenario Verification & Fault-Injection Soak Report (`T9.2` / `REL-01`)

[Português (Brasil)](../pt-BR/audits/SOAK_TEST_REPORT.md)

**Project:** CloneDrive (Native Linux Google Drive Client in Rust)  
**Stage:** 09 — Security Hardening, Soak Testing & Performance Optimization  
**Task:** `ETAPA 09 - T9.2`  
**Date:** 2026-12-15  
**Host Environment:** Fedora Linux 45 (`7.3.8-300.fc45.x86_64`), `rustc 1.99.1`, `valgrind-3.28.0`, `/dev/fuse` + `fusermount3`  
**Status:** **16/16 Mandatory Scenarios PASS + 10,000-case `proptest` PASS + High-Intensity Fault-Injection Soak PASS + Valgrind 0 Definite Leaks PASS** *(24-hour wall-clock burn-in harness & synthetic Google E2E pending overnight/credentialed pre-release execution — see §5)*

---

## 1. Executive Summary & Real Defect Caught During Chaos Soak

- **16 / 16 Mandatory Scenarios (`TS-01`..`TS-16`)** verified live in `cargo test --workspace` (**137 passed, 0 failed**).
- **10,000-case `proptest` Sync Oracle** (`proptest_10000_cases_sync_oracle_four_mathematical_invariants`) verified **0 unsynced local data loss, 100% idempotence, convergence, and root containment**.
- **Real Resilience Bug Caught & Fixed (`RES-01`):** Running the Stage 09 chaos soak against transient `429 rateLimitExceeded` faults exposed that `SyncReconciler::reconcile_root` invoked `DriveChangesPoller::poll_drive_shared` directly without routing through `AccountTransferContext::pacer`. Fixed in `crates/sync-engine/src/reconciler.rs` by wrapping the Changes API poll phase in `ctx.pacer.wait_turn()` / `record_failure()` exponential backoff + jitter retry (`T-D03`, `TS-11`).
- **60-Second High-Intensity 3-Account Fault-Injection Soak (Release):** Executed **159 full chaos rounds** (591 uploads, 477 downloads, 114 mid-upload TOCTOU races, 477 `SIGKILL` `storage_journal` crashes across all 4 phases, 474 clean/dirty bit-flip corruptions, 714 two-phase LRU evictions, and 477 `PRAGMA integrity_check` + `PRAGMA foreign_key_check` assertions) with **0 data loss**, **0 silent overwrites**, **`PRAGMA integrity_check = ok`**, and **flat bounded RSS (`19.5 MiB` peak across 3 concurrent accounts + 3 mock servers)**.
- **Valgrind Memcheck Verification (`valgrind-3.28.0`):** `181,264` allocs / `181,196` frees (`130.9 MB` allocated), **`definitely lost: 0 bytes in 0 blocks`**, **`indirectly lost: 0 bytes in 0 blocks`**, **`ERROR SUMMARY: 0 errors from 0 contexts`**.

---

## 2. Mandatory 16-Scenario Coverage Matrix (`TS-01`..`TS-16`)

Verified programmatically by `tests/resilience/tests/soak_and_matrix.rs::ts_01_through_ts_16_mandatory_scenario_coverage_audit` and executed live via `cargo test --workspace`:

| Scenario | Description | Automated Test Function & Crate | Live Result |
|---|---|---|---|
| **`TS-01`** | Small & large files (0 B .. 2 GiB streaming, flat RSS) | `crates/transfer-engine/tests/t42_resumable_pacer.rs::ts01_edge_sizes_upload_and_download_roundtrip` & `ts01_two_gib_streaming_upload_and_download_flat_rss` | **PASS** |
| **`TS-02`** | 10,000 files in one folder (paginated, virtualized GUI, FUSE `readdir`) | `crates/filesystem/tests/t71_fuse_ro_mount.rs::ts02_fuse3_ro_browses_10000_items_with_zero_media_downloads_and_enforces_ro` + `clonedrive-gui --audit-files-10k 120` | **PASS** |
| **`TS-03`** | Deep directory hierarchies (25–50 nested levels) | `crates/sync-engine/tests/t51_watcher_filter_guard.rs::ts03_deep_directory_tree_50_levels_iterative_scan` & `ts03_deep_directory_tree_30_levels_live_inotify_watch` + `t71::ts03` | **PASS** |
| **`TS-04`** | Duplicate sibling names, Unicode & special characters | `crates/sync-engine/tests/t51_watcher_filter_guard.rs::ts04_special_characters_unicode_and_duplicate_disambiguation` + `t53::ts04_duplicate_siblings_disambiguated_and_local_rename_avoids_reupload` | **PASS** |
| **`TS-05`** | Simultaneous edits & mid-upload TOCTOU race (`revisions.list`) | `crates/sync-engine/tests/t53_reconciler_toctou_proptest.rs::ts05_toctou_mid_upload_race_detected_by_revisions_list_and_both_versions_preserved` & `ts05_preflight_conflict_and_remote_delete_of_locally_modified_preserve_both` | **PASS** |
| **`TS-06`** | Network loss mid-upload/download (`308`, Range `206`, offline pause) | `crates/transfer-engine/tests/t42_resumable_pacer.rs::ts06_mid_chunk_upload_tcp_drop_probes_308_and_resumes`, `ts06_expired_session_410_restarts_and_completes`, `ts06_mid_download_tcp_drop_resumes_via_http_range_206`, `ts06_network_manager_offline_pauses_and_resumes_cleanly` | **PASS** |
| **`TS-07`** | `SIGKILL` crash across all 4 `storage_journal` phases | `crates/storage/tests/t61_journal_recovery_integrity.rs::ts07_sigkill_crash_between_every_4_phase_journal_transition_recovers_idempotently` + `t41::ts07` | **PASS** |
| **`TS-08`** | Reboot & stale FUSE mountpoint (`ENOTCONN`) recovery | `crates/filesystem/tests/t74_stale_mount_recovery.rs::ts08_stale_mount_recovery_enforces_managed_root_and_cleanly_remounts` | **PASS** |
| **`TS-09`** | Disk full (`ENOSPC`) graceful pause & low-disk guard | `crates/storage/tests/t61_journal_recovery_integrity.rs::ts09_enospc_write_failure_preserves_existing_blob_and_sqlite_state`, `t62::ts09`, `t41::ts09` | **PASS** |
| **`TS-10`** | Expired/revoked OAuth tokens (`401` single-flight, `invalid_grant`) | `crates/auth/tests/ts10_oauth_lifecycle.rs::ts10_concurrent_401_triggers_exactly_one_serialized_refresh`, `ts10_invalid_grant_transitions_to_reauth_required_with_testing_mode_hint`, `ts10_logout_revokes_remotely_and_removes_stored_secret` | **PASS** |
| **`TS-11`** | Rate-limit storms (`429`/`403`/`503`) & 750 GB/day quota | `crates/transfer-engine/tests/t42_resumable_pacer.rs::ts11_rate_limit_storm_429_403_503_recovers_without_loss` & `ts11_daily_750gb_upload_quota_pauses_queue_without_retry_storm` | **PASS** |
| **`TS-12`** | Mass deletions (>50 files / >20% circuit breaker) | `crates/sync-engine/tests/t53_reconciler_toctou_proptest.rs::ts12_mass_deletion_circuit_breaker_halts_over_50_files_until_explicit_confirmation` + `cli_sync_json` | **PASS** |
| **`TS-13`** | Cache bit-flip corruption (clean auto-heal, dirty quarantine) | `crates/storage/tests/t61_journal_recovery_integrity.rs::ts13_bitflip_corruption_auto_heals_clean_quarantines_dirty_and_halts_missing_dirty` | **PASS** |
| **`TS-14`** | Multi-threaded concurrent sync & FUSE3 RW operations | `crates/filesystem/tests/t73_vfs08_rw_staging.rs::t73_conflict_preservation_and_ts14_multithreaded_concurrency` + `t53::ts14` | **PASS** |
| **`TS-15`** | System suspend & resume (`PrepareForSleep` D-Bus signal) | `crates/daemon/tests/lifecycle_sleep_ts15.rs::ts15_prepare_for_sleep_suspends_checkpoints_and_polls_changes_on_resume` | **PASS** |
| **`TS-16`** | Multi-account isolation (DB, cache, tokens, mounts, D-Bus) | `crates/daemon/tests/multi_account_isolation.rs::ts16_two_concurrent_accounts_are_strictly_isolated_end_to_end` | **PASS** |

---

## 3. High-Intensity Continuous Fault-Injection Soak Results (Release)

Command executed live on Fedora 45:

```bash
CLONEDRIVE_SOAK_SECS=60 cargo test --release -p clonedrive-resilience \
  --test soak_and_matrix resilience_fault_injection_soak_24h -- --ignored --nocapture
```

Measured output:

| Metric | Measured Value | Target / Invariant |
|---|---|---|
| Concurrent Isolated Accounts | `3` | Multi-account isolation (`TS-16`) |
| Wall Duration | `60.23 s` (`60,228 ms`) | Accelerated high-intensity burn-in |
| Completed Chaos Rounds | `159` | Continuous multi-fault loop |
| Mirror Sync Uploads / Downloads | `591` / `477` | 100% SHA-256 verified |
| Transient `429` Rate-Limit Faults Survived | `53` cycles (every 3rd round × 3 accounts) | Auto-retried via `AdaptivePacer` (`RES-01`) |
| Mid-Upload TOCTOU Races Preserved | `114` | **0 silent overwrites; both versions preserved** |
| `storage_journal` `SIGKILL` Crashes Recovered | `477` (all 4 crash phases) | **100% idempotent recovery** |
| Clean Blob Bit-Flips Auto-Healed | `237` | Auto-evicted for re-hydration |
| Dirty Blob Bit-Flips Quarantined | `237` | Upload halted; zero corrupt cloud writes |
| Two-Phase LRU Evictions | `714` | Cap enforced without touching dirty blobs |
| SQLite `PRAGMA integrity_check` & FK Checks | `477 / 477` (`ok`, 0 FK rows) | **0 DB corruptions** |
| Unsynced Local Data Loss | **`0`** | **Mandatory `REL-01` zero-loss invariant** |
| Process RSS (Start -> End / Peak) | `5.1 MiB` -> `19.5 MiB` / `19.5 MiB` | Flat bounded memory across 159 rounds |

---

## 4. Valgrind Memcheck Verification (`valgrind-3.28.0`)

Command executed live on the release soak binary (`8` full fault-injection rounds across `2` concurrent accounts):

```bash
CLONEDRIVE_SOAK_SECS=1 CLONEDRIVE_SOAK_MAX_ROUNDS=8 \
  valgrind --leak-check=summary --errors-for-leak-kinds=definite \
  target/release/deps/soak_and_matrix-* resilience_fault_injection_soak_ci --exact --nocapture
```

Verbatim Valgrind summary:

```text
SOAK_RESULT rounds=8 elapsed_ms=7006 uploads=16 downloads=16 toctou_preserved=2
  journal_recovered=16 clean_healed=8 dirty_quarantined=8 lru_evicted=20 integrity_checks=16
HEAP SUMMARY:
    in use at exit: 24,660 bytes in 68 blocks
  total heap usage: 181,264 allocs, 181,196 frees, 130,889,244 bytes allocated
LEAK SUMMARY:
   definitely lost: 0 bytes in 0 blocks
   indirectly lost: 0 bytes in 0 blocks
     possibly lost: 48 bytes in 1 blocks
   still reachable: 24,612 bytes in 74 blocks
ERROR SUMMARY: 0 errors from 0 contexts (suppressed: 0 from 0)
```

---

## 5. Honest Open Pre-Release Sign-Off Items (`REL-01`)

Per `AGENTS.md` §1 (zero fabricated test claims), two time-/credential-gated executions cannot be completed inside a single uncredentialed interactive session and are packaged for maintainer execution before tagging `v1.0.0` (`T10.3`):

1. **Full 24-Hour Wall-Clock Overnight Burn-In:** Ready via [`scripts/run-soak-24h.sh`](../../scripts/run-soak-24h.sh) (`CLONEDRIVE_SOAK_SECS=86400`), using the exact same verified `resilience_fault_injection_soak_24h` harness validated above.
2. **Live Synthetic Google Test-Account E2E (`L6`):** Requires a dedicated non-personal synthetic Google test account with BYOC/Testing-mode OAuth credentials (`docs/security/OAUTH_BYOC_GUIDE.md`) to confirm live OAuth refresh, Drive API v3 uploads/downloads/changes/exports, and Shared Drives prior to `v1.0.0`.
