//! One interval of local process traffic, before the app model merges PIDs.
use super::{Action, Builder, PADDING, Rect, SMALL, Shape, TEXT, fill};
use crate::collect::Update;
use crate::model::{Owner, Rate, Reading, Traffic};
use crate::ui::{App, OpenPage, Response};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

const LIMIT: usize = 32;

#[derive(Debug)]
struct Row {
    owner: Arc<Owner>,
    rate: Rate,
    ports: Vec<u16>,
}

#[derive(Debug, Default)]
pub(in crate::ui) struct Report {
    rows: Option<Vec<Row>>,
    paused: bool,
    limited: bool,
}

fn snapshot(reading: &Reading, seconds: f64) -> Vec<Row> {
    // PID alone may be reused. Include the recorded ancestry, executable and
    // app identity. Never infer a parent's bytes from a child's connections.
    let mut totals = BTreeMap::new();
    for usage in &reading.apps {
        let owner = &usage.owner;
        if usage.traffic.is_zero() || owner.processes.first().is_none_or(|&pid| pid == 0) {
            continue;
        }
        let key = (&owner.processes, &owner.app, &owner.path);
        let (_, traffic) = totals.entry(key).or_insert((owner, Traffic::default()));
        *traffic += usage.traffic;
    }
    let mut busiest: Vec<_> = totals.into_values().collect();
    busiest.sort_by_key(|(_, bytes)| Reverse(bytes.sum()));
    busiest.truncate(LIMIT);
    // Parent paths are prefixes of their descendants when read root first.
    busiest.sort_by(|(a, _), (b, _)| a.processes.iter().rev().cmp(b.processes.iter().rev()));
    let seconds = seconds.max(0.001);
    let mut ports = BTreeMap::<_, Vec<_>>::new();
    for listener in &reading.listeners {
        let owner = &listener.owner;
        let key = (&owner.processes, &owner.app, &owner.path);
        ports.entry(key).or_default().push(listener.port);
    }
    busiest
        .into_iter()
        .map(|(owner, bytes)| {
            let mut ports = ports.remove(&(&owner.processes, &owner.app, &owner.path)).unwrap_or_default();
            ports.sort_unstable();
            ports.dedup();
            Row {
                owner: Arc::clone(owner),
                rate: Rate { rx: bytes.rx as f64 / seconds, tx: bytes.tx as f64 / seconds },
                ports,
            }
        })
        .collect()
}

impl App {
    pub(in crate::ui) fn update_processes(&mut self, update: &Update) {
        let Some(open) = self.page.as_mut().filter(|p| p.report == Some(Action::Processes)) else {
            return;
        };
        if self.settings.privacy || self.host.remote.is_some() {
            open.processes = Report::default();
        } else if !open.processes.paused {
            open.processes.rows = Some(snapshot(&update.reading, update.seconds));
            open.processes.limited =
                !update.reading.complete
                    || update.reading.apps.iter().any(|u| {
                        !u.traffic.is_zero() && u.owner.processes.first().is_none_or(|&pid| pid == 0)
                    });
            // A short interval can leave the scroll position beyond the end.
            if open.scroll > 0. {
                self.scroll_page(0.);
            }
        }
    }

    pub(in crate::ui) fn process_action(&mut self, action: Action) -> Response {
        if self.is_remote() || self.settings.privacy {
            return Response::Nothing;
        }
        if action == Action::Processes {
            self.show_settings();
            self.page = Some(OpenPage { report: Some(action), ..OpenPage::default() });
        } else if let Some(open) = self.page.as_mut().filter(|p| p.report == Some(Action::Processes))
            && open.processes.rows.is_some()
        {
            open.processes.paused = !open.processes.paused;
        } else {
            return Response::Nothing;
        }
        Response::Redraw
    }
}

// Keep file names from injecting line breaks or direction overrides.
fn plain(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

impl Builder<'_> {
    pub(super) fn process_report(&mut self, app: &App) {
        let t = app.texts();
        let Some(open) = &app.page else { return };
        if app.is_remote() || app.settings.privacy {
            self.open_card(t.processes);
            self.row(t.privacy_hidden, None, 0.);
            self.close_card();
            return;
        }
        let report = &open.processes;
        self.open_card(t.measurement);
        let help = fill(t.processes_help, &[&LIMIT.to_string()]);
        if report.rows.is_some() {
            let (label, button) = if report.paused {
                (t.paused, t.return_to_live)
            } else {
                (t.using_network_now, t.pause_processes)
            };
            self.button(label, Some(&help), button, Action::PauseProcesses);
        } else {
            self.row(t.measuring, Some(&help), 0.);
        }
        self.close_card();
        if cfg!(target_os = "linux") {
            self.buttons(&[(t.workloads, Action::Workloads)]);
        }
        let Some(rows) = &report.rows else { return };
        self.open_card(t.traffic);
        if report.limited {
            self.row(t.monitor_limited, None, 0.);
        } else if rows.is_empty() {
            self.row(t.no_traffic, None, 0.);
        }
        let units = app.units();
        for row in rows {
            let owner = &row.owner;
            let ids = &owner.processes;
            let depth = ids.len() - 1;
            let indent = depth.min(5) as f32 * 12.;
            let x = self.left + PADDING + indent;
            let w = self.width - 2. * PADDING - indent;
            if self.parts.len() > self.card + 1 {
                self.add(Rect::new(x, self.y, w, 1.), Shape::Line, None);
            }
            let name = format!("PID {}    {}", ids[0], plain(&owner.app.name));
            let name = self.canvas.elide(&name, TEXT, w);
            self.add(Rect::new(x, self.y, w, 36.), Shape::Label(name), None);
            self.y += 34.;
            let mut detail = |text: &str| {
                let text = self.canvas.elide(text, SMALL, w);
                self.add(Rect::new(x, self.y, w, 17.), Shape::Help(text), None);
                self.y += 17.;
            };
            detail(&format!("↓ {}    ↑ {}", units.rate(row.rate.rx), units.rate(row.rate.tx)));
            if depth > 0 {
                let chain = ids.iter().rev().map(u32::to_string).collect::<Vec<_>>().join(" → ");
                detail(&format!("PID {chain}"));
            }
            // Filtered starters may skip shells and include a container.
            // They cannot be paired positionally with the PID chain.
            if let Some(via) = owner.app.starters() {
                detail(&fill(t.via, &[&plain(&via)]));
            }
            if !row.ports.is_empty() {
                let ports = row.ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
                detail(&format!("{}    {ports}", t.ports));
            }
            if Path::new(&owner.path).is_absolute() || owner.path.starts_with(r"\Device\") {
                detail(&plain(&owner.path));
            }
            self.y += 10.;
        }
        self.close_card();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Font;
    use crate::model::{AppId, Listener, Usage};
    use crate::ui::{Event, Host, Key};

    fn process(ids: &[u32], starter: &str, rx: u64, tx: u64) -> Usage {
        let owner = Owner {
            app: AppId { name: "node".into(), via: vec![starter.into()] },
            path: if cfg!(windows) { r"C:\tools\node.exe" } else { "/bin/node" }.into(),
            processes: ids.to_vec(),
        };
        Usage { owner: Arc::new(owner), traffic: Traffic { rx, tx }, ..Usage::default() }
    }

    #[test]
    fn parent_rates_are_own_bytes_only_and_starters_remain_distinct() {
        let apps = vec![
            process(&[52, 40], "npm", 6, 8),
            process(&[52, 40], "npm", 4, 2),
            process(&[40], "terminal", 2, 4),
            process(&[52, 60], "editor", 10, 20),
            process(&[], "unknown", 99, 0),
            process(&[0], "zero", 99, 0),
            process(&[5], "idle", 0, 0),
        ];
        let listeners = [(0, 8000), (1, 8000), (3, 9000)]
            .map(|(i, port)| Listener {
                owner: Arc::clone(&apps[i].owner),
                port,
                address: [127, 0, 0, 1].into(),
            })
            .into();
        let reading = Reading { apps, listeners, ..Reading::default() };
        let rows = snapshot(&reading, 2.);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].owner.processes, [40]);
        assert_eq!(rows[0].rate, Rate { rx: 1., tx: 2. });
        assert!(rows[0].ports.is_empty());
        assert_eq!(rows[1].rate, Rate { rx: 5., tx: 5. });
        assert_eq!(rows[1].ports, [8000]);
        assert_eq!(rows[2].owner.app.via, ["editor"]);
        assert_eq!(rows[2].rate, Rate { rx: 5., tx: 10. });
        assert_eq!(rows[2].ports, [9000]);
    }

    #[test]
    fn ranks_after_combining_connections_then_orders_by_ancestry() {
        let mut apps: Vec<_> = (1..=LIMIT as u32 + 1).map(|i| process(&[i], "test", i.into(), 0)).collect();
        apps.push(process(&[1], "test", 1_000, 0));
        let rows = snapshot(&Reading { apps, ..Reading::default() }, 1.);
        assert_eq!(rows.len(), LIMIT);
        assert_eq!(rows[0].owner.processes, [1]);
        assert_eq!(rows[1].owner.processes, [3]);
    }

    #[test]
    fn snapshot_lives_only_on_local_page_and_can_be_paused() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        app.render(560, 460, 1., false);
        app.handle(Event::Key(Key::Commands));
        assert!(app.menu.as_ref().unwrap().names().contains(&app.texts().processes));
        assert_eq!(app.act(Action::Processes), Response::Redraw);
        let update = |apps| Update {
            reading: Reading { apps, complete: true, ..Reading::default() },
            seconds: 1.,
            notice: None,
        };
        let usage = process(&[17, 12], "npm", 25, 1);
        let path = usage.owner.path.clone();
        app.update(update(vec![usage]));
        let has_path = |app: &App| {
            app.page()
                .unwrap()
                .parts
                .iter()
                .any(|part| matches!(&part.shape, Shape::Help(value) if value == &path))
        };
        assert!(has_path(&app));
        app.handle(Event::Key(Key::Space));
        app.update(update(vec![]));
        assert!(has_path(&app));
        app.act(Action::PauseProcesses);
        app.update(update(vec![]));
        assert!(!has_path(&app));
        app.update(update(vec![process(&[17], "npm", 1, 0)]));
        app.settings.privacy = true;
        assert!(!has_path(&app));
        app.stop_monitors();
        assert!(app.page.is_none());
        assert_eq!(app.act(Action::Processes), Response::Nothing);
        app.settings.privacy = false;
        app.host.remote = Some("remote".into());
        assert_eq!(app.act(Action::Processes), Response::Nothing);
        app.handle(Event::Key(Key::Commands));
        assert!(!app.menu.as_ref().unwrap().names().contains(&app.texts().processes));
    }
}
