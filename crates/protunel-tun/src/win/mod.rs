//! Windows: the pipes, the machine's networks, and talking to the helper.

pub mod client;
pub mod machine;
pub mod pipe;
pub mod service;

use windows_sys::Win32::Foundation::{LocalFree, HANDLE};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

fn last(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

/// The account this program runs as, as a SID string.
pub fn account() -> Result<String, String> {
    let mut token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(last("reading this program's token"));
    }
    account_of(&pipe::Handle(token))
}

/// The account of a token opened with TOKEN_QUERY.
pub fn account_of(token: &pipe::Handle) -> Result<String, String> {
    unsafe {
        let mut buf = [0u64; 32];
        let mut size = 0;
        if GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32, &mut size) == 0 {
            return Err(last("reading an account"));
        }
        let user = &*buf.as_ptr().cast::<TOKEN_USER>();
        let mut text: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return Err(last("reading a SID"));
        }
        let len = (0..).take_while(|i| *text.add(*i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Ok(sid)
    }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
