//! Watches DNS lookups to learn the names of sites. Needs `CAP_NET_RAW`.
//!
//! The ring in `packets` keeps only headers. Lookups are rare, so they get a
//! plain socket of their own, and the kernel filters out everything else.

use super::{SOCK_DGRAM, open_socket};
use crate::collect::dns::{Packet, Questions};
use std::ffi::{c_int, c_void};
use std::io;
use std::net::IpAddr;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Arc, Mutex, PoisonError};

unsafe extern "C" {
    fn setsockopt(fd: c_int, level: c_int, name: c_int, value: *const c_void, len: u32) -> c_int;
    fn recv(fd: c_int, buffer: *mut c_void, len: usize, flags: c_int) -> isize;
}

/// One step of a packet filter: what to do, how far to jump, and a value.
#[repr(C)]
struct Step(u16, u8, u8, u32);

/// `struct sock_fprog`
#[repr(C)]
struct Program {
    len: u16,
    steps: *const Step,
}

/// Lets UDP packets from and to port 53 through. The data starts with the IP
/// header.
const FILTER: [Step; 21] = {
    const BYTE: u16 = 0x30; // Load the byte at a position
    const HALF: u16 = 0x28; // Load two bytes
    const HALF_AFTER_HEADER: u16 = 0x48;
    const HEADER_LENGTH: u16 = 0xb1; // Of an IPv4 packet
    const SHIFT_RIGHT: u16 = 0x74;
    const IF_EQUAL: u16 = 0x15;
    const IF_ANY_BIT: u16 = 0x45;
    const RETURN: u16 = 0x06;
    [
        Step(BYTE, 0, 0, 0),
        Step(SHIFT_RIGHT, 0, 0, 4),
        Step(IF_EQUAL, 0, 9, 4), // Not IPv4: go to 12.
        Step(BYTE, 0, 0, 9),
        Step(IF_EQUAL, 0, 15, 17), // Not UDP: go to 20.
        Step(HALF, 0, 0, 6),
        Step(IF_ANY_BIT, 13, 0, 0x1fff), // A later fragment: go to 20.
        Step(HEADER_LENGTH, 0, 0, 0),
        Step(HALF_AFTER_HEADER, 0, 0, 0),
        Step(IF_EQUAL, 9, 0, 53), // Go to 19.
        Step(HALF_AFTER_HEADER, 0, 0, 2),
        Step(IF_EQUAL, 7, 8, 53),
        Step(IF_EQUAL, 0, 7, 6), // Not IPv6 either: go to 20.
        Step(BYTE, 0, 0, 6),
        Step(IF_EQUAL, 0, 5, 17),
        Step(HALF, 0, 0, 40),
        Step(IF_EQUAL, 2, 0, 53),
        Step(HALF, 0, 0, 42),
        Step(IF_EQUAL, 0, 1, 53),
        Step(RETURN, 0, 0, 0xffff), // Keep the packet.
        Step(RETURN, 0, 0, 0),
    ]
};

type Sites = Vec<(IpAddr, String)>;

pub struct Lookups(Arc<Mutex<Sites>>);

impl Lookups {
    pub fn start() -> io::Result<Self> {
        let socket = open()?;
        let sites = Arc::new(Mutex::new(Sites::new()));
        let found = Arc::clone(&sites);
        std::thread::Builder::new().name("lookups".into()).spawn(move || listen(&socket, &found))?;
        Ok(Self(sites))
    }

    /// Names found since the previous call.
    pub fn take(&self) -> Sites {
        std::mem::take(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn open() -> io::Result<OwnedFd> {
    const AF_PACKET: c_int = 17;
    const ETH_P_ALL: u16 = 3;
    const SOL_SOCKET: c_int = 1;
    const SO_ATTACH_FILTER: c_int = 26;
    let socket = open_socket(AF_PACKET, SOCK_DGRAM, c_int::from(ETH_P_ALL.to_be()))?;
    let program = Program { len: FILTER.len() as u16, steps: FILTER.as_ptr() };
    let size = size_of::<Program>() as u32;
    // SAFETY: the kernel copies the program, which has the stated length.
    let status = unsafe {
        setsockopt(socket.as_raw_fd(), SOL_SOCKET, SO_ATTACH_FILTER, (&raw const program).cast(), size)
    };
    if status == 0 { Ok(socket) } else { Err(io::Error::last_os_error()) }
}

fn listen(socket: &OwnedFd, sites: &Mutex<Sites>) {
    /// Nobody may have asked for the names in a while.
    const MOST: usize = 10_000;
    let mut questions = Questions::default();
    let mut buffer = [0u8; 4096];
    loop {
        // SAFETY: the kernel writes at most `buffer.len()` bytes.
        let len = unsafe { recv(socket.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len(), 0) };
        let Ok(len) = usize::try_from(len) else {
            // For example an interface went down.
            std::thread::sleep(std::time::Duration::from_millis(100));
            continue;
        };
        let packet = Packet::read(&buffer[..len.min(buffer.len())]);
        if let Some((name, addresses)) = packet.and_then(|packet| questions.follow(&packet)) {
            let mut sites = sites.lock().unwrap_or_else(PoisonError::into_inner);
            if sites.len() < MOST {
                sites.extend(addresses.into_iter().map(|address| (address, name.clone())));
            }
        }
    }
}
