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
       bytewatch health [SECONDS]
       bytewatch fleet HOST [HOST...]
       bytewatch history [1|7|30] [--csv|--json]
       bytewatch workloads [--group container|pod|namespace] [--seconds N] [--once|--dot]
       bytewatch run [OPTION...] [--] COMMAND [ARGUMENT...]
       bytewatch mcp [--setup]

  (no option)    Open the window
  top            Show live usage in the terminal, also without a desktop
  health         Check existing traffic and TCP quality for 1–60 seconds (default 10)
  fleet          Watch several computers over SSH in the terminal
  history        Summarize saved usage (enable history in local window settings)
  workloads      Group container traffic on Linux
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
  --max-download-increase N%  Limit download growth against --compare
  --max-upload-increase N%    Limit upload growth against --compare
  --new-destinations    Report new destinations against --compare
  --markdown FILE       Also write a report in Markdown, for example for a pull request

  A SIZE looks like 200MB or 1.5GB. The command always runs to its end. If it
  fails, its own exit code is returned. Exit code 4 means that a limit could not
  be checked, for example because the system did not show all traffic.";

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
        Some("health") => {
            let args: Vec<_> = std::env::args_os().skip(2).collect();
            let seconds = match args.as_slice() {
                [] => Some(10),
                [duration] => {
                    duration.to_str().and_then(|s| s.parse::<u8>().ok()).filter(|s| (1..=60).contains(s))
                }
                _ => None,
            };
            let Some(seconds) = seconds else {
                eprintln!("Usage: bytewatch health [SECONDS] (1 to 60)");
                return ExitCode::from(2);
            };
            health(seconds);
            collect::shutdown();
            ExitCode::SUCCESS
        }
        Some(command @ ("fleet" | "history" | "workloads")) => {
            let arguments: Vec<_> = std::env::args_os().skip(2).collect();
            let run = match command {
                "fleet" => bytewatch::fleet::run,
                "history" => bytewatch::history::run,
                _ => bytewatch::workloads::run,
            };
            std::process::exit(run(&arguments))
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

/// Use existing connections only. A quiet machine cannot supply a TCP verdict.
fn health(seconds: u8) {
    let mut session = collect::Session::start();
    let mut model = Model::default();
    let mut quality = bytewatch::model::Quality::default();
    let mut notice = session.notice();
    eprintln!("Observing traffic for {seconds}s. Use the connection as usual.");
    let mut observe = |update: collect::Update| {
        notice = update.notice.or(notice);
        for usage in &update.reading.apps {
            if usage.remote.is_some_and(|remote| !bytewatch::geo::is_local(remote.address)) {
                quality += usage.quality;
            }
        }
        model.apply(update.reading, update.seconds);
    };
    for _ in 1..seconds {
        std::thread::sleep(std::time::Duration::from_secs(1));
        observe(session.sample());
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    observe(session.finish());
    if let Some(problem) = notice {
        println!("Coverage: {}", problem.text(&ENGLISH));
    }
    println!(
        "Download: {}   Upload: {}",
        PLAIN.bytes(model.overall.total.rx as f64),
        PLAIN.bytes(model.overall.total.tx as f64)
    );
    if let (Some(rating), Some(latency), Some(variation)) =
        (quality.rating(), quality.latency(), quality.variation())
    {
        println!("TCP: {rating:?}   Latency: {}   Variation: {}", PLAIN.time(latency), PLAIN.time(variation));
        println!(
            "Retransmitted: {}",
            quality.resent().map_or_else(|| "not enough sent data".to_owned(), |p| PLAIN.share(p))
        );
        if matches!(model.diagnosis.finding(), bytewatch::diagnosis::Finding::Unknown) {
            println!("Too few repeated measurements of the same connections to diagnose a slowdown.");
        } else {
            println!("{}", ui::state_text(&model, &ENGLISH, &PLAIN));
        }
    } else {
        println!("No internet TCP measurements. Try again during a transfer.");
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
