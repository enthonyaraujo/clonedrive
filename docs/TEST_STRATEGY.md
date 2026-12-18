# Testing & Verification Strategy

[Português (Brasil)](pt-BR/TEST_STRATEGY.md)

**Stage:** 00 — Research & Planning  
**Date:** 2026-12-08  
**Status:** Draft for Stage 00 Approval

> **Core Rule:** No critical component of the sync engine, transfer engine, storage layer, or FUSE subsystem may be marked complete without automated, reproducible test evidence. Zero simulated functionality may be presented as working.

---

## 1. Test Pyramid & Automation Layers

| Layer | Tools & Framework | Execution Cadence | Scope |
|---|---|---|---|
| **L1 — Unit Tests** | `cargo test` | Every commit & PR (CI) | Domain logic, path sanitization, duplicate disambiguation, PKCE/state validation, chunk range math, pacer backoff, conflict rules, SQLite queries/migrations. |
| **L2 — Property-Based Tests** | `proptest` | Every PR (CI) | 3-way sync reconciler invariants (commutativity, zero silent local data loss, idempotency across random event sequences), path sanitizer fuzzing, sparse hydration bitmap algebra. |
| **L3 — Contract & Mock API Tests** | `wiremock` + custom Fake Google Drive v3 HTTP server | Every PR (CI) | Full Drive API v3 protocol fidelity: resumable upload `308` resume & chunk alignment, `403`/`429` backoff, `5xx` retries, token expiry/refresh races, `changes.list` pagination & Shared Drives, 10 MiB export fallback, duplicate names, shortcuts. |
| **L4 — Fault-Injection & Crash-Recovery Tests** | `tokio` fault hooks, child-process `SIGKILL`, small loopback `tmpfs`/`ext4` for `ENOSPC`, corrupted blob fixtures | Every PR (nightly extended soak) | Mid-transfer kill & restart recovery, DB WAL crash consistency, cache corruption self-healing, disk-full graceful pause, mass-delete circuit breaker. |
| **L5 — FUSE Integration & Concurrency Tests** | Real unprivileged FUSE3 mount against Fake Drive server (`fuser` + `fusermount3`) | PR (Linux host/runner with `/dev/fuse`) & Fedora local validation | Read-only streaming, random seek, concurrent open/read/write, rename-over-open (editor safe-save), unlink-while-open, stale mount recovery. |
| **L6 — Live Google Drive E2E Tests** | Isolated synthetic test Google accounts + dedicated scratch folders | Manual / gated nightly (never personal accounts!) | Real OAuth refresh, real Drive v3 uploads/downloads/changes/exports/Shared Drives verification. |
| **L7 — Performance & Profiling Suite** | `Criterion`, `perf`, `valgrind`, `heaptrack`, `hyperfine`, `pidstat` | Milestone gates (Stages 03, 05, 07, 09) | Validates budgets in `docs/audits/PERFORMANCE_BASELINE.md`. |

---

## 2. Mandatory Scenario Coverage Matrix (Section 10 Compliance)

Every one of the 16 mandatory resilience and edge-case scenarios MUST have an explicit automated test case mapped to a crate/suite before v1.0:

| ID | Mandatory Scenario | Test Layer | Target Stage | Concrete Verification Method |
|---|---|---|---|---|
| `TS-01` | **Small & large files** (0 B, 1 B, 4 KiB, 5 MiB boundary, 256 KiB unaligned, 1–2 GiB) | L1, L3, L6 | Stage 04 | Verify multipart vs. resumable switching, exact SHA-256 match, flat RSS during 2 GiB stream. |
| `TS-02` | **Thousands of files in a single folder** (e.g., 5,000–10,000 siblings) | L3, L5, L7 | Stage 03, 05, 07 | Verify paginated `files.list`, virtualized GUI rendering, SQLite index query plans, FUSE `readdir` latency. |
| `TS-03` | **Deep directory hierarchies** (20–50 nested levels) | L2, L3, L5 | Stage 05, 07 | Verify recursive `inotify` registration, path length handling, FUSE lookup, and zero stack overflow. |
| `TS-04` | **Duplicate names & special characters** (same name in same folder, Unicode NFC/NFD, emojis, `/`, quotes, spaces, trailing dots) | L1, L2, L3 | Stage 03, 05, 07 | Verify deterministic `file_id` disambiguation, round-trip rename fidelity, and zero path traversal. |
| `TS-05` | **Simultaneous cloud & local edits (including TOCTOU upload race)** | L2, L3 | Stage 05 | Inject both pre-flight divergence AND mid-upload concurrent remote revision bump (`fake_drive` TOCTOU hook); assert post-upload `revisions.list` lineage detects the race, preserves BOTH versions without silent overwrite, and records a conflict. |
| `TS-06` | **Network loss mid-upload & mid-download (including ambiguous final-chunk response)** | L3, L4 | Stage 04, 05 | Drop TCP socket mid-chunk AND immediately after final chunk before HTTP 200; assert resume from last acknowledged 256 KiB chunk / `.part` byte offset, or conservative conflict-suffixed upload on unresolvable ambiguity. |
| `TS-07` | **Forced termination (`SIGKILL`) mid-sync & between rename/SQLite commit** | L4 | Stage 04, 05, 06 | Inject `SIGKILL` during `storage_journal` phases (`preparing`, `staged`, post-`rename` before WAL commit, and `cache_evict`); restart and assert `recover_storage_state()` restores full SQLite <-> disk consistency with zero data loss. |
| `TS-08` | **System reboot recovery** | L4, L5 | Stage 07, 08 | Simulate persisted state + stale FUSE mountpoint across daemon cold boot; assert clean remount and zero duplicate uploads. |
| `TS-09` | **Disk full (`ENOSPC`)** | L4 | Stage 04, 06 | Mount small size-limited filesystem (`tmpfs` or loopback image) for staging/cache; trigger download/sync; assert clean pause, zero SQLite corruption, zero truncated target files. |
| `TS-10` | **Expired & revoked credentials (including Testing-mode 7-day expiry)** | L3 | Stage 02, 04 | Mock `401 Unauthorized` & `invalid_grant`; assert single serialized refresh (no refresh storm) and clean re-auth state transition on revocation without wiping local files. |
| `TS-11` | **API rate limits & daily quotas** (`403`/`429`, 750 GB/day) | L3 | Stage 04 | Mock burst of `429` with `Retry-After` and `userRateLimitExceeded`; assert adaptive pacer backoff with jitter and graceful queue pause on upload ceiling. |
| `TS-12` | **Mass deletions** | L2, L3 | Stage 05 | Delete >50 files remotely or locally in one burst; assert Mass-Deletion Safety Gate blocks propagation until explicit confirmation. |
| `TS-13` | **Cache corruption & orphan blob/missing dirty blob recovery** | L4 | Stage 06, 07 | Flip bytes in clean and dirty cached blobs, delete a `dirty=1` physical blob, and drop an untracked orphan blob in `blobs/`; assert clean blobs self-heal, missing/corrupt dirty blobs halt upload & alert user, and orphans quarantine safely. |
| `TS-14` | **Concurrent operations** (parallel GUI ops, FUSE reads/writes, sync cycle) | L3, L4, L5 | Stage 05, 07 | Multi-threaded stress harness executing simultaneous reads, writes, renames, and `changes.list` ingestion; assert zero deadlocks, zero races, valid checksums. |
| `TS-15` | **System suspend & resume** | L4 | Stage 07, 08 | Emit synthetic `PrepareForSleep(true)` / `PrepareForSleep(false)` D-Bus signals; assert clean transfer suspension and immediate delta poll upon wake. |
| `TS-16` | **Multi-account isolation** | L3, L4 | Stage 02, 05, 07 | Run 2–3 mock accounts concurrently with colliding filenames and tokens; assert zero cross-account file/metadata/token/mount leakage. |

---

## 3. Core Sync Invariant Properties (`proptest` Oracle)

Every property test run on the 3-way sync reconciler asserts four unbreakable mathematical invariants:
1. **No Unsynced Local Data Loss:** For any locally modified file not yet acknowledged by the server, after any sequence of remote changes, deletions, or crashes, the exact SHA-256 content of that local edit MUST exist either at its original path or in a preserved conflict copy.
2. **Idempotence:** Running reconciliation twice with no external mutations produces zero additional operations on the second pass.
3. **Convergence:** In the absence of unresolved conflicts or ongoing mutations, local mirror state and remote state converge to identical `(file_id, content_sha256, tree_structure)` tuples.
4. **Containment:** Every materialized local filesystem path resolves strictly inside its configured `sync_root` canonical prefix.

---

## 4. Fake Google Drive v3 Server (`tests/fake_drive`)

Starting in Stage 03/04, we will maintain an in-process Rust `wiremock`/Axum **Fake Google Drive v3 Server** inside `tests/` supporting:
- Stateful in-memory file/folder/shortcut/Shared Drive graph with `fileId`, `headRevisionId`, `md5Checksum`, `sha256Checksum`, duplicate names, and Trash.
- Monotonic `changes.list` page tokens per drive.
- Authentic Resumable Upload state machine (`Location`, 256 KiB alignment enforcement, `308 Resume Incomplete`, `Range` offsets, session expiry).
- Deterministic fault-injection knobs (inject `401`, `403 rateLimitExceeded`, `429 Retry-After`, `503`, mid-body TCP RST, final-chunk dropped response, silent concurrent revision bump between pre-flight check and `files.update` to test TOCTOU revision-lineage recovery, and `files.export` 10 MiB failure + `exportLinks` error/HTML-redirect response to verify graceful browser fallback).

This enables 95%+ of integration, chaos, and FUSE tests to run offline, deterministically, and rapidly in GitHub Actions without touching live Google quotas.

---

## 5. CI Quality Gates (GitHub Actions)

Every pull request must pass:
1. `cargo fmt --all -- --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace` (L1, L2, L3, L4)
4. `cargo audit` & `cargo deny check` (advisories, licenses, bans)
5. Fedora container build check (verifying native Fedora compilation & system headers)
6. FUSE integration suite (where `/dev/fuse` is available; mandatory pre-merge validation on Fedora host).
