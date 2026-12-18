use crate::client::decode_api_error;
use crate::{
    CreatePermissionRequest, DRIVE_LIST_FIELDS, DriveApiError, DriveClient, DriveFile,
    DriveListPage, DrivePermission, DriveQuery, DriveRevision, GOOGLE_DOC_MIME,
    GOOGLE_DRAWING_MIME, GOOGLE_SHEET_MIME, GOOGLE_SLIDES_MIME, ListFilesParams, PERMISSION_FIELDS,
    PERMISSION_LIST_FIELDS, REVISION_LIST_FIELDS, SharedDrive, UpdatePermissionRequest,
};
use clonedrive_core::{FileId, validate_drive_web_url};
use reqwest::Method;
use reqwest::header::CONTENT_TYPE;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use tokio::fs::{self, File};
use tokio::io::AsyncWriteExt;
use url::Url;

/// Default upper bound for streaming Workspace exports to disk (256 MiB, `T-D06`).
pub const DEFAULT_MAX_EXPORT_BYTES: u64 = 256 * 1024 * 1024;

/// Default upper bound for thumbnail image downloads (2 MiB, `FM-15`).
pub const DEFAULT_MAX_THUMBNAIL_BYTES: u64 = 2 * 1024 * 1024;

/// Available export format descriptor for a native Google Workspace document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceExportFormat {
    pub label: &'static str,
    pub mime_type: &'static str,
    pub extension: &'static str,
}

/// Which Google endpoint produced a successful Workspace export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportMethod {
    /// Standard `GET /drive/v3/files/{id}/export` (`<= 10 MiB`).
    FilesExport,
    /// Best-effort streaming fallback via `file.exportLinks[mimeType]`.
    ExportLinksFallback,
}

impl ExportMethod {
    /// Canonical string identifier for IPC/CLI reporting.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FilesExport => "files.export",
            Self::ExportLinksFallback => "exportLinks",
        }
    }
}

/// Outcome returned when a Google Workspace document export succeeds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportOutcome {
    pub output_path: PathBuf,
    pub bytes_written: u64,
    pub method: ExportMethod,
    pub content_type: String,
}

/// Outcome returned when a binary file download succeeds with atomic commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadOutcome {
    pub output_path: PathBuf,
    pub bytes_written: u64,
    pub sha256_hex: String,
}

/// Returns supported export formats for a native Google Workspace MIME type (`FM-13`).
///
/// Non-exportable Google Workspace types (Forms, Sites, Maps, Apps Script, Jamboard) return an
/// empty slice honestly — they should be opened directly in the browser via `webViewLink`.
pub fn supported_export_formats(workspace_mime: &str) -> &'static [WorkspaceExportFormat] {
    match workspace_mime {
        GOOGLE_DOC_MIME => &[
            WorkspaceExportFormat {
                label: "PDF (.pdf)",
                mime_type: "application/pdf",
                extension: "pdf",
            },
            WorkspaceExportFormat {
                label: "Word (.docx)",
                mime_type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                extension: "docx",
            },
            WorkspaceExportFormat {
                label: "OpenDocument Text (.odt)",
                mime_type: "application/vnd.oasis.opendocument.text",
                extension: "odt",
            },
            WorkspaceExportFormat {
                label: "Plain Text (.txt)",
                mime_type: "text/plain",
                extension: "txt",
            },
        ],
        GOOGLE_SHEET_MIME => &[
            WorkspaceExportFormat {
                label: "Excel (.xlsx)",
                mime_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                extension: "xlsx",
            },
            WorkspaceExportFormat {
                label: "OpenDocument Spreadsheet (.ods)",
                mime_type: "application/vnd.oasis.opendocument.spreadsheet",
                extension: "ods",
            },
            WorkspaceExportFormat {
                label: "PDF (.pdf)",
                mime_type: "application/pdf",
                extension: "pdf",
            },
            WorkspaceExportFormat {
                label: "CSV (.csv)",
                mime_type: "text/csv",
                extension: "csv",
            },
        ],
        GOOGLE_SLIDES_MIME => &[
            WorkspaceExportFormat {
                label: "PowerPoint (.pptx)",
                mime_type: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                extension: "pptx",
            },
            WorkspaceExportFormat {
                label: "OpenDocument Presentation (.odp)",
                mime_type: "application/vnd.oasis.opendocument.presentation",
                extension: "odp",
            },
            WorkspaceExportFormat {
                label: "PDF (.pdf)",
                mime_type: "application/pdf",
                extension: "pdf",
            },
        ],
        GOOGLE_DRAWING_MIME => &[
            WorkspaceExportFormat {
                label: "PNG (.png)",
                mime_type: "image/png",
                extension: "png",
            },
            WorkspaceExportFormat {
                label: "SVG (.svg)",
                mime_type: "image/svg+xml",
                extension: "svg",
            },
            WorkspaceExportFormat {
                label: "PDF (.pdf)",
                mime_type: "application/pdf",
                extension: "pdf",
            },
        ],
        _ => &[],
    }
}

/// Validates a Google Workspace / Drive `webViewLink` against the strict HTTPS Google host
/// allowlist (`T-E03`, `T-S03`) without launching any external command.
pub fn validate_workspace_web_url(web_view_link: &str) -> Result<Url, DriveApiError> {
    validate_drive_web_url(web_view_link)
        .map_err(|err| DriveApiError::InsecureEndpoint(err.to_string()))?;
    Url::parse(web_view_link)
        .map_err(|err| DriveApiError::InsecureEndpoint(format!("invalid webViewLink: {err}")))
}

/// Opens a validated Google Drive / Workspace `webViewLink` in the user's default browser without
/// any shell interpolation (`FM-13`, `T-E03`).
pub fn open_workspace_in_browser(web_view_link: &str) -> Result<(), DriveApiError> {
    let validated = validate_workspace_web_url(web_view_link)?;
    open::that_detached(validated.as_str())
        .map_err(|err| DriveApiError::BrowserLaunch(err.to_string()))
}

impl DriveClient {
    /// Lists a single page of Shared Drives via `GET /drives` (`FM-10`).
    pub async fn drives_list(
        &self,
        page_size: Option<u32>,
        page_token: Option<&str>,
    ) -> Result<DriveListPage, DriveApiError> {
        let mut url = self.endpoints.api_url("drives")?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("fields", DRIVE_LIST_FIELDS);
            if let Some(sz) = page_size {
                qp.append_pair("pageSize", &sz.clamp(1, 100).to_string());
            }
            if let Some(tok) = page_token {
                qp.append_pair("pageToken", tok);
            }
        }
        self.send_json(Method::GET, url, None).await
    }

    /// Lists all accessible Shared Drives across all pages (`FM-10`).
    pub async fn drives_list_all(&self) -> Result<Vec<SharedDrive>, DriveApiError> {
        let mut all = Vec::new();
        let mut token: Option<String> = None;
        let mut seen: HashSet<String> = HashSet::new();
        loop {
            let page = self.drives_list(Some(100), token.as_deref()).await?;
            all.extend(page.drives);
            match page.next_page_token {
                Some(next) if !next.is_empty() && seen.insert(next.clone()) => {
                    token = Some(next);
                }
                _ => break,
            }
        }
        Ok(all)
    }

    /// Lists non-trashed children inside a My Drive or Shared Drive folder (`FM-01`, `FM-10`).
    pub async fn list_folder(
        &self,
        folder_id: &str,
        shared_drive_id: Option<&str>,
    ) -> Result<Vec<DriveFile>, DriveApiError> {
        let q = DriveQuery::new()
            .in_parent(folder_id)
            .trashed(false)
            .build();
        let mut params = ListFilesParams::all_drives();
        params.query = Some(q);
        params.page_size = Some(200);
        params.order_by = Some("folder,name".to_owned());
        if let Some(drive_id) = shared_drive_id
            && !drive_id.is_empty()
            && drive_id != "my_drive"
        {
            params.drive_id = Some(drive_id.to_owned());
            params.corpora = Some("drive".to_owned());
        }
        self.files_list_all(&params, None).await
    }

    /// Lists non-trashed files shared with the authenticated user (`FM-09`).
    pub async fn list_shared_with_me(&self) -> Result<Vec<DriveFile>, DriveApiError> {
        let q = DriveQuery::new().shared_with_me().trashed(false).build();
        let mut params = ListFilesParams::all_drives();
        params.query = Some(q);
        params.page_size = Some(200);
        params.order_by = Some("modifiedTime desc".to_owned());
        self.files_list_all(&params, None).await
    }

    /// Lists non-trashed starred files across My Drive and Shared Drives (`FM-08`).
    pub async fn list_starred(&self) -> Result<Vec<DriveFile>, DriveApiError> {
        let q = DriveQuery::new().starred(true).trashed(false).build();
        let mut params = ListFilesParams::all_drives();
        params.query = Some(q);
        params.page_size = Some(200);
        params.order_by = Some("name".to_owned());
        self.files_list_all(&params, None).await
    }

    /// Lists recently viewed/modified non-trashed files (`FM-08`).
    pub async fn list_recents(&self, limit: usize) -> Result<Vec<DriveFile>, DriveApiError> {
        let q = DriveQuery::new().trashed(false).build();
        let mut params = ListFilesParams::all_drives();
        params.query = Some(q);
        params.page_size = Some(u32::try_from(limit.clamp(1, 200)).unwrap_or(100));
        params.order_by = Some("viewedByMeTime desc,modifiedTime desc".to_owned());
        self.files_list_all(&params, Some(limit.max(1))).await
    }

    /// Lists trashed files across My Drive and Shared Drives (`FM-06`).
    pub async fn list_trash(&self) -> Result<Vec<DriveFile>, DriveApiError> {
        let q = DriveQuery::new().trashed(true).build();
        let mut params = ListFilesParams::all_drives();
        params.query = Some(q);
        params.page_size = Some(200);
        params.order_by = Some("modifiedTime desc".to_owned());
        self.files_list_all(&params, None).await
    }

    /// Lists permissions for a file (`FM-11`).
    pub async fn permissions_list(
        &self,
        file_id: &str,
    ) -> Result<Vec<DrivePermission>, DriveApiError> {
        #[derive(serde::Deserialize)]
        struct PermissionsResponse {
            #[serde(default)]
            permissions: Vec<DrivePermission>,
        }

        let validated = FileId::new(file_id)?;
        let mut url = self
            .endpoints
            .api_url(&format!("files/{}/permissions", validated.as_str()))?;
        url.query_pairs_mut()
            .append_pair("supportsAllDrives", "true")
            .append_pair("fields", PERMISSION_LIST_FIELDS);
        let resp: PermissionsResponse = self.send_json(Method::GET, url, None).await?;
        Ok(resp.permissions)
    }

    /// Creates a new sharing permission on `file_id`, enforcing `capabilities.can_share` when
    /// known and forwarding `enforceExpansiveAccess` (`FM-11`).
    pub async fn permissions_create(
        &self,
        file_id: &str,
        req: &CreatePermissionRequest,
        can_share_capability: Option<bool>,
    ) -> Result<DrivePermission, DriveApiError> {
        if can_share_capability == Some(false) {
            return Err(DriveApiError::CapabilityDenied(format!(
                "file '{file_id}' reports capabilities.canShare = false"
            )));
        }

        let validated = FileId::new(file_id)?;
        let mut url = self
            .endpoints
            .api_url(&format!("files/{}/permissions", validated.as_str()))?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("supportsAllDrives", "true");
            qp.append_pair("fields", PERMISSION_FIELDS);
            if let Some(notify) = req.send_notification_email {
                qp.append_pair(
                    "sendNotificationEmail",
                    if notify { "true" } else { "false" },
                );
            }
            if req.enforce_expansive_access {
                qp.append_pair("enforceExpansiveAccess", "true");
            }
        }
        let body = serde_json::to_vec(req).map_err(|e| DriveApiError::Decode(e.to_string()))?;
        self.send_json(Method::POST, url, Some(body)).await
    }

    /// Updates an existing sharing permission's role (`FM-11`).
    pub async fn permissions_update(
        &self,
        file_id: &str,
        permission_id: &str,
        req: &UpdatePermissionRequest,
    ) -> Result<DrivePermission, DriveApiError> {
        let validated_file = FileId::new(file_id)?;
        let validated_perm = FileId::new(permission_id)?;
        let mut url = self.endpoints.api_url(&format!(
            "files/{}/permissions/{}",
            validated_file.as_str(),
            validated_perm.as_str()
        ))?;
        url.query_pairs_mut()
            .append_pair("supportsAllDrives", "true")
            .append_pair("fields", PERMISSION_FIELDS);
        let body = serde_json::to_vec(req).map_err(|e| DriveApiError::Decode(e.to_string()))?;
        self.send_json(Method::PATCH, url, Some(body)).await
    }

    /// Deletes a sharing permission from `file_id` (`FM-11`).
    pub async fn permissions_delete(
        &self,
        file_id: &str,
        permission_id: &str,
    ) -> Result<(), DriveApiError> {
        let validated_file = FileId::new(file_id)?;
        let validated_perm = FileId::new(permission_id)?;
        let mut url = self.endpoints.api_url(&format!(
            "files/{}/permissions/{}",
            validated_file.as_str(),
            validated_perm.as_str()
        ))?;
        url.query_pairs_mut()
            .append_pair("supportsAllDrives", "true");
        self.send_empty(Method::DELETE, url).await
    }

    /// Lists file revisions via `GET /files/{fileId}/revisions` (`FM-12`, foundation for Stage 05
    /// post-upload revision-lineage verification).
    pub async fn revisions_list(&self, file_id: &str) -> Result<Vec<DriveRevision>, DriveApiError> {
        #[derive(serde::Deserialize)]
        struct RevisionsResponse {
            #[serde(default)]
            revisions: Vec<DriveRevision>,
        }

        let validated = FileId::new(file_id)?;
        let mut url = self
            .endpoints
            .api_url(&format!("files/{}/revisions", validated.as_str()))?;
        url.query_pairs_mut()
            .append_pair("fields", REVISION_LIST_FIELDS);
        let resp: RevisionsResponse = self.send_json(Method::GET, url, None).await?;
        Ok(resp.revisions)
    }

    /// Updates a revision's `keepForever` flag via `PATCH /files/{fileId}/revisions/{revId}`.
    pub async fn revisions_set_keep_forever(
        &self,
        file_id: &str,
        revision_id: &str,
        keep_forever: bool,
    ) -> Result<DriveRevision, DriveApiError> {
        let validated_file = FileId::new(file_id)?;
        let validated_rev = FileId::new(revision_id)?;
        let url = self.endpoints.api_url(&format!(
            "files/{}/revisions/{}",
            validated_file.as_str(),
            validated_rev.as_str()
        ))?;
        let body = serde_json::to_vec(&serde_json::json!({ "keepForever": keep_forever }))
            .map_err(|e| DriveApiError::Decode(e.to_string()))?;
        self.send_json(Method::PATCH, url, Some(body)).await
    }

    /// Downloads a specific historical revision (`GET /files/{fileId}/revisions/{revId}?alt=media`)
    /// for Stage 2 TOCTOU conflict preservation (`T-T03`, `TS-05`).
    pub async fn revisions_download_bytes(
        &self,
        file_id: &str,
        revision_id: &str,
    ) -> Result<Vec<u8>, DriveApiError> {
        let validated_file = FileId::new(file_id)?;
        let validated_rev = FileId::new(revision_id)?;
        let mut url = self.endpoints.api_url(&format!(
            "files/{}/revisions/{}",
            validated_file.as_str(),
            validated_rev.as_str()
        ))?;
        url.query_pairs_mut().append_pair("alt", "media");
        let resp = self
            .send_authenticated(Method::GET, url, None, None)
            .await?;
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| DriveApiError::Http(e.to_string()))?;
        Ok(bytes.to_vec())
    }

    /// Streams a Google Workspace document export directly to `dest_path` (`FM-13`, `T-D06`):
    ///
    /// 1. Attempts `GET /files/{fileId}/export?mimeType=...` (`<= 10 MiB`), streaming chunk-by-chunk
    ///    to a same-directory `.part` file with `max_bytes` protection and atomic `rename`.
    /// 2. If `files.export` rejects with `exportSizeLimitExceeded`, attempts a **best-effort**
    ///    authenticated streaming GET on `file.export_links[export_mime]`, strictly rejecting:
    ///    - `3xx` redirects (thanks to `redirect::Policy::none()`)
    ///    - `text/html` login/error payloads when exporting non-HTML formats
    ///    - streams exceeding `max_bytes` (`T-D06`)
    /// 3. If server-side conversion still fails or the file type is non-exportable, returns
    ///    [`DriveApiError::ExportRequiresBrowserFallback`] carrying `webViewLink` so the UI/CLI
    ///    can honestly offer opening the document in the default browser.
    pub async fn export_workspace_to_path(
        &self,
        file: &DriveFile,
        export_mime: &str,
        dest_path: &Path,
        max_bytes: u64,
    ) -> Result<ExportOutcome, DriveApiError> {
        let validated = FileId::new(&file.id)?;
        let mut export_url = self
            .endpoints
            .api_url(&format!("files/{}/export", validated.as_str()))?;
        export_url
            .query_pairs_mut()
            .append_pair("mimeType", export_mime);

        match self
            .send_authenticated(Method::GET, export_url, None, None)
            .await
        {
            Ok(resp) => {
                let (bytes_written, content_type) = stream_response_atomic(
                    resp,
                    dest_path,
                    max_bytes,
                    !export_mime.eq_ignore_ascii_case("text/html"),
                    None,
                )
                .await
                .map_err(|err| map_export_stream_err(err, file.web_view_link.clone()))?;
                return Ok(ExportOutcome {
                    output_path: dest_path.to_path_buf(),
                    bytes_written,
                    method: ExportMethod::FilesExport,
                    content_type,
                });
            }
            Err(DriveApiError::Api {
                status: 403 | 400,
                reason,
                message,
                ..
            }) if reason == "exportSizeLimitExceeded" => {
                tracing::info!(
                    file_id = %file.id,
                    export_mime,
                    detail = %message,
                    "files.export exceeded 10 MiB cap; attempting best-effort exportLinks streaming fallback"
                );
            }
            Err(DriveApiError::Api {
                reason, message, ..
            }) if reason == "fileNotExportable" => {
                return Err(DriveApiError::ExportRequiresBrowserFallback {
                    web_view_link: file.web_view_link.clone(),
                    reason: format!("{reason}: {message}"),
                });
            }
            Err(err) => return Err(err),
        }

        self.export_via_export_link(file, export_mime, dest_path, max_bytes)
            .await
    }

    async fn export_via_export_link(
        &self,
        file: &DriveFile,
        export_mime: &str,
        dest_path: &Path,
        max_bytes: u64,
    ) -> Result<ExportOutcome, DriveApiError> {
        let Some(link_raw) = file.export_links.get(export_mime) else {
            return Err(DriveApiError::ExportRequiresBrowserFallback {
                web_view_link: file.web_view_link.clone(),
                reason: format!(
                    "files.export exceeded 10 MiB and no exportLinks entry exists for '{export_mime}'"
                ),
            });
        };

        let link_url = self.endpoints.validate_outbound_url(link_raw)?;
        if !self.endpoints.allows_loopback_http() {
            let host = link_url.host_str().unwrap_or("");
            let is_google = host == "docs.google.com"
                || host == "drive.google.com"
                || host.ends_with(".googleusercontent.com")
                || host.ends_with(".googleapis.com");
            if !is_google {
                return Err(DriveApiError::InsecureEndpoint(format!(
                    "refusing exportLinks host '{host}' outside Google domains"
                )));
            }
        }

        let resp = match self
            .send_authenticated(Method::GET, link_url, None, None)
            .await
        {
            Ok(resp) => resp,
            Err(DriveApiError::Api {
                status,
                reason,
                message,
                ..
            }) => {
                return Err(DriveApiError::ExportRequiresBrowserFallback {
                    web_view_link: file.web_view_link.clone(),
                    reason: format!(
                        "exportLinks best-effort fallback rejected with HTTP {status} ({reason}): {message}"
                    ),
                });
            }
            Err(err) => return Err(err),
        };

        let (bytes_written, content_type) = stream_response_atomic(
            resp,
            dest_path,
            max_bytes,
            !export_mime.eq_ignore_ascii_case("text/html"),
            None,
        )
        .await
        .map_err(|err| map_export_stream_err(err, file.web_view_link.clone()))?;

        Ok(ExportOutcome {
            output_path: dest_path.to_path_buf(),
            bytes_written,
            method: ExportMethod::ExportLinksFallback,
            content_type,
        })
    }

    /// Streams a binary file download (`alt=media`) directly to `dest_path` using atomic `.part`
    /// -> `fsync` -> `rename` (`FM-05`, `T-I05`).
    ///
    /// `acknowledge_abuse` is NEVER auto-enabled: if Drive returns `403 cannotDownloadAbusiveFile`
    /// while `acknowledge_abuse == false`, returns [`DriveApiError::AbuseConsentRequired`].
    pub async fn download_file_to_path(
        &self,
        file_id: &str,
        dest_path: &Path,
        acknowledge_abuse: bool,
        expected_sha256: Option<&str>,
    ) -> Result<DownloadOutcome, DriveApiError> {
        let validated = FileId::new(file_id)?;
        let mut url = self
            .endpoints
            .api_url(&format!("files/{}", validated.as_str()))?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("alt", "media");
            qp.append_pair("supportsAllDrives", "true");
            if acknowledge_abuse {
                qp.append_pair("acknowledgeAbuse", "true");
            }
        }

        let resp = match self.send_authenticated(Method::GET, url, None, None).await {
            Ok(r) => r,
            Err(DriveApiError::Api {
                status: 403,
                reason,
                ..
            }) if reason == "cannotDownloadAbusiveFile" && !acknowledge_abuse => {
                return Err(DriveApiError::AbuseConsentRequired {
                    file_id: validated.to_string(),
                });
            }
            Err(err) => return Err(err),
        };

        let mut hasher = Sha256::new();
        let (bytes_written, _ct) =
            stream_response_atomic(resp, dest_path, u64::MAX, false, Some(&mut hasher)).await?;
        let digest = hasher.finalize();
        let mut sha256_hex = String::with_capacity(digest.len() * 2);
        for b in digest {
            let _ = write!(sha256_hex, "{b:02x}");
        }

        if let Some(expected) = expected_sha256
            && !expected.is_empty()
            && !sha256_hex.eq_ignore_ascii_case(expected)
        {
            let _ = fs::remove_file(dest_path).await;
            return Err(DriveApiError::Http(format!(
                "SHA-256 mismatch on downloaded file '{}': expected {expected}, got {sha256_hex}",
                validated.as_str()
            )));
        }

        Ok(DownloadOutcome {
            output_path: dest_path.to_path_buf(),
            bytes_written,
            sha256_hex,
        })
    }

    /// Downloads a bounded thumbnail payload (`FM-15`) respecting `max_bytes` and HTTPS validation.
    pub async fn fetch_thumbnail_bytes(
        &self,
        thumbnail_link: &str,
        max_bytes: u64,
    ) -> Result<(String, Vec<u8>), DriveApiError> {
        let url = self.endpoints.validate_outbound_url(thumbnail_link)?;
        let mut resp = self
            .send_authenticated(Method::GET, url, None, None)
            .await?;
        let content_type = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        if content_type.to_ascii_lowercase().starts_with("text/html") {
            return Err(DriveApiError::Http(
                "thumbnail endpoint returned HTML instead of image data".to_owned(),
            ));
        }

        let mut out = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|err| DriveApiError::Http(err.to_string()))?
        {
            if (out.len() as u64).saturating_add(chunk.len() as u64) > max_bytes {
                return Err(DriveApiError::ExportSizeCapExceeded { max_bytes });
            }
            out.extend_from_slice(&chunk);
        }
        Ok((content_type, out))
    }
}

async fn stream_response_atomic(
    mut resp: reqwest::Response,
    dest_path: &Path,
    max_bytes: u64,
    reject_html: bool,
    mut sha256_hasher: Option<&mut Sha256>,
) -> Result<(u64, String), DriveApiError> {
    if !resp.status().is_success() {
        return Err(decode_api_error(resp).await);
    }

    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/octet-stream")
        .to_owned();

    if reject_html && content_type.to_ascii_lowercase().starts_with("text/html") {
        return Err(DriveApiError::Api {
            status: 200,
            reason: "unexpectedHtmlExportPayload".to_owned(),
            message: format!(
                "server returned '{content_type}' instead of expected binary export payload"
            ),
            retry_after_secs: None,
        });
    }

    let parent = dest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).await?;

    let part_name = format!(".clonedrive-stream-{}.part", uuid::Uuid::new_v4().simple());
    let part_path = parent.join(part_name);
    let mut file = File::create(&part_path).await?;
    let mut written: u64 = 0;

    let stream_res: Result<(), DriveApiError> = async {
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|err| DriveApiError::Http(err.to_string()))?
        {
            let next_total = written.saturating_add(chunk.len() as u64);
            if next_total > max_bytes {
                return Err(DriveApiError::ExportSizeCapExceeded { max_bytes });
            }
            file.write_all(&chunk).await?;
            if let Some(ref mut hasher) = sha256_hasher {
                hasher.update(&chunk);
            }
            written = next_total;
        }
        file.flush().await?;
        file.sync_all().await?;
        Ok(())
    }
    .await;

    if let Err(err) = stream_res {
        drop(file);
        let _ = fs::remove_file(&part_path).await;
        return Err(err);
    }
    drop(file);

    fs::rename(&part_path, dest_path).await?;
    if let Ok(dir) = std::fs::File::open(parent) {
        let _ = dir.sync_all();
    }

    Ok((written, content_type))
}

fn map_export_stream_err(err: DriveApiError, web_view_link: Option<String>) -> DriveApiError {
    match err {
        DriveApiError::Api {
            reason, message, ..
        } if reason == "unexpectedHtmlExportPayload" => {
            DriveApiError::ExportRequiresBrowserFallback {
                web_view_link,
                reason: format!("{reason}: {message}"),
            }
        }
        other => other,
    }
}
