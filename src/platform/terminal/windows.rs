//! The console of Windows 10 and newer, which understands the same codes as other
//! terminals once it is asked to.

use std::ffi::c_void;
use std::io;

type Handle = *mut c_void;

/// `CONSOLE_SCREEN_BUFFER_INFO`
#[repr(C)]
#[derive(Default)]
struct Info {
    buffer: [i16; 2],
    cursor: [i16; 2],
    colors: u16,
    /// Left, top, right, bottom. The last two are included.
    window: [i16; 4],
    largest: [i16; 2],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetStdHandle(which: u32) -> Handle;
    fn GetConsoleMode(console: Handle, mode: *mut u32) -> i32;
    fn SetConsoleMode(console: Handle, mode: u32) -> i32;
    fn GetConsoleScreenBufferInfo(console: Handle, info: *mut Info) -> i32;
}

const INPUT: u32 = -10i32 as u32;
const OUTPUT: u32 = -11i32 as u32;

/// The modes of input and output before.
pub struct Mode([(u32, u32); 2]);

impl Mode {
    pub fn enter() -> io::Result<Self> {
        const KEYS_AS_CODES: u32 = 0x200;
        const PROCESSED: u32 = 0x1;
        const UNDERSTAND_CODES: u32 = 0x4;
        const NO_AUTOMATIC_RETURN: u32 = 0x8;
        let this = Self([(INPUT, mode(INPUT)?), (OUTPUT, mode(OUTPUT)?)]);
        let output = PROCESSED | UNDERSTAND_CODES | NO_AUTOMATIC_RETURN;
        for (which, mode) in [(INPUT, KEYS_AS_CODES), (OUTPUT, output)] {
            if let Err(error) = set_mode(which, mode) {
                this.leave();
                return Err(error);
            }
        }
        Ok(this)
    }

    pub fn leave(&self) {
        for (which, mode) in self.0 {
            let _ = set_mode(which, mode);
        }
    }
}

fn mode(which: u32) -> io::Result<u32> {
    let mut mode = 0;
    // SAFETY: a handle that is not a console makes this fail.
    if unsafe { GetConsoleMode(GetStdHandle(which), &mut mode) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(mode)
}

fn set_mode(which: u32, mode: u32) -> io::Result<()> {
    // SAFETY: as above.
    if unsafe { SetConsoleMode(GetStdHandle(which), mode) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn size() -> io::Result<(usize, usize)> {
    let mut info = Info::default();
    // SAFETY: `info` is a valid out parameter.
    if unsafe { GetConsoleScreenBufferInfo(GetStdHandle(OUTPUT), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let [left, top, right, bottom] = info.window.map(i32::from);
    let cells = |first: i32, last: i32| usize::try_from(last - first + 1).unwrap_or(1).max(1);
    Ok((cells(left, right), cells(top, bottom)))
}
