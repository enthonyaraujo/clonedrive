use anyhow::{Context, Result, bail};
use clonedrive_core::{AppConfig, AppPaths, AutostartManager, redact_secrets};
use clonedrive_storage::{AccountRegistryDb, AccountStateDb};
use serde::Serialize;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CheckStatus {
    Ok,
    Warn,
    Error,
}

#[derive(Debug, Serialize)]
struct DoctorCheck {
    name: String,
    status: CheckStatus,
    detail: String,
}

#[derive(Debug, Serialize)]
struct DoctorReport {
    version: String,
    overall_ok: bool,
    checks: Vec<DoctorCheck>,
}

/// Runs comprehensive offline diagnostics (`LNX-08`, `T8.3`) covering XDG permissions,
/// `config.toml`, SQLite WAL integrity, `storage_journal` cleanliness, `inotify` sysctl limits,
/// unprivileged FUSE3 readiness, Secret Service, and Linux desktop integration.
///
/// Security invariant (`T-I01`, `T8.3`): all rendered output is passed through [`redact_secrets`]
/// so OAuth tokens or client secrets can never be exported.
#[allow(clippy::too_many_lines)]
pub(crate) async fn handle_doctor(json: bool) -> Result<()> {
    let paths = AppPaths::resolve().context("failed to resolve Linux XDG paths")?;
    let mut checks: Vec<DoctorCheck> = Vec::new();

    // 1. XDG directories & permissions (`0700`)
    checks.push(check_xdg_permissions(&paths));

    // 2. Configuration parseability (`config.toml`)
    checks.push(check_config_file(&paths));

    // 3. SQLite WAL & `storage_journal` integrity (registry + every per-account state DB)
    checks.extend(check_sqlite_and_journals(&paths));

    // 4. Kernel `inotify` watch & instance limits (`SYNC-05`)
    checks.push(check_inotify_limits());

    // 5. Unprivileged FUSE3 (`/dev/fuse` + `fusermount3`, `VFS-01`)
    checks.push(check_fuse3_readiness());

    // 6. Session D-Bus Secret Service (`oo7`, `T-I02`), Notifications (`LNX-04`), & SNI (`LNX-05`)
    checks.extend(check_session_dbus_services().await);

    // 7. Login autostart state (`LNX-02`)
    let autostart = AutostartManager::resolve_default().status();
    checks.push(DoctorCheck {
        name: "autostart".to_owned(),
        status: CheckStatus::Ok,
        detail: format!(
            "{} ({}): {}",
            if autostart.enabled {
                "enabled"
            } else {
                "disabled"
            },
            autostart.backend.as_str(),
            autostart.detail
        ),
    });

    // Redact every detail string as mandatory defense-in-depth (`T8.3`, `T-I01`).
    for c in &mut checks {
        c.detail = redact_secrets(&c.detail);
    }

    let overall_ok = !checks.iter().any(|c| c.status == CheckStatus::Error);
    let report = DoctorReport {
        version: clonedrive_core::VERSION.to_owned(),
        overall_ok,
        checks,
    };

    if json {
        let raw = serde_json::to_string_pretty(&report)?;
        println!("{}", redact_secrets(&raw));
    } else {
        println!("CloneDrive Doctor v{}", report.version);
        for c in &report.checks {
            let tag = match c.status {
                CheckStatus::Ok => "OK  ",
                CheckStatus::Warn => "WARN",
                CheckStatus::Error => "ERR ",
            };
            println!("  [{tag}] {}: {}", c.name, c.detail);
        }
    }

    if !overall_ok {
        bail!("doctor detected one or more critical errors");
    }
    Ok(())
}

fn check_xdg_permissions(paths: &AppPaths) -> DoctorCheck {
    let mut insecure = Vec::new();
    for (label, dir) in [
        ("config", paths.config_dir()),
        ("state", paths.state_dir()),
        ("cache", paths.cache_dir()),
    ] {
        if let Ok(meta) = fs::metadata(dir) {
            let mode = meta.permissions().mode() & 0o777;
            if (mode & 0o077) != 0 {
                insecure.push(format!(
                    "{label} ({dir_s}) has mode {mode:o}",
                    dir_s = dir.display()
                ));
            }
        }
    }
    if insecure.is_empty() {
        DoctorCheck {
            name: "xdg_permissions".to_owned(),
            status: CheckStatus::Ok,
            detail: format!(
                "isolated XDG roots under {} / {} enforce owner-only permissions",
                paths.config_dir().display(),
                paths.state_dir().display()
            ),
        }
    } else {
        DoctorCheck {
            name: "xdg_permissions".to_owned(),
            status: CheckStatus::Warn,
            detail: format!(
                "overly permissive XDG directories (expected 0700): {}",
                insecure.join(", ")
            ),
        }
    }
}

fn check_config_file(paths: &AppPaths) -> DoctorCheck {
    let cfg_path = paths.config_file();
    if !cfg_path.exists() {
        return DoctorCheck {
            name: "config".to_owned(),
            status: CheckStatus::Ok,
            detail: format!("using defaults ({} not created yet)", cfg_path.display()),
        };
    }
    match AppConfig::load_or_default(&cfg_path) {
        Ok(cfg) => DoctorCheck {
            name: "config".to_owned(),
            status: CheckStatus::Ok,
            detail: format!(
                "valid config v{} at {} (max_cache={} MiB)",
                cfg.schema_version,
                cfg_path.display(),
                cfg.cache.max_cache_bytes / (1024 * 1024)
            ),
        },
        Err(err) => DoctorCheck {
            name: "config".to_owned(),
            status: CheckStatus::Error,
            detail: format!("invalid config at {}: {err}", cfg_path.display()),
        },
    }
}

fn check_sqlite_and_journals(paths: &AppPaths) -> Vec<DoctorCheck> {
    let mut out = Vec::new();
    let reg_path = paths.accounts_registry_db();
    if !reg_path.exists() {
        out.push(DoctorCheck {
            name: "sqlite_registry".to_owned(),
            status: CheckStatus::Ok,
            detail: format!(
                "accounts registry not initialized yet ({})",
                reg_path.display()
            ),
        });
        return out;
    }

    match AccountRegistryDb::open(&reg_path) {
        Ok(reg) => {
            let integrity: String = reg
                .connection()
                .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
                .unwrap_or_else(|e| format!("error: {e}"));
            let accounts = reg.list_accounts().unwrap_or_default();
            let ok = integrity.eq_ignore_ascii_case("ok");
            out.push(DoctorCheck {
                name: "sqlite_registry".to_owned(),
                status: if ok {
                    CheckStatus::Ok
                } else {
                    CheckStatus::Error
                },
                detail: format!(
                    "accounts.sqlite integrity={integrity}, schema=v{}, linked_accounts={}",
                    reg.schema_version(),
                    accounts.len()
                ),
            });

            for acct in accounts {
                let acct_paths = paths.account_paths(acct.account_id);
                let state_db_path = acct_paths.state_db();
                if !state_db_path.exists() {
                    continue;
                }
                out.push(check_single_account_db(
                    &acct.account_id.to_string(),
                    &state_db_path,
                ));
            }
        }
        Err(err) => {
            out.push(DoctorCheck {
                name: "sqlite_registry".to_owned(),
                status: CheckStatus::Error,
                detail: format!("failed to open {}: {err}", reg_path.display()),
            });
        }
    }

    out
}

fn check_single_account_db(account_id: &str, path: &Path) -> DoctorCheck {
    let name = format!("sqlite_account_{}", &account_id[..account_id.len().min(8)]);
    match AccountStateDb::open(path) {
        Ok(db) => {
            let integrity: String = db
                .connection()
                .query_row("PRAGMA integrity_check;", [], |r| r.get(0))
                .unwrap_or_else(|e| format!("error: {e}"));
            let journal_mode: String = db
                .connection()
                .pragma_query_value(None, "journal_mode", |r| r.get(0))
                .unwrap_or_else(|_| "unknown".to_owned());
            let pending_journal = db.list_journal_entries().map_or(0, |v| v.len());
            let conflicts = db.list_conflicts(true).map_or(0, |v| v.len());

            let status = if !integrity.eq_ignore_ascii_case("ok") {
                CheckStatus::Error
            } else if pending_journal > 0 || conflicts > 0 {
                CheckStatus::Warn
            } else {
                CheckStatus::Ok
            };
            DoctorCheck {
                name,
                status,
                detail: format!(
                    "integrity={integrity}, mode={journal_mode}, unfinished_storage_journal={pending_journal}, unresolved_conflicts={conflicts}"
                ),
            }
        }
        Err(err) => DoctorCheck {
            name,
            status: CheckStatus::Error,
            detail: format!("failed to open {}: {err}", path.display()),
        },
    }
}

fn check_inotify_limits() -> DoctorCheck {
    let watches = fs::read_to_string("/proc/sys/fs/inotify/max_user_watches")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok());
    let instances = fs::read_to_string("/proc/sys/fs/inotify/max_user_instances")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok());

    match (watches, instances) {
        (Some(w), Some(i)) if w >= 65_536 && i >= 256 => DoctorCheck {
            name: "inotify_limits".to_owned(),
            status: CheckStatus::Ok,
            detail: format!("max_user_watches={w}, max_user_instances={i}"),
        },
        (Some(w), Some(i)) => DoctorCheck {
            name: "inotify_limits".to_owned(),
            status: CheckStatus::Warn,
            detail: format!(
                "low inotify limits (max_user_watches={w}, max_user_instances={i}); recommended: sudo sysctl fs.inotify.max_user_watches=524288"
            ),
        },
        _ => DoctorCheck {
            name: "inotify_limits".to_owned(),
            status: CheckStatus::Warn,
            detail: "unable to read /proc/sys/fs/inotify limits".to_owned(),
        },
    }
}

fn check_fuse3_readiness() -> DoctorCheck {
    let dev_fuse = Path::new("/dev/fuse").exists();
    let fusermount = Command::new("fusermount3")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());

    match (dev_fuse, fusermount) {
        (true, Some(ver)) => DoctorCheck {
            name: "fuse3".to_owned(),
            status: CheckStatus::Ok,
            detail: format!("/dev/fuse present, {ver}"),
        },
        (false, _) => DoctorCheck {
            name: "fuse3".to_owned(),
            status: CheckStatus::Warn,
            detail: "/dev/fuse unavailable (virtual drive mount requires FUSE3 kernel module)"
                .to_owned(),
        },
        (true, None) => DoctorCheck {
            name: "fuse3".to_owned(),
            status: CheckStatus::Warn,
            detail: "/dev/fuse present, but fusermount3 binary not found in PATH".to_owned(),
        },
    }
}

async fn check_session_dbus_services() -> Vec<DoctorCheck> {
    let Ok(conn) = zbus::Connection::session().await else {
        return vec![DoctorCheck {
            name: "session_dbus".to_owned(),
            status: CheckStatus::Warn,
            detail: "session D-Bus unavailable (DBUS_SESSION_BUS_ADDRESS not set)".to_owned(),
        }];
    };

    let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn).await else {
        return vec![DoctorCheck {
            name: "session_dbus".to_owned(),
            status: CheckStatus::Warn,
            detail: "unable to query org.freedesktop.DBus".to_owned(),
        }];
    };

    let has_secrets = has_owner(&dbus, "org.freedesktop.secrets").await;
    let has_notifications = has_owner(&dbus, "org.freedesktop.Notifications").await;
    let has_sni = has_owner(&dbus, "org.kde.StatusNotifierWatcher").await
        || has_owner(&dbus, "org.freedesktop.StatusNotifierWatcher").await;

    vec![
        DoctorCheck {
            name: "secret_service".to_owned(),
            status: if has_secrets {
                CheckStatus::Ok
            } else {
                CheckStatus::Warn
            },
            detail: if has_secrets {
                "org.freedesktop.secrets active (oo7 encrypted keyring ready)".to_owned()
            } else {
                "org.freedesktop.secrets not active (CloneDrive fails closed without plaintext token storage)"
                    .to_owned()
            },
        },
        DoctorCheck {
            name: "desktop_notifications".to_owned(),
            status: if has_notifications {
                CheckStatus::Ok
            } else {
                CheckStatus::Warn
            },
            detail: if has_notifications {
                "org.freedesktop.Notifications active".to_owned()
            } else {
                "org.freedesktop.Notifications unavailable in current session".to_owned()
            },
        },
        DoctorCheck {
            name: "sni_tray_watcher".to_owned(),
            status: CheckStatus::Ok,
            detail: if has_sni {
                "StatusNotifierWatcher active (optional ksni tray available)".to_owned()
            } else {
                "no StatusNotifierWatcher (clean GNOME degradation — use app launcher & notifications)"
                    .to_owned()
            },
        },
    ]
}

async fn has_owner(dbus: &zbus::fdo::DBusProxy<'_>, name: &str) -> bool {
    let Ok(bn) = zbus::names::BusName::try_from(name) else {
        return false;
    };
    dbus.name_has_owner(bn).await.unwrap_or(false)
}
