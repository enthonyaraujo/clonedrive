use clonedrive_core::{DriveId, FileId, disambiguate_filename, sanitize_remote_filename};
use clonedrive_storage::{QuotaRecord, RemoteNodeRecord, SharedDriveRecord};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Google Drive folder MIME type.
pub const GOOGLE_FOLDER_MIME: &str = "application/vnd.google-apps.folder";
/// Google Drive shortcut MIME type.
pub const GOOGLE_SHORTCUT_MIME: &str = "application/vnd.google-apps.shortcut";
/// Google Docs MIME type.
pub const GOOGLE_DOC_MIME: &str = "application/vnd.google-apps.document";
/// Google Sheets MIME type.
pub const GOOGLE_SHEET_MIME: &str = "application/vnd.google-apps.spreadsheet";
/// Google Slides MIME type.
pub const GOOGLE_SLIDES_MIME: &str = "application/vnd.google-apps.presentation";
/// Google Drawings MIME type.
pub const GOOGLE_DRAWING_MIME: &str = "application/vnd.google-apps.drawing";

/// Minimal partial-response `fields` mask for single `files.get` / `create` / `update` / `copy`.
pub const FILE_FIELDS: &str = "id,name,mimeType,driveId,parents,size,md5Checksum,sha256Checksum,headRevisionId,version,modifiedTime,viewedByMeTime,trashed,starred,shared,sharedWithMeTime,shortcutDetails(targetId,targetMimeType),webViewLink,thumbnailLink,exportLinks,capabilities(canEdit,canShare,canTrash,canDelete,canRename,canMoveItemWithinDrive,canDownload,canCopy)";

/// Minimal partial-response `fields` mask for paginated `files.list`.
pub const FILE_LIST_FIELDS: &str = "nextPageToken,files(id,name,mimeType,driveId,parents,size,md5Checksum,sha256Checksum,headRevisionId,version,modifiedTime,viewedByMeTime,trashed,starred,shared,sharedWithMeTime,shortcutDetails(targetId,targetMimeType),webViewLink,thumbnailLink,exportLinks,capabilities(canEdit,canShare,canTrash,canDelete,canRename,canMoveItemWithinDrive,canDownload,canCopy))";

/// Minimal partial-response `fields` mask for `about.get`.
pub const ABOUT_FIELDS: &str = "user(displayName,emailAddress,permissionId),storageQuota(limit,usage,usageInDrive,usageInDriveTrash),maxUploadSize";

/// Minimal partial-response `fields` mask for `drives.list`.
pub const DRIVE_LIST_FIELDS: &str = "nextPageToken,drives(id,name)";

/// Minimal partial-response `fields` mask for `permissions.list`.
pub const PERMISSION_LIST_FIELDS: &str =
    "permissions(id,role,type,emailAddress,displayName,domain,allowFileDiscovery)";

/// Minimal partial-response `fields` mask for a single permission resource.
pub const PERMISSION_FIELDS: &str =
    "id,role,type,emailAddress,displayName,domain,allowFileDiscovery";

/// Minimal partial-response `fields` mask for `revisions.list`.
pub const REVISION_LIST_FIELDS: &str = "revisions(id,modifiedTime,size,md5Checksum,keepForever,lastModifyingUser(displayName,emailAddress,permissionId))";

/// Token proving the caller explicitly confirmed permanent Trash deletion (`AGENTS.md` §3.10).
///
/// Ordinary sync/FUSE/file-manager deletions MUST call [`crate::DriveClient::trash_file`] instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermanentDeleteConfirmation {
    confirmed_trash_delete: bool,
}

impl PermanentDeleteConfirmation {
    /// Constructs an explicit confirmation token for permanent `files.delete` from Trash.
    pub const fn confirmed_trash_delete() -> Self {
        Self {
            confirmed_trash_delete: true,
        }
    }

    pub(crate) const fn is_confirmed(self) -> bool {
        self.confirmed_trash_delete
    }
}

/// Capabilities reported by Drive API v3 for a file or folder.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCapabilities {
    #[serde(default)]
    pub can_edit: bool,
    #[serde(default)]
    pub can_share: bool,
    #[serde(default)]
    pub can_trash: bool,
    #[serde(default)]
    pub can_delete: bool,
    #[serde(default)]
    pub can_rename: bool,
    #[serde(default)]
    pub can_move_item_within_drive: bool,
    #[serde(default)]
    pub can_download: bool,
    #[serde(default)]
    pub can_copy: bool,
}

/// Shortcut target metadata returned for `application/vnd.google-apps.shortcut` files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutDetails {
    pub target_id: String,
    #[serde(default)]
    pub target_mime_type: Option<String>,
}

/// Typed Google Drive API v3 `File` resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveFile {
    pub id: String,
    pub name: String,
    pub mime_type: String,
    #[serde(default)]
    pub drive_id: Option<String>,
    #[serde(default)]
    pub parents: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_opt_u64_from_str_or_num")]
    pub size: Option<u64>,
    #[serde(default)]
    pub md5_checksum: Option<String>,
    #[serde(default)]
    pub sha256_checksum: Option<String>,
    #[serde(default)]
    pub head_revision_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_i64_from_str_or_num")]
    pub version: i64,
    #[serde(default)]
    pub modified_time: Option<String>,
    #[serde(default)]
    pub viewed_by_me_time: Option<String>,
    #[serde(default)]
    pub trashed: bool,
    #[serde(default)]
    pub starred: bool,
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub shared_with_me_time: Option<String>,
    #[serde(default)]
    pub shortcut_details: Option<ShortcutDetails>,
    #[serde(default)]
    pub web_view_link: Option<String>,
    #[serde(default)]
    pub thumbnail_link: Option<String>,
    #[serde(default)]
    pub export_links: BTreeMap<String, String>,
    #[serde(default)]
    pub capabilities: FileCapabilities,
}

impl DriveFile {
    /// Returns `true` if this node is a Google Drive folder.
    pub fn is_folder(&self) -> bool {
        self.mime_type == GOOGLE_FOLDER_MIME
    }

    /// Returns `true` if this node is a Google Drive shortcut.
    pub fn is_shortcut(&self) -> bool {
        self.mime_type == GOOGLE_SHORTCUT_MIME
    }

    /// Returns `true` if this node is a native Google Workspace document (Docs, Sheets, Slides, etc.).
    pub fn is_workspace_doc(&self) -> bool {
        self.mime_type.starts_with("application/vnd.google-apps.")
            && !self.is_folder()
            && !self.is_shortcut()
    }

    /// Returns a POSIX-safe local filename derived from the untrusted remote `name` (`T-T01`).
    ///
    /// Rejects `/`, `\`, `\0`, `.`, `..`, control characters, and `> 255` bytes by falling back to
    /// a deterministic sanitized placeholder anchored to `file_id`.
    pub fn safe_local_name(&self) -> String {
        if let Ok(clean) = sanitize_remote_filename(&self.name) {
            return clean;
        }
        let cleaned: String = self
            .name
            .chars()
            .map(|ch| {
                if ch == '/' || ch == '\\' || ch == '\0' || ch.is_control() {
                    '_'
                } else {
                    ch
                }
            })
            .collect();
        let trimmed = cleaned.trim_matches('.');
        let base = if trimmed.is_empty() {
            "unnamed"
        } else {
            trimmed
        };
        if let Ok(file_id) = FileId::new(&self.id) {
            disambiguate_filename(base, &file_id)
        } else {
            "unnamed".to_owned()
        }
    }

    /// Converts this API resource into a SQLite [`RemoteNodeRecord`] for `remote_nodes`.
    pub fn to_storage_record(&self) -> Result<RemoteNodeRecord, clonedrive_core::CoreError> {
        let file_id = FileId::new(&self.id)?;
        let drive_id = match self.drive_id.as_deref() {
            Some(id) if !id.is_empty() => DriveId::new(id)?,
            _ => DriveId::my_drive(),
        };
        let parent_id = self.parents.first().map(FileId::new).transpose()?;
        let shortcut_target_id = self
            .shortcut_details
            .as_ref()
            .map(|s| FileId::new(&s.target_id))
            .transpose()?;
        let shortcut_target_mime = self
            .shortcut_details
            .as_ref()
            .and_then(|s| s.target_mime_type.clone());
        let capabilities_json = serde_json::to_string(&self.capabilities).ok();
        let export_links_json = (!self.export_links.is_empty())
            .then(|| serde_json::to_string(&self.export_links).ok())
            .flatten();

        Ok(RemoteNodeRecord {
            file_id,
            drive_id,
            parent_id,
            name: self.name.clone(),
            mime_type: self.mime_type.clone(),
            size_bytes: self.size.unwrap_or(0),
            md5_checksum: self.md5_checksum.clone(),
            sha256_checksum: self.sha256_checksum.clone(),
            head_revision_id: self.head_revision_id.clone(),
            version: self.version,
            modified_time: self.modified_time.clone(),
            viewed_by_me_time: self.viewed_by_me_time.clone(),
            trashed: self.trashed,
            starred: self.starred,
            shared_with_me: self.shared || self.shared_with_me_time.is_some(),
            shortcut_target_id,
            shortcut_target_mime,
            web_view_link: self.web_view_link.clone(),
            thumbnail_link: self.thumbnail_link.clone(),
            capabilities_json,
            export_links_json,
            updated_at: 0,
        })
    }
}

/// Paginated response from `files.list`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileListPage {
    #[serde(default)]
    pub files: Vec<DriveFile>,
    #[serde(default)]
    pub next_page_token: Option<String>,
}

/// Parameters for `files.list`.
#[derive(Debug, Clone, Default)]
pub struct ListFilesParams {
    pub query: Option<String>,
    pub page_size: Option<u32>,
    pub page_token: Option<String>,
    pub order_by: Option<String>,
    pub drive_id: Option<String>,
    pub include_items_from_all_drives: bool,
    pub supports_all_drives: bool,
    pub corpora: Option<String>,
}

impl ListFilesParams {
    /// Creates standard parameters with `supportsAllDrives=true` and `includeItemsFromAllDrives=true`.
    pub fn all_drives() -> Self {
        Self {
            include_items_from_all_drives: true,
            supports_all_drives: true,
            ..Self::default()
        }
    }
}

/// Request body for `files.create` (folder or metadata-only file).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateFileRequest {
    pub name: String,
    pub mime_type: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<String>,
}

impl CreateFileRequest {
    /// Helper for creating a Drive folder under `parent_id` (or `"root"` when `None`).
    pub fn folder(name: impl Into<String>, parent_id: Option<String>) -> Self {
        Self {
            name: name.into(),
            mime_type: GOOGLE_FOLDER_MIME.to_owned(),
            parents: parent_id.into_iter().collect(),
        }
    }
}

/// Request payload for `files.update` (rename, move, star, trash, restore).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateFileRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trashed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starred: Option<bool>,
    #[serde(skip_serializing)]
    pub add_parents: Vec<String>,
    #[serde(skip_serializing)]
    pub remove_parents: Vec<String>,
}

/// Request body for `files.copy`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyFileRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parents: Vec<String>,
}

/// User metadata returned by `about.get` or revisions.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveUser {
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub email_address: String,
    #[serde(default)]
    pub permission_id: String,
}

/// Storage quota returned by `about.get` (`AUTH-07`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageQuota {
    #[serde(default, deserialize_with = "deserialize_opt_u64_from_str_or_num")]
    pub limit: Option<u64>,
    #[serde(default, deserialize_with = "deserialize_u64_from_str_or_num")]
    pub usage: u64,
    #[serde(default, deserialize_with = "deserialize_u64_from_str_or_num")]
    pub usage_in_drive: u64,
    #[serde(default, deserialize_with = "deserialize_u64_from_str_or_num")]
    pub usage_in_drive_trash: u64,
}

impl StorageQuota {
    /// Converts quota to a SQLite [`QuotaRecord`].
    pub const fn to_storage_record(&self) -> QuotaRecord {
        QuotaRecord {
            limit_bytes: self.limit,
            usage_bytes: self.usage,
            usage_in_drive_bytes: self.usage_in_drive,
            usage_in_trash_bytes: self.usage_in_drive_trash,
            updated_at: 0,
        }
    }
}

/// Response from `about.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AboutInfo {
    #[serde(default)]
    pub user: DriveUser,
    #[serde(default)]
    pub storage_quota: StorageQuota,
    #[serde(default, deserialize_with = "deserialize_opt_u64_from_str_or_num")]
    pub max_upload_size: Option<u64>,
}

/// Shared Drive metadata returned by `drives.list` (`FM-10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedDrive {
    pub id: String,
    pub name: String,
}

impl SharedDrive {
    /// Converts to a SQLite [`SharedDriveRecord`].
    pub fn to_storage_record(&self) -> Result<SharedDriveRecord, clonedrive_core::CoreError> {
        Ok(SharedDriveRecord {
            drive_id: DriveId::new(&self.id)?,
            name: self.name.clone(),
            updated_at: 0,
        })
    }
}

/// Paginated response from `drives.list`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveListPage {
    #[serde(default)]
    pub drives: Vec<SharedDrive>,
    #[serde(default)]
    pub next_page_token: Option<String>,
}

/// Drive sharing permission resource (`FM-11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrivePermission {
    pub id: String,
    pub role: String,
    #[serde(rename = "type")]
    pub perm_type: String,
    #[serde(default)]
    pub email_address: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub allow_file_discovery: Option<bool>,
}

/// Request payload for `permissions.create`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePermissionRequest {
    pub role: String,
    #[serde(rename = "type")]
    pub perm_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_file_discovery: Option<bool>,
    #[serde(skip_serializing)]
    pub send_notification_email: Option<bool>,
    #[serde(skip_serializing)]
    pub enforce_expansive_access: bool,
}

/// Request payload for `permissions.update`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePermissionRequest {
    pub role: String,
}

/// File revision resource returned by `revisions.list` (`FM-12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveRevision {
    pub id: String,
    #[serde(default)]
    pub modified_time: Option<String>,
    #[serde(default, deserialize_with = "deserialize_opt_u64_from_str_or_num")]
    pub size: Option<u64>,
    #[serde(default)]
    pub md5_checksum: Option<String>,
    #[serde(default)]
    pub keep_forever: bool,
    #[serde(default)]
    pub last_modifying_user: Option<DriveUser>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum StrOrU64 {
    Str(String),
    Num(u64),
}

fn deserialize_opt_u64_from_str_or_num<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let opt = Option::<StrOrU64>::deserialize(deserializer)?;
    match opt {
        None => Ok(None),
        Some(StrOrU64::Num(n)) => Ok(Some(n)),
        Some(StrOrU64::Str(s)) => {
            if s.trim().is_empty() {
                Ok(None)
            } else {
                s.trim()
                    .parse::<u64>()
                    .map(Some)
                    .map_err(serde::de::Error::custom)
            }
        }
    }
}

fn deserialize_u64_from_str_or_num<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(deserialize_opt_u64_from_str_or_num(deserializer)?.unwrap_or(0))
}

fn deserialize_i64_from_str_or_num<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StrOrI64 {
        Str(String),
        Num(i64),
    }

    match Option::<StrOrI64>::deserialize(deserializer)? {
        None => Ok(0),
        Some(StrOrI64::Num(n)) => Ok(n),
        Some(StrOrI64::Str(s)) => s.trim().parse::<i64>().map_err(serde::de::Error::custom),
    }
}
