//! Renders the window with made-up traffic to a PNG file.
//!
//! Usage: cargo run --example preview -- out.png [light|dark] [WIDTHxHEIGHT] [apps|app|quality|app-quality|search|about]

use bytewatch::collect::{Notice, Update};
use bytewatch::gfx::{Font, png};
use bytewatch::model::{AppId, Owner, Protocol, Quality, Reading, Remote, Traffic, Usage};
use bytewatch::platform::app_icon;
use bytewatch::ui::{App, Event, Key};
use std::sync::Arc;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| "preview.png".into());
    let dark = args.next().is_none_or(|mode| mode != "light");
    let size = args.next().unwrap_or_else(|| "860x640".into());
    let (width, height): (usize, usize) = size
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .expect("size must look like 860x640");

    let view = args.next().unwrap_or_else(|| "apps".into());

    let mut app = App::new(Font::system().expect("no usable TrueType font found"), app_icon);
    // Name, what started it, download, upload, period of the wave.
    let profile: [(&str, &[&str], f64, f64, f64); 12] = [
        ("Safari", &[], 4.2e6, 1.6e5, 9.0),
        ("FaceTime", &[], 1.4e6, 1.1e6, 31.0),
        ("Photos", &[], 3.0e4, 2.3e6, 23.0),
        ("npm (node)", &["Terminal"], 2.6e6, 4.0e4, 47.0),
        ("Music", &[], 3.2e5, 6.0e3, 7.0),
        ("git", &["Terminal"], 2.4e5, 3.0e3, 13.0),
        ("curl", &["install.sh", "Terminal"], 9.0e4, 5.0e3, 5.0),
        ("Xcode", &[], 1.2e4, 8.0e3, 17.0),
        ("Mail", &[], 900.0, 300.0, 11.0),
        ("sshd", &[], 600.0, 1.0e3, 3.0),
        ("Maps", &[], 90.0, 90.0, 19.0),
        ("Printer", &[], 1.0, 0.0, 2.0),
    ];
    // Well-known public services, for the look of the connection list.
    let remotes =
        ["1.1.1.1", "8.8.8.8", "193.140.0.1", "2001:67c:2e8:22::c100:68b", "192.168.1.20", "133.11.0.1"].map(
            |address| Remote {
                address: address.parse().expect("a valid address"),
                port: 443,
                protocol: Protocol::Tcp,
            },
        );
    for second in 0..120 {
        let mut total = Traffic::default();
        let mut apps = Vec::new();
        for (i, (name, via, rx, tx, period)) in profile.iter().enumerate() {
            let phase = f64::from(second) / period + i as f64;
            let wave = (phase.sin() * 0.5 + 0.5).powi(2) + 0.1 * (phase * 5.3).cos().abs();
            let delta = Traffic { rx: (rx * wave) as u64, tx: (tx * wave) as u64 };
            total += delta;
            let via = via.iter().map(|starter| (*starter).to_owned()).collect();
            let app = AppId { name: (*name).to_owned(), via };
            let owner = Arc::new(Owner { path: program(name), app, ..Owner::default() });
            for (nth, remote) in remotes.into_iter().enumerate() {
                let share = |bytes: u64| bytes * [40, 25, 15, 10, 6, 4][nth] / 100;
                let traffic = Traffic { rx: share(delta.rx), tx: share(delta.tx) };
                let latency = [0.012, 0.024, 0.009, 0.041, 0.001, 0.236][nth] * (1.0 + 0.4 * wave);
                let resent = if nth == 5 { traffic.tx / 60 } else { traffic.tx / 900 };
                let quality = Quality::new(latency, latency / 7.0, resent, traffic);
                apps.push(Usage { owner: Arc::clone(&owner), remote: Some(remote), traffic, quality });
            }
        }
        let notice = (width < 700).then_some(Notice {
            text: "Example of a notice that explains limited per-app data.",
            action: Some("Allow access"),
        });
        app.update(Update { reading: Reading { total, apps, complete: true }, seconds: 1.0, notice });
    }
    if view.contains("quality") {
        app.handle(Event::Key(Key::Tab));
    }
    if view.starts_with("app-") || view == "app" {
        app.render(width, height, 1.0, dark);
        app.handle(Event::Key(Key::Find));
        app.handle(Event::Key(Key::Enter));
    }
    if view == "search" {
        for c in "cloudflare".chars() {
            app.handle(Event::Text(c));
        }
    }
    if view == "about" {
        app.show_about();
    }
    app.handle(Event::PointerMoved(width as f32 * 0.62, 180.0));

    let pixels = app.render(width * 2, height * 2, 2.0, dark);
    let rgba: Vec<u8> =
        pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
    std::fs::write(&path, png::encode(width as u32 * 2, height as u32 * 2, &rgba)).expect("could not write");
    println!("wrote {path}");
}

/// Where macOS keeps its own apps. Elsewhere the list shows letters instead.
fn program(name: &str) -> String {
    ["/System/Applications", "/System/Cryptexes/App/System/Applications", "/Applications"]
        .map(|folder| format!("{folder}/{name}.app/Contents/MacOS/{name}"))
        .into_iter()
        .find(|path| std::path::Path::new(path).exists())
        .unwrap_or_default()
}
