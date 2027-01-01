//! Aggregate only app and address coverage. Do not store new endpoint history.
use super::App;
use crate::model::{Reading, Traffic, UNATTRIBUTED};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Insights {
    pub seen: u64,
    pub named: u64,
    pub addressed: u64,
    pub foreground: Option<u32>,
    pub background: HashMap<String, Traffic>,
    pub spike: Option<String>,
    next: f64,
}

impl Insights {
    pub fn record(&mut self, reading: &Reading) {
        let mut measured = 0;
        for usage in &reading.apps {
            let bytes = usage.traffic.sum();
            measured += bytes;
            let owner = &usage.owner;
            if owner.app.name == UNATTRIBUTED || owner.app.name.is_empty() {
                continue;
            }
            self.named += bytes;
            if usage.remote.is_some() {
                self.addressed += bytes;
            }
            if let Some(pid) = self.foreground
                && !owner.processes.is_empty()
                && !owner.processes.contains(&pid)
                && bytes > 0
            {
                if let Some(total) = self.background.get_mut(&owner.app.name) {
                    *total += usage.traffic;
                } else if self.background.len() < 5000 {
                    self.background.insert(owner.app.name.clone(), usage.traffic);
                }
            }
        }
        // App counters may count a VPN transfer twice. Never label a ratio
        // to the physical interface as a percentage in that case.
        self.seen += measured.max(reading.total.sum());
    }
}

impl App {
    pub(super) fn update_spike(&mut self) {
        let now = self.live.measured;
        if now < self.insights.next || now < 600. {
            return;
        }
        self.insights.next = now + 10.;
        self.insights.spike = None;
        let Some((recent, prior)) = self.live.overall.upload_windows() else { return };
        if prior < 100_000. || recent < 5_000_000. || recent < prior * 2. {
            return;
        }
        let mut amounts = HashMap::<&str, f64>::new();
        for (id, app) in &self.live.apps {
            *amounts.entry(&id.name).or_default() += app.series.rate_during(0., 300.).tx;
        }
        let total: f64 = amounts.values().sum();
        let Some((name, amount)) = amounts
            .into_iter()
            .filter(|(n, _)| *n != UNATTRIBUTED)
            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(a.0)))
        else {
            return;
        };
        if amount <= 0. {
            return;
        }
        let u = self.units();
        self.insights.spike = Some(format!(
            "↑ {} +{} · {} {}",
            self.texts().last_five,
            u.share(recent / prior - 1.),
            name,
            u.share(amount / total)
        ));
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn observe_foreground(&mut self, pid: Option<u32>) {
        self.insights.foreground =
            pid.filter(|_| !self.settings.privacy && !self.sharing && !self.is_remote());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Owner, Protocol, Remote, Usage};
    use std::sync::Arc;

    #[test]
    fn upload_comparison_requires_two_complete_windows_and_rejects_gaps() {
        let mut app = App::new(crate::gfx::Font::system().unwrap(), crate::ui::Host::default());
        for tx in [1_000_000, 8_000_000] {
            let traffic = Traffic { tx, rx: 0 };
            let reading = Reading {
                total: traffic,
                complete: true,
                apps: vec![Usage { owner: Arc::new(Owner::from("Drive")), traffic, ..Usage::default() }],
                ..Reading::default()
            };
            app.live.apply(reading, 300.);
            app.update_spike();
            assert_eq!(app.insights.spike.is_some(), tx == 8_000_000);
        }
        assert!(app.insights.spike.as_ref().unwrap().contains("Drive"));
        app.live.gap(10.);
        assert!(app.live.overall.upload_windows().is_none());
    }

    #[test]
    fn coverage_includes_the_gap_and_ignores_the_foreground_process_tree() {
        let mut i = Insights { foreground: Some(3), ..Insights::default() };
        let row = |pid, remote| Usage {
            owner: Arc::new(Owner { app: "chat".into(), processes: vec![pid, 2], ..Owner::default() }),
            traffic: Traffic { rx: 40, tx: 10 },
            remote,
            ..Usage::default()
        };
        let remote = Remote { address: [8, 8, 8, 8].into(), port: 443, protocol: Protocol::Tcp };
        i.record(&Reading {
            total: Traffic { rx: 200, tx: 0 },
            apps: vec![row(3, Some(remote)), row(4, None)],
            ..Reading::default()
        });
        assert_eq!((i.seen, i.named, i.addressed), (200, 100, 50));
        assert_eq!(i.background["chat"].sum(), 50);
    }
}
