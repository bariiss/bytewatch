//! What the user chose, and where it is stored.
//!
//! Both files are plain text with one `name = value` per line. Unknown names and
//! bad values are skipped, so files of older and newer versions work too.

use crate::alerts::Rules;
use crate::i18n::Language;
use crate::quota::{Limit, Renewal};
use std::path::{Path, PathBuf};
use std::{fs, io};

/// Milliseconds between two measurements.
pub const INTERVALS: [u32; 4] = [500, 1000, 2000, 5000];
/// Minutes that the chart covers.
pub const SPANS: [u32; 4] = [1, 2, 5, 10];
pub const MAX_SMALL_ROWS: u8 = 20;
/// Bytes within an hour that are worth an alert.
pub const HEAVY_USE: [u64; 4] = [500_000_000, 1_000_000_000, 2_000_000_000, 5_000_000_000];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `None` follows the system.
    pub language: Option<Language>,
    pub appearance: Appearance,
    /// Percent. One of `TEXT_SIZES`.
    pub text_size: u32,
    /// Whether measuring continues after the window was closed.
    pub keep_running: bool,
    /// Whether the menu bar of macOS shows the speeds or only the logo.
    pub menu_bar_speeds: bool,
    /// One of `INTERVALS`.
    pub interval: u32,
    /// One of `SPANS`.
    pub span: u32,
    pub history_days: u8,
    pub active_only: bool,
    pub pinned: std::collections::BTreeSet<String>,
    /// Speeds in bits per second.
    pub bits: bool,
    /// Whether to ask the DNS server for the names of addresses.
    pub site_names: bool,
    pub limit: Option<Limit>,
    pub alerts: Rules,
    /// Whether the window is the small one that stays on top.
    pub small_window: bool,
    pub small_rows: u8,
    /// Keep the selection when switching back to the busiest apps.
    pub small_custom: bool,
    pub small_apps: Vec<String>,
    /// Whether AI assistants of this user may ask the app.
    pub assistants: bool,
    /// Whether to ask GitHub for the newest version.
    pub new_versions: bool,
}

pub const TEXT_SIZES: [u32; 3] = [100, 115, 130];

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            appearance: Appearance::System,
            text_size: 100,
            keep_running: true,
            menu_bar_speeds: true,
            interval: 1000,
            span: 2,
            history_days: 0,
            active_only: false,
            pinned: Default::default(),
            bits: false,
            site_names: false,
            limit: None,
            alerts: Rules::default(),
            small_window: false,
            small_rows: 3,
            small_custom: false,
            small_apps: Vec::new(),
            assistants: false,
            new_versions: false,
        }
    }
}

impl Settings {
    pub fn read(text: &str) -> Self {
        let mut this = Self::default();
        let one_of = |choices: &[u32], value: &str, before: u32| {
            value.parse().ok().filter(|value| choices.contains(value)).unwrap_or(before)
        };
        let mut limit = Limit { bytes: 0, renewal: Renewal::Monthly(1), metered_only: false };
        for (name, value) in pairs(text) {
            match name {
                "language" => this.language = Language::by_code(value),
                "appearance" => {
                    let found = Appearance::ALL.into_iter().find(|choice| choice.name() == value);
                    this.appearance = found.unwrap_or_default();
                }
                "text_size" => this.text_size = one_of(&TEXT_SIZES, value, this.text_size),
                "keep_running" => this.keep_running = value != "no",
                "menu_bar_speeds" => this.menu_bar_speeds = value != "no",
                "interval_ms" => this.interval = one_of(&INTERVALS, value, this.interval),
                "chart_minutes" => this.span = one_of(&SPANS, value, this.span),
                "history_days" => {
                    this.history_days = value.parse().ok().filter(|d| matches!(d, 1 | 7 | 30)).unwrap_or(0)
                }
                "active_only" => this.active_only = value == "yes",
                "pin" if !value.is_empty() => {
                    this.pinned.insert(value.to_owned());
                }
                "alert_behavior" => this.alerts.behavior = value == "yes",
                "bits_per_second" => this.bits = value == "yes",
                "look_up_site_names" => this.site_names = value == "yes",
                "limit_bytes" => limit.bytes = value.parse().unwrap_or(0),
                "limit_renews" => limit.renewal = Renewal::read(value).unwrap_or(limit.renewal),
                "limit_metered_only" => limit.metered_only = value == "yes",
                "alert_new_apps" => this.alerts.new_apps = value == "yes",
                "alert_long_uploads" => this.alerts.long_uploads = value == "yes",
                "alert_heavy_use" => {
                    this.alerts.heavy_use = value.parse().ok().filter(|bytes| HEAVY_USE.contains(bytes));
                }
                "app_limit"
                    if let Some((bytes, app)) = value.split_once(' ')
                        && let Some(bytes) = bytes.parse().ok().filter(|bytes| *bytes > 0) =>
                {
                    this.alerts.app_limits.insert(app.to_owned(), bytes);
                }
                "alert_new_ports" => this.alerts.new_ports = value == "yes",
                "vpn_app" if !value.is_empty() => {
                    this.alerts.vpn_apps.insert(value.to_owned());
                }
                "alert_calls" => this.alerts.calls = value == "yes",
                "alert_new_countries" => this.alerts.new_countries = value == "yes",
                "small_window" => this.small_window = value == "yes",
                "small_rows" => {
                    if let Ok(rows @ 1..=MAX_SMALL_ROWS) = value.parse() {
                        this.small_rows = rows;
                    }
                }
                "small_custom" => this.small_custom = value == "yes",
                "small_app"
                    if !value.is_empty()
                        && this.small_apps.len() < usize::from(MAX_SMALL_ROWS)
                        && !this.small_apps.iter().any(|app| app == value) =>
                {
                    this.small_apps.push(value.to_owned());
                }
                "answer_assistants" => this.assistants = value == "yes",
                "look_for_new_versions" => this.new_versions = value == "yes",
                _ => {}
            }
        }
        this.limit = (limit.bytes > 0).then_some(limit);
        this.small_custom &= !this.small_apps.is_empty();
        this
    }

    pub fn write(&self) -> String {
        let yes = |value: bool| if value { "yes" } else { "no" };
        let mut out = String::from("# Settings of Bytewatch\n");
        let mut add = |name: &str, value: &str| {
            out.push_str(&format!("{name} = {value}\n"));
        };
        if let Some(language) = self.language {
            add("language", language.code());
        }
        add("appearance", self.appearance.name());
        add("text_size", &self.text_size.to_string());
        add("keep_running", yes(self.keep_running));
        add("menu_bar_speeds", yes(self.menu_bar_speeds));
        add("interval_ms", &self.interval.to_string());
        add("chart_minutes", &self.span.to_string());
        add("history_days", &self.history_days.to_string());
        add("active_only", yes(self.active_only));
        add("alert_behavior", yes(self.alerts.behavior));
        add("bits_per_second", yes(self.bits));
        add("look_up_site_names", yes(self.site_names));
        if let Some(limit) = self.limit {
            add("limit_bytes", &limit.bytes.to_string());
            add("limit_renews", &limit.renewal.write());
            add("limit_metered_only", yes(limit.metered_only));
        }
        add("alert_new_apps", yes(self.alerts.new_apps));
        add("alert_long_uploads", yes(self.alerts.long_uploads));
        if let Some(bytes) = self.alerts.heavy_use {
            add("alert_heavy_use", &bytes.to_string());
        }
        let one_line = |app: &str| app.chars().filter(|c| !c.is_control()).collect::<String>();
        for app in &self.pinned {
            add("pin", &one_line(app));
        }
        for (app, bytes) in &self.alerts.app_limits {
            add("app_limit", &format!("{bytes} {}", one_line(app)));
        }
        add("alert_new_ports", yes(self.alerts.new_ports));
        for app in &self.alerts.vpn_apps {
            add("vpn_app", &one_line(app));
        }
        add("alert_calls", yes(self.alerts.calls));
        add("alert_new_countries", yes(self.alerts.new_countries));
        add("small_window", yes(self.small_window));
        add("small_rows", &self.small_rows.to_string());
        add("small_custom", yes(self.small_custom));
        for app in &self.small_apps {
            add("small_app", &one_line(app));
        }
        add("answer_assistants", yes(self.assistants));
        add("look_for_new_versions", yes(self.new_versions));
        out
    }
}

/// Names and values of a file.
pub fn pairs(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let lines = text.lines().filter(|line| !line.starts_with('#'));
    lines.filter_map(|line| line.split_once('=')).map(|(name, value)| (name.trim(), value.trim()))
}

/// The folder with the files. Without one, nothing is remembered.
#[derive(Clone, Debug, Default)]
pub struct Folder(pub Option<PathBuf>);

impl Folder {
    pub const SETTINGS: &str = "settings.txt";
    pub const USAGE: &str = "usage.txt";
    pub const ALERTS: &str = "alerts.txt";
    /// What GitHub said about the newest version.
    pub const VERSION: &str = "version.txt";
    /// Settings of windows that show another computer.
    pub const REMOTE_SETTINGS: &str = "remote-settings.txt";
    /// How to connect an assistant, for the user to read.
    pub const STEPS: &str = "mcp-setup.txt";

    /// Content of a file, empty if there is none.
    pub fn load(&self, name: &str) -> String {
        let path = self.0.as_ref().map(|folder| folder.join(name));
        path.and_then(|path| fs::read_to_string(path).ok()).unwrap_or_default()
    }

    /// Replaces a file in one step, so a crash never leaves half of one. Failing
    /// only means that the next start does not know the change.
    pub fn save(&self, name: &str, text: &str) -> io::Result<()> {
        let Some(folder) = &self.0 else { return Ok(()) };
        create(folder)?;
        let new = folder.join(format!("{name}.new"));
        fs::write(&new, text)?;
        fs::rename(&new, folder.join(name))
    }

    pub fn delete(&self, name: &str) {
        if let Some(folder) = &self.0 {
            let _ = fs::remove_file(folder.join(name));
        }
    }
}

/// Which apps someone uses is nobody else's business.
fn create(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_restart() {
        let settings = Settings {
            language: Some(Language::Urdu),
            appearance: Appearance::Dark,
            text_size: 115,
            keep_running: false,
            menu_bar_speeds: false,
            interval: 5000,
            span: 10,
            history_days: 7,
            active_only: true,
            pinned: ["Some = App".into()].into(),
            bits: true,
            site_names: true,
            limit: Some(Limit { bytes: 5_000_000_000, renewal: Renewal::Monthly(31), metered_only: true }),
            alerts: Rules {
                new_apps: true,
                behavior: true,
                long_uploads: true,
                heavy_use: Some(HEAVY_USE[1]),
                app_limits: [("Some = App".to_owned(), 5), ("b".to_owned(), 6)].into(),
                new_ports: true,
                vpn_apps: ["Mail = X".to_owned(), "c".to_owned()].into(),
                calls: true,
                new_countries: true,
            },
            small_window: true,
            small_rows: 7,
            small_custom: true,
            small_apps: vec!["Some = App".into(), "Mail".into()],
            assistants: true,
            new_versions: true,
        };
        assert_eq!(Settings::read(&settings.write()), settings);
        assert_eq!(Settings::read(&Settings::default().write()), Settings::default());
    }

    #[test]
    fn bad_files_fall_back_to_the_defaults() {
        assert_eq!(Settings::read(""), Settings::default());
        let text = "interval_ms = 1\nchart_minutes = x\nlanguage = xx\nfuture = 1\nlimit_bytes = -5\nalert_heavy_use = 7\napp_limit = 0 a\n\0=\0";
        assert_eq!(Settings::read(text), Settings::default());
    }

    #[test]
    fn files_are_replaced() {
        let path = std::env::temp_dir().join(format!("bytewatch-settings-{}", std::process::id()));
        let folder = Folder(Some(path.join("inner")));
        assert_eq!(folder.load(Folder::SETTINGS), "");
        for text in ["one", "two"] {
            folder.save(Folder::SETTINGS, text).unwrap();
            assert_eq!(folder.load(Folder::SETTINGS), text);
        }
        folder.delete(Folder::SETTINGS);
        assert_eq!(folder.load(Folder::SETTINGS), "");
        fs::remove_dir_all(path).unwrap();
        assert!(Folder::default().save(Folder::USAGE, "").is_ok());
    }
}
