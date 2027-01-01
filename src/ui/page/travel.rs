//! Date and time selectors only offer periods with saved local activity.
use super::{Action, Builder, PADDING, Rect, Shape};
use crate::geo;
use crate::quota::Moment;
use crate::ui::{App, search::route_name, travel::PAGE_SIZE};

fn clock(at: i64) -> String {
    let minute = at.rem_euclid(86400) / 60;
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

impl Builder<'_> {
    pub(super) fn travel_report(&mut self, app: &App) {
        let Some(open) = &app.page else { return };
        let (t, units) = (app.texts(), app.units());
        self.open_card(t.measurement);
        if app.is_remote() || app.settings.privacy {
            self.row(t.privacy_hidden, None, 0.);
            self.close_card();
            return;
        }
        let report = &open.travel;
        let days = app.settings.travel_days;
        self.choice(t.history_days, Some(t.travel_help), [0, 1, 7, 30], days, Action::TravelDays, |d| {
            if d == 0 { t.off.into() } else { d.to_string() }
        });
        if app.travel.failed() || report.error() {
            self.row(t.travel_error, None, 0.);
        }
        if days > 0 || app.travel.failed() {
            self.button(t.travel_clear, None, t.travel_delete, Action::TravelClear);
        }
        self.close_card();
        if days == 0 {
            return;
        }
        let Some((date, hour)) = report.hour else {
            self.open_card(t.traffic);
            if report.to > report.from {
                let selection = format!("{} – {}", clock(report.from), clock(report.to));
                self.row(&selection, report.app.as_deref(), 0.);
                self.button(t.no_traffic_yet, Some(t.coverage_help), t.travel, Action::Travel);
            } else {
                self.row(t.no_traffic_yet, Some(t.coverage_help), 0.);
            }
            self.close_card();
            return;
        };
        self.open_card(t.event_period);
        let previous = app.travel.hours().rev().find(|h| h.0 < date);
        let next = app.travel.hours().find(|h| h.0 > date);
        self.travel_steps(
            &date.to_string(),
            previous.map(|(d, h)| Action::TravelHour(d, h)),
            next.map(|(d, h)| Action::TravelHour(d, h)),
        );
        let hours = app
            .travel
            .hours()
            .filter(|h| h.0 == date)
            .map(|(_, h)| (format!("{h:02}:00"), h == hour, Action::TravelHour(date, h)));
        self.travel_times(hours, 58.);
        let at = Moment { date, seconds: hour * 3600 }.number();
        let selected = format!("{} – {}", clock(report.from), clock(report.to));
        self.button(&selected, Some(t.travel_minutes), t.refresh_ip, Action::TravelRefresh);
        if report.rows().iter().any(|r| !r.summary) {
            self.button(
                &format!("{} · {hour:02}:00 – {hour:02}:59", t.flow_map),
                None,
                t.playback,
                Action::TravelReplay,
            );
        }
        let minutes = (0..60u32).filter(|minute| report.minutes() & (1u64 << minute) != 0).map(|minute| {
            let stamp = at + i64::from(minute) * 60;
            (
                clock(stamp),
                (report.from..report.to).contains(&stamp) && report.to - report.from < 3600,
                Action::TravelMinute(minute),
            )
        });
        if report.from >= at && report.to <= at + 3600 {
            self.travel_times(minutes, 64.);
        }
        self.close_card();
        self.open_card(t.connected_to);
        if let Some(name) = &report.app {
            self.button(name, None, t.show_all_apps, Action::TravelApp(None));
        }
        if report.limited() {
            self.row(t.monitor_limited, Some(t.coverage_help), 0.);
        }
        let rows = report.rows();
        if rows.is_empty() {
            self.row(t.no_traffic_yet, None, 0.);
        }
        let offset = report.offset;
        if rows.len() > PAGE_SIZE {
            let end = (offset + PAGE_SIZE).min(rows.len());
            self.travel_steps(
                &format!("{} – {} / {}", offset + 1, end, rows.len()),
                offset.checked_sub(PAGE_SIZE).map(Action::TravelPage),
                (end < rows.len()).then_some(Action::TravelPage(end)),
            );
        }
        for (index, row) in rows.iter().enumerate().skip(offset).take(PAGE_SIZE) {
            let name = row.app.as_deref().unwrap_or(t.travel_others);
            let down = units.bytes(row.traffic.rx as f64);
            let up = units.bytes(row.traffic.tx as f64);
            if row.summary {
                let detail = format!("{}    ↓ {down}    ↑ {up}", t.travel_summary);
                if report.app.is_none() && row.app.is_some() {
                    self.button(name, Some(&detail), t.app, Action::TravelApp(Some(index)));
                } else {
                    self.row(name, Some(&detail), 0.);
                }
                continue;
            }
            let peer = row.remote.map_or_else(|| t.unknown_address.to_owned(), |r| r.to_string());
            let country = row.remote.map_or(t.unknown_value, |r| {
                if geo::is_local(r.address) {
                    t.local_network
                } else {
                    geo::place(r.address).country.map_or(t.unknown_value, |c| c.name(app.language))
                }
            });
            let route = row.route.map_or(t.unknown_value, |r| route_name(r, t));
            let time = |v: Option<f64>| v.map_or_else(|| t.no_latency.into(), |s| units.time(s));
            let mut detail = format!(
                "{peer}   ·   {country}   ·   {route}     ↓ {down}    ↑ {up}     {} {}",
                t.latency,
                time(row.quality.latency())
            );
            if let Some(jitter) = row.quality.variation() {
                detail.push_str(&format!("   ·   {} {}", t.varies_by, units.time(jitter)));
            }
            if let Some(resent) = row.quality.resent() {
                detail.push_str(&format!("   ·   {} {}", t.sent_again, units.share(resent)));
            }
            if report.app.is_none() {
                self.button(name, Some(&detail), t.app, Action::TravelApp(Some(index)));
            } else {
                self.row(name, Some(&detail), 0.);
            }
        }
        self.row(geo::CREDIT, None, 0.);
        self.close_card();
    }

    fn travel_steps(&mut self, label: &str, previous: Option<Action>, next: Option<Action>) {
        let area = self.row(label, None, 100.);
        for (dx, label, action) in [(0., "−", previous), (52., "+", next)] {
            if let Some(action) = action {
                self.add(
                    Rect::new(area.x + dx, area.y, 48., area.h),
                    Shape::Button(label.into()),
                    Some(action),
                );
            }
        }
    }

    fn travel_times(&mut self, slots: impl Iterator<Item = (String, bool, Action)>, width: f32) {
        let x = self.left + PADDING;
        let inner = self.width - PADDING * 2.;
        let columns = (inner / width).floor().max(1.) as usize;
        let step = inner / columns as f32;
        for (index, (label, selected, action)) in slots.enumerate() {
            let column = index % columns;
            if column == 0 {
                let area = Rect::new(x, self.y, inner, 28.);
                self.add(area, Shape::Track, None);
                self.y += 32.;
            }
            let area = Rect::new(x + step * column as f32, self.y - 32., step, 28.);
            self.add(area, Shape::Segment(label, selected), Some(action));
        }
        self.y += 6.;
    }
}
