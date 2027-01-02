//! Sentences about what is going on: alerts, and why the connection is slow.

use super::Link;
use super::search::route_name;
use super::view::{Frame, bold};
use crate::alerts::{Alert, Kind};
use crate::calls;
use crate::diagnosis::Finding;
use crate::gfx::{Align, Rect};
use crate::i18n::{Language, Texts, fill};
use crate::model::Model;
use crate::origin::Origin;
use crate::units::Format;

const TEXT: f32 = 12.5;
const LINE: f32 = 17.0;

/// What an alert says, in the window and in a notification.
pub fn alert_text(alert: &Alert, language: Language, units: &Format, privacy: bool) -> String {
    let texts = language.texts();
    let amount = |bytes: u64| units.bytes(bytes as f64);
    let app = alert.app.as_str();
    let detail = |text: &str| if privacy { texts.privacy_hidden.to_owned() } else { text.to_owned() };
    match &alert.kind {
        Kind::NewApp => fill(texts.new_app, &[app]),
        Kind::UploadSpike(label) => detail(label),
        Kind::BackgroundUpload(sent) => {
            detail(&format!("{app} · {} ≈ ↑ {}", texts.in_background, amount(*sent)))
        }
        Kind::RepeatedOutages(count) => format!("{} · {count}", texts.hour_outages),
        Kind::VpnChange(count) => detail(&format!("{} · {} {count}", texts.outage_vpn_off, texts.apps)),
        Kind::UnusualUpload { sent, usual } => {
            fill(texts.unusual_upload, &[app, &amount(*sent), &amount(*usual)])
        }
        Kind::UnusualHour(hour) => fill(texts.unusual_hour, &[app, &format!("{hour:02}:00")]),
        Kind::NewNetwork(network) => {
            fill(texts.new_network, &[app, &detail(&format!("{} (AS{})", network.name, network.number))])
        }
        Kind::WiderPort(port) => fill(texts.wider_port, &[app, &detail(&port.to_string())]),
        Kind::LongUpload(bytes) => fill(texts.long_upload, &[app, &amount(*bytes)]),
        Kind::HeavyUse(bytes) => fill(texts.heavy_use, &[app, &amount(*bytes)]),
        Kind::Transfer(rule) => format!("{app} · {}", super::page::transfer::summary(*rule, texts, units)),
        Kind::AppLimit(bytes) => fill(texts.app_limit_reached, &[app, &units.round_bytes(*bytes as f64)]),
        Kind::NewPort(port) => fill(texts.new_port, &[app, &detail(&port.to_string())]),
        Kind::OutsideVpn(route) => fill(texts.outside_vpn, &[app, &detail(route_name(*route, texts))]),
        Kind::Call(finding) => fill(texts.call_suffers, &[app, &finding_text(finding, texts, units)]),
        Kind::NewCountry(country) => fill(texts.new_country, &[app, &detail(country.name(language))]),
    }
}

/// How well the connection works, and what that means for a call.
pub fn state_text(model: &Model, texts: &Texts, units: &Format) -> String {
    let finding = model.diagnosis.finding();
    let text = finding_text(finding, texts, units);
    match model.calls.app().map(calls::app_name) {
        Some(app) if finding.is_problem() => fill(texts.call_suffers, &[app, &text]),
        Some(app) if *finding == Finding::Fine => fill(texts.call_fine, &[app]),
        _ => text,
    }
}

pub fn origin_text(origin: &Origin, texts: &Texts) -> String {
    match origin {
        Origin::Signed(by) => fill(texts.signed_by, &[by]),
        Origin::Package(name) => fill(texts.from_package, &[name]),
        Origin::Unsigned => texts.not_signed.to_owned(),
        Origin::Unpackaged => texts.not_packaged.to_owned(),
        Origin::Changed => texts.changed_since_signed.to_owned(),
        Origin::Script(program) => fill(texts.script_of, &[program]),
    }
}

pub fn finding_text(finding: &Finding, texts: &Texts, units: &Format) -> String {
    let times = |(before, now): (f64, f64)| (units.time(before), units.time(now));
    match finding {
        Finding::Unknown => texts.waiting_for_tcp.to_owned(),
        Finding::Fine => texts.nothing_slow.to_owned(),
        Finding::Full { upload, app, latency } => {
            let (before, now) = times(*latency);
            match (app, upload) {
                (Some(app), true) => fill(texts.app_fills_upload, &[&app.name, &before, &now]),
                (Some(app), false) => fill(texts.app_fills_download, &[&app.name, &before, &now]),
                (None, true) => fill(texts.upload_full, &[&before, &now]),
                (None, false) => fill(texts.download_full, &[&before, &now]),
            }
        }
        Finding::Elsewhere { latency } => {
            let (before, now) = times(*latency);
            fill(texts.slow_elsewhere, &[&before, &now])
        }
        Finding::Losing(share) => fill(texts.data_lost, &[&units.share(*share)]),
    }
}

/// Height of the line above the latency chart, by the number of its lines.
pub fn finding_height(lines: usize) -> f32 {
    if lines == 0 { 0.0 } else { lines as f32 * LINE + 13.0 }
}

pub const FINDING_TEXT: f32 = TEXT;
/// Taken by the dot and the space around the text.
pub const FINDING_PADDING: f32 = 40.0;

impl Frame<'_> {
    /// Why the connection is slow, or that it is not.
    pub fn finding(&mut self, finding: &Finding, lines: &[String]) {
        let (t, area) = (self.theme, self.layout.finding);
        let app = match finding {
            Finding::Full { app: Some(app), .. } => Some(app),
            _ => None,
        };
        let fill = if app.is_some() && self.hovers(area) { t.grid } else { t.raised };
        self.canvas.rounded_rect(area, 9.0, fill, 1.0);
        let color = match finding {
            Finding::Unknown => t.neutral,
            Finding::Fine => t.good,
            _ => t.fair,
        };
        let first = area.y + (area.h - (lines.len() - 1) as f32 * LINE) / 2.0;
        self.canvas.circle((area.x + 15.0, first), 4.0, color);
        for (index, line) in lines.iter().enumerate() {
            let y = first + index as f32 * LINE;
            self.label(line, (area.x + 28.0, y), TEXT, t.text, Align::Left);
        }
        if let Some(app) = app {
            self.links.push((area, Link::App(app.clone())));
        }
    }

    /// Marks the icon of an app that nobody vouches for.
    pub fn origin_mark(&mut self, icon: Rect, origin: Option<&Origin>) {
        let Some(origin) = origin.filter(|origin| origin.is_doubtful()) else { return };
        let (t, center) = (self.theme, (icon.right() - 1.0, icon.bottom() - 2.0));
        let (sign, color) = if *origin == Origin::Changed { ("!", t.poor) } else { ("?", t.muted) };
        self.canvas.circle(center, 7.5, t.sheet);
        self.canvas.circle(center, 6.0, color);
        self.label(sign, center, bold(9.5), t.sheet, Align::Center);
    }

    /// Who made the shown app, next to its buttons. `None` when there is no room.
    pub fn origin(&mut self, origin: &Origin) -> Option<()> {
        const LEAST: f32 = 120.0;
        let (t, row) = (self.theme, self.layout.app_limit(0.0));
        let buttons = self.links.iter().filter(|(area, _)| area.y == row.y).map(|(area, _)| area.x);
        let right = buttons.fold(row.x, f32::min) - 12.0;
        let room = right - self.figures_end - 14.0;
        let text = origin_text(origin, self.texts);
        if room < self.canvas.text_width(&text, 12.0).min(LEAST) {
            return None;
        }
        let color = match origin {
            Origin::Changed => t.poor,
            _ if origin.is_doubtful() => t.text,
            _ => t.muted,
        };
        let text = self.canvas.elide(&text, 12.0, room);
        self.label(&text, (right, row.y + row.h / 2.0), 12.0, color, Align::Right);
        Some(())
    }

    /// The newest alert, on top of everything until it is closed.
    pub fn alert(&mut self, card: &super::notifications::Card, origin: Option<&Origin>) {
        const ICON: f32 = 26.0;
        const CLOSE: f32 = 26.0;
        let (t, footer) = (self.theme, self.layout.footer);
        let alert = &card.alert;
        let card_event = card.event;
        let mut text = card.text(self.language, &self.units, self.privacy);
        if let Some(origin) = origin {
            text.push_str(" · ");
            text.push_str(&origin_text(origin, self.texts));
        }
        let most = (self.layout.width - 40.0).min(520.0);
        let around = 14.0 + ICON + 12.0 + CLOSE + 12.0;
        let mut lines = self.canvas.wrap(&text, 13.0, most - around);
        if lines.len() > 2 {
            lines = vec![lines[0].clone(), self.canvas.elide(&lines[1..].join(" "), 13.0, most - around)];
        }
        let widest = lines.iter().map(|line| self.canvas.text_width(line, 13.0)).fold(0.0, f32::max);
        let size = ((widest + around).ceil(), 28.0 + lines.len() as f32 * 18.0);
        let card = Rect::new((self.layout.width - size.0) / 2.0, footer.y - size.1 - 12.0, size.0, size.1);
        self.card(card, 13.0);
        let y = card.y + card.h / 2.0;
        let icon = Rect::new(card.x + 14.0, y - ICON / 2.0, ICON, ICON);
        self.app_icon(icon, &alert.app, &alert.path);
        for (index, line) in lines.iter().enumerate() {
            let y = y + (index as f32 - (lines.len() - 1) as f32 / 2.0) * 18.0;
            self.label(line, (icon.right() + 12.0, y), 13.0, t.text, Align::Left);
        }
        let close = Rect::new(card.right() - CLOSE - 8.0, y - CLOSE / 2.0, CLOSE, CLOSE);
        if self.hovers(close) {
            self.canvas.circle((close.x + CLOSE / 2.0, y), CLOSE / 2.0, t.raised);
        }
        self.cross((close.x + CLOSE / 2.0, y), if self.hovers(close) { t.text } else { t.muted });
        self.links.push((card, Link::Alert(card_event)));
        self.links.push((close, Link::CloseAlert(card_event)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::Country;
    use crate::i18n::ENGLISH;
    use crate::model::Route;
    use crate::units::PLAIN;

    #[test]
    fn privacy_hides_network_details_in_notifications() {
        let country = Country::by_code(*b"TR").unwrap();
        for kind in [Kind::NewCountry(country), Kind::OutsideVpn(Route::WiFi), Kind::NewPort(3000)] {
            let alert = Alert { app: "Sync".into(), path: String::new(), kind };
            let text = alert_text(&alert, Language::English, &PLAIN, true);
            assert!(text.contains("Sync") && text.contains(ENGLISH.privacy_hidden));
            assert!(!text.contains("Türkiye") && !text.contains("Wi-Fi") && !text.contains("3000"));
        }
    }

    #[test]
    fn sentences_name_the_app_and_the_numbers() {
        let alert = |kind| {
            let alert = Alert { app: "Sync".into(), path: String::new(), kind };
            alert_text(&alert, Language::English, &PLAIN, false)
        };
        assert_eq!(alert(Kind::NewApp), "Sync uses the internet for the first time");
        assert_eq!(alert(Kind::AppLimit(5_000_000_000)), "Sync reached its daily limit of 5 GB");
        assert_eq!(alert(Kind::NewPort(3000)), "Sync opened port 3000 to your network");
        let outside = alert(Kind::OutsideVpn(Route::WiFi));
        assert_eq!(outside, "Sync uses the internet outside the VPN (Wi-Fi)");
        let full = Finding::Full { upload: true, app: Some("Sync".into()), latency: (0.02, 0.18) };
        let text = finding_text(&full, &ENGLISH, &PLAIN);
        assert_eq!(text, "Sync fills your upload. Latency rose from 20 ms to 180 ms.");
        let call = alert(Kind::Call(full));
        assert_eq!(call, format!("Your call in Sync may stutter. {text}"));
        let country = Country::by_code(*b"TR").unwrap();
        assert_eq!(alert(Kind::NewCountry(country)), "Sync exchanges data with a new country: Türkiye");
    }
}
