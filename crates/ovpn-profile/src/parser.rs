use std::net::{IpAddr, Ipv4Addr};

use ipnet::{Ipv4Net, Ipv6Net};

use crate::error::ParseError;
use crate::lexer::{lex, Item};
use crate::model::{
    DevType, ExternalFile, Profile, Proto, Remote, RemoteCertTls, Route, RouteGateway,
    RouteNetwork, VerifyX509Name,
};

const DEFAULT_PORT: u16 = 1194;
const DEFAULT_PROTO: Proto = Proto::Udp;

struct RawRemote {
    host: String,
    port: Option<u16>,
    proto: Option<Proto>,
}

/// Parse an OpenVPN `.ovpn` profile from text. Never touches the filesystem.
pub fn parse(text: &str) -> Result<Profile, ParseError> {
    let items = lex(text)?;
    let mut profile = Profile::default();
    let mut default_port: Option<u16> = None;
    let mut default_proto: Option<Proto> = None;
    let mut raw_remotes: Vec<RawRemote> = Vec::new();

    for item in items {
        match item {
            Item::InlineBlock {
                start_line: _,
                tag,
                content,
            } => {
                if tag == "connection" {
                    profile.unsupported.push(
                        "<connection>: connection blocks are not supported by protunel".to_string(),
                    );
                    continue;
                }
                if tag == "auth-user-pass" {
                    profile.auth_user_pass = true;
                }
                profile.inline_blocks.insert(tag, content);
            }
            Item::Directive { line, name, args } => {
                handle_directive(
                    line,
                    &name,
                    &args,
                    &mut profile,
                    &mut default_port,
                    &mut default_proto,
                    &mut raw_remotes,
                )?;
            }
        }
    }

    let resolved_port = default_port.unwrap_or(DEFAULT_PORT);
    let resolved_proto = default_proto.unwrap_or(DEFAULT_PROTO);
    profile.remotes = raw_remotes
        .into_iter()
        .map(|r| Remote {
            host: r.host,
            port: r.port.unwrap_or(resolved_port),
            proto: r.proto.unwrap_or(resolved_proto),
        })
        .collect();

    Ok(profile)
}

fn handle_directive(
    line: usize,
    name: &str,
    args: &[String],
    profile: &mut Profile,
    default_port: &mut Option<u16>,
    default_proto: &mut Option<Proto>,
    raw_remotes: &mut Vec<RawRemote>,
) -> Result<(), ParseError> {
    match name {
        "client" => {
            profile.client = true;
        }
        "port" | "rport" => {
            let port_str = require_arg(line, name, args, 0, "port number")?;
            *default_port = Some(parse_port(line, name, port_str)?);
        }
        "proto" => {
            let proto_str = require_arg(line, name, args, 0, "protocol")?;
            *default_proto = Some(parse_proto(line, name, proto_str)?);
        }
        "remote" => {
            let host = require_arg(line, name, args, 0, "host")?.to_string();
            let port = match args.get(1) {
                Some(p) => Some(parse_port(line, name, p)?),
                None => None,
            };
            let proto = match args.get(2) {
                Some(p) => Some(parse_proto(line, name, p)?),
                None => None,
            };
            raw_remotes.push(RawRemote { host, port, proto });
        }
        "remote-random" => {
            profile.remote_random = true;
        }
        "dev" => {
            let dev_str = require_arg(line, name, args, 0, "device name")?;
            let lower = dev_str.to_ascii_lowercase();
            if lower.starts_with("tun") || lower.starts_with("utun") {
                profile.dev = Some(DevType::Tun);
            } else if lower.starts_with("tap") {
                profile.dev = Some(DevType::Tap);
                profile.unsupported.push(
                    "dev tap: Layer 2 TAP devices are not supported by protunel (only Layer 3 TUN)"
                        .to_string(),
                );
            }
        }
        "dev-type" => {
            let dt = require_arg(line, name, args, 0, "tun or tap")?;
            match dt.to_ascii_lowercase().as_str() {
                "tun" => profile.dev = Some(DevType::Tun),
                "tap" => {
                    profile.dev = Some(DevType::Tap);
                    profile.unsupported.push(
                        "dev-type tap: Layer 2 TAP devices are not supported by protunel (only Layer 3 TUN)"
                            .to_string(),
                    );
                }
                _ => {
                    return Err(ParseError::InvalidDirectiveValue {
                        line,
                        directive: name.to_string(),
                        detail: format!("expected 'tun' or 'tap', got '{dt}'"),
                    });
                }
            }
        }
        "cipher" => {
            let alg = require_arg(line, name, args, 0, "cipher name")?;
            profile.cipher = Some(alg.to_string());
        }
        "data-ciphers" | "ncp-ciphers" => {
            let list = require_arg(line, name, args, 0, "colon-separated cipher list")?;
            profile.data_ciphers = list
                .split(':')
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect();
        }
        "data-ciphers-fallback" => {
            let alg = require_arg(line, name, args, 0, "fallback cipher name")?;
            profile.data_ciphers_fallback = Some(alg.to_string());
        }
        "auth" => {
            let digest = require_arg(line, name, args, 0, "digest algorithm")?;
            profile.auth = Some(digest.to_string());
        }
        "route-nopull" => {
            profile.route_nopull = true;
        }
        "route" => {
            let route = parse_ipv4_route(line, args)?;
            profile.routes.push(route);
        }
        "route-ipv6" => {
            let route = parse_ipv6_route(line, args)?;
            profile.routes.push(route);
        }
        "dhcp-option" => {
            parse_dhcp_option(line, args, profile)?;
        }
        "key-direction" => {
            let dir_str = require_arg(line, name, args, 0, "0, 1, or bidirectional")?;
            profile.key_direction = parse_key_direction(line, name, dir_str)?;
        }
        "auth-user-pass" => {
            profile.auth_user_pass = true;
            if let Some(path) = args.first() {
                if !is_inline_placeholder(path) && !path.eq_ignore_ascii_case("stdin") {
                    profile.external_files.push(ExternalFile {
                        directive: name.to_string(),
                        path: path.clone(),
                    });
                }
            }
        }
        "compress" => {
            let alg = args.first().cloned().unwrap_or_default();
            profile.compress = Some(alg);
        }
        "comp-lzo" => {
            let mode = args
                .first()
                .cloned()
                .unwrap_or_else(|| "adaptive".to_string());
            profile.comp_lzo = Some(mode);
        }
        "remote-cert-tls" => {
            let kind = require_arg(line, name, args, 0, "server or client")?;
            match kind {
                "server" => profile.remote_cert_tls = Some(RemoteCertTls::Server),
                "client" => profile.remote_cert_tls = Some(RemoteCertTls::Client),
                _ => {
                    return Err(ParseError::InvalidDirectiveValue {
                        line,
                        directive: name.to_string(),
                        detail: format!("expected 'server' or 'client', got '{kind}'"),
                    });
                }
            }
        }
        "verify-x509-name" => {
            let x509_name = require_arg(line, name, args, 0, "certificate name")?.to_string();
            let match_type = args.get(1).cloned();
            profile.verify_x509_name = Some(VerifyX509Name {
                name: x509_name,
                match_type,
            });
        }
        "ca" | "cert" | "key" | "tls-crypt" | "tls-crypt-v2" | "pkcs12" | "extra-certs"
        | "crl-verify" | "dh" => {
            let path = require_arg(line, name, args, 0, "file path")?;
            if !is_inline_placeholder(path) {
                profile.external_files.push(ExternalFile {
                    directive: name.to_string(),
                    path: path.to_string(),
                });
            }
        }
        "tls-auth" | "secret" => {
            let path = require_arg(line, name, args, 0, "file path")?;
            if !is_inline_placeholder(path) {
                profile.external_files.push(ExternalFile {
                    directive: name.to_string(),
                    path: path.to_string(),
                });
            }
            if let Some(dir_str) = args.get(1) {
                profile.key_direction = parse_key_direction(line, name, dir_str)?;
            }
        }
        "http-proxy-user-pass" => {
            if let Some(path) = args.first() {
                if !is_inline_placeholder(path) && !path.eq_ignore_ascii_case("stdin") {
                    profile.external_files.push(ExternalFile {
                        directive: name.to_string(),
                        path: path.clone(),
                    });
                }
            }
        }
        "up" | "down" | "route-up" | "route-pre-down" | "ipchange" | "client-connect"
        | "client-disconnect" | "learn-address" | "auth-user-pass-verify" | "tls-verify"
        | "script-security" => {
            profile.unsupported.push(format!(
                "{name}: external scripts are not supported by protunel"
            ));
        }
        "plugin" => {
            profile.unsupported.push(
                "plugin: native OpenVPN plugins are not supported by protunel".to_string(),
            );
        }
        "management"
        | "management-client"
        | "management-hold"
        | "management-query-passwords"
        | "management-signal"
        | "management-forget-disconnect"
        | "management-up-down"
        | "management-client-auth"
        | "management-client-pf"
        | "management-client-user"
        | "management-client-group" => {
            profile.unsupported.push(format!(
                "{name}: OpenVPN management interface is not supported by protunel"
            ));
        }
        "config" => {
            profile.unsupported.push(
                "config: including external config files is not supported by protunel".to_string(),
            );
        }
        other if is_known_benign_directive(other) => {}
        other => {
            profile.unknown_directives.push(other.to_string());
        }
    }

    Ok(())
}

fn require_arg<'a>(
    line: usize,
    directive: &str,
    args: &'a [String],
    index: usize,
    detail: &str,
) -> Result<&'a str, ParseError> {
    args.get(index)
        .map(String::as_str)
        .ok_or_else(|| ParseError::MissingArgument {
            line,
            directive: directive.to_string(),
            detail: detail.to_string(),
        })
}

fn parse_port(line: usize, directive: &str, raw: &str) -> Result<u16, ParseError> {
    let port = raw.parse::<u16>().map_err(|_| ParseError::InvalidDirectiveValue {
        line,
        directive: directive.to_string(),
        detail: format!("invalid port '{raw}'"),
    })?;
    if port == 0 {
        return Err(ParseError::InvalidDirectiveValue {
            line,
            directive: directive.to_string(),
            detail: "port must be between 1 and 65535".to_string(),
        });
    }
    Ok(port)
}

fn parse_proto(line: usize, directive: &str, raw: &str) -> Result<Proto, ParseError> {
    match raw.to_ascii_lowercase().as_str() {
        "udp" | "udp4" | "udp6" => Ok(Proto::Udp),
        "tcp" | "tcp4" | "tcp6" | "tcp-client" | "tcp4-client" | "tcp6-client" | "tcp-server"
        | "tcp4-server" | "tcp6-server" => Ok(Proto::Tcp),
        _ => Err(ParseError::InvalidDirectiveValue {
            line,
            directive: directive.to_string(),
            detail: format!("unsupported protocol '{raw}'"),
        }),
    }
}

fn parse_key_direction(line: usize, directive: &str, raw: &str) -> Result<Option<u8>, ParseError> {
    match raw {
        "0" => Ok(Some(0)),
        "1" => Ok(Some(1)),
        "bidirectional" => Ok(None),
        _ => Err(ParseError::InvalidDirectiveValue {
            line,
            directive: directive.to_string(),
            detail: format!("expected '0', '1', or 'bidirectional', got '{raw}'"),
        }),
    }
}

fn parse_ipv4_route(line: usize, args: &[String]) -> Result<Route, ParseError> {
    let net_arg = require_arg(line, "route", args, 0, "network address")?;

    let (network, gw_idx, metric_idx) = if net_arg.contains('/') {
        let net = net_arg
            .parse::<Ipv4Net>()
            .map_err(|_| ParseError::InvalidDirectiveValue {
                line,
                directive: "route".to_string(),
                detail: format!("invalid IPv4 CIDR '{net_arg}'"),
            })?
            .trunc();
        (net, 1usize, 2usize)
    } else {
        let addr = net_arg
            .parse::<Ipv4Addr>()
            .map_err(|_| ParseError::InvalidDirectiveValue {
                line,
                directive: "route".to_string(),
                detail: format!("invalid IPv4 address '{net_arg}'"),
            })?;
        let prefix = match args.get(1).map(String::as_str) {
            None | Some("default") => 32u8,
            Some(mask_str) => parse_ipv4_netmask_prefix(line, mask_str)?,
        };
        let net = Ipv4Net::new(addr, prefix)
            .map_err(|_| ParseError::InvalidDirectiveValue {
                line,
                directive: "route".to_string(),
                detail: format!("invalid IPv4 prefix length {prefix}"),
            })?
            .trunc();
        (net, 2usize, 3usize)
    };

    let gateway = match args.get(gw_idx).map(String::as_str) {
        Some(gw) => parse_gateway(line, "route", gw)?,
        None => None,
    };
    let metric = match args.get(metric_idx).map(String::as_str) {
        Some(m) => parse_metric(line, "route", m)?,
        None => None,
    };

    Ok(Route {
        network: RouteNetwork::V4(network),
        gateway,
        metric,
    })
}

fn parse_ipv4_netmask_prefix(line: usize, mask_str: &str) -> Result<u8, ParseError> {
    let mask = mask_str
        .parse::<Ipv4Addr>()
        .map_err(|_| ParseError::InvalidDirectiveValue {
            line,
            directive: "route".to_string(),
            detail: format!("invalid IPv4 netmask '{mask_str}'"),
        })?;
    let bits = u32::from(mask);
    let prefix = bits.leading_ones() as u8;
    let expected = if prefix == 0 {
        0u32
    } else {
        !0u32 << (32 - prefix)
    };
    if bits != expected {
        return Err(ParseError::InvalidDirectiveValue {
            line,
            directive: "route".to_string(),
            detail: format!("non-contiguous IPv4 netmask '{mask_str}'"),
        });
    }
    Ok(prefix)
}

fn parse_ipv6_route(line: usize, args: &[String]) -> Result<Route, ParseError> {
    let cidr_arg = require_arg(line, "route-ipv6", args, 0, "IPv6 CIDR")?;
    let net = cidr_arg
        .parse::<Ipv6Net>()
        .map_err(|_| ParseError::InvalidDirectiveValue {
            line,
            directive: "route-ipv6".to_string(),
            detail: format!("invalid IPv6 CIDR '{cidr_arg}'"),
        })?
        .trunc();

    let gateway = match args.get(1).map(String::as_str) {
        Some(gw) => parse_gateway(line, "route-ipv6", gw)?,
        None => None,
    };
    let metric = match args.get(2).map(String::as_str) {
        Some(m) => parse_metric(line, "route-ipv6", m)?,
        None => None,
    };

    Ok(Route {
        network: RouteNetwork::V6(net),
        gateway,
        metric,
    })
}

fn parse_gateway(
    line: usize,
    directive: &str,
    raw: &str,
) -> Result<Option<RouteGateway>, ParseError> {
    match raw {
        "default" => Ok(None),
        "vpn_gateway" => Ok(Some(RouteGateway::VpnGateway)),
        "net_gateway" => Ok(Some(RouteGateway::NetGateway)),
        "remote_host" => Ok(Some(RouteGateway::RemoteHost)),
        other => {
            let ip = other
                .parse::<IpAddr>()
                .map_err(|_| ParseError::InvalidDirectiveValue {
                    line,
                    directive: directive.to_string(),
                    detail: format!("invalid route gateway '{other}'"),
                })?;
            Ok(Some(RouteGateway::Ip(ip)))
        }
    }
}

fn parse_metric(line: usize, directive: &str, raw: &str) -> Result<Option<u32>, ParseError> {
    if raw == "default" {
        return Ok(None);
    }
    raw.parse::<u32>()
        .map(Some)
        .map_err(|_| ParseError::InvalidDirectiveValue {
            line,
            directive: directive.to_string(),
            detail: format!("invalid route metric '{raw}'"),
        })
}

fn parse_dhcp_option(
    line: usize,
    args: &[String],
    profile: &mut Profile,
) -> Result<(), ParseError> {
    let opt = require_arg(line, "dhcp-option", args, 0, "option type")?;
    match opt.to_ascii_uppercase().as_str() {
        "DNS" => {
            let ip_str = require_arg(line, "dhcp-option", args, 1, "DNS server IP")?;
            let ip = ip_str
                .parse::<IpAddr>()
                .map_err(|_| ParseError::InvalidDirectiveValue {
                    line,
                    directive: "dhcp-option".to_string(),
                    detail: format!("invalid DNS IP '{ip_str}'"),
                })?;
            profile.dhcp_options.dns.push(ip);
        }
        "DOMAIN" => {
            let domain = require_arg(line, "dhcp-option", args, 1, "domain name")?;
            profile.dhcp_options.domain = Some(domain.to_string());
        }
        "DOMAIN-SEARCH" => {
            let domain = require_arg(line, "dhcp-option", args, 1, "search domain")?;
            profile.dhcp_options.domain_search.push(domain.to_string());
        }
        _ => {}
    }
    Ok(())
}

fn is_inline_placeholder(value: &str) -> bool {
    value == "[inline]"
}

fn is_known_benign_directive(name: &str) -> bool {
    matches!(
        name,
        "tls-client"
            | "pull"
            | "resolv-retry"
            | "nobind"
            | "bind"
            | "local"
            | "lport"
            | "float"
            | "persist-key"
            | "persist-tun"
            | "persist-local-ip"
            | "persist-remote-ip"
            | "verb"
            | "mute"
            | "mute-replay-warnings"
            | "status"
            | "log"
            | "log-append"
            | "keepalive"
            | "ping"
            | "ping-restart"
            | "ping-exit"
            | "ping-timer-rem"
            | "inactive"
            | "hand-window"
            | "tran-window"
            | "connect-retry"
            | "connect-retry-max"
            | "connect-timeout"
            | "server-poll-timeout"
            | "explicit-exit-notify"
            | "tun-mtu"
            | "tun-mtu-extra"
            | "link-mtu"
            | "mssfix"
            | "fragment"
            | "sndbuf"
            | "rcvbuf"
            | "fast-io"
            | "socket-flags"
            | "tcp-nodelay"
            | "setenv"
            | "setenv-safe"
            | "ignore-unknown-option"
            | "block-outside-dns"
            | "register-dns"
            | "allow-pull-fqdn"
            | "redirect-gateway"
            | "redirect-private"
            | "route-delay"
            | "route-metric"
            | "route-method"
            | "route-gateway"
            | "max-routes"
            | "pull-filter"
            | "ifconfig"
            | "ifconfig-ipv6"
            | "topology"
            | "ns-cert-type"
            | "tls-version-min"
            | "tls-version-max"
            | "tls-cipher"
            | "tls-ciphersuites"
            | "reneg-sec"
            | "reneg-bytes"
            | "reneg-pkts"
            | "auth-nocache"
            | "auth-retry"
            | "static-challenge"
            | "http-proxy"
            | "http-proxy-retry"
            | "http-proxy-option"
            | "socks-proxy"
            | "socks-proxy-retry"
            | "user"
            | "group"
            | "chroot"
            | "daemon"
            | "machine-readable-output"
            | "allow-compression"
            | "ncp-disable"
            | "disable-occ"
            | "opt-verify"
            | "remote-cert-ku"
            | "remote-cert-eku"
            | "x509-track"
            | "x509-username-field"
            | "prng"
            | "engine"
            | "keysize"
            | "replay-window"
            | "mlock"
            | "nice"
            | "shaper"
            | "passtos"
            | "mark"
            | "dev-node"
            | "windows-driver"
            | "ip-win32"
            | "dhcp-renew"
            | "dhcp-release"
            | "tap-sleep"
            | "pause-exit"
            | "service"
            | "show-net-up"
            | "client-nat"
            | "push-peer-info"
            | "session-timeout"
    )
}
