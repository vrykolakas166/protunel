//! All apps (docs/tun-mode.md): a network card that takes the networks named by
//! the router's rules and feeds them to the router, so programs that know
//! nothing about proxies follow the rules too.
//!
//! This side is an ordinary user's program. The card belongs to a small helper
//! (`crates/protunel-tun`), a service on Windows and started through `pkexec` on
//! Linux, and packets are parsed by a separate engine
//! process. `worker` keeps the three together.

#[cfg(target_os = "linux")]
#[path = "helper_linux.rs"]
mod helper;
#[cfg(windows)]
#[path = "helper_windows.rs"]
mod helper;
#[cfg(windows)]
mod install;
#[cfg(target_os = "linux")]
use helper as approver;
#[cfg(windows)]
use install as approver;
mod worker;

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};

use ipnet::IpNet;
use protunel_tun::names::{holds, parse as parse_name, MAX_NAMES};
use protunel_tun::net::Net;
use protunel_tun::plan::{Attached, Plan, Skipped, Why};
use protunel_tun::proto::PLACEHOLDERS;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::net::TcpStream;
use tokio::sync::Notify;

use crate::db::VpnConnection;
use crate::events::TUN_STATUS_EVENT;
use crate::networks::Network;
use crate::router::rules::{CompiledRule, Matcher, RuleAction, RuleKind};
use crate::AppState;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    #[default]
    Off,
    Starting,
    On,
    Error,
}

/// What stops it, for the page to explain; `Other` comes with a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Problem {
    HelperMissing,
    /// Linux: the switch is on, and nobody has given permission yet.
    #[cfg_attr(windows, allow(dead_code))]
    NeedsPermission,
    /// Linux: a wrong password, or no program on this desktop that asks for it.
    #[cfg_attr(windows, allow(dead_code))]
    Refused,
    HelperOutdated,
    /// Another protunel is using the helper.
    #[cfg_attr(not(windows), allow(dead_code))]
    Busy,
    RouterDown,
    Other,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: Phase,
    pub problem: Option<Problem>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TunSnapshot {
    pub supported: bool,
    pub helper_installed: bool,
    #[serde(flatten)]
    pub status: Status,
    /// What goes, or would go, through the card.
    pub networks: Vec<String>,
    /// The names that do, as rules write them.
    pub names: Vec<String>,
    pub skipped: Vec<Skipped>,
    /// In neither list: closed until an administrator approves them.
    pub pending: Vec<String>,
    /// The system is asking for that right now.
    pub approving: bool,
}

#[derive(Default)]
pub struct Tun {
    status: Mutex<Status>,
    /// Everything that is or may be routed into the card right now. Set before
    /// the helper is asked and cleared after the card is gone, so a direct
    /// connection is never caught in between.
    routed: RwLock<Vec<Net>>,
    /// Something the worker depends on may have changed.
    changed: Notify,
    /// Forget past failures and try now.
    retry: Notify,
    /// The person just asked for the card, so the helper may ask for a password.
    /// Used up by one try: nothing that happens by itself opens that dialog.
    may_ask: AtomicBool,
    /// What the helper left out (`protunel_tun::approval`), as it takes them back.
    pending: Mutex<Vec<String>>,
    /// The person just turned the switch on or changed networks, so what turns out to
    /// be pending may be asked about. Used up by the next look, like `may_ask`,
    /// also by one that fails.
    may_approve: AtomicBool,
    approving: AtomicBool,
    /// Goes up with every approval: the helper is then sent everything again.
    approvals: AtomicU64,
}

impl Tun {
    fn is_routed(&self, ip: Ipv4Addr) -> bool {
        self.routed.read().unwrap().iter().any(|n| n.contains(ip))
    }
}

pub fn start(app: &AppHandle) {
    tauri::async_runtime::spawn(worker::run(app.clone()));
}

/// The card can be used on this machine: the network service is installed, or on
/// Linux this copy of protunel has the helper.
pub fn available(app: &AppHandle) -> bool {
    #[cfg(windows)]
    {
        let _ = app;
        protunel_tun::win::service::installed()
    }
    #[cfg(not(windows))]
    helper::supported(app)
}

/// Full mode has its one switch here. On Windows always, with the system proxy
/// where there is no service; Linux has no such proxy.
pub fn has_switch(app: &AppHandle) -> bool {
    cfg!(windows) || available(app)
}

/// Where the switch stands. The system proxy means nothing on Linux, and older
/// versions saved it as on there.
pub fn switched_on(config: &crate::settings::RouterConfig) -> bool {
    if cfg!(windows) { config.switched_on() } else { config.tun }
}

/// The person turned the switch on or pressed a button about it.
pub fn asked_for(app: &AppHandle) {
    let tun = app.state::<Tun>();
    tun.may_ask.store(true, Ordering::Relaxed);
    tun.may_approve.store(true, Ordering::Relaxed);
}

/// The person saved networks, and the router has them already.
pub fn networks_saved(app: &AppHandle) {
    if wanted(app) {
        app.state::<Tun>().may_approve.store(true, Ordering::Relaxed);
        refresh(app);
    }
}

fn set_pending(app: &AppHandle, pending: Vec<String>) {
    let tun = app.state::<Tun>();
    if std::mem::replace(&mut *tun.pending.lock().unwrap(), pending.clone()) != pending {
        if !pending.is_empty() {
            log::info!("all apps: waiting for approval: {}", pending.join(" "));
        }
        announce(app);
    }
}

/// Everything was sent: asks about what is left, if the person just did something
/// that calls for it. The switch works meanwhile.
fn ask_for_pending(app: &AppHandle) {
    let tun = app.state::<Tun>();
    if tun.may_approve.swap(false, Ordering::Relaxed) && !tun.pending.lock().unwrap().is_empty() {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = approve_networks(app).await {
                log::warn!("all apps: approval: {e}");
            }
        });
    }
}

/// Has an administrator approve what is pending, or as much of it as one question
/// takes. False when the person said no.
#[tauri::command]
pub async fn approve_networks(app: AppHandle) -> Result<bool, String> {
    let tun = app.state::<Tun>();
    let items = protunel_tun::approval::first_batch(&tun.pending.lock().unwrap());
    if items.is_empty() || tun.approving.swap(true, Ordering::Relaxed) {
        return Ok(false);
    }
    announce(&app);
    let done = approver::approve(&app, items).await;
    tun.approving.store(false, Ordering::Relaxed);
    if done == Ok(true) {
        tun.approvals.fetch_add(1, Ordering::Relaxed);
        refresh(&app);
    }
    announce(&app);
    done
}

/// Looks again at the switch, the rules, the VPNs and the router.
pub fn refresh(app: &AppHandle) {
    if let Some(tun) = app.try_state::<Tun>() {
        tun.changed.notify_one();
    }
}

/// The card should be up. Simple mode adds it to the proxy wherever this machine has
/// what it takes, and says nothing where it has not: those people were never asked.
pub fn wanted(app: &AppHandle) -> bool {
    let config = app.state::<AppState>().router.config();
    if crate::access::is_simple(app) { config.enabled && available(app) } else { config.tun }
}

/// The rules and VPNs the card serves. Simple mode's switches decide there: what is
/// off is left to the machine, which may have a way of its own.
fn served(app: &AppHandle) -> (Vec<CompiledRule>, Vec<VpnConnection>) {
    let state = app.state::<AppState>();
    let (rules, vpns) = (state.router.rules().to_vec(), state.db.list_vpns().unwrap_or_default());
    if crate::access::is_simple(app) { switched(rules, vpns, state.router.config().tunnels_allowed) } else { (rules, vpns) }
}

fn switched(mut rules: Vec<CompiledRule>, mut vpns: Vec<VpnConnection>, tunnels: bool) -> (Vec<CompiledRule>, Vec<VpnConnection>) {
    vpns.retain(|v| v.manual_on);
    rules.retain(|r| match r.rule.action {
        RuleAction::Tunnel => tunnels,
        RuleAction::Vpn => vpns.iter().any(|v| Some(v.id) == r.rule.target_vpn_id),
        _ => true,
    });
    (rules, vpns)
}

fn set_status(app: &AppHandle, status: Status) {
    let tun = app.state::<Tun>();
    {
        let mut current = tun.status.lock().unwrap();
        if *current == status {
            return;
        }
        log::info!("all apps: {:?} {:?} {}", status.phase, status.problem, status.message.as_deref().unwrap_or(""));
        *current = status;
    }
    announce(app);
}

/// Tells every page, and the tray, to look again.
fn announce(app: &AppHandle) {
    let _ = app.emit(TUN_STATUS_EVENT, ());
    crate::tray::rebuild_menu(app);
}

/// The networks behind the rules and the VPNs, and the IPv6 ones left out.
fn networks(rules: &[CompiledRule], vpns: &[VpnConnection]) -> (Vec<Net>, Vec<Skipped>) {
    let from_rules = rules
        .iter()
        .filter(|r| r.rule.enabled && matches!(r.rule.action, RuleAction::Vpn | RuleAction::Tunnel))
        .filter_map(|r| match r.matcher {
            Matcher::Cidr(net) => Some(net),
            _ => None,
        });
    let from_vpns = vpns.iter().filter(|v| v.ready).flat_map(|v| &v.networks).filter_map(|n| n.parse::<IpNet>().ok());
    let mut v4 = Vec::new();
    let mut v6 = BTreeSet::new();
    for net in from_rules.chain(from_vpns) {
        match net {
            IpNet::V4(net) => v4.push(Net::new(net.network(), net.prefix_len())),
            IpNet::V6(net) => {
                v6.insert(net.trunc().to_string());
            }
        }
    }
    (v4, v6.into_iter().map(|network| Skipped { network, why: Why::Ipv6 }).collect())
}

fn plan(app: &AppHandle, attached: &[Attached], keep_out: &[Ipv4Addr]) -> Plan {
    let (rules, vpns) = served(app);
    let (wanted, ipv6) = networks(&rules, &vpns);
    let mut plan = protunel_tun::plan::plan(&wanted, attached, keep_out);
    plan.skipped.extend(ipv6);
    plan
}

/// Names whose lookups go to the card, and those that must not. Both as
/// `protunel_tun::names` patterns.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Names {
    domains: Vec<String>,
    except: Vec<String>,
    skipped: Vec<Skipped>,
}

/// The pattern for a host rule that is a plain name or `*.name`.
fn name_pattern(rule: &CompiledRule) -> Option<String> {
    let text = rule.rule.pattern.trim();
    if rule.rule.kind != RuleKind::HostWildcard {
        return None;
    }
    let Ok(Network::Domain(name)) = text.parse::<Network>() else { return None };
    let pattern = if text.starts_with("*.") { format!(".{name}") } else { name };
    parse_name(&pattern).ok()
}

/// Names from the rules that lead to a tunnel or a VPN. A rule with a port is
/// left out: a lookup has no port. `vpn_servers` and `ssh_servers` are dialled
/// from this machine, by plugins and by protunel, so a domain that holds one
/// must not send its own way in through itself.
fn names(rules: &[CompiledRule], vpn_servers: &BTreeSet<String>, ssh_servers: &BTreeSet<String>) -> Names {
    let on = || rules.iter().filter(|r| r.rule.enabled && r.rule.port.is_none());
    // What the router would decide for a host by its name.
    let action = |host: &str| {
        on().find(|r| match &r.matcher {
            Matcher::Host(re) => re.is_match(host),
            Matcher::All => true,
            Matcher::Cidr(_) => false,
        })
        .map(|r| r.rule.action)
    };
    let mut out = Names::default();
    for rule in on().filter(|r| matches!(r.rule.action, RuleAction::Vpn | RuleAction::Tunnel)) {
        if let Some(pattern) = name_pattern(rule).filter(|p| !out.domains.contains(p)) {
            out.domains.push(pattern);
        }
    }
    let direct = on()
        .filter(|r| r.rule.action == RuleAction::Direct)
        .filter_map(name_pattern)
        .filter(|p| action(p.trim_start_matches('.')) == Some(RuleAction::Direct));
    // One reached through a VPN is dialled there by name, without a lookup here.
    let ssh = ssh_servers.iter().filter(|h| action(h) != Some(RuleAction::Vpn)).cloned();
    let except: BTreeSet<String> = vpn_servers
        .iter()
        .cloned()
        .chain(ssh)
        .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
        .filter(|h| parse_name(h).is_ok())
        .chain(direct)
        .filter(|p| out.domains.iter().any(|d| holds(d, p.trim_start_matches('.'))))
        .collect();
    out.except = except.into_iter().take(MAX_NAMES / 2).collect();
    for name in out.domains.split_off(out.domains.len().min(MAX_NAMES - out.except.len())) {
        out.skipped.push(Skipped { network: shown_name(&name), why: Why::TooMany });
    }
    out
}

fn shown_name(pattern: &str) -> String {
    if pattern.starts_with('.') { format!("*{pattern}") } else { pattern.to_string() }
}

fn current_names(app: &AppHandle) -> Names {
    let state = app.state::<AppState>();
    let vpn_servers = state.db.list_vpns().unwrap_or_default().iter().flat_map(|v| server_hosts(&v.config)).collect();
    // One behind a jump host is looked up there.
    let ssh_servers = state.db.list().unwrap_or_default().into_iter().filter(|t| t.jump_tunnel_id.is_none()).map(|t| t.host).collect();
    names(&served(app).0, &vpn_servers, &ssh_servers)
}

/// Server names and addresses in a VPN's settings. A plugin's settings are its
/// own business, so this goes by the names they all use ("gateway", "host").
fn server_hosts(config: &serde_json::Value) -> BTreeSet<String> {
    fn walk(value: &serde_json::Value, out: &mut BTreeSet<String>) {
        match value {
            serde_json::Value::Array(items) => items.iter().for_each(|v| walk(v, out)),
            serde_json::Value::Object(fields) => {
                for (key, value) in fields {
                    match value.as_str() {
                        Some(host) if ["host", "gateway", "server", "remote", "address"].contains(&key.to_lowercase().as_str()) => {
                            out.extend(host_of(host));
                        }
                        _ => walk(value, out),
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    walk(config, &mut out);
    out
}

/// The host in "host", "host:port" or "https://host:port/path".
fn host_of(text: &str) -> Option<String> {
    let text = text.trim();
    let text = text.split_once("://").map_or(text, |(_, rest)| rest);
    let text = text.split('/').next()?;
    let host = match text.split_once(':') {
        // More than one colon is an IPv6 address, which is never routed.
        Some((_, rest)) if rest.contains(':') => return None,
        Some((host, _)) => host,
        None => text,
    };
    (!host.is_empty()).then(|| host.to_string())
}

/// Connects from this machine itself, never through the card: a connection the
/// router or a tunnel makes would come straight back to the router.
pub async fn connect_direct(app: &AppHandle, host: &str, port: u16) -> std::io::Result<TcpStream> {
    let tun = app.try_state::<Tun>();
    let Some(tun) = tun.filter(|t| !t.routed.read().unwrap().is_empty()) else {
        return TcpStream::connect((host, port)).await;
    };
    let mut last = None;
    for address in tokio::net::lookup_host((host, port)).await? {
        if matches!(address.ip(), IpAddr::V4(ip) if Net::new(PLACEHOLDERS.0, PLACEHOLDERS.1).contains(ip)) {
            // The answer of our own name server: connecting would come back here.
            last = Some(std::io::Error::other(format!("{host} is only known through a tunnel or a VPN")));
            continue;
        }
        let connected = match address.ip() {
            IpAddr::V4(ip) if tun.is_routed(ip) => connect_around(ip, port).await,
            _ => TcpStream::connect(address).await,
        };
        match connected {
            Ok(stream) => return Ok(stream),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "the name has no address")))
}

async fn connect_around(ip: Ipv4Addr, port: u16) -> std::io::Result<TcpStream> {
    let socket = tokio::net::TcpSocket::new_v4()?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        protunel_tun::win::machine::go_around(socket.as_raw_socket(), ip)?;
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsFd;
        protunel_tun::linux::machine::go_around(socket.as_fd(), ip)?;
    }
    socket.connect((ip, port).into()).await
}

#[tauri::command]
pub async fn tun_snapshot(app: AppHandle) -> Result<TunSnapshot, String> {
    let status = app.state::<Tun>().status.lock().unwrap().clone();
    let looking = app.clone();
    let (installed, attached) = tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "linux")]
        use protunel_tun::linux::machine;
        #[cfg(windows)]
        use protunel_tun::win::machine;
        (available(&looking), machine::read().unwrap_or_default().attached)
    })
    .await
    .map_err(|e| e.to_string())?;
    let plan = plan(&app, &attached, &[]);
    let names = current_names(&app);
    let tun = app.state::<Tun>();
    let pending = tun.pending.lock().unwrap().clone();
    let open = |n: &String| !pending.contains(n);
    Ok(TunSnapshot {
        supported: cfg!(windows) || installed,
        helper_installed: installed,
        status,
        networks: plan.networks.iter().map(Net::to_string).filter(open).collect(),
        names: names.domains.iter().filter(|n| open(n)).map(|n| shown_name(n)).collect(),
        skipped: plan.skipped.into_iter().chain(names.skipped).collect(),
        approving: tun.approving.load(Ordering::Relaxed),
        pending: pending.iter().map(|n| shown_name(n)).collect(),
    })
}

/// Installs or updates the helper; Windows asks for permission. Returns false
/// when the person said no.
#[tauri::command]
pub async fn install_tun_helper(app: AppHandle) -> Result<bool, String> {
    #[cfg(windows)]
    {
        // Its lists ask for the same rights, so one prompt does for both.
        let named = current_names(&app).domains;
        let ranges = plan(&app, &[], &[]).networks;
        // Empty the first time; an update keeps what is there.
        let approved = protunel_tun::win::account().and_then(|sid| protunel_tun::approval::list_of(&sid));
        let approved = approved.map(|list| protunel_tun::approval::Approved::load(&list)).unwrap_or_default();
        let ranges = approved.ranges(&ranges).1.iter().map(Net::to_string).collect::<Vec<_>>();
        let items: Vec<String> = ranges.into_iter().chain(approved.names(named).1).collect();
        let installed = install::install(&app, protunel_tun::approval::first_batch(&items)).await?;
        if installed {
            app.state::<Tun>().retry.notify_one();
        }
        announce(&app);
        Ok(installed)
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("unsupported".into())
    }
}

#[tauri::command]
pub fn retry_tun(app: AppHandle) {
    asked_for(&app);
    app.state::<Tun>().retry.notify_one();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::rules::{compile_all, RouterRule, RuleKind};
    use serde_json::json;
    use uuid::Uuid;

    fn rule(kind: RuleKind, pattern: &str, action: RuleAction, enabled: bool) -> RouterRule {
        RouterRule {
            id: Uuid::new_v4(),
            position: 0,
            enabled,
            kind,
            pattern: pattern.into(),
            port: Some(5432),
            action,
            target_tunnel_id: None,
            target_vpn_id: None,
        }
    }

    fn vpn(ready: bool, networks: &[&str]) -> VpnConnection {
        VpnConnection {
            id: Uuid::new_v4(),
            name: "Work".into(),
            plugin_id: "x".into(),
            config: json!({}),
            group: None,
            ready,
            dns_servers: vec![],
            networks: networks.iter().map(|n| n.to_string()).collect(),
            manual_on: false,
        }
    }

    #[test]
    fn only_ip_rules_that_lead_somewhere() {
        let (rules, errors) = compile_all(vec![
            rule(RuleKind::IpCidr, "10.1.0.0/16", RuleAction::Vpn, true),
            rule(RuleKind::IpCidr, "10.2.0.0/16", RuleAction::Tunnel, true),
            rule(RuleKind::IpCidr, "10.3.0.0/16", RuleAction::Direct, true),
            rule(RuleKind::IpCidr, "10.4.0.0/16", RuleAction::Block, true),
            rule(RuleKind::IpCidr, "10.5.0.0/16", RuleAction::Vpn, false),
            rule(RuleKind::IpCidr, "fd00::/8", RuleAction::Vpn, true),
            rule(RuleKind::HostWildcard, "*.corp", RuleAction::Vpn, true),
            rule(RuleKind::All, "", RuleAction::Tunnel, true),
        ]);
        assert!(errors.is_empty());
        let (v4, v6) = networks(&rules, &[vpn(true, &["172.18.2.0/24"]), vpn(false, &["172.19.0.0/16"])]);
        let v4: Vec<String> = v4.iter().map(Net::to_string).collect();
        assert_eq!(v4, ["10.1.0.0/16", "10.2.0.0/16", "172.18.2.0/24"]);
        assert_eq!(v6, [Skipped { network: "fd00::/8".into(), why: Why::Ipv6 }]);
    }

    #[test]
    fn simple_mode_serves_only_what_is_switched_on() {
        let (on, off) = (VpnConnection { manual_on: true, ..vpn(true, &["172.18.0.0/16"]) }, vpn(true, &["172.19.0.0/16"]));
        let to = |v: &VpnConnection, net| RouterRule { target_vpn_id: Some(v.id), ..rule(RuleKind::IpCidr, net, RuleAction::Vpn, true) };
        let (rules, _) = compile_all(vec![
            to(&on, "10.1.0.0/16"),
            to(&off, "10.2.0.0/16"),
            rule(RuleKind::IpCidr, "10.3.0.0/16", RuleAction::Tunnel, true),
        ]);
        for (tunnels, expected) in [(true, vec!["10.1.0.0/16", "10.3.0.0/16", "172.18.0.0/16"]), (false, vec!["10.1.0.0/16", "172.18.0.0/16"])] {
            let (rules, vpns) = switched(rules.clone(), vec![on.clone(), off.clone()], tunnels);
            assert_eq!(networks(&rules, &vpns).0.iter().map(Net::to_string).collect::<Vec<_>>(), expected);
        }
    }

    fn host_rule(position: i64, pattern: &str, action: RuleAction) -> RouterRule {
        RouterRule { position, port: None, ..rule(RuleKind::HostWildcard, pattern, action, true) }
    }

    fn set(hosts: &[&str]) -> BTreeSet<String> {
        hosts.iter().map(|h| h.to_string()).collect()
    }

    #[test]
    fn names_come_from_plain_host_rules() {
        let (rules, _) = compile_all(vec![
            host_rule(0, "*.Corp.example", RuleAction::Vpn),
            host_rule(1, "git.other.example", RuleAction::Tunnel),
            host_rule(2, "db-*.corp", RuleAction::Vpn),
            host_rule(3, "*.ads.example", RuleAction::Block),
            host_rule(4, "10.1.2.3", RuleAction::Vpn),
            rule(RuleKind::HostWildcard, "*.port.example", RuleAction::Vpn, true),
            RouterRule { enabled: false, ..host_rule(5, "*.off.example", RuleAction::Vpn) },
            RouterRule { kind: RuleKind::HostRegex, ..host_rule(6, "corp", RuleAction::Vpn) },
        ]);
        let found = names(&rules, &set(&[]), &set(&[]));
        assert_eq!(found, Names { domains: vec![".corp.example".into(), "git.other.example".into()], ..Names::default() });
    }

    #[test]
    fn the_way_in_never_leads_through_itself() {
        let (rules, _) = compile_all(vec![
            host_rule(0, "*.public.corp.example", RuleAction::Direct),
            host_rule(1, "*.corp.example", RuleAction::Vpn),
            host_rule(2, "*.lab.example", RuleAction::Tunnel),
            host_rule(3, "*.late.corp.example", RuleAction::Direct),
        ]);
        let found = names(
            &rules,
            &set(&["VPN.corp.example", "vpn.elsewhere.example", "10.0.0.1"]),
            &set(&["bastion.lab.example", "inner.corp.example"]),
        );
        // inner.corp.example is reached through the VPN, and the last rule never applies.
        assert_eq!(found.except, [".public.corp.example", "bastion.lab.example", "vpn.corp.example"]);
    }

    #[test]
    fn too_many_names_are_reported() {
        let (rules, _) = compile_all((0..=MAX_NAMES as i64).map(|i| host_rule(i, &format!("*.n{i}.example"), RuleAction::Vpn)).collect());
        let found = names(&rules, &set(&[]), &set(&[]));
        assert_eq!(found.domains.len(), MAX_NAMES);
        assert_eq!(found.skipped, [Skipped { network: format!("*.n{MAX_NAMES}.example"), why: Why::TooMany }]);
    }

    #[test]
    fn vpn_servers_are_found_in_any_settings() {
        let hosts = |v| server_hosts(&v).into_iter().collect::<Vec<_>>();
        assert_eq!(hosts(json!({"gateway": "vpn.example.com", "port": "443", "username": "alice"})), ["vpn.example.com"]);
        assert_eq!(
            hosts(json!({"remotes": [{"host": "10.0.0.1", "port": 1194}, {"host": "b.example.com"}], "cipher": "AES"})),
            ["10.0.0.1", "b.example.com"]
        );
        assert_eq!(hosts(json!({"Gateway": "https://vpn.example.com:8443/realm"})), ["vpn.example.com"]);
        assert!(hosts(json!({"gateway": "", "server": "fd00::1", "host": 5})).is_empty());
    }
}
