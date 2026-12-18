use crate::{CoreError, ensure_secure_dir};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Systemd user unit name installed for `clonedrived` (`LNX-02`, `T8.1`).
pub const SYSTEMD_USER_UNIT: &str = "clonedrived.service";

/// XDG Autostart desktop filename written as fallback when systemd user unit is not installed.
pub const XDG_AUTOSTART_FILENAME: &str = "org.clonedrive.Daemon.desktop";

/// Mechanism used to autostart `clonedrived` on user desktop login (`T8.1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutostartBackend {
    SystemdUser,
    XdgAutostart,
}

impl AutostartBackend {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SystemdUser => "systemd-user",
            Self::XdgAutostart => "xdg-autostart",
        }
    }
}

/// Observable autostart status reported by CLI and GUI Settings (`T8.1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutostartStatus {
    pub enabled: bool,
    pub backend: AutostartBackend,
    pub target: String,
    pub detail: String,
}

/// Unprivileged Linux autostart manager supporting `systemctl --user` with deterministic
/// XDG Autostart (`~/.config/autostart/org.clonedrive.Daemon.desktop`) fallback (`LNX-02`, `T8.1`).
#[derive(Debug, Clone)]
pub struct AutostartManager {
    xdg_autostart_dir: PathBuf,
    daemon_exec: String,
    allow_systemd: bool,
}

impl AutostartManager {
    /// Resolves the default user-session autostart manager (`$XDG_CONFIG_HOME/autostart`).
    pub fn resolve_default() -> Self {
        let xdg_autostart_dir = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("autostart");

        Self {
            xdg_autostart_dir,
            daemon_exec: "clonedrived".to_owned(),
            allow_systemd: true,
        }
    }

    /// Creates an isolated XDG-only autostart manager rooted at `xdg_autostart_dir` (used in
    /// deterministic automated tests without mutating the developer's live systemd session).
    pub fn xdg_only_for_test(xdg_autostart_dir: PathBuf, daemon_exec: impl Into<String>) -> Self {
        Self {
            xdg_autostart_dir,
            daemon_exec: daemon_exec.into(),
            allow_systemd: false,
        }
    }

    /// Returns the managed XDG autostart `.desktop` file path.
    pub fn xdg_desktop_file(&self) -> PathBuf {
        self.xdg_autostart_dir.join(XDG_AUTOSTART_FILENAME)
    }

    /// Queries whether `clonedrived` autostart is currently enabled.
    pub fn status(&self) -> AutostartStatus {
        if self.allow_systemd && systemd_unit_exists() {
            let enabled = Command::new("systemctl")
                .args(["--user", "is-enabled", "--quiet", SYSTEMD_USER_UNIT])
                .status()
                .is_ok_and(|s| s.success());
            return AutostartStatus {
                enabled,
                backend: AutostartBackend::SystemdUser,
                target: SYSTEMD_USER_UNIT.to_owned(),
                detail: if enabled {
                    "systemd --user unit enabled".to_owned()
                } else {
                    "systemd --user unit installed (disabled)".to_owned()
                },
            };
        }

        let desktop_path = self.xdg_desktop_file();
        let enabled = desktop_path.is_file()
            && fs::read_to_string(&desktop_path)
                .is_ok_and(|c| !c.lines().any(|l| l.trim() == "Hidden=true"));
        AutostartStatus {
            enabled,
            backend: AutostartBackend::XdgAutostart,
            target: desktop_path.display().to_string(),
            detail: if enabled {
                "XDG autostart desktop entry enabled".to_owned()
            } else {
                "XDG autostart desktop entry not enabled".to_owned()
            },
        }
    }

    /// Enables or disables `clonedrived` login autostart without requiring root privileges.
    pub fn set_enabled(&self, enabled: bool) -> Result<AutostartStatus, CoreError> {
        if self.allow_systemd && systemd_unit_exists() {
            let verb = if enabled { "enable" } else { "disable" };
            let out = Command::new("systemctl")
                .args(["--user", verb, SYSTEMD_USER_UNIT])
                .output()
                .map_err(|source| CoreError::Io {
                    path: PathBuf::from("systemctl"),
                    source,
                })?;
            if out.status.success() {
                return Ok(self.status());
            }
            tracing::debug!(
                stderr = %String::from_utf8_lossy(&out.stderr).trim(),
                "systemctl --user toggle failed; falling back to XDG autostart"
            );
        }

        let desktop_path = self.xdg_desktop_file();
        if enabled {
            ensure_secure_dir(&self.xdg_autostart_dir)?;
            let contents = render_xdg_autostart_desktop(&self.daemon_exec);
            write_file_atomic(&desktop_path, contents.as_bytes())?;
        } else if desktop_path.exists() {
            fs::remove_file(&desktop_path).map_err(|source| CoreError::Io {
                path: desktop_path.clone(),
                source,
            })?;
        }

        Ok(AutostartStatus {
            enabled,
            backend: AutostartBackend::XdgAutostart,
            target: desktop_path.display().to_string(),
            detail: if enabled {
                "XDG autostart desktop entry written".to_owned()
            } else {
                "XDG autostart desktop entry removed".to_owned()
            },
        })
    }
}

fn systemd_unit_exists() -> bool {
    Command::new("systemctl")
        .args(["--user", "cat", "--no-pager", "--quiet", SYSTEMD_USER_UNIT])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn render_xdg_autostart_desktop(daemon_exec: &str) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=CloneDrive Daemon\n\
         Comment=Headless Google Drive background sync and FUSE3 daemon\n\
         Exec={daemon_exec}\n\
         Icon=clonedrive\n\
         Terminal=false\n\
         NoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<(), CoreError> {
    let tmp = path.with_extension("desktop.tmp");
    {
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|source| CoreError::Io {
                path: tmp.clone(),
                source,
            })?;
        f.write_all(bytes).map_err(|source| CoreError::Io {
            path: tmp.clone(),
            source,
        })?;
        f.sync_all().map_err(|source| CoreError::Io {
            path: tmp.clone(),
            source,
        })?;
    }
    fs::rename(&tmp, path).map_err(|source| CoreError::Io {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn xdg_autostart_toggle_enables_and_disables_cleanly() {
        let tmp = TempDir::new().expect("tempdir");
        let mgr = AutostartManager::xdg_only_for_test(
            tmp.path().join("autostart"),
            "/usr/bin/clonedrived",
        );

        let s0 = mgr.status();
        assert!(!s0.enabled);
        assert_eq!(s0.backend, AutostartBackend::XdgAutostart);

        let s1 = mgr.set_enabled(true).expect("enable");
        assert!(s1.enabled);
        assert!(mgr.xdg_desktop_file().is_file());
        let text = fs::read_to_string(mgr.xdg_desktop_file()).expect("read desktop");
        assert!(text.contains("Exec=/usr/bin/clonedrived"));
        assert!(text.contains("X-GNOME-Autostart-enabled=true"));

        let s2 = mgr.set_enabled(false).expect("disable");
        assert!(!s2.enabled);
        assert!(!mgr.xdg_desktop_file().exists());
    }
}
