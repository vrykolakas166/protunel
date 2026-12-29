//! The Windows service around a [`session`](crate::session). protunel starts
//! it; it serves one conversation and stops.

use std::sync::OnceLock;
use std::time::Duration;

use protunel_tun::proto::{CONTROL_PIPE, SERVICE};
use protunel_tun::win::pipe::{Pipe, LOGGED_IN_USERS};
use protunel_tun::win::wide;
use windows_sys::core::PWSTR;
use windows_sys::Win32::Foundation::{ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows_sys::Win32::System::Services::*;

/// How long an idle service waits for the protunel that started it.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(15);

static CONTROL: OnceLock<Pipe> = OnceLock::new();

pub fn run() -> Result<(), String> {
    let mut name = wide(SERVICE);
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None },
    ];
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        return Err("this program is started by Windows as a service".into());
    }
    Ok(())
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    let handle = RegisterServiceCtrlHandlerExW(wide(SERVICE).as_ptr(), Some(on_control), std::ptr::null());
    if handle.is_null() {
        return;
    }
    let report = |state, code| {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
            dwWin32ExitCode: code,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: 0,
            dwWaitHint: if state == SERVICE_START_PENDING { 5000 } else { 0 },
        };
        SetServiceStatus(handle, &status);
    };
    report(SERVICE_START_PENDING, NO_ERROR);
    // Names left by a service that was killed. Windows starts it again for this
    // (`install::register`).
    crate::names::clear();
    let code = match Pipe::create(CONTROL_PIPE, LOGGED_IN_USERS, 64 * 1024) {
        Ok(pipe) => {
            let pipe = CONTROL.get_or_init(|| pipe);
            report(SERVICE_RUNNING, NO_ERROR);
            if pipe.accept(CLIENT_TIMEOUT).is_ok() {
                crate::session::serve(pipe);
            }
            NO_ERROR
        }
        Err(e) => e.raw_os_error().unwrap_or(1) as u32,
    };
    report(SERVICE_STOPPED, code);
}

unsafe extern "system" fn on_control(control: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            // Ends the conversation, and with it the card and then the service.
            if let Some(pipe) = CONTROL.get() {
                pipe.stop();
            }
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}
