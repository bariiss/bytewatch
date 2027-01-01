//! What the window needs from the system it runs on.

use crate::gfx::{DrawText, Image};
use crate::newest::Version;
use crate::origin::Source;
use crate::quota::Moment;
use crate::settings::Folder;
use std::net::{IpAddr, Ipv4Addr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    V4,
    V6,
}

/// Two ends of the same measurement, even when a VPN or proxy is in use.
#[derive(Clone, Copy, Debug)]
pub struct IpInfo {
    pub public: IpAddr,
    pub local: IpAddr,
}

/// A local snapshot. No network requests or SSID collection.
#[derive(Debug, Default)]
pub struct Network {
    pub interface: Option<String>,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<IpAddr>,
    pub wifi_dbm: Option<i16>,
}

/// Results in seconds and percent. Missing measurements are never treated as zero.
#[derive(Debug, Default)]
pub struct Diagnostics {
    pub gateway: Option<Ipv4Addr>,
    pub latency: Option<f64>,
    pub loss: Option<f64>,
    pub dns: Option<f64>,
}

/// The default does nothing and remembers nothing, for tests and pictures.
#[derive(Clone)]
pub struct Host {
    /// Finds the icon of a program by its path.
    pub icon: fn(&str) -> Option<Image>,
    pub draw_text: Option<DrawText>,
    /// Asks the DNS server for the name of an address, which can take seconds.
    pub site_name: fn(&IpAddr) -> Option<String>,
    /// Finds out who made a program.
    pub origins: Source,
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
    /// Path of a program in the form that the user knows, or `None` when it cannot be
    /// shown in its folder.
    pub file: fn(&str) -> Option<String>,
    /// Asks GitHub for the newest version, which can take seconds.
    pub newest: fn() -> Option<Version>,
    /// Only called on a worker after an explicit request in a local window.
    pub public_ip: fn(Family) -> Option<IpInfo>,
    pub network: fn() -> Network,
    /// Fingerprint of the default gateway, looked up off the UI thread.
    pub profile_network: fn() -> Option<u64>,
    /// Whether a non-built-in display is active, when known.
    pub on_battery: fn() -> bool,
    pub external_display: fn() -> Option<bool>,
    pub test_connection: fn() -> Diagnostics,
    pub check_internet: fn(&std::sync::atomic::AtomicBool) -> Option<bool>,
    pub check_dns: fn() -> Option<f64>,
    pub test_speed: fn(&std::sync::atomic::AtomicBool) -> super::Speed,
    /// What to type for the newest version. Empty when it has to be downloaded.
    pub update_command: &'static str,
    /// Fixed Homebrew installer. Requires a manual click or explicit opt-in.
    pub install_update: Option<fn(Version) -> bool>,
    /// The other computer, if the window shows one.
    pub remote: Option<String>,
}

impl Host {
    /// For a window about another computer. Paths, icons and makers of programs would be
    /// those of this one, and alerts, limits and assistants belong to its own window.
    pub fn watching(self, computer: &str, hides_system_ports: bool) -> Self {
        let nothing = Self::default();
        Self {
            icon: nothing.icon,
            origins: nothing.origins,
            program: nothing.program,
            public_ip: nothing.public_ip,
            network: nothing.network,
            on_battery: nothing.on_battery,
            profile_network: nothing.profile_network,
            external_display: nothing.external_display,
            test_connection: nothing.test_connection,
            check_internet: nothing.check_internet,
            check_dns: nothing.check_dns,
            test_speed: nothing.test_speed,
            open_at_login: nothing.open_at_login,
            newest: nothing.newest,
            install_update: None,
            update_command: "",
            has_status_item: false,
            status_item_has_text: false,
            file: nothing.file,
            remote: Some(computer.to_owned()),
            hides_system_ports,
            ..self
        }
    }
}

impl Default for Host {
    fn default() -> Self {
        Self {
            icon: |_| None,
            draw_text: None,
            site_name: |_| None,
            origins: Source { stamp: |_| None, origin: |_| None },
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
            file: |_| None,
            newest: || None,
            public_ip: |_| None,
            network: Network::default,
            profile_network: || None,
            external_display: || None,
            on_battery: || false,
            test_connection: Diagnostics::default,
            check_internet: |_| None,
            check_dns: || None,
            test_speed: |_| super::Speed::default(),
            update_command: "",
            install_update: None,
            remote: None,
        }
    }
}
