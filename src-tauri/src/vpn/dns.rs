//! A minimal DNS client for names only a VPN's own name servers know. Queries
//! go over UDP through the VPN's userspace stack, never through the OS.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use protunel_netstack::NetStack;

const QUERY_TIMEOUT: Duration = Duration::from_secs(2);

/// An `A` query for `name` with transaction id `id`.
pub fn build_query(id: u16, name: &str) -> Option<Vec<u8>> {
    let mut q = Vec::with_capacity(32 + name.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00]); // standard query, recursion desired
    q.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]); // 1 question
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&[0, 1, 0, 1]); // type A, class IN
    (q.len() <= 512).then_some(q)
}

/// Skips a (possibly compressed) name; returns the offset after it.
fn skip_name(msg: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let len = *msg.get(at)? as usize;
        if len == 0 {
            return Some(at + 1);
        }
        if len & 0xC0 == 0xC0 {
            return Some(at + 2);
        }
        at += 1 + len;
    }
}

/// The first `A` record of a reply to query `id`, if any.
pub fn parse_reply(id: u16, msg: &[u8]) -> Option<Ipv4Addr> {
    if msg.len() < 12 || u16::from_be_bytes([msg[0], msg[1]]) != id || msg[2] & 0x80 == 0 {
        return None;
    }
    if msg[3] & 0x0F != 0 {
        return None; // NXDOMAIN, SERVFAIL…
    }
    let qd = u16::from_be_bytes([msg[4], msg[5]]);
    let an = u16::from_be_bytes([msg[6], msg[7]]);
    let mut at = 12;
    for _ in 0..qd {
        at = skip_name(msg, at)? + 4;
    }
    for _ in 0..an {
        at = skip_name(msg, at)?;
        let rtype = u16::from_be_bytes([*msg.get(at)?, *msg.get(at + 1)?]);
        let rdlen = u16::from_be_bytes([*msg.get(at + 8)?, *msg.get(at + 9)?]) as usize;
        let data = at + 10;
        if rtype == 1 && rdlen == 4 {
            let b = msg.get(data..data + 4)?;
            return Some(Ipv4Addr::new(b[0], b[1], b[2], b[3]));
        }
        at = data + rdlen;
    }
    None
}

/// Asks each server in turn through `stack`; the first answer wins.
pub async fn resolve(stack: &NetStack, servers: &[IpAddr], name: &str) -> Option<IpAddr> {
    let id: u16 = rand::random();
    let query = build_query(id, name)?;
    for server in servers {
        let Ok(sock) = stack.udp_socket() else { return None };
        let target = SocketAddr::new(*server, 53);
        if sock.send_to(&query, target).await.is_err() {
            continue;
        }
        let mut buf = [0u8; 1500];
        let answer = tokio::time::timeout(QUERY_TIMEOUT, async {
            loop {
                let (n, from) = sock.recv_from(&mut buf).await.ok()?;
                if from.ip() == *server {
                    return Some(parse_reply(id, &buf[..n]));
                }
            }
        })
        .await;
        if let Ok(Some(Some(ip))) = answer {
            return Some(IpAddr::V4(ip));
        }
    }
    None
}

/// Whether `host` falls under one of a VPN's search domains.
pub fn in_domains(host: &str, domains: &[String]) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    domains.iter().any(|d| {
        let d = d.trim_start_matches('.').trim_end_matches('.').to_ascii_lowercase();
        !d.is_empty() && (host == d || host.ends_with(&format!(".{d}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_layout() {
        let q = build_query(0x1234, "app.corp.example").unwrap();
        assert_eq!(&q[..2], &[0x12, 0x34]);
        assert_eq!(&q[12..16], &[3, b'a', b'p', b'p']);
        assert_eq!(&q[q.len() - 4..], &[0, 1, 0, 1]);
        assert!(build_query(1, "a..b").is_none());
    }

    #[test]
    fn reads_a_record_after_cname_with_compression() {
        let mut q = build_query(7, "www.corp.example").unwrap();
        q[2] = 0x81; // response
        q[3] = 0x80;
        q[7] = 2; // two answers
        // CNAME pointing back at the question name (pointer 0xC00C).
        q.extend_from_slice(&[0xC0, 0x0C, 0, 5, 0, 1, 0, 0, 0, 60, 0, 2, 0xC0, 0x0C]);
        // A record.
        q.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 20, 30, 40]);
        assert_eq!(parse_reply(7, &q), Some(Ipv4Addr::new(10, 20, 30, 40)));
        assert_eq!(parse_reply(8, &q), None);
    }

    #[test]
    fn nxdomain_is_none() {
        let mut q = build_query(9, "nope.example").unwrap();
        q[2] = 0x81;
        q[3] = 0x83;
        assert_eq!(parse_reply(9, &q), None);
    }

    #[test]
    fn domain_suffix() {
        let d = vec!["corp.example".to_string()];
        assert!(in_domains("a.corp.example", &d));
        assert!(in_domains("CORP.example.", &d));
        assert!(!in_domains("xcorp.example", &d));
    }
}
