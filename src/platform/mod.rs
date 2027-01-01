//! One thin native window per operating system. Each module exposes `run`,
//! which owns the event loop until the window is closed.

#[cfg(target_os = "linux")]
#[path = "x11/mod.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "macos/mod.rs"]
mod os;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod os;

#[cfg(unix)]
mod autostart;
pub mod channel;
mod connection;
mod displays;
mod origin;
mod power;
mod speed;
pub mod terminal;
pub(crate) mod trace;
mod update;

use crate::collect::site_name;
use crate::origin::Source;
use crate::settings::Folder;
use crate::ui::{App, Host};
use std::process::Command;

/// Starts without a window where a menu bar or notification area icon leads to
/// it. This is how Bytewatch starts at login.
pub const HIDDEN: &str = "--hidden";

/// Shows the window and blocks until the user quits.
pub fn run(app: App, hidden: bool) -> Result<(), String> {
    let hidden = hidden || app.starts_in_background();
    os::run(app, hidden)
}

/// What this system offers to the window.
pub fn host() -> Host {
    Host {
        icon: app_icon,
        draw_text: os::draw_text(),
        site_name: |address| site_name(*address),
        origins: Source { stamp: origin::stamp, origin: origin::of },
        now,
        boot: os::boot_id().unwrap_or_default(),
        folder: Folder(os::settings_folder()),
        program: program_path().unwrap_or_default(),
        languages: os::languages(),
        open_at_login: os::open_at_login,
        notifications_off: os::notifications_off,
        // On Linux, the window finds out later.
        has_status_item: cfg!(any(target_os = "macos", windows)),
        status_item_has_text: cfg_select! {
            target_os = "linux" => os::panel_shows_text(),
            _ => cfg!(target_os = "macos"),
        },
        hides_system_ports: cfg!(target_os = "macos"),
        file,
        newest: update::newest,
        public_ip: update::public_ip,
        network: connection::snapshot,
        profile_network: connection::profile::network_id,
        external_display: displays::external,
        on_battery: power::on_battery,
        test_connection: connection::test,
        check_internet: connection::internet,
        check_dns: connection::dns,
        test_speed: speed::test,
        update_command: update::command(),
        install_update: update::installer(),
        remote: None,
    }
}

/// Where the user finds a program, if it still exists.
fn file(path: &str) -> Option<String> {
    #[cfg(windows)]
    let path = &os::with_drive_letter(path)?;
    let file = std::path::Path::new(path);
    (file.is_absolute() && file.exists()).then(|| path.to_owned())
}

/// The program that connects to other computers.
pub fn remote_shell() -> Command {
    Command::new(cfg_select! {
        windows => system_program(r"OpenSSH\ssh.exe"),
        _ => "ssh",
    })
}

/// A program of Windows. The name alone would also find one in our own folder.
#[cfg(windows)]
fn system_program(name: &str) -> std::path::PathBuf {
    os::system_folder().join(name)
}

/// Keeps Windows from opening a terminal window for a program.
pub fn hide_console(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = command;
}

/// Date and time where the user is.
#[cfg(unix)]
fn now() -> crate::quota::Moment {
    use crate::quota::{Date, Moment};
    use std::ffi::{c_int, c_long, c_void};
    /// `struct tm`
    #[repr(C)]
    struct Time {
        second: c_int,
        minute: c_int,
        hour: c_int,
        day: c_int,
        month: c_int,
        year: c_int,
        others: [c_int; 3],
        offset: c_long,
        zone: *const c_void,
    }
    unsafe extern "C" {
        fn time(now: *mut i64) -> i64;
        fn localtime_r(time: *const i64, out: *mut Time) -> *mut Time;
    }
    // SAFETY: all-zero is a valid value, and both functions only write to it.
    let time = unsafe {
        let mut local: Time = std::mem::zeroed();
        let mut now = 0;
        time(&mut now);
        localtime_r(&now, &mut local);
        local
    };
    Moment {
        date: Date { year: time.year + 1900, month: time.month as u8 + 1, day: time.day as u8 },
        seconds: (time.hour * 3600 + time.minute * 60 + time.second) as u32,
    }
}

#[cfg(windows)]
use os::now;

/// Reports a fatal error where the user can see it.
pub fn fail(message: &str) {
    eprintln!("bytewatch: {message}");
    #[cfg(windows)]
    os::message_box(message);
}

/// Where other programs find this one, also after an update.
pub fn program_path() -> std::io::Result<String> {
    let program = std::env::current_exe()?;
    #[cfg(windows)]
    let program = {
        // The same program for terminals and for those that read what it prints.
        let console = program.with_extension("com");
        if console.exists() { console } else { program }
    };
    let program = program.to_str().ok_or(std::io::ErrorKind::InvalidFilename)?;
    Ok(cfg_select! {
        unix => autostart::without_version(program),
        _ => program.to_owned(),
    })
}

/// Applies process-wide security settings. Call this early in `main`.
pub fn harden() {
    #[cfg(windows)]
    os::load_libraries_from_system_only();
}

/// The files this program was started with.
pub struct OpenFiles {
    #[cfg(target_os = "macos")]
    files: Vec<std::ffi::c_int>,
}

impl OpenFiles {
    pub fn now() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            files: os::open_files().collect(),
        }
    }

    /// Hides files opened since `now` from commands we start. macOS frameworks
    /// do not do that for the channel to the kernel that they measure with.
    pub fn keep_only_these(&self) {
        #[cfg(target_os = "macos")]
        os::open_files().filter(|file| !self.files.contains(file)).for_each(os::hide_from_children);
    }
}

/// Icon of the app that a program belongs to, if it has one of its own.
pub fn app_icon(path: &str) -> Option<crate::gfx::Image> {
    cfg_select! {
        any(target_os = "macos", windows) => os::app_icon(path),
        _ => {
            let _ = path;
            None
        }
    }
}

/// Makes Ctrl+C stop only the command we started, so that we can still report
/// what it used. The command itself gets the usual behavior back.
pub fn leave_interrupts_to_child() {
    #[cfg(windows)]
    os::ignore_interrupts();
    #[cfg(unix)]
    {
        use std::ffi::c_int;
        unsafe extern "C" {
            fn signal(number: c_int, handler: extern "C" fn(c_int)) -> usize;
        }
        extern "C" fn nothing(_: c_int) {}
        const SIGINT: c_int = 2;
        const SIGQUIT: c_int = 3;
        // SAFETY: an empty handler is safe at any moment. Unlike "ignore", a
        // handler is not passed on to the programs we start.
        unsafe {
            signal(SIGINT, nothing);
            signal(SIGQUIT, nothing);
        }
    }
}

/// Makes terminal output visible. Windows detaches graphical programs from the
/// terminal they were started from; elsewhere there is nothing to do.
pub fn attach_console() {
    #[cfg(windows)]
    os::attach_console();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_knows_the_time_and_where_to_store() {
        let host = host();
        let now = (host.now)();
        assert!((2026..3000).contains(&now.date.year) && now.seconds < 24 * 60 * 60 + 1);
        assert!((1..=12).contains(&now.date.month) && (1..=31).contains(&now.date.day));
        assert!(!host.boot.is_empty() && host.folder.0.is_some());
        assert!((host.open_at_login)(None).is_some());
    }
}
