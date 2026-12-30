#![cfg_attr(windows, windows_subsystem = "windows")]

use bytewatch::gfx::Font;
use bytewatch::i18n::ENGLISH;
use bytewatch::model::{Model, SortBy};
use bytewatch::units::PLAIN;
use bytewatch::{collect, mcp, platform, remote, run, top, ui};
use std::cell::RefCell;
use std::process::ExitCode;

const HELP: &str = "\
Bytewatch: see which apps are using your network, live.

Usage: bytewatch [OPTION]
       bytewatch top
       bytewatch run [OPTION...] [--] COMMAND [ARGUMENT...]
       bytewatch mcp [--setup]

  (no option)    Open the window
  top            Show live usage in the terminal, also without a desktop
  run            Run a command, then print how much of the network it used
  mcp            Answer the questions of an AI assistant, which starts this itself
  mcp --setup    Show how to connect an assistant
  --host NAME    Open a window about another computer, over SSH. NAME is what you
                 would give to ssh, and Bytewatch must be installed there as well
  --stream       Print measurements for a window on another computer
  --hidden       Start in the menu bar or notification area
  --text         Print live usage to the terminal
  --version      Print the version
  --help         Print this help

Options of run:
  --max-download SIZE   Exit with code 3 if the command downloads more
  --max-upload SIZE     Exit with code 3 if the command uploads more
  --json FILE           Also write the result to a file, for scripts
  --compare FILE        Show what changed since the run that wrote this JSON file
  --markdown FILE       Also write a report in Markdown, for example for a pull request

  A SIZE looks like 200MB or 1.5GB. The command always runs to its end. If it
  fails, its own exit code is returned. Exit code 4 means that a limit could not
  be checked, because the system did not show all traffic.";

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
    let hidden = argument.as_deref() == Some(platform::HIDDEN);
    if argument.is_some() && !hidden {
        platform::attach_console();
    }
    match argument.as_deref() {
        None | Some(platform::HIDDEN) => open_window(|font| ui::App::new(font, platform::host()), hidden),
        Some("--text") => {
            print_usage();
            ExitCode::SUCCESS
        }
        Some("--host") => {
            let hosts: Vec<_> =
                std::env::args_os().skip(2).map(|a| a.to_string_lossy().into_owned()).collect();
            let [host] = hosts.as_slice() else {
                eprintln!("bytewatch: '--host' needs the name of one computer");
                return ExitCode::from(2);
            };
            watch(host)
        }
        Some("--stream") => match remote::stream() {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE, // Nobody reads what we print.
        },
        Some("top") => {
            let ended = top::run();
            collect::shutdown();
            if let Err(error) = ended {
                eprintln!("bytewatch: 'top' needs a terminal; use --text instead ({error})");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Some("run") => {
            let arguments: Vec<_> = std::env::args_os().skip(2).collect();
            std::process::exit(run::run(&arguments))
        }
        Some("mcp") => {
            let arguments: Vec<_> = std::env::args_os().skip(2).collect();
            std::process::exit(mcp::run(&arguments))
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

fn open_window(app: impl FnOnce(Font) -> ui::App, hidden: bool) -> ExitCode {
    let ended = match Font::system() {
        Some(font) => platform::run(app(font), hidden),
        None => Err("no usable TrueType font found; install one such as DejaVu Sans".into()),
    };
    match ended {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            platform::fail(&message);
            ExitCode::FAILURE
        }
    }
}

/// Connects first, because `ssh` may have questions that need the terminal.
fn watch(host: &str) -> ExitCode {
    if !remote::is_host(host) {
        eprintln!("bytewatch: '{host}' is not the name of a computer");
        return ExitCode::from(2);
    }
    match remote::Feed::connect(host) {
        Ok(feed) => open_window(|font| ui::App::watching(font, platform::host(), feed), false),
        Err(message) => {
            eprintln!("bytewatch: {message}");
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    let model = RefCell::new(Model::default());
    let shown_notice = RefCell::new(None);
    collect::run(&collect::Pace::default(), |update| {
        if update.notice != shown_notice.replace(update.notice)
            && let Some(notice) = update.notice
        {
            eprintln!("Note: {}", notice.text(&ENGLISH));
        }
        let mut model = model.borrow_mut();
        model.apply(update.reading, update.seconds);
        let (rate, total) = (model.overall.rate, model.overall.total);
        let row = |name: &str, down: String, up: String, total: String| {
            println!("{name:<40.40} {down:>12} {up:>12} {total:>14}");
        };
        row("App", "Download".into(), "Upload".into(), "Session total".into());
        row("All apps", PLAIN.rate(rate.rx), PLAIN.rate(rate.tx), PLAIN.bytes(total.sum() as f64));
        for (id, app) in model.sorted(SortBy::Total, true).into_iter().take(10) {
            let (rate, total) = (app.series.rate, PLAIN.bytes(app.series.total.sum() as f64));
            row(&id.to_string(), PLAIN.rate(rate.rx), PLAIN.rate(rate.tx), total);
        }
        println!();
    });
}
