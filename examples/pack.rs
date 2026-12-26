//! Writes the files in `data/`. See `data/update.sh`, which downloads the sources.
//!
//! Usage: cargo run --example pack -- networks EDITION SOURCE_DIR OUT
//!        cargo run --example pack -- flags SOURCE_DIR OUT
//!        cargo run --example pack -- countries SOURCE_DIR OUT

use bytewatch::geo::{Country, FLAG_SIZE};
use bytewatch::i18n::Language;
use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fs;
use std::net::IpAddr;
use std::path::Path;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn main() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (data, out) = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["networks", edition, source, out] => (networks(edition, Path::new(source))?, out),
        ["flags", source, out] => (flags(Path::new(source))?, out),
        ["countries", source, out] => (countries(Path::new(source))?, out),
        _ => return Err("see the top of examples/pack.rs".into()),
    };
    fs::write(out, &data)?;
    println!("wrote {out}: {} KB", data.len() / 1000);
    Ok(())
}

/// Country code and AS number.
type Pair = ([u8; 2], u32);

/// First address of each range and what it belongs to.
#[derive(Default)]
struct Ranges {
    countries: BTreeMap<u64, Option<[u8; 2]>>,
    networks: BTreeMap<u64, Option<u32>>,
}

fn networks(edition: &str, source: &Path) -> Result<Vec<u8>> {
    assert_eq!(edition.len(), 7, "the edition looks like 2026-12");
    let (mut v4, mut v6) = (Ranges::default(), Ranges::default());
    let mut names: BTreeMap<u32, String> = BTreeMap::from([(0, String::new())]);

    for line in fs::read_to_string(source.join("country.csv"))?.lines() {
        let fields = csv(line);
        let [first, last, code] = &fields[..] else { return Err(line.into()) };
        let (is_v4, first, end) = span(first, last)?;
        let code: [u8; 2] = code.as_bytes().try_into()?;
        add(&mut if is_v4 { &mut v4 } else { &mut v6 }.countries, first, end, code);
    }
    for line in fs::read_to_string(source.join("asn.csv"))?.lines() {
        let fields = csv(line);
        let [first, last, number, name] = &fields[..] else { return Err(line.into()) };
        let (is_v4, first, end) = span(first, last)?;
        let number = number.parse()?;
        add(&mut if is_v4 { &mut v4 } else { &mut v6 }.networks, first, end, number);
        names.entry(number).or_insert_with(|| name.chars().filter(|c| !c.is_control()).collect());
    }

    let (v4, v6) = (v4.merge(), v6.merge());
    // Frequent pairs get small numbers, which take fewer bytes.
    let mut uses: HashMap<Pair, usize> = HashMap::new();
    v4.iter().chain(&v6).for_each(|(_, pair)| *uses.entry(*pair).or_default() += 1);
    let mut pairs: Vec<Pair> = uses.keys().copied().collect();
    pairs.sort_by_key(|pair| (std::cmp::Reverse(uses[pair]), *pair));
    let pair_index: HashMap<Pair, usize> = pairs.iter().enumerate().map(|(i, pair)| (*pair, i)).collect();
    let name_index: HashMap<u32, usize> = names.keys().enumerate().map(|(i, number)| (*number, i)).collect();

    let (mut table, mut text) = (Vec::new(), Vec::new());
    for (number, name) in &names {
        text.extend_from_slice(name.as_bytes());
        table.extend_from_slice(&number.to_le_bytes());
        table.extend_from_slice(&u32::try_from(text.len())?.to_le_bytes());
    }
    let mut pair_table = Vec::new();
    for (country, number) in &pairs {
        pair_table.extend_from_slice(country);
        pair_table.extend_from_slice(&u32::try_from(name_index[number])?.to_le_bytes()[..3]);
    }
    let (index_v4, ranges_v4) = encode(&v4, &pair_index, 4, 8)?;
    let (index_v6, ranges_v6) = encode(&v6, &pair_index, 8, 16)?;

    let sections = [table, text, pair_table, index_v4, ranges_v4, index_v6, ranges_v6];
    let mut out = [b"BWN1", edition.as_bytes(), b"\0"].concat();
    let mut at = out.len() + (sections.len() + 1) * 4;
    out.extend_from_slice(&u32::try_from(at)?.to_le_bytes());
    for section in &sections {
        at += section.len();
        out.extend_from_slice(&u32::try_from(at)?.to_le_bytes());
    }
    out.extend(sections.concat());
    println!("{} + {} ranges, {} networks, {} pairs", v4.len(), v6.len(), names.len(), pairs.len());
    Ok(out)
}

impl Ranges {
    /// Joins both lists and drops borders where nothing changes.
    fn merge(&self) -> Vec<(u64, Pair)> {
        let mut borders: Vec<u64> = self.countries.keys().chain(self.networks.keys()).copied().collect();
        borders.sort_unstable();
        borders.dedup();
        let mut merged: Vec<(u64, Pair)> = Vec::new();
        for border in borders {
            let country = self.countries.range(..=border).next_back().and_then(|(_, code)| *code);
            let network = self.networks.range(..=border).next_back().and_then(|(_, number)| *number);
            let pair = (country.unwrap_or(*b"ZZ"), network.unwrap_or(0));
            if merged.last().is_none_or(|(_, last)| *last != pair) {
                merged.push((border, pair));
            }
        }
        merged
    }
}

/// Adds a range and marks its end, unless another range starts right there.
fn add<T>(ranges: &mut BTreeMap<u64, Option<T>>, first: u64, end: Option<u64>, value: T) {
    ranges.insert(first, Some(value));
    if let Some(end) = end {
        ranges.entry(end).or_insert(None);
    }
}

/// First address of a range and the one after its last, as numbers. Only the
/// first half of an IPv6 address matters.
fn span(first: &str, last: &str) -> Result<(bool, u64, Option<u64>)> {
    let number = |address: &str| -> Result<(bool, u64)> {
        Ok(match address.parse()? {
            IpAddr::V4(ip) => (true, u64::from(u32::from(ip))),
            IpAddr::V6(ip) => (false, (u128::from(ip) >> 64) as u64),
        })
    };
    let ((is_v4, first), (_, last)) = (number(first)?, number(last)?);
    let end = last.checked_add(1).filter(|end| !is_v4 || *end <= u64::from(u32::MAX));
    Ok((is_v4, first, end))
}

/// See `src/geo/networks.rs` for the format.
fn encode(
    ranges: &[(u64, Pair)],
    pairs: &HashMap<Pair, usize>,
    width: usize,
    step: u32,
) -> Result<(Vec<u8>, Vec<u8>)> {
    let (mut index, mut out) = (Vec::new(), Vec::new());
    let mut before = 0;
    for (i, (start, pair)) in ranges.iter().enumerate() {
        if i % 64 == 0 {
            index.extend_from_slice(&start.to_le_bytes()[..width]);
            index.extend_from_slice(&u32::try_from(out.len())?.to_le_bytes());
        } else {
            let distance = start - before;
            let aligned = distance % (1 << step) == 0;
            write_number(&mut out, if aligned { distance >> step << 1 } else { distance << 1 | 1 });
        }
        write_number(&mut out, pairs[pair] as u64);
        before = *start;
    }
    Ok((index, out))
}

fn write_number(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn csv(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut quoted = false;
    let mut characters = line.chars().peekable();
    while let Some(c) = characters.next() {
        match c {
            '"' if quoted && characters.peek() == Some(&'"') => {
                characters.next();
                fields.last_mut().expect("never empty").push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(String::new()),
            _ => fields.last_mut().expect("never empty").push(c),
        }
    }
    fields
}

/// The source uses formal names, which are too long for a list.
const SHORT_NAMES: [(&str, &str); 21] = [
    ("BO", "Bolivia"),
    ("CC", "Cocos Islands"),
    ("CD", "DR Congo"),
    ("CG", "Congo"),
    ("CN", "China"),
    ("FK", "Falkland Islands"),
    ("FM", "Micronesia"),
    ("IR", "Iran"),
    ("KP", "North Korea"),
    ("KR", "South Korea"),
    ("LA", "Laos"),
    ("MD", "Moldova"),
    ("SX", "Sint Maarten"),
    ("SZ", "Eswatini"),
    ("TR", "Türkiye"),
    ("TW", "Taiwan"),
    ("TZ", "Tanzania"),
    ("VA", "Vatican City"),
    ("VE", "Venezuela"),
    ("VG", "British Virgin Islands"),
    ("VI", "US Virgin Islands"),
];

fn flags(source: &Path) -> Result<Vec<u8>> {
    // One `"TR": "Turkey",` per line.
    let countries: BTreeMap<String, String> = fs::read_to_string(source.join("countries.json"))?
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('"');
            Some((parts.nth(1)?.to_owned(), parts.nth(1)?.to_owned()))
        })
        .filter(|(code, _)| code.len() == 2)
        .collect();
    let mut out = u16::try_from(countries.len())?.to_le_bytes().to_vec();
    for (code, name) in &countries {
        let name =
            SHORT_NAMES.iter().find(|(short, _)| short == code).map_or(name.as_str(), |(_, name)| name);
        let raw =
            fs::read(source.join("raw").join(code.to_lowercase())).map_err(|e| format!("{code}: {e}"))?;
        let mut pixels = raw.as_chunks::<4>().0.to_vec();
        assert_eq!(pixels.len(), FLAG_SIZE.0 * FLAG_SIZE.1);
        for pixel in &mut pixels {
            if pixel[3] == 0 {
                *pixel = [0; 4];
            }
        }
        outline(&mut pixels);
        let colors = palette(&pixels, 32);
        let mut runs: Vec<u8> = Vec::new();
        for pixel in &pixels {
            let color = nearest(&colors, *pixel) as u8;
            match runs.last_mut() {
                Some(run) if *run >> 3 == color && *run & 7 < 7 => *run += 1,
                _ => runs.push(color << 3),
            }
        }
        out.extend_from_slice(code.as_bytes());
        out.push(u8::try_from(name.len())?);
        out.extend_from_slice(name.as_bytes());
        out.extend(colors.concat());
        out.extend_from_slice(&u16::try_from(runs.len())?.to_le_bytes());
        out.extend(runs);
    }
    Ok(out)
}

/// Names from the Unicode CLDR, one file per language with one
/// `"TR": "Türkiye",` per line. See `src/geo/flags.rs` for the format.
fn countries(source: &Path) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    // English comes with the flags.
    for language in &Language::ALL[1..] {
        let text = fs::read_to_string(source.join(format!("{}.json", language.code())))?;
        let names: HashMap<&str, &str> = text
            .lines()
            .filter_map(|line| {
                let mut parts = line.split('"');
                Some((parts.nth(1)?, parts.nth(1)?))
            })
            .collect();
        for country in Country::all() {
            let code = country.code();
            // Some names have a shorter form that people use more often. For these
            // two it is only an abbreviation.
            let short = names.get(format!("{code}-alt-short").as_str());
            let short = short.filter(|_| !["GB", "US"].contains(&code));
            let name = short.or_else(|| names.get(code)).ok_or(format!("{language:?} lacks {code}"))?;
            out.push(u8::try_from(name.len())?);
            out.extend_from_slice(name.as_bytes());
        }
    }
    Ok(out)
}

/// Darkens the edge, so that white flags stand out from a white background.
fn outline(pixels: &mut [[u8; 4]]) {
    let (width, height) = FLAG_SIZE;
    let before = pixels.to_vec();
    let clear = |x: usize, y: usize| x >= width || y >= height || before[y * width + x][3] < 128;
    for y in 0..height {
        for x in 0..width {
            let neighbors = [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)];
            if !clear(x, y) && neighbors.into_iter().any(|(x, y)| clear(x, y)) {
                for channel in &mut pixels[y * width + x][..3] {
                    *channel = (u16::from(*channel) * 4 / 5) as u8;
                }
            }
        }
    }
}

/// Picks colors by splitting the most varied group until there are enough.
fn palette(pixels: &[[u8; 4]], size: usize) -> Vec<[u8; 4]> {
    let spread = |group: &Vec<[u8; 4]>| {
        (0..4)
            .map(|c| {
                let values = || group.iter().map(|p| p[c]);
                (values().max().unwrap_or(0) - values().min().unwrap_or(0), c)
            })
            .max()
            .unwrap_or_default()
    };
    let mut groups = vec![pixels.to_vec()];
    while groups.len() < size {
        let widest = (0..groups.len()).max_by_key(|i| spread(&groups[*i]).0).expect("never empty");
        let (range, channel) = spread(&groups[widest]);
        if range == 0 {
            break;
        }
        let mut group = groups.swap_remove(widest);
        let low = group.iter().map(|p| p[channel]).min().unwrap_or(0);
        let upper = group.extract_if(.., |p| p[channel] > low + (range - 1) / 2).collect();
        groups.extend([group, upper]);
    }
    let mut colors: Vec<[u8; 4]> = groups
        .iter()
        .map(|group| {
            // The most frequent color, so that flat areas stay exact.
            let mut uses: HashMap<[u8; 4], usize> = HashMap::new();
            group.iter().for_each(|p| *uses.entry(*p).or_default() += 1);
            uses.into_iter().max_by_key(|(color, count)| (*count, *color)).map_or([0; 4], |(color, _)| color)
        })
        .collect();
    colors.sort_unstable();
    colors.resize(size, [0; 4]);
    colors
}

fn nearest(colors: &[[u8; 4]], pixel: [u8; 4]) -> usize {
    let distance = |color: &[u8; 4]| -> u32 {
        color.iter().zip(pixel).map(|(a, b)| u32::from(a.abs_diff(b)).pow(2)).sum()
    };
    (0..colors.len()).min_by_key(|i| distance(&colors[*i])).unwrap_or(0)
}
