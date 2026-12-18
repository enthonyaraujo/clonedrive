#![forbid(unsafe_code)]

//! Command-line interface (`clonedrive-cli`) communicating exclusively over session D-Bus
//! with `clonedrived`.

mod config_cmd;
mod desktop_cmd;
mod doctor_cmd;
mod files_cmd;
mod fuse_cmd;
mod offline_cmd;
mod sync_cmd;
mod transfers_cmd;

use crate::config_cmd::{ConfigCommand, handle_config_command};
use crate::desktop_cmd::{AutostartCommand, handle_autostart_command, handle_open_stub};
use crate::doctor_cmd::handle_doctor;
use crate::fuse_cmd::{FuseCommand, handle_fuse_command};
use crate::offline_cmd::{OfflineCommand, handle_offline_command};
use crate::sync_cmd::{SyncCommand, handle_sync_command};
use crate::transfers_cmd::{TransfersCommand, handle_transfers_command};
use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::{Shell, generate};
use clonedrive_core::{Language, TextKey, t};
use clonedrive_ipc::{
    AccountSummary, BUS_NAME, DaemonStatus, DaemonVersionInfo, connect_daemon_proxy_at,
    connect_files_proxy_at, connect_fuse_proxy_at, connect_offline_proxy_at, connect_sync_proxy_at,
    connect_transfers_proxy_at,
};
use serde::Serialize;
use std::io::Read;

/// Native Linux Google Drive CLI client (`clonedrive-cli`).
#[derive(Debug, Parser)]
#[command(
    name = "clonedrive-cli",
    version = clonedrive_core::VERSION,
    about = "Command-line client for clonedrived over session D-Bus"
)]
struct Cli {
    /// Emit structured JSON output suitable for automation scripts.
    #[arg(long, global = true)]
    json: bool,

    /// Override output language (`en` or `pt-BR`).
    #[arg(long, global = true)]
    lang: Option<String>,

    /// Override session D-Bus service name (defaults to `org.clonedrive.Daemon1`).
    #[arg(long, global = true, default_value = BUS_NAME, hide = true)]
    bus_name: String,

    /// Target linked account UUID (optional when exactly one account is linked).
    #[arg(long, global = true)]
    account: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Verify liveness of `clonedrived` over session D-Bus.
    Ping,
    /// Query live daemon status metadata.
    Status,
    /// Show CLI and running daemon version metadata.
    Version,
    /// Pause background daemon orchestration.
    Pause,
    /// Resume background daemon orchestration.
    Resume,
    /// Reload `config.toml` in the running daemon.
    Reload,
    /// Manage linked Google accounts and Personal/BYOC OAuth login.
    Auth {
        #[command(subcommand)]
        action: AuthCommand,
    },
    /// List cloud files, folders, Shared Drives, Shared with me, Recents, Starred, or Trash.
    Ls {
        /// Optional folder `file_id` (defaults to `root` or the selected Shared Drive root).
        folder_id: Option<String>,
        /// View kind: `my-drive`, `shared`, `shared-drives`, `recents`, `starred`, or `trash`.
        #[arg(long, default_value = "my-drive")]
        view: String,
        /// Drive scope (`my_drive` or a Shared Drive ID).
        #[arg(long, default_value = "my_drive")]
        drive: String,
        /// Force remote API refresh instead of cached SQLite metadata.
        #[arg(long)]
        refresh: bool,
    },
    /// Search cloud files (hybrid remote Drive API or `--local-only` SQLite cache).
    Search {
        /// Substring query.
        query: String,
        /// Restrict search to cached local SQLite metadata.
        #[arg(long)]
        local_only: bool,
    },
    /// Create a new folder in Google Drive.
    Mkdir {
        /// New folder name.
        name: String,
        /// Parent folder `file_id` (defaults to `root`).
        #[arg(long, default_value = "root")]
        parent: String,
    },
    /// Move one or more files/folders into a target folder (bounded batch).
    Mv {
        /// Target parent folder `file_id`.
        #[arg(long = "to")]
        target_parent_id: String,
        /// One or more source `file_id`s.
        #[arg(required = true)]
        file_ids: Vec<String>,
    },
    /// Copy one or more files into an optional target folder (bounded batch).
    Cp {
        /// Optional target parent folder `file_id`.
        #[arg(long = "to", default_value = "")]
        target_parent_id: String,
        /// Optional new filename (single-file copy).
        #[arg(long)]
        name: Option<String>,
        /// One or more source `file_id`s.
        #[arg(required = true)]
        file_ids: Vec<String>,
    },
    /// Move one or more files/folders to Trash (`trashed=true`, bounded batch).
    Trash {
        /// One or more `file_id`s.
        #[arg(required = true)]
        file_ids: Vec<String>,
    },
    /// Restore one or more trashed files/folders (`trashed=false`, bounded batch).
    Restore {
        /// One or more `file_id`s.
        #[arg(required = true)]
        file_ids: Vec<String>,
    },
    /// Show detailed metadata, checksums, revisions, and sharing permissions for a file.
    Info {
        /// Google Drive `file_id`.
        file_id: String,
        /// Force remote API refresh.
        #[arg(long)]
        refresh: bool,
    },
    /// Export a Google Workspace document (`files.export` <=10 MiB + best-effort `exportLinks`).
    Export {
        /// Google Workspace `file_id`.
        file_id: String,
        /// Target MIME type (e.g. `application/pdf`, `text/csv`).
        #[arg(long)]
        mime: String,
        /// Destination local file path.
        #[arg(long = "out")]
        dest_path: String,
    },
    /// Display cloud storage quota for the selected account (`AUTH-07`).
    Quota {
        /// Force remote API refresh via `about.get`.
        #[arg(long)]
        refresh: bool,
    },
    /// Download one or more binary files (bounded batch; requires explicit `--acknowledge-abuse` for flagged files).
    Download {
        /// Destination file path (single file) or directory (batch).
        #[arg(long = "out")]
        out_path: String,
        /// Explicitly acknowledge Google malware/abuse warning (`T-I05`, never enabled by default).
        #[arg(long)]
        acknowledge_abuse: bool,
        /// One or more `file_id`s.
        #[arg(required = true)]
        file_ids: Vec<String>,
    },
    /// Upload one or more local files into a cloud folder (bounded batch).
    Upload {
        /// Target parent folder `file_id` (defaults to `root`).
        #[arg(long, default_value = "root")]
        parent: String,
        /// One or more local file paths.
        #[arg(required = true)]
        local_paths: Vec<String>,
    },
    /// Inspect and control persistent background transfers and bandwidth limits (`XFER-05`, `XFER-06`).
    Transfers {
        #[command(subcommand)]
        action: TransfersCommand,
    },
    /// Configure and control bidirectional sync, selective folders, conflicts, and mass-delete gates (`SYNC-02/07/08/09`, `T-D01`).
    Sync {
        #[command(subcommand)]
        action: SyncCommand,
    },
    /// Manage selective offline availability (pin/unpin) and bounded local cache stats (`VFS-05`, `VFS-06`).
    Offline {
        #[command(subcommand)]
        action: OfflineCommand,
    },
    /// Mount, unmount, or inspect unprivileged FUSE3 virtual drives (`VFS-01`, `VFS-02`).
    #[command(alias = "mount")]
    Fuse {
        #[command(subcommand)]
        action: FuseCommand,
    },
    /// Enable, disable, or inspect `clonedrived` login autostart (`LNX-02`, `T8.1`).
    Autostart {
        #[command(subcommand)]
        action: AutostartCommand,
    },
    /// Safely validate and open a `.gdoc`/`.gsheet`/`.gslides` Workspace stub in the default browser (`VFS-07`, `T-E03`).
    OpenStub {
        /// Path to the Workspace stub file.
        path: std::path::PathBuf,
        /// Validate stub JSON & HTTPS URL without launching the browser.
        #[arg(long)]
        dry_run: bool,
    },
    /// Inspect or update non-secret `config.toml` preferences offline (`LNX-08`).
    Config {
        #[command(subcommand)]
        action: ConfigCommand,
    },
    /// Run offline diagnostics covering XDG permissions, SQLite WAL, `storage_journal`, `inotify`, FUSE3, and Secret Service (`LNX-08`).
    Doctor,
    /// Generate shell completion scripts (`bash`, `zsh`, `fish`) via `clap_complete` (`LNX-08`).
    Completions {
        /// Target shell (`bash`, `zsh`, or `fish`).
        shell: Shell,
    },
}

#[derive(Debug, Subcommand)]
enum AuthCommand {
    /// List linked accounts (strictly non-secret metadata).
    List,
    /// Show live authentication & isolation status for one account.
    Status {
        /// Stable internal `AccountId` UUID.
        account_id: String,
    },
    /// Start browser OAuth 2.0 + PKCE login with your own Google Cloud Desktop Client ID
    /// (BYOC or Personal/Testing Mode).
    Login {
        /// Credential ownership mode (`byoc` or `personal`).
        #[arg(long, default_value = "byoc")]
        mode: String,
        /// Google Cloud Desktop OAuth Client ID (`*.apps.googleusercontent.com`).
        #[arg(long)]
        client_id: String,
        /// Read optional OAuth Client Secret from the named environment variable
        /// (avoids exposing secrets in `/proc/<pid>/cmdline`).
        #[arg(long, conflicts_with = "client_secret_stdin")]
        client_secret_env: Option<String>,
        /// Read optional OAuth Client Secret from standard input.
        #[arg(long)]
        client_secret_stdin: bool,
    },
    /// Sign out and remove a linked account (revoking remotely by default).
    Logout {
        /// Stable internal `AccountId` UUID.
        account_id: String,
        /// Skip remote token revocation at Google (`oauth2.googleapis.com/revoke`).
        #[arg(long)]
        no_revoke: bool,
        /// Also delete this account's isolated local `0700` cache & state directories.
        #[arg(long)]
        purge_local: bool,
    },
}

#[derive(Debug, Serialize)]
struct PingOutput {
    reply: String,
    bus_name: String,
}

#[derive(Debug, Serialize)]
struct VersionOutput {
    cli_version: String,
    daemon: DaemonVersionInfo,
}

#[derive(Debug, Serialize)]
struct ToggleOutput {
    paused: bool,
}

#[derive(Debug, Serialize)]
struct ReloadOutput {
    reloaded: bool,
}

#[derive(Debug, Serialize)]
struct LogoutOutput {
    account_id: String,
    removed: bool,
    revoked_remote: bool,
    purged_local: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let lang = cli
        .lang
        .as_deref()
        .and_then(Language::parse_tag)
        .unwrap_or_else(Language::detect_from_env);

    // Offline-capable local commands run without requiring `clonedrived` over session D-Bus.
    match cli.command {
        Command::Autostart { action } => return handle_autostart_command(action, cli.json),
        Command::OpenStub { path, dry_run } => return handle_open_stub(&path, dry_run, cli.json),
        Command::Config { action } => return handle_config_command(action, cli.json),
        Command::Doctor => return handle_doctor(cli.json).await,
        Command::Completions { shell } => {
            let mut cmd = Cli::command();
            generate(shell, &mut cmd, "clonedrive-cli", &mut std::io::stdout());
            return Ok(());
        }
        _ => {}
    }

    let connection = zbus::Connection::session().await.context(
        "failed to connect to Linux session D-Bus (ensure DBUS_SESSION_BUS_ADDRESS is active)",
    )?;
    let proxy = connect_daemon_proxy_at(&connection, &cli.bus_name)
        .await
        .context("failed to build D-Bus proxy for clonedrived")?;
    let files_proxy = connect_files_proxy_at(&connection, &cli.bus_name)
        .await
        .context("failed to build Files1 D-Bus proxy for clonedrived")?;
    let transfers_proxy = connect_transfers_proxy_at(&connection, &cli.bus_name)
        .await
        .context("failed to build Transfers1 D-Bus proxy for clonedrived")?;
    let sync_proxy = connect_sync_proxy_at(&connection, &cli.bus_name)
        .await
        .context("failed to build Sync1 D-Bus proxy for clonedrived")?;
    let offline_proxy = connect_offline_proxy_at(&connection, &cli.bus_name)
        .await
        .context("failed to build Offline1 D-Bus proxy for clonedrived")?;
    let fuse_proxy = connect_fuse_proxy_at(&connection, &cli.bus_name)
        .await
        .context("failed to build Fuse1 D-Bus proxy for clonedrived")?;

    dispatch_command(
        &proxy,
        &files_proxy,
        &transfers_proxy,
        &sync_proxy,
        &offline_proxy,
        &fuse_proxy,
        cli.command,
        cli.account.as_deref(),
        cli.json,
        &cli.bus_name,
        lang,
    )
    .await
}

#[allow(clippy::too_many_lines)]
#[allow(clippy::too_many_arguments)]
async fn dispatch_command(
    proxy: &clonedrive_ipc::DaemonProxy<'_>,
    files: &clonedrive_ipc::FilesProxy<'_>,
    transfers: &clonedrive_ipc::TransfersProxy<'_>,
    sync: &clonedrive_ipc::SyncProxy<'_>,
    offline: &clonedrive_ipc::OfflineProxy<'_>,
    fuse: &clonedrive_ipc::FuseProxy<'_>,
    command: Command,
    account: Option<&str>,
    json: bool,
    bus_name: &str,
    lang: Language,
) -> Result<()> {
    match command {
        Command::Ping => {
            let reply = proxy
                .ping()
                .await
                .context("clonedrived did not respond to Ping (is clonedrived running?)")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&PingOutput {
                        reply,
                        bus_name: bus_name.to_owned(),
                    })?
                );
            } else {
                println!("{reply}");
            }
        }
        Command::Status => {
            let status: DaemonStatus = proxy
                .get_status()
                .await
                .context("failed to query daemon status (is clonedrived running?)")?;
            print_status(&status, json, lang)?;
        }
        Command::Version => {
            let daemon = proxy
                .get_version()
                .await
                .context("failed to query daemon version (is clonedrived running?)")?;
            let out = VersionOutput {
                cli_version: clonedrive_core::VERSION.to_owned(),
                daemon,
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                println!("clonedrive-cli {}", out.cli_version);
                println!(
                    "clonedrived {} (ipc v{}, pid {}, {})",
                    out.daemon.version,
                    out.daemon.ipc_schema_version,
                    out.daemon.pid,
                    out.daemon.protocol
                );
            }
        }
        Command::Pause => {
            let paused = proxy
                .set_paused(true)
                .await
                .context("failed to pause daemon")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&ToggleOutput { paused })?
                );
            } else {
                println!("{}", t(lang, TextKey::DaemonPaused));
            }
        }
        Command::Resume => {
            let paused = proxy
                .set_paused(false)
                .await
                .context("failed to resume daemon")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&ToggleOutput { paused })?
                );
            } else {
                println!("{}", t(lang, TextKey::DaemonRunning));
            }
        }
        Command::Reload => {
            let reloaded = proxy
                .reload_config()
                .await
                .context("failed to reload daemon configuration")?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&ReloadOutput { reloaded })?
                );
            } else {
                println!("reloaded: {reloaded}");
            }
        }
        Command::Auth { action } => dispatch_auth(proxy, action, json, lang).await?,
        Command::Ls {
            folder_id,
            view,
            drive,
            refresh,
        } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_ls(
                files,
                &acct,
                folder_id.as_deref(),
                &view,
                &drive,
                refresh,
                json,
            )
            .await?;
        }
        Command::Search { query, local_only } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_search(files, &acct, &query, local_only, json).await?;
        }
        Command::Mkdir { name, parent } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_mkdir(files, &acct, &name, &parent, json).await?;
        }
        Command::Mv {
            target_parent_id,
            file_ids,
        } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_mv(files, &acct, file_ids, &target_parent_id, json).await?;
        }
        Command::Cp {
            target_parent_id,
            name,
            file_ids,
        } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_cp(
                files,
                &acct,
                file_ids,
                &target_parent_id,
                name.as_deref(),
                json,
            )
            .await?;
        }
        Command::Trash { file_ids } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_trash(files, &acct, file_ids, json).await?;
        }
        Command::Restore { file_ids } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_restore(files, &acct, file_ids, json).await?;
        }
        Command::Info { file_id, refresh } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_info(files, &acct, &file_id, refresh, json).await?;
        }
        Command::Export {
            file_id,
            mime,
            dest_path,
        } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_export(files, &acct, &file_id, &mime, &dest_path, json).await?;
        }
        Command::Quota { refresh } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_quota(files, &acct, refresh, json).await?;
        }
        Command::Download {
            out_path,
            acknowledge_abuse,
            file_ids,
        } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_download(files, &acct, file_ids, &out_path, acknowledge_abuse, json)
                .await?;
        }
        Command::Upload {
            parent,
            local_paths,
        } => {
            let acct = files_cmd::resolve_account_id(proxy, account).await?;
            files_cmd::cmd_upload(files, &acct, local_paths, &parent, json).await?;
        }
        Command::Transfers { action } => {
            handle_transfers_command(proxy, transfers, action, account, json).await?;
        }
        Command::Sync { action } => {
            handle_sync_command(proxy, sync, action, account, json).await?;
        }
        Command::Offline { action } => {
            handle_offline_command(proxy, offline, action, account, json).await?;
        }
        Command::Fuse { action } => {
            handle_fuse_command(proxy, fuse, action, account, json).await?;
        }
        Command::Autostart { .. }
        | Command::OpenStub { .. }
        | Command::Config { .. }
        | Command::Doctor
        | Command::Completions { .. } => {
            unreachable!("offline commands handled before D-Bus connection");
        }
    }

    Ok(())
}

async fn dispatch_auth(
    proxy: &clonedrive_ipc::DaemonProxy<'_>,
    action: AuthCommand,
    json: bool,
    lang: Language,
) -> Result<()> {
    match action {
        AuthCommand::List => {
            let accounts = proxy
                .list_accounts()
                .await
                .context("failed to list linked accounts over D-Bus")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&accounts)?);
            } else if accounts.is_empty() {
                println!("{}", t(lang, TextKey::AccountsEmptyHint));
            } else {
                for acct in &accounts {
                    print_account_line(acct, lang);
                }
            }
        }
        AuthCommand::Status { account_id } => {
            let acct = proxy
                .get_account_status(&account_id)
                .await
                .with_context(|| format!("failed to query account status for '{account_id}'"))?;
            if json {
                println!("{}", serde_json::to_string_pretty(&acct)?);
            } else {
                print_account_details(&acct, lang);
            }
        }
        AuthCommand::Login {
            mode,
            client_id,
            client_secret_env,
            client_secret_stdin,
        } => {
            let client_secret = read_optional_secret(client_secret_env, client_secret_stdin)?;
            if !json {
                eprintln!("{}", t(lang, TextKey::AccountsSigningIn));
            }
            let acct = proxy
                .start_login(&mode, client_id.trim(), &client_secret)
                .await
                .context("OAuth login failed")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&acct)?);
            } else {
                print_account_details(&acct, lang);
            }
        }
        AuthCommand::Logout {
            account_id,
            no_revoke,
            purge_local,
        } => {
            let revoke_remote = !no_revoke;
            let removed = proxy
                .remove_account(&account_id, revoke_remote, purge_local)
                .await
                .with_context(|| format!("failed to remove account '{account_id}'"))?;
            let out = LogoutOutput {
                account_id,
                removed,
                revoked_remote: revoke_remote,
                purged_local: purge_local,
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&out)?);
            } else {
                println!(
                    "removed={} account_id={} revoked_remote={} purged_local={}",
                    out.removed, out.account_id, out.revoked_remote, out.purged_local
                );
            }
        }
    }
    Ok(())
}

fn read_optional_secret(env_var: Option<String>, from_stdin: bool) -> Result<String> {
    if let Some(var_name) = env_var {
        let value = std::env::var(&var_name).with_context(|| {
            format!("environment variable '{var_name}' for --client-secret-env is not set")
        })?;
        return Ok(value.trim().to_owned());
    }
    if from_stdin {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .context("failed to read OAuth client_secret from stdin")?;
        return Ok(buf.trim().to_owned());
    }
    Ok(String::new())
}

fn print_account_line(acct: &AccountSummary, lang: Language) {
    let status_label = match acct.auth_state.as_str() {
        "authenticated" => t(lang, TextKey::AccountsStatusAuthenticated),
        "reauth_required" => t(lang, TextKey::AccountsStatusReauthRequired),
        _ => t(lang, TextKey::AccountsStatusSignedOut),
    };
    println!(
        "{} | {} <{}> | mode={} | status={}",
        acct.account_id, acct.display_name, acct.email, acct.auth_mode, status_label
    );
}

fn print_account_details(acct: &AccountSummary, lang: Language) {
    print_account_line(acct, lang);
    println!("  state_dir: {}", acct.state_dir);
    println!("  cache_dir: {}", acct.cache_dir);
    println!("  mount_dir: {}", acct.mount_dir);
    if acct.testing_mode_hint {
        println!("  note: {}", t(lang, TextKey::AccountsTestingCaveat));
    }
    if !acct.last_auth_error.is_empty() {
        println!("  last_auth_error: {}", acct.last_auth_error);
    }
}

fn print_status(status: &DaemonStatus, json: bool, lang: Language) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(status)?);
    } else {
        let state_label = if status.paused {
            t(lang, TextKey::DaemonPaused)
        } else {
            t(lang, TextKey::DaemonRunning)
        };
        println!("{}: {}", t(lang, TextKey::DaemonConnected), state_label);
        println!(
            "{}: {} (pid {}, uptime {}s)",
            t(lang, TextKey::MetricDaemonVersion),
            status.daemon_version,
            status.pid,
            status.uptime_secs
        );
        println!(
            "{}: {}",
            t(lang, TextKey::MetricAccountsLinked),
            status.linked_accounts
        );
        println!("config: {}", status.config_path);
    }
    Ok(())
}
