//! TCP byte counters from the kernel's socket diagnostics (what `ss` uses).
//! Needs no privileges.

use super::{Inode, SOCK_DGRAM, TCP, open_socket};
use crate::model::{Protocol, Quality, Remote, Traffic};
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::AsRawFd;

unsafe extern "C" {
    fn send(fd: c_int, buffer: *const c_void, len: usize, flags: c_int) -> isize;
    fn recv(fd: c_int, buffer: *mut c_void, len: usize, flags: c_int) -> isize;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TcpSocket {
    pub inode: Inode,
    cookie: u64,
    /// Address and port on this computer.
    pub local: IpAddr,
    pub port: u16,
    pub remote: Remote,
    pub traffic: Traffic,
    /// Seconds.
    latency: f64,
    variation: f64,
    resent: u64,
}

impl TcpSocket {
    pub fn quality(&self) -> Quality {
        Quality::new(self.latency, self.variation, self.resent, self.traffic)
    }
}

/// A socket that waits for connections.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Listening {
    pub inode: Inode,
    pub address: IpAddr,
    pub port: u16,
}

/// Everything the kernel says about TCP at one moment.
#[derive(Debug, Default)]
struct Dump {
    sockets: Vec<TcpSocket>,
    listening: Vec<Listening>,
}

/// Byte counters of the sockets seen in the previous sample.
#[derive(Debug, Default)]
pub struct SocketCounters {
    last: Option<HashMap<u64, (Traffic, u64)>>,
    pub listening: Vec<Listening>,
}

impl SocketCounters {
    /// Bytes per socket since the previous call. After a failed query the old
    /// counters stay, so the next call catches up.
    pub fn sample(&mut self) -> Vec<TcpSocket> {
        let Ok(dump) = tcp_sockets() else { return Vec::new() };
        self.listening = dump.listening;
        self.deltas(&dump.sockets)
    }

    /// The first call only sets the baseline. Sockets that appear later are new,
    /// so all of their bytes count.
    fn deltas(&mut self, sockets: &[TcpSocket]) -> Vec<TcpSocket> {
        let now = sockets.iter().map(|s| (s.cookie, (s.traffic, s.resent))).collect();
        let Some(before) = self.last.replace(now) else { return Vec::new() };
        sockets
            .iter()
            .map(|s| {
                let (traffic, resent) = before.get(&s.cookie).copied().unwrap_or_default();
                TcpSocket {
                    traffic: s.traffic.saturating_sub(traffic),
                    resent: s.resent.saturating_sub(resent),
                    ..*s
                }
            })
            .filter(|socket| !socket.traffic.is_zero())
            .collect()
    }
}

/// Asks the kernel for every TCP socket and its byte counters.
fn tcp_sockets() -> io::Result<Dump> {
    const AF_NETLINK: c_int = 16;
    const SOCK_DIAG: c_int = 4;
    let fd = open_socket(AF_NETLINK, SOCK_DGRAM, SOCK_DIAG)?;
    let mut found = Dump::default();
    let mut buffer = vec![0u8; 64 * 1024];
    for family in [2u8, 10] {
        let request = diag_request(family);
        // SAFETY: the pointer and length describe `request`.
        if unsafe { send(fd.as_raw_fd(), request.as_ptr().cast(), request.len(), 0) } < 0 {
            return Err(io::Error::last_os_error());
        }
        loop {
            // SAFETY: the pointer and length describe `buffer`.
            let len = unsafe { recv(fd.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len(), 0) };
            let len = usize::try_from(len).map_err(|_| io::Error::last_os_error())?;
            if len == 0 || parse_diag(&buffer[..len], &mut found) {
                break;
            }
        }
    }
    Ok(found)
}

/// `nlmsghdr` followed by `inet_diag_req_v2`, asking for `tcp_info`.
fn diag_request(family: u8) -> [u8; 72] {
    const SOCK_DIAG_BY_FAMILY: u16 = 20;
    const REQUEST_AND_DUMP: u16 = 0x301;
    const WITH_TCP_INFO: u8 = 1 << 1;
    let mut request = [0u8; 72];
    request[0..4].copy_from_slice(&72u32.to_ne_bytes());
    request[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    request[6..8].copy_from_slice(&REQUEST_AND_DUMP.to_ne_bytes());
    request[16..19].copy_from_slice(&[family, TCP, WITH_TCP_INFO]);
    request[20..24].copy_from_slice(&u32::MAX.to_ne_bytes()); // Every TCP state.
    request
}

/// Collects sockets from one datagram. Returns true at the end of the dump.
fn parse_diag(mut data: &[u8], found: &mut Dump) -> bool {
    const HEADER: usize = 16;
    const DONE: u16 = 3;
    const ERROR: u16 = 2;
    while let Some(len) = u32_at(data, 0) {
        let len = len as usize;
        let Some(message) = data.get(..len).filter(|_| len >= HEADER) else { return true };
        if matches!(u16_at(message, 4), Some(DONE | ERROR)) {
            return true;
        }
        found.sockets.extend(tcp_socket(&message[HEADER..]));
        found.listening.extend(listening(&message[HEADER..]));
        data = data.get(len.next_multiple_of(4)..).unwrap_or_default();
    }
    false
}

/// Reads `inet_diag_msg` of a socket that waits for connections.
fn listening(message: &[u8]) -> Option<Listening> {
    const LISTEN: u8 = 10;
    if *message.get(1)? != LISTEN {
        return None;
    }
    let port = u16::from_be_bytes([*message.get(4)?, *message.get(5)?]);
    let address = address(message[0], message.get(8..24)?)?;
    let inode = Inode::from(u32_at(message, 68)?);
    (inode != 0).then_some(Listening { inode, address, port })
}

/// Reads `inet_diag_msg` and the `tcp_info` attribute that follows it.
fn tcp_socket(message: &[u8]) -> Option<TcpSocket> {
    const ATTRIBUTES: usize = 72;
    const TCP_INFO: u16 = 2;
    const SEGMENT_SIZE: usize = 16;
    const RTT: usize = 68;
    const RTT_VARIATION: usize = 72;
    const SEGMENTS_RESENT: usize = 100;
    const BYTES_ACKED: usize = 120;
    const BYTES_RECEIVED: usize = 128;
    const BYTES_RESENT: usize = 208;
    if is_loopback(message[0], message.get(8..24)?) || is_loopback(message[0], message.get(24..40)?) {
        return None;
    }
    let remote = Remote {
        address: address(message[0], message.get(24..40)?)?,
        port: u16::from_be_bytes([message[6], message[7]]),
        protocol: Protocol::Tcp,
    };
    let local = address(message[0], message.get(8..24)?)?;
    let port = u16::from_be_bytes([message[4], message[5]]);
    let cookie = u64_at(message, 44)?;
    let inode = Inode::from(u32_at(message, 68)?);
    let mut attributes = message.get(ATTRIBUTES..)?;
    while let (Some(len), Some(kind)) = (u16_at(attributes, 0), u16_at(attributes, 2)) {
        let len = usize::from(len);
        let body = attributes.get(4..len)?;
        if kind == TCP_INFO {
            let traffic = Traffic { rx: u64_at(body, BYTES_RECEIVED)?, tx: u64_at(body, BYTES_ACKED)? };
            let microseconds = |at| Some(f64::from(u32_at(body, at)?) / 1e6);
            let (latency, variation) = (microseconds(RTT)?, microseconds(RTT_VARIATION)?);
            // Kernels before 4.19 only count the segments.
            let resent = u64_at(body, BYTES_RESENT).or_else(|| {
                Some(u64::from(u32_at(body, SEGMENTS_RESENT)?) * u64::from(u32_at(body, SEGMENT_SIZE)?))
            })?;
            return (inode != 0).then_some(TcpSocket {
                inode,
                cookie,
                local,
                port,
                remote,
                traffic,
                latency,
                variation,
                resent,
            });
        }
        attributes = attributes.get(len.next_multiple_of(4)..)?;
    }
    None
}

const AF_INET: u8 = 2;

fn address(family: u8, bytes: &[u8]) -> Option<IpAddr> {
    if family == AF_INET {
        Some(Ipv4Addr::from(*bytes.first_chunk::<4>()?).into())
    } else {
        Some(Ipv6Addr::from(*bytes.first_chunk::<16>()?).to_canonical())
    }
}

fn is_loopback(family: u8, bytes: &[u8]) -> bool {
    address(family, bytes).is_some_and(|address| address.is_loopback())
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_ne_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_loopback() {
        assert!(is_loopback(2, &[127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!is_loopback(2, &[10, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(is_loopback(10, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]));
        assert!(is_loopback(10, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 127, 0, 0, 1]));
    }

    #[test]
    fn new_sockets_count_in_full_after_the_baseline() {
        let remote = Remote { address: Ipv4Addr::LOCALHOST.into(), port: 1, protocol: Protocol::Tcp };
        let socket = |cookie, rx| TcpSocket {
            inode: cookie + 100,
            cookie,
            local: Ipv4Addr::LOCALHOST.into(),
            port: 9,
            remote,
            traffic: Traffic { rx, tx: 0 },
            latency: 0.02,
            variation: 0.001,
            resent: 0,
        };
        let mut counters = SocketCounters::default();
        assert!(counters.deltas(&[socket(1, 500)]).is_empty());
        let deltas = counters.deltas(&[socket(1, 700), socket(2, 90)]);
        assert_eq!(deltas, [socket(1, 200), socket(2, 90)]);
        assert!(counters.deltas(&[socket(2, 90)]).is_empty());
    }

    #[test]
    fn socket_dump_works_without_privileges() {
        let open = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = open.local_addr().unwrap().port();
        let dump = tcp_sockets().expect("the kernel answers socket queries");
        let ours = dump.listening.iter().find(|socket| socket.port == port);
        assert_eq!(ours.map(|socket| socket.address), Some(Ipv4Addr::LOCALHOST.into()));
    }

    #[test]
    fn truncated_messages_do_not_panic() {
        for len in 0..80 {
            assert!(tcp_socket(&vec![2; len.max(1)]).is_none());
            assert!(listening(&vec![10; len]).is_none_or(|_| len >= 72));
            parse_diag(&vec![9; len], &mut Dump::default());
        }
    }
}
