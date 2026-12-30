//! Asks GitHub for the newest version, with the download program of the system.

use crate::newest::Version;
use std::io::{self, Read};
use std::process::{Command, Stdio};

const ADDRESS: &str = "https://api.github.com/repos/bariiss/bytewatch/releases/latest";
/// More than what GitHub answers.
const LONGEST_ANSWER: u64 = 1 << 20;

/// Can take many seconds.
pub fn newest() -> Option<Version> {
    let answer = ask(&mut curl());
    #[cfg(target_os = "linux")]
    let answer = answer.or_else(|_| {
        let mut wget = Command::new("wget");
        // Without the settings of the user, like below. The small wget of BusyBox has none,
        // and no option to leave them out.
        wget.env("HOME", "/").env_remove("WGETRC");
        ask(wget.args(["-q", "-T", "20", "-U", "bytewatch", "-O", "-", ADDRESS]))
    });
    Version::of_release(&answer.ok()?)
}

fn curl() -> Command {
    let mut curl = Command::new(cfg_select! {
        target_os = "macos" => "/usr/bin/curl",
        windows => super::system_program("curl.exe"),
        _ => "curl",
    });
    // Bytewatch can have more rights than the user, so the settings of the user must not
    // decide what curl does. This only works as the first option.
    curl.arg("--disable").env_remove("SSLKEYLOGFILE");
    curl.args(["--silent", "--fail", "--location", "--proto", "=https", "--max-time", "30"]);
    curl.args(["--user-agent", "bytewatch", ADDRESS]);
    curl
}

fn ask(program: &mut Command) -> io::Result<String> {
    super::hide_console(program);
    let program = program.stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped());
    let mut child = program.spawn()?;
    let mut answer = String::new();
    let read = child.stdout.take().map(|out| out.take(LONGEST_ANSWER).read_to_string(&mut answer));
    child.wait()?;
    read.transpose()?;
    Ok(answer)
}

/// What to type for the newest version, by the way this one was installed.
pub fn command() -> &'static str {
    let program = std::env::current_exe().and_then(|program| program.canonicalize());
    command_for(&program.unwrap_or_default().to_string_lossy())
}

fn command_for(program: &str) -> &'static str {
    let program = program.replace('\\', "/");
    if program.contains("/Cellar/") {
        "brew update && brew upgrade bytewatch"
    } else if program.contains("/.cargo/bin/") {
        concat!("cargo install --git ", env!("CARGO_PKG_REPOSITORY"))
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_installation_has_its_command() {
        assert!(command_for("/opt/homebrew/Cellar/bytewatch/0.9.1/bin/bytewatch").starts_with("brew"));
        assert!(command_for(r"\\?\C:\Users\me\.cargo\bin\bytewatch.exe").starts_with("cargo"));
        assert_eq!(command_for("/usr/bin/bytewatch"), "");
    }

    #[test]
    fn curl_ignores_the_settings_of_the_user() {
        assert_eq!(curl().get_args().next().unwrap(), "--disable");
    }

    #[test]
    #[cfg(unix)]
    fn answers_are_read_to_the_end() {
        assert_eq!(ask(Command::new("echo").arg("yes")).unwrap(), "yes\n");
        assert!(ask(&mut Command::new("/no/such/program")).is_err());
    }
}
