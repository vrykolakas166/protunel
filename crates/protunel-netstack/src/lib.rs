//! Userspace TCP/IP network stack for protunel VPN data channels, bridging
//! `smoltcp` (medium-ip) to `tokio` async I/O.

#![forbid(unsafe_code)]

mod device;
mod driver;
mod socket;
mod tcp;
mod udp;

use std::fmt;
use std::future::Future;
use std::task::Poll;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;

pub use crate::tcp::{OwnedReadHalf, OwnedWriteHalf, TcpListener, TcpStream};
pub use crate::udp::UdpSocket;

/// An interface IP address together with its subnet prefix length (CIDR).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IpCidr {
    pub addr: IpAddr,
    pub prefix_len: u8,
}

impl IpCidr {
    /// Creates an [`IpCidr`], panicking if `prefix_len` exceeds the address family width.
    pub fn new(addr: impl Into<IpAddr>, prefix_len: u8) -> Self {
        let addr = addr.into();
        Self::try_new(addr, prefix_len).expect("invalid CIDR prefix length or address")
    }

    /// Fallible constructor validating prefix length and unicast address properties.
    pub fn try_new(addr: IpAddr, prefix_len: u8) -> io::Result<Self> {
        let cidr = Self { addr, prefix_len };
        let _ = cidr.to_smol()?;
        Ok(cidr)
    }

    /// Creates an IPv4 CIDR, panicking if `prefix_len > 32` or non-unicast.
    pub fn v4(addr: Ipv4Addr, prefix_len: u8) -> Self {
        Self::new(IpAddr::V4(addr), prefix_len)
    }

    /// Creates an IPv6 CIDR, panicking if `prefix_len > 128` or non-unicast.
    pub fn v6(addr: Ipv6Addr, prefix_len: u8) -> Self {
        Self::new(IpAddr::V6(addr), prefix_len)
    }

    /// Returns the host IP address.
    pub const fn addr(&self) -> IpAddr {
        self.addr
    }

    /// Returns the subnet prefix length.
    pub const fn prefix_len(&self) -> u8 {
        self.prefix_len
    }

    pub(crate) fn to_smol(self) -> io::Result<smoltcp::wire::IpCidr> {
        match self.addr {
            IpAddr::V4(v4) => {
                if self.prefix_len > 32 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "IPv4 prefix length exceeds 32",
                    ));
                }
                if v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "IPv4 interface address must be unicast",
                    ));
                }
                Ok(smoltcp::wire::IpCidr::Ipv4(smoltcp::wire::Ipv4Cidr::new(
                    v4,
                    self.prefix_len,
                )))
            }
            IpAddr::V6(v6) => {
                if self.prefix_len > 128 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "IPv6 prefix length exceeds 128",
                    ));
                }
                if v6.is_unspecified() || v6.is_multicast() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "IPv6 interface address must be unicast",
                    ));
                }
                Ok(smoltcp::wire::IpCidr::Ipv6(smoltcp::wire::Ipv6Cidr::new(
                    v6,
                    self.prefix_len,
                )))
            }
        }
    }
}

impl fmt::Display for IpCidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix_len)
    }
}

impl FromStr for IpCidr {
    type Err = io::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (ip_str, prefix_str) = s.split_once('/').ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "CIDR missing '/' separator")
        })?;
        let addr: IpAddr = ip_str
            .parse()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let prefix_len: u8 = prefix_str
            .parse()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        Self::try_new(addr, prefix_len)
    }
}

impl From<(IpAddr, u8)> for IpCidr {
    fn from((addr, prefix_len): (IpAddr, u8)) -> Self {
        Self { addr, prefix_len }
    }
}

impl From<(Ipv4Addr, u8)> for IpCidr {
    fn from((addr, prefix_len): (Ipv4Addr, u8)) -> Self {
        Self {
            addr: IpAddr::V4(addr),
            prefix_len,
        }
    }
}

impl From<(Ipv6Addr, u8)> for IpCidr {
    fn from((addr, prefix_len): (Ipv6Addr, u8)) -> Self {
        Self {
            addr: IpAddr::V6(addr),
            prefix_len,
        }
    }
}

impl From<smoltcp::wire::IpCidr> for IpCidr {
    fn from(cidr: smoltcp::wire::IpCidr) -> Self {
        Self {
            addr: IpAddr::from(cidr.address()),
            prefix_len: cidr.prefix_len(),
        }
    }
}

impl TryFrom<IpCidr> for smoltcp::wire::IpCidr {
    type Error = io::Error;

    fn try_from(value: IpCidr) -> Result<Self, Self::Error> {
        value.to_smol()
    }
}

/// Initial configuration for a [`NetStack`] instance.
#[derive(Debug, Clone)]
pub struct StackConfig {
    pub addresses: Vec<IpCidr>,
    pub mtu: usize,
}

impl StackConfig {
    pub fn new(addresses: Vec<IpCidr>, mtu: usize) -> Self {
        Self { addresses, mtu }
    }
}

impl Default for StackConfig {
    fn default() -> Self {
        Self {
            addresses: Vec::new(),
            mtu: driver::DEFAULT_MTU,
        }
    }
}

/// When a still-unanswered connect sends a second SYN (see
/// [`NetStack::connect_tcp`]). Below most VPN round trips' worst case is not
/// needed: the first attempt keeps running.
pub const SECOND_SYN_AFTER: std::time::Duration = std::time::Duration::from_millis(300);

/// Per-connection tuning parameters for [`NetStack::connect_tcp`] and [`NetStack::listen_tcp_with`].
#[derive(Debug, Clone, Copy)]
pub struct TcpOptions {
    pub rx_buffer: usize,
    pub tx_buffer: usize,
    pub nodelay: bool,
    pub connect_timeout: Duration,
}

impl Default for TcpOptions {
    fn default() -> Self {
        Self {
            rx_buffer: 512 * 1024,
            tx_buffer: 256 * 1024,
            nodelay: true,
            connect_timeout: Duration::from_secs(15),
        }
    }
}

/// Packet and drop counters for a [`NetStack`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StackStats {
    pub packets_in: u64,
    pub packets_out: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub outbound_drops: u64,
}

/// Cheaply cloneable handle to a running userspace TCP/IP interface driver.
#[derive(Clone)]
pub struct NetStack {
    pub(crate) shared: Arc<socket::Shared>,
}

impl fmt::Debug for NetStack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let st = self.shared.core.lock_state();
        f.debug_struct("NetStack")
            .field("addresses", &st.addresses)
            .field("mtu", &st.device.mtu())
            .field("outbound_drops", &self.outbound_drops())
            .finish()
    }
}

impl NetStack {
    /// Spawns a single background driver task servicing a `smoltcp` IP interface
    /// over `inbound` and `outbound` packet channels.
    ///
    /// Must be called from within a Tokio runtime context.
    pub fn spawn(
        config: StackConfig,
        inbound: mpsc::Receiver<Vec<u8>>,
        outbound: mpsc::Sender<Vec<u8>>,
    ) -> Self {
        let shared = driver::spawn_stack(config, inbound, outbound);
        Self { shared }
    }

    /// Opens an outbound TCP connection through the userspace stack.
    ///
    /// A first SYN lost (VPN data channels often drop the first packets right
    /// after they come up) would cost the full 1 s retransmission timeout, so
    /// a second attempt starts after [`SECOND_SYN_AFTER`] and the first one
    /// to connect wins; the other is closed. A refusal ends both.
    pub async fn connect_tcp(&self, addr: SocketAddr, opts: TcpOptions) -> io::Result<TcpStream> {
        let first = tcp::connect_tcp(Arc::clone(&self.shared), addr, opts);
        tokio::pin!(first);
        let early = std::future::poll_fn(|cx| first.as_mut().poll(cx));
        if let Ok(result) = tokio::time::timeout(SECOND_SYN_AFTER, early).await {
            return result;
        }
        let second = tcp::connect_tcp(Arc::clone(&self.shared), addr, opts);
        tokio::pin!(second);
        let winner = std::future::poll_fn(|cx| {
            if let Poll::Ready(r) = first.as_mut().poll(cx) {
                return Poll::Ready((r, 0u8));
            }
            if let Poll::Ready(r) = second.as_mut().poll(cx) {
                return Poll::Ready((r, 1u8));
            }
            Poll::Pending
        })
        .await;
        match winner {
            (Ok(stream), _) => Ok(stream),
            // Refused or reset: the server answered, so the other attempt
            // would get the same answer.
            (Err(e), _) if e.kind() == io::ErrorKind::ConnectionRefused => Err(e),
            (Err(_), 0) => second.await,
            (Err(_), _) => first.await,
        }
    }

    /// Listens for inbound TCP connections on `port` (or an ephemeral port when `port == 0`)
    /// using [`TcpOptions::default()`].
    pub fn listen_tcp(&self, port: u16) -> io::Result<TcpListener> {
        self.listen_tcp_with(port, TcpOptions::default())
    }

    /// Listens for inbound TCP connections on `port` with explicit socket buffer options.
    pub fn listen_tcp_with(&self, port: u16, opts: TcpOptions) -> io::Result<TcpListener> {
        tcp::listen_tcp(Arc::clone(&self.shared), port, opts)
    }

    /// Allocates an ephemeral-port UDP socket backed by the userspace stack.
    pub fn udp_socket(&self) -> io::Result<UdpSocket> {
        udp::bind_udp(Arc::clone(&self.shared))
    }

    /// Aborts every open TCP, UDP, and listening socket on this stack.
    ///
    /// All pending and subsequent operations on affected sockets fail with
    /// [`io::ErrorKind::ConnectionAborted`].
    pub fn abort_all(&self) {
        {
            let mut st = self.shared.core.lock_state();
            st.abort_all();
        }
        self.shared.core.notify_driver();
    }

    /// Replaces the interface's IP addresses and default routes.
    ///
    /// Active TCP sockets bound to a local IP address that is no longer present
    /// are immediately aborted with [`io::ErrorKind::ConnectionAborted`].
    pub fn set_addresses(&self, addresses: Vec<IpCidr>) {
        {
            let mut st = self.shared.core.lock_state();
            st.set_addresses(addresses);
        }
        self.shared.core.notify_driver();
    }

    /// Returns the currently configured interface addresses.
    pub fn addresses(&self) -> Vec<IpCidr> {
        self.shared.core.lock_state().addresses.clone()
    }

    /// Returns the interface MTU.
    pub fn mtu(&self) -> usize {
        self.shared.core.lock_state().device.mtu()
    }

    /// Returns the total number of outbound packets dropped because the outbound
    /// channel was full or closed.
    pub fn outbound_drops(&self) -> u64 {
        self.shared
            .core
            .counters
            .outbound_drops
            .load(Ordering::Relaxed)
    }

    /// Returns a snapshot of packet and byte counters for this stack.
    pub fn stats(&self) -> StackStats {
        let c = &self.shared.core.counters;
        StackStats {
            packets_in: c.packets_in.load(Ordering::Relaxed),
            packets_out: c.packets_out.load(Ordering::Relaxed),
            bytes_in: c.bytes_in.load(Ordering::Relaxed),
            bytes_out: c.bytes_out.load(Ordering::Relaxed),
            outbound_drops: c.outbound_drops.load(Ordering::Relaxed),
        }
    }

    /// Requests the background driver task to stop.
    pub fn shutdown(&self) {
        {
            let mut st = self.shared.core.lock_state();
            st.shutdown_requested = true;
        }
        self.shared.core.notify_driver();
    }
}
