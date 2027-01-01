//! Snapshot for the macOS status menu. The presentation only reads measurements
//! already available in this process, even when the window has been closed.
use super::{Action, App, IpCheck, Texts, Theme, fill, rows, view::bold};
use crate::gfx::{Align, Canvas, Image, Rect};
use crate::model::{Rate, Rating, Sample, UNATTRIBUTED};
use crate::settings::Section;
use Section::{Apps, Ip, Limit, Quality as NetworkQuality, Today, Traffic as Graph, Vpn};
use std::net::IpAddr;

pub(crate) struct Panel {
    pub image: Image,
    pub label: String,
    pub chart_top: Option<f32>,
}

/// Adjacent painted sections share a card. Native actions can go anywhere
/// between them without moving a control inside a painted image.
pub(crate) enum Block {
    Card(Panel),
    Applications,
    Quota(String),
    Address,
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
    pub blocks: Vec<Block>,
    pub order: Vec<Section>,
    pub heading: Option<String>,
    pub apps: Vec<(String, String)>,
    pub copies: [Option<(IpAddr, String)>; 2],
}

impl App {
    /// None starts a new menu. Some(&[]) is an open menu that started idle.
    pub(crate) fn status_menu(
        &mut self,
        kept: Option<&[String]>,
        dark: bool,
        hover: Option<f32>,
    ) -> StatusMenu {
        self.status_canvas.rtl = self.is_rtl();
        let texts = self.texts();
        let units = self.units();
        let mut apps = Vec::new();
        let heading = (self.settings.panel_apps && !self.sharing).then(|| {
            let line = |name: &str, rate: Rate| {
                let speeds = format!("   ↓ {}   ↑ {}", units.rate(rate.rx), units.rate(rate.tx));
                let available = TITLE_WIDTH - self.status_canvas.text_width(&speeds, 14.);
                let display_name = if name == UNATTRIBUTED { texts.unattributed } else { name };
                let clean = display_name
                    .replace(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'), " ");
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
                let mut rates = rows::program_rates(&self.live, |app| app.series.rate);
                if self.settings.panel_pins && !self.settings.pinned.is_empty() {
                    rates.sort_by_key(|(_, name, _)| !self.settings.pinned.contains(*name));
                }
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
        let s = &self.settings;
        let order: Vec<_> = s
            .panel_order
            .sections()
            .iter()
            .copied()
            .filter(|section| match section {
                Graph => s.panel_traffic,
                NetworkQuality => s.panel_quality,
                Vpn => s.panel_vpn && !s.privacy && !self.sharing,
                Today => s.panel_today && s.history_days > 0,
                Apps => heading.is_some(),
                Limit => s.panel_limit && limit.is_some(),
                Ip => self.panel_ip_allowed(),
            })
            .collect();
        let mut blocks = Vec::new();
        let mut remaining = order.as_slice();
        while let Some((&section, rest)) = remaining.split_first() {
            let is_card = |part: &Section| !matches!(part, Apps | Limit | Ip);
            if is_card(&section) {
                let count = remaining.iter().take_while(|part| is_card(part)).count();
                let (parts, tail) = remaining.split_at(count);
                blocks.push(Block::Card(self.quick_panel(parts, dark, hover)));
                remaining = tail;
            } else {
                match section {
                    Apps => blocks.push(Block::Applications),
                    Limit => blocks.push(Block::Quota(limit.clone().expect("visible limit"))),
                    Ip => blocks.push(Block::Address),
                    _ => unreachable!(),
                }
                remaining = rest;
            }
        }
        let copies = std::array::from_fn(|index| self.panel_ip(index));
        StatusMenu { texts, blocks, order, heading, apps, copies }
    }

    fn panel_ip_allowed(&self) -> bool {
        self.settings.panel_ip && !self.sharing && !self.settings.privacy && !self.is_remote()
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
        let value =
            if self.settings.panel_reveal_ip { info.public.to_string() } else { "••••".to_owned() };
        let title = format!("{} · {family} ({time}) · {value}", t.copy);
        Some((info.public, self.status_canvas.elide(&title, 14., TITLE_WIDTH)))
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

    /// The menu groups all launchers with the same name. Look up that
    /// exact group in the live model, never by current rank or elided title.
    pub(crate) fn show_panel_app(&mut self, name: &str) {
        self.finish_typed_limit();
        self.show_panel_details();
        self.leave_range();
        self.frozen = None;
        if self.live.apps.keys().any(|id| id.name == name) {
            self.open_shortcut(super::Choice::Program(name.to_owned()));
        } else {
            self.show(super::View::Traffic);
            self.group(super::Group::Apps);
            self.clear_search();
        }
    }

    fn quick_panel(&mut self, sections: &[Section], dark: bool, hover: Option<f32>) -> Panel {
        let (t, units, mut theme) = (self.texts(), self.units(), self.theme(dark));
        // The menu has a neutral material. Reserve color for the two series.
        let dark = self.is_dark(dark);
        theme.surface = if dark { 0x202020 } else { 0xf7f7f7 };
        theme.grid = if dark { 0x383838 } else { 0xdcdcdc };
        theme.neutral = if dark { 0x999999 } else { 0x888888 };
        theme.muted = if dark { 0xababab } else { 0x606060 };
        let series = &self.live.overall;
        let mut rows = Vec::new();
        let mut labels = Vec::new();
        let mut height = 24;
        let mut chart_top = None;
        let mut samples = Vec::new();
        let mut caption = fill(t.last_minutes, &[&units.number("1")]);
        let mut marker = None;
        let mut rate = series.rate;
        let rtl = self.is_rtl();
        for section in sections {
            let (name, value) = match section {
                Graph => {
                    let offset = (height - 24) as f32;
                    chart_top = Some(offset + 60.);
                    height += 120;
                    samples = series.minute_bars(120);
                    let x = hover.map(|x| if rtl { MENU_WIDTH - x } else { x });
                    if let Some((x, age, sample)) = sample_at(&samples, x) {
                        marker = Some(x);
                        rate = sample.rate;
                        let now = self.last_sample.map_or_else(|| (self.host.now)(), |(time, _)| time);
                        let at = (now.seconds + 86_400 - age.round() as u32) % 86_400;
                        let time = format!("{:02}:{:02}:{:02}", at / 3600, at / 60 % 60, at % 60);
                        let speeds =
                            rows::speeds(&self.live, |app| app.series.rate_during(age, sample.seconds));
                        let top = speeds.iter().find(|(_, name, _)| !self.sharing && *name != UNATTRIBUTED);
                        caption = match top {
                            Some((_, name, _)) => {
                                let name = name.replace(
                                    |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'),
                                    " ",
                                );
                                format!("{time} · {} · {name}", t.panel_top)
                            }
                            None => format!("{time} · —"),
                        };
                    }
                    labels.push(format!(
                        "{}: {}\n{}: {}",
                        t.download,
                        units.rate(rate.rx),
                        t.upload,
                        units.rate(rate.tx)
                    ));
                    labels.push(caption.clone());
                    continue;
                }
                NetworkQuality => {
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
                    (format!("TCP · {}", t.quality), quality)
                }
                Vpn => {
                    let observed = if self.live.uses_vpn() { t.traffic } else { t.no_latency };
                    let change = self
                        .network_watch
                        .route_change
                        .as_ref()
                        .filter(|(when, _)| when.elapsed().as_secs() < 60);
                    let value = change
                        .map_or_else(|| observed.to_owned(), |(_, route)| format!("{observed} · {route}"));
                    (t.vpn.to_owned(), value)
                }
                Today => {
                    let total = self.history.day_total((self.host.now)().date);
                    let value = total.map_or_else(|| "—".to_owned(), |data| units.bytes(data.sum() as f64));
                    (t.panel_today.to_owned(), value)
                }
                _ => unreachable!("native rows have their own menu item"),
            };
            labels.push(format!("{name}: {value}"));
            rows.push((name, value, (height - 24) as f32 + 23.));
            height += 22;
        }
        self.status_canvas.rtl = rtl;
        let image = self.status_canvas.cutout((MENU_WIDTH as usize * 2, height * 2), 2., |canvas| {
            canvas.mirror = rtl;
            let card = Rect::new(CARD_INSET, 4., MENU_WIDTH - 2. * CARD_INSET, height as f32 - 8.);
            canvas.rounded_rect(card, 10., theme.surface, 1.);
            if let Some(top) = chart_top {
                let y = top - 37.;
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
                graph(canvas, &samples, theme, top);
                if let Some(x) = marker {
                    canvas.rect(Rect::new(x, top, 1., 46.), theme.text, 0.8);
                }
                let caption = canvas.elide(&caption, 11., CONTENT_RIGHT - CONTENT_INSET);
                canvas.text(&caption, (MID_X, top + 58.), 11., theme.muted, Align::Center);
            }
            for (name, value, y) in &rows {
                let y = *y;
                let room = CONTENT_RIGHT - CONTENT_INSET - 10. - canvas.text_width(value, bold(12.));
                let name = canvas.elide(name, 12., room);
                canvas.text(&name, (CONTENT_INSET, y), 12., theme.muted, Align::Left);
                canvas.text(value, (CONTENT_RIGHT, y), bold(12.), theme.text, Align::Right);
            }
        });
        Panel { image, label: labels.join("\n"), chart_top }
    }
}

/// Use exactly the interval drawn under the pointer, including any
/// grouping at short sampling intervals. Never snap across a gap.
fn sample_at(samples: &[(f64, Sample)], x: Option<f32>) -> Option<(f32, f64, Sample)> {
    let x = x.filter(|x| (CONTENT_INSET..=CONTENT_RIGHT).contains(x))?;
    let wanted = f64::from((CONTENT_RIGHT - x) / (CONTENT_RIGHT - CONTENT_INSET)) * 60.;
    let &(age, sample) =
        samples.iter().find(|(age, s)| !s.gap && *age <= wanted && wanted < age + s.seconds)?;
    Some((x, age, sample))
}

/// The two directions share a scale. Missing intervals stay blank and a lone
/// sample occupies only its actual fraction of the last minute.
fn graph(canvas: &mut Canvas, samples: &[(f64, Sample)], theme: Theme, top: f32) {
    let peak = samples.iter().map(|(_, s)| s.rate.rx.max(s.rate.tx)).fold(1., f64::max);
    let span = CONTENT_RIGHT - CONTENT_INSET;
    for i in 0..=4 {
        let x = CONTENT_INSET + (span - 0.5) * i as f32 / 4.;
        canvas.rect(Rect::new(x, top, 0.5, 46.), theme.grid, 0.8);
    }
    canvas.rect(Rect::new(CONTENT_INSET, top + 22.5, span, 1.), theme.neutral, 0.6);
    for (age, s) in samples.iter().filter(|(_, sample)| !sample.gap) {
        let right = CONTENT_RIGHT - (*age as f32 * span / 60.).min(span);
        let width = (s.seconds as f32 * span / 60.).min(right - CONTENT_INSET);
        let height = |rate: f64| if rate > 0. { (22. * rate / peak).max(1.) as f32 } else { 0. };
        let (down, up) = (height(s.rate.rx), height(s.rate.tx));
        canvas.rect(Rect::new(right - width, top + 22. - down, width, down), theme.download, 1.);
        canvas.rect(Rect::new(right - width, top + 24., width, up), theme.upload, 1.);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Font;
    use crate::model::{Owner, Protocol, Quality, Reading, Remote, Route, Traffic, Usage};
    use crate::quota::Moment;
    use crate::ui::{Host, IpInfo, theme};

    impl StatusMenu {
        fn panel(&self) -> Option<&Panel> {
            self.blocks.iter().find_map(|block| match block {
                Block::Card(panel) => Some(panel),
                _ => None,
            })
        }
    }

    fn local() -> App {
        let host =
            Host { public_ip: |_| panic!("the menu must never request a public IP"), ..Host::default() };
        App::new(Font::system().expect("a system font"), host)
    }

    #[test]
    fn card_is_centered_and_neutral_in_both_appearances() {
        let mut app = local();
        for dark in [false, true] {
            let menu = app.status_menu(None, dark, None);
            let image = &menu.panel().unwrap().image;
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
                udp_without_peer: crate::model::Traffic::default(),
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
        let menu = app.status_menu(None, false, None);
        assert!(frame == app.canvas.pixels);
        let t = menu.texts;
        assert_eq!(menu.heading.as_deref(), Some(t.apps));
        assert_eq!(menu.apps[0].0, "busy");
        app.settings.pinned.insert("small".into());
        let pinned = app.status_menu(None, false, None);
        assert_eq!(pinned.apps[0].0, "small");
        app.settings.panel_pins = false;
        assert_eq!(app.status_menu(None, false, None).apps[0].0, "busy");
        assert!(menu.apps[0].1.contains(&app.units().rate(1000.)));
        assert!(menu.apps[0].1.contains(&app.units().rate(50.)));
        let card = menu.panel().expect("traffic and quality");
        assert!(card.label.contains(&app.units().time(0.04)));
        assert!(card.label.contains(&format!("{}: {}", t.vpn, t.traffic)));
        assert!(!card.label.contains(t.panel_today));
        assert!(menu.order.contains(&Ip) && !menu.order.contains(&Limit));
        // The download peak belongs only at the right end of this one-second reading.
        let pixel = |x: usize| card.image.pixels[2 * 70 * card.image.width + 2 * x];
        let color = |p: [u8; 4]| u32::from_be_bytes([0, p[0], p[1], p[2]]);
        assert_eq!(color(pixel(CONTENT_RIGHT as usize - 2)), theme::LIGHT.download);
        assert_eq!(color(pixel(100)), 0xf7f7f7);
        app.live.apply(Reading::default(), 1.);
        let names = menu.apps.into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        let idle = app.status_menu(Some(&names), false, None);
        assert_eq!(idle.heading.as_deref(), Some(t.apps));
        assert_eq!(idle.apps.len(), 2);
        assert!(idle.panel().expect("idle").label.contains(t.no_latency));
        assert!(app.status_menu(None, false, None).apps.is_empty());
    }

    #[test]
    fn opening_order_survives_arrivals_reordering_and_idle_samples() {
        let mut app = local();
        let feed = |app: &mut App, data: &[(&str, u64)]| {
            let apps = data
                .iter()
                .map(|&(name, rx)| Usage {
                    udp_without_peer: crate::model::Traffic::default(),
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
        let empty = names(&app.status_menu(None, false, None));
        assert!(empty.is_empty());
        feed(&mut app, &[("Mail", 100), ("Safari", 500)]);
        let waiting = app.status_menu(Some(&empty), false, None);
        assert!(waiting.apps.is_empty());
        assert!(waiting.heading.unwrap().contains("Safari"));
        let opening = app.status_menu(None, false, None);
        let pinned = names(&opening);
        assert_eq!(pinned, ["Safari", "Mail"]);
        let long = "長い名前\n🚀".repeat(50);
        feed(&mut app, &[(&long, 5_000_000_000), ("Mail", 995_500_000), ("Photos", 4000)]);
        let live = app.status_menu(Some(&pinned), true, None);
        assert_eq!(names(&live), pinned);
        assert_eq!(live.panel().unwrap().image.height, opening.panel().unwrap().image.height);
        assert!(live.apps[0].1.contains(&app.units().rate(0.)));
        assert!(live.apps[1].1.contains(&app.units().rate(995_500_000.)));
        let next = app.status_menu(None, true, None);
        assert_eq!(names(&next), [long, "Mail".into(), "Photos".into()]);
        for (_, title) in &next.apps {
            assert!(!title.contains('\n'));
            assert!(app.status_canvas.text_width(title, 14.) <= TITLE_WIDTH);
        }
        feed(&mut app, &[]);
        let idle = app.status_menu(Some(&pinned), false, None);
        assert_eq!(names(&idle), pinned);
        assert!(app.status_menu(None, false, None).apps.is_empty());
    }

    #[test]
    fn independent_sections_and_only_measured_daily_totals() {
        let mut app = local();
        app.settings.panel_traffic = false;
        app.settings.panel_quality = false;
        app.settings.panel_vpn = false;
        app.settings.panel_apps = false;
        app.settings.panel_ip = false;
        app.settings.history_days = 7;
        let now = (app.host.now)();
        app.history.set_days(7, now);
        let off = app.status_menu(None, false, None);
        assert!(off.heading.is_none() && !off.order.contains(&Ip));
        let pending = off.panel().expect("reserve the daily row before the first sample");
        assert!(pending.label.contains('—'));
        let reading = Reading { total: Traffic { rx: 432, tx: 10 }, ..Reading::default() };
        app.history.record(&reading, now);
        app.history.record(&reading, Moment { seconds: 3600, ..now });
        let today = app.status_menu(None, true, None);
        let card = today.panel().expect("today");
        assert_eq!(card.image.height, pending.image.height);
        assert!(card.label.contains(&app.units().bytes(884.)));
        app.settings.panel_today = false;
        assert!(app.status_menu(None, true, None).panel().is_none());
    }

    fn sample(app: &mut App, name: &str, rx: u64, tx: u64) {
        let total = Traffic { rx, tx };
        let usage = Usage {
            udp_without_peer: crate::model::Traffic::default(),
            owner: Owner::from(name).into(),
            traffic: total,
            remote: None,
            route: None,
            quality: Quality::default(),
        };
        app.live.apply(Reading { complete: true, apps: vec![usage], total, ..Reading::default() }, 1.);
    }

    #[test]
    fn app_click_uses_exact_opening_name_after_reorder_and_clears_stale_selection() {
        use crate::ui::{Choice, Group, View};
        let mut app = local();
        let name = "Long application name ✨ first";
        sample(&mut app, name, 100, 0);
        let opening = app.status_menu(None, false, None);
        let selected = &opening.apps[0].0;
        assert!(!opening.apps[0].1.contains(name));
        sample(&mut app, "Long application name ✨ second", 5000, 0);
        app.show_settings();
        app.show(View::Ports);
        app.frozen = Some(Default::default());
        app.app_query = "unrelated".into();
        app.show_panel_app(selected);
        assert_eq!(app.selected, Some(Choice::Program(name.into())));
        assert_eq!((app.view, app.group), (View::Traffic, Group::Apps));
        assert!(app.frozen.is_none() && app.page.is_none() && app.app_query.is_empty());
        app.live.reset();
        sample(&mut app, "Long application name ✨ second", 5000, 0);
        app.show_panel_app(selected);
        assert!(app.selected.is_none());
        assert_eq!(app.view, View::Traffic);
    }

    #[test]
    fn hover_reads_that_interval_across_midnight_gaps_and_mirrored_graphs() {
        let mut app = local();
        sample(&mut app, "Earlier", 2048, 321);
        app.live.gap(1.);
        sample(&mut app, "Now", 1, 5000);
        app.last_sample = Some((Moment { seconds: 1, ..Moment::default() }, std::time::Instant::now()));
        for language in [crate::i18n::Language::English, crate::i18n::Language::Arabic] {
            app.language = language;
            let x = |age: f32| {
                let logical = CONTENT_RIGHT - age * (CONTENT_RIGHT - CONTENT_INSET) / 60.;
                if language.is_rtl() { MENU_WIDTH - logical } else { logical }
            };
            let opening = app.status_menu(None, false, None);
            let panel = opening.panel().unwrap();
            let details = app.status_menu(None, false, Some(x(2.5)));
            let hover = details.panel().unwrap();
            assert_eq!(hover.chart_top, Some(60.));
            assert_eq!(panel.image.height, hover.image.height);
            for text in ["23:59:59", "Earlier", &app.units().rate(2048.), &app.units().rate(321.)] {
                assert!(hover.label.contains(text), "{}", hover.label);
            }
            assert!(!hover.label.contains("Now"));
            for age in [1.5, 4.] {
                let blank = app.status_menu(None, false, Some(x(age)));
                assert_eq!(blank.panel().unwrap().label, panel.label);
            }
        }
    }

    #[test]
    fn native_actions_can_go_between_cards_and_hidden_sections_keep_their_places() {
        let mut app = local();
        app.settings = crate::settings::Settings::read("panel_order = ip,vpn,apps,quality,traffic");
        app.act(Action::UseLimit(true));
        let menu = app.status_menu(None, false, None);
        let [Block::Address, Block::Card(vpn), Block::Applications, Block::Card(chart), Block::Quota(limit)] =
            &menu.blocks[..]
        else {
            panic!("unexpected section order: {:?}", menu.order)
        };
        assert!(vpn.label.contains(menu.texts.vpn) && !vpn.label.contains(menu.texts.quality));
        assert!(limit.contains(menu.texts.data_limit));
        assert_eq!(chart.chart_top, Some(82.));
        app.act(Action::PanelQuality(false));
        app.act(Action::PanelLimit(false));
        app.act(Action::MovePanel(Apps, false));
        let menu = app.status_menu(None, true, None);
        assert_eq!(menu.order, [Ip, Apps, Vpn, Graph]);
        let card = menu.panel().unwrap();
        assert_eq!(card.chart_top, Some(82.));
        assert!(card.label.contains(menu.texts.vpn));
        app.act(Action::PanelVpn(false));
        app.act(Action::PanelQuality(true));
        assert_eq!(app.status_menu(None, false, None).order, [Ip, Apps, NetworkQuality, Graph]);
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
        let menu = app.status_menu(None, false, None);
        let masked = &menu.copies[0].as_ref().unwrap().1;
        assert!(masked.contains("••••") && !masked.contains("192.0.2.7"));
        app.settings.panel_reveal_ip = true;
        assert!(app.panel_ip(0).unwrap().1.contains("192.0.2.7"));
        assert!(app.panel_ip(1).is_none());
        app.settings.privacy = true;
        assert!(app.panel_ip(0).is_none());
        let hidden = app.status_menu(None, false, None);
        assert!(
            !hidden.order.contains(&Ip) && !hidden.panel().expect("traffic").label.contains(hidden.texts.vpn)
        );
        app.settings.privacy = false;
        app.host.now = || Moment { seconds: 300, ..Moment::default() };
        assert!(app.panel_ip(0).is_none());
        app.host.now = Moment::default;
        app.host.remote = Some("other".into());
        assert!(app.panel_ip(0).is_none());
    }
}
