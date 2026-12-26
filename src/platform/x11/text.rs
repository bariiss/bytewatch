//! Lines of text drawn by Pango and Cairo, for scripts that our own renderer
//! lacks.
//!
//! Both libraries are part of every desktop. They are loaded while the program
//! runs, so Bytewatch still starts where they are missing.

use crate::gfx::{Coverage, Drawn, Weight};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::OnceLock;

type Object = *mut c_void;

unsafe extern "C" {
    fn dlopen(file: *const c_char, flags: c_int) -> Object;
    fn dlsym(library: Object, name: *const c_char) -> Object;
}

/// `PangoRectangle`
#[repr(C)]
#[derive(Default)]
struct Area {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
}

/// Declares the functions we need and loads all of them, or none.
macro_rules! functions {
    ($($library:literal { $($name:ident($($argument:ty),*) $(-> $result:ty)?;)* })*) => {
        struct Functions {
            $($($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*)*
        }

        impl Functions {
            /// Returns `None` if a library or a function is missing.
            fn load() -> Option<Self> {
                const LAZY: c_int = 1;
                // SAFETY: the names are NUL-terminated, the libraries stay
                // loaded, and the types are those of the C headers.
                unsafe {
                    $(
                        let library = dlopen($library.as_ptr(), LAZY);
                        if library.is_null() {
                            return None;
                        }
                        $(
                            let name = concat!(stringify!($name), "\0");
                            let $name = dlsym(library, name.as_ptr().cast());
                            if $name.is_null() {
                                return None;
                            }
                        )*
                    )*
                    Some(Self {
                        $($($name: std::mem::transmute::<
                            Object,
                            unsafe extern "C" fn($($argument),*) $(-> $result)?,
                        >($name),)*)*
                    })
                }
            }
        }
    };
}

functions! {
    c"libcairo.so.2" {
        cairo_image_surface_create(c_int, c_int, c_int) -> Object;
        cairo_image_surface_get_data(Object) -> *const u8;
        cairo_image_surface_get_stride(Object) -> c_int;
        cairo_surface_flush(Object);
        cairo_surface_destroy(Object);
        cairo_create(Object) -> Object;
        cairo_move_to(Object, f64, f64);
        cairo_destroy(Object);
    }
    c"libpango-1.0.so.0" {
        pango_font_description_from_string(*const c_char) -> Object;
        pango_font_description_set_weight(Object, c_int);
        pango_font_description_set_absolute_size(Object, f64);
        pango_font_description_free(Object);
        pango_context_set_base_dir(Object, c_int);
        pango_layout_get_context(Object) -> Object;
        pango_layout_context_changed(Object);
        pango_layout_set_auto_dir(Object, c_int);
        pango_layout_set_font_description(Object, Object);
        pango_layout_set_text(Object, *const c_char, c_int);
        pango_layout_get_pixel_extents(Object, *mut Area, *mut Area);
        pango_layout_get_baseline(Object) -> c_int;
        pango_layout_get_unknown_glyphs_count(Object) -> c_int;
    }
    c"libpangocairo-1.0.so.0" {
        pango_cairo_create_layout(Object) -> Object;
        pango_cairo_show_layout(Object, Object);
    }
    c"libgobject-2.0.so.0" {
        g_object_unref(Object);
    }
}

/// Pango counts in parts of a pixel.
const PARTS: c_int = 1024;

fn functions() -> Option<&'static Functions> {
    static FUNCTIONS: OnceLock<Option<Functions>> = OnceLock::new();
    FUNCTIONS.get_or_init(Functions::load).as_ref()
}

pub fn is_available() -> bool {
    functions().is_some()
}

pub fn draw(text: &str, size: f32, weight: Weight, rtl: bool) -> Option<Drawn> {
    let library = functions()?;
    let measuring = Surface::new(library, 1, 1)?;
    let layout = Layout::new(&measuring, text, size, weight, rtl);
    // SAFETY: the layout is alive, and both areas are valid places to write to.
    let (ink, logical, baseline, unknown) = unsafe {
        let (mut ink, mut logical) = (Area::default(), Area::default());
        (library.pango_layout_get_pixel_extents)(layout.object, &mut ink, &mut logical);
        let baseline = (library.pango_layout_get_baseline)(layout.object) / PARTS;
        (ink, logical, baseline, (library.pango_layout_get_unknown_glyphs_count)(layout.object))
    };
    if unknown > 0 {
        return None;
    }
    let (left, top) = (ink.x.min(0) - 1, ink.y.min(0) - 1);
    let width = (ink.x + ink.width).max(1) - left + 1;
    let height = (ink.y + ink.height).max(1) - top + 1;
    let surface = Surface::new(library, width, height)?;
    let layout = Layout::new(&surface, text, size, weight, rtl);
    // SAFETY: the surface has `height` rows of `stride` bytes, of which `width`
    // are used, and stays alive while they are copied.
    let values = unsafe {
        (library.cairo_move_to)(surface.context, f64::from(-left), f64::from(-top));
        (library.pango_cairo_show_layout)(surface.context, layout.object);
        (library.cairo_surface_flush)(surface.object);
        let data = (library.cairo_image_surface_get_data)(surface.object);
        let stride = (library.cairo_image_surface_get_stride)(surface.object);
        if data.is_null() {
            return None;
        }
        let rows = (0..height).flat_map(|row| {
            let start = data.offset((row * stride) as isize);
            std::slice::from_raw_parts(start, width as usize)
        });
        rows.map(|value| f32::from(*value) / 255.0).collect()
    };
    let coverage = Coverage { left, top: top - baseline, width: width as usize, values };
    Some(Drawn { coverage, advance: logical.width as f32 })
}

/// A picture of opacities, and a pen for it.
struct Surface {
    library: &'static Functions,
    object: Object,
    context: Object,
}

impl Surface {
    fn new(library: &'static Functions, width: c_int, height: c_int) -> Option<Self> {
        const ALPHA_ONLY: c_int = 2;
        // SAFETY: Cairo never returns null; a failed object ignores all calls
        // and has no data.
        unsafe {
            let object = (library.cairo_image_surface_create)(ALPHA_ONLY, width, height);
            let context = (library.cairo_create)(object);
            Some(Self { library, object, context })
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: both objects belong to this value alone.
        unsafe {
            (self.library.cairo_destroy)(self.context);
            (self.library.cairo_surface_destroy)(self.object);
        }
    }
}

struct Layout {
    library: &'static Functions,
    object: Object,
}

impl Layout {
    fn new(surface: &Surface, text: &str, size: f32, weight: Weight, rtl: bool) -> Self {
        const FONT: &CStr = c"Sans";
        const BOLD: c_int = 700;
        let library = surface.library;
        // SAFETY: Pango copies the text and the font description, and the text
        // has the stated length.
        unsafe {
            let object = (library.pango_cairo_create_layout)(surface.context);
            let font = (library.pango_font_description_from_string)(FONT.as_ptr());
            if weight == Weight::Bold {
                (library.pango_font_description_set_weight)(font, BOLD);
            }
            (library.pango_font_description_set_absolute_size)(font, f64::from(size) * f64::from(PARTS));
            (library.pango_layout_set_font_description)(object, font);
            (library.pango_font_description_free)(font);
            (library.pango_context_set_base_dir)((library.pango_layout_get_context)(object), rtl.into());
            (library.pango_layout_set_auto_dir)(object, 0);
            (library.pango_layout_context_changed)(object);
            (library.pango_layout_set_text)(object, text.as_ptr().cast(), text.len() as c_int);
            Self { library, object }
        }
    }
}

impl Drop for Layout {
    fn drop(&mut self) {
        // SAFETY: the object belongs to this value alone.
        unsafe { (self.library.g_object_unref)(self.object) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_are_joined_and_sit_on_the_line() {
        if !is_available() {
            return; // A computer without a desktop.
        }
        let line = draw("H", 40.0, Weight::Regular, false).unwrap();
        let rows = line.coverage.values.chunks(line.coverage.width);
        let ink: Vec<bool> = rows.map(|row| row.iter().any(|value| *value > 0.5)).collect();
        let first = ink.iter().position(|ink| *ink).unwrap() as i32 + line.coverage.top;
        let last = ink.iter().rposition(|ink| *ink).unwrap() as i32 + line.coverage.top;
        assert!((20.0..40.0).contains(&line.advance), "{}", line.advance);
        assert!((-34..-24).contains(&first) && (-2..=1).contains(&last), "{first} {last}");
    }
}
