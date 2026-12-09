use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use protunel_netstack::{IpCidr, NetStack, StackConfig, TcpListener, TcpOptions};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{mpsc, oneshot};

async fn read_some<R: AsyncRead + Unpin>(reader: &mut R, dst: &mut [u8]) -> io::Result<usize> {
    std::future::poll_fn(|cx| {
        let mut rb = ReadBuf::new(dst);
        match Pin::new(&mut *reader).poll_read(cx, &mut rb) {
            Poll::Ready(Ok(())) => Poll::Ready(Ok(rb.filled().len())),
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    })
    .await
}

async fn read_to_end<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut chunk = vec![0u8; 32 * 1024];
    loop {
        let n = read_some(reader, &mut chunk).await?;
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&chunk[..n]);
    }
}

async fn write_all<W: AsyncWrite + Unpin>(writer: &mut W, data: &[u8]) -> io::Result<()> {
    let mut offset = 0;
    while offset < data.len() {
        let n = std::future::poll_fn(|cx| Pin::new(&mut *writer).poll_write(cx, &data[offset..]))
            .await?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "write zero"));
        }
        offset += n;
    }
    Ok(())
}

async fn shutdown_write<W: AsyncWrite + Unpin>(writer: &mut W) -> io::Result<()> {
    std::future::poll_fn(|cx| Pin::new(&mut *writer).poll_shutdown(cx)).await
}

fn make_pair(chan_cap: usize, mtu: usize) -> (NetStack, NetStack) {
    let (tx_ab, rx_ab) = mpsc::channel(chan_cap);
    let (tx_ba, rx_ba) = mpsc::channel(chan_cap);

    let stack_a = NetStack::spawn(
        StackConfig {
            addresses: vec![IpCidr::v4(Ipv4Addr::new(10, 20, 0, 1), 24)],
            mtu,
        },
        rx_ba,
        tx_ab,
    );
    let stack_b = NetStack::spawn(
        StackConfig {
            addresses: vec![IpCidr::v4(Ipv4Addr::new(10, 20, 0, 2), 24)],
            mtu,
        },
        rx_ab,
        tx_ba,
    );
    (stack_a, stack_b)
}

fn patterned_bytes(len: usize) -> Vec<u8> {
    let mut state: u64 = 0x1234_5678_9abc_def0;
    let mut buf = vec![0u8; len];
    for b in &mut buf {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *b = (state & 0xff) as u8;
    }
    buf
}

fn spawn_echo_once(listener: TcpListener) -> tokio::task::JoinHandle<io::Result<usize>> {
    tokio::spawn(async move {
        let (stream, _peer) = listener.accept().await?;
        let (mut rd, mut wr) = stream.into_split();
        let mut total = 0usize;
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            let n = read_some(&mut rd, &mut buf).await?;
            if n == 0 {
                break;
            }
            write_all(&mut wr, &buf[..n]).await?;
            total += n;
        }
        shutdown_write(&mut wr).await?;
        Ok(total)
    })
}

#[tokio::test]
async fn echo_4_mib() {
    const SIZE: usize = 4 * 1024 * 1024;
    let (client_stack, server_stack) = make_pair(1024, 1400);

    let listener = server_stack.listen_tcp(7000).expect("listen_tcp");
    let server_task = spawn_echo_once(listener);

    let target: SocketAddr = "10.20.0.2:7000".parse().unwrap();
    let stream = client_stack
        .connect_tcp(
            target,
            TcpOptions {
                rx_buffer: 512 * 1024,
                tx_buffer: 256 * 1024,
                nodelay: true,
                connect_timeout: Duration::from_secs(5),
            },
        )
        .await
        .expect("connect_tcp");

    let payload = patterned_bytes(SIZE);
    let to_send = payload.clone();
    let (mut rd, mut wr) = stream.into_split();

    let writer_task = tokio::spawn(async move {
        write_all(&mut wr, &to_send).await?;
        shutdown_write(&mut wr).await
    });

    let echoed = tokio::time::timeout(Duration::from_secs(20), read_to_end(&mut rd))
        .await
        .expect("echo 4 MiB timed out")
        .expect("read_to_end failed");

    writer_task.await.unwrap().expect("client write failed");
    let server_echoed = server_task.await.unwrap().expect("server echo failed");

    assert_eq!(server_echoed, SIZE);
    assert_eq!(echoed.len(), SIZE);
    assert_eq!(echoed, payload);
}

#[tokio::test]
async fn connect_to_closed_port_returns_connection_refused() {
    let (client_stack, _server_stack) = make_pair(64, 1400);

    let target: SocketAddr = "10.20.0.2:7001".parse().unwrap();
    let err = client_stack
        .connect_tcp(
            target,
            TcpOptions {
                connect_timeout: Duration::from_secs(5),
                ..TcpOptions::default()
            },
        )
        .await
        .expect_err("connect to closed port must fail");

    assert_eq!(err.kind(), io::ErrorKind::ConnectionRefused);
}

#[tokio::test]
async fn abort_all_fails_pending_read_with_connection_aborted() {
    let (client_stack, server_stack) = make_pair(64, 1400);

    let listener = server_stack.listen_tcp(7002).expect("listen_tcp");
    let (_keep_tx, keep_rx) = oneshot::channel::<()>();
    let server_hold = tokio::spawn(async move {
        let (_stream, _peer) = listener.accept().await.expect("accept");
        let _ = keep_rx.await;
    });

    let target: SocketAddr = "10.20.0.2:7002".parse().unwrap();
    let mut stream = client_stack
        .connect_tcp(target, TcpOptions::default())
        .await
        .expect("connect_tcp");

    let (armed_tx, armed_rx) = oneshot::channel::<()>();
    let reader_task = tokio::spawn(async move {
        let mut armed = Some(armed_tx);
        let mut buf = [0u8; 64];
        std::future::poll_fn(|cx| {
            let mut rb = ReadBuf::new(&mut buf);
            let poll = Pin::new(&mut stream).poll_read(cx, &mut rb);
            if poll.is_pending() {
                if let Some(tx) = armed.take() {
                    let _ = tx.send(());
                }
            }
            poll
        })
        .await
    });

    armed_rx.await.expect("reader never entered Poll::Pending");
    client_stack.abort_all();

    let err = tokio::time::timeout(Duration::from_secs(2), reader_task)
        .await
        .expect("pending read did not wake after abort_all")
        .expect("reader task panicked")
        .expect_err("pending read must fail after abort_all");

    assert_eq!(err.kind(), io::ErrorKind::ConnectionAborted);
    drop(server_hold);
}

#[tokio::test]
async fn outbound_channel_full_drops_packets_without_deadlock() {
    // Tiny channel capacity (4 packets) forces `try_send` tail-drops during TCP slow-start bursts.
    const SIZE: usize = 128 * 1024;
    let (client_stack, server_stack) = make_pair(4, 1400);

    let listener = server_stack.listen_tcp(7003).expect("listen_tcp");
    let server_task = spawn_echo_once(listener);

    let target: SocketAddr = "10.20.0.2:7003".parse().unwrap();
    let stream = client_stack
        .connect_tcp(
            target,
            TcpOptions {
                rx_buffer: 256 * 1024,
                tx_buffer: 256 * 1024,
                nodelay: true,
                connect_timeout: Duration::from_secs(10),
            },
        )
        .await
        .expect("connect_tcp");

    let payload = patterned_bytes(SIZE);
    let to_send = payload.clone();
    let (mut rd, mut wr) = stream.into_split();

    let writer_task = tokio::spawn(async move {
        write_all(&mut wr, &to_send).await?;
        shutdown_write(&mut wr).await
    });

    let echoed = tokio::time::timeout(Duration::from_secs(25), read_to_end(&mut rd))
        .await
        .expect("transfer deadlocked on small channel")
        .expect("read_to_end failed");

    writer_task.await.unwrap().expect("write_all failed");
    server_task.await.unwrap().expect("server echo failed");

    let total_drops = client_stack.outbound_drops() + server_stack.outbound_drops();
    assert!(
        total_drops > 0,
        "expected outbound tail-drops with channel capacity 4, got 0"
    );
    assert_eq!(echoed, payload);
}

#[tokio::test]
async fn udp_and_mss_clamping_ipv4_ipv6() {
    const MTU: usize = 1280;
    let (raw_ab_tx, mut raw_ab_rx) = mpsc::channel::<Vec<u8>>(256);
    let (in_b_tx, in_b_rx) = mpsc::channel::<Vec<u8>>(256);
    let (raw_ba_tx, mut raw_ba_rx) = mpsc::channel::<Vec<u8>>(256);
    let (in_a_tx, in_a_rx) = mpsc::channel::<Vec<u8>>(256);

    let max_v4 = Arc::new(AtomicUsize::new(0));
    let max_v6 = Arc::new(AtomicUsize::new(0));

    let max_v4_fwd = Arc::clone(&max_v4);
    let max_v6_fwd = Arc::clone(&max_v6);
    let fwd_ab = tokio::spawn(async move {
        while let Some(pkt) = raw_ab_rx.recv().await {
            assert!(pkt.len() <= MTU, "packet length {} exceeded MTU {}", pkt.len(), MTU);
            match pkt.first().map(|b| b >> 4) {
                Some(4) => {
                    max_v4_fwd.fetch_max(pkt.len(), Ordering::Relaxed);
                }
                Some(6) => {
                    max_v6_fwd.fetch_max(pkt.len(), Ordering::Relaxed);
                }
                _ => {}
            }
            if in_b_tx.send(pkt).await.is_err() {
                break;
            }
        }
    });
    let fwd_ba = tokio::spawn(async move {
        while let Some(pkt) = raw_ba_rx.recv().await {
            assert!(pkt.len() <= MTU, "packet length {} exceeded MTU {}", pkt.len(), MTU);
            if in_a_tx.send(pkt).await.is_err() {
                break;
            }
        }
    });

    let stack_a = NetStack::spawn(
        StackConfig {
            addresses: vec![
                IpCidr::v4(Ipv4Addr::new(10, 30, 0, 1), 24),
                IpCidr::v6("fd00:1234::1".parse::<Ipv6Addr>().unwrap(), 64),
            ],
            mtu: MTU,
        },
        in_a_rx,
        raw_ab_tx,
    );
    let stack_b = NetStack::spawn(
        StackConfig {
            addresses: vec![
                IpCidr::v4(Ipv4Addr::new(10, 30, 0, 2), 24),
                IpCidr::v6("fd00:1234::2".parse::<Ipv6Addr>().unwrap(), 64),
            ],
            mtu: MTU,
        },
        in_b_rx,
        raw_ba_tx,
    );

    // 1. UDP round-trip (DNS-like request/reply).
    let udp_a = stack_a.udp_socket().expect("udp_a");
    let udp_b = stack_b.udp_socket().expect("udp_b");
    let b_udp_addr = SocketAddr::new(Ipv4Addr::new(10, 30, 0, 2).into(), udp_b.local_port());

    udp_a.send_to(b"dns-query", b_udp_addr).await.expect("udp send_to");
    let mut rx_buf = [0u8; 64];
    let (n, from_a) = udp_b.recv_from(&mut rx_buf).await.expect("udp recv_from");
    assert_eq!(&rx_buf[..n], b"dns-query");
    assert_eq!(from_a.port(), udp_a.local_port());

    udp_b.send_to(b"dns-answer", from_a).await.expect("udp reply");
    let (n, from_b) = udp_a.recv_from(&mut rx_buf).await.expect("udp reply recv");
    assert_eq!(&rx_buf[..n], b"dns-answer");
    assert_eq!(from_b, b_udp_addr);

    // 2. IPv4 TCP write > MTU verifies MSS = MTU - 40 => full IP packet = MTU.
    let listener_v4 = stack_b.listen_tcp(7010).unwrap();
    let echo_v4 = spawn_echo_once(listener_v4);
    let mut s_v4 = stack_a
        .connect_tcp("10.30.0.2:7010".parse().unwrap(), TcpOptions::default())
        .await
        .unwrap();
    let blob = patterned_bytes(16 * 1024);
    write_all(&mut s_v4, &blob).await.unwrap();
    shutdown_write(&mut s_v4).await.unwrap();
    let got_v4 = read_to_end(&mut s_v4).await.unwrap();
    echo_v4.await.unwrap().unwrap();
    assert_eq!(got_v4, blob);
    assert_eq!(max_v4.load(Ordering::Relaxed), MTU);

    // 3. IPv6 TCP write > MTU verifies MSS = MTU - 60 => full IP packet = MTU.
    let listener_v6 = stack_b.listen_tcp(7011).unwrap();
    let echo_v6 = spawn_echo_once(listener_v6);
    let mut s_v6 = stack_a
        .connect_tcp("[fd00:1234::2]:7011".parse().unwrap(), TcpOptions::default())
        .await
        .unwrap();
    write_all(&mut s_v6, &blob).await.unwrap();
    shutdown_write(&mut s_v6).await.unwrap();
    let got_v6 = read_to_end(&mut s_v6).await.unwrap();
    echo_v6.await.unwrap().unwrap();
    assert_eq!(got_v6, blob);
    assert_eq!(max_v6.load(Ordering::Relaxed), MTU);

    drop(s_v4);
    drop(s_v6);
    stack_a.shutdown();
    stack_b.shutdown();
    drop(stack_a);
    drop(stack_b);
    let _ = (fwd_ab, fwd_ba);
}

#[tokio::test]
async fn connect_timeout_family_fast_fail_and_drop_after_driver_stop() {
    let (tx_ab, _rx_ab_blackhole) = mpsc::channel(16);
    let (_tx_ba_unused, rx_ba) = mpsc::channel(16);
    let stack = NetStack::spawn(
        StackConfig {
            addresses: vec![IpCidr::v4(Ipv4Addr::new(10, 40, 0, 1), 24)],
            mtu: 1400,
        },
        rx_ba,
        tx_ab,
    );

    // IPv6 dial on an IPv4-only VPN fails fast.
    let v6_err = stack
        .connect_tcp("[fd00::2]:443".parse().unwrap(), TcpOptions::default())
        .await
        .expect_err("IPv6 dial on IPv4-only stack must fail fast");
    assert_eq!(v6_err.kind(), io::ErrorKind::AddrNotAvailable);

    // Blackholed outbound SYN times out with ErrorKind::TimedOut.
    let timeout_err = stack
        .connect_tcp(
            "10.40.0.2:443".parse().unwrap(),
            TcpOptions {
                connect_timeout: Duration::from_millis(80),
                ..TcpOptions::default()
            },
        )
        .await
        .expect_err("blackholed connect must time out");
    assert_eq!(timeout_err.kind(), io::ErrorKind::TimedOut);

    // Re-IP via set_addresses updates active addresses; Drop after driver shutdown aborts cleanly.
    let (a, b) = make_pair(64, 1400);
    a.set_addresses(vec![IpCidr::v4(Ipv4Addr::new(10, 99, 0, 1), 24)]);
    b.set_addresses(vec![IpCidr::v4(Ipv4Addr::new(10, 99, 0, 2), 24)]);
    let listener = b.listen_tcp(7020).unwrap();
    let accept_task = tokio::spawn(async move { listener.accept().await.unwrap() });
    let stream = a
        .connect_tcp("10.99.0.2:7020".parse().unwrap(), TcpOptions::default())
        .await
        .unwrap();
    let (_srv_stream, peer) = accept_task.await.unwrap();
    assert_eq!(peer.ip(), std::net::IpAddr::V4(Ipv4Addr::new(10, 99, 0, 1)));

    a.shutdown();
    tokio::task::yield_now().await;
    drop(stream);
}

/// A VPN that loses the first packet after coming up must not cost a full
/// SYN retransmission timeout: a second SYN goes out after 300 ms.
#[tokio::test]
async fn lost_first_syn_connects_without_waiting_a_full_rto() {
    let (tx_ab, mut rx_ab_raw) = mpsc::channel::<Vec<u8>>(64);
    let (tx_ab_fwd, rx_ab) = mpsc::channel(64);
    let (tx_ba, rx_ba) = mpsc::channel(64);
    // A → B wire that drops the very first packet (the first SYN).
    tokio::spawn(async move {
        let mut first = true;
        while let Some(pkt) = rx_ab_raw.recv().await {
            if std::mem::take(&mut first) {
                continue;
            }
            if tx_ab_fwd.send(pkt).await.is_err() {
                break;
            }
        }
    });
    let a = NetStack::spawn(
        StackConfig { addresses: vec![IpCidr::v4(Ipv4Addr::new(10, 20, 0, 1), 24)], mtu: 1500 },
        rx_ba,
        tx_ab,
    );
    let b = NetStack::spawn(
        StackConfig { addresses: vec![IpCidr::v4(Ipv4Addr::new(10, 20, 0, 2), 24)], mtu: 1500 },
        rx_ab,
        tx_ba,
    );
    let listener = b.listen_tcp(7000).unwrap();
    let accept = tokio::spawn(async move { listener.accept().await.map(|_| ()) });
    let started = std::time::Instant::now();
    let _stream = a
        .connect_tcp(SocketAddr::from((Ipv4Addr::new(10, 20, 0, 2), 7000)), TcpOptions::default())
        .await
        .unwrap();
    let took = started.elapsed();
    assert!(took < Duration::from_millis(900), "took {took:?}");
    accept.await.unwrap().unwrap();
}
