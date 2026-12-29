//! The helper's Windows service, as seen by an ordinary user.

use std::io;
use std::path::PathBuf;
use std::ptr::null;

use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath};

use super::pipe::Pipe;
use super::wide;
use crate::proto::SERVICE;

/// In [`home`].
pub const EXE: &str = "protunel-network-service.exe";

/// Asked of Windows, not of the environment: that comes from the user, and
/// the helper runs with more rights than they have.
pub fn known_folder(id: &windows_sys::core::GUID) -> Result<PathBuf, String> {
    let mut path: *mut u16 = std::ptr::null_mut();
    let e = unsafe { SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut path) };
    let found = (e == 0).then(|| unsafe {
        let len = (0..).take_while(|i| *path.add(*i) != 0).count();
        PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(path, len)))
    });
    unsafe { CoTaskMemFree(path.cast()) };
    found.ok_or_else(|| format!("finding a system folder: error {e:#x}"))
}

/// `Program Files\protunel\network`. The `.msi` puts the app itself in the folder
/// above, so that one is shared.
pub fn home() -> Result<PathBuf, String> {
    Ok(known_folder(&FOLDERID_ProgramFiles)?.join("protunel").join("network"))
}

pub struct ScHandle(pub SC_HANDLE);
impl Drop for ScHandle {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

fn some(handle: SC_HANDLE) -> io::Result<ScHandle> {
    if handle.is_null() { Err(io::Error::last_os_error()) } else { Ok(ScHandle(handle)) }
}

pub fn manager(access: u32) -> io::Result<ScHandle> {
    some(unsafe { OpenSCManagerW(null(), null(), access) })
}

/// `None` when the service is not installed.
pub fn open(access: u32) -> io::Result<Option<ScHandle>> {
    let manager = manager(SC_MANAGER_CONNECT)?;
    match some(unsafe { OpenServiceW(manager.0, wide(SERVICE).as_ptr(), access) }) {
        Err(e) if e.raw_os_error() == Some(ERROR_SERVICE_DOES_NOT_EXIST as i32) => Ok(None),
        other => other.map(Some),
    }
}

/// State and process of the service.
pub fn status(service: &ScHandle) -> io::Result<(SERVICE_STATUS_CURRENT_STATE, u32)> {
    let mut status: SERVICE_STATUS_PROCESS = unsafe { std::mem::zeroed() };
    let mut needed = 0;
    let size = size_of_val(&status) as u32;
    if unsafe { QueryServiceStatusEx(service.0, SC_STATUS_PROCESS_INFO, (&raw mut status).cast(), size, &mut needed) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((status.dwCurrentState, status.dwProcessId))
}

pub fn installed() -> bool {
    matches!(open(SERVICE_QUERY_STATUS), Ok(Some(_)))
}

/// Asks for a start; fine if it is running already.
pub fn start(service: &ScHandle) -> io::Result<()> {
    if unsafe { StartServiceW(service.0, 0, null()) } == 0 {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_SERVICE_ALREADY_RUNNING as i32) {
            return Err(e);
        }
    }
    Ok(())
}

/// The pipe really leads to the service, not to a program that took its name.
pub fn owns(service: &ScHandle, pipe: &Pipe) -> io::Result<bool> {
    let mut pid = 0;
    if unsafe { GetNamedPipeServerProcessId(pipe.raw(), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pid != 0 && pid == status(service)?.1)
}
