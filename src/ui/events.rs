//! The session list is always available. Only new local events after opt-in
//! may go to disk, without paths, connection records or remote host names.
use crate::quota::{Date, Moment};
use crate::settings::{Folder, replace_private};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::io::{self, Read};
use std::{fs, path::Path};

const FILE: &str = "events.txt";
const NEW: &str = "events.txt.new";
const OLD_HEADER: &str = "Bytewatch events 1";
const HEADER: &str = "Bytewatch events 2";
const LIMIT: usize = 200;
const MAX_MESSAGE: usize = 2048;
const MAX_BYTES: usize = LIMIT * (MAX_MESSAGE + 48) + 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Category {
    Alert,
    Network,
    Quality,
    Limit,
    Legacy,
}

impl Category {
    fn key(self) -> &'static str {
        match self {
            Self::Alert => "alert",
            Self::Network => "network",
            Self::Quality => "quality",
            Self::Limit => "limit",
            Self::Legacy => "legacy",
        }
    }

    pub fn name(self, t: &crate::i18n::Texts) -> &'static str {
        match self {
            Self::Alert => t.alerts,
            Self::Network => t.networks,
            Self::Quality => t.quality,
            Self::Limit => t.data_limit,
            Self::Legacy => t.events,
        }
    }

    pub fn color(self, t: super::Theme) -> crate::gfx::Color {
        match self {
            Self::Alert => t.poor,
            Self::Network => t.download,
            Self::Quality => t.latency,
            Self::Limit => t.fair,
            Self::Legacy => t.neutral,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Entry {
    pub at: Moment,
    pub message: String,
    pub category: Category,
    // Only session entries can be linked to a live app or chart sample.
    pub app: Option<String>,
    pub sample: Option<f64>,
    pub id: u64,
}

#[derive(Default)]
pub(super) struct Events {
    pub rows: VecDeque<Entry>,
    pub vpn_seen: bool,
    next_id: u64,
    folder: Folder,
    enabled: bool,
    /// Number of entries from the front that may be saved.
    retained: usize,
    read_failed: bool,
    pub error: Option<String>,
}

impl Events {
    pub fn local(folder: &Folder, enabled: bool) -> Self {
        let mut events = Self { folder: folder.clone(), enabled, ..Self::default() };
        if enabled && let Some(dir) = &folder.0 {
            match read(dir) {
                Ok(rows) => {
                    events.retained = rows.len();
                    events.rows = rows;
                    // Stored records do not carry session IDs. Give each row
                    // its own target so an old event never opens a newer minute.
                    for entry in events.rows.iter_mut().rev() {
                        events.next_id += 1;
                        entry.id = events.next_id;
                    }
                }
                Err(error) => {
                    events.read_failed = true;
                    events.error = Some(error.to_string());
                }
            }
        }
        events
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled && !enabled {
            self.clear();
        }
        self.enabled = enabled;
    }

    pub fn clear(&mut self) {
        self.rows.clear();
        self.retained = 0;
        self.read_failed = false;
        self.error = None;
        if let Some(dir) = &self.folder.0 {
            for name in [FILE, NEW] {
                if let Err(error) = fs::remove_file(dir.join(name))
                    && error.kind() != io::ErrorKind::NotFound
                {
                    self.error = Some(error.to_string());
                }
            }
        }
    }

    pub fn forget_samples(&mut self) {
        for entry in &mut self.rows {
            entry.sample = None;
        }
    }

    pub fn record(
        &mut self,
        at: Moment,
        category: Category,
        mut message: String,
        app: Option<&str>,
        sample: Option<f64>,
    ) -> Option<u64> {
        message.retain(|c| !c.is_control());
        message.truncate(message.floor_char_boundary(MAX_MESSAGE));
        if message.trim().is_empty() {
            return None;
        }
        self.next_id += 1;
        let app = app.filter(|name| name.len() <= MAX_MESSAGE).map(str::to_owned);
        self.rows.push_front(Entry { at, message, category, app, sample, id: self.next_id });
        self.rows.truncate(LIMIT);
        if self.enabled {
            self.retained = (self.retained + 1).min(LIMIT);
        }
        Some(self.next_id)
    }

    pub fn save(&mut self) {
        let Some(dir) = &self.folder.0 else { return };
        if !self.enabled || self.read_failed || self.retained == 0 {
            return;
        }
        let mut text = format!("{HEADER}\n");
        for entry in self.rows.iter().take(self.retained) {
            writeln!(
                text,
                "{} {} {} {}",
                entry.at.date,
                entry.at.seconds,
                entry.category.key(),
                entry.message
            )
            .expect("writing to String");
        }
        self.error = replace_private(dir, FILE, NEW, &text).err().map(|error| error.to_string());
    }
}

fn read(dir: &Path) -> io::Result<VecDeque<Entry>> {
    let file = match fs::File::open(dir.join(FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(VecDeque::new()),
        result => result?,
    };
    let mut text = String::new();
    file.take(MAX_BYTES as u64 + 1).read_to_string(&mut text)?;
    let mut lines = text.lines();
    let header = lines.next();
    if text.len() > MAX_BYTES || !matches!(header, Some(HEADER | OLD_HEADER)) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let parse = |line: &str| {
        let (day, rest) = line.split_once(' ')?;
        let (seconds, message) = rest.split_once(' ')?;
        let at = Moment { date: Date::read(day)?, seconds: seconds.parse().ok()? };
        let (category, message) = if header == Some(OLD_HEADER) {
            (Category::Legacy, message)
        } else {
            let (key, message) = message.split_once(' ')?;
            let category =
                [Category::Alert, Category::Network, Category::Quality, Category::Limit, Category::Legacy]
                    .into_iter()
                    .find(|category| category.key() == key)?;
            (category, message)
        };
        (at.seconds < 86400
            && message.len() <= MAX_MESSAGE
            && !message.trim().is_empty()
            && !message.contains(char::is_control))
        .then(|| Entry { at, message: message.to_owned(), category, sample: None, app: None, id: 0 })
    };
    Ok(lines.filter_map(parse).take(LIMIT).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_events_after_opt_in_survive_and_off_removes_private_files() {
        let dir = std::env::temp_dir().join(format!("bytewatch-events-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let folder = Folder(Some(dir.clone()));
        let mut events = Events::local(&folder, false);
        let at = Moment::default();
        events.record(at, Category::Alert, "before".into(), None, None);
        events.save();
        assert!(!dir.join(FILE).exists());
        events.set_enabled(true);
        events.record(at, Category::Alert, "first\n1970-01-01 0 injected".into(), Some("private"), Some(1.));
        events.save();
        let stored = Events::local(&folder, true);
        assert_eq!(stored.rows.len(), 1);
        assert_eq!(stored.rows[0].category, Category::Alert);
        assert!(stored.rows[0].app.is_none() && stored.rows[0].sample.is_none());
        assert!(!fs::read_to_string(dir.join(FILE)).unwrap().contains("private"));
        assert_eq!(stored.rows[0].message, "first1970-01-01 0 injected");
        for i in 0..LIMIT + 10 {
            events.record(at, Category::Network, format!("new {i} {}", "ç".repeat(MAX_MESSAGE)), None, None);
        }
        events.save();
        let stored = Events::local(&folder, true);
        assert!(stored.rows.iter().all(|row| row.id > 0));
        assert!(stored.rows.iter().zip(stored.rows.iter().skip(1)).all(|(a, b)| a.id > b.id));
        assert!(
            stored
                .rows
                .iter()
                .zip(&events.rows)
                .all(|(a, b)| (a.at, a.category, &a.message) == (b.at, b.category, &b.message))
        );
        assert_eq!(stored.rows.len(), LIMIT);
        assert!(stored.rows[0].message.starts_with("new 209 "));
        assert!(Events::local(&folder, false).rows.is_empty());
        fs::write(dir.join(NEW), "stale").unwrap();
        events.save();
        assert!(events.error.is_some());
        events.set_enabled(false);
        assert!(events.rows.is_empty());
        assert!(events.error.is_none());
        assert!(!dir.join(FILE).exists());
        assert!(!dir.join(NEW).exists());
        fs::write(dir.join(FILE), format!("{OLD_HEADER}\n2026-12-31 42 alert old format\n")).unwrap();
        let mut old = Events::local(&folder, true);
        assert_eq!(old.rows[0].category, Category::Legacy);
        old.save();
        assert_eq!(Events::local(&folder, true).rows[0].message, "alert old format");
        fs::write(dir.join(FILE), "other version").unwrap();
        let mut broken = Events::local(&folder, true);
        assert!(broken.error.is_some());
        broken.record(at, Category::Alert, "another".into(), None, None);
        broken.save();
        assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), "other version");
        broken.clear();
        fs::remove_dir(dir).unwrap();
    }
}
