//! Asks the system who made a program. Nothing here uses the network, and only the
//! system's own tools and lists are asked.

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;

use crate::origin::{Origin, Stamp};

/// Changes when another file takes the place of a program, even if that has the same date.
pub fn stamp(path: &str) -> Stamp {
    os::stamp(path)
}

/// `None` when that is not known. Reads the whole program, which can take a moment.
pub fn of(path: &str) -> Option<Origin> {
    os::of(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::{env, fs, process};

    /// A program of the system.
    const KNOWN: &str = cfg_select! {
        target_os = "macos" => "/usr/bin/curl",
        windows => r"C:\Windows\System32\curl.exe",
        _ => "/bin/ls",
    };

    fn copy(name: &str, change: impl FnOnce(&mut Vec<u8>)) -> PathBuf {
        let path = env::temp_dir().join(format!("bytewatch-origin-{}-{name}", process::id()));
        let mut program = fs::read(KNOWN).unwrap();
        change(&mut program);
        fs::write(&path, program).unwrap();
        path
    }

    fn of_copy(name: &str, change: impl FnOnce(&mut Vec<u8>)) -> Option<Origin> {
        let path = copy(name, change);
        let origin = of(path.to_str().unwrap());
        fs::remove_file(path).unwrap();
        origin
    }

    #[test]
    fn programs_of_the_system_are_known() {
        let origin = of(KNOWN);
        println!("{KNOWN}: {origin:?}");
        match origin {
            Some(Origin::Signed(by)) => assert!(by == "Apple" || by.starts_with("Microsoft"), "{by}"),
            Some(Origin::Package(name)) => assert!(name.contains("coreutils") || name == "busybox", "{name}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn what_nobody_vouches_for_is_doubtful() {
        // Tests are built on this computer.
        let this = env::current_exe().unwrap();
        let origin = of(this.to_str().unwrap()).expect("an origin");
        assert!(matches!(origin, Origin::Unsigned | Origin::Unpackaged), "{origin:?}");
    }

    #[test]
    fn a_changed_program_is_noticed() {
        let same = of_copy("same", |_| {});
        let changed = of_copy("changed", |program| {
            let middle = program.len() / 3;
            program[middle] ^= 1;
        });
        println!("same: {same:?}, changed: {changed:?}");
        if cfg!(target_os = "macos") {
            assert_eq!((same, changed), (Some(Origin::Signed("Apple".into())), Some(Origin::Changed)));
        } else {
            assert!(changed.is_none_or(|origin| origin.is_doubtful()));
        }
    }

    #[test]
    fn missing_files_have_no_origin() {
        for path in ["", "curl", "/nowhere/curl", r"C:\nowhere\curl.exe", "/bin/ls (deleted)"] {
            assert_eq!(of(path), None, "{path}");
        }
    }
}
