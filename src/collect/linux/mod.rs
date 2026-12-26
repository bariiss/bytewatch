//! Linux: per-app counters straight from the kernel.
//!
//! With `CAP_NET_RAW` every packet header is seen. Without it, the kernel's TCP
//! socket statistics are used, which miss UDP and very short connections.
//! Either way, whatever cannot be tied to an app is reported as unattributed.

mod lookups;
mod packets;
pub mod privileges;
mod proc;
mod sockets;

use super::owners::Owners;
use super::{Counters, Notice};
use crate::model::{Owner, Reading, Usage};
use lookups::Lookups;
use packets::Capture;
use sockets::SocketCounters;
use std::collections::HashMap;
use std::ffi::c_int;
use std::io;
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
    },
}

pub struct Collector {
    source: Source,
    /// Whether apps of other users can be told apart.
    sees_others: bool,
    interfaces: Counters,
}

impl Collector {
    pub fn new() -> Self {
        // Failing leaves the limited view, which says so on screen.
        let _ = privileges::raise();
        let source = Capture::start().map_or_else(
            |_| Source::Sockets {
                counters: SocketCounters::default(),
                sockets: HashMap::new(),
                owners: Owners::default(),
            },
            |capture| Source::Packets {
                capture,
                counters: SocketCounters::default(),
                lookups: Lookups::start().ok(),
            },
        );
        let sees_others = proc::may_inspect_others();
        let mut this = Self { source, sees_others, interfaces: Counters::new() };
        this.sample(); // Sets the baseline.
        this
    }

    pub fn sample(&mut self) -> Reading {
        let mut sites = Vec::new();
        let apps = match &mut self.source {
            Source::Packets { capture, counters, lookups } => {
                sites.extend(lookups.iter().flat_map(Lookups::take));
                capture.sample(&counters.sample())
            }
            Source::Sockets { counters, sockets, owners } => {
                let active = counters.sample();
                if active.iter().any(|socket| !sockets.contains_key(&socket.inode)) {
                    *sockets = proc::socket_owners(owners);
                }
                active
                    .into_iter()
                    .filter_map(|socket| {
                        let owner = Arc::clone(sockets.get(&socket.inode)?);
                        let quality = socket.quality();
                        Some(Usage { owner, remote: Some(socket.remote), traffic: socket.traffic, quality })
                    })
                    .collect()
            }
        };
        let interfaces = proc::interfaces();
        let total = self.interfaces.total(&interfaces);
        Reading { total, apps, complete: false, interfaces, sites }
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
