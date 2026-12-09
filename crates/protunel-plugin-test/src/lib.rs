//! Conformance test CLI library for `protunel` VPN plugins (Protocol v1).
//!
//! Implements the Section 12 conformance checks of `docs/vpn-plugin-protocol.md`
//! using shared protocol types from `protunel-plugin` and the userspace TCP/IP
//! stack from `protunel-netstack`.

pub mod checks;
pub mod icmp;
pub mod manifest;
pub mod redact;
pub mod runner;
