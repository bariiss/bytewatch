//! Lets the running app answer the questions of `bytewatch mcp`.
//!
//! The app itself answers, right after each measurement, so it shares its data
//! with nobody and never waits. Everything that can take time happens on other
//! threads: one that waits for others to connect, and one for each connection.
//! Their number, the size of a question and every wait have a limit.

use super::tools::{Ask, Facts};
use crate::json::{self, Value, object};
use crate::platform::channel::{Connection, Listener};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

/// Connections at the same time. More are turned away.
const MOST_CONNECTIONS: usize = 8;
const LONGEST_QUESTION: usize = 16 * 1024;
const LONGEST_ANSWER: usize = 16 * 1024 * 1024;
/// For sending or receiving one message.
const MESSAGE_TIME: Duration = Duration::from_secs(3);
/// The app measures at least every five seconds.
const ANSWER_TIME: Duration = Duration::from_secs(10);
/// How often to try again when another copy of the app is listening.
const TRY_AGAIN: Duration = Duration::from_secs(5);
/// Errors in a row after which the channel counts as broken.
const MOST_ERRORS: u32 = 20;

/// A question that waits for the next measurement.
pub struct Question {
    ask: Ask,
    reply: SyncSender<Result<Value, String>>,
    /// Nobody waits for the answer after this.
    until: Instant,
}

impl Question {
    pub fn new(ask: Ask, wait: Duration) -> (Self, Receiver<Result<Value, String>>) {
        let (reply, answer) = sync_channel(1);
        (Self { ask, reply, until: Instant::now() + wait }, answer)
    }

    pub fn answer(self, facts: &Facts<'_>) {
        if Instant::now() < self.until {
            // Whoever asked may be gone.
            let _ = self.reply.try_send(self.ask.answer(facts));
        }
    }
}

/// Where questions arrive while the user allows it.
pub struct Desk {
    questions: Receiver<Question>,
    closed: Arc<AtomicBool>,
    waiter: Option<Thread>,
    folder: PathBuf,
}

impl Desk {
    /// Never fails: without the channel, there are just no questions.
    pub fn open(folder: &Path) -> Self {
        let (asked, questions) = channel();
        let closed = Arc::new(AtomicBool::new(false));
        let (is_closed, place) = (Arc::clone(&closed), folder.to_owned());
        let waiter = thread::Builder::new().name("assistants".into());
        let waiter = waiter.spawn(move || wait_for_questions(&place, &asked, &is_closed));
        let waiter = waiter.ok().map(|handle| handle.thread().clone());
        Self { questions, closed, waiter, folder: folder.to_owned() }
    }

    /// Call this after each measurement.
    pub fn answer<'a>(&self, facts: impl Fn() -> Facts<'a>) {
        for question in self.questions.try_iter() {
            question.answer(&facts());
        }
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        if let Some(waiter) = &self.waiter {
            waiter.unpark();
        }
        // Wakes the thread, which then sees that it is over.
        let _ = Connection::open(&self.folder);
    }
}

fn wait_for_questions(folder: &Path, asked: &Sender<Question>, closed: &AtomicBool) {
    let connections = Arc::new(());
    let mut last_error = None;
    while !closed.load(Ordering::Relaxed) {
        if let Err(error) = accept(folder, asked, closed, &connections)
            && last_error.replace(error.kind()) != Some(error.kind())
            && error.kind() != io::ErrorKind::AddrInUse
        {
            eprintln!("bytewatch: assistants cannot reach the app: {error}");
        }
        if !closed.load(Ordering::Relaxed) {
            thread::park_timeout(TRY_AGAIN);
        }
    }
}

fn accept(
    folder: &Path,
    asked: &Sender<Question>,
    closed: &AtomicBool,
    connections: &Arc<()>,
) -> io::Result<()> {
    let mut listener = Listener::open(folder)?;
    let mut errors = 0;
    loop {
        let connection = listener.accept();
        if closed.load(Ordering::Relaxed) {
            return Ok(());
        }
        let connection = match connection {
            Ok(connection) => connection,
            Err(error) if errors >= MOST_ERRORS => return Err(error),
            // Mostly someone who left before we came to the door.
            Err(_) => {
                errors += 1;
                thread::park_timeout(Duration::from_millis(errors.into()));
                continue;
            }
        };
        errors = 0;
        if Arc::strong_count(connections) > MOST_CONNECTIONS {
            continue;
        }
        let (asked, place) = (asked.clone(), Arc::clone(connections));
        let _ = thread::Builder::new().name("assistant".into()).spawn(move || {
            let _place = place;
            // An error here is a problem of the other side.
            let _ = attend(connection, &asked);
        });
    }
}

/// Handles one question.
fn attend(mut connection: Connection, asked: &Sender<Question>) -> io::Result<()> {
    let line = connection.read_line(LONGEST_QUESTION, Instant::now() + MESSAGE_TIME)?;
    let result = read(&line).and_then(|ask| {
        let (question, answer) = Question::new(ask, ANSWER_TIME);
        asked.send(question).map_err(|_| "The app is closing".to_owned())?;
        answer.recv_timeout(ANSWER_TIME).map_err(|_| "The app is busy; try again".to_owned())?
    });
    let line = match result {
        Ok(answer) => object([("answer", answer)]),
        Err(problem) => object([("problem", problem.into())]),
    };
    let until = Instant::now() + MESSAGE_TIME;
    connection.write_line(&line.to_string(), until)?;
    connection.finish(until);
    Ok(())
}

fn read(line: &str) -> Result<Ask, String> {
    let question = json::parse(line).ok_or("This is not a question")?;
    let name = question.get("tool").and_then(Value::text).unwrap_or_default();
    Ask::read(name, question.get("arguments").unwrap_or(&object([])))
}

/// Asks the running app. `None` if there is none that answers questions.
pub fn ask(folder: &Path, tool: &str, arguments: &Value) -> Option<Result<Value, String>> {
    let connection = Connection::open(folder).ok()?;
    Some(
        exchange(connection, tool, arguments)
            .unwrap_or_else(|error| Err(format!("The Bytewatch app did not answer ({error}). Try again"))),
    )
}

fn exchange(mut connection: Connection, tool: &str, arguments: &Value) -> io::Result<Result<Value, String>> {
    let question = object([("tool", tool.into()), ("arguments", arguments.clone())]);
    connection.write_line(&question.to_string(), Instant::now() + MESSAGE_TIME)?;
    let until = Instant::now() + MESSAGE_TIME + ANSWER_TIME + MESSAGE_TIME;
    let line = connection.read_line(LONGEST_ANSWER, until)?;
    let Some(Value::Object(mut fields)) = json::parse(&line) else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    match fields.pop() {
        Some((name, answer)) if name == "answer" => Ok(Ok(answer)),
        Some((name, Value::Text(problem))) if name == "problem" => Ok(Err(problem)),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::tools::tests::{facts, model};
    use super::*;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Runs `test` while an app answers questions.
    fn with_app(name: &str, test: impl FnOnce(&Path)) {
        let folder = Folder(std::env::temp_dir().join(format!("bw-{name}-{}", std::process::id())));
        let over = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                let (desk, model) = (Desk::open(&folder.0), model());
                while !over.load(Ordering::Relaxed) {
                    desk.answer(|| facts(&model));
                    thread::sleep(Duration::from_millis(5));
                }
            });
            // Also ends the app when the test fails.
            struct End<'a>(&'a AtomicBool);
            impl Drop for End<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let _end = End(&over);
            wait_until(|| Connection::open(&folder.0).is_ok());
            test(&folder.0);
        });
        wait_until(|| Connection::open(&folder.0).is_err());
    }

    fn wait_until(condition: impl Fn() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(10));
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn the_app_answers_questions() {
        with_app("ask", |folder| {
            let answer = ask(folder, "network_overview", &object([])).unwrap().unwrap();
            let source = answer.get("measurement").unwrap().get("source");
            assert_eq!(source, Some(&"bytewatch_app".into()));
            let problem = ask(folder, "list_apps", &object([("limit", 0u64.into())])).unwrap();
            assert_eq!(problem, Err("limit must be at least 1".into()));
            assert!(ask(folder, "rm", &object([])).unwrap().is_err());
        });
        assert!(ask(Path::new("/nowhere"), "network_overview", &object([])).is_none());
    }

    #[test]
    fn strange_guests_do_no_harm() {
        with_app("guests", |folder| {
            let until = || Instant::now() + Duration::from_secs(5);
            for line in ["", "{", "[]", "null", r#"{"tool":1}"#] {
                let mut guest = Connection::open(folder).unwrap();
                guest.write_line(line, until()).unwrap();
                assert!(guest.read_line(1000, until()).unwrap().contains("problem"), "{line}");
            }
            let mut guest = Connection::open(folder).unwrap();
            let _ = guest.write_line(&"x".repeat(LONGEST_QUESTION + 10), until());
            assert!(guest.read_line(1000, until()).is_err());
            // Some leave at once, some say nothing and take all places.
            (0..500).for_each(|_| drop(Connection::open(folder)));
            let silent: Vec<_> = (0..30).map(|_| Connection::open(folder)).collect();
            drop(silent);
            wait_until(|| matches!(ask(folder, "network_overview", &object([])), Some(Ok(_))));
        });
    }

    #[test]
    fn late_questions_are_dropped() {
        let model = model();
        let (question, answer) = Question::new(Ask::Overview, Duration::ZERO);
        question.answer(&facts(&model));
        assert!(answer.recv().is_err());
    }
}
