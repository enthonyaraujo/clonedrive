use crate::{AuthError, OAuthState};
use secrecy::SecretString;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use url::Url;

/// Default single-use OAuth loopback callback timeout (`T-S01`).
pub const DEFAULT_LOOPBACK_TIMEOUT: Duration = Duration::from_secs(180);

/// Callback path served by the ephemeral `127.0.0.1` listener.
pub const LOOPBACK_CALLBACK_PATH: &str = "/callback";

/// Maximum request header size accepted on the loopback listener (prevents memory exhaustion).
const MAX_REQUEST_BYTES: usize = 8192;

/// Single-use, ephemeral loopback HTTP server bound strictly to `127.0.0.1:<ephemeral>` (`T-S01`).
#[derive(Debug)]
pub struct LoopbackServer {
    listener: TcpListener,
    local_addr: SocketAddr,
}

/// Verified authorization code returned by [`LoopbackServer::wait_for_callback`].
pub struct AuthorizationCallback {
    /// Short-lived OAuth authorization code (wrapped in `SecretString`, never logged).
    pub code: SecretString,
}

impl std::fmt::Debug for AuthorizationCallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthorizationCallback")
            .field("code", &"[REDACTED]")
            .finish()
    }
}

impl LoopbackServer {
    /// Binds a fresh ephemeral TCP port strictly on `127.0.0.1` (NEVER `0.0.0.0`).
    pub async fn bind() -> Result<Self, AuthError> {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
        let listener = TcpListener::bind(addr).await?;
        let local_addr = listener.local_addr()?;
        debug_assert!(local_addr.ip().is_loopback());
        tracing::debug!(
            port = local_addr.port(),
            "bound ephemeral 127.0.0.1 OAuth loopback listener"
        );
        Ok(Self {
            listener,
            local_addr,
        })
    }

    /// Returns the exact loopback `redirect_uri` (`http://127.0.0.1:<port>/callback`).
    pub fn redirect_uri(&self) -> String {
        format!(
            "http://127.0.0.1:{}{LOOPBACK_CALLBACK_PATH}",
            self.local_addr.port()
        )
    }

    /// Returns the bound loopback socket address (`127.0.0.1:<port>`).
    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Waits up to `timeout` for the browser redirect, verifies `state` in constant time, and
    /// **immediately shuts down** the listener on completion, denial, state mismatch, or timeout
    /// (single-use lifecycle `T-S01`).
    pub async fn wait_for_callback(
        self,
        expected_state: &OAuthState,
        timeout: Duration,
    ) -> Result<AuthorizationCallback, AuthError> {
        let deadline = tokio::time::Instant::now() + timeout;
        let timeout_secs = timeout.as_secs();

        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(AuthError::CallbackTimeout { timeout_secs });
            }

            let accept_res = tokio::time::timeout(remaining, self.listener.accept()).await;
            let (mut stream, _peer) = match accept_res {
                Ok(Ok(conn)) => conn,
                Ok(Err(err)) => return Err(AuthError::Io(err)),
                Err(_) => return Err(AuthError::CallbackTimeout { timeout_secs }),
            };

            match handle_single_request(&mut stream, expected_state).await {
                RequestOutcome::IgnoreNonCallback => {}
                RequestOutcome::Complete(result) => {
                    // Dropping `self` closes the TCP listener immediately (single-use).
                    return result;
                }
            }
        }
    }
}

enum RequestOutcome {
    /// Browser auxiliary requests such as `/favicon.ico` return 404 and do not abort the flow.
    IgnoreNonCallback,
    /// Callback request processed — terminate listener immediately.
    Complete(Result<AuthorizationCallback, AuthError>),
}

async fn handle_single_request(
    stream: &mut TcpStream,
    expected_state: &OAuthState,
) -> RequestOutcome {
    let mut buf = vec![0u8; MAX_REQUEST_BYTES];
    let read_res = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await;
    let Ok(Ok(bytes_read)) = read_res else {
        let _ = write_html_response(
            stream,
            400,
            "Bad Request",
            "Invalid OAuth callback request.",
        )
        .await;
        return RequestOutcome::IgnoreNonCallback;
    };
    if bytes_read == 0 {
        return RequestOutcome::IgnoreNonCallback;
    }

    let request = String::from_utf8_lossy(&buf[..bytes_read]);
    let Some(first_line) = request.lines().next() else {
        let _ = write_html_response(stream, 400, "Bad Request", "Malformed HTTP request.").await;
        return RequestOutcome::IgnoreNonCallback;
    };

    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");

    if method != "GET" {
        let _ =
            write_html_response(stream, 405, "Method Not Allowed", "Only GET is supported.").await;
        return RequestOutcome::IgnoreNonCallback;
    }

    let Ok(parsed_url) = Url::parse(&format!("http://127.0.0.1{target}")) else {
        let _ = write_html_response(stream, 400, "Bad Request", "Malformed callback target.").await;
        return RequestOutcome::IgnoreNonCallback;
    };

    if parsed_url.path() != LOOPBACK_CALLBACK_PATH {
        let _ = write_html_response(stream, 404, "Not Found", "Not found.").await;
        return RequestOutcome::IgnoreNonCallback;
    }

    let params: HashMap<String, String> = parsed_url.query_pairs().into_owned().collect();

    if let Some(err_code) = params.get("error") {
        let description = params.get("error_description").cloned();
        let _ = write_html_response(
            stream,
            200,
            "OK",
            "Authorization was cancelled or denied. You may close this browser tab.",
        )
        .await;
        tracing::warn!(error = %err_code, "OAuth loopback callback returned authorization error");
        return RequestOutcome::Complete(Err(AuthError::CallbackDenied {
            error: err_code.clone(),
            description,
        }));
    }

    let Some(received_state) = params.get("state") else {
        let _ = write_html_response(
            stream,
            400,
            "Bad Request",
            "Missing OAuth state parameter. Authentication aborted.",
        )
        .await;
        return RequestOutcome::Complete(Err(AuthError::InvalidState));
    };

    if let Err(err) = expected_state.verify(received_state) {
        let _ = write_html_response(
            stream,
            400,
            "Bad Request",
            "OAuth state mismatch detected. Authentication aborted for security.",
        )
        .await;
        tracing::warn!("OAuth loopback callback rejected due to state mismatch");
        return RequestOutcome::Complete(Err(err));
    }

    let Some(code) = params.get("code").filter(|c| !c.trim().is_empty()) else {
        let _ = write_html_response(
            stream,
            400,
            "Bad Request",
            "Missing authorization code in callback.",
        )
        .await;
        return RequestOutcome::Complete(Err(AuthError::Protocol(
            "OAuth callback did not include an authorization code".to_owned(),
        )));
    };

    let _ = write_html_response(
        stream,
        200,
        "OK",
        "Authentication received by CloneDrive. You may close this browser tab and return to the application.",
    )
    .await;

    tracing::debug!("OAuth loopback callback verified (code and state redacted)");
    RequestOutcome::Complete(Ok(AuthorizationCallback {
        code: SecretString::from(code.clone()),
    }))
}

async fn write_html_response(
    stream: &mut TcpStream,
    status_code: u16,
    reason: &str,
    message: &str,
) -> std::io::Result<()> {
    let body = format!(
        concat!(
            "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">",
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">",
            "<title>CloneDrive</title>",
            "<style>body{{font-family:system-ui,sans-serif;background:#12151b;color:#edf1f7;",
            "display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0}}",
            "main{{max-width:440px;padding:28px;border-radius:12px;background:#1d222c;",
            "border:1px solid #2c3443}}h1{{margin:0 0 12px;font-size:18px}}p{{margin:0;color:#b4beca;line-height:1.5}}</style>",
            "</head><body><main><h1>CloneDrive</h1><p>{}</p></main></body></html>"
        ),
        message
    );

    let response = format!(
        "HTTP/1.1 {status_code} {reason}\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );

    stream.write_all(response.as_bytes()).await?;
    stream.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::ExposeSecret;

    #[tokio::test]
    async fn loopback_binds_127_0_0_1_verifies_state_and_shuts_down_single_use() {
        let server = LoopbackServer::bind().await.expect("bind");
        let addr = server.local_addr();
        assert_eq!(addr.ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert!(server.redirect_uri().starts_with("http://127.0.0.1:"));

        let state = OAuthState::generate();
        let state_str = state.as_str().to_owned();

        let task = tokio::spawn(async move {
            server
                .wait_for_callback(&state, Duration::from_secs(5))
                .await
        });

        // Browser favicon request should be ignored without aborting the listener.
        let mut fav = TcpStream::connect(addr).await.expect("connect favicon");
        fav.write_all(b"GET /favicon.ico HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .expect("write favicon");
        let mut fav_resp = String::new();
        fav.read_to_string(&mut fav_resp)
            .await
            .expect("read favicon");
        assert!(fav_resp.starts_with("HTTP/1.1 404"));

        // Send valid OAuth callback.
        let mut cb = TcpStream::connect(addr).await.expect("connect callback");
        let req = format!(
            "GET /callback?code=4/0TestAuthCodeXYZ&state={state_str} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
        );
        cb.write_all(req.as_bytes()).await.expect("write callback");
        let mut cb_resp = String::new();
        cb.read_to_string(&mut cb_resp)
            .await
            .expect("read callback");
        assert!(cb_resp.starts_with("HTTP/1.1 200"));

        let result = task.await.expect("join").expect("callback ok");
        assert_eq!(result.code.expose_secret(), "4/0TestAuthCodeXYZ");

        // Single-use invariant: listener MUST now be closed.
        assert!(TcpStream::connect(addr).await.is_err());
    }

    #[tokio::test]
    async fn loopback_rejects_invalid_state_and_closes() {
        let server = LoopbackServer::bind().await.expect("bind");
        let addr = server.local_addr();
        let state = OAuthState::generate();

        let task = tokio::spawn(async move {
            server
                .wait_for_callback(&state, Duration::from_secs(5))
                .await
        });

        let mut cb = TcpStream::connect(addr).await.expect("connect");
        cb.write_all(
            b"GET /callback?code=abc&state=tampered-csrf-state HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
        )
        .await
        .expect("write");
        let mut resp = String::new();
        cb.read_to_string(&mut resp).await.expect("read");
        assert!(resp.starts_with("HTTP/1.1 400"));

        let err = task
            .await
            .expect("join")
            .expect_err("must reject invalid state");
        assert!(matches!(err, AuthError::InvalidState));
        assert!(TcpStream::connect(addr).await.is_err());
    }

    #[tokio::test]
    async fn loopback_times_out_cleanly() {
        let server = LoopbackServer::bind().await.expect("bind");
        let state = OAuthState::generate();
        let err = server
            .wait_for_callback(&state, Duration::from_millis(80))
            .await
            .expect_err("must time out");
        assert!(matches!(err, AuthError::CallbackTimeout { .. }));
    }
}
