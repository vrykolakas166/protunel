//! protunel's end of the conversation with the helper.

use std::io;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY};
use windows_sys::Win32::System::Services::{SERVICE_QUERY_STATUS, SERVICE_START};

use super::{pipe::Pipe, service};
use crate::proto::{encode, Lines, Reply, Request, CONTROL_PIPE, PROTOCOL};

const START_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    NotInstalled,
    /// It speaks another version of the protocol.
    Outdated,
    /// Another protunel, of this or another user, is using it.
    Busy,
    Other(String),
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Failure::Other(e.to_string())
    }
}

/// The card exists only as long as this does.
pub struct Client {
    pipe: Pipe,
}

/// Reads what the helper says. One per client, on its own thread.
pub struct Replies {
    pipe: Pipe,
    lines: Lines,
}

/// Starts the service and says hello. Blocks for up to [`START_TIMEOUT`].
pub fn connect() -> Result<(Client, Replies), Failure> {
    let service = service::open(SERVICE_START | SERVICE_QUERY_STATUS)?.ok_or(Failure::NotInstalled)?;
    let deadline = Instant::now() + START_TIMEOUT;
    let pipe = loop {
        // Again each time round: a service that is still stopping from the last
        // session accepts the start and then goes away.
        let started = service::start(&service);
        let opened = Pipe::open(CONTROL_PIPE);
        let error = match (started, opened) {
            (_, Ok(pipe)) => break pipe,
            (Err(e), _) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => return Err(e.into()),
            (Err(e), _) | (_, Err(e)) => e,
        };
        if Instant::now() > deadline {
            return Err(match error.raw_os_error().map(|e| e as u32) {
                Some(ERROR_PIPE_BUSY) => Failure::Busy,
                Some(ERROR_FILE_NOT_FOUND) => Failure::Other("the network service did not start".into()),
                _ => error.into(),
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !service::owns(&service, &pipe)? {
        return Err(Failure::Other("another program answers in place of the network service".into()));
    }
    let client = Client { pipe: pipe.clone() };
    let mut replies = Replies { pipe, lines: Lines::default() };
    client.send(&Request::Hello { protocol: PROTOCOL })?;
    match replies.recv() {
        Ok(Reply::Hello { protocol: PROTOCOL }) => Ok((client, replies)),
        Ok(_) => Err(Failure::Outdated),
        Err(e) => Err(Failure::Other(e)),
    }
}

impl Client {
    pub fn send(&self, request: &Request) -> io::Result<()> {
        self.pipe.write_all(&encode(request))
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Frees `Replies` too, and with it the last handle: the helper sees the
        // pipe close and removes the card.
        self.pipe.stop();
    }
}

impl Replies {
    /// The next message; an error means the helper is gone.
    pub fn recv(&mut self) -> Result<Reply, String> {
        loop {
            if let Some(reply) = self.lines.pop()? {
                return Ok(reply);
            }
            let mut buf = [0; 4096];
            let n = self.pipe.read(&mut buf).map_err(|e| e.to_string())?;
            self.lines.push(&buf[..n]);
        }
    }
}
