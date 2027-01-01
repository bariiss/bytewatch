//! Confirm destructive changes and show feedback without interrupting collection.

use super::view::{Frame, bold};
use super::{Action, App, Event, Key, Rect, Response};
use crate::gfx::Align;

struct Prompt {
    card: Rect,
    cancel: Rect,
    confirm: Rect,
}

pub(super) fn control((w, h): (f32, f32), at: (f32, f32)) -> Option<Rect> {
    let p = prompt(w, h);
    [p.confirm, p.cancel].into_iter().find(|r| r.contains(at))
}

fn prompt(width: f32, height: f32) -> Prompt {
    let w = 430_f32.min(width - 28.);
    let card = Rect::new((width - w) / 2., (height - 166.) / 2., w, 166.);
    let x = card.x + 18.;
    let y = card.bottom() - 50.;
    let button = (w - 46.) / 2.;
    Prompt {
        card,
        cancel: Rect::new(x, y, button, 32.),
        confirm: Rect::new(x + button + 10., y, button, 32.),
    }
}

fn message(width: f32, height: f32, error: bool) -> Rect {
    let w = (width - 24.).min(if error { 390. } else { 156. });
    Rect::new((width - w) / 2., height - 50., w, 34.)
}

impl App {
    pub(super) fn needs_confirmation(&self, action: Action) -> bool {
        match action {
            Action::TravelDays(days) => days < self.settings.travel_days,
            Action::TravelClear => true,
            Action::HistoryDays(days) => days < self.settings.history_days,
            Action::ClearEvents | Action::RestoreDefaults | Action::ResetTotals => true,
            Action::KeepEvents(false) => self.settings.keep_events,
            _ => false,
        }
    }

    pub(super) fn handle_prompt(&mut self, event: Event) -> Option<Response> {
        if let Some(action) = self.page.as_ref().and_then(|p| p.confirm) {
            let dialog = prompt(self.size.0, self.size.1);
            match event {
                Event::Click(x, y) if dialog.confirm.contains((x, y)) => {
                    self.page.as_mut()?.confirm = None;
                    return Some(self.apply_action(action).max(Response::Redraw));
                }
                Event::Key(Key::Escape) => self.page.as_mut()?.confirm = None,
                Event::Click(x, y) if dialog.cancel.contains((x, y)) => self.page.as_mut()?.confirm = None,
                Event::PointerMoved(x, y) => self.pointer = Some((x, y)),
                Event::PointerLeft => self.pointer = None,
                _ => return Some(Response::Nothing),
            }
            return Some(Response::Redraw);
        }
        if self.save_error
            && self.copy_result.is_none()
            && self.menu.is_none()
            && let Event::Click(x, y) = event
        {
            let area = message(self.size.0, self.size.1, true);
            if area.contains((x, y)) {
                if x >= area.right() - 32. {
                    self.save_error = false;
                    return Some(Response::Redraw);
                }
                return Some(self.change_settings());
            }
        }
        None
    }
}

impl Frame<'_> {
    pub(super) fn confirmation(&mut self, action: Action, days: u8) {
        let (texts, t) = (self.texts, self.theme);
        let (width, height) = (self.layout.width, self.layout.footer.bottom());
        let p = prompt(width, height);
        self.canvas.rect(Rect::new(0., 0., width, height), t.surface, 0.82);
        self.card(p.card, 16.);
        let (title, detail) = match action {
            Action::TravelClear => (texts.travel.to_owned(), texts.travel_clear),
            Action::TravelDays(n) => {
                let to = if n == 0 { texts.off.to_owned() } else { n.to_string() };
                (format!("{}   → {}", texts.travel, to), texts.lost_history)
            }
            Action::HistoryDays(n) => {
                let to = if n == 0 { texts.off.to_owned() } else { n.to_string() };
                (format!("{}   {} → {}", texts.history_days, days, to), texts.lost_history)
            }
            Action::KeepEvents(false) | Action::ClearEvents => (texts.events.to_owned(), texts.clear_events),
            Action::ResetTotals => (texts.measurement.to_owned(), texts.reset_totals),
            _ => (texts.settings.to_owned(), texts.restore_defaults),
        };
        let width = p.card.w - 36.;
        let title = self.canvas.elide(&title, bold(15.), width);
        self.label(&title, (p.cancel.x, p.card.y + 28.), bold(15.), t.text, Align::Left);
        for (i, line) in self.canvas.wrap(detail, 13., width).iter().take(3).enumerate() {
            self.label(line, (p.cancel.x, p.card.y + 57. + i as f32 * 18.), 13., t.muted, Align::Left);
        }
        for (area, label, danger) in [(p.cancel, texts.cancel, false), (p.confirm, texts.confirm, true)] {
            let label = self.canvas.elide(label, 13., area.w - 10.);
            let color = if danger { t.poor } else { t.raised };
            self.canvas.rounded_rect(
                area,
                10.,
                color,
                if self.hovers(area) {
                    1.
                } else if danger {
                    0.15
                } else {
                    0.75
                },
            );
            let ink = if !danger {
                t.text
            } else if self.hovers(area) {
                t.sheet
            } else {
                t.poor
            };
            self.label(&label, (area.x + area.w / 2., area.y + 16.), 13., ink, Align::Center);
        }
    }

    pub(super) fn feedback(&mut self, (error, copied): (bool, Option<bool>)) {
        if !error && copied.is_none() {
            return;
        }
        // A pending settings retry remains available once the copy message expires.
        let save_error = error && copied.is_none();
        let area =
            message(self.layout.width, self.layout.footer.bottom(), save_error || copied == Some(false));
        let t = self.theme;
        let y = area.y + 17.;
        self.card(area, 12.);
        if save_error {
            let retry = self.canvas.elide(self.texts.retry, 12., area.w * 0.34);
            let x = area.right() - 36.;
            let room = x - area.x - 24. - self.canvas.text_width(&retry, 12.);
            let title = self.canvas.elide(self.texts.save_error, 12., room);
            self.label(&title, (area.x + 12., y), 12., t.poor, Align::Left);
            self.label(&retry, (x, y), 12., t.on_tint, Align::Right);
            self.label("×", (area.right() - 16., y), 16., t.muted, Align::Center);
        } else if let Some(success) = copied {
            let (text, color) =
                if success { (self.texts.copied, t.good) } else { (self.texts.copy_error, t.poor) };
            let label = self.canvas.elide(text, 13., area.w - 20.);
            self.label(&label, (area.x + area.w / 2., y), 13., color, Align::Center);
        }
    }
}

#[cfg(test)]
pub(super) fn accept(app: &mut App) {
    let button = prompt(app.size.0, app.size.1).confirm;
    let x = button.x + button.w / 2.;
    let x = if app.is_rtl() { app.size.0 - x } else { x };
    app.handle(Event::Click(x * app.zoom, (button.y + 16.) * app.zoom));
}
