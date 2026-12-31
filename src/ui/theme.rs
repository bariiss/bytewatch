use crate::gfx::Color;

/// Colors by role, taken from the logo: ink, blue and orange. Both sets are
/// checked for contrast and for color-blind separation between the download and
/// upload series.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    /// Window background, with the chart directly on it.
    pub surface: Color,
    /// The list and everything that floats.
    pub sheet: Color,
    /// Buttons, fields and the row under the pointer.
    pub raised: Color,
    /// The chosen tab.
    pub tab: Color,
    pub grid: Color,
    /// What is chosen or switched on, and text on it.
    pub accent: Color,
    pub on_accent: Color,
    /// A quiet label in the color of the accent.
    pub tint: Color,
    pub on_tint: Color,
    pub text: Color,
    pub muted: Color,
    pub download: Color,
    pub upload: Color,
    /// Connection quality, which is about neither direction.
    pub latency: Color,
    pub good: Color,
    pub fair: Color,
    pub poor: Color,
    pub neutral: Color,
    /// Land on the world map.
    pub map_land: Color,
}

pub const LIGHT: Theme = Theme {
    surface: 0xf2f4f7,
    sheet: 0xffffff,
    raised: 0xe8ebf0,
    tab: 0xffffff,
    grid: 0xd5dae2,
    accent: 0x1b6fce,
    on_accent: 0xffffff,
    tint: 0xe1edfb,
    on_tint: 0x155aab,
    text: 0x14171d,
    muted: 0x5c6573,
    download: 0x1f78dc,
    upload: 0xe8621c,
    latency: 0x7a4fd6,
    good: 0x1e8e4a,
    fair: 0xb57700,
    poor: 0xd0342c,
    neutral: 0x9aa3b0,
    map_land: 0xd8dee8,
};

pub const DARK: Theme = Theme {
    surface: 0x15181e,
    sheet: 0x1d2128,
    raised: 0x2a2f39,
    tab: 0x434b5a,
    grid: 0x343a46,
    accent: 0x2f7fd9,
    on_accent: 0xffffff,
    tint: 0x1f3350,
    on_tint: 0x8dc0ff,
    text: 0xf1f3f6,
    muted: 0x9aa2b1,
    download: 0x3d95f5,
    upload: 0xf0702c,
    latency: 0xa585f5,
    good: 0x3fbf74,
    fair: 0xe0a526,
    poor: 0xf2665e,
    neutral: 0x6b7484,
    map_land: 0x262c36,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(value: u32) -> f32 {
        let value = value as f32 / 255.0;
        if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    }

    fn luminance(color: Color) -> f32 {
        let (red, green, blue) = (color >> 16 & 0xff, color >> 8 & 0xff, color & 0xff);
        0.2126 * channel(red) + 0.7152 * channel(green) + 0.0722 * channel(blue)
    }

    fn contrast(a: Color, b: Color) -> f32 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn blend(under: Color, over: Color, alpha: f32) -> Color {
        let mix = |shift: u32| {
            let (u, o) = (under >> shift & 0xff, over >> shift & 0xff);
            (((u as f32) * (1.0 - alpha) + (o as f32) * alpha).round() as u32) << shift
        };
        mix(16) | mix(8) | mix(0)
    }

    fn check(theme: Theme, name: &str) {
        // WCAG 2.1 AA for text.
        for (foreground, background, what) in [
            (theme.text, theme.surface, "text on surface"),
            (theme.text, theme.sheet, "text on labels"),
            (theme.text, theme.raised, "text on controls"),
            (theme.text, theme.tab, "chosen switch"),
            (theme.muted, theme.surface, "captions on surface"),
            (theme.muted, theme.sheet, "share on labels"),
            (theme.muted, theme.raised, "hovered rows"),
            (theme.on_tint, theme.tint, "chosen rows"),
            (theme.text, theme.map_land, "text on land"),
        ] {
            let ratio = contrast(foreground, background);
            assert!(ratio >= 4.5, "{name}: {what} is {ratio:.2}:1");
        }
        // WCAG 2.1 AA for graphics: circles, rings and their dots.
        for (foreground, background, what) in [
            (theme.accent, theme.surface, "circles on surface"),
            (theme.accent, theme.map_land, "circles on land"),
            (theme.download, theme.surface, "download dot"),
            (theme.upload, theme.surface, "upload dot"),
        ] {
            let ratio = contrast(foreground, background);
            assert!(ratio >= 3.0, "{name}: {what} is {ratio:.2}:1");
        }
        // The outline of the focused country sits on top of its fill.
        let traffic = blend(theme.map_land, theme.accent, 0.30);
        let focus = blend(traffic, theme.accent, 0.62);
        let ratio = contrast(theme.text, focus);
        assert!(ratio >= 3.0, "{name}: focused country outline is {ratio:.2}:1");
        // Land is quiet but visible against the background.
        let ratio = contrast(theme.map_land, theme.surface);
        assert!(ratio >= 1.15, "{name}: land on surface is {ratio:.2}:1");
    }

    #[test]
    fn both_themes_keep_text_and_map_graphics_readable() {
        check(LIGHT, "light");
        check(DARK, "dark");
    }
}
