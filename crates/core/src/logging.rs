use std::fmt;
use std::io::{self, Write};
use tracing::field::{Field, Visit};
use tracing::{Event, Metadata, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::{Context, Filter, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;

/// Replacement token emitted in place of any sensitive credential or OAuth parameter.
pub const REDACTED_PLACEHOLDER: &str = "[REDACTED]";

/// Sensitive key prefixes matched case-insensitively during log redaction (`T-I01`).
const SENSITIVE_KEYS: &[&str] = &[
    "authorization",
    "access_token",
    "refresh_token",
    "client_secret",
    "code_verifier",
    "id_token",
    "code",
    "state",
];

/// Guard returned by [`init_logging`].
#[derive(Debug)]
pub struct LogGuard {
    journald_active: bool,
}

impl LogGuard {
    /// Returns `true` if the secret-guarded `systemd-journald` layer was attached.
    pub const fn journald_active(&self) -> bool {
        self.journald_active
    }
}

/// Initializes global structured logging with mandatory secret redaction (`T-I01`).
///
/// - Standard error output ALWAYS runs through [`RedactingMakeWriter`] at every level including
///   `TRACE`.
/// - Optional `tracing-journald` integration is guarded by [`JournaldSecretGuard`] so raw events
///   containing sensitive field names or secret patterns are never forwarded unredacted to journald.
pub fn init_logging(default_level: &str, enable_journald: bool) -> LogGuard {
    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));

    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_writer(RedactingMakeWriter::stderr())
        .with_target(true)
        .with_thread_ids(false);

    let journald_layer = if enable_journald {
        tracing_journald::layer()
            .ok()
            .map(|layer| tracing_subscriber::Layer::with_filter(layer, JournaldSecretGuard))
    } else {
        None
    };

    let journald_active = journald_layer.is_some();

    let _ = tracing_subscriber::registry()
        .with(env_filter)
        .with(fmt_layer)
        .with(journald_layer)
        .try_init();

    LogGuard { journald_active }
}

/// Redacts OAuth tokens, headers, secrets, and callback parameters (`code=`, `state=`) from
/// arbitrary log text without using regex backtracking (`T-I01`).
pub fn redact_secrets(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let mut idx = 0;

    while idx < bytes.len() {
        // 1. Standalone Google OAuth access/refresh/client-secret prefixes (`ya29.`, `1//`, `GOCSPX-`).
        if (lower[idx..].starts_with("ya29.")
            || input[idx..].starts_with("1//")
            || lower[idx..].starts_with("gocspx-"))
            && is_token_boundary_before(bytes, idx)
        {
            output.push_str(REDACTED_PLACEHOLDER);
            idx = advance_secret_value(bytes, idx);
            continue;
        }

        // 2. `Bearer <token>` (case-insensitive).
        if lower[idx..].starts_with("bearer ") && is_key_boundary_before(bytes, idx) {
            output.push_str(&input[idx..idx + 7]);
            output.push_str(REDACTED_PLACEHOLDER);
            idx = advance_secret_value(bytes, idx + 7);
            continue;
        }

        // 3. Key-value pairs: `key=val`, `key: val`, `"key": "val"`, `key="val"`.
        if let Some((key_len, delim_end)) = match_sensitive_key_assignment(lower_bytes, idx) {
            // Preserve the key and delimiter (e.g. `access_token=`, `"client_secret": `).
            output.push_str(&input[idx..delim_end]);
            let val_start = delim_end;
            let (next_idx, wrapped_quote) = advance_assigned_value(bytes, val_start);
            if let Some(q) = wrapped_quote {
                output.push(q);
                output.push_str(REDACTED_PLACEHOLDER);
                output.push(q);
            } else {
                output.push_str(REDACTED_PLACEHOLDER);
            }
            debug_assert!(key_len > 0);
            idx = next_idx;
            continue;
        }

        // Advance one UTF-8 character safely.
        let ch = input[idx..].chars().next().unwrap_or('\0');
        output.push(ch);
        idx += ch.len_utf8();
    }

    output
}

fn is_key_boundary_before(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes[idx - 1];
    !(prev.is_ascii_alphanumeric() || prev == b'_')
}

fn is_token_boundary_before(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes[idx - 1];
    !prev.is_ascii_alphanumeric()
}

fn match_sensitive_key_assignment(lower_bytes: &[u8], idx: usize) -> Option<(usize, usize)> {
    if !is_key_boundary_before(lower_bytes, idx) {
        return None;
    }

    let rest = &lower_bytes[idx..];
    for key in SENSITIVE_KEYS {
        let kb = key.as_bytes();
        if !rest.starts_with(kb) {
            continue;
        }
        let mut cursor = idx + kb.len();

        // Optional closing quote if the key was JSON-quoted (`"access_token": ...`).
        if cursor < lower_bytes.len()
            && (lower_bytes[cursor] == b'"' || lower_bytes[cursor] == b'\'')
        {
            cursor += 1;
        }

        // Skip spaces before `=` or `:`.
        while cursor < lower_bytes.len() && lower_bytes[cursor] == b' ' {
            cursor += 1;
        }

        if cursor >= lower_bytes.len() {
            continue;
        }

        let delim = lower_bytes[cursor];
        // For short keys (`code`, `state`), require explicit `=` or `:` immediately (avoid prose false positives).
        let is_short_key = *key == "code" || *key == "state";
        if delim != b'='
            && (delim != b':'
                || is_short_key && cursor != idx + kb.len() && lower_bytes[idx + kb.len()] != b'"')
        {
            continue;
        }
        if delim != b'=' && delim != b':' {
            continue;
        }

        cursor += 1;
        while cursor < lower_bytes.len() && lower_bytes[cursor] == b' ' {
            cursor += 1;
        }

        return Some((kb.len(), cursor));
    }

    None
}

fn advance_assigned_value(bytes: &[u8], start: usize) -> (usize, Option<char>) {
    if start >= bytes.len() {
        return (start, None);
    }

    let first = bytes[start];
    if first == b'"' || first == b'\'' {
        let quote = first;
        let mut i = start + 1;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if bytes[i] == quote {
                return (i + 1, Some(quote as char));
            }
            i += 1;
        }
        return (bytes.len(), Some(quote as char));
    }

    // Special case: `Authorization: Bearer <token>` — capture both scheme and token.
    if bytes[start..].len() > 7 && bytes[start..start + 7].eq_ignore_ascii_case(b"bearer ") {
        let end = advance_secret_value(bytes, start + 7);
        return (end, None);
    }

    (advance_secret_value(bytes, start), None)
}

fn advance_secret_value(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace()
            || matches!(
                b,
                b'&' | b',' | b';' | b'"' | b'\'' | b')' | b']' | b'}' | b'>'
            )
        {
            break;
        }
        i += 1;
    }
    i
}

/// A `tracing_subscriber::fmt::MakeWriter` wrapper that redacts secrets from every written line.
#[derive(Debug, Clone)]
pub struct RedactingMakeWriter<M> {
    inner: M,
}

impl RedactingMakeWriter<fn() -> io::Stderr> {
    /// Creates a redacting writer targeting standard error.
    pub fn stderr() -> Self {
        Self { inner: io::stderr }
    }
}

impl<M> RedactingMakeWriter<M> {
    /// Wraps any `MakeWriter` so all formatted tracing output is redacted before emission.
    pub const fn new(inner: M) -> Self {
        Self { inner }
    }
}

impl<'a, M> MakeWriter<'a> for RedactingMakeWriter<M>
where
    M: MakeWriter<'a>,
{
    type Writer = RedactingWriter<M::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter {
            inner: self.inner.make_writer(),
            buffer: Vec::new(),
        }
    }
}

/// Buffered writer that applies [`redact_secrets`] before flushing to the underlying sink.
pub struct RedactingWriter<W: Write> {
    inner: W,
    buffer: Vec<u8>,
}

impl<W: Write> fmt::Debug for RedactingWriter<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RedactingWriter")
            .field("buffered_bytes", &self.buffer.len())
            .finish_non_exhaustive()
    }
}

impl<W: Write> RedactingWriter<W> {
    fn flush_buffer(&mut self) -> io::Result<()> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&self.buffer);
        let redacted = redact_secrets(&text);
        self.inner.write_all(redacted.as_bytes())?;
        self.buffer.clear();
        Ok(())
    }
}

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(buf);
        if buf.contains(&b'\n') {
            self.flush_buffer()?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_buffer()?;
        self.inner.flush()
    }
}

impl<W: Write> Drop for RedactingWriter<W> {
    fn drop(&mut self) {
        let _ = self.flush_buffer();
    }
}

/// Fail-closed filter attached to `tracing-journald` preventing raw events with sensitive fields
/// or secret patterns from bypassing redaction.
#[derive(Debug, Clone, Copy)]
struct JournaldSecretGuard;

impl<S: Subscriber> Filter<S> for JournaldSecretGuard {
    fn enabled(&self, _meta: &Metadata<'_>, _cx: &Context<'_, S>) -> bool {
        true
    }

    fn event_enabled(&self, event: &Event<'_>, _cx: &Context<'_, S>) -> bool {
        let mut inspector = SecretFieldInspector {
            contains_secret: false,
        };
        event.record(&mut inspector);
        !inspector.contains_secret
    }
}

struct SecretFieldInspector {
    contains_secret: bool,
}

impl SecretFieldInspector {
    fn inspect_field(&mut self, field: &Field, rendered: &str) {
        let name = field.name().to_ascii_lowercase();
        if SENSITIVE_KEYS.iter().any(|k| name.contains(k)) {
            self.contains_secret = true;
            return;
        }
        if redact_secrets(rendered) != rendered {
            self.contains_secret = true;
        }
    }
}

impl Visit for SecretFieldInspector {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.inspect_field(field, value);
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let formatted = format!("{value:?}");
        self.inspect_field(field, &formatted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::SecretString;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

    struct BufferWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for BufferWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().expect("lock").extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<'a> MakeWriter<'a> for SharedBuffer {
        type Writer = BufferWriter;

        fn make_writer(&'a self) -> Self::Writer {
            BufferWriter(Arc::clone(&self.0))
        }
    }

    #[test]
    fn redact_secrets_strips_all_sensitive_formats() {
        let sample = concat!(
            "Authorization: Bearer ya29.super-secret-access-token ",
            "refresh_token=\"1//0gSuperSecretRefresh\" ",
            "client_secret=GOCSPX-secret-value ",
            "callback=http://127.0.0.1:4242/cb?code=4/0AfSecretCode&state=nonce-secret-999 ",
            "{\"access_token\": \"tok_json_123\"}"
        );

        let redacted = redact_secrets(sample);
        for forbidden in [
            "ya29.super-secret-access-token",
            "1//0gSuperSecretRefresh",
            "GOCSPX-secret-value",
            "4/0AfSecretCode",
            "nonce-secret-999",
            "tok_json_123",
        ] {
            assert!(
                !redacted.contains(forbidden),
                "leaked secret '{forbidden}' in: {redacted}"
            );
        }
        assert!(redacted.contains(REDACTED_PLACEHOLDER));
    }

    #[test]
    fn tracing_trace_level_never_leaks_secrets() {
        let buffer = SharedBuffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(RedactingMakeWriter::new(buffer.clone()))
            .finish();

        let wrapped_secret = SecretString::from("super-secret-wrapped-token-777".to_owned());

        tracing::subscriber::with_default(subscriber, || {
            tracing::trace!(
                header = "Authorization: Bearer ya29.trace-leak-test",
                refresh_token = "1//refresh-leak-test",
                client_secret = "GOCSPX-trace-client-secret",
                callback = "http://127.0.0.1:5000/?code=authcode_xyz&state=csrf_state_abc",
                wrapped = ?wrapped_secret,
                "attempting oauth exchange with access_token=raw_access_999"
            );
        });

        let logs = String::from_utf8(buffer.0.lock().expect("lock").clone()).expect("utf8");
        for forbidden in [
            "ya29.trace-leak-test",
            "1//refresh-leak-test",
            "GOCSPX-trace-client-secret",
            "authcode_xyz",
            "csrf_state_abc",
            "raw_access_999",
            "super-secret-wrapped-token-777",
        ] {
            assert!(
                !logs.contains(forbidden),
                "TRACE log leaked secret '{forbidden}'!\nCaptured logs:\n{logs}"
            );
        }
        assert!(logs.contains(REDACTED_PLACEHOLDER));
    }
}
