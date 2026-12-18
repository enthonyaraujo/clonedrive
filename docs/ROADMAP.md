# Implementation Roadmap — Stages 00 to 10

[Português (Brasil)](pt-BR/ROADMAP.md)

**Project:** Native Linux Google Drive Client in Rust  
**Date:** 2026-12-08  
**Methodology:** Incremental, stage-gated delivery. Each stage requires all 10 governance items (Objectives, Requirements, Architecture, Dependencies, Risks, Acceptance Criteria, Tests, Validation Evidence, Open Items, Documentation) before advancing.

---

## Stage 00 — Research & Planning (Refined — Awaiting Final Sign-Off)

1. **Objectives:** Complete technical research, Google API feasibility audit, functional parity matrix, traceability matrix, software architecture, tech stack validation, STRIDE threat model, performance protocol, test strategy, roadmap, and Trello board organization.
2. **Requirements:** Zero product code written; strict separation of proven facts, inferences, hypotheses, and limitations; authorized read-only REA inspection of `GoogleDriveSetup.exe`; no fabricated measurements; Trello workflow integrated in `AGENTS.md` and `HANDOFF.md`.
3. **Architecture:** Refined 11-crate Cargo Workspace (`core`, `ipc`, `storage`, `auth`, `drive-api`, `transfer-engine`, `sync-engine`, `filesystem`, `daemon`, `desktop`, `cli`).
4. **Dependencies:** Research & governance tools only (`rea` MCP, local `rclone v1.75.2`, Fedora 45 utilities, Trello MCP).
5. **Risks:** OAuth restricted-scope verification & undetermined CASA classification for bundled credentials; lack of serverless push webhooks; non-atomic `headRevisionId` TOCTOU window; `exportLinks` server-side conversion limits; Flatpak FUSE sandbox incompatibility; parent directory git repo hazard.
6. **Acceptance Criteria:** All Stage 00 deliverables refined, cross-consistent, mapped in `docs/audits/TRACEABILITY_MATRIX.md`, organized on Trello (`T0.1`–`T10.3`), and approved by maintainer.
7. **Test Strategy:** Programmatic audit of parity/traceability counts and document cross-reference integrity.
8. **Validation Evidence:** REA Evidence IDs (`ev_67867b30...`, `ev_1b50a2e9...`, `ev_40b6b7b1...`, `ev_983d8b65...`, `ev_7698b067...`, `ev_488ad90c...`), local Fedora 45 / `rclone v1.75.2` observations, verified 66-capability parity counts, and Trello board `https://trello.com/b/sF4gup9J/google-drive-linux`.
9. **Open Items:** Maintainer final sign-off on Stage 00 refinements & Trello organization; decision on official project/binary names & open-source SPDX license before Stage 01 begins.
10. **Documentation:** All 10 Stage 00 deliverables + `docs/audits/TRACEABILITY_MATRIX.md` + `HANDOFF.md`.
- **Trello Tasks:** `T0.1`, `T0.2`, `T0.3`.

---

## Stage 01 — Project Foundation & Design System

1. **Objectives:** Initialize dedicated Git repository inside workspace (preserving `GoogleDriveSetup.exe` out of git via `.gitignore`), scaffold the 11-crate Cargo workspace, configuration/XDG layer, structured redacted logging, CI pipeline, and initial `egui` Design System shell.
2. **Requirements:** Clean workspace build on Fedora 45; zero warnings; `tracing` secret-redaction filter; `desktop` cold launch `< 1s` with reactive 0% idle CPU/GPU; Light/Dark/Auto theme + EN/PT-BR i18n scaffolding; `daemon` <-> `desktop`/`cli` hello-world over D-Bus.
3. **Architecture / Crates:** `core`, `ipc`, `storage` (migration harness), `daemon`, `desktop`, `cli`.
4. **Dependencies:** `tokio`, `zbus`, `serde`, `toml`, `directories`, `tracing`, `tracing-subscriber`, `thiserror`, `anyhow`, `clap`, `egui`, `eframe`, `rusqlite`.
5. **Risks:** `eframe` + `accesskit` idle/scroll CPU overhead on GNOME 51.1 Wayland; MSRV alignment across crates.
6. **Acceptance Criteria:** `cargo fmt`, `clippy -D warnings`, `test`, `deny`, `audit` green in CI; D-Bus ping works between `daemon`, `desktop`, and `cli`; idle GUI repaint counter == 0; Design System component gallery renders cleanly on Wayland & X11.
7. **Test Strategy:** Unit tests for config/XDG/redaction/i18n; D-Bus smoke test; Wayland idle repaint audit.
8. **Validation Evidence:** CI run log, startup latency measurement, idle repaint count & RSS reading on Fedora 45.
9. **Open Items:** Confirm final crate/binary naming and SPDX license choice.
10. **Documentation:** `README.md`, `CONTRIBUTING.md`, `docs/architecture/DESIGN_SYSTEM.md`, `CHANGELOG.md`.

---

## Stage 02 — Authentication & Multi-Account Isolation

1. **Objectives:** Implement secure OAuth 2.0 + PKCE browser login, Personal / Testing Mode & BYOC credential wizard, automatic token refresh, revocation/logout, Secret Service (`oo7`) storage, and strict multi-account isolation.
2. **Requirements:** Loopback `127.0.0.1` single-use listener; PKCE S256 & `state` validation; zero plaintext tokens on disk; serialized refresh lock per account; per-account DB/cache directory creation (`0700`); explicit UX messaging for Testing-mode 7-day refresh token expiration.
3. **Architecture / Crates:** `auth`, `storage`, `ipc`, `daemon`, `desktop` (Accounts view), `cli` (`auth login/logout/list`).
4. **Dependencies:** `oo7`, `secrecy`, `zeroize`, `sha2`, `rand`, `base64`, `reqwest` (`rustls`), `open`.
5. **Risks:** Secret Service locked/absent on minimal WMs; Testing-mode 7-day refresh token expiration (clearly documented in Personal/BYOC guide).
6. **Acceptance Criteria:** Login/refresh/logout verified end-to-end against real Google OAuth (isolated test account in Personal/Testing mode) & mock OAuth server; verified zero token strings in `TRACE` logs; 2+ concurrent accounts isolated cleanly.
7. **Test Strategy:** Unit tests for PKCE/state/redaction; mock OAuth server tests (`401`, `invalid_grant`, concurrent refresh race); live smoke test with test account.
8. **Validation Evidence:** Automated test report + log grep audit proving zero secret leakage + Fedora GNOME Keyring `secret-tool` inspection.
9. **Open Items:** Document step-by-step Personal Mode & BYOC Google Cloud Console guide for users.
10. **Documentation:** `docs/security/OAUTH_BYOC_GUIDE.md`, updated `CHANGELOG.md`.
- **Trello Tasks:** `T2.1`, `T2.2`, `T2.3`.

---

## Stage 03 — Cloud File Manager & Drive API v3 Client

1. **Objectives:** Build the typed `drive-api` client and full cloud file manager across daemon, GUI, and CLI.
2. **Requirements:** Browse My Drive, Shared with me, Shared Drives, Recents, Starred, Trash; search & sort; list/grid views; create folder, rename, move, copy, trash, restore, confirmed permanent delete; properties & permissions; Google Workspace doc browser-open & export (`files.export` <=10 MiB + best-effort `exportLinks` fallback validating `Content-Type` + graceful browser fallback on server export limits); storage quota display; basic single-file upload/download wired cleanly for Stage 04 expansion.
3. **Architecture / Crates:** `drive-api`, `storage` (`remote_nodes`), `ipc`, `daemon`, `desktop`, `cli`.
4. **Dependencies:** `reqwest`, `serde_json`, `chrono`/`time`.
5. **Risks:** Drive duplicate filenames, shortcut resolution & cycles, Shared Drives `supportsAllDrives` edge cases, 10k-file folder rendering performance in `egui`.
6. **Acceptance Criteria:** All P0/P1 File Manager matrix items (`FM-01`..`FM-13`) functional in GUI and CLI; virtualized list handles 10,000 items smoothly; Workspace export handles both `<=10 MiB` and `>10 MiB` paths.
7. **Test Strategy:** Build `tests/fake_drive` v3 mock server; contract tests for every endpoint, pagination, duplicate names, shortcuts, Shared Drives, and permissions.
8. **Validation Evidence:** Mock contract suite pass + live test-account validation + GUI frame-time check on 10k items.
9. **Open Items:** Thumbnail disk cache tuning.
10. **Documentation:** `docs/architecture/DRIVE_API_CLIENT.md`.

---

## Stage 04 — Persistent Transfer Engine

1. **Objectives:** Build resilient, resumable, bounded-concurrency upload and download engine with persistent SQLite queues, bandwidth limits, checksum validation, and adaptive API pacing.
2. **Requirements:** Resumable uploads (256 KiB aligned, 8 MiB default chunks, `308` resume); resumable HTTP `Range` downloads with atomic `.part` -> `fsync` -> `rename`; persistent job recovery across restarts; per-file & global progress over D-Bus; safe cancellation; configurable speed limits; exponential backoff + jitter on `403`/`429`/`5xx`; 750 GB/day limit detection; SHA-256/MD5 integrity verification; NetworkManager offline awareness.
3. **Architecture / Crates:** `transfer-engine`, `drive-api` (adaptive pacer), `storage` (`transfer_jobs`), `ipc`, `daemon`, `desktop` (Transfers view), `cli` (`transfers` subcommands).
4. **Dependencies:** `md-5`, `sha2`, `tempfile`, `tokio-util` (`CancellationToken`).
5. **Risks:** HTTP/2 stream stalls on Drive uploads (evaluate `http1_only` toggle); resumable session URI expiration (>7 days).
6. **Acceptance Criteria:** 2 GiB resumable upload/download survives simulated TCP drop and `SIGKILL` with flat RAM and exact checksum match; rate-limit storm triggers backoff without failures; Transfers GUI stays >=60 FPS during 4 concurrent transfers.
7. **Test Strategy:** Fault-injection tests (mid-chunk drop, `SIGKILL`, `ENOSPC`, `429`/`403` storms, corrupt checksum mismatch) against `fake_drive`.
8. **Validation Evidence:** Fault-injection test logs, RSS trace during 2 GiB transfer, HTTP/2 vs HTTP/1.1 experiment record.
9. **Open Items:** Tune default chunk size vs memory budget.
10. **Documentation:** `docs/architecture/TRANSFER_ENGINE.md`.

---

## Stage 05 — Bidirectional Sync Engine

1. **Objectives:** Implement the ID-anchored 3-way bidirectional sync engine with local `inotify` monitoring, per-drive `changes.list` cursors, selective sync, exclusions, conflict preservation, and mass-deletion protection.
2. **Requirements:** Mirror & selective sync roots; `.clonedriveignore` exclusions; pause/resume/manual sync; two-stage non-atomic `headRevisionId` conflict protection (pre-flight check + post-upload `revisions.list` lineage verification + conservative `keepForever`/conflict-copy preservation); deterministic duplicate-name disambiguation; move/rename detection without re-upload; mass-deletion safety gate (>50 files or >20%); periodic full reconciliation; `inotify` overflow & watch-limit recovery.
3. **Architecture / Crates:** `sync-engine`, `storage` (`sync_roots`, `sync_state`, `change_cursors`, `conflicts`), `transfer-engine`, `ipc`, `daemon`, `desktop` (Sync & Conflicts views), `cli` (`sync` subcommands).
4. **Dependencies:** `notify`, `notify-debouncer-full`, `globset`/`ignore`.
5. **Risks:** Symlink/path-traversal edge cases; editor atomic-save burst races (`rename` over existing file); `inotify` watch exhaustion on huge trees.
6. **Acceptance Criteria:** Zero data loss across 10,000-case `proptest` state-machine suite; all conflict, mass-delete, rename, duplicate-name, symlink, and `SIGKILL` recovery scenarios pass deterministically.
7. **Test Strategy:** Extensive `proptest` oracle + `fake_drive` concurrent local/remote mutation suites + `SIGKILL` soak tests.
8. **Validation Evidence:** `proptest` summary, fault-injection report, live 2-machine (or 2-client) sync verification on synthetic test account.
9. **Open Items:** Optional file-level conflict diff preview in GUI (post-v1.0 P2).
10. **Documentation:** `docs/architecture/SYNC_ENGINE.md`.

---

## Stage 06 — Bounded Cache & Selective Offline Mode

1. **Objectives:** Implement bounded content/metadata caching with sparse range tracking, selective offline pinning, LRU eviction, integrity validation, and crash-safe cache recovery.
2. **Requirements:** Formal SQLite <-> physical cache consistency protocol (`storage_journal` 4-phase staging/commit + `fsync` + idempotent startup `recover_storage_state()`); pin/unpin files & folders for offline availability; configurable max cache size & minimum free disk space guard; two-phase LRU eviction never touching pinned, dirty, or open-handle blobs; SHA-256 verification & corrupted-blob self-healing / dirty-blob quarantine; Btrfs/ext4 hole-punching & sparse-file empirical validation (`VFS-03`).
3. **Architecture / Crates:** `storage` (`cache/`), `transfer-engine`, `ipc`, `daemon`, `desktop`, `cli`.
4. **Dependencies:** `libc`/`rustix` (safe wrappers for `statvfs` free-space checks & sparse range operations).
5. **Risks:** Eviction racing with open FUSE handles (must reference-count active handles before evicting); Btrfs CoW space accounting nuances.
6. **Acceptance Criteria:** Cache stays within configured ceiling under continuous read load; pinned files remain 100% readable with network disconnected; corrupted clean blobs auto-heal; corrupted dirty blobs halt and alert.
7. **Test Strategy:** Cache eviction stress tests, `ENOSPC` tests, bit-flip corruption tests, offline-disconnect read tests.
8. **Validation Evidence:** Eviction & corruption test reports on Fedora Btrfs.
9. **Open Items:** Decide default cache cap (e.g., 5 GiB or 10% free space).
10. **Documentation:** `docs/architecture/CACHE_DESIGN.md`.

---

## Stage 07 — Virtual Filesystem (FUSE3 — Progressive RO -> RW)

1. **Objectives:** Deliver unprivileged FUSE3 virtual drive mounting across Nautilus, Dolphin, and Thunar — strictly **Phase 07a Read-Only Streaming first**, advancing to **Phase 07b Safe Write-Back** only after RO stability and recovery pass all gates.
2. **Requirements:** Dynamic mount/unmount per account; metadata browsing without full download; sparse on-demand HTTP `Range` streaming; `.gdoc`/`.gsheet`/`.gslides` desktop-open stubs; Phase 07b local-staged writes with debounced async upload + conflict preservation; stale mount (`ENOTCONN`) recovery; suspend/resume recovery; multi-account isolated mountpoints.
3. **Architecture / Crates:** `filesystem`, `storage` (`fuse_inodes`), `transfer-engine`, `daemon`, `desktop`, `cli`.
4. **Dependencies:** `fuser`, system `fusermount3`.
5. **Risks:** Editor safe-save (`write tmp -> rename over target`), unlink-while-open semantics, kernel VFS cache staleness vs. remote changes, deadlocks if FUSE threads block Tokio.
6. **Acceptance Criteria:**
   - *Gate 07a (RO):* Browse 10k-file Drive in Nautilus/Dolphin/Thunar; stream/seek 500 MiB video smoothly; open `.gdoc` in default browser; recover cleanly from `SIGKILL` & suspend.
   - *Gate 07b (RW):* LibreOffice, VS Code, Vim, and `cp`/`mv`/`rm` work reliably with zero data loss and conflict preservation on concurrent remote edit.
7. **Test Strategy:** Automated FUSE POSIX compliance tests, concurrent reader/writer stress tests, stale mount & suspend recovery tests.
8. **Validation Evidence:** FUSE test suite logs + verified manual checks on Fedora 45 GNOME Nautilus (plus KDE Dolphin / Xfce Thunar validation).
9. **Open Items:** Evaluate optional file-manager emblem extensions in Stage 08.
10. **Documentation:** `docs/architecture/FUSE_FILESYSTEM.md`.

---

## Stage 08 — Native Linux Desktop Integration & CLI Polish

1. **Objectives:** Complete seamless Linux desktop lifecycle integration (`systemd --user`, D-Bus activation, desktop notifications, optional SNI tray, autostart, MIME handlers, full CLI with JSON mode, multi-DE compatibility).
2. **Requirements:** `clonedrived.service` (`systemd --user`), XDG autostart toggle, `org.freedesktop.Notifications` alerts for conflicts/errors/mass-delete, optional `ksni` tray icon (gracefully degraded on vanilla GNOME without AppIndicator), `.gdoc`/`.gsheet`/`.gslides` `.desktop` MIME handler, full `clonedrive-cli` feature parity with `--json` output and shell completions, Wayland & X11 validation across GNOME, KDE Plasma, and Xfce/Thunar.
3. **Architecture / Crates:** `daemon`, `desktop`, `cli`, `ipc`, `packaging/`, `assets/`.
4. **Dependencies:** `ksni`, `notify-rust` (or `ashpd`), `clap_complete`.
5. **Risks:** DE differences (GNOME vs KDE vs wlroots trays, XDG Portal theme detection).
6. **Acceptance Criteria:** Reboot autostart works without root; GUI can open/close freely while daemon syncs & serves FUSE; CLI scripts can inspect status, pause/resume, pin offline, and resolve conflicts; notifications appear cleanly on GNOME & KDE.
7. **Test Strategy:** `systemd --user` service lifecycle tests, CLI integration suite, multi-DE verification checklist.
8. **Validation Evidence:** `systemd-analyze verify` output, CLI test report, DE compatibility audit table.
9. **Open Items:** Optional P2 Nautilus/Dolphin emblem extensions (separate optional sub-packages).
10. **Documentation:** `docs/USER_GUIDE.md`, `docs/CLI_REFERENCE.md`.

---

## Stage 09 — Security Hardening, Soak Testing & Performance Optimization

1. **Objectives:** Execute formal security audit against `THREAT_MODEL.md`, run chaos/soak tests, profile CPU/RAM/I/O, optimize hot paths without compromising integrity, and publish reproducible benchmark audits (including Rclone comparison).
2. **Requirements:** Validate all STRIDE mitigations; audit compiled binaries with `cargo-audit`, `cargo-deny`, and REA (`inspect_rust_binary`, `inspect_binary_hardening`); run all 9 benchmark scenarios (`B-01`..`B-09`) in `PERFORMANCE_BASELINE.md`; compare against `rclone v1.75.2` on Fedora 45 (and optionally Google Drive for Desktop in a Windows VM if available).
3. **Architecture / Crates:** All crates + `benchmarks/`.
4. **Dependencies:** `criterion`, `perf`, `valgrind`, `heaptrack`, `hyperfine`, `pidstat`.
5. **Risks:** Memory bloat in `egui` texture/font caches or SQLite page caches; `accesskit` Wayland CPU regressions; edge-case leaks under 24h soak.
6. **Acceptance Criteria:** Zero unresolved Critical/High security findings; zero data loss in 24-hour fault-injection soak test; measured idle/active metrics documented honestly against preliminary targets (with any deviations explained and optimized).
7. **Test Strategy:** Full 16-scenario resilience suite + 24h soak + memory leak (`valgrind`/`heaptrack`) + CPU flamegraphs (`perf`).
8. **Validation Evidence:** `docs/security/SECURITY_AUDIT_REPORT.md` & `docs/audits/BENCHMARK_REPORT.md`.
9. **Open Items:** Remediate any profiling bottlenecks before Stage 10 freeze.
10. **Documentation:** Security Audit Report & Final Performance Audit Report.

---

## Stage 10 — Packaging, OAuth Compliance & v1.0.0 Release (Implemented — Awaiting Maintainer Tag/Push Authorization)

1. **Objectives:** Package natively for Fedora (RPM), Ubuntu/Debian (DEB), and Arch (AUR); evaluate AppImage & Flatpak honestly; complete public open-source legal/OAuth governance; prepare v1.0.0 GitHub Release (strictly gated on explicit user authorization).
2. **Requirements:** Reproducible RPM (`packaging/rpm/clonedrive.spec`, COPR-ready), DEB (`packaging/deb/build-deb.sh`), AUR `PKGBUILD` (`packaging/aur/`); AppImage evaluation & Flatpak FUSE-limitation ADR (`docs/architecture/ADR_PACKAGING_FLATPAK.md`); dual `MIT OR Apache-2.0` license & CycloneDX 1.5 SBOM (`scripts/generate-sbom.py`, `THIRD_PARTY_NOTICES.md`); clear OAuth distribution policy (`docs/security/OAUTH_VERIFICATION_DOSSIER.md` — Personal/BYOC first-class, no pre-assumed CASA tier).
3. **Architecture / Crates:** `packaging/`, `scripts/generate-sbom.py`, `.github/workflows/release.yml` (manual dispatch, signed releases with verified provenance).
4. **Dependencies:** `rpmbuild`, `ar`/`tar`/`dpkg-deb`, rootless `podman`, `sha256sum`, `cargo metadata`.
5. **Risks:** Google OAuth restricted-scope review timeline and undetermined CASA classification/cost for shared credentials; distro-specific `glibc` / FUSE3 / Wayland library versioning (mitigated by building DEB natively in `ubuntu:24.04` in `release.yml`).
6. **Acceptance Criteria:** Clean install, upgrade, non-root runtime smoke check, and uninstall preserving user synced data verified in clean `fedora:45`, `ubuntu:24.04`, and `archlinux:base` Podman containers; zero root needed at runtime; all v1.0 Stable Gate criteria (`REL-01`..`REL-06`) audited in `docs/audits/RELEASE_READINESS_v1.0.0.md`.
7. **Test Strategy:** Clean-OS Podman container install/upgrade/uninstall smoke tests across Fedora 45, Ubuntu 24.04, and Arch Linux + full Cargo/security gates.
8. **Validation Evidence:** Container logs (`FEDORA_CONTAINER_PASS`, `UBUNTU_CONTAINER_PASS`, `ARCH_CONTAINER_PASS`), package `SHA256SUMS`, CycloneDX 1.5 SBOM (`573` components), `docs/audits/RELEASE_READINESS_v1.0.0.md`.
9. **Open Items:** Maintainer review & explicit authorization for `git push`, `git tag v1.0.0`, and optional overnight `./scripts/run-soak-24h.sh` + live synthetic Google test-account E2E.
10. **Documentation:** `docs/INSTALLATION.md`, `docs/architecture/ADR_PACKAGING_FLATPAK.md`, `PRIVACY.md`, `SECURITY.md`, `THIRD_PARTY_NOTICES.md`, `docs/security/OAUTH_VERIFICATION_DOSSIER.md`, `docs/audits/RELEASE_READINESS_v1.0.0.md`, `CHANGELOG.md`.
- **Trello Tasks:** `T10.1`, `T10.2`, `T10.3`.

---

## v1.0.0 Stable Release Gate Criteria (Mandatory Go/No-Go)

A `v1.0.0` stable tag may ONLY be declared when **all** six criteria are verified with recorded evidence and explicitly authorized by the maintainer:
1. **`REL-01` (Data Integrity Gate):** 100% pass rate on all 16 mandatory test scenarios (`TS-01`..`TS-16`) + `proptest` sync oracle + SQLite<->cache `storage_journal` crash-recovery suite + 24h fault-injection soak with **zero data loss and zero silent overwrites**.
2. **`REL-02` (Functional Parity Gate):** 100% of `P0` (`33/33`: 28 fully viable + 5 partially viable with verified mitigations) and `P1` (`24/24`: 19 fully viable + 3 partially viable + 2 resolved investigations `VFS-03`/`VFS-08`) items in `docs/audits/FUNCTIONAL_PARITY.md` implemented and verified — zero mocked/simulated features.
3. **`REL-03` (Security Gate):** Zero Critical/High findings in `THREAT_MODEL.md` verification (`T-S01`..`T-E03`), `cargo-audit`, and `cargo-deny`; zero secret leakage in `TRACE` logs.
4. **`REL-04` (Performance Gate):** Measured Fedora 45 benchmark report (`B-01`..`B-09`, `PERF-01`..`PERF-10`) published with verified idle zero-repaint UI, bounded cache, and flat RSS under multi-GiB transfers.
5. **`REL-05` (OAuth Governance Gate):** Seamless Personal/Testing Mode and BYOC workflows verified end-to-end; bundled default credentials shipped ONLY if Google completes formal OAuth verification and confirms applicable security assessment requirements.
6. **`REL-06` (Distribution Gate):** Verified native packages on Fedora (RPM), Debian/Ubuntu (DEB), and Arch (AUR), with clean unprivileged `systemd --user` operation on Wayland & X11.
