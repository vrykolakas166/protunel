//! Installing and removing the service. protunel lives in the user's own
//! folder, which any of their programs can change, so a service must not run
//! from there: this copies itself and wintun.dll to `Program Files`.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use protunel_tun::proto::{exit, install_failure, SERVICE};
use protunel_tun::win::service::{manager, open, status, ScHandle};
use protunel_tun::win::wide;
use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::{LocalFree, ERROR_SERVICE_MARKED_FOR_DELETE, ERROR_SERVICE_NOT_ACTIVE};
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;
use windows_sys::Win32::Storage::FileSystem::DELETE;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramFiles, FOLDERID_System, SHGetKnownFolderPath};

const EXE: &str = "protunel-network-service.exe";
const DLL: &str = "wintun.dll";
/// Wintun 0.14.1, amd64, from https://www.wintun.net/builds/wintun-0.14.1.zip.
/// Checked because it is about to be copied from a folder anyone can write to.
const DLL_SHA256: &str = "e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce";
const TITLE: &str = "protunel Network Service";
const ABOUT: &str = "Provides the virtual network adapter for the All apps feature in protunel. Runs only while All apps is on.";
/// Windows' defaults, plus: whoever is logged in may start it and see its state.
const ACCESS: &str = "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWRPLORC;;;IU)";

fn last(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

/// Asked of Windows, not of the environment: that comes from the user, and
/// this runs with more rights than they have.
fn known_folder(id: &windows_sys::core::GUID) -> Result<PathBuf, String> {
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
fn home() -> Result<PathBuf, String> {
    Ok(known_folder(&FOLDERID_ProgramFiles)?.join("protunel").join("network"))
}

/// Installs, or replaces, the service. The number is a `proto::exit` code.
pub fn install() -> Result<(), (u32, String)> {
    let as_code = |code| move |message| (code, message);
    let source = std::env::current_exe().map_err(|e| (exit::FAILED, e.to_string()))?;
    let exe = std::fs::read(&source).map_err(|e| (exit::FAILED, format!("reading {}: {e}", source.display())))?;
    let dll = std::fs::read(source.with_file_name(DLL)).map_err(|e| (exit::WRONG_DLL, format!("reading {DLL}: {e}")))?;
    let hash: String = Sha256::digest(&dll).iter().map(|b| format!("{b:02x}")).collect();
    if hash != DLL_SHA256 {
        return Err((exit::WRONG_DLL, format!("{DLL} is not the expected version")));
    }

    // First, so a prompt without rights fails before anything is changed.
    let manager = manager(SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE)
        .map_err(|e| (exit::NO_RIGHTS, format!("opening the service manager: {e}")))?;
    stop().map_err(as_code(exit::SERVICE))?;
    let home = home().map_err(as_code(exit::FILES))?;
    std::fs::create_dir_all(&home).map_err(|e| (exit::FILES, format!("creating {}: {e}", home.display())))?;
    let target = home.join(EXE);
    write(&home.join(DLL), &dll).and_then(|()| write(&target, &exe)).map_err(as_code(exit::FILES))?;
    register(&manager, &target)
}

/// Whole or not at all.
fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    let new = path.with_extension("new");
    std::fs::write(&new, data)
        .and_then(|()| patiently(|| std::fs::rename(&new, path)))
        .map_err(|e| format!("writing {}: {e}", path.display()))
}

/// A service that has just stopped may hold its files a moment longer.
fn patiently(mut action: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match action() {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            done => return done,
        }
    }
}

fn register(manager: &ScHandle, exe: &Path) -> Result<(), (u32, String)> {
    // Quoted, or Windows would try C:\Program.exe first.
    let command = wide(&format!("\"{}\"", exe.display()));
    let (name, title) = (wide(SERVICE), wide(TITLE));
    let access = SERVICE_CHANGE_CONFIG | SERVICE_START | windows_sys::Win32::Storage::FileSystem::WRITE_DAC;
    let service = match open(access).map_err(|e| (exit::SERVICE, format!("opening the service: {e}")))? {
        Some(service) => {
            let ok = unsafe {
                ChangeServiceConfigW(
                    service.0, SERVICE_WIN32_OWN_PROCESS, SERVICE_DEMAND_START, SERVICE_ERROR_NORMAL, command.as_ptr(),
                    std::ptr::null(), std::ptr::null_mut(), std::ptr::null(), wide("LocalSystem").as_ptr(),
                    std::ptr::null(), title.as_ptr(),
                )
            };
            if ok == 0 {
                return Err((exit::SERVICE, last("changing the service")));
            }
            service
        }
        None => {
            let handle = unsafe {
                CreateServiceW(
                    manager.0, name.as_ptr(), title.as_ptr(), access, SERVICE_WIN32_OWN_PROCESS, SERVICE_DEMAND_START,
                    SERVICE_ERROR_NORMAL, command.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null(),
                    std::ptr::null(), std::ptr::null(),
                )
            };
            if handle.is_null() {
                let e = std::io::Error::last_os_error();
                return Err(match e.raw_os_error().map(|e| e as u32) {
                    Some(ERROR_SERVICE_MARKED_FOR_DELETE) => (exit::RESTART, install_failure(exit::RESTART).into()),
                    _ => (exit::SERVICE, format!("creating the service: {e}")),
                });
            }
            ScHandle(handle)
        }
    };
    let mut about = wide(ABOUT);
    let about = SERVICE_DESCRIPTIONW { lpDescription: about.as_mut_ptr() };
    unsafe { ChangeServiceConfig2W(service.0, SERVICE_CONFIG_DESCRIPTION, (&raw const about).cast()) };

    // Killed, it leaves its name rules behind; started again, it clears them and
    // stops by itself. Once: a second failure within the hour is left alone.
    let mut actions = [
        SC_ACTION { Type: SC_ACTION_RESTART, Delay: 500 },
        SC_ACTION { Type: SC_ACTION_NONE, Delay: 0 },
    ];
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 3600,
        lpRebootMsg: std::ptr::null_mut(),
        lpCommand: std::ptr::null_mut(),
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
    };
    if unsafe { ChangeServiceConfig2W(service.0, SERVICE_CONFIG_FAILURE_ACTIONS, (&raw const failure).cast()) } == 0 {
        return Err((exit::SERVICE, last("setting what happens when the service fails")));
    }

    let mut descriptor: *mut c_void = std::ptr::null_mut();
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(ACCESS).as_ptr(), SDDL_REVISION_1, &mut descriptor, std::ptr::null_mut()) == 0 {
            return Err((exit::SERVICE, last("preparing the service's permissions")));
        }
        let ok = SetServiceObjectSecurity(service.0, DACL_SECURITY_INFORMATION, descriptor);
        let error = last("setting the service's permissions");
        LocalFree(descriptor);
        if ok == 0 { Err((exit::SERVICE, error)) } else { Ok(()) }
    }
}

/// Stops the service, if there is one, and waits for its card to go.
fn stop() -> Result<(), String> {
    let access = SERVICE_STOP | SERVICE_QUERY_STATUS;
    let Some(service) = open(access).map_err(|e| format!("opening the service: {e}"))? else { return Ok(()) };
    let mut ignored: SERVICE_STATUS = unsafe { std::mem::zeroed() };
    if unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut ignored) } == 0 {
        let e = std::io::Error::last_os_error();
        // Anything else (it is starting or stopping) is settled by waiting.
        if e.raw_os_error() == Some(ERROR_SERVICE_NOT_ACTIVE as i32) {
            return Ok(());
        }
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    while status(&service).map_err(|e| format!("reading the service: {e}"))?.0 != SERVICE_STOPPED {
        if Instant::now() > deadline {
            return Err("the service does not stop".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// The `.exe` uninstaller runs protunel's own copy, so the installed files are not
/// in use. The `.msi` runs the installed one, which cannot delete itself: the
/// package does that next (`installer/network-service.wxs`).
pub fn uninstall() -> Result<(), String> {
    stop()?;
    crate::names::clear();
    if let Some(service) = open(DELETE).map_err(|e| format!("opening the service: {e}"))? {
        if unsafe { DeleteService(service.0) } == 0 {
            return Err(last("removing the service"));
        }
    }
    // The record Windows keeps of the card. Wintun itself stays: other programs
    // may be using it.
    if let Ok(system) = known_folder(&FOLDERID_System) {
        let _ = std::process::Command::new(system.join("pnputil.exe"))
            .args(["/remove-device", r"SWD\WINTUN\{5B1F0C3E-7A52-4C19-9D0B-70726F74756E}"])
            .output();
    }
    let home = home()?;
    let running = std::env::current_exe().ok();
    for file in [EXE, DLL] {
        if running.as_deref().is_some_and(|exe| same_file(exe, &home.join(file))) {
            continue;
        }
        match patiently(|| std::fs::remove_file(home.join(file))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("removing {file}: {e}")),
            _ => {}
        }
    }
    // Not `remove_dir_all`: only what was put there. The folder above goes too
    // unless the app lives in it: a folder that is not empty stays.
    let _ = std::fs::remove_dir(&home);
    if let Some(shared) = home.parent() {
        let _ = std::fs::remove_dir(shared);
    }
    Ok(())
}
