//! Asks NetworkManager whether data costs money. It knows the hotspots of phones
//! and what the user chose in the network settings.

use crate::dbus::{Body, Bus};
use std::io;

/// Returns the question. The connection stays open between two answers.
pub fn question() -> impl FnMut() -> bool + Send {
    let mut bus = None;
    move || {
        let answer = match &mut bus {
            Some(bus) => ask(bus),
            None => Bus::system().and_then(|new| ask(bus.insert(new))),
        };
        if answer.is_err() {
            bus = None;
        }
        answer.unwrap_or(false)
    }
}

fn ask(bus: &mut Bus) -> io::Result<bool> {
    const YES: u32 = 1;
    const PROBABLY: u32 = 3;
    let service = "org.freedesktop.NetworkManager";
    let mut body = Body::default();
    body.text(service);
    body.text("Metered");
    let properties = "org.freedesktop.DBus.Properties";
    let answer = bus.call(service, "/org/freedesktop/NetworkManager", properties, "Get", "ss", &body.0)?;
    Ok(matches!(answer.variant_number(), Some(YES | PROBABLY)))
}
