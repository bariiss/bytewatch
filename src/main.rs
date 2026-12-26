#![cfg_attr(windows, windows_subsystem = "windows")]

use bytewatch::gfx::Font;
use bytewatch::model::{Model, SortBy};
use bytewatch::{collect, platform, run, ui, units};
use std::cell::RefCell;
use std::process::ExitCode;

const HELP: &str = "\
Bytewatch: see which apps are using your network, live.

Usage: bytewatch [OPTION]
       bytewatch run [--] COMMAND [ARGUMENT...]

  (no option)    Open the window
  run            Run a command, then print how much of the network it used
  --text         Print live usage to the terminal
  --version      Print the version
  --help         Print this help";

fn main() -> ExitCode {
    if let Err(error) = collect::drop_privileges() {
        platform::fail(&format!("could not drop privileges: {error}"));
        return ExitCode::FAILURE;
    }
    platform::harden();
    // macOS may add its own "-psn_…" argument when an app is opened from Finder.
    let argument = std::env::args_os()
        .nth(1)
        .map(|a| a.to_string_lossy().into_owned())
        .filter(|a| !a.starts_with("-psn"));
    if argument.is_some() {
        platform::attach_console();
    }
    match argument.as_deref() {
        None => match open_window() {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                platform::fail(&message);
                ExitCode::FAILURE
            }
        },
        Some("--text") => {
            print_usage();
            ExitCode::SUCCESS
        }
        Some("run") => {
            let mut command: Vec<_> = std::env::args_os().skip(2).collect();
            if command.first().is_some_and(|first| first == "--") {
                command.remove(0);
            }
            std::process::exit(run::run(&command))
        }
        Some("--version" | "-V") => {
            println!("bytewatch {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help" | "-h") => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("bytewatch: unknown option '{other}'\n\n{HELP}");
            ExitCode::from(2)
        }
    }
}

fn open_window() -> Result<(), String> {
    let font = Font::system().ok_or("no usable TrueType font found; install one such as DejaVu Sans")?;
    platform::run(ui::App::new(font, platform::app_icon))
}

fn print_usage() {
    let model = RefCell::new(Model::default());
    let shown_notice = RefCell::new(None);
    collect::run(|update| {
        if update.notice != shown_notice.replace(update.notice)
            && let Some(notice) = update.notice
        {
            eprintln!("Note: {}", notice.text);
        }
        let mut model = model.borrow_mut();
        model.apply(update.reading, update.seconds);
        let (rate, total) = (model.overall.rate, model.overall.total);
        let row = |name: &str, down: String, up: String, total: String| {
            println!("{name:<40.40} {down:>12} {up:>12} {total:>14}");
        };
        row("App", "Download".into(), "Upload".into(), "Session total".into());
        row("All apps", units::rate(rate.rx), units::rate(rate.tx), units::bytes(total.sum() as f64));
        for (id, app) in model.sorted(SortBy::Total, true).into_iter().take(10) {
            let (rate, total) = (app.series.rate, units::bytes(app.series.total.sum() as f64));
            row(&id.to_string(), units::rate(rate.rx), units::rate(rate.tx), total);
        }
        println!();
    });
}
