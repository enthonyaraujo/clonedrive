# Traceability Matrix — Requirements, Threats, Performance, Tests & Trello Tasks

[Português (Brasil)](../pt-BR/audits/TRACEABILITY_MATRIX.md)

## Signed 1.0.0 rebuild

The [release workflow](https://github.com/enthonyaraujo/clonedrive/actions/runs/50370946128) at `c33749fb33ca` checked the original tag at `f70a95d3e197` and rebuilt all three packages from that tag. Fedora CI, detached GPG verification, the embedded RPM signature and GitHub provenance verification of all 13 subjects passed. The run used `publish=false` to preserve the tag and allow verification before replacing the existing assets. A throwaway-key test rejected a modified DEB and an unexpected extra file. See the [verification guide](../security/VERIFY_RELEASE.md).

## Linux x86-64 release validation — 2026-12-18

This assessment supersedes the Fedora-only scope below. Disposable containers verified RPM on Fedora 45, DEB on Debian 12 and Ubuntu 24.04, and the pacman package on Arch Linux. Checks covered dependency-resolving installation, dynamic libraries for all three binaries, CLI version and completions, integration files, removal and preservation of sentinel user files. Container checks did not exercise a full graphical session.

[Fedora CI](https://github.com/enthonyaraujo/clonedrive/actions/runs/50364205469) passed with SHA-256 checkout. The local suite had 177 passes, zero failures and one ignored test. Audits passed with maintenance warnings for `ttf-parser`, `zbus_names`, `zvariant` and `zvariant_derive`. The initial packages had SHA-256 checksums and were unsigned. The 24-hour soak was stopped early and full live Google account verification remains pending.

### Earlier assessments

**Stage:** 10 — Packaging, OAuth Compliance & v1.0.0 Release Preparation (Complete — `T10.1`–`T10.3` Verified; Awaiting Maintainer Tag/Push Authorization)  
**Date:** 2026-12-15  
**Trello Board:** `https://trello.com/b/sF4gup9J/google-drive-linux`  
**Status:** Publication authorized with outstanding validation items. The Fedora candidate assessment below supersedes the historical release status.

### 2026-12-18 — Fedora 45 revision 4

| Requirements | Implementation | Verification |
|---|---|---|
| LNX-05 | `28ce554dc30a` resolves the current local root, then an active FUSE mount, with a GUI fallback. | Folder selection unit test and private D-Bus menu click with an instrumented desktop opener passed. |
| XFER-02 through XFER-04, PERF-10 | `114987f5c0f3` distinguishes service stops from cancellations, checks local versions and reconciler ownership, and probes the persisted session. | Restart with concurrent upload/download and stale offset, schema 5 migration, explicit pause and changed content tests passed. |
| SYNC-09, VFS-08 | `9e03fca49e2d` separates normal FUSE unlink from the deletion guard case. | Four write-back and protection tests passed, including live mounts. |
| REL-01 through REL-06 | `2861d69de35b` marks active user daemons for restart on Fedora RPM upgrades. | 177 passed, zero failed, one interrupted soak. See the [candidate report](RELEASE_READINESS_v1.0.0.md) for the outstanding gates and test boundaries. |


> **Scope Note:** Tracks all **66 verified functional parity capabilities** from `docs/audits/FUNCTIONAL_PARITY.md` (correcting the initial 56-item summary count error), all **24 STRIDE security threats** (`T-S01`..`T-E03`), all **10 performance targets** (`PERF-01`..`PERF-10`), all **16 mandatory test scenarios** (`TS-01`..`TS-16`), and all **6 v1.0.0 release criteria** (`REL-01`..`REL-06`) mapped 1:1 to Trello task IDs (`T0.1`..`T10.3`).

---

## 1. Functional Parity Capabilities (`AUTH`, `FM`, `SYNC`, `XFER`, `VFS`, `LNX` — 66 Total)

### 1.1. Authentication & Accounts (`AUTH-01`..`AUTH-08`)

| Req ID | Priority | Feasibility Classification | Trello Task(s) | Primary Crate(s) | Verification | Status |
|---|---|---|---|---|---|---|
| `AUTH-01` | P0 | Viable via Public API | `T2.1` (Verified) | `auth`, `daemon` | Loopback PKCE S256 & `state` tests | Implemented (Stage 02) |
| `AUTH-02` | P0 | Viable via Local Implementation | `T2.1` (Verified), `T2.3` (Verified — GUI wizard & CLI `auth`) | `auth`, `desktop`, `cli` | Personal/Testing Mode & BYOC wizard tests | Implemented (Stage 02) |
| `AUTH-03` | P0 | Viable via Public API | `T2.2` (Verified — single-flight serialized refresh) | `auth` | Mock `401` serialized refresh test (`TS-10`) | Implemented (Stage 02) |
| `AUTH-04` | P0 | Viable via Public API | `T2.2` (Verified — remote revoke + Secret Service delete) | `auth`, `daemon` | Revoke + Secret Service delete test | Implemented (Stage 02) |
| `AUTH-05` | P0 | Viable via Local Implementation | `T2.2` (Verified — `oo7` live + fail-closed test) | `auth` | `oo7` Secret Service & fail-closed test | Implemented (Stage 02) |
| `AUTH-06` | P1 | Viable via Local Implementation | `T2.3` (Verified — `TS-16` 2-account E2E suite) | `auth`, `storage`, `daemon` | Multi-account isolation suite (`TS-16`) | Implemented (Stage 02) |
| `AUTH-07` | P0 | Viable via Public API | `T3.1` (Verified — `about.get` + SQLite `account_quota`), `T3.3` (Verified — Overview quota bar) | `drive-api`, `desktop`, `cli` | `about.get` quota contract test | Implemented (Stage 03) |
| `AUTH-08` | P2 | Dependent on Further Investigation | `T10.2` (Completed — `docs/security/OAUTH_VERIFICATION_DOSSIER.md`, Personal/BYOC first-class, zero unverified bundled creds) | Docs / Release Governance | Official Google OAuth/CASA classification dossier (no pre-assumed CASA tier) | Documented & Gated (Stage 10) |

### 1.2. Cloud File Manager (`FM-01`..`FM-15`)

| Req ID | Priority | Feasibility Classification | Trello Task(s) | Primary Crate(s) | Verification | Status |
|---|---|---|---|---|---|---|
| `FM-01` | P0 | Viable via Public API | `T3.1` (Verified — `files.list` paginated + `remote_nodes`), `T3.3` (Verified — GUI breadcrumbs + folder browsing) | `drive-api`, `storage`, `desktop` | `fake_drive` listing + SQLite cache test | Implemented (Stage 03) |
| `FM-02` | P0 | Viable via Public API | `T3.1` (Verified — `DriveQuery` + SQLite local search), `T3.3` (Verified — hybrid search & sort in GUI) | `drive-api`, `storage`, `desktop` | Local + remote search/sort tests | Implemented (Stage 03) |
| `FM-03` | P1 | Viable via Local Implementation | `T3.3` (Verified — virtualized List/Grid: 83.1 FPS Wayland / 88.2 FPS X11 on 10k items) | `desktop` | Virtualized list/grid 10k-item test (`TS-02`) | Implemented (Stage 03) |
| `FM-04` | P0 | Viable via Public API | `T3.1` (Verified — folder/rename/move/copy), `T3.3` (Verified — GUI actions & shortcuts) | `drive-api`, `daemon`, `desktop` | Folder/rename/move/copy contract tests | Implemented (Stage 03) |
| `FM-05` | P0 | Viable via Public API | `T3.3` (GUI upload/download wired), `T3.4` (CLI `upload`/`download`), `T4.1`–`T4.3` (Verified — persistent resumable transfer queue + `Transfers1` D-Bus + GUI/CLI) | `transfer-engine`, `desktop`, `cli` | Direct & persistent resumable upload/download queue tests | Implemented (Stage 04) |
| `FM-06` | P0 | Viable via Public API | `T3.1` (Verified — trash/restore/confirmed `files.delete`), `T3.3` (Verified — Trash view + 2-step delete confirm) | `drive-api`, `desktop` | Trash/restore/confirmed-delete tests | Implemented (Stage 03) |
| `FM-07` | P1 | Viable via Local Implementation | `T3.4` (Verified — `Semaphore` bounded batch ops + partial-failure tests), `T3.3` | `daemon`, `desktop`, `cli` | Bounded batch operation tests | Implemented (Stage 03) |
| `FM-08` | P1 | Viable via Public API | `T3.2` (Verified — `list_starred`/`list_recents` + `Files1`), `T3.3` (Verified — Starred & Recents GUI views) | `drive-api`, `desktop` | Starred & Recents query tests | Implemented (Stage 03) |
| `FM-09` | P1 | Viable via Public API | `T3.2` (Verified — `list_shared_with_me` + capability guards), `T3.3` (Verified — Shared GUI view) | `drive-api`, `desktop` | `sharedWithMe` + capability guard tests | Implemented (Stage 03) |
| `FM-10` | P1 | Viable via Public API | `T3.2` (Verified — `drives.list`), `T3.3` (Shared Drives switcher), `T5.2` (Verified — isolated per-drive `changes.list` cursors across My Drive + Shared Drives) | `drive-api`, `sync-engine`, `desktop` | Shared Drives `supportsAllDrives` tests | Implemented (Stage 05) |
| `FM-11` | P1 | Viable via Public API | `T3.2` (Verified — permissions CRUD + `canShare`/`enforceExpansiveAccess`), `T3.3` (Verified — Sharing inspector tab) | `drive-api`, `desktop` | Permissions CRUD + `canShare` tests | Implemented (Stage 03) |
| `FM-12` | P1 | Viable via Public API | `T3.2` (Verified — `revisions.list` + `keepForever` + `Files1`), `T3.3` (Verified — Properties/Checksums/Revisions inspector) | `drive-api`, `desktop` | Properties, checksums & `revisions.list` tests | Implemented (Stage 03) |
| `FM-13` | P0 | Partially Viable | `T3.2` (Verified — `files.export` <=10 MiB, `exportLinks` streaming, HTML/302 rejection, browser fallback), `T3.3` (Verified — GUI export/browser modal) | `drive-api`, `desktop`, `cli` | `files.export` <=10 MiB, `exportLinks` best-effort + HTML-redirect rejection + browser fallback tests | Implemented (Stage 03) |
| `FM-14` | P3 | Limited or Unavailable | `T10.3` (Documented explicitly in `CHANGELOG.md` & `RELEASE_READINESS_v1.0.0.md`) | Docs / UI Messaging | Documented explicitly as unavailable via public API | Out of Scope (v1.0 — Documented) |
| `FM-15` | P2 | Partially Viable | `T3.3` (Verified — `ThumbnailLruCache` 64 MiB/500-entry LRU + `Files1::get_thumbnail_path`) | `drive-api`, `storage`, `desktop` | Bounded LRU thumbnail cache test | Implemented (Stage 03) |

### 1.3. Bidirectional Sync Engine (`SYNC-01`..`SYNC-14`)

| Req ID | Priority | Feasibility Classification | Trello Task(s) | Primary Crate(s) | Verification | Status |
|---|---|---|---|---|---|---|
| `SYNC-01` | P0 | Viable via Local Implementation | `T5.3` (Verified — ID-anchored 3-way reconciler + 10,000-case `proptest` mathematical oracle) | `sync-engine`, `storage` | 3-way reconciler + 10k `proptest` oracle | Implemented (Stage 05) |
| `SYNC-02` | P0 | Viable via Local Implementation | `T5.3` (Verified — `DeselectLocalOnly` never deletes remote cloud), `T5.4` (Verified — D-Bus `update_sync_root_config`, GUI selective editor & CLI `sync roots selective`) | `sync-engine`, `storage`, `desktop` | Selective subtree sync non-delete tests (`T5.3` + `T5.4`) | Implemented (Stage 05) |
| `SYNC-03` | P0 | Viable via Public API | `T5.2` (Verified — per-drive `change_cursors` atomic page commit, My Drive + 2 Shared Drives, expired `410` recovery) | `sync-engine`, `drive-api` | Per-drive `changes.list` cursor tests | Implemented (Stage 05) |
| `SYNC-04` | P2 | Limited or Unavailable | `T5.2` (Documented `WEBHOOK_LIMITATION_NOTE` + `AdaptivePollScheduler` wake triggers), `T10.3` (Documented in `CHANGELOG.md`) | Docs / `sync-engine` | Adaptive polling replaces webhook; limitation documented | Out of Scope (No Server — Mitigated & Documented) |
| `SYNC-05` | P0 | Viable via Local Implementation | `T5.1` (Verified — `notify` + `notify-debouncer-full` editor-burst coalescing + `ENOSPC`/`IN_Q_OVERFLOW` rescan) | `sync-engine` | `inotify` debounce + `ENOSPC`/overflow tests | Implemented (Stage 05) |
| `SYNC-06` | P0 | Viable via Local Implementation | `T5.1` (Verified — `ExcludeFilter` `.clonedriveignore` globs, negations & editor temp defaults) | `sync-engine`, `core` | `.clonedriveignore` glob & temp-file filter tests | Implemented (Stage 05) |
| `SYNC-07` | P0 | Viable via Local Implementation | `T5.3` (Verified — per-root pause/resume + manual reconcile), `T5.4` (Verified — `org.clonedrive.Sync1` D-Bus + GUI Sync toolbar + CLI `sync status/pause/resume/now`) | `sync-engine`, `ipc`, `desktop`, `cli` | Pause/resume/manual sync D-Bus & CLI tests | Implemented (Stage 05) |
| `SYNC-08` | P0 | Partially Viable | `T5.3` (Verified — 2-stage pre-flight + post-upload `revisions.list` TOCTOU defense + `keepForever` + conflict copy), `T5.4` (Verified — GUI Conflict Resolver + CLI `sync conflicts list/resolve`) | `sync-engine`, `drive-api`, `desktop` | Pre-flight + post-upload `revisions.list` TOCTOU race & guided resolution tests (`TS-05`) | Implemented (Stage 05) |
| `SYNC-09` | P0 | Viable via Local Implementation | `T5.3` (Verified — `MassDeletionPolicy` >50 / >20% circuit breaker + durable gate `TS-12`), `T5.4` (Verified — unchecked-by-default GUI modal + fail-closed CLI `sync confirm-delete`) | `sync-engine`, `desktop` | Mass-deletion circuit breaker & explicit confirmation tests (`TS-12`, `T-D01`) | Implemented (Stage 05) |
| `SYNC-10` | P0 | Partially Viable | `T5.3` (Verified — deterministic `<stem> (id-<short>).<ext>` sibling disambiguation `TS-04`) | `sync-engine`, `storage` | Duplicate sibling `file_id` disambiguation (`TS-04`) | Implemented (Stage 05) |
| `SYNC-11` | P0 | Viable via Local Implementation | `T5.3` (Verified — 4-phase `AtomicStagingWriter` + restart idempotence `TS-07`), `T6.1` (Verified — 4-phase `storage_journal` + `recover_storage_state_full()` across all `SIGKILL` points, `TS-07`/`TS-09`/`TS-13`) | `storage`, `sync-engine` | `storage_journal` + `SIGKILL` recovery (`TS-07`) | Implemented (Stage 06) |
| `SYNC-12` | P1 | Viable via Local Implementation | `T5.2` (Verified — `full_reconcile_drive` atomic drift healing without cross-drive clobbering) | `sync-engine` | Periodic full reconciliation drift test | Implemented (Stage 05) |
| `SYNC-13` | P3 | Limited or Unavailable | `T10.3` (Documented in `CHANGELOG.md` & `RELEASE_READINESS_v1.0.0.md`) | Docs | Documented transparently; never spoofed | Out of Scope (Private API — Documented) |
| `SYNC-14` | P3 | Limited or Unavailable | `T10.3` (Documented in `CHANGELOG.md` & `RELEASE_READINESS_v1.0.0.md`) | Docs | Documented transparently; read-only `contentRestrictions` only | Out of Scope (Private API — Documented) |

### 1.4. Transfer Engine (`XFER-01`..`XFER-09`)

| Req ID | Priority | Feasibility Classification | Trello Task(s) | Primary Crate(s) | Verification | Status |
|---|---|---|---|---|---|---|
| `XFER-01` | P0 | Viable via Local Implementation | `T4.2` (Verified — global & per-account semaphores + strict 4-lane priority ordering) | `transfer-engine` | Semaphore global/per-account concurrency tests | Implemented (Stage 04) |
| `XFER-02` | P0 | Viable via Public API | `T4.2` (Verified — 256 KiB aligned resumable `308`, `410` renewal, `H-02` HTTP/1.1 toggle, 2 GiB flat RSS) | `transfer-engine`, `drive-api` | 256 KiB aligned resumable `308` + HTTP/1.1 toggle (`TS-01`, `TS-06`) | Implemented (Stage 04) |
| `XFER-03` | P0 | Viable via Public API | `T4.2` (Verified — HTTP `Range` `206` drop recovery + 2 GiB flat RSS atomic `.part` staging) | `transfer-engine`, `drive-api` | Range download resume + atomic `.part` (`TS-01`, `TS-06`) | Implemented (Stage 04) |
| `XFER-04` | P0 | Viable via Local Implementation | `T4.1` (Verified — SQLite `transfer_jobs` v3 + `recover_transfer_queue_on_boot` 100 jobs) | `storage`, `transfer-engine` | Restart queue recovery (`TS-07`, `PERF-10`) | Implemented (Stage 04) |
| `XFER-05` | P0 | Viable via Local Implementation | `T4.2` (Verified — `CancellationToken` abort), `T4.3` (Verified — `org.clonedrive.Transfers1` `<= 10 Hz` signal batching + GUI Transfers view + CLI) | `transfer-engine`, `ipc`, `desktop` | Cancellation + <=10 Hz D-Bus progress tests | Implemented (Stage 04) |
| `XFER-06` | P1 | Viable via Local Implementation | `T4.2` (Verified — live token-bucket `BandwidthLimiter`), `T4.3` (Verified — live GUI & CLI `transfers limit` persisted to `config.toml`) | `transfer-engine`, `desktop`, `cli` | Bandwidth token-bucket throttling tests | Implemented (Stage 04) |
| `XFER-07` | P0 | Viable via Local Implementation | `T4.2` (Verified — `AdaptivePacer` `403`/`429`/`503` storm + `750 GB/day` upload pause) | `drive-api`, `transfer-engine` | `403`/`429` backoff + 750 GB/day pause (`TS-11`) | Implemented (Stage 04) |
| `XFER-08` | P0 | Partially Viable | `T4.1` (Verified — streaming SHA-256/MD5 quarantine + explicit `WorkspaceNoServerChecksum`) | `transfer-engine`, `storage` | Binary SHA-256/MD5 mismatch rejection; explicit non-checksum Workspace handling | Implemented (Stage 04) |
| `XFER-09` | P0 | Viable via Local Implementation | `T4.2` (Verified — `NetworkManager` D-Bus offline pause & online resume) | `transfer-engine`, `daemon` | NetworkManager D-Bus offline/resume test (`TS-06`) | Implemented (Stage 04) |

### 1.5. Virtual Filesystem FUSE3 & Cache (`VFS-01`..`VFS-09`)

| Req ID | Priority | Feasibility Classification | Trello Task(s) | Primary Crate(s) | Verification | Status |
|---|---|---|---|---|---|---|
| `VFS-01` | P1 | Viable via Local Implementation | `T7.1` (Verified — live Fedora 45 unprivileged `fuser`+`fusermount3`, `0700`, `SessionACL::Owner`, `org.clonedrive.Fuse1` D-Bus, GUI & CLI) | `filesystem`, `daemon`, `ipc`, `desktop`, `cli` | Unprivileged `fuser`/`fusermount3` mount test (`t71_fuse_ro_mount`) | Implemented (Stage 07) |
| `VFS-02` | P1 | Viable via Local Implementation | `T7.1` (Verified — `fuse_inodes` batch allocation, `TS-02` 10,002 items with 0 media downloads, `TS-03` 25-level lazy refresh in 0.95s) | `filesystem`, `storage` | Zero-download metadata `readdir`/`lookup` (`TS-02`, `TS-03`) | Implemented (Stage 07) |
| `VFS-03` | P1 | Viable via Local Implementation (`H-04` resolved) | `T6.2` (Verified — `SparseHydrationMap` + Btrfs/ext4/tmpfs 100% sparse & hole-punch), `T7.2` (Verified — live Fedora 45 FUSE3 `B-07` 500 MiB random seek in 60ms + adaptive `1 MiB -> 2 MiB -> 4 MiB` doubling + open-handle LRU guard + bounded timeout) | `storage`, `filesystem`, `drive-api` | Btrfs vs ext4 sparse validation + live `B-07` 500 MiB Range seek test (`t72_range_reader_and_stubs`) | Implemented (Stage 07) |
| `VFS-04` | P1 | Partially Viable | `T7.3` (Verified — Phase 07b RW `create`/`write`/`truncate`/`mkdir`/`rmdir`/`rename`/`unlink`, `dirty=1` LRU guard, debounced 256 KiB resumable write-back, 2-stage TOCTOU conflict defense, Trash-only delete + mass-delete circuit breaker) | `filesystem`, `storage`, `transfer-engine` | Staged async write-back + conflict checks (`t73_vfs08_rw_staging`) | Implemented (Stage 07) |
| `VFS-05` | P1 | Viable via Local Implementation | `T6.3` (Verified — `org.clonedrive.Offline1` recursive pin/unpin, `OfflinePin` hydration lane, disk headroom guard, 0-network offline verified reads, reconnect refresh, GUI badge & CLI) | `storage`, `daemon`, `desktop`, `cli` | Offline pin/unpin disconnected-read & reconnect refresh tests (`T6.3`) | Implemented (Stage 06) |
| `VFS-06` | P1 | Viable via Local Implementation | `T6.1` (Verified — 4-phase `storage_journal`), `T6.2` (Verified — two-phase LRU + `statvfs` guard + `ActiveHandleRegistry` + `PERF-09 <= 105%`) | `storage` | Two-phase LRU eviction + `ENOSPC` + cap enforcement (`PERF-09`, `TS-09`) | Implemented (Stage 06) |
| `VFS-07` | P1 | Partially Viable | `T7.2` (Verified — `.gdoc`/`.gsheet`/`.gslides`/`.gdraw`/`.gform` deterministic RO JSON stubs + `T-E03` URL allowlist), `T8.1` (Verified — `clonedrive-workspace.xml` shared-mime-info + `org.clonedrive.WorkspaceOpener.desktop` + `clonedrive-cli open-stub` `T-E03` URL gate) | `filesystem`, `assets`, `cli` | `.gdoc`/`.gsheet`/`.gslides` stub + MIME database + CLI handler tests | Implemented (Stage 08) |
| `VFS-08` | P1 | Viable via Local Implementation (Investigated & Closed) | `T7.3` (Verified — live Fedora 45 `unlink`-while-open, editor safe-save `rename`-over-open with kernel VFS dcache `src_ino` rebind preserving cloud `file_id`, `TS-14` 8-thread concurrent RW) | `filesystem` | Unlink-while-open, editor safe-save rename-over-open & concurrency (`t73_vfs08_rw_staging`, `TS-14`) | Implemented (Stage 07) |
| `VFS-09` | P1 | Viable via Local Implementation | `T7.4` (Verified — managed-root `ENOTCONN` & `/proc/self/mountinfo` `fusermount3 -uz` recovery `TS-08` + `org.freedesktop.login1` `PrepareForSleep` WAL checkpoint & post-wake `changes.list` poll `TS-15`) | `filesystem`, `daemon` | Stale `ENOTCONN` cleanup & `PrepareForSleep` tests (`TS-08`, `TS-15`) | Implemented (Stage 07) |

### 1.6. Linux Desktop Integration & Distribution (`LNX-01`..`LNX-11`)

| Req ID | Priority | Feasibility Classification | Trello Task(s) | Primary Crate(s) | Verification | Status |
|---|---|---|---|---|---|---|
| `LNX-01` | P0 | Partially Viable | `T1.4` (Verified Wayland & X11 + `H-03`), `T3.3` (10k FPS), `T8.4` (Verified — Fedora 45 GNOME 51.2 Wayland `86 ms` & X11 `101 ms` `0` spurious repaints + live XDG Portal `color-scheme` in `DE_COMPATIBILITY.md`; KDE/Xfce honestly tracked for Stage 10 VM matrix) | `desktop`, `docs` | Wayland & X11 smoke + 0-idle repaint + `DE_COMPATIBILITY.md` | Implemented (Stage 08 — Fedora 45 GNOME Verified) |
| `LNX-02` | P0 | Viable via Local Implementation | `T1.3` (Baseline verified), `T8.1` (Verified — `packaging/systemd/clonedrived.service` `systemd-analyze verify` PASS, D-Bus activation `org.clonedrive.Daemon1.service`, `AutostartManager` `systemd --user` + XDG fallback, GUI Settings & CLI `autostart`) | `daemon`, `core`, `desktop`, `cli`, `packaging` | `systemd --user` verify & headless autostart tests (`cli_desktop_t81`) | Implemented (Stage 08) |
| `LNX-03` | P0 | Viable via Local Implementation | `T1.3` (Verified) | `ipc`, `daemon`, `desktop`, `cli` | `zbus` session D-Bus contract tests | Implemented (Stage 01) |
| `LNX-04` | P1 | Viable via Local Implementation | `T8.2` (Verified — pure-Rust `org.freedesktop.Notifications` `NotificationCenter` with secret redaction, EN/PT-BR, cooldown dedup, live Fedora 45 GNOME delivery) | `daemon` | Desktop notifications verification (`desktop_notify_tray_t82`) | Implemented (Stage 08) |
| `LNX-05` | P1 | Partially Viable | `T8.2` (Verified — optional `ksni` SNI tray with watcher detection, quick menu, live Fedora 45 SNI spawn/refresh/shutdown + clean disabled/no-watcher degradation) | `daemon` | `ksni` SNI tray + clean degradation tests (`desktop_notify_tray_t82`) | Implemented (Stage 08) |
| `LNX-06` | P1 | Viable via Local Implementation | `T7.1` (FUSE3 RO), `T7.3` (FUSE3 RW + `VFS-08`), `T8.4` (Verified on Fedora 45 GNOME Nautilus 51.2; KDE Dolphin & Xfce Thunar tracked honestly in `DE_COMPATIBILITY.md`) | `filesystem`, `docs` | Live FUSE3 POSIX + Nautilus 51.2 compatibility audit (`DE_COMPATIBILITY.md`) | Implemented (Stage 08 — Nautilus Verified) |
| `LNX-07` | P2 | Viable via Optional External Plugins (Formal ADR Decision) | `T8.4` (Completed — formal feasibility study & ADR in `docs/audits/DE_COMPATIBILITY.md` §3 deferring optional decoupled D-Bus sub-packages `clonedrive-nautilus`/`clonedrive-dolphin`/`clonedrive-thunar` to v1.1) | Optional DE extensions (v1.1) | Formal feasibility & packaging study (`DE_COMPATIBILITY.md` §3) | Deferred to v1.1 (P2 — ADR Approved) |
| `LNX-08` | P1 | Viable via Local Implementation | `T3.4` (cloud CLI), `T4.3` (`transfers`), `T5.4` (`sync`), `T6.3` (`offline`), `T7.1` (`fuse`/`mount`), `T8.1` (`autostart`/`open-stub`), `T8.3` (Verified — `config`, `completions` bash/zsh/fish via `clap_complete`, offline secret-redacted `doctor`, `USER_GUIDE.md` & `CLI_REFERENCE.md`) | `cli`, `docs` | CLI parity, `--json`, completions & offline `doctor` tests (`cli_t83_parity_doctor_completions`) | Implemented (Stage 08) |
| `LNX-09` | P1 | Viable via Local Implementation | `T10.1` (Verified — native RPM on `fedora:45`, DEB on `ubuntu:24.04`, AUR on `archlinux:base` clean Podman containers) | `packaging`, `docs` | Clean RPM, DEB, AUR install/upgrade/non-root/uninstall tests | Implemented (Stage 10) |
| `LNX-10` | P2 | Partially Viable | `T10.1` (Completed — honest technical evaluation in `ADR_PACKAGING_FLATPAK.md` §3) | `packaging`, `docs` | AppImage technical evaluation (not recommended over native packages) | Evaluated (Stage 10 — P2) |
| `LNX-11` | P3 | Limited or Unavailable | `T10.1` (Completed — formal ADR in `ADR_PACKAGING_FLATPAK.md` §4), `T10.3` | `packaging`, `docs` | Flatpak FUSE3/bubblewrap limitation ADR | Out of Scope (v1.0 — ADR Accepted) |

---

## 2. Security Threat Traceability (`T-S01`..`T-E03` — 24 Threats)

| Threat ID | Threat Summary | Mapped Trello Task(s) | Final Audit Gate |
|---|---|---|---|
| `T-S01` | OAuth auth-code interception / CSRF | `T2.1` (Verified — PKCE S256 + 256-bit ct_eq `state` + single-use `127.0.0.1`) | `T9.1` (**PASS** — `tests/security`, `SECURITY_AUDIT_REPORT.md`) |
| `T-S02` | Local process spoofing / official client impersonation | `T1.3` (Verified — session D-Bus UID isolation, zero tokens in IPC), `T2.1` (Verified) | `T9.1` (**PASS** — `tests/security`, `desktop -> {core, ipc}`) |
| `T-S03` | MITM / TLS downgrade / non-HTTPS redirect | `T2.1` (Verified — strict HTTPS + `rustls`), `T3.1` (Verified — `DriveEndpoints` HTTPS + `redirect::Policy::none()`) | `T9.1` (**PASS** — `F-04` userinfo rejection fixed) |
| `T-T01` | Path traversal via untrusted remote filenames | `T3.1` (Verified), `T5.1` (Verified — `SyncPathGuard` + 512-case `proptest` fuzzing) | `T9.1` (**PASS**) |
| `T-T02` | Local symlink escape / TOCTOU | `T5.1` (Verified — `O_NOFOLLOW` + per-segment `symlink_metadata` + iterative scan skip) | `T9.1` (**PASS**) |
| `T-T03` | Silent remote overwrite / non-atomic `headRevisionId` TOCTOU | `T5.3` (Verified — 2-stage pre-flight + post-upload `revisions.list` + `keepForever` in `TS-05`), `T7.3` (Verified — FUSE3 write-back pre-flight + post-upload `revisions.list` + conflict copy in `t73_vfs08_rw_staging`) | `T9.1` (**PASS**), `T9.2` (**PASS** — 114 TOCTOU races preserved in soak) |
| `T-T04` | Partial writes / SQLite-disk split-brain on crash | `T4.1` (Verified — 4-phase `storage_journal` `TS-07` pre/post-rename replay), `T6.1` (Verified — all 5 `JournalCrashPoint`s + mid-evict recovery idempotence) | `T9.1` (**PASS**), `T9.2` (**PASS** — 477 crash recoveries in soak) |
| `T-T05` | Local cache corruption / missing dirty blob | `T6.1` (Verified — clean bit-rot auto-heal, dirty bit-rot quarantine, missing dirty blob critical incident halt in `TS-13`) | `T9.1` (**PASS**), `T9.2` (**PASS** — 474 bit-flips healed/quarantined) |
| `T-T06` | Duplicate remote filenames causing local clobber | `T5.3` (Verified — deterministic `file_id` disambiguation in `TS-04`) | `T9.1` (**PASS**), `T9.2` (**PASS**) |
| `T-R01` | Unexplained deletions or conflicts (audit trail) | `T5.3` (Verified — `sync_audit_log` for conflicts, mass-delete gates & Trash) | `T9.1` (**PASS**) |
| `T-I01` | Secret leakage in logs / crash dumps | `T1.2` (Verified), `T2.2` (Verified — `TRACE` zero-leak audit) | `T9.1` (**PASS** — `F-01` standalone `GOCSPX-` scrubbing added) |
| `T-I02` | Plaintext token storage on disk | `T2.2` (Verified — `oo7` Secret Service + fail-closed) | `T9.1` (**PASS**) |
| `T-I03` | Cross-account data leakage | `T2.3` (Verified — `TS-16` isolated DB/cache/tokens/runtime) | `T9.1` (**PASS**), `T9.2` (**PASS** — 3-account soak) |
| `T-I04` | World/group readable local state or cache (`0700`) | `T1.2` (Verified), `T2.3` (Verified — per-account `0700` dirs in `TS-16`) | `T9.1` (**PASS** — `0700` dirs + `0600` DB) |
| `T-I05` | Silent download of malware-flagged files (`acknowledgeAbuse`) | `T3.2` (Verified — `AbuseConsentRequired` explicit per-file gate) | `T9.1` (**PASS**) |
| `T-D01` | Mass-deletion propagation | `T5.3` (Verified — >50 / >20% circuit breaker + durable gate in `TS-12`), `T5.4` (Verified — unchecked-by-default GUI modal + fail-closed CLI `confirm-delete` + Trash-only cloud delete) | `T9.1` (**PASS**), `T9.2` (**PASS**) |
| `T-D02` | Shortcut cycle infinite recursion | `T3.1` (Verified), `T5.3` (Verified — iterative visited-set folder graph traversal) | `T9.1` (**PASS**) |
| `T-D03` | API quota exhaustion / retry storm | `T4.2` (Verified — `AdaptivePacer` + `750 GB/day` upload circuit breaker in `TS-11`) | `T9.1` (**PASS**), `T9.2` (**PASS** — `RES-01` reconciler poll pacer retry fixed) |
| `T-D04` | Disk exhaustion (`ENOSPC`) via unbounded cache/logs | `T4.1` (Verified — `TS-09` `ENOSPC` queue pause + intact SQLite/target), `T6.1` (Verified), `T6.2` (Verified — `statvfs` `min_free_space_bytes` guard + LRU reclaim) | `T9.1` (**PASS**), `T9.2` (**PASS** — 714 LRU evictions in soak) |
| `T-D05` | FUSE deadlock / stale mount hang | `T7.3` (Verified — decoupled OS worker pool + `TS-14` 8-thread concurrent RW), `T7.4` (Verified — managed-root `ENOTCONN` `fusermount3 -uz` recovery `TS-08` + `PrepareForSleep` `TS-15`) | `T9.1` (**PASS**), `T9.2` (**PASS**) |
| `T-D06` | Export bomb / RAM exhaustion on Workspace export | `T3.2` (Verified — streaming `.part` to disk + `max_bytes` cap test) | `T9.1` (**PASS** — `F-03` 64 KiB `.gdoc` read cap added) |
| `T-E01` | Vulnerable transitive crates / supply chain | `T1.1` (Verified), `T10.2` | `T9.1` (**PASS** — 0 CVEs, `cargo-deny` clean, `ignore = []`) |
| `T-E02` | Unsafe code / memory corruption | `T1.1` (Verified — `#![forbid(unsafe_code)]`) | `T9.1` (**PASS** — 0 `unsafe` in workspace + PIE/Full RELRO/NX ELF) |
| `T-E03` | Shell injection on browser launch / `.gdoc` stubs | `T2.1` (Verified — `open::that_detached` + HTTPS host allowlist), `T3.2` (Verified — `validate_workspace_web_url` allowlist), `T7.2` (Verified — FUSE stub `parse_and_validate_workspace_stub`) | `T9.1` (**PASS** — `F-02` space-free shell metacharacters blocked) |

*(Total STRIDE threats mapped: 24/24 verified in `docs/security/SECURITY_AUDIT_REPORT.md`.)*

---

## 3. Performance Targets (`PERF-01`..`PERF-10`) & Release Gates (`REL-01`..`REL-06`)

| ID | Description | Early Check Task(s) | Final Gate Task |
|---|---|---|---|
| `PERF-01` | Daemon idle RAM (`10–30 MB` target) | `T5.3` | `T9.3` (**PASS** — `13.27 MiB` PSS / `15.96 MiB` RSS vs Rclone `75.8 MiB`) |
| `PERF-02` | GUI idle RAM (`30–80 MB` target) | `T1.4`, `T3.3` | `T9.3` (**PASS X11: `65.9 MiB` PSS**; Wayland `99.6 MiB` PSS honestly documented — Mesa/EGL buffers) |
| `PERF-03` | Daemon idle CPU (`0–1%` target) | `T5.3` | `T9.3` (**PASS** — `0` CPU ticks / 10 s = `0.00%`) |
| `PERF-04` | GUI idle CPU (`~0%`, 0 repaints/s) | `T1.4`, `T3.3` | `T9.3` (**PASS** — `0` ticks X11 / `1` tick Wayland over 10 s, `0` repaints) |
| `PERF-05` | GUI idle GPU (near zero) | `T1.4` | `T9.3` (**PASS** — `0` idle & `0` spurious repaints on Wayland & X11) |
| `PERF-06` | GUI cold startup (`<= 1.0 s`) | `T1.4` | `T9.3` (**PASS** — Wayland median `65.0 ms`, X11 median `120.0 ms`, CLI `3.43 ms`) |
| `PERF-07` | Transfer throughput (`>= 90%` link / Rclone parity) | `T4.2`, `T7.2` | `T9.3` (**PASS** — 2 GiB HTTP/1.1 `252.2 MiB/s` up / `370.8 MiB/s` down, flat `65–67 MiB` PSS; FUSE3 `B-07` `45.35 ms`) |
| `PERF-08` | UI responsiveness under heavy sync (`>= 60 FPS`) | `T3.3`, `T4.3` | `T9.3` (**PASS** — `157.1 FPS` on 10k items, `156.7 FPS` on 4 concurrent transfers + `0` post-idle repaints) |
| `PERF-09` | Cache cap governance (`<= 105%` limit) | `T6.2` | `T9.3` (**PASS** — `t62::perf09` + 714 two-phase LRU evictions in soak) |
| `PERF-10` | Crash recovery time (`<= 3.0 s` for 100 jobs) | `T4.1`, `T6.1` | `T9.3` (**PASS** — `788.05 ms` / `0.79 s` for 100 active jobs + 100 unfinished journals) |
| `REL-01` | Data integrity gate (16 scenarios + `proptest` + 24h soak) | `T5.3`, `T6.1`, `T9.2` (16/16 TS + 10k `proptest` + 60s soak 159 rounds + Valgrind 0 leaks PASS) | `T10.3` (**CONDITIONAL GO** — automated gates 100% PASS; 24h overnight burn-in `scripts/run-soak-24h.sh` & synthetic Google E2E queued for maintainer pre-tag sign-off) |
| `REL-02` | Functional parity gate (33/33 P0 + 24/24 P1 verified) | All Stage 01–08 & 10.1 tasks | `T10.3` (**PASS** — 33/33 P0 + 24/24 P1 implemented & verified; P3 items documented transparently) |
| `REL-03` | Security gate (STRIDE + `cargo-audit` + `cargo-deny`) | `T1.1`, `T9.1` | `T10.3` (**PASS** — 24/24 STRIDE, 0 Critical/High, `SECURITY_AUDIT_REPORT.md`, 0 CVEs) |
| `REL-04` | Performance gate (Fedora 45 benchmarks vs Rclone) | `T9.3` | `T10.3` (**PASS** — `B-01`..`B-09`, Criterion `-74.8%`/`-80.1%`, `BENCHMARK_REPORT.md`) |
| `REL-05` | OAuth governance gate (Personal/BYOC + Google review if bundled) | `T2.1`, `T10.2` | `T10.3` (**PASS** — Personal/BYOC first-class, `PRIVACY.md`, `SECURITY.md`, `THIRD_PARTY_NOTICES.md`, CycloneDX SBOM, `OAUTH_VERIFICATION_DOSSIER.md`) |
| `REL-06` | Native Linux distribution gate (RPM, DEB, AUR) | `T10.1` | `T10.3` (**PASS** — verified in clean `fedora:45`, `ubuntu:24.04`, `archlinux:base` containers; zero root at runtime) |

## Native desktop redesign (v1.0.0)

| Scope | Implementation | Verification |
| :--- | :--- | :--- |
| `LNX-01`, `XFER-05`, `XFER-06`, `SYNC-02` | Native overview includes the existing transfer queue and bandwidth controls. Accounts and settings share one destination. File navigation, sync safety dialogs, and the native tray retain their existing handlers. | Formatting, workspace check, strict Clippy, desktop build, and both dependency audits passed. The application launched under Wayland and XWayland. The local workspace run passed 126 tests and hit eight FUSE mount permission failures. |

## First launch and account navigation (2026-12-18, local v1.0.0)

| Scope | Implementation | Verification |
| :--- | :--- | :--- |
| `LNX-01`, `AUTH-07` | An empty account registry opens a localized connection form with Desktop OAuth instructions, masked input and browser handoff. A failed service connection has a separate recovery screen. Storage loads for the selected account. | Native light and dark launch checks on Fedora with a temporary profile and isolated session bus. Inspected the service-unavailable state. Unit tests cover credential format, applied theme contrast and account changes. No live Google login was performed. |
| `SYNC-02`, `XFER-05`, `XFER-06`, `PERF-08` | The overview opens folder setup. Sync actions use the existing sync service. Conditional transfer controls preserve widget identity when progress disappears. Invalid bandwidth input cannot silently clear a limit. | All nine desktop tests passed, including transfer completion and the mass-deletion confirmation scenario. The final three-second release check showed zero unsolicited repaints on Wayland and X11, with one input-driven frame on X11. |
| `REL-06` | Local RPM, DEB and Arch packages built from the release binaries. | All three SHA-256 checks passed. The RPM GUI build ID matched the optimized binary. The other two GUI payloads matched byte-for-byte. No package was installed or published. |

REA inspected the local installer resources statically. The installer SHA-256 matched the Stage 00 reference in [Technical Research](../research/TECHNICAL_RESEARCH.md). The resource inventory distinguishes welcome, sign-in and completion states. No Windows executable was run and no proprietary assets were imported.

Formatting, workspace check, strict Clippy, Cargo Audit and Cargo Deny passed. Cargo Audit reported three allowed maintenance warnings. The complete workspace run passed 139 tests, skipped the opt-in 24-hour soak and failed eight FUSE integration tests at mount time with `fusermount3: mount failed: Operation not permitted`. Mounted-drive behavior still needs verification on a host that permits FUSE.

## Automatic folder sync (2026-12-18, local v1.0.0)

| Scope | Implementation | Verification |
| :--- | :--- | :--- |
| `SYNC-01`, `SYNC-04`, `SYNC-05`, `LNX-02` | The daemon owns a watcher and adaptive timer per active folder. Startup, resume and local edits trigger reconciliation. Login startup defaults on for new profiles with an active folder. | `automatic_sync_works_without_gui_or_manual_trigger` runs a real daemon on an isolated session bus against FakeDrive. It covers initial fetch, new files, same-size edits before the poll deadline, remote edits, pause/resume and restart after upload. |
| `SYNC-06`, `SYNC-09`, `T-D01`, `T-T02` | Excluded paths and skipped symlinks are filtered from the baseline and remote snapshot. The daemon rejects overlapping registrations. A deletion gate is reused until resolved, including for small roots. | The same integration test checks an ignored file, duplicate registration, a symlink replacing a tracked path, exactly one gate for one deletion out of two files, and unlinking. |
| `LNX-01`, `PERF-08` | The native form suggests an unused location, groups advanced options, and keeps pause/resume and safety decisions. Normal sync needs no manual trigger. | `first_folder_suggestion_skips_existing_data_and_dangling_links` and the existing zero-idle repaint and unchecked confirmation tests cover the setup and safety controls. |

Live Google authorization, sync with a real account and login after a full OS restart still require verification. The integration tests exercise a daemon restart using an in-memory credential store and local HTTP fixtures. No Trello card or GitHub release was changed.

Formatting, locked workspace check, strict Clippy, Cargo Audit and Cargo Deny passed. Audit reported three allowed maintenance warnings. The locked workspace run with two test threads passed 140 tests, failed eight FUSE mount cases with `Operation not permitted` and one OAuth loopback shutdown assertion, and ignored the opt-in 24-hour soak. The isolated serial STRIDE suite then passed all ten tests including loopback. The focused core and desktop run passed 26 tests. The first interactive Wayland sample counted three unsolicited frames. A repeat measured zero unsolicited frames on both backends, with pointer input on Wayland. RPM build IDs matched all three optimized executables, and the DEB and Arch executables matched byte-for-byte. All package checksums passed.

## Native clipboard and window controls (2026-12-18)

- `LNX-01`, `AUTH-07` — Enable eframe clipboard integration and a localized Paste context menu on both credentials. X11 and supporting Wayland compositors keep their window decorations. The Wayland client-side fallback uses Adwaita and queries the desktop portal for appearance and button layout.
- A separate rootful Xwayland session delivered Ctrl+V with two synthetic values to the optimized application. The ID was visible, the secret stayed masked and the browser button became enabled. No OAuth exchange was started. The desktop suite passed 11/11, including focused paste, both standalone and serially on a private bus. The concurrent workspace run hit an intermittent idle assertion and eight FUSE mount failures. Native smoke tests opened both backends, with pointer input and some extra redraws on Wayland. Exact titlebar placement across desktops remains unverified.
- Formatting, all-target check, strict Clippy, audit (four allowed warnings), deny and package verification passed. The local RPM, DEB and Arch builds are in `dist/1.0.0-desktop-20261218/`.

## Responsive desktop workspace (2026-12-18)

- `1b21d38e0d64` covers the native egui shell, overview, transfer queue, file destinations, sync folders, accounts and settings. The UI continues to use the existing D-Bus operations. The overview follows useful queue activity until a tab is explicitly selected. A regression test covers queued, paused, cancelled and completed states and manual selection.
- An isolated development build with synthetic snapshots exercised all eight destinations, four settings tabs, long names, both themes, list/grid modes and details placement at widths from 520 to 1920 logical pixels. Screenshots in the local package directory are illustrative. No production account, real Google activity or user settings were used for those captures.
- Formatting, all-target check, strict Clippy, optimized build, audit (four allowed warnings) and deny passed. The workspace suite passed 143 tests, including all 12 desktop tests. Eight native mount tests failed with `fusermount3: mount failed: Operation not permitted` in t71–t74. The opt-in 24-hour soak was skipped.
- Smoke tests opened the optimized client on X11 and Wayland with temporary profiles. The disconnected startup screen recorded two and one extra repaints respectively in the four-second idle samples. The in-process four-transfer rendering test passed its frame-rate and idle assertions. Longer on-screen benchmarks timed out in this session. An eight-frame Xwayland run recorded 1.2 FPS and zero extra repaints in 1.5 seconds after completion. The short Wayland run timed out too. Native frame rate on an unobscured desktop remains unverified.
- Verified SHA-256 manifests for all three local packages, compared DEB and Arch executables byte for byte and matched RPM build IDs to the release binaries. Local artifacts are under `dist/1.0.0-redesign-20261218/`. No installation or publication was performed.

## Account removal confirmation (2026-12-18)

- `AUTH-04`, `AUTH-06`, `LNX-01` — `7091532d9481` replaces inline removal options with a blocking, account-specific dialog. Only an explicit confirmation sends the request. The UI reports progress and the outcome separately from login errors. The first-click regression test failed before the change and passed afterward. A second test covers duplicate requests and a closed worker channel.
- The optimized GUI ran against a temporary D-Bus service in isolated Xwayland. Pointer clicks opened the dialog, cancelled without a call, confirmed one simulated failure and retried successfully. The final screen displayed the disconnect result. The test double verified the target account, remote revocation enabled and purge disabled. Dark and light previews covered 520 × 420 and 1120 × 720. No real account was used in the test.
- Formatting, check, strict Clippy, audit (four allowed warnings), deny, optimized build and RPM/DEB/Arch verification passed. The concurrent workspace run passed 144 tests with one soak skipped, eight FUSE mount failures (operation not permitted) and one intermittent idle assertion. All 14 desktop tests passed on an isolated serial rerun. Native four-second idle samples had input and 13 extra X11 repaints and two extra Wayland repaints. Zero idle redraws remain unverified.
- Local builds and example screenshots are in `dist/1.0.0-desconexao-20261218/`. No installation, push or release publication.

## Approved desktop refresh (2026-12-18)

- `06807b9a00ed` applies the approved native design to first run, Overview, the five file destinations, Sync and all four settings sections. Storage follows the selected browsing account in the sidebar. Overview reports the service-wide queue and linked folders. The desktop retains its D-Bus boundary and uses original vector artwork.
- `FM-02`, `FM-03`, `FM-04`, `FM-11`, `XFER-05`, `SYNC-02` — Isolated Xwayland runs with synthetic snapshots covered both themes, English and Brazilian Portuguese, compact layouts, 125% scaling and a 2560 × 1440 window. Pointer checks opened New, sorted by size, selected an item, opened More options, expanded folder setup and displayed bandwidth settings. They did not send operations to a real Drive account.
- `AUTH-04`, `SYNC-08`, `PERF-08` — All 17 desktop tests passed, including credential paste, explicit account removal confirmation, conflict and mass-deletion UI, status priority, date labels, sort direction and reactive rendering. The two rendering tests use a local command channel to isolate the UI from asynchronous bus notifications. Separate optimized startup samples recorded four extra repaints on X11 and two on Wayland in four seconds, with input on both. Zero idle redraws on a live desktop remain unverified.
- Formatting, locked all-target workspace check, strict Clippy, release build, audit (four allowed unmaintained-crate warnings) and deny passed. The isolated workspace run passed 148 tests. All eight failures were FUSE mounting errors in t71–t74 (`Operation not permitted`). The opt-in 24-hour soak was skipped.
- Local output is in `dist/1.0.0-visual-20261218/`. All three SHA-256 checks and RPM digests passed. The CLI, daemon and GUI matched release build IDs in RPM and matched byte for byte in DEB and Arch. The preview harness and sample data are excluded from the packaged binaries. No installation or publication.

## Native upload chooser (2026-12-18)

- `FM-05` — `e5a3fa4f8b7b` opens the desktop portal from **My Drive → New → Upload**. The chooser runs asynchronously. Confirmation of a regular local file issues one existing Files1 upload command. Cancellation or a changed destination discards the result. A localized path field remains available if selection fails.
- Fedora 45, isolated Xwayland, real GTK FileChooser portal, optimized GUI and a temporary Files1 test double. Clicking Cancel produced no upload. Selecting a synthetic text file and confirming produced one call with the expected account, parent and local path. The final build displayed the localized success message and the returned file. No real Drive account was used.
- The locked workspace run passed 153 tests. Eight t71–t74 FUSE mounts failed with `Operation not permitted` and the opt-in soak was skipped. After localizing the success message all 22 desktop and 16 core tests passed again. Formatting, all-target check, strict Clippy, audit (four allowed warnings), deny and optimized build passed.
- Four-second startup samples showed zero extra X11 frames and 23 extra Wayland frames with input. Uninterrupted Wayland idle behavior remains unverified. The Fedora-only RPM in `dist/1.0.0-seletor-fedora-20261218/` passed SHA-256, RPM digest and all three executable build ID checks. No installation or publication.

## Approved application icon (2026-12-18)

The launcher SVG matches the approved preview byte for byte inside the Fedora 45 RPM. The window and in-app branding use its 128 px PNG rendering and the tray fallback uses its 16 px ARGB rendering. Verified the sidebar in isolated Xwayland. Formatting, workspace check, strict Clippy, 24 desktop and daemon unit tests, release build, RPM digest, SHA-256 and three build ID comparisons passed. Four-second samples recorded two extra X11 frames and one on Wayland.

## Concurrent mirror and interactive downloads (2026-12-18)

- `020fc0319738` covers bounded consecutive mirror downloads, per-client root ID reuse, shorter idle polling, ordered range windows, partial-file locking, destination checks and validated digest reuse. `54bfa6ca25ac` routes Files1 single and batch downloads through the engine and keeps the desktop bridge responsive to progress and pause commands.
- Fedora 45 x86_64 passed formatting, workspace check, strict Clippy, cargo deny and cargo audit with four unmaintained dependency warnings. The serial workspace run passed 156 tests, skipped the 24-hour soak and hit eight FUSE mount permission failures. The 2 GiB round trip passed with a 5 MiB download RSS delta. Interrupted segments, digest mismatch, concurrent destination edits, CLI pause and resume, automatic sync and Files1 transfer history passed.
- In the six-file fixture with 100 ms response delay, one and three slots took 979 and 498 ms respectively. The next cycle performed zero media requests. An independent loopback test served the same 32 MiB payload with 6.25 ms delay per 64 KiB per request. Three-run median elapsed times were 3.411 s for one stream, 1.954 s for two and 1.757 s for rclone HTTP with two streams and 8 MiB chunks. All outputs matched SHA-256. This setup favors concurrency. Live Google Drive throughput remains unmeasured.
- Native four-transfer audit recorded 114.2 FPS on Wayland and 120.2 on X11, with two extra frames on each during the 1.5 s post-completion sample. The unsigned local Fedora RPM passed header and payload digest checks, external SHA-256 and all three binary build ID comparisons. No installation or publication.

## Adaptive transfers and automatic mirror checks (2026-12-18)

- `3e7880869d2d` adapts ordered range reads to spare permits, resource pressure, network pacing and write latency. It protects rapid pause and resume from a stale worker. `3d6e7e4165dd` reads the Changes cache in one ordered query and limits local checksum workers to two. Existing account limits are preserved.
- Formatting, locked workspace check, strict Clippy, Cargo Deny and Cargo Audit passed with four unmaintained dependency warnings. The serial workspace run passed 159 tests and ignored the opt-in 24-hour soak. Eight FUSE tests failed at mount time with permission errors, also on isolated rerun. The pause/resume/cancel test passed five consecutive runs. The 2 GiB download RSS delta was 3 MiB.
- The six-file mirror test took 942.8 ms with one slot and 490.1 ms with three. The next cycle requested no media. See the [controlled rclone comparison](BENCHMARK_REPORT.md#adaptive-download-comparison-on-fedora-45-2026-12-18) for all 30 checksum-verified downloads. Live Google Drive performance remains unmeasured.
- The unsigned local Fedora 45 x86_64 RPM passed SHA-256, RPM digest and all three binary build ID checks. No installation, remote push or release publication. The active and ready Trello lists had no cards for this work.

## Mirror convergence and transfer telemetry (2026-12-18)

- `38822ab7e6e8` fixes two observed failures. Both regression tests reproduced an extra download on the previous build. The MD5-only case now converges without a new media request over three passes, checks a new revision and preserves the existing file on digest mismatch. A recovered queued, paused or active destination defers the mirror without creating a second job. The D-Bus test verifies duplicate enqueue preserves an explicit pause.
- `e3005dc4c70c` adds bounded rate samples and per-account throughput feedback. `b754a78c4aa3` limits steady progress updates to active rows with indexed counts. The desktop test covers history retention and recovery from missed transitions. The six-file synthetic mirror took 905 ms with one slot and 419 ms with three. This is a concurrency comparison within the new build.
- Formatting, locked all-target check, strict Clippy, Cargo Audit (four allowed unmaintained warnings) and Cargo Deny passed. The serial workspace rerun passed 164 tests with one ignored soak and eight FUSE mount permission failures. An exact-range assertion failed under concurrent build load and passed on the quiet rerun. The 2 GiB round trip passed with a measured download RSS delta of 0 MiB.
- The four-transfer GUI fixture reached 113.6 FPS on X11 and 86 FPS in the normal Wayland session with zero extra post-completion repaints in both runs. With DISPLAY unset, one Wayland sample reached 12 FPS and a longer repeat timed out. Separate four-second idle samples reported two extra frames on X11 and one on Wayland. No live Drive or installed-service retest of this build was performed.
- Fedora 45 x86_64 revision 3 passed external SHA-256, RPM digest and build ID checks for daemon, CLI and GUI. No installation, push or publication.
