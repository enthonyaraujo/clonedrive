use crate::FilesystemError;
use clonedrive_core::ensure_secure_dir;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// Outcome of a stale FUSE3 mountpoint inspection and recovery check (`VFS-09`, `TS-08`, `T7.4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleMountRecoveryOutcome {
    /// Mountpoint was healthy / not mounted — no recovery action required.
    Clean,
    /// Detected a stale (`ENOTCONN`) or orphaned `fuse.clonedrive` mount and unmounted it safely via
    /// `fusermount3 -uz`.
    RecoveredStaleMount,
}

/// Strictly verifies that `mountpoint` is an absolute path located strictly INSIDE `managed_root`
/// with zero `..` traversal components (`T-D05`, `T7.4`).
///
/// Safety invariant: `fusermount3 -uz` is NEVER executed on `/`, `/home`, `managed_root` itself,
/// or any arbitrary user/system path outside `CloneDrive`'s managed mount root.
pub fn is_managed_mountpoint(mountpoint: &Path, managed_root: &Path) -> bool {
    if !mountpoint.is_absolute() || !managed_root.is_absolute() {
        return false;
    }
    if mountpoint == managed_root || mountpoint == Path::new("/") {
        return false;
    }
    if mountpoint
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        || managed_root
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    match mountpoint.strip_prefix(managed_root) {
        Ok(rel) => rel.components().next().is_some(),
        Err(_) => false,
    }
}

/// Returns `true` if `stat`/`lstat` on `path` fails with `ENOTCONN` (`Transport endpoint is not
/// connected`), the standard Linux kernel signal of a dead/crashed FUSE daemon (`TS-08`).
pub fn is_stale_enotconn(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .err()
        .and_then(|e| e.raw_os_error())
        == Some(libc::ENOTCONN)
}

/// Parses Linux `/proc/self/mountinfo` and returns all mountpoint paths whose filesystem type is
/// `fuse.clonedrive`.
pub fn parse_clonedrive_mountinfo_paths(mountinfo: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in mountinfo.lines() {
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        let mut left_fields = left.split(' ');
        // mountinfo fields: 0=id 1=parent 2=major:minor 3=root 4=mount_point ...
        let Some(raw_mount_point) = left_fields.nth(4) else {
            continue;
        };
        let fstype = right.split(' ').next().unwrap_or("");
        if fstype == "fuse.clonedrive" {
            out.push(PathBuf::from(unescape_mountinfo_path(raw_mount_point)));
        }
    }
    out
}

/// Returns `true` if `mountpoint` appears as a `fuse.clonedrive` mount in `mountinfo`.
pub fn is_clonedrive_mounted_in_mountinfo(mountpoint: &Path, mountinfo: &str) -> bool {
    parse_clonedrive_mountinfo_paths(mountinfo)
        .iter()
        .any(|p| p == mountpoint)
}

/// Inspects a single managed mountpoint and safely runs `fusermount3 -uz` if it is stale
/// (`ENOTCONN`) or left orphaned in `/proc/self/mountinfo` from a previous crashed daemon (`TS-08`).
///
/// Refuses immediately with [`FilesystemError::InvalidMountpoint`] if `mountpoint` is NOT strictly
/// inside `managed_root`.
pub fn recover_stale_mountpoint(
    mountpoint: &Path,
    managed_root: &Path,
) -> Result<StaleMountRecoveryOutcome, FilesystemError> {
    if !is_managed_mountpoint(mountpoint, managed_root) {
        return Err(FilesystemError::InvalidMountpoint {
            path: mountpoint.to_path_buf(),
            reason: format!(
                "refusing stale-mount recovery outside managed root '{}'",
                managed_root.display()
            ),
        });
    }

    let stale_enotconn = is_stale_enotconn(mountpoint);
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let in_mountinfo = is_clonedrive_mounted_in_mountinfo(mountpoint, &mountinfo);

    if !stale_enotconn && !in_mountinfo {
        return Ok(StaleMountRecoveryOutcome::Clean);
    }

    tracing::warn!(
        mountpoint = %mountpoint.display(),
        stale_enotconn,
        in_mountinfo,
        "detected stale/orphaned CloneDrive FUSE3 mountpoint; running safe fusermount3 -uz"
    );

    let output = Command::new("fusermount3")
        .arg("-uz")
        .arg(mountpoint)
        .output()
        .map_err(|source| FilesystemError::Io {
            path: mountpoint.to_path_buf(),
            source,
        })?;

    if !output.status.success() && is_stale_enotconn(mountpoint) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(FilesystemError::Other(format!(
            "fusermount3 -uz failed for '{}': {}",
            mountpoint.display(),
            stderr.trim()
        )));
    }

    // Re-ensure strict 0700 mountpoint directory after cleanup.
    ensure_secure_dir(mountpoint)?;
    Ok(StaleMountRecoveryOutcome::RecoveredStaleMount)
}

/// Scans `/proc/self/mountinfo` and direct child directories of `managed_root` at daemon boot,
/// recovering every stale or orphaned `fuse.clonedrive` mount strictly under `managed_root` (`TS-08`).
pub fn recover_all_managed_stale_mounts(
    managed_root: &Path,
) -> Result<Vec<(PathBuf, StaleMountRecoveryOutcome)>, FilesystemError> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(mountinfo) = fs::read_to_string("/proc/self/mountinfo") {
        for path in parse_clonedrive_mountinfo_paths(&mountinfo) {
            if is_managed_mountpoint(&path, managed_root) && !candidates.contains(&path) {
                candidates.push(path);
            }
        }
    }

    if let Ok(entries) = fs::read_dir(managed_root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if is_managed_mountpoint(&path, managed_root)
                && is_stale_enotconn(&path)
                && !candidates.contains(&path)
            {
                candidates.push(path);
            }
        }
    }

    let mut report = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let outcome = recover_stale_mountpoint(&candidate, managed_root)?;
        report.push((candidate, outcome));
    }
    Ok(report)
}

fn unescape_mountinfo_path(raw: &str) -> String {
    raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_mountpoint_guard_rejects_arbitrary_or_traversal_paths() {
        let root = Path::new("/home/alice/Google Drive");
        assert!(is_managed_mountpoint(
            Path::new("/home/alice/Google Drive/acct-1"),
            root
        ));
        assert!(!is_managed_mountpoint(root, root));
        assert!(!is_managed_mountpoint(Path::new("/"), root));
        assert!(!is_managed_mountpoint(Path::new("/home/alice"), root));
        assert!(!is_managed_mountpoint(Path::new("/tmp/other"), root));
        assert!(!is_managed_mountpoint(
            Path::new("/home/alice/Google Drive/../Documents"),
            root
        ));
        assert!(!is_managed_mountpoint(Path::new("relative/acct-1"), root));
    }

    #[test]
    fn parses_clonedrive_entries_from_proc_mountinfo_including_spaces() {
        let sample = "\
22 1 0:21 / /proc rw,nosuid,nodev,noexec,relatime - proc proc rw
981 36 0:82 / /home/alice/Google\\040Drive/acct-1 ro,nosuid,nodev,relatime - fuse.clonedrive clonedrive:acct-1 ro,user_id=1000,group_id=1000
982 36 0:83 / /run/user/1000/gvfs rw,nosuid,nodev - fuse.gvfsd-fuse gvfsd-fuse rw
";
        let paths = parse_clonedrive_mountinfo_paths(sample);
        assert_eq!(
            paths,
            vec![PathBuf::from("/home/alice/Google Drive/acct-1")]
        );
        assert!(is_clonedrive_mounted_in_mountinfo(
            Path::new("/home/alice/Google Drive/acct-1"),
            sample
        ));
        assert!(!is_clonedrive_mounted_in_mountinfo(
            Path::new("/run/user/1000/gvfs"),
            sample
        ));
    }
}
