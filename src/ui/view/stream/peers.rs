//! Country drill-down. Sample totals always use the same filters as the map.
use super::{Align, Control, Frame, Link, LogRow, Rect, bold, geo, route_name, stream, trace};
use crate::ui::outages::clock;

fn network(ip: std::net::IpAddr, unknown: &str) -> String {
    geo::place(ip).network.map_or_else(|| unknown.to_owned(), |n| format!("AS{} · {}", n.number, n.name))
}

impl Frame<'_> {
    pub(super) fn group_row(&mut self, r: Rect, row: &LogRow<'_>) -> Option<Control> {
        let theme = self.theme;
        let y = r.y + r.h / 2.;
        let right = r.right() - 38.;
        let expanded = matches!(row, LogRow::App { expanded: true, .. });
        if expanded || self.hovers(r) {
            self.canvas.rounded_rect(r, 9., if expanded { theme.tint } else { theme.raised }, 1.);
        }
        let (traffic, control, arrow) = match row {
            LogRow::App { entry, traffic, ips, expanded } => {
                self.app_icon(Rect::new(r.x + 16., y - 12., 24., 24.), &entry.app, &entry.path);
                let x = r.x + 52.;
                let name = self.canvas.elide(self.app_name(&entry.app), bold(13.), right - x - 204.);
                self.label(&name, (x, y - 8.), bold(13.), theme.text, Align::Left);
                self.label(&format!("{ips} IP"), (x, y + 8.), 11.5, theme.muted, Align::Left);
                self.label(self.texts.transfer_both, (right - 115., y - 8.), 11., theme.muted, Align::Right);
                self.label(
                    &self.units.bytes(traffic.sum() as f64),
                    (right - 115., y + 8.),
                    bold(12.),
                    theme.text,
                    Align::Right,
                );
                (*traffic, Some(Control::Expand(entry.app.clone())), if *expanded { "−" } else { "+" })
            }
            LogRow::Network { destination, traffic } => {
                let x = r.x + 20.;
                let name = crate::ui::destination_name(destination, self.language);
                let title = self.canvas.elide(name, bold(13.), right - x - 100.);
                self.label(&title, (x, y - 8.), bold(13.), theme.text, Align::Left);
                let amount = self.units.bytes(traffic.sum() as f64);
                let detail = if let crate::model::Destination::Network(n) = destination {
                    format!("AS{} · {amount}", n.number)
                } else {
                    amount
                };
                self.label(&detail, (x, y + 8.), 11.5, theme.muted, Align::Left);
                (*traffic, None, "")
            }
            LogRow::Peer(p) => {
                self.canvas.rect(Rect::new(r.x + 28., r.y, 1.5, r.h), theme.accent, 0.36);
                self.canvas.circle((r.x + 29., y), 3., theme.accent);
                let x = r.x + 52.;
                let data = network(p.ip, self.texts.unknown_value);
                let detail =
                    self.canvas.elide(&format!("{data}  ·  {}", p.services()), 11.5, right - x - 102.);
                self.label(&detail, (x, y + 8.), 11.5, theme.muted, Align::Left);
                let ip = self.canvas.elide(&p.ip.to_string(), bold(12.5), right - x - 102.);
                self.label(&ip, (x, y - 8.), bold(12.5), theme.text, Align::Left);
                let button = trace::allowed(p.ip).then(|| Control::Inspect(p.latest.app.clone(), p.ip));
                (p.traffic, button, if self.canvas.mirror { "‹" } else { "›" })
            }
            LogRow::Sample(_) => return None,
        };
        self.amount(right, y - 8., "↓", traffic.rx, theme.download);
        self.amount(right, y + 8., "↑", traffic.tx, theme.upload);
        if control.is_some() {
            self.label(arrow, (r.right() - 18., y), bold(17.), theme.accent, Align::Center);
        }
        self.canvas.rect(Rect::new(r.x + 12., r.bottom() - 0.5, r.w - 24., 0.5), theme.grid, 0.7);
        control
    }

    fn probe_help(&self, width: f32, can_probe: bool) -> Vec<String> {
        if can_probe { self.canvas.wrap(self.texts.trace_help, 12., width - 40.) } else { Vec::new() }
    }

    pub(super) fn peer_panel(&self, can_probe: bool) -> Option<Rect> {
        let w = (self.layout.width - 580.).min(420.);
        if w < 360. {
            return None;
        }
        let top = self.layout.title_bar().bottom();
        let h = self.layout.footer.y - top;
        let lines = self.probe_help(w, can_probe);
        (h >= 310. + lines.len() as f32 * 17.).then(|| Rect::new(self.layout.width - w - 12., top, w, h))
    }

    pub(super) fn peer_card(&mut self, p: &stream::Peer<'_>, panel: Option<Rect>, can_probe: bool) {
        let (t, theme, width, height) =
            (self.texts, self.theme, self.layout.width, self.layout.footer.bottom());
        if panel.is_some() {
            // Keep the list useful for comparing peers while the map is frozen.
            self.links.retain(|(_, link)| matches!(link, Link::StreamButton(Control::Inspect(..))));
        } else {
            self.links.clear();
            self.canvas.rect(Rect::new(0., 0., width, height), theme.surface, 0.74);
        }
        let w = panel.map_or((width - 32.).min(506.), |r| r.w);
        let lines = self.probe_help(w, can_probe);
        let h = 310. + lines.len() as f32 * 17.;
        let card = panel.unwrap_or_else(|| Rect::new((width - w) / 2., (height - h) / 2., w, h));
        self.card(card, 18.);
        let (x, y, right) = (card.x + 20., card.y + 24., card.right() - 20.);
        let name = self.canvas.elide(self.app_name(&p.latest.app), bold(15.), w - 80.);
        self.app_icon(Rect::new(x, y - 10., 22., 22.), &p.latest.app, &p.latest.path);
        self.label(&name, (x + 30., y), bold(15.), theme.text, Align::Left);
        let ip = p.ip.to_string();
        let size = if self.canvas.text_width(&ip, bold(15.)) > w - 40. { 12. } else { 15. };
        self.label(&ip, (x, y + 29.), bold(size), theme.text, Align::Left);
        let place = geo::place(p.ip);
        let detail = [
            place.country.map(|c| c.name(self.language).to_owned()),
            place.network.map(|n| format!("AS{} · {}", n.number, n.name)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("  ·  ");
        let detail = self.canvas.elide(&detail, 12., w - 40.);
        self.label(&detail, (x, y + 50.), 12., theme.muted, Align::Left);
        let col = (w - 40.) / 3.;
        self.canvas.rounded_rect(Rect::new(x, y + 68., w - 40., 57.), 10., theme.raised, 1.);
        for (i, (label, amount, color)) in [
            (t.transfer_both, p.traffic.sum(), theme.text),
            (t.download, p.traffic.rx, theme.download),
            (t.upload, p.traffic.tx, theme.upload),
        ]
        .into_iter()
        .enumerate()
        {
            let at = x + col * (i as f32 + 0.5);
            let label = self.canvas.elide(label, 11.5, col - 6.);
            self.label(&label, (at, y + 84.), 11.5, theme.muted, Align::Center);
            self.label(&self.units.bytes(amount as f64), (at, y + 106.), bold(14.), color, Align::Center);
        }
        for (i, (label, value)) in [
            (t.ports, p.services()),
            (t.first_seen, clock(p.first.seconds.into())),
            (t.last_seen, clock(p.latest.at.seconds.into())),
            (t.last_route, p.latest.route.map_or(t.unknown_value, |route| route_name(route, t)).to_owned()),
        ]
        .into_iter()
        .enumerate()
        {
            let at = y + 145. + i as f32 * 21.;
            let label = self.canvas.elide(label, 12., (w - 40.) * 0.4);
            self.label(&label, (x, at), 12., theme.muted, Align::Left);
            let value = self.canvas.elide(&value, 12., (w - 40.) * 0.58);
            self.label(&value, (right, at), 12., theme.text, Align::Right);
        }
        let help = card.bottom() - 71. - (lines.len().saturating_sub(1)) as f32 * 17.;
        for (i, line) in lines.iter().enumerate() {
            self.label(line, (x, help + i as f32 * 17.), 12., theme.muted, Align::Left);
        }
        let half = (w - 50.) / 2.;
        self.chip(
            Rect::new(x, card.bottom() - 46., if can_probe { half } else { w - 40. }, 30.),
            t.done,
            false,
            Link::StreamButton(Control::Back),
        );
        if can_probe {
            self.chip(
                Rect::new(right - half, card.bottom() - 46., half, 30.),
                t.flow_trace,
                true,
                Link::StreamButton(Control::Probe),
            );
        }
    }
}
