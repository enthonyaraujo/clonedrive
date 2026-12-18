use crate::{AccountStateDb, StorageError};
use clonedrive_core::{DriveId, FileId};
use rusqlite::OptionalExtension;
use std::time::{SystemTime, UNIX_EPOCH};

/// Cached Google Drive node persisted in per-account `state.sqlite` (`remote_nodes`).
///
/// Stores the verbatim remote `name` from Drive API v3 (`T-T01`); consumers materializing local
/// paths MUST pass names through `clonedrive_core::sanitize_remote_filename`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteNodeRecord {
    pub file_id: FileId,
    pub drive_id: DriveId,
    pub parent_id: Option<FileId>,
    pub name: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub md5_checksum: Option<String>,
    pub sha256_checksum: Option<String>,
    pub head_revision_id: Option<String>,
    pub version: i64,
    pub modified_time: Option<String>,
    pub viewed_by_me_time: Option<String>,
    pub trashed: bool,
    pub starred: bool,
    pub shared_with_me: bool,
    pub shortcut_target_id: Option<FileId>,
    pub shortcut_target_mime: Option<String>,
    pub web_view_link: Option<String>,
    pub thumbnail_link: Option<String>,
    pub capabilities_json: Option<String>,
    pub export_links_json: Option<String>,
    pub updated_at: i64,
}

/// Cached Google Shared Drive metadata persisted in `shared_drives`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedDriveRecord {
    pub drive_id: DriveId,
    pub name: String,
    pub updated_at: i64,
}

/// Cached account storage quota snapshot persisted in `account_quota` (`AUTH-07`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaRecord {
    pub limit_bytes: Option<u64>,
    pub usage_bytes: u64,
    pub usage_in_drive_bytes: u64,
    pub usage_in_trash_bytes: u64,
    pub updated_at: i64,
}

const SELECT_NODE_COLS: &str = r"
    file_id, drive_id, parent_id, name, mime_type, size_bytes,
    md5_checksum, sha256_checksum, head_revision_id, version,
    modified_time, viewed_by_me_time, trashed, starred, shared_with_me,
    shortcut_target_id, shortcut_target_mime, web_view_link, thumbnail_link,
    capabilities_json, export_links_json, updated_at
";

const UPSERT_NODE_SQL: &str = r"
    INSERT INTO remote_nodes (
        file_id, drive_id, parent_id, name, mime_type, size_bytes,
        md5_checksum, sha256_checksum, head_revision_id, version,
        modified_time, viewed_by_me_time, trashed, starred, shared_with_me,
        shortcut_target_id, shortcut_target_mime, web_view_link, thumbnail_link,
        capabilities_json, export_links_json, updated_at
    ) VALUES (
        ?1, ?2, ?3, ?4, ?5, ?6,
        ?7, ?8, ?9, ?10,
        ?11, ?12, ?13, ?14, ?15,
        ?16, ?17, ?18, ?19,
        ?20, ?21, ?22
    )
    ON CONFLICT(file_id) DO UPDATE SET
        drive_id             = excluded.drive_id,
        parent_id            = excluded.parent_id,
        name                 = excluded.name,
        mime_type            = excluded.mime_type,
        size_bytes           = excluded.size_bytes,
        md5_checksum         = excluded.md5_checksum,
        sha256_checksum      = excluded.sha256_checksum,
        head_revision_id     = excluded.head_revision_id,
        version              = excluded.version,
        modified_time        = excluded.modified_time,
        viewed_by_me_time    = excluded.viewed_by_me_time,
        trashed              = excluded.trashed,
        starred              = excluded.starred,
        shared_with_me       = excluded.shared_with_me,
        shortcut_target_id   = excluded.shortcut_target_id,
        shortcut_target_mime = excluded.shortcut_target_mime,
        web_view_link        = excluded.web_view_link,
        thumbnail_link       = excluded.thumbnail_link,
        capabilities_json    = excluded.capabilities_json,
        export_links_json    = excluded.export_links_json,
        updated_at           = excluded.updated_at
";

impl AccountStateDb {
    /// Inserts or updates a single remote Drive node in `remote_nodes`.
    pub fn upsert_remote_node(&self, node: &RemoteNodeRecord) -> Result<(), StorageError> {
        let now = if node.updated_at > 0 {
            node.updated_at
        } else {
            unix_now_secs()
        };
        execute_upsert(self.connection(), node, now)
    }

    /// Atomically upserts a batch of remote Drive nodes inside a single SQLite transaction using
    /// a cached prepared statement (`T9.3` — preserves full WAL durability).
    pub fn upsert_remote_nodes_batch(
        &mut self,
        nodes: &[RemoteNodeRecord],
    ) -> Result<(), StorageError> {
        if nodes.is_empty() {
            return Ok(());
        }
        let now = unix_now_secs();
        let tx = self.connection_mut().transaction()?;
        {
            let mut stmt = tx.prepare_cached(UPSERT_NODE_SQL)?;
            for node in nodes {
                let ts = if node.updated_at > 0 {
                    node.updated_at
                } else {
                    now
                };
                execute_upsert_stmt(&mut stmt, node, ts)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Fetches a cached remote node by `FileId`.
    pub fn get_remote_node(
        &self,
        file_id: &FileId,
    ) -> Result<Option<RemoteNodeRecord>, StorageError> {
        let sql = format!("SELECT {SELECT_NODE_COLS} FROM remote_nodes WHERE file_id = ?1");
        let raw = self
            .connection()
            .query_row(&sql, [file_id.as_str()], map_raw_node)
            .optional()?;
        raw.map(parse_raw_node).transpose()
    }

    /// Removes a cached remote node (for example after confirmed permanent Trash deletion).
    pub fn delete_remote_node(&self, file_id: &FileId) -> Result<bool, StorageError> {
        let affected = self.connection().execute(
            "DELETE FROM remote_nodes WHERE file_id = ?1",
            [file_id.as_str()],
        )?;
        Ok(affected > 0)
    }

    /// Lists cached children inside a folder (scoped by `drive_id` and `parent_id`).
    pub fn list_children(
        &self,
        drive_id: &DriveId,
        parent_id: Option<&FileId>,
        include_trashed: bool,
    ) -> Result<Vec<RemoteNodeRecord>, StorageError> {
        let trashed_clause = if include_trashed {
            ""
        } else {
            " AND trashed = 0"
        };

        let mut nodes = Vec::new();
        if let Some(pid) = parent_id {
            let sql = format!(
                "SELECT {SELECT_NODE_COLS} FROM remote_nodes WHERE drive_id = ?1 AND parent_id = ?2{trashed_clause} ORDER BY name COLLATE NOCASE ASC, file_id ASC"
            );
            let mut stmt = self.connection().prepare(&sql)?;
            let rows = stmt.query_map(
                rusqlite::params![drive_id.as_str(), pid.as_str()],
                map_raw_node,
            )?;
            for row in rows {
                nodes.push(parse_raw_node(row?)?);
            }
        } else {
            let sql = format!(
                "SELECT {SELECT_NODE_COLS} FROM remote_nodes WHERE drive_id = ?1 AND parent_id IS NULL{trashed_clause} ORDER BY name COLLATE NOCASE ASC, file_id ASC"
            );
            let mut stmt = self.connection().prepare(&sql)?;
            let rows = stmt.query_map([drive_id.as_str()], map_raw_node)?;
            for row in rows {
                nodes.push(parse_raw_node(row?)?);
            }
        }
        Ok(nodes)
    }

    /// Stream one consistent drive snapshot from the incremental Changes cache.
    /// Avoid an additional SELECT and file ID allocation per node.
    pub fn list_remote_nodes_for_drive(
        &self,
        drive_id: &str,
    ) -> Result<Vec<RemoteNodeRecord>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_NODE_COLS} FROM remote_nodes WHERE drive_id = ?1 ORDER BY file_id ASC"
        );
        self.query_node_list(&sql, [drive_id])
    }

    /// Lists all cached trashed items.
    pub fn list_trashed_nodes(&self) -> Result<Vec<RemoteNodeRecord>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_NODE_COLS} FROM remote_nodes WHERE trashed = 1 ORDER BY modified_time DESC, name COLLATE NOCASE ASC"
        );
        self.query_node_list(&sql, [])
    }

    /// Lists all cached non-trashed starred items.
    pub fn list_starred_nodes(&self) -> Result<Vec<RemoteNodeRecord>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_NODE_COLS} FROM remote_nodes WHERE starred = 1 AND trashed = 0 ORDER BY name COLLATE NOCASE ASC, file_id ASC"
        );
        self.query_node_list(&sql, [])
    }

    /// Lists all cached non-trashed items shared with the user.
    pub fn list_shared_with_me_nodes(&self) -> Result<Vec<RemoteNodeRecord>, StorageError> {
        let sql = format!(
            "SELECT {SELECT_NODE_COLS} FROM remote_nodes WHERE shared_with_me = 1 AND trashed = 0 ORDER BY modified_time DESC, name COLLATE NOCASE ASC"
        );
        self.query_node_list(&sql, [])
    }

    /// Lists the most recently modified/viewed cached non-trashed items.
    pub fn list_recent_nodes(&self, limit: usize) -> Result<Vec<RemoteNodeRecord>, StorageError> {
        let cap = i64::try_from(limit.max(1)).unwrap_or(100);
        let sql = format!(
            "SELECT {SELECT_NODE_COLS} FROM remote_nodes WHERE trashed = 0 ORDER BY COALESCE(viewed_by_me_time, modified_time, '') DESC, name COLLATE NOCASE ASC LIMIT ?1"
        );
        self.query_node_list(&sql, [cap])
    }

    /// Performs a local case-insensitive substring search over cached non-trashed nodes (`FM-02`).
    pub fn search_remote_nodes(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<RemoteNodeRecord>, StorageError> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let escaped = escape_like_pattern(trimmed);
        let pattern = format!("%{escaped}%");
        let cap = i64::try_from(limit.max(1)).unwrap_or(200);
        let sql = format!(
            "SELECT {SELECT_NODE_COLS} FROM remote_nodes WHERE trashed = 0 AND name LIKE ?1 ESCAPE '\\' COLLATE NOCASE ORDER BY name COLLATE NOCASE ASC, file_id ASC LIMIT ?2"
        );
        let mut stmt = self.connection().prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params![pattern, cap], map_raw_node)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(parse_raw_node(row?)?);
        }
        Ok(out)
    }

    /// Upserts a list of Shared Drives atomically.
    pub fn replace_shared_drives(
        &mut self,
        drives: &[SharedDriveRecord],
    ) -> Result<(), StorageError> {
        let now = unix_now_secs();
        let tx = self.connection_mut().transaction()?;
        tx.execute("DELETE FROM shared_drives", [])?;
        for drive in drives {
            let ts = if drive.updated_at > 0 {
                drive.updated_at
            } else {
                now
            };
            tx.execute(
                "INSERT INTO shared_drives (drive_id, name, updated_at) VALUES (?1, ?2, ?3)",
                rusqlite::params![drive.drive_id.as_str(), drive.name, ts],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Lists cached Shared Drives sorted alphabetically by name.
    pub fn list_shared_drives(&self) -> Result<Vec<SharedDriveRecord>, StorageError> {
        let mut stmt = self.connection().prepare(
            "SELECT drive_id, name, updated_at FROM shared_drives ORDER BY name COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, updated_at) = row?;
            out.push(SharedDriveRecord {
                drive_id: DriveId::new(id)?,
                name,
                updated_at,
            });
        }
        Ok(out)
    }

    /// Persists the account's storage quota snapshot (`AUTH-07`).
    pub fn save_quota(&self, quota: QuotaRecord) -> Result<(), StorageError> {
        let now = if quota.updated_at > 0 {
            quota.updated_at
        } else {
            unix_now_secs()
        };
        let limit = quota
            .limit_bytes
            .map(|v| i64::try_from(v).unwrap_or(i64::MAX));
        let usage = i64::try_from(quota.usage_bytes).unwrap_or(i64::MAX);
        let in_drive = i64::try_from(quota.usage_in_drive_bytes).unwrap_or(i64::MAX);
        let in_trash = i64::try_from(quota.usage_in_trash_bytes).unwrap_or(i64::MAX);

        self.connection().execute(
            r"
            INSERT INTO account_quota (
                singleton, limit_bytes, usage_bytes, usage_in_drive_bytes,
                usage_in_trash_bytes, updated_at
            ) VALUES (1, ?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(singleton) DO UPDATE SET
                limit_bytes          = excluded.limit_bytes,
                usage_bytes          = excluded.usage_bytes,
                usage_in_drive_bytes = excluded.usage_in_drive_bytes,
                usage_in_trash_bytes = excluded.usage_in_trash_bytes,
                updated_at           = excluded.updated_at
            ",
            rusqlite::params![limit, usage, in_drive, in_trash, now],
        )?;
        Ok(())
    }

    /// Loads the latest cached storage quota snapshot, if present.
    pub fn load_quota(&self) -> Result<Option<QuotaRecord>, StorageError> {
        self.connection()
            .query_row(
                r"
                SELECT limit_bytes, usage_bytes, usage_in_drive_bytes,
                       usage_in_trash_bytes, updated_at
                FROM account_quota
                WHERE singleton = 1
                ",
                [],
                |row| {
                    let limit: Option<i64> = row.get(0)?;
                    let usage: i64 = row.get(1)?;
                    let in_drive: i64 = row.get(2)?;
                    let in_trash: i64 = row.get(3)?;
                    let updated_at: i64 = row.get(4)?;
                    Ok(QuotaRecord {
                        limit_bytes: limit.map(|v| v.max(0) as u64),
                        usage_bytes: usage.max(0) as u64,
                        usage_in_drive_bytes: in_drive.max(0) as u64,
                        usage_in_trash_bytes: in_trash.max(0) as u64,
                        updated_at,
                    })
                },
            )
            .optional()
            .map_err(StorageError::from)
    }

    fn query_node_list<P>(
        &self,
        sql: &str,
        params: P,
    ) -> Result<Vec<RemoteNodeRecord>, StorageError>
    where
        P: rusqlite::Params,
    {
        let mut stmt = self.connection().prepare_cached(sql)?;
        let rows = stmt.query_map(params, map_raw_node)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(parse_raw_node(row?)?);
        }
        Ok(out)
    }
}

pub(crate) fn execute_upsert(
    conn: &rusqlite::Connection,
    node: &RemoteNodeRecord,
    updated_at: i64,
) -> Result<(), StorageError> {
    let mut stmt = conn.prepare_cached(UPSERT_NODE_SQL)?;
    execute_upsert_stmt(&mut stmt, node, updated_at)
}

fn execute_upsert_stmt(
    stmt: &mut rusqlite::CachedStatement<'_>,
    node: &RemoteNodeRecord,
    updated_at: i64,
) -> Result<(), StorageError> {
    stmt.execute(rusqlite::params![
        node.file_id.as_str(),
        node.drive_id.as_str(),
        node.parent_id.as_ref().map(FileId::as_str),
        node.name,
        node.mime_type,
        i64::try_from(node.size_bytes).unwrap_or(i64::MAX),
        node.md5_checksum,
        node.sha256_checksum,
        node.head_revision_id,
        node.version,
        node.modified_time,
        node.viewed_by_me_time,
        i32::from(node.trashed),
        i32::from(node.starred),
        i32::from(node.shared_with_me),
        node.shortcut_target_id.as_ref().map(FileId::as_str),
        node.shortcut_target_mime,
        node.web_view_link,
        node.thumbnail_link,
        node.capabilities_json,
        node.export_links_json,
        updated_at,
    ])?;
    Ok(())
}

struct RawRemoteNodeRow {
    file_id: String,
    drive_id: String,
    parent_id: Option<String>,
    name: String,
    mime_type: String,
    size_bytes: i64,
    md5_checksum: Option<String>,
    sha256_checksum: Option<String>,
    head_revision_id: Option<String>,
    version: i64,
    modified_time: Option<String>,
    viewed_by_me_time: Option<String>,
    trashed: i32,
    starred: i32,
    shared_with_me: i32,
    shortcut_target_id: Option<String>,
    shortcut_target_mime: Option<String>,
    web_view_link: Option<String>,
    thumbnail_link: Option<String>,
    capabilities_json: Option<String>,
    export_links_json: Option<String>,
    updated_at: i64,
}

fn map_raw_node(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawRemoteNodeRow> {
    Ok(RawRemoteNodeRow {
        file_id: row.get(0)?,
        drive_id: row.get(1)?,
        parent_id: row.get(2)?,
        name: row.get(3)?,
        mime_type: row.get(4)?,
        size_bytes: row.get(5)?,
        md5_checksum: row.get(6)?,
        sha256_checksum: row.get(7)?,
        head_revision_id: row.get(8)?,
        version: row.get(9)?,
        modified_time: row.get(10)?,
        viewed_by_me_time: row.get(11)?,
        trashed: row.get(12)?,
        starred: row.get(13)?,
        shared_with_me: row.get(14)?,
        shortcut_target_id: row.get(15)?,
        shortcut_target_mime: row.get(16)?,
        web_view_link: row.get(17)?,
        thumbnail_link: row.get(18)?,
        capabilities_json: row.get(19)?,
        export_links_json: row.get(20)?,
        updated_at: row.get(21)?,
    })
}

fn parse_raw_node(raw: RawRemoteNodeRow) -> Result<RemoteNodeRecord, StorageError> {
    Ok(RemoteNodeRecord {
        file_id: FileId::new(raw.file_id)?,
        drive_id: DriveId::new(raw.drive_id)?,
        parent_id: raw.parent_id.map(FileId::new).transpose()?,
        name: raw.name,
        mime_type: raw.mime_type,
        size_bytes: raw.size_bytes.max(0) as u64,
        md5_checksum: raw.md5_checksum,
        sha256_checksum: raw.sha256_checksum,
        head_revision_id: raw.head_revision_id,
        version: raw.version,
        modified_time: raw.modified_time,
        viewed_by_me_time: raw.viewed_by_me_time,
        trashed: raw.trashed != 0,
        starred: raw.starred != 0,
        shared_with_me: raw.shared_with_me != 0,
        shortcut_target_id: raw.shortcut_target_id.map(FileId::new).transpose()?,
        shortcut_target_mime: raw.shortcut_target_mime,
        web_view_link: raw.web_view_link,
        thumbnail_link: raw.thumbnail_link,
        capabilities_json: raw.capabilities_json,
        export_links_json: raw.export_links_json,
        updated_at: raw.updated_at,
    })
}

fn escape_like_pattern(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn sample_node(id: &str, parent: Option<&str>, name: &str) -> RemoteNodeRecord {
        RemoteNodeRecord {
            file_id: FileId::new(id).expect("file id"),
            drive_id: DriveId::my_drive(),
            parent_id: parent.map(|p| FileId::new(p).expect("parent id")),
            name: name.to_owned(),
            mime_type: "application/pdf".to_owned(),
            size_bytes: 4096,
            md5_checksum: Some("d41d8cd98f00b204e9800998ecf8427e".to_owned()),
            sha256_checksum: None,
            head_revision_id: Some("rev-1".to_owned()),
            version: 1,
            modified_time: Some("2026-12-09T12:00:00Z".to_owned()),
            viewed_by_me_time: Some("2026-12-09T12:05:00Z".to_owned()),
            trashed: false,
            starred: false,
            shared_with_me: false,
            shortcut_target_id: None,
            shortcut_target_mime: None,
            web_view_link: Some("https://drive.google.com/file/d/id/view".to_owned()),
            thumbnail_link: None,
            capabilities_json: None,
            export_links_json: None,
            updated_at: 100,
        }
    }

    #[test]
    fn drive_snapshot_is_ordered_isolated_and_observes_incremental_changes() {
        let tmp = TempDir::new().unwrap();
        let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).unwrap();
        let mut other = sample_node("other", None, "other");
        other.drive_id = DriveId::new("shared").unwrap();
        let mut b = sample_node("b", None, "second");
        let a = sample_node("a", None, "first");
        db.upsert_remote_nodes_batch(&[other, b.clone(), a.clone()])
            .unwrap();
        let drive = DriveId::my_drive();
        assert_eq!(
            db.list_remote_nodes_for_drive(drive.as_str()).unwrap(),
            vec![a.clone(), b.clone()]
        );
        b.trashed = true;
        db.apply_changes_page_atomic(
            drive.as_str(),
            &[b.clone()],
            &[a.file_id],
            "next",
            b.updated_at,
        )
        .unwrap();
        assert_eq!(
            db.list_remote_nodes_for_drive(drive.as_str()).unwrap(),
            vec![b]
        );
    }

    #[test]
    fn remote_nodes_crud_search_quota_and_shared_drives() {
        let tmp = TempDir::new().expect("tempdir");
        let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");

        let mut f1 = sample_node("file_1", Some("root"), "Relatório 2026.pdf");
        f1.starred = true;
        let mut f2 = sample_node("file_2", Some("root"), "Relatório 2026.pdf");
        f2.shared_with_me = true;
        let mut f3 = sample_node("file_3", Some("root"), "OldDraft.txt");
        f3.trashed = true;

        db.upsert_remote_nodes_batch(&[f1.clone(), f2.clone(), f3.clone()])
            .expect("batch upsert");

        let root_children = db
            .list_children(
                &DriveId::my_drive(),
                Some(&FileId::new("root").unwrap()),
                false,
            )
            .expect("list children");
        assert_eq!(
            root_children.len(),
            2,
            "duplicate names preserved by file_id"
        );

        assert_eq!(db.list_starred_nodes().expect("starred").len(), 1);
        assert_eq!(db.list_shared_with_me_nodes().expect("shared").len(), 1);
        assert_eq!(db.list_trashed_nodes().expect("trashed").len(), 1);

        let hits = db.search_remote_nodes("relatório", 10).expect("search");
        assert_eq!(hits.len(), 2);

        db.replace_shared_drives(&[SharedDriveRecord {
            drive_id: DriveId::new("0A_Engineering").unwrap(),
            name: "Engineering".to_owned(),
            updated_at: 200,
        }])
        .expect("save shared drives");
        assert_eq!(db.list_shared_drives().expect("list drives").len(), 1);

        db.save_quota(QuotaRecord {
            limit_bytes: Some(15_000_000_000),
            usage_bytes: 2_500_000_000,
            usage_in_drive_bytes: 2_000_000_000,
            usage_in_trash_bytes: 500_000_000,
            updated_at: 300,
        })
        .expect("save quota");
        let q = db.load_quota().expect("load quota").expect("quota exists");
        assert_eq!(q.usage_bytes, 2_500_000_000);

        assert!(db.delete_remote_node(&f3.file_id).expect("delete"));
        assert_eq!(db.list_trashed_nodes().expect("trashed empty").len(), 0);
    }
}
