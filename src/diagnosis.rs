//! Explains in one sentence why the connection feels slow.
//!
//! A far server is slow without anything being wrong. So every connection is
//! compared with itself: when its latency rises far above the best it had, its
//! packets are waiting in a queue somewhere. If this computer moves a lot of data
//! at the same time, that is the likely reason.

use crate::model::{AppId, AppTraffic, Rate, Series};
use std::collections::{HashMap, VecDeque};

/// Seconds that a judgement about speed and latency looks back.
const WINDOW: f64 = 10.0;
/// Loss is rare, so it needs more time.
const LOSS_WINDOW: f64 = 60.0;
/// A finding stays this many seconds after it stopped being true, because
/// nobody can read a sentence that comes and goes.
const LINGER: f64 = 10.0;
/// Latency has to rise by this many seconds, and to twice its best.
const RISE: f64 = 0.06;
/// Slower traffic, in bytes per second, fills no connection.
const BUSY: f64 = 100_000.0;
/// Bytes that have to be sent before lost ones say anything.
const ENOUGH: u64 = 1_000_000;
const MUCH_LOSS: f64 = 0.03;

/// Latency of connections compared with the best each of them had.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Strain {
    /// Busy connections count more than quiet ones.
    weight: f64,
    latency: f64,
    best: f64,
    connections: u32,
    /// Those that are much slower than they were.
    slow: u32,
    /// How many measurements were added up.
    readings: u32,
    sent: u64,
    resent: u64,
}

impl Strain {
    /// `resent` is the part of the sent bytes that had to be sent again.
    pub fn new(sent: u64, resent: u64) -> Self {
        Self { readings: 1, sent, resent, ..Self::default() }
    }

    /// Adds a connection that moved `weight` bytes.
    pub fn add(&mut self, weight: f64, latency: f64, best: f64) {
        self.weight += weight;
        self.latency += latency * weight;
        self.best += best * weight;
        self.connections += 1;
        self.slow += u32::from(rose(best, latency));
    }

    fn merge(&mut self, other: &Self) {
        self.weight += other.weight;
        self.latency += other.latency;
        self.best += other.best;
        self.connections += other.connections;
        self.slow += other.slow;
        self.readings += other.readings;
        self.sent += other.sent;
        self.resent += other.resent;
    }

    /// Best and current latency, if it rose enough to notice.
    fn risen(&self) -> Option<(f64, f64)> {
        let (best, latency) = (self.best / self.weight, self.latency / self.weight);
        (self.weight > 0.0 && rose(best, latency)).then_some((best, latency))
    }
}

fn rose(best: f64, latency: f64) -> bool {
    latency >= best + RISE && latency >= best * 2.0
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Finding {
    /// Nothing to judge by yet.
    #[default]
    Unknown,
    Fine,
    /// This computer uses the connection fully.
    Full {
        upload: bool,
        /// The app that causes most of it, if there is one.
        app: Option<AppId>,
        /// Latency at its best and now, in seconds.
        latency: (f64, f64),
    },
    /// Everything got slower, but not because of this computer.
    Elsewhere {
        latency: (f64, f64),
    },
    /// Share of the sent data that got lost.
    Losing(f64),
}

impl Finding {
    pub fn is_problem(&self) -> bool {
        !matches!(self, Self::Unknown | Self::Fine)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Diagnosis {
    /// Newest first, with the seconds each one took.
    strains: VecDeque<(f64, Strain)>,
    finding: Finding,
    /// Seconds since `finding` was last true.
    outdated: f64,
}

impl Diagnosis {
    pub fn finding(&self) -> &Finding {
        &self.finding
    }

    pub fn update(
        &mut self,
        overall: &Series,
        apps: &HashMap<AppId, AppTraffic>,
        strain: Strain,
        seconds: f64,
    ) {
        self.strains.push_front((seconds, strain));
        let mut age = 0.0;
        self.strains.retain(|(seconds, _)| {
            let keep = age < LOSS_WINDOW;
            age += seconds;
            keep
        });
        let new = self.judge(overall, apps);
        self.outdated += seconds;
        if new.is_problem() || !self.finding.is_problem() || self.outdated > LINGER {
            self.finding = new;
            self.outdated = 0.0;
        }
    }

    /// Everything measured in the last `window` seconds.
    fn during(&self, window: f64) -> Strain {
        let (mut sum, mut age) = (Strain::default(), 0.0);
        for (seconds, strain) in &self.strains {
            if age >= window {
                break;
            }
            sum.merge(strain);
            age += seconds;
        }
        sum
    }

    fn judge(&self, overall: &Series, apps: &HashMap<AppId, AppTraffic>) -> Finding {
        let (now, longer) = (self.during(WINDOW), self.during(LOSS_WINDOW));
        if let Some(latency) = now.risen() {
            let (moved, seconds) = overall.moved(WINDOW);
            let mean = Rate { rx: moved.rx / seconds, tx: moved.tx / seconds };
            if let Some(upload) = full_direction(mean, overall.peak()) {
                return Finding::Full { upload, app: main_app(apps, upload), latency };
            }
            // A single slow server is that server's problem.
            if now.slow >= 2 * now.readings && now.slow * 2 >= now.connections {
                return Finding::Elsewhere { latency };
            }
        }
        let lost = longer.resent as f64 / longer.sent.max(1) as f64;
        if longer.sent >= ENOUGH && lost >= MUCH_LOSS {
            return Finding::Losing(lost);
        }
        if longer.weight > 0.0 { Finding::Fine } else { Finding::Unknown }
    }
}

/// Whether the upload or the download is as fast as it gets. We do not know how
/// fast the connection could be, only how fast it was.
fn full_direction(now: Rate, peak: Rate) -> Option<bool> {
    let full = |now: f64, peak: f64| now >= BUSY && now >= peak / 2.0;
    // A download also sends some data, to confirm what arrived.
    if full(now.tx, peak.tx) && now.tx * 10.0 >= now.rx {
        return Some(true);
    }
    full(now.rx, peak.rx).then_some(false)
}

/// The app that moves more than all others together.
fn main_app(apps: &HashMap<AppId, AppTraffic>, upload: bool) -> Option<AppId> {
    let moved = apps.iter().map(|(id, app)| {
        let (moved, _) = app.series.moved(WINDOW);
        (id, if upload { moved.tx } else { moved.rx })
    });
    let (mut sum, mut top) = (0.0, None);
    for (id, bytes) in moved {
        sum += bytes;
        if top.is_none_or(|(_, most)| bytes > most) {
            top = Some((id, bytes));
        }
    }
    top.filter(|(_, bytes)| *bytes > 0.0 && *bytes >= sum / 2.0).map(|(id, _)| id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Model, Owner, Protocol, Quality, Reading, Remote, Traffic, Usage};
    use std::assert_matches;
    use std::sync::Arc;

    /// Name, address, bytes received, bytes sent, latency, bytes sent again.
    type Flow = (&'static str, u8, u64, u64, f64, u64);

    fn feed(model: &mut Model, seconds: usize, flows: &[Flow]) -> Finding {
        for _ in 0..seconds {
            let mut total = Traffic::default();
            let mut apps = Vec::new();
            for (name, address, rx, tx, latency, resent) in flows {
                let traffic = Traffic { rx: *rx, tx: *tx };
                total += traffic;
                let address = [8, 8, 8, *address].into();
                apps.push(Usage {
                    udp_without_peer: crate::model::Traffic::default(),
                    owner: Arc::new(Owner::from(*name)),
                    remote: Some(Remote { address, port: 443, protocol: Protocol::Tcp }),
                    route: None,
                    traffic,
                    quality: Quality::new(*latency, 0.0, *resent, traffic),
                });
            }
            model.apply(Reading { total, apps, complete: true, ..Reading::default() }, 1.0);
        }
        model.diagnosis.finding().clone()
    }

    const CHAT: Flow = ("chat", 1, 2_000, 2_000, 0.02, 0);

    #[test]
    fn names_the_app_that_fills_the_upload() {
        let mut model = Model::default();
        assert_eq!(feed(&mut model, 1, &[]), Finding::Unknown);
        assert_eq!(feed(&mut model, 5, &[CHAT, ("sync", 2, 0, 1_000, 0.02, 0)]), Finding::Fine);
        let busy = [("chat", 1, 2_000, 2_000, 0.2, 0), ("sync", 2, 20_000, 900_000, 0.2, 0)];
        let Finding::Full { upload, app, latency } = feed(&mut model, 10, &busy) else { panic!() };
        assert_eq!((upload, app), (true, Some("sync".into())));
        assert!((latency.0 - 0.02).abs() < 0.001 && (latency.1 - 0.2).abs() < 0.01, "{latency:?}");
        // It stays for a moment, so that it can be read.
        assert!(feed(&mut model, 12, &[CHAT]).is_problem());
        assert_eq!(feed(&mut model, 15, &[CHAT]), Finding::Fine);
    }

    #[test]
    fn a_download_is_not_mistaken_for_an_upload() {
        let mut model = Model::default();
        feed(&mut model, 5, &[("game", 1, 1_000, 1_000, 0.03, 0)]);
        let finding = feed(&mut model, 10, &[("game", 1, 9_000_000, 250_000, 0.3, 0)]);
        assert_matches!(finding, Finding::Full { upload: false, app: Some(_), .. });
        let mut model = Model::default();
        let quiet = [("a", 1, 9, 9, 0.02, 0), ("b", 2, 9, 9, 0.02, 0), ("c", 3, 9, 9, 0.02, 0)];
        feed(&mut model, 5, &quiet);
        let busy = quiet.map(|(name, address, ..)| (name, address, 900_000, 9, 0.2, 0));
        assert_matches!(feed(&mut model, 10, &busy), Finding::Full { app: None, .. });
    }

    #[test]
    fn far_servers_are_not_a_problem() {
        let mut model = Model::default();
        let far = ("shop", 9, 5_000, 5_000, 0.4, 0);
        assert_eq!(feed(&mut model, 5, &[CHAT]), Finding::Fine);
        assert_eq!(feed(&mut model, 20, &[CHAT, far]), Finding::Fine);
        // One server that gets slower is not the connection either.
        let slower = ("shop", 9, 5_000, 5_000, 0.9, 0);
        assert_eq!(feed(&mut model, 20, &[CHAT, slower]), Finding::Fine);
    }

    #[test]
    fn slowness_without_traffic_comes_from_elsewhere() {
        let mut model = Model::default();
        let two = |latency| [("a", 1, 2_000, 2_000, latency, 0), ("b", 2, 2_000, 2_000, latency, 0)];
        assert_eq!(feed(&mut model, 5, &two(0.02)), Finding::Fine);
        assert_matches!(feed(&mut model, 10, &two(0.3)), Finding::Elsewhere { .. });
    }

    #[test]
    fn lost_data_is_noticed() {
        let mut model = Model::default();
        let finding = feed(&mut model, 20, &[("sync", 1, 0, 90_000, 0.02, 9_000)]);
        let Finding::Losing(share) = finding else { panic!("{finding:?}") };
        assert!((share - 0.0909).abs() < 0.001);
    }
}
