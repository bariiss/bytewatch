//! The logo, and the speeds in the menu bar.

use crate::gfx::{Align, Canvas, Color, Image, Rect, rounded};
use crate::model::Rate;
use crate::units;

const TILE: Color = 0x10131a;
const LIGHT: Color = 0x566178;
const DOWNLOAD: Color = 0x3d95f5;
const UPLOAD: Color = 0xf0702c;
const WHITE: Color = 0xf6f8fb;

/// An eye that watches the network. Its lids are the chart of the app, download
/// above and upload below, in eight bars: the bits of a byte.
pub fn draw(canvas: &mut Canvas, (x, y): (f32, f32), size: f32, scale: f32) {
    // Designed on a grid of 1024 units.
    let unit = size / 1024.0;
    let at = |px: f32, py: f32| (x + px * unit, y + py * unit);
    let (left, top) = at(100.0, 100.0);
    let tile = rounded(Rect::new(left, top, 824.0 * unit, 824.0 * unit), 186.0 * unit);
    canvas.polygon(tile.clone(), TILE, 1.0);
    canvas.gradient(tile, LIGHT, (top, 0.34), (top + 824.0 * unit, 0.0));

    // Eight bars need some pixels. Small icons get lids of one piece.
    let iris = if size * scale < 40.0 {
        for (side, color) in [(-1.0, DOWNLOAD), (1.0, UPLOAD)] {
            let lid = (0..=32u8).map(|step| {
                let across = f32::from(step) / 16.0 - 1.0;
                at(512.0 + across * 372.0, 512.0 + side * 262.0 * (1.0 - across * across))
            });
            canvas.polygon(lid.collect(), color, 1.0);
        }
        canvas.circle(at(512.0, 512.0), 186.0 * unit, TILE);
        134.0
    } else {
        const WIDTH: f32 = 60.0;
        const FREE: f32 = 150.0; // around the iris
        for bar in 0..8u8 {
            let across = (f32::from(bar) - 3.5) * 92.0;
            let lid = 292.0 * (1.0 - (across / 392.0).powi(2));
            let near = (FREE * FREE - (across.abs() - WIDTH / 2.0).max(0.0).powi(2)).max(0.0).sqrt();
            for (side, height, color) in [(-1.0, lid, DOWNLOAD), (1.0, lid * 0.86, UPLOAD)] {
                let from = near.max(10.0);
                let length = (height - from).max(WIDTH);
                let (x, y) = at(
                    512.0 + across - WIDTH / 2.0,
                    512.0 + side * from - if side < 0.0 { length } else { 0.0 },
                );
                let area = Rect::new(x, y, WIDTH * unit, length * unit);
                canvas.rounded_rect(area, area.w / 2.0, color, 1.0);
            }
        }
        114.0
    };
    canvas.circle(at(512.0, 512.0), iris * unit, WHITE);
    canvas.circle(at(512.0, 512.0), iris * 0.53 * unit, TILE);
    canvas.circle(at(512.0 + iris * 0.2, 512.0 - iris * 0.2), iris * 0.17 * unit, WHITE);
}

pub fn image(canvas: &mut Canvas, size: usize) -> Image {
    canvas.cutout((size, size), 1.0, |canvas| draw(canvas, (0.0, 0.0), size as f32, 1.0))
}

/// Upload above download, black on transparent. The size never changes, so the
/// other items in the menu bar stay where they are.
pub fn status(canvas: &mut Canvas, rate: Rate, scale: f32) -> Image {
    const WIDTH: f32 = 58.0;
    const HEIGHT: f32 = 22.0;
    const BLACK: Color = 0x000000;
    let size = ((WIDTH * scale) as usize, (HEIGHT * scale) as usize);
    canvas.cutout(size, scale, |canvas| {
        for (y, tip, value) in [(6.0, -2.5, rate.tx), (16.0, 2.5, rate.rx)] {
            canvas.polygon(vec![(1.0, y - tip), (7.0, y - tip), (4.0, y + tip)], BLACK, 1.0);
            canvas.text(&units::rate(value), (WIDTH - 1.0, y), 9.0, BLACK, Align::Right);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Font;

    #[test]
    fn images_have_transparent_corners() {
        let mut canvas = Canvas::new(Font::system().expect("a system font"));
        for size in [16, 32, 64, 256] {
            let logo = image(&mut canvas, size);
            assert_eq!(logo.pixels[0], [0; 4]);
            let middle = logo.pixels[size * size / 2 + size / 2];
            assert!(middle[3] == 255 && middle[0] < 0x60, "{size}: {middle:?}");
        }
        let status = status(&mut canvas, Rate { rx: 1.2e6, tx: 999e3 }, 2.0);
        assert_eq!((status.width, status.height), (116, 44));
        assert!(status.pixels.iter().all(|p| p[..3] == [0; 3]));
        assert!(status.pixels.iter().any(|p| p[3] == 255) && status.pixels[0][3] == 0);
    }
}
