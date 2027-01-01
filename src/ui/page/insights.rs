//! Local traffic report. Opening this page does not start any probes or recording.
use super::{Action, Builder, Shape};
use crate::gfx::Rect;
use crate::i18n::Language;
use crate::model::{Destination, Grouping, Model, SortBy, UNATTRIBUTED};
use crate::ui::insights::upload_change;
use crate::ui::{App, Choice, destination_name};
use std::collections::BTreeMap;

impl Builder<'_> {
    fn proportion(&mut self, part: f64, upload: bool) {
        let area = Rect::new(self.left + super::PADDING, self.y, self.width - 2. * super::PADDING, 4.);
        self.add(area, Shape::Proportion(part as f32, upload), None);
        self.y += 12.;
    }

    pub(super) fn insight_report(&mut self, app: &App) {
        if app.settings.privacy || app.sharing || app.is_remote() {
            return;
        }
        let t = app.texts();
        let units = app.units();
        let bytes = |v: u64| units.bytes(v as f64);
        let stats = &app.insights;
        let share = |part: u64, whole: u64| {
            if whole == 0 {
                t.unknown_value.to_owned()
            } else {
                format!("{} · {}", units.share(part as f64 / whole as f64), bytes(part))
            }
        };
        let query = app.query().trim();
        let filters = &app.settings.saved_filters;
        let can_save = !query.is_empty()
            && app.exact_filter().is_none()
            && !filters.iter().any(|saved| saved == query)
            && filters.len() < 12;
        if can_save {
            self.filters(app, true);
        }
        let (physical, via_vpn, observed) = match app.language {
            Language::English => ("Physical interfaces", "Of which via VPN", "Observed bytes"),
            Language::Turkish => ("Fiziksel arayüzler", "VPN üzerinden", "Gözlenen veri"),
            _ => (t.net_interface, t.vpn, t.coverage),
        };
        self.open_card(t.session_total);
        self.detail(physical, &bytes(stats.physical));
        self.detail(t.apps, &bytes(stats.named));
        let vpn = if stats.vpn > 0 { bytes(stats.vpn) } else { t.unknown_value.to_owned() };
        self.detail(&format!("↳ {via_vpn}"), &vpn);
        self.close_card();

        self.open_card(t.coverage);
        self.detail(t.apps, &share(stats.named, stats.seen));
        if stats.seen > 0 {
            self.proportion(stats.named as f64 / stats.seen as f64, false);
        }
        self.detail(t.address, &share(stats.addressed, stats.named));
        if stats.named > 0 {
            self.proportion(stats.addressed as f64 / stats.named as f64, false);
        }
        self.detail(t.unknown_address, &bytes(stats.named.saturating_sub(stats.addressed)));
        self.row(&format!("{observed} · {}", bytes(stats.seen)), Some(t.coverage_help), 0.);
        self.close_card();

        let selected = app.selected.as_ref().map(Choice::name).filter(|n| *n != UNATTRIBUTED);
        let program = selected.and_then(|name| Choice::from(name).find(&app.live));
        if selected.is_some() && program.is_none() {
            self.open_card(t.app);
            self.row(t.last_record, None, 0.);
            self.close_card();
            return;
        }
        let series = program.as_ref().map_or(&app.live.overall, |(_, a)| &a.series);
        self.open_card(selected.unwrap_or(t.traffic));
        if let Some(overall) = app.live.overall.upload_windows() {
            let (recent, prior) = if program.is_some() { series.observed_uploads() } else { overall };
            self.detail(t.last_five, &format!("↑ {}", units.bytes(recent)));
            self.detail(t.previous_five, &format!("↑ {}", units.bytes(prior)));
            if prior > 0. || recent > 0. {
                self.detail(t.upload, &upload_change(units, recent, prior));
            }
        } else {
            let rate = series.rate_during(0., 300.);
            self.detail(
                t.last_five,
                &format!("↓ {}   ↑ {}", units.bytes(rate.rx * 300.), units.bytes(rate.tx * 300.)),
            );
            self.detail(t.previous_five, t.measuring);
        }
        if let Some(spike) = &stats.spike
            && selected.is_none()
        {
            self.row(spike, None, 0.);
        }
        if let Some(name) = selected {
            let now = (app.host.now)();
            if let Some(traffic) = stats.background.get(name) {
                self.detail(t.in_background, &format!("≈ ↓ {} · ↑ {}", bytes(traffic.rx), bytes(traffic.tx)));
            }
            if app.settings.history_days > 0 {
                let summary = app.history.for_app(name, app.settings.history_days, now);
                let mut previous = Vec::new();
                for (day, amount) in &summary.daily {
                    if day == &now.date {
                        self.detail(t.event_today, &bytes(amount.sum()));
                    } else {
                        previous.push(amount.sum() as f64);
                    }
                }
                if !previous.is_empty() {
                    self.detail(
                        t.daily_average,
                        &units.bytes(previous.iter().sum::<f64>() / previous.len() as f64),
                    );
                }
                if let Some([day, prior]) = app.history.compare(Some(name), 1, now) {
                    self.detail(t.history_today, &format!("{} / {}", bytes(day.sum()), bytes(prior.sum())));
                }
            } else {
                self.row(t.history, Some(t.history_help), 0.);
            }
        }
        self.close_card();
        if let Some((_, program)) = &program {
            for (label, group) in [(t.countries, Grouping::Countries), (t.networks, Grouping::Networks)] {
                let rows = Model::app_destinations(program, group, SortBy::Total, true, |d| {
                    destination_name(d, app.language).into()
                });
                self.open_card(label);
                for (d, flow) in rows.into_iter().take(4) {
                    let name = destination_name(&d, app.language);
                    let value = match d {
                        Destination::Network(n) => format!("AS{} · {}", n.number, bytes(flow.total.sum())),
                        _ => bytes(flow.total.sum()),
                    };
                    self.row(name, Some(&value), 0.);
                    self.proportion(
                        flow.total.sum() as f64 / program.series.total.sum().max(1) as f64,
                        false,
                    );
                }
                self.close_card();
            }
            let mut first = BTreeMap::new();
            for (remote, c) in &program.connections {
                if let Some(peer) = remote
                    && let Some(network) = crate::geo::place(peer.address).network
                    && let Some((at, _)) = c.observed
                {
                    first
                        .entry(network.number)
                        .and_modify(|old: &mut i64| *old = (*old).min(at.number()))
                        .or_insert(at.number());
                }
            }
            let mut networks: Vec<_> = first.into_iter().collect();
            networks.sort_by_key(|&(asn, at)| (std::cmp::Reverse(at), asn));
            if !networks.is_empty() {
                self.open_card(t.new_asn);
                for (asn, at) in networks.into_iter().take(3) {
                    let seconds = at.rem_euclid(86400);
                    self.detail(
                        &format!("AS{asn}"),
                        &format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60),
                    );
                }
                self.close_card();
            }
        } else {
            self.open_card(t.top_programs);
            let rates = crate::ui::rows::program_rates(&app.live, |a| a.series.rate_during(0., 300.));
            let total: f64 = rates.iter().map(|(r, ..)| r.tx).sum();
            let mut rates = rates;
            rates.sort_by(|a, b| b.0.tx.total_cmp(&a.0.tx));
            for (rate, name, _) in rates.into_iter().take(3).filter(|(r, ..)| r.tx > 0.) {
                self.row(
                    if name == UNATTRIBUTED { t.unattributed } else { name },
                    Some(&format!("↑ {} · {}", units.share(rate.tx / total), t.last_five)),
                    0.,
                );
                self.proportion(rate.tx / total, true);
            }
            if total == 0. {
                self.row(t.no_traffic, None, 0.);
            }
            self.close_card();
        }
        if !can_save {
            self.filters(app, false);
        }
        self.open_card(t.flow_map);
        self.toggle(
            t.map_buffer,
            Some(t.map_buffer_help),
            app.settings.map_buffer,
            Action::MapBuffer(!app.settings.map_buffer),
        );
        self.toggle(
            t.flow_motion,
            None,
            app.settings.flow_motion,
            Action::FlowMotion(!app.settings.flow_motion),
        );
        self.close_card();
    }

    fn filters(&mut self, app: &App, can_save: bool) {
        let t = app.texts();
        self.open_card(t.saved_filters);
        if can_save {
            self.button(app.query(), None, t.history_save, Action::SaveFilter);
        }
        for (index, query) in app.settings.saved_filters.iter().enumerate() {
            let width = self.canvas.text_width(t.travel_delete, 12.) + 28.;
            let area = self.row("", None, width);
            let x = self.left + super::PADDING;
            let label = self.canvas.elide(query, 12., (area.x - x - 32.).max(10.));
            self.add(
                Rect::new(x, area.y, area.x - x - 8., area.h),
                Shape::Button(label),
                Some(Action::UseFilter(index)),
            );
            self.add(area, Shape::Button(t.travel_delete.to_owned()), Some(Action::ForgetFilter(index)));
        }
        self.row(
            t.search_connections,
            Some("app:Chrome country:US · protocol:udp upload:>1MB · asn:13335 · route:vpn · status:unknown"),
            0.,
        );
        self.close_card();
    }
}
