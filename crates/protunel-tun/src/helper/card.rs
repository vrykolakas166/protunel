//! The network card, through wintun.dll. It exists as long as [`Card`] does:
//! Windows removes the adapter with its last handle, and the addresses and
//! routes with the adapter, however this process ends.

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::net::Ipv4Addr;
use std::sync::Mutex;

use protunel_tun::net::Net;
use protunel_tun::plan::guard;
use protunel_tun::proto::{CARD, CARD_ADDRESS, MTU, NAME_SERVER, PLACEHOLDERS};
use protunel_tun::win::{machine, wide};
use windows_sys::core::{GUID, PCWSTR};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::NetworkManagement::IpHelper::*;
use windows_sys::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows_sys::Win32::Networking::WinSock::*;
use windows_sys::Win32::System::LibraryLoader::*;

const RING: u32 = 4 * 1024 * 1024;
/// Behind every real card, so Windows never prefers ours for anything but the
/// routes it was given.
const METRIC: u32 = 9000;
/// A fixed identity: Windows keeps one record of the card, not one per start.
const CARD_GUID: GUID = GUID::from_u128(0x5b1f0c3e_7a52_4c19_9d0b_70726f74756e);

type Adapter = *mut c_void;
type Session = *mut c_void;

/// The functions used from wintun.dll 0.14.1, as declared in wintun.h.
struct Wintun {
    create_adapter: unsafe extern "system" fn(PCWSTR, PCWSTR, *const GUID) -> Adapter,
    close_adapter: unsafe extern "system" fn(Adapter),
    get_luid: unsafe extern "system" fn(Adapter, *mut NET_LUID_LH),
    start_session: unsafe extern "system" fn(Adapter, u32) -> Session,
    end_session: unsafe extern "system" fn(Session),
    read_event: unsafe extern "system" fn(Session) -> HANDLE,
    receive: unsafe extern "system" fn(Session, *mut u32) -> *mut u8,
    release: unsafe extern "system" fn(Session, *const u8),
    allocate: unsafe extern "system" fn(Session, u32) -> *mut u8,
    send: unsafe extern "system" fn(Session, *const u8),
}

impl Wintun {
    fn load() -> Result<Self, String> {
        // Next to this program, by full path, so nothing on the search path can
        // stand in for it. That folder is writable by administrators only.
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dll = exe.with_file_name("wintun.dll");
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        let module = unsafe { LoadLibraryExW(wide(&dll.to_string_lossy()).as_ptr(), std::ptr::null_mut(), flags) };
        if module.is_null() {
            return Err(last("loading wintun.dll"));
        }
        macro_rules! get {
            ($name:literal) => {
                match unsafe { GetProcAddress(module, concat!($name, "\0").as_ptr()) } {
                    // Safety: the field types are those in wintun.h.
                    #[allow(clippy::missing_transmute_annotations)]
                    Some(f) => unsafe { std::mem::transmute(f) },
                    None => return Err(last($name)),
                }
            };
        }
        Ok(Self {
            create_adapter: get!("WintunCreateAdapter"),
            close_adapter: get!("WintunCloseAdapter"),
            get_luid: get!("WintunGetAdapterLUID"),
            start_session: get!("WintunStartSession"),
            end_session: get!("WintunEndSession"),
            read_event: get!("WintunGetReadWaitEvent"),
            receive: get!("WintunReceivePacket"),
            release: get!("WintunReleaseReceivePacket"),
            allocate: get!("WintunAllocateSendPacket"),
            send: get!("WintunSendPacket"),
        })
    }
}

fn last(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

fn check(what: &str, code: u32) -> Result<(), String> {
    match code {
        0 => Ok(()),
        _ => Err(format!("{what}: {}", std::io::Error::from_raw_os_error(code as i32))),
    }
}

#[derive(Default)]
struct Routes {
    /// As asked for; `current` is what `guard` left of it.
    wanted: Vec<Net>,
    current: BTreeSet<Net>,
}

pub struct Card {
    wintun: Wintun,
    adapter: Adapter,
    session: Session,
    luid: NET_LUID_LH,
    routes: Mutex<Routes>,
}
// Wintun allows one thread to receive while another sends; the rest is set
// before the card is shared, or behind the mutex.
unsafe impl Send for Card {}
unsafe impl Sync for Card {}

impl Drop for Card {
    fn drop(&mut self) {
        // Before the card: lookups must not go where nobody answers.
        crate::names::clear();
        unsafe {
            if !self.session.is_null() {
                (self.wintun.end_session)(self.session);
            }
            (self.wintun.close_adapter)(self.adapter);
        }
    }
}

impl Card {
    /// The card with its address, working, and only the routes to its name
    /// server and placeholders.
    pub fn open() -> Result<Self, String> {
        let wintun = Wintun::load()?;
        let adapter = unsafe { (wintun.create_adapter)(wide(CARD).as_ptr(), wide("protunel").as_ptr(), &CARD_GUID) };
        if adapter.is_null() {
            return Err(last("creating the network card"));
        }
        let mut luid: NET_LUID_LH = unsafe { std::mem::zeroed() };
        unsafe { (wintun.get_luid)(adapter, &mut luid) };
        let mut card = Self { wintun, adapter, session: std::ptr::null_mut(), luid, routes: Mutex::default() };
        card.configure()?;
        for net in [Net::host(NAME_SERVER), Net::new(PLACEHOLDERS.0, PLACEHOLDERS.1)] {
            check(&format!("adding the route {net}"), unsafe { CreateIpForwardEntry2(&card.route(&net)) })?;
        }
        card.session = unsafe { (card.wintun.start_session)(card.adapter, RING) };
        if card.session.is_null() {
            return Err(last("starting the network card"));
        }
        Ok(card)
    }

    fn configure(&self) -> Result<(), String> {
        self.interface(AF_INET).and_then(|()| {
            let mut row: MIB_UNICASTIPADDRESS_ROW = unsafe { std::mem::zeroed() };
            unsafe { InitializeUnicastIpAddressEntry(&mut row) };
            row.InterfaceLuid = self.luid;
            row.Address = sockaddr(CARD_ADDRESS);
            row.OnLinkPrefixLength = 32;
            row.DadState = IpDadStatePreferred;
            check("setting the card's address", unsafe { CreateUnicastIpAddressEntry(&row) })
        })?;
        // Nothing here speaks IPv6. A machine with it turned off has no such
        // interface, which is just as well.
        let _ = self.interface(AF_INET6);
        Ok(())
    }

    fn interface(&self, family: ADDRESS_FAMILY) -> Result<(), String> {
        let mut row: MIB_IPINTERFACE_ROW = unsafe { std::mem::zeroed() };
        unsafe { InitializeIpInterfaceEntry(&mut row) };
        row.Family = family;
        row.InterfaceLuid = self.luid;
        check("reading the card's settings", unsafe { GetIpInterfaceEntry(&mut row) })?;
        row.NlMtu = MTU as u32;
        row.UseAutomaticMetric = false;
        row.Metric = METRIC;
        // As read, it is refused for IPv4.
        row.SitePrefixLength = 0;
        check("changing the card's settings", unsafe { SetIpInterfaceEntry(&mut row) })
    }

    /// Makes `wanted` the whole list, without what this machine needs itself.
    pub fn set_routes(&self, wanted: &[Net]) -> Result<(), String> {
        let mut routes = self.routes.lock().unwrap();
        routes.wanted = wanted.to_vec();
        self.apply(&mut routes)
    }

    /// Looks again at what this machine needs: it may be on another network.
    pub fn check(&self) -> Result<(), String> {
        self.apply(&mut self.routes.lock().unwrap())
    }

    /// Only this card's routes are touched. New ones first, so an address in both
    /// lists is never without a route.
    fn apply(&self, routes: &mut Routes) -> Result<(), String> {
        let wanted: BTreeSet<Net> = guard(&routes.wanted, &machine::read()?)?.into_iter().collect();
        let current = &mut routes.current;
        for net in wanted.difference(&current.clone()) {
            check(&format!("adding the route {net}"), unsafe { CreateIpForwardEntry2(&self.route(net)) })?;
            current.insert(*net);
        }
        for net in current.clone().difference(&wanted) {
            match unsafe { DeleteIpForwardEntry2(&self.route(net)) } {
                ERROR_NOT_FOUND => {}
                e => check(&format!("removing the route {net}"), e)?,
            }
            current.remove(net);
        }
        Ok(())
    }

    /// Makes these the whole list of names that lead to the card.
    pub fn set_names(&self, names: &[String], except: &[String]) -> Result<(), String> {
        crate::names::set(names, except)
    }

    fn route(&self, net: &Net) -> MIB_IPFORWARD_ROW2 {
        let mut row: MIB_IPFORWARD_ROW2 = unsafe { std::mem::zeroed() };
        unsafe { InitializeIpForwardEntry(&mut row) };
        row.InterfaceLuid = self.luid;
        row.DestinationPrefix.Prefix = sockaddr(net.addr());
        row.DestinationPrefix.PrefixLength = net.prefix();
        row.NextHop = sockaddr(Ipv4Addr::UNSPECIFIED);
        row.Metric = 0;
        row
    }

    pub fn read_event(&self) -> HANDLE {
        unsafe { (self.wintun.read_event)(self.session) }
    }

    /// Hands over the next packet; false when there is none waiting.
    pub fn receive(&self, each: impl FnOnce(&[u8])) -> Result<bool, String> {
        let mut size = 0;
        let packet = unsafe { (self.wintun.receive)(self.session, &mut size) };
        if packet.is_null() {
            return match unsafe { GetLastError() } {
                ERROR_NO_MORE_ITEMS => Ok(false),
                _ => Err(last("reading the network card")),
            };
        }
        each(unsafe { std::slice::from_raw_parts(packet, size as usize) });
        unsafe { (self.wintun.release)(self.session, packet) };
        Ok(true)
    }

    /// A full ring drops the packet, as a real card does.
    pub fn send(&self, data: &[u8]) {
        unsafe {
            let packet = (self.wintun.allocate)(self.session, data.len() as u32);
            if !packet.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), packet, data.len());
                (self.wintun.send)(self.session, packet);
            }
        }
    }
}

fn sockaddr(ip: Ipv4Addr) -> SOCKADDR_INET {
    let mut a: SOCKADDR_INET = unsafe { std::mem::zeroed() };
    a.Ipv4.sin_family = AF_INET;
    a.Ipv4.sin_addr.S_un.S_addr = u32::from(ip).to_be();
    a
}
