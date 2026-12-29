//! One conversation with protunel: from the moment it connects until it hangs
//! up. Whatever happens, the card is gone at the end.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use protunel_tun::approval::{list_of, Approved};
use protunel_tun::net::{self, Net};
use protunel_tun::proto::{encode, Lines, Reply, Request, MTU, PROTOCOL};
use protunel_tun::win::account_of;
use protunel_tun::win::pipe::{only_user, Pipe};
use protunel_tun::{frame, names, win};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Security::{RevertToSelf, TOKEN_QUERY};
use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken, WaitForSingleObject};

use crate::card::Card;

const ENGINE_TIMEOUT: Duration = Duration::from_secs(10);
/// How often to look for other networks and name servers.
const LOOK: Duration = Duration::from_secs(2);
const BATCH: usize = 256 * 1024;
const PACKET_PIPE_BUFFER: u32 = 1024 * 1024;

/// The working card, shared with the thread that notices the engine leaving.
type Current = Arc<Mutex<Option<Arc<Card>>>>;

pub fn serve(control: &Pipe) {
    let current = Current::default();
    let mut live: Option<Live> = None;
    let mut lines = Lines::default();
    let mut buf = [0; 4096];
    let mut greeted = false;
    'talking: while let Ok(n) = control.read(&mut buf) {
        lines.push(&buf[..n]);
        loop {
            let request = match lines.pop::<Request>() {
                Ok(Some(request)) => request,
                Ok(None) => break,
                // Nothing after a message that makes no sense can be trusted.
                Err(message) => {
                    say(control, &Reply::Error { message });
                    break 'talking;
                }
            };
            let result = match request {
                Request::Hello { .. } => {
                    greeted = true;
                    Ok(Reply::Hello { protocol: PROTOCOL })
                }
                _ if !greeted => break 'talking,
                Request::Open { routes } => {
                    if current.lock().unwrap().is_some() {
                        Err("the card is already open".into())
                    } else {
                        // Waits for the threads of a card that just went.
                        drop(live.take());
                        Live::open(control, &routes, &current).map(|(opened, pending)| {
                            live = Some(opened);
                            Reply::Up { pending }
                        })
                    }
                }
                Request::Routes { routes } => net::parse_all(&routes).and_then(|nets| {
                    let card = current.lock().unwrap().clone().ok_or("the card is not open")?;
                    let (nets, pending) = allowed(&approved(&client_sid(control)?), &nets);
                    card.set_routes(&nets).map(|()| Reply::Routed { pending })
                }),
                Request::Names { names, except } => names::parse_all(&names, &except).and_then(|(names, except)| {
                    let card = current.lock().unwrap().clone().ok_or("the card is not open")?;
                    let (names, pending) = approved(&client_sid(control)?).names(names);
                    card.set_names(&names, &except).map(|()| Reply::Named { pending })
                }),
            };
            say(control, &result.unwrap_or_else(|message| Reply::Error { message }));
        }
    }
    drop(live);
}

fn say(control: &Pipe, reply: &Reply) {
    // A client that is gone is noticed by the next read.
    let _ = control.write_all(&encode(reply));
}

/// The card, the engine's pipe, and the threads copying between them.
struct Live {
    pipe: Pipe,
    watcher: Option<JoinHandle<()>>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.pipe.stop();
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}

impl Live {
    fn open(control: &Pipe, routes: &[String], current: &Current) -> Result<(Self, Vec<String>), String> {
        let sid = client_sid(control)?;
        let (nets, pending) = allowed(&approved(&sid), &net::parse_all(routes)?);
        // Not guessable, and open only to the account that asked.
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|e| e.to_string())?;
        let name = format!(r"\\.\pipe\protunel-tun-{:032x}", u128::from_ne_bytes(random));
        let sddl = only_user(&sid);
        let pipe = Pipe::create(&name, &sddl, PACKET_PIPE_BUFFER).map_err(|e| format!("creating the engine's pipe: {e}"))?;
        say(control, &Reply::Opening { pipe: name });
        // The engine first: no route may lead to a card that nobody serves.
        pipe.accept(ENGINE_TIMEOUT).map_err(|_| "the engine did not connect")?;

        let card = Arc::new(Card::open()?);
        card.set_routes(&nets)?;
        *current.lock().unwrap() = Some(card.clone());

        let stop = Arc::new(AtomicBool::new(false));
        let inbound = {
            let (card, pipe, stop) = (card.clone(), pipe.clone(), stop.clone());
            std::thread::spawn(move || {
                let result = pipe_to_card(&pipe, &card);
                stop.store(true, Ordering::Release);
                result
            })
        };
        let guarding = {
            let (card, stop) = (card.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut looked = Instant::now();
                while !stop.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(100));
                    if looked.elapsed() >= LOOK {
                        // Tried again at the next look.
                        let _ = card.check();
                        looked = Instant::now();
                    }
                }
            })
        };
        let watcher = {
            let (control, pipe, current) = (control.clone(), pipe.clone(), current.clone());
            std::thread::spawn(move || {
                let outbound = card_to_pipe(&card, &pipe, &stop);
                pipe.stop();
                let inbound = inbound.join().unwrap_or_else(|_| Err("the packet thread failed".into()));
                let _ = guarding.join();
                current.lock().unwrap().take();
                drop(card);
                let message = outbound.and(inbound).err().unwrap_or_default();
                say(&control, &Reply::Down { message });
            })
        };
        Ok((Self { pipe, watcher: Some(watcher) }, pending))
    }
}

fn pipe_to_card(pipe: &Pipe, card: &Card) -> Result<(), String> {
    let mut buf = vec![0u8; BATCH];
    let mut end = 0;
    loop {
        end += pipe.read(&mut buf[end..]).map_err(|e| format!("the engine stopped: {e}"))?;
        let used = frame::drain(&buf[..end], MTU, |p| card.send(p))?;
        buf.copy_within(used..end, 0);
        end -= used;
    }
}

fn card_to_pipe(card: &Card, pipe: &Pipe, stop: &AtomicBool) -> Result<(), String> {
    let event = card.read_event();
    let mut out = Vec::with_capacity(BATCH);
    while !stop.load(Ordering::Acquire) {
        out.clear();
        while out.len() + 2 + MTU <= BATCH && card.receive(|p| {
            // IPv4 only: Windows also sends IPv6 discovery into every card.
            if (frame::MIN_PACKET..=MTU).contains(&p.len()) && p[0] >> 4 == 4 {
                frame::push(&mut out, p);
            }
        })? {}
        if out.is_empty() {
            // Not for ever, so that `stop` is noticed.
            unsafe { WaitForSingleObject(event, 200) };
        } else {
            pipe.write_all(&out).map_err(|e| format!("the engine stopped: {e}"))?;
        }
    }
    Ok(())
}

/// What an administrator allowed this account. Read each time: it may have grown.
fn approved(sid: &str) -> Approved {
    list_of(sid).map(|path| Approved::load(&path)).unwrap_or_default()
}

/// The routes that may be made, and the others for protunel to ask about.
fn allowed(approved: &Approved, nets: &[Net]) -> (Vec<Net>, Vec<String>) {
    let (yes, no) = approved.ranges(nets);
    (yes, no.iter().map(Net::to_string).collect())
}

/// The account at the other end of the control pipe, as a SID string.
fn client_sid(control: &Pipe) -> Result<String, String> {
    let last = |what: &str| format!("{what}: {}", std::io::Error::last_os_error());
    let mut token: HANDLE = std::ptr::null_mut();
    unsafe {
        if ImpersonateNamedPipeClient(control.raw()) == 0 {
            return Err(last("identifying the caller"));
        }
        // As ourselves: the client's identity may only be looked at.
        let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut token);
        let error = last("reading the caller's token");
        if RevertToSelf() == 0 {
            // Carrying on as somebody else is not an option.
            std::process::abort();
        }
        if opened == 0 {
            return Err(error);
        }
        account_of(&win::pipe::Handle(token))
    }
}
