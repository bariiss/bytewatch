//! Where everything sits, in logical points. Drawing and hit-testing share it.

use crate::geo::MAP_ASPECT;
use crate::gfx::Rect;
use crate::model::SortBy;

pub const MARGIN: f32 = 22.0;
pub const ROW: f32 = 36.0;
pub const CONNECTION_ROW: f32 = 46.0;
pub const MIN_SIZE: (f32, f32) = (560.0, 460.0);

/// macOS draws the window buttons over our own background, at the left.
const WINDOW_BUTTONS: f32 = if cfg!(target_os = "macos") { 74.0 } else { 0.0 };
/// Middle of the row with the tabs and the search field.
const TOOLBAR_Y: f32 = 26.0;
const TAB_HEIGHT: f32 = 30.0;
const HEADER: f32 = 128.0;
const TIME_AXIS: f32 = 24.0;
const FOOTER: f32 = 38.0;
const NUMBER_COLUMN: f32 = 96.0;
const MIDDLE_COLUMN: f32 = 150.0;
/// Space between the window edge and the sheet with the list.
const SHEET_MARGIN: f32 = 10.0;

/// All positions are for languages written from left to right. For others, the
/// canvas swaps the sides.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub width: f32,
    /// Free space for the window buttons, before the tabs or after the search.
    before: f32,
    after: f32,
    tabs: [f32; 3],
    toolbar_y: f32,
    pub search: Rect,
    /// The compact picker has a second toolbar row for its app search.
    pub page_top: f32,
    /// Middle of the line with the two big numbers.
    pub rates_y: f32,
    /// Why the connection is slow. Empty when that is not shown.
    pub finding: Rect,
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
    /// The widths of the `tabs` depend on the language. `finding` is the height of
    /// the line above the chart. Without a chart, the list gets its place.
    /// The window buttons stay where they are when everything else is `zoom`
    /// times larger.
    pub fn new(
        (width, height): (f32, f32),
        tabs: [f32; 3],
        chart: bool,
        finding: f32,
        rtl: bool,
        zoom: f32,
        full_screen: bool,
    ) -> Self {
        let buttons = if full_screen { 0. } else { WINDOW_BUTTONS / zoom };
        let (before, after) = if rtl { (0.0, buttons) } else { (buttons, 0.0) };
        let toolbar_y = if buttons > 0.0 { TOOLBAR_Y / zoom } else { TOOLBAR_Y };
        let free = width - before - after - tabs.iter().sum::<f32>() - 36.0;
        let search_width = free.clamp(120.0, 270.0);
        let search = Rect::new(width - 12.0 - after - search_width, toolbar_y - 15.0, search_width, 30.0);
        // The chart makes room, so the list stays where it is.
        let taken = if finding > 0.0 { finding + 6.0 } else { 0.0 };
        let plot_height = (height * 0.29).clamp(110.0, 280.0) - taken;
        let plot = Rect::new(0.0, HEADER + taken, width, if chart { plot_height } else { 0.0 });
        let finding = Rect::new(MARGIN - 6.0, HEADER - 8.0, width - 2.0 * MARGIN + 12.0, finding);
        let footer = Rect::new(0.0, height - FOOTER, width, FOOTER);
        let sheet_top = if chart { plot.bottom() + TIME_AXIS } else { HEADER - 10.0 };
        let sheet =
            Rect::new(SHEET_MARGIN, sheet_top, width - 2.0 * SHEET_MARGIN, (footer.y - sheet_top).max(0.0));
        let table_header = Rect::new(sheet.x + 6.0, sheet.y + 5.0, sheet.w - 12.0, 30.0);
        let rows_top = table_header.bottom();
        let rows =
            Rect::new(table_header.x, rows_top, table_header.w, (sheet.bottom() - 6.0 - rows_top).max(0.0));
        let numbers = rows.right() - 3.0 * NUMBER_COLUMN;
        // Wide windows have more room than the names need.
        let middle_width = MIDDLE_COLUMN + ((width - 880.0) * 0.4).clamp(0.0, 190.0);
        let middle =
            (width >= 720.0).then(|| Rect::new(numbers - middle_width, rows.y, middle_width - 14.0, rows.h));
        let rates_y = 70.0;
        Self {
            width,
            before,
            after,
            tabs,
            toolbar_y,
            search,
            page_top: TOOLBAR_Y + 26.,
            rates_y,
            finding,
            plot,
            sheet,
            table_header,
            rows,
            footer,
            middle,
        }
    }

    pub fn tab(&self, index: usize) -> Rect {
        let x = 12.0 + self.before + self.tabs[..index].iter().sum::<f32>();
        Rect::new(x, self.toolbar_y - TAB_HEIGHT / 2.0, self.tabs[index], TAB_HEIGHT)
    }

    /// The first row. On macOS, the invisible title bar lies on top of it.
    pub fn title_bar(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width, 2.0 * TOOLBAR_Y)
    }

    /// Ends the settings.
    pub fn done_button(&self, width: f32) -> Rect {
        Rect::new(self.width - 12.0 - self.after - width, self.toolbar_y - 14.0, width, 28.0)
    }

    pub fn settings_search(&self, done_width: f32) -> Rect {
        let button = self.done_button(done_width);
        let right = button.x - 12.;
        let width = ((right - self.tab(0).x) * 0.57).clamp(120., 250.);
        Rect::new(right - width, button.y, width, button.h)
    }

    /// Everything below the toolbar, for the settings.
    pub fn page(&self) -> Rect {
        let top = self.page_top;
        Rect::new(0.0, top, self.width, (self.footer.bottom() - top).max(0.0))
    }

    /// Use of the data limit, at the end of the line with the speeds.
    pub fn limit(&self) -> Rect {
        let width = (self.width * 0.32).clamp(180.0, 260.0);
        Rect::new(self.width - MARGIN - width, self.rates_y - 17.0, width, 52.0)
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

    /// The world map that replaces the chart in the countries view.
    pub fn map(&self) -> Rect {
        let pad = 6.0;
        let h = (self.plot.h - 2.0 * pad).max(0.0);
        let w = (h * MAP_ASPECT).min(self.plot.w - 2.0 * MARGIN).max(0.0);
        let h = w / MAP_ASPECT;
        Rect::new(self.plot.x + (self.plot.w - w) / 2.0, self.plot.y + (self.plot.h - h) / 2.0, w, h)
    }

    /// The row between the map and the list, where the time axis sits for the chart.
    pub fn map_strip(&self) -> Rect {
        let top = self.plot.bottom();
        Rect::new(MARGIN, top, self.width - 2.0 * MARGIN, (self.sheet.y - top).max(0.0))
    }

    /// Clickable header cell of a column. Numbers are right-aligned to its end.
    pub fn column(&self, column: SortBy) -> Rect {
        let h = self.table_header;
        let number =
            |from_right: f32| Rect::new(h.right() - NUMBER_COLUMN * from_right, h.y, NUMBER_COLUMN, h.h);
        match column {
            SortBy::Name => Rect::new(h.x, h.y, h.w - NUMBER_COLUMN * 3.0, h.h),
            SortBy::Download | SortBy::Latency | SortBy::Port => number(3.0),
            SortBy::Upload | SortBy::Variation => number(2.0),
            SortBy::Total | SortBy::Resent => number(1.0),
            SortBy::Reach => Rect { w: 2.0 * NUMBER_COLUMN, ..number(2.0) },
        }
    }

    pub fn name_width(&self) -> f32 {
        let end = self.middle.map_or(self.column(SortBy::Download).x, |column| column.x);
        end - self.rows.x - 54.0
    }

    pub fn row(&self, index: usize, height: f32, scroll: f32) -> Rect {
        Rect::new(self.rows.x, self.rows.y + index as f32 * height - scroll, self.rows.w, height)
    }

    /// Row under a point.
    pub fn row_at(&self, point: (f32, f32), height: f32, scroll: f32) -> Option<usize> {
        self.rows.contains(point).then_some(((point.1 - self.rows.y + scroll) / height) as usize)
    }

    pub fn max_scroll(&self, count: usize, height: f32) -> f32 {
        (count as f32 * height - self.rows.h).max(0.0)
    }

    /// Round "i" button at the right end of the footer.
    pub fn about_button(&self) -> Rect {
        Rect::new(self.width - MARGIN - 22.0, self.footer.y + 8.0, 22.0, 22.0)
    }

    /// Round button with a gear, before the "i".
    pub fn settings_button(&self) -> Rect {
        let about = self.about_button();
        Rect { x: about.x - about.w - 8.0, ..about }
    }

    /// Round button that opens the small window, before the gear.
    pub fn small_window_button(&self) -> Rect {
        let settings = self.settings_button();
        Rect { x: settings.x - settings.w - 8.0, ..settings }
    }

    /// Button of a notice, before the round ones.
    pub fn footer_button(&self, width: f32) -> Rect {
        Rect::new(self.footer_end() - width, self.footer.y + 7.0, width, 24.0)
    }

    pub fn footer_end(&self) -> f32 {
        self.small_window_button().x - 12.0
    }

    /// `news` is the height of what it says about new versions.
    pub fn about_card(&self, news: f32) -> Rect {
        let (w, h) = (380.0, 324.0 + news);
        Rect::new((self.width - w) / 2.0, (self.footer.bottom() - h) / 2.0, w, h)
    }

    /// Link in the "about" card.
    pub fn website_button(&self, width: f32, news: f32) -> Rect {
        let card = self.about_card(news);
        Rect::new(card.x + (card.w - width) / 2.0, card.y + 212.0 + news, width, 26.0)
    }

    /// Leads from one app back to the list. The app's name is left of it.
    pub fn back_button(&self, width: f32) -> Rect {
        let y = if self.finding.h > 0. { self.finding.y + self.finding.h / 2. } else { self.rates_y };
        Rect::new(self.width - MARGIN - width, y - 13.0, width, 26.0)
    }

    /// Daily limit of one app, below the way back.
    pub fn app_limit(&self, width: f32) -> Rect {
        Rect::new(self.width - MARGIN - width, self.rates_y + 19.0, width, 22.0)
    }
}
