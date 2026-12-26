//! Renders the logo to a PNG file, or to a resource file that gives
//! `bytewatch.exe` its icon.
//!
//! Usage: cargo run --example icon -- out.png [SIZE]
//!        cargo run --example icon -- packaging/windows/icon.res

use bytewatch::gfx::{Font, png};
use bytewatch::platform::app_icon;
use bytewatch::ui::App;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "icon.png".into());
    let mut app = App::new(Font::system().expect("no usable TrueType font found"), app_icon);
    let mut image = |size: u8| encode(&mut app, usize::from(size));
    let data = if path.ends_with(".res") {
        resources(&[16, 24, 32, 48, 64, 128].map(|size| (size, image(size))))
    } else {
        let size = args.next().map_or(1024, |s| s.parse().expect("size must be a number"));
        encode(&mut app, size)
    };
    std::fs::write(&path, data).expect("could not write");
}

fn encode(app: &mut App, size: usize) -> Vec<u8> {
    png::encode(size as u32, size as u32, app.icon(size).pixels.as_flattened())
}

/// A compiled Windows resource file (.res) with one icon in several sizes.
fn resources(images: &[(u8, Vec<u8>)]) -> Vec<u8> {
    const ICON: u16 = 3;
    const GROUP_ICON: u16 = 14;
    let mut file = Vec::new();
    entry(&mut file, 0, 0, &[]); // Marks the 32-bit format.
    let mut group = Vec::new();
    for part in [0, 1, images.len() as u16] {
        group.extend(u16::to_le_bytes(part));
    }
    for (id, (size, data)) in (1u16..).zip(images) {
        entry(&mut file, ICON, id, data);
        group.extend([*size, *size, 0, 0, 1, 0, 32, 0]); // One plane, 32 bits per pixel
        group.extend((data.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    entry(&mut file, GROUP_ICON, 1, &group);
    file
}

fn entry(file: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    const HEADER: u32 = 32;
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(HEADER.to_le_bytes());
    // 0xffff says that a number follows instead of a text.
    for part in [0xffff, kind, 0xffff, name] {
        file.extend(u16::to_le_bytes(part));
    }
    file.extend([0; 16]); // Versions, language and flags
    file.extend(data);
    file.resize(file.len().next_multiple_of(4), 0);
}
