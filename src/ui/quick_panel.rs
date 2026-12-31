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

// Leave room for the native menu gutters and shortcut column. Even very
// long program names must fit alongside both rates without moving the menu.
pub(crate) const MENU_WIDTH: f32 = 336.;
const CARD_INSET: f32 = 8.;
const CONTENT_INSET: f32 = CARD_INSET + 14.;
const CONTENT_RIGHT: f32 = MENU_WIDTH - CONTENT_INSET;
const MID_X: f32 = MENU_WIDTH / 2.;
// AppKit reserves a shortcut column even for items with no shortcut.
// Also allow for fallback fonts and the native menu's checkmark gutter.
const TITLE_WIDTH: f32 = MENU_WIDTH - 112.;

pub(crate) struct StatusMenu {
    pub texts: &'static Texts,
    pub panel: Option<Panel>,
    pub heading: Option<String>,
    pub apps: Vec<(String, String)>,
    pub limit: Option<String>,
    pub ip: bool,
}

impl App {
    /// None starts a new menu. Some(&[]) is an open menu that started idle.
    pub(crate) fn status_menu(&mut self, kept: Option<&[String]>, dark: bool) -> StatusMenu {
        self.status_canvas.rtl = self.is_rtl();
        let texts = self.texts();
        let units = self.units();
        let mut apps = Vec::new();
        let heading = self.settings.panel_apps.then(|| {
            let line = |name: &str, rate: Rate| {
                let speeds = format!("   ↓ {}   ↑ {}", units.rate(rate.rx), units.rate(rate.tx));
                let available = TITLE_WIDTH - self.status_canvas.text_width(&speeds, 14.);
                let clean =
                    name.replace(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'), " ");
                let display = self.status_canvas.elide(&clean, 14., available.clamp(40., 96.));
                let title = self.status_canvas.elide(&(display + &speeds), 14., TITLE_WIDTH);
                (name.to_owned(), title)
            };
            if let Some(names) = kept.filter(|names| !names.is_empty()) {
                // Refresh in place. New arrivals wait until the next opening.
                let mut totals = vec![Rate::default(); names.len()];
                for (id, app) in &self.live.apps {
                    if let Some(i) = names.iter().position(|n| n == &id.name) {
                        totals[i] += app.series.rate;
                    }
                }
                for (name, rate) in names.iter().zip(totals) {
                    apps.push(line(name, rate));
                }
            } else {
                let rates = rows::program_rates(&self.live, |app| app.series.rate);
                // An idle opening has only one disabled label. It may show
                // traffic later, but must not turn into a clickable item.
                if rates.is_empty() || kept.is_some() {
                    return rates.first().map_or_else(
                        || self.status_canvas.elide(texts.nothing_uses_network, 14., TITLE_WIDTH),
                        |(rate, name, _)| line(name, *rate).1,
                    );
                }
                apps.extend(rates.iter().take(5).map(|(rate, name, _)| line(name, *rate)));
            }
            texts.apps.to_owned()
        });
        let limit = self.limit_summary().map(|s| self.status_canvas.elide(&s, 14., TITLE_WIDTH));
        StatusMenu { texts, panel: self.quick_panel(dark), heading, apps, limit, ip: self.panel_ip_allowed() }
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
        let (t, units, mut theme) = (self.texts(), self.units(), self.theme(dark));
        // The menu has a neutral material. Reserve color for the two series.
        let dark = self.is_dark(dark);
        theme.surface = if dark { 0x202020 } else { 0xf7f7f7 };
        theme.grid = if dark { 0x383838 } else { 0xdcdcdc };
        theme.neutral = if dark { 0x999999 } else { 0x888888 };
        theme.muted = if dark { 0xababab } else { 0x606060 };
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
        if self.settings.panel_today && self.settings.history_days > 0 {
            // Midnight and the first sample must not add or remove a row.
            let total = self.history.day_total((self.host.now)().date);
            let value = total.map_or_else(|| "—".to_owned(), |data| units.bytes(data.sum() as f64));
            rows.push((t.panel_today.to_owned(), value));
        }
        let chart = self.settings.panel_traffic;
        if !chart && rows.is_empty() {
            return None;
        }
        let samples = if chart { series.minute_bars(120) } else { Vec::new() };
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
        let image = self.status_canvas.cutout((MENU_WIDTH as usize * 2, height * 2), 2., |canvas| {
            canvas.mirror = rtl;
            let card = Rect::new(CARD_INSET, 4., MENU_WIDTH - 2. * CARD_INSET, height as f32 - 8.);
            canvas.rounded_rect(card, 10., theme.surface, 1.);
            let mut y = 23.;
            if chart {
                for (x, name, speed, color) in [
                    (CONTENT_INSET, t.download, rate.rx, theme.download),
                    (MID_X + 8., t.upload, rate.tx, theme.upload),
                ] {
                    canvas.circle((x + 4., y), 4., color);
                    canvas.text(name, (x + 14., y), 12., theme.muted, Align::Left);
                    let value = units.rate(speed);
                    let size = if canvas.text_width(&value, bold(19.)) > 134. { 15. } else { 19. };
                    canvas.text(&value, (x, y + 22.), bold(size), theme.text, Align::Left);
                }
                graph(canvas, &samples, theme);
                canvas.text(&span, (MID_X, 118.), 11., theme.muted, Align::Center);
                y += 120.;
            }
            for (name, value) in &rows {
                let room = CONTENT_RIGHT - CONTENT_INSET - 10. - canvas.text_width(value, bold(12.));
                let name = canvas.elide(name, 12., room);
                canvas.text(&name, (CONTENT_INSET, y), 12., theme.muted, Align::Left);
                canvas.text(value, (CONTENT_RIGHT, y), bold(12.), theme.text, Align::Right);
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
    let span = CONTENT_RIGHT - CONTENT_INSET;
    for i in 0..=4 {
        let x = CONTENT_INSET + (span - 0.5) * i as f32 / 4.;
        canvas.rect(Rect::new(x, 60., 0.5, 46.), theme.grid, 0.8);
    }
    canvas.rect(Rect::new(CONTENT_INSET, 82.5, span, 1.), theme.neutral, 0.6);
    for (age, s) in samples.iter().filter(|(_, sample)| !sample.gap) {
        let right = CONTENT_RIGHT - (*age as f32 * span / 60.).min(span);
        let width = (s.seconds as f32 * span / 60.).min(right - CONTENT_INSET);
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
    fn card_is_centered_and_neutral_in_both_appearances() {
        let mut app = local();
        for dark in [false, true] {
            let image = app.status_menu(None, dark).panel.unwrap().image;
            assert_eq!(image.width, 2 * MENU_WIDTH as usize);
            let row = image.pixels.chunks_exact(image.width).nth(140).unwrap();
            let left = row.iter().position(|p| p[3] > 128).unwrap();
            let right = row.iter().rev().position(|p| p[3] > 128).unwrap();
            assert_eq!((left, right), (16, 16));
            let gray = if dark { 0x20 } else { 0xf7 };
            assert_eq!(row[200], [gray, gray, gray, 255]);
        }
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
        let menu = app.status_menu(None, false);
        assert!(frame == app.canvas.pixels);
        let t = menu.texts;
        assert_eq!(menu.heading.as_deref(), Some(t.apps));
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
        assert_eq!(color(pixel(CONTENT_RIGHT as usize - 2)), theme::LIGHT.download);
        assert_eq!(color(pixel(100)), 0xf7f7f7);
        app.live.apply(Reading::default(), 1.);
        let names = menu.apps.into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        let idle = app.status_menu(Some(&names), false);
        assert_eq!(idle.heading.as_deref(), Some(t.apps));
        assert_eq!(idle.apps.len(), 2);
        assert!(idle.panel.expect("idle").label.contains(t.no_latency));
        assert!(app.status_menu(None, false).apps.is_empty());
    }

    #[test]
    fn opening_order_survives_arrivals_reordering_and_idle_samples() {
        let mut app = local();
        let feed = |app: &mut App, data: &[(&str, u64)]| {
            let apps = data
                .iter()
                .map(|&(name, rx)| Usage {
                    owner: Owner::from(name).into(),
                    traffic: Traffic { rx, tx: rx / 10 },
                    remote: None,
                    route: None,
                    quality: Quality::default(),
                })
                .collect();
            app.live.apply(Reading { complete: true, apps, ..Reading::default() }, 1.);
        };
        let names = |menu: &StatusMenu| menu.apps.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
        let empty = names(&app.status_menu(None, false));
        assert!(empty.is_empty());
        feed(&mut app, &[("Mail", 100), ("Safari", 500)]);
        let waiting = app.status_menu(Some(&empty), false);
        assert!(waiting.apps.is_empty());
        assert!(waiting.heading.unwrap().contains("Safari"));
        let opening = app.status_menu(None, false);
        let pinned = names(&opening);
        assert_eq!(pinned, ["Safari", "Mail"]);
        let long = "長い名前\n🚀".repeat(50);
        feed(&mut app, &[(&long, 5_000_000_000), ("Mail", 995_500_000), ("Photos", 4000)]);
        let live = app.status_menu(Some(&pinned), true);
        assert_eq!(names(&live), pinned);
        assert_eq!(live.panel.unwrap().image.height, opening.panel.unwrap().image.height);
        assert!(live.apps[0].1.contains(&app.units().rate(0.)));
        assert!(live.apps[1].1.contains(&app.units().rate(995_500_000.)));
        let next = app.status_menu(None, true);
        assert_eq!(names(&next), [long, "Mail".into(), "Photos".into()]);
        for (_, title) in &next.apps {
            assert!(!title.contains('\n'));
            assert!(app.status_canvas.text_width(title, 14.) <= TITLE_WIDTH);
        }
        feed(&mut app, &[]);
        let idle = app.status_menu(Some(&pinned), false);
        assert_eq!(names(&idle), pinned);
        assert!(app.status_menu(None, false).apps.is_empty());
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
        let off = app.status_menu(None, false);
        assert!(off.heading.is_none() && !off.ip);
        let pending = off.panel.expect("reserve the daily row before the first sample");
        assert!(pending.label.contains('—'));
        let reading = Reading { total: Traffic { rx: 432, tx: 10 }, ..Reading::default() };
        app.history.record(&reading, now);
        app.history.record(&reading, Moment { seconds: 3600, ..now });
        let card = app.quick_panel(true).expect("today");
        assert_eq!(card.image.height, pending.image.height);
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
        let hidden = app.status_menu(None, false);
        assert!(!hidden.ip && !hidden.panel.expect("traffic").label.contains(hidden.texts.vpn));
        app.settings.privacy = false;
        app.host.now = || Moment { seconds: 300, ..Moment::default() };
        assert!(app.panel_ip(0).is_none());
        app.host.now = Moment::default;
        app.host.remote = Some("other".into());
        assert!(app.panel_ip(0).is_none());
    }
}
