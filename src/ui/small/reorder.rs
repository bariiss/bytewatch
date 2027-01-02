//! Direct manipulation of the selected prefix of the traffic list. Only its
//! handles own the press. The rest of each row remains a native window drag.
use super::*;

const DRAG_THRESHOLD: f32 = 4.;

#[derive(Clone, Copy)]
pub(super) struct Drag {
    pub(super) from: usize,
    start_y: f32,
    start_scroll: f32,
}

impl Drag {
    pub(super) fn target(
        self,
        pointer: Option<(f32, f32)>,
        height: f32,
        scroll: f32,
        selected: usize,
    ) -> Option<usize> {
        let at = pointer?;
        let moved = (at.1 - self.start_y + scroll - self.start_scroll).abs() >= DRAG_THRESHOLD;
        List::index(at, height, scroll).filter(|&i| moved && i < selected && i != self.from)
    }
}

pub(super) fn draggable(settings: &Settings) -> usize {
    if (settings.small_custom || settings.small_pin_selected) && settings.small_apps.len() >= 2 {
        settings.small_apps.len()
    } else {
        0
    }
}

impl App {
    pub(crate) fn reordering_small(&self) -> bool {
        self.small_list.drag.is_some()
    }

    pub(in crate::ui) fn small_reorder_input(&mut self, event: Event) -> Option<Response> {
        if self.small_options() || self.settings.small_rates_only || self.small_drag.is_some() {
            return None;
        }
        let height = self.size.1;
        let Some(drag) = self.small_list.drag else {
            let Event::Click(x, y) = event else { return None };
            let from = List::index((x, y), height, self.small_scroll)?;
            if x >= HANDLE
                || from >= draggable(&self.settings)
                || self.small_list.painted.get(from) != self.settings.small_apps.get(from)
            {
                return None;
            }
            self.pointer = Some((x, y));
            self.small_list.drag = Some(Drag { from, start_y: y, start_scroll: self.small_scroll });
            return Some(Response::Redraw);
        };
        let end = max_scroll(&self.settings, height);
        match event {
            Event::PointerMoved(x, y) => {
                let area = list_area(height);
                let last = self.pointer.map_or(drag.start_y, |at| at.1);
                // Scroll one row on approach, never again for the synthetic
                // pointer update at mouse-up or for small hand movements.
                if area.contains((x, y)) && (y - drag.start_y).abs() >= DRAG_THRESHOLD {
                    let top = area.y + 5.;
                    let bottom = area.bottom() - 5.;
                    if last >= top && y < top {
                        self.small_scroll = (self.small_scroll - ROW).max(0.);
                    } else if last <= bottom && y > bottom {
                        self.small_scroll = (self.small_scroll + ROW).min(end);
                    }
                }
                self.pointer = Some((x, y));
            }
            Event::Scroll(by) => self.small_scroll = (self.small_scroll + by).clamp(0., end),
            _ => {
                self.small_list.drag = None;
                self.small_scroll = drag.start_scroll;
                if event == Event::PointerLeft {
                    self.pointer = None;
                }
                if event != Event::Key(Key::Escape) {
                    return None;
                }
            }
        }
        Some(Response::Redraw)
    }

    pub(in crate::ui) fn finish_reorder(&mut self) -> Option<Response> {
        let picker = self.small_list.drag.is_none();
        let (from, to) = if let Some(drag) = self.small_list.drag.take() {
            let target = drag.target(self.pointer, self.size.1, self.small_scroll, draggable(&self.settings));
            let Some(to) = target else {
                self.small_scroll = drag.start_scroll;
                return Some(Response::Redraw);
            };
            (drag.from, to)
        } else {
            self.page.as_mut()?.picker.drag.take()?
        };
        let apps = &mut self.settings.small_apps;
        if from == to || from >= apps.len() || to >= apps.len() {
            return Some(Response::Redraw);
        }
        let app = apps.remove(from);
        apps.insert(to, app);
        if picker {
            self.small_scroll = 0.;
        }
        // A hover normally holds the painted prefix. The next frame must
        // reflect this deliberate change even if the pointer stays put.
        self.small_list.painted.clear();
        Some(self.change_settings())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Font;
    use crate::ui::Host;

    fn selected(rows: u8, pinned: bool) -> App {
        let mut app = App::new(Font::system().expect("system font"), Host::default());
        app.settings.small_custom = !pinned;
        app.settings.small_pin_selected = pinned;
        app.settings.small_rows = rows;
        app.settings.small_apps = ["a", "b", "c"].map(String::from).into();
        app.show_small(true);
        app.render(WIDTH as usize, height(rows) as usize, 1., false);
        app
    }

    #[test]
    fn small_handle_reorders_only_on_drop_and_refreshes_the_hovered_row() {
        for pinned in [false, true] {
            let mut app = selected(3, pinned);
            assert_eq!(app.handle(Event::Press(10., 91.)), Response::Redraw);
            assert!(app.reordering_small());
            app.handle(Event::PointerMoved(56., 113.));
            app.render(290, 154, 1., false);
            assert_eq!(app.settings.small_apps, ["a", "b", "c"]);
            assert_eq!(app.handle(Event::Lift(56., 135.)), Response::SettingsChanged);
            assert!(!app.reordering_small());
            assert_eq!(Settings::read(&app.settings.write()).small_apps, ["b", "c", "a"]);
            app.render(290, 154, 1., false);
            assert_eq!(app.small_list.painted, ["b", "c", "a"]);
            app.handle(Event::Press(10., 135.));
            assert_eq!(app.handle(Event::Lift(10., 91.)), Response::SettingsChanged);
            assert_eq!(app.settings.small_apps, ["a", "b", "c"]);
            assert_eq!(app.settings.small_pin_selected, pinned);
            assert_eq!(app.small_size(), (WIDTH, height(3)));
        }
    }

    #[test]
    fn small_handle_cancels_without_applying_other_controls() {
        let mut app = selected(3, false);
        for event in [
            Event::Lift(10., 103.), // Tiny movement across a boundary.
            Event::Lift(240., 15.), // Gear.
            Event::Lift(270., 19.), // Expand.
            Event::Lift(10., 152.), // Grip.
            Event::Lift(-4., 113.),
            Event::PointerLeft,
            Event::Key(Key::Escape),
        ] {
            app.handle(Event::Press(10., 101.));
            app.handle(Event::PointerMoved(10., 115.));
            app.handle(event);
            app.handle(Event::Lift(10., 115.));
            assert_eq!(app.settings.small_apps, ["a", "b", "c"]);
            assert!(!app.reordering_small() && !app.small_options() && app.is_small());
            assert!(app.small_drag.is_none());
        }
        app.handle(Event::Press(10., 91.));
        app.window_hidden();
        assert!(!app.reordering_small());
    }

    #[test]
    fn small_drag_scrolls_a_single_row_without_moving_the_window_or_resizing() {
        let mut app = selected(1, true);
        assert_eq!(app.handle(Event::Press(80., 91.)), Response::MoveWindow);
        app.handle(Event::Press(10., 89.));
        app.handle(Event::PointerMoved(10., 96.));
        app.handle(Event::PointerMoved(10., 98.));
        assert_eq!(app.small_scroll, ROW);
        assert_eq!(app.handle(Event::Lift(10., 99.)), Response::SettingsChanged);
        assert_eq!(app.settings.small_apps, ["b", "a", "c"]);
        app.render(290, 110, 1., false);
        app.handle(Event::Press(10., 89.));
        app.handle(Event::Scroll(ROW));
        assert_eq!(app.small_scroll, ROW * 2.);
        app.handle(Event::Key(Key::Escape));
        assert_eq!(app.small_scroll, ROW);
        assert_eq!(app.settings.small_apps, ["b", "a", "c"]);
        assert_eq!(app.handle(Event::Press(10., 104.)), Response::ResizeSmall);
        assert_eq!(app.handle(Event::PointerMoved(10., 126.)), Response::ResizeSmall);
        app.handle(Event::Lift(10., 126.));
        assert_eq!(app.small_size(), (WIDTH, height(2)));
    }

    #[test]
    fn small_busiest_does_not_reorder_the_hidden_selection() {
        let mut app = selected(3, true);
        app.settings.small_pin_selected = false;
        assert_eq!(app.handle(Event::Press(10., 91.)), Response::MoveWindow);
        assert!(!app.reordering_small());
    }

    #[test]
    fn small_picker_drop_uses_the_actual_selected_row_under_the_pointer() {
        for compact in [true, false] {
            let mut app = selected(7, false);
            app.show_small(compact);
            app.act(Action::SmallOptions);
            app.page.as_mut().unwrap().small_choices.push("unselected".into());
            let (w, h) = if compact { (290, 242) } else { (900, 600) };
            app.render(w, h, 1., false);
            let page = app.page().unwrap();
            let row = |i| page.area_of(Action::SmallApp(i)).unwrap();
            let x = row(0).x + 12.;
            let y = |i| row(i).y + row(i).h / 2.;
            for (dx, dy) in [(x, y(3)), (x, 18.), (-1., y(1))] {
                app.handle(Event::Press(x, y(0)));
                app.handle(Event::PointerMoved(x, y(1)));
                app.handle(Event::Lift(dx, dy));
                assert_eq!(app.settings.small_apps, ["a", "b", "c"]);
                assert!(app.small_options());
            }
            app.handle(Event::Press(x, y(0)));
            assert_eq!(app.handle(Event::Lift(x, y(2))), Response::SettingsChanged);
            assert_eq!(app.settings.small_apps, ["b", "c", "a"]);
        }
    }

    #[test]
    fn small_picker_edge_scroll_does_not_repeat_on_lift() {
        let mut app = selected(1, false);
        app.act(Action::SmallOptions);
        app.render(290, 110, 1., false);
        let bottom = app.layout().page().bottom() - 4.;
        app.handle(Event::Press(20., 82.));
        app.handle(Event::PointerMoved(20., bottom));
        assert_eq!(app.page.as_ref().unwrap().scroll, ROW);
        assert_eq!(app.handle(Event::Lift(20., bottom)), Response::SettingsChanged);
        assert_eq!(app.page.as_ref().unwrap().scroll, ROW);
        assert_eq!(app.settings.small_apps, ["b", "a", "c"]);
    }

    #[test]
    fn small_picker_and_resize_drags_end_when_hidden() {
        let mut app = selected(3, false);
        app.act(Action::SmallOptions);
        app.render(290, 154, 1., false);
        for sharing in [false, true] {
            app.handle(Event::Press(20., 82.));
            app.handle(Event::PointerMoved(20., 120.));
            assert_eq!(app.page.as_ref().unwrap().picker.drag, Some((0, 1)));
            if sharing {
                app.handle(Event::Key(Key::ScreenSharing));
                app.handle(Event::Key(Key::ScreenSharing));
            } else {
                app.window_hidden();
            }
            assert!(app.pointer.is_none());
            app.handle(Event::Lift(20., 120.));
            assert_eq!(app.settings.small_apps, ["a", "b", "c"]);
        }
        app.handle(Event::Press(145., 149.));
        assert!(app.small_drag.is_some());
        app.window_hidden();
        app.handle(Event::PointerMoved(145., 100.));
        assert_eq!(app.small_size(), (WIDTH, height(3)));
    }
}
