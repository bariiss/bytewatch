//! The rows of the app list. A program that was started in several ways is one row,
//! which opens to show each of them.

use super::search::{Match, Search};
use crate::model::{self, AppId, AppTraffic, Destination, Model, Rate, Remote, SortBy};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};

/// What a row leads to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Choice {
    /// Everything with this name.
    Program(String),
    /// The program only as far as it was started this way.
    Way(AppId),
}

/// What a row of any list stands for, wherever it is right now.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    App(Choice),
    Connection(Option<Remote>),
    Port(AppId, u16),
    Destination(Destination),
}

/// Row identity is captured from the last frame, before the next measurement
/// can change the ranking. Only the order is held, never the actual counters.
#[derive(Default)]
pub(super) struct Order {
    painted: Vec<Target>,
    ranks: HashMap<Target, usize>,
    hover: Option<(usize, Target)>,
}

impl Order {
    pub fn paint(&mut self, targets: Vec<Target>) {
        self.painted = targets;
    }

    pub fn point(&mut self, index: Option<usize>) {
        if self.hover.as_ref().is_some_and(|(i, _)| Some(*i) == index) {
            return;
        }
        let Some((index, target)) = index.and_then(|i| self.painted.get(i).map(|target| (i, target))) else {
            self.release();
            return;
        };
        if self.ranks.is_empty() {
            self.ranks.extend(self.painted.iter().cloned().enumerate().map(|(i, t)| (t, i)));
        }
        self.hover = Some((index, target.clone()));
    }

    pub fn release(&mut self) {
        self.ranks.clear();
        self.hover = None;
    }

    pub fn arrange<T>(&self, rows: &mut [T], target: impl Fn(&T) -> Target) {
        if !self.ranks.is_empty() {
            rows.sort_by_cached_key(|row| self.ranks.get(&target(row)).copied().unwrap_or(usize::MAX));
        }
    }

    pub fn safe(&self, index: usize, current: Option<&Target>) -> bool {
        // A disappearing row must not hand its click to the next app.
        self.hover.as_ref().is_none_or(|(i, target)| *i != index || Some(target) == current)
    }
}

impl From<&str> for Choice {
    fn from(name: &str) -> Self {
        Self::Program(name.to_owned())
    }
}

impl Choice {
    pub fn name(&self) -> &str {
        match self {
            Self::Program(name) => name,
            Self::Way(id) => &id.name,
        }
    }

    /// What to call it, and its traffic. `None` if there was none.
    pub fn find<'a>(&self, model: &'a Model) -> Option<(AppId, Cow<'a, AppTraffic>)> {
        match self {
            Self::Program(name) => {
                let ways: Vec<_> = model.apps.iter().filter(|(id, _)| id.name == *name).collect();
                match ways[..] {
                    [] => None,
                    [(id, app)] => Some((id.clone(), Cow::Borrowed(app))),
                    _ => Some((name.as_str().into(), together(&ways))),
                }
            }
            Self::Way(id) => model.apps.get(id).map(|app| (id.clone(), Cow::Borrowed(app))),
        }
    }
}

fn together<'a>(ways: &[(&'a AppId, &'a AppTraffic)]) -> Cow<'a, AppTraffic> {
    Cow::Owned(AppTraffic::together(ways.iter().map(|(_, app)| *app)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Alone,
    /// Stands for this many ways to start it. They come next while it is open.
    Above {
        ways: usize,
        open: bool,
    },
    Below,
}

pub struct Row<'a> {
    pub choice: Choice,
    pub app: Cow<'a, AppTraffic>,
    pub found: Match,
    /// What started it.
    pub starters: Option<String>,
    pub place: Place,
}

impl<'a> Row<'a> {
    fn new(id: &AppId, app: &'a AppTraffic, found: Match, choice: Choice) -> Self {
        Self { choice, app: Cow::Borrowed(app), found, starters: id.starters(), place: Place::Alone }
    }

    pub fn name(&self) -> &str {
        self.choice.name()
    }

    /// The app that the maker is looked up for.
    pub fn id(&self) -> AppId {
        match &self.choice {
            Choice::Program(name) => name.as_str().into(),
            Choice::Way(id) => id.clone(),
        }
    }
}

/// The rows that match, in display order. When only some ways to start a program
/// match, they are on their own, so that each row shows the numbers it leads to.
pub fn found_apps<'a>(
    model: &'a Model,
    search: &Search,
    (by, descending): (SortBy, bool),
    open: &BTreeSet<String>,
) -> Vec<Row<'a>> {
    let mut programs: HashMap<&str, Vec<(&AppId, &AppTraffic)>> = HashMap::new();
    for (id, app) in &model.apps {
        programs.entry(&id.name).or_default().push((id, app));
    }
    let sort = |rows: &mut Vec<Row<'_>>| {
        let name = |row: &Row<'_>| (row.name().to_lowercase(), row.starters.clone(), row.name().to_owned());
        model::sort(rows, by, descending, name, |row| row.app.numbers());
    };
    let mut rows = Vec::new();
    let mut ways_below: HashMap<&str, Vec<Row<'_>>> = HashMap::new();
    for (name, mut all) in programs {
        // The nearest starters of the busiest ones say the most.
        all.sort_by(|(a, x), (b, y)| y.series.total.sum().cmp(&x.series.total.sum()).then(a.cmp(b)));
        let found = all.iter().filter_map(|(id, app)| Some((*id, *app, search.app(id, app)?)));
        let mut ways: Vec<_> =
            found.map(|(id, app, found)| Row::new(id, app, found, Choice::Way(id.clone()))).collect();
        if ways.len() < all.len() {
            rows.append(&mut ways);
        } else if let [way] = &mut ways[..] {
            way.choice = name.into();
            rows.append(&mut ways);
        } else {
            let open = open.contains(name);
            let mut nearest: Vec<&str> = Vec::new();
            for starter in all.iter().filter_map(|(id, _)| id.via.first()) {
                if !nearest.contains(&starter.as_str()) {
                    nearest.push(starter);
                }
            }
            rows.push(Row {
                choice: name.into(),
                app: together(&all),
                found: ways[0].found.clone(),
                starters: (!nearest.is_empty()).then(|| nearest.join(", ")),
                place: Place::Above { ways: ways.len(), open },
            });
            if open {
                sort(&mut ways);
                ways.iter_mut().for_each(|way| way.place = Place::Below);
                ways_below.insert(name, ways);
            }
        }
    }
    sort(&mut rows);
    let with_ways = rows.into_iter().flat_map(|row| {
        let ways = ways_below.remove(row.name()).unwrap_or_default();
        [row].into_iter().chain(ways)
    });
    with_ways.collect()
}

pub fn visible_apps<'a>(
    model: &'a Model,
    search: &Search,
    sort: (SortBy, bool),
    open: &BTreeSet<String>,
    settings: &crate::settings::Settings,
) -> Vec<Row<'a>> {
    let mut rows = found_apps(model, search, sort, open);
    if settings.active_only {
        rows.retain(|row| row.app.series.rate.rx + row.app.series.rate.tx > 0.);
    }
    if !settings.pinned.is_empty() {
        rows.sort_by_key(|row| !settings.pinned.contains(row.name()));
    }
    rows
}

/// How many programs the rows are about.
pub fn programs(rows: &[Row<'_>]) -> usize {
    rows.iter().map(Row::name).collect::<BTreeSet<_>>().len()
}

/// Programs with their speed, the busiest first, and where the icon is.
pub fn speeds(model: &Model, rate: impl Fn(&AppTraffic) -> Rate) -> Vec<(f64, &str, &str)> {
    program_rates(model, rate).into_iter().map(|(rate, name, path)| (rate.rx + rate.tx, name, path)).collect()
}

/// Preserve both directions when an app runs under several launchers.
pub fn program_rates(model: &Model, rate: impl Fn(&AppTraffic) -> Rate) -> Vec<(Rate, &str, &str)> {
    let mut speeds: HashMap<&str, (Rate, &str)> = HashMap::new();
    for (id, app) in &model.apps {
        let (speed, path) = speeds.entry(&id.name).or_default();
        *speed += rate(app);
        // The same icon each time, whatever comes first.
        *path = (*path).max(app.path());
    }
    let mut speeds: Vec<_> = speeds.into_iter().map(|(name, (speed, path))| (speed, name, path)).collect();
    speeds.retain(|(speed, ..)| speed.rx + speed.tx >= 1.0);
    speeds.sort_by(|a, b| (b.0.rx + b.0.tx).total_cmp(&(a.0.rx + a.0.tx)).then_with(|| a.1.cmp(b.1)));
    speeds
}
