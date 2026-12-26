//! Draws one frame.

use super::layout::{CONNECTION_ROW, Layout, MARGIN, ROW};
use super::search::Match;
use super::theme::Theme;
use super::{BACK_LABEL, Icons, TITLE, View, WEBSITE, icon};
use crate::collect::Notice;
use crate::geo::{self, Country};
use crate::gfx::{Align, Canvas, Color, Rect, Style, Weight, smooth};
use crate::model::{
    AppId, AppTraffic, Connection, HISTORY, Quality, Rate, Rating, Remote, Series, SortBy, Traffic,
};
use crate::units;
use std::collections::VecDeque;

const RX: fn(&Rate) -> f64 = |rate| rate.rx;
const TX: fn(&Rate) -> f64 = |rate| rate.tx;

/// Part of the chart above the zero line, which is where downloads are drawn.
const ABOVE: f32 = 2.0 / 3.0;

fn bold(size: f32) -> Style {
    Style(size, Weight::Bold)
}

/// The search field.
pub struct Field<'a> {
    pub text: &'a str,
    pub hint: &'a str,
    pub active: bool,
}

/// Everything needed to draw one frame.
pub struct Frame<'a> {
    pub canvas: &'a mut Canvas,
    pub layout: Layout,
    pub theme: Theme,
    pub view: View,
    pub pointer: Option<(f32, f32)>,
    pub icons: &'a mut Icons,
}

impl Frame<'_> {
    fn label(&mut self, text: &str, at: (f32, f32), style: impl Into<Style>, color: Color, align: Align) {
        self.canvas.text(text, at, style, color, align);
    }

    fn hovers(&self, area: Rect) -> bool {
        self.pointer.is_some_and(|p| area.contains(p))
    }

    fn button(&mut self, area: Rect, label: &str) {
        let fill = if self.hovers(area) { self.theme.grid } else { self.theme.raised };
        self.canvas.rounded_rect(area, area.h / 2.0, fill, 1.0);
        let center = (area.x + area.w / 2.0, area.y + area.h / 2.0);
        self.label(label, center, 12.0, self.theme.text, Align::Center);
    }

    /// Switch between the two views.
    pub fn tabs(&mut self) {
        let t = self.theme;
        let (first, last) = (self.layout.tab(0), self.layout.tab(View::ALL.len() - 1));
        let track = Rect::new(first.x, first.y, last.right() - first.x, first.h);
        self.canvas.rounded_rect(track, track.h / 2.0, t.raised, 1.0);
        for (index, view) in View::ALL.into_iter().enumerate() {
            let tab = self.layout.tab(index);
            let color = if view == self.view {
                let inner = Rect::new(tab.x + 2.5, tab.y + 2.5, tab.w - 5.0, tab.h - 5.0);
                self.canvas.rounded_rect(inner, inner.h / 2.0, t.tab, 1.0);
                t.text
            } else if self.hovers(tab) {
                t.text
            } else {
                t.muted
            };
            let center = (tab.x + tab.w / 2.0, tab.y + tab.h / 2.0);
            self.label(view.name(), center, 12.5, color, Align::Center);
        }
    }

    /// A big number with a small unit and a line of explanation.
    fn figure(&mut self, x: f32, text: &str, caption: &str) {
        let (t, y) = (self.theme, self.layout.rates_y);
        let (value, unit) = text.split_once(' ').unwrap_or((text, ""));
        self.label(value, (x, y), bold(28.0), t.text, Align::Left);
        let end = x + self.canvas.text_width(value, bold(28.0));
        self.label(unit, (end + 5.0, y + 4.5), 14.0, t.muted, Align::Left);
        self.label(caption, (x, y + 27.0), 12.0, t.muted, Align::Left);
    }

    /// A judgement in one word, and the two numbers behind it.
    pub fn quality(&mut self, quality: &Quality) {
        let t = self.theme;
        let (word, color) = match quality.rating() {
            Some(Rating::Good) => ("Good", t.good),
            Some(Rating::Fair) => ("Fair", t.fair),
            Some(Rating::Poor) => ("Poor", t.poor),
            None => ("–", t.neutral),
        };
        self.canvas.circle((MARGIN + 6.0, self.layout.rates_y), 6.0, color);
        self.figure(MARGIN + 20.0, word, "connection quality");
        let latency = quality.latency().map_or_else(|| "–".into(), units::time);
        let caption = quality
            .variation()
            .map_or_else(|| "latency".into(), |v| format!("latency, varies by {}", units::time(v)));
        self.figure(MARGIN + 160.0, &latency, &caption);
        let resent = quality.resent().map_or_else(|| "–".into(), units::share);
        self.figure(MARGIN + 340.0, &resent, "lost and sent again");
    }

    /// Current speeds, with the session totals below them.
    pub fn rates(&mut self, series: &Series) {
        let t = self.theme;
        let y = self.layout.rates_y;
        for (x, tip, color, rate, total, what) in [
            (MARGIN, 7.0, t.download, series.rate.rx, series.total.rx, "downloaded"),
            (MARGIN + 160.0, -7.0, t.upload, series.rate.tx, series.total.tx, "uploaded"),
        ] {
            let stem = [(x + 6.0, y - tip), (x + 6.0, y + tip)];
            let wing = y + tip * 0.2;
            let head = [(x + 0.5, wing), (x + 6.0, y + tip), (x + 11.5, wing)];
            self.canvas.polyline(&stem, 3.0, color);
            self.canvas.polyline(&head, 3.0, color);

            let total = format!("{} {what}", units::bytes(total as f64));
            self.figure(x + 20.0, &units::rate(rate), &total);
        }
    }

    /// Name of the app whose connections are shown, and the way back.
    pub fn app_title(&mut self, id: &AppId, path: &str) {
        const ICON: f32 = 24.0;
        let button = self.layout.back_button(self.button_width(BACK_LABEL));
        self.button(button, BACK_LABEL);
        let (y, right) = (button.y + button.h / 2.0, button.x - 12.0);
        let numbers = if self.view == View::Quality { 460.0 } else { 310.0 };
        let room = right - (MARGIN + numbers) - ICON - 8.0;
        let name = self.canvas.elide(&id.to_string(), bold(14.0), room);
        self.label(&name, (right, y), bold(14.0), self.theme.text, Align::Right);
        let x = right - self.canvas.text_width(&name, bold(14.0)) - 8.0 - ICON;
        self.app_icon(Rect::new(x, y - ICON / 2.0, ICON, ICON), &id.name, path);
    }

    /// The app's own icon, or a tile with its first letter.
    fn app_icon(&mut self, area: Rect, name: &str, path: &str) {
        if let Some(icon) = self.icons.get(path) {
            return self.canvas.image(area, icon);
        }
        self.canvas.rounded_rect(area, area.w * 0.27, self.theme.raised, 1.0);
        let letter = name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?').to_uppercase().to_string();
        let center = (area.x + area.w / 2.0, area.y + area.h / 2.0);
        self.label(&letter, center, bold(area.h * 0.5), self.theme.muted, Align::Center);
    }

    pub fn search(&mut self, field: &Field<'_>) {
        let (t, area) = (self.theme, self.layout.search);
        let y = area.y + area.h / 2.0;
        if field.active {
            let ring = Rect::new(area.x - 1.5, area.y - 1.5, area.w + 3.0, area.h + 3.0);
            self.canvas.rounded_rect(ring, ring.h / 2.0, t.download, 1.0);
        }
        let fill = if field.active { t.sheet } else { t.raised };
        self.canvas.rounded_rect(area, area.h / 2.0, fill, 1.0);

        // A magnifying glass.
        let glass = (area.x + 16.0, y - 1.0);
        self.canvas.circle(glass, 5.5, t.muted);
        self.canvas.circle(glass, 4.0, fill);
        self.canvas.polyline(&[(glass.0 + 4.0, glass.1 + 4.0), (glass.0 + 7.0, glass.1 + 7.0)], 1.6, t.muted);

        let (x, room) = (area.x + 31.0, area.w - 62.0);
        if field.text.is_empty() {
            let hint = self.canvas.elide(field.hint, 13.0, room + 20.0);
            self.label(&hint, (x, y), 13.0, t.muted, Align::Left);
        } else {
            let clear = self.layout.search_clear();
            let color = if self.hovers(clear) { t.text } else { t.muted };
            let (cx, cy) = (clear.x + clear.w / 2.0, clear.y + clear.h / 2.0);
            for side in [-3.5, 3.5] {
                self.canvas.polyline(&[(cx - 3.5, cy - side), (cx + 3.5, cy + side)], 1.6, color);
            }
        }
        // The end of a long text stays visible, because that is where typing happens.
        let width = self.canvas.text_width(field.text, 13.0);
        let start = x + (room - width).min(0.0);
        self.canvas.clip(Rect::new(x, area.y, room + 2.0, area.h));
        self.label(field.text, (start, y), 13.0, t.text, Align::Left);
        if field.active {
            self.canvas.rect(Rect::new(start + width + 0.5, y - 8.0, 1.5, 16.0), t.download, 1.0);
        }
        self.canvas.clip_none();
    }

    /// Place of a measurement. Downloads rise from the zero line and uploads
    /// hang below it, at the same scale.
    fn point(&self, series: &Series, index: usize, value: f64, step: f64) -> (f32, f32) {
        let plot = self.layout.plot;
        let age = (series.history.len() - 1 - index) as f32;
        let x = plot.right() - age / (HISTORY - 1) as f32 * plot.w;
        (x, zero_line(plot) - (value / step) as f32 * plot.h * (ABOVE / 2.0))
    }

    pub fn chart(&mut self, series: &Series, paused: bool) {
        let (t, plot) = (self.theme, self.layout.plot);
        let zero = zero_line(plot);
        let step = axis_step(series);
        let middle = plot.x + plot.w / 2.0;
        let lines: [f32; 4] = [2.0, 1.0, 0.0, -1.0];
        let line_y = |steps: f32| zero - steps * plot.h * (ABOVE / 2.0);
        for steps in lines {
            self.canvas.rect(Rect::new(plot.x, line_y(steps), plot.w, 1.0), t.grid, 0.7);
        }
        if series.history.is_empty() {
            self.label("Measuring…", (middle, plot.y + plot.h / 6.0), 13.0, t.muted, Align::Center);
        } else {
            for (color, value, sign, end) in
                [(t.upload, TX, -1.0, plot.bottom()), (t.download, RX, 1.0, plot.y)]
            {
                let points: Vec<_> = (0..series.history.len())
                    .map(|i| self.point(series, i, sign * value(&series.history[i]), step))
                    .collect();
                let curve = smooth(&points);
                let (first, last) = (points[0].0, points[points.len() - 1].0);
                let mut area = curve.clone();
                area.extend([(last, zero), (first, zero)]);
                self.canvas.gradient(area, color, (zero, 0.08), (end, 0.5));
                self.canvas.polyline(&curve, 2.0, color);
            }
        }
        for steps in lines.into_iter().filter(|steps| *steps != 0.0) {
            // Labels sit inside the chart, on the side of the zero line.
            let line = if steps < 0.0 { line_y(steps) - 25.0 } else { line_y(steps) };
            self.axis_label(&units::axis_rate(step * f64::from(steps.abs())), line);
        }
        self.time_axis(paused);
    }

    /// Value of a gridline, readable on top of the chart.
    fn axis_label(&mut self, text: &str, line: f32) {
        let width = self.canvas.text_width(text, 11.0);
        let back = Rect::new(MARGIN - 6.0, line + 4.0, width + 12.0, 17.0);
        self.canvas.rounded_rect(back, 8.5, self.theme.surface, 0.75);
        self.label(text, (MARGIN, line + 12.5), 11.0, self.theme.muted, Align::Left);
    }

    fn time_axis(&mut self, paused: bool) {
        let (t, plot) = (self.theme, self.layout.plot);
        let middle = plot.x + plot.w / 2.0;
        let axis_y = plot.bottom() + 13.0;
        self.label("2 min ago", (MARGIN, axis_y), 11.0, t.muted, Align::Left);
        self.label("1 min ago", (middle, axis_y), 11.0, t.muted, Align::Center);
        self.label("now", (plot.right() - MARGIN, axis_y), 11.0, t.muted, Align::Right);
        if paused {
            let text = "Paused. Press Space to resume.";
            let width = self.button_width(text) + 12.0;
            let area = Rect::new(middle - width / 2.0, plot.y + 10.0, width, 28.0);
            self.canvas.rounded_rect(area, 14.0, t.raised, 1.0);
            self.label(text, (middle, area.y + 14.0), 12.0, t.text, Align::Center);
        }
    }

    /// Latency over time. Moments without TCP traffic leave a gap.
    pub fn latency_chart(&mut self, series: &Series, paused: bool) {
        let (t, plot) = (self.theme, self.layout.plot);
        let step = latency_step(series);
        for steps in 0..=2u8 {
            let y = plot.bottom() - f32::from(steps) / 2.0 * plot.h;
            self.canvas.rect(Rect::new(plot.x, y, plot.w, 1.0), t.grid, 0.7);
        }
        let mut drawn = false;
        for run in runs(&series.latencies) {
            let points: Vec<_> = run
                .into_iter()
                .map(|(index, value)| self.latency_point(series, index, value, step))
                .collect();
            let curve = smooth(&points);
            let (first, last) = (points[0].0, points[points.len() - 1].0);
            let mut area = curve.clone();
            area.extend([(last, plot.bottom()), (first, plot.bottom())]);
            self.canvas.gradient(area, t.latency, (plot.bottom(), 0.05), (plot.y, 0.5));
            self.canvas.polyline(&curve, 2.0, t.latency);
            drawn = true;
        }
        if !drawn {
            let at = (plot.x + plot.w / 2.0, plot.y + plot.h / 2.0);
            self.label("Waiting for TCP connections…", at, 13.0, t.muted, Align::Center);
        }
        for steps in 1..=2u8 {
            let line = plot.bottom() - f32::from(steps) / 2.0 * plot.h;
            self.axis_label(&units::axis_time(step * f64::from(steps)), line);
        }
        self.time_axis(paused);
    }

    fn latency_point(&self, series: &Series, index: usize, value: f64, step: f64) -> (f32, f32) {
        let plot = self.layout.plot;
        let (x, _) = self.point(series, index, 0.0, 1.0);
        (x, plot.bottom() - (value / step) as f32 * plot.h / 2.0)
    }

    fn marker(&mut self, at: (f32, f32), color: Color) {
        self.canvas.circle(at, 6.0, self.theme.surface);
        self.canvas.circle(at, 4.0, color);
    }

    /// Crosshair and values for the second under the pointer.
    pub fn chart_tooltip(&mut self, series: &Series) {
        let (t, plot) = (self.theme, self.layout.plot);
        let Some((px, _)) = self.pointer.filter(|p| plot.contains(*p)) else { return };
        let age = ((plot.right() - px) / plot.w * (HISTORY - 1) as f32).round() as usize;
        let Some(index) = series.history.len().checked_sub(age + 1) else { return };
        let x = self.point(series, index, 0.0, 1.0).0;
        self.canvas.rect(Rect::new(x, plot.y, 1.0, plot.h), t.muted, 0.6);
        let mut lines = Vec::new();
        if self.view == View::Quality {
            let latency = series.latencies[index];
            if let Some(value) = latency {
                let at = self.latency_point(series, index, value, latency_step(series));
                self.marker(at, t.latency);
            }
            let text = latency.map_or_else(|| "no traffic".into(), units::time);
            lines.push((38.0, "Latency", t.latency, text));
        } else {
            let (rate, step) = (series.history[index], axis_step(series));
            let (down, up) =
                (self.point(series, index, rate.rx, step), self.point(series, index, -rate.tx, step));
            self.marker(up, t.upload);
            self.marker(down, t.download);
            lines.push((38.0, "Download", t.download, units::rate(rate.rx)));
            lines.push((58.0, "Upload", t.upload, units::rate(rate.tx)));
        }

        let size = (168.0, 36.0 + 20.0 * lines.len() as f32);
        let x = if x + 14.0 + size.0 > plot.right() - 10.0 { x - 14.0 - size.0 } else { x + 14.0 };
        let card = Rect::new(x, plot.y + 6.0, size.0, size.1);
        self.card(card, 12.0);
        let when = if age == 0 { "Now".to_owned() } else { format!("{age} s ago") };
        self.label(&when, (card.x + 14.0, card.y + 16.0), 11.0, t.muted, Align::Left);
        for (y, name, color, value) in lines {
            let y = card.y + y;
            self.canvas.circle((card.x + 18.0, y), 4.0, color);
            self.label(name, (card.x + 29.0, y), 12.0, t.muted, Align::Left);
            self.label(&value, (card.right() - 14.0, y), 12.0, t.text, Align::Right);
        }
    }

    /// A floating surface with a hairline around it.
    fn card(&mut self, area: Rect, radius: f32) {
        let border = Rect::new(area.x - 1.0, area.y - 1.0, area.w + 2.0, area.h + 2.0);
        self.canvas.rounded_rect(border, radius + 1.0, self.theme.grid, 1.0);
        self.canvas.rounded_rect(area, radius, self.theme.sheet, 1.0);
    }

    /// The list of apps. Those found through a connection say which one.
    pub fn apps(&mut self, rows: &[(&AppId, &AppTraffic, Match)], sort: (SortBy, bool), scroll: f32) {
        self.table_header("App", self.layout.middle.map(|column| (column, "Last 2 minutes")), sort);
        let (t, layout) = (self.theme, self.layout);
        self.canvas.clip(layout.rows);
        for (index, (id, app, found)) in visible(rows, ROW, scroll, layout.rows) {
            let row = layout.row(index, ROW, scroll);
            let y = row.y + row.h / 2.0;
            if self.hovers(row) && self.hovers(layout.rows) {
                self.canvas.rounded_rect(row, 10.0, t.raised, 0.7);
            }
            self.app_icon(Rect::new(row.x + 9.0, y - 11.0, 22.0, 22.0), &id.name, &app.path);
            let x = row.x + 41.0;
            let name = self.canvas.elide(&id.name, 13.0, layout.name_width());
            self.label(&name, (x, y), 13.0, t.text, Align::Left);
            let detail = match found {
                Match::Name => id.starters(),
                Match::Connection(remote, _) => Some(match remote {
                    Some(remote) => format!("to {}", geo::describe(remote.address)),
                    None => "to an unknown address".into(),
                }),
            };
            if let Some(detail) = detail {
                let used = self.canvas.text_width(&name, 13.0) + 8.0;
                let room = layout.name_width() - used;
                if room > 40.0 {
                    let detail = self.canvas.elide(&detail, 12.0, room);
                    self.label(&detail, (x + used, y), 12.0, t.muted, Align::Left);
                }
            }
            if let Some(column) = layout.middle {
                self.small_chart(Rect::new(column.x, y - 12.0, column.w, 24.0), &app.series);
            }
            self.numbers(y, app.series.rate, app.series.total, &app.series.quality);
        }
        self.canvas.clip_none();
        self.scrollbar(layout.max_scroll(rows.len(), ROW), scroll);
    }

    /// Shows when an app was active. Each has its own scale; the numbers next to
    /// it tell how much it was.
    fn small_chart(&mut self, area: Rect, series: &Series) {
        if self.view == View::Quality {
            return self.small_latency_chart(area, series);
        }
        const SECONDS: usize = 3;
        let zero = area.y + area.h * ABOVE;
        self.canvas.rect(Rect::new(area.x, zero, area.w, 1.0), self.theme.grid, 1.0);
        let step = axis_peak(series);
        if step <= 0.0 {
            return;
        }
        // Newest first, so that the groups stay the same from one second to the next.
        let history: Vec<Rate> = series.history.iter().rev().copied().collect();
        for (color, value, sign) in [(self.theme.upload, TX, -1.0), (self.theme.download, RX, 1.0)] {
            let x = |index: usize| area.right() - (index * SECONDS) as f32 / HISTORY as f32 * area.w;
            let mut outline = vec![(area.right(), zero)];
            for (index, group) in history.chunks(SECONDS).enumerate() {
                let mean = group.iter().map(value).sum::<f64>() / group.len() as f64;
                let y = zero - sign * (mean / step) as f32 * area.h * (ABOVE / 2.0);
                outline.extend([(x(index), y), (x(index + 1).max(area.x) + 0.6, y)]);
            }
            let end = outline[outline.len() - 1].0;
            outline.push((end, zero));
            self.canvas.polygon(outline, color, 1.0);
        }
    }

    fn small_latency_chart(&mut self, area: Rect, series: &Series) {
        let area = Rect::new(area.x, area.y + 2.0, area.w, area.h - 6.0);
        self.canvas.rect(Rect::new(area.x, area.bottom(), area.w, 1.0), self.theme.grid, 1.0);
        let highest = series.latencies.iter().flatten().copied().fold(0.0, f64::max);
        for run in runs(&series.latencies) {
            let points: Vec<_> = run
                .into_iter()
                .map(|(index, value)| {
                    let age = (series.latencies.len() - 1 - index) as f32;
                    let x = area.right() - age / (HISTORY - 1) as f32 * area.w;
                    (x, area.bottom() - (value / highest) as f32 * (area.h - 2.0))
                })
                .collect();
            self.canvas.polyline(&points, 1.5, self.theme.latency);
        }
    }

    /// Where one app is connected to.
    pub fn connections(&mut self, rows: &[(Option<Remote>, &Connection)], sort: (SortBy, bool), scroll: f32) {
        let (t, layout) = (self.theme, self.layout);
        let addresses = layout.address_column();
        self.table_header("Connected to", addresses.map(|column| (column, "Address")), sort);
        let end = addresses.map_or(layout.column(SortBy::Download).x, |column| column.x);
        let x = layout.rows.x + 44.0;
        let width = end - x - 12.0;
        self.canvas.clip(layout.rows);
        for (index, (remote, connection)) in visible(rows, CONNECTION_ROW, scroll, layout.rows) {
            let row = layout.row(index, CONNECTION_ROW, scroll);
            let Description { title, detail, country } = describe(*remote);
            let flag = Rect::new(row.x + 10.0, row.y + row.h / 2.0 - 7.0, 22.0, 14.0);
            match country {
                Some(country) => self.canvas.image(flag, &country.flag()),
                None => self.canvas.rounded_rect(flag, 3.0, t.raised, 1.0),
            }
            let (first, second) = (row.y + 15.0, row.y + 32.0);
            let mut lines = vec![(x, width, title, detail)];
            if let Some(remote) = remote {
                match addresses {
                    Some(column) => {
                        let port = format!("{} port {}", remote.protocol, remote.port);
                        lines.push((column.x, column.w, remote.address.to_string(), port));
                    }
                    None if lines[0].3.is_empty() => lines[0].3 = remote.to_string(),
                    None => lines[0].3 = format!("{}, {remote}", lines[0].3),
                }
            }
            for (x, width, title, detail) in lines {
                let title = self.canvas.elide(&title, 13.0, width);
                let y = if detail.is_empty() { row.y + row.h / 2.0 } else { first };
                self.label(&title, (x, y), 13.0, t.text, Align::Left);
                let detail = self.canvas.elide(&detail, 11.0, width);
                self.label(&detail, (x, second), 11.0, t.muted, Align::Left);
            }
            self.numbers(row.y + row.h / 2.0, connection.rate, connection.total, &connection.quality);
        }
        self.canvas.clip_none();
        self.scrollbar(layout.max_scroll(rows.len(), CONNECTION_ROW), scroll);
    }

    fn table_header(&mut self, first: &str, middle: Option<(Rect, &str)>, sort: (SortBy, bool)) {
        self.canvas.rounded_rect(self.layout.sheet, 16.0, self.theme.sheet, 1.0);
        for (column, name) in self.view.columns() {
            let name = if column == SortBy::Name { first } else { name };
            self.column_header(column, name, (sort.0 == column).then_some(sort.1));
        }
        if let Some((column, name)) = middle {
            let header = self.layout.table_header;
            let at = (column.x, header.y + header.h / 2.0);
            self.label(name, at, 12.0, self.theme.muted, Align::Left);
        }
    }

    /// Says why the list is empty and what to do about it.
    pub fn empty_list(&mut self, title: &str, help: &str) {
        let rows = self.layout.rows;
        let (x, y) = (self.layout.width / 2.0, rows.y + (rows.h / 2.0 - 12.0).min(70.0));
        let title = self.canvas.elide(title, bold(14.0), rows.w - 40.0);
        self.label(&title, (x, y), bold(14.0), self.theme.text, Align::Center);
        self.label(help, (x, y + 22.0), 12.0, self.theme.muted, Align::Center);
    }

    fn numbers(&mut self, y: f32, rate: Rate, total: Traffic, quality: &Quality) {
        let optional = |column, value: Option<f64>, format: fn(f64) -> String| {
            (column, value.map_or_else(|| "–".into(), format), value.is_none())
        };
        let cells = match self.view {
            View::Traffic => [
                (SortBy::Download, units::rate(rate.rx), rate.rx < 1.0),
                (SortBy::Upload, units::rate(rate.tx), rate.tx < 1.0),
                (SortBy::Total, units::bytes(total.sum() as f64), false),
            ],
            View::Quality => [
                optional(SortBy::Latency, quality.latency(), units::time),
                optional(SortBy::Variation, quality.variation(), units::time),
                optional(SortBy::Resent, quality.resent(), units::share),
            ],
        };
        for (column, text, quiet) in cells {
            let color = if quiet { self.theme.muted } else { self.theme.text };
            let at = (self.layout.column(column).right() - 8.0, y);
            self.label(&text, at, 13.0, color, Align::Right);
        }
    }

    fn column_header(&mut self, column: SortBy, name: &str, sorted: Option<bool>) {
        let cell = self.layout.column(column);
        let y = cell.y + cell.h / 2.0;
        let active = sorted.is_some() || self.hovers(cell);
        let color = if active { self.theme.text } else { self.theme.muted };
        let (x, align) = if column == SortBy::Name {
            (cell.x + 10.0, Align::Left)
        } else {
            (cell.right() - 8.0, Align::Right)
        };
        self.label(name, (x, y), 12.0, color, align);
        if let Some(descending) = sorted {
            let width = self.canvas.text_width(name, 12.0);
            let x = if align == Align::Left { x + width + 9.0 } else { x - width - 9.0 };
            let tip = if descending { 2.5 } else { -2.5 };
            self.canvas.polygon(vec![(x - 3.5, y - tip), (x + 3.5, y - tip), (x, y + tip)], color, 1.0);
        }
    }

    fn scrollbar(&mut self, max: f32, scroll: f32) {
        let rows = self.layout.rows;
        if max > 0.0 {
            let height = (rows.h * rows.h / (rows.h + max)).max(24.0);
            let y = rows.y + (rows.h - height) * (scroll / max);
            self.canvas.rounded_rect(
                Rect::new(rows.right() + 1.0, y, 4.0, height),
                2.0,
                self.theme.neutral,
                0.6,
            );
        }
    }

    pub fn footer(&mut self, notice: Option<Notice>, left: &str, right: &str) {
        let (t, footer) = (self.theme, self.layout.footer);
        let button = self.layout.about_button();
        let center = (button.x + button.w / 2.0, button.y + button.h / 2.0);
        self.canvas.circle(center, button.w / 2.0, if self.hovers(button) { t.grid } else { t.raised });
        self.label("i", center, bold(12.0), t.text, Align::Center);

        let y = footer.y + footer.h / 2.0 + 0.5;
        let end = self.layout.footer_end();
        let Some(notice) = notice else {
            self.label(left, (MARGIN, y), 12.0, t.muted, Align::Left);
            self.label(right, (end, y), 12.0, t.muted, Align::Right);
            return;
        };
        let mut room = end - MARGIN;
        if let Some(action) = notice.action {
            let width = self.button_width(action);
            self.button(self.layout.footer_button(width), action);
            room -= width + 12.0;
        }
        let text = self.canvas.elide(notice.text, 12.0, room);
        self.label(&text, (MARGIN, y), 12.0, t.text, Align::Left);
    }

    pub fn about(&mut self) {
        let (t, card) = (self.theme, self.layout.about_card());
        self.canvas.rect(Rect::new(0.0, 0.0, self.layout.width, self.layout.footer.bottom()), t.surface, 0.8);
        self.card(card, 20.0);

        let center = card.x + card.w / 2.0;
        icon::draw(self.canvas, (center - 40.0, card.y + 18.0), 80.0, 1.0);
        self.label(TITLE, (center, card.y + 118.0), bold(20.0), t.text, Align::Center);
        let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
        self.label(&version, (center, card.y + 143.0), 12.0, t.muted, Align::Center);
        self.label(env!("CARGO_PKG_DESCRIPTION"), (center, card.y + 170.0), 13.0, t.text, Align::Center);
        let link = website_label();
        self.button(self.layout.website_button(self.button_width(link)), link);
        let credit = format!("{}, {}", geo::CREDIT, geo::edition());
        self.label(&credit, (center, card.y + 244.0), 11.0, t.muted, Align::Center);
        self.label("MIT License", (center, card.y + 262.0), 11.0, t.muted, Align::Center);
    }

    fn button_width(&self, label: &str) -> f32 {
        button_width(self.canvas, label)
    }
}

pub fn button_width(canvas: &Canvas, label: &str) -> f32 {
    canvas.text_width(label, 12.0) + 24.0
}

/// The website's address without the part nobody reads.
pub fn website_label() -> &'static str {
    WEBSITE.trim_start_matches("https://")
}

/// Rows that are on screen, with their index.
fn visible<T>(rows: &[T], height: f32, scroll: f32, area: Rect) -> impl Iterator<Item = (usize, &T)> {
    let count = (area.h / height) as usize + 2;
    rows.iter().enumerate().skip((scroll / height) as usize).take(count)
}

struct Description {
    title: String,
    detail: String,
    country: Option<Country>,
}

fn describe(remote: Option<Remote>) -> Description {
    let named = |title: &str| Description { title: title.into(), detail: String::new(), country: None };
    let Some(remote) = remote else { return named("Unknown address") };
    if geo::is_local(remote.address) {
        return named("Local network");
    }
    let geo::Place { country, network } = geo::place(remote.address);
    let details = [
        country.map(|country| country.name().to_owned()),
        network.map(|network| format!("AS{}", network.number)),
    ];
    Description {
        title: network.map_or_else(|| remote.address.to_string(), |network| network.name.to_owned()),
        detail: details.into_iter().flatten().collect::<Vec<_>>().join(", "),
        country,
    }
}

fn zero_line(plot: Rect) -> f32 {
    plot.y + plot.h * ABOVE
}

/// Smallest gridline distance that fits everything: two steps above the zero
/// line and one below it.
fn axis_peak(series: &Series) -> f64 {
    series.history.iter().map(|rate| (rate.rx / 2.0).max(rate.tx)).fold(0.0, f64::max)
}

fn axis_step(series: &Series) -> f64 {
    round_step(axis_peak(series).max(5_000.0))
}

/// The latency chart has two steps, all above zero.
fn latency_step(series: &Series) -> f64 {
    let highest = series.latencies.iter().flatten().copied().fold(0.0, f64::max);
    round_step((highest / 2.0).max(0.005))
}

/// Splits a line with gaps into its connected parts. Short pauses are bridged,
/// because most apps do not use the network every single second.
fn runs(values: &VecDeque<Option<f64>>) -> Vec<Vec<(usize, f64)>> {
    const LONGEST_PAUSE: usize = 6;
    let mut runs: Vec<Vec<(usize, f64)>> = Vec::new();
    for (index, value) in values.iter().enumerate().filter_map(|(i, value)| Some((i, (*value)?))) {
        match runs.last_mut() {
            Some(run) if index - run[run.len() - 1].0 <= LONGEST_PAUSE => run.push((index, value)),
            _ => runs.push(vec![(index, value)]),
        }
    }
    runs
}

/// Distance between two gridlines: 1, 2 or 5 times a power of ten.
fn round_step(least: f64) -> f64 {
    let power = 10f64.powf(least.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * power).find(|step| *step >= least).unwrap_or(least)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Protocol;

    #[test]
    fn describes_where_a_connection_goes() {
        let at = |address: &str| {
            describe(Some(Remote { address: address.parse().unwrap(), port: 443, protocol: Protocol::Tcp }))
        };
        let google = at("8.8.8.8");
        assert_eq!((google.title.as_str(), google.detail.as_str()), ("Google LLC", "United States, AS15169"));
        assert_eq!(google.country.unwrap().code(), "US");
        assert_eq!(at("192.168.1.9").title, "Local network");
        assert_eq!(describe(None).country, None);
    }

    #[test]
    fn long_pauses_split_the_latency_line() {
        let mut values = VecDeque::from([Some(0.1), None, Some(0.2)]);
        values.extend([None; 9]);
        values.push_back(Some(0.3));
        assert_eq!(runs(&values), [vec![(0, 0.1), (2, 0.2)], vec![(12, 0.3)]]);
        assert!(runs(&[None; 3].into()).is_empty());
    }

    #[test]
    fn axis_steps_are_round_and_cover_both_directions() {
        let step =
            |rx: f64, tx: f64| axis_step(&Series { history: [Rate { rx, tx }].into(), ..Series::default() });
        assert_eq!(step(0.0, 0.0), 5_000.0);
        assert_eq!(step(10_000.0, 0.0), 5_000.0);
        assert_eq!(step(11_000.0, 0.0), 10_000.0);
        assert_eq!(step(7.3e6, 0.0), 5e6);
        assert_eq!(step(1.0, 7.3e6), 1e7);
        for exponent in 1..12 {
            let peak = 3.7 * 10f64.powi(exponent);
            assert!(step(peak, 0.0) * 2.0 >= peak && step(0.0, peak) >= peak);
        }
    }
}
