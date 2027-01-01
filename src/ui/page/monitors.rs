//! Session-only reports. Dropping the page disconnects every worker.
use super::{Action, Builder, CONTROL, PADDING, Shape, TEXT};
use crate::fleet::{self, ReadingState};
use crate::gfx::Rect;
use crate::model::Traffic;
use crate::ui::{App, Event, Key, OpenPage, Response};
use crate::workloads::Group;
use std::sync::{Arc, Mutex, PoisonError, mpsc};

#[derive(Debug)]
struct Watch<T> {
    _stop: mpsc::Sender<()>,
    latest: Arc<Mutex<Option<T>>>,
}

impl<T: Send + 'static> Watch<T> {
    fn start(run: impl FnOnce(mpsc::Receiver<()>, &dyn Fn(T)) + Send + 'static) -> Option<Self> {
        let (_stop, wait) = mpsc::channel();
        let latest = Arc::new(Mutex::new(None));
        let writer = Arc::clone(&latest);
        std::thread::Builder::new()
            .name("monitor".into())
            .spawn(move || {
                run(wait, &|reading| {
                    *writer.lock().unwrap_or_else(PoisonError::into_inner) = Some(reading);
                });
            })
            .ok()?;
        Some(Self { _stop, latest })
    }
}

#[derive(Debug)]
struct Workloads {
    limited: bool,
    rows: Vec<(String, Traffic)>,
}

#[cfg(any(test, target_os = "linux"))]
fn busiest(sample: Vec<crate::model::Usage>) -> Vec<(String, Traffic)> {
    let mut totals = std::collections::BTreeMap::<String, Traffic>::new();
    for usage in sample {
        if !usage.traffic.is_zero() {
            *totals.entry(usage.owner.app.name.clone()).or_default() += usage.traffic;
        }
    }
    let mut rows: Vec<_> = totals.into_iter().collect();
    rows.sort_by_key(|(_, traffic)| std::cmp::Reverse(traffic.sum()));
    rows.truncate(20);
    rows
}

#[cfg(target_os = "linux")]
fn capture(group: Group) -> Option<Watch<Workloads>> {
    use std::time::Duration;
    Watch::start(move |stop, publish| {
        // Only this collector thread can use the existing file capabilities.
        let Ok(collector) = crate::collect::WorkloadCollector::start(group) else { return };
        let limited = collector.limited();
        while stop.recv_timeout(Duration::from_secs(1)) == Err(mpsc::RecvTimeoutError::Timeout) {
            publish(Workloads { limited, rows: busiest(collector.sample()) });
        }
    })
}

#[derive(Debug, Default)]
pub(in crate::ui) struct Monitors {
    name: String,
    hosts: Vec<(String, Watch<ReadingState>)>,
    workloads: Option<(Group, Watch<Workloads>)>,
    failed: bool,
}

impl Monitors {
    pub(in crate::ui) fn input(&mut self, event: Event) -> bool {
        match event {
            Event::Key(Key::Backspace) => {
                self.name.pop();
            }
            Event::Key(Key::Space) => self.name.push(' '),
            // Pasting separate host names must never join them into a new SSH target.
            Event::Text(c) => self.name.push(if c.is_control() { ' ' } else { c }),
            _ => return false,
        }
        // Never silently trim an oversized host into another valid target.
        if self.name.chars().count() > 41 {
            self.name.pop();
        }
        true
    }

    fn ready(&self) -> bool {
        self.hosts.len() < 12
            && self.name.len() <= 40
            && crate::remote::is_host(&self.name)
            && self.name.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.@".contains(&c))
            && !self.hosts.iter().any(|(name, _)| name == &self.name)
    }
}

impl App {
    pub fn stop_monitors(&mut self) {
        if self.stream.take().is_some() {
            self.links.clear();
        }
        self.navigation.cancel_click();
        let Some(open) = &mut self.page else { return };
        open.speed_test = None;
        if matches!(open.report, Some(Action::Fleet | Action::Workloads | Action::Processes)) {
            self.page = None;
        }
    }

    pub(in crate::ui) fn monitor_action(&mut self, action: Action) -> Response {
        if self.is_remote() || self.settings.privacy {
            return Response::Nothing;
        }
        if action == Action::Fleet || (cfg!(target_os = "linux") && action == Action::Workloads) {
            self.show_settings();
            self.page = Some(OpenPage { report: Some(action), ..OpenPage::default() });
            return Response::Redraw;
        }
        let Some(page) = &mut self.page else { return Response::Nothing };
        let state = &mut page.monitors;
        match (page.report, action) {
            (Some(Action::Fleet), Action::FleetSave) if self.settings.can_save_alias(&state.name) => {
                self.settings.fleet_favorites.push(state.name.clone());
                return self.change_settings();
            }
            (Some(Action::Fleet), Action::FleetUse(i)) => {
                let Some(alias) = self.settings.fleet_favorites.get(i) else { return Response::Nothing };
                state.name.clone_from(alias);
                page.scroll = 0.;
            }
            (Some(Action::Fleet), Action::FleetForget(i)) if i < self.settings.fleet_favorites.len() => {
                self.settings.fleet_favorites.remove(i);
                return self.change_settings();
            }
            (Some(Action::Fleet), Action::FleetConnect) if state.ready() => {
                let name = state.name.clone();
                let watch = Watch::start(move |stop, send| fleet::monitor(&name, stop, send));
                state.failed = watch.is_none();
                if let Some(watch) = watch {
                    state.hosts.push((std::mem::take(&mut state.name), watch));
                }
            }
            (Some(Action::Fleet), Action::FleetDisconnect(i)) if i < state.hosts.len() => {
                state.hosts.remove(i);
            }
            #[cfg(target_os = "linux")]
            (Some(Action::Workloads), Action::WorkloadsStart(group)) => {
                if state.workloads.as_ref().is_some_and(|(active, _)| *active == group) {
                    return Response::Nothing;
                }
                state.workloads = capture(group).map(|watch| (group, watch));
                state.failed = state.workloads.is_none();
            }
            _ => return Response::Nothing,
        }
        Response::Redraw
    }
}

impl Builder<'_> {
    pub(super) fn fleet_report(&mut self, app: &App) {
        let Some(open) = &app.page else { return };
        let (t, units, state) = (app.texts(), app.units(), &open.monitors);
        if app.settings.privacy {
            return;
        }
        self.open_card("SSH");
        self.row(t.fleet, Some(t.fleet_help), 0.);
        let inner = self.width - 2. * PADDING;
        let area = Rect::new(self.left + PADDING, self.y, inner, CONTROL);
        let mut name = state.name.as_str();
        while !name.is_empty() && self.canvas.text_width(name, TEXT) > inner - 24. {
            name = &name[name.chars().next().map_or(0, char::len_utf8)..];
        }
        self.add(area, Shape::Field(name.into(), true), None);
        self.y += CONTROL + 8.;
        let button = Rect::new(area.x, self.y, self.canvas.text_width(t.fleet_connect, 12.) + 28., CONTROL);
        if state.ready() {
            self.add(button, Shape::Primary(t.fleet_connect.into()), Some(Action::FleetConnect));
        } else {
            self.add(button, Shape::Button(t.fleet_connect.into()), None);
        }
        self.y += CONTROL + 8.;
        if app.settings.can_save_alias(&state.name) {
            let width = (self.canvas.text_width(t.fleet_save, 12.) + 28.).min(inner);
            let save = if button.w + 8. + width <= inner {
                Rect::new(button.right() + 8., button.y, width, CONTROL)
            } else {
                let y = self.y;
                self.y += CONTROL + 8.;
                Rect::new(area.x, y, width, CONTROL)
            };
            self.add(save, Shape::Button(t.fleet_save.into()), Some(Action::FleetSave));
        }
        if state.failed {
            self.row(t.monitor_failed, None, 0.);
        }
        self.close_card();
        if !app.settings.fleet_favorites.is_empty() {
            self.open_card(t.fleet_favorites);
            self.y += 8.;
            for (i, name) in app.settings.fleet_favorites.iter().enumerate() {
                let pick = Rect::new(area.x, self.y, inner - CONTROL - 8., CONTROL);
                let label = self.canvas.elide(name, 12., pick.w - 16.);
                self.add(pick, Shape::Button(label), Some(Action::FleetUse(i)));
                let remove = Rect::new(area.right() - CONTROL, self.y, CONTROL, CONTROL);
                self.add(remove, Shape::Button("×".into()), Some(Action::FleetForget(i)));
                self.y += CONTROL + 8.;
            }
            self.close_card();
        }
        if !state.hosts.is_empty() {
            self.open_card(t.traffic);
            for (i, (name, host)) in state.hosts.iter().enumerate() {
                let reading = host.latest.lock().unwrap_or_else(PoisonError::into_inner);
                let detail = match reading.as_ref() {
                    Some(ReadingState::Live { rate, latency, limited }) => {
                        let latency = latency.map_or_else(|| t.no_latency.into(), |s| units.time(s));
                        let extra = if *limited { t.monitor_limited } else { "" };
                        format!(
                            "↓ {}    ↑ {}    {} {}    {extra}",
                            units.rate(rate.rx),
                            units.rate(rate.tx),
                            t.latency,
                            latency
                        )
                    }
                    Some(ReadingState::Retrying) => t.connection_lost.into(),
                    _ => t.measuring.into(),
                };
                self.button(name, Some(&detail), t.close, Action::FleetDisconnect(i));
            }
            self.close_card();
        }
    }

    pub(super) fn workloads_report(&mut self, app: &App) {
        let Some(open) = &app.page else { return };
        let (t, units, state) = (app.texts(), app.units(), &open.monitors);
        if app.settings.privacy {
            return;
        }
        let groups = [(Group::Container, t.container), (Group::Pod, "Pod"), (Group::Namespace, "Namespace")];
        self.open_card("Linux");
        self.row(t.workloads, Some(t.workloads_help), 0.);
        self.close_card();
        self.buttons(&groups.map(|(group, name)| (name, Action::WorkloadsStart(group))));
        if state.failed {
            self.open_card(t.measurement);
            self.row(t.monitor_failed, None, 0.);
            self.close_card();
        }
        let Some((group, watch)) = &state.workloads else { return };
        let Some((_, title)) = groups.iter().find(|(g, _)| g == group) else { return };
        self.open_card(title);
        let sample = watch.latest.lock().unwrap_or_else(PoisonError::into_inner);
        if Arc::strong_count(&watch.latest) == 1 {
            self.row(t.monitor_failed, Some("CAP_NET_RAW"), 0.);
        } else if let Some(sample) = &*sample {
            if sample.limited {
                self.row(t.monitor_limited, None, 0.);
            }
            if sample.rows.is_empty() {
                self.row(t.no_traffic, None, 0.);
            }
            for (name, traffic) in &sample.rows {
                let values =
                    format!("↓ {}    ↑ {}", units.bytes(traffic.rx as f64), units.bytes(traffic.tx as f64));
                self.row(&values, Some(name), 0.);
            }
        } else {
            self.row(t.measuring, None, 0.);
        }
        self.close_card();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Font;
    use crate::model::{Owner, Usage};
    use crate::ui::Host;

    #[test]
    fn fleet_requires_explicit_connect_and_local_non_private_window() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        app.render(560, 460, 1., false);
        assert_eq!(app.act(Action::FleetConnect), Response::Nothing);
        app.act(Action::Fleet);
        for c in "me@web".chars() {
            app.handle(Event::Text(c));
        }
        app.render(560, 460, 1., false);
        assert!(app.page().unwrap().area_of(Action::FleetConnect).is_some());
        assert!(app.page.as_ref().unwrap().monitors.hosts.is_empty());
        app.handle(Event::Key(Key::Space));
        assert_eq!(app.act(Action::FleetConnect), Response::Nothing);
        app.stop_monitors();
        assert!(app.page.is_none());
        app.settings.privacy = true;
        assert_eq!(app.act(Action::Fleet), Response::Nothing);
        app.settings.privacy = false;
        app.host.remote = Some("remote".into());
        assert_eq!(app.act(Action::Fleet), Response::Nothing);
        assert_eq!(app.act(Action::Workloads), Response::Nothing);
    }

    #[test]
    fn saved_aliases_only_fill_the_field_and_require_an_explicit_local_action() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        app.render(560, 460, 1., false);
        app.act(Action::Fleet);
        for c in "web-02".chars() {
            app.handle(Event::Text(c));
        }
        assert!(app.settings.fleet_favorites.is_empty());
        assert!(app.page().unwrap().area_of(Action::FleetSave).is_some());
        assert_eq!(app.act(Action::FleetSave), Response::SettingsChanged);
        assert_eq!(app.act(Action::FleetSave), Response::Nothing);
        app.stop_monitors();
        app.act(Action::Fleet);
        assert!(app.page.as_ref().unwrap().monitors.name.is_empty());
        assert!(app.page().unwrap().area_of(Action::FleetUse(0)).is_some());
        assert_eq!(app.act(Action::FleetUse(0)), Response::Redraw);
        let state = &app.page.as_ref().unwrap().monitors;
        assert_eq!(state.name, "web-02");
        assert!(state.hosts.is_empty());
        app.settings.privacy = true;
        assert!(app.page().unwrap().area_of(Action::FleetUse(0)).is_none());
        assert_eq!(app.act(Action::FleetUse(0)), Response::Nothing);
        assert_eq!(app.act(Action::FleetForget(0)), Response::Nothing);
        app.settings.privacy = false;
        assert_eq!(app.act(Action::FleetForget(0)), Response::SettingsChanged);
        assert!(app.settings.fleet_favorites.is_empty());
        assert!(!app.settings.write().contains("web-02"));
    }

    #[test]
    fn pasted_separators_cannot_join_two_ssh_targets() {
        for text in ["web\n01", "web\r\n01", "web\t01", "web\u{0}01"] {
            let mut state = Monitors::default();
            for c in text.chars() {
                assert!(state.input(Event::Text(c)));
            }
            assert!(state.name.contains(' '));
            assert!(!state.ready());
        }
    }

    #[test]
    fn fleet_rejects_options_credentials_and_truncated_names() {
        for name in ["", "-oFoo", "two hosts", "user:password@host", "host;echo", &"x".repeat(99)] {
            let mut state = Monitors::default();
            for c in name.chars() {
                state.input(Event::Text(c));
            }
            assert!(!state.ready());
        }
    }

    #[test]
    fn dropping_report_signals_worker() {
        let (sent, received) = mpsc::channel();
        let worker = Watch::<u8>::start(move |stop, _| {
            sent.send(stop.recv().is_err()).unwrap();
        })
        .unwrap();
        drop(worker);
        assert!(received.recv_timeout(std::time::Duration::from_secs(3)).unwrap());
    }

    #[test]
    fn workloads_combine_sockets_before_ranking() {
        let row = |name, rx| Usage {
            owner: Arc::new(Owner::from(name)),
            traffic: Traffic { rx, tx: 0 },
            ..Usage::default()
        };
        let rows = busiest(vec![row("a", 20), row("b", 30), row("a", 15), row("idle", 0)]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], ("a".to_owned(), Traffic { rx: 35, tx: 0 }));
    }
}
