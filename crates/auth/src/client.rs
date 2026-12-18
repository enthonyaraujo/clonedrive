use crate::store::unix_now_secs;
use crate::{AuthError, OAuthClientConfig, OAuthEndpoints, PkceChallenge, StoredCredentials};
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use std::time::Duration;
use url::Url;

/// Non-secret Google account identity returned by `userinfo` (`openid email profile`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoogleUserInfo {
    /// Immutable Google subject identifier (`sub`), mapped 1:1 to internal `AccountId` UUID.
    pub sub: String,
    /// Primary email address (mutable display metadata only — never used as primary key).
    pub email: String,
    /// Human-readable display name.
    pub display_name: String,
}

/// Pure-Rust (`rustls`) HTTPS client for Google OAuth 2.0 token exchange, refresh, revocation,
/// and `OpenID` userinfo (`T-S02`, `T-S03`).
///
/// Automatic redirects are disabled so an upstream redirect can never downgrade TLS or leak
/// `Authorization` headers.
#[derive(Debug, Clone)]
pub struct OAuthHttpClient {
    http: reqwest::Client,
}

impl OAuthHttpClient {
    /// Constructs a dedicated per-account OAuth HTTPS client.
    pub fn new() -> Result<Self, AuthError> {
        let user_agent = format!(
            "clonedrive/{} (Linux; native Rust)",
            clonedrive_core::VERSION
        );
        let http = reqwest::Client::builder()
            .user_agent(user_agent)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|err| AuthError::Http(format!("failed to build rustls HTTP client: {err}")))?;
        Ok(Self { http })
    }

    /// Exchanges an authorization `code` + PKCE `code_verifier` for OAuth tokens.
    pub async fn exchange_code(
        &self,
        config: &OAuthClientConfig,
        code: &SecretString,
        redirect_uri: &str,
        pkce: &PkceChallenge,
    ) -> Result<StoredCredentials, AuthError> {
        verify_endpoint_transport(&config.endpoints, &config.endpoints.token_url)?;

        let mut form: Vec<(&str, &str)> = vec![
            ("grant_type", "authorization_code"),
            ("client_id", &config.client_id),
            ("code", code.expose_secret()),
            ("redirect_uri", redirect_uri),
            ("code_verifier", pkce.verifier().expose_secret()),
        ];

        if let Some(ref secret) = config.client_secret {
            form.push(("client_secret", secret.expose_secret()));
        }

        tracing::debug!(
            endpoint = %config.endpoints.token_url,
            auth_mode = config.auth_mode.as_str(),
            "exchanging OAuth authorization code for tokens"
        );

        let response = self
            .http
            .post(config.endpoints.token_url.clone())
            .form(&form)
            .send()
            .await
            .map_err(|err| AuthError::Http(format!("token exchange transport error: {err}")))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|err| AuthError::Http(format!("failed reading token exchange body: {err}")))?;

        if !status.is_success() {
            return Err(parse_oauth_error(
                status,
                &body,
                config.auth_mode.has_testing_expiry_caveat(),
            ));
        }

        let payload: TokenEndpointResponse = serde_json::from_str(&body).map_err(|err| {
            AuthError::Protocol(format!("invalid JSON from token endpoint: {err}"))
        })?;

        let now = unix_now_secs();
        let expires_in = i64::try_from(payload.expires_in.unwrap_or(3600)).unwrap_or(3600);
        let scopes = payload.scope.map_or_else(
            || config.scopes.clone(),
            |s| s.split_whitespace().map(str::to_owned).collect(),
        );

        Ok(StoredCredentials {
            access_token: SecretString::from(payload.access_token),
            refresh_token: payload.refresh_token.map(SecretString::from),
            client_id: config.client_id.clone(),
            client_secret: config.client_secret.clone(),
            expires_at_unix: now.saturating_add(expires_in),
            auth_mode: config.auth_mode,
            scopes,
            token_type: payload.token_type.unwrap_or_else(|| "Bearer".to_owned()),
        })
    }

    /// Refreshes an expired or rejected access token using the stored `refresh_token` (`AUTH-03`).
    ///
    /// Preserves the existing `refresh_token` when Google omits a replacement in the response.
    /// Returns [`AuthError::RefreshRevoked`] on `invalid_grant` (including 7-day Testing-mode expiry).
    pub async fn refresh_access_token(
        &self,
        endpoints: &OAuthEndpoints,
        current: &StoredCredentials,
    ) -> Result<StoredCredentials, AuthError> {
        verify_endpoint_transport(endpoints, &endpoints.token_url)?;

        let Some(ref refresh_token) = current.refresh_token else {
            return Err(AuthError::RefreshRevoked {
                reason: "missing_refresh_token".to_owned(),
                testing_mode_hint: current.auth_mode.has_testing_expiry_caveat(),
            });
        };

        let mut form: Vec<(&str, &str)> = vec![
            ("grant_type", "refresh_token"),
            ("client_id", &current.client_id),
            ("refresh_token", refresh_token.expose_secret()),
        ];

        if let Some(ref secret) = current.client_secret {
            form.push(("client_secret", secret.expose_secret()));
        }

        tracing::debug!(
            endpoint = %endpoints.token_url,
            auth_mode = current.auth_mode.as_str(),
            "refreshing OAuth access token"
        );

        let response = self
            .http
            .post(endpoints.token_url.clone())
            .form(&form)
            .send()
            .await
            .map_err(|err| AuthError::Http(format!("token refresh transport error: {err}")))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|err| AuthError::Http(format!("failed reading token refresh body: {err}")))?;

        if !status.is_success() {
            return Err(parse_oauth_error(
                status,
                &body,
                current.auth_mode.has_testing_expiry_caveat(),
            ));
        }

        let payload: TokenEndpointResponse = serde_json::from_str(&body).map_err(|err| {
            AuthError::Protocol(format!("invalid JSON from refresh endpoint: {err}"))
        })?;

        let now = unix_now_secs();
        let expires_in = i64::try_from(payload.expires_in.unwrap_or(3600)).unwrap_or(3600);
        let next_refresh = payload
            .refresh_token
            .map(SecretString::from)
            .or_else(|| current.refresh_token.clone());

        Ok(StoredCredentials {
            access_token: SecretString::from(payload.access_token),
            refresh_token: next_refresh,
            client_id: current.client_id.clone(),
            client_secret: current.client_secret.clone(),
            expires_at_unix: now.saturating_add(expires_in),
            auth_mode: current.auth_mode,
            scopes: payload.scope.map_or_else(
                || current.scopes.clone(),
                |s| s.split_whitespace().map(str::to_owned).collect(),
            ),
            token_type: payload
                .token_type
                .unwrap_or_else(|| current.token_type.clone()),
        })
    }

    /// Revokes a refresh or access token at Google's revocation endpoint (`AUTH-04`).
    pub async fn revoke_token(
        &self,
        endpoints: &OAuthEndpoints,
        token: &SecretString,
    ) -> Result<(), AuthError> {
        verify_endpoint_transport(endpoints, &endpoints.revoke_url)?;

        tracing::debug!(endpoint = %endpoints.revoke_url, "revoking OAuth token remotely");

        let response = self
            .http
            .post(endpoints.revoke_url.clone())
            .form(&[("token", token.expose_secret())])
            .send()
            .await
            .map_err(|err| AuthError::Http(format!("token revocation transport error: {err}")))?;

        let status = response.status();
        if status.is_success() {
            return Ok(());
        }

        let body = response.text().await.unwrap_or_default();
        // Google returns 400 `invalid_token` if the token was already revoked or expired.
        if status == reqwest::StatusCode::BAD_REQUEST && body.contains("invalid_token") {
            tracing::debug!("remote token was already revoked or expired");
            return Ok(());
        }

        Err(AuthError::Http(format!(
            "token revocation returned HTTP {status}"
        )))
    }

    /// Fetches the immutable Google `sub`, email, and display name using `access_token`.
    pub async fn fetch_userinfo(
        &self,
        endpoints: &OAuthEndpoints,
        access_token: &SecretString,
    ) -> Result<GoogleUserInfo, AuthError> {
        verify_endpoint_transport(endpoints, &endpoints.userinfo_url)?;

        let response = self
            .http
            .get(endpoints.userinfo_url.clone())
            .bearer_auth(access_token.expose_secret())
            .send()
            .await
            .map_err(|err| AuthError::Http(format!("userinfo request failed: {err}")))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|err| AuthError::Http(format!("failed reading userinfo body: {err}")))?;

        if !status.is_success() {
            return Err(AuthError::Http(format!(
                "userinfo endpoint returned HTTP {status}"
            )));
        }

        let payload: UserInfoResponse = serde_json::from_str(&body)
            .map_err(|err| AuthError::Protocol(format!("invalid JSON from userinfo: {err}")))?;

        if payload.sub.trim().is_empty() || payload.email.trim().is_empty() {
            return Err(AuthError::Protocol(
                "userinfo response missing required 'sub' or 'email' field".to_owned(),
            ));
        }

        let display_name = payload
            .name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| payload.email.clone());

        Ok(GoogleUserInfo {
            sub: payload.sub,
            email: payload.email,
            display_name,
        })
    }
}

fn verify_endpoint_transport(endpoints: &OAuthEndpoints, url: &Url) -> Result<(), AuthError> {
    if url.scheme() == "https" {
        return Ok(());
    }
    if endpoints.allows_loopback_http() && matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
    {
        return Ok(());
    }
    Err(AuthError::InsecureEndpoint(format!(
        "refusing non-HTTPS OAuth request to '{}'",
        url.host_str().unwrap_or("<unknown>")
    )))
}

fn parse_oauth_error(
    status: reqwest::StatusCode,
    body: &str,
    testing_mode_hint: bool,
) -> AuthError {
    if let Ok(parsed) = serde_json::from_str::<OAuthErrorBody>(body) {
        if parsed.error == "invalid_grant" {
            return AuthError::RefreshRevoked {
                reason: "invalid_grant".to_owned(),
                testing_mode_hint,
            };
        }
        if parsed.error == "invalid_request"
            && parsed
                .error_description
                .as_deref()
                .is_some_and(|desc| desc.to_ascii_lowercase().contains("client_secret"))
        {
            return AuthError::MissingDesktopClientSecret;
        }
        return AuthError::Http(format!(
            "OAuth token endpoint returned HTTP {status} ({})",
            parsed.error
        ));
    }

    AuthError::Http(format!("OAuth token endpoint returned HTTP {status}"))
}

#[derive(Deserialize)]
struct TokenEndpointResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
    token_type: Option<String>,
    scope: Option<String>,
}

#[derive(Deserialize)]
struct OAuthErrorBody {
    error: String,
    #[serde(default)]
    error_description: Option<String>,
}

#[derive(Deserialize)]
struct UserInfoResponse {
    sub: String,
    email: String,
    name: Option<String>,
}
