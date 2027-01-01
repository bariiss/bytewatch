//! The settings.
//!
//! `Page::new` places every control once. Drawing and clicking both use the
//! result, so what is seen is what can be clicked.

mod health;
pub(super) mod history;
mod insights;
mod inspector;
pub(super) mod monitors;
pub(super) mod processes;
mod timeline;
pub(super) mod transfer;
mod travel;

use super::layout::Layout;
use super::view::{Frame, bold};
use crate::geo::Country;
use crate::gfx::{Align, Canvas, Rect};
use crate::i18n::{Language, Texts, fill};
use crate::quota::{Date, Limit, Meter, Moment, Renewal};
use crate::settings::{Appearance, HEAVY_USE, INTERVALS, SPANS, Settings, TEXT_SIZES};
use crate::units::Format;

/// What a click on a control does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Jump(f32),
    ListLanguages,
    Language(Option<Language>),
    Appearance(Appearance),
    TextSize(u32),
    OpenAtLogin(bool),
    NewVersions(bool),
    AutoUpdate(bool),
    KeepRunning(bool),
    StartInBackground(bool),
    MenuBarSpeeds(bool),
    MenuBarChart(bool),
    Insights,
    SaveFilter,
    UseFilter(usize),
    ForgetFilter(usize),
    PanelPins(bool),
    FlowMotion(bool),
    MapBuffer(bool),
    SmartAlerts(bool),
    MenuLatency(bool),
    MenuQuality(bool),
    MenuVpn(bool),
    OpenQuality,
    PanelTraffic(bool),
    PanelQuality(bool),
    MovePanel(crate::settings::Section, bool),
    PanelVpn(bool),
    PanelLimit(bool),
    PanelRevealIp(bool),
    PanelToday(bool),
    PanelApps(bool),
    PanelIp(bool),
    SmallProfile(crate::settings::Profile),
    AutoProfile(bool),
    NetworkProfile(u64, Option<crate::settings::Profile>),
    SmallSnap(bool),
    SmallAutoHide(bool),
    SmallHover(bool),
    SmallOpacity(u32),
    Interval(u32),
    BatterySaver(bool),
    Span(u32),
    Travel,
    TravelDays(u8),
    TravelHour(Date, u32),
    TravelMinute(u32),
    TravelApp(Option<usize>),
    TravelPage(usize),
    TravelClear,
    TravelRefresh,
    TravelReplay,
    HistoryDays(u8),
    ReportDays(u8),
    HistoryHour(Date, u32),
    HistoryBack,
    HistoryRefresh,
    HistoryAll,
    HistoryApp(usize),
    HistoryUploads(bool),
    HistoryPage(usize),
    HistoryCsv,
    HistoryJson,
    SaveHistoryCsv,
    SaveHistoryJson,
    ActiveOnly(bool),
    Behavior(bool),
    Events,
    History,
    SmallOptions,
    SmallCustom(bool),
    SmallSplitRates,
    SmallPinSelected(bool),
    SmallPing(bool),
    SmallRatesOnly(bool),
    SmallApp(usize),
    PublicIp,
    Health,
    CopyHealth,
    AutoIp(bool),
    CheckIp,
    TestConnection,
    TestSpeed,
    CancelSpeed,
    CopyIp(std::net::IpAddr),
    Fleet,
    FleetConnect,
    FleetSave,
    FleetUse(usize),
    FleetForget(usize),
    FleetDisconnect(usize),
    Workloads,
    WorkloadsStart(crate::workloads::Group),
    Processes,
    Inspect(Option<crate::model::Remote>),
    PauseProcesses,
    ClearEvents,
    EventType(Option<super::events::Category>),
    EventPeriod(super::timeline::Period),
    EventApp(u64),
    EventMinute(u64),
    Privacy(bool),
    KeepEvents(bool),
    MonitorOutages(bool),
    Bits(bool),
    SiteNames(bool),
    UseLimit(bool),
    Edit(Amount),
    Renewal(Renewal),
    MeteredOnly(bool),
    AlertNewApps(bool),
    QuietCalls(bool),
    QuietNights(bool),
    Unmute(usize),
    AlertLongUploads(bool),
    AlertHeavyUse(Option<u64>),
    /// None opens the editor from the app menu, Some from the active rules list.
    Transfer(Option<usize>),
    TransferDirection(Option<crate::alerts::Direction>),
    /// By the place in the list.
    RemoveAppLimit(usize),
    AlertNewPorts(bool),
    AlertCalls(bool),
    AlertNewCountries(bool),
    /// By the place in the list.
    RemoveVpnApp(usize),
    AnswerAssistants(bool),
    ShowSteps,
    ResetTotals,
    RestoreDefaults,
}

/// Amounts of data that can be typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Amount {
    Limit,
    Used,
    /// Daily limit of an app, by the place in the list.
    App(usize),
    Transfer,
    TransferMinutes,
}

/// Everything the page shows.
pub struct State<'a> {
    pub profile_network: Result<u64, &'static str>,
    pub query: &'a str,
    pub settings: &'a Settings,
    pub texts: &'static Texts,
    pub units: Format,
    /// Languages that can be drawn here.
    pub languages: &'a [Language],
    pub system_language: Language,
    pub listing_languages: bool,
    pub editing: Option<(Amount, &'a str)>,
    /// `None` when the system does not support it.
    pub open_at_login: Option<bool>,
    pub can_auto_update: bool,
    pub has_status_item: bool,
    pub status_item_has_text: bool,
    pub meter: Option<&'a Meter>,
    pub now: Moment,
    /// The system does not let us tell the user about alerts.
    pub notifications_off: bool,
    /// The window shows another computer, so what belongs to this one is missing.
    pub is_remote: bool,
}

enum Shape {
    Shortcut(String),
    Proportion(f32, bool),
    HistoryCell(Option<f32>),
    HistoryChart(Vec<Option<u64>>),
    HealthScore(Option<u8>, bool),
    EventDot(super::events::Category),
    Card,
    Line,
    Title(String),
    Label(String),
    Help(String),
    /// Behind the segments of a choice.
    Track,
    Segment(String, bool),
    Toggle(bool),
    Button(String),
    SmallApp(String, String, Option<usize>, Option<(usize, usize)>),
    Primary(String),
    Address(String, f32),
    Provider(Option<Country>, String),
    Field(String, bool),
    Language(Option<Country>, String, bool),
    /// Opens and closes the list of languages.
    Picker(Option<Country>, String, bool),
}

struct Part {
    area: Rect,
    shape: Shape,
    action: Option<Action>,
}

pub struct Page {
    parts: Vec<Part>,
    /// Of everything, including what does not fit into the window.
    pub height: f32,
}

const CONTROL: f32 = 28.0;
const PADDING: f32 = 16.0;
const TEXT: f32 = 13.0;
const SMALL: f32 = 11.5;
const FLAG: (f32, f32) = (22.0, 14.0);

impl Page {
    pub fn report(app: &super::App, report: Action) -> Self {
        let (canvas, layout) = (&app.canvas, app.layout());
        let width = if report == Action::SmallOptions && app.is_small() {
            layout.width - 16.
        } else {
            (layout.width - 40.).min(640.)
        };
        let left = (layout.width - width) / 2.;
        let mut page = Builder { canvas, left, width, y: layout.page().y, card: 0, parts: Vec::new() };
        if report == Action::SmallOptions {
            page.small_options(app);
            return Self { height: page.y + 2. - layout.page().y, parts: page.parts };
        } else if matches!(report, Action::Transfer(_)) {
            page.transfer_editor(app);
        } else if report == Action::PublicIp {
            page.ip_report(app);
        } else if report == Action::Insights {
            page.insight_report(app);
        } else if report == Action::Health {
            page.health_report(app);
        } else if report == Action::Fleet {
            page.fleet_report(app);
        } else if report == Action::Workloads {
            page.workloads_report(app);
        } else if report == Action::Processes {
            page.process_report(app);
        } else if let Action::Inspect(remote) = report {
            page.inspector(app, remote);
        } else if report == Action::Travel {
            page.travel_report(app);
        } else if report == Action::History {
            page.history_report(app);
        } else {
            page.timeline_report(app);
        }
        Self { height: page.y + 16. - layout.page().y, parts: page.parts }
    }

    pub fn new(canvas: &Canvas, layout: &Layout, state: &State<'_>) -> Self {
        let (settings, texts) = (state.settings, state.texts);
        let sidebar = (layout.width * 0.224).clamp(136., 184.);
        let gap = 16.;
        let width = (layout.width - sidebar - gap - 40.).min(640.);
        let nav_x = (layout.width - width - gap - sidebar) / 2.;
        let left = nav_x + sidebar + gap;
        let mut page = Builder { canvas, left, width, y: layout.page().y, card: 0, parts: Vec::new() };

        let mut reports = vec![(texts.events, Action::Events)];
        if !state.is_remote {
            reports.push((texts.history, Action::History));
            if !settings.privacy {
                reports.push((texts.travel, Action::Travel));
            }
            reports.push((texts.my_ip, Action::PublicIp));
            if !settings.privacy {
                reports.push((texts.insights, Action::Insights));
                reports.push((texts.health, Action::Health));
            }
        }
        reports.push((texts.pick_apps, Action::SmallOptions));
        page.open_card(texts.general);
        page.languages(state);
        if !state.is_remote {
            let on = settings.check_ip_on_change;
            page.toggle(texts.ip_auto, Some(texts.ip_auto_help), on, Action::AutoIp(!on));
        }
        page.toggle(
            texts.privacy,
            Some(texts.privacy_help),
            settings.privacy,
            Action::Privacy(!settings.privacy),
        );
        page.choice(
            texts.appearance,
            None,
            Appearance::ALL,
            settings.appearance,
            Action::Appearance,
            |choice| {
                match choice {
                    Appearance::System => texts.system,
                    Appearance::Light => texts.light,
                    Appearance::Dark => texts.dark,
                }
                .to_owned()
            },
        );
        page.choice(texts.text_size, None, TEXT_SIZES, settings.text_size, Action::TextSize, |size| {
            let names = [texts.normal, texts.large, texts.larger];
            TEXT_SIZES
                .iter()
                .zip(names)
                .find(|(other, _)| **other == size)
                .map_or_default(|(_, name)| name)
                .into()
        });
        if let Some(on) = state.open_at_login {
            page.toggle(texts.open_at_login, None, on, Action::OpenAtLogin(!on));
        }
        if state.has_status_item && !state.is_remote {
            let on = settings.start_in_background;
            page.toggle(
                texts.start_in_background,
                Some(texts.start_background_help),
                on,
                Action::StartInBackground(!on),
            );
        }
        if state.has_status_item {
            let choices = [true, false];
            page.choice(
                texts.when_window_closes,
                None,
                choices,
                settings.keep_running,
                Action::KeepRunning,
                |keep| if keep { texts.keep_running } else { texts.quit_app }.to_owned(),
            );
        }
        if !state.is_remote {
            let (on, help) = (settings.new_versions, Some(texts.new_versions_help));
            page.toggle(texts.new_versions, help, on, Action::NewVersions(!on));
            if on && state.can_auto_update {
                let auto = settings.auto_update;
                page.toggle(texts.auto_update, Some(texts.auto_update_help), auto, Action::AutoUpdate(!auto));
            }
        }
        if state.has_status_item && state.status_item_has_text {
            let on = settings.menu_bar_speeds;
            page.toggle(texts.menu_bar_speeds, None, on, Action::MenuBarSpeeds(!on));
            if cfg!(target_os = "macos") {
                let on = settings.menu_bar_chart;
                page.toggle(texts.menu_bar_chart, None, on, Action::MenuBarChart(!on));
                page.toggle(
                    texts.latency,
                    None,
                    settings.menu_latency,
                    Action::MenuLatency(!settings.menu_latency),
                );
                page.toggle(
                    texts.quality,
                    Some(texts.help_quality),
                    settings.menu_quality,
                    Action::MenuQuality(!settings.menu_quality),
                );
                page.toggle(
                    texts.vpn,
                    Some(texts.traffic),
                    settings.menu_vpn,
                    Action::MenuVpn(!settings.menu_vpn),
                );
                page.close_card();
                page.open_card(texts.quick_panel);
                page.panel_sections(state);
            }
        }
        page.close_card();
        page.open_card(texts.small_window);
        let on = settings.small_rates_only;
        page.toggle(texts.small_rates_only, None, on, Action::SmallRatesOnly(!on));
        if !state.is_remote {
            let on = settings.profiles.automatic;
            page.toggle(texts.auto_profile, Some(texts.auto_profile_help), on, Action::AutoProfile(!on));
        }
        use crate::settings::Profile;
        let profile_name = |profile| match profile {
            Profile::Home => texts.profile_home,
            Profile::Work => texts.profile_work,
            Profile::Vpn => texts.vpn,
            Profile::Hotspot => texts.profile_hotspot,
        };
        if !state.is_remote && settings.profiles.automatic {
            // Reserve the same space while the local lookup is running.
            let area = page.row(texts.profile_network, Some(texts.profile_network_help), page.width);
            match state.profile_network {
                Ok(id) => {
                    let choices = [
                        None,
                        Some(Profile::Home),
                        Some(Profile::Work),
                        Some(Profile::Vpn),
                        Some(Profile::Hotspot),
                    ];
                    let names = choices.map(|p| p.map_or(texts.off, profile_name).to_owned());
                    let widths = page.segment_widths(&names);
                    page.segments(
                        area,
                        choices,
                        settings.profiles.assigned(id),
                        |p| Action::NetworkProfile(id, p),
                        names,
                        widths,
                    );
                }
                Err(status) => page.add(area, Shape::Help(status.to_owned()), None),
            }
        }
        page.choice(
            texts.small_profile,
            None,
            Profile::ALL,
            settings.small_profile(),
            Action::SmallProfile,
            |profile| profile_name(profile).into(),
        );
        let on = settings.small_pin_selected;
        page.toggle(texts.small_pin_selected, Some(texts.pick_apps), on, Action::SmallPinSelected(!on));
        if !state.is_remote {
            let on = settings.small_ping;
            let help = format!("{} → {}", texts.my_ip, texts.test_connection);
            page.toggle(texts.small_ping, Some(&help), on, Action::SmallPing(!on));
        }
        if cfg!(target_os = "macos") {
            let on = settings.small_snap;
            page.toggle(texts.small_snap, None, on, Action::SmallSnap(!on));
            let on = settings.small_auto_hide;
            page.toggle(
                texts.small_auto_hide,
                Some(texts.small_auto_hide_help),
                on,
                Action::SmallAutoHide(!on),
            );
            let on = settings.small_hover;
            page.toggle(texts.small_hover, None, on, Action::SmallHover(!on));
            page.choice(
                texts.small_opacity,
                None,
                crate::settings::SMALL_OPACITIES,
                settings.small_opacity,
                Action::SmallOpacity,
                |opacity| format!("{}%", state.units.number(&opacity.to_string())),
            );
        }
        page.close_card();

        page.open_card(texts.measurement);
        page.row(texts.coverage, Some(texts.coverage_help), 0.);
        if !state.is_remote {
            let help = Some(texts.update_every_help);
            page.choice(texts.update_every, help, INTERVALS, settings.interval, Action::Interval, |every| {
                let seconds = (f64::from(every) / 1000.0).to_string();
                fill(texts.seconds, &[&state.units.number(&seconds)])
            });
            page.toggle(
                texts.battery_interval,
                None,
                settings.battery_saver,
                Action::BatterySaver(!settings.battery_saver),
            );
        }
        page.choice(texts.chart_shows, None, SPANS, settings.span, Action::Span, |minutes| {
            fill(texts.minutes, &[&minutes.to_string()])
        });
        page.toggle(texts.active_only, None, settings.active_only, Action::ActiveOnly(!settings.active_only));
        if !state.is_remote {
            page.choice(
                texts.history_days,
                Some(texts.history_help),
                [0, 1, 7, 30],
                settings.history_days,
                Action::HistoryDays,
                |days| {
                    if days == 0 { texts.off.to_owned() } else { days.to_string() }
                },
            );
        }
        page.choice(texts.speed_unit, None, [false, true], settings.bits, Action::Bits, |bits| {
            // The unit alone, as it appears next to a speed.
            let example = Format { bits, ..state.units }.rate(5e6);
            example.split_once(' ').map_or_default(|(_, unit)| unit).to_owned()
        });
        let on = settings.site_names;
        page.toggle(texts.site_names, Some(texts.site_names_help), on, Action::SiteNames(!on));
        page.close_card();

        if !state.is_remote {
            page.this_computer(state);
        }
        page.buttons(&[
            (texts.reset_totals, Action::ResetTotals),
            (texts.restore_defaults, Action::RestoreDefaults),
        ]);
        // Anchor the fixed sidebar to the rendered section titles. Expanding
        // the language picker or data limit moves the targets automatically.
        let top = layout.page().y;
        let sections: Vec<_> = page
            .parts
            .iter()
            .filter_map(|part| {
                if let Shape::Title(title) = &part.shape {
                    Some((title.clone(), Action::Jump(part.area.y - 8. - top)))
                } else {
                    None
                }
            })
            .collect();
        if !state.query.trim().is_empty() {
            page.results(state, top, &reports);
        }
        let step = ((layout.page().h - 24.) / (sections.len() + reports.len()) as f32).clamp(24., 36.);
        let mut y = top + 4.;
        for (label, action) in
            sections.into_iter().chain(reports.into_iter().map(|(name, action)| (name.to_owned(), action)))
        {
            if action == Action::Events {
                y += 18.;
            }
            let area = Rect::new(nav_x, y, sidebar, step - 2.);
            page.add(area, Shape::Shortcut(label), Some(action));
            y += step;
        }
        Self { height: page.y + 16.0 - layout.page().y, parts: page.parts }
    }

    pub fn first_result(&self) -> Option<Action> {
        self.parts.iter().find(|p| p.action.is_some() && !matches!(p.shape, Shape::Shortcut(_)))?.action
    }

    /// What is at a point, which must be inside the visible part of the page.
    pub fn action_at(&self, at: (f32, f32), scroll: f32) -> Option<Action> {
        self.hit(at, scroll).map(|(action, _)| action)
    }

    pub(super) fn hit(&self, at: (f32, f32), scroll: f32) -> Option<(Action, Rect)> {
        self.parts.iter().rev().find_map(|part| {
            let mut r = part.area;
            if !matches!(part.shape, Shape::Shortcut(_)) {
                r.y -= scroll;
            }
            r.contains(at).then_some((part.action?, r))
        })
    }

    #[cfg(test)]
    pub fn shows_change(&self) -> bool {
        self.parts
            .iter()
            .any(|part| matches!(&part.shape, Shape::Help(text) if text == crate::i18n::ENGLISH.ip_changed))
    }

    #[cfg(test)]
    pub fn area_of(&self, action: Action) -> Option<Rect> {
        self.parts.iter().find(|part| part.action == Some(action)).map(|part| part.area)
    }

    /// Actions of all controls.
    #[cfg(test)]
    pub fn actions(&self) -> Vec<Action> {
        self.parts.iter().filter_map(|part| part.action).collect()
    }
}

struct Builder<'a> {
    canvas: &'a Canvas,
    left: f32,
    width: f32,
    y: f32,
    /// Index of the open card, whose height is not known yet.
    card: usize,
    parts: Vec<Part>,
}

impl Builder<'_> {
    fn panel_sections(&mut self, state: &State<'_>) {
        use crate::settings::Section::*;
        let (s, t) = (state.settings, state.texts);
        let sections = s.panel_order.sections();
        for (index, &section) in sections.iter().enumerate() {
            let (label, on, action) = match section {
                Traffic => (t.traffic, s.panel_traffic, Action::PanelTraffic(!s.panel_traffic)),
                Quality => (t.quality, s.panel_quality, Action::PanelQuality(!s.panel_quality)),
                Vpn => (t.vpn, s.panel_vpn, Action::PanelVpn(!s.panel_vpn)),
                Today => (t.panel_today, s.panel_today, Action::PanelToday(!s.panel_today)),
                Apps => (t.show_apps, s.panel_apps, Action::PanelApps(!s.panel_apps)),
                Limit => (t.data_limit, s.panel_limit, Action::PanelLimit(!s.panel_limit)),
                Ip => (t.my_ip, s.panel_ip, Action::PanelIp(!s.panel_ip)),
            };
            let area = self.row(label, None, 118.);
            for (x, down, arrow) in [(0., false, "↑"), (36., true, "↓")] {
                if (down && index + 1 < sections.len()) || (!down && index > 0) {
                    let button = Rect::new(area.x + x, area.y, 32., area.h);
                    self.add(button, Shape::Button(arrow.to_owned()), Some(Action::MovePanel(section, down)));
                }
            }
            self.add(Rect::new(area.right() - 42., area.y + 2., 42., 24.), Shape::Toggle(on), Some(action));
        }
        if s.panel_apps {
            self.toggle(t.panel_pins, None, s.panel_pins, Action::PanelPins(!s.panel_pins));
        }
        self.toggle(t.panel_reveal_ip, None, s.panel_reveal_ip, Action::PanelRevealIp(!s.panel_reveal_ip));
    }

    fn small_options(&mut self, app: &super::App) {
        let Some(open) = &app.page else { return };
        let selected = &app.settings.small_apps;
        // Fit complete rows at the resting position, including the shortest
        // window. Leave space for rounded bottom corners.
        let space = (app.layout().page().h - 2.).max(30.);
        let row_height = (space / (space / 30.).floor()).floor().min(38.);
        let query = super::search::fold(&open.picker.query);
        let mut choices = Vec::new();
        for (index, name) in open.small_choices.iter().enumerate() {
            if !query.is_empty() {
                let label = if name == crate::model::UNATTRIBUTED { app.texts().unattributed } else { name };
                let label = super::search::fold(label);
                if !query.split_whitespace().all(|word| label.contains(word)) {
                    continue;
                }
            }
            choices.push((index, name, selected.iter().position(|app| app == name)));
        }
        if choices.is_empty() {
            let message = if open.small_choices.is_empty() {
                app.texts().no_traffic_yet.to_owned()
            } else {
                fill(app.texts().nothing_matches, &[open.picker.query.trim()])
            };
            let text = self.canvas.elide(&message, TEXT, self.width - 12.);
            self.add(
                Rect::new(self.left + 6., self.y, self.width - 12., row_height),
                Shape::Help(text),
                None,
            );
            self.y += row_height;
        }
        // Keep selected rows together in display order and retain stable action indices.
        choices.sort_by_key(|(_, _, order)| order.unwrap_or(usize::MAX));
        for (index, name, order) in choices {
            let path = app.live.apps.get(&name.as_str().into()).map_or("", |app| app.path());
            let area = Rect::new(self.left, self.y, self.width, row_height);
            let enabled = order.is_some() || selected.len() < usize::from(crate::settings::MAX_SMALL_ROWS);
            self.add(
                area,
                Shape::SmallApp(name.clone(), path.to_owned(), order, open.picker.drag),
                enabled.then_some(Action::SmallApp(index)),
            );
            self.y += area.h;
        }
    }

    fn ip_report(&mut self, app: &super::App) {
        use super::IpCheck;

        let texts = app.texts();
        if app.settings.privacy || app.is_remote() {
            self.open_card(texts.my_ip);
            self.row(texts.privacy_hidden, None, 0.);
            self.close_card();
            return;
        }
        let busy = app.ip.iter().any(|state| matches!(state, IpCheck::Waiting(_)));
        let idle = matches!(app.ip[0], IpCheck::Idle);
        self.open_card(texts.public_ip);
        let label = if busy {
            texts.checking
        } else if idle {
            texts.check_ip
        } else {
            texts.refresh_ip
        };
        let area = self.row("ipify.org", Some(texts.ip_help), self.canvas.text_width(label, 12.) + 32.);
        if busy {
            self.add(area, Shape::Button(label.into()), None);
        } else {
            self.add(area, Shape::Primary(label.into()), Some(Action::CheckIp));
        }
        if app.ip_is_stale() {
            self.row(texts.public_ip, Some(texts.ip_stale), 0.);
        }
        self.close_card();
        for ((protocol, state), previous) in
            ["IPv4", "IPv6"].into_iter().zip(&app.ip).zip(app.previous_public)
        {
            if app.ip_is_stale() {
                break;
            }
            let title = match state {
                IpCheck::Finished(_, at) => format!("{protocol}    ·    {}", super::timestamp(*at)),
                _ => protocol.into(),
            };
            self.open_card(&title);
            match state {
                IpCheck::Idle => {
                    self.row(texts.not_checked, None, 0.);
                }
                IpCheck::Waiting(_) => {
                    self.row(texts.checking, None, 0.);
                }
                IpCheck::Finished(None, _) => {
                    self.row(texts.ip_failed, None, 0.);
                }
                IpCheck::Finished(Some(info), _) => {
                    if previous.is_some_and(|address| address != info.public) {
                        self.row(protocol, Some(texts.ip_changed), 0.);
                    }
                    let x = self.left + PADDING;
                    let inner = self.width - 2. * PADDING;
                    let copy = self.canvas.text_width(texts.copy, 12.) + 28.;
                    let address = info.public.to_string();
                    let room = inner - copy - 14.;
                    let size = [22., 20., 18., 16., 14., 12.]
                        .into_iter()
                        .find(|size| self.canvas.text_width(&address, bold(*size)) <= room)
                        .unwrap_or(12.);
                    let area = Rect::new(x, self.y + 9., room, 34.);
                    self.add(area, Shape::Address(address, size), None);
                    let button = Rect::new(x + inner - copy, self.y + 12., copy, CONTROL);
                    self.add(button, Shape::Button(texts.copy.into()), Some(Action::CopyIp(info.public)));
                    self.y += 47.;
                    let place = crate::geo::place(info.public);
                    let mut details = Vec::new();
                    if let Some(country) = place.country {
                        details.push(country.name(app.language).to_owned());
                    }
                    if let Some(network) = place.network {
                        details.push(format!("AS{}", network.number));
                        details.push(network.name.to_owned());
                    }
                    if !details.is_empty() {
                        let area = Rect::new(x, self.y, inner, 20.);
                        self.add(area, Shape::Provider(place.country, details.join("   ·   ")), None);
                        self.y += 28.;
                    }
                    let local = format!("{}    {}", texts.local_ip, info.local);
                    self.button(&local, None, texts.copy, Action::CopyIp(info.local));
                }
            }
            self.close_card();
        }
        self.network_report(app);
    }

    fn network_report(&mut self, app: &super::App) {
        use super::IpCheck;
        use crate::model::Route;

        let t = app.texts();
        self.open_card(t.test_connection);
        let title = match &app.diagnostics {
            IpCheck::Finished(_, at) => super::timestamp(*at),
            IpCheck::Waiting(_) => t.checking.to_owned(),
            IpCheck::Idle => t.not_checked.to_owned(),
        };
        if matches!(app.diagnostics, IpCheck::Waiting(_)) {
            self.row(&title, Some(t.test_connection_help), 0.);
        } else {
            self.button(&title, Some(t.test_connection_help), t.test_connection, Action::TestConnection);
        }
        if let IpCheck::Finished(result, _) = &app.diagnostics {
            let time = |seconds: Option<f64>| seconds.map(|s| app.units().time(s));
            let data = result.as_ref();
            let gateway = data.and_then(|d| d.gateway).map(|ip| ip.to_string());
            let latency = time(data.and_then(|d| d.latency));
            let loss = data.and_then(|d| d.loss).map(|v| format!("{v:.0}%"));
            let dns = time(data.and_then(|d| d.dns));
            self.row(t.gateway, Some(gateway.as_deref().unwrap_or(t.no_latency)), 0.);
            self.row(t.latency, Some(latency.as_deref().unwrap_or(t.no_latency)), 0.);
            self.row(t.packet_loss, Some(loss.as_deref().unwrap_or(t.no_latency)), 0.);
            self.row("DNS", Some(dns.as_deref().unwrap_or(t.no_latency)), 0.);
        }
        self.close_card();

        self.speed_report(app);

        self.open_card(t.local_network);
        if let IpCheck::Finished(Some(network), at) = &app.network {
            let gateway = network.gateway.map(|ip| ip.to_string());
            let servers = network.dns.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
            self.row(&super::timestamp(*at), Some(t.network_help), 0.);
            self.row(t.net_interface, Some(network.interface.as_deref().unwrap_or(t.no_latency)), 0.);
            self.row(t.gateway, Some(gateway.as_deref().unwrap_or(t.no_latency)), 0.);
            self.row("DNS", Some(if servers.is_empty() { t.no_latency } else { &servers }), 0.);
            let observed = |route| {
                if app.live.apps.values().any(|a| a.routes().contains(&route)) {
                    t.traffic
                } else {
                    t.no_latency
                }
            };
            self.row(t.vpn, Some(observed(Route::Vpn)), 0.);
            let signal = network.wifi_dbm.map(|dbm| format!("{dbm} dBm"));
            self.row(t.wifi, Some(signal.as_deref().unwrap_or_else(|| observed(Route::WiFi))), 0.);
        } else {
            self.row(
                if matches!(app.network, IpCheck::Waiting(_)) { t.checking } else { t.no_latency },
                None,
                0.,
            );
        }
        self.close_card();
    }

    fn speed_report(&mut self, app: &super::App) {
        let t = app.texts();
        self.open_card(t.test_speed);
        self.row("speed.cloudflare.com", Some(t.test_speed_help), 0.);
        if app.page.as_ref().is_some_and(|open| open.speed_test.is_some()) {
            self.button(t.checking, None, t.cancel, Action::CancelSpeed);
        } else {
            let at = app.speeds.latest.map(|(_, at)| super::timestamp(at));
            self.button(at.as_deref().unwrap_or(t.not_checked), None, t.test_speed, Action::TestSpeed);
            if let Some((speed, _)) = app.speeds.latest {
                let units = app.units();
                let time = |s: Option<f64>| s.map_or_else(|| t.no_latency.into(), |s| units.time(s));
                let rate = |r: Option<f64>| r.map_or_else(|| t.no_latency.into(), |r| units.rate(r));
                let rates = |s: super::Speed| format!("↓ {}    ↑ {}", rate(s.download), rate(s.upload));
                self.row(&rates(speed), None, 0.);
                if let Some((old, at)) = app.speeds.previous {
                    let label = format!("{}    ·    {}", t.speed_previous, super::timestamp(at));
                    self.row(&label, Some(&rates(old)), 0.);
                }
                let idle = format!("{}    ·    {} {}", time(speed.idle), t.varies_by, time(speed.jitter));
                self.row(t.speed_idle, Some(&idle), 0.);
                let loaded = format!("↓ {}    ↑ {}", time(speed.downloading), time(speed.uploading));
                self.row(t.speed_loaded, Some(&loaded), 0.);
            }
        }
        self.close_card();
    }

    fn add(&mut self, area: Rect, shape: Shape, action: Option<Action>) {
        self.parts.push(Part { area, shape, action });
    }

    fn results(&mut self, state: &State<'_>, top: f32, reports: &[(&str, Action)]) {
        use super::search::fold;
        let query = fold(state.query.trim());
        let matches = |s: &str| {
            let text = fold(s);
            query.split_whitespace().all(|word| text.contains(word))
        };
        let all = std::mem::take(&mut self.parts);
        self.y = top;
        let mut section = "";
        let mut found = Vec::new();
        for (index, part) in all.iter().enumerate() {
            match &part.shape {
                Shape::Title(title) => section = title,
                Shape::Label(label) => {
                    let mut words = format!("{section} {label}");
                    for extra in &all[index + 1..] {
                        match &extra.shape {
                            Shape::Title(_) | Shape::Line | Shape::Label(_) | Shape::Card => break,
                            Shape::Help(s) | Shape::Segment(s, _) | Shape::Picker(_, s, _) => {
                                words.push(' ');
                                words.push_str(s);
                            }
                            _ => {}
                        }
                    }
                    if matches(&words) {
                        found.push((
                            label.as_str(),
                            section,
                            Action::Jump((part.area.y - top - 36.).max(0.)),
                        ));
                    }
                }
                _ => {}
            }
        }
        for &(label, action) in reports {
            if matches(label) {
                found.push((label, "", action));
            }
        }
        self.open_card(state.texts.search_settings);
        if found.is_empty() {
            let msg = fill(state.texts.nothing_matches, &[state.query.trim()]);
            self.row(&msg, Some(state.texts.clear_search_hint), 0.);
        }
        for (name, section, action) in found {
            let start = self.parts.len();
            self.button(name, (!section.is_empty()).then_some(section), "›", action);
            for part in &mut self.parts[start..] {
                if matches!(part.shape, Shape::Label(_) | Shape::Help(_)) {
                    part.action = Some(action);
                }
            }
        }
        self.close_card();
    }

    fn open_card(&mut self, title: &str) {
        let title = Shape::Title(title.to_owned());
        self.add(Rect::new(self.left + PADDING, self.y + 8.0, self.width, 24.0), title, None);
        self.y += 36.0;
        self.card = self.parts.len();
        self.add(Rect::new(self.left, self.y, self.width, 0.0), Shape::Card, None);
    }

    fn close_card(&mut self) {
        let card = &mut self.parts[self.card].area;
        card.h = self.y - card.y;
        self.y += 10.0;
    }

    /// A line of the card, with room for a control at its end or, when the text
    /// is too long for that, below the text.
    fn row(&mut self, label: &str, help: Option<&str>, control: f32) -> Rect {
        let (x, inner) = (self.left + PADDING, self.width - 2.0 * PADDING);
        if self.parts.len() > self.card + 1 {
            self.add(Rect::new(x, self.y, inner, 1.0), Shape::Line, None);
        }
        let below = self.canvas.text_width(label, TEXT) + 16.0 + control > inner;
        let label = self.canvas.elide(label, TEXT, inner);
        self.add(Rect::new(x, self.y, inner, 44.0), Shape::Label(label), None);
        let area = if below {
            self.y += 36.0;
            Rect::new(x, self.y, control.min(inner), CONTROL)
        } else {
            Rect::new(x + inner - control, self.y + 8.0, control, CONTROL)
        };
        self.y = area.bottom() + if below { 10.0 } else { 8.0 };
        if let Some(help) = help {
            self.y -= 4.0;
            for line in self.canvas.wrap(help, SMALL, inner) {
                self.add(Rect::new(x, self.y, inner, 16.0), Shape::Help(line), None);
                self.y += 16.0;
            }
            self.y += 10.0;
        }
        area
    }

    fn toggle(&mut self, label: &str, help: Option<&str>, on: bool, action: Action) {
        let area = self.row(label, help, 42.0);
        self.add(Rect::new(area.x, area.y + 2.0, area.w, 24.0), Shape::Toggle(on), Some(action));
    }

    fn button(&mut self, label: &str, help: Option<&str>, text: &str, action: Action) {
        let area = self.row(label, help, self.canvas.text_width(text, 12.0) + 28.0);
        self.add(area, Shape::Button(text.to_owned()), Some(action));
    }

    fn choice<T: Copy + PartialEq, const N: usize>(
        &mut self,
        label: &str,
        help: Option<&str>,
        choices: [T; N],
        chosen: T,
        action: fn(T) -> Action,
        name: impl Fn(T) -> String,
    ) {
        let names = choices.map(name);
        let widths = self.segment_widths(&names);
        let area = self.row(label, help, widths.iter().sum());
        self.segments(area, choices, chosen, action, names, widths);
    }

    fn segment_widths<const N: usize>(&self, names: &[String; N]) -> [f32; N] {
        names.each_ref().map(|name| (self.canvas.text_width(name, 12.) + 24.).max(44.))
    }

    fn segments<T: Copy + PartialEq, const N: usize>(
        &mut self,
        area: Rect,
        choices: [T; N],
        chosen: T,
        action: impl Fn(T) -> Action,
        names: [String; N],
        widths: [f32; N],
    ) {
        let total = widths.iter().sum::<f32>();
        self.add(area, Shape::Track, None);
        let mut x = area.x;
        for ((choice, name), width) in choices.into_iter().zip(names).zip(widths) {
            let width = width * area.w / total;
            let name = self.canvas.elide(&name, 12., width - 6.);
            let segment = Rect::new(x, area.y, width, area.h);
            self.add(segment, Shape::Segment(name, choice == chosen), Some(action(choice)));
            x += width;
        }
    }

    /// What does not apply to a window about another computer.
    fn this_computer(&mut self, state: &State<'_>) {
        let (settings, texts) = (state.settings, state.texts);
        self.open_card(texts.data_limit);
        let on = settings.limit.is_some();
        self.toggle(texts.use_data_limit, Some(texts.data_limit_help), on, Action::UseLimit(!on));
        if let Some(limit) = settings.limit {
            self.limit(state, limit);
        }
        self.close_card();

        self.open_card(texts.alerts);
        self.alerts(state);
        self.close_card();

        self.open_card(texts.assistants);
        let (on, help) = (settings.assistants, Some(texts.assistants_help));
        self.toggle(texts.assistants_answer, help, on, Action::AnswerAssistants(!on));
        let help = Some(texts.connect_assistant_help);
        self.button(texts.connect_assistant, help, texts.show_steps, Action::ShowSteps);
        self.close_card();
    }

    fn languages(&mut self, state: &State<'_>) {
        let flag = |language: Language| Country::by_code(language.flag());
        let system = format!("{} ({})", state.texts.same_as_system, state.system_language.name());
        let current = state.settings.language;
        let shown = current.map_or_else(|| system.clone(), |language| language.name().to_owned());
        let width = self.canvas.text_width(&shown, 12.0) + 72.0;
        let area = self.row(state.texts.language, None, width);
        let shown_flag = flag(current.unwrap_or(state.system_language));
        let picker = Shape::Picker(shown_flag, shown, state.listing_languages);
        self.add(area, picker, Some(Action::ListLanguages));
        if !state.listing_languages {
            return;
        }
        const HEIGHT: f32 = 34.0;
        let inner = self.width - 2.0 * PADDING;
        let columns = (inner / 160.0).floor().max(1.0);
        let x = self.left + PADDING;
        let all = Rect::new(x, self.y, inner, HEIGHT);
        let system = Shape::Language(flag(state.system_language), system, current.is_none());
        self.add(all, system, Some(Action::Language(None)));
        self.y += HEIGHT;
        for line in state.languages.chunks(columns as usize) {
            for (column, language) in line.iter().enumerate() {
                let width = inner / columns;
                let area = Rect::new(x + column as f32 * width, self.y, width, HEIGHT);
                let shape =
                    Shape::Language(flag(*language), language.name().to_owned(), current == Some(*language));
                self.add(area, shape, Some(Action::Language(Some(*language))));
            }
            self.y += HEIGHT;
        }
        self.y += 8.0;
    }

    fn limit(&mut self, state: &State<'_>, limit: Limit) {
        let texts = state.texts;
        self.amount(state, texts.limit, None, Amount::Limit, limit.bytes);
        let (choices, help) = ([false, true], Some(texts.metered_help));
        self.choice(texts.count_on, help, choices, limit.metered_only, Action::MeteredOnly, |metered| {
            if metered { texts.metered_networks } else { texts.all_networks }.to_owned()
        });
        let day = if let Renewal::Monthly(day) = limit.renewal { day } else { 1 };
        let choices = [Renewal::Never, Renewal::Daily, Renewal::Monthly(day)];
        self.choice(texts.renews, None, choices, limit.renewal, Action::Renewal, |renewal| {
            match renewal {
                Renewal::Never => texts.never,
                Renewal::Daily => texts.daily,
                Renewal::Monthly(_) => texts.monthly,
            }
            .to_owned()
        });
        if limit.renewal == Renewal::Monthly(day) {
            const NUMBER: f32 = 40.0;
            let area = self.row(texts.on_day, None, 2.0 * CONTROL + NUMBER);
            let before = if day == 1 { 31 } else { day - 1 };
            let steps = [(0.0, "–", before), (CONTROL + NUMBER, "+", day % 31 + 1)];
            for (x, sign, day) in steps {
                let button = Rect::new(area.x + x, area.y, CONTROL, CONTROL);
                self.add(button, Shape::Button(sign.into()), Some(Action::Renewal(Renewal::Monthly(day))));
            }
            let number = Rect::new(area.x + CONTROL, area.y, NUMBER, CONTROL);
            self.add(number, Shape::Segment(day.to_string(), false), None);
        }
        let help = limit.renewal.next(state.now.date).map(|date| fill(texts.renews_on, &[&date.to_string()]));
        let used = state.meter.map_or_default(Meter::used);
        self.amount(state, texts.used_so_far, help.as_deref(), Amount::Used, used);
        if let Some(meter) = state.meter {
            let mut lines = Vec::new();
            let forecast = meter.forecast(limit, state.now);
            if let Some(estimate) = forecast {
                let bytes = |amount: u64| state.units.bytes(amount as f64);
                lines.push(fill(texts.quota_pace, &[&bytes(estimate.daily)]));
                if let Some(projected) = estimate.projected {
                    lines.push(fill(texts.quota_projection, &[&bytes(projected)]));
                }
                if let Some(seconds) = estimate.seconds_left {
                    let time = if seconds < 3600 {
                        fill(texts.minutes, &[&seconds.div_ceil(60).to_string()])
                    } else if seconds < 86400 {
                        fill(
                            texts.quota_hours,
                            &[&state.units.number(&format!("{:.1}", seconds as f64 / 3600.))],
                        )
                    } else {
                        fill(
                            texts.quota_days,
                            &[&state.units.number(&format!("{:.1}", seconds as f64 / 86400.))],
                        )
                    };
                    lines.push(fill(texts.quota_eta, &[&time]));
                }
            }
            if used >= limit.bytes {
                lines.push(texts.limit_reached.to_owned());
            } else if forecast.is_none() {
                let time = fill(texts.quota_hours, &[&limit.observation_hours().to_string()]);
                lines.push(fill(texts.quota_wait, &[&time]));
            }
            if !state.settings.privacy
                && let Some(name) = meter.top_app()
            {
                let name = self.canvas.elide(name, SMALL, self.width - 2.0 * PADDING);
                lines.push(fill(texts.quota_top, &[&name]));
            }
            self.row(texts.quota_forecast, Some(&lines.join(" · ")), 0.);
        }
    }

    fn alerts(&mut self, state: &State<'_>) {
        let (texts, alerts) = (state.texts, &state.settings.alerts);
        let on = state.settings.keep_events;
        self.toggle(texts.keep_events, Some(texts.keep_events_help), on, Action::KeepEvents(!on));
        if !state.is_remote {
            let smart = state.settings.smart_alerts;
            self.toggle(
                texts.smart_alerts,
                Some(texts.smart_alerts_help),
                smart,
                Action::SmartAlerts(!smart),
            );
        }
        let on = alerts.quiet_calls;
        self.toggle(texts.quiet_calls, None, on, Action::QuietCalls(!on));
        let on = alerts.quiet_nights;
        self.toggle(texts.quiet_nights, None, on, Action::QuietNights(!on));
        self.row(texts.muted_apps, Some(texts.muted_apps_help), 0.0);
        for (index, (app, &until)) in alerts.muted.iter().enumerate() {
            let label = if until == i64::MAX {
                app.clone()
            } else {
                format!("{app} · {:02}:{:02}", until / 3600 % 24, until / 60 % 60)
            };
            self.button(&label, None, texts.unmute, Action::Unmute(index));
        }
        let (on, help) = (alerts.calls, Some(texts.alert_calls_help));
        self.toggle(texts.alert_calls, help, on, Action::AlertCalls(!on));
        let on = alerts.new_apps;
        self.toggle(texts.alert_new_apps, Some(texts.alert_new_apps_help), on, Action::AlertNewApps(!on));
        let (on, help) = (alerts.long_uploads, Some(texts.alert_long_uploads_help));
        self.toggle(texts.alert_long_uploads, help, on, Action::AlertLongUploads(!on));
        let choices = [None, Some(HEAVY_USE[0]), Some(HEAVY_USE[1]), Some(HEAVY_USE[2]), Some(HEAVY_USE[3])];
        self.choice(texts.alert_heavy_use, None, choices, alerts.heavy_use, Action::AlertHeavyUse, |most| {
            most.map_or_else(|| texts.off.to_owned(), |bytes| state.units.round_bytes(bytes as f64))
        });
        let (on, help) = (alerts.new_ports, Some(texts.alert_new_ports_help));
        self.toggle(texts.alert_new_ports, help, on, Action::AlertNewPorts(!on));
        let (on, help) = (alerts.new_countries, Some(texts.alert_new_countries_help));
        self.toggle(texts.alert_new_countries, help, on, Action::AlertNewCountries(!on));
        self.toggle(
            texts.behavior,
            Some(texts.behavior_help),
            alerts.behavior,
            Action::Behavior(!alerts.behavior),
        );
        self.row(texts.vpn_apps, Some(texts.vpn_apps_help), 0.0);
        for (index, app) in alerts.vpn_apps.iter().enumerate() {
            let app = self.canvas.elide(app, TEXT, self.width - 2.0 * PADDING - CONTROL - 20.0);
            let area = self.row(&app, None, CONTROL);
            self.add(area, Shape::Button("×".into()), Some(Action::RemoveVpnApp(index)));
        }
        self.transfer_list(state);
        self.row(texts.app_limits, Some(texts.app_limits_help), 0.0);
        for (index, (app, bytes)) in alerts.app_limits.iter().enumerate() {
            const FIELD: f32 = 110.0;
            const GAP: f32 = 6.0;
            let app = self.canvas.elide(app, TEXT, self.width - 2.0 * PADDING - FIELD - GAP - CONTROL - 20.0);
            let area = self.row(&app, None, FIELD + GAP + CONTROL);
            self.field(state, Rect { w: FIELD, ..area }, Amount::App(index), *bytes);
            let remove = Rect::new(area.right() - CONTROL, area.y, CONTROL, CONTROL);
            self.add(remove, Shape::Button("×".into()), Some(Action::RemoveAppLimit(index)));
        }
        if state.notifications_off && (alerts.any() || state.settings.smart_alerts) {
            let x = self.left + PADDING;
            let inner = self.width - 2.0 * PADDING;
            self.add(Rect::new(x, self.y, inner, 1.0), Shape::Line, None);
            self.y += 10.0;
            for line in self.canvas.wrap(texts.notifications_off, SMALL, inner) {
                self.add(Rect::new(x, self.y, inner, 16.0), Shape::Help(line), None);
                self.y += 16.0;
            }
            self.y += 10.0;
        }
    }

    fn amount(&mut self, state: &State<'_>, label: &str, help: Option<&str>, amount: Amount, bytes: u64) {
        let area = self.row(label, help, 110.0);
        self.field(state, area, amount, bytes);
    }

    fn field(&mut self, state: &State<'_>, area: Rect, amount: Amount, bytes: u64) {
        let typed = state.editing.filter(|(editing, _)| *editing == amount);
        let text = typed.map_or_else(|| state.units.bytes(bytes as f64), |(_, text)| text.to_owned());
        self.add(area, Shape::Field(text, typed.is_some()), Some(Action::Edit(amount)));
    }

    /// Next to each other, or below each other when they are too long.
    fn buttons(&mut self, buttons: &[(&str, Action)]) {
        let mut x = self.left;
        self.y += 8.0;
        for (label, action) in buttons {
            let width = self.canvas.text_width(label, 12.0) + 28.0;
            if x > self.left && x + width > self.left + self.width {
                (x, self.y) = (self.left, self.y + CONTROL + 8.0);
            }
            let area = Rect::new(x, self.y, width, CONTROL);
            self.add(area, Shape::Button((*label).to_owned()), Some(*action));
            x += width + 10.0;
        }
        self.y += CONTROL;
    }
}

impl Frame<'_> {
    /// The row above the settings, which leads back.
    pub fn page_toolbar(&mut self, title: &str, done: &str, search: Option<super::Field<'_>>) {
        self.page_toolbar_enabled(title, done, search, true);
    }

    pub(super) fn page_toolbar_enabled(
        &mut self,
        title: &str,
        done: &str,
        search: Option<super::Field<'_>>,
        enabled: bool,
    ) {
        let (t, button) = (self.theme, self.layout.done_button(self.button_width(done)));
        let y = button.y + button.h / 2.0;
        let x = self.layout.tab(0).x + 4.0;
        let right = if let Some(field) = search {
            let area = self.layout.settings_search(button.w);
            self.search_in(area, &field);
            area.x
        } else {
            button.x
        };
        let title = self.canvas.elide(title, bold(16.), (right - x - 10.).max(0.));
        self.label(&title, (x, y), bold(16.0), t.text, Align::Left);
        let hover = if self.hovers(button) { 0.85 } else { 1.0 };
        let (fill, ink) = if enabled { (t.accent, t.on_accent) } else { (t.raised, t.muted) };
        self.canvas.rounded_rect(button, button.h / 2.0, fill, hover);
        self.label(done, (button.x + button.w / 2.0, y), 12.0, ink, Align::Center);
    }

    pub fn page(&mut self, page: &Page, scroll: f32, searching: bool) {
        let area = self.layout.page();
        let max = (page.height - area.h).max(0.0);
        let active = page.parts.iter().rev().find_map(|part| match part.action {
            Some(Action::Jump(y)) if y.min(max) <= scroll + 0.5 => Some(y),
            _ => None,
        });
        self.canvas.clip(area);
        for part in &page.parts {
            if let Shape::Shortcut(label) = &part.shape {
                let chosen = !searching && matches!(part.action, Some(Action::Jump(y)) if Some(y) == active);
                self.shortcut(part.area, label, part.action, chosen);
                continue;
            }
            let shown = Rect { y: part.area.y - scroll, ..part.area };
            if shown.bottom() >= area.y && shown.y <= area.bottom() {
                let hovered = part.action.is_some() && self.hovers(shown) && self.hovers(area);
                self.part(shown, &part.shape, hovered);
            }
        }
        self.canvas.clip_none();
        self.scrollbar(Rect::new(area.x, area.y, area.w - 9.0, area.h), max, scroll);
    }

    fn shortcut(&mut self, area: Rect, label: &str, action: Option<Action>, chosen: bool) {
        let t = self.theme;
        let report = !matches!(action, Some(Action::Jump(_)));
        let y = area.y + area.h / 2.;
        if action == Some(Action::Events) {
            self.canvas.rect(Rect::new(area.x + 10., area.y - 10., area.w - 20., 1.), t.grid, 0.8);
        }
        if chosen || self.hovers(area) {
            self.canvas.rounded_rect(area, 9., if chosen { t.tint } else { t.raised }, 1.);
        }
        let color = if chosen { t.on_tint } else { t.text };
        let size = if chosen { bold(TEXT) } else { TEXT.into() };
        let room = area.w - if report { 36. } else { 22. };
        let label = if label == self.texts.assistants && self.canvas.text_width(label, size) > room {
            "MCP"
        } else {
            label
        };
        let text = self.canvas.elide(label, size, room);
        self.label(&text, (area.x + 11., y), size, color, Align::Left);
        if report {
            let x = area.right() - 16.;
            self.canvas.polyline(&[(x, y - 3.5), (x + 3.5, y), (x, y + 3.5)], 1.5, t.muted);
        }
    }

    fn part(&mut self, area: Rect, shape: &Shape, hovered: bool) {
        let t = self.theme;
        let (middle, y) = (area.x + area.w / 2.0, area.y + area.h / 2.0);
        match shape {
            Shape::Shortcut(_) => unreachable!("fixed navigation is drawn separately"),
            Shape::HistoryCell(strength) => {
                let cell = Rect::new(area.x + 1., y - 7., area.w - 2., 14.);
                self.canvas.rounded_rect(cell, 2., t.grid, 0.6);
                if let Some(value) = strength {
                    self.canvas.rounded_rect(
                        cell,
                        2.,
                        t.accent,
                        if hovered { 1. } else { 0.18 + value * 0.82 },
                    );
                }
            }
            Shape::HistoryChart(values) => self.history_chart(area, values),
            Shape::HealthScore(score, complete) => {
                let color = match score {
                    Some(80..) if !complete => t.accent,
                    Some(80..) => t.good,
                    Some(55..) => t.fair,
                    Some(_) => t.poor,
                    None => t.muted,
                };
                let label = score.map_or_else(|| "—".to_owned(), |n| format!("{n} / 100"));
                self.label(&label, (area.x, y), bold(22.), color, Align::Left);
                let track = Rect::new(area.x + 126., y - 4., (area.w - 126.).max(0.), 8.);
                self.canvas.rounded_rect(track, 4., t.raised, 1.);
                if let Some(n) = score {
                    let w = track.w * f32::from(*n) / 100.;
                    if w > 0. {
                        self.canvas.rounded_rect(Rect { w, ..track }, 4f32.min(w / 2.), color, 1.);
                    }
                }
            }
            Shape::EventDot(category) => {
                self.canvas.rect(Rect::new(middle - 0.5, area.y, 1., area.h), t.grid, 0.8);
                self.canvas.circle((middle, y), 7., t.sheet);
                self.canvas.circle((middle, y), 4., category.color(t));
            }
            Shape::Card => self.canvas.rounded_rect(area, 14.0, t.sheet, 1.0),
            Shape::Proportion(part, upload) => {
                self.canvas.rounded_rect(area, 2., t.grid, 0.8);
                if *part > 0. {
                    let filled = Rect { w: (area.w * part.clamp(0., 1.)).max(2.), ..area };
                    self.canvas.rounded_rect(filled, 2., if *upload { t.upload } else { t.download }, 1.);
                }
            }
            Shape::Line => self.canvas.rect(area, t.grid, 0.6),
            Shape::Title(text) => self.label(text, (area.x, y), bold(TEXT), t.text, Align::Left),
            Shape::Label(text) => self.label(text, (area.x, y), TEXT, t.text, Align::Left),
            Shape::Help(text) => self.label(text, (area.x, y), SMALL, t.muted, Align::Left),
            Shape::Track => self.canvas.rounded_rect(area, area.h / 2.0, t.raised, 1.0),
            Shape::Segment(text, chosen) => {
                if *chosen {
                    let inner = Rect::new(area.x + 2.0, area.y + 2.0, area.w - 4.0, area.h - 4.0);
                    self.canvas.rounded_rect(inner, inner.h / 2.0, t.accent, 1.0);
                }
                let color = match (chosen, hovered) {
                    (true, _) => t.on_accent,
                    (false, true) => t.text,
                    (false, false) => t.muted,
                };
                self.label(text, (middle, y), 12.0, color, Align::Center);
            }
            Shape::Toggle(on) => {
                self.canvas.rounded_rect(area, area.h / 2.0, if *on { t.accent } else { t.neutral }, 1.0);
                let knob = if *on { area.right() - area.h / 2.0 } else { area.x + area.h / 2.0 };
                self.canvas.circle((knob, y), area.h / 2.0 - 3.0, 0xffffff);
            }
            Shape::Button(text) => self.button(area, text),
            Shape::SmallApp(name, path, order, drag) => {
                let x = area.x + super::small::HANDLE;
                if drag.is_some_and(|(from, _)| Some(from) == *order) {
                    self.canvas.rounded_rect(area, 9., t.tint, 1.);
                } else if hovered {
                    self.canvas.rounded_rect(area, 9., t.raised, 0.85);
                }
                if let Some((from, to)) = drag
                    && from != to
                    && Some(*to) == *order
                {
                    let line = if to < from { area.y } else { area.bottom() - 2. };
                    self.canvas.rect(Rect::new(area.x, line, area.w, 2.), t.accent, 1.);
                }
                self.app_icon(Rect::new(x, y - 10., 20., 20.), name, path);
                let text = self.canvas.elide(self.app_name(name), TEXT, area.w - 102.);
                self.label(&text, (x + 28., y), TEXT, t.text, Align::Left);
                let cx = area.right() - 22.;
                if let Some(index) = order {
                    for dx in [12., 17.] {
                        for dy in [-5., 0., 5.] {
                            self.canvas.circle((area.x + dx, y + dy), 1.4, t.muted);
                        }
                    }
                    self.canvas.circle((cx, y), 10., t.accent);
                    self.label(&(index + 1).to_string(), (cx, y), bold(11.), t.on_accent, Align::Center);
                } else {
                    self.canvas.circle((cx, y), 9., t.neutral);
                    self.canvas.circle((cx, y), 7.5, if hovered { t.raised } else { t.surface });
                }
            }
            Shape::Primary(text) => {
                self.canvas.rounded_rect(area, area.h / 2., t.accent, if hovered { 0.85 } else { 1. });
                self.label(text, (middle, y), 12., t.on_accent, Align::Center);
            }
            Shape::Address(text, size) => {
                self.label(text, (area.x, y), bold(*size), t.on_tint, Align::Left);
            }
            Shape::Provider(country, text) => {
                self.flag(*country, (area.x, y));
                let pad = if country.is_some() { FLAG.0 + 9. } else { 0. };
                let label = self.canvas.elide(text, 12., area.w - pad);
                self.label(&label, (area.x + pad, y), 12., t.muted, Align::Left);
            }
            Shape::Field(text, active) => {
                if *active {
                    let ring = Rect::new(area.x - 1.5, area.y - 1.5, area.w + 3.0, area.h + 3.0);
                    self.canvas.rounded_rect(ring, 9.5, t.accent, 1.0);
                }
                let fill = match (active, hovered) {
                    (true, _) => t.sheet,
                    (false, true) => t.grid,
                    (false, false) => t.raised,
                };
                self.canvas.rounded_rect(area, 8.0, fill, 1.0);
                self.label(text, (area.x + 10.0, y), TEXT, t.text, Align::Left);
                if *active {
                    let x = area.x + 10.5 + self.canvas.text_width(text, TEXT);
                    self.canvas.rect(Rect::new(x, y - 8.0, 1.5, 16.0), t.accent, 1.0);
                }
            }
            Shape::Language(country, text, chosen) => {
                if *chosen || hovered {
                    let inner = Rect::new(area.x, area.y + 1.0, area.w - 4.0, area.h - 2.0);
                    self.canvas.rounded_rect(inner, 9.0, t.raised, 1.0);
                }
                self.flag(*country, (area.x + 9.0, y));
                let room = area.w - 70.0;
                let text = self.canvas.elide(text, TEXT, room);
                self.label(&text, (area.x + 40.0, y), TEXT, t.text, Align::Left);
                if *chosen {
                    let x = area.right() - 22.0;
                    self.canvas.polyline(
                        &[(x - 4.5, y), (x - 1.0, y + 3.5), (x + 5.0, y - 4.0)],
                        1.8,
                        t.accent,
                    );
                }
            }
            Shape::Picker(country, text, open) => {
                let fill = if hovered { t.grid } else { t.raised };
                self.canvas.rounded_rect(area, area.h / 2.0, fill, 1.0);
                self.flag(*country, (area.x + 12.0, y));
                self.label(text, (area.x + 42.0, y), 12.0, t.text, Align::Left);
                let (x, tip) = (area.right() - 17.0, if *open { -2.0 } else { 2.0 });
                self.canvas.polyline(&[(x - 4.0, y - tip), (x, y + tip), (x + 4.0, y - tip)], 1.6, t.muted);
            }
        }
    }

    fn flag(&mut self, country: Option<Country>, (x, y): (f32, f32)) {
        if let Some(country) = country {
            self.canvas.image(Rect::new(x, y - FLAG.1 / 2.0, FLAG.0, FLAG.1), &country.flag());
        }
    }
}
