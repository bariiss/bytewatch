//! Linux: per-app counters straight from the kernel.
//!
//! With `CAP_NET_RAW` every packet header is seen. Without it, the kernel's TCP
//! socket statistics are used, which miss UDP and very short connections.
//! Either way, whatever cannot be tied to an app is reported as unattributed.

mod containers;
mod identity;
mod listeners;
mod lookups;
mod metered;
mod packets;
pub mod privileges;
mod proc;
mod sockets;

use super::metered::Metered;
use super::owners::Owners;
use super::routes::Routes;
use super::{Counters, Notice};
use crate::model::{Owner, Reading, Route, Traffic, Usage};
use crate::workloads::Group;
use listeners::Listeners;
use lookups::Lookups;
use packets::Capture;
use sockets::{SocketCounters, TcpSocket};
use std::collections::HashMap;
use std::ffi::c_int;
use std::io;
use std::net::IpAddr;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::Arc;

unsafe extern "C" {
    fn socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int;
}

const SOCK_DGRAM: c_int = 2;
const TCP: u8 = 6;
const UDP: u8 = 17;

/// Socket inode number, as shown in `/proc`.
type Inode = u64;
/// Protocol and local port.
type Port = (u8, u16);
/// An end of a connection in the network of a container.
type Socket = (IpAddr, Port);

/// What is on the other side of a network interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Outside(Option<Route>),
    /// Their addresses only mean something on this computer.
    Containers,
}

enum Source {
    /// Without `lookups` only the names of sites are missing.
    Packets {
        capture: Capture,
        counters: SocketCounters,
        lookups: Option<Lookups>,
    },
    Sockets {
        counters: SocketCounters,
        sockets: HashMap<Inode, Arc<Owner>>,
        owners: Owners,
        routes: Routes,
    },
}

pub struct Collector {
    source: Source,
    /// Whether apps of other users can be told apart.
    sees_others: bool,
    interfaces: Counters,
    listeners: Listeners,
    metered: Metered,
}

/// Workload traffic needs the container side of bridges. The fallback TCP
/// counters can only see the host network, so fail explicitly without capture.
pub(crate) struct WorkloadCollector(Capture);

impl WorkloadCollector {
    pub(crate) fn start(group: Group) -> io::Result<Self> {
        privileges::raise()?;
        let capture = Capture::start(Some(group))?;
        capture.sample(&[]);
        Ok(Self(capture))
    }

    pub(crate) fn limited(&self) -> bool {
        !proc::may_inspect_others()
    }

    pub(crate) fn sample(&self) -> Vec<Usage> {
        self.0.sample(&[])
    }

    pub(crate) fn peers(&self) -> std::collections::HashMap<crate::model::Remote, String> {
        self.0.workload_peers()
    }
}

impl Collector {
    pub fn new() -> Self {
        // Reads the address of a bus from the environment, which is up to the user,
        // so its thread starts before this one gets its rights back.
        let metered = Metered::watch(metered::question());
        // Failing leaves the limited view, which says so on screen.
        let _ = privileges::raise();
        let source = Capture::start(None).map_or_else(
            |_| Source::Sockets {
                counters: SocketCounters::default(),
                sockets: HashMap::new(),
                owners: Owners::default(),
                routes: Routes::new(proc::addresses),
            },
            |capture| Source::Packets {
                capture,
                counters: SocketCounters::default(),
                lookups: Lookups::start().ok(),
            },
        );
        let sees_others = proc::may_inspect_others();
        let mut this = Self {
            source,
            sees_others,
            interfaces: Counters::new(),
            listeners: Listeners::default(),
            metered,
        };
        this.sample(); // Sets the baseline.
        this
    }

    pub fn sample(&mut self) -> Reading {
        let mut sites = Vec::new();
        let (apps, counters) = match &mut self.source {
            Source::Packets { capture, counters, lookups } => {
                sites.extend(lookups.iter().flat_map(Lookups::take));
                (capture.sample(&counters.sample()), counters)
            }
            Source::Sockets { counters, sockets, owners, routes } => {
                routes.refresh();
                let active = counters.sample();
                if active.iter().any(|socket| !sockets.contains_key(&socket.inode)) {
                    *sockets = proc::socket_owners(owners);
                }
                let usage = |socket: TcpSocket| {
                    Some(Usage {
                        owner: Arc::clone(sockets.get(&socket.inode)?),
                        remote: Some(socket.remote),
                        route: routes.find(socket.local),
                        traffic: socket.traffic,
                        quality: socket.quality(),
                        udp_without_peer: Traffic::default(),
                    })
                };
                (active.into_iter().filter_map(usage).collect(), counters)
            }
        };
        let listeners = self.listeners.name(&counters.listening);
        let interfaces = proc::interfaces();
        let total = self.interfaces.total(&interfaces);
        Reading { total, apps, complete: false, interfaces, sites, listeners, metered: self.metered.get() }
    }

    /// Always true, although the limited view misses some traffic.
    #[expect(clippy::unused_self, reason = "other systems need it")]
    pub fn sees_apps(&self) -> bool {
        true
    }

    pub fn notice(&self) -> Option<Notice> {
        let limited = matches!(self.source, Source::Sockets { .. }) || !self.sees_others;
        limited.then_some(Notice::LinuxLimited)
    }
}

fn open_socket(domain: c_int, kind: c_int, protocol: c_int) -> io::Result<OwnedFd> {
    const SOCK_CLOEXEC: c_int = 0o2_000_000;
    // SAFETY: plain system call without pointers.
    let fd = unsafe { socket(domain, kind | SOCK_CLOEXEC, protocol) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` was just created and nobody else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
