//! Linux window: speaks X11 directly, which also covers Wayland desktops
//! through XWayland.

mod dbus;
mod protocol;
#[cfg(target_env = "gnu")]
mod text;

use super::autostart;
use crate::collect::{self, Update};
use crate::gfx::DrawText;
use crate::ui::{App, DEFAULT_SIZE, Event, Key, MIN_SIZE, Response, TITLE, WEBSITE};
use dbus::Notifier;
use protocol::{Connection, Message, read_message, u16_at, u32_at};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

enum Input {
    Server(Message),
    Disconnected,
    Measured(Update),
}

/// A fully static program cannot load the libraries that draw other scripts.
pub fn draw_text() -> Option<DrawText> {
    #[cfg(target_env = "gnu")]
    return text::is_available().then_some(text::draw);
    #[cfg(not(target_env = "gnu"))]
    None
}

/// Where programs store their settings, by the XDG rules.
fn config_folder() -> Option<PathBuf> {
    let folder = |variable: &str| std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_absolute());
    folder("XDG_CONFIG_HOME").or_else(|| Some(folder("HOME")?.join(".config")))
}

pub fn settings_folder() -> Option<PathBuf> {
    Some(config_folder()?.join("bytewatch"))
}

/// Changes each time the system starts.
pub fn boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok().map(|id| id.trim().to_owned())
}

/// Languages from the environment, best first.
pub fn languages() -> Vec<String> {
    let variable = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    languages_from(&variable)
}

fn languages_from(variable: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let Some(locale) = ["LC_ALL", "LC_MESSAGES", "LANG"].into_iter().find_map(variable) else {
        return Vec::new();
    };
    // "C" turns translations off, also those in the list.
    if locale == "C" || locale == "POSIX" || locale.starts_with("C.") {
        return Vec::new();
    }
    let list = variable("LANGUAGE").unwrap_or_default();
    list.split(':').filter(|name| !name.is_empty()).chain([locale.as_str()]).map(str::to_owned).collect()
}

/// Desktops start what is in the autostart folder.
pub fn open_at_login(on: Option<bool>) -> Option<bool> {
    let file = config_folder()?.join("autostart/bytewatch.desktop");
    Some(autostart::switch(&file, on, |program| {
        // Quoted twice: once for the command and once for the file format.
        let escaped: String = program
            .chars()
            .flat_map(|c| match c {
                '"' | '`' | '$' | '\\' => vec!['\\', '\\', c],
                '%' => vec!['%', '%'],
                c => vec![c],
            })
            .collect();
        format!("[Desktop Entry]\nType=Application\nName={TITLE}\nExec=\"{escaped}\"\nIcon=bytewatch\n")
    }))
}

/// We only find out when we try.
pub fn notifications_off() -> bool {
    false
}

/// There is no icon to start in, so the window always opens.
pub fn run(app: App, _hidden: bool) -> Result<(), String> {
    Window::open(app).and_then(Window::run).map_err(|error| error.to_string())
}

struct Window {
    app: App,
    x: Connection,
    window: u32,
    gc: u32,
    delete_window: u32,
    atoms: Atoms,
    notifier: Notifier,
    /// Whether the window is the small one right now.
    small: bool,
    /// Where the window is, if the window manager told.
    position: Option<(i32, i32)>,
    /// Position and size that the full window goes back to.
    full: (Option<(i32, i32)>, (u16, u16)),
    keys: Vec<(u8, [u32; 2])>,
    size: (u16, u16),
    scale: f32,
    dark: bool,
}

/// Names that window managers understand.
struct Atoms {
    state: u32,
    above: u32,
    sticky: u32,
    decorations: u32,
    move_resize: u32,
}

/// What the event loop does after a message.
#[derive(PartialEq, Eq)]
enum Next {
    Wait,
    Redraw,
    Quit,
}

impl Window {
    fn open(mut app: App) -> io::Result<Self> {
        let mut x = Connection::open()?;
        let resources = x.string_property(x.root(), protocol::RESOURCE_MANAGER).unwrap_or_default();
        let scale = scale_from(&resources);
        let pixels = |points: f32| (points * scale).round() as u16;
        let size = (pixels(DEFAULT_SIZE.0), pixels(DEFAULT_SIZE.1));

        let (protocols, delete_window) = (x.atom("WM_PROTOCOLS")?, x.atom("WM_DELETE_WINDOW")?);
        let (utf8, net_name) = (x.atom("UTF8_STRING")?, x.atom("_NET_WM_NAME")?);
        let keys = x.key_symbols()?;
        let (window, gc) = x.create_window(size.0, size.1)?;
        x.set_text(window, protocol::WM_NAME, protocol::STRING, TITLE)?;
        x.set_text(window, net_name, utf8, TITLE)?;
        x.set_text(window, protocol::WM_CLASS, protocol::STRING, "bytewatch\0bytewatch\0")?;
        x.set_values(window, protocols, protocol::ATOM, &[delete_window])?;
        const ICON: usize = 64;
        let mut icon = vec![ICON as u32, ICON as u32];
        icon.extend(app.icon(ICON).pixels.iter().map(|[r, g, b, a]| u32::from_be_bytes([*a, *r, *g, *b])));
        let net_icon = x.atom("_NET_WM_ICON")?;
        x.set_values(window, net_icon, protocol::CARDINAL, &icon)?;
        let atoms = Atoms {
            state: x.atom("_NET_WM_STATE")?,
            above: x.atom("_NET_WM_STATE_ABOVE")?,
            sticky: x.atom("_NET_WM_STATE_STICKY")?,
            decorations: x.atom("_MOTIF_WM_HINTS")?,
            move_resize: x.atom("_NET_WM_MOVERESIZE")?,
        };
        let mut this = Self {
            app,
            x,
            window,
            gc,
            delete_window,
            atoms,
            notifier: Notifier::start(),
            small: false,
            position: None,
            full: (None, size),
            keys,
            size,
            scale,
            dark: prefers_dark(),
        };
        this.set_size_limits()?;
        if this.app.is_small() {
            // Before a window is shown, its state is a property.
            let states = [this.atoms.above, this.atoms.sticky];
            this.x.set_values(window, this.atoms.state, protocol::ATOM, &states)?;
            this.change_window()?;
        }
        this.x.map_window(window)?;
        Ok(this)
    }

    fn pixels(&self, (width, height): (f32, f32)) -> (u16, u16) {
        ((width * self.scale).round() as u16, (height * self.scale).round() as u16)
    }

    /// The full window has a smallest size, the small one a fixed size.
    fn set_size_limits(&mut self) -> io::Result<()> {
        const MINIMUM: u32 = 1 << 4;
        const MAXIMUM: u32 = 1 << 5;
        const GRAVITY: u32 = 1 << 9;
        /// Positions mean the content, wherever a title bar comes or goes.
        const STATIC: u32 = 10;
        let (width, height) = self.pixels(if self.small { self.app.small_size() } else { MIN_SIZE });
        let mut hints = [0u32; 18];
        hints[0] = MINIMUM | GRAVITY;
        (hints[5], hints[6]) = (width.into(), height.into());
        hints[17] = STATIC;
        if self.small {
            hints[0] |= MAXIMUM;
            (hints[7], hints[8]) = (width.into(), height.into());
        }
        self.x.set_values(self.window, protocol::WM_NORMAL_HINTS, protocol::WM_SIZE_HINTS, &hints)
    }

    /// Turns the window into the full or the small one, whichever the user wants.
    fn change_window(&mut self) -> io::Result<()> {
        const DECORATIONS: u32 = 1 << 1;
        const FROM_PROGRAM: u32 = 1;
        let small = self.app.is_small();
        if small == self.small {
            return Ok(());
        }
        self.small = small;
        let (position, size) = if small {
            self.full = (self.position, self.size);
            let size = self.pixels(self.app.small_size());
            // The right end of the title bar, where the pointer often is.
            let right = i32::from(self.size.0) - i32::from(size.0);
            (self.position.map(|(x, y)| (x + right, y)), size)
        } else {
            self.full
        };
        let hints = [DECORATIONS, 0, u32::from(!small), 0, 0];
        let kind = self.atoms.decorations;
        self.x.set_values(self.window, kind, kind, &hints)?;
        self.set_size_limits()?;
        let states = [u32::from(small), self.atoms.above, self.atoms.sticky, FROM_PROGRAM, 0];
        self.x.ask_manager(self.window, self.atoms.state, states)?;
        // Window managers only tell when the user moves the window.
        self.position = position;
        let (x, y) = position.unzip();
        self.x.configure(self.window, [x, y, Some(size.0.into()), Some(size.1.into())])
    }

    /// Lets the pointer that was just pressed at a point of the screen drag the
    /// window.
    fn move_window(&mut self, (x, y): (i16, i16)) -> io::Result<()> {
        const MOVE: u32 = 8;
        const LEFT_BUTTON: u32 = 1;
        const FROM_PROGRAM: u32 = 1;
        self.x.release_pointer()?;
        let [x, y] = [x, y].map(|at| i32::from(at).cast_unsigned());
        self.x.ask_manager(self.window, self.atoms.move_resize, [x, y, MOVE, LEFT_BUTTON, FROM_PROGRAM])
    }

    fn run(mut self) -> io::Result<()> {
        let (sender, inputs) = mpsc::channel();
        let mut reader = self.x.take_reader().ok_or_else(|| io::Error::other("no connection"))?;
        let events = sender.clone();
        std::thread::spawn(move || {
            while let Ok(message) = read_message(&mut reader) {
                if events.send(Input::Server(message)).is_err() {
                    return;
                }
            }
            let _ = events.send(Input::Disconnected);
        });
        collect::spawn(self.app.pace(), move |update| {
            let _ = sender.send(Input::Measured(update));
        });

        while let Ok(first) = inputs.recv() {
            // Handle everything that is waiting before drawing once.
            let mut dirty = false;
            for input in std::iter::once(first).chain(inputs.try_iter()) {
                match self.handle(input)? {
                    Next::Wait => {}
                    Next::Redraw => dirty = true,
                    Next::Quit => {
                        self.app.close();
                        return Ok(());
                    }
                }
            }
            if dirty {
                self.draw()?;
            }
        }
        Ok(())
    }

    fn handle(&mut self, input: Input) -> io::Result<Next> {
        let head = match input {
            Input::Disconnected => return Ok(Next::Quit),
            Input::Measured(update) => {
                self.app.update(update).into_iter().for_each(|message| self.notifier.show(message));
                return Ok(Next::Redraw);
            }
            Input::Server(message) => message.head,
        };
        let scale = self.scale;
        let point = || {
            let coordinate = |at| f32::from(u16_at(&head, at).cast_signed()) / scale;
            (coordinate(24), coordinate(26))
        };
        let event = match (head[0] & 0x7f, head[1]) {
            (2, code) => {
                const SHIFT: u16 = 1;
                const CONTROL: u16 = 4;
                const ALT: u16 = 8;
                let modifiers = u16_at(&head, 28);
                let Some((_, symbols)) = self.keys.iter().find(|(c, _)| *c == code) else {
                    return Ok(Next::Wait);
                };
                match symbols[usize::from(modifiers & SHIFT)] {
                    0x20 => Event::Key(Key::Space),
                    0xff08 => Event::Key(Key::Backspace),
                    0xff09 => Event::Key(Key::Tab),
                    0xff0d | 0xff8d => Event::Key(Key::Enter),
                    0xff1b => Event::Key(Key::Escape),
                    0xff52 => Event::Key(Key::Up),
                    0xff54 => Event::Key(Key::Down),
                    0x66 if modifiers & CONTROL != 0 => Event::Key(Key::Find),
                    0x2c if modifiers & CONTROL != 0 => Event::Key(Key::Settings),
                    0x74 if modifiers & CONTROL != 0 => Event::Key(Key::Small),
                    symbol => match character(symbol).filter(|_| modifiers & (CONTROL | ALT) == 0) {
                        Some(c) => Event::Text(c),
                        None => return Ok(Next::Wait),
                    },
                }
            }
            (4, 1) => Event::Click(point().0, point().1),
            (4, 4) => Event::Scroll(-56.0),
            (4, 5) => Event::Scroll(56.0),
            (6, _) => Event::PointerMoved(point().0, point().1),
            (8, _) => Event::PointerLeft,
            (12, _) => return Ok(Next::Redraw),
            (22, _) => {
                let size = (u16_at(&head, 20), u16_at(&head, 22));
                let changed = size != self.size;
                self.size = size;
                // Only the window manager knows the place on the screen.
                if head[0] & 0x80 != 0 {
                    let at = |at| i32::from(u16_at(&head, at).cast_signed());
                    self.position = Some((at(16), at(18)));
                }
                return Ok(if changed { Next::Redraw } else { Next::Wait });
            }
            (33, _) if u32_at(&head, 12) == self.delete_window => return Ok(Next::Quit),
            _ => return Ok(Next::Wait),
        };
        Ok(match self.app.handle(event) {
            Response::Nothing => Next::Wait,
            Response::MoveWindow => {
                self.move_window((u16_at(&head, 20).cast_signed(), u16_at(&head, 22).cast_signed()))?;
                Next::Wait
            }
            Response::SettingsChanged => {
                self.change_window()?;
                Next::Redraw
            }
            Response::Redraw | Response::RequestAccess => Next::Redraw,
            Response::OpenWebsite => {
                open_website();
                Next::Wait
            }
        })
    }

    fn draw(&mut self) -> io::Result<()> {
        let (width, height) = (usize::from(self.size.0), usize::from(self.size.1));
        let pixels = self.app.render(width, height, self.scale, self.dark);
        self.x.put_image(self.window, self.gc, width, pixels)
    }
}

/// The letter that a key symbol stands for.
fn character(symbol: u32) -> Option<char> {
    match symbol {
        0x21..=0x7e | 0xa0..=0xff => char::from_u32(symbol),
        // Turkish letters from the time before Unicode.
        0x1aa => Some('Ş'),
        0x1ba => Some('ş'),
        0x2a9 => Some('İ'),
        0x2ab => Some('Ğ'),
        0x2b9 => Some('ı'),
        0x2bb => Some('ğ'),
        0x0100_0100..=0x0110_ffff => char::from_u32(symbol - 0x0100_0000),
        _ => None,
    }
}

/// `xdg-open` is how Linux desktops open an address in the user's browser.
fn open_website() {
    if let Ok(mut opener) = std::process::Command::new("xdg-open").arg(WEBSITE).spawn() {
        // Collect its exit status, or it would stay around as a zombie.
        std::thread::spawn(move || opener.wait());
    }
}

/// Desktop environments publish the chosen scale as "Xft.dpi" (96 = 100%).
fn scale_from(resources: &str) -> f32 {
    let dpi = resources
        .lines()
        .find_map(|line| line.strip_prefix("Xft.dpi:")?.trim().parse::<f32>().ok())
        .filter(|dpi| dpi.is_finite());
    dpi.map_or(1.0, |dpi| (dpi / 96.0).clamp(1.0, 4.0))
}

/// `BYTEWATCH_THEME` wins, then the GTK settings. Dark when nothing is known.
fn prefers_dark() -> bool {
    if let Ok(theme) = std::env::var("BYTEWATCH_THEME") {
        return !theme.eq_ignore_ascii_case("light");
    }
    let Some(home) = std::env::var_os("HOME") else { return true };
    let settings = Path::new(&home).join(".config/gtk-3.0/settings.ini");
    std::fs::read_to_string(settings).map_or(true, |text| gtk_prefers_dark(&text))
}

fn gtk_prefers_dark(settings: &str) -> bool {
    let value = |key: &str| {
        settings.lines().find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then(|| value.trim().to_ascii_lowercase())
        })
    };
    match value("gtk-application-prefer-dark-theme").as_deref() {
        Some("1" | "true") => true,
        Some(_) => value("gtk-theme-name").is_some_and(|name| name.contains("dark")),
        None => value("gtk-theme-name").is_none_or(|name| name.contains("dark")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_comes_from_xft_dpi() {
        assert_eq!(scale_from("Xcursor.size:\t24\nXft.dpi:\t192\n"), 2.0);
        assert_eq!(scale_from("Xft.dpi: 60"), 1.0);
        assert_eq!(scale_from(""), 1.0);
    }

    #[test]
    fn languages_follow_the_locale_variables() {
        let languages = |values: &[(&str, &str)]| {
            languages_from(&|name| {
                values.iter().find(|(known, _)| *known == name).map(|(_, value)| (*value).to_owned())
            })
        };
        assert_eq!(languages(&[("LANG", "tr_TR.UTF-8")]), ["tr_TR.UTF-8"]);
        assert_eq!(languages(&[("LANG", "en_US"), ("LANGUAGE", "de:fr")]), ["de", "fr", "en_US"]);
        assert_eq!(languages(&[("LANG", "tr_TR"), ("LC_ALL", "C.UTF-8"), ("LANGUAGE", "de")]), [""; 0]);
        assert_eq!(languages(&[]), [""; 0]);
    }

    #[test]
    fn gtk_settings_choose_the_theme() {
        assert!(gtk_prefers_dark("gtk-application-prefer-dark-theme=1"));
        assert!(gtk_prefers_dark("gtk-theme-name=Adwaita-dark"));
        assert!(!gtk_prefers_dark("gtk-theme-name=Adwaita"));
        assert!(!gtk_prefers_dark("gtk-application-prefer-dark-theme = false"));
    }
}
