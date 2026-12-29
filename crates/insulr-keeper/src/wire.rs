//! How the messages of `proto` cross a unix socket between a keeper and
//! what shows it. Each is a frame: its length and the number of
//! descriptors it holds, as two little-endian `u32`s, then the message as
//! JSON. Its descriptors travel beside its first byte as `SCM_RIGHTS`, and
//! are taken in the order they came; a [`proto::Fd`] in the JSON is its
//! place among those of its frame. Both ends write without blocking and
//! keep what the socket didn't take for when it can.
//!
//! The first frame on a connection says what it is for: [`ToKeeper::Create`]
//! on the connection a keeper is started with, [`ToKeeper::Attach`] from a
//! viewer coming back, or [`ToKeeper::Close`] to end the keeper.

use std::collections::VecDeque;
use std::io::{IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;

use rustix::cmsg_space;
use rustix::io::Errno;
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer, SendAncillaryMessage,
    SendFlags, recvmsg, sendmsg,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::proto::{self, Call, Event, Reply, Request, ViewId};

/// The most descriptors one frame holds; the kernel passes no more in one
/// message.
const MAX_FDS: usize = 253;
/// The most a frame's JSON may be.
const MAX_FRAME: usize = 64 << 20;

/// What a new keeper is told before anything else.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Create {
    /// Its id, which names its record and its viewer socket.
    pub id: String,
    /// The Wayland socket's name in `XDG_RUNTIME_DIR`.
    pub socket: String,
    /// What it runs, for its record.
    pub argv: Vec<String>,
    /// What the app that started it wrote down to make its pane again.
    pub meta: String,
    /// The host's keymap, as xkb text, and key repeat delay and rate.
    pub keymap: Option<String>,
    pub repeat: Option<(i32, i32)>,
}

/// What reaches a keeper.
#[derive(Debug, Serialize, Deserialize)]
pub enum ToKeeper {
    /// Start, as `Create` says; the connection is its first viewer's.
    Create(Create),
    /// A viewer comes: the keeper tells it all it shows
    /// ([`ToViewer::Hello`], then what its views draw), or, while another
    /// viewer shows it, says so ([`ToViewer::Shown`]) and hangs up.
    Attach,
    Request(Request),
    /// Answered by the [`ToViewer::Reply`] with the same `id`.
    Call {
        id: u64,
        call: Call,
    },
    /// Stop the programs, then end.
    Close,
}

/// What a keeper tells its viewer. `Shown` answers an [`ToKeeper::Attach`]
/// that comes while another viewer shows it, which it stays with.
#[derive(Debug, Serialize, Deserialize)]
pub enum ToViewer {
    Hello(Hello),
    Shown,
    Event { view: Option<ViewId>, event: Event },
    Reply { id: u64, reply: Reply },
}

/// The version of these messages, and of those in `proto`, which a keeper
/// writes in its record (see `insulr_core::apps::Info`). One that differs
/// can't be shown: change it with any change to them.
pub const PROTOCOL: u32 = 3;

/// What a viewer learns as it attaches.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Hello {
    /// The Wayland socket's name in `XDG_RUNTIME_DIR`.
    pub socket: String,
    /// The programs it started that still run, with the view each was
    /// started for.
    pub children: Vec<(u32, ViewId)>,
    /// The views it keeps, which a viewer shows again by their ids, with
    /// what each shows.
    pub views: Vec<(ViewId, proto::ViewInfo)>,
    /// How many programs that connected by themselves are connected.
    pub adopted: usize,
    /// Its viewer socket, where a viewer comes back.
    pub path: PathBuf,
}

/// A message as a frame, with copies of the descriptors it holds.
pub fn encode(message: &impl Serialize) -> std::io::Result<(Vec<u8>, Vec<OwnedFd>)> {
    let (json, fds) = proto::collecting(|| serde_json::to_vec(message));
    let json = json.map_err(std::io::Error::other)?;
    if fds.len() > MAX_FDS {
        return Err(std::io::Error::other("too many descriptors for one message"));
    }
    let mut frame = Vec::with_capacity(8 + json.len());
    frame.extend_from_slice(&(json.len() as u32).to_le_bytes());
    frame.extend_from_slice(&(fds.len() as u32).to_le_bytes());
    frame.extend_from_slice(&json);
    Ok((frame, fds))
}

/// A frame's message, given the descriptors that came with it.
pub fn decode<T: DeserializeOwned>(json: &[u8], fds: Vec<OwnedFd>) -> std::io::Result<T> {
    proto::supplying(fds, || serde_json::from_slice(json)).map_err(std::io::Error::other)
}

/// Frames waiting to be written.
#[derive(Default)]
pub struct Outbox {
    frames: VecDeque<(Vec<u8>, Vec<OwnedFd>, usize)>,
}

impl Outbox {
    pub fn push(&mut self, message: &impl Serialize) -> std::io::Result<()> {
        let (frame, fds) = encode(message)?;
        self.frames.push_back((frame, fds, 0));
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// How many frames wait.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Writes what the socket takes. True when everything was written,
    /// false when the rest waits for the socket to be writable.
    pub fn flush(&mut self, socket: &impl AsFd) -> std::io::Result<bool> {
        while let Some((frame, fds, done)) = self.frames.front_mut() {
            let sent = send(socket.as_fd(), &frame[*done..], if *done == 0 { fds } else { &[] })?;
            let Some(sent) = sent else { return Ok(false) };
            *done += sent;
            if *done == frame.len() {
                self.frames.pop_front();
            }
        }
        Ok(true)
    }
}

/// `sendmsg` with `fds` beside the bytes. `None` when the socket is full.
fn send(socket: BorrowedFd, bytes: &[u8], fds: &[OwnedFd]) -> std::io::Result<Option<usize>> {
    let fds: Vec<BorrowedFd> = fds.iter().map(|fd| fd.as_fd()).collect();
    let mut space = vec![MaybeUninit::uninit(); cmsg_space!(ScmRights(fds.len()))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !fds.is_empty() && !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(std::io::Error::other("no room for a message's descriptors"));
    }
    loop {
        let flags = SendFlags::NOSIGNAL | SendFlags::DONTWAIT;
        match sendmsg(socket, &[IoSlice::new(bytes)], &mut control, flags) {
            Ok(sent) => return Ok(Some(sent)),
            Err(Errno::INTR) => continue,
            Err(Errno::WOULDBLOCK) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
}

/// What has been read and not yet made into frames.
#[derive(Default)]
pub struct Inbox {
    bytes: Vec<u8>,
    fds: VecDeque<OwnedFd>,
}

impl Inbox {
    /// Reads what the socket has. False once the other end has gone.
    pub fn fill(&mut self, socket: &impl AsFd) -> std::io::Result<bool> {
        let mut chunk = vec![0u8; 256 << 10];
        let mut space = vec![MaybeUninit::uninit(); cmsg_space!(ScmRights(MAX_FDS))];
        loop {
            let mut control = RecvAncillaryBuffer::new(&mut space);
            let flags = RecvFlags::CMSG_CLOEXEC | RecvFlags::DONTWAIT;
            let read = match recvmsg(socket, &mut [IoSliceMut::new(&mut chunk)], &mut control, flags) {
                Ok(read) => read,
                Err(Errno::INTR) => continue,
                Err(Errno::WOULDBLOCK) => return Ok(true),
                Err(e) => return Err(e.into()),
            };
            for message in control.drain() {
                if let RecvAncillaryMessage::ScmRights(fds) = message {
                    self.fds.extend(fds);
                }
            }
            if read.flags.contains(ReturnFlags::CTRUNC) {
                return Err(std::io::Error::other("descriptors were lost in a message"));
            }
            if read.bytes == 0 {
                return Ok(false);
            }
            self.bytes.extend_from_slice(&chunk[..read.bytes]);
        }
    }

    /// The next whole frame read: its JSON and its descriptors.
    pub fn frame(&mut self) -> std::io::Result<Option<(Vec<u8>, Vec<OwnedFd>)>> {
        if self.bytes.len() < 8 {
            return Ok(None);
        }
        let len = u32::from_le_bytes(self.bytes[..4].try_into().unwrap()) as usize;
        let count = u32::from_le_bytes(self.bytes[4..8].try_into().unwrap()) as usize;
        if len > MAX_FRAME || count > MAX_FDS {
            return Err(std::io::Error::other("a frame too large"));
        }
        if self.bytes.len() < 8 + len {
            return Ok(None);
        }
        if self.fds.len() < count {
            return Err(std::io::Error::other("a frame's descriptors didn't come with it"));
        }
        let json = self.bytes[8..8 + len].to_vec();
        self.bytes.drain(..8 + len);
        let fds = self.fds.drain(..count).collect();
        Ok(Some((json, fds)))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::unix::net::UnixStream;

    use super::*;
    use crate::proto::{Fd, Pixels, Rect, ShmFormat, Source, Target};

    fn memfd(content: &[u8]) -> OwnedFd {
        let fd = rustix::fs::memfd_create("test", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        assert_eq!(rustix::io::write(&fd, content).unwrap(), content.len());
        fd
    }

    fn content(fd: &OwnedFd) -> Vec<u8> {
        let mut file = std::fs::File::from(fd.try_clone().unwrap());
        let mut out = Vec::new();
        use std::io::Seek;
        file.seek(std::io::SeekFrom::Start(0)).unwrap();
        file.read_to_end(&mut out).unwrap();
        out
    }

    // Messages cross with their descriptors in place, however the socket
    // splits what was written, and many at a time.
    #[test]
    fn messages_cross_with_their_descriptors() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        theirs.set_nonblocking(true).unwrap();
        let mut outbox = Outbox::default();
        let mut sent = 0;
        for i in 0..300u32 {
            let event = Event::Buffer {
                id: i as u64,
                source: Source::Shm {
                    width: 1,
                    height: 1,
                    stride: 4,
                    format: ShmFormat::Argb8888,
                    pixels: Pixels::Mapped { fd: Fd(memfd(&i.to_le_bytes())), len: 4 },
                },
                damage: vec![Rect::new(0, 0, 1, 1)],
                prev: None,
            };
            outbox.push(&ToViewer::Event { view: Some(7), event }).unwrap();
            let request =
                Request::ReadSelection { target: Target::Clipboard, mime: "text/plain".into(), fd: Fd(memfd(b"x")) };
            outbox.push(&ToKeeper::Request(request)).unwrap();
            sent += 2;
        }
        let mut inbox = Inbox::default();
        let mut got = Vec::new();
        while got.len() < sent {
            outbox.flush(&ours).unwrap();
            assert!(inbox.fill(&theirs).unwrap());
            while let Some(frame) = inbox.frame().unwrap() {
                got.push(frame);
            }
        }
        for (n, (json, fds)) in got.into_iter().enumerate() {
            let i = (n / 2) as u32;
            if n % 2 == 0 {
                let ToViewer::Event { view, event } = decode(&json, fds).unwrap() else { panic!("not an event") };
                assert_eq!(view, Some(7));
                let Event::Buffer { id, source: Source::Shm { pixels: Pixels::Mapped { fd, len }, .. }, .. } = event
                else {
                    panic!("not a buffer")
                };
                assert_eq!((id, len), (i as u64, 4));
                assert_eq!(content(&fd.0), i.to_le_bytes());
            } else {
                let ToKeeper::Request(Request::ReadSelection { fd, .. }) = decode(&json, fds).unwrap() else {
                    panic!("not a request")
                };
                assert_eq!(content(&fd.0), b"x");
            }
        }
    }

    // A frame cut short waits for the rest; one whose descriptors are
    // missing is an error.
    #[test]
    fn frames_wait_for_their_bytes() {
        let (frame, fds) = encode(&ToKeeper::Close).unwrap();
        assert!(fds.is_empty());
        let mut inbox = Inbox::default();
        inbox.bytes.extend_from_slice(&frame[..5]);
        assert!(inbox.frame().unwrap().is_none());
        inbox.bytes.extend_from_slice(&frame[5..]);
        let (json, fds) = inbox.frame().unwrap().unwrap();
        assert!(matches!(decode::<ToKeeper>(&json, fds).unwrap(), ToKeeper::Close));

        let (frame, _) = encode(&Request::ReadDrag { mime: "a".into(), fd: Fd(memfd(b"")) }).unwrap();
        inbox.bytes.extend_from_slice(&frame);
        assert!(inbox.frame().is_err());
    }
}
