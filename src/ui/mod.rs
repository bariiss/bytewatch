//! The window contents: state, input handling and drawing.
//!
//! This module knows nothing about the operating system. A platform window
//! feeds it `Event`s and shows the pixels it renders.

mod destinations;
mod events;
mod health;
mod host;
pub mod icon;
mod insights;
mod layout;
mod map_zoom;
mod navigation;
mod smart;
use navigation::Step;
mod menu;
mod network_watch;
mod notes;
mod notifications;
mod outages;
mod page;
mod pointer;
mod power;
mod profiles;
mod prompts;
#[cfg(any(target_os = "macos", test))]
pub(crate) mod quick_panel;
mod rows;
mod search;
mod shield;
mod small;
mod speed;
mod stream;
mod theme;
mod timeline;
mod transition;
mod travel;
mod updates;
mod view;

pub use host::{Diagnostics, Family, Host, IpInfo, Network};
pub use layout::MIN_SIZE;
pub use notes::{origin_text, state_text};
pub use speed::Speed;

use crate::alerts::{Alert, Kind, Rules, Watcher};
use crate::collect::{Notice, Pace, Update};
use crate::geo;
use crate::gfx::{Canvas, Color, Font, Image, Rect};
use crate::history::History;
use crate::i18n::{Language, Texts, fill};
use crate::lookup::Lookup;
use crate::mcp::{self, Desk, Facts, LimitUse};
use crate::model::{
    AppId, AppTraffic, Connection, Destination, Flow, Grouping, Model, OpenPort, Remote, SortBy, UNATTRIBUTED,
};
use crate::newest::{State as NewestState, Version};
use crate::origin::{self, Origins};
use crate::quota::{Level, Limit, Meter, Moment, Renewal};
use crate::remote::{Feed, Source};
use crate::settings::{Appearance, Folder, Settings};
use crate::units::Format;
use icon::Status;
use layout::{CONNECTION_ROW, Layout, MARGIN, ROW};
use menu::{Command, Item, Menu};
use page::{Action, Amount, Page, State};
use rows::{Choice, Row, Target, found_apps, programs};
use search::{Match, Search, destination_name, destination_query};
use std::collections::{BTreeSet, HashMap};
use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;
use theme::Theme;
use view::{Field, Frame, News, Usage, button_width, website_label};

pub const TITLE: &str = "Bytewatch";
pub const WEBSITE: &str = env!("CARGO_PKG_REPOSITORY");
pub const DOWNLOAD: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest");
pub const AUTHOR: &str = "Baris Dogu";
pub const DEFAULT_SIZE: (f32, f32) = (880.0, 720.0);

/// Longer than any name or address.
const LONGEST_QUERY: usize = 100;
/// Longer than any amount of data.
const LONGEST_AMOUNT: usize = 12;
/// Alerts that wait to be closed. The oldest are dropped first.
const MOST_ALERTS: usize = 20;
/// Seconds between two times that the used data is stored.
const SAVE_EVERY: f64 = 30.0;
/// A common size of small data plans, as a start.
const FIRST_LIMIT: Limit = Limit { bytes: 5_000_000_000, renewal: Renewal::Monthly(1), metered_only: false };

/// What the window shows about the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum View {
    Traffic,
    Quality,
    /// Programs that wait for connections.
    Ports,
}

impl View {
    const ALL: [Self; 3] = [Self::Traffic, Self::Quality, Self::Ports];

    fn next(self) -> Self {
        match self {
            Self::Traffic => Self::Quality,
            Self::Quality => Self::Ports,
            Self::Ports => Self::Traffic,
        }
    }

    fn name(self, texts: &Texts) -> &'static str {
        match self {
            Self::Traffic => texts.traffic,
            Self::Quality => texts.quality,
            Self::Ports => texts.ports,
        }
    }

    fn columns(self, texts: &Texts) -> Vec<(SortBy, &'static str)> {
        let name = (SortBy::Name, texts.app);
        match self {
            Self::Traffic => vec![
                name,
                (SortBy::Download, texts.download),
                (SortBy::Upload, texts.upload),
                (SortBy::Total, texts.session_total),
            ],
            Self::Ports => {
                vec![name, (SortBy::Port, texts.port_number), (SortBy::Reach, texts.reachable_from)]
            }
            Self::Quality => vec![
                name,
                (SortBy::Latency, texts.latency),
                (SortBy::Variation, texts.varies_by),
                (SortBy::Resent, texts.sent_again),
            ],
        }
    }

    /// Starts with the most interesting rows.
    fn first_sort(self) -> SortBy {
        match self {
            Self::Traffic => SortBy::Total,
            Self::Quality => SortBy::Latency,
            Self::Ports => SortBy::Reach,
        }
    }
}

/// What the rows of the traffic view stand for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Apps,
    Countries,
    Networks,
}

impl Group {
    fn grouping(self) -> Option<Grouping> {
        match self {
            Self::Apps => None,
            Self::Countries => Some(Grouping::Countries),
            Self::Networks => Some(Grouping::Networks),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Press(f32, f32),
    Lift(f32, f32),
    Release(f32),
    PointerMoved(f32, f32),
    PointerLeft,
    Click(f32, f32),
    /// With the button that opens a menu.
    RightClick(f32, f32),
    /// Positive values move towards the end of the list.
    Scroll(f32),
    Key(Key),
    /// Typed or pasted.
    Text(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    ScreenSharing,
    Commands,
    Space,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Enter,
    Backspace,
    /// Switches between the views.
    Tab,
    /// The system's shortcut for searching.
    Find,
    /// The system's shortcut for the settings.
    Settings,
    /// Switches between the full and the small window.
    Small,
    /// The system's shortcut for copying.
    Copy,
    /// Opens the menu of the chosen row.
    Menu,
}

/// Later ones include what the earlier ones ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Response {
    Nothing,
    /// The user pressed a place that moves the window. Draw it again too.
    MoveWindow,
    Redraw,
    /// Resize from the bottom edge, keeping the top and width fixed.
    ResizeSmall,
    /// The user pressed the notice button (see `Notice::action`).
    RequestAccess,
    #[cfg(target_os = "macos")]
    FullScreen,
    /// The user wants to see `WEBSITE`.
    OpenWebsite,
    /// The user wants to see `DOWNLOAD`.
    OpenDownload,
    /// The user wants to read the file at `App::steps`.
    OpenSteps,
    /// The user wants `App::subject` in the clipboard.
    Copy,
    /// The user wants to see the file `App::subject` in its folder.
    ShowInFolder,
    /// Open a save dialog with a proposed filename and return the request ID.
    SaveHistory(&'static str, u64),
    /// Language, colors, the menu bar item or the kind of window may be
    /// different now.
    SettingsChanged,
}

/// Loads and keeps the icons of apps.
pub struct Icons {
    load: fn(&str) -> Option<Image>,
    known: HashMap<String, Option<Image>>,
}

impl Icons {
    fn get(&mut self, path: &str) -> Option<&Image> {
        /// Drawn icons to keep. Another computer could make up paths without end.
        const MOST: usize = 5000;
        if !self.known.contains_key(path) {
            if self.known.len() >= MOST {
                self.known.clear();
            }
            self.known.insert(path.to_owned(), (self.load)(path));
        }
        self.known[path].as_ref()
    }
}

/// Where a click on some part of the window leads.
#[derive(Clone, Debug, PartialEq)]
enum Link {
    Timeline(u64, u64),
    PublicIp,
    ShowAllApps,
    Insights,
    Settings,
    App(AppId),
    /// Shows or hides the ways a program was started.
    Ways(String),
    /// To the apps that reach a country, network or other place.
    Destination(Destination),
    /// To the field for the daily limit of the app that is shown.
    AppLimit,
    /// Turns the alert for the app that is shown on or off.
    VpnAlert,
    Group(Group),
    /// Switches the countries view between its chart and its map.
    CountryMap(bool),
    MapZoom(map_zoom::Action),
    MapDirection(map_zoom::Direction),
    Paths,
    OpenStream,
    PickOrigin,
    StreamButton(stream::Control),
    CountrySwitchBackground,
    Alert(Option<u64>),
    CloseAlert(Option<u64>),
    CheckVersions,
    CopyCommand,
    InstallUpdate(Version),
    UpdateDetails,
    DismissUpdate,
    OpenDownload,
}

/// The settings while they are open.
#[derive(Debug, Default)]
struct OpenPage {
    query: String,
    finding: bool,
    timeline: timeline::Filter,
    transfer_app: Option<String>,
    confirm: Option<Action>,
    monitors: page::monitors::Monitors,
    inspector: Option<Box<(crate::model::AppId, crate::model::Connection)>>,
    processes: page::processes::Report,
    speed_test: Option<speed::Worker>,
    /// Stable control indices even if another program starts during a click.
    small_choices: Vec<String>,
    picker: small::Picker,
    /// The user has asked to pick apps but hasn't selected one yet.
    needs_app: bool,
    days: Option<u8>,
    history: page::history::Report,
    travel: travel::Report,
    report: Option<Action>,
    /// Return to Settings only for reports opened from there.
    parent: Option<Box<OpenPage>>,
    scroll: f32,
    listing_languages: bool,
    /// Amount that is being typed.
    editing: Option<(Amount, String)>,
}

impl OpenPage {
    fn settings_parent(self) -> Option<Box<Self>> {
        if self.report.is_none() { Some(Box::new(self)) } else { self.parent }
    }

    fn include_apps(&mut self, model: &Model) {
        // Append arrivals so an update between drawing and clicking cannot
        // change which program is under the pointer.
        let mut added: BTreeSet<_> = model.apps.keys().map(|id| &id.name).collect();
        for name in &self.small_choices {
            added.remove(name);
        }
        self.small_choices.extend(added.into_iter().cloned());
    }
}

#[derive(Debug, Default)]
enum IpCheck<T> {
    #[default]
    Idle,
    Waiting(std::sync::mpsc::Receiver<(Option<T>, Moment)>),
    Finished(Option<T>, Moment),
}

impl<T: Send + 'static> IpCheck<T> {
    fn start(now: fn() -> Moment, lookup: impl FnOnce() -> Option<T> + Send + 'static) -> Self {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || send.send((lookup(), now())));
        Self::Waiting(receive)
    }

    fn poll(&mut self, now: fn() -> Moment) {
        if let Self::Waiting(receiver) = self {
            let (result, at) = match receiver.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(_) => (None, now()),
                Ok(info) => info,
            };
            *self = Self::Finished(result, at);
        }
    }
}

/// The app list we can go back to while inspecting live, session-wide connections.
struct SavedRange {
    snapshot: Model,
    range: (f64, f64),
    sort: (SortBy, bool),
}

pub struct App {
    canvas: Canvas,
    transition: transition::Transition,
    // The menu bar draws at 2x even on a 1x display. Sharing the window's
    // canvas would evict its glyphs and consume its frame buffer on every tick.
    status_canvas: Canvas,
    host: Host,
    settings: Settings,
    pace: Pace,
    power: power::Watch,
    language: Language,
    /// What "same as system" means here.
    system_language: Language,
    sharing: bool,
    /// Languages that can be drawn on this system.
    languages: Vec<Language>,
    /// Use of the data limit, if there is one.
    meter: Option<Meter>,
    watcher: Watcher,
    /// What the user has not closed yet, the newest last.
    alerts: Vec<notifications::Card>,
    events: events::Events,
    history: History,
    travel: travel::Store,
    last_sample: Option<(Moment, std::time::Instant)>,
    drag: Option<f64>,
    /// Grip offset in logical points and the last visible row count. Hover
    /// can temporarily display more rows than the user's saved height.
    small_drag: Option<(f32, u8)>,
    small_scroll: f32,
    small_list: small::List,
    profile_watch: profiles::Watch,
    /// Age of the right edge and width of the zoomed chart.
    range: Option<(f64, f64)>,
    // Local time of the last sample when the drag began, not when the app was opened.
    chart_clock: Option<i64>,
    saved_range: Option<Box<SavedRange>>,
    /// Seconds since the used data was stored.
    unsaved: f64,
    /// Runs only while the user wants site names.
    lookup: Option<Lookup<IpAddr, String>>,
    /// Who made the programs.
    origins: Origins,
    /// Takes the questions of AI assistants while the user allows it.
    desk: Option<Desk>,
    updates: updates::Updates,
    /// The connection to another computer, until measuring starts.
    feed: Option<Feed>,
    // Session only. Reopening the page must not repeat external requests.
    ip: [IpCheck<IpInfo>; 2],
    previous_public: [Option<IpAddr>; 2],
    network_watch: network_watch::Watch,
    outages: outages::Monitor,
    health: health::Health,
    insights: insights::Insights,
    smart: smart::Watch,
    network: IpCheck<Network>,
    diagnostics: IpCheck<Diagnostics>,
    speeds: speed::Results,
    page: Option<OpenPage>,
    /// Areas of the last frame that lead somewhere.
    links: Vec<(Rect, Link)>,
    /// How much larger than usual everything is.
    zoom: f32,
    icons: Icons,
    live: Model,
    /// Snapshot shown while paused; measuring continues in `live`.
    frozen: Option<Model>,
    notice: Option<Notice>,
    /// Whether data costs money on the current network.
    metered: bool,
    pub(crate) full_screen: bool,
    view: View,
    group: Group,
    app_map: Option<destinations::SavedConnections>,
    exact_apps: Option<(Grouping, Destination)>,
    exact_connections: Option<(Grouping, Destination)>,
    /// Whether the countries view shows the map instead of the chart.
    country_map: bool,
    paths: bool,
    // Manual map coordinates are local to this session and never saved.
    map_pin: Option<(f32, f32)>,
    stream: Option<stream::Stream>,
    map_buffer: Option<stream::Stream>,
    resume_map: Option<(map_zoom::Zoom, map_zoom::Direction)>,
    map_zoom: map_zoom::Zoom,
    navigation: map_zoom::Navigation,
    map_drag: Option<map_zoom::Drag>,
    sort: SortBy,
    descending: bool,
    browsing: navigation::History,
    /// App whose chart and connections are shown.
    selected: Option<Choice>,
    /// Programs whose ways to start are listed.
    open: BTreeSet<String>,
    about: bool,
    /// When the platform finished copying and whether it succeeded.
    copy_result: Option<(std::time::Instant, bool)>,
    save_error: bool,
    /// The row that the keyboard or the right button chose.
    cursor: Option<Target>,
    row_order: rows::Order,
    menu: Option<Menu>,
    /// What the last response is about.
    subject: String,
    /// Search words for the app list and for the connections of one app.
    app_query: String,
    connection_query: String,
    /// Whether the search field has the keyboard.
    searching: bool,
    /// Daily limit of the shown app while it is being typed.
    typed_limit: Option<String>,
    scroll: f32,
    press: Option<pointer::Press>,
    pointer: Option<(f32, f32)>,
    size: (f32, f32),
}

impl App {
    pub fn new(font: Font, host: Host) -> Self {
        let canvas = Canvas::new(font, host.draw_text);
        let mut languages = Language::ALL.to_vec();
        languages.retain(|language| {
            canvas.can_draw(language.name())
                && language.texts().all().iter().all(|(_, text)| canvas.can_draw(text))
        });
        let system_language = Language::best(&host.languages);
        let system_language =
            if languages.contains(&system_language) { system_language } else { Language::English };
        let settings_file = settings_file(&host);
        let mut stored_settings = host.folder.load(settings_file);
        let fallback = stored_settings.is_empty();
        if fallback {
            stored_settings = host.folder.load(Folder::SETTINGS);
        }
        let mut settings = Settings::read(&stored_settings);
        if host.remote.is_some() {
            settings.fleet_favorites.clear();
            settings.profiles.automatic = false;
            if fallback {
                settings.profiles = Default::default();
                settings.small_apps.clear();
                settings.small_custom = false;
            }
            settings.auto_update = false;
            settings.history_days = 0;
            settings.travel_days = 0;
            settings.keep_events = false;
            settings.monitor_outages = false;
            // The window about this computer takes care of these.
            (settings.limit, settings.alerts) = (None, Rules::default());
            (settings.assistants, settings.new_versions, settings.small_window) = (false, false, false);
        }
        settings.language = settings.language.filter(|language| languages.contains(language));
        let now = (host.now)();
        let stored = Meter::read(&host.folder.load(Folder::USAGE));
        let meter = settings.limit.map(|_| stored.unwrap_or_else(|| Meter::new(now)));
        let (watcher, history) = if host.remote.is_some() {
            (Watcher::default(), History::default())
        } else {
            (
                Watcher::read(&host.folder.load(Folder::ALERTS)),
                History::load(&host.folder, settings.history_days, now),
            )
        };
        let (events, outages) = if host.remote.is_some() {
            (events::Events::default(), outages::Monitor::default())
        } else {
            (
                events::Events::local(&host.folder, settings.keep_events),
                outages::Monitor::local(&host.folder, settings.keep_events),
            )
        };
        let mut this = Self {
            status_canvas: canvas.sibling(),
            transition: Default::default(),
            canvas,
            origins: Origins::new(host.origins),
            icons: Icons { load: host.icon, known: HashMap::new() },
            host,
            settings,
            sharing: false,
            pace: Pace::default(),
            power: power::Watch::default(),
            language: system_language,
            system_language,
            languages,
            meter,
            watcher,
            alerts: Vec::new(),
            events,
            history,
            travel: travel::Store::default(),
            last_sample: None,
            drag: None,
            small_drag: None,
            small_scroll: 0.,
            small_list: small::List::default(),
            profile_watch: profiles::Watch::default(),
            range: None,
            chart_clock: None,
            saved_range: None,
            unsaved: 0.0,
            lookup: None,
            desk: None,
            updates: updates::Updates::default(),
            feed: None,
            ip: [IpCheck::Idle, IpCheck::Idle],
            previous_public: [None; 2],
            network_watch: network_watch::Watch::default(),
            outages,
            health: health::Health::default(),
            insights: insights::Insights::default(),
            smart: smart::Watch::default(),
            network: IpCheck::Idle,
            diagnostics: IpCheck::Idle,
            speeds: speed::Results::default(),
            page: None,
            links: Vec::new(),
            zoom: 1.0,
            live: Model::default(),
            frozen: None,
            notice: None,
            metered: false,
            full_screen: false,
            view: View::Traffic,
            group: Group::Apps,
            app_map: None,
            exact_apps: None,
            exact_connections: None,
            country_map: false,
            paths: false,
            map_pin: None,
            stream: None,
            map_buffer: None,
            resume_map: None,
            map_zoom: map_zoom::Zoom::default(),
            navigation: map_zoom::Navigation::default(),
            map_drag: None,
            sort: View::Traffic.first_sort(),
            descending: true,
            browsing: Default::default(),
            selected: None,
            open: BTreeSet::new(),
            about: false,
            copy_result: None,
            save_error: false,
            cursor: None,
            row_order: rows::Order::default(),
            menu: None,
            subject: String::new(),
            app_query: String::new(),
            connection_query: String::new(),
            searching: false,
            typed_limit: None,
            scroll: 0.0,
            press: None,
            pointer: None,
            size: DEFAULT_SIZE,
        };
        this.apply_settings();
        this
    }

    /// A window about another computer.
    pub fn watching(font: Font, host: Host, feed: Feed) -> Self {
        let host = host.watching(feed.host(), feed.hides_system_ports());
        Self { feed: Some(feed), ..Self::new(font, host) }
    }

    /// Whether the window shows another computer.
    pub fn is_remote(&self) -> bool {
        self.host.remote.is_some()
    }

    /// Of the window.
    pub fn title(&self) -> String {
        match &self.host.remote {
            Some(_) if self.settings.privacy || self.sharing => {
                format!("{} – {TITLE}", self.texts().over_ssh)
            }
            Some(computer) => format!("{computer} – {TITLE}"),
            None => TITLE.to_owned(),
        }
    }

    /// Where the measurements come from.
    pub fn source(&mut self) -> Source {
        self.feed.take().map_or_else(|| Source::ThisComputer(self.pace.clone()), Source::Other)
    }

    fn remember_network(&mut self, now: Moment, message: &str) {
        self.events.record(now, events::Category::Network, message.into(), None, None);
        self.events.save();
    }

    /// Adds a measurement. Returns what the user should be told right away.
    pub fn update(&mut self, update: Update) -> Vec<String> {
        self.update_with_events(update).into_iter().map(|(text, _)| text).collect()
    }

    pub(crate) fn update_with_events(&mut self, update: Update) -> Vec<(String, Option<u64>)> {
        self.transition.dirty = true;
        self.update_power(false);
        self.poll_network(true);
        self.poll_outages();
        let mut messages = Vec::new();
        // Administrator rights here do not help over there.
        let helps = |notice: &Notice| !self.is_remote() || notice.action(self.texts()).is_none();
        let previous = self.notice;
        self.notice = update.notice.filter(helps);
        let now = (self.host.now)();
        if previous != self.notice
            && let Some(notice) = self.notice
        {
            self.remember_network(now, notice.text(self.texts()));
        }
        if self.notice == Some(Notice::ConnectionLost) {
            return Vec::new(); // The last numbers stay.
        }
        if previous == Some(Notice::ConnectionLost) {
            if let Some((_, then)) = self.last_sample {
                self.live.gap(then.elapsed().as_secs_f64() - update.seconds);
            }
            self.events.forget_samples();
            self.remember_network(now, self.texts().reconnected);
        }
        self.record_travel(&update.reading, now);
        if !self.is_remote() && self.settings.history_days > 0 {
            self.history.record(&update.reading, now);
            self.refresh_history(now);
        }
        self.record_stream(now, &update.reading, update.seconds);
        let sample = self.live.measured + update.seconds.max(0.001);
        self.network_transitions(now, sample, &update.reading);
        self.last_sample = Some((now, std::time::Instant::now()));
        self.unsaved += update.seconds;
        self.metered = update.reading.metered;
        if let (Some(meter), Some(limit)) = (&mut self.meter, self.settings.limit) {
            let news = meter.record(&update.reading, limit, now, &self.host.boot);
            messages.extend(news.and_then(|level| self.limit_text(level)));
        }
        let rules = &self.settings.alerts;
        let mut alerts = self.watcher.record(&update.reading, update.seconds, rules, now);
        messages.extend(
            alerts
                .iter()
                .map(|alert| notes::alert_text(alert, self.language, &self.units(), self.settings.privacy)),
        );
        let counting = self.meter.is_some() || !self.settings.alerts.app_limits.is_empty();
        if self.watcher.take_changed() || !messages.is_empty() || (counting && self.unsaved >= SAVE_EVERY) {
            self.save_usage();
        }
        self.update_processes(&update);
        if !self.is_remote() && !self.settings.privacy {
            self.health.record(now, &update.reading);
        }
        let was_slow = self.live.diagnosis.finding().is_problem();
        let analyze = !self.is_remote() && !self.settings.privacy && !self.sharing;
        if analyze {
            self.insights.record(&update.reading);
            if self.settings.smart_alerts {
                self.smart.observe(now, &update.reading, self.insights.foreground);
            }
        }
        self.live.apply_at(update.reading, update.seconds, Some(now));
        if analyze {
            self.update_spike();
            if self.settings.smart_alerts {
                let first = alerts.len();
                self.smart_messages(now, &mut alerts);
                messages.extend(
                    alerts[first..]
                        .iter()
                        .map(|alert| notes::alert_text(alert, self.language, &self.units(), false)),
                );
            }
        }
        self.refresh_inspector();
        self.follow_profile();
        self.quality_transition(now, was_slow);
        if let Some(open) = &mut self.page
            && open.report == Some(Action::SmallOptions)
        {
            open.include_apps(&self.live);
        }
        if !self.is_remote() {
            self.origins.update(self.live.programs()); // The files are on this computer.
        }
        if let Some(alert) = self.watcher.call(&self.live, update.seconds, &self.settings.alerts) {
            messages.push(notes::alert_text(&alert, self.language, &self.units(), self.settings.privacy));
            alerts.push(alert);
        }
        let events = self.deliver_alerts(now, alerts, &mut messages);
        self.look_for_new_version(now.number());
        if let Some(lookup) = &self.lookup {
            let found = lookup.found();
            self.live.name_sites(&found);
            if let Some(frozen) = &mut self.frozen {
                frozen.name_sites(&found);
            }
        }
        if let Some(desk) = &self.desk {
            desk.answer(|| self.facts());
        }
        if self.sharing {
            return Vec::new();
        }
        debug_assert_eq!(messages.len(), events.len());
        messages.into_iter().zip(events).collect()
    }

    /// What assistants can ask about.
    fn facts(&self) -> Facts<'_> {
        let limit = self.settings.limit.zip(self.meter.as_ref()).map(|(limit, meter)| LimitUse {
            limit,
            used: meter.used(),
            renews_on: limit.renewal.next((self.host.now)().date),
        });
        Facts {
            model: &self.live,
            by_app: true,
            notice: self.notice,
            metered: self.metered,
            limit,
            hides_system: self.host.hides_system_ports,
            origin: self.origins.known(),
        }
    }

    fn save_usage(&mut self) {
        if self.is_remote() {
            return; // The files are about this computer.
        }
        self.unsaved = 0.0;
        if let Some(meter) = &self.meter
            && let Err(error) = self.host.folder.save(Folder::USAGE, &meter.write())
        {
            eprintln!("bytewatch: cannot store the used data: {error}");
        }
        match self.watcher.write(&self.settings.alerts) {
            Some(text) => {
                if let Err(error) = self.host.folder.save(Folder::ALERTS, &text) {
                    eprintln!("bytewatch: cannot store the alerts: {error}");
                }
            }
            None => self.host.folder.delete(Folder::ALERTS),
        }
    }

    /// Stores what is not stored yet. Call this before the program ends.
    pub fn close(&mut self) {
        self.stop_monitors();
        self.desk = None;
        if !self.is_remote() {
            self.history.save();
            if !self.settings.privacy {
                self.travel.save();
            }
        }
        self.save_usage();
    }

    fn limit_text(&self, level: Level) -> Option<String> {
        let (meter, limit) = (self.meter.as_ref()?, self.settings.limit?);
        match level {
            Level::Fine => None,
            Level::Near => {
                let share = self.units().share(meter.used() as f64 / limit.bytes.max(1) as f64);
                Some(fill(self.texts().limit_near, &[&share]))
            }
            Level::Reached => Some(self.texts().limit_reached.to_owned()),
        }
    }

    /// Used and allowed data, for a menu.
    pub fn limit_summary(&self) -> Option<String> {
        let (meter, limit) = (self.meter.as_ref()?, self.settings.limit?);
        let [used, limit] = [meter.used(), limit.bytes].map(|bytes| self.units().bytes(bytes as f64));
        Some(format!("{}: {}", self.texts().data_limit, fill(self.texts().used_of, &[&used, &limit])))
    }

    /// Texts in the language of the user.
    pub fn texts(&self) -> &'static Texts {
        self.language.texts()
    }

    fn units(&self) -> Format {
        Format { bits: self.settings.bits, ..self.texts().units }
    }

    /// Whether anything can happen that the user wants to be told about.
    pub fn wants_notifications(&self) -> bool {
        self.settings.limit.is_some() || self.settings.alerts.any() || self.settings.smart_alerts
    }

    /// Whether an icon leads to the program while it has no window. On some systems
    /// that can change at any time.
    pub fn set_status_item(&mut self, exists: bool) {
        self.host.has_status_item = exists;
    }

    /// Both speeds in one line, if the system can show text next to the icon and the
    /// user wants that.
    pub fn status_label(&self) -> Option<String> {
        let (units, rate) = (self.units(), self.live.overall.rate);
        let wanted = self.host.status_item_has_text && self.settings.menu_bar_speeds;
        wanted.then(|| format!("↓ {}  ↑ {}", units.rate(rate.rx), units.rate(rate.tx)))
    }

    /// Whether the window is the small one that stays on top.
    pub fn is_small(&self) -> bool {
        self.settings.small_window
    }

    pub(crate) fn small_options(&self) -> bool {
        self.page.as_ref().is_some_and(|open| open.report == Some(Action::SmallOptions))
    }

    fn show_report(&mut self, action: Action) {
        let parent = self.page.take().and_then(OpenPage::settings_parent);
        self.show_settings();
        self.page = Some(OpenPage { report: Some(action), parent, ..OpenPage::default() });
    }

    fn close_page(&mut self) -> Response {
        let response = if self.is_small() && self.small_options() && self.settings.small_rates_only {
            self.small_drag = None;
            Response::ResizeSmall
        } else {
            Response::Redraw
        };
        self.page = self.page.take().and_then(|open| open.parent).map(|page| *page);
        self.links.clear();
        self.pointer = None;
        response
    }

    /// Size of the small window in logical points.
    pub fn small_size(&self) -> (f32, f32) {
        let zoom = self.settings.text_size as f32 / 100.0;
        let height = if self.settings.small_rates_only && !self.small_options() {
            small::RATES_HEIGHT
        } else {
            small::height(self.visible_small_rows())
        };
        (small::WIDTH * zoom, height * zoom)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn small_presentation(&self) -> (bool, f64) {
        (self.settings.small_snap, f64::from(self.settings.small_opacity) / 100.)
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn small_auto_hide(&self) -> bool {
        self.settings.small_auto_hide
            && self.settings.small_window
            && !self.small_options()
            && self.small_drag.is_none()
    }

    /// The handle must not change hit testing, scroll position or the number of visible rows.
    #[cfg(target_os = "macos")]
    pub(crate) fn edge_handle(&mut self, width: usize, height: usize, scale: f32, dark: bool) -> &[u32] {
        let theme = self.theme(dark);
        let canvas = &mut self.status_canvas;
        canvas.begin(width, height, scale, theme.surface);
        let (x, y) = (width as f32 / (2. * scale), height as f32 / (2. * scale));
        icon::draw(canvas, (x - 14., y - 14.), 28., scale);
        for dx in [-23., 23.] {
            canvas.rounded_rect(Rect::new(x + dx - 4., y - 1.5, 8., 3.), 1.5, theme.muted, 0.6);
        }
        &canvas.pixels
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub(crate) fn resizing_small(&self) -> bool {
        self.small_drag.is_some()
    }

    /// Keep the header buttons and grip still when the pointer approaches them.
    #[cfg(target_os = "macos")]
    pub(crate) fn small_hover_height(&self, y: f32) -> Option<f32> {
        let settings = &self.settings;
        let zoom = settings.text_size as f32 / 100.;
        let visible = self.visible_small_rows();
        let rows = (visible + 3).min(crate::settings::MAX_SMALL_ROWS);
        let body = 34.0..small::grip(small::height(visible)).y;
        (settings.small_hover
            && !settings.small_rates_only
            && settings.small_window
            && !self.small_options()
            && self.small_drag.is_none()
            && body.contains(&(y / zoom))
            && rows > visible)
            .then(|| small::height(rows) * zoom)
    }

    /// Chooses the kind of window. The system has to follow.
    pub fn show_small(&mut self, small: bool) -> Response {
        if self.settings.small_window == small && !self.small_options() {
            return Response::Redraw;
        }
        // Takes over what was being typed.
        self.finish_editing();
        self.finish_typed_limit();
        self.links.clear();
        self.map_drag = None;
        self.navigation.cancel_click();
        if small {
            self.suspend_map();
        }
        self.settings.small_window = small;
        self.small_list = small::List::default();
        self.profile_watch.held_rows = None;
        self.small_drag = None;
        if small {
            self.leave_range();
            self.frozen = None; // There is nothing to continue with.
        }
        self.page = None;
        self.about = false;
        self.menu = None;
        self.pointer = None;
        self.change_settings()
    }

    pub(crate) fn starts_in_background(&self) -> bool {
        !self.is_remote() && self.settings.start_in_background
    }

    /// Whether to go on after the window was closed.
    pub fn keeps_running(&self) -> bool {
        self.host.has_status_item && self.settings.keep_running
    }

    /// Whether to use dark colors, given what the system uses.
    pub fn is_dark(&self, system: bool) -> bool {
        match self.settings.appearance {
            Appearance::System => system,
            Appearance::Light => false,
            Appearance::Dark => true,
        }
    }

    /// Whether everything is mirrored.
    pub fn is_rtl(&self) -> bool {
        self.language.is_rtl()
    }

    fn apply_settings(&mut self) {
        if !self.settings.map_buffer || self.settings.privacy || self.is_remote() || self.sharing {
            self.map_buffer = None;
        }
        if !self.settings.smart_alerts || self.settings.privacy || self.is_remote() || self.sharing {
            self.smart = smart::Watch::default();
            self.alerts.retain(|card| {
                !matches!(
                    card.alert.kind,
                    Kind::UploadSpike(_)
                        | Kind::BackgroundUpload(_)
                        | Kind::RepeatedOutages(_)
                        | Kind::VpnChange(_)
                )
            });
        }
        self.press = None;
        self.cancel_transition();
        if self.settings.privacy || self.is_remote() {
            self.stream = None;
            self.resume_map = None;
            self.browsing.forget_private();
            self.paths = false;
            self.map_pin = None;
        }
        self.poll_profile_network();
        if self.settings.privacy || !self.settings.monitor_outages || self.is_remote() {
            self.outages.pause();
        }
        if !self.is_remote() {
            let now = (self.host.now)();
            self.events.set_enabled(self.settings.keep_events);
            self.outages.set_retention(self.settings.keep_events);
            self.settings.alerts.muted.retain(|_, until| *until > now.number());
            self.history.set_days(self.settings.history_days, now);
            self.configure_travel(now);
            self.refresh_history(now);
        }
        self.language = self.settings.language.unwrap_or(self.system_language);
        if let Some((_, destination)) = self.exact_apps {
            self.app_query = destination_query(&destination, self.language);
        }
        if let Some((_, destination)) = self.exact_connections {
            self.connection_query = destination_query(&destination, self.language);
        }
        self.update_power(true);
        match (&self.lookup, self.settings.site_names) {
            (None, true) => self.lookup = Some(Lookup::start(4, self.host.site_name)),
            (_, false) => self.lookup = None,
            _ => {}
        }
        match (&self.desk, self.settings.assistants, &self.host.folder.0) {
            (None, true, Some(folder)) => self.desk = Some(Desk::open(folder)),
            (_, false, _) => self.desk = None,
            _ => {}
        }
        self.configure_updates();
        match (&self.meter, self.settings.limit) {
            (None, Some(_)) => self.meter = Some(Meter::new((self.host.now)())),
            (Some(_), None) => {
                self.meter = None;
                self.host.folder.delete(Folder::USAGE);
            }
            _ => {}
        }
        self.watcher.follow(&self.settings.alerts, (self.host.now)());
        if self.watcher.take_changed() {
            self.save_usage();
        }
    }

    fn model(&self) -> &Model {
        self.frozen.as_ref().unwrap_or(&self.live)
    }

    fn layout(&self) -> Layout {
        let texts = self.texts();
        let tabs = View::ALL.map(|view| self.canvas.text_width(view.name(texts), 12.5) + 28.0);
        let finding = if self.view == View::Quality && self.selected.is_some() {
            // Use the diagnosis row for the app identity and the way back.
            notes::finding_height(1)
        } else {
            notes::finding_height(self.finding_lines().len())
        };
        let mut size = self.size;
        if self.is_small() && self.small_options() {
            // The list, scrollbar and hit testing all end above the resize grip.
            size.1 = small::grip(size.1).y;
        }
        let mut layout = Layout::new(
            size,
            tabs,
            self.view != View::Ports,
            finding,
            self.is_rtl(),
            self.zoom,
            self.full_screen,
        );
        if self.small_options() {
            layout.search = if self.is_small() { small::search() } else { small::full_search(size.0) };
            layout.page_top = layout.search.bottom() + if self.is_small() { 5. } else { 10. };
        }
        layout
    }

    /// Why the connection is slow, for the quality view.
    fn finding_lines(&self) -> Vec<String> {
        if self.view != View::Quality || self.selected.is_some() {
            return Vec::new();
        }
        let text = notes::state_text(self.model(), self.texts(), &self.units());
        let room = self.size.0 - 2.0 * MARGIN - notes::FINDING_PADDING;
        let mut lines = self.canvas.wrap(&text, notes::FINDING_TEXT, room);
        if lines.len() > 2 {
            let rest = lines.split_off(1).join(" ");
            lines.push(self.canvas.elide(&rest, notes::FINDING_TEXT, room));
        }
        lines
    }

    /// From a place in the window to one in the layout.
    fn locate(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (x / self.zoom, y / self.zoom);
        (if self.is_rtl() { self.size.0 - x } else { x }, y)
    }

    /// A wheel event can arrive without a preceding mouse move, for example
    /// after the window changes size. Do not synthesize a drag to that point.
    pub(crate) fn scroll_position(&mut self, x: f32, y: f32) {
        self.pointer = Some(self.locate(x, y));
    }

    pub(crate) fn window_hidden(&mut self) {
        self.press = None;
        self.pointer = None;
        self.small_drag = None;
        if let Some(open) = &mut self.page {
            open.picker.drag = None;
        }
        self.small_list = small::List::default();
        self.cancel_transition();
    }

    pub fn handle(&mut self, event: Event) -> Response {
        let response = self.pointer_event(event);
        self.transition.dirty |= response != Response::Nothing;
        response
    }

    fn handle_event(&mut self, event: Event) -> Response {
        if event == Event::Key(Key::ScreenSharing) {
            self.window_hidden();
            self.sharing = !self.sharing;
            self.smart = smart::Watch::default();
            self.map_buffer = None;
            self.insights = insights::Insights::default();
            self.map_pin = None;
            self.stream = None;
            self.resume_map = None;
            self.browsing.forget_private();
            self.menu = None;
            self.navigation.cancel_click();
            self.map_drag = None;
            if self.drag.take().is_some() {
                self.frozen = None;
            }
            self.links.clear();
            return Response::SettingsChanged;
        }
        if self.sharing {
            return Response::Nothing;
        }
        if self.stream_visible() {
            return self.handle_stream(self.place(event));
        }
        if matches!(event, Event::Release(_)) && self.small_drag.take().is_some() {
            return self.change_settings();
        }
        if let Event::Release(x) = event {
            if let Some(response) = self.finish_map_drag(x / self.zoom) {
                return response;
            }
            if let Some(response) = self.finish_reorder() {
                return response;
            }
            let Some(start) = self.drag.take() else { return Response::Nothing };
            let end = self.chart_age(x / self.zoom);
            if let Some(model) = &mut self.frozen
                && (start - end).abs() > 0.1
                && let Some(span) = model.zoom(start.min(end), start.max(end))
            {
                self.range = Some((start.min(end), span));
                self.start_list();
            } else {
                self.frozen = None;
            }
            return Response::Redraw;
        }
        if !matches!(event, Event::PointerMoved(..)) {
            self.map_drag = None;
            if !matches!(event, Event::Click(..)) {
                self.navigation.cancel_click();
            }
        }
        if self.drag.is_some() && !matches!(event, Event::PointerMoved(..)) {
            self.leave_range();
        }
        let event = self.place(event);
        let moves = matches!(event, Event::Click(x, y) if self.is_title_bar((x, y)));
        let response = self.handle_placed(event);
        if moves && response <= Response::Redraw { Response::MoveWindow } else { response }
    }

    fn chart_age(&self, x: f32) -> f64 {
        let plot = self.layout().plot;
        (f64::from(plot.right() - x) / f64::from(plot.w)).clamp(0., 1.) * f64::from(self.settings.span) * 60.
    }

    fn leave_range(&mut self) {
        self.chart_clock = None;
        self.saved_range = None;
        if self.range.take().is_some() || self.drag.is_some() {
            self.drag = None;
            self.frozen = None;
        }
    }

    /// Whether a click there moves the window. Only macOS needs that from us, where
    /// our first row is in the title bar.
    fn is_title_bar(&self, at: (f32, f32)) -> bool {
        if !cfg!(target_os = "macos") || self.is_small() || self.about || self.menu.is_some() {
            return false;
        }
        let layout = self.layout();
        let is_control = if self.page.is_some() {
            let width = self.button_width(self.texts().done);
            layout.done_button(width).contains(at)
                || (self.page.as_ref().is_some_and(|p| p.report.is_none())
                    && layout.settings_search(width).contains(at))
        } else {
            layout.search.contains(at) || (0..View::ALL.len()).any(|index| layout.tab(index).contains(at))
        };
        layout.title_bar().contains(at) && !is_control
    }

    /// Turns positions in the window into positions in the layout.
    fn place(&self, event: Event) -> Event {
        match event {
            Event::PointerMoved(x, y) => {
                let (x, y) = self.locate(x, y);
                Event::PointerMoved(x, y)
            }
            Event::Click(x, y) => {
                let (x, y) = self.locate(x, y);
                Event::Click(x, y)
            }
            Event::RightClick(x, y) => {
                let (x, y) = self.locate(x, y);
                Event::RightClick(x, y)
            }
            Event::Scroll(by) => Event::Scroll(by / self.zoom),
            other => other,
        }
    }

    fn handle_placed(&mut self, event: Event) -> Response {
        if !self.about
            && let Some(response) = self.handle_prompt(event)
        {
            return response;
        }
        if self.is_small() {
            return self.handle_small(event);
        }
        if self.about {
            // Keep the underlying search, chart selection and editor intact.
            match event {
                Event::PointerMoved(x, y) => self.pointer = Some((x, y)),
                Event::PointerLeft => self.pointer = None,
                Event::Click(x, y) => return self.click((x, y)),
                Event::Key(Key::Settings) => return self.show_settings(),
                Event::Key(Key::Small) => return self.show_small(true),
                Event::Key(Key::Escape) => {
                    self.links.clear();
                    self.about = false;
                }
                _ => return Response::Nothing,
            }
            return Response::Redraw;
        }
        if self.page.is_some() {
            return self.handle_page(event);
        }
        if self.typed_limit.is_some()
            && let Some(response) = self.handle_typed_limit(event)
        {
            return response;
        }
        if let Some(menu) = self.menu.take()
            && let Some(response) = self.handle_menu(menu, event)
        {
            return response;
        }
        match event {
            Event::PointerMoved(x, y) => {
                let index = self.layout().row_at((x, y), self.row_height(), self.scroll);
                self.row_order.point(index);
            }
            Event::PointerLeft | Event::Scroll(_) | Event::Key(_) | Event::Text(_) => {
                self.row_order.release()
            }
            Event::Click(x, y) | Event::RightClick(x, y) => {
                if let Some(index) = self.layout().row_at((x, y), self.row_height(), self.scroll)
                    && !self.row_order.safe(index, self.targets().get(index))
                {
                    return Response::Nothing;
                }
            }
            Event::Press(..) | Event::Lift(..) | Event::Release(_) => {}
        }
        match event {
            Event::PointerMoved(x, y) => {
                self.pointer = Some((x, y));
                if self.map_drag.is_some() {
                    self.pan_map((x, y));
                }
            }
            Event::PointerLeft => self.pointer = None,
            Event::Click(x, y) => return self.click((x, y)),
            Event::RightClick(x, y) => return self.right_click((x, y)),
            Event::Scroll(by) => {
                if !self.pointer.is_some_and(|at| self.zoom_map(at, (-by / 200.).exp())) {
                    self.scroll_by(by);
                }
            }
            Event::Press(..) | Event::Lift(..) | Event::Release(_) => return Response::Nothing,
            Event::Key(Key::ScreenSharing) => return Response::Nothing,
            Event::Key(Key::Commands) => return self.commands(),
            Event::Key(Key::Space | Key::Escape) if self.range.is_some() => self.leave_range(),
            Event::Text(c) if self.map_shortcut(c) => {}
            Event::Text(c) => self.type_text(c),
            Event::Key(Key::Space) if self.searching => self.type_text(' '),
            Event::Key(Key::Space) => {
                self.frozen = if self.frozen.is_some() { None } else { Some(self.live.clone()) };
            }
            Event::Key(Key::Escape) if self.exact_filter().is_some() && self.searching => {
                self.searching = false
            }
            Event::Key(Key::Escape)
                if self.searching || (!self.query().is_empty() && self.exact_filter().is_none()) =>
            {
                self.clear_search()
            }
            Event::Key(Key::Escape) => self.back(),
            Event::Key(Key::Tab) => self.show(self.view.next()),
            Event::Key(Key::Backspace) => {
                self.query_mut().pop();
                self.start_list();
            }
            Event::Key(Key::Find) => {
                self.about = false;
                self.searching = true;
            }
            Event::Key(Key::Settings) => return self.show_settings(),
            Event::Key(Key::Small) => return self.show_small(true),
            Event::Key(Key::Enter) => {
                if let Some((_, target)) = self.chosen() {
                    return self.open(target);
                } else if self.searching && self.selected.is_none() {
                    self.open_row(0);
                }
            }
            Event::Key(Key::Up) => self.step(false),
            Event::Key(Key::Down) => self.step(true),
            Event::Key(Key::Left) => self.open_ways(self.is_rtl()),
            Event::Key(Key::Right) => self.open_ways(!self.is_rtl()),
            Event::Key(Key::Copy) => {
                let name = self.chosen().and_then(|(_, target)| self.name_of(&target));
                return name.map_or(Response::Nothing, |name| self.hand_over(name, Response::Copy));
            }
            Event::Key(Key::Menu) => {
                let Some((index, target)) = self.chosen() else { return Response::Nothing };
                let row = self.layout().row(index, self.row_height(), self.scroll);
                return self.open_menu(Some(&target), (row.x + 41.0, row.bottom()));
            }
        }
        Response::Redraw
    }

    /// The menu keeps the keyboard and the next click. `None` when it is closed and the
    /// event does what it always does.
    fn handle_menu(&mut self, mut menu: Menu, event: Event) -> Option<Response> {
        match event {
            Event::PointerMoved(x, y) => {
                self.pointer = Some((x, y));
                menu.point_at((x, y));
            }
            Event::PointerLeft => self.pointer = None,
            Event::Key(Key::Up) => menu.step(false),
            Event::Key(Key::Down) => menu.step(true),
            Event::Click(x, y) => {
                menu.point_at((x, y));
                return Some(self.run(menu.into_chosen()));
            }
            Event::Key(Key::Enter | Key::Space) => return Some(self.run(menu.into_chosen())),
            Event::Key(Key::Escape | Key::Menu) => return Some(Response::Redraw),
            _ => return None,
        }
        self.menu = Some(menu);
        Some(Response::Redraw)
    }

    fn run(&mut self, command: Option<Command>) -> Response {
        match command {
            Some(Command::Open(target)) => self.open(target).max(Response::Redraw),
            Some(Command::Mute(app, duration)) => self.mute(app, duration),
            Some(Command::Pin(app)) => {
                if !self.settings.pinned.remove(&app) {
                    self.settings.pinned.insert(app);
                }
                self.start_list();
                self.change_settings()
            }
            Some(Command::View(view)) => {
                self.show(view);
                Response::Redraw
            }
            Some(Command::CountryMap(map)) => {
                self.switch_map(map);
                Response::Redraw
            }
            Some(Command::Stream) => self.open_stream(),
            Some(Command::Settings) => self.show_settings(),
            Some(Command::Action(action)) => self.act(action),
            Some(Command::Copy(text)) => self.hand_over(text, Response::Copy),
            Some(Command::ShowInFolder(path)) => self.hand_over(path, Response::ShowInFolder),
            None => Response::Redraw,
        }
    }

    /// Labels in keyboard navigation order for the currently visible menu.
    pub fn menu_labels(&self) -> Vec<&'static str> {
        self.menu.as_ref().map_or_default(Menu::names)
    }

    fn commands(&mut self) -> Response {
        let texts = self.texts();
        let mut items: Vec<_> = View::ALL
            .into_iter()
            .map(|view| Item { name: view.name(texts), command: Command::View(view) })
            .collect();
        if self.can_switch_map() {
            let mapping = self.grouping() == Some(Grouping::Countries) && self.country_map;
            items.push(Item {
                name: if mapping { texts.chart } else { texts.map },
                command: Command::CountryMap(!mapping),
            });
        }
        items.push(Item { name: texts.events, command: Command::Action(Action::Events) });
        if !self.is_remote() {
            if !self.settings.privacy {
                items.push(Item { name: texts.insights, command: Command::Action(Action::Insights) });
                items.push(Item { name: texts.flow_map, command: Command::Stream });
                items.push(Item { name: texts.health, command: Command::Action(Action::Health) });
                items.push(Item { name: texts.travel, command: Command::Action(Action::Travel) });
                items.push(Item { name: texts.processes, command: Command::Action(Action::Processes) });
                items.push(Item { name: texts.fleet, command: Command::Action(Action::Fleet) });
                if cfg!(target_os = "linux") {
                    items.push(Item { name: texts.workloads, command: Command::Action(Action::Workloads) });
                }
            }
            items.push(Item { name: texts.history, command: Command::Action(Action::History) });
            items.push(Item { name: texts.my_ip, command: Command::Action(Action::PublicIp) });
        }
        items.push(Item {
            name: if self.settings.active_only { texts.show_all_apps } else { texts.active_only },
            command: Command::Action(Action::ActiveOnly(!self.settings.active_only)),
        });
        items.push(Item { name: texts.settings, command: Command::Settings });
        self.menu = Some(Menu::new(&self.canvas, self.size, (self.size.0 / 2. - 90., 58.), items));
        Response::Redraw
    }

    fn hand_over(&mut self, subject: String, response: Response) -> Response {
        if response == Response::Copy {
            self.copy_result = None;
        }
        self.subject = subject;
        response
    }

    /// Called once the platform has tried to put the subject on the clipboard.
    pub fn copy_finished(&mut self, success: bool) {
        self.transition.dirty = true;
        self.copy_result = Some((std::time::Instant::now(), success));
    }

    /// What to copy, or the file to show.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    fn right_click(&mut self, at: (f32, f32)) -> Response {
        let finished = self.finish_typed_limit();
        let index = self.layout().row_at(at, self.row_height(), self.scroll);
        let target = index.and_then(|index| self.targets().into_iter().nth(index));
        if target.is_some() {
            self.cursor.clone_from(&target);
        }
        self.open_menu(target.as_ref(), at).max(finished)
    }

    /// Without a row, the menu is about the app that is shown.
    fn open_menu(&mut self, target: Option<&Target>, at: (f32, f32)) -> Response {
        let shown = self.selected.clone().map(Target::App);
        let items = target.or(shown.as_ref()).map_or_default(|target| self.items(target));
        if !items.is_empty() {
            self.menu = Some(Menu::new(&self.canvas, self.size, at, items));
        }
        Response::Redraw
    }

    /// What can be done with a row.
    fn items(&self, target: &Target) -> Vec<Item> {
        let (texts, model) = (self.texts(), self.model());
        let copy = |name, text: String| Item { name, command: Command::Copy(text) };
        let open = |name| Item { name, command: Command::Open(target.clone()) };
        let mut items = Vec::new();
        let path = match target {
            Target::App(choice) => {
                if self.selected.is_none() {
                    items.push(open(texts.show_connections));
                }
                choice.find(model).map_or_default(|(_, app)| app.path().to_owned())
            }
            Target::Port(app, port) => {
                if model.apps.contains_key(app) {
                    items.push(open(texts.show_connections));
                }
                let open = model.ports.iter().find(|open| open.app == *app && open.port == *port);
                open.map_or_default(|open| open.path.clone())
            }
            Target::Destination(_) => {
                items.push(open(if self.app_map.is_some() {
                    texts.show_connections
                } else {
                    texts.show_apps
                }));
                String::new()
            }
            Target::Connection(remote) => {
                if self.settings.privacy {
                    return items;
                }
                let Some(remote) = remote else { return items };
                items.push(copy(texts.copy_address, remote.address.to_string()));
                let app = self.selected.as_ref().and_then(|app| app.find(model));
                let connection = app.as_ref().and_then(|(_, app)| app.connections.get(&Some(*remote)));
                if let Some(site) = connection.and_then(|connection| connection.site.as_deref()) {
                    items.push(copy(texts.copy_site, site.to_owned()));
                }
                return items;
            }
        };
        items.extend(self.name_of(target).map(|name| copy(texts.copy_name, name)));
        if !path.is_empty() {
            let file = (self.host.file)(&path);
            items.push(copy(texts.copy_path, file.clone().unwrap_or(path)));
            let show = |file| Item { name: texts.show_in_folder, command: Command::ShowInFolder(file) };
            items.extend(file.map(show));
        }
        if let Target::App(choice) = target
            && self.selected.is_none()
            && !self.is_remote()
        {
            let name =
                if self.settings.pinned.contains(choice.name()) { texts.unpin_app } else { texts.pin_app };
            items.push(Item { name, command: Command::Pin(choice.name().to_owned()) });
        }
        if let Target::App(choice) = target
            && !self.is_remote()
            && choice.name() != UNATTRIBUTED
        {
            items.push(Item { name: texts.transfer_alert, command: Command::Action(Action::Transfer(None)) });
            self.mute_items(choice.name(), &mut items);
        }
        items
    }

    /// What the shortcut copies.
    fn name_of(&self, target: &Target) -> Option<String> {
        let app = |name: &str| if name == UNATTRIBUTED { self.texts().unattributed } else { name }.to_owned();
        match target {
            Target::App(choice) => Some(app(choice.name())),
            Target::Port(id, _) => Some(app(&id.name)),
            Target::Destination(_) | Target::Connection(_) if self.settings.privacy => None,
            Target::Destination(destination) => Some(destination_name(destination, self.language).to_owned()),
            Target::Connection(remote) => remote.map(|remote| remote.address.to_string()),
        }
    }

    /// What the rows of the list stand for, in display order.
    fn targets(&self) -> Vec<Target> {
        let mut rows = self.sorted_targets();
        self.row_order.arrange(&mut rows, Clone::clone);
        rows
    }

    fn sorted_targets(&self) -> Vec<Target> {
        let (model, search, sort) = (self.model(), self.search(), (self.sort, self.descending));
        if self.app_map.is_some() {
            return self.map_rows().into_iter().map(|(d, _)| Target::Destination(d)).collect();
        }
        if let Some((_, app)) = self.selected.as_ref().and_then(|app| app.find(model)) {
            let rows = found_connections(&app, &search, sort);
            return rows.into_iter().map(|(remote, _)| Target::Connection(remote)).collect();
        }
        if let Some(grouping) = self.grouping() {
            let (rows, _) = found_destinations(model, &search, grouping, self.language, sort);
            return rows.into_iter().map(|(destination, _)| Target::Destination(destination)).collect();
        }
        if self.view == View::Ports {
            let rows = found_ports(model, &search, sort);
            return rows.into_iter().map(|(open, _)| Target::Port(open.app.clone(), open.port)).collect();
        }
        let rows = rows::visible_apps(model, &search, sort, &self.open, &self.settings);
        rows.into_iter().map(|row| Target::App(row.choice)).collect()
    }

    /// The chosen row, if it is still in the list.
    fn chosen(&self) -> Option<(usize, Target)> {
        let cursor = self.cursor.as_ref()?;
        self.targets().into_iter().enumerate().find(|(_, target)| target == cursor)
    }

    /// Chooses the next or the previous row and brings it into view. It starts with
    /// what is visible.
    fn step(&mut self, forward: bool) {
        let rows = self.targets();
        let (height, visible) = (self.row_height(), self.layout().rows.h);
        let index = match self.cursor.as_ref().and_then(|cursor| rows.iter().position(|row| row == cursor)) {
            Some(index) if forward => index + 1,
            Some(index) => index.saturating_sub(1),
            None if forward => (self.scroll / height).ceil() as usize,
            None => (((self.scroll + visible) / height) as usize).saturating_sub(1),
        };
        let index = index.min(rows.len().saturating_sub(1));
        self.cursor = rows.into_iter().nth(index);
        let top = index as f32 * height;
        self.scroll = self.scroll.min(top).max(top + height - visible);
    }

    /// Shows or hides the ways that the chosen program was started.
    fn open_ways(&mut self, open: bool) {
        let Some((_, Target::App(choice))) = self.chosen() else { return };
        let name = choice.name().to_owned();
        let ways = self.model().apps.keys().filter(|id| id.name == name).count();
        if open && ways > 1 {
            self.open.insert(name);
        } else if !open && self.open.remove(&name) {
            self.cursor = Some(Target::App(Choice::Program(name)));
        }
    }

    /// Another list, or other rows in it.
    fn start_list(&mut self) {
        self.row_order = rows::Order::default();
        self.navigation.cancel_click();
        (self.scroll, self.cursor, self.menu) = (0.0, None, None);
    }

    /// Both small views share the grip. Handle it before dispatching list clicks.
    fn handle_small(&mut self, event: Event) -> Response {
        if let Some(response) = self.small_reorder_input(event) {
            return response;
        }
        // A click queued over the rates-only gear must not confirm the
        // picker before the expanded window has actually been painted.
        if self.settings.small_rates_only
            && self.small_options()
            && self.size.1 < small::height(1) - 2.
            && matches!(event, Event::Click(..))
        {
            return Response::Nothing;
        }
        if self.small_options()
            && let Some(response) = self.picker_input(event)
        {
            return response;
        }
        let rates_only = self.settings.small_rates_only && !self.small_options();
        match event {
            Event::PointerMoved(x, y) => {
                self.pointer = Some((x, y));
                if let Some((offset, visible)) = &mut self.small_drag {
                    let rows = small::rows(y + *offset);
                    if rows != *visible {
                        *visible = rows;
                        self.profile_watch.held_rows = None;
                        self.settings.small_rows = rows;
                        return Response::ResizeSmall;
                    }
                }
            }
            Event::PointerLeft => self.pointer = None,
            Event::Click(x, y) if !rates_only && small::grip(self.size.1).contains((x, y)) => {
                self.small_drag = Some((self.size.1 - y, small::rows(self.size.1)));
                return Response::ResizeSmall;
            }
            _ if self.small_options() => return self.handle_page(event),
            Event::Scroll(_) | Event::Key(Key::Up | Key::Down) if !rates_only => {
                let delta = match event {
                    Event::Scroll(delta) => delta,
                    Event::Key(Key::Up) => -small::ROW,
                    _ => small::ROW,
                };
                let end = small::max_scroll(&self.settings, self.size.1);
                self.small_scroll = (self.small_scroll + delta).clamp(0., end);
            }
            Event::Click(x, y) if small::settings_button().contains((x, y)) => {
                return self.act(Action::SmallOptions);
            }
            Event::Click(x, y) if small::expand_button().contains((x, y)) => return self.show_small(false),
            Event::Click(..) => return Response::MoveWindow,
            Event::Key(Key::Small | Key::Enter) => return self.show_small(false),
            Event::Key(Key::Settings) => return self.show_settings(),
            _ => return Response::Nothing,
        }
        Response::Redraw
    }

    /// Keys while the daily limit of an app is typed. `None` for all others.
    fn handle_typed_limit(&mut self, event: Event) -> Option<Response> {
        let text = self.typed_limit.as_mut()?;
        match event {
            Event::Key(Key::Enter) => return Some(self.finish_typed_limit()),
            Event::Key(Key::Escape) => self.typed_limit = None,
            Event::Key(Key::Backspace) => {
                text.pop();
            }
            Event::Key(Key::Space) => type_into(text, ' '),
            Event::Text(c) => type_into(text, c),
            Event::Key(_) => {
                // Other keys do what they always do, after the limit is taken over.
                let finished = self.finish_typed_limit();
                return Some(self.handle_placed(event).max(finished));
            }
            _ => return None,
        }
        Some(Response::Redraw)
    }

    /// Takes over the typed limit. An empty one or zero removes it, and one that
    /// makes no sense is dropped.
    fn finish_typed_limit(&mut self) -> Response {
        let (Some(text), Some(app)) = (self.typed_limit.take(), &self.selected) else {
            return Response::Nothing;
        };
        let limits = &mut self.settings.alerts.app_limits;
        let bytes =
            if text.trim().is_empty() { Some(0) } else { self.language.texts().units.parse_bytes(&text) };
        match bytes {
            Some(0) if limits.remove(app.name()).is_none() => Response::Redraw,
            Some(0) => self.change_settings(),
            Some(bytes) => {
                limits.insert(app.name().to_owned(), bytes);
                self.change_settings()
            }
            None => Response::Redraw,
        }
    }

    fn follow(&mut self, link: Link) -> Response {
        match link {
            Link::Timeline(first, last) => {
                self.act(Action::Events);
                if let Some(open) = &mut self.page {
                    open.timeline.period = timeline::Period::Marker(first, last);
                }
            }
            Link::Insights => return self.act(Action::Insights),
            Link::Settings => return self.show_settings(),
            Link::PublicIp => return self.act(Action::PublicIp),
            Link::ShowAllApps => return self.act(Action::ActiveOnly(false)),
            Link::App(app) => self.select(Some(Choice::Program(app.name))),
            Link::Destination(destination) => return self.open(Target::Destination(destination)),
            Link::Ways(name) => {
                if !self.open.remove(&name) {
                    self.open.insert(name);
                }
            }
            Link::AppLimit => {
                let app = self.selected.as_ref();
                let limit = app.and_then(|app| self.settings.alerts.app_limits.get(app.name()));
                let text = limit.map(|bytes| self.units().round_bytes(*bytes as f64));
                self.typed_limit = Some(text.unwrap_or_default());
                self.searching = false;
            }
            Link::VpnAlert => {
                if let Some(app) = &self.selected {
                    let apps = &mut self.settings.alerts.vpn_apps;
                    if !apps.remove(app.name()) {
                        apps.insert(app.name().to_owned());
                    }
                    return self.change_settings();
                }
            }
            Link::Group(group) if group == self.group => self.sort_by(SortBy::Name),
            Link::Group(group) => self.group(group),
            Link::OpenStream => return self.open_stream(),
            Link::PickOrigin => {
                let response = self.open_stream();
                if let Some(s) = &mut self.stream {
                    s.pick(true);
                }
                return response;
            }
            Link::Paths => {
                if !self.settings.privacy && !self.is_remote() {
                    self.paths = !self.paths;
                }
            }
            Link::StreamButton(_) => return Response::Nothing,
            Link::MapZoom(action) => self.map_action(action),
            Link::MapDirection(direction) => self.navigation.direction = direction,
            Link::CountrySwitchBackground => return Response::Nothing,
            Link::CountryMap(map) => {
                if (self.grouping() == Some(Grouping::Countries) && self.country_map) == map {
                    return Response::Nothing;
                }
                self.switch_map(map);
            }
            Link::Alert(id) | Link::CloseAlert(id)
                if self.alerts.last().is_none_or(|card| card.event != id) =>
            {
                return Response::Redraw;
            }
            Link::CloseAlert(_) => {
                self.alerts.pop();
            }
            Link::Alert(_)
                if self.alerts.last().is_some_and(|card| {
                    (self.settings.travel_days > 0 && card.event.is_some())
                        || matches!(card.alert.kind, Kind::RepeatedOutages(_) | Kind::VpnChange(_))
                }) =>
            {
                let id = self.alerts.pop().and_then(|card| card.event);
                return self.open_notification(id);
            }
            Link::Alert(_)
                if matches!(
                    self.alerts.last().map(|card| &card.alert),
                    Some(Alert { kind: Kind::NewPort(_) | Kind::WiderPort(_), .. })
                ) =>
            {
                self.show(View::Ports);
                self.app_query = self.alerts.pop().map(|card| card.alert.app).unwrap_or_default();
                self.exact_apps = None;
            }
            Link::Alert(_)
                if self.alerts.last().is_some_and(|card| matches!(card.alert.kind, Kind::Call(_))) =>
            {
                self.alerts.pop();
                self.show(View::Quality);
                self.select(None);
                self.clear_search();
            }
            Link::Alert(_) => {
                self.leave_range();
                let name = self.alerts.pop().map(|card| card.alert.app).unwrap_or_default();
                let app = Choice::Program(name);
                if app.find(self.model()).is_some() {
                    self.open_shortcut(app);
                }
            }
            Link::CheckVersions => return self.check_now(),
            Link::UpdateDetails => self.show_about(),
            Link::DismissUpdate => self.dismiss_update(),
            Link::CopyCommand => {
                return self.hand_over(self.host.update_command.to_owned(), Response::Copy);
            }
            Link::InstallUpdate(version) => return self.install_version(version, false),
            Link::OpenDownload => return Response::OpenDownload,
        }
        Response::Redraw
    }

    fn query(&self) -> &str {
        if self.selected.is_some() { &self.connection_query } else { &self.app_query }
    }

    fn query_mut(&mut self) -> &mut String {
        if self.selected.is_some() {
            self.exact_connections = None;
            &mut self.connection_query
        } else {
            self.exact_apps = None;
            &mut self.app_query
        }
    }

    /// Typing anywhere starts a search, so nobody has to aim for the field first.
    fn type_text(&mut self, c: char) {
        let query = self.query_mut();
        if !c.is_control() && query.chars().count() < LONGEST_QUERY {
            query.push(c);
            self.searching = true;
            self.about = false;
            self.start_list();
        }
    }

    fn clear_search(&mut self) {
        self.query_mut().clear();
        self.searching = false;
        self.start_list();
    }

    fn click(&mut self, at: (f32, f32)) -> Response {
        let link = self.links.iter().rev().find(|(area, link)| {
            area.contains(at)
                && !(self.notice.is_some()
                    && matches!(link, Link::Insights | Link::Settings)
                    && self.layout().footer.contains(at))
        });
        let link = link.map(|(_, link)| link.clone());
        if self.about {
            return match link {
                Some(link) => self.follow(link),
                None => {
                    let news = News::height(self.news());
                    if self.layout().website_button(self.button_width(website_label()), news).contains(at) {
                        return Response::OpenWebsite;
                    }
                    self.links.clear();
                    self.about = false;
                    Response::Redraw
                }
            };
        }
        if self.typed_limit.is_some() && link == Some(Link::AppLimit) {
            return Response::Nothing;
        }
        // Clicking somewhere else is the same as pressing Enter.
        let finished = self.finish_typed_limit();
        if self.start_map_drag(at, link.as_ref()) {
            return Response::Redraw.max(finished);
        }
        self.navigation.cancel_click();
        let response = match link {
            Some(link) => self.follow(link),
            None => self.click_window(at),
        };
        response.max(finished)
    }

    fn click_window(&mut self, at: (f32, f32)) -> Response {
        let layout = self.layout();
        if layout.about_button().contains(at) {
            self.show_about();
        } else if self.view == View::Traffic
            && self.selected.is_none()
            && self.group == Group::Apps
            && layout.plot.contains(at)
        {
            if self.range.is_some() {
                self.leave_range();
            } else if self.frozen.is_none() {
                self.searching = false;
                self.chart_clock = self.last_sample.map(|(at, _)| at.number());
                self.drag = Some(self.chart_age(if self.is_rtl() { self.size.0 - at.0 } else { at.0 }));
                self.frozen = Some(self.live.clone());
            }
        } else if layout.settings_button().contains(at) {
            return self.show_settings();
        } else if layout.small_window_button().contains(at) {
            return self.show_small(true);
        } else if let Some(action) = self.notice.and_then(|notice| notice.action(self.texts()))
            && layout.footer_button(self.button_width(action)).contains(at)
        {
            return Response::RequestAccess;
        } else if let Some(index) = (0..View::ALL.len()).find(|index| layout.tab(*index).contains(at)) {
            self.show(View::ALL[index]);
        } else if !self.query().is_empty() && layout.search_clear().contains(at) {
            self.clear_search();
        } else if layout.search.contains(at) {
            self.searching = true;
        } else if (self.selected.is_some() || self.last_step().is_some())
            && layout.back_button(self.button_width(&self.back_label())).contains(at)
        {
            self.back();
        } else if let Some(&(column, _)) =
            self.view.columns(self.texts()).iter().find(|(c, _)| layout.column(*c).contains(at))
        {
            self.sort_by(column);
        } else if let Some(index) = layout.row_at(at, self.row_height(), self.scroll) {
            return self.open_row(index);
        } else if self.searching {
            self.searching = false;
        } else {
            return Response::Nothing;
        }
        Response::Redraw
    }

    /// Shows the world map instead of the chart in the countries view.
    pub fn show_country_map(&mut self, map: bool) {
        if self.selected.is_some() {
            self.switch_map(map);
        } else {
            self.country_map = map;
        }
    }

    /// Lists the ways a program was started.
    pub fn show_ways(&mut self, name: &str) {
        self.open.insert(name.to_owned());
    }

    /// Sorting by the same column again reverses the order.
    fn sort_by(&mut self, column: SortBy) {
        self.row_order = rows::Order::default();
        if self.sort == column {
            self.descending.toggle();
        } else {
            self.sort = column;
            self.descending = !matches!(column, SortBy::Name | SortBy::Port);
        }
        self.scroll = 0.0;
    }

    /// How the rows are summed up, unless they are apps.
    fn grouping(&self) -> Option<Grouping> {
        if self.app_map.is_some() {
            return Some(Grouping::Countries);
        }
        self.group.grouping().filter(|_| self.view == View::Traffic && self.selected.is_none())
    }

    /// A double click can focus land even when the country has no traffic.
    fn country_at_map(&self, at: (f32, f32)) -> Option<Destination> {
        if !self.country_map || self.settings.privacy {
            return None;
        }
        let layout = self.layout();
        let map = self.map_zoom.bounds(layout);
        let at = self.map_point(at);
        if !layout.plot.contains(at) || !map.contains(at) {
            return None;
        }
        let x = (at.0 - map.x) / map.w.max(1.0);
        let y = (at.1 - map.y) / map.h.max(1.0);
        let country = geo::world().country_at((x, y))?;
        Some(Destination::Country(country))
    }

    /// Shows the connections of an app in the list. When it was found through a
    /// connection, the search continues there.
    fn open_row(&mut self, index: usize) -> Response {
        self.targets().into_iter().nth(index).map_or(Response::Nothing, |target| self.open(target))
    }

    /// What a click on a row does, or the key for it.
    fn open(&mut self, target: Target) -> Response {
        match target {
            Target::Port(app, _) => {
                if !self.model().apps.contains_key(&app) {
                    return Response::Nothing;
                }
                self.open_shortcut(Choice::Program(app.name));
            }
            Target::Destination(destination) => {
                let Some(grouping) = self.grouping() else { return Response::Nothing };
                let query = destination_query(&destination, self.language);
                if self.app_map.is_some() {
                    self.remember(Step::AppCountry);
                    self.restore_connections();
                    self.connection_query = query;
                    self.exact_connections = Some((grouping, destination));
                    self.start_list();
                } else {
                    self.remember(Step::Destination);
                    self.group = Group::Apps;
                    (self.sort, self.descending) = (SortBy::Total, true);
                    self.start_list();
                    self.app_query = query;
                    self.exact_apps = Some((grouping, destination));
                }
                self.searching = false;
            }
            Target::App(choice) => {
                if let (Some((age, span)), Some(edge)) = (self.range, self.chart_clock)
                    && self.settings.travel_days != 0
                    && !self.settings.privacy
                    && !self.is_remote()
                {
                    // Traffic is stamped at the end of each sample. The history view
                    // expands those seconds to complete local minutes.
                    let from = (edge + 1 - (age + span).ceil() as i64).max(0);
                    let to = edge + 1 - age.floor() as i64;
                    return self.open_travel_interval(from, to, Some(choice.name()));
                }
                let rows = found_apps(self.model(), &self.search(), (self.sort, self.descending), &self.open);
                let words =
                    rows.into_iter().find(|row| row.choice == choice).and_then(|row| match row.found {
                        Match::Connection(_, words) => Some(words),
                        Match::Name => None,
                    });
                self.select(Some(choice));
                self.connection_query = words.unwrap_or_default();
                self.exact_connections = self.exact_apps;
            }
            Target::Connection(remote) => return self.act(Action::Inspect(remote)),
        }
        Response::Redraw
    }

    /// The way back leads to the same place of the list.
    fn select(&mut self, app: Option<Choice>) {
        if app.is_some() && self.selected.is_none() {
            self.remember(Step::App);
        }
        self.restore_connections();
        self.exact_connections = None;
        // Only app series have interval counters. Keep their snapshot off screen
        // while showing the full session, including connections from other times.
        if app.is_some() {
            if let Some(range) = self.range.take()
                && let Some(snapshot) = self.frozen.take()
            {
                self.saved_range =
                    Some(Box::new(SavedRange { snapshot, range, sort: (self.sort, self.descending) }));
            }
        } else if let Some(saved) = self.saved_range.take() {
            self.frozen = Some(saved.snapshot);
            self.range = Some(saved.range);
            (self.sort, self.descending) = saved.sort;
        }
        if app.is_none() {
            if self.last_step() == Some(&Step::AppCountry) {
                self.previous();
                self.restore_connections();
            }
            if matches!(self.last_step(), Some(Step::App | Step::Shortcut)) {
                self.previous();
                return;
            }
        }
        self.start_list();
        self.selected = app;
        self.connection_query.clear();
        self.searching = false;
        self.typed_limit = None;
    }

    fn row_height(&self) -> f32 {
        if self.selected.is_some() && self.app_map.is_none() { CONNECTION_ROW } else { ROW }
    }

    fn scroll_by(&mut self, by: f32) {
        let end = self.layout().max_scroll(self.targets().len(), self.row_height());
        self.scroll = (self.scroll + by).clamp(0.0, end);
    }

    fn exact_filter(&self) -> Option<(Grouping, Destination)> {
        if self.selected.is_some() { self.exact_connections } else { self.exact_apps }
    }

    fn search(&self) -> Search {
        if let Some((grouping, destination)) = self.exact_filter() {
            return Search::exact(grouping, destination, self.language);
        }
        let search = Search::new(self.query(), self.language);
        if let Some(choice) = &self.selected { search.for_program(choice.name()) } else { search }
    }

    fn button_width(&self, label: &str) -> f32 {
        button_width(&self.canvas, label)
    }

    /// The native Settings menu can be selected while a report is open.
    pub fn show_native_settings(&mut self) -> Response {
        if self.page.as_ref().is_some_and(|open| open.report.is_some()) {
            return self.close_page().max(self.show_settings());
        }
        self.show_settings()
    }

    pub fn show_settings(&mut self) -> Response {
        let response = self.show_small(false);
        self.cover_map();
        self.about = false;
        self.searching = false;
        self.typed_limit = None;
        self.menu = None;
        self.page.get_or_insert_default();
        response
    }

    fn page(&self) -> Option<Page> {
        let open = self.page.as_ref()?;
        if let Some(report) = open.report {
            return Some(Page::report(self, report));
        }
        let state = State {
            profile_network: self.profile_network(),
            query: &open.query,
            settings: &self.settings,
            texts: self.texts(),
            units: self.units(),
            languages: &self.languages,
            system_language: self.system_language,
            listing_languages: open.listing_languages,
            editing: open.editing.as_ref().map(|(amount, text)| (*amount, text.as_str())),
            open_at_login: (self.host.open_at_login)(None),
            can_auto_update: self.host.install_update.is_some() && self.host.folder.0.is_some(),
            has_status_item: self.host.has_status_item,
            status_item_has_text: self.host.status_item_has_text,
            meter: self.meter.as_ref(),
            now: (self.host.now)(),
            notifications_off: (self.host.notifications_off)(),
            is_remote: self.is_remote(),
        };
        Some(Page::new(&self.canvas, &self.layout(), &state))
    }

    fn handle_page(&mut self, event: Event) -> Response {
        if !self.is_small()
            && self.small_options()
            && let Some(response) = self.picker_input(event)
        {
            return response;
        }
        if let Some(open) = &mut self.page
            && open.report.is_none()
        {
            match event {
                Event::Key(Key::Find) => {
                    open.finding = true;
                    return self.finish_editing().max(Response::Redraw);
                }
                Event::Key(Key::Escape) if open.finding || !open.query.is_empty() => {
                    open.finding = false;
                    open.query.clear();
                    open.scroll = 0.;
                    return Response::Redraw;
                }
                Event::Key(Key::Enter) if !open.query.trim().is_empty() => {
                    let Some(action) = self.page().and_then(|p| p.first_result()) else {
                        return Response::Nothing;
                    };
                    return self.act(action);
                }
                Event::Text(_) | Event::Key(Key::Space | Key::Backspace)
                    if open.editing.is_none() && (open.finding || matches!(event, Event::Text(_))) =>
                {
                    open.finding = true;
                    open.listing_languages = false;
                    open.scroll = 0.;
                    match event {
                        Event::Key(Key::Backspace) => {
                            open.query.pop();
                        }
                        Event::Key(Key::Space) if open.query.len() < 256 => open.query.push(' '),
                        Event::Text(c) if !c.is_control() && open.query.len() < 256 => open.query.push(c),
                        _ => {}
                    }
                    return Response::Redraw;
                }
                _ => {}
            }
        }
        if matches!(event, Event::Key(Key::Space))
            && self.page.as_ref().is_some_and(|open| open.report == Some(Action::Processes))
        {
            return self.act(Action::PauseProcesses);
        }
        if let Some(open) = &mut self.page
            && open.report == Some(Action::Fleet)
            && open.monitors.input(event)
        {
            return Response::Redraw;
        }
        if self.small_options() && matches!(event, Event::Key(Key::Enter | Key::Escape | Key::Small)) {
            if matches!(event, Event::Key(Key::Enter))
                && self.page.as_ref().is_some_and(|open| open.needs_app)
            {
                return Response::Nothing;
            }
            return self.close_page();
        }
        if matches!(event, Event::Key(Key::Enter))
            && self.page.as_ref().is_some_and(|open| open.report == Some(Action::PublicIp))
        {
            return self.act(Action::CheckIp);
        }
        match event {
            Event::PointerMoved(x, y) => self.pointer = Some((x, y)),
            Event::PointerLeft => self.pointer = None,
            Event::Scroll(by) => self.scroll_page(by),
            Event::Key(Key::Up) => self.scroll_page(-ROW),
            Event::Key(Key::Down) => self.scroll_page(ROW),
            Event::Click(x, y) => return self.click_page((x, y)),
            Event::Key(Key::Enter) => return self.finish_editing(),
            Event::Key(Key::Escape) => {
                if self.page.as_mut().and_then(|open| open.editing.take()).is_none() {
                    return self.close_page();
                }
            }
            Event::Text(c) => self.type_amount(c),
            Event::Key(Key::Space) => self.type_amount(' '),
            Event::Key(Key::Backspace) => {
                if let Some((_, text)) = self.editing() {
                    text.pop();
                }
            }
            Event::Key(Key::Small) => return self.show_small(true),
            Event::Press(..)
            | Event::Lift(..)
            | Event::Release(_)
            | Event::RightClick(..)
            | Event::Key(_) => return Response::Nothing,
        }
        Response::Redraw
    }

    fn editing(&mut self) -> Option<&mut (Amount, String)> {
        self.page.as_mut()?.editing.as_mut()
    }

    fn type_amount(&mut self, c: char) {
        if let Some((_, text)) = self.editing() {
            type_into(text, c);
        }
    }

    fn scroll_page(&mut self, by: f32) {
        let visible = self.layout().page().h;
        let end = self.page().map_or_default(|page| (page.height - visible).max(0.0));
        if let Some(open) = &mut self.page {
            open.scroll = (open.scroll + by).clamp(0.0, end);
        }
    }

    fn click_page(&mut self, at: (f32, f32)) -> Response {
        let layout = self.layout();
        let field = layout.settings_search(self.button_width(self.texts().done));
        if let Some(open) = &mut self.page
            && open.report.is_none()
        {
            open.finding = field.contains(at);
            if open.finding {
                if at.0 >= field.right() - field.h && !open.query.is_empty() {
                    open.scroll = 0.;
                    open.query.clear();
                }
                return self.finish_editing().max(Response::Redraw);
            }
        }
        let scroll = self.page.as_ref().map_or_default(|open| open.scroll);
        if self.small_options() && at.1 < layout.page().y {
            let confirm = if self.is_small() {
                small::confirm()
            } else {
                layout.done_button(self.button_width(self.texts().done))
            };
            if confirm.contains(at) {
                if self.page.as_ref().is_some_and(|open| open.needs_app) {
                    return Response::Nothing;
                }
                return self.close_page();
            }
            for custom in [false, true] {
                if small::picker_mode(layout, self.is_small(), custom).contains(at) {
                    return self.act(Action::SmallCustom(custom));
                }
            }
            return Response::MoveWindow;
        }
        let done =
            !self.small_options() && layout.done_button(self.button_width(self.texts().done)).contains(at);
        let page = self.page().filter(|_| layout.page().contains(at));
        let action = page.and_then(|page| page.action_at(at, scroll));
        if let Some(Action::SmallApp(index)) = action
            && at.0 < small::list_left(layout.width, self.is_small()) + small::HANDLE
            && let Some(response) = self.start_reorder(index, at)
        {
            return response;
        }
        // Clicking somewhere else is the same as pressing Enter.
        let finished = self.finish_editing();
        if done {
            return self.close_page().max(finished);
        }
        match action {
            Some(action) => self.act(action).max(finished),
            None => finished,
        }
    }

    /// Takes over the typed amount. One that makes no sense is dropped.
    fn finish_editing(&mut self) -> Response {
        let Some((amount, text)) = self.page.as_mut().and_then(|open| open.editing.take()) else {
            return Response::Nothing;
        };
        if matches!(amount, Amount::Transfer | Amount::TransferMinutes) {
            return self.edit_transfer(amount, &text);
        }
        let bytes = self.units().parse_bytes(&text);
        match (amount, bytes, &mut self.settings.limit, &mut self.meter) {
            (Amount::Limit, Some(bytes), Some(limit), _) if bytes > 0 => {
                limit.bytes = bytes;
                self.change_settings()
            }
            (Amount::Used, Some(bytes), _, Some(meter)) => {
                meter.set_used(bytes);
                self.save_usage();
                Response::SettingsChanged
            }
            (Amount::App(index), Some(bytes), ..) if bytes > 0 => {
                if let Some(limit) = self.settings.alerts.app_limits.values_mut().nth(index) {
                    *limit = bytes;
                }
                self.change_settings()
            }
            _ => Response::Redraw,
        }
    }

    fn act(&mut self, action: Action) -> Response {
        if self.needs_confirmation(action)
            && let Some(open) = &mut self.page
        {
            open.confirm = Some(action);
            return Response::Redraw;
        }
        self.apply_action(action)
    }

    fn refresh_network(&mut self) {
        if !self.is_remote() && !self.settings.privacy && !matches!(self.network, IpCheck::Waiting(_)) {
            let read = self.host.network;
            self.network_watch.sampled();
            self.network = IpCheck::start(self.host.now, move || Some(read()));
        }
    }

    fn apply_action(&mut self, action: Action) -> Response {
        if let Action::Jump(y) = action {
            if let Some(open) = &mut self.page {
                open.query.clear();
                open.finding = false;
                open.scroll = y;
                self.scroll_page(0.);
            }
            return Response::Redraw;
        }
        let settings = &mut self.settings;
        match action {
            Action::Jump(_) => unreachable!(),
            Action::OpenQuality => {
                if self.page.as_ref().and_then(|p| p.report) != Some(Action::Health) {
                    return Response::Nothing;
                }
                self.page = None;
                self.stream = None;
                self.resume_map = None;
                self.leave_range();
                self.frozen = None;
                self.show(View::Quality);
                self.select(None);
                self.links.clear();
                return Response::Redraw;
            }
            Action::Fleet
            | Action::FleetConnect
            | Action::FleetSave
            | Action::FleetUse(_)
            | Action::FleetForget(_)
            | Action::FleetDisconnect(_)
            | Action::Workloads
            | Action::WorkloadsStart(_) => return self.monitor_action(action),
            Action::Travel
            | Action::TravelDays(_)
            | Action::TravelHour(..)
            | Action::TravelMinute(_)
            | Action::TravelApp(_)
            | Action::TravelPage(_)
            | Action::TravelClear
            | Action::TravelReplay
            | Action::TravelRefresh => return self.travel_action(action),
            Action::Processes | Action::PauseProcesses => return self.process_action(action),
            Action::Inspect(remote) => {
                self.cursor = Some(Target::Connection(remote));
                self.searching = false;
                self.page = Some(OpenPage { report: Some(action), ..OpenPage::default() });
                self.refresh_inspector();
                return Response::Redraw;
            }
            Action::SmallOptions => {
                let mut open = OpenPage {
                    report: Some(action),
                    parent: self.page.take().and_then(OpenPage::settings_parent),
                    small_choices: settings.small_apps.clone(),
                    ..OpenPage::default()
                };
                open.include_apps(&self.live);
                self.pointer = None;
                self.page = Some(open);
                self.small_list = small::List::default();
                return if settings.small_window && settings.small_rates_only {
                    Response::ResizeSmall
                } else {
                    Response::Redraw
                };
            }
            Action::SmallSplitRates => settings.small_split_rates = !settings.small_split_rates,
            Action::SmallPinSelected(on) => settings.small_pin_selected = on,
            Action::SmallPing(on) => settings.small_ping = on,
            Action::SmallRatesOnly(on) => settings.small_rates_only = on,
            Action::SmallCustom(custom) => {
                let Some(open) = &mut self.page else { return Response::Nothing };
                open.needs_app = custom && settings.small_apps.is_empty();
                if open.needs_app {
                    return Response::Redraw;
                }
                settings.small_custom = custom;
                self.small_scroll = 0.;
            }
            Action::SmallApp(index) => {
                let Some(open) = &mut self.page else { return Response::Nothing };
                let Some(name) = open.small_choices.get(index) else { return Response::Nothing };
                let apps = &mut settings.small_apps;
                if let Some(index) = apps.iter().position(|app| app == name) {
                    apps.remove(index);
                } else if apps.len() < usize::from(crate::settings::MAX_SMALL_ROWS) {
                    apps.push(name.clone());
                }
                // Pinning edits the same ordered list without leaving Busiest.
                if !settings.small_pin_selected || settings.small_custom || open.needs_app {
                    open.needs_app = apps.is_empty();
                    settings.small_custom = !open.needs_app;
                }
                self.small_scroll = 0.;
            }
            Action::PublicIp | Action::CheckIp | Action::CopyIp(_) | Action::TestConnection
                if self.host.remote.is_some() =>
            {
                return Response::Nothing;
            }
            Action::CopyHealth => {
                if self.is_remote()
                    || self.settings.privacy
                    || self.sharing
                    || self.page.as_ref().and_then(|p| p.report) != Some(Action::Health)
                {
                    return Response::Nothing;
                }
                return self.hand_over(self.health_summary().anonymous(), Response::Copy);
            }
            Action::Health if self.host.remote.is_some() || settings.privacy => return Response::Nothing,
            Action::TestConnection
                if settings.privacy
                    || !matches!(
                        self.page.as_ref().and_then(|p| p.report),
                        Some(Action::Health | Action::PublicIp)
                    ) =>
            {
                return Response::Nothing;
            }
            Action::CheckIp | Action::CopyIp(_)
                if settings.privacy
                    || self.page.as_ref().and_then(|p| p.report) != Some(Action::PublicIp) =>
            {
                return Response::Nothing;
            }
            Action::TestSpeed | Action::CancelSpeed => {
                let Some(open) = &mut self.page else { return Response::Nothing };
                if self.host.remote.is_some() || settings.privacy || open.report != Some(Action::PublicIp) {
                    return Response::Nothing;
                }
                if action == Action::CancelSpeed {
                    open.speed_test = None;
                } else if open.speed_test.is_none() {
                    open.speed_test = speed::Worker::start(&self.host);
                    if open.speed_test.is_none() {
                        self.speeds.record(Speed::default(), (self.host.now)());
                    }
                }
                return Response::Redraw;
            }
            Action::TestConnection => {
                if !matches!(self.diagnostics, IpCheck::Waiting(_)) {
                    self.refresh_network();
                    let test = self.host.test_connection;
                    self.diagnostics = IpCheck::start(self.host.now, move || Some(test()));
                }
                return Response::Redraw;
            }
            Action::CheckIp => {
                if let Some(open) = &mut self.page
                    && !self.ip.iter().any(|check| matches!(check, IpCheck::Waiting(_)))
                {
                    open.scroll = 0.;
                    self.refresh_network();
                    self.lookup_ip();
                }
                return Response::Redraw;
            }
            Action::CopyIp(ip) => return self.hand_over(ip.to_string(), Response::Copy),
            Action::Insights | Action::SaveFilter | Action::UseFilter(_) | Action::ForgetFilter(_)
                if self.host.remote.is_some() || settings.privacy || self.sharing =>
            {
                return Response::Nothing;
            }
            Action::SaveFilter => {
                let query = self.query().trim().to_owned();
                let filters = &mut self.settings.saved_filters;
                if !query.is_empty()
                    && query.chars().count() <= LONGEST_QUERY
                    && !filters.contains(&query)
                    && filters.len() < 12
                {
                    filters.push(query);
                }
            }
            Action::UseFilter(index) => {
                let Some(query) = settings.saved_filters.get(index).cloned() else {
                    return Response::Nothing;
                };
                self.page = None;
                self.leave_range();
                self.restore_connections();
                if self.selected.is_none() {
                    self.show(View::Traffic);
                    self.group(Group::Apps);
                }
                *self.query_mut() = query;
                self.start_list();
                self.searching = false;
                return Response::Redraw;
            }
            Action::ForgetFilter(index) => {
                if index < settings.saved_filters.len() {
                    settings.saved_filters.remove(index);
                }
            }
            Action::History if self.host.remote.is_some() => return Response::Nothing,
            Action::Insights | Action::Events | Action::History | Action::PublicIp | Action::Health => {
                if matches!(action, Action::PublicIp | Action::Health) {
                    self.refresh_network();
                }
                self.show_report(action);
                if action == Action::History {
                    self.start_history();
                }
                return Response::Redraw;
            }
            Action::Privacy(on) => {
                if on && !settings.privacy && self.host.remote.is_none() {
                    self.travel.save();
                }
                settings.privacy = on;
                self.map_buffer = None;
                self.insights = insights::Insights::default();
                self.health = health::Health::default();
                self.network_watch = network_watch::Watch::default();
                self.network = IpCheck::Idle;
                self.ip = [IpCheck::Idle, IpCheck::Idle];
                self.previous_public = [None; 2];
                self.diagnostics = IpCheck::Idle;
            }
            Action::AutoIp(on) if self.host.remote.is_none() => {
                settings.check_ip_on_change = on;
                self.network_watch.restart();
            }
            Action::AutoIp(_) => return Response::Nothing,
            Action::MonitorOutages(on) => {
                if self.host.remote.is_some() || (on && settings.privacy) {
                    return Response::Nothing;
                }
                settings.monitor_outages = on;
                self.smart = smart::Watch::default();
            }
            Action::KeepEvents(on) => {
                settings.keep_events = on && self.host.remote.is_none();
                if !on && let Some(open) = &mut self.page {
                    open.timeline = timeline::Filter::default();
                }
            }
            Action::EventType(_) | Action::EventPeriod(_) | Action::EventApp(_) | Action::EventMinute(_) => {
                return self.timeline_action(action);
            }
            Action::ClearEvents => {
                self.smart = smart::Watch::default();
                self.outages.clear();
                self.events.clear();
                self.alerts.clear();
                if let Some(open) = &mut self.page {
                    open.timeline = timeline::Filter::default();
                    open.scroll = 0.;
                }
                return Response::Redraw;
            }
            Action::HistoryDays(days) => settings.history_days = days,
            Action::ReportDays(_)
            | Action::HistoryHour(..)
            | Action::HistoryRefresh
            | Action::HistoryBack
            | Action::HistoryAll
            | Action::HistoryApp(_)
            | Action::HistoryUploads(_)
            | Action::HistoryPage(_)
            | Action::HistoryCsv
            | Action::SaveHistoryCsv
            | Action::SaveHistoryJson
            | Action::HistoryJson => return self.history_action(action),
            Action::Behavior(on) => settings.alerts.behavior = on,
            Action::ActiveOnly(on) => settings.active_only = on,
            Action::ListLanguages => {
                if let Some(open) = &mut self.page {
                    open.listing_languages.toggle();
                }
                return Response::Redraw;
            }
            Action::Edit(amount) => {
                let units = self.units();
                let volume = |bytes: u64| units.bytes(bytes as f64);
                let text = match amount {
                    Amount::Transfer | Amount::TransferMinutes => self.transfer_value(amount),
                    Amount::Limit => volume(self.settings.limit.map_or_default(|limit| limit.bytes)),
                    Amount::Used => volume(self.meter.as_ref().map_or_default(Meter::used)),
                    Amount::App(index) => {
                        volume(self.settings.alerts.app_limits.values().nth(index).copied().unwrap_or(0))
                    }
                };
                if let Some(open) = &mut self.page {
                    open.editing = Some((amount, text));
                }
                return Response::Redraw;
            }
            Action::ShowSteps => {
                let steps = mcp::steps(&self.host.program);
                if let Err(error) = self.host.folder.save(Folder::STEPS, &steps) {
                    eprintln!("bytewatch: cannot store the steps: {error}");
                    return Response::Redraw;
                }
                return Response::OpenSteps;
            }
            Action::ResetTotals => {
                self.leave_range();
                self.restore_connections();
                self.insights = insights::Insights::default();
                self.map_buffer = None;
                self.smart = smart::Watch::default();
                self.live.reset();
                self.health = health::Health::default();
                self.events.forget_samples();
                self.frozen = None;
                self.selected = None;
                self.browsing = Default::default();
                self.resume_map = None;
                self.stream = None;
                self.clear_search();
                return Response::Redraw;
            }
            Action::NewVersions(on) => {
                if self.host.remote.is_some() {
                    return Response::Nothing;
                }
                settings.new_versions = on;
                settings.auto_update &= on;
            }
            Action::AutoUpdate(on) => {
                if self.host.remote.is_some()
                    || !settings.new_versions
                    || self.host.install_update.is_none()
                    || self.host.folder.0.is_none()
                {
                    return Response::Nothing;
                }
                settings.auto_update = on;
            }
            Action::OpenAtLogin(on) => {
                (self.host.open_at_login)(Some(on));
                return Response::Redraw;
            }
            Action::Language(language) => {
                settings.language = language;
                if let Some(open) = &mut self.page {
                    open.listing_languages = false;
                }
            }
            Action::Appearance(appearance) => settings.appearance = appearance,
            Action::TextSize(size) => settings.text_size = size,
            Action::StartInBackground(on) => settings.start_in_background = on,
            Action::KeepRunning(on) => settings.keep_running = on,
            Action::MenuBarSpeeds(on) => settings.menu_bar_speeds = on,
            Action::MenuBarChart(on) => settings.menu_bar_chart = on,
            Action::PanelTraffic(on) => settings.panel_traffic = on,
            Action::PanelQuality(on) => settings.panel_quality = on,
            Action::MovePanel(section, down) => settings.panel_order.shift(section, down),
            Action::PanelVpn(on) => settings.panel_vpn = on,
            Action::PanelLimit(on) => settings.panel_limit = on,
            Action::PanelRevealIp(on) => settings.panel_reveal_ip = on,
            Action::PanelToday(on) => settings.panel_today = on,
            Action::PanelPins(on) => settings.panel_pins = on,
            Action::FlowMotion(on) => settings.flow_motion = on,
            Action::MenuLatency(on) => settings.menu_latency = on,
            Action::MenuQuality(on) => settings.menu_quality = on,
            Action::MenuVpn(on) => settings.menu_vpn = on,
            Action::SmartAlerts(on) => settings.smart_alerts = on,
            Action::MapBuffer(on) => {
                if self.host.remote.is_some() || self.sharing || (on && settings.privacy) {
                    return Response::Nothing;
                }
                settings.map_buffer = on;
                self.map_buffer = None;
            }
            Action::PanelApps(on) => settings.panel_apps = on,
            Action::PanelIp(on) => settings.panel_ip = on,
            Action::NetworkProfile(id, profile) => return self.assign_profile(id, profile),
            Action::AutoProfile(on) => {
                if self.host.remote.is_some() {
                    return Response::Nothing;
                }
                settings.profiles.automatic = on;
                self.profile_watch = profiles::Watch::default();
            }
            Action::SmallProfile(profile) => {
                settings.profiles.automatic = false;
                settings.select_profile(profile);
                self.small_scroll = 0.;
            }
            Action::SmallSnap(on) => settings.small_snap = on,
            Action::SmallAutoHide(on) => settings.small_auto_hide = on,
            Action::SmallHover(on) => settings.small_hover = on,
            Action::SmallOpacity(value) => settings.small_opacity = value,
            Action::Interval(interval) => settings.interval = interval,
            Action::BatterySaver(on) => settings.battery_saver = on,
            Action::Span(span) => settings.span = span,
            Action::Bits(on) => settings.bits = on,
            Action::SiteNames(on) => settings.site_names = on,
            Action::UseLimit(on) => settings.limit = on.then_some(FIRST_LIMIT),
            Action::Renewal(renewal) => {
                if let Some(limit) = &mut settings.limit {
                    limit.renewal = renewal;
                }
            }
            Action::MeteredOnly(on) => {
                if let Some(limit) = &mut settings.limit {
                    limit.metered_only = on;
                }
            }
            Action::AlertNewApps(on) => settings.alerts.new_apps = on,
            Action::QuietCalls(on) => settings.alerts.quiet_calls = on,
            Action::QuietNights(on) => settings.alerts.quiet_nights = on,
            Action::Unmute(index) => {
                if let Some(name) = settings.alerts.muted.keys().nth(index).cloned() {
                    settings.alerts.muted.remove(&name);
                }
            }
            Action::AlertLongUploads(on) => settings.alerts.long_uploads = on,
            Action::Transfer(index) => return self.open_transfer(index),
            Action::TransferDirection(direction) => return self.transfer_direction(direction),
            Action::AlertHeavyUse(bytes) => settings.alerts.heavy_use = bytes,
            Action::RemoveAppLimit(index) => {
                let app = settings.alerts.app_limits.keys().nth(index).cloned();
                app.and_then(|app| settings.alerts.app_limits.remove(&app));
            }
            Action::AlertNewPorts(on) => settings.alerts.new_ports = on,
            Action::AlertCalls(on) => settings.alerts.calls = on,
            Action::AlertNewCountries(on) => settings.alerts.new_countries = on,
            Action::AnswerAssistants(on) => settings.assistants = on,
            Action::RemoveVpnApp(index) => {
                let mut place = 0..;
                settings.alerts.vpn_apps.retain(|_| place.next() != Some(index));
            }
            // Resetting preferences must not erase events or expose hidden network details.
            Action::RestoreDefaults => {
                let Rules { app_limits, vpn_apps, transfers, .. } = std::mem::take(&mut settings.alerts);
                let alerts = Rules { app_limits, vpn_apps, transfers, ..Rules::default() };
                *settings = Settings {
                    limit: settings.limit,
                    alerts,
                    history_days: settings.history_days,
                    travel_days: settings.travel_days,
                    keep_events: settings.keep_events,
                    privacy: settings.privacy,
                    ..Settings::default()
                };
            }
        }
        self.change_settings()
    }

    /// The file that says how to connect an assistant.
    pub fn steps(&self) -> Option<PathBuf> {
        self.host.folder.0.as_ref().map(|folder| folder.join(Folder::STEPS))
    }

    fn change_settings(&mut self) -> Response {
        self.apply_settings();
        self.store_settings();
        Response::SettingsChanged
    }

    fn store_settings(&mut self) {
        self.save_error = false;
        if let Err(error) = self.host.folder.save(settings_file(&self.host), &self.settings.write()) {
            self.save_error = true;
            eprintln!("bytewatch: cannot store the settings: {error}");
        }
    }

    pub fn show_about(&mut self) {
        self.show_small(false);
        self.cover_map();
        (self.about, self.copy_result, self.menu) = (true, None, None);
        self.dismiss_update();
    }

    /// Current speed of everything together, for a tooltip.
    pub fn status_text(&self) -> String {
        let (texts, units, rate) = (self.texts(), self.units(), self.live.overall.rate);
        let (down, up) = (units.rate(rate.rx), units.rate(rate.tx));
        format!("{TITLE}\n{}: {down}\n{}: {up}", texts.download, texts.upload)
    }

    /// Names of the apps that use the network most right now.
    pub fn busiest(&self, count: usize) -> Vec<String> {
        if self.sharing {
            return Vec::new();
        }
        let speeds = rows::speeds(&self.live, |app| app.series.rate);
        speeds.into_iter().take(count).map(|(_, name, _)| name.to_owned()).collect()
    }

    /// An app and its speed, for a menu.
    pub fn app_line(&self, name: &str) -> String {
        if self.sharing {
            return self.texts().privacy_hidden.to_owned();
        }
        // The menu already chose the names. Sum just this program's launchers
        // without allocating and sorting another ranking for each line.
        let mut rate = crate::model::Rate::default();
        for (id, app) in &self.live.apps {
            if id.name == name {
                rate += app.series.rate;
            }
        }
        let total = rate.rx + rate.tx;
        let speed = if total >= 1. { total } else { 0. };
        format!("{name}   {}", self.units().rate(speed))
    }

    /// Release the window's large backing buffer while only the menu bar remains.
    #[cfg(target_os = "macos")]
    pub(crate) fn release_window_frame(&mut self) {
        self.canvas = self.canvas.sibling();
    }

    /// The logo, `size` pixels wide and high.
    pub fn icon(&mut self, size: usize) -> Image {
        self.cancel_transition();
        icon::image(&mut self.canvas, size)
    }

    /// Speeds and chart independently, or the logo, in black for a menu bar.
    pub fn status_image(&mut self, scale: f32) -> Image {
        let part = match (&self.meter, self.settings.limit) {
            (Some(meter), Some(limit)) if limit.counts(self.metered) && meter.level(limit) > Level::Fine => {
                Some(meter.used() as f64 / limit.bytes.max(1) as f64)
            }
            _ => None,
        };
        let warning = part.map(|part| format!("{:.0}%", (part * 100.0).floor().min(999.0)));
        let rate = self.settings.menu_bar_speeds.then_some(self.live.overall.rate);
        // The letters are too small for other scripts.
        let units = Format { bits: self.settings.bits, ..crate::units::PLAIN };
        let samples = self.settings.menu_bar_chart.then(|| self.live.overall.minute_bars(24));
        let allow = !self.settings.privacy && !self.sharing && !self.is_remote();
        let series = &self.live.overall;
        let latency = self.settings.menu_latency.then(|| {
            series
                .recent(0., 1)
                .first()
                .and_then(|(_, s)| s.latency)
                .map_or_else(|| "– ms".to_owned(), |s| format!("{:.0} ms", (s * 1000.).clamp(0., 9999.)))
        });
        let bars = self.settings.menu_quality.then(|| match series.quality.rating() {
            Some(crate::model::Rating::Good) => 3,
            Some(crate::model::Rating::Fair) => 2,
            Some(crate::model::Rating::Poor) => 1,
            None => 0,
        });
        let vpn = (self.settings.menu_vpn && allow).then(|| self.live.uses_vpn());
        icon::status(
            &mut self.status_canvas,
            Status {
                rate,
                warning: warning.as_deref(),
                samples: samples.as_deref(),
                latency: latency.as_deref(),
                bars,
                vpn,
            },
            &units,
            scale,
        )
    }

    /// Background of the window, for systems that color the title bar.
    pub fn background(&self, system_dark: bool) -> Color {
        self.theme(system_dark).surface
    }

    fn theme(&self, system_dark: bool) -> Theme {
        if self.is_dark(system_dark) { theme::DARK } else { theme::LIGHT }
    }

    /// Draws a frame and returns its pixels (0x00RRGGBB, top row first).
    /// `system_dark` says which colors the system uses.
    pub fn render(&mut self, width: usize, height: usize, scale: f32, system_dark: bool) -> &[u32] {
        self.render_window(width, height, scale, system_dark, false)
    }

    fn draw_frame(&mut self, width: usize, height: usize, scale: f32, system_dark: bool) {
        self.draw_contents(width, height, scale, system_dark);
        self.draw_press();
    }

    fn draw_contents(&mut self, width: usize, height: usize, scale: f32, system_dark: bool) {
        self.poll_install();
        if self.copy_result.is_some_and(|(at, _)| at.elapsed() >= Duration::from_secs(2)) {
            self.copy_result = None;
        }
        let feedback = (self.save_error, self.copy_result.map(|(_, success)| success));
        self.poll_network(false);
        if self.page.is_some() {
            self.poll_profile_network();
        }
        self.diagnostics.poll(self.host.now);
        if let Some(open) = &mut self.page {
            if self.settings.privacy || self.host.remote.is_some() {
                open.speed_test = None;
            } else {
                self.speeds.poll(&mut open.speed_test, self.host.now);
            }
        }
        let size = (width as f32 / scale, height as f32 / scale);
        // Larger text needs a larger window; everything has to stay reachable.
        let room = (size.0 / MIN_SIZE.0).min(size.1 / MIN_SIZE.1);
        self.zoom = if self.is_small() {
            (size.0 / small::WIDTH).max(0.1)
        } else {
            (self.settings.text_size as f32 / 100.0).min(room).max(1.0)
        };
        let size = (size.0 / self.zoom, size.1 / self.zoom);
        if size != self.size {
            self.press = None;
            self.menu = None; // Its place was chosen for the size before.
        }
        self.size = size;
        let theme = self.theme(system_dark);
        self.canvas.rtl = self.is_rtl();
        self.canvas.begin(width, height, scale * self.zoom, theme.surface);
        self.canvas.mirror = self.is_rtl();
        if self.sharing {
            self.draw_shield(theme);
            return;
        }
        let targets = self.targets();
        let end = self.layout().max_scroll(targets.len(), self.row_height());
        self.scroll = self.scroll.clamp(0., end);
        self.row_order.paint(targets);
        let (layout, texts, units, language) = (self.layout(), self.texts(), self.units(), self.language);
        let (page, search, finding) = (self.page(), self.search(), self.finding_lines());
        if let (Some(page), Some(open)) = (&page, &mut self.page) {
            open.scroll = open.scroll.clamp(0., (page.height - layout.page().h).max(0.));
        }
        let grouping = self.grouping();
        let can_switch = self.can_switch_map();
        let limit = match (&self.meter, self.settings.limit) {
            (Some(meter), Some(limit)) => Some((meter, limit)),
            _ => None,
        };
        let (cursor, news) = (self.chosen().map(|(index, _)| index), self.news());
        let newer = news.filter(|news| matches!(news.state, Some(NewestState::Available(_))));

        let returning = self.last_step().is_some();
        let back_label = &self.back_label();
        let has_search = !self.query().is_empty();
        let (model, origins) = (self.frozen.as_ref().unwrap_or(&self.live), self.origins.known());
        let sort = (self.sort, self.descending);
        let pointer = self.pointer.filter(|_| !self.about && self.menu.is_none());
        let layer = if self.stream_visible() || (self.stream.is_none() && can_switch && self.country_map) {
            self.stream_layer()
        } else {
            None
        };
        let mut frame = Frame {
            canvas: &mut self.canvas,
            icons: &mut self.icons,
            layout,
            theme,
            view: self.view,
            pointer,
            language,
            texts,
            units,
            span: self.range.map_or(f64::from(self.settings.span) * 60., |(_, span)| span),
            offset: self.range.map(|(start, _)| start),
            privacy: self.settings.privacy,
            pinned: &self.settings.pinned,
            last_sample: self.last_sample.map(|(at, _)| at),
            figures_end: 0.0,
            links: Vec::new(),
            cursor,
            newer,
        };
        let can_analyze = self.host.remote.is_none()
            && !self.settings.privacy
            && !self.sharing
            && self.view == View::Traffic;
        if let (Some(stream), Some(layer)) = (&mut self.stream, layer) {
            stream.extra.poll(self.host.now);
            if let Some(trace) = &mut stream.trace {
                trace.poll();
            }
            frame.stream_screen(
                stream,
                layer,
                self.ip.iter().any(|v| matches!(v, IpCheck::Waiting(_))),
                self.full_screen,
            );
            self.links = frame.links;
            return;
        }
        if let (Some(page), Some(open)) = (&page, &self.page)
            && open.report == Some(Action::SmallOptions)
        {
            frame.small_options_bar(&self.settings, open);
            frame.page(page, open.scroll, false);
            if self.settings.small_window {
                frame.small_grip(size.1, self.small_drag.is_some());
            }
            if self.about {
                frame.pointer = self.pointer;
                frame.about(news);
            } else {
                frame.feedback(feedback);
            }
            self.links = frame.links;
            return;
        }
        if self.settings.small_window {
            if !self.settings.small_rates_only {
                self.small_scroll = self.small_scroll.min(small::max_scroll(&self.settings, size.1));
            }
            let ping = (self.settings.small_ping && !self.settings.privacy && self.host.remote.is_none())
                .then_some(&self.diagnostics);
            frame.small(model, &self.settings, size.1, self.small_scroll, &mut self.small_list, ping);
            if !self.settings.small_rates_only {
                frame.small_grip(size.1, self.small_drag.is_some());
            }
            frame.feedback(feedback);
            self.links.clear();
            return;
        }
        if let (Some(page), Some(open)) = (&page, &self.page) {
            let title = match open.report {
                Some(Action::Transfer(_)) => texts.transfer_alert,
                Some(Action::Events) => texts.events,
                Some(Action::History) => texts.history,
                Some(Action::Travel) => texts.travel,
                Some(Action::PublicIp) => texts.my_ip,
                Some(Action::Insights) => texts.insights,
                Some(Action::Health) => texts.health,
                Some(Action::Fleet) => texts.fleet,
                Some(Action::Workloads) => texts.workloads,
                Some(Action::Processes) => texts.processes,
                Some(Action::Inspect(_)) => texts.inspector,
                _ => texts.settings,
            };
            let field = open.report.is_none().then_some(Field {
                text: &open.query,
                hint: texts.search_settings,
                active: open.finding,
            });
            frame.page_toolbar(title, texts.done, field);
            frame.page(page, open.scroll, !open.query.trim().is_empty());
            if let Some(action) = open.confirm {
                frame.confirmation(action, self.settings.history_days);
            } else if !self.about {
                frame.feedback(feedback);
            }
            if self.about {
                frame.pointer = self.pointer;
                frame.about(news);
            }
            self.links = frame.links;
            return;
        }
        let selected = self.selected.as_ref().and_then(|app| app.find(model));
        let series = selected.as_ref().map_or(&model.overall, |(_, app)| &app.series);
        frame.tabs(model.diagnosis.finding().is_problem());
        let paused = self.frozen.is_some() && self.drag.is_none();
        let countries = grouping == Some(Grouping::Countries);
        let mapping = countries && self.country_map;
        match self.view {
            View::Traffic => frame.rates(series),
            View::Quality => {
                frame.quality(&series.quality);
                if !finding.is_empty() {
                    frame.finding(model.diagnosis.finding(), &finding);
                }
            }
            View::Ports => frame.port_counts(&model.ports),
        }
        if !mapping {
            frame.chart(series, paused);
        }
        let over_marker = !mapping
            && self.frozen.is_none()
            && self.selected.is_none()
            && self.view != View::Ports
            && frame.timeline_markers(&self.events, self.live.measured, countries);
        if let Some((id, app)) = &selected
            && self.app_map.is_some()
        {
            frame.app_title(id, app.path(), back_label);
            let text = frame.mask_query(&self.connection_query);
            frame.search(&Field { text, hint: texts.countries, active: self.searching });
            let (mut rows, all) = destinations::for_app(app, &search, language, sort);
            self.row_order.arrange(&mut rows, |(d, _)| Target::Destination(*d));
            let sum = all.iter().map(|(_, flow)| flow.total.sum()).sum();
            let direction = self.navigation.direction;
            frame.destinations(
                None,
                &rows,
                sum,
                sort,
                self.scroll,
                Some(map_zoom::MapView {
                    layer,
                    zoom: self.map_zoom,
                    direction,
                    sum: all.iter().map(|(_, flow)| direction.bytes(*flow)).sum(),
                }),
            );
            if all.is_empty() {
                frame.empty_list(texts.no_traffic_yet, texts.no_traffic_help);
            } else if rows.is_empty() {
                nothing_found(&mut frame, text);
            }
            let count = count(texts, texts.country_count, named_places(&rows), named_places(&all));
            frame.footer(self.notice, &count, texts.show_connections, None, can_analyze);
        } else if let Some((id, app)) = &selected {
            let text = frame.mask_query(&self.connection_query);
            let mut rows = found_connections(app, &search, sort);
            self.row_order.arrange(&mut rows, |(r, _)| Target::Connection(*r));
            frame.app_title(id, app.path(), back_label);
            let origin = origin::of_app(id, app, origins);
            if id.name != UNATTRIBUTED && self.host.remote.is_none() {
                let limit = self.settings.alerts.app_limits.get(&id.name);
                let limit = limit.map(|limit| (self.watcher.used_today(&id.name), *limit));
                let watched = self.settings.alerts.vpn_apps.contains(&id.name);
                let vpn = (watched || model.uses_vpn()).then_some(watched);
                frame.app_limit(limit, self.typed_limit.as_deref(), vpn);
            }
            // Narrow windows say it at the bottom instead.
            let origin = origin.filter(|origin| frame.origin(origin).is_none());
            let origin = origin.map(|origin| notes::origin_text(&origin, texts));
            frame.search(&Field { text, hint: texts.search_connections, active: self.searching });
            frame.connections(&rows, sort, self.scroll);
            if rows.is_empty() && text.trim().is_empty() {
                frame.empty_list(texts.no_traffic_yet, texts.no_traffic_help);
            } else if rows.is_empty() {
                nothing_found(&mut frame, text);
            }
            let first = (self.scroll / CONNECTION_ROW) as usize;
            let visible = rows.iter().skip(first).take((layout.rows.h / CONNECTION_ROW) as usize + 2);
            let unnamed = visible.filter(|(_, connection)| connection.site.is_none());
            let unnamed = unnamed.filter_map(|(remote, _)| remote.map(|remote| remote.address));
            let mut unnamed = unnamed.filter(|address| !geo::is_local(*address)).peekable();
            // Without lookups the button explains how to get more names.
            let offer = self.lookup.is_none() && unnamed.peek().is_some() && origin.is_none();
            let offer = offer.then_some(texts.show_site_names);
            if let Some(lookup) = &mut self.lookup {
                unnamed.for_each(|address| lookup.ask(&address));
            }
            let count = count(texts, texts.connection_count, rows.len(), app.connections.len());
            let count = if self.saved_range.is_some() {
                format!("{} · {} · {count}", texts.flow_live, texts.session_total)
            } else {
                count
            };
            frame.footer(self.notice, &count, origin.as_deref().unwrap_or(geo::CREDIT), offer, can_analyze);
        } else {
            let text = frame.mask_query(&self.app_query);
            if returning {
                frame.button(layout.back_button(frame.button_width(back_label)), back_label);
            } else if let Some((meter, limit)) = limit {
                frame.limit(&Usage {
                    used: meter.used(),
                    limit: limit.bytes,
                    level: meter.level(limit),
                    top_app: meter.top_app(),
                    counting: limit.counts(self.metered),
                });
            }
            if !returning && let Some(computer) = &self.host.remote {
                frame.other_computer(if self.settings.privacy { texts.privacy_hidden } else { computer });
            } else if !returning && limit.is_none() && self.view == View::Traffic {
                frame.ip_button();
            }
            let is_ports = self.view == View::Ports;
            let hint = if is_ports { texts.search_ports } else { texts.search_apps };
            let is_empty;
            let mut doubt = None;
            frame.search(&Field { text, hint, active: self.searching });
            let (help, counted, shown, all) = match self.view {
                View::Traffic if let Some(grouping) = grouping => {
                    let (mut rows, all) = found_destinations(model, &search, grouping, language, sort);
                    self.row_order.arrange(&mut rows, |(d, _)| Target::Destination(*d));
                    let direction = self.navigation.direction;
                    let sum = all.iter().map(|(_, flow)| flow.total.sum()).sum();
                    frame.destinations(
                        Some(self.group),
                        &rows,
                        sum,
                        sort,
                        self.scroll,
                        mapping.then(|| map_zoom::MapView {
                            layer,
                            zoom: self.map_zoom,
                            direction,
                            sum: all.iter().map(|(_, flow)| direction.bytes(*flow)).sum(),
                        }),
                    );
                    let counted = match grouping {
                        Grouping::Countries => texts.country_count,
                        Grouping::Networks => texts.network_count,
                    };
                    if rows.is_empty() && !all.is_empty() {
                        nothing_found(&mut frame, text);
                    }
                    is_empty = all.is_empty();
                    let help = match grouping {
                        Grouping::Countries if mapping => texts.help_countries,
                        Grouping::Countries | Grouping::Networks => texts.help_destinations,
                    };
                    (help, counted, named_places(&rows), named_places(&all))
                }
                View::Ports => {
                    let mut rows = found_ports(model, &search, sort);
                    self.row_order.arrange(&mut rows, |(port, _)| Target::Port(port.app.clone(), port.port));
                    frame.ports(&rows, sort, self.scroll);
                    let hides_some = self.host.hides_system_ports;
                    let help = if hides_some { texts.help_ports_mac } else { texts.help_ports };
                    is_empty = model.ports.is_empty();
                    if rows.is_empty() && !is_empty {
                        nothing_found(&mut frame, text);
                    }
                    (help, texts.port_count, rows.len(), model.ports.len())
                }
                View::Traffic | View::Quality => {
                    let mut rows = rows::visible_apps(model, &search, sort, &self.open, &self.settings);
                    self.row_order.arrange(&mut rows, |row| Target::App(row.choice.clone()));
                    let origin = |row: &Row<'_>| origin::of_app(&row.id(), &row.app, origins);
                    doubt = frame.apps(&rows, sort, self.scroll, model.uses_vpn(), origin);
                    let is_traffic = self.view == View::Traffic;
                    let help = if is_traffic { texts.help_traffic } else { texts.help_quality };
                    is_empty = model.apps.is_empty();
                    if rows.is_empty() && !is_empty {
                        let filtered = self.settings.active_only
                            && (text.trim().is_empty()
                                || !rows::found_apps(model, &search, sort, &self.open).is_empty());
                        if filtered {
                            frame.inactive_apps();
                        } else {
                            nothing_found(&mut frame, text);
                        }
                    }
                    let all = model.apps.keys().map(|id| &id.name).collect::<BTreeSet<_>>().len();
                    (help, texts.app_count, programs(&rows), all)
                }
            };
            if is_empty && is_ports {
                frame.empty_list(texts.no_ports, texts.no_ports_help);
            } else if is_empty {
                frame.empty_list(texts.no_traffic_yet, texts.no_traffic_help);
            }
            let help = doubt.map_or(help.to_owned(), |origin| notes::origin_text(&origin, texts));
            let help = if !self.settings.privacy
                && !self.sharing
                && self.view == View::Traffic
                && self.group == Group::Apps
                && self.frozen.is_none()
                && self.app_query.is_empty()
            {
                self.insights.spike.as_deref().unwrap_or(&help)
            } else {
                &help
            };
            frame.footer(self.notice, &count(texts, counted, shown, all), help, None, can_analyze);
        }
        let over_switch = can_switch && frame.pointer.is_some_and(|point| frame.on_country_switch(point));
        if !mapping && !over_switch && !over_marker {
            frame.chart_tooltip(series, selected.is_none().then_some(model), self.drag, can_switch);
        }
        if can_switch {
            frame.country_switch(mapping);
            if mapping {
                frame.zoom_controls(self.map_zoom.factor);
                frame.direction_controls(self.navigation.direction);
                if let Some(layer) = layer {
                    frame.layer_controls(layer);
                }
            }
        }
        if self.view == View::Traffic && selected.is_none() {
            frame.coverage(model, (can_analyze && self.frozen.is_none()).then_some(&self.insights));
        }
        if let Some(card) = self.alerts.last() {
            let alert = &card.alert;
            let origin = if matches!(alert.kind, Kind::NewApp) {
                origins.get(&alert.path).filter(|_| {
                    crate::collect::program_name(&alert.path).as_deref() == Some(alert.app.as_str())
                })
            } else {
                None
            };
            frame.alert(card, origin);
        } else if self.updates.announce()
            && let Some(news) = news
            && self.drag.is_none()
            && self.menu.is_none()
            && !self.save_error
            && self.copy_result.is_none()
            && !self.about
        {
            let visible = self.links.iter().any(|(_, link)| matches!(link, Link::UpdateDetails));
            frame.update_notice(news, visible);
        }
        if self.drag.is_none() {
            frame.button_names(has_search, &self.open);
        }
        if let Some(menu) = &self.menu {
            frame.menu(menu);
        }
        if self.about {
            frame.pointer = self.pointer;
            frame.links.clear(); // Everything else is behind the card.
            frame.about(news);
        } else if self.menu.is_none() {
            frame.feedback(feedback);
        }
        self.links = frame.links;
    }
}

fn timestamp(at: Moment) -> String {
    format!("{} {:02}:{:02}:{:02}", at.date, at.seconds / 3600, at.seconds / 60 % 60, at.seconds % 60)
}

fn settings_file(host: &Host) -> &'static str {
    if host.remote.is_some() { Folder::REMOTE_SETTINGS } else { Folder::SETTINGS }
}

fn type_into(text: &mut String, c: char) {
    if !c.is_control() && text.chars().count() < LONGEST_AMOUNT {
        text.push(c);
    }
}

type Flows = Vec<(Destination, Flow)>;

fn named_places(rows: &[(Destination, Flow)]) -> usize {
    rows.iter().filter(|(d, _)| matches!(d, Destination::Country(_) | Destination::Network(_))).count()
}

/// The rows that match, and all of them.
fn found_destinations(
    model: &Model,
    search: &Search,
    grouping: Grouping,
    language: Language,
    (by, descending): (SortBy, bool),
) -> (Flows, Flows) {
    let name = |destination: &Destination| destination_name(destination, language).to_owned();
    let all = model.destinations(grouping, by, descending, name);
    let rows = all.iter().filter(|(destination, _)| search.destination(destination)).copied().collect();
    (rows, all)
}

/// Open ports, and whether their app has traffic to show.
fn found_ports<'a>(
    model: &'a Model,
    search: &Search,
    (by, descending): (SortBy, bool),
) -> Vec<(&'a OpenPort, bool)> {
    let rows = model.sorted_ports(by, descending).into_iter().filter(|open| search.port(open));
    rows.map(|open| (open, model.apps.contains_key(&open.app))).collect()
}

fn found_connections<'a>(
    app: &'a AppTraffic,
    search: &Search,
    (by, descending): (SortBy, bool),
) -> Vec<(Option<Remote>, &'a Connection)> {
    let mut rows = app.sorted_connections(by, descending);
    rows.retain(|(remote, connection)| search.connection(*remote, connection));
    rows
}

fn nothing_found(frame: &mut Frame<'_>, query: &str) {
    let title = fill(frame.texts.nothing_matches, &[query.trim()]);
    frame.empty_list(&title, frame.texts.nothing_matches_help);
}

/// "Apps: 12" or "Apps: 3 of 12".
fn count(texts: &Texts, name: &str, shown: usize, all: usize) -> String {
    let all_text = all.to_string();
    let number = if shown == all { all_text } else { fill(texts.some_of, &[&shown.to_string(), &all_text]) };
    fill(name, &[&number])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::Country;
    use crate::gfx::{Coverage, Drawn};
    use crate::i18n::ENGLISH;
    use crate::model::{Listener, Owner, Protocol, Quality, Reading, Remote, Route, Traffic, Usage};
    use crate::origin::{Origin, Source};
    use crate::quota::{Date, Moment};
    use crate::settings::HEAVY_USE;
    use std::sync::Arc;

    fn usage(name: &str, rx: u64, tx: u64) -> Usage {
        let remote = Remote { address: [8, 8, 8, 8].into(), port: 443, protocol: Protocol::Tcp };
        let owner = Arc::new(Owner::from(name));
        let traffic = Traffic { rx, tx };
        let quality = Quality::new(rx as f64 / 1e6, 0.001, 0, traffic);
        Usage {
            udp_without_peer: crate::model::Traffic::default(),
            owner,
            remote: Some(remote),
            route: None,
            traffic,
            quality,
        }
    }

    fn app(names: &[&str]) -> App {
        app_on(Host::default(), names)
    }

    fn app_on(host: Host, names: &[&str]) -> App {
        let mut app = App::new(Font::system().expect("a system font"), host);
        let apps = names.iter().enumerate().map(|(i, name)| usage(name, 1000 * (i as u64 + 1), 10)).collect();
        let reading =
            Reading { total: Traffic { rx: 9000, tx: 90 }, apps, complete: true, ..Reading::default() };
        app.update(Update { reading, seconds: 1.0, notice: None });
        app.render(860, 640, 1.0, true);
        app
    }

    fn center(r: Rect) -> (f32, f32) {
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    fn click(app: &mut App, r: Rect) -> Response {
        let (x, y) = center(r);
        app.handle(Event::Click(x, y))
    }

    #[test]
    fn live_rows_hold_identity_until_pointer_leaves_and_never_retarget_a_click() {
        let mut app = app(&["mail", "browser"]);
        app.sort = SortBy::Download;
        app.render(860, 640, 1., true);
        let (x, y) = center(app.layout().row(0, ROW, 0.));
        app.handle(Event::PointerMoved(x, y));
        let first = Target::App("browser".into());
        assert_eq!(app.targets()[0], first);
        let reading = Reading { apps: vec![usage("mail", 30000, 100)], complete: true, ..Reading::default() };
        app.update(Update { reading, seconds: 1., notice: None });
        app.render(860, 640, 1., true);
        assert_eq!(app.targets()[0], first);
        app.settings.active_only = true;
        app.render(860, 640, 1., true);
        app.handle(Event::PointerMoved(x + 1., y));
        assert_eq!(app.handle(Event::Click(x, y)), Response::Nothing);
        assert_eq!(app.handle(Event::RightClick(x, y)), Response::Nothing);
        assert!(app.selected.is_none());
        app.handle(Event::PointerLeft);
        app.settings.active_only = false;
        assert_eq!(app.targets()[0], Target::App("mail".into()));
    }

    #[test]
    fn clicking_an_app_shows_its_connections() {
        let mut app = app(&["small", "large"]);
        let first = app.layout().row(0, ROW, 0.0);
        click(&mut app, first);
        assert_eq!(app.selected, Some("large".into()));
        app.render(860, 640, 1.0, true);
        let row = app.layout().row(0, CONNECTION_ROW, 0.);
        assert_eq!(click(&mut app, row), Response::Redraw);
        assert_eq!(app.page.as_ref().unwrap().report, Some(Action::Inspect(usage("large", 1, 1).remote)));
        app.handle(Event::Key(Key::Escape));
        assert_eq!(app.chosen().unwrap().1, Target::Connection(usage("large", 1, 1).remote));
        app.render(860, 640, 1.0, true);
        let back = app.layout().back_button(app.button_width(ENGLISH.back_to_apps));
        click(&mut app, back);
        assert_eq!(app.selected, None);
    }

    /// Traffic of "git", started by each of these.
    fn started_by(app: &mut App, starters: &[&str]) {
        let git = |starter: &&str| {
            let id = AppId { name: "git".into(), via: vec![(*starter).to_owned()] };
            Usage { owner: Arc::new(Owner { app: id, ..Owner::default() }), ..usage("", 5000, 0) }
        };
        let apps = starters.iter().map(git).collect();
        let reading = Reading { apps, complete: true, ..Reading::default() };
        app.update(Update { reading, seconds: 1.0, notice: None });
    }

    fn key(app: &mut App, key: Key) -> Response {
        app.handle(Event::Key(key))
    }

    #[test]
    fn the_keyboard_reaches_every_row() {
        let names: Vec<_> = (0..40).map(|i| format!("app{i:02}")).collect();
        let mut app = app(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let chosen = |app: &App| app.chosen().map(|(index, _)| index);
        assert_eq!((chosen(&app), key(&mut app, Key::Copy)), (None, Response::Nothing));
        key(&mut app, Key::Down);
        key(&mut app, Key::Down);
        assert_eq!((chosen(&app), app.scroll), (Some(1), 0.0));
        for _ in 0..60 {
            key(&mut app, Key::Down);
        }
        assert_eq!(chosen(&app), Some(39));
        let row = app.layout().row(39, ROW, app.scroll);
        assert!(app.layout().rows.contains(center(row)));
        app.render(860, 640, 1.0, true);
        assert_eq!((key(&mut app, Key::Copy), app.subject()), (Response::Copy, "app00"));

        // The same row is chosen again after a look at its connections.
        let scroll = app.scroll;
        key(&mut app, Key::Enter);
        assert_eq!((&app.selected, chosen(&app)), (&Some("app00".into()), None));
        key(&mut app, Key::Down);
        assert_eq!((key(&mut app, Key::Copy), app.subject()), (Response::Copy, "8.8.8.8"));
        key(&mut app, Key::Escape);
        assert_eq!((chosen(&app), app.scroll), (Some(39), scroll));
        for _ in 0..60 {
            key(&mut app, Key::Up);
        }
        assert_eq!((chosen(&app), app.scroll), (Some(0), 0.0));
        key(&mut app, Key::Escape);
        assert_eq!(chosen(&app), None);

        // Without a chosen row, it starts with what is visible.
        app.handle(Event::Scroll(10.0 * ROW));
        key(&mut app, Key::Down);
        assert_eq!(chosen(&app), Some(10));
        type_text(&mut app, "app07");
        key(&mut app, Key::Enter);
        assert_eq!(app.selected, Some("app07".into()));
    }

    #[test]
    fn arrow_keys_open_the_ways_of_a_program() {
        let mut app = app(&["mail"]);
        started_by(&mut app, &["Terminal", "Editor"]);
        key(&mut app, Key::Down);
        key(&mut app, Key::Right);
        assert_eq!(app.targets().len(), 4);
        key(&mut app, Key::Down);
        assert!(matches!(app.chosen(), Some((1, Target::App(Choice::Way(_))))));
        key(&mut app, Key::Left);
        assert_eq!((app.targets().len(), app.chosen().unwrap().0), (2, 0));
        key(&mut app, Key::Down);
        key(&mut app, Key::Right); // This one was started in one way only.
        assert_eq!(app.targets().len(), 2);
    }

    fn right_click(app: &mut App, r: Rect) -> Vec<&'static str> {
        let (x, y) = center(r);
        assert_eq!(app.handle(Event::RightClick(x, y)), Response::Redraw);
        app.render(860, 640, 1.0, true);
        app.menu.as_ref().map(Menu::names).unwrap_or_default()
    }

    fn choose(app: &mut App, name: &str) -> Response {
        let item = app.menu.as_ref().expect("an open menu").area_of(name);
        let response = click(app, item);
        assert!(app.menu.is_none());
        response
    }

    #[test]
    fn a_row_has_a_menu() {
        let host = Host { file: |path| Some(format!("/disk{path}")), ..Host::default() };
        let mut app = app_on(host, &["small"]);
        let owner = Owner { path: "/bin/tool".into(), ..Owner::from("tool") };
        let apps = vec![Usage { owner: Arc::new(owner), ..usage("tool", 9000, 9) }];
        let sites = vec![([8, 8, 8, 8].into(), "dns.google".to_owned())];
        let reading = Reading { apps, sites, complete: true, ..Reading::default() };
        app.update(Update { reading, seconds: 1.0, notice: None });
        app.render(860, 640, 1.0, true);

        let texts = &ENGLISH;
        let row = |app: &App, index| app.layout().row(index, ROW, 0.0);
        let first = row(&app, 0);
        assert_eq!(
            right_click(&mut app, first),
            [
                texts.show_connections,
                texts.copy_name,
                texts.copy_path,
                texts.show_in_folder,
                texts.pin_app,
                texts.transfer_alert
            ]
        );
        assert_eq!((choose(&mut app, texts.copy_path), app.subject()), (Response::Copy, "/disk/bin/tool"));
        right_click(&mut app, first);
        assert_eq!(choose(&mut app, texts.show_in_folder), Response::ShowInFolder);
        // Nobody knows where this one is.
        let second = row(&app, 1);
        assert_eq!(
            right_click(&mut app, second),
            [texts.show_connections, texts.copy_name, texts.pin_app, texts.transfer_alert]
        );
        assert_eq!(app.cursor, Some(Target::App("small".into())));
        // A click elsewhere only closes the menu.
        assert_eq!(click(&mut app, first), Response::Redraw);
        assert!(app.menu.is_none() && app.selected.is_none());

        right_click(&mut app, first);
        key(&mut app, Key::Down);
        key(&mut app, Key::Up);
        key(&mut app, Key::Down);
        key(&mut app, Key::Enter);
        assert_eq!(app.selected, Some("tool".into()));
        app.render(860, 640, 1.0, true);
        let connection = app.layout().row(0, CONNECTION_ROW, 0.0);
        assert_eq!(right_click(&mut app, connection), [texts.copy_address, texts.copy_site]);
        assert_eq!((choose(&mut app, texts.copy_site), app.subject()), (Response::Copy, "dns.google"));
        // Elsewhere, it is about the app.
        let title = Rect::new(400.0, 60.0, 10.0, 10.0);
        assert_eq!(
            right_click(&mut app, title),
            [texts.copy_name, texts.copy_path, texts.show_in_folder, texts.transfer_alert]
        );
        assert!(!app.is_title_bar((400.0, 10.0)));
        key(&mut app, Key::Escape);
        assert!(app.menu.is_none() && app.selected.is_some());

        // The key opens it below the row, and everything else closes it.
        for close in [Event::Scroll(1.0), Event::Text('x'), Event::Key(Key::Tab)] {
            app.handle(Event::Key(Key::Escape));
            app.handle(Event::Key(Key::Escape));
            key(&mut app, Key::Down);
            key(&mut app, Key::Menu);
            assert!(app.menu.is_some(), "{close:?}");
            app.handle(close);
            assert!(app.menu.is_none(), "{close:?}");
        }
    }

    #[test]
    fn menus_stay_inside_the_window_in_every_language() {
        let mut app = app(&["a"]);
        app.settings.alerts.new_apps = true;
        for language in Language::ALL {
            app.language = language;
            for (width, height) in [(560, 460), (1100, 700)] {
                app.render(width, height, 1.0, true);
                for at in [(1.0, 1.0), (width as f32 - 1.0, height as f32 - 1.0)] {
                    app.menu = None;
                    app.open_menu(Some(&Target::App("a".into())), at);
                    app.render(width, height, 1.0, true);
                    let menu = app.menu.as_ref().expect("an open menu");
                    let area = menu.area_of(language.texts().copy_name);
                    assert!(area.x > 0.0 && area.right() < width as f32, "{language:?}");
                    assert!(area.y > 0.0 && area.bottom() < height as f32, "{language:?}");
                    let last = menu.area_of(language.texts().mute_indefinitely);
                    assert!(last.bottom() < height as f32, "{language:?}");
                }
            }
        }
        app.render(700, 500, 1.0, true); // Its place was for another size.
        assert!(app.menu.is_none());
    }

    #[test]
    fn ports_and_countries_have_menus_too() {
        let mut app = app(&["server"]);
        let owner = Arc::new(Owner::from("server"));
        let listeners = vec![Listener { owner, address: [0; 4].into(), port: 80 }];
        let reading = Reading { listeners, complete: true, ..Reading::default() };
        app.update(Update { reading, seconds: 1.0, notice: None });
        app.show(View::Ports);
        app.render(860, 640, 1.0, true);
        let row = app.layout().row(0, ROW, 0.0);
        assert_eq!(right_click(&mut app, row), [ENGLISH.show_connections, ENGLISH.copy_name]);
        choose(&mut app, ENGLISH.show_connections);
        assert_eq!(app.selected, Some("server".into()));

        app.select(None);
        app.group(Group::Countries);
        app.render(860, 640, 1.0, true);
        let row = app.layout().row(0, ROW, 0.0);
        assert_eq!(right_click(&mut app, row), [ENGLISH.show_apps, ENGLISH.copy_name]);
        assert_eq!((choose(&mut app, ENGLISH.copy_name), app.subject()), (Response::Copy, "United States"));
    }

    #[test]
    fn copy_feedback_waits_for_the_platform_and_expires_in_both_views() {
        let mut app = app(&["browser"]);
        let footer = |app: &mut App| app.render(860, 640, 1., true)[590 * 860..].to_vec();
        for report in [false, true] {
            if report {
                app.show_settings();
                press(&mut app, Action::History);
            }
            let before = footer(&mut app);
            assert_eq!(app.hand_over("address".into(), Response::Copy), Response::Copy);
            assert!(footer(&mut app) == before);
            app.copy_finished(false);
            let failed = footer(&mut app);
            assert!(failed != before);
            app.hand_over("retry".into(), Response::Copy);
            assert!(footer(&mut app) == before);
            app.copy_finished(true);
            let copied = footer(&mut app);
            assert!(copied != before && copied != failed);
            app.copy_result.as_mut().unwrap().0 -= Duration::from_secs(3);
            assert!(footer(&mut app) == before);
        }
    }

    #[test]
    fn save_failure_is_visible_and_retry_writes_the_pending_settings() {
        let path = std::env::temp_dir().join(format!("bytewatch-retry-{}", std::process::id()));
        std::fs::write(&path, "blocked").unwrap();
        let mut app = app_on(Host { folder: Folder(Some(path.clone())), ..Host::default() }, &[]);
        app.show_settings();
        app.act(Action::Bits(true));
        assert!(app.save_error);
        app.render(560, 460, 1., true);
        std::fs::remove_file(&path).unwrap();
        app.handle(Event::Click(280., 425.));
        assert!(!app.save_error);
        assert!(path.join(Folder::SETTINGS).exists());
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn sidebar_is_fixed_while_scrolling_and_restores_the_selected_section() {
        let mut app = app(&["a"]);
        app.show_settings();
        app.render(560, 460, 1., true);
        let page = app.page().unwrap();
        let jumps: Vec<_> = page.actions().into_iter().filter(|a| matches!(a, Action::Jump(_))).collect();
        let history = page.area_of(Action::History).unwrap();
        click(&mut app, page.area_of(jumps[1]).unwrap());
        let scroll = app.page.as_ref().unwrap().scroll;
        assert!(scroll > 0.);
        click(&mut app, history);
        assert_eq!(app.page.as_ref().unwrap().report, Some(Action::History));
        key(&mut app, Key::Escape);
        assert_eq!(app.page.as_ref().unwrap().scroll, scroll);
        click(&mut app, page.area_of(jumps[0]).unwrap());
        assert_eq!(app.page.as_ref().unwrap().scroll, 0.);
    }

    #[test]
    fn a_new_version_is_found_and_shown() {
        let path = std::env::temp_dir().join(format!("bytewatch-version-{}", std::process::id()));
        let host = Host {
            folder: Folder(Some(path.clone())),
            newest: || crate::newest::Version::read("999.1.0"),
            update_command: "brew upgrade",
            ..Host::default()
        };
        let mut app = app_on(host, &["a"]);
        assert!(app.news().unwrap().state.is_none());
        app.show_about();
        let button = link(&mut app, &Link::CheckVersions);
        assert_eq!(click(&mut app, button), Response::Redraw);
        assert!(!app.settings.new_versions && app.about);
        for _ in 0..2000 {
            app.update(Update { reading: Reading::default(), seconds: 0.0, notice: None });
            if matches!(app.news().unwrap().state, Some(NewestState::Available(_))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        for size in [(560, 460), (860, 640)] {
            app.render(size.0, size.1, 1.0, false);
            let card = app.layout().about_card(News::height(app.news()));
            assert!(card.y >= 0.0 && card.bottom() <= size.1 as f32, "{size:?}");
        }
        let button = link(&mut app, &Link::CopyCommand);
        assert_eq!((click(&mut app, button), app.subject()), (Response::Copy, "brew upgrade"));
        assert!(app.about && app.news().unwrap().copied.is_none());
        app.copy_finished(false);
        assert_eq!(app.news().unwrap().copied, Some(false));
        let retry = link(&mut app, &Link::CopyCommand);
        assert_eq!(click(&mut app, retry), Response::Copy);
        assert!(app.news().unwrap().copied.is_none());
        app.copy_finished(true);
        assert_eq!(app.news().unwrap().copied, Some(true));
        // Nothing behind the card can be clicked.
        assert_eq!(app.links.len(), 2);
        assert!(!path.join(Folder::VERSION).exists());
        app.host.update_command = "";
        let button = link(&mut app, &Link::OpenDownload);
        assert_eq!(click(&mut app, button), Response::OpenDownload);
        app.host.update_command = "brew upgrade";
        app.host.install_update = Some(|version| version.to_string() == "999.1.0");
        let install = Link::InstallUpdate(Version::read("999.1.0").unwrap());
        let button = link(&mut app, &install);
        assert_eq!(app.news().unwrap().install, Some(view::Install::Ready));
        assert_eq!(click(&mut app, button), Response::Redraw);
        assert_eq!(app.follow(install), Response::Nothing);
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(1));
            app.render(560, 460, 1., true);
            if app.news().unwrap().install != Some(view::Install::Running) {
                break;
            }
        }
        assert_eq!(app.news().unwrap().install, Some(view::Install::Complete));
        assert!(!app.links.iter().any(|(_, link)| matches!(link, Link::InstallUpdate(_))));
        assert!(!path.join(Folder::VERSION).exists());
        assert!(!path.join(Folder::SETTINGS).exists());
        if path.exists() {
            std::fs::remove_dir_all(path).unwrap();
        }
    }

    fn update_host(case: &str, auto: bool) -> Host {
        let path = std::env::temp_dir().join(format!("bytewatch-{case}-{}", std::process::id()));
        let folder = Folder(Some(path));
        let settings = Settings { new_versions: true, auto_update: auto, ..Settings::default() };
        folder.save(Folder::SETTINGS, &settings.write()).unwrap();
        Host {
            folder,
            newest: || Version::read("999.2.0"),
            update_command: "brew upgrade",
            install_update: Some(|_| true),
            ..Host::default()
        }
    }

    fn settle_update(app: &mut App, metered: bool) {
        for _ in 0..2000 {
            let reading = Reading { metered, ..Reading::default() };
            app.update(Update { reading, seconds: 0., notice: None });
            let news = app.news().unwrap();
            if news.state != Some(NewestState::Checking) && news.install != Some(view::Install::Running) {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("update worker did not settle");
    }

    #[test]
    fn version_notice_waits_until_the_pointer_leaves_its_target() {
        let host = update_host("notice-pointer", false);
        let mut app = App::new(Font::system().unwrap(), host.clone());
        let visible = |app: &App| app.links.iter().any(|(_, link)| matches!(link, Link::UpdateDetails));
        settle_update(&mut app, false);
        app.handle(Event::PointerMoved(430., 568.));
        app.render(860, 640, 1., true);
        assert!(app.updates.announce());
        assert!(!visible(&app), "pointer {:?}, footer {}", app.pointer, app.layout().footer.y);
        app.handle(Event::PointerMoved(10., 100.));
        let close = link(&mut app, &Link::DismissUpdate);
        app.handle(Event::PointerMoved(close.x + 12., close.y + 12.));
        assert_eq!(link(&mut app, &Link::DismissUpdate).x, close.x);
        assert_eq!(click(&mut app, close), Response::Redraw);
        assert!(!app.about && !app.updates.announce());
        std::fs::remove_dir_all(host.folder.0.unwrap()).unwrap();
    }

    #[test]
    fn version_notice_dismissal_is_per_release_and_auto_install_is_separate() {
        let host = update_host("notice", false);
        let mut app = app_on(host.clone(), &[]);
        settle_update(&mut app, false);
        assert_eq!(app.news().unwrap().install, Some(view::Install::Ready));
        let close = link(&mut app, &Link::DismissUpdate);
        assert_eq!(click(&mut app, close), Response::Redraw);
        assert!(!app.updates.announce());
        let mut again = app_on(host.clone(), &[]);
        assert!(!again.updates.announce());
        again.show_settings();
        press(&mut again, Action::AutoUpdate(true));
        assert!(again.settings.auto_update);
        // The cached release alone must never authorize an installation.
        settle_update(&mut again, false);
        assert_eq!(again.news().unwrap().install, Some(view::Install::Ready));
        press(&mut again, Action::NewVersions(false));
        assert!(!again.settings.auto_update && again.news().unwrap().state.is_none());
        assert!(again.page().unwrap().area_of(Action::AutoUpdate(true)).is_none());
        assert!(host.folder.load(Folder::VERSION).is_empty());

        let newer = update_host("next", false);
        newer
            .folder
            .save(Folder::VERSION, "newest = 999.1.0\nasked = -86400\ndismissed = 999.1.0\n")
            .unwrap();
        let mut next = app_on(newer.clone(), &[]);
        settle_update(&mut next, false);
        let details = link(&mut next, &Link::UpdateDetails);
        assert_eq!(click(&mut next, details), Response::Redraw);
        assert!(next.about && !next.updates.announce());
        std::fs::remove_dir_all(newer.folder.0.unwrap()).unwrap();
        std::fs::remove_dir_all(host.folder.0.unwrap()).unwrap();
    }

    #[test]
    fn automatic_update_waits_for_measurement_and_checks_again_next_day() {
        let host = update_host("metered", true);
        let mut app = App::new(Font::system().unwrap(), host.clone());
        assert_eq!(app.news().unwrap().install, Some(view::Install::Ready));
        settle_update(&mut app, true);
        assert_eq!(app.news().unwrap().install, Some(view::Install::Ready));
        app.show_about();
        assert_eq!(app.follow(Link::CheckVersions), Response::Redraw);
        assert_eq!(app.follow(Link::CheckVersions), Response::Nothing);
        settle_update(&mut app, false);
        assert_eq!(app.news().unwrap().install, Some(view::Install::Ready));
        key(&mut app, Key::Escape);
        app.host.now = || Moment { date: Date { day: 2, ..Date::default() }, seconds: 0 };
        settle_update(&mut app, false);
        assert_eq!(app.news().unwrap().install, Some(view::Install::Complete));
        assert!(app.updates.announce());
        let details = link(&mut app, &Link::UpdateDetails);
        click(&mut app, details);
        app.render(560, 460, 1., true);
        assert!(app.about && !app.updates.announce());
        assert!(app.links.is_empty());
        assert_eq!(app.follow(Link::CheckVersions), Response::Nothing);
        app.show_settings();
        press(&mut app, Action::NewVersions(false));
        assert!(host.folder.load(Folder::VERSION).is_empty());
        assert_eq!(app.news().unwrap().install, Some(view::Install::Complete));
        std::fs::remove_dir_all(host.folder.0.unwrap()).unwrap();
    }

    #[test]
    fn automatic_update_requires_a_persistent_attempt_marker() {
        let host = update_host("no-marker", true);
        host.folder.save("version.txt.new", "occupied").unwrap();
        let mut app = app_on(host.clone(), &[]);
        settle_update(&mut app, false);
        assert_eq!(app.news().unwrap().install, Some(view::Install::Ready));
        assert!(app.updates.announce());
        assert_eq!(host.folder.load("version.txt.new"), "occupied");
        std::fs::remove_dir_all(host.folder.0.unwrap()).unwrap();
    }

    #[test]
    fn failed_automatic_update_can_only_be_retried_manually_even_after_restart() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let mut host = update_host("retry", true);
        host.install_update = Some(|_| CALLS.fetch_add(1, Ordering::Relaxed) > 0);
        let mut app = app_on(host.clone(), &[]);
        settle_update(&mut app, false);
        assert_eq!(app.news().unwrap().install, Some(view::Install::Failed));
        assert!(app.updates.announce());
        let details = link(&mut app, &Link::UpdateDetails);
        click(&mut app, details);
        let version = Version::read("999.2.0").unwrap();
        link(&mut app, &Link::InstallUpdate(version));
        link(&mut app, &Link::CopyCommand);
        assert!(host.folder.load(Folder::VERSION).contains("attempted = 999.2.0"));
        host.now = || Moment { date: Date { day: 2, ..Date::default() }, seconds: 0 };
        let mut again = app_on(host.clone(), &[]);
        settle_update(&mut again, false);
        assert_eq!(CALLS.load(Ordering::Relaxed), 1);
        assert!(!again.updates.announce());
        assert_eq!(again.follow(Link::InstallUpdate(version)), Response::Nothing);
        again.show_about();
        assert_eq!(again.follow(Link::InstallUpdate(Version::current())), Response::Nothing);
        let retry = link(&mut again, &Link::InstallUpdate(version));
        assert_eq!(click(&mut again, retry), Response::Redraw);
        settle_update(&mut again, false);
        assert_eq!(CALLS.load(Ordering::Relaxed), 2);
        assert_eq!(again.news().unwrap().install, Some(view::Install::Complete));
        std::fs::remove_dir_all(host.folder.0.unwrap()).unwrap();
    }

    #[test]
    fn one_off_check_has_no_timer_and_no_installer_on_manual_builds() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CHECKS: AtomicUsize = AtomicUsize::new(0);
        let mut app = app_on(
            Host {
                newest: || {
                    CHECKS.fetch_add(1, Ordering::Relaxed);
                    None
                },
                ..Host::default()
            },
            &[],
        );
        app.show_about();
        app.follow(Link::CheckVersions);
        settle_update(&mut app, false);
        assert_eq!(app.news().unwrap().state, Some(NewestState::Failed));
        assert!(app.news().unwrap().install.is_none());
        app.host.now = || Moment { date: Date { day: 2, ..Date::default() }, seconds: 0 };
        settle_update(&mut app, false);
        assert_eq!(CHECKS.load(Ordering::Relaxed), 1);
        let retry = link(&mut app, &Link::CheckVersions);
        click(&mut app, retry);
        settle_update(&mut app, false);
        assert_eq!(CHECKS.load(Ordering::Relaxed), 2);
        app.show_settings();
        press(&mut app, Action::NewVersions(true));
        assert!(app.page().unwrap().area_of(Action::AutoUpdate(true)).is_none());
        assert_eq!(app.act(Action::AutoUpdate(true)), Response::Nothing);
    }
    #[test]
    fn about_keeps_input_out_of_the_window_behind_it() {
        let mut app = app(&["a", "aa", "aaa", "aaaa", "aaaaa", "aaaaaa"]);
        app.handle(Event::Text('a'));
        app.show_about();
        app.render(560, 460, 1., true);
        for event in [
            Event::Scroll(90.),
            Event::Key(Key::Backspace),
            Event::Text('b'),
            Event::Key(Key::Tab),
            Event::Key(Key::Space),
        ] {
            assert_eq!(app.handle(event), Response::Nothing);
        }
        assert!(app.about && app.frozen.is_none());
        assert_eq!(app.query(), "a");
        assert_eq!(app.scroll, 0.);
        assert_eq!(app.view, View::Traffic);
        key(&mut app, Key::Escape);
        assert!(!app.about && app.searching);
        app.select(Some("a".into()));
        app.typed_limit = Some("12".into());
        app.show_about();
        app.handle(Event::Click(10., 10.));
        assert!(!app.about);
        assert_eq!(app.typed_limit.as_deref(), Some("12"));
    }

    #[test]
    fn another_computer_has_a_window_of_its_own() {
        let path = std::env::temp_dir().join(format!("bytewatch-remote-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        let ours = "language = tr\nlimit_bytes = 5000\nanswer_assistants = yes\nlook_for_new_versions = yes\nauto_update_homebrew = yes\n";
        std::fs::write(path.join(Folder::SETTINGS), ours).unwrap();
        let host = Host {
            folder: Folder(Some(path.clone())),
            has_status_item: true,
            open_at_login: |_| Some(true),
            file: |path| Some(path.to_owned()),
            newest: || panic!("nobody asked for this"),
            ..Host::default()
        };
        let mut app = app_on(host.clone().watching("server1", false), &["nginx"]);
        assert_eq!((app.title().as_str(), app.language), ("server1 – Bytewatch", Language::Turkish));
        assert!(app.is_remote() && !app.keeps_running() && app.news().is_none());
        assert!(
            app.meter.is_none()
                && app.desk.is_none()
                && !app.settings.new_versions
                && !app.settings.auto_update
        );

        // The last numbers stay while the connection is lost.
        let lost = Update { reading: Reading::default(), seconds: 0.0, notice: Some(Notice::ConnectionLost) };
        app.update(lost);
        assert_eq!(app.model().overall.total.sum(), 9090);
        assert!(app.notice.is_some());
        let admin = Some(Notice::WindowsNeedsAdmin);
        app.update(Update { reading: Reading::default(), seconds: 1.0, notice: admin });
        assert!(app.notice.is_none());

        for size in [(560, 460), (860, 640)] {
            app.render(size.0, size.1, 1.0, true);
        }
        app.show_settings();
        app.render(860, 640, 1.0, true);
        let page = app.page().unwrap();
        for missing in [Action::UseLimit(true), Action::AnswerAssistants(true), Action::Interval(1000)] {
            assert!(page.area_of(missing).is_none(), "{missing:?}");
        }
        press(&mut app, Action::Appearance(Appearance::Light));
        app.close();
        assert_eq!(std::fs::read_to_string(path.join(Folder::SETTINGS)).unwrap(), ours);
        assert!(!path.join(Folder::USAGE).exists() && !path.join(Folder::ALERTS).exists());
        let again = app_on(host.watching("server2", true), &["nginx"]);
        assert_eq!(again.settings.appearance, Appearance::Light);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn a_program_is_one_row_that_opens() {
        let mut app = app(&["mail"]);
        started_by(&mut app, &["Terminal", "Editor"]);
        let rows = |app: &App| {
            let sort = (app.sort, app.descending);
            let rows = found_apps(app.model(), &app.search(), sort, &app.open);
            let total = |row: &Row<'_>| row.app.series.total.sum();
            rows.iter().map(|row| (row.name().to_owned(), total(row))).collect::<Vec<_>>()
        };
        let row = |name: &str, total| (name.to_owned(), total);
        assert_eq!(rows(&app), [row("git", 10_000), row("mail", 1010)]);
        assert_eq!(app.app_line("git"), "git   10.0 KB/s");
        assert_eq!(app.busiest(5), ["git"]);

        let button = link(&mut app, &Link::Ways("git".into()));
        click(&mut app, button);
        assert_eq!(rows(&app), [row("git", 10_000), row("git", 5000), row("git", 5000), row("mail", 1010)]);
        for (width, height) in [(560, 460), (1300, 720)] {
            app.render(width, height, 1.0, true);
        }
        // The program leads to all of it, and each way to its own part.
        app.render(860, 640, 1.0, true);
        for (index, choice) in [
            (0, Choice::Program("git".into())),
            (1, Choice::Way(AppId { name: "git".into(), via: vec!["Editor".into()] })),
        ] {
            app.open_row(index);
            assert_eq!(app.selected, Some(choice));
            app.render(860, 640, 1.0, true);
            app.handle(Event::Key(Key::Escape));
        }
        let button = link(&mut app, &Link::Ways("git".into()));
        click(&mut app, button);
        assert_eq!(rows(&app).len(), 2);

        // When only one way matches, the row is about that one.
        type_text(&mut app, "terminal");
        assert_eq!(rows(&app), [row("git", 5000)]);
        app.handle(Event::Key(Key::Enter));
        assert!(matches!(&app.selected, Some(Choice::Way(id)) if id.via == ["Terminal"]));
    }

    #[test]
    fn the_way_back_leads_to_the_same_place() {
        let names: Vec<String> = (0..40).map(|index| format!("app {index}")).collect();
        let mut app = app(&names.iter().map(String::as_str).collect::<Vec<_>>());
        app.handle(Event::Scroll(300.0));
        app.open_row(12);
        assert_eq!(app.scroll, 0.0);
        app.handle(Event::Key(Key::Escape));
        assert_eq!(app.scroll, 300.0);
    }

    #[test]
    fn each_view_remembers_how_it_was_sorted() {
        let mut app = app(&["a", "b"]);
        assert_eq!((app.sort, app.descending), (SortBy::Total, true));
        app.sort_by(SortBy::Upload);
        app.show(View::Quality);
        assert_eq!(app.sort, SortBy::Latency);
        app.show(View::Traffic);
        assert_eq!((app.sort, app.descending), (SortBy::Upload, true));
    }

    #[test]
    fn clicking_below_the_last_row_does_nothing() {
        let mut app = app(&["only"]);
        let fourth = app.layout().row(3, ROW, 0.0);
        assert_eq!(click(&mut app, fourth), Response::Nothing);
        assert_eq!(app.selected, None);
    }

    fn type_text(app: &mut App, text: &str) {
        text.chars().for_each(|c| assert_eq!(app.handle(Event::Text(c)), Response::Redraw));
    }

    #[test]
    fn typing_searches_and_enter_opens_the_first_result() {
        let mut app = app(&["mail", "browser"]);
        type_text(&mut app, "mai");
        app.handle(Event::Key(Key::Space)); // Does not pause while searching.
        assert!(app.frozen.is_none());
        app.render(560, 460, 1.0, true);
        app.handle(Event::Key(Key::Enter));
        assert_eq!(app.selected, Some("mail".into()));
        assert_eq!(app.query(), "");
        app.handle(Event::Key(Key::Escape));
        assert_eq!((app.selected.as_ref(), app.query()), (None, "mai "));
        app.handle(Event::Key(Key::Escape));
        assert_eq!(app.query(), "");
    }

    #[test]
    fn a_search_for_a_network_continues_in_the_connections() {
        let mut app = app(&["mail"]);
        type_text(&mut app, "mail google");
        app.handle(Event::Key(Key::Enter));
        assert_eq!((app.selected.is_some(), app.query()), (true, "google"));
        let clear = app.layout().search_clear();
        click(&mut app, clear);
        assert_eq!(app.query(), "");
        type_text(&mut app, "zzz");
        app.render(860, 640, 2.0, false);
        app.handle(Event::Key(Key::Enter)); // Nothing to open here.
        assert!(app.selected.is_some());
    }

    #[test]
    fn the_quality_view_starts_with_the_slowest_app() {
        let mut app = app(&["fast", "slow"]);
        let tab = app.layout().tab(1);
        click(&mut app, tab);
        assert_eq!((app.view, app.sort), (View::Quality, SortBy::Latency));
        for (width, height) in [(560, 460), (880, 720)] {
            app.render(width, height, 1.0, true);
        }
        app.handle(Event::Key(Key::Find));
        app.handle(Event::Key(Key::Enter));
        assert_eq!(app.selected, Some("slow".into()));
        app.render(560, 460, 2.0, false);
        app.handle(Event::Key(Key::Tab));
        assert_eq!((app.view, app.sort), (View::Ports, SortBy::Reach));
        app.handle(Event::Key(Key::Tab));
        assert_eq!((app.view, app.sort), (View::Traffic, SortBy::Total));
    }

    #[test]
    fn a_port_leads_to_the_traffic_of_its_app() {
        let mut app = app(&["server"]);
        let listener = |name: &str, address: [u8; 4], port| Listener {
            owner: Arc::new(Owner::from(name)),
            address: address.into(),
            port,
        };
        let listeners = vec![listener("quiet", [0; 4], 22), listener("server", [127, 0, 0, 1], 80)];
        let reading = Reading { listeners, complete: true, ..Reading::default() };
        app.update(Update { reading, seconds: 1.0, notice: None });
        app.select(Some("server".into()));
        let tab = app.layout().tab(2);
        click(&mut app, tab);
        assert_eq!((app.view, &app.selected), (View::Ports, &None));
        for (width, height) in [(560, 460), (880, 720)] {
            app.render(width, height, 1.0, true);
        }
        // What the network can reach comes first. It has no traffic to show.
        let row = |app: &App, index| app.layout().row(index, layout::ROW, 0.0);
        let first = row(&app, 0);
        click(&mut app, first);
        assert_eq!(app.view, View::Ports);
        let second = row(&app, 1);
        click(&mut app, second);
        assert_eq!((app.view, &app.selected), (View::Traffic, &Some("server".into())));
    }

    #[test]
    fn native_buttons_commit_only_on_release_inside_the_same_target() {
        let mut app = app(&["mail", "server"]);
        app.render(860, 640, 1., true);
        let (x, y) = center(app.layout().tab(1));
        let (other, _) = center(app.layout().tab(2));
        app.handle(Event::Press(x, y));
        app.render(860, 640, 1., true);
        assert_eq!(app.view, View::Traffic);
        app.handle(Event::Lift(other, y));
        assert_eq!(app.view, View::Traffic);
        app.handle(Event::Press(x, y));
        app.handle(Event::PointerLeft);
        app.handle(Event::Lift(x, y));
        assert_eq!(app.view, View::Traffic);
        app.handle(Event::Press(x, y));
        app.handle(Event::Lift(x + 2., y));
        assert_eq!(app.view, View::Quality);
        app.render(860, 640, 1., true);
        let (x, y) = center(app.layout().settings_button());
        app.handle(Event::Press(x, y));
        assert!(app.page.is_none());
        app.handle(Event::Lift(x, y));
        let (x, y) = center(app.page().unwrap().area_of(Action::Privacy(true)).unwrap());
        app.handle(Event::Press(x, y));
        assert!(!app.settings.privacy);
        app.handle(Event::Lift(x, y + 48.));
        assert!(!app.settings.privacy);
        app.handle(Event::Press(x, y));
        app.handle(Event::Lift(x, y));
        assert!(app.settings.privacy);
    }

    #[test]
    fn native_clicks_preserve_rows_and_chart_drag() {
        let mut app = app(&["mail", "server"]);
        app.render(860, 640, 1., true);
        let (x, y) = center(app.layout().row(0, ROW, 0.));
        app.handle(Event::Press(x, y));
        assert!(app.selected.is_none());
        app.handle(Event::Lift(x, y + ROW));
        assert!(app.selected.is_none());
        app.handle(Event::Press(x, y));
        app.handle(Event::Lift(x, y));
        assert!(app.selected.is_some());
        key(&mut app, Key::Escape);
        let (x, y) = center(app.layout().plot);
        app.handle(Event::Press(x, y));
        assert!(app.drag.is_some());
        app.handle(Event::Lift(x + 80., y));
        assert!(app.drag.is_none());
        app.show_small(true);
        app.render(290, 154, 1., true);
        let (x, y) = center(small::settings_button());
        app.handle(Event::Press(x, y));
        assert!(!app.small_options());
        app.handle(Event::Lift(x, y));
        assert!(app.small_options());
        let (x, y) = center(small::grip(app.size.1));
        app.handle(Event::Press(x, y));
        assert!(app.small_drag.is_some());
        app.handle(Event::Lift(x, y));
        assert!(app.small_drag.is_none());
    }

    #[test]
    fn native_map_buttons_wait_for_release_and_drags_do_not_open_countries() {
        let mut app = app_with_countries(&[("mail", "8.8.8.8", 15, 50)]);
        app.group(Group::Countries);
        let (x, y) = center(link(&mut app, &Link::CountryMap(true)));
        app.handle(Event::Press(x, y));
        assert!(!app.country_map);
        app.handle(Event::Lift(x, y));
        assert!(app.country_map);
        app.render(860, 640, 1., true);
        let (x, y) = open_point(&app, Country::by_code(*b"US").unwrap()).unwrap();
        app.handle(Event::Press(x, y));
        assert!(app.map_drag.is_some());
        app.handle(Event::Lift(x, y + 15.));
        assert!(app.map_delay().is_none());
        app.handle(Event::Press(x, y));
        app.handle(Event::Lift(x, y));
        finish_map_action(&mut app);
        assert_eq!(app.group, Group::Apps);
    }

    fn press_back(app: &mut App) {
        app.render(860, 640, 1., true);
        let button = app.layout().back_button(app.button_width(&app.back_label()));
        assert_eq!(click(app, button), Response::Redraw);
    }

    #[test]
    fn navigation_map_returns_through_country_app_and_peer_filters() {
        let mut app = app_with_countries(&[("mail", "8.8.8.8", 400, 15), ("mail", "193.140.0.1", 80, 25)]);
        let us = Destination::Country(Country::by_code(*b"US").unwrap());
        app.group(Group::Countries);
        app.switch_map(true);
        app.map_action(map_zoom::Action::In);
        finish_map_action(&mut app);
        let zoom = app.map_zoom;
        app.navigation.direction = map_zoom::Direction::Upload;
        app.sort_by(SortBy::Name);
        app.open(Target::Destination(us));
        assert_eq!(app.query(), "United States");
        app.open_row(0);
        app.switch_map(true);
        app.navigation.direction = map_zoom::Direction::Download;
        app.open(Target::Destination(us));
        assert_eq!(app.query(), "United States");
        press_back(&mut app);
        assert!(app.app_map.is_some());
        assert_eq!(app.navigation.direction, map_zoom::Direction::Download);
        press_back(&mut app);
        assert!(app.selected.is_some() && app.app_map.is_none());
        assert_eq!(app.query(), "United States");
        key(&mut app, Key::Escape);
        assert!(app.selected.is_none());
        assert_eq!((app.group, app.query()), (Group::Apps, "United States"));
        press_back(&mut app);
        assert_eq!((app.group, app.sort), (Group::Countries, SortBy::Name));
        assert!(app.country_map && app.query().is_empty());
        assert_eq!((app.map_zoom, app.navigation.direction), (zoom, map_zoom::Direction::Upload));
    }

    #[test]
    fn navigation_tabs_and_groups_remember_independent_lists() {
        let mut app = app_with_countries(&[("mail", "8.8.8.8", 400, 15)]);
        type_text(&mut app, "mail");
        app.group(Group::Countries);
        assert!(app.query().is_empty());
        app.switch_map(true);
        type_text(&mut app, "United");
        app.sort_by(SortBy::Name);
        app.render(860, 640, 1., true);
        let tab = app.layout().tab(0);
        click(&mut app, tab);
        assert_eq!(app.group, Group::Countries);
        key(&mut app, Key::Tab);
        assert_eq!((app.view, app.query()), (View::Quality, ""));
        type_text(&mut app, "other");
        key(&mut app, Key::Tab);
        assert_eq!((app.view, app.query()), (View::Ports, ""));
        key(&mut app, Key::Tab);
        assert_eq!((app.group, app.query(), app.sort), (Group::Countries, "United", SortBy::Name));
        assert!(app.country_map);
        app.group(Group::Apps);
        assert_eq!(app.query(), "mail");
        app.group(Group::Countries);
        assert_eq!(app.query(), "United");
        app.show_panel_app("mail");
        press_back(&mut app);
        assert_eq!((app.group, app.query()), (Group::Countries, "United"));
        assert!(app.country_map);
        app.show(View::Quality);
        assert_eq!(app.query(), "other");
    }

    #[test]
    fn navigation_app_map_survives_tab_changes_without_affecting_other_tabs() {
        let mut app = app_with_countries(&[("mail", "8.8.8.8", 40, 50)]);
        app.sort_by(SortBy::Upload);
        app.open_row(0);
        type_text(&mut app, "8.8");
        app.switch_map(true);
        app.show(View::Ports);
        assert!(app.app_map.is_none() && app.selected.is_none());
        app.show(View::Traffic);
        assert!(app.app_map.is_some() && app.selected.is_some());
        press_back(&mut app);
        assert_eq!(app.query(), "8.8");
        app.sort_by(SortBy::Name);
        press_back(&mut app);
        assert_eq!(app.sort, SortBy::Upload);
        assert!(app.selected.is_none());
    }

    #[test]
    fn navigation_live_map_survives_settings_and_reopens_with_an_empty_log() {
        let mut app = app(&["mail"]);
        app.open_stream();
        let reading = Reading { apps: vec![usage("mail", 10, 5)], ..Reading::default() };
        app.record_stream(Moment::default(), &reading, 1.);
        app.handle(Event::Text('+'));
        let zoom = app.stream.as_ref().unwrap().zoom;
        key(&mut app, Key::Settings);
        assert!(app.page.is_some() && !app.stream_visible());
        app.record_stream(Moment::default(), &reading, 1.);
        key(&mut app, Key::Escape);
        assert!(app.stream_visible());
        assert_eq!(app.stream.as_ref().unwrap().records.len(), 1);
        app.stop_monitors();
        assert!(app.stream.is_none());
        app.record_stream(Moment::default(), &reading, 1.);
        app.render(860, 640, 1., true);
        let log = app.stream.as_ref().unwrap();
        assert_eq!(log.zoom, zoom);
        assert!(log.records.is_empty());
        key(&mut app, Key::Small);
        assert!(app.is_small() && app.stream.is_none());
        app.show_small(false);
        app.render(860, 640, 1., true);
        assert!(app.stream_visible());
        app.stop_monitors();
        key(&mut app, Key::ScreenSharing);
        key(&mut app, Key::ScreenSharing);
        app.render(860, 640, 1., true);
        assert!(app.stream.is_none());
    }

    #[test]
    fn navigation_settings_picker_keeps_main_frame_search_and_scroll() {
        let mut app = app(&["mail", "browser"]);
        app.show_settings();
        type_text(&mut app, "app");
        let saved = app.page.as_ref().unwrap().query.clone();
        app.act(Action::SmallOptions);
        assert!(!app.is_small());
        for (w, h) in [(560, 460), (1280, 800)] {
            app.render(w, h, 1., true);
            assert_eq!(app.zoom, 1.);
            let layout = app.layout();
            assert!(layout.search.x > small::picker_mode(layout, false, true).right());
            assert!(layout.page().y > layout.search.bottom());
            click(&mut app, layout.search);
            type_text(&mut app, "mail");
            let row = app.page().unwrap().area_of(Action::SmallApp(1)).unwrap();
            assert!(row.w >= 520.);
            key(&mut app, Key::Escape);
            assert!(app.small_options());
        }
        let done = app.layout().done_button(app.button_width(app.texts().done));
        click(&mut app, done);
        assert!(!app.small_options() && !app.is_small());
        assert_eq!(app.page.as_ref().unwrap().query, saved);
        assert!(!saved.is_empty());
    }

    #[test]
    fn navigation_background_start_is_independent_of_close_and_login() {
        let mut app = app_on(Host { has_status_item: true, ..Host::default() }, &[]);
        assert!(!app.starts_in_background() && app.keeps_running());
        app.show_settings();
        press(&mut app, Action::StartInBackground(true));
        press(&mut app, Action::KeepRunning(false));
        assert!(app.starts_in_background() && !app.keeps_running());
        app.full_screen = true;
        app.render(1440, 900, 1., true);
        assert_eq!(app.layout().tab(0).x, 12.);
        app.full_screen = false;
        if cfg!(target_os = "macos") {
            assert!(app.layout().tab(0).x > 12.);
        }
    }

    #[test]
    fn countries_and_networks_lead_to_their_apps() {
        let mut app = app(&["mail", "browser"]);
        let countries = link(&mut app, &Link::Group(Group::Countries));
        click(&mut app, countries);
        assert_eq!((app.group, app.sort, app.descending), (Group::Countries, SortBy::Total, true));
        for (width, height) in [(560, 460), (880, 720)] {
            app.render(width, height, 1.0, true);
        }
        // Clicking it again sorts by name.
        let countries = link(&mut app, &Link::Group(Group::Countries));
        click(&mut app, countries);
        assert_eq!((app.sort, app.descending), (SortBy::Name, false));
        type_text(&mut app, "zzz");
        app.handle(Event::Key(Key::Enter)); // Nothing to open here.
        assert_eq!(app.group, Group::Countries);
        app.handle(Event::Key(Key::Escape));
        let first = app.layout().row(0, ROW, 0.0);
        click(&mut app, first);
        assert_eq!((app.group, app.query()), (Group::Apps, "United States"));
        assert_eq!(found_apps(app.model(), &app.search(), (app.sort, true), &app.open).len(), 2);
        app.handle(Event::Key(Key::Escape));

        let networks = link(&mut app, &Link::Group(Group::Networks));
        click(&mut app, networks);
        type_text(&mut app, "google");
        app.handle(Event::Key(Key::Enter));
        assert_eq!((app.group, app.query()), (Group::Apps, "AS15169"));
        assert_eq!(found_apps(app.model(), &app.search(), (app.sort, true), &app.open).len(), 2);
    }

    fn app_with_countries_on(host: Host, entries: &[(&str, &str, u64, u64)]) -> App {
        let mut app = App::new(Font::system().expect("a system font"), host);
        let apps = entries
            .iter()
            .map(|(name, address, rx, tx)| {
                let remote = Remote {
                    address: address.parse().expect("an address"),
                    port: 443,
                    protocol: Protocol::Tcp,
                };
                let traffic = Traffic { rx: *rx, tx: *tx };
                Usage {
                    udp_without_peer: crate::model::Traffic::default(),
                    owner: Arc::new(Owner::from(*name)),
                    remote: Some(remote),
                    route: None,
                    traffic,
                    quality: Quality::new(*rx as f64 / 1e6, 0.001, 0, traffic),
                }
            })
            .collect();
        let total = Traffic {
            rx: entries.iter().map(|entry| entry.2).sum(),
            tx: entries.iter().map(|entry| entry.3).sum(),
        };
        let reading = Reading { total, apps, complete: true, ..Reading::default() };
        app.update(Update { reading, seconds: 1.0, notice: None });
        app.render(860, 640, 1.0, true);
        app
    }

    fn app_with_countries(entries: &[(&str, &str, u64, u64)]) -> App {
        app_with_countries_on(Host::default(), entries)
    }

    /// A point inside the country, away from its circles.
    fn open_point(app: &App, country: Country) -> Option<(f32, f32)> {
        let map = app.layout().map();
        let world = geo::world();
        for shape in world.shapes_of(country) {
            let ring = &shape.rings[0];
            let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for &(x, y) in ring {
                (left, right) = (left.min(x), right.max(x));
                (top, bottom) = (top.min(y), bottom.max(y));
            }
            for step in 1..24 {
                for other in 1..24 {
                    let unit = (
                        left + (right - left) * step as f32 / 24.0,
                        top + (bottom - top) * other as f32 / 24.0,
                    );
                    if !shape.contains(unit) {
                        continue;
                    }
                    let point = (map.x + unit.0 * map.w, map.y + unit.1 * map.h);
                    if app.links.iter().all(|(area, _)| !area.contains(point)) {
                        return Some(point);
                    }
                }
            }
        }
        None
    }

    #[test]
    fn country_switch_and_timeline_have_separate_click_targets() {
        let mut app = app_with_countries(&[("browser", "8.8.8.8", 4000, 100)]);
        app.group(Group::Countries);
        app.events.record(
            (app.host.now)(),
            events::Category::Network,
            "sample".into(),
            None,
            Some(app.live.measured),
        );
        app.render(560, 460, 1., true);
        let marker = app.links.iter().find(|(_, link)| matches!(link, Link::Timeline(..))).unwrap().0;
        let map = app.links.iter().find(|(_, link)| *link == Link::CountryMap(true)).unwrap().0;
        assert!(marker.y >= map.bottom());
        click(&mut app, map);
        app.render(560, 460, 1., true);
        assert!(app.country_map);
        assert!(!app.links.iter().any(|(_, link)| matches!(link, Link::Timeline(..))));
    }

    fn finish_map_action(app: &mut App) {
        app.advance_map(std::time::Instant::now() + Duration::from_secs(1));
        assert_eq!(app.map_delay(), None);
    }

    fn click_country(app: &mut App, (x, y): (f32, f32)) {
        app.handle(Event::Click(x, y));
        app.handle(Event::Release(x));
        assert!(app.map_delay().is_some());
        assert_eq!(app.group, Group::Countries);
        finish_map_action(app);
    }

    #[test]
    fn tray_to_program_map_to_inspector_keeps_the_selected_endpoint() {
        let mut app = app_with_countries(&[
            ("mail", "193.140.0.1", 3000, 50),
            ("mail", "8.8.8.8", 500, 20),
            ("browser", "8.8.4.4", 800, 30),
        ]);
        app.show_panel_app("mail");
        app.render(880, 720, 1., true);
        let target = |app: &App, link| app.links.iter().find(|(_, l)| *l == link).unwrap().0;
        let switch = target(&app, Link::CountryMap(true));
        click(&mut app, switch);
        app.render(880, 720, 1., true);
        assert!(app.app_map.is_some());
        let country = Destination::Country(Country::by_code(*b"US").unwrap());
        let marker = target(&app, Link::Destination(country));
        click(&mut app, marker);
        app.handle(Event::Release(center(marker).0));
        app.advance_map(std::time::Instant::now() + Duration::from_secs(1));
        app.render(880, 720, 1., true);
        assert!(app.app_map.is_none());
        assert_eq!(app.selected, Some("mail".into()));
        let [Target::Connection(Some(endpoint))] = app.targets()[..] else { panic!("one matching endpoint") };
        assert_eq!(endpoint.address.to_string(), "8.8.8.8");
        let first = app.layout().row(0, CONNECTION_ROW, 0.);
        click(&mut app, first);
        assert_eq!(app.page.as_ref().unwrap().report, Some(Action::Inspect(Some(endpoint))));
        app.handle(Event::Key(Key::Escape));
        assert_eq!(app.query(), "United States");
        assert!(app.page.is_none());
    }

    #[test]
    fn app_map_is_scoped_and_destination_clicks_do_not_match_names() {
        let mut app = app_with_countries(&[
            ("mail", "193.140.0.1", 3000, 50),
            ("mail", "8.8.8.8", 500, 20),
            ("Türkiye", "8.8.4.4", 800, 30),
            ("sync", "195.186.1.1", 1000, 40),
        ]);
        let tr = Destination::Country(Country::by_code(*b"TR").unwrap());
        app.group(Group::Countries);
        app.open(Target::Destination(tr));
        assert_eq!(app.targets(), [Target::App("mail".into())]);
        app.open_row(0);
        assert_eq!(app.targets().len(), 1);
        app.render(880, 720, 1., true);
        assert!(app.links.iter().any(|(_, link)| *link == Link::CountryMap(true)));
        app.switch_map(true);
        app.render(880, 720, 1., true);
        assert_eq!(app.targets().len(), 2);
        assert_eq!(app.map_rows().iter().map(|(_, f)| f.total.rx).sum::<u64>(), 3500);
        app.switch_map(false);
        assert_eq!(app.query(), "Türkiye");
        app.switch_map(true);
        app.open(Target::Destination(Destination::Country(Country::by_code(*b"US").unwrap())));
        assert!(app.app_map.is_none());
        assert_eq!(app.selected, Some("mail".into()));
        assert_eq!(app.query(), "United States");
        assert_eq!(app.targets().len(), 1);
        app.clear_search();
        assert_eq!(app.targets().len(), 2);
        app.select(None);
        assert_eq!(app.targets(), [Target::App("mail".into())]);
        app.clear_search();
        type_text(&mut app, "Türkiye");
        assert_eq!(app.targets().len(), 2);
    }

    #[test]
    fn the_country_map_opens_apps_and_respects_privacy() {
        let mut app = app_with_countries(&[
            ("browser", "8.8.8.8", 4000, 100),
            ("mail", "193.140.0.1", 3000, 50),
            ("sync", "195.186.1.1", 2000, 25),
        ]);
        // The chart is what the countries view shows first.
        app.group(Group::Countries);
        app.render(880, 720, 1.0, true);
        assert!(!app.country_map);
        let chart_choice =
            app.links.iter().find(|(_, link)| *link == Link::CountryMap(false)).expect("the chart choice").0;
        let map_choice =
            app.links.iter().find(|(_, link)| *link == Link::CountryMap(true)).expect("the map choice").0;
        assert!(app.layout().plot.contains(center(chart_choice)));
        assert!(app.layout().plot.contains(center(map_choice)));
        assert!(chart_choice.h >= 24.0 && map_choice.h >= 24.0);
        assert!(!app.links.iter().any(|(_, link)| matches!(link, Link::Destination(_))));
        assert_eq!(click(&mut app, chart_choice), Response::Nothing);

        // The switch shows the map, and the keyboard menu reaches it too.
        assert_eq!(click(&mut app, map_choice), Response::Redraw);
        assert!(app.country_map);
        app.render(880, 720, 1.0, true);
        assert!(app.links.iter().any(|(_, link)| matches!(link, Link::Destination(_))));
        let chart_choice = app.links.iter().find(|(_, link)| *link == Link::CountryMap(false)).unwrap().0;
        click(&mut app, chart_choice);
        assert!(!app.country_map);
        app.render(880, 720, 1.0, true);
        assert!(!app.links.iter().any(|(_, link)| matches!(link, Link::Destination(_))));
        app.handle(Event::Key(Key::Commands));
        let names = app.menu.as_ref().expect("the commands menu").names();
        let index = names.iter().position(|name| *name == ENGLISH.map).expect("the map command");
        for _ in 0..=index {
            app.handle(Event::Key(Key::Down));
        }
        app.handle(Event::Key(Key::Enter));
        assert!(app.country_map && app.menu.is_none());
        app.handle(Event::Key(Key::Commands));
        let names = app.menu.as_ref().expect("the commands menu").names();
        assert!(names.contains(&ENGLISH.chart), "{names:?}");
        app.handle(Event::Key(Key::Escape));
        assert!(app.menu.is_none());
        app.render(880, 720, 1.0, true);

        for (width, height) in [(560, 460), (880, 720), (1440, 900)] {
            for dark in [true, false] {
                app.render(width, height, 1.0, dark);
                assert!(app.layout().plot.contains(center(app.layout().map())));
                assert!(app.layout().map().h > 80.0);
            }
        }
        app.settings.text_size = 130;
        app.render(880, 720, 1.0, true);
        assert!(app.layout().plot.contains(center(app.layout().map())));
        app.settings.text_size = 100;
        app.render(880, 720, 1.0, true);
        let turkey_country = Country::by_code(*b"TR").unwrap();
        let turkey = Destination::Country(turkey_country);
        let bubble = app
            .links
            .iter()
            .find(|(_, link)| *link == Link::Destination(turkey))
            .expect("a circle for Türkiye")
            .0;
        click_country(&mut app, center(bubble));
        assert_eq!((app.group, app.query()), (Group::Apps, "Türkiye"));
        app.handle(Event::Key(Key::Escape));

        app.group(Group::Countries);
        app.render(880, 720, 1.0, true);
        assert!(app.country_map, "the chosen view stays while the app runs");
        let us_country = Country::by_code(*b"US").unwrap();
        let point = open_point(&app, us_country).expect("a point inside the United States");
        click_country(&mut app, point);
        assert_eq!((app.group, app.query()), (Group::Apps, "United States"));

        // The keyboard reaches the map through the rows and opens them too.
        app.handle(Event::Key(Key::Escape));
        app.group(Group::Countries);
        app.render(880, 720, 1.0, true);
        assert_eq!(key(&mut app, Key::Down), Response::Redraw);
        app.render(880, 720, 1.0, true);
        let first = Destination::Country(Country::by_code(*b"US").unwrap());
        assert!(matches!(app.chosen(), Some((_, Target::Destination(destination))) if destination == first));
        assert_eq!(key(&mut app, Key::Enter), Response::Redraw);
        assert_eq!((app.group, app.query()), (Group::Apps, "United States"));
        app.handle(Event::Key(Key::Escape));

        // Privacy hides the countries on the map and under the pointer.
        app.group(Group::Countries);
        app.render(880, 720, 1.0, true);
        assert!(app.country_map);
        let point = open_point(&app, us_country).expect("a point inside the United States");
        app.settings.privacy = true;
        app.render(880, 720, 1.0, true);
        assert!(!app.links.iter().any(|(_, link)| matches!(link, Link::Destination(_))));
        assert_eq!(app.country_at_map(point), None);
        assert_eq!(app.handle(Event::Click(point.0, point.1)), Response::Nothing);
        assert_eq!(app.group, Group::Countries);

        // Apps and networks keep the chart, without circles or the switch.
        app.settings.privacy = false;
        app.group(Group::Apps);
        app.render(880, 720, 1.0, true);
        assert!(!app.links.iter().any(|(_, link)| matches!(link, Link::Destination(_))));
        assert!(!app.links.iter().any(|(_, link)| matches!(link, Link::CountryMap(_))));
        app.group(Group::Networks);
        app.render(880, 720, 1.0, true);
        assert!(!app.links.iter().any(|(_, link)| matches!(link, Link::Destination(_))));
        assert!(!app.links.iter().any(|(_, link)| matches!(link, Link::CountryMap(_))));
    }

    #[test]
    fn map_zoom_anchors_the_pointer_and_separates_clicks_from_drags() {
        for language in [Language::English, Language::Arabic] {
            let mut app = app_with_countries(&[("mail", "193.140.0.1", 3000, 50)]);
            app.language = language;
            app.group(Group::Countries);
            app.show_country_map(true);
            app.render(880, 720, 1., true);
            let turkey = Destination::Country(Country::by_code(*b"TR").unwrap());
            let marker = |app: &App| {
                let area = app.links.iter().find(|(_, link)| *link == Link::Destination(turkey)).unwrap().0;
                app.map_point(center(area))
            };
            let (x, y) = marker(&app);
            app.handle(Event::PointerMoved(x, y));
            app.handle(Event::Scroll(-200. * 2_f32.ln()));
            app.render(880, 720, 1., true);
            assert!((app.map_zoom.factor - 2.).abs() < 0.01);
            let (u, v) = marker(&app);
            assert!((x - u).hypot(y - v) < 0.1);
            app.handle(Event::Click(x, y));
            app.handle(Event::PointerMoved(x - 23., y + 12.));
            app.handle(Event::Release(x - 23.));
            assert_eq!(app.group, Group::Countries);
            app.render(880, 720, 1., true);
            let (u, v) = marker(&app);
            assert!((u - x + 23.).hypot(v - y - 12.) < 0.1);
            assert_eq!(app.country_at_map(app.map_point((u, v))), Some(turkey));
            click_country(&mut app, (u, v));
            assert_eq!(app.group, Group::Apps);
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn magnification_only_targets_an_unobstructed_country_map() {
        let mut app = app_with_countries(&[("mail", "193.140.0.1", 3000, 50)]);
        app.group(Group::Countries);
        app.render(880, 720, 1., true);
        let (x, y) = center(app.layout().plot);
        assert!(!app.magnify_map(x, y, 1.5));
        app.show_country_map(true);
        app.render(880, 720, 1., true);
        assert!(!app.magnify_map(x, app.layout().rows.y + 10., 1.5));
        assert!(app.magnify_map(x, y, 1.5));
        assert_eq!(app.map_zoom.factor, 1.5);
        app.handle(Event::Key(Key::Commands));
        assert!(!app.magnify_map(x, y, 2.));
        app.handle(Event::Key(Key::Escape));
        assert!(app.magnify_map(x, y, 0.5));
        assert_eq!(app.map_zoom.factor, 1.);
    }

    #[test]
    fn map_double_click_focuses_the_country_without_opening_apps() {
        for language in [Language::English, Language::Arabic] {
            let mut app = app_with_countries(&[("mail", "193.140.0.1", 3000, 50)]);
            app.language = language;
            app.group(Group::Countries);
            app.show_country_map(true);
            app.render(880, 720, 1., true);
            let tr = Country::by_code(*b"TR").unwrap();
            let bubble = |app: &App| {
                let area = app
                    .links
                    .iter()
                    .find(|(_, link)| *link == Link::Destination(Destination::Country(tr)))
                    .unwrap()
                    .0;
                app.map_point(center(area))
            };
            let (x, y) = bubble(&app);
            for _ in 0..2 {
                app.handle(Event::Click(x, y));
                app.handle(Event::Release(x));
            }
            let now = std::time::Instant::now();
            app.advance_map(now + Duration::from_millis(90));
            assert!(app.map_zoom.factor > 1. && app.map_zoom.factor < 2.);
            finish_map_action(&mut app);
            app.render(880, 720, 1., true);
            let (u, v) = bubble(&app);
            let (cx, cy) = center(app.layout().plot);
            assert!((u - cx).hypot(v - cy) < 0.1);
            assert_eq!(app.group, Group::Countries);
            assert_eq!(app.map_zoom.factor, 2.);
            // A second press that turns into a drag cancels the pending navigation.
            app.handle(Event::Click(u, v));
            app.handle(Event::Release(u));
            app.handle(Event::Click(u, v));
            app.handle(Event::PointerMoved(u + 20., v));
            app.handle(Event::Release(u + 20.));
            finish_map_action(&mut app);
            assert_eq!(app.map_zoom.factor, 2.);
            assert_eq!(app.group, Group::Countries);
        }
    }

    #[test]
    fn map_zoom_keys_accumulate_and_leave_active_search_alone() {
        let mut app = app_with_countries(&[("mail", "193.140.0.1", 3000, 50)]);
        app.group(Group::Countries);
        app.show_country_map(true);
        app.render(880, 720, 1., true);
        for (text, factor) in [("+++", 8.), ("-", 4.), ("0", 1.)] {
            type_text(&mut app, text);
            finish_map_action(&mut app);
            assert_eq!(app.map_zoom.factor, factor);
            assert_eq!(app.query(), "");
        }
        key(&mut app, Key::Find);
        type_text(&mut app, "+-0");
        assert_eq!(app.query(), "+-0");
        assert_eq!(app.map_delay(), None);
        key(&mut app, Key::Escape);
        app.show_country_map(false);
        type_text(&mut app, "0");
        assert_eq!(app.query(), "0");
    }

    #[test]
    fn map_hover_adds_both_traffic_indicators_and_privacy_hides_them() {
        let mut app = app_with_countries(&[("mail", "193.140.0.1", 3000, 50)]);
        app.group(Group::Countries);
        app.show_country_map(true);
        let indicators = |app: &mut App| {
            let plot = app.layout().plot;
            let t = app.theme(true);
            let pixels = app.render(860, 640, 1., true);
            let area = &pixels[860 * plot.y as usize..860 * plot.bottom() as usize];
            [t.download, t.upload].map(|color| area.iter().filter(|pixel| **pixel == color).count())
        };
        let before = indicators(&mut app);
        let area = app.links.iter().find(|(_, link)| matches!(link, Link::Destination(_))).unwrap().0;
        let (x, y) = center(area);
        app.handle(Event::PointerMoved(x, y));
        let during = indicators(&mut app);
        assert!(during[0] > before[0] && during[1] > before[1]);
        app.settings.privacy = true;
        assert_eq!(indicators(&mut app), before);
    }

    #[test]
    fn map_directions_filter_markers_and_ignore_stale_clicks() {
        use map_zoom::Direction::{Both, Download, Upload};
        let mut app = app_with_countries(&[("mail", "193.140.0.1", 3000, 0), ("browser", "8.8.8.8", 0, 500)]);
        app.group(Group::Countries);
        app.show_country_map(true);
        app.render(560, 460, 1., true);
        let tr = Destination::Country(Country::by_code(*b"TR").unwrap());
        let us = Destination::Country(Country::by_code(*b"US").unwrap());
        let has = |app: &App, destination| {
            app.links.iter().any(|(_, link)| *link == Link::Destination(destination))
        };
        for (direction, down, up) in [(Download, true, false), (Upload, false, true), (Both, true, true)] {
            let area = app.links.iter().find(|(_, l)| *l == Link::MapDirection(direction)).unwrap().0;
            click(&mut app, area);
            app.render(560, 460, 1., true);
            assert_eq!((has(&app, tr), has(&app, us)), (down, up));
            assert_eq!((app.map_has_destination(tr), app.map_has_destination(us)), (down, up));
            assert_eq!(app.targets().len(), 2);
        }
        let area = app.links.iter().find(|(_, link)| *link == Link::Destination(tr)).unwrap().0;
        let (x, y) = center(area);
        app.handle(Event::Click(x, y));
        app.handle(Event::Release(x));
        app.settings.privacy = true;
        finish_map_action(&mut app);
        assert_eq!(app.group, Group::Countries);
    }

    #[test]
    fn map_zoom_buttons_reset_and_keep_hits_inside_the_plot() {
        use map_zoom::Action::{In, Out, Reset};
        let mut app = app_with_countries(&[("mail", "193.140.0.1", 3000, 50)]);
        app.group(Group::Countries);
        app.show_country_map(true);
        app.render(620, 520, 1., true);
        let base = app.layout().map();
        let button = |app: &mut App, action| {
            let area = app.links.iter().find(|(_, link)| *link == Link::MapZoom(action)).unwrap().0;
            click(app, area);
            finish_map_action(app);
            app.render(620, 520, 1., true);
        };
        button(&mut app, In);
        assert_eq!(app.map_zoom.factor, 2.);
        let (x, y) = center(app.layout().rows);
        app.scroll_position(x, y);
        app.handle(Event::Scroll(100.));
        assert_eq!(app.map_zoom.factor, 2.);
        let (x, y) = center(base);
        app.scroll_position(x, y);
        app.handle(Event::Scroll(-1e9));
        app.render(620, 520, 1., true);
        assert_eq!(app.map_zoom.factor, 8.);
        let plot = app.layout().plot;
        for (area, link) in &app.links {
            if matches!(link, Link::Destination(_) | Link::MapZoom(_)) {
                assert!(
                    area.x >= plot.x
                        && area.y >= plot.y
                        && area.right() <= plot.right()
                        && area.bottom() <= plot.bottom()
                );
            }
        }
        button(&mut app, Out);
        assert_eq!(app.map_zoom.factor, 4.);
        button(&mut app, Reset);
        assert_eq!(app.map_zoom.bounds(app.layout()), base);
        button(&mut app, Out);
        assert_eq!(app.map_zoom.factor, 1.);
    }

    #[test]
    fn the_country_map_keeps_its_geography_in_arabic() {
        let draw_text: crate::gfx::DrawText =
            |_, _, _, _| Some(Drawn { coverage: Coverage::default(), advance: 20.0 });
        let host = Host { languages: vec!["ar".into()], draw_text: Some(draw_text), ..Host::default() };
        let mut app = app_with_countries_on(
            host,
            &[("browser", "8.8.8.8", 4000, 100), ("mail", "193.140.0.1", 3000, 50)],
        );
        assert!(app.is_rtl());
        app.group(Group::Countries);
        app.render(880, 720, 1.0, true);
        let map_choice =
            app.links.iter().find(|(_, link)| *link == Link::CountryMap(true)).expect("the map choice").0;
        let (x, y) = center(map_choice);
        assert_eq!(app.handle(Event::Click(880.0 - x, y)), Response::Redraw);
        assert!(app.country_map);
        app.render(880, 720, 1.0, true);
        let turkey_country = Country::by_code(*b"TR").unwrap();
        let turkey = Destination::Country(turkey_country);
        let bubble = app
            .links
            .iter()
            .find(|(_, link)| *link == Link::Destination(turkey))
            .expect("a circle for Türkiye")
            .0;
        let (x, y) = center(bubble);
        click_country(&mut app, (880.0 - x, y));
        assert_eq!(app.group, Group::Apps);
        assert_eq!(app.query(), "تركيا");

        app.handle(Event::Key(Key::Escape));
        app.group(Group::Countries);
        app.render(880, 720, 1.0, true);
        let us_country = Country::by_code(*b"US").unwrap();
        let point = open_point(&app, us_country).expect("a point inside the United States");
        click_country(&mut app, point);
        assert_eq!(app.group, Group::Apps);
        assert_eq!(app.query(), destination_query(&Destination::Country(us_country), Language::Arabic));
    }

    #[test]
    fn the_country_view_switch_fits_every_language() {
        let draw_text: crate::gfx::DrawText = |text, size, _, _| {
            Some(Drawn { coverage: Coverage::default(), advance: size * 0.6 * text.chars().count() as f32 })
        };
        let host = Host {
            languages: Language::ALL.iter().map(|language| language.code().to_owned()).collect(),
            draw_text: Some(draw_text),
            ..Host::default()
        };
        let mut app = app_with_countries_on(
            host,
            &[("browser", "8.8.8.8", 4000, 100), ("mail", "193.140.0.1", 3000, 50)],
        );
        assert_eq!(app.languages.len(), Language::ALL.len());
        app.group(Group::Countries);
        for language in Language::ALL {
            (app.settings.language, app.language) = (Some(language), language);
            for map in [false, true] {
                app.show_country_map(map);
                app.render(560, 460, 1.0, true);
                let plot = app.layout().plot;
                let chart = app.links.iter().find(|(_, link)| *link == Link::CountryMap(false)).unwrap().0;
                let map_choice =
                    app.links.iter().find(|(_, link)| *link == Link::CountryMap(true)).unwrap().0;
                let controls: Vec<_> = app
                    .links
                    .iter()
                    .filter_map(|(area, link)| {
                        matches!(link, Link::MapZoom(_) | Link::MapDirection(_)).then_some(*area)
                    })
                    .collect();
                assert_eq!(controls.len(), if map { 6 } else { 0 });
                for area in [chart, map_choice].into_iter().chain(controls) {
                    assert!(area.x >= plot.x && area.right() <= plot.right(), "{language:?} {map}: {area:?}");
                    assert!(
                        area.y >= plot.y && area.bottom() <= plot.bottom(),
                        "{language:?} {map}: {area:?}"
                    );
                    assert!(area.w >= 24.0 && area.h >= 24.0, "{language:?} {map}: {area:?}");
                }
                assert!(chart.right() <= map_choice.x + 0.01);
                if map {
                    assert!(
                        app.links.iter().any(|(_, link)| matches!(link, Link::Destination(_))),
                        "{language:?}"
                    );
                } else {
                    assert!(
                        !app.links.iter().any(|(_, link)| matches!(link, Link::Destination(_))),
                        "{language:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_app_can_be_tied_to_the_vpn() {
        let mut app = app(&["mail"]);
        let go = |app: &mut App, route| {
            let apps = vec![Usage { route: Some(route), ..usage("mail", 1, 1) }];
            app.update(Update { reading: Reading { apps, ..Reading::default() }, seconds: 1.0, notice: None })
        };
        app.select(Some("mail".into()));
        app.render(860, 640, 1.0, true);
        assert!(!app.links.iter().any(|(_, link)| *link == Link::VpnAlert)); // There is no VPN.
        assert!(go(&mut app, Route::Vpn).is_empty());
        let button = link(&mut app, &Link::VpnAlert);
        assert_eq!(click(&mut app, button), Response::SettingsChanged);
        assert!(app.wants_notifications());
        assert_eq!(go(&mut app, Route::WiFi), ["mail uses the internet outside the VPN (Wi-Fi)"]);
        app.show_settings();
        press(&mut app, Action::RemoveVpnApp(0));
        assert!(app.settings.alerts.vpn_apps.is_empty());
    }

    #[test]
    fn an_alert_about_a_port_leads_to_the_port() {
        let mut app = app(&["mail"]);
        app.show_settings();
        press(&mut app, Action::AlertNewPorts(true));
        app.page = None;
        let listener = Listener { owner: Arc::new(Owner::from("node")), address: [0; 4].into(), port: 3000 };
        let open = |app: &mut App, listeners| {
            let reading = Reading { listeners, ..Reading::default() };
            app.update(Update { reading, seconds: 60.0, notice: None })
        };
        assert!(open(&mut app, Vec::new()).is_empty());
        assert_eq!(open(&mut app, vec![listener]), ["node opened port 3000 to your network"]);
        let card = alert_link(&mut app, false);
        click(&mut app, card);
        assert_eq!((app.view, app.query()), (View::Ports, "node"));
    }

    #[test]
    fn counts_are_readable() {
        let count = |shown, all| count(&ENGLISH, ENGLISH.app_count, shown, all);
        assert_eq!((count(1, 1), count(0, 2)), ("Apps: 1".into(), "Apps: 0 of 2".into()));
    }

    #[test]
    fn about_opens_links_and_closes() {
        let mut app = app(&["a"]);
        let button = app.layout().about_button();
        click(&mut app, button);
        assert!(app.about);
        app.render(560, 440, 1.0, false);
        let link = app.layout().website_button(app.button_width(website_label()), News::height(app.news()));
        assert_eq!(click(&mut app, link), Response::OpenWebsite);
        app.handle(Event::Key(Key::Escape));
        assert!(!app.about);
    }

    #[test]
    fn menu_speed_threshold_is_applied_after_combining_launchers() {
        let mut app = app(&[]);
        started_by(&mut app, &["Terminal", "Editor"]);
        for program in app.live.apps.values_mut() {
            program.series.rate = crate::model::Rate { rx: 0.25, tx: 0.25 };
        }
        assert_eq!(app.busiest(5), ["git"]);
        assert_eq!(app.app_line("git"), "git   1 B/s");
        for program in app.live.apps.values_mut() {
            program.series.rate.tx = 0.;
        }
        assert!(app.busiest(5).is_empty());
        assert_eq!(app.app_line("git"), "git   0 B/s");
    }

    #[test]
    fn compact_rates_and_app_row_follow_the_latest_sample_after_a_burst() {
        fn display(previous: u64) -> (String, Vec<u32>) {
            let mut app = app(&["Mail"]);
            app.show_small(true);
            app.settings.small_split_rates = true;
            for (rx, tx) in [(previous, previous / 2), (263750, 35875)] {
                let apps = vec![usage("Mail", rx, tx)];
                let reading =
                    Reading { total: Traffic { rx, tx }, apps, complete: true, ..Reading::default() };
                app.update(Update { reading, seconds: 1., notice: None });
            }
            let status = app.status_text();
            let pixels = app.render(290, 110, 1., true);
            // Exclude the chart. The header and first app row show current rates.
            (status, [&pixels[..290 * 34], &pixels[290 * 84..]].concat())
        }
        let burst = display(9_000_000);
        let quiet = display(0);
        assert_eq!(burst.0, quiet.0);
        assert!(burst.1 == quiet.1);
    }

    #[test]
    fn menu_bar_drawing_preserves_the_window_frame() {
        let mut app = app(&["mail"]);
        let frame = app.render(560, 460, 1., false).to_owned();
        let first = app.status_image(2.);
        assert!(app.canvas.pixels == frame);
        #[cfg(target_os = "macos")]
        {
            app.release_window_frame();
            assert_eq!(app.canvas.pixels.capacity(), 0);
        }
        assert!(app.status_image(2.).pixels == first.pixels);
        assert!(app.render(560, 460, 1., false) == frame.as_slice());
    }

    #[test]
    fn menus_list_the_busiest_apps() {
        let app = app(&["small", "large"]);
        assert_eq!(app.busiest(1), ["large"]);
        assert_eq!(app.app_line("large"), "large   2.01 KB/s");
        assert_eq!(app.app_line("gone"), "gone   0 B/s");
        assert_eq!(app.status_text(), "Bytewatch\nDownload: 9.00 KB/s\nUpload: 90 B/s");
    }

    #[test]
    fn header_clicks_sort_and_reverse() {
        let mut app = app(&["b", "a"]);
        let cell = app.layout().column(SortBy::Name);
        click(&mut app, cell);
        assert_eq!((app.sort, app.descending), (SortBy::Name, false));
        click(&mut app, cell);
        assert!(app.descending);
    }

    #[test]
    fn zoom_freezes_only_the_selected_interval_while_collection_continues() {
        let mut app = app(&["earlier"]);
        app.settings.span = 1;
        for _ in 0..3 {
            measure(&mut app, "busy", 2000);
        }
        app.render(900, 600, 1., true);
        let area = app.layout().plot;
        let y = center(area).1;
        app.handle(Event::Click(855., y));
        measure(&mut app, "later", 3000);
        app.handle(Event::PointerMoved(900., y));
        app.render(900, 600, 1., true);
        app.handle(Event::Release(900.));
        assert_eq!(app.range, Some((0., 3.)));
        assert_eq!(app.model().overall.total.rx, 6000);
        assert_eq!(app.model().overall.rate.rx, 2000.);
        assert_eq!(app.targets(), vec![Target::App("busy".into())]);
        app.handle(Event::PointerMoved(450., y));
        app.render(900, 600, 1., true);
        key(&mut app, Key::Escape);
        assert_eq!(app.model().overall.total.rx, 18000);
        assert!(app.range.is_none() && app.frozen.is_none());
        app.handle(Event::Click(899., y));
        app.handle(Event::Release(885.));
        assert_eq!(app.targets(), vec![Target::App("later".into())]);
        app.open_row(0);
        assert!(app.range.is_none() && app.frozen.is_none());
        assert_eq!(app.selected, Some("later".into()));
    }

    #[test]
    fn chart_drill_down_keeps_the_time_at_mouse_down() {
        let mut app = app(&["busy"]);
        app.settings.span = 1;
        app.settings.travel_days = 1;
        app.host.now = || Moment { seconds: 120, ..Moment::default() };
        app.apply_settings();
        measure(&mut app, "busy", 2000);
        app.render(900, 600, 1., true);
        let y = center(app.layout().plot).1;
        app.handle(Event::Click(885., y));
        app.host.now = || Moment { seconds: 210, ..Moment::default() };
        measure(&mut app, "busy", 3000);
        app.handle(Event::Release(900.));
        app.open(Target::App("busy".into()));
        let page = app.page.as_ref().unwrap();
        assert_eq!(page.report, Some(Action::Travel));
        assert_eq!(page.travel.app.as_deref(), Some("busy"));
        assert_eq!(page.travel.rows().iter().map(|r| r.traffic.rx).sum::<u64>(), 2000);
        key(&mut app, Key::Escape);
        assert!(app.page.is_none() && app.range.is_some());
    }

    #[test]
    fn chart_selection_survives_inspection_of_live_connections() {
        let mut app = app(&["busy"]);
        app.settings.span = 1;
        measure(&mut app, "busy", 2000);
        app.render(900, 600, 1., true);
        let y = center(app.layout().plot).1;
        app.handle(Event::Click(885., y));
        app.handle(Event::Release(900.));
        let sort = (app.sort, app.descending);
        key(&mut app, Key::Down);
        key(&mut app, Key::Enter);
        measure(&mut app, "busy", 4000);
        app.render(900, 600, 1., true);
        assert_eq!(app.back_label(), ENGLISH.back_to_selection);
        assert!(app.range.is_none() && app.frozen.is_none());
        let (_, busy) = app.selected.as_ref().unwrap().find(app.model()).unwrap();
        assert_eq!(busy.series.total.rx, 7000);
        assert_eq!(busy.connections.values().next().unwrap().total.rx, 7000);
        app.sort_by(SortBy::Name);
        let back = app.layout().back_button(app.button_width(&app.back_label()));
        click(&mut app, back);
        assert_eq!(app.range, Some((0., 1.)));
        assert_eq!(app.model().overall.total.rx, 2000);
        assert_eq!((app.sort, app.descending), sort);
        assert_eq!(app.cursor, Some(Target::App("busy".into())));
        key(&mut app, Key::Enter);
        key(&mut app, Key::Escape);
        assert_eq!(app.range, Some((0., 1.)));
        let (x, y) = (450., app.layout().plot.y + 24.);
        app.handle(Event::PointerMoved(x, y));
        app.render(900, 600, 1., true);
        app.handle(Event::Click(x, y));
        assert!(app.range.is_none() && app.saved_range.is_none() && app.frozen.is_none());
        assert_eq!(app.model().overall.total.rx, 15000);
    }

    #[test]
    fn chart_selection_is_discarded_on_view_change_while_inspecting_an_app() {
        let mut app = app(&["busy"]);
        let y = center(app.layout().plot).1;
        app.handle(Event::Click(800., y));
        app.handle(Event::Release(860.));
        app.open_row(0);
        assert!(app.saved_range.is_some());
        key(&mut app, Key::Tab);
        assert_eq!(app.back_label(), ENGLISH.back_to_apps);
        key(&mut app, Key::Escape);
        assert!(app.range.is_none() && app.saved_range.is_none() && app.frozen.is_none());
    }

    #[test]
    fn clear_search_tip_only_appears_when_the_cross_is_visible() {
        let mut app = app(&["busy"]);
        let (x, y) = center(app.layout().search_clear());
        let below = |app: &mut App| {
            let top = app.layout().search.bottom() as usize + 5;
            app.render(860, 640, 1., true)[top * 860..(top + 30) * 860].to_vec()
        };
        let empty = below(&mut app);
        app.handle(Event::PointerMoved(x, y));
        assert!(empty == below(&mut app));
        type_text(&mut app, "busy");
        let tip = below(&mut app);
        app.handle(Event::PointerLeft);
        assert!(tip != below(&mut app));
    }

    #[test]
    fn insights_and_saved_queries_use_the_current_context_and_hide_private_data() {
        let mut app = app_with_countries(&[("mail", "8.8.8.8", 100, 500)]);
        app.app_query = "app:mail country:US".into();
        app.render(800, 640, 1., true);
        let button = app.links.iter().find(|(_, link)| *link == Link::Insights).unwrap().0;
        click(&mut app, button);
        assert_eq!(app.page.as_ref().unwrap().report, Some(Action::Insights));
        assert!(app.page().unwrap().area_of(Action::SaveFilter).is_some());
        app.act(Action::SaveFilter);
        app.act(Action::SaveFilter);
        assert_eq!(app.settings.saved_filters.len(), 1);
        app.clear_search();
        app.act(Action::UseFilter(0));
        assert_eq!(app.query(), "app:mail country:US");
        assert!(app.page.is_none());
        app.select(Some("mail".into()));
        app.render(900, 640, 1., true);
        let insights = app.links.iter().find(|(_, l)| *l == Link::Insights).unwrap().0;
        let offer = app.links.iter().find(|(_, l)| *l == Link::Settings).unwrap().0;
        assert!(offer.right() < insights.x);
        app.act(Action::Insights);
        for language in Language::ALL {
            app.language = language;
            app.render(560, 460, 1., false);
            assert!(app.page().unwrap().area_of(Action::UseFilter(0)).is_some());
        }
        app.act(Action::ForgetFilter(0));
        assert!(app.settings.saved_filters.is_empty());
        app.close_page();
        app.act(Action::Privacy(true));
        assert_eq!(app.act(Action::Insights), Response::Nothing);
        assert!(app.insights.background.is_empty());
    }

    #[test]
    fn map_groups_and_focus_do_not_move_the_pause_target_or_lose_samples() {
        let mut app = app(&["mail"]);
        app.open_stream();
        let mut reading = Reading { complete: true, ..Reading::default() };
        for name in ["mail", "chat"] {
            reading.apps.push(Usage {
                owner: Arc::new(Owner::from(name)),
                remote: Some(Remote { address: [8, 8, 8, 8].into(), port: 443, protocol: Protocol::Tcp }),
                traffic: Traffic { rx: 42, tx: 2 },
                ..Usage::default()
            });
        }
        app.record_stream(Moment::default(), &reading, 1.);
        let tap = |app: &mut App, control: stream::Control| {
            app.render(800, 650, 1., true);
            let area =
                app.links.iter().find(|(_, link)| *link == Link::StreamButton(control.clone())).unwrap().0;
            click(app, area);
        };
        tap(&mut app, stream::Control::Cycle);
        let s = app.stream.as_ref().unwrap();
        assert_eq!(s.rows(&s.filtered(app.language).0).len(), 2);
        tap(&mut app, stream::Control::Cycle);
        let s = app.stream.as_ref().unwrap();
        let entries = s.filtered(app.language).0;
        let rows = s.rows(&entries);
        assert!(matches!(rows.as_slice(), [stream::LogRow::Network{traffic,..}] if traffic.rx==84));
        tap(&mut app, stream::Control::Focus);
        assert!(app.stream.as_ref().unwrap().focus);
        key(&mut app, Key::Escape);
        assert!(!app.stream.as_ref().unwrap().focus);
        tap(&mut app, stream::Control::Pause);
        assert!(app.stream.as_ref().unwrap().paused);
        assert_eq!(app.stream.as_ref().unwrap().records.len(), 2);
    }

    #[test]
    fn traffic_log_is_bounded_filterable_and_frozen_on_inspection() {
        use crate::platform::trace::{Hop, State};
        use stream::Control;
        let mut app = app(&[]);
        assert_eq!(app.open_stream(), Response::Redraw);
        let mut time = (app.host.now)();
        time.seconds = 10;
        let mut sample = Reading {
            apps: (0..410).map(|n| usage("Mail", n, 0)).collect(),
            complete: true,
            ..Reading::default()
        };
        app.record_stream(time, &sample, 1.);
        let log = app.stream.as_ref().unwrap();
        assert_eq!(log.records.len(), 400);
        assert_eq!(log.records.front().unwrap().traffic.rx, 409);
        assert!(log.limited);
        time.seconds += 60;
        let mut local = usage("Local", 0, 100);
        local.remote.as_mut().unwrap().address = [192, 168, 0, 1].into();
        sample.apps = vec![usage("Browser", 108, 0), local];
        app.record_stream(time, &sample, 1.);
        assert_eq!(app.stream.as_ref().unwrap().records.len(), 2);
        app.handle(Event::Text('B'));
        let log = app.stream.as_ref().unwrap();
        let (entries, flows) = log.filtered(app.language);
        assert_eq!(entries.len(), 1);
        assert_eq!(flows[0].1.total.rx, 108);
        key(&mut app, Key::Escape);
        let tap = |app: &mut App, c| {
            let area = link(app, &Link::StreamButton(c));
            click(app, area);
        };
        tap(&mut app, Control::Fiber);
        assert!(app.stream.as_ref().unwrap().fiber);
        let peer = [8, 8, 8, 8].into();
        let row = link(&mut app, &Link::StreamButton(Control::Inspect("Browser".into(), peer)));
        assert_eq!(
            app.links.iter().filter(|(_, l)| matches!(l, Link::StreamButton(Control::Inspect(..)))).count(),
            1
        );
        click(&mut app, row);
        app.record_stream(time, &sample, 1.);
        let log = app.stream.as_mut().unwrap();
        assert_eq!(log.records.len(), 2);
        let trace = log.trace.as_mut().unwrap();
        assert_eq!(trace.target, peer);
        assert_eq!(trace.state, State::Ready);
        assert!(trace.hops.is_empty());
        trace.hops = vec![
            Hop { number: 1, address: Some([193, 140, 0, 1].into()), ms: Some(3.), unreachable: false },
            Hop { number: 2, address: None, ms: None, unreachable: false },
            Hop { number: 3, address: Some([133, 11, 0, 1].into()), ms: Some(21.), unreachable: false },
            Hop { number: 4, address: Some(peer), ms: Some(40.), unreachable: false },
        ];
        trace.state = State::Reached;
        for language in Language::ALL {
            app.language = language;
            app.render(560, 460, 1., true);
            assert!(app.links.iter().any(|(_, l)| matches!(l, Link::StreamButton(Control::Back))));
        }
        app.language = app.system_language;
        key(&mut app, Key::Escape);
        assert!(app.stream.as_ref().unwrap().inspecting());
        key(&mut app, Key::Escape);
        tap(&mut app, Control::Pause);
        app.record_stream(time, &sample, 1.);
        assert_eq!(app.stream.as_ref().unwrap().records.len(), 2);
        tap(&mut app, Control::Clear);
        assert!(app.stream.as_ref().unwrap().records.is_empty());
        app.stop_monitors();
        assert!(app.stream.is_none());
    }

    #[test]
    fn country_drilldown_combines_ports_by_app_and_keeps_a_shared_ip_separate() {
        use stream::{Control, LogRow};
        let mut app = app(&[]);
        app.open_stream();
        let now = (app.host.now)();
        let mut second = usage("Browser", 20, 3);
        second.remote.as_mut().unwrap().port = 80;
        let mut other = usage("Browser", 15, 7);
        other.remote.as_mut().unwrap().address = [8, 8, 4, 4].into();
        let mut abroad = usage("Browser", 200, 100);
        abroad.remote.as_mut().unwrap().address = [193, 140, 0, 1].into();
        let sample = Reading {
            apps: vec![usage("Mail", 99, 11), usage("Browser", 10, 2), second, other, abroad],
            complete: true,
            ..Reading::default()
        };
        app.record_stream(now, &sample, 1.);
        let ip = [8, 8, 8, 8].into();
        let country = geo::place(ip).country.unwrap();
        let area = link(&mut app, &Link::Destination(Destination::Country(country)));
        click(&mut app, area);
        app.handle(Event::Release(center(area).0));
        let log = app.stream.as_ref().unwrap();
        assert_eq!(log.country, Some(country));
        let (entries, flows) = log.filtered(app.language);
        assert_eq!(entries.len(), 4);
        assert_eq!(flows[0].1.total, Traffic { rx: 144, tx: 23 });
        let rows = log.rows(&entries);
        assert_eq!(rows.len(), 2);
        assert!(matches!(rows[1], LogRow::App { ips: 2, traffic: Traffic { rx: 45, tx: 12 }, .. }));
        let toggle = link(&mut app, &Link::StreamButton(Control::Expand("Browser".to_owned())));
        click(&mut app, toggle);
        let log = app.stream.as_ref().unwrap();
        let rows = log.rows(&log.filtered(app.language).0);
        assert_eq!(rows.len(), 4);
        assert!(matches!(rows[0], LogRow::App { expanded: true, .. }));
        let LogRow::Peer(peer) = &rows[1] else { panic!("Expected the busiest peer first") };
        assert_eq!(peer.ip, ip);
        assert_eq!(peer.traffic, Traffic { rx: 30, tx: 5 });
        assert_eq!(peer.ports.len(), 2);
        let area = link(&mut app, &Link::StreamButton(Control::Inspect("Browser".to_owned(), ip)));
        click(&mut app, area);
        app.render(560, 460, 1., true);
        assert!(app.stream.as_ref().unwrap().inspecting());
        assert!(app.links.iter().any(|(_, l)| matches!(l, Link::StreamButton(Control::Probe))));
        assert!(!app.links.iter().any(|(_, l)| matches!(l, Link::MapZoom(_))));
        assert!(app.map_delay().is_none());
        key(&mut app, Key::Escape);
        assert_eq!(app.stream.as_ref().unwrap().expanded.as_deref(), Some("Browser"));
        key(&mut app, Key::Escape);
        assert!(app.stream.as_ref().unwrap().expanded.is_none());
        key(&mut app, Key::Escape);
        assert!(app.stream.as_ref().unwrap().country.is_none());
        assert!(app.stream.as_ref().unwrap().records.len() == 5);
    }

    #[test]
    fn observed_asns_preserve_gaps_and_do_not_add_an_unseen_destination() {
        let mut hops = Vec::new();
        for address in
            [Some([8, 8, 8, 8]), Some([8, 8, 4, 4]), None, Some([192, 168, 1, 1]), Some([1, 1, 1, 1])]
        {
            hops.push(crate::platform::trace::Hop {
                number: hops.len() as u8 + 1,
                address: address.map(Into::into),
                ms: None,
                unreachable: false,
            });
        }
        assert_eq!(stream::asn_path(&hops), "AS15169 → … → AS13335");
        assert_eq!(stream::asn_path(&hops[..3]), "AS15169 → …");
        assert!(stream::asn_path(&[]).is_empty());
    }

    #[test]
    fn picking_an_origin_uses_world_coordinates_without_a_lookup_or_a_drag_click() {
        use stream::Control;
        for lang in [Language::Turkish, Language::Arabic] {
            let mut app = app(&["Mail"]);
            app.language = lang;
            app.open_stream();
            assert!(app.stream_layer().unwrap().origin().is_none());
            let tap = |app: &mut App, c| {
                let button = link(app, &Link::StreamButton(c));
                let (x, y) = center(button);
                let x = if app.is_rtl() { app.size.0 - x } else { x };
                app.handle(Event::Click(x, y));
                app.handle(Event::Release(x));
            };
            tap(&mut app, Control::Pick);
            app.render(860, 640, 1., true);
            let mut layout = app.layout();
            layout.plot = stream::plot(layout, true);
            let (x, y) = center(layout.plot);
            app.handle(Event::Click(x, y));
            app.handle(Event::PointerMoved(x + 15., y - 15.));
            app.handle(Event::Release(x + 15.));
            assert!(app.map_pin.is_none());
            assert!(app.stream.as_ref().unwrap().picking);
            app.handle(Event::Text('+'));
            let map = app.stream.as_ref().unwrap().zoom.bounds(layout);
            let unit = (
                (180. + 28.98) / 360.,
                (geo::TOP_LATITUDE - 41.01) / (geo::TOP_LATITUDE - geo::BOTTOM_LATITUDE),
            );
            let (x, y) = (map.x + unit.0 * map.w, map.y + unit.1 * map.h);
            app.handle(Event::PointerMoved(x, y));
            app.render(860, 640, 1., true);
            app.handle(Event::Click(x, y));
            app.handle(Event::Release(x));
            let pin = app.stream_layer().unwrap().origin().unwrap();
            assert!((pin.0 - unit.0).abs() < 0.00001 && (pin.1 - unit.1).abs() < 0.00001);
            assert!(!app.stream.as_ref().unwrap().picking);
            assert!(app.ip.iter().all(|v| matches!(v, IpCheck::Idle)));
            tap(&mut app, Control::Pick);
            key(&mut app, Key::Escape);
            assert_eq!(app.map_pin, Some(pin));
            let info = IpInfo { public: [8, 8, 8, 8].into(), local: [192, 168, 1, 1].into() };
            app.ip[0] = IpCheck::Finished(Some(info), (app.host.now)());
            assert_eq!(app.stream_layer().unwrap().origin(), Some(pin));
            tap(&mut app, Control::Unpin);
            let country = geo::place(info.public).country.unwrap();
            assert_eq!(app.stream_layer().unwrap().origin(), geo::world().centroid(country));
            app.map_pin = Some(pin);
            key(&mut app, Key::ScreenSharing);
            assert!(app.map_pin.is_none());
        }
    }

    #[test]
    fn unknown_exit_offers_an_origin_instead_of_showing_paths() {
        let mut app = app(&["Mail"]);
        app.group(Group::Countries);
        app.show_country_map(true);
        let button = link(&mut app, &Link::PickOrigin);
        assert!(!app.links.iter().any(|(_, l)| matches!(l, Link::Paths)));
        click(&mut app, button);
        assert!(app.stream.as_ref().unwrap().picking);
        assert!(app.stream_layer().unwrap().origin().is_none());
        key(&mut app, Key::Escape);
        assert!(app.stream.is_none() && app.country_map && app.group == Group::Countries);
        assert!(app.map_pin.is_none());
        app.map_pin = Some((0.4, 0.5));
        app.settings.privacy = true;
        app.apply_settings();
        assert!(app.map_pin.is_none());
    }

    #[test]
    fn traffic_map_respects_privacy_and_never_chooses_between_conflicting_exits() {
        use stream::Control;
        let mut app = app(&[]);
        let now = (app.host.now)();
        let info = |ip: [u8; 4]| {
            IpCheck::Finished(Some(IpInfo { public: ip.into(), local: [192, 168, 1, 1].into() }), now)
        };
        app.ip[0] = info([8, 8, 8, 8]);
        assert!(app.stream_layer().unwrap().exit.is_some());
        app.ip[1] = info([193, 140, 0, 1]);
        assert!(app.stream_layer().unwrap().exit.is_none());
        assert!(app.stream_layer().unwrap().origin().is_none());
        app.ip = [IpCheck::Idle, IpCheck::Idle];
        app.open_stream();
        let area = link(&mut app, &Link::StreamButton(Control::Locate));
        click(&mut app, area);
        assert!(app.stream.as_ref().unwrap().confirm);
        key(&mut app, Key::Escape);
        assert!(app.ip.iter().all(|check| matches!(check, IpCheck::Idle)));
        key(&mut app, Key::ScreenSharing);
        assert!(app.stream.is_none());
        key(&mut app, Key::ScreenSharing);
        app.settings.privacy = true;
        assert!(app.stream_layer().is_none());
        assert_eq!(app.open_stream(), Response::Nothing);
    }

    #[test]
    fn public_ip_is_explicit_independent_and_only_in_the_local_window() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let host = Host {
            public_ip: |family| {
                CALLS.fetch_add(1, Ordering::Relaxed);
                (family == Family::V4)
                    .then_some(IpInfo { public: [8, 8, 8, 8].into(), local: [192, 168, 1, 8].into() })
            },
            ..Host::default()
        };
        let mut app = app_on(host.clone(), &[]);
        let button = link(&mut app, &Link::PublicIp);
        click(&mut app, button);
        assert_eq!(app.page.as_ref().unwrap().report, Some(Action::PublicIp));
        assert_eq!(CALLS.load(Ordering::Relaxed), 0);
        press(&mut app, Action::CheckIp);
        key(&mut app, Key::Enter); // A second press while waiting must not send more requests.
        for _ in 0..100 {
            app.render(560, 460, 1., false);
            if app.page().unwrap().area_of(Action::CheckIp).is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(CALLS.load(Ordering::Relaxed), 2);
        assert!(matches!(app.ip[1], IpCheck::Finished(None, _)));
        for address in ["8.8.8.8", "192.168.1.8"] {
            assert_eq!(press(&mut app, Action::CopyIp(address.parse().unwrap())), Response::Copy);
            assert_eq!(app.subject(), address);
        }
        key(&mut app, Key::Escape);
        app.show_settings();
        press(&mut app, Action::PublicIp);
        assert!(matches!(app.ip, [IpCheck::Finished(Some(_), _), IpCheck::Finished(None, _)]));
        key(&mut app, Key::Escape);
        assert!(app.page.as_ref().unwrap().report.is_none());
        key(&mut app, Key::Escape);
        key(&mut app, Key::Commands);
        choose(&mut app, ENGLISH.my_ip);
        assert_eq!(app.page.as_ref().unwrap().report, Some(Action::PublicIp));

        let mut remote = app_on(host.watching("server", false), &[]);
        assert!(!remote.links.iter().any(|(_, link)| *link == Link::PublicIp));
        key(&mut remote, Key::Commands);
        assert!(!remote.menu.as_ref().unwrap().names().contains(&ENGLISH.my_ip));
        remote.show_settings();
        assert!(remote.page().unwrap().area_of(Action::PublicIp).is_none());
        assert_eq!(remote.act(Action::CheckIp), Response::Nothing);
        assert_eq!(remote.act(Action::TestConnection), Response::Nothing);
        assert_eq!(CALLS.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn settings_search_uses_localized_labels_and_keeps_report_shortcuts_separate() {
        let mut app = app_on(Host { languages: vec!["tr".into()], ..Host::default() }, &[]);
        app.show_settings();
        app.render(560, 460, 1., true);
        let field = app.layout().settings_search(app.button_width(app.texts().done));
        assert!(!app.is_title_bar(center(field)));
        click(&mut app, field);
        for c in "ag degistiginde".chars() {
            app.handle(Event::Text(c));
        }
        assert!(matches!(app.page().unwrap().first_result(), Some(Action::Jump(_))));
        key(&mut app, Key::Enter);
        assert!(app.page.as_ref().unwrap().query.is_empty());
        assert!(!app.settings.check_ip_on_change);
        key(&mut app, Key::Find);
        for c in "qzxyz".chars() {
            app.handle(Event::Text(c));
        }
        assert!(app.page().unwrap().first_result().is_none());
        key(&mut app, Key::Enter);
        assert_eq!(app.page.as_ref().unwrap().query, "qzxyz");
        key(&mut app, Key::Escape);
        assert!(app.page.as_ref().unwrap().query.is_empty());
        assert!(app.page().unwrap().area_of(Action::AutoIp(true)).is_some());
        key(&mut app, Key::Escape);
        assert!(app.page.is_none());
    }

    #[test]
    fn only_opted_in_route_changes_request_an_ip_and_events_never_identify_it() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let mut app = app_on(
            Host {
                public_ip: |family| {
                    CALLS.fetch_add(1, Ordering::Relaxed);
                    (family == Family::V4)
                        .then_some(IpInfo { public: [192, 0, 2, 2].into(), local: [10, 0, 0, 1].into() })
                },
                ..Host::default()
            },
            &[],
        );
        let snapshot = |app: &mut App, interface: &str| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send((
                Some(Network { interface: Some(interface.to_owned()), ..Network::default() }),
                Moment::default(),
            ))
            .unwrap();
            app.network = IpCheck::Waiting(rx);
            app.poll_network(false);
        };
        let info = IpInfo { public: [192, 0, 2, 1].into(), local: [10, 0, 0, 1].into() };
        app.ip[0] = IpCheck::Finished(Some(info), Moment::default());
        snapshot(&mut app, "en0");
        assert!(!app.ip_is_stale());
        snapshot(&mut app, "en1");
        assert!(app.ip_is_stale());
        assert!(!app.settings.check_ip_on_change);
        app.act(Action::AutoIp(true));
        snapshot(&mut app, "en1");
        snapshot(&mut app, "en1");
        assert!(matches!(app.ip[0], IpCheck::Finished(Some(_), _)));
        snapshot(&mut app, "utun1");
        for _ in 0..100 {
            app.poll_network(false);
            if !app.ip.iter().any(|s| matches!(s, IpCheck::Waiting(_))) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(CALLS.load(Ordering::Relaxed), 2);
        assert_eq!(app.events.rows.iter().filter(|e| e.message == app.texts().ip_changed).count(), 1);
        assert!(!app.ip_is_stale());
        app.act(Action::Privacy(true));
        snapshot(&mut app, "en2");
        assert!(app.ip_is_stale());
        assert!(matches!(app.ip[0], IpCheck::Idle));
        assert_eq!(CALLS.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn patch_201_route_change_during_ip_lookup_refreshes_once_only_with_consent() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static REQUESTS: AtomicUsize = AtomicUsize::new(0);
        for opt_out in [true, false] {
            let mut app = app_on(
                Host {
                    public_ip: |family| {
                        REQUESTS.fetch_add(1, Ordering::Relaxed);
                        (family == Family::V4)
                            .then_some(IpInfo { public: [192, 0, 2, 3].into(), local: [10, 0, 0, 3].into() })
                    },
                    ..Host::default()
                },
                &[],
            );
            let snapshot = |app: &mut App, name: &str| {
                let (tx, rx) = std::sync::mpsc::channel();
                tx.send((
                    Some(Network { interface: Some(name.to_owned()), ..Network::default() }),
                    Moment::default(),
                ))
                .unwrap();
                app.network = IpCheck::Waiting(rx);
                app.poll_network(false);
            };
            app.act(Action::AutoIp(true));
            snapshot(&mut app, "en0");
            let (tx, rx) = std::sync::mpsc::channel();
            app.ip[0] = IpCheck::Waiting(rx);
            app.previous_public[0] = Some([192, 0, 2, 1].into());
            snapshot(&mut app, "utun1");
            snapshot(&mut app, "en1");
            assert!(app.ip_is_stale());
            assert_eq!(REQUESTS.load(Ordering::Relaxed), 0);
            if opt_out {
                app.act(Action::AutoIp(false));
            }
            tx.send((
                Some(IpInfo { public: [192, 0, 2, 2].into(), local: [10, 0, 0, 2].into() }),
                Moment::default(),
            ))
            .unwrap();
            for _ in 0..100 {
                app.poll_network(false);
                if !app.ip.iter().any(|s| matches!(s, IpCheck::Waiting(_))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(REQUESTS.load(Ordering::Relaxed), if opt_out { 0 } else { 2 });
            assert_eq!(app.ip_is_stale(), opt_out);
            assert_eq!(app.previous_public[0], Some([192, 0, 2, 1].into()));
            assert_eq!(
                app.events.rows.iter().filter(|e| e.message == app.texts().ip_changed).count(),
                usize::from(!opt_out)
            );
        }
    }

    #[test]
    fn ip_refresh_compares_successful_checks_of_the_same_family() {
        let mut app = app(&[]);
        app.act(Action::PublicIp);
        let public: IpAddr = [192, 0, 2, 1].into();
        let info = IpInfo { public, local: [192, 168, 0, 1].into() };
        let now = (app.host.now)();
        app.ip[0] = IpCheck::Finished(Some(info), now);
        app.act(Action::CheckIp);
        assert_eq!(app.previous_public, [Some(public), None]);
        app.ip = [IpCheck::Finished(None, now), IpCheck::Finished(None, now)];
        app.act(Action::CheckIp);
        assert_eq!(app.previous_public, [Some(public), None]);
        app.ip[0] = IpCheck::Finished(Some(IpInfo { public: [192, 0, 2, 2].into(), ..info }), now);
        app.render(560, 460, 1., true);
        assert!(app.page().unwrap().shows_change());
        app.settings.privacy = true;
        assert!(!app.page().unwrap().shows_change());
    }

    #[test]
    fn speed_test_is_local_explicit_single_and_cancellable() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static STARTS: AtomicUsize = AtomicUsize::new(0);
        static STOPS: AtomicUsize = AtomicUsize::new(0);
        let host = Host {
            test_speed: |cancel| {
                STARTS.fetch_add(1, Ordering::Relaxed);
                while !cancel.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                STOPS.fetch_add(1, Ordering::Relaxed);
                Speed::default()
            },
            ..Host::default()
        };
        let mut remote = app_on(host.clone().watching("other", false), &[]);
        assert_eq!(remote.act(Action::TestSpeed), Response::Nothing);
        let mut app = app_on(host, &[]);
        assert_eq!(app.act(Action::TestSpeed), Response::Nothing);
        app.act(Action::PublicIp);
        app.settings.privacy = true;
        assert!(app.page().unwrap().area_of(Action::TestSpeed).is_none());
        assert_eq!(app.act(Action::TestSpeed), Response::Nothing);
        app.settings.privacy = false;
        assert!(app.page.as_ref().unwrap().speed_test.is_none());
        press(&mut app, Action::TestSpeed);
        app.act(Action::TestSpeed);
        assert!(app.page().unwrap().area_of(Action::TestSpeed).is_none());
        press(&mut app, Action::CancelSpeed);
        assert_eq!(STOPS.load(Ordering::Relaxed), 1);
        app.act(Action::TestSpeed);
        key(&mut app, Key::Escape);
        assert_eq!(STARTS.load(Ordering::Relaxed), 2);
        assert_eq!(STOPS.load(Ordering::Relaxed), 2);
        assert!(app.speeds.latest.is_none());
        assert!(matches!(app.ip, [IpCheck::Idle, IpCheck::Idle]));

        app.act(Action::PublicIp);
        app.speeds.record(Speed { download: Some(250.), ..Speed::default() }, (app.host.now)());
        app.act(Action::TestSpeed);
        app.stop_monitors();
        assert_eq!(STOPS.load(Ordering::Relaxed), 3);
        assert_eq!(app.page.as_ref().unwrap().report, Some(Action::PublicIp));
        assert!(app.page.as_ref().unwrap().speed_test.is_none());
        assert_eq!(app.speeds.latest.unwrap().0.download, Some(250.));

        app.act(Action::TestSpeed);
        assert_eq!(app.show_native_settings(), Response::Redraw);
        assert_eq!(STOPS.load(Ordering::Relaxed), 4);
        assert!(app.page.as_ref().unwrap().report.is_none());
    }

    #[test]
    fn native_settings_returns_to_settings_without_resizing_the_main_window() {
        let mut app = app(&[]);
        app.show_settings();
        app.act(Action::SmallOptions);
        assert!(!app.is_small());
        assert_eq!(app.show_native_settings(), Response::Redraw);
        assert!(!app.is_small());
        assert!(app.page.as_ref().unwrap().report.is_none());
    }

    #[test]
    fn connection_test_requires_a_click_and_never_repeats_on_reopen() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static TESTS: AtomicUsize = AtomicUsize::new(0);
        let host = Host {
            test_connection: || {
                TESTS.fetch_add(1, Ordering::Relaxed);
                Diagnostics { latency: Some(0.002), loss: Some(0.), ..Diagnostics::default() }
            },
            now: || Moment { seconds: 123, ..Moment::default() },
            ..Host::default()
        };
        let mut app = app_on(host, &[]);
        assert_eq!(app.act(Action::TestConnection), Response::Nothing);
        app.act(Action::PublicIp);
        app.render(560, 460, 1., false);
        assert!(matches!(app.diagnostics, IpCheck::Idle));
        press(&mut app, Action::TestConnection);
        app.act(Action::TestConnection);
        key(&mut app, Key::Escape);
        for _ in 0..100 {
            app.diagnostics.poll(app.host.now);
            if matches!(app.diagnostics, IpCheck::Finished(_, _)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        app.act(Action::PublicIp);
        assert!(matches!(&app.diagnostics, IpCheck::Finished(Some(d), at)
            if d.latency == Some(0.002) && at.seconds == 123));
        assert!(matches!(app.ip, [IpCheck::Idle, IpCheck::Idle]));
        app.settings.privacy = true;
        for action in [Action::CheckIp, Action::TestConnection, Action::CopyIp([1, 2, 3, 4].into())] {
            assert!(app.page().unwrap().area_of(action).is_none());
            assert_eq!(app.act(action), Response::Nothing);
        }
        assert_eq!(TESTS.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn reports_return_to_the_screen_that_opened_them() {
        let mut app = app(&["a"]);
        for report in [Action::History, Action::Events, Action::PublicIp, Action::Health] {
            app.show_settings();
            app.scroll_page(40.);
            let scroll = app.page.as_ref().unwrap().scroll;
            app.act(report);
            app.render(560, 460, 1., true);
            let done = app.layout().done_button(app.button_width(ENGLISH.done));
            click(&mut app, done);
            let settings = app.page.as_ref().unwrap();
            assert_eq!(settings.report, None);
            assert_eq!(settings.scroll, scroll);
            key(&mut app, Key::Escape);
            app.act(report);
            key(&mut app, Key::Escape);
            assert!(app.page.is_none());
        }
    }

    #[test]
    fn history_hour_ranking_and_exports_follow_the_selection() {
        let mut app = app(&[]);
        app.show_settings();
        press(&mut app, Action::HistoryDays(30));
        let now = (app.host.now)();
        let reading = Reading {
            apps: vec![usage("download", 1000, 10), usage("uploader", 1, 100)],
            total: Traffic { rx: 1001, tx: 110 },
            complete: true,
            ..Reading::default()
        };
        app.history.record(&reading, now);
        press(&mut app, Action::History);
        let hour = Action::HistoryHour(now.date, now.seconds / 3600);
        press(&mut app, hour);
        assert!(app.page().unwrap().area_of(Action::HistoryCsv).is_none());
        assert_eq!(app.act(Action::SaveHistoryJson), Response::Nothing);
        press(&mut app, Action::HistoryBack);
        assert_eq!(press(&mut app, Action::HistoryCsv), Response::Copy);
        assert_eq!(app.subject(), app.history.summary(30, now).csv());
        let Response::SaveHistory("bytewatch.csv", cancel) = press(&mut app, Action::SaveHistoryCsv) else {
            panic!("expected CSV dialog")
        };
        assert_eq!(app.act(Action::SaveHistoryCsv), Response::Nothing);
        app.history_destination(cancel, Ok(None));
        press(&mut app, hour);
        press(&mut app, Action::HistoryUploads(true));
        press(&mut app, Action::HistoryApp(0));
        press(&mut app, Action::ReportDays(1));
        assert_eq!(press(&mut app, Action::HistoryJson), Response::Copy);
        assert!(app.subject().contains(r#""name":"uploader""#));
        assert!(!app.subject().contains(r#""name":"download""#));
        assert!(app.subject().contains(r#""days":1"#));
        assert!(app.selected.is_none());
        let expected = app.subject().to_owned();
        let path = std::env::temp_dir().join(format!("bytewatch-ui-export-{}.json", std::process::id()));
        let Response::SaveHistory("bytewatch.json", save) = press(&mut app, Action::SaveHistoryJson) else {
            panic!("expected JSON dialog")
        };
        app.history_destination(cancel, Ok(Some(path.clone())));
        assert!(!path.exists());
        app.history.record(&reading, now);
        app.refresh_history(now);
        app.history_destination(save, Ok(Some(path.clone())));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        std::fs::remove_file(&path).unwrap();
        let Response::SaveHistory(_, stale) = press(&mut app, Action::SaveHistoryJson) else {
            panic!("expected another dialog")
        };
        press(&mut app, Action::HistoryAll);
        app.history_destination(stale, Ok(Some(path.clone())));
        assert!(!path.exists());
        assert!(app.page().unwrap().area_of(Action::HistoryApp(1)).is_some());
        assert_eq!(app.settings.history_days, 30);
    }

    #[test]
    fn reporting_does_not_change_retention_or_share_local_history_with_remote_hosts() {
        let mut app = app(&["a"]);
        app.show_settings();
        press(&mut app, Action::HistoryDays(30));
        press(&mut app, Action::Behavior(true));
        assert!(app.settings.alerts.behavior);
        measure(&mut app, "a", 4500);
        press(&mut app, Action::History);
        press(&mut app, Action::ReportDays(1));
        assert_eq!(app.page.as_ref().unwrap().days, Some(1));
        assert_eq!(app.settings.history_days, 30);
        assert_eq!(app.history.summary(30, (app.host.now)()).total.rx, 4500);
        app.render(560, 460, 1., true);
        key(&mut app, Key::Escape);
        app.show_settings();
        press(&mut app, Action::HistoryDays(0));
        assert_eq!(app.settings.history_days, 30);
        key(&mut app, Key::Escape);
        assert_eq!(app.settings.history_days, 30);
        press(&mut app, Action::HistoryDays(0));
        prompts::accept(&mut app);
        assert!(app.history.summary(30, (app.host.now)()).daily.is_empty());

        let mut other = app_on(Host::default().watching("server", false), &["b"]);
        key(&mut other, Key::Commands);
        assert!(!other.menu.as_ref().unwrap().names().contains(&ENGLISH.history));
        other.show_settings();
        assert!(other.page().unwrap().area_of(Action::HistoryDays(7)).is_none());
    }

    #[test]
    fn quality_detail_replaces_global_diagnosis_with_app_navigation() {
        let mut app = app(&["a"]);
        app.show(View::Quality);
        app.select(Some("a".into()));
        app.render(560, 460, 1., true);
        assert!(app.finding_lines().is_empty());
        let layout = app.layout();
        let back = layout.back_button(app.button_width(ENGLISH.back_to_apps));
        assert!(layout.finding.contains(center(back)));
        click(&mut app, back);
        assert!(app.selected.is_none());
        assert!(!app.finding_lines().is_empty());
    }

    #[test]
    fn an_empty_active_filter_can_be_cleared_without_losing_the_search() {
        let mut app = app(&["idle", "busy"]);
        app.act(Action::ActiveOnly(true));
        measure(&mut app, "busy", 1);
        app.app_query = "missing".into();
        app.render(560, 460, 1., true);
        assert!(!app.links.iter().any(|(_, link)| *link == Link::ShowAllApps));
        app.app_query = "idle".into();
        assert!(app.targets().is_empty());
        let button = link(&mut app, &Link::ShowAllApps);
        click(&mut app, button);
        assert!(!app.settings.active_only);
        assert_eq!(app.app_query, "idle");
        assert_eq!(app.targets(), vec![Target::App("idle".into())]);
    }

    #[test]
    fn pinned_programs_and_active_filter_change_keyboard_targets_too() {
        let mut app = app(&["small", "busy"]);
        assert_eq!(app.targets()[0], Target::App("busy".into()));
        let second = app.layout().row(1, ROW, 0.);
        right_click(&mut app, second);
        choose(&mut app, ENGLISH.pin_app);
        assert_eq!(app.targets()[0], Target::App("small".into()));
        measure(&mut app, "busy", 10);
        key(&mut app, Key::Commands);
        choose(&mut app, ENGLISH.active_only);
        assert_eq!(app.targets(), vec![Target::App("busy".into())]);
        measure(&mut app, "small", 1);
        assert_eq!(app.targets(), vec![Target::App("small".into())]);
        let conn = app.live.apps[&"small".into()].connections.values().next().unwrap();
        assert_eq!(conn.activity, 0b101);
    }

    #[test]
    fn privacy_masks_remote_titles_and_connection_copy_actions() {
        let mut app = app_on(Host::default().watching("private.example", false), &["a"]);
        app.select(Some("a".into()));
        let target = app.targets().remove(0);
        assert_eq!(app.name_of(&target).as_deref(), Some("8.8.8.8"));
        app.act(Action::Privacy(true));
        assert!(!app.title().contains("private.example"));
        assert!(app.name_of(&target).is_none());
        assert!(app.items(&target).is_empty());
        app.render(560, 460, 1., true);
        app.render(1100, 720, 1., true);
        app.act(Action::Privacy(false));
        assert_eq!(app.title(), "private.example – Bytewatch");
        assert_eq!(app.name_of(&target).as_deref(), Some("8.8.8.8"));
    }

    #[test]
    fn restoring_defaults_preserves_privacy_and_event_retention() {
        let path = std::env::temp_dir().join(format!("bytewatch-restore-events-{}", std::process::id()));
        let host = Host { folder: Folder(Some(path.clone())), ..Host::default() };
        let mut local = app_on(host.clone(), &[]);
        local.remember_network(Moment::default(), "session");
        local.act(Action::KeepEvents(true));
        local.act(Action::Privacy(true));
        local.act(Action::Bits(true));
        local.remember_network(Moment::default(), "saved");
        local.show_settings();
        press(&mut local, Action::RestoreDefaults);
        prompts::accept(&mut local);
        assert!(!local.settings.bits);
        assert!(local.settings.keep_events && local.settings.privacy);
        assert_eq!(local.events.rows.len(), 2);
        assert_eq!(local.events.rows[1].message, "session");

        let again = app_on(host, &[]);
        assert!(again.settings.keep_events && again.settings.privacy);
        assert_eq!(again.events.rows.len(), 1);
        assert_eq!(again.events.rows[0].message, "saved");
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn events_are_only_persistent_for_this_computer() {
        let path = std::env::temp_dir().join(format!("bytewatch-local-events-{}", std::process::id()));
        let host = Host { folder: Folder(Some(path.clone())), ..Host::default() };
        let mut local = app_on(host.clone(), &[]);
        assert!(!local.settings.keep_events && !local.settings.privacy);
        local.show_settings();
        press(&mut local, Action::KeepEvents(true));
        local.remember_network(Moment::default(), "local");
        let mut remote = app_on(host.clone().watching("server", false), &[]);
        assert!(!remote.settings.keep_events && remote.events.rows.is_empty());
        remote.remember_network(Moment::default(), "remote");
        remote.events.clear();
        let mut again = app_on(host, &[]);
        assert_eq!(again.events.rows.len(), 1);
        assert_eq!(again.events.rows[0].message, "local");
        again.apply_action(Action::KeepEvents(false));
        assert!(again.events.rows.is_empty());
        assert!(!path.join("events.txt").exists());
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn transfer_editor_routes_rules_through_settings_and_muted_notifications() {
        use crate::alerts::{Direction, Transfer};
        let mut app = app(&["Mail"]);
        let row = app.layout().row(0, ROW, 0.);
        assert!(right_click(&mut app, row).contains(&ENGLISH.transfer_alert));
        choose(&mut app, ENGLISH.transfer_alert);
        assert!(!app.settings.alerts.any());
        press(&mut app, Action::TransferDirection(Some(Direction::Upload)));
        assert_eq!(app.settings.alerts.transfers["Mail"], Transfer::default());
        press(&mut app, Action::TransferDirection(Some(Direction::Download)));
        let mut replace = |amount, text| {
            press(&mut app, Action::Edit(amount));
            let len = app.editing().unwrap().1.chars().count();
            for _ in 0..len {
                app.handle(Event::Key(Key::Backspace));
            }
            type_text(&mut app, text);
            app.handle(Event::Key(Key::Enter))
        };
        assert_eq!(replace(Amount::TransferMinutes, "61"), Response::Redraw);
        assert_eq!(replace(Amount::TransferMinutes, "7"), Response::SettingsChanged);
        assert_eq!(replace(Amount::Transfer, "0"), Response::Redraw);
        assert_eq!(replace(Amount::Transfer, "2 kb"), Response::SettingsChanged);
        let rule = Transfer { direction: Direction::Download, bytes: 2000, minutes: 7 };
        assert_eq!(app.settings.alerts.transfers["Mail"], rule);
        assert_eq!(Settings::read(&app.settings.write()).alerts.transfers["Mail"], rule);
        app.close_page();
        assert!(right_click(&mut app, row).contains(&ENGLISH.mute_hour));
        choose(&mut app, ENGLISH.mute_hour);
        app.settings.privacy = true;
        assert!(measure(&mut app, "Mail", 2001).is_empty());
        assert!(app.alerts.is_empty());
        let message = "Mail · Download > 2 KB · Last 7 min";
        assert!(app.events.rows.iter().any(|row| row.message == message));
        app.show_settings();
        press(&mut app, Action::Transfer(Some(0)));
        press(&mut app, Action::TransferDirection(None));
        assert!(!app.settings.alerts.any());
        assert!(Settings::read(&app.settings.write()).alerts.transfers.is_empty());
        app.close_page();
        assert!(app.page.as_ref().unwrap().report.is_none());
        assert!(app.page().unwrap().area_of(Action::Transfer(Some(0))).is_none());
        press(&mut app, Action::Unmute(0));
        app.close_page();
        assert!(measure(&mut app, "Mail", 5000).is_empty());
        right_click(&mut app, row);
        choose(&mut app, ENGLISH.transfer_alert);
        press(&mut app, Action::TransferDirection(Some(Direction::Both)));
        app.close_page();
        assert!(measure(&mut app, "Mail", 100_000_000).is_empty());
        assert_eq!(measure(&mut app, "Mail", 1), ["Mail · Combined > 100 MB · Last 5 min"]);
        assert!(measure(&mut app, "Mail", 1).is_empty());
        assert_eq!(app.alerts.len(), 1);
    }

    #[test]
    fn transfer_editor_is_local_and_requires_an_app() {
        let mut app = app(&["Mail"]);
        let has_transfer = |app: &App, name: &str| {
            app.items(&Target::App(name.into())).iter().any(|item| item.name == app.texts().transfer_alert)
        };
        assert!(!has_transfer(&app, UNATTRIBUTED));
        app.host = Host::default().watching("server", false);
        assert!(!has_transfer(&app, "Mail"));
    }

    #[test]
    fn muting_from_the_app_menu_keeps_the_timeline_and_usage() {
        let mut app = app(&["Mail"]);
        app.settings.alerts.app_limits.insert("Mail".into(), 1);
        let row = app.layout().row(0, ROW, 0.);
        let choices = right_click(&mut app, row);
        assert!(choices.contains(&ENGLISH.mute_hour) && choices.contains(&ENGLISH.mute_today));
        assert_eq!(choose(&mut app, ENGLISH.mute_indefinitely), Response::SettingsChanged);
        assert_eq!(app.settings.alerts.muted["Mail"], i64::MAX);
        assert!(measure(&mut app, "Mail", 100).is_empty());
        assert!(app.alerts.is_empty());
        assert!(app.watcher.used_today("Mail") >= 100);
        assert!(app.events.rows.iter().any(|row| row.message.contains("Mail")));
        assert!(right_click(&mut app, row).contains(&ENGLISH.unmute));
        choose(&mut app, ENGLISH.unmute);
        assert!(app.settings.alerts.muted.is_empty());
        right_click(&mut app, row);
        choose(&mut app, ENGLISH.mute_hour);
        assert_eq!(app.settings.alerts.muted["Mail"], 3600);
        app.show_settings();
        press(&mut app, Action::Unmute(0));
        assert!(app.settings.alerts.muted.is_empty());
    }

    #[test]
    fn quiet_times_and_expiration_apply_at_delivery() {
        let mut app = app(&["Mail"]);
        app.settings.alerts.quiet_nights = true;
        app.settings.alerts.quiet_calls = true;
        app.settings.alerts.muted.insert("Mail".into(), 8 * 3600);
        let deliver = |app: &mut App, hour: u32| {
            let at = Moment { seconds: hour * 3600, ..Moment::default() };
            let mut messages = vec!["quota".to_owned(), "Mail".to_owned()];
            let alert = Alert { app: "Mail".into(), path: String::new(), kind: Kind::NewApp };
            app.deliver_alerts(at, vec![alert], &mut messages);
            messages
        };
        assert!(deliver(&mut app, 6).is_empty());
        assert_eq!(deliver(&mut app, 7), ["quota"]);
        assert_eq!(deliver(&mut app, 8).len(), 2);
        assert!(app.settings.alerts.muted.is_empty());
        assert_eq!(deliver(&mut app, 21).len(), 2);
        assert!(deliver(&mut app, 22).is_empty());
        let calls = [(AppId::from("Teams"), Traffic { rx: 100_000, tx: 100_000 })].into();
        app.live.calls.update(&calls, 10.0);
        assert!(deliver(&mut app, 12).is_empty());
        app.settings.alerts.quiet_calls = false;
        assert_eq!(deliver(&mut app, 12).len(), 2);
    }

    #[test]
    fn patch_201_grouped_alert_opens_latest_event_after_muting_and_quota() {
        let mut app = app(&["Mail", "Sync"]);
        app.settings.alerts.muted.insert("Sync".into(), 3600);
        let port = |name: &str, p| Alert { app: name.into(), path: String::new(), kind: Kind::NewPort(p) };
        let alerts = vec![port("Mail", 80), port("Sync", 23), port("Mail", 443)];
        let mut messages = vec!["quota".into(), "same".into(), "same".into(), "same".into()];
        let ids = app.deliver_alerts(Moment::default(), alerts, &mut messages);
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], Some(app.events.rows.back().unwrap().id));
        assert_eq!(ids[1], Some(app.events.rows.front().unwrap().id));
        assert_eq!(app.alerts.last().unwrap().event, ids[1]);
        assert!(messages[1].starts_with("×2"));
        app.open_notification(ids[1]);
        assert_eq!(app.selected, Some("Mail".into()));
    }

    #[test]
    fn one_card_per_app_and_kind_within_one_minute() {
        let mut app = app(&[]);
        let port =
            |name: &str, number| Alert { app: name.into(), path: String::new(), kind: Kind::NewPort(number) };
        let alerts = vec![
            port("Mail", 80),
            port("Mail", 443),
            port("Sync", 80),
            Alert { app: "Mail".into(), path: String::new(), kind: Kind::NewApp },
        ];
        let mut messages = vec![String::new(); alerts.len()];
        app.deliver_alerts(Moment::default(), alerts, &mut messages);
        assert_eq!(messages.len(), 3);
        assert!(messages[0].starts_with("×2") && messages[0].contains("443"));
        for (seconds, count) in [(59, 0), (60, 1)] {
            let mut messages = vec![String::new()];
            app.deliver_alerts(
                Moment { seconds, ..Moment::default() },
                vec![port("Mail", 8080)],
                &mut messages,
            );
            assert_eq!(messages.len(), count);
        }
        assert_eq!(app.alerts.len(), 4);
    }

    #[test]
    fn timeline_clusters_measured_events_and_opens_only_visible_live_apps() {
        let mut app = app(&["a"]);
        app.settings.alerts.app_limits.insert("a".into(), 1);
        let mut tunnel = usage("a", 100, 0);
        tunnel.route = Some(Route::Vpn);
        let reading = Reading { apps: vec![tunnel], metered: true, ..Reading::default() };
        for _ in 0..2 {
            app.update(Update { reading: reading.clone(), seconds: 1., notice: None });
        }
        assert_eq!(app.events.rows.len(), 3); // One metered switch, first VPN use and the alert.
        let newest = app.events.rows[0].id;
        let oldest = app.events.rows[2].id;
        app.remember_network(Moment::default(), "outside the sample");
        let dot = link(&mut app, &Link::Timeline(oldest, newest));
        click(&mut app, dot);
        assert_eq!(app.page.as_ref().unwrap().timeline.period, timeline::Period::Marker(oldest, newest));
        let inspect = Action::EventApp(newest);
        assert!(app.page().unwrap().area_of(inspect).is_some());
        press(&mut app, Action::EventType(Some(events::Category::Network)));
        assert!(app.page().unwrap().area_of(inspect).is_none());
        press(&mut app, Action::EventType(None));
        press(&mut app, Action::EventPeriod(timeline::Period::All));
        app.settings.privacy = true;
        assert!(app.page().unwrap().area_of(inspect).is_none());
        assert_eq!(app.act(inspect), Response::Nothing);
        app.settings.privacy = false;
        press(&mut app, inspect);
        assert_eq!(app.selected, Some("a".into()));
        assert!(app.page.is_none());
        key(&mut app, Key::Escape);
        let open = app.page.as_ref().unwrap();
        assert_eq!(open.report, Some(Action::Events));
        assert_eq!(open.timeline.period, timeline::Period::All);
        key(&mut app, Key::Escape);
        app.apply_action(Action::ResetTotals);
        app.render(860, 640, 1., true);
        assert!(!app.links.iter().any(|(_, link)| matches!(link, Link::Timeline(..))));
    }

    #[test]
    fn events_keep_closed_alerts_and_mark_remote_gaps() {
        let mut app = app(&["a"]);
        app.settings.alerts.app_limits.insert("a".into(), 1);
        measure(&mut app, "a", 100);
        let close = alert_link(&mut app, true);
        click(&mut app, close);
        assert!(app.alerts.is_empty());
        assert_eq!(app.events.rows.len(), 1);
        key(&mut app, Key::Commands);
        choose(&mut app, ENGLISH.events);
        app.render(560, 460, 1., true);
        press(&mut app, Action::ClearEvents);
        prompts::accept(&mut app);
        assert!(app.events.rows.is_empty());
        let mut remote = app_on(Host::default().watching("server", false), &["b"]);
        remote.last_sample.as_mut().unwrap().1 -= Duration::from_secs(8);
        for _ in 0..2 {
            remote.update(Update {
                reading: Reading::default(),
                seconds: 0.,
                notice: Some(Notice::ConnectionLost),
            });
        }
        remote.render(560, 460, 1., true);
        measure(&mut remote, "b", 50);
        assert_eq!(remote.events.rows.len(), 2);
        assert!(remote.live.overall.recent(120., 240).iter().any(|(_, s)| s.gap && s.seconds >= 7.));
    }

    #[test]
    fn pausing_freezes_the_view_but_not_the_measurement() {
        let mut app = app(&["a"]);
        app.handle(Event::Key(Key::Space));
        let apps = vec![usage("a", 500, 0)];
        let reading =
            Reading { total: Traffic { rx: 500, tx: 0 }, apps, complete: true, ..Reading::default() };
        app.update(Update { reading, seconds: 1.0, notice: None });
        assert_eq!(app.model().apps[&"a".into()].series.total.rx, 1000);
        app.handle(Event::Key(Key::Space));
        assert_eq!(app.model().apps[&"a".into()].series.total.rx, 1500);
    }

    #[test]
    fn scrolling_stays_within_the_list() {
        let names: Vec<String> = (0..60).map(|i| format!("app {i}")).collect();
        let mut app = app(&names.iter().map(String::as_str).collect::<Vec<_>>());
        app.handle(Event::Scroll(1e9));
        assert_eq!(app.scroll, app.layout().max_scroll(60, ROW));
        app.handle(Event::Scroll(-1e9));
        assert_eq!(app.scroll, 0.0);
    }

    #[test]
    fn a_new_notice_must_not_turn_an_insights_click_into_a_permission_request() {
        let mut app = app(&["mail"]);
        app.render(860, 640, 1., true);
        let (x, y) = center(app.links.iter().find(|(_, l)| *l == Link::Insights).unwrap().0);
        app.handle(Event::Press(x, y));
        app.notice = Some(Notice::WindowsNeedsAdmin);
        assert_eq!(app.handle(Event::Lift(x, y)), Response::Redraw);
        assert!(app.page.is_none());
    }

    #[test]
    fn notice_button_requests_access() {
        let mut app = app(&["a"]);
        app.notice = Some(Notice::WindowsNeedsAdmin);
        let button = app.layout().footer_button(app.button_width(ENGLISH.restart_as_admin));
        assert_eq!(click(&mut app, button), Response::RequestAccess);
    }

    /// Presses a control of the settings.
    fn press(app: &mut App, action: Action) -> Response {
        // Lay out the controls at the test size before computing their centers.
        app.render(860, 640, 1.0, true);
        let area = app.page().unwrap().area_of(action).unwrap_or_else(|| panic!("{action:?} is missing"));
        let (x, y) = center(area);
        if matches!(
            action,
            Action::SmallOptions
                | Action::History
                | Action::Events
                | Action::PublicIp
                | Action::Health
                | Action::Jump(_)
        ) {
            return app.handle(Event::Click(x, y));
        }
        let visible = app.layout().page();
        app.scroll_page(-1e9);
        app.scroll_page((y - visible.y - visible.h / 2.0).max(0.0));
        let scroll = app.page.as_ref().unwrap().scroll;
        app.render(860, 640, 1.0, true);
        app.handle(Event::Click(x, y - scroll))
    }

    #[test]
    fn settings_are_applied_and_remembered() {
        let path = std::env::temp_dir().join(format!("bytewatch-app-{}", std::process::id()));
        let host = Host {
            folder: Folder(Some(path.clone())),
            languages: vec!["de-DE".into()],
            has_status_item: true,
            status_item_has_text: true,
            now: || Moment { date: Date { year: 2026, month: 12, day: 26 }, seconds: 0 },
            ..Host::default()
        };
        let mut app = app_on(host.clone(), &["a"]);
        assert_eq!(app.language, Language::German);
        let button = app.layout().settings_button();
        click(&mut app, button);
        assert!(app.page.is_some());
        press(&mut app, Action::ListLanguages);
        assert_eq!(press(&mut app, Action::Language(Some(Language::Turkish))), Response::SettingsChanged);
        assert_eq!(app.texts().settings, "Ayarlar");
        press(&mut app, Action::Interval(5000));
        press(&mut app, Action::KeepRunning(false));
        press(&mut app, Action::Appearance(Appearance::Light));
        assert!(!app.keeps_running() && !app.is_dark(true));

        press(&mut app, Action::UseLimit(true));
        press(&mut app, Action::Edit(Amount::Limit));
        (0..LONGEST_AMOUNT)
            .for_each(|_| assert_eq!(app.handle(Event::Key(Key::Backspace)), Response::Redraw));
        type_text(&mut app, "2,5");
        // Opening another field takes over the first one.
        press(&mut app, Action::Edit(Amount::Used));
        assert_eq!(app.settings.limit.unwrap().bytes, 2_500_000_000);
        app.handle(Event::Key(Key::Escape));
        assert!(app.page.is_some());
        app.close();
        app.handle(Event::Key(Key::Escape));
        assert!(app.page.is_none());

        let mut again = app_on(host, &["a"]);
        assert_eq!(again.settings, app.settings);
        assert_eq!(again.limit_summary().unwrap(), "Veri kotası: 9,09 KB / 2,50 GB");
        again.show_settings();
        press(&mut again, Action::RestoreDefaults);
        prompts::accept(&mut again);
        assert_eq!((again.language, again.settings.limit), (Language::German, app.settings.limit));
        press(&mut again, Action::UseLimit(false));
        assert!(!path.join(Folder::USAGE).exists());
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn assistants_are_answered_only_when_allowed() {
        let path = std::env::temp_dir().join(format!("bw-app-{}", std::process::id()));
        let host =
            Host { folder: Folder(Some(path.clone())), program: "/bin/bytewatch".into(), ..Host::default() };
        let mut app = app_on(host, &["a"]);
        assert!(app.desk.is_none());
        app.show_settings();
        press(&mut app, Action::AnswerAssistants(true));
        assert!(app.desk.is_some());
        press(&mut app, Action::UseLimit(true));
        let limit = app.facts().limit.unwrap();
        assert_eq!((limit.limit.bytes, limit.used), (FIRST_LIMIT.bytes, 0));
        assert_eq!(press(&mut app, Action::ShowSteps), Response::OpenSteps);
        assert!(std::fs::read_to_string(app.steps().unwrap()).unwrap().contains("/bin/bytewatch mcp"));
        press(&mut app, Action::RestoreDefaults);
        prompts::accept(&mut app);
        assert!(app.desk.is_none() && !app.settings.assistants);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn every_control_can_be_pressed_in_every_language() {
        let host = Host {
            has_status_item: true,
            status_item_has_text: true,
            open_at_login: |_| Some(true),
            draw_text: Some(|text, size, _, _| {
                Some(Drawn {
                    coverage: Coverage::default(),
                    advance: size * 0.6 * text.chars().count() as f32,
                })
            }),
            ..Host::default()
        };
        let mut app = app_on(host, &["a"]);
        assert_eq!(app.languages.len(), Language::ALL.len());
        app.settings.limit = Some(FIRST_LIMIT);
        app.meter = Some(Meter::default());
        for language in Language::ALL {
            (app.settings.language, app.language) = (Some(language), language);
            app.page = Some(OpenPage { listing_languages: true, ..OpenPage::default() });
            for width in [560, 1100] {
                app.render(width, 460, 1.0, true);
                let page = app.page().unwrap();
                let end = app.layout().width;
                for action in page.actions() {
                    let area = page.area_of(action).unwrap();
                    assert!(area.x >= 0.0 && area.right() <= end, "{language:?} {action:?}");
                    assert_eq!(page.action_at(center(area), 0.0), Some(action), "{language:?}");
                }
            }
            app.page = None;
            app.render(560, 460, 1.0, true);
            app.render(1100, 700, 2.0, false);
        }
    }

    #[test]
    fn the_window_is_mirrored_for_arabic() {
        let draw_text: crate::gfx::DrawText =
            |_, _, _, _| Some(Drawn { coverage: Coverage::default(), advance: 20.0 });
        let host = Host { languages: vec!["ar".into()], draw_text: Some(draw_text), ..Host::default() };
        let mut app = app_on(host, &["a"]);
        assert!(app.is_rtl());
        let tab = app.layout().tab(1);
        let (x, y) = center(tab);
        app.handle(Event::Click(860.0 - x, y));
        assert_eq!(app.view, View::Quality);
    }

    #[test]
    fn larger_text_never_pushes_controls_out_of_the_window() {
        let mut app = app(&["a"]);
        app.settings.text_size = 130;
        app.render(860, 640, 1.0, true);
        assert_eq!(app.zoom, 1.3);
        let (x, y) = center(app.layout().about_button());
        app.handle(Event::Click(x * 1.3, y * 1.3));
        assert!(app.about);
        app.render(560, 460, 1.0, true);
        assert_eq!(app.zoom, 1.0);
    }

    #[test]
    fn a_limit_warns_and_is_shown() {
        let mut app = app(&["a"]);
        app.settings.limit = Some(Limit { bytes: 1000, renewal: Renewal::Never, metered_only: false });
        app.apply_settings();
        let apps = vec![usage("a", 850, 0)];
        let reading = Reading { total: Traffic { rx: 850, tx: 0 }, apps, ..Reading::default() };
        let warning = app.update(Update { reading, seconds: 1.0, notice: None });
        assert_eq!(warning, ["85% of your data limit is used"]);
        app.render(860, 640, 1.0, true);
        let area = app.links[0].0;
        click(&mut app, area);
        assert!(app.page.is_some());
    }

    fn alert_link(app: &mut App, close: bool) -> Rect {
        let id = app.alerts.last().unwrap().event;
        let target = if close { Link::CloseAlert(id) } else { Link::Alert(id) };
        link(app, &target)
    }

    fn link(app: &mut App, wanted: &Link) -> Rect {
        app.render(860, 640, 1.0, true);
        let found = app.links.iter().find(|(_, link)| link == wanted);
        found.unwrap_or_else(|| panic!("{wanted:?} is missing")).0
    }

    fn measure(app: &mut App, name: &str, rx: u64) -> Vec<String> {
        let apps = vec![usage(name, rx, 0)];
        let reading = Reading { total: Traffic { rx, tx: 0 }, apps, complete: true, ..Reading::default() };
        app.update(Update { reading, seconds: 1.0, notice: None })
    }

    #[test]
    fn an_app_gets_a_daily_limit_and_reports_it() {
        let mut app = app(&["game"]);
        app.select(Some("game".into()));
        let area = link(&mut app, &Link::AppLimit);
        click(&mut app, area);
        type_text(&mut app, "5 kb");
        app.render(860, 640, 1.0, true);
        assert_eq!(app.handle(Event::Key(Key::Enter)), Response::SettingsChanged);
        assert_eq!(app.settings.alerts.app_limits["game"], 5000);
        assert!(app.wants_notifications());

        // What was used before the limit was set counts too.
        assert_eq!(measure(&mut app, "game", 4000), ["game reached its daily limit of 5 KB"]);
        assert!(measure(&mut app, "game", 4000).is_empty());
        app.select(None);
        let card = alert_link(&mut app, false);
        click(&mut app, card);
        assert_eq!((app.selected.as_ref(), app.alerts.len()), (Some(&"game".into()), 0));

        // Clicking elsewhere takes over what was typed, and nothing removes it.
        let area = link(&mut app, &Link::AppLimit);
        click(&mut app, area);
        assert_eq!(app.typed_limit.as_deref(), Some("5 KB"));
        (0..4).for_each(|_| assert_eq!(app.handle(Event::Key(Key::Backspace)), Response::Redraw));
        assert_eq!(app.handle(Event::Click(5.0, 5.0)), Response::SettingsChanged);
        assert!(app.settings.alerts.app_limits.is_empty());

        // So do other keys, and those still do their work.
        let area = link(&mut app, &Link::AppLimit);
        click(&mut app, area);
        type_text(&mut app, "7 mb");
        assert_eq!(app.handle(Event::Key(Key::Find)), Response::SettingsChanged);
        assert!(app.searching && app.typed_limit.is_none());
        assert_eq!(app.settings.alerts.app_limits["game"], 7_000_000);
    }

    #[test]
    fn patch_201_mouse_release_does_not_act_on_a_replacement_alert() {
        for close in [false, true] {
            let mut app = app(&["a"]);
            app.settings.alerts.app_limits = [("a".to_owned(), 1), ("b".to_owned(), 1)].into();
            measure(&mut app, "a", 10);
            let (x, y) = center(alert_link(&mut app, close));
            app.handle(Event::Press(x, y));
            measure(&mut app, "b", 10);
            app.render(860, 640, 1., true);
            app.handle(Event::Lift(x, y));
            assert!(app.selected.is_none());
            assert_eq!(app.alerts.len(), 2);
        }
    }

    #[test]
    fn alerts_can_be_closed_one_by_one() {
        let mut app = app(&["a"]);
        app.settings.alerts.app_limits = [("a".to_owned(), 1), ("b".to_owned(), 1)].into();
        assert_eq!(measure(&mut app, "a", 10).len() + measure(&mut app, "b", 10).len(), 2);
        for left in [1, 0] {
            let close = alert_link(&mut app, true);
            click(&mut app, close);
            assert_eq!(app.alerts.len(), left);
        }
        assert!(app.selected.is_none());
        app.settings.alerts.app_limits.insert("c".into(), 9);
        app.show_settings();
        press(&mut app, Action::Edit(Amount::App(2)));
        (0..3).for_each(|_| assert_eq!(app.handle(Event::Key(Key::Backspace)), Response::Redraw));
        type_text(&mut app, "1 gb");
        app.handle(Event::Key(Key::Enter));
        assert_eq!(app.settings.alerts.app_limits["c"], 1_000_000_000);
        press(&mut app, Action::RemoveAppLimit(0));
        press(&mut app, Action::AlertHeavyUse(Some(HEAVY_USE[1])));
        press(&mut app, Action::RestoreDefaults);
        prompts::accept(&mut app);
        assert_eq!(app.settings.alerts.app_limits.len(), 2);
        assert_eq!(app.settings.alerts.heavy_use, None);
    }

    #[test]
    fn the_quality_view_explains_a_slow_connection() {
        let mut app = app(&["a"]);
        assert!(app.finding_lines().is_empty()); // Not in the other view.
        app.handle(Event::Key(Key::Tab));
        app.render(560, 460, 1.0, true);
        let mut feed = |sent, latency| {
            let mut sync = usage("sync", 0, sent);
            sync.quality = Quality::new(latency, 0.0, 0, sync.traffic);
            let reading = Reading { total: sync.traffic, apps: vec![sync], ..Reading::default() };
            app.update(Update { reading, seconds: 1.0, notice: None });
        };
        (0..3).for_each(|_| feed(1_000, 0.02));
        (0..10).for_each(|_| feed(900_000, 0.4));
        let text = app.finding_lines().join(" ");
        assert!(text.starts_with("sync fills your upload. Latency rose from 20"), "{text}");
        let area = link(&mut app, &Link::App("sync".into()));
        click(&mut app, area);
        assert_eq!(app.selected, Some("sync".into()));
    }

    #[test]
    fn dragging_the_lower_edge_changes_only_height_and_remembers_it() {
        let mut app = app(&["a", "b", "c", "d"]);
        app.show_small(true);
        app.render(580, 308, 2., true);
        assert_eq!(app.small_size(), (290., 154.));
        assert_eq!(app.handle(Event::Click(145., 149.)), Response::ResizeSmall);
        // Moving horizontally, including off the edge, cannot change the width.
        app.handle(Event::PointerMoved(720., 149.));
        assert_eq!(app.small_size(), (290., 154.));
        app.handle(Event::PointerLeft);
        assert_eq!(app.handle(Event::PointerMoved(-15., 215.)), Response::ResizeSmall);
        assert_eq!(app.small_size(), (290., 220.));
        app.render(580, 440, 2., true);
        app.handle(Event::PointerMoved(25., 5000.));
        assert_eq!(app.small_size(), (290., 528.));
        app.handle(Event::PointerMoved(25., -5.));
        assert_eq!(app.small_size(), (290., 110.));
        assert_eq!(app.handle(Event::Release(20.)), Response::SettingsChanged);
        app.handle(Event::PointerMoved(125., 105.));
        assert_eq!(Settings::read(&app.settings.write()).small_rows, 1);
        app.show_small(false);
        app.show_small(true);
        assert_eq!(app.small_size(), (290., 110.));
    }

    #[test]
    fn picker_search_is_local_and_keeps_selection_and_live_indices() {
        let mut app = app(&["alpha", "İzmir Posta", "zeta"]);
        app.app_query = "main".into();
        app.show_small(true);
        app.render(290, 154, 1., true);
        click(&mut app, small::settings_button());
        app.handle(Event::Scroll(100.));
        assert_eq!(click(&mut app, small::search()), Response::Redraw);
        for c in "izmir posta!".chars() {
            app.handle(Event::Text(c));
        }
        assert!(app.page().unwrap().actions().is_empty());
        key(&mut app, Key::Backspace);
        app.render(290, 154, 1., true);
        let open = app.page.as_ref().unwrap();
        assert_eq!(open.scroll, 0.);
        let index = open.small_choices.iter().position(|name| name == "İzmir Posta").unwrap();
        let action = Action::SmallApp(index);
        assert_eq!(app.page().unwrap().actions(), [action]);
        let row = app.page().unwrap().area_of(action).unwrap();
        click(&mut app, row);
        let clear = app.layout().search_clear();
        click(&mut app, clear);
        assert_eq!(app.page().unwrap().actions().len(), 3);
        app.handle(Event::Text('z'));
        key(&mut app, Key::Escape);
        assert!(app.small_options());
        assert_eq!(app.settings.small_apps, ["İzmir Posta"]);
        assert_eq!(app.app_query, "main");
    }

    #[test]
    fn picker_drag_saves_on_release_and_escape_cancels() {
        let mut app = app(&["alpha", "beta", "gamma"]);
        app.settings.small_rows = 5;
        app.show_small(true);
        app.render(290, 198, 1., true);
        click(&mut app, small::settings_button());
        for index in [2, 0, 1] {
            app.act(Action::SmallApp(index));
        }
        let page = app.page().unwrap();
        let first = page.area_of(Action::SmallApp(2)).unwrap();
        let last = page.area_of(Action::SmallApp(1)).unwrap();
        let handle = Rect { w: small::HANDLE, ..first };
        click(&mut app, handle);
        app.handle(Event::PointerMoved(24., center(last).1));
        app.render(290, 198, 1., true);
        assert_eq!(app.settings.small_apps, ["gamma", "alpha", "beta"]);
        key(&mut app, Key::Escape);
        app.handle(Event::Release(24.));
        assert!(app.small_options());
        assert_eq!(app.settings.small_apps, ["gamma", "alpha", "beta"]);
        click(&mut app, handle);
        app.handle(Event::PointerMoved(24., center(last).1));
        assert_eq!(app.handle(Event::Release(24.)), Response::SettingsChanged);
        assert_eq!(Settings::read(&app.settings.write()).small_apps, ["alpha", "beta", "gamma"]);
        assert_eq!(app.small_size(), (290., 198.));
    }

    #[test]
    fn picker_limit_does_not_block_removal_or_rate_changes() {
        let mut app = app(&["extra"]);
        app.settings.small_apps = (0..crate::settings::MAX_SMALL_ROWS).map(|i| i.to_string()).collect();
        app.show_small(true);
        app.render(290, 154, 1., true);
        click(&mut app, small::settings_button());
        app.render(290, 154, 1., true);
        let extra = Action::SmallApp(usize::from(crate::settings::MAX_SMALL_ROWS));
        assert!(app.page().unwrap().area_of(extra).is_none());
        app.act(Action::SmallApp(0));
        assert!(app.page().unwrap().area_of(extra).is_some());
        assert_eq!(click(&mut app, small::split_rates()), Response::SettingsChanged);
        assert!(Settings::read(&app.settings.write()).small_split_rates);
        click(&mut app, small::confirm());
        app.render(290, 154, 1., true);
        assert_eq!(small::max_scroll(&app.settings, 220.), 13. * small::ROW);
    }

    #[test]
    fn empty_selection_cannot_be_confirmed_or_saved_even_after_resizing() {
        let old = Settings::read("small_window = yes\nsmall_custom = yes\nsmall_app = \n");
        assert!(!old.small_custom);
        let mut app = app(&["mail"]);
        app.show_small(true);
        app.render(290, 154, 1., true);
        click(&mut app, small::settings_button());
        click(&mut app, small::mode(true));
        assert!(app.page.as_ref().unwrap().needs_app);
        assert_eq!(click(&mut app, small::confirm()), Response::Nothing);
        assert_eq!(key(&mut app, Key::Enter), Response::Nothing);
        assert!(app.small_options());
        app.handle(Event::Click(140., 152.));
        app.handle(Event::PointerMoved(140., 240.));
        app.handle(Event::Release(140.));
        assert!(!app.settings.small_custom);
        app.render(290, 242, 1., false);
        let mail = app.page().unwrap().area_of(Action::SmallApp(0)).unwrap();
        click(&mut app, mail);
        assert!(!app.page.as_ref().unwrap().needs_app);
        click(&mut app, mail);
        assert_eq!(click(&mut app, small::confirm()), Response::Nothing);
        click(&mut app, small::mode(false));
        click(&mut app, small::confirm());
        assert!(!app.small_options() && !app.settings.small_custom);
    }

    #[test]
    fn picker_adds_live_apps_without_shifting_click_targets_and_all_chosen_apps_are_reachable() {
        let mut app = app(&["z"]);
        app.settings.small_rows = 1;
        app.show_small(true);
        app.render(290, 110, 1., true);
        click(&mut app, small::settings_button());
        measure(&mut app, "a", 42);
        measure(&mut app, "a", 10);
        assert_eq!(app.page.as_ref().unwrap().small_choices, ["z", "a"]);
        let row = app.page().unwrap().area_of(Action::SmallApp(0)).unwrap();
        click(&mut app, row);
        app.handle(Event::Scroll(1000.));
        let last = app.page().unwrap().area_of(Action::SmallApp(1)).unwrap();
        let scroll = app.page.as_ref().unwrap().scroll;
        click(&mut app, Rect { y: last.y - scroll, ..last });
        assert_eq!(app.settings.small_apps, ["z", "a"]);
        click(&mut app, small::confirm());
        app.handle(Event::Scroll(1000.));
        assert_eq!(app.small_scroll, small::ROW);
        key(&mut app, Key::Up);
        assert_eq!(app.small_scroll, 0.);
        key(&mut app, Key::Down);
        app.handle(Event::Click(145., 105.));
        app.handle(Event::PointerMoved(145., 149.));
        app.handle(Event::Release(145.));
        app.render(290, 154, 1., false);
        assert_eq!(app.small_scroll, 0.);
    }

    #[test]
    fn resize_while_selecting_apps_keeps_the_picker_and_selection() {
        let mut app = app(&["a", "b", "c", "d", "e", "f", "g"]);
        app.show_small(true);
        app.render(580, 308, 2., true);
        click(&mut app, small::settings_button());
        app.render(580, 308, 2., true);
        let first = app.page().unwrap().area_of(Action::SmallApp(0)).unwrap();
        click(&mut app, first);
        app.handle(Event::Scroll(1000.));
        assert!(app.page.as_ref().unwrap().scroll > 0.);
        assert_eq!(app.handle(Event::Click(145., 149.)), Response::ResizeSmall);
        app.handle(Event::PointerLeft);
        assert_eq!(app.handle(Event::PointerMoved(400., 325.)), Response::ResizeSmall);
        assert_eq!(app.small_size(), (290., 330.));
        app.render(580, 660, 2., true);
        assert_eq!(app.page.as_ref().unwrap().scroll, 0.);
        assert_eq!(app.handle(Event::Release(400.)), Response::SettingsChanged);
        assert!(app.small_options());
        assert_eq!(app.handle(Event::Click(145., 325.)), Response::ResizeSmall);
        assert_eq!(app.handle(Event::PointerMoved(-10., 105.)), Response::ResizeSmall);
        app.handle(Event::Release(-10.));
        app.render(290, 110, 1., false);
        assert_eq!(app.layout().page().bottom(), small::grip(110.).y);
        assert_eq!(app.settings.small_apps, ["a"]);
        assert!(app.small_options());
        click(&mut app, small::confirm());
        assert!(app.page.is_none() && app.is_small());
        assert_eq!(app.small_size(), (290., 110.));
        assert_eq!(Settings::read(&app.settings.write()).small_rows, 1);
    }

    #[test]
    fn automatic_profile_is_local_opt_in_and_a_manual_choice_sticks() {
        use crate::settings::Profile;
        let path = std::env::temp_dir().join(format!("bytewatch-auto-profile-{}", std::process::id()));
        let host = Host {
            folder: Folder(Some(path.clone())),
            external_display: || panic!("disabled or remote windows must not query displays"),
            network: || panic!("no network snapshot needed"),
            public_ip: |_| panic!("no public IP lookup needed"),
            ..Host::default()
        };
        let mut local = app_on(host.clone(), &[]);
        local.host.external_display = || Some(true);
        local.show_settings();
        assert_eq!(press(&mut local, Action::AutoProfile(true)), Response::SettingsChanged);
        let update = || Update { reading: Reading::default(), seconds: 1., notice: None };
        local.update(update());
        assert_eq!(local.settings.small_profile(), Profile::Work);
        let saved = Settings::read(&host.folder.load(Folder::SETTINGS));
        assert!(saved.profiles.automatic);
        assert_eq!(saved.small_profile(), Profile::Work);
        let mut remote = app_on(host.clone().watching("server", false), &[]);
        remote.show_settings();
        assert!(!remote.settings.profiles.automatic);
        assert!(remote.page().unwrap().area_of(Action::AutoProfile(true)).is_none());
        assert_eq!(remote.act(Action::AutoProfile(true)), Response::Nothing);
        assert_eq!(press(&mut local, Action::SmallProfile(Profile::Work)), Response::SettingsChanged);
        assert!(!local.settings.profiles.automatic);
        local.update(Update { reading: Reading { metered: true, ..Reading::default() }, ..update() });
        assert_eq!(local.settings.small_profile(), Profile::Work);
        assert!(!Settings::read(&host.folder.load(Folder::SETTINGS)).profiles.automatic);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn profile_network_assignment_rechecks_the_gateway_and_can_be_removed() {
        use crate::settings::Profile;
        fn wait_for_network(app: &mut App, id: u64) {
            for _ in 0..1000 {
                app.poll_profile_network();
                if app.profile_network() == Ok(id) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            panic!("expected a completed network check");
        }

        let path = std::env::temp_dir().join(format!("bytewatch-network-profile-{}", std::process::id()));
        let host =
            Host { folder: Folder(Some(path.clone())), profile_network: || Some(12), ..Host::default() };
        let mut app = app_on(host.clone(), &[]);
        app.show_settings();
        let work = Action::NetworkProfile(12, Some(Profile::Work));
        assert!(app.page().unwrap().area_of(work).is_none());
        assert_eq!(app.act(work), Response::Nothing);
        press(&mut app, Action::AutoProfile(true));
        let height = app.page().unwrap().height;
        wait_for_network(&mut app, 12);
        assert_eq!(app.page().unwrap().height, height);
        assert_eq!(press(&mut app, work), Response::Redraw);
        wait_for_network(&mut app, 12);
        app.follow_profile();
        assert_eq!(app.settings.small_profile(), Profile::Work);
        let saved = || Settings::read(&host.folder.load(Folder::SETTINGS)).profiles;
        assert_eq!(saved().assigned(12), Some(Profile::Work));
        assert!(saved().automatic);

        // The machine changed networks between drawing and clicking.
        app.host.profile_network = || Some(34);
        press(&mut app, Action::NetworkProfile(12, Some(Profile::Home)));
        wait_for_network(&mut app, 34);
        assert_eq!(saved().assigned(12), Some(Profile::Work));
        assert_eq!(saved().assigned(34), None);
        assert_eq!(app.act(work), Response::Nothing);
        app.act(Action::Privacy(true));
        assert!(app.profile_network().is_err());
        assert!(app.page().unwrap().area_of(Action::NetworkProfile(34, None)).is_none());
        assert_eq!(app.act(Action::NetworkProfile(34, None)), Response::Nothing);
        app.host.profile_network = || Some(12);
        app.act(Action::Privacy(false));
        wait_for_network(&mut app, 12);
        press(&mut app, Action::NetworkProfile(12, None));
        wait_for_network(&mut app, 12);
        assert!(!saved().has_networks());
        assert!(saved().automatic);
        let mut remote = app_on(host.watching("server", false), &[]);
        remote.show_settings();
        assert_eq!(remote.act(work), Response::Nothing);
        assert!(remote.page().unwrap().area_of(work).is_none());
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn automatic_profiles_wait_for_picker_and_resize_without_overwriting_saved_heights() {
        use crate::settings::Profile;
        let mut app = app(&["browser"]);
        let update = |route| {
            let mut traffic = usage("browser", 100, 0);
            traffic.route = Some(route);
            let reading = Reading { apps: vec![traffic], ..Reading::default() };
            Update { reading, seconds: 1., notice: None }
        };
        app.settings.small_apps = vec!["home".into()];
        app.settings.select_profile(Profile::Vpn);
        app.settings.small_apps = vec!["mail".into(), "VPN client".into()];
        app.settings.small_rows = 8;
        app.settings.select_profile(Profile::Home);
        app.settings.profiles.automatic = true;
        app.show_small(true);
        app.act(Action::SmallOptions);
        app.update(update(Route::Vpn));
        assert_eq!(app.settings.small_apps, ["home"]);
        app.close_page();
        app.render(290, 154, 1., true);
        assert_eq!(app.handle(Event::Click(145., 149.)), Response::ResizeSmall);
        app.update(update(Route::Vpn));
        assert_eq!(app.settings.small_profile(), Profile::Home);
        app.handle(Event::Release(145.));
        app.update(update(Route::Vpn));
        assert_eq!(app.settings.small_profile(), Profile::Vpn);
        assert_eq!(app.settings.small_apps, ["mail", "VPN client"]);
        assert_eq!(app.settings.small_rows, 8);
        assert_eq!(app.small_size(), (290., 154.));
        app.show_small(false);
        app.show_small(true);
        assert_eq!(app.small_size(), (290., 264.));
        app.update(update(Route::Mobile));
        assert_eq!(app.settings.small_profile(), Profile::Hotspot);
        app.update(update(Route::WiFi));
        assert_eq!(app.settings.small_profile(), Profile::Hotspot);
        app.settings.profiles.assign(123, Some(Profile::Home));
        app.profile_watch.use_test_network(123);
        app.update(update(Route::WiFi));
        assert_eq!(app.settings.small_profile(), Profile::Home);
        assert_eq!(app.settings.small_apps, ["home"]);
        assert_eq!(app.settings.small_rows, 3);
        assert_eq!(app.small_size(), (290., 264.));
        app.render(290, 264, 1., true);
        assert_eq!(app.handle(Event::Click(145., 259.)), Response::ResizeSmall);
        assert_eq!(app.handle(Event::PointerMoved(145., 193.)), Response::ResizeSmall);
        app.handle(Event::Release(145.));
        assert_eq!(app.small_size(), (290., 198.));
        let mut restored = Settings::read(&app.settings.write());
        assert_eq!(restored.small_rows, 5);
        restored.select_profile(Profile::Vpn);
        assert_eq!(restored.small_rows, 8);
        assert_eq!(restored.small_apps, ["mail", "VPN client"]);
    }

    #[test]
    fn small_profile_choice_restores_each_list_and_remote_fallback_excludes_local_names() {
        use crate::settings::Profile;
        let path = std::env::temp_dir().join(format!("bytewatch-profiles-{}", std::process::id()));
        let folder = Folder(Some(path.clone()));
        let mut app = app_on(Host { folder: folder.clone(), ..Host::default() }, &["browser"]);
        app.settings.small_apps = vec!["home-only".into()];
        app.settings.fleet_favorites.push("local-only".into());
        app.show_settings();
        assert_eq!(press(&mut app, Action::SmallProfile(Profile::Work)), Response::SettingsChanged);
        assert!(app.settings.small_apps.is_empty());
        app.settings.small_apps.push("work-only".into());
        assert_eq!(press(&mut app, Action::SmallProfile(Profile::Home)), Response::SettingsChanged);
        assert_eq!(app.settings.small_apps, ["home-only"]);
        let mut remote = app_on(Host { folder, remote: Some("host".into()), ..Host::default() }, &[]);
        assert!(remote.settings.fleet_favorites.is_empty());
        assert!(remote.settings.small_apps.is_empty());
        remote.settings.select_profile(Profile::Work);
        assert!(remote.settings.small_apps.is_empty());
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn small_window_gear_selects_apps_in_order_and_returns_to_the_same_window() {
        fn toggle(app: &mut App, index: usize) {
            if app.is_small() {
                app.render(290, 154, 1., true);
            } else {
                app.render(860, 640, 1., true);
            }
            let row = app.page().unwrap().area_of(Action::SmallApp(index)).unwrap();
            let scroll = app.page.as_ref().unwrap().scroll;
            click(app, Rect { y: row.y - scroll, ..row });
        }
        let mut app = app(&["browser", "mail", "terminal"]);
        app.show_small(true);
        app.render(290, 154, 1., true);
        assert_eq!(click(&mut app, small::settings_button()), Response::Redraw);
        assert!(app.is_small() && app.small_options() && app.settings.small_window);
        assert_eq!(app.small_size(), (290., 154.));
        app.handle(Event::Scroll(100.));
        toggle(&mut app, 2);
        measure(&mut app, "another", 100);
        app.handle(Event::Scroll(-100.));
        toggle(&mut app, 0);
        assert_eq!(app.settings.small_apps, ["terminal", "browser"]);
        assert!(app.settings.small_custom);
        assert_eq!(app.settings.small_rows, 3);
        click(&mut app, small::mode(false));
        assert!(!app.settings.small_custom);
        click(&mut app, small::mode(true));
        assert_eq!(click(&mut app, small::confirm()), Response::Redraw);
        assert!(app.is_small() && app.page.is_none());
        assert_eq!(app.small_size(), (290., 154.));
        app.render(290, 154, 1., false);
        app.show_settings();
        assert_eq!(press(&mut app, Action::SmallOptions), Response::Redraw);
        assert!(!app.is_small() && app.small_options());
        toggle(&mut app, 0);
        assert_eq!(app.settings.small_apps, ["browser"]);
        toggle(&mut app, 1);
        assert!(app.settings.small_apps.is_empty() && !app.settings.small_custom);
        assert_eq!(key(&mut app, Key::Escape), Response::Redraw);
        assert!(!app.is_small());
        assert!(app.page.as_ref().unwrap().report.is_none());
    }

    #[test]
    fn app_picker_does_not_resize_an_eleven_row_window_or_show_window_controls() {
        let mut app = app(&["a", "b"]);
        app.settings.small_rows = 11;
        app.show_small(true);
        app.render(580, 660, 2., true);
        assert_eq!(click(&mut app, small::settings_button()), Response::Redraw);
        app.render(580, 660, 2., true);
        assert_eq!(app.small_size(), (290., 330.));
        assert_eq!(app.page().unwrap().actions(), [Action::SmallApp(0), Action::SmallApp(1)]);
        assert!(app.is_small() && app.links.is_empty());
        assert_eq!(key(&mut app, Key::Enter), Response::Redraw);
        assert!(app.is_small() && app.page.is_none());
        assert_eq!(app.small_size(), (290., 330.));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn edge_controls_keep_the_picker_and_resize_grip_available() {
        let mut app = app(&["a", "b"]);
        app.show_settings();
        assert_eq!(press(&mut app, Action::SmallAutoHide(true)), Response::SettingsChanged);
        for opacity in crate::settings::SMALL_OPACITIES {
            assert_eq!(press(&mut app, Action::SmallOpacity(opacity)), Response::SettingsChanged);
            assert_eq!(app.small_presentation().1, f64::from(opacity) / 100.);
        }
        assert!(!app.small_auto_hide());
        app.show_small(true);
        assert!(app.small_auto_hide());
        let size = app.small_size();
        app.render(size.0 as usize, size.1 as usize, 1., false);
        let pixels = app.edge_handle(144, 64, 2., true);
        assert_eq!(pixels.len(), 144 * 64);
        assert!(pixels.iter().any(|pixel| *pixel != pixels[0]));
        assert_eq!(app.small_size(), size);
        app.small_drag = Some((5., 3));
        assert!(!app.small_auto_hide());
        app.small_drag = None;
        app.act(Action::SmallOptions);
        assert!(!app.small_auto_hide());
        app.show_small(true);
        assert!(app.small_auto_hide());
        app.act(Action::SmallAutoHide(false));
        assert!(!app.small_auto_hide());
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn compact_hover_is_temporary_and_leaves_the_picker_and_grip_alone() {
        let mut app = app(&["a", "b", "c", "d"]);
        app.show_small(true);
        let saved = app.small_size();
        assert_eq!(app.small_hover_height(65.), None);
        app.act(Action::SmallHover(true));
        assert_eq!(app.small_hover_height(65.), Some(small::height(6)));
        assert_eq!(app.small_hover_height(15.), None);
        assert_eq!(app.small_hover_height(saved.1 - 5.), None);
        assert_eq!(app.small_size(), saved);
        app.small_drag = Some((5., 3));
        assert_eq!(app.small_hover_height(65.), None);
        app.small_drag = None;
        app.act(Action::SmallOptions);
        assert_eq!(app.small_hover_height(65.), None);
        assert_eq!(app.small_size(), saved);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn compact_grip_tracks_visible_rows_without_saving_hover_on_a_tiny_move() {
        let mut app = app(&["a", "b", "c", "d"]);
        app.show_small(true);
        app.act(Action::SmallHover(true));
        let expanded = app.small_hover_height(65.).expect("hover expands to six rows");
        let grip = expanded - 5.;
        app.render(290, expanded as usize, 1., false);
        assert_eq!(app.handle(Event::Click(145., grip)), Response::ResizeSmall);
        assert_eq!(app.handle(Event::PointerMoved(145., grip + 1.)), Response::Redraw);
        app.handle(Event::Release(145.));
        assert_eq!(Settings::read(&app.settings.write()).small_rows, 3);

        app.render(290, expanded as usize, 1., false);
        app.handle(Event::Click(145., grip));
        let original = small::height(3) - 5.;
        assert_eq!(app.handle(Event::PointerMoved(145., original)), Response::ResizeSmall);
        assert_eq!(app.small_size(), (290., 154.));
        // Another event can arrive before the next redraw.
        assert_eq!(app.handle(Event::PointerMoved(145., original + 1.)), Response::Redraw);
        assert_eq!(app.handle(Event::PointerMoved(145., original + small::ROW)), Response::ResizeSmall);
        app.handle(Event::Release(145.));
        assert_eq!(Settings::read(&app.settings.write()).small_rows, 4);
    }

    #[test]
    fn the_small_window_can_be_moved_and_left() {
        let mut app = app(&["a", "b", "c", "d"]);
        let button = app.layout().small_window_button();
        assert_eq!(click(&mut app, button), Response::SettingsChanged);
        assert!(app.is_small());
        let (width, height) = app.small_size();
        for (scale, dark) in [(1.0, true), (2.0, false)] {
            app.render((width * scale) as usize, (height * scale) as usize, scale, dark);
        }
        assert_eq!(app.handle(Event::Click(100.0, 60.0)), Response::MoveWindow);
        assert_eq!(app.handle(Event::Text('x')), Response::Nothing);
        assert_eq!(click(&mut app, small::expand_button()), Response::SettingsChanged);
        assert!(!app.is_small());
        app.handle(Event::Key(Key::Space));
        app.show_small(true);
        assert!(app.frozen.is_none());
        app.show_settings();
        assert!(!app.is_small() && app.page.is_some());
        app.show_small(true);
        app.show_about();
        assert!(!app.is_small() && app.about);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn free_space_in_the_title_bar_moves_the_window() {
        let mut app = app(&["a"]);
        let free = Event::Click(300.0, 20.0);
        assert_eq!(app.handle(free), Response::MoveWindow);
        let (tab, search) = (app.layout().tab(1), app.layout().search);
        assert_eq!(click(&mut app, tab), Response::Redraw);
        assert_eq!(app.view, View::Quality);
        assert_eq!(click(&mut app, search), Response::Redraw);
        assert_eq!((app.handle(free), app.searching), (Response::MoveWindow, false));
        app.show_settings();
        assert_eq!(app.handle(free), Response::MoveWindow);
        let done = app.layout().done_button(app.button_width(ENGLISH.done));
        click(&mut app, done);
        assert!(app.page.is_none());
    }

    #[test]
    fn unnamed_sites_are_looked_up_when_wanted() {
        let host = Host { site_name: |_| Some("dns.example".into()), ..Host::default() };
        let mut app = app_on(host, &["a"]);
        app.select(Some("a".into()));
        app.render(860, 640, 1.0, true);
        let offered = |app: &App| app.links.iter().any(|(_, link)| *link == Link::Settings);
        assert!(offered(&app));
        app.settings.site_names = true;
        app.apply_settings();
        app.render(860, 640, 1.0, true);
        assert!(!offered(&app));
        let named = |app: &App| {
            app.live.apps[&"a".into()].connections.values().any(|connection| connection.site.is_some())
        };
        for _ in 0..1000 {
            app.update(Update { reading: Reading::default(), seconds: 1.0, notice: None });
            if named(&app) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(named(&app));
    }

    #[test]
    fn the_maker_of_a_program_is_shown() {
        let origin = |path: &str| {
            Some(if path.ends_with("good") { Origin::Signed("Good Ltd".into()) } else { Origin::Unsigned })
        };
        let mut app = app_on(Host { origins: Source { stamp: |_| None, origin }, ..Host::default() }, &[]);
        let owner = |name: &str| Owner { path: format!("/bin/{name}"), ..name.into() };
        for _ in 0..1000 {
            let apps =
                ["good", "bad"].map(|name| Usage { owner: Arc::new(owner(name)), ..usage(name, 9, 9) });
            let reading = Reading { apps: apps.into(), ..Reading::default() };
            app.update(Update { reading, seconds: 1.0, notice: None });
            if app.origins.known().len() == 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let of = |name: &str| origin::of_app(&name.into(), &app.live.apps[&name.into()], app.origins.known());
        assert_eq!(of("good"), Some(Origin::Signed("Good Ltd".into())));
        assert_eq!(of("bad"), Some(Origin::Unsigned));
        for size in [(860, 640), (560, 460)] {
            app.select(Some("bad".into()));
            app.render(size.0, size.1, 1.0, true);
            app.select(None);
            app.render(size.0, size.1, 1.0, true);
        }
    }

    #[test]
    fn a_call_is_named_when_the_connection_is_slow() {
        let mut app = app(&[]);
        app.show_settings();
        press(&mut app, Action::AlertCalls(true));
        app.page = None;
        app.show(View::Quality);
        let mut feed = |seconds, sent, latency| {
            let mut messages = Vec::new();
            for _ in 0..seconds {
                let mut call = usage("Teams", 9_000, 9_000);
                call.quality = Quality::default();
                call.remote =
                    Some(Remote { address: [8, 8, 8, 8].into(), port: 3480, protocol: Protocol::Udp });
                let mut sync = usage("sync", 0, sent);
                sync.quality = Quality::new(latency, 0.0, 0, sync.traffic);
                let reading = Reading { total: sync.traffic, apps: vec![call, sync], ..Reading::default() };
                messages.extend(app.update(Update { reading, seconds: 1.0, notice: None }));
            }
            (messages, app.finding_lines().join(" "))
        };
        assert_eq!(feed(10, 1_000, 0.02), (vec![], "Nothing disturbs your call in Teams".into()));
        let (messages, text) = feed(20, 900_000, 0.4);
        let start = "Your call in Teams may stutter. sync fills your upload.";
        assert!(text.starts_with(start) && messages.len() == 1 && messages[0].starts_with(start), "{text}");
        app.show(View::Traffic);
        let card = alert_link(&mut app, false);
        click(&mut app, card);
        assert!(app.view == View::Quality && app.alerts.is_empty());
    }

    #[test]
    fn connections_without_encryption_are_found() {
        let mut app = app(&["a"]);
        let mut plain = usage("b", 1, 1);
        plain.remote = Some(Remote { address: [8, 8, 8, 8].into(), port: 80, protocol: Protocol::Tcp });
        let reading = Reading { apps: vec![plain], ..Reading::default() };
        app.update(Update { reading, seconds: 1.0, notice: None });
        app.app_query = ENGLISH.not_encrypted.to_owned();
        let rows = found_apps(&app.live, &app.search(), (SortBy::Name, false), &app.open);
        assert_eq!(rows.iter().map(Row::name).collect::<Vec<_>>(), ["b"]);
    }

    #[test]
    fn renders_at_any_size_and_pointer_position() {
        let mut app = app(&["a", "b"]);
        for (w, h, scale) in [(1, 1, 1.0), (560, 440, 1.0), (1720, 1280, 2.0), (300, 2000, 1.5)] {
            for x in [0.0, 100.0, 400.0, 839.0] {
                app.handle(Event::PointerMoved(x, 150.0));
                assert_eq!(app.render(w, h, scale, false).len(), w * h);
            }
        }
    }
}
