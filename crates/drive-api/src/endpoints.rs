use crate::DriveApiError;
use clonedrive_auth::parse_strict_https;
use url::Url;

/// Official Google Drive API v3 REST base URL.
pub const GOOGLE_DRIVE_API_BASE_URL: &str = "https://www.googleapis.com/drive/v3";

/// Official Google Drive API v3 upload base URL.
pub const GOOGLE_DRIVE_UPLOAD_BASE_URL: &str = "https://www.googleapis.com/upload/drive/v3";

/// Validated Google Drive API v3 endpoints (`T-S03`).
///
/// Strictly enforces HTTPS (`rustls`) in production. Plain HTTP is rejected for every non-loopback
/// host and may only be constructed explicitly via [`DriveEndpoints::for_local_mock`] for
/// `127.0.0.1` / `localhost` automated test servers (`tests/fake_drive`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveEndpoints {
    api_base: Url,
    upload_base: Url,
    allow_loopback_http: bool,
}

impl DriveEndpoints {
    /// Official Google Drive API v3 production HTTPS endpoints.
    pub fn google_production() -> Self {
        Self {
            api_base: Url::parse(GOOGLE_DRIVE_API_BASE_URL).expect("valid static drive api url"),
            upload_base: Url::parse(GOOGLE_DRIVE_UPLOAD_BASE_URL)
                .expect("valid static drive upload url"),
            allow_loopback_http: false,
        }
    }

    /// Constructs custom HTTPS Drive API endpoints, rejecting any non-HTTPS URL (`T-S03`).
    pub fn custom_https(api_base: &str, upload_base: &str) -> Result<Self, DriveApiError> {
        let api_base = parse_strict_https(api_base)
            .map_err(|err| DriveApiError::InsecureEndpoint(err.to_string()))?;
        let upload_base = parse_strict_https(upload_base)
            .map_err(|err| DriveApiError::InsecureEndpoint(err.to_string()))?;
        Ok(Self {
            api_base,
            upload_base,
            allow_loopback_http: false,
        })
    }

    /// Constructs loopback-only `http://127.0.0.1:<port>` endpoints strictly for `tests/fake_drive`.
    pub fn for_local_mock(base_url: &str) -> Result<Self, DriveApiError> {
        let parsed = Url::parse(base_url).map_err(|err| {
            DriveApiError::InsecureEndpoint(format!("invalid mock base URL: {err}"))
        })?;
        let is_loopback = matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"));
        if !is_loopback {
            return Err(DriveApiError::InsecureEndpoint(
                "non-HTTPS Drive endpoints are strictly limited to 127.0.0.1/localhost mock servers"
                    .to_owned(),
            ));
        }

        let api_base = parsed
            .join("/drive/v3")
            .map_err(|err| DriveApiError::InsecureEndpoint(err.to_string()))?;
        let upload_base = parsed
            .join("/upload/drive/v3")
            .map_err(|err| DriveApiError::InsecureEndpoint(err.to_string()))?;
        Ok(Self {
            api_base,
            upload_base,
            allow_loopback_http: true,
        })
    }

    /// Returns the base Drive REST API URL (`.../drive/v3`).
    pub const fn api_base(&self) -> &Url {
        &self.api_base
    }

    /// Returns the base Drive upload URL (`.../upload/drive/v3`).
    pub const fn upload_base(&self) -> &Url {
        &self.upload_base
    }

    /// Returns `true` only when explicitly bound to a local loopback mock server.
    pub const fn allows_loopback_http(&self) -> bool {
        self.allow_loopback_http
    }

    /// Builds a validated REST URL under `api_base` by appending `relative_path` (without leading `/`).
    pub fn api_url(&self, relative_path: &str) -> Result<Url, DriveApiError> {
        let base = self.api_base.as_str().trim_end_matches('/');
        let rel = relative_path.trim_start_matches('/');
        let joined = format!("{base}/{rel}");
        self.validate_outbound_url(&joined)
    }

    /// Builds a validated upload URL under `upload_base` by appending `relative_path`.
    pub fn upload_url(&self, relative_path: &str) -> Result<Url, DriveApiError> {
        let base = self.upload_base.as_str().trim_end_matches('/');
        let rel = relative_path.trim_start_matches('/');
        let joined = format!("{base}/{rel}");
        self.validate_outbound_url(&joined)
    }

    /// Validates an arbitrary outbound API/export/thumbnail URL against HTTPS policy (`T-S03`).
    pub fn validate_outbound_url(&self, raw: &str) -> Result<Url, DriveApiError> {
        let parsed = Url::parse(raw)
            .map_err(|err| DriveApiError::InsecureEndpoint(format!("invalid URL: {err}")))?;

        if parsed.scheme() == "https" {
            if parsed.host_str().is_none()
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err(DriveApiError::InsecureEndpoint(
                    "URL must have a valid host and zero embedded credentials".to_owned(),
                ));
            }
            return Ok(parsed);
        }

        if self.allow_loopback_http
            && parsed.scheme() == "http"
            && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"))
        {
            return Ok(parsed);
        }

        Err(DriveApiError::InsecureEndpoint(format!(
            "refusing non-HTTPS Drive API URL scheme '{}'",
            parsed.scheme()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_https_endpoints_outside_loopback_mock() {
        assert!(
            DriveEndpoints::custom_https(
                "http://www.googleapis.com/drive/v3",
                "https://www.googleapis.com/upload/drive/v3"
            )
            .is_err()
        );
        assert!(DriveEndpoints::for_local_mock("http://evil.example.com").is_err());

        let prod = DriveEndpoints::google_production();
        assert!(
            prod.validate_outbound_url("http://www.googleapis.com/drive/v3/files")
                .is_err()
        );
        assert!(
            prod.validate_outbound_url("https://www.googleapis.com/drive/v3/files")
                .is_ok()
        );
    }
}
