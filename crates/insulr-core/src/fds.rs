//! What the standard library has no way to ask of a descriptor.

use std::io;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, Timespec, poll};

/// Waits until one of `flags` is so of `fd`, or it has failed or been hung
/// up on, for no longer than `within`. False when none was in time.
pub fn wait_for(fd: &impl AsFd, flags: PollFlags, within: Option<Duration>) -> io::Result<bool> {
    let within = within.map(|within| Timespec::try_from(within).unwrap_or(Timespec { tv_sec: i64::MAX, tv_nsec: 0 }));
    Ok(poll(&mut [PollFd::new(fd, flags)], within.as_ref())? > 0)
}

/// Waits until `fd` can be read, as `wait_for` does.
pub fn wait_readable(fd: &impl AsFd, within: Option<Duration>) -> io::Result<bool> {
    wait_for(fd, PollFlags::IN, within)
}

/// The other end of a connection, for something that's done for it alone, to
/// see just before whether it's still there.
pub struct Asker(OwnedFd);

impl Asker {
    /// What's at the other end of `socket`, whose own end stays open for as
    /// long as this does.
    pub fn of(socket: &impl AsFd) -> io::Result<Asker> {
        Ok(Asker(socket.as_fd().try_clone_to_owned()?))
    }

    /// Whether it has closed, or shut down both ways. The kernel is asked,
    /// and nothing it sent before is read.
    pub fn has_gone(&self) -> bool {
        wait_for(&self.0, PollFlags::empty(), Some(Duration::ZERO)).unwrap_or(false)
    }
}

/// Who is at the other end of a unix socket, as it was when it connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    /// `None` for one in a pid namespace this process can't see into, as a
    /// sandbox's may be.
    pub pid: Option<u32>,
    pub uid: u32,
}

/// Who is at the other end of `socket`. Not asked with rustix, whose type
/// for this can't have the pid 0 the kernel gives for one it can't name.
pub fn peer(socket: &impl AsFd) -> io::Result<Peer> {
    let mut found = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    let socket = socket.as_fd().as_raw_fd();
    // SAFETY: the kernel writes at most `len` bytes to `found`, which has
    // that many and is numbers alone.
    let got =
        unsafe { libc::getsockopt(socket, libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut found).cast(), &mut len) };
    if got != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Peer { pid: u32::try_from(found.pid).ok().filter(|pid| *pid > 0), uid: found.uid })
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    use super::*;

    #[test]
    fn a_descriptor_is_waited_for() {
        let (mut ours, theirs) = UnixStream::pair().unwrap();
        assert!(!wait_readable(&theirs, Some(Duration::from_millis(5))).unwrap());
        assert!(wait_for(&theirs, PollFlags::OUT, None).unwrap());
        ours.write_all(b"x").unwrap();
        assert!(wait_readable(&theirs, None).unwrap());
        // hung up on
        drop(theirs);
        assert!(wait_for(&ours, PollFlags::empty(), Some(Duration::MAX)).unwrap());
    }

    #[test]
    fn an_asker_that_has_gone_is_known_by_its_socket_alone() {
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        let asker = Asker::of(&ours).unwrap();
        assert!(!asker.has_gone());
        // It may have said something first, or say no more and still read.
        theirs.write_all(b"early").unwrap();
        assert!(!asker.has_gone());
        theirs.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(!asker.has_gone());
        drop(theirs);
        // A program that another test starts has a copy for a moment.
        let from = std::time::Instant::now();
        while !asker.has_gone() {
            assert!(from.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut said = String::new();
        ours.read_to_string(&mut said).unwrap();
        assert_eq!(said, "early");
    }

    #[test]
    fn a_sockets_peer_is_known() {
        let (ours, _theirs) = UnixStream::pair().unwrap();
        let uid = rustix::process::geteuid().as_raw();
        assert_eq!(peer(&ours).unwrap(), Peer { pid: Some(std::process::id()), uid });
        assert!(peer(&std::fs::File::open("/dev/null").unwrap()).is_err());
    }
}
