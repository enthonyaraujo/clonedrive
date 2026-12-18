# Security Architecture & STRIDE Threat Model

[Português (Brasil)](../pt-BR/security/THREAT_MODEL.md)

**Stage:** 00 — Research & Planning  
**Date:** 2026-12-08  
**Scope:** Full desktop client (`clonedrived`, `clonedrive-gui`, `clonedrive-cli`, FUSE3 mount, SQLite state, OAuth 2.0 flow, D-Bus IPC)  
**Status:** Draft for Stage 00 Approval

---

## 1. Security Posture & Design-Time Invariants

Security and data integrity are foundational architectural invariants, never post-hoc patches:
- **Zero Intermediary Servers:** User files and OAuth tokens NEVER transit any developer-controlled or third-party proxy server.
- **Unprivileged Execution:** Every binary runs strictly as the non-root logged-in Linux user; no `setuid` custom binaries, no custom kernel modules.
- **Data Preservation Above All:** Never discard unsynced local modifications; never take destructive remote/local decisions solely from modification timestamps (`mtime`).
- **Least Privilege & Secret Hygiene:** Zero plaintext token files on disk, zero secret logging, strict `0700` permissions on state/cache/runtime directories.

---

## 2. Protected Assets & Trust Boundaries

### 2.1. Critical Assets
1. **User Files (Local & Cloud):** Confidentiality, integrity, and availability of personal/enterprise documents across all accounts.
2. **OAuth Credentials:** Access tokens, refresh tokens, and user-supplied BYOC `client_secret`.
3. **Local Metadata & Cache:** File names, folder hierarchies, sharing permissions, cached file blobs, and sync state in SQLite.
4. **Sync Integrity State:** `startPageToken` cursors, `headRevisionId` snapshots, and pending transfer/sync journals.

### 2.2. Trust Boundaries

```mermaid
flowchart LR
    subgraph TB1["Boundary 1: External Network / Google Cloud"]
        G["Google OAuth & Drive API v3\n(Untrusted Network Path -> TLS 1.3)"]
    end

    subgraph TB2["Boundary 2: Local User Processes (Same UID)"]
        B["System Browser\n(Loopback OAuth Redirect)"]
        GUI["clonedrive-gui & CLI\n(D-Bus Clients)"]
        APPS["Arbitrary Local Apps\n(Accessing FUSE & Mirror Dirs)"]
    end

    subgraph TB3["Boundary 3: Daemon Core (clonedrived)"]
        D["Auth | API | Sync | Transfer | FUSE | Storage"]
    end

    subgraph TB4["Boundary 4: OS Secret & Kernel Services"]
        SS["Secret Service (oo7)"]
        K["Linux Kernel (/dev/fuse, inotify, VFS)"]
    end

    G <-->|"HTTPS (rustls)"| D
    B -->|"127.0.0.1 Ephemeral HTTP"| D
    GUI <-->|"Session D-Bus"| D
    APPS <-->|"POSIX I/O"| K
    K <--> D
    D <-->|"Session D-Bus"| SS
```

---

## 3. STRIDE Threat Catalog & Mandatory Mitigations

### 3.1. Spoofing (Authentication & Identity)

| ID | Threat | Severity | Mandatory Mitigation |
|---|---|---|---|
| **T-S01** | **OAuth Authorization Code Interception / CSRF** on loopback redirect | High | Enforce PKCE (`S256` with >=32-byte CSPRNG verifier), cryptographic 256-bit `state` nonce verified in constant time, bind loopback listener strictly to `127.0.0.1:<ephemeral>` (never `0.0.0.0`), single-use shutdown after first valid callback or 180s timeout. |
| **T-S02** | **Malicious Local Process / Impersonation of Official Google Client** | High | Never impersonate Google Drive for Desktop User-Agents or extract third-party OAuth credentials. Session D-Bus restricts IPC to same-UID processes; never expose tokens over D-Bus. |
| **T-S03** | **MITM / TLS Downgrade** on Google API endpoints | High | Strict TLS 1.2+/1.3 via `rustls` with verified system/WebPKI root CAs; zero "accept invalid certs" runtime flags; enforce HTTPS-only for all Drive & resumable session URIs (reject `http://` redirects or session `Location` headers). |

### 3.2. Tampering (Data, Filesystem & State Integrity)

| ID | Threat | Severity | Mandatory Mitigation |
|---|---|---|---|
| **T-T01** | **Path Traversal via Malicious Remote Filenames** (e.g., `../../.bashrc`, embedded `/` or `\0`, `.` / `..`) | Critical | Treat every remote `name` from Google Drive API as **untrusted input**. Reject/sanitize `/`, `\0`, control chars, `.`, `..`, and leading/trailing anomalies; canonicalize target paths and assert strict containment inside the configured sync root before every open/write/unlink. |
| **T-T02** | **Symlink Escape / TOCTOU Attacks** in local mirror folders | Critical | Never follow symlinks pointing outside the sync root. Open files with `O_NOFOLLOW` where supported (`openat` relative resolution); default symlink policy = **ignore with warning** (never upload arbitrary target files like `/etc/shadow` or `~/.ssh/id_rsa` pointed to by a symlink!). |
| **T-T03** | **Silent Remote Overwrite / TOCTOU Race (Drive lacks atomic `If-Match`)** | High | Because pre-flight `headRevisionId` verification is non-atomic (TOCTOU race window between check and upload commit), enforce **two-stage conservative protection**: (1) pre-flight `headRevisionId` + checksum check aborting in-place overwrite on known divergence; (2) **post-upload `revisions.list` lineage verification** detecting unseen concurrent writes during upload, downloading the raced revision as a preserved conflict copy, requesting `keepForever=true` where supported, and never uploading blindly on network ambiguity. |
| **T-T04** | **Corrupted Partial Writes / Crash Mid-Transfer / SQLite-Disk Split-Brain** | High | Enforce the formal `storage_journal` 4-phase protocol (`preparing` -> `staged` -> `committed` -> `cleaning`): stream to same-filesystem staging `.part` -> verify SHA-256/MD5 -> `fsync(file)` -> atomic `rename` -> `fsync(parent_dir)` -> SQLite WAL commit (`synchronous=FULL` on journal transitions), paired with idempotent startup `recover_storage_state()`. |
| **T-T05** | **Local Cache Blob Corruption, Missing Dirty Blob, or Bit Rot** | Medium | Store `verified_sha256` in `cache_entries`; verify dirty blobs on startup and before upload; on mismatch for clean blobs, quarantine/evict via two-phase eviction and re-hydrate; on corrupted or missing `dirty=1` blobs, halt upload immediately, quarantine any orphan bytes, and alert user (never fabricate empty upload). |
| **T-T06** | **Duplicate Remote Filenames Causing Local Clobber** | High | Anchor all internal state by `file_id`, never path string. Deterministically disambiguate sibling collisions (`<stem> (id-<short>).<ext>`) and persist mapping in SQLite. |

### 3.3. Repudiation & Auditability

| ID | Threat | Severity | Mandatory Mitigation |
|---|---|---|---|
| **T-R01** | **Unexplained Sync Deletions or Conflicts** | Medium | Record structured, local-only audit events in SQLite/journald for every conflict, mass-delete gate trigger, trash action, and account link/unlink (metadata only, zero file contents or secrets). |

### 3.4. Information Disclosure (Privacy & Secret Protection)

| ID | Threat | Severity | Mandatory Mitigation |
|---|---|---|---|
| **T-I01** | **OAuth Tokens / Client Secrets Leaked in Logs or Crash Dumps** | Critical | Wrap secrets in `secrecy::SecretString` (`zeroize` on drop). Implement a custom `tracing` redaction layer stripping `Authorization`, `Bearer`, `access_token`, `refresh_token`, `client_secret`, and OAuth callback query strings (`code=`, `state=`) at all log levels including `TRACE`. |
| **T-I02** | **Plaintext Token Storage on Disk** | Critical | Store all tokens strictly in Secret Service (`oo7`). If Secret Service is unavailable (e.g., headless server without keyring daemon), refuse silent plaintext fallback and explicitly require user action / encrypted portal or fail closed. |
| **T-I03** | **Cross-Account Data Leakage** | High | Strict per-account SQLite DB, per-account cache directory (`0700`), per-account mount directory, per-account HTTP `reqwest::Client` / token provider, and explicit `account_id` scoping on every D-Bus object path. |
| **T-I04** | **Other Local Users Reading Cached Files or Metadata** | Medium | Create all config, state, cache, runtime, and FUSE mount directories with `0700` permissions (and FUSE mounted without `allow_other` by default). |
| **T-I05** | **Malicious Shared File (`cannotDownloadAbusiveFile`)** | Medium | Never automatically set `acknowledgeAbuse=true`. Surface Google's malware warning explicitly and require deliberate user opt-in per file. |

### 3.5. Denial of Service (Availability & Resource Exhaustion)

| ID | Threat | Severity | Mandatory Mitigation |
|---|---|---|---|
| **T-D01** | **Accidental or Malicious Mass Deletion Propagation** | Critical | Mass-deletion circuit breaker halts sync execution when planned deletions exceed safety threshold (>50 files or >20% of root) until explicit user confirmation; remote deletions default to **Trash**, never permanent delete. |
| **T-D02** | **Shortcut Cycles Causing Infinite Sync/FUSE Recursion** | High | Track visited `file_id` ancestors during every graph traversal; detect and break shortcut cycles cleanly with warning metadata. |
| **T-D03** | **API Quota Exhaustion / Retry Storm** | High | Per-account adaptive pacer with exponential backoff + jitter on `403`/`429`, plus explicit 750 GB/day upload ceiling detection pausing the upload queue. |
| **T-D04** | **Disk Exhaustion (`ENOSPC`) via Unbounded Cache or Logs** | High | Hard-capped LRU content cache with minimum free-space guard (`min_free_space_bytes`), bounded thumbnail cache, rotated diagnostic logs, and graceful `ENOSPC` pause without corrupting SQLite WAL. |
| **T-D05** | **FUSE Deadlock / Stale Mount Hang** | Medium | Isolate FUSE worker threads from Tokio; enforce bounded HTTP timeouts on FUSE hydration reads; auto-recover stale `ENOTCONN` mounts on restart. |
| **T-D06** | **Zip/Export Bomb or Huge Native Doc Export** | Medium | Enforce streaming writes to disk with disk-space checks during `files.export` / `exportLinks` downloads — never buffer exported documents into RAM. |

### 3.6. Elevation of Privilege & Supply Chain

| ID | Threat | Severity | Mandatory Mitigation |
|---|---|---|---|
| **T-E01** | **Compromised Transitive Rust Crate / Vulnerable Dependency** | High | Pin `Cargo.lock`, enforce `cargo-audit` and `cargo-deny` in CI on every PR, minimize crate count and feature flags, generate CycloneDX/SPDX SBOM for releases. |
| **T-E02** | **Unsafe Code / Memory Corruption** | Medium | Workspace-wide `#![forbid(unsafe_code)]` on all application crates (isolated exception only if strictly required for low-level Linux syscall wrappers in `storage`/`filesystem`, each justified & audited). |
| **T-E03** | **Shell Injection via Browser Launch or `.gdoc` Stub Open** | High | Validate `webViewLink` starts strictly with `https://docs.google.com/` or `https://drive.google.com/` (or validated `https://` Drive host allowlist) before passing via `open` / XDG Portal (`OpenURI`), never interpolating into a shell string. |

---

## 4. Google OAuth Verification & Security Assessment Readiness Checklist

Before any public release distributes bundled default OAuth credentials (optional Stage 10 track — **Personal / Testing Mode** and **BYOC** remain first-class without requiring centralized credentials):
- [ ] **No Pre-Assumed CASA Tier:** Submit formal OAuth verification dossier to Google to obtain official classification (Google determines whether a 100% local zero-server client requires CASA and, if so, which tier — Tier 1, Tier 2, or Tier 3 — applies).
- [ ] Pure client-side data flow diagram proving zero developer/third-party backend storage or proxying of restricted user data.
- [ ] Published Privacy Policy & Terms of Service compliant with Google API Services User Data Policy (Limited Use requirements).
- [ ] Zero Critical/High findings in `cargo-audit`, `cargo-deny`, and static analysis (SAST/SCA).
- [ ] Verified encrypted-at-rest token storage (`oo7` / Secret Service) and TLS 1.2+/1.3 enforcement (`rustls`).
- [ ] Documented vulnerability disclosure policy (`SECURITY.md`) and signed release artifacts (checksums + GPG/Sigstore).
