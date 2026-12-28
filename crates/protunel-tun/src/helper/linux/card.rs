//! The card and its routes. The card lives as long as somebody holds its
//! descriptor, which is the engine; its routes go with it.

use std::ffi::CString;
use std::io;
use std::mem::zeroed;
use std::net::Ipv4Addr;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use protunel_tun::linux::machine;
use protunel_tun::net::Net;
use protunel_tun::plan::guard;
use protunel_tun::proto::{CARD, CARD_ADDRESS, MTU, NAME_SERVER, PLACEHOLDERS};

use super::netlink::{Batch, Netlink};

const TUNSETIFF: libc::c_ulong = 0x4004_54ca;
/// The engine reads and writes with offload headers.
const FLAGS: i32 = libc::IFF_TUN | libc::IFF_NO_PI | libc::IFF_VNET_HDR | libc::IFF_TUN_EXCL;
/// High, so a route that another program has to the same network stays first.
const METRIC: u32 = 5000;

pub struct Card {
    netlink: Netlink,
    index: u32,
    /// As asked for; `routes` is what `guard` left of it.
    wanted: Vec<Net>,
    routes: Vec<Net>,
}

impl Card {
    /// The card with its address, and the descriptor for the engine.
    pub fn open() -> Result<(Self, OwnedFd), String> {
        let path = c"/dev/net/tun";
        // SAFETY: a new descriptor that nothing else owns.
        let tun = unsafe {
            let fd = libc::open(path.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC | libc::O_NONBLOCK);
            if fd < 0 {
                return Err(format!("/dev/net/tun: {}", io::Error::last_os_error()));
            }
            OwnedFd::from_raw_fd(fd)
        };
        let mut request = request();
        request.ifr_ifru.ifru_flags = FLAGS as i16;
        control(&tun, TUNSETIFF, &mut request).map_err(|e| match e.raw_os_error() {
            Some(libc::EBUSY | libc::EEXIST) => format!("another protunel on this computer has {CARD}"),
            _ => format!("creating {CARD}: {e}"),
        })?;
        let index = setup().map_err(|e| format!("setting up {CARD}: {e}"))?;
        let netlink = Netlink::open(libc::NETLINK_ROUTE).map_err(|e| e.to_string())?;
        let mut card = Self { netlink, index, wanted: Vec::new(), routes: Vec::new() };
        for net in [Net::host(NAME_SERVER), Net::new(PLACEHOLDERS.0, PLACEHOLDERS.1)] {
            card.route(true, net)?;
        }
        Ok((card, tun))
    }

    /// Makes the routes exactly these, besides the ones for names and without
    /// what this machine needs itself.
    pub fn set_routes(&mut self, wanted: &[Net]) -> Result<(), String> {
        self.wanted = wanted.to_vec();
        self.check()
    }

    /// Looks again at what this machine needs: it may be on another network.
    pub fn check(&mut self) -> Result<(), String> {
        let safe = guard(&self.wanted, &machine::read()?)?;
        self.apply(&safe)
    }

    fn apply(&mut self, wanted: &[Net]) -> Result<(), String> {
        for net in self.routes.clone().into_iter().filter(|n| !wanted.contains(n)) {
            self.route(false, net)?;
            self.routes.retain(|n| *n != net);
        }
        for net in wanted {
            if !self.routes.contains(net) {
                self.route(true, *net)?;
                self.routes.push(*net);
            }
        }
        Ok(())
    }

    fn route(&mut self, add: bool, net: Net) -> Result<(), String> {
        let (kind, flags) = if add {
            (libc::RTM_NEWROUTE, libc::NLM_F_CREATE | libc::NLM_F_EXCL)
        } else {
            (libc::RTM_DELROUTE, 0)
        };
        // struct rtmsg: family, lengths, tos, table, protocol, scope, type, flags.
        let mut body = vec![libc::AF_INET as u8, net.prefix(), 0, 0, libc::RT_TABLE_MAIN, libc::RTPROT_STATIC, libc::RT_SCOPE_LINK, libc::RTN_UNICAST];
        body.extend([0; 4]);
        let mut batch = Batch::default();
        batch.message(kind, flags | libc::NLM_F_ACK, &body);
        batch.attribute(libc::RTA_DST, &net.addr().octets());
        batch.attribute(libc::RTA_OIF, &self.index.to_ne_bytes());
        batch.attribute(libc::RTA_PRIORITY, &METRIC.to_ne_bytes());
        match self.netlink.ask(batch, 1) {
            // Already as it should be.
            Err(e) if !add && e.raw_os_error() == Some(libc::ESRCH) => Ok(()),
            done => done.map_err(|e| format!("route {net}: {e}")),
        }
    }
}

fn request() -> libc::ifreq {
    // SAFETY: all zeroes is a valid ifreq.
    let mut request: libc::ifreq = unsafe { zeroed() };
    for (to, from) in request.ifr_name.iter_mut().zip(CARD.bytes()) {
        *to = from as _;
    }
    request
}

fn control(fd: &OwnedFd, code: libc::c_ulong, request: &mut libc::ifreq) -> io::Result<()> {
    // SAFETY: every code used here takes an ifreq.
    match unsafe { libc::ioctl(fd.as_raw_fd(), code as _, request) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Address, size and up. Returns the card's index.
fn setup() -> io::Result<u32> {
    // SAFETY: a new descriptor that nothing else owns.
    let socket = unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        OwnedFd::from_raw_fd(fd)
    };
    let address = |ip: Ipv4Addr| {
        // SAFETY: a sockaddr_in fits in a sockaddr.
        unsafe {
            let mut address: libc::sockaddr_in = zeroed();
            address.sin_family = libc::AF_INET as u16;
            address.sin_addr.s_addr = u32::from(ip).to_be();
            std::mem::transmute::<libc::sockaddr_in, libc::sockaddr>(address)
        }
    };
    // No IPv6 on it: the kernel would announce itself into the engine.
    let _ = std::fs::write(format!("/proc/sys/net/ipv6/conf/{CARD}/disable_ipv6"), "1");
    let mut r = request();
    r.ifr_ifru.ifru_addr = address(CARD_ADDRESS);
    control(&socket, libc::SIOCSIFADDR as _, &mut r)?;
    r.ifr_ifru.ifru_netmask = address(Ipv4Addr::BROADCAST);
    control(&socket, libc::SIOCSIFNETMASK as _, &mut r)?;
    r.ifr_ifru.ifru_mtu = MTU as i32;
    control(&socket, libc::SIOCSIFMTU as _, &mut r)?;
    control(&socket, libc::SIOCGIFFLAGS as _, &mut r)?;
    // SAFETY: the call above filled in the flags.
    unsafe { r.ifr_ifru.ifru_flags |= libc::IFF_UP as i16 };
    control(&socket, libc::SIOCSIFFLAGS as _, &mut r)?;
    let name = CString::new(CARD).expect("no NUL");
    // SAFETY: a NUL-terminated name.
    match unsafe { libc::if_nametoindex(name.as_ptr()) } {
        0 => Err(io::Error::last_os_error()),
        index => Ok(index),
    }
}
