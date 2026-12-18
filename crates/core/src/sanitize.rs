use crate::{CoreError, FileId};

/// Maximum single filename component length in bytes on Linux (`NAME_MAX`).
const LINUX_NAME_MAX: usize = 255;

/// Validates and sanitizes an untrusted remote Google Drive filename (`T-T01`).
///
/// Rejects empty strings, `.`, `..`, NUL bytes, path separators (`/` and `\`),
/// ASCII control characters, and names exceeding Linux `NAME_MAX` (255 bytes).
pub fn sanitize_remote_filename(raw: &str) -> Result<String, CoreError> {
    if raw.is_empty() {
        return Err(CoreError::InvalidFileName {
            reason: "filename is empty".to_owned(),
        });
    }

    if raw == "." || raw == ".." {
        return Err(CoreError::InvalidFileName {
            reason: "dot-segment filenames are forbidden".to_owned(),
        });
    }

    if raw.contains('\0') {
        return Err(CoreError::InvalidFileName {
            reason: "filename contains NUL byte".to_owned(),
        });
    }

    if raw.contains('/') || raw.contains('\\') {
        return Err(CoreError::InvalidFileName {
            reason: "filename contains path separator".to_owned(),
        });
    }

    if raw.chars().any(char::is_control) {
        return Err(CoreError::InvalidFileName {
            reason: "filename contains control characters".to_owned(),
        });
    }

    if raw.len() > LINUX_NAME_MAX {
        return Err(CoreError::InvalidFileName {
            reason: format!("filename exceeds Linux NAME_MAX ({LINUX_NAME_MAX} bytes)"),
        });
    }

    Ok(raw.to_owned())
}

/// Produces a deterministic disambiguated filename when two remote siblings share the same name
/// (`T-T06`, `SYNC-10`): `<stem> (id-<short>).<ext>`.
pub fn disambiguate_filename(sanitized_name: &str, file_id: &FileId) -> String {
    let suffix = format!(" (id-{})", file_id.short_suffix());
    if let Some((stem, ext)) = sanitized_name.rsplit_once('.')
        && !stem.is_empty()
        && !ext.is_empty()
    {
        let max_stem_bytes = LINUX_NAME_MAX.saturating_sub(suffix.len() + 1 + ext.len());
        let trimmed_stem = truncate_utf8(stem, max_stem_bytes);
        return format!("{trimmed_stem}{suffix}.{ext}");
    }

    let max_base_bytes = LINUX_NAME_MAX.saturating_sub(suffix.len());
    let trimmed_base = truncate_utf8(sanitized_name, max_base_bytes);
    format!("{trimmed_base}{suffix}")
}

/// Validates that an external browser URL belongs to the HTTPS Google Drive / Docs allowlist
/// (`T-E03`, `T-S03`).
pub fn validate_drive_web_url(url: &str) -> Result<(), CoreError> {
    if url.chars().any(char::is_control) || url.chars().any(char::is_whitespace) {
        return Err(CoreError::InvalidUrl {
            reason: "URL contains whitespace or control characters".to_owned(),
        });
    }

    if url
        .chars()
        .any(|c| matches!(c, '"' | '\'' | '`' | '$' | ';' | '|' | '<' | '>' | '\\'))
    {
        return Err(CoreError::InvalidUrl {
            reason: "URL contains forbidden shell or delimiter metacharacters".to_owned(),
        });
    }

    let Some(rest) = url.strip_prefix("https://") else {
        return Err(CoreError::InvalidUrl {
            reason: "only https:// URLs are permitted".to_owned(),
        });
    };

    let host_and_port = rest.split('/').next().unwrap_or("");
    if host_and_port.contains('@') || host_and_port.contains(':') {
        return Err(CoreError::InvalidUrl {
            reason: "URL host must not contain userinfo or non-default port".to_owned(),
        });
    }

    let allowed = matches!(
        host_and_port,
        "drive.google.com"
            | "docs.google.com"
            | "sheets.google.com"
            | "slides.google.com"
            | "accounts.google.com"
    );

    if !allowed {
        return Err(CoreError::InvalidUrl {
            reason: format!("host '{host_and_port}' is outside the Google Drive HTTPS allowlist"),
        });
    }

    Ok(())
}

fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_rejects_path_traversal_and_special_entries() {
        for bad in [
            "",
            ".",
            "..",
            "../.bashrc",
            "foo/bar",
            "foo\\bar",
            "bad\0name",
            "line\nbreak",
        ] {
            assert!(
                sanitize_remote_filename(bad).is_err(),
                "expected '{bad:?}' to be rejected"
            );
        }
    }

    #[test]
    fn sanitize_accepts_unicode_and_spaces() {
        let name = "Relatório Financeiro 2026 (final).pdf";
        assert_eq!(sanitize_remote_filename(name).expect("valid"), name);
    }

    #[test]
    fn disambiguate_preserves_extension_and_length_cap() {
        let file_id = FileId::new("1BxiMVs0XRA5nFMdKvBdBZjgmUUqptlbs").expect("valid id");
        assert_eq!(
            disambiguate_filename("report.pdf", &file_id),
            "report (id-1BxiMVs0).pdf"
        );
        assert_eq!(
            disambiguate_filename("README", &file_id),
            "README (id-1BxiMVs0)"
        );

        let long_name = format!("{}.txt", "a".repeat(250));
        let disambiguated = disambiguate_filename(&long_name, &file_id);
        assert!(disambiguated.len() <= LINUX_NAME_MAX);
        assert!(
            std::path::Path::new(&disambiguated)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        );
    }

    #[test]
    fn drive_url_allowlist_blocks_http_and_non_google_hosts() {
        assert!(validate_drive_web_url("https://drive.google.com/file/d/123/view").is_ok());
        assert!(validate_drive_web_url("https://docs.google.com/document/d/123/edit").is_ok());
        assert!(validate_drive_web_url("http://drive.google.com/file/d/123").is_err());
        assert!(validate_drive_web_url("file:///etc/passwd").is_err());
        assert!(validate_drive_web_url("https://evil.example.com/drive.google.com").is_err());
        assert!(validate_drive_web_url("https://drive.google.com@evil.example.com/x").is_err());
    }
}
