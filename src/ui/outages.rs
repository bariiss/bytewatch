//! Opt-in checks of this computer. Never infer an outage from an idle app
//! or a failed name lookup. Only adjacent, timely checks contribute to uptime.
use super::{App, Moment, Texts, events::Category, fill, notes};
use crate::quota::Date;
use crate::settings::Folder;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

mod store;

const LIMIT: usize = 7;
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

type Days = BTreeMap<Date, Day>;

#[derive(Clone, Default)]
pub(super) struct Day {
    pub observed: u64,
    pub down: u64,
}

#[derive(Default)]
pub(super) struct Monitor {
    tcp: Option<Job<Option<bool>>>,
    dns: Option<Job<Option<f64>>>,
    last: Option<(Instant, Moment)>,
    sample: Option<(Moment, bool)>,
    dns_sample: Option<(Moment, Option<f64>)>,
    down_since: Option<Moment>,
    dns_since: Option<Moment>,
    pub(super) tunnel: Option<bool>,
    pub days: Days,
    store: store::Store,
}

pub(super) fn clock(seconds: u64) -> String {
    format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

impl Monitor {
    pub(super) fn local(folder: &Folder, enabled: bool) -> Self {
        let mut monitor = Self::default();
        monitor.store = store::Store::local(folder, enabled);
        monitor.days = monitor.store.retained.clone();
        monitor
    }

    pub(super) fn set_retention(&mut self, enabled: bool) {
        if self.store.enabled == enabled {
            return;
        }
        if enabled {
            // Keep the session totals visible but discard in-flight checks
            // and the open interval that began before consent.
            self.pause();
        } else {
            self.clear();
        }
        self.store.enabled = enabled;
    }

    pub(super) fn error(&self) -> Option<&str> {
        self.store.error.as_deref()
    }

    pub(super) fn recent_internet(&self) -> Option<(Moment, bool)> {
        self.sample
    }

    pub(super) fn recent_dns(&self) -> Option<(Moment, Option<f64>)> {
        self.dns_sample
    }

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
        self.dns_sample = None;
        self.dns_since = None;
        self.tunnel = None;
    }

    pub(super) fn clear(&mut self) {
        self.pause();
        self.days.clear();
        self.store.clear();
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
        let add = |days: &mut Days| {
            let day = days.entry(date).or_default();
            day.observed += seconds;
            if self.down_since.is_some() {
                day.down += seconds;
            }
            if days.len() > LIMIT {
                days.pop_first();
            }
        };
        add(&mut self.days);
        if self.store.enabled {
            add(&mut self.store.retained);
        }
    }

    fn internet(&mut self, at: Moment, online: bool, t: &Texts) -> Option<String> {
        let previous = self.recent_internet();
        self.sample = Some((at, online));
        if let Some((last, _)) = previous {
            let delta = at.number() - last.number();
            if (1..=MAX_GAP).contains(&delta) {
                let today = (delta as u64).min(u64::from(at.seconds));
                self.add(last.date, delta as u64 - today);
                self.add(at.date, today);
                self.store.save();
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

    fn dns_change(&mut self, at: Moment, delay: Option<f64>, t: &Texts) -> Option<String> {
        // A slow lookup and a timeout are distinct events in the same
        // incident. Only a fast success ends it.
        let previous = self.recent_dns();
        self.dns_sample = Some((at, delay));
        let contiguous =
            previous.is_some_and(|(last, _)| (1..=MAX_GAP).contains(&(at.number() - last.number())));
        if !contiguous {
            self.dns_since = None;
        }
        if delay.is_some_and(|seconds| seconds < 0.5) {
            let start = self.dns_since.take()?;
            return Some(fill(t.outage_dns_up, &[&clock((at.number() - start.number()) as u64)]));
        }
        if self.dns_since.is_some() && previous.is_some_and(|(_, last)| last.is_some() == delay.is_some()) {
            return None;
        }
        self.dns_since.get_or_insert(at);
        Some(match delay {
            Some(seconds) => fill(t.outage_dns, &[&t.units.time(seconds)]),
            None => t.outage_dns_failed.to_owned(),
        })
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
            if !online && self.settings.smart_alerts && !self.sharing {
                self.smart.outage(at);
            }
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
            && let Some(message) = monitor.dns_change(at, result, t)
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
    use std::fs;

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
        assert!(m.dns_change(at(1, 0), Some(0.499), &T).is_none());
        assert!(m.dns_change(at(1, 30), Some(0.5), &T).unwrap().contains("500 ms"));
        assert!(m.dns_change(at(1, 60), Some(0.8), &T).is_none());
        assert_eq!(m.dns_change(at(1, 90), None, &T).as_deref(), Some(T.outage_dns_failed));
        assert!(m.dns_change(at(1, 120), None, &T).is_none());
        assert_eq!(m.route("en0", &T), None);
        assert_eq!(m.route("utun2", &T), Some(T.outage_vpn_on));
        assert_eq!(m.route("WireGuard", &T), None);
        assert_eq!(m.route("Ethernet", &T), Some(T.outage_vpn_off));
        assert!(m.down_since.is_none() && m.days.is_empty());
        m.pause();
        assert_eq!(m.route("wg0", &T), None);
    }

    #[test]
    fn dns_recovery_spans_changes_but_never_unobserved_time() {
        let mut m = Monitor::default();
        m.internet(at(1, 10), true, &T);
        assert_eq!(m.recent_internet(), Some((at(1, 10), true)));
        m.dns_change(at(1, 86340), Some(0.5), &T);
        m.dns_change(at(1, 86370), None, &T);
        assert_eq!(m.recent_dns(), Some((at(1, 86370), None)));
        assert_eq!(m.dns_change(at(2, 0), Some(0.499), &T), Some(fill(T.outage_dns_up, &["00:01:00"])));
        assert_eq!(m.recent_dns(), Some((at(2, 0), Some(0.499))));
        assert!(m.dns_change(at(2, 30), Some(0.1), &T).is_none());
        for issue in [None, Some(0.75)] {
            m.dns_change(at(2, 60), issue, &T);
            assert!(m.dns_change(at(2, 90), Some(0.1), &T).unwrap().contains("00:00:30"));
            m.dns_change(at(2, 120), issue, &T);
            assert!(m.dns_change(at(2, 500), Some(0.1), &T).is_none());
            m.dns_change(at(2, 530), issue, &T);
            assert!(m.dns_change(at(2, 510), Some(0.1), &T).is_none());
            m.dns_change(at(2, 540), issue, &T);
            m.pause();
            assert_eq!(m.recent_dns(), None);
            assert_eq!(m.recent_internet(), None);
            assert!(m.dns_change(at(2, 570), Some(0.1), &T).is_none());
        }
    }

    #[test]
    fn polling_records_dns_recovery_as_quality_and_discards_stale_checks_on_wake() {
        let host = Host { now: || at(1, 60), ..Host::default() };
        let mut app = App::new(Font::system().unwrap(), host);
        app.act(Action::MonitorOutages(true));
        let now = (app.host.now)();
        app.outages.last = Some((Instant::now(), now));
        app.outages.dns_change(at(1, 30), None, &T);
        app.outages.dns = Job::start(now, |_| Some(0.05));
        for _ in 0..100 {
            app.poll_outages();
            if !app.events.rows.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(app.events.rows.len(), 1);
        let row = &app.events.rows[0];
        assert_eq!(row.category, Category::Quality);
        assert_eq!(row.message, fill(T.outage_dns_up, &["00:00:30"]));

        // The wall clock advanced during sleep but the monotonic clock did not.
        app.outages.last = Some((Instant::now(), at(1, 30)));
        app.outages.internet(at(1, 30), false, &T);
        app.outages.dns_change(at(1, 30), None, &T);
        app.poll_outages();
        assert_eq!(app.outages.recent_internet(), None);
        assert_eq!(app.outages.recent_dns(), None);
        assert_eq!(app.outages.internet(now, true, &T), None);
        assert_eq!(app.outages.dns_change(now, Some(0.01), &T), None);
        assert!(app.outages.days.is_empty());
    }

    #[test]
    fn save_only_new_intervals_and_never_bridge_restarts_or_privacy() {
        let dir = std::env::temp_dir().join(format!("bytewatch-outages-{}", std::process::id()));
        let file = dir.join("outages.txt");
        let host = Host { folder: Folder(Some(dir.clone())), ..Host::default() };
        let local = || App::new(Font::system().unwrap(), host.clone());
        let mut app = local();
        app.act(Action::MonitorOutages(true));
        app.outages.internet(at(1, 0), false, &T);
        app.outages.internet(at(1, 30), false, &T);
        assert!(!file.exists());
        app.act(Action::KeepEvents(true));
        app.outages.internet(at(1, 60), true, &T);
        assert!(!file.exists());
        app.outages.internet(at(1, 90), false, &T);
        assert_eq!(app.outages.days[&at(1, 0).date].observed, 60);
        assert_eq!(fs::read_to_string(&file).unwrap(), "Bytewatch outages 1\n2027-01-01 30 0\n");
        app.outages.internet(at(1, 120), false, &T);
        app.act(Action::Privacy(true));
        app.poll_outages();
        assert_eq!(app.outages.recent_internet(), None);
        drop(app);

        let mut remote = App::new(Font::system().unwrap(), host.clone().watching("remote", false));
        assert!(remote.outages.days.is_empty());
        remote.apply_action(Action::ClearEvents);
        let mut app = local();
        assert!(app.settings.privacy && app.settings.keep_events);
        assert_eq!(app.outages.recent_internet(), None);
        assert_eq!(app.outages.recent_dns(), None);
        app.act(Action::Privacy(false));
        assert_eq!(app.outages.internet(at(1, 150), true, &T), None);
        let day = &app.outages.days[&at(1, 0).date];
        assert_eq!((day.observed, day.down), (60, 30));
        for day in 2..=9 {
            app.outages.internet(at(day, 0), true, &T);
            app.outages.internet(at(day, 30), true, &T);
        }
        drop(app);
        let mut app = local();
        assert_eq!(app.outages.days.keys().map(|date| date.day).collect::<Vec<_>>(), [3, 4, 5, 6, 7, 8, 9]);
        fs::write(dir.join("outages.txt.new"), "stale").unwrap();
        app.outages.internet(at(9, 60), true, &T);
        app.outages.internet(at(9, 90), true, &T);
        assert!(app.outages.error().is_some());
        app.apply_action(Action::ClearEvents);
        assert!(app.outages.days.is_empty() && app.outages.error().is_none());
        assert!(!file.exists() && !dir.join("outages.txt.new").exists());
        app.outages.internet(at(9, 120), true, &T);
        app.outages.internet(at(9, 150), true, &T);
        assert!(file.exists());
        app.apply_action(Action::KeepEvents(false));
        assert!(!file.exists() && app.outages.days.is_empty());
        assert!(local().outages.days.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn damaged_or_unknown_outage_history_is_preserved_until_cleared() {
        let dir = std::env::temp_dir().join(format!("bytewatch-bad-outages-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let folder = Folder(Some(dir.clone()));
        let path = dir.join("outages.txt");
        for content in [
            "Bytewatch outages 2".to_owned(),
            "Bytewatch outages 1\n2027-01-01 0 0".to_owned(),
            "Bytewatch outages 1\n2027-01-01 20 21".to_owned(),
            "Bytewatch outages 1\n2027-02-29 20 1".to_owned(),
            "Bytewatch outages 1\n2027-01-01 18446744073709551615 0".to_owned(),
            "Bytewatch outages 1\n2027-01-01 30 30\n2027-01-01 20 1".to_owned(),
            format!("Bytewatch outages 1\n{}", " ".repeat(512)),
        ] {
            fs::write(&path, &content).unwrap();
            assert!(Monitor::local(&folder, false).error().is_none());
            let mut m = Monitor::local(&folder, true);
            assert!(m.error().is_some() && m.days.is_empty());
            m.internet(at(1, 0), true, &T);
            m.internet(at(1, 30), true, &T);
            assert_eq!(fs::read_to_string(&path).unwrap(), content);
            m.clear();
            assert!(!path.exists() && m.error().is_none());
        }
        fs::remove_dir(dir).unwrap();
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
