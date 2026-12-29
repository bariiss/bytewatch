//! `bytewatch run`: measures the network use of one command.

mod compare;

use crate::collect::{self, Session};
use crate::geo;
use crate::i18n::ENGLISH;
use crate::json::quoted;
use crate::model::{Quality, Reading, Traffic};
use crate::platform;
use crate::units::PLAIN;
use compare::Before;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// Returned when the command worked but used more than it was allowed to.
const OVER_LIMIT: i32 = 3;
/// Returned when it is unknown whether the command stayed below its limits.
const LIMIT_NOT_CHECKED: i32 = 4;

/// What comes between `run` and the command.
#[derive(Debug, Default, PartialEq)]
struct Options {
    max_download: Option<u64>,
    max_upload: Option<u64>,
    json: Option<PathBuf>,
    markdown: Option<PathBuf>,
    compare: Option<PathBuf>,
}

impl Options {
    /// Exit code for a command that worked.
    fn verdict(&self, used: &Used) -> i32 {
        let has_limit = self.max_download.is_some() || self.max_upload.is_some();
        match (self.exceeded(used.total).is_empty(), used.complete) {
            (false, _) => OVER_LIMIT,
            (true, false) if has_limit => LIMIT_NOT_CHECKED,
            _ => 0,
        }
    }

    /// Splits the arguments into our options and the command.
    fn parse(mut rest: &[OsString]) -> Result<(Self, &[OsString]), String> {
        let mut options = Self::default();
        while let Some((first, tail)) = rest.split_first() {
            let text = first.to_string_lossy();
            if !text.starts_with('-') {
                break;
            }
            rest = tail;
            if text == "--" {
                break;
            }
            let (name, value) = match text.split_once('=') {
                Some((name, value)) => (name, Some(OsString::from(value))),
                None => (&*text, None),
            };
            let known = ["--max-download", "--max-upload", "--json", "--markdown", "--compare"];
            if !known.contains(&name) {
                return Err(format!("unknown option '{name}' for 'run'"));
            }
            let value = match value {
                Some(value) => value,
                None => {
                    let (value, tail) = rest.split_first().ok_or(format!("'{name}' needs a value"))?;
                    rest = tail;
                    value.clone()
                }
            };
            match name {
                "--max-download" => options.max_download = Some(size(name, &value)?),
                "--max-upload" => options.max_upload = Some(size(name, &value)?),
                "--json" => options.json = Some(value.into()),
                "--markdown" => options.markdown = Some(value.into()),
                _ => options.compare = Some(value.into()),
            }
        }
        if rest.is_empty() {
            return Err("'run' needs a command, for example: bytewatch run -- npm install".into());
        }
        Ok((options, rest))
    }

    /// One sentence for each limit that was exceeded.
    fn exceeded(&self, used: Traffic) -> Vec<(&'static str, String)> {
        let limits = [("download", self.max_download, used.rx), ("upload", self.max_upload, used.tx)];
        let over = limits.into_iter().filter_map(|(what, limit, used)| {
            let limit = limit.filter(|limit| used > *limit)?;
            let (used, limit) = (PLAIN.bytes(used as f64), PLAIN.bytes(limit as f64));
            Some((what, format!("the {what} of {used} is over the limit of {limit}")))
        });
        over.collect()
    }
}

fn size(name: &str, value: &OsStr) -> Result<u64, String> {
    let text = value.to_string_lossy();
    // Without a unit it is not clear what the user means.
    let has_unit = text.ends_with(|c: char| c.is_ascii_alphabetic());
    PLAIN
        .parse_bytes(&text)
        .filter(|_| has_unit)
        .ok_or_else(|| format!("'{name}' needs a size such as 200MB or 1.5GB, not '{text}'"))
}

/// Runs a command, prints what it transferred, and returns its exit code.
pub fn run(arguments: &[OsString]) -> i32 {
    const NOT_FOUND: i32 = 127;
    let (options, command) = match Options::parse(arguments) {
        Ok(parsed) => parsed,
        Err(message) => {
            eprintln!("bytewatch: {message}");
            return 2;
        }
    };
    // Before the command runs, because it may take long and may replace the file.
    let before = match options.compare.as_deref().map(Before::read).transpose() {
        Ok(before) => before,
        Err(message) => {
            eprintln!("bytewatch: {message}");
            return 2;
        }
    };
    let (program, arguments) = (&command[0], &command[1..]);
    let (ready, is_ready) = channel();
    let (steps, wait_for) = channel();
    let inherited = platform::OpenFiles::now();
    // The measuring thread may hold special rights. The command must not get
    // them, so it is started from this thread.
    let worker = std::thread::spawn(move || measure(&ready, &wait_for));
    if let Ok(Err(reason)) = is_ready.recv() {
        eprintln!("bytewatch: cannot measure a command: {reason}");
        return 1;
    }

    inherited.keep_only_these();
    platform::leave_interrupts_to_child();
    let started = Instant::now();
    let status = start(program, arguments).and_then(|mut child| {
        let _ = steps.send(child.id());
        child.wait()
    });
    let elapsed = started.elapsed();
    drop(steps);
    let used = worker.join().unwrap_or_default();
    collect::shutdown();
    match status {
        Ok(status) => {
            let name = program.to_string_lossy();
            eprint!("\n{}", used.report(&name, elapsed));
            if let (Some(before), Some(path)) = (&before, &options.compare) {
                eprint!("{}", before.report(&used, path));
            }
            let exceeded: Vec<_> =
                options.exceeded(used.total).into_iter().map(|(_, message)| message).collect();
            for message in &exceeded {
                eprintln!("bytewatch: {message}");
            }
            let code = exit_code(status);
            let mut failed = options.verdict(&used);
            if failed == LIMIT_NOT_CHECKED {
                eprintln!(
                    "bytewatch: the limit was not checked, because part of the traffic was not visible"
                );
            }
            let json = options.json.as_ref().map(|path| (path, used.json(&name, code, elapsed, &options)));
            let markdown = options.markdown.as_ref();
            let markdown =
                markdown.map(|path| (path, compare::markdown(&used, before.as_ref(), elapsed, &exceeded)));
            for (path, text) in json.into_iter().chain(markdown) {
                if let Err(error) = std::fs::write(path, text) {
                    eprintln!("bytewatch: cannot write {}: {error}", path.display());
                    failed = 1;
                }
            }
            if code == 0 { failed } else { code }
        }
        Err(error) => {
            eprintln!("bytewatch: cannot run {}: {error}", program.to_string_lossy());
            NOT_FOUND
        }
    }
}

fn start(program: &OsString, arguments: &[OsString]) -> io::Result<Child> {
    let search = cfg!(windows) && Path::new(program).components().count() == 1;
    let program = if search {
        let folders = std::env::var_os("PATH").unwrap_or_default();
        find(program, std::env::split_paths(&folders))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "command not found"))?
    } else {
        program.into()
    };
    Command::new(program).args(arguments).spawn()
}

/// Looks for a program the way a terminal does. Windows itself would first try
/// the folder of Bytewatch, which may be a download folder where anything can
/// lie, and would not find batch files such as npm.
fn find(program: &OsStr, folders: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    let endings = ["", ".exe", ".com", ".cmd", ".bat"];
    let has_ending = Path::new(program).extension().is_some_and(|extension| {
        endings.iter().any(|e| e.strip_prefix('.').is_some_and(|e| extension.eq_ignore_ascii_case(e)))
    });
    let endings = if has_ending { &endings[..1] } else { &endings[1..] };
    folders.filter(|folder| folder.is_absolute()).find_map(|folder| {
        endings.iter().find_map(|ending| {
            let mut name = program.to_owned();
            name.push(ending);
            Some(folder.join(name)).filter(|path| path.is_file())
        })
    })
}

fn exit_code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal; // What shells report.
    }
    status.code().unwrap_or(1)
}

/// Waits for the process id of the command, then measures until the other end of
/// `root` is dropped.
fn measure(ready: &Sender<Result<(), &'static str>>, root: &Receiver<u32>) -> Used {
    const INTERVAL: Duration = Duration::from_millis(500);
    // The last bytes are reported with a delay, on Windows of up to a second.
    const SETTLE: Duration = Duration::from_millis(if cfg!(windows) { 1300 } else { 300 });

    let mut session = Session::start();
    if !session.sees_apps() {
        let reason =
            session.notice().map_or("per-app numbers are not available", |notice| notice.text(&ENGLISH));
        let _ = ready.send(Err(reason));
        return Used::default();
    }
    if let Some(notice) = session.notice() {
        eprintln!("Note: {}", notice.text(&ENGLISH));
    }
    let _ = ready.send(Ok(()));
    let mut used = Used { complete: session.notice().is_none(), ..Used::default() };
    let Ok(id) = root.recv() else { return used };
    let mut add_sample = || {
        let update = session.sample();
        used.add(&update.reading, id);
        // The measurement can break off while the command runs.
        used.complete &= update.notice.is_none();
    };
    while root.recv_timeout(INTERVAL) == Err(RecvTimeoutError::Timeout) {
        add_sample();
    }
    for _ in 0..2 {
        std::thread::sleep(SETTLE);
        add_sample();
    }
    used
}

/// Traffic of a process and everything it started.
#[derive(Debug, Default)]
struct Used {
    total: Traffic,
    quality: Quality,
    programs: HashMap<String, Traffic>,
    networks: HashMap<String, Traffic>,
    addresses: HashMap<IpAddr, Traffic>,
    names: HashMap<IpAddr, String>,
    /// Whether all traffic of the command could be seen.
    complete: bool,
}

impl Used {
    fn add(&mut self, reading: &Reading, root: u32) {
        for (address, name) in &reading.sites {
            self.names.entry(*address).or_insert_with(|| name.clone());
        }
        for usage in reading.apps.iter().filter(|usage| usage.owner.processes.contains(&root)) {
            self.total += usage.traffic;
            self.quality += usage.quality;
            *self.programs.entry(usage.owner.app.name.clone()).or_default() += usage.traffic;
            if let Some(remote) = usage.remote {
                *self.networks.entry(geo::describe(remote.address)).or_default() += usage.traffic;
                *self.addresses.entry(remote.address).or_default() += usage.traffic;
            }
        }
    }

    /// Titles and their rows, the busiest first.
    fn groups(&self) -> [(&'static str, Vec<(&str, Traffic)>); 3] {
        let mut sites: HashMap<&str, Traffic> = HashMap::new();
        for (address, traffic) in &self.addresses {
            if let Some(name) = self.names.get(address) {
                *sites.entry(name).or_default() += *traffic;
            }
        }
        let sorted = |mut rows: Vec<(_, Traffic)>| {
            rows.sort_by_key(|(name, traffic)| (std::cmp::Reverse(traffic.sum()), *name));
            rows
        };
        [
            ("programs", sorted(rows(&self.programs))),
            ("networks", sorted(rows(&self.networks))),
            ("sites", sorted(sites.into_iter().collect())),
        ]
    }

    /// For scripts. The arguments of the command are left out, because they can
    /// contain passwords.
    fn json(&self, program: &str, code: i32, elapsed: Duration, options: &Options) -> String {
        let number = |value: Option<f64>| value.map_or("null".into(), |value| format!("{value:.6}"));
        let bytes = |value: Option<u64>| value.map_or("null".into(), |value| value.to_string());
        let exceeded: Vec<_> =
            options.exceeded(self.total).iter().map(|(what, _)| format!("\"{what}\"")).collect();
        let mut fields = vec![
            ("program", quoted(program)),
            ("exit_code", code.to_string()),
            ("seconds", format!("{:.3}", elapsed.as_secs_f64())),
            ("download_bytes", self.total.rx.to_string()),
            ("upload_bytes", self.total.tx.to_string()),
            ("latency_seconds", number(self.quality.latency())),
            ("resent_share", number(self.quality.resent())),
            ("complete", self.complete.to_string()),
            ("max_download_bytes", bytes(options.max_download)),
            ("max_upload_bytes", bytes(options.max_upload)),
            ("exceeded", format!("[{}]", exceeded.join(", "))),
        ];
        for (title, rows) in self.groups() {
            let rows: Vec<_> = rows
                .iter()
                .map(|(name, traffic)| {
                    let (name, Traffic { rx, tx }) = (quoted(name), traffic);
                    format!("\n    {{\"name\": {name}, \"download_bytes\": {rx}, \"upload_bytes\": {tx}}}")
                })
                .collect();
            let end = if rows.is_empty() { "" } else { "\n  " };
            fields.push((title, format!("[{}{end}]", rows.join(","))));
        }
        let lines: Vec<_> = fields.iter().map(|(name, value)| format!("  \"{name}\": {value}")).collect();
        format!("{{\n{}\n}}\n", lines.join(",\n"))
    }

    fn report(&self, command: &str, elapsed: Duration) -> String {
        let line = |name: &str, traffic: Traffic| {
            let (down, up) = (PLAIN.bytes(traffic.rx as f64), PLAIN.bytes(traffic.tx as f64));
            format!("  {name:<44.44} {down:>9} down {up:>9} up\n")
        };
        let seconds = elapsed.as_secs_f64();
        let mut report = format!(
            "Bytewatch: {command} used {} down and {} up in {seconds:.1} s\n",
            PLAIN.bytes(self.total.rx as f64),
            PLAIN.bytes(self.total.tx as f64),
        );
        if let Some(latency) = self.quality.latency() {
            report.push_str(&format!("Latency {}", PLAIN.time(latency)));
            if let Some(resent) = self.quality.resent() {
                report
                    .push_str(&format!(", {} of the sent data was lost and sent again", PLAIN.share(resent)));
            }
            report.push('\n');
        }
        for (title, rows) in self.groups() {
            if !rows.is_empty() {
                report.push_str(&format!("\n{}{}\n", title[..1].to_uppercase(), &title[1..]));
            }
            report.extend(rows.into_iter().take(8).map(|(name, traffic)| line(name, traffic)));
        }
        report
    }
}

fn rows(group: &HashMap<String, Traffic>) -> Vec<(&str, Traffic)> {
    group.iter().map(|(name, traffic)| (name.as_str(), *traffic)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What programs downloaded, each from an address with a name.
    pub fn used(rows: &[(&str, [u8; 4], &str, u64)]) -> Used {
        let mut used = Used { complete: true, ..Used::default() };
        for (program, address, site, rx) in rows {
            let owner = Arc::new(Owner { app: (*program).into(), processes: vec![1], ..Owner::default() });
            let remote = Remote { address: (*address).into(), port: 443, protocol: Protocol::Tcp };
            let traffic = Traffic { rx: *rx, tx: 0 };
            let apps = vec![Usage { owner, remote: Some(remote), traffic, ..Usage::default() }];
            let sites = vec![((*address).into(), (*site).into())];
            used.add(&Reading { apps, sites, ..Reading::default() }, 1);
        }
        used
    }

    #[test]
    fn programs_come_from_the_search_path_only() {
        let root = std::env::temp_dir().join(format!("bytewatch-find-{}", std::process::id()));
        let (first, second) = (root.join("first"), root.join("second"));
        for (folder, file) in [(&first, "npm.cmd"), (&second, "npm.exe"), (&second, "node.exe")] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join(file), "").unwrap();
        }
        let find = |name: &str| {
            find(OsStr::new(name), ["".into(), ".".into(), first.clone(), second.clone()].into_iter())
        };
        assert_eq!(find("npm"), Some(first.join("npm.cmd")));
        assert_eq!(find("npm.exe"), Some(second.join("npm.exe")));
        assert_eq!(find("node"), Some(second.join("node.exe")));
        // Exists in the current folder, which is not part of the search path.
        assert_eq!(find("Cargo.toml"), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn parse(line: &str) -> Result<(Options, usize), String> {
        let arguments: Vec<OsString> = line.split(' ').map(Into::into).collect();
        Options::parse(&arguments).map(|(options, command)| (options, command.len()))
    }

    #[test]
    fn options_end_where_the_command_starts() {
        let (options, words) = parse("--max-download 200MB --json=out.json npm install --json x").unwrap();
        assert_eq!((options.max_download, options.max_upload, words), (Some(200_000_000), None, 4));
        assert_eq!(options.json, Some("out.json".into()));
        assert_eq!(parse("--max-upload=1.5kb -- --odd").unwrap().1, 1);
        for bad in ["--max-download 5 x", "--max-download x", "--json", "--fast x", "--", "--max-upload=1GB"]
        {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn limits_apply_to_each_direction() {
        let options = parse("--max-download=1kb --max-upload=1kb x").unwrap().0;
        assert!(options.exceeded(Traffic { rx: 1000, tx: 1000 }).is_empty());
        let over = options.exceeded(Traffic { rx: 2000, tx: 5 });
        assert_eq!(over, [("download", "the download of 2.00 KB is over the limit of 1.00 KB".into())]);
    }

    use crate::model::{Owner, Protocol, Quality, Remote, Usage};
    use std::sync::Arc;

    #[test]
    fn counts_the_command_and_what_it_started() {
        let usage = |name: &str, processes: &[u32], rx| {
            let owner =
                Arc::new(Owner { app: name.into(), processes: processes.to_vec(), ..Owner::default() });
            let remote = Remote { address: [1, 1, 1, 1].into(), port: 443, protocol: Protocol::Tcp };
            let traffic = Traffic { rx, tx: 0 };
            let quality = Quality::new(0.0204, 0.001, 0, traffic);
            Usage { owner, remote: Some(remote), route: None, traffic, quality }
        };
        let apps =
            vec![usage("npm", &[50, 9], 4_000), usage("git", &[51, 50, 9], 1_000), usage("x", &[9], 7)];
        let mut used = Used::default();
        let sites = vec![([1, 1, 1, 1].into(), "one.example".into())];
        used.add(&Reading { apps, sites, ..Reading::default() }, 50);
        assert_eq!(used.total.rx, 5_000);
        let report = used.report("npm", Duration::from_millis(2_340));
        assert!(report.starts_with("Bytewatch: npm used 5.00 KB down and 0 B up in 2.3 s\n"), "{report}");
        assert!(report.contains("\nLatency 20 ms\n"), "{report}");
        assert!(report.find("npm  ") < report.find("git  "));
        assert!(report.contains("Cloudflare") && !report.contains("  x "));
        assert!(report.contains("\nSites\n  one.example "), "{report}");

        let options = Options { max_download: Some(10), ..Options::default() };
        let json = used.json("a \"b\"\n", 0, Duration::from_millis(2_340), &options);
        for part in [
            r#""program": "a \"b\"\u000a","#,
            r#""seconds": 2.340,"#,
            r#""exceeded": ["download"],"#,
            r#"{"name": "npm", "download_bytes": 4000, "upload_bytes": 0},"#,
            r#""resent_share": null,"#,
        ] {
            assert!(json.contains(part), "{part} is missing in {json}");
        }
    }

    #[test]
    fn unseen_traffic_does_not_pass_a_limit() {
        let limited = Options { max_download: Some(1000), ..Options::default() };
        let used = |rx, complete| Used { total: Traffic { rx, tx: 0 }, complete, ..Used::default() };
        assert_eq!(limited.verdict(&used(1000, true)), 0);
        assert_eq!(limited.verdict(&used(1001, false)), OVER_LIMIT);
        assert_eq!(limited.verdict(&used(0, false)), LIMIT_NOT_CHECKED);
        assert_eq!(Options::default().verdict(&used(0, false)), 0);
    }
}
