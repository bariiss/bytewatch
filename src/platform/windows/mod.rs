//! Windows window and notification area icon: plain Win32 and GDI.
//!
//! Closing the window leaves the icon in the notification area running.

mod save;
mod text;

use crate::collect;
use crate::gfx::{DrawText, Image, png};
use crate::i18n::fill;
use crate::platform::HIDDEN;
use crate::quota::{Date, Moment};
use crate::ui::{App, DEFAULT_SIZE, DOWNLOAD, Event, Key, MIN_SIZE, Response, TITLE, WEBSITE};
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

type Handle = *mut c_void;

const WM_NULL: u32 = 0x0000;
const WM_DESTROY: u32 = 0x0002;
const WM_SIZE: u32 = 0x0005;
const WM_PAINT: u32 = 0x000f;
const WM_CLOSE: u32 = 0x0010;
const WM_ENDSESSION: u32 = 0x0016;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_SETTINGCHANGE: u32 = 0x001a;
const WM_GETMINMAXINFO: u32 = 0x0024;
const WM_SETICON: u32 = 0x0080;
const WM_KEYDOWN: u32 = 0x0100;
const WM_CHAR: u32 = 0x0102;
const WM_TIMER: u32 = 0x0113;
const MAP_TIMER: usize = 1;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_CAPTURECHANGED: u32 = 0x0215;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_MOUSEWHEEL: u32 = 0x020a;
const WM_MOUSELEAVE: u32 = 0x02a3;
const WM_DPICHANGED: u32 = 0x02e0;
/// Posted by the collector thread after each measurement.
const WM_MEASURED: u32 = 0x8000;
/// Mouse events on the notification area icon.
const WM_ICON: u32 = 0x8001;
/// Sent by a second Bytewatch, which then exits.
const WM_OPEN: u32 = 0x8002;

const CLASS_NAME: &str = "BytewatchWindow";
const SHOW_NORMAL: i32 = 1;
const HIDE: i32 = 0;
const SWP_NOZORDER: u32 = 0x0004;
/// Title bar, edges and buttons.
const OVERLAPPED_WINDOW: u32 = 0x00cf_0000;

type WindowProc = unsafe extern "system" fn(Handle, u32, usize, isize) -> isize;

#[repr(C)]
struct WindowClass {
    style: u32,
    procedure: WindowProc,
    class_extra: i32,
    window_extra: i32,
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu_name: *const u16,
    class_name: *const u16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct Message {
    window: Handle,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point: Point,
}

#[repr(C)]
struct PaintStruct {
    context: Handle,
    erase: i32,
    area: Rect,
    reserved: [u8; 40],
}

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    image_size: u32,
    x_per_meter: i32,
    y_per_meter: i32,
    colors_used: u32,
    colors_important: u32,
}

#[repr(C)]
struct MinMaxInfo {
    reserved: Point,
    max_size: Point,
    max_position: Point,
    min_track: Point,
    max_track: Point,
}

#[repr(C)]
struct TrackMouse {
    size: u32,
    flags: u32,
    window: Handle,
    hover_time: u32,
}

/// `ICONINFO`
#[repr(C)]
struct IconInfo {
    is_icon: i32,
    hotspot: [u32; 2],
    mask: Handle,
    color: Handle,
}

/// `NOTIFYICONDATAW`
#[repr(C)]
struct NotifyIcon {
    size: u32,
    window: Handle,
    id: u32,
    flags: u32,
    message: u32,
    icon: Handle,
    tip: [u16; 128],
    state: [u32; 2],
    info: [u16; 256],
    version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: [u32; 4],
    balloon_icon: Handle,
}

// Compared with the Windows SDK; a mismatch would corrupt memory.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<WindowClass>() == 72);
    assert!(size_of::<Message>() == 48);
    assert!(size_of::<PaintStruct>() == 72);
    assert!(size_of::<BitmapInfoHeader>() == 40);
    assert!(size_of::<NotifyIcon>() == 976);
    assert!(size_of::<IconInfo>() == 32);
};

#[link(name = "user32")]
unsafe extern "system" {
    fn MonitorFromWindow(window: Handle, otherwise: u32) -> Handle;
    fn GetMonitorInfoW(monitor: Handle, info: *mut MonitorInfo) -> i32;
    fn GetShellWindow() -> Handle;
    fn GetWindowThreadProcessId(window: Handle, process: *mut u32) -> u32;
    fn SetProcessDpiAwarenessContext(context: isize) -> i32;
    fn LoadCursorW(instance: Handle, name: usize) -> Handle;
    fn RegisterClassW(class: *const WindowClass) -> u16;
    fn CreateWindowExW(
        extended_style: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Handle,
        menu: Handle,
        instance: Handle,
        parameter: *const c_void,
    ) -> Handle;
    fn DefWindowProcW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
    fn GetMessageW(message: *mut Message, window: Handle, first: u32, last: u32) -> i32;
    fn TranslateMessage(message: *const Message) -> i32;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn PostMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> i32;
    fn PostQuitMessage(code: i32);
    fn SetTimer(window: Handle, id: usize, milliseconds: u32, callback: *const c_void) -> usize;
    fn KillTimer(window: Handle, id: usize) -> i32;
    fn DestroyWindow(window: Handle) -> i32;
    fn ShowWindow(window: Handle, command: i32) -> i32;
    fn SetWindowPos(window: Handle, after: Handle, x: i32, y: i32, w: i32, h: i32, flags: u32) -> i32;
    fn GetWindowRect(window: Handle, rect: *mut Rect) -> i32;
    fn GetWindowLongW(window: Handle, index: i32) -> u32;
    fn SetWindowLongW(window: Handle, index: i32, value: u32) -> u32;
    fn IsZoomed(window: Handle) -> i32;
    fn IsIconic(window: Handle) -> i32;
    fn IsWindowVisible(window: Handle) -> i32;
    fn SystemParametersInfoW(action: u32, param: u32, value: *mut c_void, flags: u32) -> i32;
    fn ReleaseCapture() -> i32;
    fn SetCapture(window: Handle) -> Handle;
    fn GetCapture() -> Handle;
    fn GetDpiForWindow(window: Handle) -> u32;
    fn AdjustWindowRectExForDpi(rect: *mut Rect, style: u32, menu: i32, extended: u32, dpi: u32) -> i32;
    fn GetClientRect(window: Handle, rect: *mut Rect) -> i32;
    fn InvalidateRect(window: Handle, rect: *const Rect, erase: i32) -> i32;
    fn BeginPaint(window: Handle, paint: *mut PaintStruct) -> Handle;
    fn EndPaint(window: Handle, paint: *const PaintStruct) -> i32;
    fn TrackMouseEvent(track: *mut TrackMouse) -> i32;
    fn SendMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
    fn FindWindowW(class: *const u16, title: *const u16) -> Handle;
    fn SetWindowTextW(window: Handle, title: *const u16) -> i32;
    fn SetForegroundWindow(window: Handle) -> i32;
    fn RegisterWindowMessageW(name: *const u16) -> u32;
    fn ChangeWindowMessageFilterEx(window: Handle, message: u32, action: u32, info: *mut c_void) -> i32;
    fn CreateIconFromResourceEx(
        data: *const u8,
        size: u32,
        icon: i32,
        version: u32,
        width: i32,
        height: i32,
        flags: u32,
    ) -> Handle;
    fn PrivateExtractIconsW(
        file: *const u16,
        index: i32,
        width: i32,
        height: i32,
        icons: *mut Handle,
        ids: *mut u32,
        count: u32,
        flags: u32,
    ) -> u32;
    fn GetIconInfo(icon: Handle, info: *mut IconInfo) -> i32;
    fn DestroyIcon(icon: Handle) -> i32;
    fn GetDC(window: Handle) -> Handle;
    fn ReleaseDC(window: Handle, context: Handle) -> i32;
    fn OpenClipboard(window: Handle) -> i32;
    fn GetClipboardData(format: u32) -> Handle;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, memory: Handle) -> Handle;
    fn CloseClipboard() -> i32;
    fn CreatePopupMenu() -> Handle;
    fn ModifyMenuW(menu: Handle, item: u32, flags: u32, id: usize, text: *const u16) -> i32;
    fn AppendMenuW(menu: Handle, flags: u32, id: usize, text: *const u16) -> i32;
    fn TrackPopupMenu(
        menu: Handle,
        flags: u32,
        x: i32,
        y: i32,
        reserved: i32,
        window: Handle,
        area: *const Rect,
    ) -> i32;
    fn DestroyMenu(menu: Handle) -> i32;
    fn GetKeyState(key: i32) -> i16;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn ScreenToClient(window: Handle, point: *mut Point) -> i32;
    fn MessageBoxW(window: Handle, text: *const u16, title: *const u16, kind: u32) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn GetDIBits(
        context: Handle,
        bitmap: Handle,
        first_line: u32,
        lines: u32,
        pixels: *mut c_void,
        info: *mut BitmapInfoHeader,
        usage: u32,
    ) -> i32;
    fn DeleteObject(object: Handle) -> i32;
    fn SetDIBitsToDevice(
        context: Handle,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        source_x: i32,
        source_y: i32,
        first_line: u32,
        lines: u32,
        pixels: *const c_void,
        info: *const BitmapInfoHeader,
        usage: u32,
    ) -> i32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(window: Handle, attribute: u32, value: *const c_void, size: u32) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn IsUserAnAdmin() -> i32;
    fn ShellExecuteW(
        window: Handle,
        verb: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
    ) -> isize;
    fn Shell_NotifyIconW(action: u32, data: *const NotifyIcon) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    fn DuplicateTokenEx(
        token: Handle,
        access: u32,
        attributes: *const c_void,
        level: i32,
        kind: i32,
        copy: *mut Handle,
    ) -> i32;
    fn CreateProcessWithTokenW(
        token: Handle,
        logon: u32,
        program: *const u16,
        command: *mut u16,
        flags: u32,
        environment: *const c_void,
        folder: *const u16,
        startup: *const StartupInfo,
        started: *mut ProcessInformation,
    ) -> i32;
    fn RegSetKeyValueW(
        key: isize,
        path: *const u16,
        name: *const u16,
        kind: u32,
        data: *const u16,
        size: u32,
    ) -> i32;
    fn RegDeleteKeyValueW(key: isize, path: *const u16, name: *const u16) -> i32;
    fn RegGetValueW(
        key: isize,
        path: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLocalTime(time: *mut [u16; 8]);
    fn GetSystemDirectoryW(folder: *mut u16, len: u32) -> u32;
    fn GetUserPreferredUILanguages(flags: u32, count: *mut u32, names: *mut u16, len: *mut u32) -> i32;
    fn OpenProcess(access: u32, inherit: i32, process: u32) -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn AttachConsole(process: u32) -> i32;
    fn SetDefaultDllDirectories(flags: u32) -> i32;
    fn GlobalAlloc(flags: u32, size: usize) -> Handle;
    fn GlobalFree(memory: Handle) -> Handle;
    fn GlobalLock(memory: Handle) -> *mut u16;
    fn GlobalUnlock(memory: Handle) -> i32;
    fn GlobalSize(memory: Handle) -> usize;
    fn QueryDosDeviceW(drive: *const u16, target: *mut u16, size: u32) -> u32;
    fn SetConsoleCtrlHandler(handler: extern "system" fn(u32) -> i32, add: i32) -> i32;
}

static APP: Mutex<Option<App>> = Mutex::new(None);

fn app() -> MutexGuard<'static, Option<App>> {
    APP.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn draw_text() -> Option<DrawText> {
    Some(text::draw)
}

/// Asks the system, because the user can change environment variables, and we may have
/// more rights than the user.
pub fn system_folder() -> PathBuf {
    let mut folder = [0u16; 260];
    // SAFETY: the pointer and length describe `folder`.
    let len = unsafe { GetSystemDirectoryW(folder.as_mut_ptr(), folder.len() as u32) } as usize;
    // A longer folder would give the length that it needs instead.
    let folder = folder.get(..len).filter(|folder| !folder.is_empty());
    folder.map_or_else(|| r"C:\Windows\System32".into(), |folder| String::from_utf16_lossy(folder).into())
}

pub fn settings_folder() -> Option<PathBuf> {
    let folder = std::env::var_os("APPDATA").map(PathBuf::from).filter(|path| path.is_absolute());
    Some(folder?.join(TITLE))
}

/// Date and time where the user is.
pub fn now() -> Moment {
    let mut time = [0u16; 8];
    // SAFETY: a SYSTEMTIME consists of eight 16-bit numbers.
    unsafe { GetLocalTime(&mut time) };
    let [year, month, _, day, hour, minute, second, _] = time;
    Moment {
        date: Date { year: year.into(), month: month as u8, day: day as u8 },
        seconds: u32::from(hour) * 3600 + u32::from(minute) * 60 + u32::from(second),
    }
}

/// Changes each time the system starts.
pub fn boot_id() -> Option<String> {
    /// `KUSER_SHARED_DATA.BootId`, which every process can read.
    const BOOT_ID: *const u32 = 0x7ffe_02c4 as *const u32;
    // SAFETY: Windows maps this page at the same address into every process.
    Some(unsafe { BOOT_ID.read_volatile() }.to_string())
}

/// Languages from the system settings, best first.
pub fn languages() -> Vec<String> {
    const NAMES: u32 = 8;
    let (mut count, mut names) = (0, [0u16; 512]);
    let mut len = names.len() as u32;
    // SAFETY: `len` is the size of the buffer.
    let done = unsafe { GetUserPreferredUILanguages(NAMES, &mut count, names.as_mut_ptr(), &mut len) };
    if done == 0 {
        return Vec::new();
    }
    // Each name ends with a zero, and the list with another one.
    let names = names.split(|unit| *unit == 0).take_while(|name| !name.is_empty());
    names.map(String::from_utf16_lossy).collect()
}

const CURRENT_USER: isize = 0x8000_0001u32.cast_signed() as isize;

/// Windows starts what is listed in this place of the registry.
pub fn open_at_login(on: Option<bool>) -> Option<bool> {
    const TEXT: u32 = 1;
    const ANY_TEXT: u32 = 2;
    let path = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let name = wide(TITLE);
    let program = std::env::current_exe().ok()?;
    let command = wide(&format!("\"{}\" {HIDDEN}", program.to_str()?));
    // SAFETY: all strings are NUL-terminated, and the size covers `command`.
    unsafe {
        match on {
            Some(true) => {
                let size = size_of_val(command.as_slice()) as u32;
                RegSetKeyValueW(CURRENT_USER, path.as_ptr(), name.as_ptr(), TEXT, command.as_ptr(), size);
            }
            Some(false) => {
                RegDeleteKeyValueW(CURRENT_USER, path.as_ptr(), name.as_ptr());
            }
            None => {}
        }
        let (path, name) = (path.as_ptr(), name.as_ptr());
        let found = RegGetValueW(CURRENT_USER, path, name, ANY_TEXT, null_mut(), null_mut(), null_mut());
        Some(found == 0)
    }
}

pub fn run(mut state: App, hidden: bool) -> Result<(), String> {
    const PER_MONITOR_AWARE_V2: isize = -4;
    const ARROW: usize = 32512;
    const DEFAULT_POSITION: i32 = i32::MIN;

    // Remote titles can be identical in privacy mode. Only the local window is unique.
    let (class_name, title) = (wide(CLASS_NAME), wide(&state.title()));
    // SAFETY: both strings are NUL-terminated. The running copy may be hidden, so
    // it is allowed to come to the front.
    unsafe {
        let running = FindWindowW(class_name.as_ptr(), title.as_ptr());
        if !state.is_remote() && !running.is_null() && PostMessageW(running, WM_OPEN, 0, 0) != 0 {
            SetForegroundWindow(running);
            return Ok(());
        }
    }
    let source = state.source();
    *app() = Some(state);
    // SAFETY: every pointer refers to a live local value for the whole call,
    // and the window procedure matches the expected signature.
    let window = unsafe {
        SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        let class = WindowClass {
            style: 0x1 | 0x2, // Redraw everything when resized.
            procedure: window_procedure,
            class_extra: 0,
            window_extra: 0,
            instance,
            icon: null_mut(),
            cursor: LoadCursorW(null_mut(), ARROW),
            background: null_mut(),
            menu_name: null(),
            class_name: class_name.as_ptr(),
        };
        RegisterClassW(&class);
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            OVERLAPPED_WINDOW,
            DEFAULT_POSITION,
            DEFAULT_POSITION,
            DEFAULT_SIZE.0 as i32,
            DEFAULT_SIZE.1 as i32,
            null_mut(),
            null_mut(),
            instance,
            null(),
        )
    };
    if window.is_null() {
        return Err(format!("could not create a window: {}", std::io::Error::last_os_error()));
    }
    let size = outer_size(window, DEFAULT_SIZE);
    apply_title_bar_theme(window);
    set_window_icon(window);
    add_notification_icon(window);
    // SAFETY: `window` is valid until the message loop ends.
    unsafe {
        const ALLOW: u32 = 1;
        // Bytewatch may run as administrator while the sender does not.
        for message in [WM_OPEN, taskbar_created()] {
            ChangeWindowMessageFilterEx(window, message, ALLOW, null_mut());
        }
        place(window, size);
        change_window(window);
        if !hidden || !HAS_ICON.load(Ordering::Relaxed) {
            ShowWindow(window, SHOW_NORMAL);
        }
    }

    let address = window as usize;
    source.spawn(move |update| {
        let messages = app().as_mut().map(|app| app.update(update));
        messages.iter().flatten().for_each(|message| notify(address as Handle, message));
        // SAFETY: posting to a window that is already gone fails harmlessly.
        unsafe { PostMessageW(address as Handle, WM_MEASURED, 0, 0) };
    });

    // SAFETY: standard message loop; an all-zero MSG is a valid value.
    unsafe {
        let mut message: Message = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    collect::shutdown();
    Ok(())
}

/// Windows does not tell, and drops the messages.
pub fn notifications_off() -> bool {
    false
}

/// Whether the window is the small one right now.
static SMALL: AtomicBool = AtomicBool::new(false);
/// Where the full and the small window were last.
static PLACES: Mutex<[Option<Rect>; 2]> = Mutex::new([None; 2]);

/// Turns the window into the full or the small one, whichever the user wants.
fn change_window(window: Handle) {
    const STYLE: i32 = -16;
    /// A window without title bar and edges.
    const POPUP: u32 = 0x8000_0000;
    const VISIBLE: u32 = 0x1000_0000;
    const RESTORE: i32 = 9;
    const TOPMOST: isize = -1;
    const NOT_TOPMOST: isize = -2;
    const FRAME_CHANGED: u32 = 0x0020;
    const NOT_ACTIVE: u32 = 0x0010;
    const CORNERS: u32 = 33;
    const ROUND: i32 = 2;
    let Some((small, size)) = app().as_ref().map(|app| (app.is_small(), app.small_size())) else { return };
    if SMALL.swap(small, Ordering::Relaxed) == small {
        return;
    }
    let mut place = Rect::default();
    // SAFETY: `window` is valid, all pointers refer to live local values, and no
    // lock is held while Windows calls the window procedure.
    unsafe {
        if IsZoomed(window) != 0 {
            ShowWindow(window, RESTORE);
        }
        GetWindowRect(window, &mut place);
        let known = {
            let mut places = PLACES.lock().unwrap_or_else(PoisonError::into_inner);
            places[usize::from(!small)] = Some(place);
            places[usize::from(small)]
        };
        let scale = scale(window);
        let small_size = Point { x: (size.0 * scale).round() as i32, y: (size.1 * scale).round() as i32 };
        let place = match known {
            // The text size may be different now.
            Some(known) if small => {
                Rect { right: known.left + small_size.x, bottom: known.top + small_size.y, ..known }
            }
            Some(known) => known,
            // The upper right corner of the full window, where the pointer often is.
            None if small => {
                Rect { left: place.right - small_size.x, bottom: place.top + small_size.y, ..place }
            }
            None => {
                let size = outer_size(window, DEFAULT_SIZE);
                Rect { right: place.left + size.x, bottom: place.top + size.y, ..place }
            }
        };
        let style = if small { POPUP } else { OVERLAPPED_WINDOW };
        SetWindowLongW(window, STYLE, style | GetWindowLongW(window, STYLE) & VISIBLE);
        let after = if small { TOPMOST } else { NOT_TOPMOST } as Handle;
        let (width, height) = (place.right - place.left, place.bottom - place.top);
        SetWindowPos(window, after, place.left, place.top, width, height, FRAME_CHANGED | NOT_ACTIVE);
        let corners = if small { ROUND } else { 0 };
        DwmSetWindowAttribute(window, CORNERS, (&raw const corners).cast(), 4);
    }
}

/// Lets the pointer that was just pressed drag the window.
fn move_window(window: Handle) {
    const TITLE_PRESSED: u32 = 0x00a1;
    const TITLE_BAR: usize = 2;
    // SAFETY: called on the thread that owns the window, without holding a lock.
    unsafe {
        ReleaseCapture();
        SendMessageW(window, TITLE_PRESSED, TITLE_BAR, 0);
    }
}

/// Keeps Ctrl+C from ending this program. Programs started later are unaffected.
pub fn ignore_interrupts() {
    extern "system" fn handled(_: u32) -> i32 {
        1
    }
    // SAFETY: the handler does nothing and lives forever.
    unsafe { SetConsoleCtrlHandler(handled, 1) };
}

/// Windows Explorer sends this after it restarted and lost all icons.
fn taskbar_created() -> u32 {
    static MESSAGE: LazyLock<u32> = LazyLock::new(|| {
        let name = wide("TaskbarCreated");
        // SAFETY: the name is NUL-terminated.
        unsafe { RegisterWindowMessageW(name.as_ptr()) }
    });
    *MESSAGE
}

fn logo(size: usize) -> Handle {
    const ICON_VERSION: u32 = 0x0003_0000;
    let Some(image) = app().as_mut().map(|app| app.icon(size)) else { return null_mut() };
    let data = png::encode(size as u32, size as u32, image.pixels.as_flattened());
    let (len, size) = (data.len() as u32, size as i32);
    // SAFETY: the pointer and length describe `data`, a complete PNG file.
    unsafe { CreateIconFromResourceEx(data.as_ptr(), len, 1, ICON_VERSION, size, size, 0) }
}

fn set_window_icon(window: Handle) {
    const SMALL: usize = 0;
    const BIG: usize = 1;
    let points = scale(window) * 16.0;
    for (kind, size) in [(SMALL, points), (BIG, points * 2.0)] {
        let icon = logo(size as usize);
        // SAFETY: the icon stays valid for the life of the process.
        unsafe { SendMessageW(window, WM_SETICON, kind, icon as isize) };
    }
}

/// Whether the icon exists. Without it, closing the window has to quit.
static HAS_ICON: AtomicBool = AtomicBool::new(false);

fn add_notification_icon(window: Handle) {
    if app().as_ref().is_some_and(App::is_remote) {
        return;
    }
    const ADD: u32 = 0;
    const WITH_MESSAGE_ICON_TIP: u32 = 1 | 2 | 4;
    let icon = logo((scale(window) * 16.0) as usize);
    let data = notify_icon(window, WITH_MESSAGE_ICON_TIP, icon, TITLE);
    // SAFETY: `data` is a complete structure of the size it states.
    HAS_ICON.store(unsafe { Shell_NotifyIconW(ADD, &data) } != 0, Ordering::Relaxed);
}

fn update_notification_icon(window: Handle) {
    const MODIFY: u32 = 1;
    const WITH_TIP: u32 = 4;
    let Some(tip) = app().as_ref().map(App::status_text) else { return };
    // SAFETY: as in `add_notification_icon`.
    unsafe { Shell_NotifyIconW(MODIFY, &notify_icon(window, WITH_TIP, null_mut(), &tip)) };
}

/// Shows a message next to the notification area.
fn notify(window: Handle, message: &str) {
    const MODIFY: u32 = 1;
    const WITH_MESSAGE: u32 = 0x10;
    const WARNING: u32 = 2;
    let mut data = notify_icon(window, WITH_MESSAGE, null_mut(), "");
    copy_text(&mut data.info, message);
    copy_text(&mut data.info_title, TITLE);
    data.info_flags = WARNING;
    // SAFETY: as in `add_notification_icon`.
    unsafe { Shell_NotifyIconW(MODIFY, &data) };
}

/// Copies as much as fits. The last character stays zero.
fn copy_text(to: &mut [u16], text: &str) {
    let end = to.len() - 1;
    for (to, from) in to[..end].iter_mut().zip(text.encode_utf16()) {
        *to = from;
    }
}

fn remove_notification_icon(window: Handle) {
    const DELETE: u32 = 2;
    // SAFETY: as in `add_notification_icon`.
    unsafe { Shell_NotifyIconW(DELETE, &notify_icon(window, 0, null_mut(), "")) };
}

fn notify_icon(window: Handle, flags: u32, icon: Handle, text: &str) -> NotifyIcon {
    let mut tip = [0u16; 128];
    copy_text(&mut tip, text);
    NotifyIcon {
        size: size_of::<NotifyIcon>() as u32,
        window,
        id: 1,
        flags,
        message: WM_ICON,
        icon,
        tip,
        state: [0; 2],
        info: [0; 256],
        version: 0,
        info_title: [0; 64],
        info_flags: 0,
        guid: [0; 4],
        balloon_icon: null_mut(),
    }
}

/// Four bytes per pixel, rows from top to bottom.
fn bitmap_header(width: i32, height: i32) -> BitmapInfoHeader {
    BitmapInfoHeader {
        size: size_of::<BitmapInfoHeader>() as u32,
        width,
        height: -height, // Negative means top to bottom.
        planes: 1,
        bit_count: 32,
        compression: 0,
        image_size: 0,
        x_per_meter: 0,
        y_per_meter: 0,
        colors_used: 0,
        colors_important: 0,
    }
}

/// Icon inside a program file.
pub fn app_icon(path: &str) -> Option<Image> {
    const SIZE: usize = 64;
    // Paths from kernel events start with a device instead of a drive letter.
    let path = if path.starts_with(r"\Device\") { format!(r"\\?\GLOBALROOT{path}") } else { path.to_owned() };
    let mut icon: Handle = null_mut();
    let mut info = IconInfo { is_icon: 0, hotspot: [0; 2], mask: null_mut(), color: null_mut() };
    let size = SIZE as i32;
    let mut pixels = vec![[0u8; 4]; SIZE * SIZE];
    // SAFETY: all buffers are as large as stated and every handle is released.
    let lines = unsafe {
        let found = PrivateExtractIconsW(wide(&path).as_ptr(), 0, size, size, &mut icon, &mut 0, 1, 0);
        if found != 1 || icon.is_null() {
            return None;
        }
        let mut lines = 0;
        if GetIconInfo(icon, &mut info) != 0 {
            let mut header = bitmap_header(size, size);
            let context = GetDC(null_mut());
            lines =
                GetDIBits(context, info.color, 0, SIZE as u32, pixels.as_mut_ptr().cast(), &mut header, 0);
            ReleaseDC(null_mut(), context);
            DeleteObject(info.mask);
            DeleteObject(info.color);
        }
        DestroyIcon(icon);
        lines
    };
    for pixel in &mut pixels {
        pixel.swap(0, 2); // Windows stores blue first.
    }
    // Very old icons have no opacity and would be invisible.
    let visible = lines == size && pixels.iter().any(|pixel| pixel[3] > 0);
    visible.then_some(Image { width: SIZE, height: SIZE, pixels })
}

/// With a drive letter, which paths from kernel events do not have.
pub fn with_drive_letter(path: &str) -> Option<String> {
    if !path.starts_with(r"\Device\") {
        return Some(path.to_owned());
    }
    ('A'..='Z').find_map(|letter| {
        let drive = format!("{letter}:");
        let mut device = [0u16; 512];
        // SAFETY: the name is NUL-terminated, and the size is that of the buffer.
        unsafe { QueryDosDeviceW(wide(&drive).as_ptr(), device.as_mut_ptr(), device.len() as u32) };
        let device = String::from_utf16_lossy(device.split(|unit| *unit == 0).next()?);
        let rest = path.strip_prefix(&device).filter(|rest| !device.is_empty() && rest.starts_with('\\'))?;
        Some(drive + rest)
    })
}

/// Format of the clipboard for UTF-16 that ends with a zero.
const UNICODE_TEXT: u32 = 13;

fn copy_to_clipboard(window: Handle, text: &str) -> bool {
    const MOVABLE: u32 = 2;
    let text = wide(text);
    // SAFETY: the memory is as large as the text. It belongs to the system once the
    // clipboard has taken it, and is released otherwise.
    unsafe {
        let memory = GlobalAlloc(MOVABLE, size_of_val(text.as_slice()));
        if memory.is_null() {
            return false;
        }
        let data = GlobalLock(memory);
        if data.is_null() {
            GlobalFree(memory);
            return false;
        }
        data.copy_from_nonoverlapping(text.as_ptr(), text.len());
        GlobalUnlock(memory);
        if OpenClipboard(window) == 0 {
            GlobalFree(memory);
            return false;
        }
        let accepted = EmptyClipboard() != 0 && !SetClipboardData(UNICODE_TEXT, memory).is_null();
        if !accepted {
            GlobalFree(memory);
        }
        CloseClipboard() != 0 && accepted
    }
}

fn clipboard_text(window: Handle) -> String {
    let mut text = Vec::new();
    // SAFETY: the clipboard stays open while its memory is read, and the
    // reading ends at the size of that memory.
    unsafe {
        if OpenClipboard(window) == 0 {
            return String::new();
        }
        let memory = GetClipboardData(UNICODE_TEXT);
        if !memory.is_null() {
            let data = GlobalLock(memory);
            if !data.is_null() {
                let units = std::slice::from_raw_parts(data, GlobalSize(memory) / 2);
                text.extend(units.iter().copied().take_while(|unit| *unit != 0).take(200));
                GlobalUnlock(memory);
            }
        }
        CloseClipboard();
    }
    String::from_utf16_lossy(&text)
}

fn show_window(window: Handle) {
    change_window(window);
    // SAFETY: `window` is valid.
    unsafe {
        ShowWindow(window, SHOW_NORMAL);
        SetForegroundWindow(window);
    }
}

/// The menu while it is open, and the apps that it starts with.
static OPEN_MENU: Mutex<Option<(usize, Vec<String>)>> = Mutex::new(None);
/// Shows the window, in the menu of the notification area icon.
const OPEN: usize = 1;

fn menu_line(app: &App, name: &str) -> String {
    /// Windows does not make an open menu wider, so there is room for a longer speed.
    const ROOM: &str = "\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}\u{a0}";
    app.app_line(name).replace('&', "&&") + ROOM
}

/// Shows new speeds while the menu is open. The apps stay the same, because Windows
/// does not make room for others.
fn refresh_menu() {
    const BY_POSITION: u32 = 0x400;
    let open = OPEN_MENU.lock().unwrap_or_else(PoisonError::into_inner);
    let Some((menu, apps)) = open.as_ref() else { return };
    let lines: Option<Vec<_>> =
        app().as_ref().map(|app| apps.iter().map(|name| menu_line(app, name)).collect());
    // SAFETY: the menu exists while it is in `OPEN_MENU`, and Windows copies the texts.
    // It only draws the changes when it is told to; the class is that of all menus.
    unsafe {
        for (index, line) in (0..).zip(lines.iter().flatten()) {
            ModifyMenuW(*menu as Handle, index, BY_POSITION, OPEN, wide(line).as_ptr());
        }
        let on_screen = FindWindowW(wide("#32768").as_ptr(), null());
        if !on_screen.is_null() {
            InvalidateRect(on_screen, null(), 1);
        }
    }
}

/// Menu of the notification area icon.
fn show_menu(window: Handle) {
    const LISTED: usize = 5;
    const SEPARATOR: u32 = 0x800;
    const GRAYED: u32 = 0x1;
    const RETURN_COMMAND_RIGHT_BUTTON: u32 = 0x0100 | 0x0002;
    const ABOUT: usize = 2;
    const WEBSITE: usize = 3;
    const QUIT: usize = 4;
    const SETTINGS: usize = 5;
    const SMALL_WINDOW: usize = 6;
    const MIRRORED: u32 = 0x8000;

    let state = app().as_ref().map(|app| {
        let apps = app.busiest(LISTED);
        let lines: Vec<_> = apps.iter().map(|name| (0, OPEN, menu_line(app, name))).collect();
        (app.texts(), app.is_rtl(), apps, lines, app.limit_summary())
    });
    let Some((texts, rtl, apps, mut items, limit)) = state else { return };
    if items.is_empty() {
        items.push((GRAYED, 0, texts.nothing_uses_network.into()));
    }
    if let Some(limit) = limit {
        items.extend([(SEPARATOR, 0, String::new()), (0, SETTINGS, limit)]);
    }
    items.extend([
        (SEPARATOR, 0, String::new()),
        (0, OPEN, fill(texts.open, &[TITLE])),
        (0, SMALL_WINDOW, texts.small_window.into()),
        (0, SETTINGS, format!("{}…", texts.settings)),
        (0, ABOUT, fill(texts.about, &[TITLE])),
        (0, WEBSITE, fill(texts.on_github, &[TITLE])),
        (SEPARATOR, 0, String::new()),
        (0, QUIT, fill(texts.quit, &[TITLE])),
    ]);
    let flags = RETURN_COMMAND_RIGHT_BUTTON | if rtl { MIRRORED } else { 0 };
    // SAFETY: all strings are NUL-terminated and copied; the menu is destroyed.
    let chosen = unsafe {
        let menu = CreatePopupMenu();
        for (flags, id, text) in &items {
            AppendMenuW(menu, *flags, *id, wide(text).as_ptr());
        }
        let mut at = Point::default();
        GetCursorPos(&mut at);
        // Both calls around the menu make it close when the user clicks elsewhere.
        SetForegroundWindow(window);
        let set_open = |open| *OPEN_MENU.lock().unwrap_or_else(PoisonError::into_inner) = open;
        set_open(Some((menu as usize, apps)));
        let chosen = TrackPopupMenu(menu, flags, at.x, at.y, 0, window, null());
        set_open(None);
        PostMessageW(window, WM_NULL, 0, 0);
        DestroyMenu(menu);
        chosen
    };
    match usize::try_from(chosen).unwrap_or(0) {
        choice @ (OPEN | SMALL_WINDOW) => {
            if let Some(app) = app().as_mut() {
                app.show_small(choice == SMALL_WINDOW);
            }
            show_window(window);
            redraw(window);
        }
        ABOUT => {
            if let Some(app) = app().as_mut() {
                app.show_about();
            }
            show_window(window);
            redraw(window);
        }
        SETTINGS => {
            if let Some(app) = app().as_mut() {
                app.show_settings();
            }
            show_window(window);
            redraw(window);
        }
        WEBSITE => open(window, crate::ui::WEBSITE),
        // SAFETY: called on the thread that owns the window.
        QUIT => unsafe {
            DestroyWindow(window);
        },
        _ => {}
    }
}

/// Shows a website or a file in the program that the user has for it.
fn open(window: Handle, target: &str) {
    // SAFETY: no arguments.
    if unsafe { IsUserAnAdmin() } != 0 {
        // Never start other programs with administrator rights. If this fails, the
        // address can still be read in the window.
        let _ = open_as_desktop_user(&format!("\"{target}\""));
        return;
    }
    let (verb, target) = (wide("open"), wide(target));
    // SAFETY: all strings are NUL-terminated and outlive the call.
    unsafe { ShellExecuteW(window, verb.as_ptr(), target.as_ptr(), null(), null(), SHOW_NORMAL) };
}

/// Selects a file in the window of its folder.
fn show_in_folder(window: Handle, path: &str) {
    let arguments = format!("/select,\"{path}\"");
    // SAFETY: no arguments.
    if unsafe { IsUserAnAdmin() } != 0 {
        let _ = open_as_desktop_user(&arguments);
        return;
    }
    let Some(explorer) = explorer() else { return };
    let (verb, explorer, arguments) = (wide("open"), wide(&explorer), wide(&arguments));
    // SAFETY: all strings are NUL-terminated and outlive the call.
    unsafe {
        ShellExecuteW(window, verb.as_ptr(), explorer.as_ptr(), arguments.as_ptr(), null(), SHOW_NORMAL)
    };
}

fn explorer() -> Option<String> {
    system_folder().parent()?.join("explorer.exe").into_os_string().into_string().ok()
}

/// Starts Windows Explorer with the rights of the desktop instead of our own. It opens
/// the address or the file in its arguments.
fn open_as_desktop_user(arguments: &str) -> Option<()> {
    const QUERY_INFORMATION: u32 = 0x400;
    const DUPLICATE: u32 = 0x2;
    /// Query, duplicate, assign, and adjust the defaults and the session
    const START_PROCESS: u32 = 0x18b;
    const IMPERSONATION: i32 = 2;
    const PRIMARY: i32 = 1;
    let explorer = explorer()?;
    let mut command = wide(&format!("\"{explorer}\" {arguments}"));
    let explorer = wide(&explorer);
    let startup = StartupInfo { size: size_of::<StartupInfo>() as u32, ..StartupInfo::default() };
    let mut started = ProcessInformation::default();
    // SAFETY: every pointer refers to a live local value of the documented type,
    // the strings are NUL-terminated, and `Owned` closes each handle once.
    unsafe {
        let mut shell = 0;
        GetWindowThreadProcessId(GetShellWindow(), &mut shell);
        let process = Owned::new(OpenProcess(QUERY_INFORMATION, 0, shell))?;
        let mut token = null_mut();
        OpenProcessToken(process.0, DUPLICATE, &mut token);
        let token = Owned::new(token)?;
        let mut copy = null_mut();
        DuplicateTokenEx(token.0, START_PROCESS, null(), IMPERSONATION, PRIMARY, &mut copy);
        let copy = Owned::new(copy)?;
        let done = CreateProcessWithTokenW(
            copy.0,
            0,
            explorer.as_ptr(),
            command.as_mut_ptr(),
            0,
            null(),
            null(),
            &startup,
            &mut started,
        );
        if done == 0 {
            return None;
        }
    }
    drop((Owned::new(started.process), Owned::new(started.thread)));
    Some(())
}

/// A kernel handle that is closed when it goes out of scope.
struct Owned(Handle);

impl Owned {
    fn new(handle: Handle) -> Option<Self> {
        (!handle.is_null()).then_some(Self(handle))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle is open and belongs to this value alone.
        unsafe { CloseHandle(self.0) };
    }
}

/// `STARTUPINFOW`
#[repr(C)]
struct StartupInfo {
    size: u32,
    names: [*mut u16; 3],
    position_and_flags: [u32; 8],
    show_and_reserved: [u16; 2],
    reserved: *mut u8,
    streams: [Handle; 3],
}

impl Default for StartupInfo {
    fn default() -> Self {
        Self {
            size: 0,
            names: [null_mut(); 3],
            position_and_flags: [0; 8],
            show_and_reserved: [0; 2],
            reserved: null_mut(),
            streams: [null_mut(); 3],
        }
    }
}

/// `PROCESS_INFORMATION`
#[repr(C)]
struct ProcessInformation {
    process: Handle,
    thread: Handle,
    ids: [u32; 2],
}

impl Default for ProcessInformation {
    fn default() -> Self {
        Self { process: null_mut(), thread: null_mut(), ids: [0; 2] }
    }
}

pub fn message_box(text: &str) {
    const ERROR_ICON: u32 = 0x10;
    let (text, title) = (wide(text), wide(TITLE));
    // SAFETY: both strings are NUL-terminated and outlive the call.
    unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), ERROR_ICON) };
}

/// Bytewatch may run as administrator from a downloads folder, so libraries
/// placed next to it must not be loaded. `build.rs` covers those loaded at start.
pub fn load_libraries_from_system_only() {
    const SYSTEM32: u32 = 0x800;
    // SAFETY: no pointers involved.
    unsafe { SetDefaultDllDirectories(SYSTEM32) };
}

/// Lets command-line output reach the terminal that started us.
pub fn attach_console() {
    const PARENT: u32 = u32::MAX;
    // SAFETY: no pointers involved; failing means there is no terminal.
    unsafe { AttachConsole(PARENT) };
}

fn scale(window: Handle) -> f32 {
    // SAFETY: `window` is valid.
    let dpi = unsafe { GetDpiForWindow(window) };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

/// Puts a window of this size in the middle of its screen, or makes it smaller
/// when it would reach under the taskbar.
fn place(window: Handle, size: Point) {
    const NEAREST: u32 = 2;
    let mut screen = MonitorInfo { size: size_of::<MonitorInfo>() as u32, ..MonitorInfo::default() };
    // SAFETY: `window` is valid, and the structure says how large it is.
    unsafe {
        if GetMonitorInfoW(MonitorFromWindow(window, NEAREST), &mut screen) != 0 {
            let free = screen.work;
            let width = size.x.min(free.right - free.left);
            let height = size.y.min(free.bottom - free.top);
            let left = free.left + (free.right - free.left - width) / 2;
            let top = free.top + (free.bottom - free.top - height) / 2;
            SetWindowPos(window, null_mut(), left, top, width, height, SWP_NOZORDER);
        }
    }
}

/// `MONITORINFO`
#[repr(C)]
#[derive(Default)]
struct MonitorInfo {
    size: u32,
    all: Rect,
    /// Without the taskbar.
    work: Rect,
    flags: u32,
}

/// Window size, including borders, whose content has the given logical size.
fn outer_size(window: Handle, (width, height): (f32, f32)) -> Point {
    let scale = scale(window);
    let mut rect = Rect { right: (width * scale) as i32, bottom: (height * scale) as i32, ..Rect::default() };
    // SAFETY: `rect` is a valid in-out parameter.
    unsafe { AdjustWindowRectExForDpi(&mut rect, OVERLAPPED_WINDOW, 0, 0, (scale * 96.0) as u32) };
    Point { x: rect.right - rect.left, y: rect.bottom - rect.top }
}

fn prefers_dark() -> bool {
    const REG_DWORD: u32 = 0x10;
    let path = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = wide("AppsUseLightTheme");
    let (mut light, mut size) = (1u32, 4u32);
    // SAFETY: the output buffer is a u32 and `size` says so.
    let status = unsafe {
        let data = (&raw mut light).cast();
        RegGetValueW(CURRENT_USER, path.as_ptr(), name.as_ptr(), REG_DWORD, null_mut(), data, &mut size)
    };
    status == 0 && light == 0
}

fn apply_title_bar_theme(window: Handle) {
    const USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const CAPTION_COLOR: u32 = 35;
    let system = prefers_dark();
    let Some((dark, color)) = app().as_ref().map(|app| (app.is_dark(system), app.background(system))) else {
        return;
    };
    // Windows stores blue first.
    let color = color.swap_bytes() >> 8;
    let dark = i32::from(dark);
    // SAFETY: both attributes have 4 bytes. Older versions ignore them.
    unsafe {
        DwmSetWindowAttribute(window, USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), 4);
        DwmSetWindowAttribute(window, CAPTION_COLOR, (&raw const color).cast(), 4);
    }
}

fn dispatch(window: Handle, event: Event) {
    let response = app().as_mut().map_or(Response::Nothing, |app| app.handle(event));
    match response {
        Response::Nothing => {}
        Response::MoveWindow => move_window(window),
        Response::ResizeSmall => {
            const NO_MOVE: u32 = 0x0002;
            const NO_ACTIVATE: u32 = 0x0010;
            let Some(((width, height), dragging)) =
                app().as_ref().map(|app| (app.small_size(), app.resizing_small()))
            else {
                return;
            };
            let pixels = |points: f32| (points * scale(window)).round() as i32;
            // SAFETY: live popup window, owned by this thread. Capture keeps
            // delivering motion and button-up outside its old lower edge.
            unsafe {
                if dragging && GetCapture() != window {
                    SetCapture(window);
                }
                let mut work =
                    MonitorInfo { size: size_of::<MonitorInfo>() as u32, ..MonitorInfo::default() };
                let mut place = Rect::default();
                let mut flags = NO_MOVE | NO_ACTIVATE | SWP_NOZORDER;
                if !dragging
                    && GetWindowRect(window, &mut place) != 0
                    && GetMonitorInfoW(MonitorFromWindow(window, 2), &mut work) != 0
                    && place.top + pixels(height) > work.work.bottom
                {
                    place.top = work.work.top.max(work.work.bottom - pixels(height));
                    flags &= !NO_MOVE;
                }
                SetWindowPos(window, null_mut(), place.left, place.top, pixels(width), pixels(height), flags);
            }
            redraw(window);
        }
        Response::Redraw => redraw(window),
        Response::RequestAccess => restart_as_administrator(window),
        Response::OpenWebsite => open(window, WEBSITE),
        Response::OpenDownload => open(window, DOWNLOAD),
        Response::SaveHistory(filename, id) => {
            let path = save::history_path(window, filename);
            if let Some(app) = app().as_mut() {
                app.history_destination(id, path);
            }
            redraw(window);
        }
        Response::Copy | Response::ShowInFolder => {
            let subject = app().as_ref().map_or_default(|app| app.subject().to_owned());
            if response == Response::Copy {
                let success = copy_to_clipboard(window, &subject);
                if let Some(app) = app().as_mut() {
                    app.copy_finished(success);
                }
            } else {
                show_in_folder(window, &subject);
            }
            redraw(window);
        }
        Response::OpenSteps => {
            let steps = app().as_ref().and_then(App::steps);
            if let Some(steps) = steps.as_ref().and_then(|steps| steps.to_str()) {
                open(window, steps);
            }
            redraw(window);
        }
        Response::SettingsChanged => {
            let title = app().as_ref().filter(|app| app.is_remote()).map(App::title);
            if let Some(title) = title {
                // SAFETY: the window is live and the NUL-terminated title lives through the call.
                unsafe { SetWindowTextW(window, wide(&title).as_ptr()) };
            }
            apply_title_bar_theme(window);
            update_notification_icon(window);
            change_window(window);
            redraw(window);
        }
    }
}

fn redraw(window: Handle) {
    // SAFETY: a null rectangle means the whole window.
    unsafe { InvalidateRect(window, null(), 0) };
}

/// Starts an elevated copy, which makes Windows ask for permission, and closes
/// this one. If the user declines, nothing changes.
fn restart_as_administrator(window: Handle) {
    let Ok(program) = std::env::current_exe() else { return };
    let (verb, program) = (wide("runas"), wide(&program.to_string_lossy()));
    // The new copy looks for a window with our title, and must not find this one.
    let (waiting, title) = (wide("Restarting as administrator…"), wide(TITLE));
    // SAFETY: all strings are NUL-terminated and outlive the call.
    unsafe {
        SetWindowTextW(window, waiting.as_ptr());
        let result = ShellExecuteW(window, verb.as_ptr(), program.as_ptr(), null(), null(), SHOW_NORMAL);
        if result > 32 {
            DestroyWindow(window);
        } else {
            SetWindowTextW(window, title.as_ptr());
        }
    }
}

unsafe extern "system" fn window_procedure(
    window: Handle,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    // Signed 16-bit coordinates packed into `lparam`.
    let point = || {
        let scale = scale(window);
        (f32::from(lparam as i16) / scale, f32::from((lparam >> 16) as i16) / scale)
    };
    match message {
        WM_SIZE if wparam == 1 => {
            // SIZE_MINIMIZED. A restored window starts with fresh pixels.
            if let Some(app) = app().as_mut() {
                app.window_hidden();
            }
            // SAFETY: cancel our own timer and forward the unmodified arguments.
            return unsafe {
                KillTimer(window, MAP_TIMER);
                DefWindowProcW(window, message, wparam, lparam)
            };
        }
        WM_PAINT => paint(window),
        WM_TIMER if wparam == MAP_TIMER => {
            // SAFETY: only our own timer on the live window. Each paint re-arms it if needed.
            unsafe { KillTimer(window, MAP_TIMER) };
            redraw(window);
        }
        WM_ERASEBKGND => return 1, // Painting covers everything.
        WM_MEASURED => {
            redraw(window);
            update_notification_icon(window);
            refresh_menu();
        }
        WM_ICON => match lparam as u32 {
            WM_LBUTTONUP => show_window(window),
            WM_RBUTTONUP => show_menu(window),
            _ => {}
        },
        WM_OPEN => show_window(window),
        WM_CLOSE if HAS_ICON.load(Ordering::Relaxed) && app().as_ref().is_some_and(App::keeps_running) => {
            if let Some(app) = app().as_mut() {
                app.stop_monitors();
            }
            // SAFETY: `window` is valid; it only disappears from the screen.
            unsafe {
                KillTimer(window, MAP_TIMER);
                ShowWindow(window, HIDE);
            }
        }
        WM_ENDSESSION if wparam != 0 => close_app(),
        WM_SETTINGCHANGE => {
            apply_title_bar_theme(window);
            redraw(window);
        }
        WM_MOUSEMOVE => {
            const LEAVE: u32 = 0x2;
            let size = size_of::<TrackMouse>() as u32;
            let mut track = TrackMouse { size, flags: LEAVE, window, hover_time: 0 };
            // SAFETY: `track` is a valid, fully initialised structure.
            unsafe { TrackMouseEvent(&mut track) };
            let (x, y) = point();
            dispatch(window, Event::PointerMoved(x, y));
        }
        WM_MOUSELEAVE => dispatch(window, Event::PointerLeft),
        WM_LBUTTONUP => {
            let (x, y) = point();
            dispatch(window, Event::Lift(x, y));
            // SAFETY: only release capture owned by this window.
            unsafe {
                if GetCapture() == window {
                    ReleaseCapture();
                }
            }
        }
        WM_CAPTURECHANGED if SMALL.load(Ordering::Relaxed) => dispatch(window, Event::Release(0.)),
        WM_LBUTTONDOWN => {
            let (x, y) = point();
            dispatch(window, Event::Press(x, y));
        }
        WM_RBUTTONUP => {
            let (x, y) = point();
            dispatch(window, Event::RightClick(x, y));
        }
        WM_MOUSEWHEEL => {
            // Wheel coordinates are screen pixels, unlike WM_MOUSEMOVE.
            let mut at = Point { x: i32::from(lparam as i16), y: i32::from((lparam >> 16) as i16) };
            // SAFETY: the target window is live and the point is writable.
            if unsafe { ScreenToClient(window, &mut at) } != 0 {
                let scale = scale(window);
                if let Some(app) = app().as_mut() {
                    app.scroll_position(at.x as f32 / scale, at.y as f32 / scale);
                }
            }
            let notches = f32::from((wparam >> 16) as i16) / 120.0;
            dispatch(window, Event::Scroll(-notches * 84.0));
        }
        WM_KEYDOWN => {
            const COMMA: usize = 0xbc;
            const T: usize = 0x54;
            const CONTROL: i32 = 0x11;
            let key = match wparam {
                0x25 => Key::Left,
                0x26 => Key::Up,
                0x27 => Key::Right,
                0x28 => Key::Down,
                0x5d => Key::Menu,
                // SAFETY: no pointers involved.
                COMMA if unsafe { GetKeyState(CONTROL) } < 0 => Key::Settings,
                // SAFETY: as above.
                T if unsafe { GetKeyState(CONTROL) } < 0 => Key::Small,
                _ => return 0,
            };
            dispatch(window, Event::Key(key));
        }
        WM_CHAR => {
            const CONTROL_C: usize = 0x03;
            const CONTROL_F: usize = 0x06;
            const CONTROL_V: usize = 0x16;
            let event = match wparam {
                0x08 => Event::Key(Key::Backspace),
                0x09 => Event::Key(Key::Tab),
                0x0d => Event::Key(Key::Enter),
                0x1b => Event::Key(Key::Escape),
                0x20 => Event::Key(Key::Space),
                CONTROL_C => Event::Key(Key::Copy),
                CONTROL_F => Event::Key(Key::Find),
                0x10 => Event::Key(Key::ScreenSharing),
                0x0b => Event::Key(Key::Commands),
                CONTROL_V => {
                    clipboard_text(window).trim().chars().for_each(|c| dispatch(window, Event::Text(c)));
                    return 0;
                }
                _ => match char::from_u32(wparam as u32).filter(|c| !c.is_control()) {
                    Some(c) => Event::Text(c),
                    None => return 0,
                },
            };
            dispatch(window, event);
        }
        WM_GETMINMAXINFO if !SMALL.load(Ordering::Relaxed) => {
            // SAFETY: for this message `lparam` points to a MINMAXINFO.
            unsafe { (*(lparam as *mut MinMaxInfo)).min_track = outer_size(window, MIN_SIZE) };
        }
        WM_DPICHANGED => {
            // SAFETY: for this message `lparam` points to the suggested RECT.
            unsafe {
                let r = *(lparam as *const Rect);
                let (width, height) = (r.right - r.left, r.bottom - r.top);
                SetWindowPos(window, null_mut(), r.left, r.top, width, height, SWP_NOZORDER);
            }
        }
        WM_DESTROY => {
            close_app();
            remove_notification_icon(window);
            // SAFETY: called on the thread that runs the message loop.
            unsafe { PostQuitMessage(0) };
        }
        _ if message == taskbar_created() => add_notification_icon(window),
        // SAFETY: forwards the unmodified arguments.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    0
}

fn close_app() {
    if let Some(app) = app().as_mut() {
        app.close();
    }
}

fn paint(window: Handle) {
    let mut area = Rect::default();
    // SAFETY: both structures are plain data for which zero is valid.
    let (mut paint, context) = unsafe {
        let mut paint: PaintStruct = std::mem::zeroed();
        let context = BeginPaint(window, &mut paint);
        GetClientRect(window, &mut area);
        (paint, context)
    };
    let (width, height) = (area.right.max(0), area.bottom.max(0));
    if width > 0
        && height > 0
        && let Some(app) = app().as_mut()
    {
        const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
        let mut enabled = 0i32;
        // SAFETY: window is live and this query writes one BOOL to enabled.
        let animate = unsafe {
            IsWindowVisible(window) != 0
                && IsIconic(window) == 0
                && SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0) != 0
                && enabled != 0
        };
        let pixels =
            app.render_window(width as usize, height as usize, scale(window), prefers_dark(), animate);
        let info = bitmap_header(width, height);
        let (w, h) = (width as u32, height as u32);
        // SAFETY: `pixels` holds width * height 32-bit values as described by `info`.
        unsafe { SetDIBitsToDevice(context, 0, 0, w, h, 0, 0, 0, h, pixels.as_ptr().cast(), &info, 0) };
        if let Some(delay) = app.paint_delay() {
            // SAFETY: a null callback posts WM_TIMER to this window.
            unsafe { SetTimer(window, MAP_TIMER, delay.as_millis() as u32, null()) };
        } else {
            // SAFETY: cancel any pending timer left by an interrupted fade.
            unsafe { KillTimer(window, MAP_TIMER) };
        }
    }
    // SAFETY: matches the BeginPaint above.
    unsafe { EndPaint(window, &raw mut paint) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_text_can_be_pasted() {
        if std::env::var_os("CI").is_none() {
            return; // Nobody wants to lose what they copied.
        }
        // SAFETY: the built-in STATIC class needs no registration. A hidden window
        // gives EmptyClipboard a real owner, as required by SetClipboardData.
        let window = unsafe {
            CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                null(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        assert!(!window.is_null());
        assert!(copy_to_clipboard(window, "old"));
        assert!(copy_to_clipboard(window, r"C:\Program Files\Müzik"));
        assert_eq!(clipboard_text(window), r"C:\Program Files\Müzik");
        // SAFETY: the window was created by this test on this thread.
        unsafe { DestroyWindow(window) };
    }

    #[test]
    fn device_paths_get_their_drive_letter() {
        assert_eq!(with_drive_letter(r"C:\Windows").as_deref(), Some(r"C:\Windows"));
        assert_eq!(with_drive_letter(r"\Device\NoSuchDisk\file"), None);
        let mut device = [0u16; 512];
        // SAFETY: the size is that of the buffer.
        unsafe { QueryDosDeviceW(wide("C:").as_ptr(), device.as_mut_ptr(), device.len() as u32) };
        let device = String::from_utf16_lossy(device.split(|unit| *unit == 0).next().unwrap());
        assert_eq!(with_drive_letter(&format!(r"{device}\Windows")).as_deref(), Some(r"C:\Windows"));
    }
}
