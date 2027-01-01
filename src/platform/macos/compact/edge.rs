//! Hide in place, leaving the app icon inside the normal frame. Sliding a
//! window offscreen would cover the adjacent display or leave it unreachable.
use super::*;

thread_local! {
    static HIDDEN_FRAME: Cell<Option<RectF>> = const { Cell::new(None) };
    static PENDING: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn hidden() -> bool {
    HIDDEN_FRAME.get().is_some()
}

/// Place the handle against the nearest edge of the window. Its whole hit
/// area remains inside the restored frame, including when snapping is off.
fn handle(frame: RectF, bounds: RectF) -> Option<RectF> {
    let mut icon = rect(72., 32.);
    if frame.size.x < icon.size.x
        || frame.size.y < icon.size.y
        || frame.size.x > bounds.size.x
        || frame.size.y > bounds.size.y
    {
        return None;
    }
    let Point { x: left, y: top } = offset(frame, bounds);
    let right = bounds.size.x - frame.size.x - left;
    let bottom = bounds.size.y - frame.size.y - top;
    let nearest = left.min(right).min(top).min(bottom);
    if !(0.0..=DISTANCE).contains(&nearest) {
        return None;
    }
    let dx = frame.size.x - icon.size.x;
    let dy = frame.size.y - icon.size.y;
    let (x, y) = if nearest == left {
        (0., dy / 2.)
    } else if nearest == right {
        (dx, dy / 2.)
    } else if nearest == top {
        (dx / 2., dy)
    } else {
        (dx / 2., 0.)
    };
    icon.origin = Point { x: frame.origin.x + x, y: frame.origin.y + y };
    Some(icon)
}

fn change_frame(window: Id, frame: RectF) {
    // SAFETY: the live compact window has a full-size content view. Change
    // its minimum together with the frame and never autosave the handle.
    unsafe {
        send!(window, c"setContentMinSize:", frame.size => Point; ());
        send!(window, c"setFrame:display:", frame => RectF, 1 => i8; ());
    }
}

/// Cancel a delayed hide on re-entry, reopen, or a change of window mode.
pub(crate) fn reveal() -> bool {
    let Some(objects) = OBJECTS.get() else { return false };
    if PENDING.take() {
        // SAFETY: the selector belongs to the retained view on the main loop.
        unsafe {
            let action = sel_registerName(c"hideAtEdge:".as_ptr());
            send!(class(c"NSObject"), c"cancelPreviousPerformRequestsWithTarget:selector:object:",
                objects.view => Id, action => Sel, null_mut() => Id; ());
        }
    }
    let Some(frame) = HIDDEN_FRAME.take() else { return false };
    change_frame(objects.window, frame);
    true
}

fn candidate(window: Id) -> Option<(RectF, RectF)> {
    if hidden() || RESTING.get().is_some() || !SMALL.load(Ordering::Relaxed) {
        return None;
    }
    // SAFETY: main thread, live NSWindow. Recheck the cursor and button
    // state at timeout, including native drags that outlive mouseDown:.
    unsafe {
        if send!(window, c"isVisible"; i8) == 0
            || send!(class(c"NSEvent"), c"pressedMouseButtons"; usize) != 0
        {
            return None;
        }
        let frame = rect_of(window, c"frame");
        let mouse = send!(class(c"NSEvent"), c"mouseLocation"; Point);
        if (frame.origin.x..=frame.origin.x + frame.size.x).contains(&mouse.x)
            && (frame.origin.y..=frame.origin.y + frame.size.y).contains(&mouse.y)
        {
            return None;
        }
        let bounds = rect_of(send!(window, c"screen"; Id), c"visibleFrame");
        Some((frame, handle(frame, bounds)?))
    }
}

/// Profile changes can arrive with a measurement, without a window switch.
pub(crate) fn refresh(objects: &Objects) {
    if !SMALL.load(Ordering::Relaxed) {
        return;
    }
    let Some((enabled, opacity)) = app().as_ref().map(|a| (a.small_auto_hide(), a.small_presentation().1))
    else {
        return;
    };
    if !enabled {
        reveal();
    }
    // SAFETY: all UI work happens on the main thread with a retained window
    // and a view implementing hideAtEdge:. No application lock is held.
    unsafe {
        if send!(objects.window, c"alphaValue"; f64) != opacity {
            send!(objects.window, c"setAlphaValue:", opacity => f64; ());
        }
        if enabled && !PENDING.get() && candidate(objects.window).is_some() {
            PENDING.set(true);
            let action = sel_registerName(c"hideAtEdge:".as_ptr());
            send!(objects.view, c"performSelector:withObject:afterDelay:",
                action => Sel, null_mut() => Id, 0.75 => f64; ());
        }
    }
}

pub(crate) extern "C" fn hide(_: Id, _: Sel, _: Id) {
    if !PENDING.take() || !app().as_ref().is_some_and(App::small_auto_hide) {
        return;
    }
    let Some(objects) = OBJECTS.get() else { return };
    if let Some((frame, icon)) = candidate(objects.window) {
        HIDDEN_FRAME.set(Some(frame));
        change_frame(objects.window, icon);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_are_inside_the_normal_frame_on_all_four_edges() {
        let mut screen = rect(1000., 800.);
        screen.origin = Point { x: -1000., y: -200. };
        for (x, y, expected_x, expected_y) in [
            (0., 200., 0., 61.),
            (710., 200., 218., 61.),
            (200., 0., 109., 122.),
            (200., 646., 109., 0.),
            (12., 200., 0., 61.),
            (709., 0., 109., 122.),
        ] {
            let frame = placed(rect(290., 154.).size, screen, Some(Point { x, y }));
            let icon = handle(frame, screen).expect("near edge");
            assert_eq!(icon.origin.x, frame.origin.x + expected_x);
            assert_eq!(icon.origin.y, frame.origin.y + expected_y);
            assert!(icon.origin.x + icon.size.x <= frame.origin.x + frame.size.x);
            assert!(icon.origin.y + icon.size.y <= frame.origin.y + frame.size.y);
        }
        let short = placed(rect(290., 38.).size, screen, Some(Point { x: 0., y: 20. }));
        assert_eq!(handle(short, screen).unwrap().origin.y, short.origin.y + 3.);
    }

    #[test]
    fn never_hide_the_default_placement_or_an_oversized_window() {
        let screen = rect(1000., 800.);
        let normal = rect(290., 154.).size;
        assert!(handle(placed(normal, screen, None), screen).is_none());
        assert!(handle(placed(normal, screen, Some(Point { x: 13., y: 40. })), screen).is_none());
        assert!(handle(placed(rect(290., 900.).size, screen, None), screen).is_none());
    }
}
