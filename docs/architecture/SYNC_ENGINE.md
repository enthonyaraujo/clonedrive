# Bidirectional Sync Engine Architecture (`clonedrive-sync-engine`)

[Português (Brasil)](../pt-BR/architecture/SYNC_ENGINE.md)

**Stage:** 05 — Bidirectional Sync Engine (`T5.1`–`T5.4`)  
**Date:** 2026-12-10  
**Crates:** `clonedrive-sync-engine`, `clonedrive-storage`, `clonedrive-drive-api`, `clonedrive-transfer-engine`  
**Security Invariant:** `#![forbid(unsafe_code)]`, `O_NOFOLLOW` symlink-escape prevention, zero silent overwrites, zero unsynced local data loss.

---

## 1. Core Architectural Pillars

1. **ID-Anchored 3-Way Reconciliation (`Base × Local × Remote`, `SYNC-01`):**
   - Every tracked file is anchored to its immutable Google Drive `file_id` in per-account SQLite WAL (`sync_state`).
   - Destructive decisions are **never** made from `mtime` alone; content equality is anchored to streaming `SHA-256` checksums and server `headRevisionId`.
   - Local renames/moves are matched via `(inode, dev)` (falling back to exact `sha256` match) and propagated using metadata-only `PATCH /drive/v3/files/{id}` (`RemoteMoveOrRename`) with **zero media re-upload**.
2. **Local Monitoring, Exclusions & Symlink Containment (`T5.1`, `SYNC-05`, `SYNC-06`, `T-T01`, `T-T02`):**
   - `LocalSyncWatcher` uses Linux `inotify` (`notify 9.0` + `notify-debouncer-full 0.8`) to coalesce Vim, LibreOffice, and VS Code atomic save bursts.
   - `ENOSPC` / `MaxFilesWatch` surfaces an actionable `sysctl -w fs.inotify.max_user_watches=524288` hint and schedules a defensive rescan; `IN_Q_OVERFLOW` (`Flag::Rescan`) schedules a safety reconciliation scan.
   - `ExcludeFilter` applies built-in editor/swap/partial defaults (`4913`, `*.swp`, `.~lock.*#`, `*.clonedrive.part`, `.git/`), custom per-root rules, and `<sync_root>/.clonedriveignore` (supporting comments, directory-only `/`, globs, and `!` negations).
   - `SyncPathGuard` enforces deterministic remote filename sanitization, canonical root containment, iterative (non-recursive) directory traversal supporting 50+ nested levels (`TS-03`), per-segment `symlink_metadata` validation, and kernel-enforced `libc::O_NOFOLLOW` file opening — symlinks pointing outside the sync root (e.g. `/etc/shadow`, `~/.ssh`) are never followed.
3. **Per-Drive Changes API v3 & Adaptive Polling (`T5.2`, `SYNC-03`, `SYNC-04`, `FM-10`, `SYNC-12`):**
   - `DriveChangesPoller` maintains isolated `change_cursors` rows for `"my_drive"` and every enabled Shared Drive (`supportsAllDrives=true`, `includeItemsFromAllDrives=true`, `includeRemoved=true`).
   - Every `changes.list` page commits all `remote_nodes` upserts, `removed=true` deletions, and the updated `startPageToken` inside **one atomic durable WAL transaction (`apply_changes_page_atomic`)** — `startPageToken` never advances before page durability is guaranteed.
   - Properly distinguishes `removed=true` (access revocation / permanent delete) from `file.trashed=true` (Trash metadata preserved).
   - Expired `pageToken` (`410 Gone` / `invalidPageToken`) automatically triggers single-drive `full_reconcile_drive` healing drift without touching other drives.
   - `AdaptivePollScheduler` adapts between `30–60 s` active and `2–5 min` idle intervals with instant wake triggers (network reconnect, system wake, UI focus, manual sync) and periodic full audits (`SYNC-12`). Per `SYNC-04`, push webhooks (`changes.watch`) are intentionally omitted because they require an intermediary public HTTPS server forbidden by our direct-to-Google architecture.

---

## 2. Two-Stage Non-Atomic TOCTOU Conflict Defense (`T-T03`, `TS-05`)

Because Google Drive API v3 does not enforce server-side `If-Match` preconditions on resumable media uploads, a pre-flight `headRevisionId` check alone leaves a non-atomic TOCTOU window during upload. `upload_with_two_stage_conflict_defense` enforces two mandatory defense stages:

1. **Stage 1 — Pre-Flight Verification:** Calls `files.get(file_id)` before uploading. If `live.head_revision_id != base_head_rev` and checksums differ, upload is aborted immediately; the local edit is copied to `<stem> (conflict local-<ts>).<ext>`, the remote version is staged atomically via 4-phase `AtomicStagingWriter`, and both `conflicts` + `sync_audit_log` (`preflight_conflict`) are persisted.
2. **Stage 2 — Post-Upload `revisions.list` Lineage Verification:** After resumable upload finishes (`new_head_rev`), queries `revisions.list(file_id)` and inspects every server revision strictly between `base_head_rev` and `new_head_rev`:
   - If any intervening revision landed during the TOCTOU upload window:
     1. Attempts `revisions.update(keepForever=true)` (best-effort where permitted by Drive).
     2. Downloads the intervening revision's exact bytes (`GET /files/{id}/revisions/{revId}?alt=media`) and commits them via 4-phase atomic staging to `<stem> (conflict remote-<revId>).<ext>`.
     3. Persists a `ConflictRecord` with both SHA-256 digests + timestamps and appends a `sync_audit_log` entry (`toctou_race_preserved`).
   - On ambiguous network errors after sending chunks (`TS-06`), conservatively uploads the local file as a conflict-suffixed copy rather than risking a silent overwrite.

---

## 3. Selective Sync, Duplicate Disambiguation, Trash-Only & Mass-Deletion Circuit Breaker

- **Selective Subtree Sync (`SYNC-02`):** Unchecking a folder in `SyncMode::Selective` emits `SyncAction::DeselectLocalOnly` for unmodified local files, deleting ONLY the local copy and **never** calling `trash_file` remotely. If a deselected file has unsynced local edits, those edits are uploaded first rather than discarded.
- **Duplicate Remote Siblings (`SYNC-10`, `T-T06`, `TS-04`):** Siblings sharing the same sanitized `(parent_id, name)` are deterministically materialized as `<stem> (id-<short>).<ext>` anchored to `file_id`.
- **Default Remote Deletes to Trash (`AGENTS.md` §3.10):** Local deletions propagate via `files.update(trashed=true)` (`SyncAction::TrashRemote`), never permanent `files.delete`.
- **Mass-Deletion Circuit Breaker (`SYNC-09`, `T-D01`, `TS-12`):** If a sync pass would delete `> 50` files OR `> 20%` of tracked files in a root (in either `local_to_remote` or `remote_to_local` direction), deletion propagation halts immediately, persists a `pending_mass_deletions` gate row + `sync_audit_log` (`mass_deletion_blocked`), and requires explicit user confirmation (never pre-selected).
- **Local Audit Trail (`T-R01`):** Every conflict (`preflight_conflict`, `toctou_race_preserved`, `conflict_detected`), circuit breaker trigger (`mass_deletion_blocked`), remote Trash (`remote_trashed`), and local deletion (`local_deleted`, `selective_deselected_local`) is recorded durably in `sync_audit_log`.

---

## 4. Verification Matrix (`T5.1`–`T5.3`)

| Scenario / Property | Suite | Verified Result |
|---|---|---|
| `proptest` 3-way Oracle (**10,000 randomized cases**, 4 mathematical invariants: zero unsynced local data loss, idempotence, convergence, containment) | `crates/sync-engine/tests/t53_reconciler_toctou_proptest.rs` | PASS (`10,000/10,000` cases, 0 counterexamples) |
| `TS-05` Mid-upload TOCTOU race (`revisions.list` lineage + `keepForever=true` + atomic conflict copy) & pre-flight / remote-delete-of-edited-file | `t53_reconciler_toctou_proptest.rs` | PASS — both versions preserved byte-for-byte with SHA-256 audit |
| `TS-03` Deep directory tree (50-level iterative scan + 30-level live `inotify`) | `t51_watcher_filter_guard.rs` | PASS — zero recursion stack overflow |
| `TS-04` Unicode/special chars, `proptest` path fuzzing (512 cases), duplicate sibling disambiguation, zero-reupload local rename | `t51_watcher_filter_guard.rs` & `t53_reconciler_toctou_proptest.rs` | PASS |
| `T-T02` Symlink escape (`O_NOFOLLOW`, file + intermediate dir + symlinked root) | `t51_watcher_filter_guard.rs` | PASS |
| `SYNC-02` Selective subtree deselection without remote delete | `t53_reconciler_toctou_proptest.rs` | PASS |
| `TS-12` Mass-deletion circuit breaker (55/60 files halted until confirmed, Trash-only on confirm) | `t53_reconciler_toctou_proptest.rs` | PASS |
| `TS-14` & `TS-07` Concurrent multi-root sync + SQLite restart idempotence | `t53_reconciler_toctou_proptest.rs` | PASS |
