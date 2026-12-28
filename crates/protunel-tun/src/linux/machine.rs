//! The machine's own networks, and connecting past our card.

use std::ffi::CStr;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::os::fd::{AsRawFd, BorrowedFd};
use std::ptr::null_mut;

use super::resolv;
use crate::net::Net;
use crate::plan::Attached;
pub use crate::plan::Machine;
use crate::proto::CARD;

pub fn read() -> Result<Machine, String> {
    let mut machine = Machine { attached: attached().map_err(|e| format!("reading networks: {e}"))?, ..Machine::default() };
    machine.attached.sort_by_key(|a| (a.net, a.card.clone()));
    machine.attached.dedup();
    machine.dns = resolv::all()
        .iter()
        .filter_map(|s| match s {
            SocketAddr::V4(s) => Some(*s.ip()),
            SocketAddr::V6(_) => None,
        })
        .collect();
    machine.dns.sort();
    machine.dns.dedup();
    machine.gateways = gateways(&std::fs::read_to_string("/proc/net/route").map_err(|e| format!("reading routes: {e}"))?);
    Ok(machine)
}

/// Addresses are printed as numbers of this machine's byte order.
fn address(hex: &str) -> Option<Ipv4Addr> {
    u32::from_str_radix(hex, 16).ok().map(|n| Ipv4Addr::from(n.to_ne_bytes()))
}

/// The routers in use. `table` is /proc/net/route.
fn gateways(table: &str) -> Vec<Ipv4Addr> {
    let mut found: Vec<Ipv4Addr> = table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            address(f.get(2)?).filter(|ip| f[0] != CARD && !ip.is_unspecified())
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

fn attached() -> io::Result<Vec<Attached>> {
    let mut found = Vec::new();
    let mut first: *mut libc::ifaddrs = null_mut();
    // SAFETY: the list is only read, and freed once.
    unsafe {
        if libc::getifaddrs(&mut first) != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut next = first;
        while let Some(entry) = next.as_ref() {
            next = entry.ifa_next;
            let (Some(address), Some(mask)) = (ipv4(entry.ifa_addr), ipv4(entry.ifa_netmask)) else { continue };
            let card = CStr::from_ptr(entry.ifa_name).to_string_lossy().into_owned();
            if card != CARD && entry.ifa_flags & libc::IFF_UP as u32 != 0 {
                found.push(Attached { net: Net::new(address, u32::from(mask).leading_ones() as u8), card });
            }
        }
        libc::freeifaddrs(first);
    }
    Ok(found)
}

unsafe fn ipv4(address: *const libc::sockaddr) -> Option<Ipv4Addr> {
    let family = i32::from(address.as_ref()?.sa_family);
    // A mask may come without a family, and only IPv4 has one we ask for.
    (family == libc::AF_INET).then(|| u32::from_be((*address.cast::<libc::sockaddr_in>()).sin_addr.s_addr).into())
}

/// The card that would carry `ip` if ours had no routes: the longest match,
/// then the lowest metric. `table` is /proc/net/route.
fn card_around(table: &str, ip: Ipv4Addr) -> Option<String> {
    const REJECT: u32 = 0x200;
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (card, to, flags, metric, mask) = (*f.first()?, f.get(1)?, f.get(3)?, f.get(6)?, f.get(7)?);
            let net = Net::new(address(to)?, u32::from(address(mask)?).leading_ones() as u8);
            let rejected = u32::from_str_radix(flags, 16).ok()? & REJECT != 0;
            (card != CARD && !rejected && net.contains(ip)).then_some((net.prefix(), metric.parse::<u32>().ok()?, card))
        })
        .max_by_key(|(prefix, metric, _)| (*prefix, std::cmp::Reverse(*metric)))
        .map(|(_, _, card)| card.to_string())
}

/// Answers that come in on another card than the one our route names are
/// dropped. The kernel uses the higher of the two settings; 2 is the loose one.
fn strict(card: &str) -> bool {
    let read = |name: &str| {
        let path = format!("/proc/sys/net/ipv4/conf/{name}/rp_filter");
        std::fs::read_to_string(path).ok().and_then(|s| s.trim().parse::<u8>().ok()).unwrap_or(0)
    };
    read("all").max(read(card)) == 1
}

/// Makes a socket that is about to connect to `ip` go around our card.
pub fn go_around(socket: BorrowedFd, ip: Ipv4Addr) -> io::Result<()> {
    if ip.is_loopback() {
        return Ok(());
    }
    let table = std::fs::read_to_string("/proc/net/route")?;
    let card = card_around(&table, ip)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NetworkUnreachable, format!("no other route to {ip}")))?;
    if strict(&card) {
        return Err(io::Error::other(format!(
            "this computer drops the answers of {ip}: set net.ipv4.conf.{card}.rp_filter to 2"
        )));
    }
    // SAFETY: the name is valid for its length.
    let set = unsafe {
        libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_BINDTODEVICE, card.as_ptr().cast(), card.len() as u32)
    };
    if set != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_this_machine() {
        let loopback = Ipv4Addr::LOCALHOST;
        assert!(read().unwrap().attached.iter().any(|a| a.net.contains(loopback) && a.card == "lo"));
    }

    #[cfg(target_endian = "little")]
    #[test]
    fn the_best_other_route() {
        let table = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT\n\
            wlan0\t00000000\t0100A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
            eth0\t00000000\t0100A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
            protunel0\t0000000A\t00000000\t0001\t0\t0\t5000\t000000FF\t0\t0\t0\n\
            tun7\t0000010A\t00000000\t0001\t0\t0\t50\t0000FFFF\t0\t0\t0\n\
            *\t0000020A\t00000000\t0201\t0\t0\t0\t0000FFFF\t0\t0\t0\n";
        let around = |ip: &str| card_around(table, ip.parse().unwrap());
        assert_eq!(around("10.5.0.1").as_deref(), Some("eth0"));
        assert_eq!(around("10.1.2.3").as_deref(), Some("tun7"));
        assert_eq!(around("10.2.0.1").as_deref(), Some("eth0"));
        assert_eq!(card_around("Iface\n", Ipv4Addr::LOCALHOST), None);
        assert_eq!(gateways(table), ["192.168.0.1".parse::<Ipv4Addr>().unwrap()]);
    }
}
