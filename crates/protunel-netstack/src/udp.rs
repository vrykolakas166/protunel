use std::fmt;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::task::Poll;

use smoltcp::iface::SocketHandle;
use smoltcp::socket::udp;

use crate::driver::{Shared, UdpMeta};

const UDP_PACKET_SLOTS: usize = 32;
const UDP_BUFFER_BYTES: usize = 64 * 1024;

fn is_unaddressable_remote(addr: SocketAddr) -> bool {
    if addr.port() == 0 {
        return true;
    }
    match addr.ip() {
        IpAddr::V4(v4) => v4.is_unspecified(),
        IpAddr::V6(v6) => v6.is_unspecified(),
    }
}

fn ip_and_udp_overhead(ip: IpAddr) -> usize {
    match ip {
        IpAddr::V4(_) => 20 + 8,
        IpAddr::V6(_) => 40 + 8,
    }
}

pub(crate) fn bind_udp(shared: Arc<Shared>) -> io::Result<UdpSocket> {
    let (handle, local_port) = {
        let mut guard = shared.core.lock_state();
        let st = &mut *guard;
        if st.driver_dead {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "netstack driver stopped",
            ));
        }

        let local_port = st.alloc_ephemeral_udp_port()?;
        let rx_buf = udp::PacketBuffer::new(
            vec![udp::PacketMetadata::EMPTY; UDP_PACKET_SLOTS],
            vec![0u8; UDP_BUFFER_BYTES],
        );
        let tx_buf = udp::PacketBuffer::new(
            vec![udp::PacketMetadata::EMPTY; UDP_PACKET_SLOTS],
            vec![0u8; UDP_BUFFER_BYTES],
        );
        let mut sock = udp::Socket::new(rx_buf, tx_buf);
        if let Err(err) = sock.bind(local_port) {
            st.udp_ports.remove(&local_port);
            return Err(io::Error::new(io::ErrorKind::InvalidInput, err.to_string()));
        }

        let handle = st.sockets.add(sock);
        st.udp_meta.insert(
            handle,
            UdpMeta {
                local_port,
                aborted: false,
                rx_waker: None,
                tx_waker: None,
            },
        );
        (handle, local_port)
    };

    Ok(UdpSocket {
        shared,
        handle,
        local_port,
    })
}

/// Userspace UDP socket bound to an ephemeral port (suitable for DNS queries over a VPN).
pub struct UdpSocket {
    shared: Arc<Shared>,
    handle: SocketHandle,
    local_port: u16,
}

impl fmt::Debug for UdpSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UdpSocket")
            .field("handle", &self.handle)
            .field("local_port", &self.local_port)
            .finish()
    }
}

impl UdpSocket {
    /// Returns the ephemeral local port bound to this UDP socket.
    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    /// Sends a single UDP datagram to `target`.
    pub async fn send_to(&self, buf: &[u8], target: SocketAddr) -> io::Result<usize> {
        if is_unaddressable_remote(target) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unaddressable remote UDP endpoint",
            ));
        }

        let res = std::future::poll_fn(|cx| {
            let mut guard = self.shared.core.lock_state();
            let st = &mut *guard;
            let aborted = match st.udp_meta.get(&self.handle) {
                Some(meta) => meta.aborted,
                None => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "UDP socket closed",
                    )))
                }
            };
            if aborted {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "UDP socket aborted",
                )));
            }
            if st.driver_dead {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "netstack driver stopped",
                )));
            }
            if !st.has_family(target.ip()) {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::AddrNotAvailable,
                    "no local interface address for destination IP family",
                )));
            }

            let max_payload = st
                .device
                .mtu()
                .saturating_sub(ip_and_udp_overhead(target.ip()));
            if buf.len() > max_payload {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "UDP datagram exceeds interface MTU",
                )));
            }

            let sock = st.sockets.get_mut::<udp::Socket>(self.handle);
            if buf.len() > sock.payload_send_capacity() {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "UDP datagram exceeds socket buffer capacity",
                )));
            }

            match sock.send_slice(buf, target) {
                Ok(()) => Poll::Ready(Ok(buf.len())),
                Err(udp::SendError::BufferFull) => {
                    sock.register_send_waker(cx.waker());
                    if let Some(meta) = st.udp_meta.get_mut(&self.handle) {
                        meta.tx_waker = Some(cx.waker().clone());
                    }
                    Poll::Pending
                }
                Err(udp::SendError::Unaddressable) => Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "unaddressable UDP destination",
                ))),
            }
        })
        .await?;

        self.shared.core.notify_driver();
        Ok(res)
    }

    /// Receives a single UDP datagram, copying up to `buf.len()` bytes and returning
    /// `(bytes_copied, sender_addr)`.
    pub async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        std::future::poll_fn(|cx| {
            let mut guard = self.shared.core.lock_state();
            let st = &mut *guard;
            let Some(meta) = st.udp_meta.get_mut(&self.handle) else {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "UDP socket closed",
                )));
            };
            if meta.aborted {
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "UDP socket aborted",
                )));
            }

            let sock = st.sockets.get_mut::<udp::Socket>(self.handle);
            match sock.recv() {
                Ok((payload, udp_meta)) => {
                    let n = buf.len().min(payload.len());
                    buf[..n].copy_from_slice(&payload[..n]);
                    Poll::Ready(Ok((n, SocketAddr::from(udp_meta.endpoint))))
                }
                Err(udp::RecvError::Exhausted) => {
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
                }
                Err(udp::RecvError::Truncated) => Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "UDP packet truncated",
                ))),
            }
        })
        .await
    }
}

impl Drop for UdpSocket {
    fn drop(&mut self) {
        let mut guard = self.shared.core.lock_state();
        let st = &mut *guard;
        if let Some(meta) = st.udp_meta.remove(&self.handle) {
            st.sockets.get_mut::<udp::Socket>(self.handle).close();
            let _ = st.sockets.remove(self.handle);
            st.udp_ports.remove(&meta.local_port);
        }
    }
}

#[allow(dead_code)]
fn _assert_udp_bounds()
where
    UdpSocket: Unpin + Send + Sync,
{
}
