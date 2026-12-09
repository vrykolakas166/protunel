use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::Waker;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use smoltcp::iface::{Config, Interface, PollResult, SocketHandle, SocketSet};
use smoltcp::socket::{tcp, udp};
use smoltcp::time::{Duration as SmolDuration, Instant as SmolInstant};
use smoltcp::wire::HardwareAddress;
use tokio::sync::{mpsc, Notify};

use crate::device::{ChannelDevice, DeviceCounters};
use crate::{IpCidr, StackConfig, TcpOptions};

pub(crate) const DEFAULT_MTU: usize = 1500;
/// Safe lower bound above IPv6 header (40) + TCP header (20) + smoltcp's `MIN_REMOTE_MSS` (48).
pub(crate) const MIN_MTU: usize = 128;

pub(crate) const LISTENER_BACKLOG: usize = 4;

const EPHEMERAL_START: u16 = 49152;
const EPHEMERAL_END: u16 = 65535;
const EPHEMERAL_COUNT: usize = (EPHEMERAL_END - EPHEMERAL_START) as usize + 1;

const MAX_INBOUND_BATCH: usize = 64;
/// Reap dropped `TIME_WAIT` sockets shortly after `ACK_DELAY_DEFAULT` (10 ms) has elapsed.
const FAST_TIME_WAIT: SmolDuration = SmolDuration::from_millis(25);
/// Maximum linger for dropped closing sockets while external handles remain alive.
const DROPPED_LINGER: SmolDuration = SmolDuration::from_secs(10);
/// Drain bound once all external handles have been dropped.
const SHUTDOWN_DRAIN: SmolDuration = SmolDuration::from_secs(2);

static SEED_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_random_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let seq = SEED_SEQ.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
    let mixed = nanos ^ seq.rotate_left(17);
    if mixed == 0 { 1 } else { mixed }
}

pub(crate) fn sanitize_mtu(mtu: usize) -> usize {
    if mtu == 0 {
        DEFAULT_MTU
    } else {
        mtu.max(MIN_MTU)
    }
}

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
    fn new() -> Self {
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
    tcp_next_ephemeral: u16,
    udp_next_ephemeral: u16,
    pub(crate) driver_dead: bool,
    pub(crate) shutdown_requested: bool,
    pub(crate) no_handles_since: Option<SmolInstant>,
}

fn apply_addresses(iface: &mut Interface, requested: &[IpCidr]) -> Vec<IpCidr> {
    let mut valid = Vec::with_capacity(requested.len());
    for &cidr in requested {
        if let Ok(smol_cidr) = cidr.to_smol() {
            valid.push((cidr, smol_cidr));
        }
    }

    let mut applied = Vec::with_capacity(valid.len());
    iface.update_ip_addrs(|addrs| {
        addrs.clear();
        for (orig, smol) in valid {
            if addrs.push(smol).is_ok() {
                applied.push(orig);
            }
        }
    });

    let first_v4 = applied.iter().find_map(|c| match c.addr {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(_) => None,
    });
    let first_v6 = applied.iter().find_map(|c| match c.addr {
        IpAddr::V4(_) => None,
        IpAddr::V6(v6) => Some(v6),
    });

    match first_v4 {
        Some(v4) => {
            let _ = iface.routes_mut().add_default_ipv4_route(v4);
        }
        None => {
            iface.routes_mut().remove_default_ipv4_route();
        }
    }
    match first_v6 {
        Some(v6) => {
            let _ = iface.routes_mut().add_default_ipv6_route(v6);
        }
        None => {
            iface.routes_mut().remove_default_ipv6_route();
        }
    }

    applied
}

impl State {
    fn new(config: StackConfig, device: ChannelDevice, now: SmolInstant) -> Self {
        let mut device = device;
        let mut iface_cfg = Config::new(HardwareAddress::Ip);
        iface_cfg.random_seed = next_random_seed();
        let mut iface = Interface::new(iface_cfg, &mut device, now);
        let addresses = apply_addresses(&mut iface, &config.addresses);

        Self {
            iface,
            device,
            sockets: SocketSet::new(vec![]),
            addresses,
            tcp_meta: HashMap::new(),
            udp_meta: HashMap::new(),
            listeners: HashMap::new(),
            next_listener_id: 1,
            tcp_listener_ports: HashSet::new(),
            tcp_port_refs: HashMap::new(),
            udp_ports: HashSet::new(),
            tcp_next_ephemeral: EPHEMERAL_START,
            udp_next_ephemeral: EPHEMERAL_START,
            driver_dead: false,
            shutdown_requested: false,
            no_handles_since: None,
        }
    }

    pub(crate) fn has_family(&self, ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(_) => self.addresses.iter().any(|c| c.addr.is_ipv4()),
            IpAddr::V6(_) => self.addresses.iter().any(|c| c.addr.is_ipv6()),
        }
    }

    pub(crate) fn alloc_ephemeral_tcp_port(&mut self) -> io::Result<u16> {
        for _ in 0..EPHEMERAL_COUNT {
            let candidate = self.tcp_next_ephemeral;
            self.tcp_next_ephemeral = if candidate == EPHEMERAL_END {
                EPHEMERAL_START
            } else {
                candidate + 1
            };
            if !self.tcp_port_refs.contains_key(&candidate)
                && !self.tcp_listener_ports.contains(&candidate)
            {
                return Ok(candidate);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "no ephemeral TCP ports available",
        ))
    }

    pub(crate) fn alloc_ephemeral_udp_port(&mut self) -> io::Result<u16> {
        for _ in 0..EPHEMERAL_COUNT {
            let candidate = self.udp_next_ephemeral;
            self.udp_next_ephemeral = if candidate == EPHEMERAL_END {
                EPHEMERAL_START
            } else {
                candidate + 1
            };
            if self.udp_ports.insert(candidate) {
                return Ok(candidate);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "no ephemeral UDP ports available",
        ))
    }

    pub(crate) fn add_tcp_socket(&mut self, port: u16, sock: tcp::Socket<'static>) -> SocketHandle {
        let handle = self.sockets.add(sock);
        *self.tcp_port_refs.entry(port).or_insert(0) += 1;
        handle
    }

    pub(crate) fn remove_tcp_socket(&mut self, handle: SocketHandle, port: u16) {
        let _ = self.sockets.remove(handle);
        if let Some(count) = self.tcp_port_refs.get_mut(&port) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                self.tcp_port_refs.remove(&port);
            }
        }
    }

    pub(crate) fn abort_all(&mut self) {
        for (&handle, meta) in &mut self.tcp_meta {
            meta.aborted = true;
            self.sockets.get_mut::<tcp::Socket>(handle).abort();
            if let Some(w) = meta.rx_waker.take() {
                w.wake();
            }
            if let Some(w) = meta.tx_waker.take() {
                w.wake();
            }
        }

        for (&handle, meta) in &mut self.udp_meta {
            meta.aborted = true;
            self.sockets.get_mut::<udp::Socket>(handle).close();
            if let Some(w) = meta.rx_waker.take() {
                w.wake();
            }
            if let Some(w) = meta.tx_waker.take() {
                w.wake();
            }
        }

        for listener in self.listeners.values_mut() {
            listener.aborted = true;
            for &h in &listener.backlog {
                self.sockets.get_mut::<tcp::Socket>(h).abort();
            }
            for conn in &listener.ready {
                if let Some(m) = self.tcp_meta.get_mut(&conn.handle) {
                    m.aborted = true;
                }
                self.sockets.get_mut::<tcp::Socket>(conn.handle).abort();
            }
            if let Some(w) = listener.accept_waker.take() {
                w.wake();
            }
        }
    }

    pub(crate) fn set_addresses(&mut self, addresses: Vec<IpCidr>) {
        let applied = apply_addresses(&mut self.iface, &addresses);
        self.addresses = applied;

        for (&handle, meta) in &mut self.tcp_meta {
            if meta.aborted {
                continue;
            }
            let local_ip = self
                .sockets
                .get::<tcp::Socket>(handle)
                .local_endpoint()
                .map(|ep| IpAddr::from(ep.addr));
            if let Some(ip) = local_ip {
                if !self.addresses.iter().any(|c| c.addr == ip) {
                    meta.aborted = true;
                    self.sockets.get_mut::<tcp::Socket>(handle).abort();
                    if let Some(w) = meta.rx_waker.take() {
                        w.wake();
                    }
                    if let Some(w) = meta.tx_waker.take() {
                        w.wake();
                    }
                }
            }
        }
    }

    fn service_listeners(&mut self) {
        for listener in self.listeners.values_mut() {
            if listener.aborted {
                continue;
            }
            let mut i = 0;
            let mut woke = false;
            while i < listener.backlog.len() {
                let h = listener.backlog[i];
                let st = self.sockets.get::<tcp::Socket>(h).state();
                match st {
                    tcp::State::Listen | tcp::State::SynReceived => {
                        i += 1;
                    }
                    tcp::State::Closed => {
                        let _ = self.sockets.get_mut::<tcp::Socket>(h).listen(listener.port);
                        i += 1;
                    }
                    _ => {
                        listener.backlog.swap_remove(i);
                        let sock = self.sockets.get::<tcp::Socket>(h);
                        let Some(remote_ep) = sock.remote_endpoint() else {
                            let sock_mut = self.sockets.get_mut::<tcp::Socket>(h);
                            sock_mut.abort();
                            let _ = sock_mut.listen(listener.port);
                            listener.backlog.push(h);
                            i += 1;
                            continue;
                        };
                        let peer_addr = SocketAddr::from(remote_ep);
                        let local_addr = sock
                            .local_endpoint()
                            .map(SocketAddr::from)
                            .unwrap_or_else(|| {
                                let ip = match peer_addr.ip() {
                                    IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                                    IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
                                };
                                SocketAddr::new(ip, listener.port)
                            });
                        let eof_seen = matches!(
                            st,
                            tcp::State::CloseWait
                                | tcp::State::LastAck
                                | tcp::State::Closing
                                | tcp::State::TimeWait
                        );
                        // Ownership of `h`'s existing `tcp_port_refs` count transfers
                        // from `listener.backlog` to `self.tcp_meta`.
                        self.tcp_meta.insert(
                            h,
                            TcpMeta {
                                local_port: listener.port,
                                aborted: false,
                                eof_seen,
                                local_shutdown: false,
                                dropped: false,
                                dropped_at: None,
                                time_wait_since: None,
                                rx_waker: None,
                                tx_waker: None,
                            },
                        );
                        listener.ready.push_back(AcceptedConn {
                            handle: h,
                            local_addr,
                            peer_addr,
                        });
                        woke = true;
                    }
                }
            }

            while listener.backlog.len() < LISTENER_BACKLOG {
                let mut sock = new_tcp_socket(&listener.opts);
                if sock.listen(listener.port).is_err() {
                    break;
                }
                let h = self.sockets.add(sock);
                *self.tcp_port_refs.entry(listener.port).or_insert(0) += 1;
                listener.backlog.push(h);
            }

            if woke {
                if let Some(w) = listener.accept_waker.take() {
                    w.wake();
                }
            }
        }
    }

    fn maintain_and_reap_tcp(&mut self, now: SmolInstant) -> Option<Duration> {
        let linger = if self.no_handles_since.is_some() {
            SHUTDOWN_DRAIN
        } else {
            DROPPED_LINGER
        };
        let outbound_closed = self.device.outbound.is_closed();
        let mut to_remove = Vec::new();
        let mut earliest_reap: Option<SmolInstant> = None;

        for (&handle, meta) in &mut self.tcp_meta {
            let sock = self.sockets.get_mut::<tcp::Socket>(handle);
            let mut st = sock.state();
            if matches!(
                st,
                tcp::State::CloseWait
                    | tcp::State::LastAck
                    | tcp::State::Closing
                    | tcp::State::TimeWait
            ) {
                meta.eof_seen = true;
            }

            if !meta.dropped {
                continue;
            }

            if st == tcp::State::TimeWait && meta.time_wait_since.is_none() {
                meta.time_wait_since = Some(now);
            }

            if let Some(dropped_at) = meta.dropped_at {
                let deadline = dropped_at + linger;
                if now >= deadline && st != tcp::State::Closed {
                    sock.abort();
                    st = sock.state();
                } else if st != tcp::State::Closed {
                    earliest_reap = Some(earliest_reap.map_or(deadline, |cur| cur.min(deadline)));
                }
            }

            let ready_to_reap = match st {
                tcp::State::Closed => sock.remote_endpoint().is_none() || outbound_closed,
                tcp::State::TimeWait => {
                    if let Some(tw_since) = meta.time_wait_since {
                        let deadline = tw_since + FAST_TIME_WAIT;
                        if now >= deadline {
                            true
                        } else {
                            earliest_reap =
                                Some(earliest_reap.map_or(deadline, |cur| cur.min(deadline)));
                            false
                        }
                    } else {
                        false
                    }
                }
                _ => outbound_closed,
            };

            if ready_to_reap {
                to_remove.push(handle);
            }
        }

        for handle in to_remove {
            if let Some(meta) = self.tcp_meta.remove(&handle) {
                self.remove_tcp_socket(handle, meta.local_port);
            }
        }

        earliest_reap.map(|deadline| {
            if deadline <= now {
                Duration::ZERO
            } else {
                Duration::from_micros((deadline - now).total_micros())
            }
        })
    }

    fn poll_once(&mut self, core: &Core) -> (bool, Option<Duration>) {
        let now = core.clock.now();
        let _poll_result: PollResult =
            self.iface.poll(now, &mut self.device, &mut self.sockets);
        self.service_listeners();
        let reap_delay = self.maintain_and_reap_tcp(now);

        if self.shutdown_requested {
            return (true, None);
        }

        if let Some(since) = self.no_handles_since {
            if self.tcp_meta.is_empty()
                || self.device.outbound.is_closed()
                || now >= since + SHUTDOWN_DRAIN
            {
                return (true, None);
            }
        }

        let iface_delay = self
            .iface
            .poll_delay(now, &self.sockets)
            .map(|d| Duration::from_micros(d.total_micros()));

        let delay = match (iface_delay, reap_delay) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        (false, delay)
    }
}

pub(crate) struct Core {
    state: Mutex<State>,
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

struct DriverGuard(Arc<Core>);

impl Drop for DriverGuard {
    fn drop(&mut self) {
        let mut st = self.0.lock_state();
        st.driver_dead = true;
        for meta in st.tcp_meta.values_mut() {
            if let Some(w) = meta.rx_waker.take() {
                w.wake();
            }
            if let Some(w) = meta.tx_waker.take() {
                w.wake();
            }
        }
        for meta in st.udp_meta.values_mut() {
            if let Some(w) = meta.rx_waker.take() {
                w.wake();
            }
            if let Some(w) = meta.tx_waker.take() {
                w.wake();
            }
        }
        for listener in st.listeners.values_mut() {
            if let Some(w) = listener.accept_waker.take() {
                w.wake();
            }
        }
    }
}

async fn sleep_opt(delay: Option<Duration>) {
    match delay {
        Some(d) => tokio::time::sleep(d).await,
        None => std::future::pending::<()>().await,
    }
}

async fn run_driver(core: Arc<Core>, mut inbound: mpsc::Receiver<Vec<u8>>) {
    let _guard = DriverGuard(Arc::clone(&core));
    let mut inbound_closed = false;

    loop {
        let notified = core.driver_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let (should_exit, poll_delay) = {
            let mut st = core.lock_state();
            if !inbound_closed {
                for _ in 0..MAX_INBOUND_BATCH {
                    match inbound.try_recv() {
                        Ok(pkt) => st.device.push_inbound(pkt),
                        Err(mpsc::error::TryRecvError::Empty) => break,
                        Err(mpsc::error::TryRecvError::Disconnected) => {
                            inbound_closed = true;
                            break;
                        }
                    }
                }
            }
            st.poll_once(&core)
        };

        if should_exit {
            break;
        }

        if poll_delay == Some(Duration::ZERO) {
            tokio::task::yield_now().await;
            continue;
        }

        tokio::select! {
            biased;
            _ = &mut notified => {}
            maybe_pkt = inbound.recv(), if !inbound_closed => {
                match maybe_pkt {
                    Some(pkt) => {
                        let mut st = core.lock_state();
                        st.device.push_inbound(pkt);
                    }
                    None => {
                        inbound_closed = true;
                    }
                }
            }
            _ = sleep_opt(poll_delay), if poll_delay.is_some() => {}
        }
    }
}

pub(crate) fn spawn_stack(
    mut config: StackConfig,
    inbound: mpsc::Receiver<Vec<u8>>,
    outbound: mpsc::Sender<Vec<u8>>,
) -> Arc<Shared> {
    config.mtu = sanitize_mtu(config.mtu);
    let counters = Arc::new(DeviceCounters::default());
    let clock = Clock::new();
    let now = clock.now();
    let device = ChannelDevice::new(config.mtu, outbound, Arc::clone(&counters));
    let state = State::new(config, device, now);
    let core = Arc::new(Core {
        state: Mutex::new(state),
        driver_notify: Notify::new(),
        counters,
        clock,
    });
    tokio::spawn(run_driver(Arc::clone(&core), inbound));
    Arc::new(Shared { core })
}
