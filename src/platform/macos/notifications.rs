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
            CStr::from_ptr(send!(text, c"UTF8String"; *const c_char)).to_string_lossy().into_owned()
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

/// Can be called from any thread.
pub fn show(message: &str) {
    let Some(center) = center() else { return };
    // SAFETY: object construction with matching signatures; the center retains
    // the request, which retains its content.
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let content = send!(send!(class(c"UNMutableNotificationContent"), c"new"; Id), c"autorelease"; Id);
        send!(content, c"setTitle:", string(TITLE) => Id; ());
        send!(content, c"setBody:", string(message) => Id; ());
        let request = send!(class(c"UNNotificationRequest"), c"requestWithIdentifier:content:trigger:",
            string(message) => Id, content => Id, null_mut() => Id; Id);
        send!(center, c"addNotificationRequest:withCompletionHandler:",
            request => Id, (&raw const ADDED).cast() => *const c_void; ());
        objc_autoreleasePoolPop(pool);
    }
}
