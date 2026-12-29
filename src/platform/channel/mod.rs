//! A channel between two copies of this program that belong to the same user.
//! It is a socket in a folder that only this user can open, or a named pipe on
//! Windows, and never reachable over the network.
//!
//! Every wait has an end, so the other side can never block us forever.

#[cfg(unix)]
#[path = "unix.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;

use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

/// Waits for others to connect. There is one per settings folder.
pub struct Listener(os::Listener);

impl Listener {
    /// Fails with `AddrInUse` while another copy of this program is listening.
    pub fn open(folder: &Path) -> io::Result<Self> {
        os::Listener::open(folder).map(Self)
    }

    pub fn accept(&mut self) -> io::Result<Connection> {
        self.0.accept().map(Connection)
    }
}

pub struct Connection(os::Stream);

impl Connection {
    /// Fails when nobody is listening, or when it is not certain that the other
    /// side belongs to this user.
    pub fn open(folder: &Path) -> io::Result<Self> {
        os::connect(folder).map(Self)
    }

    /// One line without its end, at most `longest` bytes.
    pub fn read_line(&mut self, longest: usize, until: Instant) -> io::Result<String> {
        let mut line = Vec::new();
        let mut buffer = [0; 8192];
        loop {
            let len = self.0.read(&mut buffer, left(until)?)?;
            if len == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let end = buffer[..len].iter().position(|byte| *byte == b'\n');
            line.extend_from_slice(&buffer[..end.unwrap_or(len)]);
            if line.len() > longest {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            if end.is_some() {
                return String::from_utf8(line).map_err(|_| io::ErrorKind::InvalidData.into());
            }
        }
    }

    pub fn write_line(&mut self, line: &str, until: Instant) -> io::Result<()> {
        let mut rest = [line.as_bytes(), b"\n"].concat();
        while !rest.is_empty() {
            let len = self.0.write(&rest, left(until)?)?;
            if len == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            rest.drain(..len);
        }
        Ok(())
    }

    /// Waits until the other side has read everything and hung up.
    pub fn finish(mut self, until: Instant) {
        if let Ok(left) = left(until) {
            let _ = self.0.read(&mut [0], left);
        }
    }
}

fn left(until: Instant) -> io::Result<Duration> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() { Err(io::ErrorKind::TimedOut.into()) } else { Ok(left) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            // The path of a socket must be short, and that of the temporary folder of macOS is long.
            Self(std::env::temp_dir().join(format!("bw-{name}-{}", std::process::id())))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    #[test]
    fn lines_go_both_ways() {
        let folder = Folder::new("lines");
        assert!(Connection::open(&folder.0).is_err());
        let mut listener = Listener::open(&folder.0).unwrap();
        let long = "ş".repeat(200_000);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..2 {
                    let mut connection = listener.accept().unwrap();
                    let line = connection.read_line(1_000_000, soon()).unwrap();
                    connection.write_line(&line, soon()).unwrap();
                    connection.finish(soon());
                }
            });
            for text in ["hello", &long] {
                let mut connection = Connection::open(&folder.0).unwrap();
                connection.write_line(text, soon()).unwrap();
                assert_eq!(connection.read_line(1_000_000, soon()).unwrap(), text);
            }
        });
        drop(listener);
        assert!(Connection::open(&folder.0).is_err());
    }

    #[test]
    fn only_one_copy_listens() {
        let folder = Folder::new("one");
        let listener = Listener::open(&folder.0).unwrap();
        assert_eq!(Listener::open(&folder.0).err().unwrap().kind(), io::ErrorKind::AddrInUse);
        drop(listener);
        assert!(Listener::open(&folder.0).is_ok());
    }

    #[test]
    fn nobody_can_make_us_wait() {
        let folder = Folder::new("wait");
        let mut listener = Listener::open(&folder.0).unwrap();
        let mut silent = Connection::open(&folder.0).unwrap();
        let mut connection = listener.accept().unwrap();
        let start = Instant::now();
        let soon = || Instant::now() + Duration::from_millis(100);
        assert_eq!(connection.read_line(10, soon()).unwrap_err().kind(), io::ErrorKind::TimedOut);
        // The other side reads nothing.
        let much = "x".repeat(10_000_000);
        assert_eq!(connection.write_line(&much, soon()).unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(3));

        let _ = silent.write_line("longer than ten", soon());
        assert_eq!(connection.read_line(10, soon()).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
        drop(silent);
        assert!(connection.read_line(10, soon()).is_err());
    }
}
