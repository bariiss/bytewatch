//! What the user chose, and where it is stored.
//!
//! Both files are plain text with one `name = value` per line. Unknown names and
//! bad values are skipped, so files of older and newer versions work too.

mod panel;
pub use panel::{PanelOrder, Section};
mod profiles;
pub use profiles::{Profile, Profiles};

use crate::alerts::{Rules, Transfer};
use crate::i18n::Language;
use crate::quota::{Limit, Renewal};
use std::io::Write;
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
    pub start_in_background: bool,
    /// With both off the menu bar shows the logo.
    pub menu_bar_speeds: bool,
    pub menu_bar_chart: bool,
    /// The expanded menu has independent controls from the status bar.
    pub panel_traffic: bool,
    pub panel_quality: bool,
    pub panel_order: PanelOrder,
    pub panel_vpn: bool,
    pub panel_limit: bool,
    pub panel_reveal_ip: bool,
    pub panel_today: bool,
    pub panel_apps: bool,
    pub panel_pins: bool,
    pub flow_motion: bool,
    pub map_buffer: bool,
    pub smart_alerts: bool,
    pub menu_latency: bool,
    pub menu_quality: bool,
    pub menu_vpn: bool,
    pub saved_filters: Vec<String>,
    pub panel_ip: bool,
    pub small_snap: bool,
    pub small_auto_hide: bool,
    pub small_hover: bool,
    pub small_opacity: u32,
    /// One of `INTERVALS`.
    pub interval: u32,
    pub battery_saver: bool,
    /// One of `SPANS`.
    pub span: u32,
    pub history_days: u8,
    /// Independent, explicit local endpoint history opt-in.
    pub travel_days: u8,
    pub active_only: bool,
    pub pinned: std::collections::BTreeSet<String>,
    /// Speeds in bits per second.
    pub bits: bool,
    /// Whether to ask the DNS server for the names of addresses.
    pub site_names: bool,
    /// Mask network details in the window and notifications.
    pub privacy: bool,
    pub check_ip_on_change: bool,
    /// Remember the newest local events across restarts.
    pub keep_events: bool,
    /// Active local checks for the timeline, independent of event retention.
    pub monitor_outages: bool,
    pub limit: Option<Limit>,
    pub alerts: Rules,
    /// Whether the window is the small one that stays on top.
    pub small_window: bool,
    pub small_rows: u8,
    /// Keep the selection when switching back to the busiest apps.
    pub small_custom: bool,
    pub small_split_rates: bool,
    pub small_pin_selected: bool,
    pub small_ping: bool,
    /// Like small_window itself, this must not resize on an automatic profile change.
    pub small_rates_only: bool,
    pub small_apps: Vec<String>,
    pub profiles: Profiles,
    pub fleet_favorites: Vec<String>,
    /// Whether AI assistants of this user may ask the app.
    pub assistants: bool,
    /// Whether to ask GitHub for the newest version.
    pub new_versions: bool,
    /// Separate consent, effective only for scheduled checks of a Homebrew installation.
    pub auto_update: bool,
}

pub const TEXT_SIZES: [u32; 3] = [100, 115, 130];
pub const SMALL_OPACITIES: [u32; 5] = [50, 60, 70, 85, 100];

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            appearance: Appearance::System,
            text_size: 100,
            keep_running: true,
            start_in_background: false,
            menu_bar_speeds: true,
            menu_bar_chart: true,
            panel_traffic: true,
            panel_quality: true,
            panel_order: PanelOrder::default(),
            panel_vpn: true,
            panel_limit: true,
            panel_reveal_ip: false,
            panel_today: true,
            panel_apps: true,
            panel_pins: true,
            flow_motion: true,
            map_buffer: false,
            smart_alerts: false,
            menu_latency: false,
            menu_quality: false,
            menu_vpn: false,
            saved_filters: Vec::new(),
            panel_ip: true,
            small_snap: false,
            small_auto_hide: false,
            small_hover: false,
            small_opacity: 100,
            interval: 1000,
            battery_saver: false,
            span: 2,
            history_days: 0,
            travel_days: 0,
            active_only: false,
            pinned: Default::default(),
            bits: false,
            site_names: false,
            privacy: false,
            check_ip_on_change: false,
            keep_events: false,
            monitor_outages: false,
            limit: None,
            alerts: Rules::default(),
            small_window: false,
            small_rows: 3,
            small_custom: false,
            small_split_rates: false,
            small_pin_selected: false,
            small_ping: false,
            small_rates_only: false,
            small_apps: Vec::new(),
            profiles: Profiles::default(),
            fleet_favorites: Vec::new(),
            assistants: false,
            new_versions: false,
            auto_update: false,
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
        let mut menu_chart = None;
        let mut panel_vpn = None;
        for (name, value) in pairs(text) {
            match name {
                "language" => this.language = Language::by_code(value),
                "appearance" => {
                    let found = Appearance::ALL.into_iter().find(|choice| choice.name() == value);
                    this.appearance = found.unwrap_or_default();
                }
                "text_size" => this.text_size = one_of(&TEXT_SIZES, value, this.text_size),
                "start_in_background" => this.start_in_background = value == "yes",
                "keep_running" => this.keep_running = value != "no",
                "menu_bar_speeds" => this.menu_bar_speeds = value != "no",
                "menu_bar_chart" => menu_chart = Some(value == "yes"),
                "panel_traffic" => this.panel_traffic = value != "no",
                "panel_quality" => this.panel_quality = value != "no",
                "panel_order" => this.panel_order = PanelOrder::read(value),
                "panel_vpn" => panel_vpn = Some(value != "no"),
                "panel_limit" => this.panel_limit = value != "no",
                "panel_reveal_ip" => this.panel_reveal_ip = value == "yes",
                "panel_today" => this.panel_today = value != "no",
                "panel_pins" => this.panel_pins = value != "no",
                "flow_motion" => this.flow_motion = value != "no",
                "map_buffer" => this.map_buffer = value == "yes",
                "smart_alerts" => this.smart_alerts = value == "yes",
                "menu_latency" => this.menu_latency = value == "yes",
                "menu_quality" => this.menu_quality = value == "yes",
                "menu_vpn" => this.menu_vpn = value == "yes",
                "filter"
                    if this.saved_filters.len() < 12
                        && !value.is_empty()
                        && value.chars().count() <= 100
                        && !value.chars().any(char::is_control)
                        && !this.saved_filters.iter().any(|f| f == value) =>
                {
                    this.saved_filters.push(value.to_owned())
                }
                "panel_apps" => this.panel_apps = value != "no",
                "panel_ip" => this.panel_ip = value != "no",
                "small_auto_hide" => this.small_auto_hide = value == "yes",
                "small_snap" => this.small_snap = value == "yes",
                "small_hover" => this.small_hover = value == "yes",
                "small_opacity" => this.small_opacity = one_of(&SMALL_OPACITIES, value, this.small_opacity),
                "battery_saver" => this.battery_saver = value == "yes",
                "interval_ms" => this.interval = one_of(&INTERVALS, value, this.interval),
                "chart_minutes" => this.span = one_of(&SPANS, value, this.span),
                "travel_days" => {
                    this.travel_days = value.parse().ok().filter(|d| matches!(d, 1 | 7 | 30)).unwrap_or(0)
                }
                "history_days" => {
                    this.history_days = value.parse().ok().filter(|d| matches!(d, 1 | 7 | 30)).unwrap_or(0)
                }
                "active_only" => this.active_only = value == "yes",
                "pin" if !value.is_empty() => {
                    this.pinned.insert(value.to_owned());
                }
                "alert_behavior" => this.alerts.behavior = value == "yes",
                "bits_per_second" => this.bits = value == "yes",
                "privacy" => this.privacy = value == "yes",
                "check_ip_on_change" => this.check_ip_on_change = value == "yes",
                "keep_events" => this.keep_events = value == "yes",
                "monitor_outages" => this.monitor_outages = value == "yes",
                "look_up_site_names" => this.site_names = value == "yes",
                "limit_bytes" => limit.bytes = value.parse().unwrap_or(0),
                "limit_renews" => limit.renewal = Renewal::read(value).unwrap_or(limit.renewal),
                "limit_metered_only" => limit.metered_only = value == "yes",
                "alert_new_apps" => this.alerts.new_apps = value == "yes",
                "quiet_calls" => this.alerts.quiet_calls = value == "yes",
                "quiet_nights" => this.alerts.quiet_nights = value == "yes",
                "mute_until"
                    if let Some((until, app)) = value.split_once(' ')
                        && !app.trim().is_empty()
                        && let Ok(until @ 1..) = until.parse::<i64>() =>
                {
                    this.alerts.muted.insert(app.to_owned(), until);
                }
                "alert_long_uploads" => this.alerts.long_uploads = value == "yes",
                "alert_heavy_use" => {
                    this.alerts.heavy_use = value.parse().ok().filter(|bytes| HEAVY_USE.contains(bytes));
                }
                "transfer_alert" if let Some((app, rule)) = Transfer::read(value) => {
                    this.alerts.transfers.insert(app.to_owned(), rule);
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
                "small_split_rates" => this.small_split_rates = value == "yes",
                "small_pin_selected" => this.small_pin_selected = value == "yes",
                "small_ping" => this.small_ping = value == "yes",
                "small_rates_only" => this.small_rates_only = value == "yes",
                "small_app" => add_app(&mut this.small_apps, value),
                "auto_profile" => this.profiles.automatic = value == "yes",
                "profile_auto_hide" | "small_profile" | "profile_window" | "profile_app"
                | "profile_network" | "profile_content" => this.profiles.read(name, value),
                "fleet_favorite" if this.can_save_alias(value) => this.fleet_favorites.push(value.to_owned()),
                "answer_assistants" => this.assistants = value == "yes",
                "look_for_new_versions" => this.new_versions = value == "yes",
                "auto_update_homebrew" => this.auto_update = value == "yes",
                _ => {}
            }
        }
        // Older settings used a single switch for quality and VPN.
        this.panel_vpn = panel_vpn.unwrap_or(this.panel_quality);
        this.limit = (limit.bytes > 0).then_some(limit);
        this.small_custom &= !this.small_apps.is_empty();
        this.profiles.finish();
        this.auto_update &= this.new_versions;
        // Before 0.12, switching off speeds also hid the chart.
        this.menu_bar_chart = menu_chart.unwrap_or(this.menu_bar_speeds);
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
        add("start_in_background", yes(self.start_in_background));
        add("menu_bar_speeds", yes(self.menu_bar_speeds));
        add("menu_bar_chart", yes(self.menu_bar_chart));
        add("panel_traffic", yes(self.panel_traffic));
        add("panel_quality", yes(self.panel_quality));
        add("panel_order", &self.panel_order.write());
        add("panel_vpn", yes(self.panel_vpn));
        add("panel_limit", yes(self.panel_limit));
        add("panel_reveal_ip", yes(self.panel_reveal_ip));
        add("panel_today", yes(self.panel_today));
        add("panel_pins", yes(self.panel_pins));
        add("flow_motion", yes(self.flow_motion));
        add("map_buffer", yes(self.map_buffer));
        add("smart_alerts", yes(self.smart_alerts));
        add("menu_latency", yes(self.menu_latency));
        add("menu_quality", yes(self.menu_quality));
        add("menu_vpn", yes(self.menu_vpn));
        for filter in &self.saved_filters {
            add("filter", &one_line(filter));
        }
        add("panel_apps", yes(self.panel_apps));
        add("panel_ip", yes(self.panel_ip));
        add("small_snap", yes(self.small_snap));
        add("small_auto_hide", yes(self.small_auto_hide));
        add("small_hover", yes(self.small_hover));
        add("small_opacity", &self.small_opacity.to_string());
        add("battery_saver", yes(self.battery_saver));
        add("interval_ms", &self.interval.to_string());
        add("chart_minutes", &self.span.to_string());
        add("travel_days", &self.travel_days.to_string());
        add("history_days", &self.history_days.to_string());
        add("active_only", yes(self.active_only));
        add("alert_behavior", yes(self.alerts.behavior));
        add("bits_per_second", yes(self.bits));
        add("privacy", yes(self.privacy));
        add("check_ip_on_change", yes(self.check_ip_on_change));
        add("keep_events", yes(self.keep_events));
        add("monitor_outages", yes(self.monitor_outages));
        add("look_up_site_names", yes(self.site_names));
        if let Some(limit) = self.limit {
            add("limit_bytes", &limit.bytes.to_string());
            add("limit_renews", &limit.renewal.write());
            add("limit_metered_only", yes(limit.metered_only));
        }
        add("alert_new_apps", yes(self.alerts.new_apps));
        add("quiet_calls", yes(self.alerts.quiet_calls));
        add("quiet_nights", yes(self.alerts.quiet_nights));
        add("alert_long_uploads", yes(self.alerts.long_uploads));
        if let Some(bytes) = self.alerts.heavy_use {
            add("alert_heavy_use", &bytes.to_string());
        }
        for app in &self.pinned {
            add("pin", &one_line(app));
        }
        for (app, rule) in &self.alerts.transfers {
            add("transfer_alert", &rule.write(&one_line(app)));
        }
        for (app, bytes) in &self.alerts.app_limits {
            add("app_limit", &format!("{bytes} {}", one_line(app)));
        }
        for (app, until) in &self.alerts.muted {
            add("mute_until", &format!("{until} {}", one_line(app)));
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
        add("small_split_rates", yes(self.small_split_rates));
        add("small_pin_selected", yes(self.small_pin_selected));
        add("small_ping", yes(self.small_ping));
        add("small_rates_only", yes(self.small_rates_only));
        for app in &self.small_apps {
            add("small_app", &one_line(app));
        }
        self.profiles.write(&mut add);
        for alias in self
            .fleet_favorites
            .iter()
            .filter(|name| profiles::valid_alias(name))
            .take(profiles::MAX_FAVORITES)
        {
            add("fleet_favorite", alias);
        }
        add("answer_assistants", yes(self.assistants));
        add("look_for_new_versions", yes(self.new_versions));
        add("auto_update_homebrew", yes(self.new_versions && self.auto_update));
        out
    }
}

fn one_line(app: &str) -> String {
    app.chars().filter(|c| !c.is_control()).collect()
}

fn add_app(apps: &mut Vec<String>, value: &str) {
    if !value.is_empty() && apps.len() < usize::from(MAX_SMALL_ROWS) && !apps.iter().any(|app| app == value) {
        apps.push(value.to_owned());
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

/// Like Folder::save, with an exclusive temporary file so an existing link or
/// another writer cannot cause us to overwrite an unrelated file.
pub(crate) fn replace_private(dir: &Path, name: &str, new: &str, text: &str) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        builder.mode(0o700);
        options.mode(0o600);
    }
    builder.recursive(true).create(dir)?;
    let temporary = dir.join(new);
    let mut file = options.create_new(true).write(true).open(&temporary)?;
    let written = file.write_all(text.as_bytes());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temporary, dir.join(name)));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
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
    fn compact_window_defaults_and_legacy_logo() {
        let settings = Settings::read("menu_bar_speeds = no\nsmall_opacity = 0\n");
        assert!(!settings.menu_bar_speeds && !settings.menu_bar_chart);
        assert!(!settings.small_snap && !settings.small_hover && !settings.small_auto_hide);
        assert_eq!(settings.small_opacity, 100);
        assert!(Settings::read("menu_bar_chart = yes\nmenu_bar_speeds = no\n").menu_bar_chart);
    }

    #[test]
    fn auto_update_requires_separate_consent() {
        assert!(!Settings::default().auto_update);
        for settings in [
            "look_for_new_versions = yes",
            "auto_update_homebrew = yes",
            "look_for_new_versions = yes\nauto_update_homebrew = 1",
        ] {
            assert!(!Settings::read(settings).auto_update);
        }
    }

    #[test]
    fn settings_survive_a_restart() {
        let settings = Settings {
            language: Some(Language::Urdu),
            appearance: Appearance::Dark,
            text_size: 115,
            keep_running: false,
            start_in_background: true,
            menu_bar_speeds: false,
            menu_bar_chart: true,
            panel_traffic: false,
            panel_quality: false,
            panel_order: PanelOrder::read("vpn,apps"),
            panel_vpn: false,
            panel_limit: false,
            panel_reveal_ip: true,
            panel_today: false,
            panel_apps: false,
            panel_pins: false,
            flow_motion: false,
            map_buffer: true,
            smart_alerts: true,
            menu_latency: true,
            menu_quality: true,
            menu_vpn: true,
            saved_filters: vec!["app:curl upload:>=1MB".to_owned()],
            panel_ip: false,
            small_snap: true,
            small_auto_hide: true,
            small_hover: true,
            small_opacity: 85,
            interval: 5000,
            battery_saver: true,
            span: 10,
            history_days: 7,
            travel_days: 30,
            active_only: true,
            pinned: ["Some = App".into()].into(),
            bits: true,
            site_names: true,
            privacy: true,
            check_ip_on_change: true,
            keep_events: true,
            monitor_outages: true,
            limit: Some(Limit { bytes: 5_000_000_000, renewal: Renewal::Monthly(31), metered_only: true }),
            alerts: Rules {
                muted: [("Some = App".to_owned(), 3600), ("Meet".to_owned(), i64::MAX)].into(),
                quiet_calls: true,
                quiet_nights: true,
                new_apps: true,
                behavior: true,
                long_uploads: true,
                heavy_use: Some(HEAVY_USE[1]),
                transfers: [("Some = App".into(), Transfer::default())].into(),
                app_limits: [("Some = App".to_owned(), 5), ("b".to_owned(), 6)].into(),
                new_ports: true,
                vpn_apps: ["Mail = X".to_owned(), "c".to_owned()].into(),
                calls: true,
                new_countries: true,
            },
            small_window: true,
            small_rows: 7,
            small_custom: true,
            small_split_rates: true,
            small_pin_selected: true,
            small_ping: true,
            small_rates_only: true,
            small_apps: vec!["Some = App".into(), "Mail".into()],
            profiles: Profiles::default(),
            fleet_favorites: vec!["web-01".into()],
            assistants: true,
            new_versions: true,
            auto_update: true,
        };
        assert_eq!(Settings::read(&settings.write()), settings);
        assert_eq!(Settings::read(&Settings::default().write()), Settings::default());
    }

    #[test]
    fn transfer_alerts_skip_invalid_rules_and_round_trip_app_names() {
        for value in ["x 1 5 a", "up 0 5 a", "up 1 0 a", "up 1 61 a", "up 1 1 ", "down 5 1", "both 1 1 a\0b"]
        {
            assert_eq!(Settings::read(&format!("transfer_alert = {value}")), Settings::default());
        }
        let text = "transfer_alert = both 100 60 Some = App\ntransfer_alert = down 500 1 Mail";
        let settings = Settings::read(text);
        assert_eq!(settings.alerts.transfers.len(), 2);
        assert_eq!(Settings::read(&settings.write()), settings);
        assert!(settings.write().contains(text.lines().next().unwrap()));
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
