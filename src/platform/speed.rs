//! Explicit, bounded HTTP goodput test. Never read files or follow redirects.
//! Measure HTTPS requests after setup, so DNS and TLS are not called latency.
use crate::ui::Speed;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const DOWNLOAD: usize = 4_000_000;
const UPLOAD: usize = 1_000_000;
const SMALL_REPLY: usize = 4096;
const PROBES: usize = 3;
const POLL: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Request {
    Probe,
    Download,
    Upload,
}

fn command(request: Request) -> Command {
    let mut cmd = super::update::system_curl();
    super::hide_console(&mut cmd);
    let mut limit = SMALL_REPLY;
    let url = match request {
        Request::Probe => "https://speed.cloudflare.com/__down?bytes=0".into(),
        Request::Download => {
            limit = DOWNLOAD;
            format!("https://speed.cloudflare.com/__down?bytes={DOWNLOAD}")
        }
        Request::Upload => {
            cmd.args(["--header", "Content-Type: application/octet-stream", "--data-binary", "@-"]);
            "https://speed.cloudflare.com/__up".into()
        }
    };
    // time_posttransfer is optional on older curl. It is only used to establish
    // whether we were still uploading during a simultaneous latency probe.
    cmd.env("LC_ALL", "C")
        .args(["--max-time", if request == Request::Probe { "3" } else { "12" }])
        .args(["--max-filesize", &limit.to_string(), "--output", if cfg!(windows) { "NUL" } else { "/dev/null" }])
        .args(["--write-out", "%{http_code} %{size_download} %{size_upload} %{time_pretransfer} %{time_starttransfer} %{time_total} %{time_posttransfer}"])
        .arg(url)
        .stdin(if request == Request::Upload { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

/// Curl times are offsets from a start instant somewhere between process
/// launch and observation of exit minus time_total.
#[derive(Debug, Clone, Copy)]
struct Sample {
    launched: Instant,
    finished: Instant,
    ready: Duration,
    first: Duration,
    total: Duration,
    sent: Option<Duration>,
}

impl Sample {
    fn parse(request: Request, text: &str, launched: Instant, finished: Instant) -> Option<Self> {
        let mut fields = text.split_ascii_whitespace();
        if fields.next()? != "200" {
            return None;
        }
        let down = fields.next()?.parse::<usize>().ok()?;
        let up = fields.next()?.parse::<usize>().ok()?;
        match request {
            Request::Probe if down == 0 && up == 0 => {}
            Request::Download if down == DOWNLOAD && up == 0 => {}
            Request::Upload if up == UPLOAD && down <= SMALL_REPLY => {}
            _ => return None,
        }
        let seconds = |value: &str| Duration::try_from_secs_f64(value.parse().ok()?).ok();
        let ready = seconds(fields.next()?)?;
        let first = seconds(fields.next()?)?;
        let total = seconds(fields.next()?)?;
        if ready >= first || first > total || total > finished.duration_since(launched) {
            return None;
        }
        let sent = fields.next().and_then(seconds).filter(|&d| ready < d && d <= total);
        Some(Self { launched, finished, ready, first, total, sent })
    }

    fn latency(self) -> f64 {
        (self.first - self.ready).as_secs_f64()
    }

    /// Only accept probes whose whole request-to-first-byte interval fits
    /// strictly inside the known body transfer, even allowing for process lag.
    fn overlaps(self, probe: Self, request: Request) -> bool {
        let (start, end) = match request {
            Request::Download => (self.first, self.total),
            Request::Upload => (self.ready, self.sent.unwrap_or(self.ready)),
            Request::Probe => return false,
        };
        self.finished - (self.total - start) < probe.launched + probe.ready
            && probe.finished - (probe.total - probe.first) < self.launched + end
    }
}

struct Run<'a> {
    cancel: &'a AtomicBool,
    deadline: Instant,
}

impl Run<'_> {
    fn stopped(&self, done: &AtomicBool) -> bool {
        self.cancel.load(Ordering::Relaxed) || done.load(Ordering::Relaxed) || Instant::now() >= self.deadline
    }

    fn measure(&self, request: Request, done: &AtomicBool) -> Option<Sample> {
        if self.stopped(done) {
            return None;
        }
        let launched = Instant::now();
        let mut child = command(request).spawn().ok()?;
        let finished = thread::scope(|scope| {
            // Keep checking for cancellation even if the child stops reading.
            if let Some(mut input) = child.stdin.take()
                && thread::Builder::new()
                    .spawn_scoped(scope, move || input.write_all(&vec![0; UPLOAD]))
                    .is_err()
            {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            while !self.stopped(done) {
                match child.try_wait() {
                    Ok(Some(status)) => return status.success().then(Instant::now),
                    Ok(None) => thread::sleep(POLL),
                    Err(_) => break,
                }
            }
            let _ = child.kill();
            let _ = child.wait();
            None
        })?;
        let mut text = String::new();
        child.stdout.take()?.take(256).read_to_string(&mut text).ok()?;
        Sample::parse(request, &text, launched, finished)
    }

    fn transfer(&self, request: Request, bytes: usize) -> (Option<f64>, Option<f64>) {
        let done = AtomicBool::new(false);
        thread::scope(|scope| {
            let probes = thread::Builder::new().spawn_scoped(scope, || {
                std::array::from_fn::<_, PROBES, _>(|_| {
                    if !self.stopped(&done) {
                        thread::sleep(Duration::from_millis(45));
                    }
                    self.measure(Request::Probe, &done)
                })
            });
            let result = self.measure(request, &done);
            done.store(true, Ordering::Relaxed);
            let Some(body) = result else { return (None, None) };
            let rate = bytes as f64 / (body.total - body.ready).as_secs_f64();
            let probes = probes.ok().and_then(|worker| worker.join().ok()).unwrap_or_default();
            let loaded =
                probes.into_iter().flatten().filter(|p| body.overlaps(*p, request)).map(Sample::latency);
            (Some(rate), mean(loaded))
        })
    }
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, n) = values.fold((0., 0), |(sum, n), v| (sum + v, n + 1));
    (n > 0).then(|| sum / f64::from(n))
}

fn baseline(times: [Option<f64>; PROBES]) -> (Option<f64>, Option<f64>) {
    let changes = times.windows(2).filter_map(|pair| Some((pair[1]? - pair[0]?).abs()));
    (mean(times.into_iter().flatten()), mean(changes))
}

pub fn test(cancel: &AtomicBool) -> Speed {
    let run = Run { cancel, deadline: Instant::now() + Duration::from_secs(30) };
    let (idle, jitter) =
        baseline(std::array::from_fn(|_| run.measure(Request::Probe, cancel).map(Sample::latency)));
    let (download, downloading) = run.transfer(Request::Download, DOWNLOAD);
    let (upload, uploading) = run.transfer(Request::Upload, UPLOAD);
    Speed { download, upload, idle, jitter, downloading, uploading }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_https_with_no_user_config_or_redirects() {
        for request in [Request::Probe, Request::Download, Request::Upload] {
            let cmd = command(request);
            let args: Vec<_> = cmd.get_args().map(|s| s.to_str().unwrap()).collect();
            assert_eq!(args[0], "--disable");
            assert!(
                args.contains(&"=https") && args.contains(&"--max-time") && args.contains(&"--max-filesize")
            );
            assert!(!args.contains(&"--location"));
            assert!(args.last().unwrap().starts_with("https://speed.cloudflare.com/"));
            assert_eq!(args.contains(&"@-"), request == Request::Upload);
        }
        // Three idle probes plus three during each load, and the upload response.
        const { assert!(DOWNLOAD + UPLOAD + (3 * PROBES + 1) * SMALL_REPLY <= 5_100_000) };
    }

    #[test]
    fn no_network_when_already_cancelled() {
        let stopped = AtomicBool::new(true);
        let run = Run { cancel: &stopped, deadline: Instant::now() + POLL };
        assert!(run.stopped(&AtomicBool::new(false)));
        let running = AtomicBool::new(false);
        let expired = Run { cancel: &running, deadline: Instant::now() };
        assert!(expired.stopped(&running));
    }

    #[test]
    fn failed_or_partial_transfers_do_not_produce_estimates() {
        let start = Instant::now();
        let end = start + Duration::from_secs(2);
        for output in [
            "302 4000000 0 0.1 0.2 1",
            "200 1024 0 0.1 0.2 1",
            "200 4000000 0 0.1 NaN 1",
            "200 4000000 0 0.1 0.2 0",
            "200 4000000 0 0.1 0.2 30",
        ] {
            assert!(Sample::parse(Request::Download, output, start, end).is_none());
        }
        assert!(Sample::parse(Request::Upload, "200 8 500 0.1 0.2 1", start, end).is_none());
    }

    #[test]
    fn loaded_samples_require_actual_overlap_and_known_body_end() {
        let start = Instant::now();
        let end = start + Duration::from_millis(1020);
        let down = Sample::parse(Request::Download, "200 4000000 0 0.1 0.2 1", start, end).unwrap();
        let up = Sample::parse(Request::Upload, "200 8 1000000 0.1 0.95 1 0.85", start, end).unwrap();
        let probe = |ms| {
            let at = start + Duration::from_millis(ms);
            Sample::parse(Request::Probe, "200 0 0 0.01 0.03 0.04", at, at + Duration::from_millis(50))
                .unwrap()
        };
        assert!(down.overlaps(probe(400), Request::Download));
        assert!(!down.overlaps(probe(200), Request::Download));
        assert!(!down.overlaps(probe(970), Request::Download));
        assert!(up.overlaps(probe(400), Request::Upload));
        assert!(!up.overlaps(probe(860), Request::Upload));
        assert!(!Sample { sent: None, ..up }.overlaps(probe(400), Request::Upload));
        assert_eq!(probe(0).latency(), 0.02);
    }

    #[test]
    fn jitter_uses_only_adjacent_successful_probes() {
        assert_eq!(baseline([Some(1.), Some(2.), Some(6.)]), (Some(3.), Some(2.5)));
        assert_eq!(baseline([Some(1.), None, Some(3.)]), (Some(2.), None));
        assert_eq!(baseline([None; 3]), (None, None));
    }
}
