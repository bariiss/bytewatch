//! A socket in the file system. What protects it is its folder: nobody else may
//! enter it, so nobody else can connect or put a socket of their own there.

use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io::ErrorKind};

unsafe extern "C" {
    safe fn geteuid() -> u32;
}

pub struct Listener {
    socket: UnixListener,
    path: PathBuf,
}

impl Listener {
    pub fn open(folder: &Path) -> io::Result<Self> {
        let folder = folder.join("mcp");
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&folder)?;
        if !is_private(&folder)? {
            // Works only if the folder is ours, and `is_private` has the last word.
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
        }
        if !is_private(&folder)? {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let path = folder.join("socket");
        if UnixStream::connect(&path).is_ok() {
            return Err(ErrorKind::AddrInUse.into());
        }
        // Left behind by a copy that crashed.
        match fs::remove_file(&path) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let socket = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        Ok(Self { socket, path })
    }

    pub fn accept(&mut self) -> io::Result<Stream> {
        self.socket.accept().map(|(stream, _)| Stream(stream))
    }
}

impl Drop for Listener {
    /// Runs before the socket is closed, so this never removes the one of a copy
    /// that takes over.
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Whether the folder belongs to this user and is closed to all others.
fn is_private(folder: &Path) -> io::Result<bool> {
    let folder = fs::symlink_metadata(folder)?;
    Ok(folder.is_dir() && folder.uid() == geteuid() && folder.mode() & 0o077 == 0)
}

pub struct Stream(UnixStream);

pub fn connect(folder: &Path) -> io::Result<Stream> {
    let folder = folder.join("mcp");
    if !is_private(&folder)? {
        return Err(ErrorKind::PermissionDenied.into());
    }
    UnixStream::connect(folder.join("socket")).map(Stream)
}

impl Stream {
    pub fn read(&mut self, buffer: &mut [u8], longest: Duration) -> io::Result<usize> {
        self.0.set_read_timeout(Some(longest))?;
        self.0.read(buffer).map_err(late)
    }

    pub fn write(&mut self, bytes: &[u8], longest: Duration) -> io::Result<usize> {
        self.0.set_write_timeout(Some(longest))?;
        self.0.write(bytes).map_err(late)
    }
}

/// Sockets call it "would block" when the time is over.
fn late(error: io::Error) -> io::Error {
    if error.kind() == ErrorKind::WouldBlock { ErrorKind::TimedOut.into() } else { error }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_others_can_enter_is_not_trusted() {
        let folder = std::env::temp_dir().join(format!("bw-open-{}", std::process::id()));
        fs::create_dir_all(folder.join("mcp")).unwrap();
        fs::set_permissions(folder.join("mcp"), fs::Permissions::from_mode(0o755)).unwrap();
        let socket = UnixListener::bind(folder.join("mcp/socket")).unwrap();
        assert_eq!(connect(&folder).err().unwrap().kind(), ErrorKind::PermissionDenied);
        drop(socket);
        // A program that another test starts can keep the socket open for a while. So what
        // a crash left is a file here that nobody can answer.
        fs::remove_file(folder.join("mcp/socket")).unwrap();
        fs::write(folder.join("mcp/socket"), "").unwrap();
        // Whoever listens closes the folder first, and takes over.
        let listener = Listener::open(&folder).unwrap();
        let mode = |path: &str| fs::metadata(folder.join(path)).unwrap().mode() & 0o777;
        assert_eq!((mode("mcp"), mode("mcp/socket")), (0o700, 0o600));
        assert!(connect(&folder).is_ok());
        drop(listener);
        fs::remove_dir_all(folder).unwrap();
    }
}
