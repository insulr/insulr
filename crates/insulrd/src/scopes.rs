//! What runs in each terminal insulrd keeps goes in a scope of its own in
//! the user's service manager (`insulr_core::units`), as in a desktop's
//! terminals. Stopping or restarting insulrd.service then stops insulrd
//! alone, the service manager counts what each terminal uses, and the
//! kernel killing a program for want of memory ends nothing else.
//!
//! The process a terminal starts with says its pid on a pipe and waits,
//! between fork and exec, until the thread here has had the service
//! manager make its scope and sees it in there, so all it runs is in the
//! scope from the start. Without its scope it doesn't start, and the
//! terminal isn't opened: under the service, a terminal outside a scope
//! would end with the next stop. Whether terminals have scopes is settled
//! as insulrd starts, by making one for a child that's thrown away. The
//! service's always do. Those of an insulrd the app or `insulr daemon
//! start` started do when that scope could be made, and run in insulrd's
//! own control group where it couldn't.

use std::io;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use insulr_core::child::{Held, Progress, Reached, Said, Starts};
use insulr_core::units;
use rustix::io::retry_on_intr;
use rustix::process::{Pid, WaitOptions, waitpid};
use tokio::time::Instant;
use zbus::{Connection, Variant};

/// How long the thread here has, from when a terminal asks for its scope,
/// to have it made and the process in it: its pid read, the session bus
/// reached and the service manager's answer and move included.
const SCOPE_WITHIN: Duration = Duration::from_millis(2500);
/// The longest a starting process waits to be told whether to go on: a
/// little longer than `SCOPE_WITHIN`, as the thread always tells it by then.
const CHILD_WAITS: Duration = Duration::from_millis(3000);
/// How long the session bus and the service manager have to answer each
/// call.
const ANSWERS_WITHIN: Duration = Duration::from_secs(1);
/// How long the service manager has, once it has made a scope, to have
/// put the processes in it.
const PLACED_WITHIN: Duration = Duration::from_secs(1);
/// How long what runs in a scope being stopped has to end once asked to,
/// before it's killed.
const STOPS_WITHIN: Duration = Duration::from_secs(3);
const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const SYSTEMD: &str = "org.freedesktop.systemd1";
const SYSTEMD_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";

pub struct Scopes {
    asks: mpsc::Sender<Ask>,
    /// The thread that answers them, if one could be started.
    thread: Option<std::thread::JoinHandle<()>>,
}

enum Ask {
    /// Put the process that waits on `held` in terminal `id`'s scope, by
    /// `until`, then tell it whether to go on, having said on `why` what
    /// went wrong when it isn't to. It isn't either when `last` fails.
    Starting { id: String, held: Held, why: mpsc::Sender<String>, until: Instant, last: Last },
    /// Stop the first of the scopes `names` that's there.
    Stopping { names: Vec<String>, done: tokio::sync::oneshot::Sender<bool> },
}

/// What's done with a process's pid once it's in its scope, just before it's
/// let go on, or why it isn't to be.
pub type Last = Box<dyn FnOnce(i32) -> std::result::Result<(), String> + Send>;

/// A process being started for a terminal, until it has started.
pub struct Starting {
    /// What went wrong, when the process is told not to go on.
    why: mpsc::Receiver<String>,
    progress: Progress,
}

impl Starting {
    /// Why the process didn't start, when `e`, what starting it failed
    /// with, was for want of its scope. `None` when it failed before it
    /// waited for its scope, or after, as exec: `e` says why then.
    pub fn why(&self, e: &io::Error) -> Option<String> {
        match self.progress.reached() {
            Reached::Stayed => {
                Some(self.why.try_recv().unwrap_or_else(|_| "the service manager didn't make it".into()))
            }
            Reached::Untold => Some("the service manager didn't make it in time".into()),
            Reached::CouldntSay => Some(format!("nothing makes scopes: {e}")),
            Reached::CouldntWait => Some(format!("waiting for it failed: {e}")),
            Reached::Nothing | Reached::Waits | Reached::WentOn => None,
        }
    }
}

impl Scopes {
    /// What gives each terminal its scope, or `None` when terminals have
    /// none: when a scope can't be made for a child of insulrd's, and this
    /// insulrd isn't the `service`, whose terminals can't open without.
    pub fn start(service: bool) -> Option<Scopes> {
        Scopes::start_with(service, Manager::default())
    }

    /// `start`, with the service manager reached as `manager` says.
    fn start_with(service: bool, manager: Manager) -> Option<Scopes> {
        let (asks, asked) = mpsc::channel();
        let (reached, reaching) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("scopes".into()).spawn(move || serve(asked, reached, manager));
        let (thread, reached) = match spawned {
            Ok(thread) => {
                (Some(thread), reaching.recv().unwrap_or_else(|_| Err(anyhow!("the thread making them stopped"))))
            }
            Err(e) => (None, Err(e.into())),
        };
        match reached {
            Ok(()) => Some(Scopes { asks, thread }),
            Err(e) if service => {
                tracing::error!("terminals can't open without scopes of their own, which can't be made: {e:#}");
                Some(Scopes { asks, thread })
            }
            Err(e) => {
                tracing::info!(
                    "terminals run in insulrd's own control group, as the service manager can't give them scopes: \
                     {e:#}"
                );
                None
            }
        }
    }

    /// Scopes whose thread has gone, as a panic there ends it.
    #[cfg(test)]
    pub fn gone_already() -> Scopes {
        let (asks, _) = mpsc::channel();
        let thread = std::thread::spawn(|| {});
        while !thread.is_finished() {
            std::thread::yield_now();
        }
        Scopes { asks, thread: Some(thread) }
    }

    /// Whether the thread that makes scopes has gone, as a panic there ends
    /// it: none are made from then on.
    pub fn gone(&self) -> bool {
        self.thread.as_ref().is_none_or(std::thread::JoinHandle::is_finished)
    }

    /// Asks for terminal `id`'s scope, for the process `command` starts for
    /// it, which waits for it before anything it's asked to do from here on,
    /// and doesn't go on when `last` fails.
    pub fn starting(&self, id: &str, command: &mut Command, last: Last) -> io::Result<Starting> {
        let (progress, held) = command.waits(CHILD_WAITS, true)?;
        let (why_write, why) = mpsc::channel();
        let until = Instant::now() + SCOPE_WITHIN;
        let ask = Ask::Starting { id: id.to_string(), held, why: why_write, until, last };
        self.asks.send(ask).map_err(|_| io::Error::other("nothing makes scopes"))?;
        Ok(Starting { why, progress })
    }

    /// Has the service manager stop the first of the scopes `names` that's
    /// there, which ends what runs in it: SIGTERM, then SIGKILL for what
    /// hasn't ended `STOPS_WITHIN` later. Whether one was.
    pub async fn stop(&self, names: Vec<String>) -> bool {
        let (done, stopped) = tokio::sync::oneshot::channel();
        if self.asks.send(Ask::Stopping { names, done }).is_err() {
            return false;
        }
        stopped.await.unwrap_or(false)
    }
}

/// Answers what's asked on `asked`, through `manager`, once it has said on
/// `reached` whether a scope can be made for a child of insulrd's.
fn serve(asked: mpsc::Receiver<Ask>, reached: mpsc::Sender<Result<()>>, mut manager: Manager) {
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(e) => {
            let _ = reached.send(Err(e.into()));
            return;
        }
    };
    let _ = reached.send(runtime.block_on(manager.probe()));
    for ask in asked {
        match ask {
            Ask::Starting { id, held, why, until, last } => {
                let placed = match held.pid(until.saturating_duration_since(Instant::now())) {
                    Said::Pid(pid) => {
                        let names = [units::terminal_scope(&id), units::terminal_scope(&format!("{id}_{pid}"))];
                        let description = units::terminal_description(&id);
                        let pids = [pid];
                        let start = manager.start(&names, &description, &pids);
                        match runtime.block_on(async { tokio::time::timeout_at(until, start).await }) {
                            Ok(placed) => placed.map(|scope| (scope, pid)),
                            Err(_) => Err(anyhow!("the service manager didn't make it in time")),
                        }
                    }
                    // Opening it failed before it got this far, and says
                    // why itself.
                    Said::Nothing => {
                        tracing::debug!("terminal {id}: its process ended before it said its pid");
                        continue;
                    }
                    Said::NotInTime => {
                        tracing::warn!("terminal {id}: its process didn't say its pid in time, so it has no scope");
                        continue;
                    }
                };
                let goes = match placed {
                    Ok((scope, pid)) => {
                        tracing::debug!("terminal {id} in {scope}");
                        last(pid).map_err(|e| why.send(e)).is_ok()
                    }
                    Err(e) => {
                        tracing::warn!("terminal {id} isn't opened, without a scope of its own: {e:#}");
                        let _ = why.send(format!("{e:#}"));
                        false
                    }
                };
                held.answer(goes);
            }
            Ask::Stopping { names, done } => {
                let _ = done.send(runtime.block_on(manager.stop(&names)));
            }
        }
    }
}

/// The user's service manager, over the session bus.
#[derive(Default)]
struct Manager {
    bus: Option<Connection>,
    /// The bus it's on when that isn't the session bus: a test's.
    address: Option<String>,
}

impl Manager {
    /// The session bus, once the service manager is on it.
    async fn bus(&mut self) -> Result<Connection> {
        if let Some(bus) = &self.bus {
            return Ok(bus.clone());
        }
        let connecting = async {
            match &self.address {
                Some(address) => zbus::connection::Builder::address(address.as_str()).build().await,
                None => Connection::session().await,
            }
        };
        let bus = match tokio::time::timeout(ANSWERS_WITHIN, connecting).await {
            Ok(bus) => bus.map_err(|e| anyhow!("no session bus: {e}"))?,
            Err(_) => bail!("the session bus took too long to answer"),
        };
        let owner = bus.call_method(Some(BUS), BUS_PATH, Some(BUS), "GetNameOwner", &(SYSTEMD,));
        match tokio::time::timeout(ANSWERS_WITHIN, owner).await {
            Ok(owner) => owner.map_err(|e| anyhow!("no service manager on the session bus: {e}"))?,
            Err(_) => bail!("the session bus took too long to answer"),
        };
        self.bus = Some(bus.clone());
        Ok(bus)
    }

    /// Forgets the bus when `e` says the connection to it has gone.
    fn failed(&mut self, e: &zbus::Error) {
        if matches!(e, zbus::Error::InputOutput(_)) {
            self.bus = None;
        }
    }

    /// Proves that the service manager can make a scope for a child of
    /// insulrd's and move it there, as each terminal's is made: one for a
    /// child that does nothing, which is stopped again. Over ssh, say, the
    /// service manager may be on the bus and still unable to move
    /// insulrd's children out of the login's session.
    async fn probe(&mut self) -> Result<()> {
        let bus = self.bus().await?;
        let child = Idle::start().context("starting a child to try a scope on")?;
        let name = units::terminal_scope(&format!("insulrd-check_{}", child.pid));
        let description = "Insulr checking that terminals can have scopes";
        let made = tokio::time::timeout(ANSWERS_WITHIN, start_scope(&bus, &name, description, &[child.pid])).await;
        let made = match made {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => {
                self.failed(&e);
                Err(anyhow!("couldn't make {name}: {e}"))
            }
            Err(_) => Err(anyhow!("the service manager took too long to make {name}")),
        };
        if made.is_ok() {
            let until = Instant::now() + PLACED_WITHIN;
            let mut placed = units::is_in(child.pid, &name);
            while !placed && Instant::now() < until {
                tokio::time::sleep(Duration::from_millis(2)).await;
                placed = units::is_in(child.pid, &name);
            }
            let body = (name.as_str(), "replace");
            let stopping = bus.call_method(Some(SYSTEMD), SYSTEMD_PATH, Some(MANAGER), "StopUnit", &body);
            let _ = tokio::time::timeout(ANSWERS_WITHIN, stopping).await;
            if !placed {
                let found = units::cgroup_of(child.pid).unwrap_or_else(|| "no control group it could read".into());
                bail!("{name} was made, but a child of insulrd's wasn't moved there: it's in {found}");
            }
        }
        made
    }

    /// Makes a scope of `pids` by the first of `names` that's free, and
    /// waits until they're in it. Its name, once they are.
    async fn start(&mut self, names: &[String], description: &str, pids: &[i32]) -> Result<String> {
        let bus = self.bus().await?;
        for name in names {
            let started = tokio::time::timeout(ANSWERS_WITHIN, start_scope(&bus, name, description, pids)).await;
            match started {
                Ok(Ok(())) if placed(name, pids).await => return Ok(name.clone()),
                Ok(Ok(())) => bail!("{name} was made, but what runs in it wasn't moved there in time"),
                Ok(Err(e)) if error_is(&e, "org.freedesktop.systemd1.UnitExists") => continue,
                Ok(Err(e)) => {
                    self.failed(&e);
                    bail!("couldn't make {name}: {e}");
                }
                Err(_) => bail!("the service manager took too long to make {name}"),
            }
        }
        bail!("{} are taken", names.join(" and "))
    }

    async fn stop(&mut self, names: &[String]) -> bool {
        let bus = match self.bus().await {
            Ok(bus) => bus,
            Err(e) => return warned(names, format!("{e:#}")),
        };
        for name in names {
            let body = (name.as_str(), "replace");
            let stopping = bus.call_method(Some(SYSTEMD), SYSTEMD_PATH, Some(MANAGER), "StopUnit", &body);
            match tokio::time::timeout(ANSWERS_WITHIN, stopping).await {
                Ok(Ok(_)) => return true,
                Ok(Err(e)) if error_is(&e, "org.freedesktop.systemd1.NoSuchUnit") => continue,
                Ok(Err(e)) => {
                    self.failed(&e);
                    return warned(names, e.to_string());
                }
                Err(_) => return warned(names, "the service manager took too long to answer".into()),
            }
        }
        false
    }
}

/// Says the scope that's one of `names` wasn't stopped, and why.
fn warned(names: &[String], why: String) -> bool {
    tracing::warn!("couldn't stop {}: {why}", names.join(" or "));
    false
}

async fn start_scope(bus: &Connection, name: &str, description: &str, pids: &[i32]) -> zbus::Result<()> {
    let pids: Vec<u32> = pids.iter().map(|pid| *pid as u32).collect();
    let properties: Vec<(&str, Variant<'_>)> = vec![
        ("Description", description.into()),
        ("Slice", units::SLICE.into()),
        ("PIDs", pids.into()),
        // A program the kernel kills for want of memory leaves the rest of
        // the terminal running, its shell among it, as on any terminal.
        ("OOMPolicy", "continue".into()),
        // Stopping it, as closing the terminal does, kills what's still
        // there this long after asking it to end.
        ("TimeoutStopUSec", (STOPS_WITHIN.as_micros() as u64).into()),
    ];
    let auxiliary: Vec<(&str, Vec<(&str, Variant<'_>)>)> = Vec::new();
    let body = (name, "fail", properties, auxiliary);
    bus.call_method(Some(SYSTEMD), SYSTEMD_PATH, Some(MANAGER), "StartTransientUnit", &body).await?;
    Ok(())
}

/// Waits until each of `pids` is in `unit`, or has ended, for
/// `PLACED_WITHIN` at most. Whether they all were.
async fn placed(unit: &str, pids: &[i32]) -> bool {
    let until = Instant::now() + PLACED_WITHIN;
    loop {
        if pids.iter().all(|pid| units::is_in(*pid, unit) || units::cgroup_of(*pid).is_none()) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

fn error_is(error: &zbus::Error, name: &str) -> bool {
    matches!(error, zbus::Error::MethodError(error, _, _) if error.as_str() == name)
}
/// A child of insulrd's that does nothing until it's dropped, for `probe`.
struct Idle {
    pid: i32,
    /// What it waits on to end: closed, it exits.
    holds: Option<io::PipeWriter>,
}

impl Idle {
    fn start() -> io::Result<Idle> {
        let (waits, holds) = io::pipe()?;
        // SAFETY: a copy of this one thread, which until it exits only does
        // what's safe in one: it closes a pipe's end and reads the other,
        // with system calls alone, and takes no lock and no memory.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(io::Error::last_os_error());
        }
        if pid == 0 {
            drop(holds);
            let _ = retry_on_intr(|| rustix::io::read(&waits, &mut [0u8]));
            // SAFETY: ends this process at once, running nothing the one
            // it's a copy of set to run as it exits.
            unsafe { libc::_exit(0) };
        }
        Ok(Idle { pid, holds: Some(holds) })
    }
}

impl Drop for Idle {
    fn drop(&mut self) {
        drop(self.holds.take());
        let _ = waitpid(Pid::from_raw(self.pid), WaitOptions::empty());
    }
}

/// Taken to read by a test whose processes hold what the tests have open
/// for a while between fork and exec, as one waiting for its scope does,
/// and to write by one that needs an end of a pipe closed in every process.
#[cfg(test)]
pub static LINGERING: std::sync::RwLock<()> = std::sync::RwLock::new(());

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt;
    use std::sync::PoisonError;

    use super::*;

    const SOON: Duration = Duration::from_secs(2);

    /// A process about to start for a terminal, which waits `within` at
    /// most, and what the thread has of it: its other end, and where it
    /// says what went wrong.
    fn about_to_start(within: Duration) -> (Command, Starting, Held, mpsc::Sender<String>) {
        let mut command = Command::new("true");
        let (progress, held) = command.waits(within, true).unwrap();
        let (why_write, why) = mpsc::channel();
        (command, Starting { why, progress }, held, why_write)
    }

    /// A process waiting for its scope starts once it's told to go on, and
    /// doesn't when told not to, or when nothing tells it, here within
    /// 300 ms: it holds the other tests' terminals open while it waits.
    /// One that's told may wait far longer than any machine takes to tell
    /// it, so that taking as long means it didn't hear.
    #[test]
    fn a_starting_process_waits_to_be_told() {
        const LONG: Duration = Duration::from_secs(30);
        let _lingering = LINGERING.read().unwrap_or_else(PoisonError::into_inner);
        for (told, within) in [(Some(true), LONG), (Some(false), LONG), (None, Duration::from_millis(300))] {
            let (mut command, starting, held, why_write) = about_to_start(within);
            let answer = std::thread::spawn(move || {
                let said = held.pid(LONG);
                if let Some(goes) = told {
                    if !goes {
                        why_write.send("it's not to be".to_string()).unwrap();
                    }
                    held.answer(goes);
                }
                // Dropped, `held` would tell it not to go on.
                (matches!(said, Said::Pid(_)).then_some(said), held)
            });
            let began = std::time::Instant::now();
            let spawned = command.spawn();
            let took = began.elapsed();
            let (said, _held) = answer.join().unwrap();
            assert_eq!(took < within, told.is_some(), "told {told:?}, it took {took:?}");
            match (told, spawned) {
                (Some(true), Ok(mut child)) => {
                    assert!(child.wait().unwrap().success());
                    assert_eq!(said, Some(Said::Pid(child.id() as i32)));
                    assert_eq!(starting.progress.reached(), Reached::WentOn);
                }
                (Some(_), Err(e)) => {
                    assert_eq!(starting.why(&e).as_deref(), Some("it's not to be"));
                    assert!(said.is_some());
                }
                (None, Err(e)) => {
                    assert_eq!(starting.why(&e).as_deref(), Some("the service manager didn't make it in time"));
                    assert!(said.is_some());
                }
                (told, spawned) => {
                    panic!("told {told:?}, it {}", if spawned.is_ok() { "started" } else { "didn't start" })
                }
            }
        }
    }

    /// With nothing to hear its pid, as when the thread making scopes has
    /// gone, the process doesn't start.
    #[test]
    fn a_process_nothing_listens_to_doesnt_start() {
        let (mut command, starting, held, _why) = about_to_start(SOON);
        drop(held);
        let e = command.spawn().unwrap_err();
        assert_eq!(e.raw_os_error(), Some(libc::EPIPE));
        assert!(starting.why(&e).unwrap().starts_with("nothing makes scopes: "), "{:?}", starting.why(&e));
    }

    /// What fails before the process says its pid, or after it's told to go
    /// on, isn't for want of its scope: it's said as it is, and the thread
    /// isn't left waiting for a pid that won't come.
    #[test]
    fn what_fails_around_the_wait_is_its_own() {
        let _alone = LINGERING.write().unwrap_or_else(PoisonError::into_inner);
        // before, as having no terminal to be its own, or chdir would
        let mut command = Command::new("true");
        command.stdin(std::process::Stdio::null()).own_terminal();
        let (progress, held) = command.waits(SOON, true).unwrap();
        let starting = Starting { why: mpsc::channel().1, progress };
        let e = command.spawn().unwrap_err();
        assert_eq!((starting.progress.reached(), starting.why(&e)), (Reached::Nothing, None));
        drop(command);
        let began = std::time::Instant::now();
        assert_eq!(held.pid(SOON), Said::Nothing);
        assert!(began.elapsed() < Duration::from_millis(500));

        // after, as exec's own ETIMEDOUT on a soft NFS mount would
        let (mut command, starting, held, _why) = about_to_start(SOON);
        // SAFETY: only makes an error of its number.
        unsafe {
            command.pre_exec(|| Err(io::Error::from_raw_os_error(libc::ETIMEDOUT)));
        }
        let answer = std::thread::spawn(move || {
            let said = held.pid(SOON);
            held.answer(true);
            matches!(said, Said::Pid(_))
        });
        let e = command.spawn().unwrap_err();
        assert!(answer.join().unwrap());
        assert_eq!(e.raw_os_error(), Some(libc::ETIMEDOUT));
        assert_eq!((starting.progress.reached(), starting.why(&e)), (Reached::WentOn, None));
    }

    /// A process that asks for its scope is told, and the thread that makes
    /// them goes on to the next: here with no service manager to reach, so
    /// that nothing of the user's is touched, it's told not to start, and
    /// why. A thread that panicked tells nothing more, and the first
    /// process would be told only that the service manager didn't make it.
    #[test]
    fn the_thread_answers_each_process_that_asks() {
        let _lingering = LINGERING.read().unwrap_or_else(PoisonError::into_inner);
        let nowhere = Manager { address: Some("unix:path=/nonexistent/insulr-test-bus".into()), ..Manager::default() };
        let scopes = Scopes::start_with(true, nowhere).unwrap();
        for id in ["t-scope-1", "t-scope-2"] {
            let mut command = Command::new("true");
            let starting = scopes.starting(id, &mut command, Box::new(|_| Ok(()))).unwrap();
            let e = command.spawn().unwrap_err();
            let why = starting.why(&e).unwrap_or_default();
            assert!(why.starts_with("no session bus: "), "{id}: {why:?}");
        }
        assert!(!scopes.gone());
        drop(scopes.asks);
        scopes.thread.unwrap().join().unwrap();
    }

    /// A pid that isn't said by the time the scope was to be made is given
    /// up on.
    #[test]
    fn a_pid_not_said_in_time_is_given_up_on() {
        let (_command, _starting, held, _why) = about_to_start(SOON);
        let began = std::time::Instant::now();
        assert_eq!(held.pid(Duration::from_millis(50)), Said::NotInTime);
        assert!(began.elapsed() < Duration::from_millis(500));
    }
}
