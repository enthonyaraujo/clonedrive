use crate::CoreError;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use uuid::Uuid;

/// Stable internal identifier for a linked Google account.
///
/// Accounts are keyed by this UUID (mapped to immutable Google `sub` / `permissionId`),
/// never by mutable email addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AccountId(Uuid);

impl AccountId {
    /// Generates a new random v4 `AccountId`.
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    /// Creates an `AccountId` from an existing UUID.
    pub const fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }

    /// Returns the underlying UUID.
    pub const fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl Default for AccountId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for AccountId {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s)
            .map(Self)
            .map_err(|err| CoreError::InvalidId {
                kind: "AccountId",
                reason: err.to_string(),
            })
    }
}

/// Validated Google Drive file or folder identifier (`file_id`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct FileId(String);

impl FileId {
    /// Validates and wraps a Google Drive `file_id`.
    pub fn new(raw: impl Into<String>) -> Result<Self, CoreError> {
        let value = raw.into();
        validate_opaque_drive_id("FileId", &value)?;
        Ok(Self(value))
    }

    /// Returns the string slice of this file ID.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns a short deterministic prefix suitable for duplicate filename disambiguation.
    pub fn short_suffix(&self) -> &str {
        let len = self.0.len().min(8);
        &self.0[..len]
    }
}

impl TryFrom<String> for FileId {
    type Error = CoreError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<FileId> for String {
    fn from(value: FileId) -> Self {
        value.0
    }
}

impl fmt::Display for FileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Validated Google Drive scope identifier (`"my_drive"` or a Shared Drive ID).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DriveId(String);

impl DriveId {
    /// Canonical identifier representing the user's personal "My Drive".
    pub const MY_DRIVE: &'static str = "my_drive";

    /// Returns the canonical `DriveId` for "My Drive".
    pub fn my_drive() -> Self {
        Self(Self::MY_DRIVE.to_owned())
    }

    /// Validates and wraps a Shared Drive ID (or `"my_drive"`).
    pub fn new(raw: impl Into<String>) -> Result<Self, CoreError> {
        let value = raw.into();
        validate_opaque_drive_id("DriveId", &value)?;
        Ok(Self(value))
    }

    /// Returns `true` if this identifier refers to personal "My Drive".
    pub fn is_my_drive(&self) -> bool {
        self.0 == Self::MY_DRIVE
    }

    /// Returns the string slice of this drive ID.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for DriveId {
    type Error = CoreError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<DriveId> for String {
    fn from(value: DriveId) -> Self {
        value.0
    }
}

impl fmt::Display for DriveId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Stable identifier for a configured local sync root.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SyncRootId(Uuid);

impl SyncRootId {
    /// Generates a new random v4 `SyncRootId`.
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    /// Returns the underlying UUID.
    pub const fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl Default for SyncRootId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for SyncRootId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Stable identifier for a persistent transfer job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JobId(Uuid);

impl JobId {
    /// Generates a new random v4 `JobId`.
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    /// Reconstructs a `JobId` from an existing UUID.
    pub const fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }

    /// Parses a `JobId` from a canonical UUID string.
    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        let parsed = Uuid::parse_str(raw).map_err(|_| CoreError::InvalidId {
            kind: "JobId",
            reason: "expected canonical UUID".to_owned(),
        })?;
        Ok(Self(parsed))
    }

    /// Returns the underlying UUID.
    pub const fn as_uuid(self) -> Uuid {
        self.0
    }
}

impl Default for JobId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

fn validate_opaque_drive_id(kind: &'static str, value: &str) -> Result<(), CoreError> {
    if value.is_empty() {
        return Err(CoreError::InvalidId {
            kind,
            reason: "identifier must not be empty".to_owned(),
        });
    }
    if value.len() > 256 {
        return Err(CoreError::InvalidId {
            kind,
            reason: "identifier exceeds 256 bytes".to_owned(),
        });
    }
    if value.contains("..")
        || value.bytes().any(|b| {
            b == b'/' || b == b'\\' || b == 0 || b.is_ascii_control() || b.is_ascii_whitespace()
        })
    {
        return Err(CoreError::InvalidId {
            kind,
            reason: "identifier contains forbidden path or control characters".to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_id_roundtrips_through_string() {
        let id = AccountId::new();
        let parsed: AccountId = id.to_string().parse().expect("valid uuid");
        assert_eq!(id, parsed);
    }

    #[test]
    fn file_id_rejects_traversal_and_control_chars() {
        assert!(FileId::new("").is_err());
        assert!(FileId::new("../etc/passwd").is_err());
        assert!(FileId::new("abc/def").is_err());
        assert!(FileId::new("abc\0def").is_err());
        assert!(FileId::new("abc def").is_err());

        let valid = FileId::new("1BxiMVs0XRA5nFMdKvBdBZjgmUUqptlbs").expect("valid file id");
        assert_eq!(valid.short_suffix(), "1BxiMVs0");
    }

    #[test]
    fn drive_id_recognizes_my_drive() {
        let my = DriveId::my_drive();
        assert!(my.is_my_drive());
        assert_eq!(my.as_str(), "my_drive");

        let shared = DriveId::new("0A_SharedDriveId123").expect("valid shared drive id");
        assert!(!shared.is_my_drive());
    }
}
