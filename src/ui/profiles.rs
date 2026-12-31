//! Follow only routes already observed for the local traffic labels. The
//! model filters discovery traffic and keeps brief gaps from flipping profiles.
use super::App;
use crate::model::Route;
use crate::settings::Profile;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Watch {
    display: Option<(Instant, bool)>,
    /// An automatic change must not resize an open window or overwrite the
    /// next profile's saved height. Release on an actual resize or mode change.
    pub held_rows: Option<u8>,
}

impl Watch {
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
    external: impl FnOnce() -> bool,
) -> Option<Profile> {
    let mut mobile = metered;
    let mut wifi = false;
    for route in routes {
        match route {
            Route::Vpn => return Some(Profile::Vpn),
            Route::Mobile => mobile = true,
            Route::WiFi => wifi = true,
            Route::Cable => {}
        }
    }
    if mobile {
        Some(Profile::Hotspot)
    } else if external() {
        Some(Profile::Work)
    } else {
        wifi.then_some(Profile::Home)
    }
}

impl App {
    pub(super) fn visible_small_rows(&self) -> u8 {
        self.profile_watch.held_rows.unwrap_or(self.settings.small_rows)
    }

    pub(super) fn follow_profile(&mut self) {
        if !self.settings.profiles.automatic
            || self.is_remote()
            || self.small_options()
            || self.small_drag.is_some()
        {
            return;
        }
        let routes = self.live.apps.values().flat_map(|app| app.routes());
        let Some(next) =
            suggested(routes, self.metered, || self.profile_watch.external(self.host.external_display))
        else {
            return;
        };
        if next != self.settings.small_profile() {
            if self.settings.small_window {
                self.profile_watch.held_rows = Some(self.visible_small_rows());
            }
            self.settings.select_profile(next);
            self.small_scroll = 0.;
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
            (vec![WiFi], false, false, Some(Profile::Home)),
            (vec![Cable], false, false, None),
            (vec![], false, false, None),
        ] {
            assert_eq!(suggested(routes.into_iter(), metered, || external), expected);
        }
    }
}
