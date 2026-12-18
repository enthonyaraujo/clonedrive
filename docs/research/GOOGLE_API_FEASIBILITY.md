# Google Drive API v3 Feasibility & Constraint Analysis

[Português (Brasil)](../pt-BR/research/GOOGLE_API_FEASIBILITY.md)

**Stage:** 00 — Research & Planning (Refined Revision)  
**Date:** 2026-12-08  
**API Target:** Google Drive API v3 (`https://www.googleapis.com/drive/v3`, `https://www.googleapis.com/upload/drive/v3`)  
**Status:** Refined for Stage 00 Final Sign-Off

---

## 1. Purpose

This document evaluates what is **fully viable**, **partially viable**, **dependent on further investigation**, or **limited/unavailable** when building a standalone, open-source Linux desktop client that communicates **directly** with the public Google Drive API v3 without any intermediary servers or proprietary private protocols.

Every claim is classified into **Verified API Facts**, **Technical Constraints & Workarounds**, **Regulatory/OAuth Risks**, and **Architectural Decisions**.

---

## 2. OAuth 2.0, Restricted Scopes, Personal Mode & CASA Verification

### 2.1. Verified Facts (Official Google OAuth & Workspace Verification Policy)

| Scope | Classification | Capability | Verification Burden (Public Production) |
|---|---|---|---|
| `https://www.googleapis.com/auth/drive` | **Restricted** | Full read/write/delete/share access to all files & Shared Drives | Requires Google OAuth App Verification + restricted-scope justification + security assessment classification by Google (CASA framework where applicable) |
| `https://www.googleapis.com/auth/drive.readonly` | **Restricted** | Read-only access to all files & metadata | Same restricted-scope verification process |
| `https://www.googleapis.com/auth/drive.file` | **Non-sensitive** | Access ONLY to files created by or explicitly opened with the app via Picker | Standard app verification (no restricted-scope CASA); **incompatible with full Drive mirroring/streaming** |
| `https://www.googleapis.com/auth/drive.metadata.readonly` | **Restricted** | Metadata listing only | Restricted-scope verification process |

- **Native Desktop Auth Flow:** Google requires installed/desktop applications to authenticate via the **system default browser** using **OAuth 2.0 Authorization Code Flow with PKCE (S256)** and a **loopback IP redirect** (`http://127.0.0.1:<ephemeral-port>/callback`). Embedded WebViews and the deprecated OOB (`urn:ietf:wg:oauth:2.0:oob`) flow are blocked.
- **Personal / Testing Mode (Individual Development & Personal Use):**
  - Under Google's OAuth consent screen rules, keeping an individual Google Cloud project in **Testing** publishing status (or falling under Google's explicit **Personal use** exception for tools used solely by the owner or a small allowlist of up to 100 test users) **does not require public OAuth app verification or a CASA security assessment**, even when requesting `auth/drive`.
  - **Key Operational Caveat of Testing Mode:** Refresh tokens issued to External apps in `Testing` status typically expire after **7 days**, requiring periodic re-authentication unless the project is moved to Production or belongs to an Internal Google Workspace org.
- **Local-Only Architecture vs. CASA Tier Classification (Do NOT Pre-Assume a Tier):**
  - Google's restricted-scope policy ties mandatory third-party **Cloud Application Security Assessment (CASA)** evaluations (built on OWASP ASVS, spanning Tier 1, Tier 2, and Tier 3) to apps requesting restricted scopes — particularly when user data is accessed from or transmitted through third-party servers.
  - Because our client is **100% local on the user's device with zero developer/third-party servers**, how Google's Trust & Safety review classifies a publicly distributed open-source desktop binary (e.g., whether an exemption applies, or whether CASA Tier 1, Tier 2, or Tier 3 is mandated) **cannot be assumed in advance** and is **only confirmed officially by Google during the formal OAuth verification review**.
- **Client Secret in Open-Source Repositories:** Hardcoding a Google OAuth `client_secret` in public source code is insecure and operationally fragile.
- **2026 Ecosystem Precedent (Observed in local `rclone v1.75.2`):** Rclone's Drive backend explicitly informs users that its shared `client_id` is being retired during 2026, directing users to create their own Google Cloud OAuth credentials.

### 2.2. Architectural Decision (AD-API-01: Personal Mode + BYOC First, Deferred Public Verification)

1. **Mode A — Personal / Testing Mode (Stage 02, Individual Development & Self-Use):**
   - Documented as the default development and personal-use setup using the developer's own Google Cloud Desktop OAuth client in `Testing` mode (clearly surfacing the 7-day refresh-token expiry behavior and graceful re-auth UX).
2. **Mode B — Bring Your Own Credentials (BYOC, P0 in Stage 02):**
   - Guided setup in GUI and CLI enabling any end user to supply their own Google Cloud Console Desktop OAuth `client_id` (and optional `client_secret`), stored exclusively in Secret Service (`oo7`). Guarantees zero third-party infrastructure, isolated per-user API quotas, and full restricted-scope functionality immediately.
3. **Mode C — Official Verified Project Credentials (Stage 10 Investigation & Release Gate, `AUTH-08`):**
   - Classified as **Dependent on Further Investigation** until formal submission to Google OAuth Verification. Bundled default credentials may ONLY be shipped after Google completes formal review and confirms exact verification/CASA requirements (no CASA tier is assumed as confirmed beforehand).
   - Never extract, borrow, or impersonate credentials or User-Agents from Google Drive for Desktop, Rclone, or any third-party client.

---

## 3. Quotas, Usage Tiers & Rate Limits

### 3.1. Verified Facts

- **Usage Tiers (Standard vs. Scaled):** Google Workspace APIs organize projects into a free **Standard Tier** (default, subject to published usage allowances) and a billing-linked **Scaled Tier** for high-volume applications.
- **Quota Units & Rate Limits:** Requests consume method-dependent **quota units** (typical published baselines ~1,000,000 quota units/minute per project and ~325,000 quota units/minute per user, enforced dynamically by Google).
- **Transfer Ceilings:**
  - Maximum single binary file size: **5 TB** (documented).
  - Rolling 24-hour upload ceiling per user: **~750 GB/day** (empirically established in Drive ops & Rclone; active uploads finish while new uploads fail with rate/upload limit errors).
  - Rolling 24-hour download ceiling per user: **~10 TB/day** (empirically established).
- **Rate-Limit Signals:** HTTP `429 Too Many Requests` and HTTP `403 Forbidden` (`rateLimitExceeded`, `userRateLimitExceeded`, `sharingRateLimitExceeded`, `quotaExceeded`).

### 3.2. Architectural Decision (AD-API-02: Adaptive Pacer & Quota Conservation)

- Implement a **per-account adaptive pacer** inside `crates/drive-api`:
  - Token-bucket baseline pacing (configurable burst + minimum spacing).
  - **Truncated exponential backoff with full jitter** on `429`, retryable `403`, and `5xx` responses (honoring `Retry-After`).
  - Account-wide back-pressure signal throttling concurrent workers when rate limits fire.
  - Explicit detection of the 750 GB/day upload ceiling -> pause upload queue gracefully with actionable user notification instead of retrying indefinitely.
- Always pass minimal `fields=...` partial-response masks on every API request.

---

## 4. Change Detection (`changes.list`) Without Intermediary Servers

### 4.1. Verified Facts

- **Incremental Sync Mechanism:** `GET /drive/v3/changes` using opaque `pageToken` cursors seeded via `GET /drive/v3/changes/startPageToken`.
- **Per-Drive Cursor Isolation:** `My Drive` and **each Shared Drive** maintain independent change streams (`driveId` + `supportsAllDrives=true` + `includeItemsFromAllDrives=true`).
- **Push Notifications (`changes.watch`) Limitation:** Requires a publicly reachable HTTPS webhook endpoint with domain verification. Because our product strictly forbids intermediary servers, **direct Google push webhooks are unavailable** (`SYNC-04`: Limited or Unavailable).
- **Semantics of `removed: true`:** Indicates permanent deletion, move out of scope, or revoked sharing access; trashed files typically arrive with `removed=false` and `file.trashed=true`.

### 4.2. Architectural Decision (AD-API-03: Adaptive Smart Polling)

- Poll `changes.list` adaptively per account and per subscribed Shared Drive (active 30–60s; idle backoff 2–5 min; immediate trigger on wake via `PrepareForSleep(false)`, network reconnect, GUI focus/refresh, or pre-upload check).
- Persist `startPageToken` atomically in SQLite **only after** all changes in that page are durably applied.

---

## 5. File Transfers & Resumable Upload Protocol

### 5.1. Verified Facts

- **Upload Modes:** `media`, `multipart` (`<= 5 MiB`), and `resumable` (two-phase session returning `Location` URI).
- **Resumable Chunk Rules:**
  - Every chunk except the final chunk **MUST be a multiple of 256 KiB (262,144 bytes)**.
  - Default chunk size: **8 MiB** (configurable power-of-2 from 256 KiB to 64 MiB).
  - Offset recovery after interruption: `PUT <session_uri>` with `Content-Length: 0` and `Content-Range: bytes */<total_size>` -> `308 Resume Incomplete` with `Range: bytes=0-<last_byte>` (sessions expire after ~1 week).
- **Downloads:** Binary files use `GET /drive/v3/files/{fileId}?alt=media&supportsAllDrives=true` with HTTP `Range` support. Malware-flagged files return `403 cannotDownloadAbusiveFile` unless the user explicitly consents (`acknowledgeAbuse=true`, never auto-enabled).

---

## 6. Concurrency, Non-Atomicity of `headRevisionId` & Conservative Conflict Strategy

### 6.1. Verified Facts & Non-Atomicity Proof

- **Checksums Provided by API:** Binary files expose `sha256Checksum`, `sha1Checksum`, and `md5Checksum`. Native Google Workspace documents, shortcuts, and folders have **no server-side content checksums** (`null`).
- **Absence of Server-Enforced Conditional Writes (`If-Match`):** Google Drive API v3 `files.update` does **not** enforce conditional `If-Match` / `ETag` optimistic locks. Concurrent uploads succeed as last-write-wins, creating a new head revision while pushing the earlier concurrent write into revision history.
- **Explicit Non-Atomicity of Pre-Flight `headRevisionId` Verification:** Checking remote `headRevisionId` before calling `files.update` **does NOT guarantee atomicity**. Between timestamp $t_0$ (pre-flight `files.get`) and timestamp $t_1$ (final chunk commit of `files.update`), another client or web editor can commit revision $R_{\text{concurrent}}$. Consequently, a TOCTOU (Time-of-Check to Time-of-Use) race window always exists on Google Drive API v3.

### 6.2. Architectural Decision (AD-API-04: Conservative Multi-Phase Version Preservation)

Because atomicity cannot be enforced server-side, our sync engine MUST implement a **four-layer conservative version-preservation protocol**:

1. **Layer 1 — Pre-Flight Divergence Detection (Before Upload):**
   - Fetch current remote metadata (`headRevisionId`, `modifiedTime`, `sha256Checksum`, `md5Checksum`, `trashed`, `version`).
   - Compare against SQLite `base_remote_head_rev` and `base_remote_checksum`.
   - If remote already diverged (`remote.headRevisionId != base.headRevisionId` or `trashed=true`), **abort in-place `files.update` immediately**, preserve local changes in a deterministic conflict copy, pull the remote state, and record an unresolved conflict.
2. **Layer 2 — Post-Upload Revision-Lineage Verification (TOCTOU Detection):**
   - Immediately after `files.update` returns `new_head_rev`, inspect the file's revision history via `revisions.list` (checking the revision immediately preceding `new_head_rev`).
   - **Clean lineage:** If the immediate predecessor equals `base_remote_head_rev`, no concurrent write occurred during the `[t_0, t_1]` window -> verify returned checksum and commit SQLite base state cleanly.
   - **Concurrent race detected (`predecessor != base_remote_head_rev`):** A concurrent remote write $R_{\text{concurrent}}$ landed during our upload window! Immediately trigger **Conservative Race Recovery**:
     - Download $R_{\text{concurrent}}$ via `revisions.get(alt=media)` (when binary and readable) into a deterministic conflict copy `<stem> (remote concurrent conflict YYYY-MM-DD HH-MM-SS)<ext>`, OR if revision bytes are unavailable/restricted, record a high-priority conflict alert referencing both revision IDs.
     - Request `revisions.update(keepForever=true)` on $R_{\text{concurrent}}$ where supported by file capabilities/quota (never silently allowing automatic 30-day revision pruning to destroy a raced version without notifying the user).
     - Record the event in the `conflicts` table and surface an actionable notification in GUI/CLI.
3. **Layer 3 — Conservative Fallback on Network Ambiguity:**
   - If network failure occurs after transmitting the final upload chunk and the `files.update` response is lost, query the resumable session status (`Content-Range: bytes */<total>`) AND `revisions.list` before retrying. If state remains ambiguous (e.g., session expired `404`/`410` and head checksum differs from both `base` and `local`), **never blindly overwrite** — upload under a conflict-suffixed filename and notify the user.
4. **Layer 4 — Non-Destructive History Policy:**
   - Never delete historical revisions automatically; never drop unsynced local edits under any error path.

---

## 7. Google Workspace Native Document Export Limitations & Non-POSIX Semantics

### 7.1. Revised Analysis of Workspace Export Limits (`FM-13`)

- **Documented `files.export` Cap:** `GET /drive/v3/files/{fileId}/export` enforces a hard **10 MiB** exported output size limit (`403 exportSizeLimitExceeded` / `400`).
- **Realistic Limits of `exportLinks` (No Universal Bypass Assumption):**
  - While `file.exportLinks[mimeType]` (obtained via `files.get(fields="exportLinks")`) is widely observed to allow exports exceeding the 10 MiB `files.export` endpoint cap, **`exportLinks` does NOT universally eliminate Google's server-side export limitations.**
  - Known constraints and failure modes of `exportLinks`:
    1. **Undocumented server-side size/complexity/timeout limits** still apply during Google's dynamic rendering/conversion (very large Sheets, media-heavy Slides/Docs can still fail with HTTP `403`, `404`, `500`, `504`, or truncated conversions).
    2. **Authentication & redirect fragility:** Web-centric export endpoints can reject bearer-only requests under certain Workspace domain policies or return HTML login/error redirects instead of binary payloads — our client MUST validate `Content-Type` and reject HTML error pages instead of saving corrupted files!
    3. **Non-exportable Workspace types:** Google Forms, Sites, Maps, Jamboard/Shortcuts, and Apps Script cannot be exported via either `files.export` or `exportLinks`.
    4. **Lossy conversion:** Round-tripping `.gdoc` -> `.docx` -> `.gdoc` can alter formatting, comments, and embedded apps.
- **Architectural Strategy (`AD-API-05`):**
  - Treat Google Workspace files primarily as **browser-opened cloud documents** (via lightweight read-only `.gdoc`/`.gsheet`/`.gslides` or `.desktop` stubs pointing to validated `webViewLink`).
  - Provide explicit on-demand **Export** using `files.export` first, falling back to authenticated streaming GET on `exportLinks` as a **best-effort fallback** (validating `Content-Type` and streaming to disk without RAM buffering). If server-side conversion still fails, surface an honest, actionable error offering to open the document directly in the web browser for native Google Workspace export.

### 7.2. Other Non-POSIX Semantics Summary

| Drive Concept | API v3 Behavior | Architectural Strategy |
|---|---|---|
| **Duplicate Names** | Multiple siblings may share identical `name`; identity is `fileId`. | Anchor internal state by `fileId`; deterministically disambiguate local sibling collisions (`<stem> (id-<short>).<ext>`) and persist mapping in SQLite (`SYNC-10`: Partially Viable). |
| **Illegal POSIX Characters** | Remote names may contain `/`, `\0`, `.`, `..`. | Sanitize/escape deterministically in local materialization; store verbatim remote `name` in SQLite; reject traversal strictly. |
| **Shortcuts** | `application/vnd.google-apps.shortcut` + `shortcutDetails.targetId`; may dangle or cycle. | Maintain ancestor `fileId` cycle guard; surface dangling targets clearly. |
| **Shared Drives** | Separate roots (`drives.list`), distinct `capabilities.*`, per-drive `changes.list` tokens. | First-class support via `supportsAllDrives=true` & `includeItemsFromAllDrives=true`. |
| **Trash vs. Delete** | `files.update(trashed=true)` recoverable 30 days; `files.delete` permanent. | Sync & FUSE deletions ALWAYS move to Trash; permanent delete reserved strictly for confirmed Trash view action. |
| **Computers Tab / Real-Time Office Locks** | Proprietary non-public mechanisms. | Classified as **Limited or Unavailable** (`SYNC-13`, `SYNC-14`); never spoofed. |

---

## 8. Feasibility Verdict (Nuanced)

- **Fully Viable Core:** Authentication via loopback PKCE + BYOC/Personal Mode, Drive v3 file CRUD, Shared Drives, resumable chunked transfers, adaptive pacing, `changes.list` incremental polling, SQLite WAL state/cache persistence, and read-only FUSE3 browsing are **fully viable** using public APIs and standard Linux primitives.
- **Partially Viable (Requiring Conservative Engineering Mitigations):** Concurrent conflict atomicity (`headRevisionId` TOCTOU -> post-upload revision lineage + conflict copies), Workspace document export (`files.export` 10 MiB limit + best-effort `exportLinks` + browser fallback), duplicate remote sibling names, binary-only checksums, FUSE write-back semantics, `.gdoc` stubs, GNOME system tray (SNI extension dependency), and `egui` + AccessKit GNOME Wayland CPU behavior.
- **Dependent on Further Investigation:** Btrfs/ext4 sparse-file hole-punching (`VFS-03`), FUSE open-handle/safe-save concurrency (`VFS-08`), file manager sync emblem plugins (`LNX-07`), and official shared OAuth Client ID verification/CASA tier classification (`AUTH-08`).
- **Limited or Unavailable (Transparently Out of Scope):** Serverless Google push webhooks (`SYNC-04`), native offline Google Docs editing (`FM-14`), official "Computers" tab registration (`SYNC-13`), real-time Office co-editing locks (`SYNC-14`), and host-mounted FUSE inside strict Flatpak sandboxes (`LNX-11`).
