//! Identify the local IPv4 gateway from the existing neighbor cache only.
//! No SSIDs, DNS, probes or elevated privileges. Shared gateways can match
//! across networks, so this is only a preference for the small window.
use std::net::Ipv4Addr;

fn identify(gateway: Ipv4Addr, hardware: &str) -> Option<u64> {
    use std::hash::{DefaultHasher, Hasher};

    if gateway.is_unspecified() || gateway.is_multicast() || gateway.is_loopback() || gateway.is_broadcast() {
        return None;
    }
    // Darwin arp can omit leading zeroes. Windows uses dashes.
    let mut octets = hardware.split([':', '-']);
    let mut mac = [0; 6];
    for byte in &mut mac {
        let part = octets.next()?;
        if !(1..=2).contains(&part.len()) || !part.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    if octets.next().is_some() || mac[0] & 1 != 0 || mac == [0; 6] {
        return None;
    }
    // An opaque local identifier, not a secret. A change to the standard
    // library hash algorithm can require reassigning a network.
    let mut hash = DefaultHasher::new();
    hash.write(&gateway.octets());
    hash.write(&mac);
    Some(hash.finish())
}

#[cfg(any(target_os = "linux", test))]
fn linux_neighbor(interface: &str, gateway: Ipv4Addr, arp: &str) -> Option<u64> {
    arp.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let address = fields.next()?.parse::<Ipv4Addr>().ok()?;
        let kind = fields.next()?;
        let flags = u32::from_str_radix(fields.next()?.strip_prefix("0x")?, 16).ok()?;
        let hardware = fields.next()?;
        (address == gateway && kind == "0x1" && flags & 2 != 0 && fields.nth(1)? == interface)
            .then(|| identify(gateway, hardware))?
    })
}

#[cfg(target_os = "linux")]
pub(crate) fn network_id() -> Option<u64> {
    let route = super::linux(&std::fs::read_to_string("/proc/net/route").ok()?, "", "");
    linux_neighbor(route.interface.as_ref()?, route.gateway?, &std::fs::read_to_string("/proc/net/arp").ok()?)
}

#[cfg(any(target_os = "macos", test))]
fn mac_neighbor(interface: &str, gateway: Ipv4Addr, arp: &str) -> Option<u64> {
    arp.lines().find_map(|line| {
        let mut fields = line.split_whitespace();
        let address = fields.nth(1)?.strip_prefix('(')?.strip_suffix(')')?.parse::<Ipv4Addr>().ok()?;
        if address != gateway || fields.next()? != "at" {
            return None;
        }
        let hardware = fields.next()?;
        (fields.next()? == "on" && fields.next()? == interface).then(|| identify(gateway, hardware))?
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn network_id() -> Option<u64> {
    use super::{Command, mac, run};
    let route = mac(&run(Command::new("/sbin/route").args(["-n", "get", "default"])), "", "");
    let gateway = route.gateway?;
    let arp = run(Command::new("/usr/sbin/arp").args(["-n", &gateway.to_string()]));
    mac_neighbor(route.interface.as_ref()?, gateway, &arp)
}

#[cfg(windows)]
pub(crate) fn network_id() -> Option<u64> {
    let data = super::powershell(
        r#"
        $ErrorActionPreference = 'Stop'
        $r = Get-NetRoute -DestinationPrefix 0.0.0.0/0 -PolicyStore ActiveStore |
            Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1
        if ($r -and $r.NextHop -ne '0.0.0.0') {
            $n = Get-NetNeighbor -InterfaceIndex $r.InterfaceIndex -IPAddress $r.NextHop |
                Where-Object { $_.State -in 'Reachable','Stale','Delay','Probe','Permanent' } |
                Select-Object -First 1
            $r.NextHop
            $n.LinkLayerAddress
        }"#,
    );
    let mut lines = data.lines();
    identify(lines.next()?.parse().ok()?, lines.next()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROUTER: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 1);

    #[test]
    fn profile_requires_a_real_neighbor_not_just_a_common_gateway() {
        let id = identify(ROUTER, "02-0A-AB-01-02-03").unwrap();
        assert_eq!(Some(id), identify(ROUTER, "2:a:ab:1:2:3"));
        assert_ne!(Some(id), identify(ROUTER, "02:0a:ab:01:02:04"));
        assert_ne!(Some(id), identify(Ipv4Addr::new(10, 0, 0, 1), "02:0a:ab:01:02:03"));
        for invalid in [
            "(incomplete)",
            "",
            "0:0:0:0:0:0",
            "FF-FF-FF-FF-FF-FF",
            "01:02:03:04:05:06",
            "2:1:2:3:4",
            "2:1:2:3:4:5:6",
        ] {
            assert_eq!(identify(ROUTER, invalid), None);
        }
    }

    #[test]
    fn profile_matches_only_the_default_interfaces_completed_entry() {
        let arp = "192.168.1.1 0x1 0x2 02:aa:bb:cc:dd:ee * eth0\n192.168.1.1 0x1 0x0 02:aa:bb:cc:dd:ee * wlan0\n192.168.1.2 0x1 0x2 02:aa:bb:cc:dd:ee * wlan0";
        let expected = identify(ROUTER, "02:aa:bb:cc:dd:ee");
        assert_eq!(linux_neighbor("wlan0", ROUTER, arp), None);
        assert_eq!(linux_neighbor("eth0", ROUTER, arp), expected);
        let arp = "? (192.168.1.1) at 2:aa:bb:cc:dd:ee on en0 ifscope [ethernet]";
        assert_eq!(mac_neighbor("en0", ROUTER, arp), expected);
        assert_eq!(mac_neighbor("en1", ROUTER, arp), None);
    }
}
