//! Turns raw readings into rates, history and session totals.

use crate::calls::{self, Calls};
use crate::diagnosis::{Diagnosis, Strain};
use crate::geo::{self, Country, Network, Place};
use crate::quota::Moment;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::ops::AddAssign;
use std::sync::Arc;

/// The chart shows at most this many seconds, so older samples are dropped.
pub const LONGEST_SPAN: f64 = 600.0;

/// Connections remembered per app. The longest idle ones are dropped first.
const MAX_CONNECTIONS: usize = 500;

/// Apps remembered. The longest idle ones are dropped first.
const MAX_APPS: usize = 5000;

/// Programs remembered per app. Few apps consist of more.
const MAX_PROGRAMS: usize = 16;

/// Site names remembered. The oldest are dropped first.
const MAX_SITES: usize = 10_000;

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

impl AddAssign for Rate {
    fn add_assign(&mut self, other: Self) {
        self.rx += other.rx;
        self.tx += other.tx;
    }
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

    /// Everything in here, to send it to another computer.
    pub fn numbers(&self) -> Option<[f64; 5]> {
        let Self { weight, latency, variation, sent, resent } = *self;
        (*self != Self::default()).then_some([weight, latency, variation, sent as f64, resent as f64])
    }

    /// The other way round. `None` when the numbers cannot be true.
    pub fn from_numbers([weight, latency, variation, sent, resent]: [f64; 5]) -> Option<Self> {
        /// More than anybody sends between two measurements.
        const MOST: f64 = 1e15;
        let numbers = [weight, latency, variation, sent, resent];
        let good = numbers.iter().all(|number| (0.0..=MOST).contains(number)) && resent <= sent;
        good.then_some(Self { weight, latency, variation, sent: sent as u64, resent: resent as u64 })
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
        (!self.via.is_empty()).then(|| self.via.join(", "))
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
            Some(starters) => f.pad(&format!("{} via {starters}", self.name)),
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
    /// Zero when the system supplied an IP without a service port.
    pub port: u16,
    pub protocol: Protocol,
}

impl Remote {
    /// A port convention is a hint only. We do not inspect the payload or verify TLS.
    pub fn is_readable(&self) -> bool {
        const HTTP: u16 = 80;
        const TELNET: u16 = 23;
        const MQTT: u16 = 1883;
        let plain = matches!(self.port, HTTP | TELNET | MQTT) && self.protocol == Protocol::Tcp;
        plain && !geo::is_local(self.address)
    }
}

impl fmt::Display for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.port == 0 {
            return write!(f, "{} {}", self.address, self.protocol);
        }
        write!(f, "{} {}", SocketAddr::new(self.address, self.port), self.protocol)
    }
}

/// How a connection leaves this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Route {
    Vpn,
    WiFi,
    Cable,
    Mobile,
}

/// A program that waits for others to connect to it.
#[derive(Clone, Debug)]
pub struct Listener {
    pub owner: Arc<Owner>,
    /// Where it listens. Unspecified means on every address of this computer.
    pub address: IpAddr,
    pub port: u16,
}

/// Who can connect to an open port, as far as the program decides that.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    ThisComputer,
    Network,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenPort {
    pub app: AppId,
    pub path: String,
    /// Distinct listening processes, excluding parents and unknown IDs.
    pub pids: Vec<u32>,
    pub port: u16,
    pub reach: Reach,
}

impl OpenPort {
    pub fn process_label(&self) -> Option<String> {
        let ids = self.pids.iter().map(u32::to_string).collect::<Vec<_>>();
        (!ids.is_empty()).then(|| format!("PID {}", ids.join(", ")))
    }
}

/// One row per app and port. Most programs listen twice, for IPv4 and for IPv6.
fn open_ports(listeners: Vec<Listener>) -> Vec<OpenPort> {
    let mut found: HashMap<(AppId, u16), OpenPort> = HashMap::new();
    for Listener { owner, address, port } in listeners {
        let reach = if address.is_loopback() { Reach::ThisComputer } else { Reach::Network };
        let open = found.entry((owner.app.clone(), port)).or_insert_with(|| OpenPort {
            app: owner.app.clone(),
            path: owner.path.clone(),
            pids: Vec::new(),
            port,
            reach,
        });
        if let Some(&pid) = owner.processes.first().filter(|&&pid| pid != 0) {
            open.pids.push(pid);
        }
        open.reach = open.reach.max(reach);
    }
    for port in found.values_mut() {
        port.pids.sort_unstable();
        port.pids.dedup();
    }
    found.into_values().collect()
}

/// Traffic of one process with one remote address.
#[derive(Clone, Debug, Default)]
pub struct Usage {
    pub owner: Arc<Owner>,
    /// `None` when the system does not tell.
    pub remote: Option<Remote>,
    /// Subset of traffic explicitly identified as UDP with no reported endpoint.
    pub udp_without_peer: Traffic,
    /// `None` when that is not clear.
    pub route: Option<Route>,
    pub traffic: Traffic,
    pub quality: Quality,
}

/// What happened in one interval.
#[derive(Clone, Copy, Debug, Default)]
struct Delta {
    traffic: Traffic,
    udp_without_peer: Traffic,
    quality: Quality,
    route: Option<Route>,
}

impl AddAssign for Delta {
    fn add_assign(&mut self, other: Self) {
        self.traffic += other.traffic;
        self.udp_without_peer += other.udp_without_peer;
        self.quality += other.quality;
        self.route = other.route.or(self.route);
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
    /// Counters of the physical interfaces since they were started.
    pub interfaces: Vec<(String, Traffic)>,
    /// Names that programs looked up, with one of the addresses they got.
    pub sites: Vec<(IpAddr, String)>,
    pub listeners: Vec<Listener>,
    /// Whether the system says that data costs money on the current network, such
    /// as on the hotspot of a phone.
    pub metered: bool,
}

/// One point of a chart.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    pub gap: bool,
    pub rate: Rate,
    /// Latency in seconds. `None` when no TCP connection was active.
    pub latency: Option<f64>,
    /// How long this was measured.
    pub seconds: f64,
}

impl Sample {
    /// Adds traffic of the same moment. The latency of the busier one counts more.
    fn absorb(&mut self, other: &Self) {
        let weight = |sample: &Self| sample.rate.rx + sample.rate.tx;
        self.latency = match (self.latency, other.latency) {
            (Some(a), Some(b)) => {
                let (x, y) = (weight(self), weight(other));
                Some(if x + y > 0.0 { (a * x + b * y) / (x + y) } else { f64::midpoint(a, b) })
            }
            (a, b) => a.or(b),
        };
        self.rate += other.rate;
    }
}

#[derive(Clone, Debug, Default)]
pub struct Series {
    pub rate: Rate,
    pub total: Traffic,
    pub quality: Quality,
    history: VecDeque<Sample>,
    /// Seconds in `history`.
    recorded: f64,
    /// Samples ever taken.
    taken: usize,
}

impl Series {
    fn push(&mut self, delta: Delta, seconds: f64) {
        self.rate = delta.traffic.per(seconds);
        self.total += delta.traffic;
        self.quality.advance(delta.quality);
        self.history.push_back(Sample {
            rate: self.rate,
            latency: delta.quality.latency(),
            seconds,
            gap: false,
        });
        self.recorded += seconds;
        // Keep the sample straddling the cutoff. Dropping it before a shorter
        // interval arrives can make a complete ten-minute window look partial.
        while let Some(oldest) = self.history.front()
            && self.recorded - oldest.seconds >= LONGEST_SPAN
        {
            self.recorded -= oldest.seconds;
            self.history.pop_front();
        }
        self.taken += 1;
    }

    /// Adds what was measured at the same time for something else.
    fn absorb(&mut self, other: &Self) {
        self.rate += other.rate;
        self.total += other.total;
        self.quality += other.quality;
        self.recorded = self.recorded.max(other.recorded);
        self.taken = self.taken.max(other.taken);
        // Both end now, but one may have begun earlier.
        let missing = other.history.len().saturating_sub(self.history.len());
        for sample in other.history.iter().take(missing).rev() {
            self.history.push_front(Sample { rate: Rate::default(), latency: None, ..*sample });
        }
        for (sum, sample) in self.history.iter_mut().rev().zip(other.history.iter().rev()) {
            sum.absorb(sample);
        }
    }

    /// Bytes moved in the last `span` seconds, and the seconds there are data for.
    pub fn moved(&self, span: f64) -> (Rate, f64) {
        let (mut sum, mut age) = (Rate::default(), 0.0);
        for sample in self.history.iter().rev() {
            if age >= span {
                break;
            }
            sum.rx += sample.rate.rx * sample.seconds;
            sum.tx += sample.rate.tx * sample.seconds;
            age += sample.seconds;
        }
        (sum, age)
    }

    /// Intersect samples with a range of ages, in seconds. A partial sample
    /// contributes in proportion to the duration of the overlap.
    fn interval(&self, from: f64, until: f64) -> impl Iterator<Item = Sample> + '_ {
        let mut age = 0.;
        self.history
            .iter()
            .rev()
            .map_while(move |sample| {
                if age >= until {
                    return None;
                }
                let start = age;
                age += sample.seconds;
                Some(Sample { seconds: age.min(until) - start.max(from), ..*sample })
            })
            .filter(|sample| sample.seconds > 0.)
    }

    pub(crate) fn rate_during(&self, from: f64, seconds: f64) -> Rate {
        let mut rate = Rate::default();
        for sample in self.interval(from, from + seconds) {
            let fraction = sample.seconds / seconds;
            rate.rx += sample.rate.rx * fraction;
            rate.tx += sample.rate.tx * fraction;
        }
        rate
    }

    /// Two contiguous, equal-length periods. Missing data is not silence.
    pub(crate) fn upload_windows(&self) -> Option<(f64, f64)> {
        if self.recorded < 600. || self.interval(0., 600.).any(|sample| sample.gap) {
            return None;
        }
        Some(self.observed_uploads())
    }

    /// Uploaded bytes in each five-minute window. An app may first appear in
    /// the second window, so check continuity against the overall series first.
    pub(crate) fn observed_uploads(&self) -> (f64, f64) {
        let bytes = |from| self.interval(from, from + 300.).map(|s| s.rate.tx * s.seconds).sum();
        (bytes(0.), bytes(300.))
    }

    fn crop(&mut self, from: f64, until: f64, duration: f64) {
        let mut history = VecDeque::new();
        let (mut rx, mut tx) = (0., 0.);
        for sample in self.interval(from, until) {
            history.push_front(sample);
            rx += sample.rate.rx * sample.seconds;
            tx += sample.rate.tx * sample.seconds;
        }
        self.history = history;
        self.recorded = self.history.iter().map(|s| s.seconds).sum();
        self.taken = self.history.len();
        self.total = Traffic { rx: rx.round() as u64, tx: tx.round() as u64 };
        self.rate = Rate { rx: rx / duration, tx: tx / duration };
    }

    /// The highest speed in each direction, as long as the history reaches.
    pub fn peak(&self) -> Rate {
        self.history.iter().fold(Rate::default(), |peak, sample| Rate {
            rx: peak.rx.max(sample.rate.rx),
            tx: peak.tx.max(sample.rate.tx),
        })
    }

    /// The last `span` seconds as at most about `most` points, newest first,
    /// each with its age in seconds. Neighbors are averaged when there are more.
    /// They are grouped by their number, so a group stays the same over time.
    pub fn recent(&self, span: f64, most: usize) -> Vec<(f64, Sample)> {
        let mut age = 0.0;
        let recent = self.history.iter().rev().take_while(|sample| {
            let shown = age <= span;
            age += sample.seconds;
            shown
        });
        let recent: Vec<Sample> = recent.copied().collect();
        self.group_recent(&recent, most)
    }

    /// Bars show intervals. Unlike a line chart they need no extra point
    /// at the left boundary, which could skew the scale or the oldest bar.
    pub(crate) fn minute_bars(&self, most: usize) -> Vec<(f64, Sample)> {
        let recent: Vec<_> = self.interval(0., 60.).collect();
        self.group_recent(&recent, most)
    }

    fn group_recent(&self, recent: &[Sample], most: usize) -> Vec<(f64, Sample)> {
        let size = recent.len().div_ceil(most.max(1)).max(1);
        // The newest group may still be growing.
        let first = (self.taken % size).min(recent.len());
        let (newest, rest) = recent.split_at(first);
        let mut age = 0.0;
        [newest]
            .into_iter()
            .chain(rest.chunks(size))
            .filter(|group| !group.is_empty())
            .flat_map(|group| group.chunk_by(|a, b| a.gap == b.gap))
            .map(|group| {
                let point = (age, average(group));
                age += point.1.seconds;
                point
            })
            .collect()
    }
}

fn average(group: &[Sample]) -> Sample {
    let mean = |value: fn(&Sample) -> Option<f64>| {
        let (sum, seconds) = group
            .iter()
            .filter_map(|sample| Some((value(sample)? * sample.seconds, sample.seconds)))
            .fold((0.0, 0.0), |sum, one| (sum.0 + one.0, sum.1 + one.1));
        (seconds > 0.0).then_some(sum / seconds)
    };
    Sample {
        gap: group[0].gap,
        rate: Rate {
            rx: mean(|sample| Some(sample.rate.rx)).unwrap_or(0.0),
            tx: mean(|sample| Some(sample.rate.tx)).unwrap_or(0.0),
        },
        latency: mean(|sample| sample.latency),
        seconds: group.iter().map(|sample| sample.seconds).sum(),
    }
}

/// Names of the sites behind addresses.
#[derive(Clone, Debug, Default)]
struct Sites {
    names: HashMap<IpAddr, Arc<str>>,
    order: VecDeque<IpAddr>,
}

impl Sites {
    fn add(&mut self, address: IpAddr, name: &str) {
        if self.names.insert(address, name.into()).is_none() {
            self.order.push_back(address);
        }
        if self.order.len() > MAX_SITES
            && let Some(oldest) = self.order.pop_front()
        {
            self.names.remove(&oldest);
        }
    }
}

/// Traffic with one remote address.
#[derive(Clone, Debug, Default)]
pub struct Connection {
    /// Included in total. A missing endpoint can also have other causes.
    pub udp_without_peer: Traffic,
    /// One bit for each of the last 60 seconds, newest at the right.
    pub activity: u64,
    pub rate: Rate,
    pub total: Traffic,
    pub quality: Quality,
    /// Name of the site, if known. One address can serve many sites, so the
    /// first name stays.
    pub site: Option<Arc<str>>,
    /// The way it took last.
    pub route: Option<Route>,
    /// First and last nonempty samples on the viewer's clock, when available.
    pub(crate) observed: Option<(Moment, Moment)>,
    /// Readings since the last traffic.
    idle: u32,
    /// The lowest latency so far, and how often it was measured.
    best: f64,
    measured: u32,
}

impl Connection {
    fn observe(&mut self, now: Moment) {
        self.observed.get_or_insert((now, now)).1 = now;
    }

    /// Adds the traffic of another program with the same address.
    fn absorb(&mut self, other: &Self) {
        self.activity |= other.activity;
        self.udp_without_peer += other.udp_without_peer;
        self.rate += other.rate;
        self.total += other.total;
        self.quality += other.quality;
        if let Some((first, last)) = other.observed {
            let (start, end) = self.observed.get_or_insert((first, last));
            *start = std::cmp::min_by_key(*start, first, |at| at.number());
            *end = std::cmp::max_by_key(*end, last, |at| at.number());
        }
        if self.site.is_none() {
            self.site.clone_from(&other.site);
        }
        if self.route.is_none() || (other.idle < self.idle && other.route.is_some()) {
            self.route = other.route;
        }
        self.idle = self.idle.min(other.idle);
    }

    /// Compares the latency with the best one. The first few say little.
    fn strain(&mut self, quality: &Quality, strain: &mut Strain) {
        const FEW: u32 = 3;
        let Some(latency) = quality.latency() else { return };
        self.best = if self.measured == 0 { latency } else { self.best.min(latency) };
        self.measured = self.measured.saturating_add(1);
        if self.measured > FEW {
            strain.add(quality.weight, latency, self.best);
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct AppTraffic {
    /// Where its programs are.
    pub paths: Vec<String>,
    pub series: Series,
    pub connections: HashMap<Option<Remote>, Connection>,
}

impl AppTraffic {
    fn push(
        &mut self,
        deltas: HashMap<Option<Remote>, Delta>,
        sites: &Sites,
        seconds: f64,
        ticks: u32,
        now: Option<Moment>,
        strain: &mut Strain,
    ) {
        let mut sum = Delta::default();
        for connection in self.connections.values_mut() {
            connection.activity = connection.activity.checked_shl(ticks).unwrap_or(0);
            connection.rate = Rate::default();
            connection.idle += 1;
        }
        for (remote, delta) in deltas {
            sum += delta;
            if !delta.traffic.is_zero() {
                let connection = self.connections.entry(remote).or_default();
                if let Some(now) = now {
                    connection.observe(now);
                }
                connection.activity |= 1;
                connection.rate = delta.traffic.per(seconds);
                connection.total += delta.traffic;
                connection.udp_without_peer += delta.udp_without_peer;
                connection.quality.advance(delta.quality);
                connection.idle = 0;
                connection.route = delta.route.or(connection.route);
                if remote.is_some_and(|remote| !geo::is_local(remote.address)) {
                    connection.strain(&delta.quality, strain);
                }
                if connection.site.is_none() {
                    connection.site = remote.and_then(|remote| sites.names.get(&remote.address).cloned());
                }
            }
        }
        self.series.push(sum, seconds);
        drop_idle(&mut self.connections, MAX_CONNECTIONS, |connection| connection.idle);
    }

    /// Readings since the last traffic.
    fn idle(&self) -> u32 {
        self.connections.values().map(|connection| connection.idle).min().unwrap_or(u32::MAX)
    }

    /// Everything that the same program did, no matter what started it.
    pub fn together<'a>(parts: impl IntoIterator<Item = &'a Self>) -> Self {
        let mut parts = parts.into_iter();
        let mut sum = parts.next().cloned().unwrap_or_default();
        for part in parts {
            sum.add_paths(part.paths.clone());
            sum.series.absorb(&part.series);
            for (remote, connection) in &part.connections {
                match sum.connections.get_mut(remote) {
                    Some(known) => known.absorb(connection),
                    None => drop(sum.connections.insert(*remote, connection.clone())),
                }
            }
        }
        sum
    }

    /// Where its first program is, to find the icon.
    pub fn path(&self) -> &str {
        self.paths.first().map_or("", String::as_str)
    }

    /// What the list can be sorted by.
    pub fn numbers(&self) -> (Rate, Traffic, Quality) {
        (self.series.rate, self.series.total, self.series.quality)
    }

    fn add_paths(&mut self, paths: Vec<String>) {
        for path in paths {
            if self.paths.len() < MAX_PROGRAMS && !self.paths.contains(&path) {
                self.paths.push(path);
            }
        }
    }

    /// The ways this app used lately, in a fixed order.
    pub fn routes(&self) -> Vec<Route> {
        const LATELY: u32 = 60;
        let recent = self.connections.iter().filter(|(_, connection)| connection.idle < LATELY);
        let routes = recent.filter_map(|(remote, connection)| {
            let (address, route) = (remote.as_ref()?.address, connection.route?);
            // Devices nearby are never reached through a VPN, and looking for them
            // happens on every interface.
            let nearby = match address {
                IpAddr::V4(v4) => v4.is_multicast() || v4.is_link_local() || v4.is_broadcast(),
                IpAddr::V6(v6) => v6.is_multicast() || v6.is_unicast_link_local(),
            };
            (!nearby && (route == Route::Vpn || !geo::is_local(address))).then_some(route)
        });
        let mut routes: Vec<_> = routes.collect();
        routes.sort_unstable();
        routes.dedup();
        routes
    }

    pub fn sorted_connections(&self, by: SortBy, descending: bool) -> Vec<(Option<Remote>, &Connection)> {
        let mut rows: Vec<_> = self.connections.iter().map(|(remote, c)| (*remote, c)).collect();
        sort(&mut rows, by, descending, |(remote, _)| *remote, |(_, c)| (c.rate, c.total, c.quality));
        rows
    }
}

/// Drops the longest idle entries when there are too many. Those that are busy stay.
fn drop_idle<K, V>(entries: &mut HashMap<K, V>, most: usize, idle: impl Fn(&V) -> u32) {
    if entries.len() > most {
        let mut all: Vec<u32> = entries.values().map(&idle).collect();
        // Leave some room, so this does not run after every reading.
        let (_, limit, _) = all.select_nth_unstable(most / 10 * 9);
        let limit = (*limit).max(1);
        entries.retain(|_, entry| idle(entry) < limit);
    }
}

/// Where traffic goes to or comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum End {
    Unknown,
    LocalNetwork,
    Internet(Place),
}

impl End {
    fn of(remote: Option<Remote>) -> Self {
        match remote {
            None => Self::Unknown,
            Some(remote) if geo::is_local(remote.address) => Self::LocalNetwork,
            Some(remote) => Self::Internet(geo::place(remote.address)),
        }
    }
}

/// Traffic of all apps with one country or network.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flow {
    pub rate: Rate,
    pub total: Traffic,
}

/// How to sum up where the traffic goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grouping {
    Countries,
    Networks,
}

/// One row of such a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Destination {
    /// No remote IP was reported.
    Unknown,
    NoCountry,
    NoNetwork,
    LocalNetwork,
    Country(Country),
    Network(Network),
}

impl End {
    fn group(self, by: Grouping) -> Destination {
        let Self::Internet(Place { country, network }) = self else {
            return if self == Self::Unknown { Destination::Unknown } else { Destination::LocalNetwork };
        };
        let found = match by {
            Grouping::Countries => country.map(Destination::Country),
            Grouping::Networks => network.map(Destination::Network),
        };
        found.unwrap_or(match by {
            Grouping::Countries => Destination::NoCountry,
            Grouping::Networks => Destination::NoNetwork,
        })
    }
}

impl Destination {
    pub(crate) fn for_remote(remote: Option<Remote>, grouping: Grouping) -> Self {
        End::of(remote).group(grouping)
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
    Port,
    Reach,
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub overall: Series,
    pub apps: HashMap<AppId, AppTraffic>,
    pub diagnosis: Diagnosis,
    pub calls: Calls,
    pub ports: Vec<OpenPort>,
    /// Seconds that the totals cover.
    pub measured: f64,
    /// Kept apart from the connections, because old ones are forgotten.
    ends: HashMap<End, Flow>,
    sites: Sites,
}

impl Model {
    /// Only for a frozen traffic chart. Leave this mode before opening
    /// connections and destinations, which have session counters only.
    pub(crate) fn zoom(&mut self, from: f64, until: f64) -> Option<f64> {
        let until = until.min(self.overall.recorded);
        let duration: f64 = self.overall.interval(from, until).filter(|s| !s.gap).map(|s| s.seconds).sum();
        if duration <= 0. {
            return None;
        }
        self.overall.crop(from, until, duration);
        self.apps.retain(|_, app| {
            app.series.crop(from, until, duration);
            !app.series.total.is_zero()
        });
        Some(until - from)
    }

    pub(crate) fn gap(&mut self, seconds: f64) {
        if seconds <= 0. {
            return;
        }
        let seconds = seconds.min(LONGEST_SPAN + 1.);
        for series in std::iter::once(&mut self.overall).chain(self.apps.values_mut().map(|a| &mut a.series))
        {
            series.history.push_back(Sample { gap: true, seconds, ..Sample::default() });
            series.taken += 1;
            series.recorded += seconds;
        }
        self.diagnosis = Diagnosis::default();
        self.calls = Calls::default();
        for app in self.apps.values_mut() {
            // Do not suggest continuity for connections across a lost session.
            for connection in app.connections.values_mut() {
                connection.activity = 0;
            }
        }
    }

    pub fn apply(&mut self, reading: Reading, seconds: f64) {
        self.apply_at(reading, seconds, None);
    }

    pub(crate) fn apply_at(&mut self, reading: Reading, seconds: f64, now: Option<Moment>) {
        let seconds = seconds.max(0.001);
        let ticks = ((self.measured + seconds).floor() - self.measured.floor()) as u32;
        self.measured += seconds;
        let mut deltas: HashMap<AppId, HashMap<Option<Remote>, Delta>> = HashMap::new();
        let mut paths: HashMap<AppId, Vec<String>> = HashMap::new();
        let mut in_calls: HashMap<AppId, Traffic> = HashMap::new();
        let mut attributed = Traffic::default();
        let mut quality = Quality::default();
        self.name_sites(&reading.sites);
        self.ports = open_ports(reading.listeners);
        let mut ends: HashMap<End, Traffic> = HashMap::new();
        for usage in reading.apps {
            attributed += usage.traffic;
            let Owner { app: id, path, .. } = &*usage.owner;
            if !path.is_empty() && !self.apps.get(id).is_some_and(|app| app.paths.contains(path)) {
                paths.entry(id.clone()).or_default().push(path.clone());
            }
            if usage.remote.is_some_and(|remote| calls::carries_call(id, remote)) {
                *in_calls.entry(id.clone()).or_default() += usage.traffic;
            }
            let app = match deltas.get_mut(&usage.owner.app) {
                Some(app) => app,
                None => deltas.entry(usage.owner.app.clone()).or_default(),
            };
            let Usage { traffic, quality: measured, route, .. } = usage;
            if !traffic.is_zero() {
                *ends.entry(End::of(usage.remote)).or_default() += traffic;
            }
            *app.entry(usage.remote).or_default() +=
                Delta { traffic, quality: measured, route, udp_without_peer: usage.udp_without_peer };
            // Devices at home answer at once and would hide a slow internet connection.
            if usage.remote.is_some_and(|remote| !geo::is_local(remote.address)) {
                quality += usage.quality;
            }
        }
        if !reading.complete {
            let rest = reading.total.saturating_sub(attributed);
            *deltas.entry(UNATTRIBUTED.into()).or_default().entry(None).or_default() +=
                Delta { traffic: rest, ..Delta::default() };
            if !rest.is_zero() {
                *ends.entry(End::Unknown).or_default() += rest;
            }
        }
        self.ends.values_mut().for_each(|flow| flow.rate = Rate::default());
        for (end, traffic) in ends {
            let flow = self.ends.entry(end).or_default();
            flow.rate = traffic.per(seconds);
            flow.total += traffic;
        }

        self.overall.push(Delta { traffic: reading.total, quality, ..Delta::default() }, seconds);
        let mut strain = Strain::new(quality.sent, quality.resent);
        for (id, app) in &mut self.apps {
            app.add_paths(paths.remove(id).unwrap_or_default());
            app.push(deltas.remove(id).unwrap_or_default(), &self.sites, seconds, ticks, now, &mut strain);
        }
        for (id, delta) in deltas {
            if delta.values().any(|delta| !delta.traffic.is_zero()) {
                let mut app = AppTraffic::default();
                app.add_paths(paths.remove(&id).unwrap_or_default());
                app.push(delta, &self.sites, seconds, ticks, now, &mut strain);
                self.apps.insert(id, app);
            }
        }
        drop_idle(&mut self.apps, MAX_APPS, AppTraffic::idle);
        self.calls.update(&in_calls, seconds);
        self.diagnosis.update(&self.overall, &self.apps, strain, seconds);
    }

    /// Names addresses, also those of connections that are already listed.
    pub fn name_sites(&mut self, sites: &[(IpAddr, String)]) {
        if sites.is_empty() {
            return;
        }
        for (address, name) in sites {
            self.sites.add(*address, name);
        }
        let connections = self.apps.values_mut().flat_map(|app| &mut app.connections);
        for (remote, connection) in connections.filter(|(_, connection)| connection.site.is_none()) {
            connection.site = remote.and_then(|remote| self.sites.names.get(&remote.address).cloned());
        }
    }

    /// Forgets totals and connections. Measuring continues.
    pub fn reset(&mut self) {
        *self = Self { sites: std::mem::take(&mut self.sites), ..Self::default() };
    }

    /// Files of all programs.
    pub fn programs(&self) -> impl Iterator<Item = &String> {
        self.apps.values().flat_map(|app| &app.paths).filter(|path| !path.is_empty())
    }

    /// Whether a VPN carries traffic of any app.
    pub fn uses_vpn(&self) -> bool {
        self.apps.values().any(|app| app.routes().contains(&Route::Vpn))
    }

    /// Open ports in display order.
    pub fn sorted_ports(&self, by: SortBy, descending: bool) -> Vec<&OpenPort> {
        let mut rows: Vec<_> = self.ports.iter().collect();
        rows.sort_by_cached_key(|open| (open.app.name.to_lowercase(), open.app.clone(), open.port));
        // Sorting keeps the order of equal rows.
        let compare = |a: &OpenPort, b: &OpenPort| match by {
            SortBy::Port => a.port.cmp(&b.port),
            SortBy::Reach => a.reach.cmp(&b.reach),
            _ => a.app.name.to_lowercase().cmp(&b.app.name.to_lowercase()),
        };
        rows.sort_by(|a, b| if descending { compare(b, a) } else { compare(a, b) });
        rows
    }

    /// Where the traffic of all apps goes, in display order. `name` is what a row is
    /// called.
    pub fn destinations(
        &self,
        grouping: Grouping,
        by: SortBy,
        descending: bool,
        name: impl Fn(&Destination) -> String,
    ) -> Vec<(Destination, Flow)> {
        let mut found: HashMap<Destination, Flow> = HashMap::new();
        for (end, flow) in &self.ends {
            let sum = found.entry(end.group(grouping)).or_default();
            sum.total += flow.total;
            sum.rate += flow.rate;
        }
        sorted_destinations(found, by, descending, name)
    }

    /// Limit the breakdown to the selected program's retained connections.
    pub(crate) fn app_destinations(
        app: &AppTraffic,
        grouping: Grouping,
        by: SortBy,
        descending: bool,
        name: impl Fn(&Destination) -> String,
    ) -> Vec<(Destination, Flow)> {
        let mut found: HashMap<Destination, Flow> = HashMap::new();
        for (&remote, connection) in &app.connections {
            let sum = found.entry(Destination::for_remote(remote, grouping)).or_default();
            sum.total += connection.total;
            sum.rate += connection.rate;
        }
        sorted_destinations(found, by, descending, name)
    }

    /// Apps in display order.
    pub fn sorted(&self, by: SortBy, descending: bool) -> Vec<(&AppId, &AppTraffic)> {
        let mut rows: Vec<_> = self.apps.iter().collect();
        sort(&mut rows, by, descending, |(id, _)| (id.name.to_lowercase(), *id), |(_, app)| app.numbers());
        rows
    }
}

fn sorted_destinations(
    found: HashMap<Destination, Flow>,
    by: SortBy,
    descending: bool,
    name: impl Fn(&Destination) -> String,
) -> Vec<(Destination, Flow)> {
    let mut rows: Vec<_> = found.into_iter().collect();
    rows.sort_by_cached_key(|(destination, _)| name(destination).to_lowercase());
    let numbers = |(_, flow): &(_, Flow)| (flow.rate, flow.total, Quality::default());
    sort(&mut rows, by, descending, |(destination, _)| name(destination).to_lowercase(), numbers);
    rows
}

/// Ties fall back to session total, then name, so idle rows do not jump around
/// between refreshes.
pub fn sort<T, N: Ord>(
    rows: &mut [T],
    by: SortBy,
    descending: bool,
    name: impl Fn(&T) -> N,
    numbers: impl Fn(&T) -> (Rate, Traffic, Quality),
) {
    // Rows without a value go last either way.
    let missing = if descending { -1.0 } else { f64::INFINITY };
    let compare = |a: Option<f64>, b: Option<f64>| a.unwrap_or(missing).total_cmp(&b.unwrap_or(missing));
    rows.sort_by(|a, b| {
        let ((a_rate, a_total, a_quality), (b_rate, b_total, b_quality)) = (numbers(a), numbers(b));
        let names = || name(a).cmp(&name(b));
        let primary = match by {
            SortBy::Name | SortBy::Port | SortBy::Reach => names(),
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
        Reading { total, apps, complete, ..Reading::default() }
    }

    #[test]
    fn the_same_program_can_be_summed_up() {
        let via = |starter: &str| AppId { name: "git".into(), via: vec![starter.into()] };
        let usage = |app: AppId, path: &str, last: u8, rx, latency| Usage {
            owner: Arc::new(Owner { app, path: path.into(), ..Owner::default() }),
            remote: Some(Remote { address: [8, 8, 8, last].into(), port: 443, protocol: Protocol::Tcp }),
            quality: Quality::new(latency, 0.0, 0, t(rx, 0)),
            traffic: t(rx, 0),
            ..Usage::default()
        };
        let mut m = Model::default();
        let mut measure = |apps| m.apply(Reading { apps, complete: true, ..Reading::default() }, 1.0);
        measure(vec![usage(via("a"), "/a/git", 8, 100, 0.1)]);
        measure(vec![usage(via("a"), "/a/git", 8, 300, 0.1), usage(via("b"), "/b/git", 8, 100, 0.5)]);
        measure(vec![usage(via("b"), "/b/git", 4, 50, 0.5)]);
        let sum = AppTraffic::together(m.sorted(SortBy::Total, true).into_iter().map(|(_, app)| app));
        assert_eq!((sum.series.total, sum.series.rate), (t(550, 0), Rate { rx: 50.0, tx: 0.0 }));
        assert_eq!(sum.paths, ["/a/git", "/b/git"]);
        assert_eq!(sum.connections.len(), 2);
        assert_eq!(sum.connections.values().map(|c| c.total.rx).max(), Some(500));
        let points = sum.series.recent(60.0, 60);
        assert_eq!(points.iter().map(|(_, s)| s.rate.rx).collect::<Vec<_>>(), [50.0, 400.0, 100.0]);
        assert!((points[1].1.latency.unwrap() - 0.2).abs() < 1e-9);
        // The order does not matter, although one of them began later.
        let other = AppTraffic::together(m.sorted(SortBy::Total, false).into_iter().map(|(_, app)| app));
        assert_eq!(other.series.recent(60.0, 60), points);
    }

    #[test]
    fn sums_up_countries_and_networks() {
        let usage = |address: Option<&str>, rx| {
            let address = address.map(|address| address.parse().unwrap());
            let remote = address.map(|address| Remote { address, port: 443, protocol: Protocol::Tcp });
            Usage { remote, traffic: t(rx, 0), ..Usage::default() }
        };
        let apps = vec![
            usage(Some("8.8.8.8"), 50),
            usage(Some("8.8.4.4"), 10),
            usage(Some("193.140.0.1"), 30),
            usage(Some("192.168.1.5"), 5),
            usage(None, 1),
            usage(Some("9.9.9.9"), 0),
        ];
        let mut model = Model::default();
        // Four bytes are missing, because the system did not say whose they are.
        model.apply(Reading { total: t(100, 0), apps, ..Reading::default() }, 2.0);
        let list = |model: &Model, grouping| {
            let name = |destination: &Destination| format!("{destination:?}");
            let rows = model.destinations(grouping, SortBy::Total, true, name).into_iter();
            rows.map(|(to, flow)| (to, flow.total.rx, flow.rate.rx)).collect::<Vec<_>>()
        };
        let country = |code: &[u8; 2]| Destination::Country(Country::by_code(*code).unwrap());
        let rest = [(Destination::LocalNetwork, 5, 2.5), (Destination::Unknown, 5, 2.5)];
        let countries = list(&model, Grouping::Countries);
        assert_eq!(countries[..2], [(country(b"US"), 60, 30.0), (country(b"TR"), 30, 15.0)]);
        assert_eq!(countries[2..], rest);
        let networks = list(&model, Grouping::Networks);
        assert!(matches!(networks[0], (Destination::Network(google), 60, _) if google.number == 15169));
        assert_eq!(networks[2..], rest);
        // Quiet rows stay, without a speed.
        model.apply(Reading { complete: true, ..Reading::default() }, 1.0);
        assert_eq!(list(&model, Grouping::Countries)[0], (country(b"US"), 60, 0.0));
        model.reset();
        assert!(list(&model, Grouping::Countries).is_empty());
    }

    #[test]
    fn knows_the_way_of_each_app() {
        let usage = |name: &str, address: &str, route| Usage {
            owner: Arc::new(Owner::from(name)),
            remote: Some(Remote { address: address.parse().unwrap(), port: 1, protocol: Protocol::Udp }),
            route,
            traffic: t(5, 5),
            ..Usage::default()
        };
        let mut model = Model::default();
        let apps = vec![
            usage("browser", "1.1.1.1", Some(Route::WiFi)),
            usage("browser", "9.9.9.9", None),
            // Asking every interface for printers does not mean that a VPN is used.
            usage("browser", "224.0.0.251", Some(Route::Vpn)),
            usage("browser", "192.168.1.9", Some(Route::Cable)),
        ];
        model.apply(Reading { apps, complete: true, ..Reading::default() }, 1.0);
        assert_eq!(model.apps[&AppId::from("browser")].routes(), [Route::WiFi]);
        assert!(!model.uses_vpn());
        // Company addresses look local, but are far away.
        let apps = vec![usage("browser", "10.1.2.3", Some(Route::Vpn))];
        model.apply(Reading { apps, complete: true, ..Reading::default() }, 1.0);
        assert_eq!(model.apps[&AppId::from("browser")].routes(), [Route::Vpn, Route::WiFi]);
        assert!(model.uses_vpn());
    }

    #[test]
    fn ports_keep_distinct_listening_pids_without_parents() {
        let listeners = [4, 0, 7, 4].map(|pid| Listener {
            owner: Arc::new(Owner { processes: vec![pid, 9], ..Owner::from("app") }),
            address: [0; 4].into(),
            port: 8080,
        });
        let rows = open_ports(listeners.into());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].process_label().as_deref(), Some("PID 4, 7"));
    }

    #[test]
    fn ports_are_listed_once_with_the_widest_reach() {
        let listener = |name: &str, address: &str, port| Listener {
            owner: Arc::new(Owner::from(name)),
            address: address.parse().unwrap(),
            port,
        };
        let listeners = vec![
            listener("web", "127.0.0.1", 80),
            listener("web", "::", 80),
            listener("db", "::1", 5432),
            listener("Db", "10.0.0.2", 99),
        ];
        let mut model = Model::default();
        model.apply(Reading { listeners, complete: true, ..Reading::default() }, 1.0);
        let ports = |by, descending| -> Vec<u16> {
            model.sorted_ports(by, descending).iter().map(|open| open.port).collect()
        };
        assert_eq!(ports(SortBy::Reach, true), [99, 80, 5432]);
        assert_eq!(ports(SortBy::Reach, false), [5432, 99, 80]);
        assert_eq!(ports(SortBy::Port, false), [80, 99, 5432]);
        assert_eq!(ports(SortBy::Name, true)[0], 80);
        model.apply(Reading { complete: true, ..Reading::default() }, 1.0);
        assert!(model.ports.is_empty());
    }

    #[test]
    fn rates_use_elapsed_time_and_totals_accumulate() {
        let mut m = Model::default();
        m.apply(reading(t(4000, 200), &[("curl", t(4000, 200))], true), 2.0);
        m.apply(reading(t(1000, 0), &[("curl", t(1000, 0))], true), 1.0);
        let curl = &m.apps[&AppId::from("curl")].series;
        assert_eq!(curl.history[0].rate, Rate { rx: 2000.0, tx: 100.0 });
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
        m.apply(Reading { total: t(3, 0), apps, complete: true, ..Reading::default() }, 1.0);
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
        m.apply(Reading { total: t(16, 1), apps, complete: true, ..Reading::default() }, 1.0);
        let apps = vec![visit(2, 80, t(4, 0))];
        m.apply(Reading { total: t(4, 0), apps, complete: true, ..Reading::default() }, 2.0);
        let rows = m.apps[&"curl".into()].sorted_connections(SortBy::Total, true);
        assert_eq!(rows[0].0.unwrap().to_string(), "0.0.0.1:443 TCP");
        assert_eq!((rows[0].1.total, rows[0].1.rate), (t(15, 1), Rate::default()));
        assert_eq!((rows[1].1.total, rows[1].1.rate.rx), (t(5, 0), 2.0));
    }

    #[test]
    fn old_apps_make_room_for_new_ones() {
        let mut m = Model::default();
        for round in 0..14 {
            let names: Vec<String> = (0..500).map(|number| format!("{round}-{number}")).collect();
            let mut apps: Vec<_> = names.iter().map(|name| (&name[..], t(1, 0))).collect();
            apps.push(("busy", t(1, 0)));
            m.apply(reading(t(501, 0), &apps, true), 1.0);
        }
        assert!(m.apps.len() <= MAX_APPS && m.apps.len() > MAX_APPS / 2, "{}", m.apps.len());
        assert!(m.apps.contains_key(&"13-0".into()) && !m.apps.contains_key(&"0-0".into()));
        assert_eq!(m.apps[&"busy".into()].series.total, t(14, 0));
        assert_eq!(m.overall.total, t(14 * 501, 0));
    }

    #[test]
    fn old_connections_make_room_for_new_ones() {
        let mut m = Model::default();
        for i in 0..2000 {
            let apps = vec![visit(i, 443, t(1, 0))];
            m.apply(Reading { total: t(1, 0), apps, complete: true, ..Reading::default() }, 1.0);
        }
        let app = &m.apps[&"curl".into()];
        assert!(app.connections.len() <= MAX_CONNECTIONS && app.connections.len() > MAX_CONNECTIONS / 2);
        assert_eq!(app.series.total, t(2000, 0));
        let burst = (0..900).map(|i| visit(i, 80, t(1, 0))).collect();
        m.apply(Reading { total: t(900, 0), apps: burst, complete: true, ..Reading::default() }, 1.0);
        assert!(m.apps[&"curl".into()].connections.len() >= 900);
    }

    #[test]
    fn zoom_uses_elapsed_time_and_excludes_missing_intervals() {
        let mut model = Model::default();
        let reading = |rx| Reading { total: Traffic { rx, tx: 0 }, ..Reading::default() };
        model.apply(reading(200), 2.);
        model.gap(3.);
        model.apply(reading(600), 3.);
        assert_eq!(model.overall.rate_during(2., 5.).rx, 60.);
        assert_eq!(model.zoom(3., 6.), None);
        assert_eq!(model.zoom(2., 7.), Some(5.));
        assert_eq!(model.overall.total.rx, 300);
        assert_eq!(model.overall.rate.rx, 150.);
        assert!(model.overall.recent(5., 1).iter().any(|(_, s)| s.gap));
    }

    #[test]
    fn upload_windows_keep_partial_samples_at_both_boundaries() {
        let mut model = Model::default();
        for (seconds, tx) in [(301., 301), (300., 600), (1., 3)] {
            model.apply(reading(t(0, tx), &[], true), seconds);
        }
        // The oldest two seconds expired. One second of the middle
        // sample belongs to the previous window and 299 to the current.
        assert_eq!(model.overall.upload_windows(), Some((601., 301.)));
    }

    #[test]
    fn history_is_bounded() {
        let mut m = Model::default();
        for _ in 0..1000 {
            m.apply(reading(t(1, 1), &[("a", t(1, 1))], true), 1.0);
        }
        assert!((600..=602).contains(&m.overall.history.len()));
        assert_eq!(m.apps[&AppId::from("a")].series.history.len(), m.overall.history.len());
    }

    #[test]
    fn minute_bars_ignore_expired_peaks_before_grouping() {
        for seconds in [0.5, 1., 2., 5.] {
            let mut model = Model::default();
            model.apply(reading(t(1_000_000, 0), &[], true), seconds);
            let n = (60. / seconds) as usize;
            for _ in 0..n {
                model.apply(reading(t(100, 0), &[], true), seconds);
            }
            assert_eq!(model.overall.minute_bars(120).len(), n);
            for most in [24, 120] {
                let bars = model.overall.minute_bars(most);
                assert!(bars.iter().all(|(age, s)| *age < 60. && s.rate.rx == 100. / seconds));
                assert_eq!(bars.iter().map(|(_, s)| s.seconds).sum::<f64>(), 60.);
            }
        }
    }

    #[test]
    fn long_histories_are_averaged_in_steady_groups() {
        let mut m = Model::default();
        let mut push = |rx: u64| {
            m.apply(reading(t(rx, 0), &[], true), 0.5);
            m.overall.recent(3.0, 4)
        };
        let points = (1..=9).map(&mut push).last().unwrap();
        // 7 samples fit into 3 seconds, in pairs: 9, then 8 and 7, and so on.
        let rates: Vec<_> = points.iter().map(|(age, sample)| (*age, sample.rate.rx)).collect();
        assert_eq!(rates, [(0.0, 18.0), (0.5, 15.0), (1.5, 11.0), (2.5, 7.0)]);
        let next = push(10);
        assert_eq!((next[0].1.rate.rx, next[1].1.rate.rx), (19.0, 15.0));
    }

    #[test]
    fn sites_are_named_early_or_late() {
        let mut m = Model::default();
        let visits = |sites: &[(u32, &str)]| Reading {
            apps: vec![visit(1, 443, t(1, 0)), visit(2, 443, t(1, 0))],
            complete: true,
            sites: sites.iter().map(|(ip, name)| (IpAddr::V4((*ip).into()), (*name).into())).collect(),
            ..Reading::default()
        };
        m.apply(visits(&[(1, "one.example")]), 1.0);
        let name = |m: &Model, ip: u32| {
            let remote = visit(ip, 443, t(0, 0)).remote;
            m.apps[&"curl".into()].connections[&remote].site.as_deref().map(str::to_owned)
        };
        assert_eq!((name(&m, 1).as_deref(), name(&m, 2)), (Some("one.example"), None));
        m.apply(visits(&[(1, "other.example"), (2, "two.example")]), 1.0);
        assert_eq!(name(&m, 1).as_deref(), Some("one.example"));
        assert_eq!(name(&m, 2).as_deref(), Some("two.example"));
        m.reset();
        assert!(m.apps.is_empty() && m.sites.names.len() == 2);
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
        assert_eq!(m.overall.recent(0.0, 1)[0].1.latency, None); // but the chart has a gap.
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
