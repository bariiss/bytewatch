//! Reads traffic counters from the operating system at a steady pace.

#[cfg(any(target_os = "linux", test))]
mod dns;
#[cfg(not(target_os = "macos"))]
mod metered;
mod names;
mod owners;
mod reverse;
#[cfg(not(target_os = "macos"))]
mod routes;

#[cfg(target_os = "linux")]
#[path = "linux/mod.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod os;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod os;

pub use names::remove_control_characters;
#[cfg(target_os = "linux")]
pub(crate) use os::WorkloadCollector;
#[cfg(target_os = "macos")]
pub use os::arguments;
pub use reverse::site_name;

/// What a program is called, without looking at the script it may run.
pub fn program_name(path: &str) -> Option<String> {
    let mut name = names::from_path(path)?;
    remove_control_characters(&mut name);
    Some(name)
}

use crate::i18n::Texts;
use crate::model::{Reading, Traffic};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Why the numbers are not complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    MacTotalsOnly,
    WindowsNeedsAdmin,
    WindowsTotalsOnly,
    LinuxLimited,
    /// To the computer that is watched. The numbers are the last ones it sent.
    ConnectionLost,
}

impl Notice {
    pub fn text(self, texts: &Texts) -> &'static str {
        match self {
            Self::MacTotalsOnly => texts.mac_totals_only,
            Self::WindowsNeedsAdmin => texts.windows_needs_admin,
            Self::WindowsTotalsOnly => texts.windows_totals_only,
            Self::LinuxLimited => texts.linux_limited,
            Self::ConnectionLost => texts.connection_lost,
        }
    }

    /// Label of a button that asks the platform for more access.
    pub fn action(self, texts: &Texts) -> Option<&'static str> {
        (self == Self::WindowsNeedsAdmin).then_some(texts.restart_as_admin)
    }
}

/// Time between two readings. Copies share the same value.
#[derive(Clone, Debug)]
pub struct Pace(Arc<(Mutex<Duration>, Condvar)>);

impl Default for Pace {
    fn default() -> Self {
        Self(Arc::new((Mutex::new(Duration::from_secs(1)), Condvar::new())))
    }
}

impl Pace {
    /// Takes effect at once, also when a longer wait has already begun.
    pub fn set(&self, interval: Duration) {
        *self.0.0.lock().unwrap_or_else(PoisonError::into_inner) = interval;
        self.0.1.notify_all();
    }

    /// Waits until one interval after `start`, and returns that moment.
    fn wait(&self, start: Instant) -> Instant {
        let mut interval = self.0.0.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let end = start + *interval;
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return end;
            }
            (interval, _) = self.0.1.wait_timeout(interval, left).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

pub struct Update {
    pub reading: Reading,
    pub seconds: f64,
    pub notice: Option<Notice>,
}

/// Samples forever on a background thread.
pub fn spawn(pace: Pace, on_update: impl Fn(Update) + Send + 'static) {
    std::thread::Builder::new()
        .name("collector".into())
        .spawn(move || run(&pace, on_update))
        .expect("could not start the collector thread");
}

/// An open measurement. Use it on one thread only: on Linux, starting it turns
/// on the rights of the calling thread.
pub struct Session {
    collector: os::Collector,
    last: Instant,
}

impl Session {
    pub fn start() -> Self {
        Self { collector: os::Collector::new(), last: Instant::now() }
    }

    /// Everything since the previous sample.
    pub fn sample(&mut self) -> Update {
        let reading = self.collector.sample();
        let now = Instant::now();
        let seconds = (now - self.last).as_secs_f64();
        self.last = now;
        Update { reading, seconds, notice: self.collector.notice() }
    }

    /// Ends the measurement and returns what was not reported yet.
    pub fn finish(mut self) -> Update {
        let notice = self.collector.notice();
        #[cfg(windows)]
        let notice = if self.collector.finish() { notice } else { Some(Notice::WindowsTotalsOnly) };
        Update { notice, ..self.sample() }
    }

    /// Whether traffic can be tied to processes at all.
    pub fn sees_apps(&self) -> bool {
        self.collector.sees_apps()
    }

    pub fn notice(&self) -> Option<Notice> {
        self.collector.notice()
    }
}

pub fn run(pace: &Pace, on_update: impl Fn(Update)) {
    let mut session = Session::start();
    let mut last = Instant::now();
    loop {
        let planned = pace.wait(last);
        on_update(session.sample());
        last = next_start(planned, Instant::now());
    }
}

/// Keep normal scheduler jitter from accumulating. After a long stall,
/// start a fresh interval instead of firing a burst to catch up.
fn next_start(planned: Instant, finished: Instant) -> Instant {
    if finished.saturating_duration_since(planned) > Duration::from_millis(400) { finished } else { planned }
}

/// A name in lower case if it can be one of a site. Names come from the network,
/// so anything else in them is suspicious.
pub fn clean_name(name: &str) -> Option<String> {
    let name = name.trim_end_matches('.');
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let good = name.contains('.')
        && name.len() <= 253
        && name.chars().all(allowed)
        && name.parse::<std::net::IpAddr>().is_err();
    let name = name.to_ascii_lowercase();
    (good && !name.ends_with(".arpa")).then_some(name)
}

/// Gives up special rights on the calling thread. Call this first in `main`; the
/// collector thread takes back what it needs.
pub fn drop_privileges() -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    os::privileges::lower()?;
    Ok(())
}

/// Releases system-wide resources that outlive the process.
pub fn shutdown() {
    #[cfg(windows)]
    os::shutdown();
}

/// Converts ever-growing counters into deltas.
#[derive(Debug)]
struct Counters {
    last: HashMap<String, Traffic>,
}

impl Counters {
    fn new() -> Self {
        Self { last: HashMap::new() }
    }

    /// Bytes of all interfaces since the previous call.
    fn total(&mut self, now: &[(String, Traffic)]) -> Traffic {
        let mut total = Traffic::default();
        for (name, now) in now {
            total += self.delta(name, *now);
        }
        total
    }

    /// Bytes since the previous call. An interface seen for the first time is only a
    /// baseline. A counter that went backwards was reset, or wrapped at 32 bits.
    fn delta(&mut self, name: &str, now: Traffic) -> Traffic {
        match self.last.insert(name.to_owned(), now) {
            None => Traffic::default(),
            Some(before) => counted_since(before, now),
        }
    }
}

/// Difference between two readings of the same counters.
pub fn counted_since(before: Traffic, now: Traffic) -> Traffic {
    Traffic { rx: counter_delta(before.rx, now.rx), tx: counter_delta(before.tx, now.tx) }
}

fn counter_delta(before: u64, now: u64) -> u64 {
    const WRAP: u64 = 1 << 32;
    if now >= before {
        now - before
    } else if before < WRAP && before > WRAP / 4 * 3 && now < WRAP / 4 {
        now + WRAP - before
    } else {
        now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_value_is_a_baseline() {
        let mut c = Counters::new();
        assert_eq!(c.delta("en0", Traffic { rx: 500, tx: 50 }), Traffic::default());
        assert_eq!(c.delta("en0", Traffic { rx: 700, tx: 60 }), Traffic { rx: 200, tx: 10 });
    }

    #[test]
    fn handles_resets_and_32_bit_wraps() {
        assert_eq!(counter_delta(1000, 30), 30);
        assert_eq!(counter_delta((1 << 32) - 10, 5), 15);
        assert_eq!(counter_delta(1 << 40, 7), 7);
    }

    #[test]
    fn only_host_names_are_accepted() {
        assert_eq!(clean_name("WWW.Example.com."), Some("www.example.com".into()));
        for bad in ["", "localhost", "1.2.3.4", "a b.com", "x\u{202e}.com", "4.3.2.1.in-addr.arpa"] {
            assert_eq!(clean_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_long_pause_does_not_queue_missed_samples() {
        let planned = Instant::now();
        assert_eq!(next_start(planned, planned + Duration::from_millis(30)), planned);
        let resumed = planned + Duration::from_mins(60);
        assert_eq!(next_start(planned, resumed), resumed);
    }

    #[test]
    fn a_new_pace_ends_a_long_wait() {
        let pace = Pace::default();
        pace.set(Duration::from_mins(1));
        let waiting = pace.clone();
        let started = Instant::now();
        let waiter = std::thread::spawn(move || waiting.wait(started));
        pace.set(Duration::from_millis(20));
        assert_eq!(waiter.join().unwrap(), started + Duration::from_millis(20));
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}
