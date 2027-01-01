//! Save only totals from intervals measured after opt-in. Never restore a
//! pending outage, DNS result or sample timestamp across a restart.
use super::{Date, Day, Days, LIMIT};
use crate::settings::{Folder, replace_private};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read};
use std::path::Path;

const FILE: &str = "outages.txt";
const NEW: &str = "outages.txt.new";
const HEADER: &str = "Bytewatch outages 1";
const MAX_BYTES: u64 = 512;

#[derive(Default)]
pub(super) struct Store {
    folder: Folder,
    pub enabled: bool,
    pub retained: Days,
    read_failed: bool,
    pub error: Option<String>,
}

impl Store {
    pub fn local(folder: &Folder, enabled: bool) -> Self {
        let mut store = Self { folder: folder.clone(), enabled, ..Self::default() };
        if enabled && let Some(dir) = &folder.0 {
            match read(dir) {
                Ok(days) => store.retained = days,
                Err(error) => {
                    store.read_failed = true;
                    store.error = Some(error.to_string());
                }
            }
        }
        store
    }

    pub fn save(&mut self) {
        let Some(dir) = &self.folder.0 else { return };
        if !self.enabled || self.read_failed {
            return;
        }
        let mut text = format!("{HEADER}\n");
        for (date, day) in &self.retained {
            writeln!(text, "{date} {} {}", day.observed, day.down).expect("writing to String");
        }
        self.error = replace_private(dir, FILE, NEW, &text).err().map(|error| error.to_string());
    }

    pub fn clear(&mut self) {
        self.retained.clear();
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
}

fn read(dir: &Path) -> io::Result<Days> {
    let file = match fs::File::open(dir.join(FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Days::new()),
        result => result?,
    };
    let mut text = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut text)?;
    let mut lines = text.lines();
    let invalid = io::ErrorKind::InvalidData;
    if text.len() as u64 > MAX_BYTES || lines.next() != Some(HEADER) {
        return Err(invalid.into());
    }
    let mut days = Days::new();
    for line in lines {
        let mut fields = line.split_ascii_whitespace();
        let date = fields.next().and_then(Date::read).ok_or(invalid)?;
        let observed = fields.next().and_then(|s| s.parse().ok()).ok_or(invalid)?;
        let down = fields.next().and_then(|s| s.parse().ok()).ok_or(invalid)?;
        // A repeated local hour can push the total above 24 hours.
        if fields.next().is_some()
            || observed == 0
            || observed > 2 * 86400
            || down > observed
            || days.len() == LIMIT
            || days.contains_key(&date)
        {
            return Err(invalid.into());
        }
        days.insert(date, Day { observed, down });
    }
    Ok(days)
}
