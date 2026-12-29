//! Networks that belong to connections (docs/one-switch.md): each SSH or VPN
//! connection lists what it leads to, and the narrowest match decides. Replaces
//! the ordered rules people wrote before 0.15; `convert` carries those over.
//!
//! The router still runs on rules: `as_rules` writes the networks as an ordered
//! list, narrowest first, so matching, All apps and Simple mode have one engine.
//! `RouterConfig::networks` says which list counts. A person who only ever used
//! Simple mode keeps the old one.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::net::IpAddr;
use std::path::Path;
use std::str::FromStr;

use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use uuid::Uuid;

use crate::db::Db;
use crate::router::rules::{compile_all, CompiledRule, Matcher, RouterRule, RuleAction, RuleKind, Target};
use crate::settings::RouterConfig;
use crate::AppState;

/// A domain with everything under it, or an address range.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Network {
    Domain(String),
    Range(IpNet),
}

impl FromStr for Network {
    type Err = String;

    /// "corp.example", "*.corp.example", "10.20.0.0/16" or a single address.
    /// Bits below the prefix are cleared, so equal networks compare equal.
    fn from_str(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if let Ok(net) = text.parse::<IpNet>() {
            return Ok(Network::Range(net.trunc()));
        }
        if let Ok(ip) = text.parse::<IpAddr>() {
            return Ok(Network::Range(ip.into()));
        }
        let name = text.strip_prefix("*.").unwrap_or(text).trim_end_matches('.').to_ascii_lowercase();
        let label = |l: &str| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        };
        // A last label of digits only is a mistyped address, never a domain.
        let numeric = name.rsplit('.').next().is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()));
        if name.len() > 253 || numeric || !name.split('.').all(label) {
            return Err(format!("\"{text}\" is not a domain or an address range"));
        }
        Ok(Network::Domain(name))
    }
}

impl TryFrom<String> for Network {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<Network> for String {
    fn from(network: Network) -> String {
        network.to_string()
    }
}

impl fmt::Display for Network {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Network::Domain(name) => f.write_str(name),
            Network::Range(net) => net.fmt(f),
        }
    }
}

impl Network {
    /// How closely this names `target`; `None` when it does not hold it.
    fn closeness(&self, target: &Target) -> Option<usize> {
        match (self, target) {
            (Network::Range(net), Target::Ip(ip, _)) => net.contains(ip).then(|| net.prefix_len() as usize),
            (Network::Domain(name), Target::Domain(host, _)) => {
                let host = host.trim_end_matches('.').to_ascii_lowercase();
                let inside = host.strip_suffix(name.as_str()).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
                inside.then(|| name.split('.').count())
            }
            _ => None,
        }
    }

    /// Destinations that stand for this network when two rule sets are compared.
    fn samples(&self) -> Vec<Target> {
        match self {
            Network::Domain(name) => [name.clone(), format!("host.{name}")].map(|n| Target::Domain(n, 443)).into(),
            Network::Range(net) => {
                let mut ips = vec![net.network(), net.broadcast()];
                ips.dedup();
                ips.into_iter().map(|ip| Target::Ip(ip, 443)).collect()
            }
        }
    }
}

/// Where a network's connections go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "camelCase")]
pub enum Route {
    Tunnel(Uuid),
    Vpn(Uuid),
    Direct,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub network: Network,
    pub route: Route,
}

/// The narrowest network holding `target` decides; on a tie "always direct"
/// wins, then the earlier entry. `None`: nobody claims it. What VPN servers
/// reported about themselves counts only then.
fn pick<'a>(entries: impl IntoIterator<Item = &'a Entry>, target: &Target) -> Option<&'a Entry> {
    let mut best: Option<((usize, bool), &Entry)> = None;
    for entry in entries {
        let Some(closeness) = entry.network.closeness(target) else { continue };
        let rank = (closeness, entry.route == Route::Direct);
        if best.is_none_or(|(b, _)| rank > b) {
            best = Some((rank, entry));
        }
    }
    best.map(|(_, entry)| entry)
}

/// Why an old rule has no place in the new list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    Disabled,
    Regex,
    Wildcard,
    Port,
    Block,
    Everything,
    /// Its tunnel or VPN is gone.
    NoTarget,
    /// An earlier rule already claims the same network for something else.
    Taken,
    Invalid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dropped {
    pub rule: RouterRule,
    pub reason: Reason,
}

/// What an old rule list did with a destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Route(Route),
    Block,
}

/// A destination that takes another way after converting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub host: String,
    pub before: Outcome,
    pub after: Route,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversion {
    pub entries: Vec<Entry>,
    pub dropped: Vec<Dropped>,
    pub changes: Vec<Change>,
    /// Everything without a rule used to be blocked or sent somewhere.
    pub default_dropped: Option<Outcome>,
    /// Entries of the proxy's bypass list that are neither a domain nor a range.
    #[serde(default)]
    pub bypass_dropped: Vec<String>,
    /// VPNs reached by address range only. Names that only their own name
    /// servers know used to be looked up there for the range to match; now such a
    /// VPN needs its domains listed.
    pub needs_domains: Vec<Uuid>,
}

/// Turns the ordered rules into networks and says what is lost on the way.
/// `known` holds every existing tunnel and VPN; `reported` is what VPN servers
/// said about themselves.
pub fn convert(rules: Vec<RouterRule>, config: &RouterConfig, known: &HashSet<Uuid>, reported: &[Entry]) -> Conversion {
    let mut out = Conversion::default();
    let mut taken: HashMap<Network, Route> = HashMap::new();

    let mut rules = rules;
    rules.sort_by_key(|r| r.position);
    // Hosts kept off the system proxy never reached the rules, while it was on.
    let mut bypass: Vec<Network> = Vec::new();
    // Whatever the proxy's switch says now: the person wrote the list for when it
    // is on, and `/protunel.pac` always followed it. With it off, programs set to
    // the port by hand did reach the rules: `changes` below tells what moves.
    for pattern in config.bypass_list.split(';').map(str::trim).filter(|p| !p.is_empty() && *p != "<local>") {
        match plain_pattern(pattern) {
            Ok(network) => bypass.push(network),
            Err(_) => out.bypass_dropped.push(pattern.to_string()),
        }
    }
    for network in &bypass {
        if taken.insert(network.clone(), Route::Direct).is_none() {
            out.entries.push(Entry { network: network.clone(), route: Route::Direct });
        }
    }
    for rule in &rules {
        match convert_rule(rule, known) {
            Ok(entry) => match taken.get(&entry.network) {
                None => {
                    taken.insert(entry.network.clone(), entry.route);
                    out.entries.push(entry);
                }
                Some(route) if *route == entry.route => {}
                Some(_) => out.dropped.push(Dropped { rule: rule.clone(), reason: Reason::Taken }),
            },
            Err(reason) => out.dropped.push(Dropped { rule: rule.clone(), reason }),
        }
    }

    let default = match (config.default_action, config.default_tunnel_id) {
        (RuleAction::Block, _) => Outcome::Block,
        (RuleAction::Tunnel, Some(id)) if known.contains(&id) => Outcome::Route(Route::Tunnel(id)),
        _ => Outcome::Route(Route::Direct),
    };
    out.default_dropped = (default != Outcome::Route(Route::Direct)).then_some(default);

    if config.resolve_for_ip_rules {
        let named: HashSet<Route> =
            out.entries.iter().filter(|e| matches!(e.network, Network::Domain(_))).map(|e| e.route).collect();
        for entry in &out.entries {
            if let (Route::Vpn(id), Network::Range(_)) = (entry.route, &entry.network) {
                if !named.contains(&entry.route) && !out.needs_domains.contains(&id) {
                    out.needs_domains.push(id);
                }
            }
        }
    }

    let (compiled, _) = compile_all(rules);
    let mut seen = HashSet::new();
    for target in out.entries.iter().chain(reported).flat_map(|e| e.network.samples()) {
        let host = target.host_text();
        if !seen.insert(host.clone()) {
            continue;
        }
        let before = if config.set_system_proxy && bypass.iter().any(|n| n.closeness(&target).is_some()) {
            Outcome::Route(Route::Direct)
        } else {
            old_outcome(&compiled, &target, default, reported)
        };
        let after = pick(&out.entries, &target).or_else(|| pick(reported, &target)).map_or(Route::Direct, |e| e.route);
        if before != Outcome::Route(after) {
            out.changes.push(Change { host, before, after });
        }
    }
    out
}

fn convert_rule(rule: &RouterRule, known: &HashSet<Uuid>) -> Result<Entry, Reason> {
    let lost = match rule.action {
        RuleAction::Tunnel => rule.target_tunnel_id.is_none(),
        RuleAction::Vpn => rule.target_vpn_id.is_none(),
        _ => false,
    };
    // Deleting a connection also turned its rules off.
    if lost {
        return Err(Reason::NoTarget);
    }
    if !rule.enabled {
        return Err(Reason::Disabled);
    }
    if rule.port.is_some() {
        return Err(Reason::Port);
    }
    let there = |id: Option<Uuid>| id.filter(|id| known.contains(id)).ok_or(Reason::NoTarget);
    let route = match rule.action {
        RuleAction::Block => return Err(Reason::Block),
        RuleAction::Direct => Route::Direct,
        RuleAction::Tunnel => Route::Tunnel(there(rule.target_tunnel_id)?),
        RuleAction::Vpn => Route::Vpn(there(rule.target_vpn_id)?),
    };
    let network = match rule.kind {
        RuleKind::All => return Err(Reason::Everything),
        RuleKind::HostRegex => return Err(Reason::Regex),
        RuleKind::HostWildcard => plain_pattern(&rule.pattern)?,
        RuleKind::IpCidr => rule.pattern.trim().parse::<IpNet>().map(|n| Network::Range(n.trunc())).map_err(|_| Reason::Invalid)?,
    };
    match network {
        // The card takes no default route.
        Network::Range(net) if net.prefix_len() == 0 => Err(Reason::Everything),
        network => Ok(Entry { network, route }),
    }
}

/// `*.x` or a plain name. An exact name also gains what is under it.
fn plain_pattern(pattern: &str) -> Result<Network, Reason> {
    let pattern = pattern.trim();
    if pattern == "*" {
        return Err(Reason::Everything);
    }
    if pattern.strip_prefix("*.").unwrap_or(pattern).contains(['*', '?']) {
        return Err(Reason::Wildcard);
    }
    pattern.parse().map_err(|_| Reason::Invalid)
}

/// The first match, as `router::RouterState::evaluate` finds it, without DNS.
fn old_outcome(rules: &[CompiledRule], target: &Target, default: Outcome, reported: &[Entry]) -> Outcome {
    let host = target.host_text();
    let hit = rules.iter().filter(|c| c.rule.enabled && c.rule.port.is_none_or(|p| p == target.port())).find(|c| match &c.matcher {
        Matcher::All => true,
        Matcher::Host(re) => re.is_match(&host),
        Matcher::Cidr(net) => matches!(target, Target::Ip(ip, _) if net.contains(ip)),
    });
    let Some(hit) = hit else {
        return match pick(reported, target) {
            Some(entry) if default != Outcome::Block => Outcome::Route(entry.route),
            _ => default,
        };
    };
    match (hit.rule.action, hit.rule.target_tunnel_id, hit.rule.target_vpn_id) {
        (RuleAction::Tunnel, Some(id), _) => Outcome::Route(Route::Tunnel(id)),
        (RuleAction::Vpn, _, Some(id)) => Outcome::Route(Route::Vpn(id)),
        (RuleAction::Direct, ..) => Outcome::Route(Route::Direct),
        // A rule without its target refuses the connection.
        _ => Outcome::Block,
    }
}

/// The networks as rules, for the router: the first match decides there, so the
/// narrowest come first and "always direct" before others as narrow. Names before
/// ranges, or the router would look a name up only to test it against a range.
pub fn as_rules(entries: &[Entry]) -> Vec<RouterRule> {
    let mut ordered: Vec<&Entry> = entries.iter().collect();
    ordered.sort_by_key(|e| {
        let (range, closeness) = match &e.network {
            Network::Domain(name) => (false, name.split('.').count()),
            Network::Range(net) => (true, net.prefix_len() as usize),
        };
        (range, std::cmp::Reverse(closeness), e.route != Route::Direct)
    });
    ordered
        .into_iter()
        .enumerate()
        .map(|(i, entry)| {
            let (kind, pattern) = match &entry.network {
                Network::Domain(name) => (RuleKind::HostWildcard, format!("*.{name}")),
                Network::Range(net) => (RuleKind::IpCidr, net.to_string()),
            };
            let (action, target_tunnel_id, target_vpn_id) = match entry.route {
                Route::Tunnel(id) => (RuleAction::Tunnel, Some(id), None),
                Route::Vpn(id) => (RuleAction::Vpn, None, Some(id)),
                Route::Direct => (RuleAction::Direct, None, None),
            };
            RouterRule {
                id: Uuid::from_u128(i as u128 + 1),
                position: i as i64,
                enabled: true,
                kind,
                pattern,
                port: None,
                action,
                target_tunnel_id,
                target_vpn_id,
            }
        })
        .collect()
}

/// The rules the router runs on.
pub fn rules_in_use(db: &Db, config: &RouterConfig) -> rusqlite::Result<Vec<RouterRule>> {
    if config.networks { Ok(as_rules(&db.list_networks()?)) } else { db.list_router_rules() }
}

/// A network another connection already has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Taken {
    pub network: Network,
    pub route: Route,
}

/// What people type: a list of networks, each once. No default route: the card
/// takes none.
pub fn parse_list(texts: &[String]) -> Result<Vec<Network>, String> {
    let mut out: Vec<Network> = Vec::new();
    for text in texts.iter().filter(|t| !t.trim().is_empty()) {
        let network: Network = text.parse()?;
        if matches!(&network, Network::Range(net) if net.prefix_len() == 0) {
            return Err(format!("\"{}\" is every address; list the networks you need", text.trim()));
        }
        if !out.contains(&network) {
            out.push(network);
        }
    }
    Ok(out)
}

/// Which of `networks` belong to somebody other than `route`.
fn taken(entries: &[Entry], route: Option<Route>, networks: &[Network]) -> Vec<Taken> {
    entries
        .iter()
        .filter(|e| Some(e.route) != route && networks.contains(&e.network))
        .map(|e| Taken { network: e.network.clone(), route: e.route })
        .collect()
}

/// Makes `networks` the whole list of `route`, taking them from others.
fn assign(entries: Vec<Entry>, route: Route, networks: Vec<Network>) -> Vec<Entry> {
    let mut out: Vec<Entry> = entries.into_iter().filter(|e| e.route != route && !networks.contains(&e.network)).collect();
    out.extend(networks.into_iter().map(|network| Entry { network, route }));
    out
}

const REPORT_FILE: &str = "conversion.json";

/// Why the last conversion could not be done; the old rules stay in use.
#[derive(Default)]
pub struct Trouble(std::sync::Mutex<Option<String>>);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkState {
    pub entries: Vec<Entry>,
    /// What the last conversion did, until the person has read it.
    pub report: Option<Conversion>,
    pub error: Option<String>,
}

fn known_ids(db: &Db) -> Result<HashSet<Uuid>, String> {
    let tunnels = db.list().map_err(|e| e.to_string())?.into_iter().map(|t| t.id);
    let vpns = db.list_vpns().map_err(|e| e.to_string())?.into_iter().map(|v| v.id);
    Ok(tunnels.chain(vpns).collect())
}

/// Turns `rules` into the list in use, and leaves a report when there is
/// anything to tell. `config` is the one the rules were written for; `first`: the
/// person's own rules, not an import's.
pub fn take_over(data_dir: &Path, db: &Db, rules: Vec<RouterRule>, config: &RouterConfig, first: bool) -> Result<Conversion, String> {
    let reported: Vec<Entry> = db
        .list_vpns()
        .map_err(|e| e.to_string())?
        .iter()
        .filter(|v| v.ready)
        .flat_map(|v| v.networks.iter().filter_map(|n| Some(Entry { network: n.parse().ok()?, route: Route::Vpn(v.id) })))
        .collect();
    let done = convert(rules, config, &known_ids(db)?, &reported);
    db.replace_networks(&done.entries).map_err(|e| e.to_string())?;
    let path = data_dir.join(REPORT_FILE);
    let silent = (done.entries.is_empty() || !first)
        && done.dropped.is_empty()
        && done.changes.is_empty()
        && done.default_dropped.is_none()
        && done.bypass_dropped.is_empty()
        && done.needs_domains.is_empty();
    if silent {
        let _ = std::fs::remove_file(&path);
    } else {
        let json = serde_json::to_vec_pretty(&done).map_err(|e| e.to_string())?;
        crate::settings::write_atomic(&path, &json).map_err(|e| e.to_string())?;
    }
    Ok(done)
}

/// Full mode's first start on networks: backup first, then the list, and only
/// then the flag, so an interrupted run starts over.
pub fn adopt(data_dir: &Path, db: &Db, store: &crate::settings::RouterStore) -> Result<(), String> {
    let config = store.get();
    let rules = db.list_router_rules().map_err(|e| e.to_string())?;
    if !rules.is_empty() || config != RouterConfig::default() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        back_up(data_dir, db, &format!("{}-{stamp}", env!("CARGO_PKG_VERSION")))?;
    }
    // Older versions saved the proxy as on where there is none, or it came with an import.
    let written_for = RouterConfig { set_system_proxy: cfg!(windows) && config.set_system_proxy, ..config.clone() };
    take_over(data_dir, db, rules, &written_for, true)?;
    store.update(config.on_networks())?;
    for old in ["capture.json", "capture_tracking.json"] {
        let _ = std::fs::remove_file(data_dir.join(old));
    }
    Ok(())
}

/// `adopt` for the running app: Full mode only, once.
pub fn adopt_in(app: &AppHandle) {
    let state = app.state::<AppState>();
    // Not before the person has picked a mode: Simple mode keeps the old rules.
    if state.settings.get().ui_mode.as_deref() != Some("full") || state.router.config().networks {
        return;
    }
    let Ok(dir) = app.path().app_data_dir() else { return };
    let result = adopt(&dir, &state.db, &state.router.store);
    if let Err(e) = &result {
        log::error!("networks: {e}");
    }
    *app.state::<Trouble>().0.lock().unwrap() = result.err();
    changed(app);
}

/// Tells every page to look again.
pub fn changed(app: &AppHandle) {
    let _ = app.emit(crate::events::NETWORKS_CHANGED_EVENT, ());
}

#[tauri::command]
pub fn network_state(app: AppHandle, state: State<'_, AppState>) -> Result<NetworkState, String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    Ok(NetworkState {
        entries: state.db.list_networks().map_err(|e| e.to_string())?,
        report: std::fs::read(dir.join(REPORT_FILE)).ok().and_then(|json| serde_json::from_slice(&json).ok()),
        error: app.state::<Trouble>().0.lock().unwrap().clone(),
    })
}

#[tauri::command]
pub fn dismiss_conversion(app: AppHandle) -> Result<(), String> {
    let dir = app.path().app_data_dir().map_err(|e| e.to_string())?;
    match std::fs::remove_file(dir.join(REPORT_FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
        _ => {}
    }
    changed(&app);
    Ok(())
}

/// Until the old rules are converted the router runs on them: networks saved now
/// would do nothing, and the conversion would replace them.
fn may_change(state: &AppState, entries: &[Entry], route: Option<Route>, networks: &[Network]) -> Result<(), String> {
    let own: Vec<&Network> = entries.iter().filter(|e| Some(e.route) == route).map(|e| &e.network).collect();
    let same = own.len() == networks.len() && own.iter().all(|n| networks.contains(n));
    if same || state.router.config().networks {
        return Ok(());
    }
    Err("the old router rules are not converted yet, so networks cannot be changed; restart protunel to try again".into())
}

/// Checks a list before it is saved: an error for what is not a network, and the
/// ones that would be taken from another connection. No `route`: a new one.
#[tauri::command]
pub fn check_networks(state: State<'_, AppState>, route: Option<Route>, networks: Vec<String>) -> Result<Vec<Taken>, String> {
    let networks = parse_list(&networks)?;
    let entries = state.db.list_networks().map_err(|e| e.to_string())?;
    // Before the rest of the connection is saved.
    may_change(&state, &entries, route, &networks)?;
    Ok(taken(&entries, route, &networks))
}

/// Replaces what `route` leads to. Networks another connection has move here:
/// ask first, with `check_networks`.
#[tauri::command]
pub async fn set_networks(app: AppHandle, state: State<'_, AppState>, route: Route, networks: Vec<String>) -> Result<(), String> {
    let networks = parse_list(&networks)?;
    if let Route::Tunnel(id) | Route::Vpn(id) = route {
        if !known_ids(&state.db)?.contains(&id) {
            return Err("this connection no longer exists".into());
        }
    }
    let before = state.db.list_networks().map_err(|e| e.to_string())?;
    may_change(&state, &before, Some(route), &networks)?;
    let after = assign(before.clone(), route, networks);
    if after != before {
        state.db.replace_networks(&after).map_err(|e| e.to_string())?;
        changed(&app);
        crate::router::apply_change(&app, false).await?;
        crate::tun::networks_saved(&app);
    }
    Ok(())
}

const KEEP_BACKUPS: usize = 2;

/// Copies the database and the settings to `backups/<name>/` before a
/// conversion, whole or not at all, and keeps the newest two. Passwords are not
/// in it: they stay in the system's vault.
pub fn back_up(data_dir: &Path, db: &Db, name: &str) -> Result<std::path::PathBuf, String> {
    let root = data_dir.join("backups");
    let (target, partial) = (root.join(name), root.join(format!("{name}.partial")));
    if target.exists() {
        return Ok(target);
    }
    let _ = std::fs::remove_dir_all(&partial);
    std::fs::create_dir_all(&partial).map_err(|e| e.to_string())?;
    db.copy_to(&partial.join("protunel.db")).map_err(|e| e.to_string())?;
    for file in ["router.json", "settings.json"] {
        match std::fs::copy(data_dir.join(file), partial.join(file)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("copying {file}: {e}")),
            _ => {}
        }
    }
    std::fs::rename(&partial, &target).map_err(|e| e.to_string())?;

    let mut kept: Vec<_> = std::fs::read_dir(&root)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|e| e.path() != target && e.path().extension().is_none_or(|x| x != "partial"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    kept.sort();
    for (_, old) in kept.iter().rev().skip(KEEP_BACKUPS - 1) {
        let _ = std::fs::remove_dir_all(old);
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(position: i64, kind: RuleKind, pattern: &str, route: Option<Route>) -> RouterRule {
        let (action, tunnel, vpn) = match route {
            None => (RuleAction::Block, None, None),
            Some(Route::Direct) => (RuleAction::Direct, None, None),
            Some(Route::Tunnel(id)) => (RuleAction::Tunnel, Some(id), None),
            Some(Route::Vpn(id)) => (RuleAction::Vpn, None, Some(id)),
        };
        RouterRule {
            id: Uuid::new_v4(), position, enabled: true, kind, pattern: pattern.into(), port: None, action,
            target_tunnel_id: tunnel, target_vpn_id: vpn,
        }
    }

    fn entry(network: &str, route: Route) -> Entry {
        Entry { network: network.parse().unwrap(), route }
    }

    fn ids() -> (Route, Route, HashSet<Uuid>) {
        let (t, v) = (Uuid::new_v4(), Uuid::new_v4());
        (Route::Tunnel(t), Route::Vpn(v), [t, v].into())
    }

    fn config() -> RouterConfig {
        RouterConfig { bypass_list: String::new(), resolve_for_ip_rules: false, ..RouterConfig::default() }
    }

    fn route_of(entries: &[Entry], host: &str) -> Option<Route> {
        pick(entries, &Target::from_host(host, 443)).map(|e| e.route)
    }

    #[test]
    fn networks_are_read_and_normalized() {
        for (text, clean) in [
            ("*.Corp.Example", "corp.example"), ("corp.example.", "corp.example"), (" 10.20.3.4/16 ", "10.20.0.0/16"),
            ("10.1.2.3", "10.1.2.3/32"), ("fd00::1/8", "fd00::/8"), ("intranet", "intranet"), ("_x.corp", "_x.corp"),
        ] {
            assert_eq!(text.parse::<Network>().unwrap().to_string(), clean, "{text}");
        }
        for bad in ["", "*", "*.", "a..b", "db-*.corp", "10.0.0.0/99", "10.0.0", "10.0.0.256", "http://a.b", "-a.b", "a b"] {
            assert!(bad.parse::<Network>().is_err(), "{bad}");
        }
    }

    #[test]
    fn narrowest_network_wins_and_direct_wins_a_tie() {
        let (ssh, vpn, _) = ids();
        let entries = [
            entry("corp.example", vpn), entry("git.corp.example", ssh), entry("10.20.0.0/16", vpn),
            entry("10.20.5.0/24", ssh), entry("10.20.5.0/24", Route::Direct),
        ];
        assert_eq!(route_of(&entries, "corp.example"), Some(vpn));
        assert_eq!(route_of(&entries, "A.GIT.corp.example."), Some(ssh));
        assert_eq!(route_of(&entries, "notcorp.example"), None);
        assert_eq!(route_of(&entries, "10.20.9.9"), Some(vpn));
        assert_eq!(route_of(&entries, "10.20.5.1"), Some(Route::Direct));
        assert_eq!(route_of(&entries, "8.8.8.8"), None);
    }

    #[test]
    fn written_networks_come_before_reported_ones() {
        let (ssh, vpn, _) = ids();
        assert_eq!(route_of(&[entry("10.0.0.0/24", ssh), entry("10.0.0.0/24", vpn)], "10.0.0.1"), Some(ssh));
    }

    #[test]
    fn plain_rules_convert_without_changing_anything() {
        let (ssh, vpn, known) = ids();
        let done = convert(vec![
            rule(0, RuleKind::IpCidr, "10.20.5.0/24", Some(ssh)),
            rule(1, RuleKind::IpCidr, "10.20.0.0/16", Some(vpn)),
            rule(2, RuleKind::HostWildcard, "*.corp.example", Some(vpn)),
            rule(3, RuleKind::HostWildcard, "*.public.example", Some(Route::Direct)),
        ], &config(), &known, &[]);
        assert_eq!(done.entries.len(), 4);
        assert!(done.dropped.is_empty() && done.changes.is_empty() && done.default_dropped.is_none(), "{done:?}");
    }

    #[test]
    fn what_cannot_convert_is_listed_with_its_reason() {
        let (ssh, _, known) = ids();
        let mut off = rule(0, RuleKind::HostWildcard, "*.off.example", Some(ssh));
        off.enabled = false;
        let mut port = rule(1, RuleKind::HostWildcard, "*.port.example", Some(ssh));
        port.port = Some(22);
        let done = convert(vec![
            off, port,
            rule(2, RuleKind::HostRegex, r"^db\d+\.", Some(ssh)),
            rule(3, RuleKind::HostWildcard, "db-*.corp", Some(ssh)),
            rule(4, RuleKind::HostWildcard, "*.ads.example", None),
            rule(5, RuleKind::HostWildcard, "*.gone.example", Some(Route::Vpn(Uuid::new_v4()))),
            rule(6, RuleKind::IpCidr, "0.0.0.0/0", Some(ssh)),
            rule(7, RuleKind::All, "", Some(ssh)),
        ], &config(), &known, &[]);
        assert!(done.entries.is_empty());
        let reasons: Vec<_> = done.dropped.iter().map(|d| d.reason).collect();
        assert_eq!(reasons, [Reason::Disabled, Reason::Port, Reason::Regex, Reason::Wildcard, Reason::Block,
            Reason::NoTarget, Reason::Everything, Reason::Everything]);
    }

    #[test]
    fn a_wide_rule_above_a_narrow_one_shows_as_a_change() {
        let (ssh, vpn, known) = ids();
        let done = convert(vec![
            rule(0, RuleKind::IpCidr, "10.0.0.0/8", Some(vpn)),
            rule(1, RuleKind::IpCidr, "10.20.0.0/16", Some(ssh)),
        ], &config(), &known, &[]);
        assert_eq!(done.changes, ["10.20.0.0", "10.20.255.255"].map(|host| Change {
            host: host.into(), before: Outcome::Route(vpn), after: ssh,
        }));
    }

    #[test]
    fn a_dropped_block_inside_a_network_shows_as_a_change() {
        let (ssh, _, known) = ids();
        let done = convert(vec![
            rule(0, RuleKind::HostRegex, r"^host\.", None),
            rule(1, RuleKind::HostWildcard, "*.corp.example", Some(ssh)),
        ], &config(), &known, &[]);
        assert_eq!(done.changes, [Change { host: "host.corp.example".into(), before: Outcome::Block, after: ssh }]);
    }

    #[test]
    fn the_first_of_two_equal_networks_stays() {
        let (ssh, vpn, known) = ids();
        let done = convert(vec![
            rule(1, RuleKind::HostWildcard, "corp.example", Some(vpn)),
            rule(0, RuleKind::HostWildcard, "*.corp.example", Some(ssh)),
            rule(2, RuleKind::HostWildcard, "*.CORP.example", Some(ssh)),
        ], &config(), &known, &[]);
        assert_eq!(done.entries, [entry("corp.example", ssh)]);
        assert_eq!(done.dropped.iter().map(|d| d.reason).collect::<Vec<_>>(), [Reason::Taken]);
        assert!(done.changes.is_empty());
    }

    #[test]
    fn default_action_and_vpn_dns_are_reported() {
        let (ssh, vpn, known) = ids();
        let Route::Tunnel(tunnel) = ssh else { unreachable!() };
        let Route::Vpn(vpn_id) = vpn else { unreachable!() };
        let config = RouterConfig {
            default_action: RuleAction::Tunnel, default_tunnel_id: Some(tunnel), resolve_for_ip_rules: true, ..config()
        };
        let range = rule(0, RuleKind::IpCidr, "10.20.0.0/16", Some(vpn));
        let done = convert(vec![range.clone()], &config, &known, &[]);
        assert_eq!(done.default_dropped, Some(Outcome::Route(ssh)));
        assert_eq!(done.needs_domains, [vpn_id]);
        let done = convert(vec![range, rule(1, RuleKind::HostWildcard, "*.corp.example", Some(vpn))], &config, &known, &[]);
        assert!(done.needs_domains.is_empty());
    }

    #[test]
    fn the_bypass_list_counts_with_the_system_proxy_on_or_off() {
        let (ssh, _, known) = ids();
        let rules = vec![rule(0, RuleKind::HostWildcard, "*.corp.example", Some(ssh))];
        let mut config = RouterConfig { bypass_list: "<local>; *.files.corp.example;10.*".into(), set_system_proxy: true, ..config() };
        let done = convert(rules.clone(), &config, &known, &[]);
        assert_eq!(done.entries, [entry("files.corp.example", Route::Direct), entry("corp.example", ssh)]);
        assert!(done.changes.is_empty(), "{:?}", done.changes);
        assert_eq!(done.bypass_dropped, ["10.*"]);
        config.set_system_proxy = false;
        let off = convert(rules, &config, &known, &[]);
        assert_eq!((off.entries, off.bypass_dropped), (done.entries, done.bypass_dropped));
        // Those used to follow the rules, so the report says they no longer do.
        assert!(!off.changes.is_empty());
        assert!(off.changes.iter().all(|c| c.host.ends_with("files.corp.example")
            && c.before == Outcome::Route(ssh) && c.after == Route::Direct), "{:?}", off.changes);
    }

    #[tokio::test]
    async fn rules_written_from_networks_decide_as_the_narrowest_network() {
        let (t, v, known) = ids();
        let entries = vec![
            entry("10.0.0.0/8", t),
            entry("10.20.0.0/16", v),
            entry("10.20.5.0/24", Route::Direct),
            entry("corp.example", v),
            entry("git.corp.example", t),
            entry("files.git.corp.example", Route::Direct),
        ];
        let rules = as_rules(&entries);
        let (compiled, errors) = compile_all(rules.clone());
        assert!(errors.is_empty());
        for (host, expected) in [
            ("10.1.1.1", t), ("10.20.1.1", v), ("10.20.5.9", Route::Direct), ("192.168.1.1", Route::Direct),
            ("corp.example", v), ("a.b.corp.example", v), ("git.corp.example", t), ("x.git.corp.example", t),
            ("files.git.corp.example", Route::Direct), ("example.org", Route::Direct),
        ] {
            let target = host.parse().map(|ip| Target::Ip(ip, 443)).unwrap_or_else(|_| Target::Domain(host.into(), 443));
            assert_eq!(pick(&entries, &target).map_or(Route::Direct, |e| e.route), expected, "{host}");
            assert_eq!(old_outcome(&compiled, &target, Outcome::Route(Route::Direct), &[]), Outcome::Route(expected), "{host}");
        }
        // An export is written as rules and read back through `convert`.
        let back = convert(rules, &RouterConfig::default(), &known, &[]);
        assert!(back.dropped.is_empty() && back.changes.is_empty());
        assert_eq!(back.entries.len(), entries.len());
        assert!(entries.iter().all(|e| back.entries.contains(e)));
    }

    #[test]
    fn a_network_moves_only_from_the_one_who_has_it() {
        let (t, v, _) = ids();
        let entries = vec![entry("10.0.0.0/8", t), entry("a.example", v)];
        let list = parse_list(&["10.1.2.3/8".into(), " ".into(), "*.b.example".into(), "b.example".into()]).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(taken(&entries, Some(v), &list), [Taken { network: "10.0.0.0/8".parse().unwrap(), route: t }]);
        assert!(taken(&entries, Some(t), &list).is_empty() && taken(&entries, None, &list).len() == 1);
        assert_eq!(assign(entries, v, list), [entry("10.0.0.0/8", v), entry("b.example", v)]);
        assert!(parse_list(&["0.0.0.0/0".into()]).is_err() && parse_list(&["corp example".into()]).is_err());
    }

    #[test]
    fn the_first_start_converts_once_and_keeps_a_copy() {
        let dir = std::env::temp_dir().join(format!("protunel-adopt-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("capture.json"), "[]").unwrap();
        let db = Db::open(&dir.join("protunel.db")).unwrap();
        let store = crate::settings::RouterStore::load(dir.join("router.json"));
        store.update(RouterConfig { default_action: RuleAction::Block, bypass_list: "<local>;10.*".into(), set_system_proxy: true, ..config() }).unwrap();
        db.insert_router_rule(&rule(0, RuleKind::HostWildcard, "*.corp.example", Some(Route::Direct))).unwrap();
        db.insert_router_rule(&rule(1, RuleKind::HostRegex, "^db", None)).unwrap();

        adopt(&dir, &db, &store).unwrap();
        let after = store.get();
        assert!(after.networks && after.default_action == RuleAction::Direct && after.bypass_list == "<local>");
        assert_eq!(rules_in_use(&db, &after).unwrap().len(), 1);
        assert_eq!(db.list_router_rules().unwrap().len(), 2, "the old rules stay for going back");
        let report: Conversion = serde_json::from_slice(&std::fs::read(dir.join(REPORT_FILE)).unwrap()).unwrap();
        assert_eq!((report.dropped.len(), report.default_dropped), (1, Some(Outcome::Block)));
        assert_eq!(report.bypass_dropped, ["10.*"]);
        assert!(after.resolve_for_ip_rules, "nothing is left to turn it on with");
        let backup = std::fs::read_dir(dir.join("backups")).unwrap().next().unwrap().unwrap().path();
        assert!(backup.join("protunel.db").exists() && backup.join("router.json").exists());
        assert!(!dir.join("capture.json").exists());
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_written_network_beats_a_narrower_reported_one() {
        let (ssh, vpn, known) = ids();
        let done = convert(vec![rule(0, RuleKind::IpCidr, "10.0.0.0/8", Some(ssh))], &config(), &known, &[entry("10.9.0.0/24", vpn)]);
        // As the old rules did, so nothing changes.
        assert!(done.changes.is_empty());
    }

    #[test]
    fn a_backup_holds_the_data_and_only_two_are_kept() {
        let dir = std::env::temp_dir().join(format!("protunel-backup-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open(&dir.join("protunel.db")).unwrap();
        db.replace_networks(&[entry("corp.example", Route::Direct)]).unwrap();
        std::fs::write(dir.join("router.json"), "{}").unwrap();
        for name in ["a", "b", "c"] {
            back_up(&dir, &db, name).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        let mut names: Vec<_> = std::fs::read_dir(dir.join("backups")).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["b", "c"]);
        let copy = crate::db::Db::open(&dir.join("backups/c/protunel.db")).unwrap();
        assert_eq!(copy.list_networks().unwrap(), [entry("corp.example", Route::Direct)]);
        assert!(dir.join("backups/c/router.json").exists() && !dir.join("backups/c/settings.json").exists());
        drop((db, copy));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Counts only, never names or addresses. `PROTUNEL_DATA=<copy of the data
    /// folder> cargo test --lib real_rules -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_rules() {
        let dir = std::path::PathBuf::from(std::env::var("PROTUNEL_DATA").unwrap());
        let db = crate::db::Db::open(&dir.join("protunel.db")).unwrap();
        let config: RouterConfig = serde_json::from_slice(&std::fs::read(dir.join("router.json")).unwrap()).unwrap();
        let vpns = db.list_vpns().unwrap();
        let known = db.list().unwrap().iter().map(|t| t.id).chain(vpns.iter().map(|v| v.id)).collect();
        let reported: Vec<Entry> = vpns.iter().flat_map(|v| v.networks.iter().filter_map(|n| Some(Entry { network: n.parse().ok()?, route: Route::Vpn(v.id) }))).collect();
        let rules = db.list_router_rules().unwrap();
        let total = rules.len();
        let done = convert(rules, &config, &known, &reported);
        println!("rules {total}, networks {}, dropped {:?}, changes {}, default {}, VPNs needing domains {}",
            done.entries.len(), done.dropped.iter().map(|d| d.reason).collect::<Vec<_>>(), done.changes.len(),
            done.default_dropped.is_some(), done.needs_domains.len());
    }
}
