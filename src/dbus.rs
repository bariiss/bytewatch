//! The part of the D-Bus protocol that Bytewatch needs: calling methods, and
//! answering the calls of others.

use std::io::{self, Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::time::Duration;

/// Nothing on the way takes longer than this when it works.
const PATIENCE: Duration = Duration::from_secs(5);
/// No message for us is longer.
const LONGEST: usize = 1 << 20;

pub struct Bus {
    stream: UnixStream,
    serial: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// One that a newer version of the protocol may bring.
    #[default]
    Other,
    Call,
    Return,
    Error,
    Signal,
}

impl Kind {
    const ALL: [Self; 5] = [Self::Other, Self::Call, Self::Return, Self::Error, Self::Signal];
}

/// What stands before the content of a message. Empty texts are left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Head {
    pub kind: Kind,
    pub path: String,
    pub interface: String,
    /// Name of the method or the signal.
    pub member: String,
    pub error: String,
    /// Number of the message that this one answers.
    pub answers: Option<u32>,
    pub destination: String,
    pub sender: String,
    /// Types of the values in the content.
    pub signature: String,
}

pub struct Message {
    pub head: Head,
    pub body: Answer,
    /// Whether the other side waits for an answer.
    pub wants_answer: bool,
    serial: u32,
}

impl Bus {
    /// The bus of the desktop.
    pub fn session() -> io::Result<Self> {
        let address = std::env::var("DBUS_SESSION_BUS_ADDRESS");
        Self::open(&address.unwrap_or_else(|_| format!("unix:path=/run/user/{}/bus", geteuid())))
    }

    /// The bus of the computer.
    pub fn system() -> io::Result<Self> {
        let address = std::env::var("DBUS_SYSTEM_BUS_ADDRESS");
        Self::open(address.as_deref().unwrap_or("unix:path=/var/run/dbus/system_bus_socket"))
    }

    fn open(address: &str) -> io::Result<Self> {
        let user = geteuid();
        let stream = connect(address)?;
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(PATIENCE))?;
        let mut bus = Self { stream, serial: 0 };
        let id: String = user.to_string().bytes().map(|digit| format!("{digit:02x}")).collect();
        bus.stream.write_all(format!("\0AUTH EXTERNAL {id}\r\n").as_bytes())?;
        if !bus.line()?.starts_with("OK ") {
            return Err(io::Error::other("the message bus refused us"));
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
        Ok(String::from_utf8_lossy_owned(line))
    }

    /// Two ends of the same connection, for reading and for writing. Reading then
    /// waits as long as it takes.
    pub fn split(self) -> io::Result<(Self, Self)> {
        self.stream.set_read_timeout(None)?;
        let reader = Self { stream: self.stream.try_clone()?, serial: 0 };
        Ok((reader, self))
    }

    /// Sends a message and returns its number.
    pub fn send(&mut self, head: &Head, body: &[u8]) -> io::Result<u32> {
        self.serial += 1;
        self.stream.write_all(&encode(self.serial, head, body))?;
        Ok(self.serial)
    }

    /// Answers a call, or says that there is no such method.
    pub fn answer(&mut self, call: &Message, answer: Option<(&str, Body)>) -> io::Result<()> {
        if !call.wants_answer {
            return Ok(());
        }
        let head =
            Head { answers: Some(call.serial), destination: call.head.sender.clone(), ..Head::default() };
        let (head, body) = match answer {
            Some((signature, body)) => {
                (Head { kind: Kind::Return, signature: signature.to_owned(), ..head }, body.0)
            }
            None => {
                let error = "org.freedesktop.DBus.Error.UnknownMethod".to_owned();
                (Head { kind: Kind::Error, error, ..head }, Vec::new())
            }
        };
        self.send(&head, &body).map(|_| ())
    }

    /// Calls a method and waits for its answer.
    pub fn call(
        &mut self,
        service: &str,
        path: &str,
        interface: &str,
        method: &str,
        signature: &str,
        body: &[u8],
    ) -> io::Result<Answer> {
        let serial = Some(self.send(&call([service, path, interface, method, signature]), body)?);
        loop {
            let message = self.read()?;
            match message.head.kind {
                Kind::Return if message.head.answers == serial => return Ok(message.body),
                Kind::Error if message.head.answers == serial => {
                    return Err(io::Error::other(format!("{method} was refused")));
                }
                _ => {} // Signals, for example that a message was closed.
            }
        }
    }

    pub fn read(&mut self) -> io::Result<Message> {
        const NO_ANSWER: u8 = 1;
        let mut head = [0u8; 16];
        self.stream.read_exact(&mut head)?;
        let little = head[0] == b'l';
        let number = |at: usize| number(&head[at..], little).unwrap_or(0) as usize;
        let (body, serial, fields) = (number(4), number(8) as u32, number(12));
        if body > LONGEST || fields > LONGEST {
            return Err(io::Error::other("unexpected answer from the message bus"));
        }
        let mut rest = vec![0u8; fields.next_multiple_of(8) + body];
        self.stream.read_exact(&mut rest)?;
        let body = rest.split_off(fields.next_multiple_of(8));
        rest.truncate(fields);
        let mut fields = decode(&rest, little);
        fields.kind = Kind::ALL.get(usize::from(head[1])).copied().unwrap_or_default();
        let wants_answer = fields.kind == Kind::Call && head[2] & NO_ANSWER == 0;
        Ok(Message { head: fields, body: Answer { body, little }, wants_answer, serial })
    }
}

#[cfg(test)]
impl Message {
    /// A call that arrived from somewhere.
    pub fn arrived(head: Head, body: Body) -> Self {
        Self { head, body: Answer { body: body.0, little: true }, wants_answer: true, serial: 1 }
    }
}

/// The head of a call.
pub fn call([service, path, interface, method, signature]: [&str; 5]) -> Head {
    Head {
        kind: Kind::Call,
        path: path.to_owned(),
        interface: interface.to_owned(),
        member: method.to_owned(),
        destination: service.to_owned(),
        signature: signature.to_owned(),
        ..Head::default()
    }
}

/// The values that a method got or returned.
pub struct Answer {
    body: Vec<u8>,
    little: bool,
}

impl Answer {
    /// A number inside a variant, which is how properties arrive.
    pub fn variant_number(&self) -> Option<u32> {
        let value = self.body.strip_prefix(b"\x01u\0\0")?;
        number(value, self.little)
    }

    pub fn values(&self) -> Values<'_> {
        Values { bytes: &self.body, at: 0, little: self.little }
    }
}

/// Reads values one after the other. Nothing is left after a value that does not
/// make sense.
pub struct Values<'a> {
    bytes: &'a [u8],
    at: usize,
    little: bool,
}

impl<'a> Values<'a> {
    #[cfg(test)]
    pub fn of(body: &'a Body) -> Self {
        Self { bytes: &body.0, at: 0, little: true }
    }

    pub fn align(&mut self, to: usize) {
        self.at = self.at.next_multiple_of(to);
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let bytes = self.bytes.get(self.at..self.at.checked_add(count)?)?;
        self.at += count;
        Some(bytes)
    }

    pub fn number(&mut self) -> Option<u32> {
        self.align(4);
        number(self.take(4)?, self.little)
    }

    pub fn text(&mut self) -> Option<&'a str> {
        let length = self.number()? as usize;
        let text = self.take(length)?;
        self.take(1)?;
        std::str::from_utf8(text).ok()
    }

    pub fn signature(&mut self) -> Option<&'a str> {
        let length = usize::from(self.take(1)?[0]);
        let text = self.take(length)?;
        self.take(1)?;
        std::str::from_utf8(text).ok()
    }

    /// The values of an array, whose elements start at multiples of `align`.
    pub fn array(&mut self, align: usize) -> Option<Self> {
        let length = self.number()? as usize;
        self.align(align);
        let end = self.at.checked_add(length).filter(|end| *end <= self.bytes.len())?;
        let elements = Self { bytes: &self.bytes[..end], ..*self };
        self.at = end;
        Some(elements)
    }

    pub fn is_empty(&self) -> bool {
        self.at >= self.bytes.len()
    }

    /// Goes past a variant with a simple value.
    pub fn skip_variant(&mut self) -> Option<()> {
        match self.signature()? {
            "y" => self.take(1).map(|_| ()),
            "b" | "i" | "u" => self.number().map(|_| ()),
            "s" | "o" => self.text().map(|_| ()),
            "x" | "t" | "d" => {
                self.align(8);
                self.take(8).map(|_| ())
            }
            _ => None,
        }
    }
}

unsafe extern "C" {
    safe fn geteuid() -> u32;
}

/// Tries the addresses in a list such as "unix:path=/run/user/1000/bus,guid=1".
fn connect(addresses: &str) -> io::Result<UnixStream> {
    let mut result = Err(io::Error::other("no message bus found"));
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
    String::from_utf8_lossy_owned(out)
}

/// Values one after the other, each at a multiple of its size.
#[derive(Default)]
pub struct Body(pub Vec<u8>);

impl Body {
    pub fn align(&mut self, to: usize) {
        self.0.resize(self.0.len().next_multiple_of(to), 0);
    }

    pub fn number(&mut self, value: u32) {
        self.align(4);
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub fn text(&mut self, text: &str) {
        self.number(text.len() as u32);
        self.0.extend_from_slice(text.as_bytes());
        self.0.push(0);
    }

    pub fn signed(&mut self, value: i32) {
        self.number(value.cast_unsigned());
    }

    /// An array, whose elements start at multiples of `align`.
    pub fn array(&mut self, align: usize, fill: impl FnOnce(&mut Self)) {
        self.number(0);
        let length_at = self.0.len() - 4;
        self.align(align);
        let start = self.0.len();
        fill(self);
        let length = (self.0.len() - start) as u32;
        self.0[length_at..length_at + 4].copy_from_slice(&length.to_le_bytes());
    }

    /// A value with its type in front of it.
    pub fn variant(&mut self, signature: &str, fill: impl FnOnce(&mut Self)) {
        self.signature(signature);
        fill(self);
    }

    pub fn signature(&mut self, signature: &str) {
        self.0.push(signature.len() as u8);
        self.0.extend_from_slice(signature.as_bytes());
        self.0.push(0);
    }
}

/// A complete message.
fn encode(serial: u32, head: &Head, body: &[u8]) -> Vec<u8> {
    const VERSION: u8 = 1;
    const ANSWERS: u8 = 5;
    let mut fields = Body::default();
    let named = [
        (1, "o", &head.path),
        (2, "s", &head.interface),
        (3, "s", &head.member),
        (4, "s", &head.error),
        (6, "s", &head.destination),
        (8, "g", &head.signature),
    ];
    for (code, kind, value) in named.into_iter().filter(|(.., value)| !value.is_empty()) {
        fields.align(8);
        fields.0.push(code);
        fields.signature(kind);
        if kind == "g" { fields.signature(value) } else { fields.text(value) }
    }
    if let Some(answers) = head.answers {
        fields.align(8);
        fields.0.push(ANSWERS);
        fields.variant("u", |body| body.number(answers));
    }
    let mut out = Body(vec![b'l', head.kind as u8, 0, VERSION]);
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

/// Reads the fields before the content. What follows an unknown type is left out.
fn decode(fields: &[u8], little: bool) -> Head {
    let mut head = Head::default();
    let mut values = Values { bytes: fields, at: 0, little };
    while !values.is_empty() {
        values.align(8);
        let Some(code) = values.take(1).map(|code| code[0]) else { break };
        let Some(kind) = values.signature() else { break };
        let text = match kind {
            "u" => {
                let number = values.number();
                if code == 5 {
                    head.answers = number;
                }
                continue;
            }
            "g" => values.signature(),
            "s" | "o" => values.text(),
            _ => break,
        };
        let Some(text) = text else { break };
        let field = match code {
            1 => &mut head.path,
            2 => &mut head.interface,
            3 => &mut head.member,
            4 => &mut head.error,
            6 => &mut head.destination,
            7 => &mut head.sender,
            8 => &mut head.signature,
            _ => continue,
        };
        text.clone_into(field);
    }
    head
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_follow_the_alignment_rules() {
        let hello = encode(1, &call(["a.b", "/a", "a.b", "Hello", ""]), &[]);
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
    fn heads_survive_the_way() {
        let head =
            Head { answers: Some(42), error: "a.Error".into(), ..call(["a.b", "/a", "a.c", "Do", "su"]) };
        let message = encode(1, &head, b"");
        let length = number(&message[12..], true).unwrap() as usize;
        let read = decode(&message[16..16 + length], true);
        assert_eq!(read, Head { kind: Kind::Other, ..head });
        // Whatever arrives, nothing breaks.
        for end in 0..length {
            decode(&message[16..16 + end], true);
            decode(&message[16..16 + end], false);
        }
        assert_eq!(decode(&[6, 1, b's', 0, 255, 255, 255, 255], true), Head::default());
    }

    #[test]
    fn arrays_know_their_length() {
        let mut body = Body::default();
        body.array(8, |body| {
            for (id, name) in [(1, "one"), (2, "two")] {
                body.align(8);
                body.signed(id);
                body.variant("s", |body| body.text(name));
            }
        });
        body.number(9);
        let answer = Answer { body: body.0, little: true };
        let mut values = answer.values();
        let mut array = values.array(8).unwrap();
        let mut ids = Vec::new();
        while !array.is_empty() {
            array.align(8);
            ids.push(array.number().unwrap());
            array.skip_variant().unwrap();
        }
        assert_eq!((ids, values.number(), values.number()), (vec![1, 2], Some(9), None));
        let broken = Answer { body: vec![255; 8], little: true };
        assert!(broken.values().array(8).is_none() && broken.values().text().is_none());
    }

    #[test]
    fn properties_arrive_in_a_variant() {
        let answer = |body: &[u8], little| Answer { body: body.to_vec(), little }.variant_number();
        assert_eq!(answer(b"\x01u\0\0\x03\0\0\0", true), Some(3));
        assert_eq!(answer(b"\x01u\0\0\0\0\0\x04", false), Some(4));
        assert_eq!(answer(b"\x01s\0\0\x03\0\0\0", true), None);
        assert_eq!(answer(b"\x01u\0\0\x03", true), None);
    }

    #[test]
    fn addresses_can_contain_escapes() {
        assert_eq!(unescape("/tmp/a%20b%2"), "/tmp/a b2");
        assert!(connect("tcp:host=x;unix:guid=1").is_err());
    }
}
