//! The world map that shows where traffic goes.
//!
//! It takes the place of the traffic chart in the countries view. Countries
//! that have traffic are filled with the accent color, and a circle at the
//! name of each one shows its share of the traffic. The row under the pointer
//! and the country under the pointer highlight each other.

use super::{Frame, bold};
use crate::geo::{self, Country};
use crate::gfx::{Align, Canvas, Color, Rect};
use crate::model::{Destination, Flow};
use crate::ui::Link;
use crate::ui::layout::{Layout, MARGIN};
use crate::ui::map_zoom::{Direction, MapView};
use crate::ui::search::destination_name;

/// Which row the list should highlight, and which row the strip shows.
pub(super) struct MapResult {
    pub hovered: Option<usize>,
    pub focus: Option<usize>,
}

struct Node {
    row: usize,
    destination: Destination,
    country: Country,
    part: f64,
    active: bool,
    center: (f32, f32),
    radius: f32,
}

struct Legend {
    rect: Rect,
    title: String,
    /// Radius and label of each sample share.
    samples: Vec<(f32, String)>,
}

struct Label {
    node: usize,
    rect: Rect,
    name: String,
    name_w: f32,
    share: String,
}

/// Radius of a circle whose area stands for `part` of the traffic.
fn bubble_radius(part: f64) -> f32 {
    (17.0 * part.clamp(0.0, 1.0).sqrt() as f32).max(2.8)
}

pub(super) fn on_map(map: Rect, (x, y): (f32, f32)) -> (f32, f32) {
    (map.x + x * map.w, map.y + y * map.h)
}

/// Clip long strokes before allocating a coverage bitmap, including at 8× zoom.
/// Keep the widest stroke's end caps outside the visible plot.
pub(super) fn visible_line(plot: Rect, a: (f32, f32), b: (f32, f32)) -> Option<[(f32, f32); 2]> {
    let (mut start, mut end) = (0f32, 1f32);
    for (x, y, low, high) in
        [(a.0, b.0, plot.x - 10., plot.right() + 10.), (a.1, b.1, plot.y - 10., plot.bottom() + 10.)]
    {
        if x.min(y) > high || x.max(y) < low {
            return None;
        }
        if x != y {
            let (left, right) = ((low - x) / (y - x), (high - x) / (y - x));
            start = start.max(left.min(right));
            end = end.min(left.max(right));
        }
    }
    let at = |t| (a.0 + t * (b.0 - a.0), a.1 + t * (b.1 - a.1));
    (start <= end).then(|| [at(start), at(end)])
}

#[test]
fn zoomed_lines_are_bounded_before_rasterization() {
    let plot = Rect::new(0., 0., 128., 64.);
    assert_eq!(visible_line(plot, (-1024., 32.), (1024., 32.)), Some([(-10., 32.), (138., 32.)]));
    assert_eq!(visible_line(plot, (64., 1024.), (64., -1024.)), Some([(64., 74.), (64., -10.)]));
    assert_eq!(visible_line(plot, (-30., 15.), (-30., 4096.)), None);
}

// Clip before rasterizing. At 8× a bitmap of the entire world would use
// 64 times as much memory. Keep the clipping edges outside the visible stroke.
pub(super) fn project_ring(map: Rect, plot: Rect, ring: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut points: Vec<_> = ring.iter().map(|&unit| on_map(map, unit)).collect();
    if map.w <= plot.w
        && map.h <= plot.h
        && map.x >= plot.x
        && map.y >= plot.y
        && map.right() <= plot.right()
        && map.bottom() <= plot.bottom()
    {
        return points;
    }
    for (vertical, edge, lower) in [
        (true, plot.x - 2., true),
        (true, plot.right() + 2., false),
        (false, plot.y - 2., true),
        (false, plot.bottom() + 2., false),
    ] {
        let Some(mut previous) = points.last().copied() else { break };
        let distance = |(x, y): (f32, f32)| {
            let d = if vertical { x } else { y } - edge;
            if lower { d } else { -d }
        };
        if points.iter().all(|&p| distance(p) >= 0.) {
            continue;
        }
        let mut clipped = Vec::new();
        for current in points {
            let (a, b) = (distance(previous), distance(current));
            if (a >= 0.) != (b >= 0.) {
                let t = a / (a - b);
                clipped.push((
                    previous.0 + t * (current.0 - previous.0),
                    previous.1 + t * (current.1 - previous.1),
                ));
            }
            if b >= 0. {
                clipped.push(current);
            }
            previous = current;
        }
        points = clipped;
    }
    points
}

#[test]
fn clipped_ring_preserves_land_even_when_all_corners_are_offscreen() {
    let map = Rect::new(-500., -250., 1000., 600.);
    let plot = Rect::new(0., 0., 100., 80.);
    let points = project_ring(map, plot, &[(0., 0.), (1., 0.), (1., 1.), (0., 1.)]);
    assert_eq!(points.len(), 4);
    for corner in [(-2., -2.), (102., -2.), (102., 82.), (-2., 82.)] {
        assert!(points.iter().any(|p| (p.0 - corner.0).hypot(p.1 - corner.1) < 0.01));
    }
}

pub(super) fn outlines_of(map: Rect, plot: Rect, country: Country) -> Vec<Vec<(f32, f32)>> {
    geo::world()
        .shapes_of(country)
        .flat_map(|shape| shape.rings.iter())
        .map(|ring| project_ring(map, plot, ring))
        .collect()
}

fn ring(canvas: &mut Canvas, center: (f32, f32), radius: f32, width: f32, color: Color) {
    const STEPS: usize = 28;
    let mut points: Vec<(f32, f32)> = (0..=STEPS)
        .map(|step| {
            let angle = step as f32 / STEPS as f32 * std::f32::consts::TAU;
            (center.0 + radius * angle.cos(), center.1 + radius * angle.sin())
        })
        .collect();
    if let Some(&first) = points.first() {
        points.push(first);
    }
    canvas.polyline(&points, width, color);
}

pub(super) fn overlaps(a: Rect, b: Rect, margin: f32) -> bool {
    a.x < b.right() + margin
        && a.right() + margin > b.x
        && a.y < b.bottom() + margin
        && a.bottom() + margin > b.y
}

fn circle_hits_rect(center: (f32, f32), radius: f32, rect: Rect) -> bool {
    let x = center.0.clamp(rect.x, rect.right());
    let y = center.1.clamp(rect.y, rect.bottom());
    (center.0 - x).hypot(center.1 - y) < radius
}

/// The space beside the map for its legend.
fn legend_area(layout: Layout, map: Rect, mirrored: bool) -> Option<Rect> {
    let (x, width) = if mirrored {
        let x = map.right() + 16.0;
        (x, layout.width - MARGIN - x)
    } else {
        (MARGIN, map.x - 16.0 - MARGIN)
    };
    (width >= 80.0 && map.h >= 110.0).then_some(Rect::new(x, layout.plot.y, width, layout.plot.h))
}

impl Frame<'_> {
    pub(super) fn direction_track(&self, zoom: Rect) -> Rect {
        if self.layout.plot.h < 106. {
            Rect::new(zoom.x - 118., zoom.y, 112., zoom.h)
        } else {
            Rect { y: zoom.bottom() + 6., ..zoom }
        }
    }

    pub(in crate::ui) fn direction_controls(&mut self, selected: Direction) {
        let track = self.direction_track(self.zoom_track(self.country_switch_areas().0));
        let t = self.theme;
        self.canvas.rounded_rect(track, 14., t.raised, 1.);
        let side = (track.w - 48.) / 2.;
        for (offset, width, direction) in [
            (0., 48., Direction::Both),
            (48., side, Direction::Download),
            (48. + side, side, Direction::Upload),
        ] {
            let area = Rect::new(track.x + offset, track.y, width, track.h);
            let chosen = selected == direction;
            if chosen || self.hovers(area) {
                let inset = Rect::new(area.x + 2., area.y + 2., area.w - 4., area.h - 4.);
                self.canvas.rounded_rect(inset, 12., if chosen { t.tab } else { t.grid }, 1.);
            }
            let (x, y) = (area.x + area.w / 2., area.y + area.h / 2.);
            if direction == Direction::Both {
                let all = self.canvas.elide(self.texts.event_all, 11.5, width - 6.);
                self.label(&all, (x, y), 11.5, if chosen { t.text } else { t.muted }, Align::Center);
            } else {
                let (dy, color) =
                    if direction == Direction::Download { (5., t.download) } else { (-5., t.upload) };
                self.canvas.polyline(&[(x, y - dy), (x, y + dy)], 1.8, color);
                self.canvas.polyline(&[(x - 4., y), (x, y + dy), (x + 4., y)], 1.8, color);
            }
            self.links.push((area, Link::MapDirection(direction)));
        }
    }

    fn map_summary(&mut self, destination: Destination, flow: Flow, screen: (f32, f32), avoid: Rect) {
        let (t, texts, plot) = (self.theme, self.texts, self.layout.plot);
        if self.privacy || plot.h < 78. {
            return;
        }
        let (px, py) = screen;
        let (left, right) = if self.canvas.mirror {
            (avoid.right() + 8., plot.right() - 8.)
        } else {
            (plot.x + 8., avoid.x - 8.)
        };
        let width = ((right - left) / 2. - 12.).min(254.);
        if width < 150. {
            return;
        }
        let x = if px + 12. + width <= right { px + 12. } else { px - 12. - width };
        let area = Rect::new(
            x.clamp(left, right - width),
            (py - 35.).clamp(plot.y + 4., plot.bottom() - 74.),
            width,
            70.,
        );
        let area = if self.canvas.mirror { self.canvas.flip(area) } else { area };
        self.card(area, 10.);
        let x = area.x + 10.;
        let name = self.canvas.elide(destination_name(&destination, self.language), bold(12.), width - 20.);
        self.label(&name, (x, area.y + 14.), bold(12.), t.text, Align::Left);
        for (dy, title, bytes, rate, color) in [
            (35., texts.download, flow.total.rx, flow.rate.rx, t.download),
            (55., texts.upload, flow.total.tx, flow.rate.tx, t.upload),
        ] {
            let y = area.y + dy;
            self.canvas.circle((x + 3., y), 3., color);
            let bytes = self.units.bytes(bytes as f64);
            let full = format!("{bytes}  ·  {}", self.units.rate(rate));
            let value = if self.canvas.text_width(&full, 11.5) + 66. <= width { full } else { bytes };
            let room = width - 38. - self.canvas.text_width(&value, 11.5);
            let title = self.canvas.elide(title, 11.5, room);
            self.label(&title, (x + 11., y), 11.5, t.muted, Align::Left);
            self.label(&value, (area.right() - 10., y), 11.5, t.text, Align::Right);
        }
    }

    pub(super) fn destination_map(
        &mut self,
        rows: &[(Destination, Flow)],
        view: MapView,
        pointer_row: Option<usize>,
        avoid: Rect,
        cables: Option<&[geo::fiber::Edge]>,
    ) -> MapResult {
        let (world, layout, plot) = (geo::world(), self.layout, self.layout.plot);
        let (map, direction) = (view.zoom.bounds(layout), view.direction);
        let (theme, mirrored) = (self.theme, self.canvas.mirror);
        let origin = view.layer.filter(|l| l.enabled).and_then(|l| l.origin()).map(|p| on_map(map, p));
        let ink = match direction {
            Direction::Download => theme.download,
            _ => 0xf58b28,
        };
        let accent = if origin.is_some() { ink } else { theme.accent };
        let mut nodes: Vec<Node> = Vec::new();
        if !self.privacy {
            for (row, (destination, flow)) in rows.iter().enumerate() {
                let Destination::Country(country) = destination else { continue };
                let Some(unit) = world.centroid(*country) else { continue };
                let bytes = direction.bytes(*flow);
                if bytes == 0 {
                    continue;
                }
                let part = bytes as f64 / view.sum.max(1) as f64;
                nodes.push(Node {
                    row,
                    destination: *destination,
                    country: *country,
                    part,
                    active: direction.active(*flow),
                    center: on_map(map, unit),
                    radius: if origin.is_some() {
                        4. + 19. * part.clamp(0., 1.).sqrt() as f32
                    } else {
                        bubble_radius(part)
                    },
                });
            }
        }
        // The map is not mirrored for languages written from right to left.
        // Drawing and the pointer use the same place on the window.
        let pointer_screen = self.pointer.map(|(x, y)| if mirrored { (layout.width - x, y) } else { (x, y) });
        let mut map_hover = None;
        if let Some(point) = pointer_screen.filter(|point| plot.contains(*point) && !avoid.contains(*point)) {
            let found = nodes
                .iter()
                .enumerate()
                .filter_map(|(at, node)| {
                    let distance = (point.0 - node.center.0).hypot(point.1 - node.center.1);
                    let reach = (node.radius + 6.0).max(12.0);
                    (distance <= reach).then_some((distance - node.radius, at))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            map_hover = if let Some((_, at)) = found {
                Some(nodes[at].row)
            } else if map.contains(point) {
                let unit = ((point.0 - map.x) / map.w.max(1.0), (point.1 - map.y) / map.h.max(1.0));
                world.country_at(unit).and_then(|country| {
                    nodes.iter().find(|node| node.country == country).map(|node| node.row)
                })
            } else {
                None
            };
        }
        let cursor = self.cursor.filter(|row| *row < rows.len());
        let visible = |node: &Node| plot.contains(node.center) && !avoid.contains(node.center);
        let zoomed = map.w > layout.map().w;
        let top = nodes
            .iter()
            .filter(|node| !zoomed || visible(node))
            .max_by(|a, b| a.part.total_cmp(&b.part))
            .map(|node| node.row);
        let focus = pointer_row.or(map_hover).or(cursor).or(top);
        let first_link = self.links.len();

        // Labels keep clear of the legend too.
        let legend = (!nodes.is_empty() && !zoomed && view.layer.is_none_or(|l| !l.enabled && plot.h > 196.))
            .then(|| legend_area(layout, map, mirrored))
            .flatten()
            .and_then(|area| {
                let title = self.texts.share;
                let samples = [
                    (0.5, self.units.share(0.5)),
                    (0.1, self.units.share(0.1)),
                    (0.01, self.units.share(0.01)),
                ];
                let max_r = bubble_radius(0.5);
                let label_x = 2.0 * max_r + 8.0;
                let title_w = self.canvas.text_width(title, bold(11.5));
                let widest = samples
                    .iter()
                    .map(|(_, label)| self.canvas.text_width(label, 12.0))
                    .fold(0.0_f32, f32::max);
                let width = title_w.max(label_x + widest);
                let height = 16.0 + 8.0 + 24.0 * samples.len() as f32;
                if width > area.w {
                    return None;
                }
                let x = if mirrored { area.x } else { area.x + area.w - width };
                let rect = Rect::new(x, area.y + ((area.h - height) / 2.0).max(0.0), width, height);
                Some(Legend {
                    rect,
                    title: title.to_owned(),
                    samples: samples.into_iter().map(|(part, label)| (bubble_radius(part), label)).collect(),
                })
            });

        // Labels for the busiest destinations, and always for the focused one.
        let mut order: Vec<usize> = (0..nodes.len()).collect();
        order.sort_by(|&a, &b| nodes[b].part.total_cmp(&nodes[a].part));
        let focus_node = focus.and_then(|row| nodes.iter().position(|node| node.row == row));
        let mut label_order = order.clone();
        label_order.retain(|&at| visible(&nodes[at]));
        if let Some(at) = focus_node
            && let Some(position) = label_order.iter().position(|&index| index == at)
        {
            label_order.remove(position);
            label_order.insert(0, at);
        }
        let mut placed: Vec<Rect> = Vec::new();
        if let Some((x, y)) = origin {
            placed.push(Rect::new(x - 18., y - 18., 36., 36.));
        }
        if let Some(layer) = view.layer {
            let side = Rect::new(8., plot.y, 142., if layer.expanded { 151. } else { 78. });
            placed.push(if mirrored { self.canvas.flip(side) } else { side });
        }
        placed.push(Rect::new(avoid.x - 6., avoid.y - 6., avoid.w + 12., avoid.h + 12.));
        if let Some(legend) = &legend {
            placed.push(Rect {
                x: legend.rect.x - 6.0,
                y: legend.rect.y - 6.0,
                w: legend.rect.w + 12.0,
                h: legend.rect.h + 12.0,
            });
        }
        let bounds = Rect::new(plot.x + 4.0, plot.y + 4.0, plot.w - 8.0, plot.h - 8.0);
        let most = if map.w >= 460.0 { 5 } else { 4 };
        let name_style = bold(11.5);
        let mut labels: Vec<Label> = Vec::new();
        for &at in label_order.iter().take(most) {
            let node = &nodes[at];
            let name = destination_name(&node.destination, self.language);
            let share = self.units.share(node.part);
            let share_w = self.canvas.text_width(&share, 11.5);
            let max_width = (map.w * 0.46).clamp(120.0, 215.0);
            let fixed = 6.0 + 16.0 + 5.0 + 4.0 + share_w + 7.0;
            let elided = self.canvas.elide(name, name_style, (max_width - fixed).max(30.0));
            let name_w = self.canvas.text_width(&elided, name_style);
            let width = fixed + name_w;
            let height = 22.0;
            let r = node.radius;
            let offsets = [
                (r + 7.0, -height / 2.0),
                (-r - 7.0 - width, -height / 2.0),
                (-width / 2.0, -r - 7.0 - height),
                (-width / 2.0, r + 7.0),
                (r * 0.75 + 5.0, -r * 0.75 - 5.0 - height),
                (r * 0.75 + 5.0, r * 0.75 + 5.0),
                (-r * 0.75 - 5.0 - width, -r * 0.75 - 5.0 - height),
                (-r * 0.75 - 5.0 - width, r * 0.75 + 5.0),
                (r + 16.0, -height / 2.0),
                (-r - 16.0 - width, -height / 2.0),
                (r + 7.0, -height - 8.0),
                (-r - 7.0 - width, height + 8.0),
            ];
            let mut chosen = None;
            for (dx, dy) in offsets {
                let rect = Rect::new(node.center.0 + dx, node.center.1 + dy, width, height);
                if rect.x < bounds.x
                    || rect.y < bounds.y
                    || rect.right() > bounds.right()
                    || rect.bottom() > bounds.bottom()
                {
                    continue;
                }
                if placed.iter().any(|other| overlaps(*other, rect, 4.0)) {
                    continue;
                }
                if nodes.iter().any(|other| circle_hits_rect(other.center, other.radius + 2.0, rect)) {
                    continue;
                }
                chosen = Some(rect);
                break;
            }
            let Some(rect) = chosen else { continue };
            placed.push(rect);
            labels.push(Label { node: at, rect, name: elided, name_w, share });
        }

        self.canvas.mirror = false;
        self.canvas.clip(plot);
        let land = theme.map_land;
        let all: Vec<Vec<(f32, f32)>> = world
            .shapes()
            .iter()
            .flat_map(|shape| shape.rings.iter())
            .map(|ring| project_ring(map, plot, ring))
            .collect();
        self.canvas.polygons(all, land, 1.0);

        if let Some(lines) = cables {
            // Batch strokes in one pass. Adjacent pieces overlap by half a pixel.
            let segments = geo::fiber::BASE
                .iter()
                .chain(lines)
                .filter_map(|&(a, b)| {
                    let [(x, y), (u, v)] = visible_line(plot, on_map(map, a), on_map(map, b))?;
                    let length = (u - x).hypot(v - y);
                    if length < 0.001 {
                        return None;
                    }
                    let (dx, dy) = ((u - x) * 0.64 / length, (v - y) * 0.64 / length);
                    Some(vec![
                        (x - dx - dy, y - dy + dx),
                        (u + dx - dy, v + dy + dx),
                        (u + dx + dy, v + dy - dx),
                        (x - dx + dy, y - dy - dx),
                    ])
                })
                .collect();
            self.canvas.polygons(segments, 0x21b8c8, 0.82);
        }

        if !nodes.is_empty() {
            let mut seen: Vec<Country> = Vec::new();
            let mut tinted: Vec<Vec<(f32, f32)>> = Vec::new();
            for node in &nodes {
                if !seen.contains(&node.country) {
                    seen.push(node.country);
                    tinted.extend(outlines_of(map, plot, node.country));
                }
            }
            self.canvas.polygons(tinted, accent, if origin.is_some() { 0.10 } else { 0.30 });
        }
        if let Some(at) = focus_node {
            let node = &nodes[at];
            let outline = outlines_of(map, plot, node.country);
            if !outline.is_empty() {
                self.canvas.polygons(outline.clone(), accent, if origin.is_some() { 0.20 } else { 0.62 });
                for line in outline {
                    let mut line = line;
                    if let Some(&first) = line.first() {
                        line.push(first);
                    }
                    self.canvas.polyline(&line, 0.9, theme.text);
                }
            }
        }

        if let Some(source) = origin {
            // Exactly one spoke per destination. Draw thinner spokes last
            // so they remain distinct where several routes leave the hub.
            for &i in order.iter().filter(|&&i| Some(i) != focus_node).chain(focus_node.iter()) {
                let node = &nodes[i];
                let width = 1.3 + 13. * node.part.clamp(0., 1.).sqrt() as f32;
                if let Some([a, b]) = visible_line(plot, source, node.center) {
                    let flow = rows[node.row].1;
                    let band = if direction == Direction::Both && flow.total.rx >= flow.total.tx {
                        theme.download
                    } else {
                        ink
                    };
                    spoke(self.canvas, a, b, band, width, Some(i) == focus_node, direction);
                    if node.active
                        && let Some(phase) = view.layer.and_then(|l| l.pulse)
                    {
                        for (position, color, active) in [
                            (phase, theme.upload, direction != Direction::Download && flow.rate.tx > 0.),
                            (1. - phase, theme.download, direction != Direction::Upload && flow.rate.rx > 0.),
                        ] {
                            if active {
                                let p = (a.0 + (b.0 - a.0) * position, a.1 + (b.1 - a.1) * position);
                                self.canvas.circle(p, 4., theme.surface);
                                self.canvas.circle(p, 2.7, color);
                            }
                        }
                    }
                }
            }
        }

        // Big circles first, so smaller ones stay on top where they overlap.
        for &at in &order {
            let node = &nodes[at];
            let focused = focus_node == Some(at);
            let r = node.radius + if focused { 0.8 } else { 0.0 };
            let center = node.center;
            let outer = if focused {
                r + 5.4
            } else if node.active {
                r + 2.8
            } else {
                r + 1.6
            };
            self.canvas.circle(center, outer, theme.surface);
            self.canvas.circle(center, r, accent);
            if origin.is_some() {
                self.canvas.circle(center, (r * 0.28).max(1.8), 0x24190f);
            }
            if node.active {
                ring(self.canvas, center, r + 2.0, 1.1, accent);
            }
            if focused {
                ring(self.canvas, center, r + 4.1, 1.15, theme.text);
            }
            let hit = (r + 6.0).max(12.0);
            let (x, y) = ((center.0 - hit).max(plot.x), (center.1 - hit).max(plot.y));
            let (right, bottom) = ((center.0 + hit).min(plot.right()), (center.1 + hit).min(plot.bottom()));
            if right <= x || bottom <= y {
                continue;
            }
            let hit = Rect::new(x, y, right - x, bottom - y);
            let hit = if mirrored { self.canvas.flip(hit) } else { hit };
            self.links.push((hit, Link::Destination(node.destination)));
        }

        if let Some((x, y)) = origin {
            self.canvas.circle((x, y), 13., theme.surface);
            ring(self.canvas, (x, y), 12., 1.5, theme.text);
            self.canvas.circle((x, y), 9., ink);
            self.canvas.circle((x, y), 5., 0x24190f);
            self.canvas.circle((x, y), 2.5, 0xffffff);
        }
        // Labels sit on top of the map and its circles.
        for label in &labels {
            let node = &nodes[label.node];
            let center = node.center;
            let rect = label.rect;
            let target = (center.0.clamp(rect.x, rect.right()), center.1.clamp(rect.y, rect.bottom()));
            let (dx, dy) = (target.0 - center.0, target.1 - center.1);
            let distance = dx.hypot(dy);
            if distance > node.radius + 12.0 && distance > 0.0 {
                let start = (
                    center.0 + dx / distance * (node.radius + 7.0),
                    center.1 + dy / distance * (node.radius + 7.0),
                );
                self.canvas.polyline(&[start, target], 1.0, theme.muted);
            }
            let border = Rect::new(rect.x - 1.0, rect.y - 1.0, rect.w + 2.0, rect.h + 2.0);
            self.canvas.rounded_rect(border, 12.0, theme.grid, 1.0);
            self.canvas.rounded_rect(rect, 11.0, theme.sheet, 1.0);
            let flag = Rect::new(rect.x + 6.0, rect.y + (rect.h - 10.0) / 2.0, 16.0, 10.0);
            self.canvas.image(flag, &node.country.flag());
            let y = rect.y + rect.h / 2.0;
            let x = rect.x + 6.0 + 16.0 + 5.0;
            self.label(&label.name, (x, y), name_style, theme.text, Align::Left);
            self.label(&label.share, (x + label.name_w + 4.0, y), 11.5, theme.muted, Align::Left);
            let hit = if mirrored { self.canvas.flip(rect) } else { rect };
            self.links.push((hit, Link::Destination(node.destination)));
        }

        if let Some(legend) = &legend {
            let rect = legend.rect;
            self.label(&legend.title, (rect.x, rect.y + 6.0), bold(11.5), theme.muted, Align::Left);
            let max_r = bubble_radius(0.5);
            let cx = rect.x + max_r;
            for (index, (radius, label)) in legend.samples.iter().enumerate() {
                let cy = rect.y + 16.0 + 8.0 + 12.0 + index as f32 * 24.0;
                self.canvas.circle((cx, cy), *radius, theme.accent);
                self.label(label, (rect.x + 2.0 * max_r + 8.0, cy), 12.0, theme.muted, Align::Left);
            }
        }
        self.canvas.clip_none();
        self.canvas.mirror = mirrored;

        // Labels and overlapping markers follow the same stacking order as click targets.
        if let Some(pointer) = self.pointer
            && let Some(screen) = pointer_screen.filter(|p| plot.contains(*p) && !avoid.contains(*p))
        {
            if let Some((_, Link::Destination(destination))) =
                self.links[first_link..].iter().rev().find(|(rect, _)| rect.contains(pointer))
            {
                map_hover = nodes.iter().find(|node| node.destination == *destination).map(|node| node.row);
            }
            if let Some(row) = map_hover {
                let (destination, flow) = rows[row];
                self.map_summary(destination, flow, screen, avoid);
            }
        }
        MapResult { hovered: map_hover, focus: map_hover.or(focus) }
    }

    /// The line under the map, with the numbers of the focused destination.
    pub(super) fn destination_strip(
        &mut self,
        rows: &[(Destination, Flow)],
        view: MapView,
        focus: Option<usize>,
    ) {
        let Some((destination, flow)) = focus.and_then(|index| rows.get(index)) else { return };
        let (theme, texts, units, area) = (self.theme, self.texts, self.units, self.layout.map_strip());
        let y = area.y + area.h / 2.0;
        let (shown, name): (Destination, &str) = if self.privacy {
            (Destination::Unknown, texts.privacy_hidden)
        } else {
            (*destination, destination_name(destination, self.language))
        };
        let bytes = view.direction.bytes(*flow);
        let part = bytes as f64 / view.sum.max(1) as f64;
        let rate = |value: f64| if value >= 1.0 { units.rate(value) } else { "–".to_owned() };
        let mut items = vec![
            (texts.share, units.share(part), None),
            (texts.download, rate(flow.rate.rx), Some(theme.download)),
            (texts.upload, rate(flow.rate.tx), Some(theme.upload)),
            (texts.session_total, units.bytes(bytes as f64), None),
        ];
        match view.direction {
            Direction::Download => {
                items.remove(2);
            }
            Direction::Upload => {
                items.remove(1);
            }
            Direction::Both => {}
        }
        let (gap, caption_style, value_style, name_style) = (18.0, 11.5, 12.5, bold(13.0));
        let item_width = |item: &(&'static str, String, Option<Color>)| {
            let dot = if item.2.is_some() { 12.0 } else { 0.0 };
            dot + self.canvas.text_width(item.0, caption_style)
                + 5.0
                + self.canvas.text_width(&item.1, value_style)
        };
        let icon = 30.0;
        let full_name = self.canvas.text_width(name, name_style);
        let items_width = |items: &[(&'static str, String, Option<Color>)], name_w: f32| {
            icon + name_w + items.iter().map(|item| item_width(item) + gap).sum::<f32>()
        };
        let mut shown_items = items;
        if items_width(&shown_items, full_name) > area.w {
            shown_items.retain(|item| item.2.is_none());
        }
        let fixed = icon + shown_items.iter().map(|item| item_width(item) + gap).sum::<f32>();
        let name = self.canvas.elide(name, name_style, (area.w - fixed).max(40.0));
        let name_w = self.canvas.text_width(&name, name_style);
        let flag = Rect::new(area.x, y - 7.0, 22.0, 14.0);
        match shown {
            Destination::Country(country) => self.canvas.image(flag, &country.flag()),
            Destination::LocalNetwork => self.no_flag(flag, true),
            Destination::NoCountry
            | Destination::NoNetwork
            | Destination::Unknown
            | Destination::Network(_) => self.no_flag(flag, false),
        }
        let mut x = area.x + icon;
        self.label(&name, (x, y), name_style, theme.text, Align::Left);
        x += name_w;
        for (caption, value, dot) in &shown_items {
            x += gap;
            if let Some(color) = dot {
                self.canvas.circle((x + 3.5, y), 3.5, *color);
                x += 12.0;
            }
            self.label(caption, (x, y), caption_style, theme.muted, Align::Left);
            x += self.canvas.text_width(caption, caption_style) + 5.0;
            self.label(value, (x, y), value_style, theme.text, Align::Left);
            x += self.canvas.text_width(value, value_style);
        }
    }
}

/// Single origin, one tapered band per country. Aggregated endpoints in
/// the exit country share its marker and need no fictitious route.
fn spoke(
    canvas: &mut Canvas,
    home: (f32, f32),
    end: (f32, f32),
    ink: Color,
    width: f32,
    highlight: bool,
    direction: Direction,
) {
    let (dx, dy) = (end.0 - home.0, end.1 - home.1);
    let len = dx.hypot(dy);
    if len < 1. {
        return;
    }
    let (along, across) = ((dx / len, dy / len), (-dy / len, dx / len));
    let p = |d: f32, w: f32| (home.0 + d * along.0 + w * across.0, home.1 + d * along.1 + w * across.1);
    let (a, b) = (width * 0.56, width * 0.40);
    canvas.polygon(
        vec![p(0., a), p(len, b), p(len, -b), p(0., -a)],
        ink,
        if highlight { 0.86 } else { 0.56 },
    );
    for sign in [-1., 1.] {
        canvas.polyline(&[p(0., sign * a), p(len, sign * b)], 0.65, ink);
    }
    if direction != Direction::Both && len > 56. {
        let side = if direction == Direction::Upload { 1. } else { -1. };
        let mid = len * 0.55;
        let wing = mid - side * 4.;
        canvas.polygon(vec![p(mid + side * 5., 0.), p(wing, 5.), p(wing, -5.)], ink, 1.);
        if width > 5. {
            canvas.polyline(&[p(wing, 3.), p(mid + side * 1.5, 0.), p(wing, -3.)], 1.2, 0x24190f);
        }
    }
}
