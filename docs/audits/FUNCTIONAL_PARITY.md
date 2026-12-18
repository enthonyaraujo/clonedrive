# Functional Parity Matrix — Google Drive for Desktop vs. Native Linux Client

[Português (Brasil)](../pt-BR/audits/FUNCTIONAL_PARITY.md)

**Stage:** 00 — Research & Planning (Refined Revision)  
**Date:** 2026-12-08  
**Reference Baseline:** Google Drive for Desktop (Windows/macOS) & Public Google Drive API v3  
**Status:** Refined for Stage 00 Final Sign-Off

> **Revision Note (Stage 00 Refinement #1):** Corrected the previous summary table miscount (56 -> **66 verified distinct capabilities**) and refined P0/P1 feasibility classifications to strictly separate **Fully Viable** (`Public API` / `Local Implementation`), **Partially Viable**, **Dependent on Further Investigation**, and **Limited or Unavailable** without collapsing partial or unverified items into fully viable counts.

---

## 1. Classification Legend

| Feasibility Classification (EN) | Equivalent (PT-BR) | Meaning |
|---|---|---|
| **Viable via Public API** | Viável pela API pública | Fully and directly supported by documented public Google Drive API v3 / OAuth 2.0 endpoints without fundamental API gaps. |
| **Viable via Local Implementation** | Viável por implementação local | Fully deliverable by local Linux/Rust subsystems (SQLite, FUSE3, `inotify`, `egui`, D-Bus, `systemd`, `oo7`) without platform blockers. |
| **Partially Viable** | Parcialmente viável | Achievable with documented API or platform caveats, non-atomic windows, best-effort fallbacks, or UX differences vs. official Windows/macOS client. |
| **Dependent on Further Investigation** | Dependente de investigação adicional | Requires empirical Linux/Fedora experimentation, FUSE edge-case validation, or external policy determination (e.g., Google OAuth/CASA classification) before finalizing exact behavior. |
| **Limited or Unavailable** | Limitada ou indisponível | Blocked by Google private protocols, API restrictions, zero-server invariant, or Linux sandbox constraints; will NEVER be faked or bypassed. |

| Priority | Definition |
|---|---|
| **P0** | Mandatory blocker for Core MVP & Safe v1.0.0 Stable Release (integrity, auth, cloud CRUD, transfers, sync, reactive native UI/daemon). |
| **P1** | Mandatory for full functional parity in v1.0.0 (FUSE RO->RW, Shared Drives, multi-account, offline pinning, native Linux integration & packaging). |
| **P2** | High-value post-core enhancements (optional file manager extensions, thumbnails, AppImage, official shared OAuth credentials pending Google review). |
| **P3** | Out-of-scope / blocked by external API or sandbox limits (documented transparently). |

---

## 2. Detailed Functional Parity Matrix (66 Capabilities)

### 2.1. Authentication & Account Management (`AUTH-01`..`AUTH-08`)

| ID | Feature | Classification | Priority | Target Stage | Technical Mechanism & Constraints |
|---|---|---|---|---|---|
| `AUTH-01` | Login via system default browser (OAuth 2.0 + PKCE) | **Viable via Public API** | P0 | Stage 02 | Loopback `127.0.0.1:<ephemeral>` redirect, PKCE S256, CSRF `state` validation. |
| `AUTH-02` | Personal / Testing Mode & BYOC OAuth Credentials | **Viable via Local Implementation** | P0 | Stage 02 | Guided user-supplied Google Cloud Desktop `client_id`/`client_secret` (supports Personal/Testing mode for individual dev and BYOC for end users); notes 7-day Testing refresh token lifetime. |
| `AUTH-03` | Automatic access token refresh | **Viable via Public API** | P0 | Stage 02 | Refresh token grant via `oauth2.googleapis.com/token`; serialized refresh lock per account. |
| `AUTH-04` | Logout & remote token revocation | **Viable via Public API** | P0 | Stage 02 | `oauth2.googleapis.com/revoke` + Secret Service deletion + optional local state wipe. |
| `AUTH-05` | Secure credential storage (Secret Service) | **Viable via Local Implementation** | P0 | Stage 02 | `oo7` over D-Bus (`org.freedesktop.secrets`) behind `CredentialStore` trait; fails closed if unavailable. |
| `AUTH-06` | Multiple simultaneous Google accounts | **Viable via Local Implementation** | P1 | Stage 02 | Strict per-account isolation: separate SQLite DB, cache dir `0700`, sync engine, pacer, and mount point. |
| `AUTH-07` | Storage quota display (used / total / trash) | **Viable via Public API** | P0 | Stage 03 | `about.get(fields="storageQuota,user")`. |
| `AUTH-08` | Public distribution with bundled shared OAuth Client ID | **Dependent on Further Investigation** | P2 | Stage 10 | Subject to Google OAuth Restricted Scope review and official CASA tier classification (not assumed in advance); BYOC remains first-class. |

### 2.2. Cloud File Manager (`FM-01`..`FM-15`)

| ID | Feature | Classification | Priority | Target Stage | Technical Mechanism & Constraints |
|---|---|---|---|---|---|
| `FM-01` | Browse My Drive files & folders | **Viable via Public API** | P0 | Stage 03 | `files.list` + local SQLite metadata cache for instant navigation. |
| `FM-02` | Search & sorting (name, modified, size, type) | **Viable via Public API** | P0 | Stage 03 | Local SQLite indexed query + remote `files.list(q=...)` query. |
| `FM-03` | List & Grid views | **Viable via Local Implementation** | P1 | Stage 03 | Native `egui` virtualized list/grid with bounded thumbnail cache. |
| `FM-04` | Create folder, rename, move, copy | **Viable via Public API** | P0 | Stage 03 | `files.create`, `files.update(addParents/removeParents)`, `files.copy`. |
| `FM-05` | Direct upload & download from GUI/CLI | **Viable via Public API** | P0 | Stage 03–04 | Routed through persistent `transfer-engine` queue. |
| `FM-06` | Trash, restore & permanent delete | **Viable via Public API** | P0 | Stage 03 | `files.update(trashed=true/false)`; `files.delete` strictly from Trash with explicit confirmation. |
| `FM-07` | Multi-file batch operations | **Viable via Local Implementation** | P1 | Stage 03–04 | Orchestrated in daemon with bounded concurrency and per-item status reporting. |
| `FM-08` | Starred / Favorites & Recents views | **Viable via Public API** | P1 | Stage 03 | `starred=true` toggle and `viewedByMeTime` / `modifiedTime` queries. |
| `FM-09` | Shared with me view | **Viable via Public API** | P1 | Stage 03 | `sharedWithMe=true` listing; operations obey `capabilities.*`. |
| `FM-10` | Shared Drives (Workspace accounts) | **Viable via Public API** | P1 | Stage 03–05 | `drives.list` + `supportsAllDrives=true` + `includeItemsFromAllDrives=true`. |
| `FM-11` | Sharing & permissions management | **Viable via Public API** | P1 | Stage 03 | `permissions.list/create/update/delete` respecting `capabilities.canShare`. |
| `FM-12` | File properties, checksums & revision history | **Viable via Public API** | P1 | Stage 03 | `files.get` + `revisions.list`; checksums/revisions apply to binary files only. |
| `FM-13` | Google Workspace Docs handling (browser open + export) | **Partially Viable** | P0 | Stage 03 | Browser launch via validated `webViewLink`; `files.export` enforces hard 10 MiB cap; `exportLinks` is a **best-effort fallback** subject to undocumented server limits/redirects/timeouts; Forms & Sites are non-exportable; conversions may be lossy. |
| `FM-14` | Native Google Workspace offline editing | **Limited or Unavailable** | P3 | N/A | Proprietary Google web-offline editing is browser/extension-only and absent from public API. |
| `FM-15` | Remote thumbnail previews | **Partially Viable** | P2 | Stage 03 | Short-lived `thumbnailLink` requiring authorized fetch and bounded LRU disk cache. |

### 2.3. Bidirectional Sync Engine (`SYNC-01`..`SYNC-14`)

| ID | Feature | Classification | Priority | Target Stage | Technical Mechanism & Constraints |
|---|---|---|---|---|---|
| `SYNC-01` | Bidirectional mirror sync (local folder <-> Drive) | **Viable via Local Implementation** | P0 | Stage 05 | ID-anchored 3-way reconciler (`base` × `local` × `remote`) backed by SQLite WAL. |
| `SYNC-02` | Selective folder sync | **Viable via Local Implementation** | P0 | Stage 05 | Subtree inclusion/exclusion rules in SQLite; deselecting never deletes remotely. |
| `SYNC-03` | Incremental remote change detection (`changes.list` polling) | **Viable via Public API** | P0 | Stage 05 | `changes.list` with persisted `startPageToken` per My Drive and per Shared Drive (polling latency applies because push webhooks require a server). |
| `SYNC-04` | Real-time push notifications from Google (`changes.watch`) | **Limited or Unavailable** | P2 | N/A | Requires publicly reachable HTTPS webhook server; conflicts with zero-intermediary-server invariant. |
| `SYNC-05` | Local filesystem monitoring (`inotify`) | **Viable via Local Implementation** | P0 | Stage 05 | `notify` + `notify-debouncer-full` + `ENOSPC` watch-limit alerts + `IN_Q_OVERFLOW` fallback scan. |
| `SYNC-06` | Exclusion rules (globs, folders, extensions) | **Viable via Local Implementation** | P0 | Stage 05 | `.clonedriveignore`-style patterns + built-in temp-file ignore rules. |
| `SYNC-07` | Pause, resume & manual sync trigger | **Viable via Local Implementation** | P0 | Stage 05 | Daemon state transitions exposed over D-Bus & CLI. |
| `SYNC-08` | Safe conflict detection & concurrent overwrite prevention | **Partially Viable** | P0 | Stage 05 | Drive API v3 lacks atomic server `If-Match`. Pre-flight `headRevisionId` check has a TOCTOU race window; mitigated conservatively via **post-upload `revisions.list` lineage verification**, `keepForever` preservation where allowed, and conflict copies. |
| `SYNC-09` | Mass-deletion protection circuit breaker | **Viable via Local Implementation** | P0 | Stage 05 | Halts propagation when planned deletes exceed >50 files or >20% of sync root until explicit user confirmation. |
| `SYNC-10` | Duplicate remote filename handling | **Partially Viable** | P0 | Stage 05 | Drive permits identical sibling names while POSIX forbids them; deterministic `file_id` suffix disambiguation preserves zero-clobber integrity while altering local materialized names for colliding items. |
| `SYNC-11` | Persistent operation journal & SQLite<->disk crash recovery | **Viable via Local Implementation** | P0 | Stage 05–06 | Formal `storage_journal` intent log, staging + `fsync` + atomic `rename`, and startup `recover_storage_state()` reconciler. |
| `SYNC-12` | Periodic full reconciliation audit | **Viable via Local Implementation** | P1 | Stage 05 | Scheduled drift-check repairing missed `inotify` events or invalidated change tokens. |
| `SYNC-13` | Native "Computers" tab registration | **Limited or Unavailable** | P3 | N/A | Official Drive for Desktop registers device roots via private mechanisms; never spoofed. |
| `SYNC-14` | Real-time MS Office / LibreOffice co-editing lock presence | **Limited or Unavailable** | P3 | N/A | Proprietary presence protocol absent from public API v3; Workspace `contentRestrictions` surfaced read-only only. |

### 2.4. Transfer Engine (`XFER-01`..`XFER-09`)

| ID | Feature | Classification | Priority | Target Stage | Technical Mechanism & Constraints |
|---|---|---|---|---|---|
| `XFER-01` | Bounded concurrent uploads & downloads | **Viable via Local Implementation** | P0 | Stage 04 | Tokio semaphore-bounded worker pools (per-account + global caps). |
| `XFER-02` | Resumable large-file uploads (up to 5 TB API max) | **Viable via Public API** | P0 | Stage 04 | Drive Resumable Upload protocol (256 KiB aligned chunks, default 8 MiB, persisted session URI; includes HTTP/1.1 fallback toggle). |
| `XFER-03` | Resumable range downloads | **Viable via Public API** | P0 | Stage 04 | HTTP `Range` requests with atomic `.part` staging + `fsync` + `rename`. |
| `XFER-04` | Persistent transfer queue across restarts | **Viable via Local Implementation** | P0 | Stage 04 | SQLite `transfer_jobs` table storing state, offsets, session URIs, retry counts. |
| `XFER-05` | Per-file & aggregate progress + safe cancellation | **Viable via Local Implementation** | P0 | Stage 04 | `CancellationToken` + throttled D-Bus progress signals (`<=10 Hz`). |
| `XFER-06` | Configurable upload/download bandwidth limits | **Viable via Local Implementation** | P1 | Stage 04 | Token-bucket stream throttling in `transfer-engine`. |
| `XFER-07` | Exponential backoff with jitter & adaptive pacer | **Viable via Local Implementation** | P0 | Stage 04 | Per-account pacer on `403`/`429`/`5xx`, honoring `Retry-After` and 750 GB/day ceiling detection. |
| `XFER-08` | End-to-end checksum integrity verification | **Partially Viable** | P0 | Stage 04 | Fully viable for all binary files via `sha256Checksum`/`md5Checksum`; native Google Workspace documents and folders have no server-side checksums. |
| `XFER-09` | Offline/network loss detection & auto-resume | **Viable via Local Implementation** | P0 | Stage 04 | NetworkManager D-Bus (`org.freedesktop.NetworkManager`) + transport error backoff. |

### 2.5. Virtual Filesystem (FUSE3) & Cache (`VFS-01`..`VFS-09`)

| ID | Feature | Classification | Priority | Target Stage | Technical Mechanism & Constraints |
|---|---|---|---|---|---|
| `VFS-01` | Unprivileged FUSE3 mount & unmount | **Viable via Local Implementation** | P1 | Stage 07 | `fuser` + `fusermount3`, zero root privileges. |
| `VFS-02` | Browse full Drive without downloading contents | **Viable via Local Implementation** | P1 | Stage 07 | Metadata served from SQLite inode table; lazy directory refresh on cache miss. |
| `VFS-03` | On-demand streaming reads (HTTP Range + sparse cache) | **Dependent on Further Investigation** | P1 | Stage 06–07 | HTTP `Range` chunking is proven, but sparse-file hole-punching (`FALLOC_FL_PUNCH_HOLE`) and CoW space accounting behavior on Fedora Btrfs vs. ext4 require empirical validation (`H-04`). |
| `VFS-04` | Safe FUSE write support & async upload | **Partially Viable** | P1 | Stage 07 | Phase 07b (unlocked only after RO verification): writes stage locally, flush asynchronously with `headRevisionId`/revision-lineage conflict checks; POSIX `flock` is local-only and cloud persistence is asynchronous. |
| `VFS-05` | Selective offline availability (Pin / Unpin) | **Viable via Local Implementation** | P1 | Stage 06 | SQLite `pinned=true` prevents LRU eviction and triggers eager hydration. |
| `VFS-06` | Configurable cache size cap & LRU eviction | **Viable via Local Implementation** | P1 | Stage 06 | Two-phase eviction protocol respecting `pinned`, `dirty`, open FUSE handle refcounts, and min free disk space. |
| `VFS-07` | Google Docs `.gdoc`/`.gsheet`/`.gslides` stubs in FUSE | **Partially Viable** | P1 | Stage 07 | Read-only URL/desktop stubs; requires desktop MIME handler registration for seamless double-click browser opening across Nautilus/Dolphin/Thunar. |
| `VFS-08` | Open file handles & concurrent FUSE operations | **Dependent on Further Investigation** | P1 | Stage 07 | Requires dedicated testing of unlink-while-open, editor rename-over-open safe-save patterns (LibreOffice/Vim/VS Code), and kernel cache invalidation under concurrent sync. |
| `VFS-09` | Recovery after suspend, reboot & stale FUSE mount | **Viable via Local Implementation** | P1 | Stage 07 | Detect dead `ENOTCONN` mounts on startup, safe `fusermount3 -uz` on verified owned mountpoints, remount, and `PrepareForSleep(false)` delta sync. |

### 2.6. Linux Desktop Integration & Distribution (`LNX-01`..`LNX-11`)

| ID | Feature | Classification | Priority | Target Stage | Technical Mechanism & Constraints |
|---|---|---|---|---|---|
| `LNX-01` | Native GUI on Wayland & X11 (`egui`/`eframe`, ~0% idle) | **Partially Viable** | P0 | Stage 01–03 | Pure Rust native Wayland & X11 rendering works cleanly, but `AccessKit` accessibility IPC has documented CPU regressions on GNOME Wayland requiring empirical Stage 01/03 profiling & gating (`H-03`). |
| `LNX-02` | Decoupled background daemon (`systemd --user`) | **Viable via Local Implementation** | P0 | Stage 01, 08 | Runs independently of GUI lifecycle without root privileges. |
| `LNX-03` | D-Bus IPC API between daemon, GUI & CLI | **Viable via Local Implementation** | P0 | Stage 01, 08 | Pure Rust `zbus` on session bus (`org.clonedrive.Daemon1`). |
| `LNX-04` | Native desktop notifications | **Viable via Local Implementation** | P1 | Stage 08 | `notify-rust` / XDG Desktop Portal notifications. |
| `LNX-05` | System tray icon (SNI) | **Partially Viable** | P1 | Stage 08 | `ksni` works natively on KDE/COSMIC/Waybar/Xfce; vanilla GNOME requires AppIndicator extension — never sole UI entry point. |
| `LNX-06` | File manager browsing (Nautilus, Dolphin, Thunar) | **Viable via Local Implementation** | P1 | Stage 07 | Works natively via local mirror folders and FUSE3 mountpoints. |
| `LNX-07` | File manager sync emblems & context menus | **Dependent on Further Investigation** | P2 | Stage 08 | Requires optional DE-specific plugins (Nautilus extension, Dolphin KFileItemAction, Thunar Custom Actions) talking to daemon over D-Bus. |
| `LNX-08` | CLI for automation & diagnostics | **Viable via Local Implementation** | P1 | Stage 08 | `clap`-based `clonedrive-cli` with `--json` output and offline DB diagnostics. |
| `LNX-09` | Packaging: RPM (Fedora), DEB, AUR | **Viable via Local Implementation** | P1 | Stage 10 | Native packages bundling `systemd --user` unit, `.desktop`, icons, MIME handler. |
| `LNX-10` | Packaging: AppImage | **Partially Viable** | P2 | Stage 10 | Viable for portable GUI/daemon, with caveats around `systemd --user` registration and FUSE-inside-AppImage nesting. |
| `LNX-11` | Packaging: Flatpak | **Limited or Unavailable** | P3 | Stage 10 | Strict Flatpak sandbox blocks `/dev/fuse` and `fusermount3` host mounts; deferred for post-v1.0 evaluation (potentially GUI-only client). |

---

## 3. Verified Parity Summary Statistics (66 Capabilities)

| Classification | Total | P0 | P1 | P2 | P3 |
|---|---:|---:|---:|---:|---:|
| **Viable via Public API** (Fully Viable) | **17** | 12 | 5 | 0 | 0 |
| **Viable via Local Implementation** (Fully Viable) | **30** | 16 | 14 | 0 | 0 |
| **Partially Viable** | **10** | 5 | 3 | 2 | 0 |
| **Dependent on Further Investigation** | **4** | 0 | 2 | 2 | 0 |
| **Limited or Unavailable** | **5** | 0 | 0 | 1 | 4 |
| **Total Evaluated Capabilities** | **66** | **33** | **24** | **5** | **4** |

### Explicit P0 & P1 Viability Breakdown
- **P0 (33 mandatory core capabilities):**
  - **28 Fully Viable** (`12` via Public API + `16` via Local Implementation).
  - **5 Partially Viable** (`FM-13` Workspace export limits, `SYNC-08` non-atomic `headRevisionId` TOCTOU mitigation, `SYNC-10` duplicate sibling name disambiguation, `XFER-08` binary-only checksums, `LNX-01` AccessKit Wayland CPU profiling/gating).
  - **0 Dependent on Further Investigation**, **0 Limited or Unavailable**.
- **P1 (24 mandatory parity capabilities):**
  - **19 Fully Viable** (`5` via Public API + `14` via Local Implementation).
  - **3 Partially Viable** (`VFS-04` async FUSE write-back & local-only `flock`, `VFS-07` Workspace stubs MIME registration, `LNX-05` GNOME tray extension dependency).
  - **2 Dependent on Further Investigation** (`VFS-03` Btrfs/ext4 sparse hole-punching validation, `VFS-08` concurrent open-handle / editor safe-save FUSE semantics).
  - **0 Limited or Unavailable**.
- **P2 (5 enhancements):** `2` Partially Viable (`FM-15`, `LNX-10`), `2` Dependent on Further Investigation (`AUTH-08` pending Google OAuth/CASA classification, `LNX-07` DE emblem extensions), `1` Limited or Unavailable (`SYNC-04` push webhooks).
- **P3 (4 out-of-scope items):** `4` Limited or Unavailable (`FM-14`, `SYNC-13`, `SYNC-14`, `LNX-11`).
