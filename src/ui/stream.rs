//! In-memory measurements for the dedicated traffic map. Never persisted,
//! exported or populated from a remote host.
use super::{
    App, Choice, Destination, Event, Flow, Grouping, IpCheck, Key, Layout, Link, Moment, Rect, Response,
    map_zoom::{self, Direction, Zoom},
};
use crate::geo::{self, Country};
use crate::model::{Protocol, Reading, Remote, Route, Traffic};
use crate::platform::trace::{self, Trace};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::net::IpAddr;
use std::time::{Duration, Instant};

const LIMIT: usize = 400;
pub(super) const LINE: f32 = 46.;
const TIMELINE: f32 = 32.;
const ROUTE_LIMIT: usize = 16;

#[derive(Clone, Copy)]
pub(super) struct Layer {
    pub enabled: bool,
    pub exit: Option<Country>,
    pub pin: Option<(f32, f32)>,
    pub expanded: bool,
    pub pulse: Option<f32>,
}

impl Layer {
    pub fn origin(self) -> Option<(f32, f32)> {
        self.pin.or_else(|| self.exit.and_then(|c| geo::world().centroid(c)))
    }
}

/// Collapse consecutive replies inside one network. Keep gaps where the
/// router did not answer or the local address database has no ASN.
pub(super) fn asn_path(hops: &[trace::Hop]) -> String {
    let mut path: Vec<_> =
        hops.iter().map(|h| h.address.and_then(|ip| geo::place(ip).network).map(|n| n.number)).collect();
    path.dedup();
    path.into_iter()
        .map(|n| n.map_or_else(|| "…".to_owned(), |n| format!("AS{n}")))
        .collect::<Vec<_>>()
        .join(" → ")
}

/// Compare replies at the same TTL only. Neither a timeout nor a different
/// round-trip time is evidence that an address changed.
pub(super) fn changed_reply(previous: &[trace::Hop], current: &trace::Hop) -> Option<IpAddr> {
    let ip = current.address?;
    let old = previous.iter().find(|h| h.number == current.number)?.address?;
    (old.to_canonical() != ip.to_canonical()).then_some(old)
}

enum MapClick {
    Filter(Country),
    Pin((f32, f32)),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Control {
    Pick,
    Unpin,
    Fiber,
    Expand(String),
    Inspect(String, IpAddr),
    Probe,
    Back,
    Done,
    Pause,
    Cycle,
    Focus,
    #[cfg(target_os = "macos")]
    FullScreen,
    Step(bool),
    Seek,
    Clear,
    Search,
    Erase,
    Unfilter,
    Locate,
    Confirm,
    Cancel,
}

#[derive(Clone)]
pub(super) struct Entry {
    pub at: Moment,
    current_sample: bool,
    pub app: String,
    via: Vec<String>,
    pub path: String,
    pub remote: Option<Remote>,
    pub destination: Destination,
    pub route: Option<Route>,
    pub traffic: Traffic,
    pub udp_without_peer: Traffic,
    pub seconds: f64,
}

impl Entry {
    pub(super) fn ip(&self) -> Option<IpAddr> {
        self.remote.map(|r| r.address.to_canonical())
    }
}

pub(super) enum LogRow<'a> {
    Sample(&'a Entry),
    Network { destination: Destination, traffic: Traffic },
    App { entry: &'a Entry, traffic: Traffic, ips: usize, expanded: bool },
    Peer(Peer<'a>),
}

pub(super) struct Peer<'a> {
    pub latest: &'a Entry,
    pub first: Moment,
    pub ip: IpAddr,
    pub traffic: Traffic,
    pub ports: BTreeSet<(Protocol, u16)>,
}

impl Peer<'_> {
    pub fn services(&self) -> String {
        self.ports
            .iter()
            .map(|(proto, port)| if *port == 0 { proto.to_string() } else { format!("{port} {proto}") })
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

pub(super) fn peers<'a>(entries: &[&'a Entry], name: &str) -> Vec<Peer<'a>> {
    let mut peers = HashMap::new();
    for &e in entries.iter().filter(|e| e.app == name) {
        let Some(remote) = e.remote else { continue };
        let ip = remote.address.to_canonical();
        let peer = peers.entry(ip).or_insert_with(|| Peer {
            latest: e,
            first: e.at,
            ip,
            traffic: Traffic::default(),
            ports: BTreeSet::new(),
        });
        peer.traffic += e.traffic;
        peer.first = e.at;
        peer.ports.insert((remote.protocol, remote.port));
    }
    peers.into_values().collect()
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum LogMode {
    #[default]
    Samples,
    Apps,
    Networks,
}

#[derive(Default)]
pub(super) struct Stream {
    pub focus: bool,
    pub grouping: LogMode,
    pub archive: Option<Box<super::OpenPage>>,
    pub minute: Option<u32>,
    pub playing: bool,
    pub active_motion: bool,
    frame: Option<Instant>,
    pub motion_ok: bool,
    limited_until: Option<i64>,
    pub trace: Option<Trace>,
    routes: VecDeque<(IpAddr, Vec<trace::Hop>)>,
    seeking: bool,
    pub expanded: Option<String>,
    pub inspected_app: String,
    pub fiber: bool,
    pub extra: IpCheck<Vec<geo::fiber::Edge>>,
    pub records: VecDeque<Entry>,
    last: Option<Moment>,
    pub scope: Option<Choice>,
    pub country: Option<Country>,
    pub direction: Direction,
    pub zoom: Zoom,
    pub paused: bool,
    pub limited: bool,
    pub query: String,
    pub editing: bool,
    pub confirm: bool,
    pub picking: bool,
    from_overview: bool,
    saved_zoom: Option<Zoom>,
    unfiltered_scroll: f32,
    group_scroll: f32,
    pub scroll: f32,
    drag: Option<((f32, f32), Option<MapClick>)>,
}

pub(super) fn plot(layout: Layout, picking: bool) -> Rect {
    if picking {
        let top = layout.title_bar().bottom() + 32.;
        return Rect::new(0., top, layout.width, (layout.footer.y - top).max(1.));
    }
    Rect::new(
        0.,
        layout.title_bar().bottom(),
        layout.width,
        (layout.footer.bottom() * 0.46)
            .clamp(156., 530.)
            .min((layout.width - 202.).max(200.) / geo::MAP_ASPECT + 12.),
    )
}

impl Stream {
    pub fn area(&self, layout: Layout) -> Rect {
        let mut rect = plot(layout, self.picking);
        if self.focus && !self.picking && self.trace.is_none() {
            rect.h = (layout.footer.y - rect.y - self.controls_height()).max(1.);
        }
        rect
    }

    pub fn grouped(&self) -> bool {
        self.country.is_some() || self.grouping != LogMode::Samples
    }

    pub fn controls_height(&self) -> f32 {
        44. + if self.minute.is_some() { TIMELINE } else { 0. }
    }

    pub fn timeline(layout: Layout) -> Rect {
        Rect::new(80., layout.plot.bottom() + 44., layout.width - 100., TIMELINE - 4.)
    }

    pub fn minute_slots(&self) -> [bool; 60] {
        let mut slots = [false; 60];
        for e in &self.records {
            slots[(e.at.seconds / 60 % 60) as usize] = true;
        }
        slots
    }

    fn seek(&mut self, layout: Layout, x: f32) {
        let track = Self::timeline(layout);
        let slot = ((x - track.x) * 60. / track.w).clamp(0., 59.) as u32;
        self.seek_minute(slot);
        self.seeking = true;
    }

    pub(super) fn seek_minute(&mut self, minute: u32) {
        let Some(current) = self.minute.filter(|_| minute < 60) else { return };
        self.playing = false;
        self.frame = None;
        self.show_minute(current / 3600 * 3600 + minute * 60);
    }

    fn show_minute(&mut self, seconds: u32) {
        self.minute = Some(seconds);
        self.scroll = 0.;
        self.expanded = None;
    }

    pub fn step_minute(&mut self, forward: bool) {
        let Some(current) = self.minute else { return };
        let times = self.records.iter().map(|e| e.at.seconds);
        let next =
            if forward { times.filter(|v| *v > current).min() } else { times.filter(|v| *v < current).max() };
        if let Some(seconds) = next.or_else(|| {
            if forward { self.records.back() } else { self.records.front() }.map(|e| e.at.seconds)
        }) {
            self.show_minute(seconds);
        }
    }

    pub fn animate(&mut self, now: Instant, allowed: bool) {
        self.motion_ok = allowed;
        if self.playing && self.trace.is_none() && !self.confirm && !self.picking {
            let previous = *self.frame.get_or_insert(now);
            if now.saturating_duration_since(previous) >= Duration::from_secs(1) {
                // Advance through real wall-clock minutes. Missing detail must
                // not leave the preceding minute's flows on screen.
                if let (Some(current), Some(newest)) = (self.minute, self.records.front())
                    && current < newest.at.seconds
                {
                    self.show_minute(current + 60);
                } else {
                    self.playing = false;
                }
                self.frame = Some(now);
            }
        } else {
            // Time spent in a modal must not consume the current replay minute.
            self.frame = None;
        }
    }

    pub fn delay(&self) -> Option<Duration> {
        if self.trace.is_some() || self.confirm || self.picking || self.drag.is_some() {
            return None;
        }
        if self.motion_ok && self.active_motion && (!self.paused || self.playing) {
            return Some(Duration::from_millis(125));
        }
        self.playing.then_some(Duration::from_millis(250))
    }

    pub(super) fn pick(&mut self, from_overview: bool) {
        self.picking = true;
        self.from_overview = from_overview;
        self.saved_zoom = Some(self.zoom);
    }

    fn restore_zoom(&mut self) {
        if let Some(zoom) = self.saved_zoom.take() {
            self.zoom = zoom;
        }
    }

    fn filter_country(&mut self, country: Option<Country>) {
        if self.country.is_none() {
            self.unfiltered_scroll = self.scroll;
        }
        self.country = country;
        self.expanded = None;
        self.group_scroll = 0.;
        self.scroll = if country.is_none() { self.unfiltered_scroll } else { 0. };
    }

    // Expand a single application, retaining a stable top row as new samples arrive.
    pub fn rows<'a>(&self, entries: &[&'a Entry]) -> Vec<LogRow<'a>> {
        if self.grouping == LogMode::Networks {
            let mut sums = HashMap::<Destination, Traffic>::new();
            for e in entries {
                *sums.entry(Destination::for_remote(e.remote, Grouping::Networks)).or_default() += e.traffic;
            }
            let mut grouped: Vec<_> = sums.into_iter().collect();
            grouped.sort_by_key(|(d, total)| {
                (
                    std::cmp::Reverse(self.direction.bytes(Flow { total: *total, ..Flow::default() })),
                    match d {
                        Destination::Network(n) => n.number,
                        Destination::LocalNetwork => 1,
                        Destination::NoNetwork => 2,
                        _ => 0,
                    },
                )
            });
            return grouped
                .into_iter()
                .map(|(destination, traffic)| LogRow::Network { destination, traffic })
                .collect();
        }
        if !self.grouped() {
            return entries.iter().copied().map(LogRow::Sample).collect();
        }
        let mut apps = HashMap::new();
        for &entry in entries {
            let group = apps
                .entry(entry.app.as_str())
                .or_insert_with(|| (entry, Traffic::default(), BTreeSet::new()));
            group.1 += entry.traffic;
            if let Some(ip) = entry.ip() {
                group.2.insert(ip);
            }
        }
        let expanded = |e: &Entry| self.expanded.as_ref() == Some(&e.app);
        let rank =
            |traffic| std::cmp::Reverse(self.direction.bytes(Flow { total: traffic, ..Flow::default() }));
        let mut apps = apps.into_values().collect::<Vec<_>>();
        apps.sort_by_key(|(e, t, _)| (!expanded(e), rank(*t), e.app.as_str()));
        let mut rows = Vec::new();
        for (entry, traffic, ips) in apps {
            let expanded = expanded(entry);
            rows.push(LogRow::App { entry, traffic, ips: ips.len(), expanded });
            if expanded {
                let mut targets = peers(entries, &entry.app);
                targets.sort_by_key(|p| (rank(p.traffic), p.ip));
                rows.extend(targets.into_iter().map(LogRow::Peer));
            }
        }
        rows
    }

    pub fn inspecting(&self) -> bool {
        self.trace.as_ref().is_some_and(|t| t.state == trace::State::Ready)
    }

    pub fn previous_hops(&self, target: IpAddr) -> Option<&[trace::Hop]> {
        self.routes.iter().find(|(ip, _)| *ip == target.to_canonical()).map(|(_, hops)| hops.as_slice())
    }

    // Save only on retry or exit, so repeated paints of the same result
    // never replace the comparison. Cancellations and silence are inconclusive.
    fn remember_route(&mut self) {
        if let Some(t) = &self.trace
            && matches!(t.state, trace::State::Reached | trace::State::Incomplete)
            && t.hops.iter().any(|h| h.address.is_some())
        {
            self.routes.retain(|(ip, _)| *ip != t.target);
            self.routes.push_front((t.target, t.hops.clone()));
            self.routes.truncate(ROUTE_LIMIT);
        }
    }

    pub fn map_unit(&self, layout: Layout, point: (f32, f32)) -> Option<(f32, f32)> {
        let map = self.zoom.bounds(layout);
        (layout.plot.contains(point) && map.contains(point))
            .then_some(((point.0 - map.x) / map.w, (point.1 - map.y) / map.h))
    }

    pub fn cables(&self) -> Option<&[geo::fiber::Edge]> {
        self.fiber.then_some(match &self.extra {
            IpCheck::Finished(Some(lines), _) => lines.as_slice(),
            _ => &[],
        })
    }

    fn expire(&mut self, now: Moment) {
        if self.last.is_some_and(|at| now.number() < at.number()) {
            self.records.clear();
            self.last = None;
            self.limited_until = None;
        }
        while self.records.back().is_some_and(|e| now.number() - e.at.number() >= 60) {
            self.records.pop_back();
        }
        if self.limited_until.is_some_and(|until| now.number() >= until || now.number() < until - 60) {
            self.limited_until = None;
        }
        self.limited = self.limited_until.is_some();
    }

    fn seed(&mut self, buffer: &mut Self, now: Moment) {
        buffer.expire(now);
        self.records.extend(
            buffer
                .records
                .iter()
                .filter(|entry| match &self.scope {
                    None => true,
                    Some(Choice::Program(name)) => *name == entry.app,
                    Some(Choice::Way(id)) => id.name == entry.app && id.via == entry.via,
                })
                .cloned(),
        );
        self.last = buffer.last;
        self.limited_until = buffer.limited_until;
        self.limited = buffer.limited;
    }

    fn record(&mut self, now: Moment, reading: &Reading, seconds: f64) {
        self.expire(now);
        // Several readings can share a wall-clock second. Only the latest
        // batch drives activity, even when it contains no matching traffic.
        for e in self.records.iter_mut().take_while(|e| e.current_sample) {
            e.current_sample = false;
        }
        if !seconds.is_finite() || seconds <= 0. {
            return;
        }
        self.last = Some(now);
        let mut incoming = reading
            .apps
            .iter()
            .filter(|u| {
                !u.traffic.is_zero()
                    && match &self.scope {
                        None => true,
                        Some(Choice::Program(name)) => name == &u.owner.app.name,
                        Some(Choice::Way(id)) => id == &u.owner.app,
                    }
            })
            .collect::<Vec<_>>();
        if !reading.complete || self.records.len() + incoming.len() > LIMIT {
            self.limited_until = Some(now.number() + 60);
        }
        self.limited = self.limited_until.is_some();
        if incoming.len() > LIMIT {
            incoming.select_nth_unstable_by_key(LIMIT, |u| std::cmp::Reverse(u.traffic.sum()));
            incoming.truncate(LIMIT);
        }
        incoming.sort_by_key(|u| u.traffic.sum());
        for usage in incoming {
            self.records.push_front(Entry {
                at: now,
                current_sample: true,
                app: usage.owner.app.name.clone(),
                via: usage.owner.app.via.clone(),
                path: usage.owner.path.clone(),
                remote: usage.remote,
                route: usage.route,
                traffic: usage.traffic,
                udp_without_peer: usage.udp_without_peer,
                seconds,
                destination: Destination::for_remote(usage.remote, Grouping::Countries),
            });
        }
        self.records.truncate(LIMIT);
    }

    pub(super) fn filtered(&self, language: super::Language) -> (Vec<&Entry>, Vec<(Destination, Flow)>) {
        let mut rows = Vec::new();
        let mut flows = HashMap::<Destination, Flow>::new();
        let query = self.query.trim().to_lowercase();
        let structured = query.contains(':').then(|| super::Search::new(&query, language));
        for e in &self.records {
            if self.minute.is_some_and(|minute| minute != e.at.seconds)
                || (self.direction == Direction::Download && e.traffic.rx == 0)
                || (self.direction == Direction::Upload && e.traffic.tx == 0)
                || self.country.is_some_and(|c| e.destination != Destination::Country(c))
            {
                continue;
            }
            if let Some(search) = &structured {
                let mut connection = crate::model::Connection::default();
                connection.route = e.route;
                connection.total = e.traffic;
                connection.udp_without_peer = e.udp_without_peer;
                connection.rate.rx = e.traffic.rx as f64 / e.seconds;
                connection.rate.tx = e.traffic.tx as f64 / e.seconds;
                if !search.sample(&e.app, e.remote, &connection) {
                    continue;
                }
            } else if !query.is_empty()
                && !e.app.to_lowercase().contains(&query)
                && !super::destination_name(&e.destination, language).to_lowercase().contains(&query)
                && !e.remote.is_some_and(|peer| peer.to_string().to_lowercase().contains(&query))
                && !e.route.is_some_and(|r| {
                    super::search::route_name(r, language.texts()).to_lowercase().contains(&query)
                })
            {
                continue;
            }
            let flow = flows.entry(e.destination).or_default();
            flow.total += e.traffic;
            if e.current_sample {
                flow.rate.rx += e.traffic.rx as f64 / e.seconds;
                flow.rate.tx += e.traffic.tx as f64 / e.seconds;
            }
            rows.push(e);
        }
        let mut places = flows.into_iter().collect::<Vec<_>>();
        places.sort_by(|(a, x), (b, y)| {
            self.direction
                .bytes(*y)
                .cmp(&self.direction.bytes(*x))
                .then_with(|| super::destination_name(a, language).cmp(super::destination_name(b, language)))
        });
        (rows, places)
    }
}

impl App {
    // A public address describes the observed exit, not the device location.
    // Avoid choosing between conflicting IPv4 and IPv6 observations.
    pub(super) fn stream_layer(&self) -> Option<Layer> {
        if self.settings.privacy || self.is_remote() {
            return None;
        }
        let mut exit = None;
        if !self.ip_is_stale() && !self.ip.iter().any(|v| matches!(v, IpCheck::Waiting(_))) {
            for check in &self.ip {
                if let IpCheck::Finished(Some(info), _) = check
                    && let Some(c) = geo::place(info.public).country
                    && geo::world().centroid(c).is_some()
                {
                    if exit.is_some_and(|old| old != c) {
                        exit = None;
                        break;
                    }
                    exit = Some(c);
                }
            }
        }
        Some(Layer {
            pin: self.map_pin,
            enabled: self.paths || self.stream.is_some(),
            exit,
            expanded: self.stream.is_some(),
            pulse: self
                .stream
                .as_ref()
                .filter(|s| {
                    s.motion_ok && (!s.paused || s.playing) && s.trace.is_none() && !s.confirm && !s.picking
                })
                .map(|_| {
                    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
                    (START.get_or_init(Instant::now).elapsed().as_secs_f32() / 2.5).fract()
                }),
        })
    }

    pub(super) fn stream_visible(&self) -> bool {
        self.stream.is_some() && self.page.is_none() && !self.about && !self.is_small() && !self.sharing
    }

    pub(super) fn cover_map(&mut self) {
        self.links.clear();
        self.map_drag = None;
        self.navigation.cancel_click();
        if let Some(s) = &mut self.stream {
            s.drag = None;
            s.frame = None;
            s.seeking = false;
            s.confirm = false;
            s.editing = false;
            if let Some(trace) = &mut s.trace
                && trace.state == trace::State::Running
            {
                *trace = Trace::new(trace.target);
                s.restore_zoom();
            }
        }
    }

    // Hiding the window drops this view's log and probes. The optional
    // background log has its own lifetime and never contains trace data.
    pub(super) fn suspend_map(&mut self) {
        if let Some(s) = self.stream.take() {
            self.links.clear();
            if s.archive.is_none()
                && !s.from_overview
                && !self.settings.privacy
                && !self.is_remote()
                && !self.sharing
            {
                self.resume_map = Some((s.saved_zoom.unwrap_or(s.zoom), s.direction));
            }
        }
    }

    pub(super) fn resume_map_if_visible(&mut self) {
        if self.page.is_none()
            && !self.about
            && !self.is_small()
            && let Some((zoom, direction)) = self.resume_map.take()
        {
            self.open_stream();
            if let Some(s) = &mut self.stream {
                s.zoom = zoom;
                s.direction = direction;
            }
        }
    }

    pub(super) fn record_stream(&mut self, now: Moment, reading: &Reading, seconds: f64) {
        if self.settings.privacy || self.is_remote() || self.sharing {
            self.stream = None;
            self.map_buffer = None;
            return;
        }
        if self.settings.map_buffer {
            self.map_buffer.get_or_insert_with(Stream::default).record(now, reading, seconds);
        } else {
            self.map_buffer = None;
        }
        if self.stream_visible()
            && let Some(stream) = &mut self.stream
            && !stream.paused
            && stream.trace.is_none()
        {
            stream.record(now, reading, seconds);
        }
    }

    pub(super) fn replay_hour(
        &mut self,
        data: Vec<(Moment, super::travel::Row)>,
        limited: bool,
        scope: Option<String>,
    ) -> Response {
        if self.is_remote() || self.settings.privacy || self.sharing || self.is_small() {
            return Response::Nothing;
        }
        let records: VecDeque<_> = data
            .into_iter()
            .map(|(at, row)| Entry {
                at,
                // Replay filters down to a single batch of minute totals.
                current_sample: true,
                app: row.app.unwrap_or_default(),
                via: Vec::new(),
                path: String::new(),
                remote: row.remote,
                route: row.route,
                destination: Destination::for_remote(row.remote, Grouping::Countries),
                traffic: row.traffic,
                udp_without_peer: Traffic::default(),
                seconds: 60.,
            })
            .collect();
        let Some(last) = records.back().map(|e| e.at) else { return Response::Nothing };
        self.stream = Some(Stream {
            archive: self.page.take().map(Box::new),
            scope: scope.map(Choice::Program),
            minute: Some(last.seconds),
            playing: records.front().is_some_and(|e| e.at != last),
            paused: true,
            records,
            limited,
            ..Stream::default()
        });
        self.links.clear();
        self.pointer = None;
        Response::Redraw
    }

    pub(super) fn open_stream(&mut self) -> Response {
        if self.is_remote() || self.settings.privacy || self.is_small() || self.sharing {
            return Response::Nothing;
        }
        self.resume_map = None;
        let mut stream = Stream {
            scope: self.selected.clone(),
            direction: if self.country_map && self.can_switch_map() {
                self.navigation.direction
            } else {
                Direction::Both
            },
            ..Stream::default()
        };
        if self.settings.map_buffer
            && let Some(buffer) = &mut self.map_buffer
        {
            stream.seed(buffer, (self.host.now)());
        }
        self.stream = Some(stream);
        self.menu = None;
        self.map_drag = None;
        self.navigation.cancel_click();
        self.pointer = None;
        self.links.clear();
        Response::Redraw
    }

    pub(super) fn stream_zoom(&mut self, at: (f32, f32), ratio: f32) -> bool {
        let mut layout = self.layout();
        layout.plot = self.stream.as_ref().map_or_else(|| plot(layout, false), |s| s.area(layout));
        if !layout.plot.contains(at) {
            return false;
        }
        let anchor = self.map_point(at);
        let Some(stream) = &mut self.stream else { return false };
        if stream.confirm || stream.inspecting() {
            return false;
        }
        stream.zoom.scale(layout, anchor, ratio);
        true
    }

    pub(super) fn handle_stream(&mut self, event: Event) -> Response {
        let mut layout = self.layout();
        layout.plot = self.stream.as_ref().map_or_else(|| plot(layout, false), |s| s.area(layout));
        let rtl = self.is_rtl();
        let point = |x, y| if rtl { (layout.width - x, y) } else { (x, y) };
        let Some(s) = &mut self.stream else { return Response::Nothing };
        let mut control = None;
        match event {
            Event::Click(x, y) => {
                let hit = self.links.iter().rev().find(|(r, _)| r.contains((x, y))).map(|(_, l)| l);
                s.editing = false;
                s.drag = None;
                s.seeking = false;
                match hit {
                    Some(Link::StreamButton(Control::Seek)) => {
                        s.seek(layout, x);
                        self.links.clear();
                    }
                    Some(Link::StreamButton(c)) => control = Some(c.clone()),
                    _ if s.inspecting() => control = Some(Control::Back),
                    _ if s.confirm => control = Some(Control::Cancel),
                    Some(Link::MapDirection(direction)) => {
                        s.direction = *direction;
                        s.scroll = 0.;
                    }
                    Some(Link::MapZoom(action)) => s.zoom.step(layout, *action),
                    _ if layout.plot.contains((x, y)) => {
                        let at = point(x, y);
                        let action = if s.picking {
                            s.map_unit(layout, at).map(MapClick::Pin)
                        } else if let Some(Link::Destination(Destination::Country(c))) = hit {
                            Some(MapClick::Filter(*c))
                        } else {
                            None
                        };
                        s.drag = Some((at, action));
                    }
                    None if layout.title_bar().contains((x, y)) => return Response::MoveWindow,
                    _ => {}
                }
            }
            Event::PointerMoved(x, y) => {
                self.pointer = Some((x, y));
                if s.seeking {
                    s.seek(layout, x);
                    self.links.clear();
                    return Response::Redraw;
                }
                let to = point(x, y);
                if let Some((last, _)) = &s.drag {
                    let delta = (to.0 - last.0, to.1 - last.1);
                    if delta.0.hypot(delta.1) > 3. {
                        s.zoom.pan(layout, delta);
                        s.drag = Some((to, None));
                    }
                }
            }
            Event::PointerLeft => {
                self.pointer = None;
                s.drag = None;
                s.seeking = false;
            }
            Event::Release(_) if s.seeking => s.seeking = false,
            Event::Release(_) => match s.drag.take() {
                Some((_, Some(MapClick::Filter(c)))) => {
                    s.filter_country((s.country != Some(c)).then_some(c));
                    self.links.clear();
                }
                Some((_, Some(MapClick::Pin(unit)))) if s.picking => {
                    self.map_pin = Some(unit);
                    self.paths = true;
                    s.picking = false;
                    s.restore_zoom();
                    if s.from_overview {
                        self.stream = None;
                    }
                    self.links.clear();
                }
                _ => {}
            },
            Event::Key(Key::Escape) => {
                control = Some(if s.confirm || s.picking {
                    Control::Cancel
                } else if s.trace.is_some() {
                    Control::Back
                } else if s.editing || !s.query.is_empty() {
                    Control::Erase
                } else if let Some(app) = &s.expanded {
                    Control::Expand(app.clone())
                } else if s.focus {
                    Control::Focus
                } else if s.country.is_some() {
                    Control::Unfilter
                } else {
                    Control::Done
                })
            }
            _ if s.confirm || s.inspecting() => return Response::Nothing,
            Event::Scroll(by) => {
                if let Some(at) = self.pointer.filter(|p| layout.plot.contains(*p)) {
                    self.stream_zoom(at, (-by / 200.).exp());
                } else if !s.picking {
                    if let Some(trace) = &mut s.trace {
                        trace.scroll = (trace.scroll + by).max(0.);
                        return Response::Redraw;
                    }
                    if s.focus {
                        return Response::Nothing;
                    }
                    s.scroll = (s.scroll + by).max(0.);
                    if s.scroll > 0.
                        && s.rows(&s.filtered(self.language).0).len() as f32 * LINE
                            > layout.footer.y - layout.plot.bottom() - s.controls_height()
                    {
                        s.paused = true;
                        s.playing = false;
                    }
                }
            }
            _ if s.picking && !matches!(event, Event::Text('+' | '=' | '-' | '0')) => {
                return Response::Nothing;
            }
            Event::Key(Key::Space) if s.trace.is_none() && !s.editing => control = Some(Control::Pause),
            Event::Key(key @ (Key::Left | Key::Right))
                if s.minute.is_some() && s.trace.is_none() && !s.editing =>
            {
                control = Some(Control::Step((key == Key::Right) != rtl));
            }
            Event::Key(Key::Find) if s.trace.is_none() => control = Some(Control::Search),
            Event::Key(Key::Backspace) if s.trace.is_none() => {
                s.query.pop();
                s.editing = true;
                s.scroll = 0.;
            }
            Event::Key(Key::Enter) => s.editing = false,
            Event::Key(Key::Small) => return self.show_small(true),
            Event::Key(Key::Settings) => return self.show_settings(),
            Event::Text(c) if !s.editing && matches!(c, '+' | '=' | '-' | '0') => s.zoom.step(
                layout,
                match c {
                    '0' => map_zoom::Action::Reset,
                    '-' => map_zoom::Action::Out,
                    _ => map_zoom::Action::In,
                },
            ),
            Event::Text(c)
                if s.trace.is_none() && !c.is_control() && s.query.len() < super::LONGEST_QUERY =>
            {
                s.editing = true;
                s.query.push(c);
                s.scroll = 0.;
            }
            _ => return Response::Nothing,
        }
        if let Some(c) = control {
            let Some(s) = self.stream.as_mut() else { return Response::Nothing };
            match c {
                Control::Pick => {
                    s.pick(false);
                    self.links.clear();
                }
                Control::Unpin => {
                    self.map_pin = None;
                    self.links.clear();
                }
                Control::Fiber => {
                    s.fiber = !s.fiber;
                    if s.fiber
                        && !matches!(s.extra, IpCheck::Waiting(_))
                        && let Some(folder) = self.host.folder.0.clone()
                    {
                        s.extra = IpCheck::start(self.host.now, move || geo::fiber::load(&folder));
                    }
                }
                Control::Expand(name) if s.grouped() => {
                    if s.expanded.is_none() {
                        s.group_scroll = s.scroll;
                    }
                    s.expanded = (s.expanded.as_ref() != Some(&name)).then_some(name);
                    s.scroll = if s.expanded.is_some() { 0. } else { s.group_scroll };
                    self.links.clear();
                }
                Control::Inspect(name, ip)
                    if trace::allowed(ip)
                        && s.filtered(self.language)
                            .0
                            .iter()
                            .any(|r| r.app == name && r.ip() == Some(ip)) =>
                {
                    s.inspected_app = name;
                    s.trace = Some(Trace::new(ip));
                    self.links.clear();
                }
                Control::Probe if s.minute.is_none() => {
                    s.remember_route();
                    if let Some(trace) = &mut s.trace {
                        s.saved_zoom.get_or_insert(s.zoom);
                        trace.start();
                        self.links.clear();
                    }
                }
                Control::Back => {
                    s.remember_route();
                    if let Some(t) = &s.trace
                        && t.state != trace::State::Ready
                    {
                        s.trace = Some(Trace::new(t.target));
                        s.restore_zoom();
                    } else {
                        s.trace = None;
                        s.inspected_app.clear();
                    }
                    self.links.clear();
                }
                Control::Done => {
                    self.page = s.archive.take().map(|page| *page);
                    self.stream = None;
                    self.pointer = None;
                    self.links.clear();
                }
                Control::Cycle => {
                    s.grouping = match s.grouping {
                        LogMode::Samples if s.country.is_none() => LogMode::Apps,
                        LogMode::Samples | LogMode::Apps => LogMode::Networks,
                        LogMode::Networks => LogMode::Samples,
                    };
                    s.expanded = None;
                    s.scroll = 0.;
                    self.links.clear();
                }
                Control::Focus => {
                    s.focus = !s.focus;
                    s.scroll = 0.;
                    self.links.clear();
                }
                #[cfg(target_os = "macos")]
                Control::FullScreen => return Response::FullScreen,
                Control::Step(forward) => {
                    s.playing = false;
                    s.step_minute(forward);
                    self.links.clear();
                }
                Control::Pause if s.minute.is_some() => {
                    s.playing = !s.playing;
                    if s.playing && s.records.front().map(|e| e.at.seconds) <= s.minute {
                        // Restart even after dragging past the final recorded minute.
                        s.step_minute(true);
                    }
                    s.frame = None;
                }
                Control::Pause => {
                    s.paused = !s.paused;
                    if !s.paused {
                        s.scroll = 0.;
                    }
                }
                Control::Clear => {
                    self.map_buffer = None;
                    s.records.clear();
                    s.routes.clear();
                    s.expanded = None;
                    s.country = None;
                    s.scroll = 0.;
                    s.limited = false;
                    s.limited_until = None;
                    s.unfiltered_scroll = 0.;
                    s.group_scroll = 0.;
                    self.links.clear();
                }
                Control::Search => s.editing = true,
                Control::Erase => {
                    s.query.clear();
                    s.editing = false;
                    s.scroll = 0.;
                }
                Control::Unfilter => {
                    s.filter_country(None);
                    self.links.clear();
                }
                Control::Locate if !self.ip.iter().any(|v| matches!(v, IpCheck::Waiting(_))) => {
                    s.confirm = true;
                    self.links.clear();
                }
                Control::Cancel => {
                    if s.picking {
                        s.restore_zoom();
                    }
                    s.picking = false;
                    s.drag = None;
                    s.confirm = false;
                    if s.from_overview {
                        self.stream = None;
                    }
                    self.links.clear();
                }
                Control::Confirm if s.confirm => {
                    s.confirm = false;
                    self.links.clear();
                    if !self.settings.privacy
                        && !self.is_remote()
                        && !self.ip.iter().any(|v| matches!(v, IpCheck::Waiting(_)))
                    {
                        self.paths = true;
                        self.refresh_network();
                        self.lookup_ip();
                    }
                }
                _ => {}
            }
        }
        Response::Redraw
    }
}

#[cfg(test)]
mod tests;
