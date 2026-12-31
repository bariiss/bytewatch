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
const HEADER: &str = "Bytewatch events 1";
const LIMIT: usize = 200;
const MAX_MESSAGE: usize = 2048;
const MAX_BYTES: usize = LIMIT * (MAX_MESSAGE + 32) + 64;

#[derive(Default)]
pub(super) struct Events {
    pub rows: VecDeque<(Moment, String)>,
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

    pub fn add(&mut self, at: Moment, mut message: String) {
        message.retain(|c| !c.is_control());
        message.truncate(message.floor_char_boundary(MAX_MESSAGE));
        if message.trim().is_empty() {
            return;
        }
        self.rows.push_front((at, message));
        self.rows.truncate(LIMIT);
        if self.enabled {
            self.retained = (self.retained + 1).min(LIMIT);
        }
    }

    pub fn save(&mut self) {
        let Some(dir) = &self.folder.0 else { return };
        if !self.enabled || self.read_failed || self.retained == 0 {
            return;
        }
        let mut text = format!("{HEADER}\n");
        for (at, message) in self.rows.iter().take(self.retained) {
            writeln!(text, "{} {} {message}", at.date, at.seconds).expect("writing to String");
        }
        self.error = replace_private(dir, FILE, NEW, &text).err().map(|error| error.to_string());
    }
}

fn read(dir: &Path) -> io::Result<VecDeque<(Moment, String)>> {
    let file = match fs::File::open(dir.join(FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(VecDeque::new()),
        result => result?,
    };
    let mut text = String::new();
    file.take(MAX_BYTES as u64 + 1).read_to_string(&mut text)?;
    let mut lines = text.lines();
    if text.len() > MAX_BYTES || lines.next() != Some(HEADER) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let parse = |line: &str| {
        let (day, rest) = line.split_once(' ')?;
        let (seconds, message) = rest.split_once(' ')?;
        let at = Moment { date: Date::read(day)?, seconds: seconds.parse().ok()? };
        (at.seconds < 86400
            && message.len() <= MAX_MESSAGE
            && !message.trim().is_empty()
            && !message.contains(char::is_control))
        .then(|| (at, message.to_owned()))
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
        events.add(at, "before".into());
        events.save();
        assert!(!dir.join(FILE).exists());
        events.set_enabled(true);
        events.add(at, "first\n1970-01-01 0 injected".into());
        events.save();
        let stored = Events::local(&folder, true);
        assert_eq!(stored.rows.len(), 1);
        assert_eq!(stored.rows[0].1, "first1970-01-01 0 injected");
        for i in 0..LIMIT + 10 {
            events.add(at, format!("new {i} {}", "ç".repeat(MAX_MESSAGE)));
        }
        events.save();
        let stored = Events::local(&folder, true);
        assert_eq!(stored.rows, events.rows);
        assert_eq!(stored.rows.len(), LIMIT);
        assert!(stored.rows[0].1.starts_with("new 209 "));
        assert!(Events::local(&folder, false).rows.is_empty());
        fs::write(dir.join(NEW), "stale").unwrap();
        events.save();
        assert!(events.error.is_some());
        events.set_enabled(false);
        assert!(events.rows.is_empty());
        assert!(events.error.is_none());
        assert!(!dir.join(FILE).exists());
        assert!(!dir.join(NEW).exists());
        fs::write(dir.join(FILE), "other version").unwrap();
        let mut broken = Events::local(&folder, true);
        assert!(broken.error.is_some());
        broken.add(at, "another".into());
        broken.save();
        assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), "other version");
        broken.clear();
        fs::remove_dir(dir).unwrap();
    }
}
