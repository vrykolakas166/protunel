//! All apps (docs/tun-mode.md): what protunel and its helper share.
//!
//! The helper runs with full rights, so everything it is sent goes through
//! [`net::parse`], [`names::parse`], [`approval`] and [`proto`], whatever protunel checked before.

pub mod approval;
pub mod frame;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod names;
pub mod net;
pub mod plan;
pub mod proto;
#[cfg(windows)]
pub mod win;
