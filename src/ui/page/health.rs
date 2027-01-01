//! The doctor reads local samples. Only explicit tests or opting into outage
//! monitoring can start network checks here.
use super::{Action, Builder, PADDING, Rect, Shape, fill};
use crate::i18n::isolate;
use crate::model::Rating;
use crate::ui::health::{Delay, ROUTES, Summary};
use crate::ui::{App, IpCheck, notes, outages::clock, search::route_name, timestamp};

/// Distinguish failed checks from missing observations. A good TCP sample
/// does not rule out a DNS failure, a blocked probe or a slow gateway.
fn diagnosis(app: &App, s: &Summary) -> String {
    let t = app.texts();
    let units = app.units();
    let mut findings = Vec::new();
    if s.online == Some(false) {
        findings.push(t.outage_down.to_owned());
    }
    if s.dns_failed {
        findings.push(t.outage_dns_failed.to_owned());
    } else if let Some(slow) = s.dns.filter(|time| *time >= 0.5) {
        findings.push(fill(t.outage_dns, &[&units.time(slow)]));
    }
    let live = app.live.diagnosis.finding();
    if s.latency.is_some() && live.is_problem() {
        findings.push(notes::finding_text(live, t, &units));
    }
    if let Some(delay) = s.delay() {
        findings.push(
            match delay {
                Delay::Gateway => t.health_local,
                Delay::Beyond => t.health_external,
            }
            .to_owned(),
        );
    }
    if findings.is_empty() {
        let (Some(rating), Some(latency)) = (s.rating, s.latency) else {
            return t.waiting_for_tcp.to_owned();
        };
        let rating = match rating {
            Rating::Good => t.good,
            Rating::Fair => t.fair,
            Rating::Poor => t.poor,
        };
        return format!("TCP · {rating} · {} {}", t.latency, units.time(latency));
    }
    findings.join(" · ")
}

impl Builder<'_> {
    pub(super) fn health_report(&mut self, app: &App) {
        let t = app.texts();
        if app.settings.privacy || app.sharing || app.is_remote() {
            self.open_card(t.health);
            self.row(t.privacy_hidden, None, 0.);
            self.close_card();
            return;
        }
        let s = app.health_summary();
        let units = app.units();
        let time = |value: Option<f64>| value.map_or_else(|| t.no_latency.into(), |v| units.time(v));
        let share = |value: Option<f64>| value.map_or_else(|| t.no_latency.into(), |v| units.share(v));
        let annotated = |value: String, points| {
            let label = if points == 0 { value } else { format!("{value}    (−{points})") };
            if app.is_rtl() { isolate(&label) } else { label }
        };
        let inner = self.width - 2. * PADDING;
        let mut title = fill(t.last_minutes, &["1"]);
        if s.score.is_some() && s.measured < s.applicable {
            title.push_str(" · ");
            title.push_str(t.health_partial);
        }
        self.open_card(&title);
        self.add(
            Rect::new(self.left + PADDING, self.y, inner, 52.),
            Shape::HealthScore(s.score, s.measured == s.applicable),
            None,
        );
        self.y += 52.;
        self.detail(t.health_coverage, &format!("{} / {}", s.measured, s.applicable));
        let explanation = if s.score.is_none() { t.health_wait } else { t.health_score };
        for line in self.canvas.wrap(explanation, super::SMALL, inner) {
            self.add(Rect::new(self.left + PADDING, self.y, inner, 16.), Shape::Help(line), None);
            self.y += 16.;
        }
        self.y += 8.;
        self.button(t.health_diagnosis, Some(&diagnosis(app, &s)), t.quality, Action::OpenQuality);
        let traffic = |bytes: u64| {
            if bytes == 0 { t.health_unobserved.to_owned() } else { units.bytes(bytes as f64) }
        };
        self.detail(&format!("{} · {}", t.vpn, t.traffic), &traffic(s.vpn_bytes));
        self.detail(&format!("{} · {}", t.health_direct, t.traffic), &traffic(s.direct_bytes));
        self.close_card();

        self.open_card(t.test_connection);
        let (at, waiting) = match &app.diagnostics {
            IpCheck::Waiting(_) => (t.checking.to_owned(), true),
            IpCheck::Finished(_, at) => (timestamp(*at), false),
            _ => (t.not_checked.to_owned(), false),
        };
        if waiting {
            self.row(&at, Some(t.test_connection_help), 0.);
        } else {
            self.button(&at, Some(t.test_connection_help), t.test_connection, Action::TestConnection);
        }
        let speed = app.speeds.latest.map(|(speed, at)| {
            let rate = |r: Option<f64>| r.map_or_else(|| t.no_latency.into(), |r| units.rate(r));
            format!("{} · ↓ {}    ↑ {}", timestamp(at), rate(speed.download), rate(speed.upload))
        });
        // A speed test still requires explicit consent on the My IP page.
        self.button(t.test_speed, Some(speed.as_deref().unwrap_or(t.not_checked)), t.my_ip, Action::PublicIp);
        self.close_card();

        self.open_card(t.quality);
        let p = &s.penalties;
        let status = match s.online {
            Some(true) => t.health_reachable,
            Some(false) => t.outage_down,
            None => t.no_latency,
        };
        self.detail("TCP 443 · IPv4", &annotated(status.to_owned(), p.connectivity));
        self.detail(&format!("TCP · {}", t.latency), &annotated(time(s.latency), p.latency));
        self.detail(&format!("TCP · {}", t.varies_by), &annotated(time(s.jitter), p.jitter));
        self.detail(&format!("TCP · {}", t.sent_again), &annotated(share(s.resent), p.resent));
        self.detail(t.gateway, &annotated(time(s.gateway), p.gateway));
        self.detail(
            &format!("ICMP · {}", t.packet_loss),
            &annotated(share(s.loss.map(|v| v / 100.)), p.loss),
        );
        let dns = if s.dns_failed { t.outage_dns_failed.into() } else { time(s.dns) };
        self.detail("DNS", &annotated(dns, p.dns));
        let wifi = s.wifi.map_or_else(|| t.no_latency.into(), |v| format!("{v} dBm"));
        self.detail(t.wifi, &annotated(wifi, p.wifi));
        self.button(t.health, None, t.copy_anonymous, Action::CopyHealth);
        self.close_card();

        self.open_card(t.outage_watch);
        let uptime = |days| {
            let Some(day) = app.health_uptime(days) else { return t.no_latency.to_owned() };
            let percent = 100. * (day.observed - day.down) as f64 / day.observed as f64;
            fill(
                t.outage_day,
                &[&units.number(&format!("{percent:.2}%")), &clock(day.down), &clock(day.observed)],
            )
        };
        self.button(t.event_today, Some(&uptime(1)), t.events, Action::Events);
        self.row(t.event_week, Some(&uptime(7)), 0.);
        let on = app.settings.monitor_outages;
        self.toggle(t.outage_watch, Some(t.outage_help), on, Action::MonitorOutages(!on));
        self.close_card();

        let compare = app.health.compare((app.host.now)());
        let span = fill(t.quota_hours, &["24"]);
        self.open_card(&format!("TCP · {} · {span}", t.latency));
        let peak = compare.bars.iter().flatten().max().map(|v| (*v as f64) / 1e6);
        self.row(&time(compare.all.latency()), Some(t.health_graph), 0.);
        if peak.is_some() {
            let area = Rect::new(self.left + PADDING, self.y, self.width - 2. * PADDING, 76.);
            self.add(area, Shape::HistoryChart(compare.bars), None);
            self.y = area.bottom() + 10.;
            self.detail(t.health_peak, &time(peak));
        }
        self.close_card();

        self.open_card(&format!("{} · {span}", t.networks));
        self.row(&format!("TCP · {}", t.latency), Some(t.health_compare), 0.);
        self.detail(t.vpn, &time(compare.routes[0].latency()));
        self.detail(t.health_direct, &time(compare.direct.latency()));
        for (route, quality) in ROUTES.into_iter().zip(compare.routes).skip(1) {
            self.detail(route_name(route, t), &time(quality.latency()));
        }
        self.close_card();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::Update;
    use crate::gfx::Font;
    use crate::i18n::{ENGLISH, Language};
    use crate::model::{Protocol, Quality, Reading, Remote, Route, Traffic, Usage};
    use crate::quota::{Date, Moment};
    use crate::ui::{Diagnostics, Event, Host, Key, Network, Response, Speed, View, outages::Day};

    fn reading() -> Reading {
        let traffic = Traffic { rx: 0, tx: 1_000_000 };
        let apps = vec![Usage {
            quality: Quality::new(0.2, 0.005, 0, traffic),
            remote: Some(Remote { address: [8, 8, 8, 8].into(), port: 443, protocol: Protocol::Tcp }),
            traffic,
            route: Some(Route::Vpn),
            ..Usage::default()
        }];
        Reading { apps, ..Reading::default() }
    }

    #[test]
    fn report_is_local_only_no_automatic_checks_and_privacy_erases_samples() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        app.update(Update { reading: reading(), seconds: 1., notice: None });
        app.handle(Event::Key(Key::Commands));
        assert!(app.menu_labels().contains(&ENGLISH.health));
        app.handle(Event::Key(Key::Escape));
        app.show_settings();
        assert!(app.page().unwrap().area_of(Action::Health).is_some());
        assert_eq!(app.act(Action::Health), Response::Redraw);
        assert_eq!(app.health_summary().score, Some(85));
        assert_eq!(app.health_summary().vpn_bytes, 1_000_000);
        assert_eq!(app.act(Action::CopyHealth), Response::Copy);
        assert!(app.subject.contains("Network Doctor"));
        assert!(app.subject.contains("score = 85"));
        assert!(app.subject.contains("coverage = 3/7"));
        assert!(!app.subject.contains("8.8.8.8"));
        assert!(app.subject.lines().all(|l| l.len() < 64));
        for language in Language::ALL {
            app.language = language;
            app.render(560, 460, 1., true);
            let report = app.page().unwrap();
            for action in [Action::TestConnection, Action::OpenQuality, Action::Events, Action::PublicIp] {
                assert!(report.area_of(action).is_some());
            }
            assert!(report.area_of(Action::TestSpeed).is_none());
            assert!(report.area_of(Action::CheckIp).is_none());
            assert!(report.parts.iter().any(|part| matches!(&part.shape, Shape::HistoryChart(_))));
        }
        assert!(matches!(app.diagnostics, IpCheck::Idle));
        assert!(!app.settings.monitor_outages);
        assert!(app.ip.iter().all(|check| matches!(check, IpCheck::Idle)));
        app.act(Action::Privacy(true));
        assert_eq!(app.act(Action::CopyHealth), Response::Nothing);
        assert_eq!(app.act(Action::Health), Response::Nothing);
        assert_eq!(app.act(Action::TestConnection), Response::Nothing);
        assert!(app.page().unwrap().area_of(Action::TestConnection).is_none());
        app.update(Update { reading: reading(), seconds: 1., notice: None });
        app.act(Action::Privacy(false));
        assert_eq!(app.health_summary().score, None);
        assert_eq!(app.health.compare(Moment::default()).all.latency(), None);
        app.host.remote = Some("remote".into());
        app.show_settings();
        assert!(app.page().unwrap().area_of(Action::Health).is_none());
        assert_eq!(app.act(Action::Health), Response::Nothing);
    }

    #[test]
    fn overview_links_open_the_right_screens_without_starting_a_test() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        for action in [Action::PublicIp, Action::Events, Action::OpenQuality] {
            app.act(Action::Health);
            app.render(560, 460, 1., true);
            let page = app.page().unwrap();
            assert!(
                page.parts
                    .iter()
                    .any(|p| matches!(&p.shape, Shape::Label(s) if s == ENGLISH.health_unobserved))
            );
            assert!(
                page.parts.iter().any(|p| matches!(&p.shape, Shape::Help(s) if s == ENGLISH.waiting_for_tcp))
            );
            assert!(matches!(app.act(Action::TestSpeed), Response::Nothing));
            let rect = page.area_of(action).unwrap();
            let visible = app.layout().page();
            app.scroll_page((rect.y - visible.y - visible.h / 2.).max(0.));
            app.render(560, 460, 1., true);
            let scroll = app.page.as_ref().unwrap().scroll;
            app.handle(Event::Click(rect.x + rect.w / 2., rect.y + rect.h / 2. - scroll));
            if action == Action::OpenQuality {
                assert!(app.page.is_none());
                assert_eq!(app.view, View::Quality);
            } else {
                let open = app.page.as_ref().unwrap();
                assert_eq!(open.report, Some(action));
                assert!(open.speed_test.is_none());
            }
            assert!(matches!(app.diagnostics, IpCheck::Idle));
            assert!(app.ip.iter().all(|check| matches!(check, IpCheck::Idle)));
            assert!(!app.settings.monitor_outages);
        }
    }

    #[test]
    fn uptime_uses_monitored_seconds_within_calendar_days_and_excludes_future_records() {
        let date = |day| Date { day, ..Date::default() };
        let host = Host {
            now: || Moment { date: Date { day: 8, ..Date::default() }, seconds: 12 },
            ..Host::default()
        };
        let mut app = App::new(Font::system().unwrap(), host);
        app.act(Action::Health);
        app.outages.days.insert(date(1), Day { observed: 300, down: 300 });
        app.outages.days.insert(date(9), Day { observed: 300, down: 300 });
        assert!(app.health_uptime(7).is_none());
        app.outages.days.insert(date(2), Day { observed: 90, down: 30 });
        assert!(app.health_uptime(1).is_none());
        app.outages.days.insert(date(8), Day { observed: 10, down: 0 });
        let week = app.health_uptime(7).unwrap();
        assert_eq!((week.down, week.observed), (30, 100));
        app.speeds.record(Speed { download: Some(1000.), ..Speed::default() }, (app.host.now)());
        app.render(860, 640, 1., true);
        let page = app.page().unwrap();
        for text in ["70.00%", "100.00%", "00:00:30", "00:01:40", &app.units().rate(1000.)] {
            assert!(
                page.parts.iter().any(|p| matches!(&p.shape, Shape::Help(s) if s.contains(text))),
                "{text}"
            );
        }
        app.sharing = true;
        assert!(app.health_uptime(7).is_none());
        assert!(app.page().unwrap().actions().is_empty());
        app.sharing = false;
        app.act(Action::Privacy(true));
        assert!(app.health_uptime(7).is_none());
        assert!(app.page().unwrap().actions().is_empty());
    }

    #[test]
    fn diagnosis_reports_live_loss_and_independent_failures_without_inventing_measurements() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        let mut sample = reading();
        sample.apps[0].quality = Quality::new(0.01, 0.001, 90_000, sample.apps[0].traffic);
        sample.complete = true;
        app.update(Update { reading: sample, seconds: 1., notice: None });
        let mut summary = app.health_summary();
        assert!(app.live.diagnosis.finding().is_problem());
        let problem = notes::finding_text(app.live.diagnosis.finding(), &ENGLISH, &app.units());
        assert_eq!(diagnosis(&app, &summary), problem);
        summary.online = Some(false);
        summary.dns_failed = true;
        let text = diagnosis(&app, &summary);
        for fact in [ENGLISH.outage_down, ENGLISH.outage_dns_failed, &problem] {
            assert!(text.contains(fact));
        }
        app.host.now = || Moment { seconds: 60, ..Moment::default() };
        assert_eq!(diagnosis(&app, &app.health_summary()), ENGLISH.waiting_for_tcp);
    }

    #[test]
    fn fresh_gateway_and_dns_results_expire_even_without_an_update() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        app.update(Update { reading: reading(), seconds: 1., notice: None });
        let at = Moment::default();
        let test =
            Diagnostics { latency: Some(0.005), loss: Some(0.), dns: Some(0.55), ..Diagnostics::default() };
        app.diagnostics = IpCheck::Finished(Some(test), at);
        app.network = IpCheck::Finished(Some(Network { wifi_dbm: Some(-85), ..Network::default() }), at);
        let s = app.health_summary();
        assert_eq!(s.wifi, Some(-85));
        assert_eq!(s.score, Some(73));
        assert_eq!(s.delay(), Some(Delay::Beyond));
        let text = diagnosis(&app, &s);
        assert!(text.contains(ENGLISH.health_external));
        assert!(text.contains("550 ms"));
        app.host.now = || Moment { seconds: 60, ..Moment::default() };
        let s = app.health_summary();
        assert_eq!((s.score, s.dns, s.gateway, s.wifi), (None, None, None, None));
        assert_eq!(s.vpn_bytes, 0);
    }
}
