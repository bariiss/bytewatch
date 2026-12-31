//! Exercise the model and drawing paths without a collector or native window.
//! For CPU and peak RSS, run the built binary under time. See docs/performance.md.

use bytewatch::collect::Update;
use bytewatch::gfx::Font;
use bytewatch::model::{AppId, Owner, Reading, Traffic, Usage};
use bytewatch::ui::{App, Host};
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn workload() -> Reading {
    let mut reading = Reading { complete: true, ..Reading::default() };
    for i in 0..256u64 {
        // Two launchers for each of 128 active programs.
        let app = AppId { name: format!("app-{}", i / 2), via: vec![format!("launcher-{}", i % 2)] };
        let owner = Arc::new(Owner { app, ..Owner::default() });
        let traffic = Traffic { rx: 1000 * (i + 1), tx: 256 - i };
        reading.total += traffic;
        reading.apps.push(Usage { owner, traffic, ..Usage::default() });
    }
    reading
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_default();
    let count = args.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let pace = args.next();
    if !matches!(mode.as_str(), "idle" | "hidden" | "menu" | "window" | "compact")
        || count == 0
        || pace.as_deref().is_some_and(|s| s != "--paced")
        || args.next().is_some()
    {
        eprintln!("usage: performance idle|hidden|menu|window|compact SAMPLES [--paced]");
        std::process::exit(2);
    }
    let host = Host { has_status_item: true, ..Host::default() };
    let mut app = App::new(Font::system().expect("a system font"), host);
    let reading = if mode == "idle" { Reading::default() } else { workload() };
    if mode == "compact" {
        app.show_small(true);
    }
    let mut step = || {
        black_box(app.update(Update { reading: reading.clone(), seconds: 1., notice: None }));
        black_box(app.status_image(2.));
        match mode.as_str() {
            "menu" => {
                for name in app.busiest(5) {
                    black_box(app.app_line(&name));
                }
            }
            "window" => {
                black_box(app.render(860, 640, 1., false));
            }
            "compact" => {
                let (w, h) = app.small_size();
                black_box(app.render(w as usize, h as usize, 1., false));
            }
            _ => {}
        }
    };
    step(); // Warm the caches.
    let mut work = Duration::ZERO;
    for _ in 0..count {
        let start = Instant::now();
        step();
        work += start.elapsed();
        if pace.is_some() {
            std::thread::sleep(Duration::from_secs(1).saturating_sub(start.elapsed()));
        }
    }
    println!("mode={mode} samples={count} mean_work_us={:.1}", work.as_secs_f64() * 1e6 / f64::from(count));
}
