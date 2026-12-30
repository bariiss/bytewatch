//! A node-local view of traffic at container sockets.

use std::ffi::OsString;

// Exercise Linux cgroup and kubelet fixtures on other platforms too.
#[cfg(all(test, not(target_os = "linux")))]
#[path = "collect/linux/identity.rs"]
mod identity;

const HELP: &str = "\
Usage: bytewatch workloads [--group container|pod|namespace] [--seconds N] [--once|--dot]

Show Linux container traffic and peers, busiest first. Requires host packet capture.
  --group GROUP  Group by container (default), Kubernetes pod or namespace
  --seconds N    Measure for 1 to 60 seconds per interval (default 1)
  --once         Print one interval and exit. Otherwise stop with Ctrl+C.
  --dot          Print a Graphviz connection map for one interval

Addresses are classified by IP range. Both ends of a local transfer can appear.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    Container,
    Pod,
    Namespace,
}

#[derive(Debug, PartialEq, Eq)]
struct Options {
    dot: bool,
    group: Group,
    seconds: u64,
    once: bool,
}

fn parse(args: &[OsString]) -> Result<Options, &'static str> {
    let mut options = Options { group: Group::Container, seconds: 1, once: false, dot: false };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--once") => options.once = true,
            Some("--dot") => options.dot = true,
            Some("--group") => {
                options.group = match args.next().and_then(|s| s.to_str()) {
                    Some("container") => Group::Container,
                    Some("pod") => Group::Pod,
                    Some("namespace") => Group::Namespace,
                    _ => return Err("--group needs container, pod or namespace"),
                };
            }
            Some("--seconds") => {
                options.seconds = args
                    .next()
                    .and_then(|s| s.to_str()?.parse().ok())
                    .filter(|s| (1..=60).contains(s))
                    .ok_or("--seconds needs an integer from 1 to 60")?;
            }
            _ => return Err("unknown option"),
        }
    }
    Ok(options)
}

pub fn run(args: &[OsString]) -> i32 {
    if matches!(args, [arg] if arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return 0;
    }
    let options = match parse(args) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("bytewatch workloads: {error}\n\n{HELP}");
            return 2;
        }
    };
    #[cfg(target_os = "linux")]
    match watch(options) {
        Ok(()) => 0,
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => 0,
        Err(error) => {
            eprintln!("bytewatch workloads: {error}");
            1
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = options;
        eprintln!("bytewatch workloads: run this command on the Linux container host");
        1
    }
}

#[cfg(target_os = "linux")]
fn watch(options: Options) -> std::io::Result<()> {
    use crate::collect::WorkloadCollector;
    use std::io::{self, IsTerminal, Write};
    use std::time::{Duration, Instant};

    let collector = WorkloadCollector::start(options.group).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("cannot capture packets on this host (needs CAP_NET_RAW): {error}"),
        )
    })?;
    let mut out = io::stdout().lock();
    let live = !options.once && out.is_terminal();
    let limited = collector.limited();
    let mut last = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(options.seconds));
        let sample = collector.sample();
        if options.dot {
            if limited {
                eprintln!("Limited visibility. Some workloads may be missing.");
            }
            return out.write_all(view::graph(&sample, &collector.peers()).as_bytes());
        }
        let now = Instant::now();
        let elapsed = (now - last).as_secs_f64();
        last = now;
        if live {
            write!(out, "\x1b[2J\x1b[H")?;
        }
        writeln!(out, "Bytewatch   {:?} traffic   {elapsed:.2} s   RX received / TX sent", options.group)?;
        if limited {
            writeln!(out, "Limited visibility. Some processes and network namespaces may be hidden.")?;
        }
        write!(out, "{}", view::render(&sample, live))?;
        out.flush()?;
        if options.once {
            return Ok(());
        }
    }
}

#[cfg(any(test, target_os = "linux"))]
mod view {
    use crate::geo;
    use crate::model::{Remote, Traffic, Usage};
    use crate::units::PLAIN;
    use std::cmp::Reverse;
    use std::collections::BTreeMap;
    use std::fmt::Write;

    #[derive(Default)]
    struct Row {
        total: Traffic,
        local: Traffic,
        public: Traffic,
        peers: BTreeMap<Option<Remote>, Traffic>,
    }

    fn amounts(traffic: Traffic) -> String {
        format!("{:>10} {:>10}", PLAIN.bytes(traffic.rx as f64), PLAIN.bytes(traffic.tx as f64))
    }

    // Abbreviate IDs only after grouping. The one-shot and pipe formats keep
    // the full ID so even containers with identical prefixes are unambiguous.
    fn label(name: &str, live: bool) -> String {
        if live
            && let Some((_, last)) = name.rsplit_once(['(', '/'])
            && let id = last.trim_suffix(')')
            && id.len() == 64
            && id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return name.replace(id, &id[..12]);
        }
        name.to_owned()
    }

    /// Show each observed pair once, even if the bridge saw both sides.
    /// This is an adjacency map, not an estimate of link totals.
    pub(super) fn graph(sample: &[Usage], peers: &std::collections::HashMap<Remote, String>) -> String {
        let mut edges = std::collections::BTreeSet::new();
        for usage in sample.iter().filter(|usage| !usage.traffic.is_zero()) {
            let Some(peer) = usage.remote else { continue };
            let here = &usage.owner.app.name;
            let there = peers.get(&peer).cloned().unwrap_or_else(|| peer.to_string());
            let (a, b) = if here <= &there { (here.clone(), there) } else { (there, here.clone()) };
            edges.insert((a, b));
        }
        let mut out =
            String::from("strict graph workloads {\n  graph [overlap=false];\n  node [shape=box];\n");
        for (a, b) in edges {
            writeln!(out, "  {} -- {};", crate::json::quoted(&a), crate::json::quoted(&b))
                .expect("writing to String");
        }
        out.push_str("}\n");
        out
    }

    pub(super) fn render(sample: &[Usage], live: bool) -> String {
        let mut rows: BTreeMap<&str, Row> = BTreeMap::new();
        for usage in sample.iter().filter(|u| !u.traffic.is_zero()) {
            let row = rows.entry(&usage.owner.app.name).or_default();
            row.total += usage.traffic;
            if let Some(remote) = usage.remote {
                if geo::is_local(remote.address) {
                    row.local += usage.traffic;
                } else {
                    row.public += usage.traffic;
                }
            }
            *row.peers.entry(usage.remote).or_default() += usage.traffic;
        }
        if rows.is_empty() {
            return "No traffic attributed to containers in this interval.\n".into();
        }
        let mut rows: Vec<_> = rows.into_iter().collect();
        rows.sort_by_key(|(_, row)| Reverse(row.total.sum()));
        let mut out = String::from("        RX         TX   Workload / peer\n");
        let count = rows.len();
        let (groups, peers) = if live { (8, 3) } else { (usize::MAX, usize::MAX) };
        for (name, row) in rows.into_iter().take(groups) {
            let name = label(name, live);
            writeln!(out, "{}   {name}", amounts(row.total)).expect("writing to String");
            writeln!(out, "  Local {}    Public {}   (RX / TX)", amounts(row.local), amounts(row.public))
                .expect("writing to String");
            let mut sorted: Vec<_> = row.peers.into_iter().collect();
            sorted.sort_by_key(|(_, traffic)| Reverse(traffic.sum()));
            let n = sorted.len();
            for (peer, traffic) in sorted.into_iter().take(peers) {
                let label = peer.map_or_else(|| "Unknown peer".to_owned(), |peer| peer.to_string());
                writeln!(out, "{}     {label}", amounts(traffic)).expect("writing to String");
            }
            if n > peers {
                writeln!(out, "                          + {} more", n - peers).expect("writing to String");
            }
        }
        if count > groups {
            writeln!(out, "+ {} more. Use --once to list all.", count - groups).expect("writing to String");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Owner, Protocol, Remote, Traffic, Usage};
    use std::sync::Arc;

    #[test]
    fn options_are_strict_and_measurement_time_is_bounded() {
        let args = ["--once", "--seconds", "4", "--group", "namespace"].map(OsString::from);
        assert_eq!(parse(&args), Ok(Options { group: Group::Namespace, seconds: 4, once: true, dot: false }));
        for arg in ["--group", "--seconds", "--not-an-option"] {
            assert!(parse(&[arg.into()]).is_err());
        }
        for value in ["0", "61", "1.5", "18446744073709551616"] {
            assert!(parse(&["--seconds".into(), value.into()]).is_err());
        }
        assert!(parse(&["--group".into(), "process".into()]).is_err());
    }

    fn flow(name: &str, peer: &str, port: u16, rx: u64, tx: u64) -> Usage {
        Usage {
            owner: Arc::new(Owner::from(name)),
            remote: Some(Remote { address: peer.parse().unwrap(), port, protocol: Protocol::Tcp }),
            traffic: Traffic { rx, tx },
            ..Usage::default()
        }
    }

    #[test]
    fn graph_merges_both_endpoints_and_leaves_unknown_sockets_visible() {
        assert!(parse(&["--dot".into()]).unwrap().dot);
        let sample = [
            flow("web", "10.0.0.2", 443, 0, 30),
            flow("api", "10.0.0.1", 40500, 30, 0),
            flow("api", "10.0.0.2", 53, 0, 10),
        ];
        let known =
            [(sample[0].remote.unwrap(), "api".into()), (sample[1].remote.unwrap(), "web".into())].into();
        let graph = view::graph(&sample, &known);
        assert_eq!(graph.matches(" -- ").count(), 2);
        assert!(graph.contains(r#""api" -- "web""#));
        assert!(graph.contains("10.0.0.2:53 TCP"));
    }

    #[test]
    fn report_combines_matching_peers_and_keeps_directions_and_scope() {
        let sample = [
            flow("small", "10.0.0.1", 80, 1, 0),
            flow("busy", "fd00::1", 443, 200, 40),
            flow("busy", "fd00::1", 443, 100, 60),
            flow("busy", "1.1.1.1", 443, 110, 120),
        ];
        let output = view::render(&sample, false);
        let compact = output.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(compact.contains("410 B 220 B busy Local 300 B 100 B Public 110 B 120 B"));
        assert!(
            compact.contains("300 B 100 B [fd00::1]:443 TCP 110 B 120 B 1.1.1.1:443 TCP 1 B 0 B small"),
            "{compact}"
        );
        assert_eq!(output.matches("[fd00::1]").count(), 1);
        assert!(!output.contains('\x1b'));
        assert!(view::render(&[], true).contains("No traffic attributed"));
    }

    #[test]
    fn live_view_truncates_only_after_counting_all_rows_and_peers() {
        let id = "a".repeat(64);
        let name = format!("docker/{id}");
        let mut sample: Vec<_> = (1..=4).map(|port| flow(&name, "10.1.2.3", port, 250, 0)).collect();
        let other = format!("docker/{}b", &id[..63]);
        sample.push(flow(&other, "10.1.2.3", 5, 50, 0));
        let live = view::render(&sample, true);
        assert!(live.contains("1.00 KB"));
        assert!(live.contains("+ 1 more"));
        assert_eq!(live.matches("docker/aaaaaaaaaaaa\n").count(), 2);
        let full = view::render(&sample, false);
        assert!(full.contains(&name) && full.contains(&other));
        assert_eq!(full.matches("10.1.2.3:").count(), 5);
    }
}
