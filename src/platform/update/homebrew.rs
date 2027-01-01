//! Only upgrade the formula that owns the running binary. GitHub's release
//! data is a version hint, never an executable, URL or shell command.
use super::{Command, Stdio, Version};
use crate::json::{self, Value};
use std::path::Path;

const TAP: &str = "bariiss/bytewatch";
const FORMULA: &str = "bariiss/bytewatch/bytewatch";
const APP: &str = "Bytewatch.app/Contents/MacOS/bytewatch";
const BIN: &str = "bin/bytewatch";

#[cfg(unix)]
fn normal_user() -> bool {
    unsafe extern "C" {
        safe fn geteuid() -> u32;
        safe fn getuid() -> u32;
    }
    geteuid() != 0 && geteuid() == getuid()
}

#[cfg(not(unix))]
fn normal_user() -> bool {
    false
}

pub(super) fn brew_for(exe: &Path) -> Option<&'static str> {
    [
        ("/opt/homebrew", "/opt/homebrew/bin/brew"),
        ("/usr/local", "/usr/local/bin/brew"),
        ("/home/linuxbrew/.linuxbrew", "/home/linuxbrew/.linuxbrew/bin/brew"),
    ]
    .into_iter()
    .find_map(|(prefix, brew)| {
        let relative = exe.strip_prefix(Path::new(prefix).join("Cellar/bytewatch")).ok()?;
        let (version, path) = relative.to_str()?.split_once('/')?;
        let parsed = Version::read(version)?;
        (version == parsed.to_string() && matches!(path, APP | BIN)).then_some(brew)
    })
}

fn receipt_matches(data: &str, version: Version) -> bool {
    let Some(receipt) = json::parse(data) else { return false };
    let Some(source) = receipt.get("source") else { return false };
    source.get("tap").and_then(Value::text) == Some(TAP)
        && source.get("versions").and_then(|v| v.get("stable")).and_then(Value::text).and_then(Version::read)
            == Some(version)
}

fn keg_is_official(root: &Path, version: Version) -> bool {
    let path = root.join("Cellar/bytewatch").join(version.to_string());
    let bin = path.join(if cfg!(target_os = "macos") { APP } else { BIN });
    bin.is_file()
        && std::fs::read_to_string(path.join("INSTALL_RECEIPT.json"))
            .is_ok_and(|data| receipt_matches(&data, version))
}

fn installation() -> Option<(&'static str, &'static Path)> {
    if !normal_user() {
        return None;
    }
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let brew = brew_for(&exe)?;
    let root = Path::new(brew).parent()?.parent()?;
    let version = Version::current();
    let bin = if cfg!(target_os = "macos") { APP } else { BIN };
    (exe == root.join("Cellar/bytewatch").join(version.to_string()).join(bin)
        && Path::new(brew).is_file()
        && keg_is_official(root, version))
    .then_some((brew, root))
}

pub(super) fn installer() -> Option<fn(Version) -> bool> {
    installation()?;
    Some(install)
}

/// Old kegs can remain installed after a successful upgrade. Check the
/// active link and receipt instead of searching a list of all old versions.
fn active(root: &Path) -> Option<Version> {
    let keg = root.join("opt/bytewatch").canonicalize().ok()?;
    let version = Version::read(keg.file_name()?.to_str()?)?;
    (keg == root.join("Cellar/bytewatch").join(version.to_string()) && keg_is_official(root, version))
        .then_some(version)
}

fn matches_target(answer: &str, target: Version) -> Option<()> {
    let info = json::parse(answer)?;
    let [formula] = info.get("formulae")?.list() else { return None };
    if formula.get("full_name")?.text()? != FORMULA
        || formula.get("tap")?.text()? != TAP
        || !matches!(formula.get("pinned")?, Value::Bool(false))
        || formula.get("versions")?.get("stable")?.text()? != target.to_string()
    {
        return None;
    }
    let stable = formula.get("urls")?.get("stable")?;
    let checksum = stable.get("checksum")?.text()?;
    let arch = std::env::consts::ARCH;
    let os = if cfg!(target_os = "macos") { "apple-darwin" } else { "unknown-linux-gnu" };
    let expected = format!(
        "https://github.com/bariiss/bytewatch/releases/download/v{target}/bytewatch-{arch}-{os}.tar.gz"
    );
    (stable.get("url")?.text()? == expected
        && checksum.len() == 64
        && checksum.bytes().all(|b| b.is_ascii_hexdigit()))
    .then_some(())
}

fn upgrade(
    target: Version,
    mut linked: impl FnMut() -> Option<Version>,
    mut run: impl FnMut(&[&str]) -> Option<String>,
) -> Option<()> {
    let running = Version::current();
    if target <= running {
        return None;
    }
    let old = linked()?;
    if old >= target {
        return Some(());
    }
    if old != running {
        return None;
    }
    run(&["update"])?;
    let metadata = run(&["info", "--json=v2", "--formula", FORMULA])?;
    matches_target(&metadata, target)?;
    if linked()? != running {
        return None;
    }
    run(&["upgrade", "--formula", FORMULA])?;
    (linked()? == target).then_some(())
}

fn install(target: Version) -> bool {
    let Some((brew, root)) = installation() else { return false };
    upgrade(
        target,
        || active(root),
        |args| {
            let mut cmd = Command::new(brew);
            cmd.args(args)
                .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
                .env("HOMEBREW_NO_AUTO_UPDATE", "1")
                .env("HOMEBREW_NO_INSTALLED_DEPENDENTS_CHECK", "1")
                .env("HOMEBREW_NO_ANALYTICS", "1")
                .env("GIT_TERMINAL_PROMPT", "0")
                .env("NONINTERACTIVE", "1")
                .stdin(Stdio::null())
                .stderr(Stdio::null());
            if args.first() == Some(&"info") {
                let out = cmd.output().ok()?;
                if !out.status.success() {
                    return None;
                }
                String::from_utf8(out.stdout).ok()
            } else {
                cmd.stdout(Stdio::null()).status().ok()?.success().then(String::new)
            }
        },
    )
    .is_some()
}
#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Version {
        Version::read("991.2.3").expect("fixture")
    }
    fn metadata() -> String {
        let arch = std::env::consts::ARCH;
        let os = if cfg!(target_os = "macos") { "apple-darwin" } else { "unknown-linux-gnu" };
        r#"{"formulae":[{"full_name":"bariiss/bytewatch/bytewatch","tap":"bariiss/bytewatch","pinned":false,"versions":{"stable":"991.2.3"},"urls":{"stable":{"url":"https://github.com/bariiss/bytewatch/releases/download/v991.2.3/bytewatch-ARCH-OS.tar.gz","checksum":"HASH"}}}]}"#
            .replace("ARCH",arch).replace("OS",os).replace("HASH",&"1".repeat(64))
    }

    #[test]
    fn validates_receipt_tap_and_keg_version() {
        let receipt = r#"{"source":{"tap":"bariiss/bytewatch","versions":{"stable":"991.2.3"}}}"#;
        assert!(receipt_matches(receipt, target()));
        assert!(!receipt_matches(&receipt.replace("bariiss", "other"), target()));
        assert!(!receipt_matches(receipt, Version::current()));
        for path in [
            "/opt/homebrew/Cellar/bytewatch/0.1.0/dist/Bytewatch.app/Contents/MacOS/bytewatch",
            "/opt/homebrew/Cellar/bytewatch/HEAD/bin/bytewatch",
            "/opt/homebrew/Cellar/bytewatch/0.1.0/bin/other",
        ] {
            assert!(brew_for(Path::new(path)).is_none());
        }
    }

    #[test]
    fn rejects_pins_lagging_taps_and_unexpected_downloads_before_upgrade() {
        let valid = metadata();
        for invalid in [
            String::new(),
            valid.replace("false", "true"),
            valid.replace("991.2.3", "991.2.2"),
            valid.replace("bariiss/bytewatch", "other/bytewatch"),
            valid.replace("github.com", "example.org"),
            valid.replace(&"1".repeat(64), "invalid"),
            valid.replace(".tar.gz", ".zip"),
        ] {
            let outcome = upgrade(
                target(),
                || Some(Version::current()),
                |args| {
                    assert_ne!(args.first(), Some(&"upgrade"));
                    Some(invalid.clone())
                },
            );
            assert_eq!(outcome, None);
        }
    }

    #[test]
    fn only_verified_active_keg_completes_the_update() {
        for after in [None, Some(Version::current()), Some(target())] {
            let mut linked = [Some(Version::current()), Some(Version::current()), after].into_iter();
            let mut calls = Vec::new();
            let result = upgrade(
                target(),
                || linked.next().flatten(),
                |args| {
                    calls.push(args.join(" "));
                    Some(metadata())
                },
            );
            assert_eq!(result.is_some(), after == Some(target()));
            assert_eq!(
                calls,
                [
                    "update",
                    "info --json=v2 --formula bariiss/bytewatch/bytewatch",
                    "upgrade --formula bariiss/bytewatch/bytewatch"
                ]
            );
        }
        assert!(upgrade(target(), || Some(target()), |_| panic!("already installed")).is_some());
        assert!(upgrade(Version::current(), || Some(target()), |_| panic!("no downgrade")).is_none());
        assert!(upgrade(target(), || None, |_| panic!("no active formula")).is_none());
        assert!(upgrade(target(), || Some(Version::current()), |_| None).is_none());
    }
}
