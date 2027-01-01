//! Saved usage. Recompute on measurements and report changes, not every frame.
//! Only the current page of the ranking needs controls or text layout.

use super::{Action, Builder, Frame, PADDING, Rect, Shape, TEXT};
use crate::history::{Comparison, Summary};
use crate::model::Traffic;
use crate::quota::{Date, Moment};
use crate::ui::{App, Response};
use crate::units::Format;
use std::cmp::Reverse;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

mod overview;
use overview::{Period, Snapshot};

const PAGE_SIZE: usize = 20;

#[derive(Debug)]
enum Export {
    Choosing(u64, String),
    Saved,
    Cancelled,
    Exists,
    Failed,
}

#[derive(Debug, Default)]
pub(in crate::ui) struct Report {
    name: Option<String>,
    hour: Option<(Date, u32)>,
    uploads: bool,
    offset: usize,
    summary: Box<Summary>,
    periods: Vec<Period>,
    travel: Option<Snapshot>,
    today: Option<Comparison>,
    week: Option<Comparison>,
    now: Moment,
    export: Option<Export>,
}

impl App {
    pub(in crate::ui) fn start_history(&mut self) {
        if let Some(open) = &mut self.page {
            open.history.name = self.selected.as_ref().map(|choice| choice.name().to_owned());
        }
        self.refresh_history((self.host.now)());
    }

    pub(in crate::ui) fn refresh_history(&mut self, now: Moment) {
        let Some(open) = self.page.as_mut().filter(|p| p.report == Some(Action::History)) else {
            return;
        };
        // A leap second is recorded in the last minute of this date.
        let now = Moment { seconds: now.seconds.min(86_399), ..now };
        let report = &mut open.history;
        let days = open.days.unwrap_or(self.settings.history_days).min(self.settings.history_days);
        let name = report.name.as_deref();
        report.now = now;
        let hour = report.hour.and_then(|(date, h)| self.history.hour(date, h, days, now));
        let mut summary = if let Some(hour) = hour {
            hour
        } else {
            report.hour = None;
            report.today = self.history.matched_hours(name, 1, now);
            report.week = if days >= 7 { self.history.matched_hours(name, 7, now) } else { None };
            if let Some(name) = name {
                let mut summary = self.history.for_app(name, days, now);
                // Only attach names that actually occur in saved buckets to exports.
                if !summary.total.is_zero() {
                    summary.apps.push((name.into(), summary.total));
                }
                summary
            } else {
                self.history.summary(days, now)
            }
        };
        let local = !self.settings.privacy && !self.sharing && self.host.remote.is_none();
        report.periods.clear();
        if report.hour.is_none() && name.is_none() {
            for span in [1, 7] {
                if span > days {
                    continue;
                }
                let shorter;
                let totals = if days == span {
                    &summary
                } else {
                    shorter = self.history.summary(span, now);
                    &shorter
                };
                if !totals.daily.is_empty() {
                    report.periods.push(Period::new(span, totals, local));
                }
            }
        }
        let span = days.min(7).min(self.settings.travel_days);
        if !local || span == 0 || name.is_some() {
            report.travel = None;
        } else if report.hour.is_none()
            && !summary.daily.is_empty()
            && report.travel.as_ref().is_none_or(|s| s.at.date != now.date || s.span != span)
        {
            report.travel = Some(Snapshot::start(&self.travel, now, span));
        }
        if report.uploads {
            summary.apps.sort_by_key(|(_, amount)| Reverse(amount.tx));
        }
        report.offset = report.offset.min(summary.apps.len().saturating_sub(1) / PAGE_SIZE * PAGE_SIZE);
        *report.summary = summary;
    }

    pub(in crate::ui) fn history_action(&mut self, action: Action) -> Response {
        let Some(open) = self.page.as_mut().filter(|p| p.report == Some(Action::History)) else {
            return Response::Nothing;
        };
        let report = &mut open.history;
        let days = open.days.unwrap_or(self.settings.history_days).min(self.settings.history_days);
        if days == 0 || self.host.remote.is_some() {
            return Response::Nothing;
        }
        match action {
            Action::HistoryRefresh if report.travel.is_some() => {
                report.travel = None;
                self.refresh_history((self.host.now)());
                return Response::Redraw;
            }
            Action::ReportDays(days) => open.days = Some(days),
            Action::HistoryHour(date, h) => report.hour = Some((date, h)),
            Action::HistoryBack => report.hour = None,
            Action::HistoryAll => report.name = None,
            Action::HistoryApp(index) => {
                let Some((name, _)) = report.summary.apps.get(index) else { return Response::Nothing };
                report.name = Some(name.clone());
                report.hour = None;
            }
            Action::HistoryUploads(on) => report.uploads = on,
            Action::HistoryPage(offset) => {
                report.offset = offset;
                return Response::Redraw;
            }
            Action::HistoryCsv | Action::HistoryJson | Action::SaveHistoryCsv | Action::SaveHistoryJson
                if report.hour.is_none()
                    && !report.summary.daily.is_empty()
                    && (report.name.is_none() || !report.summary.total.is_zero()) =>
            {
                let save = matches!(action, Action::SaveHistoryCsv | Action::SaveHistoryJson);
                if save && matches!(report.export, Some(Export::Choosing(..))) {
                    return Response::Nothing;
                }
                let (name, text) = if matches!(action, Action::HistoryCsv | Action::SaveHistoryCsv) {
                    ("bytewatch.csv", report.summary.csv())
                } else {
                    ("bytewatch.json", report.summary.json(days))
                };
                if !save {
                    return self.hand_over(text, Response::Copy);
                }
                static NEXT: AtomicU64 = AtomicU64::new(0);
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                report.export = Some(Export::Choosing(id, text));
                return Response::SaveHistory(name, id);
            }
            _ => return Response::Nothing,
        }
        report.offset = 0;
        if !matches!(action, Action::HistoryUploads(_)) {
            open.scroll = 0.;
            report.export = None;
        }
        self.refresh_history((self.host.now)());
        Response::Redraw
    }

    /// A dialog can run a nested event loop. Keep the exact snapshot from
    /// the click, and discard late results if the report has since changed.
    pub(crate) fn history_destination(&mut self, id: u64, path: io::Result<Option<PathBuf>>) {
        let Some(open) = self.page.as_mut().filter(|p| p.report == Some(Action::History)) else {
            return;
        };
        let state = &mut open.history.export;
        let Some(Export::Choosing(request, text)) = &*state else { return };
        if *request != id || self.host.remote.is_some() || self.settings.history_days == 0 {
            return;
        }
        *state = Some(match path {
            Ok(None) => Export::Cancelled,
            Err(_) => Export::Failed,
            Ok(Some(path)) => match crate::history::save_export(&path, text) {
                Ok(()) => Export::Saved,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Export::Exists,
                Err(_) => Export::Failed,
            },
        });
    }
}

fn change([current, previous]: [Traffic; 2], units: Format) -> String {
    let bytes = |traffic: Traffic| units.bytes(traffic.sum() as f64);
    let mut comparison = format!("{} / {}", bytes(current), bytes(previous));
    if previous.sum() != 0 {
        let percent = 100. * (current.sum() as f64 / previous.sum() as f64 - 1.);
        comparison.push_str(&format!("    {}%", units.number(&format!("{percent:+.1}"))));
    }
    comparison
}

fn usage(traffic: Traffic, units: Format) -> String {
    format!("↓ {}    ↑ {}", units.bytes(traffic.rx as f64), units.bytes(traffic.tx as f64))
}

impl Builder<'_> {
    pub(super) fn history_report(&mut self, app: &App) {
        let Some(open) = &app.page else { return };
        let report = &open.history;
        let summary = &report.summary;
        let (texts, units) = (app.texts(), app.units());
        if let Some((date, hour)) = report.hour {
            self.open_card(&format!("{date}    {hour:02}:00 – {hour:02}:59"));
            self.button(
                &usage(summary.total, units),
                Some(texts.coverage_help),
                texts.history,
                Action::HistoryBack,
            );
            if !app.settings.privacy && !app.is_remote() && app.travel.hours().any(|h| h == (date, hour)) {
                self.button(texts.show_connections, None, texts.travel, Action::TravelHour(date, hour));
            }
            self.close_card();
            self.history_apps(app, report);
            return;
        }
        let retention = app.settings.history_days;
        let days = open.days.unwrap_or(retention).min(retention);
        let name = report.name.as_deref();
        self.open_card(&self.canvas.elide(
            name.unwrap_or(texts.measurement),
            TEXT,
            self.width - 2. * PADDING,
        ));
        if let Some(error) = app.history.error() {
            self.row(texts.history, Some(error), 0.);
        }
        let label = |n: u8| n.to_string();
        match retention {
            30 => self.choice(texts.history_days, None, [1, 7, 30], days, Action::ReportDays, label),
            7 => self.choice(texts.history_days, None, [1, 7], days, Action::ReportDays, label),
            1 => {
                self.row(texts.history_days, Some("1"), 0.);
            }
            _ => self.choice(
                texts.history_days,
                Some(texts.history_help),
                [0, 1, 7, 30],
                days,
                Action::HistoryDays,
                |n| if n == 0 { texts.off.into() } else { label(n) },
            ),
        }
        if days == 0 {
            self.close_card();
            return;
        }
        if name.is_some() {
            self.button(
                &usage(summary.total, units),
                Some(texts.coverage_help),
                texts.show_all_apps,
                Action::HistoryAll,
            );
        } else {
            self.row(&usage(summary.total, units), Some(texts.coverage_help), 0.);
        }
        if report.today.is_some() || report.week.is_some() {
            let cutoff = format!("{:02}:00", report.now.seconds.min(86_399) / 3600);
            self.row(&crate::i18n::fill(texts.history_matched, &[&cutoff]), None, 0.);
        }
        for (label, comparison) in [(texts.history_today, &report.today), (texts.history_week, &report.week)]
        {
            if let Some(pair) = comparison {
                let hours = crate::i18n::fill(texts.quota_hours, &[&pair.hours.to_string()]);
                self.row(label, Some(&format!("{} · {hours}", change(pair.totals, units))), 0.);
            }
        }
        if let Some(result) = &report.export {
            let status = match result {
                Export::Choosing(..) => texts.history_saving,
                Export::Cancelled => texts.history_cancelled,
                Export::Saved => texts.history_saved,
                Export::Exists => texts.history_exists,
                Export::Failed => texts.history_failed,
            };
            self.row(status, None, 0.);
        }
        self.close_card();
        if summary.daily.is_empty() || (name.is_some() && summary.total.is_zero()) {
            self.open_card(texts.daily);
            self.row(texts.no_traffic_yet, None, 0.);
            self.close_card();
            return;
        }
        self.buttons(&[
            (&format!("{} CSV", texts.copy), Action::HistoryCsv),
            (&format!("{} JSON", texts.copy), Action::HistoryJson),
            (&format!("{} CSV…", texts.history_save), Action::SaveHistoryCsv),
            (&format!("{} JSON…", texts.history_save), Action::SaveHistoryJson),
        ]);
        if name.is_none() {
            self.history_overview(app, report);
        } else {
            let (title, values) = if days == 1 {
                ("00 – 23", summary.by_date[&report.now.date].to_vec())
            } else {
                let mut values = vec![None; usize::from(days)];
                for &(date, total) in &summary.daily {
                    let midnight = Moment { date, seconds: 0 };
                    let age = (report.now.number() - midnight.number()).div_euclid(86400);
                    values[usize::from(days) - 1 - age as usize] = Some(total.sum());
                }
                (texts.daily, values)
            };
            self.open_card(title);
            let area = Rect::new(self.left + PADDING, self.y + 10., self.width - 2. * PADDING, 72.);
            self.add(area, Shape::HistoryChart(values), None);
            self.y = area.bottom() + 10.;
            self.close_card();
        }
        let peak = summary.by_date.values().flatten().flatten().copied().max().unwrap_or(0).max(1);
        self.open_card(&format!("{}    00 – 23", texts.daily));
        self.row(texts.history_pick_hour, None, 0.);
        for &(date, total) in summary.daily.iter().rev() {
            let area = self.row(
                &date.to_string(),
                Some(&usage(total, units)),
                (self.width - 160.).clamp(240., 420.),
            );
            let step = area.w / 24.;
            for (hour, bytes) in summary.by_date[&date].iter().enumerate() {
                let strength = bytes.map(|bytes| (bytes as f32 / peak as f32).sqrt());
                // The canvas mirrors controls in RTL, but time always runs left to right.
                let slot = if app.is_rtl() { 23 - hour } else { hour };
                let cell = Rect::new(area.x + slot as f32 * step, area.y, step, area.h);
                self.add(
                    cell,
                    Shape::HistoryCell(strength),
                    bytes.map(|_| Action::HistoryHour(date, hour as u32)),
                );
            }
        }
        self.close_card();
        if name.is_none() && !summary.apps.is_empty() {
            self.history_apps(app, report);
        }
    }

    fn history_apps(&mut self, app: &App, report: &Report) {
        let texts = app.texts();
        let apps = &report.summary.apps;
        self.open_card(texts.apps);
        if apps.is_empty() {
            self.row(texts.no_traffic_yet, None, 0.);
        } else {
            self.choice(texts.apps, None, [false, true], report.uploads, Action::HistoryUploads, |upload| {
                if upload { texts.upload.into() } else { "↓ + ↑".into() }
            });
            if apps.len() > PAGE_SIZE {
                let start = report.offset;
                let end = (start + PAGE_SIZE).min(apps.len());
                let area = self.row(&format!("{} – {} / {}", start + 1, end, apps.len()), None, 100.);
                for (x, label, target) in [
                    (area.x, "−", start.checked_sub(PAGE_SIZE)),
                    (area.x + 52., "+", (end < apps.len()).then_some(end)),
                ] {
                    if let Some(offset) = target {
                        self.add(
                            Rect::new(x, area.y, 48., area.h),
                            Shape::Button(label.into()),
                            Some(Action::HistoryPage(offset)),
                        );
                    }
                }
            }
            for (index, (name, amount)) in apps.iter().enumerate().skip(report.offset).take(PAGE_SIZE) {
                let room = self.width - 2. * PADDING - self.canvas.text_width(texts.history, 12.) - 48.;
                let name = self.canvas.elide(name, TEXT, room);
                self.button(
                    &name,
                    Some(&usage(*amount, app.units())),
                    texts.history,
                    Action::HistoryApp(index),
                );
            }
        }
        self.close_card();
    }
}

impl Frame<'_> {
    pub(super) fn history_chart(&mut self, area: Rect, values: &[Option<u64>]) {
        self.left_to_right(area, |frame, area| {
            let peak = values.iter().flatten().copied().max().unwrap_or(0).max(1) as f32;
            let step = area.w / values.len() as f32;
            for (index, bytes) in values.iter().enumerate() {
                let Some(bytes) = bytes else { continue };
                let height = (area.h * *bytes as f32 / peak).max(1.);
                let bar = Rect::new(area.x + index as f32 * step, area.bottom() - height, step - 2., height);
                frame.canvas.rect(bar, frame.theme.accent, 0.9);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::units::PLAIN;

    #[test]
    fn history_change_handles_zero_and_uses_combined_bytes() {
        let a = Traffic { rx: 5, tx: 25 };
        let b = Traffic { rx: 20, tx: 0 };
        assert!(change([a, b], PLAIN).ends_with("+50.0%"));
        assert!(change([b, a], PLAIN).ends_with("-33.3%"));
        assert!(!change([a, Traffic::default()], PLAIN).contains('%'));
    }
}
