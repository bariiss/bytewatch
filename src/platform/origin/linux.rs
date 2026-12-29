//! Linux programs are not signed, but package managers know their files.

use crate::origin::{Origin, Stamp};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn stamp(path: &str) -> Stamp {
    let file = fs::metadata(path).ok()?;
    Some([file.dev().cast_signed(), file.ino().cast_signed(), file.ctime(), file.ctime_nsec()])
}

pub fn of(path: &str) -> Option<Origin> {
    // Also false for programs that were deleted or replaced while they run, and for those
    // in containers and sandboxes, because their paths say so.
    if !path.starts_with('/') || !Path::new(path).is_file() {
        return None;
    }
    // Package managers know the files, not the links to them.
    let path = fs::canonicalize(path).ok()?;
    let path = path.to_str()?;
    if let Some(name) = by_folder(path) {
        return Some(Origin::Package(name.to_owned()));
    }
    // Newer systems keep "/bin" in "/usr/bin", but some lists say "/bin".
    let names = [Some(path), path.strip_prefix("/usr").filter(|rest| rest.starts_with('/'))];
    let names: Vec<_> = names.into_iter().flatten().collect();
    let answers = [dpkg(&names), pacman(&names), apk(&names), rpm(path)];
    let mut known = answers.into_iter().flatten().peekable();
    // Without a package manager that we know, there is nothing to say.
    known.peek()?;
    Some(known.flatten().next().map_or(Origin::Unpackaged, Origin::Package))
}

/// Some systems give each package a folder that only they can write to.
fn by_folder(path: &str) -> Option<&str> {
    if let Some(rest) = path.strip_prefix("/snap/") {
        return rest.split('/').next().filter(|name| !name.is_empty());
    }
    let folder = path.strip_prefix("/nix/store/")?.split('/').next()?;
    folder.split_once('-').map(|(_, name)| name)
}

/// The next functions return `None` when the system does not use that package
/// manager, and `Some(None)` when no package has the file.
type Answer = Option<Option<String>>;

/// One list of files per package, such as "curl.list" or "libc6:amd64.list".
fn dpkg(names: &[&str]) -> Answer {
    let lists =
        files(Path::new("/var/lib/dpkg/info"))?.filter(|path| path.extension() == Some("list".as_ref()));
    let lines: Vec<_> = names.iter().map(|name| format!("\n{name}\n")).collect();
    let list = find(lists, &lines);
    Some(list.and_then(|list| Some(list.file_stem()?.to_str()?.split(':').next()?.to_owned())))
}

/// One folder per package, such as "curl-8.17.0-1".
fn pacman(names: &[&str]) -> Answer {
    let lists = files(Path::new("/var/lib/pacman/local"))?.map(|folder| folder.join("files"));
    let lines: Vec<_> = names.iter().map(|name| format!("\n{}\n", &name[1..])).collect();
    let list = find(lists, &lines);
    Some(list.and_then(|list| {
        let folder = list.parent()?.file_name()?.to_str()?;
        Some(folder.rsplitn(3, '-').nth(2)?.to_owned())
    }))
}

fn files(folder: &Path) -> Option<impl Iterator<Item = PathBuf>> {
    let mut entries = fs::read_dir(folder).ok()?.flatten().map(|entry| entry.path()).peekable();
    entries.peek()?;
    Some(entries)
}

/// The first file with one of these lines. The first and last line of a file do not
/// count, and never name a program here.
fn find(mut files: impl Iterator<Item = PathBuf>, lines: &[String]) -> Option<PathBuf> {
    files.find(|path| {
        let text = fs::read(path).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        lines.iter().any(|line| text.contains(line.as_str()))
    })
}

fn apk(names: &[&str]) -> Answer {
    let list = ["/usr/lib/apk/db/installed", "/lib/apk/db/installed"];
    let list = list.iter().find_map(|path| fs::read_to_string(path).ok())?;
    Some(in_apk_list(&list, names))
}

/// A list with a letter in front of each line: "P" is a package, "F" a folder in it
/// and "R" a file in that.
fn in_apk_list(list: &str, names: &[&str]) -> Option<String> {
    let (mut package, mut folder) = ("", "");
    for line in list.lines() {
        match line.split_at_checked(2) {
            Some(("P:", name)) => package = name,
            Some(("F:", name)) => folder = name,
            Some(("R:", file)) => {
                let is_this = |name: &&str| {
                    name[1..].rsplit_once('/').is_some_and(|(place, name)| place == folder && name == file)
                };
                if names.iter().any(is_this) {
                    return Some(package.to_owned());
                }
            }
            _ => {}
        }
    }
    None
}

/// The database of RPM has no simple format, so its own tool has to read it.
fn rpm(path: &str) -> Answer {
    let mut places = ["/usr/lib/sysimage/rpm", "/var/lib/rpm"].iter();
    if !places.any(|place| files(Path::new(place)).is_some()) {
        return None;
    }
    let mut tool = Command::new("/usr/bin/rpm");
    tool.args(["-qf", "--queryformat", "%{NAME}\n", "--", path]);
    let output = tool.env_clear().env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null()).output();
    let output = output.ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    if output.status.success() {
        return Some(text.lines().next().map(str::to_owned));
    }
    text.contains("not owned by any package").then_some(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_folders_name_their_package() {
        assert_eq!(by_folder("/snap/firefox/123/usr/lib/firefox/firefox"), Some("firefox"));
        assert_eq!(by_folder("/nix/store/abc123-curl-8.17.0-bin/bin/curl"), Some("curl-8.17.0-bin"));
        assert_eq!(by_folder("/usr/bin/curl"), None);
    }

    #[test]
    fn reads_the_list_of_alpine() {
        let list = "P:musl\nF:lib\nR:ld-musl.so\n\nP:busybox\nF:bin\nR:busybox\nF:etc\nR:curl\n";
        assert_eq!(in_apk_list(list, &["/bin/busybox"]).as_deref(), Some("busybox"));
        assert_eq!(in_apk_list(list, &["/usr/bin/curl", "/bin/curl"]), None);
    }
}
