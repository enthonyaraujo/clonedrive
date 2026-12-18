use anyhow::{Context, Result, bail};
use clap::Subcommand;
use clonedrive_core::{AppConfig, AppPaths, Language, ThemePreference};
use serde::Serialize;

#[derive(Debug, Subcommand)]
pub(crate) enum ConfigCommand {
    /// Print the active non-secret `config.toml` values.
    Show,
    /// Print the resolved `config.toml` path.
    Path,
    /// Update a supported configuration key atomically (`0600`).
    Set {
        /// Dotted key name (e.g. `theme`, `language`, `desktop.tray_enabled`, `cache.max_cache_bytes`).
        key: String,
        /// New value.
        value: String,
    },
}

#[derive(Debug, Serialize)]
struct ConfigPathOutput {
    config_path: String,
    exists: bool,
}

#[derive(Debug, Serialize)]
struct ConfigSetOutput {
    key: String,
    value: String,
    config_path: String,
}

pub(crate) fn handle_config_command(action: ConfigCommand, json: bool) -> Result<()> {
    let paths = AppPaths::resolve().context("failed to resolve Linux XDG paths")?;
    let cfg_path = paths.config_file();

    match action {
        ConfigCommand::Path => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&ConfigPathOutput {
                        config_path: cfg_path.display().to_string(),
                        exists: cfg_path.exists(),
                    })?
                );
            } else {
                println!("{}", cfg_path.display());
            }
        }
        ConfigCommand::Show => {
            let cfg = AppConfig::load_or_default(&cfg_path)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&cfg)?);
            } else {
                println!("{}", toml::to_string_pretty(&cfg)?);
            }
        }
        ConfigCommand::Set { key, value } => {
            let mut cfg = AppConfig::load_or_default(&cfg_path)?;
            apply_config_key(&mut cfg, &key, &value)?;
            cfg.save_atomic(&cfg_path)?;

            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&ConfigSetOutput {
                        key,
                        value,
                        config_path: cfg_path.display().to_string(),
                    })?
                );
            } else {
                println!("Updated {key} = {value} in {}", cfg_path.display());
            }
        }
    }

    Ok(())
}

fn apply_config_key(cfg: &mut AppConfig, key: &str, value: &str) -> Result<()> {
    match key {
        "theme" => {
            cfg.theme = match value.to_ascii_lowercase().as_str() {
                "auto" => ThemePreference::Auto,
                "light" => ThemePreference::Light,
                "dark" => ThemePreference::Dark,
                _ => bail!("invalid theme '{value}' (expected: auto, light, dark)"),
            };
        }
        "language" => {
            cfg.language = Language::parse_tag(value).ok_or_else(|| {
                anyhow::anyhow!("invalid language '{value}' (expected: en, pt-BR)")
            })?;
        }
        "desktop.autostart_enabled" => cfg.desktop.autostart_enabled = parse_bool(key, value)?,
        "desktop.notifications_enabled" => {
            cfg.desktop.notifications_enabled = parse_bool(key, value)?;
        }
        "desktop.notify_batch_complete" => {
            cfg.desktop.notify_batch_complete = parse_bool(key, value)?;
        }
        "desktop.tray_enabled" => cfg.desktop.tray_enabled = parse_bool(key, value)?,
        "cache.max_cache_bytes" => cfg.cache.max_cache_bytes = parse_u64(key, value)?,
        "cache.min_free_space_bytes" => cfg.cache.min_free_space_bytes = parse_u64(key, value)?,
        "transfers.upload_limit_kib_s" => {
            cfg.transfers.upload_limit_kib_s = parse_u64(key, value)?;
        }
        "transfers.download_limit_kib_s" => {
            cfg.transfers.download_limit_kib_s = parse_u64(key, value)?;
        }
        "transfers.force_http1_uploads" => {
            cfg.transfers.force_http1_uploads = parse_bool(key, value)?;
        }
        "fuse.show_shared_with_me" => cfg.fuse.show_shared_with_me = parse_bool(key, value)?,
        "fuse.writeback_debounce_secs" => {
            cfg.fuse.writeback_debounce_secs = parse_u64(key, value)?;
        }
        "logging.level" => {
            let lvl = value.to_ascii_lowercase();
            if !matches!(lvl.as_str(), "error" | "warn" | "info" | "debug" | "trace") {
                bail!(
                    "invalid logging.level '{value}' (expected: error, warn, info, debug, trace)"
                );
            }
            cfg.logging.level = lvl;
        }
        _ => bail!("unsupported config key '{key}'"),
    }
    Ok(())
}

fn parse_bool(key: &str, value: &str) -> Result<bool> {
    value
        .parse::<bool>()
        .with_context(|| format!("expected boolean (true/false) for '{key}', got '{value}'"))
}

fn parse_u64(key: &str, value: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .with_context(|| format!("expected unsigned integer for '{key}', got '{value}'"))
}
