use thiserror::Error;

/// Typed errors surfaced by the authentication subsystem (`crates/auth`).
#[derive(Debug, Error)]
pub enum AuthError {
    /// Invalid OAuth client or endpoint configuration.
    #[error("invalid OAuth configuration: {0}")]
    InvalidConfig(String),

    /// Google's Desktop OAuth token endpoint rejected the exchange/refresh because no
    /// `client_secret` was supplied.
    #[error(
        "Google's Desktop OAuth endpoint requires a client_secret for token exchange and refresh. Enter your Google Cloud Desktop Client Secret in BYOC / Personal Mode."
    )]
    MissingDesktopClientSecret,

    /// Endpoint or redirect URL violated mandatory HTTPS / allowlist policy (`T-S03`, `T-E03`).
    #[error("insecure or disallowed OAuth URL: {0}")]
    InsecureEndpoint(String),

    /// OAuth `state` parameter failed constant-time CSRF verification (`T-S01`).
    #[error("OAuth state verification failed (possible CSRF mismatch)")]
    InvalidState,

    /// Loopback server timed out before receiving a valid authorization callback.
    #[error("timed out waiting for browser OAuth callback after {timeout_secs}s")]
    CallbackTimeout {
        /// Configured wait timeout in seconds.
        timeout_secs: u64,
    },

    /// User denied consent or Google returned an OAuth error in the callback.
    #[error("OAuth authorization denied or failed: {error}")]
    CallbackDenied {
        /// RFC 6749 error code returned in callback.
        error: String,
        /// Optional human-readable error description (non-secret).
        description: Option<String>,
    },

    /// Failed to launch the system default browser for authorization.
    #[error("failed to launch system browser for OAuth login: {0}")]
    BrowserLaunch(String),

    /// Secret Service (`oo7`) is unavailable or locked; fails closed (`T-I02`).
    #[error(
        "Linux Secret Service unavailable or locked (fail-closed — refusing plaintext fallback): {0}"
    )]
    SecretServiceUnavailable(String),

    /// Refresh token was revoked or expired (e.g. Testing-mode 7-day expiry -> `invalid_grant`).
    #[error("account requires re-authentication ({reason})")]
    RefreshRevoked {
        /// Machine-readable reason (`invalid_grant`, `missing_refresh_token`, etc.).
        reason: String,
        /// Whether the account is configured in Testing/Personal mode (7-day expiry hint).
        testing_mode_hint: bool,
    },

    /// Account has no stored credentials.
    #[error("no stored credentials for account {0}")]
    NotAuthenticated(String),

    /// HTTP / TLS transport error communicating with Google OAuth endpoints.
    #[error("OAuth HTTP request failed: {0}")]
    Http(String),

    /// Unexpected or malformed OAuth server response.
    #[error("malformed OAuth protocol response: {0}")]
    Protocol(String),

    /// Local I/O error (e.g. binding the `127.0.0.1` loopback listener).
    #[error("OAuth local I/O error: {0}")]
    Io(#[from] std::io::Error),
}
