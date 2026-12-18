# Software Architecture — Native Linux Google Drive Client

[Português (Brasil)](../pt-BR/architecture/ARCHITECTURE.md)

**Stage:** 00 — Research & Planning  
**Date:** 2026-12-08  
**Platform:** Linux only (Fedora primary validation target; Wayland & X11)  
**Status:** Draft for Stage 00 Approval

---

## 1. Architectural Principles

1. **Daemon-First Decoupling:** All sync, transfer, API, cache, and FUSE logic lives in a headless user daemon (`clonedrived`). Closing the GUI never interrupts syncing, transfers, or FUSE mounts.
2. **Zero Intermediary Servers:** Direct HTTPS/TLS communication exclusively with official Google OAuth 2.0 and Google Drive API v3 endpoints.
3. **Integrity Over Speed:** ID-anchored state tracking, atomic local writes (`tmp -> fsync -> rename`), SQLite WAL transactions, checksum validation, and non-destructive conflict preservation.
4. **Strict Multi-Account Isolation:** Every account operates with isolated credentials, SQLite database, cache directory, transfer/sync actors, API pacer, and mount point.
5. **Native Efficiency:** Pure Rust (`egui`/`eframe`, Tokio, `fuser`, `zbus`, `rusqlite`) — zero Electron, zero Chromium, zero WebView, and zero continuous-repaint polling when GUI is idle.

---

## 2. High-Level System Architecture

```mermaid
flowchart TB
    subgraph UserSpace["Linux User Session (Unprivileged, No Root)"]
        GUI["clonedrive-gui (egui / eframe)\nWayland & X11 | Reactive UI"]
        CLI["clonedrive-cli (clap)\nAutomation & Diagnostics"]
        FM["Linux File Managers\n(Nautilus, Dolphin, Thunar) & POSIX Apps"]

        subgraph Daemon["clonedrived (systemd --user)"]
            IPC["D-Bus Server (zbus)\norg.clonedrive.Daemon1"]
            TRAY["Optional SNI Tray (ksni)\n& Desktop Notifications"]
            ORCH["Multi-Account Orchestrator"]

            subgraph AccountRuntime["Isolated Per-Account Runtime (× N Accounts)"]
                AUTH["auth\nOAuth 2.0 + PKCE + oo7"]
                API["drive-api\nDrive v3 Client + Adaptive Pacer"]
                SYNC["sync-engine\n3-Way Reconciler + inotify + Changes"]
                XFER["transfer-engine\nPersistent Queue + Resumable Chunks"]
                FS["filesystem\nFUSE3 (fuser) Virtual Drive"]
                STOR["storage\nSQLite WAL + Bounded Content Cache"]
            end
        end

        SECRET["Secret Service (D-Bus)\nGNOME Keyring / KWallet / KeePassXC"]
        LOCALFS["Local Mirror Folders\n(XDG / User Directories)"]
        FUSEDEV["Kernel /dev/fuse\nvia fusermount3"]
    end

    GOOGLE["Google OAuth 2.0 & Drive API v3\n(HTTPS / TLS 1.3)"]

    GUI <-->|"Session D-Bus"| IPC
    CLI <-->|"Session D-Bus"| IPC
    IPC --> ORCH
    ORCH --> AccountRuntime
    AUTH <-->|"D-Bus"| SECRET
    SYNC <-->|"inotify & Atomic I/O"| LOCALFS
    FM <-->|"POSIX Syscalls"| FUSEDEV
    FUSEDEV <--> FS
    FS <--> STOR
    SYNC <--> STOR
    XFER <--> STOR
    SYNC --> XFER
    FS --> XFER
    API <-->|"HTTPS Direct"| GOOGLE
    AUTH <-->|"HTTPS Direct"| GOOGLE
    XFER --> API
    SYNC --> API
```

---

## 3. Cargo Workspace Structure Review & Refinement

### 3.1. Evaluation of Initial 12-Crate Proposal
The initial brief proposed 12 crates: `core`, `auth`, `drive-api`, `sync-engine`, `transfer-engine`, `filesystem`, `cache`, `database`, `daemon`, `ipc`, `desktop`, `cli`.

**Architectural Review Decision (AD-ARCH-01: Merge `database` + `cache` into `storage` -> 11 Crates):**
- Keeping `database` and `cache` as two separate crates creates a tight invariant coupling: evicting a cached blob on disk MUST atomically verify SQLite `pinned` and `dirty` states, and recording a downloaded/staged blob MUST update SQLite metadata in lockstep. Separating them forces awkward cross-crate traits or circular dependencies without meaningful reuse outside storage.
- Merging them into a single cohesive **`storage`** crate (with clean internal modules `db/`, `cache/`, `staging/`, `migrations/`) reduces workspace fragmentation to **11 focused crates** with a strict **Directed Acyclic Graph (DAG)** of dependencies.

### 3.2. Refined Workspace Layout

```text
google-drive-linux/
├── Cargo.toml                  # Workspace manifest & shared dependency versions
├── Cargo.lock
├── deny.toml                   # cargo-deny license/security/ban policy
├── crates/
│   ├── core/                   # Domain types, AccountId, FileId, config, XDG paths, errors, i18n
│   ├── ipc/                    # zbus D-Bus interfaces, DTOs, signals (shared daemon/gui/cli)
│   ├── storage/                # SQLite WAL repositories, schema migrations, content cache, atomic staging
│   ├── auth/                   # OAuth 2.0 + PKCE loopback server, token refresh, oo7 Secret Service
│   ├── drive-api/              # Drive API v3 REST client, adaptive pacer, resumable HTTP transport
│   ├── transfer-engine/        # Persistent transfer queue, concurrency caps, bandwidth limiter, checksums
│   ├── sync-engine/            # 3-way reconciler, inotify watcher, Changes API cursor, conflict policy
│   ├── filesystem/             # FUSE3 (fuser) mount manager, inode table, sparse range reader, write staging
│   ├── daemon/                 # Bin: clonedrived (headless service, D-Bus server, systemd, notifications/tray)
│   ├── desktop/                # Bin: clonedrive-gui (egui/eframe native GUI, pure D-Bus client)
│   └── cli/                    # Bin: clonedrive-cli (clap CLI, D-Bus client + offline diagnostics)
├── assets/                     # Original SVG icons, .desktop files, MIME definitions, translations (en, pt-BR)
├── packaging/                  # systemd --user units, Fedora RPM .spec, DEB, AUR PKGBUILD
├── tests/                      # Cross-crate integration, fault-injection & contract test suites
├── benchmarks/                 # Criterion & system benchmark harnesses
├── docs/
│   ├── architecture/
│   ├── research/
│   ├── audits/
│   └── security/
├── scripts/                    # Dev/CI/packaging helper scripts
├── .github/workflows/          # CI pipelines (fmt, clippy, test, audit, deny, Fedora container build)
├── AGENTS.md
├── README.md
├── CHANGELOG.md
└── LICENSE
```

### 3.3. Crate Dependency DAG (Enforced Boundary Rules)

```mermaid
graph TD
    core["core"]
    ipc["ipc"] --> core
    storage["storage"] --> core
    auth["auth"] --> core
    driveapi["drive-api"] --> core
    driveapi --> auth
    transfer["transfer-engine"] --> core
    transfer --> driveapi
    transfer --> storage
    sync["sync-engine"] --> core
    sync --> driveapi
    sync --> storage
    sync --> transfer
    fs["filesystem"] --> core
    fs --> storage
    fs --> transfer
    fs --> driveapi
    daemon["daemon (bin)"] --> ipc
    daemon --> auth
    daemon --> driveapi
    daemon --> storage
    daemon --> transfer
    daemon --> sync
    daemon --> fs
    desktop["desktop (bin)"] --> core
    desktop --> ipc
    cli["cli (bin)"] --> core
    cli --> ipc
    cli --> storage
```

**Key Invariant:** `desktop` depends **ONLY** on `core` and `ipc`. It has zero compile-time dependency on `drive-api`, `sync-engine`, `transfer-engine`, `filesystem`, or `rusqlite`. This guarantees clean separation of concerns and keeps the GUI binary lean and fast to compile and launch.

---

## 4. Detailed Subsystem Design

### 4.1. Multi-Account Isolation & XDG Directory Layout

Each account is identified by a stable internal UUID (`AccountId`) mapped to the Google `sub` / `permissionId` (never keyed by mutable email address alone).

```text
~/.config/clonedrive/
└── config.toml                          # Global preferences, theme, language, concurrency, mount defaults

~/.local/state/clonedrive/             # Mode 0700 (user-only)
├── accounts.sqlite                      # Account registry & sync-root bindings (no secrets!)
└── accounts/
    └── <account-uuid>/
        ├── state.sqlite                 # Per-account SQLite WAL (remote graph, base state, local index, jobs)
        └── state.sqlite-wal / -shm

~/.cache/clonedrive/                   # Mode 0700 (evictable cache & staging)
└── accounts/
    └── <account-uuid>/
        ├── blobs/                       # Content-addressed / inode-keyed sparse hydrated blobs
        ├── staging/                     # Atomic .part download/write staging (same filesystem as cache)
        └── thumbnails/                  # Bounded LRU thumbnail cache

$XDG_RUNTIME_DIR/clonedrive/           # Mode 0700
└── daemon.lock                          # Single-instance flock guard
```

Credentials (`access_token`, `refresh_token`, BYOC `client_secret`) are **never written to disk in plaintext**; they live exclusively in the system Secret Service (`oo7`) tagged with `app=clonedrive` and `account_id=<account-uuid>`.

### 4.2. Storage & SQLite Data Model (`crates/storage`)

SQLite (`rusqlite` with `bundled` SQLite) runs in `PRAGMA journal_mode = WAL`, `PRAGMA foreign_keys = ON`, `PRAGMA busy_timeout = 5000`, `PRAGMA synchronous = NORMAL` (escalated/checkpointed on critical state transitions).

Core per-account tables:
1. **`remote_nodes`**: `file_id (PK)`, `drive_id`, `parent_id`, `name`, `mime_type`, `size_bytes`, `md5_checksum`, `sha256_checksum`, `head_revision_id`, `version`, `modified_time`, `trashed`, `starred`, `shared_with_me`, `shortcut_target_id`, `capabilities_json`, `export_links_json`, `updated_at`.
2. **`sync_roots`**: `root_id (PK)`, `remote_folder_id`, `local_path`, `mode` (`mirror` | `selective`), `paused`, `exclude_rules_json`.
3. **`sync_state` (3-Way Base Snapshot)**: `node_key (PK)`, `root_id`, `file_id`, `relative_path`, `local_inode`, `local_dev`, `base_local_mtime`, `base_local_size`, `base_local_sha256`, `base_remote_head_rev`, `base_remote_checksum`, `base_remote_name`, `base_remote_parent_id`, `disambiguated_name`, `status` (`synced` | `local_dirty` | `remote_dirty` | `conflict` | `error`).
4. **`change_cursors`**: `drive_id (PK)` (`"my_drive"` or Shared Drive ID), `start_page_token`, `last_poll_at`, `last_full_reconcile_at`.
5. **`transfer_jobs`**: `job_id (PK)`, `direction` (`upload` | `download` | `export`), `file_id`, `local_path`, `total_bytes`, `transferred_bytes`, `chunk_size`, `resumable_session_uri`, `expected_sha256`, `priority`, `state` (`queued` | `active` | `paused` | `failed` | `completed` | `cancelled`), `attempt_count`, `next_retry_at`, `last_error`.
6. **`cache_entries`**: `file_id (PK)`, `blob_path`, `size_bytes`, `hydrated_bitmap` (for sparse range tracking), `pinned` (offline availability), `dirty`, `dirty_base_rev`, `last_accessed_at`, `verified_sha256`.
7. **`conflicts`**: `conflict_id (PK)`, `file_id`, `local_path`, `conflict_copy_path`, `reason`, `detected_at`, `resolved_at`.
8. **`fuse_inodes`**: `ino (PK)`, `file_id (UNIQUE)`, `parent_ino`, `entry_name`, `generation`.
9. **`storage_journal`**: `op_id (PK)`, `op_type` (`download_commit` | `cache_hydrate` | `cache_write_dirty` | `cache_evict` | `mirror_materialize`), `file_id`, `staging_path`, `target_path`, `expected_sha256`, `state` (`preparing` | `staged` | `committed` | `cleaning`), `created_at`, `updated_at`.

### 4.2.1. SQLite <-> Physical Cache Consistency & Crash-Recovery Protocol

Because SQLite metadata and physical files in `blobs/`, `staging/`, and mirror folders live across two persistence domains (WAL database vs. POSIX filesystem), crashes (`SIGKILL`, power loss, `ENOSPC`) can occur between any two syscalls. `crates/storage` enforces a strict, **idempotent write-ahead journal & reconciliation protocol**:

1. **Durability & Filesystem Placement Invariant:**
   - `staging/` MUST reside on the **same mounted filesystem** as `blobs/` (and mirror downloads use a hidden sibling `.clonedrive-part.<op_id>` inside the destination directory) so `rename(2)` is strictly atomic (`EXDEV` impossible).
   - SQLite operates in `WAL` mode (`foreign_keys = ON`, `busy_timeout = 5000`). Normal metadata reads/updates use `synchronous = NORMAL`; **every `storage_journal` state commit and transfer/sync base-state transition runs with `synchronous = FULL` (or explicit `PRAGMA wal_checkpoint(PASSIVE)` boundary)** so acknowledged transitions survive power loss.
2. **Idempotent Write / Materialization Protocol (4 Phases):**
   - **Phase 1 (`PREPARING`):** Insert row in `storage_journal(op_id, ..., state='preparing')` and commit SQLite transaction before creating the staging file.
   - **Phase 2 (`STAGED`):** Stream bytes to `staging_path`, compute incremental SHA-256 (and MD5 when verifying legacy Drive files), verify checksum against expected metadata, call `file.sync_all()` (`fsync`), and update `storage_journal.state = 'staged'`.
   - **Phase 3 (`COMMITTED`):** Perform atomic `rename(staging_path, target_path)`, call `fsync(parent_dir)`, and in a single SQLite transaction update `cache_entries`/`sync_state` (`verified_sha256`, `size_bytes`, `dirty=0`) + mark `storage_journal.state = 'committed'`.
   - **Phase 4 (`CLEANING`):** Delete completed `storage_journal` row (idempotent; re-running Phase 3/4 after a crash right after `rename` sees `target_path` already matching `expected_sha256` and finishes committing cleanly).
3. **Two-Phase Safe Cache Eviction Protocol:**
   - Check preconditions atomically under lock: `pinned == 0`, `dirty == 0`, and `active_fuse_handle_refcount == 0`.
   - Record `storage_journal(op_type='cache_evict', state='preparing')` and mark `cache_entries.evicting = 1` in SQLite.
   - `unlink(blob_path)` (ignoring `ENOENT` for idempotency) -> `fsync(blobs_dir)`.
   - Remove `cache_entries` row and `storage_journal` row in one SQLite transaction. If a crash occurs mid-eviction, startup replay completes the `unlink` and DB cleanup deterministically.
4. **Mandatory Startup Crash-Recovery Reconciler (`recover_storage_state()`):**
   Executed on every daemon boot **before** starting sync workers, transfer queues, or FUSE mounts:
   - **Unfinished `storage_journal` rows:**
     - `preparing`: remove partial `staging_path` (unless linked to a resumable `transfer_job` with valid offset) and delete journal row.
     - `staged`: if `target_path` exists and matches `expected_sha256`, advance to `committed` DB update; else if `staging_path` exists and matches `expected_sha256`, replay `rename` + `fsync(dir)` + DB commit; else safely discard corrupt staging file and requeue transfer.
     - `cache_evict`: finish idempotent `unlink` + SQLite row deletion.
   - **Orphan staging files** (`staging/*` with no active/resumable `transfer_job` and no `staged` journal row): delete safely.
   - **DB `cache_entries` pointing to missing physical blobs:**
     - If `dirty == 0`: clear hydration bitmap / delete `cache_entries` row (will re-hydrate on demand).
     - If `dirty == 1`: **NEVER upload empty bytes or silently drop!** Quarantine entry into `conflicts`/`alerts` as a critical integrity incident requiring user review.
   - **Orphan physical blobs** (`blobs/*` absent from `cache_entries`): compute SHA-256 and cross-check against `sync_state`/`storage_journal`; if unreferenced clean data, remove safely; if unknown/potentially dirty uncommitted write, move to `quarantine/` and notify user.
   - **Checksum verification of `dirty == 1` blobs:** Re-hash dirty cache entries on startup; if corrupted (bit rot / truncated crash write), halt upload of that item and alert user instead of uploading corrupt data to Drive.

### 4.3. Bidirectional Sync Engine (`crates/sync-engine`)

#### 3-Way Reconciliation State Machine
Instead of comparing only `local` vs. `remote` timestamps (which causes silent data loss on clock skew or deletions), the engine compares three states per item: **Base (`B`, last confirmed sync)**, **Local (`L`)**, and **Remote (`R`)**.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Observing: inotify event / poll timer / wake / manual
    Observing --> Reconciling: Debounced local batch + Changes API delta
    Reconciling --> SafetyGate: Planned ops ready
    SafetyGate --> AwaitingConfirmation: Mass delete threshold exceeded
    AwaitingConfirmation --> Executing: User confirms
    AwaitingConfirmation --> Idle: User aborts / restores
    SafetyGate --> Executing: Within safety bounds
    Executing --> Verifying: Transfers & metadata ops complete
    Verifying --> Idle: Checksums & SQLite base state committed
    Executing --> ConflictPreserved: Concurrent L != B and R != B
    ConflictPreserved --> Idle: Conflict copy preserved & user notified
```

#### Core Reconciliation Rules & Non-Atomic `headRevisionId` Protection

> **Critical Concurrency Constraint:** Google Drive API v3 does **not** support server-enforced `If-Match` / conditional writes. Checking `headRevisionId` before calling `files.update` is **non-atomic** (TOCTOU race window between pre-flight check and upload completion). Every local-to-remote update therefore applies a **conservative two-stage verification protocol**:
> 1. **Pre-Flight Check:** Query remote `headRevisionId`, checksum, and `trashed` before uploading. If already diverged from `B`, abort `files.update` immediately, preserve local edit as conflict copy, and pull remote.
> 2. **Post-Upload Revision-Lineage Verification:** Immediately after `files.update` returns `new_head_rev`, inspect `revisions.list` to verify that the predecessor revision of `new_head_rev` equals `B.rev`. If an unseen concurrent remote write $R_{\text{concurrent}}$ landed during the upload window, download $R_{\text{concurrent}}$ via `revisions.get` into a preserved conflict copy (`<stem> (remote concurrent conflict YYYY-MM-DD HH-MM-SS)<ext>`), mark $R_{\text{concurrent}}$ with `keepForever=true` where permitted, record an unresolved conflict, and notify the user.
> 3. **Ambiguous Upload Outcome:** If network failure loses the final `files.update` response and resumable session/revision reconciliation cannot prove exact ownership, **never overwrite in place** — upload the local copy under a conflict-suffixed name and alert the user.

| Base (`B`) | Local (`L`) | Remote (`R`) | Deterministic Action |
|---|---|---|---|
| `B` | `L == B` | `R == B` | No-op |
| `B` | `L != B` (modified) | `R == B` | Pre-flight verify remote `headRevisionId == B.rev` -> upload `L` -> verify returned checksum **AND** post-upload revision lineage (`predecessor == B.rev`) -> update `B` (if concurrent race detected in lineage, preserve $R_{\text{concurrent}}$ as conflict copy & alert user) |
| `B` | `L == B` | `R != B` (modified) | Download `R` via `storage_journal` staging -> verify checksum -> `fsync` + atomic `rename` -> update `B` |
| `B` | `L != B` (modified) | `R != B` (modified) | **CONFLICT:** If `sha256(L) == sha256(R)`, converge cleanly (no duplicate). Otherwise preserve `L` as `<stem> (local conflict YYYY-MM-DD HH-MM-SS)<ext>`, materialize `R`, record in `conflicts` table, notify user. |
| `B` | Deleted locally | `R == B` | Pass through **Mass-Deletion Safety Gate** -> move remote to **Drive Trash** (`trashed=true`) -> remove `B` |
| `B` | Deleted locally | `R != B` (modified) | **Preserve Data:** Restore `R` locally and log conflict notice (never destroy newer remote edits). |
| `B` | `L != B` (modified) | Deleted/Trashed remotely | **Preserve Data:** Keep local modified file, re-upload as new file or mark conflict — NEVER discard unsynced local edits! |
| `None` | Created locally | `None` | Create remote item (`files.create`) -> record `file_id` & `B` |
| `None` | `None` | Created remotely | Materialize locally (with duplicate-name disambiguation if sibling name collides) -> record `B` |
| `B` | Moved/Renamed (same `inode`/`dev` or hash) | `R == B` | `files.update(name, addParents, removeParents)` — zero re-upload! |

#### Mass-Deletion Safety Gate
If any single reconciliation batch plans `> 50` deletions (or `> 20%` of tracked files in a sync root, configurable), execution pauses immediately and emits a high-priority D-Bus alert + desktop notification requiring explicit user approval before propagating deletions.

### 4.4. Transfer Engine (`crates/transfer-engine`)

- **Persistent Queue:** Every upload/download/export is a durable row in `transfer_jobs`. On daemon startup after crash/reboot, `active` jobs transition to `queued` and resume automatically (uploads query `PUT Content-Range: bytes */total` on saved `resumable_session_uri`; downloads resume from existing `.part` byte offset via `Range: bytes=offset-`).
- **Bounded Concurrency & Memory:**
  - Global semaphore (default: 4 concurrent transfers) + per-account semaphore (default: 3).
  - Fixed-size streaming buffers (8 MiB upload chunk buffer, 256 KiB download stream buffer) -> memory stays constant regardless of whether transferring a 10 KB file or a 50 GB archive.
- **Priority Lanes:** Interactive FUSE on-demand reads > user-triggered GUI/CLI actions > background mirror sync > background offline pinning.
- **Bandwidth Throttling:** Optional configurable upload/download KiB/s ceilings enforced via async token-bucket rate limiters (`governor` or lightweight custom limiter).

### 4.5. Virtual Filesystem (`crates/filesystem` — Progressive FUSE3)

Implemented using `fuser` + unprivileged `fusermount3`, mounted by default under `~/Google Drive/<account-label>/` (configurable):

```text
~/Google Drive/<account-label>/
├── My Drive/
├── Shared Drives/
│   └── <Drive Name>/
└── Shared with me/        # Optional / configurable mount visibility
```

- **Threading Model:** `fuser` runs on dedicated OS worker threads so blocking kernel FUSE callbacks never starve the Tokio async runtime; requests bridge asynchronously to `storage` and `transfer-engine` via bounded channels.
- **Phase A — Read-Only Streaming (Stage 07a):**
  - `lookup`, `getattr`, `readdir` served directly from SQLite (`fuse_inodes` + `remote_nodes`), with lazy on-demand `files.list` refresh on cache miss/TTL expiry.
  - `read(offset, size)` checks `cache_entries` sparse hydration bitmap; missing byte ranges trigger prioritized HTTP `Range` chunk fetches (doubling from 1 MiB up to 32 MiB on sequential reads) written into sparse cache blobs.
  - Google Workspace native files expose `.gdoc`/`.gsheet`/`.gslides` (or `.desktop`) read-only stubs launching `webViewLink` via registered MIME/URL handler.
- **Phase B — Safe Write-Back Staging (Stage 07b, unlocked only after Phase A recovery verification):**
  - `open(O_WRONLY|O_RDWR)`, `create`, `write`, `truncate` materialize the file into the local cache blob, mark `dirty = 1` in SQLite, and serve reads/writes locally at native disk speed.
  - On `release`/`fsync` (with configurable debounce window, e.g., 3–5 seconds to coalesce multi-save editor patterns like Vim/LibreOffice atomic rename-on-save), `transfer-engine` uploads the dirty blob using pre-flight `headRevisionId` conflict checks.
  - `unlink` moves remote file to Drive Trash (subject to safety gate).
  - Unpinned clean blobs are evicted LRU when cache approaches user-configured max size; **pinned and dirty blobs are NEVER evicted.**
- **Stale Mount & Suspend Recovery:**
  - On startup, check for dead FUSE mountpoints (`ENOTCONN`), safely invoke `fusermount3 -uz` only on verified owned mountpoints before remounting.
  - Subscribe to `org.freedesktop.login1.Manager::PrepareForSleep`: flush/pause gracefully before suspend, trigger `changes.list` delta sync on resume.

### 4.6. Inter-Process Communication (`crates/ipc` — D-Bus)

- **Bus:** Session D-Bus (`org.clonedrive.Daemon1`), accessible only to the logged-in user UID.
- **Object Paths:**
  - `/org/clonedrive/Daemon` (`org.clonedrive.Daemon1`): daemon status, version, global pause/resume, config reload, account list, initiate OAuth login.
  - `/org/clonedrive/Accounts/<uuid>` (`org.clonedrive.Account1`): quota, sync status, conflicts, FUSE mount/unmount, cloud file operations (`ListChildren`, `Search`, `CreateFolder`, `Rename`, `Move`, `Copy`, `Trash`, `Restore`, `DeletePermanent`, `SetOfflinePin`, `ExportDocument`, `ManagePermissions`).
  - `/org/clonedrive/Transfers` (`org.clonedrive.Transfers1`): queue inspection, pause/resume/cancel job, throttled `TransferProgress` signal (max 10 Hz batched updates).
- **Security Invariant:** D-Bus interfaces NEVER return OAuth tokens, refresh tokens, or client secrets.

### 4.7. Native Desktop GUI & Design System (`crates/desktop` — `egui` / `eframe`)

- **Reactive Zero-Idle Rendering:** `eframe` runs purely on demand; a background Tokio D-Bus listener task receives signals from `clonedrived` and invokes `egui::Context::request_repaint()` **only** when visible state actually changes. Idle CPU/GPU usage targets ~0%.
- **Original Visual Identity:** Clean, modern, utilitarian Linux aesthetic inspired by contemporary native desktop precision (original iconography, clear typographic hierarchy, crisp spacing, subtle surface elevation — never cloning Google's proprietary web/desktop branding or visual assets).
- **Navigation Shell (10 Views):**
  1. **Overview** (storage bars, account health, recent activity, pending conflicts banner)
  2. **My Files** (breadcrumbs, virtualized list/grid toggle, search, sorting, multi-select toolbar, metadata inspector drawer)
  3. **Shared** (`Shared with me` + `Shared Drives` switcher)
  4. **Recents**
  5. **Starred / Favorites**
  6. **Trash** (restore & confirmed permanent deletion)
  7. **Transfers** (active/queued/completed/failed tabs, speed telemetry, pause/cancel)
  8. **Sync** (mirror sync roots, selective folder tree, exclusions, FUSE mount status, conflict resolver)
  9. **Accounts** (add/remove account, BYOC OAuth setup wizard, quota breakdown)
  10. **Settings** (theme Light/Dark/Auto via XDG Settings Portal, language EN / PT-BR, cache limits, bandwidth caps, startup/systemd toggle, diagnostics export)
- **Accessibility & UX:** Keyboard navigation (arrow keys, Enter, Backspace, Ctrl+F, F2 rename, Del trash, Ctrl+Shift+N new folder), clear high-contrast badges for Synced / Syncing / Offline Pinned / Conflict / Error states, and full EN + PT-BR localization via structured translation bundles.
