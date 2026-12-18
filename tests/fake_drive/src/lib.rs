#![forbid(unsafe_code)]

//! Stateful in-process Google Drive API v3 HTTP mock server (`tests/fake_drive`).
//!
//! Designed for deterministic, offline L3/L4 contract, pagination, Shared Drive, permission,
//! revision, Workspace export fallback, and fault-injection tests (`TEST_STRATEGY.md` §4).

use md5::{Digest as _, Md5};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

/// Standard Google Drive folder MIME type.
pub const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
/// Standard Google Drive shortcut MIME type.
pub const SHORTCUT_MIME: &str = "application/vnd.google-apps.shortcut";
/// Hard `files.export` limit documented by Google Drive API v3 (10 MiB).
pub const EXPORT_ENDPOINT_MAX_BYTES: usize = 10 * 1024 * 1024;
/// Mandatory Google Drive resumable chunk alignment granularity (256 KiB).
pub const RESUMABLE_CHUNK_GRANULARITY: usize = 256 * 1024;
/// Maximum file size buffered in RAM inside `FakeDriveServer` (files above this stream hashes only).
const MAX_IN_MEMORY_CONTENT_BYTES: u64 = 32 * 1024 * 1024;

/// Capabilities attached to a fake Drive node.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FakeCapabilities {
    pub can_edit: bool,
    pub can_share: bool,
    pub can_trash: bool,
    pub can_delete: bool,
    pub can_rename: bool,
    pub can_move_item_within_drive: bool,
    pub can_download: bool,
    pub can_copy: bool,
}

impl Default for FakeCapabilities {
    fn default() -> Self {
        Self {
            can_edit: true,
            can_share: true,
            can_trash: true,
            can_delete: true,
            can_rename: true,
            can_move_item_within_drive: true,
            can_download: true,
            can_copy: true,
        }
    }
}

/// Shortcut target details on a fake Drive node.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FakeShortcutDetails {
    pub target_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_mime_type: Option<String>,
}

/// Stateful Drive node stored inside [`FakeDriveServer`].
#[derive(Debug, Clone)]
pub struct FakeFile {
    pub id: String,
    pub drive_id: Option<String>,
    pub parents: Vec<String>,
    pub name: String,
    pub mime_type: String,
    pub content: Vec<u8>,
    /// Optional explicit total size for streaming-only or virtual large files (`TS-01` 2 GiB).
    pub override_size: Option<u64>,
    /// Optional explicit MD5 hex for streaming-only or virtual large files.
    pub override_md5: Option<String>,
    /// Optional explicit SHA-256 hex for streaming-only or virtual large files.
    pub override_sha256: Option<String>,
    /// Optional deterministic repeating fill byte for streaming virtual large files.
    pub virtual_fill_byte: Option<u8>,
    pub head_revision_id: Option<String>,
    pub version: i64,
    pub modified_time: String,
    pub viewed_by_me_time: Option<String>,
    pub trashed: bool,
    pub starred: bool,
    pub shared_with_me: bool,
    pub shortcut_details: Option<FakeShortcutDetails>,
    pub web_view_link: Option<String>,
    pub thumbnail_link: Option<String>,
    pub export_links: BTreeMap<String, String>,
    pub capabilities: FakeCapabilities,
}

impl FakeFile {
    fn is_binary(&self) -> bool {
        !self.mime_type.starts_with("application/vnd.google-apps.")
    }

    fn total_size(&self) -> u64 {
        self.override_size.unwrap_or(self.content.len() as u64)
    }

    fn md5_hex(&self) -> Option<String> {
        if !self.is_binary() {
            return None;
        }
        Some(
            self.override_md5
                .clone()
                .unwrap_or_else(|| hex_md5(&self.content)),
        )
    }

    fn sha256_hex(&self) -> Option<String> {
        if !self.is_binary() {
            return None;
        }
        Some(
            self.override_sha256
                .clone()
                .unwrap_or_else(|| hex_sha256(&self.content)),
        )
    }

    fn to_api_json(&self) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        obj.insert("id".into(), serde_json::Value::String(self.id.clone()));
        obj.insert("name".into(), serde_json::Value::String(self.name.clone()));
        obj.insert(
            "mimeType".into(),
            serde_json::Value::String(self.mime_type.clone()),
        );
        if let Some(ref drive_id) = self.drive_id {
            obj.insert(
                "driveId".into(),
                serde_json::Value::String(drive_id.clone()),
            );
        }
        if !self.parents.is_empty() {
            obj.insert(
                "parents".into(),
                serde_json::Value::Array(
                    self.parents
                        .iter()
                        .cloned()
                        .map(serde_json::Value::String)
                        .collect(),
                ),
            );
        }
        if self.is_binary() {
            obj.insert(
                "size".into(),
                serde_json::Value::String(self.total_size().to_string()),
            );
        }
        if let Some(md5) = self.md5_hex() {
            obj.insert("md5Checksum".into(), serde_json::Value::String(md5));
        }
        if let Some(sha256) = self.sha256_hex() {
            obj.insert("sha256Checksum".into(), serde_json::Value::String(sha256));
        }
        if let Some(ref rev) = self.head_revision_id {
            obj.insert(
                "headRevisionId".into(),
                serde_json::Value::String(rev.clone()),
            );
        }
        obj.insert(
            "version".into(),
            serde_json::Value::String(self.version.to_string()),
        );
        obj.insert(
            "modifiedTime".into(),
            serde_json::Value::String(self.modified_time.clone()),
        );
        if let Some(ref viewed) = self.viewed_by_me_time {
            obj.insert(
                "viewedByMeTime".into(),
                serde_json::Value::String(viewed.clone()),
            );
        }
        obj.insert("trashed".into(), serde_json::Value::Bool(self.trashed));
        obj.insert("starred".into(), serde_json::Value::Bool(self.starred));
        obj.insert(
            "shared".into(),
            serde_json::Value::Bool(self.shared_with_me),
        );
        if self.shared_with_me {
            obj.insert(
                "sharedWithMeTime".into(),
                serde_json::Value::String(self.modified_time.clone()),
            );
        }
        if let Some(ref shortcut) = self.shortcut_details {
            obj.insert(
                "shortcutDetails".into(),
                serde_json::to_value(shortcut).unwrap_or(serde_json::Value::Null),
            );
        }
        if let Some(ref web) = self.web_view_link {
            obj.insert("webViewLink".into(), serde_json::Value::String(web.clone()));
        }
        if let Some(ref thumb) = self.thumbnail_link {
            obj.insert(
                "thumbnailLink".into(),
                serde_json::Value::String(thumb.clone()),
            );
        }
        if !self.export_links.is_empty() {
            obj.insert(
                "exportLinks".into(),
                serde_json::to_value(&self.export_links).unwrap_or(serde_json::Value::Null),
            );
        }
        obj.insert(
            "capabilities".into(),
            serde_json::to_value(&self.capabilities).unwrap_or(serde_json::Value::Null),
        );
        serde_json::Value::Object(obj)
    }
}

/// Shared Drive entry stored inside [`FakeDriveServer`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FakeSharedDrive {
    pub id: String,
    pub name: String,
}

/// Permission entry stored inside [`FakeDriveServer`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FakePermission {
    pub id: String,
    pub role: String,
    #[serde(rename = "type")]
    pub perm_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_file_discovery: Option<bool>,
}

/// Revision entry stored inside [`FakeDriveServer`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FakeRevision {
    pub id: String,
    pub modified_time: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub md5_checksum: Option<String>,
    pub keep_forever: bool,
    pub last_modifying_user: FakeUser,
}

/// User metadata returned in `about.get` and revisions.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FakeUser {
    pub display_name: String,
    pub email_address: String,
    pub permission_id: String,
}

/// Storage quota returned by `about.get`.
#[derive(Debug, Clone)]
pub struct FakeQuota {
    pub limit: Option<u64>,
    pub usage: u64,
    pub usage_in_drive: u64,
    pub usage_in_trash: u64,
}

/// Recorded HTTP request received by [`FakeDriveServer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedRequest {
    pub method: String,
    pub target: String,
}

/// Deterministic fault-injection knobs for L3/L4 testing (`TEST_STRATEGY.md` §4).
#[derive(Debug, Default, Clone)]
pub struct FaultInjection {
    /// If set, requests whose `Authorization` header does not equal `Bearer <token>` get `401`.
    pub expected_bearer: Option<String>,
    /// Remaining forced `401 Unauthorized` responses before accepting valid tokens.
    pub force_unauthorized_count: usize,
    /// Remaining forced `429 Too Many Requests` responses.
    pub force_rate_limit_count: usize,
    /// Remaining forced `403 userRateLimitExceeded` responses.
    pub force_403_rate_limit_count: usize,
    /// Remaining forced `503 Service Unavailable` responses.
    pub force_503_count: usize,
    /// When `true`, upload initiation/chunks return `403` indicating 750 GB/day upload ceiling (`TS-11`).
    pub force_daily_upload_quota_error: bool,
    /// `Retry-After` seconds sent on forced `429`.
    pub rate_limit_retry_after_secs: u64,
    /// If non-zero, abruptly drops TCP connection on the N-th resumable upload chunk (`TS-06`).
    pub drop_tcp_after_upload_chunks: usize,
    /// Running count of resumable upload chunks processed.
    pub upload_chunks_seen: usize,
    /// If `Some(n)`, truncates download response after `n` bytes and drops TCP once (`TS-06`).
    pub drop_tcp_after_download_bytes: Option<u64>,
    /// Resumable session IDs that return `410 Gone` (`TS-06` expired session renewal).
    pub expired_session_ids: BTreeSet<String>,
    /// File IDs that return `403 exportSizeLimitExceeded` on `files.export`.
    pub export_size_limit_files: BTreeSet<String>,
    /// File IDs whose `exportLinks` URL returns an HTML error/login page (`text/html`).
    pub export_link_html_files: BTreeSet<String>,
    /// File IDs whose `exportLinks` URL returns a `302 Found` redirect to Google login.
    pub export_link_redirect_files: BTreeSet<String>,
    /// File IDs whose `exportLinks` URL returns `504 Gateway Timeout`.
    pub export_link_timeout_files: BTreeSet<String>,
    /// File IDs flagged as malware/abusive (`403 cannotDownloadAbusiveFile` unless `acknowledgeAbuse=true`).
    pub abusive_files: BTreeSet<String>,
    /// File IDs where `permissions.create` requires `enforceExpansiveAccess=true` for `type=anyone`.
    pub require_expansive_access_files: BTreeSet<String>,
    /// `changes.list` page tokens that return `410 Gone` (`T5.2` expired cursor recovery).
    pub expired_page_tokens: BTreeSet<String>,
    /// Optional TOCTOU concurrent remote edit injected right before finalizing a resumable upload
    /// update for `file_id`: `(file_id, concurrent_remote_bytes)` (`T5.3`, `TS-05`).
    pub toctou_inject_on_upload: BTreeMap<String, Vec<u8>>,
    /// Optional artificial latency (ms) injected before streaming `alt=media` responses (`T7.2`).
    pub download_delay_ms: Option<u64>,
}

/// Change log entry tracked per drive (`"my_drive"` or Shared Drive ID) for `changes.list` (`T5.2`).
#[derive(Debug, Clone)]
pub struct FakeChange {
    pub file_id: String,
    pub drive_id: Option<String>,
    pub removed: bool,
    pub time: String,
}

/// Stateful resumable upload session (`POST ?uploadType=resumable` -> `PUT /upload/session/{id}`).
#[derive(Debug)]
pub struct FakeUploadSession {
    pub session_id: String,
    pub name: String,
    pub parents: Vec<String>,
    pub mime_type: String,
    pub existing_file_id: Option<String>,
    pub received_bytes: u64,
    pub total_bytes: Option<u64>,
    pub sha256: Sha256,
    pub md5: Md5,
    pub content: Option<Vec<u8>>,
    pub finalized_file_id: Option<String>,
}

/// Internal mutable state of [`FakeDriveServer`].
#[derive(Debug)]
pub struct FakeDriveState {
    pub base_url: String,
    pub user: FakeUser,
    pub quota: FakeQuota,
    pub files: BTreeMap<String, FakeFile>,
    pub upload_sessions: BTreeMap<String, FakeUploadSession>,
    pub shared_drives: BTreeMap<String, FakeSharedDrive>,
    pub permissions: BTreeMap<String, Vec<FakePermission>>,
    pub revisions: BTreeMap<String, Vec<FakeRevision>>,
    pub revision_contents: BTreeMap<(String, String), Vec<u8>>,
    pub change_logs: BTreeMap<String, Vec<FakeChange>>,
    pub exports: BTreeMap<(String, String), Vec<u8>>,
    pub thumbnails: BTreeMap<String, (String, Vec<u8>)>,
    pub faults: FaultInjection,
    pub requests: Vec<RecordedRequest>,
    pub media_range_requests: Vec<(String, Option<String>)>,
    next_id: u64,
}

impl FakeDriveState {
    fn new(base_url: String) -> Self {
        let user = FakeUser {
            display_name: "Test User".to_owned(),
            email_address: "test.user@example.com".to_owned(),
            permission_id: "perm-user-001".to_owned(),
        };
        let mut files = BTreeMap::new();
        files.insert(
            "root".to_owned(),
            FakeFile {
                id: "root".to_owned(),
                drive_id: None,
                parents: Vec::new(),
                name: "My Drive".to_owned(),
                mime_type: FOLDER_MIME.to_owned(),
                content: Vec::new(),
                override_size: None,
                override_md5: None,
                override_sha256: None,
                virtual_fill_byte: None,
                head_revision_id: None,
                version: 1,
                modified_time: "2026-12-09T00:00:00Z".to_owned(),
                viewed_by_me_time: None,
                trashed: false,
                starred: false,
                shared_with_me: false,
                shortcut_details: None,
                web_view_link: Some("https://drive.google.com/drive/my-drive".to_owned()),
                thumbnail_link: None,
                export_links: BTreeMap::new(),
                capabilities: FakeCapabilities::default(),
            },
        );

        Self {
            base_url,
            user,
            quota: FakeQuota {
                limit: Some(15 * 1024 * 1024 * 1024),
                usage: 1_024_000,
                usage_in_drive: 900_000,
                usage_in_trash: 124_000,
            },
            files,
            upload_sessions: BTreeMap::new(),
            shared_drives: BTreeMap::new(),
            permissions: BTreeMap::new(),
            revisions: BTreeMap::new(),
            revision_contents: BTreeMap::new(),
            change_logs: BTreeMap::new(),
            exports: BTreeMap::new(),
            thumbnails: BTreeMap::new(),
            faults: FaultInjection::default(),
            requests: Vec::new(),
            media_range_requests: Vec::new(),
            next_id: 1,
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        let id = format!("{prefix}_{:04}", self.next_id);
        self.next_id += 1;
        id
    }

    /// Seeds a folder node and returns its `file_id`.
    pub fn seed_folder(
        &mut self,
        id: impl Into<String>,
        name: impl Into<String>,
        parent_id: impl Into<String>,
        drive_id: Option<String>,
    ) -> String {
        let id = id.into();
        let file = FakeFile {
            id: id.clone(),
            drive_id,
            parents: vec![parent_id.into()],
            name: name.into(),
            mime_type: FOLDER_MIME.to_owned(),
            content: Vec::new(),
            override_size: None,
            override_md5: None,
            override_sha256: None,
            virtual_fill_byte: None,
            head_revision_id: None,
            version: 1,
            modified_time: "2026-12-09T10:00:00Z".to_owned(),
            viewed_by_me_time: Some("2026-12-09T10:00:00Z".to_owned()),
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_details: None,
            web_view_link: Some(format!("https://drive.google.com/drive/folders/{id}")),
            thumbnail_link: None,
            export_links: BTreeMap::new(),
            capabilities: FakeCapabilities::default(),
        };
        self.files.insert(id.clone(), file);
        let did = self.files.get(&id).and_then(|f| f.drive_id.clone());
        self.record_change_for_drive(did.as_deref(), &id, false);
        id
    }

    /// Seeds a binary file with real MD5 & SHA-256 checksums and initial revision `rev-1`.
    pub fn seed_file(
        &mut self,
        id: impl Into<String>,
        name: impl Into<String>,
        parent_id: impl Into<String>,
        mime_type: impl Into<String>,
        content: Vec<u8>,
        drive_id: Option<String>,
    ) -> String {
        let id = id.into();
        let rev_id = "rev-1".to_owned();
        let md5 = hex_md5(&content);
        let size = content.len().to_string();
        let file = FakeFile {
            id: id.clone(),
            drive_id,
            parents: vec![parent_id.into()],
            name: name.into(),
            mime_type: mime_type.into(),
            content,
            override_size: None,
            override_md5: None,
            override_sha256: None,
            virtual_fill_byte: None,
            head_revision_id: Some(rev_id.clone()),
            version: 1,
            modified_time: "2026-12-09T11:00:00Z".to_owned(),
            viewed_by_me_time: Some("2026-12-09T11:05:00Z".to_owned()),
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_details: None,
            web_view_link: Some(format!("https://drive.google.com/file/d/{id}/view")),
            thumbnail_link: None,
            export_links: BTreeMap::new(),
            capabilities: FakeCapabilities::default(),
        };
        let content_for_rev = file.content.clone();
        let drive_for_change = file.drive_id.clone();
        self.files.insert(id.clone(), file);
        self.revisions.insert(
            id.clone(),
            vec![FakeRevision {
                id: rev_id.clone(),
                modified_time: "2026-12-09T11:00:00Z".to_owned(),
                size: Some(size),
                md5_checksum: Some(md5),
                keep_forever: false,
                last_modifying_user: self.user.clone(),
            }],
        );
        self.revision_contents
            .insert((id.clone(), rev_id), content_for_rev);
        self.record_change_for_drive(drive_for_change.as_deref(), &id, false);
        id
    }

    /// Appends a change event to the isolated change log for `"my_drive"` or `drive_id`.
    pub fn record_change_for_drive(
        &mut self,
        drive_id: Option<&str>,
        file_id: &str,
        removed: bool,
    ) {
        let key = drive_id.unwrap_or("my_drive").to_owned();
        self.change_logs.entry(key).or_default().push(FakeChange {
            file_id: file_id.to_owned(),
            drive_id: drive_id.map(ToOwned::to_owned),
            removed,
            time: "2026-12-10T12:00:00Z".to_owned(),
        });
    }

    /// Simulates an out-of-band remote content edit (bumping `headRevisionId` & recording a change).
    pub fn update_file_content_remote(
        &mut self,
        file_id: &str,
        new_content: Vec<u8>,
    ) -> Option<String> {
        let drive_id = self.files.get(file_id)?.drive_id.clone();
        let md5 = hex_md5(&new_content);
        let size = new_content.len().to_string();
        let rev_num = self.revisions.get(file_id).map_or(1, |r| r.len() + 1);
        let rev_id = format!("rev-{rev_num}");
        if let Some(file) = self.files.get_mut(file_id) {
            file.content.clone_from(&new_content);
            file.override_size = None;
            file.override_md5 = None;
            file.override_sha256 = None;
            file.head_revision_id = Some(rev_id.clone());
            file.version += 1;
            file.modified_time = format!("2026-12-10T12:{:02}:00Z", rev_num.min(59));
        }
        self.revisions
            .entry(file_id.to_owned())
            .or_default()
            .push(FakeRevision {
                id: rev_id.clone(),
                modified_time: format!("2026-12-10T12:{:02}:00Z", rev_num.min(59)),
                size: Some(size),
                md5_checksum: Some(md5),
                keep_forever: false,
                last_modifying_user: FakeUser {
                    display_name: "Remote Collaborator".to_owned(),
                    email_address: "collab@example.com".to_owned(),
                    permission_id: "perm_collab".to_owned(),
                },
            });
        self.revision_contents
            .insert((file_id.to_owned(), rev_id.clone()), new_content);
        self.record_change_for_drive(drive_id.as_deref(), file_id, false);
        Some(rev_id)
    }

    /// Simulates a remote move and/or rename without altering content/checksum (`T5.2`, `T5.3`).
    pub fn rename_or_move_file_remote(
        &mut self,
        file_id: &str,
        new_name: Option<&str>,
        new_parent: Option<&str>,
    ) -> bool {
        let Some(file) = self.files.get_mut(file_id) else {
            return false;
        };
        if let Some(name) = new_name {
            name.clone_into(&mut file.name);
        }
        if let Some(parent) = new_parent {
            file.parents = vec![parent.to_owned()];
        }
        file.version += 1;
        let drive_id = file.drive_id.clone();
        self.record_change_for_drive(drive_id.as_deref(), file_id, false);
        true
    }

    /// Simulates trashing a file remotely (`file.trashed=true`, `removed=false`).
    pub fn trash_file_remote(&mut self, file_id: &str, trashed: bool) -> bool {
        let Some(file) = self.files.get_mut(file_id) else {
            return false;
        };
        file.trashed = trashed;
        file.version += 1;
        let drive_id = file.drive_id.clone();
        self.record_change_for_drive(drive_id.as_deref(), file_id, false);
        true
    }

    /// Simulates access revocation or permanent deletion (`removed=true` in `changes.list`).
    pub fn revoke_or_remove_file(&mut self, file_id: &str) -> bool {
        let Some(removed_file) = self.files.remove(file_id) else {
            return false;
        };
        self.permissions.remove(file_id);
        self.revisions.remove(file_id);
        self.record_change_for_drive(removed_file.drive_id.as_deref(), file_id, true);
        true
    }

    /// Seeds a deterministic virtual large file (`TS-01`, e.g. 2 GiB) that streams `fill_byte`
    /// in fixed 64 KiB chunks with zero RAM buffering while exposing exact SHA-256 & MD5 metadata.
    #[allow(clippy::too_many_arguments)]
    pub fn seed_virtual_large_file(
        &mut self,
        id: impl Into<String>,
        name: impl Into<String>,
        parent_id: impl Into<String>,
        total_bytes: u64,
        fill_byte: u8,
        sha256_hex: String,
        md5_hex: String,
    ) -> String {
        let id = id.into();
        let file = FakeFile {
            id: id.clone(),
            drive_id: None,
            parents: vec![parent_id.into()],
            name: name.into(),
            mime_type: "application/octet-stream".to_owned(),
            content: Vec::new(),
            override_size: Some(total_bytes),
            override_md5: Some(md5_hex.clone()),
            override_sha256: Some(sha256_hex),
            virtual_fill_byte: Some(fill_byte),
            head_revision_id: Some("rev-1".to_owned()),
            version: 1,
            modified_time: "2026-12-10T11:00:00Z".to_owned(),
            viewed_by_me_time: None,
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_details: None,
            web_view_link: Some(format!("https://drive.google.com/file/d/{id}/view")),
            thumbnail_link: None,
            export_links: BTreeMap::new(),
            capabilities: FakeCapabilities::default(),
        };
        self.files.insert(id.clone(), file);
        self.revisions.insert(
            id.clone(),
            vec![FakeRevision {
                id: "rev-1".to_owned(),
                modified_time: "2026-12-10T11:00:00Z".to_owned(),
                size: Some(total_bytes.to_string()),
                md5_checksum: Some(md5_hex),
                keep_forever: false,
                last_modifying_user: self.user.clone(),
            }],
        );
        id
    }

    /// Seeds a Google Workspace document (Docs/Sheets/Slides) with configured export payloads and
    /// `exportLinks` pointing at this mock server.
    pub fn seed_workspace_doc(
        &mut self,
        id: impl Into<String>,
        name: impl Into<String>,
        parent_id: impl Into<String>,
        mime_type: impl Into<String>,
        export_payloads: Vec<(String, Vec<u8>)>,
    ) -> String {
        let id = id.into();
        let mut export_links = BTreeMap::new();
        for (idx, (export_mime, bytes)) in export_payloads.into_iter().enumerate() {
            let link = format!("{}/export-link/{id}/{idx}", self.base_url);
            export_links.insert(export_mime.clone(), link);
            self.exports
                .insert((id.clone(), export_mime), bytes.clone());
            self.exports.insert((id.clone(), idx.to_string()), bytes);
        }
        let file = FakeFile {
            id: id.clone(),
            drive_id: None,
            parents: vec![parent_id.into()],
            name: name.into(),
            mime_type: mime_type.into(),
            content: Vec::new(),
            override_size: None,
            override_md5: None,
            override_sha256: None,
            virtual_fill_byte: None,
            head_revision_id: None,
            version: 1,
            modified_time: "2026-12-09T11:30:00Z".to_owned(),
            viewed_by_me_time: Some("2026-12-09T11:35:00Z".to_owned()),
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_details: None,
            web_view_link: Some(format!("https://docs.google.com/document/d/{id}/edit")),
            thumbnail_link: None,
            export_links,
            capabilities: FakeCapabilities::default(),
        };
        self.files.insert(id.clone(), file);
        let did = self.files.get(&id).and_then(|f| f.drive_id.clone());
        self.record_change_for_drive(did.as_deref(), &id, false);
        id
    }

    /// Seeds a Drive shortcut pointing at `target_id`.
    pub fn seed_shortcut(
        &mut self,
        id: impl Into<String>,
        name: impl Into<String>,
        parent_id: impl Into<String>,
        target_id: impl Into<String>,
        target_mime_type: Option<String>,
    ) -> String {
        let id = id.into();
        let file = FakeFile {
            id: id.clone(),
            drive_id: None,
            parents: vec![parent_id.into()],
            name: name.into(),
            mime_type: SHORTCUT_MIME.to_owned(),
            content: Vec::new(),
            override_size: None,
            override_md5: None,
            override_sha256: None,
            virtual_fill_byte: None,
            head_revision_id: None,
            version: 1,
            modified_time: "2026-12-09T11:40:00Z".to_owned(),
            viewed_by_me_time: None,
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_details: Some(FakeShortcutDetails {
                target_id: target_id.into(),
                target_mime_type,
            }),
            web_view_link: Some(format!("https://drive.google.com/file/d/{id}/view")),
            thumbnail_link: None,
            export_links: BTreeMap::new(),
            capabilities: FakeCapabilities::default(),
        };
        self.files.insert(id.clone(), file);
        let did = self.files.get(&id).and_then(|f| f.drive_id.clone());
        self.record_change_for_drive(did.as_deref(), &id, false);
        id
    }

    /// Seeds a Shared Drive and its root folder entry (`id == drive_id`).
    pub fn seed_shared_drive(&mut self, id: impl Into<String>, name: impl Into<String>) -> String {
        let id = id.into();
        let name = name.into();
        self.shared_drives.insert(
            id.clone(),
            FakeSharedDrive {
                id: id.clone(),
                name: name.clone(),
            },
        );
        self.files.insert(
            id.clone(),
            FakeFile {
                id: id.clone(),
                drive_id: Some(id.clone()),
                parents: Vec::new(),
                name,
                mime_type: FOLDER_MIME.to_owned(),
                content: Vec::new(),
                override_size: None,
                override_md5: None,
                override_sha256: None,
                virtual_fill_byte: None,
                head_revision_id: None,
                version: 1,
                modified_time: "2026-12-09T09:00:00Z".to_owned(),
                viewed_by_me_time: None,
                trashed: false,
                starred: false,
                shared_with_me: false,
                shortcut_details: None,
                web_view_link: Some(format!("https://drive.google.com/drive/folders/{id}")),
                thumbnail_link: None,
                export_links: BTreeMap::new(),
                capabilities: FakeCapabilities::default(),
            },
        );
        id
    }

    /// Seeds a thumbnail image served at `/thumbs/{file_id}` and attaches `thumbnailLink`.
    pub fn seed_thumbnail(&mut self, file_id: &str, mime_type: impl Into<String>, bytes: Vec<u8>) {
        self.thumbnails
            .insert(file_id.to_owned(), (mime_type.into(), bytes));
        let link = format!("{}/thumbs/{file_id}", self.base_url);
        if let Some(file) = self.files.get_mut(file_id) {
            file.thumbnail_link = Some(link);
        }
    }
}

/// Running in-process Fake Google Drive v3 HTTP server bound to `127.0.0.1:<ephemeral-port>`.
#[derive(Debug)]
pub struct FakeDriveServer {
    addr: SocketAddr,
    state: Arc<Mutex<FakeDriveState>>,
    shutdown: Option<oneshot::Sender<()>>,
}

impl FakeDriveServer {
    /// Spawns a fresh stateful Fake Google Drive v3 server on `127.0.0.1:0`.
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fake_drive loopback listener");
        let addr = listener.local_addr().expect("fake_drive local_addr");
        let base_url = format!("http://{addr}");
        let state = Arc::new(Mutex::new(FakeDriveState::new(base_url)));
        let (tx, mut rx) = oneshot::channel();
        let state_bg = Arc::clone(&state);

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break; };
                        let st = Arc::clone(&state_bg);
                        tokio::spawn(async move {
                            let _ = handle_connection(stream, st).await;
                        });
                    }
                }
            }
        });

        Self {
            addr,
            state,
            shutdown: Some(tx),
        }
    }

    /// Returns the base `http://127.0.0.1:<port>` URL of this mock server.
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Returns a cloned handle to the shared mutable server state for seeding and assertions.
    pub fn state(&self) -> Arc<Mutex<FakeDriveState>> {
        Arc::clone(&self.state)
    }

    /// Convenience helper to mutate server state under lock.
    pub fn with_state<R>(&self, f: impl FnOnce(&mut FakeDriveState) -> R) -> R {
        let mut guard = self.state.lock().expect("fake_drive state lock");
        f(&mut guard)
    }
}

impl Drop for FakeDriveServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

struct HttpRequest {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct HttpResponse {
    status: u16,
    reason: &'static str,
    content_type: String,
    extra_headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn json(status: u16, value: &serde_json::Value) -> Self {
        Self {
            status,
            reason: status_reason(status),
            content_type: "application/json; charset=utf-8".to_owned(),
            extra_headers: Vec::new(),
            body: serde_json::to_vec(value).unwrap_or_default(),
        }
    }

    fn bytes(status: u16, content_type: impl Into<String>, body: Vec<u8>) -> Self {
        Self {
            status,
            reason: status_reason(status),
            content_type: content_type.into(),
            extra_headers: Vec::new(),
            body,
        }
    }

    fn no_content() -> Self {
        Self {
            status: 204,
            reason: "No Content",
            content_type: String::new(),
            extra_headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn google_error(status: u16, reason: &str, message: &str) -> Self {
        Self::json(
            status,
            &serde_json::json!({
                "error": {
                    "code": status,
                    "message": message,
                    "errors": [{
                        "domain": "global",
                        "reason": reason,
                        "message": message,
                    }]
                }
            }),
        )
    }
}

enum ConnectionAction {
    Response(HttpResponse),
    DropSocket,
    StreamRange {
        status: u16,
        content_type: String,
        start: u64,
        len: u64,
        total: u64,
        is_partial: bool,
        virtual_fill_byte: Option<u8>,
        bytes: Vec<u8>,
        truncate_after: Option<u64>,
        delay_ms: u64,
    },
}

async fn handle_connection(
    mut stream: TcpStream,
    state: Arc<Mutex<FakeDriveState>>,
) -> std::io::Result<()> {
    let Some(req) = read_http_request(&mut stream).await? else {
        return Ok(());
    };
    match dispatch_request(&req, &state) {
        ConnectionAction::Response(resp) => write_http_response(&mut stream, &resp).await,
        ConnectionAction::DropSocket => {
            let _ = stream.shutdown().await;
            Ok(())
        }
        ConnectionAction::StreamRange {
            status,
            content_type,
            start,
            len,
            total,
            is_partial,
            virtual_fill_byte,
            bytes,
            truncate_after,
            delay_ms,
        } => {
            if delay_ms > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            }
            let mut head = format!(
                "HTTP/1.1 {} {}\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nContent-Type: {content_type}\r\nConnection: close\r\n",
                status,
                status_reason(status),
            );
            if is_partial && len > 0 {
                let end = start + len - 1;
                let _ = write!(head, "Content-Range: bytes {start}-{end}/{total}\r\n");
            }
            head.push_str("\r\n");
            stream.write_all(head.as_bytes()).await?;

            let to_send = truncate_after.map_or(len, |cap| cap.min(len));
            if let Some(fill) = virtual_fill_byte {
                let chunk = vec![fill; 64 * 1024];
                let mut rem = to_send;
                while rem > 0 {
                    let n = usize::try_from(rem.min(chunk.len() as u64)).unwrap_or(chunk.len());
                    stream.write_all(&chunk[..n]).await?;
                    rem -= n as u64;
                }
            } else {
                let slice_end = usize::try_from(to_send)
                    .unwrap_or(bytes.len())
                    .min(bytes.len());
                stream.write_all(&bytes[..slice_end]).await?;
            }
            stream.flush().await
        }
    }
}

async fn read_http_request(stream: &mut TcpStream) -> std::io::Result<Option<HttpRequest>> {
    let mut buf = Vec::with_capacity(64 * 1024);
    let mut chunk = vec![0_u8; 64 * 1024];

    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 32 * 1024 * 1024 {
            return Ok(None);
        }
    };

    let header_bytes = &buf[..header_end];
    let header_str = String::from_utf8_lossy(header_bytes);
    let mut lines = header_str.split("\r\n");
    let Some(request_line) = lines.next() else {
        return Ok(None);
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_owned();
    let target = parts.next().unwrap_or("/").to_owned();

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let body_start = header_end + 4;
    let mut body = buf[body_start..].to_vec();

    while body.len() < content_len {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_len);

    Ok(Some(HttpRequest {
        method,
        target,
        headers,
        body,
    }))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn write_http_response(stream: &mut TcpStream, resp: &HttpResponse) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        resp.status,
        resp.reason,
        resp.body.len()
    );
    if !resp.content_type.is_empty() {
        let _ = write!(head, "Content-Type: {}\r\n", resp.content_type);
    }
    for (k, v) in &resp.extra_headers {
        let _ = write!(head, "{k}: {v}\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    if !resp.body.is_empty() {
        stream.write_all(&resp.body).await?;
    }
    stream.flush().await
}

#[allow(clippy::too_many_lines)]
fn dispatch_request(req: &HttpRequest, state_arc: &Arc<Mutex<FakeDriveState>>) -> ConnectionAction {
    let mut st = state_arc.lock().expect("fake_drive lock");
    st.requests.push(RecordedRequest {
        method: req.method.clone(),
        target: req.target.clone(),
    });

    if st.faults.force_unauthorized_count > 0 {
        st.faults.force_unauthorized_count -= 1;
        return ConnectionAction::Response(HttpResponse::google_error(
            401,
            "authError",
            "Invalid Credentials",
        ));
    }

    if let Some(ref expected) = st.faults.expected_bearer {
        let auth_hdr = req.headers.get("authorization").map_or("", String::as_str);
        if auth_hdr != format!("Bearer {expected}") {
            return ConnectionAction::Response(HttpResponse::google_error(
                401,
                "authError",
                "Invalid Credentials",
            ));
        }
    }

    if st.faults.force_rate_limit_count > 0 {
        st.faults.force_rate_limit_count -= 1;
        let mut resp = HttpResponse::google_error(429, "rateLimitExceeded", "Rate Limit Exceeded");
        if st.faults.rate_limit_retry_after_secs > 0 {
            resp.extra_headers.push((
                "Retry-After".to_owned(),
                st.faults.rate_limit_retry_after_secs.to_string(),
            ));
        }
        return ConnectionAction::Response(resp);
    }

    if st.faults.force_403_rate_limit_count > 0 {
        st.faults.force_403_rate_limit_count -= 1;
        return ConnectionAction::Response(HttpResponse::google_error(
            403,
            "userRateLimitExceeded",
            "User Rate Limit Exceeded",
        ));
    }

    if st.faults.force_503_count > 0 {
        st.faults.force_503_count -= 1;
        return ConnectionAction::Response(HttpResponse::google_error(
            503,
            "backendError",
            "Backend Error",
        ));
    }

    let parsed_url = match url::Url::parse(&format!("http://127.0.0.1{}", req.target)) {
        Ok(u) => u,
        Err(err) => {
            return ConnectionAction::Response(HttpResponse::google_error(
                400,
                "invalid",
                &err.to_string(),
            ));
        }
    };
    let path = parsed_url.path();
    let query: BTreeMap<String, String> = parsed_url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    if path == "/drive/v3/about" && req.method == "GET" {
        return ConnectionAction::Response(handle_about_get(&st));
    }

    if path == "/drive/v3/drives" && req.method == "GET" {
        return ConnectionAction::Response(handle_drives_list(&st, &query));
    }

    if path == "/drive/v3/changes/startPageToken" && req.method == "GET" {
        return ConnectionAction::Response(handle_changes_start_token(&st, &query));
    }

    if path == "/drive/v3/changes" && req.method == "GET" {
        return ConnectionAction::Response(handle_changes_list(&st, &query));
    }

    if path == "/drive/v3/files" {
        return ConnectionAction::Response(match req.method.as_str() {
            "GET" => handle_files_list(&st, &query),
            "POST" => handle_files_create(&mut st, &req.body),
            _ => HttpResponse::google_error(405, "methodNotAllowed", "Method Not Allowed"),
        });
    }

    if path == "/upload/drive/v3/files" && req.method == "POST" {
        if st.faults.force_daily_upload_quota_error {
            return ConnectionAction::Response(HttpResponse::google_error(
                403,
                "userRateLimitExceeded",
                "User rate limit exceeded (750 GB daily upload limit)",
            ));
        }
        if query.get("uploadType").map(String::as_str) == Some("resumable") {
            return ConnectionAction::Response(handle_resumable_init(&mut st, None, &req.body));
        }
        return ConnectionAction::Response(handle_files_upload(
            &mut st,
            &req.headers,
            &query,
            &req.body,
        ));
    }

    if let Some(file_id) = path.strip_prefix("/upload/drive/v3/files/")
        && req.method == "PATCH"
        && query.get("uploadType").map(String::as_str) == Some("resumable")
    {
        if st.faults.force_daily_upload_quota_error {
            return ConnectionAction::Response(HttpResponse::google_error(
                403,
                "userRateLimitExceeded",
                "User rate limit exceeded (750 GB daily upload limit)",
            ));
        }
        return ConnectionAction::Response(handle_resumable_init(
            &mut st,
            Some(file_id.to_owned()),
            &req.body,
        ));
    }

    if let Some(session_id) = path.strip_prefix("/upload/session/")
        && req.method == "PUT"
    {
        if st.faults.force_daily_upload_quota_error {
            return ConnectionAction::Response(HttpResponse::google_error(
                403,
                "userRateLimitExceeded",
                "User rate limit exceeded (750 GB daily upload limit)",
            ));
        }
        return handle_resumable_put(&mut st, session_id, &req.headers, &req.body);
    }

    if let Some(rest) = path.strip_prefix("/export-link/") {
        return ConnectionAction::Response(handle_export_link(&st, rest));
    }

    if let Some(file_id) = path.strip_prefix("/thumbs/") {
        return ConnectionAction::Response(match st.thumbnails.get(file_id) {
            Some((mime, bytes)) => HttpResponse::bytes(200, mime.clone(), bytes.clone()),
            None => HttpResponse::google_error(404, "notFound", "Thumbnail not found"),
        });
    }

    if let Some(rest) = path.strip_prefix("/drive/v3/files/") {
        let segments: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        return match segments.as_slice() {
            [file_id] => match req.method.as_str() {
                "GET" => handle_file_get(&mut st, file_id, &req.headers, &query),
                "PATCH" => ConnectionAction::Response(handle_file_update(
                    &mut st, file_id, &query, &req.body,
                )),
                "DELETE" => ConnectionAction::Response(handle_file_delete(&mut st, file_id)),
                _ => ConnectionAction::Response(HttpResponse::google_error(
                    405,
                    "methodNotAllowed",
                    "Method Not Allowed",
                )),
            },
            [file_id, "copy"] if req.method == "POST" => {
                ConnectionAction::Response(handle_file_copy(&mut st, file_id, &req.body))
            }
            [file_id, "export"] if req.method == "GET" => {
                ConnectionAction::Response(handle_file_export(&st, file_id, &query))
            }
            [file_id, "permissions"] => ConnectionAction::Response(match req.method.as_str() {
                "GET" => handle_permissions_list(&st, file_id),
                "POST" => handle_permissions_create(&mut st, file_id, &query, &req.body),
                _ => HttpResponse::google_error(405, "methodNotAllowed", "Method Not Allowed"),
            }),
            [file_id, "permissions", perm_id] => {
                ConnectionAction::Response(match req.method.as_str() {
                    "PATCH" => handle_permissions_update(&mut st, file_id, perm_id, &req.body),
                    "DELETE" => handle_permissions_delete(&mut st, file_id, perm_id),
                    _ => HttpResponse::google_error(405, "methodNotAllowed", "Method Not Allowed"),
                })
            }
            [file_id, "revisions"] if req.method == "GET" => {
                ConnectionAction::Response(handle_revisions_list(&st, file_id))
            }
            [file_id, "revisions", rev_id] if req.method == "GET" => {
                ConnectionAction::Response(handle_revision_get(&st, file_id, rev_id, &query))
            }
            [file_id, "revisions", rev_id] if req.method == "PATCH" => ConnectionAction::Response(
                handle_revision_update(&mut st, file_id, rev_id, &req.body),
            ),
            _ => ConnectionAction::Response(HttpResponse::google_error(
                404,
                "notFound",
                "Unknown endpoint",
            )),
        };
    }

    ConnectionAction::Response(HttpResponse::google_error(404, "notFound", "Unknown route"))
}

fn handle_about_get(st: &FakeDriveState) -> HttpResponse {
    let mut quota = serde_json::Map::new();
    if let Some(limit) = st.quota.limit {
        quota.insert("limit".into(), serde_json::Value::String(limit.to_string()));
    }
    quota.insert(
        "usage".into(),
        serde_json::Value::String(st.quota.usage.to_string()),
    );
    quota.insert(
        "usageInDrive".into(),
        serde_json::Value::String(st.quota.usage_in_drive.to_string()),
    );
    quota.insert(
        "usageInDriveTrash".into(),
        serde_json::Value::String(st.quota.usage_in_trash.to_string()),
    );

    HttpResponse::json(
        200,
        &serde_json::json!({
            "user": st.user,
            "storageQuota": quota,
            "maxUploadSize": "5497558138880"
        }),
    )
}

fn handle_drives_list(st: &FakeDriveState, query: &BTreeMap<String, String>) -> HttpResponse {
    let page_size: usize = query
        .get("pageSize")
        .and_then(|v| v.parse().ok())
        .unwrap_or(100)
        .max(1);
    let offset: usize = query
        .get("pageToken")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    let all: Vec<&FakeSharedDrive> = st.shared_drives.values().collect();
    let end = (offset + page_size).min(all.len());
    let slice = if offset < all.len() {
        &all[offset..end]
    } else {
        &[]
    };
    let next_token = (end < all.len()).then(|| end.to_string());

    let mut body = serde_json::json!({ "drives": slice });
    if let Some(tok) = next_token {
        body["nextPageToken"] = serde_json::Value::String(tok);
    }
    HttpResponse::json(200, &body)
}

fn handle_files_list(st: &FakeDriveState, query: &BTreeMap<String, String>) -> HttpResponse {
    let page_size: usize = query
        .get("pageSize")
        .and_then(|v| v.parse().ok())
        .unwrap_or(100)
        .max(1);
    let offset: usize = query
        .get("pageToken")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let q_expr = query.get("q").map_or("", String::as_str);
    let drive_filter = query.get("driveId").map(String::as_str);
    let corpora = query.get("corpora").map(String::as_str);
    let include_all_drives = query
        .get("includeItemsFromAllDrives")
        .is_some_and(|v| v == "true");

    let mut matched: Vec<&FakeFile> = st
        .files
        .values()
        .filter(|f| {
            // Never return synthetic root nodes themselves in ordinary listings.
            if f.id == "root" || st.shared_drives.contains_key(&f.id) {
                return false;
            }
            if let Some(d_id) = drive_filter {
                if f.drive_id.as_deref() != Some(d_id) {
                    return false;
                }
            } else if corpora == Some("user") {
                if f.drive_id.is_some() {
                    return false;
                }
            } else if f.drive_id.is_some() && !include_all_drives {
                return false;
            }
            eval_drive_query(f, q_expr)
        })
        .collect();

    let order_by = query.get("orderBy").map_or("name", String::as_str);
    if order_by.contains("modifiedTime desc") {
        matched.sort_by(|a, b| b.modified_time.cmp(&a.modified_time).then(a.id.cmp(&b.id)));
    } else if order_by.contains("viewedByMeTime desc") {
        matched.sort_by(|a, b| {
            b.viewed_by_me_time
                .cmp(&a.viewed_by_me_time)
                .then(b.modified_time.cmp(&a.modified_time))
        });
    } else {
        matched.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then(a.id.cmp(&b.id))
        });
    }

    let end = (offset + page_size).min(matched.len());
    let slice = if offset < matched.len() {
        &matched[offset..end]
    } else {
        &[]
    };
    let next_token = (end < matched.len()).then(|| end.to_string());
    let files_json: Vec<serde_json::Value> = slice.iter().map(|f| f.to_api_json()).collect();

    let mut body = serde_json::json!({ "files": files_json });
    if let Some(tok) = next_token {
        body["nextPageToken"] = serde_json::Value::String(tok);
    }
    HttpResponse::json(200, &body)
}

fn eval_drive_query(file: &FakeFile, q: &str) -> bool {
    let trimmed = q.trim();
    if trimmed.is_empty() {
        return true;
    }

    for clause in split_and_clauses(trimmed) {
        let c = clause.trim();
        if c.is_empty() {
            continue;
        }
        if let Some(rest) = c.strip_suffix(" in parents") {
            let parent = unquote_drive_string(rest.trim());
            if !file.parents.iter().any(|p| p == &parent) {
                return false;
            }
        } else if c == "trashed = true" {
            if !file.trashed {
                return false;
            }
        } else if c == "trashed = false" {
            if file.trashed {
                return false;
            }
        } else if c == "starred = true" {
            if !file.starred {
                return false;
            }
        } else if c == "starred = false" {
            if file.starred {
                return false;
            }
        } else if c == "sharedWithMe = true" || c == "sharedWithMe" {
            if !file.shared_with_me {
                return false;
            }
        } else if let Some(val) = c.strip_prefix("name contains ") {
            let needle = unquote_drive_string(val.trim()).to_ascii_lowercase();
            if !file.name.to_ascii_lowercase().contains(&needle) {
                return false;
            }
        } else if let Some(val) = c.strip_prefix("name = ") {
            let expected = unquote_drive_string(val.trim());
            if file.name != expected {
                return false;
            }
        } else if let Some(val) = c.strip_prefix("mimeType = ") {
            let expected = unquote_drive_string(val.trim());
            if file.mime_type != expected {
                return false;
            }
        } else if let Some(val) = c.strip_prefix("mimeType != ") {
            let forbidden = unquote_drive_string(val.trim());
            if file.mime_type == forbidden {
                return false;
            }
        }
    }

    true
}

fn split_and_clauses(q: &str) -> Vec<String> {
    let mut clauses = Vec::new();
    let mut cur = String::new();
    let mut in_quote = false;
    let mut escaped = false;
    let chars: Vec<char> = q.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            cur.push(ch);
            escaped = false;
            i += 1;
            continue;
        }
        if ch == '\\' && in_quote {
            cur.push(ch);
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\'' {
            in_quote = !in_quote;
            cur.push(ch);
            i += 1;
            continue;
        }
        if !in_quote && i + 5 <= chars.len() {
            let window: String = chars[i..i + 5].iter().collect();
            if window.eq_ignore_ascii_case(" and ") {
                clauses.push(std::mem::take(&mut cur));
                i += 5;
                continue;
            }
        }
        cur.push(ch);
        i += 1;
    }
    if !cur.is_empty() {
        clauses.push(cur);
    }
    clauses
}

fn unquote_drive_string(s: &str) -> String {
    let inner = s
        .strip_prefix('\'')
        .and_then(|v| v.strip_suffix('\''))
        .unwrap_or(s);
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(next) = chars.next()
        {
            out.push(next);
            continue;
        }
        out.push(ch);
    }
    out
}

fn handle_files_create(st: &mut FakeDriveState, body: &[u8]) -> HttpResponse {
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(body) else {
        return HttpResponse::google_error(400, "invalid", "Invalid JSON payload");
    };
    let name = payload
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("Untitled")
        .to_owned();
    let mime_type = payload
        .get("mimeType")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("application/octet-stream")
        .to_owned();
    let parents: Vec<String> = payload
        .get("parents")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| vec!["root".to_owned()]);

    let drive_id = parents
        .first()
        .and_then(|p| st.files.get(p))
        .and_then(|pf| pf.drive_id.clone());
    let id = st.alloc_id("file");

    let file = FakeFile {
        id: id.clone(),
        drive_id,
        parents,
        name,
        mime_type: mime_type.clone(),
        content: Vec::new(),
        override_size: None,
        override_md5: None,
        override_sha256: None,
        virtual_fill_byte: None,
        head_revision_id: (!mime_type.starts_with("application/vnd.google-apps."))
            .then(|| "rev-1".to_owned()),
        version: 1,
        modified_time: "2026-12-09T12:00:00Z".to_owned(),
        viewed_by_me_time: Some("2026-12-09T12:00:00Z".to_owned()),
        trashed: false,
        starred: false,
        shared_with_me: false,
        shortcut_details: None,
        web_view_link: Some(format!("https://drive.google.com/file/d/{id}/view")),
        thumbnail_link: None,
        export_links: BTreeMap::new(),
        capabilities: FakeCapabilities::default(),
    };
    let json = file.to_api_json();
    st.files.insert(id, file);
    HttpResponse::json(200, &json)
}

fn handle_files_upload(
    st: &mut FakeDriveState,
    headers: &BTreeMap<String, String>,
    query: &BTreeMap<String, String>,
    body: &[u8],
) -> HttpResponse {
    let upload_type = query.get("uploadType").map_or("media", String::as_str);
    let (name, parents, mime_type, content) = if upload_type == "multipart" {
        let ct = headers.get("content-type").map_or("", String::as_str);
        let Some(boundary) = ct
            .split(';')
            .find_map(|part| part.trim().strip_prefix("boundary="))
            .map(|b| b.trim_matches('"'))
        else {
            return HttpResponse::google_error(400, "invalid", "Missing multipart boundary");
        };
        let delim = format!("--{boundary}");
        let parts: Vec<&[u8]> = split_bytes(body, delim.as_bytes());
        if parts.len() < 3 {
            return HttpResponse::google_error(400, "invalid", "Malformed multipart body");
        }
        let meta_part = extract_part_body(parts[1]);
        let media_part = extract_part_body(parts[2]);
        let Ok(meta) = serde_json::from_slice::<serde_json::Value>(meta_part) else {
            return HttpResponse::google_error(400, "invalid", "Invalid multipart metadata JSON");
        };
        let name = meta
            .get("name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("upload.bin")
            .to_owned();
        let parents = meta
            .get("parents")
            .and_then(serde_json::Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .filter(|v: &Vec<String>| !v.is_empty())
            .unwrap_or_else(|| vec!["root".to_owned()]);
        let mime_type = meta
            .get("mimeType")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("application/octet-stream")
            .to_owned();
        (name, parents, mime_type, media_part.to_vec())
    } else {
        let mime_type = headers
            .get("content-type")
            .cloned()
            .unwrap_or_else(|| "application/octet-stream".to_owned());
        (
            "upload.bin".to_owned(),
            vec!["root".to_owned()],
            mime_type,
            body.to_vec(),
        )
    };

    let parent_id = parents
        .first()
        .cloned()
        .unwrap_or_else(|| "root".to_owned());
    let drive_id = st.files.get(&parent_id).and_then(|p| p.drive_id.clone());
    let id = st.alloc_id("upl");
    let size_u64 = content.len() as u64;
    st.seed_file(&id, name, parent_id, mime_type, content, drive_id);
    st.quota.usage = st.quota.usage.saturating_add(size_u64);
    st.quota.usage_in_drive = st.quota.usage_in_drive.saturating_add(size_u64);
    let json = st.files[&id].to_api_json();
    HttpResponse::json(200, &json)
}

fn split_bytes<'a>(haystack: &'a [u8], needle: &[u8]) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    while let Some(pos) = haystack[start..]
        .windows(needle.len())
        .position(|w| w == needle)
    {
        out.push(&haystack[start..start + pos]);
        start += pos + needle.len();
    }
    out.push(&haystack[start..]);
    out
}

fn extract_part_body(part: &[u8]) -> &[u8] {
    let trimmed = part.strip_prefix(b"\r\n").unwrap_or(part);
    let body = if let Some(pos) = find_header_end(trimmed) {
        &trimmed[pos + 4..]
    } else {
        trimmed
    };
    body.strip_suffix(b"\r\n").unwrap_or(body)
}

fn handle_resumable_init(
    st: &mut FakeDriveState,
    existing_file_id: Option<String>,
    body: &[u8],
) -> HttpResponse {
    let payload: serde_json::Value = if body.is_empty() {
        serde_json::json!({})
    } else {
        match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(_) => return HttpResponse::google_error(400, "invalid", "Invalid JSON"),
        }
    };
    let name = payload
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("resumable.bin")
        .to_owned();
    let mime_type = payload
        .get("mimeType")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("application/octet-stream")
        .to_owned();
    let parents: Vec<String> = payload
        .get("parents")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or_else(|| vec!["root".to_owned()]);

    let sid = st.alloc_id("sess");
    let location = format!("{}/upload/session/{sid}", st.base_url);
    st.upload_sessions.insert(
        sid.clone(),
        FakeUploadSession {
            session_id: sid,
            name,
            parents,
            mime_type,
            existing_file_id,
            received_bytes: 0,
            total_bytes: None,
            sha256: Sha256::new(),
            md5: Md5::new(),
            content: Some(Vec::new()),
            finalized_file_id: None,
        },
    );

    let mut resp = HttpResponse::bytes(200, "application/json; charset=utf-8", Vec::new());
    resp.extra_headers.push(("Location".to_owned(), location));
    resp
}

#[allow(clippy::too_many_lines)]
fn handle_resumable_put(
    st: &mut FakeDriveState,
    session_id: &str,
    headers: &BTreeMap<String, String>,
    body: &[u8],
) -> ConnectionAction {
    if st.faults.expired_session_ids.contains(session_id) {
        return ConnectionAction::Response(HttpResponse::google_error(
            410,
            "gone",
            "Resumable upload session expired",
        ));
    }
    if !st.upload_sessions.contains_key(session_id) {
        return ConnectionAction::Response(HttpResponse::google_error(
            404,
            "notFound",
            "Upload session not found",
        ));
    }

    let content_range = headers.get("content-range").map_or("", String::as_str);

    // Offset probe: `Content-Range: bytes */<total>` or `bytes */*` with empty body
    if content_range.starts_with("bytes */") && body.is_empty() {
        let total_opt: Option<u64> = content_range
            .strip_prefix("bytes */")
            .and_then(|v| v.parse().ok());
        if total_opt == Some(0) {
            return ConnectionAction::Response(finalize_resumable_session(st, session_id));
        }
        let sess = &st.upload_sessions[session_id];
        if let Some(ref fid) = sess.finalized_file_id
            && let Some(file) = st.files.get(fid)
        {
            return ConnectionAction::Response(HttpResponse::json(200, &file.to_api_json()));
        }
        let mut resp = HttpResponse::bytes(308, "", Vec::new());
        if sess.received_bytes > 0 {
            resp.extra_headers.push((
                "Range".to_owned(),
                format!("bytes=0-{}", sess.received_bytes - 1),
            ));
        }
        return ConnectionAction::Response(resp);
    }

    // Zero-byte empty upload without Content-Range
    if body.is_empty() && content_range.is_empty() {
        return ConnectionAction::Response(finalize_resumable_session(st, session_id));
    }

    // Parse `Content-Range: bytes <start>-<end>/<total>`
    let Some((start, end, total)) = parse_content_range(content_range) else {
        return ConnectionAction::Response(HttpResponse::google_error(
            400,
            "invalid",
            "Malformed Content-Range header",
        ));
    };

    let expected_len = end.saturating_sub(start).saturating_add(1);
    if expected_len != body.len() as u64 {
        return ConnectionAction::Response(HttpResponse::google_error(
            400,
            "invalid",
            "Chunk body length does not match Content-Range",
        ));
    }

    let is_final = end + 1 == total;
    if !is_final && !body.len().is_multiple_of(RESUMABLE_CHUNK_GRANULARITY) {
        return ConnectionAction::Response(HttpResponse::google_error(
            400,
            "invalidChunkSize",
            "Non-final resumable upload chunks must be a multiple of 256 KiB",
        ));
    }

    // Fault injection: simulate abrupt TCP drop mid-chunk (`TS-06`)
    st.faults.upload_chunks_seen += 1;
    if st.faults.drop_tcp_after_upload_chunks > 0
        && st.faults.upload_chunks_seen == st.faults.drop_tcp_after_upload_chunks
    {
        st.faults.drop_tcp_after_upload_chunks = 0;
        return ConnectionAction::DropSocket;
    }

    let sess = st.upload_sessions.get_mut(session_id).expect("session");
    if start != sess.received_bytes {
        return ConnectionAction::Response(HttpResponse::google_error(
            400,
            "invalidRange",
            &format!(
                "Expected chunk starting at byte {}, got {start}",
                sess.received_bytes
            ),
        ));
    }

    sess.total_bytes = Some(total);
    sess.sha256.update(body);
    sess.md5.update(body);
    if total <= MAX_IN_MEMORY_CONTENT_BYTES {
        if let Some(ref mut buf) = sess.content {
            buf.extend_from_slice(body);
        }
    } else {
        // Keep RAM flat for multi-hundred-MiB / 2 GiB tests (`TS-01`).
        sess.content = None;
    }
    sess.received_bytes = end + 1;

    if is_final {
        ConnectionAction::Response(finalize_resumable_session(st, session_id))
    } else {
        let mut resp = HttpResponse::bytes(308, "", Vec::new());
        resp.extra_headers
            .push(("Range".to_owned(), format!("bytes=0-{end}")));
        ConnectionAction::Response(resp)
    }
}

fn finalize_resumable_session(st: &mut FakeDriveState, session_id: &str) -> HttpResponse {
    let sess = st.upload_sessions.get_mut(session_id).expect("session");
    let sha256_hex = format_digest(&sess.sha256.clone().finalize());
    let md5_hex = format_digest(&sess.md5.clone().finalize());
    let total = sess.received_bytes;
    let content = sess.content.take().unwrap_or_default();
    let name = sess.name.clone();
    let parents = sess.parents.clone();
    let mime_type = sess.mime_type.clone();
    let existing_id = sess.existing_file_id.clone();

    let file_id = existing_id.unwrap_or_else(|| st.alloc_id("res"));
    let parent_id = parents
        .first()
        .cloned()
        .unwrap_or_else(|| "root".to_owned());
    let drive_id = st
        .files
        .get(&file_id)
        .and_then(|f| f.drive_id.clone())
        .or_else(|| st.files.get(&parent_id).and_then(|p| p.drive_id.clone()));

    // Optional TOCTOU concurrent remote edit injection (`T5.3`, `TS-05`) right BEFORE finalizing
    // this upload, creating an intervening server revision between pre-flight and upload commit!
    if let Some(concurrent_bytes) = st.faults.toctou_inject_on_upload.remove(&file_id) {
        let _ = st.update_file_content_remote(&file_id, concurrent_bytes);
    }

    let rev_num = st.revisions.get(&file_id).map_or(1, |v| v.len() + 1);
    let rev_id = format!("rev-{rev_num}");
    let rev_bytes = (!content.is_empty()).then(|| content.clone());

    let file = FakeFile {
        id: file_id.clone(),
        drive_id: drive_id.clone(),
        parents,
        name,
        mime_type,
        content,
        override_size: Some(total),
        override_md5: Some(md5_hex.clone()),
        override_sha256: Some(sha256_hex),
        virtual_fill_byte: None,
        head_revision_id: Some(rev_id.clone()),
        version: i64::try_from(rev_num).unwrap_or(1),
        modified_time: "2026-12-10T12:00:00Z".to_owned(),
        viewed_by_me_time: Some("2026-12-10T12:00:00Z".to_owned()),
        trashed: false,
        starred: false,
        shared_with_me: false,
        shortcut_details: None,
        web_view_link: Some(format!("https://drive.google.com/file/d/{file_id}/view")),
        thumbnail_link: None,
        export_links: BTreeMap::new(),
        capabilities: FakeCapabilities::default(),
    };
    let json = file.to_api_json();
    st.files.insert(file_id.clone(), file);
    st.revisions
        .entry(file_id.clone())
        .or_default()
        .push(FakeRevision {
            id: rev_id.clone(),
            modified_time: "2026-12-10T12:00:00Z".to_owned(),
            size: Some(total.to_string()),
            md5_checksum: Some(md5_hex),
            keep_forever: false,
            last_modifying_user: st.user.clone(),
        });
    if let Some(bytes) = rev_bytes {
        st.revision_contents
            .insert((file_id.clone(), rev_id), bytes);
    }
    st.record_change_for_drive(drive_id.as_deref(), &file_id, false);
    st.quota.usage = st.quota.usage.saturating_add(total);
    st.quota.usage_in_drive = st.quota.usage_in_drive.saturating_add(total);

    if let Some(s) = st.upload_sessions.get_mut(session_id) {
        s.finalized_file_id = Some(file_id);
    }

    HttpResponse::json(200, &json)
}

fn parse_content_range(header: &str) -> Option<(u64, u64, u64)> {
    let rest = header.strip_prefix("bytes ")?;
    let (range_part, total_part) = rest.split_once('/')?;
    let (start_str, end_str) = range_part.split_once('-')?;
    let start = start_str.trim().parse::<u64>().ok()?;
    let end = end_str.trim().parse::<u64>().ok()?;
    let total = total_part.trim().parse::<u64>().ok()?;
    (start <= end && end < total).then_some((start, end, total))
}

fn parse_http_range(header: &str, total: u64) -> Option<(u64, u64)> {
    let rest = header.strip_prefix("bytes=")?;
    let (start_str, end_str) = rest.split_once('-')?;
    let start = start_str.trim().parse::<u64>().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_str.trim().is_empty() {
        total - 1
    } else {
        end_str.trim().parse::<u64>().ok()?.min(total - 1)
    };
    (start <= end).then_some((start, end))
}

fn handle_file_get(
    st: &mut FakeDriveState,
    file_id: &str,
    headers: &BTreeMap<String, String>,
    query: &BTreeMap<String, String>,
) -> ConnectionAction {
    let Some(file) = st.files.get(file_id) else {
        return ConnectionAction::Response(HttpResponse::google_error(
            404,
            "notFound",
            "File not found",
        ));
    };

    if query.get("alt").map(String::as_str) == Some("media") {
        let ack = query.get("acknowledgeAbuse").is_some_and(|v| v == "true");
        if st.faults.abusive_files.contains(file_id) && !ack {
            return ConnectionAction::Response(HttpResponse::google_error(
                403,
                "cannotDownloadAbusiveFile",
                "This file has been identified as malware or spam and cannot be downloaded without explicit consent.",
            ));
        }

        let total = file.total_size();
        let (status, start, len, is_partial) = if let Some(range_hdr) = headers.get("range") {
            if total == 0 {
                (200, 0, 0, false)
            } else if let Some((s, e)) = parse_http_range(range_hdr, total) {
                (206, s, e - s + 1, true)
            } else {
                return ConnectionAction::Response(HttpResponse::google_error(
                    416,
                    "rangeNotSatisfiable",
                    "Requested Range Not Satisfiable",
                ));
            }
        } else {
            (200, 0, total, false)
        };

        let content_type = file.mime_type.clone();
        let virtual_fill_byte = file.virtual_fill_byte;
        let bytes = if virtual_fill_byte.is_some() {
            Vec::new()
        } else {
            let s = usize::try_from(start).unwrap_or(0).min(file.content.len());
            let e = usize::try_from(start + len)
                .unwrap_or(file.content.len())
                .min(file.content.len());
            file.content[s..e].to_vec()
        };
        let truncate_after = st.faults.drop_tcp_after_download_bytes.take();
        let delay_ms = st.faults.download_delay_ms.unwrap_or(0);
        st.media_range_requests
            .push((file_id.to_owned(), headers.get("range").cloned()));

        return ConnectionAction::StreamRange {
            status,
            content_type,
            start,
            len,
            total,
            is_partial,
            virtual_fill_byte,
            bytes,
            truncate_after,
            delay_ms,
        };
    }

    ConnectionAction::Response(HttpResponse::json(200, &file.to_api_json()))
}

fn handle_file_update(
    st: &mut FakeDriveState,
    file_id: &str,
    query: &BTreeMap<String, String>,
    body: &[u8],
) -> HttpResponse {
    let payload: serde_json::Value = if body.is_empty() {
        serde_json::json!({})
    } else {
        match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(_) => return HttpResponse::google_error(400, "invalid", "Invalid JSON"),
        }
    };

    let Some(file) = st.files.get_mut(file_id) else {
        return HttpResponse::google_error(404, "notFound", "File not found");
    };

    if let Some(name) = payload.get("name").and_then(serde_json::Value::as_str) {
        name.clone_into(&mut file.name);
    }
    if let Some(trashed) = payload.get("trashed").and_then(serde_json::Value::as_bool) {
        file.trashed = trashed;
    }
    if let Some(starred) = payload.get("starred").and_then(serde_json::Value::as_bool) {
        file.starred = starred;
    }
    if let Some(remove) = query.get("removeParents") {
        for pid in remove.split(',').filter(|s| !s.is_empty()) {
            file.parents.retain(|p| p != pid);
        }
    }
    if let Some(add) = query.get("addParents") {
        for pid in add.split(',').filter(|s| !s.is_empty()) {
            if !file.parents.iter().any(|p| p == pid) {
                file.parents.push(pid.to_owned());
            }
        }
    }

    file.version += 1;
    let drive_id = file.drive_id.clone();
    let json = file.to_api_json();
    st.record_change_for_drive(drive_id.as_deref(), file_id, false);
    HttpResponse::json(200, &json)
}

fn handle_file_copy(st: &mut FakeDriveState, file_id: &str, body: &[u8]) -> HttpResponse {
    let Some(orig) = st.files.get(file_id).cloned() else {
        return HttpResponse::google_error(404, "notFound", "File not found");
    };
    let payload: serde_json::Value = if body.is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_slice(body).unwrap_or_else(|_| serde_json::json!({}))
    };

    let new_id = st.alloc_id("copy");
    let mut cloned = orig;
    cloned.id.clone_from(&new_id);
    cloned.name = payload
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map_or_else(|| format!("Copy of {}", cloned.name), str::to_owned);
    if let Some(parents) = payload
        .get("parents")
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty())
    {
        cloned.parents = parents;
    }
    cloned.trashed = false;
    cloned.version = 1;
    let json = cloned.to_api_json();
    st.files.insert(new_id, cloned);
    HttpResponse::json(200, &json)
}

fn handle_file_delete(st: &mut FakeDriveState, file_id: &str) -> HttpResponse {
    let Some(removed) = st.files.remove(file_id) else {
        return HttpResponse::google_error(404, "notFound", "File not found");
    };
    st.permissions.remove(file_id);
    st.revisions.remove(file_id);
    st.record_change_for_drive(removed.drive_id.as_deref(), file_id, true);
    HttpResponse::no_content()
}

fn handle_changes_start_token(
    st: &FakeDriveState,
    query: &BTreeMap<String, String>,
) -> HttpResponse {
    let key = query
        .get("driveId")
        .filter(|s| !s.is_empty())
        .map_or("my_drive", String::as_str);
    let next_seq = st.change_logs.get(key).map_or(0, Vec::len) + 1;
    HttpResponse::json(
        200,
        &serde_json::json!({ "startPageToken": next_seq.to_string() }),
    )
}

fn handle_changes_list(st: &FakeDriveState, query: &BTreeMap<String, String>) -> HttpResponse {
    let Some(token_raw) = query.get("pageToken") else {
        return HttpResponse::google_error(400, "required", "pageToken is required");
    };
    if st.faults.expired_page_tokens.contains(token_raw) {
        return HttpResponse::google_error(
            410,
            "invalidPageToken",
            "The specified pageToken has expired or is no longer valid.",
        );
    }
    let Ok(start_seq) = token_raw.parse::<usize>() else {
        return HttpResponse::google_error(400, "invalidPageToken", "Malformed pageToken");
    };
    if start_seq == 0 {
        return HttpResponse::google_error(400, "invalidPageToken", "pageToken must be >= 1");
    }

    let key = query
        .get("driveId")
        .filter(|s| !s.is_empty())
        .map_or("my_drive", String::as_str);
    let page_size: usize = query
        .get("pageSize")
        .and_then(|v| v.parse().ok())
        .unwrap_or(100)
        .max(1);

    let log = st.change_logs.get(key).map_or(&[][..], Vec::as_slice);
    let start_idx = start_seq.saturating_sub(1);
    let end_idx = (start_idx + page_size).min(log.len());

    let mut changes_json = Vec::new();
    if start_idx < log.len() {
        for ch in &log[start_idx..end_idx] {
            let mut obj = serde_json::Map::new();
            obj.insert(
                "kind".into(),
                serde_json::Value::String("drive#change".to_owned()),
            );
            obj.insert(
                "changeType".into(),
                serde_json::Value::String("file".to_owned()),
            );
            obj.insert(
                "fileId".into(),
                serde_json::Value::String(ch.file_id.clone()),
            );
            obj.insert("removed".into(), serde_json::Value::Bool(ch.removed));
            obj.insert("time".into(), serde_json::Value::String(ch.time.clone()));
            if let Some(ref did) = ch.drive_id {
                obj.insert("driveId".into(), serde_json::Value::String(did.clone()));
            }
            if !ch.removed
                && let Some(file) = st.files.get(&ch.file_id)
            {
                obj.insert("file".into(), file.to_api_json());
            }
            changes_json.push(serde_json::Value::Object(obj));
        }
    }

    let mut body = serde_json::json!({ "changes": changes_json });
    if end_idx < log.len() {
        body["nextPageToken"] = serde_json::Value::String((end_idx + 1).to_string());
    } else {
        body["newStartPageToken"] = serde_json::Value::String((log.len() + 1).to_string());
    }
    HttpResponse::json(200, &body)
}

fn handle_revision_get(
    st: &FakeDriveState,
    file_id: &str,
    rev_id: &str,
    query: &BTreeMap<String, String>,
) -> HttpResponse {
    let Some(revs) = st.revisions.get(file_id) else {
        return HttpResponse::google_error(404, "notFound", "File revisions not found");
    };
    let Some(rev) = revs.iter().find(|r| r.id == rev_id) else {
        return HttpResponse::google_error(404, "notFound", "Revision not found");
    };
    if query.get("alt").map(String::as_str) == Some("media") {
        let bytes = st
            .revision_contents
            .get(&(file_id.to_owned(), rev_id.to_owned()))
            .cloned()
            .unwrap_or_default();
        return HttpResponse::bytes(200, "application/octet-stream", bytes);
    }
    HttpResponse::json(200, &serde_json::to_value(rev).unwrap_or_default())
}

fn handle_file_export(
    st: &FakeDriveState,
    file_id: &str,
    query: &BTreeMap<String, String>,
) -> HttpResponse {
    let Some(file) = st.files.get(file_id) else {
        return HttpResponse::google_error(404, "notFound", "File not found");
    };
    let Some(mime) = query.get("mimeType") else {
        return HttpResponse::google_error(400, "required", "mimeType is required");
    };

    if matches!(
        file.mime_type.as_str(),
        "application/vnd.google-apps.form"
            | "application/vnd.google-apps.site"
            | "application/vnd.google-apps.map"
            | "application/vnd.google-apps.script"
    ) {
        return HttpResponse::google_error(
            403,
            "fileNotExportable",
            "Export is not supported for this Google Workspace file type.",
        );
    }

    if st.faults.export_size_limit_files.contains(file_id) {
        return HttpResponse::google_error(
            403,
            "exportSizeLimitExceeded",
            "This file is too large to be exported.",
        );
    }

    let Some(bytes) = st.exports.get(&(file_id.to_owned(), mime.clone())) else {
        return HttpResponse::google_error(400, "invalid", "Unsupported export MIME type");
    };

    if bytes.len() > EXPORT_ENDPOINT_MAX_BYTES {
        return HttpResponse::google_error(
            403,
            "exportSizeLimitExceeded",
            "This file is too large to be exported.",
        );
    }

    HttpResponse::bytes(200, mime.clone(), bytes.clone())
}

fn handle_export_link(st: &FakeDriveState, sub_path: &str) -> HttpResponse {
    let parts: Vec<&str> = sub_path.split('/').collect();
    if parts.len() != 2 {
        return HttpResponse::google_error(404, "notFound", "Invalid export link");
    }
    let (file_id, key) = (parts[0], parts[1]);

    if st.faults.export_link_redirect_files.contains(file_id) {
        let mut resp = HttpResponse::bytes(
            302,
            "text/html; charset=utf-8",
            b"<html><body>Redirecting to login...</body></html>".to_vec(),
        );
        resp.extra_headers.push((
            "Location".to_owned(),
            "https://accounts.google.com/ServiceLogin".to_owned(),
        ));
        return resp;
    }

    if st.faults.export_link_html_files.contains(file_id) {
        return HttpResponse::bytes(
            200,
            "text/html; charset=utf-8",
            b"<!DOCTYPE html><html><body>Sign in - Google Accounts</body></html>".to_vec(),
        );
    }

    if st.faults.export_link_timeout_files.contains(file_id) {
        return HttpResponse::google_error(
            504,
            "backendError",
            "Server export timed out for oversized Workspace document.",
        );
    }

    let Some(bytes) = st.exports.get(&(file_id.to_owned(), key.to_owned())) else {
        return HttpResponse::google_error(404, "notFound", "Export payload missing");
    };

    HttpResponse::bytes(200, "application/pdf", bytes.clone())
}

fn handle_permissions_list(st: &FakeDriveState, file_id: &str) -> HttpResponse {
    if !st.files.contains_key(file_id) {
        return HttpResponse::google_error(404, "notFound", "File not found");
    }
    let perms = st.permissions.get(file_id).cloned().unwrap_or_default();
    HttpResponse::json(200, &serde_json::json!({ "permissions": perms }))
}

fn handle_permissions_create(
    st: &mut FakeDriveState,
    file_id: &str,
    query: &BTreeMap<String, String>,
    body: &[u8],
) -> HttpResponse {
    let Some(file) = st.files.get(file_id) else {
        return HttpResponse::google_error(404, "notFound", "File not found");
    };
    if !file.capabilities.can_share {
        return HttpResponse::google_error(
            403,
            "cannotShareFile",
            "User does not have permission to share this file.",
        );
    }
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(body) else {
        return HttpResponse::google_error(400, "invalid", "Invalid permission payload");
    };
    let perm_type = payload
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("user")
        .to_owned();
    let role = payload
        .get("role")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("reader")
        .to_owned();

    if perm_type == "anyone"
        && st.faults.require_expansive_access_files.contains(file_id)
        && query.get("enforceExpansiveAccess").map(String::as_str) != Some("true")
    {
        return HttpResponse::google_error(
            403,
            "expansiveAccessRequired",
            "enforceExpansiveAccess=true is required for public sharing.",
        );
    }

    let perm_id = st.alloc_id("perm");
    let perm = FakePermission {
        id: perm_id,
        role,
        perm_type,
        email_address: payload
            .get("emailAddress")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        display_name: payload
            .get("emailAddress")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        domain: payload
            .get("domain")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        allow_file_discovery: payload
            .get("allowFileDiscovery")
            .and_then(serde_json::Value::as_bool),
    };
    st.permissions
        .entry(file_id.to_owned())
        .or_default()
        .push(perm.clone());

    HttpResponse::json(200, &serde_json::to_value(&perm).unwrap_or_default())
}

fn handle_permissions_update(
    st: &mut FakeDriveState,
    file_id: &str,
    perm_id: &str,
    body: &[u8],
) -> HttpResponse {
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(body) else {
        return HttpResponse::google_error(400, "invalid", "Invalid JSON");
    };
    let Some(perms) = st.permissions.get_mut(file_id) else {
        return HttpResponse::google_error(404, "notFound", "Permission not found");
    };
    let Some(perm) = perms.iter_mut().find(|p| p.id == perm_id) else {
        return HttpResponse::google_error(404, "notFound", "Permission not found");
    };
    if let Some(role) = payload.get("role").and_then(serde_json::Value::as_str) {
        role.clone_into(&mut perm.role);
    }
    HttpResponse::json(200, &serde_json::to_value(perm).unwrap_or_default())
}

fn handle_permissions_delete(
    st: &mut FakeDriveState,
    file_id: &str,
    perm_id: &str,
) -> HttpResponse {
    let Some(perms) = st.permissions.get_mut(file_id) else {
        return HttpResponse::google_error(404, "notFound", "Permission not found");
    };
    let before = perms.len();
    perms.retain(|p| p.id != perm_id);
    if perms.len() == before {
        return HttpResponse::google_error(404, "notFound", "Permission not found");
    }
    HttpResponse::no_content()
}

fn handle_revisions_list(st: &FakeDriveState, file_id: &str) -> HttpResponse {
    if !st.files.contains_key(file_id) {
        return HttpResponse::google_error(404, "notFound", "File not found");
    }
    let revs = st.revisions.get(file_id).cloned().unwrap_or_default();
    HttpResponse::json(200, &serde_json::json!({ "revisions": revs }))
}

fn handle_revision_update(
    st: &mut FakeDriveState,
    file_id: &str,
    rev_id: &str,
    body: &[u8],
) -> HttpResponse {
    let Ok(payload) = serde_json::from_slice::<serde_json::Value>(body) else {
        return HttpResponse::google_error(400, "invalid", "Invalid JSON");
    };
    let Some(revs) = st.revisions.get_mut(file_id) else {
        return HttpResponse::google_error(404, "notFound", "Revision not found");
    };
    let Some(rev) = revs.iter_mut().find(|r| r.id == rev_id) else {
        return HttpResponse::google_error(404, "notFound", "Revision not found");
    };
    if let Some(keep) = payload
        .get("keepForever")
        .and_then(serde_json::Value::as_bool)
    {
        rev.keep_forever = keep;
    }
    HttpResponse::json(200, &serde_json::to_value(rev).unwrap_or_default())
}

fn status_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        206 => "Partial Content",
        302 => "Found",
        308 => "Resume Incomplete",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        410 => "Gone",
        416 => "Range Not Satisfiable",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    }
}

fn format_digest(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hex_md5(bytes: &[u8]) -> String {
    let digest = Md5::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}
