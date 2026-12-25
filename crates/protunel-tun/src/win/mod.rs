//! Windows: the pipes, the machine's networks, and talking to the helper.

pub mod client;
pub mod machine;
pub mod pipe;
pub mod service;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
