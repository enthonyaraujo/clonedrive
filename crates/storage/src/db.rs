use crate::StorageError;
use crate::migrations::{ACCOUNT_STATE_MIGRATIONS, REGISTRY_MIGRATIONS, apply_migrations};
use clonedrive_core::AccountId;
use clonedrive_core::xdg::{SECURE_FILE_MODE, ensure_secure_dir};
use rusqlite::{Connection, OptionalExtension, Transaction};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Mandatory SQLite `busy_timeout` in milliseconds.
pub const SQLITE_BUSY_TIMEOUT_MS: u32 = 5_000;

/// Allowed SQLite `PRAGMA synchronous` durability levels.
///
/// `OFF` is intentionally unrepresentable by design (`AGENTS.md`, `PERFORMANCE_BASELINE.md` §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurabilityMode {
    /// Standard WAL durability for routine metadata queries/updates.
    Normal,
    /// Full fsync durability for `storage_journal` and critical sync/transfer state transitions.
    Full,
}

impl DurabilityMode {
    const fn pragma_value(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Full => "FULL",
        }
    }
}

/// Non-secret account metadata row persisted in `accounts.sqlite`.
///
/// OAuth tokens and secrets are NEVER stored in SQLite (`T-I02`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRecord {
    /// Stable internal UUID (`AccountId`), never keyed by mutable email address.
    pub account_id: AccountId,
    /// Immutable Google `OpenID` `sub` identifier.
    pub google_sub: String,
    /// User's primary email address (display metadata).
    pub email: String,
    /// User's display name.
    pub display_name: String,
    /// Credential ownership mode (`"personal_testing"` or `"byoc"`).
    pub auth_mode: String,
    /// Auth lifecycle state (`"authenticated"`, `"reauth_required"`, `"signed_out"`).
    pub auth_state: String,
    /// Optional non-secret auth status/error detail.
    pub last_auth_error: Option<String>,
    /// Unix creation timestamp (seconds).
    pub created_at: i64,
    /// Unix last update timestamp (seconds).
    pub updated_at: i64,
}

/// Global accounts registry database (`~/.local/state/clonedrive/accounts.sqlite`).
#[derive(Debug)]
pub struct AccountRegistryDb {
    path: PathBuf,
    conn: Connection,
    schema_version: u32,
}

impl AccountRegistryDb {
    /// Opens (creating if needed) the accounts registry in WAL mode and runs pending migrations.
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        let (conn, schema_version) = open_wal_database(path, REGISTRY_MIGRATIONS)?;
        let _ = conn.pragma_update(None, "synchronous", DurabilityMode::Normal.pragma_value());
        Ok(Self {
            path: path.to_path_buf(),
            conn,
            schema_version,
        })
    }

    /// Returns the database path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the applied schema version.
    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    /// Returns the number of linked accounts currently registered in metadata.
    pub fn count_accounts(&self) -> Result<u64, StorageError> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM accounts", [], |row| row.get(0))?;
        Ok(count.max(0) as u64)
    }

    /// Inserts a new account or updates an existing account matched by immutable `google_sub`.
    ///
    /// If `google_sub` is already registered, preserves its original stable `AccountId` UUID so
    /// re-authentication or email updates never orphan per-account SQLite/cache directories.
    pub fn upsert_account(
        &self,
        google_sub: &str,
        email: &str,
        display_name: &str,
        auth_mode: &str,
        auth_state: &str,
    ) -> Result<AccountRecord, StorageError> {
        let now = unix_now_secs();
        let existing: Option<(String, i64)> = self
            .conn
            .query_row(
                "SELECT account_id, created_at FROM accounts WHERE google_sub = ?1",
                [google_sub],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        if let Some((existing_id_str, created_at)) = existing {
            let account_id: AccountId = existing_id_str.parse()?;
            self.conn.execute(
                r"
                UPDATE accounts
                SET email = ?1, display_name = ?2, auth_mode = ?3,
                    auth_state = ?4, last_auth_error = NULL, updated_at = ?5
                WHERE account_id = ?6
                ",
                rusqlite::params![
                    email,
                    display_name,
                    auth_mode,
                    auth_state,
                    now,
                    existing_id_str
                ],
            )?;

            return Ok(AccountRecord {
                account_id,
                google_sub: google_sub.to_owned(),
                email: email.to_owned(),
                display_name: display_name.to_owned(),
                auth_mode: auth_mode.to_owned(),
                auth_state: auth_state.to_owned(),
                last_auth_error: None,
                created_at,
                updated_at: now,
            });
        }

        let account_id = AccountId::new();
        let account_id_str = account_id.to_string();
        self.conn.execute(
            r"
            INSERT INTO accounts (
                account_id, google_sub, email, display_name, auth_mode,
                auth_state, last_auth_error, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?7)
            ",
            rusqlite::params![
                account_id_str,
                google_sub,
                email,
                display_name,
                auth_mode,
                auth_state,
                now
            ],
        )?;

        Ok(AccountRecord {
            account_id,
            google_sub: google_sub.to_owned(),
            email: email.to_owned(),
            display_name: display_name.to_owned(),
            auth_mode: auth_mode.to_owned(),
            auth_state: auth_state.to_owned(),
            last_auth_error: None,
            created_at: now,
            updated_at: now,
        })
    }

    /// Lists all registered accounts ordered by creation time.
    pub fn list_accounts(&self) -> Result<Vec<AccountRecord>, StorageError> {
        let mut stmt = self.conn.prepare(
            r"
            SELECT account_id, google_sub, email, display_name, auth_mode,
                   auth_state, last_auth_error, created_at, updated_at
            FROM accounts
            ORDER BY created_at ASC, account_id ASC
            ",
        )?;

        let rows = stmt.query_map([], map_account_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(parse_account_row(row?)?);
        }
        Ok(out)
    }

    /// Fetches a single account metadata record by stable `AccountId`.
    pub fn get_account(
        &self,
        account_id: AccountId,
    ) -> Result<Option<AccountRecord>, StorageError> {
        let id_str = account_id.to_string();
        let row = self
            .conn
            .query_row(
                r"
                SELECT account_id, google_sub, email, display_name, auth_mode,
                       auth_state, last_auth_error, created_at, updated_at
                FROM accounts
                WHERE account_id = ?1
                ",
                [id_str],
                map_account_row,
            )
            .optional()?;

        match row {
            Some(raw) => Ok(Some(parse_account_row(raw)?)),
            None => Ok(None),
        }
    }

    /// Updates an account's non-secret auth lifecycle state (e.g. `reauth_required` on `invalid_grant`).
    pub fn update_auth_state(
        &self,
        account_id: AccountId,
        auth_state: &str,
        last_auth_error: Option<&str>,
    ) -> Result<(), StorageError> {
        let now = unix_now_secs();
        self.conn.execute(
            "UPDATE accounts SET auth_state = ?1, last_auth_error = ?2, updated_at = ?3 WHERE account_id = ?4",
            rusqlite::params![auth_state, last_auth_error, now, account_id.to_string()],
        )?;
        Ok(())
    }

    /// Deletes an account from the registry, returning `true` if a row existed.
    pub fn remove_account(&self, account_id: AccountId) -> Result<bool, StorageError> {
        let affected = self.conn.execute(
            "DELETE FROM accounts WHERE account_id = ?1",
            [account_id.to_string()],
        )?;
        Ok(affected > 0)
    }

    /// Exposes the underlying `rusqlite::Connection` for crate-internal queries and tests.
    pub const fn connection(&self) -> &Connection {
        &self.conn
    }
}

type RawAccountRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    i64,
    i64,
);

fn map_account_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawAccountRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
    ))
}

fn parse_account_row(raw: RawAccountRow) -> Result<AccountRecord, StorageError> {
    let (
        account_id_str,
        google_sub,
        email,
        display_name,
        auth_mode,
        auth_state,
        last_auth_error,
        created_at,
        updated_at,
    ) = raw;

    Ok(AccountRecord {
        account_id: account_id_str.parse()?,
        google_sub,
        email,
        display_name,
        auth_mode,
        auth_state,
        last_auth_error,
        created_at,
        updated_at,
    })
}

/// Isolated per-account state database (`~/.local/state/clonedrive/accounts/<uuid>/state.sqlite`).
#[derive(Debug)]
pub struct AccountStateDb {
    path: PathBuf,
    conn: Connection,
    schema_version: u32,
}

impl AccountStateDb {
    /// Opens (creating if needed) an account state database in WAL mode and runs pending migrations.
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        let (conn, schema_version) = open_wal_database(path, ACCOUNT_STATE_MIGRATIONS)?;
        Ok(Self {
            path: path.to_path_buf(),
            conn,
            schema_version,
        })
    }

    /// Returns the database path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the applied schema version.
    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    /// Executes `f` inside a transaction escalated to `PRAGMA synchronous = FULL`, then restores
    /// `PRAGMA synchronous = NORMAL` (`ARCHITECTURE.md` §4.2.1).
    pub fn with_durable_transaction<T, F>(&mut self, f: F) -> Result<T, StorageError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, StorageError>,
    {
        set_durability(&self.conn, DurabilityMode::Full)?;
        let result = (|| {
            let tx = self.conn.transaction()?;
            let value = f(&tx)?;
            tx.commit()?;
            Ok(value)
        })();
        let _ = set_durability(&self.conn, DurabilityMode::Normal);
        result
    }

    /// Exposes a read-only reference to the underlying `rusqlite::Connection`.
    pub const fn connection(&self) -> &Connection {
        &self.conn
    }

    /// Exposes a mutable reference to the underlying `rusqlite::Connection`.
    pub const fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// Runs a passive SQLite WAL checkpoint so committed frames are flushed into the main database
    /// file before system suspend (`PrepareForSleep`, `T7.4`, `TS-15`).
    pub fn checkpoint_wal(&self) -> Result<(), StorageError> {
        self.conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);")?;
        Ok(())
    }
}

fn open_wal_database(
    path: &Path,
    migrations: &[crate::migrations::Migration],
) -> Result<(Connection, u32), StorageError> {
    if let Some(parent) = path.parent() {
        ensure_secure_dir(parent)?;
    }

    let mut conn = Connection::open(path)?;
    configure_wal_pragmas(&conn)?;
    let schema_version = apply_migrations(&mut conn, migrations)?;

    if path.exists() {
        fs::set_permissions(path, fs::Permissions::from_mode(SECURE_FILE_MODE)).map_err(
            |source| StorageError::Io {
                path: path.to_path_buf(),
                source,
            },
        )?;
    }

    Ok((conn, schema_version))
}

fn configure_wal_pragmas(conn: &Connection) -> Result<(), StorageError> {
    let journal_mode: String =
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
    if !journal_mode.eq_ignore_ascii_case("wal") {
        return Err(StorageError::WalModeUnavailable {
            observed: journal_mode,
        });
    }

    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", SQLITE_BUSY_TIMEOUT_MS)?;
    set_durability(conn, DurabilityMode::Normal)?;
    Ok(())
}

fn set_durability(conn: &Connection, mode: DurabilityMode) -> Result<(), StorageError> {
    conn.pragma_update(None, "synchronous", mode.pragma_value())?;
    Ok(())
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

    #[test]
    fn account_state_db_enables_wal_pragmas_and_idempotent_migrations() {
        let temp = TempDir::new().expect("tempdir");
        let db_path = temp.path().join("state").join("state.sqlite");

        let db = AccountStateDb::open(&db_path).expect("open first time");
        assert_eq!(db.schema_version(), 6);

        let journal_mode: String = db
            .connection()
            .pragma_query_value(None, "journal_mode", |r| r.get(0))
            .expect("journal_mode");
        let foreign_keys: i64 = db
            .connection()
            .pragma_query_value(None, "foreign_keys", |r| r.get(0))
            .expect("foreign_keys");
        let busy_timeout: u32 = db
            .connection()
            .pragma_query_value(None, "busy_timeout", |r| r.get(0))
            .expect("busy_timeout");
        let synchronous: i64 = db
            .connection()
            .pragma_query_value(None, "synchronous", |r| r.get(0))
            .expect("synchronous");

        assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
        assert_eq!(foreign_keys, 1);
        assert_eq!(busy_timeout, SQLITE_BUSY_TIMEOUT_MS);
        // SQLite PRAGMA synchronous: 0=OFF (forbidden), 1=NORMAL, 2=FULL
        assert_eq!(synchronous, 1);

        for table in [
            "remote_nodes",
            "sync_roots",
            "sync_state",
            "change_cursors",
            "transfer_jobs",
            "cache_entries",
            "conflicts",
            "fuse_inodes",
            "storage_journal",
            "sync_audit_log",
            "pending_mass_deletions",
        ] {
            let exists: i64 = db
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |row| row.get(0),
                )
                .expect("query table");
            assert_eq!(exists, 1, "missing expected table '{table}'");
        }

        drop(db);

        let reopened = AccountStateDb::open(&db_path).expect("reopen idempotently");
        assert_eq!(reopened.schema_version(), 6);

        let mode = fs::metadata(&db_path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn upgrade_preserves_progress_and_user_decisions() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join("old.sqlite");
        let mut conn = Connection::open(&path).unwrap();
        apply_migrations(&mut conn, &ACCOUNT_STATE_MIGRATIONS[..5]).unwrap();
        conn.execute_batch("
            INSERT INTO sync_roots(root_id, remote_folder_id, local_path, mode)
                VALUES ('r', 'root', '/mirror', 'mirror');
            INSERT INTO transfer_jobs(job_id, direction, file_id, local_path, chunk_size, priority,
                state, total_bytes, transferred_bytes, resumable_session_uri, expected_sha256, remote_name)
            VALUES ('11111111-1111-4111-8111-111111111111','upload','','/mirror/a',262144,20,
                'active',500000,262144,'test-session','abc','a'),
                ('22222222-2222-4222-8222-222222222222','download','f','/dest',262144,30,
                'paused',900,451,NULL,NULL,'dest'),
                ('33333333-3333-4333-8333-333333333333','download','g','/other',262144,30,
                'cancelled',100,5,NULL,NULL,'other');
        ").unwrap();
        drop(conn);
        let mut db = AccountStateDb::open(&path).unwrap();
        assert_eq!(db.recover_interrupted_transfer_jobs().unwrap(), 1);
        assert!(db.claim_next_queued_job(i64::MAX).unwrap().is_none());
        let jobs = db.list_transfer_jobs(None).unwrap();
        assert_eq!(jobs.len(), 3);
        assert_eq!(jobs[0].state, crate::TransferJobState::Paused);
        assert_eq!(jobs[0].transferred_bytes, 451);
        assert_eq!(jobs[1].state, crate::TransferJobState::Cancelled);
        assert_eq!(jobs[2].state, crate::TransferJobState::Queued);
        assert_eq!(jobs[2].transferred_bytes, 262_144);
        assert_eq!(
            jobs[2].resumable_session_uri.as_deref(),
            Some("test-session")
        );
        assert!(
            db.check_transfer_version(jobs[2].job_id, "source-v1")
                .unwrap()
        );
        drop(db);
        let db = AccountStateDb::open(&path).unwrap();
        assert!(
            !db.check_transfer_version(jobs[2].job_id, "source-v2")
                .unwrap()
        );
    }

    #[test]
    fn accounts_registry_anchors_account_uuid_to_google_sub_and_updates_lifecycle() {
        let temp = TempDir::new().expect("tempdir");
        let db_path = temp.path().join("accounts.sqlite");

        let registry = AccountRegistryDb::open(&db_path).expect("open registry");
        assert_eq!(registry.schema_version(), 3);
        assert_eq!(registry.count_accounts().expect("count"), 0);

        let first = registry
            .upsert_account(
                "google-sub-alice",
                "alice@example.com",
                "Alice",
                "personal_testing",
                "authenticated",
            )
            .expect("insert alice");
        assert_eq!(registry.count_accounts().expect("count"), 1);

        // Re-authenticating with the same Google `sub` (even with updated email) MUST preserve UUID.
        let updated = registry
            .upsert_account(
                "google-sub-alice",
                "alice.new@example.com",
                "Alice Updated",
                "byoc",
                "authenticated",
            )
            .expect("update alice");
        assert_eq!(first.account_id, updated.account_id);
        assert_eq!(updated.email, "alice.new@example.com");
        assert_eq!(registry.count_accounts().expect("count"), 1);

        registry
            .update_auth_state(first.account_id, "reauth_required", Some("invalid_grant"))
            .expect("update state");
        let loaded = registry
            .get_account(first.account_id)
            .expect("get")
            .expect("exists");
        assert_eq!(loaded.auth_state, "reauth_required");
        assert_eq!(loaded.last_auth_error.as_deref(), Some("invalid_grant"));

        assert!(registry.remove_account(first.account_id).expect("remove"));
        assert_eq!(registry.count_accounts().expect("count"), 0);
    }

    #[test]
    fn accounts_registry_migrates_v2_database_to_v3_preserving_existing_accounts() {
        let temp = TempDir::new().expect("tempdir");
        let db_path = temp.path().join("accounts_v2.sqlite");

        // Build a v2 registry directly and insert a legacy BYOC account before opening with v3.
        {
            let mut conn = Connection::open(&db_path).expect("open raw");
            apply_migrations(&mut conn, &REGISTRY_MIGRATIONS[..2]).expect("apply v1..v2");
            conn.execute(
                r"
                INSERT INTO accounts (
                    account_id, google_sub, email, display_name, auth_mode,
                    auth_state, last_auth_error, created_at, updated_at
                ) VALUES (
                    '11111111-1111-4111-8111-111111111111',
                    'sub-legacy-byoc',
                    'legacy@example.com',
                    'Legacy User',
                    'byoc',
                    'authenticated',
                    NULL,
                    1700000000,
                    1700000000
                )
                ",
                [],
            )
            .expect("insert legacy v2 row");
        }

        let upgraded = AccountRegistryDb::open(&db_path).expect("upgrade to v3");
        assert_eq!(upgraded.schema_version(), 3);
        let accounts = upgraded.list_accounts().expect("list accounts");
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].email, "legacy@example.com");
        assert_eq!(accounts[0].auth_mode, "byoc");

        // Now official_testing and official_production rows must also be accepted.
        upgraded
            .upsert_account(
                "sub-official-1",
                "official@example.com",
                "Official User",
                "official_testing",
                "authenticated",
            )
            .expect("insert official_testing");
        upgraded
            .upsert_account(
                "sub-official-2",
                "prod@example.com",
                "Prod User",
                "official_production",
                "authenticated",
            )
            .expect("insert official_production");
        assert_eq!(upgraded.count_accounts().expect("count"), 3);
    }
}
