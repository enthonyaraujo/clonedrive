use crate::checksum::{
    ChecksumExpectation, ComputedChecksums, StreamingDualHasher, validate_checksums,
};
use crate::error::{TransferError, is_enospc};
use clonedrive_core::xdg::{SECURE_FILE_MODE, ensure_secure_dir};
use clonedrive_storage::{AccountStateDb, JournalOpType, JournalState};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Deterministic crash-point hook for L4 `storage_journal` fault-injection tests (`TS-07`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StagingFaultPoint {
    /// No fault injected (production path).
    None,
    /// Abort immediately after marking `storage_journal` = `staged` and BEFORE atomic `rename`.
    CrashAfterStagedBeforeRename,
    /// Abort immediately after atomic `rename` and BEFORE SQLite WAL commit/journal cleanup.
    CrashAfterRenameBeforeWalCommit,
    /// Simulate `ENOSPC` (`raw_os_error(28)`) during `write_chunk`.
    InjectEnospcOnWrite,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct LocalVersion(u64, u64, u64, i64, i64);

impl LocalVersion {
    pub(crate) fn identity(&self) -> String {
        format!("{}:{}:{}:{}:{}", self.0, self.1, self.2, self.3, self.4)
    }
}

pub(crate) fn local_version(path: &Path) -> Result<Option<LocalVersion>, TransferError> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(Some(LocalVersion(
            m.dev(),
            m.ino(),
            m.len(),
            m.ctime(),
            m.ctime_nsec(),
        ))),
        Ok(_) => Err(TransferError::InvalidConfig(
            "transfer path is not a regular file".into(),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(map_io_err(path, e)),
    }
}

/// Same-filesystem `.part` staging writer enforcing the 4-phase `storage_journal` durability
/// protocol (`AGENTS.md` §3.8, `T-T04`, `TS-07`, `TS-09`):
///
/// 1. Phase 1 (`preparing`): record journal row under `synchronous = FULL`; open `0600` `.part`
///    file in the **same directory** as `target_path` (same filesystem -> atomic `rename(2)`).
/// 2. Stream chunks directly to disk while computing streaming SHA-256 + MD5 (`O(1)` RAM).
/// 3. `fsync(part_file)` -> verify checksums against [`ChecksumExpectation`] (quarantine `.part`
///    and never touch `target_path` on mismatch!).
/// 4. Phase 2 (`staged`): mark journal `staged` (`synchronous = FULL`) -> atomic `rename` ->
///    `fsync(parent_dir)` -> Phase 3 (`committed`) & delete journal row.
#[derive(Debug)]
pub struct AtomicStagingWriter {
    op_id: String,
    file_id: String,
    part_path: PathBuf,
    target_path: PathBuf,
    original: Option<LocalVersion>,
    file: File,
    hasher: StreamingDualHasher,
    existing_offset: u64,
    fault: StagingFaultPoint,
}

impl AtomicStagingWriter {
    /// Begins a new (or resumes an existing) same-filesystem `.part` staging file and records
    /// Phase 1 (`preparing`) in `storage_journal`.
    pub fn open_or_resume(
        db: &mut AccountStateDb,
        file_id: &str,
        target_path: &Path,
        part_path_override: Option<PathBuf>,
        expected_sha256: Option<&str>,
    ) -> Result<Self, TransferError> {
        let parent = target_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|source| map_io_err(parent, source))?;

        let part_path = part_path_override.unwrap_or_else(|| default_part_path(target_path));
        let op_id = format!("dl-{}", Uuid::new_v4());

        let mut hasher = StreamingDualHasher::new();
        let original = local_version(target_path)?;
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(SECURE_FILE_MODE)
            .open(&part_path)
            .map_err(|source| map_io_err(&part_path, source))?;
        file.try_lock()
            .map_err(|e| map_io_err(&part_path, e.into()))?;
        let meta = file.metadata().map_err(|e| map_io_err(&part_path, e))?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(TransferError::InvalidConfig("unsafe staging file".into()));
        }
        file.set_permissions(fs::Permissions::from_mode(SECURE_FILE_MODE))
            .map_err(|e| map_io_err(&part_path, e))?;
        let existing_offset = hasher
            .update_from_reader(file.try_clone().map_err(|e| map_io_err(&part_path, e))?)
            .map_err(|source| map_io_err(&part_path, source))?;

        db.insert_journal_preparing(
            &op_id,
            JournalOpType::DownloadCommit,
            file_id,
            part_path.to_str(),
            &target_path.to_string_lossy(),
            expected_sha256,
        )?;

        Ok(Self {
            op_id,
            file_id: file_id.to_owned(),
            part_path,
            target_path: target_path.to_path_buf(),
            original,
            file,
            hasher,
            existing_offset,
            fault: StagingFaultPoint::None,
        })
    }

    pub(crate) fn original_version(&self) -> Option<&LocalVersion> {
        self.original.as_ref()
    }

    /// Configures a deterministic fault-injection point (strictly for `TS-07`/`TS-09` tests).
    #[must_use]
    pub const fn with_fault_point(mut self, fault: StagingFaultPoint) -> Self {
        self.fault = fault;
        self
    }

    /// Byte offset already present in `.part` (used to issue HTTP `Range: bytes=<offset>-`).
    pub const fn current_offset(&self) -> u64 {
        self.existing_offset
    }

    /// Returns the `.part` staging path on disk.
    pub fn part_path(&self) -> &Path {
        &self.part_path
    }

    /// Returns the `storage_journal` operation ID.
    pub fn op_id(&self) -> &str {
        &self.op_id
    }

    /// Appends a chunk to the `.part` file and updates streaming SHA-256 + MD5.
    ///
    /// On `ENOSPC`, flushes without truncating `target_path` and returns
    /// [`TransferError::NoSpaceLeft`] so the transfer engine can pause cleanly (`TS-09`).
    pub fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), TransferError> {
        if self.fault == StagingFaultPoint::InjectEnospcOnWrite {
            return Err(TransferError::NoSpaceLeft {
                path: self.part_path.clone(),
            });
        }
        self.file
            .write_all(bytes)
            .map_err(|source| map_io_err(&self.part_path, source))?;
        self.hasher.update(bytes);
        self.existing_offset = self.existing_offset.saturating_add(bytes.len() as u64);
        Ok(())
    }

    /// Flushes and `fsync`s the `.part` file without committing (used when pausing/resuming
    /// across network interruptions so the partial bytes survive for HTTP `Range` resume).
    pub fn flush_partial(&mut self) -> Result<(), TransferError> {
        self.file
            .flush()
            .map_err(|source| map_io_err(&self.part_path, source))?;
        self.file
            .sync_all()
            .map_err(|source| map_io_err(&self.part_path, source))
    }

    /// Finalizes the 4-phase atomic commit (`fsync(file)` -> checksum check -> `staged` ->
    /// `rename` -> `fsync(parent_dir)` -> SQLite WAL journal commit).
    ///
    /// On checksum mismatch, moves the corrupt `.part` file into `quarantine_dir`, removes the
    /// journal entry, leaves `target_path` untouched, and returns [`TransferError::ChecksumMismatch`].
    pub fn commit(
        mut self,
        db: &mut AccountStateDb,
        expectation: &ChecksumExpectation,
        quarantine_dir: &Path,
    ) -> Result<ComputedChecksums, TransferError> {
        self.file
            .flush()
            .map_err(|source| map_io_err(&self.part_path, source))?;
        self.file
            .sync_all()
            .map_err(|source| map_io_err(&self.part_path, source))?;
        let staged = self
            .file
            .metadata()
            .map_err(|e| map_io_err(&self.part_path, e))?;
        let current =
            fs::symlink_metadata(&self.part_path).map_err(|e| map_io_err(&self.part_path, e))?;
        if local_version(&self.target_path)? != self.original
            || staged.ino() != current.ino()
            || staged.dev() != current.dev()
            || staged.nlink() != 1
            || staged.len() != self.existing_offset
        {
            db.delete_journal_entry(&self.op_id)?;
            return Err(TransferError::InvalidConfig(
                "local file changed during download".into(),
            ));
        }

        let computed = self.hasher.finalize();

        if let Err((algorithm, expected, actual)) = validate_checksums(&computed, expectation) {
            let quarantine_path =
                quarantine_corrupt_file(&self.part_path, quarantine_dir, &self.file_id)?;
            let _ = db.delete_journal_entry(&self.op_id);
            return Err(TransferError::ChecksumMismatch {
                file_id: self.file_id,
                algorithm,
                expected,
                actual,
                quarantine_path,
            });
        }

        // Phase 2: mark `staged` under `synchronous = FULL`
        db.update_journal_state(&self.op_id, JournalState::Staged)?;
        if self.fault == StagingFaultPoint::CrashAfterStagedBeforeRename {
            return Err(TransferError::Cancelled);
        }

        // Atomic same-filesystem rename + fsync(parent_dir)
        fs::rename(&self.part_path, &self.target_path)
            .map_err(|source| map_io_err(&self.target_path, source))?;
        if let Some(parent) = self.target_path.parent()
            && let Ok(dir) = File::open(parent)
        {
            let _ = dir.sync_all();
        }

        if self.fault == StagingFaultPoint::CrashAfterRenameBeforeWalCommit {
            return Err(TransferError::Cancelled);
        }

        // Phase 3 & 4: mark `committed` and remove journal row under `synchronous = FULL`
        db.update_journal_state(&self.op_id, JournalState::Committed)?;
        db.delete_journal_entry(&self.op_id)?;

        Ok(computed)
    }

    /// Aborts staging, removes `.part` (unless `keep_partial` is set for resume), and cleans up
    /// the `preparing` journal row.
    pub fn abort(self, db: &mut AccountStateDb, keep_partial: bool) -> Result<(), TransferError> {
        if !keep_partial && self.part_path.exists() {
            let _ = fs::remove_file(&self.part_path);
        }
        db.delete_journal_entry(&self.op_id)?;
        Ok(())
    }
}

/// Deterministic same-directory `.part` filename for `target_path`.
pub fn default_part_path(target_path: &Path) -> PathBuf {
    let file_name = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("transfer");
    target_path.with_file_name(format!(".{file_name}.clonedrive.part"))
}

fn quarantine_corrupt_file(
    part_path: &Path,
    quarantine_dir: &Path,
    file_id: &str,
) -> Result<PathBuf, TransferError> {
    ensure_secure_dir(quarantine_dir)
        .map_err(|err| TransferError::InvalidConfig(err.to_string()))?;
    let dest = quarantine_dir.join(format!(
        "corrupt-{file_id}-{}.part",
        Uuid::new_v4().simple()
    ));
    if fs::rename(part_path, &dest).is_err() {
        // Cross-filesystem quarantine fallback: copy then remove `.part`.
        fs::copy(part_path, &dest).map_err(|source| map_io_err(&dest, source))?;
        let _ = fs::remove_file(part_path);
    }
    let _ = fs::set_permissions(&dest, fs::Permissions::from_mode(SECURE_FILE_MODE));
    Ok(dest)
}

fn map_io_err(path: &Path, source: std::io::Error) -> TransferError {
    if is_enospc(&source) {
        TransferError::NoSpaceLeft {
            path: path.to_path_buf(),
        }
    } else {
        TransferError::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}
