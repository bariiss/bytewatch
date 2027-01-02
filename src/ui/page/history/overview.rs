//! Daily and weekly usage comes from summary history. Time Travel is an
//! independent snapshot, never read from disk on each measurement or frame.

use super::{Action, App, Builder, Date, Moment, Report, Summary, TEXT, Traffic, usage};
use crate::geo::{self, Country};
use crate::history::in_range;
use crate::i18n::{Language, fill};
use crate::model::Route;
use crate::ui::{outages::clock, search::route_name, travel::Store};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

#[derive(Debug)]
pub(super) struct Period {
    span: u8,
    total: Traffic,
    days: usize,
    hours: usize,
    peak: Option<(Date, u32, u64)>,
    leaders: Vec<(String, Traffic)>,
}

impl Period {
    pub(super) fn new(span: u8, summary: &Summary, names: bool) -> Self {
        Self {
            span,
            total: summary.total,
            days: summary.daily.len(),
            hours: summary.by_date.values().flatten().flatten().count(),
            peak: summary.peak(),
            leaders: if names { summary.top_apps().take(3).cloned().collect() } else { Vec::new() },
        }
    }
}

// Even an edited hour can contain thousands of u64::MAX counters.
#[derive(Debug, Default)]
struct Breakdown {
    bytes: u128,
    countries: BTreeMap<Country, u128>,
    networks: BTreeMap<(u32, &'static str), u128>,
    top_countries: Vec<(Country, u128)>,
    top_networks: Vec<((u32, &'static str), u128)>,
    country_bytes: u128,
    network_bytes: u128,
    routes: BTreeMap<Route, u128>,
    vpn_minutes: u32,
    hours: usize,
    limited: bool,
}

impl Breakdown {
    fn add(&mut self, place: geo::Place, route: Option<Route>, bytes: u128) {
        self.bytes += bytes;
        if let Some(country) = place.country {
            self.country_bytes += bytes;
            *self.countries.entry(country).or_default() += bytes;
        }
        if let Some(network) = place.network {
            self.network_bytes += bytes;
            *self.networks.entry((network.number, network.name)).or_default() += bytes;
        }
        if let Some(route) = route {
            *self.routes.entry(route).or_default() += bytes;
        }
    }
}

#[derive(Debug, Default)]
struct Results {
    today: Breakdown,
    week: Breakdown,
    error: bool,
}

#[derive(Debug)]
pub(super) struct Snapshot {
    pub(super) at: Moment,
    pub(super) span: u8,
    result: Arc<OnceLock<Results>>,
}

impl Snapshot {
    pub(super) fn start(store: &Store, at: Moment, span: u8) -> Self {
        let from = Moment { date: at.date, seconds: 0 }.number() - i64::from(span - 1) * 86400;
        let mut hours = store.overview_hours(from, at.number());
        let result = Arc::new(OnceLock::new());
        // Leaving the page or entering privacy mode drops the only owner.
        // Check before loading each file so an obsolete request stops early.
        let target = Arc::downgrade(&result);
        let mut totals = Results { error: store.failed(), ..Results::default() };
        let worker = std::thread::Builder::new().spawn(move || {
            while target.strong_count() > 0 {
                let Some(hour) = hours.next() else { break };
                let Some(hour) = hour else {
                    totals.error = true;
                    continue;
                };
                let today = hour.date == at.date;
                for (applies, period) in [(today, &mut totals.today), (span == 7, &mut totals.week)] {
                    if applies {
                        period.hours += usize::from(!hour.rows.is_empty());
                        period.vpn_minutes += hour.vpn_minutes;
                        period.limited |= hour.limited;
                    }
                }
                for (address, route, traffic) in hour.rows {
                    let place = address.map(geo::place).unwrap_or_default();
                    let bytes = u128::from(traffic.rx) + u128::from(traffic.tx);
                    if today {
                        totals.today.add(place, route, bytes);
                    }
                    if span == 7 {
                        totals.week.add(place, route, bytes);
                    }
                }
            }
            if let Some(target) = target.upgrade() {
                for period in [&mut totals.today, &mut totals.week] {
                    period.top_countries = leaders(std::mem::take(&mut period.countries));
                    period.top_networks = leaders(std::mem::take(&mut period.networks));
                }
                let _ = target.set(totals);
            }
        });
        if worker.is_err() {
            let _ = result.set(Results { error: true, ..Results::default() });
        }
        Self { at, span, result }
    }
}

fn leaders<K: Ord>(map: BTreeMap<K, u128>) -> Vec<(K, u128)> {
    let mut rows: Vec<_> = map.into_iter().collect();
    rows.sort_by_key(|&(_, value)| Reverse(value));
    rows.truncate(3);
    rows
}

fn outages(app: &App, span: u8, now: Moment) -> Option<String> {
    let (mut observed, mut down) = (0, 0);
    for (&date, day) in &app.outages.days {
        if in_range(date, span, now) {
            observed += day.observed;
            down += day.down;
        }
    }
    if observed == 0 {
        return None;
    }
    let percent = 100. * (observed - down) as f64 / observed as f64;
    Some(fill(
        app.texts().outage_day,
        &[&app.units().number(&format!("{percent:.2}%")), &clock(down), &clock(observed)],
    ))
}

impl Builder<'_> {
    pub(super) fn history_overview(&mut self, app: &App, report: &Report) {
        let (t, units) = (app.texts(), app.units());
        let tr = app.language == Language::Turkish;
        let private = app.settings.privacy || app.sharing || app.is_remote();
        for p in &report.periods {
            self.open_card(if p.span == 1 { t.event_today } else { t.event_week });
            self.detail(&units.bytes(p.total.sum() as f64), &usage(p.total, units));
            let days = fill(t.quota_days, &[&format!("{}/{}", p.days, p.span)]);
            let measured = format!("{days} · {}", sampled_hours(p.hours, tr));
            self.detail(t.coverage, &measured);
            if let Some((date, hour, bytes)) = p.peak {
                let label = if tr { "En yoğun saat" } else { "Peak hour" };
                let when = format!("{date}   {hour:02}:00 – {hour:02}:59");
                self.button(
                    &when,
                    Some(&format!("{label} · {}", units.bytes(bytes as f64))),
                    t.apps,
                    Action::HistoryHour(date, hour),
                );
            }
            if !private {
                if !p.leaders.is_empty() {
                    self.detail(t.top_programs, "↓ + ↑");
                }
                for (index, (name, traffic)) in p.leaders.iter().enumerate() {
                    let label = self.canvas.elide(name, TEXT, self.width * 0.45);
                    self.detail(&format!("{}. {label}", index + 1), &usage(*traffic, units));
                }
                if let Some(summary) = outages(app, p.span, report.now) {
                    self.row(
                        if tr { "İnternet erişimi" } else { "Internet availability" },
                        Some(&summary),
                        0.,
                    );
                }
            }
            self.close_card();
        }
        if private {
            return;
        }
        if let Some(snapshot) = &report.travel {
            self.history_travel(app, snapshot);
        }
        let insights = &app.insights;
        if !insights.background.is_empty() || insights.vpn > 0 {
            self.open_card(if tr { "Yalnızca bu oturum" } else { "This session only" });
            if !insights.background.is_empty() {
                let bytes: u128 = insights.background.values().map(|v| u128::from(v.sum())).sum();
                self.detail(t.in_background, &format!("≈ {}", units.bytes(bytes as f64)));
            }
            if insights.vpn > 0 {
                self.detail(t.event_vpn, &units.bytes(insights.vpn as f64));
            }
            self.close_card();
        }
    }

    fn history_travel(&mut self, app: &App, snapshot: &Snapshot) {
        let (t, units) = (app.texts(), app.units());
        let at = snapshot.at;
        self.open_card(t.travel);
        let time = format!("{}   {:02}:{:02}", at.date, at.seconds / 3600, at.seconds / 60 % 60);
        let Some(result) = snapshot.result.get() else {
            self.row(t.measuring, None, 0.);
            self.close_card();
            return;
        };
        self.button(&time, Some(t.coverage_help), t.refresh_ip, Action::HistoryRefresh);
        if result.error {
            self.row(t.travel_error, None, 0.);
        }
        if result.today.bytes == 0 && result.week.bytes == 0 && !result.error {
            self.row(t.no_traffic_yet, None, 0.);
        }
        self.close_card();
        for (period, b) in [(t.event_today, &result.today), (t.event_week, &result.week)] {
            if b.bytes == 0 {
                continue;
            }
            self.open_card(&format!("{} · {period}", t.travel));
            let bytes = |n: u128| units.bytes(n as f64);
            let coverage = |n: u128| format!("{} · {}", t.coverage, units.share(n as f64 / b.bytes as f64));
            let tr = app.language == Language::Turkish;
            let measured = sampled_hours(b.hours, tr);
            self.detail(&measured, &bytes(b.bytes));
            if b.limited {
                self.row(t.monitor_limited, None, 0.);
            }
            self.detail(t.countries, &coverage(b.country_bytes));
            for &(country, count) in &b.top_countries {
                let label = self.canvas.elide(country.name(app.language), TEXT, self.width * 0.5);
                self.detail(&label, &bytes(count));
            }
            self.detail(t.networks, &coverage(b.network_bytes));
            for &((asn, name), count) in &b.top_networks {
                let label = self.canvas.elide(&format!("AS{asn} · {name}"), TEXT, self.width * 0.55);
                self.detail(&label, &bytes(count));
            }
            let routes = if tr { "Rotalar" } else { "Routes" };
            self.detail(routes, &coverage(b.routes.values().sum()));
            if b.vpn_minutes > 0 {
                let label = if tr { "VPN trafiği görülen dakika" } else { "Minutes with VPN traffic" };
                self.detail(label, &b.vpn_minutes.to_string());
            }
            for (&route, &count) in &b.routes {
                self.detail(route_name(route, t), &bytes(count));
            }
            self.row(geo::CREDIT, None, 0.);
            self.close_card();
        }
    }
}

fn sampled_hours(hours: usize, tr: bool) -> String {
    if tr {
        format!("{hours} saat diliminde ölçüm")
    } else if hours == 1 {
        "1 hour with samples".into()
    } else {
        format!("{hours} hours with samples")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Font;
    use crate::model::{Protocol, Reading, Remote, Usage};
    use crate::settings::Folder;
    use crate::ui::{Event, Host, Key, Response, outages::Day};

    fn now() -> Moment {
        Moment { date: Date::read("2028-03-01").unwrap(), seconds: 3601 }
    }

    fn sample() -> Reading {
        let total = Traffic { rx: 100, tx: 10 };
        let usage = Usage {
            owner: Arc::new("Browser".into()),
            remote: Some(Remote { address: [8, 8, 8, 8].into(), protocol: Protocol::Tcp, port: 443 }),
            route: Some(Route::Vpn),
            traffic: total,
            ..Usage::default()
        };
        Reading { total, apps: vec![usage], complete: true, ..Reading::default() }
    }

    fn app() -> App {
        let host = Host { now, ..Host::default() };
        let mut app = App::new(Font::system().unwrap(), host);
        app.act(Action::HistoryDays(7));
        app.history.record(&sample(), now());
        app
    }

    #[test]
    fn history_snapshots_respect_opt_in_privacy_and_export_boundaries() {
        let mut app = app();
        app.act(Action::History);
        let report = |app: &App| app.page.as_ref().unwrap().history.travel.is_some();
        assert!(!report(&app));
        assert_eq!(app.act(Action::HistoryRefresh), Response::Nothing);
        app.act(Action::Travel);
        app.act(Action::TravelDays(7));
        app.record_travel(&sample(), now());
        app.act(Action::History);
        let travel = app.page.as_ref().unwrap().history.travel.as_ref().unwrap().result.clone();
        assert_eq!(travel.wait().today.routes[&Route::Vpn], 110);
        app.record_travel(&sample(), now());
        app.refresh_history(now());
        assert_eq!(travel.wait().today.bytes, 110);
        assert_eq!(app.act(Action::HistoryRefresh), Response::Redraw);
        let updated = app.page.as_ref().unwrap().history.travel.as_ref().unwrap().result.wait();
        assert_eq!(updated.today.bytes, 220);
        assert_eq!(updated.today.vpn_minutes, 1);
        assert_eq!(updated.week.top_networks[0].0.0, 15169);
        assert_eq!(updated.week.top_countries[0].0.code(), "US");
        for language in Language::ALL {
            app.language = language;
            app.render(560, 460, 1., true);
            assert!(app.page().unwrap().area_of(Action::HistoryRefresh).is_some());
        }
        assert_eq!(app.act(Action::HistoryJson), Response::Copy);
        assert_eq!(app.subject(), app.history.summary(7, now()).json(7));
        app.handle(Event::Key(Key::ScreenSharing));
        app.refresh_history(now());
        assert!(!report(&app));
        assert!(app.page.as_ref().unwrap().history.periods.iter().all(|p| p.leaders.is_empty()));
        app.handle(Event::Key(Key::ScreenSharing));
        app.refresh_history(now());
        assert!(report(&app));
        app.act(Action::Privacy(true));
        assert!(!report(&app));
        assert!(app.page().unwrap().area_of(Action::HistoryRefresh).is_none());
        assert!(app.page.as_ref().unwrap().history.periods.iter().all(|p| p.leaders.is_empty()));
    }

    #[test]
    fn history_snapshot_stops_at_the_displayed_minute_after_a_clock_change() {
        let mut app = app();
        app.act(Action::Travel);
        app.act(Action::TravelDays(7));
        let mut second = sample();
        second.apps[0].owner = Arc::new("Mail".into());
        app.record_travel(&sample(), now());
        app.record_travel(&second, now());
        let later = Moment { seconds: 7199, ..now() };
        app.record_travel(&sample(), later);
        let snapshot = Snapshot::start(&app.travel, now(), 7);
        let summary = snapshot.result.wait();
        for period in [&summary.today, &summary.week] {
            assert_eq!(period.vpn_minutes, 1);
            assert_eq!(period.bytes, 220);
        }
        let refreshed = Snapshot::start(&app.travel, later, 7);
        assert_eq!(refreshed.result.wait().today.vpn_minutes, 2);
    }

    #[test]
    fn history_snapshot_ignores_empty_hours_and_future_compacted_minutes() {
        let dir = std::env::temp_dir().join(format!("bytewatch-overview-gap-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("travel-2028-03-01-00.tsv"), "Bytewatch travel 1\ttrue\n").unwrap();
        let compact = "Bytewatch travel 2\tfalse\ns0\tMail\t50\t5\ns1\tMail\t42\t1\n";
        std::fs::write(dir.join("travel-2028-03-01-01.tsv"), compact).unwrap();
        let mut app = app();
        app.host.folder = Folder(Some(dir.clone()));
        app.settings.travel_days = 7;
        app.configure_travel(now());
        let snapshot = Snapshot::start(&app.travel, now(), 7);
        let summary = snapshot.result.wait();
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(!summary.error && summary.today.limited);
        assert_eq!((summary.today.hours, summary.today.bytes), (1, 55));
    }

    #[test]
    fn history_travel_preserves_compacted_bytes_skips_errors_and_bounds_the_week() {
        let dir = std::env::temp_dir().join(format!("bytewatch-overview-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let compact = "Bytewatch travel 2\tfalse\ns0\tMail\t50\t5\n";
        for day in [23, 24] {
            std::fs::write(dir.join(format!("travel-2028-02-{day}-01.tsv")), compact).unwrap();
        }
        std::fs::write(dir.join("travel-2028-02-29-23.tsv"), "broken").unwrap();
        std::fs::write(dir.join("travel-2028-03-01-02.tsv"), compact).unwrap();
        let mut app = app();
        app.host.folder = Folder(Some(dir.clone()));
        app.settings.travel_days = 30;
        app.configure_travel(now());
        app.record_travel(&sample(), now());
        let snapshot = Snapshot::start(&app.travel, now(), 7);
        let summary = snapshot.result.wait();
        assert!(summary.error && summary.week.limited);
        assert_eq!((summary.today.hours, summary.week.hours), (1, 2));
        assert_eq!((summary.today.bytes, summary.week.bytes), (110, 165));
        assert_eq!(summary.week.country_bytes, 110);
        assert_eq!(summary.week.network_bytes, 110);
        assert_eq!(summary.week.routes[&Route::Vpn], 110);
        let today = Snapshot::start(&app.travel, now(), 1);
        assert!(!today.result.wait().error);
        assert_eq!(today.result.wait().week.bytes, 0);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn history_downtime_uses_observed_intervals_only() {
        let mut app = app();
        assert!(outages(&app, 7, now()).is_none());
        for date in ["2028-02-23", "2028-02-24", "2028-03-02"] {
            app.outages.days.insert(Date::read(date).unwrap(), Day { observed: 90, down: 30 });
        }
        app.outages.days.insert(now().date, Day { observed: 30, down: 0 });
        assert!(outages(&app, 1, now()).unwrap().contains("00:00:00"));
        let week = outages(&app, 7, now()).unwrap();
        assert!(week.contains(&app.units().number("75.00%")));
        assert!(week.contains("00:02:00") && week.contains("00:00:30"));
    }
}
