//! Just enough netlink: building messages and waiting for the kernel's answer.

use std::io;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

const ERROR: u16 = libc::NLMSG_ERROR as u16;
const HEADER: usize = 16;

/// Messages for one `send`.
#[derive(Default)]
pub struct Batch {
    bytes: Vec<u8>,
    start: usize,
    sequence: u32,
}

impl Batch {
    /// Starts a message; what follows until the next one belongs to it.
    pub fn message(&mut self, kind: u16, flags: i32, body: &[u8]) {
        self.end();
        self.start = self.bytes.len();
        self.sequence += 1;
        self.bytes.extend_from_slice(&0u32.to_ne_bytes());
        self.bytes.extend_from_slice(&kind.to_ne_bytes());
        self.bytes.extend_from_slice(&((flags | libc::NLM_F_REQUEST) as u16).to_ne_bytes());
        self.bytes.extend_from_slice(&self.sequence.to_ne_bytes());
        self.bytes.extend_from_slice(&0u32.to_ne_bytes());
        self.bytes.extend_from_slice(body);
        self.pad();
    }

    pub fn attribute(&mut self, kind: u16, value: &[u8]) {
        self.bytes.extend_from_slice(&((value.len() + 4) as u16).to_ne_bytes());
        self.bytes.extend_from_slice(&kind.to_ne_bytes());
        self.bytes.extend_from_slice(value);
        self.pad();
    }

    pub fn number(&mut self, kind: u16, value: u32) {
        self.attribute(kind, &value.to_be_bytes());
    }

    pub fn text(&mut self, kind: u16, value: &str) {
        self.attribute(kind, &[value.as_bytes(), &[0]].concat());
    }

    /// An attribute that holds what `fill` adds.
    pub fn nest(&mut self, kind: u16, fill: impl FnOnce(&mut Self)) {
        let at = self.bytes.len();
        self.attribute(kind | libc::NLA_F_NESTED as u16, &[]);
        fill(self);
        let size = (self.bytes.len() - at) as u16;
        self.bytes[at..at + 2].copy_from_slice(&size.to_ne_bytes());
    }

    fn pad(&mut self) {
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
    }

    fn end(&mut self) {
        if self.sequence > 0 {
            let size = (self.bytes.len() - self.start) as u32;
            self.bytes[self.start..self.start + 4].copy_from_slice(&size.to_ne_bytes());
        }
    }
}

pub struct Netlink(OwnedFd);

impl Netlink {
    pub fn open(family: i32) -> io::Result<Self> {
        // SAFETY: a new descriptor that nothing else owns.
        let socket = unsafe {
            let fd = libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, family);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            OwnedFd::from_raw_fd(fd)
        };
        let wait = libc::timeval { tv_sec: 5, tv_usec: 0 };
        // SAFETY: `wait` is a timeval, and the address a sockaddr_nl.
        unsafe {
            libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVTIMEO, (&raw const wait).cast(), size_of::<libc::timeval>() as u32);
            let mut address: libc::sockaddr_nl = zeroed();
            address.nl_family = libc::AF_NETLINK as u16;
            if libc::bind(socket.as_raw_fd(), (&raw const address).cast(), size_of::<libc::sockaddr_nl>() as u32) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self(socket))
    }

    /// Sends it and waits for `answers` acknowledgements, or the first refusal.
    pub fn ask(&self, mut batch: Batch, mut answers: usize) -> io::Result<()> {
        batch.end();
        let mut kernel: libc::sockaddr_nl = unsafe { zeroed() };
        kernel.nl_family = libc::AF_NETLINK as u16;
        // SAFETY: buffer and address are valid for the lengths given.
        let sent = unsafe {
            libc::sendto(self.0.as_raw_fd(), batch.bytes.as_ptr().cast(), batch.bytes.len(), 0, (&raw const kernel).cast(), size_of::<libc::sockaddr_nl>() as u32)
        };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u8; 32 * 1024];
        while answers > 0 {
            // SAFETY: as above.
            let n = unsafe { libc::recv(self.0.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n < 0 {
                match io::Error::last_os_error() {
                    e if e.kind() == io::ErrorKind::Interrupted => continue,
                    e => return Err(e),
                }
            }
            for (kind, body) in messages(&buf[..n as usize]) {
                if kind == ERROR {
                    let code = body.get(..4).map_or(-libc::EPROTO, |c| i32::from_ne_bytes(c.try_into().unwrap()));
                    if code != 0 {
                        return Err(io::Error::from_raw_os_error(-code));
                    }
                    answers = answers.saturating_sub(1);
                }
            }
        }
        Ok(())
    }
}

fn messages(mut bytes: &[u8]) -> impl Iterator<Item = (u16, &[u8])> {
    std::iter::from_fn(move || {
        let size = u32::from_ne_bytes(bytes.get(..4)?.try_into().unwrap()) as usize;
        let kind = u16::from_ne_bytes(bytes.get(4..6)?.try_into().unwrap());
        let body = bytes.get(HEADER..size)?;
        bytes = bytes.get(size.next_multiple_of(4)..).unwrap_or_default();
        Some((kind, body))
    })
}
