/// Safe Google Drive API v3 `q` query builder.
///
/// Always escapes `\` and `'` inside string literals so untrusted user search terms or file IDs
/// cannot inject arbitrary Drive query clauses.
#[must_use]
#[derive(Debug, Default, Clone)]
pub struct DriveQuery {
    clauses: Vec<String>,
}

impl DriveQuery {
    /// Creates an empty Drive query builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends `'<parent_id>' in parents`.
    pub fn in_parent(mut self, parent_id: &str) -> Self {
        let escaped = escape_drive_literal(parent_id);
        self.clauses.push(format!("'{escaped}' in parents"));
        self
    }

    /// Appends `trashed = true` or `trashed = false`.
    pub fn trashed(mut self, value: bool) -> Self {
        self.clauses.push(format!("trashed = {value}"));
        self
    }

    /// Appends `starred = true` or `starred = false`.
    pub fn starred(mut self, value: bool) -> Self {
        self.clauses.push(format!("starred = {value}"));
        self
    }

    /// Appends `sharedWithMe = true`.
    pub fn shared_with_me(mut self) -> Self {
        self.clauses.push("sharedWithMe = true".to_owned());
        self
    }

    /// Appends `name contains '<escaped>'`.
    pub fn name_contains(mut self, needle: &str) -> Self {
        let escaped = escape_drive_literal(needle);
        self.clauses.push(format!("name contains '{escaped}'"));
        self
    }

    /// Appends `mimeType = '<escaped>'`.
    pub fn mime_type_eq(mut self, mime: &str) -> Self {
        let escaped = escape_drive_literal(mime);
        self.clauses.push(format!("mimeType = '{escaped}'"));
        self
    }

    /// Builds the final `and`-joined Drive `q` expression.
    pub fn build(self) -> String {
        self.clauses.join(" and ")
    }
}

/// Escapes `\` and `'` for Google Drive API v3 single-quoted string literals.
pub fn escape_drive_literal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_quotes_and_backslashes_in_search_terms() {
        let q = DriveQuery::new()
            .in_parent("root")
            .trashed(false)
            .name_contains("O'Reilly\\2026")
            .build();
        assert_eq!(
            q,
            "'root' in parents and trashed = false and name contains 'O\\'Reilly\\\\2026'"
        );
    }
}
