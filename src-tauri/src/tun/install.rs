//! Installing the helper, and approving networks for it: runs it with administrator
//! rights, which is where Windows asks the person.

use std::path::PathBuf;

use protunel_tun::proto::exit;
use protunel_tun::win::{service, wide};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_CANCELLED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

pub fn resource(app: &AppHandle, name: &str) -> Result<PathBuf, String> {
    let path = app
        .path()
        .resolve(format!("resources/{name}"), tauri::path::BaseDirectory::Resource)
        .map_err(|e| e.to_string())?;
    // A development build without the engine has an empty stand-in (build.rs).
    match std::fs::metadata(&path) {
        Ok(m) if m.len() > 0 => Ok(path),
        _ => Err(format!("{name} is missing from this copy of protunel")),
    }
}

/// Also approves `items`, unless there are none. False when the person said no.
pub async fn install(app: &AppHandle, items: Vec<String>) -> Result<bool, String> {
    let helper = resource(app, "protunel-network-service.exe")?;
    resource(app, "wintun.dll")?;
    tauri::async_runtime::spawn_blocking(move || run_elevated(helper, "install", &items)).await.map_err(|e| e.to_string())?
}

/// By the installed copy, never the one in the person's own folder.
pub async fn approve(_app: &AppHandle, items: Vec<String>) -> Result<bool, String> {
    let helper = service::home()?.join(service::EXE);
    tauri::async_runtime::spawn_blocking(move || run_elevated(helper, "approve", &items)).await.map_err(|e| e.to_string())?
}

fn run_elevated(helper: PathBuf, command: &str, items: &[String]) -> Result<bool, String> {
    let mut arguments = command.to_string();
    // With networks it asks in a window of its own.
    let (show, patience) = if items.is_empty() {
        (SW_HIDE, 60_000)
    } else {
        // No quoting: nothing that passes has a space or a quote.
        protunel_tun::approval::check(items)?;
        arguments = [&[arguments, protunel_tun::win::account()?], items].concat().join(" ");
        (SW_SHOWNORMAL, 600_000)
    };
    // Tauri may hand out \\?\C:\..., which the shell does not take.
    let path = helper.to_string_lossy();
    let file = wide(path.strip_prefix(r"\\?\").unwrap_or(&path));
    let (verb, arguments) = (wide("runas"), wide(&arguments));
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = arguments.as_ptr();
    info.nShow = show;
    unsafe {
        if ShellExecuteExW(&mut info) == 0 {
            return match GetLastError() {
                ERROR_CANCELLED => Ok(false),
                e => Err(std::io::Error::from_raw_os_error(e as i32).to_string()),
            };
        }
        let done = WaitForSingleObject(info.hProcess, patience) == WAIT_OBJECT_0;
        let mut code = 1;
        let read = GetExitCodeProcess(info.hProcess, &mut code) != 0;
        CloseHandle(info.hProcess);
        match (done && read, code) {
            (true, 0) => Ok(true),
            (true, exit::DECLINED) => Ok(false),
            (true, code) => Err(protunel_tun::proto::install_failure(code).to_string()),
            _ => Err("the installer did not finish".into()),
        }
    }
}
