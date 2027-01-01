//! What wakes the compositors of a thread: the descriptors they wait on,
//! their timers and the programs they started, all behind one epoll
//! descriptor. Whoever runs the thread waits for that descriptor to be
//! readable and then calls [`Reactor::turn`]: GLib's main loop inside the
//! app, the keeper's own loop in a keeper. Nothing here needs either.
//!
//! A program's end is a `pidfd`, so it's one more descriptor to wait on.
//! The timers share a `timerfd`, made with the reactor: one can be set when
//! the process can open no more files.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::rc::Rc;
use std::time::{Duration, Instant};

use insulr_core::fds::AGAIN;
use rustix::event::{Timespec, epoll};
use rustix::process::{Pid, PidfdFlags, WaitOptions, pidfd_open, waitpid};
use rustix::time::{Itimerspec, TimerfdClockId, TimerfdFlags, TimerfdTimerFlags, timerfd_create, timerfd_settime};
use smithay::reexports::wayland_server::ListeningSocket;
use tracing::warn;

/// Names what was added, to take it away again.
pub type Token = u64;

type Callback = Rc<RefCell<dyn FnMut() -> bool>>;

struct Source {
    /// What has the descriptor, which its callback has too: it stays open
    /// while it's watched.
    watched: Rc<dyn AsFd>,
    callback: Callback,
}

struct Timer {
    at: Instant,
    /// How long after that it's due again.
    every: Option<Duration>,
    callback: Callback,
}

/// A socket that programs connect to, which doesn't block.
pub trait Listens: AsFd + 'static {
    /// The next connection, or `WouldBlock` when none waits.
    fn connection(&self) -> io::Result<UnixStream>;
}

impl Listens for UnixListener {
    fn connection(&self) -> io::Result<UnixStream> {
        self.accept().map(|(stream, _)| stream)
    }
}

impl Listens for ListeningSocket {
    fn connection(&self) -> io::Result<UnixStream> {
        self.accept()?.ok_or_else(|| io::ErrorKind::WouldBlock.into())
    }
}

/// What the timers' descriptor is known by, which is no source's.
const TIMERS: Token = 0;

pub struct Reactor {
    epoll: OwnedFd,
    sources: RefCell<HashMap<Token, Source>>,
    /// Readable once the first of `timers` is due.
    due: OwnedFd,
    timers: RefCell<HashMap<Token, Timer>>,
    next: Cell<Token>,
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<Reactor>>> = const { RefCell::new(None) };
}

/// The thread's reactor, made when first asked for.
pub fn current() -> Rc<Reactor> {
    start().expect("epoll")
}

/// The thread's reactor, made when first asked for, which fails when the
/// process can open no more files.
pub fn start() -> io::Result<Rc<Reactor>> {
    CURRENT.with(|current| {
        let mut current = current.borrow_mut();
        if let Some(reactor) = current.as_ref() {
            return Ok(reactor.clone());
        }
        let reactor = Rc::new(Reactor::new()?);
        *current = Some(reactor.clone());
        Ok(reactor)
    })
}

impl Reactor {
    fn new() -> io::Result<Reactor> {
        let epoll = epoll::create(epoll::CreateFlags::CLOEXEC)?;
        let due = timerfd_create(TimerfdClockId::Monotonic, TimerfdFlags::CLOEXEC | TimerfdFlags::NONBLOCK)?;
        epoll::add(&epoll, &due, epoll::EventData::new_u64(TIMERS), epoll::EventFlags::IN)?;
        Ok(Reactor { epoll, sources: RefCell::default(), due, timers: RefCell::default(), next: Cell::new(1) })
    }

    /// Readable when something waits to be done by `turn`.
    pub fn fd(&self) -> RawFd {
        self.epoll.as_raw_fd()
    }

    fn insert<T: AsFd + 'static>(
        &self,
        watched: T,
        events: epoll::EventFlags,
        mut f: impl FnMut(&T) -> bool + 'static,
    ) -> Token {
        let token = self.next.replace(self.next.get() + 1);
        let watched = Rc::new(watched);
        if let Err(e) = epoll::add(&self.epoll, &watched, epoll::EventData::new_u64(token), events) {
            warn!("can't wait on descriptor {}: {e}", watched.as_fd().as_raw_fd());
        }
        let own = watched.clone();
        let callback = Rc::new(RefCell::new(move || f(&own)));
        self.sources.borrow_mut().insert(token, Source { watched, callback });
        token
    }

    /// Calls `f` with `watched` each time it can be read, has hung up or
    /// failed, until it returns false. The reactor keeps it until then, or
    /// until the watch is removed.
    pub fn watch<T: AsFd + 'static>(&self, watched: T, f: impl FnMut(&T) -> bool + 'static) -> Token {
        self.insert(watched, epoll::EventFlags::IN, f)
    }

    /// Calls `f` with each connection to `listener`, until it returns false.
    /// `who` connects, for the log. While one can't be accepted, which the
    /// log says once, it's tried again every [`AGAIN`].
    pub fn listen(
        self: &Rc<Self>,
        listener: impl Listens,
        who: &'static str,
        mut f: impl FnMut(UnixStream) -> bool + 'static,
    ) -> Token {
        let reactor = Rc::downgrade(self);
        // The one `watch` gives it.
        let token = self.next.get();
        let mut failing = false;
        self.watch(listener, move |listener| {
            loop {
                match listener.connection() {
                    Ok(stream) => {
                        failing = false;
                        if !f(stream) {
                            return false;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return true,
                    Err(e) => {
                        if !std::mem::replace(&mut failing, true) {
                            warn!("accepting {who} failed: {e}");
                        }
                        if let Some(reactor) = reactor.upgrade() {
                            reactor.rest(token);
                        }
                        return true;
                    }
                }
            }
        })
    }

    /// Leaves what `token` watches alone for [`AGAIN`].
    fn rest(self: &Rc<Self>, token: Token) {
        self.wait_for(token, epoll::EventFlags::empty());
        let reactor = Rc::downgrade(self);
        self.after(AGAIN, move || {
            if let Some(reactor) = reactor.upgrade() {
                reactor.wait_for(token, epoll::EventFlags::IN);
            }
        });
    }

    /// Changes what of `token` is waited for, if it's still watched.
    fn wait_for(&self, token: Token, events: epoll::EventFlags) {
        if let Some(source) = self.sources.borrow().get(&token)
            && let Err(e) = epoll::modify(&self.epoll, &source.watched, epoll::EventData::new_u64(token), events)
        {
            warn!("can't wait on descriptor {}: {e}", source.watched.as_fd().as_raw_fd());
        }
    }

    /// Calls `f` each time `fd` can be written, has hung up or failed,
    /// until it returns false. A copy of `fd` is watched, so the same
    /// descriptor can be watched for reading too.
    pub fn watch_writable(&self, fd: &impl AsFd, mut f: impl FnMut() -> bool + 'static) -> Token {
        match fd.as_fd().try_clone_to_owned() {
            Ok(copy) => self.insert(copy, epoll::EventFlags::OUT, move |_| f()),
            Err(e) => {
                warn!("can't wait on descriptor {}: {e}", fd.as_fd().as_raw_fd());
                0
            }
        }
    }

    pub fn remove(&self, token: Token) {
        // Neither is borrowed as what a callback had goes with it, which
        // can remove others.
        let source = self.sources.borrow_mut().remove(&token);
        let timer = self.timers.borrow_mut().remove(&token);
        if let Some(source) = source {
            let _ = epoll::delete(&self.epoll, &source.watched);
        }
        drop(timer);
    }

    fn timer(&self, first: Duration, every: Option<Duration>, f: impl FnMut() -> bool + 'static) -> Token {
        let token = self.next.replace(self.next.get() + 1);
        let now = Instant::now();
        // As good as never, when it's further off than can be said.
        let at = now.checked_add(first).unwrap_or(now + Duration::from_secs(u32::MAX.into()));
        self.timers.borrow_mut().insert(token, Timer { at, every, callback: Rc::new(RefCell::new(f)) });
        self.wait_for_timers();
        token
    }

    /// Has the descriptor of the timers readable once the first is due.
    fn wait_for_timers(&self) {
        let first = self.timers.borrow().values().map(|timer| timer.at).min();
        let zero = Timespec { tv_sec: 0, tv_nsec: 0 };
        let value = first.map_or(zero, |at| {
            // A zero time would disarm it.
            let left = at.saturating_duration_since(Instant::now()).max(Duration::from_nanos(1));
            Timespec::try_from(left).unwrap_or(Timespec { tv_sec: i64::MAX, tv_nsec: 0 })
        });
        let time = Itimerspec { it_interval: zero, it_value: value };
        if let Err(e) = timerfd_settime(&self.due, TimerfdTimerFlags::empty(), &time) {
            warn!("no timers: {e}");
        }
    }

    /// Runs the timers that are due. How many ran.
    fn run_timers(&self) -> usize {
        let _ = rustix::io::read(&self.due, &mut [0; 8]);
        let now = Instant::now();
        let mut due: Vec<(Instant, Token)> =
            self.timers.borrow().iter().filter(|(_, timer)| timer.at <= now).map(|(t, timer)| (timer.at, *t)).collect();
        due.sort();
        let mut ran = 0;
        for (_, token) in due {
            // Not borrowed while it runs: it can add and remove others.
            let callback = {
                let mut timers = self.timers.borrow_mut();
                let Some(timer) = timers.get_mut(&token) else { continue };
                if let Some(every) = timer.every {
                    timer.at = now + every;
                }
                timer.callback.clone()
            };
            let Ok(mut callback) = callback.try_borrow_mut() else { continue };
            ran += 1;
            if !callback() {
                drop(callback);
                self.remove(token);
            }
        }
        self.wait_for_timers();
        ran
    }

    /// Calls `f` once, `after` from now.
    pub fn after(&self, after: Duration, f: impl FnOnce() + 'static) -> Token {
        let mut f = Some(f);
        self.timer(after, None, move || {
            if let Some(f) = f.take() {
                f();
            }
            false
        })
    }

    /// Calls `f` every `interval` until it returns false.
    pub fn every(&self, interval: Duration, f: impl FnMut() -> bool + 'static) -> Token {
        self.timer(interval, Some(interval), f)
    }

    /// Calls `f` with the wait status of child process `pid` once it has
    /// ended, and reaps it.
    pub fn child(self: &Rc<Self>, pid: u32, f: impl FnOnce(i32) + 'static) {
        let Some(pid) = Pid::from_raw(pid as i32) else { return };
        let mut f = Some(f);
        let mut done = move || {
            let status = match waitpid(Some(pid), WaitOptions::NOHANG) {
                Ok(None) => return true,
                Ok(Some((_, status))) => status.as_raw(),
                // Someone else reaped it.
                Err(_) => 0,
            };
            if let Some(f) = f.take() {
                f(status);
            }
            false
        };
        match pidfd_open(pid, PidfdFlags::empty()) {
            Ok(pidfd) => {
                self.watch(pidfd, move |_| done());
            }
            Err(e) => {
                warn!("no pidfd for process {pid} ({e}); looking in on it instead");
                self.every(Duration::from_millis(200), done);
            }
        }
    }

    /// Runs what is ready, after waiting up to `wait` for something to be
    /// (`None` for as long as it takes). How many ran.
    pub fn turn(&self, wait: Option<Duration>) -> usize {
        let nothing = epoll::Event { flags: epoll::EventFlags::empty(), data: epoll::EventData::new_u64(0) };
        let mut events = [nothing; 32];
        let timeout = wait.and_then(|wait| Timespec::try_from(wait).ok());
        let n = epoll::wait(&self.epoll, &mut events, timeout.as_ref()).unwrap_or(0);
        let mut ran = 0;
        for event in &events[..n] {
            let token = event.data.u64();
            if token == TIMERS {
                ran += self.run_timers();
                continue;
            }
            // Not borrowed while it runs: it can add and remove others.
            let Some(callback) = self.sources.borrow().get(&token).map(|s| s.callback.clone()) else { continue };
            let Ok(mut callback) = callback.try_borrow_mut() else { continue };
            ran += 1;
            if !callback() {
                drop(callback);
                self.remove(token);
            }
        }
        ran
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    use super::*;

    #[test]
    fn a_readable_descriptor_runs_its_watch_until_it_says_stop() {
        let reactor = Rc::new(Reactor::new().unwrap());
        let (mut ours, theirs) = UnixStream::pair().unwrap();
        let seen = Rc::new(Cell::new(0));
        let counted = seen.clone();
        reactor.watch(theirs, move |_| {
            counted.set(counted.get() + 1);
            counted.get() < 2
        });
        assert_eq!(reactor.turn(Some(Duration::ZERO)), 0);
        ours.write_all(b"x").unwrap();
        // Never read, so it stays readable: twice, then the watch is gone.
        for _ in 0..4 {
            reactor.turn(Some(Duration::ZERO));
        }
        assert_eq!(seen.get(), 2);
    }

    // In a process of its own, whose limit on open files it changes.
    #[test]
    fn a_connection_waits_while_no_more_files_can_be_opened() {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        if std::env::var_os("INSULR_TEST_FILES").is_none() {
            let mut own = std::process::Command::new(std::env::current_exe().unwrap());
            own.args(["reactor::tests::a_connection_waits_while_no_more_files_can_be_opened", "--exact"]);
            assert!(own.env("INSULR_TEST_FILES", "1").status().unwrap().success());
            return;
        }
        let path = std::env::temp_dir().join(format!("insulr-accept-{}", std::process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(true).unwrap();
        let reactor = Rc::new(Reactor::new().unwrap());
        let taken = Rc::new(RefCell::new(Vec::new()));
        let takes = taken.clone();
        let token = reactor.listen(listener, "a test", move |stream| {
            takes.borrow_mut().push(stream);
            true
        });
        let turns = |reactor: &Rc<Reactor>| {
            let until = Instant::now() + AGAIN * 7 / 2;
            let mut ran = 0;
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                ran += reactor.turn(Some(left));
            }
            ran
        };
        let was = getrlimit(Resource::Nofile);
        let full = || {
            let next = std::fs::File::open("/dev/null").unwrap().as_raw_fd() as u64;
            setrlimit(Resource::Nofile, Rlimit { current: Some(next), ..was }).unwrap();
        };
        let waits = UnixStream::connect(&path).unwrap();
        full();
        // At once, and then after each of three rests.
        let ran = turns(&reactor);
        assert!((2..=7).contains(&ran), "{ran}");
        assert!(taken.borrow().is_empty());
        setrlimit(Resource::Nofile, was).unwrap();
        turns(&reactor);
        assert_eq!(taken.borrow().len(), 1);
        let next = UnixStream::connect(&path).unwrap();
        reactor.turn(Some(Duration::from_secs(5)));
        assert_eq!(taken.borrow().len(), 2);
        // Removed while it rests, it stays so.
        let late = UnixStream::connect(&path).unwrap();
        full();
        reactor.turn(Some(Duration::from_secs(5)));
        reactor.remove(token);
        setrlimit(Resource::Nofile, was).unwrap();
        assert_eq!(turns(&reactor), 1);
        assert_eq!(taken.borrow().len(), 2);
        drop((waits, next, late));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn timers_and_children_are_descriptors_too() {
        let reactor = Rc::new(Reactor::new().unwrap());
        let fired = Rc::new(Cell::new(false));
        let f = fired.clone();
        reactor.after(Duration::from_millis(5), move || f.set(true));
        let child = std::process::Command::new("sh").args(["-c", "exit 3"]).spawn().unwrap();
        let status = Rc::new(Cell::new(None));
        let s = status.clone();
        let pid = child.id();
        std::mem::forget(child);
        reactor.child(pid, move |st| s.set(Some(st)));
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while (!fired.get() || status.get().is_none()) && std::time::Instant::now() < until {
            reactor.turn(Some(Duration::from_millis(50)));
        }
        assert!(fired.get());
        assert_eq!(libc::WEXITSTATUS(status.get().unwrap()), 3);
    }

    // Each in its turn, whatever the order they were set in, and none that
    // was removed.
    #[test]
    fn timers_run_in_turn() {
        let reactor = Rc::new(Reactor::new().unwrap());
        let ran = Rc::new(RefCell::new(Vec::new()));
        let set = |after: u64, name: &'static str| {
            let ran = ran.clone();
            reactor.after(Duration::from_millis(after), move || ran.borrow_mut().push(name))
        };
        set(20, "last");
        set(5, "first");
        reactor.remove(set(10, "removed"));
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(reactor.turn(Some(Duration::from_secs(5))), 2);
        assert_eq!(*ran.borrow(), ["first", "last"]);
        let times = Rc::new(Cell::new(0));
        let count = times.clone();
        reactor.every(Duration::from_millis(5), move || {
            count.set(count.get() + 1);
            count.get() < 3
        });
        for _ in 0..3 {
            assert_eq!(reactor.turn(Some(Duration::from_secs(5))), 1);
        }
        assert_eq!(reactor.turn(Some(Duration::from_millis(20))), 0);
        assert_eq!(times.get(), 3);
    }
}
