use crate::{AuthError, CredentialStore, OAuthEndpoints, OAuthHttpClient, StoredCredentials};
use clonedrive_core::AccountId;
use secrecy::{ExposeSecret, SecretString};
use std::sync::Arc;
use subtle::ConstantTimeEq;
use tokio::sync::{Mutex, RwLock};

/// Refresh window in seconds before actual expiry to avoid mid-request `401` churn.
const PROACTIVE_REFRESH_SKEW_SECS: i64 = 60;

/// Observable non-secret authentication lifecycle state for an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountAuthState {
    /// Valid credentials stored and ready for API calls.
    Authenticated,
    /// Refresh token expired or revoked (`invalid_grant`); local files remain intact.
    ReauthRequired {
        /// Machine-readable reason (`invalid_grant`, `missing_refresh_token`, etc.).
        reason: String,
        /// `true` when Testing-mode 7-day expiration caveat applies.
        testing_mode_hint: bool,
    },
    /// Signed out locally (and optionally revoked remotely).
    SignedOut,
}

impl AccountAuthState {
    /// Canonical string representation for SQLite metadata and D-Bus status DTOs.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Authenticated => "authenticated",
            Self::ReauthRequired { .. } => "reauth_required",
            Self::SignedOut => "signed_out",
        }
    }
}

/// Per-account authentication manager providing:
/// - Isolated per-account `OAuthHttpClient` (`T-I03`)
/// - Encrypted persistence via `CredentialStore` (`oo7`, fail-closed `T-I02`)
/// - Serialized single-flight refresh lock (`AUTH-03`, `TS-10`) preventing `401` refresh storms
/// - Remote revocation + Secret Service removal on logout (`AUTH-04`)
#[derive(Debug)]
pub struct AccountAuthManager {
    account_id: AccountId,
    endpoints: OAuthEndpoints,
    store: Arc<dyn CredentialStore>,
    http: OAuthHttpClient,
    refresh_lock: Mutex<()>,
    cached: RwLock<Option<StoredCredentials>>,
    state: RwLock<AccountAuthState>,
}

impl AccountAuthManager {
    /// Creates an isolated auth manager for `account_id`.
    pub fn new(
        account_id: AccountId,
        endpoints: OAuthEndpoints,
        store: Arc<dyn CredentialStore>,
    ) -> Result<Self, AuthError> {
        let http = OAuthHttpClient::new()?;
        Ok(Self {
            account_id,
            endpoints,
            store,
            http,
            refresh_lock: Mutex::new(()),
            cached: RwLock::new(None),
            state: RwLock::new(AccountAuthState::SignedOut),
        })
    }

    /// Returns the account ID managed by this instance.
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    /// Returns the current non-secret lifecycle state.
    pub async fn auth_state(&self) -> AccountAuthState {
        self.state.read().await.clone()
    }

    /// Persists freshly obtained OAuth credentials into the Secret Service (`oo7`) and caches
    /// them in memory.
    pub async fn store_credentials(&self, creds: StoredCredentials) -> Result<(), AuthError> {
        let _guard = self.refresh_lock.lock().await;
        self.store.save(self.account_id, &creds).await?;
        *self.cached.write().await = Some(creds);
        *self.state.write().await = AccountAuthState::Authenticated;
        Ok(())
    }

    /// Loads existing credentials from the Secret Service into memory if present.
    pub async fn hydrate_from_store(&self) -> Result<bool, AuthError> {
        let _guard = self.refresh_lock.lock().await;
        if let Some(creds) = self.store.load(self.account_id).await? {
            *self.cached.write().await = Some(creds);
            *self.state.write().await = AccountAuthState::Authenticated;
            Ok(true)
        } else {
            *self.cached.write().await = None;
            *self.state.write().await = AccountAuthState::SignedOut;
            Ok(false)
        }
    }

    /// Returns a valid bearer access token, proactively refreshing under the per-account
    /// serialized lock if within 60 seconds of expiry (`AUTH-03`).
    pub async fn get_valid_access_token(&self) -> Result<SecretString, AuthError> {
        if let Some(ref creds) = *self.cached.read().await
            && !creds.is_expired_within(PROACTIVE_REFRESH_SKEW_SECS)
        {
            return Ok(creds.access_token.clone());
        }

        let _guard = self.refresh_lock.lock().await;

        // Re-check inside the lock in case another caller just refreshed.
        let current = if let Some(creds) = self.cached.read().await.clone() {
            creds
        } else if let Some(loaded) = self.store.load(self.account_id).await? {
            *self.cached.write().await = Some(loaded.clone());
            loaded
        } else {
            *self.state.write().await = AccountAuthState::SignedOut;
            return Err(AuthError::NotAuthenticated(self.account_id.to_string()));
        };

        if !current.is_expired_within(PROACTIVE_REFRESH_SKEW_SECS) {
            *self.state.write().await = AccountAuthState::Authenticated;
            return Ok(current.access_token);
        }

        self.perform_refresh_locked(&current).await
    }

    /// Handles an upstream HTTP `401 Unauthorized` response using single-flight serialization
    /// (`TS-10`, `AUTH-03`).
    ///
    /// If multiple concurrent workers fail with the same `rejected_access_token`, only the first
    /// worker sends `POST /token`; every subsequent waiting worker observes the updated token and
    /// reuses it immediately without triggering a refresh storm.
    pub async fn force_refresh_on_unauthorized(
        &self,
        rejected_access_token: &SecretString,
    ) -> Result<SecretString, AuthError> {
        let _guard = self.refresh_lock.lock().await;

        let current = if let Some(creds) = self.cached.read().await.clone() {
            creds
        } else if let Some(loaded) = self.store.load(self.account_id).await? {
            *self.cached.write().await = Some(loaded.clone());
            loaded
        } else {
            *self.state.write().await = AccountAuthState::SignedOut;
            return Err(AuthError::NotAuthenticated(self.account_id.to_string()));
        };

        // Constant-time comparison: if the cached token already differs from the rejected token,
        // another concurrent task already refreshed it!
        if !tokens_equal(&current.access_token, rejected_access_token)
            && !current.is_expired_within(PROACTIVE_REFRESH_SKEW_SECS)
        {
            tracing::debug!(
                account_id = %self.account_id,
                "reusing freshly refreshed access token from concurrent single-flight refresh"
            );
            return Ok(current.access_token);
        }

        self.perform_refresh_locked(&current).await
    }

    /// Logs out the account: optionally revokes the token at Google (`AUTH-04`), deletes it from
    /// Secret Service (`oo7`), clears in-memory secrets, and transitions to `SignedOut`.
    pub async fn logout(&self, revoke_remote: bool) -> Result<(), AuthError> {
        let _guard = self.refresh_lock.lock().await;

        let existing = match self.cached.read().await.clone() {
            Some(c) => Some(c),
            None => self.store.load(self.account_id).await.ok().flatten(),
        };

        if revoke_remote && let Some(ref creds) = existing {
            let token_to_revoke = creds.refresh_token.as_ref().unwrap_or(&creds.access_token);
            if let Err(err) = self
                .http
                .revoke_token(&self.endpoints, token_to_revoke)
                .await
            {
                tracing::warn!(
                    account_id = %self.account_id,
                    error = %err,
                    "remote OAuth token revocation returned warning; proceeding with local Secret Service cleanup"
                );
            }
        }

        self.store.delete(self.account_id).await?;
        *self.cached.write().await = None;
        *self.state.write().await = AccountAuthState::SignedOut;
        tracing::info!(account_id = %self.account_id, revoke_remote, "account signed out cleanly");
        Ok(())
    }

    async fn perform_refresh_locked(
        &self,
        current: &StoredCredentials,
    ) -> Result<SecretString, AuthError> {
        match self
            .http
            .refresh_access_token(&self.endpoints, current)
            .await
        {
            Ok(refreshed) => {
                let token = refreshed.access_token.clone();
                self.store.save(self.account_id, &refreshed).await?;
                *self.cached.write().await = Some(refreshed);
                *self.state.write().await = AccountAuthState::Authenticated;
                tracing::info!(account_id = %self.account_id, "OAuth access token refreshed");
                Ok(token)
            }
            Err(AuthError::RefreshRevoked {
                reason,
                testing_mode_hint,
            }) => {
                // Transition cleanly to ReauthRequired WITHOUT deleting local files or metadata!
                *self.state.write().await = AccountAuthState::ReauthRequired {
                    reason: reason.clone(),
                    testing_mode_hint,
                };
                tracing::warn!(
                    account_id = %self.account_id,
                    reason = %reason,
                    testing_mode_hint,
                    "OAuth refresh rejected; account requires re-authentication (local files preserved)"
                );
                Err(AuthError::RefreshRevoked {
                    reason,
                    testing_mode_hint,
                })
            }
            Err(err) => Err(err),
        }
    }
}

fn tokens_equal(a: &SecretString, b: &SecretString) -> bool {
    let ab = a.expose_secret().as_bytes();
    let bb = b.expose_secret().as_bytes();
    ab.len() == bb.len() && bool::from(ab.ct_eq(bb))
}
