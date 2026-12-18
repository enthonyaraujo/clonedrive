# Privacy Policy

[Português (Brasil)](docs/pt-BR/PRIVACY.md)

**Effective Date:** 2026-12-15  
**Application:** CloneDrive (Native Linux Google Drive Client)  
**License:** Dual-licensed under MIT OR Apache-2.0  
**Repository:** https://github.com/enthonyaraujo/clonedrive

---

## 1. Zero-Server, Direct-to-Google Architecture

CloneDrive is a **100% local, open-source Linux desktop application**.

- **Zero Intermediary Servers:** CloneDrive communicates **directly** from your Linux machine to official Google OAuth 2.0 (`accounts.google.com`, `oauth2.googleapis.com`) and Google Drive API v3 (`www.googleapis.com`) endpoints over HTTPS/TLS (`rustls`).
- **Zero Developer Backend:** Neither the CloneDrive authors nor any third party operate servers that receive, proxy, log, or store your OAuth tokens, file contents, file names, or account metadata.
- **Zero Telemetry & Zero Analytics:** CloneDrive collects no crash reports, usage analytics, advertising identifiers, or telemetry of any kind.

---

## 2. Data Accessed via Google APIs

When you explicitly authorize an account via OAuth 2.0 + PKCE, CloneDrive requests only the scopes required for a desktop Google Drive client:

- `https://www.googleapis.com/auth/drive` — browse, search, upload, download, sync, export, manage permissions/revisions/Trash, and stream files through the local FUSE3 virtual drive.
- `openid`, `email`, `profile` — identify each linked account by its immutable Google subject (`sub`) and display your account email and name in the local UI/CLI.

---

## 3. How Your Data Is Stored Locally

All data remains strictly on your local Linux workstation under your user account (`0700` directories / `0600` files):

- **OAuth Tokens & BYOC Client Secrets:** Stored exclusively encrypted in your Linux desktop's **Freedesktop Secret Service** (`gnome-keyring` or `kwallet` via `oo7`). CloneDrive fails closed if Secret Service is unavailable and **never writes plaintext tokens to disk**.
- **Metadata & Sync State:** Stored locally per account in `~/.local/state/clonedrive/accounts/<uuid>/state.sqlite` (`0600`).
- **Bounded Content & Thumbnail Cache:** Stored locally per account in `~/.cache/clonedrive/accounts/<uuid>/` (`0700`).
- **Logs:** Local stderr / `systemd-journald` diagnostic logs pass through a mandatory secret-redaction filter scrubbing `Authorization`, `Bearer`, `ya29.`, `1//`, `GOCSPX-`, `access_token`, `refresh_token`, `client_secret`, `code=`, and `state=` at every log level including `TRACE`.

---

## 4. Google API Services User Data Policy (Limited Use Disclosure)

CloneDrive's use and transfer of information received from Google APIs adheres strictly to the [Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including the **Limited Use** requirements:

1. Google user data is used solely to provide user-facing Google Drive file management, synchronization, offline availability, and virtual filesystem functionality locally on the user's Linux computer.
2. Google user data is **never** transferred to third parties, sold, used for advertising, or used to train generalized AI/ML models.
3. No human (including the CloneDrive maintainers) can read your Google Drive data because no data ever leaves your device except directly to Google's official API endpoints.

---

## 5. Data Revocation & Deletion

You remain in complete control of your data at all times:

- **Sign Out & Revoke:** Run `clonedrive-cli auth logout` or click **Remove Account** in `clonedrive-gui` to revoke the OAuth token at `https://oauth2.googleapis.com/revoke` and delete stored secrets from your keyring.
- **Google Account Controls:** You may revoke access at any time from https://myaccount.google.com/permissions.
- **Local Cleanup:** Removing `~/.config/clonedrive`, `~/.local/state/clonedrive`, and `~/.cache/clonedrive` deletes all local configuration, SQLite metadata, and cached blobs without deleting files stored in Google Drive or your local mirrored folders.
