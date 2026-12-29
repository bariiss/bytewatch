//! What the window needs from the system it runs on.

use crate::gfx::{DrawText, Image};
use crate::origin::Origin;
use crate::quota::Moment;
use crate::settings::Folder;
use std::net::IpAddr;

/// The default does nothing and remembers nothing, for tests and pictures.
#[derive(Clone)]
pub struct Host {
    /// Finds the icon of a program by its path.
    pub icon: fn(&str) -> Option<Image>,
    pub draw_text: Option<DrawText>,
    /// Asks the DNS server for the name of an address, which can take seconds.
    pub site_name: fn(&IpAddr) -> Option<String>,
    /// Finds out who made the program at a path, which can take a moment.
    pub origin: fn(&String) -> Option<Origin>,
    pub now: fn() -> Moment,
    /// Changes with every start of the system. Empty if unknown.
    pub boot: String,
    /// Where settings are stored.
    pub folder: Folder,
    /// Path of this program, for others that start it.
    pub program: String,
    /// Codes of the languages the user prefers, best first.
    pub languages: Vec<String>,
    /// Turns opening at login on or off, or only tells whether it is on.
    /// `None` when the system does not support it.
    pub open_at_login: fn(Option<bool>) -> Option<bool>,
    /// Whether the user told the system not to show our notifications.
    pub notifications_off: fn() -> bool,
    /// Whether the program can go on without a window.
    pub has_status_item: bool,
    /// Whether text fits next to the icon that leads to the program.
    pub status_item_has_text: bool,
    /// The system does not say which ports its own services keep open.
    pub hides_system_ports: bool,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            icon: |_| None,
            draw_text: None,
            site_name: |_| None,
            origin: |_| None,
            now: Moment::default,
            boot: String::new(),
            folder: Folder::default(),
            program: String::new(),
            languages: Vec::new(),
            open_at_login: |_| None,
            notifications_off: || false,
            has_status_item: false,
            status_item_has_text: false,
            hides_system_ports: false,
        }
    }
}
