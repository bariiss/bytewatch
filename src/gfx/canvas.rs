use super::font::{BOLD, Font};
use super::raster::{self, Coverage, Point};
use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::Arc;

/// 0xRRGGBB
pub type Color = u32;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn contains(self, (x, y): Point) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Red, green, blue and opacity for each pixel, top row first.
#[derive(Clone, Debug, Default)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 4]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Bold,
}

/// Size and weight of text.
#[derive(Clone, Copy, Debug)]
pub struct Style(pub f32, pub Weight);

impl From<f32> for Style {
    fn from(size: f32) -> Self {
        Self(size, Weight::Regular)
    }
}

/// A line of text that the system drew.
#[derive(Debug)]
pub struct Drawn {
    /// Position relative to the start of the line, on its baseline.
    pub coverage: Coverage,
    /// Length of the line in pixels.
    pub advance: f32,
}

/// Lets the system draw a line of text in a size in pixels. The last argument
/// says whether the line as a whole runs from right to left.
pub type DrawText = fn(&str, f32, Weight, bool) -> Option<Drawn>;

/// Text, pixel size (bits), weight and direction.
type LineKey = (String, u32, Weight, bool);

/// Glyph id, weight, pixel size (bits) and horizontal sub-pixel step.
type GlyphKey = (u16, Weight, u32, u8);

/// Draws in logical points; `scale` maps them to physical pixels.
#[derive(Debug)]
pub struct Canvas {
    pub width: usize,
    pub height: usize,
    /// Rows from top to bottom, one 0x00RRGGBB value per pixel.
    pub pixels: Vec<u32>,
    scale: f32,
    clip: Rect,
    font: Font,
    glyphs: HashMap<GlyphKey, Coverage>,
    /// Draws text that our own renderer cannot: joined letters, text from right
    /// to left, and characters that the interface font does not have.
    draw_text: Option<DrawText>,
    lines: RefCell<HashMap<LineKey, Option<Arc<Drawn>>>>,
    /// Swaps left and right, for languages written from right to left. Text and
    /// images change their place but are not reversed themselves.
    pub mirror: bool,
    /// Whether sentences run from right to left.
    pub rtl: bool,
}

impl Canvas {
    pub fn new(font: Font, draw_text: Option<DrawText>) -> Self {
        Self {
            width: 0,
            height: 0,
            pixels: Vec::new(),
            scale: 1.0,
            clip: Rect::default(),
            font,
            glyphs: HashMap::new(),
            draw_text,
            lines: RefCell::default(),
            mirror: false,
            rtl: false,
        }
    }

    /// Starts a frame of the given physical size.
    pub fn begin(&mut self, width: usize, height: usize, scale: f32, background: Color) {
        if self.scale != scale {
            self.glyphs.clear();
            self.lines.get_mut().clear();
        }
        (self.width, self.height, self.scale) = (width, height, scale);
        self.pixels.clear();
        self.pixels.resize(width * height, background);
        self.clip_none();
        self.mirror = false;
    }

    /// Where an area is on the other side of the canvas.
    pub fn flip(&self, area: Rect) -> Rect {
        Rect { x: self.width as f32 / self.scale - area.right(), ..area }
    }

    fn place(&self, area: Rect) -> Rect {
        self.snap(if self.mirror { self.flip(area) } else { area })
    }

    /// Limits drawing to `area` until `clip_none` is called.
    pub fn clip(&mut self, area: Rect) {
        self.clip = self.place(area);
    }

    pub fn clip_none(&mut self) {
        self.clip = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
    }

    /// Fills a rectangle whose edges are aligned to whole pixels.
    pub fn rect(&mut self, area: Rect, color: Color, alpha: f32) {
        let r = self.place(area);
        let (x0, x1) = (r.x.max(self.clip.x), r.right().min(self.clip.right()));
        let (y0, y1) = (r.y.max(self.clip.y), r.bottom().min(self.clip.bottom()));
        if x0 >= x1 {
            return;
        }
        for y in y0 as usize..y1.max(0.0) as usize {
            let row = y * self.width;
            for pixel in &mut self.pixels[row + x0 as usize..row + x1 as usize] {
                *pixel = blend(*pixel, color, alpha);
            }
        }
    }

    pub fn rounded_rect(&mut self, area: Rect, radius: f32, color: Color, alpha: f32) {
        self.polygon(rounded(area, radius), color, alpha);
    }

    /// Draws `image` scaled to `area`, averaging pixels where it gets smaller.
    pub fn image(&mut self, area: Rect, image: &Image) {
        let target = self.place(area);
        if target.w < 1.0 || target.h < 1.0 {
            return;
        }
        let (step_x, step_y) = (image.width as f32 / target.w, image.height as f32 / target.h);
        let span = |at: f32, step: f32, limit: usize| {
            let first = ((at * step) as usize).min(limit.saturating_sub(1));
            first..(((at + 1.0) * step).round() as usize).clamp(first + 1, limit.max(first + 1))
        };
        for row in 0..target.h as usize {
            for column in 0..target.w as usize {
                let (x, y) = (target.x + column as f32, target.y + row as f32);
                if !self.clip.contains((x, y)) {
                    continue;
                }
                let (mut sum, mut count) = ([0u32; 4], 0);
                for source_y in span(row as f32, step_y, image.height) {
                    for source_x in span(column as f32, step_x, image.width) {
                        let [red, green, blue, alpha] =
                            image.pixels[source_y * image.width + source_x].map(u32::from);
                        sum[0] += red * alpha;
                        sum[1] += green * alpha;
                        sum[2] += blue * alpha;
                        sum[3] += alpha;
                        count += 1;
                    }
                }
                let average = |channel: usize| sum[channel].checked_div(sum[3]);
                if let (Some(red), Some(green), Some(blue)) = (average(0), average(1), average(2)) {
                    let alpha = sum[3] as f32 / (count * 255) as f32;
                    let pixel = &mut self.pixels[y as usize * self.width + x as usize];
                    *pixel = blend(*pixel, (red << 16) | (green << 8) | blue, alpha);
                }
            }
        }
    }

    /// Draws on a transparent background. The canvas itself has none, but drawing
    /// on black and on white shows how much of the background is visible.
    pub fn cutout(&mut self, size: (usize, usize), scale: f32, draw: impl Fn(&mut Self)) -> Image {
        let mirror = self.mirror;
        let mut on = |background| {
            self.begin(size.0, size.1, scale, background);
            draw(self);
            std::mem::take(&mut self.pixels)
        };
        let (on_black, on_white) = (on(0x000000), on(0xffffff));
        self.mirror = mirror;
        let pixels = on_black.iter().zip(&on_white).map(|(black, white)| {
            let alpha = 255 - (white & 0xff).saturating_sub(black & 0xff);
            let color = |shift: u32| ((black >> shift & 0xff) * 255 / alpha.max(1)).min(255) as u8;
            [color(16), color(8), color(0), alpha as u8]
        });
        Image { width: size.0, height: size.1, pixels: pixels.collect() }
    }

    pub fn circle(&mut self, center: Point, radius: f32, color: Color) {
        self.polygon(circle(center, radius), color, 1.0);
    }

    pub fn polygon(&mut self, outline: Vec<Point>, color: Color, alpha: f32) {
        self.shape(vec![outline], color, |_| alpha);
    }

    /// Fills a shape whose opacity changes evenly between two heights, each
    /// given as (y, opacity).
    pub fn gradient(&mut self, outline: Vec<Point>, color: Color, from: (f32, f32), to: (f32, f32)) {
        let scale = self.scale;
        self.shape(vec![outline], color, |row| {
            let part = (row as f32 / scale - from.0) / (to.0 - from.0);
            from.1 + (to.1 - from.1) * part.clamp(0.0, 1.0)
        });
    }

    /// Strokes a line through `points` with round joins and caps.
    pub fn polyline(&mut self, points: &[Point], width: f32, color: Color) {
        let half = width / 2.0;
        // Only ends and corners need a circle. In a smooth curve the segments
        // already meet, and circles would show as beads.
        let is_corner = |i: usize| {
            let (Some(&before), Some(&after)) = (points.get(i.wrapping_sub(1)), points.get(i + 1)) else {
                return true;
            };
            let (a, b) = (points[i].0 - before.0, points[i].1 - before.1);
            let (c, d) = (after.0 - points[i].0, after.1 - points[i].1);
            a * c + b * d < 0.95 * a.hypot(b) * c.hypot(d)
        };
        let mut parts: Vec<Vec<Point>> =
            (0..points.len()).filter(|&i| is_corner(i)).map(|i| circle(points[i], half)).collect();
        for pair in points.windows(2) {
            let ((ax, ay), (bx, by)) = (pair[0], pair[1]);
            let length = (bx - ax).hypot(by - ay);
            if length > 0.0 {
                let (nx, ny) = ((ay - by) / length * half, (bx - ax) / length * half);
                // Same winding as `circle`, so overlaps merge.
                parts.push(vec![
                    (ax - nx, ay - ny),
                    (bx - nx, by - ny),
                    (bx + nx, by + ny),
                    (ax + nx, ay + ny),
                ]);
            }
        }
        self.shape(parts, color, |_| 1.0);
    }

    /// `alpha` gives the opacity of a pixel row.
    fn shape(&mut self, mut outlines: Vec<Vec<Point>>, color: Color, alpha: impl Fn(i32) -> f32) {
        let width = self.width as f32 / self.scale;
        for point in outlines.iter_mut().flatten() {
            let x = if self.mirror { width - point.0 } else { point.0 };
            *point = (x * self.scale, point.1 * self.scale);
        }
        let coverage = raster::fill(&outlines);
        composite(&mut self.pixels, self.width, self.clip, &coverage, (0, 0), color, alpha);
    }

    pub fn text_width(&self, text: &str, style: impl Into<Style>) -> f32 {
        let Style(size, weight) = style.into();
        if let Some(line) = self.system_line(text, size, weight) {
            return line.advance / self.scale;
        }
        text.chars().map(|c| self.font.advance(c).0 + extra_advance(weight)).sum::<f32>() * size
    }

    /// The line as drawn by the system, if it needs to be.
    fn system_line(&self, text: &str, size: f32, weight: Weight) -> Option<Arc<Drawn>> {
        const MOST_LINES: usize = 2000;
        let draw = self.draw_text?;
        if self.can_draw_alone(text) {
            return None;
        }
        let pixel_size = size * self.scale;
        let key = (text.to_owned(), pixel_size.to_bits(), weight, self.rtl);
        let mut lines = self.lines.borrow_mut();
        if lines.len() >= MOST_LINES {
            lines.clear();
        }
        lines.entry(key).or_insert_with(|| draw(text, pixel_size, weight, self.rtl).map(Arc::new)).clone()
    }

    /// Whether our own renderer is enough, which puts one letter after another.
    fn can_draw_alone(&self, text: &str) -> bool {
        text.chars().all(|c| c.is_ascii() || !needs_shaping(c) && self.font.glyph(c) != 0)
    }

    /// Whether text would appear as it should, by our own means or the system's.
    pub fn can_draw(&self, text: &str) -> bool {
        self.can_draw_alone(text) || self.system_line(text, 12.0, Weight::Regular).is_some()
    }

    /// Draws one line of text, vertically centred on `y` by its capital letters.
    pub fn text(&mut self, text: &str, (x, y): Point, style: impl Into<Style>, color: Color, align: Align) {
        let style = style.into();
        let Style(size, weight) = style;
        let (x, align) = match align {
            Align::Center if self.mirror => (self.width as f32 / self.scale - x, Align::Center),
            Align::Left if self.mirror => (self.width as f32 / self.scale - x, Align::Right),
            Align::Right if self.mirror => (self.width as f32 / self.scale - x, Align::Left),
            align => (x, align),
        };
        let offset = match align {
            Align::Left => 0.0,
            Align::Center => self.text_width(text, style) / 2.0,
            Align::Right => self.text_width(text, style),
        };
        let pixel_size = size * self.scale;
        let baseline = (y * self.scale + self.font.cap_height * pixel_size / 2.0).round() as i32;
        let mut pen = (x - offset) * self.scale;
        if let Some(line) = self.system_line(text, size, weight) {
            let origin = (pen.round() as i32, baseline);
            composite(&mut self.pixels, self.width, self.clip, &line.coverage, origin, color, |_| 1.0);
            return;
        }
        for c in text.chars() {
            let (advance, inset) = self.font.advance(c);
            let extra = extra_advance(weight);
            let at = pen + (inset + extra / 2.0) * pixel_size;
            let step = ((at - at.floor()) * 4.0) as u8;
            let glyph = self.font.glyph(c);
            let coverage =
                self.glyphs.entry((glyph, weight, pixel_size.to_bits(), step)).or_insert_with(|| {
                    let mut outlines = match weight {
                        Weight::Regular => self.font.outlines(glyph),
                        Weight::Bold => self.font.bold_outlines(glyph),
                    };
                    for point in outlines.iter_mut().flatten() {
                        *point = (point.0 * pixel_size + f32::from(step) / 4.0, point.1 * pixel_size);
                    }
                    raster::fill(&outlines)
                });
            let origin = (at.floor() as i32, baseline);
            composite(&mut self.pixels, self.width, self.clip, coverage, origin, color, |_| 1.0);
            pen += (advance + extra) * pixel_size;
        }
    }

    /// Shortens `text` with an ellipsis until it fits.
    pub fn elide(&self, text: &str, style: impl Into<Style>, max_width: f32) -> String {
        let size = style.into();
        if self.text_width(text, size) <= max_width {
            return text.to_owned();
        }
        let ends: Vec<usize> = text.char_indices().map(|(at, _)| at).collect();
        let shortened = |end: usize| text[..end].trim_end().to_owned() + "…";
        let fitting = ends.partition_point(|end| self.text_width(&shortened(*end), size) <= max_width);
        fitting.checked_sub(1).map_or_else(String::new, |last| shortened(ends[last]))
    }

    /// Breaks text into lines. Chinese and Japanese have no spaces, so a line
    /// may end anywhere there.
    pub fn wrap(&self, text: &str, style: impl Into<Style>, max_width: f32) -> Vec<String> {
        let style = style.into();
        let breaks = |c: char| c == ' ' || ('\u{2e80}'..='\u{ffef}').contains(&c);
        let mut lines = vec![String::new()];
        for part in text.split_inclusive(breaks) {
            let line = lines.last_mut().expect("never empty");
            let longer = format!("{line}{part}");
            // Punctuation does not start a line.
            let closing = part.starts_with(['。', '、', '，', '；', '」', '）']);
            if line.is_empty() || closing || self.text_width(longer.trim_end(), style) <= max_width {
                *line = longer;
            } else {
                lines.push(part.to_owned());
            }
        }
        lines.iter().map(|line| line.trim_end().to_owned()).collect()
    }

    fn snap(&self, r: Rect) -> Rect {
        let limit = |v: f32, max: usize| (v * self.scale).round().clamp(0.0, max as f32);
        let (x0, x1) = (limit(r.x, self.width), limit(r.right(), self.width));
        let (y0, y1) = (limit(r.y, self.height), limit(r.bottom(), self.height));
        // Hairlines must stay visible at every scale.
        let x1 = if r.w > 0.0 && x1 == x0 { (x0 + 1.0).min(self.width as f32) } else { x1 };
        let y1 = if r.h > 0.0 && y1 == y0 { (y0 + 1.0).min(self.height as f32) } else { y1 };
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

/// Letters that change with their neighbors, or that run from right to left.
fn needs_shaping(c: char) -> bool {
    matches!(c,
        '\u{300}'..='\u{36f}' // Accents that combine with the letter before them
        | '\u{590}'..='\u{109f}' // Hebrew, Arabic, the scripts of India, Thai, Lao, Tibetan, Burmese
        | '\u{1780}'..='\u{18af}' // Khmer and Mongolian
        | '\u{200c}'..='\u{200f}' // Joiners and direction marks
        | '\u{fb1d}'..='\u{fdff}'
        | '\u{fe70}'..='\u{fefe}')
}

/// Bold letters are wider, so they also need more room.
fn extra_advance(weight: Weight) -> f32 {
    match weight {
        Weight::Regular => 0.0,
        Weight::Bold => BOLD,
    }
}

/// Outline of a rectangle with round corners.
pub fn rounded(area: Rect, radius: f32) -> Vec<Point> {
    let r = radius.min(area.w / 2.0).min(area.h / 2.0).max(0.0);
    // Large corners need more points to look round.
    let steps = (r.sqrt() * 2.0).clamp(8.0, 40.0) as u8;
    let corners = [
        (area.right() - r, area.y + r, 0.75),
        (area.right() - r, area.bottom() - r, 0.0),
        (area.x + r, area.bottom() - r, 0.25),
        (area.x + r, area.y + r, 0.5),
    ];
    corners
        .iter()
        .flat_map(|&(cx, cy, turn)| {
            (0..=steps).map(move |i| {
                let angle = (turn + f32::from(i) / f32::from(steps) / 4.0) * TAU;
                (cx + r * angle.cos(), cy + r * angle.sin())
            })
        })
        .collect()
}

/// A smooth curve through all points that never rises above or falls below its
/// neighbors, so it shows no value that was not measured.
pub fn smooth(points: &[Point]) -> Vec<Point> {
    const STEPS: u8 = 5;
    let slope = |i: usize| (points[i + 1].1 - points[i].1) / (points[i + 1].0 - points[i].0);
    let tangent = |i: usize| {
        if i == 0 || i + 1 >= points.len() {
            return 0.0;
        }
        let (before, after) = (slope(i - 1), slope(i));
        // Flat at peaks and valleys; the harmonic mean elsewhere.
        if before * after <= 0.0 { 0.0 } else { 2.0 * before * after / (before + after) }
    };
    let mut curve = Vec::with_capacity(points.len() * usize::from(STEPS));
    for i in 1..points.len() {
        let ((x0, y0), (x1, y1)) = (points[i - 1], points[i]);
        let (width, start, end) = (x1 - x0, tangent(i - 1), tangent(i));
        curve.extend((0..STEPS).map(|step| {
            let t = f32::from(step) / f32::from(STEPS);
            let (t2, t3) = (t * t, t * t * t);
            let y = (2.0 * t3 - 3.0 * t2 + 1.0) * y0
                + (t3 - 2.0 * t2 + t) * width * start
                + (3.0 * t2 - 2.0 * t3) * y1
                + (t3 - t2) * width * end;
            (x0 + t * width, y)
        }));
    }
    curve.extend(points.last());
    curve
}

fn circle((cx, cy): Point, radius: f32) -> Vec<Point> {
    let steps = (radius.sqrt() * 8.0).clamp(12.0, 160.0) as usize;
    (0..steps)
        .map(|i| {
            let angle = i as f32 / steps as f32 * TAU;
            (cx + radius * angle.cos(), cy + radius * angle.sin())
        })
        .collect()
}

fn composite(
    pixels: &mut [u32],
    stride: usize,
    clip: Rect,
    coverage: &Coverage,
    (dx, dy): (i32, i32),
    color: Color,
    alpha: impl Fn(i32) -> f32,
) {
    if coverage.width == 0 {
        return;
    }
    let (left, right) = (clip.x as i32, clip.right() as i32);
    let (top, bottom) = (clip.y as i32, clip.bottom() as i32);
    for (row, values) in coverage.values.chunks_exact(coverage.width).enumerate() {
        let y = coverage.top + dy + row as i32;
        if y < top || y >= bottom {
            continue;
        }
        let alpha = alpha(y);
        for (column, &value) in values.iter().enumerate() {
            let x = coverage.left + dx + column as i32;
            if value > 0.002 && x >= left && x < right {
                let pixel = &mut pixels[y as usize * stride + x as usize];
                *pixel = blend(*pixel, color, value * alpha);
            }
        }
    }
}

fn blend(under: u32, over: u32, alpha: f32) -> u32 {
    let a = (alpha.clamp(0.0, 1.0) * 256.0 + 0.5) as u32;
    let mix = |shift: u32| {
        let (u, o) = (under >> shift & 0xff, over >> shift & 0xff);
        ((u * (256 - a) + o * a) >> 8) << shift
    };
    mix(16) | mix(8) | mix(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smooth_curves_stay_between_their_points() {
        let points = [(0.0, 0.0), (1.0, 5.0), (2.0, 5.0), (3.0, 1.0), (4.0, 9.0)];
        let curve = smooth(&points);
        for (i, pair) in points.windows(2).enumerate() {
            let (low, high) = (pair[0].1.min(pair[1].1), pair[0].1.max(pair[1].1));
            assert!(curve[i * 5..=i * 5 + 5].iter().all(|p| (low..=high).contains(&p.1)), "{curve:?}");
        }
        assert_eq!(curve.last(), points.last());
        assert!(smooth(&[]).is_empty());
    }

    #[test]
    fn bold_text_has_more_ink() {
        let mut canvas = Canvas::new(Font::system().expect("a system font"), None);
        let mut ink = |weight| {
            canvas.begin(200, 40, 1.0, 0x000000);
            canvas.text("Bytewatch 0o8", (10.0, 20.0), Style(24.0, weight), 0xffffff, Align::Left);
            canvas.pixels.iter().map(|p| p & 0xff).sum::<u32>() as f32
        };
        let ratio = ink(Weight::Bold) / ink(Weight::Regular);
        assert!((1.15..1.6).contains(&ratio), "{ratio}");
    }

    #[test]
    fn images_are_averaged_and_clipped() {
        let mut canvas = Canvas::new(Font::system().expect("a system font"), None);
        canvas.begin(4, 2, 1.0, 0x000000);
        canvas.clip(Rect::new(0.0, 0.0, 4.0, 1.0));
        let (white, clear) = ([255; 4], [0; 4]);
        let image = Image { width: 4, height: 2, pixels: [[white, white, white, clear]; 2].concat() };
        canvas.image(Rect::new(1.0, 0.0, 2.0, 2.0), &image);
        assert_eq!(canvas.pixels[..2], [0x000000, 0xffffff]);
        assert!((0x7f7f7f..=0x808080).contains(&canvas.pixels[2]));
        assert_eq!(canvas.pixels[4..], [0; 4]); // Outside the clip.
    }

    fn canvas(scale: f32) -> Canvas {
        let mut c = Canvas::new(Font::system().expect("a system font"), None);
        c.begin(40, 40, scale, 0);
        c
    }

    #[test]
    fn blend_hits_both_ends() {
        assert_eq!(blend(0x123456, 0xffffff, 0.0), 0x123456);
        assert_eq!(blend(0x123456, 0xabcdef, 1.0), 0xabcdef);
    }

    #[test]
    fn drawing_outside_the_canvas_is_clipped() {
        let mut c = canvas(1.0);
        c.rect(Rect::new(-10.0, -10.0, 500.0, 500.0), 0xffffff, 1.0);
        c.circle((0.0, 0.0), 30.0, 0xff0000);
        c.text("Wide text that leaves the canvas", (-20.0, 39.0), 30.0, 0, Align::Left);
        c.polyline(&[(-50.0, -50.0), (90.0, 90.0)], 2.0, 0x00ff00);
        assert_eq!(c.pixels.len(), 1600);
    }

    #[test]
    fn clip_limits_shapes() {
        let mut c = canvas(1.0);
        c.clip(Rect::new(10.0, 10.0, 5.0, 5.0));
        c.rect(Rect::new(0.0, 0.0, 40.0, 40.0), 0xffffff, 1.0);
        assert_eq!(c.pixels.iter().filter(|p| **p != 0).count(), 25);
    }

    #[test]
    fn hairlines_survive_small_scales() {
        let mut c = canvas(0.25);
        c.rect(Rect::new(0.0, 8.0, 100.0, 1.0), 0xffffff, 1.0);
        assert!(c.pixels.iter().any(|p| *p != 0));
    }

    #[test]
    fn elide_fits_the_requested_width() {
        let c = canvas(1.0);
        let text = c.elide("A very long application name", 13.0, 80.0);
        assert!(text.ends_with('…') && c.text_width(&text, 13.0) <= 80.0);
        assert_eq!(c.elide("curl", 13.0, 80.0), "curl");
        assert_eq!(c.elide("curl", 13.0, 1.0), "");
    }

    #[test]
    fn long_text_is_broken_into_lines() {
        let c = canvas(1.0);
        let lines = c.wrap("one two three four", 13.0, 60.0);
        assert!(lines.len() > 1 && lines.iter().all(|line| c.text_width(line, 13.0) <= 60.0));
        assert_eq!(lines.join(" "), "one two three four");
        assert_eq!(c.wrap("", 13.0, 60.0), [""]);
    }

    #[test]
    fn a_mirrored_canvas_swaps_the_sides() {
        let mut c = canvas(2.0);
        let ink = |c: &Canvas| {
            let columns = c.pixels.iter().enumerate().filter(|(_, p)| **p != 0).map(|(i, _)| i % c.width);
            (columns.clone().min(), columns.max())
        };
        c.mirror = true;
        c.rect(Rect::new(1.0, 1.0, 4.0, 4.0), 0xffffff, 1.0);
        assert_eq!(ink(&c), (Some(30), Some(37)));
        c.begin(40, 40, 2.0, 0);
        c.mirror = true;
        c.text("H", (0.0, 10.0), 10.0, 0xffffff, Align::Left);
        assert!(ink(&c).0 > Some(20));
    }

    #[test]
    fn the_system_draws_what_we_cannot() {
        fn draw(_: &str, size: f32, _: Weight, rtl: bool) -> Option<Drawn> {
            let coverage = Coverage { left: 0, top: -2, width: 3, values: vec![1.0; 6] };
            Some(Drawn { coverage, advance: size * if rtl { 2.0 } else { 1.0 } })
        }
        let mut c = Canvas::new(Font::system().expect("a system font"), None);
        c.begin(40, 40, 2.0, 0);
        assert!(!c.can_draw("مرحبا") && c.can_draw("Türkçe"));
        c.draw_text = Some(draw);
        assert!(c.can_draw("مرحبا"));
        assert_eq!(c.text_width("مرحبا", 10.0), 10.0);
        c.text("مرحبا", (10.0, 10.0), 10.0, 0xffffff, Align::Left);
        assert_eq!(c.pixels.iter().filter(|p| **p != 0).count(), 6);
    }
}
