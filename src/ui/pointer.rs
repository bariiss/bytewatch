//! Arm controls on mouse-down. Only commit on mouse-up over the same
//! control. Drag surfaces still need the original down event and position.
use super::{Action, App, Event, Group, Link, Rect, Response, Target, View, small};

#[derive(PartialEq)]
enum Hit {
    Drag,
    Control(Rect),
    Link(Link),
    Row(Target),
    Setting(Action),
    Menu(usize),
    Background,
}

pub(super) struct Press {
    at: (f32, f32),
    hit: Hit,
    area: Option<Rect>,
}

impl App {
    fn hit(&self, at: (f32, f32)) -> (Hit, Option<Rect>) {
        let l = self.layout();
        let control = |r| (Hit::Control(r), Some(r));
        let drag = (Hit::Drag, None);
        let background = (Hit::Background, None);
        let link = self.links.iter().rev().find(|(r, _)| r.contains(at));
        if self.about {
            if let Some((rect, link)) = link {
                return (Hit::Link(link.clone()), Some(*rect));
            }
            let area =
                l.website_button(self.button_width(super::website_label()), super::News::height(self.news()));
            return if area.contains(at) { control(area) } else { background };
        }
        if let Some(menu) = &self.menu {
            return menu.hit(at).map_or(background, |(i, r)| (Hit::Menu(i), Some(r)));
        }
        if self.stream_visible()
            && let Some(s) = &self.stream
        {
            if matches!(link, Some((_, Link::StreamButton(super::stream::Control::Seek)))) {
                return drag;
            }
            if let Some((rect, link)) = link
                && !matches!(link, Link::Destination(_))
            {
                return (Hit::Link(link.clone()), Some(*rect));
            }
            if !s.confirm && !s.inspecting() && (s.area(l).contains(at) || l.title_bar().contains(at)) {
                return drag;
            }
            return background;
        }
        if let Some(p) = &self.page
            && p.confirm.is_some()
        {
            return super::prompts::control(self.size, at).map_or(background, control);
        }
        if self.is_small() {
            if !self.small_options() {
                return [small::settings_button(), small::expand_button()]
                    .into_iter()
                    .find(|r| r.contains(at))
                    .map_or(drag, control);
            }
            if small::grip(self.size.1).contains(at) {
                return drag;
            }
        }
        if let Some(p) = &self.page {
            let w = self.button_width(self.texts().done);
            if self.small_options() && at.1 < l.page().y {
                let compact = self.is_small();
                let done = if compact { small::confirm() } else { l.done_button(w) };
                return [
                    done,
                    small::picker_mode(l, compact, false),
                    small::picker_mode(l, compact, true),
                    l.search,
                    small::picker_split(l, compact),
                ]
                .into_iter()
                .find(|r| r.contains(at))
                .map_or(drag, control);
            }
            if self.is_title_bar(at) {
                return drag;
            }
            if l.done_button(w).contains(at) {
                return control(l.done_button(w));
            }
            if p.report.is_none() && l.settings_search(w).contains(at) {
                return control(l.settings_search(w));
            }
            if l.page().contains(at)
                && let Some((action, r)) = self.page().and_then(|page| page.hit(at, p.scroll))
            {
                if let Action::SmallApp(i) = action
                    && at.0 < r.x + small::HANDLE
                    && p.small_choices.get(i).is_some_and(|name| self.settings.small_apps.contains(name))
                {
                    return drag;
                }
                return (Hit::Setting(action), Some(r));
            }
            return background;
        }
        if let Some(action) = self.notice.and_then(|n| n.action(self.texts())) {
            let button = l.footer_button(self.button_width(action));
            if button.contains(at) {
                return control(button);
            }
        }
        if self.on_map(at) && link.is_none_or(|(_, link)| matches!(link, Link::Destination(_))) {
            return drag;
        }
        if let Some((rect, link)) = link {
            return (Hit::Link(link.clone()), Some(*rect));
        }
        if self.is_title_bar(at)
            || (self.view == View::Traffic
                && self.selected.is_none()
                && self.group == Group::Apps
                && l.plot.contains(at)
                && self.range.is_none())
        {
            return drag;
        }
        let buttons = [
            l.about_button(),
            l.settings_button(),
            l.small_window_button(),
            l.tab(0),
            l.tab(1),
            l.tab(2),
            l.search_clear(),
            l.search,
            l.back_button(self.button_width(&self.back_label())),
        ];
        if let Some(r) = buttons.into_iter().find(|r| r.contains(at)) {
            return control(r);
        }
        for (c, _) in self.view.columns(self.texts()) {
            let area = l.column(c);
            if area.contains(at) {
                return control(area);
            }
        }
        if let Some(i) = l.row_at(at, self.row_height(), self.scroll)
            && let Some(row) = self.targets().get(i)
        {
            return (Hit::Row(row.clone()), Some(l.row(i, self.row_height(), self.scroll)));
        }
        background
    }

    pub(super) fn pointer_event(&mut self, event: Event) -> Response {
        match event {
            Event::Press(x, y) if !self.sharing => {
                let at = self.locate(x, y);
                let (hit, area) = self.hit(at);
                self.press = None;
                if hit == Hit::Drag {
                    return self.handle_event(Event::Click(x, y));
                }
                self.navigation.cancel_click();
                self.press = Some(Press { at, hit, area });
                self.handle_event(Event::PointerMoved(x, y)).max(Response::Redraw)
            }
            Event::Lift(x, y) => {
                let Some(pressed) = self.press.take() else {
                    if self.map_drag.is_some()
                        || self.stream_visible()
                        || self.reordering_small()
                        || self.page.as_ref().is_some_and(|open| open.picker.drag.is_some())
                    {
                        self.handle_event(Event::PointerMoved(x, y));
                    }
                    return self.handle_event(Event::Release(x));
                };
                let at = self.locate(x, y);
                let (hit, _) = self.hit(at);
                if hit != pressed.hit
                    || (hit == Hit::Background && (at.0 - pressed.at.0).hypot(at.1 - pressed.at.1) > 3.)
                {
                    return Response::Redraw;
                }
                self.handle_event(Event::Click(x, y)).max(Response::Redraw)
            }
            Event::Press(..) => Response::Nothing,
            Event::PointerMoved(..) => self.handle_event(event),
            _ => {
                let cancel = self.press.take().is_some();
                let response = self.handle_event(event);
                if cancel { response.max(Response::Redraw) } else { response }
            }
        }
    }

    pub(super) fn draw_press(&mut self) {
        if !self.sharing
            && let Some(area) = self.press.as_ref().and_then(|p| p.area)
            && self.pointer.is_some_and(|p| area.contains(p))
        {
            self.canvas.rounded_rect(area, 7., 0x649aff, 0.17);
        }
    }
}
