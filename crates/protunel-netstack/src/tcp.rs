use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use smoltcp::iface::SocketHandle;
use smoltcp::socket::tcp;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::driver::{new_tcp_socket, ListenerMeta, Shared, TcpMeta, LISTENER_BACKLOG};
use crate::TcpOptions;

fn is_unaddressable_remote(addr: SocketAddr) -> bool {
    if addr.port() == 0 {
        return true;
    }
    match addr.ip() {
        IpAddr::V4(v4) => v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast(),
        IpAddr::V6(v6) => v6.is_unspecified() || v6.is_multicast(),
    }
}

pub(crate) async fn connect_tcp(
    shared: Arc<Shared>,
    addr: SocketAddr,
    opts: TcpOptions,
) -> io::Result<TcpStream> {
    if is_unaddressable_remote(addr) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unaddressable remote TCP endpoint",
        ));
    }

    let stream = {
        let mut guard = shared.core.lock_state();
        let st = &mut *guard;
        if st.driver_dead {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "netstack driver stopped",
            ));
        }
        if !st.has_family(addr.ip()) {
            return Err(io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "no local interface address for destination IP family",
            ));
        }

        let local_port = st.alloc_ephemeral_tcp_port()?;
        let sock = new_tcp_socket(&opts);
        let handle = st.add_tcp_socket(local_port, sock);

        let connect_res = st
            .sockets
            .get_mut::<tcp::Socket>(handle)
            .connect(st.iface.context(), addr, local_port);

        if let Err(err) = connect_res {
            st.remove_tcp_socket(handle, local_port);
            let kind = match err {
                tcp::ConnectError::InvalidState => io::ErrorKind::InvalidInput,
                tcp::ConnectError::Unaddressable => io::ErrorKind::AddrNotAvailable,
            };
            return Err(io::Error::new(kind, err.to_string()));
        }

        let local_addr = st
            .sockets
            .get::<tcp::Socket>(handle)
            .local_endpoint()
            .map(SocketAddr::from)
            .unwrap_or_else(|| SocketAddr::new(addr.ip(), local_port));

        st.tcp_meta.insert(
            handle,
            TcpMeta {
                local_port,
                aborted: false,
                eof_seen: false,
                local_shutdown: false,
                dropped: false,
                dropped_at: None,
                time_wait_since: None,
                rx_waker: None,
                tx_waker: None,
            },
        );

        TcpStream {
            shared: Arc::clone(&shared),
            handle,
            local_addr,
            peer_addr: addr,
        }
    };

    shared.core.notify_driver();

    let wait_connected = std::future::poll_fn(|cx| {
        let mut guard = stream.shared.core.lock_state();
        let st = &mut *guard;
        let Some(meta) = st.tcp_meta.get_mut(&stream.handle) else {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "socket closed",
            )));
        };
        if meta.aborted {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "connection aborted",
            )));
        }

        let sock = st.sockets.get_mut::<tcp::Socket>(stream.handle);
        match sock.state() {
            tcp::State::SynSent | tcp::State::SynReceived => {
                if st.driver_dead {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "netstack driver stopped",
                    )));
                }
                meta.tx_waker = Some(cx.waker().clone());
                sock.register_send_waker(cx.waker());
                Poll::Pending
            }
            tcp::State::Established | tcp::State::CloseWait => {
                if sock.state() == tcp::State::CloseWait {
                    meta.eof_seen = true;
                }
                Poll::Ready(Ok(()))
            }
            tcp::State::Closed => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                "connection refused",
            ))),
            _ => Poll::Ready(Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "connection reset during handshake",
            ))),
        }
    });

    match tokio::time::timeout(opts.connect_timeout, wait_connected).await {
        Ok(Ok(())) => Ok(stream),
        Ok(Err(err)) => Err(err),
        Err(_elapsed) => {
            {
                let mut guard = stream.shared.core.lock_state();
                let st = &mut *guard;
                if let Some(meta) = st.tcp_meta.get_mut(&stream.handle) {
                    meta.aborted = true;
                }
                st.sockets.get_mut::<tcp::Socket>(stream.handle).abort();
            }
            drop(stream);
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "TCP connect timed out",
            ))
        }
    }
}

pub(crate) fn listen_tcp(
    shared: Arc<Shared>,
    requested_port: u16,
    opts: TcpOptions,
) -> io::Result<TcpListener> {
    let (id, port) = {
        let mut guard = shared.core.lock_state();
        let st = &mut *guard;
        if st.driver_dead {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "netstack driver stopped",
            ));
        }

        let port = if requested_port == 0 {
            st.alloc_ephemeral_tcp_port()?
        } else {
            if st.tcp_listener_ports.contains(&requested_port)
                || st.tcp_port_refs.contains_key(&requested_port)
            {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "TCP port already in use",
                ));
            }
            requested_port
        };

        let mut backlog = Vec::with_capacity(LISTENER_BACKLOG);
        for _ in 0..LISTENER_BACKLOG {
            let mut sock = new_tcp_socket(&opts);
            if let Err(err) = sock.listen(port) {
                for h in backlog {
                    st.remove_tcp_socket(h, port);
                }
                return Err(io::Error::new(io::ErrorKind::InvalidInput, err.to_string()));
            }
            let h = st.add_tcp_socket(port, sock);
            backlog.push(h);
        }

        st.tcp_listener_ports.insert(port);
        let id = st.next_listener_id;
        st.next_listener_id += 1;
        st.listeners.insert(
            id,
            ListenerMeta {
                port,
                opts,
                aborted: false,
                backlog,
                ready: VecDeque::new(),
                accept_waker: None,
            },
        );
        (id, port)
    };

    shared.core.notify_driver();
    Ok(TcpListener { shared, id, port })
}

/// Userspace TCP byte stream implementing [`AsyncRead`] and [`AsyncWrite`].
pub struct TcpStream {
    pub(crate) shared: Arc<Shared>,
    pub(crate) handle: SocketHandle,
    local_addr: SocketAddr,
    peer_addr: SocketAddr,
}

impl fmt::Debug for TcpStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TcpStream")
            .field("handle", &self.handle)
            .field("local_addr", &self.local_addr)
            .field("peer_addr", &self.peer_addr)
            .finish()
    }
}

impl TcpStream {
    /// Returns the local socket address of this connection.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local_addr)
    }

    /// Returns the remote peer socket address of this connection.
    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.peer_addr)
    }

    /// Splits this [`TcpStream`] into owned read and write halves without extra locking.
    pub fn into_split(self) -> (OwnedReadHalf, OwnedWriteHalf) {
        let arc = Arc::new(self);
        (OwnedReadHalf(Arc::clone(&arc)), OwnedWriteHalf(arc))
    }

    fn poll_read_inner(&self, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }

        let mut notify = false;
        let result = {
            let mut guard = self.shared.core.lock_state();
            let st = &mut *guard;
            let Some(meta) = st.tcp_meta.get_mut(&self.handle) else {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "socket closed",
                )));
            };
            if meta.aborted {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "connection aborted",
                )));
            }

            let sock = st.sockets.get_mut::<tcp::Socket>(self.handle);
            if matches!(
                sock.state(),
                tcp::State::CloseWait
                    | tcp::State::LastAck
                    | tcp::State::Closing
                    | tcp::State::TimeWait
            ) {
                meta.eof_seen = true;
            }

            if sock.state() == tcp::State::Closed && !meta.eof_seen {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "connection reset by peer",
                )));
            }

            if sock.can_recv() {
                let dst = buf.initialize_unfilled();
                match sock.recv_slice(dst) {
                    Ok(n) => {
                        buf.advance(n);
                        if n > 0 {
                            notify = true;
                        }
                        Poll::Ready(Ok(()))
                    }
                    Err(tcp::RecvError::Finished) => {
                        meta.eof_seen = true;
                        Poll::Ready(Ok(()))
                    }
                    Err(tcp::RecvError::InvalidState) => Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        "connection reset by peer",
                    ))),
                }
            } else if sock.may_recv() {
                if st.driver_dead {
                    Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "netstack driver stopped",
                    )))
                } else {
                    meta.rx_waker = Some(cx.waker().clone());
                    sock.register_recv_waker(cx.waker());
                    Poll::Pending
                }
            } else {
                match sock.recv_slice(&mut []) {
                    Err(tcp::RecvError::Finished) => {
                        meta.eof_seen = true;
                        Poll::Ready(Ok(()))
                    }
                    _ if meta.eof_seen => Poll::Ready(Ok(())),
                    _ => Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::ConnectionReset,
                        "connection reset by peer",
                    ))),
                }
            }
        };

        if notify {
            self.shared.core.notify_driver();
        }
        result
    }

    fn poll_write_inner(&self, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let mut notify = false;
        let result = {
            let mut guard = self.shared.core.lock_state();
            let st = &mut *guard;
            let Some(meta) = st.tcp_meta.get_mut(&self.handle) else {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "socket closed",
                )));
            };
            if meta.aborted {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "connection aborted",
                )));
            }
            if meta.local_shutdown {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "cannot write after shutdown",
                )));
            }

            let sock = st.sockets.get_mut::<tcp::Socket>(self.handle);
            if matches!(
                sock.state(),
                tcp::State::CloseWait
                    | tcp::State::LastAck
                    | tcp::State::Closing
                    | tcp::State::TimeWait
            ) {
                meta.eof_seen = true;
            }

            if sock.state() == tcp::State::Closed && !meta.eof_seen {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "connection reset by peer",
                )));
            }
            if !sock.may_send() {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "broken pipe",
                )));
            }
            if buf.is_empty() {
                return Poll::Ready(Ok(0));
            }

            if sock.can_send() {
                match sock.send_slice(buf) {
                    Ok(n) => {
                        notify = n > 0;
                        Poll::Ready(Ok(n))
                    }
                    Err(tcp::SendError::InvalidState) => Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "broken pipe",
                    ))),
                }
            } else if st.driver_dead {
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "netstack driver stopped",
                )))
            } else {
                meta.tx_waker = Some(cx.waker().clone());
                sock.register_send_waker(cx.waker());
                notify = sock.send_queue() > 0;
                Poll::Pending
            }
        };

        if notify {
            self.shared.core.notify_driver();
        }
        result
    }

    fn poll_flush_inner(&self, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut notify = false;
        let result = {
            let mut guard = self.shared.core.lock_state();
            let st = &mut *guard;
            let Some(meta) = st.tcp_meta.get_mut(&self.handle) else {
                return Poll::Ready(Ok(()));
            };
            if meta.aborted {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "connection aborted",
                )));
            }
            let sock = st.sockets.get::<tcp::Socket>(self.handle);
            if sock.state() == tcp::State::Closed && !meta.eof_seen && !meta.local_shutdown {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "connection reset by peer",
                )));
            }
            if sock.send_queue() > 0 && !st.driver_dead {
                notify = true;
            }
            Poll::Ready(Ok(()))
        };

        if notify {
            self.shared.core.notify_driver();
        }
        result
    }

    fn poll_shutdown_inner(&self, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let mut notify = false;
        let result = {
            let mut guard = self.shared.core.lock_state();
            let st = &mut *guard;
            let Some(meta) = st.tcp_meta.get_mut(&self.handle) else {
                return Poll::Ready(Ok(()));
            };
            if meta.aborted {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "connection aborted",
                )));
            }

            let sock = st.sockets.get_mut::<tcp::Socket>(self.handle);
            if matches!(
                sock.state(),
                tcp::State::CloseWait
                    | tcp::State::LastAck
                    | tcp::State::Closing
                    | tcp::State::TimeWait
            ) {
                meta.eof_seen = true;
            }

            if sock.state() == tcp::State::Closed && !meta.eof_seen && !meta.local_shutdown {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    "connection reset by peer",
                )));
            }

            if !meta.local_shutdown {
                meta.local_shutdown = true;
                sock.close();
                notify = !st.driver_dead;
            }
            Poll::Ready(Ok(()))
        };

        if notify {
            self.shared.core.notify_driver();
        }
        result
    }
}

impl AsyncRead for TcpStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.get_mut().poll_read_inner(cx, buf)
    }
}

impl AsyncWrite for TcpStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.get_mut().poll_write_inner(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().poll_flush_inner(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.get_mut().poll_shutdown_inner(cx)
    }
}

impl Drop for TcpStream {
    fn drop(&mut self) {
        let now = self.shared.core.clock.now();
        let mut notify = false;
        {
            let mut guard = self.shared.core.lock_state();
            let st = &mut *guard;
            if st.driver_dead {
                // Driver is gone: abort immediately and release socket + ephemeral port.
                if let Some(meta) = st.tcp_meta.remove(&self.handle) {
                    st.sockets.get_mut::<tcp::Socket>(self.handle).abort();
                    st.remove_tcp_socket(self.handle, meta.local_port);
                }
            } else if let Some(meta) = st.tcp_meta.get_mut(&self.handle) {
                meta.dropped = true;
                meta.dropped_at = Some(now);
                meta.rx_waker = None;
                meta.tx_waker = None;
                let sock = st.sockets.get_mut::<tcp::Socket>(self.handle);
                sock.close();
                if sock.state() == tcp::State::Closed && sock.remote_endpoint().is_none() {
                    let port = meta.local_port;
                    st.tcp_meta.remove(&self.handle);
                    st.remove_tcp_socket(self.handle, port);
                } else {
                    notify = true;
                }
            }
        }
        if notify {
            self.shared.core.notify_driver();
        }
    }
}

/// Owned read half of a [`TcpStream`] produced by [`TcpStream::into_split`].
#[derive(Debug)]
pub struct OwnedReadHalf(Arc<TcpStream>);

impl AsyncRead for OwnedReadHalf {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.0.poll_read_inner(cx, buf)
    }
}

/// Owned write half of a [`TcpStream`] produced by [`TcpStream::into_split`].
#[derive(Debug)]
pub struct OwnedWriteHalf(Arc<TcpStream>);

impl AsyncWrite for OwnedWriteHalf {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.0.poll_write_inner(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.poll_flush_inner(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.0.poll_shutdown_inner(cx)
    }
}

/// Userspace TCP listener bound via [`crate::NetStack::listen_tcp`].
pub struct TcpListener {
    shared: Arc<Shared>,
    id: u64,
    port: u16,
}

impl fmt::Debug for TcpListener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TcpListener")
            .field("port", &self.port)
            .finish()
    }
}

impl TcpListener {
    /// Returns the local TCP port this listener is bound to.
    pub fn local_port(&self) -> u16 {
        self.port
    }

    /// Waits for and accepts the next inbound TCP connection.
    pub async fn accept(&self) -> io::Result<(TcpStream, SocketAddr)> {
        std::future::poll_fn(|cx| {
            let mut guard = self.shared.core.lock_state();
            let st = &mut *guard;
            let Some(listener) = st.listeners.get_mut(&self.id) else {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "listener closed",
                )));
            };
            if listener.aborted {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "listener aborted",
                )));
            }
            if let Some(conn) = listener.ready.pop_front() {
                let peer = conn.peer_addr;
                let stream = TcpStream {
                    shared: Arc::clone(&self.shared),
                    handle: conn.handle,
                    local_addr: conn.local_addr,
                    peer_addr: peer,
                };
                return Poll::Ready(Ok((stream, peer)));
            }
            if st.driver_dead {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "netstack driver stopped",
                )));
            }
            listener.accept_waker = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
}

impl Drop for TcpListener {
    fn drop(&mut self) {
        let now = self.shared.core.clock.now();
        let mut notify = false;
        {
            let mut guard = self.shared.core.lock_state();
            let st = &mut *guard;
            st.tcp_listener_ports.remove(&self.port);
            if let Some(listener) = st.listeners.remove(&self.id) {
                for h in listener.backlog {
                    let sock = st.sockets.get_mut::<tcp::Socket>(h);
                    sock.abort();
                    if st.driver_dead || sock.remote_endpoint().is_none() {
                        st.remove_tcp_socket(h, listener.port);
                    } else {
                        st.tcp_meta.insert(
                            h,
                            TcpMeta {
                                local_port: listener.port,
                                aborted: true,
                                eof_seen: false,
                                local_shutdown: true,
                                dropped: true,
                                dropped_at: Some(now),
                                time_wait_since: None,
                                rx_waker: None,
                                tx_waker: None,
                            },
                        );
                        notify = true;
                    }
                }
                for conn in listener.ready {
                    if st.driver_dead {
                        st.sockets.get_mut::<tcp::Socket>(conn.handle).abort();
                        st.tcp_meta.remove(&conn.handle);
                        st.remove_tcp_socket(conn.handle, listener.port);
                    } else if let Some(meta) = st.tcp_meta.get_mut(&conn.handle) {
                        meta.dropped = true;
                        meta.dropped_at = Some(now);
                        st.sockets.get_mut::<tcp::Socket>(conn.handle).close();
                        notify = true;
                    }
                }
            }
        }
        if notify {
            self.shared.core.notify_driver();
        }
    }
}

#[allow(dead_code)]
fn _assert_tcp_stream_bounds()
where
    TcpStream: AsyncRead + AsyncWrite + Unpin + Send + Sync,
    OwnedReadHalf: AsyncRead + Unpin + Send + Sync,
    OwnedWriteHalf: AsyncWrite + Unpin + Send + Sync,
{
}
