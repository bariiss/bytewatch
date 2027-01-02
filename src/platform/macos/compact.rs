//! Compact window positions are relative to each display's visible top left.
//! Hover changes only the native frame. Neither the saved rows nor the saved
//! position should ever reflect a temporary expansion.

pub(super) mod edge;

use super::*;
use std::cell::Cell;

unsafe extern "C" {
    fn CGDisplayCreateUUIDFromDisplayID(display: u32) -> Id;
    fn CFUUIDCreateString(allocator: Id, uuid: Id) -> Id;
}

thread_local! {
    static PICKER_BASE: Cell<Option<RectF>> = const { Cell::new(None) };
    static RESTING: Cell<Option<RectF>> = const { Cell::new(None) };
}

const DISTANCE: f64 = 12.;

/// Snap only after the user lets go. Keep the top reachable even when the
/// screen is too short for the selected number of rows.
fn fit(mut frame: RectF, screen: RectF, snap: bool) -> RectF {
    let align = |value: f64, start: f64, end: f64| {
        // On a close-fitting display both edges can be in range. Keep a
        // window flush with the edge the user actually placed it against.
        if snap && value - start <= DISTANCE && value - start <= end - value {
            start
        } else if snap && end - value <= DISTANCE {
            end
        } else {
            value.clamp(start, end)
        }
    };
    let right = screen.origin.x + (screen.size.x - frame.size.x).max(0.);
    let top = screen.origin.y + screen.size.y - frame.size.y;
    frame.origin.x = align(frame.origin.x, screen.origin.x, right);
    frame.origin.y = align(frame.origin.y, screen.origin.y.min(top), top);
    frame
}

/// A rates-only window can be flush with the Dock. Expanding the picker
/// temporarily moves it up. Closing restores the original top unless the
/// user repositioned the window or dragged the grip in the meantime.
fn picker_frame(current: RectF, size: Point, bounds: RectF, opening: bool) -> RectF {
    let mut frame = current;
    if opening {
        PICKER_BASE.set(Some(current));
    } else if let Some(old) = PICKER_BASE.take() {
        frame = old;
    }
    frame.origin.y += frame.size.y - size.y;
    frame.size = size;
    fit(frame, bounds, false)
}

pub(super) fn resize(window: Id, mut frame: RectF, size: Point, dragging: bool, opening: bool) -> RectF {
    if !dragging && let Some((_, bounds)) = display(window) {
        return picker_frame(frame, size, bounds, opening);
    }
    PICKER_BASE.set(None);
    frame.origin.y += frame.size.y - size.y;
    frame.size = size;
    frame
}

fn key(screen: Id, remote: bool) -> Option<Id> {
    // SAFETY: NSScreen's device description holds an NSNumber display ID.
    // CFUUIDCreateString returns a toll-free bridged NSString.
    unsafe {
        let info = send!(screen, c"deviceDescription"; Id);
        let number = send!(info, c"objectForKey:", string("NSScreenNumber") => Id; Id);
        if number.is_null() {
            return None;
        }
        let uuid = CGDisplayCreateUUIDFromDisplayID(send!(number, c"unsignedIntValue"; u32));
        if uuid.is_null() {
            return None;
        }
        let name = CFUUIDCreateString(null_mut(), uuid);
        CFRelease(uuid);
        if name.is_null() {
            return None;
        }
        let name = DropGuard::new(name, |name| CFRelease(name));
        let prefix = string(if remote { "RemoteSmall." } else { "Small." });
        Some(send!(prefix, c"stringByAppendingString:", *name => Id; Id))
    }
}

fn offset(frame: RectF, screen: RectF) -> Point {
    Point {
        x: frame.origin.x - screen.origin.x,
        y: screen.origin.y + screen.size.y - frame.origin.y - frame.size.y,
    }
}

fn placed(size: Point, screen: RectF, saved: Option<Point>) -> RectF {
    let gap = 16.;
    let point = saved.unwrap_or(Point { x: screen.size.x - size.x - gap, y: gap });
    let origin =
        Point { x: screen.origin.x + point.x, y: screen.origin.y + screen.size.y - size.y - point.y };
    fit(RectF { origin, size }, screen, false)
}

fn restored_frame(size: Point, screen: RectF, saved: Option<Point>) -> RectF {
    // When displays change with the picker open, its temporary frame and
    // the rates-only frame must both follow the new display's offset.
    if let Some(base) = PICKER_BASE.get() {
        picker_frame(placed(base.size, screen, saved), size, screen, true)
    } else {
        placed(size, screen, saved)
    }
}

fn parse(value: &str) -> Option<Point> {
    let (x, y) = value.split_once(' ')?;
    let point = Point { x: x.parse().ok()?, y: y.parse().ok()? };
    (point.x.is_finite() && point.y.is_finite()).then_some(point)
}

/// During unplug the window's screen can be nil or no longer present in
/// NSScreen.screens. Move to a connected display without writing an offset
/// for it until the user actually drags or resizes there.
fn display(window: Id) -> Option<(Id, RectF)> {
    // SAFETY: these AppKit objects are used on the main thread and only for
    // the duration of this event. The first screen is the primary display.
    unsafe {
        let screens = send!(class(c"NSScreen"), c"screens"; Id);
        let current = send!(window, c"screen"; Id);
        let screen = if !current.is_null() && send!(screens, c"containsObject:", current => Id; i8) != 0 {
            current
        } else {
            send!(screens, c"firstObject"; Id)
        };
        let bounds = rect_of(screen, c"visibleFrame");
        (bounds.size.x > 0. && bounds.size.y > 0.).then_some((screen, bounds))
    }
}

pub(super) fn restore(window: Id, remote: bool, legacy: bool) {
    edge::reveal();
    let resting = RESTING.get();
    // SAFETY: called on the main thread with a live NSWindow. Copy the
    // defaults string before the autorelease pool drains.
    unsafe {
        let Some((screen, bounds)) = display(window) else { return };
        let frame = rect_of(window, c"frame");
        let defaults = send!(class(c"NSUserDefaults"), c"standardUserDefaults"; Id);
        let saved = key(screen, remote).and_then(|key| {
            let value = send!(defaults, c"stringForKey:", key => Id; Id);
            let bytes = send!(value, c"UTF8String"; *const c_char);
            if bytes.is_null() {
                return None;
            }
            parse(CStr::from_ptr(bytes).to_str().ok()?)
        });
        let saved = saved.or_else(|| legacy.then(|| offset(frame, bounds)));
        let frame = restored_frame(resting.unwrap_or(frame).size, bounds, saved);
        RESTING.set(None);
        send!(window, c"setFrame:display:", frame => RectF, 1 => i8; ());
    }
}

/// The system may move a floating window to another display when a monitor
/// disconnects, or change the coordinate space of the remaining monitors.
pub(super) extern "C" fn displays_changed(_: Id, _: Sel, _: Id) {
    if !SMALL.load(Ordering::Relaxed) {
        return;
    }
    let Some(objects) = OBJECTS.get() else { return };
    let Some(remote) = app().as_ref().map(App::is_remote) else { return };
    restore(objects.window, remote, true);
    edge::refresh(objects);
}

/// Native drags can return before the mouse button is released.
pub(super) extern "C" fn after_move(view: Id, _: Sel, _: Id) {
    if !SMALL.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: our live view implements this selector on the main thread.
    unsafe {
        if send!(class(c"NSEvent"), c"pressedMouseButtons"; usize) & 1 != 0 {
            let action = sel_registerName(c"finishCompactMove:".as_ptr());
            send!(view, c"performSelector:withObject:afterDelay:", action => Sel, null_mut() => Id, 0.08 => f64; ());
        } else if let Some(objects) = OBJECTS.get() {
            settle(objects.window);
            edge::refresh(objects);
        }
    }
}

pub(super) fn settle(window: Id) {
    PICKER_BASE.set(None);
    edge::reveal();
    collapse(window);
    let Some((remote, (snap, _))) = app().as_ref().map(|a| (a.is_remote(), a.small_presentation())) else {
        return;
    };
    // SAFETY: after a drag or manual resize the window and display are live.
    unsafe {
        let Some((screen, bounds)) = display(window) else { return };
        let frame = fit(rect_of(window, c"frame"), bounds, snap);
        send!(window, c"setFrame:display:", frame => RectF, 1 => i8; ());
        if let Some(key) = key(screen, remote) {
            let point = offset(frame, bounds);
            let value = string(&format!("{} {}", point.x, point.y));
            let defaults = send!(class(c"NSUserDefaults"), c"standardUserDefaults"; Id);
            send!(defaults, c"setObject:forKey:", value => Id, key => Id; ());
        }
        // Remember the launch display without autosaving transient frames.
        send!(window, c"saveFrameUsingName:", string(place(remote)) => Id; ());
    }
}

pub(super) fn place(remote: bool) -> &'static str {
    if remote { "RemoteSmall" } else { "Small" }
}

pub(super) fn hover(window: Id, y: f32) {
    if RESTING.get().is_some() || !SMALL.load(Ordering::Relaxed) {
        return;
    }
    let Some(height) = app().as_ref().and_then(|a| a.small_hover_height(y)) else { return };
    // SAFETY: main thread with a live window. Do not move a drag target.
    unsafe {
        if send!(class(c"NSEvent"), c"pressedMouseButtons"; usize) != 0 {
            return;
        }
        let bounds = rect_of(send!(window, c"screen"; Id), c"visibleFrame");
        let frame = rect_of(window, c"frame");
        let extra = f64::from(height) - frame.size.y;
        if extra <= 0. || f64::from(height) > bounds.size.y {
            return;
        }
        let mut larger = frame;
        larger.origin.y = (frame.origin.y - extra).max(bounds.origin.y);
        larger.size.y = height.into();
        RESTING.set(Some(frame));
        send!(window, c"setFrame:display:", larger => RectF, 1 => i8; ());
    }
}

pub(super) fn collapse(window: Id) {
    if let Some(frame) = RESTING.take() {
        // SAFETY: the compact window is still live and on the main thread.
        unsafe { send!(window, c"setFrame:display:", frame => RectF, 1 => i8; ()) }
    }
}

pub(super) fn forget_hover() {
    RESTING.set(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_follows_the_display_and_stays_reachable() {
        let mut screen = rect(1440., 900.);
        screen.origin = Point { x: -1440., y: 200. };
        let size = rect(290., 154.).size;
        let start = placed(size, screen, None);
        assert_eq!(start.origin.x, -306.);
        assert_eq!(start.origin.y, 930.);
        let point = offset(start, screen);
        screen.origin = Point { x: 100., y: -900. };
        let restored = placed(size, screen, Some(point));
        assert_eq!(restored.origin.x, 1234.);
        assert_eq!(restored.origin.y, -170.);
        let tiny = placed(size, rect(200., 100.), Some(point));
        assert_eq!(tiny.origin.x, 0.);
        assert_eq!(tiny.origin.y, -54.);
        assert!(parse("NaN 15").is_none() && parse("4 inf").is_none());
        assert_eq!(parse("3 12.5").expect("valid offset").y, 12.5);
    }

    #[test]
    fn picker_at_bottom_stays_visible_then_returns_to_its_resting_position() {
        let mut bounds = rect(1024., 720.);
        bounds.origin.y = 74.;
        let mut small = rect(290., 38.);
        small.origin.y = 80.;
        let expanded = picker_frame(small, rect(290., 290.).size, bounds, true);
        assert_eq!(expanded.origin.y, 74.);
        let restored = picker_frame(expanded, small.size, bounds, false);
        assert_eq!(restored.origin.y, 80.);
        assert_eq!(restored.size.y, 38.);
    }

    #[test]
    fn small_picker_restores_the_new_displays_saved_position_after_a_screen_change() {
        let mut old = rect(1280., 800.);
        old.origin.x = -1280.;
        let rates = placed(rect(290., 38.).size, old, None);
        let picker = picker_frame(rates, rect(290., 154.).size, old, true);
        let screen = rect(1024., 720.);
        let saved = Point { x: 600., y: 680. };
        let moved = restored_frame(picker.size, screen, Some(saved));
        assert_eq!(moved.origin.y, 0.);
        let closed = picker_frame(moved, rates.size, screen, false);
        assert_eq!(offset(closed, screen).x, saved.x);
        assert_eq!(offset(closed, screen).y, saved.y);
    }

    #[test]
    fn snap_is_optional_and_only_near_the_visible_edges() {
        let mut screen = rect(1000., 800.);
        screen.origin = Point { x: -1000., y: 80. };
        let mut window = rect(290., 154.);
        window.origin = Point { x: -299., y: 90. };
        assert_eq!(fit(window, screen, false).origin.x, -299.);
        assert_eq!(fit(window, screen, true).origin.x, -290.);
        assert_eq!(fit(window, screen, true).origin.y, 80.);
        window.origin = Point { x: -994., y: 719. };
        assert_eq!(fit(window, screen, true).origin.x, -1000.);
        assert_eq!(fit(window, screen, true).origin.y, 726.);
        window.origin = Point { x: -980., y: 705. };
        assert_eq!(fit(window, screen, true).origin.x, -980.);
        assert_eq!(fit(window, screen, true).origin.y, 705.);
    }

    #[test]
    fn small_snap_uses_nearest_edge_if_both_are_in_range() {
        let screen = rect(302., 160.);
        let mut window = rect(290., 154.);
        window.origin = Point { x: 11., y: 5. };
        let snapped = fit(window, screen, true);
        assert_eq!(snapped.origin.x, 12.);
        assert_eq!(snapped.origin.y, 6.);
        let still = fit(snapped, screen, true);
        assert_eq!(still.origin.x, 12.);
        assert_eq!(still.origin.y, 6.);
        let free = fit(window, screen, false);
        assert_eq!(free.origin.x, 11.);
        assert_eq!(free.origin.y, 5.);
    }
}
