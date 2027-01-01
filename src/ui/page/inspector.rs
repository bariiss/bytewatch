//! Details for one app and endpoint. Read only the model behind the list,
//! including its paused state. Never start a lookup here.
use super::{Builder, PADDING, Rect, SMALL, Shape, TEXT, fill};
use crate::geo;
use crate::i18n::isolate;
use crate::model::{Remote, UNATTRIBUTED};
use crate::ui::{App, Notice, search::route_name, timestamp};

impl App {
    // Retain only the open endpoint, for the lifetime of this inspector page.
    // The OS does not report when a socket closes. Eviction means the record
    // is no longer tracked, not that a connection has necessarily ended.
    pub(in crate::ui) fn refresh_inspector(&mut self) {
        let Some(super::Action::Inspect(remote)) = self.page.as_ref().and_then(|p| p.report) else { return };
        let Some((id, traffic)) = self.selected.as_ref().and_then(|c| c.find(self.model())) else { return };
        if let Some(connection) = traffic.connections.get(&remote) {
            let last = Box::new((id, connection.clone()));
            if let Some(page) = &mut self.page {
                page.inspector = Some(last);
            }
        }
    }
}

impl Builder<'_> {
    pub(super) fn inspector(&mut self, app: &App, remote: Option<Remote>) {
        let t = app.texts();
        self.open_card(t.connected_to);
        let selected = app.selected.as_ref().and_then(|choice| choice.find(app.model()));
        let found = selected.as_ref().and_then(|(id, traffic)| Some((id, traffic.connections.get(&remote)?)));
        let stale = found.is_none();
        let cached = app.page.as_ref().and_then(|p| p.inspector.as_deref());
        let Some((id, connection)) = found.or_else(|| cached.map(|(id, c)| (id, c))) else {
            self.row(t.last_record, None, 0.);
            self.close_card();
            return;
        };
        let name = if id.name == UNATTRIBUTED { t.unattributed } else { &id.name };
        let name = match id.starters() {
            Some(via) => format!("{name} {}", fill(t.via, &[&via])),
            None => name.to_owned(),
        };
        self.detail(t.app, &name);
        if app.settings.privacy {
            self.detail(t.address, t.privacy_hidden);
        } else {
            if let Some(endpoint) = remote {
                self.detail(t.address, &endpoint.address.to_string());
                let port =
                    if endpoint.port == 0 { t.unknown_value.to_owned() } else { endpoint.port.to_string() };
                self.detail(t.port_number, &format!("{port} · {}", endpoint.protocol));
                self.detail(
                    t.site_name,
                    connection.site.as_deref().filter(|s| !s.is_empty()).unwrap_or(t.unknown_value),
                );
                let place = geo::place(endpoint.address);
                let network = if geo::is_local(endpoint.address) {
                    t.local_network
                } else {
                    place.network.map_or(t.unknown_value, |network| network.name)
                };
                let number = place.network.map(|network| format!("AS{}", network.number));
                self.detail(t.network_name, network);
                self.detail("ASN", number.as_deref().unwrap_or(t.unknown_value));
                self.detail(t.country_name, place.country.map_or(t.unknown_value, |c| c.name(app.language)));
            } else {
                self.detail(t.address, t.unknown_address);
                self.row(t.peer_unavailable, Some(t.peer_help), 0.);
                if !connection.udp_without_peer.is_zero() {
                    let bytes = app.units().bytes(connection.udp_without_peer.sum() as f64);
                    self.row(&format!("UDP · {bytes}"), Some(t.udp_peer_help), 0.);
                }
            }
            self.detail(t.last_route, connection.route.map_or(t.unknown_value, |r| route_name(r, t)));
        }
        self.close_card();

        self.open_card(t.traffic);
        if stale {
            self.row(t.last_record, None, 0.);
        } else if app.frozen.is_some() {
            self.row(t.paused_sample, None, 0.);
        } else if app.notice == Some(Notice::ConnectionLost) {
            self.row(t.connection_lost, None, 0.);
        }
        let units = app.units();
        for (label, rate, total) in [
            (t.download, connection.rate.rx, connection.total.rx),
            (t.upload, connection.rate.tx, connection.total.tx),
        ] {
            let (rate, total) = (units.rate(rate), units.bytes(total as f64));
            let value = if stale {
                total
            } else if app.language.is_rtl() {
                format!("{}    ·    {}", isolate(&rate), isolate(&total))
            } else {
                format!("{rate}    ·    {total}")
            };
            self.detail(label, &value);
        }
        self.detail(t.session_total, &units.bytes(connection.total.sum() as f64));
        self.close_card();

        self.open_card(t.observed_here);
        for (label, at) in [
            (t.first_seen, connection.observed.map(|p| p.0)),
            (t.last_seen, connection.observed.map(|p| p.1)),
        ] {
            let time = at.map(timestamp);
            self.detail(label, time.as_deref().unwrap_or(t.unknown_value));
        }
        self.close_card();
        if !app.settings.privacy && remote.is_some() {
            self.add(
                Rect::new(self.left + PADDING, self.y, self.width - 2. * PADDING, 20.),
                Shape::Help(geo::CREDIT.to_owned()),
                None,
            );
            self.y += 20.;
        }
    }

    /// Keep labels aligned. Put long values such as IPv6 addresses on their own line.
    pub(super) fn detail(&mut self, label: &str, value: &str) {
        let (x, inner) = (self.left + PADDING, self.width - 2. * PADDING);
        if self.parts.len() > self.card + 1 {
            self.add(Rect::new(x, self.y, inner, 1.), Shape::Line, None);
        }
        let column = (inner * 0.33).max(self.canvas.text_width(label, SMALL) + 12.);
        let below = self.canvas.text_width(value, TEXT) + column > inner;
        self.add(Rect::new(x, self.y, inner, 32.), Shape::Help(label.to_owned()), None);
        if below {
            self.y += 21.;
        }
        let offset = if below { 0. } else { column };
        let width = inner - offset;
        // A long site can be one unbroken word. Keep its suffix visible.
        let mut rest = value;
        while self.canvas.text_width(rest, TEXT) > width {
            let ends: Vec<_> = rest.char_indices().map(|(at, _)| at).collect();
            let count = ends.partition_point(|&end| self.canvas.text_width(&rest[..end], TEXT) <= width);
            if count < 2 {
                break;
            }
            let (line, tail) = rest.split_at(ends[count - 1]);
            self.add(Rect::new(x + offset, self.y, width, 32.), Shape::Label(line.into()), None);
            self.y += 18.;
            rest = tail;
        }
        self.add(Rect::new(x + offset, self.y, width, 32.), Shape::Label(rest.into()), None);
        self.y += 32.;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::Update;
    use crate::gfx::Font;
    use crate::i18n::{ENGLISH, Language};
    use crate::model::{AppId, Model, Owner, Protocol, Reading, Route, Traffic, Usage};
    use crate::quota::{Date, Moment};
    use crate::ui::{Choice, Event, Host, Key, Response, Target};
    use std::sync::Arc;

    fn sample() -> Usage {
        Usage {
            owner: Arc::new(Owner::from("mail")),
            remote: Some(Remote { address: [8, 8, 8, 8].into(), port: 443, protocol: Protocol::Tcp }),
            traffic: Traffic { rx: 200, tx: 42 },
            route: Some(Route::Vpn),
            ..Usage::default()
        }
    }

    fn at(day: u8, seconds: u32) -> Moment {
        Moment { date: Date { year: 2027, month: 1, day }, seconds }
    }

    fn reading(apps: Vec<Usage>) -> Reading {
        Reading { apps, complete: true, ..Reading::default() }
    }

    fn report(app: &App) -> Vec<String> {
        app.page()
            .unwrap()
            .parts
            .into_iter()
            .filter_map(|part| match part.shape {
                Shape::Label(text) | Shape::Help(text) | Shape::Title(text) => Some(text),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn times_follow_traffic_across_idle_samples_starters_and_reset() {
        let mut model = Model::default();
        let remote = sample().remote;
        let mut via = sample();
        let id = AppId { name: "mail".into(), via: vec!["script".into()] };
        Arc::make_mut(&mut via.owner).app = id.clone();
        let first = at(1, 86399);
        let last = at(2, 90);
        model.apply_at(reading(vec![via.clone()]), 0.5, Some(first));
        model.apply_at(reading(vec![sample()]), 1., Some(at(2, 2)));
        model.apply_at(reading(vec![sample()]), 5., Some(last));
        via.traffic = Traffic::default();
        model.apply_at(reading(vec![via]), 1., Some(at(2, 100)));
        assert_eq!(model.apps[&id].connections[&remote].observed, Some((first, first)));
        let choice = Choice::from("mail");
        let (_, merged) = choice.find(&model).unwrap();
        let endpoint = &merged.connections[&remote];
        assert_eq!(endpoint.observed, Some((first, last)));
        assert_eq!(endpoint.total.rx, 600);
        assert_eq!(endpoint.rate.rx, 0.);
        model.reset();
        assert!(choice.find(&model).is_none());
    }

    #[test]
    fn enter_tracks_the_endpoint_after_resort_and_respects_pause_and_eviction() {
        let host = Host { now: || at(1, 3661), ..Host::default() };
        let mut app = App::new(Font::system().unwrap(), host);
        let mut usage = sample();
        let mut first_reading = reading(vec![usage.clone()]);
        first_reading.sites.push(([8, 8, 8, 8].into(), "dns.google".into()));
        app.update(Update { reading: first_reading, seconds: 2., notice: None });
        app.select(Some("mail".into()));
        app.render(560, 460, 1., true);
        app.handle(Event::Key(Key::Down));
        assert_eq!(app.handle(Event::Key(Key::Enter)), Response::Redraw);
        let rows = report(&app);
        for field in [
            "8.8.8.8",
            "443 · TCP",
            "dns.google",
            "AS15169",
            "United States",
            ENGLISH.vpn,
            "2027-01-01 01:01:01",
        ] {
            assert!(rows.iter().any(|s| s == field), "missing expected inspector field");
        }
        assert!(rows.iter().any(|s| s.contains("100 B/s") && s.contains("200 B")));
        assert!(rows.iter().any(|s| s.contains("21 B/s") && s.contains("42 B")));
        app.frozen = Some(app.live.clone());
        usage.remote.as_mut().unwrap().port = 80;
        usage.traffic.tx = 10_000;
        app.update(Update { reading: reading(vec![usage]), seconds: 1., notice: None });
        assert!(report(&app).contains(&ENGLISH.paused_sample.to_owned()));
        app.frozen = None;
        assert_eq!(app.chosen().unwrap().0, 1);
        assert!(report(&app).iter().any(|v| v == "443 · TCP"));
        app.live.apps.get_mut(&"mail".into()).unwrap().connections.remove(&sample().remote);
        let cached = report(&app);
        assert!(cached.iter().any(|s| s == ENGLISH.last_record));
        assert!(cached.iter().any(|s| s == "443 · TCP"));
        assert!(!cached.iter().any(|s| s.contains("B/s")));
        app.settings.privacy = true;
        assert!(!report(&app).iter().any(|v| v.contains("8.8.8.8")));
        app.handle(Event::Key(Key::Escape));
        assert!(app.page.is_none());
    }

    #[test]
    fn remote_privacy_and_missing_names_never_expose_inferred_data() {
        let mut app = App::new(Font::system().unwrap(), Host::default().watching("remote", false));
        let usage = sample();
        let remote = usage.remote;
        app.update(Update { reading: reading(vec![usage]), seconds: 1., notice: None });
        app.select(Some("mail".into()));
        app.open(Target::Connection(remote));
        let rows = report(&app);
        assert!(rows.windows(2).any(|pair| pair == [ENGLISH.site_name, ENGLISH.unknown_value]));
        assert!(rows.iter().any(|v| v == ENGLISH.observed_here));
        app.live.name_sites(&[([8, 8, 8, 8].into(), "private.example".into())]);
        assert!(report(&app).iter().any(|v| v == "private.example"));
        app.notice = Some(Notice::ConnectionLost);
        assert!(report(&app).iter().any(|v| v == ENGLISH.connection_lost));
        app.settings.privacy = true;
        let visible = report(&app).join(" ");
        assert!(visible.contains(ENGLISH.privacy_hidden));
        for secret in ["8.8.8.8", "TCP", "AS15169", "Google", "United States", ENGLISH.vpn, "private.example"]
        {
            assert!(!visible.contains(secret), "privacy mode exposed a connection detail");
        }
        assert!(app.items(&Target::Connection(remote)).is_empty());
    }

    #[test]
    fn missing_udp_is_a_subset_of_the_total_and_stays_private() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        let udp = Usage { remote: None, udp_without_peer: sample().traffic, ..sample() };
        let other = Usage { remote: None, ..sample() };
        app.update(Update {
            reading: reading(vec![udp.clone(), other, sample()]),
            seconds: 1.,
            notice: None,
        });
        app.update(Update { reading: reading(vec![udp]), seconds: 1., notice: None });
        app.select(Some("mail".into()));
        let (_, traffic) = app.selected.as_ref().unwrap().find(app.model()).unwrap();
        let row = &traffic.connections[&None];
        assert_eq!(row.total, Traffic { rx: 600, tx: 126 });
        assert_eq!(row.udp_without_peer, Traffic { rx: 400, tx: 84 });
        assert_eq!(traffic.connections[&sample().remote].total, sample().traffic);
        app.open(Target::Connection(None));
        for language in Language::ALL {
            app.language = language;
            app.render(560, 460, 1., false);
            let rows = report(&app);
            assert!(rows.iter().any(|s| s == language.texts().peer_unavailable));
            assert!(rows.iter().any(|s| s == &format!("UDP · {}", app.units().bytes(484.))));
        }
        app.settings.privacy = true;
        assert!(!report(&app).join(" ").contains("UDP"));
    }

    #[test]
    fn local_ipv6_and_unknown_endpoints_render_in_all_languages() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        let remote = Remote {
            address: "fd00:1234:3456:abcd:7654:1234:abcd:9876".parse().unwrap(),
            port: 53,
            protocol: Protocol::Udp,
        };
        let apps =
            vec![Usage { remote: Some(remote), route: None, ..sample() }, Usage { remote: None, ..sample() }];
        app.update(Update { reading: reading(apps), seconds: 1., notice: None });
        app.select(Some("mail".into()));
        app.open(Target::Connection(None));
        assert!(report(&app).iter().any(|s| s == ENGLISH.unknown_address));
        assert!(report(&app).iter().any(|s| s == ENGLISH.peer_unavailable));
        assert!(!report(&app).join(" ").contains("UDP"));
        app.handle(Event::Key(Key::Escape));
        app.open(Target::Connection(Some(remote)));
        let site = format!("{}example.com", "long-label.".repeat(18));
        app.live.name_sites(&[(remote.address, site.clone())]);
        for language in Language::ALL {
            app.language = language;
            app.render(560, 460, 1., false);
            let rows = report(&app);
            assert!(rows.iter().any(|s| s == language.texts().local_network));
            assert!(rows.iter().any(|s| s == "53 · UDP"));
            assert!(rows.contains(&remote.address.to_string()));
            assert!(rows.concat().contains(&site));
            app.handle(Event::Scroll(2000.));
            app.render(560, 460, 1., true);
        }
    }
}
