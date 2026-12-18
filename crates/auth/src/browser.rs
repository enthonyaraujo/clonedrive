use crate::AuthError;
use clonedrive_core::validate_drive_web_url;
use url::Url;

/// Opens a validated Google OAuth authorization URL in the user's default browser without any
/// shell interpolation (`T-E03`, `T-S03`).
///
/// Strictly requires `https://accounts.google.com/...`.
pub fn open_google_auth_browser(url: &Url) -> Result<(), AuthError> {
    validate_drive_web_url(url.as_str())
        .map_err(|err| AuthError::InsecureEndpoint(err.to_string()))?;

    if url.host_str() != Some("accounts.google.com") {
        return Err(AuthError::InsecureEndpoint(
            "OAuth browser launch is restricted to https://accounts.google.com".to_owned(),
        ));
    }

    open::that_detached(url.as_str()).map_err(|err| AuthError::BrowserLaunch(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_launcher_blocks_non_google_or_http_urls() {
        let http = Url::parse("http://accounts.google.com/o/oauth2/v2/auth").expect("url");
        assert!(matches!(
            open_google_auth_browser(&http),
            Err(AuthError::InsecureEndpoint(_))
        ));

        let drive = Url::parse("https://drive.google.com/file/d/123").expect("url");
        assert!(matches!(
            open_google_auth_browser(&drive),
            Err(AuthError::InsecureEndpoint(_))
        ));

        let shell = Url::parse("https://evil.example.com/$(whoami)").expect("url");
        assert!(matches!(
            open_google_auth_browser(&shell),
            Err(AuthError::InsecureEndpoint(_))
        ));
    }
}
