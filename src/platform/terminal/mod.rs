//! The terminal as a screen: single keys as they are pressed, and its size.

#[cfg(unix)]
#[path = "unix.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;

use std::io::{self, Write};

/// Switches to an empty second screen without a cursor, and does not wrap lines.
const ENTER: &[u8] = b"\x1b[?1049h\x1b[?25l\x1b[?7l";
/// Everything back to normal, with what was on the screen before.
const LEAVE: &[u8] = b"\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l";

/// Goes back to normal when dropped.
pub struct Terminal(os::Mode);

impl Terminal {
    /// Fails when input or output is not a terminal.
    pub fn open() -> io::Result<Self> {
        let this = Self(os::Mode::enter()?);
        this.show(ENTER)?;
        Ok(this)
    }

    /// Columns and rows.
    pub fn size(&self) -> (usize, usize) {
        os::size().unwrap_or((80, 24))
    }

    pub fn show(&self, output: &[u8]) -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.write_all(output)?;
        out.flush()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.show(LEAVE);
        self.0.leave();
    }
}
