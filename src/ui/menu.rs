//! The menu of a row, which opens with the right mouse button.

use super::rows::Target;
use super::view::Frame;
use crate::gfx::{Align, Canvas, Rect};

pub enum Command {
    Mute(String, super::notifications::Mute),
    Pin(String),
    View(super::View),
    Action(super::page::Action),
    /// Shows the map or the chart in the countries view.
    CountryMap(bool),
    Stream,
    Settings,
    /// The same as a click on the row.
    Open(Target),
    Copy(String),
    ShowInFolder(String),
}

pub struct Item {
    pub name: &'static str,
    pub command: Command,
}

pub struct Menu {
    area: Rect,
    items: Vec<Item>,
    chosen: Option<usize>,
}

const TEXT: f32 = 13.0;
const ROW: f32 = 28.0;
const PADDING: f32 = 5.0;

impl Menu {
    /// Opens at a point, or as close to it as the window allows.
    pub fn new(canvas: &Canvas, window: (f32, f32), at: (f32, f32), items: Vec<Item>) -> Self {
        const EDGE: f32 = 6.0;
        let widest = items.iter().map(|item| canvas.text_width(item.name, TEXT)).fold(0.0, f32::max);
        let (w, h) = (widest + 36.0, items.len() as f32 * ROW + 2.0 * PADDING);
        let place = |at: f32, size: f32, end: f32| at.min(end - EDGE - size).max(EDGE);
        let area = Rect::new(place(at.0, w, window.0), place(at.1, h, window.1), w, h);
        Self { area, items, chosen: None }
    }

    fn item(&self, index: usize) -> Rect {
        let Rect { x, y, w, .. } = self.area;
        Rect::new(x + PADDING, y + PADDING + index as f32 * ROW, w - 2.0 * PADDING, ROW)
    }

    pub(super) fn hit(&self, at: (f32, f32)) -> Option<(usize, Rect)> {
        (0..self.items.len()).map(|i| (i, self.item(i))).find(|(_, r)| r.contains(at))
    }

    /// Follows the pointer.
    pub fn point_at(&mut self, at: (f32, f32)) {
        self.chosen = self.hit(at).map(|(i, _)| i);
    }

    /// Goes to the next or the previous item, and from the end back to the start.
    pub fn step(&mut self, forward: bool) {
        let last = self.items.len().saturating_sub(1);
        self.chosen = Some(match self.chosen {
            Some(index) if forward => {
                if index >= last {
                    0
                } else {
                    index + 1
                }
            }
            Some(index) if index > 0 => index - 1,
            None if forward => 0,
            _ => last,
        });
    }

    pub fn into_chosen(mut self) -> Option<Command> {
        self.chosen.map(|index| self.items.swap_remove(index).command)
    }

    pub fn names(&self) -> Vec<&'static str> {
        self.items.iter().map(|item| item.name).collect()
    }

    #[cfg(test)]
    pub fn area_of(&self, name: &str) -> Rect {
        self.item(self.items.iter().position(|item| item.name == name).expect("an item"))
    }
}

impl Frame<'_> {
    pub fn menu(&mut self, menu: &Menu) {
        self.card(menu.area, 10.0);
        for (index, item) in menu.items.iter().enumerate() {
            let (t, area) = (self.theme, menu.item(index));
            let chosen = menu.chosen == Some(index);
            if chosen {
                self.canvas.rounded_rect(area, 6.0, t.accent, 1.0);
            }
            let color = if chosen { t.on_accent } else { t.text };
            self.label(item.name, (area.x + 13.0, area.y + area.h / 2.0), TEXT, color, Align::Left);
        }
    }
}
