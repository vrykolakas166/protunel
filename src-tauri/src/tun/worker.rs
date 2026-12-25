//! Keeps the helper, the engine and the routes in step with the switch, the
//! rules and the machine. One task, for as long as protunel runs.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::process::Stdio;
use std::time::{Duration, Instant};

use protunel_tun::net::Net;
use protunel_tun::plan::Plan;
use protunel_tun::proto::{Reply, Request, CARD_ADDRESS, MTU, NAME_SERVER, PLACEHOLDERS};
use protunel_tun::win::client::{self, Client, Failure};
use protunel_tun::win::machine;
use tauri::{AppHandle, Manager};
use tokio::process::Child;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use super::{announce, current_names, plan, server_hosts, set_status, wanted, Names, Phase, Problem, Status, Tun};
use crate::vpn::process::{scrub, win::Job, win::SPAWN_LOCK, TempDir};
use crate::AppState;

/// How often to look at the machine's own networks while on.
const LOOK: Duration = Duration::from_secs(5);
const REPLY_TIMEOUT: Duration = Duration::from_secs(20);
/// Waits before trying again by itself; after the last one, only when asked.
const RETRIES: [u64; 3] = [2, 5, 15];
/// A session that lasted this long has earned a fresh set of retries.
const STABLE: Duration = Duration::from_secs(60);
const RESOLVE_AGAIN: Duration = Duration::from_secs(60);

type Fault = (Problem, String);

fn other(e: impl ToString) -> Fault {
    (Problem::Other, e.to_string())
}

/// The card is up. Dropping this removes it.
struct Session {
    /// Before the engine: hanging up is what removes the card.
    client: Client,
    replies: UnboundedReceiver<Result<Reply, String>>,
    engine: Child,
    _job: Job,
    _folder: TempDir,
    port: u16,
    routes: Vec<Net>,
    /// As last asked for, also when the helper refused.
    names: Names,
    since: Instant,
}

pub async fn run(app: AppHandle) {
    let tun = app.state::<Tun>();
    let mut session: Option<Session> = None;
    let mut servers = Servers::default();
    let mut shown = (Plan::default(), Names::default());
    let mut failures = 0;
    let mut next_try: Option<Instant> = Some(Instant::now());
    loop {
        let on = wanted(&app);
        if !on {
            close(&app, &mut session);
            set_status(&app, Status::default());
            (failures, next_try) = (0, Some(Instant::now()));
        } else if let Err((problem, message)) = step(&app, &mut session, &mut servers, &mut shown, next_try).await {
            let lasted = session.as_ref().is_some_and(|s| s.since.elapsed() > STABLE);
            close(&app, &mut session);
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
            let _ = s.engine.wait().await;
        }
        None => std::future::pending().await,
    }
}

fn close(app: &AppHandle, session: &mut Option<Session>) {
    if session.take().is_some() {
        log::info!("all apps: card closed");
    }
    app.state::<Tun>().routed.write().unwrap().clear();
}

/// Brings everything to where it should be. An error ends the session.
async fn step(
    app: &AppHandle,
    session: &mut Option<Session>,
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
        close(app, session);
    }
    if session.is_none() && !next_try.is_some_and(|at| at <= Instant::now()) {
        return Ok(());
    }

    let machine = tauri::async_runtime::spawn_blocking(machine::read).await.map_err(other)?.map_err(other)?;
    let mut keep_out = machine.dns;
    keep_out.extend(servers.addresses(app).await);
    let plan = plan(app, &machine.attached, &keep_out);
    let names = current_names(app);
    if (&plan.networks, &plan.skipped, &names) != (&shown.0.networks, &shown.0.skipped, &shown.1) {
        *shown = (plan.clone(), names.clone());
        announce(app);
    }

    match session {
        Some(s) => {
            s.check()?;
            if s.routes != plan.routes {
                // Both lists count as routed until the helper has answered.
                app.state::<Tun>().routed.write().unwrap().extend(&plan.routes);
                s.set_routes(&plan.routes).await?;
                *app.state::<Tun>().routed.write().unwrap() = with_placeholders(&plan.routes);
            }
        }
        None => {
            set_status(app, Status { phase: Phase::Starting, ..Status::default() });
            *app.state::<Tun>().routed.write().unwrap() = with_placeholders(&plan.routes);
            *session = Some(open(app, port, plan.routes).await?);
            set_status(app, Status { phase: Phase::On, ..Status::default() });
        }
    }
    if let Some(s) = session.as_mut().filter(|s| s.names != names) {
        // Addresses work without names, so a refusal is told and not fatal.
        let message = s.set_names(names).await?;
        set_status(app, Status { phase: Phase::On, problem: None, message });
    }
    Ok(())
}

/// The helper routes these to the card too. Never empty, so `connect_direct`
/// always looks closely while the card is up.
fn with_placeholders(routes: &[Net]) -> Vec<Net> {
    routes.iter().copied().chain([Net::new(PLACEHOLDERS.0, PLACEHOLDERS.1)]).collect()
}

async fn open(app: &AppHandle, port: u16, routes: Vec<Net>) -> Result<Session, Fault> {
    let engine = super::install::resource(app, "protunel-tun-engine.exe").map_err(other)?;
    let (client, mut from_helper) =
        tauri::async_runtime::spawn_blocking(client::connect).await.map_err(other)?.map_err(|e| match e {
            Failure::NotInstalled => (Problem::HelperMissing, String::new()),
            Failure::Outdated => (Problem::HelperOutdated, String::new()),
            Failure::Busy => (Problem::Busy, String::new()),
            Failure::Other(e) => other(e),
        })?;
    let (tx, mut replies) = unbounded_channel();
    std::thread::spawn(move || loop {
        let reply = from_helper.recv();
        let last = reply.is_err();
        if tx.send(reply).is_err() || last {
            break;
        }
    });

    client.send(&Request::Open { routes: texts(&routes) }).map_err(other)?;
    let pipe = match answer(&mut replies).await? {
        Reply::Opening { pipe } => pipe,
        reply => return Err(unexpected(reply)),
    };

    let folder = TempDir::new().map_err(other)?;
    let config = folder.path().join("engine.yml");
    std::fs::write(&config, engine_config(&pipe, port)?).map_err(other)?;
    let mut command = tokio::process::Command::new(engine);
    scrub(&mut command, folder.path());
    command.arg(&config).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    let job = Job::new().map_err(other)?;
    let engine = {
        // Not while a plugin's pipe is inheritable (`vpn::process::spawn`).
        let _guard = SPAWN_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        command.spawn().map_err(|e| other(format!("starting the engine: {e}")))?
    };
    if let Some(handle) = engine.raw_handle() {
        job.assign(handle).map_err(other)?;
    }
    let mut session = Session { client, replies, engine, _job: job, _folder: folder, port, routes, names: Names::default(), since: Instant::now() };
    match answer(&mut session.replies).await? {
        Reply::Up => Ok(session),
        reply => Err(unexpected(reply)),
    }
}

fn texts(routes: &[Net]) -> Vec<String> {
    routes.iter().map(Net::to_string).collect()
}

fn engine_config(pipe: &str, port: u16) -> Result<String, Fault> {
    // It goes into a quoted YAML string.
    if !pipe.chars().all(|c| c.is_ascii_alphanumeric() || r"\.-".contains(c)) {
        return Err(other("the network service named a strange pipe"));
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
        Err(_) => Err(other("the network service does not answer")),
        Ok(None) => Err(other("the network service stopped")),
        Ok(Some(Err(e))) => Err(other(format!("the network service stopped: {e}"))),
        Ok(Some(Ok(reply))) => Ok(reply),
    }
}

fn unexpected(reply: Reply) -> Fault {
    match reply {
        Reply::Error { message } | Reply::Down { message } => other(message),
        _ => other("the network service gave a strange answer"),
    }
}

impl Session {
    /// Still up, as far as the helper and the engine have said.
    fn check(&mut self) -> Result<(), Fault> {
        match self.replies.try_recv() {
            Ok(Ok(reply)) => return Err(unexpected(reply)),
            Ok(Err(e)) => return Err(other(format!("the network service stopped: {e}"))),
            Err(_) => {}
        }
        match self.engine.try_wait() {
            Ok(None) => Ok(()),
            Ok(Some(status)) => Err(other(format!("the engine stopped ({status})"))),
            Err(e) => Err(other(e)),
        }
    }

    async fn set_routes(&mut self, routes: &[Net]) -> Result<(), Fault> {
        self.client.send(&Request::Routes { routes: texts(routes) }).map_err(other)?;
        match answer(&mut self.replies).await? {
            Reply::Routed => {
                self.routes = routes.to_vec();
                Ok(())
            }
            reply => Err(unexpected(reply)),
        }
    }

    /// Why the helper refused, if it did.
    async fn set_names(&mut self, names: Names) -> Result<Option<String>, Fault> {
        let request = Request::Names { names: names.domains.clone(), except: names.except.clone() };
        self.client.send(&request).map_err(other)?;
        self.names = names;
        match answer(&mut self.replies).await? {
            Reply::Named => Ok(None),
            Reply::Error { message } => {
                log::warn!("all apps: names: {message}");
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
