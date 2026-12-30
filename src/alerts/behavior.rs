//! Local baselines for the optional behavior alert. Only use traffic for which
//! we know both the app and the remote address. No remote addresses are kept.

use super::{
    Alert, Date, FIRST_RANDOM_PORT, Kind, LEARNING_DAYS, Listener, MOST_KNOWN, MOST_PORTS, Moment,
    NOTEWORTHY, Network, QUIET, Reading, Traffic, UNATTRIBUTED, fingerprint, geo,
};
use crate::model::Owner;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

const MOST_NETWORKS: usize = 16;
const SAMPLES: usize = 15;
const MIN_SAMPLES: usize = 5;
const MIN_UPLOAD: u64 = 10_000_000;

#[derive(Clone, Debug, Default)]
pub(super) struct Behavior {
    /// Keyed by the fingerprint of the app name.
    profiles: BTreeMap<u64, Profile>,
    seconds: f64,
}

#[derive(Clone, Debug, Default)]
struct Profile {
    days: u8,
    last: Date,
    /// One bit per hour on the user's clock.
    hours: u32,
    networks: BTreeSet<u32>,
    /// Whether we have seen this port listening on all interfaces.
    ports: BTreeMap<u16, bool>,
    /// Sent bytes per active minute, oldest first.
    uploads: VecDeque<u64>,
    quiet_until: i64,
    reported_hour: bool,
    reported_network: bool,
    // These partial counts stay in memory.
    hour_bytes: (u8, u64),
    pending: BTreeMap<u32, u64>,
    minute: Option<Minute>,
}

#[derive(Clone, Debug)]
struct Minute {
    owner: Arc<Owner>,
    traffic: Traffic,
    /// When an interval straddles a minute, carry its remaining bytes forward.
    carry: Traffic,
}

impl Minute {
    fn add(&mut self, traffic: Traffic, remainder: f64) {
        let carry = Traffic {
            rx: (traffic.rx as f64 * remainder) as u64,
            tx: (traffic.tx as f64 * remainder) as u64,
        };
        self.traffic += traffic.saturating_sub(carry);
        self.carry += carry;
    }
}

impl Behavior {
    pub(super) fn is_empty(&self) -> bool {
        self.profiles.is_empty()
    }

    fn profile(&mut self, app: &str) -> Option<&mut Profile> {
        let id = fingerprint(app);
        if self.profiles.len() >= MOST_KNOWN {
            return self.profiles.get_mut(&id);
        }
        Some(self.profiles.entry(id).or_default())
    }

    pub(super) fn record(
        &mut self,
        reading: &Reading,
        seconds: f64,
        now: Moment,
        alerts: &mut Vec<Alert>,
    ) -> bool {
        let mut changed = self.listeners(&reading.listeners, alerts);
        // Skip rates across gaps. For ordinary intervals, split the sample in
        // proportion to the measured time on either side of the minute.
        let gap = !(0.0..=60.0).contains(&seconds);
        self.seconds += seconds;
        let remainder = if self.seconds > 60.0 && !gap { (self.seconds - 60.0) / seconds } else { 0.0 };
        for usage in &reading.apps {
            let Some(remote) = usage.remote else { continue };
            let app = &usage.owner.app.name;
            if usage.traffic.is_zero() || app == UNATTRIBUTED || geo::is_local(remote.address) {
                continue;
            }
            let Some(profile) = self.profile(app) else { continue };
            let mut report = |kind| {
                alerts.push(Alert { app: app.clone(), path: usage.owner.path.clone(), kind });
            };
            if now.date > profile.last {
                profile.days = profile.days.saturating_add(1);
                profile.last = now.date;
                profile.reported_hour = false;
                profile.reported_network = false;
                profile.hour_bytes = (0, 0);
                profile.pending.clear();
                changed = true;
            }
            let bytes = usage.traffic.sum();
            changed |= profile.hour(((now.seconds / 3600) % 24) as u8, bytes, &mut report);
            if profile.networks.len() < MOST_NETWORKS
                && let Some(network) = geo::place(remote.address).network
            {
                changed |= profile.network(network, bytes, &mut report);
            }
            if !gap {
                let minute = profile.minute.get_or_insert_with(|| Minute {
                    owner: usage.owner.clone(),
                    traffic: Traffic::default(),
                    carry: Traffic::default(),
                });
                minute.add(usage.traffic, remainder);
            }
        }
        if gap || self.seconds >= 60.0 {
            for profile in self.profiles.values_mut() {
                let Some(Minute { owner, traffic, carry }) = profile.minute.take() else { continue };
                if !gap && !traffic.is_zero() {
                    if let Some(kind) = profile.upload(traffic, now) {
                        alerts.push(Alert { app: owner.app.name.clone(), path: owner.path.clone(), kind });
                    }
                    changed = true;
                }
                if !carry.is_zero() {
                    profile.minute = Some(Minute { owner, traffic: carry, carry: Traffic::default() });
                }
            }
            self.seconds = if gap { 0.0 } else { self.seconds - 60.0 };
        }
        changed
    }

    fn listeners(&mut self, listeners: &[Listener], alerts: &mut Vec<Alert>) -> bool {
        // A simultaneous IPv4 and IPv6 pair counts as one observation.
        let mut open = BTreeMap::new();
        for Listener { owner, address, port } in listeners {
            let app = &owner.app.name;
            if app == UNATTRIBUTED || *port == 0 || *port >= FIRST_RANDOM_PORT {
                continue;
            }
            let (_, all) = open.entry((app, *port)).or_insert((&owner.path, false));
            *all |= address.is_unspecified();
        }
        let mut changed = false;
        for ((app, port), (path, all)) in open {
            let Some(profile) = self.profile(app) else { continue };
            let room = profile.ports.len() < MOST_PORTS;
            match profile.ports.get_mut(&port) {
                None if room => {
                    profile.ports.insert(port, all);
                    changed = true;
                }
                Some(known) if !*known && all => {
                    *known = true;
                    changed = true;
                    let duplicate = alerts.iter().any(|a| &a.app == app && a.kind == Kind::NewPort(port));
                    if !duplicate {
                        alerts.push(Alert {
                            app: app.clone(),
                            path: path.clone(),
                            kind: Kind::WiderPort(port),
                        });
                    }
                }
                _ => {}
            }
        }
        changed
    }

    pub(super) fn write(&self, mut add: impl FnMut(&str, &str)) {
        for (id, profile) in &self.profiles {
            let mut line = format!(
                "{id:016x} {} {} {} {} {} {}",
                profile.days,
                profile.last,
                profile.hours,
                profile.quiet_until,
                profile.reported_hour,
                profile.reported_network
            );
            for sent in &profile.uploads {
                line.push_str(&format!(" u{sent}"));
            }
            for number in &profile.networks {
                line.push_str(&format!(" n{number}"));
            }
            for (port, all) in &profile.ports {
                line.push_str(&format!(" {}{port}", if *all { 'a' } else { 'p' }));
            }
            add("behavior", &line);
        }
    }

    pub(super) fn read(&mut self, line: &str) {
        if self.profiles.len() < MOST_KNOWN
            && let Some((id, profile)) = Profile::read(line)
        {
            self.profiles.insert(id, profile);
        }
    }
}

impl Profile {
    fn read(line: &str) -> Option<(u64, Self)> {
        let mut words = line.split_whitespace();
        let id = u64::from_str_radix(words.next()?, 16).ok()?;
        let mut this = Self {
            days: words.next()?.parse().ok()?,
            last: Date::read(words.next()?)?,
            hours: words.next()?.parse().ok()?,
            quiet_until: words.next()?.parse().ok()?,
            reported_hour: words.next()?.parse().ok()?,
            reported_network: words.next()?.parse().ok()?,
            ..Self::default()
        };
        if this.hours >= 1 << 24 || this.quiet_until < 0 {
            return None;
        }
        for word in words {
            let value = word.get(1..)?;
            match word.as_bytes()[0] {
                b'u' if this.uploads.len() < SAMPLES => this.uploads.push_back(value.parse().ok()?),
                b'n' if this.networks.len() < MOST_NETWORKS => {
                    this.networks.insert(value.parse().ok()?);
                }
                b'a' | b'p' if this.ports.len() < MOST_PORTS => {
                    let port = value.parse().ok()?;
                    if !(1..FIRST_RANDOM_PORT).contains(&port) {
                        return None;
                    }
                    this.ports.insert(port, word.starts_with('a'));
                }
                _ => return None,
            }
        }
        Some((id, this))
    }

    fn hour(&mut self, hour: u8, bytes: u64, report: &mut impl FnMut(Kind)) -> bool {
        if self.hours & (1 << hour) != 0 {
            return false;
        }
        if self.hour_bytes.0 != hour {
            self.hour_bytes = (hour, 0);
        }
        self.hour_bytes.1 = self.hour_bytes.1.saturating_add(bytes);
        if self.hour_bytes.1 < NOTEWORTHY {
            return false;
        }
        // Allow an hour either side of an established routine, across midnight too.
        let nearby = (1 << ((hour + 23) % 24)) | (1 << ((hour + 1) % 24));
        if self.days > LEARNING_DAYS && self.hours != 0 && self.hours & nearby == 0 && !self.reported_hour {
            self.reported_hour = true;
            report(Kind::UnusualHour(hour));
        }
        self.hours |= 1 << hour;
        true
    }

    fn network(&mut self, network: Network, bytes: u64, report: &mut impl FnMut(Kind)) -> bool {
        let number = network.number;
        if self.networks.contains(&number) {
            return false;
        }
        if self.days > LEARNING_DAYS {
            if self.pending.len() >= MOST_NETWORKS && !self.pending.contains_key(&number) {
                return false;
            }
            let pending = self.pending.entry(number).or_default();
            *pending = pending.saturating_add(bytes);
            if *pending < NOTEWORTHY {
                return false;
            }
            self.pending.remove(&number);
            if !self.reported_network && !self.networks.is_empty() {
                self.reported_network = true;
                report(Kind::NewNetwork(network));
            }
        }
        self.networks.insert(number)
    }

    fn upload(&mut self, traffic: Traffic, now: Moment) -> Option<Kind> {
        // Compare before updating. The median resists occasional large transfers.
        let sent = traffic.tx;
        let mut alert = None;
        if self.days > LEARNING_DAYS
            && self.uploads.len() >= MIN_SAMPLES
            && sent >= MIN_UPLOAD
            && sent >= traffic.rx.saturating_mul(2)
            && now.number() >= self.quiet_until
        {
            let mut samples = Vec::from(self.uploads.clone());
            samples.sort_unstable();
            let usual = samples[samples.len() / 2];
            if sent >= usual.saturating_mul(5) {
                self.quiet_until = now.number() + (QUIET * 60) as i64;
                alert = Some(Kind::UnusualUpload { sent, usual });
            }
        }
        if self.uploads.len() == SAMPLES {
            self.uploads.pop_front();
        }
        self.uploads.push_back(sent);
        alert
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sample_across_a_minute_is_counted_once() {
        let mut minute = Minute {
            owner: Arc::new(Owner::from("test")),
            traffic: Traffic { rx: 2, tx: 3 },
            carry: Traffic::default(),
        };
        minute.add(Traffic { rx: 7, tx: 100 }, 0.25);
        assert_eq!(minute.traffic, Traffic { rx: 8, tx: 78 });
        assert_eq!(minute.carry, Traffic { rx: 1, tx: 25 });
    }

    #[test]
    fn invalid_profiles_and_excess_samples_are_ignored() {
        let prefix = "ab 3 2026-12-10 32 0 false false";
        let mut behavior = Behavior::default();
        for suffix in [" a0", " p65535", " ß", " u-1", " unknown"] {
            behavior.read(&format!("{prefix}{suffix}"));
        }
        behavior.read(&format!("{prefix}{}", " u1".repeat(SAMPLES + 1)));
        let networks = (1..=MOST_NETWORKS + 1).map(|id| format!(" n{id}")).collect::<String>();
        behavior.read(&format!("{prefix}{networks}"));
        assert!(behavior.is_empty());
        behavior.read(&format!("{prefix}{}", " u1".repeat(SAMPLES)));
        assert_eq!(behavior.profiles[&0xab].uploads.len(), SAMPLES);
    }
}
