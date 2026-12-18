use crate::remote_nodes::execute_upsert;
use crate::{AccountStateDb, RemoteNodeRecord, StorageError};
use clonedrive_core::FileId;
use rusqlite::OptionalExtension;
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

/// Per-drive Google Drive Changes API v3 cursor persisted in `change_cursors` (`SYNC-03`, `FM-10`).
///
/// `"my_drive"` tracks My Drive independently from each Shared Drive (`drive_id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeCursorRecord {
    pub drive_id: String,
    pub start_page_token: String,
    pub last_poll_at: i64,
    pub last_full_reconcile_at: Option<i64>,
}

/// Summary statistics from an atomic full-drive periodic reconciliation (`SYNC-12`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FullReconcileStats {
    pub total_remote_nodes: usize,
    pub added_or_updated: usize,
    pub removed_orphans: usize,
}

impl AccountStateDb {
    /// Reads the persisted `startPageToken` cursor for `drive_id` (`"my_drive"` or Shared Drive ID).
    pub fn get_change_cursor(
        &self,
        drive_id: &str,
    ) -> Result<Option<ChangeCursorRecord>, StorageError> {
        self.connection()
            .query_row(
                r"
                SELECT drive_id, start_page_token, last_poll_at, last_full_reconcile_at
                FROM change_cursors
                WHERE drive_id = ?1
                ",
                [drive_id],
                |row| {
                    Ok(ChangeCursorRecord {
                        drive_id: row.get(0)?,
                        start_page_token: row.get(1)?,
                        last_poll_at: row.get(2)?,
                        last_full_reconcile_at: row.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(StorageError::from)
    }

    /// Lists all persisted per-drive `change_cursors`.
    pub fn list_change_cursors(&self) -> Result<Vec<ChangeCursorRecord>, StorageError> {
        let mut stmt = self.connection().prepare(
            r"
            SELECT drive_id, start_page_token, last_poll_at, last_full_reconcile_at
            FROM change_cursors
            ORDER BY drive_id ASC
            ",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ChangeCursorRecord {
                    drive_id: row.get(0)?,
                    start_page_token: row.get(1)?,
                    last_poll_at: row.get(2)?,
                    last_full_reconcile_at: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Inserts or updates a per-drive change cursor durably (`PRAGMA synchronous = FULL`).
    pub fn upsert_change_cursor(
        &mut self,
        drive_id: &str,
        start_page_token: &str,
        last_poll_at: i64,
        last_full_reconcile_at: Option<i64>,
    ) -> Result<(), StorageError> {
        let poll_ts = if last_poll_at > 0 {
            last_poll_at
        } else {
            unix_now_secs()
        };
        self.with_durable_transaction(|tx| {
            tx.execute(
                r"
                INSERT INTO change_cursors (drive_id, start_page_token, last_poll_at, last_full_reconcile_at)
                VALUES (?1, ?2, ?3, ?4)
                ON CONFLICT(drive_id) DO UPDATE SET
                    start_page_token       = excluded.start_page_token,
                    last_poll_at           = excluded.last_poll_at,
                    last_full_reconcile_at = COALESCE(excluded.last_full_reconcile_at, change_cursors.last_full_reconcile_at)
                ",
                rusqlite::params![drive_id, start_page_token, poll_ts, last_full_reconcile_at],
            )?;
            Ok(())
        })
    }

    /// Atomically applies one page of `changes.list` updates and removals AND advances
    /// `change_cursors.start_page_token` inside a single durable WAL transaction (`T5.2` rule).
    ///
    /// **Non-negotiable invariant:** `start_page_token` is NEVER persisted unless every node upsert
    /// and every `removed=true` deletion on the page commits cleanly.
    pub fn apply_changes_page_atomic(
        &mut self,
        drive_id: &str,
        upserts: &[RemoteNodeRecord],
        removals: &[FileId],
        next_or_new_token: &str,
        poll_at: i64,
    ) -> Result<(), StorageError> {
        let ts = if poll_at > 0 {
            poll_at
        } else {
            unix_now_secs()
        };
        self.with_durable_transaction(|tx| {
            for node in upserts {
                let node_ts = if node.updated_at > 0 {
                    node.updated_at
                } else {
                    ts
                };
                execute_upsert(tx, node, node_ts)?;
            }
            for file_id in removals {
                tx.execute(
                    "DELETE FROM remote_nodes WHERE file_id = ?1 AND drive_id = ?2",
                    rusqlite::params![file_id.as_str(), drive_id],
                )?;
            }
            tx.execute(
                r"
                INSERT INTO change_cursors (drive_id, start_page_token, last_poll_at, last_full_reconcile_at)
                VALUES (?1, ?2, ?3, NULL)
                ON CONFLICT(drive_id) DO UPDATE SET
                    start_page_token = excluded.start_page_token,
                    last_poll_at     = excluded.last_poll_at
                ",
                rusqlite::params![drive_id, next_or_new_token, ts],
            )?;
            Ok(())
        })
    }

    /// Atomically replaces the cached `remote_nodes` snapshot for a SINGLE `drive_id` (`"my_drive"`
    /// or one Shared Drive ID), removes stale orphan rows for that drive only, and records both the
    /// refreshed `start_page_token` and `last_full_reconcile_at` (`SYNC-12`, expired token recovery).
    pub fn replace_drive_snapshot_atomic(
        &mut self,
        drive_id: &str,
        snapshot_nodes: &[RemoteNodeRecord],
        new_start_page_token: &str,
        reconciled_at: i64,
    ) -> Result<FullReconcileStats, StorageError> {
        let ts = if reconciled_at > 0 {
            reconciled_at
        } else {
            unix_now_secs()
        };
        let keep_ids: HashSet<&str> = snapshot_nodes.iter().map(|n| n.file_id.as_str()).collect();

        self.with_durable_transaction(|tx| {
            let existing_ids: Vec<String> = {
                let mut stmt =
                    tx.prepare("SELECT file_id FROM remote_nodes WHERE drive_id = ?1")?;
                stmt.query_map([drive_id], |r| r.get::<_, String>(0))?
                    .collect::<Result<Vec<_>, _>>()?
            };

            let mut removed_orphans = 0_usize;
            for old_id in existing_ids {
                if !keep_ids.contains(old_id.as_str()) {
                    tx.execute(
                        "DELETE FROM remote_nodes WHERE file_id = ?1 AND drive_id = ?2",
                        rusqlite::params![old_id, drive_id],
                    )?;
                    removed_orphans += 1;
                }
            }

            for node in snapshot_nodes {
                let node_ts = if node.updated_at > 0 {
                    node.updated_at
                } else {
                    ts
                };
                execute_upsert(tx, node, node_ts)?;
            }

            tx.execute(
                r"
                INSERT INTO change_cursors (drive_id, start_page_token, last_poll_at, last_full_reconcile_at)
                VALUES (?1, ?2, ?3, ?3)
                ON CONFLICT(drive_id) DO UPDATE SET
                    start_page_token       = excluded.start_page_token,
                    last_poll_at           = excluded.last_poll_at,
                    last_full_reconcile_at = excluded.last_full_reconcile_at
                ",
                rusqlite::params![drive_id, new_start_page_token, ts],
            )?;

            Ok(FullReconcileStats {
                total_remote_nodes: snapshot_nodes.len(),
                added_or_updated: snapshot_nodes.len(),
                removed_orphans,
            })
        })
    }

    /// Lists all cached `remote_nodes` belonging strictly to `drive_id` (`"my_drive"` or Shared Drive ID).
    pub fn list_remote_nodes_for_drive(
        &self,
        drive_id: &str,
    ) -> Result<Vec<RemoteNodeRecord>, StorageError> {
        let mut stmt = self.connection().prepare(
            r"
            SELECT file_id
            FROM remote_nodes
            WHERE drive_id = ?1
            ORDER BY file_id ASC
            ",
        )?;
        let ids: Vec<String> = stmt
            .query_map([drive_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut nodes = Vec::with_capacity(ids.len());
        for raw_id in ids {
            if let Ok(fid) = FileId::new(raw_id)
                && let Some(node) = self.get_remote_node(&fid)?
            {
                nodes.push(node);
            }
        }
        Ok(nodes)
    }
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}
