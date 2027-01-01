//! The logo, and the speeds in the menu bar.

use crate::gfx::{Align, Canvas, Color, Image, Rect, rounded};
use crate::model::Rate;
use crate::units::Format;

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

/// What the menu bar shows.
#[derive(Clone, Copy, Debug)]
pub struct Status<'a> {
    /// A chart with no samples still takes the same space.
    pub samples: Option<&'a [(f64, crate::model::Sample)]>,
    pub rate: Option<Rate>,
    pub latency: Option<&'a str>,
    pub bars: Option<u8>,
    pub vpn: Option<bool>,
    /// Used part of the data limit, when it is worth a warning.
    pub warning: Option<&'a str>,
}

/// Upload above download, black on transparent. The width only depends on the
/// format, so the other items in the menu bar stay where they are.
pub fn status(canvas: &mut Canvas, status: Status<'_>, format: &Format, scale: f32) -> Image {
    const HEIGHT: f32 = 22.0;
    const BLACK: Color = 0x000000;
    canvas.begin(0, 0, scale, BLACK); // Sets the scale for measuring text.
    let longest = [1e3, 1e4, 1e5].map(|power| format.rate(8.88 * power));
    let speeds = longest.iter().map(|text| canvas.text_width(text, 9.0)).fold(0.0, f32::max) + 12.0;
    let main = if status.rate.is_some() {
        speeds.max(58.0)
    } else if status.samples.is_some() {
        0.
    } else {
        24.
    };
    let extra = status.warning.map_or_default(|text| canvas.text_width(text, 11.0) + 8.0);
    let chart = if status.samples.is_some() { 29. } else { 0. };
    let delay = if status.latency.is_some() { canvas.text_width("8888 ms", 10.) + 7. } else { 0. };
    let quality = if status.bars.is_some() { 17. } else { 0. };
    let vpn = if status.vpn.is_some() { canvas.text_width("VPN", 9.) + 8. } else { 0. };
    let width = (main + chart + delay + quality + vpn + extra).ceil();
    let size = ((width * scale) as usize, (HEIGHT * scale) as usize);
    canvas.cutout(size, scale, |canvas| {
        if let Some(text) = status.latency {
            canvas.text(text, (main + chart + delay - 1., HEIGHT / 2.), 10., BLACK, Align::Right);
        }
        if let Some(bars) = status.bars {
            let x = main + chart + delay + 4.;
            for i in 0..3 {
                let h = 4. + f32::from(i) * 4.;
                canvas.rect(
                    Rect::new(x + f32::from(i) * 4., 17. - h, 3., h),
                    BLACK,
                    if i < bars { 1. } else { 0.25 },
                );
            }
        }
        if let Some(active) = status.vpn {
            let right = main + chart + delay + quality + vpn - 1.;
            canvas.text(if active { "VPN" } else { "–" }, (right, HEIGHT / 2.), 9., BLACK, Align::Right);
        }
        if let Some(text) = status.warning {
            canvas.text(text, (width - 1.0, HEIGHT / 2.0), 11.0, BLACK, Align::Right);
        }
        if let Some(samples) = status.samples {
            let peak = samples.iter().map(|(_, s)| s.rate.rx.max(s.rate.tx)).fold(1., f64::max);
            let left = main + 4.;
            canvas.rect(Rect::new(left, 10.5, 24., 1.), BLACK, 0.4);
            for (age, sample) in samples {
                let x = left + 24. - (*age as f32 * 0.4).min(24.);
                let w = (sample.seconds as f32 * 0.4).min(x - left);
                let tx = (9. * sample.rate.tx / peak) as f32;
                let rx = (9. * sample.rate.rx / peak) as f32;
                canvas.rect(Rect::new(x - w, 10.5 - tx, w, tx), BLACK, 1.);
                canvas.rect(Rect::new(x - w, 11.5, w, rx), BLACK, 1.);
            }
        } else if status.rate.is_none() {
            eye(canvas, (12.0, HEIGHT / 2.0), BLACK);
        }
        let Some(rate) = status.rate else { return };
        for (y, tip, value) in [(6.0, -2.5, rate.tx), (16.0, 2.5, rate.rx)] {
            canvas.polygon(vec![(1.0, y - tip), (7.0, y - tip), (4.0, y + tip)], BLACK, 1.0);
            canvas.text(&format.rate(value), (main - 1.0, y), 9.0, BLACK, Align::Right);
        }
    })
}

/// The logo in one color.
fn eye(canvas: &mut Canvas, (x, y): (f32, f32), color: Color) {
    let lids = (0..=48u8).map(|step| {
        let turn = f32::from(step) / 48.0 * std::f32::consts::TAU;
        (x + turn.cos() * 9.0, y + turn.sin() * 5.5 * turn.sin().abs().powf(0.35))
    });
    canvas.polyline(&lids.collect::<Vec<_>>(), 1.7, color);
    canvas.circle((x, y), 2.9, color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Font;
    use crate::units::PLAIN;

    #[test]
    fn menu_metrics_do_not_move_the_menu_when_values_change() {
        let mut canvas = Canvas::new(Font::system().unwrap(), None);
        let mut draw = |latency, bars, vpn| {
            status(
                &mut canvas,
                Status {
                    rate: None,
                    samples: None,
                    warning: None,
                    latency: Some(latency),
                    bars: Some(bars),
                    vpn: Some(vpn),
                },
                &PLAIN,
                2.,
            )
        };
        let unknown = draw("– ms", 0, false);
        let active = draw("9999 ms", 3, true);
        assert_eq!(unknown.width, active.width);
        assert_ne!(unknown.pixels, active.pixels);
    }

    #[test]
    fn images_have_transparent_corners() {
        let mut canvas = Canvas::new(Font::system().expect("a system font"), None);
        for size in [16, 32, 64, 256] {
            let logo = image(&mut canvas, size);
            assert_eq!(logo.pixels[0], [0; 4]);
            let middle = logo.pixels[size * size / 2 + size / 2];
            assert!(middle[3] == 255 && middle[0] < 0x60, "{size}: {middle:?}");
        }
        let mut width = |rate, warning, chart: bool| {
            let status = status(
                &mut canvas,
                Status { rate, warning, samples: chart.then_some(&[]), latency: None, bars: None, vpn: None },
                &PLAIN,
                2.0,
            );
            assert_eq!(status.height, 44);
            assert!(status.pixels.iter().all(|p| p[..3] == [0; 3]));
            assert!(status.pixels.iter().any(|p| p[3] > 0) && status.pixels[0][3] == 0);
            status.width
        };
        let speeds = width(Some(Rate { rx: 1.2e6, tx: 999e3 }), None, true);
        assert_eq!(speeds, width(Some(Rate::default()), None, true));
        assert!(width(Some(Rate::default()), Some("92%"), true) > speeds);
        assert_eq!(width(None, None, false), 48);
        assert_eq!(width(None, None, true), 58);
        assert_eq!(width(Some(Rate::default()), None, false) + 58, speeds);
    }
}
