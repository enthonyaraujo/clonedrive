use futures_core::Stream;
use std::pin::Pin;
use std::task::Context as TaskContext;
use tokio::sync::watch;

/// Coarse network connectivity state observed via Linux `org.freedesktop.NetworkManager` (`XFER-09`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkState {
    Online,
    Offline,
}

impl NetworkState {
    /// Maps a `NetworkManager` `NMState` enum value to [`NetworkState`].
    ///
    /// Per `NetworkManager` D-Bus specification:
    /// - `70`: `NM_STATE_CONNECTED_GLOBAL` -> Online
    /// - `60`: `NM_STATE_CONNECTED_SITE` -> Online (local/VPN route may reach API)
    /// - `<= 50` (`UNKNOWN=0`, `ASLEEP=10`, `DISCONNECTED=20`, `DISCONNECTING=30`, `CONNECTING=40`,
    ///   `CONNECTED_LOCAL=50`): Offline
    pub const fn from_nm_state(nm_state: u32) -> Self {
        if nm_state >= 60 {
            Self::Online
        } else {
            Self::Offline
        }
    }
}

/// Reactive Linux `NetworkManager` connectivity monitor (`XFER-09`, `TS-06`).
#[derive(Debug, Clone)]
pub struct NetworkMonitor {
    rx: watch::Receiver<NetworkState>,
}

/// Manual controller for deterministic offline/online transition tests (`TS-06`).
#[derive(Debug)]
pub struct ManualNetworkController {
    tx: watch::Sender<NetworkState>,
}

impl ManualNetworkController {
    /// Transitions the monitored network state and wakes all waiting transfer workers.
    pub fn set_state(&self, state: NetworkState) {
        let _ = self.tx.send(state);
    }
}

impl NetworkMonitor {
    /// Creates a deterministic test monitor paired with a [`ManualNetworkController`].
    pub fn manual(initial: NetworkState) -> (Self, ManualNetworkController) {
        let (tx, rx) = watch::channel(initial);
        (Self { rx }, ManualNetworkController { tx })
    }

    /// Spawns a lightweight background watcher subscribed to system D-Bus
    /// `org.freedesktop.NetworkManager` (`State` property + `StateChanged` signal).
    ///
    /// Gracefully defaults to [`NetworkState::Online`] if `NetworkManager` or the system D-Bus is
    /// unavailable (for example inside minimal containers or non-NM setups).
    pub fn spawn_network_manager() -> Self {
        let (tx, rx) = watch::channel(NetworkState::Online);
        tokio::spawn(async move {
            let Ok(conn) = zbus::Connection::system().await else {
                tracing::debug!("system D-Bus unavailable; NetworkMonitor assuming Online");
                return;
            };
            let Ok(proxy) = zbus::Proxy::new(
                &conn,
                "org.freedesktop.NetworkManager",
                "/org/freedesktop/NetworkManager",
                "org.freedesktop.NetworkManager",
            )
            .await
            else {
                return;
            };

            if let Ok(nm_state) = proxy.get_property::<u32>("State").await {
                let mapped = NetworkState::from_nm_state(nm_state);
                let _ = tx.send(mapped);
                tracing::debug!(
                    nm_state,
                    ?mapped,
                    "initial NetworkManager connectivity state"
                );
            }

            if let Ok(mut stream) = proxy.receive_signal("StateChanged").await {
                while let Some(msg) = next_signal(&mut stream).await {
                    if let Ok(nm_state) = msg.body().deserialize::<u32>() {
                        let mapped = NetworkState::from_nm_state(nm_state);
                        tracing::info!(nm_state, ?mapped, "NetworkManager state changed");
                        if tx.send(mapped).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Self { rx }
    }

    /// Returns the current network connectivity state without blocking.
    pub fn current_state(&self) -> NetworkState {
        *self.rx.borrow()
    }

    /// Returns `true` when currently online.
    pub fn is_online(&self) -> bool {
        self.current_state() == NetworkState::Online
    }

    /// Subscribes to network state changes.
    pub fn subscribe(&self) -> watch::Receiver<NetworkState> {
        self.rx.clone()
    }
}

async fn next_signal(stream: &mut zbus::proxy::SignalStream<'_>) -> Option<zbus::Message> {
    std::future::poll_fn(|cx: &mut TaskContext<'_>| Pin::new(&mut *stream).poll_next(cx)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_network_manager_states_accurately() {
        assert_eq!(NetworkState::from_nm_state(70), NetworkState::Online);
        assert_eq!(NetworkState::from_nm_state(60), NetworkState::Online);
        assert_eq!(NetworkState::from_nm_state(50), NetworkState::Offline);
        assert_eq!(NetworkState::from_nm_state(20), NetworkState::Offline);
        assert_eq!(NetworkState::from_nm_state(10), NetworkState::Offline);
    }
}
