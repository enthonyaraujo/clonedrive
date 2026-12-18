# CloneDrive v1.0.0 Release Readiness & Go/No-Go Audit (`T10.3`)

[Português (Brasil)](../pt-BR/audits/RELEASE_READINESS_v1.0.0.md)

## Signed 1.0.0 rebuild

The [release workflow](https://github.com/enthonyaraujo/clonedrive/actions/runs/50370946128) at `c33749fb33ca` checked the original tag at `f70a95d3e197` and rebuilt all three packages from that tag. Fedora CI, detached GPG verification, the embedded RPM signature and GitHub provenance verification of all 13 subjects passed. The run used `publish=false` to preserve the tag and allow verification before replacing the existing assets. A throwaway-key test rejected a modified DEB and an unexpected extra file. See the [verification guide](../security/VERIFY_RELEASE.md).

## Linux x86-64 release validation — 2026-12-18

This assessment supersedes the Fedora-only scope below. Disposable containers verified RPM on Fedora 45, DEB on Debian 12 and Ubuntu 24.04, and the pacman package on Arch Linux. Checks covered dependency-resolving installation, dynamic libraries for all three binaries, CLI version and completions, integration files, removal and preservation of sentinel user files. Container checks did not exercise a full graphical session.

[Fedora CI](https://github.com/enthonyaraujo/clonedrive/actions/runs/50364205469) passed with SHA-256 checkout. The local suite had 177 passes, zero failures and one ignored test. Audits passed with maintenance warnings for `ttf-parser`, `zbus_names`, `zvariant` and `zvariant_derive`. The initial packages had SHA-256 checksums and were unsigned. The 24-hour soak was stopped early and full live Google account verification remains pending.

### Earlier assessments

## Fedora 45 candidate 1.0.0-4 — 2026-12-18

**Publication authorized with incomplete validation.** The automated suite passed. The maintainer stopped the 24-hour run before completion. Live Google verification remains pending. The historical assessment below predates this build.

The candidate was built on x86_64 from local changes through `2861d69de35b`. The unsigned RPM is `dist/1.0.0-4-fedora-20261218/clonedrive-1.0.0-4.fc45.x86_64.rpm`. Its SHA-256 is `678a28c06c9a0604d1d4296d13b1aeff08855d8d72d4edd9edf5864d83b8f1fb`. The installed workstation package was unchanged.

| Gate | Evidence for this candidate | Remaining work |
|---|---|---|
| REL-01 | 177 passed, 0 failed, one ignored long test. The TS-01 through TS-16 coverage audit, 10,000-case sync oracle, SQLite recovery and real FUSE mounts passed. The short soak ran 8 rounds, preserved 2 races, recovered 16 interrupted journal operations and passed 16 integrity checks. | The 24-hour run was interrupted. |
| REL-02 | Regression tests cover headless sync, account isolation, transfers, conflict handling, guarded deletes, mounts and desktop controls. The actual tray menu received a D-Bus click and passed the configured folder with spaces to an instrumented xdg-open. | This is regression coverage. The complete parity matrix was not manually recertified against Google. |
| REL-03 | All 10 STRIDE tests passed. Cargo Audit found no reported vulnerabilities and flagged four unmaintained dependencies (ttf-parser, zbus_names, zvariant, zvariant_derive). Cargo Deny passed advisories, licenses, bans and sources. All three packaged ELF binaries matched release build IDs and passed PIE, RELRO, BIND_NOW and NX checks. | Track the four maintenance warnings. |
| REL-04 | The 2 GiB upload and download increased measured RSS by 12 MiB and 0 MiB respectively. Connected, input-free tests had zero idle repaints on Wayland (10 s) and isolated Xwayland (12 s). The 10,000-file synthetic view measured 95.4 and 49.8 FPS on the host respectively. Four-transfer runs had zero extra frames after completion. | Host X11 received input during idle measurements. Disconnected runs recorded 3 extra Wayland and 2 extra X11 frames over 5 s. These checks do not repeat the entire historical benchmark campaign. |
| REL-05 | OAuth, token refresh, secret storage safeguards and restart tests passed with synthetic credentials. Generated a CycloneDX 1.5 SBOM with 588 components and refreshed the notices. | Verify sign-in, an interrupted transfer, reconciliation and logout against a disposable Google account. No user data was used for this check. |
| REL-06 | Fedora-only build. SHA-256, RPM digests, all 43 host dependency requirements, desktop entries and the systemd unit passed. The isolated upgrade and runtime checks are described below. | The RPM is unsigned. Debian and Arch were outside the requested scope. Their older evidence does not certify this candidate for a multi-distribution launch. |

### Upgrade and restart evidence

- In a disposable offline Fedora 45 container, RPM install, 3-to-4 upgrade and removal preserved two sentinel files. A recording replacement for systemd-update-helper saw exactly one restart mark on upgrade and none on clean install or removal. This scriptlet test used `--nodeps` and local unsigned packages. Host dependency checks were run separately.
- Fedora's systemd file triggers consume the mark after the transaction with try-restart semantics. A temporary user unit with an isolated profile and session bus ran the previous RPM daemon. After replacing the test executable and setting the marker, a targeted try-restart changed its PID from 712137 to 712172. The new process owned the test D-Bus name and matched the extracted revision 4 binary. No global enqueue operation or restart of the installed service was performed.
- The transfer regression recovered zero of two jobs before the fix. After the fix both completed byte-for-byte using the saved download prefix and one resumable upload session, even with an intentionally stale local offset. A separate schema 5 upgrade test preserved the paused and cancelled states and the pending mirror session. Schema 6 cannot be opened by the old daemon. Jobs already marked cancelled by an older build are never revived automatically.
- FUSE unlink tests initially hit the 20% deletion guard in tiny fixtures. Normal unlink now uses a larger fixture. A separate test checks the durable block for a tiny drive. Production thresholds were unchanged.

### Reproduction and outstanding soak

Formatting, locked all-target check and strict Clippy passed, along with `cargo audit`, `cargo deny --locked check` and the locked release build. The suite ran in a transient user unit with FUSE access using `cargo test --locked --workspace --no-fail-fast -- --test-threads=1 --nocapture`.

The separate optimized `resilience_fault_injection_soak_24h` started at 15:25:18 UTC−03 on December 18 with three synthetic accounts, a 30% CPU quota and a 1 GiB memory limit. The temporary user unit is `clonedrive-rc4-soak-20261218.service`. The run was stopped on request without a final pass result.

---

## Previous assessment

**Date:** 2026-12-15  
**Target Version:** `1.0.0` (`Cargo.toml` workspace bumped; **NO git tag, NO git push, NO GitHub Release published pending explicit maintainer authorization**)  
**Host Verified:** Fedora Linux 45 (`7.3.8-300.fc45.x86_64`), `rustc 1.99.1`, rootless Podman (`fedora:45`, `ubuntu:24.04`, `archlinux:base`)

---

## 1. Historical Go/No-Go Gate Summary (`REL-01`..`REL-06`)

| Gate | Requirement | Evidence Artifacts | Verdict |
|---|---|---|---|
| **`REL-01`** | Data Integrity (16 scenarios + `proptest` + `storage_journal` + 24h soak) | [`docs/audits/SOAK_TEST_REPORT.md`](SOAK_TEST_REPORT.md), `tests/resilience/`, `scripts/run-soak-24h.sh` — 16/16 `TS-01`..`TS-16` PASS, 10,000-case `proptest` PASS, 60s 3-account soak (`159` rounds, `114` TOCTOU races, `477` crash recoveries, `0` data loss, `PRAGMA integrity_check = ok`), Valgrind `0` definite leaks. | **CONDITIONAL GO** *(Automated gates 100% PASS; maintainer to execute overnight 24h `./scripts/run-soak-24h.sh` & synthetic Google E2E before cutting final `v1.0.0` tag)* |
| **`REL-02`** | Functional Parity (`33/33` P0 + `24/24` P1 verified, zero simulated features) | [`docs/audits/FUNCTIONAL_PARITY.md`](FUNCTIONAL_PARITY.md), [`docs/audits/TRACEABILITY_MATRIX.md`](TRACEABILITY_MATRIX.md), [`CHANGELOG.md`](../../CHANGELOG.md) — 33/33 P0 and 24/24 P1 implemented & verified; P3 items (`FM-14`, `SYNC-13`, `SYNC-14`, `LNX-11`) & P2 items (`AUTH-08`, `SYNC-04`, `LNX-07`, `LNX-10`) documented transparently. | **PASS (GO)** |
| **`REL-03`** | Security (24/24 STRIDE + `cargo-audit` + `cargo-deny` + ELF hardening) | [`docs/security/SECURITY_AUDIT_REPORT.md`](../security/SECURITY_AUDIT_REPORT.md), `tests/security/` — 24/24 STRIDE threats PASS, 0 Critical/High findings, 0 CVEs in 625 locked crates, `deny.toml` clean (`ignore = []`), `PIE` + `Full RELRO` + `NX` + zero `unsafe`. | **PASS (GO)** |
| **`REL-04`** | Performance (`B-01`..`B-09`, `PERF-01`..`PERF-10`, Rclone comparison) | [`docs/audits/BENCHMARK_REPORT.md`](BENCHMARK_REPORT.md), `benchmarks/` — `clonedrived` `13.3 MiB` PSS / `0%` CPU vs `rclone mount` `75.8 MiB` PSS (`5.7×` lower), GUI `0` idle repaints (Wayland & X11), `157.1 FPS` on 10k items, Criterion `-74.8%` / `-80.1%` optimizations; Wayland Mesa/EGL `99.6 MiB` PSS deviation documented honestly. | **PASS (GO)** |
| **`REL-05`** | OAuth Governance, Legal & SBOM | [`PRIVACY.md`](../../PRIVACY.md), [`SECURITY.md`](../../SECURITY.md), [`THIRD_PARTY_NOTICES.md`](../../THIRD_PARTY_NOTICES.md), [`docs/security/OAUTH_VERIFICATION_DOSSIER.md`](../security/OAUTH_VERIFICATION_DOSSIER.md), `scripts/generate-sbom.py` — Personal/Testing + BYOC first-class, zero unverified bundled creds, CycloneDX 1.5 SBOM (573 components), `MIT OR Apache-2.0`. | **PASS (GO)** |
| **`REL-06`** | Native Linux Distribution (RPM, DEB, AUR; zero root at runtime) | `packaging/{rpm,deb,aur}/`, [`docs/INSTALLATION.md`](../INSTALLATION.md), [`docs/architecture/ADR_PACKAGING_FLATPAK.md`](../architecture/ADR_PACKAGING_FLATPAK.md) — Clean install, upgrade, non-root runtime check, and clean uninstall (preserving user synced data) verified on `fedora:45`, `ubuntu:24.04`, and `archlinux:base`. | **PASS (GO)** |

---

## 2. Explicit Scope Boundaries Verified in Release Notes

All non-public-API or out-of-scope items are transparently surfaced in `CHANGELOG.md` with zero simulated stubs:
- `FM-14` (Google Photos private integration — unavailable via Drive API v3)
- `SYNC-04` (Serverless push webhooks — mitigated via adaptive polling + wake/reconnect triggers)
- `SYNC-13` / `SYNC-14` (Private desktop client headers & enterprise lock mutation APIs)
- `LNX-07` (Optional decoupled file-manager emblem sub-packages — deferred to v1.1)
- `LNX-10` / `LNX-11` (AppImage caveats & Flatpak FUSE3/bubblewrap exclusion ADR)
- `AUTH-08` (Optional bundled OAuth credentials strictly gated on future Google review & CASA classification)

---

## 3. Maintainer Authorization Gate for `v1.0.0` Cut

The maintainer authorized publication of version 1.0.0 to `enthonyaraujo/clonedrive` on December 18.
