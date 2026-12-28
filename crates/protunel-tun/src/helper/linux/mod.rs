//! The Linux helper. protunel starts it through `pkexec`, with one end of a
//! socket as its standard input, and it ends when protunel hangs up.
//!
//! It owns the card, the routes and the way names take. The engine, which parses
//! packets, runs as the ordinary user: protunel starts it with the card's
//! descriptor and one end of a lifeline whose other end stays here. If the engine
//! ends, the card is gone and this side hears it; if this side ends, the engine
//! hears it and ends too. So nothing needs cleaning up, whoever is killed.

mod card;
mod dns;
mod names;
mod netlink;
mod redirect;

use std::io::Read;
use std::os::fd::{AsFd, FromRawFd};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{sync_channel, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use protunel_tun::approval::{list_of, Approved};
use protunel_tun::linux::socket;
use protunel_tun::net::Net;
use protunel_tun::proto::{encode, Lines, Reply, Request, CARD, PROTOCOL};
use protunel_tun::{names as patterns, net};

use card::Card;
use names::Names;

/// How often to look for other name servers and networks.
const LOOK: Duration = Duration::from_secs(2);
/// How long an engine that was just told to end may take.
const ENDING: Duration = Duration::from_secs(3);

enum Event {
    Asked(Request),
    Nonsense(String),
    HungUp,
    EngineEnded(u64),
}

struct Live {
    number: u64,
    /// Before the card: no lookup may lead to one that is gone.
    names: Option<Names>,
    /// As last asked for and allowed (names, exceptions), also while they cannot be steered.
    wanted: (Vec<String>, Vec<String>),
    card: Card,
}

pub fn run() -> Result<(), String> {
    // SAFETY: plain calls; descriptor 0 is ours alone from here on.
    let control = unsafe {
        if libc::geteuid() != 0 {
            return Err("this program is started by protunel, with administrator rights".into());
        }
        let mut status: libc::stat = std::mem::zeroed();
        if libc::fstat(0, &mut status) != 0 || status.st_mode & libc::S_IFMT != libc::S_IFSOCK {
            return Err("this program is started by protunel, which talks to it over a socket".into());
        }
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
        libc::umask(0o077);
        UnixStream::from_raw_fd(0)
    };
    // Not for the programs started here: a copy would keep the line open.
    let line = control.try_clone().map_err(|e| e.to_string())?;
    // SAFETY: as above.
    unsafe { libc::fcntl(0, libc::F_SETFD, libc::FD_CLOEXEC) };
    // Bounded: who sends faster than this answers has to wait.
    let (events, inbox) = sync_channel(16);
    let reader = events.clone();
    std::thread::spawn(move || read(line, &reader));

    let mut live: Option<Live> = None;
    let mut number = 0;
    let mut greeted = false;
    let mut looked = Instant::now();
    loop {
        // Also while requests keep coming.
        if looked.elapsed() >= LOOK {
            look(&mut live);
            looked = Instant::now();
        }
        let event = match inbox.recv_timeout(LOOK.saturating_sub(looked.elapsed())) {
            Ok(event) => event,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let request = match event {
            Event::Asked(request) => request,
            Event::Nonsense(message) => {
                say(&control, &Reply::Error { message });
                return Ok(());
            }
            Event::HungUp => return Ok(()),
            Event::EngineEnded(which) => {
                if live.as_ref().is_some_and(|l| l.number == which) {
                    live = None;
                    say(&control, &Reply::Down { message: "the engine stopped".into() });
                }
                continue;
            }
        };
        let answer = match request {
            Request::Hello { .. } => {
                greeted = true;
                Ok(Reply::Hello { protocol: PROTOCOL })
            }
            _ if !greeted => return Ok(()),
            Request::Open { routes } => {
                number += 1;
                live = None;
                open(&control, &routes, number, &events).map(|(opened, pending)| {
                    live = Some(opened);
                    Reply::Up { pending }
                })
            }
            Request::Routes { routes } => net::parse_all(&routes).and_then(|nets| {
                let (nets, pending) = allowed(&nets);
                live.as_mut().ok_or("the card is not open")?.card.set_routes(&nets).map(|()| Reply::Routed { pending })
            }),
            Request::Names { names, except } => patterns::parse_all(&names, &except).and_then(|(names, except)| {
                let live = live.as_mut().ok_or("the card is not open")?;
                live.names = None;
                let (names, pending) = approved().names(names);
                live.wanted = (names, except);
                live.steer()?;
                Ok(Reply::Named { pending })
            }),
        };
        say(&control, &answer.unwrap_or_else(|message| Reply::Error { message }));
    }
}

fn open(control: &UnixStream, routes: &[String], number: u64, events: &SyncSender<Event>) -> Result<(Live, Vec<String>), String> {
    let (nets, pending) = allowed(&net::parse_all(routes)?);
    let deadline = Instant::now() + ENDING;
    let (mut card, tun) = loop {
        match Card::open() {
            // The last engine is on its way out.
            Err(_) if number > 1 && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            result => break result?,
        }
    };
    card.set_routes(&nets)?;
    let (mut mine, engines) = UnixStream::pair().map_err(|e| e.to_string())?;
    let message = encode(&Reply::Opening { pipe: CARD.into() });
    socket::send(control.as_fd(), &message, &[tun.as_fd(), engines.as_fd()]).map_err(|e| e.to_string())?;
    let events = events.clone();
    std::thread::spawn(move || {
        // Nothing is ever sent; this returns when the engine's end is closed.
        let _ = mine.read(&mut [0]);
        let _ = events.send(Event::EngineEnded(number));
    });
    Ok((Live { number, names: None, wanted: Default::default(), card }, pending))
}

/// What an administrator allowed the person `pkexec` started this for; its variable
/// is the only one here that they did not choose. Read each time: it may have grown.
fn approved() -> Approved {
    let list = std::env::var("PKEXEC_UID").map_err(|e| e.to_string()).and_then(|uid| list_of(&uid));
    list.map(|path| Approved::load(&path)).unwrap_or_default()
}

/// The routes that may be made, and the others for protunel to ask about.
fn allowed(nets: &[Net]) -> (Vec<Net>, Vec<String>) {
    let (yes, no) = approved().ranges(nets);
    (yes, no.iter().map(Net::to_string).collect())
}

impl Live {
    /// Leads the wanted names to the card, from nothing.
    fn steer(&mut self) -> Result<(), String> {
        let (names, except) = self.wanted.clone();
        if !names.is_empty() {
            self.names = Some(Names::new(names, except)?);
        }
        Ok(())
    }
}

fn look(live: &mut Option<Live>) {
    let Some(live) = live else { return };
    if let Err(e) = live.card.check() {
        eprintln!("routes: {e}");
    }
    let done = match live.names.as_mut().map(Names::refresh) {
        // Not steered at all is better than half: lookups work as usual.
        Some(Some(done)) => done,
        // To be built anew, or it failed before: the network may be there now.
        Some(None) | None => {
            live.names = None;
            live.steer()
        }
    };
    if let Err(e) = done {
        eprintln!("names: {e}");
    }
}

fn read(line: UnixStream, events: &SyncSender<Event>) {
    let mut lines = Lines::default();
    let mut buf = [0; 4096];
    // Descriptors are never expected; dropping them closes them.
    while let Ok(n @ 1..) = socket::recv(line.as_fd(), &mut buf, &mut Vec::new()) {
        lines.push(&buf[..n]);
        loop {
            let event = match lines.pop::<Request>() {
                Ok(Some(request)) => Event::Asked(request),
                Ok(None) => break,
                Err(message) => Event::Nonsense(message),
            };
            if events.send(event).is_err() {
                return;
            }
        }
    }
    let _ = events.send(Event::HungUp);
}

fn say(control: &UnixStream, reply: &Reply) {
    // A protunel that is gone is noticed by the reader.
    let _ = socket::send(control.as_fd(), &encode(reply), &[]);
}
