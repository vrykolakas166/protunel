//! What protunel and the helper say to each other: one JSON object per line.
//!
//! protunel sends `hello`, then `open`; the helper answers `opening` with the
//! name of the pipe the engine must connect to, and `up` when the card works.
//! `routes` replaces the whole list. When protunel hangs up, for any reason,
//! the helper removes the card and stops.

use serde::{Deserialize, Serialize};

/// Raised when an older helper would misunderstand this protunel.
pub const PROTOCOL: u32 = 1;
pub const MAX_LINE: usize = 64 * 1024;

pub const SERVICE: &str = "protunel-net-helper";
pub const CONTROL_PIPE: &str = r"\\.\pipe\protunel-net-helper";
pub const CARD: &str = "protunel0";
pub const CARD_ADDRESS: std::net::Ipv4Addr = std::net::Ipv4Addr::new(198, 18, 0, 1);
pub const MTU: usize = 1500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Hello { protocol: u32 },
    Open { routes: Vec<String> },
    Routes { routes: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Reply {
    Hello { protocol: u32 },
    Opening { pipe: String },
    Up,
    /// The new list is in place.
    Routed,
    /// The engine hung up and the card is gone. `open` may be sent again.
    Down { message: String },
    /// The last request failed. After `open`, the card is gone.
    Error { message: String },
}

/// The installer's exit codes: it runs elevated, so its output is lost.
pub mod exit {
    pub const FAILED: u32 = 1;
    pub const NO_RIGHTS: u32 = 2;
    pub const WRONG_DLL: u32 = 3;
    pub const FILES: u32 = 4;
    pub const SERVICE: u32 = 5;
    pub const RESTART: u32 = 6;
}

pub fn install_failure(code: u32) -> &'static str {
    match code {
        exit::NO_RIGHTS => "the installer did not get administrator rights",
        exit::WRONG_DLL => "wintun.dll is missing or is not the expected version",
        exit::FILES => "could not write the helper's files to Program Files",
        exit::SERVICE => "Windows did not accept the service",
        exit::RESTART => "the old service is still being removed; restart Windows and try again",
        _ => "the installer failed",
    }
}

pub fn encode(message: &impl Serialize) -> Vec<u8> {
    let mut line = serde_json::to_vec(message).expect("plain data");
    line.push(b'\n');
    line
}

/// Cuts complete lines out of a byte stream.
#[derive(Default)]
pub struct Lines(Vec<u8>);

impl Lines {
    pub fn push(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }

    /// The next message, `None` until its line is complete.
    pub fn pop<T: for<'a> Deserialize<'a>>(&mut self) -> Result<Option<T>, String> {
        let Some(end) = self.0.iter().position(|b| *b == b'\n') else {
            return if self.0.len() > MAX_LINE { Err("message too long".into()) } else { Ok(None) };
        };
        if end > MAX_LINE {
            return Err("message too long".into());
        }
        let line: Vec<u8> = self.0.drain(..=end).collect();
        serde_json::from_slice(&line).map(Some).map_err(|e| format!("bad message: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_any_split() {
        let sent = [Request::Hello { protocol: 1 }, Request::Open { routes: vec!["10.0.0.0/8".into()] }];
        let bytes: Vec<u8> = sent.iter().flat_map(encode).collect();
        for cut in 0..=bytes.len() {
            let mut lines = Lines::default();
            let mut got: Vec<Request> = Vec::new();
            for part in [&bytes[..cut], &bytes[cut..]] {
                lines.push(part);
                while let Some(m) = lines.pop().unwrap() {
                    got.push(m);
                }
            }
            assert_eq!(got, sent);
        }
    }

    #[test]
    fn nonsense_is_refused() {
        for bad in [&b"{}\n"[..], b"\n", b"{\"type\":\"run\"}\n", b"{\"type\":\"open\",\"routes\":[],\"exe\":\"x\"}\n", b"\xff\n"] {
            let mut lines = Lines::default();
            lines.push(bad);
            assert!(lines.pop::<Request>().is_err(), "{bad:?}");
        }
        let mut lines = Lines::default();
        lines.push(&vec![b'x'; MAX_LINE + 1]);
        assert!(lines.pop::<Request>().is_err());
    }

    /// The longest list allowed fits in one message.
    #[test]
    fn a_full_list_fits() {
        let routes = vec!["255.255.255.255/32".to_string(); crate::net::MAX_ROUTES];
        assert!(encode(&Request::Open { routes }).len() < MAX_LINE);
    }
}
