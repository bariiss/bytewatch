use super::*;
use crate::gfx::Font;
use crate::i18n::Language;
use crate::model::{AppId, Owner, Usage};
use crate::ui::{Action, Host};
use trace::{Hop, State};

fn at(seconds: u32) -> Moment {
    Moment { seconds, ..Moment::default() }
}

fn sample() -> Reading {
    let mut apps = Vec::new();
    for (via, rx) in [(vec![], 15), (vec!["Launcher".to_owned()], 42)] {
        let app = AppId { name: "Mail".to_owned(), via };
        apps.push(Usage {
            owner: std::sync::Arc::new(Owner { app, ..Owner::default() }),
            remote: Some(Remote { address: [8, 8, 8, 8].into(), protocol: Protocol::Tcp, port: 443 }),
            traffic: Traffic { rx, tx: 100 },
            route: Some(Route::WiFi),
            ..Usage::default()
        });
    }
    Reading { apps, complete: true, ..Reading::default() }
}

fn button(app: &App, control: Control) -> Rect {
    app.links.iter().find(|(_, link)| *link == Link::StreamButton(control.clone())).unwrap().0
}

#[test]
fn mapped_peers_share_one_card_and_keep_all_filtered_ports() {
    let mut app = App::new(Font::system().unwrap(), Host::default());
    app.language = Language::English;
    app.open_stream();
    let mut reading = sample();
    let peer = reading.apps[1].remote.as_mut().unwrap();
    peer.address = "::ffff:8.8.8.8".parse().unwrap();
    peer.port = 8080;
    app.record_stream(at(1), &reading, 1.);
    let ip = [8, 8, 8, 8].into();
    let s = app.stream.as_mut().unwrap();
    s.grouping = LogMode::Apps;
    s.expanded = Some("Mail".to_owned());
    let entries = s.filtered(app.language).0;
    let rows = s.rows(&entries);
    let [LogRow::App { ips: 1, .. }, LogRow::Peer(p)] = rows.as_slice() else {
        panic!("expected a single address for both representations");
    };
    assert_eq!(p.ip, ip);
    assert_eq!(p.traffic, Traffic { rx: 57, tx: 200 });
    assert_eq!(p.ports.len(), 2);
    s.query = "8080".to_owned();
    app.render(800, 650, 1., true);
    let row = button(&app, Control::Inspect("Mail".into(), ip));
    app.handle(Event::Click(row.x + 1., row.y + 1.));
    app.render(800, 650, 1., true);
    assert!(app.stream.as_ref().unwrap().inspecting());
    assert!(app.links.iter().any(|(_, l)| *l == Link::StreamButton(Control::Probe)));
}

#[test]
fn replay_card_stays_local_and_returns_to_the_same_minute() {
    let mut app = App::new(Font::system().unwrap(), Host::default());
    app.language = Language::English;
    app.act(Action::Travel);
    app.act(Action::TravelDays(1));
    for seconds in [3600, 3780] {
        app.record_travel(&sample(), at(seconds));
    }
    app.open_travel_interval(3600, 3660, Some("Mail"));
    app.act(Action::TravelReplay);
    app.render(1100, 650, 1., true);
    let row = button(&app, Control::Inspect("Mail".into(), [8, 8, 8, 8].into()));
    app.handle(Event::Click(row.x + 1., row.y + 1.));
    for width in [1100, 560] {
        app.render(width, 650, 1., true);
        assert!(app.stream.as_ref().unwrap().inspecting());
        assert!(!app.links.iter().any(|(_, l)| *l == Link::StreamButton(Control::Probe)));
    }
    let later = Instant::now() + Duration::from_secs(10);
    app.stream.as_mut().unwrap().animate(later, false);
    app.handle(Event::Key(Key::Escape));
    let s = app.stream.as_mut().unwrap();
    s.animate(later, false);
    assert_eq!(s.minute, Some(3600));
    s.animate(later + Duration::from_secs(1), false);
    assert_eq!(s.minute, Some(3660));
    assert!(s.filtered(app.language).0.is_empty());
}

#[test]
fn latest_sample_rates_are_independent_of_wall_clock_resolution() {
    let mut s = Stream::default();
    let reading = sample();
    s.record(at(42), &reading, 0.5);
    s.record(at(42), &reading, 0.5);
    let flow = s.filtered(Language::English).1[0].1;
    assert_eq!(flow.total.rx, 114);
    assert_eq!(flow.rate.rx, 114.);
    s.record(at(42), &Reading::default(), 0.5);
    let flow = s.filtered(Language::English).1[0].1;
    assert_eq!(flow.total.rx, 114);
    assert_eq!(flow.rate.rx, 0.);
}

#[test]
fn timeline_drag_includes_gaps_and_preserves_the_hour_and_report() {
    for lang in [Language::Turkish, Language::Arabic] {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        app.act(Action::Travel);
        app.act(Action::TravelDays(1));
        for seconds in [3600, 3780] {
            app.record_travel(&sample(), at(seconds));
        }
        app.open_travel_interval(3600, 3660, Some("Mail"));
        assert_eq!(app.act(Action::TravelReplay), Response::Redraw);
        app.language = lang;
        app.render(560, 460, 1., true);
        let track = button(&app, Control::Seek);
        let time = Instant::now();
        let s = app.stream.as_mut().unwrap();
        assert_eq!(s.minute_slots()[..4], [true, false, false, true]);
        s.animate(time + Duration::from_secs(1), false);
        assert_eq!(s.minute, Some(3660));
        assert!(s.filtered(lang).1.is_empty());
        let x = |i: f32| {
            let x = track.x + track.w * (i + 0.5) / 60.;
            if lang == Language::Arabic { 560. - x } else { x }
        };
        let y = track.y + track.h / 2.;
        app.handle(Event::Press(x(3.), y));
        let s = app.stream.as_ref().unwrap();
        assert_eq!(s.minute, Some(3780));
        assert!(!s.playing && !s.filtered(lang).0.is_empty());
        app.handle(Event::PointerMoved(x(1.), y));
        assert_eq!(app.stream.as_ref().unwrap().minute, Some(3660));
        app.handle(Event::Lift(x(61.), y));
        app.handle(Event::PointerMoved(x(0.), y));
        assert_eq!(app.stream.as_ref().unwrap().minute, Some(7140));
        app.handle(Event::Key(Key::Space));
        assert_eq!(app.stream.as_ref().unwrap().minute, Some(3600));
        app.handle(Event::Key(if lang == Language::Arabic { Key::Left } else { Key::Right }));
        assert_eq!(app.stream.as_ref().unwrap().minute, Some(3780));
        app.handle(Event::Key(Key::Escape));
        assert_eq!(app.page.as_ref().unwrap().travel.app.as_deref(), Some("Mail"));
    }
}

#[test]
fn buffer_is_opt_in_expires_and_preserves_launch_scope() {
    let host = Host { now: || at(120), ..Host::default() };
    let mut app = App::new(Font::system().unwrap(), host);
    let reading = sample();
    app.record_stream(at(119), &reading, 1.);
    assert!(app.map_buffer.is_none());
    app.act(Action::MapBuffer(true));
    app.record_stream(at(60), &reading, 1.);
    app.record_stream(at(61), &reading, 1.);
    app.selected = Some(Choice::Way(reading.apps[1].owner.app.clone()));
    app.open_stream();
    let s = app.stream.as_ref().unwrap();
    assert_eq!(s.records.len(), 1);
    assert_eq!(s.records[0].traffic.rx, 42);
    app.render(800, 640, 1., true);
    let clear = button(&app, Control::Clear);
    app.handle(Event::Click(clear.x + 1., clear.y + 1.));
    assert!(app.map_buffer.is_none() && app.stream.as_ref().unwrap().records.is_empty());
    app.record_stream(at(120), &reading, 1.);
    app.handle(Event::Key(Key::ScreenSharing));
    assert!(app.map_buffer.is_none() && app.stream.is_none());
    app.record_stream(at(121), &reading, 1.);
    assert!(app.map_buffer.is_none());
    app.handle(Event::Key(Key::ScreenSharing));
    app.record_stream(at(122), &reading, 1.);
    assert!(app.map_buffer.is_some());
    app.act(Action::Privacy(true));
    app.record_stream(at(123), &reading, 1.);
    assert!(app.map_buffer.is_none());
}

#[test]
fn trace_comparison_uses_only_replies_for_the_same_target_and_ttl() {
    let mut s = Stream::default();
    let target = [8, 8, 8, 8].into();
    let mut tr = Trace::new(target);
    let first = Hop { number: 1, address: Some([1, 1, 1, 1].into()), ms: Some(1.), unreachable: false };
    let gap = Hop { number: 2, address: None, ms: None, unreachable: false };
    tr.hops = vec![first, gap];
    tr.state = State::Incomplete;
    s.trace = Some(tr);
    s.remember_route();
    let previous = s.previous_hops("::ffff:8.8.8.8".parse().unwrap()).unwrap();
    assert!(s.previous_hops([8, 8, 4, 4].into()).is_none());
    assert_eq!(changed_reply(previous, &Hop { ms: Some(99.), ..first }), None);
    assert_eq!(changed_reply(previous, &Hop { number: 2, ..first }), None);
    assert_eq!(changed_reply(previous, &Hop { number: 1, ..gap }), None);
    assert_eq!(changed_reply(previous, &Hop { address: Some(target), ..first }), first.address);
    s.trace.as_mut().unwrap().hops = vec![gap];
    s.remember_route();
    assert_eq!(s.previous_hops(target).unwrap(), [first, gap]);
    for i in 1..=ROUTE_LIMIT {
        let mut tr = Trace::new([9, 9, 9, i as u8].into());
        tr.state = State::Reached;
        tr.hops.push(Hop { address: Some(tr.target), ..first });
        s.trace = Some(tr);
        s.remember_route();
    }
    assert_eq!(s.routes.len(), ROUTE_LIMIT);
    assert!(s.previous_hops(target).is_none());
}

#[test]
fn peer_panel_moves_to_the_side_without_starting_a_probe() {
    let mut app = App::new(Font::system().unwrap(), Host::default());
    app.language = Language::English;
    app.open_stream();
    let mut reading = sample();
    let other = [1, 1, 1, 1].into();
    reading.apps[1].remote.as_mut().unwrap().address = other;
    app.record_stream(at(0), &reading, 1.);
    app.render(1100, 650, 1., true);
    let row = button(&app, Control::Inspect("Mail".into(), [8, 8, 8, 8].into()));
    app.handle(Event::Click(row.x + 1., row.y + 1.));
    app.render(1100, 650, 1., true);
    assert!(button(&app, Control::Back).x > 600.);
    let row = button(&app, Control::Inspect("Mail".into(), other));
    app.handle(Event::Click(row.x + 1., row.y + 1.));
    assert_eq!(app.stream.as_ref().unwrap().trace.as_ref().unwrap().target, other);
    app.render(560, 460, 1., true);
    assert!(button(&app, Control::Back).x < 100.);
    assert_eq!(app.links.len(), 2);
    assert!(app.stream.as_ref().unwrap().inspecting());
    app.handle(Event::Key(Key::Escape));
    assert!(app.stream.as_ref().unwrap().trace.is_none());
}
