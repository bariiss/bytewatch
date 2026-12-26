//! Human-readable byte counts (decimal units, three significant digits).

const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];

pub fn bytes(value: f64) -> String {
    let mut value = value.max(0.0);
    let mut unit = 0;
    // 999.5 would print as "1000", so move to the next unit just before that.
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    let decimals = match value {
        _ if unit == 0 => 0,
        v if v < 9.995 => 2,
        v if v < 99.95 => 1,
        _ => 0,
    };
    format!("{value:.decimals$} {}", UNITS[unit])
}

pub fn rate(bytes_per_second: f64) -> String {
    format!("{}/s", bytes(bytes_per_second))
}

/// Axis labels sit on round numbers, so trailing zeros are noise there.
pub fn axis_rate(bytes_per_second: f64) -> String {
    let text = bytes(bytes_per_second);
    let (number, unit) = text.split_once(' ').unwrap_or((&text, "B"));
    let number =
        if number.contains('.') { number.trim_end_matches('0').trim_end_matches('.') } else { number };
    format!("{number} {unit}/s")
}

/// A duration in milliseconds, or in seconds when it is long.
pub fn time(seconds: f64) -> String {
    let ms = seconds * 1000.0;
    if ms < 9.95 {
        format!("{ms:.1} ms")
    } else if ms < 999.5 {
        format!("{ms:.0} ms")
    } else {
        format!("{seconds:.1} s")
    }
}

/// Axis labels sit on round numbers of milliseconds.
pub fn axis_time(seconds: f64) -> String {
    format!("{:.0} ms", seconds * 1000.0)
}

/// A part of a whole, given from 0 to 1.
pub fn share(part: f64) -> String {
    let percent = part * 100.0;
    if percent <= 0.0 {
        "0%".into()
    } else if percent < 0.1 {
        "<0.1%".into()
    } else if percent < 9.95 {
        format!("{percent:.1}%")
    } else {
        format!("{percent:.0}%")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_three_significant_digits() {
        assert_eq!(bytes(0.0), "0 B");
        assert_eq!(bytes(999.0), "999 B");
        assert_eq!(bytes(1_000.0), "1.00 KB");
        assert_eq!(bytes(12_345.0), "12.3 KB");
        assert_eq!(bytes(123_456_789.0), "123 MB");
    }

    #[test]
    fn never_prints_four_digits_when_rounding_up() {
        assert_eq!(bytes(999.7), "1.00 KB");
        assert_eq!(bytes(999_700.0), "1.00 MB");
        assert_eq!(bytes(9_996.0), "10.0 KB");
        assert_eq!(bytes(99_960.0), "100 KB");
    }

    #[test]
    fn times_and_shares_are_short() {
        assert_eq!([0.0087, 0.0234, 0.9996].map(time), ["8.7 ms", "23 ms", "1.0 s"]);
        assert_eq!([0.0, 0.0002, 0.0123, 0.5].map(share), ["0%", "<0.1%", "1.2%", "50%"]);
    }

    #[test]
    fn axis_labels_drop_trailing_zeros() {
        assert_eq!(axis_rate(0.0), "0 B/s");
        assert_eq!(axis_rate(5_000_000.0), "5 MB/s");
        assert_eq!(axis_rate(2_500_000.0), "2.5 MB/s");
        assert_eq!(axis_rate(100_000.0), "100 KB/s");
    }
}
