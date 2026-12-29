//! protunel's network helper: owns the card `protunel0`, its routes and the
//! names that lead to it, and nothing else. It runs as a Windows service with full rights, so it takes no
//! paths, reads no config, runs no program and never looks inside a packet.
//!
//!   protunel-network-service install     from an elevated prompt, asked for by protunel
//!   protunel-network-service uninstall   the same
//!   protunel-network-service approve <SID> <network>...
//!                                        the same: adds to what that account may lead to
//!                                        the card, once the person said yes in its window
//!   protunel-network-service install <SID> <network>...    both
//!   protunel-network-service             what Windows starts
//!
//! On Linux it is `protunel-network-helper`, which protunel starts through `pkexec`
//! with a socket as its standard input (`linux/`).

#[cfg(windows)]
mod card;
#[cfg(windows)]
mod consent;
#[cfg(windows)]
mod install;
#[cfg(windows)]
mod names;
#[cfg(windows)]
mod session;
#[cfg(windows)]
mod svc;

#[cfg(windows)]
fn failed(message: String) -> (u32, String) {
    (protunel_tun::proto::exit::FAILED, message)
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match (args.first().map(String::as_str), args.get(1..).unwrap_or_default()) {
        (None, _) => svc::run().map_err(failed),
        (Some("install"), []) => install::install(),
        (Some("install"), [account, items @ ..]) => consent::ask(account, items, install::install),
        (Some("approve"), [account, items @ ..]) => consent::ask(account, items, || Ok(())),
        (Some("uninstall"), []) => install::uninstall().map_err(failed),
        _ => Err(failed("usage: protunel-network-service install|uninstall|approve".into())),
    };
    if let Err((code, message)) = result {
        // Not eprintln: the question let go of the console, and it would panic, which
        // turns a "no" into a failure.
        let _ = std::io::Write::write_all(&mut std::io::stderr(), format!("{message}\n").as_bytes());
        std::process::exit(code as i32);
    }
}

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "linux")]
fn main() {
    if let Err(message) = linux::run() {
        eprintln!("{message}");
        std::process::exit(1);
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn main() {
    eprintln!("Windows and Linux only");
    std::process::exit(1);
}
