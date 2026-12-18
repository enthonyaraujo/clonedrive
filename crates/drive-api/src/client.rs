use crate::{
    ABOUT_FIELDS, AboutInfo, CopyFileRequest, CreateFileRequest, DriveApiError, DriveEndpoints,
    DriveFile, DriveQuery, FILE_FIELDS, FILE_LIST_FIELDS, FileListPage, GoogleErrorEnvelope,
    ListFilesParams, PermanentDeleteConfirmation, UpdateFileRequest,
};
use clonedrive_auth::{AccountAuthManager, AuthError};
use clonedrive_core::FileId;
use reqwest::Method;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use secrecy::{ExposeSecret, SecretString};
use serde::de::DeserializeOwned;
use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use url::Url;

/// Boxed future returned by [`AccessTokenProvider`].
pub type TokenFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, AuthError>> + Send + 'a>>;

/// Abstraction supplying per-account OAuth 2.0 bearer access tokens to [`DriveClient`].
///
/// Implemented for [`AccountAuthManager`] (with serialized single-flight `401` refresh) and
/// [`StaticTokenProvider`] for deterministic offline contract tests.
pub trait AccessTokenProvider: Send + Sync + std::fmt::Debug {
    /// Returns a currently valid bearer access token.
    fn access_token(&self) -> TokenFuture<'_, SecretString>;

    /// Invoked when Drive API returns `401 Unauthorized` for `rejected_token`.
    fn on_unauthorized<'a>(
        &'a self,
        rejected_token: &'a SecretString,
    ) -> TokenFuture<'a, SecretString>;
}

impl AccessTokenProvider for AccountAuthManager {
    fn access_token(&self) -> TokenFuture<'_, SecretString> {
        Box::pin(async move { self.get_valid_access_token().await })
    }

    fn on_unauthorized<'a>(
        &'a self,
        rejected_token: &'a SecretString,
    ) -> TokenFuture<'a, SecretString> {
        Box::pin(async move { self.force_refresh_on_unauthorized(rejected_token).await })
    }
}

/// Static bearer token provider strictly for deterministic contract tests.
#[derive(Debug, Clone)]
pub struct StaticTokenProvider {
    token: SecretString,
}

impl StaticTokenProvider {
    /// Creates a new static token provider wrapped in `SecretString`.
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: SecretString::from(token.into()),
        }
    }
}

impl AccessTokenProvider for StaticTokenProvider {
    fn access_token(&self) -> TokenFuture<'_, SecretString> {
        let tok = self.token.clone();
        Box::pin(async move { Ok(tok) })
    }

    fn on_unauthorized<'a>(
        &'a self,
        _rejected_token: &'a SecretString,
    ) -> TokenFuture<'a, SecretString> {
        Box::pin(async move {
            Err(AuthError::RefreshRevoked {
                reason: "static token rejected with 401".to_owned(),
                testing_mode_hint: false,
            })
        })
    }
}

/// Typed, pure-Rust Google Drive API v3 REST client (`T3.1`, `T3.2`).
///
/// - Uses `reqwest` with `rustls` TLS and `redirect::Policy::none()` (`T-S03`).
/// - Rejects non-HTTPS endpoints except explicit `127.0.0.1` loopback mock servers.
/// - Never logs `Authorization` headers or bearer tokens (`T-I01`).
#[derive(Debug, Clone)]
pub struct DriveClient {
    root_id: Arc<tokio::sync::OnceCell<String>>,
    pub(crate) http: reqwest::Client,
    pub(crate) endpoints: DriveEndpoints,
    pub(crate) token_provider: Arc<dyn AccessTokenProvider>,
}

impl DriveClient {
    /// Constructs a new isolated `DriveClient` bound to `endpoints` and `token_provider`.
    pub fn new(
        endpoints: DriveEndpoints,
        token_provider: Arc<dyn AccessTokenProvider>,
    ) -> Result<Self, DriveApiError> {
        Self::with_http1_option(endpoints, token_provider, false)
    }

    /// Constructs a new isolated `DriveClient` with an optional `force_http1` transport toggle
    /// (`H-02`: HTTP/2 vs HTTP/1.1 Drive upload stall mitigation).
    pub fn with_http1_option(
        endpoints: DriveEndpoints,
        token_provider: Arc<dyn AccessTokenProvider>,
        force_http1: bool,
    ) -> Result<Self, DriveApiError> {
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .http2_adaptive_window(true)
            .user_agent(format!("clonedrive/{}", clonedrive_core::VERSION));
        if force_http1 {
            builder = builder.http1_only();
        }
        let http = builder
            .build()
            .map_err(|err| DriveApiError::Http(err.to_string()))?;

        Ok(Self {
            root_id: Arc::default(),
            http,
            endpoints,
            token_provider,
        })
    }

    /// The opaque My Drive root ID is stable for the lifetime of this account client.
    /// Only successful lookups are cached, including across concurrent client clones.
    pub async fn my_drive_root_id(&self) -> Result<String, DriveApiError> {
        self.root_id
            .get_or_try_init(|| async { self.files_get("root").await.map(|file| file.id) })
            .await
            .cloned()
    }

    /// Returns the configured [`DriveEndpoints`].
    pub const fn endpoints(&self) -> &DriveEndpoints {
        &self.endpoints
    }

    /// Fetches account user profile and storage quota via `GET /about` (`AUTH-07`).
    pub async fn about_get(&self) -> Result<AboutInfo, DriveApiError> {
        let mut url = self.endpoints.api_url("about")?;
        url.query_pairs_mut().append_pair("fields", ABOUT_FIELDS);
        self.send_json(Method::GET, url, None).await
    }

    /// Lists a single page of files via `GET /files` with minimal `fields` mask (`FM-01`, `FM-02`).
    pub async fn files_list(
        &self,
        params: &ListFilesParams,
    ) -> Result<FileListPage, DriveApiError> {
        let mut url = self.endpoints.api_url("files")?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("fields", FILE_LIST_FIELDS);
            if let Some(ref q) = params.query
                && !q.trim().is_empty()
            {
                qp.append_pair("q", q);
            }
            if let Some(page_size) = params.page_size {
                qp.append_pair("pageSize", &page_size.clamp(1, 1000).to_string());
            }
            if let Some(ref token) = params.page_token {
                qp.append_pair("pageToken", token);
            }
            if let Some(ref order_by) = params.order_by {
                qp.append_pair("orderBy", order_by);
            }
            if params.supports_all_drives {
                qp.append_pair("supportsAllDrives", "true");
            }
            if params.include_items_from_all_drives {
                qp.append_pair("includeItemsFromAllDrives", "true");
            }
            if let Some(ref drive_id) = params.drive_id {
                qp.append_pair("driveId", drive_id);
                qp.append_pair("corpora", params.corpora.as_deref().unwrap_or("drive"));
            } else if let Some(ref corpora) = params.corpora {
                qp.append_pair("corpora", corpora);
            }
        }
        self.send_json(Method::GET, url, None).await
    }

    /// Follows `nextPageToken` pagination until all matching items are collected or `max_items`
    /// is reached.
    pub async fn files_list_all(
        &self,
        base_params: &ListFilesParams,
        max_items: Option<usize>,
    ) -> Result<Vec<DriveFile>, DriveApiError> {
        let mut all = Vec::new();
        let mut params = base_params.clone();
        let mut seen_tokens: HashSet<String> = HashSet::new();

        loop {
            let page = self.files_list(&params).await?;
            all.extend(page.files);
            if let Some(cap) = max_items
                && all.len() >= cap
            {
                all.truncate(cap);
                break;
            }
            match page.next_page_token {
                Some(tok) if !tok.is_empty() && seen_tokens.insert(tok.clone()) => {
                    params.page_token = Some(tok);
                }
                _ => break,
            }
        }

        Ok(all)
    }

    /// Searches non-trashed files across My Drive and Shared Drives by filename substring (`FM-02`).
    pub async fn search_files(
        &self,
        query_text: &str,
        max_items: Option<usize>,
    ) -> Result<Vec<DriveFile>, DriveApiError> {
        let q = DriveQuery::new()
            .trashed(false)
            .name_contains(query_text.trim())
            .build();
        let mut params = ListFilesParams::all_drives();
        params.query = Some(q);
        params.page_size = Some(100);
        self.files_list_all(&params, max_items).await
    }

    /// Fetches metadata for a single file via `GET /files/{fileId}`.
    pub async fn files_get(&self, file_id: &str) -> Result<DriveFile, DriveApiError> {
        let validated = FileId::new(file_id)?;
        let mut url = self
            .endpoints
            .api_url(&format!("files/{}", validated.as_str()))?;
        url.query_pairs_mut()
            .append_pair("supportsAllDrives", "true")
            .append_pair("fields", FILE_FIELDS);
        self.send_json(Method::GET, url, None).await
    }

    /// Creates a folder or metadata-only file via `POST /files` (`FM-04`).
    pub async fn files_create(&self, req: &CreateFileRequest) -> Result<DriveFile, DriveApiError> {
        let mut url = self.endpoints.api_url("files")?;
        url.query_pairs_mut()
            .append_pair("supportsAllDrives", "true")
            .append_pair("fields", FILE_FIELDS);
        let body = serde_json::to_vec(req).map_err(|e| DriveApiError::Decode(e.to_string()))?;
        self.send_json(Method::POST, url, Some(body)).await
    }

    /// Convenience helper to create a Drive folder under `parent_id` (`FM-04`).
    pub async fn create_folder(
        &self,
        name: impl Into<String>,
        parent_id: Option<String>,
    ) -> Result<DriveFile, DriveApiError> {
        self.files_create(&CreateFileRequest::folder(name, parent_id))
            .await
    }

    /// Basic single-file multipart upload (`FM-05`; foundation expanded with resumable chunked
    /// sessions in Stage 04).
    pub async fn files_upload_multipart(
        &self,
        name: &str,
        parent_id: Option<&str>,
        mime_type: &str,
        content: &[u8],
    ) -> Result<DriveFile, DriveApiError> {
        let mut url = self.endpoints.upload_url("files")?;
        url.query_pairs_mut()
            .append_pair("uploadType", "multipart")
            .append_pair("supportsAllDrives", "true")
            .append_pair("fields", FILE_FIELDS);

        let meta = CreateFileRequest {
            name: name.to_owned(),
            mime_type: mime_type.to_owned(),
            parents: parent_id.map(|p| vec![p.to_owned()]).unwrap_or_default(),
        };
        let meta_json =
            serde_json::to_vec(&meta).map_err(|e| DriveApiError::Decode(e.to_string()))?;

        let boundary = format!("gdrive_linux_mp_{}", uuid::Uuid::new_v4().simple());
        let mut body = Vec::with_capacity(meta_json.len() + content.len() + 256);
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Type: application/json; charset=UTF-8\r\n\r\n");
        body.extend_from_slice(&meta_json);
        body.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
        body.extend_from_slice(format!("Content-Type: {mime_type}\r\n\r\n").as_bytes());
        body.extend_from_slice(content);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let content_type = format!("multipart/related; boundary={boundary}");
        self.send_json_with_content_type(Method::POST, url, Some(body), &content_type)
            .await
    }

    /// Updates metadata (rename, move, star, trash, restore) via `PATCH /files/{fileId}`.
    pub async fn files_update(
        &self,
        file_id: &str,
        req: &UpdateFileRequest,
    ) -> Result<DriveFile, DriveApiError> {
        let validated = FileId::new(file_id)?;
        let mut url = self
            .endpoints
            .api_url(&format!("files/{}", validated.as_str()))?;
        {
            let mut qp = url.query_pairs_mut();
            qp.append_pair("supportsAllDrives", "true");
            qp.append_pair("fields", FILE_FIELDS);
            if !req.add_parents.is_empty() {
                qp.append_pair("addParents", &req.add_parents.join(","));
            }
            if !req.remove_parents.is_empty() {
                qp.append_pair("removeParents", &req.remove_parents.join(","));
            }
        }
        let body = serde_json::to_vec(req).map_err(|e| DriveApiError::Decode(e.to_string()))?;
        self.send_json(Method::PATCH, url, Some(body)).await
    }

    /// Renames a file or folder (`FM-04`).
    pub async fn rename_file(
        &self,
        file_id: &str,
        new_name: impl Into<String>,
    ) -> Result<DriveFile, DriveApiError> {
        self.files_update(
            file_id,
            &UpdateFileRequest {
                name: Some(new_name.into()),
                ..UpdateFileRequest::default()
            },
        )
        .await
    }

    /// Moves a file or folder from `remove_parents` into `target_parent_id` (`FM-04`).
    pub async fn move_file(
        &self,
        file_id: &str,
        remove_parents: Vec<String>,
        target_parent_id: impl Into<String>,
    ) -> Result<DriveFile, DriveApiError> {
        self.files_update(
            file_id,
            &UpdateFileRequest {
                add_parents: vec![target_parent_id.into()],
                remove_parents,
                ..UpdateFileRequest::default()
            },
        )
        .await
    }

    /// Toggles the starred state of a file or folder (`FM-08`).
    pub async fn set_starred(
        &self,
        file_id: &str,
        starred: bool,
    ) -> Result<DriveFile, DriveApiError> {
        self.files_update(
            file_id,
            &UpdateFileRequest {
                starred: Some(starred),
                ..UpdateFileRequest::default()
            },
        )
        .await
    }

    /// Moves a file or folder to Trash (`trashed=true`) — the mandatory safe default for all
    /// deletions (`FM-06`, `AGENTS.md` §3.10).
    pub async fn trash_file(&self, file_id: &str) -> Result<DriveFile, DriveApiError> {
        self.files_update(
            file_id,
            &UpdateFileRequest {
                trashed: Some(true),
                ..UpdateFileRequest::default()
            },
        )
        .await
    }

    /// Restores a trashed file or folder (`trashed=false`, `FM-06`).
    pub async fn restore_file(&self, file_id: &str) -> Result<DriveFile, DriveApiError> {
        self.files_update(
            file_id,
            &UpdateFileRequest {
                trashed: Some(false),
                ..UpdateFileRequest::default()
            },
        )
        .await
    }

    /// Copies a file via `POST /files/{fileId}/copy` (`FM-04`).
    pub async fn files_copy(
        &self,
        file_id: &str,
        req: &CopyFileRequest,
    ) -> Result<DriveFile, DriveApiError> {
        let validated = FileId::new(file_id)?;
        let mut url = self
            .endpoints
            .api_url(&format!("files/{}/copy", validated.as_str()))?;
        url.query_pairs_mut()
            .append_pair("supportsAllDrives", "true")
            .append_pair("fields", FILE_FIELDS);
        let body = serde_json::to_vec(req).map_err(|e| DriveApiError::Decode(e.to_string()))?;
        self.send_json(Method::POST, url, Some(body)).await
    }

    /// Permanently deletes a file via `DELETE /files/{fileId}`.
    ///
    /// Strictly gated behind [`PermanentDeleteConfirmation`] and reserved exclusively for explicit
    /// confirmed Trash deletion (`FM-06`, `AGENTS.md` §3.10).
    pub async fn files_delete_permanent(
        &self,
        file_id: &str,
        confirmation: PermanentDeleteConfirmation,
    ) -> Result<(), DriveApiError> {
        if !confirmation.is_confirmed() {
            return Err(DriveApiError::CapabilityDenied(
                "permanent files.delete requires explicit Trash confirmation".to_owned(),
            ));
        }
        let validated = FileId::new(file_id)?;
        let mut url = self
            .endpoints
            .api_url(&format!("files/{}", validated.as_str()))?;
        url.query_pairs_mut()
            .append_pair("supportsAllDrives", "true");
        self.send_empty(Method::DELETE, url).await
    }

    /// Resolves a Drive shortcut chain while enforcing an ancestor `file_id` cycle guard (`T-D02`)
    /// and surfacing dangling shortcut targets explicitly.
    pub async fn resolve_shortcut_chain(
        &self,
        start_file_id: &str,
        max_hops: usize,
    ) -> Result<DriveFile, DriveApiError> {
        let mut visited: HashSet<String> = HashSet::new();
        let mut chain: Vec<String> = Vec::new();
        let mut current_id = FileId::new(start_file_id)?.to_string();

        for _ in 0..=max_hops {
            if !visited.insert(current_id.clone()) {
                chain.push(current_id);
                return Err(DriveApiError::ShortcutCycle { chain });
            }
            chain.push(current_id.clone());

            let node = self.files_get(&current_id).await?;
            if !node.is_shortcut() {
                return Ok(node);
            }

            let Some(details) = node.shortcut_details else {
                return Err(DriveApiError::DanglingShortcut {
                    shortcut_id: current_id,
                    target_id: "<missing>".to_owned(),
                });
            };

            let target_id = details.target_id;
            if visited.contains(&target_id) {
                chain.push(target_id);
                return Err(DriveApiError::ShortcutCycle { chain });
            }

            match self.files_get(&target_id).await {
                Ok(target_node) => {
                    if !target_node.is_shortcut() {
                        return Ok(target_node);
                    }
                    current_id = target_id;
                }
                Err(err) if err.is_not_found() => {
                    return Err(DriveApiError::DanglingShortcut {
                        shortcut_id: current_id,
                        target_id,
                    });
                }
                Err(err) => return Err(err),
            }
        }

        Err(DriveApiError::ShortcutCycle { chain })
    }

    pub(crate) async fn send_json<T: DeserializeOwned>(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
    ) -> Result<T, DriveApiError> {
        self.send_json_with_content_type(method, url, body, "application/json; charset=utf-8")
            .await
    }

    pub(crate) async fn send_json_with_content_type<T: DeserializeOwned>(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
        content_type: &str,
    ) -> Result<T, DriveApiError> {
        let resp = self
            .send_authenticated(method, url, body, Some(content_type))
            .await?;
        let bytes = resp
            .bytes()
            .await
            .map_err(|err| DriveApiError::Http(err.to_string()))?;
        serde_json::from_slice(&bytes).map_err(|err| DriveApiError::Decode(err.to_string()))
    }

    pub(crate) async fn send_empty(&self, method: Method, url: Url) -> Result<(), DriveApiError> {
        let _ = self.send_authenticated(method, url, None, None).await?;
        Ok(())
    }

    pub(crate) async fn send_authenticated(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
        content_type: Option<&str>,
    ) -> Result<reqwest::Response, DriveApiError> {
        let validated_url = self.endpoints.validate_outbound_url(url.as_str())?;
        let mut token = self.token_provider.access_token().await?;

        for attempt in 0..2 {
            tracing::trace!(
                method = %method,
                path = validated_url.path(),
                attempt,
                "sending Drive API v3 request"
            );

            let mut builder = self
                .http
                .request(method.clone(), validated_url.clone())
                .header(AUTHORIZATION, format!("Bearer {}", token.expose_secret()));

            if let Some(ct) = content_type {
                builder = builder.header(CONTENT_TYPE, ct);
            }
            if let Some(ref payload) = body {
                builder = builder.body(payload.clone());
            }

            let resp = builder
                .send()
                .await
                .map_err(|err| DriveApiError::Http(err.to_string()))?;

            if resp.status().as_u16() == 401 && attempt == 0 {
                tracing::debug!(
                    path = validated_url.path(),
                    "Drive API returned 401; triggering serialized token refresh"
                );
                token = self.token_provider.on_unauthorized(&token).await?;
                continue;
            }

            if resp.status().is_success() {
                return Ok(resp);
            }

            return Err(decode_api_error(resp).await);
        }

        Err(DriveApiError::Http(
            "exhausted authentication retries for Drive API request".to_owned(),
        ))
    }
}

pub(crate) async fn decode_api_error(resp: reqwest::Response) -> DriveApiError {
    let status = resp.status().as_u16();
    let retry_after_secs = resp
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    let body = resp.bytes().await.unwrap_or_default();

    if let Ok(env) = serde_json::from_slice::<GoogleErrorEnvelope>(&body) {
        let reason = env
            .error
            .errors
            .first()
            .map(|e| e.reason.clone())
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| format!("http_{status}"));
        return DriveApiError::Api {
            status,
            reason,
            message: env.error.message,
            retry_after_secs,
        };
    }

    DriveApiError::Api {
        status,
        reason: format!("http_{status}"),
        message: String::from_utf8_lossy(&body).chars().take(256).collect(),
        retry_after_secs,
    }
}
