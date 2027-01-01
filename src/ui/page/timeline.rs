//! The same filters apply to both live and retained entries.
use super::{Action, Builder, Rect, Shape};
use crate::i18n::fill;
use crate::ui::events::Category;
use crate::ui::outages::clock;
use crate::ui::timeline::Period;
use crate::ui::{App, Moment};
use std::cmp::Reverse;
use std::collections::HashSet;

impl Builder<'_> {
    pub(super) fn timeline_report(&mut self, app: &App) {
        let t = app.texts();
        let filter = app.page.as_ref().map(|open| open.timeline).unwrap_or_default();
        let now = (app.host.now)();
        let mut shown: Vec<_> = app.events.rows.iter().filter(|entry| filter.includes(entry, now)).collect();
        // Keep arrival order when several alerts share one second.
        shown.sort_by_key(|e| Reverse((e.at.date, e.at.seconds)));
        let title = if matches!(filter.period, Period::Marker(..)) { t.selected_range } else { t.events };
        self.open_card(&format!("{title}  ·  {}", shown.len()));
        self.choice(
            t.event_period,
            None,
            [Period::All, Period::Today, Period::Week],
            filter.period,
            Action::EventPeriod,
            |period| {
                match period {
                    Period::Today => t.event_today,
                    Period::Week => t.event_week,
                    _ => t.event_all,
                }
                .to_owned()
            },
        );
        self.choice(
            t.event_type,
            None,
            [
                None,
                Some(Category::Alert),
                Some(Category::Network),
                Some(Category::Quality),
                Some(Category::Limit),
            ],
            filter.category,
            Action::EventType,
            |category| category.map_or(t.event_all, |c| c.name(t)).to_owned(),
        );
        if !app.is_remote() {
            let save = app.settings.keep_events;
            self.toggle(t.keep_events, Some(t.keep_events_help), save, Action::KeepEvents(!save));
            let on = app.settings.monitor_outages;
            if !app.settings.privacy || on {
                self.toggle(t.outage_watch, Some(t.outage_help), on, Action::MonitorOutages(!on));
            }
            if !app.settings.privacy && matches!(filter.category, None | Some(Category::Network)) {
                for (&date, day) in app.outages.days.iter().rev() {
                    let today = now.number().div_euclid(86400);
                    let day_number = Moment { date, seconds: 0 }.number().div_euclid(86400);
                    let show = match filter.period {
                        Period::All => true,
                        Period::Today => date == now.date,
                        Period::Week => (0..7).contains(&(today - day_number)),
                        Period::Marker(..) => false,
                    };
                    if !show {
                        continue;
                    }
                    let percent = 100. * (day.observed - day.down) as f64 / day.observed as f64;
                    let summary = fill(
                        t.outage_day,
                        &[
                            &app.units().number(&format!("{percent:.2}%")),
                            &clock(day.down),
                            &clock(day.observed),
                        ],
                    );
                    self.row(&date.to_string(), Some(&summary), 0.);
                }
            }
        }
        let error = app.events.error.as_deref().or_else(|| app.outages.error());
        if let Some(error) = error {
            self.row(t.events_error, Some(if app.settings.privacy { t.privacy_hidden } else { error }), 0.);
        }
        if shown.is_empty() {
            self.row(if app.events.rows.is_empty() { t.no_events } else { t.event_empty }, None, 0.);
        }
        self.close_card();
        if !app.events.rows.is_empty() || error.is_some() || !app.outages.days.is_empty() {
            self.buttons(&[(t.clear_events, Action::ClearEvents)]);
        }
        let apps: HashSet<_> = if app.settings.privacy || !shown.iter().any(|entry| entry.app.is_some()) {
            HashSet::new()
        } else {
            app.live.apps.keys().map(|id| id.name.as_str()).collect()
        };
        for group in shown.chunk_by(|a, b| a.at.date == b.at.date) {
            self.open_card(&format!("{}  ·  {}", group[0].at.date, group.len()));
            self.left += 18.;
            self.width -= 18.;
            for entry in group {
                let at = entry.at.seconds;
                let label = format!(
                    "{:02}:{:02}:{:02}    {}",
                    at / 3600,
                    at / 60 % 60,
                    at % 60,
                    entry.category.name(t)
                );
                let text = if app.settings.privacy { t.privacy_hidden } else { &entry.message };
                let start = self.y;
                let live =
                    !app.settings.privacy && entry.app.as_deref().is_some_and(|name| apps.contains(name));
                let recorded =
                    !app.settings.privacy && !app.sharing && !app.is_remote() && app.settings.travel_days > 0;
                if recorded && live {
                    let first = self.canvas.text_width(t.travel, 12.) + 28.;
                    let second = self.canvas.text_width(t.show_connections, 12.) + 28.;
                    if first + second + 8. <= self.width - 2. * super::PADDING {
                        let area = self.row(&label, Some(text), first + second + 8.);
                        self.add(
                            Rect { w: first, ..area },
                            Shape::Button(t.travel.to_string()),
                            Some(Action::EventMinute(entry.id)),
                        );
                        self.add(
                            Rect { x: area.x + first + 8., w: second, ..area },
                            Shape::Button(t.show_connections.to_string()),
                            Some(Action::EventApp(entry.id)),
                        );
                    } else {
                        self.button(&label, Some(text), t.travel, Action::EventMinute(entry.id));
                        self.button(t.flow_live, None, t.show_connections, Action::EventApp(entry.id));
                    }
                } else if recorded {
                    self.button(&label, Some(text), t.travel, Action::EventMinute(entry.id));
                } else if live {
                    self.button(&label, Some(text), t.show_connections, Action::EventApp(entry.id));
                } else {
                    self.row(&label, Some(text), 0.);
                }
                self.add(
                    Rect::new(self.left - 4., start, 10., self.y - start),
                    Shape::EventDot(entry.category),
                    None,
                );
            }
            self.left -= 18.;
            self.width += 18.;
            self.close_card();
        }
    }
}
