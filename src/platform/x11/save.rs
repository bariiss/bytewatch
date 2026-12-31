//! Ask the desktop for a filename. Never pass a report to a helper.

use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::process::Command;

pub(super) fn history_path(filename: &str) -> io::Result<Option<PathBuf>> {
    let output = match Command::new("/usr/bin/zenity")
        .args(["--file-selection", "--save", "--filename", filename])
        .output()
    {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Command::new("/usr/bin/kdialog").args(["--getsavefilename", filename]).output()?
        }
        result => result?,
    };
    match output.status.code() {
        Some(0) => selected(output.stdout).map(Some),
        // Both dialogs use status 1 for Cancel. GTK can print unrelated
        // warnings even on successful launches.
        Some(1) if output.stdout.is_empty() => Ok(None),
        _ => Err(io::Error::other("save dialog failed")),
    }
}

fn selected(mut path: Vec<u8>) -> io::Result<PathBuf> {
    if path.last() == Some(&b'\n') {
        path.pop();
    }
    if !path.starts_with(b"/") || path.iter().any(|byte| byte.is_ascii_control()) {
        return Err(io::Error::other("invalid save path"));
    }
    Ok(OsString::from_vec(path).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_spaces_and_rejects_ambiguous_destinations() {
        assert_eq!(selected(b"/home/a b/ c \n".to_vec()).unwrap(), PathBuf::from("/home/a b/ c "));
        for path in ["", "relative.csv", "/a\n/b\n", "/a\0b"] {
            assert!(selected(path.as_bytes().to_vec()).is_err());
        }
    }
}
