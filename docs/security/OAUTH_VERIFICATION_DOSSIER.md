# Google OAuth Verification & Security Assessment Governance Dossier (`AUTH-08` / `REL-05`)

[Português (Brasil)](../pt-BR/security/OAUTH_VERIFICATION_DOSSIER.md)

**Project:** CloneDrive (Native Linux Google Drive Client in Rust)  
**Stage:** 10 — Packaging, OAuth Compliance & v1.0.0 Release (`T10.2`)  
**Date:** 2026-12-15  
**Policy Status:** **User-Supplied BYOC & Personal Mode Only — Zero Bundled OAuth Client IDs or Secrets**

---

## 1. Public Distribution OAuth Policy (v1.0.0)

CloneDrive adopts a pure user-owned, zero-server OAuth governance model:

1. **First-Class Modes (BYOC & Personal Mode — Zero Bundled Credentials):**
   - **BYOC (Bring Your Own Credentials):** Each end user or organization creates their own Google Cloud Console Desktop OAuth Client ID and Client Secret and supplies them directly in `clonedrive-gui` or `clonedrive-cli`. Credentials are stored encrypted exclusively in Freedesktop Secret Service (`oo7`).
   - **Personal / Testing Mode:** Users keeping their personal Google Cloud project in `Testing` status (up to 100 test users; 7-day refresh-token expiry surfaced transparently in GUI, CLI, and [`docs/security/OAUTH_BYOC_GUIDE.md`](OAUTH_BYOC_GUIDE.md)) require no Google OAuth app verification or CASA assessment.
2. **Zero Bundled Credentials:**
   - CloneDrive does **NOT** embed shared OAuth client IDs or secrets in source code or release binaries (`AGENTS.md` §3.4).

---

## 2. No Pre-Assumed CASA Tier Invariant

Google Drive's `https://www.googleapis.com/auth/drive` scope is classified by Google as a **Restricted Scope**. Whether a 100% client-side, zero-backend open-source desktop client requires a **Cloud Application Security Assessment (CASA)** — and if so, which tier (Tier 1, Tier 2, or Tier 3) applies — is determined **exclusively by Google Trust & Safety** during formal OAuth verification review.

- **Current Official Classification Status:** *Not applicable — CloneDrive ships user-supplied BYOC / Personal Mode only.*
- **Mandatory Rule:** CloneDrive documentation and release notes MUST NEVER claim CASA certification or pre-assume a specific CASA tier prior to written confirmation from Google.

---

## 3. Technical Verification Dossier (Ready for Optional Google Submission)

### 3.1. Application Identity & Pure Client-Side Data Flow

```mermaid
flowchart LR
    U["Linux Desktop User\n(Non-Root Session)"] -->|"Loopback 127.0.0.1 PKCE S256"| D["clonedrived\n(Local Rust Daemon)"]
    D <-->|"HTTPS TLS 1.3 (rustls)\nDirect — Zero Proxy"| G["Google OAuth 2.0 &\nGoogle Drive API v3"]
    D <-->|"Session D-Bus\nEncrypted at Rest"| K["Freedesktop Secret Service\n(gnome-keyring / kwallet)"]
    D <-->|"Local 0700/0600"| S["Local SQLite WAL &\nBounded Cache"]
```

- **Backend Servers:** **None (`0`)**. No developer-operated server receives OAuth codes, refresh tokens, access tokens, or user Drive data.
- **Installed App Security:** Uses RFC 8252 loopback redirect strictly on `127.0.0.1:<ephemeral>` (single-use listener, 180s timeout), PKCE `S256` (>= 48-byte CSPRNG verifier), and constant-time 256-bit CSRF `state` verification.

### 3.2. Narrow Scope Justification

| Requested OAuth Scope | Classification | Strict Functional Justification |
|---|---|---|
| `https://www.googleapis.com/auth/drive` | Restricted | Required for full desktop client parity: browsing My Drive & Shared Drives, bidirectional folder sync (`changes.list`, resumable uploads/downloads), permissions/revisions inspector, Trash management, and unprivileged FUSE3 virtual drive streaming. `drive.file` is insufficient because desktop users must access and synchronize existing Drive files created outside CloneDrive. |
| `openid`, `email`, `profile` | Non-sensitive | Required to anchor each linked account permanently to Google's immutable `sub` claim (preventing data split-brain on email rename) and display account identity in multi-account UI/CLI. |

### 3.3. Security & Compliance Evidence Package

| Verification Requirement | Concrete Artifact in Repository | Status |
|---|---|---|
| Privacy Policy & Google Limited Use Disclosure | [`PRIVACY.md`](../../PRIVACY.md) | **Complete** |
| Vulnerability Disclosure Policy | [`SECURITY.md`](../../SECURITY.md) | **Complete** |
| STRIDE Threat Model (24/24 threats) | [`docs/security/THREAT_MODEL.md`](THREAT_MODEL.md) | **Complete** |
| Formal Security Audit & ELF Hardening Report | [`docs/security/SECURITY_AUDIT_REPORT.md`](SECURITY_AUDIT_REPORT.md) (`0` Critical/High) | **Complete** |
| Supply-Chain SCA (`cargo-audit`, `cargo-deny`) | `.github/workflows/ci.yml`, `deny.toml` (`0` CVEs, `ignore = []`) | **Complete** |
| Software Bill of Materials (SBOM) | CycloneDX 1.5 JSON (`scripts/generate-sbom.py`, `.github/workflows/release.yml`) | **Complete** |
| Third-Party License Attribution | [`THIRD_PARTY_NOTICES.md`](../../THIRD_PARTY_NOTICES.md), `LICENSE-MIT`, `LICENSE-APACHE` | **Complete** |
| Personal / BYOC Setup Documentation | [`docs/security/OAUTH_BYOC_GUIDE.md`](OAUTH_BYOC_GUIDE.md) | **Complete** |

### 3.4. Maintainer Submission Checklist (Only If Bundled Credentials Are Pursued Later)

- [ ] Register official domain & host published `PRIVACY.md` at a verified HTTPS URL matching the Google Cloud OAuth Consent Screen.
- [ ] Record YouTube demonstration video showing OAuth consent screen, loopback PKCE sign-in, file browsing, sync, and FUSE3 mount in `clonedrive-gui`.
- [ ] Submit OAuth Verification Request in Google Cloud Console attaching this dossier and pure client-side data flow diagram.
- [ ] Record Google's written CASA classification response in this file and complete any required assessment before enabling any bundled `client_id`.
