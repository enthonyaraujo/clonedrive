# Transfer Engine Architecture (`clonedrive-transfer-engine`)

[Português (Brasil)](../pt-BR/architecture/TRANSFER_ENGINE.md)

**Stage:** 04 — Persistent Transfer Engine (`T4.1`–`T4.3`)  
**Date:** 2026-12-10  
**Crates:** `clonedrive-transfer-engine`, `clonedrive-drive-api`, `clonedrive-storage`  
**Security Invariant:** `#![forbid(unsafe_code)]`, zero whole-file RAM buffering, zero secrets logged or exposed over IPC.

---

## 1. Overview & Design Goals

The persistent transfer engine guarantees **integrity over raw speed** for all Google Drive binary uploads, downloads, and exports on Linux:

1. **Crash-safe durable queue (`XFER-04`, `TS-07`, `PERF-10`):** Every queued, active, paused, or failed job is persisted in per-account SQLite WAL (`transfer_jobs`, schema migration v3) under `PRAGMA synchronous = FULL` on state transitions.
2. **4-phase atomic disk staging (`T-T04`, `T-D04`, `TS-07`, `TS-09`):** Downloads never overwrite destination files directly. Data streams into a same-filesystem `.part` file (`0600`), computes streaming dual SHA-256 + MD5 digests, verifies checksums, `fsync`s the file, atomically `rename`s into place, `fsync`s the parent directory, and commits the SQLite journal row.
3. **Constant-memory multi-GiB streaming (`TS-01`):** Both uploads and downloads operate strictly in fixed-size chunks (default 8 MiB upload chunks aligned to Google Drive's 256 KiB boundary; streaming HTTP body chunks for downloads). Measured RSS growth on a **2 GiB** upload + **2 GiB** download is `<= 36 MiB` / `0 MiB`.
4. **Resumable recovery across network drops (`XFER-02`, `XFER-03`, `XFER-09`, `TS-06`):**
   - Uploads persist `resumable_session_uri` + byte offset after every chunk, probe `Content-Range: bytes */<total>` (`308 Resume Incomplete`) after TCP drops, and cleanly restart on `404`/`410 Gone` expired sessions.
   - Downloads resume from the existing `.part` byte offset via HTTP `Range: bytes=<offset>-` (`206 Partial Content`).
   - Reactive Linux `org.freedesktop.NetworkManager` D-Bus monitoring pauses open jobs when offline and resumes cleanly when connectivity returns.
5. **Adaptive API pacing & quota defense (`XFER-07`, `T-D03`, `TS-11`):** Per-account `AdaptivePacer` combines baseline request spacing, truncated exponential backoff with full jitter, `Retry-After` honoring, account-wide back-pressure windows, and immediate queue pause (without retry storms) on Google Drive's `~750 GB/day` upload quota limit.

---

## 2. Durable Persistence & Crash Recovery (`T4.1`)

### 2.1. Per-Account `transfer_jobs` Table (Migration v3)

Stored inside each account's isolated SQLite WAL database (`$XDG_STATE_HOME/clonedrive/accounts/<account_id>/state.sqlite3`, directory mode `0700`):

- Identity & payload: `job_id`, `direction` (`upload` | `download` | `export`), `file_id`, `local_path`, `remote_parent_id`, `remote_name`, `mime_type`, `is_workspace_doc`, `acknowledge_abuse`.
- Progress & resumability: `total_bytes`, `transferred_bytes`, `chunk_size`, `resumable_session_uri`.
- Verification: `expected_sha256`, `expected_md5`.
- Scheduling & retry: `priority` (`FuseOnDemand=40 > Interactive=30 > MirrorSync=20 > OfflinePin=10`), `state` (`queued` | `active` | `paused` | `failed` | `completed` | `cancelled`), `attempt_count`, `next_retry_at`, `last_error`, `created_at`, `updated_at`.

### 2.2. Boot Recovery (`recover_transfer_queue_on_boot`)

On daemon startup (`AccountRuntime::open`):
1. `recover_storage_state()` replays/rolls back incomplete 4-phase `storage_journal` rows idempotently:
   - `Preparing` -> remove incomplete `.part` and delete journal row.
   - `Staged` -> if `.part` exists and matches `expected_sha256` (when present), replay atomic `rename` + `fsync(parent_dir)` and mark committed; otherwise discard corrupt `.part`.
   - `Committed` -> clean up stale `.part` if present and remove journal row.
2. `recover_interrupted_transfer_jobs()` resets any `active` rows left behind by `SIGKILL` / power loss back to `queued` while preserving `resumable_session_uri` and `transferred_bytes`.
3. Verified benchmark (`PERF-10`): recovering 100 interrupted active jobs + storage journal runs in well under `<= 3.0 s`.

### 2.3. Checksum Verification & Quarantine (`XFER-08`)

- `StreamingDualHasher` computes `SHA-256` and `MD5` in a single streaming pass (`O(1)` memory).
- Binary files use `ChecksumExpectation::Binary { expected_sha256, expected_md5 }`. Any mismatch moves the `.part` file into the account's isolated `0700` quarantine directory, keeps the original target file untouched, deletes the journal row, and marks the transfer `failed` with `TransferError::ChecksumMismatch`.
- Google Workspace native documents have no server-side binary checksum; callers must opt into `ChecksumExpectation::WorkspaceNoServerChecksum` explicitly (never silently skipped for binary blobs).

### 2.4. Disk Full (`ENOSPC`) Safety (`TS-09`, `T-D04`)

Any `ENOSPC` / `StorageFull` write or `fsync` failure immediately aborts the partial `.part` file, invokes `pause_all_open_transfers("ENOSPC: local disk full")` under a durable transaction, preserves existing destination files, and leaves SQLite `PRAGMA integrity_check = ok`.

---

## 3. Resumable Transport, Concurrency & Bandwidth (`T4.2`)

### 3.1. Concurrency & Priority Lanes (`XFER-01`)

The engine measures bytes delivered per account in three-second windows. Under sustained load it probes a neighboring concurrency level, restores the previous budget when throughput suffers, and expires the estimate after 15 seconds without samples. Existing bandwidth limits, account and global semaphores, Linux pressure signals and Drive backoff take precedence. No background sampler runs at idle.

The queue and direct downloads check ownership under the same account database lock. A queued, active or paused download reserves its destination. The mirror skips a reserved download and reconciles again later. The staging file lock remains the final protection against concurrent writes.

For Drive binaries without SHA-256, the mirror binds a verified MD5 to the remote revision and size and retains the independently computed local SHA-256. Older records can be upgraded by hashing the guarded local descriptor once. A mismatch or unknown revision prevents reuse. Files with available SHA-256 continue through the normal comparison.

Transfer rates use a rolling two-second window. During steady progress the daemon sends only the active rows with indexed queue counts. State transitions refresh the full list. The GUI preserves history across partial signals and requests a fresh snapshot if the active identities or queue counts disagree.

- **Global concurrency cap:** `TransferEngine::global_semaphore` (default `8`, configurable via `TransferConfig::global_concurrency`).
- **Per-account concurrency cap:** `AccountTransferContext::account_semaphore` (default `8`, configurable via `TransferConfig::per_account_concurrency`).
- **Strict priority draining:** `claim_next_queued_job` keeps the following priority lanes in descending order. Inside a lane, jobs aged 30 seconds take precedence, then downloads up to 1 MiB, with FIFO ordering within each group.
  `FuseOnDemand (40) > Interactive (30) > MirrorSync (20) > OfflinePin (10)`.

### 3.2. Streaming Resumable Upload (`XFER-02`)

1. `POST /upload/drive/v3/files?uploadType=resumable` (or `PATCH /upload/drive/v3/files/{id}?uploadType=resumable` for updates) with `X-Upload-Content-Type` and `X-Upload-Content-Length`.
2. Chunk size is aligned to multiples of `262,144` bytes (`256 KiB`; default `8 MiB`). Only the final chunk may be smaller.
3. Each chunk is read directly from disk at `offset` (`read_file_slice`), throttled through `BandwidthLimiter`, paced through `AdaptivePacer`, and sent with `Content-Range: bytes <start>-<end>/<total>`.
4. On `308 Resume Incomplete`, `Range: bytes=0-<last>` advances `offset` and persists progress to SQLite.
5. On TCP drop / transport error (`TS-06`), the engine backs off via `AdaptivePacer` and probes `PUT <session_uri>` with `Content-Range: bytes */<total>` and empty body to resume from the exact committed server offset.
6. On `404 Not Found` or `410 Gone`, the expired session URI is cleared and a fresh resumable upload session starts cleanly from byte `0`.

### 3.3. Streaming HTTP `Range` Download (`XFER-03`)

1. Opens or resumes `AtomicStagingWriter::open_or_resume`, re-hashing any retained `.part` prefix so `offset` and dual hashers remain exact.
2. Issues `GET /drive/v3/files/{id}?alt=media&supportsAllDrives=true` with `Range: bytes=<offset>-` when `offset > 0` (`206 Partial Content`).
3. Streams response chunks through `BandwidthLimiter` into `.part`. On mid-stream TCP drop (`TS-06`), flushes `.part`, updates SQLite progress, backs off via `AdaptivePacer`, and resumes from the new `offset`.
4. Finalizes via 4-phase atomic commit (`fsync` -> checksum check -> `staged` -> `rename` -> `fsync(dir)` -> SQLite commit).

For binary files with a SHA-256 and at least 16 MiB, an ordered queue starts with up to three HTTP ranges and can expand to eight within available permits. Each request uses the account pacer and the shared HTTP client. The range size is 8 MiB through 24 MiB and 4 MiB above that. The next blocks can arrive while the current block is written and hashed on a blocking worker. Only a contiguous prefix reaches the staging file. Cancellation aborts speculative reads. Failed or malformed ranges cannot advance the prefix.

The controller samples Linux CPU, I/O and memory pressure on demand at most once per second. It backs off when the writer falls behind, the server rate limits requests or the connection is better served by one stream. The HTTP client negotiates HTTP/2 where supported, with adaptive flow control and a bounded idle pool. Explicit HTTP/1 fallback stays available.

Mirror scheduling observes action barriers. The incremental Changes cache is read with one ordered query per drive snapshot. A cache miss on the local side hashes the guarded file descriptor using up to two concurrent workers per scan. An inode, device, size or timestamp mismatch invalidates the scan before planning.

### 3.4. Live Token-Bucket Bandwidth Limiter (`XFER-06`)

`BandwidthLimiter` stores live upload and download ceilings (`AtomicU64` KiB/s; `0` = unlimited) and paces chunk writes/reads cooperatively using `tokio::time::sleep` wrapped in `tokio::select!` with the job's `CancellationToken` so limits take effect immediately and cancellations wake without waiting for token refill.

### 3.5. Adaptive Pacer & 750 GB/day Upload Circuit Breaker (`XFER-07`, `T-D03`, `TS-11`)

`AdaptivePacer` (per-account isolated) enforces:
- Minimum baseline spacing between API calls (`min_spacing`).
- Truncated exponential backoff (`base * 2^attempt` capped at `max_backoff`) with full random jitter for `429`, `403` (`rateLimitExceeded` / `userRateLimitExceeded`), `500`/`502`/`503`/`504`, and transient transport errors.
- Explicit `Retry-After` header honoring when provided by Google Drive.
- Account-wide back-pressure deadline (`backpressure_until`) shared across all concurrent transfers on the affected account.
- **~750 GB/day upload quota detection:** `403` reasons `userRateLimitExceeded` / `dailyLimitExceeded` / `storageQuotaExceeded` carrying Google's daily upload limit markers immediately return `RetryDecision::DailyUploadLimitReached`, pausing the entire account upload queue cleanly (`pause_all_open_transfers`) with zero retry storms.

### 3.6. Reactive `NetworkManager` Integration (`XFER-09`)

`NetworkMonitor::spawn_system()` subscribes to system D-Bus `org.freedesktop.NetworkManager` (`State` property and `StateChanged` signal), mapping `NM_STATE_CONNECTED_SITE (60)` / `NM_STATE_CONNECTED_GLOBAL (70)` to `Online` and lower states to `Offline` (gracefully defaulting to `Online` if `NetworkManager` is absent). When offline, active/queued transfers pause cleanly with reason `"Network offline (NetworkManager)"` and resume without duplicating data once connectivity returns.

---

## 4. Controlled `H-02` Experiment: HTTP/2 vs HTTP/1.1 (`T4.2`)

Per hypothesis **`H-02`** (`docs/architecture/TECH_STACK.md`), HTTP/2 stream flow-control windows in some TLS/HTTP stacks can occasionally cap throughput on large resumable uploads compared to HTTP/1.1. To ensure we can diagnose and tune this empirically, `DriveClient::with_http1_option(endpoints, token_provider, force_http1)` exposes an explicit transport toggle backed by `TransferConfig::force_http1_uploads` (default `false` — auto ALPN HTTP/2 with HTTP/1.1 fallback).

### Recorded Loopback Harness Benchmark (`t42_resumable_pacer::h02_http2_vs_http1_controlled_experiment`)

- **Host:** Fedora Linux 45 (x86_64), Rust 1.95+, `reqwest 0.13` (`rustls`, `http2`), `opt-level = 3` on `sha2`/`md-5`
- **Workload:** 32 MiB resumable upload in 4 × 8 MiB aligned chunks against `fake_drive` over loopback TCP

| Transport Mode (`force_http1`) | Total Time (32 MiB) | Measured Throughput | Notes |
|---|---:|---:|---|
| `http2_auto` (`false`, default) | `170.53 ms` | `187.6 MiB/s` | Default ALPN negotiation; shares connections cleanly for multiplexed metadata + transfers |
| `http1_only` (`true`, opt-in) | `131.03 ms` | `244.2 MiB/s` | `+30.2%` higher loopback bulk throughput on single-stream 8 MiB chunks; zero HTTP/2 framing overhead |

### Decision (`H-02`)
1. Keep **auto ALPN (`force_http1_uploads = false`)** as the default for general metadata + mixed traffic, matching Google Drive's standard multiplexed endpoint behavior.
2. Retain **`TransferConfig::force_http1_uploads = true`** as a supported configuration knob for Stage 09 real-WAN benchmarks (`PERF-07` vs Rclone on live Google Drive endpoints), where real RTT × BDP flow-control effects can be measured directly against `www.googleapis.com`.

---

## 5. Verification Matrix (Stage 04)

| Scenario / Requirement | Test Module | Verified Result |
|---|---|---|
| `TS-01` (0 B, 1 B, 4 KiB, 256 KiB-1, 5 MiB, **2 GiB** flat RSS) | `crates/transfer-engine/tests/t42_resumable_pacer.rs` | PASS — exact SHA-256 & MD5; 2 GiB upload RSS delta `22–36 MiB`, 2 GiB download RSS delta `0 MiB` |
| `TS-06` (mid-chunk TCP drop `308`, `410 Gone` restart, Range `206` drop, NetworkManager offline) | `crates/transfer-engine/tests/t42_resumable_pacer.rs` | PASS — exact byte & checksum recovery across all 4 failure modes |
| `TS-07` (pre-rename & post-rename crash replay, `PERF-10` 100 jobs) | `crates/transfer-engine/tests/t41_persistence_integrity.rs` | PASS — idempotent recovery in `<= 3s` |
| `TS-09` (`ENOSPC` queue pause & SQLite integrity) | `crates/transfer-engine/tests/t41_persistence_integrity.rs` | PASS — queue paused, target untouched, `PRAGMA integrity_check = ok` |
| `TS-11` (`429` + `403` + `503` storm + `750 GB/day` upload pause) | `crates/transfer-engine/tests/t42_resumable_pacer.rs` | PASS — storm completes with 0 loss; daily limit pauses queue in `<= 2` requests (no storm) |
| `XFER-01/05/06/08` (priority lanes, bandwidth throttling, cancel, quarantine) | `t41_persistence_integrity.rs` & `t42_resumable_pacer.rs` | PASS |
