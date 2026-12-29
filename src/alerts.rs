//! Tells the user about apps that do something worth knowing.
//!
//! Only traffic that leaves the local network counts, so a backup to a disk at
//! home never raises an alert. Everything here is off until the user wants it.

use crate::geo;
use crate::model::{Reading, Traffic, UNATTRIBUTED};
use crate::quota::{Date, Moment};
use crate::settings::pairs;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Apps remembered as known. The oldest are forgotten first.
const MOST_KNOWN: usize = 5_000;
/// The first day only teaches us which apps there are.
const LEARNING: i64 = 24 * 60 * 60;
/// Minutes until the same app can raise the same alert again.
const QUIET: u64 = 60;
/// Minutes that count as a long upload.
pub const LONG: usize = 10;
/// Bytes per minute that make an upload worth mentioning: 50 KB/s.
const UPLOADING: u64 = 3_000_000;

/// What the user wants to hear about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    pub new_apps: bool,
    pub long_uploads: bool,
    /// Bytes within an hour.
    pub heavy_use: Option<u64>,
    /// Bytes per day, by the name of the app.
    pub app_limits: BTreeMap<String, u64>,
}

impl Rules {
    pub fn any(&self) -> bool {
        self.new_apps || self.long_uploads || self.heavy_use.is_some() || !self.app_limits.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    NewApp,
    /// Uploaded during the last `LONG` minutes.
    LongUpload(u64),
    /// Used during the last hour.
    HeavyUse(u64),
    /// The daily limit that was reached.
    AppLimit(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub app: String,
    /// Where the program is, to find its icon.
    pub path: String,
    pub kind: Kind,
}

/// Traffic of one app in one minute.
#[derive(Clone, Copy, Debug, Default)]
struct Minute {
    number: u64,
    traffic: Traffic,
}

/// What one app did lately.
#[derive(Clone, Debug, Default)]
struct Recent {
    /// The last hour, oldest first. Minutes without traffic are left out.
    minutes: VecDeque<Minute>,
    /// No alerts of these kinds before that minute.
    quiet_upload: u64,
    quiet_use: u64,
}

impl Recent {
    fn add(&mut self, number: u64, traffic: Traffic) {
        match self.minutes.back_mut() {
            Some(last) if last.number == number => last.traffic += traffic,
            _ => self.minutes.push_back(Minute { number, traffic }),
        }
    }

    /// Bytes uploaded in the last complete minutes, if it was a long upload.
    /// Calls send about as much as they receive and are not meant.
    fn long_upload(&self, now: u64) -> Option<u64> {
        let first = now.checked_sub(LONG as u64)?;
        let complete = self.minutes.iter().filter(|minute| (first..now).contains(&minute.number));
        let mut uploading = complete
            .map(|minute| minute.traffic)
            .filter(|traffic| traffic.tx >= UPLOADING && traffic.tx >= traffic.rx.saturating_mul(2));
        let (count, sum) = uploading.by_ref().fold((0, 0), |(count, sum), t| (count + 1, sum + t.tx));
        (count == LONG).then_some(sum)
    }

    fn sum(&self) -> u64 {
        self.minutes.iter().map(|minute| minute.traffic.sum()).sum()
    }
}

/// Use of all apps today, so that a new limit knows what was used before it.
/// Only apps with a limit are stored.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Day {
    date: Date,
    used: HashMap<String, u64>,
    /// Apps whose limit was reported today.
    reported: HashSet<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Watcher {
    /// In the order they were first seen.
    known: VecDeque<String>,
    /// The same names, to find them quickly.
    names: HashSet<String>,
    /// When learning started, in seconds since 1970. `None` while new apps do not
    /// matter.
    learning_since: Option<i64>,
    day: Day,
    recent: HashMap<String, Recent>,
    /// Seconds measured so far.
    elapsed: f64,
    changed: bool,
}

impl Watcher {
    /// Call this when the rules change, so nothing is stored that no rule needs.
    pub fn follow(&mut self, rules: &Rules, now: Moment) {
        match (rules.new_apps, self.learning_since) {
            (true, None) => {
                self.learning_since = Some(now.number());
                self.changed = true;
            }
            (false, Some(_)) => {
                self.learning_since = None;
                self.known.clear();
                self.names.clear();
                self.changed = true;
            }
            _ => {}
        }
        // A higher limit can be reached once more.
        let used = &self.day.used;
        self.day.reported.retain(|app| {
            let limit = rules.app_limits.get(app);
            limit.is_some_and(|limit| used.get(app).is_some_and(|used| used >= limit))
        });
    }

    /// What an app used today, as far as it was measured.
    pub fn used_today(&self, app: &str) -> u64 {
        self.day.used.get(app).copied().unwrap_or(0)
    }

    /// Whether `write` would say something new and important.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub fn record(&mut self, reading: &Reading, seconds: f64, rules: &Rules, now: Moment) -> Vec<Alert> {
        self.elapsed += seconds.max(0.0);
        let mut apps: BTreeMap<&str, (Traffic, &str)> = BTreeMap::new();
        for usage in &reading.apps {
            let app = &usage.owner.app.name;
            let local = usage.remote.is_some_and(|remote| geo::is_local(remote.address));
            if !local && !usage.traffic.is_zero() && app != UNATTRIBUTED {
                let entry = apps.entry(app).or_insert((Traffic::default(), &usage.owner.path));
                entry.0 += usage.traffic;
            }
        }
        let mut alerts = Vec::new();
        self.new_apps(reading, rules, now, &mut alerts);
        self.recent_use(&apps, rules, &mut alerts);
        self.daily_limits(&apps, rules, now, &mut alerts);
        alerts
    }

    fn new_apps(&mut self, reading: &Reading, rules: &Rules, now: Moment, alerts: &mut Vec<Alert>) {
        let Some(since) = self.learning_since.filter(|_| rules.new_apps) else { return };
        // A clock that was set back must not extend the first day.
        let learning = (0..LEARNING).contains(&(now.number() - since));
        for usage in &reading.apps {
            let app = &usage.owner.app.name;
            // Without an address we cannot tell whether it was the internet.
            let internet = usage.remote.is_some_and(|remote| !geo::is_local(remote.address));
            if !internet || usage.traffic.is_zero() || app == UNATTRIBUTED || self.names.contains(app) {
                continue;
            }
            self.names.insert(app.clone());
            self.known.push_back(app.clone());
            if self.known.len() > MOST_KNOWN
                && let Some(oldest) = self.known.pop_front()
            {
                self.names.remove(&oldest);
            }
            self.changed = true;
            if !learning {
                alerts.push(Alert { app: app.clone(), path: usage.owner.path.clone(), kind: Kind::NewApp });
            }
        }
    }

    fn recent_use(&mut self, apps: &BTreeMap<&str, (Traffic, &str)>, rules: &Rules, alerts: &mut Vec<Alert>) {
        if !rules.long_uploads && rules.heavy_use.is_none() {
            self.recent.clear();
            return;
        }
        let now = (self.elapsed / 60.0) as u64;
        for recent in self.recent.values_mut() {
            while recent.minutes.front().is_some_and(|minute| minute.number + 60 <= now) {
                recent.minutes.pop_front();
            }
        }
        self.recent.retain(|_, recent| {
            !recent.minutes.is_empty() || recent.quiet_use.max(recent.quiet_upload) > now
        });
        for (app, (traffic, path)) in apps {
            let recent = self.recent.entry((*app).to_owned()).or_default();
            recent.add(now, *traffic);
            let mut alert = |kind| alerts.push(Alert { app: (*app).into(), path: (*path).into(), kind });
            if rules.long_uploads
                && now >= recent.quiet_upload
                && let Some(sent) = recent.long_upload(now)
            {
                recent.quiet_upload = now + QUIET;
                alert(Kind::LongUpload(sent));
            }
            let used = recent.sum();
            if rules.heavy_use.is_some_and(|most| used >= most) && now >= recent.quiet_use {
                recent.quiet_use = now + QUIET;
                alert(Kind::HeavyUse(used));
            }
        }
    }

    fn daily_limits(
        &mut self,
        apps: &BTreeMap<&str, (Traffic, &str)>,
        rules: &Rules,
        now: Moment,
        alerts: &mut Vec<Alert>,
    ) {
        // The clock going back does not start a new day.
        if now.date > self.day.date {
            self.day = Day { date: now.date, ..Day::default() };
            self.changed |= !rules.app_limits.is_empty();
        }
        for (app, (traffic, path)) in apps {
            let used = self.day.used.entry((*app).to_owned()).or_default();
            *used += traffic.sum();
            let Some(limit) = rules.app_limits.get(*app) else { continue };
            if *used >= *limit && self.day.reported.insert((*app).to_owned()) {
                self.changed = true;
                alerts.push(Alert { app: (*app).into(), path: (*path).into(), kind: Kind::AppLimit(*limit) });
            }
        }
    }

    /// `None` when there is nothing to remember.
    pub fn write(&self, rules: &Rules) -> Option<String> {
        if self.learning_since.is_none() && rules.app_limits.is_empty() {
            return None;
        }
        let mut out = String::from("# What the alerts need to remember\n");
        let mut add = |name: &str, value: &str| {
            let value: String = value.chars().filter(|c| !c.is_control()).collect();
            out.push_str(&format!("{name} = {value}\n"));
        };
        if let Some(since) = self.learning_since {
            add("learning_since", &since.to_string());
        }
        for app in &self.known {
            add("known", app);
        }
        if !rules.app_limits.is_empty() {
            add("day", &self.day.date.to_string());
        }
        for app in rules.app_limits.keys() {
            let bytes = self.used_today(app);
            add("used", &format!("{bytes} {app}"));
        }
        let reported: BTreeMap<_, _> = self.day.reported.iter().map(|app| (app, ())).collect();
        for app in reported.keys() {
            add("reported", app);
        }
        Some(out)
    }

    /// Lines that make no sense are skipped.
    pub fn read(text: &str) -> Self {
        let mut this = Self::default();
        for (name, value) in pairs(text) {
            match name {
                "learning_since" => this.learning_since = value.parse().ok(),
                "known" => {
                    if this.names.insert(value.to_owned()) {
                        this.known.push_back(value.to_owned());
                    }
                }
                "day" => this.day.date = Date::read(value).unwrap_or_default(),
                "used" => {
                    if let Some((bytes, app)) = value.split_once(' ')
                        && let Ok(bytes) = bytes.parse()
                    {
                        this.day.used.insert(app.to_owned(), bytes);
                    }
                }
                "reported" => {
                    this.day.reported.insert(value.to_owned());
                }
                _ => {}
            }
        }
        this
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Owner, Protocol, Remote, Usage};
    use std::sync::Arc;

    const PUBLIC: [u8; 4] = [1, 1, 1, 1];
    const HOME: [u8; 4] = [192, 168, 1, 9];

    fn reading(apps: &[(&str, [u8; 4], u64, u64)]) -> Reading {
        let usage = |(name, address, rx, tx): &(&str, [u8; 4], u64, u64)| Usage {
            owner: Arc::new(Owner::from(*name)),
            remote: Some(Remote { address: (*address).into(), port: 443, protocol: Protocol::Tcp }),
            traffic: Traffic { rx: *rx, tx: *tx },
            ..Usage::default()
        };
        Reading { apps: apps.iter().map(usage).collect(), ..Reading::default() }
    }

    fn at(day: u8, hour: u32) -> Moment {
        Moment { date: Date { year: 2026, month: 12, day }, seconds: hour * 3600 }
    }

    fn found(alerts: &[Alert]) -> Vec<(&str, Kind)> {
        alerts.iter().map(|alert| (alert.app.as_str(), alert.kind)).collect()
    }

    #[test]
    fn new_apps_are_reported_once_after_a_day_of_learning() {
        let rules = Rules { new_apps: true, ..Rules::default() };
        let mut watcher = Watcher::default();
        watcher.follow(&rules, at(1, 8));
        let mut see = |apps: &[(&str, [u8; 4], u64, u64)], now| {
            let alerts = watcher.record(&reading(apps), 1.0, &rules, now);
            alerts.into_iter().map(|alert| alert.app).collect::<Vec<_>>()
        };
        assert!(see(&[("mail", PUBLIC, 1, 1)], at(1, 9)).is_empty());
        let later = at(2, 9);
        assert!(
            see(&[("mail", PUBLIC, 1, 1), ("printer", HOME, 5, 5), ("idle", PUBLIC, 0, 0)], later).is_empty()
        );
        assert_eq!(see(&[("game", PUBLIC, 1, 1), ("game", PUBLIC, 1, 1)], later), ["game"]);
        assert!(see(&[("game", PUBLIC, 1, 1)], later).is_empty());
        // The clock was set back. That is no reason to go on learning.
        assert_eq!(see(&[("chat", PUBLIC, 1, 1)], at(1, 1)), ["chat"]);
    }

    #[test]
    fn long_uploads_are_reported_but_calls_are_not() {
        let rules = Rules { long_uploads: true, ..Rules::default() };
        let mut watcher = Watcher::default();
        let mut minutes = Vec::new();
        for minute in 0..75 {
            // "break" stops for a minute, "call" receives as much as it sends.
            let paused = if minute % 8 == 0 { 0 } else { 6_000_000 };
            let apps = [
                ("sync", PUBLIC, 10, 5_000_000),
                ("call", PUBLIC, 9_000_000, 9_000_000),
                ("break", PUBLIC, 1, paused),
                ("nas", HOME, 0, 900_000_000),
                ("slow", PUBLIC, 0, 100_000),
            ];
            for alert in watcher.record(&reading(&apps), 60.0, &rules, at(1, 0)) {
                minutes.push((minute, alert.app, alert.kind));
            }
        }
        let upload = Kind::LongUpload(50_000_000);
        assert_eq!(minutes, [(10, "sync".into(), upload), (70, "sync".into(), upload)]);
    }

    #[test]
    fn heavy_use_counts_the_last_hour() {
        let rules = Rules { heavy_use: Some(1_000), ..Rules::default() };
        let mut watcher = Watcher::default();
        let mut use_bytes = |bytes, minutes: f64| {
            let alerts =
                watcher.record(&reading(&[("app", PUBLIC, bytes, 0)]), minutes * 60.0, &rules, at(1, 0));
            alerts.first().map(|alert| alert.kind)
        };
        assert_eq!(use_bytes(600, 1.0), None);
        assert_eq!(use_bytes(300, 61.0), None); // The first 600 are too old by now.
        assert_eq!(use_bytes(700, 1.0), Some(Kind::HeavyUse(1_000)));
        assert_eq!(use_bytes(5_000, 30.0), None); // Said already.
        assert_eq!(use_bytes(1_000, 30.0), Some(Kind::HeavyUse(6_000)));
    }

    #[test]
    fn a_daily_limit_is_reported_once_a_day() {
        let mut rules = Rules::default();
        rules.app_limits.insert("game".into(), 100);
        let mut watcher = Watcher::default();
        watcher.follow(&rules, at(1, 0));
        let play = |watcher: &mut Watcher, rules: &Rules, bytes, now| {
            let apps = [("game", PUBLIC, bytes, 0), ("other", PUBLIC, 500, 0), ("game", HOME, 500, 0)];
            watcher.record(&reading(&apps), 1.0, rules, now)
        };
        assert!(play(&mut watcher, &rules, 60, at(1, 1)).is_empty());
        let limit = |bytes| [("game", Kind::AppLimit(bytes))];
        assert_eq!(found(&play(&mut watcher, &rules, 60, at(1, 2))), limit(100));
        assert!(play(&mut watcher, &rules, 60, at(1, 3)).is_empty());
        assert_eq!((watcher.used_today("game"), watcher.used_today("other")), (180, 1500));
        // It survives a restart, and a higher limit counts again.
        let mut watcher = Watcher::read(&watcher.write(&rules).unwrap());
        assert_eq!((watcher.used_today("game"), watcher.used_today("other")), (180, 0));
        assert!(play(&mut watcher, &rules, 10, at(1, 4)).is_empty());
        rules.app_limits.insert("game".into(), 200);
        watcher.follow(&rules, at(1, 4));
        assert_eq!(found(&play(&mut watcher, &rules, 10, at(1, 5))), limit(200));
        assert!(play(&mut watcher, &rules, 10, at(2, 0)).is_empty());
        assert_eq!(watcher.used_today("game"), 10);
        rules.app_limits.clear();
        watcher.follow(&rules, at(2, 0));
        assert_eq!(watcher.write(&rules), None);
    }

    #[test]
    fn known_apps_are_only_stored_while_they_matter() {
        let mut rules = Rules { new_apps: true, ..Rules::default() };
        let mut watcher = Watcher::default();
        watcher.follow(&rules, at(1, 0));
        watcher.record(&reading(&[("Some = App", PUBLIC, 1, 0)]), 1.0, &rules, at(1, 0));
        assert!(watcher.take_changed() && !watcher.take_changed());
        let mut again = Watcher::read(&watcher.write(&rules).unwrap());
        assert!(again.record(&reading(&[("Some = App", PUBLIC, 1, 0)]), 1.0, &rules, at(9, 0)).is_empty());
        assert!(!again.take_changed());
        rules.new_apps = false;
        again.follow(&rules, at(9, 0));
        assert_eq!(again.write(&rules), None);
        assert!(Watcher::read("known\nused = x y\nday = never\n= =").write(&Rules::default()).is_none());
    }
}
