//! The world stays unmirrored, including when the controls run right to left.
use super::{App, Destination, Grouping, Layout, Link, Rect, Response, Target};

type Point = (f32, f32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Out,
    Reset,
    In,
}

#[derive(Clone, Copy, Debug)]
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

    fn scale(&mut self, layout: Layout, anchor: Point, ratio: f32) {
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

pub(super) struct Drag {
    last: Point,
    moved: bool,
    destination: Option<Destination>,
}

impl App {
    pub(super) fn map_point(&self, (x, y): Point) -> Point {
        (if self.is_rtl() { self.size.0 - x } else { x }, y)
    }

    fn on_map(&self, at: Point) -> bool {
        self.country_map
            && self.grouping() == Some(Grouping::Countries)
            && self.page.is_none()
            && !self.about
            && !self.is_small()
            && self.menu.is_none()
            && self.layout().plot.contains(at)
    }

    pub(super) fn map_action(&mut self, action: Action) {
        let layout = self.layout();
        let plot = layout.plot;
        let center = (plot.x + plot.w / 2., plot.y + plot.h / 2.);
        match action {
            Action::In => self.map_zoom.scale(layout, center, 2.),
            Action::Out => self.map_zoom.scale(layout, center, 0.5),
            Action::Reset => self.map_zoom = Zoom::default(),
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn magnify_map(&mut self, x: f32, y: f32, ratio: f32) -> bool {
        if self.map_drag.is_some() {
            return false;
        }
        self.zoom_map(self.locate(x, y), ratio)
    }

    pub(super) fn zoom_map(&mut self, at: Point, ratio: f32) -> bool {
        if !self.on_map(at) {
            return false;
        }
        self.map_zoom.scale(self.layout(), self.map_point(at), ratio);
        self.pointer = Some(at);
        true
    }

    pub(super) fn start_map_drag(&mut self, at: Point, link: Option<&Link>) -> bool {
        if self.map_zoom.factor <= 1. || !self.on_map(at) {
            return false;
        }
        let destination = match link {
            Some(Link::Destination(d)) => Some(*d),
            Some(_) => return false,
            None => self.country_at_map(at),
        };
        self.map_drag = Some(Drag { last: self.map_point(at), moved: false, destination });
        true
    }

    pub(super) fn pan_map(&mut self, at: Point) {
        let point = self.map_point(at);
        let map = self.map_zoom.bounds(self.layout());
        let Some(drag) = &mut self.map_drag else { return };
        let (dx, dy) = (point.0 - drag.last.0, point.1 - drag.last.1);
        if !drag.moved && dx.hypot(dy) < 4. {
            return;
        }
        drag.moved = true;
        drag.last = point;
        self.map_zoom.center.0 -= dx / map.w.max(1.);
        self.map_zoom.center.1 -= dy / map.h.max(1.);
        self.map_zoom.constrain();
    }

    pub(super) fn finish_map_drag(&mut self, x: f32) -> Option<Response> {
        let drag = self.map_drag.take()?;
        if !drag.moved
            && (x - drag.last.0).abs() < 4.
            && self.on_map(self.map_point(drag.last))
            && !self.settings.privacy
            && let Some(destination) = drag.destination
        {
            return Some(self.open(Target::Destination(destination)));
        }
        Some(Response::Redraw)
    }
}
