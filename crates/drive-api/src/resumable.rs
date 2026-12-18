use crate::client::decode_api_error;
use crate::{CreateFileRequest, DriveApiError, DriveClient, DriveFile, FILE_FIELDS};
use clonedrive_core::FileId;
use reqwest::Method;
use reqwest::header::{
    AUTHORIZATION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, LOCATION, RANGE,
};
use secrecy::ExposeSecret;
use url::Url;

/// Result of a resumable upload chunk transmission (`XFER-02`).
#[derive(Debug, Clone)]
pub enum ResumableChunkOutcome {
    /// Server acknowledged bytes `0..next_offset` (`308 Resume Incomplete`).
    Incomplete { next_offset: u64 },
    /// Upload finalized (`200 OK` / `201 Created`) returning the committed [`DriveFile`].
    Completed(Box<DriveFile>),
    /// Upload session expired or missing (`404` / `410`) and must be re-initiated.
    SessionExpired { status: u16 },
}

/// Result of probing an existing resumable upload session (`Content-Range: bytes */<total>`).
#[derive(Debug, Clone)]
pub enum ResumableProbeOutcome {
    /// Server is ready to resume from `next_offset` (0 if no bytes received yet).
    ResumeFrom { next_offset: u64 },
    /// Server already committed the upload (`200 OK`).
    AlreadyCompleted(Box<DriveFile>),
    /// Session expired (`404` / `410`) and must be restarted from offset 0.
    SessionExpired { status: u16 },
}

impl DriveClient {
    /// Initiates a Google Drive Resumable Upload session (`uploadType=resumable`) and returns
    /// the validated session `Location` URI (`XFER-02`).
    pub async fn initiate_resumable_upload(
        &self,
        name: &str,
        parent_id: Option<&str>,
        mime_type: &str,
        existing_file_id: Option<&str>,
        total_bytes: u64,
    ) -> Result<Url, DriveApiError> {
        let (method, mut url) = if let Some(fid) = existing_file_id.filter(|s| !s.is_empty()) {
            let validated = FileId::new(fid)?;
            (
                Method::PATCH,
                self.endpoints
                    .upload_url(&format!("files/{}", validated.as_str()))?,
            )
        } else {
            (Method::POST, self.endpoints.upload_url("files")?)
        };

        url.query_pairs_mut()
            .append_pair("uploadType", "resumable")
            .append_pair("supportsAllDrives", "true")
            .append_pair("fields", FILE_FIELDS);

        let meta = CreateFileRequest {
            name: name.to_owned(),
            mime_type: mime_type.to_owned(),
            parents: parent_id.map(|p| vec![p.to_owned()]).unwrap_or_default(),
        };
        let body = serde_json::to_vec(&meta).map_err(|e| DriveApiError::Decode(e.to_string()))?;

        let validated_url = self.endpoints.validate_outbound_url(url.as_str())?;
        let mut token = self.token_provider.access_token().await?;

        for attempt in 0..2 {
            let resp = self
                .http
                .request(method.clone(), validated_url.clone())
                .header(AUTHORIZATION, format!("Bearer {}", token.expose_secret()))
                .header(CONTENT_TYPE, "application/json; charset=UTF-8")
                .header("X-Upload-Content-Type", mime_type)
                .header("X-Upload-Content-Length", total_bytes.to_string())
                .body(body.clone())
                .send()
                .await
                .map_err(|err| DriveApiError::Http(err.to_string()))?;

            if resp.status().as_u16() == 401 && attempt == 0 {
                token = self.token_provider.on_unauthorized(&token).await?;
                continue;
            }

            if !resp.status().is_success() {
                return Err(decode_api_error(resp).await);
            }

            let location = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    DriveApiError::Decode(
                        "Drive resumable upload init response missing Location header".to_owned(),
                    )
                })?;

            return self.endpoints.validate_outbound_url(location);
        }

        Err(DriveApiError::Http(
            "exhausted auth retries initiating resumable upload".to_owned(),
        ))
    }

    /// Probes the committed byte offset of an active resumable upload session using
    /// `PUT <session_uri>` with `Content-Length: 0` and `Content-Range: bytes */<total>` (`TS-06`).
    pub async fn probe_resumable_upload(
        &self,
        session_uri: &str,
        total_bytes: u64,
    ) -> Result<ResumableProbeOutcome, DriveApiError> {
        let url = self.endpoints.validate_outbound_url(session_uri)?;
        let content_range = if total_bytes == 0 {
            "bytes */0".to_owned()
        } else {
            format!("bytes */{total_bytes}")
        };

        let mut token = self.token_provider.access_token().await?;
        for attempt in 0..2 {
            let resp = self
                .http
                .put(url.clone())
                .header(AUTHORIZATION, format!("Bearer {}", token.expose_secret()))
                .header(CONTENT_LENGTH, "0")
                .header(CONTENT_RANGE, &content_range)
                .send()
                .await
                .map_err(|err| DriveApiError::Http(err.to_string()))?;

            let status = resp.status().as_u16();
            if status == 401 && attempt == 0 {
                token = self.token_provider.on_unauthorized(&token).await?;
                continue;
            }
            if status == 308 {
                let next_offset = resp
                    .headers()
                    .get(RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_committed_range_next_offset)
                    .unwrap_or(0);
                return Ok(ResumableProbeOutcome::ResumeFrom { next_offset });
            }
            if status == 404 || status == 410 {
                return Ok(ResumableProbeOutcome::SessionExpired { status });
            }
            if resp.status().is_success() {
                let bytes = resp
                    .bytes()
                    .await
                    .map_err(|err| DriveApiError::Http(err.to_string()))?;
                let file: DriveFile = serde_json::from_slice(&bytes)
                    .map_err(|err| DriveApiError::Decode(err.to_string()))?;
                return Ok(ResumableProbeOutcome::AlreadyCompleted(Box::new(file)));
            }
            return Err(decode_api_error(resp).await);
        }

        Err(DriveApiError::Http(
            "exhausted auth retries probing resumable upload".to_owned(),
        ))
    }

    /// Uploads a single chunk (`start..start + chunk.len()`) to a resumable session URI (`XFER-02`).
    ///
    /// Non-final chunks MUST be multiples of 256 KiB. Zero-byte files send `Content-Range: bytes */0`.
    pub async fn upload_resumable_chunk(
        &self,
        session_uri: &str,
        start: u64,
        total_bytes: u64,
        mime_type: &str,
        chunk: Vec<u8>,
    ) -> Result<ResumableChunkOutcome, DriveApiError> {
        let url = self.endpoints.validate_outbound_url(session_uri)?;
        let content_range = if total_bytes == 0 && chunk.is_empty() {
            "bytes */0".to_owned()
        } else {
            let end = start + (chunk.len() as u64).saturating_sub(1);
            format!("bytes {start}-{end}/{total_bytes}")
        };

        let mut token = self.token_provider.access_token().await?;
        for attempt in 0..2 {
            let resp = self
                .http
                .put(url.clone())
                .header(AUTHORIZATION, format!("Bearer {}", token.expose_secret()))
                .header(CONTENT_TYPE, mime_type)
                .header(CONTENT_LENGTH, chunk.len().to_string())
                .header(CONTENT_RANGE, &content_range)
                .body(chunk.clone())
                .send()
                .await
                .map_err(|err| DriveApiError::Http(err.to_string()))?;

            let status = resp.status().as_u16();
            if status == 401 && attempt == 0 {
                token = self.token_provider.on_unauthorized(&token).await?;
                continue;
            }
            if status == 308 {
                let next_offset = resp
                    .headers()
                    .get(RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_committed_range_next_offset)
                    .unwrap_or(start + chunk.len() as u64);
                return Ok(ResumableChunkOutcome::Incomplete { next_offset });
            }
            if status == 404 || status == 410 {
                return Ok(ResumableChunkOutcome::SessionExpired { status });
            }
            if resp.status().is_success() {
                let bytes = resp
                    .bytes()
                    .await
                    .map_err(|err| DriveApiError::Http(err.to_string()))?;
                let file: DriveFile = serde_json::from_slice(&bytes)
                    .map_err(|err| DriveApiError::Decode(err.to_string()))?;
                return Ok(ResumableChunkOutcome::Completed(Box::new(file)));
            }
            return Err(decode_api_error(resp).await);
        }

        Err(DriveApiError::Http(
            "exhausted auth retries uploading resumable chunk".to_owned(),
        ))
    }

    /// Opens a streaming HTTP `Range` download response (`alt=media`, `XFER-03`, `T-I05`).
    ///
    /// Never buffers the response in RAM; callers stream chunks directly via `resp.chunk().await`.
    pub async fn open_range_download_stream(
        &self,
        file_id: &str,
        start_offset: u64,
        acknowledge_abuse: bool,
    ) -> Result<reqwest::Response, DriveApiError> {
        self.open_media_range(file_id, start_offset, None, acknowledge_abuse)
            .await
    }

    /// A server ignoring Range must never cause a full-file allocation or an
    /// out-of-order append. None requests fallback to a normal streaming GET.
    pub async fn download_segment(
        &self,
        file_id: &str,
        start: u64,
        end: u64,
        total: u64,
        consent: bool,
    ) -> Result<Option<Vec<u8>>, DriveApiError> {
        if end < start || end >= total || end - start >= 8 * 1024 * 1024 {
            return Err(DriveApiError::Http("invalid segment bounds".into()));
        }
        let mut response = self
            .open_media_range(file_id, start, Some(end), consent)
            .await?;
        let expected = format!("bytes {start}-{end}/{total}");
        let length = end - start + 1;
        if response.status() != reqwest::StatusCode::PARTIAL_CONTENT
            || response
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                != Some(expected.as_str())
            || response.content_length().is_some_and(|n| n != length)
        {
            return Ok(None);
        }
        let mut data = Vec::with_capacity(usize::try_from(length).unwrap_or_default());
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| DriveApiError::Http(e.to_string()))?
        {
            if data.len() + chunk.len() > data.capacity() {
                return Ok(None);
            }
            data.extend_from_slice(&chunk);
        }
        Ok((data.len() as u64 == length).then_some(data))
    }

    async fn open_media_range(
        &self,
        file_id: &str,
        start_offset: u64,
        end: Option<u64>,
        acknowledge_abuse: bool,
    ) -> Result<reqwest::Response, DriveApiError> {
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

        let validated_url = self.endpoints.validate_outbound_url(url.as_str())?;
        let mut token = self.token_provider.access_token().await?;

        for attempt in 0..2 {
            let mut req = self
                .http
                .get(validated_url.clone())
                .header(reqwest::header::ACCEPT_ENCODING, "identity")
                .header(AUTHORIZATION, format!("Bearer {}", token.expose_secret()));
            if let Some(end) = end {
                req = req.header(RANGE, format!("bytes={start_offset}-{end}"));
            } else if start_offset > 0 {
                req = req.header(RANGE, format!("bytes={start_offset}-"));
            }

            let resp = req
                .send()
                .await
                .map_err(|err| DriveApiError::Http(err.to_string()))?;

            if resp.status().as_u16() == 401 && attempt == 0 {
                token = self.token_provider.on_unauthorized(&token).await?;
                continue;
            }
            if resp.status().is_success() {
                return Ok(resp);
            }

            let err = decode_api_error(resp).await;
            if let DriveApiError::Api {
                status: 403,
                ref reason,
                ..
            } = err
                && reason == "cannotDownloadAbusiveFile"
                && !acknowledge_abuse
            {
                return Err(DriveApiError::AbuseConsentRequired {
                    file_id: validated.to_string(),
                });
            }
            return Err(err);
        }

        Err(DriveApiError::Http(
            "exhausted auth retries opening range download".to_owned(),
        ))
    }

    /// Fetches an exact inclusive HTTP byte range (`Range: bytes={start_offset}-{end_inclusive}`)
    /// for FUSE3 on-demand sparse streaming (`VFS-03`, `T7.2`).
    ///
    /// Handles `206 Partial Content`, `200 OK` (sliced safely if a server ignores `Range`),
    /// single-flight `401` token refresh, and explicit `AbuseConsentRequired` (`T-I05`).
    pub async fn fetch_bounded_range_bytes(
        &self,
        file_id: &str,
        start_offset: u64,
        end_inclusive: u64,
        acknowledge_abuse: bool,
    ) -> Result<Vec<u8>, DriveApiError> {
        if end_inclusive < start_offset {
            return Ok(Vec::new());
        }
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

        let validated_url = self.endpoints.validate_outbound_url(url.as_str())?;
        let range_hdr = format!("bytes={start_offset}-{end_inclusive}");
        let mut token = self.token_provider.access_token().await?;

        for attempt in 0..2 {
            let resp = self
                .http
                .get(validated_url.clone())
                .header(AUTHORIZATION, format!("Bearer {}", token.expose_secret()))
                .header(RANGE, &range_hdr)
                .send()
                .await
                .map_err(|err| DriveApiError::Http(err.to_string()))?;

            let status = resp.status().as_u16();
            if status == 401 && attempt == 0 {
                token = self.token_provider.on_unauthorized(&token).await?;
                continue;
            }
            if status == 416 {
                return Ok(Vec::new());
            }
            if status == 206 {
                let bytes = resp
                    .bytes()
                    .await
                    .map_err(|err| DriveApiError::Http(err.to_string()))?;
                return Ok(bytes.to_vec());
            }
            if resp.status().is_success() {
                let bytes = resp
                    .bytes()
                    .await
                    .map_err(|err| DriveApiError::Http(err.to_string()))?;
                let s = usize::try_from(start_offset)
                    .unwrap_or(bytes.len())
                    .min(bytes.len());
                let e = usize::try_from(end_inclusive.saturating_add(1))
                    .unwrap_or(bytes.len())
                    .min(bytes.len());
                return Ok(bytes[s..e].to_vec());
            }

            let err = decode_api_error(resp).await;
            if let DriveApiError::Api {
                status: 403,
                ref reason,
                ..
            } = err
                && reason == "cannotDownloadAbusiveFile"
                && !acknowledge_abuse
            {
                return Err(DriveApiError::AbuseConsentRequired {
                    file_id: validated.to_string(),
                });
            }
            return Err(err);
        }

        Err(DriveApiError::Http(
            "exhausted auth retries fetching bounded byte range".to_owned(),
        ))
    }
}

/// Parses a `308 Resume Incomplete` header such as `Range: bytes=0-8388607` into `next_offset = 8388608`.
pub fn parse_committed_range_next_offset(range_header: &str) -> Option<u64> {
    let rest = range_header.trim().strip_prefix("bytes=")?;
    let (_start_str, end_str) = rest.split_once('-')?;
    let end = end_str.trim().parse::<u64>().ok()?;
    end.checked_add(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_308_range_next_offset() {
        assert_eq!(
            parse_committed_range_next_offset("bytes=0-262143"),
            Some(262_144)
        );
        assert_eq!(parse_committed_range_next_offset("bytes=0-0"), Some(1));
        assert_eq!(parse_committed_range_next_offset("invalid"), None);
    }
}
