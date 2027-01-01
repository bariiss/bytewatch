//! Draws one frame.

mod map;
mod stream;

use super::layout::{CONNECTION_ROW, Layout, MARGIN, ROW};
use super::map_zoom::{Action as ZoomAction, MapView, Zoom};
use super::rows::{Place, Row};
use super::search::{Match, destination_name, route_name};
use super::theme::Theme;
use super::{AUTHOR, Group, Icons, Link, TITLE, View, WEBSITE, icon};
use crate::collect::Notice;
use crate::geo::{self, Country};
use crate::gfx::{Align, Canvas, Color, Rect, Style, Weight};
use crate::i18n::{Language, Texts, fill, isolate};
use crate::model::{
    AppId, Connection, Destination, Flow, OpenPort, Quality, Rate, Rating, Reach, Remote, Route, Sample,
    Series, SortBy, Traffic, UNATTRIBUTED,
};
use crate::newest::State;
use crate::origin::Origin;
use crate::quota::Level;
use crate::units::Format;

const RX: fn(&Rate) -> f64 = |rate| rate.rx;
const TX: fn(&Rate) -> f64 = |rate| rate.tx;

/// Points in the big chart.
const POINTS: usize = 240;
/// Width of one in the small charts.
const POINT_WIDTH: f32 = 3.4;

/// Size of the line that says what the program is for.
const TAGLINE: f32 = 12.5;

/// Part of the chart above the zero line, which is where downloads are drawn.
const ABOVE: f32 = 2.0 / 3.0;

pub fn bold(size: f32) -> Style {
    Style(size, Weight::Bold)
}

/// The search field.
pub struct Field<'a> {
    pub text: &'a str,
    pub hint: &'a str,
    pub active: bool,
}

/// Everything needed to draw one frame.
pub struct Frame<'a> {
    pub canvas: &'a mut Canvas,
    pub layout: Layout,
    pub theme: Theme,
    pub view: View,
    pub pointer: Option<(f32, f32)>,
    pub icons: &'a mut Icons,
    pub language: Language,
    pub texts: &'static Texts,
    pub units: Format,
    /// Seconds that the charts cover.
    pub span: f64,
    pub offset: Option<f64>,
    pub privacy: bool,
    pub pinned: &'a std::collections::BTreeSet<String>,
    pub last_sample: Option<crate::quota::Moment>,
    /// Where the big numbers end. What follows them has to fit into the rest.
    pub figures_end: f32,
    /// Areas that lead somewhere. Later ones are on top.
    pub links: Vec<(Rect, Link)>,
    /// The row that the keyboard has chosen.
    pub cursor: Option<usize>,
    /// A version that is newer than this one.
    pub newer: Option<News>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    Ready,
    Running,
    Complete,
    Failed,
}

/// What the "about" card says about new versions.
#[derive(Clone, Copy)]
pub struct News {
    /// `None` while the user does not want to know.
    pub state: Option<State>,
    /// What to type for the newest version, if that is possible.
    pub command: &'static str,
    pub copied: Option<bool>,
    pub install: Option<Install>,
}

impl News {
    fn headline(self, texts: &Texts) -> String {
        match self.install {
            Some(Install::Failed) => texts.upgrade_failed.to_owned(),
            Some(Install::Complete) => texts.upgrade_done.to_owned(),
            Some(Install::Running) => texts.upgrading.to_owned(),
            _ => match self.state {
                Some(State::Available(version)) => fill(texts.version_available, &[&version.to_string()]),
                _ => fill(texts.about, &[TITLE]),
            },
        }
    }

    /// How much larger the card is.
    pub fn height(news: Option<Self>) -> f32 {
        match news {
            None => 0.0,
            Some(Self {
                state: Some(State::Available(_)),
                install: Some(Install::Running | Install::Complete),
                ..
            }) => 58.,
            Some(Self { state: Some(State::Available(_)), .. }) => 116.,
            Some(Self { state: Some(State::Failed | State::Current), .. }) => 62.,
            Some(_) => 36.0,
        }
    }
}

/// How much of the data limit is used.
pub struct Usage<'a> {
    pub used: u64,
    pub limit: u64,
    pub level: Level,
    pub top_app: Option<&'a str>,
    /// Whether traffic on the current network counts.
    pub counting: bool,
}

impl Frame<'_> {
    pub fn label(&mut self, text: &str, at: (f32, f32), style: impl Into<Style>, color: Color, align: Align) {
        self.canvas.text(text, at, style, color, align);
    }

    pub fn hovers(&self, area: Rect) -> bool {
        self.pointer.is_some_and(|p| area.contains(p))
    }

    /// Time runs from left to right in every language, so charts are never mirrored.
    pub fn left_to_right(&mut self, area: Rect, draw: impl FnOnce(&mut Self, Rect)) {
        let (mirror, pointer) = (self.canvas.mirror, self.pointer);
        let area = if mirror { self.canvas.flip(area) } else { area };
        if mirror {
            self.pointer = pointer.map(|(x, y)| (self.layout.width - x, y));
        }
        self.canvas.mirror = false;
        draw(self, area);
        (self.canvas.mirror, self.pointer) = (mirror, pointer);
    }

    pub fn button(&mut self, area: Rect, label: &str) {
        let fill = if self.hovers(area) { self.theme.grid } else { self.theme.raised };
        self.canvas.rounded_rect(area, area.h / 2.0, fill, 1.0);
        let center = (area.x + area.w / 2.0, area.y + area.h / 2.0);
        self.label(label, center, 12.0, self.theme.text, Align::Center);
    }

    /// Shows whether a row is chosen or under the pointer. Returns whether the pointer
    /// is there.
    fn highlight(&mut self, row: Rect, index: usize, leads: bool) -> bool {
        let hovered = self.hovers(row) && self.hovers(self.layout.rows);
        if self.cursor == Some(index) {
            self.canvas.rounded_rect(row, 10.0, self.theme.tint, 1.0);
        } else if hovered && leads {
            self.canvas.rounded_rect(row, 10.0, self.theme.raised, 0.7);
        }
        hovered
    }

    /// Switch between the views. A dot leads to a problem with the quality.
    pub fn tabs(&mut self, problem: bool) {
        let t = self.theme;
        let (first, last) = (self.layout.tab(0), self.layout.tab(View::ALL.len() - 1));
        let track = Rect::new(first.x, first.y, last.right() - first.x, first.h);
        self.canvas.rounded_rect(track, track.h / 2.0, t.raised, 1.0);
        for (index, view) in View::ALL.into_iter().enumerate() {
            let tab = self.layout.tab(index);
            let color = if view == self.view {
                let inner = Rect::new(tab.x + 2.5, tab.y + 2.5, tab.w - 5.0, tab.h - 5.0);
                self.canvas.rounded_rect(inner, inner.h / 2.0, t.tab, 1.0);
                t.text
            } else if self.hovers(tab) {
                t.text
            } else {
                t.muted
            };
            let center = (tab.x + tab.w / 2.0, tab.y + tab.h / 2.0);
            let name = view.name(self.texts);
            self.label(name, center, 12.5, color, Align::Center);
            if problem && view == View::Quality && self.view != View::Quality {
                let x = center.0 + self.canvas.text_width(name, 12.5) / 2.0 + 7.0;
                self.canvas.circle((x, center.1 - 4.0), 3.0, t.fair);
            }
        }
    }

    /// A big number with a small unit and a line of explanation. Returns where
    /// the next one can start.
    fn figure(&mut self, x: f32, text: &str, caption: &str) -> f32 {
        let (t, y) = (self.theme, self.layout.rates_y);
        let (value, unit) = text.split_once(' ').unwrap_or((text, ""));
        self.label(value, (x, y), bold(28.0), t.text, Align::Left);
        let end = x + self.canvas.text_width(value, bold(28.0));
        self.label(unit, (end + 5.0, y + 4.5), 14.0, t.muted, Align::Left);
        self.label(caption, (x, y + 27.0), 12.0, t.muted, Align::Left);
        let end = end + 5.0 + self.canvas.text_width(unit, 14.0);
        self.figures_end = end.max(x + self.canvas.text_width(caption, 12.0));
        self.figures_end + 24.0
    }

    /// A judgement in one word, and the two numbers behind it.
    pub fn quality(&mut self, quality: &Quality) {
        let (t, texts, units) = (self.theme, self.texts, self.units);
        let (word, color) = match quality.rating() {
            Some(Rating::Good) => (texts.good, t.good),
            Some(Rating::Fair) => (texts.fair, t.fair),
            Some(Rating::Poor) => (texts.poor, t.poor),
            None => ("–", t.neutral),
        };
        self.canvas.circle((MARGIN + 6.0, self.layout.rates_y), 6.0, color);
        let next = self.figure(MARGIN + 20.0, word, texts.connection_quality);
        let latency = quality.latency().map_or_else(|| "–".into(), |value| units.time(value));
        let caption = quality.variation().map_or_else(
            || texts.latency.to_owned(),
            |value| fill(texts.latency_varies, &[&units.time(value)]),
        );
        let next = self.figure(next.max(MARGIN + 160.0), &latency, &caption);
        let resent = quality.resent().map_or_else(|| "–".into(), |value| units.share(value));
        self.figure(next.max(MARGIN + 340.0), &resent, texts.lost_and_resent);
    }

    /// How many ports are open, and to whom.
    pub fn port_counts(&mut self, ports: &[OpenPort]) {
        let count = |reach| ports.iter().filter(|open| open.reach == reach).count().to_string();
        let next = self.figure(MARGIN, &count(Reach::Network), self.texts.open_to_network);
        self.figure(next, &count(Reach::ThisComputer), self.texts.open_to_computer);
    }

    /// Current speeds and session totals, or averages and totals for the selection.
    pub fn rates(&mut self, series: &Series) {
        let t = self.theme;
        let y = self.layout.rates_y;
        let mut next = MARGIN;
        for (x, tip, color, rate, total, what) in [
            (MARGIN, 7.0, t.download, series.rate.rx, series.total.rx, self.texts.downloaded),
            (MARGIN + 160.0, -7.0, t.upload, series.rate.tx, series.total.tx, self.texts.uploaded),
        ] {
            let x = x.max(next);
            let stem = [(x + 6.0, y - tip), (x + 6.0, y + tip)];
            let wing = y + tip * 0.2;
            let head = [(x + 0.5, wing), (x + 6.0, y + tip), (x + 11.5, wing)];
            self.canvas.polyline(&stem, 3.0, color);
            self.canvas.polyline(&head, 3.0, color);

            let total = fill(what, &[&self.units.bytes(total as f64)]);
            next = self.figure(x + 20.0, &self.units.rate(rate), &total);
        }
    }

    /// Physical interface counters and app attribution measure different things.
    pub fn coverage(&mut self, model: &crate::model::Model, stats: Option<&super::insights::Insights>) {
        let (t, texts) = (self.theme, self.texts);
        let header = Rect::new(MARGIN, self.layout.rates_y - 18., self.figures_end, 62.);
        if !self.hovers(header) {
            return;
        }
        let width = (self.layout.width - 2. * MARGIN).clamp(140., 390.);
        let mut lines = self.canvas.wrap(texts.coverage_help, 12., width - 28.);
        let mut apps = Traffic::default();
        let mut other = Traffic::default();
        for (id, app) in &model.apps {
            if id.name == UNATTRIBUTED {
                other += app.series.total;
            } else {
                apps += app.series.total;
            }
        }
        let amounts = |label: &str, total: Traffic| {
            format!(
                "{label}    ↓ {}   ↑ {}",
                self.units.bytes(total.rx as f64),
                self.units.bytes(total.tx as f64)
            )
        };
        lines.push(amounts(texts.apps, apps));
        if let Some(stats) = stats
            && stats.named > 0
        {
            lines.push(format!(
                "{} {} · {} {}",
                texts.apps,
                self.units.share(stats.named as f64 / stats.seen as f64),
                texts.address,
                self.units.share(stats.addressed as f64 / stats.named as f64)
            ));
        }
        if !other.is_zero() {
            lines.push(amounts(texts.unattributed, other));
        }
        let card = Rect::new(MARGIN, self.layout.plot.y + 4., width, 42. + 18. * lines.len() as f32);
        self.card(card, 12.);
        self.label(texts.coverage, (card.x + 14., card.y + 17.), bold(12.), t.text, Align::Left);
        for (index, line) in lines.iter().enumerate() {
            let line = self.canvas.elide(line, 12., width - 28.);
            self.label(&line, (card.x + 14., card.y + 37. + index as f32 * 18.), 12., t.muted, Align::Left);
        }
    }

    /// Use of the data limit, if there is room for it.
    pub fn limit(&mut self, usage: &Usage<'_>) {
        let (t, texts, area) = (self.theme, self.texts, self.layout.limit());
        if self.figures_end + 20.0 > area.x {
            return;
        }
        let color = match usage.level {
            _ if !usage.counting => t.neutral,
            Level::Fine => t.accent,
            Level::Near => t.fair,
            Level::Reached => t.poor,
        };
        let part = usage.used as f64 / usage.limit.max(1) as f64;
        let share = self.units.share(part);
        let share_width = self.canvas.text_width(&share, 12.0);
        let [used, limit] = [usage.used, usage.limit].map(|bytes| self.units.bytes(bytes as f64));
        let amounts = fill(texts.used_of, &[&used, &limit]);
        let amounts = self.canvas.elide(&amounts, 12.5, area.w - share_width - 10.0);
        self.label(&amounts, (area.x, area.y + 9.0), 12.5, t.text, Align::Left);
        self.label(&share, (area.right(), area.y + 9.0), 12.0, t.muted, Align::Right);
        let bar = Rect::new(area.x, area.y + 21.0, area.w, 6.0);
        self.canvas.rounded_rect(bar, 3.0, t.grid, 1.0);
        let filled = Rect { w: (bar.w * part.min(1.0) as f32).max(6.0), ..bar };
        self.canvas.rounded_rect(filled, 3.0, color, 1.0);
        let caption = match (usage.level, usage.top_app) {
            _ if !usage.counting => texts.not_counting.to_owned(),
            (Level::Reached, _) => texts.limit_reached.to_owned(),
            (_, Some(app)) => fill(texts.mostly, &[self.app_name(app)]),
            (_, None) => texts.data_limit.to_owned(),
        };
        let caption = self.canvas.elide(&caption, 12.0, area.w);
        self.label(&caption, (area.x, area.y + 44.0), 12.0, t.muted, Align::Left);
        self.links.push((area, Link::Settings));
    }

    pub fn ip_button(&mut self) {
        let text = self.texts.my_ip;
        let w = self.button_width(text) + 20.;
        let x = self.layout.limit().right() - w;
        if x < self.figures_end + 18. {
            return;
        }
        let y = self.layout.rates_y + 10.;
        let area = Rect::new(x, y - 15., w, 30.);
        let t = self.theme;
        let fill = if self.hovers(area) { t.grid } else { t.tint };
        self.canvas.rounded_rect(area, 15., fill, 1.);
        let cx = x + 18.;
        self.canvas.circle((cx, y), 7., t.on_tint);
        self.canvas.circle((cx, y), 5.7, fill);
        self.canvas.polyline(&[(cx - 6., y), (cx + 6., y)], 1.15, t.on_tint);
        for d in [-1., 1.] {
            self.canvas.polyline(
                &[(cx, y - 6.), (cx + d * 2.5, y - 3.), (cx + d * 2.5, y + 3.), (cx, y + 6.)],
                1.1,
                t.on_tint,
            );
        }
        self.label(text, (x + 33., y), 12., t.on_tint, Align::Left);
        self.links.push((area, Link::PublicIp));
    }

    /// Which computer this is about, in the place of the data limit.
    pub fn other_computer(&mut self, name: &str) {
        let (t, texts, area) = (self.theme, self.texts, self.layout.limit());
        let end = area.right();
        let room = end - self.figures_end - 24.0;
        if room < 60.0 {
            return;
        }
        let name = self.canvas.elide(name, bold(14.0), room);
        self.label(&name, (end, self.layout.rates_y), bold(14.0), t.text, Align::Right);
        let caption = self.canvas.elide(texts.over_ssh, 12.0, room);
        self.label(&caption, (end, self.layout.rates_y + 27.0), 12.0, t.muted, Align::Right);
    }

    pub fn app_name<'n>(&self, name: &'n str) -> &'n str {
        if name == UNATTRIBUTED { self.texts.unattributed } else { name }
    }

    /// Name of the app whose connections are shown, and the way back.
    pub fn app_title(&mut self, id: &AppId, path: &str, back: &str) {
        const ICON: f32 = 24.0;
        let button = self.layout.back_button(self.button_width(back));
        self.button(button, back);
        let (y, right) = (button.y + button.h / 2.0, button.x - 12.0);
        let separate_row = self.layout.finding.h > 0.;
        let left = if separate_row { MARGIN } else { self.figures_end + 16. };
        let room = right - left - ICON - 8.0;
        if room < 0.0 {
            return;
        }
        let mut name = self.app_name(&id.name).to_owned();
        if let Some(starters) = id.starters() {
            name = format!("{name} {}", fill(self.texts.via, &[&starters]));
        }
        let name = self.canvas.elide(&name, bold(14.0), room);
        let x =
            if separate_row { left } else { right - self.canvas.text_width(&name, bold(14.0)) - 8.0 - ICON };
        self.label(&name, (x + ICON + 8., y), bold(14.0), self.theme.text, Align::Left);
        self.app_icon(Rect::new(x, y - ICON / 2.0, ICON, ICON), &id.name, path);
    }

    /// Whether to tell the user when the shown app goes around the VPN. Leaves the
    /// `space` at the end to the daily limit.
    fn vpn_alert(&mut self, on: bool, space: f32) {
        let (t, text) = (self.theme, self.texts.alert_outside_vpn);
        let width = self.canvas.text_width(text, 12.0) + 40.0;
        let area = self.layout.app_limit(width);
        let area = Rect { x: area.x - space, ..area };
        if area.x < self.figures_end + 14.0 {
            return;
        }
        self.links.push((area, Link::VpnAlert));
        let fill = if self.hovers(area) { t.grid } else { t.raised };
        self.canvas.rounded_rect(area, area.h / 2.0, fill, 1.0);
        let (x, y) = (area.x + 14.0, area.y + area.h / 2.0);
        self.canvas.circle((x, y), 5.5, if on { t.accent } else { t.neutral });
        if on {
            let mark = [(x - 2.6, y + 0.2), (x - 0.7, y + 2.1), (x + 2.7, y - 1.9)];
            self.canvas.polyline(&mark, 1.5, t.on_accent);
        } else {
            self.canvas.circle((x, y), 4.0, fill);
        }
        self.label(text, (x + 11.0, y), 12.0, t.text, Align::Left);
    }

    /// Daily limit of the app whose connections are shown. `typed` is what the
    /// user is typing. `vpn` says whether the app should use the VPN, if there is
    /// one.
    pub fn app_limit(&mut self, limit: Option<(u64, u64)>, typed: Option<&str>, vpn: Option<bool>) {
        let (t, texts) = (self.theme, self.texts);
        let text = match limit {
            Some((used, limit)) => {
                let (used, limit) = (self.units.bytes(used as f64), self.units.round_bytes(limit as f64));
                fill(texts.used_today, &[&used, &limit])
            }
            None => texts.set_daily_limit.to_owned(),
        };
        let width = if typed.is_some() { 110.0 } else { self.canvas.text_width(&text, 12.0) + 22.0 };
        let area = self.layout.app_limit(width);
        if area.x < self.figures_end + 14.0 {
            return;
        }
        self.links.push((area, Link::AppLimit));
        if let Some(on) = vpn {
            self.vpn_alert(on, area.w + 8.0);
        }
        let y = area.y + area.h / 2.0;
        let Some(typed) = typed else {
            let reached = limit.is_some_and(|(used, limit)| used >= limit);
            let fill = if self.hovers(area) { t.grid } else { t.raised };
            self.canvas.rounded_rect(area, area.h / 2.0, fill, 1.0);
            let color = if reached { t.poor } else { t.text };
            return self.label(&text, (area.x + area.w / 2.0, y), 12.0, color, Align::Center);
        };
        let ring = Rect::new(area.x - 1.5, area.y - 1.5, area.w + 3.0, area.h + 3.0);
        self.canvas.rounded_rect(ring, 8.5, t.accent, 1.0);
        self.canvas.rounded_rect(area, 7.0, t.sheet, 1.0);
        if typed.is_empty() {
            let example = self.units.round_bytes(5e9);
            self.label(&example, (area.x + 12.0, y), 12.0, t.muted, Align::Left);
        }
        self.label(typed, (area.x + 9.0, y), 12.0, t.text, Align::Left);
        let x = area.x + 9.5 + self.canvas.text_width(typed, 12.0);
        self.canvas.rect(Rect::new(x, y - 7.0, 1.5, 14.0), t.accent, 1.0);
    }

    /// The app's own icon, or a tile with its first letter.
    pub fn app_icon(&mut self, area: Rect, name: &str, path: &str) {
        if let Some(icon) = self.icons.get(path) {
            return self.canvas.image(area, icon);
        }
        self.canvas.rounded_rect(area, area.w * 0.27, self.theme.raised, 1.0);
        let letter = name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?').to_uppercase().to_string();
        let center = (area.x + area.w / 2.0, area.y + area.h / 2.0);
        self.label(&letter, center, bold(area.h * 0.5), self.theme.muted, Align::Center);
    }

    pub fn mask_query<'a>(&self, text: &'a str) -> &'a str {
        if self.privacy && !text.is_empty() { self.texts.privacy_hidden } else { text }
    }

    pub fn search(&mut self, field: &Field<'_>) {
        self.search_in(self.layout.search, field);
    }

    pub fn search_in(&mut self, area: Rect, field: &Field<'_>) {
        let t = self.theme;
        let y = area.y + area.h / 2.0;
        if field.active {
            let ring = Rect::new(area.x - 1.5, area.y - 1.5, area.w + 3.0, area.h + 3.0);
            self.canvas.rounded_rect(ring, ring.h / 2.0, t.download, 1.0);
        }
        let fill = if field.active { t.sheet } else { t.raised };
        self.canvas.rounded_rect(area, area.h / 2.0, fill, 1.0);

        // A magnifying glass.
        let glass = (area.x + 16.0, y - 1.0);
        self.canvas.circle(glass, 5.5, t.muted);
        self.canvas.circle(glass, 4.0, fill);
        self.canvas.polyline(&[(glass.0 + 4.0, glass.1 + 4.0), (glass.0 + 7.0, glass.1 + 7.0)], 1.6, t.muted);

        let (x, room) = (area.x + 31.0, area.w - 62.0);
        if field.text.is_empty() {
            let hint = self.canvas.elide(field.hint, 13.0, room + 20.0);
            self.label(&hint, (x, y), 13.0, t.muted, Align::Left);
        } else {
            let clear = Rect::new(area.right() - area.h, area.y, area.h, area.h);
            let color = if self.hovers(clear) { t.text } else { t.muted };
            self.cross((clear.x + clear.w / 2.0, clear.y + clear.h / 2.0), color);
        }
        // The end of a long text stays visible, because that is where typing happens.
        let width = self.canvas.text_width(field.text, 13.0);
        let start = x + (room - width).min(0.0);
        self.canvas.clip(Rect::new(x, area.y, room + 2.0, area.h));
        self.label(field.text, (start, y), 13.0, t.text, Align::Left);
        if field.active {
            self.canvas.rect(Rect::new(start + width + 0.5, y - 8.0, 1.5, 16.0), t.download, 1.0);
        }
        self.canvas.clip_none();
    }

    /// An "x" that closes or clears something.
    pub fn cross(&mut self, (x, y): (f32, f32), color: Color) {
        for side in [-3.5, 3.5] {
            self.canvas.polyline(&[(x - 3.5, y - side), (x + 3.5, y + side)], 1.6, color);
        }
    }

    /// Place of a moment on the time axis.
    fn time(&self, age: f64) -> f32 {
        let plot = self.layout.plot;
        plot.right() - (age / self.span) as f32 * plot.w
    }

    /// Place of a speed. Downloads rise from the zero line and uploads hang
    /// below it, at the same scale.
    fn point(&self, age: f64, value: f64, step: f64) -> (f32, f32) {
        let plot = self.layout.plot;
        (self.time(age), zero_line(plot) - (value / step) as f32 * plot.h * (ABOVE / 2.0))
    }

    pub fn chart(&mut self, series: &Series, paused: bool) {
        let plot = self.layout.plot;
        self.left_to_right(plot, |frame, _| match frame.view {
            View::Traffic => frame.rate_chart(series, paused),
            View::Quality => frame.latency_chart(series, paused),
            View::Ports => {}
        });
    }

    fn rate_chart(&mut self, series: &Series, paused: bool) {
        let (t, plot) = (self.theme, self.layout.plot);
        let zero = zero_line(plot);
        let history = series.recent(self.span, POINTS);
        let step = axis_step(&history);
        let middle = plot.x + plot.w / 2.0;
        let lines: [f32; 4] = [2.0, 1.0, 0.0, -1.0];
        let line_y = |steps: f32| zero - steps * plot.h * (ABOVE / 2.0);
        for steps in lines {
            self.canvas.rect(Rect::new(plot.x, line_y(steps), plot.w, 1.0), t.grid, 0.7);
        }
        if history.is_empty() {
            self.label(self.texts.measuring, (middle, plot.y + plot.h / 6.0), 13.0, t.muted, Align::Center);
        } else {
            for (color, value, sign, end) in
                [(t.upload, TX, -1.0, plot.bottom()), (t.download, RX, 1.0, plot.y)]
            {
                for run in history.split(|(_, s)| s.gap).filter(|run| !run.is_empty()) {
                    let oldest_first = run.iter().rev();
                    let points: Vec<_> = oldest_first
                        .map(|(age, sample)| self.point(*age, sign * value(&sample.rate), step))
                        .collect();
                    // Straight lines, because a rounded curve shows speeds nobody measured.
                    let (first, last) = (points[0].0, points[points.len() - 1].0);
                    let mut area = points.clone();
                    area.extend([(last, zero), (first, zero)]);
                    self.canvas.gradient(area, color, (zero, 0.08), (end, 0.5));
                    self.canvas.polyline(&points, 1.6, color);
                    if points.len() == 1 {
                        self.canvas.circle(points[0], 2., color);
                    }
                }
            }
        }
        for steps in lines.into_iter().filter(|steps| *steps != 0.0) {
            // Labels sit inside the chart, on the side of the zero line.
            let line = if steps < 0.0 { line_y(steps) - 25.0 } else { line_y(steps) };
            self.axis_label(&self.units.axis_rate(step * f64::from(steps.abs())), line);
        }
        self.time_axis(paused);
    }

    /// Value of a gridline, readable on top of the chart.
    fn axis_label(&mut self, text: &str, line: f32) {
        let width = self.canvas.text_width(text, 11.0);
        let back = Rect::new(MARGIN - 6.0, line + 4.0, width + 12.0, 17.0);
        self.canvas.rounded_rect(back, 8.5, self.theme.surface, 0.75);
        self.label(text, (MARGIN, line + 12.5), 11.0, self.theme.muted, Align::Left);
    }

    fn time_axis(&mut self, paused: bool) {
        let (t, texts, plot) = (self.theme, self.texts, self.layout.plot);
        let middle = plot.x + plot.w / 2.0;
        let axis_y = plot.bottom() + 13.0;
        let minutes = self.span / 60.0;
        let start = fill(texts.minutes_ago, &[&minutes.to_string()]);
        let half = if minutes < 2.0 {
            fill(texts.seconds_ago, &[&(self.span / 2.0).to_string()])
        } else {
            fill(texts.minutes_ago, &[&self.units.number(&(minutes / 2.0).to_string())])
        };
        let mut end = texts.now.to_owned();
        let (start, half) = if let Some(offset) = self.offset {
            let ago = |age: f64| fill(texts.seconds_ago, &[&format!("{:.1}", offset + age)]);
            end = ago(0.);
            (ago(self.span), ago(self.span / 2.))
        } else {
            (start, half)
        };
        self.label(&start, (MARGIN, axis_y), 11.0, t.muted, Align::Left);
        self.label(&half, (middle, axis_y), 11.0, t.muted, Align::Center);
        self.label(&end, (plot.right() - MARGIN, axis_y), 11.0, t.muted, Align::Right);
        if self.offset.is_some() {
            // The entire chart remains a click target, including this button.
            self.button(self.return_button(), texts.return_to_live);
        } else if paused {
            let text = texts.paused;
            let width = self.button_width(text) + 12.0;
            let area = Rect::new(middle - width / 2.0, plot.y + 10.0, width, 28.0);
            self.canvas.rounded_rect(area, 14.0, t.raised, 1.0);
            self.label(text, (middle, area.y + 14.0), 12.0, t.text, Align::Center);
        }
    }

    fn return_button(&self) -> Rect {
        let plot = self.layout.plot;
        let width = self.button_width(self.texts.return_to_live);
        Rect::new(plot.x + (plot.w - width) / 2., plot.y + 10., width, 28.)
    }

    /// Latency over time. Moments without TCP traffic leave a gap.
    fn latency_chart(&mut self, series: &Series, paused: bool) {
        let (t, plot) = (self.theme, self.layout.plot);
        let history = series.recent(self.span, POINTS);
        let step = latency_step(&history);
        for steps in 0..=2u8 {
            let y = plot.bottom() - f32::from(steps) / 2.0 * plot.h;
            self.canvas.rect(Rect::new(plot.x, y, plot.w, 1.0), t.grid, 0.7);
        }
        let mut drawn = false;
        for run in runs(&history) {
            let points: Vec<_> =
                run.into_iter().map(|(age, value)| self.latency_point(age, value, step)).collect();
            let (first, last) = (points[0].0, points[points.len() - 1].0);
            let mut area = points.clone();
            area.extend([(last, plot.bottom()), (first, plot.bottom())]);
            self.canvas.gradient(area, t.latency, (plot.bottom(), 0.05), (plot.y, 0.5));
            self.canvas.polyline(&points, 1.6, t.latency);
            drawn = true;
        }
        if !drawn {
            let at = (plot.x + plot.w / 2.0, plot.y + plot.h / 2.0);
            self.label(self.texts.waiting_for_tcp, at, 13.0, t.muted, Align::Center);
        }
        for steps in 1..=2u8 {
            let line = plot.bottom() - f32::from(steps) / 2.0 * plot.h;
            self.axis_label(&self.units.axis_time(step * f64::from(steps)), line);
        }
        self.time_axis(paused);
    }

    fn latency_point(&self, age: f64, value: f64, step: f64) -> (f32, f32) {
        let plot = self.layout.plot;
        (self.time(age), plot.bottom() - (value / step) as f32 * plot.h / 2.0)
    }

    fn marker(&mut self, at: (f32, f32), color: Color) {
        self.canvas.circle(at, 6.0, self.theme.surface);
        self.canvas.circle(at, 4.0, color);
    }

    /// Crosshair and values for the moment under the pointer.
    pub fn chart_tooltip(
        &mut self,
        series: &Series,
        model: Option<&crate::model::Model>,
        drag: Option<f64>,
        switch: bool,
    ) {
        if self.view == View::Ports {
            return;
        }
        // Both the app and countries charts can have a switch. Keep the
        // tooltip clear of its physical position even in a mirrored layout.
        let (mut left, mut right) = (6., self.layout.plot.right() - 6.);
        if switch {
            let track = self.country_switch_areas().0;
            if self.canvas.mirror {
                left = self.canvas.flip(track).right() + 6.;
            } else {
                right = track.x - 6.;
            }
        }
        self.left_to_right(self.layout.plot, |frame, plot| {
            if let Some(start) = drag
                && let Some((x, _)) = frame.pointer
            {
                let x = x.clamp(plot.x, plot.right());
                let edge = frame.time(start);
                frame.canvas.rect(
                    Rect::new(x.min(edge), plot.y, (x - edge).abs(), plot.h),
                    frame.theme.accent,
                    0.2,
                );
            } else {
                frame.tooltip(series, model, (left, right));
            }
        });
    }

    fn tooltip(&mut self, series: &Series, model: Option<&crate::model::Model>, (left, right): (f32, f32)) {
        let (t, texts, units, plot) = (self.theme, self.texts, self.units, self.layout.plot);
        let Some((px, _)) = self.pointer.filter(|p| plot.contains(*p)) else { return };
        if self.offset.is_some() && self.hovers(self.return_button()) {
            return;
        }
        let wanted = f64::from((plot.right() - px) / plot.w) * self.span;
        let history = series.recent(self.span, POINTS);
        if history.iter().any(|(age, s)| s.gap && *age <= wanted && wanted < age + s.seconds) {
            return;
        }
        let away = |age: f64| (age - wanted).abs();
        let nearest = history.iter().min_by(|a, b| away(a.0).total_cmp(&away(b.0)));
        // Left of the curve there is nothing to explain.
        let Some(&(age, sample)) = nearest.filter(|(age, _)| away(*age) <= self.span / 30.0) else { return };
        if sample.gap {
            return;
        }
        let x = self.time(age);
        self.canvas.rect(Rect::new(x, plot.y, 1.0, plot.h), t.muted, 0.6);
        let mut lines = Vec::new();
        if self.view == View::Quality {
            if let Some(value) = sample.latency {
                self.marker(self.latency_point(age, value, latency_step(&history)), t.latency);
            }
            let text = sample.latency.map_or_else(|| texts.no_latency.into(), |value| units.time(value));
            lines.push((38.0, texts.latency, t.latency, text));
        } else {
            let (rate, step) = (sample.rate, axis_step(&history));
            let (down, up) = (self.point(age, rate.rx, step), self.point(age, -rate.tx, step));
            self.marker(up, t.upload);
            self.marker(down, t.download);
            lines.push((38.0, texts.download, t.download, units.rate(rate.rx)));
            lines.push((58.0, texts.upload, t.upload, units.rate(rate.tx)));
            if let Some(model) = model {
                let speeds = super::rows::speeds(model, |app| app.series.rate_during(age, sample.seconds));
                for (speed, name, _) in speeds.into_iter().take(3) {
                    lines.push((
                        38. + 20. * lines.len() as f32,
                        self.app_name(name),
                        t.muted,
                        units.rate(speed),
                    ));
                }
            }
            if let Some(value) = sample.latency {
                lines.push((38. + 20. * lines.len() as f32, texts.latency, t.latency, units.time(value)));
            }
        }

        let width = |line: &(f32, &str, Color, String)| {
            self.canvas.text_width(line.1, 12.0) + self.canvas.text_width(&line.3, 12.0) + 59.0
        };
        let widest =
            lines.iter().map(width).fold(168.0, f32::max).min(plot.w * 0.48).min((right - left).max(0.));
        if widest < 100. {
            return;
        }
        let size = (widest, 36.0 + 20.0 * lines.len() as f32);
        let x = if x + 14.0 + size.0 > right { x - 14.0 - size.0 } else { x + 14.0 };
        let card = Rect::new(x.clamp(left, (right - size.0).max(left)), plot.y + 6.0, size.0, size.1);
        self.card(card, 12.0);
        let when = match (age + self.offset.unwrap_or_default()).round() {
            0.0 => texts.now.to_owned(),
            age => fill(texts.seconds_ago, &[&age.to_string()]),
        };
        self.label(&when, (card.x + 14.0, card.y + 16.0), 11.0, t.muted, Align::Left);
        for (y, name, color, value) in lines {
            let y = card.y + y;
            self.canvas.circle((card.x + 18.0, y), 4.0, color);
            let name = self.canvas.elide(name, 12., card.w - 54. - self.canvas.text_width(&value, 12.));
            self.label(&name, (card.x + 29.0, y), 12.0, t.text, Align::Left);
            self.label(&value, (card.right() - 14.0, y), 12.0, t.text, Align::Right);
        }
    }

    /// A floating surface with a hairline around it.
    pub fn card(&mut self, area: Rect, radius: f32) {
        let border = Rect::new(area.x - 1.0, area.y - 1.0, area.w + 2.0, area.h + 2.0);
        self.canvas.rounded_rect(border, radius + 1.0, self.theme.grid, 1.0);
        self.canvas.rounded_rect(area, radius, self.theme.sheet, 1.0);
    }

    /// Small labels for the ways an app uses. Returns where they end.
    fn route_labels(&mut self, (mut x, y): (f32, f32), routes: &[Route]) -> f32 {
        for route in routes {
            let name = route_name(*route, self.texts);
            let area = Rect::new(x, y - 8.5, self.canvas.text_width(name, 10.5) + 14.0, 17.0);
            let (fill, color) = match route {
                Route::Vpn => (self.theme.tint, self.theme.on_tint),
                _ => (self.theme.raised, self.theme.muted),
            };
            self.canvas.rounded_rect(area, 8.5, fill, 1.0);
            self.label(name, (x + area.w / 2.0, y), 10.5, color, Align::Center);
            x = area.right() + 5.0;
        }
        x
    }

    /// Says how many ways a program was started, and shows or hides them. Returns
    /// where it ends.
    fn ways(&mut self, (x, y): (f32, f32), row: &Row<'_>, (ways, open): (usize, bool)) -> f32 {
        let t = self.theme;
        let number = ways.to_string();
        let area = Rect::new(x, y - 9.5, self.canvas.text_width(&number, 11.0) + 27.0, 19.0);
        // Easier to hit than it looks, but only where the list is.
        let (top, bottom) = (area.y - 6.0, area.bottom() + 6.0);
        let (top, bottom) = (top.max(self.layout.rows.y), bottom.min(self.layout.rows.bottom()));
        let target = Rect::new(area.x - 3.0, top, area.w + 6.0, bottom - top);
        let lit = open || self.hovers(target);
        self.canvas.rounded_rect(area, area.h / 2.0, if lit { t.grid } else { t.raised }, 1.0);
        let color = if lit { t.text } else { t.muted };
        self.label(&number, (area.x + 9.0, y), 11.0, color, Align::Left);
        let (x, tip) = (area.right() - 11.0, if open { -1.8 } else { 1.8 });
        self.canvas.polyline(&[(x - 3.2, y - tip), (x, y + tip), (x + 3.2, y - tip)], 1.5, color);
        if bottom > top {
            self.links.push((target, Link::Ways(row.name().to_owned())));
        }
        area.right() + 6.0
    }

    /// The list of apps. Those found through a connection say which one. While a
    /// VPN is used, each app says whether it goes through it. Returns the doubt about
    /// the app under the pointer.
    pub fn apps(
        &mut self,
        rows: &[Row<'_>],
        sort: (SortBy, bool),
        scroll: f32,
        uses_vpn: bool,
        origin: impl Fn(&Row<'_>) -> Option<Origin>,
    ) -> Option<Origin> {
        let mut doubt = None;
        let (t, texts, layout) = (self.theme, self.texts, self.layout);
        let minutes = if self.offset.is_some() {
            fill(texts.seconds, &[&format!("{:.1}", self.span)])
        } else {
            fill(texts.last_minutes, &[&(self.span / 60.0).to_string()])
        };
        self.table_header(texts.app, layout.middle.map(|column| (column, minutes.as_str())), sort);
        if self.view == View::Traffic {
            self.groups(Group::Apps, sort);
        }
        self.canvas.clip(layout.rows);
        for (index, entry) in visible(rows, ROW, scroll, layout.rows) {
            let app = &*entry.app;
            let row = layout.row(index, ROW, scroll);
            let y = row.y + row.h / 2.0;
            let hovered = self.highlight(row, index, true);
            let is_below = entry.place == Place::Below;
            if is_below {
                // A line from the icon of the program along all of its ways.
                self.canvas.rect(Rect::new(row.x + 19.5, row.y, 1.0, row.h), t.grid, 1.0);
            } else {
                let icon = Rect::new(row.x + 9.0, y - 11.0, 22.0, 22.0);
                self.app_icon(icon, entry.name(), app.path());
                if self.pinned.contains(entry.name()) {
                    self.canvas.circle((icon.x - 4., y), 2.5, t.accent);
                }
                let origin = origin(entry);
                self.origin_mark(icon, origin.as_ref());
                if hovered {
                    doubt = origin.filter(Origin::is_doubtful);
                }
            }
            let x = row.x + 41.0;
            let routes = if uses_vpn && !self.privacy { app.routes() } else { Vec::new() };
            let labels =
                routes.iter().map(|route| self.canvas.text_width(route_name(*route, texts), 10.5) + 19.0);
            let labels = labels.sum::<f32>();
            let via = entry.starters.as_ref().map(|starters| fill(texts.via, &[starters]));
            // The program is named above it.
            let name = via.as_deref().filter(|_| is_below).unwrap_or_else(|| self.app_name(entry.name()));
            let button = if matches!(entry.place, Place::Above { .. }) { 48.0 } else { 0.0 };
            let name = self.canvas.elide(name, 13.0, layout.name_width() - labels - button);
            self.label(&name, (x, y), 13.0, t.text, Align::Left);
            let mut end = x + self.canvas.text_width(&name, 13.0) + 8.0;
            if let Place::Above { ways, open } = entry.place {
                end = self.ways((end, y), entry, (ways, open));
            }
            let end = self.route_labels((end, y), &routes);
            let detail = match &entry.found {
                Match::Name => via.filter(|_| !is_below),
                Match::Connection(remote, _) => {
                    let connection = app.connections.get(remote).cloned().unwrap_or_default();
                    Some(fill(texts.to, &[&self.describe(*remote, &connection).title]))
                }
            };
            if let Some(detail) = detail {
                let room = layout.name_width() - (end - x);
                if room > 40.0 {
                    let detail = self.canvas.elide(&detail, 12.0, room);
                    self.label(&detail, (end, y), 12.0, t.muted, Align::Left);
                }
            }
            if let Some(column) = layout.middle {
                let area = Rect::new(column.x, y - 12.0, column.w, 24.0);
                self.left_to_right(area, |frame, area| frame.small_chart(area, &app.series));
            }
            self.numbers(y, app.series.rate, app.series.total, &app.series.quality);
        }
        self.canvas.clip_none();
        self.scrollbar(layout.rows, layout.max_scroll(rows.len(), ROW), scroll);
        doubt
    }

    /// Switch between apps, countries and networks, at the place of the first
    /// column's name. Clicking the current one sorts by name.
    fn groups(&mut self, current: Group, sort: (SortBy, bool)) {
        const SPACE: f32 = 20.0;
        const ARROW: f32 = 13.0;
        let (t, texts, header) = (self.theme, self.texts, self.layout.column(SortBy::Name));
        let names = [(Group::Apps, texts.apps), (Group::Countries, texts.countries)];
        let names = names.into_iter().chain([(Group::Networks, texts.networks)]);
        let by_name = (sort.0 == SortBy::Name).then_some(sort.1);
        // Covers the name that is there already.
        let end = self.layout.middle.map_or(header.right(), |column| column.x);
        self.canvas.rounded_rect(
            Rect { x: header.x + 2.0, w: end - header.x - 2.0, ..header },
            10.0,
            t.sheet,
            1.0,
        );
        let names: Vec<_> =
            names.map(|(group, name)| (group, name, self.canvas.text_width(name, 12.0))).collect();
        let arrow = if by_name.is_some() { ARROW } else { 0.0 };
        let all = names.iter().map(|(.., width)| width + SPACE).sum::<f32>() + arrow;
        let room = end - header.x - 12.0;
        let fit = ((room - 3.0 * SPACE - arrow) / (all - 3.0 * SPACE - arrow)).min(1.0);
        let mut x = header.x + 4.0;
        let track = Rect::new(x, header.y + 4.0, all.min(room), header.h - 8.0);
        self.canvas.rounded_rect(track, track.h / 2.0, t.raised, 1.0);
        for (group, name, width) in names {
            let chosen = group == current;
            let width = width * fit;
            let area = Rect::new(x, track.y, width + SPACE + if chosen { arrow } else { 0.0 }, track.h);
            if chosen {
                let inner = Rect::new(area.x + 2.0, area.y + 2.0, area.w - 4.0, area.h - 4.0);
                self.canvas.rounded_rect(inner, inner.h / 2.0, t.tab, 1.0);
            }
            let color = if chosen || self.hovers(area) { t.text } else { t.muted };
            let y = area.y + area.h / 2.0;
            let name = self.canvas.elide(name, 12.0, width + 1.0);
            self.label(&name, (area.x + SPACE / 2.0, y), 12.0, color, Align::Left);
            if let Some(descending) = by_name.filter(|_| chosen) {
                self.sort_arrow((area.x + SPACE / 2.0 + width + 8.0, y), descending, color);
            }
            self.links.push((area, Link::Group(group)));
            x = area.right();
        }
    }

    /// Where the countries view switches between its chart and its map.
    pub(super) fn country_switch_areas(&self) -> (Rect, Rect, Rect) {
        let (texts, plot) = (self.texts, self.layout.plot);
        let width = |name: &str| self.canvas.text_width(name, 11.5) + 22.0;
        let (chart, map) = (width(texts.chart), width(texts.map));
        let extra = (108. - chart - map).max(0.) / 2.;
        let (chart, map) = (chart + extra, map + extra);
        let track = Rect::new(
            self.layout.width - MARGIN - (chart + map + 4.0),
            plot.y + 8.0,
            chart + map + 4.0,
            28.0,
        );
        let chart = Rect::new(track.x + 2.0, track.y + 2.0, chart, track.h - 4.0);
        let map = Rect::new(chart.right(), track.y + 2.0, map, track.h - 4.0);
        (track, chart, map)
    }

    /// Whether a point is on the chart/map switch.
    pub fn on_country_switch(&self, point: (f32, f32)) -> bool {
        self.country_switch_areas().0.contains(point)
    }

    /// Draws the chart/map switch over the plot, after the chart and its tooltip.
    pub fn country_switch(&mut self, map_shown: bool) {
        let (track, chart, map) = self.country_switch_areas();
        let (t, texts) = (self.theme, self.texts);
        // Cover the inset around the segments so the map cannot receive the click.
        self.links.push((track, Link::CountrySwitchBackground));
        self.canvas.rounded_rect(track, track.h / 2.0, t.raised, 1.0);
        for (area, name, chosen, link) in [
            (chart, texts.chart, !map_shown, Link::CountryMap(false)),
            (map, texts.map, map_shown, Link::CountryMap(true)),
        ] {
            if chosen {
                self.canvas.rounded_rect(area, area.h / 2.0, t.tab, 1.0);
            }
            let color = if chosen || self.hovers(area) { t.text } else { t.muted };
            let at = (area.x + area.w / 2.0, area.y + area.h / 2.0);
            self.label(name, at, 11.5, color, Align::Center);
            self.links.push((area, link));
        }
    }

    fn zoom_track(&self, switch: Rect) -> Rect {
        if self.layout.plot.h < 74. {
            Rect::new(switch.x - 118., switch.y, 112., switch.h)
        } else {
            Rect::new(switch.x, switch.bottom() + 6., switch.w, switch.h)
        }
    }

    pub fn zoom_controls(&mut self, factor: f32) {
        let track = self.zoom_track(self.country_switch_areas().0);
        let t = self.theme;
        self.canvas.rounded_rect(track, 14., t.raised, 1.);
        let scale = if factor.fract() == 0. { format!("{factor}×") } else { format!("{factor:.1}×") };
        let side = (track.w - 48.) / 2.;
        for (offset, width, action, label, enabled) in [
            (0., side, ZoomAction::Out, "−", factor > 1.),
            (side, 48., ZoomAction::Reset, scale.as_str(), factor > 1.),
            (side + 48., side, ZoomAction::In, "+", factor < Zoom::MAX),
        ] {
            let area = Rect::new(track.x + offset, track.y, width, track.h);
            let hovered = enabled && self.hovers(area);
            if hovered {
                let inset = Rect::new(area.x + 2., area.y + 2., area.w - 4., area.h - 4.);
                self.canvas.rounded_rect(inset, 12., t.tab, 1.);
            }
            let center = (area.x + area.w / 2., area.y + area.h / 2.);
            let reset = action == ZoomAction::Reset;
            let label = if reset && hovered { "1×" } else { label };
            self.label(
                label,
                center,
                if reset { 12. } else { 17. },
                if enabled { t.text } else { t.muted },
                Align::Center,
            );
            // Even at a limit, consume the click instead of opening a country underneath.
            self.links.push((area, Link::MapZoom(action)));
        }
    }

    /// Where the traffic goes. `sum` is that of all rows, also of those that are
    /// not shown.
    pub fn destinations(
        &mut self,
        group: Option<Group>,
        rows: &[(Destination, Flow)],
        sum: u64,
        sort: (SortBy, bool),
        scroll: f32,
        mapping: Option<MapView>,
    ) {
        let (t, texts, layout) = (self.theme, self.texts, self.layout);
        let first = if group.is_none() { texts.countries } else { "" };
        self.table_header(first, layout.middle.map(|column| (column, texts.share)), sort);
        if let Some(group) = group {
            self.groups(group, sort);
        }
        let pointer_row = self
            .pointer
            .filter(|point| layout.rows.contains(*point))
            .and_then(|point| layout.row_at(point, ROW, scroll))
            .filter(|index| *index < rows.len());
        let map = mapping.map(|view| {
            let track = self.country_switch_areas().0;
            let controls = self.zoom_track(track);
            let filters = self.direction_track(controls);
            let left = track.x.min(controls.x).min(filters.x);
            let avoid = Rect::new(left, track.y, track.right() - left, filters.bottom() - track.y);
            let avoid = if self.canvas.mirror { self.canvas.flip(avoid) } else { avoid };
            self.destination_map(rows, view, pointer_row, avoid, None)
        });
        self.canvas.clip(layout.rows);
        for (index, (destination, flow)) in visible(rows, ROW, scroll, layout.rows) {
            let row = layout.row(index, ROW, scroll);
            let y = row.y + row.h / 2.0;
            let hovered =
                pointer_row == Some(index) || map.as_ref().is_some_and(|map| map.hovered == Some(index));
            if self.cursor == Some(index) {
                self.canvas.rounded_rect(row, 10.0, t.tint, 1.0);
            } else if hovered {
                self.canvas.rounded_rect(row, 10.0, t.raised, 0.7);
            }
            let destination = if self.privacy { &Destination::Unknown } else { destination };
            let name = if self.privacy {
                texts.privacy_hidden
            } else {
                destination_name(destination, self.language)
            };
            let flag = Rect::new(row.x + 9.0, y - 7.0, 22.0, 14.0);
            match destination {
                Destination::Country(country) => self.canvas.image(flag, &country.flag()),
                Destination::Network(_) => {
                    self.app_icon(Rect::new(row.x + 9.0, y - 11.0, 22.0, 22.0), name, "");
                }
                Destination::LocalNetwork => self.no_flag(flag, true),
                Destination::NoCountry | Destination::NoNetwork | Destination::Unknown => {
                    self.no_flag(flag, false)
                }
            }
            let part = flow.total.sum() as f64 / sum.max(1) as f64;
            let share = self.units.share(part);
            let detail = match destination {
                Destination::Network(network) => format!("AS{}", network.number),
                _ => String::new(),
            };
            // Narrow windows have no column for the share.
            let detail = if layout.middle.is_none() { share.clone() } else { detail };
            let x = row.x + 41.0;
            let taken = self.canvas.text_width(&detail, 12.0) + 8.0;
            let name = self.canvas.elide(name, 13.0, layout.name_width() - taken);
            self.label(&name, (x, y), 13.0, t.text, Align::Left);
            let end = x + self.canvas.text_width(&name, 13.0) + 8.0;
            self.label(&detail, (end, y), 12.0, t.muted, Align::Left);
            if let Some(column) = layout.middle {
                const NUMBER: f32 = 44.0;
                let bar = Rect::new(column.x, y - 3.0, column.w - NUMBER, 6.0);
                self.canvas.rounded_rect(bar, 3.0, t.grid, 1.0);
                let filled = Rect { w: (bar.w * part.min(1.0) as f32).max(3.0), ..bar };
                self.canvas.rounded_rect(filled, 3.0, t.accent, 1.0);
                self.label(&share, (column.right(), y), 12.0, t.muted, Align::Right);
            }
            self.numbers(y, flow.rate, flow.total, &Quality::default());
        }
        self.canvas.clip_none();
        self.scrollbar(layout.rows, layout.max_scroll(rows.len(), ROW), scroll);
        if let Some((map, view)) = map.zip(mapping) {
            self.destination_strip(rows, view, map.focus);
        }
    }

    /// Programs that wait for connections. Those with traffic lead to it.
    pub fn ports(&mut self, rows: &[(&OpenPort, bool)], sort: (SortBy, bool), scroll: f32) {
        let (t, texts, layout) = (self.theme, self.texts, self.layout);
        self.table_header(texts.app, None, sort);
        self.canvas.clip(layout.rows);
        let ends = [SortBy::Port, SortBy::Reach].map(|column| layout.column(column).right() - 8.0);
        let room = layout.column(SortBy::Port).x - layout.rows.x - 54.0;
        for (index, (open, leads)) in visible(rows, ROW, scroll, layout.rows) {
            let row = layout.row(index, ROW, scroll);
            let y = row.y + row.h / 2.0;
            self.highlight(row, index, *leads);
            self.app_icon(Rect::new(row.x + 9.0, y - 11.0, 22.0, 22.0), &open.app.name, &open.path);
            let x = row.x + 41.0;
            let name = self.canvas.elide(self.app_name(&open.app.name), 13.0, room);
            self.label(&name, (x, y), 13.0, t.text, Align::Left);
            let used = self.canvas.text_width(&name, 13.0) + 8.0;
            if room - used > 40.0 {
                let via = open.app.starters().map(|starters| fill(texts.via, &[&starters]));
                let parts = [open.process_label(), via].into_iter().flatten().collect::<Vec<_>>();
                let detail = self.canvas.elide(&parts.join(" · "), 12.0, room - used);
                self.label(&detail, (x + used, y), 12.0, t.muted, Align::Left);
            }
            let port = if self.privacy { "•••".into() } else { open.port.to_string() };
            self.label(&port, (ends[0], y), 13.0, t.text, Align::Right);
            let (reach, color) = match open.reach {
                Reach::Network => (texts.your_network, t.text),
                Reach::ThisComputer => (texts.this_computer, t.muted),
            };
            self.label(reach, (ends[1], y), 13.0, color, Align::Right);
            if open.reach == Reach::Network {
                let x = ends[1] - self.canvas.text_width(reach, 13.0) - 11.0;
                self.canvas.circle((x, y), 3.5, t.fair);
            }
        }
        self.canvas.clip_none();
        self.scrollbar(layout.rows, layout.max_scroll(rows.len(), ROW), scroll);
    }

    /// Shows when an app was active. Each has its own scale; the numbers next to
    /// it tell how much it was.
    pub fn small_chart(&mut self, area: Rect, series: &Series) {
        let history = series.recent(self.span, (area.w / POINT_WIDTH) as usize);
        if self.view == View::Quality {
            return self.small_latency_chart(area, &history);
        }
        let zero = area.y + area.h * ABOVE;
        self.canvas.rect(Rect::new(area.x, zero, area.w, 1.0), self.theme.grid, 1.0);
        let step = axis_peak(&history);
        if step <= 0.0 {
            return;
        }
        for (color, value, sign) in [(self.theme.upload, TX, -1.0), (self.theme.download, RX, 1.0)] {
            let x = |age: f64| (area.right() - (age / self.span) as f32 * area.w).max(area.x);
            let mut outline = vec![(area.right(), zero)];
            for (age, sample) in &history {
                let y = zero - sign * (value(&sample.rate) / step) as f32 * area.h * (ABOVE / 2.0);
                outline.extend([(x(*age), y), (x(age + sample.seconds) + 0.6, y)]);
            }
            let end = outline[outline.len() - 1].0;
            outline.push((end, zero));
            self.canvas.polygon(outline, color, 1.0);
        }
    }

    fn small_latency_chart(&mut self, area: Rect, history: &[(f64, Sample)]) {
        let area = Rect::new(area.x, area.y + 2.0, area.w, area.h - 6.0);
        self.canvas.rect(Rect::new(area.x, area.bottom(), area.w, 1.0), self.theme.grid, 1.0);
        let highest = highest_latency(history);
        for run in runs(history) {
            let points: Vec<_> = run
                .into_iter()
                .map(|(age, value)| {
                    let x = (area.right() - (age / self.span) as f32 * area.w).max(area.x);
                    (x, area.bottom() - (value / highest) as f32 * (area.h - 2.0))
                })
                .collect();
            self.canvas.polyline(&points, 1.5, self.theme.latency);
        }
    }

    /// In place of a flag: a house for devices nearby, or a question mark.
    fn no_flag(&mut self, area: Rect, is_local: bool) {
        let t = self.theme;
        self.canvas.rounded_rect(area, 3.0, t.raised, 1.0);
        let (x, y) = (area.x + area.w / 2.0, area.y + area.h / 2.0);
        if is_local {
            self.canvas.polygon(vec![(x - 5.6, y + 0.2), (x, y - 5.0), (x + 5.6, y + 0.2)], t.muted, 1.0);
            self.canvas.rect(Rect::new(x - 3.6, y, 7.2, 4.6), t.muted, 1.0);
            self.canvas.rect(Rect::new(x - 1.1, y + 1.6, 2.2, 3.0), t.raised, 1.0);
        } else {
            self.label("?", (x, y), bold(10.0), t.muted, Align::Center);
        }
    }

    /// Where one app is connected to.
    pub fn connections(&mut self, rows: &[(Option<Remote>, &Connection)], sort: (SortBy, bool), scroll: f32) {
        let (t, texts, layout) = (self.theme, self.texts, self.layout);
        let addresses = layout.address_column();
        self.table_header(texts.connected_to, addresses.map(|column| (column, texts.address)), sort);
        let end = addresses.map_or(layout.column(SortBy::Download).x, |column| column.x);
        let x = layout.rows.x + 44.0;
        let width = end - x - 12.0;
        self.canvas.clip(layout.rows);
        for (index, (remote, connection)) in visible(rows, CONNECTION_ROW, scroll, layout.rows) {
            let row = layout.row(index, CONNECTION_ROW, scroll);
            self.highlight(row, index, false);
            let remote = remote.filter(|_| !self.privacy);
            let Description { title, detail, country } = self.describe(remote, connection);
            let flag = Rect::new(row.x + 10.0, row.y + row.h / 2.0 - 7.0, 22.0, 14.0);
            match country {
                Some(country) => self.canvas.image(flag, &country.flag()),
                None => self.no_flag(flag, remote.is_some_and(|remote| geo::is_local(remote.address))),
            }
            let (first, second) = (row.y + 15.0, row.y + 32.0);
            let mut lines = vec![(x, width, title, detail, false)];
            let readable = remote.is_some_and(|remote| remote.is_readable());
            if let Some(remote) = remote {
                let route = connection.route.map(|route| route_name(route, texts));
                match addresses {
                    Some(column) => {
                        let protocol = remote.protocol.to_string();
                        let port = if remote.port == 0 {
                            fill(texts.port, &[&protocol, texts.unknown_value])
                        } else {
                            fill(texts.port, &[&protocol, &remote.port.to_string()])
                        };
                        let port = route.map_or_else(|| port.clone(), |route| format!("{port}, {route}"));
                        let port = if readable { format!("{}, {port}", texts.not_encrypted) } else { port };
                        lines.push((column.x, column.w, remote.address.to_string(), port, readable));
                    }
                    None if lines[0].3.is_empty() => lines[0].3 = remote.to_string(),
                    // The end may not fit, and the address matters more.
                    None => lines[0].3 = format!("{remote}, {}", lines[0].3),
                }
                if let (None, Some(route)) = (addresses, route) {
                    lines[0].3 = format!("{route}, {}", lines[0].3);
                }
                if addresses.is_none() && readable {
                    (lines[0].3, lines[0].4) = (format!("{}, {}", texts.not_encrypted, lines[0].3), true);
                }
            }
            for (x, width, title, detail, marked) in lines {
                let title = self.canvas.elide(&title, 13.0, width);
                let y = if detail.is_empty() { row.y + row.h / 2.0 } else { first };
                self.label(&title, (x, y), 13.0, t.text, Align::Left);
                let space = if marked { 10.0 } else { 0.0 };
                if marked {
                    self.canvas.circle((x + 3.0, second), 3.0, t.fair);
                }
                let detail = self.canvas.elide(&detail, 11.0, width - space);
                self.label(&detail, (x + space, second), 11.0, t.muted, Align::Left);
            }
            if width > 60. {
                self.left_to_right(Rect::new(x, row.bottom() - 3., width, 2.), |frame, area| {
                    let step = area.w / 60.;
                    frame.canvas.rect(area, t.grid, 0.35);
                    for i in 0..60 {
                        if connection.activity & (1u64 << i) != 0 {
                            frame.canvas.rect(
                                Rect::new(area.right() - (i + 1) as f32 * step, area.y, step, area.h),
                                t.accent,
                                0.9,
                            );
                        }
                    }
                });
            }
            self.numbers(row.y + row.h / 2.0, connection.rate, connection.total, &connection.quality);
        }
        self.canvas.clip_none();
        self.scrollbar(layout.rows, layout.max_scroll(rows.len(), CONNECTION_ROW), scroll);
    }

    /// What to call the other end. The site says more than the network it is in,
    /// but one address can serve many sites, so the network stays visible.
    fn describe(&self, remote: Option<Remote>, connection: &Connection) -> Description {
        let site = connection.site.as_deref();
        let named = |title: &str| Description { title: title.into(), detail: String::new(), country: None };
        if self.privacy {
            return named(self.texts.privacy_hidden);
        }
        let Some(remote) = remote else {
            let mut row = named(self.texts.unknown_address);
            row.detail = self.texts.peer_unavailable.to_owned();
            if !connection.udp_without_peer.is_zero() {
                let bytes = self.units.bytes(connection.udp_without_peer.sum() as f64);
                row.detail = format!("UDP · {bytes} · {}", row.detail);
            }
            return row;
        };
        if geo::is_local(remote.address) {
            let local = self.texts.local_network;
            let detail = if site.is_some() { local.to_owned() } else { String::new() };
            return Description { detail, ..named(site.unwrap_or(local)) };
        }
        let geo::Place { country, network } = geo::place(remote.address);
        let name = network.map(|network| network.name.to_owned());
        let (title, network_name) = match (site, name) {
            (Some(site), name) => (site.to_owned(), name),
            (None, Some(name)) => (name, None),
            (None, None) => (remote.address.to_string(), None),
        };
        let details = [
            network_name,
            country.map(|country| country.name(self.language).to_owned()),
            network.map(|network| format!("AS{}", network.number)),
        ];
        let mut details: Vec<String> = details.into_iter().flatten().collect();
        if self.language.is_rtl() {
            details = details.iter().map(|text| isolate(text)).collect();
        }
        Description { title, detail: details.join(", "), country }
    }

    fn table_header(&mut self, first: &str, middle: Option<(Rect, &str)>, sort: (SortBy, bool)) {
        self.canvas.rounded_rect(self.layout.sheet, 16.0, self.theme.sheet, 1.0);
        for (column, name) in self.view.columns(self.texts) {
            let name = if column == SortBy::Name { first } else { name };
            let name = if column == SortBy::Total && self.offset.is_some() {
                self.texts.selected_range
            } else {
                name
            };
            self.column_header(column, name, (sort.0 == column).then_some(sort.1));
        }
        if let Some((column, name)) = middle {
            let header = self.layout.table_header;
            let at = (column.x, header.y + header.h / 2.0);
            let name = self.canvas.elide(name, 12.0, column.w);
            self.label(&name, at, 12.0, self.theme.muted, Align::Left);
        }
    }

    pub fn inactive_apps(&mut self) {
        self.empty_list(self.texts.active_only, "");
        let rows = self.layout.rows;
        let width = self.button_width(self.texts.show_all_apps);
        let y = rows.y + (rows.h / 2.).min(82.);
        let button = Rect::new((self.layout.width - width) / 2., y, width, 26.);
        self.button(button, self.texts.show_all_apps);
        self.links.push((button, Link::ShowAllApps));
    }

    /// Says why the list is empty and what to do about it.
    pub fn empty_list(&mut self, title: &str, help: &str) {
        let rows = self.layout.rows;
        let (x, y) = (self.layout.width / 2.0, rows.y + (rows.h / 2.0 - 12.0).min(70.0));
        let title = self.canvas.elide(title, bold(14.0), rows.w - 40.0);
        self.label(&title, (x, y), bold(14.0), self.theme.text, Align::Center);
        for (index, line) in self.canvas.wrap(help, 12.0, rows.w - 40.0).iter().enumerate() {
            let y = y + 22.0 + index as f32 * 17.0;
            self.label(line, (x, y), 12.0, self.theme.muted, Align::Center);
        }
    }

    fn numbers(&mut self, y: f32, rate: Rate, total: Traffic, quality: &Quality) {
        let units = self.units;
        let optional = |column, value: Option<f64>, format: fn(&Format, f64) -> String| {
            (column, value.map_or_else(|| "–".into(), |value| format(&units, value)), value.is_none())
        };
        // Most rows are quiet most of the time. A dash lets the busy ones stand out.
        let speed = |rate: f64| Some(rate).filter(|rate| *rate >= 1.0);
        let cells = match self.view {
            View::Traffic => [
                optional(SortBy::Download, speed(rate.rx), Format::rate),
                optional(SortBy::Upload, speed(rate.tx), Format::rate),
                (SortBy::Total, units.bytes(total.sum() as f64), false),
            ],
            View::Quality => [
                optional(SortBy::Latency, quality.latency(), Format::time),
                optional(SortBy::Variation, quality.variation(), Format::time),
                optional(SortBy::Resent, quality.resent(), Format::share),
            ],
            View::Ports => return,
        };
        for (column, text, quiet) in cells {
            let color = if quiet { self.theme.muted } else { self.theme.text };
            let at = (self.layout.column(column).right() - 8.0, y);
            self.label(&text, at, 13.0, color, Align::Right);
        }
    }

    fn column_header(&mut self, column: SortBy, name: &str, sorted: Option<bool>) {
        let cell = self.layout.column(column);
        let y = cell.y + cell.h / 2.0;
        let active = sorted.is_some() || self.hovers(cell);
        let color = if active { self.theme.text } else { self.theme.muted };
        let (x, align) = if column == SortBy::Name {
            (cell.x + 10.0, Align::Left)
        } else {
            (cell.right() - 8.0, Align::Right)
        };
        let name = &self.canvas.elide(name, 12.0, cell.w - 16.0);
        self.label(name, (x, y), 12.0, color, align);
        if let Some(descending) = sorted {
            let width = self.canvas.text_width(name, 12.0);
            let x = if align == Align::Left { x + width + 7.5 } else { x - width - 7.5 };
            self.sort_arrow((x, y), descending, color);
        }
    }

    fn sort_arrow(&mut self, (x, y): (f32, f32), descending: bool, color: Color) {
        let tip = if descending { 2.5 } else { -2.5 };
        self.canvas.polygon(vec![(x - 3.5, y - tip), (x + 3.5, y - tip), (x, y + tip)], color, 1.0);
    }

    pub fn scrollbar(&mut self, rows: Rect, max: f32, scroll: f32) {
        if max > 0.0 {
            let height = (rows.h * rows.h / (rows.h + max)).max(24.0).min(rows.h);
            let y = rows.y + (rows.h - height) * (scroll / max);
            self.canvas.rounded_rect(
                Rect::new(rows.right() + 1.0, y, 4.0, height),
                2.0,
                self.theme.neutral,
                0.6,
            );
        }
    }

    /// Round button with a gear.
    fn settings_button(&mut self) {
        self.gear(self.layout.settings_button());
    }

    pub fn gear(&mut self, button: Rect) {
        let t = self.theme;
        let (x, y) = (button.x + button.w / 2.0, button.y + button.h / 2.0);
        let fill = if self.hovers(button) { t.grid } else { t.raised };
        self.canvas.circle((x, y), button.w / 2.0, fill);
        for tooth in 0..8u8 {
            let (sin, cos) = (f32::from(tooth) * std::f32::consts::FRAC_PI_4).sin_cos();
            self.canvas.polyline(
                &[(x + cos * 4.0, y + sin * 4.0), (x + cos * 6.6, y + sin * 6.6)],
                2.4,
                t.text,
            );
        }
        self.canvas.circle((x, y), 5.0, t.text);
        self.canvas.circle((x, y), 2.2, fill);
    }

    /// Round button with a small window inside a large one.
    fn small_window_button(&mut self) {
        let (t, button) = (self.theme, self.layout.small_window_button());
        let (x, y) = (button.x + button.w / 2.0, button.y + button.h / 2.0);
        let fill = if self.hovers(button) { t.grid } else { t.raised };
        self.canvas.circle((x, y), button.w / 2.0, fill);
        self.canvas.rounded_rect(Rect::new(x - 6.5, y - 5.0, 13.0, 10.0), 2.4, t.text, 1.0);
        self.canvas.rounded_rect(Rect::new(x - 5.1, y - 3.6, 10.2, 7.2), 1.2, fill, 1.0);
        self.canvas.rounded_rect(Rect::new(x - 0.6, y - 0.6, 5.0, 3.6), 0.8, t.text, 1.0);
    }

    /// Describe only the topmost icon under the pointer.
    pub fn button_names(&mut self, has_search: bool, open: &std::collections::BTreeSet<String>) {
        let Some(pointer) = self.pointer else { return };
        let layout = self.layout;
        if has_search && layout.search_clear().contains(pointer) {
            self.button_tip(layout.search_clear(), self.texts.clear_search_hint);
            return;
        }
        if let Some((button, link)) = self.links.iter().rev().find(|(area, _)| area.contains(pointer)) {
            let name = match link {
                Link::CloseAlert(_) | Link::DismissUpdate => self.texts.close,
                Link::Ways(app) if open.contains(app) => self.texts.collapse_app,
                Link::Ways(_) => self.texts.expand_app,
                _ => return,
            };
            self.button_tip(*button, name);
            return;
        }
        if !layout.footer.contains(pointer) {
            return;
        }
        let about = match self.newer {
            Some(news) => news.headline(self.texts),
            None => fill(self.texts.about, &[TITLE]),
        };
        let names = [
            (layout.small_window_button(), self.texts.small_window),
            (layout.settings_button(), self.texts.settings),
            (layout.about_button(), about.as_str()),
        ];
        if let Some((button, name)) = names.into_iter().find(|(area, _)| self.hovers(*area)) {
            self.button_tip(button, name);
        }
    }

    fn button_tip(&mut self, button: Rect, name: &str) {
        let name = self.canvas.elide(name, 12., self.layout.width - 46.);
        let width = self.canvas.text_width(&name, 12.0) + 22.0;
        let x = (button.x + (button.w - width) / 2.0).clamp(12., (self.layout.width - 12. - width).max(12.));
        let y = if button.y < 40. { button.bottom() + 7. } else { button.y - 33. };
        let card = Rect::new(x, y, width, 26.0);
        self.card(card, 8.0);
        self.label(&name, (x + width / 2.0, card.y + 13.0), 12.0, self.theme.text, Align::Center);
    }

    /// `offer` is the label of a button that opens the settings.
    pub fn footer(
        &mut self,
        notice: Option<Notice>,
        left: &str,
        right: &str,
        offer: Option<&str>,
        insights: bool,
    ) {
        let (t, footer) = (self.theme, self.layout.footer);
        self.settings_button();
        self.small_window_button();
        let button = self.layout.about_button();
        let center = (button.x + button.w / 2.0, button.y + button.h / 2.0);
        self.canvas.circle(center, button.w / 2.0, if self.hovers(button) { t.grid } else { t.raised });
        self.label("i", center, bold(12.0), t.text, Align::Center);
        if self.newer.is_some() {
            let dot = (center.0 + 8.0, center.1 - 8.0);
            self.canvas.circle(dot, 5.5, t.surface);
            self.canvas.circle(dot, 4.0, t.accent);
        }

        let y = footer.y + footer.h / 2.0 + 0.5;
        let end = self.layout.footer_end();
        let Some(notice) = notice else {
            self.label(left, (MARGIN, y), 12.0, t.muted, Align::Left);
            let start = MARGIN + self.canvas.text_width(left, 12.0) + 16.0;
            let mut end = end;
            if insights {
                let button = self.layout.footer_button(self.button_width(self.texts.insights));
                if button.x > start {
                    self.button(button, self.texts.insights);
                    self.links.push((button, Link::Insights));
                    end = button.x - 12.;
                }
            }
            if let Some(offer) = offer {
                let mut button = self.layout.footer_button(self.button_width(offer));
                button.x = end - button.w;
                if button.x > start {
                    self.button(button, offer);
                    self.links.push((button, Link::Settings));
                }
                return;
            }
            let right = self.canvas.elide(right, 12.0, (end - start).max(0.));
            self.label(&right, (end, y), 12.0, t.muted, Align::Right);
            return;
        };
        let mut room = end - MARGIN;
        if let Some(action) = notice.action(self.texts) {
            let width = self.button_width(action);
            self.button(self.layout.footer_button(width), action);
            room -= width + 12.0;
        }
        let mut message = notice.text(self.texts).to_owned();
        if notice == Notice::ConnectionLost
            && let Some(moment) = self.last_sample
        {
            message =
                format!("{}  ·  {}", fill(self.texts.last_sample, &[&super::timestamp(moment)]), message);
        }
        let text = self.canvas.elide(&message, 12.0, room);
        self.label(&text, (MARGIN, y), 12.0, t.text, Align::Left);
    }

    /// Non-modal, below network alerts in priority. Only the About card can initiate an upgrade.
    pub fn update_notice(&mut self, news: News, visible: bool) {
        let t = self.theme;
        // Keep the close target stationary as the installer changes state.
        let width = (self.layout.width - 32.).clamp(100., 360.);
        let label = self.canvas.elide(&news.headline(self.texts), bold(13.), width - 74.);
        let y = self.layout.footer.y - 34.;
        let card = Rect::new((self.layout.width - width) / 2., y - 21., width, 42.);
        // Don't place a newly arrived banner over a control under the pointer.
        if !visible && self.hovers(card) {
            return;
        }
        self.card(card, 14.);
        let close = Rect::new(card.right() - 34., y - 14., 28., 28.);
        let color = if news.install == Some(Install::Failed) { t.poor } else { t.accent };
        self.canvas.circle((card.x + 17., y), 4., color);
        let text = if self.hovers(card) && !self.hovers(close) { t.on_tint } else { t.text };
        self.label(&label, (card.x + 31., y), bold(13.), text, Align::Left);
        self.cross((close.x + 14., y), if self.hovers(close) { t.text } else { t.muted });
        self.links.push((card, Link::UpdateDetails));
        self.links.push((close, Link::DismissUpdate));
    }

    pub fn about(&mut self, news: Option<News>) {
        let more = News::height(news);
        let (t, texts, card) = (self.theme, self.texts, self.layout.about_card(more));
        self.canvas.rect(Rect::new(0.0, 0.0, self.layout.width, self.layout.footer.bottom()), t.surface, 0.8);
        self.card(card, 20.0);

        let center = card.x + card.w / 2.0;
        icon::draw(self.canvas, (center - 40.0, card.y + 18.0), 80.0, 1.0);
        self.label(TITLE, (center, card.y + 118.0), bold(20.0), t.text, Align::Center);
        let version = fill(texts.version, &[env!("CARGO_PKG_VERSION")]);
        self.label(&version, (center, card.y + 142.0), 12.0, t.muted, Align::Center);
        if let Some(news) = news {
            self.news(news, (center, card.y + 155.0), card.w - 24.0);
        }
        let below = card.y + more;
        let tagline = self.canvas.elide(texts.tagline, TAGLINE, card.w - 24.0);
        self.label(&tagline, (center, below + 168.0), TAGLINE, t.text, Align::Center);
        let made_by = fill(texts.made_by, &[AUTHOR]);
        self.label(&made_by, (center, below + 190.0), 12.0, t.muted, Align::Center);
        let link = website_label();
        self.button(self.layout.website_button(self.button_width(link), more), link);
        let credit = format!("{}, {}", geo::CREDIT, geo::edition());
        for (line, text) in [credit.as_str(), geo::NAMES_CREDIT, texts.license].into_iter().enumerate() {
            let y = below + 262.0 + line as f32 * 17.0;
            self.label(text, (center, y), 11.0, t.muted, Align::Center);
        }
    }

    /// Whether there is a new version, and how to get it.
    fn news(&mut self, news: News, (center, y): (f32, f32), room: f32) {
        let (t, texts) = (self.theme, self.texts);
        let button = |frame: &mut Self, y: f32, label: &str, link| {
            let label = frame.canvas.elide(label, 12., room - 24.);
            let width = frame.button_width(&label);
            let area = Rect::new(center - width / 2.0, y, width, 26.0);
            frame.button(area, &label);
            frame.links.push((area, link));
        };
        let copy_label = match news.copied {
            Some(true) => texts.copied,
            Some(false) => texts.copy_error,
            None => texts.copy_command,
        };
        let text = match news.state {
            None => return button(self, y + 2.0, texts.check_new_versions, Link::CheckVersions),
            Some(State::Available(version)) => {
                let title = if matches!(news.install, Some(Install::Complete | Install::Running)) {
                    texts.version
                } else {
                    texts.version_available
                };
                let text = fill(title, &[&version.to_string()]);
                let text = self.canvas.elide(&text, bold(13.), room);
                self.label(&text, (center, y + 12.0), bold(13.0), t.on_tint, Align::Center);
                let line = match news.install {
                    Some(Install::Failed | Install::Running | Install::Complete) => news.headline(texts),
                    _ => news.command.to_owned(),
                };
                let line = self.canvas.elide(&line, 12., room);
                self.label(&line, (center, y + 34.), 12., t.muted, Align::Center);
                match news.install {
                    Some(Install::Running | Install::Complete) => return,
                    Some(Install::Failed) => {
                        button(self, y + 48., texts.retry, Link::InstallUpdate(version));
                        return button(self, y + 80., copy_label, Link::CopyCommand);
                    }
                    Some(Install::Ready) => {
                        button(self, y + 48., texts.upgrade_now, Link::InstallUpdate(version))
                    }
                    None if news.command.is_empty() => {
                        button(self, y + 39., texts.open_download, Link::OpenDownload)
                    }
                    None => button(self, y + 48., copy_label, Link::CopyCommand),
                }
                return button(self, y + 80., texts.check_new_versions, Link::CheckVersions);
            }
            Some(State::Checking) => texts.checking,
            Some(State::Current) => texts.newest_version,
            Some(State::Failed) => texts.no_answer,
        };
        self.label(text, (center, y + 13.0), 12.0, t.muted, Align::Center);
        if news.state != Some(State::Checking) {
            button(self, y + 27., texts.check_new_versions, Link::CheckVersions);
        }
    }

    pub fn button_width(&self, label: &str) -> f32 {
        button_width(self.canvas, label)
    }
}

pub fn button_width(canvas: &Canvas, label: &str) -> f32 {
    canvas.text_width(label, 12.0) + 24.0
}

/// The website's address without the part nobody reads.
pub fn website_label() -> &'static str {
    WEBSITE.trim_prefix("https://")
}

/// Rows that are on screen, with their index.
fn visible<T>(rows: &[T], height: f32, scroll: f32, area: Rect) -> impl Iterator<Item = (usize, &T)> {
    let count = (area.h / height) as usize + 2;
    rows.iter().enumerate().skip((scroll / height) as usize).take(count)
}

struct Description {
    title: String,
    detail: String,
    country: Option<Country>,
}

fn zero_line(plot: Rect) -> f32 {
    plot.y + plot.h * ABOVE
}

/// Smallest gridline distance that fits everything: two steps above the zero
/// line and one below it.
fn axis_peak(history: &[(f64, Sample)]) -> f64 {
    history.iter().map(|(_, sample)| (sample.rate.rx / 2.0).max(sample.rate.tx)).fold(0.0, f64::max)
}

fn axis_step(history: &[(f64, Sample)]) -> f64 {
    round_step(axis_peak(history).max(5_000.0))
}

fn highest_latency(history: &[(f64, Sample)]) -> f64 {
    history.iter().filter_map(|(_, sample)| sample.latency).fold(0.0, f64::max)
}

/// The latency chart has two steps, all above zero.
fn latency_step(history: &[(f64, Sample)]) -> f64 {
    round_step((highest_latency(history) / 2.0).max(0.005))
}

/// Splits a line with gaps into its connected parts. Short pauses are bridged,
/// because most apps do not use the network every single second. Points are an
/// age and a latency, the oldest first.
fn runs(history: &[(f64, Sample)]) -> Vec<Vec<(f64, f64)>> {
    const LONGEST_PAUSE: f64 = 6.0;
    let spacing = history.iter().map(|(_, sample)| sample.seconds).fold(0.0, f64::max);
    let longest = (2.5 * spacing).max(LONGEST_PAUSE + 0.5);
    let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
    for (age, value) in history.iter().rev().filter_map(|(age, sample)| Some((*age, sample.latency?))) {
        match runs.last_mut() {
            Some(run) if run[run.len() - 1].0 - age <= longest => run.push((age, value)),
            _ => runs.push(vec![(age, value)]),
        }
    }
    runs
}

/// Distance between two gridlines: 1, 2 or 5 times a power of ten.
fn round_step(least: f64) -> f64 {
    let power = 10f64.powf(least.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * power).find(|step| *step >= least).unwrap_or(least)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(samples: &[(f64, f64, Option<f64>)]) -> Vec<(f64, Sample)> {
        let sample = |(age, (rx, tx, latency)): (usize, &(f64, f64, Option<f64>))| {
            (
                age as f64,
                Sample { rate: Rate { rx: *rx, tx: *tx }, latency: *latency, seconds: 1.0, gap: false },
            )
        };
        samples.iter().enumerate().map(sample).collect()
    }

    #[test]
    fn long_pauses_split_the_latency_line() {
        let mut latencies = vec![Some(0.1), None, Some(0.2)];
        latencies.extend([None; 9]);
        latencies.push(Some(0.3));
        let samples: Vec<_> = latencies.into_iter().map(|latency| (0.0, 0.0, latency)).collect();
        assert_eq!(runs(&history(&samples)), [vec![(12.0, 0.3)], vec![(2.0, 0.2), (0.0, 0.1)]]);
        assert!(runs(&history(&[(1.0, 1.0, None); 3])).is_empty());
    }

    #[test]
    fn axis_steps_are_round_and_cover_both_directions() {
        let step = |rx: f64, tx: f64| axis_step(&history(&[(rx, tx, None)]));
        assert_eq!(step(0.0, 0.0), 5_000.0);
        assert_eq!(step(10_000.0, 0.0), 5_000.0);
        assert_eq!(step(11_000.0, 0.0), 10_000.0);
        assert_eq!(step(7.3e6, 0.0), 5e6);
        assert_eq!(step(1.0, 7.3e6), 1e7);
        for exponent in 1..12 {
            let peak = 3.7 * 10f64.powi(exponent);
            assert!(step(peak, 0.0) * 2.0 >= peak && step(0.0, peak) >= peak);
        }
    }
}
