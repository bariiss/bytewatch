//! Holds a measurement against an earlier one, as text and as Markdown.

use super::Used;
use crate::json::{self, Value};
use crate::model::Traffic;
use crate::units::PLAIN;
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

/// Smaller differences are normal between two runs of the same command.
const NOISE: u64 = 100_000;
/// The same as a part of the earlier amount.
const NOISE_SHARE: f64 = 0.05;

/// What an earlier run wrote with `--json`.
#[derive(Debug, Default, PartialEq)]
pub struct Before {
    total: Traffic,
    seconds: f64,
    complete: bool,
    /// Rows by the title of their group.
    groups: Vec<(&'static str, Vec<(String, Traffic)>)>,
}

impl Before {
    pub fn read(path: &Path) -> Result<Self, String> {
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::parse(&text).ok_or_else(|| format!("{} was not written by 'run --json'", path.display()))
    }

    fn parse(text: &str) -> Option<Self> {
        let value = json::parse(text)?;
        let traffic = |value: &Value| {
            let count = |name| value.get(name)?.count();
            Some(Traffic { rx: count("download_bytes")?, tx: count("upload_bytes")? })
        };
        let rows = |title| {
            let rows = value.get(title)?.list().iter();
            let rows = rows.map(|row| Some((row.get("name")?.text()?.to_owned(), traffic(row)?)));
            Some((title, rows.collect::<Option<_>>()?))
        };
        Some(Self {
            total: traffic(&value)?,
            seconds: if let Value::Number(seconds) = value.get("seconds")? { *seconds } else { return None },
            complete: value.get("complete")? == &Value::Bool(true),
            groups: ["programs", "networks", "sites"].into_iter().map(rows).collect::<Option<_>>()?,
        })
    }

    fn find(&self, title: &str, name: &str) -> Option<Traffic> {
        let (_, rows) = self.groups.iter().find(|(known, _)| *known == title)?;
        rows.iter().find_map(|(known, traffic)| (known == name).then_some(*traffic))
    }

    /// Places that the command had nothing to do with before, the busiest first.
    fn new_places<'a>(&self, used: &'a Used) -> Vec<(&'a str, Traffic)> {
        let [_, networks, sites] = used.groups();
        // The names of sites are not always known.
        let known = |title| self.groups.iter().any(|(group, rows)| *group == title && !rows.is_empty());
        let (title, rows) = if known("sites") && !sites.1.is_empty() { sites } else { networks };
        let old: HashSet<&str> = self
            .groups
            .iter()
            .filter(|(group, _)| *group == title)
            .flat_map(|(_, rows)| rows.iter().map(|(name, _)| without_country(name)))
            .collect();
        let mut new: Vec<(&str, Traffic)> = Vec::new();
        for (name, traffic) in rows {
            let name = without_country(name);
            match new.iter_mut().find(|(known, _)| *known == name) {
                Some((_, sum)) => *sum += traffic,
                None if old.contains(name) => {}
                None => new.push((name, traffic)),
            }
        }
        new.retain(|(_, traffic)| traffic.sum() >= NOISE);
        new.truncate(5);
        new
    }

    fn note(&self, used: &Used) -> Option<&'static str> {
        (!self.complete || !used.complete)
            .then_some("One of the two measurements did not see all traffic, so they may not be comparable.")
    }

    pub fn report(&self, used: &Used, path: &Path) -> String {
        let mut report = format!("\nCompared with {}\n", path.display());
        let rows = [("Download", self.total.rx, used.total.rx), ("Upload", self.total.tx, used.total.tx)];
        for (name, before, now) in rows {
            let (amount, old) = (PLAIN.bytes(now as f64), PLAIN.bytes(before as f64));
            report.push_str(&format!("  {name:<9} {amount} instead of {old}: {}\n", change(before, now)));
        }
        for (name, traffic) in self.new_places(used) {
            report.push_str(&format!("  New       {name}: {}\n", PLAIN.bytes(traffic.sum() as f64)));
        }
        if let Some(note) = self.note(used) {
            report.push_str(&format!("  {note}\n"));
        }
        report
    }
}

/// "Cloudflare, Inc. (AS13335)" without the country after it, because large networks
/// answer from another place each time.
fn without_country(network: &str) -> &str {
    let end = network.find("), ").map_or(network.len(), |at| at + 1);
    &network[..end]
}

/// In words, how an amount differs from the one before.
fn change(before: u64, now: u64) -> String {
    let difference = now.abs_diff(before);
    if difference < NOISE || (difference as f64) < before as f64 * NOISE_SHARE {
        return "about the same".into();
    }
    let sign = if now > before { '+' } else { '-' };
    let amount = format!("{sign}{}", PLAIN.bytes(difference as f64));
    if before == 0 {
        return amount;
    }
    let times = now as f64 / before as f64;
    if times >= 2.0 {
        format!(
            "{amount}, {} times as much",
            if times < 10.0 { format!("{times:.1}") } else { format!("{times:.0}") }
        )
    } else {
        format!("{amount}, {sign}{}", PLAIN.share(difference as f64 / before as f64))
    }
}

/// A report for places such as a pull request. `exceeded` are sentences about limits.
pub fn markdown(used: &Used, before: Option<&Before>, elapsed: Duration, exceeded: &[String]) -> String {
    const MOST_ROWS: usize = 10;
    let bytes = |amount: u64| PLAIN.bytes(amount as f64);
    let mut out = String::new();
    for sentence in exceeded {
        out.push_str(&format!("**Over the limit:** {sentence}.\n\n"));
    }
    let row = |cells: &[String]| format!("| {} |\n", cells.join(" | "));
    let seconds = elapsed.as_secs_f64();
    let time = |seconds: f64| format!("{seconds:.1} s");
    if let Some(before) = before {
        out.push_str("| | Now | Before | Change |\n| --- | ---: | ---: | --- |\n");
        for (name, then, now) in
            [("Download", before.total.rx, used.total.rx), ("Upload", before.total.tx, used.total.tx)]
        {
            out.push_str(&row(&[name.into(), bytes(now), bytes(then), change(then, now)]));
        }
        out.push_str(&row(&["Time".into(), time(seconds), time(before.seconds), String::new()]));
        let new = before.new_places(used);
        if !new.is_empty() {
            out.push_str("\nNot used before:\n\n");
            out.extend(new.iter().map(|(name, t)| format!("- {}: {}\n", code(name), bytes(t.sum()))));
        }
        out.extend(before.note(used).map(|note| format!("\n{note}\n")));
    } else {
        out.push_str("| | Now |\n| --- | ---: |\n");
        out.push_str(&row(&["Download".into(), bytes(used.total.rx)]));
        out.push_str(&row(&["Upload".into(), bytes(used.total.tx)]));
        out.push_str(&row(&["Time".into(), time(seconds)]));
        if !used.complete {
            out.push_str("\nThe system did not show all traffic.\n");
        }
    }
    for (title, rows) in used.groups() {
        if rows.is_empty() {
            continue;
        }
        let name = format!("{}{}", title[..1].to_uppercase(), &title[1..]);
        out.push_str(&format!("\n<details><summary>{name}</summary>\n\n"));
        let last = if before.is_some() { " Before |" } else { "" };
        let line = if before.is_some() { " ---: |" } else { "" };
        out.push_str(&format!("| | Download | Upload |{last}\n| --- | ---: | ---: |{line}\n"));
        for (name, traffic) in rows.iter().take(MOST_ROWS) {
            let mut cells = vec![code(name), bytes(traffic.rx), bytes(traffic.tx)];
            cells.extend(before.map(|before| {
                before.find(title, name).map_or_else(|| "-".into(), |traffic| bytes(traffic.sum()))
            }));
            out.push_str(&row(&cells));
        }
        out.push_str("\n</details>\n");
    }
    out
}

/// A name as it is. Programs choose their own names, so they could otherwise add
/// links or mention people.
fn code(name: &str) -> String {
    format!("`{}`", name.replace('`', "'").replace('|', "\\|"))
}

#[cfg(test)]
mod tests {
    use super::super::{Options, tests::used};
    use super::*;

    const SECONDS: Duration = Duration::from_secs(4);

    #[test]
    fn changes_are_put_into_words() {
        assert_eq!(change(40_000_000, 210_000_000), "+170 MB, 5.2 times as much");
        assert_eq!(change(40_000_000, 50_000_000), "+10.0 MB, +25%");
        assert_eq!(change(40_000_000, 10_000_000), "-30.0 MB, -75%");
        assert_eq!(change(0, 10_000_000), "+10.0 MB");
        assert_eq!(change(1_000_000, 40_000_000), "+39.0 MB, 40 times as much");
        for (before, now) in [(0, 0), (10, 90_000), (100_000_000, 104_000_000)] {
            assert_eq!(change(before, now), "about the same");
        }
    }

    #[test]
    fn reads_what_a_run_wrote() {
        let earlier = used(&[("npm", [1, 1, 1, 1], "one.example", 4_000_000)]);
        let json = earlier.json("npm", 0, SECONDS, &Options::default());
        let before = Before::parse(&json).unwrap();
        assert_eq!((before.total, before.seconds), (Traffic { rx: 4_000_000, tx: 0 }, 4.0));
        assert_eq!(before.find("sites", "one.example"), Some(before.total));
        for bad in ["", "{}", "[]", &json.replace("4000000", "-1"), &json.replace("\"sites\"", "\"x\"")] {
            assert_eq!(Before::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn tells_what_is_new() {
        let one = ("npm", [1, 1, 1, 1], "one.example", 4_000_000);
        let before = used(&[one]).json("npm", 0, SECONDS, &Options::default());
        let before = Before::parse(&before).unwrap();
        let now = used(&[
            one,
            ("a|`@b", [8, 8, 8, 8], "two.example", 8_000_000),
            ("x", [9, 9, 9, 9], "tiny.example", 9),
        ]);

        let report = before.report(&now, Path::new("old.json"));
        assert!(
            report.starts_with(
                "\nCompared with old.json\n  Download  12.0 MB instead of 4.00 MB: +8.00 MB, 3.0"
            )
        );
        assert!(report.contains("  Upload    0 B instead of 0 B: about the same\n"));
        assert!(
            report.contains("  New       two.example: 8.00 MB\n") && !report.contains("tiny"),
            "{report}"
        );

        let text = markdown(&now, Some(&before), SECONDS, &["the download is too large".into()]);
        assert!(
            text.starts_with(
                "**Over the limit:** the download is too large.\n\n| | Now | Before | Change |\n"
            )
        );
        assert!(text.contains("| Download | 12.0 MB | 4.00 MB | +8.00 MB, 3.0 times as much |\n"), "{text}");
        assert!(text.contains("- `two.example`: 8.00 MB\n"));
        assert!(text.contains("| `a\\|'@b` | 8.00 MB | 0 B | - |\n"));
        assert!(text.contains("| `one.example` | 4.00 MB | 0 B | 4.00 MB |\n"));
    }

    #[test]
    fn networks_may_answer_from_elsewhere() {
        assert_eq!(without_country("Cloudflare, Inc. (AS13335), Canada"), "Cloudflare, Inc. (AS13335)");
        assert_eq!(without_country("Local network"), "Local network");
        let no_names = |network: &str| Before {
            groups: vec![("networks", vec![(network.into(), Traffic::default())])],
            ..Before::default()
        };
        let now = used(&[("x", [1, 1, 1, 1], "one.example", 4_000_000)]);
        assert!(no_names("Cloudflare, Inc. (AS13335), Nowhere").new_places(&now).is_empty());
        assert_eq!(no_names("Other (AS1)").new_places(&now)[0].0, "Cloudflare, Inc. (AS13335)");
    }

    #[test]
    fn a_first_run_has_nothing_to_compare_with() {
        let now = used(&[("npm", [1, 1, 1, 1], "one.example", 4_000_000)]);
        let text = markdown(&now, None, SECONDS, &[]);
        assert!(text.starts_with("| | Now |\n| --- | ---: |\n| Download | 4.00 MB |\n"), "{text}");
        assert!(text.contains("<summary>Sites</summary>") && !text.contains("Before"));
        assert!(Before::default().note(&now).is_some());
    }
}
