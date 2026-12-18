# FUSE3 Virtual Filesystem Architecture (`crates/filesystem`)

[Português (Brasil)](../pt-BR/architecture/FUSE_FILESYSTEM.md)

**Status:** Stage 07 — Progressive Rollout (Phase 07a RO `T7.1`–`T7.2` -> Recovery `T7.4` -> Phase 07b RW `T7.3`)  
**Scope:** `VFS-01`, `VFS-02`, `VFS-03`, `VFS-04`, `VFS-07`, `VFS-08`, `VFS-09`, `LNX-06`, `T-D05`, `T-E03`, `PERF-07`, `B-07`, `TS-02`, `TS-03`, `TS-08`, `TS-14`, `TS-15`.

---

## 1. Phase 07a — Unprivileged FUSE3 Mount & Metadata Engine (`T7.1`)

- **Unprivileged Execution (Zero Root):** Uses pure-Rust `fuser 0.20` (`default-features = false`, zero C `libfuse3-devel` header dependency) talking directly to `/dev/fuse` and `/usr/bin/fusermount3`.
- **Security & Isolation (`T-I04`, `T-T02`):**
  - Every account mounts to its own isolated `0700` mountpoint (`~/Google Drive/<account>/`, symlink targets rejected).
  - Strictly enforces `SessionACL::Owner` (**never** passes `allow_other` by default), `MountOption::NoDev`, `MountOption::NoSuid`, `MountOption::AutoUnmount`, and `MountOption::RO` in Phase 07a.
- **Virtual Directory Hierarchy (`LNX-06`):**
  ```text
  ~/Google Drive/<account>/
  ├── My Drive/
  ├── Shared Drives/
  │   └── <Shared Drive Name>/
  └── Shared with me/        # Optional via config.fuse.show_shared_with_me
  ```
- **Persistent Inodes & Duplicate Disambiguation (`fuse_inodes`, `TS-04`):**
  - Reserved synthetic inodes: `1` (root), `2` (`My Drive`), `3` (`Shared Drives`), `4` (`Shared with me`).
  - Dynamic cloud nodes start at `ino >= 100` persisted durably in SQLite `fuse_inodes(ino, file_id, parent_ino, entry_name, generation)`.
  - Duplicate sibling filenames are deterministically disambiguated via `<stem> (id-<short>).<ext>`.
- **Threading & Non-Blocking Architecture (`T-D05`):**
  - `fuser` runs on a dedicated OS worker pool (`n_threads = 4`, `clone_fd = true`), completely decoupled from the Tokio executor.
  - Cache-miss metadata refreshes and cloud I/O cross `FuseAsyncBridge` (bounded `mpsc::channel(128)` with strict per-request timeout `ETIMEDOUT`) so kernel FUSE threads never starve Tokio and network stalls never freeze Nautilus, Dolphin, or Thunar.
- **IPC, CLI & GUI Control:**
  - `org.clonedrive.Fuse1` (`/org/clonedrive/Fuse`, `IPC_SCHEMA_VERSION = 7`): `MountDrive`, `UnmountDrive`, `ListMounts`, and reactive `FuseMountsChanged` signal.
  - CLI: `clonedrive-cli fuse mount|unmount|status --json`.
  - GUI: Settings -> **Virtual Drive (FUSE3)** card with Mount/Unmount controls and status badges.

---

## 2. Phase 07a — On-Demand HTTP Range Streaming & Workspace Stubs (`T7.2`)

- **Sparse Range Reader (`crates/filesystem/src/reader.rs`, `VFS-03` closed):**
  - Every opened binary file allocates a sparse backing blob (`allocate_sparse_blob`, 0 upfront physical blocks) in the isolated per-account `0700` blobs directory and tracks hydrated 256 KiB blocks via `SparseHydrationMap` persisted in `cache_entries.hydrated_bitmap`.
  - Missing byte ranges are fetched on demand through `DriveClient::fetch_bounded_range_bytes` (`Range: bytes=start-end`) over `FuseAsyncBridge` with bounded timeouts (`ETIMEDOUT` mapped cleanly by VFS so file managers never hang).
  - **Adaptive Prefetch Window:** Starts at `1 MiB` (`INITIAL_PREFETCH_BYTES`), doubles on consecutive sequential reads (`1 -> 2 -> 4 -> 8 -> 16 -> 32 MiB`, `MAX_PREFETCH_BYTES`), and resets immediately to `1 MiB` on any random seek.
  - **LRU Open-Handle Guard (`T6.2` + `T7.2`):** `open()` acquires an `ActiveHandleGuard` in the shared `ActiveHandleRegistry` (released in `release()`), preventing two-phase LRU eviction from ever unlinking an actively open FUSE blob while enforcing `CacheEvictionPolicy` (`PERF-09 <= 105%`) before new hydration writes.
  - **Empirical `B-07` Verification (Fedora 45 Btrfs, live FUSE3):** Streaming a 500 MiB virtual file with random seeks to offsets `0`, `250 MiB`, `499 MiB` and sequential reading at `100 MiB` completed in **60 ms**, emitted exact adaptive HTTP `Range` chunks `[1 MiB, 1 MiB, 1 MiB, 1 MiB, 2 MiB, 4 MiB]`, kept physical disk allocation `< 32 MiB`, and blocked aggressive LRU eviction while open.
- **Safe Read-Only Google Workspace Stubs (`crates/filesystem/src/stubs.rs`, `VFS-07`, `T-E03`):**
  - Native Google Workspace MIME types render as deterministic read-only JSON stubs (`.gdoc`, `.gsheet`, `.gslides`, `.gdraw`, `.gform`, `0o400` permissions) with exact `getattr.size == read().len()` and **zero** `alt=media` requests.
  - Every `webViewLink` and parsed stub URL is strictly validated with `clonedrive_core::validate_drive_web_url` (`https://docs.google.com/...` or `https://drive.google.com/...` only); malicious `javascript:`, `file://`, `http://`, shell-metacharacter, or untrusted-host links are rejected (`T-E03`), and browser launches use `open::that_detached` without invoking a shell.

---

## 3. Stale Mount (`ENOTCONN`), Crash & Suspend/Resume Recovery (`T7.4`)

- **Managed Stale-Mount Recovery (`crates/filesystem/src/recovery.rs`, `VFS-09`, `TS-08`, `T-D05`):**
  - Strictly enforces `is_managed_mountpoint(mountpoint, managed_root)` before any recovery command, rejecting `/`, `/home`, `managed_root` itself, `..` traversals, or any arbitrary path outside CloneDrive's managed mount directory so `fusermount3 -uz` can **never** target user or system directories.
  - Detects crashed/stale mounts via both `ENOTCONN` (`Transport endpoint is not connected`) on `symlink_metadata` and `/proc/self/mountinfo` (`fstype == "fuse.clonedrive"`, unescaping `\040` spaces).
  - Runs automatically on daemon startup (`FuseService::recover_stale_mounts_on_boot`) and immediately prior to `mount_drive`, re-ensuring strict `0700` mountpoint ownership before remounting.
  - Graceful daemon shutdown (`SIGINT`/`SIGTERM`) cleanly unmounts all active sessions via `BackgroundSession::umount_and_join`.
- **Suspend / Resume Handling (`crates/daemon/src/lifecycle.rs`, `VFS-09`, `TS-15`):**
  - `SystemLifecycleCoordinator` subscribes to system D-Bus `org.freedesktop.login1.Manager::PrepareForSleep(bool)` (degrading gracefully in minimal/container environments).
  - On `PrepareForSleep(true)`: marks `TransferEngine::set_system_suspended(true)` and runs passive SQLite WAL checkpoints (`PRAGMA wal_checkpoint(PASSIVE)`) across all active accounts.
  - On `PrepareForSleep(false)`: clears suspended state, wakes transfer queues, and executes an immediate incremental `changes.list` poll across every account's `My Drive` and Shared Drives so cloud edits made while sleeping appear immediately.

---

## 4. Phase 07b — `VFS-08` Investigation & Safe Async Write-Back (`T7.3`)

Unlocked after Phase 07a (`T7.1`, `T7.2`) and Recovery (`T7.4`) passed all live Fedora 45 FUSE3 gates (`VFS-04`, `VFS-08`, `T-T03`, `T-D05`, `TS-14`).

### 4.1. Empirical `VFS-08` POSIX Semantics Investigation (Closed)

1. **`unlink`-while-open:** When `unlink(parent, name)` targets an inode with active open handles (`SparseRangeReader::has_open_handles`), CloneDrive immediately detaches its `fuse_inodes` directory entry, pins the OS backing file descriptor on every open handle, and records a `PendingUnlink { trash_on_release: true }`. Active readers/writers continue executing `read`/`write`/`fstat` seamlessly until the final `release()` moves the cloud item to Drive Trash (`trashed = true`, never `files.delete`).
2. **Editor Safe-Save (`rename` temp over open existing file — LibreOffice / Vim / VS Code):**
   - **Kernel VFS Dcache Finding (Observed live on Fedora 45 Linux kernel FUSE):** On `rename(src_dentry, dst_dentry)`, the Linux VFS binds the destination dentry name to **`src_ino`** and evicts `dst_ino` from dcache. Deleting `src_ino` would cause subsequent `open(dst_name)` within `metadata_ttl` to hit a stale `ENOENT`.
   - **Solution Implemented (`perform_safe_save_replace`):** CloneDrive pins existing open handles on `dst_ino` as a read-only snapshot (`PendingUnlink { trash_on_release: false }`), atomically stages `src` bytes via same-directory `.part` + `fsync` + `rename` onto `dst`'s blob path, deletes `dst_ino` from `fuse_inodes`, and **rebinds `src_ino` to `(file_id = dst_fid, parent_ino, dst_name)`**. Result: existing readers continue reading v1 cleanly without torn reads, new opens read v2 immediately with zero `ENOENT`, and async write-back updates the **original Google Drive `file_id`**, preserving 100% of cloud revision lineage.
3. **Multi-Threaded Concurrency (`TS-14`):** Per-`file_id` I/O locks serialize mutations to the same backing blob while allowing unrelated files to stream and stage in parallel across the 4-thread `fuser` OS worker pool without deadlocks or Tokio starvation.

### 4.2. Safe Staged Write-Back & Conflict / Deletion Defenses

- **Native-Speed Local Writes (`crates/filesystem/src/writer.rs`):** `create`, `open(RW)`, `write`, and `setattr(truncate)` mutate isolated `0600` local blobs in `blobs_dir` marked `dirty = 1` (strictly protected from two-phase LRU eviction until verified upload completes). Zero cloud network calls block `write()`.
- **Debounced Coalesced Upload:** `release()` / `fsync()` schedule a debounced async upload (`DEFAULT_WRITEBACK_DEBOUNCE = 3s`, flushed synchronously on `destroy()`/unmount) via 256 KiB aligned resumable sessions (`upload_dirty_inode`), rebinding provisional `local_*` inodes to their permanent cloud `file_id` while preserving `ino`.
- **Two-Stage TOCTOU Conflict Defense (`AGENTS.md` §3.7, `T-T03`, `TS-05`):** Before updating an existing cloud `file_id`, `upload_dirty_inode` checks live `headRevisionId` against `dirty_base_rev` (uploading a sibling `(conflict fuse-...)` copy + recording `ConflictRecord` & `sync_audit_log` on divergence), and after upload inspects `revisions.list` via `find_intervening_revisions` (calling `keepForever=true` and preserving intervening versions on mid-upload races).
- **Trash-Only Deletes & Mass-Deletion Circuit Breaker (`AGENTS.md` §3.10–3.11, `T-D01`):** `unlink` and `rmdir` strictly call `DriveClient::trash_file` (`trashed = true`), NEVER `files.delete`, and enforce `FuseMassDeletionGuard` (`> 50` files or `> 20%` tracked items) recording a durable `MassDeletionGateRecord` and refusing further deletions with `EACCES` until confirmed.
- **Google Workspace Stub Protection:** `.gdoc`/`.gsheet`/`.gslides`/`.gdraw`/`.gform` stubs remain strictly read-only (`0o400`, `EROFS` on write/truncate/open-RW) even on RW mounts.
