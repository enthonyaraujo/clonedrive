use crate::{AccountStateDb, StorageError};
use rusqlite::OptionalExtension;
use std::collections::HashMap;

/// Reserved virtual FUSE inode for mount root (`/`).
pub const FUSE_ROOT_INO: u64 = 1;
/// Reserved virtual FUSE inode for `My Drive/`.
pub const FUSE_MY_DRIVE_INO: u64 = 2;
/// Reserved virtual FUSE inode for `Shared Drives/`.
pub const FUSE_SHARED_DRIVES_INO: u64 = 3;
/// Reserved virtual FUSE inode for `Shared with me/`.
pub const FUSE_SHARED_WITH_ME_INO: u64 = 4;
/// First dynamically allocated persistent FUSE inode for cloud nodes (`>= 100`).
pub const FUSE_FIRST_DYNAMIC_INO: u64 = 100;

/// Persistent FUSE3 inode mapping row (`fuse_inodes`, `ARCHITECTURE.md` §4.2, `T7.1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuseInodeRecord {
    pub ino: u64,
    pub file_id: String,
    pub parent_ino: u64,
    pub entry_name: String,
    pub generation: u64,
}

impl AccountStateDb {
    /// Returns the persistent inode assigned to `file_id`, or allocates a new monotonic inode
    /// (`>= 100`) atomically under `PRAGMA synchronous = FULL`.
    ///
    /// If `file_id` already exists with a different `(parent_ino, entry_name)`, updates the mapping
    /// in place while preserving its stable `ino`.
    pub fn get_or_assign_fuse_inode(
        &mut self,
        file_id: &str,
        parent_ino: u64,
        entry_name: &str,
    ) -> Result<FuseInodeRecord, StorageError> {
        self.with_durable_transaction(|tx| {
            let existing = tx
                .query_row(
                    "SELECT ino, file_id, parent_ino, entry_name, generation FROM fuse_inodes WHERE file_id = ?1",
                    [file_id],
                    map_fuse_inode_row,
                )
                .optional()?;

            if let Some(mut rec) = existing {
                if rec.parent_ino != parent_ino || rec.entry_name != entry_name {
                    tx.execute(
                        "UPDATE fuse_inodes SET parent_ino = ?1, entry_name = ?2 WHERE ino = ?3",
                        rusqlite::params![
                            i64::try_from(parent_ino).unwrap_or(i64::MAX),
                            entry_name,
                            i64::try_from(rec.ino).unwrap_or(i64::MAX),
                        ],
                    )?;
                    rec.parent_ino = parent_ino;
                    entry_name.clone_into(&mut rec.entry_name);
                }
                return Ok(rec);
            }

            let max_ino: Option<i64> = tx
                .query_row("SELECT MAX(ino) FROM fuse_inodes", [], |row| row.get(0))?;
            let next_ino = max_ino
                .and_then(|v| u64::try_from(v).ok())
                .map_or(FUSE_FIRST_DYNAMIC_INO, |m| {
                    m.max(FUSE_FIRST_DYNAMIC_INO - 1).saturating_add(1)
                });

            tx.execute(
                r"
                INSERT INTO fuse_inodes (ino, file_id, parent_ino, entry_name, generation)
                VALUES (?1, ?2, ?3, ?4, 1)
                ",
                rusqlite::params![
                    i64::try_from(next_ino).unwrap_or(i64::MAX),
                    file_id,
                    i64::try_from(parent_ino).unwrap_or(i64::MAX),
                    entry_name,
                ],
            )?;

            Ok(FuseInodeRecord {
                ino: next_ino,
                file_id: file_id.to_owned(),
                parent_ino,
                entry_name: entry_name.to_owned(),
                generation: 1,
            })
        })
    }

    /// Resolves or allocates persistent FUSE inodes for an entire directory batch in a SINGLE
    /// SQLite transaction (`TS-02` 10,000+ item performance).
    ///
    /// Each element of `entries` is `(file_id, entry_name)`. Unchanged rows perform zero writes.
    pub fn get_or_assign_fuse_inodes_batch(
        &mut self,
        parent_ino: u64,
        entries: &[(String, String)],
    ) -> Result<HashMap<String, FuseInodeRecord>, StorageError> {
        if entries.is_empty() {
            return Ok(HashMap::new());
        }

        // Fast read-only check: load existing mappings for this parent first; if every entry
        // already matches `(parent_ino, entry_name)`, skip opening a write transaction entirely!
        let mut by_file_id: HashMap<String, FuseInodeRecord> = {
            let existing = self.list_fuse_children(parent_ino)?;
            existing
                .into_iter()
                .map(|rec| (rec.file_id.clone(), rec))
                .collect()
        };

        let all_matched = entries.iter().all(|(fid, name)| {
            by_file_id
                .get(fid)
                .is_some_and(|rec| rec.parent_ino == parent_ino && rec.entry_name == *name)
        });
        if all_matched {
            return Ok(by_file_id);
        }

        self.with_durable_transaction(|tx| {
            let max_ino: Option<i64> =
                tx.query_row("SELECT MAX(ino) FROM fuse_inodes", [], |row| row.get(0))?;
            let mut next_ino = max_ino
                .and_then(|v| u64::try_from(v).ok())
                .map_or(FUSE_FIRST_DYNAMIC_INO, |m| {
                    m.max(FUSE_FIRST_DYNAMIC_INO - 1).saturating_add(1)
                });

            let mut select_stmt = tx.prepare(
                "SELECT ino, file_id, parent_ino, entry_name, generation FROM fuse_inodes WHERE file_id = ?1",
            )?;
            let mut update_stmt = tx.prepare(
                "UPDATE fuse_inodes SET parent_ino = ?1, entry_name = ?2 WHERE ino = ?3",
            )?;
            let mut insert_stmt = tx.prepare(
                r"
                INSERT INTO fuse_inodes (ino, file_id, parent_ino, entry_name, generation)
                VALUES (?1, ?2, ?3, ?4, 1)
                ",
            )?;

            let parent_i64 = i64::try_from(parent_ino).unwrap_or(i64::MAX);
            for (file_id, entry_name) in entries {
                if let Some(rec) = by_file_id.get(file_id)
                    && rec.parent_ino == parent_ino
                    && rec.entry_name == *entry_name
                {
                    continue;
                }

                let existing = select_stmt
                    .query_row([file_id.as_str()], map_fuse_inode_row)
                    .optional()?;
                if let Some(mut rec) = existing {
                    if rec.parent_ino != parent_ino || rec.entry_name != *entry_name {
                        update_stmt.execute(rusqlite::params![
                            parent_i64,
                            entry_name.as_str(),
                            i64::try_from(rec.ino).unwrap_or(i64::MAX),
                        ])?;
                        rec.parent_ino = parent_ino;
                        entry_name.clone_into(&mut rec.entry_name);
                    }
                    by_file_id.insert(file_id.clone(), rec);
                } else {
                    let allocated = next_ino;
                    next_ino = next_ino.saturating_add(1);
                    insert_stmt.execute(rusqlite::params![
                        i64::try_from(allocated).unwrap_or(i64::MAX),
                        file_id.as_str(),
                        parent_i64,
                        entry_name.as_str(),
                    ])?;
                    by_file_id.insert(
                        file_id.clone(),
                        FuseInodeRecord {
                            ino: allocated,
                            file_id: file_id.clone(),
                            parent_ino,
                            entry_name: entry_name.clone(),
                            generation: 1,
                        },
                    );
                }
            }

            Ok(by_file_id)
        })
    }

    /// Looks up a persistent FUSE inode row by `ino`.
    pub fn get_fuse_inode_by_ino(&self, ino: u64) -> Result<Option<FuseInodeRecord>, StorageError> {
        let row = self
            .connection()
            .query_row(
                "SELECT ino, file_id, parent_ino, entry_name, generation FROM fuse_inodes WHERE ino = ?1",
                [i64::try_from(ino).unwrap_or(i64::MAX)],
                map_fuse_inode_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Looks up a persistent FUSE inode row by cloud `file_id`.
    pub fn get_fuse_inode_by_file_id(
        &self,
        file_id: &str,
    ) -> Result<Option<FuseInodeRecord>, StorageError> {
        let row = self
            .connection()
            .query_row(
                "SELECT ino, file_id, parent_ino, entry_name, generation FROM fuse_inodes WHERE file_id = ?1",
                [file_id],
                map_fuse_inode_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Looks up a direct child by `(parent_ino, entry_name)`.
    pub fn lookup_fuse_child(
        &self,
        parent_ino: u64,
        entry_name: &str,
    ) -> Result<Option<FuseInodeRecord>, StorageError> {
        let row = self
            .connection()
            .query_row(
                r"
                SELECT ino, file_id, parent_ino, entry_name, generation
                FROM fuse_inodes
                WHERE parent_ino = ?1 AND entry_name = ?2
                ",
                rusqlite::params![i64::try_from(parent_ino).unwrap_or(i64::MAX), entry_name],
                map_fuse_inode_row,
            )
            .optional()?;
        Ok(row)
    }

    /// Lists all mapped children under `parent_ino` ordered by `entry_name`.
    pub fn list_fuse_children(
        &self,
        parent_ino: u64,
    ) -> Result<Vec<FuseInodeRecord>, StorageError> {
        let mut stmt = self.connection().prepare(
            r"
            SELECT ino, file_id, parent_ino, entry_name, generation
            FROM fuse_inodes
            WHERE parent_ino = ?1
            ORDER BY entry_name ASC, ino ASC
            ",
        )?;
        let rows = stmt
            .query_map(
                [i64::try_from(parent_ino).unwrap_or(i64::MAX)],
                map_fuse_inode_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Updates `(parent_ino, entry_name)` for an existing inode (`rename`).
    pub fn rename_fuse_inode(
        &mut self,
        ino: u64,
        new_parent_ino: u64,
        new_entry_name: &str,
    ) -> Result<bool, StorageError> {
        self.with_durable_transaction(|tx| {
            let changed = tx.execute(
                "UPDATE fuse_inodes SET parent_ino = ?1, entry_name = ?2 WHERE ino = ?3",
                rusqlite::params![
                    i64::try_from(new_parent_ino).unwrap_or(i64::MAX),
                    new_entry_name,
                    i64::try_from(ino).unwrap_or(i64::MAX),
                ],
            )?;
            Ok(changed > 0)
        })
    }

    /// Rebinds an existing FUSE `ino` from a provisional local ID to its permanent cloud `file_id`
    /// while preserving `ino` and `generation` for active kernel dcache/open handles (`T7.3`).
    pub fn rebind_fuse_inode_file_id(
        &mut self,
        ino: u64,
        new_file_id: &str,
    ) -> Result<bool, StorageError> {
        self.with_durable_transaction(|tx| {
            let changed = tx.execute(
                "UPDATE fuse_inodes SET file_id = ?1 WHERE ino = ?2",
                rusqlite::params![new_file_id, i64::try_from(ino).unwrap_or(i64::MAX)],
            )?;
            Ok(changed > 0)
        })
    }

    /// Removes a FUSE inode mapping (e.g. after `unlink`/`rmdir` or remote deletion).
    pub fn delete_fuse_inode(&mut self, ino: u64) -> Result<bool, StorageError> {
        self.with_durable_transaction(|tx| {
            let changed = tx.execute(
                "DELETE FROM fuse_inodes WHERE ino = ?1",
                [i64::try_from(ino).unwrap_or(i64::MAX)],
            )?;
            Ok(changed > 0)
        })
    }
}

fn map_fuse_inode_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<FuseInodeRecord> {
    let ino_i64: i64 = row.get(0)?;
    let parent_i64: i64 = row.get(2)?;
    let gen_i64: i64 = row.get(4)?;
    Ok(FuseInodeRecord {
        ino: u64::try_from(ino_i64).unwrap_or(0),
        file_id: row.get(1)?,
        parent_ino: u64::try_from(parent_i64).unwrap_or(0),
        entry_name: row.get(3)?,
        generation: u64::try_from(gen_i64).unwrap_or(1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn fuse_inodes_assign_persist_lookup_rename_and_delete() {
        let tmp = TempDir::new().expect("tempdir");
        let mut db = AccountStateDb::open(&tmp.path().join("state.sqlite")).expect("open db");

        let a = db
            .get_or_assign_fuse_inode("file-a", FUSE_MY_DRIVE_INO, "doc.txt")
            .expect("assign a");
        assert_eq!(a.ino, FUSE_FIRST_DYNAMIC_INO);
        assert_eq!(a.generation, 1);

        // Re-assigning same file_id preserves stable ino
        let a2 = db
            .get_or_assign_fuse_inode("file-a", FUSE_MY_DRIVE_INO, "doc.txt")
            .expect("reassign a");
        assert_eq!(a2.ino, a.ino);

        let b = db
            .get_or_assign_fuse_inode("file-b", FUSE_MY_DRIVE_INO, "photo.png")
            .expect("assign b");
        assert_eq!(b.ino, FUSE_FIRST_DYNAMIC_INO + 1);

        assert_eq!(
            db.lookup_fuse_child(FUSE_MY_DRIVE_INO, "doc.txt")
                .expect("lookup")
                .expect("present")
                .ino,
            a.ino
        );
        assert_eq!(
            db.list_fuse_children(FUSE_MY_DRIVE_INO)
                .expect("list")
                .len(),
            2
        );

        assert!(
            db.rename_fuse_inode(a.ino, FUSE_MY_DRIVE_INO, "renamed.txt")
                .expect("rename")
        );
        assert!(
            db.lookup_fuse_child(FUSE_MY_DRIVE_INO, "doc.txt")
                .expect("old")
                .is_none()
        );
        assert_eq!(
            db.lookup_fuse_child(FUSE_MY_DRIVE_INO, "renamed.txt")
                .expect("new")
                .expect("found")
                .file_id,
            "file-a"
        );

        assert!(db.delete_fuse_inode(b.ino).expect("delete"));
        assert!(db.get_fuse_inode_by_ino(b.ino).expect("gone").is_none());
    }
}
