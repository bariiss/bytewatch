//! Opening at login on systems where a file in a folder is enough for that.

use std::fs;
use std::io;
use std::path::Path;

/// Creates or removes the file, or leaves it alone. Returns whether it exists.
/// `content` gets the path of this program.
pub fn switch(file: &Path, on: Option<bool>, content: fn(&str) -> String) -> bool {
    let changed = match on {
        None => Ok(()),
        Some(false) => fs::remove_file(file),
        Some(true) => create(file, content),
    };
    if let Err(error) = changed {
        eprintln!("bytewatch: cannot change {}: {error}", file.display());
    }
    file.exists()
}

fn create(file: &Path, content: fn(&str) -> String) -> io::Result<()> {
    let program = std::env::current_exe()?;
    let program = program.to_str().ok_or(io::ErrorKind::InvalidFilename)?;
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(file, content(&without_version(program)))
}

/// Homebrew keeps each version in a folder of its own and deletes old ones, but
/// has a link that always leads to the current version.
fn without_version(program: &str) -> String {
    let link = program.split_once("/Cellar/").and_then(|(prefix, rest)| {
        let mut parts = rest.splitn(3, '/');
        let (name, _version, inside) = (parts.next()?, parts.next()?, parts.next()?);
        Some(format!("{prefix}/opt/{name}/{inside}"))
    });
    link.unwrap_or_else(|| program.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homebrew_updates_do_not_break_the_path() {
        assert_eq!(
            without_version("/opt/homebrew/Cellar/bytewatch/0.3.0/Bytewatch.app/Contents/MacOS/bytewatch"),
            "/opt/homebrew/opt/bytewatch/Bytewatch.app/Contents/MacOS/bytewatch"
        );
        assert_eq!(without_version("/Applications/Bytewatch.app/x"), "/Applications/Bytewatch.app/x");
    }

    #[test]
    fn the_file_is_created_and_removed() {
        let folder = std::env::temp_dir().join(format!("bytewatch-login-{}", std::process::id()));
        let file = folder.join("inner/file");
        assert!(!switch(&file, None, str::to_owned));
        assert!(switch(&file, Some(true), |program| format!("start {program}")));
        assert!(fs::read_to_string(&file).unwrap().starts_with("start /"));
        assert!(!switch(&file, Some(false), str::to_owned));
        fs::remove_dir_all(folder).unwrap();
    }
}
