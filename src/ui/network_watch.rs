//! Observe the local route independently of any opt-in HTTPS request.
use super::{App, Family, IpCheck};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Watch {
    route: Option<(String, Option<Ipv4Addr>)>,
    last: Option<Instant>,
    stale: bool,
    manual_snapshot: bool,
    refresh_pending: bool,
    changed: bool,
    #[cfg(any(target_os = "macos", test))]
    pub route_change: Option<(Instant, String)>,
}

impl Watch {
    pub(super) fn sampled(&mut self) {
        self.last = Some(Instant::now());
    }

    pub(super) fn restart(&mut self) {
        self.last = None;
        self.route = None;
        self.refresh_pending = false;
        #[cfg(any(target_os = "macos", test))]
        {
            self.route_change = None;
        }
    }
}

impl App {
    pub(super) fn ip_is_stale(&self) -> bool {
        self.network_watch.stale || self.settings.privacy || self.is_remote()
    }

    pub(super) fn lookup_ip(&mut self) {
        let lookup = self.host.public_ip;
        self.network_watch.manual_snapshot = matches!(self.network, IpCheck::Waiting(_));
        self.network_watch.refresh_pending = false;
        self.network_watch.stale = false;
        for (previous, result) in self.previous_public.iter_mut().zip(&self.ip) {
            if let IpCheck::Finished(Some(info), _) = result {
                *previous = Some(info.public);
            }
        }
        self.ip =
            [Family::V4, Family::V6].map(|family| IpCheck::start(self.host.now, move || lookup(family)));
    }

    pub(super) fn poll_network(&mut self, tick: bool) {
        if self.settings.privacy || self.is_remote() {
            return;
        }
        if matches!(self.network, IpCheck::Waiting(_)) {
            self.network.poll(self.host.now);
            if let IpCheck::Finished(snapshot, _) = &self.network {
                let manual = std::mem::take(&mut self.network_watch.manual_snapshot);
                if let Some(net) = snapshot
                    && let Some(interface) = &net.interface
                    && !interface.is_empty()
                {
                    let route = (interface.clone(), net.gateway);
                    if self.settings.monitor_outages
                        && let Some(message) = self.outages.route(interface, self.language.texts())
                    {
                        if self.settings.smart_alerts && !self.sharing {
                            self.smart.route((self.host.now)(), self.outages.tunnel == Some(false));
                        }
                        self.events.record(
                            (self.host.now)(),
                            super::events::Category::Network,
                            message.into(),
                            None,
                            None,
                        );
                        self.events.save();
                    }
                    let changed = self.network_watch.route.as_ref().is_some_and(|old| old != &route);
                    #[cfg(any(target_os = "macos", test))]
                    if changed && let Some((old, _)) = &self.network_watch.route {
                        let summary = if *old == route.0 {
                            format!("↻ {}", route.0)
                        } else {
                            format!("{old} → {}", route.0)
                        };
                        self.network_watch.route_change = Some((Instant::now(), summary));
                    }
                    self.network_watch.route = Some(route);
                    if changed && !manual {
                        self.diagnostics = IpCheck::Idle;
                        self.network_watch.stale = self.ip.iter().any(|v| !matches!(v, IpCheck::Idle));
                        if self.settings.check_ip_on_change {
                            if self.ip.iter().any(|v| matches!(v, IpCheck::Waiting(_))) {
                                self.network_watch.refresh_pending = true;
                            } else {
                                self.lookup_ip();
                            }
                        }
                    }
                }
            }
        }
        for (check, previous) in self.ip.iter_mut().zip(self.previous_public) {
            if matches!(check, IpCheck::Waiting(_)) {
                check.poll(self.host.now);
                if let IpCheck::Finished(Some(info), _) = check
                    && previous.is_some_and(|address| address != info.public)
                {
                    self.network_watch.changed = true;
                }
            }
        }
        let ready = !self.ip.iter().any(|v| matches!(v, IpCheck::Waiting(_)));
        if ready && std::mem::take(&mut self.network_watch.refresh_pending) {
            // All results from the previous route are obsolete. Coalesce
            // multiple changes and compare only with the last good pair.
            self.network_watch.changed = false;
            if self.settings.check_ip_on_change {
                self.ip = [IpCheck::Idle, IpCheck::Idle];
                self.lookup_ip();
            }
        } else if ready && self.network_watch.changed {
            self.network_watch.changed = false;
            if !self.network_watch.stale {
                self.remember_network((self.host.now)(), self.texts().ip_changed);
            }
        }
        if tick
            && self.network_watch.last.is_none_or(|at| at.elapsed() >= Duration::from_secs(60))
            && (self.settings.check_ip_on_change
                || self.settings.monitor_outages
                || self.ip.iter().any(|v| matches!(v, IpCheck::Finished(Some(_), _))))
        {
            self.refresh_network();
        }
    }
}
