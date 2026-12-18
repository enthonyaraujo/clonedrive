use crate::orchestrator::MultiAccountOrchestrator;
use clonedrive_core::AppConfig;
use ksni::TrayMethods;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

/// Well-known `StatusNotifierWatcher` D-Bus bus names checked before spawning SNI tray (`LNX-05`).
const KDE_SNI_WATCHER: &str = "org.kde.StatusNotifierWatcher";
const FREEDESKTOP_SNI_WATCHER: &str = "org.freedesktop.StatusNotifierWatcher";

/// Result of attempting to initialize the optional `StatusNotifierItem` (`ksni`) tray (`LNX-05`, `T8.2`).
#[derive(Debug)]
pub enum TrayStartOutcome {
    /// A `StatusNotifierWatcher` is active on session D-Bus and the `ksni` tray was spawned.
    Active(TrayHandle),
    /// Disabled by user preference (`config.desktop.tray_enabled == false`).
    Disabled,
    /// Clean degradation: no `StatusNotifierWatcher` found (e.g., vanilla GNOME without
    /// `AppIndicator`). GUI `.desktop` launcher and notifications remain 100% functional.
    DegradedNoWatcher,
    /// Clean degradation when session D-Bus or SNI registration returned a non-fatal error.
    DegradedUnavailable { reason: String },
}

/// Handle to a running `ksni` `StatusNotifierItem` tray; shutting it down cleanly unregisters D-Bus.
pub struct TrayHandle {
    handle: ksni::Handle<CloneDriveTray>,
}

impl std::fmt::Debug for TrayHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrayHandle").finish_non_exhaustive()
    }
}

impl TrayHandle {
    /// Refreshes the tray menu & account status snapshot reactively after daemon state changes.
    pub async fn refresh(&self, accounts: Vec<(String, String)>, paused: bool) {
        let _ = self
            .handle
            .update(move |tray| {
                tray.accounts = accounts;
                tray.paused = paused;
            })
            .await;
    }

    /// Cleanly shuts down the SNI D-Bus service.
    pub async fn shutdown(self) {
        self.handle.shutdown().await;
    }
}

/// Checks whether a `StatusNotifierWatcher` (KDE Plasma, Waybar, or GNOME `AppIndicator`) owns a
/// watcher bus name on `connection`.
pub async fn has_status_notifier_watcher(connection: &zbus::Connection) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(connection).await else {
        return false;
    };
    for bus_name in [KDE_SNI_WATCHER, FREEDESKTOP_SNI_WATCHER] {
        if let Ok(name) = zbus::names::BusName::try_from(bus_name)
            && dbus.name_has_owner(name).await.unwrap_or(false)
        {
            return true;
        }
    }
    false
}

/// Conditionally starts the optional `ksni` `StatusNotifierItem` tray (`LNX-05`, `T8.2`).
///
/// Guarantees:
/// - Degrades completely cleanly on vanilla GNOME (zero errors, zero polling loops).
/// - Never acts as the sole path to open the GUI or inspect critical alerts.
pub async fn start_optional_tray(
    connection: &zbus::Connection,
    config: &Arc<Mutex<AppConfig>>,
    orchestrator: &Arc<MultiAccountOrchestrator>,
    paused_flag: Arc<AtomicBool>,
    mount_root: PathBuf,
    quit_notify: Arc<Notify>,
) -> TrayStartOutcome {
    let enabled = config.lock().map_or(true, |c| c.desktop.tray_enabled);
    if !enabled {
        tracing::debug!("optional SNI tray disabled in config.toml");
        return TrayStartOutcome::Disabled;
    }

    if !has_status_notifier_watcher(connection).await {
        tracing::info!(
            "no StatusNotifierWatcher detected (e.g. vanilla GNOME); degrading SNI tray cleanly — GUI launcher and desktop notifications remain active"
        );
        return TrayStartOutcome::DegradedNoWatcher;
    }

    let accounts = collect_account_labels(orchestrator).await;
    let paused = paused_flag.load(Ordering::Relaxed);
    let tray = CloneDriveTray {
        accounts,
        paused,
        paused_flag,
        mount_root,
        quit_notify,
    };

    match tray.spawn().await {
        Ok(handle) => {
            tracing::info!("registered optional CloneDrive StatusNotifierItem tray via ksni");
            TrayStartOutcome::Active(TrayHandle { handle })
        }
        Err(err) => {
            tracing::warn!(
                error = %err,
                "failed to register optional SNI tray; continuing cleanly without tray"
            );
            TrayStartOutcome::DegradedUnavailable {
                reason: err.to_string(),
            }
        }
    }
}

async fn collect_account_labels(orchestrator: &MultiAccountOrchestrator) -> Vec<(String, String)> {
    let summaries = orchestrator.list_accounts().await.unwrap_or_default();
    summaries
        .into_iter()
        .map(|a| (a.email, a.auth_state))
        .collect()
}

struct CloneDriveTray {
    accounts: Vec<(String, String)>,
    paused: bool,
    paused_flag: Arc<AtomicBool>,
    mount_root: PathBuf,
    quit_notify: Arc<Notify>,
}

impl ksni::Tray for CloneDriveTray {
    fn id(&self) -> String {
        "org.clonedrive.CloneDrive".to_owned()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::ApplicationStatus
    }

    fn icon_name(&self) -> String {
        "clonedrive".to_owned()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![build_clonedrive_tray_icon_16()]
    }

    fn title(&self) -> String {
        if self.paused {
            "CloneDrive (Paused)".to_owned()
        } else {
            "CloneDrive".to_owned()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        launch_clonedrive_gui();
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{CheckmarkItem, StandardItem};

        let mut items: Vec<ksni::MenuItem<Self>> = vec![
            StandardItem {
                label: "Open CloneDrive".to_owned(),
                icon_name: "clonedrive".to_owned(),
                activate: Box::new(|_| launch_clonedrive_gui()),
                ..Default::default()
            }
            .into(),
            ksni::MenuItem::Separator,
        ];

        if self.accounts.is_empty() {
            items.push(
                StandardItem {
                    label: "No accounts linked".to_owned(),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        } else {
            for (email, state) in &self.accounts {
                items.push(
                    StandardItem {
                        label: format!("{email} ({state})"),
                        enabled: false,
                        ..Default::default()
                    }
                    .into(),
                );
            }
        }

        let mount_root = self.mount_root.clone();
        items.push(ksni::MenuItem::Separator);
        items.push(
            CheckmarkItem {
                label: "Pause Sync & Transfers".to_owned(),
                checked: self.paused,
                activate: Box::new(|this: &mut Self| {
                    let next = !this.paused;
                    this.paused = next;
                    this.paused_flag.store(next, Ordering::SeqCst);
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(
            StandardItem {
                label: "Open Google Drive Folder".to_owned(),
                icon_name: "folder".to_owned(),
                activate: Box::new(move |_| {
                    if mount_root.exists() {
                        let _ = open::that_detached(&mount_root);
                    }
                }),
                ..Default::default()
            }
            .into(),
        );
        items.push(ksni::MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Quit CloneDrive Daemon".to_owned(),
                icon_name: "application-exit".to_owned(),
                activate: Box::new(|this: &mut Self| {
                    this.quit_notify.notify_waiters();
                }),
                ..Default::default()
            }
            .into(),
        );

        items
    }
}

fn launch_clonedrive_gui() {
    let _ = Command::new("clonedrive-gui").spawn();
}

/// Minimal original 16x16 ARGB32 geometric badge fallback icon so SNI renders crisply even before
/// `clonedrive.svg` is installed into `/usr/share/icons/hicolor`.
fn build_clonedrive_tray_icon_16() -> ksni::Icon {
    const SIZE: i32 = 16;
    let mut data = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let border = x == 1 || x == 14 || y == 1 || y == 14;
            let inner = (2..=13).contains(&x) && (2..=13).contains(&y);
            let stripe = inner && ((x + y) == 15 || (x + y) == 16);
            let (a, r, g, b) = if stripe {
                (0xFF, 0xFF, 0xFF, 0xFF)
            } else if inner || border {
                (0xFF, 0x25, 0x63, 0xEB)
            } else {
                (0x00, 0x00, 0x00, 0x00)
            };
            data.extend_from_slice(&[a, r, g, b]);
        }
    }
    ksni::Icon {
        width: SIZE,
        height: SIZE,
        data,
    }
}
