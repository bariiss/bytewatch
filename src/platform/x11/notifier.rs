//! Desktop notifications.
//!
//! The connection stays open, because some desktops remove the messages of a
//! program that left the bus.

use crate::dbus::{Body, Bus};
use crate::ui::TITLE;
use std::io;
use std::sync::mpsc::{Receiver, Sender, channel};

/// Shows messages from a thread of its own, so a slow desktop holds up nothing.
pub struct Notifier(Sender<String>);

impl Notifier {
    pub fn start() -> Self {
        let (sender, messages) = channel();
        std::thread::spawn(move || deliver(&messages));
        Self(sender)
    }

    pub fn show(&self, message: String) {
        let _ = self.0.send(message);
    }
}

fn deliver(messages: &Receiver<String>) {
    let mut bus = None;
    while let Ok(message) = messages.recv() {
        // A connection that broke in the meantime gets a second chance.
        let mut result = Err(io::Error::other("not connected"));
        for _ in 0..2 {
            result = match &mut bus {
                Some(bus) => notify(bus, &message),
                None => Bus::session().and_then(|new| notify(bus.insert(new), &message)),
            };
            if result.is_ok() {
                break;
            }
            bus = None;
        }
        if let Err(error) = result {
            eprintln!("bytewatch: cannot show a notification: {error}");
        }
    }
}

fn notify(bus: &mut Bus, message: &str) -> io::Result<()> {
    const DEFAULT_TIME: i32 = -1;
    let mut body = Body::default();
    body.text(TITLE);
    body.number(0); // Replaces no other message.
    body.text("bytewatch");
    body.text(TITLE);
    // Many desktops read the text as markup.
    body.text(&message.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;"));
    body.number(0); // No buttons.
    body.number(0); // No hints, whose entries would start at a multiple of 8.
    body.align(8);
    body.number(DEFAULT_TIME.cast_unsigned());
    let service = "org.freedesktop.Notifications";
    bus.call(service, "/org/freedesktop/Notifications", service, "Notify", "susssasa{sv}i", &body.0)?;
    Ok(())
}
