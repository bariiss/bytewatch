//! Detailed local history. This is separate from summary history, exports,
//! the assistant and the remote feed. Reports are snapshots, refreshed on demand.

mod store;

use super::{Action, App, Response};
use crate::model::{Quality, Reading, Remote, Route, Traffic};
use crate::quota::Moment;
pub(super) use store::Store;
use store::{Hour, Snapshot, start};

pub(super) const PAGE_SIZE: usize = 12;

#[derive(Debug, PartialEq)]
pub(super) struct Row {
    pub(super) app: Option<String>,
    pub(super) summary: bool,
    pub(super) remote: Option<Remote>,
    pub(super) route: Option<Route>,
    pub(super) traffic: Traffic,
    pub(super) quality: Quality,
}

#[derive(Debug, Default)]
pub(super) struct Report {
    pub(super) hour: Option<Hour>,
    pub(super) from: i64,
    pub(super) to: i64,
    pub(super) app: Option<String>,
    pub(super) offset: usize,
    snapshot: Snapshot,
}

impl Report {
    pub(super) fn rows(&self) -> &[Row] {
        &self.snapshot.rows
    }

    pub(super) fn error(&self) -> bool {
        self.snapshot.error
    }

    pub(super) fn minutes(&self) -> u64 {
        self.snapshot.minutes
    }

    pub(super) fn limited(&self) -> bool {
        self.snapshot.limited
    }
}

impl Store {
    pub(super) fn hours(&self) -> impl DoubleEndedIterator<Item = Hour> + '_ {
        self.hours.iter().copied()
    }

    pub(super) fn failed(&self) -> bool {
        self.error
    }
}

// Align outward to complete minute buckets. A graph spans at most ten
// minutes. Limit each request to one hour even with malformed input.
fn bounds(from: i64, to: i64) -> Option<(i64, i64)> {
    if from < 0 || to <= from || to - from > 3600 {
        return None;
    }
    Some((from / 60 * 60, to.checked_add(59)? / 60 * 60))
}

impl App {
    pub(super) fn configure_travel(&mut self, now: Moment) {
        let days = self.settings.travel_days;
        if self.is_remote() {
            return;
        }
        if days != 0 || self.travel.days_enabled() {
            self.travel.configure(&self.host.folder, days, now.date);
        }
        if self.settings.privacy || days == 0 {
            if let Some(open) = &mut self.page {
                open.travel = Report::default();
            }
        } else if let Some(open) = &self.page
            && open.report == Some(Action::Travel)
            && open.travel.hour.map_or(open.travel.to == 0, |hour| !self.travel.hours.contains(&hour))
        {
            self.latest_travel();
        }
    }

    pub(super) fn record_travel(&mut self, reading: &Reading, now: Moment) {
        if self.is_remote() || self.settings.travel_days == 0 {
            return;
        }
        if !self.settings.privacy {
            self.travel.record(reading, now);
        }
        self.configure_travel(now);
    }

    /// Local wall-clock seconds, end exclusive. Results cover whole minutes,
    /// grouped by app, endpoint and observed route, busiest first.
    #[cfg(test)]
    pub(super) fn travel_interval(&self, start: i64, end: i64, app: Option<&str>) -> Vec<Row> {
        let Some((from, to)) = bounds(start, end) else { return Vec::new() };
        if self.is_remote() || self.settings.privacy || self.settings.travel_days == 0 {
            return Vec::new();
        }
        self.travel.query(from, to, app).rows
    }

    pub(super) fn open_travel_interval(&mut self, from: i64, to: i64, app: Option<&str>) -> Response {
        let Some((from, to)) = bounds(from, to) else { return Response::Nothing };
        if self.is_remote() || self.settings.privacy || self.settings.travel_days == 0 {
            return Response::Nothing;
        }
        let hour = self.travel.hours().find(|&h| start(h) < to && start(h) + 3600 > from);
        self.show_travel();
        if let Some(hour) = hour {
            self.select_travel(hour, from, to, app.map(String::from));
        } else if let Some(open) = &mut self.page {
            // A missing interval must never fall back to unrelated recent traffic.
            open.travel = Report { from, to, app: app.map(String::from), ..Report::default() };
        }
        Response::Redraw
    }

    fn show_travel(&mut self) {
        self.show_report(Action::Travel);
    }

    fn latest_travel(&mut self) {
        let latest = self.travel.hours().next_back();
        if let Some(hour) = latest {
            self.select_travel(hour, start(hour), start(hour) + 3600, None);
        } else if let Some(open) = &mut self.page {
            open.travel = Report::default();
            open.scroll = 0.;
        }
    }

    fn select_travel(&mut self, hour: Hour, from: i64, to: i64, app: Option<String>) {
        let Some(open) = &mut self.page else { return };
        let snapshot = self.travel.query(from, to, app.as_deref());
        open.travel = Report { hour: Some(hour), from, to, app, snapshot, offset: 0 };
        open.scroll = 0.;
    }

    pub(super) fn travel_action(&mut self, action: Action) -> Response {
        if self.settings.privacy || self.is_remote() {
            return Response::Nothing;
        }
        if action == Action::TravelReplay && !self.sharing {
            let Some(report) =
                self.page.as_ref().filter(|p| p.report == Some(Action::Travel)).map(|p| &p.travel)
            else {
                return Response::Nothing;
            };
            let Some(hour) = report.hour else { return Response::Nothing };
            let Some((data, limited)) = self.travel.replay(hour, report.app.as_deref()) else {
                return Response::Nothing;
            };
            let scope = report.app.clone();
            if data.is_empty() {
                return Response::Nothing;
            }
            let event_minute = (report.to - report.from == 60
                && self
                    .page
                    .as_ref()
                    .and_then(|open| open.parent.as_ref())
                    .is_some_and(|p| p.report == Some(Action::Events)))
            .then_some((report.from / 60 % 60) as u32);
            let response = self.replay_hour(data, limited, scope);
            if let Some(minute) = event_minute
                && let Some(stream) = self.stream.as_mut().filter(|s| s.archive.is_some())
            {
                stream.seek_minute(minute);
            }
            return response;
        }
        if action == Action::Travel {
            self.show_travel();
            self.latest_travel();
            return Response::Redraw;
        }
        if let Action::TravelHour(date, h) = action
            && h < 24
            && self.page.as_ref().is_some_and(|p| p.report == Some(Action::History))
        {
            let at = start((date, h));
            return self.open_travel_interval(at, at + 3600, None);
        }
        let Some(open) = self.page.as_mut().filter(|p| p.report == Some(Action::Travel)) else {
            return Response::Nothing;
        };
        if let Action::TravelDays(days @ (0 | 1 | 7 | 30)) = action {
            self.settings.travel_days = days;
            return self.change_settings();
        }
        if action == Action::TravelClear {
            self.travel.clear();
            open.travel = Report::default();
            open.scroll = 0.;
            return Response::Redraw;
        }
        if self.settings.travel_days == 0 {
            return Response::Nothing;
        }
        let report = &mut open.travel;
        let Some(hour) = report.hour else { return Response::Nothing };
        let (mut from, mut to, mut app) = (report.from, report.to, report.app.clone());
        match action {
            Action::TravelHour(date, h) if self.travel.hours.contains(&(date, h)) => {
                let hour = (date, h);
                self.select_travel(hour, start(hour), start(hour) + 3600, app);
                return Response::Redraw;
            }
            Action::TravelMinute(minute) if minute < 60 && report.minutes() & (1u64 << minute) != 0 => {
                from = start(hour) + i64::from(minute) * 60;
                to = from + 60;
            }
            Action::TravelApp(Some(index)) => {
                let Some(row) = report.rows().get(index) else { return Response::Nothing };
                let Some(name) = &row.app else { return Response::Nothing };
                app = Some(name.clone());
            }
            Action::TravelApp(None) => app = None,
            Action::TravelPage(offset) if offset < report.rows().len() => {
                report.offset = offset;
                return Response::Redraw;
            }
            Action::TravelRefresh => {}
            _ => return Response::Nothing,
        }
        self.select_travel(hour, from, to, app);
        Response::Redraw
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::Update;
    use crate::gfx::Font;
    use crate::i18n::Language;
    use crate::model::{Protocol, Usage};
    use crate::settings::Settings;
    use crate::ui::{Event, Host, Key};

    fn update() -> Update {
        let usage = Usage {
            owner: std::sync::Arc::new("Mail".into()),
            remote: Some(Remote { address: [8, 8, 8, 8].into(), protocol: Protocol::Tcp, port: 443 }),
            route: Some(Route::Vpn),
            traffic: Traffic { rx: 50, tx: 300 },
            ..Usage::default()
        };
        let other = Usage {
            owner: std::sync::Arc::new("Browser".into()),
            traffic: Traffic { rx: 200, tx: 300 },
            ..usage.clone()
        };
        let reading = Reading { apps: vec![usage, other], complete: true, ..Reading::default() };
        Update { reading, seconds: 1., notice: None }
    }

    #[test]
    fn event_opens_matching_minute_and_app_and_handles_a_recording_gap() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        app.act(Action::Travel);
        app.act(Action::TravelDays(1));
        for seconds in [0, 180, 540] {
            app.record_travel(&update().reading, Moment { seconds, ..Moment::default() });
        }
        for (seconds, expected) in [(195, 1), (250, 0)] {
            let at = Moment { seconds, ..Moment::default() };
            app.events.record(
                at,
                crate::ui::events::Category::Alert,
                "Spike".into(),
                Some("Mail"),
                Some(42.),
            );
            let id = app.events.rows.front().unwrap().id;
            app.open_notification(Some(id));
            let report = &app.page.as_ref().unwrap().travel;
            assert_eq!(report.from, i64::from(seconds / 60 * 60));
            assert_eq!(report.app.as_deref(), Some("Mail"));
            assert_eq!(report.rows().len(), expected);
            assert_eq!(app.act(Action::TravelReplay), Response::Redraw);
            let s = app.stream.as_ref().unwrap();
            assert!(!s.playing);
            assert_eq!(s.minute, Some(seconds / 60 * 60));
            assert_eq!(s.filtered(Language::English).0.len(), expected);
            app.handle(Event::Key(Key::Escape));
            app.close_page();
            assert_eq!(app.page.as_ref().unwrap().report, Some(Action::Events));
        }
        app.events.clear();
        app.open_notification(Some(1));
        assert_eq!(app.page.as_ref().unwrap().report, Some(Action::Events));
    }

    #[test]
    fn hour_playback_preserves_gaps_and_returns_to_the_original_report() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        app.act(Action::Travel);
        app.act(Action::TravelDays(1));
        for seconds in [0, 180, 540] {
            app.record_travel(&update().reading, Moment { seconds, ..Moment::default() });
        }
        app.open_travel_interval(0, 60, Some("Mail"));
        assert_eq!(app.act(Action::TravelReplay), Response::Redraw);
        app.render(800, 650, 1., true);
        let stream = app.stream.as_mut().unwrap();
        assert_eq!(stream.minute, Some(0));
        assert!(stream.playing && stream.paused);
        assert_eq!(stream.filtered(Language::English).0.len(), 1);
        stream.step_minute(true);
        assert_eq!(stream.minute, Some(180));
        stream.step_minute(false);
        assert_eq!(stream.minute, Some(0));
        app.update(update());
        assert_eq!(app.stream.as_ref().unwrap().records.len(), 3);
        app.handle(Event::Key(Key::Escape));
        assert!(app.stream.is_none());
        let report = &app.page.as_ref().unwrap().travel;
        assert_eq!(report.app.as_deref(), Some("Mail"));
        assert_eq!(report.rows().len(), 1);
        app.act(Action::Privacy(true));
        assert_eq!(app.act(Action::TravelReplay), Response::Nothing);
    }

    #[test]
    fn travel_is_opt_in_and_actions_never_expose_privacy_or_remote_details() {
        for text in ["", "history_days=30", "travel_days=8", "keep_events=yes"] {
            assert_eq!(Settings::read(text).travel_days, 0);
        }
        let mut app = App::new(Font::system().unwrap(), Host::default());
        app.update(update());
        assert!(app.travel.hours().next().is_none());
        app.act(Action::Travel);
        assert_eq!(app.act(Action::TravelDays(7)), Response::SettingsChanged);
        assert_eq!(app.settings.history_days, 0);
        app.update(update());
        assert_eq!(app.travel_interval(0, 1, None).len(), 2);
        assert_eq!(app.travel_interval(0, 1, Some("Mail"))[0].traffic.rx, 50);
        assert!(app.travel_interval(60, 61, None).is_empty());
        assert!(app.travel_interval(1, 1, None).is_empty());
        assert_eq!(app.open_travel_interval(3600, 3601, None), Response::Redraw);
        app.configure_travel(Moment::default());
        assert!(app.page.as_ref().unwrap().travel.rows().is_empty());
        assert_eq!(app.open_travel_interval(0, 1, Some("Mail")), Response::Redraw);
        assert_eq!(app.page.as_ref().unwrap().travel.rows().len(), 1);
        app.act(Action::TravelApp(None));
        app.act(Action::TravelApp(Some(0)));
        assert_eq!(app.page.as_ref().unwrap().travel.app.as_deref(), Some("Browser"));
        assert_eq!(app.act(Action::TravelMinute(1)), Response::Nothing);
        assert_eq!(app.act(Action::TravelMinute(64)), Response::Nothing);
        app.act(Action::TravelMinute(0));
        for language in Language::ALL {
            app.language = language;
            app.render(560, 460, 1., true);
            assert!(app.page().unwrap().area_of(Action::TravelMinute(0)).is_some());
        }
        app.act(Action::Privacy(true));
        assert!(app.page.as_ref().unwrap().travel.rows().is_empty());
        app.update(update());
        assert!(app.travel_interval(0, 1, None).is_empty());
        assert_eq!(app.act(Action::Travel), Response::Nothing);
        assert_eq!(app.open_travel_interval(0, 1, None), Response::Nothing);
        assert!(app.page().unwrap().area_of(Action::TravelMinute(0)).is_none());
        app.act(Action::Privacy(false));
        assert_eq!(app.travel_interval(0, 1, Some("Mail"))[0].traffic.rx, 50);
        app.act(Action::TravelClear);
        assert_eq!(app.page.as_ref().unwrap().confirm, Some(Action::TravelClear));
        app.handle(Event::Key(Key::Escape));
        assert_eq!(app.travel_interval(0, 1, None).len(), 2);
        app.apply_action(Action::TravelClear);
        assert!(app.travel_interval(0, 1, None).is_empty());
        app.update(update());
        app.apply_action(Action::TravelDays(0));
        assert!(app.travel.hours().next().is_none());
        let mut remote = App::new(Font::system().unwrap(), Host::default().watching("other", false));
        remote.settings.travel_days = 30;
        remote.update(update());
        assert_eq!(remote.act(Action::Travel), Response::Nothing);
        assert_eq!(remote.act(Action::TravelDays(1)), Response::Nothing);
        assert!(remote.travel.hours().next().is_none());
        assert!(remote.travel_interval(0, 1, None).is_empty());
    }
}
