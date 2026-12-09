//! Raw Layer-3 ICMPv4 and ICMPv6 Echo Request/Reply codecs for conformance ping checks.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const ICMP_PAYLOAD: &[u8] = b"protunel-ping-v1";

fn internet_checksum(mut sum: u32, data: &[u8]) -> u16 {
    let mut chunks = data.chunks_exact(2);
    for pair in &mut chunks {
        sum += u16::from_be_bytes([pair[0], pair[1]]) as u32;
    }
    if let Some(&last) = chunks.remainder().first() {
        sum += (last as u32) << 8;
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// Builds a raw Layer-3 IPv4 + ICMP Echo Request packet.
pub fn build_icmpv4_echo_request(
    src: Ipv4Addr,
    dst: Ipv4Addr,
    id: u16,
    seq: u16,
) -> Vec<u8> {
    let icmp_len = 8 + ICMP_PAYLOAD.len();
    let total_len = 20 + icmp_len;
    let mut pkt = vec![0u8; total_len];

    // IPv4 header (20 bytes)
    pkt[0] = 0x45; // version 4, IHL 5
    pkt[1] = 0x00;
    pkt[2..4].copy_from_slice(&(total_len as u16).to_be_bytes());
    pkt[4..6].copy_from_slice(&seq.to_be_bytes());
    pkt[6..8].copy_from_slice(&0u16.to_be_bytes());
    pkt[8] = 64; // TTL
    pkt[9] = 1; // ICMP
    pkt[12..16].copy_from_slice(&src.octets());
    pkt[16..20].copy_from_slice(&dst.octets());
    let ip_cksum = internet_checksum(0, &pkt[0..20]);
    pkt[10..12].copy_from_slice(&ip_cksum.to_be_bytes());

    // ICMPv4 Echo Request (type=8, code=0)
    pkt[20] = 8;
    pkt[21] = 0;
    pkt[24..26].copy_from_slice(&id.to_be_bytes());
    pkt[26..28].copy_from_slice(&seq.to_be_bytes());
    pkt[28..].copy_from_slice(ICMP_PAYLOAD);
    let icmp_cksum = internet_checksum(0, &pkt[20..]);
    pkt[22..24].copy_from_slice(&icmp_cksum.to_be_bytes());

    pkt
}

/// Builds a raw Layer-3 IPv6 + ICMPv6 Echo Request packet.
pub fn build_icmpv6_echo_request(
    src: Ipv6Addr,
    dst: Ipv6Addr,
    id: u16,
    seq: u16,
) -> Vec<u8> {
    let icmp_len = 8 + ICMP_PAYLOAD.len();
    let mut pkt = vec![0u8; 40 + icmp_len];

    // IPv6 header (40 bytes)
    pkt[0] = 0x60;
    pkt[4..6].copy_from_slice(&(icmp_len as u16).to_be_bytes());
    pkt[6] = 58; // ICMPv6
    pkt[7] = 64; // Hop Limit
    pkt[8..24].copy_from_slice(&src.octets());
    pkt[24..40].copy_from_slice(&dst.octets());

    // ICMPv6 Echo Request (type=128, code=0)
    pkt[40] = 128;
    pkt[41] = 0;
    pkt[44..46].copy_from_slice(&id.to_be_bytes());
    pkt[46..48].copy_from_slice(&seq.to_be_bytes());
    pkt[48..].copy_from_slice(ICMP_PAYLOAD);

    // IPv6 pseudo-header sum
    let mut pseudo_sum: u32 = 0;
    for chunk in src.octets().chunks_exact(2) {
        pseudo_sum += u16::from_be_bytes([chunk[0], chunk[1]]) as u32;
    }
    for chunk in dst.octets().chunks_exact(2) {
        pseudo_sum += u16::from_be_bytes([chunk[0], chunk[1]]) as u32;
    }
    let len_u32 = icmp_len as u32;
    pseudo_sum += (len_u32 >> 16) + (len_u32 & 0xffff);
    pseudo_sum += 58u32;

    let icmp_cksum = internet_checksum(pseudo_sum, &pkt[40..]);
    pkt[42..44].copy_from_slice(&icmp_cksum.to_be_bytes());

    pkt
}

/// Builds an ICMPv4 or ICMPv6 Echo Request matching the address family of `src` and `dst`.
pub fn build_echo_request(src: IpAddr, dst: IpAddr, id: u16, seq: u16) -> Result<Vec<u8>, String> {
    match (src, dst) {
        (IpAddr::V4(s), IpAddr::V4(d)) => Ok(build_icmpv4_echo_request(s, d, id, seq)),
        (IpAddr::V6(s), IpAddr::V6(d)) => Ok(build_icmpv6_echo_request(s, d, id, seq)),
        _ => Err("source and destination IP address families do not match".to_string()),
    }
}

/// Parsed fields of an ICMPv4/ICMPv6 Echo Reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EchoReply {
    pub src: IpAddr,
    pub dst: IpAddr,
    pub id: u16,
    pub seq: u16,
}

/// Attempts to parse a raw Layer-3 IP packet as an ICMPv4 or ICMPv6 Echo Reply.
pub fn parse_echo_reply(pkt: &[u8]) -> Option<EchoReply> {
    let first = *pkt.first()?;
    match first >> 4 {
        4 => {
            if pkt.len() < 28 {
                return None;
            }
            let ihl = ((first & 0x0f) as usize) * 4;
            if ihl < 20 || pkt.len() < ihl + 8 {
                return None;
            }
            if pkt[9] != 1 {
                return None;
            }
            let icmp = &pkt[ihl..];
            if icmp[0] != 0 || icmp[1] != 0 {
                return None;
            }
            let src = Ipv4Addr::new(pkt[12], pkt[13], pkt[14], pkt[15]);
            let dst = Ipv4Addr::new(pkt[16], pkt[17], pkt[18], pkt[19]);
            let id = u16::from_be_bytes([icmp[4], icmp[5]]);
            let seq = u16::from_be_bytes([icmp[6], icmp[7]]);
            Some(EchoReply {
                src: IpAddr::V4(src),
                dst: IpAddr::V4(dst),
                id,
                seq,
            })
        }
        6 => {
            if pkt.len() < 48 || pkt[6] != 58 {
                return None;
            }
            let icmp = &pkt[40..];
            if icmp[0] != 129 || icmp[1] != 0 {
                return None;
            }
            let mut src_bytes = [0u8; 16];
            let mut dst_bytes = [0u8; 16];
            src_bytes.copy_from_slice(&pkt[8..24]);
            dst_bytes.copy_from_slice(&pkt[24..40]);
            let id = u16::from_be_bytes([icmp[4], icmp[5]]);
            let seq = u16::from_be_bytes([icmp[6], icmp[7]]);
            Some(EchoReply {
                src: IpAddr::V6(Ipv6Addr::from(src_bytes)),
                dst: IpAddr::V6(Ipv6Addr::from(dst_bytes)),
                id,
                seq,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_icmpv4_and_parses_reply() {
        let src = Ipv4Addr::new(10, 8, 0, 2);
        let dst = Ipv4Addr::new(10, 8, 0, 1);
        let mut pkt = build_icmpv4_echo_request(src, dst, 0x1234, 3);
        assert_eq!(internet_checksum(0, &pkt[0..20]), 0);
        assert_eq!(internet_checksum(0, &pkt[20..]), 0);

        // Convert to echo reply (swap src/dst, type=0)
        pkt[12..16].copy_from_slice(&dst.octets());
        pkt[16..20].copy_from_slice(&src.octets());
        pkt[20] = 0;

        let reply = parse_echo_reply(&pkt).unwrap();
        assert_eq!(reply.src, IpAddr::V4(dst));
        assert_eq!(reply.dst, IpAddr::V4(src));
        assert_eq!(reply.id, 0x1234);
        assert_eq!(reply.seq, 3);
    }

    #[test]
    fn builds_valid_icmpv6_and_parses_reply() {
        let src: Ipv6Addr = "fd00::2".parse().unwrap();
        let dst: Ipv6Addr = "fd00::1".parse().unwrap();
        let mut pkt = build_icmpv6_echo_request(src, dst, 0xabcd, 4);
        assert_eq!(pkt[0] >> 4, 6);
        assert_eq!(pkt[6], 58);

        // Convert to echo reply (swap src/dst, type=129)
        pkt[8..24].copy_from_slice(&dst.octets());
        pkt[24..40].copy_from_slice(&src.octets());
        pkt[40] = 129;

        let reply = parse_echo_reply(&pkt).unwrap();
        assert_eq!(reply.src, IpAddr::V6(dst));
        assert_eq!(reply.dst, IpAddr::V6(src));
        assert_eq!(reply.id, 0xabcd);
        assert_eq!(reply.seq, 4);
    }
}
