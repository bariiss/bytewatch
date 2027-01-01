//! The same editor opens from an app's menu and from the list of active rules.
use super::{Action, Amount, Builder, PADDING, Shape, State, TEXT, fill};
use crate::alerts::{Direction, Transfer};
use crate::i18n::Texts;
use crate::ui::{App, OpenPage, Response, Target, UNATTRIBUTED};
use crate::units::Format;

fn direction_label(direction: Direction, texts: &Texts) -> &str {
    match direction {
        Direction::Upload => texts.upload,
        Direction::Download => texts.download,
        Direction::Both => texts.transfer_both,
    }
}

/// Preserve non-round limits when the field is focused and committed unchanged.
fn volume(bytes: u64, units: &Format) -> String {
    let text = units.round_bytes(bytes as f64);
    if units.parse_bytes(&text) == Some(bytes) { text } else { format!("{bytes} {}", units.bytes[0]) }
}

pub(in crate::ui) fn summary(rule: Transfer, texts: &Texts, units: &Format) -> String {
    let direction = direction_label(rule.direction, texts);
    let limit = volume(rule.bytes, units);
    let period = fill(texts.last_minutes, &[&rule.minutes.to_string()]);
    format!("{direction} > {limit} · {period}")
}

impl Builder<'_> {
    pub(super) fn transfer_list(&mut self, state: &State<'_>) {
        let t = state.texts;
        self.row(t.transfer_alert, Some(t.transfer_help), 0.);
        for (i, (name, &rule)) in state.settings.alerts.transfers.iter().enumerate() {
            self.button(name, Some(&summary(rule, t, &state.units)), t.edit, Action::Transfer(Some(i)));
        }
    }

    pub(super) fn transfer_editor(&mut self, app: &App) {
        let Some(open) = &app.page else { return };
        let Some(name) = &open.transfer_app else { return };
        let t = app.texts();
        let rule = app.settings.alerts.transfers.get(name);
        let title = self.canvas.elide(name, TEXT, self.width - 2. * PADDING);
        self.open_card(&title);
        self.choice(
            t.traffic,
            None,
            [None, Some(Direction::Upload), Some(Direction::Download), Some(Direction::Both)],
            rule.map(|r| r.direction),
            Action::TransferDirection,
            |d| d.map_or(t.off, |d| direction_label(d, t)).to_owned(),
        );
        if let Some(&rule) = rule {
            let period = fill(t.minutes, &["1–60"]);
            let label = format!("{} ({period})", t.event_period);
            for (label, amount) in [(t.limit, Amount::Transfer), (&label, Amount::TransferMinutes)] {
                let area = self.row(label, None, 120.);
                let typed = open.editing.as_ref().filter(|(editing, _)| *editing == amount);
                let text = typed.map_or_else(|| app.transfer_value(amount), |(_, text)| text.clone());
                self.add(area, Shape::Field(text, typed.is_some()), Some(Action::Edit(amount)));
            }
            self.row(&summary(rule, t, &app.units()), None, 0.);
        }
        self.close_card();
    }
}

impl App {
    pub(in crate::ui) fn open_transfer(&mut self, index: Option<usize>) -> Response {
        let name = match index {
            Some(i) => self.settings.alerts.transfers.keys().nth(i).map(String::as_str),
            None => self
                .selected
                .as_ref()
                .or(match &self.cursor {
                    Some(Target::App(choice)) => Some(choice),
                    _ => None,
                })
                .map(|choice| choice.name()),
        };
        let Some(name) = name.filter(|&name| name != UNATTRIBUTED && !self.is_remote()) else {
            return Response::Nothing;
        };
        self.page = Some(OpenPage {
            transfer_app: Some(name.to_owned()),
            report: Some(Action::Transfer(index)),
            parent: self.page.take().and_then(OpenPage::settings_parent),
            ..OpenPage::default()
        });
        Response::Redraw
    }

    pub(in crate::ui) fn transfer_direction(&mut self, direction: Option<Direction>) -> Response {
        let Some(name) = self.page.as_ref().and_then(|open| open.transfer_app.as_ref()) else {
            return Response::Nothing;
        };
        let rules = &mut self.settings.alerts.transfers;
        if let Some(direction) = direction {
            rules.entry(name.clone()).or_default().direction = direction;
        } else {
            rules.remove(name);
        }
        self.change_settings()
    }

    pub(in crate::ui) fn transfer_value(&self, amount: Amount) -> String {
        let Some(name) = self.page.as_ref().and_then(|open| open.transfer_app.as_ref()) else {
            return String::new();
        };
        let Some(rule) = self.settings.alerts.transfers.get(name) else { return String::new() };
        if amount == Amount::TransferMinutes {
            rule.minutes.to_string()
        } else {
            volume(rule.bytes, &self.units())
        }
    }

    pub(in crate::ui) fn edit_transfer(&mut self, amount: Amount, text: &str) -> Response {
        let units = self.units();
        let Some(name) = self.page.as_ref().and_then(|open| open.transfer_app.as_ref()) else {
            return Response::Nothing;
        };
        let Some(rule) = self.settings.alerts.transfers.get_mut(name) else { return Response::Nothing };
        if amount == Amount::TransferMinutes {
            let text: String = text.trim().chars().map(crate::units::plain_digit).collect();
            let Ok(minutes @ 1..=60) = text.parse() else { return Response::Redraw };
            rule.minutes = minutes;
        } else {
            let Some(bytes @ 1..) = units.parse_bytes(text) else { return Response::Redraw };
            rule.bytes = bytes;
        }
        self.change_settings()
    }
}
