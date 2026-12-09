//! VPN connections run by sidecar plugins (`docs/vpn-plugins.md`).
//!
//! Each running VPN is one supervisor task (`session.rs`) owning one plugin
//! process and one userspace network stack. The router dials through that
//! stack for rules with the `vpn` action; nothing touches the OS routing
//! table and no tun device exists.

pub mod plugins;
mod process;
mod session;

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protunel_netstack::NetStack;
use tauri::{AppHandle, Emitter};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::events::{TunnelStatus, VpnStatusEvent, VPN_STATUS_EVENT};

pub use session::spawn_supervisor;

/// How long a routed connection waits for an on-demand VPN to come up.
pub const ON_DEMAND_CONNECT_TIMEOUT: Duration = Duration::from_secs(45);

/// One running VPN supervisor.
struct VpnHandle {
    cancel: CancellationToken,
    /// The network stack while connected; `None` while (re)connecting.
    stack: watch::Receiver<Option<NetStack>>,
    generation: u64,
}

/// Bytes moved through a VPN by the router, for the list's traffic figures.
#[derive(Default)]
pub struct VpnCounters {
    pub up: Arc<AtomicU64>,
    pub down: Arc<AtomicU64>,
}

#[derive(Default)]
pub struct VpnState {
    running: Mutex<HashMap<Uuid, VpnHandle>>,
    statuses: Mutex<HashMap<Uuid, VpnStatusEvent>>,
    counters: Mutex<HashMap<Uuid, Arc<VpnCounters>>>,
    next_generation: Mutex<u64>,
}

impl VpnState {
    pub fn is_running(&self, id: Uuid) -> bool {
        self.running.lock().unwrap().contains_key(&id)
    }

    /// The live stack, if the VPN is connected right now.
    pub fn stack(&self, id: Uuid) -> Option<NetStack> {
        self.running
            .lock()
            .unwrap()
            .get(&id)
            .and_then(|h| h.stack.borrow().clone())
    }

    pub fn counters(&self, id: Uuid) -> Arc<VpnCounters> {
        self.counters.lock().unwrap().entry(id).or_default().clone()
    }

    pub fn statuses(&self) -> Vec<VpnStatusEvent> {
        self.statuses.lock().unwrap().values().cloned().collect()
    }

    /// Registers a supervisor only if none runs for `id`; the caller that gets
    /// `Some` spawns it.
    fn register(&self, id: Uuid, stack: watch::Receiver<Option<NetStack>>) -> Option<(CancellationToken, u64)> {
        let mut running = self.running.lock().unwrap();
        if running.contains_key(&id) {
            return None;
        }
        let generation = {
            let mut next = self.next_generation.lock().unwrap();
            *next += 1;
            *next
        };
        let cancel = CancellationToken::new();
        running.insert(
            id,
            VpnHandle {
                cancel: cancel.clone(),
                stack,
                generation,
            },
        );
        Some((cancel, generation))
    }

    /// Removes the handle only if it still belongs to this run.
    fn clear(&self, id: Uuid, generation: u64) {
        let mut running = self.running.lock().unwrap();
        if running.get(&id).is_some_and(|h| h.generation == generation) {
            running.remove(&id);
        }
    }

    /// Asks the supervisor to stop; it sends `stop` and reaps the plugin.
    pub fn stop(&self, id: Uuid) {
        if let Some(handle) = self.running.lock().unwrap().get(&id) {
            handle.cancel.cancel();
        }
    }

    pub fn stop_all(&self) {
        for handle in self.running.lock().unwrap().values() {
            handle.cancel.cancel();
        }
    }

    pub fn forget(&self, id: Uuid) {
        self.statuses.lock().unwrap().remove(&id);
        self.counters.lock().unwrap().remove(&id);
    }

    fn running_stack_rx(&self, id: Uuid) -> Option<watch::Receiver<Option<NetStack>>> {
        self.running.lock().unwrap().get(&id).map(|h| h.stack.clone())
    }
}

pub(crate) fn emit_status(
    app: &AppHandle,
    vpns: &VpnState,
    id: Uuid,
    status: TunnelStatus,
    message: Option<String>,
    addresses: Vec<String>,
) {
    let event = VpnStatusEvent {
        vpn_id: id,
        status,
        message,
        addresses,
    };
    vpns.statuses.lock().unwrap().insert(id, event.clone());
    let _ = app.emit(VPN_STATUS_EVENT, event);
}

/// Starts the VPN if it is not running. Returns at once.
pub fn connect(app: &AppHandle, vpns: &VpnState, id: Uuid) {
    let (tx, rx) = watch::channel(None);
    if let Some((cancel, generation)) = vpns.register(id, rx) {
        spawn_supervisor(app.clone(), id, cancel, generation, tx);
    }
}

/// Starts the VPN if needed and waits until its stack is up.
pub async fn ensure_stack(app: &AppHandle, vpns: &VpnState, id: Uuid) -> Result<NetStack, String> {
    if let Some(stack) = vpns.stack(id) {
        return Ok(stack);
    }
    connect(app, vpns, id);
    let mut rx = vpns
        .running_stack_rx(id)
        .ok_or_else(|| "the VPN stopped before it connected".to_string())?;
    let wait = async {
        loop {
            if let Some(stack) = rx.borrow_and_update().clone() {
                return Ok(stack);
            }
            if rx.changed().await.is_err() {
                return Err(vpns
                    .statuses
                    .lock()
                    .unwrap()
                    .get(&id)
                    .and_then(|s| s.message.clone())
                    .unwrap_or_else(|| "the VPN stopped before it connected".to_string()));
            }
        }
    };
    tokio::time::timeout(ON_DEMAND_CONNECT_TIMEOUT, wait)
        .await
        .map_err(|_| "the VPN did not connect in time".to_string())?
}
