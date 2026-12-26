//! Asks the system for the name of an address. This is a DNS lookup, so it only
//! happens when the user turned it on.

use super::clean_name;
use std::ffi::{c_char, c_int};
use std::net::{IpAddr, ToSocketAddrs};

#[cfg_attr(windows, link(name = "ws2_32"))]
unsafe extern "system" {
    fn getnameinfo(
        address: *const u8,
        address_len: u32,
        name: *mut c_char,
        name_len: u32,
        service: *mut c_char,
        service_len: u32,
        flags: c_int,
    ) -> c_int;
    #[cfg(windows)]
    fn WSAStartup(version: u16, data: *mut u8) -> c_int;
}

/// The site behind an address, such as "github.com". Can take several seconds.
///
/// Whoever owns an address can give it any name, even one of somebody else. So
/// the name only counts if it leads back to the same address.
pub fn site_name(address: IpAddr) -> Option<String> {
    /// Fail instead of returning the address as text.
    const NAME_REQUIRED: c_int = if cfg!(target_os = "linux") { 8 } else { 4 };
    start_sockets();
    let socket = socket_address(address);
    let mut name = [0u8; 1025];
    // SAFETY: both buffers have the stated length; no service name is wanted.
    let status = unsafe {
        getnameinfo(
            socket.as_ptr(),
            socket.len() as u32,
            name.as_mut_ptr().cast(),
            name.len() as u32,
            std::ptr::null_mut(),
            0,
            NAME_REQUIRED,
        )
    };
    let name = name.split(|byte| *byte == 0).next().filter(|_| status == 0)?;
    let name = clean_name(std::str::from_utf8(name).ok()?)?;
    leads_to(&name, address).then(|| without_address(&name, address))?
}

fn leads_to(name: &str, address: IpAddr) -> bool {
    (name, 0).to_socket_addrs().is_ok_and(|mut found| found.any(|found| found.ip() == address))
}

/// Windows wants this once before anything else about networks.
fn start_sockets() {
    #[cfg(windows)]
    {
        static STARTED: std::sync::Once = std::sync::Once::new();
        STARTED.call_once(|| {
            const VERSION_2_2: u16 = 0x0202;
            let mut data = [0u8; 512];
            // SAFETY: WSADATA has 408 bytes. If this fails, so do the lookups.
            unsafe { WSAStartup(VERSION_2_2, data.as_mut_ptr()) };
        });
    }
}

/// `struct sockaddr_in` or `struct sockaddr_in6`
fn socket_address(address: IpAddr) -> Vec<u8> {
    const INET: u16 = 2;
    const INET6: u16 = if cfg!(target_os = "macos") {
        30
    } else if cfg!(windows) {
        23
    } else {
        10
    };
    let (family, len) = if address.is_ipv4() { (INET, 16) } else { (INET6, 28) };
    let mut out = vec![0u8; len];
    if cfg!(target_os = "macos") {
        out[..2].copy_from_slice(&[len as u8, family as u8]);
    } else {
        out[..2].copy_from_slice(&family.to_ne_bytes());
    }
    match address {
        IpAddr::V4(ip) => out[4..8].copy_from_slice(&ip.octets()),
        IpAddr::V6(ip) => out[8..24].copy_from_slice(&ip.octets()),
    }
    out
}

/// Many networks name machines after their address. Those parts say nothing
/// that the address does not: "lb-140-82-121-4-fra.github.com" is "github.com".
fn without_address(name: &str, address: IpAddr) -> Option<String> {
    let parts: Vec<String> = match address {
        IpAddr::V4(ip) => ip.octets().map(|part| part.to_string()).to_vec(),
        IpAddr::V6(ip) => ip.segments().map(|part| format!("{part:x}")).to_vec(),
    };
    let repeats_address = |label: &str| {
        let words = label.split(|c: char| !c.is_ascii_alphanumeric());
        let digits = label.split(|c: char| !c.is_ascii_digit());
        let count = |words: &mut dyn Iterator<Item = &str>| {
            words.filter(|word| !word.is_empty() && parts.iter().any(|part| part == word)).count()
        };
        // Single digits are also how the parts of an address are spelled in names.
        let single = label.len() == 1 || label.bytes().all(|byte| byte.is_ascii_digit());
        single || count(&mut words.into_iter()) >= 3 || count(&mut digits.into_iter()) >= 3
    };
    let mut rest = name;
    while let Some((label, tail)) = rest.split_once('.')
        && repeats_address(label)
    {
        rest = tail;
    }
    rest.contains('.').then(|| rest.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_the_part_that_repeats_the_address() {
        let short = |name: &str, address: &str| without_address(name, address.parse().unwrap());
        for (name, address, expected) in [
            ("lb-140-82-121-4-fra.github.com", "140.82.121.4", "github.com"),
            ("ec2-3-5-140-2.compute-1.amazonaws.com", "3.5.140.2", "compute-1.amazonaws.com"),
            ("2.140.5.3.bc.example.com", "3.5.140.2", "bc.example.com"),
            ("host3x5x140x2.example.com", "3.5.140.2", "example.com"),
            ("dns.google", "8.8.8.8", "dns.google"),
            ("mail-1.example.com", "192.0.2.1", "mail-1.example.com"),
            ("g2600-1406-0-0-0-0-1737-1a2b.example.com", "2600:1406::1737:1a2b", "example.com"),
        ] {
            assert_eq!(short(name, address).as_deref(), Some(expected), "{name}");
        }
        assert_eq!(short("192-0-2-1.local", "192.0.2.1"), None);
    }

    #[test]
    fn names_must_lead_back() {
        assert!(leads_to("localhost", [127, 0, 0, 1].into()));
        assert!(!leads_to("localhost", [192, 0, 2, 1].into()));
    }

    #[test]
    fn asking_the_system_does_not_crash() {
        // Usually "localhost", which is not the name of a site.
        assert_eq!(site_name([127, 0, 0, 1].into()).filter(|name| !name.contains('.')), None);
        let _ = site_name(std::net::Ipv6Addr::LOCALHOST.into());
    }
}
