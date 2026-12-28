//! The name servers this machine uses.

use std::ffi::CString;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6};
use std::os::unix::net::UnixStream;

use crate::proto::{CARD_ADDRESS, NAME_SERVER};

const FILE: &str = "/etc/resolv.conf";
/// systemd-resolved's list of the real servers, behind its own address.
const UPLINK: &str = "/run/systemd/resolve/resolv.conf";
const RESOLVED: &str = "/run/systemd/resolve/io.systemd.Resolve";
/// As many as the C library reads.
const MAX: usize = 3;

/// systemd-resolved is running, so programs ask it, one way or another.
pub fn resolved_runs() -> bool {
    UnixStream::connect(RESOLVED).is_ok()
}

/// The servers lookups end up at. Never our own: systemd-resolved lists the card's
/// with the others, and the forwarder would ask itself.
pub fn servers(resolved: bool) -> Vec<SocketAddr> {
    let text = std::fs::read_to_string(if resolved { UPLINK } else { FILE }).unwrap_or_default();
    parse(&text)
}

/// Every server named anywhere, for what must not lead to the card.
pub fn all() -> Vec<SocketAddr> {
    [FILE, UPLINK].iter().flat_map(|f| list(&std::fs::read_to_string(f).unwrap_or_default())).collect()
}

fn parse(text: &str) -> Vec<SocketAddr> {
    let mut found = list(text);
    found.truncate(MAX);
    found
}

fn list(text: &str) -> Vec<SocketAddr> {
    let mut found = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("nameserver") {
            continue;
        }
        if let Some(server) = words.next().and_then(address).filter(|s| !ours(s) && !found.contains(s)) {
            found.push(server);
        }
    }
    found
}

fn ours(server: &SocketAddr) -> bool {
    [CARD_ADDRESS, NAME_SERVER].iter().any(|ip| server.ip() == *ip)
}

fn address(text: &str) -> Option<SocketAddr> {
    if let Some((ip, card)) = text.split_once('%') {
        let ip: Ipv6Addr = ip.parse().ok()?;
        let card = CString::new(card).ok()?;
        // SAFETY: a NUL-terminated name.
        let index = unsafe { libc::if_nametoindex(card.as_ptr()) };
        return (index != 0).then(|| SocketAddrV6::new(ip, 53, 0, index).into());
    }
    text.parse::<IpAddr>().ok().map(|ip| (ip, 53).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_servers_and_nothing_else() {
        let text = "# nameserver 9.9.9.9\nsearch corp\nnameserver 192.168.1.1\nnameserver\t2001:db8::1 \n\
                    nameserver nonsense\nnameserver 192.168.1.1\nnameserver fe80::1%lo\nnameserver 1.1.1.1\n";
        let found: Vec<String> = parse(text).iter().map(|s| s.ip().to_string()).collect();
        assert_eq!(found, ["192.168.1.1", "2001:db8::1", "fe80::1"]);
        assert!(parse("nameserver fe80::1%no-such-card\n").is_empty());
    }

    #[test]
    fn the_card_is_no_server_and_takes_no_place() {
        let text = "nameserver 198.18.0.1\nnameserver 192.168.1.1\nnameserver 198.18.0.2\nnameserver 1.1.1.1\nnameserver 9.9.9.9\n";
        let found: Vec<String> = parse(text).iter().map(|s| s.ip().to_string()).collect();
        assert_eq!(found, ["192.168.1.1", "1.1.1.1", "9.9.9.9"]);
        assert!(parse("nameserver 198.18.0.1\n").is_empty());
    }
}
