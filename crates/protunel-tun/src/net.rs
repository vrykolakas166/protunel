//! IPv4 networks, and which of them may be routed into the card.

use std::fmt;
use std::net::Ipv4Addr;

pub const MAX_ROUTES: usize = 256;
pub const MIN_PREFIX: u8 = 8;

/// A network with no host bits set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Net {
    addr: u32,
    prefix: u8,
}

impl Net {
    /// Host bits are cleared.
    pub fn new(addr: Ipv4Addr, prefix: u8) -> Self {
        let prefix = prefix.min(32);
        Self { addr: u32::from(addr) & mask(prefix), prefix }
    }

    pub fn host(addr: Ipv4Addr) -> Self {
        Self::new(addr, 32)
    }

    pub fn addr(&self) -> Ipv4Addr {
        self.addr.into()
    }

    pub fn prefix(&self) -> u8 {
        self.prefix
    }

    /// `other` is this network or a part of it.
    pub fn covers(&self, other: &Net) -> bool {
        self.prefix <= other.prefix && other.addr & mask(self.prefix) == self.addr
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        self.covers(&Net::host(ip))
    }

    /// This network without `ip`: the fewest networks that hold everything else.
    pub fn without(&self, ip: Ipv4Addr) -> Vec<Net> {
        if !self.contains(ip) {
            return vec![*self];
        }
        // At each length, the half that `ip` is not in.
        (self.prefix + 1..=32)
            .map(|prefix| Net::new((u32::from(ip) ^ (1 << (32 - prefix))).into(), prefix))
            .collect()
    }
}

fn mask(prefix: u8) -> u32 {
    u32::MAX.checked_shl(32 - prefix as u32).unwrap_or(0)
}

impl fmt::Display for Net {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr(), self.prefix)
    }
}

/// Never ordinary unicast: this network, loopback, link-local, multicast and up.
fn reserved(net: &Net) -> bool {
    [([0, 0, 0, 0], 8), ([127, 0, 0, 0], 8), ([169, 254, 0, 0], 16), ([224, 0, 0, 0], 3)]
        .into_iter()
        .map(|(addr, prefix)| Net::new(addr.into(), prefix))
        .any(|r| r.covers(net) || net.covers(&r))
}

pub fn routable(net: &Net) -> bool {
    net.prefix >= MIN_PREFIX && !reserved(net)
}

/// The helper's check on a route it is sent. Strict: no host bits, no spaces.
pub fn parse(s: &str) -> Result<Net, String> {
    let bad = |why: &str| format!("{:?}: {why}", s.chars().take(40).collect::<String>());
    let (addr, prefix) = s.split_once('/').ok_or_else(|| bad("not a network"))?;
    let addr: Ipv4Addr = addr.parse().map_err(|_| bad("not an IPv4 address"))?;
    let prefix: u8 = prefix.parse().ok().filter(|p| *p <= 32).ok_or_else(|| bad("bad prefix"))?;
    let net = Net::new(addr, prefix);
    if net.addr() != addr {
        return Err(bad("has host bits set"));
    }
    if !routable(&net) {
        return Err(bad("may not be routed"));
    }
    Ok(net)
}

pub fn parse_all(routes: &[String]) -> Result<Vec<Net>, String> {
    if routes.len() > MAX_ROUTES {
        return Err(format!("more than {MAX_ROUTES} routes"));
    }
    let mut nets = routes.iter().map(|r| parse(r)).collect::<Result<Vec<_>, _>>()?;
    nets.sort();
    nets.dedup();
    Ok(nets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ordinary_networks() {
        for ok in ["10.0.0.0/8", "172.18.2.0/24", "198.51.100.7/32"] {
            assert_eq!(parse(ok).unwrap().to_string(), ok);
        }
        for bad in [
            "0.0.0.0/0", "0.0.0.0/8", "128.0.0.0/1", "126.0.0.0/7", "10.0.0.1/8", "127.0.0.0/8", "127.0.0.1/32",
            "169.254.1.0/24", "169.0.0.0/8", "224.0.0.0/8", "255.255.255.255/32", "10.0.0.0/33", "10.0.0.0/256",
            "10.0.0.0", "::1/128", "10.0.0.0/-1", " 10.0.0.0/8", "", "/", "a/b",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let many = vec!["10.0.0.0/8".to_string(); MAX_ROUTES + 1];
        assert!(parse_all(&many).is_err());
        assert_eq!(parse_all(&many[..2]).unwrap().len(), 1);
    }

    #[test]
    fn taking_an_address_out() {
        let net = parse("10.0.0.0/8").unwrap();
        for ip in ["10.0.0.0", "10.1.2.3", "10.255.255.255"] {
            let ip: Ipv4Addr = ip.parse().unwrap();
            let parts = net.without(ip);
            assert_eq!(parts.len(), 24);
            assert!(!parts.iter().any(|p| p.contains(ip)));
            let size: u64 = parts.iter().map(|p| 1u64 << (32 - p.prefix())).sum();
            assert_eq!(size, (1 << 24) - 1);
            assert!(parts.iter().all(|p| net.covers(p) && routable(p)));
            assert!(parts.iter().enumerate().all(|(i, a)| parts[i + 1..].iter().all(|b| !a.covers(b) && !b.covers(a))));
        }
        assert_eq!(net.without("11.0.0.1".parse().unwrap()), [net]);
        assert!(Net::host("10.0.0.1".parse().unwrap()).without("10.0.0.1".parse().unwrap()).is_empty());
    }
}
