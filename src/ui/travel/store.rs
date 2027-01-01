//! One private file per local hour. Only the active hour is resident. Reading
//! older hours is an explicit report action, never part of painting a frame.

use super::Row;
use crate::model::{Protocol, Quality, Reading, Remote, Route, Traffic};
use crate::quota::{Date, Moment};
use crate::settings::{Folder, replace_private};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::{self, Read};
use std::path::Path;
use std::{fs, net::SocketAddr};

const HEADER: &str = "Bytewatch travel 1";
const COMPACT_HEADER: &str = "Bytewatch travel 2";
const LIMIT: usize = 2048;
// Up to 512 named minute summaries plus one unassigned remainder per minute.
const SUMMARY_LIMIT: usize = 512;
const MAX_FILE: u64 = 768 * 1024;

type Key = (String, Option<Remote>, Option<Route>);
pub(super) type Hour = (Date, u32);

pub(super) fn start((date, hour): Hour) -> i64 {
    Moment { date, seconds: hour * 3600 }.number()
}

fn file((date, hour): Hour) -> String {
    format!("travel-{date}-{hour:02}.tsv")
}

fn parse_file(name: &str) -> Option<Hour> {
    let (date, h) = name.strip_prefix("travel-")?.strip_suffix(".tsv")?.rsplit_once('-')?;
    let hour = (Date::read(date)?, h.parse().ok()?);
    (hour.1 < 24 && file(hour) == name).then_some(hour)
}

fn valid(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 96
        && !name.contains(['/', '\\'])
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

#[derive(Default, Debug)]
struct Amount {
    traffic: Traffic,
    quality: Quality,
}

impl Amount {
    fn add(&mut self, traffic: Traffic, quality: Quality) {
        self.traffic.rx = self.traffic.rx.saturating_add(traffic.rx).min(u64::MAX - self.traffic.tx);
        self.traffic.tx = self.traffic.tx.saturating_add(traffic.tx).min(u64::MAX - self.traffic.rx);
        // Bound counters even for an edited file. Quality stores weighted sums.
        if let Some(q) = quality.numbers().and_then(Quality::from_numbers) {
            self.quality += q;
        }
    }
}

#[derive(Debug, Default)]
struct Bucket {
    rows: BTreeMap<(u32, Key), Amount>,
    summaries: BTreeMap<(u32, Option<String>), Traffic>,
    limited: bool,
}

/// Strip app names, ports and quality before passing a single hour to History.
/// Compacted minutes still count towards total bytes and missing coverage.
pub(in crate::ui) struct OverviewHour {
    pub date: Date,
    pub limited: bool,
    pub vpn_minutes: u32,
    pub rows: Vec<(Option<std::net::IpAddr>, Option<Route>, Traffic)>,
}

impl Bucket {
    fn overview(&self, hour: Hour, through: i64) -> OverviewHour {
        let mut rows = Vec::with_capacity(self.rows.len() + self.summaries.len());
        let mut vpn = 0_u64;
        // The clock may have moved back since this hour was recorded.
        let last_minute = (through - start(hour)) / 60;
        for ((minute, (_, peer, route)), amount) in &self.rows {
            if i64::from(*minute) > last_minute {
                break;
            }
            if *route == Some(Route::Vpn) && *minute < 60 && !amount.traffic.is_zero() {
                vpn |= 1_u64 << *minute;
            }
            rows.push((peer.map(|r| r.address), *route, amount.traffic));
        }
        let mut limited = self.limited;
        for ((minute, _), &traffic) in &self.summaries {
            if i64::from(*minute) > last_minute {
                break;
            }
            limited = true;
            rows.push((None, None, traffic));
        }
        OverviewHour { date: hour.0, vpn_minutes: vpn.count_ones(), limited, rows }
    }

    fn summarize(&mut self, minute: u32, app: String, traffic: Traffic) {
        let mut key = (minute, Some(app));
        if self.summaries.len() >= SUMMARY_LIMIT && !self.summaries.contains_key(&key) {
            key.1 = None;
        }
        let total = self.summaries.entry(key).or_default();
        total.rx = total.rx.saturating_add(traffic.rx).min(u64::MAX - total.tx);
        total.tx = total.tx.saturating_add(traffic.tx).min(u64::MAX - total.rx);
    }

    fn record(&mut self, reading: &Reading, minute: u32) {
        self.limited |= !reading.complete;
        for usage in reading.apps.iter().filter(|u| !u.traffic.is_zero()) {
            let app = &usage.owner.app.name;
            if !valid(app) {
                self.limited = true;
                continue;
            }
            let key = (minute, (app.clone(), usage.remote, usage.route));
            if self.rows.len() >= LIMIT && !self.rows.contains_key(&key) {
                // Compact a whole older minute. A single busy minute can
                // also overflow, in which case only compact new keys.
                let Some(&(oldest, _)) = self.rows.keys().next() else { continue };
                if oldest >= minute {
                    self.summarize(minute, app.clone(), usage.traffic);
                    continue;
                }
                while self.rows.keys().next().is_some_and(|k| k.0 == oldest) {
                    if let Some(((_, (name, _, _)), amount)) = self.rows.pop_first() {
                        self.summarize(oldest, name, amount.traffic);
                    }
                }
            }
            self.rows.entry(key).or_default().add(usage.traffic, usage.quality);
        }
    }

    fn encode(&self) -> String {
        let header = if self.summaries.is_empty() { HEADER } else { COMPACT_HEADER };
        let mut text = format!("{header}\t{}\n", self.limited);
        for ((minute, app), traffic) in &self.summaries {
            let name = app.as_deref().unwrap_or_default();
            let _ = writeln!(text, "s{minute}\t{name}\t{}\t{}", traffic.rx, traffic.tx);
        }
        for ((minute, (app, remote, route)), amount) in &self.rows {
            let peer = remote.map_or_else(|| "-".into(), |r| r.to_string());
            let path = match route {
                None => "-",
                Some(Route::Vpn) => "vpn",
                Some(Route::WiFi) => "wifi",
                Some(Route::Cable) => "cable",
                Some(Route::Mobile) => "mobile",
            };
            let Traffic { rx, tx } = amount.traffic;
            let [w, l, v, s, r] = amount.quality.numbers().unwrap_or_default();
            let _ = writeln!(
                text,
                "{minute}\t{app}\t{peer}\t{path}\t{rx}\t{tx}\t{w:e}\t{l:e}\t{v:e}\t{s:e}\t{r:e}"
            );
        }
        text
    }

    fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let (header, limited) = lines.next()?.split_once('\t')?;
        if !matches!(header, HEADER | COMPACT_HEADER) || !text.ends_with('\n') {
            return None;
        }
        let mut bucket = Self { limited: limited.parse().ok()?, ..Self::default() };
        let mut named = 0;
        for line in lines {
            if let Some(summary) = line.strip_prefix('s') {
                let mut parts = summary.split('\t');
                let minute: u32 = parts.next()?.parse().ok()?;
                let name = parts.next()?;
                let traffic = Traffic { rx: parts.next()?.parse().ok()?, tx: parts.next()?.parse().ok()? };
                let app = if name.is_empty() {
                    None
                } else {
                    named += 1;
                    if named > SUMMARY_LIMIT || !valid(name) {
                        return None;
                    }
                    Some(name.to_owned())
                };
                if header != COMPACT_HEADER
                    || minute >= 60
                    || parts.next().is_some()
                    || traffic.is_zero()
                    || traffic.rx.checked_add(traffic.tx).is_none()
                    || bucket.summaries.insert((minute, app), traffic).is_some()
                {
                    return None;
                }
                continue;
            }
            let mut parts = line.split('\t');
            let minute: u32 = parts.next()?.parse().ok()?;
            let app = parts.next()?;
            if minute >= 60 || !valid(app) || bucket.rows.len() >= LIMIT {
                return None;
            }
            let remote = match parts.next()? {
                "-" => None,
                peer => {
                    let (socket, proto) = peer.rsplit_once(' ')?;
                    let socket: SocketAddr = socket.parse().ok()?;
                    let protocol = match proto {
                        "TCP" => Protocol::Tcp,
                        "UDP" => Protocol::Udp,
                        _ => return None,
                    };
                    Some(Remote { address: socket.ip(), port: socket.port(), protocol })
                }
            };
            let route = match parts.next()? {
                "-" => None,
                "vpn" => Some(Route::Vpn),
                "wifi" => Some(Route::WiFi),
                "cable" => Some(Route::Cable),
                "mobile" => Some(Route::Mobile),
                _ => return None,
            };
            let traffic = Traffic { rx: parts.next()?.parse().ok()?, tx: parts.next()?.parse().ok()? };
            let mut numbers = [0.; 5];
            for number in &mut numbers {
                *number = parts.next()?.parse().ok()?;
            }
            let quality = Quality::from_numbers(numbers)?;
            let key = (minute, (app.to_owned(), remote, route));
            if parts.next().is_some()
                || traffic.is_zero()
                || bucket.rows.insert(key, Amount { traffic, quality }).is_some()
            {
                return None;
            }
        }
        Some(bucket)
    }

    fn read(dir: &Path, hour: Hour) -> io::Result<Self> {
        let path = dir.join(file(hour));
        let meta = path.symlink_metadata()?;
        if !meta.is_file() || meta.len() > MAX_FILE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut text = String::new();
        fs::File::open(path)?.take(MAX_FILE + 1).read_to_string(&mut text)?;
        if text.len() as u64 > MAX_FILE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Self::decode(&text).ok_or(io::ErrorKind::InvalidData.into())
    }
}

#[derive(Default)]
pub(in crate::ui) struct Store {
    folder: Folder,
    days: u8,
    today: Date,
    pub(super) hours: BTreeSet<Hour>,
    current: Option<Hour>,
    active: Bucket,
    dirty: bool,
    last_save: Option<u32>,
    pub(super) error: bool,
}

impl Store {
    /// Copy only the active hour on the UI thread. The caller consumes this
    /// iterator off-thread, with at most one saved hour in memory at a time.
    pub(in crate::ui) fn overview_hours(
        &self,
        from: i64,
        through: i64,
    ) -> impl Iterator<Item = Option<OverviewHour>> + use<> {
        let hours: Vec<_> =
            self.hours.iter().copied().filter(|&h| (from..=through).contains(&start(h))).collect();
        let folder = self.folder.clone();
        let current = self.current;
        let mut active = current.filter(|h| hours.contains(h)).map(|h| self.active.overview(h, through));
        hours.into_iter().map(move |hour| {
            if current == Some(hour) {
                return active.take();
            }
            Some(Bucket::read(folder.0.as_ref()?, hour).ok()?.overview(hour, through))
        })
    }

    pub(super) fn days_enabled(&self) -> bool {
        self.days > 0
    }

    pub(super) fn configure(&mut self, folder: &Folder, days: u8, date: Date) {
        if self.days == days && self.today == date {
            return;
        }
        self.days = days;
        self.today = date;
        self.folder = folder.clone();
        self.prune(days);
    }

    pub(super) fn clear(&mut self) {
        self.error = false;
        self.prune(0);
    }

    fn prune(&mut self, days: u8) {
        let midnight = start((self.today, 0));
        let keep = |(day, _): Hour| (0..i64::from(days) * 86400).contains(&(midnight - start((day, 0))));
        self.hours.retain(|&hour| keep(hour));
        if self.current.is_some_and(|hour| !keep(hour)) {
            self.active = Bucket::default();
            self.current = None;
            self.dirty = false;
        }
        let Some(dir) = self.folder.0.as_ref() else { return };
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                self.error |= e.kind() != io::ErrorKind::NotFound;
                return;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                self.error = true;
                continue;
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let temp = name.strip_suffix(".new");
            let Some(hour) = parse_file(temp.unwrap_or(name)) else { continue };
            if !keep(hour) || temp.is_some() {
                self.error |= fs::remove_file(entry.path()).is_err();
            } else {
                self.hours.insert(hour);
            }
        }
    }

    pub(super) fn record(&mut self, reading: &Reading, now: Moment) {
        if self.days == 0 {
            return;
        }
        if self.today != now.date {
            self.save();
            self.today = now.date;
            self.prune(self.days);
        }
        let seconds = now.seconds.min(86_399);
        let hour = (now.date, seconds / 3600);
        let minute = seconds / 60 % 60;
        if self.current != Some(hour) {
            self.save();
            self.active = if self.hours.contains(&hour)
                && let Some(dir) = &self.folder.0
            {
                let Ok(bucket) = Bucket::read(dir, hour) else {
                    self.error = true;
                    return; // Leave malformed or newer versions untouched.
                };
                bucket
            } else {
                Bucket::default()
            };
            self.current = Some(hour);
            self.last_save = None;
            self.dirty = false;
        }
        if self.last_save != Some(minute) {
            self.save();
            self.last_save = Some(minute);
        }
        if reading.apps.iter().any(|u| !u.traffic.is_zero()) {
            self.active.record(reading, minute);
            self.hours.insert(hour);
            self.dirty = true;
        }
    }

    pub(in crate::ui) fn save(&mut self) {
        let (Some(dir), Some(hour)) = (&self.folder.0, self.current) else { return };
        if self.dirty {
            let name = file(hour);
            let text = self.active.encode();
            self.dirty = text.len() as u64 > MAX_FILE
                || replace_private(dir, &name, &format!("{name}.new"), &text).is_err();
            self.error |= self.dirty;
        }
    }

    /// Load one bounded hour once, never read files on frame ticks.
    pub(super) fn replay(&self, hour: Hour, app: Option<&str>) -> Option<(Vec<(Moment, Row)>, bool)> {
        let saved;
        let bucket = if self.current == Some(hour) {
            &self.active
        } else {
            saved = Bucket::read(self.folder.0.as_ref()?, hour).ok()?;
            &saved
        };
        let mut entries = Vec::new();
        for ((minute, (name, remote, route)), amount) in bucket.rows.iter().rev() {
            if app.is_some_and(|a| a != name) {
                continue;
            }
            let at = Moment { date: hour.0, seconds: hour.1 * 3600 + minute * 60 };
            entries.push((
                at,
                Row {
                    app: Some(name.clone()),
                    summary: false,
                    remote: *remote,
                    route: *route,
                    traffic: amount.traffic,
                    quality: amount.quality,
                },
            ));
        }
        Some((entries, bucket.limited || !bucket.summaries.is_empty()))
    }

    pub(super) fn query(&self, from: i64, to: i64, app: Option<&str>) -> Snapshot {
        let mut sums = BTreeMap::<Key, Amount>::new();
        let mut result = Snapshot::default();
        let mut compact = BTreeMap::<Option<String>, Amount>::new();
        for &hour in &self.hours {
            let at = start(hour);
            if at >= to || at + 3600 <= from {
                continue;
            }
            let saved;
            let bucket = if self.current == Some(hour) {
                &self.active
            } else {
                let Some(dir) = self.folder.0.as_ref() else { continue };
                let Ok(bucket) = Bucket::read(dir, hour) else {
                    result.error = true;
                    continue;
                };
                saved = bucket;
                &saved
            };
            result.limited |= bucket.limited;
            // Navigation covers the matching app's entire hour. The selected
            // interval narrows the amounts, never the other available minutes.
            let mut include = |minute: u32, name: Option<&str>| {
                if app.is_some() && app != name {
                    if name.is_none() {
                        result.limited = true;
                    }
                    return false;
                }
                result.minutes |= 1 << minute;
                (from..to).contains(&(at + i64::from(minute) * 60))
            };
            for ((minute, name), traffic) in &bucket.summaries {
                if include(*minute, name.as_deref()) {
                    compact.entry(name.clone()).or_default().add(*traffic, Quality::default());
                }
            }
            for ((minute, key), amount) in &bucket.rows {
                if !include(*minute, Some(&key.0)) {
                    continue;
                }
                sums.entry(key.clone()).or_default().add(amount.traffic, amount.quality);
            }
        }
        result.rows = sums
            .into_iter()
            .map(|((app, remote, route), Amount { traffic, quality })| Row {
                app: Some(app),
                summary: false,
                remote,
                route,
                traffic,
                quality,
            })
            .chain(compact.into_iter().map(|(app, amount)| Row {
                app,
                summary: true,
                remote: None,
                route: None,
                traffic: amount.traffic,
                quality: Quality::default(),
            }))
            .collect();
        result.rows.sort_by_key(|row| std::cmp::Reverse(row.traffic.sum()));
        result
    }
}

#[derive(Default, Debug)]
pub(super) struct Snapshot {
    pub(super) minutes: u64,
    pub(super) rows: Vec<Row>,
    pub(super) limited: bool,
    pub(super) error: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Owner, Usage};
    use std::sync::Arc;

    fn sample(name: &str, port: u16) -> Usage {
        let traffic = Traffic { rx: 921, tx: 2_000_000 };
        Usage {
            udp_without_peer: crate::model::Traffic::default(),
            owner: Arc::new(Owner { app: name.into(), processes: vec![77777], path: "/secret/bin".into() }),
            remote: Some(Remote { address: "2001:db8::1".parse().unwrap(), port, protocol: Protocol::Tcp }),
            traffic,
            route: Some(Route::Vpn),
            quality: Quality::new(0.125, 0.03125, 42, traffic),
        }
    }

    fn at(day: u8, seconds: u32) -> Moment {
        Moment { date: Date { year: 2026, month: 12, day }, seconds }
    }

    #[test]
    fn travel_minute_round_trip_keeps_measured_metadata_only() {
        let mut first = sample("Mail", 443);
        let mut bucket = Bucket::default();
        let mut second = first.clone();
        second.route = Some(Route::Cable);
        let unknown = Usage { remote: None, quality: Quality::default(), route: None, ..first.clone() };
        let reading = Reading {
            apps: vec![first.clone(), first.clone(), second, unknown, sample("bad\tname", 80)],
            complete: true,
            sites: vec![([1, 2, 3, 4].into(), "private.test".into())],
            ..Reading::default()
        };
        bucket.record(&reading, 17);
        first.remote.as_mut().unwrap().protocol = Protocol::Udp;
        first.quality = Quality::default();
        bucket.record(&Reading { complete: true, apps: vec![first], ..Reading::default() }, 18);
        let text = bucket.encode();
        assert!(!text.contains("77777") && !text.contains("secret") && !text.contains("private.test"));
        let decoded = Bucket::decode(&text).unwrap();
        assert_eq!(decoded.encode(), text);
        assert!(decoded.limited);
        assert_eq!(decoded.rows.len(), 4);
        let tcp = &decoded.rows[&(17, ("Mail".into(), sample("Mail", 443).remote, Some(Route::Vpn)))];
        assert_eq!(tcp.traffic.rx, 1842);
        assert_eq!(tcp.quality.latency(), Some(0.125));
        assert_eq!(tcp.quality.variation(), Some(0.03125));
        assert!(tcp.quality.resent().is_some());
        assert!(Bucket::decode(&text.replace("Mail", "bad\u{202e}name")).is_none());
        assert!(Bucket::decode(&text.replace("TCP", "tcp")).is_none());
        assert!(Bucket::decode(text.trim_end()).is_none());
    }

    #[test]
    fn travel_minutes_follow_the_app_but_still_allow_switching_within_the_hour() {
        let mut store = Store::default();
        store.configure(&Folder::default(), 1, at(21, 0).date);
        let zero = at(21, 0).number();
        for minute in 0..60 {
            let mut apps = vec![sample("Browser", 443)];
            if matches!(minute, 1 | 59) {
                apps.push(sample("Mail", 443));
            }
            store.record(&Reading { apps, complete: true, ..Reading::default() }, at(21, minute * 60));
        }
        let mail = store.query(zero + 60, zero + 120, Some("Mail"));
        assert_eq!(mail.minutes, (1 << 1) | (1 << 59));
        assert_eq!(mail.rows[0].traffic.rx, 921);
        assert_eq!(store.query(zero, zero + 3600, Some("Missing")).minutes, 0);
        assert_eq!(store.query(zero, zero + 3600, None).minutes.count_ones(), 60);
    }

    #[test]
    fn travel_busy_hour_preserves_minute_totals_across_restart() {
        let mut store = Store::default();
        store.configure(&Folder::default(), 1, at(21, 0).date);
        let zero = at(21, 0).number();
        let apps = (1..=100).map(|port| sample("Browser", port)).collect();
        let reading = Reading { apps, complete: true, ..Reading::default() };
        for minute in 0..60 {
            store.record(&reading, at(21, minute * 60));
        }
        let text = store.active.encode();
        assert!(text.len() as u64 <= MAX_FILE);
        store.active = Bucket::decode(&text).unwrap();
        let snapshot = store.query(zero, zero + 3600, Some("Browser"));
        assert_eq!(snapshot.minutes.count_ones(), 60);
        assert_eq!(snapshot.rows.iter().map(|row| row.traffic.rx).sum::<u64>(), 921 * 6000);
        assert_eq!(store.query(zero, zero + 60, None).rows[0].traffic.tx, 200_000_000);
        assert_eq!(store.query(zero + 3540, zero + 3600, None).rows.len(), 100);
        assert_eq!(store.query(zero, zero + 3600, Some("Mail")).minutes, 0);
    }

    #[test]
    fn travel_overflow_cannot_invent_an_app_or_duplicate_traffic() {
        let mut store = Store::default();
        store.configure(&Folder::default(), 1, at(21, 0).date);
        let zero = at(21, 0).number();
        let count = LIMIT + SUMMARY_LIMIT + 4;
        let apps = (0..count).map(|i| sample(&format!("{i:096}"), 443)).collect();
        let reading = Reading { apps, complete: true, ..Reading::default() };
        store.record(&reading, at(21, 0));
        store.record(&reading, at(21, 0));
        let text = store.active.encode();
        assert!(text.len() as u64 <= MAX_FILE);
        assert!(text.starts_with(COMPACT_HEADER));
        let restored = Bucket::decode(&text).unwrap();
        assert_eq!(restored.summaries.len(), SUMMARY_LIMIT + 1);
        assert_eq!(restored.encode(), text);
        store.active = restored;
        let result = store.query(zero, zero + 60, None);
        assert_eq!(result.rows.iter().map(|r| r.traffic.rx).sum::<u64>(), count as u64 * 921 * 2);
        let remainder = result.rows.iter().find(|r| r.app.is_none()).unwrap();
        assert!(remainder.summary && remainder.remote.is_none());
        assert_eq!(remainder.traffic.rx, 4 * 921 * 2);
        let missing = store.query(zero, zero + 60, Some("not recorded"));
        assert!(missing.limited && missing.rows.is_empty() && missing.minutes == 0);
        assert!(Bucket::decode(&text.replace(COMPACT_HEADER, HEADER)).is_none());
        for bad in [
            "s60\tApp\t1\t0\n",
            "s1\tApp\t0\t0\n",
            "s0\t\t1\t1\ns0\t\t2\t1\n",
            "s0\t../bad\t1\t2\n",
            "s0\tApp\t18446744073709551615\t1\n",
        ] {
            assert!(Bucket::decode(&format!("{COMPACT_HEADER}\tfalse\n{bad}")).is_none());
        }
    }

    #[test]
    fn travel_large_hours_remain_bounded_and_keep_the_newest_minute() {
        let mut bucket = Bucket::default();
        let apps = (0..=LIMIT).map(|i| sample(&"x".repeat(96), i as u16)).collect();
        bucket.record(&Reading { apps, complete: true, ..Reading::default() }, 5);
        assert_eq!(bucket.summaries.len(), 1);
        assert_eq!(bucket.rows.len(), LIMIT);
        assert!(bucket.encode().len() as u64 <= MAX_FILE);
        bucket.record(&Reading { apps: vec![sample("New", 80)], ..Reading::default() }, 6);
        assert_eq!(bucket.rows.len(), 1);
        assert_eq!(bucket.rows.keys().next().unwrap().0, 6);
    }

    #[test]
    fn travel_restart_midnight_expiration_and_clear_are_private_and_independent() {
        let path = std::env::temp_dir().join(format!("bytewatch-travel-store-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let folder = Folder(Some(path.clone()));
        let summary = path.join("history.txt");
        fs::write(&summary, "untouched").unwrap();
        let mut store = Store::default();
        let (before, after) = (at(8, 86390), at(9, 2));
        let reading = Reading { apps: vec![sample("Mail", 443)], complete: true, ..Reading::default() };
        store.configure(&folder, 30, before.date);
        store.record(&reading, before);
        store.record(&reading, after);
        store.save();
        let old = path.join(file((before.date, 23)));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(old.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        let mut opened = Store::default();
        opened.configure(&folder, 7, after.date);
        assert_eq!(opened.hours.len(), 2);
        let rows = opened.query(before.number() - 50, after.number() + 58, None).rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].traffic.rx, 1842);
        opened.configure(&folder, 1, after.date);
        assert!(!old.exists());
        assert_eq!(opened.hours.len(), 1);
        let current = path.join(file((after.date, 0)));
        let temp = path.join(format!("{}.new", file((after.date, 0))));
        fs::write(&temp, "locked").unwrap();
        let previous = fs::read(&current).unwrap();
        opened.record(&reading, after);
        opened.save();
        assert!(opened.error);
        assert_eq!(fs::read(&current).unwrap(), previous);
        opened.clear();
        assert!(!opened.error);
        assert!(!temp.exists() && !current.exists());
        assert!(opened.hours.is_empty());
        assert_eq!(fs::read_to_string(&summary).unwrap(), "untouched");
        fs::remove_file(summary).unwrap();
        fs::remove_dir(path).unwrap();
    }

    #[test]
    fn travel_corrupt_or_oversized_files_are_never_replaced() {
        let path = std::env::temp_dir().join(format!("bytewatch-travel-invalid-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let folder = Folder(Some(path.clone()));
        let now = at(1, 3601);
        let output = path.join(file((now.date, 1)));
        for text in ["unreadable".to_owned(), "x".repeat(MAX_FILE as usize + 1)] {
            fs::write(&output, &text).unwrap();
            let mut store = Store::default();
            store.configure(&folder, 1, now.date);
            store.record(&Reading { apps: vec![sample("Mail", 443)], ..Reading::default() }, now);
            store.save();
            assert!(store.error);
            assert_eq!(fs::read_to_string(&output).unwrap(), text);
            store.configure(&folder, 0, now.date);
            assert!(!output.exists());
        }
        fs::remove_dir(path).unwrap();
    }
}
