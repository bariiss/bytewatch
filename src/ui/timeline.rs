//! Associate events with measurements only at collection time. Wall-clock
//! timestamps are for display and calendar filters, never chart coordinates.
use super::events::{Category, Entry, Events};
use super::{Action, Alert, App, Choice, Frame, Link, Moment, Rect, Response, notes};
use crate::diagnosis::Finding;
use crate::gfx::Align;
use crate::model::{Reading, Route};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Period {
    #[default]
    All,
    Today,
    Week,
    Marker(u64, u64),
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Filter {
    pub category: Option<Category>,
    pub period: Period,
}

impl Filter {
    pub fn includes(self, entry: &Entry, now: Moment) -> bool {
        if self.category.is_some_and(|c| c != entry.category) {
            return false;
        }
        match self.period {
            Period::All => true,
            Period::Today => now.date == entry.at.date,
            Period::Week => {
                let day = |at: Moment| at.number().div_euclid(86400);
                (0..7).contains(&(day(now) - day(entry.at)))
            }
            Period::Marker(first, last) => entry.sample.is_some() && (first..=last).contains(&entry.id),
        }
    }
}

impl App {
    pub(super) fn network_transitions(&mut self, now: Moment, sample: f64, reading: &Reading) {
        let t = self.texts();
        if self.last_sample.is_some() && self.metered != reading.metered {
            let text = if reading.metered { t.event_metered } else { t.event_unmetered };
            self.events.record(now, Category::Network, text.into(), None, Some(sample));
        }
        // Absence of traffic does not tell us whether a VPN disconnected.
        if !self.events.vpn_seen
            && reading.apps.iter().any(|u| u.route == Some(Route::Vpn) && !u.traffic.is_zero())
        {
            self.events.vpn_seen = true;
            self.events.record(now, Category::Network, t.event_vpn.into(), None, Some(sample));
        }
    }

    pub(super) fn quality_transition(&mut self, now: Moment, was_slow: bool) {
        let finding = self.live.diagnosis.finding();
        if was_slow == finding.is_problem() || matches!(finding, Finding::Unknown) {
            return;
        }
        let name = match finding {
            Finding::Full { app: Some(id), .. } => Some(id.name.as_str()),
            _ => None,
        };
        let message = notes::finding_text(finding, self.texts(), &self.units());
        self.events.record(now, Category::Quality, message, name, Some(self.live.measured));
    }

    /// Capture all threshold crossings before notification grouping or muting.
    pub(super) fn timeline_alerts(&mut self, now: Moment, alerts: &[Alert], messages: &[String]) {
        let (quota, apps) = messages.split_at(messages.len() - alerts.len());
        let sample = Some(self.live.measured);
        for message in quota {
            self.events.record(now, Category::Limit, message.clone(), None, sample);
        }
        for (alert, message) in alerts.iter().zip(apps) {
            let name = if matches!(alert.kind, super::Kind::Call(_)) {
                self.live.calls.app().map(|id| id.name.as_str())
            } else {
                (!alert.app.is_empty()).then_some(alert.app.as_str())
            };
            self.events.record(now, Category::Alert, message.clone(), name, sample);
        }
        if self.events.rows.front().is_some_and(|entry| entry.sample == sample) {
            self.events.save();
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn notification_event(&self, message: &str) -> Option<u64> {
        self.events
            .rows
            .iter()
            .find(|entry| entry.message == message && entry.sample == Some(self.live.measured))
            .map(|entry| entry.id)
    }

    pub(crate) fn open_notification(&mut self, id: Option<u64>) -> Response {
        if self.sharing || self.is_remote() {
            return Response::Nothing;
        }
        self.finish_editing();
        self.leave_range();
        self.frozen = None;
        self.page = None;
        self.stream = None;
        self.resume_map = None;
        self.show_report(Action::Events);
        if !self.settings.privacy
            && let Some(id) = id
            && self.events.rows.iter().any(|entry| entry.id == id)
        {
            let action =
                if self.settings.travel_days > 0 { Action::EventMinute(id) } else { Action::EventApp(id) };
            self.timeline_action(action);
        }
        Response::Redraw
    }

    pub(super) fn timeline_action(&mut self, action: Action) -> Response {
        let Some(open) = self.page.as_mut().filter(|p| p.report == Some(Action::Events)) else {
            return Response::Nothing;
        };
        if let Action::EventMinute(id) = action {
            if self.settings.privacy
                || self.sharing
                || self.host.remote.is_some()
                || self.settings.travel_days == 0
            {
                return Response::Nothing;
            }
            let Some(entry) = self.events.rows.iter().find(|e| e.id == id) else {
                return Response::Nothing;
            };
            let (at, app) = (entry.at.number(), entry.app.clone());
            // Preserve the exact filter and scroll on Back, including from a chart marker.
            let timeline = self.page.take();
            let response = self.open_travel_interval(at, at + 1, app.as_deref());
            if let Some(report) = &mut self.page {
                report.parent = timeline.map(Box::new);
            } else {
                self.page = timeline;
            }
            return response;
        }
        open.scroll = 0.;
        match action {
            Action::EventType(category) => open.timeline.category = category,
            Action::EventPeriod(period) => open.timeline.period = period,
            Action::EventApp(id) if !self.settings.privacy => {
                let Some(name) = self
                    .events
                    .rows
                    .iter()
                    .find(|e| e.id == id)
                    .and_then(|e| e.app.as_ref())
                    .filter(|name| self.live.apps.keys().any(|app| &app.name == *name))
                else {
                    return Response::Nothing;
                };
                let choice = Choice::Program(name.clone());
                self.frozen = None;
                self.open_shortcut(choice);
            }
            _ => return Response::Nothing,
        }
        Response::Redraw
    }
}

impl Frame<'_> {
    pub(super) fn timeline_markers(&mut self, events: &Events, measured: f64, countries: bool) -> bool {
        // Keep the chart/map switch clear of both dots and their hit areas.
        let top = if countries { self.country_switch_areas().0.bottom() } else { self.layout.plot.y };
        let mirror = self.canvas.mirror;
        let mut hovered = false;
        self.left_to_right(self.layout.plot, |frame, plot| {
            let span = frame.span;
            let mut marks = events
                .rows
                .iter()
                .filter_map(|entry| {
                    let age = measured - entry.sample?;
                    if !(0.0..=span).contains(&age) {
                        return None;
                    }
                    let x = plot.right() - (age / span) as f32 * plot.w;
                    // Inset the clickable dot at the edge so new events are visible.
                    let inset = 8_f32.min(plot.w.max(0.) / 2.);
                    let dot = x.max(plot.x + inset).min(plot.right() - inset);
                    Some((dot, x, entry))
                })
                .peekable();
            while let Some((dot, x, entry)) = marks.next() {
                // Multiple alerts often share a sample. Keep a single target
                // for overlapping dots, linking every entry in the cluster.
                let mut first = entry.id;
                while let Some((_, _, older)) = marks.next_if(|(at, _, _)| dot - at < 16.) {
                    first = older.id;
                }
                let y = top + 9.;
                let target = Rect::new(dot - 8., y - 8., 16., 16.);
                let color = entry.category.color(frame.theme);
                let active = frame.hovers(target);
                frame.canvas.rect(
                    Rect::new(x - 0.5, y, 1., plot.bottom() - y),
                    color,
                    if active { 0.7 } else { 0.26 },
                );
                frame.canvas.circle((dot, y), 6., frame.theme.surface);
                frame.canvas.circle((dot, y), if active { 5. } else { 4. }, color);
                let hit = if mirror { frame.canvas.flip(target) } else { target };
                frame.links.push((hit, Link::Timeline(first, entry.id)));
                if active {
                    hovered = true;
                    let text = format!("{}  ·  {}", frame.texts.events, super::timestamp(entry.at));
                    let w = frame.canvas.text_width(&text, 12.) + 24.;
                    let left = (x - w / 2.).clamp(plot.x, (plot.right() - w).max(plot.x));
                    let area = Rect::new(left, y + 10., w, 24.);
                    frame.canvas.rounded_rect(area, 10., frame.theme.sheet, 1.);
                    frame.label(&text, (left + w / 2., y + 22.), 12., frame.theme.text, Align::Center);
                }
            }
        });
        hovered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::Date;

    #[test]
    fn filters_use_calendar_days_including_today_and_skip_unsampled_rows_for_markers() {
        let at = |date| Moment { date: Date::read(date).unwrap(), seconds: 0 };
        let now = at("2027-01-02");
        let mut events = Events::default();
        let week = Filter { period: Period::Week, category: None };
        for (date, included) in
            [("2026-12-26", false), ("2026-12-27", true), ("2027-01-02", true), ("2027-01-03", false)]
        {
            events.record(at(date), Category::Alert, "event".to_owned(), None, None);
            let entry = &events.rows[0];
            assert_eq!(week.includes(entry, now), included);
            assert_eq!(
                Filter { period: Period::Today, ..week }.includes(entry, now),
                entry.at.date == now.date
            );
            assert!(!Filter { period: Period::Marker(1, 99), ..week }.includes(entry, now));
        }
    }
}
