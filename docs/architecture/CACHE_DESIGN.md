# Bounded Local Cache & Crash-Recovery Design (`crates/storage`)

[Português (Brasil)](../pt-BR/architecture/CACHE_DESIGN.md)

**Status:** Stage 06 (`T6.1` implemented; `T6.2` LRU/sparse & `T6.3` offline pinning follow in Stage 06)  
**Scope:** Formal SQLite WAL <-> physical cache consistency (`T-T04`, `T-T05`, `T-D04`, `SYNC-11`, `VFS-03`, `VFS-05`, `VFS-06`, `PERF-09`, `PERF-10`).

---

## 1. Per-Account Isolated Layout (`0700`)

Every linked Google account owns strictly isolated, owner-only (`0700`) directories resolved via `AppPaths::account_paths(account_id)`:

```text
~/.local/state/clonedrive/accounts/<account-uuid>/
└── state.sqlite (+ -wal / -shm)      # SQLite WAL, foreign_keys=ON, busy_timeout=5000

~/.cache/clonedrive/accounts/<account-uuid>/
├── blobs/                            # Hydrated/dirty content blobs (<safe_file_id>.blob)
├── staging/                          # Same-filesystem atomic `.part` staging (0600)
├── thumbnails/                       # Bounded thumbnail LRU cache (64 MiB / 500 entries)
└── quarantine/                       # Preserved corrupt dirty blobs & unknown orphan blobs
```

Because `staging/` and `blobs/` reside on the same mounted filesystem, POSIX `rename(2)` is strictly atomic (`EXDEV` cannot occur).

---

## 2. Four-Phase `storage_journal` Consistency Protocol (`T6.1`)

All cache blob writes (`write_cache_blob_atomic`) follow four durable phases, with every `storage_journal` and `cache_entries` commit executed under `PRAGMA synchronous = FULL`:

1. **Phase 1 — `PREPARING`:** Insert row `(op_id, op_type, file_id, staging_path, target_path, expected_sha256, state='preparing')` into `storage_journal` before creating any `.part` file.
2. **Phase 2 — `STAGED`:** Stream bytes into `staging/<op_id>.part` (mode `0600`) computing incremental SHA-256, verify against `expected_sha256` (if provided), invoke `file.sync_all()` (`fsync`), and durably update `storage_journal(state='staged', expected_sha256=<actual>)`.
3. **Phase 3 — `COMMITTED`:** Perform atomic `rename(staging_path, target_path)`, invoke `fsync(blobs_dir)`, and in a single `synchronous = FULL` SQLite WAL transaction upsert `cache_entries` and set `storage_journal.state = 'committed'`.
4. **Phase 4 — `CLEANING`:** Delete the completed `storage_journal` row.

### Crash Guarantees Across Every Syscall Boundary (`TS-07`)

| Crash Point (`SIGKILL`) | Disk & SQLite State on Boot | Deterministic Action in `recover_storage_state_full()` |
|---|---|---|
| After Phase 1 (`preparing`), before `.part` write | `storage_journal='preparing'`, no `.part` | Delete journal row; target untouched |
| Mid `.part` write, before `staged` commit | `storage_journal='preparing'`, partial `.part` | Delete unreferenced `.part` + journal row; target untouched |
| After Phase 2 (`staged`), before `rename` | `storage_journal='staged'`, verified `.part` | Verify `.part` SHA-256 -> replay `rename` + `fsync(dir)` + commit `cache_entries` + delete journal row |
| After `rename` + `fsync(dir)`, before Phase 3 WAL commit | `storage_journal='staged'`, `.part` gone, target present | Verify target SHA-256 -> commit `cache_entries` + delete journal row |
| After Phase 3 (`committed`), before Phase 4 | `storage_journal='committed'`, `cache_entries` updated | Delete journal row |
| Mid two-phase `cache_evict` (`evicting=1`) | `storage_journal='cache_evict'` and/or `evicting=1` | Idempotent `unlink(target)` (`ENOENT` ignored) + `fsync(dir)` + delete `cache_entries` & journal rows |

---

## 3. Mandatory Boot-Time Reconciliation (`recover_storage_state_full`)

`AccountRuntime::open` executes `recover_storage_state_full()` on **every daemon boot** strictly before starting sync workers, transfer queues, or FUSE mounts:

1. Replays or rolls back all unfinished `storage_journal` rows (including interrupted `cache_evict`).
2. Finishes any `cache_entries` row still marked `evicting = 1`.
3. Cleans unreferenced `.part` files inside `staging/` while preserving `.part` files owned by open (`queued`/`active`/`paused`) resumable `transfer_jobs`.
4. Audits all `cache_entries` against `blobs/`:
   - **Missing clean blob (`dirty = 0`):** deletes `cache_entries` row for transparent on-demand re-hydration.
   - **Corrupt clean blob (`dirty = 0`, SHA-256 mismatch):** **auto-heals** by removing the corrupt blob (`unlink` + `fsync(dir)`), deleting the DB row, and logging `clean_blob_auto_healed` so the next read re-hydrates from Google Drive.
   - **Missing dirty blob (`dirty = 1`):** **CRITICAL INCIDENT (`T-T05`, `TS-13`)** — NEVER fabricates an empty upload! Records an unresolved `missing_dirty_cache_blob` incident in `conflicts` + `sync_audit_log` and removes broken dirty upload eligibility.
   - **Corrupt dirty blob (`dirty = 1`, SHA-256 mismatch):** moves raw bytes into `quarantine/`, records an unresolved `corrupt_dirty_cache_blob` incident in `conflicts` + `sync_audit_log`, and halts silent upload.
5. Audits physical orphan blobs in `blobs/` absent from `cache_entries`:
   - Matching a known clean SHA-256 in `remote_nodes` or `sync_state` -> safely removed.
   - Unknown/potentially dirty uncommitted bytes -> moved to `quarantine/` with an `orphan_dirty_cache_blob` incident.
6. **Strict Idempotence:** Re-running `recover_storage_state_full()` after completion (or after crashes during recovery) converges cleanly to `RecoveryReport::default()`.

---

## 4. Two-Phase LRU Eviction, Free-Space Guard & Empirical Sparse Study (`T6.2`)

### 4.1. Two-Phase Safe LRU Eviction (`eviction.rs`)
`enforce_cache_bounds()` enforces both the configurable unpinned cache ceiling (`max_cache_bytes`, default 5 GiB) and the minimum free disk space reserve (`min_free_space_bytes`, default 1 GiB, queried safely via Linux `rustix::fs::statvfs`):

1. **Preconditions (Hard Invariants):** Candidates are strictly restricted to `pinned = 0 AND dirty = 0` ordered by `last_accessed_at ASC, file_id ASC`. Before evicting any candidate, `ActiveHandleRegistry::is_open(file_id)` is checked — blobs with open FUSE/reader handles (`refcount > 0`) are **never** evicted.
2. **Phase 1 (Durable Intent):** In a single `synchronous = FULL` transaction, insert `storage_journal(op_type='cache_evict', state='preparing')` and set `cache_entries.evicting = 1`.
3. **Phase 2 (Physical Unlink):** Call `fs::remove_file(blob_path)` (ignoring `ENOENT` for idempotency) followed by `fsync(blobs_dir)`.
4. **Phase 3 (Durable Commit):** In a single `synchronous = FULL` transaction, delete the `cache_entries` row and the `storage_journal` row.
5. **Low-Water Hysteresis & `PERF-09`:** Eviction reclaims down to `85%` of `max_cache_bytes` (default `low_water_percent = 85`), keeping unpinned cache growth strictly within `<= 105%` under continuous read load (`perf09_continuous_read_load_keeps_cache_within_105_percent_and_protects_pinned_dirty_open`).
6. **Pre-`ENOSPC` Safety Guard (`TS-09`, `T-D04`):** If available disk space stays below `min_free_space_bytes` even after evicting every eligible clean unpinned blob, `enforce_cache_bounds()` returns `StorageError::InsufficientDiskSpace` so writes/hydrations pause cleanly before hitting OS `ENOSPC`, without ever touching pinned or dirty blobs.

### 4.2. Sparse Range Tracking (`sparse.rs`)
`SparseHydrationMap` stores a compact self-describing bitset (`GDH1` magic + LE `block_size` + LE `total_size` + 1 bit per block, default 256 KiB granularity) in `cache_entries.hydrated_bitmap`. It supports:
- `missing_ranges(offset, len)` returning coalesced block-aligned byte ranges for on-demand FUSE HTTP `Range` streaming (`Stage 07a`).
- `mark_range_hydrated` / `clear_range_hydrated` synchronized with sparse positional writes (`pwrite` / `FileExt::write_all_at`) and `fallocate(FALLOC_FL_PUNCH_HOLE | FALLOC_FL_KEEP_SIZE)`.
- Transparent fallback (`PunchHoleOutcome::UnsupportedFallback`) when a filesystem returns `EOPNOTSUPP` / `ENOSYS`, falling back cleanly to whole-blob LRU eviction.

### 4.3. Empirical Investigation `H-04` / `VFS-03`: Sparse Files & `FALLOC_FL_PUNCH_HOLE` (Btrfs vs ext4 vs tmpfs)
Executed on **Fedora 45** (`2026-12-10`) using a 16 MiB logical sparse blob, two non-contiguous 2 MiB incompressible extents (at offsets `0` and `8 MiB`, preventing transparent zstd compression distortion), `fsync`, and `FALLOC_FL_PUNCH_HOLE | FALLOC_FL_KEEP_SIZE` on `[0, 2 MiB)`:

| Filesystem (Fedora 45) | Logical Size | Allocated After `truncate` | Allocated After 2×2 MiB Write | `PUNCH_HOLE` Result | Allocated After Punch | Reclaimed | Punched Reads Zeros / Other Extent Intact |
|---|---:|---:|---:|---|---:|---:|---|
| **Btrfs** (`/tmp` on `/dev/dm-0` LUKS) | 16,777,216 B | **0 B** | 4,194,304 B (4.0 MiB) | `0` (OK, 1 extent via `filefrag`) | **2,097,152 B** | **2,097,152 B (100%)** | Yes / Yes |
| **ext4** (64 MiB loopback via `mkfs.ext4` + `fuse2fs`) | 16,777,216 B | **0 B** | 4,194,304 B (4.0 MiB) | `0` (OK) | **2,097,152 B** | **2,097,152 B (100%)** | Yes / Yes |
| **tmpfs** (`/dev/shm`) | 16,777,216 B | **0 B** | 4,194,304 B (4.0 MiB) | `0` (OK) | **2,097,152 B** | **2,097,152 B (100%)** | Yes / Yes |

**Decision (`VFS-03` resolved -> `Viable via Local Implementation`):**
- Both Fedora's default **Btrfs** and **ext4** allocate 0 physical blocks on sparse `set_len`, allocate exact extents on random-access positional writes, and reclaim 100% of punched 2 MiB blocks immediately via `FALLOC_FL_PUNCH_HOLE | FALLOC_FL_KEEP_SIZE` while preserving logical file length and adjacent extents.
- `SparseHydrationMap` + `allocate_sparse_blob` + `punch_hole_range` (with automatic `EOPNOTSUPP` fallback to whole-blob LRU) is validated and production-ready for Stage 07a FUSE3 streaming.

---

## 5. Selective Offline Pinning (`T6.3`, `VFS-05`)

Selective offline availability is exposed over session D-Bus (`org.clonedrive.Offline1` at `/org/clonedrive/Offline`, `IPC_SCHEMA_VERSION = 6`), native GUI (file Inspector "Available offline" badge + toggle and Settings Cache & Offline card), and CLI (`clonedrive-cli offline pin|unpin|list|cache-stats|refresh|evict --json`):

1. **Recursive Cycle-Safe Pinning:** Pinning a folder walks descendants iteratively with a visited-folder set (`T-D02`), sums uncached bytes, and enforces `check_disk_headroom_for_pin()` against `min_free_space_bytes` (`statvfs`) BEFORE marking entries pinned or enqueuing hydration jobs.
2. **Background Hydration Priority:** Uncached or stale pinned files enqueue durable `transfer_jobs` at `TransferPriority::OfflinePin (10)` (below FUSE on-demand, interactive, and mirror sync). On completion, `TransfersService` commits the verified SHA-256 and full `SparseHydrationMap` into `cache_entries`.
3. **Strict Offline Read & Reconnect Refresh:** `read_offline_verified_path()` performs zero network I/O and validates SHA-256 locally via `verify_clean_blob_or_auto_heal()`. When connectivity returns, `refresh_pinned_items()` detects changed remote checksums/revisions and automatically re-enqueues `OfflinePin` updates.
4. **Non-Destructive Unpin:** Unpinning (`pinned = false`) strictly marks `cache_entries.pinned = 0` so local blobs become eligible for future two-phase LRU eviction — it **never** trashes or deletes files in Google Drive.
