//! Looks up the names of addresses in the background.

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

/// Slow DNS servers must not hold up all other names.
const THREADS: usize = 4;

pub struct Lookup {
    /// Every address is asked once, whether it has a name or not.
    asked: HashSet<IpAddr>,
    questions: Sender<IpAddr>,
    answers: Mutex<Receiver<(IpAddr, String)>>,
    /// Set when the user turned lookups off: nothing more may be asked.
    stopped: Arc<AtomicBool>,
}

impl Drop for Lookup {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

impl Lookup {
    /// The threads end when this value is dropped, without asking for the
    /// addresses that still wait.
    pub fn start(site_name: fn(IpAddr) -> Option<String>) -> Self {
        let (questions, next) = channel();
        let (found, answers) = channel();
        let next = Arc::new(Mutex::new(next));
        let stopped = Arc::new(AtomicBool::new(false));
        for _ in 0..THREADS {
            let (next, found, stopped) = (Arc::clone(&next), found.clone(), Arc::clone(&stopped));
            std::thread::spawn(move || {
                loop {
                    // The lock is released before the lookup starts.
                    let address = next.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok(address) = address else { return };
                    if stopped.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(name) = site_name(address)
                        && found.send((address, name)).is_err()
                    {
                        return;
                    }
                }
            });
        }
        Self { asked: HashSet::new(), questions, answers: Mutex::new(answers), stopped }
    }

    pub fn ask(&mut self, address: IpAddr) {
        if self.asked.insert(address) {
            let _ = self.questions.send(address);
        }
    }

    /// Names found since the previous call.
    pub fn found(&self) -> Vec<(IpAddr, String)> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner).try_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    #[test]
    fn nothing_is_asked_after_turning_it_off() {
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let mut lookup = Lookup::start(|_| {
            ASKED.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(50));
            None
        });
        for last in 0..100 {
            lookup.ask([192, 0, 2, last].into());
        }
        drop(lookup);
        std::thread::sleep(Duration::from_millis(200));
        assert!(ASKED.load(Ordering::Relaxed) <= THREADS);
    }

    #[test]
    fn names_arrive_later_and_are_asked_once() {
        let mut lookup = Lookup::start(|address| address.is_ipv4().then(|| "one.example".into()));
        for address in ["1.1.1.1", "::1", "1.1.1.1"] {
            lookup.ask(address.parse().unwrap());
        }
        let started = Instant::now();
        let mut found = Vec::new();
        while found.is_empty() && started.elapsed() < Duration::from_secs(10) {
            found.extend(lookup.found());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(found, [([1, 1, 1, 1].into(), "one.example".to_owned())]);
        assert_eq!(lookup.asked.len(), 2);
    }
}
