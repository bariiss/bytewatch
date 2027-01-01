//! Only sample the power source when battery saving is enabled.
use super::{App, Duration};
use std::time::Instant;

#[derive(Default)]
pub(super) struct Watch {
    checked: Option<Instant>,
    pub(super) battery: bool,
}

impl App {
    pub(super) fn update_power(&mut self, force: bool) {
        let enabled = self.settings.battery_saver && !self.is_remote();
        if !force && (!enabled || self.power.checked.is_some_and(|t| t.elapsed() < Duration::from_secs(30))) {
            return;
        }
        let battery = enabled && (self.host.on_battery)();
        self.power.checked = enabled.then(Instant::now);
        if force || battery != self.power.battery {
            self.power.battery = battery;
            self.pace.set(self.effective_interval());
        }
    }

    fn effective_interval(&self) -> Duration {
        let millis = if self.power.battery { 5000 } else { self.settings.interval };
        Duration::from_millis(millis.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{Font, Host};
    #[test]
    fn battery_override_is_local_and_preserves_selected_interval() {
        let mut app = App::new(Font::system().unwrap(), Host { on_battery: || true, ..Host::default() });
        app.settings.interval = 500;
        app.update_power(true);
        assert_eq!(app.effective_interval(), Duration::from_millis(500));
        app.settings.battery_saver = true;
        app.update_power(true);
        assert_eq!(app.effective_interval(), Duration::from_secs(5));
        app.host.on_battery = || false;
        app.power.checked = None;
        app.update_power(false);
        assert_eq!(app.effective_interval(), Duration::from_millis(500));
        app.host.on_battery = || true;
        app.host.remote = Some("other".into());
        app.update_power(true);
        assert_eq!(app.effective_interval(), Duration::from_millis(500));
    }
}
