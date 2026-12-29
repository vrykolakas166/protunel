mod dial_locks;
pub mod listener;
pub mod pac;
pub mod rules;
pub mod system_proxy;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::db::Db;
use crate::events::{RouterStatus, RouterStatusEvent, ROUTER_STATUS_EVENT};
use crate::settings::{RouterConfig, RouterStore};
use dial_locks::DialLocks;
use rules::{CompiledRule, MatchOutcome, RuleAction};

/// How many recent routing decisions the panel can show. Bounded because this
/// grows once per proxied connection and a busy browser makes hundreds.
const DECISION_LOG_CAPACITY: usize = 200;

/// One routing decision, kept so the user can answer "why did that request go
/// direct?" without attaching a debugger. This is the main debugging affordance
/// for a rule list that silently does the wrong thing.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingDecision {
    pub at: u64,
    pub host: String,
    pub port: u16,
    /// `None` means no rule matched and the default action applied.
    pub rule_id: Option<Uuid>,
    pub action: RuleAction,
    pub target_tunnel_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_vpn_id: Option<Uuid>,
    /// `"ok"`, or why the connection could not be served.
    pub outcome: String,
}

struct RunningRouter {
    cancel: CancellationToken,
    port: u16,
    /// Set only when the system proxy is being driven via a PAC script.
    pac_url: Option<String>,
    /// Why Windows could not be pointed at the running router.
    proxy_error: Option<String>,
    /// The accept loop, which holds the port until it ends.
    accepting: tokio::task::JoinHandle<()>,
}

pub struct RouterState {
    pub store: RouterStore,
    /// Compiled snapshot of the rule list. Swapped wholesale on every mutation so
    /// the per-connection hot path never recompiles a regex, and never holds a
    /// lock across an await (callers clone the `Arc` out first).
    compiled: RwLock<Arc<Vec<CompiledRule>>>,
    /// Live scope used by every request. Full mode always allows tunnels.
    tunnels_allowed: std::sync::atomic::AtomicBool,
    /// Patterns that failed to compile on the last reload, surfaced in the UI.
    compile_errors: RwLock<Vec<String>>,
    decisions: Mutex<VecDeque<RoutingDecision>>,
    running: Mutex<Option<RunningRouter>>,
    /// Held through a start or a stop, so that two of them never race for the port.
    lifecycle: tokio::sync::Mutex<()>,
    /// Why the last start failed, until the next one.
    start_error: Mutex<Option<String>>,
    dial_locks: DialLocks,
    pub bytes_up: Arc<AtomicU64>,
    pub bytes_down: Arc<AtomicU64>,
    pub active_connections: Arc<AtomicU64>,
}

impl RouterState {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            store: RouterStore::load(data_dir.join("router.json")),
            compiled: RwLock::new(Arc::new(Vec::new())),
            tunnels_allowed: std::sync::atomic::AtomicBool::new(true),
            compile_errors: RwLock::new(Vec::new()),
            decisions: Mutex::new(VecDeque::with_capacity(DECISION_LOG_CAPACITY)),
            running: Mutex::new(None),
            lifecycle: tokio::sync::Mutex::new(()),
            start_error: Mutex::new(None),
            dial_locks: DialLocks::default(),
            bytes_up: Arc::new(AtomicU64::new(0)),
            bytes_down: Arc::new(AtomicU64::new(0)),
            active_connections: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn config(&self) -> RouterConfig {
        self.store.get()
    }

    /// Re-reads the rule list and recompiles it. Rules whose pattern no longer
    /// compiles are dropped from the active set and reported, rather than taking
    /// the whole router down.
    pub fn reload_rules(&self, db: &Db) -> Result<Vec<String>, String> {
        let rules = crate::networks::rules_in_use(db, &self.config()).map_err(|e| e.to_string())?;
        let (compiled, errors) = rules::compile_all(rules);
        *self.compiled.write().unwrap() = Arc::new(compiled);
        *self.compile_errors.write().unwrap() = errors.clone();
        Ok(errors)
    }

    pub fn rules(&self) -> Arc<Vec<CompiledRule>> {
        self.compiled.read().unwrap().clone()
    }

    pub fn set_tunnels_allowed(&self, allowed: bool) {
        self.tunnels_allowed.store(allowed, Ordering::Release);
    }

    pub fn compile_errors(&self) -> Vec<String> {
        self.compile_errors.read().unwrap().clone()
    }

    /// Runs the matcher without opening any connection — backs the panel's
    /// "test a hostname" box.
    /// `vpns`/`db` let an IP rule match a name only a VPN's name servers know.
    pub async fn evaluate(
        &self,
        target: &rules::Target,
        vpns: &crate::vpn::VpnState,
        db: &crate::db::Db,
    ) -> MatchOutcome {
        let config = self.config();
        let rules = self.rules();
        let outcome = rules::match_target(
            &rules,
            target,
            config.default_action,
            config.default_tunnel_id,
            config.resolve_for_ip_rules,
            self.tunnels_allowed.load(Ordering::Acquire),
            |host, id| async move { vpns.resolve_via(db, id, &host).await },
        )
        .await;
        // No rule matched: an address on a VPN's own network (the one its
        // server put it on) can only be reached through that VPN.
        if let (None, rules::Target::Ip(ip, _)) = (outcome.rule_id, target) {
            if let Some(vpn_id) = own_network_override(config.default_action, || crate::vpn::own_network_vpn(db, *ip)) {
                return MatchOutcome {
                    rule_id: None,
                    action: RuleAction::Vpn,
                    target_tunnel_id: None,
                    target_vpn_id: Some(vpn_id),
                };
            }
        }
        outcome
    }

    pub fn record_decision(&self, decision: RoutingDecision) {
        log::debug!(
            "router: {}:{} -> {:?} {}",
            decision.host,
            decision.port,
            decision.action,
            decision.outcome
        );
        let mut log = self.decisions.lock().unwrap();
        if log.len() == DECISION_LOG_CAPACITY {
            log.pop_front();
        }
        log.push_back(decision);
    }

    /// Newest first, which is the order the panel wants.
    pub fn decisions(&self) -> Vec<RoutingDecision> {
        self.decisions.lock().unwrap().iter().rev().cloned().collect()
    }

    pub fn running_port(&self) -> Option<u16> {
        self.running.lock().unwrap().as_ref().map(|r| r.port)
    }

    pub fn start_error(&self) -> Option<String> {
        self.start_error.lock().unwrap().clone()
    }

    pub fn proxy_error(&self) -> Option<String> {
        self.running.lock().unwrap().as_ref().and_then(|r| r.proxy_error.clone())
    }

    pub fn pac_url(&self) -> Option<String> {
        self.running.lock().unwrap().as_ref().and_then(|r| r.pac_url.clone())
    }

    fn take_running(&self) -> Option<RunningRouter> {
        self.running.lock().unwrap().take()
    }

    fn set_running(&self, running: RunningRouter) {
        *self.running.lock().unwrap() = Some(running);
    }
}

fn own_network_override(default_action: RuleAction, find: impl FnOnce() -> Option<Uuid>) -> Option<Uuid> {
    (default_action != RuleAction::Block).then(find).flatten()
}

#[cfg(test)]
mod own_network_tests {
    use super::*;

    #[test]
    fn block_default_wins_over_vpn_own_network() {
        let id = Uuid::new_v4();
        assert_eq!(own_network_override(RuleAction::Block, || Some(id)), None);
        assert_eq!(own_network_override(RuleAction::Direct, || Some(id)), Some(id));
    }
}

pub fn emit_status(app: &AppHandle, status: RouterStatus, port: Option<u16>, message: Option<String>) {
    log::info!("router: {status:?} port={port:?} {}", message.as_deref().unwrap_or(""));
    let _ = app.emit(
        ROUTER_STATUS_EVENT,
        RouterStatusEvent {
            status,
            port,
            message,
        },
    );
    crate::tun::refresh(app);
    crate::tray::rebuild_menu(app);
}

/// Binds the router port and starts serving. Idempotent-ish: an already-running
/// router is stopped first so a port or rule change can restart cleanly. A
/// failure (port in use) is also a status event, and kept for a page that was
/// not listening yet.
pub async fn start(app: &AppHandle) -> Result<(), String> {
    let result = bind_and_serve(app).await;
    if let Err(e) = &result {
        let state = app.state::<crate::AppState>();
        *state.router.start_error.lock().unwrap() = Some(e.clone());
        emit_status(app, RouterStatus::Error, None, Some(e.clone()));
    }
    result
}

async fn bind_and_serve(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<crate::AppState>();
    let _guard = state.router.lifecycle.lock().await;
    stop_running(app, &state.router).await;

    let config = state.router.config();
    state.router.set_tunnels_allowed(config.tunnels_allowed || !crate::access::is_simple(app));
    state.router.reload_rules(&state.db)?;

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", config.port))
        .await
        .map_err(|e| format!("failed to bind router port {}: {e}", config.port))?;

    let cancel = CancellationToken::new();
    state.router.bytes_up.store(0, Ordering::Relaxed);
    state.router.bytes_down.store(0, Ordering::Relaxed);

    // Windows' fixed-proxy `socks=` setting means SOCKS4, which this SOCKS5
    // listener has to refuse, so system-wide wiring goes through a PAC script
    // that can name SOCKS5 explicitly. Windows-only: elsewhere the flag can
    // still arrive in a config imported from Windows, and is ignored.
    let mut pac_url = None;
    let mut proxy_error = None;
    if cfg!(windows) && config.set_system_proxy {
        let script = pac::build_script(config.port, &config.bypass_list, false);
        let result = pac::spawn(script, cancel.clone())
            .await
            .and_then(|pac_port| {
                let url = format!("http://127.0.0.1:{pac_port}{}", pac::PAC_PATH);
                system_proxy::enable(app, &url).map(|()| url)
            });
        match result {
            Ok(url) => pac_url = Some(url),
            // The router is serving either way; the user just has to point apps
            // at it by hand. Worth saying out loud rather than failing the start.
            Err(e) => {
                // Also to stderr: the status event is transient and only lands
                // if a window happens to be listening, which makes a failure
                // here invisible in exactly the case you need to debug it.
                eprintln!("[router] system proxy not configured: {e}");
                proxy_error = Some(e);
            }
        }
    }

    // The router port also answers `GET /protunel.pac`, so browsers can be
    // pointed at one fixed URL. This copy ends in `; DIRECT`: once protunel is
    // closed the SOCKS port refuses connections and the browser goes direct,
    // even though it keeps running the script it last fetched.
    let browser_script = pac::build_script(config.port, &config.bypass_list, true);
    let response = Arc::from(pac::http_response(&browser_script));
    let accepting = listener::spawn(app.clone(), listener, cancel.clone(), response);
    state.router.set_running(RunningRouter { cancel, port: config.port, pac_url, proxy_error: proxy_error.clone(), accepting });
    emit_status(app, RouterStatus::Running, Some(config.port), proxy_error);
    Ok(())
}

/// Stops the listener and undoes the system proxy. Safe to call when not running.
pub async fn stop(app: &AppHandle) {
    let Some(state) = app.try_state::<crate::AppState>() else {
        return;
    };
    let _guard = state.router.lifecycle.lock().await;
    stop_running(app, &state.router).await;
}

async fn stop_running(app: &AppHandle, router: &RouterState) {
    *router.start_error.lock().unwrap() = None;
    let was_running = router.take_running();
    if let Some(running) = was_running {
        running.cancel.cancel();
        // Only then is the port free: a start right after this would find it
        // still in use.
        let _ = running.accepting.await;
    }
    // Restore unconditionally: if a previous run crashed before restoring, this
    // is the path that cleans it up.
    let _ = system_proxy::disable(app);
    emit_status(app, RouterStatus::Stopped, None, None);
}

/// Applies a rule or config change. A port change needs a rebind, everything
/// else can be swapped in place. In Full mode a rule change also tries a router
/// that could not start again, but its failure is the router's status, not the
/// rule's: the rule was saved.
pub async fn apply_change(app: &AppHandle, needs_restart: bool) -> Result<(), String> {
    let state = app.state::<crate::AppState>();
    let config = state.router.config();
    state.router.set_tunnels_allowed(config.tunnels_allowed || !crate::access::is_simple(app));

    if !crate::access::router_should_run(app) {
        stop(app).await;
        return Ok(());
    }
    if needs_restart || state.router.running_port() != Some(config.port) {
        let started = start(app).await;
        if needs_restart || crate::access::is_simple(app) {
            return started;
        }
        return Ok(());
    }
    state.router.reload_rules(&state.db)?;
    crate::tun::refresh(app);
    Ok(())
}
