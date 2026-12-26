//! Country names and flags from `data/flags.bin`.
//!
//! The file starts with the number of countries. An entry has the code, a name
//! with its length in front, 32 colors (red, green, blue, opacity) and the
//! length of the image, in which every byte repeats a color 1 to 8 times.

use crate::gfx::Image;
use std::sync::LazyLock;

static DATA: &[u8] = include_bytes!("../../data/flags.bin");
static COUNTRIES: LazyLock<Vec<Entry>> = LazyLock::new(|| read(DATA).unwrap_or_default());

/// Width and height of the images in pixels. Narrower flags are centered.
pub const FLAG_SIZE: (usize, usize) = (44, 28);
const COLORS: usize = 32;

struct Entry {
    code: &'static str,
    name: &'static str,
    colors: &'static [[u8; 4]],
    runs: &'static [u8],
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Country(usize);

impl Country {
    pub fn by_code(code: [u8; 2]) -> Option<Self> {
        COUNTRIES.binary_search_by_key(&code.as_slice(), |entry| entry.code.as_bytes()).ok().map(Self)
    }

    /// Two letters, such as "TR".
    pub fn code(self) -> &'static str {
        COUNTRIES[self.0].code
    }

    pub fn name(self) -> &'static str {
        COUNTRIES[self.0].name
    }

    pub fn flag(self) -> Image {
        let entry = &COUNTRIES[self.0];
        let mut pixels = Vec::with_capacity(FLAG_SIZE.0 * FLAG_SIZE.1);
        for run in entry.runs {
            let color = entry.colors[usize::from(run >> 3)];
            pixels.extend(std::iter::repeat_n(color, usize::from(run & 7) + 1));
        }
        pixels.resize(FLAG_SIZE.0 * FLAG_SIZE.1, [0; 4]);
        Image { width: FLAG_SIZE.0, height: FLAG_SIZE.1, pixels }
    }
}

impl std::fmt::Debug for Country {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

fn read(data: &'static [u8]) -> Option<Vec<Entry>> {
    let (count, mut rest) = data.split_first_chunk::<2>()?;
    let mut take = |len: usize| {
        let (part, tail) = rest.split_at_checked(len)?;
        rest = tail;
        Some(part)
    };
    (0..u16::from_le_bytes(*count))
        .map(|_| {
            let code = std::str::from_utf8(take(2)?).ok()?;
            let name_len = usize::from(take(1)?[0]);
            let name = std::str::from_utf8(take(name_len)?).ok()?;
            let colors = take(COLORS * 4)?.as_chunks::<4>().0;
            let len = take(2)?;
            let runs = take(usize::from(u16::from_le_bytes([len[0], len[1]])))?;
            Some(Entry { code, name, colors, runs })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_flag_is_complete() {
        assert!(COUNTRIES.len() >= 249);
        assert!(COUNTRIES.is_sorted_by_key(|entry| entry.code));
        for entry in COUNTRIES.iter() {
            let pixels: usize = entry.runs.iter().map(|run| usize::from(run & 7) + 1).sum();
            assert_eq!(pixels, FLAG_SIZE.0 * FLAG_SIZE.1, "{}", entry.name);
        }
    }

    #[test]
    fn flags_have_their_colors() {
        let center = |code: &[u8; 2]| {
            Country::by_code(*code).unwrap().flag().pixels[FLAG_SIZE.0 * (FLAG_SIZE.1 / 2) + FLAG_SIZE.0 / 2]
        };
        let [red, green, blue, opacity] = center(b"JP");
        assert!(red > 150 && green < 60 && blue < 90 && opacity == 255);
        assert_eq!(Country::by_code(*b"??"), None);
    }
}
