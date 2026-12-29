//! Signals: the ones a process holds back to read from a descriptor or
//! wait for, and the ones it sends. The standard library has neither, and
//! rustix leaves which signals a thread takes to the C library, which has
//! some of its own.

use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, FromRawFd, OwnedFd};

pub use rustix::process::Signal;
use rustix::process::{Pid, kill_process, kill_process_group, test_kill_process, test_kill_process_group};

fn set_of(signals: &[Signal]) -> libc::sigset_t {
    let mut set = MaybeUninit::uninit();
    // SAFETY: `sigemptyset` fills in the whole set, and each number added
    // to it is a signal's.
    unsafe {
        libc::sigemptyset(set.as_mut_ptr());
        for signal in signals {
            libc::sigaddset(set.as_mut_ptr(), signal.as_raw());
        }
        set.assume_init()
    }
}

fn change_mask(how: libc::c_int, signals: &[Signal]) {
    let set = set_of(signals);
    // SAFETY: the set lives through the call, and only which signals this
    // thread takes changes.
    unsafe { libc::pthread_sigmask(how, &set, std::ptr::null_mut()) };
}

/// Holds back `signals` from this thread and those it starts from now on.
pub fn block(signals: &[Signal]) {
    change_mask(libc::SIG_BLOCK, signals);
}

/// Has this thread take every signal again. For a program started by a
/// process that blocks some to read them from a descriptor, between fork
/// and exec, where this is safe to call: it would have them blocked too,
/// and not end when told to.
pub fn unblock_all() {
    change_mask(libc::SIG_SETMASK, &[]);
}

/// Has `signal` do what it does by default.
pub fn restore(signal: Signal) {
    // SAFETY: no handler is installed, so nothing runs when it comes.
    unsafe { libc::signal(signal.as_raw(), libc::SIG_DFL) };
}

/// Has `signal` do nothing.
pub fn ignore(signal: Signal) {
    // SAFETY: as in `restore`.
    unsafe { libc::signal(signal.as_raw(), libc::SIG_IGN) };
}

/// Ends this process with signal number `signal`, as one that signal
/// ended, which is how whoever started it reads that. It leaves no core.
/// Only returns when the signal doesn't end a process.
pub fn end_by(signal: i32) {
    let _ = rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable);
    let none = rustix::process::Rlimit { current: Some(0), maximum: Some(0) };
    let _ = rustix::process::setrlimit(rustix::process::Resource::Core, none);
    let mut set = set_of(&[]);
    // SAFETY: the set is filled in, and lives through the calls. One that
    // `signal` isn't a number of fails and changes nothing.
    unsafe {
        libc::sigaddset(&mut set, signal);
        libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

/// Signals held back from this process and read from a descriptor instead,
/// which is readable once one has come.
pub struct Signals(OwnedFd);

impl Signals {
    /// Holds back `signals` as `block` does, so make it before any other
    /// thread starts, or one of those may be ended by them.
    pub fn new(signals: &[Signal]) -> io::Result<Signals> {
        let set = set_of(signals);
        // SAFETY: the set lives through the call.
        let fd = unsafe { libc::signalfd(-1, &set, libc::SFD_NONBLOCK | libc::SFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // Once there's something to read them from, or they'd be lost.
        block(signals);
        // SAFETY: a new descriptor, which nothing else has.
        Ok(Signals(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    /// The next signal that has come, if one has.
    pub fn next(&self) -> Option<Signal> {
        let mut info = [0; size_of::<libc::signalfd_siginfo>()];
        let read = rustix::io::read(&self.0, &mut info).ok()?;
        // Its number comes first.
        let (number, _) = info.split_first_chunk()?;
        if read == info.len() { Signal::from_named_raw(i32::from_ne_bytes(*number)) } else { None }
    }

    /// Waits for the next signal.
    pub fn wait(&self) -> io::Result<Signal> {
        loop {
            if let Some(signal) = self.next() {
                return Ok(signal);
            }
            crate::fds::wait_readable(self, None)?;
        }
    }
}

impl AsFd for Signals {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

/// `pid`, when it's a process's: 0 and less mean several of them to what
/// takes one.
fn process(pid: i32) -> Option<Pid> {
    if pid > 0 { Pid::from_raw(pid) } else { None }
}

/// Sends process `pid` a signal, if it's there.
pub fn send(pid: i32, signal: Signal) {
    if let Some(pid) = process(pid) {
        let _ = kill_process(pid, signal);
    }
}

/// Sends the processes of group `group` a signal, if there are any.
pub fn send_group(group: i32, signal: Signal) {
    if let Some(group) = process(group) {
        let _ = kill_process_group(group, signal);
    }
}

/// The group of process `pid`, and whether it has ended and waits for its
/// parent to ask how. It waits for good where the first process, which
/// takes on those whose parent has gone, never asks, as in many containers.
fn group_and_ended(pid: i32) -> Option<(i32, bool)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // After the name, which can hold anything: the state, the parent, the
    // group, and 15 fields on, the number of threads.
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    // A process whose first thread has ended says the same while others run.
    let ended = matches!(*fields.first()?, "Z" | "X") && matches!(*fields.get(17)?, "0" | "1");
    Some((fields.get(2)?.parse().ok()?, ended))
}

fn has_ended(pid: i32) -> bool {
    group_and_ended(pid).is_some_and(|(_, ended)| ended)
}

/// Whether group `group` has any process that runs.
pub fn group_runs(group: i32) -> bool {
    if process(group).is_none_or(|group| test_kill_process_group(group) == Err(rustix::io::Errno::SRCH)) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir("/proc") else { return true };
    let mut ended = entries
        .flatten()
        .filter_map(|entry| group_and_ended(entry.file_name().to_str()?.parse().ok()?))
        .filter_map(|(of, ended)| (of == group).then_some(ended))
        .peekable();
    // With none to be seen, it's as the signal says.
    ended.peek().is_none() || ended.any(|ended| !ended)
}

/// Whether process `pid` runs, whoever's it is.
pub fn runs(pid: i32) -> bool {
    process(pid).is_some_and(|pid| test_kill_process(pid) != Err(rustix::io::Errno::SRCH)) && !has_ended(pid)
}

/// Whether process `pid` runs and is one you can send signals to, as your
/// own are.
pub fn runs_as_you(pid: i32) -> bool {
    process(pid).is_some_and(|pid| test_kill_process(pid).is_ok()) && !has_ended(pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signal_held_back_is_read() {
        // On a thread of its own, which alone holds it back.
        std::thread::spawn(|| {
            let signals = Signals::new(&[Signal::WINCH, Signal::USR1]).unwrap();
            assert_eq!(signals.next(), None);
            let thread = rustix::thread::gettid();
            // SAFETY: only sends this thread a signal it holds back.
            unsafe { libc::syscall(libc::SYS_tkill, thread.as_raw_nonzero().get(), libc::SIGUSR1) };
            assert_eq!(signals.wait().unwrap(), Signal::USR1);
            assert_eq!(signals.next(), None);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn whether_a_process_runs() {
        let own = std::process::id() as i32;
        assert!(runs(own) && runs_as_you(own));
        assert!(runs(1));
        // The first process is root's, or in a container perhaps yours.
        let first = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/1").unwrap());
        let you = rustix::process::geteuid();
        assert_eq!(runs_as_you(1), you.is_root() || you.as_raw() == first);
        // 0 and less would be this process's group, and every process.
        for none in [0, -1, -own] {
            assert!(!runs(none) && !runs_as_you(none), "{none}");
        }
        use std::os::unix::process::{CommandExt, ExitStatusExt};
        let mut child = std::process::Command::new("sleep").arg("60").process_group(0).spawn().unwrap();
        let pid = child.id() as i32;
        assert!(runs(pid) && runs_as_you(pid) && group_runs(pid));
        send(pid, Signal::TERM);
        // It has ended before anyone asks how.
        let from = std::time::Instant::now();
        while runs(pid) || runs_as_you(pid) || group_runs(pid) {
            assert!(from.elapsed() < std::time::Duration::from_secs(10));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(test_kill_process(process(pid).unwrap()).is_ok());
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
        assert!(!runs(pid) && !group_runs(pid));
    }
}
