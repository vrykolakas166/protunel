//! Keeps the helper, the engine and the routes in step with the switch, the
//! rules and the machine. One task, for as long as protunel runs.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use protunel_tun::net::Net;
use protunel_tun::plan::Plan;
use protunel_tun::proto::{Reply, Request, CARD_ADDRESS, MTU, NAME_SERVER, PLACEHOLDERS};
#[cfg(target_os = "linux")]
use protunel_tun::linux::machine;
#[cfg(windows)]
use protunel_tun::win::machine;
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc::UnboundedReceiver;

use super::helper::{self, Engine, Helper, NAME};
use super::{announce, current_names, plan, server_hosts, set_pending, set_status, wanted, Names, Phase, Problem, Status, Tun};
use crate::vpn::process::TempDir;
use crate::AppState;

/// How often to look at the machine's own networks while on.
const LOOK: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);
/// Waits before trying again by itself; after the last one, only when asked.
const RETRIES: [u64; 3] = [2, 5, 15];
/// A session that lasted this long has earned a fresh set of retries.
const STABLE: Duration = Duration::from_secs(60);
/// Before names the helper refused are sent again: a machine that just started
/// may have had no name server yet.
const NAMES_AGAIN: Duration = Duration::from_secs(10);
const RESOLVE_AGAIN: Duration = Duration::from_secs(60);

pub type Fault = (Problem, String);

pub fn other(e: impl ToString) -> Fault {
    (Problem::Other, e.to_string())
}

/// The card is up. Dropping this removes it.
struct Session {
    /// Before the engine: hanging up is what removes the card on Windows.
    helper: Helper,
    engine: Engine,
    _folder: TempDir,
    port: u16,
    routes: Vec<Net>,
    /// As last asked for, also when the helper refused.
    names: Names,
    /// When the helper last refused them.
    refused: Option<Instant>,
    /// Left out by the helper until an administrator approves them.
    pending: (Vec<Net>, Vec<String>),
    /// `Tun::approvals` when both lists were last sent.
    approvals: u64,
    since: Instant,
}

pub async fn run(app: AppHandle) {
    let tun = app.state::<Tun>();
    let mut session: Option<Session> = None;
    // Without a card, where starting one means asking for a password.
    let mut spare: Option<Helper> = None;
    let mut servers = Servers::default();
    let mut shown = (Plan::default(), Names::default());
    let mut failures = 0;
    let mut next_try: Option<Instant> = Some(Instant::now());
    let mut router_down = false;
    loop {
        // Its status woke us: what stood in the way is gone.
        if router_down && app.state::<AppState>().router.running_port().is_some() {
            router_down = false;
            (failures, next_try) = (0, Some(Instant::now()));
        }
        let on = wanted(&app);
        if !on {
            // Nothing to approve for: without the service, a card that comes later
            // was not asked for now.
            app.state::<Tun>().may_approve.store(false, Ordering::Relaxed);
            close(&app, &mut session, &mut spare);
            spare = None;
            set_status(&app, Status::default());
            (failures, next_try) = (0, Some(Instant::now()));
        } else if let Err((problem, message)) = step(&app, &mut session, &mut spare, &mut servers, &mut shown, next_try).await {
            // What was asked for did not happen. Later the card may come up by itself,
            // and nothing that happens by itself opens a dialog.
            app.state::<Tun>().may_approve.store(false, Ordering::Relaxed);
            let lasted = session.as_ref().is_some_and(|s| s.since.elapsed() > STABLE);
            close(&app, &mut session, &mut spare);
            router_down = matches!(problem, Problem::RouterDown);
            if lasted {
                failures = 0;
            }
            // Only what may pass by itself is tried again by itself.
            let wait = matches!(problem, Problem::Other | Problem::Busy).then(|| RETRIES.get(failures)).flatten();
            next_try = wait.map(|s| Instant::now() + Duration::from_secs(*s));
            failures += 1;
            set_status(&app, Status { phase: Phase::Error, problem: Some(problem), message: Some(message) });
        }

        let try_at = next_try.filter(|_| on && session.is_none());
        let look = async {
            match try_at {
                Some(at) => tokio::time::sleep_until(at.into()).await,
                None if on => tokio::time::sleep(LOOK).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = tun.changed.notified() => {}
            _ = tun.retry.notified() => (failures, next_try) = (0, Some(Instant::now())),
            _ = look => {}
            // A session that ends is found by the next `step`.
            _ = ended(&mut session) => {}
        }
    }
}

/// Waits until something happens to the running session.
async fn ended(session: &mut Option<Session>) {
    match session {
        Some(s) => {
            let _ = s.engine.child.wait().await;
        }
        None => std::future::pending().await,
    }
}

fn close(app: &AppHandle, session: &mut Option<Session>, spare: &mut Option<Helper>) {
    if let Some(Session { helper, engine, .. }) = session.take() {
        // Ending the engine is enough to remove the card where the helper stays.
        *spare = Some(helper).filter(|_| helper::KEPT);
        drop(engine);
        log::info!("all apps: card closed");
    }
    app.state::<Tun>().routed.write().unwrap().clear();
    set_pending(app, Vec::new());
}

/// Brings everything to where it should be. An error ends the session.
async fn step(
    app: &AppHandle,
    session: &mut Option<Session>,
    spare: &mut Option<Helper>,
    servers: &mut Servers,
    shown: &mut (Plan, Names),
    next_try: Option<Instant>,
) -> Result<(), Fault> {
    let state = app.state::<AppState>();
    let port = match (state.router.running_port(), state.router.start_error()) {
        (Some(port), _) => port,
        (None, Some(e)) => {
            return Err((Problem::RouterDown, e));
        }
        // Restarting; its status brings us back here.
        (None, None) => return Ok(()),
    };
    if session.as_ref().is_some_and(|s| s.port != port) {
        close(app, session, spare);
    }
    if session.is_none() && !next_try.is_some_and(|at| at <= Instant::now()) {
        return Ok(());
    }

    let machine = tauri::async_runtime::spawn_blocking(machine::read).await.map_err(other)?.map_err(other)?;
    let mut keep_out = machine.keep_out();
    keep_out.extend(servers.addresses(app).await);
    let plan = plan(app, &machine.attached, &keep_out);
    let names = current_names(app);
    if (&plan.networks, &plan.skipped, &names) != (&shown.0.networks, &shown.0.skipped, &shown.1) {
        *shown = (plan.clone(), names.clone());
        announce(app);
    }

    let approvals = app.state::<Tun>().approvals.load(Ordering::Relaxed);
    let again = session.as_ref().is_some_and(|s| s.approvals != approvals);
    match session {
        Some(s) => {
            s.check()?;
            if s.routes != plan.routes || again {
                // Both lists count as routed until the helper has answered.
                app.state::<Tun>().routed.write().unwrap().extend(&plan.routes);
                s.set_routes(&plan.routes).await?;
                *app.state::<Tun>().routed.write().unwrap() = with_placeholders(&s.allowed());
            }
        }
        None => {
            set_status(app, Status { phase: Phase::Starting, ..Status::default() });
            *app.state::<Tun>().routed.write().unwrap() = with_placeholders(&plan.routes);
            let opened = open(app, spare, port, plan.routes).await?;
            *app.state::<Tun>().routed.write().unwrap() = with_placeholders(&opened.allowed());
            *session = Some(opened);
            set_status(app, Status { phase: Phase::On, ..Status::default() });
        }
    }
    if let Some(s) = session.as_mut().filter(|s| again || s.names != names || s.refused.is_some_and(|at| at.elapsed() >= NAMES_AGAIN)) {
        // Addresses work without names, so a refusal is told and not fatal.
        let message = s.set_names(names).await?;
        set_status(app, Status { phase: Phase::On, problem: None, message });
    }
    if let Some(s) = session {
        s.approvals = approvals;
        // As the person listed them: a network goes to the helper in pieces.
        let ranges = plan.networks.iter().filter(|n| s.pending.0.iter().any(|p| n.covers(p))).map(Net::to_string);
        set_pending(app, ranges.chain(s.pending.1.iter().cloned()).collect());
        super::ask_for_pending(app);
    }
    Ok(())
}

/// The helper routes these to the card too. Never empty, so `connect_direct`
/// always looks closely while the card is up.
fn with_placeholders(routes: &[Net]) -> Vec<Net> {
    routes.iter().copied().chain([Net::new(PLACEHOLDERS.0, PLACEHOLDERS.1)]).collect()
}

async fn open(app: &AppHandle, spare: &mut Option<Helper>, port: u16, routes: Vec<Net>) -> Result<Session, Fault> {
    let mut helper = match spare.take().and_then(helper::usable) {
        Some(helper) => {
            // No question was needed, so none may come later.
            app.state::<Tun>().may_ask.store(false, Ordering::Relaxed);
            helper
        }
        None => helper::connect(app).await?,
    };
    let opened = open_with(app, &mut helper, port, &routes).await;
    match opened {
        Ok((engine, folder, pending)) => {
            let approvals = app.state::<Tun>().approvals.load(Ordering::Relaxed);
            Ok(Session {
                helper, engine, _folder: folder, port, routes, names: Names::default(), refused: None,
                pending: (pending, Vec::new()), approvals, since: Instant::now(),
            })
        }
        Err(e) => {
            *spare = Some(helper).filter(|_| helper::KEPT);
            Err(e)
        }
    }
}

async fn open_with(app: &AppHandle, helper: &mut Helper, port: u16, routes: &[Net]) -> Result<(Engine, TempDir, Vec<Net>), Fault> {
    helper.send(&Request::Open { routes: texts(routes) })?;
    let pipe = loop {
        match answer(&mut helper.replies).await? {
            Reply::Opening { pipe } => break pipe,
            // About the card before this one.
            Reply::Down { .. } if helper::KEPT => {}
            reply => return Err(unexpected(reply)),
        }
    };
    let folder = TempDir::new().map_err(other)?;
    let config = folder.path().join("engine.yml");
    std::fs::write(&config, engine_config(&pipe, port)?).map_err(other)?;
    let engine = helper.start_engine(app, &config, folder.path())?;
    match answer(&mut helper.replies).await? {
        Reply::Up { pending } => Ok((engine, folder, nets(&pending))),
        reply => Err(unexpected(reply)),
    }
}

fn nets(list: &[String]) -> Vec<Net> {
    list.iter().filter_map(|n| protunel_tun::net::parse(n).ok()).collect()
}

fn texts(routes: &[Net]) -> Vec<String> {
    routes.iter().map(Net::to_string).collect()
}

fn engine_config(pipe: &str, port: u16) -> Result<String, Fault> {
    // It goes into a quoted YAML string.
    if !pipe.chars().all(|c| c.is_ascii_alphanumeric() || r"\.-".contains(c)) {
        return Err(other("the network helper named a strange pipe"));
    }
    let (placeholders, prefix) = PLACEHOLDERS;
    let netmask = Ipv4Addr::from(u32::MAX << (32 - prefix));
    Ok(format!(
        "tunnel:\n  name: '{pipe}'\n  mtu: {MTU}\n  ipv4: {CARD_ADDRESS}\n\
         socks5:\n  address: 127.0.0.1\n  port: {port}\n  udp: tcp\n\
         mapdns:\n  address: {NAME_SERVER}\n  port: 53\n  network: {placeholders}\n  netmask: {netmask}\n  cache-size: 10000\n\
         misc:\n  log-level: error\n"
    ))
}

async fn answer(replies: &mut UnboundedReceiver<Result<Reply, String>>) -> Result<Reply, Fault> {
    match tokio::time::timeout(REPLY_TIMEOUT, replies.recv()).await {
        Err(_) => Err(other(format!("{NAME} does not answer"))),
        Ok(None) => Err(other(format!("{NAME} stopped"))),
        Ok(Some(Err(e))) => Err(other(format!("{NAME} stopped: {e}"))),
        Ok(Some(Ok(reply))) => Ok(reply),
    }
}

fn unexpected(reply: Reply) -> Fault {
    match reply {
        Reply::Error { message } | Reply::Down { message } => other(message),
        _ => other(format!("{NAME} gave a strange answer")),
    }
}

impl Session {
    /// The routes that lead to the card.
    fn allowed(&self) -> Vec<Net> {
        self.routes.iter().filter(|r| !self.pending.0.contains(r)).copied().collect()
    }

    /// Still up, as far as the helper and the engine have said.
    fn check(&mut self) -> Result<(), Fault> {
        match self.helper.replies.try_recv() {
            Ok(Ok(reply)) => return Err(unexpected(reply)),
            Ok(Err(e)) => return Err(other(format!("{NAME} stopped: {e}"))),
            Err(_) => {}
        }
        match self.engine.child.try_wait() {
            Ok(None) => Ok(()),
            Ok(Some(status)) => Err(other(format!("the engine stopped ({status})"))),
            Err(e) => Err(other(e)),
        }
    }

    async fn set_routes(&mut self, routes: &[Net]) -> Result<(), Fault> {
        self.helper.send(&Request::Routes { routes: texts(routes) })?;
        match answer(&mut self.helper.replies).await? {
            Reply::Routed { pending } => {
                self.routes = routes.to_vec();
                self.pending.0 = nets(&pending);
                Ok(())
            }
            reply => Err(unexpected(reply)),
        }
    }

    /// Why the helper refused, if it did.
    async fn set_names(&mut self, names: Names) -> Result<Option<String>, Fault> {
        let request = Request::Names { names: names.domains.clone(), except: names.except.clone() };
        self.helper.send(&request)?;
        self.names = names;
        match answer(&mut self.helper.replies).await? {
            Reply::Named { pending } => {
                self.refused = None;
                self.pending.1 = pending;
                Ok(None)
            }
            Reply::Error { message } => {
                // Once, not at every try.
                if self.refused.replace(Instant::now()).is_none() {
                    log::warn!("all apps: names: {message}");
                }
                Ok(Some(message))
            }
            reply => Err(unexpected(reply)),
        }
    }
}

/// Where the VPNs' servers are. A plugin connects by itself, so its server must
/// stay out of the card.
#[derive(Default)]
struct Servers(HashMap<String, (Instant, Vec<Ipv4Addr>)>);

impl Servers {
    async fn addresses(&mut self, app: &AppHandle) -> Vec<Ipv4Addr> {
        let vpns = app.state::<AppState>().db.list_vpns().unwrap_or_default();
        let hosts: Vec<String> = vpns.iter().flat_map(|v| server_hosts(&v.config)).collect();
        self.0.retain(|host, _| hosts.contains(host));
        let old: Vec<&String> = hosts
            .iter()
            .filter(|h| !self.0.get(*h).is_some_and(|(at, _)| at.elapsed() < RESOLVE_AGAIN))
            .collect();
        let lookups = old.into_iter().map(|host| {
            let host = host.clone();
            tauri::async_runtime::spawn(async move {
                let found = tokio::time::timeout(Duration::from_secs(3), tokio::net::lookup_host((host.as_str(), 0))).await;
                let found = found.ok().and_then(Result::ok).map(|all| {
                    all.filter_map(|a| match a.ip() {
                        std::net::IpAddr::V4(ip) => Some(ip),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                });
                (host, found)
            })
        });
        for lookup in lookups.collect::<Vec<_>>() {
            let Ok((host, found)) = lookup.await else { continue };
            // A failed lookup keeps the last answer.
            let known = self.0.remove(&host).map(|(_, ips)| ips).unwrap_or_default();
            self.0.insert(host, (Instant::now(), found.unwrap_or(known)));
        }
        let mut all: Vec<Ipv4Addr> = self.0.values().flat_map(|(_, ips)| ips.clone()).collect();
        all.sort();
        all.dedup();
        all
    }
}
