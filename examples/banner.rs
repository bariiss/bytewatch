//! Renders the picture that GitHub shows for links to the repository.
//!
//! Usage: cargo run --example banner -- docs/social-preview.png

use bytewatch::gfx::{Align, Canvas, Font, Style, Weight, png};
use bytewatch::ui::icon;

const SIZE: (usize, usize) = (1280, 640);
const DOWNLOAD: u32 = 0x3d95f5;
const UPLOAD: u32 = 0xf0702c;

fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| "banner.png".into());
    let mut canvas = Canvas::new(Font::system().expect("no usable TrueType font found"), None);
    canvas.begin(SIZE.0, SIZE.1, 1.0, 0x15181e);

    // The same mirrored chart as in the app.
    let zero = 506.0;
    for (side, color, speed) in [(-1.0, DOWNLOAD, 1.0f32), (0.62, UPLOAD, 1.4)] {
        let mut level = 0.4;
        let points: Vec<_> = (0..=128u8)
            .map(|step| {
                // Peaks that start at once and fade, as when pages load.
                let x = f32::from(step);
                let chance = ((x * 12.9898 * speed).sin() * 43758.547).fract().abs();
                level = if chance > 0.87 { chance } else { level * 0.7 + chance * 0.13 };
                (x * 10.0, zero + side * (6.0 + level * 105.0))
            })
            .collect();
        let mut area = points.clone();
        area.extend([(1280.0, zero), (0.0, zero)]);
        canvas.gradient(area, color, (zero, 0.08), (zero + side * 110.0, 0.55));
        canvas.polyline(&points, 2.5, color);
    }

    icon::draw(&mut canvas, (104.0, 88.0), 290.0, 1.0);
    canvas.text("Bytewatch", (420.0, 200.0), Style(92.0, Weight::Bold), 0xf1f3f6, Align::Left);
    let line = "See which apps are using your network, live.";
    canvas.text(line, (424.0, 282.0), 32.0, 0x9aa2b1, Align::Left);

    let pixels: Vec<u8> =
        canvas.pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
    let data = png::encode(SIZE.0 as u32, SIZE.1 as u32, &pixels);
    std::fs::write(&path, data).expect("could not write");
}
