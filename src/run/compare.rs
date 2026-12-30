//! Holds a measurement against an earlier one, as text and as Markdown.

use super::{Check, Used};
use crate::collect;
use crate::json::{self, Value};
use crate::model::Traffic;
use crate::units::PLAIN;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

/// Smaller differences are normal between two runs of the same command.
const NOISE: u64 = 100_000;
/// The same as a part of the earlier amount.
const NOISE_SHARE: f64 = 0.05;

/// What an earlier run wrote with `--json`.
#[derive(Debug, Default, PartialEq)]
pub struct Before {
    pub(super) total: Traffic,
    seconds: f64,
    pub(super) complete: bool,
    /// Rows by the title of their group.
    groups: Vec<(&'static str, Vec<(String, Traffic)>)>,
}

pub(super) struct Destination {
    kind: &'static str,
    name: String,
    traffic: Traffic,
}

impl Destination {
    pub(super) fn json(&self) -> String {
        let (kind, name) = (self.kind, json::quoted(&self.name));
        let Traffic { rx, tx } = self.traffic;
        format!(r#"{{"kind": "{kind}", "name": {name}, "download_bytes": {rx}, "upload_bytes": {tx}}}"#)
    }
}

/// Compare providers by autonomous system number. Omit countries, unknown
/// networks and IP addresses, which aren't stable provider identities.
fn identity(title: &str, name: &str) -> Option<(&'static str, String)> {
    match title {
        "sites" => Some(("site", collect::clean_name(name)?)),
        "networks" => {
            let (_, suffix) = without_country(name).rsplit_once(" (AS")?;
            let number: u32 = suffix.strip_suffix(')')?.parse().ok()?;
            Some(("network", format!("AS{number}")))
        }
        _ => None,
    }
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
            let Value::List(rows) = value.get(title)? else { return None };
            let rows = rows.iter().map(|row| Some((row.get("name")?.text()?.to_owned(), traffic(row)?)));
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

    /// The opt-in comparison includes small transfers. Sites and providers are
    /// two views of the same bytes, so they must never be added together.
    pub(super) fn destinations(&self, used: &Used) -> Vec<Destination> {
        let old: HashSet<_> = self
            .groups
            .iter()
            .flat_map(|(title, rows)| rows.iter().filter_map(|(name, _)| identity(title, name)))
            .collect();
        let mut new = HashMap::<_, Traffic>::new();
        for (title, rows) in used.groups() {
            for (name, traffic) in rows {
                if let Some(key) = identity(title, name)
                    && !old.contains(&key)
                    && !traffic.is_zero()
                {
                    *new.entry(key).or_default() += traffic;
                }
            }
        }
        let mut new: Vec<_> =
            new.into_iter().map(|((kind, name), traffic)| Destination { kind, name, traffic }).collect();
        new.sort_by(|a, b| {
            b.traffic.sum().cmp(&a.traffic.sum()).then_with(|| (a.kind, &a.name).cmp(&(b.kind, &b.name)))
        });
        new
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

    pub(super) fn report(&self, used: &Used, path: &Path, check: &Check<'_>) -> String {
        let mut report = format!("\nCompared with {}\n", path.display());
        let rows = [("Download", self.total.rx, used.total.rx), ("Upload", self.total.tx, used.total.tx)];
        for (name, before, now) in rows {
            let (amount, old) = (PLAIN.bytes(now as f64), PLAIN.bytes(before as f64));
            report.push_str(&format!("  {name:<9} {amount} instead of {old}: {}\n", change(before, now)));
        }
        if check.options.new_destinations {
            report.push_str(&destination_report(check, false));
        } else {
            for (name, traffic) in self.new_places(used) {
                report.push_str(&format!("  New       {name}: {}\n", PLAIN.bytes(traffic.sum() as f64)));
            }
        }
        if let Some(note) = self.note(used) {
            report.push_str(&format!("  {note}\n"));
        }
        report
    }
}

fn destination_report(check: &Check<'_>, markdown: bool) -> String {
    const MOST: usize = 20;
    let Some(rows) = &check.destinations else {
        return "\nSkipped new destinations because one measurement was incomplete.\n".into();
    };
    if rows.is_empty() {
        return "\nNo new sites or networks observed.\n".into();
    }
    let mut out = String::from("\nNew destinations observed (site names may be missing, totals overlap)\n\n");
    for row in rows.iter().take(MOST) {
        let name = if markdown { code(&row.name) } else { row.name.clone() };
        let amount = PLAIN.bytes(row.traffic.sum() as f64);
        out.push_str(&format!("- {} {name}: {amount}\n", row.kind));
    }
    if rows.len() > MOST {
        out.push_str(&format!("\n{} more. Use --json for all destinations.\n", rows.len() - MOST));
    }
    out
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

/// A report for places such as a pull request.
pub(super) fn markdown(used: &Used, check: &Check<'_>, elapsed: Duration) -> String {
    const MOST_ROWS: usize = 10;
    let bytes = |amount: u64| PLAIN.bytes(amount as f64);
    let mut out = String::new();
    let before = check.before;
    for (_, sentence) in &check.exceeded {
        out.push_str(&format!("**Over the limit:** {sentence}.\n\n"));
    }
    if check.unchecked {
        out.push_str("**Incomplete measurement.** Some limits could not be checked.\n\n");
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
        if check.options.new_destinations {
            out.push_str(&destination_report(check, true));
        } else {
            let new = before.new_places(used);
            if !new.is_empty() {
                out.push_str("\nNot used before:\n\n");
                out.extend(new.iter().map(|(name, t)| format!("- {}: {}\n", code(name), bytes(t.sum()))));
            }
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

    fn baseline(used: &Used) -> String {
        used.json("npm", 0, SECONDS, &Options::default().check(used, None))
    }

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
        let json = baseline(&earlier);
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
        let before = baseline(&used(&[one]));
        let before = Before::parse(&before).unwrap();
        let now = used(&[
            one,
            ("a|`@b", [8, 8, 8, 8], "two.example", 8_000_000),
            ("x", [9, 9, 9, 9], "tiny.example", 9),
        ]);

        let options = Options::default();
        let mut check = options.check(&now, Some(&before));
        let report = before.report(&now, Path::new("old.json"), &check);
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

        check.exceeded.push(("download", "the download is too large".into()));
        let text = markdown(&now, &check, SECONDS);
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
        let text = markdown(&now, &Options::default().check(&now, None), SECONDS);
        assert!(text.starts_with("| | Now |\n| --- | ---: |\n| Download | 4.00 MB |\n"), "{text}");
        assert!(text.contains("<summary>Sites</summary>") && !text.contains("Before"));
        assert!(Before::default().note(&now).is_some());
    }

    #[test]
    fn percentage_limits_compare_bytes_even_below_the_noise_floor() {
        let mut before = Before { total: Traffic { rx: 100, tx: 0 }, complete: true, ..Before::default() };
        let mut now = Used { total: Traffic { rx: 110, tx: 0 }, complete: true, ..Used::default() };
        let options = Options {
            max_download_increase: Some(10),
            max_upload_increase: Some(100),
            max_upload: Some(0),
            ..Options::default()
        };
        assert_eq!(options.check(&now, Some(&before)).verdict(), 0);
        now.total = Traffic { rx: 111, tx: 1 };
        let check = options.check(&now, Some(&before));
        assert_eq!(check.verdict(), 3);
        let json = now.json("npm", 0, SECONDS, &check);
        assert!(json.contains(r#""exceeded": ["download_increase", "upload", "upload_increase"]"#));
        assert!(json.contains(r#""max_download_increase_percent": 10"#));
        assert!(json.contains(r#""baseline_upload_bytes": 0"#));
        assert!(markdown(&now, &check, SECONDS).contains("100 bytes plus 10%"));
        assert!(Before::parse(&json).is_some());
        before.complete = false;
        assert_eq!(options.check(&now, Some(&before)).verdict(), 3); // Absolute upload cap still applies.
        now.total.tx = 0;
        let check = options.check(&now, Some(&before));
        assert_eq!(check.verdict(), 4);
        assert!(check.exceeded.is_empty());
        assert!(now.json("npm", 0, SECONDS, &check).contains(r#""limits_checked": false"#));
        before.complete = true;
        now.complete = false;
        assert_eq!(options.check(&now, Some(&before)).verdict(), 3);
        before.total.rx = u64::MAX;
        now.total.rx = u64::MAX;
        assert_eq!(options.check(&now, Some(&before)).verdict(), 4);
        now.complete = true;
        assert_eq!(options.check(&now, Some(&before)).verdict(), 0);
    }

    #[test]
    fn detailed_destinations_are_opt_in_and_do_not_infer_names_from_addresses() {
        let one = ("npm", [1, 1, 1, 1], "one.example", 10);
        let mut before = Before::parse(&baseline(&used(&[one]))).unwrap();
        let mut now = used(&[one, ("npm", [8, 8, 8, 8], "new.example", 3)]);
        now.networks.insert("Google (AS15169), Somewhere".into(), Traffic { rx: 2, tx: 1 });
        now.networks.insert("203.0.113.1".into(), Traffic { rx: 9, tx: 0 });
        assert!(!baseline(&now).contains("new_destinations"));
        let options = Options { new_destinations: true, ..Options::default() };
        let check = options.check(&now, Some(&before));
        let json = json::parse(&now.json("npm", 0, SECONDS, &check)).unwrap();
        let rows = json.get("new_destinations").unwrap().list();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get("name").unwrap().text(), Some("AS15169"));
        assert_eq!(rows[0].get("download_bytes").unwrap().count(), Some(5));
        assert_eq!(rows[1].get("name").unwrap().text(), Some("new.example"));
        assert_eq!(identity("sites", "203.0.113.1"), None);
        assert_eq!(identity("networks", "2001:db8::1"), None);
        assert!(markdown(&now, &check, SECONDS).contains("- site `new.example`: 3 B"));
        assert!(before.report(&now, Path::new("a"), &check).contains("- network AS15169: 6 B"));
        assert_eq!(check.verdict(), 0);
        before.complete = false;
        let check = options.check(&now, Some(&before));
        assert!(now.json("npm", 0, SECONDS, &check).contains(r#""new_destinations": null"#));
        assert!(markdown(&now, &check, SECONDS).contains("Skipped new destinations"));
        assert_eq!(check.verdict(), 0);
    }
}
