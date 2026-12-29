//! VPN connections run by sidecar plugins (`docs/vpn-plugins.md`).
//!
//! Each running VPN is one supervisor task (`session.rs`) owning one plugin
//! process and one userspace network stack. The router dials through that
//! stack for rules with the `vpn` action; nothing touches the OS routing
//! table and no tun device exists.

mod dns;
pub mod plugins;
pub(crate) mod process;
mod session;

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protunel_plugin::PromptField;
use serde::Serialize;
use tokio::sync::oneshot;

use protunel_netstack::NetStack;
use tauri::{AppHandle, Emitter, Manager};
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

/// Name servers and search domains a connected VPN reported.
#[derive(Clone, Default)]
struct NetInfo {
    servers: Vec<IpAddr>,
}

/// A plugin's question waiting for the person (`prompt`).
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VpnPrompt {
    pub vpn_id: Uuid,
    pub vpn_name: String,
    pub prompt_id: String,
    pub message: Option<String>,
    pub fields: Vec<PromptField>,
    /// It asks again for a password it was given: the server refused that one.
    pub refused: bool,
}

/// The person's reply: the values, or `None` for cancel.
pub(crate) type PromptReply = Option<BTreeMap<String, String>>;

struct PendingPrompt {
    prompt: VpnPrompt,
    reply: oneshot::Sender<PromptReply>,
}

#[derive(Default)]
pub struct VpnState {
    running: Mutex<HashMap<Uuid, VpnHandle>>,
    net: Mutex<HashMap<Uuid, NetInfo>>,
    prompts: Mutex<HashMap<Uuid, PendingPrompt>>,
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

    /// Wait until supervisor cleanup removes its handle before reconnecting.
    pub async fn stop_and_wait(&self, id: Uuid) -> Result<(), String> {
        self.stop(id);
        tokio::time::timeout(Duration::from_secs(5), async {
            while self.is_running(id) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .map_err(|_| format!("timed out stopping VPN {id}"))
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

    pub fn forget_status(&self, id: Uuid) {
        self.statuses.lock().unwrap().remove(&id);
    }

    fn set_net(&self, id: Uuid, servers: Vec<IpAddr>) {
        self.net.lock().unwrap().insert(id, NetInfo { servers });
    }

    fn clear_net(&self, id: Uuid) {
        self.net.lock().unwrap().remove(&id);
    }

    pub fn prompts(&self) -> Vec<VpnPrompt> {
        self.prompts.lock().unwrap().values().map(|p| p.prompt.clone()).collect()
    }

    fn add_prompt(&self, prompt: VpnPrompt) -> oneshot::Receiver<PromptReply> {
        let (tx, rx) = oneshot::channel();
        self.prompts.lock().unwrap().insert(prompt.vpn_id, PendingPrompt { prompt, reply: tx });
        rx
    }

    fn drop_prompt(&self, id: Uuid) {
        self.prompts.lock().unwrap().remove(&id);
    }

    /// Delivers the person's reply to the prompt `prompt_id` of VPN `id`.
    pub fn answer(&self, id: Uuid, prompt_id: &str, reply: PromptReply) -> Result<(), String> {
        let mut prompts = self.prompts.lock().unwrap();
        match prompts.get(&id) {
            Some(p) if p.prompt.prompt_id == prompt_id => {}
            _ => return Err("this question is no longer open".into()),
        }
        let pending = prompts.remove(&id).expect("checked above");
        let _ = pending.reply.send(reply);
        Ok(())
    }

    /// Resolve a VPN-bound name only through that VPN's configured or pushed DNS.
    pub async fn resolve_via(&self, db: &crate::db::Db, id: Uuid, host: &str) -> Option<IpAddr> {
        let stack = self.stack(id)?;
        let pushed = self.net.lock().unwrap().get(&id)?.servers.clone();
        let vpn = db.get_vpn(id).ok()??;
        let servers = dns_servers_for_vpn(&vpn.dns_servers, &pushed);
        if servers.is_empty() { return None; }
        dns::resolve(&stack, &servers, host.trim_end_matches('.')).await
    }

    fn running_stack_rx(&self, id: Uuid) -> Option<watch::Receiver<Option<NetStack>>> {
        self.running.lock().unwrap().get(&id).map(|h| h.stack.clone())
    }
}

fn dns_servers_for_vpn(configured: &[String], pushed: &[IpAddr]) -> Vec<IpAddr> {
    if configured.is_empty() { pushed.to_vec() }
    else { configured.iter().filter_map(|s| s.trim().parse().ok()).collect() }
}

pub(crate) fn emit_status(
    app: &AppHandle,
    vpns: &VpnState,
    id: Uuid,
    status: TunnelStatus,
    message: Option<String>,
    addresses: Vec<String>,
) {
    emit_status_error(app, vpns, id, status, message, addresses, None);
}

pub(crate) fn emit_status_error(
    app: &AppHandle, vpns: &VpnState, id: Uuid, status: TunnelStatus,
    message: Option<String>, addresses: Vec<String>, error: Option<&protunel_plugin::StateError>,
) {
    log::info!(
        "vpn {id}: {status:?} {} {}",
        message.as_deref().unwrap_or(""),
        addresses.join(",")
    );
    let event = VpnStatusEvent {
        vpn_id: id,
        status,
        message,
        addresses,
        error_code: error.map(|e| e.code.clone()),
        server_identity: error.and_then(|e| e.server_identity.clone()),
    };
    vpns.statuses.lock().unwrap().insert(id, event.clone());
    let _ = app.emit(VPN_STATUS_EVENT, event);
    crate::tray::rebuild_menu(app);
}

/// Starts the VPN if it is not running. Returns at once.
pub fn connect(app: &AppHandle, vpns: &VpnState, id: Uuid) {
    if crate::access::is_simple(app)
        && !app.state::<crate::AppState>().db.get_vpn(id).ok().flatten().is_some_and(|v| v.manual_on)
    {
        return;
    }
    let (tx, rx) = watch::channel(None);
    if let Some((cancel, generation)) = vpns.register(id, rx) {
        spawn_supervisor(app.clone(), id, cancel, generation, tx);
    }
}

/// Starts the VPN if needed and waits until its stack is up.
/// The ready VPN whose own network (as of its last connect) holds `ip`.
pub fn own_network_vpn(db: &crate::db::Db, ip: IpAddr) -> Option<Uuid> {
    db.list_vpns().ok()?.into_iter().filter(|v| v.ready).find_map(|v| {
        v.networks
            .iter()
            .filter_map(|n| n.parse::<ipnet::IpNet>().ok())
            .any(|n| n.contains(&ip))
            .then_some(v.id)
    })
}

/// The networks behind a VPN's assigned addresses ("10.20.1.14/24" gives
/// "10.20.1.0/24"). Host routes (/32) say nothing about a network.
pub(crate) fn networks_of(addresses: &[String]) -> Vec<String> {
    let mut out: Vec<String> = addresses
        .iter()
        .filter_map(|a| a.parse::<ipnet::IpNet>().ok())
        .filter(|n| n.prefix_len() < n.max_prefix_len())
        .map(|n| n.trunc().to_string())
        .collect();
    out.dedup();
    out
}

/// The VPN a router rule sends `host:port` to, if any. SSH tunnels use it
/// too, so a server on a VPN-only network is reached through that VPN
/// whether or not the router is running. Only `vpn` rules count: the
/// router's other actions are about browser traffic.
pub async fn vpn_for(app: &AppHandle, host: &str, port: u16) -> Option<Uuid> {
    let state = app.state::<crate::AppState>();
    let target = crate::router::rules::Target::from_host(host, port);
    let outcome = state.router.evaluate(&target, &state.vpns, &state.db).await;
    match outcome.action {
        crate::router::rules::RuleAction::Vpn => outcome.target_vpn_id,
        _ => None,
    }
}

/// Opens a TCP connection to `host:port` through VPN `id`, bringing it up
/// first. A name is looked up only by this VPN's name servers.
pub async fn dial(
    app: &AppHandle,
    id: Uuid,
    host: &str,
    port: u16,
) -> Result<protunel_netstack::TcpStream, String> {
    let state = app.state::<crate::AppState>();
    let stack = ensure_stack(app, &state.vpns, id).await?;
    let ip = match crate::router::rules::Target::from_host(host, port) {
        crate::router::rules::Target::Ip(ip, _) => ip,
        crate::router::rules::Target::Domain(_, _) => require_vpn_ip(
            host,
            &state.db.get_vpn(id).ok().flatten().map(|v| v.name).unwrap_or_else(|| id.to_string()),
            state.vpns.resolve_via(&state.db, id, host).await,
        )?,
    };
    stack
        .connect_tcp(std::net::SocketAddr::new(ip, port), protunel_netstack::TcpOptions::default())
        .await
        .map_err(|e| format!("cannot reach {host}:{port} through the VPN: {e}"))
}

fn require_vpn_ip(host: &str, vpn_name: &str, answer: Option<IpAddr>) -> Result<IpAddr, String> {
    answer.ok_or_else(|| format!("cannot resolve {host} through VPN {vpn_name}"))
}

/// Why this VPN waits for the person: it ended with an error that trying again would
/// not mend, such as a refused password.
fn waits_for_person(vpns: &VpnState, id: Uuid) -> Option<String> {
    if vpns.is_running(id) {
        return None;
    }
    let statuses = vpns.statuses.lock().unwrap();
    let last = statuses.get(&id).filter(|s| s.status == TunnelStatus::Error)?;
    Some(last.message.clone().unwrap_or_else(|| "unknown error".into()))
}

/// The person changed what the error was about, or turned the VPN off: the next
/// connection that needs it may try again.
pub fn clear_error(app: &AppHandle, vpns: &VpnState, id: Uuid) {
    if waits_for_person(vpns, id).is_some() {
        emit_status(app, vpns, id, TunnelStatus::Disconnected, None, Vec::new());
    }
}

/// Also read by `classifyError` (`simpleMode.ts`): not the tunnel's own sign-in.
fn stopped(why: &str) -> String {
    format!("the VPN stopped: {why}")
}

/// The VPN's stack, for a program or an SSH tunnel that needs it; brings the VPN up if
/// it is down. Not one that waits for the person: programs and tunnels keep asking, and
/// a sign-in for each of them could lock the account.
pub async fn ensure_stack(app: &AppHandle, vpns: &VpnState, id: Uuid) -> Result<NetStack, String> {
    if crate::access::is_simple(app)
        && !app.state::<crate::AppState>().db.get_vpn(id).map_err(|e| e.to_string())?
            .is_some_and(|v| v.manual_on)
    {
        return Err("turn this VPN on in Simple mode first".into());
    }
    if let Some(stack) = vpns.stack(id) {
        return Ok(stack);
    }
    if let Some(why) = waits_for_person(vpns, id) {
        return Err(stopped(&why));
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
                    .map_or_else(|| "the VPN stopped before it connected".to_string(), |why| stopped(&why)));
            }
        }
    };
    tokio::time::timeout(ON_DEMAND_CONNECT_TIMEOUT, wait)
        .await
        .map_err(|_| "the VPN did not connect in time".to_string())?
}

#[cfg(test)]
mod tests {
    #[test]
    fn vpn_dns_failure_is_explicit() {
        assert_eq!(super::require_vpn_ip("host.example.com", "Work", None).unwrap_err(),
            "cannot resolve host.example.com through VPN Work");
    }

    #[test]
    fn configured_dns_replaces_pushed_dns_even_if_invalid() {
        let pushed = ["192.0.2.53".parse().unwrap()];
        assert_eq!(super::dns_servers_for_vpn(&[], &pushed), pushed);
        assert_eq!(super::dns_servers_for_vpn(&["10.0.0.53".into()], &pushed), vec!["10.0.0.53".parse::<std::net::IpAddr>().unwrap()]);
        assert!(super::dns_servers_for_vpn(&["invalid".into()], &pushed).is_empty());
    }
    #[test]
    fn networks_from_addresses() {
        let got = super::networks_of(&["10.20.1.14/24".into(), "10.20.9.1/32".into(), "fd00::5/64".into()]);
        assert_eq!(got, vec!["10.20.1.0/24".to_string(), "fd00::/64".to_string()]);
    }
}
