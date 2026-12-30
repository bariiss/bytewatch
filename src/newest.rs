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
        let numbers: Vec<u32> =
            text.trim_prefix('v').split('.').map(|part| part.parse().ok()).collect::<Option<_>>()?;
        numbers.try_into().ok().map(Self)
    }

    /// Reads what GitHub says about the newest release.
    pub fn of_release(answer: &str) -> Option<Self> {
        Self::read(json::parse(answer)?.get("tag_name")?.text()?)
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
}

impl Newest {
    /// `stored` is what `write` returned the last time.
    pub fn new(ask: fn() -> Option<Version>, stored: &str) -> Self {
        let value = |wanted: &str| pairs(stored).find(|(name, _)| *name == wanted).map(|(_, value)| value);
        let answered = value("asked").and_then(|value| value.parse().ok());
        let known = value("newest").and_then(Version::read);
        let known = known.filter(|_| answered.is_some());
        Self { ask, known, answered, asked: answered, answer: None, this: Version::current() }
    }

    pub fn write(&self) -> Option<String> {
        let (known, answered) = (self.known?, self.answered?);
        Some(format!("# Newest version of Bytewatch\nnewest = {known}\nasked = {answered}\n"))
    }

    /// Asks when it is time to. Returns whether there is something new to store.
    pub fn update(&mut self, now: i64) -> bool {
        if let Some(answer) = &self.answer {
            let answer = answer.try_recv();
            if answer == Err(TryRecvError::Empty) {
                return false;
            }
            self.answer = None;
            let Some(version) = answer.ok().flatten() else { return false };
            (self.known, self.answered) = (Some(version), Some(now));
            return true;
        }
        let wait = if self.answered < self.asked { HOUR } else { DAY };
        // The clock may have been set back.
        if self.asked.is_none_or(|asked| !(asked..asked + wait).contains(&now)) {
            self.ask(now);
        }
        false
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
            Some(version) if version > self.this => State::Available(version),
            _ if self.answer.is_some() => State::Checking,
            Some(_) if self.answered >= self.asked => State::Current,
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
        for bad in ["", "1.2", "1.2.3.4", "v1.2.3-rc1", "1.2.-3", "latest"] {
            assert_eq!(Version::read(bad), None, "{bad}");
        }
        let answer = r#"{"url":"x","tag_name":"v0.11.2","assets":[]}"#;
        assert_eq!(Version::of_release(answer), Some(read("0.11.2")));
        assert_eq!(Version::of_release(r#"{"message":"rate limit"}"#), None);
        assert_eq!(Version::of_release("<html>"), None);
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
