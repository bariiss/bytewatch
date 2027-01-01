//! Finds out whether there is a newer version, if the user wants that.

use crate::json;
use crate::settings::pairs;
use std::fmt;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

const HOUR: i64 = 60 * 60;
const DAY: i64 = 24 * HOUR;

/// Three numbers, such as 0.10.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    pub fn current() -> Self {
        Self::read(env!("CARGO_PKG_VERSION")).expect("a version of three numbers")
    }

    pub fn read(text: &str) -> Option<Self> {
        let mut parts = text.trim_prefix('v').split('.');
        let mut numbers = [0u32; 3];
        for number in &mut numbers {
            let part = parts.next()?;
            if !part.bytes().all(|b| b.is_ascii_digit()) || (part.len() > 1 && part.starts_with('0')) {
                return None;
            }
            *number = part.parse().ok()?;
        }
        parts.next().is_none().then_some(Self(numbers))
    }

    /// Reads what GitHub says about the newest release.
    pub fn of_release(answer: &str) -> Option<Self> {
        let json::Value::Object(fields) = json::parse(answer)? else { return None };
        // Reject ambiguous metadata, including duplicate tags or conflicting release flags.
        let field = |key: &str| {
            let mut values = fields.iter().filter(|(name, _)| name == key);
            let (_, value) = values.next()?;
            values.next().is_none().then_some(value)
        };
        if ["draft", "prerelease"].iter().any(|key| field(key) != Some(&json::Value::Bool(false))) {
            return None;
        }
        let tag = field("tag_name")?.text()?;
        let version = Self::read(tag)?;
        (tag == format!("v{version}")).then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Checking,
    /// This is the newest version.
    Current,
    Available(Version),
    Failed,
}

/// Asks once a day, and an hour after it did not work.
pub struct Newest {
    ask: fn() -> Option<Version>,
    known: Option<Version>,
    /// Seconds since 1970 when there was an answer, and when it was asked last.
    answered: Option<i64>,
    asked: Option<i64>,
    /// While a question is open.
    answer: Option<Receiver<Option<Version>>>,
    this: Version,
    failed: bool,
    /// Keep these across restarts. Cached data can suppress, never authorize, an installation.
    pub(crate) attempted: Option<Version>,
    pub(crate) dismissed: Option<Version>,
}

impl Newest {
    /// `stored` is what `write` returned the last time.
    pub fn new(ask: fn() -> Option<Version>, stored: &str) -> Self {
        let value = |wanted: &str| pairs(stored).find(|(name, _)| *name == wanted).map(|(_, value)| value);
        let answered = value("asked").and_then(|value| value.parse().ok());
        let known = value("newest").and_then(Version::read);
        let known = known.filter(|_| answered.is_some());
        let answered = answered.filter(|_| known.is_some());
        Self {
            ask,
            known,
            answered,
            asked: answered,
            answer: None,
            this: Version::current(),
            failed: false,
            attempted: value("attempted").and_then(Version::read),
            dismissed: value("dismissed").and_then(Version::read),
        }
    }

    pub fn write(&self) -> Option<String> {
        let (known, answered) = (self.known?, self.answered?);
        let mut text = format!("# Newest version of Bytewatch\nnewest = {known}\nasked = {answered}\n");
        for (key, version) in [("attempted", self.attempted), ("dismissed", self.dismissed)] {
            if let Some(version) = version {
                text.push_str(&format!("{key} = {version}\n"));
            }
        }
        Some(text)
    }

    /// Asks when it is time to. Returns whether there is something new to store.
    pub fn update(&mut self, now: i64) -> bool {
        if self.answer.is_some() {
            return self.poll(now);
        }
        let wait = if self.failed { HOUR } else { DAY };
        // The clock may have been set back. The timestamp on disk can be arbitrary.
        if self.asked.is_none_or(|asked| !(0..wait).contains(&now.saturating_sub(asked))) {
            self.ask(now);
        }
        false
    }

    /// Accept an outstanding reply without scheduling another check.
    pub(crate) fn poll(&mut self, now: i64) -> bool {
        let Some(receiver) = &self.answer else { return false };
        let answer = receiver.try_recv();
        if answer == Err(TryRecvError::Empty) {
            return false;
        }
        self.answer = None;
        let Some(version) = answer.ok().flatten() else {
            self.failed = true;
            return false;
        };
        self.failed = false;
        (self.known, self.answered, self.asked) = (Some(version), Some(now), Some(now));
        true
    }

    /// Asks now, unless it already does.
    pub fn ask(&mut self, now: i64) {
        if self.answer.is_some() {
            return;
        }
        let ((sender, answer), ask) = (channel(), self.ask);
        self.asked = Some(now);
        self.answer = Some(answer);
        std::thread::spawn(move || sender.send(ask()));
    }

    pub fn state(&self) -> State {
        match self.known {
            _ if self.answer.is_some() => State::Checking,
            _ if self.failed => State::Failed,
            Some(version) if version > self.this => State::Available(version),
            Some(_) => State::Current,
            _ => State::Failed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn versions_are_compared_by_their_numbers() {
        let read = |text| Version::read(text).unwrap();
        assert!(read("v0.10.0") > read("0.9.1") && read("1.0.0") > read("0.99.99"));
        assert_eq!(read("v1.2.3").to_string(), "1.2.3");
        for bad in
            ["", "1.2", "1.2.3.4", "v1.2.3-rc1", "1.2.-3", "1.+2.3", "01.2.3", "1.2.4294967296", "latest"]
        {
            assert_eq!(Version::read(bad), None, "{bad}");
        }
        let answer = r#"{"draft":false,"prerelease":false,"tag_name":"v0.11.2","assets":[]}"#;
        assert_eq!(Version::of_release(answer), Some(read("0.11.2")));
        assert_eq!(Version::of_release(r#"{"message":"rate limit"}"#), None);
        assert_eq!(Version::of_release("<html>"), None);
        for bad in [
            answer.replacen("false", "true", 1),
            answer.replace("prerelease", "other"),
            answer.replace("v0.", "0."),
            answer.replace("v0.11.2", "v0.11.2-beta"),
            answer.replace("false", "true"),
            answer.replace(r#""assets":[]"#, r#""prerelease":true"#),
            answer.replace(r#""assets":[]"#, r#""tag_name":"v9.9.9""#),
        ] {
            assert_eq!(Version::of_release(&bad), None);
        }
    }

    fn settle(newest: &mut Newest, now: i64) -> bool {
        for _ in 0..2000 {
            if newest.answer.is_none() {
                return false;
            }
            if newest.update(now) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("no answer");
    }

    #[test]
    fn it_asks_once_a_day_and_remembers() {
        let mut newest = Newest::new(|| Version::read("999.0.0"), "");
        assert!(!newest.update(1000));
        assert_eq!(newest.state(), State::Checking);
        assert!(settle(&mut newest, 1001));
        let available = State::Available(Version([999, 0, 0]));
        assert_eq!(newest.state(), available);

        let mut again = Newest::new(|| Version::read("0.0.1"), &newest.write().unwrap());
        assert_eq!(again.state(), available);
        again.update(1001 + DAY - 1);
        assert!(again.answer.is_none());
        again.update(1001 + DAY);
        assert!(settle(&mut again, 1001 + DAY));
        assert_eq!(again.state(), State::Current);
        // The clock was set back.
        again.update(5);
        assert!(again.answer.is_some());
    }

    #[test]
    fn invalid_cache_or_a_failed_recheck_cannot_report_current() {
        for cache in ["newest = not-a-version\nasked = 0", "newest = 9.0.0\nasked = 9223372036854775807"] {
            let mut checker = Newest::new(|| None, cache);
            checker.update(0);
            assert_eq!(checker.state(), State::Checking);
            assert!(!settle(&mut checker, 0));
            assert_eq!(checker.state(), State::Failed);
        }
        let mut checker = Newest::new(|| None, "newest = 0.0.1\nasked = 1");
        assert_eq!(checker.state(), State::Current);
        checker.ask(1);
        assert!(!settle(&mut checker, 1));
        assert_eq!(checker.state(), State::Failed);
    }

    #[test]
    fn it_tries_again_after_it_failed() {
        let mut newest = Newest::new(|| None, "newest = 5.0.0");
        assert_eq!(newest.write(), None); // Without a date, the version says nothing.
        newest.update(1000);
        assert!(!settle(&mut newest, 1000));
        assert_eq!(newest.state(), State::Failed);
        newest.update(1000 + HOUR - 1);
        assert!(newest.answer.is_none());
        newest.update(1000 + HOUR);
        assert!(newest.answer.is_some());
    }
}
