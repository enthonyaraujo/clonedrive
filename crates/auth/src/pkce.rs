use crate::{AuthError, OAuthClientConfig};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use clonedrive_core::validate_drive_web_url;
use rand::Rng;
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use std::fmt;
use subtle::ConstantTimeEq;
use url::Url;

/// PKCE (RFC 7636) `S256` verifier + challenge pair.
///
/// `verifier` is stored in a `SecretString` (`zeroize` on drop) and never exposed in `Debug`.
pub struct PkceChallenge {
    verifier: SecretString,
    challenge: String,
}

impl fmt::Debug for PkceChallenge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PkceChallenge")
            .field("verifier", &"[REDACTED]")
            .field("challenge_method", &"S256")
            .finish()
    }
}

impl PkceChallenge {
    /// Generates a fresh 48-byte CSPRNG verifier (64 base64url chars, >= 256 bits entropy)
    /// and computes its `S256` challenge.
    pub fn generate() -> Self {
        let mut raw = [0u8; 48];
        rand::rng().fill_bytes(&mut raw);
        let verifier = URL_SAFE_NO_PAD.encode(raw);
        let challenge = Self::compute_s256(&verifier);
        Self {
            verifier: SecretString::from(verifier),
            challenge,
        }
    }

    /// Computes `BASE64URL-ENCODE(SHA256(ASCII(verifier)))` per RFC 7636 §4.2.
    pub fn compute_s256(verifier: &str) -> String {
        let digest = Sha256::digest(verifier.as_bytes());
        URL_SAFE_NO_PAD.encode(digest)
    }

    /// Returns the public `code_challenge` sent in the authorization URL.
    pub fn challenge(&self) -> &str {
        &self.challenge
    }

    /// Returns the secret `code_verifier` used exclusively during the HTTPS token exchange.
    pub fn verifier(&self) -> &SecretString {
        &self.verifier
    }

    /// Always `"S256"` (`plain` is forbidden).
    pub const fn method(&self) -> &'static str {
        "S256"
    }
}

/// Cryptographic 256-bit OAuth `state` CSRF nonce (`T-S01`) with constant-time comparison.
pub struct OAuthState {
    secret: SecretString,
}

impl fmt::Debug for OAuthState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthState")
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

impl OAuthState {
    /// Generates a fresh 32-byte (256-bit) CSPRNG `state` nonce encoded as URL-safe base64.
    pub fn generate() -> Self {
        let mut raw = [0u8; 32];
        rand::rng().fill_bytes(&mut raw);
        Self {
            secret: SecretString::from(URL_SAFE_NO_PAD.encode(raw)),
        }
    }

    /// Returns the raw nonce value strictly for building the authorization URL query parameter.
    pub fn as_str(&self) -> &str {
        self.secret.expose_secret()
    }

    /// Verifies `candidate` in constant time using `subtle::ConstantTimeEq` (`T-S01`).
    pub fn verify(&self, candidate: &str) -> Result<(), AuthError> {
        let expected = self.secret.expose_secret().as_bytes();
        let actual = candidate.as_bytes();
        if expected.len() == actual.len() && bool::from(expected.ct_eq(actual)) {
            Ok(())
        } else {
            Err(AuthError::InvalidState)
        }
    }
}

/// Builds the Google OAuth 2.0 authorization URL with PKCE S256, 256-bit `state`, offline
/// access, and explicit consent prompt, validating the output URL against the HTTPS allowlist
/// in production (`T-S01`, `T-S03`, `T-E03`).
pub fn build_authorization_url(
    config: &OAuthClientConfig,
    redirect_uri: &str,
    pkce: &PkceChallenge,
    state: &OAuthState,
) -> Result<Url, AuthError> {
    if !redirect_uri.starts_with("http://127.0.0.1:") {
        return Err(AuthError::InsecureEndpoint(
            "OAuth redirect_uri must target 127.0.0.1 loopback exclusively".to_owned(),
        ));
    }

    let mut url = config.endpoints.auth_url.clone();
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("client_id", &config.client_id);
        query.append_pair("redirect_uri", redirect_uri);
        query.append_pair("response_type", "code");
        query.append_pair("scope", &config.scopes.join(" "));
        query.append_pair("code_challenge", pkce.challenge());
        query.append_pair("code_challenge_method", pkce.method());
        query.append_pair("state", state.as_str());
        query.append_pair("access_type", "offline");
        query.append_pair("prompt", "consent");
    }

    if !config.endpoints.allows_loopback_http() {
        validate_drive_web_url(url.as_str())
            .map_err(|err| AuthError::InsecureEndpoint(err.to_string()))?;
    }

    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AuthMode;

    #[test]
    fn pkce_s256_matches_rfc7636_appendix_b_vector() {
        // Official RFC 7636 Appendix B test vector.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(PkceChallenge::compute_s256(verifier), expected);
    }

    #[test]
    fn pkce_and_state_generate_high_entropy_and_redact_debug() {
        let pkce = PkceChallenge::generate();
        assert_eq!(pkce.verifier().expose_secret().len(), 64);
        assert_eq!(pkce.method(), "S256");
        assert!(!format!("{pkce:?}").contains(pkce.verifier().expose_secret()));

        let state = OAuthState::generate();
        assert!(state.as_str().len() >= 43);
        assert!(state.verify(state.as_str()).is_ok());
        assert!(matches!(
            state.verify("wrong-state"),
            Err(AuthError::InvalidState)
        ));
        assert!(!format!("{state:?}").contains(state.as_str()));
    }

    #[test]
    fn authorization_url_includes_pkce_s256_and_validates_https_google_host() {
        let cfg = OAuthClientConfig::new(
            AuthMode::PersonalTesting,
            "12345.apps.googleusercontent.com",
            None,
        )
        .expect("config");
        let pkce = PkceChallenge::generate();
        let state = OAuthState::generate();

        let url = build_authorization_url(&cfg, "http://127.0.0.1:43210/callback", &pkce, &state)
            .expect("auth url");
        assert_eq!(url.scheme(), "https");
        assert_eq!(url.host_str(), Some("accounts.google.com"));

        let pairs: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(
            pairs.get("code_challenge_method").map(String::as_str),
            Some("S256")
        );
        assert_eq!(
            pairs.get("code_challenge").map(String::as_str),
            Some(pkce.challenge())
        );
        assert_eq!(pairs.get("state").map(String::as_str), Some(state.as_str()));
        assert_eq!(
            pairs.get("access_type").map(String::as_str),
            Some("offline")
        );

        // Non-loopback redirect URI must be rejected.
        assert!(
            build_authorization_url(&cfg, "http://0.0.0.0:43210/callback", &pkce, &state).is_err()
        );
    }
}
