//! The part of the X11 wire protocol Bytewatch needs, without libX11.

use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpStream};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::PathBuf;

pub const ATOM: u32 = 4;
pub const CARDINAL: u32 = 6;
pub const RESOURCE_MANAGER: u32 = 23;
pub const STRING: u32 = 31;
pub const WM_NAME: u32 = 39;
pub const WM_NORMAL_HINTS: u32 = 40;
pub const WM_SIZE_HINTS: u32 = 41;
pub const WM_CLASS: u32 = 67;

const KEY_PRESS: u32 = 1;
const BUTTON_PRESS: u32 = 1 << 2;
const BUTTON_RELEASE: u32 = 1 << 3;
const LEAVE_WINDOW: u32 = 1 << 5;
const POINTER_MOTION: u32 = 1 << 6;
const EXPOSURE: u32 = 1 << 15;
const STRUCTURE_NOTIFY: u32 = 1 << 17;

type Reader = Box<dyn Read + Send>;
type Writer = Box<dyn Write + Send>;

/// The server information received when connecting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Setup {
    id_base: u32,
    root: u32,
    depth: u8,
    max_request: usize,
    big_endian_images: bool,
    keycodes: (u8, u8),
}

pub struct Connection {
    /// Taken by the event thread once the synchronous setup is over.
    reader: Option<Reader>,
    writer: Writer,
    setup: Setup,
    next_id: u32,
    /// X11 numbers requests from 1 and returns the low 16 bits with a reply.
    sequence: u16,
}

/// Another program that wants to read what we copied.
pub struct SelectionRequest([u32; 5]);

impl SelectionRequest {
    /// From the event with number 30.
    pub fn read(event: &[u8; 32]) -> Self {
        Self([u32_at(event, 4), u32_at(event, 12), u32_at(event, 16), u32_at(event, 20), u32_at(event, 24)])
    }

    /// The format that the program wants.
    pub fn format(&self) -> u32 {
        self.0[3]
    }
}

/// A 32-byte event or reply header plus any extra reply data.
pub struct Message {
    pub head: [u8; 32],
    extra: Vec<u8>,
}

impl Connection {
    pub fn open() -> io::Result<Self> {
        let display = std::env::var("DISPLAY").map_err(|_| other("no display found (DISPLAY is not set)"))?;
        let (host, number) = parse_display(&display).ok_or_else(|| other("DISPLAY is not valid"))?;
        let (mut reader, mut writer, peer) = connect(host, number)?;
        let cookie = read_cookie(peer, number).unwrap_or_default();
        writer.write_all(&setup_request(&cookie))?;

        let mut head = [0u8; 8];
        reader.read_exact(&mut head)?;
        let mut body = vec![0u8; usize::from(u16_at(&head, 6)) * 4];
        reader.read_exact(&mut body)?;
        if head[0] != 1 {
            let reason = body.get(..usize::from(head[1])).unwrap_or_default();
            let reason = String::from_utf8_lossy(reason);
            return Err(other(&format!("the X server refused the connection: {}", reason.trim())));
        }
        let setup = parse_setup(&body).ok_or_else(|| other("unexpected X server reply"))?;
        if !matches!(setup.depth, 24 | 32) {
            return Err(other("the display must use 24-bit color"));
        }
        Ok(Self { reader: Some(reader), writer, setup, next_id: setup.id_base, sequence: 0 })
    }

    pub fn take_reader(&mut self) -> Option<Reader> {
        self.reader.take()
    }

    pub fn root(&self) -> u32 {
        self.setup.root
    }

    fn new_id(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    fn send(&mut self, request: Request) -> io::Result<()> {
        self.sequence = self.sequence.wrapping_add(1);
        self.writer.write_all(&request.finish())
    }

    /// Sends a request and waits for its reply. Only valid before `take_reader`.
    fn call(&mut self, request: Request) -> io::Result<Message> {
        self.send(request)?;
        let reader = self.reader.as_mut().ok_or_else(|| other("the event loop already started"))?;
        loop {
            let message = read_message(reader)?;
            match message.head[0] {
                0 => return Err(other(&format!("X request failed (error {})", message.head[1]))),
                1 => return Ok(message),
                _ => {} // Events cannot matter before the window is shown.
            }
        }
    }

    pub fn atom(&mut self, name: &str) -> io::Result<u32> {
        let request = Request::new(16, 0).u16(name.len() as u16).u16(0).bytes(name.as_bytes());
        Ok(u32_at(&self.call(request)?.head, 8))
    }

    pub fn string_property(&mut self, window: u32, property: u32) -> io::Result<String> {
        let request = Request::new(20, 0).u32(window).u32(property).u32(STRING).u32(0).u32(0x4000);
        let reply = self.call(request)?;
        let length = u32_at(&reply.head, 16) as usize;
        Ok(String::from_utf8_lossy(reply.extra.get(..length).unwrap_or_default()).into_owned())
    }

    /// Key symbols by key code, without and with Shift.
    pub fn key_symbols(&mut self) -> io::Result<Vec<(u8, [u32; 2])>> {
        let (first, last) = self.setup.keycodes;
        let count = last.saturating_sub(first).saturating_add(1);
        let reply = self.call(Request::new(101, 0).bytes(&[first, count, 0, 0]))?;
        let per_key = usize::from(reply.head[1]).max(1) * 4;
        let symbols = reply.extra.chunks_exact(per_key).map(|key| {
            let plain = u32_at(key, 0);
            let shifted = if per_key > 4 { u32_at(key, 4) } else { 0 };
            [plain, if shifted == 0 { plain } else { shifted }]
        });
        Ok((first..=last).zip(symbols).collect())
    }

    pub fn create_window(&mut self, width: u16, height: u16) -> io::Result<(u32, u32)> {
        let (window, gc) = (self.new_id(), self.new_id());
        let events = KEY_PRESS
            | BUTTON_PRESS
            | BUTTON_RELEASE
            | LEAVE_WINDOW
            | POINTER_MOTION
            | EXPOSURE
            | STRUCTURE_NOTIFY;
        let create = Request::new(1, 0) // Depth 0: copy from the parent.
            .u32(window)
            .u32(self.setup.root)
            .u16(0)
            .u16(0)
            .u16(width)
            .u16(height)
            .u16(0)
            .u16(1)
            .u32(0)
            .u32(0x800)
            .u32(events);
        self.send(create)?;
        self.send(Request::new(55, 0).u32(gc).u32(window).u32(0))?;
        Ok((window, gc))
    }

    /// Changes some of x, y, width and height.
    pub fn configure(&mut self, window: u32, values: [Option<i32>; 4]) -> io::Result<()> {
        let mask = values.iter().enumerate().map(|(bit, value)| u16::from(value.is_some()) << bit).sum();
        let request = Request::new(12, 0).u32(window).u16(mask).u16(0);
        self.send(values.into_iter().flatten().fold(request, |r, v| r.u32(v.cast_unsigned())))?;
        self.writer.flush()
    }

    /// Asks the window manager for something.
    pub fn ask_manager(&mut self, window: u32, kind: u32, data: [u32; 5]) -> io::Result<()> {
        const SUBSTRUCTURE: u32 = 1 << 19 | 1 << 20;
        let request = Request::new(25, 0).u32(self.setup.root).u32(SUBSTRUCTURE);
        let request = request.bytes(&[33, 32, 0, 0]).u32(window).u32(kind);
        self.send(data.into_iter().fold(request, Request::u32))?;
        self.writer.flush()
    }

    /// Gives up the pointer that a pressed button tied to our window.
    pub fn release_pointer(&mut self) -> io::Result<()> {
        self.send(Request::new(27, 0).u32(0))
    }

    /// Takes the window from the screen, by the rules for window managers.
    pub fn withdraw(&mut self, window: u32) -> io::Result<()> {
        const SUBSTRUCTURE: u32 = 1 << 19 | 1 << 20;
        const UNMAP_NOTIFY: u8 = 18;
        self.send(Request::new(10, 0).u32(window))?;
        let request = Request::new(25, 0).u32(self.setup.root).u32(SUBSTRUCTURE);
        let request = request.bytes(&[UNMAP_NOTIFY, 0, 0, 0]).u32(self.setup.root).u32(window);
        self.send(request.bytes(&[0; 20]))?;
        self.writer.flush()
    }

    pub fn map_window(&mut self, window: u32) -> io::Result<()> {
        self.send(Request::new(8, 0).u32(window))?;
        self.writer.flush()
    }

    pub fn set_text(&mut self, window: u32, property: u32, kind: u32, text: &str) -> io::Result<()> {
        const HEADER: usize = 24;
        const REPLACE: u8 = 0;
        const APPEND: u8 = 2;
        let limit = self.setup.max_request.saturating_sub(HEADER);
        if limit == 0 {
            return Err(other("the X server request limit is too small for text"));
        }
        // The property holds bytes, so a UTF-8 character may span two requests.
        // Even empty text must replace the previous value.
        let mut remaining = text.as_bytes();
        let mut mode = REPLACE;
        loop {
            let (part, rest) = remaining.split_at(remaining.len().min(limit));
            let request = Request::new(18, mode).u32(window).u32(property).u32(kind);
            self.send(request.bytes(&[8, 0, 0, 0]).u32(part.len() as u32).bytes(part))?;
            if rest.is_empty() {
                return Ok(());
            }
            remaining = rest;
            mode = APPEND;
        }
    }

    pub fn set_values(&mut self, window: u32, property: u32, kind: u32, values: &[u32]) -> io::Result<()> {
        let request = Request::new(18, 0).u32(window).u32(property).u32(kind);
        let request = request.bytes(&[32, 0, 0, 0]).u32(values.len() as u32);
        self.send(values.iter().fold(request, |r, v| r.u32(*v)))
    }

    /// Ask for ownership, then verify it. Returns the sequence of GetSelectionOwner.
    pub fn own_selection(&mut self, window: u32, selection: u32) -> io::Result<u16> {
        self.send(Request::new(22, 0).u32(window).u32(selection).u32(0))?;
        self.send(Request::new(23, 0).u32(selection))?;
        self.writer.flush()?;
        Ok(self.sequence)
    }

    /// Gives another program what it wants. `content` is `None` when we do not have it.
    pub fn answer(&mut self, request: &SelectionRequest, content: Option<Content>) -> io::Result<()> {
        const SELECTION_NOTIFY: u8 = 31;
        let SelectionRequest([time, window, selection, format, property]) = *request;
        // Very old programs name no place for the answer.
        let property = if property == 0 { format } else { property };
        match content {
            Some(Content::Text(text)) => self.set_text(window, property, format, text)?,
            Some(Content::Formats(formats)) => self.set_values(window, property, ATOM, formats)?,
            None => {}
        }
        let property = if content.is_some() { property } else { 0 };
        let request = Request::new(25, 0).u32(window).u32(0).bytes(&[SELECTION_NOTIFY, 0, 0, 0]);
        let request = [time, window, selection, format, property].into_iter().fold(request, Request::u32);
        self.send(request.bytes(&[0; 8]))?;
        self.writer.flush()
    }

    /// Asks for what was copied last. It arrives in `property`, which an event tells.
    pub fn request_selection(
        &mut self,
        window: u32,
        selection: u32,
        format: u32,
        property: u32,
    ) -> io::Result<()> {
        let request = Request::new(24, 0).u32(window).u32(selection).u32(format).u32(property).u32(0);
        self.send(request)?;
        self.writer.flush()
    }

    /// Asks for the first part of a property and deletes it. The event loop gets the reply.
    pub fn take_property(&mut self, window: u32, property: u32) -> io::Result<()> {
        const DELETE: u8 = 1;
        const LONGEST: u32 = 256;
        self.send(Request::new(20, DELETE).u32(window).u32(property).u32(0).u32(0).u32(LONGEST))?;
        self.writer.flush()
    }

    /// Copies 0x00RRGGBB pixels to the window, split to fit the request limit.
    pub fn put_image(&mut self, window: u32, gc: u32, width: usize, pixels: &[u32]) -> io::Result<()> {
        const HEADER: usize = 24;
        let rows = (self.setup.max_request - HEADER) / (width * 4).max(1);
        if rows == 0 {
            return Err(other("the window is too wide for this X server"));
        }
        for (index, part) in pixels.chunks(rows * width).enumerate() {
            let mut data = Vec::with_capacity(part.len() * 4);
            for pixel in part {
                let bytes =
                    if self.setup.big_endian_images { pixel.to_be_bytes() } else { pixel.to_le_bytes() };
                data.extend_from_slice(&bytes);
            }
            let request = Request::new(72, 2)
                .u32(window)
                .u32(gc)
                .u16(width as u16)
                .u16((part.len() / width) as u16)
                .u16(0)
                .u16((index * rows) as u16)
                .bytes(&[0, self.setup.depth, 0, 0])
                .bytes(&data);
            self.send(request)?;
        }
        self.writer.flush()
    }
}

/// An answer to a program that wants to paste.
#[derive(Clone, Copy)]
pub enum Content<'a> {
    Text(&'a str),
    Formats(&'a [u32]),
}

impl Message {
    /// Text in the reply about a property.
    pub fn text(&self) -> String {
        const BYTES: u8 = 8;
        let length = if self.head[1] == BYTES { u32_at(&self.head, 16) as usize } else { 0 };
        String::from_utf8_lossy(self.extra.get(..length).unwrap_or_default()).into_owned()
    }
}

/// Reads the next event, reply or error.
pub fn read_message(reader: &mut impl Read) -> io::Result<Message> {
    let mut head = [0u8; 32];
    reader.read_exact(&mut head)?;
    let has_extra = matches!(head[0] & 0x7f, 1 | 35);
    let mut extra = vec![0u8; if has_extra { u32_at(&head, 4) as usize * 4 } else { 0 }];
    reader.read_exact(&mut extra)?;
    Ok(Message { head, extra })
}

/// Builds one little-endian request.
struct Request(Vec<u8>);

impl Request {
    fn new(opcode: u8, detail: u8) -> Self {
        Self(vec![opcode, detail, 0, 0])
    }

    fn u16(self, value: u16) -> Self {
        self.bytes(&value.to_le_bytes())
    }

    fn u32(self, value: u32) -> Self {
        self.bytes(&value.to_le_bytes())
    }

    fn bytes(mut self, bytes: &[u8]) -> Self {
        self.0.extend_from_slice(bytes);
        self
    }

    /// Pads to four bytes and fills in the length.
    fn finish(mut self) -> Vec<u8> {
        self.0.resize(self.0.len().next_multiple_of(4), 0);
        let words = (self.0.len() / 4) as u16;
        self.0[2..4].copy_from_slice(&words.to_le_bytes());
        self.0
    }
}

fn setup_request(cookie: &[u8]) -> Vec<u8> {
    let name: &[u8] = if cookie.is_empty() { b"" } else { b"MIT-MAGIC-COOKIE-1" };
    let mut out = vec![b'l', 0, 11, 0, 0, 0];
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&(cookie.len() as u16).to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    for part in [name, cookie] {
        out.extend_from_slice(part);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

fn parse_setup(body: &[u8]) -> Option<Setup> {
    let header = body.get(..32)?;
    let vendor = usize::from(u16_at(header, 16)).next_multiple_of(4);
    let screen = body.get(32 + vendor + usize::from(header[21]) * 8..)?.get(..40)?;
    Some(Setup {
        id_base: u32_at(header, 4),
        root: u32_at(screen, 0),
        depth: screen[38],
        max_request: usize::from(u16_at(header, 18)) * 4,
        big_endian_images: header[22] != 0,
        keycodes: (header[26], header[27]),
    })
}

/// Splits "host:display.screen".
fn parse_display(display: &str) -> Option<(&str, u16)> {
    let (host, rest) = display.rsplit_once(':')?;
    Some((host, rest.split('.').next()?.parse().ok()?))
}

/// Connects and reports the server's address, or `None` for this computer.
fn connect(host: &str, number: u16) -> io::Result<(Reader, Writer, Option<IpAddr>)> {
    if host.is_empty() || host == "unix" {
        let path = format!("/tmp/.X11-unix/X{number}");
        let stream = UnixStream::connect(&path).or_else(|error| {
            let address = SocketAddr::from_abstract_name(&path)?;
            UnixStream::connect_addr(&address).map_err(|_| error)
        })?;
        return Ok((Box::new(stream.try_clone()?), Box::new(stream), None));
    }
    let port = 6000u16.checked_add(number).ok_or_else(|| other("DISPLAY is not valid"))?;
    let stream = TcpStream::connect((host, port))?;
    stream.set_nodelay(true)?;
    // Forwarded displays (ssh -X) listen on loopback and count as local.
    let peer = Some(stream.peer_addr()?.ip().to_canonical()).filter(|ip| !ip.is_loopback());
    Ok((Box::new(stream.try_clone()?), Box::new(stream), peer))
}

fn read_cookie(peer: Option<IpAddr>, number: u16) -> Option<Vec<u8>> {
    let path = std::env::var_os("XAUTHORITY")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".Xauthority")))?;
    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    find_cookie(&std::fs::read(path).ok()?, &server_address(peer, hostname.trim()), number)
}

/// Address family and address under which Xauthority files a server.
fn server_address(peer: Option<IpAddr>, hostname: &str) -> (u16, Vec<u8>) {
    match peer {
        Some(IpAddr::V4(ip)) => (0, ip.octets().to_vec()),
        Some(IpAddr::V6(ip)) => (6, ip.octets().to_vec()),
        None => (256, hostname.as_bytes().to_vec()),
    }
}

/// Finds the cookie for exactly this server, so it is never sent to another.
fn find_cookie(mut data: &[u8], server: &(u16, Vec<u8>), number: u16) -> Option<Vec<u8>> {
    const ANY_SERVER: u16 = 0xffff;
    let number = number.to_string();
    loop {
        let family = u16::from_be_bytes(data.get(..2)?.try_into().ok()?);
        data = &data[2..];
        let mut field = || {
            let length = usize::from(u16::from_be_bytes(data.get(..2)?.try_into().ok()?));
            let value = data.get(2..2 + length)?;
            data = &data[2 + length..];
            Some(value)
        };
        let (address, display, name, cookie) = (field()?, field()?, field()?, field()?);
        let same_server = family == ANY_SERVER || family == server.0 && address == server.1;
        let same_display = display.is_empty() || display == number.as_bytes();
        if same_server && same_display && name == b"MIT-MAGIC-COOKIE-1" {
            return Some(cookie.to_vec());
        }
    }
}

pub fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

pub fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn other(message: &str) -> io::Error {
    io::Error::other(message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_strings() {
        assert_eq!(parse_display(":0"), Some(("", 0)));
        assert_eq!(parse_display("localhost:10.0"), Some(("localhost", 10)));
        assert_eq!(parse_display("nonsense"), None);
    }

    #[test]
    fn requests_are_padded_and_carry_their_length() {
        let bytes = Request::new(16, 0).u16(5).u16(0).bytes(b"HELLO").finish();
        assert_eq!(bytes.len(), 16);
        assert_eq!(u16_at(&bytes, 2), 4);
    }

    #[test]
    fn selection_text_fits_each_request_and_is_complete_before_notify() {
        use std::sync::mpsc;
        struct Wire(mpsc::Sender<Vec<u8>>);
        impl Write for Wire {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.0.send(bytes.to_vec()).unwrap();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (sender, wire) = mpsc::channel();
        let mut x = Connection {
            reader: None,
            writer: Box::new(Wire(sender)),
            setup: parse_setup(&[0; 72]).unwrap(),
            next_id: 0,
            sequence: u16::MAX,
        };
        assert_eq!(x.own_selection(10, 11).unwrap(), 1);
        assert_eq!(wire.try_recv().unwrap()[0], 22);
        assert_eq!(wire.try_recv().unwrap()[0], 23);
        let request = SelectionRequest([1, 2, 3, 4, 5]);
        for limit in [32, usize::from(u16::MAX) * 4] {
            x.setup.max_request = limit;
            let capacity = limit - 24;
            for text in [
                String::new(),
                "a".repeat(capacity - 1),
                "a".repeat(capacity),
                "a".repeat(capacity - 1) + "ü",
                "a".repeat(2 * capacity + 3),
            ] {
                x.answer(&request, Some(Content::Text(&text))).unwrap();
                let mut received = Vec::new();
                for i in 0..text.len().div_ceil(capacity).max(1) {
                    let bytes = wire.try_recv().unwrap();
                    assert_eq!(&bytes[..2], &[18, if i == 0 { 0 } else { 2 }]);
                    assert!(bytes.len() <= limit);
                    assert_eq!(usize::from(u16_at(&bytes, 2)) * 4, bytes.len());
                    let length = u32_at(&bytes, 20) as usize;
                    received.extend_from_slice(&bytes[24..24 + length]);
                }
                assert!(received == text.as_bytes());
                let notify = wire.try_recv().unwrap();
                assert_eq!((notify[0], notify[12]), (25, 31));
                assert!(wire.try_recv().is_err());
            }
        }
    }

    #[test]
    fn cookies_only_go_to_their_own_server() {
        let mut file = Vec::new();
        for (family, address, display, cookie) in [
            (0u16, [10, 0, 0, 9].as_slice(), "0", b"remote"),
            (256, b"other", "0", b"others"),
            (256, b"laptop", "1", b"second"),
            (256, b"laptop", "0", b"wanted"),
        ] {
            file.extend_from_slice(&family.to_be_bytes());
            for field in [address, display.as_bytes(), b"MIT-MAGIC-COOKIE-1", cookie] {
                file.extend_from_slice(&(field.len() as u16).to_be_bytes());
                file.extend_from_slice(field);
            }
        }
        let find = |peer: Option<&str>, number| {
            let peer = peer.map(|ip| ip.parse().unwrap());
            find_cookie(&file, &server_address(peer, "laptop"), number)
        };
        assert_eq!(find(None, 0).as_deref(), Some(b"wanted".as_slice()));
        assert_eq!(find(None, 1).as_deref(), Some(b"second".as_slice()));
        assert_eq!(find(Some("10.0.0.9"), 0).as_deref(), Some(b"remote".as_slice()));
        assert_eq!(find(Some("10.0.0.8"), 0), None);
        assert_eq!(find(None, 7), None);
        assert_eq!(find_cookie(&file[..20], &server_address(None, "laptop"), 0), None);
    }

    #[test]
    fn truncated_setup_is_rejected() {
        assert_eq!(parse_setup(&[0; 31]), None);
        assert_eq!(parse_setup(&[0; 40]), None);
    }
}
