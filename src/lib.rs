//! Bytewatch: live network usage per application, with no third-party code.

pub mod alerts;
pub mod calls;
pub mod collect;
#[cfg(target_os = "linux")]
mod dbus;
pub mod diagnosis;
pub mod fleet;
pub mod geo;
pub mod gfx;
pub mod history;
pub mod i18n;
mod json;
mod lookup;
pub mod mcp;
pub mod model;
pub mod newest;
pub mod origin;
pub mod platform;
pub mod quota;
pub mod remote;
pub mod run;
pub mod settings;
pub mod top;
pub mod ui;
pub mod units;
pub mod workloads;
