# Google Drive API v3 Client Architecture (`crates/drive-api`)

[Português (Brasil)](../pt-BR/architecture/DRIVE_API_CLIENT.md)

**Stage:** 03 — Cloud File Manager & Drive API v3 Client  
**Crate:** `clonedrive-drive-api`  
**Mock Harness:** `tests/fake_drive` (`clonedrive-fake-drive`)

---

## 1. Design Principles

1. **Direct HTTPS/TLS (`rustls`) Only (`T-S03`):**
   - Production endpoints target `https://www.googleapis.com/drive/v3` and `https://www.googleapis.com/upload/drive/v3` directly without intermediary proxies.
   - `DriveEndpoints` rejects any non-HTTPS URL unless constructed explicitly via `DriveEndpoints::for_local_mock` bound strictly to `127.0.0.1` / `localhost` for offline tests.
   - `reqwest::Client` enforces `redirect::Policy::none()` so unexpected `3xx` redirects (for example login/HTML error redirects on `exportLinks`) are never silently followed or written to disk.
2. **Minimal Partial-Response `fields` Masks (`AD-API-02`):**
   - Every `about.get`, `files.list`, `files.get`, `files.create`, `files.update`, `files.copy`, `drives.list`, `permissions.list`, and `revisions.list` request passes an explicit minimal `fields=...` mask (`FILE_FIELDS`, `FILE_LIST_FIELDS`, `ABOUT_FIELDS`, etc.) to conserve quota and bandwidth.
3. **Zero Credential Exposure (`T-I01`, `AUTH-03`):**
   - `DriveClient` obtains `SecretString` bearer tokens through `AccessTokenProvider` (implemented by per-account `AccountAuthManager`).
   - On HTTP `401 Unauthorized`, `DriveClient` delegates to `AccountAuthManager::force_refresh_on_unauthorized()` so concurrent workers coalesce onto a single serialized refresh call.
   - `Authorization` headers and bearer tokens are never logged, even at `TRACE` level.
4. **Non-Destructive Trash Default (`AGENTS.md` §3.10):**
   - `trash_file()` (`PATCH /files/{id}` with `trashed=true`) is the standard deletion API.
   - `files_delete_permanent()` (`DELETE /files/{id}`) requires an explicit `PermanentDeleteConfirmation::confirmed_trash_delete()` token and is reserved exclusively for confirmed Trash deletion.
5. **Untrusted Remote Names & Shortcut Cycle Guard (`T-T01`, `T-D02`):**
   - Remote filenames are stored verbatim in `remote_nodes.name` while local consumers use `DriveFile::safe_local_name()` / `clonedrive_core::sanitize_remote_filename()` to block `/`, `\`, `\0`, `.`, `..`, control bytes, and `> 255`-byte names.
   - `DriveClient::resolve_shortcut_chain()` tracks an ancestor `HashSet<FileId>` and bounded hop count to reject cyclic shortcuts (`ShortcutCycle`) and surface missing targets (`DanglingShortcut`).

---

## 2. SQLite Metadata Persistence (`remote_nodes`)

`crates/storage` (`AccountStateDb`, schema v2) persists per-account Drive metadata in `~/.local/state/clonedrive/accounts/<uuid>/state.sqlite`:

- `remote_nodes`: `file_id`, `drive_id`, `parent_id`, verbatim `name`, `mime_type`, `size_bytes`, `md5_checksum`, `sha256_checksum`, `head_revision_id`, `version`, `modified_time`, `viewed_by_me_time`, `trashed`, `starred`, `shared_with_me`, `shortcut_target_id`, `shortcut_target_mime`, `web_view_link`, `thumbnail_link`, `capabilities_json`, `export_links_json`, `updated_at`.
- `shared_drives`: cached Shared Drive IDs and display names.
- `account_quota`: latest `about.get` storage quota snapshot (`AUTH-07`).
- `thumbnail_cache`: LRU metadata index for bounded per-account thumbnail caching (`FM-15`).

---

## 3. Stateful Mock Harness (`tests/fake_drive`)

`tests/fake_drive` provides an in-process HTTP/1.1 Google Drive API v3 server bound to `127.0.0.1:0` supporting:

- Stateful file/folder/shortcut/Shared Drive graph with real MD5 and SHA-256 checksums.
- Paginated `files.list` and `drives.list` with `q` query parsing (`parents`, `trashed`, `starred`, `sharedWithMe`, `name contains`, `mimeType`) and `orderBy`.
- `about.get`, `files.create`, multipart/media uploads, `files.update`, `files.copy`, `files.delete`, `permissions.*`, `revisions.*`, `files.export`, `/export-link/...`, and `/thumbs/...`.
- Deterministic fault-injection knobs (`expected_bearer`, forced `401` / `429 Retry-After`, `exportSizeLimitExceeded`, `exportLinks` HTML/302/504 failure modes, `cannotDownloadAbusiveFile`, and `enforceExpansiveAccess`).
