# Security Policy

[Português (Brasil)](docs/pt-BR/SECURITY.md)

## 1. Supported Versions

| Version | Security Updates |
|---|---|
| `1.0.x` | Supported |
| `< 1.0.0` (pre-release) | Upgrade to `1.0.x` |

---

## 2. Reporting a Vulnerability

**Please do NOT open public GitHub issues for suspected security vulnerabilities.**

To report a security issue privately:
1. Open a private vulnerability report via **GitHub Security Advisories** on https://github.com/enthonyaraujo/clonedrive/security/advisories/new.
2. Include affected component/crate, reproduction steps or proof-of-concept, potential impact, and any suggested mitigation.

### Response Targets
- **Initial acknowledgment:** within 72 hours.
- **Triage & severity assessment:** within 7 days.
- **Coordinated disclosure:** we will work with you to verify a fix and publish a security advisory alongside a patched release.

---

## 3. Core Security Architecture & Invariants

CloneDrive enforces security and data-integrity invariants at compile time and runtime (audited against all 24 STRIDE threats in [`docs/security/THREAT_MODEL.md`](docs/security/THREAT_MODEL.md) and [`docs/security/SECURITY_AUDIT_REPORT.md`](docs/security/SECURITY_AUDIT_REPORT.md)):

- **Memory Safety:** `#![forbid(unsafe_code)]` across 100% of application workspace crates.
- **Pure-Rust TLS:** `reqwest` with `rustls` (TLS 1.2+/1.3, `openssl-sys` banned in `deny.toml`, `redirect::Policy::none()`, zero `danger_accept_invalid_certs`).
- **Encrypted Credential Storage:** OAuth tokens and BYOC secrets wrapped in `secrecy::SecretString` (`zeroize`) and persisted strictly via Freedesktop Secret Service (`oo7`, fail-closed). Zero tokens are ever written to plaintext files, exposed over D-Bus, or emitted in logs (`TRACE` redaction enforced).
- **Least Privilege:** Zero root required at runtime; `0700` directories, `0600` SQLite/config files, owner-only FUSE3 (`SessionACL::Owner`, never `allow_other`), `O_NOFOLLOW` symlink escape protection, strict remote filename sanitization, and HTTPS Google host allowlist blocking shell injection.
- **Data Integrity:** 4-phase `storage_journal` + `fsync` + atomic `rename` + SQLite WAL, 2-stage TOCTOU `headRevisionId` + `revisions.list` conflict preservation, Trash-only remote deletes, and Mass-Deletion Circuit Breaker (`>50` files or `>20%`).
- **Supply Chain:** Locked `Cargo.lock`, automated `cargo-audit` & `cargo-deny` gates in CI, CycloneDX 1.5 SBOM, and verified `SHA256SUMS` for every release artifact.
