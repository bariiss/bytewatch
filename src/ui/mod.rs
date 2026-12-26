//! The window contents: state, input handling and drawing.
//!
//! This module knows nothing about the operating system. A platform window
//! feeds it `Event`s and shows the pixels it renders.

pub mod icon;
mod layout;
mod search;
mod theme;
mod view;

pub use layout::MIN_SIZE;

use crate::collect::{Notice, Update};
use crate::geo;
use crate::gfx::{Canvas, Color, Font, Image};
use crate::model::{AppId, AppTraffic, Connection, Model, Rate, Remote, SortBy};
use crate::units;
use layout::{CONNECTION_ROW, Layout, ROW};
use search::{Match, Search};
use std::collections::HashMap;
use view::{Field, Frame, button_width, website_label};

pub const TITLE: &str = "Bytewatch";
pub const WEBSITE: &str = env!("CARGO_PKG_REPOSITORY");
pub const DEFAULT_SIZE: (f32, f32) = (880.0, 720.0);

const BACK_LABEL: &str = "Back to apps";
/// Longer than any name or address.
const LONGEST_QUERY: usize = 100;
/// What the window shows about the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Traffic,
    Quality,
}

impl View {
    const ALL: [Self; 2] = [Self::Traffic, Self::Quality];

    fn name(self) -> &'static str {
        match self {
            Self::Traffic => "Traffic",
            Self::Quality => "Quality",
        }
    }

    fn columns(self) -> [(SortBy, &'static str); 4] {
        let name = (SortBy::Name, "App");
        match self {
            Self::Traffic => [
                name,
                (SortBy::Download, "Download"),
                (SortBy::Upload, "Upload"),
                (SortBy::Total, "Session total"),
            ],
            Self::Quality => [
                name,
                (SortBy::Latency, "Latency"),
                (SortBy::Variation, "Varies by"),
                (SortBy::Resent, "Sent again"),
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    PointerMoved(f32, f32),
    PointerLeft,
    Click(f32, f32),
    /// Positive values move towards the end of the list.
    Scroll(f32),
    Key(Key),
    /// Typed or pasted.
    Text(char),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Space,
    Escape,
    Up,
    Down,
    Enter,
    Backspace,
    /// Switches between the views.
    Tab,
    /// The system's shortcut for searching.
    Find,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    Nothing,
    Redraw,
    /// The user pressed the notice button (see `Notice::action`).
    RequestAccess,
    /// The user wants to see `WEBSITE`.
    OpenWebsite,
}

/// Loads and keeps the icons of apps.
pub struct Icons {
    load: fn(&str) -> Option<Image>,
    known: HashMap<String, Option<Image>>,
}

impl Icons {
    fn get(&mut self, path: &str) -> Option<&Image> {
        if !self.known.contains_key(path) {
            self.known.insert(path.to_owned(), (self.load)(path));
        }
        self.known[path].as_ref()
    }
}

pub struct App {
    canvas: Canvas,
    icons: Icons,
    live: Model,
    /// Snapshot shown while paused; measuring continues in `live`.
    frozen: Option<Model>,
    notice: Option<Notice>,
    view: View,
    sort: SortBy,
    descending: bool,
    /// App whose chart and connections are shown.
    selected: Option<AppId>,
    about: bool,
    /// Search words for the app list and for the connections of one app.
    app_query: String,
    connection_query: String,
    /// Whether the search field has the keyboard.
    searching: bool,
    scroll: f32,
    pointer: Option<(f32, f32)>,
    size: (f32, f32),
}

impl App {
    /// `load_icon` finds the icon of a program by its path.
    pub fn new(font: Font, load_icon: fn(&str) -> Option<Image>) -> Self {
        Self {
            canvas: Canvas::new(font),
            icons: Icons { load: load_icon, known: HashMap::new() },
            live: Model::default(),
            frozen: None,
            notice: None,
            view: View::Traffic,
            sort: SortBy::Download,
            descending: true,
            selected: None,
            about: false,
            app_query: String::new(),
            connection_query: String::new(),
            searching: false,
            scroll: 0.0,
            pointer: None,
            size: DEFAULT_SIZE,
        }
    }

    pub fn update(&mut self, update: Update) {
        self.live.apply(update.reading, update.seconds);
        self.notice = update.notice;
    }

    fn model(&self) -> &Model {
        self.frozen.as_ref().unwrap_or(&self.live)
    }

    fn layout(&self) -> Layout {
        Layout::new(self.size.0, self.size.1)
    }

    pub fn handle(&mut self, event: Event) -> Response {
        match event {
            Event::PointerMoved(x, y) => self.pointer = Some((x, y)),
            Event::PointerLeft => self.pointer = None,
            Event::Click(x, y) => return self.click((x, y)),
            Event::Scroll(by) => self.scroll_by(by),
            Event::Text(c) => self.type_text(c),
            Event::Key(Key::Space) if self.searching => self.type_text(' '),
            Event::Key(Key::Space) => {
                self.frozen = if self.frozen.is_some() { None } else { Some(self.live.clone()) };
            }
            Event::Key(Key::Escape) if self.about => self.about = false,
            Event::Key(Key::Escape) if self.searching || !self.query().is_empty() => self.clear_search(),
            Event::Key(Key::Escape) => self.select(None),
            Event::Key(Key::Tab) => self.show(match self.view {
                View::Traffic => View::Quality,
                View::Quality => View::Traffic,
            }),
            Event::Key(Key::Backspace) => {
                self.query_mut().pop();
                self.scroll = 0.0;
            }
            Event::Key(Key::Find) => {
                self.about = false;
                self.searching = true;
            }
            Event::Key(Key::Enter) => {
                if self.searching && self.selected.is_none() {
                    self.open_row(0);
                }
            }
            Event::Key(Key::Up) => self.scroll_by(-self.row_height()),
            Event::Key(Key::Down) => self.scroll_by(self.row_height()),
        }
        Response::Redraw
    }

    /// Starts each view with the most interesting rows on top.
    fn show(&mut self, view: View) {
        self.view = view;
        self.sort = view.columns()[1].0;
        self.descending = true;
        self.scroll = 0.0;
        self.about = false;
    }

    fn query(&self) -> &str {
        if self.selected.is_some() { &self.connection_query } else { &self.app_query }
    }

    fn query_mut(&mut self) -> &mut String {
        if self.selected.is_some() { &mut self.connection_query } else { &mut self.app_query }
    }

    /// Typing anywhere starts a search, so nobody has to aim for the field first.
    fn type_text(&mut self, c: char) {
        let query = self.query_mut();
        if !c.is_control() && query.chars().count() < LONGEST_QUERY {
            query.push(c);
            self.searching = true;
            self.about = false;
            self.scroll = 0.0;
        }
    }

    fn clear_search(&mut self) {
        self.query_mut().clear();
        self.searching = false;
        self.scroll = 0.0;
    }

    fn click(&mut self, at: (f32, f32)) -> Response {
        let layout = self.layout();
        if self.about {
            if layout.website_button(self.button_width(website_label())).contains(at) {
                return Response::OpenWebsite;
            }
            self.about = false;
        } else if layout.about_button().contains(at) {
            self.about = true;
        } else if let Some(action) = self.notice.and_then(|n| n.action)
            && layout.footer_button(self.button_width(action)).contains(at)
        {
            return Response::RequestAccess;
        } else if let Some(index) = (0..View::ALL.len()).find(|index| layout.tab(*index).contains(at)) {
            self.show(View::ALL[index]);
        } else if !self.query().is_empty() && layout.search_clear().contains(at) {
            self.clear_search();
        } else if layout.search.contains(at) {
            self.searching = true;
        } else if self.selected.is_some() && layout.back_button(self.button_width(BACK_LABEL)).contains(at) {
            self.select(None);
        } else if let Some(&(column, _)) =
            self.view.columns().iter().find(|(c, _)| layout.column(*c).contains(at))
        {
            if self.sort == column {
                self.descending = !self.descending;
            } else {
                self.sort = column;
                self.descending = column != SortBy::Name;
            }
            self.scroll = 0.0;
        } else if self.selected.is_none()
            && let Some(index) = layout.row_at(at, self.scroll)
        {
            return self.open_row(index);
        } else if self.searching {
            self.searching = false;
        } else {
            return Response::Nothing;
        }
        Response::Redraw
    }

    /// Shows the connections of an app in the list. When it was found through a
    /// connection, the search continues there.
    fn open_row(&mut self, index: usize) -> Response {
        let sort = (self.sort, self.descending);
        let mut rows = found_apps(self.model(), &self.app_query, sort);
        if index >= rows.len() {
            return Response::Nothing;
        }
        let (id, _, found) = rows.swap_remove(index);
        let id = id.clone();
        self.select(Some(id));
        if let Match::Connection(_, words) = found {
            self.connection_query = words;
        }
        Response::Redraw
    }

    fn select(&mut self, app: Option<AppId>) {
        self.selected = app;
        self.connection_query.clear();
        self.searching = false;
        self.scroll = 0.0;
    }

    fn row_height(&self) -> f32 {
        if self.selected.is_some() { CONNECTION_ROW } else { ROW }
    }

    fn scroll_by(&mut self, by: f32) {
        let sort = (self.sort, self.descending);
        let selected = self.selected.as_ref().and_then(|id| self.model().apps.get(id));
        let count = match selected {
            Some(app) => found_connections(app, &self.connection_query, sort).len(),
            None => found_apps(self.model(), &self.app_query, sort).len(),
        };
        let end = self.layout().max_scroll(count, self.row_height());
        self.scroll = (self.scroll + by).clamp(0.0, end);
    }

    fn button_width(&self, label: &str) -> f32 {
        button_width(&self.canvas, label)
    }

    pub fn show_about(&mut self) {
        self.about = true;
    }

    /// Current speed of everything together.
    pub fn rate(&self) -> Rate {
        self.live.overall.rate
    }

    /// The apps that use the network most right now, ready to print.
    pub fn busiest(&self, count: usize) -> Vec<String> {
        let sum = |rate: Rate| rate.rx + rate.tx;
        let mut apps: Vec<_> = self.live.apps.iter().map(|(id, app)| (sum(app.series.rate), id)).collect();
        apps.retain(|(rate, _)| *rate >= 1.0);
        apps.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        apps.into_iter()
            .take(count)
            .map(|(rate, id)| format!("{}   {}", id.name, units::rate(rate)))
            .collect()
    }

    /// The logo, `size` pixels wide and high.
    pub fn icon(&mut self, size: usize) -> Image {
        icon::image(&mut self.canvas, size)
    }

    /// Both speeds as small black text, for a menu bar.
    pub fn status_image(&mut self, scale: f32) -> Image {
        icon::status(&mut self.canvas, self.live.overall.rate, scale)
    }

    /// Background of the window, for systems that color the title bar.
    pub fn background(dark: bool) -> Color {
        if dark { theme::DARK.surface } else { theme::LIGHT.surface }
    }

    /// Draws a frame and returns its pixels (0x00RRGGBB, top row first).
    pub fn render(&mut self, width: usize, height: usize, scale: f32, dark: bool) -> &[u32] {
        self.size = (width as f32 / scale, height as f32 / scale);
        self.scroll_by(0.0);
        let layout = self.layout();
        let theme = if dark { theme::DARK } else { theme::LIGHT };
        self.canvas.begin(width, height, scale, theme.surface);

        let model = self.frozen.as_ref().unwrap_or(&self.live);
        let sort = (self.sort, self.descending);
        let pointer = self.pointer.filter(|_| !self.about);
        let mut frame = Frame {
            canvas: &mut self.canvas,
            icons: &mut self.icons,
            layout,
            theme,
            view: self.view,
            pointer,
        };
        let selected = self.selected.as_ref().and_then(|id| model.apps.get_key_value(id));
        let series = selected.map_or(&model.overall, |(_, app)| &app.series);
        frame.tabs();
        let paused = self.frozen.is_some();
        match self.view {
            View::Traffic => {
                frame.rates(series);
                frame.chart(series, paused);
            }
            View::Quality => {
                frame.quality(&series.quality);
                frame.latency_chart(series, paused);
            }
        }
        if let Some((id, app)) = selected {
            let text = self.connection_query.as_str();
            let rows = found_connections(app, text, sort);
            frame.app_title(id, &app.path);
            frame.search(&Field { text, hint: "Search connections", active: self.searching });
            frame.connections(&rows, sort, self.scroll);
            if rows.is_empty() {
                nothing_found(&mut frame, text);
            }
            let count = count(rows.len(), app.connections.len(), "connection");
            frame.footer(self.notice, &count, geo::CREDIT);
        } else {
            let text = self.app_query.as_str();
            let rows = found_apps(model, text, sort);
            frame.search(&Field { text, hint: "Search apps, networks, countries", active: self.searching });
            frame.apps(&rows, sort, self.scroll);
            if model.apps.is_empty() {
                frame.empty_list("No traffic yet", "Apps appear here as soon as they use the network.");
            } else if rows.is_empty() {
                nothing_found(&mut frame, text);
            }
            let help = match self.view {
                View::Traffic => "Click an app to see its connections",
                View::Quality => "Covers TCP connections; UDP does not report its quality",
            };
            let count = count(rows.len(), model.apps.len(), "app");
            frame.footer(self.notice, &count, help);
        }
        frame.chart_tooltip(series);
        if self.about {
            frame.pointer = self.pointer;
            frame.about();
        }
        &self.canvas.pixels
    }
}

fn found_apps<'a>(
    model: &'a Model,
    query: &str,
    (by, descending): (SortBy, bool),
) -> Vec<(&'a AppId, &'a AppTraffic, Match)> {
    let search = Search::new(query);
    let rows = model.sorted(by, descending).into_iter();
    rows.filter_map(|(id, app)| Some((id, app, search.app(id, app)?))).collect()
}

fn found_connections<'a>(
    app: &'a AppTraffic,
    query: &str,
    (by, descending): (SortBy, bool),
) -> Vec<(Option<Remote>, &'a Connection)> {
    let search = Search::new(query);
    let mut rows = app.sorted_connections(by, descending);
    rows.retain(|(remote, _)| search.connection(*remote));
    rows
}

fn nothing_found(frame: &mut Frame<'_>, query: &str) {
    let title = format!("Nothing matches \u{201c}{}\u{201d}", query.trim());
    frame.empty_list(&title, "Try a network, a country, an AS number or an address. Esc clears the search.");
}

/// "1 app", "12 apps" or "3 of 12 apps".
fn count(shown: usize, all: usize, one: &str) -> String {
    let plural = if all == 1 { "" } else { "s" };
    if shown == all { format!("{all} {one}{plural}") } else { format!("{shown} of {all} {one}{plural}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Rect;
    use crate::model::{Owner, Protocol, Quality, Reading, Remote, Traffic, Usage};
    use std::sync::Arc;

    fn usage(name: &str, rx: u64, tx: u64) -> Usage {
        let remote = Remote { address: [8, 8, 8, 8].into(), port: 443, protocol: Protocol::Tcp };
        let owner = Arc::new(Owner::from(name));
        let traffic = Traffic { rx, tx };
        let quality = Quality::new(rx as f64 / 1e6, 0.001, 0, traffic);
        Usage { owner, remote: Some(remote), traffic, quality }
    }

    fn app(names: &[&str]) -> App {
        let mut app = App::new(Font::system().expect("a system font"), |_| None);
        let apps = names.iter().enumerate().map(|(i, name)| usage(name, 1000 * (i as u64 + 1), 10)).collect();
        let reading = Reading { total: Traffic { rx: 9000, tx: 90 }, apps, complete: true };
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
    fn clicking_an_app_shows_its_connections() {
        let mut app = app(&["small", "large"]);
        let first = app.layout().row(0, ROW, 0.0);
        click(&mut app, first);
        assert_eq!(app.selected, Some("large".into()));
        assert_eq!(click(&mut app, first), Response::Nothing);
        app.render(860, 640, 1.0, true);
        let back = app.layout().back_button(app.button_width(BACK_LABEL));
        click(&mut app, back);
        assert_eq!(app.selected, None);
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
        assert_eq!((app.view, app.sort), (View::Traffic, SortBy::Download));
    }

    #[test]
    fn counts_are_readable() {
        assert_eq!((count(1, 1, "app"), count(0, 2, "app")), ("1 app".into(), "0 of 2 apps".into()));
    }

    #[test]
    fn about_opens_links_and_closes() {
        let mut app = app(&["a"]);
        let button = app.layout().about_button();
        click(&mut app, button);
        assert!(app.about);
        app.render(560, 440, 1.0, false);
        let link = app.layout().website_button(app.button_width(website_label()));
        assert_eq!(click(&mut app, link), Response::OpenWebsite);
        app.handle(Event::Key(Key::Escape));
        assert!(!app.about);
    }

    #[test]
    fn menus_list_the_busiest_apps() {
        let app = app(&["small", "large"]);
        assert_eq!(app.busiest(1), ["large   2.01 KB/s"]);
        assert_eq!(app.rate().rx, 9000.0);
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
    fn pausing_freezes_the_view_but_not_the_measurement() {
        let mut app = app(&["a"]);
        app.handle(Event::Key(Key::Space));
        let apps = vec![usage("a", 500, 0)];
        let reading = Reading { total: Traffic { rx: 500, tx: 0 }, apps, complete: true };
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
    fn notice_button_requests_access() {
        let mut app = app(&["a"]);
        app.notice = Some(Notice { text: "Limited", action: Some("Allow") });
        let button = app.layout().footer_button(app.button_width("Allow"));
        assert_eq!(click(&mut app, button), Response::RequestAccess);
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
