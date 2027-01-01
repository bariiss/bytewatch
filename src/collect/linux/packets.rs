//! Counts every packet by protocol and local port, which covers TCP, UDP and
//! QUIC. Needs `CAP_NET_RAW`.
//!
//! The kernel writes packet headers into a ring of shared memory, so bursts do
//! not overflow a socket buffer and no system call per packet is needed.

use super::sockets::TcpSocket;
use super::{Inode, Port, SOCK_DGRAM, Side, Socket, TCP, UDP, containers, open_socket, proc};
use crate::collect::owners::Owners;
use crate::model::{Owner, Protocol, Quality, Remote, Route, Traffic, Usage};
use crate::workloads::Group;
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
    /// The same for the networks of containers.
    inside: HashMap<(Socket, Remote), Traffic>,
    inside_owners: HashMap<Socket, Arc<Owner>>,
    /// Other ends seen before the last sample, because a packet can be counted on one
    /// side just before a sample and on the other side just after it.
    before: Ends,
    /// Ports already looked up since the last sample, found or not.
    looked_up: HashSet<(Option<IpAddr>, Port)>,
    lookup_wanted: bool,
    stopped: bool,
}

/// Which other ends the connections had on each side.
#[derive(Default)]
struct Ends {
    outside: HashSet<Remote>,
    inside: HashSet<Remote>,
}

impl State {
    fn add(&mut self, side: Side, packet: &Packet) {
        let Some(Header { protocol, source, destination }) = packet.header else { return };
        // What goes out to a container is what the container receives.
        let sent = packet.outgoing == (side != Side::Containers);
        let ((address, port), (remote, remote_port), traffic) = if sent {
            (source, destination, Traffic { rx: 0, tx: packet.bytes })
        } else {
            (destination, source, Traffic { rx: packet.bytes, tx: 0 })
        };
        let port = (protocol, port);
        let protocol = if protocol == TCP { Protocol::Tcp } else { Protocol::Udp };
        let remote = Remote { address: remote, port: remote_port, protocol };
        let (key, known) = match side {
            Side::Outside(route) => {
                let entry = self.traffic.entry((port, remote)).or_default();
                entry.0 += traffic;
                entry.1 = route;
                ((None, port), self.owners.contains_key(&port))
            }
            Side::Containers => {
                let socket = (address, port);
                *self.inside.entry((socket, remote)).or_default() += traffic;
                ((Some(address), port), self.inside_owners.contains_key(&socket))
            }
        };
        if !known && self.looked_up.insert(key) {
            self.lookup_wanted = true;
        }
    }

    /// The traffic of containers passes twice: with their own address, and with that
    /// of this computer. Only the first tells whose it is, and only the second that it
    /// leaves the computer.
    fn take(&mut self, workloads: bool) -> Vec<(Port, Usage)> {
        let (outside, inside) = (std::mem::take(&mut self.traffic), std::mem::take(&mut self.inside));
        let routes: HashMap<Remote, Option<Route>> =
            outside.iter().map(|((_, remote), (_, route))| (*remote, *route)).collect();
        let ends = Ends {
            outside: routes.keys().copied().collect(),
            inside: inside.keys().map(|(_, remote)| *remote).collect(),
        };
        let mut found = Vec::new();
        let mut add = |owner: &Arc<Owner>, port, remote, route, traffic| {
            // Keep host sockets in the resolver cache, out of workload reports.
            if workloads && owner.app.name.is_empty() {
                return;
            }
            let (owner, remote) = (Arc::clone(owner), Some(remote));
            found.push((
                port,
                Usage {
                    udp_without_peer: Traffic::default(),
                    owner,
                    remote,
                    route,
                    traffic,
                    quality: Quality::default(),
                },
            ));
        };
        let mut counted = HashSet::new();
        for ((socket, remote), traffic) in inside {
            let leaves = ends.outside.contains(&remote) || self.before.outside.contains(&remote);
            if (leaves || workloads)
                && let Some(owner) = self.inside_owners.get(&socket)
            {
                counted.insert((socket.1, remote));
                let route = routes.get(&remote).copied().flatten();
                add(owner, socket.1, remote, route, traffic);
            }
        }
        for ((port, remote), (traffic, route)) in outside {
            let Some(owner) = self.owners.get(&port) else { continue };
            // Docker keeps the public port of a container open with this program, even
            // though the packets go straight to the container.
            let forwarded = owner.app.name == "docker-proxy"
                && (ends.inside.contains(&remote) || self.before.inside.contains(&remote));
            if !forwarded && !counted.contains(&(port, remote)) {
                add(owner, port, remote, route, traffic);
            }
        }
        self.before = ends;
        found
    }
}

#[derive(Default)]
struct Shared {
    group: Option<Group>,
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

// Desktop workload views can end or change grouping while the app stays open.
impl Drop for Capture {
    fn drop(&mut self) {
        self.0.state().stopped = true;
        self.0.wake_resolver.notify_all();
    }
}

impl Capture {
    /// Only sockets matched on the container side of this host's bridges.
    pub(super) fn workload_peers(&self) -> HashMap<Remote, String> {
        self.0
            .state()
            .inside_owners
            .iter()
            .filter_map(|(&(address, (proto, port)), owner)| {
                let protocol = match proto {
                    TCP => Protocol::Tcp,
                    UDP => Protocol::Udp,
                    _ => return None,
                };
                let name = &owner.app.name;
                (!name.is_empty()).then(|| (Remote { address, port, protocol }, name.clone()))
            })
            .collect()
    }

    pub fn start(group: Option<Group>) -> io::Result<Self> {
        let ring = Ring::open()?;
        let shared = Arc::new(Shared { group, ..Shared::default() });
        let (counter, resolver) = (Arc::clone(&shared), Arc::clone(&shared));
        let capture = Self(shared);
        thread::Builder::new().name("packets".into()).spawn(move || counter.count(ring))?;
        thread::Builder::new().name("resolver".into()).spawn(move || resolver.resolve_new_ports())?;
        Ok(capture)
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
        state.looked_up.clear();
        let active: HashSet<Port> = state.traffic.keys().map(|(port, _)| *port).collect();
        let active_inside: HashSet<Socket> = state.inside.keys().map(|(socket, _)| *socket).collect();
        let mut apps = state.take(self.0.group.is_some());
        for (port, usage) in &mut apps {
            let quality = usage.remote.and_then(|remote| qualities.get(&(*port, remote)));
            usage.quality = quality.copied().unwrap_or_default();
        }
        // Keep the owner of a closed port while its last bytes trickle in.
        state.owners.retain(|port, _| open.ports.contains(port) || active.contains(port));
        state.inside_owners.retain(|at, _| open.sockets.contains(at) || active_inside.contains(at));
        apps.into_iter().map(|(_, usage)| usage).collect()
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
            if state.stopped {
                return;
            }
            while let Some(packet) = ring.next() {
                if let Some(side) = watched.get(&packet.interface) {
                    state.add(*side, &packet);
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
                .wait_while(self.state(), |s| !s.lookup_wanted && !s.stopped)
                .unwrap_or_else(PoisonError::into_inner);
            if state.stopped {
                return;
            }
            state.lookup_wanted = false;
            drop(state);
            let started = Instant::now();
            self.resolve();
            thread::sleep((started.elapsed() * REST).max(SHORTEST));
        }
    }

    /// Updates the owners of all open ports and returns those ports.
    fn resolve(&self) -> Open {
        let (active, active_inside) = {
            let state = self.state();
            let active: Vec<Port> = state.traffic.keys().map(|(port, _)| *port).collect();
            let inside: Vec<Socket> = state.inside.keys().map(|(socket, _)| *socket).collect();
            (active, inside)
        };
        let ports = proc::open_ports("/proc/net");
        let sockets = if active_inside.is_empty() { HashMap::new() } else { containers::open_sockets() };
        let mut processes = self.processes.lock().unwrap_or_else(PoisonError::into_inner);
        let unknown = |inodes: &Vec<Inode>| !inodes.iter().any(|inode| processes.sockets.contains_key(inode));
        if active.iter().any(|port| ports.get(port).is_some_and(unknown))
            || active_inside.iter().any(|socket| sockets.get(socket).is_some_and(unknown))
        {
            processes.sockets = match self.group {
                Some(group) => containers::workload_owners(group),
                None => proc::socket_owners(&mut processes.owners),
            };
        }
        let owner =
            |inodes: &Vec<Inode>| inodes.iter().find_map(|inode| processes.sockets.get(inode)).cloned();
        let mut state = self.state();
        state.owners.extend(ports.iter().filter_map(|(port, inodes)| Some((*port, owner(inodes)?))));
        let inside = sockets.iter().filter_map(|(socket, inodes)| Some((*socket, owner(inodes)?)));
        state.inside_owners.extend(inside);
        Open { ports: ports.into_keys().collect(), sockets: sockets.into_keys().collect() }
    }
}

struct Open {
    ports: HashSet<Port>,
    sockets: HashSet<Socket>,
}

struct Packet {
    interface: i32,
    outgoing: bool,
    bytes: u64,
    /// `None` for anything but TCP and UDP.
    header: Option<Header>,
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
    Packet {
        interface: word(INTERFACE).cast_signed(),
        outgoing: frame[DIRECTION] == OUTGOING,
        bytes: u64::from(word(LENGTH)),
        header: frame.get(start..end).and_then(read_header),
    }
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
    fn closing_a_capture_releases_even_an_idle_resolver() {
        let shared = Arc::new(Shared::default());
        let resolver = Arc::clone(&shared);
        let thread = thread::spawn(move || resolver.resolve_new_ports());
        drop(Capture(Arc::clone(&shared)));
        thread.join().unwrap();
        assert!(shared.state().stopped);
    }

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
        assert_eq!((packet.interface, packet.outgoing, packet.bytes), (2, true, 1500));
        let header = packet.header.unwrap();
        assert_eq!((header.protocol, header.source.1), (UDP, 5000));
        assert_eq!(header.destination, ([9, 9, 9, 9].into(), 443));
        frame[14..16].copy_from_slice(&u16::MAX.to_ne_bytes());
        assert_eq!(read_frame(&frame).header, None);
    }

    /// A state in which one program is known on each side.
    fn state(host: (u16, &str), container: (Socket, &str)) -> State {
        let owner = |name: &str| Arc::new(Owner::from(name));
        State {
            owners: HashMap::from([((TCP, host.0), owner(host.1))]),
            inside_owners: HashMap::from([(container.0, owner(container.1))]),
            ..State::default()
        }
    }

    fn taken(state: &mut State) -> Vec<(String, Traffic, Option<Route>)> {
        let mut found: Vec<_> = state
            .take(false)
            .into_iter()
            .map(|(_, usage)| (usage.owner.app.name.clone(), usage.traffic, usage.route))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    }

    const HERE: [u8; 4] = [192, 168, 1, 5];
    const CONTAINER: [u8; 4] = [172, 17, 0, 2];
    const THERE: ([u8; 4], u16) = ([9, 9, 9, 9], 443);

    fn packet(from: ([u8; 4], u16), to: ([u8; 4], u16), outgoing: bool) -> Packet {
        let end = |(address, port): ([u8; 4], u16)| (IpAddr::from(address), port);
        let header = Header { protocol: TCP, source: end(from), destination: end(to) };
        Packet { interface: 1, outgoing, bytes: 100, header: Some(header) }
    }

    #[test]
    fn containers_are_counted_once_and_by_name() {
        let out = Side::Outside(Some(Route::Cable));
        let mut state = state((4000, "stale"), ((CONTAINER.into(), (TCP, 4000)), "node"));
        // A request leaves the container, then the computer. The answer comes back.
        state.add(Side::Containers, &packet((CONTAINER, 4000), THERE, false));
        state.add(out, &packet((HERE, 4000), THERE, true));
        state.add(out, &packet(THERE, (HERE, 4000), false));
        state.add(Side::Containers, &packet(THERE, (CONTAINER, 4000), true));
        let both = Traffic { rx: 100, tx: 100 };
        assert_eq!(taken(&mut state), [("node".into(), both, Some(Route::Cable))]);
        // Just after a sample, only one side was seen so far.
        state.add(Side::Containers, &packet(THERE, (CONTAINER, 4000), true));
        assert_eq!(taken(&mut state), [("node".into(), Traffic { rx: 100, tx: 0 }, None)]);
        assert!(taken(&mut state).is_empty());
        // What stays on this computer is not network use.
        state.add(Side::Containers, &packet((CONTAINER, 4000), ([10, 96, 0, 1], 80), false));
        assert!(taken(&mut state).is_empty());
    }

    #[test]
    fn workload_mode_keeps_bridge_peers_and_skips_host_processes() {
        let mut state = state((4000, ""), ((CONTAINER.into(), (TCP, 4000)), "pod"));
        state.add(Side::Outside(None), &packet((HERE, 4000), THERE, true));
        state.add(Side::Containers, &packet((CONTAINER, 4000), ([10, 96, 0, 1], 80), false));
        let usages = state.take(true);
        assert_eq!(usages.len(), 1);
        assert_eq!(usages[0].1.owner.app.name, "pod");
        assert_eq!(usages[0].1.traffic, Traffic { rx: 0, tx: 100 });
    }

    #[test]
    fn a_published_port_belongs_to_the_container() {
        let out = Side::Outside(None);
        let mut state = state((8080, "docker-proxy"), ((CONTAINER.into(), (TCP, 80)), "nginx"));
        state.add(out, &packet(THERE, (HERE, 8080), false));
        state.add(Side::Containers, &packet(THERE, (CONTAINER, 80), true));
        let received = Traffic { rx: 100, tx: 0 };
        assert_eq!(taken(&mut state), [("nginx".into(), received, None)]);
        // Sometimes the program really passes the data on.
        let other = ([8, 8, 4, 4], 5000);
        state.add(out, &packet(other, (HERE, 8080), false));
        assert_eq!(taken(&mut state), [("docker-proxy".into(), received, None)]);
    }
}
