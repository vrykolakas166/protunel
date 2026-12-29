//! The real Linux helper in a network of its own: the test starts itself again
//! under `unshare`, so nothing here touches the machine's network. Needs a system
//! that lets ordinary users do that; run with `--ignored`.
#![cfg(all(target_os = "linux", feature = "helper"))]

use std::fs;
use std::io::Read;
use std::net::{TcpStream, UdpSocket};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use protunel_tun::linux::{resolv, socket};
use protunel_tun::proto::{encode, Lines, Reply, Request, PROTOCOL};

const INSIDE: &str = "PROTUNEL_TEST_INSIDE";

/// True in the copy that runs in its own network, as its root.
fn inside(test: &str) -> bool {
    if std::env::var_os(INSIDE).is_some() {
        return true;
    }
    let status = Command::new("unshare")
        .args(["--user", "--map-root-user", "--net", "--mount", "--"])
        .arg(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "--nocapture", test])
        .env(INSIDE, "1")
        .status()
        .expect("unshare");
    assert!(status.success(), "{test} failed inside its own network");
    false
}

fn run(program: &str, args: &[&str]) {
    assert!(Command::new(program).args(args).status().unwrap().success(), "{program} {args:?}");
}

struct Helper {
    process: Child,
    line: UnixStream,
    lines: Lines,
    fds: Vec<OwnedFd>,
}

impl Helper {
    fn start() -> Self {
        let (line, theirs) = UnixStream::pair().unwrap();
        line.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let process = Command::new(env!("CARGO_BIN_EXE_protunel-network-service")).env("PKEXEC_UID", "1000").stdin(Stdio::from(OwnedFd::from(theirs))).spawn().unwrap();
        let mut helper = Self { process, line, lines: Lines::default(), fds: Vec::new() };
        assert_eq!(helper.ask(&Request::Hello { protocol: PROTOCOL }), Reply::Hello { protocol: PROTOCOL });
        helper
    }

    fn ask(&mut self, request: &Request) -> Reply {
        socket::send(self.line.as_fd(), &encode(request), &[]).unwrap();
        self.hear()
    }

    fn hear(&mut self) -> Reply {
        loop {
            if let Some(reply) = self.lines.pop().unwrap() {
                return reply;
            }
            let mut buf = [0; 4096];
            let n = socket::recv(self.line.as_fd(), &mut buf, &mut self.fds).unwrap();
            assert!(n > 0, "the helper hung up");
            self.lines.push(&buf[..n]);
        }
    }

    /// The card's descriptor and the lifeline.
    fn open(&mut self, routes: &[&str]) -> (fs::File, UnixStream) {
        let opening = self.ask(&Request::Open { routes: texts(routes) });
        assert!(matches!(opening, Reply::Opening { .. }), "{opening:?}");
        let (lifeline, card) = (self.fds.pop().unwrap(), self.fds.pop().unwrap());
        assert_eq!(self.hear(), Reply::Up { pending: vec![] });
        (card.into(), lifeline.into())
    }
}

fn texts(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn routes() -> usize {
    fs::read_to_string("/proc/net/route").unwrap().lines().filter(|l| l.starts_with("protunel0")).count()
}

fn card() -> bool {
    fs::read_to_string("/proc/net/dev").unwrap().contains("protunel0")
}

fn soon(what: &str, check: impl Fn() -> bool) {
    let start = Instant::now();
    while !check() {
        assert!(start.elapsed() < Duration::from_secs(5), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A question for `name`, as a program would send it to `server`.
fn lookup(server: &str, name: &str) -> UdpSocket {
    let any = if server.contains(':') { "[::]:0" } else { "0.0.0.0:0" };
    let socket = UdpSocket::bind(any).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut message = vec![7, 7, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.split('.') {
        message.push(label.len() as u8);
        message.extend(label.bytes());
    }
    message.extend([0, 0, 1, 0, 1]);
    socket.send_to(&message, (server, 53)).unwrap();
    socket
}

/// Whether a server the machine had answered it: ours sends the question back.
fn usual(server: &str, name: &str) -> bool {
    lookup(server, name).recv(&mut [0; 512]).is_ok()
}

/// The next packet in the card that holds `label`. The engine would answer it.
fn seen_in(card: &mut fs::File, label: &str) -> bool {
    let start = Instant::now();
    let mut buf = [0; 4096];
    while start.elapsed() < Duration::from_secs(3) {
        match card.read(&mut buf) {
            Ok(n) if buf[..n].windows(label.len()).any(|w| w == label.as_bytes()) => return true,
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    false
}

/// Puts a file of ours in the place of /etc/resolv.conf.
fn resolv_conf(text: &str) -> std::path::PathBuf {
    let file = std::env::temp_dir().join(format!("protunel-resolv-{}", std::process::id()));
    fs::write(&file, text).unwrap();
    // With systemd-resolved it is a link into /run, which is emptied here.
    let resolv_conf = fs::canonicalize("/etc/resolv.conf").unwrap();
    run("mount", &["-t", "tmpfs", "none", "/run"]);
    if !resolv_conf.exists() {
        fs::create_dir_all(resolv_conf.parent().unwrap()).unwrap();
        fs::write(&resolv_conf, "").unwrap();
    }
    run("mount", &["--bind", file.to_str().unwrap(), resolv_conf.to_str().unwrap()]);
    file
}

/// A name server on this address that sends every question back.
fn name_server(address: &str) {
    let socket = UdpSocket::bind((address, 53)).unwrap();
    std::thread::spawn(move || {
        let mut buf = [0; 512];
        while let Ok((n, from)) = socket.recv_from(&mut buf) {
            let _ = socket.send_to(&buf[..n], from);
        }
    });
}

#[test]
#[ignore = "needs unprivileged user namespaces"]
fn the_card_comes_and_goes() {
    if !inside("the_card_comes_and_goes") {
        return;
    }
    run("ip", &["link", "set", "lo", "up"]);
    let file = resolv_conf("");
    let mut helper = Helper::start();
    assert!(matches!(helper.ask(&Request::Routes { routes: vec![] }), Reply::Error { .. }), "no card yet");
    assert!(matches!(helper.ask(&Request::Open { routes: texts(&["0.0.0.0/0"]) }), Reply::Error { .. }));
    assert!(!card());

    let (mut tun, lifeline) = helper.open(&["10.0.0.0/8", "172.18.2.0/24"]);
    assert_eq!(routes(), 4, "and the two for names");
    std::thread::spawn(|| TcpStream::connect_timeout(&"10.1.2.3:80".parse().unwrap(), Duration::from_secs(2)));
    let mut buf = [0; 4096];
    let start = Instant::now();
    let n = loop {
        match tun.read(&mut buf) {
            Ok(n) => break n,
            Err(_) => assert!(start.elapsed() < Duration::from_secs(3), "nothing came into the card"),
        }
    };
    assert!(buf[..n].windows(4).any(|w| w == [10, 1, 2, 3]));
    assert_eq!(helper.ask(&Request::Routes { routes: texts(&["10.0.0.0/8", "10.9.0.0/16"]) }), Reply::Routed { pending: vec![] });
    assert_eq!(routes(), 4);

    // The engine ends: the card goes, and the same helper opens another.
    drop((tun, lifeline));
    assert!(matches!(helper.hear(), Reply::Down { .. }));
    soon("the card goes with the engine", || !card());
    let (tun, mut lifeline) = helper.open(&["10.0.0.0/8"]);
    assert_eq!(routes(), 3);

    // The helper is killed: the engine hears it on its lifeline.
    helper.process.kill().unwrap();
    helper.process.wait().unwrap();
    assert_eq!(lifeline.read(&mut [0]).unwrap(), 0);
    drop(tun);
    soon("nothing is left", || !card() && routes() == 0);
    fs::remove_file(file).unwrap();
}

/// Whether `ip` goes into the card.
fn taken(ip: &str) -> bool {
    let route = Command::new("ip").args(["route", "get", ip]).output().unwrap();
    String::from_utf8_lossy(&route.stdout).contains("dev protunel0")
}

#[test]
#[ignore = "needs unprivileged user namespaces"]
fn the_machines_own_servers_stay_out() {
    if !inside("the_machines_own_servers_stay_out") {
        return;
    }
    run("ip", &["link", "set", "lo", "up"]);
    // Not on `lo`: its networks win over any route.
    run("ip", &["tuntap", "add", "mode", "tap", "name", "lan0"]);
    run("ip", &["address", "add", "192.168.7.5/24", "dev", "lan0"]);
    run("ip", &["link", "set", "lan0", "up"]);
    let file = resolv_conf("nameserver 10.0.0.53\n");
    let mut helper = Helper::start();
    // As a program that is not protunel would ask.
    let (_tun, _lifeline) = helper.open(&["10.0.0.0/8", "10.0.0.53/32", "192.168.7.1/32", "172.16.9.9/32"]);
    assert!(!taken("10.0.0.53") && !taken("192.168.7.1"));
    assert!(taken("10.0.0.54") && taken("172.16.9.9"));

    // Another network, while requests keep coming.
    fs::write(&file, "nameserver 172.16.9.9\nnameserver 192.168.7.1\n").unwrap();
    let start = Instant::now();
    while taken("172.16.9.9") {
        assert!(start.elapsed() < Duration::from_secs(5), "the new name server was not noticed");
        assert_eq!(helper.ask(&Request::Hello { protocol: PROTOCOL }), Reply::Hello { protocol: PROTOCOL });
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(taken("10.0.0.53"), "it is an ordinary address now");

    // A network around the local one, whose name server is cut out of it.
    assert_eq!(helper.ask(&Request::Routes { routes: texts(&["192.168.0.0/16"]) }), Reply::Routed { pending: vec![] });
    assert!(taken("192.168.6.1") && taken("192.168.200.1"));
    for near in ["192.168.7.1", "192.168.7.2", "192.168.7.200"] {
        assert!(!taken(near), "{near} is on the local network");
    }
    fs::remove_file(file).unwrap();
}

/// What an administrator does; the list goes to a /var/lib of this test's own.
fn approve(items: &[&str]) -> bool {
    if !std::path::Path::new("/var/lib/protunel").exists() {
        run("mount", &["-t", "tmpfs", "none", "/var/lib"]);
    }
    Command::new(env!("CARGO_BIN_EXE_protunel-network-approve")).env("PKEXEC_UID", "1000").args(items).status().unwrap().success()
}

#[test]
#[ignore = "needs unprivileged user namespaces"]
fn public_networks_wait_for_an_administrator() {
    if !inside("public_networks_wait_for_an_administrator") {
        return;
    }
    run("ip", &["link", "set", "lo", "up"]);
    let file = resolv_conf("");
    run("mount", &["-t", "tmpfs", "none", "/var/lib"]);
    let mut helper = Helper::start();
    let (_tun, _lifeline) = helper.open(&["10.0.0.0/8"]);
    let routes = Request::Routes { routes: texts(&["10.0.0.0/8", "203.0.113.0/25", "203.0.113.128/26"]) };
    let waiting = |list: &[&str]| Reply::Routed { pending: texts(list) };
    assert_eq!(helper.ask(&routes), waiting(&["203.0.113.0/25", "203.0.113.128/26"]));
    assert!(taken("10.1.2.3") && !taken("203.0.113.1"));
    let names = Request::Names { names: texts(&["bank.example"]), except: vec![] };
    assert_eq!(helper.ask(&names), Reply::Named { pending: texts(&["bank.example"]) });

    assert!(!approve(&["203.0.113.0/24", "not a network"]));
    assert_eq!(helper.ask(&routes), waiting(&["203.0.113.0/25", "203.0.113.128/26"]));
    assert!(approve(&["203.0.113.0/24"]));
    assert_eq!(helper.ask(&routes), waiting(&[]));
    assert!(taken("203.0.113.1") && taken("10.1.2.3"));
    fs::remove_file(file).unwrap();
}

#[test]
#[ignore = "needs unprivileged user namespaces"]
fn names_lead_to_the_card_without_resolved() {
    if !inside("names_lead_to_the_card_without_resolved") {
        return;
    }
    run("ip", &["link", "set", "lo", "up"]);
    run("ip", &["address", "add", "192.0.2.53/32", "dev", "lo"]);
    run("ip", &["address", "add", "192.0.2.54/32", "dev", "lo"]);
    run("ip", &["address", "add", "2001:db8::53/128", "dev", "lo", "nodad"]);
    ["192.0.2.53", "192.0.2.54", "2001:db8::53"].into_iter().for_each(name_server);
    let file = resolv_conf("nameserver 2001:db8::53\nnameserver 192.0.2.53\n");
    assert!(!resolv::resolved_runs());

    assert!(approve(&[".corp.example"]));
    let mut helper = Helper::start();
    let (mut tun, lifeline) = helper.open(&["10.0.0.0/8"]);
    assert!(usual("192.0.2.53", "web.corp.example"), "before any name is listed");
    let names = Request::Names { names: texts(&[".corp.example"]), except: texts(&["vpn.corp.example"]) };
    // Started before the network: refused, then done by itself once a server is there.
    let servers = fs::read_to_string(&file).unwrap();
    fs::write(&file, "").unwrap();
    assert!(matches!(helper.ask(&names), Reply::Error { .. }));
    fs::write(&file, servers).unwrap();
    std::thread::sleep(Duration::from_secs(5));
    let asked = lookup("192.0.2.53", "early.corp.example");
    assert!(seen_in(&mut tun, "\u{5}early"));
    drop(asked);
    // Asked again, as protunel does after a refusal.
    assert_eq!(helper.ask(&names), Reply::Named { pending: vec![] });
    for server in ["192.0.2.53", "2001:db8::53"] {
        let asked = lookup(server, "web.corp.example");
        assert!(seen_in(&mut tun, "\u{4}corp"), "through {server}");
        drop(asked);
        assert!(usual(server, "kernel.org"), "{server}");
        assert!(usual(server, "vpn.corp.example"), "{server}");
    }

    // The machine moves to another network.
    fs::write(&file, "nameserver 192.0.2.54\n").unwrap();
    std::thread::sleep(Duration::from_secs(5));
    let _asked = lookup("192.0.2.54", "late.corp.example");
    assert!(seen_in(&mut tun, "\u{4}late"));
    assert!(usual("192.0.2.54", "kernel.org"));

    // Killed: every name is looked up as before.
    helper.process.kill().unwrap();
    helper.process.wait().unwrap();
    drop((tun, lifeline));
    assert!(usual("192.0.2.54", "web.corp.example"));
    fs::remove_file(file).unwrap();
}
