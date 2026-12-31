//! Counts traffic against a limit, such as the data plan of a hotspot.

use crate::collect::counted_since;
use crate::geo;
use crate::model::{Reading, Route, Traffic};
use crate::settings::pairs;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt;

const DAY: i64 = 24 * 60 * 60;
/// Allow scheduling jitter even at the slowest (five second) sampling setting.
const MAX_INTERVAL: i64 = 15;
/// Apps remembered in the file.
const MOST_APPS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

/// The first day that computers know.
impl Default for Date {
    fn default() -> Self {
        Self { year: 1970, month: 1, day: 1 }
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl Date {
    pub fn read(text: &str) -> Option<Self> {
        let mut parts = text.splitn(3, '-');
        let date = Self {
            year: parts.next()?.parse().ok()?,
            month: parts.next()?.parse().ok()?,
            day: parts.next()?.parse().ok()?,
        };
        let real = (1970..10_000).contains(&date.year)
            && (1..=12).contains(&date.month)
            && (1..=days_in(date.year, date.month)).contains(&date.day);
        real.then_some(date)
    }

    /// Days since 1970-01-01.
    fn number(self) -> i64 {
        // Years start in March here, so the leap day comes last.
        let year = i64::from(self.year) - i64::from(self.month <= 2);
        let month = (i64::from(self.month) + 9) % 12;
        let day_of_year = (153 * month + 2) / 5 + i64::from(self.day) - 1;
        year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + day_of_year - 719_468
    }

    fn next_day(self) -> Self {
        if self.day < days_in(self.year, self.month) {
            return Self { day: self.day + 1, ..self };
        }
        Self { day: 1, ..self.next_month() }
    }

    fn next_month(self) -> Self {
        if self.month == 12 {
            Self { year: self.year + 1, month: 1, ..self }
        } else {
            Self { month: self.month + 1, ..self }
        }
    }

    fn last_month(self) -> Self {
        if self.month == 1 {
            Self { year: self.year - 1, month: 12, ..self }
        } else {
            Self { month: self.month - 1, ..self }
        }
    }

    /// This day of the month, or the last one if the month is shorter.
    fn on(self, day: u8) -> Self {
        Self { day: day.clamp(1, days_in(self.year, self.month)), ..self }
    }
}

fn days_in(year: i32, month: u8) -> u8 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// A moment on the clock of the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Moment {
    pub date: Date,
    /// Since midnight.
    pub seconds: u32,
}

impl Moment {
    /// Seconds since 1970, on the clock of the user.
    pub fn number(self) -> i64 {
        self.date.number() * DAY + i64::from(self.seconds)
    }
}

/// When counting starts again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Renewal {
    Never,
    Daily,
    /// On this day of the month.
    Monthly(u8),
}

impl Renewal {
    pub fn read(text: &str) -> Option<Self> {
        match text {
            "never" => Some(Self::Never),
            "daily" => Some(Self::Daily),
            _ => {
                let day = text.strip_prefix("monthly ")?.parse().ok()?;
                (1..=31).contains(&day).then_some(Self::Monthly(day))
            }
        }
    }

    pub fn write(self) -> String {
        match self {
            Self::Never => "never".into(),
            Self::Daily => "daily".into(),
            Self::Monthly(day) => format!("monthly {day}"),
        }
    }

    /// First day of the period that `today` is in.
    fn start(self, today: Date) -> Option<Date> {
        match self {
            Self::Never => None,
            Self::Daily => Some(today),
            Self::Monthly(day) => {
                let start = today.on(day);
                Some(if start <= today { start } else { today.last_month().on(day) })
            }
        }
    }

    /// First day of the next period.
    pub fn next(self, today: Date) -> Option<Date> {
        match self {
            Self::Never => None,
            Self::Daily => Some(today.next_day()),
            Self::Monthly(day) => Some(self.start(today)?.next_month().on(day)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    pub bytes: u64,
    pub renewal: Renewal,
    /// Counts only on networks where the system says that data costs money.
    pub metered_only: bool,
}

impl Limit {
    pub fn counts(self, metered: bool) -> bool {
        metered || !self.metered_only
    }

    /// Wait for part of a day with a daily limit, a full day otherwise.
    pub fn observation_hours(self) -> u64 {
        if self.renewal == Renewal::Daily { 1 } else { 24 }
    }
}

/// At the pace observed while the meter was running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Forecast {
    pub daily: u64,
    /// No end-of-period total for a limit that never renews.
    pub projected: Option<u64>,
    /// Only when the limit is still ahead and will be reached before renewal.
    pub seconds_left: Option<u64>,
}

/// Two running totals, independent of optional history and the opening balance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pace {
    bytes: u64,
    seconds: u64,
    metered_only: bool,
}

impl Pace {
    fn read(value: &str) -> Option<Self> {
        let mut parts = value.split_whitespace();
        Some(Self {
            bytes: parts.next()?.parse().ok()?,
            seconds: parts.next()?.parse().ok()?,
            metered_only: parts.next()?.parse().ok()?,
        })
    }
}

/// How serious the use of a limit is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    #[default]
    Fine,
    Near,
    Reached,
}

/// What was used since the period began.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meter {
    start: Date,
    used: u64,
    pace: Pace,
    /// By name only. Connections are never stored.
    apps: HashMap<String, u64>,
    /// The last level the user was told about.
    warned: Level,
    /// The last measurement, to find out what happened while we were not running.
    seen: i64,
    boot: String,
    counters: HashMap<String, Traffic>,
    /// Whether that was counted already.
    caught_up: bool,
}

impl Meter {
    /// Starts to count now.
    pub fn new(now: Moment) -> Self {
        Self { start: now.date, seen: now.number(), caught_up: true, ..Self::default() }
    }

    pub fn used(&self) -> u64 {
        self.used
    }

    /// For what the internet provider counted before Bytewatch did.
    pub fn set_used(&mut self, bytes: u64) {
        self.used = bytes;
        self.apps.clear();
        self.pace = Pace::default();
    }

    pub fn forecast(&self, limit: Limit, now: Moment) -> Option<Forecast> {
        let Pace { bytes, seconds, metered_only } = self.pace;
        if metered_only != limit.metered_only
            || bytes == 0
            || seconds < limit.observation_hours() * 3600
            || limit.renewal.start(now.date).is_some_and(|start| start > self.start)
            || !(0..=MAX_INTERVAL).contains(&now.number().saturating_sub(self.seen))
        {
            return None;
        }
        let rate = bytes as f64 / seconds as f64;
        let remaining = limit.renewal.next(now.date).map(|date| date.number() * DAY - now.number());
        let projected = remaining.map(|time| self.used.saturating_add((rate * time as f64).round() as u64));
        let until = limit.bytes.saturating_sub(self.used) as f64 / rate;
        let before_reset = remaining.is_none_or(|time| until < time as f64);
        Some(Forecast {
            daily: (rate * DAY as f64).round() as u64,
            projected,
            seconds_left: (until > 0.0 && before_reset).then(|| until.ceil() as u64),
        })
    }

    pub fn level(&self, limit: Limit) -> Level {
        match () {
            () if self.used >= limit.bytes => Level::Reached,
            () if self.used as f64 >= limit.bytes as f64 * 0.8 => Level::Near,
            () => Level::Fine,
        }
    }

    /// The app that used the most.
    pub fn top_app(&self) -> Option<&str> {
        let top = self.apps.iter().max_by_key(|(name, bytes)| (**bytes, Reverse(*name)));
        top.filter(|(_, bytes)| **bytes > 0).map(|(name, _)| name.as_str())
    }

    /// Adds a reading. Returns a level when the user should hear about it, which
    /// happens once per period. `boot` changes with every start of the system.
    pub fn record(&mut self, reading: &Reading, limit: Limit, now: Moment, boot: &str) -> Option<Level> {
        let counts = limit.counts(reading.metered);
        let mut used = match () {
            () if !counts => 0,
            // Nobody knows which network was used while we were not running.
            () if self.caught_up || limit.metered_only => internet(reading),
            () => self.missed(reading, boot),
        };
        let reset = limit.renewal.start(now.date).filter(|start| *start > self.start);
        if let Some(start) = reset {
            // Part of what we missed may belong to the period before.
            let since_start = now.number() - start.number() * DAY;
            let since_seen = (now.number() - self.seen).max(1);
            if !self.caught_up && since_start < since_seen {
                used = (used as f64 * since_start as f64 / since_seen as f64) as u64;
            }
            (self.start, self.used, self.warned) = (start, 0, Level::Fine);
            self.apps.clear();
        }
        if reset.is_some() || self.pace.metered_only != limit.metered_only {
            self.pace = Pace { metered_only: limit.metered_only, ..Pace::default() };
        }
        // Offline catch-up, long gaps, clock jumps and the interval straddling
        // renewal affect the balance but cannot establish a live rate. A
        // half-second sampling interval can yield two readings in one second.
        let elapsed = now.number().saturating_sub(self.seen);
        if self.caught_up && reset.is_none() && (0..=MAX_INTERVAL).contains(&elapsed) {
            self.pace.bytes = self.pace.bytes.saturating_add(used);
            self.pace.seconds = self.pace.seconds.saturating_add(elapsed as u64);
        }
        self.used = self.used.saturating_add(used);
        for usage in reading.apps.iter().filter(|_| counts) {
            if !usage.remote.is_some_and(|remote| geo::is_local(remote.address)) {
                *self.apps.entry(usage.owner.app.name.clone()).or_default() += usage.traffic.sum();
            }
        }
        self.seen = now.number();
        boot.clone_into(&mut self.boot);
        self.counters = reading.interfaces.iter().cloned().collect();
        self.caught_up = true;

        let level = self.level(limit);
        let news = level > self.warned;
        self.warned = level;
        news.then_some(level)
    }

    /// Bytes since the last measurement of the previous run. The counters of the
    /// system start from zero when the computer does.
    fn missed(&self, reading: &Reading, boot: &str) -> u64 {
        if boot.is_empty() || self.boot.is_empty() {
            return internet(reading);
        }
        let before = |name: &str| {
            let known = self.counters.get(name).filter(|_| self.boot == boot);
            known.copied().unwrap_or_default()
        };
        let missed = reading.interfaces.iter().map(|(name, now)| counted_since(before(name), *now).sum());
        missed.sum()
    }

    pub fn write(&self) -> String {
        let mut out = format!(
            "# Data used since the limit started again\nstart = {}\nused = {}\nwarned = {}\nseen = {}\nboot = {}\n",
            self.start, self.used, self.warned as u8, self.seen, self.boot
        );
        let Pace { bytes, seconds, metered_only } = self.pace;
        out.push_str(&format!("pace = {bytes} {seconds} {metered_only}\n"));
        for (name, traffic) in &self.counters {
            out.push_str(&format!("interface = {} {} {name}\n", traffic.rx, traffic.tx));
        }
        let mut apps: Vec<_> = self.apps.iter().collect();
        apps.sort_by_key(|(name, bytes)| (Reverse(**bytes), *name));
        for (name, bytes) in apps.into_iter().take(MOST_APPS) {
            let name: String = name.chars().filter(|c| !c.is_control()).collect();
            out.push_str(&format!("app = {bytes} {name}\n"));
        }
        out
    }

    pub fn read(text: &str) -> Option<Self> {
        let mut this = Self::default();
        let mut start = None;
        for (name, value) in pairs(text) {
            match name {
                "start" => start = Date::read(value),
                "used" => this.used = value.parse().ok()?,
                // Earlier files lack this optional summary. A broken summary
                // should never cost the user their counter or warning state.
                "pace" => this.pace = Pace::read(value).unwrap_or_default(),
                "warned" => {
                    this.warned = match value {
                        "2" => Level::Reached,
                        "1" => Level::Near,
                        _ => Level::Fine,
                    }
                }
                "seen" => this.seen = value.parse().ok()?,
                "boot" => value.clone_into(&mut this.boot),
                "interface" => {
                    let mut parts = value.splitn(3, ' ');
                    let mut number = || parts.next()?.parse::<u64>().ok();
                    let traffic = Traffic { rx: number()?, tx: number()? };
                    this.counters.insert(parts.next()?.to_owned(), traffic);
                }
                "app" => {
                    let (bytes, name) = value.split_once(' ')?;
                    this.apps.insert(name.to_owned(), bytes.parse().ok()?);
                }
                _ => {}
            }
        }
        this.start = start?;
        Some(this)
    }
}

/// Traffic that leaves the local network.
///
/// The interfaces count everything. Subtracting what went to local addresses is
/// right, except in a VPN: there, company addresses are reached over the
/// internet. If it is not clear which connections are in the VPN, its own
/// connection shows that, so public traffic is the least that counts.
fn internet(reading: &Reading) -> u64 {
    let (mut local, mut public) = (0, 0);
    for usage in &reading.apps {
        match usage.remote {
            _ if usage.route == Some(Route::Vpn) => {}
            Some(remote) if geo::is_local(remote.address) => local += usage.traffic.sum(),
            Some(_) => public += usage.traffic.sum(),
            None => {}
        }
    }
    let total = reading.total.sum();
    total.saturating_sub(local).max(public.min(total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Owner, Protocol, Remote, Usage};
    use std::sync::Arc;

    fn date(text: &str) -> Date {
        Date::read(text).unwrap()
    }

    fn at(day: &str, hour: u32) -> Moment {
        Moment { date: date(day), seconds: hour * 3600 }
    }

    /// Bytes per app and address; counter of the only interface.
    fn reading(apps: &[(&str, [u8; 4], u64)], counter: u64) -> Reading {
        let usage = |(name, address, rx): &(&str, [u8; 4], u64)| Usage {
            owner: Arc::new(Owner::from(*name)),
            remote: Some(Remote { address: (*address).into(), port: 443, protocol: Protocol::Tcp }),
            traffic: Traffic { rx: *rx, tx: 0 },
            ..Usage::default()
        };
        let total = Traffic { rx: apps.iter().map(|app| app.2).sum(), tx: 0 };
        let interfaces = vec![("en0".to_owned(), Traffic { rx: counter, tx: 0 })];
        Reading { total, apps: apps.iter().map(usage).collect(), interfaces, ..Reading::default() }
    }

    const PUBLIC: [u8; 4] = [1, 1, 1, 1];
    const HOME: [u8; 4] = [192, 168, 1, 9];

    fn limit(bytes: u64, renewal: Renewal) -> Limit {
        Limit { bytes, renewal, metered_only: false }
    }

    #[test]
    fn days_are_counted_like_the_calendar() {
        assert_eq!(date("1970-01-01").number(), 0);
        assert_eq!(date("2000-03-01").number(), 11_017);
        assert_eq!(date("2026-12-26").number(), 20_813);
        assert_eq!(date("2028-02-29").next_day(), date("2028-03-01"));
        assert_eq!(date("2026-12-31").next_day(), date("2027-01-01"));
        for bad in ["2026-02-29", "2026-13-01", "2026-1", "", "x-1-1"] {
            assert_eq!(Date::read(bad), None, "{bad}");
        }
    }

    #[test]
    fn months_start_on_the_chosen_day() {
        let monthly = Renewal::Monthly(31);
        assert_eq!(monthly.start(date("2026-03-30")), Some(date("2026-02-28")));
        assert_eq!(monthly.start(date("2026-04-30")), Some(date("2026-04-30")));
        assert_eq!(monthly.next(date("2026-01-31")), Some(date("2026-02-28")));
        assert_eq!(monthly.next(date("2026-02-28")), Some(date("2026-03-31")));
        assert_eq!(Renewal::Monthly(15).next(date("2026-12-20")), Some(date("2027-01-15")));
        assert_eq!(Renewal::Never.next(date("2026-12-20")), None);
    }

    #[test]
    fn local_traffic_is_free_but_a_vpn_is_not() {
        assert_eq!(internet(&reading(&[("a", PUBLIC, 70), ("a", HOME, 30)], 0)), 70);
        // The VPN carries 100 for "a", which seems to talk to a local address.
        let mut vpn = reading(&[("a", HOME, 100), ("vpn", PUBLIC, 104)], 0);
        vpn.total = Traffic { rx: 104, tx: 0 };
        assert_eq!(internet(&vpn), 104);
        // Knowing the way helps when the VPN's own connection cannot be seen.
        vpn.apps.pop();
        assert_eq!(internet(&vpn), 4);
        vpn.apps[0].route = Some(Route::Vpn);
        assert_eq!(internet(&vpn), 104);
        // Without attribution everything counts.
        assert_eq!(internet(&Reading { total: Traffic { rx: 5, tx: 5 }, ..Reading::default() }), 10);
    }

    #[test]
    fn warns_once_and_again_after_the_limit_starts_over() {
        let limit = limit(100, Renewal::Daily);
        let mut meter = Meter::new(at("2026-12-01", 8));
        let mut use_bytes = |bytes, now| {
            let news = meter.record(&reading(&[("app", PUBLIC, bytes)], 0), limit, now, "");
            (news, meter.used())
        };
        let today = at("2026-12-01", 9);
        assert_eq!(use_bytes(70, today), (None, 70));
        assert_eq!(use_bytes(15, today), (Some(Level::Near), 85));
        assert_eq!(use_bytes(5, today), (None, 90));
        assert_eq!(use_bytes(20, today), (Some(Level::Reached), 110));
        assert_eq!(use_bytes(20, at("2026-12-02", 0)), (None, 20));
        // The clock going back does not start a new period.
        assert_eq!(use_bytes(65, today), (Some(Level::Near), 85));
    }

    #[test]
    fn counts_what_happened_while_it_was_closed() {
        let limit = limit(1_000_000, Renewal::Monthly(1));
        let mut meter = Meter::new(at("2026-12-10", 0));
        meter.record(&reading(&[("app", PUBLIC, 50)], 1_000), limit, at("2026-12-10", 1), "boot 1");
        let saved = meter.write();

        let mut same_boot = Meter::read(&saved).unwrap();
        same_boot.record(&reading(&[("app", PUBLIC, 10)], 1_600), limit, at("2026-12-11", 0), "boot 1");
        assert_eq!(same_boot.used(), 650);
        same_boot.record(&reading(&[("app", PUBLIC, 10)], 1_610), limit, at("2026-12-11", 0), "boot 1");
        assert_eq!(same_boot.used(), 660);

        let mut new_boot = Meter::read(&saved).unwrap();
        new_boot.record(&reading(&[], 300), limit, at("2026-12-11", 0), "boot 2");
        assert_eq!(new_boot.used(), 350);

        // Half of the time in between belongs to January.
        let mut next_month = Meter::read(&saved).unwrap();
        next_month.seen = at("2026-12-31", 0).number();
        next_month.record(&reading(&[], 1_200), limit, at("2027-01-02", 0), "boot 1");
        assert_eq!((next_month.used(), next_month.start), (100, date("2027-01-01")));
    }

    #[test]
    fn can_count_only_where_data_costs_money() {
        let limit = Limit { metered_only: true, ..limit(100, Renewal::Never) };
        let mut meter = Meter::new(at("2026-12-10", 0));
        let mut use_bytes = |bytes, metered| {
            let reading = Reading { metered, ..reading(&[("app", PUBLIC, bytes)], 1_000) };
            let news = meter.record(&reading, limit, at("2026-12-10", 1), "boot 1");
            (news, meter.used(), meter.top_app().is_some())
        };
        assert_eq!(use_bytes(500, false), (None, 0, false));
        assert_eq!(use_bytes(85, true), (Some(Level::Near), 85, true));
        assert_eq!(use_bytes(500, false), (None, 85, true));
        // What happened in the meantime may have been on another network.
        let mut later = Meter::read(&meter.write()).unwrap();
        let reading = Reading { metered: true, ..reading(&[("app", PUBLIC, 5)], 9_000) };
        later.record(&reading, limit, at("2026-12-10", 2), "boot 1");
        assert_eq!(later.used(), 90);
    }

    #[test]
    fn daily_forecast_uses_observations_not_the_opening_balance_or_time_since_midnight() {
        let start = at("2026-12-01", 18);
        let mut meter = Meter::new(start);
        meter.set_used(50_000);
        let plan = limit(57_200, Renewal::Daily);
        let sample = reading(&[("video", PUBLIC, 5), ("nas", HOME, 50)], 0);
        for step in 1..=720 {
            let now = Moment { seconds: start.seconds + step * 5, ..start };
            meter.record(&sample, plan, now, "");
            if step < 720 {
                assert_eq!(meter.forecast(plan, now), None);
            }
        }
        let now = at("2026-12-01", 19);
        assert_eq!(meter.top_app(), Some("video"));
        assert_eq!(
            meter.forecast(plan, now),
            Some(Forecast { daily: 86_400, projected: Some(71_600), seconds_left: Some(3600) })
        );
        for bytes in [53_600, 71_600, 80_000] {
            // Already used up, exactly at reset, or after reset.
            assert_eq!(meter.forecast(limit(bytes, Renewal::Daily), now).unwrap().seconds_left, None);
        }
        let next = at("2026-12-02", 0);
        assert_eq!(meter.forecast(plan, next), None);
        meter.record(&sample, plan, next, "");
        assert_eq!(meter.used(), 5);
        assert_eq!(meter.forecast(plan, next), None);
    }

    #[test]
    fn forecast_survives_restart_and_skips_unobserved_intervals() {
        let now = at("2028-02-28", 12);
        let plan = limit(272_800, Renewal::Monthly(31));
        let pace = Pace { bytes: 172_800, seconds: 86_400, metered_only: false };
        let mut meter = Meter { pace, used: 172_800, start: date("2028-02-25"), ..Meter::new(now) };
        meter.record(&reading(&[], 10), plan, now, "boot");
        let mut resumed = Meter::read(&meter.write()).unwrap();
        let later = at("2028-02-28", 13);
        resumed.record(&reading(&[], 10_010), plan, later, "boot");
        assert_eq!(resumed.used(), 182_800);
        assert_eq!(resumed.pace, pace);
        assert_eq!(
            resumed.forecast(plan, later),
            Some(Forecast { daily: 172_800, projected: Some(262_000), seconds_left: None })
        );
        assert_eq!(
            resumed.forecast(limit(plan.bytes, Renewal::Never), later),
            Some(Forecast { daily: 172_800, projected: None, seconds_left: Some(45_000) })
        );
        resumed.record(&reading(&[("video", PUBLIC, 100)], 10_110), plan, at("2028-02-28", 14), "boot");
        assert_eq!(resumed.pace, pace);
        assert_eq!(resumed.forecast(plan, later), None); // clock went back
        resumed.set_used(100);
        assert_eq!(resumed.forecast(plan, at("2028-02-28", 14)), None);
    }

    #[test]
    fn forecast_does_not_mix_metered_and_all_network_paces() {
        let start = at("2026-12-01", 9);
        let plan = limit(1_000_000, Renewal::Daily);
        let mut meter = Meter::new(start);
        meter.pace = Pace { bytes: 7_200, seconds: 3600, metered_only: false };
        let metered = Limit { metered_only: true, ..plan };
        assert_eq!(meter.forecast(metered, start), None);
        let mut sample = reading(&[("video", PUBLIC, 5)], 0);
        let mut now = start;
        for step in 1..=720 {
            now.seconds += 5;
            sample.metered = step % 2 == 0;
            meter.record(&sample, metered, now, "");
        }
        assert_eq!(meter.used(), 1800);
        assert_eq!(meter.forecast(metered, now).unwrap().daily, 43_200);
        assert_eq!(meter.forecast(plan, now), None);
    }

    #[test]
    fn old_or_incomplete_usage_files_cannot_invent_a_rate() {
        let now = at("2026-12-01", 12);
        for summary in ["", "pace = bad", "pace = 0 86400 false", "pace = 10 0 false"] {
            let saved =
                format!("start = 2026-12-01\nused = 100\nseen = {}\napp = 0 idle\n{summary}", now.number());
            let meter = Meter::read(&saved).unwrap();
            assert_eq!(meter.used(), 100);
            assert_eq!(meter.top_app(), None);
            assert_eq!(meter.forecast(limit(500, Renewal::Daily), now), None);
        }
    }

    #[test]
    fn survives_a_restart() {
        let limit = limit(100, Renewal::Never);
        let mut meter = Meter::new(at("2026-12-10", 0));
        let apps = [("Some = App", PUBLIC, 90), ("b", PUBLIC, 4), ("nas", HOME, 500)];
        meter.record(&reading(&apps, 7), limit, at("2026-12-10", 1), "boot 1");
        let read = Meter::read(&meter.write()).unwrap();
        assert_eq!(Meter { caught_up: true, ..read.clone() }, meter);
        assert_eq!((read.top_app(), read.used(), read.warned), (Some("Some = App"), 94, Level::Near));
        assert_eq!(Meter::read("used = 5"), None);
        assert_eq!(Meter::read("start = 2026-12-01\nused = x"), None);
    }
}
