//! This machine's networks, DNS servers and routes, and sockets that go around
//! the card.

use std::io;
use std::net::Ipv4Addr;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::NetworkManagement::Ndis::{IfOperStatusUp, NET_LUID_LH};
use windows_sys::Win32::Networking::WinSock::*;

use super::wide;
use crate::net::Net;
use crate::plan::Attached;
pub use crate::plan::Machine;
use crate::proto::CARD;

/// The networks, DNS servers and gateways of every working card but ours.
pub fn read() -> Result<Machine, String> {
    let mut size: u32 = 15_000;
    // u64 for the alignment the structures need.
    let mut buffer: Vec<u64>;
    loop {
        buffer = vec![0; size as usize / 8 + 1];
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
        match unsafe { GetAdaptersAddresses(AF_INET as u32, flags, null(), buffer.as_mut_ptr().cast(), &mut size) } {
            0 => break,
            ERROR_BUFFER_OVERFLOW => {}
            e => return Err(format!("reading network cards: error {e}")),
        }
    }
    let mut machine = Machine::default();
    // Safety: the call above filled `buffer` with this linked list; every
    // pointer followed is null or was set by it.
    unsafe {
        let mut next = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while let Some(card) = next.as_ref() {
            next = card.Next;
            let name = pwstr(card.FriendlyName);
            if card.OperStatus != IfOperStatusUp || name == CARD {
                continue;
            }
            let mut address = card.FirstUnicastAddress;
            while let Some(a) = address.as_ref() {
                address = a.Next;
                if let Some(ip) = ipv4(&a.Address) {
                    machine.attached.push(Attached { net: Net::new(ip, a.OnLinkPrefixLength), card: name.clone() });
                }
            }
            let mut server = card.FirstDnsServerAddress;
            while let Some(s) = server.as_ref() {
                server = s.Next;
                machine.dns.extend(ipv4(&s.Address));
            }
        }
    }
    machine.attached.sort_by_key(|a| (a.net, a.card.clone()));
    machine.dns.sort();
    machine.dns.dedup();
    let ours = card();
    let others = routes()?.into_iter().filter(|r| Some(r.luid) != ours);
    machine.gateways = others.map(|r| r.gateway).filter(|ip| !ip.is_unspecified()).collect();
    machine.gateways.sort();
    machine.gateways.dedup();
    Ok(machine)
}

unsafe fn pwstr(p: *const u16) -> String {
    let len = (0..).take_while(|i| *p.add(*i) != 0).count();
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

unsafe fn ipv4(address: &SOCKET_ADDRESS) -> Option<Ipv4Addr> {
    let sockaddr = address.lpSockaddr.as_ref()?;
    (sockaddr.sa_family == AF_INET).then(|| {
        let v4 = &*address.lpSockaddr.cast::<SOCKADDR_IN>();
        Ipv4Addr::from(u32::from_be(v4.sin_addr.S_un.S_addr))
    })
}

struct Route {
    net: Net,
    /// Unspecified for a network the card is on.
    gateway: Ipv4Addr,
    luid: u64,
    index: u32,
    metric: u32,
}

fn routes() -> Result<Vec<Route>, String> {
    let mut raw: *mut MIB_IPFORWARD_TABLE2 = null_mut();
    let e = unsafe { GetIpForwardTable2(AF_INET, &mut raw) };
    if e != 0 {
        return Err(format!("reading routes: error {e}"));
    }
    let rows = unsafe { std::slice::from_raw_parts((*raw).Table.as_ptr(), (*raw).NumEntries as usize) };
    let routes = rows
        .iter()
        .map(|r| unsafe {
            Route {
                net: Net::new(
                    u32::from_be(r.DestinationPrefix.Prefix.Ipv4.sin_addr.S_un.S_addr).into(),
                    r.DestinationPrefix.PrefixLength,
                ),
                gateway: u32::from_be(r.NextHop.Ipv4.sin_addr.S_un.S_addr).into(),
                luid: r.InterfaceLuid.Value,
                index: r.InterfaceIndex,
                metric: r.Metric.saturating_add(interface_metric(r.InterfaceLuid)),
            }
        })
        .collect();
    unsafe { FreeMibTable(raw.cast()) };
    Ok(routes)
}

fn interface_metric(luid: NET_LUID_LH) -> u32 {
    let mut row: MIB_IPINTERFACE_ROW = unsafe { std::mem::zeroed() };
    unsafe { InitializeIpInterfaceEntry(&mut row) };
    row.Family = AF_INET;
    row.InterfaceLuid = luid;
    if unsafe { GetIpInterfaceEntry(&mut row) } == 0 { row.Metric } else { 0 }
}

fn card() -> Option<u64> {
    let mut luid: NET_LUID_LH = unsafe { std::mem::zeroed() };
    let found = unsafe { ConvertInterfaceAliasToLuid(wide(CARD).as_ptr(), &mut luid) } == 0;
    found.then_some(unsafe { luid.Value })
}

/// The network card that would carry `ip` if ours had no routes: the longest
/// match, then the lowest metric, as Windows chooses.
fn interface_around(ip: Ipv4Addr) -> io::Result<u32> {
    let card = card();
    routes()
        .map_err(io::Error::other)?
        .into_iter()
        .filter(|r| Some(r.luid) != card && r.net.contains(ip))
        .max_by_key(|r| (r.net.prefix(), std::cmp::Reverse(r.metric)))
        .map(|r| r.index)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NetworkUnreachable, format!("no other route to {ip}")))
}

/// Makes a socket that is about to connect to `ip` go around our card.
pub fn go_around(socket: std::os::windows::io::RawSocket, ip: Ipv4Addr) -> io::Result<()> {
    // Network byte order: true of IPv4 only.
    let index = interface_around(ip)?.to_be();
    let value = (&raw const index).cast();
    if unsafe { setsockopt(socket as SOCKET, IPPROTO_IP, IP_UNICAST_IF, value, 4) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win_reads_this_machine() {
        let machine = read().unwrap();
        let loopback = "127.0.0.1".parse().unwrap();
        assert!(machine.attached.iter().any(|a| a.net.contains(loopback) && !a.card.is_empty()));
        assert!(interface_around(loopback).is_ok());
    }

    #[test]
    fn win_a_socket_that_goes_around_still_connects() {
        use std::os::windows::io::AsRawSocket;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            go_around(socket.as_raw_socket(), Ipv4Addr::LOCALHOST).unwrap();
            socket.connect(listener.local_addr().unwrap()).await.unwrap();
        });
    }
}
