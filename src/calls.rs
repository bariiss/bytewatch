//! Notices calls and meetings by their traffic.
//!
//! Voice and video travel as a steady stream over UDP. The port tells the services
//! apart from everything else that uses UDP, such as websites and VPNs. Apps that
//! connect two people directly use any port, so those are known by name.

use crate::model::{AppId, Protocol, Remote, Traffic};
use std::collections::HashMap;

/// Apps that do little else over UDP than calls, in lower case.
const APPS: [&str; 8] =
    ["avconferenced", "discord", "facetime", "signal", "telegram", "viber", "whatsapp", "zoom.us"];
/// Bytes per second. Speech alone needs about twice as much.
const LEAST: f64 = 2_000.0;
/// Seconds of steady traffic that make a call.
const BEGIN: f64 = 8.0;
/// Seconds of silence that a call survives.
const END: f64 = 15.0;

/// Whether this connection can only be a call.
pub fn carries_call(app: &AppId, remote: Remote) -> bool {
    let known_port = matches!(
        remote.port,
        3478..=3481 // Teams, Meet, Zoom, WhatsApp and most others
            | 5004 | 9000 // Webex
            | 8801..=8810 // Zoom
            | 10_000 // Jitsi
            | 19_302..=19_309 // Meet
            | 22_466 // Slack
    );
    // DNS, time and websites.
    let ordinary = matches!(remote.port, 53 | 80 | 123 | 443 | 5353);
    let known_app = || APPS.contains(&app.name.to_lowercase().as_str());
    remote.protocol == Protocol::Udp && (known_port || (!ordinary && known_app()))
}

/// What to call the app of a call.
pub fn app_name(app: &AppId) -> &str {
    // The part of macOS that does the talking.
    if app.name == "avconferenced" { "FaceTime" } else { &app.name }
}

#[derive(Clone, Copy, Debug, Default)]
struct Talk {
    /// Seconds of steady traffic, less those of silence.
    level: f64,
    is_call: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Calls {
    talks: HashMap<AppId, Talk>,
}

impl Calls {
    /// `moved` is what each app exchanged over connections that carry calls.
    pub fn update(&mut self, moved: &HashMap<AppId, Traffic>, seconds: f64) {
        for id in moved.keys() {
            if !self.talks.contains_key(id) {
                self.talks.insert(id.clone(), Talk::default());
            }
        }
        self.talks.retain(|id, talk| {
            let traffic = moved.get(id).copied().unwrap_or_default();
            // Whoever only listens still sends a little.
            let steady = traffic.rx.max(traffic.tx) as f64 >= LEAST * seconds;
            talk.level = (talk.level + if steady { seconds } else { -seconds }).min(END);
            talk.is_call |= talk.level >= BEGIN;
            talk.level > 0.0
        });
    }

    /// The app with a call right now.
    pub fn app(&self) -> Option<&AppId> {
        self.talks.iter().filter(|(_, talk)| talk.is_call).map(|(id, _)| id).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(port: u16, protocol: Protocol) -> Remote {
        Remote { address: [8, 8, 8, 8].into(), port, protocol }
    }

    #[test]
    fn calls_are_told_from_other_traffic() {
        let is_call = |app: &str, port, protocol| carries_call(&app.into(), remote(port, protocol));
        assert!(is_call("Microsoft Teams", 3480, Protocol::Udp));
        assert!(is_call("Google Chrome", 19_305, Protocol::Udp));
        assert!(is_call("Discord", 50_012, Protocol::Udp));
        assert!(!is_call("Google Chrome", 443, Protocol::Udp));
        assert!(!is_call("Discord", 443, Protocol::Udp));
        assert!(!is_call("Microsoft Teams", 443, Protocol::Tcp));
        assert!(!is_call("wireguard-go", 51_820, Protocol::Udp));
        assert_eq!(app_name(&"avconferenced".into()), "FaceTime");
    }

    #[test]
    fn a_call_begins_after_some_seconds_and_survives_a_pause() {
        let mut calls = Calls::default();
        let mut go = |seconds, rx| {
            let moved = [(AppId::from("Teams"), Traffic { rx, tx: 90 })].into();
            (0..seconds).for_each(|_| calls.update(&moved, 1.0));
            calls.app().is_some()
        };
        assert!(!go(7, 5_000));
        assert!(go(1, 5_000));
        assert!(go(60, 5_000));
        assert!(go(14, 100));
        assert!(!go(1, 100));
        assert!(!go(100, 100));
    }
}
