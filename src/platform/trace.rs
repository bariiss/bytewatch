//! One bounded, user-requested diagnostic for a peer from the local traffic log.
//! Never launch a program, resolve names or request additional privileges.
use std::net::IpAddr;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(unix)]
use unix::probe;
#[cfg(windows)]
use windows::probe;

pub(crate) const MAX: u8 = 24;
const WAIT: Duration = Duration::from_millis(900);
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Hop {
    pub number: u8,
    pub address: Option<IpAddr>,
    pub ms: Option<f64>,
    pub unreachable: bool,
}

pub(crate) fn allowed(ip: IpAddr) -> bool {
    if crate::geo::is_local(ip) {
        return false;
    }
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            v.octets()[0] != 0
                && v.octets()[0] < 224
                && !v.is_documentation()
                && !(v.octets()[0] == 198 && (18..=19).contains(&v.octets()[1]))
        }
        IpAddr::V6(v) => {
            v.segments()[0] & 0xe000 == 0x2000
                && v.segments()[..2] != [0x2001, 0xdb8]
                && (v.segments()[0] & 0xfff0) != 0x3ff0
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Ready,
    Running,
    Reached,
    Incomplete,
    Unavailable,
}

pub(crate) struct Trace {
    pub target: IpAddr,
    pub hops: Vec<Hop>,
    pub state: State,
    worker: Option<Worker>,
    pub scroll: f32,
}

struct Worker {
    stop: Arc<AtomicBool>,
    receiver: mpsc::Receiver<std::io::Result<Hop>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Trace {
    pub fn new(target: IpAddr) -> Self {
        Self {
            target: target.to_canonical(),
            hops: Vec::new(),
            state: State::Ready,
            worker: None,
            scroll: 0.,
        }
    }

    pub fn start(&mut self) {
        if self.worker.is_some() || !allowed(self.target) {
            return;
        }
        self.hops.clear();
        self.scroll = 0.;
        self.state = State::Running;
        let ip = self.target;
        let (send, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let result = std::thread::Builder::new().name("route check".into()).spawn(move || {
            for number in 1..=MAX {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                let result = probe(ip, number);
                let done = !result.as_ref().is_ok_and(|hop| hop.address != Some(ip) && !hop.unreachable);
                if send.send(result).is_err() || done {
                    break;
                }
            }
        });
        if result.is_ok() {
            self.worker = Some(Worker { stop, receiver });
        } else {
            self.state = State::Unavailable;
        }
    }

    pub fn poll(&mut self) {
        let Some(worker) = &self.worker else { return };
        loop {
            match worker.receiver.try_recv() {
                Ok(Ok(hop)) => self.hops.push(hop),
                Ok(Err(_)) => {
                    self.state = State::Unavailable;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.state =
                        if self.hops.last().is_some_and(|h| h.address == Some(self.target) && !h.unreachable)
                        {
                            State::Reached
                        } else {
                            State::Incomplete
                        };
                    break;
                }
            }
        }
        self.worker = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn polling_preserves_timeouts_and_distinguishes_blocked_incomplete_and_reached() {
        let target = [8, 8, 8, 8].into();
        let gap = Hop { number: 1, address: None, ms: None, unreachable: false };
        let reply = Hop { number: 2, address: Some(target), ms: Some(3.), unreachable: false };
        for (result, expected) in [
            (Ok(reply), State::Reached),
            (Ok(Hop { unreachable: true, ..reply }), State::Incomplete),
            (Err(std::io::ErrorKind::PermissionDenied.into()), State::Unavailable),
        ] {
            let (send, receiver) = mpsc::channel();
            let mut trace = Trace::new(target);
            trace.state = State::Running;
            let stop = Arc::new(AtomicBool::new(false));
            trace.worker = Some(Worker { stop: stop.clone(), receiver });
            send.send(Ok(gap)).unwrap();
            trace.poll();
            assert_eq!(trace.state, State::Running);
            assert_eq!(trace.hops, [gap]);
            send.send(result).unwrap();
            drop(send);
            trace.poll();
            assert_eq!(trace.state, expected);
            assert!(stop.load(Ordering::Acquire));
        }
    }

    #[test]
    fn trace_requires_explicit_start_and_ignores_local_peers() {
        for addr in [
            "127.0.0.1",
            "10.1.1.1",
            "::1",
            "::ffff:192.168.1.1",
            "fc00::1",
            "169.254.1.1",
            "224.0.0.1",
            "100.64.1.2",
            "192.0.2.4",
        ] {
            let mut trace = Trace::new(addr.parse().unwrap());
            trace.start();
            assert_eq!(trace.state, State::Ready);
            assert!(trace.worker.is_none());
        }
        let t = Trace::new("1.1.1.1".parse().unwrap());
        assert!(allowed(t.target) && t.worker.is_none());
    }

    #[test]
    #[ignore = "Requires local ICMP support. Never contacts another machine."]
    fn native_echo_on_loopback() {
        for addr in ["127.0.0.1", "::1"] {
            let ip = addr.parse().unwrap();
            let hop = probe(ip, 1).unwrap();
            assert_eq!(hop.address, Some(ip));
            assert!(!hop.unreachable && hop.ms.is_some());
        }
    }
}
