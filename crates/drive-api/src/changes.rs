use crate::{DriveApiError, DriveClient, DriveFile, FILE_FIELDS};
use reqwest::Method;
use serde::Deserialize;

/// Response from `GET /drive/v3/changes/startPageToken`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartPageTokenResponse {
    pub start_page_token: String,
}

/// Single change entry returned by `GET /drive/v3/changes` (`SYNC-03`, `FM-10`).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveChange {
    #[serde(default)]
    pub kind: String,
    #[serde(default, rename = "changeType")]
    pub change_type: Option<String>,
    #[serde(default)]
    pub file_id: Option<String>,
    #[serde(default)]
    pub removed: bool,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub drive_id: Option<String>,
    #[serde(default)]
    pub file: Option<DriveFile>,
}

/// Paginated response from `GET /drive/v3/changes`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesListResponse {
    #[serde(default)]
    pub next_page_token: Option<String>,
    #[serde(default)]
    pub new_start_page_token: Option<String>,
    #[serde(default)]
    pub changes: Vec<DriveChange>,
}

/// Minimal `fields=` projection for `changes.list` (`T5.2`).
pub fn changes_list_fields() -> String {
    format!(
        "nextPageToken,newStartPageToken,changes(kind,changeType,fileId,removed,time,driveId,file({FILE_FIELDS}))"
    )
}

impl DriveClient {
    /// Fetches a fresh starting `startPageToken` for My Drive (`drive_id == None`) or a specific
    /// Shared Drive (`drive_id == Some(...)`) with `supportsAllDrives=true` (`SYNC-03`, `FM-10`).
    pub async fn changes_get_start_page_token(
        &self,
        drive_id: Option<&str>,
    ) -> Result<String, DriveApiError> {
        let mut url = self.endpoints.api_url("changes/startPageToken")?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("supportsAllDrives", "true");
            if let Some(did) = drive_id.filter(|d| !d.is_empty() && *d != "my_drive") {
                pairs.append_pair("driveId", did);
            }
        }
        let resp: StartPageTokenResponse = self.send_json(Method::GET, url, None).await?;
        Ok(resp.start_page_token)
    }

    /// Lists incremental Drive changes starting at `page_token` for My Drive (`drive_id == None`)
    /// or one Shared Drive (`drive_id == Some(...)`).
    ///
    /// Always sets `supportsAllDrives=true`, `includeItemsFromAllDrives=true`, and `includeRemoved=true`
    /// so access revocations / permanent deletes (`removed=true`) are distinguishable from Trash
    /// (`file.trashed=true`).
    pub async fn changes_list(
        &self,
        page_token: &str,
        drive_id: Option<&str>,
        page_size: u32,
    ) -> Result<ChangesListResponse, DriveApiError> {
        let mut url = self.endpoints.api_url("changes")?;
        let fields = changes_list_fields();
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("pageToken", page_token);
            pairs.append_pair("pageSize", &page_size.clamp(1, 1000).to_string());
            pairs.append_pair("supportsAllDrives", "true");
            pairs.append_pair("includeItemsFromAllDrives", "true");
            pairs.append_pair("includeRemoved", "true");
            pairs.append_pair("fields", &fields);
            if let Some(did) = drive_id.filter(|d| !d.is_empty() && *d != "my_drive") {
                pairs.append_pair("driveId", did);
                pairs.append_pair("restrictToMyDrive", "false");
            }
        }
        self.send_json(Method::GET, url, None).await
    }
}

/// Returns `true` when a Drive API error indicates an expired or invalid `changes.list` `pageToken`
/// (`410 Gone` or `400 invalidPageToken` / `Invalid Value` on `pageToken`).
pub fn is_expired_change_token_error(err: &DriveApiError) -> bool {
    match err {
        DriveApiError::Api {
            status,
            reason,
            message,
            ..
        } => {
            *status == 410
                || (*status == 400
                    && (reason.eq_ignore_ascii_case("invalidPageToken")
                        || message.to_ascii_lowercase().contains("pagetoken")
                        || message.to_ascii_lowercase().contains("page token")
                        || message.to_ascii_lowercase().contains("expired")))
        }
        _ => false,
    }
}
