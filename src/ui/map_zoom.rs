//! The world stays unmirrored, including when the controls run right to left.
use super::{App, Destination, Flow, Grouping, Layout, Link, Rect, Response, Target, geo};
use std::time::{Duration, Instant};

const DOUBLE_CLICK: Duration = Duration::from_millis(300);
const ANIMATION: Duration = Duration::from_millis(200);
const FRAME: Duration = Duration::from_millis(16);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Direction {
    #[default]
    Both,
    Download,
    Upload,
}

impl Direction {
    pub fn bytes(self, flow: Flow) -> u64 {
        match self {
            Self::Both => flow.total.sum(),
            Self::Download => flow.total.rx,
            Self::Upload => flow.total.tx,
        }
    }

    pub fn active(self, flow: Flow) -> bool {
        match self {
            Self::Both => flow.rate.rx + flow.rate.tx >= 1.,
            Self::Download => flow.rate.rx >= 1.,
            Self::Upload => flow.rate.tx >= 1.,
        }
    }
}

type Point = (f32, f32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Out,
    Reset,
    In,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Zoom {
    pub factor: f32,
    // Fraction of the world at the center of the plot, independent of window size.
    center: Point,
}

impl Default for Zoom {
    fn default() -> Self {
        Self { factor: 1., center: (0.5, 0.5) }
    }
}

impl Zoom {
    pub const MAX: f32 = 8.;

    pub fn bounds(self, layout: Layout) -> Rect {
        let base = layout.map();
        if self.factor == 1. {
            return base;
        }
        let (w, h) = (base.w * self.factor, base.h * self.factor);
        Rect::new(base.x + base.w / 2. - w * self.center.0, base.y + base.h / 2. - h * self.center.1, w, h)
    }

    fn constrain(&mut self) {
        // Keep at least the original map rectangle covered at every scale.
        let edge = 0.5 / self.factor;
        self.center.0 = self.center.0.clamp(edge, 1. - edge);
        self.center.1 = self.center.1.clamp(edge, 1. - edge);
    }

    pub(super) fn pan(&mut self, layout: Layout, delta: Point) {
        let map = self.bounds(layout);
        self.center.0 -= delta.0 / map.w.max(1.);
        self.center.1 -= delta.1 / map.h.max(1.);
        self.constrain();
    }

    pub(super) fn step(&mut self, layout: Layout, action: Action) {
        if action == Action::Reset {
            *self = Self::default();
            return;
        }
        let area = layout.map();
        let anchor = (area.x + area.w / 2., area.y + area.h / 2.);
        self.scale(layout, anchor, if action == Action::In { 2. } else { 0.5 });
    }

    pub(super) fn scale(&mut self, layout: Layout, anchor: Point, ratio: f32) {
        let factor = (self.factor * ratio).clamp(1., Self::MAX);
        if !factor.is_finite() || factor == self.factor {
            return;
        }
        let base = layout.map();
        let change = 1. / self.factor - 1. / factor;
        self.center.0 += ((anchor.0 - base.x) / base.w.max(1.) - 0.5) * change;
        self.center.1 += ((anchor.1 - base.y) / base.h.max(1.) - 0.5) * change;
        self.factor = factor;
        self.constrain();
    }
}

#[derive(Clone, Copy)]
pub(super) struct MapView {
    pub layer: Option<super::stream::Layer>,
    pub zoom: Zoom,
    pub direction: Direction,
    pub sum: u64,
}

struct Motion {
    from: Zoom,
    to: Zoom,
    start: Instant,
}

struct Click {
    point: Point,
    destination: Destination,
    deadline: Instant,
}

#[derive(Default)]
pub(super) struct Navigation {
    pub direction: Direction,
    motion: Option<Motion>,
    click: Option<Click>,
}

impl Navigation {
    pub fn cancel_click(&mut self) {
        self.click = None;
    }
}

pub(super) struct Drag {
    double: bool,
    last: Point,
    moved: bool,
    destination: Option<Destination>,
}

impl App {
    pub(super) fn map_point(&self, (x, y): Point) -> Point {
        (if self.is_rtl() { self.size.0 - x } else { x }, y)
    }

    fn map_visible(&self) -> bool {
        self.country_map
            && self.grouping() == Some(Grouping::Countries)
            && self.page.is_none()
            && !self.about
            && !self.is_small()
            && self.menu.is_none()
    }

    pub(super) fn on_map(&self, at: Point) -> bool {
        self.map_visible() && self.layout().plot.contains(at)
    }

    pub(super) fn map_has_destination(&self, destination: Destination) -> bool {
        self.map_rows()
            .into_iter()
            .any(|(found, flow)| found == destination && self.navigation.direction.bytes(flow) > 0)
    }

    pub(super) fn map_shortcut(&mut self, key: char) -> bool {
        if self.searching || !self.map_visible() {
            return false;
        }
        let action = match key {
            '+' | '=' => Action::In,
            '-' | '−' => Action::Out,
            '0' => Action::Reset,
            _ => return false,
        };
        self.map_action(action);
        true
    }

    fn animate_map(&mut self, mut to: Zoom) {
        to.constrain();
        self.navigation.motion =
            (self.map_zoom != to).then(|| Motion { from: self.map_zoom, to, start: Instant::now() });
    }

    pub(super) fn map_action(&mut self, action: Action) {
        // Repeated keys accumulate against the target, starting at the last painted frame.
        let mut to = self.navigation.motion.as_ref().map_or(self.map_zoom, |motion| motion.to);
        match action {
            Action::In => to.factor = (to.factor * 2.).min(Zoom::MAX),
            Action::Out => to.factor = (to.factor / 2.).max(1.),
            Action::Reset => to = Zoom::default(),
        }
        self.animate_map(to);
    }

    pub(super) fn map_moving(&self) -> bool {
        self.navigation.motion.is_some()
    }

    /// Native windows request one more paint only while the map needs it.
    pub(crate) fn map_delay(&self) -> Option<Duration> {
        if self.stream_visible()
            && self.stream.as_ref().is_some_and(|s| {
                matches!(s.extra, super::IpCheck::Waiting(_))
                    || s.trace.as_ref().is_some_and(|t| t.state == crate::platform::trace::State::Running)
            })
        {
            return Some(Duration::from_millis(180));
        }
        if self.navigation.motion.is_some() {
            Some(FRAME)
        } else {
            self.navigation
                .click
                .as_ref()
                .map(|click| click.deadline.saturating_duration_since(Instant::now()))
        }
    }

    pub(super) fn advance_map(&mut self, now: Instant) {
        if self.navigation.motion.is_none() && self.navigation.click.is_none() {
            return;
        }
        if !self.map_visible() {
            self.navigation.motion = None;
            self.navigation.cancel_click();
            return;
        }
        if let Some(Motion { from, to, start }) = &self.navigation.motion {
            let t = now.saturating_duration_since(*start).as_secs_f32() / ANIMATION.as_secs_f32();
            if t >= 1. {
                self.map_zoom = *to;
                self.navigation.motion = None;
            } else {
                let eased = t * t * (3. - 2. * t);
                let mix = |a: f32, b: f32| a + eased * (b - a);
                self.map_zoom.factor = mix(from.factor, to.factor);
                self.map_zoom.center = (mix(from.center.0, to.center.0), mix(from.center.1, to.center.1));
                self.map_zoom.constrain();
            }
        }
        if self.navigation.click.as_ref().is_some_and(|click| now >= click.deadline)
            && let Some(click) = self.navigation.click.take()
            && !self.settings.privacy
            && self.map_has_destination(click.destination)
        {
            self.open(Target::Destination(click.destination));
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn magnify_map(&mut self, x: f32, y: f32, ratio: f32) -> bool {
        self.transition.dirty = true;
        if self.map_drag.is_some() {
            return false;
        }
        if self.stream_visible() {
            return !self.sharing && self.stream_zoom(self.locate(x, y), ratio);
        }
        self.zoom_map(self.locate(x, y), ratio)
    }

    pub(super) fn zoom_map(&mut self, at: Point, ratio: f32) -> bool {
        if !self.on_map(at) {
            return false;
        }
        self.navigation.cancel_click();
        self.navigation.motion = None;
        self.map_zoom.scale(self.layout(), self.map_point(at), ratio);
        self.pointer = Some(at);
        true
    }

    pub(super) fn start_map_drag(&mut self, at: Point, link: Option<&Link>) -> bool {
        if !self.on_map(at) {
            return false;
        }
        let destination = match link {
            Some(Link::Destination(d)) => Some(*d),
            Some(_) => return false,
            None => self.country_at_map(at),
        };
        if self.map_zoom.factor <= 1. && destination.is_none() {
            return false;
        }
        // Stop exactly where the user pressed, so hit-testing and dragging agree.
        self.navigation.motion = None;
        self.searching = false;
        let last = self.map_point(at);
        let double = self.navigation.click.take().is_some_and(|click| {
            Some(click.destination) == destination
                && Instant::now() <= click.deadline
                && (click.point.0 - last.0).hypot(click.point.1 - last.1) <= 5.
        });
        self.map_drag = Some(Drag { last, moved: false, destination, double });
        true
    }

    pub(super) fn pan_map(&mut self, at: Point) {
        let point = self.map_point(at);
        let layout = self.layout();
        let Some(drag) = &mut self.map_drag else { return };
        let (dx, dy) = (point.0 - drag.last.0, point.1 - drag.last.1);
        if !drag.moved && dx.hypot(dy) < 4. {
            return;
        }
        drag.moved = true;
        drag.last = point;
        self.map_zoom.pan(layout, (dx, dy));
    }

    pub(super) fn finish_map_drag(&mut self, x: f32) -> Option<Response> {
        let drag = self.map_drag.take()?;
        if !drag.moved
            && (x - drag.last.0).abs() < 4.
            && self.on_map(self.map_point(drag.last))
            && !self.settings.privacy
            && let Some(destination) = drag.destination
        {
            if drag.double {
                if let Destination::Country(country) = destination
                    && let Some(center) = geo::world().centroid(country)
                {
                    self.animate_map(Zoom { center, factor: (self.map_zoom.factor * 2.).min(Zoom::MAX) });
                }
            } else {
                self.navigation.click =
                    Some(Click { point: drag.last, destination, deadline: Instant::now() + DOUBLE_CLICK });
            }
        }
        Some(Response::Redraw)
    }
}
