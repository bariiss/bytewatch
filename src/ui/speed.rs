//! A test belongs to the open report. Closing it cancels and joins the worker.
//! Only completed measurements stay in memory for comparison within this window.
use super::{Host, Moment};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

/// Estimated HTTP body bytes per second and first-byte timings in seconds.
#[derive(Debug, Copy, Clone, Default)]
pub struct Speed {
    pub download: Option<f64>,
    pub upload: Option<f64>,
    pub idle: Option<f64>,
    pub jitter: Option<f64>,
    pub downloading: Option<f64>,
    pub uploading: Option<f64>,
}

#[derive(Debug)]
pub(super) struct Worker {
    cancelled: Arc<AtomicBool>,
    thread: Option<JoinHandle<(Speed, Moment)>>,
}

impl Worker {
    pub fn start(host: &Host) -> Option<Self> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);
        let (test, now) = (host.test_speed, host.now);
        let thread = thread::Builder::new().spawn(move || (test(&flag), now())).ok()?;
        Some(Self { cancelled, thread: Some(thread) })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
pub(super) struct Results {
    pub latest: Option<(Speed, Moment)>,
    pub previous: Option<(Speed, Moment)>,
}

impl Results {
    pub fn poll(&mut self, active: &mut Option<Worker>, now: fn() -> Moment) {
        if let Some(worker) = active
            && worker.thread.as_ref().is_some_and(JoinHandle::is_finished)
            && let Some(thread) = worker.thread.take()
        {
            let (test, at) = thread.join().unwrap_or_else(|_| (Speed::default(), now()));
            self.record(test, at);
            *active = None;
        }
    }

    pub fn record(&mut self, test: Speed, at: Moment) {
        if let Some((old, _)) = self.latest
            && old.download.is_some()
            && old.upload.is_some()
        {
            self.previous = self.latest;
        }
        self.latest = Some((test, at));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_run_never_replaces_the_comparison() {
        let mut results = Results::default();
        let full = Speed { download: Some(250.), upload: Some(80.), ..Speed::default() };
        results.record(full, Moment::default());
        results.record(Speed::default(), Moment::default());
        results.record(full, Moment::default());
        assert_eq!(results.previous.unwrap().0.download, Some(250.));
    }
}
