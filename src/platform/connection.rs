//! Opening the report only inspects local configuration. The separate test
//! resolves one name and pings only the current numeric IPv4 gateway.
pub(super) mod profile;

use crate::ui::{Diagnostics, Network};
use std::net::{Ipv4Addr, ToSocketAddrs};
use std::process::Command;
use std::time::Instant;

fn run(command: &mut Command) -> String {
    super::hide_console(command);
    command
        .env("LC_ALL", "C")
        .output()
        .ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default()
}

#[cfg(any(target_os = "linux", test))]
fn linux(route: &str, resolv: &str, wireless: &str) -> Network {
    let default = route
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() < 8
                || fields[1] != "00000000"
                || fields[7] != "00000000"
                || u32::from_str_radix(fields[3], 16).ok()? & 1 == 0
            {
                return None;
            }
            let gateway = Ipv4Addr::from(u32::from_str_radix(fields[2], 16).ok()?.to_ne_bytes());
            Some((fields[6].parse::<u32>().ok()?, fields[0], gateway))
        })
        .min_by_key(|entry| entry.0);
    let wifi_dbm = wireless.lines().find_map(|line| {
        let (name, data) = line.split_once(':')?;
        (name.trim() == default?.1).then_some(())?;
        signal(data.split_whitespace().nth(2)?.trim_end_matches('.'))
    });
    let dns = resolv
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            (fields.next()? == "nameserver").then_some(())?;
            fields.next()?.parse().ok()
        })
        .collect();
    Network {
        interface: default.map(|entry| entry.1.to_owned()),
        gateway: default.map(|entry| entry.2).filter(|ip| !ip.is_unspecified()),
        dns,
        wifi_dbm,
    }
}

#[cfg(any(unix, test))]
fn signal(value: &str) -> Option<i16> {
    value.parse().ok().filter(|n| (-127..0).contains(n))
}

#[cfg(target_os = "linux")]
pub fn snapshot() -> Network {
    let read = |file: &str| std::fs::read_to_string(file).unwrap_or_default();
    linux(&read("/proc/net/route"), &read("/etc/resolv.conf"), &read("/proc/net/wireless"))
}

#[cfg(any(target_os = "macos", test))]
fn mac(route: &str, resolvers: &str, radio: &str) -> Network {
    let value = |name| route.lines().find_map(|l| l.trim().strip_prefix(name).map(str::trim));
    let mut dns = Vec::new();
    for line in resolvers.lines().map(str::trim) {
        if line.starts_with("nameserver[")
            && let Some((_, address)) = line.split_once(':')
            && let Ok(ip) = address.trim().parse()
            && !dns.contains(&ip)
        {
            dns.push(ip);
        }
    }
    Network {
        interface: value("interface:").map(str::to_owned),
        gateway: value("gateway:").and_then(|s| s.parse().ok()),
        dns,
        wifi_dbm: radio.lines().find_map(|line| signal(line.trim().strip_prefix("agrCtlRSSI:")?.trim())),
    }
}

#[cfg(target_os = "macos")]
pub fn snapshot() -> Network {
    mac(
        &run(Command::new("/sbin/route").args(["-n", "get", "default"])),
        &run(Command::new("/usr/sbin/scutil").arg("--dns")),
        // Available only on some macOS versions. Do not request location access.
        &run(Command::new(
            "/System/Library/PrivateFrameworks/Apple80211.framework/Versions/Current/Resources/airport",
        )
        .arg("-I")),
    )
}

#[cfg(windows)]
fn powershell(script: &str) -> String {
    let exe = super::system_program(r"WindowsPowerShell\v1.0\powershell.exe");
    let modules = super::system_program(r"WindowsPowerShell\v1.0\Modules");
    run(Command::new(exe).env("PSModulePath", modules).args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        script,
    ]))
}

#[cfg(windows)]
pub fn snapshot() -> Network {
    let data = powershell(
        r#"
        [Console]::OutputEncoding = [Text.Encoding]::UTF8
        $r = Get-NetRoute -DestinationPrefix 0.0.0.0/0 -PolicyStore ActiveStore |
            Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | Select-Object -First 1
        if ($r) {
            $r.InterfaceAlias
            $r.NextHop
            (Get-DnsClientServerAddress -InterfaceIndex $r.InterfaceIndex).ServerAddresses
        }"#,
    );
    let mut fields = data.lines();
    Network {
        interface: fields.next().map(str::to_owned),
        gateway: fields.next().and_then(|s| s.parse::<Ipv4Addr>().ok()).filter(|ip| !ip.is_unspecified()),
        dns: fields.filter_map(|s| s.parse().ok()).collect(),
        wifi_dbm: None,
    }
}

#[cfg(unix)]
fn ping(ip: Ipv4Addr) -> (Option<f64>, Option<f64>) {
    #[cfg(target_os = "macos")]
    let (path, wait) = ("/sbin/ping", "1000");
    #[cfg(target_os = "linux")]
    let (path, wait) = ("/bin/ping", "1");
    ping_summary(&run(Command::new(path).args(["-n", "-c", "3", "-W", wait, &ip.to_string()])))
}

#[cfg(any(unix, test))]
fn ping_summary(output: &str) -> (Option<f64>, Option<f64>) {
    let average = output
        .lines()
        .find_map(|line| {
            let (key, times) = line.split_once(" = ")?;
            key.contains("min/avg/max").then_some(())?;
            times.split('/').nth(1)?.parse::<f64>().ok()
        })
        .filter(|n| n.is_finite() && *n >= 0.)
        .map(|ms| ms / 1000.);
    let loss = output
        .split_once("% packet loss")
        .and_then(|(prefix, _)| prefix.split_whitespace().next_back()?.parse().ok())
        .filter(|n| (0.0..=100.0).contains(n));
    (average, loss)
}

#[cfg(windows)]
fn ping(ip: Ipv4Addr) -> (Option<f64>, Option<f64>) {
    // Only an already parsed IPv4 address is substituted.
    let data = powershell(&format!(
        r#"
        $ErrorActionPreference = 'Stop'
        $p = New-Object System.Net.NetworkInformation.Ping
        1..3 | ForEach-Object {{
            $r = $p.Send('{ip}', 1000)
            if ($r.Status -eq 'Success') {{ $r.RoundtripTime }} else {{ -1 }}
        }}"#
    ));
    let replies: Vec<_> = data.lines().filter_map(|s| s.parse::<i64>().ok()).collect();
    if replies.len() != 3 {
        return (None, None);
    }
    let times: Vec<_> = replies.into_iter().filter(|n| *n >= 0).collect();
    let average = (!times.is_empty()).then(|| times.iter().sum::<i64>() as f64 / times.len() as f64 / 1000.);
    (average, Some((3 - times.len()) as f64 * 100. / 3.))
}

pub fn test() -> Diagnostics {
    let gateway = snapshot()
        .gateway
        .filter(|ip| !ip.is_unspecified() && !ip.is_multicast() && !ip.is_loopback() && !ip.is_broadcast());
    let (latency, loss) = gateway.map(ping).unwrap_or_default();
    Diagnostics { gateway, latency, loss, dns: dns() }
}

pub fn dns() -> Option<f64> {
    let start = Instant::now();
    ("example.com.", 443)
        .to_socket_addrs()
        .ok()
        .and_then(|mut it| it.next())
        .map(|_| start.elapsed().as_secs_f64())
}

/// TCP handshakes only. No DNS dependency and no application data.
pub fn internet(cancelled: &std::sync::atomic::AtomicBool) -> Option<bool> {
    use std::net::{SocketAddr, TcpStream};
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let mut failed = 0;
    for ip in [[1, 1, 1, 1], [8, 8, 8, 8]] {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        match TcpStream::connect_timeout(&SocketAddr::from((ip, 443)), Duration::from_millis(1500)) {
            Ok(_) => return Some(true),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::HostUnreachable
                        | std::io::ErrorKind::NetworkUnreachable
                        | std::io::ErrorKind::NetworkDown
                        | std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionReset
                ) =>
            {
                failed += 1
            }
            Err(_) => {}
        }
    }
    (failed == 2).then_some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_picks_the_lowest_metric_up_default() {
        let network = linux(
            "tun0 00000000 00000000 0000 0 0 1 00000000\neth0 00000000 0100000A 0003 0 0 500 00000000\nwlan0 00000000 0101A8C0 0003 0 0 50 00000000",
            "nameserver ::1\nnameserver 127.0.0.53\nsearch invalid",
            "wlan0: 0000 70. -40. -256",
        );
        assert_eq!(network.interface.as_deref(), Some("wlan0"));
        assert_eq!(network.gateway, Some(Ipv4Addr::new(192, 168, 1, 1)));
        assert_eq!(network.dns.len(), 2);
        assert_eq!(network.wifi_dbm, Some(-40));
    }

    #[test]
    fn mac_deduplicates_scoped_resolvers_and_accepts_missing_radio() {
        let network =
            mac("gateway: link#7\ninterface: utun1", "nameserver[0] : ::1\nnameserver[1] : ::1", "");
        assert_eq!(network.interface.as_deref(), Some("utun1"));
        assert_eq!(network.gateway, None);
        assert_eq!(network.dns.len(), 1);
        assert_eq!(network.wifi_dbm, None);
    }

    #[test]
    fn ping_distinguishes_no_replies_from_no_measurement() {
        assert_eq!(ping_summary("permission denied"), (None, None));
        assert_eq!(ping_summary("0 received, 100% packet loss"), (None, Some(100.)));
        assert_eq!(
            ping_summary("33.3% packet loss\nround-trip min/avg/max/stddev = 1/2/3/0 ms"),
            (Some(0.002), Some(33.3))
        );
        assert_eq!(
            ping_summary("0% packet loss, time 10ms\nrtt min/avg/max/mdev = 3/4/5/0 ms"),
            (Some(0.004), Some(0.))
        );
    }
}
