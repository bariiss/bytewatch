//! macOS: per-app counters from the NetworkStatistics framework (the one behind
//! `nettop`, no administrator rights needed) and interface totals from `sysctl`.
//!
//! NetworkStatistics is a private framework, so it is loaded at run time. If a
//! future macOS removes it, Bytewatch still shows the total speed.

use super::owners::{Owners, Process};
use super::{Counters, Notice};
use crate::model::{Owner, Protocol, Quality, Reading, Remote, Traffic, Usage};
use std::collections::HashMap;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

type Ref = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDictionaryGetValue(dict: Ref, key: Ref) -> Ref;
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(value: Ref) -> u8;
    fn CFNumberGetValue(number: Ref, kind: isize, out: *mut c_void) -> u8;
    fn CFDataGetTypeID() -> usize;
    fn CFDataGetLength(data: Ref) -> isize;
    fn CFDataGetBytePtr(data: Ref) -> *const u8;
    fn CFStringGetCString(string: Ref, out: *mut c_char, len: isize, encoding: u32) -> u8;
}

unsafe extern "C" {
    static _NSConcreteStackBlock: c_void;
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
    fn dispatch_sync_f(queue: *mut c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    fn proc_pidpath(pid: c_int, buffer: *mut c_void, size: u32) -> c_int;
    fn sysctl(
        name: *mut c_int,
        name_len: u32,
        old: *mut c_void,
        old_len: *mut usize,
        new: *mut c_void,
        new_len: usize,
    ) -> c_int;
    fn if_indextoname(index: u32, name: *mut c_char) -> *mut c_char;
}

/// The C "block" object layout. Blocks here only capture a plain integer, so no
/// copy or dispose helpers are needed: the runtime moves them with `memmove`.
#[repr(C)]
struct Block {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: *const c_void,
    descriptor: *const BlockDescriptor,
    id: u64,
}

#[repr(C)]
struct BlockDescriptor {
    reserved: usize,
    size: usize,
}

static DESCRIPTOR: BlockDescriptor = BlockDescriptor { reserved: 0, size: size_of::<Block>() };

impl Block {
    fn new(invoke: *const c_void, id: u64) -> Self {
        let isa = &raw const _NSConcreteStackBlock;
        Self { isa, flags: 0, reserved: 0, invoke, descriptor: &DESCRIPTOR, id }
    }
}

type CreateFn = unsafe extern "C" fn(Ref, *mut c_void, *const Block) -> *mut c_void;
type ManagerFn = unsafe extern "C" fn(*mut c_void);
type QueryFn = unsafe extern "C" fn(*mut c_void, *const Block);
type DescribeFn = unsafe extern "C" fn(*mut c_void);
type SetBlockFn = unsafe extern "C" fn(*mut c_void, *const Block);

/// Entry points and dictionary keys resolved from the framework.
struct Api {
    create: CreateFn,
    add_all_tcp: ManagerFn,
    add_all_udp: ManagerFn,
    query_all: QueryFn,
    set_counts_block: SetBlockFn,
    set_removed_block: SetBlockFn,
    set_description_block: SetBlockFn,
    describe: DescribeFn,
    key_pid: Ref,
    key_effective_pid: Ref,
    key_process_name: Ref,
    key_rx: Ref,
    key_tx: Ref,
    key_resent: Ref,
    key_latency: Ref,
    key_variation: Ref,
    key_loopback: Ref,
    key_remote: Ref,
    key_provider: Ref,
}

// SAFETY: function pointers and immortal CFString constants, never mutated.
unsafe impl Send for Api {}
// SAFETY: as above.
unsafe impl Sync for Api {}

static API: LazyLock<Option<Api>> = LazyLock::new(Api::load);

impl Api {
    fn load() -> Option<Self> {
        const PATH: &CStr =
            c"/System/Library/PrivateFrameworks/NetworkStatistics.framework/NetworkStatistics";
        const RTLD_NOW: c_int = 2;
        // SAFETY: PATH is NUL-terminated.
        let handle = unsafe { dlopen(PATH.as_ptr(), RTLD_NOW) };
        if handle.is_null() {
            return None;
        }
        let symbol = |name: &CStr| {
            // SAFETY: `handle` is a loaded image and `name` is NUL-terminated.
            let address = unsafe { dlsym(handle, name.as_ptr()) };
            (!address.is_null()).then_some(address)
        };
        let key = |name: &CStr| {
            // SAFETY: these symbols are `const CFStringRef` variables.
            symbol(name).map(|address| unsafe { *address.cast::<Ref>() })
        };
        // SAFETY: the signatures match the framework's functions; `tests` below
        // exercises them against the running system.
        unsafe {
            Some(Self {
                create: std::mem::transmute::<*mut c_void, CreateFn>(symbol(c"NStatManagerCreate")?),
                add_all_tcp: std::mem::transmute::<*mut c_void, ManagerFn>(symbol(c"NStatManagerAddAllTCP")?),
                add_all_udp: std::mem::transmute::<*mut c_void, ManagerFn>(symbol(c"NStatManagerAddAllUDP")?),
                query_all: std::mem::transmute::<*mut c_void, QueryFn>(symbol(
                    c"NStatManagerQueryAllSourcesUpdate",
                )?),
                set_counts_block: std::mem::transmute::<*mut c_void, SetBlockFn>(symbol(
                    c"NStatSourceSetCountsBlock",
                )?),
                set_removed_block: std::mem::transmute::<*mut c_void, SetBlockFn>(symbol(
                    c"NStatSourceSetRemovedBlock",
                )?),
                set_description_block: std::mem::transmute::<*mut c_void, SetBlockFn>(symbol(
                    c"NStatSourceSetDescriptionBlock",
                )?),
                describe: std::mem::transmute::<*mut c_void, DescribeFn>(symbol(
                    c"NStatSourceQueryDescription",
                )?),
                key_pid: key(c"kNStatSrcKeyPID")?,
                key_effective_pid: key(c"kNStatSrcKeyEPID")?,
                key_process_name: key(c"kNStatSrcKeyProcessName")?,
                key_rx: key(c"kNStatSrcKeyRxBytes")?,
                key_tx: key(c"kNStatSrcKeyTxBytes")?,
                key_resent: key(c"kNStatSrcKeyTxReTx")?,
                key_latency: key(c"kNStatSrcKeyAvgRTT")?,
                key_variation: key(c"kNStatSrcKeyVarRTT")?,
                key_loopback: key(c"kNStatSrcKeyInterfaceTypeLoopback")?,
                key_remote: key(c"kNStatSrcKeyRemote")?,
                key_provider: key(c"kNStatSrcKeyProvider")?,
            })
        }
    }
}

/// One open socket ("source" in NetworkStatistics terms).
#[derive(Default)]
struct Source {
    last: Traffic,
    resent: u64,
    /// The socket existed before we started, so its first value is a baseline.
    needs_baseline: bool,
    owner: Option<Arc<Owner>>,
}

/// Address of a shared `Owner`, which stays valid while the entry holds it.
type AppProcess = usize;

#[derive(Default)]
struct State {
    next_id: u64,
    /// Set after the first full query: later sockets are counted from zero.
    primed: bool,
    sources: HashMap<u64, Source>,
    owners: Owners,
    pending: HashMap<(AppProcess, Option<Remote>), Usage>,
    queries_done: u64,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);
static QUERY_DONE: Condvar = Condvar::new();

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

extern "C" fn on_source_added(_: *const Block, source: *mut c_void, _: *mut c_void) {
    let Some(api) = API.as_ref() else { return };
    let id = {
        let mut state = state();
        state.next_id += 1;
        let id = state.next_id;
        let needs_baseline = !state.primed;
        state.sources.insert(id, Source { needs_baseline, ..Source::default() });
        id
    };
    let counts = Block::new(on_counts as *const c_void, id);
    let removed = Block::new(on_source_removed as *const c_void, id);
    let described = Block::new(on_description as *const c_void, id);
    // SAFETY: `source` is alive during this callback, and the framework copies
    // the blocks before returning.
    unsafe {
        (api.set_counts_block)(source, &counts);
        (api.set_removed_block)(source, &removed);
        (api.set_description_block)(source, &described);
        (api.describe)(source);
    }
}

/// The number stored in a block when it was created.
fn id_of(block: *const Block) -> u64 {
    // SAFETY: the runtime passes the block that is being invoked.
    unsafe { (*block).id }
}

extern "C" fn on_source_removed(block: *const Block) {
    state().sources.remove(&id_of(block));
}

/// Arrives right after a socket was opened, while the process and the programs
/// that started it are most likely still running.
extern "C" fn on_description(block: *const Block, properties: Ref) {
    let Some(api) = API.as_ref() else { return };
    if properties.is_null() {
        return;
    }
    let id = id_of(block);
    let mut state = state();
    let owner = state.owners.find(owner_id(api, properties), process, arguments);
    if let Some(source) = state.sources.get_mut(&id).filter(|source| source.owner.is_none()) {
        source.owner = owner;
    }
}

/// System services such as nsurlsessiond transfer data for other apps. The
/// "effective" process is the app that asked for it.
fn owner_id(api: &Api, properties: Ref) -> u32 {
    [api.key_effective_pid, api.key_pid]
        .into_iter()
        .filter_map(|key| u32::try_from(number(properties, key)?).ok())
        .find(|id| *id > 0)
        .unwrap_or(0)
}

extern "C" fn on_counts(block: *const Block, properties: Ref) {
    let Some(api) = API.as_ref() else { return };
    if properties.is_null() {
        return;
    }
    let id = id_of(block);
    let now = Traffic {
        rx: number(properties, api.key_rx).unwrap_or(0).max(0).cast_unsigned(),
        tx: number(properties, api.key_tx).unwrap_or(0).max(0).cast_unsigned(),
    };
    let mut state = state();
    let Some(source) = state.sources.get_mut(&id) else { return };
    let resent = number(properties, api.key_resent).unwrap_or(0).max(0).cast_unsigned();
    let delta = now.saturating_sub(source.last);
    // Both are in seconds, and zero for anything but TCP.
    let latency = decimal(properties, api.key_latency).unwrap_or(0.0);
    let variation = decimal(properties, api.key_variation).unwrap_or(0.0);
    let quality = Quality::new(latency, variation, resent.saturating_sub(source.resent), delta);
    source.last = now;
    source.resent = resent;
    if std::mem::take(&mut source.needs_baseline) || delta.is_zero() {
        return;
    }
    if number(properties, api.key_loopback).is_some_and(|v| v != 0) {
        return;
    }

    let owner = match &source.owner {
        Some(owner) => Arc::clone(owner),
        None => {
            let id = owner_id(api, properties);
            let owner = state.owners.find(id, process, arguments).unwrap_or_else(|| {
                let name = string(properties, api.key_process_name).unwrap_or_else(|| format!("PID {id}"));
                Arc::new(Owner::from(name.replace(char::is_control, "\u{fffd}").as_str()))
            });
            if let Some(source) = state.sources.get_mut(&id_of(block)) {
                source.owner = Some(Arc::clone(&owner));
            }
            owner
        }
    };
    let remote = remote(api, properties);
    let usage = state.pending.entry((Arc::as_ptr(&owner).addr(), remote)).or_insert_with(|| Usage {
        owner,
        remote,
        ..Usage::default()
    });
    usage.traffic += delta;
    usage.quality += quality;
}

extern "C" fn on_query_done(_: *const Block) {
    let mut state = state();
    state.primed = true;
    state.queries_done += 1;
    QUERY_DONE.notify_all();
}

fn decimal(dict: Ref, key: Ref) -> Option<f64> {
    const FLOAT64: isize = 6;
    // SAFETY: as in `number`.
    unsafe {
        let value = CFDictionaryGetValue(dict, key);
        if value.is_null() || CFGetTypeID(value) != CFNumberGetTypeID() {
            return None;
        }
        let mut out = 0f64;
        (CFNumberGetValue(value, FLOAT64, (&raw mut out).cast()) != 0).then_some(out)
    }
}

fn number(dict: Ref, key: Ref) -> Option<i64> {
    const SINT64: isize = 4;
    // SAFETY: `dict` is a valid CFDictionary for the duration of the callback,
    // and the value's type is checked before it is read.
    unsafe {
        let value = CFDictionaryGetValue(dict, key);
        if value.is_null() {
            return None;
        }
        let kind = CFGetTypeID(value);
        if kind == CFBooleanGetTypeID() {
            return Some(i64::from(CFBooleanGetValue(value)));
        }
        if kind != CFNumberGetTypeID() {
            return None;
        }
        let mut out = 0i64;
        (CFNumberGetValue(value, SINT64, (&raw mut out).cast()) != 0).then_some(out)
    }
}

fn string(dict: Ref, key: Ref) -> Option<String> {
    const UTF8: u32 = 0x0800_0100;
    let mut buffer = [0u8; 256];
    // SAFETY: as in `number`; the buffer length is passed along and the result
    // is NUL-terminated on success.
    unsafe {
        let value = CFDictionaryGetValue(dict, key);
        if value.is_null() || CFGetTypeID(value) != CFStringGetTypeID() {
            return None;
        }
        if CFStringGetCString(value, buffer.as_mut_ptr().cast(), buffer.len() as isize, UTF8) == 0 {
            return None;
        }
    }
    let text = CStr::from_bytes_until_nul(&buffer).ok()?.to_str().ok()?;
    (!text.is_empty()).then(|| text.to_owned())
}

/// The other end of a socket. Unconnected UDP sockets have none.
fn remote(api: &Api, properties: Ref) -> Option<Remote> {
    // SAFETY: `properties` is a valid CFDictionary for the duration of the
    // callback, and the value's type is checked before it is read.
    let socket_address = unsafe {
        let data = CFDictionaryGetValue(properties, api.key_remote);
        if data.is_null() || CFGetTypeID(data) != CFDataGetTypeID() {
            return None;
        }
        std::slice::from_raw_parts(CFDataGetBytePtr(data), usize::try_from(CFDataGetLength(data)).ok()?)
    };
    let tcp = string(properties, api.key_provider).is_some_and(|provider| provider.starts_with("TCP"));
    parse_address(socket_address, if tcp { Protocol::Tcp } else { Protocol::Udp })
}

/// Reads a `sockaddr_in` or `sockaddr_in6`.
fn parse_address(data: &[u8], protocol: Protocol) -> Option<Remote> {
    const AF_INET: u8 = 2;
    const AF_INET6: u8 = 30;
    let address = match *data.get(1)? {
        AF_INET => Ipv4Addr::from(read::<4>(data, 4)?).into(),
        AF_INET6 => Ipv6Addr::from(read::<16>(data, 8)?).to_canonical(),
        _ => return None,
    };
    let port = u16::from_be_bytes(read(data, 2)?);
    (port != 0 && !address.is_unspecified()).then_some(Remote { address, port, protocol })
}

/// Reads `struct kinfo_proc`, which is available for every process.
fn process(pid: u32) -> Option<Process> {
    const CTL_KERN: c_int = 1;
    const KERN_PROC: c_int = 14;
    const KERN_PROC_PID: c_int = 1;
    const PARENT: usize = 560;
    let mut info = [0u8; 648];
    let id = c_int::try_from(pid).ok()?;
    if read_sysctl(&mut [CTL_KERN, KERN_PROC, KERN_PROC_PID, id], &mut info)? != info.len() {
        return None;
    }
    let seconds = u64::from_ne_bytes(read(&info, 0)?);
    let microseconds = u64::from(u32::from_ne_bytes(read(&info, 8)?));

    let mut buffer = [0u8; 4096];
    // SAFETY: the kernel writes at most `buffer.len()` bytes.
    let len = unsafe { proc_pidpath(id, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let path = buffer.get(..usize::try_from(len).ok()?).filter(|path| !path.is_empty())?;
    Some(Process {
        parent: u32::from_ne_bytes(read(&info, PARENT)?),
        started: seconds * 1_000_000 + microseconds,
        path: String::from_utf8_lossy(path).into_owned(),
    })
}

/// Command line of one of the user's own processes.
fn arguments(pid: u32) -> Vec<String> {
    const CTL_KERN: c_int = 1;
    const KERN_PROCARGS2: c_int = 49;
    let mut buffer = vec![0u8; 1 << 20]; // The system's limit for arguments.
    let Ok(id) = c_int::try_from(pid) else { return Vec::new() };
    let len = read_sysctl(&mut [CTL_KERN, KERN_PROCARGS2, id], &mut buffer).unwrap_or(0);
    parse_arguments(&buffer[..len])
}

/// The data holds the argument count, the program's path, padding, the
/// arguments, and then the environment, which is none of our business.
fn parse_arguments(data: &[u8]) -> Vec<String> {
    let count = read(data, 0).map_or(0, u32::from_ne_bytes) as usize;
    let rest = data.get(4..).unwrap_or_default();
    let path_end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
    let padding = rest[path_end..].iter().take_while(|b| **b == 0).count();
    rest[path_end + padding..]
        .split(|b| *b == 0)
        .take(count)
        .map(|argument| String::from_utf8_lossy(argument).into_owned())
        .collect()
}

fn read_sysctl(name: &mut [c_int], out: &mut [u8]) -> Option<usize> {
    let mut len = out.len();
    // SAFETY: both pointers come with their lengths; nothing is written back.
    let status = unsafe {
        let count = name.len() as u32;
        sysctl(name.as_mut_ptr(), count, out.as_mut_ptr().cast(), &mut len, null_mut(), 0)
    };
    (status == 0).then_some(len)
}

/// The framework object and the queue all calls into it must run on.
struct Manager {
    api: &'static Api,
    queue: *mut c_void,
    manager: *mut c_void,
}

impl Manager {
    fn start() -> Option<Self> {
        let api = API.as_ref()?;
        let on_added = Block::new(on_source_added as *const c_void, 0);
        // SAFETY: valid label; the framework copies the block and keeps the queue.
        let (queue, manager) = unsafe {
            let queue = dispatch_queue_create(c"bytewatch.netstat".as_ptr(), null());
            (queue, (api.create)(null(), queue, &on_added))
        };
        if manager.is_null() {
            return None;
        }
        let this = Self { api, queue, manager };
        this.on_queue(|m| {
            // SAFETY: running on the manager's queue.
            unsafe {
                (m.api.add_all_tcp)(m.manager);
                (m.api.add_all_udp)(m.manager);
            }
        });
        this.refresh();
        Some(this)
    }

    fn on_queue(&self, work: fn(&Self)) {
        struct Call<'a>(&'a Manager, fn(&Manager));
        extern "C" fn run(context: *mut c_void) {
            // SAFETY: `context` is the `Call` below, alive until the sync call returns.
            let call = unsafe { &*context.cast::<Call<'_>>() };
            (call.1)(call.0);
        }
        let mut call = Call(self, work);
        // SAFETY: `dispatch_sync_f` returns only after `run` has finished.
        unsafe { dispatch_sync_f(self.queue, (&raw mut call).cast(), run) };
    }

    /// Asks for fresh counters of every socket and waits for the answers.
    fn refresh(&self) {
        let before = state().queries_done;
        self.on_queue(|m| {
            let done = Block::new(on_query_done as *const c_void, 0);
            // SAFETY: running on the manager's queue; the block is copied.
            unsafe { (m.api.query_all)(m.manager, &done) };
        });
        // A late answer is not lost: it is simply counted in the next sample.
        drop(
            QUERY_DONE
                .wait_timeout_while(state(), Duration::from_millis(500), |s| s.queries_done == before)
                .unwrap_or_else(PoisonError::into_inner),
        );
    }
}

pub struct Collector {
    manager: Option<Manager>,
    interfaces: Counters<String>,
    samples: u32,
}

impl Collector {
    pub fn new() -> Self {
        let mut this = Self { manager: Manager::start(), interfaces: Counters::new(), samples: 0 };
        this.interface_total();
        this
    }

    pub fn sample(&mut self) -> Reading {
        let mut apps = Vec::new();
        if let Some(manager) = &self.manager {
            manager.refresh();
            let mut state = state();
            apps.extend(state.pending.drain().map(|(_, usage)| usage));
            self.samples += 1;
            if self.samples.is_multiple_of(60) {
                state.owners.forget_ended(process);
            }
        }
        Reading { total: self.interface_total(), apps, complete: self.manager.is_some() }
    }

    pub fn sees_apps(&self) -> bool {
        self.manager.is_some()
    }

    pub fn notice(&self) -> Option<Notice> {
        self.manager.is_none().then_some(Notice {
            text: "This version of macOS does not expose per-app traffic. Showing totals only.",
            action: None,
        })
    }

    fn interface_total(&mut self) -> Traffic {
        let mut total = Traffic::default();
        for (name, now) in physical_interfaces() {
            total += self.interfaces.delta(name, now);
        }
        total
    }
}

/// Counters of Ethernet, Wi-Fi and cellular interfaces. Tunnels and bridges are
/// left out because their traffic also crosses a physical interface.
fn physical_interfaces() -> Vec<(String, Traffic)> {
    const CTL_NET: c_int = 4;
    const PF_ROUTE: c_int = 17;
    const NET_RT_IFLIST2: c_int = 6;
    const RTM_IFINFO2: u8 = 0x12;
    // Offsets inside `struct if_msghdr2`, whose `if_data64` starts at 32.
    const INDEX: usize = 12;
    const RX_BYTES: usize = 32 + 64;
    const TX_BYTES: usize = 32 + 72;

    let mut mib = [CTL_NET, PF_ROUTE, 0, 0, NET_RT_IFLIST2, 0];
    let mut len = 0usize;
    // SAFETY: a null buffer asks the kernel for the needed size.
    if unsafe { sysctl(mib.as_mut_ptr(), 6, null_mut(), &mut len, null_mut(), 0) } != 0 {
        return Vec::new();
    }
    let mut buffer = vec![0u8; len + 4096];
    len = buffer.len();
    // SAFETY: the kernel writes at most `len` bytes and updates `len`.
    if unsafe { sysctl(mib.as_mut_ptr(), 6, buffer.as_mut_ptr().cast(), &mut len, null_mut(), 0) } != 0 {
        return Vec::new();
    }

    let mut found = Vec::new();
    let mut rest = &buffer[..len.min(buffer.len())];
    while let Some(size) = read::<2>(rest, 0).map(u16::from_ne_bytes) {
        let Some((message, tail)) = rest.split_at_checked(usize::from(size)).filter(|_| size >= 4) else {
            break;
        };
        rest = tail;
        if message[3] != RTM_IFINFO2 {
            continue;
        }
        let (Some(index), Some(rx), Some(tx)) =
            (read::<2>(message, INDEX), read::<8>(message, RX_BYTES), read::<8>(message, TX_BYTES))
        else {
            continue;
        };
        if let Some(name) = interface_name(u32::from(u16::from_ne_bytes(index)))
            && (name.starts_with("en") || name.starts_with("pdp_ip"))
        {
            found.push((name, Traffic { rx: u64::from_ne_bytes(rx), tx: u64::from_ne_bytes(tx) }));
        }
    }
    found
}

fn read<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at + N)?.try_into().ok()
}

fn interface_name(index: u32) -> Option<String> {
    let mut buffer = [0u8; 16];
    // SAFETY: the buffer has IF_NAMESIZE (16) bytes.
    if unsafe { if_indextoname(index, buffer.as_mut_ptr().cast()) }.is_null() {
        return None;
    }
    Some(CStr::from_bytes_until_nul(&buffer).ok()?.to_str().ok()?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framework_symbols_are_available() {
        assert!(Api::load().is_some());
    }

    #[test]
    fn lists_a_physical_interface() {
        assert!(physical_interfaces().iter().any(|(name, _)| name.starts_with("en")));
    }

    #[test]
    fn knows_our_own_process_and_its_parent() {
        let this = process(std::process::id()).unwrap();
        assert!(this.path.contains("bytewatch"));
        assert_eq!(this.parent, std::os::unix::process::parent_id());
        assert!(process(this.parent).unwrap().started <= this.started);
        assert_eq!(arguments(std::process::id()), std::env::args().collect::<Vec<_>>());
    }

    #[test]
    fn reads_socket_addresses() {
        let v4 = [16, 2, 0x01, 0xbb, 1, 2, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0];
        let remote = parse_address(&v4, Protocol::Tcp).unwrap();
        assert_eq!(remote.to_string(), "1.2.3.4:443 TCP");
        let mut v6 = [0u8; 28];
        v6[..4].copy_from_slice(&[28, 30, 0, 53]);
        assert_eq!(parse_address(&v6, Protocol::Udp), None);
        v6[23] = 1;
        assert_eq!(parse_address(&v6, Protocol::Udp).unwrap().port, 53);
        assert_eq!(parse_address(&v6[..9], Protocol::Udp), None);
    }

    #[test]
    fn arguments_never_include_the_environment() {
        let data = [&2u32.to_ne_bytes()[..], b"/bin/sh\0\0\0\0sh\0a b\0SECRET=1\0"].concat();
        assert_eq!(parse_arguments(&data), ["sh", "a b"]);
        assert!(parse_arguments(&data[..3]).is_empty());
        assert!(parse_arguments(&[]).is_empty());
    }
}
