//! A live local report. Only the existing, explicitly labelled test can
//! initiate a gateway ping or DNS lookup here.
use super::{Action, Builder, PADDING, Rect, Shape, fill};
use crate::i18n::isolate;
use crate::ui::health::{Delay, ROUTES};
use crate::ui::{App, IpCheck, search::route_name, timestamp};

impl Builder<'_> {
    pub(super) fn health_report(&mut self, app: &App) {
        let t = app.texts();
        if app.settings.privacy || app.is_remote() {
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
        let explanation =
            if s.latency.is_some() && s.score.is_none() { t.health_wait } else { t.health_score };
        for line in self.canvas.wrap(explanation, super::SMALL, inner) {
            self.add(Rect::new(self.left + PADDING, self.y, inner, 16.), Shape::Help(line), None);
            self.y += 16.;
        }
        self.y += 8.;
        self.button(t.health, None, t.copy_anonymous, Action::CopyHealth);
        self.close_card();

        self.open_card(t.test_connection);
        let on = app.settings.monitor_outages;
        self.toggle(t.outage_watch, Some(t.outage_help), on, Action::MonitorOutages(!on));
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
        self.close_card();

        self.open_card(t.quality);
        if s.latency.is_none() {
            self.row(t.waiting_for_tcp, None, 0.);
        }
        if let Some(reason) = s.delay() {
            let help = match reason {
                Delay::Gateway => t.health_local,
                Delay::Beyond => t.health_external,
            };
            self.row(&format!("{} · TCP", t.gateway), Some(help), 0.);
        }
        let p = &s.penalties;
        let status = match s.online {
            Some(true) => t.health_reachable,
            Some(false) => t.outage_down,
            None => t.not_checked,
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
        self.detail(t.vpn, if s.vpn { t.event_vpn } else { t.no_latency });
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
    use crate::quota::Moment;
    use crate::ui::{Diagnostics, Event, Host, Key, Network, Response};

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
        assert!(app.health_summary().vpn);
        assert_eq!(app.act(Action::CopyHealth), Response::Copy);
        assert!(app.subject.contains("score = 85"));
        assert!(app.subject.contains("coverage = 3/7"));
        assert!(!app.subject.contains("8.8.8.8"));
        assert!(app.subject.lines().all(|l| l.len() < 64));
        for language in Language::ALL {
            app.language = language;
            app.render(560, 460, 1., true);
            let report = app.page().unwrap();
            assert!(report.area_of(Action::TestConnection).is_some());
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
        app.host.now = || Moment { seconds: 60, ..Moment::default() };
        let s = app.health_summary();
        assert_eq!((s.score, s.dns, s.gateway, s.wifi), (None, None, None, None));
        assert!(!s.vpn);
    }
}
