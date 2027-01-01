//! Live health uses the last minute. Keep only aggregate quality and route data in this
//! window, without endpoints, names or network identifiers. No worker here.
use super::{App, IpCheck, Moment, outages::Day};
use crate::geo;
use crate::model::{Quality, Rating, Reading, Route};
use std::collections::VecDeque;

const MINUTES: i64 = 24 * 60;
const BARS: usize = 48;
pub(super) const ROUTES: [Route; 4] = [Route::Vpn, Route::WiFi, Route::Cable, Route::Mobile];

#[derive(Default)]
struct Second {
    at: i64,
    quality: Quality,
    vpn_bytes: u64,
    direct_bytes: u64,
    wifi: bool,
}

#[derive(Default)]
struct Minute {
    at: i64,
    quality: Quality,
    routes: [Quality; 4],
}

#[derive(Default)]
pub(super) struct Health {
    recent: VecDeque<Second>,
    day: VecDeque<Minute>,
}

pub(super) struct Comparison {
    pub bars: Vec<Option<u64>>,
    pub routes: [Quality; 4],
    pub direct: Quality,
    pub all: Quality,
}

impl Health {
    pub(super) fn record(&mut self, now: Moment, reading: &Reading) {
        let at = now.number();
        let minute = at.div_euclid(60);
        // A local clock rollback must not bring old measurements back to life.
        if self.recent.back().is_some_and(|s| s.at > at) {
            *self = Self::default();
        }
        while self.recent.front().is_some_and(|s| at - s.at >= 60) {
            self.recent.pop_front();
        }
        while self.day.front().is_some_and(|m| minute - m.at >= MINUTES) {
            self.day.pop_front();
        }
        if self.recent.back().is_none_or(|s| s.at != at) {
            self.recent.push_back(Second { at, ..Second::default() });
        }
        if self.day.back().is_none_or(|m| m.at != minute) {
            self.day.push_back(Minute { at: minute, ..Minute::default() });
        }
        let (Some(s), Some(m)) = (self.recent.back_mut(), self.day.back_mut()) else { return };
        for usage in &reading.apps {
            if usage.traffic.is_zero() || !usage.remote.is_some_and(|r| !geo::is_local(r.address)) {
                continue;
            }
            s.quality += usage.quality;
            m.quality += usage.quality;
            if let Some(route) = usage.route
                && let Some(i) = ROUTES.iter().position(|&r| r == route)
            {
                m.routes[i] += usage.quality;
                if route == Route::Vpn {
                    s.vpn_bytes += usage.traffic.sum();
                } else {
                    s.direct_bytes += usage.traffic.sum();
                    s.wifi |= route == Route::WiFi;
                }
            }
        }
    }

    pub(super) fn compare(&self, now: Moment) -> Comparison {
        let mut bars = [Quality::default(); BARS];
        let mut all = Quality::default();
        let mut routes = [Quality::default(); 4];
        for m in &self.day {
            let age = now.number().div_euclid(60) - m.at;
            if !(0..MINUTES).contains(&age) {
                continue;
            }
            bars[BARS - 1 - age as usize / 30] += m.quality;
            all += m.quality;
            for (sum, sample) in routes.iter_mut().zip(m.routes) {
                *sum += sample;
            }
        }
        // Split tunnels can contribute to both groups at once. Never count
        // an unclassified connection as evidence of a direct route.
        let mut direct = Quality::default();
        for (route, sample) in ROUTES.into_iter().zip(routes) {
            if route != Route::Vpn {
                direct += sample;
            }
        }
        let bars = bars.iter().map(|q| q.latency().map(|v| (v * 1e6).round() as u64)).collect();
        Comparison { bars, routes, direct, all }
    }
}

/// Times in seconds, gateway loss in percent and TCP retransmissions as a fraction.
#[derive(Default)]
pub(super) struct Summary {
    pub score: Option<u8>,
    pub measured: u8,
    pub applicable: u8,
    pub latency: Option<f64>,
    pub jitter: Option<f64>,
    pub resent: Option<f64>,
    pub gateway: Option<f64>,
    pub loss: Option<f64>,
    pub dns: Option<f64>,
    pub dns_failed: bool,
    pub wifi: Option<i16>,
    pub vpn_bytes: u64,
    pub direct_bytes: u64,
    pub rating: Option<Rating>,
    pub online: Option<bool>,
    pub penalties: Penalties,
}

#[derive(Default)]
pub(super) struct Penalties {
    pub latency: u8,
    pub jitter: u8,
    pub resent: u8,
    pub gateway: u8,
    pub loss: u8,
    pub dns: u8,
    pub wifi: u8,
    pub connectivity: u8,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Delay {
    Gateway,
    Beyond,
}

impl Summary {
    fn rate(&mut self, wifi_traffic: bool) {
        // Count only signals used by the scoring rules. A silent gateway
        // cannot distinguish ICMP filtering from real packet loss.
        let checks = [
            self.latency.is_some(),
            self.jitter.is_some(),
            self.resent.is_some(),
            self.gateway.is_some(),
            self.loss.is_some_and(|loss| loss < 100.),
            self.dns.is_some() || self.dns_failed,
            self.online.is_some(),
        ];
        self.applicable = checks.len() as u8 + u8::from(wifi_traffic);
        self.measured =
            checks.into_iter().map(u8::from).sum::<u8>() + u8::from(wifi_traffic && self.wifi.is_some());
        self.score = None;
        self.penalties = Penalties::default();
        // Latency and variation arrive together from a single TCP sample.
        // Require at least one further signal to support a score.
        let Some(rtt) = self.latency.filter(|_| self.measured >= 3) else { return };
        let stepped = |sample: Option<f64>, first, second, points| match sample {
            Some(value) if value > second => points,
            Some(value) if value > first => points / 2,
            _ => 0,
        };
        let p = &mut self.penalties;
        p.latency = stepped(Some(rtt), 0.1, 0.3, 30);
        p.jitter = stepped(self.jitter, 0.03, 0.05, 16);
        p.resent = stepped(self.resent, 0.01, 0.05, 10);
        p.gateway = stepped(self.gateway, 0.02, 0.05, 10);
        // A gateway may ignore every ICMP echo even on a working connection.
        if self.loss.is_some_and(|loss| loss > 0. && loss < 100.) {
            p.loss = 5;
        }
        if self.dns_failed || self.dns.is_some_and(|t| t >= 0.5) {
            p.dns = 12;
        }
        if wifi_traffic && self.wifi.is_some_and(|dbm| dbm <= -75) {
            p.wifi = 5;
        }
        if self.online == Some(false) {
            p.connectivity = 12;
        }
        let total = p.latency + p.jitter + p.resent + p.gateway + p.loss + p.dns + p.wifi + p.connectivity;
        self.score = Some(100 - total);
    }

    pub(super) fn delay(&self) -> Option<Delay> {
        let gateway = self.gateway?;
        if gateway > 0.02 {
            Some(Delay::Gateway)
        } else if self.latency? > 0.1 && self.loss == Some(0.) {
            Some(Delay::Beyond)
        } else {
            None
        }
    }
}

impl Summary {
    /// Use a strict numeric allowlist. No device identifiers, network names,
    /// destinations, application text, precise timestamps or free-form errors.
    pub(super) fn anonymous(&self) -> String {
        let mut lines = vec![format!("Bytewatch {} · Network Doctor", env!("CARGO_PKG_VERSION"))];
        if self.measured > 0 {
            lines.push(format!("coverage = {}/{}", self.measured, self.applicable));
        }
        for (name, value, scale) in [
            ("score", self.score.map(f64::from), 1.),
            ("TCP mean ms", self.latency, 1000.),
            ("TCP jitter ms", self.jitter, 1000.),
            ("TCP retransmission %", self.resent, 100.),
            ("Gateway ms", self.gateway, 1000.),
            ("Gateway loss %", self.loss, 1.),
            ("DNS ms", self.dns, 1000.),
            ("Wi-Fi dBm", self.wifi.map(f64::from), 1.),
        ] {
            if let Some(v) = value.filter(|n| n.is_finite()) {
                lines.push(format!("{name} = {:.2}", v * scale));
            }
        }
        if self.dns_failed {
            lines.push("DNS lookup failed".to_owned());
        }
        if let Some(ok) = self.online {
            lines.push(format!("TCP 443 reachable = {ok}"));
        }
        if lines.len() == 1 {
            lines.push("No recent measurements".to_owned());
        }
        lines.join("\n")
    }
}

impl App {
    /// Keep the same calendar boundaries as Events. Only the intervals that
    /// were actually monitored contribute to the denominator.
    pub(super) fn health_uptime(&self, days: i64) -> Option<Day> {
        if self.settings.privacy || self.sharing || self.is_remote() {
            return None;
        }
        let today = (self.host.now)().number().div_euclid(86400);
        let mut total = Day::default();
        for (&date, day) in &self.outages.days {
            let when = Moment { date, seconds: 0 }.number().div_euclid(86400);
            if (0..days).contains(&(today - when)) {
                total.observed += day.observed;
                total.down += day.down;
            }
        }
        (total.observed > 0).then_some(total)
    }

    pub(super) fn health_summary(&self) -> Summary {
        let mut result = Summary::default();
        if self.settings.privacy || self.sharing || self.is_remote() {
            return result;
        }
        let now = (self.host.now)().number();
        let fresh = |at: Moment| (0..60).contains(&(now - at.number()));
        let mut quality = Quality::default();
        let mut wifi_traffic = false;
        for s in &self.health.recent {
            if (0..60).contains(&(now - s.at)) {
                quality += s.quality;
                result.vpn_bytes += s.vpn_bytes;
                result.direct_bytes += s.direct_bytes;
                wifi_traffic |= s.wifi;
            }
        }
        result.latency = quality.latency();
        result.jitter = quality.variation();
        result.resent = quality.resent();
        result.rating = quality.rating();
        let mut dns = None;
        if self.settings.monitor_outages {
            result.online = self.outages.recent_internet().filter(|(at, _)| fresh(*at)).map(|(_, up)| up);
            dns = self.outages.recent_dns().filter(|(at, _)| fresh(*at));
        }
        if let IpCheck::Finished(Some(test), at) = &self.diagnostics
            && fresh(*at)
        {
            result.gateway = test.latency;
            result.loss = test.loss;
            if dns.is_none_or(|(when, _)| when.number() <= at.number()) {
                dns = Some((*at, test.dns));
            }
        }
        result.dns_failed = matches!(dns, Some((_, None)));
        result.dns = dns.and_then(|(_, seconds)| seconds);
        if let IpCheck::Finished(Some(network), at) = &self.network
            && fresh(*at)
        {
            result.wifi = network.wifi_dbm;
        }
        result.rate(wifi_traffic);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Protocol, Remote, Traffic, Usage};

    fn now(seconds: u32) -> Moment {
        Moment { seconds, ..Moment::default() }
    }

    fn sample(route: Option<Route>, latency: f64, tx: u64) -> Usage {
        let traffic = Traffic { rx: 0, tx };
        Usage {
            quality: Quality::new(latency, 0.01, 0, traffic),
            remote: Some(Remote { address: [8, 8, 8, 8].into(), port: 443, protocol: Protocol::Tcp }),
            traffic,
            route,
            ..Usage::default()
        }
    }

    #[test]
    fn score_requires_recent_tcp_and_explains_each_deduction() {
        let mut s = Summary { online: Some(false), wifi: Some(-85), ..Summary::default() };
        s.rate(true);
        assert_eq!(s.score, None);
        s.latency = Some(0.31);
        s.jitter = Some(0.06);
        s.resent = Some(0.06);
        s.dns_failed = true;
        s.gateway = Some(0.06);
        s.loss = Some(33.);
        s.rate(true);
        assert_eq!(s.score, Some(0));
        assert_eq!(s.delay(), Some(Delay::Gateway));
        assert_eq!(s.penalties.wifi, 5);
        assert_eq!(s.penalties.connectivity, 12);
        assert_eq!(s.penalties.resent, 10);

        let mut s = Summary {
            latency: Some(0.15),
            gateway: Some(0.002),
            loss: Some(0.),
            dns: Some(0.5),
            wifi: Some(-85),
            ..Summary::default()
        };
        s.rate(false);
        assert_eq!(s.delay(), Some(Delay::Beyond));
        assert_eq!(s.score, Some(100 - 15 - 12));
        assert_eq!(s.penalties.wifi, 0);
        let mut s = Summary { latency: Some(0.08), loss: Some(100.), ..Summary::default() };
        s.rate(true);
        assert_eq!(s.score, None); // An unanswered gateway probe is inconclusive.
        assert!(!s.anonymous().contains("score ="));
        assert!(s.anonymous().contains("coverage = 1/8"));
        assert_eq!(s.delay(), None);
    }

    #[test]
    fn coverage_counts_only_applicable_and_conclusive_measurements() {
        let mut s =
            Summary { latency: Some(0.01), jitter: Some(0.01), wifi: Some(-60), ..Summary::default() };
        s.rate(false);
        assert_eq!((s.measured, s.applicable, s.score), (2, 7, None));
        s.dns_failed = true;
        s.rate(false);
        assert_eq!((s.measured, s.applicable, s.score), (3, 7, Some(88)));
        s.rate(true);
        assert_eq!((s.measured, s.applicable, s.score), (4, 8, Some(88)));
        s.latency = None;
        s.rate(true);
        assert_eq!(s.score, None);
        assert_eq!(s.penalties.dns, 0);
    }

    #[test]
    fn split_tunnels_are_compared_by_route_without_guessing_unknown_routes() {
        let mut health = Health::default();
        let mut local = sample(Some(Route::Cable), 0.001, 5000);
        local.remote.as_mut().unwrap().address = [192, 168, 1, 2].into();
        let apps = vec![
            sample(Some(Route::Vpn), 0.12, 100),
            sample(Some(Route::WiFi), 0.04, 300),
            sample(Some(Route::Mobile), 0.08, 100),
            sample(None, 0.28, 100),
            local,
        ];
        health.record(now(0), &Reading { apps, ..Reading::default() });
        let c = health.compare(now(0));
        assert_eq!(c.all.latency(), Some(0.1));
        assert_eq!(c.direct.latency(), Some(0.05));
        assert_eq!(c.routes.map(|q| q.latency()), [Some(0.12), Some(0.04), None, Some(0.08)]);
        let sample = &health.recent[0];
        assert_eq!((sample.vpn_bytes, sample.direct_bytes), (100, 400));
        assert!(sample.wifi);
    }

    #[test]
    fn chart_leaves_gaps_expires_and_drops_future_readings_after_clock_rollback() {
        let mut health = Health::default();
        let apps = vec![sample(None, 0.12, 100)];
        let r = Reading { apps, ..Reading::default() };
        health.record(now(0), &r);
        health.record(now(0), &r);
        assert_eq!(health.day.len(), 1);
        assert_eq!(health.recent.len(), 1);
        health.record(now(86399), &r);
        let bars = health.compare(now(86399)).bars;
        assert_eq!((bars[0], bars[47]), (Some(120000), Some(120000)));
        assert!(bars[1..47].iter().all(Option::is_none));
        assert_eq!(health.compare(now(86400)).bars[0], None);
        health.record(now(86400), &Reading::default());
        assert_eq!(health.day.len(), 2);
        health.record(now(10), &Reading::default());
        assert_eq!(health.compare(now(10)).all.latency(), None);
    }
}
