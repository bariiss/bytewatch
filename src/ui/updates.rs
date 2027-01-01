//! Scheduled checks, one-off queries and the user-approved Homebrew worker.

use super::view::{Install, News};
use super::{App, Folder, Response};
use crate::newest::{Newest, State, Version};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

#[derive(Default)]
pub(super) struct Updates {
    checker: Option<Newest>,
    daily: bool,
    manual_check: bool,
    /// Track the target separately so an in-progress or completed update stays
    /// visible if the user turns off daily checks.
    operation: Option<(Version, Install)>,
    worker: Option<Receiver<bool>>,
}

impl App {
    pub(super) fn configure_updates(&mut self) {
        if self.is_remote() || self.updates.daily == self.settings.new_versions {
            return;
        }
        self.updates.daily = self.settings.new_versions;
        self.updates.manual_check = false;
        if self.updates.daily {
            if self.updates.busy() {
                return;
            }
            let mut checker = Newest::new(self.host.newest, &self.host.folder.load(Folder::VERSION));
            // Only start a check here. Wait for a measurement before considering an installation.
            checker.update((self.host.now)().number());
            self.updates.checker = Some(checker);
        } else {
            // An already-running worker still owes the user an outcome.
            if !self.updates.busy() {
                self.updates.checker = None;
            }
            self.host.folder.delete(Folder::VERSION);
        }
    }

    fn save_version(&self) -> bool {
        if !self.updates.daily {
            return false;
        }
        let Some(dir) = &self.host.folder.0 else { return false };
        let Some(text) = self.updates.checker.as_ref().and_then(Newest::write) else { return false };
        if let Err(error) = crate::settings::replace_private(dir, Folder::VERSION, "version.txt.new", &text) {
            eprintln!("bytewatch: cannot store the newest version: {error}");
            return false;
        }
        true
    }

    pub(super) fn check_now(&mut self) -> Response {
        if !self.about || self.is_remote() || self.updates.busy() {
            return Response::Nothing;
        }
        let checker = self.updates.checker.get_or_insert_with(|| Newest::new(self.host.newest, ""));
        if checker.state() == State::Checking {
            return Response::Nothing;
        }
        self.updates.manual_check = true;
        checker.ask((self.host.now)().number());
        Response::Redraw
    }

    pub(super) fn look_for_new_version(&mut self, now: i64) {
        self.poll_install();
        if self.is_remote() || self.updates.busy() {
            return;
        }
        let Some(checker) = &mut self.updates.checker else { return };
        // A one-off check in About never schedules another check or changes preferences.
        let fresh = if self.updates.daily { checker.update(now) } else { checker.poll(now) };
        let manual = self.updates.manual_check;
        if checker.state() != State::Checking {
            self.updates.manual_check = false;
        }
        if !fresh {
            return;
        }
        if let State::Available(version) = checker.state() {
            if self.about {
                checker.dismissed = Some(version);
            }
            // Never install on the strength of a cached result. A failed or
            // interrupted upgrade requires a manual retry for the same release.
            if !manual
                && self.updates.daily
                && self.settings.auto_update
                && !self.metered
                && !self.save_error
                && self.host.install_update.is_some()
                && checker.attempted < Some(version)
            {
                self.install_version(version, true);
                return;
            }
        }
        self.save_version();
    }

    pub(super) fn install_version(&mut self, version: Version, automatic: bool) -> Response {
        let Some(run) = self.host.install_update else { return Response::Nothing };
        if self.is_remote() || self.updates.busy() || (!automatic && !self.about) {
            return Response::Nothing;
        }
        let Some(checker) = &mut self.updates.checker else { return Response::Nothing };
        if checker.state() != State::Available(version) {
            return Response::Nothing;
        }
        checker.attempted = checker.attempted.max(Some(version));
        // Persist before spawning, so a crash cannot trigger an automatic retry loop.
        if !self.save_version() && automatic {
            return Response::Nothing;
        }
        let (send, receive) = channel();
        self.updates.worker = Some(receive);
        self.updates.operation = Some((version, Install::Running));
        std::thread::spawn(move || send.send(run(version)));
        Response::Redraw
    }

    pub(super) fn poll_install(&mut self) {
        let Some(worker) = &self.updates.worker else { return };
        let result = worker.try_recv();
        if result == Err(TryRecvError::Empty) {
            return;
        }
        self.updates.worker = None;
        if let Some((version, status)) = &mut self.updates.operation {
            *status = if result.unwrap_or(false) { Install::Complete } else { Install::Failed };
            if let Some(checker) = &mut self.updates.checker {
                checker.dismissed = self.about.then_some(*version);
                self.save_version();
            }
        }
    }

    pub(super) fn dismiss_update(&mut self) {
        if let Some(checker) = &mut self.updates.checker
            && let State::Available(version) = checker.state()
            && checker.dismissed != Some(version)
        {
            checker.dismissed = Some(version);
            self.save_version();
        }
    }

    /// Updates always belong to the local window.
    pub(super) fn news(&self) -> Option<News> {
        if self.is_remote() {
            return None;
        }
        let mut state = self.updates.checker.as_ref().map(Newest::state);
        let mut install = self.host.install_update.map(|_| Install::Ready);
        if let Some((version, status)) = self.updates.operation
            && (self.updates.busy() || state == Some(State::Available(version)))
        {
            state = Some(State::Available(version));
            install = Some(status);
        }
        let copied = self.copy_result.map(|(_, success)| success);
        Some(News { state, command: self.host.update_command, copied, install })
    }
}

impl Updates {
    fn busy(&self) -> bool {
        matches!(self.operation, Some((_, Install::Running | Install::Complete)))
    }

    pub(super) fn announce(&self) -> bool {
        self.checker.as_ref().is_some_and(|checker| {
            matches!(checker.state(), State::Available(version) if checker.dismissed != Some(version))
        })
    }
}
