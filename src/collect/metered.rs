//! Whether data costs money on the current network, as far as the system knows.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(5);

/// The last answer of the system. "No" while there is none.
#[derive(Debug)]
pub struct Metered(Arc<AtomicBool>);

impl Metered {
    /// Asks from a thread of its own, because an answer can take a while.
    pub fn watch(mut ask: impl FnMut() -> bool + Send + 'static) -> Self {
        let answer = Arc::new(AtomicBool::new(false));
        let shared = Arc::downgrade(&answer);
        // Without the thread, nothing counts as metered.
        let _ = std::thread::Builder::new().name("metered".into()).spawn(move || {
            while let Some(answer) = shared.upgrade() {
                answer.store(ask(), Ordering::Relaxed);
                drop(answer);
                std::thread::sleep(EVERY);
            }
        });
        Self(answer)
    }

    pub fn get(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}
