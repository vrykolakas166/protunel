//! The worker's hold on the helper and the engine, on Linux. The helper is
//! started through `pkexec`. The packages' polkit action lets the person at the
//! computer do that without a password; any other copy is asked for one, so there
//! it is only started right after the person asked for it. It is kept while the
//! switch is on.

use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protunel_tun::linux::socket;
use protunel_tun::proto::{encode, Lines, Reply, Request, PROTOCOL};
use tauri::{AppHandle, Manager};
use tokio::process::{Child, ChildStdin};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use super::worker::{other, Fault};
use super::{wanted, Problem, Tun};
use crate::vpn::process::scrub;

pub const KEPT: bool = true;
/// In messages.
pub const NAME: &str = "the network helper";
const PKEXEC: &str = "/usr/bin/pkexec";
const PKCHECK: &str = "/usr/bin/pkcheck";
/// In `installer/com.admin.protunel.policy`, with the path it is about.
const ACTION: &str = "com.admin.protunel.network";
const INSTALLED: &str = "/usr/lib/protunel/resources/protunel-network-helper";
const HELPER: &str = "protunel-network-helper";
const APPROVE: &str = "protunel-network-approve";
const ENGINE: &str = "protunel-tun-engine";
/// `pkexec`'s own exit codes.
const DISMISSED: i32 = 126;
const REFUSED: i32 = 127;

/// This copy can ask for rights and has the parts it needs. An AppImage cannot:
/// root may not read the place it is mounted at.
pub fn supported(app: &AppHandle) -> bool {
    std::env::var_os("APPIMAGE").is_none() && Path::new(PKEXEC).exists() && resource(app, HELPER).is_ok() && resource(app, ENGINE).is_ok()
}

fn resource(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    let path = app
        .path()
        .resolve(format!("resources/{name}"), tauri::path::BaseDirectory::Resource)
        .map_err(|e| e.to_string())?;
    // A development build without them has empty stand-ins (build.rs).
    match std::fs::metadata(&path) {
        Ok(m) if m.len() > 0 => Ok(path),
        _ => Err(format!("{name} is missing from this copy of protunel")),
    }
}

/// Dropping this hangs up, and the helper ends with the card.
pub struct Helper {
    line: UnixStream,
    pub replies: UnboundedReceiver<Result<Reply, String>>,
    /// Descriptors that came with `opening`.
    descriptors: Arc<Mutex<Vec<OwnedFd>>>,
}

impl Drop for Helper {
    fn drop(&mut self) {
        // The reading thread has a copy.
        let _ = self.line.shutdown(std::net::Shutdown::Both);
    }
}

pub async fn connect(app: &AppHandle) -> Result<Helper, Fault> {
    let may_ask = app.state::<Tun>().may_ask.swap(false, Ordering::Relaxed);
    if !supported(app) {
        return Err((Problem::HelperMissing, String::new()));
    }
    // As the action names it: pkexec compares the text.
    let program = resource(app, HELPER).map_err(other)?.canonicalize().map_err(other)?;
    if !may_ask && !allowed(&program).await {
        return Err((Problem::NeedsPermission, String::new()));
    }
    let (line, theirs) = UnixStream::pair().map_err(other)?;
    let mut command = tokio::process::Command::new(PKEXEC);
    command.arg(program).stdin(Stdio::from(OwnedFd::from(theirs))).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    without_terminal(&mut command);
    let mut asking = command.spawn().map_err(|e| other(format!("pkexec: {e}")))?;
    drop(command);

    let descriptors = Arc::new(Mutex::new(Vec::new()));
    let (tx, replies) = unbounded_channel();
    let reading = line.try_clone().map_err(other)?;
    let arrived = descriptors.clone();
    std::thread::spawn(move || {
        let mut lines = Lines::default();
        let mut buf = [0; 4096];
        loop {
            let mut fds = Vec::new();
            let result = match socket::recv(reading.as_fd(), &mut buf, &mut fds) {
                Ok(0) => Err("it hung up".to_string()),
                Ok(n) => Ok(lines.push(&buf[..n])),
                Err(e) => Err(e.to_string()),
            };
            arrived.lock().unwrap().extend(fds);
            loop {
                let reply = match result.clone().and_then(|()| lines.pop::<Reply>()) {
                    Ok(None) => break,
                    Ok(Some(reply)) => Ok(reply),
                    Err(e) => Err(e),
                };
                let last = reply.is_err();
                if tx.send(reply).is_err() || last {
                    return;
                }
            }
        }
    });
    let mut helper = Helper { line, replies, descriptors };
    helper.send(&Request::Hello { protocol: PROTOCOL })?;

    // As long as the person takes, unless they turn the switch off meanwhile.
    let mut look = tokio::time::interval(Duration::from_millis(300));
    loop {
        tokio::select! {
            biased;
            reply = helper.replies.recv() => match reply {
                Some(Ok(Reply::Hello { protocol: PROTOCOL })) => break,
                Some(Ok(_)) => return Err((Problem::HelperOutdated, String::new())),
                _ => return Err(ended(asking.wait().await.ok().and_then(|s| s.code()))),
            },
            _ = look.tick() => if !wanted(app) {
                return Err((Problem::NeedsPermission, String::new()));
            },
        }
    }
    // pkexec became the helper; from here on hanging up is what ends it.
    tauri::async_runtime::spawn(async move { asking.wait().await });
    Ok(helper)
}

/// Without a terminal of its own, pkexec cannot fall back to asking in the one
/// protunel was started from.
fn without_terminal(command: &mut tokio::process::Command) {
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
}

/// Asks for an administrator's password; the dialog names `items`. False when the
/// person closed it. "refused" is for the page to explain.
pub async fn approve(app: &AppHandle, items: Vec<String>) -> Result<bool, String> {
    protunel_tun::approval::check(&items)?;
    let program = resource(app, APPROVE)?.canonicalize().map_err(|e| e.to_string())?;
    let mut command = tokio::process::Command::new(PKEXEC);
    command.arg(program).args(items).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    without_terminal(&mut command);
    match command.status().await.map_err(|e| format!("pkexec: {e}"))?.code() {
        Some(0) => Ok(true),
        Some(DISMISSED) => Ok(false),
        Some(REFUSED) => Err("refused".into()),
        code => Err(format!("the approval failed ({code:?})")),
    }
}

/// `pkexec` would start this without a question.
async fn allowed(program: &Path) -> bool {
    if program != Path::new(INSTALLED) {
        return false;
    }
    let check = tokio::process::Command::new(PKCHECK)
        .args(["--action-id", ACTION, "--process", &std::process::id().to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status();
    matches!(tokio::time::timeout(Duration::from_secs(5), check).await, Ok(Ok(status)) if status.success())
}

fn ended(code: Option<i32>) -> Fault {
    match code {
        Some(DISMISSED) => (Problem::NeedsPermission, String::new()),
        Some(REFUSED) => (Problem::Refused, String::new()),
        code => (Problem::Other, format!("the network helper did not start ({code:?})")),
    }
}

/// The helper, if it can serve another card. Forgets what it said about the last.
pub fn usable(mut helper: Helper) -> Option<Helper> {
    while let Ok(reply) = helper.replies.try_recv() {
        reply.ok()?;
    }
    helper.descriptors.lock().unwrap().clear();
    (!helper.replies.is_closed()).then_some(helper)
}

impl Helper {
    pub fn send(&self, request: &Request) -> Result<(), Fault> {
        socket::send(self.line.as_fd(), &encode(request), &[]).map_err(other)
    }

    pub fn start_engine(&mut self, app: &AppHandle, config: &Path, folder: &Path) -> Result<Engine, Fault> {
        let descriptors: Vec<OwnedFd> = std::mem::take(&mut *self.descriptors.lock().unwrap());
        let [card, lifeline]: [OwnedFd; 2] =
            descriptors.try_into().map_err(|_| other("the network helper did not hand over the card"))?;
        let engine = resource(app, ENGINE).map_err(other)?;
        let mut command = tokio::process::Command::new(engine);
        scrub(&mut command, folder);
        let numbers = [card.as_raw_fd(), lifeline.as_raw_fd()];
        // Its standard input stays open as long as protunel runs, however that ends.
        command.arg(config).args(numbers.map(|n| n.to_string())).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 || numbers.iter().any(|n| libc::fcntl(*n, libc::F_SETFD, 0) < 0) {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn().map_err(|e| other(format!("starting the engine: {e}")))?;
        // Waiting for a child closes its input, unless it was taken out.
        let _input = child.stdin.take();
        // Our copies of the card and the lifeline close here: the card must go
        // when the engine does.
        Ok(Engine { child, _input })
    }
}

pub struct Engine {
    pub child: Child,
    /// The engine ends when this closes.
    _input: Option<ChildStdin>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The action, its path and what it allows are only names to polkit: a
    /// mistake would show as a password prompt, or as a right for too many.
    #[test]
    fn the_polkit_action_matches() {
        let policy = include_str!("../../installer/com.admin.protunel.policy");
        assert!(policy.contains(&format!("<action id=\"{ACTION}\">")));
        assert!(policy.contains(&format!("exec.path\">{INSTALLED}</annotate>")));
        let (start, approval) = policy.split_once(&format!("<action id=\"{ACTION}.approve\">")).unwrap();
        for (who, what) in [("any", "auth_admin"), ("inactive", "auth_admin"), ("active", "yes")] {
            assert!(start.contains(&format!("<allow_{who}>{what}</allow_{who}>")), "{who}");
            // Always the password, and always what it is for.
            assert!(approval.contains(&format!("<allow_{who}>auth_admin</allow_{who}>")), "{who}");
        }
        assert!(approval.contains(&format!("exec.path\">{}</annotate>", INSTALLED.replace(HELPER, APPROVE))));
        assert_eq!(approval.matches("$(command_line)</message>").count(), 2);
    }
}
