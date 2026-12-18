#![forbid(unsafe_code)]

//! Typed Google Drive API v3 REST client, Workspace export handler, and adaptive pacer.

pub mod changes;
pub mod client;
pub mod endpoints;
pub mod error;
pub mod models;
pub mod pacer;
pub mod query;
pub mod resumable;
pub mod workspace;

pub use changes::{
    ChangesListResponse, DriveChange, StartPageTokenResponse, changes_list_fields,
    is_expired_change_token_error,
};
pub use client::{AccessTokenProvider, DriveClient, StaticTokenProvider, TokenFuture};
pub use endpoints::{DriveEndpoints, GOOGLE_DRIVE_API_BASE_URL, GOOGLE_DRIVE_UPLOAD_BASE_URL};
pub use error::{DriveApiError, GoogleErrorBody, GoogleErrorDetail, GoogleErrorEnvelope};
pub use models::{
    ABOUT_FIELDS, AboutInfo, CopyFileRequest, CreateFileRequest, CreatePermissionRequest,
    DRIVE_LIST_FIELDS, DriveFile, DriveListPage, DrivePermission, DriveRevision, DriveUser,
    FILE_FIELDS, FILE_LIST_FIELDS, FileCapabilities, FileListPage, GOOGLE_DOC_MIME,
    GOOGLE_DRAWING_MIME, GOOGLE_FOLDER_MIME, GOOGLE_SHEET_MIME, GOOGLE_SHORTCUT_MIME,
    GOOGLE_SLIDES_MIME, ListFilesParams, PERMISSION_FIELDS, PERMISSION_LIST_FIELDS,
    PermanentDeleteConfirmation, REVISION_LIST_FIELDS, SharedDrive, ShortcutDetails, StorageQuota,
    UpdateFileRequest, UpdatePermissionRequest,
};
pub use pacer::{AdaptivePacer, PacerConfig, RetryDecision};
pub use query::{DriveQuery, escape_drive_literal};
pub use resumable::{
    ResumableChunkOutcome, ResumableProbeOutcome, parse_committed_range_next_offset,
};
pub use workspace::{
    DEFAULT_MAX_EXPORT_BYTES, DEFAULT_MAX_THUMBNAIL_BYTES, DownloadOutcome, ExportMethod,
    ExportOutcome, WorkspaceExportFormat, open_workspace_in_browser, supported_export_formats,
    validate_workspace_web_url,
};
