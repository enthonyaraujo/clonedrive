use clonedrive_auth::AuthError;
use clonedrive_core::CoreError;
use serde::Deserialize;
use thiserror::Error;

/// Structured Google API v3 JSON error envelope.
#[derive(Debug, Clone, Deserialize)]
pub struct GoogleErrorEnvelope {
    pub error: GoogleErrorBody,
}

/// Inner `error` object returned by Google Drive API v3.
#[derive(Debug, Clone, Deserialize)]
pub struct GoogleErrorBody {
    pub code: u16,
    pub message: String,
    #[serde(default)]
    pub errors: Vec<GoogleErrorDetail>,
}

/// Individual reason entry inside Google API v3 `error.errors[]`.
#[derive(Debug, Clone, Deserialize)]
pub struct GoogleErrorDetail {
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub message: String,
}

/// Errors surfaced by the Google Drive API v3 client (`crates/drive-api`).
#[derive(Debug, Error)]
pub enum DriveApiError {
    #[error("insecure or invalid Drive endpoint: {0}")]
    InsecureEndpoint(String),

    #[error("authentication error: {0}")]
    Auth(#[from] AuthError),

    #[error("core validation error: {0}")]
    Core(#[from] CoreError),

    #[error("HTTP transport error: {0}")]
    Http(String),

    #[error("failed to decode Drive API JSON payload: {0}")]
    Decode(String),

    #[error("Drive API returned HTTP {status} ({reason}): {message}")]
    Api {
        status: u16,
        reason: String,
        message: String,
        retry_after_secs: Option<u64>,
    },

    #[error("shortcut cycle detected along file_id chain: {chain:?}")]
    ShortcutCycle { chain: Vec<String> },

    #[error("shortcut '{shortcut_id}' points to missing or inaccessible target '{target_id}'")]
    DanglingShortcut {
        shortcut_id: String,
        target_id: String,
    },

    #[error("permission denied: {0}")]
    CapabilityDenied(String),

    #[error("explicit user consent required to download malware-flagged file '{file_id}'")]
    AbuseConsentRequired { file_id: String },

    #[error("Workspace export exceeded safe streaming cap ({max_bytes} bytes)")]
    ExportSizeCapExceeded { max_bytes: u64 },

    #[error("Workspace export unavailable via API ({reason}); open in browser instead")]
    ExportRequiresBrowserFallback {
        web_view_link: Option<String>,
        reason: String,
    },

    #[error("browser launch failed: {0}")]
    BrowserLaunch(String),

    #[error("local I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl DriveApiError {
    /// Extracts an API error reason code when available (e.g. `exportSizeLimitExceeded`).
    pub fn api_reason(&self) -> Option<&str> {
        match self {
            Self::Api { reason, .. } => Some(reason.as_str()),
            _ => None,
        }
    }

    /// Returns `true` when the error represents an HTTP `404 Not Found`.
    pub const fn is_not_found(&self) -> bool {
        matches!(self, Self::Api { status: 404, .. })
    }
}
