#![forbid(unsafe_code)]

//! Session D-Bus (`zbus`) interfaces, DTOs, and signals shared by `clonedrived`,
//! `clonedrive-gui`, and `clonedrive-cli`.
//!
//! Security invariant (`T-S02`, `T-I03`, `AGENTS.md` §3): D-Bus responses and signals NEVER
//! expose OAuth access tokens, refresh tokens, or BYOC client secrets.

use clonedrive_core::AccountId;
use serde::{Deserialize, Serialize};
use zbus::zvariant::Type;

/// Current D-Bus IPC schema version.
pub const IPC_SCHEMA_VERSION: u32 = 7;

/// Well-known session D-Bus service name for `clonedrived`.
pub const BUS_NAME: &str = "org.clonedrive.Daemon1";

/// Well-known D-Bus object path for the root daemon service.
pub const DAEMON_OBJECT_PATH: &str = "/org/clonedrive/Daemon";

/// Well-known D-Bus interface name for the root daemon service.
pub const DAEMON_INTERFACE: &str = "org.clonedrive.Daemon1";

/// Well-known D-Bus object path for the cloud file manager service (Stage 03).
pub const FILES_OBJECT_PATH: &str = "/org/clonedrive/Files";

/// Well-known D-Bus interface name for the cloud file manager service (Stage 03).
pub const FILES_INTERFACE: &str = "org.clonedrive.Files1";

/// Well-known D-Bus object path for the transfers service (Stage 04).
pub const TRANSFERS_OBJECT_PATH: &str = "/org/clonedrive/Transfers";

/// Well-known D-Bus interface name for the transfers service (Stage 04).
pub const TRANSFERS_INTERFACE: &str = "org.clonedrive.Transfers1";

/// Well-known D-Bus object path for the bidirectional sync service (Stage 05).
pub const SYNC_OBJECT_PATH: &str = "/org/clonedrive/Sync";

/// Well-known D-Bus interface name for the bidirectional sync service (Stage 05).
pub const SYNC_INTERFACE: &str = "org.clonedrive.Sync1";

/// Well-known D-Bus object path for the bounded cache & offline pinning service (Stage 06).
pub const OFFLINE_OBJECT_PATH: &str = "/org/clonedrive/Offline";

/// Well-known D-Bus interface name for the bounded cache & offline pinning service (Stage 06).
pub const OFFLINE_INTERFACE: &str = "org.clonedrive.Offline1";

/// Well-known D-Bus object path for the FUSE3 virtual drive service (Stage 07).
pub const FUSE_OBJECT_PATH: &str = "/org/clonedrive/Fuse";

/// Well-known D-Bus interface name for the FUSE3 virtual drive service (Stage 07).
pub const FUSE_INTERFACE: &str = "org.clonedrive.Fuse1";

/// Builds the deterministic session D-Bus object path for a specific `AccountId`.
///
/// Uses the hyphen-free hex UUID encoding required by D-Bus object path element rules.
pub fn account_object_path(account_id: AccountId) -> String {
    format!("/org/clonedrive/Accounts/{}", account_id.as_uuid().simple())
}

/// Version and identity metadata reported by `clonedrived` over session D-Bus.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DaemonVersionInfo {
    /// IPC contract schema version.
    pub ipc_schema_version: u32,
    /// Running daemon semantic version.
    pub version: String,
    /// Daemon process ID (unprivileged session UID).
    pub pid: u32,
    /// Transport protocol descriptor (`"session-dbus"`).
    pub protocol: String,
}

/// Live operational summary reported by `clonedrived` over session D-Bus.
///
/// Contains non-sensitive status metadata only — zero credentials or file contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DaemonStatus {
    /// IPC contract schema version.
    pub ipc_schema_version: u32,
    /// Coarse lifecycle state (`"active"` or `"paused"`).
    pub state: String,
    /// Whether background sync/transfer orchestration is paused.
    pub paused: bool,
    /// Daemon process uptime in whole seconds.
    pub uptime_secs: u64,
    /// Number of linked accounts registered in metadata.
    pub linked_accounts: u64,
    /// Daemon process ID.
    pub pid: u32,
    /// Running daemon semantic version.
    pub daemon_version: String,
    /// Resolved `config.toml` path currently loaded by the daemon.
    pub config_path: String,
}

/// Non-secret account metadata and isolation paths reported over session D-Bus (`AUTH-06`).
///
/// Explicitly contains ZERO OAuth tokens, refresh tokens, or client secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AccountSummary {
    /// Stable internal UUID (`AccountId`).
    pub account_id: String,
    /// Primary display email address.
    pub email: String,
    /// Human-readable account display name.
    pub display_name: String,
    /// Credential ownership mode (`"byoc"` or `"personal_testing"`).
    pub auth_mode: String,
    /// Auth lifecycle state (`"authenticated"`, `"reauth_required"`, `"signed_out"`).
    pub auth_state: String,
    /// Whether Google's Testing-mode 7-day refresh expiry caveat applies.
    pub testing_mode_hint: bool,
    /// Optional non-secret auth status detail (empty when healthy).
    pub last_auth_error: String,
    /// Isolated per-account SQLite WAL state directory (`0700`).
    pub state_dir: String,
    /// Isolated per-account content cache directory (`0700`).
    pub cache_dir: String,
    /// Isolated per-account FUSE virtual drive mount target (Stage 07).
    pub mount_dir: String,
}

/// Cloud Drive file/folder/shortcut/Workspace DTO exposed over session D-Bus (`FM-01`..`FM-13`).
///
/// Strictly non-secret metadata only; carries both verbatim remote `name` and POSIX-safe
/// `sanitized_name` (`T-T01`).
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DriveNodeDto {
    pub file_id: String,
    pub drive_id: String,
    pub parent_id: String,
    pub name: String,
    pub sanitized_name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub modified_time: String,
    pub md5_checksum: String,
    pub sha256_checksum: String,
    pub head_revision_id: String,
    pub trashed: bool,
    pub starred: bool,
    pub shared_with_me: bool,
    pub is_folder: bool,
    pub is_workspace_doc: bool,
    pub is_shortcut: bool,
    pub shortcut_target_id: String,
    pub web_view_link: String,
    pub thumbnail_link: String,
    pub can_edit: bool,
    pub can_share: bool,
    pub can_trash: bool,
    pub can_delete: bool,
    pub can_rename: bool,
    pub can_move: bool,
}

/// Shared Drive DTO (`FM-10`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SharedDriveDto {
    pub drive_id: String,
    pub name: String,
}

/// Account storage quota DTO (`AUTH-07`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct StorageQuotaDto {
    pub has_limit: bool,
    pub limit_bytes: u64,
    pub usage_bytes: u64,
    pub usage_in_drive_bytes: u64,
    pub usage_in_trash_bytes: u64,
}

/// File sharing permission DTO (`FM-11`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PermissionDto {
    pub permission_id: String,
    pub role: String,
    pub perm_type: String,
    pub email_address: String,
    pub display_name: String,
    pub domain: String,
    pub allow_file_discovery: bool,
}

/// File revision history DTO (`FM-12`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RevisionDto {
    pub revision_id: String,
    pub modified_time: String,
    pub size_bytes: u64,
    pub md5_checksum: String,
    pub keep_forever: bool,
    pub last_modifying_user: String,
}

/// Workspace document export outcome DTO (`FM-13`).
///
/// When `exported == false`, `fallback_web_url` carries the validated Google `webViewLink` so
/// GUI/CLI clients can offer opening the document in the default browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExportOutcomeDto {
    pub exported: bool,
    pub method: String,
    pub output_path: String,
    pub bytes_written: u64,
    pub fallback_web_url: String,
    pub message: String,
}

/// Single-file download result DTO (`FM-05`, `T-I05`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DownloadOutcomeDto {
    pub downloaded: bool,
    pub requires_abuse_consent: bool,
    pub output_path: String,
    pub bytes_written: u64,
    pub sha256_hex: String,
    pub message: String,
}

/// Individual per-item outcome returned by bounded batch cloud operations (`FM-07`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BatchItemOutcomeDto {
    pub item_id: String,
    pub ok: bool,
    pub result_id: String,
    pub message: String,
}

/// Generated client proxy for `org.clonedrive.Daemon1`.
#[zbus::proxy(
    interface = "org.clonedrive.Daemon1",
    default_service = "org.clonedrive.Daemon1",
    default_path = "/org/clonedrive/Daemon"
)]
pub trait Daemon {
    /// Lightweight liveness probe returning `"pong"`.
    fn ping(&self) -> zbus::Result<String>;

    /// Returns daemon version and IPC schema metadata.
    fn get_version(&self) -> zbus::Result<DaemonVersionInfo>;

    /// Returns live daemon status metadata.
    fn get_status(&self) -> zbus::Result<DaemonStatus>;

    /// Toggles global daemon pause state and returns the resulting `paused` value.
    fn set_paused(&self, paused: bool) -> zbus::Result<bool>;

    /// Reloads `config.toml` from disk and returns `true` on success.
    fn reload_config(&self) -> zbus::Result<bool>;

    /// Lists all registered accounts (strictly non-secret metadata).
    fn list_accounts(&self) -> zbus::Result<Vec<AccountSummary>>;

    /// Queries the live status of a single account by `AccountId` UUID string.
    fn get_account_status(&self, account_id: &str) -> zbus::Result<AccountSummary>;

    /// Initiates a browser OAuth 2.0 + PKCE loopback login flow in `clonedrived` and returns
    /// the resulting non-secret [`AccountSummary`].
    ///
    /// `client_secret` is write-only inbound (may be empty if unused), immediately wrapped in
    /// `SecretString` and persisted strictly in `oo7` Secret Service; never returned or logged.
    fn start_login(
        &self,
        auth_mode: &str,
        client_id: &str,
        client_secret: &str,
    ) -> zbus::Result<AccountSummary>;

    /// Signs out and removes an account, optionally revoking its token at Google and optionally
    /// purging its isolated local `0700` state & cache directories.
    fn remove_account(
        &self,
        account_id: &str,
        revoke_remote: bool,
        delete_local_state: bool,
    ) -> zbus::Result<bool>;

    /// Emitted whenever daemon operational state changes (drives reactive GUI repaints).
    #[zbus(signal)]
    fn status_changed(&self, status: DaemonStatus) -> zbus::Result<()>;

    /// Emitted whenever the linked accounts list or any account auth state changes.
    #[zbus(signal)]
    fn accounts_changed(&self, accounts: Vec<AccountSummary>) -> zbus::Result<()>;
}

/// Generated client proxy for `org.clonedrive.Files1` (Stage 03 Cloud File Manager).
#[zbus::proxy(
    interface = "org.clonedrive.Files1",
    default_service = "org.clonedrive.Daemon1",
    default_path = "/org/clonedrive/Files"
)]
pub trait Files {
    /// Returns account storage quota (`AUTH-07`), optionally refreshing from Drive `about.get`.
    fn get_quota(&self, account_id: &str, refresh: bool) -> zbus::Result<StorageQuotaDto>;

    /// Lists accessible Shared Drives (`FM-10`).
    fn list_shared_drives(
        &self,
        account_id: &str,
        refresh: bool,
    ) -> zbus::Result<Vec<SharedDriveDto>>;

    /// Lists non-trashed children inside a My Drive or Shared Drive folder (`FM-01`, `FM-10`).
    fn list_folder(
        &self,
        account_id: &str,
        drive_id: &str,
        folder_id: &str,
        refresh: bool,
    ) -> zbus::Result<Vec<DriveNodeDto>>;

    /// Lists a virtual Drive view: `"shared"`, `"recents"`, `"starred"`, or `"trash"`.
    fn list_view(
        &self,
        account_id: &str,
        view_kind: &str,
        refresh: bool,
    ) -> zbus::Result<Vec<DriveNodeDto>>;

    /// Searches files locally in SQLite and optionally remotely via Drive API (`FM-02`).
    fn search_files(
        &self,
        account_id: &str,
        query: &str,
        local_only: bool,
    ) -> zbus::Result<Vec<DriveNodeDto>>;

    /// Fetches metadata for a single file (`FM-12`).
    fn get_file_info(
        &self,
        account_id: &str,
        file_id: &str,
        refresh: bool,
    ) -> zbus::Result<DriveNodeDto>;

    /// Creates a new folder under `parent_id` (`FM-04`).
    fn create_folder(
        &self,
        account_id: &str,
        parent_id: &str,
        name: &str,
    ) -> zbus::Result<DriveNodeDto>;

    /// Renames a file or folder (`FM-04`).
    fn rename_file(
        &self,
        account_id: &str,
        file_id: &str,
        new_name: &str,
    ) -> zbus::Result<DriveNodeDto>;

    /// Moves a file or folder to `target_parent_id` (`FM-04`).
    fn move_file(
        &self,
        account_id: &str,
        file_id: &str,
        target_parent_id: &str,
    ) -> zbus::Result<DriveNodeDto>;

    /// Copies a file to `target_parent_id` with optional `new_name` (`FM-04`).
    fn copy_file(
        &self,
        account_id: &str,
        file_id: &str,
        target_parent_id: &str,
        new_name: &str,
    ) -> zbus::Result<DriveNodeDto>;

    /// Stars or unstars a file (`FM-08`).
    fn set_starred(
        &self,
        account_id: &str,
        file_id: &str,
        starred: bool,
    ) -> zbus::Result<DriveNodeDto>;

    /// Moves a file to Trash (`trashed=true`, `FM-06`).
    fn trash_file(&self, account_id: &str, file_id: &str) -> zbus::Result<DriveNodeDto>;

    /// Restores a trashed file (`trashed=false`, `FM-06`).
    fn restore_file(&self, account_id: &str, file_id: &str) -> zbus::Result<DriveNodeDto>;

    /// Permanently deletes a file ONLY when `confirmed_trash_delete == true` (`FM-06`).
    fn delete_permanent(
        &self,
        account_id: &str,
        file_id: &str,
        confirmed_trash_delete: bool,
    ) -> zbus::Result<bool>;

    /// Lists sharing permissions on a file (`FM-11`).
    fn list_permissions(&self, account_id: &str, file_id: &str)
    -> zbus::Result<Vec<PermissionDto>>;

    /// Creates a sharing permission respecting `capabilities.canShare` (`FM-11`).
    fn create_permission(
        &self,
        account_id: &str,
        file_id: &str,
        role: &str,
        perm_type: &str,
        email_or_domain: &str,
        enforce_expansive_access: bool,
    ) -> zbus::Result<PermissionDto>;

    /// Updates an existing sharing permission's role (`FM-11`).
    fn update_permission(
        &self,
        account_id: &str,
        file_id: &str,
        permission_id: &str,
        role: &str,
    ) -> zbus::Result<PermissionDto>;

    /// Removes a sharing permission (`FM-11`).
    fn delete_permission(
        &self,
        account_id: &str,
        file_id: &str,
        permission_id: &str,
    ) -> zbus::Result<bool>;

    /// Lists revisions for a file (`FM-12`).
    fn list_revisions(&self, account_id: &str, file_id: &str) -> zbus::Result<Vec<RevisionDto>>;

    /// Validates and opens a Google Workspace / Drive file's `webViewLink` in the default browser.
    fn open_in_browser(&self, account_id: &str, file_id: &str) -> zbus::Result<String>;

    /// Streams a Google Workspace export to `dest_path` with `exportLinks` fallback (`FM-13`).
    fn export_workspace_file(
        &self,
        account_id: &str,
        file_id: &str,
        export_mime: &str,
        dest_path: &str,
    ) -> zbus::Result<ExportOutcomeDto>;

    /// Downloads a binary file atomically to `dest_path` (`FM-05`, `T-I05`).
    fn download_file(
        &self,
        account_id: &str,
        file_id: &str,
        dest_path: &str,
        acknowledge_abuse: bool,
    ) -> zbus::Result<DownloadOutcomeDto>;

    /// Uploads a local file into `parent_id` (`FM-05`).
    fn upload_file(
        &self,
        account_id: &str,
        parent_id: &str,
        local_path: &str,
    ) -> zbus::Result<DriveNodeDto>;

    /// Fetches or returns the local cached thumbnail file path from the account's bounded LRU
    /// thumbnail cache (`FM-15`). Returns an empty string if the file has no thumbnail.
    fn get_thumbnail_path(&self, account_id: &str, file_id: &str) -> zbus::Result<String>;

    /// Moves multiple files into `target_parent_id` with bounded concurrency and per-item results (`FM-07`).
    fn batch_move(
        &self,
        account_id: &str,
        file_ids: Vec<String>,
        target_parent_id: &str,
    ) -> zbus::Result<Vec<BatchItemOutcomeDto>>;

    /// Copies multiple files into `target_parent_id` with bounded concurrency and per-item results (`FM-07`).
    fn batch_copy(
        &self,
        account_id: &str,
        file_ids: Vec<String>,
        target_parent_id: &str,
    ) -> zbus::Result<Vec<BatchItemOutcomeDto>>;

    /// Moves multiple files to Trash with bounded concurrency and per-item results (`FM-07`).
    fn batch_trash(
        &self,
        account_id: &str,
        file_ids: Vec<String>,
    ) -> zbus::Result<Vec<BatchItemOutcomeDto>>;

    /// Restores multiple trashed files with bounded concurrency and per-item results (`FM-07`).
    fn batch_restore(
        &self,
        account_id: &str,
        file_ids: Vec<String>,
    ) -> zbus::Result<Vec<BatchItemOutcomeDto>>;

    /// Downloads multiple binary files into `dest_dir` with bounded concurrency and per-item results (`FM-05`, `FM-07`).
    fn batch_download(
        &self,
        account_id: &str,
        file_ids: Vec<String>,
        dest_dir: &str,
        acknowledge_abuse: bool,
    ) -> zbus::Result<Vec<BatchItemOutcomeDto>>;

    /// Uploads multiple local files into `target_parent_id` with bounded concurrency and per-item results (`FM-05`, `FM-07`).
    fn batch_upload(
        &self,
        account_id: &str,
        local_paths: Vec<String>,
        target_parent_id: &str,
    ) -> zbus::Result<Vec<BatchItemOutcomeDto>>;
}

/// Non-secret transfer job snapshot exposed over `org.clonedrive.Transfers1` (`XFER-05`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TransferJobDto {
    pub job_id: String,
    pub account_id: String,
    /// `"upload"`, `"download"`, or `"export"`.
    pub direction: String,
    pub file_id: String,
    pub name: String,
    pub local_path: String,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub speed_bytes_per_sec: u64,
    /// Numeric priority (`40` FUSE > `30` Interactive > `20` Mirror > `10` `OfflinePin`).
    pub priority: i32,
    /// `"queued"`, `"active"`, `"paused"`, `"completed"`, `"failed"`, or `"cancelled"`.
    pub state: String,
    pub attempt_count: u32,
    pub last_error: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Aggregate transfer queue telemetry emitted over `org.clonedrive.Transfers1` (`<= 10 Hz`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TransferQueueSummaryDto {
    pub active_count: u64,
    pub queued_count: u64,
    pub paused_count: u64,
    pub completed_count: u64,
    pub failed_count: u64,
    pub cancelled_count: u64,
    pub total_bytes_active: u64,
    pub transferred_bytes_active: u64,
    pub aggregate_speed_bytes_per_sec: u64,
    pub upload_limit_kib_s: u64,
    pub download_limit_kib_s: u64,
    pub network_online: bool,
}

/// Live upload and download bandwidth limits in KiB/s (`0` = unlimited, `XFER-06`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BandwidthLimitsDto {
    pub upload_limit_kib_s: u64,
    pub download_limit_kib_s: u64,
}

/// Generated client proxy for `org.clonedrive.Transfers1` (Stage 04 Transfer Engine).
#[zbus::proxy(
    interface = "org.clonedrive.Transfers1",
    default_service = "org.clonedrive.Daemon1",
    default_path = "/org/clonedrive/Transfers"
)]
pub trait Transfers {
    /// Lists persistent transfer jobs, optionally filtered by `account_id` (empty = all accounts)
    /// and `state_filter` (`""`/`"all"`, `"active"`, `"queued"`, `"paused"`, `"completed"`, `"failed"`, `"cancelled"`).
    fn list_transfers(
        &self,
        account_id: &str,
        state_filter: &str,
    ) -> zbus::Result<Vec<TransferJobDto>>;

    /// Returns aggregate transfer queue summary and live bandwidth limits.
    fn get_transfer_summary(&self) -> zbus::Result<TransferQueueSummaryDto>;

    /// Enqueues a persistent resumable upload job (`XFER-02`, `XFER-04`).
    fn enqueue_upload(
        &self,
        account_id: &str,
        parent_id: &str,
        local_path: &str,
        priority: i32,
    ) -> zbus::Result<TransferJobDto>;

    /// Enqueues a persistent resumable Range download job (`XFER-03`, `XFER-04`, `T-I05`).
    fn enqueue_download(
        &self,
        account_id: &str,
        file_id: &str,
        dest_path: &str,
        acknowledge_abuse: bool,
        priority: i32,
    ) -> zbus::Result<TransferJobDto>;

    /// Pauses a specific transfer job (when `job_id` is non-empty) or all open jobs for
    /// `account_id` (or all accounts when `account_id` is empty). Returns paused job count.
    fn pause_transfers(&self, account_id: &str, job_id: &str) -> zbus::Result<u64>;

    /// Resumes a specific paused job (when `job_id` is non-empty) or all paused jobs for
    /// `account_id` (or all accounts when `account_id` is empty). Returns resumed job count.
    fn resume_transfers(&self, account_id: &str, job_id: &str) -> zbus::Result<u64>;

    /// Cancels a queued, active, or paused transfer job safely (`XFER-05`).
    fn cancel_transfer(&self, account_id: &str, job_id: &str) -> zbus::Result<bool>;

    /// Returns current live bandwidth ceilings in KiB/s (`0` = unlimited, `XFER-06`).
    fn get_bandwidth_limits(&self) -> zbus::Result<BandwidthLimitsDto>;

    /// Updates live bandwidth ceilings in KiB/s (`0` = unlimited) and persists them to `config.toml`.
    fn set_bandwidth_limits(
        &self,
        upload_limit_kib_s: u64,
        download_limit_kib_s: u64,
    ) -> zbus::Result<BandwidthLimitsDto>;

    /// Batched transfer progress signal throttled to `<= 10 Hz` ONLY while transfers are active
    /// or transitioning state (strictly zero emissions when idle).
    /// Steady progress can contain just the active rows. Transitions send the
    /// full list. Use `ListTransfers` to recover from missed transitions.
    #[zbus(signal)]
    fn transfer_progress(
        &self,
        summary: TransferQueueSummaryDto,
        jobs: Vec<TransferJobDto>,
    ) -> zbus::Result<()>;
}

/// Non-secret sync root DTO exposed over `org.clonedrive.Sync1` (`SYNC-01`, `SYNC-02`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SyncRootDto {
    pub root_id: String,
    pub account_id: String,
    pub drive_id: String,
    pub remote_folder_id: String,
    pub local_path: String,
    /// `"mirror"` or `"selective"`.
    pub mode: String,
    pub paused: bool,
    pub exclude_rules: Vec<String>,
    pub selected_subtrees: Vec<String>,
    pub tracked_count: u64,
}

/// Non-secret conflict DTO exposed for guided resolution in GUI & CLI (`SYNC-08`, `T-T03`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SyncConflictDto {
    pub conflict_id: String,
    pub account_id: String,
    pub root_id: String,
    pub file_id: String,
    pub local_path: String,
    pub conflict_copy_path: String,
    pub reason: String,
    pub local_sha256: String,
    pub conflict_copy_sha256: String,
    pub local_mtime: i64,
    pub conflict_copy_mtime: i64,
    pub detected_at: i64,
    pub resolved_at: i64,
    pub resolution: String,
}

/// Pending mass-deletion circuit-breaker gate awaiting explicit confirmation (`SYNC-09`, `T-D01`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct MassDeletionGateDto {
    pub gate_id: String,
    pub account_id: String,
    pub root_id: String,
    /// `"local_to_remote"` or `"remote_to_local"`.
    pub direction: String,
    pub delete_count: u64,
    pub total_tracked: u64,
    pub affected_paths: Vec<String>,
    pub created_at: i64,
}

/// Outcome summary of a single sync root reconciliation pass (`SYNC-07`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SyncRunSummaryDto {
    pub root_id: String,
    pub uploaded: u64,
    pub downloaded: u64,
    pub moved_or_renamed: u64,
    pub trashed_remote: u64,
    pub deleted_local: u64,
    pub deselected_local_only: u64,
    pub conflicts_recorded: u64,
    pub blocked_gate_ids: Vec<String>,
    pub skipped_paused: bool,
}

/// Aggregate sync subsystem status snapshot exposed over `org.clonedrive.Sync1`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SyncStatusDto {
    pub roots_total: u64,
    pub roots_paused: u64,
    pub unresolved_conflicts: u64,
    pub pending_mass_deletions: u64,
    pub roots: Vec<SyncRootDto>,
    pub conflicts: Vec<SyncConflictDto>,
    pub mass_delete_gates: Vec<MassDeletionGateDto>,
}

/// Generated client proxy for `org.clonedrive.Sync1` (Stage 05 Bidirectional Sync).
#[zbus::proxy(
    interface = "org.clonedrive.Sync1",
    default_service = "org.clonedrive.Daemon1",
    default_path = "/org/clonedrive/Sync"
)]
pub trait Sync {
    /// Returns aggregate sync status, configured roots, unresolved conflicts, and pending mass-delete gates.
    fn get_sync_status(&self, account_id: &str) -> zbus::Result<SyncStatusDto>;

    /// Registers a mirrored or selective local sync root (`SYNC-01`, `SYNC-02`).
    #[allow(clippy::too_many_arguments)]
    fn add_sync_root(
        &self,
        account_id: &str,
        drive_id: &str,
        remote_folder_id: &str,
        local_path: &str,
        mode: &str,
        exclude_rules: Vec<String>,
        selected_subtrees: Vec<String>,
    ) -> zbus::Result<SyncRootDto>;

    /// Unregisters a sync root (never deletes local or remote files on its own).
    fn remove_sync_root(&self, account_id: &str, root_id: &str) -> zbus::Result<bool>;

    /// Updates mode, exclude rules (`.clonedriveignore`), and selective sync subtrees for `root_id`.
    fn update_sync_root_config(
        &self,
        account_id: &str,
        root_id: &str,
        mode: &str,
        exclude_rules: Vec<String>,
        selected_subtrees: Vec<String>,
    ) -> zbus::Result<SyncRootDto>;

    /// Pauses or resumes one sync root (or all roots when `root_id` is empty). Returns affected count.
    fn set_sync_paused(&self, account_id: &str, root_id: &str, paused: bool) -> zbus::Result<u64>;

    /// Triggers an immediate manual 3-way reconciliation pass for one root (or all active roots).
    fn trigger_sync_now(
        &self,
        account_id: &str,
        root_id: &str,
    ) -> zbus::Result<Vec<SyncRunSummaryDto>>;

    /// Lists recorded conflicts (`SYNC-08`).
    fn list_conflicts(
        &self,
        account_id: &str,
        unresolved_only: bool,
    ) -> zbus::Result<Vec<SyncConflictDto>>;

    /// Resolves a conflict using `"keep_both"`, `"keep_local"`, or `"keep_remote"`.
    fn resolve_conflict(
        &self,
        account_id: &str,
        conflict_id: &str,
        resolution: &str,
    ) -> zbus::Result<bool>;

    /// Lists pending mass-deletion circuit-breaker gates (`SYNC-09`, `T-D01`).
    fn list_mass_delete_gates(&self, account_id: &str) -> zbus::Result<Vec<MassDeletionGateDto>>;

    /// Confirms (`confirm_delete == true`) or cancels (`confirm_delete == false`) a pending
    /// mass-deletion circuit-breaker gate (`T-D01`, `SYNC-09`).
    fn confirm_mass_deletion(
        &self,
        account_id: &str,
        gate_id: &str,
        confirm_delete: bool,
    ) -> zbus::Result<SyncRunSummaryDto>;

    /// Emitted strictly on sync state changes (zero emissions when idle).
    #[zbus(signal)]
    fn sync_state_changed(&self, status: SyncStatusDto) -> zbus::Result<()>;
}

/// Non-secret pinned offline item DTO exposed over `org.clonedrive.Offline1` (`VFS-05`, `T6.3`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PinnedItemDto {
    pub account_id: String,
    pub file_id: String,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub blob_path: String,
    pub hydrated: bool,
    pub dirty: bool,
    pub verified_sha256: String,
    pub last_accessed_at: i64,
}

/// Outcome of a `SetOfflinePin` file or recursive folder operation (`VFS-05`, `T6.3`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct OfflinePinResultDto {
    pub file_id: String,
    pub pinned: bool,
    pub affected_files: u64,
    pub enqueued_jobs: u64,
    pub total_bytes: u64,
}

/// Bounded local cache disk usage & `statvfs` free-space snapshot (`VFS-05`, `VFS-06`, `PERF-09`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CacheUsageDto {
    pub total_bytes: u64,
    pub unpinned_bytes: u64,
    pub pinned_bytes: u64,
    pub dirty_bytes: u64,
    pub max_cache_bytes: u64,
    pub min_free_space_bytes: u64,
    pub available_disk_bytes: u64,
    pub entry_count: u64,
    pub pinned_count: u64,
    pub dirty_count: u64,
}

/// Generated client proxy for `org.clonedrive.Offline1` (Stage 06 Bounded Cache & Offline Pinning).
#[zbus::proxy(
    interface = "org.clonedrive.Offline1",
    default_service = "org.clonedrive.Daemon1",
    default_path = "/org/clonedrive/Offline"
)]
pub trait Offline {
    /// Pins (`pinned=true`) or unpins (`pinned=false`) a file or folder recursively (`VFS-05`).
    ///
    /// Pinning checks `min_free_space_bytes` before enqueuing background hydration at `OfflinePin`
    /// priority. Unpinning ONLY makes blobs eligible for LRU eviction (never deletes cloud files!).
    fn set_offline_pin(
        &self,
        account_id: &str,
        file_id: &str,
        pinned: bool,
    ) -> zbus::Result<OfflinePinResultDto>;

    /// Lists all items pinned for offline availability across one account (or all accounts when empty).
    fn list_pinned_items(&self, account_id: &str) -> zbus::Result<Vec<PinnedItemDto>>;

    /// Returns bounded cache disk usage and live `statvfs` free-space guard metrics (`VFS-06`, `PERF-09`).
    fn get_cache_usage(&self, account_id: &str) -> zbus::Result<CacheUsageDto>;

    /// Verifies and returns the local cached blob path for `file_id` strictly offline (zero network I/O).
    fn read_offline_verified_path(&self, account_id: &str, file_id: &str) -> zbus::Result<String>;

    /// Polls remote updates when online and re-enqueues any stale pinned blobs at `OfflinePin` priority.
    fn refresh_pinned_items(&self, account_id: &str) -> zbus::Result<u64>;

    /// Triggers an immediate two-phase LRU cache eviction pass (never touches pinned/dirty/open blobs).
    fn evict_cache_now(&self, account_id: &str) -> zbus::Result<u64>;

    /// Emitted strictly on offline pin or cache usage state changes (zero emissions when idle).
    #[zbus(signal)]
    fn offline_state_changed(
        &self,
        usage: CacheUsageDto,
        pinned_items: Vec<PinnedItemDto>,
    ) -> zbus::Result<()>;
}

/// Non-secret FUSE3 virtual drive mount status DTO (`VFS-01`, `T7.1`–`T7.4`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FuseMountStatusDto {
    pub account_id: String,
    pub mountpoint: String,
    pub mounted: bool,
    /// `"ro"` (Phase 07a Read-Only) or `"rw"` (Phase 07b Read-Write).
    pub mode: String,
    pub show_shared_with_me: bool,
    pub last_error: String,
}

/// Generated client proxy for `org.clonedrive.Fuse1` (Stage 07 Unprivileged FUSE3 Virtual Drive).
#[zbus::proxy(
    interface = "org.clonedrive.Fuse1",
    default_service = "org.clonedrive.Daemon1",
    default_path = "/org/clonedrive/Fuse"
)]
pub trait Fuse {
    /// Mounts the unprivileged FUSE3 virtual drive for `account_id` at `mountpoint` (empty = account default).
    fn mount_drive(
        &self,
        account_id: &str,
        mountpoint: &str,
        read_only: bool,
    ) -> zbus::Result<FuseMountStatusDto>;

    /// Cleanly unmounts the FUSE3 virtual drive for `account_id`.
    fn unmount_drive(&self, account_id: &str) -> zbus::Result<bool>;

    /// Lists FUSE3 mount status for all linked accounts.
    fn list_mounts(&self) -> zbus::Result<Vec<FuseMountStatusDto>>;

    /// Emitted strictly on mount/unmount state changes (zero emissions when idle).
    #[zbus(signal)]
    fn fuse_mounts_changed(&self, mounts: Vec<FuseMountStatusDto>) -> zbus::Result<()>;
}

/// Connects a [`DaemonProxy`] on `connection` targeting the well-known [`BUS_NAME`].
pub async fn connect_daemon_proxy(connection: &zbus::Connection) -> zbus::Result<DaemonProxy<'_>> {
    DaemonProxy::new(connection).await
}

/// Connects a [`DaemonProxy`] on `connection` targeting a custom session bus name (useful in tests).
pub async fn connect_daemon_proxy_at<'a>(
    connection: &'a zbus::Connection,
    bus_name: &'a str,
) -> zbus::Result<DaemonProxy<'a>> {
    DaemonProxy::builder(connection)
        .destination(zbus::names::BusName::try_from(bus_name)?)
        .path(zbus::ObjectPath::try_from(DAEMON_OBJECT_PATH)?)
        .build()
        .await
}

/// Connects a [`FilesProxy`] on `connection` targeting the well-known [`BUS_NAME`].
pub async fn connect_files_proxy(connection: &zbus::Connection) -> zbus::Result<FilesProxy<'_>> {
    FilesProxy::new(connection).await
}

/// Connects a [`FilesProxy`] on `connection` targeting a custom session bus name (useful in tests).
pub async fn connect_files_proxy_at<'a>(
    connection: &'a zbus::Connection,
    bus_name: &'a str,
) -> zbus::Result<FilesProxy<'a>> {
    FilesProxy::builder(connection)
        .destination(zbus::names::BusName::try_from(bus_name)?)
        .path(zbus::ObjectPath::try_from(FILES_OBJECT_PATH)?)
        .build()
        .await
}

/// Connects a [`TransfersProxy`] on `connection` targeting the well-known [`BUS_NAME`].
pub async fn connect_transfers_proxy(
    connection: &zbus::Connection,
) -> zbus::Result<TransfersProxy<'_>> {
    TransfersProxy::new(connection).await
}

/// Connects a [`TransfersProxy`] on `connection` targeting a custom session bus name (useful in tests).
pub async fn connect_transfers_proxy_at<'a>(
    connection: &'a zbus::Connection,
    bus_name: &'a str,
) -> zbus::Result<TransfersProxy<'a>> {
    TransfersProxy::builder(connection)
        .destination(zbus::names::BusName::try_from(bus_name)?)
        .path(zbus::ObjectPath::try_from(TRANSFERS_OBJECT_PATH)?)
        .build()
        .await
}

/// Connects a [`SyncProxy`] on `connection` targeting the well-known [`BUS_NAME`].
pub async fn connect_sync_proxy(connection: &zbus::Connection) -> zbus::Result<SyncProxy<'_>> {
    SyncProxy::new(connection).await
}

/// Connects a [`SyncProxy`] on `connection` targeting a custom session bus name (useful in tests).
pub async fn connect_sync_proxy_at<'a>(
    connection: &'a zbus::Connection,
    bus_name: &'a str,
) -> zbus::Result<SyncProxy<'a>> {
    SyncProxy::builder(connection)
        .destination(zbus::names::BusName::try_from(bus_name)?)
        .path(zbus::ObjectPath::try_from(SYNC_OBJECT_PATH)?)
        .build()
        .await
}

/// Connects an [`OfflineProxy`] on `connection` targeting the well-known [`BUS_NAME`].
pub async fn connect_offline_proxy(
    connection: &zbus::Connection,
) -> zbus::Result<OfflineProxy<'_>> {
    OfflineProxy::new(connection).await
}

/// Connects an [`OfflineProxy`] on `connection` targeting a custom session bus name (useful in tests).
pub async fn connect_offline_proxy_at<'a>(
    connection: &'a zbus::Connection,
    bus_name: &'a str,
) -> zbus::Result<OfflineProxy<'a>> {
    OfflineProxy::builder(connection)
        .destination(zbus::names::BusName::try_from(bus_name)?)
        .path(zbus::ObjectPath::try_from(OFFLINE_OBJECT_PATH)?)
        .build()
        .await
}

/// Connects a [`FuseProxy`] on `connection` targeting the well-known [`BUS_NAME`].
pub async fn connect_fuse_proxy(connection: &zbus::Connection) -> zbus::Result<FuseProxy<'_>> {
    FuseProxy::new(connection).await
}

/// Connects a [`FuseProxy`] on `connection` targeting a custom session bus name (useful in tests).
pub async fn connect_fuse_proxy_at<'a>(
    connection: &'a zbus::Connection,
    bus_name: &'a str,
) -> zbus::Result<FuseProxy<'a>> {
    FuseProxy::builder(connection)
        .destination(zbus::names::BusName::try_from(bus_name)?)
        .path(zbus::ObjectPath::try_from(FUSE_OBJECT_PATH)?)
        .build()
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_object_path_is_valid_dbus_path() {
        let id = AccountId::new();
        let path = account_object_path(id);
        assert!(path.starts_with("/org/clonedrive/Accounts/"));
        assert!(!path.contains('-'));
        assert!(zbus::ObjectPath::try_from(path.as_str()).is_ok());
    }
}
