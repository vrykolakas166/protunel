use std::collections::BTreeMap;
use std::net::IpAddr;

use ipnet::{Ipv4Net, Ipv6Net};
use serde::{Deserialize, Serialize};

/// Transport protocol for an OpenVPN remote endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Proto {
    Udp,
    Tcp,
}

/// Virtual device type requested by the profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DevType {
    Tun,
    Tap,
}

/// Required extended key usage for the remote peer certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteCertTls {
    Server,
    Client,
}

/// A resolved OpenVPN remote endpoint (`remote` directive combined with global `port`/`proto`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remote {
    pub host: String,
    pub port: u16,
    pub proto: Proto,
}

/// CIDR network for an IPv4 or IPv6 route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "family", content = "cidr", rename_all = "lowercase")]
pub enum RouteNetwork {
    V4(Ipv4Net),
    V6(Ipv6Net),
}

/// Gateway specification on a `route` or `route-ipv6` directive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum RouteGateway {
    VpnGateway,
    NetGateway,
    RemoteHost,
    Ip(IpAddr),
}

/// A static route declared in the profile via `route` or `route-ipv6`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub network: RouteNetwork,
    pub gateway: Option<RouteGateway>,
    pub metric: Option<u32>,
}

/// DNS settings extracted from `dhcp-option` directives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DhcpOptions {
    pub dns: Vec<IpAddr>,
    pub domain: Option<String>,
    pub domain_search: Vec<String>,
}

/// Peer certificate subject/CN verification rule (`verify-x509-name`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyX509Name {
    pub name: String,
    pub match_type: Option<String>,
}

/// External file referenced by a profile directive. Listed only; never read by this crate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalFile {
    pub directive: String,
    pub path: String,
}

/// Parsed representation of an OpenVPN `.ovpn` profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub client: bool,
    pub remotes: Vec<Remote>,
    pub remote_random: bool,
    pub dev: Option<DevType>,
    pub cipher: Option<String>,
    pub data_ciphers: Vec<String>,
    pub data_ciphers_fallback: Option<String>,
    pub auth: Option<String>,
    pub route_nopull: bool,
    pub routes: Vec<Route>,
    pub dhcp_options: DhcpOptions,
    pub key_direction: Option<u8>,
    pub auth_user_pass: bool,
    pub compress: Option<String>,
    pub comp_lzo: Option<String>,
    pub remote_cert_tls: Option<RemoteCertTls>,
    pub verify_x509_name: Option<VerifyX509Name>,
    pub inline_blocks: BTreeMap<String, String>,
    pub external_files: Vec<ExternalFile>,
    pub unknown_directives: Vec<String>,
    pub unsupported: Vec<String>,
}
