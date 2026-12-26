//! Turns raw readings into rates, history and session totals.

use crate::geo;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::ops::AddAssign;
use std::sync::Arc;

/// Samples kept for the chart, one per second.
pub const HISTORY: usize = 120;

/// Connections remembered per app. The longest idle ones are dropped first.
const MAX_CONNECTIONS: usize = 500;

/// Row that carries traffic the platform could not tie to an app.
pub const UNATTRIBUTED: &str = "Unattributed";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traffic {
    pub rx: u64,
    pub tx: u64,
}

impl Traffic {
    pub fn is_zero(self) -> bool {
        self.rx == 0 && self.tx == 0
    }

    pub fn saturating_sub(self, other: Self) -> Self {
        Self { rx: self.rx.saturating_sub(other.rx), tx: self.tx.saturating_sub(other.tx) }
    }

    pub fn sum(self) -> u64 {
        self.rx + self.tx
    }

    fn per(self, seconds: f64) -> Rate {
        Rate { rx: self.rx as f64 / seconds, tx: self.tx as f64 / seconds }
    }
}

impl AddAssign for Traffic {
    fn add_assign(&mut self, other: Self) {
        self.rx += other.rx;
        self.tx += other.tx;
    }
}

/// Bytes per second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rate {
    pub rx: f64,
    pub tx: f64,
}

/// How well TCP connections work, from what TCP itself measures all the time.
/// Collected over one interval, or since the start.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quality {
    /// Busy connections count more than quiet ones.
    weight: f64,
    latency: f64,
    variation: f64,
    sent: u64,
    /// Part of `sent` that went out again because it got lost.
    resent: u64,
}

/// A judgement that does not require knowing what a good latency is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rating {
    Good,
    Fair,
    Poor,
}

impl Quality {
    /// `latency` is the time to the other end and back, in seconds.
    pub fn new(latency: f64, variation: f64, resent: u64, traffic: Traffic) -> Self {
        if latency <= 0.0 {
            return Self::default(); // Not TCP, or nothing measured yet.
        }
        let weight = traffic.sum() as f64;
        let (latency, variation) = (latency * weight, variation * weight);
        Self { weight, latency, variation, sent: traffic.tx + resent, resent }
    }

    pub fn latency(&self) -> Option<f64> {
        (self.weight > 0.0).then_some(self.latency / self.weight)
    }

    /// How much the latency goes up and down, in seconds.
    pub fn variation(&self) -> Option<f64> {
        (self.weight > 0.0).then_some(self.variation / self.weight)
    }

    /// Share of the sent data that had to be sent again, from 0 to 1. `None` until
    /// enough was sent: three lost packets out of a hundred can be chance.
    pub fn resent(&self) -> Option<f64> {
        const ENOUGH: u64 = 1_000_000;
        (self.sent >= ENOUGH).then_some(self.resent as f64 / self.sent as f64)
    }

    pub fn rating(&self) -> Option<Rating> {
        let latency = self.latency()?;
        let lost = self.resent().unwrap_or(0.0);
        Some(match () {
            () if latency <= 0.1 && lost <= 0.01 => Rating::Good,
            () if latency <= 0.3 && lost <= 0.05 => Rating::Fair,
            () => Rating::Poor,
        })
    }

    /// Keeps the newest latency and adds up the bytes.
    fn advance(&mut self, new: Self) {
        let (sent, resent) = (self.sent + new.sent, self.resent + new.resent);
        if new.weight > 0.0 {
            *self = new;
        }
        (self.sent, self.resent) = (sent, resent);
    }
}

impl AddAssign for Quality {
    fn add_assign(&mut self, other: Self) {
        self.weight += other.weight;
        self.latency += other.latency;
        self.variation += other.variation;
        self.sent += other.sent;
        self.resent += other.resent;
    }
}

/// One row of the app list: a program and what started it. The same tool shows
/// up once per starter, so "curl via npm" and "curl via Terminal" are separate.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AppId {
    pub name: String,
    /// Nearest first. Empty for apps the user or the system opened directly.
    pub via: Vec<String>,
}

impl AppId {
    pub fn starters(&self) -> Option<String> {
        (!self.via.is_empty()).then(|| format!("via {}", self.via.join(", ")))
    }
}

impl From<&str> for AppId {
    fn from(name: &str) -> Self {
        Self { name: name.to_owned(), via: Vec::new() }
    }
}

impl fmt::Display for AppId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.starters() {
            Some(starters) => f.pad(&format!("{} {starters}", self.name)),
            None => f.pad(&self.name),
        }
    }
}

/// The process behind some traffic.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Owner {
    pub app: AppId,
    /// The process itself, then its parent, and so on.
    pub processes: Vec<u32>,
    /// Where the program is, to find its icon.
    pub path: String,
}

impl From<&str> for Owner {
    fn from(name: &str) -> Self {
        Self { app: name.into(), ..Self::default() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Protocol {
    Tcp,
    Udp,
}

impl fmt::Display for Protocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Tcp => "TCP",
            Self::Udp => "UDP",
        })
    }
}

/// The other end of a connection. Several connections to the same service count
/// as one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Remote {
    pub address: IpAddr,
    pub port: u16,
    pub protocol: Protocol,
}

impl fmt::Display for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", SocketAddr::new(self.address, self.port), self.protocol)
    }
}

/// Traffic of one process with one remote address.
#[derive(Clone, Debug, Default)]
pub struct Usage {
    pub owner: Arc<Owner>,
    /// `None` when the system does not tell.
    pub remote: Option<Remote>,
    pub traffic: Traffic,
    pub quality: Quality,
}

/// What happened in one interval.
#[derive(Clone, Copy, Debug, Default)]
struct Delta {
    traffic: Traffic,
    quality: Quality,
}

impl AddAssign for Delta {
    fn add_assign(&mut self, other: Self) {
        self.traffic += other.traffic;
        self.quality += other.quality;
    }
}

/// Bytes moved since the previous reading.
#[derive(Clone, Debug, Default)]
pub struct Reading {
    /// Measured on the physical network interfaces.
    pub total: Traffic,
    pub apps: Vec<Usage>,
    /// False when the platform cannot see every app. The gap between `total`
    /// and `apps` is then reported as unattributed instead of being hidden.
    pub complete: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Series {
    pub rate: Rate,
    pub total: Traffic,
    pub history: VecDeque<Rate>,
    pub quality: Quality,
    /// Latency in seconds, for the same moments as `history`. `None` when no TCP
    /// connection was active.
    pub latencies: VecDeque<Option<f64>>,
}

impl Series {
    fn push(&mut self, delta: Delta, seconds: f64) {
        self.rate = delta.traffic.per(seconds);
        self.total += delta.traffic;
        self.quality.advance(delta.quality);
        if self.history.len() == HISTORY {
            self.history.pop_front();
            self.latencies.pop_front();
        }
        self.history.push_back(self.rate);
        self.latencies.push_back(delta.quality.latency());
    }
}

/// Traffic with one remote address.
#[derive(Clone, Copy, Debug, Default)]
pub struct Connection {
    pub rate: Rate,
    pub total: Traffic,
    pub quality: Quality,
    /// Readings since the last traffic.
    idle: u32,
}

#[derive(Clone, Debug, Default)]
pub struct AppTraffic {
    pub path: String,
    pub series: Series,
    pub connections: HashMap<Option<Remote>, Connection>,
}

impl AppTraffic {
    fn push(&mut self, deltas: HashMap<Option<Remote>, Delta>, seconds: f64) {
        let mut sum = Delta::default();
        for connection in self.connections.values_mut() {
            connection.rate = Rate::default();
            connection.idle += 1;
        }
        for (remote, delta) in deltas {
            sum += delta;
            if !delta.traffic.is_zero() {
                let connection = self.connections.entry(remote).or_default();
                connection.rate = delta.traffic.per(seconds);
                connection.total += delta.traffic;
                connection.quality.advance(delta.quality);
                connection.idle = 0;
            }
        }
        self.series.push(sum, seconds);
        if self.connections.len() > MAX_CONNECTIONS {
            let mut idle: Vec<u32> = self.connections.values().map(|c| c.idle).collect();
            // Leave some room, so this does not run after every reading.
            let (_, limit, _) = idle.select_nth_unstable(MAX_CONNECTIONS / 10 * 9);
            let limit = (*limit).max(1);
            self.connections.retain(|_, connection| connection.idle < limit);
        }
    }

    pub fn sorted_connections(&self, by: SortBy, descending: bool) -> Vec<(Option<Remote>, &Connection)> {
        let mut rows: Vec<_> = self.connections.iter().map(|(remote, c)| (*remote, c)).collect();
        sort(&mut rows, by, descending, |remote| *remote, |c| (c.rate, c.total, c.quality));
        rows
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Download,
    Upload,
    Total,
    Latency,
    Variation,
    Resent,
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub overall: Series,
    pub apps: HashMap<AppId, AppTraffic>,
}

impl Model {
    pub fn apply(&mut self, reading: Reading, seconds: f64) {
        let seconds = seconds.max(0.001);
        let mut deltas: HashMap<AppId, HashMap<Option<Remote>, Delta>> = HashMap::new();
        let mut paths = HashMap::new();
        let mut attributed = Traffic::default();
        let mut quality = Quality::default();
        for usage in reading.apps {
            attributed += usage.traffic;
            let app = match deltas.get_mut(&usage.owner.app) {
                Some(app) => app,
                None => {
                    if !self.apps.contains_key(&usage.owner.app) {
                        paths.insert(usage.owner.app.clone(), usage.owner.path.clone());
                    }
                    deltas.entry(usage.owner.app.clone()).or_default()
                }
            };
            *app.entry(usage.remote).or_default() += Delta { traffic: usage.traffic, quality: usage.quality };
            // Devices at home answer at once and would hide a slow internet connection.
            if usage.remote.is_some_and(|remote| !geo::is_local(remote.address)) {
                quality += usage.quality;
            }
        }
        if !reading.complete {
            let rest = reading.total.saturating_sub(attributed);
            *deltas.entry(UNATTRIBUTED.into()).or_default().entry(None).or_default() +=
                Delta { traffic: rest, ..Delta::default() };
        }

        self.overall.push(Delta { traffic: reading.total, quality }, seconds);
        for (id, app) in &mut self.apps {
            app.push(deltas.remove(id).unwrap_or_default(), seconds);
        }
        for (id, delta) in deltas {
            if delta.values().any(|delta| !delta.traffic.is_zero()) {
                let path = paths.remove(&id).unwrap_or_default();
                let mut app = AppTraffic { path, ..AppTraffic::default() };
                app.push(delta, seconds);
                self.apps.insert(id, app);
            }
        }
    }

    /// Apps in display order.
    pub fn sorted(&self, by: SortBy, descending: bool) -> Vec<(&AppId, &AppTraffic)> {
        let mut rows: Vec<_> = self.apps.iter().collect();
        sort(
            &mut rows,
            by,
            descending,
            |id| (id.name.to_lowercase(), *id),
            |app| (app.series.rate, app.series.total, app.series.quality),
        );
        rows
    }
}

/// Ties fall back to session total, then name, so idle rows do not jump around
/// between refreshes.
fn sort<K, V, N: Ord>(
    rows: &mut [(K, V)],
    by: SortBy,
    descending: bool,
    name: impl Fn(&K) -> N,
    numbers: impl Fn(&V) -> (Rate, Traffic, Quality),
) {
    // Rows without a value go last either way.
    let missing = if descending { -1.0 } else { f64::INFINITY };
    let compare = |a: Option<f64>, b: Option<f64>| a.unwrap_or(missing).total_cmp(&b.unwrap_or(missing));
    rows.sort_by(|(a_key, a), (b_key, b)| {
        let ((a_rate, a_total, a_quality), (b_rate, b_total, b_quality)) = (numbers(a), numbers(b));
        let names = || name(a_key).cmp(&name(b_key));
        let primary = match by {
            SortBy::Name => names(),
            SortBy::Download => a_rate.rx.total_cmp(&b_rate.rx),
            SortBy::Upload => a_rate.tx.total_cmp(&b_rate.tx),
            SortBy::Total => a_total.sum().cmp(&b_total.sum()),
            SortBy::Latency => compare(a_quality.latency(), b_quality.latency()),
            SortBy::Variation => compare(a_quality.variation(), b_quality.variation()),
            SortBy::Resent => compare(a_quality.resent(), b_quality.resent()),
        };
        let primary = if descending { primary.reverse() } else { primary };
        primary.then_with(|| b_total.sum().cmp(&a_total.sum())).then_with(names)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(rx: u64, tx: u64) -> Traffic {
        Traffic { rx, tx }
    }

    fn reading(total: Traffic, apps: &[(&str, Traffic)], complete: bool) -> Reading {
        let usage = |(name, traffic): &(&str, _)| Usage {
            owner: Arc::new(Owner::from(*name)),
            remote: None,
            traffic: *traffic,
            ..Usage::default()
        };
        let apps = apps.iter().map(usage).collect();
        Reading { total, apps, complete }
    }

    #[test]
    fn rates_use_elapsed_time_and_totals_accumulate() {
        let mut m = Model::default();
        m.apply(reading(t(4000, 200), &[("curl", t(4000, 200))], true), 2.0);
        m.apply(reading(t(1000, 0), &[("curl", t(1000, 0))], true), 1.0);
        let curl = &m.apps[&AppId::from("curl")].series;
        assert_eq!(curl.history[0], Rate { rx: 2000.0, tx: 100.0 });
        assert_eq!(curl.rate, Rate { rx: 1000.0, tx: 0.0 });
        assert_eq!(curl.total, t(5000, 200));
        assert_eq!(m.overall.total, t(5000, 200));
    }

    #[test]
    fn processes_with_the_same_name_are_merged() {
        let mut m = Model::default();
        m.apply(reading(t(30, 0), &[("Chrome", t(10, 0)), ("Chrome", t(20, 0))], true), 1.0);
        assert_eq!(m.apps[&AppId::from("Chrome")].series.total, t(30, 0));
    }

    #[test]
    fn the_same_tool_is_listed_once_per_starter() {
        let by = |starter: &str| {
            let app = AppId { name: "curl".into(), via: vec![starter.into(), "Terminal".into()] };
            let owner = Arc::new(Owner { app, ..Owner::default() });
            Usage { owner, traffic: t(1, 0), ..Usage::default() }
        };
        let mut m = Model::default();
        let apps = vec![by("npm"), by("brew"), by("npm")];
        m.apply(Reading { total: t(3, 0), apps, complete: true }, 1.0);
        let rows: Vec<_> = m.sorted(SortBy::Total, true).iter().map(|r| r.0.to_string()).collect();
        assert_eq!(rows, ["curl via npm, Terminal", "curl via brew, Terminal"]);
    }

    #[test]
    fn idle_apps_drop_to_zero_and_silent_apps_are_not_listed() {
        let mut m = Model::default();
        m.apply(reading(t(10, 0), &[("a", t(10, 0)), ("silent", t(0, 0))], true), 1.0);
        m.apply(reading(t(0, 0), &[], true), 1.0);
        assert_eq!(m.apps[&AppId::from("a")].series.rate, Rate::default());
        assert_eq!(m.apps[&AppId::from("a")].series.history.len(), 2);
        assert!(!m.apps.contains_key(&"silent".into()));
    }

    #[test]
    fn incomplete_readings_report_the_gap() {
        let mut m = Model::default();
        m.apply(reading(t(100, 50), &[("a", t(60, 70))], false), 1.0);
        assert_eq!(m.apps[&AppId::from(UNATTRIBUTED)].series.total, t(40, 0));
    }

    fn visit(address: u32, port: u16, traffic: Traffic) -> Usage {
        let address = IpAddr::V4(address.into());
        let remote = Some(Remote { address, port, protocol: Protocol::Tcp });
        Usage { owner: Arc::new(Owner::from("curl")), remote, traffic, ..Usage::default() }
    }

    #[test]
    fn connections_are_counted_by_remote_address() {
        let mut m = Model::default();
        let apps = vec![visit(1, 443, t(10, 1)), visit(1, 443, t(5, 0)), visit(2, 80, t(1, 0))];
        m.apply(Reading { total: t(16, 1), apps, complete: true }, 1.0);
        m.apply(Reading { total: t(4, 0), apps: vec![visit(2, 80, t(4, 0))], complete: true }, 2.0);
        let rows = m.apps[&"curl".into()].sorted_connections(SortBy::Total, true);
        assert_eq!(rows[0].0.unwrap().to_string(), "0.0.0.1:443 TCP");
        assert_eq!((rows[0].1.total, rows[0].1.rate), (t(15, 1), Rate::default()));
        assert_eq!((rows[1].1.total, rows[1].1.rate.rx), (t(5, 0), 2.0));
    }

    #[test]
    fn old_connections_make_room_for_new_ones() {
        let mut m = Model::default();
        for i in 0..2000 {
            m.apply(Reading { total: t(1, 0), apps: vec![visit(i, 443, t(1, 0))], complete: true }, 1.0);
        }
        let app = &m.apps[&"curl".into()];
        assert!(app.connections.len() <= MAX_CONNECTIONS && app.connections.len() > MAX_CONNECTIONS / 2);
        assert_eq!(app.series.total, t(2000, 0));
        let burst = (0..900).map(|i| visit(i, 80, t(1, 0))).collect();
        m.apply(Reading { total: t(900, 0), apps: burst, complete: true }, 1.0);
        assert!(m.apps[&"curl".into()].connections.len() >= 900);
    }

    #[test]
    fn history_is_bounded() {
        let mut m = Model::default();
        for _ in 0..HISTORY + 5 {
            m.apply(reading(t(1, 1), &[("a", t(1, 1))], true), 1.0);
        }
        assert_eq!(m.overall.history.len(), HISTORY);
        assert_eq!(m.apps[&AppId::from("a")].series.history.len(), HISTORY);
    }

    #[test]
    fn quality_weighs_busy_connections_and_ignores_the_local_network() {
        let slow =
            Usage { quality: Quality::new(0.2, 0.02, 0, t(300, 0)), ..visit(0x08080808, 443, t(300, 0)) };
        let fast =
            Usage { quality: Quality::new(0.1, 0.01, 0, t(100, 0)), ..visit(0x01010101, 443, t(100, 0)) };
        let home =
            Usage { quality: Quality::new(0.001, 0.0, 0, t(400, 0)), ..visit(0xc0a80101, 80, t(400, 0)) };
        let udp = visit(0x08080808, 53, t(5, 5));
        let mut m = Model::default();
        m.apply(Reading { apps: vec![slow, fast, home, udp], complete: true, ..Reading::default() }, 1.0);
        assert!((m.overall.quality.latency().unwrap() - 0.175).abs() < 1e-9);
        assert!((m.apps[&"curl".into()].series.quality.latency().unwrap() - 0.088).abs() < 1e-9);
        m.apply(Reading { complete: true, ..Reading::default() }, 1.0);
        assert!(m.overall.quality.latency().is_some()); // The last known value stays,
        assert_eq!(m.overall.latencies.back(), Some(&None)); // but the chart has a gap.
    }

    #[test]
    fn quality_is_rated_by_latency_and_by_enough_lost_data() {
        let rating = |latency, resent, tx| Quality::new(latency, 0.0, resent, t(0, tx)).rating();
        assert_eq!(rating(0.02, 0, 10), Some(Rating::Good));
        assert_eq!(rating(0.02, 10, 10), Some(Rating::Good)); // Too little data to judge.
        assert_eq!(rating(0.02, 20_000, 1_000_000), Some(Rating::Fair));
        assert_eq!(rating(0.02, 90_000, 1_000_000), Some(Rating::Poor));
        assert_eq!(rating(0.25, 0, 10), Some(Rating::Fair));
        assert_eq!(rating(0.5, 0, 10), Some(Rating::Poor));
        assert_eq!(rating(0.0, 0, 10), None);
    }

    #[test]
    fn sorts_by_column_with_stable_ties() {
        let mut m = Model::default();
        m.apply(reading(t(0, 0), &[("b", t(5, 9)), ("a", t(5, 1)), ("C", t(1, 90))], true), 1.0);
        let names = |by, desc| m.sorted(by, desc).iter().map(|r| r.0.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(SortBy::Download, true), ["b", "a", "C"]);
        assert_eq!(names(SortBy::Upload, true), ["C", "b", "a"]);
        assert_eq!(names(SortBy::Name, false), ["a", "b", "C"]);
        assert_eq!(names(SortBy::Total, false), ["a", "b", "C"]);
    }
}
