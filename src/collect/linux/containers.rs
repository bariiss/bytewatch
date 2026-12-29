//! Containers: what they are called, and the connections in networks of their own.
//!
//! Docker and others give each container its own network behind a bridge. The
//! sockets in there have their own ports and do not appear in our `/proc/net`.

use super::{Inode, Socket, proc};
use crate::json::{self, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Name of the container that a process runs in, if any.
pub fn name(pid: u32) -> Option<String> {
    let groups = fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let name = match find(&groups) {
        Some(Found::Name(name)) => plain(name),
        Some(Found::Id(id)) => docker(id)
            .or_else(|| podman(pid))
            .or_else(|| pod(pid))
            .or_else(|| Some(id[..SHORT_ID].to_owned())),
        // Podman can work without control groups.
        None => podman(pid),
    };
    Some(format!("{} container", name?))
}

/// What Docker and others print instead of the whole id.
const SHORT_ID: usize = 12;

#[derive(Debug, PartialEq, Eq)]
enum Found<'a> {
    Id(&'a str),
    Name(&'a str),
}

/// Container managers put each container in a control group with its id in the name:
/// "docker-ID.scope", "cri-containerd-ID.scope", "libpod-ID.scope" or just "ID".
fn find(groups: &str) -> Option<Found<'_>> {
    groups.lines().filter_map(|line| line.splitn(3, ':').nth(2)).find_map(|path| {
        path.rsplit('/').find_map(|part| {
            if let Some(name) = part.strip_prefix("lxc.payload.") {
                return Some(Found::Name(name));
            }
            let id = part.trim_suffix(".scope").rsplit(['-', ':']).next()?;
            let is_id = id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit());
            // The program that watches a Podman container is not inside of it.
            (is_id && !part.contains("conmon")).then_some(Found::Id(id))
        })
    })
}

/// From Docker's own notes, which only root and `CAP_DAC_READ_SEARCH` may read.
fn docker(id: &str) -> Option<String> {
    ["/var/lib/docker", "/var/snap/docker/common/var-lib-docker"].iter().find_map(|folder| {
        let notes = fs::read_to_string(format!("{folder}/containers/{id}/config.v2.json")).ok()?;
        plain(json::parse(&notes)?.get("Name").and_then(Value::text)?.trim_start_matches('/'))
    })
}

/// Podman starts a "conmon" for each container and tells it the name.
fn podman(mut pid: u32) -> Option<String> {
    const DEEPEST: usize = 32;
    for _ in 0..DEEPEST {
        pid = proc::process(pid)?.parent;
        if proc::process(pid)?.path.rsplit('/').next() == Some("conmon") {
            let arguments = proc::arguments(pid);
            let at = arguments.iter().position(|argument| argument == "-n")?;
            return plain(arguments.get(at + 1)?);
        }
    }
    None
}

/// Kubernetes makes the name of the pod its host name. The environment can contain
/// secrets, so nothing else is looked at.
fn pod(pid: u32) -> Option<String> {
    let environment = fs::read(format!("/proc/{pid}/environ")).ok()?;
    let name = environment.split(|b| *b == 0).find_map(|entry| entry.strip_prefix(b"HOSTNAME="))?;
    let name = plain(str::from_utf8(name).ok()?)?;
    // Containers can share the name of the computer.
    let ours = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    (name != ours.trim()).then_some(name)
}

fn plain(name: &str) -> Option<String> {
    const LONGEST: usize = 80;
    let good = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let good = !name.is_empty() && name.len() <= LONGEST && name.chars().all(good);
    good.then(|| name.to_owned())
}

/// Open sockets in all networks except our own.
pub fn open_sockets() -> HashMap<Socket, Vec<Inode>> {
    let network = |pid: &str| fs::read_link(format!("/proc/{pid}/ns/net")).ok();
    let mut seen = HashSet::from([network("self")]);
    let mut found: HashMap<_, Vec<_>> = HashMap::new();
    for pid in proc::process_ids() {
        // There is no answer for programs of others that we may not look into.
        let network = network(&pid.to_string());
        if network.is_none() || !seen.insert(network) {
            continue;
        }
        let read = |file: &str| fs::read_to_string(format!("/proc/{pid}/net/{file}")).unwrap_or_default();
        let addresses = addresses(&read("fib_trie"), &read("if_inet6"));
        if addresses.is_empty() {
            continue;
        }
        for (port, inodes) in proc::open_ports(&format!("/proc/{pid}/net")) {
            for address in &addresses {
                found.entry((*address, port)).or_default().extend(&inodes);
            }
        }
    }
    found
}

/// Addresses of a network, from `fib_trie` for IPv4 and `if_inet6` for IPv6.
fn addresses(trie: &str, v6: &str) -> HashSet<IpAddr> {
    let mut found = HashSet::new();
    let mut last = None;
    for line in trie.lines().map(str::trim) {
        if let Some(address) = line.strip_prefix("|-- ") {
            last = address.parse::<Ipv4Addr>().ok();
        } else if line.ends_with("host LOCAL") {
            found.extend(last.map(IpAddr::from));
        }
    }
    let v6 = v6.lines().filter_map(|line| u128::from_str_radix(line.split(' ').next()?, 16).ok());
    found.extend(v6.map(|bits| IpAddr::from(Ipv6Addr::from_bits(bits))));
    found.retain(|address| !address.is_loopback());
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_id_of_each_container_manager() {
        let id = "0123456789abcdef".repeat(4);
        for group in [
            format!("0::/system.slice/docker-{id}.scope"),
            format!("12:pids:/docker/{id}\n0::/docker/{id}"),
            format!(
                "0::/kubepods.slice/kubepods-besteffort.slice/kubepods-pod1_2.slice/cri-containerd-{id}.scope"
            ),
            format!("0::/system.slice/containerd.service/kubepods-pod1.slice:cri-containerd:{id}"),
            format!("0::/machine.slice/libpod-{id}.scope/container"),
        ] {
            assert_eq!(find(&group), Some(Found::Id(&id)), "{group}");
        }
        assert_eq!(find("0::/lxc.payload.web/system.slice/ssh.service"), Some(Found::Name("web")));
        let watcher = format!("0::/machine.slice/libpod-conmon-{id}.scope");
        for other in ["0::/user.slice/user-1000.slice/session-2.scope", "0::/", "", &watcher] {
            assert_eq!(find(other), None, "{other}");
        }
    }

    #[test]
    fn names_are_plain() {
        assert_eq!(plain("my-api_1.x"), Some("my-api_1.x".into()));
        for bad in ["", "a b", "a\u{1b}[2J", "../x", &"x".repeat(81)] {
            assert_eq!(plain(bad), None, "{bad}");
        }
    }

    #[test]
    fn reads_the_addresses_of_a_network() {
        let trie = "Main:\n  +-- 0.0.0.0/0 3 0 5\n     |-- 0.0.0.0\n        /0 universe UNICAST\n\
                    Local:\n  +-- 0.0.0.0/0 3 0 5\n     |-- 127.0.0.1\n        /32 host LOCAL\n\
                    \x20    |-- 172.17.0.2\n        /32 host LOCAL\n     |-- 172.17.255.255\n        /32 link BROADCAST\n";
        let v6 = "00000000000000000000000000000001 01 80 10 80       lo\n\
                  fd000000000000000000000000000002 42 40 00 80     eth0\n";
        let expected: [IpAddr; 2] = [[172, 17, 0, 2].into(), "fd00::2".parse().unwrap()];
        assert_eq!(addresses(trie, v6), HashSet::from(expected));
        assert!(addresses("", "garbage").is_empty());
    }
}
