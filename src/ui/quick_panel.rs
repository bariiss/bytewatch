//! Snapshot for the macOS status menu. The presentation only reads measurements
//! already available in this process, even when the window has been closed.
use super::{Action, App, IpCheck, Texts, Theme, fill, rows, view::bold};
use crate::gfx::{Align, Canvas, Image, Rect};
use crate::model::{Rate, Rating, Sample};
use std::net::IpAddr;

pub(crate) struct Panel {
    pub image: Image,
    pub label: String,
}

pub(crate) struct StatusMenu {
    pub texts: &'static Texts,
    pub panel: Option<Panel>,
    pub heading: Option<&'static str>,
    pub apps: Vec<(String, String)>,
    pub limit: Option<String>,
    pub ip: bool,
}

impl App {
    pub(crate) fn status_menu(&mut self, kept: &[String], dark: bool) -> StatusMenu {
        self.status_canvas.rtl = self.is_rtl();
        let texts = self.texts();
        let units = self.units();
        let mut apps = Vec::new();
        let heading = self.settings.panel_apps.then(|| {
            // Rank once, including traffic from every launcher of the same app.
            let rates = rows::program_rates(&self.live, |app| app.series.rate);
            let line = |name: &str, rate: Rate| {
                let display = self.status_canvas.elide(name, 13., 132.);
                let line = format!("{display}    ↓ {}    ↑ {}", units.rate(rate.rx), units.rate(rate.tx));
                (name.to_owned(), line)
            };
            apps.extend(rates.iter().take(5).map(|(rate, name, _)| line(name, *rate)));
            // Never shrink the menu while a pointer is over its actions.
            for name in kept {
                if apps.len() < kept.len() && !apps.iter().any(|(other, _)| other == name) {
                    apps.push(line(name, Rate::default()));
                }
            }
            if rates.is_empty() { texts.nothing_uses_network } else { texts.using_network_now }
        });
        StatusMenu {
            texts,
            panel: self.quick_panel(dark),
            heading,
            apps,
            limit: self.limit_summary(),
            ip: self.panel_ip_allowed(),
        }
    }

    fn panel_ip_allowed(&self) -> bool {
        self.settings.panel_ip && !self.settings.privacy && !self.is_remote()
    }

    /// Recheck validity at activation, even if the menu has stayed open.
    pub(crate) fn panel_ip(&self, index: usize) -> Option<(IpAddr, String)> {
        if !self.panel_ip_allowed() || self.ip_is_stale() {
            return None;
        }
        let IpCheck::Finished(Some(info), at) = self.ip.get(index)? else { return None };
        let age = (self.host.now)().number() - at.number();
        if !(0..300).contains(&age) {
            return None;
        }
        let family = if info.public.is_ipv4() { "IPv4" } else { "IPv6" };
        let time = format!("{:02}:{:02}", at.seconds / 3600, at.seconds / 60 % 60);
        let t = self.texts();
        Some((info.public, format!("{} · {} ({family}, {time})", t.copy, t.public_ip)))
    }

    pub(crate) fn show_panel_ip(&mut self) {
        if self.panel_ip_allowed() {
            self.act(Action::PublicIp);
        }
    }

    pub(crate) fn show_panel_details(&mut self) {
        self.finish_editing();
        self.show_small(false);
        self.page = None;
        self.about = false;
        self.menu = None;
        self.pointer = None;
    }

    fn quick_panel(&mut self, dark: bool) -> Option<Panel> {
        let (t, units, theme) = (self.texts(), self.units(), self.theme(dark));
        let mut rows = Vec::new();
        let series = &self.live.overall;
        if self.settings.panel_quality {
            let measured = series.recent(0., 1).first().and_then(|(_, s)| s.latency);
            let rating = match series.quality.rating() {
                Some(Rating::Good) => t.good,
                Some(Rating::Fair) => t.fair,
                Some(Rating::Poor) => t.poor,
                None => "",
            };
            let quality = measured.map_or_else(
                || t.no_latency.to_owned(),
                |latency| format!("{rating} · {}", units.time(latency)),
            );
            rows.push((format!("TCP · {}", t.quality), quality));
            if !self.settings.privacy {
                let observed = if self.live.uses_vpn() { t.traffic } else { t.no_latency };
                rows.push((t.vpn.to_owned(), observed.to_owned()));
            }
        }
        if self.settings.panel_today
            && self.settings.history_days > 0
            && let Some(total) = self.history.day_total((self.host.now)().date)
        {
            rows.push((t.panel_today.to_owned(), units.bytes(total.sum() as f64)));
        }
        let chart = self.settings.panel_traffic;
        if !chart && rows.is_empty() {
            return None;
        }
        let samples = if chart { series.recent(60., 120) } else { Vec::new() };
        let span = fill(t.last_minutes, &[&units.number("1")]);
        let mut labels = Vec::new();
        if chart {
            labels.push(self.status_text());
            labels.push(span.clone());
        }
        labels.extend(rows.iter().map(|(name, value)| format!("{name}: {value}")));
        let height = 24 + 22 * rows.len() + if chart { 120 } else { 0 };
        let rtl = self.is_rtl();
        let rate = series.rate;
        self.status_canvas.rtl = rtl;
        let image = self.status_canvas.cutout((640, height * 2), 2., |canvas| {
            canvas.mirror = rtl;
            canvas.rounded_rect(Rect::new(8., 4., 304., height as f32 - 8.), 10., theme.surface, 1.);
            let mut y = 23.;
            if chart {
                for (x, name, speed, color) in
                    [(22., t.download, rate.rx, theme.download), (168., t.upload, rate.tx, theme.upload)]
                {
                    canvas.circle((x + 4., y), 4., color);
                    canvas.text(name, (x + 14., y), 12., theme.muted, Align::Left);
                    let value = units.rate(speed);
                    let size = if canvas.text_width(&value, bold(19.)) > 134. { 15. } else { 19. };
                    canvas.text(&value, (x, y + 22.), bold(size), theme.text, Align::Left);
                }
                graph(canvas, &samples, theme);
                canvas.text(&span, (160., 118.), 11., theme.muted, Align::Center);
                y += 120.;
            }
            for (name, value) in &rows {
                let room = 266. - canvas.text_width(value, bold(12.));
                let name = canvas.elide(name, 12., room);
                canvas.text(&name, (22., y), 12., theme.muted, Align::Left);
                canvas.text(value, (298., y), bold(12.), theme.text, Align::Right);
                y += 22.;
            }
        });
        Some(Panel { image, label: labels.join("\n") })
    }
}

/// The two directions share a scale. Missing intervals stay blank and a lone
/// sample occupies only its actual fraction of the last minute.
fn graph(canvas: &mut Canvas, samples: &[(f64, Sample)], theme: Theme) {
    let peak = samples.iter().map(|(_, s)| s.rate.rx.max(s.rate.tx)).fold(1., f64::max);
    for x in [22., 91., 160., 229., 298.] {
        canvas.rect(Rect::new(x, 60., 0.5, 46.), theme.grid, 0.8);
    }
    canvas.rect(Rect::new(22., 82.5, 276., 1.), theme.neutral, 0.6);
    for (age, s) in samples.iter().filter(|(_, sample)| !sample.gap) {
        let right = 298. - (*age as f32 * 4.6).min(276.);
        let width = (s.seconds as f32 * 4.6).min(right - 22.);
        let height = |rate: f64| if rate > 0. { (22. * rate / peak).max(1.) as f32 } else { 0. };
        let (down, up) = (height(s.rate.rx), height(s.rate.tx));
        canvas.rect(Rect::new(right - width, 82. - down, width, down), theme.download, 1.);
        canvas.rect(Rect::new(right - width, 84., width, up), theme.upload, 1.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Font;
    use crate::model::{Owner, Protocol, Quality, Reading, Remote, Route, Traffic, Usage};
    use crate::quota::Moment;
    use crate::ui::{Host, IpInfo, theme};

    fn local() -> App {
        let host =
            Host { public_ip: |_| panic!("the menu must never request a public IP"), ..Host::default() };
        App::new(Font::system().expect("a system font"), host)
    }

    #[test]
    fn menu_uses_current_traffic_and_keeps_rows_during_tracking() {
        let mut app = local();
        let sample = |name: &str, rx| {
            let traffic = Traffic { rx, tx: 50 };
            let remote = Remote { address: [8, 8, 8, 8].into(), port: 443, protocol: Protocol::Tcp };
            Usage {
                traffic,
                quality: Quality::new(0.04, 0.002, 0, traffic),
                owner: Owner::from(name).into(),
                remote: Some(remote),
                route: Some(Route::Vpn),
            }
        };
        app.live.apply(
            Reading {
                complete: true,
                apps: vec![sample("small", 100), sample("busy", 1000)],
                total: Traffic { rx: 1200, tx: 200 },
                ..Reading::default()
            },
            1.,
        );
        app.render(560, 460, 1., false);
        let frame = app.canvas.pixels.clone();
        let menu = app.status_menu(&[], false);
        assert!(frame == app.canvas.pixels);
        let t = menu.texts;
        assert_eq!(menu.heading, Some(t.using_network_now));
        assert_eq!(menu.apps[0].0, "busy");
        assert!(menu.apps[0].1.contains(&app.units().rate(1000.)));
        assert!(menu.apps[0].1.contains(&app.units().rate(50.)));
        let card = menu.panel.expect("traffic and quality");
        assert!(card.label.contains(&app.units().time(0.04)));
        assert!(card.label.contains(&format!("{}: {}", t.vpn, t.traffic)));
        assert!(!card.label.contains(t.panel_today));
        assert!(menu.ip && menu.limit.is_none());
        // The download peak belongs only at the right end of this one-second reading.
        let pixel = |x: usize| card.image.pixels[2 * 70 * card.image.width + 2 * x];
        let color = |p: [u8; 4]| u32::from_be_bytes([0, p[0], p[1], p[2]]);
        assert_eq!(color(pixel(296)), theme::LIGHT.download);
        assert_eq!(color(pixel(100)), theme::LIGHT.surface);
        app.live.apply(Reading::default(), 1.);
        let names = menu.apps.into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        let idle = app.status_menu(&names, false);
        assert_eq!(idle.heading, Some(t.nothing_uses_network));
        assert_eq!(idle.apps.len(), 2);
        assert!(idle.panel.expect("idle").label.contains(t.no_latency));
        assert!(app.status_menu(&[], false).apps.is_empty());
    }

    #[test]
    fn independent_sections_and_only_measured_daily_totals() {
        let mut app = local();
        app.settings.panel_traffic = false;
        app.settings.panel_quality = false;
        app.settings.panel_apps = false;
        app.settings.panel_ip = false;
        app.settings.history_days = 7;
        let now = (app.host.now)();
        app.history.set_days(7, now);
        let off = app.status_menu(&[], false);
        assert!(off.panel.is_none() && off.heading.is_none() && !off.ip);
        let reading = Reading { total: Traffic { rx: 432, tx: 10 }, ..Reading::default() };
        app.history.record(&reading, now);
        app.history.record(&reading, Moment { seconds: 3600, ..now });
        let card = app.quick_panel(true).expect("today");
        assert!(card.label.contains(&app.units().bytes(884.)));
        app.settings.panel_today = false;
        assert!(app.quick_panel(true).is_none());
    }

    #[test]
    fn ip_shortcuts_only_copy_recent_local_successes_outside_privacy_mode() {
        let mut app = local();
        let address = IpInfo { public: [192, 0, 2, 7].into(), local: [10, 0, 0, 1].into() };
        assert!(app.panel_ip(0).is_none());
        app.show_panel_ip();
        assert_eq!(app.page.as_ref().and_then(|page| page.report), Some(Action::PublicIp));
        assert!(matches!(app.ip[0], IpCheck::Idle));
        app.show_panel_details();
        assert!(app.page.is_none() && !app.is_small());
        app.ip[0] = IpCheck::Finished(Some(address), (app.host.now)());
        assert_eq!(app.panel_ip(0).map(|(ip, _)| ip), Some(address.public));
        assert!(app.panel_ip(1).is_none());
        app.settings.privacy = true;
        assert!(app.panel_ip(0).is_none());
        let hidden = app.status_menu(&[], false);
        assert!(!hidden.ip && !hidden.panel.expect("traffic").label.contains(hidden.texts.vpn));
        app.settings.privacy = false;
        app.host.now = || Moment { seconds: 300, ..Moment::default() };
        assert!(app.panel_ip(0).is_none());
        app.host.now = Moment::default;
        app.host.remote = Some("other".into());
        assert!(app.panel_ip(0).is_none());
    }
}
