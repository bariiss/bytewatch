//! Messages in the Notification Center.
//!
//! The system only accepts them from an application bundle, and only after the
//! user agreed. We ask when the first alert is turned on, not before.

use super::{Id, Sel, class, main_bundle, objc_autoreleasePoolPop, objc_autoreleasePoolPush, objc_msgSend};
use super::{sel_registerName, send, string};
use crate::ui::TITLE;
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};

#[link(name = "UserNotifications", kind = "framework")]
unsafe extern "C" {}

unsafe extern "C" {
    static _NSConcreteGlobalBlock: c_void;
}

/// Set when the user or the system said no.
static OFF: AtomicBool = AtomicBool::new(false);

/// A C function in the shape of an Objective-C block without captured values.
#[repr(C)]
struct Block<F> {
    class: *const c_void,
    flags: c_int,
    reserved: c_int,
    function: F,
    description: &'static BlockDescription,
}

#[repr(C)]
struct BlockDescription {
    reserved: usize,
    size: usize,
}

// SAFETY: the values never change, and the function can run on any thread.
unsafe impl<F> Sync for Block<F> {}

const IS_GLOBAL: c_int = 1 << 28;

type Answer = unsafe extern "C" fn(*const c_void, i8, Id);
type Done = unsafe extern "C" fn(*const c_void, Id);

static ANSWERED: Block<Answer> = Block {
    class: &raw const _NSConcreteGlobalBlock,
    flags: IS_GLOBAL,
    reserved: 0,
    function: answered,
    description: &BlockDescription { reserved: 0, size: size_of::<Block<Answer>>() },
};

static ADDED: Block<Done> = Block {
    class: &raw const _NSConcreteGlobalBlock,
    flags: IS_GLOBAL,
    reserved: 0,
    function: added,
    description: &BlockDescription { reserved: 0, size: size_of::<Block<Done>>() },
};

unsafe extern "C" fn answered(_: *const c_void, granted: i8, _: Id) {
    OFF.store(granted == 0, Ordering::Relaxed);
}

unsafe extern "C" fn added(_: *const c_void, error: Id) {
    if !error.is_null() {
        // SAFETY: the system passes a valid NSError, whose text is copied.
        let reason = unsafe {
            let text = send!(error, c"localizedDescription"; Id);
            CStr::from_ptr(send!(text, c"UTF8String"; *const c_char)).display().to_string()
        };
        eprintln!("bytewatch: cannot show a notification: {reason}");
    }
}

/// `None` without a bundle, where asking for it would end the program.
fn center() -> Option<Id> {
    // SAFETY: plain queries of singletons.
    let center = unsafe {
        if send!(main_bundle(), c"bundleIdentifier"; Id).is_null() {
            return None;
        }
        send!(class(c"UNUserNotificationCenter"), c"currentNotificationCenter"; Id)
    };
    (!center.is_null()).then_some(center)
}

pub fn are_off() -> bool {
    OFF.load(Ordering::Relaxed) || center().is_none()
}

/// Asks the user once. Later calls only find out what the answer was.
pub fn ask() {
    const ALERT: usize = 1 << 2;
    let Some(center) = center() else { return };
    // SAFETY: the block is a global constant of the expected signature.
    unsafe {
        send!(center, c"requestAuthorizationWithOptions:completionHandler:",
            ALERT => usize, (&raw const ANSWERED).cast() => *const c_void; ());
    }
}

// The delegate is the window's long-lived content view. Do not ask for
// permission here; the user may only be opening a previous notification.
pub(super) fn listen(view: Id) {
    if let Some(center) = center() {
        // SAFETY: the window owns view on the main thread.
        unsafe { send!(center, c"setDelegate:", view => Id; ()) };
    }
}

fn session() -> &'static str {
    static KEY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    KEY.get_or_init(|| {
        let nanos =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        format!("bytewatch-{}-{nanos}-", std::process::id())
    })
}

unsafe extern "C" {
    fn dispatch_async(queue: *const c_void, block: Id);
}

extern "C" fn open_on_main(context: Id) {
    // SAFETY: clicked transfers one boxed Option<u64> to this dispatch.
    let id = unsafe { *Box::from_raw(context.cast::<Option<u64>>()) };
    if super::app().as_mut().is_some_and(|a| a.open_notification(id) != crate::ui::Response::Nothing) {
        super::open_window(null_mut(), std::ptr::null(), null_mut());
    }
}

pub(super) extern "C" fn clicked(_: Id, _: Sel, _: Id, response: Id, done: Id) {
    // SAFETY: UNNotificationResponse owns the notification through this
    // callback. Copy only the ID. Dispatch retains the void completion block.
    unsafe {
        let note = send!(response, c"notification"; Id);
        let request = send!(note, c"request"; Id);
        let identifier = send!(request, c"identifier"; Id);
        let ptr = send!(identifier, c"UTF8String"; *const c_char);
        let id: Option<u64> = if ptr.is_null() {
            None
        } else {
            CStr::from_ptr(ptr)
                .to_str()
                .ok()
                .and_then(|s| s.strip_prefix(session()))
                .and_then(|s| s.parse().ok())
                .filter(|&v| v != 0)
        };
        super::dispatch_async_f(
            &raw const super::_dispatch_main_q,
            Box::into_raw(Box::new(id)).cast(),
            open_on_main,
        );
        dispatch_async(&raw const super::_dispatch_main_q, done);
    }
}

/// Can be called from any thread.
pub fn show(message: &str, event: Option<u64>) {
    let Some(center) = center() else { return };
    // SAFETY: object construction with matching signatures; the center retains
    // the request, which retains its content.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let content = send!(send!(class(c"UNMutableNotificationContent"), c"new"; Id), c"autorelease"; Id);
        send!(content, c"setTitle:", string(TITLE) => Id; ());
        send!(content, c"setBody:", string(message) => Id; ());
        let request = send!(class(c"UNNotificationRequest"), c"requestWithIdentifier:content:trigger:",
            string(&format!("{}{}",session(), event.unwrap_or_default())) => Id, content => Id, null_mut() => Id; Id);
        send!(center, c"addNotificationRequest:withCompletionHandler:",
            request => Id, (&raw const ADDED).cast() => *const c_void; ());
        objc_autoreleasePoolPop(pool);
    }
}
