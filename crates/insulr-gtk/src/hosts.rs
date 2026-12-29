//! Other machines whose memory, CPU and disk show under Host at the bottom
//! of the sidebar and in Resource Usage, each profile listing its own.
//! Each is a name and a command that
//! runs sh there, reading what to run from its input, such as `ssh devbox
//! sh`: the app hands it the reporting script (see `insulr_core::report`)
//! and reads a line from it every two seconds for as long as it runs,
//! starting it again a while after it ends, and longer after each time it
//! ends without reporting.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gio, glib};
use insulr_core::child;
use insulr_core::report::{self, Reading};
use insulr_core::signals::{self, Signal};

use crate::i18n::gettext;
use crate::launch::launcher;
use crate::piped::Lines;
use crate::settings::OtherHost;
use crate::usage::HostUsage;

/// How long after a host's command ends it's run again, doubled each time
/// it ended without reporting, up to `AGAIN_AFTER` times 16. A command that
/// can't connect, as when the machine is off or a keyring it asks is
/// locked, is then run every few minutes rather than four times a minute.
const AGAIN_AFTER: Duration = Duration::from_secs(15);
const BACKS_OFF: u32 = 4;
/// How long a reading counts for, a few of the script's two seconds.
const LASTS: Duration = Duration::from_secs(7);

/// What's known of a host now.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub name: String,
    pub usage: Option<HostUsage>,
    /// Why there's nothing to show, such as its command failing.
    pub problem: Option<String>,
}

/// What the commands said, by command, and how many times in a row each
/// ended without reporting.
#[derive(Default)]
struct State {
    readings: BTreeMap<String, (HostUsage, Instant)>,
    problems: BTreeMap<String, String>,
    failed: BTreeMap<String, u32>,
}

/// The hosts the profiles list, each command running once while any
/// profile lists it, however many do and whatever they call it.
#[derive(Default)]
pub struct Hosts {
    /// Whether they're to be stopped as Insulr quits, which it doesn't
    /// finish while one of them keeps printing.
    stops: Cell<bool>,
    wanted: RefCell<BTreeSet<String>>,
    running: RefCell<BTreeMap<String, gio::Subprocess>>,
    state: Rc<RefCell<State>>,
}

/// Whether `host` has a name and a command to run.
fn usable(host: &OtherHost) -> bool {
    !host.name.trim().is_empty() && !host.command.trim().is_empty()
}

impl Hosts {
    /// Runs the command of each of `hosts`, and stops those no longer
    /// among them.
    pub fn sync(self: &Rc<Self>, hosts: &[OtherHost]) {
        let wanted: BTreeSet<String> = hosts.iter().filter(|h| usable(h)).map(|h| h.command.clone()).collect();
        let stale: Vec<String> = self.running.borrow().keys().filter(|c| !wanted.contains(*c)).cloned().collect();
        for command in stale {
            if let Some(process) = self.running.borrow_mut().remove(&command) {
                end(&process);
            }
        }
        {
            let mut state = self.state.borrow_mut();
            state.readings.retain(|command, _| wanted.contains(command));
            state.problems.retain(|command, _| wanted.contains(command));
            state.failed.retain(|command, _| wanted.contains(command));
        }
        *self.wanted.borrow_mut() = wanted.clone();
        for command in wanted {
            if !self.running.borrow().contains_key(&command) {
                self.start(&command);
            }
        }
    }

    /// Each of `hosts`, in its order, with what its command reported
    /// lately.
    pub fn shown(&self, hosts: &[OtherHost]) -> Vec<Shown> {
        let state = self.state.borrow();
        hosts
            .iter()
            .filter(|h| usable(h))
            .map(|host| Shown {
                name: host.name.clone(),
                usage: state.readings.get(&host.command).filter(|(_, at)| at.elapsed() < LASTS).map(|(u, _)| *u),
                problem: state.problems.get(&host.command).cloned(),
            })
            .collect()
    }

    fn start(self: &Rc<Self>, command: &str) {
        if let Some(app) = gio::Application::default().filter(|_| !self.stops.replace(true)) {
            let hosts = Rc::downgrade(self);
            app.connect_shutdown(move |_| {
                if let Some(hosts) = hosts.upgrade() {
                    hosts.sync(&[]);
                }
            });
        }
        let process = match spawn(command) {
            Ok(process) => process,
            Err(e) => {
                self.state.borrow_mut().problems.insert(command.to_string(), e.to_string());
                return;
            }
        };
        self.running.borrow_mut().insert(command.to_string(), process.clone());
        // The script, then nothing more: sh has read it all by the time it
        // runs its loop.
        if let Some(input) = process.stdin_pipe() {
            let script = format!("{}\n", report::script(report::Report::Lines)).into_bytes();
            let done = input.clone();
            input.write_all_async(script, glib::Priority::DEFAULT, gio::Cancellable::NONE, move |_| {
                let _ = done.close(gio::Cancellable::NONE);
            });
        }
        let (command, state, weak) = (command.to_string(), self.state.clone(), Rc::downgrade(self));
        let started = Instant::now();
        let (out, err) = (process.stdout_pipe().map(Lines::of), process.stderr_pipe().map(Lines::of));
        glib::spawn_future_local(async move {
            let Some(mut out) = out else { return };
            while let Some(line) = out.next().await {
                if let Some(reading) = line.strip_prefix(report::LINE).and_then(Reading::parse) {
                    let mut state = state.borrow_mut();
                    state.readings.insert(command.clone(), (HostUsage::of_reading(&reading), Instant::now()));
                    state.problems.remove(&command);
                }
            }
            // Ended: what it said last on its errors says why.
            let reported = state.borrow().readings.get(&command).is_some_and(|(_, at)| *at >= started);
            let said = match err {
                Some(err) => err.last().await,
                None => String::new(),
            };
            let Some(hosts) = weak.upgrade() else { return };
            // Not when it was stopped, or another has taken its place.
            if hosts.running.borrow().get(&command) != Some(&process) {
                return;
            }
            hosts.running.borrow_mut().remove(&command);
            // Translators: Its is a machine's whose usage a command reports.
            let problem = if said.is_empty() { gettext("Its command ended without reporting") } else { said };
            let again = {
                let mut state = hosts.state.borrow_mut();
                state.problems.insert(command.clone(), problem);
                let failed = state.failed.entry(command.clone()).or_default();
                *failed = if reported { 0 } else { *failed + 1 };
                again_after(*failed)
            };
            let weak = Rc::downgrade(&hosts);
            glib::timeout_add_local_once(again, move || {
                let Some(hosts) = weak.upgrade() else { return };
                if hosts.wanted.borrow().contains(&command) && !hosts.running.borrow().contains_key(&command) {
                    hosts.start(&command);
                }
            });
        });
    }
}

impl Drop for Hosts {
    fn drop(&mut self) {
        for process in self.running.borrow().values() {
            end(process);
        }
    }
}

/// How long to wait before running a command again that ended without
/// reporting `failed` times in a row.
fn again_after(failed: u32) -> Duration {
    AGAIN_AFTER * 2u32.pow(failed.saturating_sub(1).min(BACKS_OFF))
}

/// Starts `command` with sh, in a process group of its own, which is told
/// to stop should Insulr go without stopping it. What it starts is in the
/// group too, such as the helpers of a wrapper around ssh, which would
/// otherwise outlive it, some waiting for a password no one gives.
fn spawn(command: &str) -> Result<gio::Subprocess, glib::Error> {
    let flags =
        gio::SubprocessFlags::STDIN_PIPE | gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE;
    let launcher = launcher(flags);
    launcher.set_child_setup(|| {
        child::lead_group();
        child::end_with_parent();
    });
    launcher.spawn(&["sh".as_ref(), "-c".as_ref(), command.as_ref()])
}

/// Stops `process` and what it started.
fn end(process: &gio::Subprocess) {
    if let Some(pid) = process.identifier().and_then(|pid| pid.parse::<i32>().ok()) {
        signals::send_group(pid, Signal::TERM);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_keeps_failing_runs_less_often() {
        let waits: Vec<u64> = (0..8).map(|failed| again_after(failed).as_secs()).collect();
        assert_eq!(waits, [15, 15, 30, 60, 120, 240, 240, 240]);
    }
}
