//! Passive alerts. No polling, tracking files or extra probes.
use super::{Alert, App, Kind, Moment};
use crate::model::{Reading, Route, UNATTRIBUTED};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Default)]
pub(super) struct Watch {
    spike_reported: bool,
    next_spike: f64,
    background: HashMap<String, Background>,
    outages: VecDeque<i64>,
    outage_due: bool,
    direct: Option<(i64, HashSet<String>)>,
}

#[derive(Default)]
struct Background {
    bytes: u64,
    next: f64,
}

impl Watch {
    pub fn outage(&mut self, at: Moment) {
        let now = at.number();
        self.outages.retain(|&t| (0..3600).contains(&(now - t)));
        if self.outages.len() == 2 {
            self.outage_due = true;
        }
        self.outages.push_back(now);
        if self.outages.len() > 120 {
            self.outages.pop_front();
        }
    }

    pub fn route(&mut self, now: Moment, left_vpn: bool) {
        self.direct = left_vpn.then(|| (now.number(), HashSet::new()));
    }

    pub fn observe(&mut self, now: Moment, reading: &Reading, foreground: Option<u32>) {
        for u in &reading.apps {
            let name = &u.owner.app.name;
            if name.is_empty() || name == UNATTRIBUTED || u.traffic.is_zero() {
                continue;
            }
            if let Some((start, apps)) = &mut self.direct
                && (0..=20).contains(&(now.number() - *start))
                && u.route.is_some_and(|route| route != Route::Vpn)
                && u.remote.is_some_and(|r| !crate::geo::is_local(r.address))
                && apps.len() < 5000
            {
                apps.insert(name.clone());
            }
            if let Some(pid) = foreground
                && !u.owner.processes.is_empty()
                && !u.owner.processes.contains(&pid)
                && u.traffic.tx > 0
                && (self.background.len() < 5000 || self.background.contains_key(name))
            {
                let item = self.background.entry(name.clone()).or_default();
                item.bytes = item.bytes.saturating_add(u.traffic.tx);
            }
        }
    }
}

impl App {
    pub(super) fn smart_messages(&mut self, now: Moment, alerts: &mut Vec<Alert>) {
        let time = self.live.measured;
        let watch = &mut self.smart;
        let mut add = |name: &str, kind| alerts.push(Alert { app: name.into(), path: String::new(), kind });
        if let (Some(label), Some(name)) = (&self.insights.spike, &self.insights.spike_app) {
            if !watch.spike_reported && time >= watch.next_spike {
                watch.spike_reported = true;
                add(name, Kind::UploadSpike(label.clone()));
                watch.next_spike = time + 600.;
            }
        } else {
            watch.spike_reported = false;
        }
        if watch.outage_due {
            watch.outage_due = false;
            add("", Kind::RepeatedOutages(watch.outages.len()));
        }
        if let Some((start, apps)) = &watch.direct {
            let elapsed = now.number() - start;
            if (15..=20).contains(&elapsed) && !apps.is_empty() {
                add("", Kind::VpnChange(apps.len()));
            }
            if !(0..15).contains(&elapsed) {
                watch.direct = None;
            }
        }
        // Report at most one app per sample. Other apps retain their counters
        // and a repeat from this app has its own ten-minute cooldown.
        if self.insights.foreground.is_some()
            && let Some((name, item)) = watch
                .background
                .iter_mut()
                .filter(|(_, item)| item.bytes >= 100_000_000 && time >= item.next)
                .max_by(|a, b| a.1.bytes.cmp(&b.1.bytes).then_with(|| b.0.cmp(a.0)))
        {
            add(name, Kind::BackgroundUpload(std::mem::take(&mut item.bytes)));
            item.next = time + 600.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Font;
    use crate::model::{Protocol, Remote, Traffic, Usage};
    use crate::ui::Host;

    #[test]
    fn patch_201_background_apps_have_independent_progress() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        app.insights.foreground = Some(9);
        let mut reading = Reading::default();
        let mut sent = |app: &mut App, name: &str, bytes| {
            let mut owner = crate::model::Owner::from(name);
            owner.processes = vec![8];
            reading.apps = vec![Usage {
                owner: owner.into(),
                traffic: Traffic { rx: 0, tx: bytes },
                ..Usage::default()
            }];
            app.smart.observe(Moment::default(), &reading, Some(9));
        };
        sent(&mut app, "Mail", 90_000_000);
        sent(&mut app, "Drive", 100_000_000);
        let mut alerts = Vec::new();
        app.smart_messages(Moment::default(), &mut alerts);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].app, "Drive");
        sent(&mut app, "Mail", 10_000_000);
        sent(&mut app, "Drive", 100_000_000);
        app.smart_messages(Moment::default(), &mut alerts);
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[1].app, "Mail");
    }

    #[test]
    fn patch_201_new_spike_surviving_cooldown_is_reported_once() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        let mut alerts = Vec::new();
        for (time, active) in [(600., true), (850., false), (1190., true), (1200., true), (1850., true)] {
            app.live.measured = time;
            app.insights.spike = active.then(|| "↑ 9 MB".into());
            app.insights.spike_app = active.then(|| "Sync".into());
            app.smart_messages(Moment::default(), &mut alerts);
            assert_eq!(alerts.len(), if time < 1200. { 1 } else { 2 });
        }
    }

    #[test]
    fn passive_alerts_do_not_repeat_an_active_spike_or_mistake_local_for_public() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        let at = Moment::default();
        app.insights.spike = Some("↑ 75 MB".into());
        app.insights.spike_app = Some("sync".into());
        app.smart.route(at, true);
        let mut reading = Reading::default();
        for (name, ip) in [("lan", [192, 168, 1, 2]), ("sync", [8, 8, 8, 8]), ("sync", [8, 8, 4, 4])] {
            reading.apps.push(Usage {
                owner: std::sync::Arc::new(name.into()),
                route: Some(Route::WiFi),
                remote: Some(Remote { address: ip.into(), protocol: Protocol::Tcp, port: 443 }),
                traffic: Traffic { tx: 1, rx: 0 },
                ..Default::default()
            });
        }
        app.smart.observe(at, &reading, None);
        let mut alerts = Vec::new();
        app.smart_messages(at, &mut alerts);
        assert!(matches!(alerts.pop().unwrap().kind, Kind::UploadSpike(_)));
        for seconds in [1, 5, 9] {
            app.smart.outage(Moment { seconds, ..at });
        }
        app.smart_messages(Moment { seconds: 15, ..at }, &mut alerts);
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[0].kind, Kind::RepeatedOutages(3));
        assert_eq!(alerts[1].kind, Kind::VpnChange(1));
        alerts.clear();
        app.live.measured = 900.;
        app.smart_messages(at, &mut alerts);
        assert!(alerts.is_empty());
    }
}
