//! Asks the system in the background for what can take long: names of addresses, and
//! who made a program.

use std::collections::HashSet;
use std::hash::Hash;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

pub struct Lookup<Q, A> {
    /// Everything is asked once, whether there is an answer or not.
    asked: HashSet<Q>,
    questions: Sender<Q>,
    answers: Mutex<Receiver<(Q, A)>>,
    /// Set when the user turned lookups off: nothing more may be asked.
    stopped: Arc<AtomicBool>,
}

impl<Q, A> Drop for Lookup<Q, A> {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

impl<Q, A> Lookup<Q, A>
where
    Q: Clone + Eq + Hash + Send + 'static,
    A: Send + 'static,
{
    /// With more than one thread, a slow answer does not hold up all others. The
    /// threads end when this value is dropped, without asking what still waits.
    pub fn start(threads: usize, ask: impl Fn(&Q) -> Option<A> + Copy + Send + 'static) -> Self {
        let (questions, next) = channel::<Q>();
        let (found, answers) = channel();
        let next = Arc::new(Mutex::new(next));
        let stopped = Arc::new(AtomicBool::new(false));
        for _ in 0..threads {
            let (next, found, stopped) = (Arc::clone(&next), found.clone(), Arc::clone(&stopped));
            std::thread::spawn(move || {
                loop {
                    // The lock is released before the lookup starts.
                    let question = next.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok(question) = question else { return };
                    if stopped.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(answer) = ask(&question)
                        && found.send((question, answer)).is_err()
                    {
                        return;
                    }
                }
            });
        }
        Self { asked: HashSet::new(), questions, answers: Mutex::new(answers), stopped }
    }

    pub fn ask(&mut self, question: &Q) {
        if !self.asked.contains(question) {
            self.asked.insert(question.clone());
            let _ = self.questions.send(question.clone());
        }
    }

    /// Answers since the previous call.
    pub fn found(&self) -> Vec<(Q, A)> {
        self.answers.lock().unwrap_or_else(PoisonError::into_inner).try_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::IpAddr;
    use std::sync::atomic::AtomicUsize;
    use std::time::{Duration, Instant};

    #[test]
    fn nothing_is_asked_after_turning_it_off() {
        const THREADS: usize = 4;
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let mut lookup = Lookup::<IpAddr, String>::start(THREADS, |_| {
            ASKED.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(50));
            None
        });
        for last in 0..100 {
            lookup.ask(&[192, 0, 2, last].into());
        }
        drop(lookup);
        std::thread::sleep(Duration::from_millis(200));
        assert!(ASKED.load(Ordering::Relaxed) <= THREADS);
    }

    #[test]
    fn names_arrive_later_and_are_asked_once() {
        let mut lookup =
            Lookup::start(4, |address: &IpAddr| address.is_ipv4().then(|| "one.example".to_owned()));
        for address in ["1.1.1.1", "::1", "1.1.1.1"] {
            lookup.ask(&address.parse().unwrap());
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
