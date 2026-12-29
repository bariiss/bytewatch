//! Who made a program, as far as the system can confirm it.

use crate::collect::program_name;
use crate::lookup::Lookup;
use crate::model::{AppId, AppTraffic};
use std::collections::HashMap;

/// What stands behind a program. Unknown is `None`, not one of these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Signed by this company or person, and unchanged since.
    Signed(String),
    /// Installed by the package manager of the system, as part of this package.
    Package(String),
    /// No signature that anybody vouches for.
    Unsigned,
    /// No package contains it. Programs are not signed on Linux.
    Unpackaged,
    /// Not what was signed.
    Changed,
    /// A script that this program runs. The signature of the program says nothing
    /// about the script.
    Script(String),
}

impl Origin {
    /// Whether a list should point it out.
    pub fn is_doubtful(&self) -> bool {
        matches!(self, Self::Unsigned | Self::Unpackaged | Self::Changed)
    }
}

/// Tells two files at the same path apart. `None` if there is none.
pub type Stamp = Option<[i64; 4]>;

/// Where to find out about programs.
#[derive(Clone, Copy)]
pub struct Source {
    pub stamp: fn(&str) -> Stamp,
    /// Can take a moment.
    pub origin: fn(&str) -> Option<Origin>,
}

/// Remembers who made the programs, by path.
pub struct Origins {
    source: Source,
    /// Asks for one after the other, because each one reads a whole file.
    lookup: Lookup<(String, Stamp), Origin>,
    stamps: HashMap<String, Stamp>,
    known: HashMap<String, Origin>,
}

impl Origins {
    pub fn new(source: Source) -> Self {
        let lookup = Lookup::start(1, move |(path, _): &(String, Stamp)| (source.origin)(path));
        Self { source, lookup, stamps: HashMap::new(), known: HashMap::new() }
    }

    /// Asks for new programs, and again for those that were replaced.
    pub fn update<'a>(&mut self, paths: impl Iterator<Item = &'a String>) {
        for path in paths {
            let stamp = (self.source.stamp)(path);
            if self.stamps.get(path) != Some(&stamp) {
                self.known.remove(path);
                self.stamps.insert(path.clone(), stamp);
                self.lookup.ask(&(path.clone(), stamp));
            }
        }
        for ((path, stamp), origin) in self.lookup.found() {
            if self.stamps.get(&path) == Some(&stamp) {
                self.known.insert(path, origin);
            }
        }
    }

    /// Those that are not known are missing.
    pub fn known(&self) -> &HashMap<String, Origin> {
        &self.known
    }
}

/// Origin of an app, which can consist of several programs. The worst one counts, so
/// nothing can hide behind a good name.
pub fn of_app(id: &AppId, app: &AppTraffic, known: &HashMap<String, Origin>) -> Option<Origin> {
    let mut signers: Vec<String> = Vec::new();
    let (mut doubtful, mut script, mut package, mut unknown) = (None, None, None, app.paths.is_empty());
    for path in &app.paths {
        let origin = known.get(path);
        match origin {
            Some(Origin::Changed) => return Some(Origin::Changed),
            Some(origin) if origin.is_doubtful() => doubtful = Some(origin.clone()),
            Some(Origin::Signed(by)) if !signers.contains(by) => signers.push(by.clone()),
            Some(Origin::Package(_)) => package = origin.cloned(),
            Some(_) => {}
            None => unknown = true,
        }
        if let Some(program) = program_name(path).filter(|program| *program != id.name) {
            script = Some(Origin::Script(program));
        }
    }
    let signed = (!signers.is_empty()).then(|| Origin::Signed(signers.join(", ")));
    doubtful.or(script).or_else(|| package.or(signed).filter(|_| !unknown))
}

/// The company or person in the name of a certificate, such as
/// "Developer ID Application: Google LLC (EQHXZ8M8AV)".
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn signer(certificate: &str) -> Option<String> {
    const LONGEST: usize = 80;
    if certificate.starts_with("Apple Mac OS Application") || certificate.starts_with("TestFlight") {
        return Some("Apple (App Store)".to_owned());
    }
    let name = match certificate.split_once(": ") {
        Some((kind, name)) if kind.contains("Develop") || kind.contains("Distribution") => name,
        _ => certificate,
    };
    let team = name.strip_suffix(')').and_then(|name| name.rsplit_once(" ("));
    let is_team = |team: &str| team.len() == 10 && team.bytes().all(|b| b.is_ascii_alphanumeric());
    let name = team.filter(|(_, team)| is_team(team)).map_or(name, |(name, _)| name);
    // Whoever is signed chose the name, so it must not hide or reorder anything.
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}')
    };
    let name: String = name.chars().filter(|c| !hidden(*c)).take(LONGEST).collect();
    (!name.trim().is_empty()).then(|| name.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::time::Duration;

    #[test]
    fn signers_are_named_without_formalities() {
        for (certificate, name) in [
            ("Developer ID Application: Google LLC (EQHXZ8M8AV)", "Google LLC"),
            ("Apple Development: Jane Doe (ABCDE12345)", "Jane Doe"),
            ("Apple Mac OS Application Signing", "Apple (App Store)"),
            ("Microsoft Windows", "Microsoft Windows"),
            ("Example: Tools (Europe)", "Example: Tools (Europe)"),
            ("\u{202e}evil\n", "evil"),
        ] {
            assert_eq!(signer(certificate).as_deref(), Some(name));
        }
        assert_eq!(signer(" \n"), None);
    }

    #[test]
    fn the_worst_program_of_an_app_counts() {
        let origin = |paths: &[&str]| {
            let app = AppTraffic { paths: paths.iter().map(|p| (*p).into()).collect(), ..Default::default() };
            let of = |path: &&str| match path.as_bytes()[1] {
                b'g' => Some(Origin::Signed("Good".into())),
                b'o' => Some(Origin::Signed("Other".into())),
                b'u' => Some(Origin::Unsigned),
                b'c' => Some(Origin::Changed),
                _ => None,
            };
            let known = paths.iter().filter_map(|path| Some(((*path).to_owned(), of(path)?))).collect();
            of_app(&"app".into(), &app, &known)
        };
        assert_eq!(origin(&[]), None);
        assert_eq!(origin(&["/g/app", "/g2/app"]), Some(Origin::Signed("Good".into())));
        assert_eq!(origin(&["/g/app", "/o/app"]), Some(Origin::Signed("Good, Other".into())));
        assert_eq!(origin(&["/g/app", "/x/app"]), None);
        assert_eq!(origin(&["/x/app", "/u/app", "/g/app"]), Some(Origin::Unsigned));
        assert_eq!(origin(&["/u/app", "/c/app"]), Some(Origin::Changed));
        assert_eq!(origin(&["/g/node"]), Some(Origin::Script("node".into())));
        // A script does not hide that nobody vouches for what runs it.
        assert_eq!(origin(&["/u/node"]), Some(Origin::Unsigned));
        assert_eq!(origin(&["/g/node", "/c/app"]), Some(Origin::Changed));
    }

    #[test]
    fn a_replaced_program_is_looked_at_again() {
        static VERSION: AtomicI64 = AtomicI64::new(1);
        let source = Source {
            stamp: |_| Some([VERSION.load(Ordering::Relaxed); 4]),
            origin: |_| (VERSION.load(Ordering::Relaxed) == 1).then_some(Origin::Unsigned),
        };
        let mut origins = Origins::new(source);
        let paths = ["/bin/app".to_owned()];
        for _ in 0..1000 {
            origins.update(paths.iter());
            if !origins.known().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(origins.known().get(&paths[0]), Some(&Origin::Unsigned));
        VERSION.store(2, Ordering::Relaxed);
        origins.update(paths.iter());
        assert!(origins.known().is_empty());
    }
}
