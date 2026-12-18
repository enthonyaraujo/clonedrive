use clonedrive_core::{AppConfig, Language, redact_secrets};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zbus::Variant;

/// Cooldown window preventing identical repeated notifications from flooding the desktop.
const DEFAULT_DEDUP_COOLDOWN: Duration = Duration::from_secs(30);

/// Critical desktop notification events emitted by `clonedrived` (`LNX-04`, `T8.2`).
///
/// Security invariant (`T-I01`, `T8.2`): payloads carry ONLY non-secret operational metadata
/// (never file contents, OAuth tokens, refresh tokens, or client secrets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopNotificationEvent {
    /// Sync or FUSE3 conflict preserved both versions and requires user attention.
    ConflictDetected {
        account_email: String,
        rel_path: String,
        conflict_count: usize,
    },
    /// Mass-deletion circuit breaker halted propagation pending explicit user confirmation (`T-D01`).
    MassDeletionHalted {
        account_email: String,
        delete_count: usize,
        total_tracked: usize,
    },
    /// Account refresh token expired or was revoked (`TS-10`).
    OAuthReauthRequired {
        account_email: String,
        testing_mode_hint: bool,
    },
    /// Free disk space dropped below `min_free_space_bytes` (`ENOSPC`, `TS-09`).
    DiskSpaceExhausted {
        available_mib: u64,
        required_mib: u64,
    },
    /// Optional summary notification when a large background transfer batch finishes.
    BatchTransfersCompleted {
        completed_count: usize,
        failed_count: usize,
    },
}

/// Urgency level per Freedesktop Desktop Notifications Specification (`0=low, 1=normal, 2=critical`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationUrgency {
    Low = 0,
    Normal = 1,
    Critical = 2,
}

/// Rendered, secret-redacted notification ready for `org.freedesktop.Notifications::Notify`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedNotification {
    pub dedup_key: String,
    pub summary: String,
    pub body: String,
    pub urgency: NotificationUrgency,
    pub icon: &'static str,
    pub timeout_ms: i32,
}

/// Outcome of attempting to deliver a desktop notification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotificationDelivery {
    /// Accepted by `org.freedesktop.Notifications` with assigned notification ID.
    Sent { id: u32 },
    /// Suppressed because notifications (or optional batch alerts) are disabled in `config.toml`.
    SkippedDisabled,
    /// Suppressed because an identical notification was already sent inside the cooldown window.
    SkippedRateLimited,
    /// Notification daemon is unavailable in the current session (e.g. headless server).
    Unavailable { reason: String },
}

/// Renders `event` in `lang` while passing both summary and body through [`redact_secrets`] as
/// mandatory defense in depth (`T-I01`, `T8.2`).
#[allow(clippy::too_many_lines)]
pub fn render_notification(
    event: &DesktopNotificationEvent,
    lang: Language,
) -> RenderedNotification {
    let (dedup_key, summary, body, urgency, icon, timeout_ms) = match (event, lang) {
        (
            DesktopNotificationEvent::ConflictDetected {
                account_email,
                rel_path,
                conflict_count,
            },
            Language::PtBr,
        ) => (
            format!("conflict:{account_email}:{rel_path}"),
            "CloneDrive — Conflito de arquivo preservado".to_owned(),
            format!(
                "Ambas as versões de '{rel_path}' ({account_email}) foram preservadas ({conflict_count} conflito(s) pendente(s)). Abra o CloneDrive para resolver."
            ),
            NotificationUrgency::Critical,
            "dialog-warning",
            0,
        ),
        (
            DesktopNotificationEvent::ConflictDetected {
                account_email,
                rel_path,
                conflict_count,
            },
            Language::En,
        ) => (
            format!("conflict:{account_email}:{rel_path}"),
            "CloneDrive — File conflict preserved".to_owned(),
            format!(
                "Both versions of '{rel_path}' ({account_email}) were safely preserved ({conflict_count} unresolved conflict(s)). Open CloneDrive to resolve."
            ),
            NotificationUrgency::Critical,
            "dialog-warning",
            0,
        ),
        (
            DesktopNotificationEvent::MassDeletionHalted {
                account_email,
                delete_count,
                total_tracked,
            },
            Language::PtBr,
        ) => (
            format!("mass_delete:{account_email}"),
            "CloneDrive — Exclusão em massa bloqueada".to_owned(),
            format!(
                "Bloqueadas {delete_count} exclusões de {total_tracked} arquivos ({account_email}) por segurança. Confirme manualmente no CloneDrive ou via CLI."
            ),
            NotificationUrgency::Critical,
            "security-high",
            0,
        ),
        (
            DesktopNotificationEvent::MassDeletionHalted {
                account_email,
                delete_count,
                total_tracked,
            },
            Language::En,
        ) => (
            format!("mass_delete:{account_email}"),
            "CloneDrive — Mass deletion halted".to_owned(),
            format!(
                "Halted {delete_count} deletions out of {total_tracked} tracked files ({account_email}) for safety. Confirm explicitly in CloneDrive or via CLI."
            ),
            NotificationUrgency::Critical,
            "security-high",
            0,
        ),
        (
            DesktopNotificationEvent::OAuthReauthRequired {
                account_email,
                testing_mode_hint,
            },
            Language::PtBr,
        ) => {
            let hint = if *testing_mode_hint {
                " (O modo Testing do Google expira tokens após 7 dias)."
            } else {
                ""
            };
            (
                format!("reauth:{account_email}"),
                "CloneDrive — Reautenticação necessária".to_owned(),
                format!(
                    "A sessão da conta {account_email} expirou ou foi revogada{hint} Faça login novamente no CloneDrive."
                ),
                NotificationUrgency::Critical,
                "dialog-password",
                0,
            )
        }
        (
            DesktopNotificationEvent::OAuthReauthRequired {
                account_email,
                testing_mode_hint,
            },
            Language::En,
        ) => {
            let hint = if *testing_mode_hint {
                " (Google Testing mode expires refresh tokens after 7 days)."
            } else {
                ""
            };
            (
                format!("reauth:{account_email}"),
                "CloneDrive — Re-authentication required".to_owned(),
                format!(
                    "Account {account_email} session expired or was revoked{hint} Please sign in again in CloneDrive."
                ),
                NotificationUrgency::Critical,
                "dialog-password",
                0,
            )
        }
        (
            DesktopNotificationEvent::DiskSpaceExhausted {
                available_mib,
                required_mib,
            },
            Language::PtBr,
        ) => (
            "enospc".to_owned(),
            "CloneDrive — Espaço em disco insuficiente".to_owned(),
            format!(
                "Transferências pausadas com segurança: {available_mib} MiB livres (reserva mínima: {required_mib} MiB)."
            ),
            NotificationUrgency::Critical,
            "drive-harddisk",
            0,
        ),
        (
            DesktopNotificationEvent::DiskSpaceExhausted {
                available_mib,
                required_mib,
            },
            Language::En,
        ) => (
            "enospc".to_owned(),
            "CloneDrive — Low disk space".to_owned(),
            format!(
                "Transfers safely paused: {available_mib} MiB free (minimum reserve: {required_mib} MiB)."
            ),
            NotificationUrgency::Critical,
            "drive-harddisk",
            0,
        ),
        (
            DesktopNotificationEvent::BatchTransfersCompleted {
                completed_count,
                failed_count,
            },
            Language::PtBr,
        ) => (
            format!("batch:{completed_count}:{failed_count}"),
            "CloneDrive — Lote de transferências concluído".to_owned(),
            format!("{completed_count} concluída(s), {failed_count} falha(s)."),
            NotificationUrgency::Normal,
            "clonedrive",
            5_000,
        ),
        (
            DesktopNotificationEvent::BatchTransfersCompleted {
                completed_count,
                failed_count,
            },
            Language::En,
        ) => (
            format!("batch:{completed_count}:{failed_count}"),
            "CloneDrive — Transfer batch complete".to_owned(),
            format!("{completed_count} completed, {failed_count} failed."),
            NotificationUrgency::Normal,
            "clonedrive",
            5_000,
        ),
    };

    RenderedNotification {
        dedup_key,
        summary: redact_secrets(&summary),
        body: redact_secrets(&body),
        urgency,
        icon,
        timeout_ms,
    }
}

/// Pure-Rust Freedesktop Desktop Notifications dispatcher (`org.freedesktop.Notifications`, `LNX-04`).
#[derive(Debug, Clone)]
pub struct NotificationCenter {
    config: Arc<Mutex<AppConfig>>,
    recent: Arc<Mutex<HashMap<String, Instant>>>,
    cooldown: Duration,
}

impl NotificationCenter {
    /// Creates a new notification center bound to live daemon `config`.
    pub fn new(config: Arc<Mutex<AppConfig>>) -> Self {
        Self {
            config,
            recent: Arc::new(Mutex::new(HashMap::new())),
            cooldown: DEFAULT_DEDUP_COOLDOWN,
        }
    }

    /// Sends a desktop notification over `connection` (`org.freedesktop.Notifications::Notify`),
    /// respecting user config toggles, cooldown deduplication, secret redaction, and clean
    /// degradation when no desktop notification daemon is running.
    pub async fn notify_on_connection(
        &self,
        connection: &zbus::Connection,
        event: &DesktopNotificationEvent,
    ) -> NotificationDelivery {
        let (enabled, notify_batch, lang) =
            self.config.lock().map_or((true, false, Language::En), |c| {
                (
                    c.desktop.notifications_enabled,
                    c.desktop.notify_batch_complete,
                    c.language,
                )
            });

        if !enabled {
            return NotificationDelivery::SkippedDisabled;
        }
        if matches!(
            event,
            DesktopNotificationEvent::BatchTransfersCompleted { .. }
        ) && !notify_batch
        {
            return NotificationDelivery::SkippedDisabled;
        }

        let rendered = render_notification(event, lang);
        if self.is_rate_limited(&rendered.dedup_key) {
            return NotificationDelivery::SkippedRateLimited;
        }

        let proxy = match zbus::Proxy::new(
            connection,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
        )
        .await
        {
            Ok(p) => p,
            Err(err) => {
                return NotificationDelivery::Unavailable {
                    reason: err.to_string(),
                };
            }
        };

        let mut hints: HashMap<&str, Variant<'_>> = HashMap::new();
        hints.insert("urgency", Variant::U8(rendered.urgency as u8));
        hints.insert("desktop-entry", Variant::from("org.clonedrive.CloneDrive"));
        let empty_actions: Vec<&str> = Vec::new();

        match proxy
            .call::<_, _, u32>(
                "Notify",
                &(
                    "CloneDrive",
                    0_u32,
                    rendered.icon,
                    rendered.summary.as_str(),
                    rendered.body.as_str(),
                    empty_actions,
                    hints,
                    rendered.timeout_ms,
                ),
            )
            .await
        {
            Ok(id) => {
                self.record_sent(&rendered.dedup_key);
                tracing::debug!(notification_id = id, key = %rendered.dedup_key, "sent desktop notification");
                NotificationDelivery::Sent { id }
            }
            Err(err) => {
                tracing::debug!(error = %err, "desktop notification daemon unavailable");
                NotificationDelivery::Unavailable {
                    reason: err.to_string(),
                }
            }
        }
    }

    /// Convenience helper opening/reusing the user session D-Bus connection.
    pub async fn notify(&self, event: &DesktopNotificationEvent) -> NotificationDelivery {
        match zbus::Connection::session().await {
            Ok(conn) => self.notify_on_connection(&conn, event).await,
            Err(err) => NotificationDelivery::Unavailable {
                reason: err.to_string(),
            },
        }
    }

    fn is_rate_limited(&self, key: &str) -> bool {
        self.recent
            .lock()
            .ok()
            .and_then(|m| m.get(key).copied())
            .is_some_and(|ts| ts.elapsed() < self.cooldown)
    }

    fn record_sent(&self, key: &str) {
        if let Ok(mut map) = self.recent.lock() {
            map.insert(key.to_owned(), Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_redact_any_accidental_secret_patterns_and_localize() {
        let ev = DesktopNotificationEvent::ConflictDetected {
            account_email: "alice@example.com".to_owned(),
            rel_path: "ya29.secret_token_leak_attempt.txt".to_owned(),
            conflict_count: 2,
        };
        let en = render_notification(&ev, Language::En);
        assert!(en.summary.contains("conflict"));
        assert!(!en.body.contains("ya29.secret_token_leak_attempt"));
        assert!(en.body.contains("[REDACTED]"));

        let pt = render_notification(&ev, Language::PtBr);
        assert!(pt.summary.contains("Conflito"));
        assert!(!pt.body.contains("ya29.secret_token_leak_attempt"));
    }
}
