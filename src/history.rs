//! Local usage history, only when requested. Minutes are a second, short-lived
//! view of the same readings. Only hours contribute to day and app totals.

use crate::json::quoted;
use crate::model::{Reading, Traffic, UNATTRIBUTED};
use crate::quota::{Date, Moment};
use crate::settings::{Folder, Settings};
use crate::units::PLAIN;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::{fs, path::Path};

const FILE: &str = "history.txt";
const NEW: &str = "history.txt.new";
const HEADER: &str = "Bytewatch history 1";
const OTHER: &str = "Other apps";
const MAX_APPS: usize = 64;
const MAX_NAME: usize = 96;
const MAX_FILE: u64 = 8 * 1024 * 1024;

/// Restrict names on both input paths, including a file someone edited. Only
/// the display name is considered, never parents, paths or connection metadata.
fn label(name: &str) -> &str {
    let name = name.trim();
    let address = |word: &str| {
        word.parse::<std::net::IpAddr>().is_ok()
            || word.trim_end_matches('.').rsplit_once('.').is_some_and(|(_, suffix)| {
                suffix.chars().any(char::is_alphabetic) && crate::collect::clean_name(word).is_some()
            })
    };
    if name.is_empty()
        || name.len() > MAX_NAME
        || name.contains(['/', '\\', ':'])
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        || (name.contains('.') && name.split_whitespace().any(address))
    {
        OTHER
    } else {
        name
    }
}

// A file may contain arbitrary integers. Keep even Traffic::sum representable.
fn add(to: &mut Traffic, traffic: Traffic) {
    to.rx = to.rx.saturating_add(traffic.rx).min(u64::MAX - to.tx);
    to.tx = to.tx.saturating_add(traffic.tx).min(u64::MAX - to.rx);
}

#[derive(Default, Debug)]
struct Bucket {
    total: Traffic,
    apps: BTreeMap<String, Traffic>,
}

impl Bucket {
    fn app(&mut self, name: &str, traffic: Traffic) {
        if traffic.is_zero() {
            return;
        }
        if let Some(previous) = self.apps.get_mut(name) {
            add(previous, traffic);
            return;
        }
        // Reserve two extra slots so reloading in alphabetical order cannot
        // displace a named app when either aggregate sorts before it.
        let room = MAX_APPS
            + usize::from(self.apps.contains_key(OTHER))
            + usize::from(self.apps.contains_key(UNATTRIBUTED));
        let name = if self.apps.len() >= room && name != UNATTRIBUTED { OTHER } else { name };
        add(self.apps.entry(name.to_owned()).or_default(), traffic);
    }

    fn amount(&self, app: Option<&str>) -> Traffic {
        match app {
            Some(name) => self.apps.get(name).copied().unwrap_or_default(),
            None => self.total,
        }
    }
}

/// The index is the hour or minute since local midnight.
type Series = BTreeMap<(Date, u32), Bucket>;

pub(crate) fn in_range(date: Date, days: u8, now: Moment) -> bool {
    let midnight = Moment { date, seconds: 0 };
    let today = Moment { date: now.date, seconds: 0 };
    (0..i64::from(days)).contains(&((today.number() - midnight.number()) / 86_400))
}

fn recent(date: Date, minute: u32, days: u8, now: Moment) -> bool {
    let now = Moment { seconds: now.seconds.min(86_399), ..now };
    let then = Moment { date, seconds: minute * 60 };
    in_range(date, days, now) && (0..60).contains(&(now.number() / 60 - then.number() / 60))
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Summary {
    /// Measured on physical interfaces, independently of the apps.
    pub total: Traffic,
    /// Busiest first.
    pub apps: Vec<(String, Traffic)>,
    /// Days with measurements, oldest first.
    pub daily: Vec<(Date, Traffic)>,
    /// Per-hour bytes for the heat map. A missing hour has no measurements.
    pub by_date: BTreeMap<Date, [Option<u64>; 24]>,
    /// Local hour of day, summed across the selected days.
    pub hourly: [Traffic; 24],
}

#[derive(Default, Debug)]
pub struct History {
    folder: Folder,
    days: u8,
    hours: Series,
    minutes: Series,
    last_minute: Option<i64>,
    dirty: bool,
    /// Don't overwrite a file we couldn't read.
    read_failed: bool,
    error: Option<String>,
}

#[derive(Debug)]
pub(crate) struct Comparison {
    pub totals: [Traffic; 2],
    pub hours: usize,
}

impl History {
    /// Disabled by default. Opening a local window with history off neither
    /// reads nor removes an existing file.
    pub fn load(folder: &Folder, days: u8, now: Moment) -> Self {
        let mut history = Self::open(folder, days, now);
        if let Some(error) = history.error() {
            eprintln!("bytewatch: {error}");
        }
        history.save(); // Expire old entries even before the first measurement.
        history
    }

    /// The CLI uses this read-only path, even if the GUI is currently running.
    fn open(folder: &Folder, days: u8, now: Moment) -> Self {
        let days = if matches!(days, 1 | 7 | 30) { days } else { 0 };
        let mut history = Self { folder: folder.clone(), days, ..Self::default() };
        if days != 0
            && let Some(dir) = &folder.0
        {
            match read(dir) {
                Ok((hours, minutes)) => {
                    history.hours = hours;
                    history.minutes = minutes;
                    history.prune(now);
                }
                Err(error) => {
                    history.read_failed = true;
                    history.error = Some(format!("cannot read history: {error}"));
                }
            }
        }
        history
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// An explicit switch to Off forgets the file and the in-memory summaries.
    pub fn set_days(&mut self, days: u8, now: Moment) {
        if self.days == days || !matches!(days, 0 | 1 | 7 | 30) {
            return;
        }
        if days == 0 {
            *self = Self { folder: self.folder.clone(), ..Self::default() };
            if let Some(dir) = &self.folder.0 {
                for name in [FILE, NEW] {
                    if let Err(error) = fs::remove_file(dir.join(name))
                        && error.kind() != io::ErrorKind::NotFound
                    {
                        self.error = Some(format!("cannot remove history: {error}"));
                        eprintln!("bytewatch: cannot remove history: {error}");
                    }
                }
            }
        } else if self.days == 0 {
            *self = Self::load(&self.folder, days, now);
        } else {
            self.days = days;
            self.prune(now);
            self.save();
        }
    }

    fn prune(&mut self, now: Moment) {
        let before = self.hours.len() + self.minutes.len();
        self.hours.retain(|&(date, _), _| in_range(date, self.days, now));
        self.minutes.retain(|&(date, minute), _| recent(date, minute, self.days, now));
        self.dirty |= self.hours.len() + self.minutes.len() != before;
    }

    /// Physical interface totals only. A measured zero differs from a missing day.
    pub fn day_total(&self, date: Date) -> Option<Traffic> {
        self.hours.range((date, 0)..=(date, 23)).map(|(_, hour)| hour.total).reduce(|mut sum, traffic| {
            add(&mut sum, traffic);
            sum
        })
    }

    pub fn record(&mut self, reading: &Reading, now: Moment) {
        if self.days == 0 {
            return;
        }
        // A leap second still belongs to the final minute of the same date.
        let now = Moment { seconds: now.seconds.min(86_399), ..now };
        let minute = now.number() / 60;
        let changed = self.last_minute != Some(minute);
        if changed {
            self.prune(now);
            self.last_minute = Some(minute);
        }
        let hour = self.hours.entry((now.date, now.seconds / 3600)).or_default();
        let minute = self.minutes.entry((now.date, now.seconds / 60)).or_default();
        add(&mut hour.total, reading.total);
        add(&mut minute.total, reading.total);
        let mut attributed = Traffic::default();
        for usage in reading.apps.iter().filter(|usage| !usage.traffic.is_zero()) {
            let name = label(&usage.owner.app.name);
            add(&mut attributed, usage.traffic);
            hour.app(name, usage.traffic);
            minute.app(name, usage.traffic);
        }
        if !reading.complete {
            let rest = reading.total.saturating_sub(attributed);
            hour.app(UNATTRIBUTED, rest);
            minute.app(UNATTRIBUTED, rest);
        }
        self.dirty = true;
        if changed {
            self.save();
        }
    }

    pub fn save(&mut self) {
        if !self.dirty || self.read_failed || self.days == 0 {
            return;
        }
        if let Some(dir) = &self.folder.0
            && let Err(error) = replace(dir, &self.encode())
        {
            let message = format!("cannot save history: {error}");
            if self.error.as_ref() != Some(&message) {
                eprintln!("bytewatch: {message}");
            }
            self.error = Some(message);
            return;
        }
        self.error = None;
        self.dirty = false;
    }

    pub fn summary(&self, days: u8, now: Moment) -> Summary {
        self.summarize(None, days, now)
    }

    pub fn for_app(&self, name: &str, days: u8, now: Moment) -> Summary {
        self.summarize(Some(name), days, now)
    }

    /// A measured local hour, including the app breakdown saved for that hour.
    pub(crate) fn hour(&self, date: Date, hour: u32, days: u8, now: Moment) -> Option<Summary> {
        if !in_range(date, days.min(self.days), now) {
            return None;
        }
        let bucket = self.hours.get(&(date, hour))?;
        let mut apps: Vec<_> = bucket.apps.iter().map(|(name, bytes)| (name.clone(), *bytes)).collect();
        apps.sort_by_key(|(_, bytes)| Reverse(bytes.sum()));
        Some(Summary { total: bucket.total, apps, ..Summary::default() })
    }

    /// Compare the same elapsed local hours. Today's partial hour has no
    /// equivalent in older history because we retain only the last 60 minutes.
    pub(crate) fn compare(&self, app: Option<&str>, days: u8, now: Moment) -> Option<[Traffic; 2]> {
        self.matched_hours(app, days, now).map(|comparison| comparison.totals)
    }

    pub(crate) fn matched_hours(&self, app: Option<&str>, days: u8, now: Moment) -> Option<Comparison> {
        let span = days.checked_mul(2)?;
        if days == 0 || span > self.days || now.seconds < 3600 {
            return None;
        }
        let midnight = Moment { date: now.date, seconds: 0 }.number();
        let days = usize::from(days);
        let mut periods = [Traffic::default(); 2];
        let mut paired = vec![0usize; days];
        let mut previous = vec![[None; 24]; days];
        // The map visits the older period first. Match by calendar age and
        // hour, so a missing day cannot shift the remaining pairs.
        for (&(date, hour), bucket) in &self.hours {
            let age = (midnight - Moment { date, seconds: 0 }.number()).div_euclid(86_400);
            if !(0..i64::from(span)).contains(&age) {
                continue;
            }
            let age = age as usize;
            if age >= days {
                previous[age - days][hour as usize] = Some(bucket);
            } else if (age != 0 || hour < now.seconds.min(86_399) / 3600)
                && let Some(older) = previous[age][hour as usize]
            {
                add(&mut periods[0], bucket.amount(app));
                add(&mut periods[1], older.amount(app));
                paired[age] += 1;
            }
        }
        if paired.contains(&0) {
            return None;
        }
        Some(Comparison { totals: periods, hours: paired.iter().sum() })
    }

    fn summarize(&self, app: Option<&str>, days: u8, now: Moment) -> Summary {
        let mut summary = Summary::default();
        let mut apps = BTreeMap::new();
        let mut daily = BTreeMap::new();
        for (&(date, hour), bucket) in &self.hours {
            if !in_range(date, days.min(self.days), now) {
                continue;
            }
            let traffic = bucket.amount(app);
            add(&mut summary.total, traffic);
            add(&mut summary.hourly[hour as usize], traffic);
            add(daily.entry(date).or_default(), traffic);
            summary.by_date.entry(date).or_default()[hour as usize] = Some(traffic.sum());
            if app.is_none() {
                for (name, amount) in &bucket.apps {
                    add(apps.entry(name).or_default(), *amount);
                }
            }
        }
        summary.daily = daily.into_iter().collect();
        summary.apps = apps.into_iter().map(|(name, traffic)| (name.clone(), traffic)).collect();
        summary.apps.sort_by_key(|(_, traffic)| Reverse(traffic.sum()));
        summary
    }

    pub fn recent(&self, now: Moment) -> Vec<(Moment, Traffic)> {
        self.by_minute(None, now)
    }

    pub fn recent_for_app(&self, name: &str, now: Moment) -> Vec<(Moment, Traffic)> {
        self.by_minute(Some(name), now)
    }

    fn by_minute(&self, app: Option<&str>, now: Moment) -> Vec<(Moment, Traffic)> {
        self.minutes
            .iter()
            .filter(|&(&(date, minute), _)| recent(date, minute, self.days, now))
            .map(|(&(date, minute), bucket)| (Moment { date, seconds: minute * 60 }, bucket.amount(app)))
            .collect()
    }

    fn encode(&self) -> String {
        let mut text = format!("{HEADER}\n");
        for (tag, series) in [("H", &self.hours), ("M", &self.minutes)] {
            for ((date, index), bucket) in series {
                let Traffic { rx, tx } = bucket.total;
                writeln!(text, "{tag} {date} {index} {rx} {tx}").expect("writing to String");
                for (name, Traffic { rx, tx }) in &bucket.apps {
                    writeln!(text, "{rx} {tx} {name}").expect("writing to String");
                }
            }
        }
        text
    }
}

fn decode(text: &str) -> Option<(Series, Series)> {
    let (mut hours, mut minutes) = (Series::new(), Series::new());
    let mut lines = text.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let mut current: Option<&mut Bucket> = None;
    for line in lines {
        let (first, rest) = line.split_once(' ')?;
        if matches!(first, "H" | "M") {
            let mut values = rest.split(' ');
            let date = Date::read(values.next()?)?;
            let index = values.next()?.parse().ok()?;
            let rx = values.next()?.parse().ok()?;
            let tx = values.next()?.parse().ok()?;
            let (series, limit, capacity) =
                if first == "H" { (&mut hours, 24, 30 * 24) } else { (&mut minutes, 1440, 60) };
            if values.next().is_some()
                || index >= limit
                || series.len() >= capacity
                || series.contains_key(&(date, index))
            {
                return None;
            }
            let bucket = series.entry((date, index)).or_default();
            add(&mut bucket.total, Traffic { rx, tx });
            current = Some(bucket);
        } else {
            let (tx, name) = rest.split_once(' ')?;
            let traffic = Traffic { rx: first.parse().ok()?, tx: tx.parse().ok()? };
            current.as_mut()?.app(label(name), traffic);
        }
    }
    Some((hours, minutes))
}

fn read(dir: &Path) -> io::Result<(Series, Series)> {
    let file = match fs::File::open(dir.join(FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
        result => result?,
    };
    let mut text = String::new();
    file.take(MAX_FILE + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_FILE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "history is too large"));
    }
    decode(&text).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid history"))
}

fn replace(dir: &Path, text: &str) -> io::Result<()> {
    crate::settings::replace_private(dir, FILE, NEW, text)
}

/// The destination comes from the user's save dialog. Never truncate a file
/// or follow a final symlink, even when it appeared after the dialog closed.
pub(crate) fn save_export(path: &Path, text: &str) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "expected an absolute path"));
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

const USAGE: &str = "Usage: bytewatch history [1|7|30] [--csv|--json]";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Output {
    #[default]
    Text,
    Csv,
    Json,
}

fn options(arguments: &[OsString]) -> Option<(Option<u8>, Output)> {
    let mut days = None;
    let mut output = Output::Text;
    for argument in arguments {
        match argument.to_str()? {
            n @ ("1" | "7" | "30") if days.is_none() => days = Some(n.parse().ok()?),
            "--csv" if output == Output::Text => output = Output::Csv,
            "--json" if output == Output::Text => output = Output::Json,
            _ => return None,
        }
    }
    Some((days, output))
}

/// Read the last saved snapshot without starting a collector.
pub fn run(arguments: &[OsString]) -> i32 {
    if let [arg] = arguments
        && (arg == "--help" || arg == "-h")
    {
        println!("{USAGE}\nPrint saved local usage, including today. The default is the retention period.");
        return 0;
    }
    let Some((days, output)) = options(arguments) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let host = crate::platform::host();
    let now = (host.now)();
    let retention = Settings::read(&host.folder.load(Folder::SETTINGS)).history_days;
    if retention == 0 {
        eprintln!("bytewatch: history is off. Choose 1, 7 or 30 days in the local window settings.");
        return 1;
    }
    let history = History::open(&host.folder, retention, now);
    if let Some(error) = history.error() {
        eprintln!("bytewatch: {error}");
        return 1;
    }
    let days = days.unwrap_or(retention).min(retention);
    let summary = history.summary(days, now);
    let report = match output {
        Output::Text => summary.text(days),
        Output::Csv => summary.csv(),
        Output::Json => summary.json(days),
    };
    match io::stdout().lock().write_all(report.as_bytes()) {
        Ok(()) => 0,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => 0,
        Err(error) => {
            eprintln!("bytewatch: cannot write history: {error}");
            1
        }
    }
}

impl Summary {
    /// A zero hour counts as a measurement but isn't a traffic peak. In a
    /// tie, keep the earliest local hour to match the chart's reading order.
    pub(crate) fn peak(&self) -> Option<(Date, u32, u64)> {
        self.by_date
            .iter()
            .flat_map(|(&date, hours)| {
                hours.iter().enumerate().filter_map(move |(hour, &amount)| {
                    amount.filter(|&bytes| bytes > 0).map(|bytes| (date, hour as u32, bytes))
                })
            })
            .min_by_key(|&(_, _, bytes)| Reverse(bytes))
    }

    pub(crate) fn top_apps(&self) -> impl Iterator<Item = &(String, Traffic)> {
        self.apps
            .iter()
            .filter(|(name, traffic)| !traffic.is_zero() && !matches!(name.as_str(), OTHER | UNATTRIBUTED))
    }

    fn text(&self, days: u8) -> String {
        if self.daily.is_empty() {
            return "No saved measurements in this period.\n".into();
        }
        let mut out = format!("Local usage including today (days: {days})\n");
        let row = |name: &str, traffic: Traffic| {
            let down = PLAIN.bytes(traffic.rx as f64);
            let up = PLAIN.bytes(traffic.tx as f64);
            format!("{name:<32} {down:>14} {up:>14}\n")
        };
        out.push_str(&format!("{:<32} {:>14} {:>14}\n", "", "Download", "Upload"));
        out.push_str(&row("Interfaces", self.total));
        for (date, amount) in &self.daily {
            out.push_str(&row(&date.to_string(), *amount));
        }
        out.push_str("\nBy app\n");
        for (name, amount) in &self.apps {
            out.push_str(&row(name, *amount));
        }
        out
    }

    pub(crate) fn csv(&self) -> String {
        let mut out = String::from("scope,label,download_bytes,upload_bytes\r\n");
        let mut row = |scope: &str, label: &str, Traffic { rx, tx }: Traffic| {
            // Quoting alone does not stop a spreadsheet evaluating a formula.
            let prefix = if label.starts_with(['=', '+', '-', '@']) { "'" } else { "" };
            let label = label.replace('"', "\"\"");
            out.push_str(&format!("{scope},\"{prefix}{label}\",{rx},{tx}\r\n"));
        };
        row("total", "", self.total);
        for (date, amount) in &self.daily {
            row("day", &date.to_string(), *amount);
        }
        for (hour, amount) in self.hourly.iter().enumerate() {
            row("hour", &hour.to_string(), *amount);
        }
        for (name, amount) in &self.apps {
            row("app", name, *amount);
        }
        out
    }

    pub(crate) fn json(&self, days: u8) -> String {
        // Keep byte counts as integers, including those above 2^53.
        let counts = |Traffic { rx, tx }: Traffic| format!(r#""download_bytes":{rx},"upload_bytes":{tx}"#);
        let rows = |items: Vec<String>| items.join(",");
        let daily = rows(
            self.daily
                .iter()
                .map(|(date, traffic)| format!(r#"{{"date":"{date}",{}}}"#, counts(*traffic)))
                .collect(),
        );
        let hourly = rows(
            self.hourly
                .iter()
                .enumerate()
                .map(|(hour, traffic)| format!(r#"{{"hour":{hour},{}}}"#, counts(*traffic)))
                .collect(),
        );
        let apps = rows(
            self.apps
                .iter()
                .map(|(name, traffic)| format!(r#"{{"name":{},{}}}"#, quoted(name), counts(*traffic)))
                .collect(),
        );
        let total = counts(self.total);
        format!(
            "{{\"days\":{days},\"total\":{{{total}}},\"daily\":[{daily}],\"hourly\":[{hourly}],\"apps\":[{apps}]}}\n"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AppId, Owner, Protocol, Remote, Usage};
    use std::sync::Arc;

    fn at(day: &str, minute: u32) -> Moment {
        Moment { date: Date::read(day).unwrap(), seconds: minute * 60 }
    }

    fn sample() -> Reading {
        let ip = [203, 0, 113, 42].into();
        let usage = |via: &str| Usage {
            owner: Arc::new(Owner {
                app: AppId { name: "Browser".into(), via: vec![via.into()] },
                path: "/private/Browser".into(),
                processes: vec![65432],
            }),
            traffic: Traffic { rx: 8, tx: 4 },
            remote: Some(Remote { address: ip, port: 8443, protocol: Protocol::Tcp }),
            ..Usage::default()
        };
        Reading {
            total: Traffic { rx: 20, tx: 5 },
            apps: vec![usage("Terminal"), usage("Launcher")],
            sites: vec![(ip, "secret.example".into())],
            ..Reading::default()
        }
    }

    #[test]
    fn stores_display_names_and_independent_totals() {
        let now = at("2028-03-01", 90);
        let mut history = History::load(&Folder::default(), 7, now);
        history.record(&sample(), now);
        let saved = history.encode();
        for private in ["Terminal", "Launcher", "private", "65432", "203.0.113.42", "8443", "secret.example"]
        {
            assert!(!saved.contains(private));
        }
        let report = history.summary(7, now);
        assert_eq!(report.total, sample().total);
        let browser = Traffic { rx: 16, tx: 8 };
        assert_eq!(
            report.apps,
            [("Browser".into(), browser), (UNATTRIBUTED.into(), Traffic { rx: 4, tx: 0 })]
        );
        assert_eq!(history.for_app("Browser", 7, now).hourly[1], browser);
        assert_eq!(history.recent_for_app("Browser", now), [(now, browser)]);
        for invalid in [
            "evil\nH 2028-03-01 2 3 4",
            "a\x1b[2J",
            "203.0.113.42",
            "::1",
            "secret.example",
            "a/b",
            r"C:\file",
        ] {
            assert_eq!(label(invalid), OTHER);
        }
        assert_eq!(label("Kayıt defteri"), "Kayıt defteri");
    }

    #[test]
    fn history_peak_excludes_idle_hours_and_leaders_exclude_aggregates() {
        let now = at("2028-03-01", 120);
        let mut history = History::load(&Folder::default(), 7, now);
        history.record(&Reading::default(), now);
        assert_eq!(history.summary(7, now).peak(), None);
        let mut reading = sample();
        reading.total.rx = 100;
        reading.apps.push(Usage {
            owner: Arc::new("Other apps".into()),
            traffic: Traffic { rx: 30, tx: 0 },
            ..Usage::default()
        });
        history.record(&reading, now);
        history.record(&reading, at("2028-03-01", 180));
        let summary = history.summary(7, now);
        assert_eq!(summary.peak(), Some((now.date, 2, 105)));
        assert_eq!(summary.apps.len(), 3);
        assert_eq!(summary.top_apps().map(|row| &row.0).collect::<Vec<_>>(), ["Browser"]);
    }

    #[test]
    fn history_comparisons_require_adjacent_recorded_days() {
        let now = at("2028-03-01", 150);
        let yesterday = at("2028-02-29", 90);
        let mut history = History::load(&Folder::default(), 30, now);
        for day in 17..=29 {
            history.record(&sample(), at(&format!("2028-02-{day}"), 90));
        }
        assert_eq!(history.compare(None, 1, now), None);
        assert_eq!(history.compare(None, 7, now), None);
        history.record(&sample(), at("2028-03-01", 90));
        history.record(&sample(), at("2028-03-01", 90));
        let hour = history.hour(yesterday.date, 1, 7, now).unwrap();
        assert_eq!(hour.total, sample().total);
        assert_eq!(hour.apps[0].0, "Browser");
        assert!(history.hour(yesterday.date, 1, 1, now).is_none());
        assert!(history.hour(now.date, 0, 7, now).is_none());
        assert_eq!(history.compare(None, 1, now).unwrap().map(Traffic::sum), [50, 25]);
        assert_eq!(history.compare(Some("Browser"), 7, now).unwrap().map(Traffic::sum), [8 * 24, 7 * 24]);
        history.set_days(7, now);
        assert_eq!(history.compare(None, 7, now), None);
    }

    #[test]
    fn only_matching_hours_before_the_current_hour_are_comparable() {
        let now = at("2028-03-01", 150);
        let mut history = History::load(&Folder::default(), 7, now);
        for minute in [0, 120, 180] {
            history.record(&sample(), at("2028-02-29", minute));
        }
        for minute in [90, 120] {
            history.record(&sample(), at("2028-03-01", minute));
        }
        assert_eq!(history.compare(None, 1, now), None);
        history.record(&sample(), at("2028-03-01", 1));
        assert_eq!(history.compare(None, 1, at("2028-03-01", 59)), None);
        assert_eq!(history.compare(None, 1, now).unwrap().map(Traffic::sum), [25, 25]);
        assert_eq!(history.matched_hours(None, 1, now).unwrap().hours, 1);
        let later = at("2028-03-01", 180);
        assert_eq!(history.matched_hours(None, 1, later).unwrap().hours, 2);
        assert_eq!(history.compare(Some("Browser"), 1, later).unwrap().map(Traffic::sum), [48, 48]);
        assert_eq!(history.summary(1, now).total.sum(), 75);
    }

    #[test]
    fn exported_files_are_private_and_never_replace_existing_files() {
        let path = std::env::temp_dir().join(format!("bytewatch-export-{}.csv", std::process::id()));
        let text = Summary::default().csv();
        assert!(save_export(Path::new("relative.csv"), &text).is_err());
        save_export(&path, &text).unwrap();
        assert_eq!(save_export(&path, "different").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn history_leap_second_stays_in_the_last_local_minute() {
        let now = at("2028-06-30", 1440);
        let mut history = History::load(&Folder::default(), 7, now);
        history.record(&sample(), at("2028-06-24", 0));
        history.record(&sample(), at("2028-06-30", 1380));
        history.record(&sample(), now);
        assert_eq!(history.summary(1, now).hourly[23].rx, 40);
        assert_eq!(history.summary(7, now).daily.len(), 2);
        assert_eq!(history.recent(now).len(), 2);
        assert!(!in_range(at("2028-07-01", 0).date, 1, now));
    }

    #[test]
    fn calendar_days_and_minutes_expire_independently() {
        let now = at("2028-03-01", 0);
        let mut history = History::load(&Folder::default(), 30, now);
        for date in ["2028-01-31", "2028-02-01", "2028-02-23", "2028-02-24"] {
            history.record(&sample(), at(date, 0));
        }
        for min in 1380..1440 {
            history.record(&sample(), at("2028-02-29", min));
        }
        history.record(&sample(), now);
        assert_eq!(history.summary(30, now).daily.len(), 5);
        assert_eq!(history.summary(7, now).daily.len(), 3);
        assert_eq!(history.summary(1, now).total, sample().total);
        assert_eq!(history.summary(7, now).hourly[23].rx, 60 * 20);
        assert_eq!(history.minutes.len(), 60);
        assert_eq!(history.recent(now)[0].0, at("2028-02-29", 1381));
        history.set_days(1, now);
        assert_eq!(history.recent(now), [(now, sample().total)]);
        history.set_days(30, now);
        assert_eq!(history.summary(30, now).daily, [(now.date, sample().total)]);
    }

    #[test]
    fn excess_apps_keep_their_bytes_across_reloads() {
        let now = Moment::default();
        let mut history = History::load(&Folder::default(), 7, now);
        let mut data = Reading::default();
        for i in 0..MAX_APPS + 5 {
            data.apps.push(Usage {
                owner: Arc::new(Owner::from(format!("Z{i}").as_str())),
                traffic: Traffic { rx: 1, tx: 0 },
                ..Usage::default()
            });
        }
        data.total.rx = data.apps.len() as u64 + 1;
        history.record(&data, now);
        assert_eq!(history.for_app(OTHER, 7, now).total.rx, 5);
        let report = history.summary(7, now);
        assert_eq!(report.apps.len(), MAX_APPS + 2);
        let (hours, minutes) = decode(&history.encode()).unwrap();
        let loaded = History { hours, minutes, days: 7, ..History::default() };
        assert_eq!(loaded.summary(7, now), report);
    }

    #[test]
    fn opt_in_saves_periodically_and_explicit_off_deletes() {
        let now = at("2028-03-01", 0);
        let path = std::env::temp_dir().join(format!("bytewatch-history-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let folder = Folder(Some(path.clone()));
        let mut history = History::load(&folder, 0, now);
        history.record(&sample(), now);
        history.save();
        assert!(!path.join(FILE).exists());
        history.set_days(7, now);
        history.record(&sample(), now);
        history.record(&sample(), now);
        let snapshot = |time| History::open(&folder, 7, time).summary(7, time).total.rx;
        assert_eq!(snapshot(now), 20);
        let next = at("2028-03-01", 1);
        history.record(&sample(), next);
        assert_eq!(snapshot(next), 60);
        history.record(&sample(), next);
        history.save();
        assert_eq!(snapshot(next), 80);
        let before = folder.load(FILE);
        let mut disabled = History::load(&folder, 0, next);
        disabled.set_days(0, next);
        disabled.save();
        assert_eq!(snapshot(at("2028-03-08", 0)), 0);
        assert_eq!(folder.load(FILE), before);
        fs::write(path.join(NEW), "pending").unwrap();
        history.record(&sample(), next);
        history.save();
        assert!(history.error().is_some());
        assert_eq!(folder.load(FILE), before);
        assert_eq!(folder.load(NEW), "pending");
        history.set_days(0, next);
        assert!(history.error().is_none());
        assert_eq!(history.summary(7, next), Summary::default());
        assert!(!path.join(FILE).exists());
        assert!(!path.join(NEW).exists());
        fs::write(path.join(FILE), "unrecognized version").unwrap();
        let mut broken = History::load(&folder, 7, now);
        assert!(broken.error().is_some());
        broken.record(&sample(), now);
        broken.save();
        assert_eq!(folder.load(FILE), "unrecognized version");
        broken.set_days(0, now);
        fs::remove_dir(path).unwrap();
    }

    #[test]
    fn bad_file_rows_are_rejected_and_large_counts_cannot_wrap() {
        for row in ["H 2028-03-01 24 5 5", "M 2028-03-01 1440 5 5", "H 2028-02-30 0 5 5", "1 2 App"] {
            assert!(decode(&format!("{HEADER}\n{row}\n")).is_none());
        }
        let mut amount = Traffic { rx: u64::MAX, tx: 0 };
        add(&mut amount, sample().total);
        assert_eq!(amount.sum(), u64::MAX);
    }

    #[test]
    fn exports_are_escaped_and_keep_exact_byte_counts() {
        let name = "=1+2,\"x\"";
        let total = Traffic { rx: 9_007_199_254_740_993, tx: 1 };
        let report = Summary { total, apps: vec![(name.into(), total)], ..Summary::default() };
        assert!(report.csv().contains("app,\"'=1+2,\"\"x\"\"\",9007199254740993,1\r\n"));
        let text = report.json(7);
        assert!(text.contains("9007199254740993"));
        let value = crate::json::parse(&text).unwrap();
        assert_eq!(value.get("apps").unwrap().list()[0].get("name").unwrap().text(), Some(name));
        assert_eq!(options(&["7".into(), "--csv".into()]), Some((Some(7), Output::Csv)));
        assert_eq!(options(&["--json".into()]), Some((None, Output::Json)));
        assert!(options(&["31".into()]).is_none());
        assert!(options(&["1".into(), "7".into()]).is_none());
        assert!(options(&["--csv".into(), "--json".into()]).is_none());
    }
}
