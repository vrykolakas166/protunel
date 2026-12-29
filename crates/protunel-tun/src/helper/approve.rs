//! `protunel-network-approve <network>...`: adds to what the network helper may lead
//! to the card for the person who started it through `pkexec`, whose message shows
//! these arguments and always asks for an administrator's password.
//!
//! Not a command of the helper: that one starts without a password, and polkit goes
//! by the program.

#[cfg(target_os = "linux")]
fn main() {
    let items: Vec<String> = std::env::args().skip(1).collect();
    let done = || {
        // SAFETY: plain calls.
        if unsafe { libc::geteuid() } != 0 {
            return Err("this program is started by protunel, with administrator rights".to_string());
        }
        unsafe { libc::umask(0o022) };
        let account = std::env::var("PKEXEC_UID").map_err(|_| "this program is started through pkexec")?;
        protunel_tun::approval::approve(&protunel_tun::approval::list_of(&account)?, &items)
    };
    if let Err(message) = done() {
        eprintln!("{message}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Linux only: on Windows it is a command of protunel-network-service");
    std::process::exit(1);
}
