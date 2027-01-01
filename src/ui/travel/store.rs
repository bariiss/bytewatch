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
const LIMIT: usize = 2048;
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
    limited: bool,
}

impl Bucket {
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
                self.limited = true;
                // Drop a whole older minute, never repeatedly churn a full minute.
                let Some(&(oldest, _)) = self.rows.keys().next() else { continue };
                if oldest >= minute {
                    continue;
                }
                while self.rows.keys().next().is_some_and(|k| k.0 == oldest) {
                    self.rows.pop_first();
                }
            }
            self.rows.entry(key).or_default().add(usage.traffic, usage.quality);
        }
    }

    fn encode(&self) -> String {
        let mut text = format!("{HEADER}\t{}\n", self.limited);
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
        if header != HEADER || !text.ends_with('\n') {
            return None;
        }
        let mut bucket = Self { limited: limited.parse().ok()?, ..Self::default() };
        for line in lines {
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

    pub(super) fn query(&self, from: i64, to: i64, app: Option<&str>) -> Snapshot {
        let mut sums = BTreeMap::<Key, Amount>::new();
        let mut result = Snapshot::default();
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
            for ((minute, key), amount) in &bucket.rows {
                result.minutes |= 1 << minute;
                let time = at + i64::from(*minute) * 60;
                if app.is_some_and(|name| name != key.0) || time < from || time >= to {
                    continue;
                }
                sums.entry(key.clone()).or_default().add(amount.traffic, amount.quality);
            }
        }
        result.rows = sums
            .into_iter()
            .map(|((app, remote, route), Amount { traffic, quality })| Row {
                app,
                remote,
                route,
                traffic,
                quality,
            })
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
    fn travel_large_hours_remain_bounded_and_keep_the_newest_minute() {
        let mut bucket = Bucket::default();
        let apps = (0..=LIMIT).map(|i| sample(&"x".repeat(96), i as u16)).collect();
        bucket.record(&Reading { apps, complete: true, ..Reading::default() }, 5);
        assert!(bucket.limited);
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
