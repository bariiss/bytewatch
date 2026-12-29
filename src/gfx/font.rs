//! A minimal TrueType reader: character map, metrics and glyph outlines.
//!
//! Font files are untrusted input, so every read is bounds-checked and a broken
//! glyph simply draws nothing.

use super::raster::Point;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Font {
    data: Vec<u8>,
    glyf: usize,
    loca: usize,
    hmtx: usize,
    cmap: usize,
    long_loca: bool,
    glyph_count: u16,
    metric_count: u16,
    units_per_em: f32,
    pub cap_height: f32,
    digit_advance: f32,
}

/// How much an edge moves in bold text, for a font size of 1.
pub const BOLD: f32 = 0.014;

impl Font {
    /// Loads the interface font of the running system.
    pub fn system() -> Option<Self> {
        candidates().iter().find_map(|path| Self::parse(std::fs::read(path).ok()?))
    }

    pub fn parse(data: Vec<u8>) -> Option<Self> {
        let start = if data.get(..4)? == b"ttcf" { u32_at(&data, 12)? as usize } else { 0 };
        let table = |tag: &[u8; 4]| {
            let count = usize::from(u16_at(&data, start + 4)?);
            (0..count).map(|i| start + 12 + i * 16).find_map(|record| {
                (data.get(record..record + 4)? == tag).then(|| u32_at(&data, record + 8))?
            })
        };
        let (head, maxp, hhea) =
            (table(b"head")? as usize, table(b"maxp")? as usize, table(b"hhea")? as usize);
        let mut font = Self {
            glyf: table(b"glyf")? as usize,
            loca: table(b"loca")? as usize,
            hmtx: table(b"hmtx")? as usize,
            cmap: character_map(&data, table(b"cmap")? as usize)?,
            long_loca: u16_at(&data, head + 50)? != 0,
            glyph_count: u16_at(&data, maxp + 4)?,
            metric_count: u16_at(&data, hhea + 34)?.max(1),
            units_per_em: f32::from(u16_at(&data, head + 18)?.max(1)),
            cap_height: 0.7,
            digit_advance: 0.0,
            data,
        };
        let top = font.outlines(font.glyph('H')).iter().flatten().map(|p| -p.1).fold(0.0, f32::max);
        if top <= 0.0 {
            return None; // No usable Latin outlines, for example a symbol font.
        }
        font.cap_height = top;
        font.digit_advance = ('0'..='9').map(|c| font.raw_advance(font.glyph(c))).fold(0.0, f32::max);
        Some(font)
    }

    pub fn glyph(&self, c: char) -> u16 {
        lookup(&self.data, self.cmap, c as u32).unwrap_or(0)
    }

    /// Horizontal advance and extra left offset for a font size of 1. Digits all
    /// share one width so live numbers do not wobble.
    pub fn advance(&self, c: char) -> (f32, f32) {
        let raw = self.raw_advance(self.glyph(c));
        if c.is_ascii_digit() { (self.digit_advance, (self.digit_advance - raw) / 2.0) } else { (raw, 0.0) }
    }

    fn raw_advance(&self, glyph: u16) -> f32 {
        let index = usize::from(glyph.min(self.metric_count - 1));
        f32::from(u16_at(&self.data, self.hmtx + index * 4).unwrap_or(0)) / self.units_per_em
    }

    /// Flattened outlines for a font size of 1, with y pointing down.
    pub fn outlines(&self, glyph: u16) -> Vec<Vec<Point>> {
        let mut out = Vec::new();
        // A broken glyph keeps whatever was read before the error.
        let _ = self.collect(glyph, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0, &mut out);
        for point in out.iter_mut().flatten() {
            *point = (point.0 / self.units_per_em, -point.1 / self.units_per_em);
        }
        out
    }

    /// `outlines`, but bolder. Every edge moves outwards by `BOLD`.
    pub fn bold_outlines(&self, glyph: u16) -> Vec<Vec<Point>> {
        let mut out = self.outlines(glyph);
        let area = |outline: &Vec<Point>| {
            let next = outline.iter().cycle().skip(1);
            outline.iter().zip(next).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum::<f32>()
        };
        // Holes run the other way round, so one direction works for both.
        let outwards = out.iter().map(area).sum::<f32>().signum() * BOLD;
        for outline in &mut out {
            outline.dedup_by(|a, b| (a.0 - b.0).hypot(a.1 - b.1) < 1e-4);
            if outline.len() > 2 && outline.first() == outline.last() {
                outline.pop();
            }
            let count = outline.len();
            let direction = |from: Point, to: Point| {
                let length = (to.0 - from.0).hypot(to.1 - from.1).max(1e-6);
                ((to.0 - from.0) / length, (to.1 - from.1) / length)
            };
            *outline = (0..count)
                .map(|i| {
                    let at = outline[i];
                    let before = direction(outline[(i + count - 1) % count], at);
                    let after = direction(at, outline[(i + 1) % count]);
                    // Sharp corners would otherwise grow long spikes.
                    let reach = outwards / (1.0 + before.0 * after.0 + before.1 * after.1).max(0.5);
                    (at.0 + (before.1 + after.1) * reach, at.1 - (before.0 + after.0) * reach)
                })
                .collect();
        }
        out
    }

    fn collect(&self, glyph: u16, m: [f32; 6], depth: u8, out: &mut Vec<Vec<Point>>) -> Option<()> {
        if glyph >= self.glyph_count || depth > 5 {
            return None;
        }
        let d = &self.data;
        let offset = |i: usize| {
            if self.long_loca {
                u32_at(d, self.loca + i * 4).map(|v| v as usize)
            } else {
                u16_at(d, self.loca + i * 2).map(|v| usize::from(v) * 2)
            }
        };
        let (start, end) = (offset(usize::from(glyph))?, offset(usize::from(glyph) + 1)?);
        if start >= end {
            return Some(()); // Blank glyph such as a space.
        }
        let at = self.glyf + start;
        let contours = i16_at(d, at)?;
        if contours >= 0 {
            self.simple(at + 10, contours as usize, m, out)
        } else {
            self.composite(at + 10, m, depth, out)
        }
    }

    fn simple(&self, at: usize, contours: usize, m: [f32; 6], out: &mut Vec<Vec<Point>>) -> Option<()> {
        let d = &self.data;
        let ends: Vec<usize> =
            (0..contours).map(|i| u16_at(d, at + i * 2).map(usize::from)).collect::<Option<_>>()?;
        let count = ends.last().map_or_default(|e| e + 1);
        let mut at = at + contours * 2;
        at += 2 + usize::from(u16_at(d, at)?); // Skip hinting instructions.

        let mut flags = Vec::with_capacity(count);
        while flags.len() < count {
            let flag = *d.get(at)?;
            at += 1;
            flags.push(flag);
            if flag & 8 != 0 {
                let repeat = usize::from(*d.get(at)?).min(count - flags.len());
                at += 1;
                flags.extend(std::iter::repeat_n(flag, repeat));
            }
        }
        let mut axis = |short: u8, same: u8| {
            let mut value = 0i32;
            let mut values = Vec::with_capacity(count);
            for flag in &flags {
                if flag & short != 0 {
                    let delta = i32::from(*d.get(at)?);
                    at += 1;
                    value += if flag & same != 0 { delta } else { -delta };
                } else if flag & same == 0 {
                    value += i32::from(i16_at(d, at)?);
                    at += 2;
                }
                values.push(value as f32);
            }
            Some(values)
        };
        let (xs, ys) = (axis(2, 16)?, axis(4, 32)?);
        let points: Vec<(Point, bool)> = (0..count)
            .map(|i| {
                let (x, y) = (xs[i], ys[i]);
                ((m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]), flags[i] & 1 != 0)
            })
            .collect();
        let mut first = 0;
        for end in ends {
            if let Some(contour) = points.get(first..=end) {
                out.push(flatten(contour));
            }
            first = end + 1;
        }
        Some(())
    }

    fn composite(&self, mut at: usize, m: [f32; 6], depth: u8, out: &mut Vec<Vec<Point>>) -> Option<()> {
        let d = &self.data;
        let fixed = |at: usize| i16_at(d, at).map(|v| f32::from(v) / 16384.0);
        loop {
            let (flags, glyph) = (u16_at(d, at)?, u16_at(d, at + 2)?);
            at += 4;
            let (dx, dy) = if flags & 1 != 0 {
                at += 4;
                (f32::from(i16_at(d, at - 4)?), f32::from(i16_at(d, at - 2)?))
            } else {
                at += 2;
                (f32::from(d.get(at - 2)?.cast_signed()), f32::from(d.get(at - 1)?.cast_signed()))
            };
            // Offsets may also be point numbers to align; that rare form is ignored.
            let (dx, dy) = if flags & 2 != 0 { (dx, dy) } else { (0.0, 0.0) };
            let mut t = [1.0, 0.0, 0.0, 1.0];
            if flags & 0x08 != 0 {
                t = [fixed(at)?, 0.0, 0.0, fixed(at)?];
                at += 2;
            } else if flags & 0x40 != 0 {
                t = [fixed(at)?, 0.0, 0.0, fixed(at + 2)?];
                at += 4;
            } else if flags & 0x80 != 0 {
                t = [fixed(at)?, fixed(at + 2)?, fixed(at + 4)?, fixed(at + 6)?];
                at += 8;
            }
            let child = [
                m[0] * t[0] + m[2] * t[1],
                m[1] * t[0] + m[3] * t[1],
                m[0] * t[2] + m[2] * t[3],
                m[1] * t[2] + m[3] * t[3],
                m[0] * dx + m[2] * dy + m[4],
                m[1] * dx + m[3] * dy + m[5],
            ];
            self.collect(glyph, child, depth + 1, out)?;
            if flags & 0x20 == 0 {
                return Some(());
            }
        }
    }
}

/// Converts quadratic curves (on-curve and control points) to line segments.
fn flatten(points: &[(Point, bool)]) -> Vec<Point> {
    const STEPS: u8 = 6;
    let mid = |a: Point, b: Point| ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
    let Some(&(first, first_on)) = points.first() else { return Vec::new() };
    let last = points[points.len() - 1];
    let start = match (first_on, last.1) {
        (true, _) => first,
        (false, true) => last.0,
        (false, false) => mid(first, last.0),
    };
    let mut out = vec![start];
    let mut current = start;
    let mut control: Option<Point> = None;
    let mut curve = |from: Point, c: Point, to: Point| {
        for step in 1..=STEPS {
            let t = f32::from(step) / f32::from(STEPS);
            let u = 1.0 - t;
            out.push((
                u * u * from.0 + 2.0 * u * t * c.0 + t * t * to.0,
                u * u * from.1 + 2.0 * u * t * c.1 + t * t * to.1,
            ));
        }
    };
    // Straight lines are curves whose control point sits on the line.
    for &(point, on) in points.iter().skip(usize::from(first_on)).chain([&(start, true)]) {
        match (control, on) {
            (None, true) => {
                curve(current, mid(current, point), point);
                current = point;
            }
            (None, false) => control = Some(point),
            (Some(c), true) => {
                curve(current, c, point);
                current = point;
                control = None;
            }
            (Some(c), false) => {
                let between = mid(c, point);
                curve(current, c, between);
                current = between;
                control = Some(point);
            }
        }
    }
    out
}

/// Finds the best Unicode subtable (format 12, then format 4).
fn character_map(data: &[u8], cmap: usize) -> Option<usize> {
    let count = usize::from(u16_at(data, cmap + 2)?);
    let tables = || {
        (0..count).filter_map(|i| {
            let record = cmap + 4 + i * 8;
            let (platform, encoding) = (u16_at(data, record)?, u16_at(data, record + 2)?);
            let unicode = platform == 0 && encoding != 5 || platform == 3 && matches!(encoding, 1 | 10);
            unicode.then(|| Some(cmap + u32_at(data, record + 4)? as usize))?
        })
    };
    let with_format = |format| tables().find(|&at| u16_at(data, at) == Some(format));
    with_format(12).or_else(|| with_format(4))
}

fn lookup(d: &[u8], at: usize, code: u32) -> Option<u16> {
    if u16_at(d, at)? == 12 {
        let (mut low, mut high) = (0usize, u32_at(d, at + 12)? as usize);
        while low < high {
            let middle = usize::midpoint(low, high);
            let group = at + 16 + middle * 12;
            let (start, end) = (u32_at(d, group)?, u32_at(d, group + 4)?);
            if code < start {
                high = middle;
            } else if code > end {
                low = middle + 1;
            } else {
                return u16::try_from(u32_at(d, group + 8)?.checked_add(code - start)?).ok();
            }
        }
        return None;
    }
    let code = u16::try_from(code).ok()?;
    let doubled = usize::from(u16_at(d, at + 6)?);
    let (ends, starts) = (at + 14, at + 16 + doubled);
    let segment = (0..doubled).step_by(2).find(|&s| u16_at(d, ends + s).is_some_and(|end| end >= code))?;
    let start = u16_at(d, starts + segment)?;
    if code < start {
        return None;
    }
    let delta = u16_at(d, starts + doubled + segment)?;
    let range_at = starts + doubled * 2 + segment;
    let range = usize::from(u16_at(d, range_at)?);
    if range == 0 {
        return Some(code.wrapping_add(delta));
    }
    let glyph = u16_at(d, range_at + range + usize::from(code - start) * 2)?;
    (glyph != 0).then(|| glyph.wrapping_add(delta))
}

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn i16_at(d: &[u8], at: usize) -> Option<i16> {
    u16_at(d, at).map(u16::cast_signed)
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

#[cfg(target_os = "macos")]
fn candidates() -> Vec<PathBuf> {
    ["SFNS.ttf", "Supplemental/Arial.ttf", "Geneva.ttf"]
        .iter()
        .map(|name| Path::new("/System/Library/Fonts").join(name))
        .collect()
}

#[cfg(windows)]
fn candidates() -> Vec<PathBuf> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    ["segoeui.ttf", "arial.ttf", "tahoma.ttf"]
        .iter()
        .map(|name| Path::new(&root).join("Fonts").join(name))
        .collect()
}

/// Linux has no fixed font location: collect every `.ttf` and put well-known
/// interface fonts first.
#[cfg(target_os = "linux")]
fn candidates() -> Vec<PathBuf> {
    const PREFERRED: [&str; 8] = [
        "NotoSans-Regular",
        "Ubuntu-R",
        "DejaVuSans",
        "LiberationSans-Regular",
        "OpenSans-Regular",
        "Roboto-Regular",
        "FreeSans",
        "Arial",
    ];
    fn walk(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() && depth < 6 {
                walk(&path, depth + 1, out);
            } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ttf")) {
                out.push(path);
            }
        }
    }
    let mut roots = vec![PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts")];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(Path::new(&home).join(".local/share/fonts"));
        roots.push(Path::new(&home).join(".fonts"));
    }
    let mut found = Vec::new();
    roots.iter().for_each(|root| walk(root, 0, &mut found));
    found.sort_by_key(|path| {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let rank = PREFERRED.iter().position(|p| *p == stem).unwrap_or(PREFERRED.len());
        (rank, !stem.contains("Regular"), stem)
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_font_has_latin_and_turkish_letters() {
        let font = Font::system().expect("a system font");
        assert!((0.5..0.9).contains(&font.cap_height));
        for c in "AgşĞıİ0/".chars() {
            assert_ne!(font.glyph(c), 0, "missing {c}");
            assert!(!font.outlines(font.glyph(c)).is_empty(), "blank {c}");
        }
        assert!(font.outlines(font.glyph(' ')).is_empty());
    }

    #[test]
    fn digits_share_one_width() {
        let font = Font::system().expect("a system font");
        let width = font.advance('0').0;
        assert!(('1'..='9').all(|c| font.advance(c).0 == width));
    }

    #[test]
    fn broken_files_are_rejected_without_panicking() {
        assert!(Font::parse(Vec::new()).is_none());
        assert!(Font::parse(vec![0xff; 4096]).is_none());
        let good = candidates().iter().find_map(|p| std::fs::read(p).ok()).expect("a font file");
        for cut in [10, 300, 5_000, good.len() / 2] {
            if let Some(font) = Font::parse(good[..cut.min(good.len())].to_vec()) {
                (0..200).for_each(|g| drop(font.outlines(g)));
            }
        }
    }

    #[test]
    fn flattening_closes_all_control_point_contours() {
        let ring = [((0.0, 0.0), false), ((2.0, 0.0), false), ((2.0, 2.0), false), ((0.0, 2.0), false)];
        let points = flatten(&ring);
        assert_eq!(points.first(), points.last());
        assert!(points.len() > 8);
    }
}
