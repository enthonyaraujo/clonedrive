# Technical Research — Native Linux Google Drive Client in Rust

[Português (Brasil)](../pt-BR/research/TECHNICAL_RESEARCH.md)

**Stage:** 00 — Research & Planning  
**Date:** 2026-12-08  
**Target Platform:** Linux (Primary validation environment: Fedora Linux 45 Workstation, Wayland/GNOME 51.1, Kernel 7.3.7)  
**Status:** Draft for Stage 00 Approval

> **Epistemic Discipline Notice:** Throughout this document, **Verified Facts (Observed)**, **Inferences**, **Technical Hypotheses**, **Unobserved / Limitations**, and **Architectural Decisions** are separated explicitly. No reverse-engineering claims, runtime traces, or benchmarks have been fabricated.

---

## 1. Executive Summary

This research investigates four primary technical foundations for building an independent, native, open-source Google Drive desktop client exclusively for Linux in Rust:

1. **Google Drive for Desktop (Windows Reference, v134.0.1.0):** Behavioral study combined with bounded, read-only static structural inspection of the locally supplied `GoogleDriveSetup.exe` via REA (Reverse Engineer Anything) MCP tools.
2. **REA & Ghidra MCP Toolchain Evaluation:** Verification of REA (`rea-agents v6.8.0`) and headless Ghidra (`12.1.4`) availability on this host, plus explicit ethical, legal, and scope boundaries.
3. **Rclone (`v1.75.2` inspected locally + upstream design):** Architectural study of Google Drive v3 integration, adaptive rate pacing, VFS caching, chunked transfers, bidirectional sync, and Google Workspace document handling.
4. **Linux Desktop & Kernel Platform Primitives:** Evaluation of FUSE3 (`fusermount3`), `inotify`, Secret Service (`oo7` / D-Bus), `systemd --user`, Wayland/X11, and file manager integration on Fedora 45.

Key headline findings shaping the entire project:
- **Official Client Packaging Structure vs. Our Native Rust Direction:** Static inspection of `GoogleDriveSetup.exe` v134.0.1.0 confirms Google's Windows installer distributes a ~457 MB uncompressed x64 installation containing a ~104 MB native executable (`GoogleDriveFS.exe`), a custom Dokan-derived kernel driver (`googledrivefs32452.sys` + `dokancc32452.dll`), AND Microsoft Edge WebView2 components (`WebView2Loader.dll`, `webview2_evergreen_bootstrap.exe`, and 603 HTML/JS/SVG UI assets). **Important epistemic boundary:** installer size and the presence of WebView2 establish on-disk packaging structure and UI technology stack only — they do **not** prove the official client's runtime RAM, CPU, or GPU consumption, which remains unobserved until measured in a controlled Windows VM. Building a pure-Rust daemon + native `egui`/`eframe` UI + Linux FUSE3 nonetheless aligns directly with our strict non-WebView, minimal-footprint Linux architecture.
- **2026 OAuth Reality (Proven Fact from Rclone v1.75.2 & Official Google Policy):** Rclone's official CLI documentation in `v1.75.2` explicitly states that its shared Google Drive `client_id` is being retired during 2026. Because full Google Drive access requires the restricted `auth/drive` scope, our architecture supports **Personal / Testing Mode** (for individual development and personal use without public verification) and **Bring Your Own Credentials (BYOC)** from Stage 02, while deferring any public bundled Client ID until Google's formal OAuth verification review determines the applicable CASA assessment requirements (without pre-assuming a specific CASA tier).
- **No Atomic Server-Side Optimistic Locking in Drive API v3:** Google Drive lacks server-enforced `If-Match`/ETag conditional locks on `files.update`. Pre-flight `headRevisionId` verification alone is **non-atomic** (subject to a TOCTOU race window between check and upload completion). Our sync engine MUST combine pre-flight `headRevisionId` checks with **post-upload revision-lineage verification**, conservative version preservation, and non-destructive conflict copies whenever concurrent edits or ambiguity occur.

---

## 2. Host & Reference Environment Observations

### 2.1. Verified Facts (Observed on Local Machine)

| Property | Observed Value |
|---|---|
| Operating System | Fedora Linux 45 (Workstation Edition) |
| Kernel | `7.3.7-300.fc45.x86_64` (`x86_64`) |
| Desktop Environment | GNOME Shell 51.1 on Wayland (`XDG_CURRENT_DESKTOP=GNOME`, `XDG_SESSION_TYPE=wayland`) |
| CPU / RAM | 13th Gen Intel Core i5-13420H (12 logical CPUs), 15 GiB RAM |
| Home Filesystem | Btrfs over LUKS (`/dev/mapper/luks-...`) |
| Rust Toolchain | `rustc 1.99.1`, `cargo 1.99.1` |
| FUSE Support | `/dev/fuse` present (`crw-rw-rw-`), `/usr/bin/fusermount3` installed |
| Rclone | `rclone v1.75.2` installed at `/usr/bin/rclone` |
| System Utilities | `sqlite3`, `perf`, `valgrind`, `busctl`, `dbus-send`, `secret-tool`, `systemd-analyze`, `7z` |
| Missing Profiling Tools | `heaptrack`, `hyperfine`, `pidstat` (`sysstat`) — not installed yet |
| Workspace Git State | `/home/enthony/GitHub/google-drive-linux` has **no local `.git` directory**; `git rev-parse --show-toplevel` resolves to `/home/enthony` (parent directory). Stage 01 MUST run `git init` inside the project root and add `GoogleDriveSetup.exe` to `.gitignore` before any commits. |

---

## 3. Google Drive for Desktop — Behavioral & Structural Analysis

### 3.1. Functional & Behavioral Reference Model (Public Documentation & Known Architecture)

Google Drive for Desktop (Windows/macOS) defines the functional benchmark for desktop cloud storage clients across two complementary paradigms:

1. **Stream Mode (Virtual Drive):**
   - Exposes the user's cloud tree (My Drive, Shared Drives, Computers) via an OS-mounted virtual drive (`G:\` on Windows via Dokan / Cloud Files API; macOS via File Provider API).
   - Stores only metadata locally in a SQLite database; file bytes are hydrated on demand upon read/open and evicted via LRU cache policies unless explicitly marked **Available Offline** (pinned).
   - Native Google Workspace documents (`Docs`, `Sheets`, `Slides`) appear as tiny pointer stub files (`.gdoc`, `.gsheet`, `.gslides`) containing resource IDs/URLs that launch the default web browser when opened.
2. **Mirror Mode (Local Bidirectional Sync):**
   - Stores physical copies of all selected folders on the local disk and continuously synchronizes bidirectional changes.
   - Enables full offline access without relying on virtual drive hydration, at the cost of local disk space.
3. **Operational Behaviors:**
   - **Multi-Account Support:** Supports up to 4 concurrent accounts with isolated local caches, roots, and mount points.
   - **Change Detection:** Combines local OS filesystem events (`ReadDirectoryChangesW` on Windows; `FSEvents` on macOS) with cloud delta streams (`changes.list` / internal push sync).
   - **Conflict Handling:** Preserves both versions by creating conflict-labeled sibling files when concurrent modifications occur, rather than silently dropping local edits.
   - **Background Execution & Tray:** Runs continuously in the background independently of the settings/status UI window; surfaces activity, transfer progress, pause/resume, and error alerts through a system tray/menu-bar icon and native notifications.

### 3.2. REA Static Inspection of `GoogleDriveSetup.exe` (Authorized, Bounded, Read-Only)

#### Compliance & Scope Boundary
- **Authorization:** The binary `/home/enthony/GitHub/google-drive-linux/GoogleDriveSetup.exe` was explicitly provided in the workspace by the user for Stage 00 architectural/component research.
- **Strict Boundaries Enforced:**
  - Performed **only** read-only PE structural metadata inspection via REA MCP target-free analyzers and in-memory ZIP Table-of-Contents (TOC) enumeration of embedded `RT_RCDATA` resource containers.
  - **No files were extracted to disk.**
  - **No proprietary binaries were decompiled or executed.**
  - **No proprietary code, graphical assets, credentials, private API endpoints, or internal protocols were copied or inspected.**
  - REA is used **exclusively** as a Stage 00 research instrument and will **never** be a build or runtime dependency of our product.

#### Verified Facts (Observed via REA MCP Tools)

| Artifact / Inspection | Evidence ID / Method | Observed Result |
|---|---|---|
| Target Identity | `ev_67867b30f7ff07b0e1167c7e0c93e3eef5e8f6ff4228444f417983b78f389bd8` | Path: `/home/enthony/GitHub/google-drive-linux/GoogleDriveSetup.exe`<br>Size: `280,797,848` bytes (~267.8 MiB)<br>SHA-256: `2e723b70b0f6693fb4c9b5e63dc1f484e4874f5a8cbdd2c28c5c392517f95f8e`<br>Format: PE32+ (`x86_64`, Windows GUI subsystem 6.0) |
| Version Metadata | `7z l` PE headers | Internal/Original Name: `GoogleDriveFSSetup.exe`<br>FileVersion / ProductVersion: `134.0.1.0`<br>Company: `Google LLC.`, Created: `2026-11-09 16:44:01` |
| Authenticode Certificate Table | `ev_67867b30...` (`inspect_pe_certificates`) | 1 PKCS#7 `signedData` entry (10,392 bytes at offset `280787456`). Signer subject: `organizationName=Google LLC, commonName=Google LLC`, issued by `DigiCert Trusted G4 Code Signing RSA4096 SHA384 2021 CA1` (valid `2024-04-08` to `2027-04-10`), timestamped by DigiCert 2026 responder. *(Cryptographic chain/digest verification not performed by REA.)* |
| PE Import Table | `ev_1b50a2e9...` (`inspect_pe_imports`) | 10 standard Windows system DLLs (`KERNEL32.dll` 183, `USER32.dll` 51, `ADVAPI32.dll` 29, `GDI32.dll` 18, `SHLWAPI.dll` 5, `SETUPAPI.dll` 5, `ole32.dll` 4, `SHELL32.dll` 3, `COMCTL32.dll` 1, `dbghelp.dll` 1); 0 delay-load DLLs; pefile imphash `13b7f37a18e2fee681675ceb37ae74cc`. |
| PE Export Table | `ev_488ad90c...` (`inspect_native_exports`) | Export DLL name `GoogleDriveFSSetup.exe`; 4 ICU data exports (`uprv_getICUData_bcp47`, `currmeta`, `custom`, `langinfo`). |
| PE Load Config & TLS | `ev_983d8b65...` (`inspect_pe_load_config`) | 2 TLS callbacks in `.text`; `IMAGE_GUARD_CF_INSTRUMENTED` flag present (inferred CFG linker flag). |
| Byte Entropy Profile | `ev_7698b067...` (`inspect_byte_entropy`, 64 KiB blocks) | Overall Shannon entropy: `7.9829` across 4,285 blocks; 3 contiguous high-entropy runs (`>=7.2`) spanning offsets `12.5 MB–141.6 MB`, `141.7 MB–278.8 MB`, and `278.9 MB–280.8 MB`, corresponding directly to the compressed `.rsrc` payloads. |
| PE Resource Directory | `ev_40b6b7b1...` (`inspect_pe_resources`) | 22 resources examined completely; `.rsrc` spans `268,904,936` bytes (~95.8% of the installer). Contains 7 `RT_RCDATA` (type ID `10`) payloads, all starting with ZIP magic bytes `PK\x03\x04`. |

#### Verified Component Inventory of Embedded `RT_RCDATA` ZIP Payloads (Read-Only TOC)

| RCDATA ID | Compressed Size | Uncompressed Size | Entries | Observed Top-Level Components |
|---|---|---|---|---|
| `101` | 129,164,211 B | 457,452,880 B | 619 | x64 application bundle (`GoogleDriveFS.exe` 103.9 MB, `drivefsext.dll` 32.4 MB, `x86/drivefsext.dll` 30.0 MB, `account_export_tool.exe` 31.2 MB, `diagnostic_tool.exe` 30.6 MB, `switchblade_host.exe` 25.6 MB, `dfd_mcp_server.exe` 22.9 MB, `crashpad_handler.exe` 1.15 MB, `dokancc32452.dll` 626 KB, `WebView2Loader.dll` 162 KB, `drive_fs/docs/sheets/slides.ico`, `config/` (1 entry), `html/` (603 localized JS/SVG UI files)) |
| `104` | 126,889,053 B | 450,210,273 B | 619 | Parallel architecture bundle (ARM64 Windows — contains `x64/drivefsext.dll` alongside native `drivefsext.dll` and 97.7 MB `GoogleDriveFS.exe`) |
| `102` | 4,335,418 B | 12,177,560 B | 1 | `uninstall.exe` |
| `103` | 5,987,604 B | 13,283,768 B | 1 | `UpdaterSetup.exe` |
| `231` | 147,931 B | 405,216 B | 1 | `googledrivefs32452.sys` (kernel virtual filesystem driver — arch 1) |
| `232` | 148,078 B | 419,048 B | 1 | `googledrivefs32452.sys` (kernel virtual filesystem driver — arch 2) |
| `251` | 1,578,067 B | 1,683,424 B | 1 | `webview2_evergreen_bootstrap.exe` (Microsoft Edge WebView2 runtime bootstrapper) |

#### Inferences from Structural Evidence
1. **Multi-Process Separation:** Google Drive for Desktop separates its core sync/VFS runtime (`GoogleDriveFS.exe`) from shell integration (`drivefsext.dll`), diagnostics (`diagnostic_tool.exe`), account export (`account_export_tool.exe`), crash reporting (`crashpad_handler.exe`), and auxiliary host services (`switchblade_host.exe`, `dfd_mcp_server.exe`).
2. **WebView2-Based UI Layer (Packaging Observation Only):** The presence of `WebView2Loader.dll`, `webview2_evergreen_bootstrap.exe`, and 603 localized files under `html/` (e.g., `home_dialog__*.js`) indicates that the Windows desktop UI bundles Microsoft Edge WebView2 assets alongside native executables (~457 MB uncompressed x64 payload on disk). **Explicit Limitation:** on-disk payload size and the presence of WebView2 do **not** establish or prove the runtime RAM, CPU, or GPU footprint of `GoogleDriveFS.exe` during execution; actual runtime resource consumption of the official Windows application remains **unobserved** pending controlled Windows VM measurement.
3. **Kernel/User-Space VFS Bridge:** The pairing of `googledrivefs32452.sys` and `dokancc32452.dll` indicates a custom-signed Dokan-based virtual filesystem driver on Windows (used alongside or as fallback to Windows Cloud Files API). On Linux, the idiomatic, rootless equivalent is **FUSE3 (`/dev/fuse` + `fusermount3`)**, requiring zero custom kernel modules.

#### Unobserved / Limitations
- **No Windows VM Runtime Testing Executed in Stage 00:** No Windows VM image or runtime harness is present on this Fedora host. Live behavioral observation of Google Drive for Desktop (exact RAM/CPU measurements, conflict copy naming edge cases, network retry cadence, offline pin UX) remains **unobserved** in Stage 00 and is scheduled as an optional validation reference using a dedicated Windows VM with synthetic test accounts if needed during Stage 05/07/09.
- **No Decompilation Performed:** Internal sync state machine details inside `GoogleDriveFS.exe` were intentionally not decompiled to strictly respect license/ToS boundaries.

---

## 4. REA (Reverse Engineer Anything) & Ghidra MCP Evaluation

### 4.1. Verified Facts (Observed via `binary_session`)

| Component | Status | Observed Details |
|---|---|---|
| REA MCP Server | **Connected & Operational** | `rea-agents v6.8.0` (`negotiated_protocol_version: 2026-07-28`), exposing **229 MCP tools** and 175 CLI commands. |
| Target-Free Portable Analyzers | **Available** | `inspect_pe_certificates`, `inspect_pe_imports`, `inspect_pe_resources`, `inspect_pe_load_config`, `inspect_native_exports`, `inspect_byte_entropy`, `rea-artifact-graph` (5/6 ops), `rea-dotnet-static` (3/3 ops). |
| Ghidra Provider | **Available & Verified** | Ghidra `12.1.4` at `/home/enthony/.local/opt/ghidra_12.1.4_PUBLIC` with `analyzeHeadless`, Linux `x86_64` native decompiler, and OpenJDK `25.0.5.1` (`/usr/lib/jvm/java-25-openjdk/bin/java`). |
| Other Deep Providers | **Unavailable / Unconfigured** | `hopper` (`executable_missing`), `ida` (`not_configured`), `kuna` (`not_configured`), `native-macos` (`unsupported_host`). |

### 4.2. Architectural Assessment of REA Role

- **Value as Research Tool:** REA provides structured, content-addressed Evidence records (`evidence_id`, SHA-256 digests, explicit limitations, observed vs. inferred tagging), preventing hallucinated binary claims and integrating cleanly with MCP agents and headless Ghidra when authorized analysis of open/owned binaries is required (e.g., auditing our own compiled Rust ELF binaries in Stage 09 via `inspect_rust_binary`, `inspect_elf_notes`, `inspect_binary_hardening`!).
- **Strict Non-Dependency Rule:** Neither REA nor Ghidra will appear anywhere in `Cargo.toml`, runtime binaries, or packaging scripts.

---

## 5. Rclone Open-Source Reference Study

### 5.1. Verified Facts (Observed in Local `rclone v1.75.2` + Upstream Architecture)

Rclone (`github.com/rclone/rclone`, MIT license) is the gold-standard open-source reference for interacting with the Google Drive v3 API on Linux. Studying its flags, defaults, and battle-tested workarounds reveals critical pitfalls every Drive client must solve:

1. **ID-Anchored Object Model vs. Virtual Directory Cache:**
   - Google Drive is a flat object store keyed by opaque `fileId` strings; paths are computed via `parents` pointers.
   - Rclone caches directory trees (`--dir-cache-time`, default `5m`) and refreshes them incrementally via `changes.list` (`--poll-interval`, default `1m`) instead of repeatedly crawling `files.list`.
2. **Adaptive Rate Pacing (`pacer`):**
   - Rclone wraps every Drive HTTP call in a token-bucket + adaptive backoff pacer (`--drive-pacer-min-sleep`, `--drive-pacer-burst`).
   - On HTTP `403` (`rateLimitExceeded` / `userRateLimitExceeded`) or `429` (`Too Many Requests`), the pacer exponentially backs off with jitter and globally slows concurrent callers rather than letting threads hammer the API.
3. **Resumable Chunked Uploads & Quotas:**
   - Switches to resumable chunked upload above `--drive-upload-cutoff` using power-of-2 chunk sizes >= 256 KiB (`--drive-chunk-size`). Larger chunks improve throughput at the cost of RAM buffering per concurrent transfer.
   - Explicitly tracks Google's undocumented rolling 24-hour limits (**750 GiB/day upload**, **10 TiB/day download**) via `--drive-stop-on-upload-limit` / `--drive-stop-on-download-limit` to avoid pointless retry storms.
4. **HTTP/2 Compatibility Caveat (`--drive-disable-http2`):**
   - Observed directly in `rclone v1.75.2 help backend drive`: Rclone still documents an issue with Google Drive and HTTP/2 (disabling HTTP/2 by default for Drive with a toggle). Our `drive-api` crate should test HTTP/2 vs HTTP/1.1 under heavy concurrent upload/download load and expose an explicit config fallback (`force_http1`).
5. **VFS Cache Architecture (`rclone mount`):**
   - Four modes (`off`, `minimal`, `writes`, `full`), with `full` required for reliable POSIX random read/write workloads (media players, SQLite, LibreOffice, editors doing rename-on-save).
   - Uses sparse local cache files, asynchronous write-back (`--vfs-write-back`, default `5s`), bounded cache eviction (`--vfs-cache-max-size`, `--vfs-cache-max-age`, `--vfs-cache-min-free-space`), and doubling range-request chunk sizes (`--vfs-read-chunk-size`, default `128M`) to balance latency and API call counts.
6. **Bidirectional Sync (`rclone bisync`) Lessons:**
   - `bisync` relies on saved path listings (`Path1`/`Path2`) and explicitly warns users about data-loss risks and `--resync` recovery requirements.
   - Crucial safety mechanisms worth adopting (and improving upon): `--max-delete` safety threshold against mass deletion, conflict preservation (`--conflict-loser num` / `--conflict-suffix`), explicit lock files, and `--recover` after interruption.
   - **Where our Rust engine will surpass `rclone bisync`:** Instead of batch path-listing diffs, our daemon maintains a persistent **ID-anchored SQLite 3-way state machine** (`base_state` × `local_observed` × `remote_observed`) updated continuously via `inotify` and `changes.list`, eliminating blind resyncs and properly tracking file renames/moves.
7. **Google Workspace Native Documents & Edge Cases:**
   - Supports configurable export formats (`--drive-export-formats`, default `docx,xlsx,pptx,svg`), skipping non-exportable docs (`Forms`), handling shortcuts (`--drive-skip-shortcuts`, `--drive-skip-dangling-shortcuts`), `acknowledgeAbuse` (`cannotDownloadAbusiveFile`), `resourceKey` link-shared files, `use_trash` (default `true` — soft delete to Drive Trash), and `--drive-fast-list-bug-fix` (working around Drive's `(A in parents) or (B in parents)` query bug).
8. **Shared OAuth `client_id` Retirement (2026 Verified Fact):**
   - Directly observed in `rclone v1.75.2`: *"The shared client_id is being retired and will stop working during 2026, so creating your own is now strongly recommended."* This proves that relying solely on a single shared open-source OAuth Client ID is an existential operational risk.

---

## 6. Linux Desktop & Kernel Integration Research (Fedora Priority)

### 6.1. Verified Platform Realities & Architectural Implications

1. **Wayland & X11 Compatibility:**
   - Fedora 45 defaults to GNOME Shell 51.1 on Wayland; KDE Plasma 6 and COSMIC also default to Wayland, while Xfce/i3/legacy environments remain on X11.
   - `eframe`/`egui` via `winit` supports native Wayland and X11 simultaneously. However, **AccessKit** (enabled by default in `eframe`) has documented high-CPU regressions under GNOME Wayland during pointer/scroll events due to D-Bus accessibility tree flooding. We MUST benchmark AccessKit on Fedora 45 GNOME Wayland in Stage 01/03 and make sure our reactive loop never causes continuous repaints when idle.
2. **System Tray Fragmentation:**
   - KDE Plasma, COSMIC, Sway/Waybar, and Xfce support the Freedesktop **StatusNotifierItem (SNI)** protocol over D-Bus (`ksni` crate).
   - Vanilla Fedora GNOME Shell **does not render SNI tray icons by default** unless the user installs an extension (e.g., *AppIndicator and KStatusNotifierItem Support*).
   - **Architectural Decision:** Implement optional SNI tray support via `ksni` when a `StatusNotifierWatcher` is present on D-Bus, **never** rely on the tray as the sole way to reach the UI or observe errors; pair it with native desktop notifications (`org.freedesktop.Notifications` / XDG Portal) and standard desktop launcher activation.
3. **FUSE3 & Unprivileged Mounting:**
   - `/dev/fuse` and `fusermount3` are available out-of-the-box on Fedora 45 without root privileges.
   - **Flatpak Sandbox Limitation:** Running a FUSE daemon *inside* a strict Flatpak sandbox is blocked by `/dev/fuse` isolation and `fusermount3` setuid/LSM restrictions (SELinux on Fedora, AppArmor on Ubuntu). Therefore, primary distribution MUST target native packages (**RPM** for Fedora, **DEB** for Ubuntu/Debian, **AUR** for Arch Linux), with Flatpak deferred to Stage 10 evaluation (potentially GUI-only or host-daemon companion).
4. **File Manager Integration (Nautilus, Dolphin, Thunar):**
   - Mounting via FUSE under a standard XDG/home location (e.g., `~/Google Drive/<account>` or `$XDG_RUNTIME_DIR` symlinked cleanly) makes files immediately browsable in Nautilus, Dolphin, Thunar, and every POSIX CLI tool without custom file-manager plugins.
   - Optional Phase 2 shell enhancements (emblems/sync badges and context menu items like "Copy Drive Link" / "Make Available Offline") require per-file-manager bridges (Nautilus Python/C extension, Dolphin KIO/KFileItemAction, Thunar Custom Actions) communicating with our daemon over D-Bus — strictly optional and decoupled from core sync.
5. **Local Filesystem Monitoring (`inotify`) Limits:**
   - On Linux, `notify` uses `inotify`, which requires one watch descriptor per directory (not per file). Fedora defaults `fs.inotify.max_user_watches` generously (typically 524,288 on modern systemd/Fedora), but massive repositories (`node_modules`, build trees) can exhaust user watch limits.
   - **Architectural Decision:** Support `.clonedriveignore`-style exclusions, monitor `ENOSPC` watch-creation errors explicitly, alert the user with actionable remediation (`sysctl fs.inotify.max_user_watches`), and maintain periodic reconciliation as a safety net against dropped inotify queue overflow (`IN_Q_OVERFLOW`) events.
6. **XDG Base Directories & `systemd --user`:**
   - Config: `$XDG_CONFIG_HOME/clonedrive/` (`~/.config/clonedrive/`)
   - State & SQLite DBs: `$XDG_STATE_HOME/clonedrive/` (`~/.local/state/clonedrive/`)
   - Evictable Content Cache: `$XDG_CACHE_HOME/clonedrive/` (`~/.cache/clonedrive/`)
   - Runtime Sockets/Locks: `$XDG_RUNTIME_DIR/clonedrive/`
   - Background Service: `~/.config/systemd/user/clonedrived.service` (or packaged `/usr/lib/systemd/user/clonedrived.service`) managed cleanly without root.

---

## 7. Summary of Research Decisions & Open Hypotheses

### 7.1. Confirmed Architectural Decisions (from Stage 00 Research)
- **AD-R01:** Build a headless Rust daemon (`clonedrived`) + separate native `egui`/`eframe` GUI (`clonedrive-gui`) + CLI (`clonedrive-cli`) communicating exclusively over session D-Bus (`zbus`).
- **AD-R02:** Replace Rclone-style path-listing `bisync` with an **ID-anchored SQLite 3-way reconciliation engine** coupled to `inotify` + per-drive `changes.list` cursors.
- **AD-R03:** Support **Personal / Testing Mode** (for individual development) and **BYOC OAuth credentials** from Day 1 (Stage 02), while treating any future public distribution with bundled project credentials as contingent on Google's official OAuth verification and CASA tier classification (Stage 10), without assuming a specific CASA tier in advance.
- **AD-R04:** Implement FUSE3 progressively — **read-only streaming first**, transitioning to write-back staging only after full crash-recovery and conflict-preservation verification.
- **AD-R05:** Prioritize native Linux packages (RPM/DEB/AUR) over Flatpak due to FUSE3 sandbox constraints.

### 7.2. Open Technical Hypotheses to Validate in Implementation Stages
- **H-01:** Idle daemon RSS can stay within `10–30 MB` and idle GUI RSS within `30–80 MB` with `egui`/`eframe` + `rusqlite` + `tokio` on Fedora 45 Wayland (to be measured empirically in Stages 01, 03, and 09).
- **H-02:** Google Drive API v3 over HTTP/2 with `reqwest`/`hyper`/`rustls` may exhibit stream-reset or throughput stalls under high concurrency (as observed in Rclone's `--drive-disable-http2`); will be tested experimentally in Stage 04.
- **H-03:** `eframe` with `AccessKit` enabled may elevate idle/scroll CPU on GNOME 51.1 Wayland; requires targeted profiling in Stage 03 before finalizing feature flags.
- **H-04:** Sparse-file block caching on Btrfs (Fedora default) interacts cleanly with CoW and reflink/hole-punching (`fallocate(FALLOC_FL_PUNCH_HOLE)`); needs verification on both Btrfs and ext4 in Stage 06/07.

---

## 8. Primary Reference Sources

- Google Drive API v3 Documentation: `https://developers.google.com/workspace/drive/api`
- Google Drive Changes API Guide: `https://developers.google.com/workspace/drive/api/guides/manage-changes`
- Google Drive Upload Guide: `https://developers.google.com/workspace/drive/api/guides/manage-uploads`
- Google Drive OAuth Scopes & Verification: `https://developers.google.com/workspace/drive/api/guides/api-specific-auth`
- Google Drive API Terms of Service: `https://developers.google.com/workspace/drive/api/terms`
- Rclone Source & Local CLI (`v1.75.2`): `https://github.com/rclone/rclone`, `https://rclone.org/drive/`
- REA — Reverse Engineer Anything (`rea-agents v6.8.0`): `https://github.com/morluto/rea`, `https://rea.tools/`
- FUSE for Rust (`fuser`): `https://github.com/cberner/fuser`
- Google Drive for Desktop Windows Installer (`GoogleDriveSetup.exe` v134.0.1.0, SHA-256 `2e723b70b0f6693fb4c9b5e63dc1f484e4874f5a8cbdd2c28c5c392517f95f8e`, static read-only metadata inspection via REA).
