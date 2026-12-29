//! Round-trip times and repeated bytes that Windows records per TCP connection
//! (what `netstat` and Resource Monitor build on). Needs administrator rights.

use crate::model::{Protocol, Remote};
use std::collections::HashMap;
use std::ffi::c_void;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::ptr::null_mut;

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;
const PATH: u32 = 3;

type SetStats = unsafe extern "system" fn(*const u8, u32, *const u8, u32, u32, u32) -> u32;
type GetStats =
    unsafe extern "system" fn(*const u8, u32, *mut u8, u32, u32, *mut u8, u32, u32, *mut u8, u32, u32) -> u32;

#[link(name = "iphlpapi")]
unsafe extern "system" {
    fn GetExtendedTcpTable(
        table: *mut c_void,
        size: *mut u32,
        sorted: i32,
        family: u32,
        class: u32,
        reserved: u32,
    ) -> u32;
    fn SetPerTcpConnectionEStats(row: *const u8, kind: u32, rw: *const u8, v: u32, len: u32, at: u32) -> u32;
    fn SetPerTcp6ConnectionEStats(row: *const u8, kind: u32, rw: *const u8, v: u32, len: u32, at: u32)
    -> u32;
    fn GetPerTcpConnectionEStats(
        row: *const u8,
        kind: u32,
        rw: *mut u8,
        rw_version: u32,
        rw_len: u32,
        fixed: *mut u8,
        fixed_version: u32,
        fixed_len: u32,
        values: *mut u8,
        values_version: u32,
        values_len: u32,
    ) -> u32;
    fn GetPerTcp6ConnectionEStats(
        row: *const u8,
        kind: u32,
        rw: *mut u8,
        rw_version: u32,
        rw_len: u32,
        fixed: *mut u8,
        fixed_version: u32,
        fixed_len: u32,
        values: *mut u8,
        values_version: u32,
        values_len: u32,
    ) -> u32;
}

/// Quality of the connections between one process and one remote address.
#[derive(Clone, Copy, Debug, Default)]
pub struct Path {
    /// In seconds. Zero when nothing was measured yet.
    pub latency: f64,
    pub variation: f64,
    /// Bytes sent again since the previous call.
    pub resent: u64,
}

/// `MIB_TCPROW` or `MIB_TCP6ROW`, which identify a connection.
type Row = [u32; 13];

#[derive(Debug, Default)]
pub struct Paths {
    /// Total of repeated bytes per connection. Being listed also means that the
    /// recording was switched on.
    known: HashMap<Row, u64>,
}

impl Paths {
    pub fn sample(&mut self) -> HashMap<(u32, Remote), Path> {
        let mut found: HashMap<(u32, Remote), Path> = HashMap::new();
        let mut known = HashMap::new();
        for (row, pid, remote) in connections() {
            let v6 = row[AF_ROW_V6_MARK] != 0;
            let Some(before) = self.known.get(&row) else {
                enable(&row, v6);
                known.insert(row, 0);
                continue;
            };
            let Some((latency, variation, resent)) = read(&row, v6) else {
                known.insert(row, *before);
                continue;
            };
            known.insert(row, resent);
            let path = found.entry((pid, remote)).or_default();
            path.resent += resent.saturating_sub(*before);
            // Of several connections to one address, the slowest is reported.
            if latency > path.latency {
                (path.latency, path.variation) = (latency, variation);
            }
        }
        self.known = known;
        found
    }
}

/// `MIB_TCP6ROW` starts with the connection state. The IPv4 row is shorter, so
/// this last field, the remote port, is zero there.
const AF_ROW_V6_MARK: usize = 12;

fn enable(row: &Row, v6: bool) {
    let set: SetStats = if v6 { SetPerTcp6ConnectionEStats } else { SetPerTcpConnectionEStats };
    let on = 1u8;
    // SAFETY: `row` is at least as large as the row type and `on` is the
    // one-byte structure for this kind of statistics.
    unsafe { set(row.as_ptr().cast(), PATH, &on, 0, 1, 0) };
}

/// Latency and its variation in seconds, and the total of repeated bytes.
fn read(row: &Row, v6: bool) -> Option<(f64, f64, u64)> {
    const BYTES_RESENT: usize = 6;
    const SMOOTHED_RTT: usize = 27;
    const RTT_VARIATION: usize = 28;
    let get: GetStats = if v6 { GetPerTcp6ConnectionEStats } else { GetPerTcpConnectionEStats };
    // TCP_ESTATS_PATH_ROD_v0
    let mut values = [0u32; 40];
    let size = size_of_val(&values) as u32;
    // SAFETY: the buffer has the size of the documented structure; the two parts
    // that are not wanted are null with length zero.
    let status = unsafe {
        let values = values.as_mut_ptr().cast();
        get(row.as_ptr().cast(), PATH, null_mut(), 0, 0, null_mut(), 0, 0, values, 0, size)
    };
    // Windows fills unknown values with all ones.
    let seconds = |value: u32| if value == u32::MAX { 0.0 } else { f64::from(value) / 1000.0 };
    (status == 0).then(|| {
        (seconds(values[SMOOTHED_RTT]), seconds(values[RTT_VARIATION]), u64::from(values[BYTES_RESENT]))
    })
}

/// Every open connection with its process.
fn connections() -> Vec<(Row, u32, Remote)> {
    const ESTABLISHED: u32 = 5;
    let mut found = Vec::new();
    // MIB_TCPROW_OWNER_PID: state, local address and port, remote address and port, process
    for row in table(AF_INET).as_chunks::<6>().0 {
        let address = Ipv4Addr::from(row[3].to_ne_bytes());
        if row[0] == ESTABLISHED && !address.is_loopback() {
            let mut key = Row::default();
            key[..5].copy_from_slice(&row[..5]);
            found.push((key, row[5], remote(address.into(), row[4])));
        }
    }
    // MIB_TCP6ROW_OWNER_PID: local address (4), scope and port, the same for the
    // remote end, state, process
    for row in table(AF_INET6).as_chunks::<14>().0 {
        let address = v6([row[6], row[7], row[8], row[9]]);
        if row[12] == ESTABLISHED && !address.is_loopback() {
            let mut key = Row::default();
            key[0] = row[12];
            key[1..].copy_from_slice(&row[..12]);
            found.push((key, row[13], remote(address.to_canonical(), row[11])));
        }
    }
    found
}

/// Process, address and port of everything that waits for connections. Works
/// without special rights.
pub fn listening() -> Vec<(u32, IpAddr, u16)> {
    const LISTEN: u32 = 2;
    let mut found = Vec::new();
    for row in table(AF_INET).as_chunks::<6>().0 {
        if row[0] == LISTEN {
            found.push((row[5], Ipv4Addr::from(row[1].to_ne_bytes()).into(), port(row[2])));
        }
    }
    for row in table(AF_INET6).as_chunks::<14>().0 {
        if row[12] == LISTEN {
            found.push((row[13], v6([row[0], row[1], row[2], row[3]]).to_canonical(), port(row[5])));
        }
    }
    found
}

fn v6(words: [u32; 4]) -> Ipv6Addr {
    let mut bytes = [0u8; 16];
    for (to, from) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *to = from.to_ne_bytes();
    }
    Ipv6Addr::from(bytes)
}

/// Ports are in network order, in the first half of the number.
fn port(number: u32) -> u16 {
    let bytes = number.to_ne_bytes();
    u16::from_be_bytes([bytes[0], bytes[1]])
}

fn remote(address: IpAddr, number: u32) -> Remote {
    Remote { address, port: port(number), protocol: Protocol::Tcp }
}

/// The rows of a connection table, without the count in front.
fn table(family: u32) -> Vec<u32> {
    const WITH_PROCESS_IDS: u32 = 5;
    const TOO_SMALL: u32 = 122;
    let mut words = vec![0u32; 4096];
    // The table can grow between two calls.
    for _ in 0..4 {
        let mut size = size_of_val(&words[..]) as u32;
        // SAFETY: the pointer and size describe `words`.
        let status = unsafe {
            GetExtendedTcpTable(words.as_mut_ptr().cast(), &mut size, 0, family, WITH_PROCESS_IDS, 0)
        };
        if status == 0 {
            let columns = if family == AF_INET { 6 } else { 14 };
            let end = (1 + words[0] as usize * columns).min(words.len());
            return words[1..end].to_vec();
        }
        if status != TOO_SMALL {
            break;
        }
        words.resize(size as usize / 4 + 1024, 0);
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn tables_have_whole_rows() {
        let open = TcpListener::bind("127.0.0.1:0").unwrap();
        let ours = (std::process::id(), Ipv4Addr::LOCALHOST.into(), open.local_addr().unwrap().port());
        assert!(listening().contains(&ours));
        let rows = table(AF_INET);
        assert!(!rows.is_empty() && rows.len().is_multiple_of(6));
        assert!(rows.as_chunks::<6>().0.iter().any(|row| row[5] == std::process::id()));
        assert!(table(AF_INET6).len().is_multiple_of(14));
    }

    #[test]
    fn ports_are_in_network_order() {
        let port = u32::from_ne_bytes([0x01, 0xbb, 0, 0]);
        assert_eq!(remote(Ipv4Addr::LOCALHOST.into(), port).port, 443);
    }
}
