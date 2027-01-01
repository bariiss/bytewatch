//! Configurable transfer thresholds. Only the rules survive a restart.
//! A sample is attributed to its end, as with the hourly usage alert.
use super::{Alert, BTreeMap, Kind, Rules, Traffic, VecDeque, Watcher};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Upload,
    Download,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transfer {
    pub direction: Direction,
    pub bytes: u64,
    pub minutes: u8,
}

impl Default for Transfer {
    fn default() -> Self {
        Self { direction: Direction::Upload, bytes: 100_000_000, minutes: 5 }
    }
}

impl Transfer {
    pub(crate) fn read(value: &str) -> Option<(&str, Self)> {
        let mut fields = value.splitn(4, ' ');
        let direction = match fields.next()? {
            "up" => Direction::Upload,
            "down" => Direction::Download,
            "both" => Direction::Both,
            _ => return None,
        };
        let bytes = fields.next()?.parse().ok()?;
        let minutes = fields.next()?.parse().ok()?;
        let app = fields.next()?;
        if app.trim().is_empty()
            || app.contains(char::is_control)
            || !(1..1_000_000_000_000_000_000).contains(&bytes)
            || !(1..=60).contains(&minutes)
        {
            return None;
        }
        Some((app, Self { direction, bytes, minutes }))
    }

    pub(crate) fn write(self, app: &str) -> String {
        let direction = match self.direction {
            Direction::Upload => "up",
            Direction::Download => "down",
            Direction::Both => "both",
        };
        format!("{direction} {} {} {app}", self.bytes, self.minutes)
    }
}

#[derive(Clone, Debug)]
pub(super) struct Window {
    pub(super) rule: Transfer,
    // At most an hour of nonempty samples at the selected measurement interval.
    samples: VecDeque<(f64, u128)>,
    total: u128,
    quiet_until: f64,
}

impl Window {
    fn new(rule: Transfer) -> Self {
        Self { rule, samples: VecDeque::new(), total: 0, quiet_until: 0. }
    }

    /// Report an upward crossing, at most once per window. Check for a
    /// continuous excess *after* adding this sample, so a steady transfer
    /// cannot retrigger just because the oldest sample expired.
    fn record(&mut self, now: f64, traffic: Traffic) -> bool {
        let span = f64::from(self.rule.minutes) * 60.;
        let threshold = u128::from(self.rule.bytes);
        let above = self.total > threshold;
        while let Some(&(end, bytes)) = self.samples.front()
            && end <= now - span
        {
            self.total -= bytes;
            self.samples.pop_front();
        }
        let fresh = self.samples.is_empty();
        let bytes = match self.rule.direction {
            Direction::Upload => u128::from(traffic.tx),
            Direction::Download => u128::from(traffic.rx),
            Direction::Both => u128::from(traffic.tx) + u128::from(traffic.rx),
        };
        if bytes != 0 {
            self.total += bytes;
            match self.samples.back_mut() {
                Some((end, amount)) if *end == now => *amount += bytes,
                _ => self.samples.push_back((now, bytes)),
            }
        }
        if self.total > threshold && (!above || fresh) && now >= self.quiet_until {
            self.quiet_until = now + span;
            return true;
        }
        false
    }
}

impl Watcher {
    pub(super) fn transfer_alerts(
        &mut self,
        apps: &BTreeMap<&str, (Traffic, &str)>,
        rules: &Rules,
        alerts: &mut Vec<Alert>,
    ) {
        for (app, &rule) in &rules.transfers {
            let (traffic, path) = apps.get(app.as_str()).copied().unwrap_or_default();
            let window = match self.transfers.get_mut(app) {
                Some(window) => window,
                None if traffic.is_zero() => continue,
                None => self.transfers.entry(app.clone()).or_insert_with(|| Window::new(rule)),
            };
            if window.rule != rule {
                *window = Window::new(rule);
            }
            if window.record(self.elapsed, traffic) {
                alerts.push(Alert { app: app.clone(), path: path.into(), kind: Kind::Transfer(rule) });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliding_threshold_is_strict_and_expires_at_the_exact_boundary() {
        let mut window = Window::new(Transfer::default());
        let mut send = |now, tx| window.record(now, Traffic { tx, rx: 900_000_000 });
        assert!(!send(59.5, 60_000_000));
        assert!(!send(300., 40_000_000));
        assert!(!send(359.5, 60_000_000)); // First sample expired, still exactly 100 MB.
        assert!(send(359.75, 1));
        assert!(!send(360., 200_000_000));
        assert!(!send(600., 200_000_000));
        assert!(!send(660., 200_000_000)); // Still over, even after cooldown.
        assert!(!send(900., 0));
        assert!(send(960., 100_000_001)); // New burst after an idle window.
    }

    #[test]
    fn noisy_crossings_do_not_repeat_within_a_window() {
        let mut window = Window::new(Transfer { direction: Direction::Download, bytes: 10, minutes: 1 });
        let mut receive = |now, rx| window.record(now, Traffic { rx, tx: 100 });
        assert!(!receive(1., 6));
        assert!(receive(50., 5));
        assert!(!receive(61., 0));
        assert!(!receive(62., 6));
        assert!(!receive(110., 0));
        assert!(receive(111., 5));
    }

    #[test]
    fn combined_transfer_cannot_overflow_a_byte_counter() {
        let mut window = Window::new(Transfer { direction: Direction::Both, bytes: u64::MAX, minutes: 1 });
        assert!(window.record(1., Traffic { tx: u64::MAX, rx: 1 }));
        assert!(!window.record(61., Traffic::default()));
        assert_eq!(window.total, 0);
    }
}
