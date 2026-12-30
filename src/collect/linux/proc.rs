//! What `/proc` and `/sys` say about sockets, processes and interfaces.

use super::{Inode, Port, Side, TCP, UDP, containers};
use crate::collect::names::NOT_OURS;
use crate::collect::owners::{Owners, Process};
use crate::collect::routes::Addresses;
use crate::model::{Owner, Route, Traffic};
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs;
use std::io::ErrorKind;
use std::mem::DropGuard;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::Arc;

/// Whether this thread may see which sockets belong to processes of others.
/// Containers often run as root without this right.
pub fn may_inspect_others() -> bool {
    fs::read_to_string("/proc/thread-self/status").is_ok_and(|status| has_ptrace(&status))
}

fn has_ptrace(status: &str) -> bool {
    const SYS_PTRACE: u64 = 1 << 19;
    let rights = status.lines().find_map(|line| line.strip_prefix("CapEff:"));
    rights.and_then(|rights| u64::from_str_radix(rights.trim(), 16).ok()).unwrap_or(0) & SYS_PTRACE != 0
}

/// Open sockets by protocol and local port. `folder` is "/proc/net", or that of a
/// process with a network of its own.
pub fn open_ports(folder: &str) -> HashMap<Port, Vec<Inode>> {
    let mut found: HashMap<_, Vec<_>> = HashMap::new();
    for (file, protocol) in [("tcp", TCP), ("tcp6", TCP), ("udp", UDP), ("udp6", UDP)] {
        let table = fs::read_to_string(format!("{folder}/{file}")).unwrap_or_default();
        for (port, inode) in table.lines().skip(1).filter_map(socket_line) {
            found.entry((protocol, port)).or_default().push(inode);
        }
    }
    found
}

/// Local port and inode of a line in `/proc/net/tcp` or `/proc/net/udp`.
fn socket_line(line: &str) -> Option<(u16, Inode)> {
    let mut fields = line.split_ascii_whitespace();
    let port = u16::from_str_radix(fields.nth(1)?.rsplit(':').next()?, 16).ok()?;
    let inode = fields.nth(7)?.parse().ok()?;
    (inode != 0).then_some((port, inode))
}

pub fn process_ids() -> impl Iterator<Item = u32> {
    let entries = fs::read_dir("/proc").into_iter().flatten().flatten();
    entries.filter_map(|entry| entry.file_name().to_str()?.parse().ok())
}

/// Owners by socket inode, for every process we may look into.
pub fn socket_owners(owners: &mut Owners) -> HashMap<Inode, Arc<Owner>> {
    owners.forget_ended(process);
    map_sockets(|pid| owners.find(pid, process, arguments, containers::name))
}

pub fn map_sockets(mut identify: impl FnMut(u32) -> Option<Arc<Owner>>) -> HashMap<Inode, Arc<Owner>> {
    let mut found = HashMap::new();
    for pid in process_ids() {
        let mut owner = None;
        for descriptor in fs::read_dir(format!("/proc/{pid}/fd")).into_iter().flatten().flatten() {
            let Ok(target) = fs::read_link(descriptor.path()) else { continue };
            let inode = target.to_str().and_then(|target| target.strip_circumfix("socket:[", ']'));
            let inode = inode.and_then(|inode| inode.parse::<Inode>().ok());
            if let Some(inode) = inode {
                owner = owner.or_else(|| identify(pid));
                found.extend(owner.clone().map(|owner| (inode, owner)));
            }
        }
    }
    found
}

pub fn process(pid: u32) -> Option<Process> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (parent, started) = parent_and_start(&stat)?;
    let path = match fs::read_link(format!("/proc/{pid}/exe")) {
        Ok(path) => {
            let ours = is_ours(pid, &path);
            path.to_string_lossy().into_owned() + if ours { "" } else { NOT_OURS }
        }
        Err(_) => fs::read_to_string(format!("/proc/{pid}/comm")).ok()?.trim().to_owned(),
    };
    Some(Process { parent, started, path })
}

/// Whether a process runs the program that this path leads to here. In a container or a
/// sandbox, anybody can put their own program at the path of a well-known one.
fn is_ours(pid: u32, path: &Path) -> bool {
    let place = |path: &Path| fs::metadata(path).map(|file| (file.dev(), file.ino()));
    match place(path) {
        Ok(here) => place(Path::new(&format!("/proc/{pid}/exe"))).is_ok_and(|runs| runs == here),
        // Deleted ones say so already, and nothing is known about files off limits.
        Err(error) => {
            error.kind() == ErrorKind::PermissionDenied
                || path.as_os_str().as_bytes().ends_with(b" (deleted)")
        }
    }
}

/// Fields 4 and 22 of `/proc/PID/stat`. The program name before them is in
/// parentheses and can contain anything.
fn parent_and_start(stat: &str) -> Option<(u32, u64)> {
    let mut fields = stat.rsplit_once(')')?.1.split_ascii_whitespace().skip(1);
    Some((fields.next()?.parse().ok()?, fields.nth(17)?.parse().ok()?))
}

pub fn arguments(pid: u32) -> Vec<String> {
    let line = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    line.split(|b| *b == 0).map(|argument| String::from_utf8_lossy(argument).into_owned()).collect()
}

fn all_interfaces() -> Vec<String> {
    let entries = fs::read_dir("/sys/class/net").into_iter().flatten().flatten();
    let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
    names.filter(|name| name != "lo").collect()
}

/// Names of the interfaces that carry traffic off this machine. Bridges and
/// tunnels are skipped because their traffic also crosses a physical one.
fn interface_names() -> Vec<String> {
    let all = all_interfaces();
    let physical: HashSet<&String> = all
        .iter()
        .filter(|name| fs::exists(format!("/sys/class/net/{name}/device")).unwrap_or(false))
        .collect();
    if physical.is_empty() {
        // Inside a container there are only virtual interfaces.
        let attached = |name: &str| fs::exists(format!("/sys/class/net/{name}/master")).unwrap_or(false);
        return all.into_iter().filter(|name| !attached(name) && !leads_to_containers(name)).collect();
    }
    // Cloud machines can expose one card twice, with the fast path attached to
    // the main interface. The main one already counts both.
    let attached = |name: &str| {
        let master = fs::read_link(format!("/sys/class/net/{name}/master")).ok();
        let master = master.as_deref().and_then(|path| path.file_name()?.to_str());
        master.is_some_and(|master| physical.iter().any(|other| *other == master))
    };
    physical.iter().filter(|name| !attached(name)).map(|name| (*name).clone()).collect()
}

pub fn interfaces() -> Vec<(String, Traffic)> {
    let counter = |name: &str, file: &str| {
        fs::read_to_string(format!("/sys/class/net/{name}/statistics/{file}")).ok()?.trim().parse().ok()
    };
    interface_names()
        .into_iter()
        .filter_map(|name| {
            let traffic = Traffic { rx: counter(&name, "rx_bytes")?, tx: counter(&name, "tx_bytes")? };
            Some((name, traffic))
        })
        .collect()
}

/// Whether an interface connects this machine with containers on it: a bridge, or
/// one end of a virtual cable, unless our own way out is through it.
fn leads_to_containers(name: &str) -> bool {
    let read = |file: &str| fs::read_to_string(format!("/sys/class/net/{name}/{file}")).unwrap_or_default();
    let has = |file: &str| fs::exists(format!("/sys/class/net/{name}/{file}")).unwrap_or(false);
    // Whatever is attached to a bridge is counted there.
    if has("device") || has("master") || has("tun_flags") {
        return false;
    }
    let cable = read("ifindex") != read("iflink") && !read("uevent").contains("DEVTYPE=");
    let routes = fs::read_to_string("/proc/net/route").unwrap_or_default();
    (has("bridge") || cable) && !is_way_out(&routes, name)
}

/// Whether `/proc/net/route` has a default route through this interface.
fn is_way_out(routes: &str, name: &str) -> bool {
    routes.lines().any(|line| {
        let mut fields = line.split_ascii_whitespace();
        fields.next() == Some(name) && fields.next() == Some("00000000")
    })
}

/// Interfaces whose packets belong to apps, by index: those that lead off this
/// machine or to containers, and the tunnels, where the packets of apps can still be
/// told apart.
pub fn watched_interfaces() -> HashMap<i32, Side> {
    let index =
        |name: &str| fs::read_to_string(format!("/sys/class/net/{name}/ifindex")).ok()?.trim().parse().ok();
    let all = all_interfaces();
    let tunnels = all.iter().filter(|name| route(name) == Some(Route::Vpn)).cloned();
    let outside = interface_names().into_iter().chain(tunnels);
    let outside = outside.map(|name| (index(&name), Side::Outside(route(&name))));
    let containers = all.iter().filter(|name| leads_to_containers(name));
    let containers = containers.map(|name| (index(name), Side::Containers));
    containers.chain(outside).filter_map(|(index, side)| Some((index?, side))).collect()
}

/// How an interface leads to the network. What is not clear, such as a bridge or a
/// connection dialed with PPP, gets no answer.
fn route(name: &str) -> Option<Route> {
    let has = |file: &str| fs::exists(format!("/sys/class/net/{name}/{file}")).unwrap_or(false);
    let facts = fs::read_to_string(format!("/sys/class/net/{name}/uevent")).unwrap_or_default();
    match facts.lines().find_map(|line| line.strip_prefix("DEVTYPE=")) {
        Some("wireguard") => Some(Route::Vpn),
        Some("wlan") => Some(Route::WiFi),
        Some("wwan") => Some(Route::Mobile),
        // Virtual machines are attached to a bridge.
        _ if has("tun_flags") => (!has("master")).then_some(Route::Vpn),
        _ => has("device").then_some(Route::Cable),
    }
}

/// `struct ifaddrs`
#[repr(C)]
struct InterfaceAddress {
    next: *mut InterfaceAddress,
    name: *const c_char,
    flags: u32,
    address: *const u8,
    mask: *const u8,
    other_end: *const u8,
    data: *const c_void,
}

unsafe extern "C" {
    fn getifaddrs(list: *mut *mut InterfaceAddress) -> c_int;
    fn freeifaddrs(list: *mut InterfaceAddress);
}

/// Every address of this computer.
pub fn addresses() -> Addresses {
    const AF_INET: u16 = 2;
    const AF_INET6: u16 = 10;
    let mut found = Addresses::new();
    let mut routes = HashMap::new();
    let mut list = null_mut();
    // SAFETY: on success the system allocates the list, freed below.
    if unsafe { getifaddrs(&mut list) } != 0 {
        return found;
    }
    // SAFETY: allocated by `getifaddrs` and not used afterwards.
    let list = DropGuard::new(list, |list| unsafe { freeifaddrs(list) });
    let mut next = *list;
    // SAFETY: the list ends with null, and its names end with zero.
    while let Some(entry) = unsafe { next.as_ref() } {
        next = entry.next;
        if entry.address.is_null() {
            continue;
        }
        // SAFETY: an address starts with its family, which says how long it is.
        let address = unsafe {
            match entry.address.cast::<u16>().read_unaligned() {
                AF_INET => Ipv4Addr::from(entry.address.add(4).cast::<[u8; 4]>().read()).into(),
                AF_INET6 => Ipv6Addr::from(entry.address.add(8).cast::<[u8; 16]>().read()).to_canonical(),
                _ => continue,
            }
        };
        // SAFETY: as above.
        let name = unsafe { CStr::from_ptr(entry.name) }.display().to_string();
        let route = *routes.entry(name).or_insert_with_key(|name| route(name));
        found.insert(address, route);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_told_apart_from_others_at_the_same_path() {
        let this = std::env::current_exe().unwrap();
        assert!(is_ours(std::process::id(), &this));
        assert_eq!(process(std::process::id()).unwrap().path, this.to_str().unwrap());
        for other in ["/proc/self/status", "/nowhere/curl"] {
            assert!(!is_ours(std::process::id(), Path::new(other)));
        }
        assert!(is_ours(std::process::id(), Path::new("/usr/bin/curl (deleted)")));
    }

    #[test]
    fn containers_lack_a_right() {
        assert!(has_ptrace("Name:\tx\nCapEff:\t000001ffffffffff\n"));
        assert!(!has_ptrace("CapEff:\t00000000a80405fb\n") && !has_ptrace(""));
    }

    #[test]
    fn lists_our_addresses() {
        assert_eq!(addresses().get(&Ipv4Addr::LOCALHOST.into()), Some(&None));
        assert_eq!(route("not there"), None);
        assert!(!watched_interfaces().is_empty());
    }

    #[test]
    fn the_way_out_does_not_lead_to_containers() {
        let routes = "Iface\tDestination\tGateway\neth0\t00000000\t010011AC\ndocker0\t000011AC\t00000000\n";
        assert!(is_way_out(routes, "eth0") && !is_way_out(routes, "docker0") && !is_way_out("", "eth0"));
        assert!(!leads_to_containers("lo"));
    }

    #[test]
    fn reads_proc_net_lines() {
        let line = "   1: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 34567 1";
        assert_eq!(socket_line(line), Some((8080, 34567)));
        assert_eq!(socket_line("garbage"), None);
    }

    #[test]
    fn knows_our_own_process_and_its_parent() {
        let this = process(std::process::id()).unwrap();
        assert!(this.path.contains("bytewatch") || this.path.contains("unittests"));
        assert_eq!(this.parent, std::os::unix::process::parent_id());
        assert_eq!(arguments(std::process::id())[0], std::env::args().next().unwrap());
        assert_eq!(parent_and_start("7 (a) (b) S 3 4 5"), None);
    }
}
