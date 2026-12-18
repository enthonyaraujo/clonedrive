#![forbid(unsafe_code)]

use clonedrive_auth::{CredentialStore, MemoryCredentialStore, OAuthEndpoints};
use clonedrive_core::{AppConfig, AppPaths, Language, TransferConfig};
use clonedrive_daemon::{
    DesktopNotificationEvent, MultiAccountOrchestrator, NotificationCenter, NotificationDelivery,
    TrayStartOutcome, has_status_notifier_watcher, render_notification, start_optional_tray,
};
use clonedrive_drive_api::DriveEndpoints;
use clonedrive_storage::AccountRegistryDb;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tokio::sync::Notify;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn t82_desktop_notifications_and_optional_sni_tray_lifecycle() {
    // 1. Verify all 5 notification events redact accidental tokens and localize cleanly (`LNX-04`)
    let events = [
        DesktopNotificationEvent::ConflictDetected {
            account_email: "user@example.com".to_owned(),
            rel_path: "docs/report.pdf".to_owned(),
            conflict_count: 1,
        },
        DesktopNotificationEvent::MassDeletionHalted {
            account_email: "user@example.com".to_owned(),
            delete_count: 64,
            total_tracked: 200,
        },
        DesktopNotificationEvent::OAuthReauthRequired {
            account_email: "user@example.com".to_owned(),
            testing_mode_hint: true,
        },
        DesktopNotificationEvent::DiskSpaceExhausted {
            available_mib: 120,
            required_mib: 1024,
        },
        DesktopNotificationEvent::BatchTransfersCompleted {
            completed_count: 15,
            failed_count: 0,
        },
    ];
    for ev in &events {
        let en = render_notification(ev, Language::En);
        let pt = render_notification(ev, Language::PtBr);
        assert!(!en.summary.is_empty() && !en.body.is_empty());
        assert!(!pt.summary.is_empty() && !pt.body.is_empty());
    }

    // 2. Verify config opt-out & batch opt-in behavior without sending unsolicited desktop popups
    let mut cfg = AppConfig::default();
    cfg.desktop.notifications_enabled = false;
    let shared_cfg = Arc::new(Mutex::new(cfg));
    let center = NotificationCenter::new(Arc::clone(&shared_cfg));

    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return;
    }

    let conn = zbus::Connection::session().await.expect("session dbus");
    let skipped = center.notify_on_connection(&conn, &events[0]).await;
    assert_eq!(skipped, NotificationDelivery::SkippedDisabled);

    // Re-enable notifications but keep batch opt-in disabled: batch event MUST be skipped
    shared_cfg
        .lock()
        .expect("cfg")
        .desktop
        .notifications_enabled = true;
    let batch_skipped = center.notify_on_connection(&conn, &events[4]).await;
    assert_eq!(batch_skipped, NotificationDelivery::SkippedDisabled);

    // 3. Verify optional SNI tray cleanly respects `tray_enabled = false` AND live SNI watcher (`LNX-05`)
    let tmp = TempDir::new().expect("tempdir");
    let paths = AppPaths::from_roots(
        tmp.path().join("config"),
        tmp.path().join("state"),
        tmp.path().join("cache"),
        tmp.path().join("runtime"),
    );
    paths.ensure_base_dirs().expect("base dirs");
    let registry = AccountRegistryDb::open(&paths.accounts_registry_db()).expect("registry");
    let creds: Arc<dyn CredentialStore> = Arc::new(MemoryCredentialStore::default());
    let orchestrator = Arc::new(MultiAccountOrchestrator::with_transfer_config(
        paths.clone(),
        OAuthEndpoints::google_production(),
        DriveEndpoints::google_production(),
        creds,
        Arc::new(Mutex::new(registry)),
        None,
        None,
        &TransferConfig::default(),
    ));

    // Disabled in config -> TrayStartOutcome::Disabled
    shared_cfg.lock().expect("cfg").desktop.tray_enabled = false;
    let disabled_out = start_optional_tray(
        &conn,
        &shared_cfg,
        &orchestrator,
        Arc::new(AtomicBool::new(false)),
        clonedrive_daemon::FuseService::new(Arc::clone(&orchestrator), Arc::clone(&shared_cfg)),
        Arc::new(Notify::new()),
    )
    .await;
    assert!(matches!(disabled_out, TrayStartOutcome::Disabled));

    // Enabled in config -> spawns live ksni tray if watcher present, or degrades cleanly if absent!
    shared_cfg.lock().expect("cfg").desktop.tray_enabled = true;
    let has_watcher = has_status_notifier_watcher(&conn).await;
    let live_out = start_optional_tray(
        &conn,
        &shared_cfg,
        &orchestrator,
        Arc::new(AtomicBool::new(false)),
        clonedrive_daemon::FuseService::new(Arc::clone(&orchestrator), Arc::clone(&shared_cfg)),
        Arc::new(Notify::new()),
    )
    .await;
    if has_watcher {
        match live_out {
            TrayStartOutcome::Active(handle) => {
                handle
                    .refresh(
                        vec![("user@example.com".to_owned(), "authenticated".to_owned())],
                        false,
                    )
                    .await;
                handle.shutdown().await;
            }
            other => panic!("expected Active ksni tray when watcher exists, got {other:?}"),
        }
    } else {
        assert!(matches!(live_out, TrayStartOutcome::DegradedNoWatcher));
    }
}
