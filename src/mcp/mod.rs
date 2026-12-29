//! `bytewatch mcp`: lets AI assistants ask what the network is used for, through
//! the Model Context Protocol.
//!
//! The assistant starts this program and talks to it through its standard input
//! and output. Answers come from the running app, if the user allows that in its
//! settings, and otherwise from a measurement that begins with the first question.

mod desk;
mod protocol;
mod schema;
mod setup;
mod tools;

pub use desk::Desk;
pub use setup::steps;
pub use tools::{Facts, LimitUse};

use crate::collect::{self, Pace};
use crate::json::{Value, object};
use crate::lookup::Lookup;
use crate::model::Model;
use crate::platform;
use desk::Question;
use protocol::{Call, Protocol, Step};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};
use tools::{Ask, MEASURE, Period, TOTALS};

/// Longer than any sensible message.
const LONGEST_MESSAGE: u64 = 1024 * 1024;
/// Calls at the same time. More are refused.
const MOST_CALLS: usize = 16;
/// How long to finish answers after the client closed our input.
const LAST_CALLS: Duration = Duration::from_millis(1500);

/// Runs until the client hangs up. Returns the exit code.
pub fn run(arguments: &[OsString]) -> i32 {
    match arguments {
        [] => {
            let served = serve();
            collect::shutdown();
            match served {
                // The client is gone, which is how it ends.
                Ok(()) => 0,
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => 0,
                Err(error) => {
                    eprintln!("bytewatch: {error}");
                    1
                }
            }
        }
        [option] if option == "--setup" => match platform::program_path() {
            Ok(program) => {
                // Whoever reads this may stop reading.
                let _ = io::stdout().write_all(steps(&program).as_bytes());
                0
            }
            Err(error) => {
                eprintln!("bytewatch: cannot find this program: {error}");
                1
            }
        },
        [other, ..] => {
            eprintln!("bytewatch: 'mcp' does not know '{}'; there is only --setup", other.to_string_lossy());
            2
        }
    }
}

fn serve() -> io::Result<()> {
    let office = Arc::new(Office::default());
    let mut protocol = Protocol::default();
    let mut input = io::stdin().lock();
    let mut line = Vec::new();
    while read_line(&mut input, &mut line)? {
        match protocol.receive(&line) {
            Step::Nothing => {}
            Step::Send(message) => send(&message)?,
            Step::Cancel(id) => drop(office.take(&id)),
            Step::Call(call) => start(&office, call)?,
        }
    }
    let end = Instant::now() + LAST_CALLS;
    while !office.is_idle() && Instant::now() < end {
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Returns false at the end of the input. A line that is too long arrives cut off,
/// so it is no longer JSON, which is what the client is told.
fn read_line(input: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<bool> {
    line.clear();
    input.by_ref().take(LONGEST_MESSAGE).read_until(b'\n', line)?;
    if line.len() as u64 == LONGEST_MESSAGE && !line.ends_with(b"\n") {
        line.truncate(1);
        input.skip_until(b'\n')?;
    }
    Ok(!line.is_empty())
}

/// Writes one message. Nothing else may ever go to the standard output.
fn send(message: &Value) -> io::Result<()> {
    let line = format!("{message}\n");
    let mut output = io::stdout().lock();
    output.write_all(line.as_bytes())?;
    output.flush()
}

/// What goes on at the same time.
#[derive(Default)]
struct Office {
    /// Calls that are not answered yet. Without its sender, a call is canceled.
    calls: Mutex<Vec<(Value, Sender<()>)>>,
    own: OnceLock<Sender<Question>>,
}

impl Office {
    /// Whoever takes a call away may answer it. So it gets one answer at most, and
    /// none after it was canceled.
    fn take(&self, id: &Value) -> Option<Sender<()>> {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        let index = calls.iter().position(|(other, _)| other == id)?;
        Some(calls.swap_remove(index).1)
    }

    fn is_idle(&self) -> bool {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner).is_empty()
    }

    /// `None` when there are too many calls, or one with this id.
    fn add(&self, id: &Value) -> Option<Receiver<()>> {
        let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
        if calls.len() >= MOST_CALLS || calls.iter().any(|(other, _)| other == id) {
            return None;
        }
        let (keep, canceled) = channel();
        calls.push((id.clone(), keep));
        Some(canceled)
    }

    fn ask(&self, tool: &str, arguments: &Value) -> Result<Value, String> {
        // Longer than it takes until enough is measured.
        const LONGEST_WAIT: Duration = Duration::from_secs(20);
        let ask = Ask::read(tool, arguments)?;
        static FOLDER: OnceLock<Option<PathBuf>> = OnceLock::new();
        let folder = FOLDER.get_or_init(|| platform::host().folder.0);
        if let Some(answer) = folder.as_ref().and_then(|folder| desk::ask(folder, tool, arguments)) {
            return answer;
        }
        let (question, answer) = Question::new(ask, LONGEST_WAIT);
        let failed = || "Bytewatch could not measure".to_owned();
        self.own.get_or_init(measure).send(question).map_err(|_| failed())?;
        answer.recv_timeout(LONGEST_WAIT).map_err(|_| failed())?
    }

    /// Measures for some time. `None` when the client no longer wants to know.
    fn usage(&self, call: &Call, canceled: &Receiver<()>) -> Option<Result<Value, String>> {
        let period = match Period::read(&call.arguments) {
            Ok(period) => period,
            Err(problem) => return Some(Err(problem)),
        };
        let before = match self.ask(TOTALS, &object([])) {
            Ok(before) => before,
            Err(problem) => return Some(Err(problem)),
        };
        for second in 1..=period.seconds {
            if canceled.recv_timeout(Duration::from_secs(1)) != Err(RecvTimeoutError::Timeout) {
                return None;
            }
            if let Some(progress) = call.progress(second, period.seconds) {
                send(&progress).ok()?;
            }
        }
        Some(self.ask(TOTALS, &object([])).and_then(|after| {
            tools::usage(&before, &after, period.limit).ok_or_else(|| {
                "The totals were reset or the app was opened or closed in the meantime. Try again".to_owned()
            })
        }))
    }
}

/// Answers a call on a thread of its own, so that others need not wait for it.
fn start(office: &Arc<Office>, call: Call) -> io::Result<()> {
    let Some(canceled) = office.add(&call.id) else {
        return send(&call.refuse("Too many calls at the same time. Wait for the others first"));
    };
    let (worker, id) = (Arc::clone(office), call.id.clone());
    let started = thread::Builder::new().name("call".into()).spawn(move || {
        let result = match call.tool.as_str() {
            MEASURE => worker.usage(&call, &canceled),
            tool => Some(worker.ask(tool, &call.arguments)),
        };
        if let Some(result) = result
            && let Some(_mine) = worker.take(&call.id)
        {
            // If this fails, the client is gone and reading ends too.
            let _ = send(&call.finish(result));
        }
    });
    if started.is_err() {
        office.take(&id);
    }
    started.map(|_| ())
}

/// Starts a measurement that answers questions as soon as it has something to say.
fn measure() -> Sender<Question> {
    /// Speeds and connections say little before.
    const ENOUGH: f64 = 3.0;
    let (asked, questions) = channel::<Question>();
    let model = RefCell::new(Model::default());
    let origins = RefCell::new((Lookup::start(1, |path: &String| platform::origin_of(path)), HashMap::new()));
    let hides_system = platform::host().hides_system_ports;
    collect::spawn(Pace::default(), move |update| {
        let mut model = model.borrow_mut();
        let metered = update.reading.metered;
        model.apply(update.reading, update.seconds);
        let (origins, known) = &mut *origins.borrow_mut();
        model.programs().for_each(|path| origins.ask(path));
        known.extend(origins.found());
        if model.measured >= ENOUGH {
            let facts = Facts {
                model: &model,
                by_app: false,
                notice: update.notice,
                metered,
                limit: None,
                hides_system,
                origin: known,
            };
            questions.try_iter().for_each(|question| question.answer(&facts));
        }
    });
    asked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_are_skipped() {
        let long = "x".repeat(3 * LONGEST_MESSAGE as usize);
        let text = format!("one\n{long}\ntwo\r\n\nthree");
        let (mut input, mut line, mut lines) = (text.as_bytes(), Vec::new(), Vec::new());
        while read_line(&mut input, &mut line).unwrap() {
            lines.push(String::from_utf8(line.clone()).unwrap());
        }
        assert_eq!(lines, ["one\n", "x", "two\r\n", "\n", "three"]);
    }

    #[test]
    fn a_call_gets_one_answer_at_most() {
        let office = Office::default();
        let id = Value::from("a");
        let canceled = office.add(&id).unwrap();
        assert!(office.add(&id).is_none());
        assert_eq!(canceled.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
        drop(office.take(&id));
        assert_eq!(canceled.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected));
        assert!(office.take(&id).is_none() && office.is_idle());
        let calls: Vec<_> = (0..MOST_CALLS as u64).map(|id| office.add(&id.into())).collect();
        assert!(calls.iter().all(Option::is_some) && office.add(&id).is_none());
    }
}
