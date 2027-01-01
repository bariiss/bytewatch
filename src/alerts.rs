//! Tells the user about apps that do something worth knowing.
//!
//! Only traffic that leaves the local network counts, so a backup to a disk at
//! home never raises an alert. Everything here is off until the user wants it.

mod behavior;
mod transfer;

pub use transfer::{Direction, Transfer};

use self::behavior::Behavior;
use crate::calls;
use crate::diagnosis::Finding;
use crate::geo::{self, Country, Network};
use crate::model::{Listener, Model, Reading, Route, Traffic, UNATTRIBUTED};
use crate::quota::{Date, Moment};
use crate::settings::pairs;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

/// Apps remembered as known. The oldest are forgotten first.
const MOST_KNOWN: usize = 5_000;
/// An app may include several helper programs.
const MOST_PATHS: usize = 16;
/// The first day only teaches us which apps there are.
const LEARNING: i64 = 24 * 60 * 60;
/// Minutes until the same app can raise the same alert again.
const QUIET: u64 = 60;
/// Minutes that count as a long upload.
pub const LONG: usize = 10;
/// Bytes per minute that make an upload worth mentioning: 50 KB/s.
const UPLOADING: u64 = 3_000_000;
/// Seconds in which open ports are only learned. Some systems tell about them
/// one after the other.
const LEARNING_PORTS: f64 = 30.0;
/// Ports from here on are handed out by chance, so their number says nothing.
const FIRST_RANDOM_PORT: u16 = 32_768;
/// Stands for all ports from `FIRST_RANDOM_PORT`.
const ANY_PORT: u16 = 0;
/// An app that opened so many ports is no news anymore.
const MOST_PORTS: usize = 100;
/// Days of use on which the countries of an app are only learned.
const LEARNING_DAYS: u8 = 3;
/// An app that talks to so many countries talks to all of them, such as a browser.
const MOST_COUNTRIES: usize = 8;
/// Bytes exchanged with a country before it is worth an alert. Less can be a single
/// picture on a website.
const NOTEWORTHY: u64 = 10_000;
/// Seconds that a call has to have trouble, and until it is reported again.
const TROUBLE: f64 = 5.0;
const CALL_QUIET: f64 = 10.0 * 60.0;
/// Seconds without direct traffic, after which it is worth an alert again.
const CALM: f64 = 5.0 * 60.0;

/// Stable FNV-1a identifier for the local file. This avoids storing paths in
/// plain text. It neither authenticates a binary nor hides a guessable name.
fn fingerprint(value: &str) -> u64 {
    value
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

/// What the user wants to hear about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// Local clock deadlines in seconds. i64::MAX means until unmuted.
    pub muted: BTreeMap<String, i64>,
    pub quiet_calls: bool,
    pub quiet_nights: bool,
    pub new_apps: bool,
    pub long_uploads: bool,
    /// Bytes within an hour.
    pub heavy_use: Option<u64>,
    /// Bytes per day, by the name of the app.
    pub app_limits: BTreeMap<String, u64>,
    /// One rolling transfer threshold per app name.
    pub transfers: BTreeMap<String, Transfer>,
    pub new_ports: bool,
    /// Names of apps that should reach the internet through a VPN only.
    pub vpn_apps: BTreeSet<String>,
    /// Calls that are likely to stutter.
    pub calls: bool,
    pub new_countries: bool,
    /// Learn each app's usual traffic and port exposure locally.
    pub behavior: bool,
}

impl Rules {
    pub fn any(&self) -> bool {
        let for_all = self.new_apps || self.long_uploads || self.heavy_use.is_some() || self.new_ports;
        let for_all = for_all || self.calls || self.new_countries || self.behavior;
        for_all || !self.transfers.is_empty() || !self.app_limits.is_empty() || !self.vpn_apps.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    NewApp,
    UploadSpike(String),
    BackgroundUpload(u64),
    RepeatedOutages(usize),
    VpnChange(usize),
    /// Uploaded during the last `LONG` minutes.
    LongUpload(u64),
    /// Used during the last hour.
    HeavyUse(u64),
    /// The daily limit that was reached.
    AppLimit(u64),
    /// Exceeded the configured transfer volume in the rolling window.
    Transfer(Transfer),
    /// Opened to the network.
    NewPort(u16),
    /// The way it took instead of the VPN.
    OutsideVpn(Route),
    /// A call is likely to stutter, and this is why.
    Call(Finding),
    NewCountry(Country),
    /// Bytes sent in a minute, compared with a typical active minute.
    UnusualUpload {
        sent: u64,
        usual: u64,
    },
    /// Hour of the day on the user's clock (0 to 23).
    UnusualHour(u8),
    NewNetwork(Network),
    /// A previously address-specific port now listens on all interfaces.
    WiderPort(u16),
}

#[derive(Clone, Debug, PartialEq)]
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

/// Ports that were open to the network at some time, by the name of the app.
#[derive(Clone, Debug, Default)]
struct Ports {
    known: BTreeMap<String, BTreeSet<u16>>,
    /// Seconds left in which every port counts as known.
    learning: f64,
}

/// Countries that an app talked to.
#[derive(Clone, Debug, Default)]
struct Travels {
    known: BTreeSet<Country>,
    /// Days of use so far, and the last of them.
    days: u8,
    last: Date,
    /// Bytes exchanged with countries that are not known yet.
    pending: HashMap<Country, u64>,
}

/// When an app last went around the VPN, in seconds measured so far.
#[derive(Clone, Copy, Debug)]
struct Outside {
    last: f64,
    reported: f64,
    /// Whether it used the VPN since it was reported.
    returned: bool,
}

impl Travels {
    /// Reads "3 2026-12-30 DE,US Some App".
    fn read(line: &str) -> Option<(String, Self)> {
        let mut parts = line.splitn(4, ' ');
        let (days, last) = (parts.next()?.parse().ok()?, Date::read(parts.next()?)?);
        let codes = parts.next()?.split(',');
        let known = codes.filter_map(|code| Country::by_code(code.as_bytes().try_into().ok()?));
        Some((parts.next()?.to_owned(), Self { known: known.collect(), days, last, ..Self::default() }))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Watcher {
    /// In the order they were first seen.
    known: VecDeque<String>,
    /// Known paths per name. Empty when only the name was available.
    names: HashMap<String, BTreeSet<u64>>,
    /// When learning started, in seconds since 1970. `None` while new apps do not
    /// matter.
    learning_since: Option<i64>,
    day: Day,
    recent: HashMap<String, Recent>,
    transfers: HashMap<String, transfer::Window>,
    /// `None` while new ports do not matter.
    ports: Option<Ports>,
    outside: HashMap<String, Outside>,
    /// By the name of the app. `None` while new countries do not matter.
    travels: Option<BTreeMap<String, Travels>>,
    behavior: Behavior,
    /// Seconds that the current call has had trouble.
    trouble: f64,
    /// When trouble with a call was last reported, in seconds measured so far.
    call_reported: Option<f64>,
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
            (false, _) if self.learning_since.is_some() || !self.known.is_empty() => {
                self.learning_since = None;
                self.known.clear();
                self.names.clear();
                self.changed = true;
            }
            _ => {}
        }
        if !rules.behavior {
            self.changed |= !self.behavior.is_empty();
            self.behavior = Behavior::default();
        }
        match (rules.new_ports, &self.ports) {
            (true, None) => {
                self.ports = Some(Ports { learning: LEARNING_PORTS, ..Ports::default() });
            }
            (false, Some(_)) => {
                self.ports = None;
                self.changed = true;
            }
            _ => {}
        }
        match (rules.new_countries, &self.travels) {
            (true, None) => {
                self.travels = Some(BTreeMap::new());
                self.changed = true;
            }
            (false, Some(_)) => {
                self.travels = None;
                self.changed = true;
            }
            _ => {}
        }
        self.transfers.retain(|app, window| rules.transfers.get(app) == Some(&window.rule));
        self.outside.retain(|app, _| rules.vpn_apps.contains(app));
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
        self.transfer_alerts(&apps, rules, &mut alerts);
        self.daily_limits(&apps, rules, now, &mut alerts);
        self.new_ports(&reading.listeners, seconds, &mut alerts);
        self.outside_vpn(reading, rules, &mut alerts);
        self.new_countries(reading, now, &mut alerts);
        if rules.behavior {
            self.changed |= self.behavior.record(reading, seconds, now, &mut alerts);
        }
        alerts
    }

    /// Call this after the model has taken over the reading.
    pub fn call(&mut self, model: &Model, seconds: f64, rules: &Rules) -> Option<Alert> {
        let finding = model.diagnosis.finding();
        let app = model.calls.app().filter(|_| rules.calls && finding.is_problem());
        let Some(app) = app else {
            self.trouble = 0.0;
            return None;
        };
        self.trouble += seconds.max(0.0);
        let quiet = self.call_reported.is_some_and(|last| self.elapsed - last < CALL_QUIET);
        if quiet || self.trouble < TROUBLE {
            return None;
        }
        self.call_reported = Some(self.elapsed);
        let path = model.apps.get(app).map_or("", |app| app.path()).to_owned();
        Some(Alert { app: calls::app_name(app).to_owned(), path, kind: Kind::Call(finding.clone()) })
    }

    fn new_countries(&mut self, reading: &Reading, now: Moment, alerts: &mut Vec<Alert>) {
        let Some(travels) = &mut self.travels else { return };
        for usage in &reading.apps {
            let app = &usage.owner.app.name;
            let Some(remote) = usage.remote else { continue };
            if usage.traffic.is_zero() || app == UNATTRIBUTED || geo::is_local(remote.address) {
                continue;
            }
            if !travels.contains_key(app) {
                if travels.len() >= MOST_KNOWN {
                    continue;
                }
                travels.insert(app.clone(), Travels::default());
            }
            let Some(travel) = travels.get_mut(app) else { continue };
            if now.date > travel.last {
                (travel.days, travel.last) = (travel.days.saturating_add(1), now.date);
                self.changed = true;
            }
            let Some(country) = geo::place(remote.address).country else { continue };
            if travel.known.len() >= MOST_COUNTRIES || travel.known.contains(&country) {
                continue;
            }
            let learning = travel.days <= LEARNING_DAYS;
            let moved = travel.pending.entry(country).or_default();
            *moved += usage.traffic.sum();
            if !learning && *moved < NOTEWORTHY {
                continue;
            }
            travel.pending.remove(&country);
            travel.known.insert(country);
            self.changed = true;
            if !learning {
                let (app, path) = (app.clone(), usage.owner.path.clone());
                alerts.push(Alert { app, path, kind: Kind::NewCountry(country) });
            }
        }
    }

    fn new_apps(&mut self, reading: &Reading, rules: &Rules, now: Moment, alerts: &mut Vec<Alert>) {
        let Some(since) = self.learning_since.filter(|_| rules.new_apps) else { return };
        // A clock that was set back must not extend the first day.
        let learning = (0..LEARNING).contains(&now.number().saturating_sub(since));
        for usage in &reading.apps {
            let app = &usage.owner.app.name;
            // Without an address we cannot tell whether it was the internet.
            let internet = usage.remote.is_some_and(|remote| !geo::is_local(remote.address));
            if !internet || usage.traffic.is_zero() || app == UNATTRIBUTED {
                continue;
            }
            let path = &usage.owner.path;
            let id = (!path.is_empty()).then(|| fingerprint(path));
            if self.remember(app, id) && !learning {
                alerts.push(Alert { app: app.clone(), path: path.clone(), kind: Kind::NewApp });
            }
        }
    }

    /// Whether this is a new name or another executable using a known name.
    /// A legacy entry acquires its first path silently after an upgrade.
    fn remember(&mut self, app: &str, id: Option<u64>) -> bool {
        if let Some(paths) = self.names.get_mut(app) {
            let Some(id) = id else { return false };
            if paths.len() >= MOST_PATHS || !paths.insert(id) {
                return false;
            }
            self.changed = true;
            return paths.len() > 1;
        }
        self.names.insert(app.to_owned(), id.into_iter().collect());
        self.known.push_back(app.to_owned());
        if self.known.len() > MOST_KNOWN
            && let Some(oldest) = self.known.pop_front()
        {
            self.names.remove(&oldest);
        }
        self.changed = true;
        true
    }

    fn new_ports(&mut self, listeners: &[Listener], seconds: f64, alerts: &mut Vec<Alert>) {
        let Some(ports) = &mut self.ports else { return };
        let learning = ports.learning > 0.0;
        for Listener { owner, address, port } in listeners {
            let app = &owner.app.name;
            if address.is_loopback() || app == UNATTRIBUTED {
                continue;
            }
            let number = if *port < FIRST_RANDOM_PORT { *port } else { ANY_PORT };
            let known = ports.known.get(app);
            if known.is_some_and(|known| known.contains(&number) || known.len() >= MOST_PORTS) {
                continue;
            }
            ports.known.entry(app.clone()).or_default().insert(number);
            if !learning {
                self.changed = true;
                alerts.push(Alert { app: app.clone(), path: owner.path.clone(), kind: Kind::NewPort(*port) });
            }
        }
        if learning {
            ports.learning -= seconds.max(0.0);
            // Only stored when complete, so that quitting early starts again.
            self.changed |= ports.learning <= 0.0;
        }
    }

    /// Continuous direct traffic is reported once, and again after the app used the
    /// VPN in between or after a long time.
    fn outside_vpn(&mut self, reading: &Reading, rules: &Rules, alerts: &mut Vec<Alert>) {
        if rules.vpn_apps.is_empty() {
            return;
        }
        let mut direct = BTreeMap::new();
        for usage in &reading.apps {
            let app = &usage.owner.app.name;
            if usage.traffic.is_zero() || !rules.vpn_apps.contains(app) {
                continue;
            }
            let internet = usage.remote.is_some_and(|remote| !geo::is_local(remote.address));
            match usage.route {
                Some(Route::Vpn) => {
                    if let Some(outside) = self.outside.get_mut(app) {
                        outside.returned = true;
                    }
                }
                Some(route) if internet => {
                    direct.insert(app, (route, &usage.owner.path));
                }
                _ => {}
            }
        }
        let now = self.elapsed;
        for (app, (route, path)) in direct {
            let before = self.outside.get(app).copied();
            let is_news = before.is_none_or(|before| {
                let long_ago = now - before.reported >= QUIET as f64 * 60.0;
                now - before.last >= CALM && (before.returned || long_ago)
            });
            let outside = match before {
                Some(before) if !is_news => Outside { last: now, ..before },
                _ => Outside { last: now, reported: now, returned: false },
            };
            self.outside.insert(app.clone(), outside);
            if is_news {
                alerts.push(Alert { app: app.clone(), path: path.clone(), kind: Kind::OutsideVpn(route) });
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
        let ports = self.ports.as_ref().filter(|ports| ports.learning <= 0.0);
        let nothing = self.learning_since.is_none() && rules.app_limits.is_empty() && ports.is_none();
        if nothing && self.travels.is_none() && (!rules.behavior || self.behavior.is_empty()) {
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
            for id in &self.names[app] {
                add("executable", &format!("{id:016x} {app}"));
            }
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
        if let Some(ports) = ports {
            add("ports", "learned");
            for (app, known) in &ports.known {
                known.iter().for_each(|port| add("port", &format!("{port} {app}")));
            }
        }
        if let Some(travels) = &self.travels {
            add("countries", "learned");
            for (app, Travels { known, days, last, .. }) in travels {
                let codes: Vec<_> = known.iter().map(|country| country.code()).collect();
                let codes = if codes.is_empty() { "-".to_owned() } else { codes.join(",") };
                add("country", &format!("{days} {last} {codes} {app}"));
            }
        }
        if rules.behavior {
            self.behavior.write(add);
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
                    this.remember(value, None);
                }
                "executable" => {
                    if let Some((id, app)) = value.split_once(' ')
                        && let Ok(id) = u64::from_str_radix(id, 16)
                        && this.names.contains_key(app)
                    {
                        this.remember(app, Some(id));
                    }
                }
                "behavior" => this.behavior.read(value),
                "day" => this.day.date = Date::read(value).unwrap_or_default(),
                "used"
                    if let Some((bytes, app)) = value.split_once(' ')
                        && let Ok(bytes) = bytes.parse() =>
                {
                    this.day.used.insert(app.to_owned(), bytes);
                }
                "reported" => {
                    this.day.reported.insert(value.to_owned());
                }
                "ports" => {
                    this.ports.get_or_insert_default();
                }
                "port"
                    if let Some((port, app)) = value.split_once(' ')
                        && let Ok(port) = port.parse() =>
                {
                    let ports = this.ports.get_or_insert_default();
                    ports.known.entry(app.to_owned()).or_default().insert(port);
                }
                "countries" => {
                    this.travels.get_or_insert_default();
                }
                "country" => {
                    if let Some((app, travel)) = Travels::read(value) {
                        this.travels.get_or_insert_default().insert(app, travel);
                    }
                }
                _ => {}
            }
        }
        this.changed = false;
        this
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Owner, Protocol, Quality, Remote, Usage};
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
        alerts.iter().map(|alert| (alert.app.as_str(), alert.kind.clone())).collect()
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
    fn the_same_name_can_belong_to_another_program() {
        let rules = Rules { new_apps: true, ..Rules::default() };
        let mut watcher = Watcher::read("learning_since = 0\nknown = Some App\n");
        let see = |watcher: &mut Watcher, path: &str| {
            let mut data = reading(&[("Some App", PUBLIC, 1, 0)]);
            Arc::make_mut(&mut data.apps[0].owner).path = path.into();
            watcher.record(&data, 1.0, &rules, at(5, 0))
        };
        // Upgrade from name-only data, then intermittent missing paths.
        assert!(see(&mut watcher, "/home/alex/app").is_empty());
        assert!(see(&mut watcher, "").is_empty());
        assert_eq!(
            see(&mut watcher, "/tmp/app"),
            [Alert { app: "Some App".into(), path: "/tmp/app".into(), kind: Kind::NewApp }]
        );
        let file = watcher.write(&rules).unwrap();
        assert!(!file.contains("/home") && !file.contains("/tmp"));
        let mut watcher = Watcher::read(&file);
        assert!(see(&mut watcher, "/tmp/app").is_empty());
        assert!(see(&mut watcher, "/home/alex/app").is_empty());
        assert!(!watcher.take_changed());
        assert_eq!(see(&mut watcher, "/opt/app").len(), 1);
        watcher.follow(&Rules::default(), at(5, 0));
        assert!(watcher.names.is_empty());
    }

    #[test]
    fn behavior_is_opt_in_and_forgets_profiles_when_turned_off() {
        let rules = Rules { behavior: true, ..Rules::default() };
        let off = Rules::default();
        assert!(rules.any() && !off.any());
        let mut watcher = Watcher::default();
        let data = reading(&[("app", PUBLIC, 0, NOTEWORTHY)]);
        watcher.record(&data, 60.0, &off, at(1, 0));
        assert!(watcher.write(&off).is_none());
        watcher.follow(&rules, at(1, 0));
        let mut skipped = reading(&[
            ("app", HOME, 0, NOTEWORTHY),
            (UNATTRIBUTED, PUBLIC, 0, NOTEWORTHY),
            ("app", PUBLIC, 0, 0),
            ("app", PUBLIC, 0, NOTEWORTHY),
        ]);
        skipped.apps[3].remote = None;
        watcher.record(&skipped, 60.0, &rules, at(1, 0));
        assert!(watcher.write(&rules).is_none());
        watcher.record(&data, 60.0, &rules, at(1, 0));
        assert!(watcher.take_changed());
        let mut again = Watcher::read(&watcher.write(&rules).unwrap());
        again.follow(&off, at(1, 1));
        assert!(again.take_changed() && again.write(&rules).is_none());
    }

    #[test]
    fn uploads_are_compared_with_previous_active_minutes() {
        let rules = Rules { behavior: true, ..Rules::default() };
        let mut watcher = Watcher::default();
        let go = |watcher: &mut Watcher, now, seconds, rx, tx| {
            let data = reading(&[("sync", PUBLIC, rx, tx), ("sync", HOME, 0, 90_000_000)]);
            watcher.record(&data, seconds, &rules, now)
        };
        for day in [1, 2, 3] {
            for _ in 0..3 {
                assert!(go(&mut watcher, at(day, 9), 60.0, 0, 3_000_000).is_empty());
            }
        }
        let mut watcher = Watcher::read(&watcher.write(&rules).unwrap());
        let now = at(4, 9);
        // Above the absolute minimum, but still within this app's normal range.
        assert!(go(&mut watcher, now, 60.0, 0, 12_000_000).is_empty());
        assert!(go(&mut watcher, now, 60.0, 20_000_000, 20_000_000).is_empty());
        assert!(go(&mut watcher, now, 90.0, 0, 90_000_000).is_empty());
        assert!(go(&mut watcher, now, 30.0, 0, 9_000_000).is_empty());
        let unusual = [("sync", Kind::UnusualUpload { sent: 18_000_000, usual: 3_000_000 })];
        assert_eq!(found(&go(&mut watcher, now, 30.0, 0, 9_000_000)), unusual);
        let mut watcher = Watcher::read(&watcher.write(&rules).unwrap());
        assert!(go(&mut watcher, now, 60.0, 0, 18_000_000).is_empty());
        assert_eq!(found(&go(&mut watcher, at(4, 10), 60.0, 0, 18_000_000)), unusual);
    }

    #[test]
    fn hours_and_networks_are_learned_on_distinct_active_days() {
        let rules = Rules { behavior: true, ..Rules::default() };
        let mut watcher = Watcher::default();
        let go = |watcher: &mut Watcher, now, address, bytes| {
            let mut data = reading(&[("App Name", address, bytes, 0)]);
            data.sites.push((address.into(), "private.example".into()));
            watcher.record(&data, 1.0, &rules, now)
        };
        for day in [1, 1, 3, 2, 6] {
            assert!(go(&mut watcher, at(day, 23), PUBLIC, NOTEWORTHY).is_empty());
        }
        let file = watcher.write(&rules).unwrap();
        assert!(file.contains("n13335"));
        for private in ["App Name", "1.1.1.1", "private.example", "Cloudflare"] {
            assert!(!file.contains(private));
        }
        let mut watcher = Watcher::read(&file);
        assert!(go(&mut watcher, at(7, 0), PUBLIC, NOTEWORTHY).is_empty());
        assert!(go(&mut watcher, at(7, 11), PUBLIC, 1).is_empty());
        assert_eq!(
            found(&go(&mut watcher, at(7, 11), PUBLIC, NOTEWORTHY)),
            [("App Name", Kind::UnusualHour(11))]
        );
        let other = [8, 8, 8, 8];
        let network = geo::place(other.into()).network.unwrap();
        assert!(go(&mut watcher, at(7, 13), other, 5_000).is_empty());
        assert_eq!(
            found(&go(&mut watcher, at(7, 13), other, 5_000)),
            [("App Name", Kind::NewNetwork(network))]
        );
        let mut watcher = Watcher::read(&watcher.write(&rules).unwrap());
        assert!(go(&mut watcher, at(7, 18), other, NOTEWORTHY).is_empty());
        assert!(go(&mut watcher, at(8, 11), other, NOTEWORTHY).is_empty());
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
        assert_eq!(minutes, [(10, "sync".into(), upload.clone()), (70, "sync".into(), upload)]);
    }

    #[test]
    fn transfer_rules_count_only_the_chosen_apps_and_forget_samples_when_changed() {
        let mut watcher = Watcher::default();
        let mut rules = Rules::default();
        let rule = Transfer { bytes: 10, ..Transfer::default() };
        rules.transfers.insert("Mail".into(), rule);
        assert!(rules.any());
        let data = reading(&[("Mail", HOME, 0, 60), ("Mail", PUBLIC, 20, 5), ("Other", PUBLIC, 0, 20)]);
        let now = at(1, 0);
        assert!(watcher.record(&data, 1., &rules, now).is_empty());
        watcher.follow(&rules, now);
        let data = reading(&[("Mail", PUBLIC, 0, 3), ("Mail", PUBLIC, 0, 3)]);
        assert_eq!(found(&watcher.record(&data, 1., &rules, now)), [("Mail", Kind::Transfer(rule))]);
        assert_eq!(watcher.write(&rules), None);
        rules.transfers.insert("Mail".into(), Transfer { minutes: 1, ..rule });
        watcher.follow(&rules, now);
        assert!(watcher.record(&data, 1., &rules, now).is_empty());
        watcher.follow(&Rules::default(), now);
        assert!(watcher.transfers.is_empty());
        watcher.follow(&rules, now);
        assert!(watcher.record(&data, 1., &rules, now).is_empty());
    }

    #[test]
    fn heavy_use_counts_the_last_hour() {
        let rules = Rules { heavy_use: Some(1_000), ..Rules::default() };
        let mut watcher = Watcher::default();
        let mut use_bytes = |bytes, minutes: f64| {
            let alerts =
                watcher.record(&reading(&[("app", PUBLIC, bytes, 0)]), minutes * 60.0, &rules, at(1, 0));
            alerts.first().map(|alert| alert.kind.clone())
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

    fn listening(ports: &[(&str, [u8; 4], u16)]) -> Reading {
        let listener = |(name, address, port): &(&str, [u8; 4], u16)| Listener {
            owner: Arc::new(Owner::from(*name)),
            address: (*address).into(),
            port: *port,
        };
        Reading { listeners: ports.iter().map(listener).collect(), ..Reading::default() }
    }

    #[test]
    fn wider_ports_ignore_first_observations_and_duplicate_listeners() {
        let rules = Rules { behavior: true, ..Rules::default() };
        let mut watcher = Watcher::default();
        let all = [0, 0, 0, 0];
        let first = listening(&[("db", HOME, 5432), ("web", HOME, 80), ("web", all, 80), ("x", HOME, 50000)]);
        assert!(watcher.record(&first, 30.0, &rules, at(1, 0)).is_empty());
        let mut watcher = Watcher::read(&watcher.write(&rules).unwrap());
        let wider = listening(&[("db", all, 5432), ("web", all, 80), ("x", all, 50000)]);
        assert_eq!(found(&watcher.record(&wider, 1.0, &rules, at(1, 0))), [("db", Kind::WiderPort(5432))]);
        assert!(watcher.record(&wider, 1.0, &rules, at(1, 0)).is_empty());
        let rules = Rules { new_ports: true, ..rules };
        let mut watcher = Watcher::default();
        watcher.follow(&rules, at(1, 0));
        let local = listening(&[("db", [127, 0, 0, 1], 5432)]);
        watcher.record(&local, 30.0, &rules, at(1, 0));
        let exposed = listening(&[("db", all, 5432)]);
        assert_eq!(found(&watcher.record(&exposed, 1.0, &rules, at(1, 0))), [("db", Kind::NewPort(5432))]);
    }

    #[test]
    fn new_ports_are_reported_once() {
        const ALL: [u8; 4] = [0, 0, 0, 0];
        const SELF: [u8; 4] = [127, 0, 0, 1];
        let rules = Rules { new_ports: true, ..Rules::default() };
        let mut watcher = Watcher::default();
        watcher.follow(&rules, at(1, 0));
        let see = |watcher: &mut Watcher, ports: &[_], seconds| {
            found(&watcher.record(&listening(ports), seconds, &rules, at(1, 0)))
                .into_iter()
                .map(|(app, kind)| (app.to_owned(), kind))
                .collect::<Vec<_>>()
        };
        // What is open at the start is known, also when it shows up a little later.
        assert!(see(&mut watcher, &[("sshd", ALL, 22)], 10.0).is_empty());
        assert!(!watcher.take_changed() && watcher.write(&rules).is_none());
        assert!(see(&mut watcher, &[("cast", ALL, 50_000)], 20.0).is_empty());
        assert!(watcher.take_changed());
        let now = [("sshd", ALL, 22), ("node", ALL, 3000), ("db", SELF, 5432), ("cast", ALL, 60_000)];
        assert_eq!(see(&mut watcher, &now, 1.0), [("node".to_owned(), Kind::NewPort(3000))]);
        // A restart changes nothing.
        let mut watcher = Watcher::read(&watcher.write(&rules).unwrap());
        assert!(see(&mut watcher, &now, 1.0).is_empty());
        let next = [("db", HOME, 5432), ("node", ALL, 40_000), ("node", ALL, 40_001)];
        let news = [("db".to_owned(), Kind::NewPort(5432)), ("node".to_owned(), Kind::NewPort(40_000))];
        assert_eq!(see(&mut watcher, &next, 1.0), news);
        watcher.follow(&Rules::default(), at(1, 0));
        assert!(watcher.take_changed() && watcher.write(&Rules::default()).is_none());
    }

    #[test]
    fn a_new_country_is_reported_after_three_days_of_use() {
        const US: [u8; 4] = [8, 8, 8, 8];
        const TR: [u8; 4] = [193, 140, 0, 1];
        let rules = Rules { new_countries: true, ..Rules::default() };
        let mut watcher = Watcher::default();
        watcher.follow(&rules, at(1, 0));
        let go = |watcher: &mut Watcher, day, address, bytes| {
            let alerts =
                watcher.record(&reading(&[("Mail App", address, bytes, 0)]), 1.0, &rules, at(day, 0));
            alerts.into_iter().map(|alert| (alert.app, alert.kind)).collect::<Vec<_>>()
        };
        let country = |code| Kind::NewCountry(Country::by_code(code).unwrap());
        for day in [1, 2, 9] {
            assert!(go(&mut watcher, day, US, 90_000).is_empty());
            assert!(go(&mut watcher, day, HOME, 90_000).is_empty());
        }
        // A restart changes nothing.
        assert!(watcher.take_changed());
        let mut watcher = Watcher::read(&watcher.write(&rules).unwrap());
        watcher.follow(&rules, at(10, 0));
        assert!(go(&mut watcher, 10, US, 90_000).is_empty());
        assert!(go(&mut watcher, 10, TR, 6_000).is_empty()); // Too little to matter.
        assert_eq!(go(&mut watcher, 10, TR, 6_000), [("Mail App".to_owned(), country(*b"TR"))]);
        assert!(go(&mut watcher, 10, TR, 90_000).is_empty());
        // An app that talks to everybody has no new countries.
        let travels = watcher.travels.as_mut().unwrap().get_mut("Mail App").unwrap();
        travels.known =
            Country::all().filter(|country| country.code() != "TR").take(MOST_COUNTRIES).collect();
        assert!(go(&mut watcher, 10, TR, 90_000).is_empty());
        watcher.follow(&Rules::default(), at(10, 0));
        assert!(watcher.write(&Rules::default()).is_none());
    }

    #[test]
    fn a_call_with_trouble_is_reported_once_in_a_while() {
        let rules = Rules { calls: true, ..Rules::default() };
        let (mut watcher, mut model) = (Watcher::default(), Model::default());
        let mut go = |seconds: u32, latency, uploaded, rules: &Rules| {
            let mut alerts = Vec::new();
            for _ in 0..seconds {
                let mut reading = reading(&[("Teams", PUBLIC, 9_000, 9_000), ("sync", PUBLIC, 0, uploaded)]);
                let remote = Remote { address: PUBLIC.into(), port: 3479, protocol: Protocol::Udp };
                reading.apps[0].remote = Some(remote);
                reading.apps[1].quality = Quality::new(latency, 0.0, 0, reading.apps[1].traffic);
                reading.total = Traffic { rx: 9_000, tx: 9_000 + uploaded };
                assert!(watcher.record(&reading, 1.0, rules, at(1, 0)).is_empty());
                model.apply(reading, 1.0);
                alerts.extend(watcher.call(&model, 1.0, rules));
            }
            alerts
        };
        assert!(go(20, 0.02, 1_000, &rules).is_empty());
        let alerts = go(60, 0.3, 900_000, &rules);
        let [Alert { app, kind: Kind::Call(Finding::Full { upload: true, app: Some(cause), .. }), .. }] =
            alerts.as_slice()
        else {
            panic!("{alerts:?}")
        };
        assert_eq!((app.as_str(), cause.name.as_str()), ("Teams", "sync"));
        assert!(go(500, 0.3, 900_000, &rules).is_empty());
        assert_eq!(go(100, 0.3, 900_000, &rules).len(), 1);
        assert!(go(900, 0.3, 900_000, &Rules::default()).is_empty());
    }

    #[test]
    fn leaving_the_vpn_is_reported() {
        let rules = Rules { vpn_apps: ["mail".to_owned()].into(), ..Rules::default() };
        let mut watcher = Watcher::default();
        let mut go = |address, route, seconds| {
            let mut reading = reading(&[("mail", address, 1, 1), ("game", PUBLIC, 1, 1)]);
            reading.apps[0].route = route;
            reading.apps[1].route = Some(Route::WiFi);
            let alerts = watcher.record(&reading, seconds, &rules, at(1, 0));
            alerts.into_iter().map(|alert| (alert.app, alert.kind)).collect::<Vec<_>>()
        };
        let left = |route| [("mail".to_owned(), Kind::OutsideVpn(route))];
        let (vpn, direct) = (Some(Route::Vpn), Some(Route::WiFi));
        assert!(go(PUBLIC, vpn, 1.0).is_empty());
        assert!(go(HOME, direct, 1.0).is_empty()); // The printer at home.
        assert!(go(PUBLIC, None, 1.0).is_empty()); // Not clear, so no alarm.
        assert_eq!(go(PUBLIC, direct, 1.0), left(Route::WiFi));
        assert!(go(PUBLIC, direct, 1.0).is_empty());
        // Going back and forth is one event.
        assert!(go(PUBLIC, vpn, 10.0).is_empty() && go(PUBLIC, direct, 10.0).is_empty());
        assert!(go(PUBLIC, vpn, 400.0).is_empty());
        assert_eq!(go(PUBLIC, Some(Route::Cable), 1.0), left(Route::Cable));
        // Without the VPN in between it takes an hour.
        assert!(go(PUBLIC, direct, 600.0).is_empty());
        assert_eq!(go(PUBLIC, direct, 3600.0), left(Route::WiFi));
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
