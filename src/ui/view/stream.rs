//! Traffic map overlay and its separate, local-only measurement log.
use super::{
    Align, Color, Destination, Field, Frame, Link, MapView, Rect, bold, destination_name, route_name,
};
use crate::ui::stream::{self, Control, Entry, LINE, Layer, LogMode, LogRow, Stream};
mod peers;
use crate::{
    geo,
    i18n::Language,
    platform::trace::{self, State},
};

fn coordinates((x, y): (f32, f32)) -> String {
    let lat = geo::TOP_LATITUDE - y * (geo::TOP_LATITUDE - geo::BOTTOM_LATITUDE);
    let lon = x * 360. - 180.;
    format!("{lat:.2}°, {lon:.2}°")
}

impl Frame<'_> {
    fn pick_origin_screen(&mut self, s: &Stream) {
        let (t, theme, plot) = (self.texts, self.theme, self.layout.plot);
        self.page_toolbar(t.pick_origin, t.cancel, None);
        self.links.push((
            self.layout.done_button(self.button_width(t.cancel)),
            Link::StreamButton(Control::Cancel),
        ));
        let help = self.canvas.elide(t.pick_origin_help, 13., plot.w - 36.);
        self.label(&help, (plot.w / 2., plot.y - 16.), 13., theme.muted, Align::Center);
        let view = MapView { zoom: s.zoom, layer: None, direction: s.direction, sum: 0 };
        let controls = self.zoom_track(self.country_switch_areas().0);
        self.cursor = None;
        self.canvas.rounded_rect(Rect::new(10., plot.y, plot.w - 20., plot.h), 16., theme.sheet, 1.);
        self.destination_map(&[], view, None, controls, None);
        let mirror = self.canvas.mirror;
        let map = s.zoom.bounds(self.layout);
        self.canvas.mirror = false;
        self.canvas.clip(plot);
        let mut used = vec![if mirror { self.canvas.flip(controls) } else { controls }];
        for shape in geo::world().shapes() {
            for ring in &shape.rings {
                let mut line = super::map::project_ring(map, plot, ring);
                if let Some(&start) = line.first() {
                    line.push(start);
                    self.canvas.polyline(&line, 0.65, theme.muted);
                }
            }
        }
        if s.zoom.factor >= 2. {
            for c in geo::world().shapes().iter().filter_map(|shape| shape.code) {
                let Some(unit) = geo::world().centroid(c) else { continue };
                let (x, y) = super::map::on_map(map, unit);
                if !plot.contains((x, y)) {
                    continue;
                }
                let name = c.name(self.language);
                let w = self.canvas.text_width(name, 11.5);
                let r = Rect::new(x - w / 2., y - 8., w, 16.);
                if r.x >= plot.x + 10.
                    && r.right() <= plot.right() - 10.
                    && r.y >= plot.y
                    && r.bottom() <= plot.bottom()
                    && !used.iter().any(|&old| super::map::overlaps(old, r, 5.))
                {
                    self.canvas.rounded_rect(r, 5., theme.sheet, 0.8);
                    self.label(name, (x, y), 11.5, theme.text, Align::Center);
                    used.push(r);
                }
            }
        }
        self.canvas.clip_none();
        self.canvas.mirror = mirror;
        self.zoom_controls(s.zoom.factor);
        let pointer = self
            .pointer
            .filter(|&p| !controls.contains(p))
            .map(|(x, y)| if mirror { (plot.w - x, y) } else { (x, y) });
        if let Some(p) = pointer
            && let Some(unit) = s.map_unit(self.layout, p)
        {
            let name = geo::world().country_at(unit).map(|c| c.name(self.language)).unwrap_or(t.map_pin);
            let label = format!("{} · {}", name, coordinates(unit));
            self.label(
                &label,
                (plot.w / 2., self.layout.footer.y + 18.),
                bold(13.),
                theme.text,
                Align::Center,
            );
            self.canvas.mirror = false;
            self.canvas.clip(plot);
            if let Some(c) = geo::world().country_at(unit) {
                let outline = super::map::outlines_of(s.zoom.bounds(self.layout), plot, c);
                self.canvas.polygons(outline, theme.accent, 0.60);
            }
            self.canvas.circle(p, 6., theme.surface);
            self.canvas.circle(p, 4., 0xf58b28);
            self.canvas.clip_none();
            self.canvas.mirror = mirror;
        }
    }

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
        if layer.origin().is_some() {
            self.chip(toggle, t.paths, layer.enabled, Link::Paths);
        } else {
            self.chip(toggle, t.pick_origin, false, Link::PickOrigin);
        }
        self.chip(open, t.flow_map, false, Link::OpenStream);
        if layer.enabled && plot.h >= 102. && layer.origin().is_some() {
            let caption = if layer.pin.is_some() {
                t.map_pin
            } else {
                layer.exit.map_or(t.flow_exit, |c| c.name(self.language))
            };
            let caption = self.canvas.elide(caption, 11., 112.);
            self.label(&caption, (22., toggle.bottom() + 52.), 11., self.theme.muted, Align::Left);
        }
    }

    pub(in crate::ui) fn stream_screen(
        &mut self,
        s: &mut Stream,
        layer: Layer,
        checking: bool,
        _full_screen: bool,
    ) {
        let (t, theme) = (self.texts, self.theme);
        let plot = s.area(self.layout);
        self.layout.plot = plot;
        if s.picking {
            self.pick_origin_screen(s);
            return;
        }
        if s.trace.is_some() && !s.inspecting() {
            self.trace_screen(s);
            return;
        }
        let title = if s.minute.is_some() {
            format!(
                "{} · {}",
                t.playback,
                s.records.front().map(|e| e.at.date.to_string()).unwrap_or_default()
            )
        } else if let Some(scope) = &s.scope {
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
        let rows = s.rows(&entries);
        let slots = s.minute.map(|_| s.minute_slots());
        let gap = s.minute.zip(slots).is_some_and(|(minute, slots)| !slots[(minute / 60 % 60) as usize]);
        let selected = s.trace.as_ref().and_then(|trace| {
            stream::peers(&entries, &s.inspected_app)
                .into_iter()
                .find(|p| p.ip.to_canonical() == trace.target)
        });
        let layout = self.layout;
        let pointer = self.pointer;
        let panel = selected.as_ref().and_then(|_| self.peer_panel());
        if selected.is_some() {
            self.pointer = None;
        }
        if let Some(card) = panel {
            self.layout.width = card.x;
            self.layout.plot.w = card.x;
            if self.canvas.mirror {
                self.layout.plot.x = layout.width - card.x;
            }
        }
        let width = self.layout.width;
        let list_top = plot.bottom() + s.controls_height();
        let direction = s.direction;
        let active_motion = layer.origin().is_some()
            && flows.iter().any(|(d, f)| matches!(d, Destination::Country(_)) && direction.active(*f));
        let sum = flows.iter().map(|(_, f)| direction.bytes(*f)).sum::<u64>();
        let view = MapView { zoom: s.zoom, direction, sum, layer: Some(layer) };
        let switch = self.country_switch_areas().0;
        let tools = self.direction_track(self.zoom_track(switch));
        let controls_bottom = if cfg!(target_os = "macos") { tools.bottom() + 34. } else { tools.bottom() };
        let avoid = Rect::new(switch.x, switch.y, switch.w, controls_bottom - switch.y);
        let avoid = if self.canvas.mirror { self.canvas.flip(avoid) } else { avoid };
        self.cursor = None;
        self.canvas.rounded_rect(Rect::new(10., plot.y, width - 20., plot.h), 16., theme.sheet, 1.);
        let hovered_entry = self
            .pointer
            .filter(|p| p.1 >= list_top && p.1 < self.layout.footer.y && !s.focus)
            .and_then(|p| rows.get(((p.1 - list_top + s.scroll) / LINE) as usize))
            .and_then(|row| match row {
                LogRow::Sample(e) => Some(*e),
                LogRow::Peer(p) => Some(p.latest),
                _ => None,
            });
        let hover = selected
            .as_ref()
            .map(|p| p.latest)
            .or(hovered_entry)
            .and_then(|e| flows.iter().position(|(d, _)| *d == e.destination));
        let map = self.destination_map(&flows, view, hover, avoid, s.cables());
        if panel.is_none() {
            self.cable_controls(s);
            self.zoom_controls(s.zoom.factor);
            self.direction_controls(direction);
            #[cfg(target_os = "macos")]
            self.full_screen_chip(Rect { y: tools.bottom() + 6., ..tools }, _full_screen);
        }
        let sum = if gap { "—".to_owned() } else { self.units.bytes(sum as f64) };
        self.label(&sum, (switch.x + switch.w / 2., switch.y + 15.), bold(14.), theme.text, Align::Center);
        let (kind, src) = if let Some(unit) = layer.pin {
            (t.map_pin, coordinates(unit))
        } else {
            (
                t.flow_exit,
                layer
                    .exit
                    .map_or(if checking { t.checking } else { t.unknown_value }, |c| c.name(self.language))
                    .to_owned(),
            )
        };
        let kind = self.canvas.elide(kind, 11., 122.);
        self.label(&kind, (25., plot.y + 16.), 11., theme.muted, Align::Left);
        let src = self.canvas.elide(&src, bold(13.), 122.);
        self.label(&src, (25., plot.y + 34.), bold(13.), theme.text, Align::Left);
        if panel.is_none() {
            let (action, control) = if layer.pin.is_some() {
                (t.remove_pin, Control::Unpin)
            } else if checking {
                (t.checking, Control::Locate)
            } else if layer.exit.is_some() {
                (t.refresh_ip, Control::Locate)
            } else {
                (t.check_ip, Control::Locate)
            };
            self.chip(Rect::new(20., plot.y + 50., 126., 27.), action, false, Link::StreamButton(control));
            self.chip(
                Rect::new(20., plot.y + 82., 126., 27.),
                t.pick_origin,
                false,
                Link::StreamButton(Control::Pick),
            );
        }
        let y = plot.bottom() + 22.;
        let frozen = s.inspecting() || (s.paused && !s.playing);
        self.canvas.circle((24., y), 4., if frozen { theme.upload } else { theme.good });
        let live = if s.inspecting() {
            t.paused_sample
        } else if s.playing {
            t.playback
        } else if s.paused {
            t.paused_sample
        } else {
            t.flow_live
        };
        let status = format!(
            "{} · {}{}",
            live,
            if s.grouping == LogMode::Networks {
                rows.len()
            } else if s.grouped() {
                rows.iter().filter(|r| matches!(r, LogRow::App { .. })).count()
            } else {
                entries.len()
            },
            if s.limited { "+" } else { "" }
        );
        let status = self.canvas.elide(&status, bold(13.), if panel.is_some() { width - 60. } else { 120. });
        self.label(&status, (35., y), bold(13.), theme.text, Align::Left);
        if panel.is_none() {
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
                if s.paused && !s.playing { t.flow_resume } else { t.pause_processes },
                s.paused && !s.playing,
                Link::StreamButton(Control::Pause),
            );
            if let Some((minute, slots)) = s.minute.zip(slots) {
                self.timeline(slots, minute);
                for (x, forward) in [(width - 109., false), (width - 61., true)] {
                    self.chip(
                        Rect::new(x, y - 14., 44., 28.),
                        if forward != self.canvas.mirror { "›" } else { "‹" },
                        false,
                        Link::StreamButton(Control::Step(forward)),
                    );
                }
            } else {
                self.chip(
                    Rect::new(width - 109., y - 14., 92., 28.),
                    t.flow_clear,
                    false,
                    Link::StreamButton(Control::Clear),
                );
            }
        } else if let Some((minute, slots)) = s.minute.zip(slots) {
            self.timeline(slots, minute);
        }
        let top = list_top;
        let list = Rect::new(10., top, width - 20., (self.layout.footer.y - top).max(0.));
        let mut resting_scroll = s.scroll;
        if !s.focus {
            self.canvas.rounded_rect(list, 14., theme.sheet, 1.);
            let maximum = (rows.len() as f32 * LINE - list.h).max(0.);
            let scroll = s.scroll.clamp(0., maximum);
            if entries.is_empty() {
                let message = if gap {
                    self.no_detail().to_owned()
                } else if s.query.is_empty() {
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
            for (index, row) in rows.iter().enumerate().skip(first).take((list.h / LINE).ceil() as usize + 1)
            {
                let line = Rect::new(list.x, top + index as f32 * LINE - scroll, list.w, LINE);
                let active = selected.as_ref().is_some_and(|p| match row {
                    LogRow::Sample(e) => p.latest.app == e.app && e.remote.is_some_and(|r| r.address == p.ip),
                    LogRow::Peer(peer) => peer.ip == p.ip && peer.latest.app == p.latest.app,
                    _ => false,
                });
                if active {
                    self.canvas.rounded_rect(line, 9., theme.tint, 1.);
                    self.canvas.rounded_rect(
                        Rect::new(line.x, line.y + 5., 4., LINE - 10.),
                        2.,
                        theme.accent,
                        1.,
                    );
                }
                let action = match row {
                    LogRow::Sample(e) => {
                        let ip = e.remote.map(|p| p.address).filter(|&ip| trace::allowed(ip));
                        self.stream_row(line, e, hovered == Some(e.destination), ip.is_some());
                        ip.map(|ip| Control::Inspect(e.app.clone(), ip))
                    }
                    _ => self.group_row(line, row),
                };
                if let Some(button) = action {
                    let y = line.y.max(top);
                    let h = line.bottom().min(list.bottom()) - y;
                    if h > 0. {
                        self.links.push((Rect::new(list.x, y, list.w, h), Link::StreamButton(button)));
                    }
                }
            }
            self.canvas.clip_none();
            self.scrollbar(list, maximum, scroll);
            resting_scroll = scroll;
        }
        let bottom = self.layout.footer.y + 4.;
        let group = match s.grouping {
            LogMode::Networks if s.country.is_none() => t.show_connections,
            LogMode::Networks => t.by_app,
            _ if s.grouped() => t.networks,
            _ => t.by_app,
        };
        let w = (width * 0.22).min(136.);
        if panel.is_none() {
            self.chip(Rect::new(14., bottom, w, 27.), group, false, Link::StreamButton(Control::Cycle));
            self.chip(
                Rect::new(width - w - 14., bottom, w, 27.),
                if s.focus { t.show_connections } else { t.map_focus },
                s.focus,
                Link::StreamButton(Control::Focus),
            );
        }
        if s.fiber {
            let credit = Self::credit(s);
            let credit_width = self.canvas.text_width(credit, 10.) + 16.;
            let rect = Rect::new((width - credit_width) / 2., plot.bottom() - 20., credit_width, 18.);
            self.canvas.rounded_rect(rect, 8., theme.surface, 0.88);
            self.label(credit, (width / 2., rect.y + 9.), 10., theme.muted, Align::Center);
        }
        let help = if s.country.is_some() { t.group_help } else { t.flow_help };
        let clock = |at: crate::quota::Moment| crate::ui::outages::clock(u64::from(at.seconds));
        let mut hint = if s.minute.is_some() {
            if gap {
                self.no_detail().to_owned()
            } else if self.language == Language::Turkish {
                "Dakikaya gitmek için sürükleyin".to_owned()
            } else {
                "Drag to seek by minute".to_owned()
            }
        } else if let (Some(first), Some(last)) = (entries.last(), entries.first()) {
            format!("{} – {}", clock(first.at), clock(last.at))
        } else {
            String::new()
        };
        if s.limited {
            hint = if hint.is_empty() {
                t.health_partial.to_owned()
            } else {
                format!("{hint} · {}", t.health_partial)
            };
        }
        let available = if panel.is_some() { width - 40. } else { width - w * 2. - 44. };
        let full = if s.minute.is_some() {
            hint.clone()
        } else if hint.is_empty() {
            help.to_owned()
        } else {
            format!("{hint} · {help}")
        };
        let label =
            if self.canvas.text_width(&full, 11.5) <= available || hint.is_empty() { full } else { hint };
        let hint = self.canvas.elide(&label, 11.5, available);
        self.label(&hint, (width / 2., self.layout.footer.y + 18.), 11.5, theme.muted, Align::Center);
        self.layout = layout;
        self.pointer = pointer;
        if let Some(peer) = selected {
            self.peer_card(&peer, panel);
        }
        s.active_motion = active_motion;
        s.scroll = resting_scroll;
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

    fn no_detail(&self) -> &'static str {
        if self.language == Language::Turkish {
            "Bu dakika için ayrıntı kaydı yok"
        } else {
            "No detail recorded for this minute"
        }
    }

    fn timeline(&mut self, slots: [bool; 60], minute: u32) {
        let track = Stream::timeline(self.layout);
        let step = track.w / 60.;
        let y = track.y + track.h / 2.;
        let theme = self.theme;
        let slot = (minute / 60 % 60) as usize;
        let time = format!("{:02}:{:02}", minute / 3600, slot);
        self.label(&time, (20., y), bold(13.), theme.text, Align::Left);
        self.canvas.rounded_rect(track, 7., theme.sheet, 1.);
        for (i, present) in slots.into_iter().enumerate() {
            let x = track.x + i as f32 * step;
            let h = if present {
                14.
            } else if i % 5 == 0 {
                6.
            } else {
                2.
            };
            let color = if present { theme.accent } else { theme.muted };
            self.canvas.rounded_rect(
                Rect::new(x + 1., y - h / 2., step - 2., h),
                1.,
                color,
                if present { 1. } else { 0.55 },
            );
        }
        let x = track.x + (slot as f32 + 0.5) * step;
        self.canvas.rounded_rect(Rect::new(x - 2., y - 11., 4., 22.), 2., theme.text, 1.);
        self.canvas.circle((x, y - 9.), 4., theme.text);
        self.links.push((track, Link::StreamButton(Control::Seek)));
    }

    #[cfg(target_os = "macos")]
    fn full_screen_chip(&mut self, area: Rect, active: bool) {
        let tr = self.language == Language::Turkish;
        let label = match (active, tr) {
            (true, true) => "Tam ekrandan çık",
            (true, false) => "Exit full screen",
            (false, true) => "Tam ekran",
            (false, false) => "Full screen",
        };
        self.chip(area, label, active, Link::StreamButton(Control::FullScreen));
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
        let y = self.layout.plot.y + if s.trace.is_some() && !s.inspecting() { 12. } else { 114. };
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
        let status = format!("{status} · {} / {}", tr.hops.len(), trace::MAX);
        let status = self.canvas.elide(&status, bold(14.), width - 215.);
        self.label(&status, (24., y), bold(14.), theme.text, Align::Left);
        let running = tr.state == State::Running;
        self.chip(
            Rect::new(width - 182., y - 15., 162., 30.),
            if running { t.cancel } else { t.flow_trace },
            !running,
            Link::StreamButton(if running { Control::Back } else { Control::Probe }),
        );
        let previous = s.previous_hops(tr.target);
        let mut path_y = y + 30.;
        if let Some(hops) = previous {
            let old = format!("{} · ASN    {}", t.speed_previous, stream::asn_path(hops));
            let old = self.canvas.elide(&old, 12., width - 48.);
            self.label(&old, (24., path_y), 12., theme.muted, Align::Left);
            path_y += 19.;
        }
        let path = stream::asn_path(&tr.hops);
        let path = if path.is_empty() { status.as_str() } else { path.as_str() };
        let path = self.canvas.elide(&format!("ASN    {path}"), bold(12.5), width - 48.);
        self.label(&path, (24., path_y), bold(12.5), theme.text, Align::Left);
        let top = path_y + 18.;
        let list = Rect::new(10., top, width - 20., (self.layout.footer.y - top).max(0.));
        self.canvas.rounded_rect(list, 14., theme.sheet, 1.);
        self.canvas.clip(list);
        if tr.hops.is_empty() {
            let place = geo::place(tr.target);
            let country = place.country.map_or(t.unknown_value, |c| c.name(self.language));
            let data = place
                .network
                .map_or_else(|| country.to_owned(), |n| format!("{country} · AS{} · {}", n.number, n.name));
            let data = self.canvas.elide(&data, 13., list.w - 30.);
            self.label(
                &tr.target.to_string(),
                (width / 2., top + list.h / 2. - 12.),
                bold(14.),
                theme.text,
                Align::Center,
            );
            self.label(&data, (width / 2., top + list.h / 2. + 12.), 13., theme.muted, Align::Center);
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
            let changed = previous.and_then(|hops| stream::changed_reply(hops, h));
            if let Some(old) = changed {
                let old = self.canvas.elide(&old.to_string(), 11.5, (width - 202.) / 2.);
                let x = 65. + self.canvas.text_width(&old, 11.5);
                self.label(&old, (65., y - 8.), 11.5, theme.muted, Align::Left);
                self.label(
                    if self.canvas.mirror { "←" } else { "→" },
                    (x + 12., y - 8.),
                    bold(13.),
                    theme.accent,
                    Align::Center,
                );
                let new = self.canvas.elide(&ip.to_string(), bold(12.5), width - x - 132.);
                self.label(&new, (x + 24., y - 8.), bold(12.5), theme.accent, Align::Left);
            } else {
                self.label(&ip.to_string(), (65., y - 8.), bold(12.5), theme.text, Align::Left);
            }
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
