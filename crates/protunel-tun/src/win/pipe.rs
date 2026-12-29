//! Named pipes for one reader and one writer thread at the same time (hence
//! overlapped, with an event for each operation) that can be stopped from a
//! third.

use std::ffi::c_void;
use std::io;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::time::Duration;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Pipes::*;
use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects, INFINITE};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use super::wide;

/// Full access for the system and administrators, read and write for whoever
/// is logged in at the machine, nothing for anyone over the network.
pub const LOGGED_IN_USERS: &str = "D:P(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)";

/// The same for one account, given its SID.
pub fn only_user(sid: &str) -> String {
    format!("D:P(D;;GA;;;NU)(A;;GA;;;SY)(A;;GRGW;;;{sid})")
}

pub struct Handle(pub HANDLE);
// A handle is a number; the calls made with it here are safe from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn event() -> io::Result<Handle> {
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() { Err(io::Error::last_os_error()) } else { Ok(Handle(event)) }
}

struct Inner {
    pipe: Handle,
    /// Set once by `stop`; ends every wait, now and later.
    stop: Handle,
}

#[derive(Clone)]
pub struct Pipe(Arc<Inner>);

impl Pipe {
    /// The only instance of `name`, for one local client that `sddl` lets in.
    pub fn create(name: &str, sddl: &str, buffer: u32) -> io::Result<Self> {
        let mut descriptor: *mut c_void = null_mut();
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(sddl).as_ptr(), SDDL_REVISION_1, &mut descriptor, null_mut())
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        // FIRST_PIPE_INSTANCE: fails when someone else already owns the name.
        let pipe = unsafe {
            CreateNamedPipeW(
                wide(name).as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                buffer,
                buffer,
                0,
                &attributes,
            )
        };
        let error = io::Error::last_os_error();
        unsafe { LocalFree(descriptor) };
        Self::wrap(pipe, error)
    }

    pub fn open(name: &str) -> io::Result<Self> {
        // The other end may learn who we are, but not act as us.
        let flags = FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION;
        let access = GENERIC_READ | GENERIC_WRITE;
        let pipe = unsafe { CreateFileW(wide(name).as_ptr(), access, 0, null(), OPEN_EXISTING, flags, null_mut()) };
        Self::wrap(pipe, io::Error::last_os_error())
    }

    fn wrap(pipe: HANDLE, error: io::Error) -> io::Result<Self> {
        if pipe == INVALID_HANDLE_VALUE {
            return Err(error);
        }
        let pipe = Handle(pipe);
        Ok(Self(Arc::new(Inner { pipe, stop: event()? })))
    }

    pub fn raw(&self) -> HANDLE {
        self.0.pipe.0
    }

    /// Waits for the client.
    pub fn accept(&self, timeout: Duration) -> io::Result<()> {
        let timeout = timeout.as_millis().min(INFINITE as u128 - 1) as u32;
        match self.overlapped(timeout, |op| unsafe { ConnectNamedPipe(self.raw(), op) }) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32) => Ok(()),
            other => other.map(|_| ()),
        }
    }

    /// Never returns zero: a closed pipe is an error.
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let (ptr, len) = (buf.as_mut_ptr(), buf.len() as u32);
        match self.overlapped(INFINITE, |op| unsafe { ReadFile(self.raw(), ptr, len, null_mut(), op) })? {
            0 => Err(io::ErrorKind::BrokenPipe.into()),
            n => Ok(n),
        }
    }

    pub fn write_all(&self, mut buf: &[u8]) -> io::Result<()> {
        while !buf.is_empty() {
            let (ptr, len) = (buf.as_ptr(), buf.len() as u32);
            let n = self.overlapped(INFINITE, |op| unsafe { WriteFile(self.raw(), ptr, len, null_mut(), op) })?;
            buf = &buf[n..];
        }
        Ok(())
    }

    /// Ends every read and write on this end, now and later. The other end
    /// sees the pipe close once the last clone is dropped.
    pub fn stop(&self) {
        unsafe { SetEvent(self.0.stop.0) };
    }

    fn overlapped(&self, timeout_ms: u32, start: impl FnOnce(*mut OVERLAPPED) -> i32) -> io::Result<usize> {
        let done = event()?;
        let mut op: OVERLAPPED = unsafe { std::mem::zeroed() };
        op.hEvent = done.0;
        if start(&mut op) == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
                return Err(error);
            }
        }
        // `stop` first: when both are set, stopping wins.
        let waits = [self.0.stop.0, done.0];
        let why = match unsafe { WaitForMultipleObjects(2, waits.as_ptr(), 0, timeout_ms) } {
            r if r == WAIT_OBJECT_0 + 1 => None,
            WAIT_TIMEOUT => Some(io::ErrorKind::TimedOut),
            _ => Some(io::ErrorKind::ConnectionAborted),
        };
        // The system writes to `op` and the buffer until the operation is over,
        // so a cancelled one is waited for as well.
        if why.is_some() {
            unsafe { CancelIoEx(self.raw(), &op) };
        }
        let mut n = 0;
        let ok = unsafe { GetOverlappedResult(self.raw(), &op, &mut n, 1) };
        let error = io::Error::last_os_error();
        match why {
            Some(kind) => Err(kind.into()),
            None if ok == 0 => Err(error),
            None => Ok(n as usize),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn pair(tag: &str) -> (Pipe, Pipe) {
        let name = format!(r"\\.\pipe\protunel-tun-test-{tag}-{}", std::process::id());
        let server = Pipe::create(&name, LOGGED_IN_USERS, 4096).unwrap();
        assert!(Pipe::create(&name, LOGGED_IN_USERS, 4096).is_err(), "the name was taken twice");
        let client = Pipe::open(&name).unwrap();
        server.accept(Duration::from_secs(5)).unwrap();
        assert!(Pipe::open(&name).is_err(), "a second client got in");
        (server, client)
    }

    #[test]
    fn win_both_ways_at_once() {
        let (server, client) = pair("both");
        let data: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
        let copy = |from: Pipe, to: Pipe, data: Vec<u8>| {
            let sent = data.clone();
            let writer = std::thread::spawn(move || to.write_all(&sent).unwrap());
            std::thread::spawn(move || {
                let mut got = Vec::new();
                let mut buf = [0; 8192];
                while got.len() < data.len() {
                    let n = from.read(&mut buf).unwrap();
                    got.extend_from_slice(&buf[..n]);
                }
                writer.join().unwrap();
                assert!(got == data);
            })
        };
        let a = copy(server.clone(), client.clone(), data.clone());
        let b = copy(client, server, data);
        a.join().unwrap();
        b.join().unwrap();
    }

    #[test]
    fn win_stopping_and_closing_end_a_read() {
        let (server, client) = pair("stop");
        let reader = { let c = client.clone(); std::thread::spawn(move || c.read(&mut [0; 8])) };
        std::thread::sleep(Duration::from_millis(50));
        client.stop();
        assert!(reader.join().unwrap().is_err());
        assert!(client.read(&mut [0; 8]).is_err(), "a later read must fail too");
        drop(client);
        assert!(server.read(&mut [0; 8]).is_err());
    }

    #[test]
    fn win_accept_gives_up() {
        let name = format!(r"\\.\pipe\protunel-tun-test-alone-{}", std::process::id());
        let server = Pipe::create(&name, LOGGED_IN_USERS, 4096).unwrap();
        let start = Instant::now();
        assert_eq!(server.accept(Duration::from_millis(100)).unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
