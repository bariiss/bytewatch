//! Who waits for connections.

use super::sockets::Listening;
use super::{Inode, proc};
use crate::collect::owners::Owners;
use crate::model::{Listener, Owner, UNATTRIBUTED};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub struct Listeners {
    /// `None` for programs of others that we may not look into.
    known: HashMap<Inode, Option<Arc<Owner>>>,
    owners: Owners,
}

impl Listeners {
    /// Looks through all processes only when a new port was opened.
    pub fn name(&mut self, listening: &[Listening]) -> Vec<Listener> {
        if listening.iter().any(|socket| !self.known.contains_key(&socket.inode)) {
            let mut found = proc::socket_owners(&mut self.owners);
            self.known = listening.iter().map(|s| (s.inode, found.remove(&s.inode))).collect();
        }
        let name = |socket: &Listening| {
            let owner = self.known.get(&socket.inode).cloned().flatten();
            let owner = owner.unwrap_or_else(|| Arc::new(Owner::from(UNATTRIBUTED)));
            Listener { owner, address: socket.address, port: socket.port }
        };
        listening.iter().map(name).collect()
    }
}
