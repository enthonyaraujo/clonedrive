use crate::StorageError;
use rusqlite::{Connection, OptionalExtension};

/// A single versioned, transactional SQLite schema migration.
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    /// Monotonically increasing schema version starting at `1`.
    pub version: u32,
    /// Human-readable migration name recorded in `schema_migrations`.
    pub name: &'static str,
    /// SQL statements executed inside a single transaction.
    pub sql: &'static str,
}

/// Migrations for the global accounts registry (`~/.local/state/clonedrive/accounts.sqlite`).
///
/// Strictly metadata only — OAuth tokens and secrets are NEVER stored in SQLite.
pub const REGISTRY_MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial_accounts_registry",
        sql: r"
            CREATE TABLE IF NOT EXISTS accounts (
                account_id       TEXT PRIMARY KEY NOT NULL,
                google_sub       TEXT UNIQUE NOT NULL,
                email            TEXT NOT NULL,
                display_name     TEXT NOT NULL,
                auth_mode        TEXT NOT NULL CHECK (auth_mode IN ('personal_testing', 'byoc', 'verified_bundled')),
                created_at       INTEGER NOT NULL,
                updated_at       INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_accounts_email ON accounts(email);
        ",
    },
    Migration {
        version: 2,
        name: "accounts_auth_lifecycle_columns",
        sql: r"
            ALTER TABLE accounts ADD COLUMN auth_state TEXT NOT NULL DEFAULT 'authenticated'
                CHECK (auth_state IN ('authenticated', 'reauth_required', 'signed_out'));
            ALTER TABLE accounts ADD COLUMN last_auth_error TEXT;
        ",
    },
    Migration {
        version: 3,
        name: "accounts_official_auth_modes",
        sql: r"
            CREATE TABLE accounts_v3 (
                account_id       TEXT PRIMARY KEY NOT NULL,
                google_sub       TEXT UNIQUE NOT NULL,
                email            TEXT NOT NULL,
                display_name     TEXT NOT NULL,
                auth_mode        TEXT NOT NULL CHECK (auth_mode IN ('official_testing', 'official_production', 'personal_testing', 'byoc', 'verified_bundled')),
                created_at       INTEGER NOT NULL,
                updated_at       INTEGER NOT NULL,
                auth_state       TEXT NOT NULL DEFAULT 'authenticated'
                    CHECK (auth_state IN ('authenticated', 'reauth_required', 'signed_out')),
                last_auth_error  TEXT
            );
            INSERT INTO accounts_v3 (
                account_id, google_sub, email, display_name, auth_mode,
                created_at, updated_at, auth_state, last_auth_error
            )
            SELECT
                account_id, google_sub, email, display_name, auth_mode,
                created_at, updated_at, auth_state, last_auth_error
            FROM accounts;
            DROP TABLE accounts;
            ALTER TABLE accounts_v3 RENAME TO accounts;
            CREATE INDEX IF NOT EXISTS idx_accounts_email ON accounts(email);
        ",
    },
];

/// Migrations for each isolated per-account database (`accounts/<uuid>/state.sqlite`).
pub const ACCOUNT_STATE_MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial_account_state_and_storage_journal",
        sql: r"
        CREATE TABLE IF NOT EXISTS remote_nodes (
            file_id            TEXT PRIMARY KEY NOT NULL,
            drive_id           TEXT NOT NULL,
            parent_id          TEXT,
            name               TEXT NOT NULL,
            mime_type          TEXT NOT NULL,
            size_bytes         INTEGER NOT NULL DEFAULT 0,
            md5_checksum       TEXT,
            sha256_checksum    TEXT,
            head_revision_id   TEXT,
            version            INTEGER NOT NULL DEFAULT 0,
            modified_time      TEXT,
            trashed            INTEGER NOT NULL DEFAULT 0 CHECK (trashed IN (0, 1)),
            starred            INTEGER NOT NULL DEFAULT 0 CHECK (starred IN (0, 1)),
            shared_with_me     INTEGER NOT NULL DEFAULT 0 CHECK (shared_with_me IN (0, 1)),
            shortcut_target_id TEXT,
            capabilities_json  TEXT,
            export_links_json  TEXT,
            updated_at         INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_remote_nodes_parent ON remote_nodes(drive_id, parent_id);
        CREATE INDEX IF NOT EXISTS idx_remote_nodes_trashed ON remote_nodes(trashed);

        CREATE TABLE IF NOT EXISTS sync_roots (
            root_id            TEXT PRIMARY KEY NOT NULL,
            remote_folder_id   TEXT NOT NULL,
            local_path         TEXT UNIQUE NOT NULL,
            mode               TEXT NOT NULL CHECK (mode IN ('mirror', 'selective')),
            paused             INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
            exclude_rules_json TEXT NOT NULL DEFAULT '[]'
        );

        CREATE TABLE IF NOT EXISTS sync_state (
            node_key             TEXT PRIMARY KEY NOT NULL,
            root_id              TEXT NOT NULL REFERENCES sync_roots(root_id) ON DELETE CASCADE,
            file_id              TEXT NOT NULL,
            relative_path        TEXT NOT NULL,
            local_inode          INTEGER,
            local_dev            INTEGER,
            base_local_mtime     INTEGER,
            base_local_size      INTEGER,
            base_local_sha256    TEXT,
            base_remote_head_rev TEXT,
            base_remote_checksum TEXT,
            base_remote_name     TEXT,
            base_remote_parent_id TEXT,
            disambiguated_name   TEXT,
            status               TEXT NOT NULL CHECK (status IN ('synced', 'local_dirty', 'remote_dirty', 'conflict', 'error'))
        );
        CREATE INDEX IF NOT EXISTS idx_sync_state_root_file ON sync_state(root_id, file_id);
        CREATE INDEX IF NOT EXISTS idx_sync_state_root_path ON sync_state(root_id, relative_path);

        CREATE TABLE IF NOT EXISTS change_cursors (
            drive_id               TEXT PRIMARY KEY NOT NULL,
            start_page_token       TEXT NOT NULL,
            last_poll_at           INTEGER NOT NULL,
            last_full_reconcile_at INTEGER
        );

        CREATE TABLE IF NOT EXISTS transfer_jobs (
            job_id                TEXT PRIMARY KEY NOT NULL,
            direction             TEXT NOT NULL CHECK (direction IN ('upload', 'download', 'export')),
            file_id               TEXT NOT NULL,
            local_path            TEXT NOT NULL,
            total_bytes           INTEGER NOT NULL DEFAULT 0,
            transferred_bytes     INTEGER NOT NULL DEFAULT 0,
            chunk_size            INTEGER NOT NULL,
            resumable_session_uri TEXT,
            expected_sha256       TEXT,
            priority              INTEGER NOT NULL DEFAULT 0,
            state                 TEXT NOT NULL CHECK (state IN ('queued', 'active', 'paused', 'failed', 'completed', 'cancelled')),
            attempt_count         INTEGER NOT NULL DEFAULT 0,
            next_retry_at         INTEGER,
            last_error            TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_transfer_jobs_state_priority ON transfer_jobs(state, priority DESC);

        CREATE TABLE IF NOT EXISTS cache_entries (
            file_id          TEXT PRIMARY KEY NOT NULL,
            blob_path        TEXT NOT NULL,
            size_bytes       INTEGER NOT NULL DEFAULT 0,
            hydrated_bitmap  BLOB NOT NULL DEFAULT X'',
            pinned           INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
            dirty            INTEGER NOT NULL DEFAULT 0 CHECK (dirty IN (0, 1)),
            evicting         INTEGER NOT NULL DEFAULT 0 CHECK (evicting IN (0, 1)),
            dirty_base_rev   TEXT,
            last_accessed_at INTEGER NOT NULL,
            verified_sha256  TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_cache_entries_lru ON cache_entries(pinned, dirty, last_accessed_at);

        CREATE TABLE IF NOT EXISTS conflicts (
            conflict_id        TEXT PRIMARY KEY NOT NULL,
            file_id            TEXT NOT NULL,
            local_path         TEXT NOT NULL,
            conflict_copy_path TEXT NOT NULL,
            reason             TEXT NOT NULL,
            detected_at        INTEGER NOT NULL,
            resolved_at        INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_conflicts_unresolved ON conflicts(resolved_at);

        CREATE TABLE IF NOT EXISTS fuse_inodes (
            ino        INTEGER PRIMARY KEY NOT NULL,
            file_id    TEXT UNIQUE NOT NULL,
            parent_ino INTEGER NOT NULL,
            entry_name TEXT NOT NULL,
            generation INTEGER NOT NULL DEFAULT 1
        );
        CREATE INDEX IF NOT EXISTS idx_fuse_inodes_parent ON fuse_inodes(parent_ino, entry_name);

        CREATE TABLE IF NOT EXISTS storage_journal (
            op_id           TEXT PRIMARY KEY NOT NULL,
            op_type         TEXT NOT NULL CHECK (op_type IN (
                                'download_commit',
                                'cache_hydrate',
                                'cache_write_dirty',
                                'cache_evict',
                                'mirror_materialize'
                            )),
            file_id         TEXT NOT NULL,
            staging_path    TEXT,
            target_path     TEXT NOT NULL,
            expected_sha256 TEXT,
            state           TEXT NOT NULL CHECK (state IN ('preparing', 'staged', 'committed', 'cleaning')),
            created_at      INTEGER NOT NULL,
            updated_at      INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_storage_journal_state ON storage_journal(state);
    ",
    },
    Migration {
        version: 2,
        name: "remote_nodes_file_manager_metadata_and_thumbnails",
        sql: r"
        ALTER TABLE remote_nodes ADD COLUMN web_view_link TEXT;
        ALTER TABLE remote_nodes ADD COLUMN thumbnail_link TEXT;
        ALTER TABLE remote_nodes ADD COLUMN shortcut_target_mime TEXT;
        ALTER TABLE remote_nodes ADD COLUMN viewed_by_me_time TEXT;
        CREATE INDEX IF NOT EXISTS idx_remote_nodes_name ON remote_nodes(name COLLATE NOCASE);
        CREATE INDEX IF NOT EXISTS idx_remote_nodes_starred ON remote_nodes(starred, trashed);
        CREATE INDEX IF NOT EXISTS idx_remote_nodes_shared ON remote_nodes(shared_with_me, trashed);

        CREATE TABLE IF NOT EXISTS shared_drives (
            drive_id   TEXT PRIMARY KEY NOT NULL,
            name       TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS account_quota (
            singleton            INTEGER PRIMARY KEY CHECK (singleton = 1),
            limit_bytes          INTEGER,
            usage_bytes          INTEGER NOT NULL DEFAULT 0,
            usage_in_drive_bytes INTEGER NOT NULL DEFAULT 0,
            usage_in_trash_bytes INTEGER NOT NULL DEFAULT 0,
            updated_at           INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS thumbnail_cache (
            file_id          TEXT PRIMARY KEY NOT NULL,
            blob_path        TEXT NOT NULL,
            mime_type        TEXT NOT NULL,
            size_bytes       INTEGER NOT NULL DEFAULT 0,
            last_accessed_at INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_thumbnail_cache_lru ON thumbnail_cache(last_accessed_at);
    ",
    },
    Migration {
        version: 3,
        name: "transfer_jobs_stage04_metadata_and_retry_index",
        sql: r"
        ALTER TABLE transfer_jobs ADD COLUMN expected_md5 TEXT;
        ALTER TABLE transfer_jobs ADD COLUMN remote_parent_id TEXT;
        ALTER TABLE transfer_jobs ADD COLUMN remote_name TEXT;
        ALTER TABLE transfer_jobs ADD COLUMN mime_type TEXT;
        ALTER TABLE transfer_jobs ADD COLUMN is_workspace_doc INTEGER NOT NULL DEFAULT 0 CHECK (is_workspace_doc IN (0, 1));
        ALTER TABLE transfer_jobs ADD COLUMN acknowledge_abuse INTEGER NOT NULL DEFAULT 0 CHECK (acknowledge_abuse IN (0, 1));
        ALTER TABLE transfer_jobs ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE transfer_jobs ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;
        CREATE INDEX IF NOT EXISTS idx_transfer_jobs_retry ON transfer_jobs(state, next_retry_at);
    ",
    },
    Migration {
        version: 4,
        name: "sync_roots_selective_conflicts_audit_and_mass_delete_gates",
        sql: r"
        ALTER TABLE sync_roots ADD COLUMN drive_id TEXT NOT NULL DEFAULT 'my_drive';
        ALTER TABLE sync_roots ADD COLUMN selected_subtrees_json TEXT NOT NULL DEFAULT '[]';

        ALTER TABLE conflicts ADD COLUMN root_id TEXT NOT NULL DEFAULT '';
        ALTER TABLE conflicts ADD COLUMN local_sha256 TEXT;
        ALTER TABLE conflicts ADD COLUMN conflict_copy_sha256 TEXT;
        ALTER TABLE conflicts ADD COLUMN local_mtime INTEGER;
        ALTER TABLE conflicts ADD COLUMN conflict_copy_mtime INTEGER;
        ALTER TABLE conflicts ADD COLUMN resolution TEXT;

        CREATE TABLE IF NOT EXISTS sync_audit_log (
            audit_id      INTEGER PRIMARY KEY AUTOINCREMENT,
            root_id       TEXT NOT NULL,
            event_kind    TEXT NOT NULL,
            file_id       TEXT,
            relative_path TEXT,
            detail        TEXT NOT NULL,
            created_at    INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_sync_audit_log_created ON sync_audit_log(created_at DESC);

        CREATE TABLE IF NOT EXISTS pending_mass_deletions (
            gate_id             TEXT PRIMARY KEY NOT NULL,
            root_id             TEXT NOT NULL,
            direction           TEXT NOT NULL CHECK (direction IN ('local_to_remote', 'remote_to_local')),
            delete_count        INTEGER NOT NULL,
            total_tracked       INTEGER NOT NULL,
            affected_paths_json TEXT NOT NULL,
            created_at          INTEGER NOT NULL,
            confirmed_at        INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_pending_mass_deletions_open ON pending_mass_deletions(confirmed_at);
    ",
    },
    Migration {
        version: 5,
        name: "remote_nodes_composite_parent_listing_index",
        sql: r"
        CREATE INDEX IF NOT EXISTS idx_remote_nodes_parent_listing
            ON remote_nodes(drive_id, parent_id, trashed, name COLLATE NOCASE, file_id);
    ",
    },
    Migration {
        version: 6,
        name: "transfer_restart_guards",
        sql: r"
        ALTER TABLE transfer_jobs ADD COLUMN sync_owned INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE transfer_jobs ADD COLUMN local_version TEXT;
        -- Older mirror jobs used the same queue as interactive transfers.
        UPDATE transfer_jobs SET sync_owned = 1
            WHERE direction = 'upload' AND priority = 20 AND expected_sha256 IS NOT NULL
            AND state IN ('queued', 'active', 'paused')
            AND substr(local_path, -length(remote_name)-1) = '/' || remote_name
            AND EXISTS (SELECT 1 FROM sync_roots AS r
                WHERE substr(transfer_jobs.local_path, 1, length(r.local_path)+1) = r.local_path || '/');
        CREATE INDEX idx_sync_upload_path ON transfer_jobs(local_path)
            WHERE sync_owned = 1 AND state IN ('queued', 'active', 'paused');
    ",
    },
];

/// Applies all unapplied migrations idempotently inside atomic transactions.
///
/// Returns the resulting schema version.
pub fn apply_migrations(
    conn: &mut Connection,
    migrations: &[Migration],
) -> Result<u32, StorageError> {
    conn.execute_batch(
        r"
        CREATE TABLE IF NOT EXISTS schema_migrations (
            version    INTEGER PRIMARY KEY NOT NULL,
            name       TEXT NOT NULL,
            applied_at INTEGER NOT NULL DEFAULT (unixepoch())
        );
        ",
    )?;

    let latest_supported = migrations.iter().map(|m| m.version).max().unwrap_or(0);
    let current_version: u32 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get::<_, Option<u32>>(0)
        })
        .optional()?
        .flatten()
        .unwrap_or(0);

    if current_version > latest_supported {
        return Err(StorageError::UnsupportedSchemaVersion {
            found: current_version,
            supported: latest_supported,
        });
    }

    for migration in migrations {
        if migration.version <= current_version {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(migration.sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version, name) VALUES (?1, ?2)",
            rusqlite::params![migration.version, migration.name],
        )?;
        tx.commit()?;
        tracing::debug!(
            version = migration.version,
            name = migration.name,
            "applied SQLite schema migration"
        );
    }

    Ok(latest_supported.max(current_version))
}
