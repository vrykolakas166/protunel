//! Networks that belong to connections (docs/one-switch.md): each SSH or VPN
//! connection lists what it leads to, and the narrowest match decides. Replaces
//! the ordered rules of `router::rules` in 1.0; `convert` carries those over.
//!
//! Nothing calls this yet: the screens that show it come next.
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::net::IpAddr;
use std::path::Path;
use std::str::FromStr;

use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::router::rules::{compile_all, CompiledRule, Matcher, RouterRule, RuleAction, RuleKind, Target};
use crate::settings::RouterConfig;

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
/// wins, then the earlier entry. Put what people wrote before what VPN servers
/// reported. `None`: nobody claims it, so it goes direct.
pub fn pick<'a>(entries: impl IntoIterator<Item = &'a Entry>, target: &Target) -> Option<&'a Entry> {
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
    // Hosts kept off the system proxy never reached the rules at all.
    let bypass: Vec<Network> = if config.set_system_proxy {
        config.bypass_list.split(';').filter_map(|p| plain_pattern(p).ok()).collect()
    } else {
        Vec::new()
    };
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
        let before = if bypass.iter().any(|n| n.closeness(&target).is_some()) {
            Outcome::Route(Route::Direct)
        } else {
            old_outcome(&compiled, &target, default, reported)
        };
        let after = pick(out.entries.iter().chain(reported), &target).map_or(Route::Direct, |e| e.route);
        if before != Outcome::Route(after) {
            out.changes.push(Change { host, before, after });
        }
    }
    out
}

fn convert_rule(rule: &RouterRule, known: &HashSet<Uuid>) -> Result<Entry, Reason> {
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

const KEEP_BACKUPS: usize = 2;

/// Copies the database and the settings to `backups/<name>/` before a
/// conversion, whole or not at all, and keeps the newest two. Passwords are not
/// in it: they stay in the system's vault.
pub fn back_up(data_dir: &Path, db: &crate::db::Db, name: &str) -> Result<std::path::PathBuf, String> {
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
    fn the_bypass_list_counts_only_with_the_system_proxy() {
        let (ssh, _, known) = ids();
        let rules = vec![rule(0, RuleKind::HostWildcard, "*.corp.example", Some(ssh))];
        let mut config = RouterConfig { bypass_list: "<local>; *.files.corp.example;10.*".into(), set_system_proxy: true, ..config() };
        let done = convert(rules.clone(), &config, &known, &[]);
        assert_eq!(done.entries, [entry("files.corp.example", Route::Direct), entry("corp.example", ssh)]);
        assert!(done.changes.is_empty(), "{:?}", done.changes);
        config.set_system_proxy = false;
        assert_eq!(convert(rules, &config, &known, &[]).entries.len(), 1);
    }

    #[test]
    fn a_narrow_reported_network_inside_a_wide_rule_shows_as_a_change() {
        let (ssh, vpn, known) = ids();
        let done = convert(vec![rule(0, RuleKind::IpCidr, "10.0.0.0/8", Some(ssh))], &config(), &known, &[entry("10.9.0.0/24", vpn)]);
        assert_eq!(done.changes.len(), 2);
        assert!(done.changes.iter().all(|c| c.after == vpn));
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
