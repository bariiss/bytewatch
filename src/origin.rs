//! Who made a program, as far as the system can confirm it.

use crate::collect::program_name;
use crate::model::{AppId, AppTraffic};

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

/// Whether the path leads to the program. Those of containers mean something else out
/// here.
pub fn is_file(id: &AppId, path: &str) -> bool {
    let in_container = cfg!(target_os = "linux") && id.via.iter().any(|name| name.ends_with(" container"));
    !path.is_empty() && !in_container
}

/// Origin of an app, which can consist of several programs. `find` knows that of one.
/// The worst one counts, so nothing can hide behind a good name.
pub fn of_app(id: &AppId, app: &AppTraffic, find: impl Fn(&str) -> Option<Origin>) -> Option<Origin> {
    let mut signers: Vec<String> = Vec::new();
    let (mut doubtful, mut other, mut unknown) = (None, None, app.paths.is_empty());
    for path in &app.paths {
        if let Some(program) = program_name(path).filter(|program| *program != id.name) {
            return Some(Origin::Script(program));
        }
        match is_file(id, path).then(|| find(path)).flatten() {
            Some(Origin::Signed(by)) if signers.contains(&by) => {}
            Some(Origin::Signed(by)) => signers.push(by),
            Some(Origin::Changed) => return Some(Origin::Changed),
            Some(origin) if origin.is_doubtful() => doubtful = Some(origin),
            Some(origin) => other = Some(origin),
            None => unknown = true,
        }
    }
    let signed = (!signers.is_empty()).then(|| Origin::Signed(signers.join(", ")));
    doubtful.or_else(|| other.or(signed).filter(|_| !unknown))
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
        let find = |path: &str| match path.as_bytes()[1] {
            b'g' => Some(Origin::Signed("Good".into())),
            b'o' => Some(Origin::Signed("Other".into())),
            b'u' => Some(Origin::Unsigned),
            b'c' => Some(Origin::Changed),
            _ => None,
        };
        let origin = |paths: &[&str]| {
            let app = AppTraffic { paths: paths.iter().map(|p| (*p).into()).collect(), ..Default::default() };
            of_app(&"app".into(), &app, find)
        };
        assert_eq!(origin(&[]), None);
        assert_eq!(origin(&["/g/app", "/g2/app"]), Some(Origin::Signed("Good".into())));
        assert_eq!(origin(&["/g/app", "/o/app"]), Some(Origin::Signed("Good, Other".into())));
        assert_eq!(origin(&["/g/app", "/x/app"]), None);
        assert_eq!(origin(&["/x/app", "/u/app", "/g/app"]), Some(Origin::Unsigned));
        assert_eq!(origin(&["/u/app", "/c/app"]), Some(Origin::Changed));
        assert_eq!(origin(&["/g/node"]), Some(Origin::Script("node".into())));
    }
}
