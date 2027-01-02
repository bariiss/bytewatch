//! Filter delivery after recording each event. Muting never changes the
//! detector's learning, usage counters or the timeline.
use super::{Alert, App, Command, Item, Kind, MOST_ALERTS, Moment, Response, notes};
use crate::i18n::Language;
use crate::units::Format;

const HOUR: i64 = 3600;
const GROUP_SECONDS: i64 = 60;

pub(super) enum Mute {
    Hour,
    Today,
    Indefinite,
    Off,
}

impl Mute {
    fn until(self, now: Moment) -> Option<i64> {
        match self {
            Self::Hour => Some(now.number() + HOUR),
            Self::Today => Some(now.number() - i64::from(now.seconds) + 24 * HOUR),
            Self::Indefinite => Some(i64::MAX),
            Self::Off => None,
        }
    }
}

pub(super) struct Card {
    pub alert: Alert,
    first: i64,
    pub(super) event: Option<u64>,
    count: usize,
}

impl Card {
    pub fn text(&self, language: Language, units: &Format, privacy: bool) -> String {
        let text = notes::alert_text(&self.alert, language, units, privacy);
        if self.count == 1 { text } else { format!("×{} · {text}", self.count) }
    }

    fn groups(&self, now: i64, alert: &Alert) -> bool {
        (0..GROUP_SECONDS).contains(&(now - self.first))
            && self.alert.app == alert.app
            && std::mem::discriminant(&self.alert.kind) == std::mem::discriminant(&alert.kind)
    }
}

impl App {
    pub(super) fn mute_items(&self, app: &str, items: &mut Vec<Item>) {
        let texts = self.texts();
        let mut add =
            |name, duration| items.push(Item { name, command: Command::Mute(app.to_owned(), duration) });
        if self.settings.alerts.muted.get(app).is_some_and(|until| *until > (self.host.now)().number()) {
            add(texts.unmute, Mute::Off);
        } else if self.settings.alerts.any() || self.settings.smart_alerts {
            add(texts.mute_hour, Mute::Hour);
            add(texts.mute_today, Mute::Today);
            add(texts.mute_indefinitely, Mute::Indefinite);
        }
    }

    pub(super) fn mute(&mut self, app: String, duration: Mute) -> Response {
        if let Some(until) = duration.until((self.host.now)()) {
            self.alerts.retain(|card| card.alert.app != app);
            self.settings.alerts.muted.insert(app, until);
        } else {
            self.settings.alerts.muted.remove(&app);
        }
        self.change_settings()
    }

    pub(super) fn deliver_alerts(
        &mut self,
        now: Moment,
        alerts: Vec<Alert>,
        messages: &mut Vec<String>,
    ) -> Vec<Option<u64>> {
        // Keep each target with its alert. Grouped, shortened and localized text
        // need not equal the corresponding timeline entry.
        let mut ids = self.timeline_alerts(now, &alerts, messages);
        let rules = &mut self.settings.alerts;
        let time = now.number();
        rules.muted.retain(|_, until| *until > time);
        if messages.is_empty() {
            return ids;
        }
        if (rules.quiet_calls && self.live.calls.app().is_some())
            || (rules.quiet_nights && !(7..22).contains(&(now.seconds / 3600)))
        {
            messages.clear();
            return Vec::new();
        }
        // The optional quota message precedes the per-app messages.
        messages.truncate(messages.len() - alerts.len());
        let mut added = 0;
        for (alert, event) in alerts.into_iter().zip(ids.drain(messages.len()..)) {
            // Call alerts use a display name (e.g. FaceTime for avconferenced).
            let name = if matches!(alert.kind, Kind::Call(_)) {
                self.live.calls.app().map_or(&alert.app, |app| &app.name)
            } else {
                &alert.app
            };
            if rules.muted.contains_key(name) {
                continue;
            }
            if let Some(card) = self.alerts.iter_mut().rev().find(|card| card.groups(time, &alert)) {
                card.event = event;
                card.alert = alert;
                card.count += 1;
                continue;
            }
            if self.alerts.len() == MOST_ALERTS {
                self.alerts.remove(0);
            }
            self.alerts.push(Card { alert, first: time, count: 1, event });
            added += 1;
        }
        // Only new groups notify the OS. An open card shows the latest detail
        // and the cumulative count, including events from later samples.
        for card in &self.alerts[self.alerts.len().saturating_sub(added)..] {
            messages.push(card.text(self.language, &self.units(), self.settings.privacy));
            ids.push(card.event);
        }
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_of_today_is_local_midnight_even_late_at_night() {
        let now = Moment { seconds: 86399, ..Moment::default() };
        assert_eq!(Mute::Hour.until(now), Some(89999));
        assert_eq!(Mute::Today.until(now), Some(86400));
        assert_eq!(Mute::Indefinite.until(now), Some(i64::MAX));
        assert_eq!(Mute::Off.until(now), None);
    }
}
