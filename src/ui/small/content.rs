//! The app picker owns one ordered selection. In Busiest that same list can
//! reserve the first slots, leaving just the remaining slots for live traffic.

use super::*;
use crate::i18n::Texts;
use crate::model::Rate;
use crate::units::Format;

type Program<'a> = (Rate, &'a str, &'a str);

impl List {
    pub(super) fn index(at: (f32, f32), height: f32, scroll: f32) -> Option<usize> {
        let area = list_area(height);
        area.contains(at).then_some(((at.1 - area.y + scroll) / ROW) as usize)
    }

    pub(super) fn contains(&self, at: (f32, f32), height: f32, scroll: f32) -> bool {
        Self::index(at, height, scroll).is_some_and(|i| i < self.painted.len())
    }

    /// Hold the names through the hovered row, even if an app goes idle
    /// between the last frame and the pointer event. Always use live rates.
    pub(super) fn refresh<'a>(
        &'a mut self,
        settings: &Settings,
        live: &[Program<'a>],
        visible: u8,
        hover: Option<usize>,
    ) -> Vec<Program<'a>> {
        let selected = &settings.small_apps;
        let custom = settings.small_custom && !selected.is_empty();
        let pins = if custom || settings.small_pin_selected { selected.len() } else { 0 };
        let hold = hover.filter(|&i| i < self.painted.len()).map_or(0, |i| i + 1);
        let limit = if custom { pins } else { pins.max(usize::from(visible)) };
        self.painted.truncate(hold.min(limit));
        self.painted.extend(selected.iter().take(pins).skip(hold).cloned());
        for &(_, name, _) in live {
            if self.painted.len() >= limit {
                break;
            }
            if !self.painted.iter().any(|app| name == app) {
                self.painted.push(name.to_owned());
            }
        }
        self.painted
            .iter()
            .map(|name| {
                live.iter().find(|(_, app, _)| *app == name).copied().unwrap_or((
                    Rate::default(),
                    name.as_str(),
                    "",
                ))
            })
            .collect()
    }
}

/// The same executable can appear under several launchers. Sum in display
/// units, without risking an integer overflow on accumulated byte counters.
fn direction_totals(model: &Model, name: &str) -> (f64, f64) {
    model.apps.iter().filter(|(id, _)| id.name == name).fold((0., 0.), |(rx, tx), (_, app)| {
        let bytes = app.series.total;
        (rx + bytes.rx as f64, tx + bytes.tx as f64)
    })
}

// This is the result of the explicit gateway test. TCP retransmission bytes
// are not a measurement of packet loss. Never run a test just to draw a frame.
fn ping_line(test: &IpCheck<Diagnostics>, texts: &Texts, units: Format) -> String {
    match test {
        IpCheck::Idle => format!("{} → {} · {}", texts.my_ip, texts.test_connection, texts.not_checked),
        IpCheck::Waiting(_) => texts.checking.into(),
        IpCheck::Finished(data, at) => {
            let latency = data.as_ref().and_then(|d| d.latency).map_or_else(|| "–".into(), |s| units.time(s));
            let loss = data.as_ref().and_then(|d| d.loss).map_or_else(|| "–".into(), |v| format!("{v:.0}%"));
            let time = format!("{} {:02}:{:02}", at.date, at.seconds / 3600, at.seconds / 60 % 60);
            // Keep the measurements ahead of any potentially elided label.
            format!("{time}   {latency}   {loss} {}", texts.packet_loss)
        }
    }
}

impl Frame<'_> {
    pub(super) fn small_ping(&mut self, chart: Rect, test: &IpCheck<Diagnostics>) {
        let text = ping_line(test, self.texts, self.units);
        let size = if self.canvas.text_width(&text, 11.) <= chart.w { 11. } else { 10. };
        let text = self.canvas.elide(&text, size, chart.w);
        self.label(&text, (WIDTH / 2., chart.bottom() - 8.), size, self.theme.muted, Align::Center);
    }

    /// Use the chart space, leaving every control, row and drag target in place.
    pub(super) fn small_detail(&mut self, chart: Rect, model: &Model, name: &str, speed: Rate) {
        let t = self.theme;
        let (rx, tx) = direction_totals(model, name);
        let total = self.units.bytes(rx + tx);
        let room = chart.w - self.canvas.text_width(&total, 12.) - 10.;
        let label = self.canvas.elide(self.app_name(name), bold(12.), room);
        self.label(&label, (chart.x, chart.y + 10.), bold(12.), t.text, Align::Left);
        self.label(&total, (chart.right(), chart.y + 10.), 12., t.muted, Align::Right);
        let room = chart.w / 2. - 4.;
        for (x, arrow, rate, bytes, color, align) in [
            (chart.x, "↓", speed.rx, rx, t.download, Align::Left),
            (chart.right(), "↑", speed.tx, tx, t.upload, Align::Right),
        ] {
            let value = format!("{arrow} {}", self.units.rate(rate));
            let both = format!("{value} · {}", self.units.bytes(bytes));
            if self.canvas.text_width(&both, 11.) <= room {
                self.label(&both, (x, chart.y + 30.), 11., color, align);
            } else {
                let value = self.canvas.elide(&value, 12., room);
                self.label(&value, (x, chart.y + 30.), 12., color, align);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Font;
    use crate::i18n::ENGLISH;
    use crate::quota::{Date, Moment};
    use crate::settings::Profile;
    use crate::ui::Host;
    use crate::units::PLAIN;

    fn app() -> App {
        App::new(Font::system().expect("system font"), Host::default())
    }

    fn names<'a>(programs: &[Program<'a>]) -> Vec<&'a str> {
        programs.iter().map(|p| p.1).collect()
    }

    #[test]
    fn small_summary_combines_launchers_in_each_direction() {
        use crate::model::{AppId, Traffic};
        let mut model = Model::default();
        for (name, via, rx, tx) in [("mail", "a", 10, 7), ("mail", "b", 3, 2), ("web", "b", 9, 1)] {
            let id = AppId { name: name.into(), via: vec![via.into()] };
            model.apps.entry(id).or_default().series.total = Traffic { rx, tx };
        }
        assert_eq!(direction_totals(&model, "mail"), (13., 9.));
        assert_eq!(direction_totals(&model, "idle"), (0., 0.));
    }

    #[test]
    fn pins_keep_picker_order_then_fill_only_remaining_slots() {
        let mut list = List::default();
        let mut settings = Settings::read(
            "small_pin_selected = yes\nsmall_app = offline\nsmall_app = mail\nsmall_app = mail\n",
        );
        let rate = Rate { rx: 1., tx: 2. };
        let live = [(rate, "browser", "a"), (rate, "mail", "b"), (rate, "sync", "c")];
        let programs = list.refresh(&settings, &live, 3, None);
        assert_eq!(names(&programs), ["offline", "mail", "browser"]);
        assert_eq!(programs[0].0, Rate::default());
        assert_eq!(programs[1], live[1]);
        assert_eq!(max_scroll(&settings, height(1)), ROW);
        assert_eq!(max_scroll(&settings, height(3)), 0.);
        settings.small_custom = true;
        assert_eq!(names(&list.refresh(&settings, &live, 3, None)), ["offline", "mail"]);
        settings.small_custom = false;
        settings.small_pin_selected = false;
        assert_eq!(names(&list.refresh(&settings, &live, 3, None)), ["browser", "mail", "sync"]);
        assert_eq!(settings.small_apps, ["offline", "mail"]);
    }

    #[test]
    fn hover_holds_identity_through_idle_and_reordering_but_refreshes_rates() {
        let mut list = List::default();
        let settings = Settings::default();
        let rate = Rate { rx: 10., tx: 2. };
        list.refresh(&settings, &[(rate, "web", ""), (rate, "mail", "")], 3, None);
        let faster = Rate { rx: 500., tx: 4. };
        let live = [(faster, "sync", ""), (rate, "new", ""), (faster, "mail", "")];
        let held = list.refresh(&settings, &live, 3, Some(1));
        assert_eq!(names(&held), ["web", "mail", "sync"]);
        assert_eq!(held[0].0, Rate::default());
        assert_eq!(held[1].0, faster);
        assert_eq!(names(&list.refresh(&settings, &live, 3, None)), ["sync", "new", "mail"]);
    }

    #[test]
    fn gateway_ping_is_timestamped_and_missing_results_stay_unknown() {
        let at = Moment { date: Date { year: 2027, month: 1, day: 1 }, seconds: 3660 };
        let line = |data| ping_line(&IpCheck::Finished(data, at), &ENGLISH, PLAIN);
        let data = Diagnostics { latency: Some(0.012), loss: Some(0.), ..Diagnostics::default() };
        let text = line(Some(data));
        assert!(text.contains("01:01") && text.contains("12 ms") && text.contains("0% Packet loss"));
        assert!(line(None).ends_with("–   – Packet loss"));
        let lost = Diagnostics { loss: Some(100.), ..Diagnostics::default() };
        assert!(line(Some(lost)).ends_with("–   100% Packet loss"));
        assert!(ping_line(&IpCheck::Idle, &ENGLISH, PLAIN).contains(ENGLISH.not_checked));
    }

    #[test]
    fn compact_picker_resizes_without_exposing_an_invisible_grip() {
        let mut app = app();
        app.show_settings();
        for action in [Action::SmallPinSelected(true), Action::SmallPing(true), Action::SmallRatesOnly(true)]
        {
            assert!(app.page().unwrap().area_of(action).is_some());
            assert_eq!(app.act(action), Response::SettingsChanged);
        }
        app.settings.small_apps.push("mail".into());
        app.show_small(true);
        app.render(290, 38, 1., false);
        assert_eq!(app.small_size(), (WIDTH, RATES_HEIGHT));
        assert_eq!(app.handle(Event::Click(145., 34.)), Response::MoveWindow);
        assert_eq!(app.handle(Event::Click(241., 29.)), Response::ResizeSmall);
        assert!(app.small_options() && app.small_drag.is_none());
        assert_eq!(app.small_size(), (WIDTH, height(3)));
        assert_eq!(app.handle(Event::Click(250., 20.)), Response::Nothing);
        assert!(app.small_options());
        app.render(290, 154, 1., false);
        assert_eq!(app.handle(Event::Click(145., 149.)), Response::ResizeSmall);
        assert_eq!(app.handle(Event::PointerMoved(145., 193.)), Response::ResizeSmall);
        app.handle(Event::Release(145.));
        app.render(290, 198, 1., false);
        assert_eq!(app.small_size(), (WIDTH, height(5)));
        assert_eq!(app.handle(Event::Key(Key::Enter)), Response::ResizeSmall);
        assert_eq!(app.small_size(), (WIDTH, RATES_HEIGHT));
        app.render(290, 38, 1., false);
        assert_eq!(app.handle(Event::Click(269., 29.)), Response::SettingsChanged);
        assert!(!app.is_small());
        app.settings.select_profile(Profile::Work);
        let mut saved = Settings::read(&app.settings.write());
        assert!(saved.small_rates_only && !saved.small_pin_selected && !saved.small_ping);
        saved.select_profile(Profile::Home);
        assert!(saved.small_pin_selected && saved.small_ping && saved.small_rates_only);
        assert_eq!(saved.small_rows, 5);
        assert_eq!(saved.small_apps, ["mail"]);
    }

    #[test]
    fn pinned_picker_stays_in_busiest_and_row_hover_never_becomes_a_click_target() {
        let mut app = app();
        app.settings.small_apps.push("mail".into());
        app.settings.small_pin_selected = true;
        app.settings.small_ping = true;
        app.show_small(true);
        app.act(Action::SmallOptions);
        app.act(Action::SmallApp(0));
        assert!(!app.settings.small_custom && !app.page.as_ref().unwrap().needs_app);
        app.act(Action::SmallApp(0));
        assert!(!app.settings.small_custom);
        app.handle(Event::Key(Key::Enter));
        let normal = app.render(290, 154, 1., true).to_vec();
        app.handle(Event::PointerMoved(120., 88.));
        assert_ne!(app.render(290, 154, 1., true), normal.as_slice());
        assert!(app.hovering_small_app());
        assert_eq!(app.handle(Event::Click(120., 88.)), Response::MoveWindow);
        assert_eq!(app.handle(Event::Click(120., 53.)), Response::MoveWindow);
        app.handle(Event::PointerLeft);
        assert!(!app.hovering_small_app());
        assert_eq!(app.render(290, 154, 1., true), normal.as_slice());
        assert_eq!(app.small_size(), (WIDTH, height(3)));
        assert!(matches!(app.diagnostics, IpCheck::Idle));
        app.settings.privacy = true;
        let private = app.render(290, 154, 1., true).to_vec();
        assert_ne!(private, normal);
        app.settings.small_ping = false;
        assert_eq!(app.render(290, 154, 1., true), private.as_slice());
    }
}
