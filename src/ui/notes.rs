//! Sentences about what is going on: alerts, and why the connection is slow.

use super::Link;
use super::search::route_name;
use super::view::Frame;
use crate::alerts::{Alert, Kind};
use crate::diagnosis::Finding;
use crate::gfx::{Align, Rect};
use crate::i18n::{Texts, fill};
use crate::units::Format;

const TEXT: f32 = 12.5;
const LINE: f32 = 17.0;

/// What an alert says, in the window and in a notification.
pub fn alert_text(alert: &Alert, texts: &Texts, units: &Format) -> String {
    let amount = |bytes: u64| units.bytes(bytes as f64);
    let app = alert.app.as_str();
    match alert.kind {
        Kind::NewApp => fill(texts.new_app, &[app]),
        Kind::LongUpload(bytes) => fill(texts.long_upload, &[app, &amount(bytes)]),
        Kind::HeavyUse(bytes) => fill(texts.heavy_use, &[app, &amount(bytes)]),
        Kind::AppLimit(bytes) => fill(texts.app_limit_reached, &[app, &units.round_bytes(bytes as f64)]),
        Kind::NewPort(port) => fill(texts.new_port, &[app, &port.to_string()]),
        Kind::OutsideVpn(route) => fill(texts.outside_vpn, &[app, route_name(route, texts)]),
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

    /// The newest alert, on top of everything until it is closed.
    pub fn alert(&mut self, alert: &Alert) {
        const ICON: f32 = 26.0;
        const CLOSE: f32 = 26.0;
        let (t, footer) = (self.theme, self.layout.footer);
        let text = alert_text(alert, self.texts, &self.units);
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
        self.links.push((card, Link::Alert));
        self.links.push((close, Link::CloseAlert));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::ENGLISH;
    use crate::model::Route;
    use crate::units::PLAIN;

    #[test]
    fn sentences_name_the_app_and_the_numbers() {
        let alert =
            |kind| alert_text(&Alert { app: "Sync".into(), path: String::new(), kind }, &ENGLISH, &PLAIN);
        assert_eq!(alert(Kind::NewApp), "Sync uses the internet for the first time");
        assert_eq!(alert(Kind::AppLimit(5_000_000_000)), "Sync reached its daily limit of 5 GB");
        assert_eq!(alert(Kind::NewPort(3000)), "Sync opened port 3000 to your network");
        let outside = alert(Kind::OutsideVpn(Route::WiFi));
        assert_eq!(outside, "Sync uses the internet outside the VPN (Wi-Fi)");
        let full = Finding::Full { upload: true, app: Some("Sync".into()), latency: (0.02, 0.18) };
        let text = finding_text(&full, &ENGLISH, &PLAIN);
        assert_eq!(text, "Sync fills your upload. Latency rose from 20 ms to 180 ms.");
    }
}
