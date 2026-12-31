//! One SSH stream per host. Each reader can report measurements while another
//! computer is still logging in.

use crate::collect::{Notice, Update};
use crate::geo;
use crate::i18n::ENGLISH;
use crate::model::Rate;
use crate::platform::{self, terminal::Terminal};
use crate::remote::{self, Ssh};
use crate::top::{Key, Line, Style, cut, keys, pad, paint};
use crate::units::PLAIN;
use std::ffi::OsString;
use std::io::{self, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

const HELP: &str = "\
Usage: bytewatch fleet HOST [HOST...]

Watch several computers in the terminal. Give each name as you would to ssh.
Each computer needs Bytewatch and SSH access without a password prompt.
Latency comes from active internet TCP connections on that computer.

  Up/Down or k/j   Select a computer
  Enter            Open its --host window on this desktop
  r                Reconnect the selected computer now
  q or Ctrl-C      Quit";

const STALE: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_secs(30);
const FIRST_RETRY: Duration = Duration::from_secs(2);

pub fn run(arguments: &[OsString]) -> i32 {
    if let [option] = arguments
        && (option == "--help" || option == "-h")
    {
        println!("{HELP}");
        return 0;
    }
    let Some(names) = names(arguments) else {
        eprintln!("bytewatch: 'fleet' needs one or more valid SSH host names\n\n{HELP}");
        return 2;
    };
    match dashboard(&names) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("bytewatch: 'fleet' needs a working terminal ({error})");
            1
        }
    }
}

fn names(arguments: &[OsString]) -> Option<Vec<&str>> {
    let mut names = Vec::new();
    for argument in arguments {
        let name = argument.to_str().filter(|name| remote::is_host(name))?;
        if !names.contains(&name) {
            names.push(name);
        }
    }
    (!names.is_empty()).then_some(names)
}

#[derive(Clone, Copy)]
struct Snapshot {
    at: Instant,
    rate: Rate,
    latency: Option<f64>,
    notice: Option<Notice>,
    complete: bool,
}

impl Snapshot {
    fn new(update: Update, at: Instant) -> Self {
        let reading = update.reading;
        let seconds = update.seconds.max(0.001);
        let rate = Rate { rx: reading.total.rx as f64 / seconds, tx: reading.total.tx as f64 / seconds };
        // Same traffic weighting and exclusion of LAN traffic as Model::apply.
        // Only keep this interval, including gaps with no TCP measurement.
        let (mut weight, mut weighted) = (0.0, 0.0);
        for usage in reading.apps {
            if usage.remote.is_some_and(|remote| !geo::is_local(remote.address))
                && let Some([bytes, delay, ..]) = usage.quality.numbers()
            {
                weight += bytes;
                weighted += delay;
            }
        }
        let latency = (weight > 0.0).then_some(weighted / weight).filter(|v| v.is_finite());
        Self { at, rate, latency, notice: update.notice, complete: reading.complete }
    }
}

struct Stream {
    _ssh: Ssh,
    started: Instant,
    samples: Receiver<Result<Snapshot, &'static str>>,
}

impl Stream {
    fn start(name: &str, ssh: Command, started: Instant) -> Result<Self, String> {
        // Bound memory even if a peer sends readings faster than the terminal can draw.
        let (send, samples) = mpsc::sync_channel(1);
        let ssh = Ssh::monitor(name, ssh, move |result| {
            let _ = send.try_send(result.map(|update| Snapshot::new(update, Instant::now())));
        })?;
        Ok(Self { _ssh: ssh, started, samples })
    }
}

struct Host<'a> {
    name: &'a str,
    stream: Option<Stream>,
    current: Option<Snapshot>,
    last_seen: Option<Instant>,
    retry_at: Instant,
    delay: Duration,
    problem: String,
    window: Option<Child>,
    window_failed: bool,
}

impl<'a> Host<'a> {
    fn new(name: &'a str, now: Instant) -> Self {
        Self {
            name,
            stream: None,
            current: None,
            last_seen: None,
            retry_at: now,
            delay: FIRST_RETRY,
            problem: String::new(),
            window: None,
            window_failed: false,
        }
    }

    fn retry(&mut self, now: Instant, problem: String) {
        self.stream = None;
        self.current = None;
        self.problem = problem;
        self.retry_at = now + self.delay;
        self.delay = (self.delay * 2).min(TIMEOUT);
    }

    fn refresh(&mut self, now: Instant, ssh: impl FnOnce() -> Command) {
        if let Some(window) = &mut self.window
            && let Ok(Some(status)) = window.try_wait()
        {
            self.window_failed = !status.success();
            self.window = None;
        }
        let Some(stream) = &self.stream else {
            if now >= self.retry_at {
                match Stream::start(self.name, ssh(), now) {
                    Ok(stream) => self.stream = Some(stream),
                    Err(message) => self.retry(now, message),
                }
            }
            return;
        };
        match stream.samples.try_recv() {
            Ok(Ok(snapshot)) => {
                self.current = Some(snapshot);
                self.last_seen = Some(snapshot.at);
                self.delay = FIRST_RETRY;
            }
            Ok(Err(message)) => self.retry(now, message.into()),
            Err(TryRecvError::Disconnected) => self.retry(now, "Stream ended".into()),
            Err(TryRecvError::Empty) => {
                let last = self.current.map_or(stream.started, |sample| sample.at);
                if now.saturating_duration_since(last) >= TIMEOUT {
                    self.retry(now, "No measurements for 30 seconds".into());
                }
            }
        }
    }

    fn open(&mut self) {
        if self.window.is_some() {
            return;
        }
        self.window = std::env::current_exe()
            .and_then(|path| {
                Command::new(path)
                    .args(["--host", self.name])
                    .env(remote::BATCH_MODE, "1")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
            })
            .ok();
        self.window_failed = self.window.is_none();
    }

    fn live(&self, now: Instant) -> Option<Snapshot> {
        self.current.filter(|sample| now.saturating_duration_since(sample.at) < STALE)
    }

    fn status(&self, now: Instant) -> &'static str {
        match self.live(now) {
            Some(sample) if sample.notice.is_some() || !sample.complete => "Limited",
            Some(_) => "Live",
            None if self.current.is_some() => "Stale",
            None if self.stream.is_some() => "Connecting",
            None => "Retrying",
        }
    }

    fn detail(&self, now: Instant) -> String {
        if self.stream.is_none() {
            let wait = self.retry_at.saturating_duration_since(now).as_secs_f64().ceil();
            return format!("{} · retry in {wait}s", self.problem);
        }
        if self.window_failed {
            return "Could not open the window. Check desktop and SSH access.".into();
        }
        if let Some(sample) = self.live(now) {
            if let Some(notice) = sample.notice {
                return notice.text(&ENGLISH).into();
            }
            if !sample.complete {
                return "Some traffic cannot be attributed to apps.".into();
            }
            return "Latency measures internet TCP connections on this computer.".into();
        }
        "Waiting for measurements".into()
    }
}

/// Only the latest, non-stale interval crosses into the desktop UI.
#[derive(Debug)]
pub(crate) enum ReadingState {
    Waiting,
    Retrying,
    Live { rate: Rate, latency: Option<f64>, limited: bool },
}

pub(crate) fn monitor(name: &str, stop: Receiver<()>, publish: impl Fn(ReadingState)) {
    let mut host = Host::new(name, Instant::now());
    loop {
        let now = Instant::now();
        host.refresh(now, platform::remote_shell);
        publish(match host.live(now) {
            Some(sample) => ReadingState::Live {
                rate: sample.rate,
                latency: sample.latency,
                limited: sample.notice.is_some() || !sample.complete,
            },
            None if host.stream.is_none() => ReadingState::Retrying,
            None => ReadingState::Waiting,
        });
        if stop.recv_timeout(Duration::from_millis(200)) != Err(RecvTimeoutError::Timeout) {
            break;
        }
    }
}

fn dashboard(names: &[&str]) -> io::Result<()> {
    let terminal = Terminal::open()?;
    let (input, waiting) = mpsc::sync_channel(1);
    std::thread::Builder::new().name("keys".into()).spawn(move || {
        let mut buffer = [0; 64];
        let mut stdin = io::stdin().lock();
        while let Ok(len @ 1..) = stdin.read(&mut buffer) {
            if input.send(keys(&buffer[..len])).is_err() {
                break;
            }
        }
    })?;
    let colors = std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty());
    let mut hosts: Vec<_> = names.iter().map(|name| Host::new(name, Instant::now())).collect();
    let mut selected = 0;
    let mut drawn = String::new();
    loop {
        let now = Instant::now();
        for host in &mut hosts {
            host.refresh(now, platform::remote_shell);
        }
        let size = terminal.size();
        let page = size.1.saturating_sub(4).max(1);
        let frame = paint(&lines(&hosts, selected, now, size.0, page), size, colors);
        if drawn != frame {
            terminal.show(frame.as_bytes())?;
            drawn = frame;
        }
        let keys = match waiting.recv_timeout(Duration::from_millis(250)) {
            Ok(keys) => keys,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        };
        for key in keys {
            match key {
                Key::Letter(b'q' | 3) => return Ok(()),
                Key::Up | Key::Letter(b'k') => selected = selected.saturating_sub(1),
                Key::Down | Key::Letter(b'j') => selected = (selected + 1).min(hosts.len() - 1),
                Key::PageUp => selected = selected.saturating_sub(page),
                Key::PageDown => selected = (selected + page).min(hosts.len() - 1),
                Key::Enter => hosts[selected].open(),
                Key::Letter(b'r') => {
                    let host = &mut hosts[selected];
                    host.stream = None;
                    host.current = None;
                    host.retry_at = now;
                    host.delay = FIRST_RETRY;
                }
                _ => {}
            }
        }
    }
}

fn lines(hosts: &[Host<'_>], selected: usize, now: Instant, width: usize, page: usize) -> Vec<Line> {
    let width = width.saturating_sub(2);
    let line = |style, text: &str| vec![(style, cut(text, width))];
    let live = hosts.iter().filter(|host| host.live(now).is_some()).count();
    let title = format!("Bytewatch fleet   {live}/{} reporting", hosts.len());
    let mut lines = vec![line(Style::Bold, &title)];
    let columns = |name: &str, status: &str, down: &str, up: &str, latency: &str, age: &str| {
        let mut fields = format!("  {status:<10}");
        if width >= 42 {
            fields.push_str(&format!("{down:>11}{up:>11}"));
        }
        if width >= 60 {
            fields.push_str(&format!("{latency:>10}"));
        }
        if width >= 50 {
            fields.push_str(&format!("{age:>8}"));
        }
        format!("{}{fields}", pad(name, width.saturating_sub(fields.len()).max(6)))
    };
    lines.push(line(Style::Dim, &columns("Host", "Status", "Download", "Upload", "Latency", "Age")));
    let start = (selected + 1).saturating_sub(page);
    for (index, host) in hosts.iter().enumerate().skip(start).take(page) {
        let sample = host.live(now);
        let dash = || "-".to_owned();
        let down = sample.map_or_else(dash, |s| PLAIN.rate(s.rate.rx));
        let up = sample.map_or_else(dash, |s| PLAIN.rate(s.rate.tx));
        let latency = sample.and_then(|s| s.latency).map_or_else(dash, |s| PLAIN.time(s));
        let age = host
            .last_seen
            .map_or_else(dash, |at| format!("{}s", now.saturating_duration_since(at).as_secs()));
        let style = if index == selected {
            Style::Chosen
        } else if sample.is_none() {
            Style::Warning
        } else {
            Style::Plain
        };
        lines.push(line(style, &columns(host.name, host.status(now), &down, &up, &latency, &age)));
    }
    let host = &hosts[selected];
    lines.push(line(Style::Plain, &format!("{} · {}", host.name, host.detail(now))));
    lines.push(line(Style::Dim, "q quit   ↑↓ select   Enter open window   r reconnect"));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Protocol, Quality, Reading, Remote, Traffic, Usage};

    #[test]
    fn validate_all_names_before_connecting() {
        let arguments = ["alice@db".into(), "ssh://user@web:2022".into(), "alice@db".into()];
        assert_eq!(names(&arguments).unwrap(), ["alice@db", "ssh://user@web:2022"]);
        assert!(names(&[]).is_none());
        for bad in ["", "-oProxyCommand=true", "two hosts", "name\x1b[J"] {
            assert!(names(&["ok".into(), bad.into()]).is_none());
        }
    }

    #[test]
    fn one_interval_uses_interface_totals_and_only_internet_latency() {
        let usage = |ip: [u8; 4], rx, latency| {
            let traffic = Traffic { rx, tx: 0 };
            Usage {
                traffic,
                remote: Some(Remote { address: ip.into(), port: 443, protocol: Protocol::Tcp }),
                quality: Quality::new(latency, 0.0, 0, traffic),
                ..Usage::default()
            }
        };
        let apps = vec![
            usage([8, 8, 8, 8], 300, 0.2),
            usage([1, 1, 1, 1], 100, 0.1),
            usage([192, 168, 1, 1], 400, 0.001),
        ];
        let reading = Reading { total: Traffic { rx: 2000, tx: 400 }, apps, ..Reading::default() };
        let snapshot = Snapshot::new(Update { reading, seconds: 2.0, notice: None }, Instant::now());
        assert_eq!(snapshot.rate, Rate { rx: 1000.0, tx: 200.0 });
        assert!((snapshot.latency.unwrap() - 0.175).abs() < 1e-9);
    }

    #[test]
    fn rows_age_separately_and_selection_scrolls() {
        let now = Instant::now();
        let mut hosts = ["db", "web", "mail"].map(|name| Host::new(name, now));
        for (index, host) in hosts.iter_mut().enumerate() {
            let at = if index == 0 { now } else { now + STALE };
            let reading =
                Reading { total: Traffic { rx: 2000, tx: 0 }, complete: index == 1, ..Reading::default() };
            host.current = Some(Snapshot::new(Update { reading, seconds: 1.0, notice: None }, at));
            host.last_seen = Some(at);
        }
        let frame = lines(&hosts, 1, now + STALE, 80, 3);
        assert!(frame[2][0].1.contains("Stale") && frame[2][0].1.ends_with("5s"));
        assert!(!frame[2][0].1.contains("KB/s"));
        assert!(frame[3][0].1.contains("Live") && frame[3][0].1.contains("2.00 KB/s"));
        assert!(frame[4][0].1.contains("Limited"));
        let small = lines(&hosts, 2, now + STALE, 45, 1);
        assert_eq!(small[2][0].0, Style::Chosen);
        assert!(small[2][0].1.starts_with("mail"));
        assert!(small.iter().all(|line| line[0].1.chars().count() <= 43));
    }

    #[test]
    fn retries_back_off_to_thirty_seconds() {
        let now = Instant::now();
        let mut host = Host::new("db", now);
        for seconds in [2, 4, 8, 16, 30, 30] {
            host.retry(now, "offline".into());
            assert_eq!(host.retry_at, now + Duration::from_secs(seconds));
            host.refresh(host.retry_at - Duration::from_millis(1), || panic!("too soon"));
            assert_eq!(host.status(now), "Retrying");
        }
    }

    #[cfg(unix)]
    fn shell(script: &str) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", script, "sh"]);
        command
    }

    #[cfg(unix)]
    #[test]
    fn stalled_login_is_cancelled_and_replaced_by_a_live_stream() {
        let start = Instant::now();
        let mut host = Host::new("web", start);
        host.refresh(start, || shell("exec sleep 60"));
        assert_eq!(host.status(start), "Connecting");
        host.refresh(start + TIMEOUT, || panic!("still connected"));
        assert!(host.stream.is_none());
        let script = r#"
            case " $* " in *" BatchMode=yes -- web "*) ;; *) exit 1 ;; esac
            echo Welcome
            echo '{"bytewatch":"0.10.0","format":1}'
            echo '{"seconds":2,"total":[400,200],"complete":true}'
            exec sleep 60"#;
        host.refresh(host.retry_at, || shell(script));
        let deadline = Instant::now() + Duration::from_secs(5);
        while host.current.is_none() {
            assert!(Instant::now() < deadline && host.stream.is_some(), "{}", host.problem);
            host.refresh(Instant::now(), || panic!("unexpected reconnect"));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(host.delay, FIRST_RETRY);
        let sample = host.current.unwrap();
        assert_eq!(sample.rate, Rate { rx: 200.0, tx: 100.0 });
        assert_eq!(sample.latency, None);
        host.refresh(sample.at + TIMEOUT, || panic!("still connected"));
        assert_eq!(host.status(sample.at + TIMEOUT), "Retrying");
        assert_eq!(host.last_seen, Some(sample.at));
    }
}
