#![forbid(unsafe_code)]

//! OAuth 2.0 + PKCE authentication, Personal/Testing Mode & BYOC configuration, serialized
//! token refresh, and Secret Service (`oo7`) credential storage.

pub mod browser;
pub mod client;
pub mod config;
pub mod error;
pub mod loopback;
pub mod manager;
pub mod pkce;
pub mod store;

pub use browser::open_google_auth_browser;
pub use client::{GoogleUserInfo, OAuthHttpClient};
pub use config::{
    AuthMode, DEFAULT_DRIVE_SCOPES, GOOGLE_AUTH_URL, GOOGLE_REVOKE_URL, GOOGLE_TOKEN_URL,
    GOOGLE_USERINFO_URL, OAuthClientConfig, OAuthEndpoints, TESTING_MODE_REFRESH_EXPIRY_DAYS,
    parse_strict_https,
};
pub use error::AuthError;
pub use loopback::{
    AuthorizationCallback, DEFAULT_LOOPBACK_TIMEOUT, LOOPBACK_CALLBACK_PATH, LoopbackServer,
};
pub use manager::{AccountAuthManager, AccountAuthState};
pub use pkce::{OAuthState, PkceChallenge, build_authorization_url};
pub use store::{
    CredentialStore, DEFAULT_SECRET_NAMESPACE, FailingCredentialStore, MemoryCredentialStore,
    Oo7CredentialStore, StoreFuture, StoredCredentials,
};
