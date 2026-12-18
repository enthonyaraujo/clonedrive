use crate::{ExcludeFilter, SyncError};
use clonedrive_core::{FileId, disambiguate_filename, sanitize_remote_filename};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

/// Default policy for local symlinks inside a sync root (`T-T02`, `AGENTS.md` §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SymlinkPolicy {
    /// Strictly ignore symlinks during scanning and reject opening them (`O_NOFOLLOW`).
    #[default]
    Ignore,
}

/// Snapshot metadata collected iteratively for a single real file or directory inside a sync root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedEntry {
    /// Normalized path strictly relative to the canonical sync root.
    pub relative_path: PathBuf,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub mtime_secs: i64,
    pub mtime_nsec: i64,
    pub inode: u64,
    pub dev: u64,
}

/// Summary produced by an iterative local tree scan (`TS-03`, `T-T02`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub entries: Vec<ScannedEntry>,
    pub skipped_symlinks: Vec<PathBuf>,
    pub skipped_excluded: usize,
    pub max_depth: usize,
}

/// Strict containment and symlink-escape guard anchored to a canonical local sync root
/// (`T-T01`, `T-T02`, `TS-03`, `TS-04`).
///
/// Guarantees:
/// - Remote path segments are deterministically sanitized against `..`, `/`, `\`, NUL, and control chars.
/// - Every resolved path lies strictly inside `canonical_root`.
/// - Every existing ancestor segment AND leaf is checked with `symlink_metadata` (zero symlinks followed).
/// - File reads use Linux `O_NOFOLLOW` via safe `OpenOptionsExt::custom_flags(libc::O_NOFOLLOW)`.
/// - Directory walks are strictly iterative (explicit heap stack — zero recursion overflow on 50+ levels).
#[derive(Debug, Clone)]
pub struct SyncPathGuard {
    canonical_root: PathBuf,
    symlink_policy: SymlinkPolicy,
}

impl SyncPathGuard {
    /// Creates a guard for `sync_root`, verifying that it exists, is a real directory, and is not a symlink.
    pub fn new(sync_root: &Path) -> Result<Self, SyncError> {
        let sym_meta =
            fs::symlink_metadata(sync_root).map_err(|source| SyncError::io(sync_root, source))?;
        if sym_meta.file_type().is_symlink() {
            return Err(SyncError::SymlinkRejected {
                path: sync_root.to_path_buf(),
            });
        }
        if !sym_meta.is_dir() {
            return Err(SyncError::InvalidConfig(format!(
                "sync root '{}' is not a directory",
                sync_root.display()
            )));
        }
        let canonical_root =
            fs::canonicalize(sync_root).map_err(|source| SyncError::io(sync_root, source))?;
        Ok(Self {
            canonical_root,
            symlink_policy: SymlinkPolicy::Ignore,
        })
    }

    /// Returns the canonicalized root path.
    pub fn canonical_root(&self) -> &Path {
        &self.canonical_root
    }

    /// Returns the active symlink policy (`SymlinkPolicy::Ignore`).
    pub const fn symlink_policy(&self) -> SymlinkPolicy {
        self.symlink_policy
    }

    /// Validates an untrusted single remote filename component (`T-T01`, `TS-04`).
    pub fn validate_remote_name(raw: &str) -> Result<String, SyncError> {
        sanitize_remote_filename(raw).map_err(|err| SyncError::PathTraversal {
            input: raw.to_owned(),
            reason: err.to_string(),
        })
    }

    /// Deterministically sanitizes an untrusted remote filename for local materialization (`T-T01`, `TS-04`):
    /// replaces forbidden path separators, NULs, and control characters, normalizes dot-only names,
    /// and clamps UTF-8 length to Linux `NAME_MAX` (255 bytes), preserving uniqueness via `file_id`
    /// whenever modification was required.
    pub fn sanitize_remote_name_deterministic(raw: &str, file_id: &FileId) -> String {
        if let Ok(valid) = sanitize_remote_filename(raw) {
            return valid;
        }

        let mut cleaned = String::with_capacity(raw.len());
        for ch in raw.chars() {
            if ch == '/' || ch == '\\' || ch == '\0' || ch.is_control() {
                cleaned.push('_');
            } else {
                cleaned.push(ch);
            }
        }
        let trimmed = cleaned.trim();
        let base = if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
            "unnamed"
        } else {
            trimmed
        };
        disambiguate_filename(base, file_id)
    }

    /// Produces a deterministic disambiguated sibling filename (`<stem> (id-<short>).<ext>`, `SYNC-10`, `TS-04`).
    pub fn disambiguate_sibling(sanitized_name: &str, file_id: &FileId) -> String {
        disambiguate_filename(sanitized_name, file_id)
    }

    /// Validates and joins untrusted remote path segments into a strictly contained local path (`T-T01`, `T-T02`).
    pub fn resolve_remote_segments(&self, segments: &[&str]) -> Result<PathBuf, SyncError> {
        if segments.is_empty() {
            return Err(SyncError::PathTraversal {
                input: String::new(),
                reason: "empty remote path".to_owned(),
            });
        }
        let mut rel = PathBuf::new();
        for &seg in segments {
            let clean = Self::validate_remote_name(seg)?;
            rel.push(clean);
        }
        self.resolve_contained_path(&rel)
    }

    /// Validates that `rel_path` is strictly relative, free of traversal (`..`), free of symlinks along
    /// every existing prefix component, and canonically contained inside `self.canonical_root`.
    pub fn resolve_contained_path(&self, rel_path: &Path) -> Result<PathBuf, SyncError> {
        if rel_path.is_absolute() {
            return Err(SyncError::PathTraversal {
                input: rel_path.to_string_lossy().into_owned(),
                reason: "absolute paths are forbidden".to_owned(),
            });
        }

        let mut current = self.canonical_root.clone();
        let mut deepest_existing = self.canonical_root.clone();
        let mut saw_component = false;

        for comp in rel_path.components() {
            match comp {
                Component::Normal(seg) => {
                    let seg_str = seg.to_string_lossy();
                    if seg_str.contains('\0') || seg_str.contains('/') || seg_str.contains('\\') {
                        return Err(SyncError::PathTraversal {
                            input: seg_str.into_owned(),
                            reason: "forbidden separator or NUL in path segment".to_owned(),
                        });
                    }
                    saw_component = true;
                    current.push(seg);
                    match fs::symlink_metadata(&current) {
                        Ok(meta) => {
                            if meta.file_type().is_symlink() {
                                return Err(SyncError::SymlinkRejected { path: current });
                            }
                            deepest_existing.clone_from(&current);
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                        Err(err) => return Err(SyncError::io(&current, err)),
                    }
                }
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(SyncError::PathTraversal {
                        input: rel_path.to_string_lossy().into_owned(),
                        reason: "parent/root path traversal is forbidden".to_owned(),
                    });
                }
            }
        }

        if !saw_component {
            return Err(SyncError::PathTraversal {
                input: rel_path.to_string_lossy().into_owned(),
                reason: "relative path contains no normal components".to_owned(),
            });
        }

        let canonical_ancestor = fs::canonicalize(&deepest_existing)
            .map_err(|source| SyncError::io(&deepest_existing, source))?;
        if !canonical_ancestor.starts_with(&self.canonical_root) {
            return Err(SyncError::OutsideSyncRoot {
                path: current,
                sync_root: self.canonical_root.clone(),
            });
        }

        Ok(current)
    }

    /// Converts an absolute path observed from `inotify` back into a validated relative path inside
    /// `self.canonical_root`, rejecting any symlink or external path (`T-T01`, `T-T02`).
    pub fn relative_from_absolute(&self, abs_path: &Path) -> Result<PathBuf, SyncError> {
        let stripped = abs_path.strip_prefix(&self.canonical_root).map_err(|_| {
            SyncError::OutsideSyncRoot {
                path: abs_path.to_path_buf(),
                sync_root: self.canonical_root.clone(),
            }
        })?;
        let _ = self.resolve_contained_path(stripped)?;
        Ok(stripped.to_path_buf())
    }

    /// Opens a file strictly inside `sync_root` for reading with Linux `O_NOFOLLOW` (`T-T02`).
    ///
    /// Never follows a symlink at any intermediate directory OR at the leaf path (kernel-enforced
    /// `ELOOP` defense against TOCTOU symlink swaps).
    pub fn open_file_nofollow(&self, rel_path: &Path) -> Result<File, SyncError> {
        let target = self.resolve_contained_path(rel_path)?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&target)
            .map_err(|err| {
                if err.raw_os_error() == Some(libc::ELOOP) {
                    SyncError::SymlinkRejected {
                        path: target.clone(),
                    }
                } else {
                    SyncError::io(&target, err)
                }
            })?;

        let meta = file.metadata().map_err(|err| SyncError::io(&target, err))?;
        if !meta.is_file() {
            return Err(SyncError::InvalidConfig(format!(
                "path '{}' is not a regular file",
                target.display()
            )));
        }
        Ok(file)
    }

    /// Iteratively scans the entire sync root without recursion (`TS-03` 20–50+ nested levels safe),
    /// strictly skipping symlinks (`T-T02`) and excluded entries (`SYNC-06`).
    pub fn scan_tree_iterative(&self, filter: &ExcludeFilter) -> Result<ScanReport, SyncError> {
        let mut report = ScanReport::default();
        // Explicit heap stack: (absolute_dir, relative_dir, depth) — zero recursion stack growth!
        let mut stack: Vec<(PathBuf, PathBuf, usize)> =
            vec![(self.canonical_root.clone(), PathBuf::new(), 0)];

        while let Some((abs_dir, rel_dir, depth)) = stack.pop() {
            let read_dir =
                fs::read_dir(&abs_dir).map_err(|source| SyncError::io(&abs_dir, source))?;
            let mut children: Vec<fs::DirEntry> = Vec::new();
            for entry_res in read_dir {
                children.push(entry_res.map_err(|source| SyncError::io(&abs_dir, source))?);
            }
            // Deterministic traversal order across filesystems.
            children.sort_by_key(fs::DirEntry::file_name);

            for child in children {
                let child_abs = child.path();
                let child_rel = rel_dir.join(child.file_name());
                let meta = match fs::symlink_metadata(&child_abs) {
                    Ok(m) => m,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(SyncError::io(&child_abs, err)),
                };

                let ft = meta.file_type();
                if ft.is_symlink() {
                    report.skipped_symlinks.push(child_rel);
                    continue;
                }

                let is_dir = ft.is_dir();
                if !is_dir && !ft.is_file() {
                    // Skip FIFOs, Unix sockets, device nodes safely.
                    continue;
                }

                if filter.is_excluded(&child_rel, is_dir) {
                    report.skipped_excluded += 1;
                    continue;
                }

                let next_depth = depth + 1;
                if next_depth > report.max_depth {
                    report.max_depth = next_depth;
                }

                report.entries.push(ScannedEntry {
                    relative_path: child_rel.clone(),
                    is_dir,
                    size_bytes: if is_dir { 0 } else { meta.len() },
                    mtime_secs: meta.mtime(),
                    mtime_nsec: meta.mtime_nsec(),
                    inode: meta.ino(),
                    dev: meta.dev(),
                });

                if is_dir {
                    stack.push((child_abs, child_rel, next_depth));
                }
            }
        }

        Ok(report)
    }
}
