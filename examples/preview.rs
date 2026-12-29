//! Renders the window with made-up traffic to a PNG file.
//!
//! Usage: cargo run --example preview -- OUT.png [light|dark] [WIDTHxHEIGHT] [VIEW] [LANGUAGE]
//!
//! VIEW is one of: apps app quality app-quality search about settings languages limit
//! alerts alert slow small

use bytewatch::collect::{Notice, Update};
use bytewatch::gfx::{Font, png};
use bytewatch::model::{AppId, Owner, Protocol, Quality, Reading, Remote, Traffic, Usage};
use bytewatch::platform;
use bytewatch::quota::{Date, Moment};
use bytewatch::settings::Folder;
use bytewatch::ui::{App, Event, Host, Key};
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

    let language = args.next().unwrap_or_else(|| "en".into());

    // Nothing here reads or changes the settings of the user.
    let folder = std::env::temp_dir().join(format!("bytewatch-preview-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a temporary folder");
    let settings = "limit_bytes = 50000000000\nlimit_renews = monthly 1\nkeep_running = yes\n\
        alert_new_apps = yes\nalert_long_uploads = yes\nalert_heavy_use = 2000000000\n\
        app_limit = 5000000000 Safari\napp_limit = 2000000000 Photos\n";
    let small = if view == "small" { "small_window = yes\n" } else { "" };
    std::fs::write(folder.join(Folder::SETTINGS), format!("{settings}{small}")).expect("could not write");
    // New apps are not reported on the first day.
    let used = if view == "alert" { 1_950_000_000u64 } else { 400_000_000 };
    let alerts = format!(
        "learning_since = 1798243200\nday = 2026-12-26\nused = 3200000000 Safari\nused = {used} Photos\n"
    );
    std::fs::write(folder.join(Folder::ALERTS), alerts).expect("could not write");
    let usage = if view == "limit" { 41_800_000_000u64 } else { 18_400_000_000 };
    let usage = format!("start = 2026-12-01\nused = {usage}\napp = {usage} Safari\n");
    std::fs::write(folder.join(Folder::USAGE), usage).expect("could not write");
    let host = Host {
        folder: Folder(Some(folder.clone())),
        languages: vec![language],
        now: || Moment { date: Date { year: 2026, month: 12, day: 26 }, seconds: 0 },
        open_at_login: |_| Some(true),
        has_status_item: true,
        ..platform::host()
    };
    let mut app = App::new(Font::system().expect("no usable TrueType font found"), host);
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
    for second in 0..125 {
        let mut total = Traffic::default();
        let mut apps = Vec::new();
        for (i, (name, via, rx, tx, period)) in profile.iter().enumerate() {
            let phase = f64::from(second) / period + i as f64;
            let wave = (phase.sin() * 0.5 + 0.5).powi(2) + 0.1 * (phase * 5.3).cos().abs();
            // At the end, one app uploads as fast as it can.
            let slow = view == "slow" && second > 110;
            let tx = if slow && *name == "Photos" { 6e6 } else { tx * wave };
            let delta = Traffic { rx: (rx * wave) as u64, tx: tx as u64 };
            total += delta;
            let via = via.iter().map(|starter| (*starter).to_owned()).collect();
            let app = AppId { name: (*name).to_owned(), via };
            let owner = Arc::new(Owner { path: program(name), app, ..Owner::default() });
            for (nth, remote) in remotes.into_iter().enumerate() {
                let share = |bytes: u64| bytes * [40, 25, 15, 10, 6, 4][nth] / 100;
                let traffic = Traffic { rx: share(delta.rx), tx: share(delta.tx) };
                let latency = [0.012, 0.024, 0.009, 0.041, 0.001, 0.236][nth] * (1.0 + 0.4 * wave);
                let latency = if slow { latency + 0.16 } else { latency };
                let resent = if nth == 5 { traffic.tx / 60 } else { traffic.tx / 900 };
                let quality = Quality::new(latency, latency / 7.0, resent, traffic);
                apps.push(Usage { owner: Arc::clone(&owner), remote: Some(remote), traffic, quality });
            }
        }
        let notice = (width < 700).then_some(Notice::WindowsNeedsAdmin);
        let sites =
            [("1.1.1.1", "one.one.one.one"), ("8.8.8.8", "dns.google"), ("192.168.1.20", "nas.local")]
                .map(|(address, name)| (address.parse().expect("a valid address"), name.to_owned()));
        let sites = sites.to_vec();
        let reading = Reading { total, apps, complete: true, sites, ..Reading::default() };
        app.update(Update { reading, seconds: 1.0, notice });
    }
    if view.contains("quality") || view == "slow" {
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
    let page = matches!(view.as_str(), "settings" | "languages" | "limit" | "alerts");
    if page {
        app.handle(Event::Key(Key::Settings));
        app.render(width, height, 1.0, dark);
    }
    if view == "limit" || view == "alerts" {
        let distance = if view == "limit" { 700.0 } else { 1e9 };
        app.handle(Event::Scroll(distance));
    }
    if view == "languages" {
        let from_edge = width as f32 / 2.0 - 320.0_f32.min(width as f32 / 2.0 - 20.0) + 60.0;
        let x = if app.is_rtl() { from_edge } else { width as f32 - from_edge };
        app.handle(Event::Click(x, 110.0));
    }
    if !page && view != "small" {
        app.handle(Event::PointerMoved(width as f32 * 0.62, 180.0));
    }

    let pixels = app.render(width * 2, height * 2, 2.0, dark);
    let rgba: Vec<u8> =
        pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
    std::fs::write(&path, png::encode(width as u32 * 2, height as u32 * 2, &rgba)).expect("could not write");
    let _ = std::fs::remove_dir_all(folder);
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
