//! The small window, which stays on top of all others.

use super::view::{Frame, bold};
use crate::gfx::{Align, Rect};
use crate::model::{AppTraffic, Model};

/// In logical points, before the text size of the user.
pub const SIZE: (f32, f32) = (290.0, 154.0);

const LISTED: usize = 3;
const PADDING: f32 = 14.0;
/// All speeds are averages over this many seconds, so that the list stays calm.
const CALM: f64 = 3.0;

/// Leads back to the full window.
pub fn expand_button() -> Rect {
    Rect::new(SIZE.0 - 32.0, 7.0, 24.0, 24.0)
}

impl Frame<'_> {
    pub fn small(&mut self, model: &Model) {
        let (t, texts, units) = (self.theme, self.texts, self.units);
        if !cfg!(target_os = "macos") {
            // Elsewhere the window has no edge of its own.
            for edge in [
                Rect::new(0.0, 0.0, SIZE.0, 1.0),
                Rect::new(0.0, SIZE.1 - 1.0, SIZE.0, 1.0),
                Rect::new(0.0, 0.0, 1.0, SIZE.1),
                Rect::new(SIZE.0 - 1.0, 0.0, 1.0, SIZE.1),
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
            self.label(&units.rate(per_second(value)), (x + 15.0, y), bold(14.0), t.text, Align::Left);
        }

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

        let chart = Rect::new(PADDING, 36.0, SIZE.0 - 2.0 * PADDING, 40.0);
        self.left_to_right(chart, |frame, area| frame.small_chart(area, &model.overall));

        let speed = |app: &AppTraffic| {
            let (moved, _) = app.series.moved(CALM);
            per_second(moved.rx + moved.tx)
        };
        let mut apps: Vec<_> = model.apps.iter().map(|(id, app)| (speed(app), id, app)).collect();
        apps.retain(|(speed, ..)| *speed >= 1.0);
        apps.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        if apps.is_empty() {
            let text = self.canvas.elide(texts.nothing_uses_network, 12.0, chart.w);
            self.label(&text, (SIZE.0 / 2.0, 114.0), 12.0, t.muted, Align::Center);
        }
        for (index, (speed, id, app)) in apps.into_iter().take(LISTED).enumerate() {
            let y = 93.0 + index as f32 * 22.0;
            self.app_icon(Rect::new(PADDING, y - 8.0, 16.0, 16.0), &id.name, app.path());
            let speed = units.rate(speed);
            let end = SIZE.0 - PADDING;
            self.label(&speed, (end, y), 12.0, t.muted, Align::Right);
            let room = chart.w - 24.0 - self.canvas.text_width(&speed, 12.0) - 10.0;
            let name = self.canvas.elide(self.app_name(&id.name), 12.5, room);
            self.label(&name, (PADDING + 24.0, y), 12.5, t.text, Align::Left);
        }
    }
}
