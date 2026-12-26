//! Lines of text drawn by GDI, for scripts that our own renderer lacks.

use super::{BitmapInfoHeader, DeleteObject, Handle, bitmap_header, wide};
use crate::gfx::{Coverage, Drawn, Weight};
use std::ffi::c_void;
use std::ptr::null_mut;

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(context: Handle) -> Handle;
    fn DeleteDC(context: Handle) -> i32;
    fn CreateDIBSection(
        context: Handle,
        info: *const BitmapInfoHeader,
        usage: u32,
        pixels: *mut *mut c_void,
        section: Handle,
        offset: u32,
    ) -> Handle;
    fn CreateFontW(
        height: i32,
        width: i32,
        angle: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike_out: u32,
        character_set: u32,
        precision: u32,
        clipping: u32,
        quality: u32,
        pitch: u32,
        face: *const u16,
    ) -> Handle;
    fn SelectObject(context: Handle, object: Handle) -> Handle;
    fn SetBkMode(context: Handle, mode: i32) -> i32;
    fn SetTextColor(context: Handle, color: u32) -> u32;
    fn SetTextAlign(context: Handle, align: u32) -> u32;
    fn GetTextExtentPoint32W(context: Handle, text: *const u16, len: i32, size: *mut [i32; 2]) -> i32;
    fn TextOutW(context: Handle, x: i32, y: i32, text: *const u16, len: i32) -> i32;
    fn GdiFlush() -> i32;
}

/// The interface font of Windows for the script of a text.
fn face(text: &str) -> &'static str {
    let script = |c: char| match c {
        '\u{900}'..='\u{dff}' => Some("Nirmala UI"),
        '\u{3040}'..='\u{30ff}' => Some("Yu Gothic UI"),
        '\u{ac00}'..='\u{d7af}' => Some("Malgun Gothic"),
        _ => None,
    };
    let chinese = |c: char| ('\u{2e80}'..='\u{9fff}').contains(&c);
    let found = text.chars().find_map(script);
    // Japanese uses Chinese characters too, so those decide last.
    found.unwrap_or(if text.chars().any(chinese) { "Microsoft YaHei UI" } else { "Segoe UI" })
}

pub fn draw(text: &str, size: f32, weight: Weight, rtl: bool) -> Option<Drawn> {
    const REGULAR: i32 = 400;
    const SEMIBOLD: i32 = 600;
    const DEFAULT_CHARSET: u32 = 1;
    const SMOOTH: u32 = 4;
    const TRANSPARENT: i32 = 1;
    const BASELINE: u32 = 24;
    const RIGHT_TO_LEFT: u32 = 256;
    /// GDI fits small letters to whole pixels, which looks rough. So they are
    /// drawn larger, and each pixel is the average of a square.
    const SCALE: i32 = 4;
    let text_units: Vec<u16> = text.encode_utf16().collect();
    let len = i32::try_from(text_units.len()).ok()?;
    let weight = if weight == Weight::Bold { SEMIBOLD } else { REGULAR };
    let pixel_size = size.ceil().max(1.0) as i32;
    let font_size = (size * SCALE as f32).round().max(1.0) as i32;
    // SAFETY: the text has the stated length, the bitmap is as large as its
    // header says and stays alive while it is read, and every object is released
    // after the context that used it.
    unsafe {
        let context = CreateCompatibleDC(null_mut());
        if context.is_null() {
            return None;
        }
        let face = wide(face(text));
        let font = CreateFontW(
            -font_size,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            0,
            0,
            SMOOTH,
            0,
            face.as_ptr(),
        );
        let old_font = SelectObject(context, font);
        let align = BASELINE | if rtl { RIGHT_TO_LEFT } else { 0 };
        SetTextAlign(context, align);
        let mut extent = [0; 2];
        GetTextExtentPoint32W(context, text_units.as_ptr(), len, &mut extent);

        // Some letters reach out of their box.
        let space = pixel_size;
        let (width, height) = (extent[0] / SCALE + 1 + 2 * space, 3 * pixel_size);
        let baseline = 2 * pixel_size;
        let mut pixels = null_mut();
        let header = bitmap_header(width * SCALE, height * SCALE);
        let bitmap = CreateDIBSection(context, &header, 0, &mut pixels, null_mut(), 0);
        let mut drawn = None;
        if !bitmap.is_null() && !pixels.is_null() {
            let old_bitmap = SelectObject(context, bitmap);
            SetBkMode(context, TRANSPARENT);
            SetTextColor(context, 0x00ff_ffff);
            let done = TextOutW(context, space * SCALE, baseline * SCALE, text_units.as_ptr(), len);
            GdiFlush();
            let count = (width * SCALE * height * SCALE) as usize;
            let values = average(std::slice::from_raw_parts(pixels.cast::<u32>(), count), width, SCALE);
            let coverage = Coverage { left: -space, top: -baseline, width: width as usize, values };
            drawn = (done != 0).then_some(Drawn { coverage, advance: extent[0] as f32 / SCALE as f32 });
            SelectObject(context, old_bitmap);
        }
        SelectObject(context, old_font);
        DeleteObject(bitmap);
        DeleteObject(font);
        DeleteDC(context);
        drawn
    }
}

/// Opacity of white text on black, each value from a square of `scale` pixels.
fn average(pixels: &[u32], width: i32, scale: i32) -> Vec<f32> {
    let (width, scale) = (width as usize, scale as usize);
    let full = (scale * scale * 255) as f32;
    let rows = pixels.chunks_exact(width * scale * scale);
    let square = |rows: &[u32], x: usize| {
        let lines = rows.chunks_exact(width * scale).map(|line| &line[x * scale..][..scale]);
        // Any color channel will do.
        lines.flatten().map(|pixel| pixel >> 8 & 0xff).sum::<u32>() as f32 / full
    };
    rows.flat_map(|rows| (0..width).map(move |x| square(rows, x))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_sits_on_the_line() {
        let line = draw("H", 40.0, Weight::Regular, false).unwrap();
        let rows = line.coverage.values.chunks(line.coverage.width);
        let ink: Vec<bool> = rows.map(|row| row.iter().any(|value| *value > 0.5)).collect();
        let first = ink.iter().position(|ink| *ink).unwrap() as i32 + line.coverage.top;
        let last = ink.iter().rposition(|ink| *ink).unwrap() as i32 + line.coverage.top;
        assert!((20.0..40.0).contains(&line.advance), "{}", line.advance);
        assert!((-34..-20).contains(&first) && (-2..=1).contains(&last), "{first} {last}");
    }

    #[test]
    fn pixels_are_averaged() {
        let white = 0x00ff_ffff;
        let pixels = [white, white, 0, 0, white, white, 0, white];
        assert_eq!(average(&pixels, 2, 2), [1.0, 0.25]);
    }

    #[test]
    fn every_script_has_a_font() {
        assert_eq!(face("हिन्दी"), "Nirmala UI");
        assert_eq!(face("日本の"), "Yu Gothic UI");
        assert_eq!(face("简体中文"), "Microsoft YaHei UI");
        assert_eq!(face("العربية"), "Segoe UI");
    }
}
