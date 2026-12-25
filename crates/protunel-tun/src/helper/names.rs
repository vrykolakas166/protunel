//! Sends chosen names to the card's own name server, through Windows' Name
//! Resolution Policy Table: keys in the registry that the DNS client reads by
//! itself. Every key here has an id of ours, so other programs' rules are never
//! touched, and is volatile: a restart of the machine always clears it.

use protunel_tun::names;
use protunel_tun::proto::NAME_SERVER;
use protunel_tun::win::wide;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows_sys::Win32::System::Registry::*;

const TABLE: &str = r"SYSTEM\CurrentControlSet\Services\Dnscache\Parameters\DnsPolicyConfig";
/// Set by an administrator. While it holds a rule, Windows ignores the other table.
const POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows NT\DNSClient\DnsPolicyConfig";
/// Windows takes no more in one rule.
const PER_RULE: usize = 50;
/// One spare: names and exceptions each round up to whole rules.
const RULES: usize = names::MAX_NAMES / PER_RULE + 1;
/// "Use the name servers of this rule."
const GENERIC_DNS: u32 = 8;

#[link(name = "dnsapi", kind = "raw-dylib")]
extern "system" {
    fn DnsFlushResolverCache() -> i32;
}

fn key(rule: usize) -> String {
    format!(r"{TABLE}\{{70726f74-756e-656c-0000-{rule:012x}}}")
}

fn check(code: u32) -> Result<(), String> {
    match code {
        0 => Ok(()),
        _ => Err(format!("changing Windows' name rules: {}", std::io::Error::from_raw_os_error(code as i32))),
    }
}

/// Makes these the only names that lead to the card.
pub fn set(domains: &[String], except: &[String]) -> Result<(), String> {
    clear();
    if domains.is_empty() {
        return Ok(());
    }
    if managed() {
        return Err("this computer's name rules are managed by its administrator".into());
    }
    let server = NAME_SERVER.to_string();
    // The exceptions first, so none of them is ever caught by a domain. A rule
    // without a server means "as if there were no rule".
    let rules = except.chunks(PER_RULE).map(|c| (c, "")).chain(domains.chunks(PER_RULE).map(|c| (c, server.as_str())));
    let done = rules.enumerate().try_for_each(|(i, (names, server))| write(&key(i), names, server));
    if done.is_err() {
        clear();
    }
    unsafe { DnsFlushResolverCache() };
    done
}

/// Also what an earlier run left behind. Nothing to remove is fine.
pub fn clear() {
    let mut found = false;
    for rule in 0..RULES {
        let code = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, wide(&key(rule)).as_ptr()) };
        found |= !matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND);
    }
    if found {
        // Failed lookups are remembered too.
        unsafe { DnsFlushResolverCache() };
    }
}

fn managed() -> bool {
    let mut key: HKEY = std::ptr::null_mut();
    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide(POLICY).as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return false;
        }
        // Room for a single name is enough to learn whether there is one.
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        let e = RegEnumKeyExW(key, 0, name.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        RegCloseKey(key);
        e == 0
    }
}

fn create(path: &str, options: u32) -> Result<HKEY, String> {
    let mut key: HKEY = std::ptr::null_mut();
    check(unsafe {
        RegCreateKeyExW(HKEY_LOCAL_MACHINE, wide(path).as_ptr(), 0, std::ptr::null(), options, KEY_WRITE, std::ptr::null(), &mut key, std::ptr::null_mut())
    })?;
    Ok(key)
}

fn write(path: &str, names: &[String], server: &str) -> Result<(), String> {
    // The table is missing on a machine that never had a rule.
    unsafe { RegCloseKey(create(TABLE, REG_OPTION_NON_VOLATILE)?) };
    let key = create(path, REG_OPTION_VOLATILE)?;
    let put = |name: &str, kind: u32, data: &[u8]| {
        check(unsafe { RegSetValueExW(key, wide(name).as_ptr(), 0, kind, data.as_ptr(), data.len() as u32) })
    };
    let bytes = |text: &[u16]| text.iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>();
    let mut list: Vec<u16> = names.iter().flat_map(|n| wide(n)).collect();
    list.push(0);
    let done = put("Version", REG_DWORD, &2u32.to_le_bytes())
        .and_then(|()| put("ConfigOptions", REG_DWORD, &GENERIC_DNS.to_le_bytes()))
        .and_then(|()| put("Comment", REG_SZ, &bytes(&wide("protunel"))))
        .and_then(|()| put("GenericDNSServers", REG_SZ, &bytes(&wide(server))))
        // Last: without it the rule applies to nothing.
        .and_then(|()| put("Name", REG_MULTI_SZ, &bytes(&list)));
    unsafe { RegCloseKey(key) };
    done
}
