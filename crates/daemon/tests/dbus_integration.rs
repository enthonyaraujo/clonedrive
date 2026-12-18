#![forbid(unsafe_code)]

//! End-to-end session D-Bus integration tests for `clonedrived` and `clonedrive-ipc`.

use clonedrive_core::AppPaths;
use clonedrive_daemon::{DaemonOptions, run_daemon};
use clonedrive_ipc::{IPC_SCHEMA_VERSION, connect_daemon_proxy_at};
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::oneshot;

#[tokio::test]
async fn daemon_serves_dbus_signals_and_blocks_duplicate_instance() {
    let temp = TempDir::new().expect("tempdir");
    let root = temp.path();
    let paths = AppPaths::from_roots(
        root.join("config"),
        root.join("state"),
        root.join("cache"),
        root.join("runtime"),
    );

    let bus_name = format!("org.clonedrive.TestDaemon{}", std::process::id());

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let daemon_options = DaemonOptions::with_paths_and_bus(paths.clone(), bus_name.clone());

    let daemon_handle = tokio::spawn(async move {
        run_daemon(daemon_options, async move {
            let _ = shutdown_rx.await;
        })
        .await
    });

    // Wait briefly for the daemon to register on session D-Bus.
    let connection = zbus::Connection::session()
        .await
        .expect("session D-Bus must be available (run under dbus-run-session if headless)");

    let mut proxy = None;
    for _ in 0..40 {
        if let Ok(candidate) = connect_daemon_proxy_at(&connection, &bus_name).await
            && candidate.ping().await.is_ok()
        {
            proxy = Some(candidate);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let proxy = proxy.expect("daemon did not become reachable on session D-Bus in time");

    assert_eq!(proxy.ping().await.expect("ping"), "pong");

    let version = proxy.get_version().await.expect("get_version");
    assert_eq!(version.ipc_schema_version, IPC_SCHEMA_VERSION);
    assert_eq!(version.version, clonedrive_core::VERSION);
    assert_eq!(version.protocol, "session-dbus");

    let status = proxy.get_status().await.expect("get_status");
    assert_eq!(status.state, "active");
    assert!(!status.paused);
    assert_eq!(status.linked_accounts, 0);

    // Pause and resume over D-Bus.
    assert!(proxy.set_paused(true).await.expect("pause"));
    let paused_status = proxy.get_status().await.expect("paused status");
    assert!(paused_status.paused);
    assert_eq!(paused_status.state, "paused");

    assert!(!proxy.set_paused(false).await.expect("resume"));
    assert!(proxy.reload_config().await.expect("reload_config"));

    // Attempting to launch a second daemon with the same runtime directory must fail cleanly.
    let duplicate_options =
        DaemonOptions::with_paths_and_bus(paths.clone(), format!("{bus_name}Dup"));
    let duplicate_result = run_daemon(duplicate_options, std::future::pending()).await;
    assert!(
        duplicate_result.is_err(),
        "duplicate daemon instance must be rejected by daemon.lock"
    );

    // Trigger graceful shutdown and verify clean exit.
    let _ = shutdown_tx.send(());
    let exit_result = daemon_handle.await.expect("join daemon task");
    assert!(
        exit_result.is_ok(),
        "daemon must shut down cleanly: {exit_result:?}"
    );
}
