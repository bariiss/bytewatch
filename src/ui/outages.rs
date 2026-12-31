//! Opt-in checks of this computer. Never infer an outage from an idle app
//! or a failed name lookup. Only adjacent, timely checks contribute to uptime.
use super::{App, Moment, Texts, events::Category, fill, notes};
use crate::quota::Date;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(30);
const DEADLINE: Duration = Duration::from_secs(5);
const MAX_GAP: i64 = 45;

/// Hold the slot until the OS call returns, even if cancelled or timed out.
/// In particular a stalled system resolver cannot accumulate workers.
struct Job<T> {
    at: Moment,
    start: Instant,
    cancelled: Arc<AtomicBool>,
    thread: JoinHandle<T>,
}

impl<T: Send + 'static> Job<T> {
    fn start(at: Moment, check: impl FnOnce(&AtomicBool) -> T + Send + 'static) -> Option<Self> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let start = Instant::now();
        let thread = thread::Builder::new().spawn(move || check(&flag)).ok()?;
        Some(Self { at, start, cancelled, thread })
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    fn poll(slot: &mut Option<Self>, now: Moment) -> Option<(Moment, T)> {
        let job = slot.as_ref()?;
        // Allow one extra UI tick (up to five seconds). Check both clocks
        // because monotonic time can pause while the computer sleeps.
        if job.start.elapsed() > 2 * DEADLINE || !(0..=10).contains(&(now.number() - job.at.number())) {
            job.cancel();
        }
        if !job.thread.is_finished() {
            return None;
        }
        let job = slot.take()?;
        if job.cancelled.load(Ordering::Relaxed) {
            return None;
        }
        Some((job.at, job.thread.join().ok()?))
    }
}

#[derive(Default)]
pub(super) struct Day {
    pub observed: u64,
    pub down: u64,
}

#[derive(Default)]
pub(super) struct Monitor {
    tcp: Option<Job<Option<bool>>>,
    dns: Option<Job<Option<f64>>>,
    last: Option<(Instant, Moment)>,
    sample: Option<Moment>,
    down_since: Option<Moment>,
    dns_issue: Option<bool>,
    tunnel: Option<bool>,
    pub days: BTreeMap<Date, Day>,
}

pub(super) fn clock(seconds: u64) -> String {
    format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

impl Monitor {
    pub(super) fn pause(&mut self) {
        if let Some(tcp) = &self.tcp {
            tcp.cancel();
        }
        if let Some(dns) = &self.dns {
            dns.cancel();
        }
        self.last = None;
        self.sample = None;
        self.down_since = None;
        self.dns_issue = None;
        self.tunnel = None;
    }

    pub(super) fn clear(&mut self) {
        self.pause();
        self.days.clear();
    }

    // A route name is only a hint. Missing snapshots and a lack of traffic
    // are not evidence that the user disconnected their VPN.
    pub(super) fn route(&mut self, interface: &str, t: &Texts) -> Option<&'static str> {
        let name = interface.to_ascii_lowercase();
        let tunnel = ["utun", "tun", "tap", "wg", "ppp", "tailscale"].iter().any(|p| name.starts_with(p))
            || name.contains("vpn")
            || name.contains("wireguard");
        let old = self.tunnel.replace(tunnel)?;
        (old != tunnel).then_some(if tunnel { t.outage_vpn_on } else { t.outage_vpn_off })
    }

    fn add(&mut self, date: Date, seconds: u64) {
        if seconds == 0 {
            return;
        }
        let day = self.days.entry(date).or_default();
        day.observed += seconds;
        if self.down_since.is_some() {
            day.down += seconds;
        }
        while self.days.len() > 7 {
            self.days.pop_first();
        }
    }

    fn internet(&mut self, at: Moment, online: bool, t: &Texts) -> Option<String> {
        if let Some(last) = self.sample.replace(at) {
            let delta = at.number() - last.number();
            if (1..=MAX_GAP).contains(&delta) {
                let today = (delta as u64).min(u64::from(at.seconds));
                self.add(last.date, delta as u64 - today);
                self.add(at.date, today);
            } else {
                self.down_since = None;
            }
        }
        match (self.down_since, online) {
            (Some(start), true) => {
                self.down_since = None;
                Some(fill(t.outage_up, &[&clock((at.number() - start.number()) as u64)]))
            }
            (None, false) => {
                self.down_since = Some(at);
                Some(t.outage_down.into())
            }
            _ => None,
        }
    }

    fn dns_change(&mut self, delay: Option<f64>, t: &Texts) -> Option<String> {
        // Distinguish a failed lookup from a successful but slow one.
        let issue = match delay {
            Some(seconds) if seconds >= 0.5 => Some(true),
            None => Some(false),
            _ => None,
        };
        if self.dns_issue == issue {
            return None;
        }
        self.dns_issue = issue;
        match issue {
            Some(true) => Some(fill(t.outage_dns, &[&t.units.time(delay?)])),
            Some(false) => Some(t.outage_dns_failed.to_owned()),
            None => None,
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.pause();
    }
}

impl App {
    pub(super) fn poll_outages(&mut self) {
        if !self.settings.monitor_outages || self.settings.privacy || self.is_remote() {
            return;
        }
        let now = (self.host.now)();
        let t = self.texts();
        let monitor = &mut self.outages;
        if let Some((start, at)) = monitor.last {
            let elapsed = now.number() - at.number();
            if !(0..=MAX_GAP).contains(&elapsed) || elapsed.abs_diff(start.elapsed().as_secs() as i64) > 2 {
                monitor.pause();
            }
        }
        if let Some((at, Some(online))) = Job::poll(&mut monitor.tcp, now)
            && let Some(mut message) = monitor.internet(at, online, t)
        {
            let finding = self.live.diagnosis.finding();
            if !online && finding.is_problem() {
                message.push_str(" · ");
                message.push_str(&notes::finding_text(finding, t, &t.units));
            }
            self.events.record(at, Category::Network, message, None, None);
            self.events.save();
        }
        let dns = Job::poll(&mut monitor.dns, now).or_else(|| {
            let job = monitor.dns.as_ref()?;
            if job.start.elapsed() >= DEADLINE && !job.cancelled.swap(true, Ordering::Relaxed) {
                Some((job.at, None))
            } else {
                None
            }
        });
        if let Some((at, result)) = dns
            && let Some(message) = monitor.dns_change(result, t)
        {
            self.events.record(at, Category::Quality, message, None, None);
            self.events.save();
        }
        if monitor.last.is_some_and(|(start, _)| start.elapsed() < INTERVAL) {
            return;
        }
        monitor.last = Some((Instant::now(), now));
        if monitor.tcp.is_none() {
            monitor.tcp = Job::start(now, self.host.check_internet);
        }
        if monitor.dns.is_none() {
            let check = self.host.check_dns;
            monitor.dns = Job::start(now, move |cancelled| {
                if cancelled.load(Ordering::Relaxed) {
                    return None;
                }
                check().filter(|seconds| *seconds <= DEADLINE.as_secs_f64())
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::ENGLISH as T;
    use crate::ui::{Action, Font, Host, Response};

    fn at(day: u8, seconds: u32) -> Moment {
        Moment { date: Date { year: 2027, month: 1, day }, seconds }
    }

    #[test]
    fn outage_duration_splits_at_midnight_and_excludes_unobserved_intervals() {
        let mut m = Monitor::default();
        assert_eq!(m.internet(at(1, 86355), true, &T), None);
        assert_eq!(m.internet(at(1, 86385), false, &T).as_deref(), Some(T.outage_down));
        assert_eq!(m.internet(at(2, 15), false, &T), None);
        assert!(m.internet(at(2, 45), true, &T).unwrap().contains("00:01:00"));
        let days: Vec<_> = m.days.values().map(|day| (day.observed, day.down)).collect();
        assert_eq!(days, [(45, 15), (45, 45)]);
        assert!(m.internet(at(2, 75), false, &T).is_some());
        assert_eq!(m.internet(at(2, 5000), true, &T), None);
        assert!(m.internet(at(2, 5030), false, &T).is_some());
        assert_eq!(m.internet(at(2, 4000), true, &T), None);
        assert_eq!(m.days[&at(2, 0).date].down, 45);
        for day in 3..=10 {
            m.internet(at(day, 0), true, &T);
            m.internet(at(day, 30), true, &T);
        }
        assert_eq!(m.days.len(), 7);
        m.clear();
        assert!(m.days.is_empty());
    }

    #[test]
    fn dns_and_vpn_are_independent_of_reachability_and_only_report_changes() {
        let mut m = Monitor::default();
        assert!(m.dns_change(Some(0.499), &T).is_none());
        assert!(m.dns_change(Some(0.5), &T).unwrap().contains("500 ms"));
        assert!(m.dns_change(Some(0.8), &T).is_none());
        assert_eq!(m.dns_change(None, &T).as_deref(), Some(T.outage_dns_failed));
        assert!(m.dns_change(None, &T).is_none());
        assert_eq!(m.route("en0", &T), None);
        assert_eq!(m.route("utun2", &T), Some(T.outage_vpn_on));
        assert_eq!(m.route("WireGuard", &T), None);
        assert_eq!(m.route("Ethernet", &T), Some(T.outage_vpn_off));
        assert!(m.down_since.is_none() && m.days.is_empty());
        m.pause();
        assert_eq!(m.route("wg0", &T), None);
    }

    #[test]
    fn only_explicit_local_opt_in_runs_checks_and_privacy_discards_pending_results() {
        let host = Host { check_internet: |_| Some(false), check_dns: || Some(0.75), ..Host::default() };
        let mut remote = App::new(Font::system().unwrap(), host.clone().watching("remote", false));
        assert_eq!(remote.act(Action::MonitorOutages(true)), Response::Nothing);
        remote.poll_outages();
        assert!(remote.outages.last.is_none());
        let mut app = App::new(Font::system().unwrap(), host);
        app.poll_outages();
        assert!(app.outages.last.is_none());
        app.act(Action::Privacy(true));
        assert_eq!(app.act(Action::MonitorOutages(true)), Response::Nothing);
        app.act(Action::Privacy(false));
        app.act(Action::Events);
        app.render(860, 640, 1., true);
        assert!(app.page().unwrap().area_of(Action::MonitorOutages(true)).is_some());
        app.act(Action::MonitorOutages(true));
        app.poll_outages();
        assert!(app.outages.tcp.is_some() && app.outages.dns.is_some());
        app.act(Action::Privacy(true));
        app.poll_outages();
        assert!(app.outages.last.is_none());
        assert!(app.outages.tcp.as_ref().unwrap().cancelled.load(Ordering::Relaxed));
        app.act(Action::Privacy(false));
        for _ in 0..100 {
            if app.outages.tcp.as_ref().unwrap().thread.is_finished()
                && app.outages.dns.as_ref().unwrap().thread.is_finished()
            {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        app.poll_outages();
        assert!(app.events.rows.is_empty());
        for _ in 0..100 {
            app.poll_outages();
            if app.events.rows.len() == 2 {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(app.events.rows.len(), 2);
        assert!(app.events.rows.iter().any(|e| e.category == Category::Network));
        assert!(app.events.rows.iter().any(|e| e.category == Category::Quality));
        app.apply_action(Action::ClearEvents);
        assert!(app.outages.down_since.is_none() && app.events.rows.is_empty());
    }
}
