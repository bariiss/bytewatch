//! `bytewatch top`: live usage as a full screen in the terminal, for example on a
//! server without a desktop.

use crate::collect::{self, Notice, Pace, Update};
use crate::geo::{self, Country};
use crate::i18n::{ENGLISH, Language};
use crate::model::{
    AppId, AppTraffic, Destination, Grouping, Model, Rate, Remote, Sample, Series, SortBy, Traffic,
};
use crate::platform::terminal::Terminal;
use crate::units::PLAIN;
use std::collections::HashMap;
use std::io::{self, Read};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

enum Event {
    Update(Update),
    Keys(Vec<Key>),
    /// Nobody can press keys any more.
    InputEnded,
}

/// Runs until the user quits.
pub fn run() -> io::Result<()> {
    // Notices a new window size, which no event tells everywhere.
    const LONGEST_WAIT: Duration = Duration::from_millis(250);
    let terminal = Terminal::open()?;
    let (events, waiting) = channel();
    let updates = events.clone();
    collect::spawn(Pace::default(), move |update| {
        let _ = updates.send(Event::Update(update));
    });
    std::thread::Builder::new().name("keys".into()).spawn(move || read_keys(&events))?;

    let colors = std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
    let mut screen = Screen::default();
    let mut drawn = None;
    loop {
        let size = terminal.size();
        let event = waiting.recv_timeout(LONGEST_WAIT).ok();
        if event.is_none() && drawn == Some(size) {
            continue;
        }
        match event {
            Some(Event::Update(update)) => screen.apply(update),
            Some(Event::Keys(keys)) => {
                if keys.into_iter().any(|key| screen.press(key)) {
                    return Ok(());
                }
            }
            Some(Event::InputEnded) => return Ok(()),
            None => {}
        }
        terminal.show(paint(&screen.lines(size), size, colors).as_bytes())?;
        drawn = Some(size);
    }
}

fn read_keys(events: &Sender<Event>) {
    let mut buffer = [0; 64];
    let mut input = io::stdin().lock();
    while let Ok(len @ 1..) = input.read(&mut buffer) {
        if events.send(Event::Keys(keys(&buffer[..len]))).is_err() {
            return;
        }
    }
    let _ = events.send(Event::InputEnded);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Up,
    Down,
    PageUp,
    PageDown,
    Enter,
    Escape,
    Tab,
    Letter(u8),
}

/// Terminals send special keys as a few bytes that start with Escape.
pub(crate) fn keys(mut bytes: &[u8]) -> Vec<Key> {
    let mut keys = Vec::new();
    while let Some((first, rest)) = bytes.split_first() {
        bytes = rest;
        keys.push(match first {
            0x1b if rest.first().is_some_and(|b| matches!(b, b'[' | b'O')) => {
                let end = rest.iter().skip(1).position(|b| (0x40..0x7f).contains(b));
                let (code, rest) = rest.split_at(end.map_or(rest.len(), |end| end + 2));
                bytes = rest;
                match &code[1..] {
                    b"A" => Key::Up,
                    b"B" => Key::Down,
                    b"5~" => Key::PageUp,
                    b"6~" => Key::PageDown,
                    _ => continue,
                }
            }
            0x1b => Key::Escape,
            b'\r' | b'\n' => Key::Enter,
            b'\t' => Key::Tab,
            other => Key::Letter(other.to_ascii_lowercase()),
        });
    }
    keys
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum View {
    #[default]
    Apps,
    Countries,
    Networks,
}

impl View {
    const ALL: [(Self, &str); 3] =
        [(Self::Apps, "Apps"), (Self::Countries, "Countries"), (Self::Networks, "Networks")];
}

/// What a row stands for. The choice stays on it when the order changes.
#[derive(Clone, Debug, PartialEq)]
enum Subject {
    App(AppId),
    Destination(Destination),
    Connection(Option<Remote>),
}

struct Row {
    subject: Subject,
    name: String,
    /// The last column.
    place: String,
    rate: Rate,
    total: Traffic,
}

struct Screen {
    model: Model,
    /// What is shown while measuring goes on.
    paused: Option<Model>,
    notice: Option<Notice>,
    view: View,
    /// Shows the connections of this app.
    open: Option<AppId>,
    chosen: Option<Subject>,
    sort: SortBy,
    first_row: usize,
    /// Rows that fit on the last screen.
    page: usize,
}

impl Default for Screen {
    fn default() -> Self {
        Self {
            model: Model::default(),
            paused: None,
            notice: None,
            view: View::Apps,
            open: None,
            chosen: None,
            sort: SortBy::Download,
            first_row: 0,
            page: 1,
        }
    }
}

const SORTS: [(SortBy, &str); 4] = [
    (SortBy::Download, "download"),
    (SortBy::Upload, "upload"),
    (SortBy::Total, "total"),
    (SortBy::Name, "name"),
];

impl Screen {
    fn apply(&mut self, update: Update) {
        self.model.apply(update.reading, update.seconds);
        self.notice = update.notice;
    }

    /// Returns true when it is time to quit.
    fn press(&mut self, key: Key) -> bool {
        const CTRL_C: u8 = 3;
        match key {
            Key::Letter(b'q' | CTRL_C) => return true,
            Key::Up | Key::Letter(b'k') => self.choose(-1),
            Key::Down | Key::Letter(b'j') => self.choose(1),
            Key::PageUp => self.choose(-(self.page as isize)),
            Key::PageDown => self.choose(self.page as isize),
            Key::Enter => {
                if self.chosen.is_none() {
                    self.choose(1);
                }
                if let Some(Subject::App(id)) =
                    self.chosen.take_if(|chosen| matches!(chosen, Subject::App(_)))
                {
                    self.open = Some(id);
                    self.first_row = 0;
                }
            }
            // Goes back one step at a time.
            Key::Escape => match self.open.take() {
                Some(id) => self.chosen = Some(Subject::App(id)),
                None => (self.chosen, self.first_row) = (None, 0),
            },
            Key::Tab => {
                let next = if self.open.is_some() { self.view as usize } else { self.view as usize + 1 };
                self.show(View::ALL[next % View::ALL.len()].0);
            }
            Key::Letter(digit @ b'1'..=b'3') => self.show(View::ALL[usize::from(digit - b'1')].0),
            Key::Letter(b's') => {
                let now = SORTS.iter().position(|(sort, _)| *sort == self.sort).unwrap_or(0);
                self.sort = SORTS[(now + 1) % SORTS.len()].0;
            }
            Key::Letter(b' ' | b'p') => {
                self.paused = if self.paused.is_some() { None } else { Some(self.model.clone()) };
            }
            Key::Letter(_) => {}
        }
        false
    }

    fn show(&mut self, view: View) {
        (self.view, self.open, self.chosen, self.first_row) = (view, None, None, 0);
    }

    fn choose(&mut self, step: isize) {
        let mut rows = self.rows();
        if rows.is_empty() {
            return;
        }
        let now = rows.iter().position(|row| Some(&row.subject) == self.chosen.as_ref());
        let next = match now {
            Some(now) => now.saturating_add_signed(step).min(rows.len() - 1),
            None => 0,
        };
        self.chosen = Some(rows.swap_remove(next).subject);
    }

    fn model(&self) -> &Model {
        self.paused.as_ref().unwrap_or(&self.model)
    }

    fn rows(&self) -> Vec<Row> {
        let model = self.model();
        let descending = self.sort != SortBy::Name;
        if let Some(id) = &self.open {
            let connections = model.apps.get(id).map(|app| app.sorted_connections(self.sort, descending));
            let row = |(remote, connection): (Option<Remote>, &crate::model::Connection)| Row {
                subject: Subject::Connection(remote),
                name: match (&connection.site, remote) {
                    (Some(site), Some(remote)) if remote.port == 0 => format!("{site} {}", remote.protocol),
                    (Some(site), Some(remote)) => format!("{site}:{}", remote.port),
                    (_, Some(remote)) => remote.to_string(),
                    (_, None) => ENGLISH.unknown_address.into(),
                },
                place: remote.map_or(String::new(), |remote| geo::describe(remote.address)),
                rate: connection.rate,
                total: connection.total,
            };
            return connections.unwrap_or_default().into_iter().map(row).collect();
        }
        let grouping = match self.view {
            View::Apps => {
                let row = |(id, app): (&AppId, &AppTraffic)| Row {
                    subject: Subject::App(id.clone()),
                    name: id.to_string(),
                    place: countries(app),
                    rate: app.series.rate,
                    total: app.series.total,
                };
                return model.sorted(self.sort, descending).into_iter().map(row).collect();
            }
            View::Countries => Grouping::Countries,
            View::Networks => Grouping::Networks,
        };
        let rows = model.destinations(grouping, self.sort, descending, destination);
        let all: u64 = rows.iter().map(|(_, flow)| flow.total.sum()).sum();
        rows.into_iter()
            .map(|(to, flow)| Row {
                subject: Subject::Destination(to),
                name: destination(&to),
                place: PLAIN.share(flow.total.sum() as f64 / all.max(1) as f64),
                rate: flow.rate,
                total: flow.total,
            })
            .collect()
    }

    fn lines(&mut self, (width, height): (usize, usize)) -> Vec<Line> {
        /// A chart needs this many rows of the terminal to leave enough for the list.
        const ENOUGH_FOR_CHART: usize = 16;
        const CHART: usize = 3;
        let width = width.saturating_sub(2); // One empty column on each side.
        let mut lines = Vec::new();

        let model = self.model();
        let series =
            self.open.as_ref().and_then(|id| model.apps.get(id)).map_or(&model.overall, |app| &app.series);
        let title = self.open.as_ref().map_or("Bytewatch".into(), ToString::to_string);
        let total = format!("{} since the start", PLAIN.bytes(series.total.sum() as f64));
        let total = if self.paused.is_some() { "paused".into() } else { total };
        let room = width.saturating_sub(cells(&total) + 2);
        lines.push(vec![(Style::Bold, pad(&title, room)), (Style::Plain, "  ".into()), (Style::Dim, total)]);

        let half = width.saturating_sub(2) / 2;
        let speed = |name: &str, value: f64| {
            let value = PLAIN.rate(value);
            (format!("{name} "), pad(&value, half.saturating_sub(name.len() + 1)))
        };
        let ((down, down_now), (up, up_now)) =
            (speed("Download", series.rate.rx), speed("Upload", series.rate.tx));
        lines.push(vec![
            (Style::Download, down),
            (Style::Bold, down_now),
            (Style::Plain, "  ".into()),
            (Style::Upload, up),
            (Style::Bold, up_now),
        ]);
        if height >= ENOUGH_FOR_CHART {
            let down = chart(series, |sample| sample.rate.rx, half, CHART);
            let up = chart(series, |sample| sample.rate.tx, half, CHART);
            for (down, up) in down.into_iter().zip(up) {
                lines.push(vec![(Style::Download, down), (Style::Plain, "  ".into()), (Style::Upload, up)]);
            }
            lines.push(Vec::new());
        }

        let rows = self.rows();
        let columns = Columns::new(width, self.view, self.open.is_some());
        lines.push(columns.title(self.sort));
        let notice = self.notice.map(|notice| vec![(Style::Warning, cut(notice.text(&ENGLISH), width))]);
        let foot = 1 + usize::from(notice.is_some());
        self.page = height.saturating_sub(lines.len() + foot).max(1);
        let chosen = rows.iter().position(|row| Some(&row.subject) == self.chosen.as_ref());
        if let Some(chosen) = chosen {
            self.first_row = self.first_row.clamp((chosen + 1).saturating_sub(self.page), chosen);
        }
        self.first_row = self.first_row.min(rows.len().saturating_sub(self.page));
        for (at, row) in rows.iter().enumerate().skip(self.first_row).take(self.page) {
            lines.push(columns.row(row, Some(at) == chosen));
        }
        if rows.is_empty() {
            lines.push(vec![(Style::Dim, "No traffic yet".into())]);
        }
        lines.resize(height.saturating_sub(foot).max(lines.len()), Vec::new());
        lines.extend(notice);
        lines.push(self.help(width));
        lines
    }

    fn help(&self, width: usize) -> Line {
        let sort = SORTS.iter().find(|(sort, _)| *sort == self.sort).map_or("", |(_, name)| name);
        let mut entries: Vec<(String, String)> = Vec::new();
        if self.open.is_some() {
            entries.push(("Esc".into(), "back".into()));
        } else {
            entries.extend(
                View::ALL.iter().zip(1..).map(|((_, name), number)| (number.to_string(), (*name).into())),
            );
            if self.view == View::Apps {
                entries.push(("Enter".into(), "connections".into()));
            }
        }
        entries.push(("s".into(), format!("sort: {sort}")));
        entries.push(("p".into(), if self.paused.is_some() { "go on" } else { "pause" }.into()));
        let quit = ("q".to_owned(), "quit".to_owned());
        let shown = |name: &str| self.open.is_none() && View::ALL[self.view as usize].1 == name;
        let length = |(key, text): &(String, String)| key.len() + 1 + text.len();
        let mut line = Line::new();
        let mut room = width.saturating_sub(length(&quit));
        entries.retain(|entry| {
            let left = room.checked_sub(length(entry) + 3);
            room = left.unwrap_or(room);
            left.is_some()
        });
        for (key, text) in entries.into_iter().chain([quit]) {
            let space = if line.is_empty() { "" } else { "   " };
            let style = if shown(&text) { Style::Bold } else { Style::Dim };
            line.extend([(Style::Plain, space.into()), (Style::Bold, format!("{key} ")), (style, text)]);
        }
        line
    }
}

/// What a country or network is called.
pub fn destination(to: &Destination) -> String {
    match to {
        Destination::NoCountry => ENGLISH.no_country.into(),
        Destination::NoNetwork => ENGLISH.no_asn.into(),
        Destination::Unknown => ENGLISH.unknown_address.into(),
        Destination::LocalNetwork => ENGLISH.local_network.into(),
        Destination::Country(country) => country.name(Language::English).into(),
        Destination::Network(network) => format!("{} (AS{})", network.name, network.number),
    }
}

/// Codes of the countries that an app exchanged most data with.
fn countries(app: &AppTraffic) -> String {
    let mut found: HashMap<Country, u64> = HashMap::new();
    for (remote, connection) in &app.connections {
        if let Some(country) = remote.and_then(|remote| geo::place(remote.address).country) {
            *found.entry(country).or_default() += connection.total.sum();
        }
    }
    let mut found: Vec<_> = found.into_iter().map(|(country, bytes)| (country.code(), bytes)).collect();
    found.sort_by_key(|(code, bytes)| (std::cmp::Reverse(*bytes), *code));
    found.iter().map(|(code, _)| *code).collect::<Vec<_>>().join(" ")
}

/// How wide each column is. The least important ones go first when there is no room.
struct Columns {
    name: usize,
    numbers: usize,
    place: usize,
    titles: (&'static str, &'static str),
}

impl Columns {
    const NUMBER: usize = 12;

    fn new(width: usize, view: View, open: bool) -> Self {
        let (titles, wanted) = match view {
            _ if open => (("Connection", "Network"), width * 2 / 5),
            View::Apps => (("App", "Countries"), 14),
            View::Countries => (("Country", "Share"), 6),
            View::Networks => (("Network", "Share"), 6),
        };
        let numbers = if width >= 56 { 3 } else { 2 };
        let left = width.saturating_sub(numbers * Self::NUMBER);
        // The name keeps at least 24 columns, and a stump of the last one says nothing.
        let place = left.saturating_sub(24 + 2).min(wanted);
        let place = if place >= wanted.min(12) { place } else { 0 };
        let name = left.saturating_sub(if place > 0 { place + 2 } else { 0 });
        Self { name, numbers, place, titles }
    }

    fn line(&self, name: &str, numbers: [String; 3], place: &str) -> String {
        let mut line = pad(name, self.name);
        for number in numbers.iter().take(self.numbers) {
            line.push_str(&format!("{number:>width$}", width = Self::NUMBER));
        }
        if self.place > 0 {
            line.push_str("  ");
            line.push_str(&pad(place, self.place));
        }
        line
    }

    fn title(&self, sort: SortBy) -> Line {
        let mark = |by: SortBy, name: &str| if by == sort { format!("{name} ▼") } else { name.to_owned() };
        let numbers = [
            mark(SortBy::Download, "Download"),
            mark(SortBy::Upload, "Upload"),
            mark(SortBy::Total, "Total"),
        ];
        vec![(Style::Dim, self.line(self.titles.0, numbers, self.titles.1))]
    }

    fn row(&self, row: &Row, chosen: bool) -> Line {
        // Rows at rest stay quiet, so that the busy ones stand out.
        let rate = |value: f64| if value > 0.0 { PLAIN.rate(value) } else { "-".into() };
        let numbers = [rate(row.rate.rx), rate(row.rate.tx), PLAIN.bytes(row.total.sum() as f64)];
        let style = if chosen { Style::Chosen } else { Style::Plain };
        vec![(style, self.line(&row.name, numbers, &row.place))]
    }
}

/// The last seconds as bars, one column per reading, the newest at the right. Returns
/// the rows from top to bottom.
fn chart(series: &Series, value: fn(&Sample) -> f64, width: usize, height: usize) -> Vec<String> {
    const BARS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    const STEPS: usize = 8;
    let mut values: Vec<f64> =
        series.recent(width as f64, width).iter().map(|(_, sample)| value(sample)).collect();
    values.truncate(width);
    values.resize(width, 0.0);
    values.reverse();
    let most = values.iter().copied().fold(1.0, f64::max);
    let filled = |value: f64| {
        let steps = (value / most * (height * STEPS) as f64).round() as usize;
        if value > 0.0 { steps.max(1) } else { 0 }
    };
    (0..height)
        .rev()
        .map(|row| values.iter().map(|v| BARS[filled(*v).saturating_sub(row * STEPS).min(STEPS)]).collect())
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Style {
    Plain,
    Bold,
    Dim,
    Download,
    Upload,
    Chosen,
    Warning,
}

impl Style {
    /// Blue and orange as in the window, in shades that work on light and dark.
    fn code(self, colors: bool) -> &'static str {
        match self {
            Self::Bold => "1",
            Self::Dim => "2",
            Self::Chosen => "7",
            Self::Download if colors => "38;5;33",
            Self::Upload if colors => "38;5;208",
            Self::Warning if colors => "38;5;172",
            Self::Plain | Self::Download | Self::Upload | Self::Warning => "0",
        }
    }
}

pub(crate) type Line = Vec<(Style, String)>;

/// Draws over the last frame instead of clearing it first, which would flicker.
pub(crate) fn paint(lines: &[Line], (_, height): (usize, usize), colors: bool) -> String {
    // The first and last code make newer terminals show everything at once.
    let mut out = String::from("\x1b[?2026h\x1b[H");
    for (at, line) in lines.iter().take(height).enumerate() {
        out.push_str(if at == 0 { " " } else { "\r\n " });
        for (style, text) in line {
            out.push_str(&format!("\x1b[0;{}m{text}", style.code(colors)));
        }
        out.push_str("\x1b[0m\x1b[K");
    }
    out.push_str("\x1b[J\x1b[?2026l");
    out
}

/// Columns that a text takes in a terminal.
fn cells(text: &str) -> usize {
    text.chars().map(cells_of).sum()
}

fn cells_of(c: char) -> usize {
    match c as u32 {
        // Marks on top of the letter before, and characters that are never seen.
        0x300..=0x36f | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2064 | 0xfe00..=0xfe0f => 0,
        // East Asian letters and most emoji.
        0x1100..=0x115f
        | 0x2e80..=0xa4cf
        | 0xac00..=0xd7a3
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe6f
        | 0xff00..=0xff60
        | 0xffe0..=0xffe6
        | 0x1f300..=0x1faff
        | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

/// Shortens a text to at most `width` columns.
pub(crate) fn cut(text: &str, width: usize) -> String {
    if cells(text) <= width {
        return text.to_owned();
    }
    let mut room = width.saturating_sub(1);
    let fits = |c: &char| room.checked_sub(cells_of(*c)).map(|left| room = left).is_some();
    let mut short: String = text.chars().take_while(fits).collect();
    if width > 0 {
        short.push('…');
    }
    short
}

/// Exactly `width` columns.
pub(crate) fn pad(text: &str, width: usize) -> String {
    let mut text = cut(text, width);
    text.extend(std::iter::repeat_n(' ', width.saturating_sub(cells(&text))));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Owner, Protocol, Quality, Reading, Usage};
    use std::sync::Arc;

    fn screen() -> Screen {
        let mut screen = Screen::default();
        let usage = |name: &str, address: [u8; 4], rx, tx| Usage {
            udp_without_peer: crate::model::Traffic::default(),
            owner: Arc::new(Owner::from(name)),
            remote: Some(Remote { address: address.into(), port: 443, protocol: Protocol::Tcp }),
            route: None,
            traffic: Traffic { rx, tx },
            quality: Quality::default(),
        };
        for _ in 0..3 {
            let apps = vec![
                usage("curl", [1, 1, 1, 1], 5_000_000, 1_000),
                usage("日本語アプリ", [192, 168, 1, 9], 0, 70_000),
                usage("node", [8, 8, 8, 8], 90_000, 9_000),
            ];
            let sites = vec![([8, 8, 8, 8].into(), "dns.google".into())];
            let total = Traffic { rx: 5_090_000, tx: 80_000 };
            let reading = Reading { total, apps, sites, complete: true, ..Reading::default() };
            screen.apply(Update { reading, seconds: 1.0, notice: Some(Notice::LinuxLimited) });
        }
        screen
    }

    fn text(screen: &mut Screen, size: (usize, usize)) -> Vec<String> {
        let line = |line: Line| line.into_iter().map(|(_, text)| text).collect();
        screen.lines(size).into_iter().map(line).collect()
    }

    #[test]
    fn every_size_fits() {
        let mut screen = screen();
        for open in [false, true] {
            for view in View::ALL {
                screen.show(view.0);
                screen.open = open.then(|| "curl".into());
                for width in (0..200).step_by(7) {
                    for height in 6..40 {
                        let lines = text(&mut screen, (width, height));
                        assert!(lines.len() <= height.max(6), "{width}x{height}: {}", lines.len());
                        let widest = lines.iter().map(|line| cells(line)).max().unwrap();
                        assert!(width < 40 || widest < width, "{width}x{height}: {widest}");
                    }
                }
            }
        }
    }

    #[test]
    fn shows_the_busiest_app_first() {
        let lines = text(&mut screen(), (100, 24));
        assert!(lines[0].starts_with("Bytewatch ") && lines[0].ends_with("15.5 MB since the start"));
        assert!(lines[1].starts_with("Download 5.09 MB/s"), "{}", lines[1]);
        assert!(lines[4].ends_with("███"), "{}", lines[4]);
        assert!(lines[6].contains("Download ▼"));
        assert!(lines[7].starts_with("curl ") && lines[7].contains(" 15.0 MB "), "{}", lines[7]);
        assert!(lines[8].starts_with("node ") && lines[8].trim_end().ends_with("US"), "{}", lines[8]);
        assert!(lines[22].starts_with("Limited view"));
        assert!(lines[23].starts_with("1 Apps   2 Countries") && lines[23].ends_with("   q quit"));
        let narrow = text(&mut screen(), (50, 24)).pop().unwrap();
        assert!(narrow.starts_with("1 Apps ") && narrow.ends_with("   q quit"), "{narrow}");
    }

    #[test]
    fn the_choice_follows_the_app() {
        let mut screen = screen();
        let press = |screen: &mut Screen, input: &[u8]| keys(input).into_iter().any(|key| screen.press(key));
        press(&mut screen, b"\x1b[B\x1bOB");
        assert_eq!(screen.chosen, Some(Subject::App("node".into())));
        press(&mut screen, b"ss"); // By total: node is now last.
        assert_eq!(
            screen.rows().iter().position(|row| Some(&row.subject) == screen.chosen.as_ref()),
            Some(1)
        );
        press(&mut screen, b"\r");
        assert_eq!(screen.open, Some("node".into()));
        let lines = text(&mut screen, (100, 24));
        assert!(lines[0].starts_with("node ") && lines[7].starts_with("dns.google:443 "), "{lines:#?}");
        press(&mut screen, b"\x1b");
        assert_eq!((screen.open.clone(), screen.chosen.clone()), (None, Some(Subject::App("node".into()))));
        press(&mut screen, b"2");
        assert!(text(&mut screen, (100, 24)).iter().any(|line| line.starts_with("Local network ")));
        assert!(!press(&mut screen, b"x\x1b[5~\x1b[6~\x1b[15~\t"));
        assert_eq!(screen.view, View::Networks);
        assert!(press(&mut screen, b"q") && press(&mut screen, b"\x03"));
    }

    #[test]
    fn a_pause_keeps_the_numbers() {
        let mut screen = screen();
        screen.press(Key::Letter(b' '));
        let before = text(&mut screen, (80, 24));
        screen.apply(Update {
            reading: Reading::default(),
            seconds: 1.0,
            notice: Some(Notice::LinuxLimited),
        });
        assert_eq!(text(&mut screen, (80, 24)), before);
        screen.press(Key::Letter(b'p'));
        assert_ne!(text(&mut screen, (80, 24)), before);
    }

    #[test]
    fn long_lists_scroll_to_the_choice() {
        let mut screen = screen();
        let apps = (0..50).map(|n| Usage {
            owner: Arc::new(Owner::from(&*format!("app{n:02}"))),
            traffic: Traffic { rx: 1000 - n, tx: 0 },
            ..Usage::default()
        });
        screen.apply(Update {
            reading: Reading { apps: apps.collect(), complete: true, ..Reading::default() },
            seconds: 1.0,
            notice: None,
        });
        text(&mut screen, (80, 24));
        for _ in 0..3 {
            screen.press(Key::PageDown);
        }
        let chosen =
            screen.rows().iter().position(|row| Some(&row.subject) == screen.chosen.as_ref()).unwrap();
        assert_eq!(chosen, 2 * screen.page);
        let lines = text(&mut screen, (80, 24));
        assert!(lines[22].starts_with(&format!("app{chosen:02}")), "{lines:#?}");
    }

    #[test]
    fn texts_are_cut_by_columns() {
        assert_eq!(cut("abcdef", 4), "abc…");
        assert_eq!(pad("日本語", 5), "日本…");
        assert_eq!(pad("日本", 5), "日本 ");
        assert_eq!((cut("ab", 2), cut("ab", 0), pad("a", 3)), ("ab".into(), String::new(), "a  ".into()));
    }

    #[test]
    fn colors_can_be_turned_off() {
        let lines = [vec![(Style::Download, "x".to_owned())], Vec::new()];
        assert!(paint(&lines, (9, 9), true).contains("\x1b[0;38;5;33mx"));
        let plain = paint(&lines, (9, 9), false);
        assert!(plain.contains("\x1b[0;0mx") && plain.contains("\r\n "));
    }
}
