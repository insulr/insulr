//! How a terminal that isn't the built-in one takes part in Synchronize
//! Input. What's typed in it is read by the `insulr terminal attach` that
//! runs there, so that's who tells the app of it, and not the insulrd that
//! keeps the shell: another machine's could say that anything was typed.
//!
//! The app listens on a socket of its own, and makes a ticket for each
//! attach it has a terminal run, for the pane that's in. [`VAR`] holds the
//! two. A ticket is good once. attach takes it out of its environment and
//! uses it before it asks for the shell, so what runs there gets none it
//! could use. From then on the app knows the pane by the connection.
//!
//! What's said on it are frames like those of `crate::terminals`, first of
//! all [`TICKET`]. Neither end waits for the other, and one that never
//! says anything is as good as none.

use std::io::{self, Read};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::net::{AddressFamily, SendFlags, SocketAddrUnix, SocketFlags, SocketType, connect, send, socket_with};

use crate::terminals::{self, MAX_FRAME};

/// The variable that has the ticket and where to show it.
pub const VAR: &str = "INSULR_SHARED_TYPING";

/// From attach: its ticket.
pub const TICKET: u8 = 1;
/// From the app: whether what's typed there is shared, as 1 or 0. It isn't
/// until this says so.
pub const SHARED: u8 = 2;
/// From attach: whether its shell can be typed in, as 1 or 0. It can't
/// before it's there, nor while the insulrd that keeps it or the link to
/// that is away.
pub const THERE: u8 = 3;
/// From attach: its shell stays away until the user has the pane connect
/// again, which starts another attach.
pub const LOST: u8 = 4;
/// From attach, what was typed in its terminal, and from the app, what was
/// typed in another.
pub const TYPED: u8 = 0;

/// The most that waits for an end to read it, which is more than anyone
/// pastes.
pub const MOST: usize = 4 << 20;
/// How long what's typed waits for a shell that's away. Typed there any
/// later, it would come as a surprise.
pub const WAITS: Duration = Duration::from_secs(30);
/// How much is read at a time.
const PART: usize = 64 << 10;
/// How much may wait for an end that reads as things come.
const BEHIND: usize = 4 * PART;

/// What [`VAR`] holds, for `ticket` and the socket at `path`.
pub fn var_value(ticket: &str, path: &Path) -> String {
    format!("{ticket}@{}", path.display())
}

/// One end of the connection.
pub struct End {
    socket: UnixStream,
    /// What came of a frame that isn't whole yet.
    came: Vec<u8>,
    /// What the other end has yet to take, and when it last took any.
    waits: Vec<u8>,
    took: Instant,
}

/// More would wait for the other end than [`MOST`].
#[derive(Debug, PartialEq, Eq)]
pub struct Full;

impl End {
    pub fn new(socket: UnixStream) -> io::Result<End> {
        socket.set_nonblocking(true)?;
        Ok(End { socket, came: Vec::new(), waits: Vec::new(), took: Instant::now() })
    }

    /// Connects to the app as `value`, which [`VAR`] held, has it, and shows
    /// the ticket. Fails at once when the app is gone or too busy.
    pub fn connect(value: &str) -> io::Result<End> {
        let (ticket, path) = value.split_once('@').ok_or(io::ErrorKind::InvalidInput)?;
        let flags = SocketFlags::CLOEXEC | SocketFlags::NONBLOCK;
        let socket = socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)?;
        connect(&socket, &SocketAddrUnix::new(path)?)?;
        let mut end = End::new(socket.into())?;
        let _ = end.send(TICKET, ticket.as_bytes());
        Ok(end)
    }

    /// Reads what has come, and gives the frames that are whole. Fails once
    /// the other end has gone, or when what it says is no frame.
    pub fn read(&mut self) -> io::Result<Vec<(u8, Vec<u8>)>> {
        let mut part = vec![0; PART];
        match self.socket.read(&mut part) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => self.came.extend_from_slice(&part[..n]),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
            Err(e) => return Err(e),
        }
        let mut frames = Vec::new();
        let mut at = 0;
        while let Some(header) = self.came[at..].first_chunk::<5>() {
            let length = terminals::frame_length(header)?;
            let Some(payload) = self.came.get(at + 5..at + 5 + length) else { break };
            frames.push((header[0], payload.to_vec()));
            at += 5 + length;
        }
        self.came.drain(..at);
        Ok(frames)
    }

    /// Has the other end told `payload`, once it takes it. [`Full`] when
    /// too much waits already, and then nothing of it does.
    pub fn send(&mut self, kind: u8, payload: &[u8]) -> Result<(), Full> {
        if self.waits.len() + payload.len() > MOST {
            return Err(Full);
        }
        if self.waits.is_empty() {
            self.took = Instant::now();
        }
        let (first, rest) = payload.split_at(payload.len().min(MAX_FRAME));
        self.waits.extend(terminals::frame(kind, first));
        for part in rest.chunks(MAX_FRAME) {
            self.waits.extend(terminals::frame(kind, part));
        }
        let _ = self.flush();
        Ok(())
    }

    /// Sends what the other end takes now. Fails once it has gone.
    pub fn flush(&mut self) -> io::Result<()> {
        while !self.waits.is_empty() {
            match send(&self.socket, &self.waits, SendFlags::DONTWAIT | SendFlags::NOSIGNAL) {
                Ok(sent) => {
                    self.waits.drain(..sent);
                    self.took = Instant::now();
                }
                Err(Errno::INTR) => {}
                Err(Errno::AGAIN) => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// How much more can wait for the other end.
    pub fn room(&self) -> usize {
        MOST.saturating_sub(self.waits.len())
    }

    /// For how long the other end has taken nothing, while so much waits for
    /// it that more shouldn't be read to go there.
    pub fn behind(&self) -> Option<Duration> {
        (self.waits.len() > BEHIND).then(|| self.took.elapsed())
    }

    /// Whether something waits for the other end to take it.
    pub fn has_unsent(&self) -> bool {
        !self.waits.is_empty()
    }
}

impl AsFd for End {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::os::unix::net::UnixListener;

    use rustix::net::{Shutdown, shutdown};

    use super::*;

    fn ends() -> (End, End) {
        let (one, other) = UnixStream::pair().unwrap();
        (End::new(one).unwrap(), End::new(other).unwrap())
    }

    #[test]
    fn a_ticket_is_the_first_thing_said() {
        let at = std::env::temp_dir().join(format!("insulr-ticket-{}@x", std::process::id()));
        let listener = UnixListener::bind(&at).unwrap();
        let mut attach = End::connect(&var_value("5ec4e7", &at)).unwrap();
        let mut app = End::new(listener.accept().unwrap().0).unwrap();
        assert_eq!(app.read().unwrap(), [(TICKET, b"5ec4e7".to_vec())]);
        app.send(SHARED, &[1]).unwrap();
        attach.send(TYPED, b"ls\r").unwrap();
        assert_eq!(attach.read().unwrap(), [(SHARED, vec![1])]);
        attach.send(LOST, &[]).unwrap();
        assert_eq!(app.read().unwrap(), [(TYPED, b"ls\r".to_vec()), (LOST, Vec::new())]);
        assert_eq!(app.read().unwrap(), []);
        // Closing them wouldn't do yet: a program that another test starts has
        // a copy of each until it runs.
        shutdown(&app, Shutdown::Both).unwrap();
        assert_eq!(attach.read().unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        // An app that has gone, and one that takes no more connections.
        shutdown(&listener, Shutdown::Both).unwrap();
        assert!(End::connect(&var_value("5ec4e7", &at)).is_err());
        std::fs::remove_file(&at).unwrap();
        let busy = UnixListener::bind(&at).unwrap();
        rustix::net::listen(&busy, 0).unwrap();
        let began = Instant::now();
        let waiting: Vec<_> = (0..4).map(|_| End::connect(&var_value("5ec4e7", &at))).collect();
        assert!(waiting.iter().any(|end| end.is_err()));
        assert!(began.elapsed() < Duration::from_secs(1));
        std::fs::remove_file(&at).unwrap();
    }

    #[test]
    fn what_waits_for_an_end_is_bounded() {
        let (mut one, mut other) = ends();
        let paste = vec![b'x'; 3 << 20];
        one.send(TYPED, &paste).unwrap();
        assert!(one.has_unsent() && one.behind().is_some());
        assert!(one.room() < paste.len());
        assert_eq!(one.send(TYPED, &paste), Err(Full));
        one.send(TYPED, b"after").unwrap();
        let mut got = Vec::new();
        while !got.ends_with(b"after") {
            one.flush().unwrap();
            for (kind, payload) in other.read().unwrap() {
                assert_eq!(kind, TYPED);
                got.extend(payload);
            }
            assert!(other.came.len() <= MAX_FRAME + PART);
        }
        assert_eq!(got.len(), paste.len() + 5);
        assert!(!one.has_unsent() && one.behind().is_none());
    }

    #[test]
    fn what_isnt_a_frame_ends_it() {
        let (socket, mut other) = UnixStream::pair().unwrap();
        let mut end = End::new(socket).unwrap();
        other.write_all(&[TYPED, 0xff, 0xff, 0xff, 0xff]).unwrap();
        assert_eq!(end.read().unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
