//! One thin native window per operating system. Each module exposes `run`,
//! which owns the event loop until the window is closed.

#[cfg(target_os = "linux")]
#[path = "x11/mod.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;

use crate::ui::App;

/// Shows the window and blocks until the user quits.
pub fn run(app: App) -> Result<(), String> {
    os::run(app)
}

/// Reports a fatal error where the user can see it.
pub fn fail(message: &str) {
    eprintln!("bytewatch: {message}");
    #[cfg(windows)]
    os::message_box(message);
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
    #[cfg(any(target_os = "macos", windows))]
    return os::app_icon(path);
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = path;
        None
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
