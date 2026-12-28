//! Which networks go into the card, and which are left out and why. Pure.

use std::net::Ipv4Addr;

use serde::Serialize;

use crate::net::{routable, Net, MAX_ROUTES, MIN_PREFIX};

/// A network this machine is attached to, and the name of the card it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attached {
    pub net: Net,
    pub card: String,
}

/// What the machine's own connections need, our card left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Machine {
    pub attached: Vec<Attached>,
    pub dns: Vec<Ipv4Addr>,
    pub gateways: Vec<Ipv4Addr>,
}

impl Machine {
    /// Addresses that must never lead to the card. A gateway on an attached
    /// network is safe already: no route is as narrow as that network's own
    /// (`leave_attached`).
    pub fn keep_out(&self) -> Vec<Ipv4Addr> {
        let near = |ip: &Ipv4Addr| self.attached.iter().any(|a| a.net.contains(*ip));
        self.dns.iter().copied().chain(self.gateways.iter().copied().filter(|ip| !near(ip))).collect()
    }
}

/// Drops what lies inside an attached network. Also needed after addresses were
/// cut out: the pieces around one on such a network are narrower than its own
/// route, and would take the other machines there.
fn leave_attached(routes: &mut Vec<Net>, attached: &[Attached]) {
    routes.retain(|n| !attached.iter().any(|a| a.net.covers(n)));
}

/// The helper's own check, whatever it was asked for: what is left of `wanted`
/// without this machine's networks, name servers and gateways. Any program of
/// the person can ask the helper, and one that got a name server's address
/// could answer every lookup.
pub fn guard(wanted: &[Net], machine: &Machine) -> Result<Vec<Net>, String> {
    let mut left = wanted.to_vec();
    leave_attached(&mut left, &machine.attached);
    for ip in machine.keep_out() {
        left = left.iter().flat_map(|n| n.without(ip)).collect();
        leave_attached(&mut left, &machine.attached);
        // Networks inside each other leave the same pieces.
        left.sort();
        left.dedup();
        if left.len() > MAX_GUARDED {
            return Err("too many routes around this computer's own servers".into());
        }
    }
    Ok(left)
}

/// Far more than `MAX_ROUTES` networks that were already cut by `plan` need.
const MAX_GUARDED: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "reason")]
pub enum Why {
    /// It is (part of) a network this machine is attached to.
    #[serde(rename_all = "camelCase")]
    Attached { card: String },
    /// Wider than the card may take.
    TooWide,
    /// Loopback, link-local or multicast.
    Reserved,
    /// The helper takes no more routes.
    TooMany,
    /// Only IPv4 goes through the card.
    Ipv6,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skipped {
    pub network: String,
    #[serde(flatten)]
    pub why: Why,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// The networks as the rules name them, for people.
    pub networks: Vec<Net>,
    /// What the helper is asked for: `networks` with holes for `keep_out`.
    pub routes: Vec<Net>,
    pub skipped: Vec<Skipped>,
}

/// `keep_out` are addresses that must stay reachable without the card: VPN
/// servers, whose connections would loop, and this machine's DNS servers,
/// which speak UDP and the card carries only TCP.
pub fn plan(wanted: &[Net], attached: &[Attached], keep_out: &[Ipv4Addr]) -> Plan {
    let mut plan = Plan::default();
    let mut wanted = wanted.to_vec();
    wanted.sort_by_key(|n| (n.prefix(), n.addr()));
    wanted.dedup();
    for net in wanted {
        let why = if net.prefix() < MIN_PREFIX {
            Some(Why::TooWide)
        } else if !routable(&net) {
            Some(Why::Reserved)
        } else {
            attached.iter().find(|a| a.net.covers(&net)).map(|a| Why::Attached { card: a.card.clone() })
        };
        if let Some(why) = why {
            plan.skipped.push(Skipped { network: net.to_string(), why });
            continue;
        }
        // Sorted widest first, so whatever holds this one is already in.
        if plan.networks.iter().any(|n| n.covers(&net)) {
            continue;
        }
        let mut routes = vec![net];
        for ip in keep_out {
            routes = routes.iter().flat_map(|n| n.without(*ip)).collect();
        }
        leave_attached(&mut routes, attached);
        if plan.routes.len() + routes.len() > MAX_ROUTES {
            plan.skipped.push(Skipped { network: net.to_string(), why: Why::TooMany });
            continue;
        }
        plan.networks.push(net);
        plan.routes.extend(routes);
    }
    plan.routes.sort();
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Net {
        let (addr, prefix) = s.split_once('/').unwrap();
        Net::new(addr.parse().unwrap(), prefix.parse().unwrap())
    }
    fn nets(list: &[&str]) -> Vec<Net> {
        list.iter().map(|s| n(s)).collect()
    }
    fn on(card: &str, net: &str) -> Attached {
        Attached { net: n(net), card: card.into() }
    }

    #[test]
    fn overlaps_and_repeats_become_one_route() {
        let p = plan(&nets(&["10.86.1.0/24", "10.0.0.0/8", "172.18.2.0/24", "172.18.2.0/24"]), &[], &[]);
        assert_eq!(p.routes, nets(&["10.0.0.0/8", "172.18.2.0/24"]));
        assert_eq!(p.networks, p.routes);
        assert!(p.skipped.is_empty());
    }

    #[test]
    fn the_local_network_stays_local() {
        let attached = [on("Wi-Fi", "192.168.1.0/24"), on("vEthernet", "172.18.16.0/20")];
        // Equal to it and inside it are skipped. Wider is fine: the narrower
        // local route wins. A neighbour is fine too.
        let p = plan(&nets(&["192.168.1.0/24", "192.168.1.7/32", "172.18.0.0/16", "172.18.2.0/24"]), &attached, &[]);
        assert_eq!(p.routes, nets(&["172.18.0.0/16"]));
        let wifi = |net: &str| Skipped { network: net.into(), why: Why::Attached { card: "Wi-Fi".into() } };
        assert_eq!(p.skipped, [wifi("192.168.1.0/24"), wifi("192.168.1.7/32")]);
    }

    #[test]
    fn never_the_whole_internet_or_reserved() {
        let p = plan(&nets(&["0.0.0.0/0", "128.0.0.0/1", "127.0.0.0/8", "224.0.0.0/8"]), &[], &[]);
        assert!(p.routes.is_empty() && p.networks.is_empty());
        assert_eq!(p.skipped.iter().filter(|s| s.why == Why::TooWide).count(), 2);
        assert_eq!(p.skipped.iter().filter(|s| s.why == Why::Reserved).count(), 2);
    }

    #[test]
    fn servers_are_kept_out() {
        let keep: Vec<Ipv4Addr> = vec!["10.1.1.1".parse().unwrap(), "10.200.0.9".parse().unwrap(), "8.8.8.8".parse().unwrap()];
        let p = plan(&nets(&["10.0.0.0/8"]), &[], &keep);
        assert_eq!(p.networks, nets(&["10.0.0.0/8"]));
        assert!(keep.iter().all(|ip| !p.routes.iter().any(|r| r.contains(*ip))));
        assert!(p.routes.iter().any(|r| r.contains("10.1.1.2".parse().unwrap())));
        // The whole network is one kept-out address: nothing to route.
        let p = plan(&nets(&["10.1.1.1/32"]), &[], &keep);
        assert!(p.routes.is_empty());
    }

    #[test]
    fn the_helper_never_gives_away_a_name_server() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let machine = Machine {
            attached: vec![on("Wi-Fi", "192.168.1.0/24")],
            dns: vec![ip("192.168.1.1"), ip("10.0.0.53")],
            gateways: vec![ip("192.168.1.254"), ip("172.31.0.1")],
        };
        assert_eq!(machine.keep_out(), [ip("192.168.1.1"), ip("10.0.0.53"), ip("172.31.0.1")]);
        let asked = nets(&["192.168.1.1/32", "192.168.1.0/24", "192.168.1.128/25", "10.0.0.53/32", "10.0.0.0/8", "10.0.0.0/16", "172.31.0.0/24", "172.18.0.0/16"]);
        let got = guard(&asked, &machine).unwrap();
        for own in ["192.168.1.1", "192.168.1.200", "10.0.0.53", "172.31.0.1"] {
            assert!(!got.iter().any(|r| r.contains(ip(own))), "{own}");
        }
        for other in ["10.0.0.54", "10.200.0.1", "172.31.0.2", "172.18.1.1"] {
            assert!(got.iter().any(|r| r.contains(ip(other))), "{other}");
        }
        // What protunel planned for the same machine goes through as it is.
        let planned = plan(&asked, &machine.attached, &machine.keep_out()).routes;
        assert_eq!(guard(&planned, &machine).unwrap(), planned);
    }

    #[test]
    fn a_name_server_on_the_local_network_does_not_open_that_network() {
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        let machine = Machine {
            attached: vec![on("Wi-Fi", "192.168.1.0/24")],
            dns: vec![ip("192.168.1.1")],
            gateways: vec![ip("192.168.1.254")],
        };
        let asked = nets(&["192.168.0.0/16"]);
        let planned = plan(&asked, &machine.attached, &machine.keep_out()).routes;
        for routes in [&planned, &guard(&asked, &machine).unwrap()] {
            for near in ["192.168.1.1", "192.168.1.200", "192.168.1.254"] {
                assert!(!routes.iter().any(|r| r.contains(ip(near))), "{near}");
            }
            for far in ["192.168.0.1", "192.168.2.1", "192.168.200.1"] {
                assert!(routes.iter().any(|r| r.contains(ip(far))), "{far}");
            }
        }
        assert_eq!(guard(&planned, &machine).unwrap(), planned);
    }

    #[test]
    fn no_more_than_the_helper_takes() {
        let many: Vec<Net> = (0..=MAX_ROUTES as u32).map(|i| Net::new((0x0a00_0000 + i * 512).into(), 24)).collect();
        let p = plan(&many, &[], &[]);
        assert_eq!(p.routes.len(), MAX_ROUTES);
        assert_eq!(p.skipped.len(), 1);
        assert_eq!(p.skipped[0].why, Why::TooMany);
    }

    #[test]
    fn reasons_as_the_page_reads_them() {
        let s = Skipped { network: "10.0.0.0/8".into(), why: Why::Attached { card: "Wi-Fi".into() } };
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"network":"10.0.0.0/8","reason":"attached","card":"Wi-Fi"}"#);
    }
}
