//! What `/proc` and `/sys` say about sockets, processes and interfaces.

use super::{Inode, Port, TCP, UDP};
use crate::collect::owners::{Owners, Process};
use crate::model::{Owner, Traffic};
use std::collections::{HashMap, HashSet};
use std::fs;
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

/// Open sockets by protocol and local port.
pub fn open_ports() -> HashMap<Port, Vec<Inode>> {
    let mut found: HashMap<_, Vec<_>> = HashMap::new();
    for (file, protocol) in [("tcp", TCP), ("tcp6", TCP), ("udp", UDP), ("udp6", UDP)] {
        let table = fs::read_to_string(format!("/proc/net/{file}")).unwrap_or_default();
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

/// Owners by socket inode, for every process we may look into.
pub fn socket_owners(owners: &mut Owners) -> HashMap<Inode, Arc<Owner>> {
    owners.forget_ended(process);
    let mut found = HashMap::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse().ok()) else { continue };
        let mut owner = None;
        for descriptor in fs::read_dir(entry.path().join("fd")).into_iter().flatten().flatten() {
            let Ok(target) = fs::read_link(descriptor.path()) else { continue };
            let inode = target
                .to_str()
                .and_then(|t| t.strip_prefix("socket:[")?.strip_suffix(']')?.parse::<Inode>().ok());
            if let Some(inode) = inode {
                owner = owner.or_else(|| owners.find(pid, process, arguments));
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
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(_) => fs::read_to_string(format!("/proc/{pid}/comm")).ok()?.trim().to_owned(),
    };
    Some(Process { parent, started, path })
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

/// Names of the interfaces that carry traffic off this machine. Bridges and
/// tunnels are skipped because their traffic also crosses a physical one.
fn interface_names() -> Vec<String> {
    let all: Vec<String> = fs::read_dir("/sys/class/net")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name != "lo")
        .collect();
    let physical: HashSet<&String> = all
        .iter()
        .filter(|name| fs::exists(format!("/sys/class/net/{name}/device")).unwrap_or(false))
        .collect();
    if physical.is_empty() {
        return all; // Containers only have virtual interfaces.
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

pub fn interface_indexes() -> HashSet<i32> {
    interface_names()
        .iter()
        .filter_map(|name| {
            fs::read_to_string(format!("/sys/class/net/{name}/ifindex")).ok()?.trim().parse().ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containers_lack_a_right() {
        assert!(has_ptrace("Name:\tx\nCapEff:\t000001ffffffffff\n"));
        assert!(!has_ptrace("CapEff:\t00000000a80405fb\n") && !has_ptrace(""));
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
