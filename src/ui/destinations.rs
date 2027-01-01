//! A program map is a temporary view of its own retained connections.
use super::{
    App, AppTraffic, Destination, Flows, Group, Grouping, Language, Model, Search, SortBy, Target, View,
    destination_name, destination_query, found_destinations, map_zoom,
};

#[derive(Clone)]
pub(super) struct SavedConnections {
    query: String,
    exact: Option<(Grouping, Destination)>,
    sort: (SortBy, bool),
    scroll: f32,
    cursor: Option<Target>,
    global_map: bool,
    global_zoom: map_zoom::Zoom,
    global_direction: map_zoom::Direction,
}

pub(super) fn for_app(
    app: &AppTraffic,
    search: &Search,
    language: Language,
    (by, descending): (SortBy, bool),
) -> (Flows, Flows) {
    let all = Model::app_destinations(app, Grouping::Countries, by, descending, |d| {
        destination_name(d, language).to_owned()
    });
    let rows = all.iter().filter(|(d, _)| search.destination(d)).copied().collect();
    (rows, all)
}

impl App {
    pub(super) fn can_switch_map(&self) -> bool {
        self.view == View::Traffic && (self.selected.is_some() || self.group == Group::Countries)
    }

    pub(super) fn switch_map(&mut self, map: bool) {
        if !self.can_switch_map() {
            return;
        }
        if self.selected.is_none() {
            self.country_map = map;
        } else if !map {
            self.restore_connections();
        } else if self.last_step() == Some(&super::Step::AppCountry) {
            self.previous();
        } else if self.app_map.is_none() {
            self.app_map = Some(SavedConnections {
                query: std::mem::take(&mut self.connection_query),
                exact: self.exact_connections.take(),
                sort: (self.sort, self.descending),
                scroll: self.scroll,
                cursor: self.cursor.take(),
                global_map: self.country_map,
                global_zoom: std::mem::take(&mut self.map_zoom),
                global_direction: self.navigation.direction,
            });
            self.navigation = map_zoom::Navigation::default();
            self.country_map = true;
            self.searching = false;
            (self.sort, self.descending) = (SortBy::Total, true);
            self.start_list();
        }
        self.map_drag = None;
        self.links.clear();
    }

    pub(super) fn restore_connections(&mut self) {
        let Some(saved) = self.app_map.take() else { return };
        self.country_map = saved.global_map;
        self.map_zoom = saved.global_zoom;
        self.navigation = map_zoom::Navigation::default();
        self.navigation.direction = saved.global_direction;
        self.row_order = super::rows::Order::default();
        self.map_drag = None;
        self.links.clear();
        self.connection_query =
            saved.exact.map_or(saved.query, |(_, d)| destination_query(&d, self.language));
        self.exact_connections = saved.exact;
        (self.sort, self.descending) = saved.sort;
        (self.scroll, self.cursor) = (saved.scroll, saved.cursor);
        self.searching = false;
    }

    pub(super) fn map_rows(&self) -> Flows {
        let sort = (self.sort, self.descending);
        if self.app_map.is_some() {
            let Some((_, app)) = self.selected.as_ref().and_then(|choice| choice.find(self.model())) else {
                return Vec::new();
            };
            return for_app(&app, &self.search(), self.language, sort).0;
        }
        found_destinations(self.model(), &self.search(), Grouping::Countries, self.language, sort).0
    }
}
