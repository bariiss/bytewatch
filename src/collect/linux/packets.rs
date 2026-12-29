//! Counts every packet by protocol and local port, which covers TCP, UDP and
//! QUIC. Needs `CAP_NET_RAW`.
//!
//! The kernel writes packet headers into a ring of shared memory, so bursts do
//! not overflow a socket buffer and no system call per packet is needed.

use super::sockets::TcpSocket;
use super::{Inode, Port, SOCK_DGRAM, TCP, UDP, open_socket, proc};
use crate::collect::owners::Owners;
use crate::model::{Owner, Protocol, Quality, Remote, Route, Traffic, Usage};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_int, c_ulong, c_void};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, OwnedFd};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn setsockopt(fd: c_int, level: c_int, name: c_int, value: *const c_void, len: u32) -> c_int;
    fn mmap(
        address: *mut c_void,
        len: usize,
        access: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(address: *mut c_void, len: usize) -> c_int;
    fn poll(entries: *mut PollEntry, count: c_ulong, timeout: c_int) -> c_int;
    fn recv(fd: c_int, buffer: *mut c_void, len: usize, flags: c_int) -> isize;
}

#[repr(C)]
struct PollEntry {
    fd: c_int,
    events: i16,
    returned: i16,
}

#[derive(Default)]
struct State {
    traffic: HashMap<(Port, Remote), (Traffic, Option<Route>)>,
    owners: HashMap<Port, Arc<Owner>>,
    /// Ports already looked up since the last sample, found or not.
    looked_up: HashSet<Port>,
    lookup_wanted: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake_resolver: Condvar,
    processes: Mutex<Processes>,
}

#[derive(Default)]
struct Processes {
    sockets: HashMap<Inode, Arc<Owner>>,
    owners: Owners,
}

pub struct Capture(Arc<Shared>);

impl Capture {
    pub fn start() -> io::Result<Self> {
        let ring = Ring::open()?;
        let shared = Arc::new(Shared::default());
        let (counter, resolver) = (Arc::clone(&shared), Arc::clone(&shared));
        thread::Builder::new().name("packets".into()).spawn(move || counter.count(ring))?;
        thread::Builder::new().name("resolver".into()).spawn(move || resolver.resolve_new_ports())?;
        Ok(Self(shared))
    }

    /// `sockets` adds the quality of TCP connections, which packets do not tell.
    pub fn sample(&self, sockets: &[TcpSocket]) -> Vec<Usage> {
        let mut qualities: HashMap<(Port, Remote), Quality> = HashMap::new();
        for socket in sockets {
            *qualities.entry(((TCP, socket.port), socket.remote)).or_default() += socket.quality();
        }
        let open = self.0.resolve();
        let mut state = self.0.state();
        let state = &mut *state;
        let traffic = std::mem::take(&mut state.traffic);
        state.looked_up.clear();
        let apps = traffic
            .iter()
            .filter_map(|(key, (traffic, route))| {
                let (port, remote) = key;
                let quality = qualities.get(key).copied().unwrap_or_default();
                let owner = Arc::clone(state.owners.get(port)?);
                Some(Usage { owner, remote: Some(*remote), route: *route, traffic: *traffic, quality })
            })
            .collect();
        let active: HashSet<Port> = traffic.into_keys().map(|(port, _)| port).collect();
        // Keep the owner of a closed port while its last bytes trickle in.
        state.owners.retain(|port, _| open.contains(port) || active.contains(port));
        apps
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn count(&self, mut ring: Ring) {
        let mut watched = proc::watched_interfaces();
        let mut checked = Instant::now();
        loop {
            ring.wait();
            if checked.elapsed() > Duration::from_secs(5) {
                (watched, checked) = (proc::watched_interfaces(), Instant::now());
            }
            let mut state = self.state();
            while let Some(packet) = ring.next() {
                if let Some(route) = watched.get(&packet.interface)
                    && let Some((port, remote, bytes)) = packet.traffic
                {
                    let entry = state.traffic.entry((port, remote)).or_default();
                    entry.0 += bytes;
                    entry.1 = *route;
                    if !state.owners.contains_key(&port) && state.looked_up.insert(port) {
                        state.lookup_wanted = true;
                    }
                }
            }
            if state.lookup_wanted {
                self.wake_resolver.notify_one();
            }
        }
    }

    /// Looks up the owner of a new connection right away: it may be closed
    /// again before the next sample.
    fn resolve_new_ports(&self) {
        // Resting four times as long as a lookup takes limits it to a fifth of
        // one core, yet keeps up with connections that last a few milliseconds.
        const REST: u32 = 4;
        const SHORTEST: Duration = Duration::from_millis(10);
        loop {
            let mut state = self
                .wake_resolver
                .wait_while(self.state(), |s| !s.lookup_wanted)
                .unwrap_or_else(PoisonError::into_inner);
            state.lookup_wanted = false;
            drop(state);
            let started = Instant::now();
            self.resolve();
            thread::sleep((started.elapsed() * REST).max(SHORTEST));
        }
    }

    /// Updates the owners of all open ports and returns those ports.
    fn resolve(&self) -> HashSet<Port> {
        let active: Vec<Port> = self.state().traffic.keys().map(|(port, _)| *port).collect();
        let sockets = proc::open_ports();
        let mut processes = self.processes.lock().unwrap_or_else(PoisonError::into_inner);
        let unknown = |inodes: &Vec<Inode>| !inodes.iter().any(|inode| processes.sockets.contains_key(inode));
        if active.iter().any(|port| sockets.get(port).is_some_and(unknown)) {
            processes.sockets = proc::socket_owners(&mut processes.owners);
        }
        let mut state = self.state();
        for (port, inodes) in &sockets {
            if let Some(owner) = inodes.iter().find_map(|inode| processes.sockets.get(inode)) {
                state.owners.insert(*port, Arc::clone(owner));
            }
        }
        sockets.into_keys().collect()
    }
}

struct Packet {
    interface: i32,
    traffic: Option<(Port, Remote, Traffic)>,
}

/// A `TPACKET_V2` receive ring.
struct Ring {
    fd: OwnedFd,
    memory: *mut u8,
    next: usize,
}

// SAFETY: the mapping is owned by the ring and only used by the thread that has it.
unsafe impl Send for Ring {}

impl Ring {
    /// Enough for the kernel's header, all IP headers and the ports.
    const FRAME: usize = 256;
    const BLOCK: usize = 64 * 1024;
    const BLOCKS: usize = 128;
    const FRAMES: usize = Self::BLOCK / Self::FRAME * Self::BLOCKS;
    const LEN: usize = Self::BLOCK * Self::BLOCKS;

    fn open() -> io::Result<Self> {
        const AF_PACKET: c_int = 17;
        const ETH_P_ALL: u16 = 3;
        const PACKET_VERSION: c_int = 10;
        const PACKET_RX_RING: c_int = 5;
        const TPACKET_V2: u32 = 1;
        const READ_WRITE: c_int = 1 | 2;
        const MAP_SHARED: c_int = 1;

        let fd = open_socket(AF_PACKET, SOCK_DGRAM, c_int::from(ETH_P_ALL.to_be()))?;
        set_option(&fd, PACKET_VERSION, &[TPACKET_V2])?;
        // struct tpacket_req: block size, block count, frame size, frame count.
        let layout = [Self::BLOCK, Self::BLOCKS, Self::FRAME, Self::FRAMES].map(|v| v as u32);
        set_option(&fd, PACKET_RX_RING, &layout)?;
        // SAFETY: maps the ring that was just configured, at an address the kernel picks.
        let memory = unsafe { mmap(null_mut(), Self::LEN, READ_WRITE, MAP_SHARED, fd.as_raw_fd(), 0) };
        if memory.addr() == usize::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { fd, memory: memory.cast(), next: 0 })
    }

    /// Blocks until packets are waiting, or for a second.
    fn wait(&self) {
        const POLLIN: i16 = 1;
        const MSG_DONTWAIT: c_int = 0x40;
        let mut entry = PollEntry { fd: self.fd.as_raw_fd(), events: POLLIN, returned: 0 };
        // SAFETY: `entry` is one valid pollfd.
        unsafe { poll(&mut entry, 1, 1000) };
        if entry.returned & !POLLIN != 0 {
            // For example an interface went down. Reading clears the error.
            // SAFETY: a null buffer of length zero is never written to.
            unsafe { recv(self.fd.as_raw_fd(), null_mut(), 0, MSG_DONTWAIT) };
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn next(&mut self) -> Option<Packet> {
        const READY: u32 = 1;
        const KERNEL: u32 = 0;
        // SAFETY: `next` is below FRAMES, so the frame lies inside the mapping.
        // The status word is shared with the kernel, hence the atomic access.
        let (frame, status) = unsafe {
            let start = self.memory.add(self.next * Self::FRAME);
            (start, AtomicU32::from_ptr(start.cast()))
        };
        if status.load(Ordering::Acquire) & READY == 0 {
            return None;
        }
        // SAFETY: a ready frame belongs to us until its status is reset below.
        let packet = read_frame(unsafe { &*frame.cast::<[u8; Self::FRAME]>() });
        status.store(KERNEL, Ordering::Release);
        self.next = (self.next + 1) % Self::FRAMES;
        Some(packet)
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        // SAFETY: unmaps exactly what `open` mapped.
        unsafe { munmap(self.memory.cast(), Self::LEN) };
    }
}

fn set_option(fd: &OwnedFd, name: c_int, value: &[u32]) -> io::Result<()> {
    const SOL_PACKET: c_int = 263;
    let len = size_of_val(value) as u32;
    // SAFETY: the pointer and length describe `value`.
    if unsafe { setsockopt(fd.as_raw_fd(), SOL_PACKET, name, value.as_ptr().cast(), len) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Reads `struct tpacket2_hdr`, the `sockaddr_ll` after it, and the IP packet.
fn read_frame(frame: &[u8; Ring::FRAME]) -> Packet {
    const LENGTH: usize = 4;
    const CAPTURED: usize = 8;
    const PACKET_START: usize = 14;
    const INTERFACE: usize = 32 + 4;
    const DIRECTION: usize = 32 + 10;
    const OUTGOING: u8 = 4;
    let word = |at: usize| u32::from_ne_bytes([frame[at], frame[at + 1], frame[at + 2], frame[at + 3]]);
    let start = usize::from(u16::from_ne_bytes([frame[PACKET_START], frame[PACKET_START + 1]]));
    let end = start.saturating_add(word(CAPTURED) as usize).min(frame.len());
    let bytes = u64::from(word(LENGTH));
    let traffic = frame.get(start..end).and_then(read_header).map(|header| {
        let (local, (address, port), traffic) = if frame[DIRECTION] == OUTGOING {
            (header.source, header.destination, Traffic { rx: 0, tx: bytes })
        } else {
            (header.destination, header.source, Traffic { rx: bytes, tx: 0 })
        };
        let protocol = if header.protocol == TCP { Protocol::Tcp } else { Protocol::Udp };
        ((header.protocol, local.1), Remote { address, port, protocol }, traffic)
    });
    Packet { interface: word(INTERFACE).cast_signed(), traffic }
}

/// The interesting parts of an IP packet.
#[derive(Debug, PartialEq, Eq)]
struct Header {
    protocol: u8,
    source: (IpAddr, u16),
    destination: (IpAddr, u16),
}

fn read_header(packet: &[u8]) -> Option<Header> {
    let v4 = |at: usize| Some(IpAddr::from(Ipv4Addr::from(*packet.get(at..)?.first_chunk::<4>()?)));
    let v6 = |at: usize| Some(IpAddr::from(Ipv6Addr::from(*packet.get(at..)?.first_chunk::<16>()?)));
    let (protocol, start, source, destination) = match packet.first()? >> 4 {
        4 => {
            let fragment = u16::from_be_bytes([*packet.get(6)?, *packet.get(7)?]) & 0x1fff;
            if fragment != 0 {
                return None; // Only the first fragment carries ports.
            }
            (*packet.get(9)?, usize::from(packet[0] & 0x0f) * 4, v4(12)?, v4(16)?)
        }
        6 => {
            let (mut next, mut at) = (*packet.get(6)?, 40);
            // Skip hop-by-hop, routing and destination options.
            while matches!(next, 0 | 43 | 60) {
                (next, at) = (*packet.get(at)?, at + (usize::from(*packet.get(at + 1)?) + 1) * 8);
            }
            (next, at, v6(8)?, v6(24)?)
        }
        _ => return None,
    };
    let port = |at: usize| Some(u16::from_be_bytes([*packet.get(at)?, *packet.get(at + 1)?]));
    matches!(protocol, TCP | UDP).then_some(Header {
        protocol,
        source: (source, port(start)?),
        destination: (destination, port(start + 2)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ports_from_ipv4_and_ipv6() {
        let ports = |packet: &[u8]| read_header(packet).map(|h| (h.protocol, h.source.1, h.destination.1));
        let mut v4 = vec![0x45, 0, 0, 40, 0, 0, 0x40, 0, 64, TCP, 0, 0, 1, 2, 3, 4, 10, 0, 0, 1];
        v4.extend_from_slice(&[0x01, 0xbb, 0xc3, 0x50]);
        assert_eq!(ports(&v4), Some((TCP, 443, 50000)));
        assert_eq!(read_header(&v4).unwrap().source.0, IpAddr::from([1, 2, 3, 4]));
        v4[7] = 5; // A later fragment has no ports.
        assert_eq!(ports(&v4), None);

        let mut v6 = vec![0x60, 0, 0, 0, 0, 16, 0, 64];
        v6.resize(40, 0);
        v6.extend_from_slice(&[UDP, 0, 0, 0, 0, 0, 0, 0]); // Hop-by-hop options.
        v6.extend_from_slice(&[0x01, 0xbb, 0x00, 0x35]);
        assert_eq!(ports(&v6), Some((UDP, 443, 53)));
        assert_eq!(ports(&v6[..45]), None);
        assert_eq!(ports(&[]), None);
    }

    #[test]
    fn reads_ring_frames() {
        let mut frame = [0u8; Ring::FRAME];
        frame[4..8].copy_from_slice(&1500u32.to_ne_bytes());
        frame[8..12].copy_from_slice(&24u32.to_ne_bytes());
        frame[14..16].copy_from_slice(&80u16.to_ne_bytes());
        frame[36..40].copy_from_slice(&2u32.to_ne_bytes());
        frame[42] = 4;
        frame[80] = 0x45;
        frame[89] = UDP;
        frame[96..100].copy_from_slice(&[9, 9, 9, 9]);
        frame[100..104].copy_from_slice(&[0x13, 0x88, 0x01, 0xbb]);
        let packet = read_frame(&frame);
        assert_eq!(packet.interface, 2);
        let remote = Remote { address: [9, 9, 9, 9].into(), port: 443, protocol: Protocol::Udp };
        assert_eq!(packet.traffic, Some(((UDP, 5000), remote, Traffic { rx: 0, tx: 1500 })));
        frame[14..16].copy_from_slice(&u16::MAX.to_ne_bytes());
        assert_eq!(read_frame(&frame).traffic, None);
    }
}
