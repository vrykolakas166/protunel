//! All apps (docs/tun-mode.md): what protunel and its Windows helper share.
//!
//! The helper runs with full rights, so everything it is sent goes through
//! [`net::parse`], [`names::parse`] and [`proto`], whatever protunel checked before.

pub mod frame;
pub mod names;
pub mod net;
pub mod plan;
pub mod proto;
#[cfg(windows)]
pub mod win;
