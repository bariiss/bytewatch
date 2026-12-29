//! What Windows says about its network adapters and about the cost of data.

use crate::collect::routes::Addresses;
use crate::model::Route;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::DropGuard;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::ptr::{NonNull, null, null_mut};

use super::Guid;

#[link(name = "iphlpapi")]
unsafe extern "system" {
    fn GetAdaptersAddresses(
        family: u32,
        flags: u32,
        reserved: *mut c_void,
        out: *mut c_void,
        size: *mut u32,
    ) -> u32;
}

#[link(name = "rasapi32")]
unsafe extern "system" {
    fn RasEnumConnectionsW(connections: *mut u8, size: *mut u32, count: *mut u32) -> u32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, mode: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        class: *const Guid,
        outer: *mut c_void,
        context: u32,
        interface: *const Guid,
        out: *mut *mut c_void,
    ) -> i32;
}

/// The part of `IP_ADAPTER_ADDRESSES` that matters here.
#[repr(C)]
struct Adapter {
    length: u32,
    index: u32,
    next: *const Adapter,
    name: *const u8,
    unicast: *const Unicast,
    anycast: *const c_void,
    multicast: *const c_void,
    dns_server: *const c_void,
    dns_suffix: *const u16,
    description: *const u16,
    friendly_name: *const u16,
    physical_address: [u8; 8],
    physical_address_length: u32,
    flags: u32,
    mtu: u32,
    kind: u32,
}

/// The part of `IP_ADAPTER_UNICAST_ADDRESS` that matters here.
#[repr(C)]
struct Unicast {
    length: u32,
    flags: u32,
    next: *const Unicast,
    address: *const u8,
    address_length: i32,
}

/// Every address of this computer.
pub fn addresses() -> Addresses {
    const WITHOUT_OTHERS: u32 = 0x2 | 0x4 | 0x8; // Anycast, multicast and DNS servers
    const TOO_SMALL: u32 = 111;
    let mut found = HashMap::new();
    let mut buffer = vec![0u64; 4096];
    let mut status = TOO_SMALL;
    // The list can grow between two calls.
    for _ in 0..4 {
        let mut size = size_of_val(&buffer[..]) as u32;
        // SAFETY: the pointer and size describe `buffer`.
        status = unsafe {
            GetAdaptersAddresses(0, WITHOUT_OTHERS, null_mut(), buffer.as_mut_ptr().cast(), &mut size)
        };
        if status != TOO_SMALL {
            break;
        }
        buffer.resize(size as usize / 8 + 1024, 0);
    }
    if status != 0 {
        return found;
    }
    let dialed = vpn_is_dialed();
    let mut next = buffer.as_ptr().cast::<Adapter>();
    // SAFETY: on success the buffer holds a linked list that ends with null, and
    // everything it points to is inside the buffer.
    while let Some(adapter) = unsafe { next.as_ref() } {
        next = adapter.next;
        // SAFETY: as above; the text ends with zero.
        let route = route(adapter.kind, &unsafe { text(adapter.description) }, dialed);
        let mut entry = adapter.unicast;
        // SAFETY: as above.
        while let Some(unicast) = unsafe { entry.as_ref() } {
            entry = unicast.next;
            // SAFETY: as above; the length belongs to the address.
            let bytes =
                unsafe { std::slice::from_raw_parts(unicast.address, unicast.address_length as usize) };
            found.extend(parse_address(bytes).map(|address| (address, route)));
        }
    }
    found
}

/// # Safety
/// `start` is null or leads to text that ends with zero.
unsafe fn text(start: *const u16) -> String {
    if start.is_null() {
        return String::new();
    }
    // SAFETY: the caller promises a zero at the end, and nothing after it is read.
    let units = (0..).map(|at| unsafe { start.add(at).read() }).take_while(|unit| *unit != 0);
    String::from_utf16_lossy(&units.collect::<Vec<u16>>())
}

/// Reads a `sockaddr_in` or `sockaddr_in6`.
fn parse_address(data: &[u8]) -> Option<IpAddr> {
    const AF_INET: u16 = 2;
    const AF_INET6: u16 = 23;
    match u16::from_ne_bytes(*data.first_chunk()?) {
        AF_INET => Some(Ipv4Addr::from(*data.get(4..)?.first_chunk::<4>()?).into()),
        AF_INET6 => Some(Ipv6Addr::from(*data.get(8..)?.first_chunk::<16>()?).to_canonical()),
        _ => None,
    }
}

/// VPN programs add network cards that look like real ones, so only their name
/// tells. What is not clear gets no answer instead of a wrong one.
fn route(kind: u32, description: &str, dialed: bool) -> Option<Route> {
    const ETHERNET: u32 = 6;
    const DIALED: u32 = 23;
    const VIRTUAL: u32 = 53;
    const WIFI: u32 = 71;
    const MOBILE: [u32; 2] = [243, 244];
    const VPN_NAMES: [&str; 16] = [
        "vpn",
        "tap-",
        "wintun",
        "wireguard",
        "tunnel",
        "tailscale",
        "zerotier",
        "pangp",
        "globalprotect",
        "anyconnect",
        "cisco secure client",
        "fortinet",
        "juniper",
        "pulse secure",
        "check point",
        "zscaler",
    ];
    // Hyper-V and others put a virtual card in front of the real one, or lead to
    // virtual machines.
    const UNCLEAR: [&str; 6] = ["hyper-v", "vmware", "virtualbox", "loopback", "multiplexor", "npcap"];
    let name = description.to_lowercase();
    let is_one_of = |names: &[&str]| names.iter().any(|part| name.contains(part));
    match kind {
        ETHERNET | VIRTUAL if is_one_of(&VPN_NAMES) => Some(Route::Vpn),
        DIALED if dialed => Some(Route::Vpn),
        ETHERNET if !is_one_of(&UNCLEAR) => Some(Route::Cable),
        WIFI => Some(Route::WiFi),
        kind if MOBILE.contains(&kind) => Some(Route::Mobile),
        _ => None,
    }
}

/// `RASCONNW` has 2-byte text in it and is packed to 4 bytes.
const DIALED_SIZE: usize = 1388;

/// Whether a VPN of Windows itself is connected. Its adapter has the same kind as
/// a connection dialed over DSL.
fn vpn_is_dialed() -> bool {
    dialed_kinds().is_ok_and(|kinds| kinds.iter().any(|kind| kind.eq_ignore_ascii_case("vpn")))
}

/// Kinds of the dialed connections, or the error code of Windows.
fn dialed_kinds() -> Result<Vec<String>, u32> {
    const MOST: usize = 8;
    const KIND: usize = 526;
    const KIND_LENGTH: usize = 17 * 2;
    let mut buffer = vec![0u8; DIALED_SIZE * MOST];
    buffer[..4].copy_from_slice(&(DIALED_SIZE as u32).to_ne_bytes());
    let (mut size, mut count) = (buffer.len() as u32, 0);
    // SAFETY: the pointer and size describe `buffer`, whose first entry says how
    // large an entry is.
    let status = unsafe { RasEnumConnectionsW(buffer.as_mut_ptr(), &mut size, &mut count) };
    if status != 0 {
        return Err(status);
    }
    let kind = |entry: &[u8; DIALED_SIZE]| super::text(&entry[KIND..][..KIND_LENGTH]).0;
    Ok(buffer.as_chunks::<DIALED_SIZE>().0.iter().take(count as usize).map(kind).collect())
}

/// Whether the current network costs money by use, such as a hotspot or one that
/// the user marked as metered.
pub fn is_metered() -> bool {
    const FIXED: u32 = 2;
    const VARIABLE: u32 = 4;
    const OVER_LIMIT: u32 = 0x1_0000;
    const ROAMING: u32 = 0x4_0000;
    cost().is_ok_and(|cost| cost & (FIXED | VARIABLE | OVER_LIMIT | ROAMING) != 0)
}

/// Asks `INetworkCostManager`, or returns the error code of Windows.
fn cost() -> Result<u32, i32> {
    /// `NetworkListManager`, {DCB00C01-570F-4A9B-8D69-199FDBA5723B}
    const LIST_MANAGER: Guid =
        Guid(0xdcb0_0c01, 0x570f, 0x4a9b, [0x8d, 0x69, 0x19, 0x9f, 0xdb, 0xa5, 0x72, 0x3b]);
    /// `INetworkCostManager`, {DCB00008-570F-4A9B-8D69-199FDBA5723B}
    const COST_MANAGER: Guid =
        Guid(0xdcb0_0008, 0x570f, 0x4a9b, [0x8d, 0x69, 0x19, 0x9f, 0xdb, 0xa5, 0x72, 0x3b]);
    const MULTITHREADED: u32 = 0;
    /// `E_POINTER`
    const NO_POINTER: i32 = 0x8000_4003_u32.cast_signed();
    const ANY_SERVER: u32 = 1 | 4 | 16;
    /// The first functions of every interface are `QueryInterface`, `AddRef` and
    /// `Release`. The next one here is `GetCost`.
    #[repr(C)]
    struct Functions {
        query: *const c_void,
        add: *const c_void,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        cost: unsafe extern "system" fn(*mut c_void, *mut u32, *const c_void) -> i32,
    }
    // SAFETY: the manager is only used after it was created, on the same thread,
    // and released once. Every successful start of COM is ended.
    unsafe {
        let check = |status: i32| (status >= 0).ok_or(status);
        check(CoInitializeEx(null_mut(), MULTITHREADED))?;
        let _started = DropGuard::new((), |()| CoUninitialize());
        let mut manager = null_mut();
        check(CoCreateInstance(&LIST_MANAGER, null_mut(), ANY_SERVER, &COST_MANAGER, &mut manager))?;
        let manager = NonNull::new(manager).ok_or(NO_POINTER)?;
        let functions = manager.cast::<NonNull<Functions>>().read().as_ref();
        let manager = DropGuard::new(manager, |manager| _ = (functions.release)(manager.as_ptr()));
        let mut cost = 0;
        check((functions.cost)(manager.as_ptr(), &mut cost, null()))?;
        Ok(cost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_our_addresses() {
        let addresses = addresses();
        assert!(addresses.contains_key(&Ipv4Addr::LOCALHOST.into()), "{addresses:?}");
        assert!(addresses.len() > 1, "{addresses:?}");
        println!("{addresses:?}");
    }

    #[test]
    fn names_tell_a_vpn_from_a_cable() {
        for (kind, name, expected) in [
            (6, "Intel(R) Ethernet Connection I219-LM", Some(Route::Cable)),
            (6, "PANGP Virtual Ethernet Adapter Secure", Some(Route::Vpn)),
            (6, "TAP-Windows Adapter V9", Some(Route::Vpn)),
            (53, "WireGuard Tunnel", Some(Route::Vpn)),
            (53, "Something else", None),
            (6, "Hyper-V Virtual Ethernet Adapter", None),
            (71, "Intel(R) Wi-Fi 6 AX201", Some(Route::WiFi)),
            (243, "Mobile Broadband", Some(Route::Mobile)),
            (23, "Office", None),
            (24, "Software Loopback Interface 1", None),
        ] {
            assert_eq!(route(kind, name, false), expected, "{name}");
        }
        assert_eq!(route(23, "Office", true), Some(Route::Vpn));
    }

    /// Windows checks the size of an entry even when nothing is dialed.
    #[test]
    fn dialed_connections_have_the_right_size() {
        dialed_kinds().expect("Windows accepts the size");
    }

    #[test]
    fn windows_knows_the_cost_of_the_network() {
        const NOT_ON_SERVERS: i32 = 0x8000_4002_u32.cast_signed();
        let answer = cost();
        assert!(answer.is_ok() || answer == Err(NOT_ON_SERVERS), "{answer:x?}");
    }
}
