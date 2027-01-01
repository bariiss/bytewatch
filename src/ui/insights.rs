//! Aggregate only app and address coverage. Do not store new endpoint history.
use super::App;
use crate::model::{Reading, Route, Traffic, UNATTRIBUTED};
use crate::units::Format;
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Insights {
    pub physical: u64,
    pub seen: u64,
    pub named: u64,
    /// Part of named traffic explicitly observed on a VPN route.
    pub vpn: u64,
    pub addressed: u64,
    pub foreground: Option<u32>,
    pub background: HashMap<String, Traffic>,
    pub spike: Option<String>,
    pub(super) spike_app: Option<String>,
    next: f64,
}

impl Insights {
    pub fn record(&mut self, reading: &Reading) {
        self.physical += reading.total.sum();
        let mut measured = 0;
        for usage in &reading.apps {
            let bytes = usage.traffic.sum();
            measured += bytes;
            let owner = &usage.owner;
            if owner.app.name == UNATTRIBUTED || owner.app.name.is_empty() {
                continue;
            }
            self.named += bytes;
            if usage.route == Some(Route::Vpn) {
                self.vpn += bytes;
            }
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

pub(super) fn upload_change(units: Format, recent: f64, prior: f64) -> String {
    let sign = if recent >= prior { "+" } else { "−" };
    let delta = (recent - prior).abs();
    // A percentage is undefined at zero and misleading for tiny baselines.
    let amount = if prior < 100_000. { units.bytes(delta) } else { units.share(delta / prior) };
    format!("{sign}{amount}")
}

impl App {
    pub(super) fn update_spike(&mut self) {
        let now = self.live.measured;
        if now < self.insights.next || now < 600. {
            return;
        }
        self.insights.next = now + 10.;
        self.insights.spike = None;
        self.insights.spike_app = None;
        let Some((recent, prior)) = self.live.overall.upload_windows() else { return };
        if recent.round() < 5_000_000. || recent.round() < prior.round() * 2. {
            return;
        }
        // Combine launchers before ranking so a process changing its parent
        // cannot make an otherwise steady app look like a new uploader.
        let mut changes = HashMap::<&str, f64>::new();
        for (id, app) in &self.live.apps {
            if id.name == UNATTRIBUTED || id.name.is_empty() {
                continue;
            }
            let (current, previous) = app.series.observed_uploads();
            *changes.entry(&id.name).or_default() += current - previous;
        }
        let units = self.units();
        let mut label = format!("↑ {} {}", self.texts().last_five, upload_change(units, recent, prior));
        if let Some((name, increase)) = changes
            .into_iter()
            .map(|(name, delta)| (name, delta.round()))
            .filter(|(_, increase)| *increase > 0.)
            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(a.0)))
        {
            label.push_str(&format!(" · {name} +{}", units.bytes(increase)));
            self.insights.spike_app = Some(name.to_owned());
        }
        self.insights.spike = Some(label);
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

    fn upload(name: &str, tx: u64) -> Usage {
        Usage { owner: Arc::new(Owner::from(name)), traffic: Traffic { tx, rx: 0 }, ..Usage::default() }
    }

    fn window(app: &mut App, tx: u64, apps: Vec<Usage>) {
        let reading = Reading { total: Traffic { tx, rx: 0 }, apps, ..Reading::default() };
        app.live.apply(reading, 300.);
        app.update_spike();
    }

    #[test]
    fn upload_comparison_requires_two_complete_windows_and_rejects_gaps() {
        let mut app = App::new(crate::gfx::Font::system().unwrap(), crate::ui::Host::default());
        window(&mut app, 1_000_000, vec![upload("Drive", 1_000_000)]);
        assert!(app.insights.spike.is_none());
        window(&mut app, 8_000_000, vec![upload("Drive", 8_000_000)]);
        assert!(app.insights.spike.as_ref().unwrap().contains("Drive"));
        app.live.gap(10.);
        window(&mut app, 32_000_000, vec![upload("Drive", 32_000_000)]);
        assert!(app.live.overall.upload_windows().is_none());
        assert!(app.insights.spike.is_none() && app.insights.spike_app.is_none());
    }

    #[test]
    fn spike_ranks_growth_across_launchers_including_new_apps() {
        let mut app = App::new(crate::gfx::Font::system().unwrap(), crate::ui::Host::default());
        let mut old = upload("Steady", 6_000_000);
        Arc::make_mut(&mut old.owner).app.via.push("Terminal".into());
        window(&mut app, 6_000_000, vec![old]);
        window(
            &mut app,
            12_000_000,
            vec![upload("Steady", 6_000_000), upload("Drive", 4_000_000), upload("Chat", 2_000_000)],
        );
        assert_eq!(app.insights.spike_app.as_deref(), Some("Drive"));
        let label = app.insights.spike.as_deref().unwrap();
        assert!(label.contains("+100%") && label.contains(&format!("Drive +{}", app.units().bytes(4e6))));
        // Unattributed growth can trigger a warning, but cannot implicate a steady app.
        window(&mut app, 24_000_000, vec![upload("Steady", 6_000_000)]);
        assert!(app.insights.spike.is_some() && app.insights.spike_app.is_none());
    }

    #[test]
    fn spike_from_a_quiet_baseline_uses_bytes_and_respects_both_thresholds() {
        for prior in [0, 1, 99_999] {
            let mut app = App::new(crate::gfx::Font::system().unwrap(), crate::ui::Host::default());
            window(&mut app, prior, vec![upload("Drive", prior)]);
            window(&mut app, 5_000_000, vec![upload("Drive", 5_000_000)]);
            assert_eq!(app.insights.spike_app.as_deref(), Some("Drive"));
            let label = app.insights.spike.as_deref().unwrap();
            assert!(!label.contains('%') && label.contains(&app.units().bytes((5_000_000 - prior) as f64)));
            window(&mut app, 9_999_999, vec![upload("Drive", 9_999_999)]);
            assert!(app.insights.spike.is_none() && app.insights.spike_app.is_none());
        }
        let mut app = App::new(crate::gfx::Font::system().unwrap(), crate::ui::Host::default());
        window(&mut app, 0, vec![]);
        window(&mut app, 4_999_999, vec![upload("Drive", 4_999_999)]);
        assert!(app.insights.spike.is_none());
    }

    #[test]
    fn vpn_bytes_are_a_subset_of_app_traffic_independent_of_physical_bytes() {
        let mut stats = Insights::default();
        stats.record(&Reading {
            total: Traffic { tx: 110, rx: 0 },
            apps: vec![
                Usage { route: Some(Route::Vpn), ..upload("Mail", 100) },
                Usage { route: Some(Route::WiFi), ..upload("Tunnel", 110) },
            ],
            ..Reading::default()
        });
        stats.record(&Reading { total: Traffic { tx: 50, rx: 0 }, ..Reading::default() });
        assert_eq!((stats.physical, stats.named, stats.vpn), (160, 210, 100));
        assert_eq!(stats.seen, 260);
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
