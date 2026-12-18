use crate::AuthError;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use std::fmt;
use url::Url;

/// Official Google OAuth 2.0 authorization endpoint.
pub const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";

/// Official Google OAuth 2.0 token exchange & refresh endpoint.
pub const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

/// Official Google OAuth 2.0 token revocation endpoint.
pub const GOOGLE_REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";

/// Official Google `OpenID` Connect userinfo endpoint (provides immutable `sub` & email).
pub const GOOGLE_USERINFO_URL: &str = "https://openidconnect.googleapis.com/v1/userinfo";

/// Documented refresh-token expiry window (days) for External Google Cloud apps in `Testing` status.
pub const TESTING_MODE_REFRESH_EXPIRY_DAYS: u8 = 7;

/// Minimal OAuth scopes required for full Google Drive sync/browsing + immutable account identity
/// (`sub`, `email`, `profile`).
pub const DEFAULT_DRIVE_SCOPES: &[&str] = &[
    "https://www.googleapis.com/auth/drive",
    "openid",
    "email",
    "profile",
];

/// User-supplied credential ownership mode (`AUTH-01`).
///
/// `CloneDrive` does not bundle OAuth Client IDs or secrets; each user provides their own
/// Google Cloud Desktop OAuth client (Personal/Testing Mode or BYOC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMode {
    /// User's own personal Google Cloud project in `Testing` status.
    ///
    /// Refresh tokens typically expire after 7 days unless the project is an Internal Workspace app
    /// or published to Production.
    PersonalTesting,
    /// User-supplied Bring Your Own Credentials (BYOC) Google Cloud Desktop OAuth client.
    Byoc,
}

impl AuthMode {
    /// Canonical string identifier matching `accounts.sqlite` `auth_mode` column and IPC DTOs.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PersonalTesting => "personal_testing",
            Self::Byoc => "byoc",
        }
    }

    /// Parses an `AuthMode` from CLI, IPC, or SQLite representation.
    pub fn parse(raw: &str) -> Result<Self, AuthError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "personal" | "testing" | "personal_testing" | "personal-testing" => {
                Ok(Self::PersonalTesting)
            }
            "byoc" => Ok(Self::Byoc),
            other => Err(AuthError::InvalidConfig(format!(
                "unsupported auth_mode '{other}' (expected 'byoc' or 'personal_testing')"
            ))),
        }
    }

    /// Returns `true` if Testing-mode 7-day refresh-token expiry guidance should be surfaced.
    pub const fn has_testing_expiry_caveat(self) -> bool {
        matches!(self, Self::PersonalTesting)
    }

    /// Transparent user-facing caveat explaining Google's 7-day Testing-mode refresh expiration.
    pub const fn testing_mode_caveat_en() -> &'static str {
        "Google Cloud projects in 'Testing' publishing status expire refresh tokens after 7 days. Re-signing in preserves all local files and sync state."
    }

    /// Brazilian Portuguese equivalent of the Testing-mode 7-day caveat.
    pub const fn testing_mode_caveat_pt_br() -> &'static str {
        "Projetos Google Cloud em status 'Testing' expiram tokens de atualização após 7 dias. Fazer login novamente preserva todos os arquivos locais e o estado de sincronização."
    }
}

/// OAuth 2.0 endpoint URLs (strictly HTTPS in production; localhost HTTP allowed only via
/// explicit loopback test helper).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuthEndpoints {
    pub auth_url: Url,
    pub token_url: Url,
    pub revoke_url: Url,
    pub userinfo_url: Url,
    allow_loopback_http: bool,
}

impl OAuthEndpoints {
    /// Official Google OAuth 2.0 HTTPS endpoints (`T-S03`).
    pub fn google_production() -> Self {
        Self {
            auth_url: Url::parse(GOOGLE_AUTH_URL).expect("valid static auth url"),
            token_url: Url::parse(GOOGLE_TOKEN_URL).expect("valid static token url"),
            revoke_url: Url::parse(GOOGLE_REVOKE_URL).expect("valid static revoke url"),
            userinfo_url: Url::parse(GOOGLE_USERINFO_URL).expect("valid static userinfo url"),
            allow_loopback_http: false,
        }
    }

    /// Constructs custom HTTPS endpoints, strictly rejecting any non-HTTPS URL (`T-S03`).
    pub fn custom_https(
        auth_url: &str,
        token_url: &str,
        revoke_url: &str,
        userinfo_url: &str,
    ) -> Result<Self, AuthError> {
        let auth_url = parse_strict_https(auth_url)?;
        let token_url = parse_strict_https(token_url)?;
        let revoke_url = parse_strict_https(revoke_url)?;
        let userinfo_url = parse_strict_https(userinfo_url)?;
        Ok(Self {
            auth_url,
            token_url,
            revoke_url,
            userinfo_url,
            allow_loopback_http: false,
        })
    }

    /// Constructs loopback-only `http://127.0.0.1:<port>/...` endpoints strictly for automated
    /// local mock OAuth servers (`TS-10`, `TS-16`). Rejects any non-loopback host!
    pub fn for_local_mock(base_url: &str) -> Result<Self, AuthError> {
        let parsed = Url::parse(base_url)
            .map_err(|err| AuthError::InsecureEndpoint(format!("invalid mock base URL: {err}")))?;
        let is_loopback = matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"));
        if !is_loopback {
            return Err(AuthError::InsecureEndpoint(
                "non-HTTPS OAuth endpoints are strictly limited to 127.0.0.1/localhost mock servers"
                    .to_owned(),
            ));
        }

        let join = |path: &str| {
            parsed
                .join(path)
                .map_err(|err| AuthError::InsecureEndpoint(format!("invalid endpoint path: {err}")))
        };

        Ok(Self {
            auth_url: join("/o/oauth2/v2/auth")?,
            token_url: join("/token")?,
            revoke_url: join("/revoke")?,
            userinfo_url: join("/v1/userinfo")?,
            allow_loopback_http: true,
        })
    }

    /// Returns `true` only when constructed explicitly for a `127.0.0.1` mock server.
    pub const fn allows_loopback_http(&self) -> bool {
        self.allow_loopback_http
    }
}

impl Default for OAuthEndpoints {
    fn default() -> Self {
        Self::google_production()
    }
}

/// Validated OAuth 2.0 Desktop client configuration (Personal/Testing Mode or BYOC).
///
/// `client_secret` is wrapped in `SecretString` (`zeroize`) and NEVER printed in `Debug`.
#[derive(Clone)]
pub struct OAuthClientConfig {
    pub auth_mode: AuthMode,
    pub client_id: String,
    pub client_secret: Option<SecretString>,
    pub scopes: Vec<String>,
    pub endpoints: OAuthEndpoints,
}

impl fmt::Debug for OAuthClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthClientConfig")
            .field("auth_mode", &self.auth_mode)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("scopes", &self.scopes)
            .field("endpoints", &self.endpoints)
            .finish()
    }
}

impl OAuthClientConfig {
    /// Creates and validates a production Google OAuth client configuration.
    pub fn new(
        auth_mode: AuthMode,
        client_id: impl Into<String>,
        client_secret: Option<SecretString>,
    ) -> Result<Self, AuthError> {
        Self::with_endpoints(
            auth_mode,
            client_id,
            client_secret,
            OAuthEndpoints::google_production(),
        )
    }

    /// Creates and validates an OAuth client configuration with explicit endpoints.
    pub fn with_endpoints(
        auth_mode: AuthMode,
        client_id: impl Into<String>,
        client_secret: Option<SecretString>,
        endpoints: OAuthEndpoints,
    ) -> Result<Self, AuthError> {
        let client_id = client_id.into().trim().to_owned();
        if client_id.is_empty() {
            return Err(AuthError::InvalidConfig(
                "OAuth client_id must not be empty".to_owned(),
            ));
        }
        if client_id.chars().any(char::is_whitespace) || client_id.chars().any(char::is_control) {
            return Err(AuthError::InvalidConfig(
                "OAuth client_id contains invalid whitespace or control characters".to_owned(),
            ));
        }

        let client_secret = client_secret.and_then(|sec| {
            use secrecy::ExposeSecret;
            let trimmed = sec.expose_secret().trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(SecretString::from(trimmed.to_owned()))
            }
        });

        Ok(Self {
            auth_mode,
            client_id,
            client_secret,
            scopes: DEFAULT_DRIVE_SCOPES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            endpoints,
        })
    }
}

/// Parses a URL and rejects anything other than strict `https://` (`T-S03`).
pub fn parse_strict_https(raw: &str) -> Result<Url, AuthError> {
    let url = Url::parse(raw)
        .map_err(|err| AuthError::InsecureEndpoint(format!("invalid URL '{raw}': {err}")))?;
    if url.scheme() != "https" {
        return Err(AuthError::InsecureEndpoint(format!(
            "OAuth endpoint must use strict https:// (got '{}://')",
            url.scheme()
        )));
    }
    if url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err(AuthError::InsecureEndpoint(
            "OAuth endpoint must specify a host with zero embedded credentials".to_owned(),
        ));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_https_rejects_plaintext_http_urls() {
        assert!(
            OAuthEndpoints::custom_https(
                "http://accounts.google.com/o/oauth2/v2/auth",
                GOOGLE_TOKEN_URL,
                GOOGLE_REVOKE_URL,
                GOOGLE_USERINFO_URL,
            )
            .is_err()
        );
        assert!(OAuthEndpoints::for_local_mock("http://evil.example.com").is_err());
        assert!(OAuthEndpoints::for_local_mock("http://127.0.0.1:9999").is_ok());
    }

    #[test]
    fn debug_output_never_prints_client_secret() {
        let cfg = OAuthClientConfig::new(
            AuthMode::Byoc,
            "123456.apps.googleusercontent.com",
            Some(SecretString::from("GOCSPX-ultra-secret-value".to_owned())),
        )
        .expect("valid config");
        let debug = format!("{cfg:?}");
        assert!(!debug.contains("GOCSPX-ultra-secret-value"));
        assert!(debug.contains("[REDACTED]"));
    }

    #[test]
    fn auth_mode_parse_supports_personal_and_byoc_only() {
        assert_eq!(
            AuthMode::parse("personal").expect("personal"),
            AuthMode::PersonalTesting
        );
        assert_eq!(
            AuthMode::parse("personal_testing").expect("personal_testing"),
            AuthMode::PersonalTesting
        );
        assert_eq!(AuthMode::parse("byoc").expect("byoc"), AuthMode::Byoc);
        assert!(AuthMode::PersonalTesting.has_testing_expiry_caveat());
        assert!(!AuthMode::Byoc.has_testing_expiry_caveat());
        assert!(AuthMode::parse("").is_err());
        assert!(AuthMode::parse("default").is_err());
    }

    #[test]
    fn empty_client_id_is_rejected() {
        let err = OAuthClientConfig::new(AuthMode::Byoc, "   ", None)
            .expect_err("empty client_id must be rejected");
        assert!(matches!(err, AuthError::InvalidConfig(_)));
    }
}
