//! The forwarder: names that lead to the card are asked of the engine, all
//! others of the servers this machine had. It looks at the name and nothing else.

use std::io;
use std::mem::size_of;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

use protunel_tun::names::holds;
use protunel_tun::proto::{CARD_ADDRESS, NAME_SERVER};

/// On our own questions, so that `redirect` lets them pass.
pub const MARK: u32 = 0x5054;
const PATIENCE: Duration = Duration::from_secs(2);
/// How long a stopped thread may go on listening.
const LOOK: Duration = Duration::from_millis(250);
/// Questions at once; more are dropped, and asked again by who asked.
const MAX_OPEN: usize = 256;
const MAX_MESSAGE: usize = 8 * 1024;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Table {
    pub names: Vec<String>,
    pub except: Vec<String>,
    pub servers: Vec<SocketAddr>,
}

impl Table {
    /// The narrowest pattern decides; an exception wins a tie.
    fn ours(&self, host: &str) -> bool {
        let best = |list: &[String]| list.iter().filter(|p| holds(p, host)).map(|p| p.trim_start_matches('.').len()).max();
        best(&self.names) > best(&self.except)
    }
}

pub struct Forwarder {
    pub port_v4: u16,
    pub port_v6: Option<u16>,
    table: Arc<RwLock<Table>>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl Forwarder {
    /// Listens on the card's address for systemd-resolved, which wants port 53,
    /// else on loopback, for `redirect`.
    pub fn new(on_card: bool, table: Table) -> io::Result<Self> {
        let mut sockets = Vec::new();
        if on_card {
            sockets.push(UdpSocket::bind((CARD_ADDRESS, 53))?);
        } else {
            sockets.push(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?);
            // A machine may have IPv6 turned off.
            sockets.extend(UdpSocket::bind((Ipv6Addr::LOCALHOST, 0)));
        }
        let port = |s: &UdpSocket| s.local_addr().map(|a| a.port());
        let port_v4 = port(&sockets[0])?;
        let port_v6 = sockets.get(1).map(port).transpose()?;
        let (table, stop) = (Arc::new(RwLock::new(table)), Arc::new(AtomicBool::new(false)));
        let open = Arc::new(AtomicUsize::new(0));
        let mut threads = Vec::new();
        for socket in sockets {
            socket.set_read_timeout(Some(LOOK))?;
            let (table, stop, open) = (table.clone(), stop.clone(), open.clone());
            threads.push(std::thread::spawn(move || listen(&Arc::new(socket), &table, &stop, &open)));
        }
        Ok(Self { port_v4, port_v6, table, stop, threads })
    }

    pub fn set(&self, table: Table) {
        *self.table.write().unwrap() = table;
    }
}

impl Drop for Forwarder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

fn listen(socket: &Arc<UdpSocket>, table: &RwLock<Table>, stop: &AtomicBool, open: &Arc<AtomicUsize>) {
    let mut buf = [0; MAX_MESSAGE];
    while !stop.load(Ordering::Relaxed) {
        let Ok((n, from)) = socket.recv_from(&mut buf) else { continue };
        let Some(name) = question(&buf[..n]) else { continue };
        let servers = {
            let table = table.read().unwrap();
            if table.ours(&name) { vec![(NAME_SERVER, 53).into()] } else { table.servers.clone() }
        };
        if open.fetch_add(1, Ordering::Relaxed) >= MAX_OPEN {
            open.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let (socket, open, message) = (socket.clone(), open.clone(), buf[..n].to_vec());
        std::thread::spawn(move || {
            if let Some(answer) = servers.into_iter().find_map(|s| ask(s, &message).ok()) {
                let _ = socket.send_to(&answer, from);
            }
            open.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

fn ask(server: SocketAddr, message: &[u8]) -> io::Result<Vec<u8>> {
    let any: SocketAddr = if server.is_ipv4() { (Ipv4Addr::UNSPECIFIED, 0).into() } else { (Ipv6Addr::UNSPECIFIED, 0).into() };
    let socket = UdpSocket::bind(any)?;
    let mark = MARK;
    // SAFETY: the value is a u32 of the size given.
    let marked = unsafe {
        libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_MARK, (&raw const mark).cast(), size_of::<u32>() as u32)
    };
    if marked != 0 {
        // Without it the question would come back here.
        return Err(io::Error::last_os_error());
    }
    // Connected: only this server's answer counts.
    socket.connect(server)?;
    socket.set_read_timeout(Some(PATIENCE))?;
    socket.send(message)?;
    let mut buf = vec![0; MAX_MESSAGE];
    loop {
        let n = socket.recv(&mut buf)?;
        if n >= 2 && buf[..2] == message[..2] {
            buf.truncate(n);
            return Ok(buf);
        }
    }
}

/// The name in a question, in lower case; `None` for anything else.
fn question(message: &[u8]) -> Option<String> {
    let answer = message.get(2)? & 0x80 != 0;
    if answer || message.get(4..6)? != [0, 1] {
        return None;
    }
    let mut labels = Vec::new();
    let mut at = 12;
    loop {
        let len = *message.get(at)? as usize;
        if len == 0 {
            break;
        }
        // Longer is a pointer, which a question has no use for.
        if len > 63 || at > 12 + 253 {
            return None;
        }
        labels.push(String::from_utf8_lossy(message.get(at + 1..at + 1 + len)?).to_ascii_lowercase());
        at += 1 + len;
    }
    message.get(at + 1..at + 5)?;
    Some(labels.join("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(name: &str) -> Vec<u8> {
        let mut m = vec![1, 2, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            m.push(label.len() as u8);
            m.extend(label.bytes());
        }
        m.extend([0, 0, 1, 0, 1]);
        m
    }

    #[test]
    fn reads_only_whole_questions() {
        let message = asked("Git.Corp.example");
        assert_eq!(question(&message).as_deref(), Some("git.corp.example"));
        for cut in 0..message.len() {
            assert_eq!(question(&message[..cut]), None, "cut at {cut}");
        }
        let mut answer = message.clone();
        answer[2] |= 0x80;
        assert_eq!(question(&answer), None);
        let mut pointer = message;
        pointer[12] = 0xc0;
        assert_eq!(question(&pointer), None);
    }

    #[test]
    fn the_narrowest_pattern_decides() {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        let table = Table {
            names: list(&[".corp.example", ".db.public.corp.example", "one.example"]),
            except: list(&[".public.corp.example", "vpn.corp.example"]),
            servers: vec![],
        };
        for ours in ["corp.example", "git.corp.example", "x.db.public.corp.example", "one.example"] {
            assert!(table.ours(ours), "{ours}");
        }
        for not in ["vpn.corp.example", "www.public.corp.example", "sub.one.example", "example", "notcorp.example", ""] {
            assert!(!table.ours(not), "{not}");
        }
    }
}
