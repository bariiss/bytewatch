//! A display-only reference layer. Cable geometry is never used to infer hops.
use super::{BOTTOM_LATITUDE, TOP_LATITUDE};
use crate::json::{self, Value};
use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

type Point = (f32, f32);
pub(crate) type Edge = (Point, Point);

fn project(x: f32, y: f32) -> Option<Point> {
    if !(-180.0..=180.).contains(&x) || !(-90.0..=90.).contains(&y) {
        return None;
    }
    Some(((x + 180.) / 360., (TOP_LATITUDE - y) / (TOP_LATITUDE - BOTTOM_LATITUDE)))
}

pub(crate) static BASE: LazyLock<Vec<Edge>> = LazyLock::new(|| {
    include_bytes!("../../data/fiber.bin")
        .chunks_exact(8)
        .filter_map(|edge| {
            let n = |i: usize| f32::from(i16::from_le_bytes([edge[i], edge[i + 1]])) / 10.;
            Some((project(n(0), n(2))?, project(n(4), n(6))?))
        })
        .collect()
});

/// Local opt-in GeoJSON. Ignore attributes, URLs and non-line features.
fn lines(text: &str) -> Option<Vec<Edge>> {
    let json = json::parse(text)?;
    if json.get("type")?.text()? != "FeatureCollection" {
        return None;
    }
    let mut edges = Vec::new();
    for feature in json.get("features")?.list() {
        let Some(geometry) = feature.get("geometry") else { continue };
        let Some(points) = geometry.get("coordinates") else { continue };
        let lines = match geometry.get("type")?.text()? {
            "LineString" => std::slice::from_ref(points),
            "MultiLineString" => points.list(),
            _ => continue,
        };
        for line in lines {
            let mut prev: Option<Point> = None;
            for p in line.list() {
                let [Value::Number(x), Value::Number(y), ..] = p.list() else {
                    return None;
                };
                let point = project(*x as f32, *y as f32)?;
                if let Some(start) = prev
                    && (start.0 - point.0).abs() < 0.5
                    && start != point
                {
                    if edges.len() >= 60_000 {
                        return None;
                    }
                    edges.push((start, point));
                }
                prev = Some(point);
            }
        }
    }
    (!edges.is_empty()).then_some(edges)
}

pub(crate) fn load(folder: &Path) -> Option<Vec<Edge>> {
    const MAX: u64 = 2 * 1024 * 1024;
    let path = folder.join("fiber.geojson");
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        other => other.ok()?,
    };
    if !meta.is_file() || meta.len() > MAX {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(MAX + 1).read_to_string(&mut text).ok()?;
    if text.len() as u64 > MAX {
        return None;
    }
    lines(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fiber_is_regional_and_optional_lines_never_jump_across_the_dateline() {
        assert!(!BASE.is_empty());
        let data = r#"{"type":"FeatureCollection","features":[{"geometry":{"type":"MultiLineString","coordinates":[[[1,2],[2,3],[3,4]],[[179,0],[-179,1]]]}},{"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#;
        assert_eq!(lines(data).unwrap().len(), 3);
        assert!(lines(&data.replace("1,2", "400,2")).is_none());
        assert!(lines(&data.replace("1,2", "1")).is_none());
        assert!(lines("{}").is_none());
    }
}
