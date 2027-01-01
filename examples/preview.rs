//! Renders the window with made-up traffic to a PNG file.
//!
//! Usage: cargo run --example preview -- OUT.png [light|dark] [WIDTHxHEIGHT] [VIEW] [LANGUAGE]
//!
//! VIEW is one of: apps app app-map app-inspector insights app-insights quality app-quality search about settings languages limit
//! alerts alert slow small ports vpn vpn-app countries countries-map countries-zoom paths stream pin pick groups peers peer cables trace networks call ways menu version remote
//! version-notice version-settings
//! zoom history health travel sharing rates events commands processes fleet ip ip-start ip-button small-options small-selected small-empty idle settings-search

use bytewatch::collect::{Notice, Update};
use bytewatch::gfx::{Font, png};
use bytewatch::model::{AppId, Listener, Owner, Protocol, Quality, Reading, Remote, Route, Traffic, Usage};
use bytewatch::origin::{Origin, Source};
use bytewatch::platform;
use bytewatch::quota::{Date, Moment};
use bytewatch::settings::Folder;
use bytewatch::ui::{App, Event, Family, Group, Host, IpInfo, Key};
use std::sync::Arc;

static SAMPLE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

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
    let settings = if view == "ip-button" { "" } else { settings };
    let more = match view.as_str() {
        "small" | "small-empty" => "small_window = yes\n",
        "idle" => "active_only = yes\n",
        "small-options" | "small-selected" => {
            "small_window = yes\nsmall_rows = 5\nsmall_custom = yes\nsmall_app = Safari\nsmall_app = Photos\nsmall_app = Mail\nsmall_app = Xcode\nsmall_app = Music\n"
        }
        "travel" => "travel_days = 1\n",
        "rates" => "small_window = yes\nsmall_rates_only = yes\n",
        "history" => "history_days = 7\n",
        "version" | "version-notice" => "look_for_new_versions = yes\n",
        "version-settings" => "look_for_new_versions = yes\nauto_update_homebrew = yes\n",
        _ => "",
    };
    std::fs::write(folder.join(Folder::SETTINGS), format!("{settings}{more}")).expect("could not write");
    // A synthetic next release. The preview host has no real installer.
    let patch: u64 = env!("CARGO_PKG_VERSION_PATCH").parse().expect("numeric patch");
    let version = format!(
        "newest = {}.{}.{}\nasked = {}\n",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        patch + 1,
        now().number()
    );
    std::fs::write(folder.join(Folder::VERSION), version).expect("could not write");
    // New apps are not reported on the first day.
    let used = if matches!(view.as_str(), "alert" | "events") { 1_950_000_000u64 } else { 400_000_000 };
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
        origins: Source { stamp: |_| None, origin },
        now: if matches!(
            view.as_str(),
            "stream" | "pin" | "pick" | "cables" | "trace" | "groups" | "peers" | "peer"
        ) {
            || Moment { seconds: 45240 + SAMPLE.load(std::sync::atomic::Ordering::Relaxed), ..now() }
        } else {
            now
        },
        open_at_login: |_| Some(true),
        has_status_item: true,
        newest: || None,
        network: || bytewatch::ui::Network {
            interface: Some("en0".into()),
            gateway: Some([192, 168, 1, 1].into()),
            dns: vec![[1, 1, 1, 1].into(), [8, 8, 8, 8].into()],
            wifi_dbm: Some(-55),
        },
        test_connection: Default::default,
        install_update: Some(|_| false),
        public_ip: |family| {
            let (public, local) = match family {
                Family::V4 => ("1.1.1.1", "192.168.1.42"),
                Family::V6 => ("2606:4700:4700::1111", "fd00:1234::42"),
            };
            Some(IpInfo { public: public.parse().ok()?, local: local.parse().ok()? })
        },
        update_command: "brew update && brew upgrade bytewatch",
        ..platform::host()
    };
    let host = if view == "remote" { host.watching("web-1.example.com", false) } else { host };
    let mut app = App::new(Font::system().expect("no usable TrueType font found"), host);
    // Programs of a server instead of those of a desktop.
    let on_server = |name: &'static str| match name {
        _ if view != "remote" => name,
        "Safari" => "nginx",
        "FaceTime" => "wireguard",
        "Photos" => "restic",
        "npm (node)" => "node",
        "Music" => "redis-server",
        "Xcode" => "postgres",
        "Mail" => "postfix",
        "Maps" => "prometheus",
        "Printer" => "chronyd",
        "Terminal" => "sshd",
        name => name,
    };
    // Name, what started it, download, upload, and how it uses the network.
    let profile: [(&str, &[&str], f64, f64, Habit); 14] = [
        ("Safari", &[], 5.2e6, 1.9e5, Habit::Pages),
        ("FaceTime", &[], 4.6e5, 4.2e5, Habit::Call),
        ("Photos", &[], 3.0e4, 1.9e6, Habit::Transfer(18, 125)),
        ("npm (node)", &["Terminal"], 3.4e6, 5.0e4, Habit::Transfer(52, 71)),
        ("Music", &[], 1.3e6, 9.0e3, Habit::Stream(17)),
        ("git", &["Terminal"], 1.6e6, 2.0e4, Habit::Transfer(96, 101)),
        ("curl", &["install.sh", "Terminal"], 2.2e6, 9.0e3, Habit::Transfer(108, 125)),
        ("Xcode", &[], 6.0e4, 8.0e3, Habit::Stream(31)),
        ("Mail", &[], 2.4e4, 3.0e3, Habit::Stream(43)),
        ("sshd", &[], 600.0, 1.0e3, Habit::Call),
        ("Maps", &[], 9.0e4, 4.0e3, Habit::Pages),
        ("Printer", &[], 90.0, 40.0, Habit::Stream(29)),
        ("git", &["Xcode"], 4.0e5, 9.0e3, Habit::Transfer(60, 66)),
        ("git", &["deploy.sh", "Terminal"], 9.0e4, 3.0e4, Habit::Stream(37)),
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
        SAMPLE.store(second, std::sync::atomic::Ordering::Relaxed);
        if matches!(
            view.as_str(),
            "stream" | "pin" | "pick" | "cables" | "trace" | "groups" | "peers" | "peer"
        ) && second == 119
        {
            app.render(width, height, 1., dark);
            app.handle(Event::Key(Key::Commands));
            let label = app.texts().flow_map;
            choose(&mut app, label);
        }
        let mut total = Traffic::default();
        let mut apps = Vec::new();
        for (i, (name, via, rx, tx, habit)) in profile.iter().enumerate() {
            let shown = on_server(name);
            let wave = habit.level(i as u32, second);
            // At the end, one app uploads as fast as it can.
            let slow = matches!(view.as_str(), "slow" | "call") && second > 110;
            let tx = if slow && *name == "Photos" { 6e6 } else { tx * wave };
            let delta = Traffic { rx: (rx * wave) as u64, tx: tx as u64 };
            total += delta;
            let via = via.iter().map(|starter| on_server(starter).to_owned()).collect();
            let app = AppId { name: shown.to_owned(), via };
            let processes = if view == "processes" {
                let mut ids = vec![2200 + i as u32];
                ids.extend(app.via.iter().map(|s| match s.as_str() {
                    "Terminal" => 1820,
                    "Xcode" => 2207,
                    _ => 2000 + i as u32,
                }));
                ids
            } else {
                Vec::new()
            };
            let owner = Arc::new(Owner { path: program(name), app, processes });
            for (nth, mut remote) in remotes.into_iter().enumerate() {
                if matches!(view.as_str(), "groups" | "peers" | "peer") && nth == 0 {
                    remote.address = [8, 8, 4, 4].into();
                }
                match (*name, nth) {
                    ("FaceTime", _) => (remote.port, remote.protocol) = (3478, Protocol::Udp),
                    (_, 2) => remote.port = 80,
                    _ => {}
                }
                let share = |bytes: u64| bytes * [40, 25, 15, 10, 6, 4][nth] / 100;
                let traffic = Traffic { rx: share(delta.rx), tx: share(delta.tx) };
                let jitter = 0.5 * chance(nth as u32 + 50, second).powi(3) + 0.2 * wave.min(1.0);
                let latency = [0.012, 0.024, 0.009, 0.041, 0.001, 0.236][nth] * (1.0 + jitter);
                let latency = if slow { latency + 0.16 } else { latency };
                let resent = if nth == 5 { traffic.tx / 60 } else { traffic.tx / 900 };
                let mut quality = Quality::new(latency, latency / 7.0, resent, traffic);
                if remote.protocol == Protocol::Udp {
                    quality = Quality::default();
                }
                // The office is reached through the VPN, everything else directly.
                let in_vpn =
                    view.starts_with("vpn") && matches!(*name, "Mail" | "git" | "Safari") && nth != 0;
                let route = if in_vpn || (view.starts_with("vpn") && *name == "Mail") {
                    Route::Vpn
                } else {
                    Route::WiFi
                };
                let (owner, route) = (Arc::clone(&owner), Some(route));
                apps.push(Usage {
                    udp_without_peer: Traffic::default(),
                    owner,
                    remote: Some(remote),
                    route,
                    traffic,
                    quality,
                });
            }
        }
        let notice = (width < 700).then_some(Notice::WindowsNeedsAdmin);
        let sites =
            [("1.1.1.1", "one.one.one.one"), ("8.8.8.8", "dns.google"), ("192.168.1.20", "nas.local")]
                .map(|(address, name)| (address.parse().expect("a valid address"), name.to_owned()));
        let sites = sites.to_vec();
        let listeners = PORTS.map(|(name, address, port)| Listener {
            owner: Arc::new(Owner { path: program(name), app: name.into(), ..Owner::default() }),
            address: address.parse().expect("a valid address"),
            port,
        });
        let listeners = listeners.to_vec();
        let mut reading = Reading { total, apps, complete: true, sites, listeners, ..Reading::default() };
        if second == 124 {
            if view == "processes" {
                // The report only samples while open. Feed it one real fixture update.
                app.render(width, height, 1., dark);
                app.handle(Event::Key(Key::Commands));
                let label = app.texts().processes;
                choose(&mut app, label);
            }
            if view == "idle" {
                reading.apps.clear();
                reading.total = Traffic::default();
            }
            // The makers of the programs are found out in the background.
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        app.update(Update { reading, seconds: 1.0, notice });
    }
    if view.contains("quality") || matches!(view.as_str(), "slow" | "call" | "ports") {
        app.handle(Event::Key(Key::Tab));
    }
    if view == "ports" {
        app.handle(Event::Key(Key::Tab));
    }
    if matches!(view.as_str(), "countries" | "countries-map" | "countries-zoom" | "networks" | "paths") {
        app.render(width, height, 1.0, dark);
        app.group(if view == "networks" { Group::Networks } else { Group::Countries });
        if matches!(view.as_str(), "countries-map" | "countries-zoom" | "paths") {
            app.show_country_map(true);
            if view == "paths" {
                app.render(width, height, 1., dark);
                app.handle(Event::Click(if app.is_rtl() { width as f32 - 60. } else { 60. }, 149.));
            }
            if view == "countries-zoom" {
                app.render(width, height, 1., dark);
                app.handle(Event::PointerMoved(width as f32 * 0.55, 180.));
                app.handle(Event::Scroll(-200. * 3_f32.ln()));
            }
        }
    }
    if view.starts_with("app-") || matches!(view.as_str(), "app" | "vpn-app") {
        app.render(width, height, 1.0, dark);
        app.handle(Event::Key(Key::Find));
        app.handle(Event::Key(Key::Enter));
        if view == "app-map" {
            app.show_country_map(true);
        } else if view == "app-inspector" {
            app.render(width, height, 1., dark);
            app.handle(Event::Key(Key::Down));
            app.handle(Event::Key(Key::Enter));
        }
    }
    if view == "search" {
        for c in "cloudflare".chars() {
            app.handle(Event::Text(c));
        }
    }
    if view == "ways" {
        app.show_ways("git");
    }
    if view == "about" || view == "version" {
        app.show_about();
    }
    if matches!(view.as_str(), "small-options" | "small-empty") {
        app.render(290, 198, 1., dark);
        app.handle(Event::Click(if app.is_rtl() { 48. } else { 242. }, 19.));
        if view == "small-empty" {
            app.handle(Event::Click(if app.is_rtl() { 110. } else { 180. }, 26.));
        }
    }
    let page = matches!(
        view.as_str(),
        "settings"
            | "settings-search"
            | "panel-settings"
            | "languages"
            | "limit"
            | "alerts"
            | "version-settings"
    );
    if page {
        app.handle(Event::Key(Key::Settings));
        app.render(width, height, 1.0, dark);
    }
    if view == "limit" || view == "alerts" {
        let section = if view == "limit" { 2 } else { 3 } + usize::from(cfg!(target_os = "macos"));
        let x = (width as f32 / 2. - 420.).max(20.) + 50.;
        let x = if app.is_rtl() { width as f32 - x } else { x };
        app.handle(Event::Click(x, 73. + section as f32 * 36.));
    }
    if view == "panel-settings" {
        let x = (width as f32 / 2. - 420.).max(20.) + 50.;
        app.handle(Event::Click(if app.is_rtl() { width as f32 - x } else { x }, 109.));
    }
    if view == "settings-search" {
        app.handle(Event::Key(Key::Find));
        for c in "IP".chars() {
            app.handle(Event::Text(c));
        }
    }
    if view == "languages" {
        let from_edge = width as f32 / 2.0 - 320.0_f32.min(width as f32 / 2.0 - 20.0) + 60.0;
        let x = if app.is_rtl() { from_edge } else { width as f32 - from_edge };
        app.handle(Event::Click(x, 110.0));
    }
    if !page && !view.starts_with("small") {
        app.handle(Event::PointerMoved(width as f32 * 0.62, 180.0));
    }
    if view == "menu" {
        app.render(width, height, 1.0, dark);
        let x = width as f32 * 0.3;
        let y = (height as f32 * 0.68).max(350.);
        app.handle(Event::RightClick(x, y));
        let inside = if app.is_rtl() { x - 40.0 } else { x + 40.0 };
        app.handle(Event::PointerMoved(inside, y + 45.0));
    }
    if view == "zoom" {
        app.render(width, height, 1., dark);
        app.handle(Event::Click(width as f32 * 0.46, 166.));
        app.handle(Event::Release(width as f32 * 0.81));
    }
    if matches!(
        view.as_str(),
        "insights"
            | "app-insights"
            | "history"
            | "health"
            | "travel"
            | "events"
            | "commands"
            | "fleet"
            | "ip"
            | "ip-start"
    ) {
        app.render(width, height, 1., dark);
        app.handle(Event::Key(Key::Commands));
        if view != "commands" {
            let texts = app.texts();
            let label = match view.as_str() {
                "events" => texts.events,
                "fleet" => texts.fleet,
                "history" => texts.history,
                "insights" | "app-insights" => texts.insights,
                "health" => texts.health,
                "travel" => texts.travel,
                _ => texts.my_ip,
            };
            choose(&mut app, label);
            if view == "ip" {
                app.handle(Event::Key(Key::Enter));
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }

    if view == "sharing" {
        app.handle(Event::Key(Key::ScreenSharing));
    }
    if matches!(view.as_str(), "pin" | "pick" | "groups" | "peers" | "peer") {
        // Synthetic origin near Istanbul. Go through the same picker as a user.
        app.render(width, height, 1., dark);
        let side = if app.is_rtl() { width as f32 - 76. } else { 76. };
        app.handle(Event::Click(side, 146.));
        app.render(width, height, 1., dark);
        let span = (width as f32 - 44.).min((height as f32 - 134.) * bytewatch::geo::MAP_ASPECT);
        let x = width as f32 / 2. + span * 28.98 / 360.;
        let y = (height as f32 + 46.) / 2. - span * (41.01 - 13.) / 360.;
        app.handle(Event::PointerMoved(x, y));
        if view == "pick" {
            app.handle(Event::Scroll(-200. * 4_f32.ln()));
        } else {
            app.handle(Event::Click(x, y));
            app.handle(Event::Release(x));
        }
    }
    if matches!(view.as_str(), "groups" | "peers" | "peer") {
        app.render(width, height, 1., dark);
        let country = bytewatch::geo::place([8, 8, 8, 8].into()).country.expect("sample country");
        let unit = bytewatch::geo::world().centroid(country).expect("label");
        let span = (height as f32 * 0.46 - 12.)
            .clamp(144., 518.)
            .min((width as f32 - 202.) / bytewatch::geo::MAP_ASPECT);
        let x = width as f32 / 2. + span * bytewatch::geo::MAP_ASPECT * (unit.0 - 0.5);
        let y = 58. + span * unit.1;
        app.handle(Event::Click(x, y));
        app.handle(Event::Release(x));
        let mut row = |index: f32| {
            app.render(width, height, 1., dark);
            let y = 131. + span + index * 46.;
            app.handle(Event::Click(190., y));
            app.handle(Event::Release(190.));
        };
        if view != "groups" {
            row(0.);
        }
        if view == "peer" {
            row(1.);
        }
    }
    if matches!(view.as_str(), "cables" | "trace") {
        app.render(width, height, 1., dark);
        app.handle(Event::Click(76., 178.));
        if view == "trace" {
            app.render(width, height, 1., dark);
            let y =
                52. + (height as f32 * 0.46).clamp(156., 530.).min((width as f32 - 202.) / 2.535 + 12.) + 65.;
            app.handle(Event::Click(175., y));
        }
    }
    let pixels = app.render(width * 2, height * 2, 2.0, dark);
    let rgba: Vec<u8> =
        pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
    std::fs::write(&path, png::encode(width as u32 * 2, height as u32 * 2, &rgba)).expect("could not write");
    let _ = std::fs::remove_dir_all(folder);
    println!("wrote {path}");
}

fn choose(app: &mut App, label: &str) {
    let steps = app.menu_labels().iter().position(|name| *name == label).expect("preview command");
    // The first Down selects row zero, since the menu opens without a selection.
    for _ in 0..=steps {
        app.handle(Event::Key(Key::Down));
    }
    app.handle(Event::Key(Key::Enter));
}

fn now() -> Moment {
    Moment { date: Date { year: 2026, month: 12, day: 26 }, seconds: 0 }
}

const PORTS: [(&str, &str, u16); 9] = [
    ("postgres", "0.0.0.0", 5432),
    ("node", "::", 3000),
    ("Music", "0.0.0.0", 3689),
    ("sshd", "::", 22),
    ("redis-server", "127.0.0.1", 6379),
    ("Xcode", "::1", 49_731),
    ("Mail", "127.0.0.1", 50_112),
    ("cupsd", "127.0.0.1", 631),
    ("ollama", "127.0.0.1", 11_434),
];

/// How an app uses the network over time.
#[derive(Clone, Copy)]
enum Habit {
    /// Short peaks while a page loads, and little in between.
    Pages,
    /// The same all the time, with small changes.
    Call,
    /// Fills a buffer every few seconds.
    Stream(u32),
    /// One large file, between two seconds.
    Transfer(u32, u32),
}

impl Habit {
    /// Share of the highest speed in one second.
    fn level(self, app: u32, second: u32) -> f64 {
        let noise = chance(app, second);
        match self {
            Self::Pages => {
                // The peak falls quickly: first the pictures, then the rest.
                let peak = |ago: u32| {
                    let start = second.checked_sub(ago)?;
                    let loads = chance(app + 100, start) > 0.88;
                    loads.then(|| (0.35 + 0.65 * chance(app + 200, start)) * 0.45f64.powi(ago as i32))
                };
                (0..6).filter_map(peak).fold(0.012 * noise, f64::max) * (0.8 + 0.2 * noise)
            }
            Self::Call => 0.86 + 0.14 * noise,
            Self::Stream(period) => match (second + app * 5) % period {
                0 => 0.75 + 0.25 * noise,
                1 => 0.5 * noise,
                _ => 0.004 * noise,
            },
            Self::Transfer(start, end) => {
                if second < start || second >= end {
                    return 0.0;
                }
                // Speeds up at first and slows down when packets get lost.
                let ramp = (f64::from(second - start + 1) / 4.0).min(1.0);
                let drop = if chance(app + 300, second / 2) > 0.86 { 0.45 } else { 1.0 };
                ramp * drop * (0.78 + 0.22 * noise)
            }
        }
    }
}

/// A number from 0 to 1 that looks random, but is the same every time.
fn chance(row: u32, column: u32) -> f64 {
    let mut x = u64::from(row) << 32 | u64::from(column);
    x = (x ^ (x >> 30)).wrapping_add(0x9e37_79b9_7f4a_7c15).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    (x >> 40) as f64 / f64::from(1u32 << 24)
}

/// Made-up makers of the programs.
fn origin(path: &str) -> Option<Origin> {
    Some(match path {
        path if path.contains("node") => Origin::Unsigned,
        _ => Origin::Signed("Apple".to_owned()),
    })
}

/// Where macOS keeps its own apps. Elsewhere the list shows letters instead.
fn program(name: &str) -> String {
    if name.starts_with(|c: char| c.is_ascii_lowercase()) {
        let name = if name.ends_with("(node)") { "node" } else { name };
        return format!("/usr/bin/{name}");
    }
    ["/System/Applications", "/System/Cryptexes/App/System/Applications", "/Applications"]
        .map(|folder| format!("{folder}/{name}.app/Contents/MacOS/{name}"))
        .into_iter()
        .find(|path| std::path::Path::new(path).exists())
        .unwrap_or_default()
}
