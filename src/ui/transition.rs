//! Short, interruptible fades for the native window. The canvas and all hit
//! targets always belong to the destination. Only the displayed pixels lag.
use super::{Action, App, Choice, Group, View};
use std::time::{Duration, Instant};

const DURATION: Duration = Duration::from_millis(144);
// One temporary buffer through 4K UHD. Halve the wakeup rate on big displays.
const MAX_PIXELS: usize = 8 * 1024 * 1024;

fn frame_interval(pixels: usize) -> Duration {
    Duration::from_millis(if pixels > MAX_PIXELS / 2 { 32 } else { 16 })
}

#[derive(PartialEq)]
enum Screen {
    List { view: View, group: Group, selected: Option<Choice>, country_map: bool, app_map: bool },
    Page(Option<Action>),
    Map,
    Peer,
    Trace,
    About,
}

#[derive(Default)]
pub(super) struct Transition {
    last: Option<Screen>,
    scale: f32,
    dark: bool,
    full_screen: bool,
    fade: Option<Fade>,
    pub(super) dirty: bool,
}

struct Fade {
    pixels: Vec<u32>,
    start: Instant,
    remaining: f32,
}

impl Fade {
    fn advance(&mut self, target: &[u32], elapsed: Duration) {
        // Quadratic ease-out with some of the new screen visible immediately.
        // Work from the last displayed mix, so an interruption needs no copy.
        let remaining = 0.88 * (1. - elapsed.as_secs_f32() / DURATION.as_secs_f32()).powi(2);
        let alpha = ((1. - remaining / self.remaining) * 256.).round() as u32;
        if alpha == 0 {
            return;
        }
        self.remaining = remaining;
        for (pixel, &to) in self.pixels.iter_mut().zip(target) {
            // Red and blue fit in separate 16-bit lanes, including rounding.
            let mix =
                |mask, half| (((*pixel & mask) * (256 - alpha) + (to & mask) * alpha + half) >> 8) & mask;
            *pixel = mix(0xff00ff, 0x800080) | mix(0x00ff00, 0x008000);
        }
    }
}

impl App {
    fn screen(&self) -> Screen {
        if self.about {
            Screen::About
        } else if let Some(open) = &self.page {
            Screen::Page(open.report)
        } else if let Some(stream) = &self.stream {
            if stream.inspecting() {
                Screen::Peer
            } else if stream.trace.is_some() {
                Screen::Trace
            } else {
                Screen::Map
            }
        } else {
            Screen::List {
                view: self.view,
                group: self.group,
                selected: self.selected.clone(),
                country_map: self.country_map,
                app_map: self.app_map.is_some(),
            }
        }
    }

    pub(crate) fn cancel_transition(&mut self) {
        self.transition = Transition::default();
    }

    pub(crate) fn paint_delay(&self) -> Option<Duration> {
        let map = self
            .map_delay()
            .or_else(|| if self.stream_visible() { self.stream.as_ref()?.delay() } else { None });
        let Some(fade) = &self.transition.fade else { return map };
        let remaining = DURATION.saturating_sub(fade.start.elapsed());
        let frame = frame_interval(fade.pixels.len()).min(remaining);
        Some(map.map_or(frame, |delay| delay.min(frame)))
    }

    pub(crate) fn render_window(
        &mut self,
        width: usize,
        height: usize,
        scale: f32,
        system_dark: bool,
        animate: bool,
    ) -> &[u32] {
        self.resume_map_if_visible();
        if self.stream_visible()
            && let Some(s) = &mut self.stream
        {
            let motion = animate
                && self.settings.flow_motion
                && !self.power.battery
                && width.saturating_mul(height) <= 3_000_000;
            s.animate(Instant::now(), motion);
        }
        let moving = self.map_moving();
        self.advance_map(Instant::now());
        if !animate
            || self.sharing
            || self.settings.privacy
            || self.is_small()
            || width.saturating_mul(height) > MAX_PIXELS
        {
            self.cancel_transition();
            self.draw_frame(width, height, scale, system_dark);
            return &self.canvas.pixels;
        }

        let screen = self.screen();
        let dark = self.is_dark(system_dark);
        let state = &mut self.transition;
        if self.canvas.width != width
            || self.canvas.height != height
            || scale != state.scale
            || state.dark != dark
            || state.full_screen != self.full_screen
            || moving
        {
            *state = Transition { scale, dark, full_screen: self.full_screen, ..Default::default() };
        }
        let changed = state.last.as_ref().is_some_and(|old| *old != screen);
        state.last = Some(screen);
        if changed {
            let pixels = match state.fade.take() {
                Some(fade) => fade.pixels,
                None => std::mem::take(&mut self.canvas.pixels),
            };
            self.draw_frame(width, height, scale, system_dark);
            self.transition.fade = Some(Fade { pixels, start: Instant::now(), remaining: 1. });
        } else if state.fade.is_none() || state.dirty {
            // Animation-only wakeups reuse the destination, including maps and
            // reports. Input and measurements can still update it at any time.
            self.draw_frame(width, height, scale, system_dark);
        }
        self.transition.dirty = false;
        let target = &self.canvas.pixels;
        let fade = &mut self.transition.fade;
        if let Some(mut current) = fade.take() {
            let elapsed = current.start.elapsed();
            if elapsed < DURATION {
                current.advance(target, elapsed);
                return &fade.insert(current).pixels;
            }
        }
        target
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{Event, Font, Host, Key};

    fn window(app: &mut App) -> &[u32] {
        app.render_window(560, 460, 1., true, true)
    }

    #[test]
    fn blend_preserves_channels_and_moves_towards_the_destination() {
        let mut fade = Fade {
            pixels: vec![0xff0000, 0x00ffff, 0xffffff, 0x123456],
            start: Instant::now(),
            remaining: 1.,
        };
        let to = [0x00ffff, 0xff0000, 0xffffff, 0x123456];
        fade.advance(&to, Duration::ZERO);
        assert_eq!(fade.pixels, [0xe01f1f, 0x1fe0e0, 0xffffff, 0x123456]);
        fade.advance(&to, DURATION / 2);
        assert_eq!(fade.pixels, [0x38c7c7, 0xc73838, 0xffffff, 0x123456]);
    }

    #[test]
    fn navigation_reuses_the_target_and_quick_input_retargets_the_visible_frame() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        let old = window(&mut app).as_ptr();
        assert!(app.paint_delay().is_none());
        app.handle(Event::Key(Key::Tab));
        assert_eq!(window(&mut app).as_ptr(), old);
        assert_eq!(app.view, View::Quality);
        assert!(app.paint_delay().is_some_and(|delay| delay <= frame_interval(560 * 460)));
        assert_ne!(app.transition.fade.as_ref().unwrap().pixels, app.canvas.pixels);

        // Hold elapsed time at zero even when a debug draw takes longer than
        // the fade itself. A timer paint must not rebuild the destination.
        app.transition.fade.as_mut().unwrap().start += Duration::from_secs(60);
        app.canvas.pixels[0] = 0xdeadbe;
        window(&mut app);
        assert_eq!(app.canvas.pixels[0], 0xdeadbe);
        app.handle(Event::PointerMoved(100., 200.));
        window(&mut app);
        assert_ne!(app.canvas.pixels[0], 0xdeadbe);
        app.handle(Event::Key(Key::Tab));
        assert_eq!(window(&mut app).as_ptr(), old);
        assert_eq!(app.view, View::Ports);

        app.transition.fade.as_mut().unwrap().start -= DURATION;
        let final_frame = window(&mut app).as_ptr();
        assert_eq!(final_frame, app.canvas.pixels.as_ptr());
        assert!(app.paint_delay().is_none());
        assert!(app.transition.fade.is_none());
        app.handle(Event::Scroll(20.));
        window(&mut app);
        assert!(app.paint_delay().is_none());
    }

    #[test]
    fn sharing_privacy_and_hiding_forget_both_sides_of_a_transition() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        window(&mut app);
        app.show_settings();
        window(&mut app);
        assert!(app.transition.fade.is_some());
        let cover = Event::Key(Key::ScreenSharing);
        app.handle(cover);
        assert!(app.transition.fade.is_none());
        let shield = window(&mut app).to_vec();
        assert_eq!(shield, app.render(560, 460, 1., true));
        app.handle(cover);
        window(&mut app);
        assert!(app.paint_delay().is_none());

        app.show_report(Action::Events);
        window(&mut app);
        assert!(app.transition.fade.is_some());
        app.apply_action(Action::Privacy(true));
        assert!(app.transition.fade.is_none());
        window(&mut app);
        assert!(app.transition.last.is_none());
        app.apply_action(Action::Privacy(false));
        window(&mut app);
        assert!(app.paint_delay().is_none());

        app.close_page();
        window(&mut app);
        assert!(app.transition.fade.is_some());
        app.stop_monitors();
        assert!(app.transition.last.is_none());
        app.show(View::Ports);
        window(&mut app);
        assert!(app.paint_delay().is_none());
    }

    #[test]
    fn large_windows_use_fewer_wakeups() {
        assert_eq!(frame_interval(1760 * 1440), Duration::from_millis(16));
        assert_eq!(frame_interval(3024 * 1964), Duration::from_millis(32));
        assert_eq!(frame_interval(3840 * 2160), Duration::from_millis(32));
    }

    #[test]
    fn app_detail_back_and_peer_to_trace_are_distinct_screens() {
        use crate::platform::trace::{State, Trace};
        let mut app = App::new(Font::system().unwrap(), Host::default());
        let list = app.screen();
        app.select(Some("mail".into()));
        assert!(app.screen() != list);
        app.back();
        assert!(app.screen() == list);
        app.open_stream();
        assert!(matches!(app.screen(), Screen::Map));
        app.stream.as_mut().unwrap().trace = Some(Trace::new([8, 8, 8, 8].into()));
        assert!(matches!(app.screen(), Screen::Peer));
        app.stream.as_mut().unwrap().trace.as_mut().unwrap().state = State::Running;
        assert!(matches!(app.screen(), Screen::Trace));
        app.stream.as_mut().unwrap().trace.as_mut().unwrap().state = State::Reached;
        assert!(matches!(app.screen(), Screen::Trace));
    }

    #[test]
    fn motion_preference_and_surface_changes_skip_the_fade() {
        let mut app = App::new(Font::system().unwrap(), Host::default());
        window(&mut app);
        app.group(Group::Countries);
        window(&mut app);
        assert!(app.transition.fade.is_some());
        app.render_window(560, 460, 1., true, false);
        assert!(app.transition.last.is_none());
        assert!(app.paint_delay().is_none());
        window(&mut app);
        app.group(Group::Apps);
        app.render_window(561, 460, 1., true, true);
        assert!(app.paint_delay().is_none());
        app.show(View::Quality);
        app.render_window(561, 460, 1., false, true);
        assert!(app.paint_delay().is_none());
        app.show(View::Ports);
        app.render(561, 460, 1., false);
        assert!(app.paint_delay().is_none());
    }
}
