//! One native menu layout per opening. Refresh only existing item contents.
use super::*;
use crate::settings::Section;
use crate::ui::quick_panel::{Block, MENU_WIDTH, Panel};
use std::cell::Cell;

pub(super) static STATUS_MENU_IS_OPEN: AtomicBool = AtomicBool::new(false);

#[derive(Default, Clone)]
struct Listed {
    apps: Vec<String>,
    order: Vec<Section>,
    graph: Option<(isize, f32)>,
    hover: Option<f32>,
    copies: [Option<(isize, std::net::IpAddr)>; 2],
}

static LISTED: Mutex<Option<Listed>> = Mutex::new(None);

fn listed() -> MutexGuard<'static, Option<Listed>> {
    LISTED.lock().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
    static TIMER: Cell<Id> = const { Cell::new(null_mut()) };
}

pub(super) extern "C" fn status_menu_opens(view: Id, _: Sel, _: Id) {
    if STATUS_MENU_IS_OPEN.swap(true, Ordering::Relaxed)
        || listed().as_ref().is_none_or(|l| l.graph.is_none())
    {
        return;
    }
    // A disabled NSMenuItem does not reliably receive mouseMoved events.
    // Poll only during tracking, never install a global mouse monitor.
    // SAFETY: AppKit owns the run loop and retains the repeating timer
    // until menuDidClose invalidates it. The view implements panelHover:.
    unsafe {
        let timer = send!(class(c"NSTimer"), c"timerWithTimeInterval:target:selector:userInfo:repeats:",
            1. / 30. => f64, view => Id, sel_registerName(c"panelHover:".as_ptr()) => Sel, null_mut() => Id, 1 => i8; Id);
        let run_loop = send!(class(c"NSRunLoop"), c"mainRunLoop"; Id);
        send!(run_loop, c"addTimer:forMode:", timer => Id, string("NSEventTrackingRunLoopMode") => Id; ());
        TIMER.set(timer);
    }
}

pub(super) extern "C" fn status_menu_closes(_: Id, _: Sel, _: Id) {
    STATUS_MENU_IS_OPEN.store(false, Ordering::Relaxed);
    // SAFETY: timer is nil or retained by the main run loop.
    unsafe { send!(TIMER.replace(null_mut()), c"invalidate"; ()) };
}

pub(super) extern "C" fn panel_hover(_: Id, _: Sel, _: Id) {
    let Some(objects) = OBJECTS.get() else { return };
    let Some((index, top)) = listed().as_ref().and_then(|l| l.graph) else { return };
    // SAFETY: only while tracking. The menu retains the image view, which
    // centers its image even when localized commands make the menu wider.
    let hover = unsafe {
        let item = send!(objects.status_menu, c"itemAtIndex:", index => isize; Id);
        let view = send!(item, c"view"; Id);
        let window = send!(view, c"window"; Id);
        if window.is_null() {
            return;
        }
        let point = send!(window, c"mouseLocationOutsideOfEventStream"; Point);
        let point = send!(view, c"convertPoint:fromView:", point => Point, null_mut() => Id; Point);
        let bounds = rect_of(view, c"bounds");
        let x = (point.x - bounds.origin.x - bounds.size.x / 2.) as f32 + MENU_WIDTH / 2.;
        let y = point.y - bounds.origin.y;
        let y = if send!(view, c"isFlipped"; i8) == 0 { bounds.size.y - y } else { y };
        (top..=top + 46.).contains(&(y as f32)).then_some(x)
    };
    {
        let mut current = listed();
        let Some(state) = current.as_mut() else { return };
        if hover == state.hover {
            return;
        }
        state.hover = hover;
    }
    refresh_status_menu(objects);
}

pub(super) extern "C" fn panel_app(view: Id, selector: Sel, sender: Id) {
    // SAFETY: our item retains its immutable NSString. Read the snapshot
    // itself, independent of the current ordering and any later openings.
    let name = unsafe {
        let object = send!(sender, c"representedObject"; Id);
        let ptr = send!(object, c"UTF8String"; *const c_char);
        if ptr.is_null() {
            return;
        }
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    };
    if let Some(app) = app().as_mut() {
        app.show_panel_app(&name);
    }
    open_window(view, selector, sender);
}

pub(super) extern "C" fn panel_ip(view: Id, selector: Sel, sender: Id) {
    // SAFETY: only the status menu items below send this action.
    let index = unsafe { send!(sender, c"tag"; isize) }.cast_unsigned();
    let shown =
        listed().as_ref().and_then(|listed| listed.copies.get(index).copied().flatten().map(|(_, ip)| ip));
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
    // `item` belongs to this menu, only updated on the main thread.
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

pub(super) fn refresh_status_menu(objects: &Objects) {
    let Some(kept) = listed().clone() else { return };
    let dark = is_dark(objects.view);
    let Some(lines) = app().as_mut().map(|a| a.status_menu(Some(&kept.apps), dark, kept.hover)) else {
        return;
    };
    // SAFETY: only fill_status_menu creates these rows. The visible section
    // order determines all card heights, the pinned names the app row count.
    unsafe {
        let at = |index: isize| send!(objects.status_menu, c"itemAtIndex:", index => isize; Id);
        // Redact even on a structural change. Never replace an opening
        // address with a new one under the pointer.
        for (copy, current) in kept.copies.iter().zip(&lines.copies) {
            if let Some((index, ip)) = copy {
                let title = current
                    .as_ref()
                    .filter(|(value, _)| value == ip)
                    .map_or("••••", |(_, title)| title);
                send!(at(*index), c"setTitle:", string(title) => Id; ());
            }
        }
        if lines.order != kept.order || lines.apps.len() != kept.apps.len() {
            return;
        }
        let mut index = 0;
        for block in &lines.blocks {
            match block {
                Block::Card(panel) => {
                    update_panel(at(index), panel);
                    index += 1;
                }
                Block::Applications => {
                    if lines.apps.is_empty()
                        && let Some(heading) = &lines.heading
                    {
                        send!(at(index), c"setTitle:", string(heading) => Id; ());
                    }
                    index += 1;
                    for (_, title) in &lines.apps {
                        send!(at(index), c"setTitle:", string(title) => Id; ());
                        index += 1;
                    }
                    index += 1;
                }
                Block::Quota(title) => {
                    send!(at(index), c"setTitle:", string(title) => Id; ());
                    index += 2;
                }
                Block::Address => index += 1 + kept.copies.iter().flatten().count().cast_signed(),
            }
        }
    }
}

pub(super) extern "C" fn fill_status_menu(view: Id, _: Sel, menu: Id) {
    if STATUS_MENU_IS_OPEN.load(Ordering::Relaxed) {
        return;
    }
    let dark = is_dark(view);
    let Some(lines) = app().as_mut().map(|a| a.status_menu(None, dark, None)) else { return };
    let mut snapshot = Listed {
        apps: lines.apps.iter().map(|(name, _)| name.clone()).collect(),
        order: lines.order,
        ..Listed::default()
    };
    let texts = lines.texts;
    // SAFETY: this menu is about to open. It owns the items we create.
    unsafe {
        send!(menu, c"removeAllItems"; ());
        send!(menu, c"setMinimumWidth:", f64::from(MENU_WIDTH) => f64; ());
    }
    let open = Some(c"showFull:");
    let settings = Some(c"showSettings:");
    let mut items = Vec::new();
    for block in &lines.blocks {
        match block {
            Block::Card(panel) => {
                if let Some(top) = panel.chart_top {
                    // SAFETY: the next menu item will be this graph.
                    let index = unsafe { send!(menu, c"numberOfItems"; isize) };
                    snapshot.graph = Some((index, top));
                }
                update_panel(add_item(menu, texts.quick_panel, None, ""), panel);
            }
            Block::Applications => {
                add_item(menu, lines.heading.as_deref().unwrap_or(texts.apps), None, "");
                for (name, title) in &lines.apps {
                    let item = add_item(menu, title, Some(c"panelApp:"), "");
                    // SAFETY: the new item retains the represented NSString.
                    unsafe { send!(item, c"setRepresentedObject:", string(name) => Id; ()) };
                    items.push(item);
                }
                add_separator(menu);
            }
            Block::Quota(title) => {
                items.push(add_item(menu, title, settings, ""));
                add_separator(menu);
            }
            Block::Address => {
                let mut add_ip = |title: &str, index: isize| {
                    let item = add_item(menu, title, Some(c"panelIp:"), "");
                    // SAFETY: only the family index is stored.
                    unsafe { send!(item, c"setTag:", index => isize; ()) };
                    items.push(item);
                };
                for (index, cached) in lines.copies.iter().enumerate() {
                    if let Some((ip, title)) = cached {
                        // SAFETY: the next row is for this address.
                        let row = unsafe { send!(menu, c"numberOfItems"; isize) };
                        snapshot.copies[index] = Some((row, *ip));
                        add_ip(title, index.cast_signed());
                    }
                }
                add_ip(&format!("{}…", texts.my_ip), 2);
            }
        }
    }
    *listed() = Some(snapshot);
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
