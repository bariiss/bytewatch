//! The icon in the panel of the desktop, with its menu.
//!
//! Desktops show it when they support "StatusNotifierItem": KDE Plasma, Xfce,
//! Cinnamon, and GNOME with the extension that Ubuntu installs. The panel asks us
//! for everything over D-Bus, so this is a small server.

use crate::dbus::{Body, Bus, Head, Kind, Message, Values, call};
use crate::gfx::Image;
use crate::ui::TITLE;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Only one copy of the program can have this name.
const NAME: &str = "io.github.bariiss.Bytewatch";
const BUS: [&str; 3] = ["org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus"];
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const ITEM: &str = "org.kde.StatusNotifierItem";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const MENU_PATH: &str = "/StatusNotifierItem/Menu";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";

/// Panels read the menu again when it is opened. For those that do not, it is
/// announced so often.
const ANNOUNCE_EVERY: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Open,
    SmallWindow,
    Settings,
    About,
    Website,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum News {
    /// Whether a panel shows the icon.
    Shown(bool),
    Chosen(Choice),
}

/// One line of the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    Separator,
    /// Nothing happens without a choice.
    Text(String, Option<Choice>),
}

/// What the panel shows.
#[derive(Clone, Default)]
pub struct Look {
    /// The logo in several sizes.
    pub icons: Arc<[Image]>,
    /// The first line is a title.
    pub tip: String,
    pub label: String,
    pub menu: Vec<Line>,
    pub rtl: bool,
}

#[derive(Default)]
struct State {
    look: Look,
    /// Grows with each change of the menu.
    revision: u32,
    /// The revision that the panel knows.
    known: u32,
    announced: Option<Instant>,
}

impl State {
    // D-Bus panels may dispatch an event from a previous layout. Number
    // from the fixed actions at the bottom, and never reuse an ID for
    // another command, even if the optional rows above them change.
    fn menu_id(&self, index: usize) -> usize {
        let kind = match self.look.menu[index] {
            Line::Separator => 0,
            Line::Text(_, None) => 1,
            Line::Text(_, Some(choice)) => 2 + choice as usize,
        };
        (self.look.menu.len() - index) * 16 + kind
    }

    fn menu_line(&self, id: usize) -> Option<&Line> {
        let index = self.look.menu.len().checked_sub(id / 16)?;
        let line = self.look.menu.get(index)?;
        (self.menu_id(index) == id).then_some(line)
    }
}

pub struct Tray {
    writer: Arc<Mutex<Bus>>,
    state: Arc<Mutex<State>>,
}

/// What became of the start.
pub enum Start {
    Running(Tray),
    /// Another copy runs already. Its window was opened.
    Elsewhere,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tray {
    /// Fails when there is no message bus, which only means that there is no icon.
    /// `open_other` says whether the user wants to see a copy that runs already.
    pub fn start(
        look: Look,
        open_other: bool,
        news: impl Fn(News) -> bool + Send + 'static,
    ) -> io::Result<Start> {
        const DO_NOT_QUEUE: u32 = 4;
        const TAKEN: u32 = 3;
        let mut bus = Bus::session()?;
        let mut body = Body::default();
        body.text(NAME);
        body.number(DO_NOT_QUEUE);
        let [service, path, interface] = BUS;
        let answer = bus.call(service, path, interface, "RequestName", "su", &body.0)?;
        if answer.values().number() == Some(TAKEN) {
            if open_other {
                let mut body = Body::default();
                body.signed(0);
                body.signed(0);
                bus.call(NAME, ITEM_PATH, ITEM, "Activate", "ii", &body.0)?;
            }
            return Ok(Start::Elsewhere);
        }
        // Tells us when a panel starts or ends.
        for rule in [
            format!("type='signal',sender='{service}',member='NameOwnerChanged',arg0='{WATCHER}'"),
            format!("type='signal',sender='{WATCHER}',interface='{WATCHER}'"),
        ] {
            let mut body = Body::default();
            body.text(&rule);
            bus.call(service, path, interface, "AddMatch", "s", &body.0)?;
        }
        let (reader, writer) = bus.split()?;
        let tray = Self {
            writer: Arc::new(Mutex::new(writer)),
            state: Arc::new(Mutex::new(State { look, revision: 1, ..State::default() })),
        };
        let mut server = Server {
            reader,
            writer: Arc::clone(&tray.writer),
            state: Arc::clone(&tray.state),
            news: Box::new(news),
            registering: None,
            asking: None,
        };
        std::thread::spawn(move || {
            if let Err(error) = server.run() {
                eprintln!("bytewatch: the panel icon is gone: {error}");
            }
            (server.news)(News::Shown(false));
        });
        Ok(Start::Running(tray))
    }

    /// Shows something else. The icons stay.
    pub fn update(&self, new: Look) {
        let mut state = lock(&self.state);
        let mut signals = Vec::new();
        if state.look.tip != new.tip {
            signals.push((ITEM_PATH, ITEM, "NewToolTip", "", Body::default()));
        }
        if state.look.label != new.label {
            let mut body = Body::default();
            body.text(&new.label);
            body.text(&new.label);
            signals.push((ITEM_PATH, ITEM, "XAyatanaNewLabel", "ss", body));
        }
        if state.look.menu != new.menu {
            state.revision += 1;
        }
        let announced = state.announced.is_some_and(|at| at.elapsed() < ANNOUNCE_EVERY);
        if state.known != state.revision && !announced {
            state.announced = Some(Instant::now());
            let mut body = Body::default();
            body.number(state.revision);
            body.signed(0);
            signals.push((MENU_PATH, MENU, "LayoutUpdated", "ui", body));
        }
        state.look = Look { icons: Arc::clone(&state.look.icons), ..new };
        drop(state);
        let mut writer = lock(&self.writer);
        for (path, interface, member, signature, body) in signals {
            let head = Head { kind: Kind::Signal, ..call(["", path, interface, member, signature]) };
            // The other thread notices when the connection is broken.
            let _ = writer.send(&head, &body.0);
        }
    }
}

struct Server {
    reader: Bus,
    writer: Arc<Mutex<Bus>>,
    state: Arc<Mutex<State>>,
    /// Returns whether anyone still listens.
    news: Box<dyn Fn(News) -> bool + Send>,
    /// Numbers of the calls that we wait for. Waiting for them right here would
    /// miss the questions that the panel has in the meantime.
    registering: Option<u32>,
    asking: Option<u32>,
}

impl Server {
    fn run(&mut self) -> io::Result<()> {
        self.register()?;
        loop {
            let message = self.reader.read()?;
            let answers = message.head.answers;
            let goes_on = match message.head.kind {
                Kind::Call => self.serve(&message)?,
                Kind::Signal => self.panel_changed(&message)?,
                Kind::Return if answers.is_some() && answers == self.registering => {
                    // Someone keeps a list of icons, but does anyone show it?
                    let mut body = Body::default();
                    body.text(WATCHER);
                    body.text("IsStatusNotifierHostRegistered");
                    let head = call([WATCHER, WATCHER_PATH, PROPERTIES, "Get", "ss"]);
                    self.asking = Some(lock(&self.writer).send(&head, &body.0)?);
                    true
                }
                Kind::Return if answers.is_some() && answers == self.asking => {
                    let mut values = message.body.values();
                    let is_shown = values.signature() == Some("b") && values.number() == Some(1);
                    (self.news)(News::Shown(is_shown))
                }
                Kind::Error if answers.is_some() && [self.registering, self.asking].contains(&answers) => {
                    (self.news)(News::Shown(false))
                }
                Kind::Return | Kind::Error | Kind::Other => true,
            };
            if !goes_on {
                return Ok(());
            }
        }
    }

    /// Asks for a place in the panel.
    fn register(&mut self) -> io::Result<()> {
        let mut body = Body::default();
        body.text(ITEM_PATH);
        let head = call([WATCHER, WATCHER_PATH, WATCHER, "RegisterStatusNotifierItem", "s"]);
        self.registering = Some(lock(&self.writer).send(&head, &body.0)?);
        Ok(())
    }

    fn panel_changed(&mut self, message: &Message) -> io::Result<bool> {
        match message.head.member.as_str() {
            "NameOwnerChanged" => {
                let mut values = message.body.values();
                let (_, _, owner) = (values.text(), values.text(), values.text());
                if owner.is_none_or(str::is_empty) {
                    return Ok((self.news)(News::Shown(false)));
                }
                self.register()?;
            }
            "StatusNotifierHostRegistered" | "StatusNotifierHostUnregistered" => self.register()?,
            _ => {}
        }
        Ok(true)
    }

    fn serve(&self, message: &Message) -> io::Result<bool> {
        let mut state = lock(&self.state);
        let (answer, choices) = answer(message, &mut state);
        drop(state);
        lock(&self.writer).answer(message, answer)?;
        Ok(choices.into_iter().all(|choice| (self.news)(News::Chosen(choice))))
    }
}

type Reply = Option<(&'static str, Body)>;

/// What to answer to a call, and what the user chose with it.
fn answer(message: &Message, state: &mut State) -> (Reply, Vec<Choice>) {
    let mut values = message.body.values();
    let is_menu = message.head.path == MENU_PATH;
    let mut chosen = Vec::new();
    let nothing = || Some(("", Body::default()));
    let reply = match message.head.member.as_str() {
        "Get" => {
            let name = (values.text(), values.text()).1.unwrap_or_default();
            let all = if is_menu { menu_properties(state) } else { item_properties(state) };
            let found = all.into_iter().find(|(known, ..)| *known == name);
            found.map(|(_, signature, value)| {
                let mut body = Body::default();
                put(&mut body, signature, value);
                ("v", body)
            })
        }
        "GetAll" => {
            let mut body = Body::default();
            let all = if is_menu { menu_properties(state) } else { item_properties(state) };
            dictionary(&mut body, all);
            Some(("a{sv}", body))
        }
        "Ping" => nothing(),
        // A click, wherever it was.
        "Activate" | "SecondaryActivate" if !is_menu => {
            chosen.push(Choice::Open);
            nothing()
        }
        "ContextMenu" | "Scroll" | "ProvideXdgActivationToken" if !is_menu => nothing(),
        "GetLayout" if is_menu => {
            let (parent, depth) = (values.number().unwrap_or(0), values.number().unwrap_or(0));
            state.known = state.revision;
            layout(state, parent as usize, depth != 0).map(|body| ("u(ia{sv}av)", body))
        }
        "GetGroupProperties" if is_menu => {
            let mut wanted = Vec::new();
            let mut ids = values.array(4);
            while let Some(id) = ids.as_mut().and_then(Values::number) {
                wanted.push(id as usize);
            }
            let mut body = Body::default();
            body.array(8, |body| {
                for id in std::iter::once(0).chain((0..state.look.menu.len()).map(|i| state.menu_id(i))) {
                    if let Some(properties) = line_properties(state, id)
                        && (wanted.is_empty() || wanted.contains(&id))
                    {
                        body.align(8);
                        body.signed(id as i32);
                        dictionary(body, properties);
                    }
                }
            });
            Some(("a(ia{sv})", body))
        }
        "GetProperty" if is_menu => {
            let (id, name) = (values.number().unwrap_or(0), values.text().unwrap_or_default());
            let all = line_properties(state, id as usize).unwrap_or_default();
            all.into_iter().find(|(known, ..)| *known == name).map(|(_, signature, value)| {
                let mut body = Body::default();
                put(&mut body, signature, value);
                ("v", body)
            })
        }
        "Event" if is_menu => {
            let (id, event) = (values.number(), values.text());
            chosen.extend(clicked(state, id, event));
            nothing()
        }
        "EventGroup" if is_menu => {
            let mut events = values.array(8);
            while let Some(events) = events.as_mut().filter(|events| !events.is_empty()) {
                events.align(8);
                let (id, event) = (events.number(), events.text());
                chosen.extend(clicked(state, id, event));
                if events.skip_variant().and_then(|()| events.number()).is_none() {
                    break;
                }
            }
            let mut body = Body::default();
            body.array(4, |_| {}); // All of them were known.
            Some(("ai", body))
        }
        "AboutToShow" if is_menu => {
            let mut body = Body::default();
            body.number(u32::from(state.known != state.revision));
            Some(("b", body))
        }
        "AboutToShowGroup" if is_menu => {
            let mut body = Body::default();
            body.array(4, |body| {
                if state.known != state.revision {
                    body.signed(0);
                }
            });
            body.array(4, |_| {});
            Some(("aiai", body))
        }
        _ => None,
    };
    (reply, chosen)
}

fn clicked(state: &State, id: Option<u32>, event: Option<&str>) -> Option<Choice> {
    let line = state.menu_line(id? as usize)?;
    match line {
        Line::Text(_, choice) if event == Some("clicked") => *choice,
        _ => None,
    }
}

/// The values that properties can have.
enum Value {
    Text(String),
    Number(u32),
    Icons(Arc<[Image]>),
    /// Title and text.
    Tip(String, String),
    None,
}

type Properties = Vec<(&'static str, &'static str, Value)>;

fn put(body: &mut Body, signature: &'static str, value: Value) {
    let icons = |body: &mut Body, icons: &[Image]| {
        body.array(8, |body| {
            for icon in icons {
                body.align(8);
                body.signed(icon.width as i32);
                body.signed(icon.height as i32);
                body.array(1, |body| {
                    body.0.extend(icon.pixels.iter().flat_map(|[r, g, b, a]| [*a, *r, *g, *b]));
                });
            }
        });
    };
    body.variant(signature, |body| match value {
        Value::Text(text) => body.text(&text),
        Value::Number(number) => body.number(number),
        Value::Icons(all) => icons(body, &all),
        Value::Tip(title, text) => {
            body.align(8);
            body.text("");
            icons(body, &[]);
            body.text(&title);
            body.text(&text);
        }
        Value::None => body.array(4, |_| {}),
    });
}

fn dictionary(body: &mut Body, properties: Properties) {
    body.array(8, |body| {
        for (name, signature, value) in properties {
            body.align(8);
            body.text(name);
            put(body, signature, value);
        }
    });
}

fn item_properties(state: &State) -> Properties {
    let look = &state.look;
    let (title, details) = look.tip.split_once('\n').unwrap_or((TITLE, ""));
    let tip = Value::Tip(title.to_owned(), details.to_owned());
    let text = |text: &str| Value::Text(text.to_owned());
    vec![
        ("Category", "s", text("SystemServices")),
        ("Id", "s", text("bytewatch")),
        ("Title", "s", text(TITLE)),
        ("Status", "s", text("Active")),
        ("WindowId", "i", Value::Number(0)),
        ("IconThemePath", "s", text("")),
        ("IconName", "s", text("")),
        ("IconPixmap", "a(iiay)", Value::Icons(Arc::clone(&look.icons))),
        ("OverlayIconName", "s", text("")),
        ("OverlayIconPixmap", "a(iiay)", Value::Icons(Arc::default())),
        ("AttentionIconName", "s", text("")),
        ("AttentionIconPixmap", "a(iiay)", Value::Icons(Arc::default())),
        ("AttentionMovieName", "s", text("")),
        ("ToolTip", "(sa(iiay)ss)", tip),
        ("ItemIsMenu", "b", Value::Number(0)),
        ("Menu", "o", text(MENU_PATH)),
        ("XAyatanaLabel", "s", text(&look.label)),
        ("XAyatanaLabelGuide", "s", text(&look.label)),
    ]
}

fn menu_properties(state: &State) -> Properties {
    let direction = if state.look.rtl { "rtl" } else { "ltr" };
    vec![
        ("Version", "u", Value::Number(3)),
        ("TextDirection", "s", Value::Text(direction.to_owned())),
        ("Status", "s", Value::Text("normal".to_owned())),
        ("IconThemePath", "as", Value::None),
    ]
}

/// Line 0 is the menu itself.
fn line_properties(state: &State, id: usize) -> Option<Properties> {
    if id == 0 {
        return Some(vec![("children-display", "s", Value::Text("submenu".to_owned()))]);
    }
    Some(match state.menu_line(id)? {
        Line::Separator => vec![("type", "s", Value::Text("separator".to_owned()))],
        Line::Text(text, choice) => vec![
            // A single underscore marks a letter for the keyboard.
            ("label", "s", Value::Text(text.replace('_', "__"))),
            ("enabled", "b", Value::Number(choice.is_some().into())),
        ],
    })
}

/// A line and, if wanted, those below it.
fn layout(state: &State, parent: usize, with_children: bool) -> Option<Body> {
    let mut body = Body::default();
    body.number(state.revision);
    body.align(8);
    body.signed(parent as i32);
    dictionary(&mut body, line_properties(state, parent)?);
    let children = if parent == 0 && with_children { state.look.menu.len() } else { 0 };
    body.array(1, |body| {
        for index in 0..children {
            let id = state.menu_id(index);
            body.variant("(ia{sv}av)", |body| {
                body.align(8);
                body.signed(id as i32);
                dictionary(body, line_properties(state, id).unwrap_or_default());
                body.array(1, |_| {});
            });
        }
    });
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        let line = |text: &str, choice| Line::Text(text.to_owned(), choice);
        let menu = vec![line("a_b", None), Line::Separator, line("Quit", Some(Choice::Quit))];
        let look = Look { tip: "Bytewatch\n1 KB/s".into(), menu, ..Look::default() };
        State { look, revision: 3, ..State::default() }
    }

    fn ask(state: &mut State, path: &str, method: &str, body: Body) -> (Reply, Vec<Choice>) {
        answer(&Message::arrived(call(["", path, "", method, ""]), body), state)
    }

    #[test]
    fn the_menu_has_all_lines() {
        let mut state = state();
        let mut body = Body::default();
        body.signed(0);
        body.signed(-1);
        body.array(4, |_| {});
        let (reply, chosen) = ask(&mut state, MENU_PATH, "GetLayout", body);
        let (signature, body) = reply.unwrap();
        assert_eq!((signature, chosen.len(), state.known), ("u(ia{sv}av)", 0, 3));
        let mut values = Values::of(&body);
        assert_eq!(values.number(), Some(3));
        values.align(8);
        assert_eq!(values.number(), Some(0));
        let mut properties = values.array(8).unwrap();
        assert_eq!(properties.text(), Some("children-display"));
        let mut children = values.array(1).unwrap();
        let mut ids = Vec::new();
        while !children.is_empty() {
            assert_eq!(children.signature(), Some("(ia{sv}av)"));
            children.align(8);
            ids.push(children.number().unwrap());
            children.array(8).unwrap();
            children.array(1).unwrap();
        }
        assert_eq!(ids, [0, 1, 2].map(|i| state.menu_id(i) as u32));
        assert!(values.is_empty());
        // There is no such line.
        let mut body = Body::default();
        body.signed(9);
        body.signed(-1);
        assert!(ask(&mut state, MENU_PATH, "GetLayout", body).0.is_none());
    }

    #[test]
    fn stale_menu_clicks_cannot_turn_into_another_command() {
        let mut state = state();
        let quit = state.menu_id(2) as u32;
        state.look.menu.insert(0, Line::Text("Browser".into(), Some(Choice::Open)));
        let browser = state.menu_id(0) as u32;
        assert_eq!(clicked(&state, Some(quit), Some("clicked")), Some(Choice::Quit));
        state.look.menu[0] = Line::Text("Limit".into(), Some(Choice::Settings));
        assert_eq!(clicked(&state, Some(browser), Some("clicked")), None);
        state.look.menu.remove(0);
        assert_eq!(clicked(&state, Some(browser), Some("clicked")), None);
    }

    #[test]
    fn only_clicks_on_a_choice_count() {
        let mut state = state();
        let [label, divider, quit] = [0, 1, 2].map(|i| state.menu_id(i) as i32);
        let mut event = |id, name: &str| {
            let mut body = Body::default();
            body.signed(id);
            body.text(name);
            body.variant("i", |body| body.signed(0));
            body.number(0);
            ask(&mut state, MENU_PATH, "Event", body).1
        };
        assert_eq!(event(quit, "clicked"), [Choice::Quit]);
        for (id, name) in
            [(quit, "hovered"), (label, "clicked"), (divider, "clicked"), (0, "clicked"), (-1, "clicked")]
        {
            assert!(event(id, name).is_empty());
        }
        let mut body = Body::default();
        body.array(8, |body| {
            for name in ["hovered", "clicked"] {
                body.align(8);
                body.signed(quit);
                body.text(name);
                body.variant("s", |body| body.text(""));
                body.number(0);
            }
        });
        assert_eq!(ask(&mut state, MENU_PATH, "EventGroup", body).1, [Choice::Quit]);
        assert_eq!(ask(&mut state, ITEM_PATH, "Activate", Body::default()).1, [Choice::Open]);
        assert!(ask(&mut state, MENU_PATH, "Activate", Body::default()).0.is_none());
        // Broken questions do no harm.
        for method in ["Get", "GetProperty", "Event", "EventGroup", "GetGroupProperties", "Nonsense"] {
            for path in [ITEM_PATH, MENU_PATH] {
                assert!(ask(&mut state, path, method, Body(vec![255; 7])).1.is_empty());
            }
        }
    }

    #[test]
    fn letters_for_the_keyboard_are_not_invented() {
        let mut state = state();
        let mut body = Body::default();
        body.signed(state.menu_id(0) as i32);
        body.text("label");
        let (_, body) = ask(&mut state, MENU_PATH, "GetProperty", body).0.unwrap();
        let mut values = Values::of(&body);
        assert_eq!((values.signature(), values.text()), (Some("s"), Some("a__b")));
    }
}
