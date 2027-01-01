//! ICMP datagrams only. The kernel enforces the user's ping permissions.
use super::{Hop, WAIT};
use std::ffi::{c_int, c_void};
use std::{
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn setsockopt(fd: c_int, level: c_int, option: c_int, value: *const c_void, len: u32) -> c_int;
}

fn option(sock: &UdpSocket, level: i32, key: i32, value: i32) -> io::Result<()> {
    // SAFETY: the descriptor and integer option are valid for this call.
    let err = unsafe {
        setsockopt(sock.as_raw_fd(), level, key, (&raw const value).cast(), size_of::<i32>() as u32)
    };
    if err < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn open(v6: bool, n: u8) -> io::Result<UdpSocket> {
    #[cfg(target_os = "macos")]
    let (inet6, hops) = (30, 4);
    #[cfg(target_os = "linux")]
    let (inet6, hops) = (10, 16);
    let (domain, protocol) = if v6 { (inet6, 58) } else { (2, 1) };
    // SAFETY: socket returns a new descriptor on success. SOCK_DGRAM is 2.
    let fd = unsafe { socket(domain, 2, protocol) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: fd is a newly acquired, uniquely owned datagram socket.
    let sock = UdpSocket::from(unsafe { OwnedFd::from_raw_fd(fd) });
    if v6 {
        option(&sock, 41, hops, i32::from(n))?;
    } else {
        sock.set_ttl(n.into())?;
    }
    #[cfg(target_os = "linux")]
    if v6 {
        option(&sock, 41, 25, 1)?;
    } else {
        option(&sock, 0, 11, 1)?;
    }
    Ok(sock)
}

fn echo(v6: bool, n: u8) -> [u8; 16] {
    let mut b = [0; 16];
    b[0] = if v6 { 128 } else { 8 };
    b[4..6].copy_from_slice(&(std::process::id() as u16).to_be_bytes());
    b[7] = n;
    b[8..].copy_from_slice(b"Bytewtch");
    if !v6 {
        let mut sum: u32 = b.as_chunks::<2>().0.iter().map(|&p| u32::from(u16::from_be_bytes(p))).sum();
        while sum > 65535 {
            sum = (sum >> 16) + (sum & 65535);
        }
        b[2..4].copy_from_slice(&(!(sum as u16)).to_be_bytes());
    }
    b
}

fn icmp(data: &[u8], target: IpAddr, from: IpAddr, request: &[u8]) -> Option<bool> {
    let v6 = target.is_ipv6();
    let body = if !v6 && data.first()? >> 4 == 4 {
        let offset = usize::from(data[0] & 15) * 4;
        if offset < 20 {
            return None;
        }
        data.get(offset..)?
    } else {
        data
    };
    let kind = *body.first()?;
    if kind == if v6 { 129 } else { 0 } {
        return (from == target && body.get(1) == Some(&0) && body.get(6..16)? == request.get(6..16)?)
            .then_some(false);
    }
    if !matches!((v6, kind), (false, 11 | 3) | (true, 3 | 1)) {
        return None;
    }
    let quote = body.get(8..)?;
    let offset = match target {
        IpAddr::V4(ip)
            if quote.get(16..20)? == ip.octets()
                && quote[9] == 1
                && quote[0] >> 4 == 4
                && quote[0] & 15 >= 5 =>
        {
            usize::from(quote[0] & 15) * 4
        }
        IpAddr::V6(ip) if quote.get(24..40)? == ip.octets() && quote[6] == 58 && quote[0] >> 4 == 6 => 40,
        _ => return None,
    };
    let original = quote.get(offset..)?;
    if original.first() != request.first() || original.get(4..8)? != request.get(4..8)? {
        return None;
    }
    Some(if v6 { kind == 1 } else { kind == 3 })
}

pub(super) fn probe(ip: IpAddr, n: u8) -> io::Result<Hop> {
    let sock = open(ip.is_ipv6(), n)?;
    let request = echo(ip.is_ipv6(), n);
    let start = Instant::now();
    sock.send_to(&request, SocketAddr::new(ip, 0))?;
    let mut hop = Hop { number: n, address: None, ms: None, unreachable: false };
    let mut buf = [0u8; 2048];
    while start.elapsed() < WAIT {
        sock.set_read_timeout(Some(WAIT.saturating_sub(start.elapsed()).max(Duration::from_millis(1))))?;
        match sock.recv_from(&mut buf) {
            Ok((count, from)) => {
                if let Some(unreachable) = icmp(&buf[..count], ip, from.ip(), &request) {
                    hop.unreachable = unreachable;
                    hop.address = Some(from.ip());
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => break,
            Err(e) => {
                #[cfg(target_os = "linux")]
                if let Some((addr, unreachable)) = error_queue(&sock, ip.is_ipv6()) {
                    hop.address = Some(addr);
                    hop.unreachable = unreachable;
                    break;
                }
                return Err(e);
            }
        }
    }
    if hop.address.is_some() {
        hop.ms = Some(start.elapsed().as_secs_f64() * 1000.);
    }
    Ok(hop)
}

/// Linux returns the reporting router in SO_EE_OFFENDER, from the error
/// queue of this one-request socket. No raw receive socket is needed.
#[cfg(target_os = "linux")]
fn error_queue(sock: &UdpSocket, v6: bool) -> Option<(IpAddr, bool)> {
    #[repr(C)]
    struct Message {
        name: *mut c_void,
        name_len: u32,
        vector: *mut c_void,
        count: usize,
        control: *mut c_void,
        space: usize,
        flags: i32,
    }
    unsafe extern "C" {
        fn recvmsg(fd: i32, msg: *mut Message, flags: i32) -> isize;
    }
    #[repr(align(8))]
    struct Buffer([u8; 256]);
    let mut data = Buffer([0; 256]);
    let mut msg = Message {
        name: std::ptr::null_mut(),
        name_len: 0,
        vector: std::ptr::null_mut(),
        count: 0,
        control: data.0.as_mut_ptr().cast(),
        space: data.0.len(),
        flags: 0,
    };
    // SAFETY: msghdr points to an aligned, writable control area of the stated
    // size. No source or payload storage is requested. MSG_ERRQUEUE | MSG_DONTWAIT.
    if unsafe { recvmsg(sock.as_raw_fd(), &mut msg, 0x2000 | 0x40) } < 0 {
        return None;
    }
    let data = data.0.get(..msg.space)?;
    let len = usize::from_ne_bytes(data.get(..size_of::<usize>())?.try_into().ok()?);
    let data = data.get(size_of::<usize>()..len)?;
    let int = |i| Some(i32::from_ne_bytes(data.get(i..i + 4)?.try_into().ok()?));
    let (level, kind, origin, timeout, family) = if v6 { (41, 25, 3, 3, 10) } else { (0, 11, 2, 11, 2) };
    if int(0)? != level || int(4)? != kind || *data.get(12)? != origin {
        return None;
    }
    let offender = data.get(24..)?;
    if u16::from_ne_bytes(offender.get(..2)?.try_into().ok()?) != family {
        return None;
    }
    let addr = if v6 {
        IpAddr::from(<[u8; 16]>::try_from(offender.get(8..24)?).ok()?)
    } else {
        IpAddr::from(<[u8; 4]>::try_from(offender.get(4..8)?).ok()?)
    };
    Some((addr, data[13] != timeout))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ipv6_hop_and_unreachable_match_the_embedded_sequence() {
        let ip = "2001:db8::a".parse::<std::net::Ipv6Addr>().unwrap();
        let from = "2001:db8::b".parse().unwrap();
        let req = echo(true, 7);
        let mut packet = [0; 56];
        packet[0] = 3;
        packet[8] = 0x60;
        packet[14] = 58;
        packet[32..48].copy_from_slice(&ip.octets());
        packet[48..].copy_from_slice(&req[..8]);
        assert_eq!(icmp(&packet, ip.into(), from, &req), Some(false));
        packet[0] = 1;
        assert_eq!(icmp(&packet, ip.into(), from, &req), Some(true));
        assert_eq!(icmp(&packet, ip.into(), from, &echo(true, 8)), None);
        for i in 0..packet.len() {
            assert!(icmp(&packet[..i], ip.into(), from, &req).is_none());
        }
    }

    #[test]
    fn trace_matches_the_quoted_probe_only() {
        let ip = IpAddr::from([192, 0, 2, 1]);
        let router = IpAddr::from([192, 0, 2, 2]);
        let req = echo(false, 3);
        let mut response = [0; 56];
        response[0] = 0x45;
        response[20] = 11;
        response[28] = 0x45;
        response[37] = 1;
        response[44..48].copy_from_slice(&[192, 0, 2, 1]);
        response[48..].copy_from_slice(&req[..8]);
        assert_eq!(icmp(&response, ip, router, &req), Some(false));
        assert_eq!(icmp(&response, router, ip, &req), None);
        assert_eq!(icmp(&response, ip, router, &echo(false, 4)), None);
        for size in 0..response.len() {
            assert!(icmp(&response[..size], ip, router, &req).is_none());
        }
    }
}
