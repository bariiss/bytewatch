//! Traffic map overlay and its separate, local-only measurement log.
use super::{
    Align, Color, Destination, Field, Frame, Link, MapView, Rect, bold, destination_name, route_name,
};
use crate::ui::stream::{self, Control, Entry, LINE, Layer, Stream};
use crate::{
    geo,
    platform::trace::{self, State},
};

impl Frame<'_> {
    fn chip(&mut self, area: Rect, text: &str, selected: bool, link: Link) {
        let t = self.theme;
        let fill = if selected {
            t.accent
        } else if self.hovers(area) {
            t.grid
        } else {
            t.raised
        };
        self.canvas.rounded_rect(area, area.h / 2., fill, 1.);
        let title = self.canvas.elide(text, 12., area.w - 12.);
        self.label(
            &title,
            (area.x + area.w / 2., area.y + area.h / 2.),
            12.,
            if selected { t.on_accent } else { t.text },
            Align::Center,
        );
        self.links.push((area, link));
    }

    pub(in crate::ui) fn layer_controls(&mut self, layer: Layer) {
        let plot = self.layout.plot;
        let t = self.texts;
        let w = if plot.h < 74. {
            let right = self.direction_track(self.zoom_track(self.country_switch_areas().0)).x;
            ((right - 28.) / 2.).clamp(45., 116.)
        } else {
            116.
        };
        let toggle = Rect::new(16., plot.y + 8., w, 28.);
        let open = if plot.h < 74. {
            Rect { x: toggle.right() + 6., ..toggle }
        } else {
            Rect { y: toggle.bottom() + 6., ..toggle }
        };
        self.chip(toggle, t.paths, layer.enabled, Link::Paths);
        self.chip(open, t.flow_map, false, Link::OpenStream);
        if layer.enabled && plot.h >= 102. {
            let caption = layer.exit.map_or(t.this_computer, |c| c.name(self.language));
            let caption = self.canvas.elide(caption, 11., 94.);
            self.label(&caption, (109., plot.bottom() - 17.), 11., self.theme.text, Align::Right);
        }
    }

    pub(in crate::ui) fn stream_screen(&mut self, s: &mut Stream, layer: Layer, checking: bool) {
        let (t, theme) = (self.texts, self.theme);
        let width = self.layout.width;
        let plot = stream::plot(self.layout);
        self.layout.plot = plot;
        if s.trace.is_some() {
            self.trace_screen(s);
            return;
        }
        let title = if let Some(scope) = &s.scope {
            format!("{} · {}", t.flow_map, scope.name())
        } else {
            t.flow_map.to_owned()
        };
        self.page_toolbar(
            &title,
            t.done,
            Some(Field { text: &s.query, hint: t.search_connections, active: s.editing }),
        );
        let done = self.layout.done_button(self.button_width(t.done));
        self.links.push((done, Link::StreamButton(Control::Done)));
        let field = self.layout.settings_search(done.w);
        self.links.push((field, Link::StreamButton(Control::Search)));
        if !s.query.is_empty() {
            self.links.push((
                Rect::new(field.right() - field.h, field.y, field.h, field.h),
                Link::StreamButton(Control::Erase),
            ));
        }

        let (entries, flows) = s.filtered(self.language);
        let direction = s.direction;
        let sum = flows.iter().map(|(_, f)| direction.bytes(*f)).sum::<u64>();
        let view = MapView { zoom: s.zoom, direction, sum, layer: Some(layer) };
        let switch = self.country_switch_areas().0;
        let tools = self.direction_track(self.zoom_track(switch));
        let avoid = Rect::new(switch.x, switch.y, switch.w, tools.bottom() - switch.y);
        let avoid = if self.canvas.mirror { self.canvas.flip(avoid) } else { avoid };
        self.cursor = None;
        self.canvas.rounded_rect(Rect::new(10., plot.y, width - 20., plot.h), 16., theme.sheet, 1.);
        let hover = self
            .pointer
            .filter(|p| p.1 >= plot.bottom() + 44. && p.1 < self.layout.footer.y)
            .and_then(|p| entries.get(((p.1 - plot.bottom() - 44. + s.scroll) / LINE) as usize))
            .and_then(|e| flows.iter().position(|(d, _)| *d == e.destination));
        let map = self.destination_map(&flows, view, hover, avoid, s.cables());
        self.cable_controls(s);
        self.zoom_controls(s.zoom.factor);
        self.direction_controls(direction);
        let sum = self.units.bytes(sum as f64);
        self.label(&sum, (switch.x + switch.w / 2., switch.y + 15.), bold(14.), theme.text, Align::Center);
        let src = layer
            .exit
            .map_or(if layer.missing { t.unknown_value } else { t.this_computer }, |c| c.name(self.language));
        self.label(t.flow_exit, (25., plot.y + 21.), 11., theme.muted, Align::Left);
        let src = self.canvas.elide(src, bold(13.), 120.);
        self.label(&src, (25., plot.y + 41.), bold(13.), theme.text, Align::Left);
        let action = if checking {
            t.checking
        } else if layer.exit.is_some() {
            t.refresh_ip
        } else {
            t.check_ip
        };
        self.chip(
            Rect::new(20., plot.y + 56., 126., 27.),
            action,
            false,
            Link::StreamButton(Control::Locate),
        );
        if layer.exit.is_none() {
            let device = self.canvas.elide(t.this_computer, 11., 94.);
            self.label(&device, (109., plot.bottom() - 17.), 11., theme.text, Align::Right);
        }
        let y = plot.bottom() + 22.;
        self.canvas.circle((24., y), 4., if s.paused { theme.upload } else { theme.good });
        let live = if s.paused { t.pause_processes } else { t.flow_live };
        let status = format!(
            "{} · {}{}",
            live,
            entries.len(),
            if s.limited && s.query.is_empty() && s.country.is_none() { "+" } else { "" }
        );
        let status = self.canvas.elide(&status, bold(13.), 120.);
        self.label(&status, (35., y), bold(13.), theme.text, Align::Left);
        if let Some(c) = s.country {
            self.chip(
                Rect::new(163., y - 14., (width - 405.).min(220.), 28.),
                &format!("×  {}", c.name(self.language)),
                true,
                Link::StreamButton(Control::Unfilter),
            );
        }
        self.chip(
            Rect::new(width - 228., y - 14., 112., 28.),
            if s.paused { t.flow_resume } else { t.pause_processes },
            s.paused,
            Link::StreamButton(Control::Pause),
        );
        self.chip(
            Rect::new(width - 109., y - 14., 92., 28.),
            t.flow_clear,
            false,
            Link::StreamButton(Control::Clear),
        );
        let top = y + 22.;
        let list = Rect::new(10., top, width - 20., (self.layout.footer.y - top).max(0.));
        self.canvas.rounded_rect(list, 14., theme.sheet, 1.);
        let maximum = (entries.len() as f32 * LINE - list.h).max(0.);
        let scroll = s.scroll.clamp(0., maximum);
        if entries.is_empty() {
            let message = if s.query.is_empty() {
                t.no_traffic_yet.to_owned()
            } else {
                super::fill(t.nothing_matches, &[&s.query])
            };
            let message = self.canvas.elide(&message, 13., list.w - 24.);
            self.label(&message, (width / 2., top + list.h / 2.), 13., theme.muted, Align::Center);
        }
        self.canvas.clip(list);
        let first = (scroll / LINE) as usize;
        let hovered = map.hovered.and_then(|i| flows.get(i)).map(|(d, _)| *d);
        for (index, e) in entries.iter().enumerate().skip(first).take((list.h / LINE).ceil() as usize + 1) {
            let line = Rect::new(list.x, top + index as f32 * LINE - scroll, list.w, LINE);
            let ip = e.remote.map(|p| p.address).filter(|&ip| trace::allowed(ip));
            self.stream_row(line, e, hovered == Some(e.destination), ip.is_some());
            if let Some(ip) = ip {
                let y = line.y.max(top);
                let h = line.bottom().min(list.bottom()) - y;
                if h > 0. {
                    self.links
                        .push((Rect::new(list.x, y, list.w, h), Link::StreamButton(Control::Inspect(ip))));
                }
            }
        }
        self.canvas.clip_none();
        self.scrollbar(list, maximum, scroll);
        s.scroll = scroll;
        let hint = self.canvas.elide(if s.fiber { Self::credit(s) } else { t.flow_help }, 11.5, width - 28.);
        self.label(&hint, (width / 2., self.layout.footer.y + 18.), 11.5, theme.muted, Align::Center);
        if s.confirm {
            self.links.clear();
            self.canvas.rect(Rect::new(0., 0., width, self.layout.footer.bottom()), theme.surface, 0.82);
            let w = 440f32.min(width - 32.);
            let lines = self.canvas.wrap(t.ip_help, 13., w - 40.);
            let h = 104. + lines.len() as f32 * 19.;
            let card = Rect::new((width - w) / 2., (self.layout.footer.bottom() - h) / 2., w, h);
            self.card(card, 18.);
            self.label(t.my_ip, (card.x + 20., card.y + 25.), bold(16.), theme.text, Align::Left);
            for (i, line) in lines.iter().enumerate() {
                self.label(
                    line,
                    (card.x + 20., card.y + 54. + 19. * i as f32),
                    13.,
                    theme.muted,
                    Align::Left,
                );
            }
            let half = (card.w - 48.) / 2.;
            self.chip(
                Rect::new(card.x + 20., card.bottom() - 46., half, 30.),
                t.cancel,
                false,
                Link::StreamButton(Control::Cancel),
            );
            self.chip(
                Rect::new(card.x + 28. + half, card.bottom() - 46., half, 30.),
                t.check_ip,
                true,
                Link::StreamButton(Control::Confirm),
            );
        }
    }

    fn stream_row(&mut self, r: Rect, e: &Entry, focused: bool, can_trace: bool) {
        let theme = self.theme;
        let (w, y) = (r.w, r.y + LINE / 2.);
        if focused || self.hovers(r) {
            self.canvas.rounded_rect(r, 9., if focused { theme.tint } else { theme.raised }, 1.);
        }
        self.canvas.rect(Rect::new(r.x + 12., r.bottom() - 0.5, w - 24., 0.5), theme.grid, 0.7);
        let at = e.at.seconds;
        let time = format!("{:02}:{:02}:{:02}", at / 3600, at / 60 % 60, at % 60);
        self.label(&time, (r.x + 12., y), 11.5, theme.muted, Align::Left);
        let app_x = r.x + 83.;
        let app_w = (w * 0.23).clamp(94., 246.);
        let name = self.canvas.elide(self.app_name(&e.app), bold(12.5), app_w - 10.);
        self.label(&name, (app_x, y - 8.), bold(12.5), theme.text, Align::Left);
        let route = e.route.map_or(self.texts.unknown_value, |r| route_name(r, self.texts));
        let route = self.canvas.elide(route, 11., app_w - 10.);
        self.label(&route, (app_x, y + 8.), 11., theme.muted, Align::Left);
        let mut x = app_x + app_w;
        let right = r.right() - 38.;
        if can_trace {
            self.label(
                if self.canvas.mirror { "‹" } else { "›" },
                (r.right() - 18., y),
                bold(19.),
                theme.accent,
                Align::Center,
            );
        }
        if let Destination::Country(country) = e.destination {
            self.canvas.image(Rect::new(x, y - 7., 21., 14.), &country.flag());
        }
        x += 29.;
        let peer = e.remote.map_or_else(|| self.texts.unknown_address.to_owned(), |p| p.to_string());
        let country = destination_name(&e.destination, self.language);
        let room = right - x - 105.;
        let name = self.canvas.elide(country, bold(12.5), room);
        self.label(&name, (x, y - 8.), bold(12.5), theme.text, Align::Left);
        let peer = self.canvas.elide(&peer, 11.5, room);
        self.label(&peer, (x, y + 8.), 11.5, theme.muted, Align::Left);
        self.amount(right, y - 8., "↓", e.traffic.rx, theme.download);
        self.amount(right, y + 8., "↑", e.traffic.tx, theme.upload);
    }

    fn amount(&mut self, x: f32, y: f32, arrow: &str, value: u64, color: Color) {
        let label = format!("{arrow} {}", self.units.bytes(value as f64));
        self.label(&label, (x, y), 11.5, if value == 0 { self.theme.muted } else { color }, Align::Right);
    }
}

impl Frame<'_> {
    fn credit(s: &Stream) -> &'static str {
        match &s.extra {
            crate::ui::IpCheck::Finished(None, _) => "EMODnet · CC BY 4.0 · 2026-12 · ⚠ fiber.geojson",
            crate::ui::IpCheck::Finished(Some(lines), _) if !lines.is_empty() => {
                "EMODnet · CC BY 4.0 · 2026-12 + fiber.geojson"
            }
            _ => "EMODnet Human Activities · CC BY 4.0 · 2026-12",
        }
    }

    fn cable_controls(&mut self, s: &Stream) {
        let y = self.layout.plot.y + if s.trace.is_some() { 12. } else { 89. };
        self.chip(
            Rect::new(20., y, 126., 27.),
            self.texts.flow_fiber,
            s.fiber,
            Link::StreamButton(Control::Fiber),
        );
        if s.fiber {
            self.canvas.rect(Rect::new(35., y + 29., 96., 2.), 0x21b8c8, 1.);
        }
    }

    fn trace_screen(&mut self, s: &mut Stream) {
        let (t, theme, plot, width) = (self.texts, self.theme, self.layout.plot, self.layout.width);
        let Some(tr) = &s.trace else { return };
        let title = format!("{} · {}", t.flow_trace, tr.target);
        self.page_toolbar(&title, t.done, None);
        self.links
            .push((self.layout.done_button(self.button_width(t.done)), Link::StreamButton(Control::Back)));
        let view = MapView { zoom: s.zoom, layer: None, direction: s.direction, sum: 0 };
        let switch = self.country_switch_areas().0;
        self.cursor = None;
        self.canvas.rounded_rect(Rect::new(10., plot.y, width - 20., plot.h), 16., theme.sheet, 1.);
        self.destination_map(&[], view, None, switch, s.cables());
        let map = s.zoom.bounds(self.layout);
        let mirror = self.canvas.mirror;
        self.canvas.mirror = false;
        self.canvas.clip(plot);
        // Preserve gaps, even when consecutive responding routers have the same country.
        let point = |ip| {
            geo::place(ip).country.and_then(|c| geo::world().centroid(c)).map(|p| super::map::on_map(map, p))
        };
        let mut previous = None;
        let mut points = Vec::new();
        for hop in &tr.hops {
            let current = hop.address.and_then(point);
            if let Some(p) = current {
                if let Some(a) = previous
                    && a != p
                    && let Some(segment) = super::map::visible_line(plot, a, p)
                {
                    self.canvas.polyline(&segment, 2.4, 0xf58b28);
                }
                if !points.contains(&p) {
                    points.push(p);
                }
            }
            previous = current;
        }
        if let Some(p) = point(tr.target) {
            self.canvas.circle(p, 10., theme.download);
            self.canvas.circle(p, 7., theme.sheet);
        }
        for p in points {
            self.canvas.circle(p, 5.5, 0xf58b28);
            self.canvas.circle(p, 2.5, theme.sheet);
        }
        self.canvas.clip_none();
        self.canvas.mirror = mirror;
        self.cable_controls(s);
        self.zoom_controls(s.zoom.factor);
        let y = plot.bottom() + 23.;
        let status = match tr.state {
            State::Ready => t.flow_trace,
            State::Running => t.checking,
            State::Reached => t.health_reachable,
            State::Incomplete => t.trace_partial,
            State::Unavailable => t.trace_blocked,
        };
        let status = if tr.state == State::Ready {
            let place = geo::place(tr.target);
            let country = place.country.map_or(t.unknown_value, |c| c.name(self.language));
            place
                .network
                .map_or_else(|| country.to_owned(), |n| format!("{country} · AS{} · {}", n.number, n.name))
        } else {
            format!("{status} · {}", tr.hops.len())
        };
        let status = self.canvas.elide(&status, bold(14.), width - 215.);
        self.label(&status, (24., y), bold(14.), theme.text, Align::Left);
        let running = tr.state == State::Running;
        self.chip(
            Rect::new(width - 182., y - 15., 162., 30.),
            if running { t.cancel } else { t.flow_trace },
            !running,
            Link::StreamButton(if running { Control::Back } else { Control::Probe }),
        );
        let top = y + 22.;
        let list = Rect::new(10., top, width - 20., (self.layout.footer.y - top).max(0.));
        self.canvas.rounded_rect(list, 14., theme.sheet, 1.);
        self.canvas.clip(list);
        if tr.hops.is_empty() {
            let lines = self.canvas.wrap(t.trace_help, 13., list.w - 64.);
            for (i, line) in lines.iter().enumerate() {
                self.label(
                    line,
                    (width / 2., top + list.h / 2. + (i as f32 - (lines.len() as f32 - 1.) * 0.5) * 19.),
                    13.,
                    theme.muted,
                    Align::Center,
                );
            }
        }
        let maximum = (tr.hops.len() as f32 * LINE - list.h).max(0.);
        let scroll = tr.scroll.min(maximum);
        for (i, h) in tr.hops.iter().enumerate() {
            let y = top + i as f32 * LINE + LINE / 2. - scroll;
            if y + LINE / 2. < top || y - LINE / 2. > list.bottom() {
                continue;
            }
            self.canvas.rect(Rect::new(24., y + LINE / 2. - 0.5, width - 48., 0.5), theme.grid, 0.7);
            self.label(&format!("{:02}", h.number), (26., y), bold(12.), theme.muted, Align::Left);
            let Some(ip) = h.address else {
                self.label(t.trace_gap, (65., y), 12.5, theme.muted, Align::Left);
                continue;
            };
            self.label(&ip.to_string(), (65., y - 8.), bold(12.5), theme.text, Align::Left);
            let location = geo::place(ip);
            let country = location.country.map_or(t.unknown_value, |c| c.name(self.language));
            let detail = location
                .network
                .map_or_else(|| country.to_owned(), |n| format!("{country} · AS{} · {}", n.number, n.name));
            let detail = self.canvas.elide(&detail, 11.5, width - 215.);
            self.label(&detail, (65., y + 8.), 11.5, theme.muted, Align::Left);
            let elapsed = h.ms.map_or_else(String::new, |ms| format!("{ms:.1} ms"));
            self.label(
                &elapsed,
                (width - 26., y),
                bold(12.5),
                if h.unreachable { theme.upload } else { theme.download },
                Align::Right,
            );
        }
        self.canvas.clip_none();
        self.scrollbar(list, maximum, scroll);
        let hint =
            if s.fiber { Self::credit(s) } else { t.flow_help.split('·').next().unwrap_or(t.flow_map) };
        self.label(hint, (width / 2., self.layout.footer.y + 18.), 11.5, theme.muted, Align::Center);
        if let Some(tr) = &mut s.trace {
            tr.scroll = scroll;
        }
    }
}
