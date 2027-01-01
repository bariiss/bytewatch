//! The small window, which stays on top of all others.

mod content;
mod reorder;

use super::rows::program_rates;
use super::view::{Field, Frame, bold};
use super::{Action, App, Diagnostics, Event, IpCheck, Key, OpenPage, Response};
use crate::gfx::{Align, Rect};
use crate::model::Model;
use crate::settings::{MAX_SMALL_ROWS, Settings};

#[derive(Default)]
pub(super) struct List {
    painted: Vec<String>,
    drag: Option<reorder::Drag>,
}

/// In logical points, before the text size of the user.
pub const WIDTH: f32 = 290.;
pub const ROW: f32 = 22.;
pub const RATES_HEIGHT: f32 = 38.;
const BASE: f32 = 88.;

pub fn height(rows: u8) -> f32 {
    BASE + f32::from(rows) * ROW
}

pub fn rows(height: f32) -> u8 {
    (((height - BASE) / ROW).round() as u8).clamp(1, MAX_SMALL_ROWS)
}

pub fn grip(height: f32) -> Rect {
    Rect::new(0., height - 10., WIDTH, 10.)
}

fn list_area(height: f32) -> Rect {
    Rect::new(0., 80., WIDTH, (grip(height).y - 80.).max(0.))
}

pub fn max_scroll(settings: &Settings, height: f32) -> f32 {
    if !settings.small_custom && !settings.small_pin_selected {
        return 0.;
    }
    settings.small_apps.len().saturating_sub(usize::from(rows(height))) as f32 * ROW
}

pub fn settings_button() -> Rect {
    Rect::new(WIDTH - 60., 7., 24., 24.)
}

pub fn mode(custom: bool) -> Rect {
    Rect::new(if custom { 123. } else { 10. }, 4., 113., 30.)
}

pub fn confirm() -> Rect {
    Rect::new(WIDTH - 42., 4., 30., 30.)
}

pub fn search() -> Rect {
    Rect::new(10., 39., 174., 24.)
}

pub fn split_rates() -> Rect {
    Rect::new(242., 39., 38., 24.)
}

// Both pickers share the model and hit testing. Only the floating window
// needs two rows of controls and a resize grip.
pub fn list_left(width: f32, compact: bool) -> f32 {
    if compact { 8. } else { (width - (width - 40.).min(640.)) / 2. }
}

pub fn full_search(width: f32) -> Rect {
    let left = list_left(width, false);
    Rect::new(left + 238., 54., width - 2. * left - 238. - 100., 30.)
}

pub fn picker_mode(layout: super::Layout, compact: bool, custom: bool) -> Rect {
    let button = mode(custom);
    if compact {
        return button;
    }
    Rect { x: list_left(layout.width, false) + button.x - 10., y: layout.search.y, ..button }
}

pub(super) fn picker_split(layout: super::Layout, compact: bool) -> Rect {
    if compact {
        return split_rates();
    }
    Rect { x: layout.width - list_left(layout.width, false) - 38., y: layout.search.y + 3., ..split_rates() }
}

pub const HANDLE: f32 = 30.;

#[derive(Debug, Default)]
pub(super) struct Picker {
    pub query: String,
    active: bool,
    /// Positions in the saved list, independent of filtering and live arrivals.
    pub drag: Option<(usize, usize)>,
}

impl App {
    pub(super) fn hovering_small_app(&self) -> bool {
        self.settings.small_window
            && !self.settings.small_rates_only
            && (self.reordering_small()
                || self
                    .pointer
                    .is_some_and(|at| self.small_list.contains(at, self.size.1, self.small_scroll)))
    }

    pub(super) fn picker_input(&mut self, event: Event) -> Option<Response> {
        let layout = self.layout();
        let split = picker_split(layout, self.is_small());
        let open = self.page.as_mut()?;
        let picker = &mut open.picker;
        if picker.drag.is_some() {
            match event {
                Event::Key(Key::Escape) => picker.drag = None,
                Event::PointerLeft => {
                    picker.drag = None;
                    self.pointer = None;
                }
                Event::PointerMoved(x, y) => {
                    let list = layout.page();
                    let last = self.pointer.replace((x, y)).map_or(y, |at| at.1);
                    // Only scroll on entry. Mouse-up repeats the last position.
                    if list.contains((x, y)) {
                        let top = list.y + 6.;
                        let bottom = list.bottom() - 6.;
                        if last >= top && y < top {
                            self.scroll_page(-ROW);
                        } else if last <= bottom && y > bottom {
                            self.scroll_page(ROW);
                        }
                    }
                    self.preview_reorder();
                }
                Event::Scroll(by) => {
                    self.scroll_page(by);
                    self.preview_reorder();
                }
                _ => return Some(Response::Nothing),
            }
            return Some(Response::Redraw);
        }
        match event {
            Event::Key(Key::Find) => picker.active = true,
            Event::Key(Key::Escape) if picker.active || !picker.query.is_empty() => {
                picker.query.clear();
                picker.active = false;
                open.scroll = 0.;
            }
            Event::Key(Key::Backspace) => {
                picker.query.pop();
                picker.active = true;
                open.scroll = 0.;
            }
            Event::Text(_) | Event::Key(Key::Space) => {
                let c = if let Event::Text(c) = event { c } else { ' ' };
                if !c.is_control() && picker.query.chars().count() < super::LONGEST_QUERY {
                    picker.query.push(c);
                    picker.active = true;
                    open.scroll = 0.;
                }
            }
            Event::Click(x, y) if layout.search.contains((x, y)) => {
                picker.active = true;
                if !picker.query.is_empty() && x >= layout.search.right() - layout.search.h {
                    picker.query.clear();
                    open.scroll = 0.;
                }
            }
            Event::Click(x, y) => {
                picker.active = false;
                if split.contains((x, y)) {
                    return Some(self.act(Action::SmallSplitRates));
                }
                return None;
            }
            _ => return None,
        }
        Some(Response::Redraw)
    }

    pub(super) fn start_reorder(&mut self, index: usize, at: (f32, f32)) -> Option<Response> {
        let open = self.page.as_mut()?;
        let name = open.small_choices.get(index)?;
        let from = self.settings.small_apps.iter().position(|app| app == name)?;
        open.picker.drag = Some((from, from));
        self.pointer = Some(at);
        Some(Response::Redraw)
    }

    fn preview_reorder(&mut self) {
        let list = self.layout().page();
        let Some(page) = self.page() else { return };
        let Some(open) = &mut self.page else { return };
        let Some((from, to)) = &mut open.picker.drag else { return };
        // Moving off a selected row cancels the previous drop target.
        *to = *from;
        if let Some(at) = self.pointer.filter(|&at| list.contains(at))
            && let Some(Action::SmallApp(index)) = page.action_at(at, open.scroll)
            && let Some(order) =
                self.settings.small_apps.iter().position(|name| name == &open.small_choices[index])
        {
            *to = order;
        }
    }
}

const PADDING: f32 = 14.0;

/// Leads back to the full window.
pub fn expand_button() -> Rect {
    Rect::new(WIDTH - 32.0, 7.0, 24.0, 24.0)
}

impl Frame<'_> {
    pub(super) fn small_options_bar(&mut self, settings: &Settings, open: &OpenPage) {
        let t = self.theme;
        let (selected, needs_app) = (settings.small_custom, open.needs_app);
        let compact = settings.small_window;
        if !compact {
            let title = format!("{} · {}", self.texts.small_window, self.texts.pick_apps);
            self.page_toolbar_enabled(&title, self.texts.done, None, !needs_app);
        }
        let first = picker_mode(self.layout, compact, false);
        let track = Rect { w: 2. * first.w, ..first };
        self.canvas.rounded_rect(track, 16., t.raised, 1.);
        let selected_label = if needs_app { self.texts.pick_apps } else { self.texts.small_selected };
        for (custom, label) in [(false, self.texts.small_busiest), (true, selected_label)] {
            let area = picker_mode(self.layout, compact, custom);
            let active = custom == (selected || needs_app);
            if active {
                self.canvas.rounded_rect(
                    Rect::new(area.x + 2., area.y + 2., area.w - 4., area.h - 4.),
                    14.,
                    t.accent,
                    1.,
                );
            }
            let color = if active {
                t.on_accent
            } else if self.hovers(area) {
                t.text
            } else {
                t.muted
            };
            let size = if self.canvas.text_width(label, 12.) > area.w - 12. { 10. } else { 12. };
            let text = self.canvas.elide(label, size, area.w - 10.);
            self.label(&text, (area.x + area.w / 2., area.y + area.h / 2.), size, color, Align::Center);
        }
        if compact {
            let button = confirm();
            let fill = if needs_app {
                t.raised
            } else if self.hovers(button) {
                t.grid
            } else {
                t.tint
            };
            let ink = if needs_app { t.neutral } else { t.on_tint };
            self.canvas.rounded_rect(button, 16., fill, 1.);
            self.left_to_right(button, |frame, area| {
                let (x, y) = (area.x + 15., area.y + 15.);
                frame.canvas.polyline(&[(x - 6., y), (x - 2., y + 4.), (x + 6., y - 5.)], 2., ink);
            });
        }
        self.search(&Field {
            text: &open.picker.query,
            hint: self.texts.small_search,
            active: open.picker.active,
        });
        let count = settings.small_apps.len();
        let color = if count == usize::from(MAX_SMALL_ROWS) { t.accent } else { t.muted };
        let area = picker_split(self.layout, compact);
        let center = (area.x + self.layout.search.right()) / 2.;
        let y = area.y + area.h / 2.;
        self.label(&format!("{count}/{MAX_SMALL_ROWS}"), (center, y), bold(12.), color, Align::Center);
        let fill = if settings.small_split_rates {
            t.accent
        } else if self.hovers(area) {
            t.grid
        } else {
            t.raised
        };
        let ink = if settings.small_split_rates { t.on_accent } else { t.muted };
        self.canvas.rounded_rect(area, 12., fill, 1.);
        self.label("↓↑", (area.x + area.w / 2., y), bold(14.), ink, Align::Center);
    }

    pub(super) fn small(
        &mut self,
        model: &Model,
        settings: &Settings,
        height: f32,
        scroll: f32,
        list: &mut List,
        ping: Option<&IpCheck<Diagnostics>>,
    ) {
        let (t, texts, units) = (self.theme, self.texts, self.units);
        if !cfg!(target_os = "macos") {
            // Elsewhere the window has no edge of its own.
            for edge in [
                Rect::new(0.0, 0.0, WIDTH, 1.0),
                Rect::new(0.0, height - 1.0, WIDTH, 1.0),
                Rect::new(0.0, 0.0, 1.0, height),
                Rect::new(WIDTH - 1.0, 0.0, 1.0, height),
            ] {
                self.canvas.rect(edge, t.grid, 1.0);
            }
        }
        // Use the same sample as the status item and the full window.
        let rate = model.overall.rate;
        let y = 19.0;
        for (x, tip, color, value) in
            [(PADDING, 5.0, t.download, rate.rx), (PADDING + 118.0, -5.0, t.upload, rate.tx)]
        {
            let wing = y + tip * 0.2;
            self.canvas.polyline(&[(x + 4.0, y - tip), (x + 4.0, y + tip)], 2.2, color);
            self.canvas.polyline(&[(x, wing), (x + 4.0, y + tip), (x + 8.0, wing)], 2.2, color);
            let rate = units.rate(value);
            let room = if tip > 0. { 98. } else { settings_button().x - x - 18. };
            let size = [14., 13., 12., 11.]
                .into_iter()
                .find(|size| self.canvas.text_width(&rate, bold(*size)) <= room)
                .unwrap_or(10.);
            self.label(&rate, (x + 15.0, y), bold(size), t.text, Align::Left);
        }

        self.gear(settings_button());
        let button = expand_button();
        if self.hovers(button) {
            self.canvas.rounded_rect(button, 7.0, t.raised, 1.0);
        }
        // Two arrows that point to opposite corners.
        let (cx, cy) = (button.x + button.w / 2.0, button.y + button.h / 2.0);
        for side in [-1.0, 1.0] {
            let corner = (cx + side * 5.0, cy - side * 5.0);
            self.canvas.polyline(&[(cx + side * 1.5, cy - side * 1.5), corner], 1.5, t.muted);
            let ends = [(corner.0 - side * 4.0, corner.1), corner, (corner.0, corner.1 + side * 4.0)];
            self.canvas.polyline(&ends, 1.5, t.muted);
        }

        if settings.small_rates_only {
            return;
        }
        let chart = Rect::new(PADDING, 36.0, WIDTH - 2.0 * PADDING, 40.0);
        let area = list_area(height);
        let hover = self.pointer.and_then(|at| List::index(at, height, scroll));

        let live = program_rates(model, |app| app.series.rate);
        let dragging = list.drag.map(|drag| drag.from);
        let selected = reorder::draggable(settings);
        let drop_row = list.drag.and_then(|drag| drag.target(self.pointer, height, scroll, selected));
        let apps = list.refresh(settings, &live, rows(height), hover);
        if let Some(&(speed, name, _)) = dragging.or(hover).and_then(|i| apps.get(i)) {
            self.small_detail(chart, model, name, speed);
        } else {
            let h = if let Some(test) = ping {
                self.small_ping(chart, test);
                chart.h - 19.
            } else {
                chart.h
            };
            self.left_to_right(Rect { h, ..chart }, |frame, area| frame.small_chart(area, &model.overall));
        }
        if apps.is_empty() {
            let text = self.canvas.elide(texts.nothing_uses_network, 12.0, chart.w);
            self.label(&text, (WIDTH / 2.0, (height + 70.) / 2.), 12.0, t.muted, Align::Center);
        }
        self.canvas.clip(area);
        let first = (scroll / ROW).floor() as usize;
        let count = usize::from(rows(height)) + 1;
        let left = if selected > 0 { 18. } else { PADDING };
        for (index, (speed, name, path)) in apps.into_iter().enumerate().skip(first).take(count) {
            let y = area.y + ROW / 2. + index as f32 * ROW - scroll;
            if dragging == Some(index) {
                self.canvas.rounded_rect(Rect::new(6., y - ROW / 2., WIDTH - 12., ROW), 5., t.tint, 1.);
            } else if hover == Some(index) && dragging.is_none() {
                self.canvas.rounded_rect(Rect::new(6., y - ROW / 2., WIDTH - 12., ROW), 5., t.raised, 1.);
            }
            if index < selected {
                let color = if hover == Some(index) || dragging == Some(index) || !settings.small_custom {
                    t.accent
                } else {
                    t.neutral
                };
                for x in [8., 12.] {
                    for dy in [-4., 0., 4.] {
                        self.canvas.circle((x, y + dy), 1., color);
                    }
                }
            } else if !settings.small_custom
                && settings.small_pin_selected
                && index < settings.small_apps.len()
            {
                self.canvas.circle((8., y), 2., t.accent);
            }
            self.app_icon(Rect::new(left, y - 8.0, 16.0, 16.0), name, path);
            let end = WIDTH - PADDING;
            let width = if settings.small_split_rates {
                let down = format!("↓ {}", units.rate(speed.rx));
                let up = format!("↑ {}", units.rate(speed.tx));
                let width =
                    |size| self.canvas.text_width(&down, size) + self.canvas.text_width(&up, size) + 8.;
                let size = [12., 11., 10.].into_iter().find(|&size| width(size) <= 176.).unwrap_or(9.);
                let both = width(size);
                self.label(&down, (end - both, y), size, t.download, Align::Left);
                self.label(&up, (end, y), size, t.upload, Align::Right);
                both
            } else {
                let speed = units.rate(speed.rx + speed.tx);
                self.label(&speed, (end, y), 12.0, t.muted, Align::Right);
                self.canvas.text_width(&speed, 12.0)
            };
            let room = end - left - 24.0 - width - 10.0;
            let name = self.canvas.elide(self.app_name(name), 12.5, room);
            self.label(&name, (left + 24.0, y), 12.5, t.text, Align::Left);
        }
        if let (Some(from), Some(to)) = (dragging, drop_row) {
            let boundary = if to < from { to } else { to + 1 };
            let line = area.y + boundary as f32 * ROW - scroll - 1.;
            let y = line.min(area.bottom() - 2.).max(area.y);
            self.canvas.rect(Rect::new(6., y, WIDTH - 12., 2.), t.accent, 1.);
        }
        self.canvas.clip_none();
        self.scrollbar(Rect { w: WIDTH - 9., ..area }, max_scroll(settings, height), scroll);
    }

    pub fn small_grip(&mut self, height: f32, resizing: bool) {
        let t = self.theme;
        let color = if resizing || self.hovers(grip(height)) { t.accent } else { t.neutral };
        self.canvas.rounded_rect(Rect::new(WIDTH / 2. - 18., height - 6.5, 36., 3.), 1.5, color, 1.);
    }
}
