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
};
