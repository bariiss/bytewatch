//! `bytewatch run`: measures the network use of one command.

use crate::collect::{self, Session};
use crate::geo;
use crate::model::{Quality, Reading, Traffic};
use crate::{platform, units};
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// Runs a command, prints what it transferred, and returns its exit code.
pub fn run(command: &[OsString]) -> i32 {
    const NOT_FOUND: i32 = 127;
    let Some((program, arguments)) = command.split_first() else {
        eprintln!("bytewatch: 'run' needs a command, for example: bytewatch run -- npm install");
        return 2;
    };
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
            eprint!("\n{}", used.report(&program.to_string_lossy(), elapsed));
            exit_code(status)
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
        let reason = session.notice().map_or("per-app numbers are not available", |notice| notice.text);
        let _ = ready.send(Err(reason));
        return Used::default();
    }
    if let Some(notice) = session.notice() {
        eprintln!("Note: {}", notice.text);
    }
    let _ = ready.send(Ok(()));
    let mut used = Used::default();
    let Ok(id) = root.recv() else { return used };
    while root.recv_timeout(INTERVAL) == Err(RecvTimeoutError::Timeout) {
        used.add(&session.sample().reading, id);
    }
    for _ in 0..2 {
        std::thread::sleep(SETTLE);
        used.add(&session.sample().reading, id);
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
}

impl Used {
    fn add(&mut self, reading: &Reading, root: u32) {
        for usage in reading.apps.iter().filter(|usage| usage.owner.processes.contains(&root)) {
            self.total += usage.traffic;
            self.quality += usage.quality;
            *self.programs.entry(usage.owner.app.name.clone()).or_default() += usage.traffic;
            if let Some(remote) = usage.remote {
                *self.networks.entry(geo::describe(remote.address)).or_default() += usage.traffic;
            }
        }
    }

    fn report(&self, command: &str, elapsed: Duration) -> String {
        let line = |name: &str, traffic: Traffic| {
            let (down, up) = (units::bytes(traffic.rx as f64), units::bytes(traffic.tx as f64));
            format!("  {name:<44.44} {down:>9} down {up:>9} up\n")
        };
        let seconds = elapsed.as_secs_f64();
        let mut report = format!(
            "Bytewatch: {command} used {} down and {} up in {seconds:.1} s\n",
            units::bytes(self.total.rx as f64),
            units::bytes(self.total.tx as f64),
        );
        if let Some(latency) = self.quality.latency() {
            report.push_str(&format!("Latency {}", units::time(latency)));
            if let Some(resent) = self.quality.resent() {
                report.push_str(&format!(
                    ", {} of the sent data was lost and sent again",
                    units::share(resent)
                ));
            }
            report.push('\n');
        }
        for (title, group) in [("Programs", &self.programs), ("Networks", &self.networks)] {
            let mut rows: Vec<_> = group.iter().collect();
            rows.sort_by_key(|(name, traffic)| (std::cmp::Reverse(traffic.sum()), *name));
            if !rows.is_empty() {
                report.push_str(&format!("\n{title}\n"));
            }
            report.extend(rows.into_iter().take(8).map(|(name, traffic)| line(name, *traffic)));
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            Usage { owner, remote: Some(remote), traffic, quality }
        };
        let apps =
            vec![usage("npm", &[50, 9], 4_000), usage("git", &[51, 50, 9], 1_000), usage("x", &[9], 7)];
        let mut used = Used::default();
        used.add(&Reading { apps, ..Reading::default() }, 50);
        assert_eq!(used.total.rx, 5_000);
        let report = used.report("npm", Duration::from_millis(2_340));
        assert!(report.starts_with("Bytewatch: npm used 5.00 KB down and 0 B up in 2.3 s\n"), "{report}");
        assert!(report.contains("\nLatency 20 ms\n"), "{report}");
        assert!(report.find("npm  ") < report.find("git  "));
        assert!(report.contains("Cloudflare") && !report.contains("  x "));
    }
}
