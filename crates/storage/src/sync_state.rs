use crate::{AccountStateDb, StorageError};
use rusqlite::OptionalExtension;
use std::time::{SystemTime, UNIX_EPOCH};

/// Sync mode for a configured local sync root (`SYNC-01`, `SYNC-02`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncMode {
    Mirror,
    Selective,
}

impl SyncMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mirror => "mirror",
            Self::Selective => "selective",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StorageError> {
        match raw {
            "mirror" => Ok(Self::Mirror),
            "selective" => Ok(Self::Selective),
            other => Err(StorageError::InvalidJournalValue {
                field: "sync_roots.mode",
                value: other.to_owned(),
            }),
        }
    }
}

/// Persistent sync root configuration (`sync_roots`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncRootRecord {
    pub root_id: String,
    pub drive_id: String,
    pub remote_folder_id: String,
    pub local_path: String,
    pub mode: SyncMode,
    pub paused: bool,
    pub exclude_rules: Vec<String>,
    pub selected_subtrees: Vec<String>,
}

/// Lifecycle status of a single 3-way tracked node (`sync_state.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncNodeStatus {
    Synced,
    LocalDirty,
    RemoteDirty,
    Conflict,
    Error,
}

impl SyncNodeStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Synced => "synced",
            Self::LocalDirty => "local_dirty",
            Self::RemoteDirty => "remote_dirty",
            Self::Conflict => "conflict",
            Self::Error => "error",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StorageError> {
        match raw {
            "synced" => Ok(Self::Synced),
            "local_dirty" => Ok(Self::LocalDirty),
            "remote_dirty" => Ok(Self::RemoteDirty),
            "conflict" => Ok(Self::Conflict),
            "error" => Ok(Self::Error),
            other => Err(StorageError::InvalidJournalValue {
                field: "sync_state.status",
                value: other.to_owned(),
            }),
        }
    }
}

/// 3-way baseline state record persisted in `sync_state` (`Base` snapshot anchored by `file_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStateRecord {
    pub node_key: String,
    pub root_id: String,
    pub file_id: String,
    pub relative_path: String,
    pub local_inode: Option<u64>,
    pub local_dev: Option<u64>,
    pub base_local_mtime: Option<i64>,
    pub base_local_size: Option<u64>,
    pub base_local_sha256: Option<String>,
    pub base_remote_head_rev: Option<String>,
    pub base_remote_checksum: Option<String>,
    pub base_remote_name: Option<String>,
    pub base_remote_parent_id: Option<String>,
    pub disambiguated_name: Option<String>,
    pub status: SyncNodeStatus,
}

/// Persisted conflict record (`conflicts`, `SYNC-08`, `T-T03`, `T-R01`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictRecord {
    pub conflict_id: String,
    pub root_id: String,
    pub file_id: String,
    pub local_path: String,
    pub conflict_copy_path: String,
    pub reason: String,
    pub local_sha256: Option<String>,
    pub conflict_copy_sha256: Option<String>,
    pub local_mtime: Option<i64>,
    pub conflict_copy_mtime: Option<i64>,
    pub detected_at: i64,
    pub resolved_at: Option<i64>,
    pub resolution: Option<String>,
}

/// Local append-only sync audit record (`sync_audit_log`, `T-R01`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncAuditRecord {
    pub audit_id: i64,
    pub root_id: String,
    pub event_kind: String,
    pub file_id: Option<String>,
    pub relative_path: Option<String>,
    pub detail: String,
    pub created_at: i64,
}

/// Direction of a blocked mass-deletion batch (`T-D01`, `SYNC-09`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MassDeleteDirection {
    LocalToRemote,
    RemoteToLocal,
}

impl MassDeleteDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LocalToRemote => "local_to_remote",
            Self::RemoteToLocal => "remote_to_local",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StorageError> {
        match raw {
            "local_to_remote" => Ok(Self::LocalToRemote),
            "remote_to_local" => Ok(Self::RemoteToLocal),
            other => Err(StorageError::InvalidJournalValue {
                field: "pending_mass_deletions.direction",
                value: other.to_owned(),
            }),
        }
    }
}

/// Persisted mass-deletion circuit-breaker gate awaiting explicit confirmation (`T-D01`, `SYNC-09`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MassDeletionGateRecord {
    pub gate_id: String,
    pub root_id: String,
    pub direction: MassDeleteDirection,
    pub delete_count: usize,
    pub total_tracked: usize,
    pub affected_paths: Vec<String>,
    pub created_at: i64,
    pub confirmed_at: Option<i64>,
}

impl AccountStateDb {
    /// Creates or updates a persistent sync root under `PRAGMA synchronous = FULL`.
    pub fn upsert_sync_root(&mut self, root: &SyncRootRecord) -> Result<(), StorageError> {
        let excludes_json =
            serde_json::to_string(&root.exclude_rules).unwrap_or_else(|_| "[]".to_owned());
        let subtrees_json =
            serde_json::to_string(&root.selected_subtrees).unwrap_or_else(|_| "[]".to_owned());
        self.with_durable_transaction(|tx| {
            tx.execute(
                r"
                INSERT INTO sync_roots (
                    root_id, drive_id, remote_folder_id, local_path, mode, paused,
                    exclude_rules_json, selected_subtrees_json
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                ON CONFLICT(root_id) DO UPDATE SET
                    drive_id               = excluded.drive_id,
                    remote_folder_id       = excluded.remote_folder_id,
                    local_path             = excluded.local_path,
                    mode                   = excluded.mode,
                    paused                 = excluded.paused,
                    exclude_rules_json     = excluded.exclude_rules_json,
                    selected_subtrees_json = excluded.selected_subtrees_json
                ",
                rusqlite::params![
                    root.root_id,
                    root.drive_id,
                    root.remote_folder_id,
                    root.local_path,
                    root.mode.as_str(),
                    i32::from(root.paused),
                    excludes_json,
                    subtrees_json,
                ],
            )?;
            Ok(())
        })
    }

    /// Lists all configured sync roots for this account.
    pub fn list_sync_roots(&self) -> Result<Vec<SyncRootRecord>, StorageError> {
        let mut stmt = self.connection().prepare(
            r"
            SELECT root_id, drive_id, remote_folder_id, local_path, mode, paused,
                   exclude_rules_json, selected_subtrees_json
            FROM sync_roots
            ORDER BY local_path ASC
            ",
        )?;
        let raw_rows = stmt
            .query_map([], map_sync_root_row)?
            .collect::<Result<Vec<_>, _>>()?;
        raw_rows.into_iter().map(parse_sync_root_row).collect()
    }

    /// Fetches a single sync root by `root_id`.
    pub fn get_sync_root(&self, root_id: &str) -> Result<Option<SyncRootRecord>, StorageError> {
        let raw = self
            .connection()
            .query_row(
                r"
                SELECT root_id, drive_id, remote_folder_id, local_path, mode, paused,
                       exclude_rules_json, selected_subtrees_json
                FROM sync_roots
                WHERE root_id = ?1
                ",
                [root_id],
                map_sync_root_row,
            )
            .optional()?;
        raw.map(parse_sync_root_row).transpose()
    }

    /// Removes a sync root configuration (never deletes local or remote files on its own).
    pub fn remove_sync_root(&mut self, root_id: &str) -> Result<bool, StorageError> {
        self.with_durable_transaction(|tx| {
            let changed = tx.execute("DELETE FROM sync_roots WHERE root_id = ?1", [root_id])?;
            Ok(changed > 0)
        })
    }

    /// Pauses or resumes a single sync root (or all sync roots when `root_id` is `None`).
    pub fn set_sync_root_paused(
        &mut self,
        root_id: Option<&str>,
        paused: bool,
    ) -> Result<usize, StorageError> {
        self.with_durable_transaction(|tx| {
            let changed = if let Some(id) = root_id {
                tx.execute(
                    "UPDATE sync_roots SET paused = ?1 WHERE root_id = ?2",
                    rusqlite::params![i32::from(paused), id],
                )?
            } else {
                tx.execute(
                    "UPDATE sync_roots SET paused = ?1",
                    rusqlite::params![i32::from(paused)],
                )?
            };
            Ok(changed)
        })
    }

    /// Updates selective sync subtrees for `root_id` (`SYNC-02`).
    pub fn update_sync_root_subtrees(
        &mut self,
        root_id: &str,
        mode: SyncMode,
        selected_subtrees: &[String],
    ) -> Result<bool, StorageError> {
        let json = serde_json::to_string(selected_subtrees).unwrap_or_else(|_| "[]".to_owned());
        self.with_durable_transaction(|tx| {
            let changed = tx.execute(
                "UPDATE sync_roots SET mode = ?1, selected_subtrees_json = ?2 WHERE root_id = ?3",
                rusqlite::params![mode.as_str(), json, root_id],
            )?;
            Ok(changed > 0)
        })
    }

    /// Updates custom exclude rules for `root_id` (`SYNC-06`).
    pub fn update_sync_root_excludes(
        &mut self,
        root_id: &str,
        exclude_rules: &[String],
    ) -> Result<bool, StorageError> {
        let json = serde_json::to_string(exclude_rules).unwrap_or_else(|_| "[]".to_owned());
        self.with_durable_transaction(|tx| {
            let changed = tx.execute(
                "UPDATE sync_roots SET exclude_rules_json = ?1 WHERE root_id = ?2",
                rusqlite::params![json, root_id],
            )?;
            Ok(changed > 0)
        })
    }

    /// Upserts a 3-way `sync_state` baseline row durably (`PRAGMA synchronous = FULL`).
    pub fn upsert_sync_state(&mut self, rec: &SyncStateRecord) -> Result<(), StorageError> {
        self.with_durable_transaction(|tx| {
            tx.execute(
                r"
                INSERT INTO sync_state (
                    node_key, root_id, file_id, relative_path, local_inode, local_dev,
                    base_local_mtime, base_local_size, base_local_sha256,
                    base_remote_head_rev, base_remote_checksum, base_remote_name,
                    base_remote_parent_id, disambiguated_name, status
                ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6,
                    ?7, ?8, ?9,
                    ?10, ?11, ?12,
                    ?13, ?14, ?15
                )
                ON CONFLICT(node_key) DO UPDATE SET
                    file_id               = excluded.file_id,
                    relative_path         = excluded.relative_path,
                    local_inode           = excluded.local_inode,
                    local_dev             = excluded.local_dev,
                    base_local_mtime      = excluded.base_local_mtime,
                    base_local_size       = excluded.base_local_size,
                    base_local_sha256     = excluded.base_local_sha256,
                    base_remote_head_rev  = excluded.base_remote_head_rev,
                    base_remote_checksum  = excluded.base_remote_checksum,
                    base_remote_name      = excluded.base_remote_name,
                    base_remote_parent_id = excluded.base_remote_parent_id,
                    disambiguated_name    = excluded.disambiguated_name,
                    status                = excluded.status
                ",
                rusqlite::params![
                    rec.node_key,
                    rec.root_id,
                    rec.file_id,
                    rec.relative_path,
                    rec.local_inode
                        .map(|v| i64::try_from(v).unwrap_or(i64::MAX)),
                    rec.local_dev.map(|v| i64::try_from(v).unwrap_or(i64::MAX)),
                    rec.base_local_mtime,
                    rec.base_local_size
                        .map(|v| i64::try_from(v).unwrap_or(i64::MAX)),
                    rec.base_local_sha256,
                    rec.base_remote_head_rev,
                    rec.base_remote_checksum,
                    rec.base_remote_name,
                    rec.base_remote_parent_id,
                    rec.disambiguated_name,
                    rec.status.as_str(),
                ],
            )?;
            Ok(())
        })
    }

    /// Lists all 3-way `sync_state` rows belonging to `root_id`.
    pub fn list_sync_states_for_root(
        &self,
        root_id: &str,
    ) -> Result<Vec<SyncStateRecord>, StorageError> {
        let mut stmt = self.connection().prepare(
            r"
            SELECT node_key, root_id, file_id, relative_path, local_inode, local_dev,
                   base_local_mtime, base_local_size, base_local_sha256,
                   base_remote_head_rev, base_remote_checksum, base_remote_name,
                   base_remote_parent_id, disambiguated_name, status
            FROM sync_state
            WHERE root_id = ?1
            ORDER BY relative_path ASC
            ",
        )?;
        let rows = stmt
            .query_map([root_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<i64>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                    row.get::<_, Option<String>>(12)?,
                    row.get::<_, Option<String>>(13)?,
                    row.get::<_, String>(14)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            out.push(SyncStateRecord {
                node_key: r.0,
                root_id: r.1,
                file_id: r.2,
                relative_path: r.3,
                local_inode: r.4.and_then(|v| u64::try_from(v).ok()),
                local_dev: r.5.and_then(|v| u64::try_from(v).ok()),
                base_local_mtime: r.6,
                base_local_size: r.7.and_then(|v| u64::try_from(v).ok()),
                base_local_sha256: r.8,
                base_remote_head_rev: r.9,
                base_remote_checksum: r.10,
                base_remote_name: r.11,
                base_remote_parent_id: r.12,
                disambiguated_name: r.13,
                status: SyncNodeStatus::parse(&r.14)?,
            });
        }
        Ok(out)
    }

    /// Removes a 3-way `sync_state` baseline row by `node_key`.
    pub fn delete_sync_state(&mut self, node_key: &str) -> Result<bool, StorageError> {
        self.with_durable_transaction(|tx| {
            let changed = tx.execute("DELETE FROM sync_state WHERE node_key = ?1", [node_key])?;
            Ok(changed > 0)
        })
    }

    /// Persists a conflict record durably (`conflicts`, `SYNC-08`, `T-T03`).
    pub fn insert_conflict(&mut self, conflict: &ConflictRecord) -> Result<(), StorageError> {
        let ts = if conflict.detected_at > 0 {
            conflict.detected_at
        } else {
            unix_now_secs()
        };
        self.with_durable_transaction(|tx| {
            tx.execute(
                r"
                INSERT INTO conflicts (
                    conflict_id, root_id, file_id, local_path, conflict_copy_path,
                    reason, local_sha256, conflict_copy_sha256, local_mtime,
                    conflict_copy_mtime, detected_at, resolved_at, resolution
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                ",
                rusqlite::params![
                    conflict.conflict_id,
                    conflict.root_id,
                    conflict.file_id,
                    conflict.local_path,
                    conflict.conflict_copy_path,
                    conflict.reason,
                    conflict.local_sha256,
                    conflict.conflict_copy_sha256,
                    conflict.local_mtime,
                    conflict.conflict_copy_mtime,
                    ts,
                    conflict.resolved_at,
                    conflict.resolution,
                ],
            )?;
            Ok(())
        })
    }

    /// Lists conflict records (all or unresolved only).
    pub fn list_conflicts(
        &self,
        unresolved_only: bool,
    ) -> Result<Vec<ConflictRecord>, StorageError> {
        let sql = if unresolved_only {
            r"
            SELECT conflict_id, root_id, file_id, local_path, conflict_copy_path,
                   reason, local_sha256, conflict_copy_sha256, local_mtime,
                   conflict_copy_mtime, detected_at, resolved_at, resolution
            FROM conflicts
            WHERE resolved_at IS NULL
            ORDER BY detected_at DESC
            "
        } else {
            r"
            SELECT conflict_id, root_id, file_id, local_path, conflict_copy_path,
                   reason, local_sha256, conflict_copy_sha256, local_mtime,
                   conflict_copy_mtime, detected_at, resolved_at, resolution
            FROM conflicts
            ORDER BY detected_at DESC
            "
        };
        let mut stmt = self.connection().prepare(sql)?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ConflictRecord {
                    conflict_id: row.get(0)?,
                    root_id: row.get(1)?,
                    file_id: row.get(2)?,
                    local_path: row.get(3)?,
                    conflict_copy_path: row.get(4)?,
                    reason: row.get(5)?,
                    local_sha256: row.get(6)?,
                    conflict_copy_sha256: row.get(7)?,
                    local_mtime: row.get(8)?,
                    conflict_copy_mtime: row.get(9)?,
                    detected_at: row.get(10)?,
                    resolved_at: row.get(11)?,
                    resolution: row.get(12)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Marks a conflict resolved with the user's chosen resolution strategy (`keep_both`, `keep_local`, `keep_remote`).
    pub fn resolve_conflict(
        &mut self,
        conflict_id: &str,
        resolution: &str,
    ) -> Result<bool, StorageError> {
        let now = unix_now_secs();
        self.with_durable_transaction(|tx| {
            let changed = tx.execute(
                "UPDATE conflicts SET resolved_at = ?1, resolution = ?2 WHERE conflict_id = ?3 AND resolved_at IS NULL",
                rusqlite::params![now, resolution, conflict_id],
            )?;
            Ok(changed > 0)
        })
    }

    /// Appends an immutable local audit trail entry (`T-R01`: every conflict, mass-delete gate, and Trash action).
    pub fn append_sync_audit(
        &mut self,
        root_id: &str,
        event_kind: &str,
        file_id: Option<&str>,
        relative_path: Option<&str>,
        detail: &str,
    ) -> Result<i64, StorageError> {
        let now = unix_now_secs();
        self.with_durable_transaction(|tx| {
            tx.execute(
                r"
                INSERT INTO sync_audit_log (root_id, event_kind, file_id, relative_path, detail, created_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                ",
                rusqlite::params![root_id, event_kind, file_id, relative_path, detail, now],
            )?;
            Ok(tx.last_insert_rowid())
        })
    }

    /// Lists the most recent `limit` local sync audit trail entries (`T-R01`).
    pub fn list_sync_audit(&self, limit: usize) -> Result<Vec<SyncAuditRecord>, StorageError> {
        let mut stmt = self.connection().prepare(
            r"
            SELECT audit_id, root_id, event_kind, file_id, relative_path, detail, created_at
            FROM sync_audit_log
            ORDER BY audit_id DESC
            LIMIT ?1
            ",
        )?;
        let rows = stmt
            .query_map([i64::try_from(limit).unwrap_or(100)], |row| {
                Ok(SyncAuditRecord {
                    audit_id: row.get(0)?,
                    root_id: row.get(1)?,
                    event_kind: row.get(2)?,
                    file_id: row.get(3)?,
                    relative_path: row.get(4)?,
                    detail: row.get(5)?,
                    created_at: row.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Persists a pending mass-deletion circuit-breaker gate awaiting explicit confirmation (`T-D01`, `SYNC-09`).
    pub fn insert_mass_deletion_gate(
        &mut self,
        gate: &MassDeletionGateRecord,
    ) -> Result<(), StorageError> {
        let paths_json =
            serde_json::to_string(&gate.affected_paths).unwrap_or_else(|_| "[]".to_owned());
        let ts = if gate.created_at > 0 {
            gate.created_at
        } else {
            unix_now_secs()
        };
        self.with_durable_transaction(|tx| {
            tx.execute(
                r"
                INSERT INTO pending_mass_deletions (
                    gate_id, root_id, direction, delete_count, total_tracked,
                    affected_paths_json, created_at, confirmed_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                ",
                rusqlite::params![
                    gate.gate_id,
                    gate.root_id,
                    gate.direction.as_str(),
                    i64::try_from(gate.delete_count).unwrap_or(i64::MAX),
                    i64::try_from(gate.total_tracked).unwrap_or(i64::MAX),
                    paths_json,
                    ts,
                    gate.confirmed_at,
                ],
            )?;
            Ok(())
        })
    }

    /// Lists all unconfirmed pending mass-deletion circuit-breaker gates (`T-D01`, `SYNC-09`).
    pub fn list_pending_mass_deletion_gates(
        &self,
    ) -> Result<Vec<MassDeletionGateRecord>, StorageError> {
        let mut stmt = self.connection().prepare(
            r"
            SELECT gate_id, root_id, direction, delete_count, total_tracked,
                   affected_paths_json, created_at, confirmed_at
            FROM pending_mass_deletions
            WHERE confirmed_at IS NULL
            ORDER BY created_at DESC
            ",
        )?;
        let raw_rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, Option<i64>>(7)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut out = Vec::with_capacity(raw_rows.len());
        for r in raw_rows {
            out.push(MassDeletionGateRecord {
                gate_id: r.0,
                root_id: r.1,
                direction: MassDeleteDirection::parse(&r.2)?,
                delete_count: usize::try_from(r.3).unwrap_or(0),
                total_tracked: usize::try_from(r.4).unwrap_or(0),
                affected_paths: serde_json::from_str(&r.5).unwrap_or_default(),
                created_at: r.6,
                confirmed_at: r.7,
            });
        }
        Ok(out)
    }

    /// Confirms or rejects (cancels) a pending mass-deletion gate (`T-D01`).
    pub fn resolve_mass_deletion_gate(
        &mut self,
        gate_id: &str,
        confirmed: bool,
    ) -> Result<bool, StorageError> {
        let now = unix_now_secs();
        self.with_durable_transaction(|tx| {
            let changed = if confirmed {
                tx.execute(
                    "UPDATE pending_mass_deletions SET confirmed_at = ?1 WHERE gate_id = ?2 AND confirmed_at IS NULL",
                    rusqlite::params![now, gate_id],
                )?
            } else {
                tx.execute(
                    "DELETE FROM pending_mass_deletions WHERE gate_id = ?1 AND confirmed_at IS NULL",
                    [gate_id],
                )?
            };
            Ok(changed > 0)
        })
    }
}

type RawSyncRootRow = (String, String, String, String, String, i32, String, String);

fn map_sync_root_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawSyncRootRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
    ))
}

fn parse_sync_root_row(r: RawSyncRootRow) -> Result<SyncRootRecord, StorageError> {
    Ok(SyncRootRecord {
        root_id: r.0,
        drive_id: r.1,
        remote_folder_id: r.2,
        local_path: r.3,
        mode: SyncMode::parse(&r.4)?,
        paused: r.5 != 0,
        exclude_rules: serde_json::from_str(&r.6).unwrap_or_default(),
        selected_subtrees: serde_json::from_str(&r.7).unwrap_or_default(),
    })
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
