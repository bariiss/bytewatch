//! Human-readable amounts (decimal units, three significant digits).

/// How a language writes amounts.
#[derive(Clone, Copy, Debug)]
pub struct Format {
    pub decimal: char,
    /// Bytes, thousands of bytes, and so on.
    pub bytes: [&'static str; 6],
    /// Bits per second, thousands of bits per second, and so on.
    pub bit_rates: [&'static str; 5],
    /// Follows a unit of bytes.
    pub per_second: &'static str,
    pub milliseconds: &'static str,
    pub seconds: &'static str,
    /// Speeds in bits instead of bytes, the way internet providers count.
    pub bits: bool,
}

/// What the command line uses, whatever the language of the window.
pub const PLAIN: Format = Format {
    decimal: '.',
    bytes: ["B", "KB", "MB", "GB", "TB", "PB"],
    bit_rates: ["bps", "Kbps", "Mbps", "Gbps", "Tbps"],
    per_second: "/s",
    milliseconds: "ms",
    seconds: "s",
    bits: false,
};

impl Format {
    pub fn bytes(&self, value: f64) -> String {
        let (number, unit) = shorten(value, self.bytes.len());
        format!("{} {}", self.number(&number), self.bytes[unit])
    }

    /// An amount that a person chose, without trailing zeros.
    pub fn round_bytes(&self, value: f64) -> String {
        let (number, unit) = shorten(value, self.bytes.len());
        format!("{} {}", self.number(&trim(number)), self.bytes[unit])
    }

    pub fn rate(&self, bytes_per_second: f64) -> String {
        self.rate_as(bytes_per_second, |number| number)
    }

    /// Axis labels sit on round numbers, so trailing zeros are noise there.
    pub fn axis_rate(&self, bytes_per_second: f64) -> String {
        self.rate_as(bytes_per_second, trim)
    }

    fn rate_as(&self, bytes_per_second: f64, tidy: impl Fn(String) -> String) -> String {
        if self.bits {
            let (number, unit) = shorten(bytes_per_second * 8.0, self.bit_rates.len());
            format!("{} {}", self.number(&tidy(number)), self.bit_rates[unit])
        } else {
            let (number, unit) = shorten(bytes_per_second, self.bytes.len());
            format!("{} {}{}", self.number(&tidy(number)), self.bytes[unit], self.per_second)
        }
    }

    /// A duration in milliseconds, or in seconds when it is long.
    pub fn time(&self, seconds: f64) -> String {
        let ms = seconds * 1000.0;
        let (number, unit) = if ms < 9.95 {
            (format!("{ms:.1}"), self.milliseconds)
        } else if ms < 999.5 {
            (format!("{ms:.0}"), self.milliseconds)
        } else {
            (format!("{seconds:.1}"), self.seconds)
        };
        format!("{} {unit}", self.number(&number))
    }

    /// Axis labels sit on round numbers of milliseconds.
    pub fn axis_time(&self, seconds: f64) -> String {
        format!("{:.0} {}", seconds * 1000.0, self.milliseconds)
    }

    /// A part of a whole, given from 0 to 1.
    pub fn share(&self, part: f64) -> String {
        let percent = part * 100.0;
        if percent <= 0.0 {
            "0%".into()
        } else if percent < 0.1 {
            self.number("<0.1%")
        } else if percent < 9.95 {
            self.number(&format!("{percent:.1}%"))
        } else {
            format!("{percent:.0}%")
        }
    }

    /// Writes a number that uses a point the way the language does.
    pub fn number(&self, number: &str) -> String {
        number.replace('.', &self.decimal.to_string())
    }

    /// Reads what a person types: "5 GB", "1,5gb" or "800 MB". A number without
    /// a unit counts as gigabytes.
    pub fn parse_bytes(&self, text: &str) -> Option<u64> {
        const GIGABYTES: usize = 3;
        let text: String = text.trim().chars().map(plain_digit).collect();
        let end = text.find(|c: char| !matches!(c, '0'..='9' | '.' | ',')).unwrap_or(text.len());
        let (number, unit) = text.split_at(end);
        let number: f64 = number.replace(',', ".").parse().ok()?;
        let unit = unit.trim().to_lowercase();
        let find = |units: &[&str]| units.iter().position(|known| known.to_lowercase() == unit);
        let power = if unit.is_empty() {
            GIGABYTES
        } else {
            find(&self.bytes).or_else(|| find(&PLAIN.bytes)).or_else(|| find(&["", "k", "m", "g", "t"]))?
        };
        let bytes = number * 1000f64.powi(power as i32);
        (bytes.is_finite() && bytes < 1e18).then_some(bytes.round() as u64)
    }
}

/// Drops zeros after the decimal point.
fn trim(number: String) -> String {
    if number.contains('.') { number.trim_end_matches('0').trim_end_matches('.').to_owned() } else { number }
}

/// Turns the digits of other scripts into the ones that Rust reads.
pub(crate) fn plain_digit(c: char) -> char {
    // Arabic, Persian, Devanagari, Bengali and full-width digits.
    const ZEROS: [u32; 5] = [0x660, 0x6f0, 0x966, 0x9e6, 0xff10];
    let digit = ZEROS.iter().find_map(|zero| (c as u32).checked_sub(*zero).filter(|digit| *digit < 10));
    digit.and_then(|digit| char::from_digit(digit, 10)).unwrap_or(c)
}

/// Three significant digits and the index of the unit they are in.
fn shorten(value: f64, units: usize) -> (String, usize) {
    let mut value = value.max(0.0);
    let mut unit = 0;
    // 999.5 would print as "1000", so move to the next unit just before that.
    while value >= 999.5 && unit + 1 < units {
        value /= 1000.0;
        unit += 1;
    }
    let decimals = match value {
        _ if unit == 0 => 0,
        v if v < 9.995 => 2,
        v if v < 99.95 => 1,
        _ => 0,
    };
    (format!("{value:.decimals$}"), unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_three_significant_digits() {
        assert_eq!(PLAIN.bytes(0.0), "0 B");
        assert_eq!(PLAIN.bytes(999.0), "999 B");
        assert_eq!(PLAIN.bytes(1_000.0), "1.00 KB");
        assert_eq!(PLAIN.bytes(12_345.0), "12.3 KB");
        assert_eq!(PLAIN.bytes(123_456_789.0), "123 MB");
    }

    #[test]
    fn never_prints_four_digits_when_rounding_up() {
        assert_eq!(PLAIN.bytes(999.7), "1.00 KB");
        assert_eq!(PLAIN.bytes(999_700.0), "1.00 MB");
        assert_eq!(PLAIN.bytes(9_996.0), "10.0 KB");
        assert_eq!(PLAIN.bytes(99_960.0), "100 KB");
    }

    #[test]
    fn times_and_shares_are_short() {
        assert_eq!([0.0087, 0.0234, 0.9996].map(|s| PLAIN.time(s)), ["8.7 ms", "23 ms", "1.0 s"]);
        assert_eq!([0.0, 0.0002, 0.0123, 0.5].map(|s| PLAIN.share(s)), ["0%", "<0.1%", "1.2%", "50%"]);
    }

    #[test]
    fn axis_labels_drop_trailing_zeros() {
        assert_eq!(PLAIN.axis_rate(0.0), "0 B/s");
        assert_eq!(PLAIN.axis_rate(5_000_000.0), "5 MB/s");
        assert_eq!(PLAIN.axis_rate(2_500_000.0), "2.5 MB/s");
        assert_eq!(PLAIN.axis_rate(100_000.0), "100 KB/s");
        assert_eq!([5e9, 2.5e9, 5e8].map(|b| PLAIN.round_bytes(b)), ["5 GB", "2.5 GB", "500 MB"]);
    }

    #[test]
    fn speeds_can_be_in_bits() {
        let bits = Format { bits: true, ..PLAIN };
        assert_eq!([0.0, 1_250_000.0].map(|r| bits.rate(r)), ["0 bps", "10.0 Mbps"]);
        assert_eq!(bits.axis_rate(1_250_000.0), "10 Mbps");
        assert_eq!(bits.bytes(1_000.0), "1.00 KB"); // Amounts stay in bytes.
    }

    #[test]
    fn follows_the_language() {
        let french = Format { decimal: ',', bytes: ["o", "Ko", "Mo", "Go", "To", "Po"], ..PLAIN };
        assert_eq!(french.rate(1_234_000.0), "1,23 Mo/s");
        assert_eq!(french.time(0.0051), "5,1 ms");
        assert_eq!(french.parse_bytes("1,5 Go"), Some(1_500_000_000));
        assert_eq!(french.parse_bytes("1.5 GB"), Some(1_500_000_000));
    }

    #[test]
    fn reads_amounts() {
        let read = |text| PLAIN.parse_bytes(text);
        assert_eq!(read("5"), Some(5_000_000_000));
        assert_eq!(
            [read(" 800 mb "), read("200M"), read("12B")],
            [Some(800_000_000), Some(200_000_000), Some(12)]
        );
        assert_eq!([read("٢٥ GB"), read("५")], [Some(25_000_000_000), Some(5_000_000_000)]);
        assert_eq!(
            [read(""), read("GB"), read("5 apples"), read("-1 GB"), read("1e99 GB"), read("1.2.3")],
            [None; 6]
        );
    }
}
