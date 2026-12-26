//! Where everything sits, in logical points. Drawing and hit-testing share it.

use crate::gfx::Rect;
use crate::model::SortBy;

pub const MARGIN: f32 = 22.0;
pub const ROW: f32 = 36.0;
pub const CONNECTION_ROW: f32 = 46.0;
pub const MIN_SIZE: (f32, f32) = (560.0, 460.0);

/// macOS draws the window buttons over our own background, left of the tabs.
const WINDOW_BUTTONS: f32 = if cfg!(target_os = "macos") { 66.0 } else { 0.0 };
/// Middle of the row with the tabs and the search field.
const TOOLBAR_Y: f32 = 26.0;
const TAB: (f32, f32) = (78.0, 30.0);
const HEADER: f32 = 128.0;
const TIME_AXIS: f32 = 24.0;
const FOOTER: f32 = 38.0;
const NUMBER_COLUMN: f32 = 96.0;
const MIDDLE_COLUMN: f32 = 150.0;
/// Space between the window edge and the sheet with the list.
const SHEET_MARGIN: f32 = 10.0;

#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub width: f32,
    pub search: Rect,
    /// Middle of the line with the two big numbers.
    pub rates_y: f32,
    /// Reaches from one window edge to the other.
    pub plot: Rect,
    pub sheet: Rect,
    pub table_header: Rect,
    pub rows: Rect,
    pub footer: Rect,
    /// Column between names and numbers; hidden in narrow windows.
    pub middle: Option<Rect>,
}

impl Layout {
    pub fn new(width: f32, height: f32) -> Self {
        let search_width = (width - 330.0).clamp(200.0, 270.0);
        let search = Rect::new(width - 12.0 - search_width, TOOLBAR_Y - 15.0, search_width, 30.0);
        let plot = Rect::new(0.0, HEADER, width, (height * 0.29).clamp(110.0, 280.0));
        let footer = Rect::new(0.0, height - FOOTER, width, FOOTER);
        let sheet_top = plot.bottom() + TIME_AXIS;
        let sheet =
            Rect::new(SHEET_MARGIN, sheet_top, width - 2.0 * SHEET_MARGIN, (footer.y - sheet_top).max(0.0));
        let table_header = Rect::new(sheet.x + 6.0, sheet.y + 5.0, sheet.w - 12.0, 30.0);
        let rows_top = table_header.bottom();
        let rows =
            Rect::new(table_header.x, rows_top, table_header.w, (sheet.bottom() - 6.0 - rows_top).max(0.0));
        let numbers = rows.right() - 3.0 * NUMBER_COLUMN;
        let middle = (width >= 720.0)
            .then(|| Rect::new(numbers - MIDDLE_COLUMN, rows.y, MIDDLE_COLUMN - 14.0, rows.h));
        let rates_y = 70.0;
        Self { width, search, rates_y, plot, sheet, table_header, rows, footer, middle }
    }

    pub fn tab(&self, index: usize) -> Rect {
        let left = if WINDOW_BUTTONS > 0.0 { 20.0 + WINDOW_BUTTONS } else { 12.0 };
        Rect::new(left + index as f32 * TAB.0, TOOLBAR_Y - TAB.1 / 2.0, TAB.0, TAB.1)
    }

    /// Where the "x" of the search field is.
    pub fn search_clear(&self) -> Rect {
        let field = self.search;
        Rect::new(field.right() - field.h, field.y, field.h, field.h)
    }

    /// Addresses need more room than the small charts of the app list.
    pub fn address_column(&self) -> Option<Rect> {
        self.middle.map(|m| Rect::new(m.x - 60.0, m.y, m.w + 60.0, m.h))
    }

    /// Clickable header cell of a column. Numbers are right-aligned to its end.
    pub fn column(&self, column: SortBy) -> Rect {
        let h = self.table_header;
        let number =
            |from_right: f32| Rect::new(h.right() - NUMBER_COLUMN * from_right, h.y, NUMBER_COLUMN, h.h);
        match column {
            SortBy::Name => Rect::new(h.x, h.y, h.w - NUMBER_COLUMN * 3.0, h.h),
            SortBy::Download | SortBy::Latency => number(3.0),
            SortBy::Upload | SortBy::Variation => number(2.0),
            SortBy::Total | SortBy::Resent => number(1.0),
        }
    }

    pub fn name_width(&self) -> f32 {
        let end = self.middle.map_or(self.column(SortBy::Download).x, |column| column.x);
        end - self.rows.x - 54.0
    }

    pub fn row(&self, index: usize, height: f32, scroll: f32) -> Rect {
        Rect::new(self.rows.x, self.rows.y + index as f32 * height - scroll, self.rows.w, height)
    }

    /// App row under a point.
    pub fn row_at(&self, point: (f32, f32), scroll: f32) -> Option<usize> {
        self.rows.contains(point).then_some(((point.1 - self.rows.y + scroll) / ROW) as usize)
    }

    pub fn max_scroll(&self, count: usize, height: f32) -> f32 {
        (count as f32 * height - self.rows.h).max(0.0)
    }

    /// Round "i" button at the right end of the footer.
    pub fn about_button(&self) -> Rect {
        Rect::new(self.width - MARGIN - 22.0, self.footer.y + 8.0, 22.0, 22.0)
    }

    /// Button of a notice, left of the "i".
    pub fn footer_button(&self, width: f32) -> Rect {
        Rect::new(self.footer_end() - width, self.footer.y + 7.0, width, 24.0)
    }

    pub fn footer_end(&self) -> f32 {
        self.about_button().x - 12.0
    }

    pub fn about_card(&self) -> Rect {
        let (w, h) = (340.0, 288.0);
        Rect::new((self.width - w) / 2.0, (self.footer.bottom() - h) / 2.0, w, h)
    }

    /// Link in the "about" card.
    pub fn website_button(&self, width: f32) -> Rect {
        let card = self.about_card();
        Rect::new(card.x + (card.w - width) / 2.0, card.y + 194.0, width, 26.0)
    }

    /// Leads from one app back to the list. The app's name is left of it.
    pub fn back_button(&self, width: f32) -> Rect {
        Rect::new(self.width - MARGIN - width, self.rates_y - 13.0, width, 26.0)
    }
}
