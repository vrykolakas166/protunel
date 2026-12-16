use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use russh::client;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::db::PortForward;
use crate::ssh::handler::SshHandler;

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
