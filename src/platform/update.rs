//! On-demand HTTPS lookups using the download program of the system.

use crate::newest::Version;
use crate::ui::{Family, IpInfo};
use std::io::{self, Read};
use std::net::IpAddr;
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

pub(super) fn system_curl() -> Command {
    let mut curl = Command::new(cfg_select! {
        target_os = "macos" => "/usr/bin/curl",
        windows => super::system_program("curl.exe"),
        _ => "curl",
    });
    // Bytewatch can have more rights than the user, so the settings of the user must not
    // decide what curl does. This only works as the first option.
    curl.arg("--disable").env_remove("SSLKEYLOGFILE");
    curl.args(["--silent", "--fail", "--proto", "=https"]);
    curl
}

fn curl() -> Command {
    let mut curl = system_curl();
    curl.args(["--location", "--max-time", "30"]);
    curl.args(["--user-agent", "bytewatch", ADDRESS]);
    curl
}

pub fn public_ip(family: Family) -> Option<IpInfo> {
    let mut curl = system_curl();
    let url = match family {
        Family::V4 => "https://api.ipify.org",
        Family::V6 => "https://api6.ipify.org",
    };
    // Keep the system's proxy settings. The local end of the actual socket
    // can differ from the source address of an unrelated route.
    curl.args([
        "--max-time",
        "8",
        "--max-filesize",
        "128",
        "--write-out",
        "\n%{local_ip}\n%{http_code}",
        url,
    ]);
    parse_ip(family, &ask(&mut curl).ok()?)
}

fn parse_ip(family: Family, answer: &str) -> Option<IpInfo> {
    let (body, local) = answer.strip_suffix("\n200")?.rsplit_once('\n')?;
    let public: IpAddr = body.trim().parse().ok()?;
    if public.is_ipv4() != (family == Family::V4)
        || crate::geo::is_local(public)
        || public != public.to_canonical()
    {
        return None;
    }
    Some(IpInfo { public, local: local.parse().ok()? })
}

fn ask(program: &mut Command) -> io::Result<String> {
    super::hide_console(program);
    let program = program.stdin(Stdio::null()).stderr(Stdio::null()).stdout(Stdio::piped());
    let mut child = program.spawn()?;
    let mut answer = String::new();
    let read = child.stdout.take().map(|out| out.take(LONGEST_ANSWER).read_to_string(&mut answer));
    let status = child.wait()?;
    read.transpose()?;
    if !status.success() {
        return Err(io::Error::other("download failed"));
    }
    Ok(answer)
}

/// What to type for the newest version, by the way this one was installed.
pub fn command() -> &'static str {
    let program = std::env::current_exe().and_then(|program| program.canonicalize());
    command_for(&program.unwrap_or_default().to_string_lossy())
}

/// Only offer an in-app upgrade for this formula in a known Homebrew prefix.
pub fn installer() -> Option<fn(Version) -> bool> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    brew_for(&exe)?;
    Some(install)
}

fn brew_for(exe: &std::path::Path) -> Option<&'static str> {
    [
        ("/opt/homebrew", "/opt/homebrew/bin/brew"),
        ("/usr/local", "/usr/local/bin/brew"),
        ("/home/linuxbrew/.linuxbrew", "/home/linuxbrew/.linuxbrew/bin/brew"),
    ]
    .into_iter()
    .find(|(prefix, _)| exe.starts_with(std::path::Path::new(prefix).join("Cellar/bytewatch")))
    .map(|(_, brew)| brew)
}

fn install(target: Version) -> bool {
    let Some(brew) =
        std::env::current_exe().ok().and_then(|path| path.canonicalize().ok()).and_then(|exe| brew_for(&exe))
    else {
        return false;
    };
    const FORMULA: &str = "bariiss/bytewatch/bytewatch";
    let run = |args: &[&str]| {
        Command::new(brew)
            .args(args)
            .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|output| output.status.success())
    };
    if run(&["update"]).is_none() || run(&["upgrade", FORMULA]).is_none() {
        return false;
    }
    run(&["list", "--versions", FORMULA]).is_some_and(|result| {
        String::from_utf8_lossy(&result.stdout)
            .split_whitespace()
            .filter_map(Version::read)
            .any(|v| v >= target)
    })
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
    fn brew_is_resolved_from_the_owning_formula_only() {
        use std::path::Path;
        assert_eq!(
            brew_for(Path::new(
                "/opt/homebrew/Cellar/bytewatch/0.12.0/Bytewatch.app/Contents/MacOS/bytewatch"
            )),
            Some("/opt/homebrew/bin/brew")
        );
        for path in [
            "/tmp/Cellar/bytewatch/bin",
            "/usr/local/Cellar/bytewatch-extra/bin",
            "/opt/homebrew/bin/bytewatch",
        ] {
            assert_eq!(brew_for(Path::new(path)), None);
        }
    }

    #[test]
    fn only_accepts_an_address_of_the_requested_family_and_a_successful_response() {
        let answer = parse_ip(Family::V4, "8.8.8.8\n\n192.168.1.2\n200").unwrap();
        assert_eq!(answer.local.to_string(), "192.168.1.2");
        assert_eq!(answer.public.to_string(), "8.8.8.8");
        assert!(parse_ip(Family::V6, "2606:4700:4700::1111\n::1\n200").is_some());
        for bad in ["<html>", "10.0.1.1", "100.64.0.1", "8.8.8.8\n1.1.1.1", "::1", "2606:4700:4700::1111"] {
            assert!(parse_ip(Family::V4, &format!("{bad}\n10.0.0.1\n200")).is_none());
        }
        assert!(parse_ip(Family::V4, "8.8.8.8\n10.0.0.1\n302").is_none());
        assert!(parse_ip(Family::V6, "::ffff:8.8.8.8\n::1\n200").is_none());
    }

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
