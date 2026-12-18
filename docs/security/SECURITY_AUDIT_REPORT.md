# Formal Security Audit Report (`T9.1` / `REL-03`)

[Português (Brasil)](../pt-BR/security/SECURITY_AUDIT_REPORT.md)

**Project:** CloneDrive (Native Linux Google Drive Client in Rust)  
**Stage:** 09 — Security Hardening, Soak Testing & Performance Optimization  
**Task:** `ETAPA 09 - T9.1`  
**Audit Date:** 2026-12-15  
**Host Environment:** Fedora Linux 45 (`7.3.8-300.fc45.x86_64`), `rustc 1.99.1`, `cargo-audit`, `cargo-deny`, `readelf`  
**Gate Verdict (`REL-03`):** **PASS — 0 Critical, 0 High, 0 Unremediated Medium findings; 24/24 STRIDE threats verified**

---

## 1. Executive Summary

A formal security audit was executed across all 11 application crates (`crates/core`..`crates/cli`), `tests/fake_drive`, `deny.toml`, `Cargo.lock`, and the compiled x86_64 release ELF binaries (`clonedrived`, `clonedrive-gui`, `clonedrive-cli`) against `docs/security/THREAT_MODEL.md` (§3–§4).

- **24 / 24 STRIDE threats (`T-S01`..`T-E03`)** are verified by automated regression tests in `tests/security/tests/stride_audit.rs` and crate-level integration suites.
- **4 concrete hardening findings (`F-01`..`F-04`)** were discovered during this audit and remediated in code before signing off `T9.1`.
- **Supply Chain (`cargo-audit` & `cargo-deny`):** **0 security vulnerabilities** across 611 locked crate dependencies; `advisories ok, bans ok, licenses ok, sources ok`; zero advisory suppressions (`ignore = []` in `deny.toml`); `openssl-sys` explicitly banned. Three informational upstream `unmaintained` warnings (`zbus_names 4.3.5`, `zvariant 5.15.1`, `zvariant_derive 5.15.1` pulled transitively via `oo7`/`ksni` D-Bus v5 stack while workspace `zbus` is `6.6`) are tracked transparently with zero CVEs.
- **ELF Binary Hardening:** All three release binaries (`clonedrived`, `clonedrive-gui`, `clonedrive-cli`) are compiled as **PIE**, **Full RELRO (`GNU_RELRO` + `BIND_NOW`)**, **NX (`GNU_STACK RW`)**, with **zero `RPATH`/`RUNPATH`**, **zero OpenSSL dynamic links**, **zero embedded OAuth secrets**, and **100% `#![forbid(unsafe_code)]`** across workspace crates.

---

## 2. Audit Findings & Remediations

| Finding ID | Severity | Threat Ref | Discovery | Remediation Applied | Status |
|---|---|---|---|---|---|
| **`F-01`** | Medium | `T-I01` | `redact_secrets()` scrubbed `ya29.`, `1//`, `Bearer`, and keyed `client_secret=...`, but did not redact unkeyed standalone `GOCSPX-...` Google OAuth client secret literals if emitted without a key prefix. | Added case-insensitive standalone `gocspx-` prefix scrubbing in `crates/core/src/logging.rs` and added regression proof in `stride_t_i01_trace_redaction_covers_all_token_and_secret_patterns`. | **Fixed & Verified** |
| **`F-02`** | Medium | `T-E03` | `validate_drive_web_url()` rejected spaces and control chars, but permitted space-free shell/quote metacharacters (`;`, `$()`, `` ` ``, `\|`, `<`, `>`, `"`, `'`, `\`) in paths/queries of `.gdoc` stubs (e.g. `https://docs.google.com/d/1;id`). | Tightened `validate_drive_web_url()` in `crates/core/src/sanitize.rs` to reject all shell/quote metacharacters while keeping valid Google OAuth & Drive/Docs query parameters (`?`, `&`, `=`, `+`, `%`, `/`, `-`, `_`, `.`, `:`, `~`, `#`). | **Fixed & Verified** |
| **`F-03`** | Low | `T-D06` / `T-E03` | `clonedrive-cli open-stub` called unbounded `fs::read(path)` when opening untrusted `.gdoc`/`.gsheet` files. | Bounded stub read in `crates/cli/src/desktop_cmd.rs` via `File::take(64 KiB + 1)` rejecting oversized payloads cleanly before JSON parsing. | **Fixed & Verified** |
| **`F-04`** | Medium | `T-S03` | `parse_strict_https()` in `crates/auth/src/config.rs` checked `https://` and non-empty host, but did not reject URLs carrying embedded userinfo (`https://user:pass@host/...`). | Updated `parse_strict_https()` to reject non-empty `username()` or `password().is_some()`, matching `DriveEndpoints::validate_outbound_url()`. | **Fixed & Verified** |
| **`F-05`** | Info | `T-E01` | `cargo audit` reported 3 upstream `unmaintained` warnings (`RUSTSEC-2026-0370`/`0371`/`0372`: `zvariant`/`zvariant_derive 5.15.1`, `zbus_names 4.3.5` pulled transitively by `ksni 0.3.9` / `oo7 0.7.3`). Zero known vulnerabilities. | Recorded honestly without adding `deny.toml` ignores; monitor upstream `ksni`/`oo7` upgrades to `zbus 6` / `zgvariant 2`. | **Accepted (Info — 0 CVEs)** |
| **`F-06`** | Info | ELF Hardening | Default `cargo build --release` does not emit C `__stack_chk_fail` canaries in bundled C dependencies (`libsqlite3-sys`, `aws-lc-sys`) without distro `%build_cflags`. All workspace Rust code enforces `#![forbid(unsafe_code)]`. | Documented for Stage 10 RPM/DEB packaging to pass Fedora `%build_cflags` (`-fstack-protector-strong -D_FORTIFY_SOURCE=3`) to `cc` builds. | **Tracked (Stage 10 Packaging)** |

---

## 3. Complete STRIDE Threat Verification Matrix (24 / 24)

| Threat ID | Category | Severity | Automated Verification / Code Proof | Verdict |
|---|---|---|---|---|
| **`T-S01`** | Spoofing | High | `tests/security::stride_t_s01_oauth_pkce_state_and_single_use_loopback`, `crates/auth/src/pkce.rs`, `crates/auth/src/loopback.rs` — PKCE S256 >= 32B CSPRNG, 256-bit `subtle::ConstantTimeEq` `state`, `127.0.0.1:<ephemeral>` single-use listener, 180s timeout. | **PASS** |
| **`T-S02`** | Spoofing | High | `tests/security::stride_t_s02_dbus_surface_and_desktop_boundary`, `cargo tree -p clonedrive-desktop --depth 1` — `desktop` depends strictly on `core` + `ipc`; zero outbound token DTOs over session D-Bus; original `clonedrive/<ver>` User-Agent. | **PASS** |
| **`T-S03`** | Spoofing | High | `tests/security::stride_t_s03_strict_https_transport_enforcement`, `crates/auth/src/client.rs`, `crates/drive-api/src/client.rs` — pure `rustls`, `redirect::Policy::none()`, zero `danger_accept_invalid_certs`, `https://` + zero userinfo enforced (`F-04`). | **PASS** |
| **`T-T01`** | Tampering | Critical | `tests/security::stride_t_t01_and_t_t02_path_traversal_and_symlink_escape`, `crates/sync-engine/tests/t51_watcher_filter_guard.rs` (`proptest_path_sanitizer_never_escapes_sync_root`) — rejects `..`, `/`, `\`, `\0`, control chars, `>255`B, enforces canonical containment. | **PASS** |
| **`T-T02`** | Tampering | Critical | `tests/security::stride_t_t01_and_t_t02_path_traversal_and_symlink_escape`, `t51::tt02_symlink_escape_rejected_for_files_and_dirs_with_o_nofollow` — `SymlinkPolicy::Ignore` + per-segment `symlink_metadata` + `O_NOFOLLOW`. | **PASS** |
| **`T-T03`** | Tampering | High | `tests/security::stride_t_t03_t_t06_and_t_d01_integrity_and_mass_deletion_gates`, `t53::ts05_toctou_mid_upload_race_detected_by_revisions_list_and_both_versions_preserved`, `t73::t73_conflict_preservation_and_ts14_multithreaded_concurrency` — 2-stage pre-flight + post-upload `revisions.list` lineage + `keepForever` + conflict copy. | **PASS** |
| **`T-T04`** | Tampering | High | `tests/security::stride_t_t04_t_r01_t_i03_t_i04_storage_permissions_and_audit_trail`, `t61::ts07_sigkill_crash_between_every_4_phase_journal_transition_recovers_idempotently`, `t41::ts07_crash_before_and_after_rename_recovers_cleanly_and_idempotently` — 4-phase `storage_journal` + `fsync` + atomic `rename` + SQLite WAL (`synchronous != OFF`). | **PASS** |
| **`T-T05`** | Tampering | Medium | `t61::ts13_bitflip_corruption_auto_heals_clean_quarantines_dirty_and_halts_missing_dirty` — `verified_sha256` verification, clean bit-rot auto-heal, dirty bit-rot quarantine & upload halt. | **PASS** |
| **`T-T06`** | Tampering | High | `tests/security::stride_t_t03_t_t06_and_t_d01_integrity_and_mass_deletion_gates`, `t53::ts04_duplicate_siblings_disambiguated_and_local_rename_avoids_reupload` — `file_id`-anchored state + deterministic `<stem> (id-<short>).<ext>`. | **PASS** |
| **`T-R01`** | Repudiation | Medium | `tests/security::stride_t_t04_t_r01_t_i03_t_i04_storage_permissions_and_audit_trail`, `crates/storage/src/sync_state.rs` — local metadata-only `sync_audit_log` for conflicts, mass-delete gates, Trash actions. | **PASS** |
| **`T-I01`** | Info Disc. | Critical | `tests/security::stride_t_i01_trace_redaction_covers_all_token_and_secret_patterns`, `ts10::trace_logs_leak_zero_secrets_across_full_exchange_userinfo_refresh_revoke`, `t31::t31_zero_secret_leakage_in_trace_logs` — `SecretString` + `RedactingMakeWriter` + `JournaldSecretGuard` + standalone `GOCSPX-` (`F-01`). | **PASS** |
| **`T-I02`** | Info Disc. | Critical | `tests/security::stride_t_i02_fail_closed_without_secret_service`, `ts10::fail_closed_when_secret_service_unavailable_writes_zero_plaintext_files`, `ts10::live_secret_service_oo7_roundtrip_when_session_keyring_available` — strictly `oo7` Secret Service, zero plaintext fallback. | **PASS** |
| **`T-I03`** | Info Disc. | High | `tests/security::stride_t_t04_t_r01_t_i03_t_i04_storage_permissions_and_audit_trail`, `crates/daemon/tests/multi_account_isolation.rs` (`ts16`) — isolated DB, cache, FUSE mountpoint, token provider, and D-Bus `account_id`. | **PASS** |
| **`T-I04`** | Info Disc. | Medium | `tests/security::stride_t_t04_t_r01_t_i03_t_i04_storage_permissions_and_audit_trail`, `crates/filesystem/src/mount.rs` — `0700` dirs, `0600` SQLite/config, `SessionACL::Owner` (zero `allow_other`). | **PASS** |
| **`T-I05`** | Info Disc. | Medium | `tests/security::stride_t_i05_t_d02_t_d04_t_d06_cloud_and_resource_guards`, `t32::t32_malware_flagged_download_requires_explicit_per_file_abuse_consent` — never auto-sets `acknowledgeAbuse=true`. | **PASS** |
| **`T-D01`** | DoS | Critical | `tests/security::stride_t_t03_t_t06_and_t_d01_integrity_and_mass_deletion_gates`, `t53::ts12_mass_deletion_circuit_breaker_halts_over_50_files_until_explicit_confirmation`, `t54` — >50 / >20% circuit breaker + Trash-only default (`trashed=true`). | **PASS** |
| **`T-D02`** | DoS | High | `tests/security::stride_t_i05_t_d02_t_d04_t_d06_cloud_and_resource_guards`, `t31::t31_protects_against_shortcut_cycles_dangling_targets_and_untrusted_filenames` — visited `file_id` ancestor tracking breaks shortcut/folder cycles. | **PASS** |
| **`T-D03`** | DoS | High | `t42::ts11_rate_limit_storm_429_403_503_recovers_without_loss`, `t42::ts11_daily_750gb_upload_quota_pauses_queue_without_retry_storm` — per-account `AdaptivePacer` exponential backoff + jitter + 750 GB/day pause. | **PASS** |
| **`T-D04`** | DoS | High | `tests/security::stride_t_i05_t_d02_t_d04_t_d06_cloud_and_resource_guards`, `t41::ts09`, `t61::ts09`, `t62::perf09` & `t62::ts09` — bounded LRU cache (`<= 105%`), `statvfs` `min_free_space_bytes`, bounded thumbnail LRU, graceful `ENOSPC` pause. | **PASS** |
| **`T-D05`** | DoS | Medium | `t73::t73_conflict_preservation_and_ts14_multithreaded_concurrency`, `t74::ts08_stale_mount_recovery_enforces_managed_root_and_cleanly_remounts`, `t72::t72_workspace_stubs_zero_download_url_security_and_bounded_timeout` — decoupled OS FUSE workers, bounded HTTP timeouts, managed-root `ENOTCONN` `fusermount3 -uz` recovery. | **PASS** |
| **`T-D06`** | DoS | Medium | `t32::t32_workspace_exports_fallback_html_rejection_bomb_cap_and_url_allowlist`, `crates/cli/src/desktop_cmd.rs` (`F-03`) — streaming `.part` export with `max_bytes` bomb cap + HTML redirect rejection + 64 KiB `.gdoc` stub read cap. | **PASS** |
| **`T-E01`** | Elev. Priv. | High | `tests/security::stride_t_e01_t_e02_t_e03_supply_chain_zero_unsafe_url_and_elf_hardening`, `cargo audit`, `cargo deny --locked check` — pinned `Cargo.lock`, `0` CVEs, `ignore = []`, `openssl-sys` banned. | **PASS** |
| **`T-E02`** | Elev. Priv. | Medium | `tests/security::stride_t_e01_t_e02_t_e03_supply_chain_zero_unsafe_url_and_elf_hardening` — workspace `[workspace.lints.rust] unsafe_code = "forbid"` + `#![forbid(unsafe_code)]` + 0 `unsafe` blocks in `crates/*/src/`. | **PASS** |
| **`T-E03`** | Elev. Priv. | High | `tests/security::stride_t_e01_t_e02_t_e03_supply_chain_zero_unsafe_url_and_elf_hardening`, `t81`, `t72` — strict HTTPS Google allowlist rejecting shell/quote metacharacters (`F-02`) + `open::that_detached` (zero `sh -c`). | **PASS** |

---

## 4. Compiled Release ELF Binary Hardening Inspection

Inspected on `target/release/{clonedrived,clonedrive-gui,clonedrive-cli}` built on Fedora 45 (`rustc 1.99.1`) using `file`, `readelf -h/-lW/-d`, `nm -D`, and `strings`:

| Binary | Size (unstripped) | PIE (`DYN` + `FLAGS_1: PIE`) | RELRO (`GNU_RELRO` + `BIND_NOW`) | NX (`GNU_STACK RW`) | `RPATH`/`RUNPATH` | Linked Shared Libs (`NEEDED`) | Embedded OAuth Secrets |
|---|---|---|---|---|---|---|---|
| `clonedrived` | 32 MiB | **YES (PIE)** | **Full RELRO** | **YES (NX)** | **None** | `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-x86-64.so.2` | **None** |
| `clonedrive-gui` | 20 MiB | **YES (PIE)** | **Full RELRO** | **YES (NX)** | **None** | `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-x86-64.so.2` | **None** (only static UI hint `"GOCSPX-..."`) |
| `clonedrive-cli` | 11 MiB | **YES (PIE)** | **Full RELRO** | **YES (NX)** | **None** | `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `ld-linux-x86-64.so.2` | **None** |

---

## 5. Supply Chain Audit Output Summary

- **`cargo audit`** (611 locked crates, RustSec advisory DB 1,650 advisories): **0 vulnerabilities**, 3 allowed unmaintained transitive warnings (`zbus_names 4.3.5`, `zvariant 5.15.1`, `zvariant_derive 5.15.1`).
- **`cargo deny --locked check`**: **`advisories ok, bans ok, licenses ok, sources ok`**.
- **`cargo tree --locked -p clonedrive-desktop --depth 1`**: confirmed `clonedrive-desktop` links **only** `clonedrive-core` and `clonedrive-ipc` among workspace crates.
- **`cargo test -p clonedrive-security-audit`**: **10/10 STRIDE audit tests PASS**.
