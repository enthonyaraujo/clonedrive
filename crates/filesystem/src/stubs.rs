use crate::FilesystemError;
use clonedrive_core::validate_drive_web_url;
use serde::{Deserialize, Serialize};

/// Google Docs native MIME type.
pub const GOOGLE_DOC_MIME: &str = "application/vnd.google-apps.document";
/// Google Sheets native MIME type.
pub const GOOGLE_SHEET_MIME: &str = "application/vnd.google-apps.spreadsheet";
/// Google Slides native MIME type.
pub const GOOGLE_SLIDES_MIME: &str = "application/vnd.google-apps.presentation";
/// Google Drawings native MIME type.
pub const GOOGLE_DRAWING_MIME: &str = "application/vnd.google-apps.drawing";
/// Google Forms native MIME type.
pub const GOOGLE_FORM_MIME: &str = "application/vnd.google-apps.form";

/// Read-only JSON payload synthesized for native Google Workspace virtual stubs (`VFS-07`, `T7.2`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceStubPayload {
    pub doc_id: String,
    pub name: String,
    pub mime_type: String,
    pub url: String,
    pub read_only: bool,
}

/// Returns the deterministic virtual stub extension for a native Google Workspace document MIME type.
///
/// Folders and binary files return `None`.
pub fn workspace_stub_extension(mime_type: &str) -> Option<&'static str> {
    match mime_type {
        GOOGLE_DOC_MIME => Some(".gdoc"),
        GOOGLE_SHEET_MIME => Some(".gsheet"),
        GOOGLE_SLIDES_MIME => Some(".gslides"),
        GOOGLE_DRAWING_MIME => Some(".gdraw"),
        GOOGLE_FORM_MIME => Some(".gform"),
        _ => None,
    }
}

/// Returns `true` if `mime_type` is represented as a read-only virtual Workspace stub in FUSE3.
pub fn is_workspace_stub_mime(mime_type: &str) -> bool {
    workspace_stub_extension(mime_type).is_some()
}

/// Appends the canonical Workspace stub extension (e.g., `.gdoc`, `.gsheet`, `.gslides`) when
/// `sanitized_name` does not already carry it (case-insensitive).
pub fn apply_workspace_stub_extension(sanitized_name: &str, mime_type: &str) -> String {
    let Some(ext) = workspace_stub_extension(mime_type) else {
        return sanitized_name.to_owned();
    };
    if sanitized_name
        .to_ascii_lowercase()
        .ends_with(&ext.to_ascii_lowercase())
    {
        sanitized_name.to_owned()
    } else {
        format!("{sanitized_name}{ext}")
    }
}

/// Resolves and strictly validates a safe HTTPS Google Workspace URL (`T-E03`).
///
/// Security invariants:
/// - Accepts `web_view_link` ONLY if `validate_drive_web_url` confirms `https://` on an allowlisted
///   Google Docs/Drive host with zero control characters or credentials.
/// - Rejects `javascript:`, `file://`, `http://`, shell metacharacters, or untrusted hosts and
///   falls back to a validated canonical `https://docs.google.com/...` URL.
pub fn canonical_workspace_web_url(
    file_id: &str,
    mime_type: &str,
    web_view_link: Option<&str>,
) -> Result<String, FilesystemError> {
    if let Some(link) = web_view_link {
        let trimmed = link.trim();
        if !trimmed.is_empty() && validate_drive_web_url(trimmed).is_ok() {
            return Ok(trimmed.to_owned());
        }
    }

    let safe_id = file_id.trim();
    if safe_id.is_empty()
        || !safe_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(FilesystemError::Other(format!(
            "refusing to synthesize Workspace stub URL for invalid file_id '{safe_id}'"
        )));
    }

    let candidate = match mime_type {
        GOOGLE_DOC_MIME => format!("https://docs.google.com/document/d/{safe_id}/edit"),
        GOOGLE_SHEET_MIME => format!("https://docs.google.com/spreadsheets/d/{safe_id}/edit"),
        GOOGLE_SLIDES_MIME => format!("https://docs.google.com/presentation/d/{safe_id}/edit"),
        GOOGLE_DRAWING_MIME => format!("https://docs.google.com/drawings/d/{safe_id}/edit"),
        GOOGLE_FORM_MIME => format!("https://docs.google.com/forms/d/{safe_id}/edit"),
        _ => format!("https://drive.google.com/file/d/{safe_id}/view"),
    };
    validate_drive_web_url(&candidate)?;
    Ok(candidate)
}

/// Builds deterministic UTF-8 JSON bytes for a read-only Google Workspace virtual stub (`VFS-07`).
///
/// Used by both `getattr` (exact `size`) and `read` (exact bytes) so POSIX readers never observe
/// mismatched file sizes or trigger network downloads.
pub fn build_workspace_stub_bytes(
    file_id: &str,
    name: &str,
    mime_type: &str,
    web_view_link: Option<&str>,
) -> Result<Vec<u8>, FilesystemError> {
    let url = canonical_workspace_web_url(file_id, mime_type, web_view_link)?;
    let payload = WorkspaceStubPayload {
        doc_id: file_id.to_owned(),
        name: name.to_owned(),
        mime_type: mime_type.to_owned(),
        url,
        read_only: true,
    };
    let mut bytes =
        serde_json::to_vec_pretty(&payload).map_err(|e| FilesystemError::Other(e.to_string()))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Parses and validates a Workspace stub file before launching the browser (`T-E03`).
///
/// Strictly rejects any stub whose `url` fails [`validate_drive_web_url`].
pub fn parse_and_validate_workspace_stub(
    raw_bytes: &[u8],
) -> Result<WorkspaceStubPayload, FilesystemError> {
    let payload: WorkspaceStubPayload = serde_json::from_slice(raw_bytes)
        .map_err(|e| FilesystemError::Other(format!("invalid workspace stub JSON: {e}")))?;
    validate_drive_web_url(&payload.url)?;
    Ok(payload)
}

/// Validates a Workspace stub file (`T-E03`) and opens its HTTPS Google Docs/Drive URL in the
/// user's default browser without invoking a shell (`open::that_detached`).
pub fn open_workspace_stub_in_browser(raw_bytes: &[u8]) -> Result<String, FilesystemError> {
    let payload = parse_and_validate_workspace_stub(raw_bytes)?;
    open::that_detached(&payload.url)
        .map_err(|e| FilesystemError::Other(format!("failed to launch browser: {e}")))?;
    Ok(payload.url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_stub_validates_urls_and_rejects_malicious_payloads() {
        let bytes = build_workspace_stub_bytes(
            "doc_abc_123",
            "Architecture Spec",
            GOOGLE_DOC_MIME,
            Some("https://docs.google.com/document/d/doc_abc_123/edit"),
        )
        .expect("build stub");
        let parsed = parse_and_validate_workspace_stub(&bytes).expect("parse valid stub");
        assert_eq!(parsed.doc_id, "doc_abc_123");
        assert_eq!(
            parsed.url,
            "https://docs.google.com/document/d/doc_abc_123/edit"
        );
        assert!(parsed.read_only);

        // Malicious webViewLink in cloud metadata must be ignored in favor of safe canonical URL
        let fallback_bytes = build_workspace_stub_bytes(
            "sheet_99",
            "Budget",
            GOOGLE_SHEET_MIME,
            Some("javascript:alert(1)"),
        )
        .expect("fallback safe stub");
        let fallback = parse_and_validate_workspace_stub(&fallback_bytes).expect("valid fallback");
        assert_eq!(
            fallback.url,
            "https://docs.google.com/spreadsheets/d/sheet_99/edit"
        );

        // Tampered stub on disk with malicious URL MUST be rejected before browser launch (T-E03)
        for evil in [
            r#"{"doc_id":"1","name":"x","mime_type":"application/vnd.google-apps.document","url":"file:///etc/passwd","read_only":true}"#,
            r#"{"doc_id":"1","name":"x","mime_type":"application/vnd.google-apps.document","url":"http://docs.google.com/document/d/1/edit","read_only":true}"#,
            r#"{"doc_id":"1","name":"x","mime_type":"application/vnd.google-apps.document","url":"javascript:alert(1)","read_only":true}"#,
            r#"{"doc_id":"1","name":"x","mime_type":"application/vnd.google-apps.document","url":"https://evil.example.com/phish","read_only":true}"#,
            r#"{"doc_id":"1","name":"x","mime_type":"application/vnd.google-apps.document","url":"https://docs.google.com/d/1;rm -rf /","read_only":true}"#,
        ] {
            assert!(
                parse_and_validate_workspace_stub(evil.as_bytes()).is_err(),
                "T-E03: malicious URL must be rejected: {evil}"
            );
        }
    }

    #[test]
    fn workspace_stub_extensions_are_deterministic() {
        assert_eq!(
            apply_workspace_stub_extension("Roadmap", GOOGLE_DOC_MIME),
            "Roadmap.gdoc"
        );
        assert_eq!(
            apply_workspace_stub_extension("Roadmap.gdoc", GOOGLE_DOC_MIME),
            "Roadmap.gdoc"
        );
        assert_eq!(
            apply_workspace_stub_extension("Budget", GOOGLE_SHEET_MIME),
            "Budget.gsheet"
        );
        assert_eq!(
            apply_workspace_stub_extension("Deck", GOOGLE_SLIDES_MIME),
            "Deck.gslides"
        );
        assert_eq!(
            apply_workspace_stub_extension("photo.png", "image/png"),
            "photo.png"
        );
    }
}
