//! Watches another computer over SSH, with the `ssh` program of the system.
//!
//! The other computer runs `bytewatch --stream`, which prints what it measures. SSH
//! encrypts that and checks who may connect, so nothing here opens a port.

mod wire;

use crate::collect::{self, Notice, Pace, Update};
use crate::model::Reading;
use crate::platform;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Duration;
use wire::{Hello, Reader, Writer, hello, read_hello};

/// More than one measurement of a busy server needs.
const LONGEST_LINE: u64 = 16 << 20;
/// Lines that a login may print before the measurements begin.
const MOST_NOISE: usize = 1000;

/// Quoted once for the shell of the user, whichever that is. Shells that are not for a
/// person often do not know where Homebrew and Cargo install programs.
const COMMAND: &str = "sh -c 'PATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin:\
    /home/linuxbrew/.linuxbrew/bin:$HOME/.linuxbrew/bin:$HOME/.cargo/bin\"; export PATH; \
    exec bytewatch --stream'";

/// Prints measurements until nobody reads them any more.
pub fn stream() -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{}", hello(cfg!(target_os = "macos")))?;
    out.flush()?;
    drop(out);
    let writer = std::cell::RefCell::new(Writer::default());
    collect::run(&Pace::default(), |update| {
        let line = writer.borrow_mut().line(&update);
        let mut out = io::stdout().lock();
        if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
            collect::shutdown();
            std::process::exit(0);
        }
    });
    Ok(())
}

/// Whether `ssh` can only understand this as the name of a computer, not as an option.
pub fn is_host(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains(|c: char| c.is_control() || c.is_whitespace())
}

/// The measurements of another computer.
pub struct Feed {
    host: String,
    hello: Hello,
    _ssh: Ssh,
    lines: BufReader<ChildStdout>,
}

/// The dashboard keeps the process while a reader thread waits on its output.
/// This lets it cancel even a login that never sends the first line.
pub(crate) struct Ssh(Child);

impl Drop for Ssh {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Windows started by the dashboard must not read from its terminal.
pub(crate) const BATCH_MODE: &str = "BYTEWATCH_SSH_BATCH_MODE";

impl Ssh {
    /// `quiet` never asks for anything, because nobody expects that any more.
    fn start(host: &str, mut ssh: Command, quiet: bool) -> Result<(Self, BufReader<ChildStdout>), String> {
        ssh.args(["-T", "-C", "-o", "ConnectTimeout=20"]);
        // Finds out within a minute that the other end is gone.
        ssh.args(["-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"]);
        if quiet {
            ssh.args(["-o", "BatchMode=yes"]).stderr(Stdio::null());
            platform::hide_console(&mut ssh);
        }
        ssh.args(["--", host, COMMAND]).stdin(Stdio::null()).stdout(Stdio::piped());
        let mut child = ssh.spawn().map_err(|error| format!("could not start ssh: {error}"))?;
        let lines = BufReader::new(child.stdout.take().expect("the output is piped"));
        Ok((Self(child), lines))
    }

    pub(crate) fn monitor(
        host: &str,
        ssh: Command,
        receive: impl Fn(Result<Update, &'static str>) + Send + 'static,
    ) -> Result<Self, String> {
        let (child, mut lines) = Self::start(host, ssh, true)?;
        std::thread::Builder::new()
            .name("fleet".into())
            .spawn(move || match greeting(&mut lines) {
                Some(Ok(_)) => read_updates(&mut lines, &|update| receive(Ok(update))),
                Some(Err(_)) => receive(Err("Incompatible Bytewatch versions")),
                None => receive(Err("Check SSH access and the remote Bytewatch installation")),
            })
            .map_err(|error| format!("could not start reader: {error}"))?;
        Ok(child)
    }
}

fn greeting(lines: &mut impl BufRead) -> Option<Result<Hello, String>> {
    (0..MOST_NOISE).map_while(|_| read_line(lines)).find_map(|line| read_hello(&line))
}

impl Feed {
    /// Connects and waits for the first line. `ssh` can ask for a password in the
    /// terminal meanwhile. The error is for the person in front of it.
    pub fn connect(host: &str) -> Result<Self, String> {
        let quiet = std::env::var_os(BATCH_MODE).is_some_and(|value| value == "1");
        Self::open(host, platform::remote_shell(), quiet)
    }

    fn open(host: &str, ssh: Command, quiet: bool) -> Result<Self, String> {
        let (mut child, mut lines) = Ssh::start(host, ssh, quiet)?;
        let hello = greeting(&mut lines);
        let problem = match hello {
            Some(Ok(hello)) => return Ok(Self { host: host.to_owned(), hello, _ssh: child, lines }),
            Some(Err(version)) => {
                let ours = env!("CARGO_PKG_VERSION");
                format!(
                    "{host} has Bytewatch {version} and this computer {ours}, which do not understand each other; update the older one"
                )
            }
            None => {
                const NO_CONNECTION: i32 = 255;
                const NOT_FOUND: i32 = 127;
                const UNKNOWN_OPTION: i32 = 2;
                match exit_code(&mut child.0) {
                    Some(NO_CONNECTION) => format!("could not connect to {host}"),
                    Some(NOT_FOUND) => format!("Bytewatch is not installed on {host}"),
                    Some(UNKNOWN_OPTION) => {
                        format!("the Bytewatch on {host} is too old; it needs version 0.10 or newer")
                    }
                    _ => format!("Bytewatch did not start on {host}"),
                }
            }
        };
        Err(problem)
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// The other system does not say which ports its own services keep open.
    pub fn hides_system_ports(&self) -> bool {
        self.hello.hides_system_ports
    }

    /// Passes on measurements forever, and connects again whenever the connection ends.
    fn run(mut self, on_update: impl Fn(Update)) {
        const FIRST_WAIT: Duration = Duration::from_secs(2);
        const LONGEST_WAIT: Duration = Duration::from_secs(30);
        loop {
            self.pass_on(&on_update);
            let lost = Some(Notice::ConnectionLost);
            on_update(Update { reading: Reading::default(), seconds: 0.0, notice: lost });
            let host = self.host.clone();
            drop(self);
            let mut wait = FIRST_WAIT;
            self = loop {
                std::thread::sleep(wait);
                wait = (wait * 2).min(LONGEST_WAIT);
                if let Ok(feed) = Self::open(&host, platform::remote_shell(), true) {
                    break feed;
                }
            };
        }
    }

    /// Ends with the connection.
    fn pass_on(&mut self, on_update: &impl Fn(Update)) {
        read_updates(&mut self.lines, on_update);
    }
}

fn read_updates(lines: &mut impl BufRead, on_update: &impl Fn(Update)) {
    let mut reader = Reader::default();
    while let Some(line) = read_line(lines) {
        // A line that is cut off or damaged leaves us not knowing what it changed.
        let Some(update) = reader.update(&line) else { return };
        on_update(update);
    }
}

/// Waits for a program that has nothing more to say, but not forever.
fn exit_code(child: &mut Child) -> Option<i32> {
    for _ in 0..50 {
        if let Some(status) = child.try_wait().ok()? {
            return status.code();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    None
}

fn read_line(from: &mut impl BufRead) -> Option<String> {
    let mut line = Vec::new();
    from.take(LONGEST_LINE).read_until(b'\n', &mut line).ok()?;
    line.ends_with(b"\n").then(|| String::from_utf8_lossy(&line).into_owned())
}

/// Where the measurements come from.
pub enum Source {
    ThisComputer(Pace),
    Other(Feed),
}

impl Source {
    /// Passes on measurements forever, on a background thread.
    pub fn spawn(self, on_update: impl Fn(Update) + Send + 'static) {
        match self {
            Self::ThisComputer(pace) => collect::spawn(pace, on_update),
            Self::Other(feed) => {
                std::thread::Builder::new()
                    .name("remote".into())
                    .spawn(move || feed.run(on_update))
                    .expect("could not start the thread for the other computer");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_are_no_hosts() {
        for good in ["server1", "me@10.0.0.7", "ssh://me@server:2222", "fe80::1%en0"] {
            assert!(is_host(good), "{good}");
        }
        for bad in ["", "-oProxyCommand=x", "a b", "a\nb"] {
            assert!(!is_host(bad), "{bad}");
        }
    }

    /// Stands in for `ssh` and runs this instead.
    #[cfg(unix)]
    fn answering(script: &str) -> Result<Feed, String> {
        let mut shell = Command::new("sh");
        shell.args(["-c", script, "sh"]).stderr(Stdio::null());
        Feed::open("server1", shell, false)
    }

    #[test]
    #[cfg(unix)]
    fn a_login_may_say_something_first() {
        use std::sync::Mutex;
        let line = Writer::default().line(&Update {
            reading: Reading { complete: true, ..Reading::default() },
            seconds: 1.0,
            notice: None,
        });
        let script =
            format!("echo Welcome; echo '{}'; echo '{line}'; echo '{line}'; echo broken", hello(true));
        let mut feed = answering(&script).unwrap();
        assert_eq!((feed.host(), feed.hides_system_ports()), ("server1", true));
        let seen = Mutex::new(0);
        feed.pass_on(&|update| *seen.lock().unwrap() += update.seconds as u32);
        assert_eq!(*seen.lock().unwrap(), 2);
    }

    #[test]
    #[cfg(unix)]
    fn problems_are_explained() {
        let problem = |script| answering(script).err().unwrap();
        assert_eq!(problem("exit 255"), "could not connect to server1");
        // The output can end some time before the program does.
        assert_eq!(problem("exec 1>&-; sleep 0.3; exit 127"), "Bytewatch is not installed on server1");
        assert!(problem("echo old; exit 2").contains("too old"));
        assert!(problem(r#"echo '{"bytewatch":"3.0.0","format":9}'; sleep 9"#).contains("3.0.0"));
        assert!(problem("exit 0").contains("did not start"));
    }

    #[test]
    #[cfg(unix)]
    fn the_command_works_in_any_shell() {
        // The part that `ssh` hands to the shell of the user.
        let command = COMMAND.replace("bytewatch --stream", "echo works");
        let output = Command::new("sh").args(["-c", &command]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "works\n", "{output:?}");
    }
}
