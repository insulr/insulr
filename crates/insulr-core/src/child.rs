//! What a process Insulr starts does between fork and exec, before it runs
//! its program.
//!
//! It's a copy of one thread of its starter then, in which whatever lock
//! another thread held stays held, so that nothing may lock or allocate:
//! `CommandExt::pre_exec` is unsafe for that. What `Starts` has it do is
//! system calls alone, so what starts a program with these needs no unsafe
//! code of its own. They're done in the order they're asked for.

use std::io::{self, Read};
use std::net::Shutdown;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, FdFlags, fcntl_getfd, fcntl_setfd, retry_on_intr};
use rustix::net::{RecvFlags, SendFlags, recv, send};
use rustix::process::{Resource, Rlimit, Signal, getpid, getrlimit, ioctl_tiocsctty, setrlimit, setsid};

use crate::signals;

/// Has this process sent SIGTERM once the one that started it has gone.
pub fn end_with_parent() {
    let _ = rustix::process::set_parent_process_death_signal(Some(Signal::TERM));
}

/// Has this process lead a process group of its own, so that what it
/// starts can be ended with it.
pub fn lead_group() {
    let _ = rustix::process::setpgid(None, None);
}

/// How many files the app and a keeper can have open. Each window of a
/// program in a pane takes 10 to 40, and most systems start a process with
/// room for 1024.
pub const FILES: u64 = 16_384;

/// The limit on open files this process started with, once it has raised
/// its own.
static STARTING_FILES: OnceLock<Rlimit> = OnceLock::new();

/// Raises this process's limit on open files to `most`, or as near as it
/// may. The programs it starts for the user get the old one back (see
/// `lower_file_limit`): one using `select` breaks on more.
pub fn raise_file_limit(most: u64) {
    let limit = getrlimit(Resource::Nofile);
    let most = limit.maximum.map_or(most, |maximum| maximum.min(most));
    if limit.current.is_none_or(|current| current >= most) {
        return;
    }
    if setrlimit(Resource::Nofile, Rlimit { current: Some(most), ..limit }).is_ok() {
        let _ = STARTING_FILES.set(limit);
    }
}

/// Gives this process, just forked, the limit on open files its starter
/// had before it raised it.
pub fn lower_file_limit() {
    if let Some(limit) = STARTING_FILES.get() {
        let _ = setrlimit(Resource::Nofile, *limit);
    }
}

/// Whether `fd` has a number that a program can have a file open by once
/// it's started with the limit this process had before it raised it.
pub fn within_starting_limit(fd: &impl AsRawFd) -> bool {
    let limit = STARTING_FILES.get().and_then(|limit| limit.current);
    limit.is_none_or(|limit| u64::try_from(fd.as_raw_fd()).is_ok_and(|fd| fd < limit))
}

/// How a program is started.
pub trait Starts {
    /// In a session of its own, so that the terminal its starter runs in
    /// closing doesn't hang it up.
    fn own_session(&mut self) -> &mut Self;

    /// In a session of its own, whose controlling terminal is the one it
    /// gets as its standard input, as a terminal's shell is.
    fn own_terminal(&mut self) -> &mut Self;

    /// With no signal blocked, whichever its starter blocks.
    fn takes_signals(&mut self) -> &mut Self;

    /// Told to end once its starter has gone.
    fn ends_with_parent(&mut self) -> &mut Self;

    /// With `fd` open, by the number it has here. It's closed here with
    /// the command.
    fn passes(&mut self, fd: OwnedFd) -> &mut Self;

    /// With the limit on open files its starter had before it raised it.
    fn lowers_file_limit(&mut self) -> &mut Self;

    /// Writing no file to more than `most` bytes, nor what it starts:
    /// writing more fails.
    fn limits_written(&mut self, most: u64) -> &mut Self;

    /// Once it has said its pid here and been let go on, which it waits
    /// for no longer than `within`, for what has to be done to a process
    /// before it runs anything. When it isn't let, or hears nothing, it
    /// doesn't start if it `must` be, and goes on if not.
    ///
    /// Until it goes on it holds what its starter had open, as any process
    /// between fork and exec does. It can't close those early: one of them
    /// is the pipe that tells `Command::spawn` whether exec failed.
    fn waits(&mut self, within: Duration, must: bool) -> io::Result<(Progress, Held)>;
}

impl Starts for Command {
    fn own_session(&mut self) -> &mut Command {
        // SAFETY: one system call.
        unsafe {
            self.pre_exec(|| {
                // It only fails for one that leads a group already.
                let _ = setsid();
                Ok(())
            })
        }
    }

    fn own_terminal(&mut self) -> &mut Command {
        // SAFETY: two system calls, and an error made of its number alone
        // doesn't allocate. The process has its standard input by now.
        unsafe {
            self.pre_exec(|| {
                setsid()?;
                ioctl_tiocsctty(rustix::stdio::stdin())?;
                Ok(())
            })
        }
    }

    fn takes_signals(&mut self) -> &mut Command {
        // SAFETY: `unblock_all` makes one system call, on a set it has on
        // its stack.
        unsafe {
            self.pre_exec(|| {
                signals::unblock_all();
                Ok(())
            })
        }
    }

    fn ends_with_parent(&mut self) -> &mut Command {
        // SAFETY: one system call.
        unsafe {
            self.pre_exec(|| {
                end_with_parent();
                Ok(())
            })
        }
    }

    fn passes(&mut self, fd: OwnedFd) -> &mut Command {
        // SAFETY: two system calls.
        unsafe {
            self.pre_exec(move || {
                let flags = fcntl_getfd(fd.as_fd())?;
                fcntl_setfd(fd.as_fd(), flags - FdFlags::CLOEXEC)?;
                Ok(())
            })
        }
    }

    fn lowers_file_limit(&mut self) -> &mut Command {
        // SAFETY: one system call, and no lock to read what's set once.
        unsafe {
            self.pre_exec(|| {
                lower_file_limit();
                Ok(())
            })
        }
    }

    fn limits_written(&mut self, most: u64) -> &mut Command {
        let limit = Rlimit { current: Some(most), maximum: Some(most) };
        // SAFETY: two system calls.
        unsafe {
            self.pre_exec(move || {
                // It would end what writes more, in place of the error.
                signals::ignore(Signal::XFSZ);
                let _ = setrlimit(Resource::Fsize, limit);
                Ok(())
            })
        }
    }

    fn waits(&mut self, within: Duration, must: bool) -> io::Result<(Progress, Held)> {
        let (held, socket) = UnixStream::pair()?;
        let (progress, says) = UnixStream::pair()?;
        let within = Timespec::try_from(within).map_err(|_| Errno::INVAL)?;
        let waiting = Waiting { socket, says, within };
        // SAFETY: `Waiting::wait` makes system calls alone, and an error
        // made of its number doesn't allocate. What it has is let go of
        // here, with the command.
        unsafe {
            self.pre_exec(move || match waiting.wait() {
                Err(e) if must => Err(e.into()),
                _ => Ok(()),
            });
        }
        Ok((Progress(progress), Held(held)))
    }
}

/// How far a process that `waits` got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reached {
    /// Not to saying its pid: what failed, if anything did, was before.
    Nothing,
    /// It said its pid and waits.
    Waits,
    /// It was let go on: what failed, if anything did, was after.
    WentOn,
    /// It was told not to go on, or what would have told it has gone.
    Stayed,
    /// It heard nothing in time.
    Untold,
    /// It couldn't say its pid, as nothing listens.
    CouldntSay,
    /// Waiting failed.
    CouldntWait,
}

impl Reached {
    const ALL: [Reached; 7] = [
        Reached::Nothing,
        Reached::Waits,
        Reached::WentOn,
        Reached::Stayed,
        Reached::Untold,
        Reached::CouldntSay,
        Reached::CouldntWait,
    ];
}

/// What a process that waits is told to go on, and what it's told not to.
const GO: u8 = b'y';
const STAY: u8 = b'n';

/// What a process that waits has, in its starter until it's forked.
struct Waiting {
    /// Where it says its pid, and is told whether to go on.
    socket: UnixStream,
    /// Where it says how far it got, a byte for each step.
    says: UnixStream,
    within: Timespec,
}

impl Waiting {
    fn wait(&self) -> Result<(), Errno> {
        let pid = getpid().as_raw_pid().to_ne_bytes();
        // Its SIGPIPE is back to its default by now, and would end this
        // without a word, which `spawn` would take for a start.
        match send(&self.socket, &pid, SendFlags::NOSIGNAL) {
            Ok(said) if said == pid.len() => self.reached(Reached::Waits),
            said => {
                self.reached(Reached::CouldntSay);
                return Err(said.err().unwrap_or(Errno::PIPE));
            }
        }
        match retry_on_intr(|| poll(&mut [PollFd::new(&self.socket, PollFlags::IN)], Some(&self.within))) {
            Ok(0) => {
                self.reached(Reached::Untold);
                return Err(Errno::TIMEDOUT);
            }
            Ok(_) => {}
            Err(e) => {
                self.reached(Reached::CouldntWait);
                return Err(e);
            }
        }
        let mut told = [STAY];
        if rustix::io::read(&self.socket, &mut told) == Ok(1) && told == [GO] {
            self.reached(Reached::WentOn);
            return Ok(());
        }
        self.reached(Reached::Stayed);
        Err(Errno::CANCELED)
    }

    fn reached(&self, reached: Reached) {
        let _ = send(&self.says, &[reached as u8], SendFlags::NOSIGNAL | SendFlags::DONTWAIT);
    }
}

/// How far a process that `waits` has got, for its starter to look at once
/// it has started or failed to.
pub struct Progress(UnixStream);

impl Progress {
    pub fn reached(&self) -> Reached {
        let mut steps = [0; Reached::ALL.len()];
        let (_, said) = recv(&self.0, &mut steps, RecvFlags::PEEK | RecvFlags::DONTWAIT).unwrap_or_default();
        steps[..said].last().map_or(Reached::Nothing, |last| Reached::ALL[*last as usize])
    }
}

/// The other end of a process that `waits`: what it says its pid to, and
/// what lets it go on. Dropped, it isn't let.
pub struct Held(UnixStream);

/// What a process that waits said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    Pid(i32),
    /// It went without a word, as one that failed before it got there.
    Nothing,
    /// Nothing in time.
    NotInTime,
}

impl Held {
    /// The process's pid, once it has said it, waiting no longer than
    /// `within`.
    pub fn pid(&self, within: Duration) -> Said {
        match crate::fds::wait_readable(&self.0, Some(within)) {
            Ok(true) => {}
            _ => return Said::NotInTime,
        }
        let mut pid = [0; 4];
        match (&self.0).read_exact(&mut pid) {
            Ok(()) => Said::Pid(i32::from_ne_bytes(pid)),
            Err(_) => Said::Nothing,
        }
    }

    /// Tells the process whether to go on.
    pub fn answer(&self, goes: bool) {
        let _ = send(&self.0, &[if goes { GO } else { STAY }], SendFlags::NOSIGNAL);
    }
}

impl Drop for Held {
    /// Closing it alone would leave the process waiting: forked from its
    /// starter, it has a copy of this end too.
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;
    use std::process::Stdio;
    use std::time::Instant;

    use super::*;

    /// Writes `script` to `path`, for a test to run. Another process does,
    /// as one that another test starts meanwhile holds what this one has
    /// open for writing until its exec, and such a file can't be run. It's
    /// a new file even when `path` is there, which this one may have
    /// written.
    pub(crate) fn write_script(path: &Path, script: &str) {
        let write = r#"printf %s "$1" > "$0.new" && chmod +x "$0.new" && mv -f "$0.new" "$0""#;
        assert!(Command::new("sh").args(["-c", write]).arg(path).arg(script).status().unwrap().success());
    }

    /// What sh prints as it runs `script`, started as `with` has it.
    fn says(script: &str, with: impl FnOnce(&mut Command) -> &mut Command) -> String {
        let mut command = Command::new("sh");
        command.args(["-c", script]).stdin(Stdio::null());
        with(&mut command);
        String::from_utf8(command.output().unwrap().stdout).unwrap().trim().to_string()
    }

    #[test]
    fn a_program_is_started_as_asked() {
        // The session is the sixth field, and its leader the process.
        let session = "read -r pid _ _ _ _ session _ < /proc/self/stat; [ $session = $$ ] && echo own || echo ours";
        assert_eq!(says(session, |command| command), "ours");
        assert_eq!(says(session, |command| command.own_session()), "own");

        // More than it may write fails, and doesn't end it.
        let file = std::env::temp_dir().join(format!("insulr-written-{}", std::process::id()));
        let writes =
            format!("f='{}'; head -c 5000 /dev/zero 2>/dev/null > \"$f\"; echo $? $(wc -c < \"$f\")", file.display());
        assert_eq!(says(&writes, |command| command.limits_written(1000)), "1 1000");
        assert_eq!(says(&writes, |command| command), "0 5000");
        std::fs::remove_file(file).unwrap();

        // exec, as dash lets every signal through to what it starts.
        let blocked = "exec grep SigBlk /proc/self/status";
        std::thread::spawn(move || {
            signals::block(&[Signal::TERM]);
            assert!(says(blocked, |command| command).ends_with("4000"));
            assert!(says(blocked, |command| command.takes_signals()).ends_with("0000"));
        })
        .join()
        .unwrap();
    }

    // The other tests here have far fewer files open than any of these.
    #[test]
    fn a_program_gets_the_file_limit_its_starter_had() {
        let ours = getrlimit(Resource::Nofile);
        let limit = || getrlimit(Resource::Nofile).current;
        let started = Rlimit { current: Some(500), ..ours };
        setrlimit(Resource::Nofile, started).unwrap();
        raise_file_limit(400);
        assert_eq!(limit(), Some(500));
        raise_file_limit(600);
        assert_eq!(limit(), Some(600));
        assert_eq!(says("ulimit -Sn", |command| command), "600");
        assert_eq!(says("ulimit -Sn", |command| command.lowers_file_limit()), "500");
        let file = std::fs::File::open("/dev/null").unwrap();
        assert!(within_starting_limit(&file));
        assert!(!within_starting_limit(&rustix::io::fcntl_dupfd_cloexec(&file, 500).unwrap()));
        raise_file_limit(u64::MAX);
        assert_eq!(limit(), ours.maximum);
        assert_eq!(says("ulimit -Sn", |command| command.lowers_file_limit()), "500");
        setrlimit(Resource::Nofile, ours).unwrap();
    }

    /// Longer than any machine takes to start a program and tell it
    /// something, so that taking as long means it didn't hear.
    const SOON: Duration = Duration::from_secs(30);

    /// Starts `true` as one that waits, `within` at most, with `answer`
    /// given its other end, and says how that went and how far it got.
    /// What `answer` returns of that end is held on to until then, as
    /// dropped it tells the program not to go on. That's done after `SOON`
    /// all the same, for one that would otherwise wait for good.
    fn waited(
        must: bool,
        within: Duration,
        answer: impl FnOnce(Held) -> Option<Held> + Send + 'static,
    ) -> (io::Result<Option<i32>>, Reached, Duration) {
        let mut command = Command::new("true");
        let (progress, held) = command.waits(within, must).unwrap();
        assert_eq!(progress.reached(), Reached::Nothing);
        let (over, until) = std::sync::mpsc::channel::<()>();
        let answer = std::thread::spawn(move || {
            let _held = answer(held);
            let _ = until.recv_timeout(SOON);
        });
        let began = Instant::now();
        let ended = command.spawn().map(|mut child| child.wait().unwrap().code());
        let took = began.elapsed();
        drop(over);
        answer.join().unwrap();
        (ended, progress.reached(), took)
    }

    #[test]
    fn a_program_waits_to_be_let_go_on() {
        for must in [true, false] {
            let (ended, reached, took) = waited(must, SOON, |held| {
                assert!(matches!(held.pid(SOON), Said::Pid(pid) if pid > 1));
                std::thread::sleep(Duration::from_millis(50));
                held.answer(true);
                Some(held)
            });
            assert_eq!((ended.unwrap(), reached), (Some(0), Reached::WentOn));
            assert!(took >= Duration::from_millis(50), "{took:?}");
        }
    }

    #[test]
    fn a_program_that_isnt_let_starts_only_if_it_neednt_be() {
        type Answer = fn(Held) -> Option<Held>;
        let stays: Answer = |held| {
            held.pid(SOON);
            held.answer(false);
            Some(held)
        };
        let says_nothing: Answer = |held| {
            held.pid(SOON);
            Some(held)
        };
        let goes: Answer = |held| {
            held.pid(SOON);
            None
        };
        let short = Duration::from_millis(300);
        for (answer, within, reached, error) in [
            (stays, SOON, Reached::Stayed, Errno::CANCELED),
            (says_nothing, short, Reached::Untold, Errno::TIMEDOUT),
            (goes, SOON, Reached::Stayed, Errno::CANCELED),
        ] {
            let (ended, got, took) = waited(true, within, answer);
            assert_eq!(took >= within, reached == Reached::Untold, "{took:?}");
            assert_eq!((ended.unwrap_err().raw_os_error(), got), (Some(error.raw_os_error()), reached));
            let (ended, got, _) = waited(false, within, answer);
            assert_eq!((ended.unwrap(), got), (Some(0), reached));
        }
    }

    /// Rather than being killed by SIGPIPE after `spawn` took it for
    /// started.
    #[test]
    fn a_program_nothing_listens_to_doesnt_wait() {
        for must in [true, false] {
            let mut command = Command::new("true");
            let (progress, held) = command.waits(SOON, must).unwrap();
            drop(held);
            let began = Instant::now();
            let ended = command.spawn().map(|mut child| child.wait().unwrap().code());
            assert_eq!(progress.reached(), Reached::CouldntSay);
            assert!(began.elapsed() < SOON);
            match must {
                true => assert_eq!(ended.unwrap_err().raw_os_error(), Some(Errno::PIPE.raw_os_error())),
                false => assert_eq!(ended.unwrap(), Some(0)),
            }
        }
    }

    /// Told apart from one that failed as it waited: what fails before is
    /// known by nothing having been said, and what fails after by having
    /// been let go on, whatever the error.
    #[test]
    fn what_fails_around_the_wait_is_told_apart() {
        let mut command = Command::new("/nonexistent/program");
        let (progress, held) = command.waits(SOON, true).unwrap();
        let answer = std::thread::spawn(move || {
            held.pid(SOON);
            held.answer(true);
        });
        assert_eq!(command.spawn().unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(progress.reached(), Reached::WentOn);
        answer.join().unwrap();

        let mut command = Command::new("true");
        // It has no terminal as its standard input to be its own.
        command.stdin(Stdio::null()).own_terminal();
        let (progress, held) = command.waits(SOON, true).unwrap();
        command.spawn().unwrap_err();
        assert_eq!(progress.reached(), Reached::Nothing);
        drop(command);
        assert_eq!(held.pid(SOON), Said::Nothing);
    }

    #[test]
    fn a_descriptor_is_passed_on_by_its_number() {
        let (mut ours, theirs) = UnixStream::pair().unwrap();
        let theirs = OwnedFd::from(theirs);
        let number = theirs.as_raw_fd();
        // dash takes one digit for a descriptor, and /proc any number.
        let script = format!("[ -S /proc/self/fd/{number} ] && echo there || echo gone");
        assert_eq!(says(&script, |command| command), "gone");
        assert_eq!(says(&script, |command| command.passes(theirs)), "there");
        // closed here with the command
        assert_eq!(ours.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn a_program_ends_with_its_starter() {
        // The one started here starts another, says its pid, and goes.
        let (pid_read, pid_write) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            // The kernel counts the thread that started it as its parent.
            let child = Command::new("sleep").arg("60").ends_with_parent().spawn().unwrap();
            rustix::io::write(&pid_write, &child.id().to_ne_bytes()).unwrap();
            std::mem::forget(child);
        })
        .join()
        .unwrap();
        let mut pid = [0; 4];
        (&pid_read).read_exact(&mut pid).unwrap();
        let pid = rustix::process::Pid::from_raw(i32::from_ne_bytes(pid)).unwrap();
        let (_, status) = rustix::process::waitpid(Some(pid), rustix::process::WaitOptions::empty()).unwrap().unwrap();
        assert_eq!(status.terminating_signal(), Some(libc::SIGTERM));
    }
}
