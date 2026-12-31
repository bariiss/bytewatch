//! Shapes of countries and where their names sit on the world map.
//!
//! Written by `examples/pack.rs` from Natural Earth. Points are stored in a
//! linear projection between `BOTTOM_LATITUDE` and `TOP_LATITUDE`: x runs
//! from west to east and y from north to south, both from 0 to 1.
//!
//! `world.bin` starts with "BWM1" and a count of shapes. Each shape has a
//! two-letter code (or two zero bytes when it is only land), a count of rings,
//! and each ring a count of points, each point an x and a y as little-endian
//! 16-bit numbers. A count of labelled countries follows, each with its code,
//! x and y.

use super::flags::Country;
use std::sync::LazyLock;

/// Latitudes covered by the map, in degrees.
pub const TOP_LATITUDE: f32 = 84.0;
pub const BOTTOM_LATITUDE: f32 = -58.0;
/// Width divided by height of the projected world.
pub const ASPECT: f32 = 360.0 / (TOP_LATITUDE - BOTTOM_LATITUDE);

static DATA: &[u8] = include_bytes!("../../data/world.bin");
static WORLD: LazyLock<World> = LazyLock::new(|| read(DATA).unwrap_or_default());

/// One island or joined group of islands, belonging to a country or only land.
#[derive(Clone, Debug)]
pub struct Shape {
    pub code: Option<Country>,
    /// Outlines in unit coordinates.
    pub rings: Vec<Vec<(f32, f32)>>,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Shape {
    /// Whether a point in unit coordinates lies inside this shape.
    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        if x < self.left || x > self.right || y < self.top || y > self.bottom {
            return false;
        }
        // Even-odd across every ring: inside an outline, outside its holes.
        let mut inside = false;
        for ring in &self.rings {
            let Some(&last) = ring.last() else { continue };
            let mut from = last;
            for &to in ring {
                let crosses = (from.1 > y) != (to.1 > y)
                    && x < from.0 + (y - from.1) * (to.0 - from.0) / (to.1 - from.1);
                if crosses {
                    inside = !inside;
                }
                from = to;
            }
        }
        inside
    }
}

#[derive(Clone, Debug, Default)]
pub struct World {
    shapes: Vec<Shape>,
    /// Sorted by the two-letter code.
    centroids: Vec<([u8; 2], (f32, f32))>,
}

impl World {
    pub fn shapes(&self) -> &[Shape] {
        &self.shapes
    }

    pub fn shapes_of(&self, country: Country) -> impl Iterator<Item = &Shape> {
        self.shapes.iter().filter(move |shape| shape.code == Some(country))
    }

    /// Where the name of a country sits, in unit coordinates.
    pub fn centroid(&self, country: Country) -> Option<(f32, f32)> {
        let code = country.code().as_bytes();
        let at = self.centroids.binary_search_by_key(&code, |(code, _)| code).ok()?;
        Some(self.centroids[at].1)
    }

    /// The country under a point in unit coordinates, if any.
    pub fn country_at(&self, point: (f32, f32)) -> Option<Country> {
        self.shapes.iter().find(|shape| shape.contains(point)).and_then(|shape| shape.code)
    }
}

pub fn world() -> &'static World {
    &WORLD
}

fn take<'a>(rest: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    let (head, tail) = rest.split_at_checked(count)?;
    *rest = tail;
    Some(head)
}

fn read_u16(rest: &mut &[u8]) -> Option<u16> {
    let bytes: [u8; 2] = take(rest, 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read(data: &[u8]) -> Option<World> {
    let mut rest = data;
    if take(&mut rest, 4)? != b"BWM1" {
        return None;
    }
    let shape_count = usize::from(read_u16(&mut rest)?);
    let mut shapes = Vec::with_capacity(shape_count);
    for _ in 0..shape_count {
        let bytes: [u8; 2] = take(&mut rest, 2)?.try_into().ok()?;
        let code = (bytes != [0, 0]).then(|| Country::by_code(bytes)).flatten();
        let ring_count = usize::from(read_u16(&mut rest)?);
        let mut rings = Vec::with_capacity(ring_count);
        for _ in 0..ring_count {
            let point_count = usize::from(read_u16(&mut rest)?);
            let mut ring = Vec::with_capacity(point_count);
            for _ in 0..point_count {
                let x = f32::from(read_u16(&mut rest)?) / 65535.0;
                let y = f32::from(read_u16(&mut rest)?) / 65535.0;
                ring.push((x, y));
            }
            if ring.len() >= 3 {
                rings.push(ring);
            }
        }
        if rings.is_empty() {
            continue;
        }
        let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in rings.iter().flatten() {
            (left, right) = (left.min(x), right.max(x));
            (top, bottom) = (top.min(y), bottom.max(y));
        }
        shapes.push(Shape { code, rings, left, top, right, bottom });
    }
    let centroid_count = usize::from(read_u16(&mut rest)?);
    let mut centroids = Vec::with_capacity(centroid_count);
    for _ in 0..centroid_count {
        let code: [u8; 2] = take(&mut rest, 2)?.try_into().ok()?;
        let x = f32::from(read_u16(&mut rest)?) / 65535.0;
        let y = f32::from(read_u16(&mut rest)?) / 65535.0;
        centroids.push((code, (x, y)));
    }
    Some(World { shapes, centroids })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn country(code: &[u8; 2]) -> Country {
        Country::by_code(*code).expect("a known country")
    }

    #[test]
    fn every_region_has_shapes_and_a_label() {
        let world = world();
        assert!(world.shapes().len() > 150, "{}", world.shapes().len());
        let points: usize = world.shapes().iter().flat_map(|shape| &shape.rings).map(Vec::len).sum();
        assert!(points > 5000, "{points}");
        assert!((ASPECT - 2.53).abs() < 0.01);
        for code in [b"US", b"BR", b"FR", b"TR", b"JP", b"AU", b"ZA"] {
            let country = country(code);
            assert!(world.shapes_of(country).next().is_some(), "{code:?}");
            let (x, y) = world.centroid(country).expect("a label point");
            assert!((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y), "{code:?}: {x}, {y}");
        }
    }

    #[test]
    fn names_sit_inside_their_countries() {
        let world = world();
        for code in [b"US", b"BR", b"FR", b"TR", b"JP", b"AU", b"ZA", b"IN", b"CA"] {
            let country = country(code);
            let point = world.centroid(country).expect("a label point");
            assert!(world.shapes_of(country).any(|shape| shape.contains(point)), "{code:?}");
        }
    }

    #[test]
    fn open_sea_has_no_country() {
        let world = world();
        assert_eq!(world.country_at((0.13, 0.85)), None);
        assert_eq!(world.country_at((0.47, 0.97)), None);
    }
}
