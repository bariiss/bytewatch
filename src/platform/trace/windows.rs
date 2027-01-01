//! Synchronous Windows IP Helper calls, made only on the diagnostic worker.
use super::{Hop, WAIT};
use std::{ffi::c_void, io, net::IpAddr, ptr::null_mut};

type Handle = *mut c_void;

#[repr(C)]
struct Options {
    ttl: u8,
    tos: u8,
    flags: u8,
    length: u8,
    data: *mut u8,
}

#[repr(C)]
struct SockAddr6 {
    family: u16,
    port: u16,
    flow: u32,
    address: [u8; 16],
    scope: u32,
}

#[link(name = "iphlpapi")]
unsafe extern "system" {
    fn IcmpCreateFile() -> Handle;
    fn Icmp6CreateFile() -> Handle;
    fn IcmpCloseHandle(handle: Handle) -> i32;
    fn IcmpSendEcho(
        handle: Handle,
        addr: u32,
        data: *mut u8,
        len: u16,
        opts: *mut Options,
        reply: *mut u8,
        size: u32,
        timeout: u32,
    ) -> u32;
    fn Icmp6SendEcho2(
        handle: Handle,
        event: Handle,
        callback: *mut c_void,
        context: *mut c_void,
        src: *mut SockAddr6,
        dst: *mut SockAddr6,
        data: *mut u8,
        len: u16,
        opts: *mut Options,
        reply: *mut u8,
        size: u32,
        timeout: u32,
    ) -> u32;
}

#[repr(align(8))]
struct Reply([u8; 512]);

pub(super) fn probe(ip: IpAddr, n: u8) -> io::Result<Hop> {
    const IP_REQ_TIMED_OUT: u32 = 11010;
    const IP_TTL_EXPIRED_TRANSIT: u32 = 11013;
    let mut opts = Options { ttl: n, tos: 0, flags: 0, length: 0, data: null_mut() };
    let mut data = *b"Bytewatch";
    let mut reply = Reply([0; 512]);
    let buf = reply.0.as_mut_ptr();
    let size = reply.0.len() as u32;
    let timeout = WAIT.as_millis() as u32;
    // SAFETY: no arguments. A successful open returns an owned ICMP handle.
    let handle = unsafe { if ip.is_ipv6() { Icmp6CreateFile() } else { IcmpCreateFile() } };
    if handle as isize == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: all buffers have the specified sizes and natural alignment.
    // No event or callback, so the OS completes all accesses before return.
    let count = unsafe {
        match ip {
            IpAddr::V4(addr) => IcmpSendEcho(
                handle,
                u32::from_ne_bytes(addr.octets()),
                data.as_mut_ptr(),
                data.len() as u16,
                &mut opts,
                buf,
                size,
                timeout,
            ),
            IpAddr::V6(addr) => {
                let socket = |address| SockAddr6 { family: 23, port: 0, flow: 0, address, scope: 0 };
                Icmp6SendEcho2(
                    handle,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    &mut socket([0; 16]),
                    &mut socket(addr.octets()),
                    data.as_mut_ptr(),
                    data.len() as u16,
                    &mut opts,
                    buf,
                    size,
                    timeout,
                )
            }
        }
    };
    let error = io::Error::last_os_error();
    // SAFETY: this is the only owner, and the synchronous call is complete.
    unsafe { IcmpCloseHandle(handle) };
    let mut hop = Hop { number: n, address: None, ms: None, unreachable: false };
    if count == 0 {
        return match error.raw_os_error() {
            Some(11010 | 11013 | 1460) => Ok(hop),
            _ => Err(error),
        };
    }
    // ICMP_ECHO_REPLY begins with an IPAddr, ICMPV6_ECHO_REPLY with
    // IPV6_ADDRESS_EX (28 bytes). Status and RoundTripTime follow.
    let b = &reply.0;
    let (address, offset) = if ip.is_ipv6() {
        (IpAddr::from(std::array::from_fn::<_, 16, _>(|i| b[8 + i])), 28)
    } else {
        (IpAddr::from([b[0], b[1], b[2], b[3]]), 4)
    };
    let word = |i: usize| u32::from_ne_bytes(std::array::from_fn(|j| b[i + j]));
    let status = word(offset);
    if status != IP_REQ_TIMED_OUT && !address.is_unspecified() {
        hop.address = Some(address);
        hop.ms = Some(f64::from(word(offset + 4)));
        hop.unreachable = status != 0 && status != IP_TTL_EXPIRED_TRANSIT;
    }
    Ok(hop)
}
