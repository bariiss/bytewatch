//! Desktop notifications: the part of the D-Bus protocol that they need.
//!
//! The connection stays open, because some desktops remove the messages of a
//! program that left the bus.

use crate::ui::TITLE;
use std::io::{self, Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// Nothing on the way takes longer than this when it works.
const PATIENCE: Duration = Duration::from_secs(5);
/// No answer to our requests is longer.
const LONGEST: usize = 1 << 20;

/// Shows messages from a thread of its own, so a slow desktop holds up nothing.
pub struct Notifier(Sender<String>);

impl Notifier {
    pub fn start() -> Self {
        let (sender, messages) = channel();
        std::thread::spawn(move || deliver(&messages));
        Self(sender)
    }

    pub fn show(&self, message: String) {
        let _ = self.0.send(message);
    }
}

fn deliver(messages: &Receiver<String>) {
    let mut bus = None;
    while let Ok(message) = messages.recv() {
        // A connection that broke in the meantime gets a second chance.
        let mut result = Err(io::Error::other("not connected"));
        for _ in 0..2 {
            result = match &mut bus {
                Some(bus) => notify(bus, &message),
                None => Bus::open().and_then(|new| notify(bus.insert(new), &message)),
            };
            if result.is_ok() {
                break;
            }
            bus = None;
        }
        if let Err(error) = result {
            eprintln!("bytewatch: cannot show a notification: {error}");
        }
    }
}

fn notify(bus: &mut Bus, message: &str) -> io::Result<()> {
    const DEFAULT_TIME: i32 = -1;
    let mut body = Body::default();
    body.text(TITLE);
    body.number(0); // Replaces no other message.
    body.text("bytewatch");
    body.text(TITLE);
    // Many desktops read the text as markup.
    body.text(&message.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"));
    body.number(0); // No buttons.
    body.number(0); // No hints, whose entries would start at a multiple of 8.
    body.align(8);
    body.number(DEFAULT_TIME.cast_unsigned());
    let service = "org.freedesktop.Notifications";
    bus.call(service, "/org/freedesktop/Notifications", service, "Notify", "susssasa{sv}i", &body.0)
}

struct Bus {
    stream: UnixStream,
    serial: u32,
}

impl Bus {
    fn open() -> io::Result<Self> {
        let user = geteuid();
        let address = std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .unwrap_or_else(|_| format!("unix:path=/run/user/{user}/bus"));
        let stream = connect(&address)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(PATIENCE))?;
        let mut bus = Self { stream, serial: 0 };
        let id: String = user.to_string().bytes().map(|digit| format!("{digit:02x}")).collect();
        bus.stream.write_all(format!("\0AUTH EXTERNAL {id}\r\n").as_bytes())?;
        if !bus.line()?.starts_with("OK ") {
            return Err(io::Error::other("the session bus refused us"));
        }
        bus.stream.write_all(b"BEGIN\r\n")?;
        let name = "org.freedesktop.DBus";
        bus.call(name, "/org/freedesktop/DBus", name, "Hello", "", &[])?;
        Ok(bus)
    }

    fn line(&mut self) -> io::Result<String> {
        const LONGEST_LINE: usize = 1000;
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") && line.len() < LONGEST_LINE {
            let mut byte = [0];
            self.stream.read_exact(&mut byte)?;
            line.push(byte[0]);
        }
        Ok(String::from_utf8_lossy(&line).into_owned())
    }

    /// Calls a method and waits until it is done.
    fn call(
        &mut self,
        service: &str,
        path: &str,
        interface: &str,
        method: &str,
        signature: &str,
        body: &[u8],
    ) -> io::Result<()> {
        const RETURN: u8 = 2;
        const ERROR: u8 = 3;
        self.serial += 1;
        let request = request(self.serial, [service, path, interface, method, signature], body);
        self.stream.write_all(&request)?;
        loop {
            let (kind, answers) = self.read()?;
            match kind {
                RETURN if answers == Some(self.serial) => return Ok(()),
                ERROR if answers == Some(self.serial) => {
                    return Err(io::Error::other(format!("{method} was refused")));
                }
                _ => {} // Signals, for example that a message was closed.
            }
        }
    }

    /// Kind of the next message, and which request it answers.
    fn read(&mut self) -> io::Result<(u8, Option<u32>)> {
        let mut head = [0u8; 16];
        self.stream.read_exact(&mut head)?;
        let little = head[0] == b'l';
        let number = |at: usize| number(&head[at..], little).unwrap_or(0) as usize;
        let (body, fields) = (number(4), number(12));
        if body > LONGEST || fields > LONGEST {
            return Err(io::Error::other("unexpected answer from the session bus"));
        }
        let mut rest = vec![0u8; fields.next_multiple_of(8) + body];
        self.stream.read_exact(&mut rest)?;
        Ok((head[1], reply_serial(&rest[..fields], little)))
    }
}

unsafe extern "C" {
    safe fn geteuid() -> u32;
}

/// Tries the addresses in a list such as "unix:path=/run/user/1000/bus,guid=1".
fn connect(addresses: &str) -> io::Result<UnixStream> {
    let mut result = Err(io::Error::other("no session bus found"));
    for address in addresses.split(';') {
        let Some(values) = address.strip_prefix("unix:") else { continue };
        for (key, value) in values.split(',').filter_map(|pair| pair.split_once('=')) {
            let value = unescape(value);
            result = match key {
                "path" => UnixStream::connect(value),
                "abstract" => {
                    SocketAddr::from_abstract_name(value).and_then(|name| UnixStream::connect_addr(&name))
                }
                _ => continue,
            };
            if result.is_ok() {
                return result;
            }
        }
    }
    result
}

/// Addresses write unusual characters as "%20".
fn unescape(text: &str) -> String {
    let mut parts = text.split('%');
    let mut out = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        match part.get(..2).and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                out.extend_from_slice(&part.as_bytes()[2..]);
            }
            None => out.extend_from_slice(part.as_bytes()),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Values one after the other, each at a multiple of its size.
#[derive(Default)]
struct Body(Vec<u8>);

impl Body {
    fn align(&mut self, to: usize) {
        self.0.resize(self.0.len().next_multiple_of(to), 0);
    }

    fn number(&mut self, value: u32) {
        self.align(4);
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn text(&mut self, text: &str) {
        self.number(text.len() as u32);
        self.0.extend_from_slice(text.as_bytes());
        self.0.push(0);
    }

    fn signature(&mut self, signature: &str) {
        self.0.push(signature.len() as u8);
        self.0.extend_from_slice(signature.as_bytes());
        self.0.push(0);
    }
}

/// A complete method call.
fn request(serial: u32, [service, path, interface, method, signature]: [&str; 5], body: &[u8]) -> Vec<u8> {
    const CALL: u8 = 1;
    const VERSION: u8 = 1;
    let mut fields = Body::default();
    let named =
        [(1, "o", path), (2, "s", interface), (3, "s", method), (6, "s", service), (8, "g", signature)];
    for (code, kind, value) in named.into_iter().filter(|(.., value)| !value.is_empty()) {
        fields.align(8);
        fields.0.push(code);
        fields.signature(kind);
        if kind == "g" { fields.signature(value) } else { fields.text(value) }
    }
    let mut out = Body(vec![b'l', CALL, 0, VERSION]);
    out.number(body.len() as u32);
    out.number(serial);
    out.number(fields.0.len() as u32);
    out.0.extend_from_slice(&fields.0);
    out.align(8);
    out.0.extend_from_slice(body);
    out.0
}

fn number(bytes: &[u8], little: bool) -> Option<u32> {
    let bytes = bytes.get(..4)?.try_into().ok()?;
    Some(if little { u32::from_le_bytes(bytes) } else { u32::from_be_bytes(bytes) })
}

/// Finds the number of the request in the fields of an answer.
fn reply_serial(fields: &[u8], little: bool) -> Option<u32> {
    const REPLY_SERIAL: u8 = 5;
    let mut at = 0;
    loop {
        at = usize::next_multiple_of(at, 8);
        let code = *fields.get(at)?;
        let kind_length = usize::from(*fields.get(at + 1)?);
        let kind = fields.get(at + 2..at + 2 + kind_length)?;
        at += 3 + kind_length;
        match kind {
            b"u" => {
                at = at.next_multiple_of(4);
                if code == REPLY_SERIAL {
                    return number(fields.get(at..)?, little);
                }
                at += 4;
            }
            b"g" => at += 2 + usize::from(*fields.get(at)?),
            b"s" | b"o" => {
                at = at.next_multiple_of(4);
                at = at.checked_add(number(fields.get(at..)?, little)? as usize)?.checked_add(5)?;
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_follow_the_alignment_rules() {
        let hello = request(1, ["a.b", "/a", "a.b", "Hello", ""], &[]);
        assert_eq!(&hello[..4], b"l\x01\0\x01");
        assert_eq!((number(&hello[4..], true), number(&hello[8..], true)), (Some(0), Some(1)));
        assert_eq!(hello.len() % 8, 0);
        // Path, at the first field: code, kind, length, text.
        assert_eq!(&hello[16..27], b"\x01\x01o\0\x02\0\0\0/a\0");
        let mut body = Body::default();
        body.text("ab");
        body.number(7);
        assert_eq!(body.0, b"\x02\0\0\0ab\0\0\x07\0\0\0");
    }

    #[test]
    fn answers_are_matched_to_requests() {
        let mut fields = Body::default();
        fields.0.push(6);
        fields.signature("s");
        fields.text(":1.5");
        fields.align(8);
        fields.0.push(5);
        fields.signature("u");
        fields.number(42);
        assert_eq!(reply_serial(&fields.0, true), Some(42));
        assert_eq!(reply_serial(&fields.0[..20], true), None);
        assert_eq!(reply_serial(&[6, 1, b's', 0, 255, 255, 255, 255], true), None);
        assert_eq!(reply_serial(&[], true), None);
    }

    #[test]
    fn addresses_can_contain_escapes() {
        assert_eq!(unescape("/tmp/a%20b%2"), "/tmp/a b2");
        assert!(connect("tcp:host=x;unix:guid=1").is_err());
    }
}
