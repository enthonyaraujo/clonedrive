use crate::orchestrator::{AccountRuntime, MultiAccountOrchestrator};
use clonedrive_core::{
    AccountId, DriveId, FileId, disambiguate_filename, sanitize_remote_filename,
};
use clonedrive_drive_api::{
    CopyFileRequest, CreatePermissionRequest, DEFAULT_MAX_EXPORT_BYTES,
    DEFAULT_MAX_THUMBNAIL_BYTES, DriveApiError, DriveFile, FileCapabilities, GOOGLE_FOLDER_MIME,
    GOOGLE_SHORTCUT_MIME, PermanentDeleteConfirmation, UpdatePermissionRequest,
    open_workspace_in_browser, validate_workspace_web_url,
};
use clonedrive_ipc::{
    BatchItemOutcomeDto, DownloadOutcomeDto, DriveNodeDto, ExportOutcomeDto, PermissionDto,
    RevisionDto, SharedDriveDto, StorageQuotaDto,
};
use clonedrive_storage::{QuotaRecord, RemoteNodeRecord, ThumbnailLruCache};
use clonedrive_transfer_engine::{
    ComputedChecksums, TransferEngine, TransferError, new_download_job,
};
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

/// Default maximum number of concurrent Drive API operations per batch request (`FM-07`).
const DEFAULT_BATCH_CONCURRENCY: usize = 4;

/// D-Bus implementation of `org.clonedrive.Files1` (Stage 03 Cloud File Manager).
///
/// Routes every request to the strictly isolated [`AccountRuntime`] for `account_id`, persisting
/// metadata snapshots in that account's own SQLite WAL database (`state.sqlite`). Never exposes
/// OAuth tokens or secrets over D-Bus (`T-S02`, `T-I03`).
#[derive(Debug)]
pub struct FilesService {
    orchestrator: Arc<MultiAccountOrchestrator>,
}

impl FilesService {
    /// Creates a new `Files1` D-Bus service backed by `orchestrator`.
    pub fn new(orchestrator: Arc<MultiAccountOrchestrator>) -> Self {
        Self { orchestrator }
    }

    async fn runtime(&self, account_id: &str) -> zbus::fdo::Result<Arc<AccountRuntime>> {
        let parsed: AccountId = account_id
            .parse()
            .map_err(|err| zbus::fdo::Error::InvalidArgs(format!("invalid AccountId: {err}")))?;
        self.orchestrator.runtime_for(parsed).await.ok_or_else(|| {
            zbus::fdo::Error::Failed(format!("account '{account_id}' is not active in daemon"))
        })
    }
}

#[zbus::interface(name = "org.clonedrive.Files1")]
impl FilesService {
    /// Returns storage quota (`AUTH-07`), refreshing from Drive `about.get` when requested or uncached.
    async fn get_quota(
        &self,
        account_id: &str,
        refresh: bool,
    ) -> zbus::fdo::Result<StorageQuotaDto> {
        let rt = self.runtime(account_id).await?;
        if !refresh {
            let cached = rt
                .state_db
                .lock()
                .ok()
                .and_then(|db| db.load_quota().ok().flatten());
            if let Some(q) = cached {
                return Ok(quota_record_to_dto(q));
            }
        }

        let about = rt
            .drive
            .about_get()
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        let record = about.storage_quota.to_storage_record();
        if let Ok(db) = rt.state_db.lock() {
            let _ = db.save_quota(record);
        }
        Ok(quota_record_to_dto(record))
    }

    /// Lists accessible Shared Drives (`FM-10`).
    async fn list_shared_drives(
        &self,
        account_id: &str,
        refresh: bool,
    ) -> zbus::fdo::Result<Vec<SharedDriveDto>> {
        let rt = self.runtime(account_id).await?;
        if !refresh
            && let Ok(db) = rt.state_db.lock()
            && let Ok(cached) = db.list_shared_drives()
            && !cached.is_empty()
        {
            return Ok(cached
                .into_iter()
                .map(|d| SharedDriveDto {
                    drive_id: d.drive_id.to_string(),
                    name: d.name,
                })
                .collect());
        }

        let drives = rt
            .drive
            .drives_list_all()
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        let records: Vec<_> = drives
            .iter()
            .filter_map(|d| d.to_storage_record().ok())
            .collect();
        if let Ok(mut db) = rt.state_db.lock() {
            let _ = db.replace_shared_drives(&records);
        }
        Ok(drives
            .into_iter()
            .map(|d| SharedDriveDto {
                drive_id: d.id,
                name: d.name,
            })
            .collect())
    }

    /// Lists non-trashed children inside a My Drive or Shared Drive folder (`FM-01`, `FM-10`).
    async fn list_folder(
        &self,
        account_id: &str,
        drive_id: &str,
        folder_id: &str,
        refresh: bool,
    ) -> zbus::fdo::Result<Vec<DriveNodeDto>> {
        let rt = self.runtime(account_id).await?;
        let effective_drive = if drive_id.trim().is_empty() {
            DriveId::MY_DRIVE
        } else {
            drive_id.trim()
        };
        let effective_folder = if folder_id.trim().is_empty() {
            if effective_drive == DriveId::MY_DRIVE {
                "root"
            } else {
                effective_drive
            }
        } else {
            folder_id.trim()
        };

        if !refresh
            && let Ok(d_id) = DriveId::new(effective_drive)
            && let Ok(p_id) = FileId::new(effective_folder)
            && let Ok(db) = rt.state_db.lock()
            && let Ok(cached) = db.list_children(&d_id, Some(&p_id), false)
            && !cached.is_empty()
        {
            return Ok(cached.iter().map(record_to_dto).collect());
        }

        let shared_drive_opt = (effective_drive != DriveId::MY_DRIVE).then_some(effective_drive);
        let files = rt
            .drive
            .list_folder(effective_folder, shared_drive_opt)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        persist_drive_files(&rt, &files);
        Ok(files.iter().map(drive_file_to_dto).collect())
    }

    /// Lists a virtual Drive view: `"shared"`, `"recents"`, `"starred"`, or `"trash"`.
    async fn list_view(
        &self,
        account_id: &str,
        view_kind: &str,
        refresh: bool,
    ) -> zbus::fdo::Result<Vec<DriveNodeDto>> {
        let rt = self.runtime(account_id).await?;
        let normalized = view_kind.trim().to_ascii_lowercase();

        if !refresh && let Ok(db) = rt.state_db.lock() {
            let cached = match normalized.as_str() {
                "shared" | "shared_with_me" => db.list_shared_with_me_nodes().ok(),
                "recents" => db.list_recent_nodes(200).ok(),
                "starred" => db.list_starred_nodes().ok(),
                "trash" => db.list_trashed_nodes().ok(),
                _ => None,
            };
            if let Some(rows) = cached
                && !rows.is_empty()
            {
                return Ok(rows.iter().map(record_to_dto).collect());
            }
        }

        let files = match normalized.as_str() {
            "shared" | "shared_with_me" => rt.drive.list_shared_with_me().await,
            "recents" => rt.drive.list_recents(200).await,
            "starred" => rt.drive.list_starred().await,
            "trash" => rt.drive.list_trash().await,
            other => {
                return Err(zbus::fdo::Error::InvalidArgs(format!(
                    "unsupported view_kind '{other}' (expected shared|recents|starred|trash)"
                )));
            }
        }
        .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;

        persist_drive_files(&rt, &files);
        Ok(files.iter().map(drive_file_to_dto).collect())
    }

    /// Hybrid local SQLite + remote Drive API search (`FM-02`).
    async fn search_files(
        &self,
        account_id: &str,
        query: &str,
        local_only: bool,
    ) -> zbus::fdo::Result<Vec<DriveNodeDto>> {
        let rt = self.runtime(account_id).await?;
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        if local_only {
            let rows = rt
                .state_db
                .lock()
                .map_err(|_| zbus::fdo::Error::Failed("state DB lock poisoned".to_owned()))?
                .search_remote_nodes(trimmed, 200)
                .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
            return Ok(rows.iter().map(record_to_dto).collect());
        }

        let remote = rt
            .drive
            .search_files(trimmed, Some(200))
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        persist_drive_files(&rt, &remote);
        Ok(remote.iter().map(drive_file_to_dto).collect())
    }

    /// Fetches metadata for a single file (`FM-12`).
    async fn get_file_info(
        &self,
        account_id: &str,
        file_id: &str,
        refresh: bool,
    ) -> zbus::fdo::Result<DriveNodeDto> {
        let rt = self.runtime(account_id).await?;
        let parsed_id =
            FileId::new(file_id).map_err(|err| zbus::fdo::Error::InvalidArgs(err.to_string()))?;

        if !refresh
            && let Ok(db) = rt.state_db.lock()
            && let Ok(Some(rec)) = db.get_remote_node(&parsed_id)
        {
            return Ok(record_to_dto(&rec));
        }

        let file = rt
            .drive
            .files_get(parsed_id.as_str())
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        persist_drive_files(&rt, std::slice::from_ref(&file));
        Ok(drive_file_to_dto(&file))
    }

    /// Creates a new folder under `parent_id` (`FM-04`).
    async fn create_folder(
        &self,
        account_id: &str,
        parent_id: &str,
        name: &str,
    ) -> zbus::fdo::Result<DriveNodeDto> {
        let rt = self.runtime(account_id).await?;
        let parent = (!parent_id.trim().is_empty()).then(|| parent_id.trim().to_owned());
        let created = rt
            .drive
            .create_folder(name.trim(), parent)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        persist_drive_files(&rt, std::slice::from_ref(&created));
        Ok(drive_file_to_dto(&created))
    }

    /// Renames a file or folder (`FM-04`).
    async fn rename_file(
        &self,
        account_id: &str,
        file_id: &str,
        new_name: &str,
    ) -> zbus::fdo::Result<DriveNodeDto> {
        let rt = self.runtime(account_id).await?;
        let updated = rt
            .drive
            .rename_file(file_id, new_name.trim())
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        persist_drive_files(&rt, std::slice::from_ref(&updated));
        Ok(drive_file_to_dto(&updated))
    }

    /// Moves a file or folder to `target_parent_id` (`FM-04`).
    async fn move_file(
        &self,
        account_id: &str,
        file_id: &str,
        target_parent_id: &str,
    ) -> zbus::fdo::Result<DriveNodeDto> {
        let rt = self.runtime(account_id).await?;
        let current = rt
            .drive
            .files_get(file_id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        let moved = rt
            .drive
            .move_file(file_id, current.parents, target_parent_id.trim())
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        persist_drive_files(&rt, std::slice::from_ref(&moved));
        Ok(drive_file_to_dto(&moved))
    }

    /// Copies a file into `target_parent_id` with optional `new_name` (`FM-04`).
    async fn copy_file(
        &self,
        account_id: &str,
        file_id: &str,
        target_parent_id: &str,
        new_name: &str,
    ) -> zbus::fdo::Result<DriveNodeDto> {
        let rt = self.runtime(account_id).await?;
        let req = CopyFileRequest {
            name: (!new_name.trim().is_empty()).then(|| new_name.trim().to_owned()),
            parents: if target_parent_id.trim().is_empty() {
                Vec::new()
            } else {
                vec![target_parent_id.trim().to_owned()]
            },
        };
        let copied = rt
            .drive
            .files_copy(file_id, &req)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        persist_drive_files(&rt, std::slice::from_ref(&copied));
        Ok(drive_file_to_dto(&copied))
    }

    /// Stars or unstars a file (`FM-08`).
    async fn set_starred(
        &self,
        account_id: &str,
        file_id: &str,
        starred: bool,
    ) -> zbus::fdo::Result<DriveNodeDto> {
        let rt = self.runtime(account_id).await?;
        let updated = rt
            .drive
            .set_starred(file_id, starred)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        persist_drive_files(&rt, std::slice::from_ref(&updated));
        Ok(drive_file_to_dto(&updated))
    }

    /// Moves a file or folder to Trash (`trashed=true`, `FM-06`).
    async fn trash_file(&self, account_id: &str, file_id: &str) -> zbus::fdo::Result<DriveNodeDto> {
        let rt = self.runtime(account_id).await?;
        let trashed = rt
            .drive
            .trash_file(file_id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        persist_drive_files(&rt, std::slice::from_ref(&trashed));
        Ok(drive_file_to_dto(&trashed))
    }

    /// Restores a trashed file or folder (`trashed=false`, `FM-06`).
    async fn restore_file(
        &self,
        account_id: &str,
        file_id: &str,
    ) -> zbus::fdo::Result<DriveNodeDto> {
        let rt = self.runtime(account_id).await?;
        let restored = rt
            .drive
            .restore_file(file_id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        persist_drive_files(&rt, std::slice::from_ref(&restored));
        Ok(drive_file_to_dto(&restored))
    }

    /// Permanently deletes a file ONLY when explicitly confirmed (`confirmed_trash_delete == true`).
    async fn delete_permanent(
        &self,
        account_id: &str,
        file_id: &str,
        confirmed_trash_delete: bool,
    ) -> zbus::fdo::Result<bool> {
        if !confirmed_trash_delete {
            return Err(zbus::fdo::Error::InvalidArgs(
                "permanent deletion requires confirmed_trash_delete = true".to_owned(),
            ));
        }
        let rt = self.runtime(account_id).await?;
        rt.drive
            .files_delete_permanent(
                file_id,
                PermanentDeleteConfirmation::confirmed_trash_delete(),
            )
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        if let Ok(parsed) = FileId::new(file_id)
            && let Ok(db) = rt.state_db.lock()
        {
            let _ = db.delete_remote_node(&parsed);
        }
        Ok(true)
    }

    /// Lists sharing permissions (`FM-11`).
    async fn list_permissions(
        &self,
        account_id: &str,
        file_id: &str,
    ) -> zbus::fdo::Result<Vec<PermissionDto>> {
        let rt = self.runtime(account_id).await?;
        let perms = rt
            .drive
            .permissions_list(file_id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        Ok(perms
            .into_iter()
            .map(|p| PermissionDto {
                permission_id: p.id,
                role: p.role,
                perm_type: p.perm_type,
                email_address: p.email_address.unwrap_or_default(),
                display_name: p.display_name.unwrap_or_default(),
                domain: p.domain.unwrap_or_default(),
                allow_file_discovery: p.allow_file_discovery.unwrap_or(false),
            })
            .collect())
    }

    /// Creates a sharing permission respecting `capabilities.canShare` (`FM-11`).
    async fn create_permission(
        &self,
        account_id: &str,
        file_id: &str,
        role: &str,
        perm_type: &str,
        email_or_domain: &str,
        enforce_expansive_access: bool,
    ) -> zbus::fdo::Result<PermissionDto> {
        let rt = self.runtime(account_id).await?;
        let meta = rt
            .drive
            .files_get(file_id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;

        let (email_address, domain) = match perm_type.trim() {
            "domain" => (None, Some(email_or_domain.trim().to_owned())),
            "anyone" => (None, None),
            _ => (Some(email_or_domain.trim().to_owned()), None),
        };
        let req = CreatePermissionRequest {
            role: role.trim().to_owned(),
            perm_type: perm_type.trim().to_owned(),
            email_address,
            domain,
            allow_file_discovery: Some(false),
            send_notification_email: Some(false),
            enforce_expansive_access,
        };
        let created = rt
            .drive
            .permissions_create(file_id, &req, Some(meta.capabilities.can_share))
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;

        Ok(PermissionDto {
            permission_id: created.id,
            role: created.role,
            perm_type: created.perm_type,
            email_address: created.email_address.unwrap_or_default(),
            display_name: created.display_name.unwrap_or_default(),
            domain: created.domain.unwrap_or_default(),
            allow_file_discovery: created.allow_file_discovery.unwrap_or(false),
        })
    }

    /// Updates a sharing permission's role (`FM-11`).
    async fn update_permission(
        &self,
        account_id: &str,
        file_id: &str,
        permission_id: &str,
        role: &str,
    ) -> zbus::fdo::Result<PermissionDto> {
        let rt = self.runtime(account_id).await?;
        let updated = rt
            .drive
            .permissions_update(
                file_id,
                permission_id,
                &UpdatePermissionRequest {
                    role: role.trim().to_owned(),
                },
            )
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        Ok(PermissionDto {
            permission_id: updated.id,
            role: updated.role,
            perm_type: updated.perm_type,
            email_address: updated.email_address.unwrap_or_default(),
            display_name: updated.display_name.unwrap_or_default(),
            domain: updated.domain.unwrap_or_default(),
            allow_file_discovery: updated.allow_file_discovery.unwrap_or(false),
        })
    }

    /// Deletes a sharing permission (`FM-11`).
    async fn delete_permission(
        &self,
        account_id: &str,
        file_id: &str,
        permission_id: &str,
    ) -> zbus::fdo::Result<bool> {
        let rt = self.runtime(account_id).await?;
        rt.drive
            .permissions_delete(file_id, permission_id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        Ok(true)
    }

    /// Lists file revisions (`FM-12`).
    async fn list_revisions(
        &self,
        account_id: &str,
        file_id: &str,
    ) -> zbus::fdo::Result<Vec<RevisionDto>> {
        let rt = self.runtime(account_id).await?;
        let revs = rt
            .drive
            .revisions_list(file_id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        Ok(revs
            .into_iter()
            .map(|r| RevisionDto {
                revision_id: r.id,
                modified_time: r.modified_time.unwrap_or_default(),
                size_bytes: r.size.unwrap_or(0),
                md5_checksum: r.md5_checksum.unwrap_or_default(),
                keep_forever: r.keep_forever,
                last_modifying_user: r
                    .last_modifying_user
                    .map(|u| {
                        if u.email_address.is_empty() {
                            u.display_name
                        } else {
                            u.email_address
                        }
                    })
                    .unwrap_or_default(),
            })
            .collect())
    }

    /// Opens a file's validated Google `webViewLink` in the default browser (`FM-13`, `T-E03`).
    async fn open_in_browser(&self, account_id: &str, file_id: &str) -> zbus::fdo::Result<String> {
        let rt = self.runtime(account_id).await?;
        let file = rt
            .drive
            .files_get(file_id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        let link = file.web_view_link.ok_or_else(|| {
            zbus::fdo::Error::Failed(format!("file '{file_id}' has no webViewLink"))
        })?;
        let validated = validate_workspace_web_url(&link)
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        open_workspace_in_browser(validated.as_str())
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        Ok(validated.to_string())
    }

    /// Exports a Google Workspace document via `files.export` + best-effort `exportLinks` fallback
    /// (`FM-13`, `T-D06`).
    async fn export_workspace_file(
        &self,
        account_id: &str,
        file_id: &str,
        export_mime: &str,
        dest_path: &str,
    ) -> zbus::fdo::Result<ExportOutcomeDto> {
        let rt = self.runtime(account_id).await?;
        let file = rt
            .drive
            .files_get(file_id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        let dest = Path::new(dest_path);

        match rt
            .drive
            .export_workspace_to_path(&file, export_mime, dest, DEFAULT_MAX_EXPORT_BYTES)
            .await
        {
            Ok(outcome) => Ok(ExportOutcomeDto {
                exported: true,
                method: outcome.method.as_str().to_owned(),
                output_path: outcome.output_path.display().to_string(),
                bytes_written: outcome.bytes_written,
                fallback_web_url: file.web_view_link.unwrap_or_default(),
                message: format!(
                    "Exported {} bytes via {}",
                    outcome.bytes_written,
                    outcome.method.as_str()
                ),
            }),
            Err(DriveApiError::ExportRequiresBrowserFallback {
                web_view_link,
                reason,
            }) => Ok(ExportOutcomeDto {
                exported: false,
                method: "browser_fallback".to_owned(),
                output_path: String::new(),
                bytes_written: 0,
                fallback_web_url: web_view_link.unwrap_or_default(),
                message: reason,
            }),
            Err(err) => Err(zbus::fdo::Error::Failed(err.to_string())),
        }
    }

    /// Downloads a binary file atomically to `dest_path`, surfacing explicit abuse consent (`T-I05`).
    async fn download_file(
        &self,
        account_id: &str,
        file_id: &str,
        dest_path: &str,
        acknowledge_abuse: bool,
    ) -> zbus::fdo::Result<DownloadOutcomeDto> {
        let rt = self.runtime(account_id).await?;
        let meta = rt
            .drive
            .files_get(file_id)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        match download_binary(
            &self.orchestrator.transfer_engine(),
            &rt,
            meta,
            dest_path,
            acknowledge_abuse,
        )
        .await
        {
            Ok(dl) => Ok(DownloadOutcomeDto {
                downloaded: true,
                requires_abuse_consent: false,
                output_path: dest_path.to_owned(),
                bytes_written: dl.bytes_hashed,
                sha256_hex: dl.sha256_hex,
                message: format!("Downloaded {} bytes", dl.bytes_hashed),
            }),
            Err(TransferError::AbuseConsentRequired { file_id }) => Ok(DownloadOutcomeDto {
                downloaded: false,
                requires_abuse_consent: true,
                output_path: String::new(),
                bytes_written: 0,
                sha256_hex: String::new(),
                message: format!(
                    "File '{file_id}' is flagged by Google as malware/abusive. Explicit per-file user consent is required to download."
                ),
            }),
            Err(err) => Err(zbus::fdo::Error::Failed(err.to_string())),
        }
    }

    /// Uploads a local file into `parent_id` via multipart upload (`FM-05`; foundation for Stage 04).
    async fn upload_file(
        &self,
        account_id: &str,
        parent_id: &str,
        local_path: &str,
    ) -> zbus::fdo::Result<DriveNodeDto> {
        let rt = self.runtime(account_id).await?;
        let path = Path::new(local_path);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("invalid local file path".to_owned()))?;
        let bytes = tokio::fs::read(path).await.map_err(|err| {
            zbus::fdo::Error::Failed(format!("failed to read '{local_path}': {err}"))
        })?;
        let mime = guess_mime_from_extension(path);
        let parent_opt = (!parent_id.trim().is_empty()).then_some(parent_id.trim());

        let uploaded = rt
            .drive
            .files_upload_multipart(file_name, parent_opt, mime, &bytes)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        persist_drive_files(&rt, std::slice::from_ref(&uploaded));
        Ok(drive_file_to_dto(&uploaded))
    }

    /// Returns a local cached thumbnail path from the account's bounded LRU cache (`FM-15`).
    async fn get_thumbnail_path(
        &self,
        account_id: &str,
        file_id: &str,
    ) -> zbus::fdo::Result<String> {
        let rt = self.runtime(account_id).await?;
        let parsed =
            FileId::new(file_id).map_err(|err| zbus::fdo::Error::InvalidArgs(err.to_string()))?;
        let cache = ThumbnailLruCache::with_defaults(rt.paths.cache_dir());

        if let Ok(db) = rt.state_db.lock()
            && let Ok(Some(hit)) = cache.get(&db, &parsed)
        {
            return Ok(hit.blob_path.display().to_string());
        }

        let thumb_link = {
            let from_db = rt
                .state_db
                .lock()
                .ok()
                .and_then(|db| db.get_remote_node(&parsed).ok().flatten())
                .and_then(|rec| rec.thumbnail_link);
            match from_db {
                Some(link) => Some(link),
                None => rt
                    .drive
                    .files_get(parsed.as_str())
                    .await
                    .ok()
                    .and_then(|f| f.thumbnail_link),
            }
        };

        let Some(link) = thumb_link else {
            return Ok(String::new());
        };
        if link.trim().is_empty() {
            return Ok(String::new());
        }

        let (mime, bytes) = rt
            .drive
            .fetch_thumbnail_bytes(&link, DEFAULT_MAX_THUMBNAIL_BYTES)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;

        let db = rt
            .state_db
            .lock()
            .map_err(|_| zbus::fdo::Error::Failed("state DB lock poisoned".to_owned()))?;
        let entry = cache
            .put(&db, &parsed, &mime, &bytes)
            .map_err(|err| zbus::fdo::Error::Failed(err.to_string()))?;
        Ok(entry.blob_path.display().to_string())
    }

    /// Moves multiple files into `target_parent_id` with bounded concurrency (`FM-07`).
    async fn batch_move(
        &self,
        account_id: &str,
        file_ids: Vec<String>,
        target_parent_id: &str,
    ) -> zbus::fdo::Result<Vec<BatchItemOutcomeDto>> {
        let rt = self.runtime(account_id).await?;
        let target = target_parent_id.trim().to_owned();
        if target.is_empty() {
            return Err(zbus::fdo::Error::InvalidArgs(
                "target_parent_id must not be empty".to_owned(),
            ));
        }
        Ok(
            run_bounded_batch(file_ids, DEFAULT_BATCH_CONCURRENCY, move |fid| {
                let rt = Arc::clone(&rt);
                let target = target.clone();
                async move {
                    let current = rt
                        .drive
                        .files_get(&fid)
                        .await
                        .map_err(|err| err.to_string())?;
                    let moved = rt
                        .drive
                        .move_file(&fid, current.parents, target)
                        .await
                        .map_err(|err| err.to_string())?;
                    persist_drive_files(&rt, std::slice::from_ref(&moved));
                    Ok((moved.id, format!("Moved '{}'", moved.name)))
                }
            })
            .await,
        )
    }

    /// Copies multiple files into `target_parent_id` with bounded concurrency (`FM-07`).
    async fn batch_copy(
        &self,
        account_id: &str,
        file_ids: Vec<String>,
        target_parent_id: &str,
    ) -> zbus::fdo::Result<Vec<BatchItemOutcomeDto>> {
        let rt = self.runtime(account_id).await?;
        let target = target_parent_id.trim().to_owned();
        Ok(
            run_bounded_batch(file_ids, DEFAULT_BATCH_CONCURRENCY, move |fid| {
                let rt = Arc::clone(&rt);
                let target = target.clone();
                async move {
                    let req = CopyFileRequest {
                        name: None,
                        parents: if target.is_empty() {
                            Vec::new()
                        } else {
                            vec![target]
                        },
                    };
                    let copied = rt
                        .drive
                        .files_copy(&fid, &req)
                        .await
                        .map_err(|err| err.to_string())?;
                    persist_drive_files(&rt, std::slice::from_ref(&copied));
                    Ok((copied.id, format!("Copied as '{}'", copied.name)))
                }
            })
            .await,
        )
    }

    /// Moves multiple files to Trash (`trashed=true`) with bounded concurrency (`FM-07`).
    async fn batch_trash(
        &self,
        account_id: &str,
        file_ids: Vec<String>,
    ) -> zbus::fdo::Result<Vec<BatchItemOutcomeDto>> {
        let rt = self.runtime(account_id).await?;
        Ok(
            run_bounded_batch(file_ids, DEFAULT_BATCH_CONCURRENCY, move |fid| {
                let rt = Arc::clone(&rt);
                async move {
                    let trashed = rt
                        .drive
                        .trash_file(&fid)
                        .await
                        .map_err(|err| err.to_string())?;
                    persist_drive_files(&rt, std::slice::from_ref(&trashed));
                    Ok((trashed.id, format!("Trashed '{}'", trashed.name)))
                }
            })
            .await,
        )
    }

    /// Restores multiple trashed files (`trashed=false`) with bounded concurrency (`FM-07`).
    async fn batch_restore(
        &self,
        account_id: &str,
        file_ids: Vec<String>,
    ) -> zbus::fdo::Result<Vec<BatchItemOutcomeDto>> {
        let rt = self.runtime(account_id).await?;
        Ok(
            run_bounded_batch(file_ids, DEFAULT_BATCH_CONCURRENCY, move |fid| {
                let rt = Arc::clone(&rt);
                async move {
                    let restored = rt
                        .drive
                        .restore_file(&fid)
                        .await
                        .map_err(|err| err.to_string())?;
                    persist_drive_files(&rt, std::slice::from_ref(&restored));
                    Ok((restored.id, format!("Restored '{}'", restored.name)))
                }
            })
            .await,
        )
    }

    /// Downloads multiple binary files into `dest_dir` with bounded concurrency (`FM-05`, `FM-07`).
    async fn batch_download(
        &self,
        account_id: &str,
        file_ids: Vec<String>,
        dest_dir: &str,
        acknowledge_abuse: bool,
    ) -> zbus::fdo::Result<Vec<BatchItemOutcomeDto>> {
        let rt = self.runtime(account_id).await?;
        let out_dir = Path::new(dest_dir).to_path_buf();
        tokio::fs::create_dir_all(&out_dir)
            .await
            .map_err(|err| zbus::fdo::Error::Failed(format!("failed to create dest_dir: {err}")))?;

        let engine = self.orchestrator.transfer_engine();
        Ok(
            run_bounded_batch(file_ids, DEFAULT_BATCH_CONCURRENCY, move |fid| {
                let rt = Arc::clone(&rt);
                let out_dir = out_dir.clone();
                let engine = engine.clone();
                async move {
                    let meta = rt
                        .drive
                        .files_get(&fid)
                        .await
                        .map_err(|err| err.to_string())?;
                    let safe_name = meta.safe_local_name();
                    let mut dest = out_dir.join(&safe_name);
                    if dest.exists()
                        && let Ok(parsed_id) = FileId::new(&fid)
                    {
                        dest = out_dir.join(disambiguate_filename(&safe_name, &parsed_id));
                    }
                    let dest = dest.to_str().ok_or("non-UTF-8 download destination")?;
                    let dl = download_binary(&engine, &rt, meta, dest, acknowledge_abuse)
                        .await
                        .map_err(|err| err.to_string())?;
                    Ok((
                        dest.to_owned(),
                        format!("Downloaded {} bytes", dl.bytes_hashed),
                    ))
                }
            })
            .await,
        )
    }

    /// Uploads multiple local files into `target_parent_id` with bounded concurrency (`FM-05`, `FM-07`).
    async fn batch_upload(
        &self,
        account_id: &str,
        local_paths: Vec<String>,
        target_parent_id: &str,
    ) -> zbus::fdo::Result<Vec<BatchItemOutcomeDto>> {
        let rt = self.runtime(account_id).await?;
        let parent = target_parent_id.trim().to_owned();
        Ok(
            run_bounded_batch(local_paths, DEFAULT_BATCH_CONCURRENCY, move |local_path| {
                let rt = Arc::clone(&rt);
                let parent = parent.clone();
                async move {
                    let path = Path::new(&local_path);
                    let file_name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .ok_or_else(|| format!("invalid local file path '{local_path}'"))?;
                    let bytes = tokio::fs::read(path)
                        .await
                        .map_err(|err| format!("failed to read '{local_path}': {err}"))?;
                    let mime = guess_mime_from_extension(path);
                    let parent_opt = (!parent.is_empty()).then_some(parent.as_str());
                    let uploaded = rt
                        .drive
                        .files_upload_multipart(file_name, parent_opt, mime, &bytes)
                        .await
                        .map_err(|err| err.to_string())?;
                    persist_drive_files(&rt, std::slice::from_ref(&uploaded));
                    Ok((uploaded.id, format!("Uploaded '{}'", uploaded.name)))
                }
            })
            .await,
        )
    }
}

/// Executes a batch of independent item futures under a bounded [`Semaphore`], preserving exact
/// input ordering and guaranteeing that a failure in one item never aborts or masks the rest.
async fn run_bounded_batch<F, Fut>(
    items: Vec<String>,
    max_concurrency: usize,
    worker: F,
) -> Vec<BatchItemOutcomeDto>
where
    F: Fn(String) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<(String, String), String>> + Send + 'static,
{
    let total = items.len();
    if total == 0 {
        return Vec::new();
    }

    let sem = Arc::new(Semaphore::new(max_concurrency.max(1)));
    let worker = Arc::new(worker);
    let mut join_set: JoinSet<(usize, BatchItemOutcomeDto)> = JoinSet::new();

    for (idx, item_id) in items.into_iter().enumerate() {
        let sem = Arc::clone(&sem);
        let worker = Arc::clone(&worker);
        join_set.spawn(async move {
            let Ok(_permit) = sem.acquire_owned().await else {
                return (
                    idx,
                    BatchItemOutcomeDto {
                        item_id,
                        ok: false,
                        result_id: String::new(),
                        message: "batch concurrency semaphore closed".to_owned(),
                    },
                );
            };
            let outcome = match worker(item_id.clone()).await {
                Ok((result_id, message)) => BatchItemOutcomeDto {
                    item_id,
                    ok: true,
                    result_id,
                    message,
                },
                Err(message) => BatchItemOutcomeDto {
                    item_id,
                    ok: false,
                    result_id: String::new(),
                    message,
                },
            };
            (idx, outcome)
        });
    }

    let mut ordered: Vec<Option<BatchItemOutcomeDto>> = vec![None; total];
    while let Some(joined) = join_set.join_next().await {
        if let Ok((idx, outcome)) = joined
            && idx < ordered.len()
        {
            ordered[idx] = Some(outcome);
        }
    }

    ordered
        .into_iter()
        .enumerate()
        .map(|(idx, slot)| {
            slot.unwrap_or_else(|| BatchItemOutcomeDto {
                item_id: format!("item-{idx}"),
                ok: false,
                result_id: String::new(),
                message: "batch worker task terminated unexpectedly".to_owned(),
            })
        })
        .collect()
}

async fn download_binary(
    engine: &TransferEngine,
    rt: &AccountRuntime,
    meta: DriveFile,
    dest: &str,
    consent: bool,
) -> Result<ComputedChecksums, TransferError> {
    let job = new_download_job(
        meta.id,
        dest,
        meta.size.unwrap_or(0),
        meta.sha256_checksum,
        meta.md5_checksum,
        Some(meta.name),
        Some(meta.mime_type),
        false,
        consent,
        clonedrive_storage::TransferPriority::Interactive,
    );
    engine.download_now(&rt.transfer_context(), job).await
}

fn persist_drive_files(rt: &AccountRuntime, files: &[DriveFile]) {
    let records: Vec<RemoteNodeRecord> = files
        .iter()
        .filter_map(|f| f.to_storage_record().ok())
        .collect();
    if let Ok(mut db) = rt.state_db.lock() {
        let _ = db.upsert_remote_nodes_batch(&records);
    }
}

fn quota_record_to_dto(q: QuotaRecord) -> StorageQuotaDto {
    StorageQuotaDto {
        has_limit: q.limit_bytes.is_some(),
        limit_bytes: q.limit_bytes.unwrap_or(0),
        usage_bytes: q.usage_bytes,
        usage_in_drive_bytes: q.usage_in_drive_bytes,
        usage_in_trash_bytes: q.usage_in_trash_bytes,
    }
}

fn drive_file_to_dto(f: &DriveFile) -> DriveNodeDto {
    DriveNodeDto {
        file_id: f.id.clone(),
        drive_id: f
            .drive_id
            .clone()
            .unwrap_or_else(|| DriveId::MY_DRIVE.to_owned()),
        parent_id: f.parents.first().cloned().unwrap_or_default(),
        name: f.name.clone(),
        sanitized_name: f.safe_local_name(),
        mime_type: f.mime_type.clone(),
        size_bytes: f.size.unwrap_or(0),
        modified_time: f.modified_time.clone().unwrap_or_default(),
        md5_checksum: f.md5_checksum.clone().unwrap_or_default(),
        sha256_checksum: f.sha256_checksum.clone().unwrap_or_default(),
        head_revision_id: f.head_revision_id.clone().unwrap_or_default(),
        trashed: f.trashed,
        starred: f.starred,
        shared_with_me: f.shared || f.shared_with_me_time.is_some(),
        is_folder: f.is_folder(),
        is_workspace_doc: f.is_workspace_doc(),
        is_shortcut: f.is_shortcut(),
        shortcut_target_id: f
            .shortcut_details
            .as_ref()
            .map(|s| s.target_id.clone())
            .unwrap_or_default(),
        web_view_link: f.web_view_link.clone().unwrap_or_default(),
        thumbnail_link: f.thumbnail_link.clone().unwrap_or_default(),
        can_edit: f.capabilities.can_edit,
        can_share: f.capabilities.can_share,
        can_trash: f.capabilities.can_trash,
        can_delete: f.capabilities.can_delete,
        can_rename: f.capabilities.can_rename,
        can_move: f.capabilities.can_move_item_within_drive,
    }
}

fn record_to_dto(rec: &RemoteNodeRecord) -> DriveNodeDto {
    let caps: FileCapabilities = rec
        .capabilities_json
        .as_deref()
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or_default();
    let is_folder = rec.mime_type == GOOGLE_FOLDER_MIME;
    let is_shortcut = rec.mime_type == GOOGLE_SHORTCUT_MIME;
    let is_workspace_doc =
        rec.mime_type.starts_with("application/vnd.google-apps.") && !is_folder && !is_shortcut;
    let sanitized_name = sanitize_remote_filename(&rec.name)
        .unwrap_or_else(|_| disambiguate_filename("unnamed", &rec.file_id));

    DriveNodeDto {
        file_id: rec.file_id.to_string(),
        drive_id: rec.drive_id.to_string(),
        parent_id: rec
            .parent_id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
        name: rec.name.clone(),
        sanitized_name,
        mime_type: rec.mime_type.clone(),
        size_bytes: rec.size_bytes,
        modified_time: rec.modified_time.clone().unwrap_or_default(),
        md5_checksum: rec.md5_checksum.clone().unwrap_or_default(),
        sha256_checksum: rec.sha256_checksum.clone().unwrap_or_default(),
        head_revision_id: rec.head_revision_id.clone().unwrap_or_default(),
        trashed: rec.trashed,
        starred: rec.starred,
        shared_with_me: rec.shared_with_me,
        is_folder,
        is_workspace_doc,
        is_shortcut,
        shortcut_target_id: rec
            .shortcut_target_id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
        web_view_link: rec.web_view_link.clone().unwrap_or_default(),
        thumbnail_link: rec.thumbnail_link.clone().unwrap_or_default(),
        can_edit: caps.can_edit,
        can_share: caps.can_share,
        can_trash: caps.can_trash,
        can_delete: caps.can_delete,
        can_rename: caps.can_rename,
        can_move: caps.can_move_item_within_drive,
    }
}

fn guess_mime_from_extension(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("txt" | "md" | "rs" | "toml" | "yaml" | "yml") => "text/plain",
        Some("json") => "application/json",
        Some("pdf") => "application/pdf",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("svg") => "image/svg+xml",
        Some("csv") => "text/csv",
        Some("zip") => "application/zip",
        _ => "application/octet-stream",
    }
}
