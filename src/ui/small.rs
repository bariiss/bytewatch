//! The small window, which stays on top of all others.

use super::rows::speeds;
use super::view::{Frame, bold};
use crate::gfx::{Align, Rect};
use crate::model::{Model, Rate};
use crate::settings::{MAX_SMALL_ROWS, Settings};

/// In logical points, before the text size of the user.
pub const WIDTH: f32 = 290.;
pub const ROW: f32 = 22.;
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

pub fn max_scroll(settings: &Settings) -> f32 {
    if !settings.small_custom {
        return 0.;
    }
    settings.small_apps.len().saturating_sub(usize::from(settings.small_rows)) as f32 * ROW
}

pub fn settings_button() -> Rect {
    Rect::new(WIDTH - 60., 7., 24., 24.)
}

pub fn mode(custom: bool) -> Rect {
    Rect::new(if custom { 123. } else { 10. }, 10., 113., 32.)
}

pub fn confirm() -> Rect {
    Rect::new(WIDTH - 42., 10., 32., 32.)
}

const PADDING: f32 = 14.0;
/// All speeds are averages over this many seconds, so that the list stays calm.
const CALM: f64 = 3.0;

/// Leads back to the full window.
pub fn expand_button() -> Rect {
    Rect::new(WIDTH - 32.0, 7.0, 24.0, 24.0)
}

impl Frame<'_> {
    pub fn small_options_bar(&mut self, selected: bool, needs_app: bool) {
        let t = self.theme;
        let track = Rect { w: 2. * mode(false).w, ..mode(false) };
        self.canvas.rounded_rect(track, 16., t.raised, 1.);
        let selected_label = if needs_app { self.texts.pick_apps } else { self.texts.small_selected };
        for (custom, label) in [(false, self.texts.small_busiest), (true, selected_label)] {
            let area = mode(custom);
            let active = custom == (selected || needs_app);
            if active {
                self.canvas.rounded_rect(
                    Rect::new(area.x + 2., area.y + 2., area.w - 4., 28.),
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
            self.label(&text, (area.x + area.w / 2., 26.), size, color, Align::Center);
        }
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
            let (x, y) = (area.x + 16., area.y + 16.);
            frame.canvas.polyline(&[(x - 6., y), (x - 2., y + 4.), (x + 6., y - 5.)], 2., ink);
        });
    }

    pub fn small(&mut self, model: &Model, settings: &Settings, height: f32, scroll: f32) {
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
        let (moved, seconds) = model.overall.moved(CALM);
        // An app that just appeared did nothing in the seconds before.
        let per_second = |bytes: f64| bytes / seconds.max(f64::MIN_POSITIVE);
        let y = 19.0;
        for (x, tip, color, value) in
            [(PADDING, 5.0, t.download, moved.rx), (PADDING + 118.0, -5.0, t.upload, moved.tx)]
        {
            let wing = y + tip * 0.2;
            self.canvas.polyline(&[(x + 4.0, y - tip), (x + 4.0, y + tip)], 2.2, color);
            self.canvas.polyline(&[(x, wing), (x + 4.0, y + tip), (x + 8.0, wing)], 2.2, color);
            let rate = units.rate(per_second(value));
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

        let chart = Rect::new(PADDING, 36.0, WIDTH - 2.0 * PADDING, 40.0);
        self.left_to_right(chart, |frame, area| frame.small_chart(area, &model.overall));

        let mut apps = speeds(model, |app| {
            let (moved, _) = app.series.moved(CALM);
            Rate { rx: per_second(moved.rx), tx: per_second(moved.tx) }
        });
        if settings.small_custom && !settings.small_apps.is_empty() {
            apps = settings
                .small_apps
                .iter()
                .map(|name| apps.iter().find(|(_, app, _)| *app == name).copied().unwrap_or((0., name, "")))
                .collect();
        }
        if apps.is_empty() {
            let text = self.canvas.elide(texts.nothing_uses_network, 12.0, chart.w);
            self.label(&text, (WIDTH / 2.0, (height + 70.) / 2.), 12.0, t.muted, Align::Center);
        }
        let list = Rect::new(0., 80., WIDTH, (grip(height).y - 80.).max(0.));
        self.canvas.clip(list);
        let first = (scroll / ROW).floor() as usize;
        let count = usize::from(rows(height)) + 1;
        for (index, (speed, name, path)) in apps.into_iter().enumerate().skip(first).take(count) {
            let y = 91.0 + index as f32 * ROW - scroll;
            self.app_icon(Rect::new(PADDING, y - 8.0, 16.0, 16.0), name, path);
            let speed = units.rate(speed);
            let end = WIDTH - PADDING;
            self.label(&speed, (end, y), 12.0, t.muted, Align::Right);
            let room = chart.w - 24.0 - self.canvas.text_width(&speed, 12.0) - 10.0;
            let name = self.canvas.elide(self.app_name(name), 12.5, room);
            self.label(&name, (PADDING + 24.0, y), 12.5, t.text, Align::Left);
        }
        self.canvas.clip_none();
        self.scrollbar(Rect { w: WIDTH - 9., ..list }, max_scroll(settings), scroll);
    }

    pub fn small_grip(&mut self, height: f32, resizing: bool) {
        let t = self.theme;
        let color = if resizing || self.hovers(grip(height)) { t.accent } else { t.neutral };
        self.canvas.rounded_rect(Rect::new(WIDTH / 2. - 18., height - 6.5, 36., 3.), 1.5, color, 1.);
    }
}
