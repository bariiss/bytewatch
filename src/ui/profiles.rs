//! Follow observed traffic, explicit local gateway assignments and displays.
//! Network identity is optional and is used only for layout preferences.
use super::{App, IpCheck, Response};
use crate::model::Route;
use crate::settings::Profile;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Watch {
    display: Option<(Instant, bool)>,
    network: Network,
    /// An automatic change must not resize an open window or overwrite the
    /// next profile's saved height. Release on an actual resize or mode change.
    pub held_rows: Option<u8>,
}

const REFRESH: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Network {
    sample: Option<(Instant, Option<u64>)>,
    worker: IpCheck<(Instant, Option<u64>)>,
    /// Recheck on click so a cached result from another network can't
    /// silently bind that network after a move or a wake from sleep.
    assignment: Option<(Instant, u64, Option<Profile>)>,
}

impl Network {
    fn current(&self) -> Option<u64> {
        let (at, id) = self.sample?;
        id.filter(|_| at.elapsed() < REFRESH * 2)
    }
}

impl Watch {
    #[cfg(test)]
    pub(super) fn use_test_network(&mut self, id: u64) {
        self.network.sample = Some((Instant::now(), Some(id)));
    }

    fn external(&mut self, detect: fn() -> Option<bool>) -> bool {
        if let Some((when, active)) = self.display
            && when.elapsed() < Duration::from_secs(10)
        {
            return active;
        }
        // A transient display query failure does not mean the monitor went away.
        let active = detect().unwrap_or_else(|| self.display.is_some_and(|(_, active)| active));
        self.display = Some((Instant::now(), active));
        active
    }
}

fn suggested(
    routes: impl Iterator<Item = Route>,
    metered: bool,
    assigned: Option<Profile>,
    external: impl FnOnce() -> bool,
) -> Option<Profile> {
    let mut mobile = metered;
    for route in routes {
        match route {
            Route::Vpn => return Some(Profile::Vpn),
            Route::Mobile => mobile = true,
            Route::WiFi | Route::Cable => {}
        }
    }
    if assigned.is_some() {
        assigned
    } else if mobile {
        Some(Profile::Hotspot)
    } else if external() {
        Some(Profile::Work)
    } else {
        None
    }
}

impl App {
    fn matching_enabled(&self) -> bool {
        !self.is_remote() && self.settings.profiles.automatic && !self.settings.privacy
    }

    pub(super) fn profile_network(&self) -> Result<u64, &'static str> {
        let network = &self.profile_watch.network;
        if !self.matching_enabled() {
            return Err(self.texts().privacy_hidden);
        }
        if network.assignment.is_some() || network.sample.is_none() {
            return Err(self.texts().checking);
        }
        network.current().ok_or(self.texts().unknown_value)
    }

    pub(super) fn assign_profile(&mut self, id: u64, profile: Option<Profile>) -> Response {
        if self.profile_network() != Ok(id) {
            return Response::Nothing;
        }
        self.profile_watch.network.assignment = Some((Instant::now(), id, profile));
        self.poll_profile_network();
        Response::Redraw
    }

    pub(super) fn poll_profile_network(&mut self) {
        let open = self.page.as_ref().is_some_and(|page| page.report.is_none());
        let enabled = self.matching_enabled();
        let network = &mut self.profile_watch.network;
        if !enabled || (!open && !self.settings.profiles.has_networks() && network.assignment.is_none()) {
            *network = Network::default();
            return;
        }
        network.worker.poll(self.host.now);
        match network.worker {
            IpCheck::Waiting(_) => return,
            IpCheck::Finished(sample, _) => {
                network.worker = IpCheck::Idle;
                network.sample = sample.or_else(|| Some((Instant::now(), None)));
                if let Some((clicked, id, profile)) = network.assignment {
                    if network.current() != Some(id) {
                        network.assignment = None;
                    } else if sample.is_some_and(|(at, _)| at >= clicked) {
                        // A refresh started before the click cannot confirm it.
                        network.assignment = None;
                        self.settings.profiles.assign(id, profile);
                        self.store_settings();
                    }
                }
                return;
            }
            IpCheck::Idle => {}
        }
        if network.assignment.is_some() || network.sample.is_none_or(|(at, _)| at.elapsed() >= REFRESH) {
            let read = self.host.profile_network;
            network.worker = IpCheck::start(self.host.now, move || Some((Instant::now(), read())));
        }
    }

    pub(super) fn visible_small_rows(&self) -> u8 {
        self.profile_watch.held_rows.unwrap_or(self.settings.small_rows)
    }

    pub(super) fn follow_profile(&mut self) {
        if !self.settings.profiles.automatic
            || self.is_remote()
            || self.small_options()
            || self.hovering_small_app()
            || self.small_drag.is_some()
        {
            return;
        }
        self.poll_profile_network();
        let assigned =
            self.profile_watch.network.current().and_then(|id| self.settings.profiles.assigned(id));
        let routes = self.live.apps.values().flat_map(|app| app.routes());
        let Some(next) = suggested(routes, self.metered, assigned, || {
            self.profile_watch.external(self.host.external_display)
        }) else {
            return;
        };
        // Wait for the initial local lookup before applying lower-priority
        // rules, avoiding two switches on startup. VPN never waits.
        if next != Profile::Vpn
            && self.settings.profiles.has_networks()
            && self.profile_watch.network.sample.is_none()
            && matches!(self.profile_watch.network.worker, IpCheck::Waiting(_))
        {
            return;
        }
        if next != self.settings.small_profile() {
            if self.settings.small_window {
                self.profile_watch.held_rows = Some(self.visible_small_rows());
            }
            self.settings.select_profile(next);
            self.small_scroll = 0.;
            self.small_list = super::small::List::default();
            // Applying unrelated preferences can launch lookups and rebuild history.
            self.store_settings();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_priority_and_missing_evidence() {
        use Route::*;
        for (routes, metered, external, expected) in [
            (vec![WiFi, Mobile, Vpn], true, true, Some(Profile::Vpn)),
            (vec![WiFi, Mobile], false, true, Some(Profile::Hotspot)),
            (vec![], true, true, Some(Profile::Hotspot)),
            (vec![WiFi], false, true, Some(Profile::Work)),
            (vec![], false, true, Some(Profile::Work)),
            (vec![WiFi], false, false, None),
            (vec![Cable], false, false, None),
            (vec![], false, false, None),
        ] {
            assert_eq!(suggested(routes.into_iter(), metered, None, || external), expected);
        }
        for route in [WiFi, Cable, Mobile, Vpn] {
            let expected = if route == Vpn { Profile::Vpn } else { Profile::Home };
            assert_eq!(
                suggested([route].into_iter(), true, Some(Profile::Home), || panic!("lower priority")),
                Some(expected)
            );
        }
    }
}
