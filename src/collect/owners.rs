//! Ties a process to an app and to the programs that started it.

use super::names::{self, Program};
use crate::model::{AppId, Owner};
use std::collections::HashMap;
use std::sync::Arc;

/// What the operating system knows about a process.
#[derive(Clone, Debug)]
pub struct Process {
    pub parent: u32,
    /// Start time in any unit. Process ids are reused, so this tells two
    /// processes with the same id apart.
    pub started: u64,
    /// Path of the program, or just its name when the path is off limits.
    pub path: String,
}

/// Remembers owners, because a process or its parents may end before all of its
/// traffic is counted.
#[derive(Debug, Default)]
pub struct Owners {
    known: HashMap<u32, (u64, Arc<Owner>)>,
}

impl Owners {
    /// `None` when the process ended before it was ever looked at.
    pub fn find(
        &mut self,
        pid: u32,
        process: impl Fn(u32) -> Option<Process>,
        arguments: impl Fn(u32) -> Vec<String>,
        container: impl Fn(u32) -> Option<String>,
    ) -> Option<Arc<Owner>> {
        let running = process(pid);
        if let Some((started, owner)) = self.known.get(&pid)
            // A process can turn into another program, such as "runc" into what it starts.
            && running.as_ref().is_none_or(|p| p.started == *started && p.path == owner.path)
        {
            return Some(Arc::clone(owner));
        }
        let running = running?;
        let started = running.started;
        let owner = Arc::new(trace(pid, running, process, arguments, container)?);
        self.known.insert(pid, (started, Arc::clone(&owner)));
        Some(owner)
    }

    #[cfg(windows)]
    pub fn forget(&mut self, pid: u32) {
        self.known.remove(&pid);
    }

    /// Drops processes that are no longer running.
    #[cfg(any(test, not(windows)))]
    pub fn forget_ended(&mut self, process: impl Fn(u32) -> Option<Process>) {
        self.known.retain(|pid, (started, _)| process(*pid).is_some_and(|p| p.started == *started));
    }
}

/// Walks from a process up to the program that started it all.
fn trace(
    pid: u32,
    mut current: Process,
    process: impl Fn(u32) -> Option<Process>,
    arguments: impl Fn(u32) -> Vec<String>,
    container: impl Fn(u32) -> Option<String>,
) -> Option<Owner> {
    const DEEPEST: usize = 32;
    let Program { name, label } = names::program(&current.path, || arguments(pid))?;
    let path = current.path.clone();
    let mut processes = vec![pid];
    let mut starters = Vec::new();
    while current.parent > 1 && processes.len() < DEEPEST && !processes.contains(&current.parent) {
        let parent = current.parent;
        // A "parent" younger than its child is another process with a reused id.
        let Some(next) = process(parent).filter(|p| p.started <= current.started) else { break };
        processes.push(parent);
        starters.extend(names::program(&next.path, || arguments(parent)).map(|program| program.name));
        current = next;
    }
    let mut via = names::visible_starters(&name, starters);
    via.extend(container(pid));
    Some(Owner { app: AppId { name: label, via }, processes, path })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system(id: u32) -> Option<Process> {
        let (parent, started, path) = match id {
            1 => (0, 0, "/sbin/launchd"),
            10 => (1, 5, "/Applications/Terminal.app/Contents/MacOS/Terminal"),
            11 => (10, 6, "/usr/bin/login"),
            12 => (11, 6, "/bin/zsh"),
            13 => (12, 7, "/usr/local/bin/node"),
            14 => (13, 8, "/bin/sh"),
            15 => (14, 9, "/usr/bin/curl"),
            20 => (15, 3, "/usr/bin/ssh"), // Older than its "parent".
            30 => (31, 1, "/a"),
            31 => (30, 1, "/b"),
            _ => return None,
        };
        Some(Process { parent, started, path: path.into() })
    }

    fn arguments(id: u32) -> Vec<String> {
        let line =
            if id == 13 { "node /usr/local/lib/node_modules/npm/bin/npm-cli.js install" } else { "sh -c x" };
        line.split(' ').map(str::to_owned).collect()
    }

    fn no_container(_: u32) -> Option<String> {
        None
    }

    #[test]
    fn names_the_programs_that_started_a_process() {
        let owner = Owners::default().find(15, system, arguments, no_container).unwrap();
        assert_eq!(owner.app.name, "curl");
        assert_eq!(owner.app.via, ["npm", "Terminal"]);
        assert_eq!(owner.processes, [15, 14, 13, 12, 11, 10]);
        let npm = Owners::default().find(13, system, arguments, no_container).unwrap();
        assert_eq!((npm.app.name.as_str(), npm.app.via.as_slice()), ("npm (node)", &["Terminal".into()][..]));
    }

    #[test]
    fn the_container_comes_last() {
        let container = |id| (id == 15).then(|| "web container".to_owned());
        let owner = Owners::default().find(15, system, arguments, container).unwrap();
        assert_eq!(owner.app.via, ["npm", "Terminal", "web container"]);
    }

    #[test]
    fn survives_reused_ids_and_loops() {
        assert_eq!(Owners::default().find(20, system, arguments, no_container).unwrap().processes, [20]);
        assert_eq!(Owners::default().find(30, system, arguments, no_container).unwrap().processes, [30, 31]);
    }

    #[test]
    fn remembers_a_process_until_its_id_is_reused() {
        let mut owners = Owners::default();
        let first = owners.find(15, system, arguments, no_container).unwrap();
        let ended = owners.find(15, |_| None, arguments, no_container).unwrap();
        assert_eq!(first, ended);
        let reused = |_| Some(Process { parent: 1, started: 99, path: "/usr/bin/git".into() });
        assert_eq!(owners.find(15, reused, arguments, no_container).unwrap().app, AppId::from("git"));
        let turned = |_| Some(Process { parent: 1, started: 99, path: "/usr/bin/ssh".into() });
        assert_eq!(owners.find(15, turned, arguments, no_container).unwrap().app, AppId::from("ssh"));
        owners.forget_ended(|_| None);
        assert!(owners.find(15, |_| None, arguments, no_container).is_none());
    }
}
