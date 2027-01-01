//! Windows: per-app counters from the kernel's network events (ETW) and
//! interface totals from the IP Helper API.
//!
//! Windows only lets administrators listen to these events. Without that right
//! Bytewatch shows totals and offers to restart as administrator.

use super::metered::Metered;
use super::owners::{Owners, Process};
use super::routes::Routes;
use super::{Counters, Notice};
use crate::model::{Listener, Owner, Protocol, Quality, Reading, Remote, Traffic, Usage};
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::DropGuard;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::ptr::{NonNull, null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const ERROR_ACCESS_DENIED: u32 = 5;
const EVENT_TRACE_CONTROL_STOP: u32 = 1;

/// Microsoft-Windows-Kernel-Network, {7DD42A49-5329-4832-8DFD-43D979153A88}
const KERNEL_NETWORK: Guid =
    Guid(0x7dd4_2a49, 0x5329, 0x4832, [0x8d, 0xfd, 0x43, 0xd9, 0x79, 0x15, 0x3a, 0x88]);

/// Microsoft-Windows-Kernel-Process, {22FB2CD6-0E7B-422B-A0C7-2FAD1FD0E716}
const KERNEL_PROCESS: Guid =
    Guid(0x22fb_2cd6, 0x0e7b, 0x422b, [0xa0, 0xc7, 0x2f, 0xad, 0x1f, 0xd0, 0xe7, 0x16]);

/// Microsoft-Windows-DNS-Client, {1C95126E-7EEA-49A9-A3FE-A378B03DDB4D}
const DNS_CLIENT: Guid = Guid(0x1c95_126e, 0x7eea, 0x49a9, [0xa3, 0xfe, 0xa3, 0x78, 0xb0, 0x3d, 0xdb, 0x4d]);

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Guid(u32, u16, u16, [u8; 8]);

#[link(name = "advapi32")]
unsafe extern "system" {
    fn StartTraceW(session: *mut u64, name: *const u16, properties: *mut c_void) -> u32;
    fn ControlTraceW(session: u64, name: *const u16, properties: *mut c_void, control: u32) -> u32;
    fn QueryAllTracesW(sessions: *const *mut c_void, len: u32, count: *mut u32) -> u32;
    fn EnableTraceEx2(
        session: u64,
        provider: *const Guid,
        control: u32,
        level: u8,
        match_any: u64,
        match_all: u64,
        timeout: u32,
        parameters: *const c_void,
    ) -> u32;
    fn OpenTraceW(log_file: *mut c_void) -> u64;
    fn ProcessTrace(handles: *const u64, count: u32, start: *const c_void, end: *const c_void) -> u32;
}

#[link(name = "iphlpapi")]
unsafe extern "system" {
    fn GetIfTable2(table: *mut *mut u8) -> u32;
    fn FreeMibTable(table: *mut u8);
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
    fn CloseHandle(handle: *mut c_void) -> i32;
    fn GetProcessTimes(
        process: *mut c_void,
        created: *mut u64,
        exited: *mut u64,
        kernel: *mut u64,
        user: *mut u64,
    ) -> i32;
    fn QueryFullProcessImageNameW(process: *mut c_void, flags: u32, name: *mut u16, len: *mut u32) -> i32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process: *mut c_void,
        class: u32,
        out: *mut c_void,
        len: u32,
        written: *mut u32,
    ) -> i32;
}

/// What the event thread hands to the collector.
#[derive(Default)]
struct Events {
    /// With the address that was used on this computer.
    traffic: HashMap<(u32, Remote), (Traffic, IpAddr)>,
    /// Programs started while we are running. Events arrive late, so a short
    /// program may be gone before anyone could ask Windows about it.
    started: HashMap<u32, Process>,
    ended: Vec<u32>,
    /// Names that programs looked up.
    sites: Vec<(IpAddr, String)>,
}

static EVENTS: LazyLock<Mutex<Events>> = LazyLock::new(Mutex::default);

fn events() -> MutexGuard<'static, Events> {
    EVENTS.lock().unwrap_or_else(PoisonError::into_inner)
}

mod network;
mod tcp;

pub struct Collector {
    /// Whether the event session is still open, or the Windows error code when
    /// it could not be started.
    session: Result<Arc<AtomicBool>, u32>,
    interfaces: Counters,
    started: HashMap<u32, Process>,
    owners: Owners,
    /// Processes that ended before the previous sample.
    ended: Vec<u32>,
    paths: tcp::Paths,
    routes: Routes,
    metered: Metered,
}

impl Collector {
    pub fn new() -> Self {
        let mut this = Self {
            session: start_session(),
            interfaces: Counters::new(),
            started: HashMap::new(),
            owners: Owners::default(),
            ended: Vec::new(),
            paths: tcp::Paths::default(),
            routes: Routes::new(network::addresses),
            metered: Metered::watch(network::is_metered),
        };
        this.sample(); // Sets the baseline.
        this
    }

    pub fn sample(&mut self) -> Reading {
        let (traffic, ended, sites) = {
            let mut events = events();
            self.started.extend(events.started.drain());
            let events = &mut *events;
            (
                std::mem::take(&mut events.traffic),
                std::mem::take(&mut events.ended),
                std::mem::take(&mut events.sites),
            )
        };
        let paths = if self.sees_apps() { self.paths.sample() } else { HashMap::new() };
        self.routes.refresh();
        let mut owner = |pid: u32, unknown: &str| {
            const SYSTEM: u32 = 4;
            let process = |pid: u32| self.started.get(&pid).cloned().or_else(|| process(pid));
            let found = self.owners.find(pid, process, arguments, |_| None);
            found.unwrap_or_else(|| Arc::new(Owner::from(if pid <= SYSTEM { "System" } else { unknown })))
        };
        let listeners = tcp::listening().into_iter();
        let listeners = listeners
            .map(|(pid, address, port)| Listener { owner: owner(pid, "System"), address, port })
            .collect();
        let apps = traffic
            .into_iter()
            .map(|((pid, remote), (traffic, local))| {
                let owner = owner(pid, "Ended processes");
                let quality = paths.get(&(pid, remote)).map_or_else(Quality::default, |path| {
                    Quality::new(path.latency, path.variation, path.resent, traffic)
                });
                Usage {
                    udp_without_peer: Traffic::default(),
                    owner,
                    remote: Some(remote),
                    route: self.routes.find(local),
                    traffic,
                    quality,
                }
            })
            .collect();
        // Processes stay for one more sample, for events that arrive late.
        for pid in std::mem::replace(&mut self.ended, ended) {
            self.started.remove(&pid);
            self.owners.forget(pid);
        }
        let hex = |key: AdapterKey| format!("{:016x}", u64::from_be_bytes(key));
        let interfaces: Vec<_> =
            physical_interfaces().into_iter().map(|(key, now)| (hex(key), now)).collect();
        let total = self.interfaces.total(&interfaces);
        // Events arrive up to a second after the interface counters, so a gap
        // between the two is only meaningful when there are no events at all.
        let (complete, metered) = (self.sees_apps(), self.metered.get());
        Reading { total, apps, complete, interfaces, sites, listeners, metered }
    }

    /// Ends the session, which makes Windows hand over the events that it still holds.
    /// Otherwise they can take seconds to arrive. `false` if that did not work out.
    pub fn finish(&mut self) -> bool {
        const LONGEST: Duration = Duration::from_secs(10);
        shutdown();
        let end = Instant::now() + LONGEST;
        while self.sees_apps() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        !self.sees_apps()
    }

    /// Other programs can end the session, and then no more events arrive.
    pub fn sees_apps(&self) -> bool {
        self.session.as_ref().is_ok_and(|open| open.load(Ordering::Relaxed))
    }

    pub fn notice(&self) -> Option<Notice> {
        match self.session {
            Ok(_) if self.sees_apps() => None,
            Err(ERROR_ACCESS_DENIED) => Some(Notice::WindowsNeedsAdmin),
            _ => Some(Notice::WindowsTotalsOnly),
        }
    }
}

/// Ends the event session, which would otherwise outlive the process.
pub fn shutdown() {
    stop_session(std::process::id());
}

fn stop_session(pid: u32) {
    let mut properties = SessionProperties::new();
    let name = session_name(pid);
    // SAFETY: valid name and a correctly sized properties buffer.
    unsafe { ControlTraceW(0, name.as_ptr(), properties.as_mut_ptr(), EVENT_TRACE_CONTROL_STOP) };
}

const SESSION_PREFIX: &str = "Bytewatch-";

/// Each process has its own session, so that the window and `bytewatch run` can
/// measure at the same time.
fn session_name(pid: u32) -> Vec<u16> {
    format!("{SESSION_PREFIX}{pid}\0").encode_utf16().collect()
}

/// Ends sessions whose process crashed. Windows only allows a few.
fn stop_abandoned_sessions() {
    for pid in session_owners() {
        if process(pid).is_none() {
            stop_session(pid);
        }
    }
}

/// Process ids of all Bytewatch sessions.
fn session_owners() -> Vec<u32> {
    const MOST: usize = 64;
    let mut sessions: Vec<_> = (0..MOST).map(|_| SessionProperties::for_query()).collect();
    let pointers: Vec<_> = sessions.iter_mut().map(SessionProperties::as_mut_ptr).collect();
    let mut count = 0;
    // SAFETY: `pointers` lead to `MOST` buffers which say how large they are.
    // Names that do not fit are left out.
    unsafe { QueryAllTracesW(pointers.as_ptr(), MOST as u32, &mut count) };
    sessions.iter().take(count as usize).filter_map(SessionProperties::owner).collect()
}

/// `EVENT_TRACE_PROPERTIES` (120 bytes) followed by room for the session name.
#[repr(C, align(8))]
struct SessionProperties([u8; Self::SIZE]);

impl SessionProperties {
    const HEADER: usize = 120;
    /// `QueryAllTracesW` writes a name and the path of a log file, which both
    /// have up to 1024 characters.
    const NAME: usize = 2048;
    const SIZE: usize = Self::HEADER + 2 * Self::NAME;

    fn new() -> Self {
        const WNODE_FLAG_TRACED_GUID: u32 = 0x0002_0000;
        const REAL_TIME_MODE: u32 = 0x100;
        let mut this = Self([0; Self::SIZE]);
        let mut set = |at: usize, value: u32| this.0[at..at + 4].copy_from_slice(&value.to_ne_bytes());
        set(0, Self::SIZE as u32); // Wnode.BufferSize
        set(40, 1); // Wnode.ClientContext: performance counter clock
        set(44, WNODE_FLAG_TRACED_GUID);
        set(48, 64); // BufferSize in KB
        set(52, 16); // MinimumBuffers
        set(56, 64); // MaximumBuffers
        set(64, REAL_TIME_MODE);
        set(68, 1); // FlushTimer in seconds
        set(116, Self::HEADER as u32); // LoggerNameOffset
        this
    }

    /// Leaves room for the path of a log file, which other sessions have.
    fn for_query() -> Self {
        let mut this = Self::new();
        let at = (Self::HEADER + Self::NAME) as u32;
        this.0[112..116].copy_from_slice(&at.to_ne_bytes()); // LogFileNameOffset
        this
    }

    /// The process that a session of ours belongs to.
    fn owner(&self) -> Option<u32> {
        let (name, _) = text(&self.0[Self::HEADER..][..Self::NAME]);
        name.strip_prefix(SESSION_PREFIX)?.parse().ok()
    }

    fn as_mut_ptr(&mut self) -> *mut c_void {
        self.0.as_mut_ptr().cast()
    }
}

/// `EVENT_TRACE_LOGFILEW`, addressed by field offset.
#[repr(C, align(8))]
struct LogFile([u8; 448]);

fn start_session() -> Result<Arc<AtomicBool>, u32> {
    const ENABLE_PROVIDER: u32 = 1;
    const LEVEL_INFORMATION: u8 = 4;
    const IPV4_AND_IPV6: u64 = 0x10 | 0x20;
    const PROCESSES: u64 = 0x10;
    const INVALID_TRACE: u64 = u64::MAX;
    const REAL_TIME_EVENT_RECORDS: u32 = 0x100 | 0x1000_0000;

    stop_abandoned_sessions();
    shutdown(); // In case that a crashed process had the same id.
    let mut name = session_name(std::process::id());
    let mut session = 0u64;
    let mut properties = SessionProperties::new();
    // SAFETY: valid name, output handle and properties buffer.
    let status = unsafe { StartTraceW(&mut session, name.as_ptr(), properties.as_mut_ptr()) };
    if status != 0 {
        return Err(status);
    }
    let enable = |provider: &Guid, keywords: u64| {
        // SAFETY: `session` was started above and `provider` is a valid GUID.
        unsafe {
            EnableTraceEx2(session, provider, ENABLE_PROVIDER, LEVEL_INFORMATION, keywords, 0, 0, null())
        }
    };
    // Without process events only the names of very short programs are lost.
    enable(&KERNEL_PROCESS, PROCESSES);
    // Without these only the names of sites are missing.
    enable(&DNS_CLIENT, 0);
    let status = enable(&KERNEL_NETWORK, IPV4_AND_IPV6);
    if status != 0 {
        shutdown();
        return Err(status);
    }

    let callback: unsafe extern "system" fn(*const u8) = on_event;
    let mut log = LogFile([0; 448]);
    log.0[8..16].copy_from_slice(&(name.as_mut_ptr() as usize as u64).to_ne_bytes()); // LoggerName
    log.0[28..32].copy_from_slice(&REAL_TIME_EVENT_RECORDS.to_ne_bytes()); // ProcessTraceMode
    log.0[424..432].copy_from_slice(&(callback as usize as u64).to_ne_bytes()); // EventRecordCallback
    // SAFETY: `log` has the documented layout and `name` outlives the call.
    let trace = unsafe { OpenTraceW(log.0.as_mut_ptr().cast()) };
    if trace == INVALID_TRACE {
        let error = std::io::Error::last_os_error().raw_os_error().unwrap_or(-1);
        shutdown();
        return Err(error.cast_unsigned());
    }
    // `ProcessTrace` blocks and calls `on_event` until the session ends.
    let open = Arc::new(AtomicBool::new(true));
    let is_open = Arc::clone(&open);
    std::thread::spawn(move || {
        // SAFETY: `trace` is a valid handle owned by this thread.
        unsafe { ProcessTrace(&trace, 1, null(), null()) };
        open.store(false, Ordering::Relaxed);
    });
    Ok(is_open)
}

/// Receives one `EVENT_RECORD`.
unsafe extern "system" fn on_event(record: *const u8) {
    const PROVIDER: usize = 24;
    const CREATOR: usize = 12;
    const TIME: usize = 16;
    const EVENT_ID: usize = 40;
    const USER_DATA_LENGTH: usize = 86;
    const USER_DATA: usize = 96;
    // SAFETY: the system passes a valid EVENT_RECORD (112 bytes) whose data
    // pointer covers `UserDataLength` bytes during the callback.
    let (provider, id, creator, time, data) = unsafe {
        let provider = record.add(PROVIDER).cast::<Guid>().read_unaligned();
        let id = record.add(EVENT_ID).cast::<u16>().read_unaligned();
        // A "process started" event is written by the process that started it.
        let creator = record.add(CREATOR).cast::<u32>().read_unaligned();
        let time = record.add(TIME).cast::<u64>().read_unaligned();
        let len = record.add(USER_DATA_LENGTH).cast::<u16>().read_unaligned();
        let data = record.add(USER_DATA).cast::<*const u8>().read_unaligned();
        if data.is_null() {
            return;
        }
        (provider, id, creator, time, std::slice::from_raw_parts(data, usize::from(len)))
    };
    if provider == KERNEL_NETWORK {
        if let Some((pid, remote, local, traffic)) = transfer(id, data) {
            let mut events = events();
            let entry = events.traffic.entry((pid, remote)).or_insert((Traffic::default(), local));
            entry.0 += traffic;
            entry.1 = local;
        }
    } else if provider == DNS_CLIENT {
        const FINISHED: u16 = 3008;
        if id == FINISHED
            && let Some((name, addresses)) = finished_lookup(data)
        {
            events().sites.extend(addresses.into_iter().map(|address| (address, name.clone())));
        }
    } else if provider == KERNEL_PROCESS {
        const STARTED: u16 = 1;
        const ENDED: u16 = 2;
        let Some(pid) = u32_at(data, 0) else { return };
        match id {
            STARTED if let Some(path) = image_path(data) => {
                events().started.insert(pid, Process { parent: creator, started: time, path });
            }
            ENDED => events().ended.push(pid),
            _ => {}
        }
    }
}

/// Finds the program path in a "process started" event. The fields before it
/// differ between Windows versions, but the path always starts the same way.
fn image_path(data: &[u8]) -> Option<String> {
    let prefix: Vec<u8> = r"\Device\".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let start = data.windows(prefix.len()).position(|window| window == prefix)?;
    Some(text(&data[start..]).0)
}

/// Text up to the zero that ends it, and how many bytes both take.
fn text(data: &[u8]) -> (String, usize) {
    let units = data.as_chunks::<2>().0.iter().take_while(|unit| **unit != [0, 0]);
    let len = 2 * units.count();
    (String::from_utf16le_lossy(&data[..len]), len + 2)
}

/// Reads the event of a finished DNS lookup: the name, its type (u32), options
/// (u64), an error code (u32), and the answers as text, such as
/// "type:  5 www.example.com;93.184.216.34;".
fn finished_lookup(data: &[u8]) -> Option<(String, Vec<IpAddr>)> {
    const NAME_SERVICES: [u32; 2] = [1, 28]; // IPv4 and IPv6 addresses
    let (name, end) = text(data);
    if !NAME_SERVICES.contains(&u32_at(data, end)?) || u32_at(data, end + 12)? != 0 {
        return None;
    }
    let (answers, _) = text(data.get(end + 16..)?);
    let addresses = answers.split(';').filter_map(|answer| answer.trim().parse::<IpAddr>().ok());
    Some((super::clean_name(&name)?, addresses.map(|address| address.to_canonical()).collect()))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// Reads a "data sent" or "data received" event. The payload starts with the
/// process id, the size, both addresses and both ports. Returns the process, the
/// other end, our own address and the size.
fn transfer(id: u16, data: &[u8]) -> Option<(u32, Remote, IpAddr, Traffic)> {
    let (address_len, received) = match id {
        10 | 42 => (4, false),  // TCP and UDP over IPv4, sent
        11 | 43 => (4, true),   // TCP and UDP over IPv4, received
        26 | 58 => (16, false), // TCP and UDP over IPv6, sent
        27 | 59 => (16, true),  // TCP and UDP over IPv6, received
        _ => return None,
    };
    let (pid, size) = (u32_at(data, 0)?, u64::from(u32_at(data, 4)?));
    let address = |at: usize| -> Option<IpAddr> {
        let bytes = data.get(at..at + address_len)?;
        match bytes.first_chunk::<16>() {
            Some(v6) => Some(Ipv6Addr::from(*v6).to_canonical()),
            None => Some(Ipv4Addr::from(*bytes.first_chunk::<4>()?).into()),
        }
    };
    let (remote, local) = (address(8)?, address(8 + address_len)?);
    let port = data.get(8 + 2 * address_len..)?.first_chunk::<2>()?;
    if remote.is_loopback() || remote == local {
        return None; // Traffic that never leaves this computer.
    }
    let traffic = if received { Traffic { rx: size, tx: 0 } } else { Traffic { rx: 0, tx: size } };
    let protocol = if matches!(id, 10 | 11 | 26 | 27) { Protocol::Tcp } else { Protocol::Udp };
    Some((pid, Remote { address: remote, port: u16::from_be_bytes(*port), protocol }, local, traffic))
}

/// Runs `query` with a handle that allows basic questions about a process.
fn with_process<T>(pid: u32, query: impl FnOnce(*mut c_void) -> Option<T>) -> Option<T> {
    const QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    // SAFETY: no pointers involved; the handle is checked and closed.
    unsafe {
        let process = OpenProcess(QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let process = DropGuard::new(process, |process| _ = CloseHandle(process));
        query(*process)
    }
}

fn process(pid: u32) -> Option<Process> {
    const BASIC_INFORMATION: u32 = 0;
    const PARENT: usize = 5;
    with_process(pid, |process| {
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        // `PROCESS_BASIC_INFORMATION` is six pointer-sized fields.
        let mut basic = [0usize; 6];
        let (mut started, mut unused) = (0u64, [0u64; 3]);
        // SAFETY: every pointer is valid for writes of the size passed along or
        // fixed by the function, and `process` is an open handle.
        unsafe {
            if QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) == 0 {
                return None;
            }
            let size = size_of_val(&basic) as u32;
            let out = basic.as_mut_ptr().cast();
            if NtQueryInformationProcess(process, BASIC_INFORMATION, out, size, null_mut()) != 0 {
                return None;
            }
            let [exited, kernel, user] = &mut unused;
            GetProcessTimes(process, &mut started, exited, kernel, user);
        }
        let path = String::from_utf16_lossy(path.get(..len as usize)?);
        Some(Process { parent: basic[PARENT] as u32, started, path })
    })
}

fn arguments(pid: u32) -> Vec<String> {
    const COMMAND_LINE: u32 = 60;
    let line = with_process(pid, |process| {
        // A `UNICODE_STRING` (length in bytes, capacity, pointer) and its text.
        let mut buffer = vec![0u64; 9 * 1024];
        let size = size_of_val(&buffer[..]) as u32;
        // SAFETY: the buffer is aligned and `size` is its length in bytes.
        let status = unsafe {
            NtQueryInformationProcess(process, COMMAND_LINE, buffer.as_mut_ptr().cast(), size, null_mut())
        };
        let len = (buffer[0] & 0xffff) as usize / 2;
        let text = buffer[2..].iter().flat_map(|word| {
            [*word as u16, (*word >> 16) as u16, (*word >> 32) as u16, (*word >> 48) as u16]
        });
        (status == 0).then(|| text.take(len).collect::<Vec<u16>>())
    });
    split_command_line(&String::from_utf16_lossy(&line.unwrap_or_default()))
}

/// Good enough to find a script name: quotes group words, nothing is escaped.
fn split_command_line(line: &str) -> Vec<String> {
    let mut arguments = Vec::new();
    let (mut current, mut quoted) = (String::new(), false);
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' | '\t' if !quoted => {
                if !current.is_empty() {
                    arguments.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(c),
        }
    }
    arguments.extend(Some(current).filter(|last| !last.is_empty()));
    arguments
}

/// Hardware address, or the interface index for adapters without one.
type AdapterKey = [u8; 8];

/// Counters of the network adapters that are real hardware. Cloud machines can
/// expose one card twice, under the same hardware address; the larger counter
/// covers both.
fn physical_interfaces() -> HashMap<AdapterKey, Traffic> {
    // Offsets inside MIB_IF_TABLE2 and MIB_IF_ROW2.
    const FIRST_ROW: usize = 8;
    const ROW_SIZE: usize = 1352;
    const INDEX: usize = 8;
    const ADDRESS_LENGTH: usize = 1056;
    const ADDRESS: usize = 1060;
    const FLAGS: usize = 1152;
    const IN_OCTETS: usize = 1208;
    const OUT_OCTETS: usize = 1280;
    const HARDWARE: u8 = 1;
    const FILTER: u8 = 2;

    let mut table: *mut u8 = null_mut();
    // SAFETY: on success the system allocates the table, freed below.
    let status = unsafe { GetIfTable2(&mut table) };
    let Some(table) = NonNull::new(table).filter(|_| status == 0) else { return HashMap::new() };
    // SAFETY: the table starts with its row count, followed by that many rows.
    let rows = unsafe {
        let count = table.cast::<u32>().read() as usize;
        std::slice::from_raw_parts(table.add(FIRST_ROW).as_ptr(), count * ROW_SIZE)
    };
    let number = |row: &[u8], at: usize| {
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&row[at..at + 8]);
        u64::from_ne_bytes(bytes)
    };
    let mut found: HashMap<AdapterKey, Traffic> = HashMap::new();
    for row in rows.as_chunks::<ROW_SIZE>().0 {
        // Filter drivers repeat the counters of the adapter below them.
        if row[FLAGS] & (HARDWARE | FILTER) != HARDWARE {
            continue;
        }
        let mut key = AdapterKey::default();
        if row[ADDRESS_LENGTH] == 6 {
            key[..6].copy_from_slice(&row[ADDRESS..ADDRESS + 6]);
        } else {
            key[4..].copy_from_slice(&row[INDEX..INDEX + 4]);
            key[0] = 0xff;
        }
        let now = Traffic { rx: number(row, IN_OCTETS), tx: number(row, OUT_OCTETS) };
        let entry = found.entry(key).or_default();
        *entry = Traffic { rx: entry.rx.max(now.rx), tx: entry.tx.max(now.tx) };
    }
    // SAFETY: allocated by GetIfTable2 and not used afterwards.
    unsafe { FreeMibTable(table.as_ptr()) };
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_know_their_process() {
        let mut session = SessionProperties::new();
        assert_eq!(session.owner(), None);
        for (at, unit) in session_name(4321).iter().enumerate() {
            session.0[SessionProperties::HEADER + 2 * at..][..2].copy_from_slice(&unit.to_ne_bytes());
        }
        assert_eq!(session.owner(), Some(4321));
    }

    fn event(pid: u32, size: u32, remote: &[u8], local: &[u8]) -> Vec<u8> {
        [&pid.to_ne_bytes(), &size.to_ne_bytes(), remote, local, &[1, 187, 200, 0]].concat()
    }

    #[test]
    fn reads_sent_and_received_events() {
        let v4 = event(42, 1500, &[1, 1, 1, 1], &[10, 0, 0, 2]);
        let remote = |address: IpAddr, protocol| Remote { address, port: 443, protocol };
        let tcp = remote([1, 1, 1, 1].into(), Protocol::Tcp);
        assert_eq!(transfer(11, &v4), Some((42, tcp, [10, 0, 0, 2].into(), Traffic { rx: 1500, tx: 0 })));
        let udp = remote([1, 1, 1, 1].into(), Protocol::Udp);
        assert_eq!(transfer(42, &v4), Some((42, udp, [10, 0, 0, 2].into(), Traffic { rx: 0, tx: 1500 })));
        let v6 = event(7, 99, &[0x20; 16], &[0xfe; 16]);
        let udp = remote([0x20; 16].into(), Protocol::Udp);
        assert_eq!(transfer(59, &v6), Some((7, udp, [0xfe; 16].into(), Traffic { rx: 99, tx: 0 })));
        assert_eq!(transfer(12, &v4), None);
        assert_eq!(transfer(11, &v4[..10]), None);
        assert_eq!(transfer(11, &v4[..16]), None);
    }

    #[test]
    fn ignores_loopback_events() {
        assert_eq!(transfer(10, &event(1, 5, &[127, 0, 0, 1], &[127, 0, 0, 1])), None);
        assert_eq!(transfer(10, &event(1, 5, &[10, 0, 0, 2], &[10, 0, 0, 2])), None);
        let mut localhost = [0u8; 16];
        localhost[15] = 1;
        assert_eq!(transfer(26, &event(1, 5, &localhost, &localhost)), None);
    }

    #[test]
    fn finds_the_program_path_at_any_offset() {
        let path = r"\Device\HarddiskVolume3\Windows\System32\curl.exe";
        for before in [28, 41] {
            let mut data = vec![0u8; before];
            data.extend(path.encode_utf16().chain([0, 7]).flat_map(u16::to_le_bytes));
            assert_eq!(image_path(&data).as_deref(), Some(path));
        }
        assert_eq!(image_path(&[0; 64]), None);
    }

    #[test]
    fn reads_finished_lookups() {
        let event = |kind: u32, status: u32| {
            let text = |text: &str| -> Vec<u8> {
                text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
            };
            let mut data = text("www.Example.com");
            data.extend(kind.to_ne_bytes().into_iter().chain([0; 8]).chain(status.to_ne_bytes()));
            data.extend(text("type:  5 cdn.example.net;::ffff:192.0.2.7;2001:db8::1;"));
            data
        };
        let (name, addresses) = finished_lookup(&event(28, 0)).unwrap();
        assert_eq!(name, "www.example.com");
        assert_eq!(addresses, [IpAddr::from([192, 0, 2, 7]), "2001:db8::1".parse().unwrap()]);
        assert_eq!(finished_lookup(&event(12, 0)), None);
        assert_eq!(finished_lookup(&event(1, 9003)), None);
        assert_eq!(finished_lookup(&event(1, 0)[..36]), None);
    }

    #[test]
    fn knows_our_own_process_and_its_parent() {
        let this = process(std::process::id()).unwrap();
        assert!(this.path.contains("bytewatch"));
        assert!(process(this.parent).unwrap().started <= this.started);
        assert_eq!(arguments(std::process::id()), std::env::args().collect::<Vec<_>>());
    }

    #[test]
    fn splits_command_lines() {
        let line = r#""C:\Program Files\nodejs\node.exe"  "C:\x y\npm-cli.js" install"#;
        let expected = [r"C:\Program Files\nodejs\node.exe", r"C:\x y\npm-cli.js", "install"];
        assert_eq!(split_command_line(line), expected);
        assert!(split_command_line("").is_empty());
    }

    #[test]
    fn reads_the_interface_table() {
        physical_interfaces();
    }
}
