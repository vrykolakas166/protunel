use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::Waker;

use smoltcp::iface::{Interface, SocketHandle, SocketSet};
use smoltcp::socket::tcp;
use smoltcp::time::Instant as SmolInstant;
use tokio::sync::Notify;

use crate::device::{ChannelDevice, DeviceCounters};
use crate::{IpCidr, TcpOptions};

pub(crate) const LISTENER_BACKLOG: usize = 4;

pub(crate) fn sanitize_tcp_buffer(size: usize, default: usize) -> usize {
    let s = if size == 0 { default } else { size };
    // RFC 1323 & smoltcp cap receive buffers below 1 GiB.
    s.clamp(2048, 1 << 28)
}

pub(crate) fn new_tcp_socket(opts: &TcpOptions) -> tcp::Socket<'static> {
    let rx = tcp::SocketBuffer::new(vec![0u8; sanitize_tcp_buffer(opts.rx_buffer, 512 * 1024)]);
    let tx = tcp::SocketBuffer::new(vec![0u8; sanitize_tcp_buffer(opts.tx_buffer, 256 * 1024)]);
    let mut sock = tcp::Socket::new(rx, tx);
    sock.set_nagle_enabled(!opts.nodelay);
    sock.set_congestion_control(tcp::CongestionControl::Cubic);
    sock
}

pub(crate) struct Clock {
    origin: tokio::time::Instant,
}

impl Clock {
    pub(crate) fn new() -> Self {
        Self {
            origin: tokio::time::Instant::now(),
        }
    }

    pub(crate) fn now(&self) -> SmolInstant {
        let micros = self.origin.elapsed().as_micros().min(i64::MAX as u128) as i64;
        SmolInstant::from_micros(micros)
    }
}

pub(crate) struct TcpMeta {
    pub(crate) local_port: u16,
    pub(crate) aborted: bool,
    pub(crate) eof_seen: bool,
    pub(crate) local_shutdown: bool,
    pub(crate) dropped: bool,
    pub(crate) dropped_at: Option<SmolInstant>,
    pub(crate) time_wait_since: Option<SmolInstant>,
    pub(crate) rx_waker: Option<Waker>,
    pub(crate) tx_waker: Option<Waker>,
}

pub(crate) struct UdpMeta {
    pub(crate) local_port: u16,
    pub(crate) aborted: bool,
    pub(crate) rx_waker: Option<Waker>,
    pub(crate) tx_waker: Option<Waker>,
}

pub(crate) struct AcceptedConn {
    pub(crate) handle: SocketHandle,
    pub(crate) local_addr: SocketAddr,
    pub(crate) peer_addr: SocketAddr,
}

pub(crate) struct ListenerMeta {
    pub(crate) port: u16,
    pub(crate) opts: TcpOptions,
    pub(crate) aborted: bool,
    pub(crate) backlog: Vec<SocketHandle>,
    pub(crate) ready: VecDeque<AcceptedConn>,
    pub(crate) accept_waker: Option<Waker>,
}

pub(crate) struct State {
    pub(crate) iface: Interface,
    pub(crate) device: ChannelDevice,
    pub(crate) sockets: SocketSet<'static>,
    pub(crate) addresses: Vec<IpCidr>,
    pub(crate) tcp_meta: HashMap<SocketHandle, TcpMeta>,
    pub(crate) udp_meta: HashMap<SocketHandle, UdpMeta>,
    pub(crate) listeners: HashMap<u64, ListenerMeta>,
    pub(crate) next_listener_id: u64,
    pub(crate) tcp_listener_ports: HashSet<u16>,
    pub(crate) tcp_port_refs: HashMap<u16, usize>,
    pub(crate) udp_ports: HashSet<u16>,
    pub(crate) tcp_next_ephemeral: u16,
    pub(crate) udp_next_ephemeral: u16,
    pub(crate) driver_dead: bool,
    pub(crate) shutdown_requested: bool,
    pub(crate) no_handles_since: Option<SmolInstant>,
}

pub(crate) struct Core {
    pub(crate) state: Mutex<State>,
    pub(crate) driver_notify: Notify,
    pub(crate) counters: Arc<DeviceCounters>,
    pub(crate) clock: Clock,
}

impl Core {
    pub(crate) fn lock_state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn notify_driver(&self) {
        self.driver_notify.notify_one();
    }
}

pub(crate) struct Shared {
    pub(crate) core: Arc<Core>,
}

impl Drop for Shared {
    fn drop(&mut self) {
        {
            let mut st = self.core.lock_state();
            if st.no_handles_since.is_none() {
                st.no_handles_since = Some(self.core.clock.now());
            }
        }
        self.core.notify_driver();
    }
}
