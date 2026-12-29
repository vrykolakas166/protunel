//! Sends this machine's DNS questions to the forwarder, for machines without
//! systemd-resolved. An nftables table that belongs to our socket: the kernel
//! removes it when the socket closes, however this process ends, so a crash
//! never leaves the machine without DNS.

use std::net::{IpAddr, SocketAddr};

use super::dns::MARK;
use super::netlink::{Batch, Netlink};

const TABLE: &str = "protunel_dns";
const CHAIN: &str = "output";

// linux/netfilter/nf_tables.h
const SUBSYSTEM: u16 = 10;
const NEW_TABLE: u16 = SUBSYSTEM << 8;
const NEW_CHAIN: u16 = SUBSYSTEM << 8 | 3;
const NEW_RULE: u16 = SUBSYSTEM << 8 | 6;
const BATCH_BEGIN: u16 = 0x10;
const BATCH_END: u16 = 0x11;
const FAMILY_INET: u8 = 1;
const OWNER: u32 = 2;
const HOOK_OUTPUT: u32 = 3;
/// Where destinations are rewritten.
const PRIORITY: i32 = -100;
const REGISTER: u32 = 1;
const META_MARK: u32 = 3;
const META_FAMILY: u32 = 15;
const META_PROTOCOL: u32 = 16;
const NETWORK_HEADER: u32 = 1;
const TRANSPORT_HEADER: u32 = 2;

pub struct Redirect {
    _owner: Netlink,
}

impl Redirect {
    /// UDP questions to each server go to this machine's own `port` for its
    /// kind of address, unless they carry the forwarder's mark.
    pub fn new(servers: &[SocketAddr], port_v4: u16, port_v6: Option<u16>) -> Result<Self, String> {
        let netlink = Netlink::open(libc::NETLINK_NETFILTER).map_err(|e| format!("nftables: {e}"))?;
        let mut batch = Batch::default();
        let ends = |batch: &mut Batch, kind| batch.message(kind, 0, &[0, 0, (SUBSYSTEM >> 8) as u8, SUBSYSTEM as u8]);
        let body = [FAMILY_INET, 0, 0, 0];
        ends(&mut batch, BATCH_BEGIN);
        batch.message(NEW_TABLE, libc::NLM_F_CREATE | libc::NLM_F_EXCL | libc::NLM_F_ACK, &body);
        batch.text(1, TABLE);
        batch.number(2, OWNER);
        batch.message(NEW_CHAIN, libc::NLM_F_CREATE | libc::NLM_F_EXCL | libc::NLM_F_ACK, &body);
        batch.text(1, TABLE);
        batch.text(3, CHAIN);
        batch.nest(4, |hook| {
            hook.number(1, HOOK_OUTPUT);
            hook.number(2, PRIORITY as u32);
        });
        batch.text(7, "nat");
        let mut answers = 2;
        for server in servers {
            let (family, offset, address, port) = match server.ip() {
                IpAddr::V4(ip) => (libc::NFPROTO_IPV4, 16, ip.octets().to_vec(), port_v4),
                IpAddr::V6(ip) => match port_v6 {
                    Some(port) => (libc::NFPROTO_IPV6, 24, ip.octets().to_vec(), port),
                    None => continue,
                },
            };
            batch.message(NEW_RULE, libc::NLM_F_CREATE | libc::NLM_F_APPEND | libc::NLM_F_ACK, &body);
            batch.text(1, TABLE);
            batch.text(2, CHAIN);
            batch.nest(4, |rule| {
                meta(rule, META_FAMILY);
                compare(rule, true, &[family as u8]);
                meta(rule, META_MARK);
                compare(rule, false, &MARK.to_ne_bytes());
                meta(rule, META_PROTOCOL);
                compare(rule, true, &[libc::IPPROTO_UDP as u8]);
                payload(rule, NETWORK_HEADER, offset, address.len() as u32);
                compare(rule, true, &address);
                payload(rule, TRANSPORT_HEADER, 2, 2);
                compare(rule, true, &server.port().to_be_bytes());
                expression(rule, "immediate", |e| {
                    e.number(1, REGISTER);
                    e.nest(2, |data| data.attribute(1, &port.to_be_bytes()));
                });
                expression(rule, "redir", |e| e.number(1, REGISTER));
            });
            answers += 1;
        }
        ends(&mut batch, BATCH_END);
        netlink.ask(batch, answers).map_err(|e| format!("nftables: {e}"))?;
        Ok(Self { _owner: netlink })
    }
}

fn expression(rule: &mut Batch, name: &str, fill: impl FnOnce(&mut Batch)) {
    rule.nest(1, |e| {
        e.text(1, name);
        e.nest(2, fill);
    });
}

fn meta(rule: &mut Batch, key: u32) {
    expression(rule, "meta", |e| {
        e.number(1, REGISTER);
        e.number(2, key);
    });
}

fn payload(rule: &mut Batch, header: u32, offset: u32, len: u32) {
    expression(rule, "payload", |e| {
        e.number(1, REGISTER);
        e.number(2, header);
        e.number(3, offset);
        e.number(4, len);
    });
}

fn compare(rule: &mut Batch, equal: bool, value: &[u8]) {
    expression(rule, "cmp", |e| {
        e.number(1, REGISTER);
        e.number(2, u32::from(!equal));
        e.nest(3, |data| data.attribute(1, value));
    });
}
