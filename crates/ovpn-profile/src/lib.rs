#![forbid(unsafe_code)]

mod error;
mod lexer;
mod model;
mod parser;
mod secrets;

pub use crate::error::ParseError;
pub use crate::model::{
    DevType, DhcpOptions, ExternalFile, Profile, Proto, Remote, RemoteCertTls, Route,
    RouteGateway, RouteNetwork, VerifyX509Name,
};
pub use crate::parser::parse;
pub use crate::secrets::{is_secret_block, join_secrets, split_secrets, SECRET_INLINE_BLOCKS};

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use ipnet::{Ipv4Net, Ipv6Net};

    use super::*;

    const FAKE_CA: &str = "\
-----BEGIN CERTIFICATE-----
MIIBFAKECA000000000000000000000000000000000000000000000000000001
-----END CERTIFICATE-----";

    const FAKE_CERT_WITH_TEXT: &str = "\
Certificate:
    Data:
        Version: 3 (0x2)
        Serial Number: 42 (0x2a)
        Subject: CN=fake-client.example.invalid
-----BEGIN CERTIFICATE-----
MIIBFAKECERT0000000000000000000000000000000000000000000000000002
-----END CERTIFICATE-----";

    const FAKE_KEY: &str = "\
-----BEGIN PRIVATE KEY-----
MIIEFAKEKEY00000000000000000000000000000000000000000000000000003
-----END PRIVATE KEY-----";

    const FAKE_TLS_CRYPT: &str = "\
#
# 2048 bit OpenVPN static key
#
-----BEGIN OpenVPN Static key V1-----
00112233445566778899aabbccddeeff
ffeeddccbbaa99887766554433221100
-----END OpenVPN Static key V1-----";

    fn profile_style_one() -> String {
        format!(
            "\
client
dev tun
proto tcp
remote 203.0.113.10 1195
resolv-retry infinite
nobind
persist-key
persist-tun
remote-cert-tls server
auth SHA512
;ignore-unknown-option block-outside-dns
verb 3
route-nopull
route 10.20.1.0 255.255.255.0
route 10.20.2.0 255.255.255.0
<cert>
{FAKE_CERT_WITH_TEXT}
</cert>
<key>
{FAKE_KEY}
</key>
<ca>
{FAKE_CA}
</ca>
<tls-crypt>
{FAKE_TLS_CRYPT}
</tls-crypt>
"
        )
    }

    fn profile_style_two() -> String {
        format!(
            "\
client
dev tun
proto tcp
remote 198.51.100.20 1194
resolv-retry infinite
nobind
persist-key
persist-tun
remote-cert-tls server
cipher AES-256-CBC
auth SHA512
;block-outside-dns
verb 3
route-nopull   
route 10.20.1.0 255.255.255.0   
route 10.20.2.0 255.255.255.0 
<ca>
{FAKE_CA}
</ca>
<cert>
{FAKE_CERT_WITH_TEXT}
</cert>
<key>
{FAKE_KEY}
</key>
<tls-crypt>
{FAKE_TLS_CRYPT}
</tls-crypt>
"
        )
    }

    #[test]
    fn parses_profile_style_one() {
        let text = profile_style_one();
        let profile = parse(&text).expect("style one should parse");

        assert!(profile.client);
        assert_eq!(profile.dev, Some(DevType::Tun));
        assert_eq!(
            profile.remotes,
            vec![Remote {
                host: "203.0.113.10".to_string(),
                port: 1195,
                proto: Proto::Tcp,
            }]
        );
        assert!(!profile.remote_random);
        assert_eq!(profile.remote_cert_tls, Some(RemoteCertTls::Server));
        assert_eq!(profile.auth.as_deref(), Some("SHA512"));
        assert_eq!(profile.cipher, None);
        assert!(profile.route_nopull);
        assert_eq!(
            profile.routes,
            vec![
                Route {
                    network: RouteNetwork::V4("10.20.1.0/24".parse::<Ipv4Net>().unwrap()),
                    gateway: None,
                    metric: None,
                },
                Route {
                    network: RouteNetwork::V4("10.20.2.0/24".parse::<Ipv4Net>().unwrap()),
                    gateway: None,
                    metric: None,
                },
            ]
        );
        assert_eq!(profile.inline_blocks.get("cert").map(String::as_str), Some(FAKE_CERT_WITH_TEXT));
        assert_eq!(profile.inline_blocks.get("key").map(String::as_str), Some(FAKE_KEY));
        assert_eq!(profile.inline_blocks.get("ca").map(String::as_str), Some(FAKE_CA));
        assert_eq!(
            profile.inline_blocks.get("tls-crypt").map(String::as_str),
            Some(FAKE_TLS_CRYPT)
        );
        assert!(profile.external_files.is_empty());
        assert!(profile.unknown_directives.is_empty());
        assert!(profile.unsupported.is_empty());
    }

    #[test]
    fn parses_profile_style_two_with_trailing_spaces_and_ca_before_cert() {
        let text = profile_style_two();
        let profile = parse(&text).expect("style two should parse");

        assert_eq!(
            profile.remotes,
            vec![Remote {
                host: "198.51.100.20".to_string(),
                port: 1194,
                proto: Proto::Tcp,
            }]
        );
        assert_eq!(profile.cipher.as_deref(), Some("AES-256-CBC"));
        assert_eq!(profile.auth.as_deref(), Some("SHA512"));
        assert!(profile.route_nopull);
        assert_eq!(profile.routes.len(), 2);
        assert_eq!(
            profile.routes[0].network,
            RouteNetwork::V4("10.20.1.0/24".parse::<Ipv4Net>().unwrap())
        );
        assert_eq!(
            profile.routes[1].network,
            RouteNetwork::V4("10.20.2.0/24".parse::<Ipv4Net>().unwrap())
        );
        assert_eq!(profile.inline_blocks.get("ca").map(String::as_str), Some(FAKE_CA));
        assert_eq!(
            profile.inline_blocks.get("cert").map(String::as_str),
            Some(FAKE_CERT_WITH_TEXT)
        );
        assert!(profile.unknown_directives.is_empty());
        assert!(profile.unsupported.is_empty());
    }

    #[test]
    fn handles_crlf_and_utf8_bom() {
        let crlf = format!("\u{FEFF}{}", profile_style_one().replace('\n', "\r\n"));
        let p_lf = parse(&profile_style_one()).unwrap();
        let p_crlf = parse(&crlf).unwrap();
        assert_eq!(p_lf, p_crlf);
    }

    #[test]
    fn handles_quotes_escapes_comments_and_leading_dashes() {
        let text = "\
--client
--dev tun
--proto udp # default udp
--remote \"203.0.113.50\" 443 tcp ; override proto
verify-x509-name \"C=US, CN=vpn \\\"edge\\\" 01\" name-prefix # inline comment
ca 'C:\\Users\\alice\\my ca;1.crt'
cert /etc/openvpn/my\\ cert.pem
";
        let profile = parse(text).expect("quoted profile should parse");
        assert!(profile.client);
        assert_eq!(
            profile.remotes,
            vec![Remote {
                host: "203.0.113.50".to_string(),
                port: 443,
                proto: Proto::Tcp,
            }]
        );
        assert_eq!(
            profile.verify_x509_name,
            Some(VerifyX509Name {
                name: "C=US, CN=vpn \"edge\" 01".to_string(),
                match_type: Some("name-prefix".to_string()),
            })
        );
        assert_eq!(
            profile.external_files,
            vec![
                ExternalFile {
                    directive: "ca".to_string(),
                    path: "C:\\Users\\alice\\my ca;1.crt".to_string(),
                },
                ExternalFile {
                    directive: "cert".to_string(),
                    path: "/etc/openvpn/my cert.pem".to_string(),
                },
            ]
        );
    }

    #[test]
    fn resolves_remote_defaults_and_overrides_in_order() {
        let text = "\
remote first.example.invalid
remote second.example.invalid 8443
remote third.example.invalid 53 udp
port 1195
proto tcp-client
remote-random
";
        let profile = parse(text).unwrap();
        assert!(profile.remote_random);
        assert_eq!(
            profile.remotes,
            vec![
                Remote {
                    host: "first.example.invalid".to_string(),
                    port: 1195,
                    proto: Proto::Tcp,
                },
                Remote {
                    host: "second.example.invalid".to_string(),
                    port: 8443,
                    proto: Proto::Tcp,
                },
                Remote {
                    host: "third.example.invalid".to_string(),
                    port: 53,
                    proto: Proto::Udp,
                },
            ]
        );
    }

    #[test]
    fn parses_routes_netmask_gateways_metrics_and_ipv6() {
        let text = "\
route-nopull
route 10.20.1.0 255.255.255.0
route 192.168.50.0 255.255.254.0 net_gateway 20
route 172.16.0.0 255.240.0.0 vpn_gateway
route 10.9.8.5 255.255.255.0 10.8.0.1 5
route 203.0.113.99
route-ipv6 2001:db8:abcd::/48 vpn_gateway 100
route-ipv6 2001:db8:1::/64 fe80::1
";
        let profile = parse(text).unwrap();
        assert!(profile.route_nopull);
        assert_eq!(
            profile.routes,
            vec![
                Route {
                    network: RouteNetwork::V4("10.20.1.0/24".parse::<Ipv4Net>().unwrap()),
                    gateway: None,
                    metric: None,
                },
                Route {
                    network: RouteNetwork::V4("192.168.50.0/23".parse::<Ipv4Net>().unwrap()),
                    gateway: Some(RouteGateway::NetGateway),
                    metric: Some(20),
                },
                Route {
                    network: RouteNetwork::V4("172.16.0.0/12".parse::<Ipv4Net>().unwrap()),
                    gateway: Some(RouteGateway::VpnGateway),
                    metric: None,
                },
                Route {
                    network: RouteNetwork::V4("10.9.8.0/24".parse::<Ipv4Net>().unwrap()),
                    gateway: Some(RouteGateway::Ip(IpAddr::V4(Ipv4Addr::new(10, 8, 0, 1)))),
                    metric: Some(5),
                },
                Route {
                    network: RouteNetwork::V4("203.0.113.99/32".parse::<Ipv4Net>().unwrap()),
                    gateway: None,
                    metric: None,
                },
                Route {
                    network: RouteNetwork::V6("2001:db8:abcd::/48".parse::<Ipv6Net>().unwrap()),
                    gateway: Some(RouteGateway::VpnGateway),
                    metric: Some(100),
                },
                Route {
                    network: RouteNetwork::V6("2001:db8:1::/64".parse::<Ipv6Net>().unwrap()),
                    gateway: Some(RouteGateway::Ip(IpAddr::V6(
                        "fe80::1".parse::<Ipv6Addr>().unwrap()
                    ))),
                    metric: None,
                },
            ]
        );
    }

    #[test]
    fn rejects_non_contiguous_netmask() {
        let err = parse("route 10.0.0.0 255.0.255.0").unwrap_err();
        assert!(matches!(err, ParseError::InvalidDirectiveValue { .. }));
    }

    #[test]
    fn errors_on_missing_closing_tag() {
        let text = "\
client
<tls-crypt>
-----BEGIN OpenVPN Static key V1-----
0011223344556677
";
        let err = parse(text).unwrap_err();
        assert_eq!(
            err,
            ParseError::UnclosedInlineBlock {
                tag: "tls-crypt".to_string(),
                start_line: 2,
            }
        );

        let split_err = split_secrets(text).unwrap_err();
        assert_eq!(split_err, err);
    }

    #[test]
    fn lists_external_files_without_reading_and_ignores_inline_placeholder() {
        let text = "\
ca /etc/openvpn/ca.crt
cert /etc/openvpn/client.crt
key /etc/openvpn/client.key
tls-auth /etc/openvpn/ta.key 1
tls-crypt /etc/openvpn/tc.key
pkcs12 /etc/openvpn/bundle.p12
auth-user-pass /etc/openvpn/creds.txt
extra-certs [inline]
";
        let profile = parse(text).unwrap();
        assert!(profile.auth_user_pass);
        assert_eq!(profile.key_direction, Some(1));
        assert_eq!(
            profile.external_files,
            vec![
                ExternalFile {
                    directive: "ca".to_string(),
                    path: "/etc/openvpn/ca.crt".to_string(),
                },
                ExternalFile {
                    directive: "cert".to_string(),
                    path: "/etc/openvpn/client.crt".to_string(),
                },
                ExternalFile {
                    directive: "key".to_string(),
                    path: "/etc/openvpn/client.key".to_string(),
                },
                ExternalFile {
                    directive: "tls-auth".to_string(),
                    path: "/etc/openvpn/ta.key".to_string(),
                },
                ExternalFile {
                    directive: "tls-crypt".to_string(),
                    path: "/etc/openvpn/tc.key".to_string(),
                },
                ExternalFile {
                    directive: "pkcs12".to_string(),
                    path: "/etc/openvpn/bundle.p12".to_string(),
                },
                ExternalFile {
                    directive: "auth-user-pass".to_string(),
                    path: "/etc/openvpn/creds.txt".to_string(),
                },
            ]
        );
    }

    #[test]
    fn splits_and_joins_secrets_round_trip() {
        let original = format!(
            "{}\
<auth-user-pass>
alice
fake-password-only
</auth-user-pass>
",
            profile_style_one()
        );

        let (public_part, secrets) = split_secrets(&original).expect("split_secrets should succeed");

        assert!(public_part.contains("<ca>"));
        assert!(public_part.contains("<cert>"));
        assert!(!public_part.contains("<key>"));
        assert!(!public_part.contains("<tls-crypt>"));
        assert!(!public_part.contains("<auth-user-pass>"));
        assert!(!public_part.contains("MIIEFAKEKEY"));
        assert!(!public_part.contains("fake-password-only"));

        let mut expected_secrets = BTreeMap::new();
        expected_secrets.insert("auth-user-pass".to_string(), "alice\nfake-password-only".to_string());
        expected_secrets.insert("key".to_string(), FAKE_KEY.to_string());
        expected_secrets.insert("tls-crypt".to_string(), FAKE_TLS_CRYPT.to_string());
        assert_eq!(secrets, expected_secrets);

        let rejoined = join_secrets(&public_part, &secrets);
        let parsed_original = parse(&original).unwrap();
        let parsed_rejoined = parse(&rejoined).unwrap();
        assert_eq!(parsed_original, parsed_rejoined);
    }

    #[test]
    fn parses_dhcp_options_ciphers_compression_and_unsupported() {
        let text = "\
client
dev tap
data-ciphers AES-256-GCM:AES-128-GCM:CHACHA20-POLY1305
dhcp-option DNS 10.0.0.53
dhcp-option dns 2001:db8::53
dhcp-option DOMAIN corp.internal
dhcp-option DOMAIN-SEARCH eng.corp.internal
dhcp-option domain-search ops.corp.internal
compress lz4-v2
comp-lzo no
key-direction 0
auth-user-pass
up /usr/local/bin/up.sh
down /usr/local/bin/down.sh
script-security 2
plugin /usr/lib/openvpn/foo.so
management 127.0.0.1 7505
<connection>
remote 198.51.100.1 1194
</connection>
totally-made-up-option 123
";
        let profile = parse(text).unwrap();

        assert_eq!(profile.dev, Some(DevType::Tap));
        assert_eq!(
            profile.data_ciphers,
            vec!["AES-256-GCM", "AES-128-GCM", "CHACHA20-POLY1305"]
        );
        assert_eq!(
            profile.dhcp_options,
            DhcpOptions {
                dns: vec![
                    IpAddr::V4(Ipv4Addr::new(10, 0, 0, 53)),
                    IpAddr::V6("2001:db8::53".parse().unwrap()),
                ],
                domain: Some("corp.internal".to_string()),
                domain_search: vec![
                    "eng.corp.internal".to_string(),
                    "ops.corp.internal".to_string(),
                ],
            }
        );
        assert_eq!(profile.compress.as_deref(), Some("lz4-v2"));
        assert_eq!(profile.comp_lzo.as_deref(), Some("no"));
        assert_eq!(profile.key_direction, Some(0));
        assert!(profile.auth_user_pass);
        assert!(profile.external_files.is_empty());
        assert_eq!(profile.unknown_directives, vec!["totally-made-up-option"]);

        assert!(profile.unsupported.iter().any(|u| u.starts_with("dev tap:")));
        assert!(profile.unsupported.iter().any(|u| u.starts_with("up:")));
        assert!(profile.unsupported.iter().any(|u| u.starts_with("down:")));
        assert!(profile.unsupported.iter().any(|u| u.starts_with("script-security:")));
        assert!(profile.unsupported.iter().any(|u| u.starts_with("plugin:")));
        assert!(profile.unsupported.iter().any(|u| u.starts_with("management:")));
        assert!(profile.unsupported.iter().any(|u| u.starts_with("<connection>:")));
    }
}
