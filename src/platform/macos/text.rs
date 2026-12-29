//! Lines of text drawn by Core Text, for scripts that our own renderer lacks.

use super::{Id, Sel, class, objc_msgSend, sel_registerName, send, string};
use crate::gfx::{Coverage, Drawn, Weight};
use std::ffi::{CStr, c_void};
use std::mem::DropGuard;
use std::ptr::null_mut;

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    static kCTFontAttributeName: Id;
    static kCTParagraphStyleAttributeName: Id;
    static kCTForegroundColorFromContextAttributeName: Id;
    fn CTFontCreateUIFontForLanguage(kind: u32, size: f64, language: Id) -> Id;
    fn CTParagraphStyleCreate(settings: *const Setting, count: usize) -> Id;
    fn CTLineCreateWithAttributedString(text: Id) -> Id;
    fn CTLineGetTypographicBounds(line: Id, ascent: *mut f64, descent: *mut f64, leading: *mut f64) -> f64;
    fn CTLineDraw(line: Id, context: Id);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGContextSetTextPosition(context: Id, x: f64, y: f64);
}

/// `CTParagraphStyleSetting`
#[repr(C)]
struct Setting {
    kind: u32,
    size: usize,
    value: *const c_void,
}

pub fn draw(text: &str, size: f32, weight: Weight, rtl: bool) -> Option<Drawn> {
    /// Only the opacity, one byte per pixel.
    const ALPHA_ONLY: u32 = 7;
    // SAFETY: every created object is released once, the bitmap describes
    // `pixels`, which outlives the context, and toll-free bridging makes
    // NSAttributedString and NSDictionary valid arguments.
    unsafe {
        let _pool =
            DropGuard::new(super::objc_autoreleasePoolPush(), |pool| super::objc_autoreleasePoolPop(pool));
        let line = create_line(text, size, weight, rtl);
        let (mut ascent, mut descent, mut leading) = (0.0, 0.0, 0.0);
        let advance = CTLineGetTypographicBounds(*line, &mut ascent, &mut descent, &mut leading);
        // Some letters reach out of their box.
        let space = f64::from(size).ceil();
        let below = descent.ceil() + space;
        let width = (advance + 2.0 * space).ceil() as usize;
        let height = (ascent.ceil() + space + below) as usize;
        let mut pixels = vec![0u8; width * height];
        let context = super::CGBitmapContextCreate(
            pixels.as_mut_ptr().cast(),
            width,
            height,
            8,
            width,
            null_mut(),
            ALPHA_ONLY,
        );
        if !context.is_null() {
            CGContextSetTextPosition(context, space, below);
            CTLineDraw(*line, context);
            super::CGContextRelease(context);
        }
        let coverage = Coverage {
            left: -(space as i32),
            top: below as i32 - height as i32,
            width,
            values: pixels.iter().map(|value| f32::from(*value) / 255.0).collect(),
        };
        (!context.is_null()).then_some(Drawn { coverage, advance: advance as f32 })
    }
}

/// The result releases itself.
unsafe fn create_line(
    text: &str,
    size: f32,
    weight: Weight,
    rtl: bool,
) -> DropGuard<Id, impl FnOnce(Id) + use<>> {
    const SYSTEM: u32 = 2;
    const EMPHASIZED_SYSTEM: u32 = 3;
    const BASE_WRITING_DIRECTION: u32 = 13;
    const DICTIONARY: &CStr = c"NSMutableDictionary";
    let kind = if weight == Weight::Bold { EMPHASIZED_SYSTEM } else { SYSTEM };
    let direction = i8::from(rtl);
    // SAFETY: called by `draw` inside its pool; the setting points to a live
    // value of the stated size and is copied; each guard owns what it releases.
    unsafe {
        let owned = |object: Id| DropGuard::new(object, |object| super::CFRelease(object));
        let font = owned(CTFontCreateUIFontForLanguage(kind, size.into(), null_mut()));
        let setting = Setting { kind: BASE_WRITING_DIRECTION, size: 1, value: (&raw const direction).cast() };
        let style = owned(CTParagraphStyleCreate(&setting, 1));
        let yes = send!(class(c"NSNumber"), c"numberWithBool:", 1 => i8; Id);
        let attributes = send!(class(DICTIONARY), c"dictionary"; Id);
        for (name, value) in [
            (kCTFontAttributeName, *font),
            (kCTParagraphStyleAttributeName, *style),
            (kCTForegroundColorFromContextAttributeName, yes),
        ] {
            send!(attributes, c"setObject:forKey:", value => Id, name => Id; ());
        }
        let styled = send!(class(c"NSAttributedString"), c"alloc"; Id);
        let styled = owned(send!(styled, c"initWithString:attributes:",
            string(text) => Id, attributes => Id; Id));
        owned(CTLineCreateWithAttributedString(*styled))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_are_joined_and_sit_on_the_line() {
        let ink = |text: &str, rtl| {
            let line = draw(text, 40.0, Weight::Regular, rtl).unwrap();
            let rows: Vec<bool> = line
                .coverage
                .values
                .chunks(line.coverage.width)
                .map(|row| row.iter().any(|v| *v > 0.5))
                .collect();
            let first = rows.iter().position(|ink| *ink).unwrap() as i32 + line.coverage.top;
            let last = rows.iter().rposition(|ink| *ink).unwrap() as i32 + line.coverage.top;
            (line.advance, first, last)
        };
        let (advance, first, last) = ink("H", false);
        assert!((20.0..40.0).contains(&advance) && (-32..-24).contains(&first) && (-2..=1).contains(&last));
        // Joined letters are narrower than the same letters alone.
        assert!(ink("ببب", true).0 < 2.5 * ink("ب", true).0);
        assert!(ink("हिन्दी", false).0 > 0.0);
    }
}
