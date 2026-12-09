use std::collections::{hash_map::Entry, HashMap};
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use russh::client;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::capture::CaptureState;
use crate::db::Db;
use crate::db::PortForward;
use crate::events::{StatusEvent, TunnelStatus};
use crate::router::RouterState;
use crate::settings::{SettingsStore, TerminalMemoryStore};
use crate::ssh::known_hosts::KnownHosts;
use crate::ssh::terminal::Terminals;
use crate::ssh::PendingHostKeyRequests;
use crate::ssh::SshHandler;

/// Live control message for a running tunnel's port forwards, so forwards can be
/// added/removed without tearing down the SSH session (and its SOCKS listener).
pub enum ForwardCommand {
    Add(PortForward, oneshot::Sender<Result<(), String>>),
    Remove(Uuid, oneshot::Sender<Result<(), String>>),
}

pub struct TunnelHandle {
    pub cancel: CancellationToken,
    pub bytes_up: Arc<AtomicU64>,
    pub bytes_down: Arc<AtomicU64>,
    pub forward_tx: mpsc::UnboundedSender<ForwardCommand>,
    /// Populated once the SSH session is actually authenticated, so other tunnels
    /// can jump through this one via a `direct-tcpip` channel on its session.
    pub session: Arc<Mutex<Option<Arc<client::Handle<SshHandler>>>>>,
    /// Becomes `true` once the task has fully wound down (listeners closed),
    /// so a restart can rebind the same ports.
    pub finished: watch::Receiver<bool>,
    /// Which run of this tunnel the handle belongs to. A task that ends after
    /// it was replaced (a restart) must not remove its successor's handle.
    pub generation: u64,
}

pub struct AppState {
    pub db: Db,
    pub known_hosts: Arc<KnownHosts>,
    pub pending_host_key: PendingHostKeyRequests,
    pub settings: SettingsStore,
    pub terminal_memory: TerminalMemoryStore,
    pub router: RouterState,
    pub capture: CaptureState,
    pub terminals: Terminals,
    pub vpns: crate::vpn::VpnState,
    /// `app_data_dir/plugins`: installed VPN plugins.
    pub plugins_dir: PathBuf,
    pub plugin_book: crate::vpn::plugins::PluginBookStore,
    running: Mutex<HashMap<Uuid, TunnelHandle>>,
    /// Last status emitted per tunnel. The status events are fire-and-forget, so
    /// a webview that reloads (or a tray menu rebuilt mid-reconnect) would
    /// otherwise have no way to learn where things actually stand.
    statuses: Mutex<HashMap<Uuid, StatusEvent>>,
}

impl AppState {
    pub fn new(data_dir: &PathBuf, db: Db) -> Self {
        Self {
            db,
            known_hosts: Arc::new(KnownHosts::load(data_dir.join("known_hosts.json"))),
            pending_host_key: PendingHostKeyRequests::default(),
            settings: SettingsStore::load(data_dir.join("settings.json")),
            terminal_memory: TerminalMemoryStore::load(data_dir.join("terminal_memory.json")),
            router: RouterState::new(data_dir),
            capture: CaptureState::new(data_dir),
            terminals: Terminals::default(),
            vpns: crate::vpn::VpnState::default(),
            plugins_dir: data_dir.join("plugins"),
            plugin_book: crate::vpn::plugins::PluginBookStore::load(data_dir.join("plugins.json")),
            running: Mutex::new(HashMap::new()),
            statuses: Mutex::new(HashMap::new()),
        }
    }

    /// Whether a tunnel task is alive for `id`. Note this is true while a tunnel
    /// is reconnecting — use [`AppState::status`] when the SSH session's actual
    /// health matters, and [`AppState::session_for`] when you need to use it.
    pub fn is_connected(&self, id: Uuid) -> bool {
        self.running.lock().unwrap().contains_key(&id)
    }

    /// Every tunnel with a live supervisor task (connected or reconnecting).
    pub fn running_ids(&self) -> Vec<Uuid> {
        self.running.lock().unwrap().keys().copied().collect()
    }

    pub fn set_status(&self, event: StatusEvent) {
        self.statuses.lock().unwrap().insert(event.tunnel_id, event);
    }

    pub fn status(&self, id: Uuid) -> TunnelStatus {
        self.statuses
            .lock()
            .unwrap()
            .get(&id)
            .map(|e| e.status)
            .unwrap_or(TunnelStatus::Disconnected)
    }

    pub fn statuses(&self) -> Vec<StatusEvent> {
        self.statuses.lock().unwrap().values().cloned().collect()
    }

    pub fn forget_status(&self, id: Uuid) {
        self.statuses.lock().unwrap().remove(&id);
    }

    /// Returns a sender for hot-applying forward changes to an already-running
    /// tunnel's task, or `None` if the tunnel isn't currently connected.
    pub fn forward_sender(&self, id: Uuid) -> Option<mpsc::UnboundedSender<ForwardCommand>> {
        self.running.lock().unwrap().get(&id).map(|h| h.forward_tx.clone())
    }

    /// Returns the live SSH session for a running tunnel, so another tunnel can
    /// jump through it. `None` if the tunnel isn't running or hasn't finished
    /// authenticating yet.
    pub fn session_for(&self, id: Uuid) -> Option<Arc<client::Handle<SshHandler>>> {
        self.running
            .lock()
            .unwrap()
            .get(&id)
            .and_then(|h| h.session.lock().unwrap().clone())
    }

    /// Byte counters of a running tunnel, so router traffic dispatched to it lands
    /// in the same up/down totals its own SOCKS port feeds. `None` if not running.
    pub fn counters_for(&self, id: Uuid) -> Option<(Arc<AtomicU64>, Arc<AtomicU64>)> {
        self.running
            .lock()
            .unwrap()
            .get(&id)
            .map(|h| (h.bytes_up.clone(), h.bytes_down.clone()))
    }

    /// Registers a tunnel handle if no run is already registered for `id`.
    /// The caller may spawn the supervisor only when this returns `true`.
    pub fn start(&self, id: Uuid, handle: TunnelHandle) -> bool {
        let mut running = self.running.lock().unwrap();
        match running.entry(id) {
            Entry::Vacant(entry) => {
                entry.insert(handle);
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    /// Requests the tunnel's task to stop by cancelling its token.
    pub fn stop(&self, id: Uuid) {
        if let Some(handle) = self.running.lock().unwrap().remove(&id) {
            handle.cancel.cancel();
        }
    }

    /// Stops the tunnel and waits (up to a few seconds) for its task to end,
    /// so its local ports are free again. For restarting with new settings.
    pub async fn stop_and_wait(&self, id: Uuid) {
        let handle = self.running.lock().unwrap().remove(&id);
        if let Some(handle) = handle {
            handle.cancel.cancel();
            let mut finished = handle.finished;
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                finished.wait_for(|done| *done),
            )
            .await;
        }
    }

    /// Called by the tunnel task itself once it has fully wound down. Only
    /// removes the handle of that same run.
    pub fn clear(&self, id: Uuid, generation: u64) {
        let mut running = self.running.lock().unwrap();
        if running.get(&id).is_some_and(|handle| handle.generation == generation) {
            running.remove(&id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn handle(generation: u64) -> TunnelHandle {
        TunnelHandle {
            cancel: CancellationToken::new(),
            bytes_up: Arc::new(AtomicU64::new(0)),
            bytes_down: Arc::new(AtomicU64::new(0)),
            forward_tx: mpsc::unbounded_channel().0,
            session: Arc::new(Mutex::new(None)),
            finished: watch::channel(false).1,
            generation,
        }
    }

    #[test]
    fn start_preserves_registered_handle_until_stopped() {
        let id = Uuid::new_v4();
        let data_dir = std::env::temp_dir().join(id.to_string());
        let db = Db::open(std::path::Path::new(":memory:")).unwrap();
        let state = AppState::new(&data_dir, db);
        let first = handle(1);
        let cancel = first.cancel.clone();

        assert!(state.start(id, first));
        assert!(!state.start(id, handle(2)));
        state.stop(id);
        assert!(cancel.is_cancelled());

        assert!(state.start(id, handle(3)));
        state.clear(id, 1);
        assert!(state.is_connected(id));
        state.clear(id, 3);
        assert!(!state.is_connected(id));
    }
}
