//! Session-only sharing cover. Keep measuring without exposing the underlying
//! page, its search, toasts, app names or their click targets.
use super::{App, theme::Theme};
use crate::gfx::Align;

impl App {
    pub(super) fn draw_shield(&mut self, theme: Theme) {
        let key = if cfg!(target_os = "macos") { "Cmd+P" } else { "Ctrl+P" };
        let (w, h) = self.size;
        let t = self.texts();
        let rate = self.live.overall.rate;
        let units = self.units();
        let speed = format!("↓ {}     ↑ {}", units.rate(rate.rx), units.rate(rate.tx));
        let large = w > 420.;
        let y = h * 0.5;
        let center = Align::Center;
        if h < 64. {
            let line = self.canvas.elide(&format!("{key}    {speed}"), 12., w - 20.);
            self.canvas.text(&line, (w * 0.5, y), 12., theme.text, center);
            return;
        }
        let step = if large { 42. } else { 20. };
        let size = if large { 24. } else { 14. };
        let speed = self.canvas.elide(&speed, size, w - 18.);
        let label = self.canvas.elide(t.screen_sharing, 13., w - 18.);
        self.canvas.text(&label, (w * 0.5, y - step), 13., theme.muted, center);
        self.canvas.text(&speed, (w * 0.5, y), size, theme.text, center);
        self.canvas.text(key, (w * 0.5, y + step), 13., theme.accent, center);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{Event, Font, Host, Key, Response};

    #[test]
    fn sharing_blocks_copy_and_hides_underlying_page_and_menu() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        app.app_query = "internal".to_owned();
        let cover = Event::Key(Key::ScreenSharing);
        assert_eq!(app.handle(cover), Response::SettingsChanged);
        let first = app.render(840, 680, 1., true).to_vec();
        app.show_settings();
        assert_eq!(app.render(840, 680, 1., true), first);
        assert!(app.links.is_empty());
        assert!(app.status_menu(None, true, None).apps.is_empty());
        assert_eq!(app.handle(Event::Key(Key::Copy)), Response::Nothing);
        assert_eq!(app.handle(cover), Response::SettingsChanged);
        assert!(!app.sharing);
        assert_ne!(app.render(840, 680, 1., true), first);
    }
}
