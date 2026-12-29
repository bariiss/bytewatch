//! A small software renderer: anti-aliased shapes and TrueType text.

mod canvas;
mod font;
pub mod png;
mod raster;

pub use canvas::{Align, Canvas, Color, DrawText, Drawn, Image, Rect, Style, Weight, rounded};
pub use font::Font;
pub use raster::Coverage;
