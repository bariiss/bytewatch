//! macOS window and menu bar item: AppKit through the Objective-C runtime.
//!
//! Closing the window leaves the menu bar item running. One object, the content
//! view, also acts as delegate of the application, the window and the menu.

mod compact;
mod notifications;
mod text;

use super::autostart;
use crate::collect;
use crate::gfx::{DrawText, Image};
use crate::i18n::{Texts, fill};
use crate::platform::HIDDEN;
use crate::ui::quick_panel::{MENU_WIDTH, Panel};
use crate::ui::{App, DEFAULT_SIZE, DOWNLOAD, Event, Key, MIN_SIZE, Response, TITLE, WEBSITE};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::DropGuard;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

type Id = *mut c_void;
type Sel = *const c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RectF {
    origin: Point,
    /// Width and height.
    size: Point,
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    #[cfg(target_arch = "x86_64")]
    fn objc_msgSend_stret();
    fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra: usize) -> Id;
    fn objc_registerClassPair(class: Id);
    fn class_addMethod(class: Id, name: Sel, imp: *const c_void, types: *const c_char) -> i8;
    fn objc_autoreleasePoolPush() -> Id;
    fn objc_autoreleasePoolPop(pool: Id);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: Id;
    fn CGColorSpaceCreateWithName(name: Id) -> Id;
    fn CGColorSpaceRelease(space: Id);
    fn CGDataProviderCreateWithData(info: Id, data: *const c_void, size: usize, release: *const c_void)
    -> Id;
    fn CGDataProviderRelease(provider: Id);
    fn CGImageCreate(
        width: usize,
        height: usize,
        bits_per_component: usize,
        bits_per_pixel: usize,
        bytes_per_row: usize,
        space: Id,
        info: u32,
        provider: Id,
        decode: *const f64,
        interpolate: bool,
        intent: i32,
    ) -> Id;
    fn CGDataProviderCreateWithCFData(data: Id) -> Id;
    fn CGImageRelease(image: Id);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: Id,
        info: u32,
    ) -> Id;
    fn CGContextRelease(context: Id);
    fn CGContextDrawImage(context: Id, rect: RectF, image: Id);
    fn CGContextTranslateCTM(context: Id, x: f64, y: f64);
    fn CGContextScaleCTM(context: Id, x: f64, y: f64);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(allocator: Id, bytes: *const u8, len: isize) -> Id;
    fn CFRelease(object: Id);
    fn CFLocaleCopyPreferredLanguages() -> Id;
}

unsafe extern "C" {
    fn fcntl(file: c_int, command: c_int, ...) -> c_int;
    fn sysctlbyname(
        name: *const c_char,
        old: *mut u8,
        len: *mut usize,
        new: *const u8,
        new_len: usize,
    ) -> c_int;
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(queue: *const c_void, context: Id, work: extern "C" fn(Id));
}

/// Sends an Objective-C message. The argument and return types are spelled out
/// at every call because the runtime cannot check them.
macro_rules! send {
    ($object:expr, $selector:literal $(, $value:expr => $type:ty)* ; $return:ty) => {{
        let function: unsafe extern "C" fn(Id, Sel $(, $type)*) -> $return =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        function($object, sel_registerName($selector.as_ptr()) $(, $value)*)
    }};
}

use send;

static APP: Mutex<Option<App>> = Mutex::new(None);
/// Objects that live as long as the process, only used on the main thread.
static OBJECTS: OnceLock<Objects> = OnceLock::new();

struct Objects {
    view: Id,
    window: Id,
    /// Makes the title bar of the full window higher.
    toolbar: Id,
    /// Shows the speeds in the menu bar. A window about another computer does without
    /// it, so this and the menu are null.
    status_button: Id,
    status_menu: Id,
}

// SAFETY: every access happens on the main thread; see `redraw_on_main`.
unsafe impl Send for Objects {}
// SAFETY: as above.
unsafe impl Sync for Objects {}

/// Asks a running Bytewatch to show its window.
const OPEN_NOTIFICATION: &str = "io.github.bariiss.bytewatch.open";
const IDENTIFIER: &str = "io.github.bariiss.bytewatch";
/// With a window the app is in the Dock; without one only in the menu bar.
const REGULAR: isize = 0;
const ACCESSORY: isize = 1;

fn app() -> MutexGuard<'static, Option<App>> {
    APP.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn draw_text() -> Option<DrawText> {
    Some(text::draw)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute())
}

pub fn settings_folder() -> Option<PathBuf> {
    Some(home()?.join("Library/Application Support").join(TITLE))
}

/// Changes each time the system starts.
pub fn boot_id() -> Option<String> {
    let mut value = [0u8; 64];
    let mut len = value.len();
    // SAFETY: the system writes at most `len` bytes and stores how many.
    let status =
        unsafe { sysctlbyname(c"kern.bootsessionuuid".as_ptr(), value.as_mut_ptr(), &mut len, null(), 0) };
    let text = CStr::from_bytes_until_nul(&value).ok()?.to_str().ok()?;
    (status == 0).then(|| text.to_owned())
}

/// Languages from the system settings, best first.
pub fn languages() -> Vec<String> {
    // SAFETY: the array holds NSString objects, whose text is copied before the
    // array is released.
    unsafe {
        let _pool = DropGuard::new(objc_autoreleasePoolPush(), |pool| objc_autoreleasePoolPop(pool));
        let list = CFLocaleCopyPreferredLanguages();
        if list.is_null() {
            return Vec::new();
        }
        let list = DropGuard::new(list, |list| CFRelease(list));
        let count = send!(*list, c"count"; usize);
        let names = (0..count).map(|index| {
            let name = send!(*list, c"objectAtIndex:", index => usize; Id);
            CStr::from_ptr(send!(name, c"UTF8String"; *const c_char)).display().to_string()
        });
        names.collect()
    }
}

/// A launch agent starts us in the menu bar.
pub fn open_at_login(on: Option<bool>) -> Option<bool> {
    let file = home()?.join("Library/LaunchAgents").join(format!("{IDENTIFIER}.plist"));
    Some(autostart::switch(&file, on, |program| {
        let program = program.replace('&', "&amp;").replace('<', "&lt;");
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{IDENTIFIER}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{program}</string>
		<string>{HIDDEN}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#
        )
    }))
}

pub fn run(mut state: App, hidden: bool) -> Result<(), String> {
    let (source, title, is_remote) = (state.source(), state.title(), state.is_remote());
    *app() = Some(state);
    // SAFETY: called on the main thread; every selector and signature below
    // matches the AppKit headers.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        if !is_remote && already_running() {
            let center = send!(class(c"NSDistributedNotificationCenter"), c"defaultCenter"; Id);
            send!(center, c"postNotificationName:object:userInfo:deliverImmediately:",
                string(OPEN_NOTIFICATION) => Id, null_mut() => Id, null_mut() => Id, 1 => i8; ());
            return Ok(());
        }
        let ns_app = shared_application();
        let policy = if hidden { ACCESSORY } else { REGULAR };
        send!(ns_app, c"setActivationPolicy:", policy => isize; i8);

        const TITLE_HIDDEN: isize = 1;
        const TOOLBAR_UNIFIED: isize = 3;
        const NO_SEPARATOR: isize = 1;
        const BUFFERED: usize = 2;
        let frame = rect(f64::from(DEFAULT_SIZE.0), f64::from(DEFAULT_SIZE.1));
        let window = send!(class(c"NSWindow"), c"alloc"; Id);
        let window = send!(window, c"initWithContentRect:styleMask:backing:defer:",
            frame => RectF, FULL_STYLE => usize, BUFFERED => usize, 0 => i8; Id);
        if window.is_null() {
            return Err("could not create a window".into());
        }
        let view = send!(send!(view_class(), c"alloc"; Id), c"initWithFrame:", frame => RectF; Id);
        // Also track the floating window while another app is active.
        const TRACKING: usize = 0x01 | 0x02 | 0x80 | 0x200;
        let tracking = send!(class(c"NSTrackingArea"), c"alloc"; Id);
        let tracking = send!(tracking, c"initWithRect:options:owner:userInfo:",
            frame => RectF, TRACKING => usize, view => Id, null_mut() => Id; Id);
        send!(view, c"addTrackingArea:", tracking => Id; ());

        send!(window, c"setReleasedWhenClosed:", 0 => i8; ());
        send!(window, c"setDelegate:", view => Id; ());
        send!(window, c"setTitle:", string(&title) => Id; ());
        send!(window, c"setTitleVisibility:", TITLE_HIDDEN => isize; ());
        send!(window, c"setTitlebarAppearsTransparent:", 1 => i8; ());
        // An empty toolbar makes the title bar as high as our first row, which
        // puts the window buttons in line with it.
        let toolbar = send!(class(c"NSToolbar"), c"new"; Id);
        send!(window, c"setToolbar:", toolbar => Id; ());
        send!(window, c"setToolbarStyle:", TOOLBAR_UNIFIED => isize; ());
        send!(window, c"setTitlebarSeparatorStyle:", NO_SEPARATOR => isize; ());
        send!(window, c"setContentView:", view => Id; ());
        let minimum = Point { x: f64::from(MIN_SIZE.0), y: f64::from(MIN_SIZE.1) };
        send!(window, c"setContentMinSize:", minimum => Point; ());
        send!(window, c"center"; ());
        send!(window, c"setFrameAutosaveName:", string(full_place(is_remote)) => Id; i8);
        send!(window, c"makeFirstResponder:", view => Id; i8);
        send!(ns_app, c"setDelegate:", view => Id; ());
        let (status_button, status_menu) =
            if is_remote { (null_mut(), null_mut()) } else { status_item(view) };
        let _ = OBJECTS.set(Objects { view, window, toolbar, status_button, status_menu });
        apply_settings();
        if !hidden {
            send!(window, c"makeKeyAndOrderFront:", null_mut() => Id; ());
        }
        if send!(main_bundle(), c"bundleIdentifier"; Id).is_null()
            && let Some(app) = app().as_mut()
        {
            // Started without its bundle, so the Dock does not know the logo.
            let logo = ns_image(&app.icon(256), 256.0);
            send!(ns_app, c"setApplicationIconImage:", logo => Id; ());
        }
        if !is_remote {
            let center = send!(class(c"NSDistributedNotificationCenter"), c"defaultCenter"; Id);
            send!(center, c"addObserver:selector:name:object:", view => Id,
                sel_registerName(c"openWindow:".as_ptr()) => Sel, string(OPEN_NOTIFICATION) => Id,
                null_mut() => Id; ());
        }
        if !hidden {
            send!(ns_app, c"activateIgnoringOtherApps:", 1 => i8; ());
        }

        // Without this macOS slows the sampling down while the window is hidden.
        const KEEP_SAMPLING: u64 = 0x00ff_ffff & !(1 << 20);
        let process = send!(class(c"NSProcessInfo"), c"processInfo"; Id);
        let activity = send!(process, c"beginActivityWithOptions:reason:",
            KEEP_SAMPLING => u64, string("Measuring network traffic") => Id; Id);
        send!(activity, c"retain"; Id);

        source.spawn(|update| {
            let messages = app().as_mut().map(|app| app.update(update));
            messages.iter().flatten().for_each(|message| notifications::show(message));
            dispatch_async_f(&raw const _dispatch_main_q, null_mut(), redraw_on_main);
        });
        send!(ns_app, c"run"; ());
        objc_autoreleasePoolPop(pool);
    }
    Ok(())
}

pub fn notifications_off() -> bool {
    notifications::are_off()
}

/// Numbers of all open files.
pub fn open_files() -> impl Iterator<Item = c_int> {
    const LIMIT: c_int = 1024;
    const GET_FLAGS: c_int = 1;
    // SAFETY: only asks whether the number is in use.
    (0..LIMIT).filter(|file| unsafe { fcntl(*file, GET_FLAGS) } != -1)
}

pub fn hide_from_children(file: c_int) {
    const SET_FLAGS: c_int = 2;
    const CLOSE_ON_EXEC: c_int = 1;
    // SAFETY: changes a flag that this process itself does not depend on.
    unsafe { fcntl(file, SET_FLAGS, CLOSE_ON_EXEC) };
}

/// Icon of the application bundle around a program.
pub fn app_icon(path: &str) -> Option<Image> {
    const SIZE: usize = 64;
    /// Red, green, blue and then opacity that is multiplied in.
    const PREMULTIPLIED_LAST: u32 = 1;
    let end = path.find(".app/")? + ".app".len();
    let mut pixels = vec![[0u8; 4]; SIZE * SIZE];
    let mut area = rect(SIZE as f64, SIZE as f64);
    // SAFETY: called on the main thread; the bitmap describes `pixels`, which
    // outlives the context.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let workspace = send!(class(c"NSWorkspace"), c"sharedWorkspace"; Id);
        let icon = send!(workspace, c"iconForFile:", string(&path[..end]) => Id; Id);
        let picture = send!(icon, c"CGImageForProposedRect:context:hints:",
            &raw mut area => *mut RectF, null_mut() => Id, null_mut() => Id; Id);
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let context = CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            SIZE,
            SIZE,
            8,
            SIZE * 4,
            space,
            PREMULTIPLIED_LAST,
        );
        if !context.is_null() && !picture.is_null() {
            CGContextDrawImage(context, rect(SIZE as f64, SIZE as f64), picture);
        }
        if !context.is_null() {
            CGContextRelease(context);
        }
        CGColorSpaceRelease(space);
        objc_autoreleasePoolPop(pool);
    }
    for [red, green, blue, alpha] in &mut pixels {
        for color in [red, green, blue] {
            let full = u32::from(*color) * 255;
            *color = full.checked_div(u32::from(*alpha)).unwrap_or(0).min(255) as u8;
        }
    }
    let visible = pixels.iter().any(|pixel| pixel[3] > 0);
    visible.then_some(Image { width: SIZE, height: SIZE, pixels })
}

fn shared_application() -> Id {
    // SAFETY: returns the application singleton.
    unsafe { send!(class(c"NSApplication"), c"sharedApplication"; Id) }
}

fn main_bundle() -> Id {
    // SAFETY: returns the bundle singleton.
    unsafe { send!(class(c"NSBundle"), c"mainBundle"; Id) }
}

/// Whether another Bytewatch is in the menu bar already. Windows about other computers
/// do not count.
fn already_running() -> bool {
    // SAFETY: plain queries; the array holds NSRunningApplication objects.
    unsafe {
        let identifier = send!(main_bundle(), c"bundleIdentifier"; Id);
        if identifier.is_null() {
            return false;
        }
        let running = send!(class(c"NSRunningApplication"),
            c"runningApplicationsWithBundleIdentifier:", identifier => Id; Id);
        let count = send!(running, c"count"; usize);
        (0..count).any(|index| {
            let other = send!(running, c"objectAtIndex:", index => usize; Id);
            let id = send!(other, c"processIdentifier"; i32).cast_unsigned();
            id != std::process::id() && !collect::arguments(id).iter().any(|argument| argument == "--host")
        })
    }
}

/// Adds the menu bar item and returns the button and the menu inside it.
fn status_item(view: Id) -> (Id, Id) {
    const VARIABLE_LENGTH: f64 = -1.0;
    // SAFETY: AppKit object construction on the main thread. The item is
    // retained because the status bar does not do that.
    unsafe {
        let bar = send!(class(c"NSStatusBar"), c"systemStatusBar"; Id);
        let item = send!(bar, c"statusItemWithLength:", VARIABLE_LENGTH => f64; Id);
        send!(item, c"retain"; Id);
        let menu = new_menu("");
        send!(menu, c"setDelegate:", view => Id; ());
        send!(item, c"setMenu:", menu => Id; ());
        let button = send!(item, c"button"; Id);
        send!(button, c"setToolTip:", string(TITLE) => Id; ());
        (button, menu)
    }
}

/// Copies an image whose pixels map to `width` points.
fn ns_image(image: &Image, width: f64) -> Id {
    /// Red, green, blue and then opacity that is not multiplied in.
    const ALPHA_LAST: u32 = 3;
    let bytes = image.pixels.as_flattened();
    let size = Point { x: width, y: width * image.height as f64 / image.width as f64 };
    // SAFETY: the data is copied, sized `width * height * 4`, and every created
    // object is released after the image has retained it.
    unsafe {
        let data = CFDataCreate(null_mut(), bytes.as_ptr(), bytes.len().cast_signed());
        let data = DropGuard::new(data, |data| CFRelease(data));
        let provider = CGDataProviderCreateWithCFData(*data);
        let provider = DropGuard::new(provider, |provider| CGDataProviderRelease(provider));
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let space = DropGuard::new(space, |space| CGColorSpaceRelease(space));
        let (w, h) = (image.width, image.height);
        let picture = CGImageCreate(w, h, 8, 32, w * 4, *space, ALPHA_LAST, *provider, null(), true, 0);
        let picture = DropGuard::new(picture, |picture| CGImageRelease(picture));
        let result = send!(class(c"NSImage"), c"alloc"; Id);
        let result = send!(result, c"initWithCGImage:size:", *picture => Id, size => Point; Id);
        send!(result, c"autorelease"; Id)
    }
}

fn new_menu(title: &str) -> Id {
    // SAFETY: plain AppKit object construction on the main thread.
    unsafe {
        let menu = send!(class(c"NSMenu"), c"alloc"; Id);
        send!(menu, c"initWithTitle:", string(title) => Id; Id)
    }
}

/// Adds an item. Without an action it is a grey label.
fn add_item(menu: Id, title: &str, action: Option<&CStr>, key: &str) -> Id {
    // SAFETY: as above; `action` names a method without a return value.
    unsafe {
        let action = action.map_or(null(), |a| sel_registerName(a.as_ptr()));
        send!(menu, c"addItemWithTitle:action:keyEquivalent:",
            string(title) => Id, action => Sel, string(key) => Id; Id)
    }
}

fn add_separator(menu: Id) {
    // SAFETY: as above.
    unsafe {
        let separator = send!(class(c"NSMenuItem"), c"separatorItem"; Id);
        send!(menu, c"addItem:", separator => Id; ());
    }
}

fn class(name: &CStr) -> Id {
    // SAFETY: `name` is NUL-terminated.
    unsafe { objc_getClass(name.as_ptr()) }
}

fn string(text: &str) -> Id {
    let text = CString::new(text).unwrap_or_default();
    // SAFETY: NSString copies the NUL-terminated UTF-8 text.
    unsafe { send!(class(c"NSString"), c"stringWithUTF8String:", text.as_ptr() => *const c_char; Id) }
}

const fn rect(width: f64, height: f64) -> RectF {
    RectF { origin: Point { x: 0.0, y: 0.0 }, size: Point { x: width, y: height } }
}

/// A menu bar with About and the standard Hide, Close and Quit shortcuts.
unsafe fn main_menu(texts: &Texts) -> Id {
    // SAFETY: plain AppKit object construction on the main thread.
    unsafe {
        let bar = new_menu("");
        let application = new_menu(TITLE);
        add_item(application, &fill(texts.about, &[TITLE]), Some(c"showAbout:"), "");
        add_item(application, &fill(texts.on_github, &[TITLE]), Some(c"openWebsite:"), "");
        add_separator(application);
        add_item(application, &format!("{}…", texts.settings), Some(c"showSettings:"), ",");
        add_separator(application);
        add_item(application, &fill(texts.hide, &[TITLE]), Some(c"hide:"), "h");
        add_item(application, &fill(texts.quit, &[TITLE]), Some(c"terminate:"), "q");
        let edit = new_menu(texts.edit);
        add_item(edit, texts.copy, Some(c"copy:"), "c");
        add_item(edit, texts.paste, Some(c"paste:"), "v");
        add_item(edit, texts.find, Some(c"find:"), "f");
        add_item(edit, texts.commands, Some(c"commands:"), "k");
        let window = new_menu(texts.window);
        add_item(window, texts.small_window, Some(c"switchSize:"), "t");
        add_item(window, texts.minimize, Some(c"performMiniaturize:"), "m");
        add_item(window, texts.close, Some(c"performClose:"), "w");
        for (title, menu) in [(TITLE, application), (texts.edit, edit), (texts.window, window)] {
            let item = add_item(bar, title, None, "");
            send!(item, c"setSubmenu:", menu => Id; ());
        }
        bar
    }
}

/// Brings everything outside the window in line with the settings.
fn apply_settings() {
    let Some(objects) = OBJECTS.get() else { return };
    let state = app()
        .as_ref()
        .map(|app| (app.texts(), [false, true].map(|d| app.is_dark(d)), app.wants_notifications()));
    let Some((texts, dark, wants_notifications)) = state else { return };
    let title = app().as_ref().filter(|app| app.is_remote()).map(App::title);
    if wants_notifications {
        notifications::ask();
    }
    let appearance = match dark {
        [false, false] => string("NSAppearanceNameAqua"),
        [true, true] => string("NSAppearanceNameDarkAqua"),
        _ => null_mut(), // Follows the system.
    };
    // SAFETY: called on the main thread with live objects. A null appearance is
    // allowed and means the one of the system.
    unsafe {
        if let Some(title) = title {
            send!(objects.window, c"setTitle:", string(&title) => Id; ());
        }
        send!(shared_application(), c"setMainMenu:", main_menu(texts) => Id; ());
        let appearance = if appearance.is_null() {
            appearance
        } else {
            send!(class(c"NSAppearance"), c"appearanceNamed:", appearance => Id; Id)
        };
        send!(objects.window, c"setAppearance:", appearance => Id; ());
    }
    change_window();
    redraw_on_main(null_mut());
}

/// Titled, closable, miniaturizable, resizable, content below the title bar.
const FULL_STYLE: usize = 1 | 2 | 4 | 8 | 1 << 15;
/// The same without a way to change the size.
const SMALL_STYLE: usize = 1 | 2 | 1 << 15;

/// Each kind of full window has its own place, so they do not cover each other.
fn full_place(is_remote: bool) -> &'static str {
    if is_remote { "Remote" } else { "Main" }
}

/// Whether the window is the small one right now.
static SMALL: AtomicBool = AtomicBool::new(false);

/// Turns the window into the full or the small one, whichever the user wants.
fn change_window() {
    const FULL_SCREEN: usize = 1 << 14;
    const NORMAL: isize = 0;
    const FLOATING: isize = 3;
    /// On every desktop, also next to a program in full screen.
    const EVERYWHERE: usize = 1 | 1 << 8;
    let Some(objects) = OBJECTS.get() else { return };
    let state = app()
        .as_ref()
        .map(|app| (app.is_small(), app.small_size(), app.is_remote(), app.small_presentation().1));
    let Some((small, size, is_remote, opacity)) = state else { return };
    if small == SMALL.load(Ordering::Relaxed) {
        return;
    }
    let window = objects.window;
    // SAFETY: called on the main thread with live objects; the signatures match
    // the AppKit headers.
    unsafe {
        if send!(window, c"styleMask"; usize) & FULL_SCREEN != 0 {
            // The style cannot change now. `left_full_screen` continues.
            return send!(window, c"toggleFullScreen:", null_mut() => Id; ());
        }
        compact::forget_hover();
        SMALL.store(small, Ordering::Relaxed);
        send!(window, c"setAlphaValue:", if small { opacity } else { 1. } => f64; ());
        // From here on, changes must not be remembered as the old window's place.
        send!(window, c"setFrameAutosaveName:", string("") => Id; i8);
        let toolbar = if small { null_mut() } else { objects.toolbar };
        send!(window, c"setToolbar:", toolbar => Id; ());
        let (style, place) = if small {
            (SMALL_STYLE, compact::place(is_remote))
        } else {
            (FULL_STYLE, full_place(is_remote))
        };
        send!(window, c"setStyleMask:", style => usize; ());
        for button in 0..3 {
            let button = send!(window, c"standardWindowButton:", button => usize; Id);
            send!(button, c"setHidden:", i8::from(small) => i8; ());
        }
        send!(window, c"setLevel:", if small { FLOATING } else { NORMAL } => isize; ());
        let behavior = if small { EVERYWHERE } else { 0 };
        send!(window, c"setCollectionBehavior:", behavior => usize; ());
        let point = |(x, y): (f32, f32)| Point { x: f64::from(x), y: f64::from(y) };
        let minimum = point(if small { size } else { MIN_SIZE });
        send!(window, c"setContentMinSize:", minimum => Point; ());
        if small {
            // At launch use AppKit's last display. When switching from the full
            // window, use the display the user is working on.
            let legacy = send!(window, c"isVisible"; i8) == 0
                && send!(window, c"setFrameUsingName:", string(place) => Id; i8) != 0;
            send!(window, c"setContentSize:", minimum => Point; ());
            compact::restore(window, is_remote, legacy);
        } else {
            if send!(window, c"setFrameUsingName:", string(place) => Id; i8) == 0 {
                send!(window, c"setContentSize:", point(DEFAULT_SIZE) => Point; ());
                send!(window, c"center"; ());
            }
            send!(window, c"setFrameAutosaveName:", string(place) => Id; i8);
        }
        send!(window, c"makeFirstResponder:", objects.view => Id; i8);
    }
}

extern "C" fn left_full_screen(_: Id, _: Sel, _: Id) {
    change_window();
}

/// Registers the content view, which is also the delegate described above.
fn view_class() -> Id {
    // SAFETY: method implementations match their type encodings; called once.
    unsafe {
        let class = objc_allocateClassPair(class(c"NSView"), c"BytewatchView".as_ptr(), 0);
        let add = |name: &CStr, imp: *const c_void, types: &CStr| {
            class_addMethod(class, sel_registerName(name.as_ptr()), imp, types.as_ptr());
        };
        let yes = always_yes as *const c_void;
        add(c"isFlipped", yes, c"c@:");
        add(c"acceptsFirstResponder", yes, c"c@:");
        add(c"acceptsFirstMouse:", yes, c"c@:@");
        add(c"applicationShouldHandleReopen:hasVisibleWindows:", reopen as *const c_void, c"c@:@c");
        add(c"finishCompactMove:", compact::after_move as *const c_void, c"v@:@");
        add(c"applicationDidChangeScreenParameters:", compact::displays_changed as *const c_void, c"v@:@");
        add(c"windowWillClose:", window_closes as *const c_void, c"v@:@");
        add(c"applicationWillTerminate:", terminates as *const c_void, c"v@:@");
        add(c"menuNeedsUpdate:", fill_status_menu as *const c_void, c"v@:@");
        add(c"menuWillOpen:", status_menu_opens as *const c_void, c"v@:@");
        add(c"menuDidClose:", status_menu_closes as *const c_void, c"v@:@");
        add(c"panelIp:", panel_ip as *const c_void, c"v@:@");
        add(c"windowDidExitFullScreen:", left_full_screen as *const c_void, c"v@:@");
        add(c"openWindow:", open_window as *const c_void, c"v@:@");
        add(c"showFull:", show_full as *const c_void, c"v@:@");
        add(c"showSmall:", show_small as *const c_void, c"v@:@");
        add(c"switchSize:", switch_size as *const c_void, c"v@:@");
        add(c"showAbout:", show_about as *const c_void, c"v@:@");
        add(c"showSettings:", show_settings as *const c_void, c"v@:@");
        add(c"openWebsite:", open_website as *const c_void, c"v@:@");
        add(c"drawRect:", draw as *const c_void, c"v@:{CGRect={CGPoint=dd}{CGSize=dd}}");
        add(c"viewDidChangeEffectiveAppearance", appearance_changed as *const c_void, c"v@:");
        // The invisible title bar would keep the clicks on our first row to itself.
        add(c"mouseDownCanMoveWindow", always_no as *const c_void, c"c@:");
        add(c"mouseDown:", mouse_down as *const c_void, c"v@:@");
        add(c"mouseUp:", mouse_up as *const c_void, c"v@:@");
        add(c"rightMouseDown:", right_mouse_down as *const c_void, c"v@:@");
        add(c"mouseEntered:", mouse_moved as *const c_void, c"v@:@");
        add(c"mouseMoved:", mouse_moved as *const c_void, c"v@:@");
        add(c"mouseDragged:", mouse_moved as *const c_void, c"v@:@");
        add(c"mouseExited:", mouse_exited as *const c_void, c"v@:@");
        add(c"scrollWheel:", scroll as *const c_void, c"v@:@");
        add(c"magnifyWithEvent:", magnify as *const c_void, c"v@:@");
        add(c"copy:", copy as *const c_void, c"v@:@");
        add(c"paste:", paste as *const c_void, c"v@:@");
        add(c"find:", find as *const c_void, c"v@:@");
        add(c"commands:", commands as *const c_void, c"v@:@");
        add(c"keyDown:", key_down as *const c_void, c"v@:@");
        objc_registerClassPair(class);
        class
    }
}

extern "C" fn always_yes(_: Id, _: Sel) -> i8 {
    1
}

extern "C" fn always_no(_: Id, _: Sel) -> i8 {
    0
}

/// Runs on the main thread after each measurement.
extern "C" fn redraw_on_main(_: Id) {
    const SCALE: f32 = 2.0;
    let Some(objects) = OBJECTS.get() else { return };
    // A closed window is ordered out. open_window requests a fresh frame.
    // SAFETY: on the main thread with the retained NSWindow.
    if unsafe { send!(objects.window, c"isVisible"; i8) } != 0 {
        redraw(objects.view);
    }
    if objects.status_button.is_null() {
        return;
    }
    let Some(speeds) = app().as_mut().map(|app| app.status_image(SCALE)) else { return };
    // SAFETY: the button lives as long as the process and retains the image.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let image = ns_image(&speeds, speeds.width as f64 / f64::from(SCALE));
        // A template follows the color of the menu bar.
        send!(image, c"setTemplate:", 1 => i8; ());
        let tracking = STATUS_MENU_IS_OPEN.load(Ordering::Relaxed);
        let current = send!(objects.status_button, c"image"; Id);
        // A newly visible quota badge also moves the anchor of the open menu.
        if !tracking
            || current.is_null()
            || send!(current, c"size"; Point).x == send!(image, c"size"; Point).x
        {
            send!(objects.status_button, c"setImage:", image => Id; ());
        }
        if tracking {
            refresh_status_menu(objects);
        }
        objc_autoreleasePoolPop(pool);
    }
}

extern "C" fn open_window(_: Id, _: Sel, _: Id) {
    let Some(objects) = OBJECTS.get() else { return };
    change_window();
    let ns_app = shared_application();
    // SAFETY: called on the main thread with live objects.
    unsafe {
        send!(ns_app, c"setActivationPolicy:", REGULAR => isize; i8);
        send!(objects.window, c"makeKeyAndOrderFront:", null_mut() => Id; ());
        send!(ns_app, c"activateIgnoringOtherApps:", 1 => i8; ());
    }
    redraw(objects.view);
}

extern "C" fn window_closes(_: Id, _: Sel, _: Id) {
    if let Some(objects) = OBJECTS.get() {
        compact::collapse(objects.window);
    }
    if let Some(app) = app().as_mut() {
        app.stop_monitors();
        app.release_window_frame();
    }
    let stays = app().as_ref().is_some_and(App::keeps_running);
    // SAFETY: called on the main thread.
    unsafe {
        if stays {
            send!(shared_application(), c"setActivationPolicy:", ACCESSORY => isize; i8);
        } else {
            send!(shared_application(), c"terminate:", null_mut() => Id; ());
        }
    }
}

extern "C" fn terminates(_: Id, _: Sel, _: Id) {
    if let Some(app) = app().as_mut() {
        app.close();
    }
}

extern "C" fn reopen(view: Id, selector: Sel, sender: Id, _: i8) -> i8 {
    open_window(view, selector, sender);
    0
}

extern "C" fn show_full(view: Id, selector: Sel, sender: Id) {
    if let Some(app) = app().as_mut() {
        app.show_panel_details();
    }
    open_window(view, selector, sender);
}

extern "C" fn show_small(view: Id, selector: Sel, sender: Id) {
    if let Some(app) = app().as_mut() {
        app.show_small(true);
    }
    open_window(view, selector, sender);
}

extern "C" fn switch_size(view: Id, _: Sel, _: Id) {
    dispatch(view, Event::Key(Key::Small));
}

extern "C" fn show_about(view: Id, selector: Sel, sender: Id) {
    if let Some(app) = app().as_mut() {
        app.show_about();
    }
    open_window(view, selector, sender);
}

extern "C" fn show_settings(view: Id, selector: Sel, sender: Id) {
    let response = app().as_mut().map(App::show_native_settings);
    if response == Some(Response::SettingsChanged) {
        apply_settings();
    }
    open_window(view, selector, sender);
}

extern "C" fn open_website(_: Id, _: Sel, _: Id) {
    open_address(WEBSITE);
}

fn open_address(address: &str) {
    // SAFETY: called on the main thread; both of our addresses are valid.
    unsafe {
        let url = send!(class(c"NSURL"), c"URLWithString:", string(address) => Id; Id);
        let workspace = send!(class(c"NSWorkspace"), c"sharedWorkspace"; Id);
        send!(workspace, c"openURL:", url => Id; i8);
    }
}

/// Shows a file in the app that the user reads such files with.
fn open_file(path: &str) {
    // SAFETY: called on the main thread; every path makes a valid address.
    unsafe {
        let url = send!(class(c"NSURL"), c"fileURLWithPath:", string(path) => Id; Id);
        let workspace = send!(class(c"NSWorkspace"), c"sharedWorkspace"; Id);
        send!(workspace, c"openURL:", url => Id; i8);
    }
}

/// Shows a program in Finder. Inside of an app, that is the app, because Finder does not
/// open apps like folders.
fn show_in_folder(path: &str) {
    let path = path.find(".app/").map_or(path, |end| &path[..end + ".app".len()]);
    // SAFETY: called on the main thread; Finder ignores files that do not exist.
    unsafe {
        let workspace = send!(class(c"NSWorkspace"), c"sharedWorkspace"; Id);
        send!(workspace, c"selectFile:inFileViewerRootedAtPath:", string(path) => Id, string("") => Id; i8);
    }
}

fn history_path(filename: &str) -> std::io::Result<Option<PathBuf>> {
    use std::ffi::OsStr;
    use std::io::Error;
    use std::os::unix::ffi::OsStrExt;

    // SAFETY: main thread with no app lock held during the nested event loop.
    // The selected file URL owns the path, copied before the pool drains.
    unsafe {
        let panel = send!(class(c"NSSavePanel"), c"savePanel"; Id);
        if panel.is_null() {
            return Err(Error::other("save panel unavailable"));
        }
        send!(panel, c"setNameFieldStringValue:", string(filename) => Id; ());
        send!(panel, c"setCanCreateDirectories:", 1 => i8; ());
        match send!(panel, c"runModal"; isize) {
            0 => return Ok(None),
            1 => {}
            _ => return Err(Error::other("save panel failed")),
        }
        let url = send!(panel, c"URL"; Id);
        let path = send!(url, c"fileSystemRepresentation"; *const c_char);
        if path.is_null() {
            return Err(Error::other("invalid file URL"));
        }
        Ok(Some(OsStr::from_bytes(CStr::from_ptr(path).to_bytes()).into()))
    }
}

const PLAIN_TEXT: &str = "public.utf8-plain-text";

fn clipboard() -> Id {
    // SAFETY: returns the pasteboard singleton.
    unsafe { send!(class(c"NSPasteboard"), c"generalPasteboard"; Id) }
}

fn copy_text(pasteboard: Id, text: &str) -> bool {
    // SAFETY: called on the main thread; the pasteboard copies the text.
    unsafe {
        send!(pasteboard, c"clearContents"; isize);
        send!(pasteboard, c"setString:forType:", string(text) => Id, string(PLAIN_TEXT) => Id; i8) != 0
    }
}

static STATUS_MENU_IS_OPEN: AtomicBool = AtomicBool::new(false);
/// Which rows were inserted before the permanent menu actions.
#[derive(Default, Clone)]
struct Listed {
    apps: Vec<String>,
    panel_height: Option<usize>,
    heading: bool,
    limit: bool,
    copies: [Option<std::net::IpAddr>; 2],
}

static LISTED: Mutex<Option<Listed>> = Mutex::new(None);

extern "C" fn status_menu_opens(_: Id, _: Sel, _: Id) {
    STATUS_MENU_IS_OPEN.store(true, Ordering::Relaxed);
}

extern "C" fn status_menu_closes(_: Id, _: Sel, _: Id) {
    STATUS_MENU_IS_OPEN.store(false, Ordering::Relaxed);
}

extern "C" fn panel_ip(view: Id, selector: Sel, sender: Id) {
    // SAFETY: only the status menu items below send this action.
    let index = unsafe { send!(sender, c"tag"; isize) }.cast_unsigned();
    let shown = LISTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|listed| listed.copies.get(index).copied().flatten());
    let cached = app().as_ref().and_then(|app| app.panel_ip(index));
    if let Some((ip, _)) = cached
        && Some(ip) == shown
        && copy_text(clipboard(), &ip.to_string())
    {
        return;
    }
    // Missing or expired result: offer the explicit check, without starting it.
    if let Some(app) = app().as_mut() {
        app.show_panel_ip();
    }
    open_window(view, selector, sender);
}

fn update_panel(item: Id, panel: &Panel) {
    let size = Point { x: panel.image.width as f64 / 2., y: panel.image.height as f64 / 2. };
    // SAFETY: the menu item retains its image view and the view retains its image.
    // `item` is the first item of this menu, only updated on the main thread.
    unsafe {
        let mut view = send!(item, c"view"; Id);
        if view.is_null() {
            let frame = RectF { origin: Point::default(), size };
            let allocated = send!(class(c"NSImageView"), c"alloc"; Id);
            view = send!(allocated, c"initWithFrame:", frame => RectF; Id);
            // Keep the image centered if a localized command makes the menu wider.
            send!(view, c"setAutoresizingMask:", 2 => usize; ()); // NSViewWidthSizable
            send!(view, c"setImageAlignment:", 0 => usize; ()); // NSImageAlignCenter
            send!(view, c"setImageScaling:", 2 => usize; ()); // NSImageScaleNone
            send!(item, c"setView:", view => Id; ());
            send!(view, c"release"; ());
        }
        send!(view, c"setImage:", ns_image(&panel.image, size.x) => Id; ());
        send!(view, c"setAccessibilityLabel:", string(&panel.label) => Id; ());
    }
}

/// During tracking, change only the contents of existing rows. AppKit can
/// call menuNeedsUpdate: repeatedly before a click has been delivered.
fn refresh_status_menu(objects: &Objects) {
    let Some(kept) = LISTED.lock().unwrap_or_else(PoisonError::into_inner).clone() else { return };
    let dark = is_dark(objects.view);
    let Some(lines) = app().as_mut().map(|a| a.status_menu(Some(&kept.apps), dark)) else { return };
    if lines.panel.as_ref().map(|p| p.image.height) != kept.panel_height
        || lines.heading.is_some() != kept.heading
        || lines.limit.is_some() != kept.limit
        || lines.apps.len() != kept.apps.len()
    {
        return; // Defer structural changes to the next opening.
    }
    // SAFETY: only fill_status_menu creates the rows, in this order. It
    // never mutates the structure during tracking.
    unsafe {
        let at = |index: isize| send!(objects.status_menu, c"itemAtIndex:", index => isize; Id);
        let mut index = 0;
        if let Some(panel) = &lines.panel {
            update_panel(at(index), panel);
            index += 1;
        }
        if let Some(heading) = &lines.heading {
            if lines.apps.is_empty() {
                send!(at(index), c"setTitle:", string(heading) => Id; ());
            }
            index += 1;
            for (_, title) in &lines.apps {
                send!(at(index), c"setTitle:", string(title) => Id; ());
                index += 1;
            }
            index += 1; // separator
        }
        if let Some(limit) = &lines.limit {
            send!(at(index), c"setTitle:", string(limit) => Id; ());
        }
    }
}

/// Take one snapshot per opening, including the empty state and IP shortcuts.
extern "C" fn fill_status_menu(view: Id, _: Sel, menu: Id) {
    if STATUS_MENU_IS_OPEN.load(Ordering::Relaxed) {
        return;
    }
    let dark = is_dark(view);
    let Some((lines, copies)) = app().as_mut().map(|a| {
        let lines = a.status_menu(None, dark);
        let copies: [_; 2] = std::array::from_fn(|i| a.panel_ip(i));
        (lines, copies)
    }) else {
        return;
    };
    let listed = Listed {
        apps: lines.apps.iter().map(|(name, _)| name.clone()).collect(),
        panel_height: lines.panel.as_ref().map(|p| p.image.height),
        heading: lines.heading.is_some(),
        limit: lines.limit.is_some(),
        copies: copies.each_ref().map(|entry| entry.as_ref().map(|(address, _)| *address)),
    };
    *LISTED.lock().unwrap_or_else(PoisonError::into_inner) = Some(listed);
    let texts = lines.texts;
    // SAFETY: `menu` is the live menu that is about to open.
    unsafe {
        send!(menu, c"removeAllItems"; ());
        send!(menu, c"setMinimumWidth:", f64::from(MENU_WIDTH) => f64; ());
    }
    if let Some(panel) = &lines.panel {
        update_panel(add_item(menu, texts.quick_panel, None, ""), panel);
    }
    let open = Some(c"showFull:");
    let settings = Some(c"showSettings:");
    let mut items = Vec::new();
    if let Some(heading) = lines.heading {
        add_item(menu, &heading, None, "");
        items.extend(lines.apps.iter().map(|(_, title)| add_item(menu, title, open, "")));
        add_separator(menu);
    }
    if let Some(limit) = lines.limit {
        items.push(add_item(menu, &limit, settings, ""));
        add_separator(menu);
    }
    if lines.ip {
        let mut add_ip = |title: &str, index: isize| {
            let item = add_item(menu, title, Some(c"panelIp:"), "");
            // SAFETY: `item` is a live NSMenuItem. Only the family index is stored.
            unsafe { send!(item, c"setTag:", index => isize; ()) };
            items.push(item);
        };
        for (index, cached) in copies.into_iter().enumerate() {
            if let Some((_, title)) = cached {
                add_ip(&title, index.cast_signed());
            }
        }
        add_ip(&format!("{}…", texts.my_ip), 2);
    }
    items.push(add_item(menu, texts.panel_details, open, ""));
    items.push(add_item(menu, texts.small_window, Some(c"showSmall:"), ""));
    items.push(add_item(menu, &format!("{}…", texts.settings), settings, ","));
    items.push(add_item(menu, &fill(texts.about, &[TITLE]), Some(c"showAbout:"), ""));
    items.push(add_item(menu, &fill(texts.on_github, &[TITLE]), Some(c"openWebsite:"), ""));
    add_separator(menu);
    add_item(menu, &fill(texts.quit, &[TITLE]), Some(c"terminate:"), "q");
    for item in items {
        // SAFETY: `item` was just created and `view` implements its action.
        unsafe { send!(item, c"setTarget:", view => Id; ()) };
    }
}

extern "C" fn appearance_changed(view: Id, _: Sel) {
    redraw(view);
}

fn redraw(view: Id) {
    // SAFETY: `view` is our live NSView and this runs on the main thread.
    unsafe { send!(view, c"setNeedsDisplay:", 1 => i8; ()) };
}

fn dispatch(view: Id, event: Event) {
    let response = app().as_mut().map_or(Response::Nothing, |app| app.handle(event));
    match response {
        Response::Nothing => {}
        Response::MoveWindow => {
            redraw(view);
            move_window();
        }
        Response::ResizeSmall => {
            let Some(objects) = OBJECTS.get() else { return };
            if matches!(event, Event::Click(..)) {
                // On the grip, keep the window still until the first real drag.
                return redraw(view);
            }
            compact::forget_hover();
            let Some((width, height)) = app().as_ref().map(App::small_size) else { return };
            let window = objects.window;
            // SAFETY: main thread, live NSWindow. Its full-size content view
            // fills the frame. AppKit uses a bottom-left origin.
            unsafe {
                let mut frame = rect_of(window, c"frame");
                let size = Point { x: width.into(), y: height.into() };
                frame.origin.y += frame.size.y - size.y;
                frame.size = size;
                send!(window, c"setContentMinSize:", size => Point; ());
                send!(window, c"setFrame:display:", frame => RectF, 1 => i8; ());
            }
            redraw(view);
        }
        Response::OpenWebsite => open_address(WEBSITE),
        Response::OpenDownload => open_address(DOWNLOAD),
        Response::SaveHistory(filename, id) => {
            let path = history_path(filename);
            if let Some(app) = app().as_mut() {
                app.history_destination(id, path);
            }
            redraw(view);
        }
        Response::Copy | Response::ShowInFolder => {
            let subject = app().as_ref().map_or_default(|app| app.subject().to_owned());
            if response == Response::Copy {
                let success = copy_text(clipboard(), &subject);
                if let Some(app) = app().as_mut() {
                    app.copy_finished(success);
                }
            } else {
                show_in_folder(&subject)
            }
            redraw(view);
        }
        Response::OpenSteps => {
            let steps = app().as_ref().and_then(App::steps);
            if let Some(steps) = steps.as_ref().and_then(|steps| steps.to_str()) {
                open_file(steps);
            }
            redraw(view);
        }
        Response::Redraw | Response::RequestAccess => redraw(view),
        Response::SettingsChanged => apply_settings(),
    }
}

/// Lets the pointer that was just pressed drag the window.
fn move_window() {
    const LEFT_PRESSED: usize = 1;
    let Some(objects) = OBJECTS.get() else { return };
    // SAFETY: called on the main thread with live objects.
    unsafe {
        let event = send!(shared_application(), c"currentEvent"; Id);
        if event.is_null() || send!(event, c"type"; usize) != LEFT_PRESSED {
            return;
        }
        if send!(event, c"clickCount"; isize) == 2 && !SMALL.load(Ordering::Relaxed) {
            return double_click(objects.window);
        }
        let small = SMALL.load(Ordering::Relaxed);
        if small {
            compact::collapse(objects.window);
        }
        send!(objects.window, c"performWindowDragWithEvent:", event => Id; ());
        if small {
            compact::after_move(objects.view, null(), null_mut());
        }
    }
}

/// What the user chose in the system settings for a double click on a title bar.
fn double_click(window: Id) {
    // SAFETY: called on the main thread; a missing preference is null, and
    // every message to null returns zero.
    unsafe {
        let preferences = send!(class(c"NSUserDefaults"), c"standardUserDefaults"; Id);
        let choice = send!(preferences, c"stringForKey:", string("AppleActionOnDoubleClick") => Id; Id);
        let is = |name: &str| send!(choice, c"isEqualToString:", string(name) => Id; i8) != 0;
        if is("Minimize") {
            send!(window, c"performMiniaturize:", null_mut() => Id; ());
        } else if !is("None") {
            send!(window, c"performZoom:", null_mut() => Id; ());
        }
    }
}

/// Pointer position in view coordinates (origin at the top left).
fn position(view: Id, event: Id) -> (f32, f32) {
    // SAFETY: AppKit passes a valid NSEvent to event handlers.
    let point = unsafe {
        let in_window = send!(event, c"locationInWindow"; Point);
        send!(view, c"convertPoint:fromView:", in_window => Point, null_mut() => Id; Point)
    };
    (point.x as f32, point.y as f32)
}

extern "C" fn mouse_down(view: Id, selector: Sel, event: Id) {
    // SAFETY: AppKit passes a valid NSEvent to event handlers.
    if unsafe { send!(event, c"modifierFlags"; usize) } & CONTROL != 0 {
        return right_mouse_down(view, selector, event);
    }
    let (x, y) = position(view, event);
    dispatch(view, Event::Click(x, y));
    let resizing = app().as_ref().is_some_and(App::resizing_small);
    if !resizing && let Some(objects) = OBJECTS.get() {
        compact::collapse(objects.window);
    }
}

extern "C" fn mouse_up(view: Id, _: Sel, event: Id) {
    let resizing = app().as_ref().is_some_and(App::resizing_small);
    dispatch(view, Event::Release(position(view, event).0));
    if resizing && let Some(objects) = OBJECTS.get() {
        compact::settle(objects.window);
    }
}

extern "C" fn right_mouse_down(view: Id, _: Sel, event: Id) {
    let (x, y) = position(view, event);
    dispatch(view, Event::RightClick(x, y));
}

extern "C" fn mouse_moved(view: Id, _: Sel, event: Id) {
    let (_, y) = position(view, event);
    if let Some(objects) = OBJECTS.get() {
        compact::hover(objects.window, y);
    }
    // Expansion at the bottom edge can shift the view's top.
    let (x, y) = position(view, event);
    dispatch(view, Event::PointerMoved(x, y));
}

extern "C" fn mouse_exited(view: Id, _: Sel, _: Id) {
    let resizing = app().as_ref().is_some_and(App::resizing_small);
    if !resizing && let Some(objects) = OBJECTS.get() {
        compact::collapse(objects.window);
    }
    dispatch(view, Event::PointerLeft);
}

extern "C" fn magnify(view: Id, _: Sel, event: Id) {
    let (x, y) = position(view, event);
    // SAFETY: AppKit sends a magnification NSEvent to this selector.
    let delta = unsafe { send!(event, c"magnification"; f64) };
    if app().as_mut().is_some_and(|app| app.magnify_map(x, y, 1. + delta as f32)) {
        redraw(view);
    }
}

extern "C" fn scroll(view: Id, _: Sel, event: Id) {
    // SAFETY: AppKit passes a valid NSEvent to event handlers.
    let (delta, precise) = unsafe {
        (send!(event, c"scrollingDeltaY"; f64), send!(event, c"hasPreciseScrollingDeltas"; i8) != 0)
    };
    // Mouse wheels report lines, trackpads report points.
    let points = if precise { delta } else { delta * 28.0 };
    let (x, y) = position(view, event);
    if let Some(app) = app().as_mut() {
        app.scroll_position(x, y);
    }
    dispatch(view, Event::Scroll(-points as f32));
}

const CONTROL: usize = 1 << 18;
const COMMAND: usize = 1 << 20;

extern "C" fn key_down(view: Id, _: Sel, event: Id) {
    // SAFETY: AppKit passes a valid NSEvent to event handlers.
    let (code, modifiers, text) = unsafe {
        let text = send!(event, c"characters"; Id);
        (send!(event, c"keyCode"; u16), send!(event, c"modifierFlags"; usize), text)
    };
    let key = match code {
        40 if modifiers & COMMAND != 0 => Key::Commands,
        36 | 76 if modifiers & CONTROL != 0 => Key::Menu,
        36 | 76 => Key::Enter,
        48 => Key::Tab,
        49 => Key::Space,
        51 => Key::Backspace,
        53 => Key::Escape,
        123 => Key::Left,
        124 => Key::Right,
        125 => Key::Down,
        126 => Key::Up,
        _ if modifiers & (CONTROL | COMMAND) == 0 => return type_text(view, text),
        _ => return,
    };
    dispatch(view, Event::Key(key));
}

/// Passes an NSString on as typed text.
fn type_text(view: Id, text: Id) {
    // SAFETY: a null object answers with a null pointer; the text is copied.
    let text = unsafe {
        let bytes = send!(text, c"UTF8String"; *const c_char);
        if bytes.is_null() {
            return;
        }
        CStr::from_ptr(bytes).display().to_string()
    };
    // AppKit gives keys without a character, such as F1, a code in this range.
    for c in text.trim().chars().filter(|c| !('\u{f700}'..='\u{f8ff}').contains(c)) {
        dispatch(view, Event::Text(c));
    }
}

extern "C" fn paste(view: Id, _: Sel, _: Id) {
    type_text(view, text_in(clipboard()));
}

/// An NSString, or null when something else was copied.
fn text_in(pasteboard: Id) -> Id {
    // SAFETY: called on the main thread; the type is a live NSString.
    unsafe { send!(pasteboard, c"stringForType:", string(PLAIN_TEXT) => Id; Id) }
}

extern "C" fn copy(view: Id, _: Sel, _: Id) {
    dispatch(view, Event::Key(Key::Copy));
}

extern "C" fn commands(view: Id, _: Sel, _: Id) {
    dispatch(view, Event::Key(Key::Commands));
}

extern "C" fn find(view: Id, _: Sel, _: Id) {
    dispatch(view, Event::Key(Key::Find));
}

/// Asks an object for a rectangle. A null object has an empty one.
unsafe fn rect_of(object: Id, selector: &CStr) -> RectF {
    if object.is_null() {
        return RectF::default();
    }
    // SAFETY: the caller names a method that returns a CGRect. Intel Macs return
    // structs of this size through a hidden pointer, which needs the `_stret`
    // entry point.
    unsafe {
        cfg_select! {
            target_arch = "x86_64" => {
                let function: unsafe extern "C" fn(*mut RectF, Id, Sel) =
                    std::mem::transmute(objc_msgSend_stret as unsafe extern "C" fn());
                let mut out = RectF::default();
                function(&mut out, object, sel_registerName(selector.as_ptr()));
                out
            }
            _ => {
                let function: unsafe extern "C" fn(Id, Sel) -> RectF =
                    std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
                function(object, sel_registerName(selector.as_ptr()))
            }
        }
    }
}

fn is_dark(view: Id) -> bool {
    // SAFETY: the appearance name is an NSString such as "NSAppearanceNameDarkAqua".
    unsafe {
        let appearance = send!(view, c"effectiveAppearance"; Id);
        let name = send!(appearance, c"name"; Id);
        !name.is_null() && send!(name, c"containsString:", string("Dark") => Id; i8) != 0
    }
}

extern "C" fn draw(view: Id, _: Sel, _: RectF) {
    // SAFETY: `bounds` returns a CGRect.
    let area = unsafe { rect_of(view, c"bounds") };
    // SAFETY: inside drawRect: the view has a window and a current context.
    let (scale, context) = unsafe {
        let window = send!(view, c"window"; Id);
        let current = send!(class(c"NSGraphicsContext"), c"currentContext"; Id);
        (send!(window, c"backingScaleFactor"; f64), send!(current, c"CGContext"; Id))
    };
    let width = (area.size.x * scale).round() as usize;
    let height = (area.size.y * scale).round() as usize;
    if width == 0 || height == 0 || context.is_null() {
        return;
    }
    let dark = is_dark(view);
    let mut app = app();
    let Some(app) = app.as_mut() else { return };
    let pixels = app.render(width, height, scale as f32, dark);

    // Little-endian 32-bit pixels whose top byte is unused.
    const PIXEL_FORMAT: u32 = 2 << 12 | 6;
    // SAFETY: `pixels` outlives the image, which is drawn and released here.
    unsafe {
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let provider =
            CGDataProviderCreateWithData(null_mut(), pixels.as_ptr().cast(), size_of_val(pixels), null());
        let image =
            CGImageCreate(width, height, 8, 32, width * 4, space, PIXEL_FORMAT, provider, null(), false, 0);
        // The view is flipped, images are not.
        CGContextTranslateCTM(context, 0.0, area.size.y);
        CGContextScaleCTM(context, 1.0, -1.0);
        CGContextDrawImage(context, area, image);
        CGImageRelease(image);
        CGDataProviderRelease(provider);
        CGColorSpaceRelease(space);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_text_can_be_pasted() {
        // SAFETY: a pasteboard of our own, so the one of the user stays as it is.
        let text = unsafe {
            let pasteboard = send!(class(c"NSPasteboard"), c"pasteboardWithUniqueName"; Id);
            assert!(copy_text(pasteboard, "old"));
            assert!(copy_text(pasteboard, "/Applications/Müzik.app"));
            let text = CStr::from_ptr(send!(text_in(pasteboard), c"UTF8String"; *const c_char));
            let text = text.display().to_string();
            send!(pasteboard, c"releaseGlobally"; ());
            text
        };
        assert_eq!(text, "/Applications/Müzik.app");
    }
}
