//! Finds the way of a connection by the address it uses on this computer.

use crate::model::Route;
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// Addresses of this computer with the way they stand for. `None` is an
/// interface that says nothing, such as a bridge.
pub type Addresses = HashMap<IpAddr, Option<Route>>;

pub struct Routes {
    read: fn() -> Addresses,
    known: Addresses,
    checked: Option<Instant>,
}

impl Routes {
    pub fn new(read: fn() -> Addresses) -> Self {
        Self { read, known: Addresses::new(), checked: None }
    }

    /// Call this before a round of `find`.
    pub fn refresh(&mut self) {
        const OLD: Duration = Duration::from_secs(5);
        if self.checked.is_none_or(|checked| checked.elapsed() >= OLD) {
            (self.known, self.checked) = ((self.read)(), Some(Instant::now()));
        }
    }

    pub fn find(&self, address: IpAddr) -> Option<Route> {
        self.known.get(&address.to_canonical()).copied().flatten()
    }
}
