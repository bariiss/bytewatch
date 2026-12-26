//! Lookups in `data/networks.bin`.
//!
//! The address space is a sorted list of ranges. Every 64th range is in an
//! index; the ones between are stored as differences. A lookup is a binary
//! search in the index and a short walk, straight from the read-only file, so
//! there is nothing to load or unpack.

use super::Network;
use std::net::IpAddr;

static DATA: &[u8] = include_bytes!("../../data/networks.bin");

const MAGIC: &[u8] = b"BWN1";
/// Magic, edition ("2026-12") and a zero, then the start of each section.
const HEADER: usize = 12 + SECTIONS * 4;
const SECTIONS: usize = 8;

/// Position of the sections in the header.
#[derive(Clone, Copy)]
enum Section {
    /// Number and end of the name of each network: `[u32; 2]`.
    Networks,
    Names,
    /// Country code and network index: `[u8; 2]` and three bytes.
    Pairs,
    /// First address and position in the ranges: `[u32; 2]`.
    IndexV4,
    RangesV4,
    /// First 64 bits of the address and position: `u64` and `u32`.
    IndexV6,
    RangesV6,
    End,
}

/// Month of the data, such as "2026-12".
pub fn edition() -> &'static str {
    std::str::from_utf8(&DATA[4..11]).unwrap_or_default()
}

pub fn find(address: IpAddr) -> Option<([u8; 2], Option<Network>)> {
    debug_assert!(DATA.starts_with(MAGIC) && DATA.len() > HEADER);
    let pair = match address.to_canonical() {
        IpAddr::V4(ip) => {
            let key = u64::from(u32::from(ip));
            range(key, section(Section::IndexV4), 4, section(Section::RangesV4), 8)?
        }
        IpAddr::V6(ip) => {
            let key = (u128::from(ip) >> 64) as u64;
            range(key, section(Section::IndexV6), 8, section(Section::RangesV6), 16)?
        }
    };
    let pair = section(Section::Pairs).get(pair * 5..pair * 5 + 5)?;
    let network = u32::from_le_bytes([pair[2], pair[3], pair[4], 0]) as usize;
    Some(([pair[0], pair[1]], self::network(network)))
}

fn network(index: usize) -> Option<Network> {
    let table = section(Section::Networks);
    let number = u32_at(table, index * 8)?;
    let start = index.checked_sub(1).map_or(Some(0), |before| u32_at(table, before * 8 + 4))?;
    let name = section(Section::Names).get(start as usize..u32_at(table, index * 8 + 4)? as usize)?;
    // Addresses nobody announces have the number zero.
    (number != 0).then_some(Network { number, name: std::str::from_utf8(name).ok()? })
}

fn section(section: Section) -> &'static [u8] {
    let start = |index: usize| u32_at(DATA, 12 + index * 4).unwrap_or(0) as usize;
    let index = (section as usize).min(Section::End as usize - 1);
    DATA.get(start(index)..start(index + 1)).unwrap_or_default()
}

/// Value of the range that contains `key`. Index entries hold a first address of
/// `width` bytes and a position; range starts are usually multiples of
/// `1 << step`.
fn range(key: u64, index: &[u8], width: usize, ranges: &[u8], step: u32) -> Option<usize> {
    let entry = width + 4;
    let first = |at: usize| {
        let mut bytes = [0u8; 8];
        bytes[..width].copy_from_slice(&index[at * entry..at * entry + width]);
        u64::from_le_bytes(bytes)
    };
    let (mut low, mut high) = (0, index.len() / entry);
    while low < high {
        let middle = usize::midpoint(low, high);
        if first(middle) <= key { low = middle + 1 } else { high = middle }
    }
    let block = low.checked_sub(1)?;
    let position = |block: usize| u32_at(index, block * entry + width).map(|at| at as usize);
    let end = position(block + 1).unwrap_or(ranges.len());
    let mut rest = ranges.get(position(block)?..end)?;

    let mut start = first(block);
    let mut value = read_number(&mut rest)?;
    while let Some(distance) = read_number(&mut rest) {
        let distance = if distance & 1 == 0 { distance >> 1 << step } else { distance >> 1 };
        start += distance;
        let next = read_number(&mut rest)?;
        if start > key {
            break;
        }
        value = next;
    }
    usize::try_from(value).ok()
}

/// Seven bits per byte, lowest first; the top bit says that more follow.
fn read_number(data: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn finds_ranges_by_their_first_and_last_address() {
        // Starts 10 (value 5), 266 (value 300) and 267 (value 7).
        let ranges = [5, 1 << 1, 0xac, 0x02, 1 << 1 | 1, 7];
        let index = [10u32.to_le_bytes(), 0u32.to_le_bytes()].concat();
        let find = |key| range(key, &index, 4, &ranges, 8);
        assert_eq!(find(9), None);
        assert_eq!(find(10), Some(5));
        assert_eq!(find(265), Some(5));
        assert_eq!(find(266), Some(300));
        assert_eq!(find(1 << 31), Some(7));
    }

    #[test]
    fn every_part_of_the_address_space_can_be_looked_up() {
        assert!(DATA.starts_with(MAGIC));
        assert_eq!(edition().len(), 7);
        for high in 0..=u16::MAX {
            let v4 = Ipv4Addr::from(u32::from(high) << 16 | 0x0101);
            assert!(find(v4.into()).is_some(), "{v4}");
            find(Ipv6Addr::from(u128::from(high) << 112 | u128::from(high) << 96).into());
        }
    }
}
