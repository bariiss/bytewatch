//! Terminals on macOS and Linux.

use super::LEAVE;
use std::ffi::{c_int, c_ulong, c_void};
use std::io;
use std::sync::OnceLock;

/// `struct termios`, which differs between systems. It is only handed back to
/// them, and is at most 72 bytes long.
type Settings = [u64; 16];

unsafe extern "C" {
    fn tcgetattr(fd: c_int, settings: *mut Settings) -> c_int;
    fn tcsetattr(fd: c_int, when: c_int, settings: *const Settings) -> c_int;
    fn cfmakeraw(settings: *mut Settings);
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn signal(number: c_int, handler: extern "C" fn(c_int)) -> usize;
    fn write(fd: c_int, buffer: *const c_void, len: usize) -> isize;
    fn _exit(code: c_int) -> !;
}

const INPUT: c_int = 0;
const OUTPUT: c_int = 1;
const NOW: c_int = 0;

/// How the terminal was before, also for the signal handler.
static BEFORE: OnceLock<Settings> = OnceLock::new();

pub struct Mode(());

impl Mode {
    pub fn enter() -> io::Result<Self> {
        const SIGHUP: c_int = 1;
        const SIGINT: c_int = 2;
        const SIGTERM: c_int = 15;
        size()?;
        let mut settings = Settings::default();
        // SAFETY: the buffer is larger than the structure of any system.
        if unsafe { tcgetattr(INPUT, &mut settings) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let _ = BEFORE.set(settings);
        // SAFETY: `settings` was filled in above. The handler only uses functions that
        // are allowed in one.
        unsafe {
            for number in [SIGHUP, SIGINT, SIGTERM] {
                signal(number, stop);
            }
            cfmakeraw(&mut settings);
            if tcsetattr(INPUT, NOW, &settings) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self(()))
    }

    pub fn leave(&self) {
        restore();
    }
}

fn restore() {
    if let Some(settings) = BEFORE.get() {
        // SAFETY: these are the settings that the system gave us.
        unsafe { tcsetattr(INPUT, NOW, settings) };
    }
}

/// Leaves a usable terminal behind when someone else ends the program.
extern "C" fn stop(number: c_int) {
    // SAFETY: the pointer and length describe `LEAVE`.
    unsafe { write(OUTPUT, LEAVE.as_ptr().cast(), LEAVE.len()) };
    restore();
    // SAFETY: ends the program at once.
    unsafe { _exit(128 + number) }
}

pub fn size() -> io::Result<(usize, usize)> {
    const TIOCGWINSZ: c_ulong = if cfg!(target_os = "macos") { 0x4008_7468 } else { 0x5413 };
    let mut size = [0u16; 4]; // Rows, columns, and the same in pixels.
    // SAFETY: this request fills in `struct winsize`, which is four such numbers.
    if unsafe { ioctl(OUTPUT, TIOCGWINSZ, size.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    match size {
        [0, ..] | [_, 0, ..] => Ok((80, 24)),
        [rows, columns, ..] => Ok((columns.into(), rows.into())),
    }
}
