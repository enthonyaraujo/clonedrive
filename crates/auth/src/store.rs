use crate::{AuthError, AuthMode};
use clonedrive_core::AccountId;
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

/// Boxed future alias used by the object-safe [`CredentialStore`] trait.
pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Default Secret Service application namespace attribute (`app=clonedrive`).
pub const DEFAULT_SECRET_NAMESPACE: &str = "clonedrive";

/// Complete OAuth credential bundle for a single isolated account.
///
/// All secret fields use `SecretString` (`zeroize` on drop) and are redacted in `Debug`.
#[derive(Clone)]
pub struct StoredCredentials {
    pub access_token: SecretString,
    pub refresh_token: Option<SecretString>,
    pub client_id: String,
    pub client_secret: Option<SecretString>,
    pub expires_at_unix: i64,
    pub auth_mode: AuthMode,
    pub scopes: Vec<String>,
    pub token_type: String,
}

impl fmt::Debug for StoredCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredCredentials")
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_at_unix", &self.expires_at_unix)
            .field("auth_mode", &self.auth_mode)
            .field("scopes", &self.scopes)
            .field("token_type", &self.token_type)
            .finish()
    }
}

impl StoredCredentials {
    /// Returns `true` if the access token is expired or within `skew_secs` of expiring.
    pub fn is_expired_within(&self, skew_secs: i64) -> bool {
        let now = unix_now_secs();
        now.saturating_add(skew_secs) >= self.expires_at_unix
    }

    /// Serializes the credential bundle into a zeroizing JSON buffer strictly for encrypted
    /// Secret Service storage (NEVER for plaintext disk files).
    pub(crate) fn to_secret_json(&self) -> Result<Zeroizing<String>, AuthError> {
        let wire = StoredCredentialsWire {
            access_token: self.access_token.expose_secret().to_owned(),
            refresh_token: self
                .refresh_token
                .as_ref()
                .map(|s| s.expose_secret().to_owned()),
            client_id: self.client_id.clone(),
            client_secret: self
                .client_secret
                .as_ref()
                .map(|s| s.expose_secret().to_owned()),
            expires_at_unix: self.expires_at_unix,
            auth_mode: self.auth_mode,
            scopes: self.scopes.clone(),
            token_type: self.token_type.clone(),
        };
        let raw = serde_json::to_string(&wire).map_err(|err| {
            AuthError::Protocol(format!("credential serialization failed: {err}"))
        })?;
        Ok(Zeroizing::new(raw))
    }

    /// Deserializes a credential bundle read from Secret Service.
    pub(crate) fn from_secret_json(raw: &str) -> Result<Self, AuthError> {
        let mut wire: StoredCredentialsWire = serde_json::from_str(raw).map_err(|err| {
            AuthError::Protocol(format!(
                "corrupt credential payload in Secret Service: {err}"
            ))
        })?;
        Ok(Self {
            access_token: SecretString::from(std::mem::take(&mut wire.access_token)),
            refresh_token: wire.refresh_token.take().map(SecretString::from),
            client_id: std::mem::take(&mut wire.client_id),
            client_secret: wire.client_secret.take().map(SecretString::from),
            expires_at_unix: wire.expires_at_unix,
            auth_mode: wire.auth_mode,
            scopes: std::mem::take(&mut wire.scopes),
            token_type: std::mem::take(&mut wire.token_type),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct StoredCredentialsWire {
    access_token: String,
    refresh_token: Option<String>,
    client_id: String,
    client_secret: Option<String>,
    expires_at_unix: i64,
    auth_mode: AuthMode,
    scopes: Vec<String>,
    token_type: String,
}

impl Drop for StoredCredentialsWire {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.access_token.zeroize();
        if let Some(ref mut rt) = self.refresh_token {
            rt.zeroize();
        }
        if let Some(ref mut cs) = self.client_secret {
            cs.zeroize();
        }
    }
}

/// Abstract encrypted credential store (`TECH_STACK.md` §3.2, `AUTH-05`, `T-I02`).
///
/// Implementations MUST fail closed when the backing vault is unavailable or locked.
pub trait CredentialStore: Send + Sync + fmt::Debug {
    /// Persists or replaces the encrypted OAuth bundle for `account_id`.
    fn save<'a>(
        &'a self,
        account_id: AccountId,
        creds: &'a StoredCredentials,
    ) -> StoreFuture<'a, Result<(), AuthError>>;

    /// Loads the OAuth bundle for `account_id`, returning `Ok(None)` if no item exists.
    fn load(
        &self,
        account_id: AccountId,
    ) -> StoreFuture<'_, Result<Option<StoredCredentials>, AuthError>>;

    /// Deletes all stored OAuth secrets for `account_id` (idempotent if already absent).
    fn delete(&self, account_id: AccountId) -> StoreFuture<'_, Result<(), AuthError>>;

    /// Checks whether the backing Secret Service is reachable and unlocked.
    fn health_check(&self) -> StoreFuture<'_, Result<(), AuthError>>;
}

/// Primary Linux Secret Service (`org.freedesktop.secrets`) credential store built on pure-Rust
/// `oo7` over `zbus` (`AUTH-05`, `T-I02`).
///
/// Strictly **fails closed** if Secret Service is absent or the default collection is locked.
#[derive(Debug, Clone)]
pub struct Oo7CredentialStore {
    app_namespace: String,
}

impl Default for Oo7CredentialStore {
    fn default() -> Self {
        Self::new()
    }
}

impl Oo7CredentialStore {
    /// Creates a store targeting the production `"clonedrive"` attribute namespace.
    pub fn new() -> Self {
        Self {
            app_namespace: DEFAULT_SECRET_NAMESPACE.to_owned(),
        }
    }

    /// Creates a store with an isolated attribute namespace (used for live Secret Service tests).
    pub fn with_namespace(namespace: impl Into<String>) -> Self {
        Self {
            app_namespace: namespace.into(),
        }
    }

    fn item_attributes(&self, account_id: AccountId) -> HashMap<String, String> {
        let mut attrs = HashMap::with_capacity(3);
        attrs.insert("app".to_owned(), self.app_namespace.clone());
        attrs.insert("account_id".to_owned(), account_id.to_string());
        attrs.insert("kind".to_owned(), "oauth_bundle".to_owned());
        attrs
    }

    async fn open_unlocked_collection(&self) -> Result<oo7::dbus::Collection, AuthError> {
        let service = oo7::dbus::Service::encrypted().await.map_err(|err| {
            AuthError::SecretServiceUnavailable(format!(
                "cannot connect to org.freedesktop.secrets via oo7: {err}"
            ))
        })?;

        let collection = service.default_collection().await.map_err(|err| {
            AuthError::SecretServiceUnavailable(format!(
                "default Secret Service collection unavailable: {err}"
            ))
        })?;

        let locked = collection.is_locked().await.map_err(|err| {
            AuthError::SecretServiceUnavailable(format!(
                "failed to query Secret Service lock state: {err}"
            ))
        })?;

        if locked {
            return Err(AuthError::SecretServiceUnavailable(
                "default Secret Service collection is locked; unlock your Linux keyring first"
                    .to_owned(),
            ));
        }

        Ok(collection)
    }
}

impl CredentialStore for Oo7CredentialStore {
    fn save<'a>(
        &'a self,
        account_id: AccountId,
        creds: &'a StoredCredentials,
    ) -> StoreFuture<'a, Result<(), AuthError>> {
        Box::pin(async move {
            let collection = self.open_unlocked_collection().await?;
            let attrs = self.item_attributes(account_id);
            let label = format!("CloneDrive OAuth ({account_id})");
            let payload = creds.to_secret_json()?;

            collection
                .create_item(
                    &label,
                    &attrs,
                    oo7::Secret::text(payload.as_str()),
                    true,
                    None,
                )
                .await
                .map_err(|err| {
                    AuthError::SecretServiceUnavailable(format!(
                        "failed to write secret item to Secret Service: {err}"
                    ))
                })?;

            tracing::debug!(%account_id, "stored encrypted OAuth credentials in Secret Service");
            Ok(())
        })
    }

    fn load(
        &self,
        account_id: AccountId,
    ) -> StoreFuture<'_, Result<Option<StoredCredentials>, AuthError>> {
        Box::pin(async move {
            let collection = self.open_unlocked_collection().await?;
            let attrs = self.item_attributes(account_id);
            let items = collection.search_items(&attrs).await.map_err(|err| {
                AuthError::SecretServiceUnavailable(format!(
                    "failed to query Secret Service items: {err}"
                ))
            })?;

            let Some(item) = items.into_iter().next() else {
                return Ok(None);
            };

            if item.is_locked().await.unwrap_or(true) {
                return Err(AuthError::SecretServiceUnavailable(
                    "stored OAuth item is locked in Secret Service".to_owned(),
                ));
            }

            let secret = item.secret().await.map_err(|err| {
                AuthError::SecretServiceUnavailable(format!(
                    "failed to read secret payload from Secret Service: {err}"
                ))
            })?;

            let raw = Zeroizing::new(String::from_utf8(secret.as_bytes().to_vec()).map_err(
                |err| AuthError::Protocol(format!("non-UTF-8 secret in Secret Service: {err}")),
            )?);

            let creds = StoredCredentials::from_secret_json(raw.as_str())?;
            Ok(Some(creds))
        })
    }

    fn delete(&self, account_id: AccountId) -> StoreFuture<'_, Result<(), AuthError>> {
        Box::pin(async move {
            let collection = self.open_unlocked_collection().await?;
            let attrs = self.item_attributes(account_id);
            let items = collection.search_items(&attrs).await.map_err(|err| {
                AuthError::SecretServiceUnavailable(format!(
                    "failed to search Secret Service for deletion: {err}"
                ))
            })?;

            for item in items {
                item.delete(None).await.map_err(|err| {
                    AuthError::SecretServiceUnavailable(format!(
                        "failed to delete Secret Service item: {err}"
                    ))
                })?;
            }

            tracing::debug!(%account_id, "deleted OAuth credentials from Secret Service");
            Ok(())
        })
    }

    fn health_check(&self) -> StoreFuture<'_, Result<(), AuthError>> {
        Box::pin(async move {
            let _ = self.open_unlocked_collection().await?;
            Ok(())
        })
    }
}

/// In-memory [`CredentialStore`] strictly for deterministic unit and integration tests.
///
/// Never persists anything to disk.
#[derive(Debug, Default)]
pub struct MemoryCredentialStore {
    entries: RwLock<HashMap<AccountId, StoredCredentials>>,
}

impl MemoryCredentialStore {
    /// Creates an empty in-memory credential store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the number of accounts currently stored in memory.
    pub fn len(&self) -> usize {
        self.entries.read().map_or(0, |guard| guard.len())
    }

    /// Returns `true` if no credentials are stored.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl CredentialStore for MemoryCredentialStore {
    fn save<'a>(
        &'a self,
        account_id: AccountId,
        creds: &'a StoredCredentials,
    ) -> StoreFuture<'a, Result<(), AuthError>> {
        Box::pin(async move {
            let mut guard = self.entries.write().map_err(|_| {
                AuthError::SecretServiceUnavailable("memory store lock poisoned".to_owned())
            })?;
            guard.insert(account_id, creds.clone());
            Ok(())
        })
    }

    fn load(
        &self,
        account_id: AccountId,
    ) -> StoreFuture<'_, Result<Option<StoredCredentials>, AuthError>> {
        Box::pin(async move {
            let guard = self.entries.read().map_err(|_| {
                AuthError::SecretServiceUnavailable("memory store lock poisoned".to_owned())
            })?;
            Ok(guard.get(&account_id).cloned())
        })
    }

    fn delete(&self, account_id: AccountId) -> StoreFuture<'_, Result<(), AuthError>> {
        Box::pin(async move {
            let mut guard = self.entries.write().map_err(|_| {
                AuthError::SecretServiceUnavailable("memory store lock poisoned".to_owned())
            })?;
            guard.remove(&account_id);
            Ok(())
        })
    }

    fn health_check(&self) -> StoreFuture<'_, Result<(), AuthError>> {
        Box::pin(async move { Ok(()) })
    }
}

/// Always-failing [`CredentialStore`] proving fail-closed behavior (`T-I02`).
#[derive(Debug, Clone)]
pub struct FailingCredentialStore {
    reason: String,
}

impl FailingCredentialStore {
    /// Creates a store that always fails closed with `reason`.
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
        }
    }
}

impl CredentialStore for FailingCredentialStore {
    fn save<'a>(
        &'a self,
        _account_id: AccountId,
        _creds: &'a StoredCredentials,
    ) -> StoreFuture<'a, Result<(), AuthError>> {
        Box::pin(async move { Err(AuthError::SecretServiceUnavailable(self.reason.clone())) })
    }

    fn load(
        &self,
        _account_id: AccountId,
    ) -> StoreFuture<'_, Result<Option<StoredCredentials>, AuthError>> {
        Box::pin(async move { Err(AuthError::SecretServiceUnavailable(self.reason.clone())) })
    }

    fn delete(&self, _account_id: AccountId) -> StoreFuture<'_, Result<(), AuthError>> {
        Box::pin(async move { Err(AuthError::SecretServiceUnavailable(self.reason.clone())) })
    }

    fn health_check(&self) -> StoreFuture<'_, Result<(), AuthError>> {
        Box::pin(async move { Err(AuthError::SecretServiceUnavailable(self.reason.clone())) })
    }
}

pub(crate) fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
