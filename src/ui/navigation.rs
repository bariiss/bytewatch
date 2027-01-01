//! Keep presentation state in memory. A return never replays a click, a drag,
//! network activity or a snapshot of traffic counters.
use super::{
    App, Choice, Destination, Group, Grouping, HashMap, SortBy, Target, View, destination_query,
    destinations::SavedConnections, map_zoom,
};

struct Position {
    view: View,
    group: Group,
    selected: Option<Choice>,
    sort: (SortBy, bool),
    scroll: f32,
    cursor: Option<Target>,
    apps: String,
    connections: String,
    exact_apps: Option<(Grouping, Destination)>,
    exact_connections: Option<(Grouping, Destination)>,
    country_map: bool,
    app_map: Option<SavedConnections>,
    zoom: map_zoom::Zoom,
    direction: map_zoom::Direction,
    resume_map: Option<(map_zoom::Zoom, map_zoom::Direction)>,
    events: Option<Box<super::OpenPage>>,
}

// Each step can occur at most once in a tab, even if the user repeatedly
// alternates between an app map and its filtered connections.
#[derive(PartialEq)]
pub(super) enum Step {
    Destination,
    App,
    AppCountry,
    Shortcut,
}

type Trail = Vec<(Step, Position)>;

#[derive(Default)]
pub(super) struct History {
    tabs: HashMap<View, (Position, Trail)>,
    groups: HashMap<Group, Position>,
    trail: Trail,
}

impl History {
    pub(super) fn forget_private(&mut self) {
        let positions = self
            .tabs
            .values_mut()
            .flat_map(|(p, trail)| std::iter::once(p).chain(trail.iter_mut().map(|(_, p)| p)));
        for p in positions.chain(self.groups.values_mut()).chain(self.trail.iter_mut().map(|(_, p)| p)) {
            p.resume_map = None;
            p.events = None;
        }
    }
}

impl Position {
    fn new(view: View, group: Group) -> Self {
        Self {
            view,
            group,
            selected: None,
            sort: (view.first_sort(), true),
            scroll: 0.,
            cursor: None,
            apps: String::new(),
            connections: String::new(),
            exact_apps: None,
            exact_connections: None,
            country_map: false,
            app_map: None,
            zoom: Default::default(),
            direction: Default::default(),
            resume_map: None,
            events: None,
        }
    }
}

impl App {
    fn position(&self) -> Position {
        Position {
            view: self.view,
            group: self.group,
            selected: self.selected.clone(),
            sort: (self.sort, self.descending),
            scroll: self.scroll,
            cursor: self.cursor.clone(),
            apps: self.app_query.clone(),
            connections: self.connection_query.clone(),
            exact_apps: self.exact_apps,
            exact_connections: self.exact_connections,
            country_map: self.country_map,
            app_map: self.app_map.clone(),
            zoom: self.map_zoom,
            direction: self.navigation.direction,
            resume_map: self.resume_map,
            events: None,
        }
    }

    pub(super) fn reset_interaction(&mut self) {
        self.links.clear();
        self.map_drag = None;
        self.pointer = None;
        self.menu = None;
        self.searching = false;
        self.typed_limit = None;
        self.row_order = Default::default();
        let direction = self.navigation.direction;
        self.navigation = Default::default();
        self.navigation.direction = direction;
    }

    fn restore_position(&mut self, p: Position) {
        self.reset_interaction();
        self.view = p.view;
        self.group = p.group;
        self.selected = p.selected;
        (self.sort, self.descending) = p.sort;
        (self.scroll, self.cursor) = (p.scroll, p.cursor);
        self.exact_apps = p.exact_apps;
        self.exact_connections = p.exact_connections;
        let translated = |(_, d)| destination_query(&d, self.language);
        self.app_query = p.exact_apps.map_or(p.apps, translated);
        self.connection_query = p.exact_connections.map_or(p.connections, translated);
        self.country_map = p.country_map;
        self.app_map = p.app_map;
        self.map_zoom = p.zoom;
        self.navigation.direction = p.direction;
        self.resume_map = p.resume_map;
        if let Some(events) = p.events {
            self.page = Some(*events);
        }
    }

    pub(super) fn show(&mut self, view: View) {
        self.about = false;
        if self.view == view {
            return;
        }
        self.leave_range();
        // A port or alert can temporarily show an app from a different tab.
        // Do not overwrite that tab's own saved position on the way out.
        if let Some(index) =
            self.browsing.trail.iter().position(|(step, p)| *step == Step::Shortcut && p.view != self.view)
        {
            self.browsing.trail.truncate(index + 1);
            self.previous();
            self.page = None;
            if self.view == view {
                return;
            }
        }
        let current = self.position();
        self.browsing.tabs.insert(self.view, (current, std::mem::take(&mut self.browsing.trail)));
        let (next, trail) =
            self.browsing.tabs.remove(&view).unwrap_or_else(|| (Position::new(view, Group::Apps), vec![]));
        self.browsing.trail = trail;
        self.restore_position(next);
    }

    /// Each grouping has its own search, scroll position and ordering.
    pub fn group(&mut self, group: Group) {
        if self.view != View::Traffic {
            self.show(View::Traffic);
        }
        if self.group == group && self.selected.is_none() && self.browsing.trail.is_empty() {
            return;
        }
        self.leave_range();
        let root = std::mem::take(&mut self.browsing.trail)
            .into_iter()
            .next()
            .map_or_else(|| self.position(), |(_, p)| p);
        if root.view == View::Traffic {
            self.browsing.groups.insert(root.group, root);
        }
        let next = self.browsing.groups.remove(&group).unwrap_or_else(|| Position::new(self.view, group));
        self.restore_position(next);
    }

    pub(super) fn remember(&mut self, step: Step) {
        if let Some(index) = self.browsing.trail.iter().position(|(kind, _)| *kind == step) {
            self.browsing.trail.truncate(index + 1);
        } else {
            self.browsing.trail.push((step, self.position()));
        }
        self.reset_interaction();
    }

    pub(super) fn last_step(&self) -> Option<&Step> {
        self.browsing.trail.last().map(|(kind, _)| kind)
    }

    pub(super) fn previous(&mut self) {
        if let Some((_, parent)) = self.browsing.trail.pop() {
            self.restore_position(parent);
        }
    }

    pub(super) fn back(&mut self) {
        if self.app_map.is_some() {
            self.switch_map(false);
        } else if self.last_step() == Some(&Step::App) {
            self.select(None);
        } else if self.last_step().is_some() {
            self.previous();
        } else if self.selected.is_some() {
            self.select(None);
        } else {
            self.cursor = None;
        }
    }

    pub(super) fn open_shortcut(&mut self, choice: Choice) {
        self.leave_range();
        self.suspend_map();
        self.remember(Step::Shortcut);
        if self.page.as_ref().is_some_and(|open| open.report == Some(super::Action::Events))
            && let Some((_, parent)) = self.browsing.trail.last_mut()
        {
            parent.events = self.page.take().map(Box::new);
        }
        let mut detail = Position::new(View::Traffic, Group::Apps);
        detail.selected = Some(choice);
        self.restore_position(detail);
    }

    pub(super) fn back_label(&self) -> std::borrow::Cow<'static, str> {
        let t = self.texts();
        if self.saved_range.is_some() {
            return t.back_to_selection.into();
        }
        let label = if self.app_map.is_some() {
            t.chart
        } else if let Some((step, p)) = self.browsing.trail.last() {
            match step {
                Step::App => return t.back_to_apps.into(),
                _ if p.events.is_some() => t.events,
                _ if p.resume_map.is_some() => t.flow_map,
                _ if p.view != View::Traffic => p.view.name(t),
                _ if p.app_map.is_some() || (p.group == Group::Countries && p.country_map) => t.map,
                _ if p.selected.is_some() => t.show_connections,
                _ if p.group == Group::Countries => t.countries,
                _ if p.group == Group::Networks => t.networks,
                _ => return t.back_to_apps.into(),
            }
        } else {
            return t.back_to_apps.into();
        };
        let arrow = if self.is_rtl() { "›" } else { "‹" };
        format!("{arrow}  {label}").into()
    }
}
