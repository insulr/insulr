//! The session bus as the Ghostty a profile's panes share gets to it:
//! through a relay here, which passes every message on as it is, but one.
//! Ghostty 1.4 has the desktop's portal open the web links clicked in it,
//! which would open them in the desktop's browser whichever workspace
//! they're in, and runs `xdg-open` when the portal won't. So the call for a
//! link that Insulr opens itself goes to the portal under the name of an
//! interface it doesn't have. It answers that it has no such thing, and
//! Ghostty runs Insulr's `xdg-open` (see `opener`). The call for any other
//! link reaches the portal as Ghostty made it.
//!
//! xdg-dbus-proxy can't do that. Its rules only add to what gets through,
//! so none lets everything through but one interface.
//!
//! The relay is threads of this process, which also has the compositor
//! that Ghostty's windows are in, so neither is ever there without the
//! other.

use std::collections::VecDeque;
use std::io::{self, IoSlice, IoSliceMut};
use std::mem::MaybeUninit;
use std::net::Shutdown;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use gtk::prelude::*;
use gtk::{gio, glib};
use insulr_core::{fds, paths};
use rustix::cmsg_space;
use rustix::io::Errno;
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer, SendAncillaryMessage, SendFlags,
    recvmsg, sendmsg,
};

/// The portal's interface that opens links.
const OPENS_LINKS: &str = "org.freedesktop.portal.OpenURI";
/// A name of the same length that the portal has no interface by.
const REFUSED: &str = "org.freedesktop.portal.Refused";
/// How long a link waits for Insulr to say whether it opens it.
const ANSWER_WITHIN: Duration = Duration::from_secs(1);
/// The most descriptors one message holds; the kernel passes no more.
const MAX_FDS: usize = 253;

/// Where a connection asks whether Insulr opens a link itself.
type Asks = async_channel::Sender<(String, mpsc::Sender<bool>)>;

/// The relay for one Ghostty, which listens until it's dropped.
pub struct Relay {
    listener: UnixListener,
    path: PathBuf,
    /// The bus's own address.
    pub bus: String,
}

impl Relay {
    /// Listens for the Ghostty called `name`. `opens` says, on this thread,
    /// whether Insulr opens a link clicked in it.
    pub fn start(name: &str, opens: impl Fn(&str) -> bool + 'static) -> io::Result<Relay> {
        let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").map_err(io::Error::other)?;
        connect(&bus)?;
        let path = paths::private_runtime_dir().map_err(io::Error::other)?.join(format!("bus-{name}"));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path)?;
        let relay = Relay { listener, path, bus };
        std::fs::set_permissions(&relay.path, std::fs::Permissions::from_mode(0o600))?;
        let (asks, asked) = async_channel::unbounded::<(String, mpsc::Sender<bool>)>();
        let (listener, bus) = (relay.listener.try_clone()?, relay.bus.clone());
        thread::Builder::new().name("ghostty-bus".into()).spawn(move || {
            // The bus sees who runs the relay, not who connects to it.
            let you = rustix::process::geteuid().as_raw();
            let yours = |end: &UnixStream| fds::peer(end).is_ok_and(|peer| peer.uid == you);
            for ghostty in listener.incoming().map_while(Result::ok).filter(yours) {
                if let Err(e) = connect(&bus).and_then(|bus| relay_between(ghostty, bus, asks.clone())) {
                    eprintln!("insulr: Ghostty can't reach the session bus: {e}");
                }
            }
        })?;
        glib::spawn_future_local(async move {
            while let Ok((link, answer)) = asked.recv().await {
                let _ = answer.send(opens(&link));
            }
        });
        Ok(relay)
    }

    /// What Ghostty gets as the bus's address: the relay's, then the bus's
    /// own, for a program it leaves behind.
    pub fn address(&self) -> String {
        format!("unix:path={};{}", gio::dbus_address_escape_value(&self.path.to_string_lossy()), self.bus)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        // This ends the thread's wait for connections.
        let _ = rustix::net::shutdown(&self.listener, rustix::net::Shutdown::Both);
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A connection to the bus at `address`, before anything is said on it.
fn connect(address: &str) -> io::Result<UnixStream> {
    let (stream, _) = gio::dbus_address_get_stream_sync(address, gio::Cancellable::NONE).map_err(io::Error::other)?;
    let stream = stream.downcast::<gio::SocketConnection>().map_err(|_| io::Error::other("the bus isn't a socket"))?;
    let bus = UnixStream::from(stream.socket().as_fd().try_clone_to_owned()?);
    bus.set_nonblocking(false)?;
    Ok(bus)
}

/// Passes on what `ghostty` and `bus` say to each other, on a thread for
/// each, until one of them hangs up.
fn relay_between(ghostty: UnixStream, bus: UnixStream, asks: Asks) -> io::Result<()> {
    let (to_ghostty, from_bus) = (ghostty.try_clone()?, bus.try_clone()?);
    let from_ghostty = Incoming::new(ghostty, false);
    let from_bus = Incoming::new(from_bus, true);
    thread::Builder::new().name("ghostty-to-bus".into()).spawn(move || {
        pass_on(from_ghostty, &bus, |message| {
            if let Some((at, link)) = link_in(message)
                && insulr_opens(&asks, link)
            {
                message[at..at + REFUSED.len()].copy_from_slice(REFUSED.as_bytes());
            }
        });
    })?;
    thread::Builder::new().name("bus-to-ghostty".into()).spawn(move || pass_on(from_bus, &to_ghostty, |_| {}))?;
    Ok(())
}

/// Whether Insulr opens `link` itself, which its main thread knows.
fn insulr_opens(asks: &Asks, link: String) -> bool {
    let (answer, answered) = mpsc::channel();
    asks.send_blocking((link, answer)).is_ok() && answered.recv_timeout(ANSWER_WITHIN).unwrap_or(false)
}

/// The link that `message` has the portal open, when that's what it does,
/// and where in it the interface is named.
fn link_in(message: &[u8]) -> Option<(usize, String)> {
    let at = message.windows(OPENS_LINKS.len()).position(|part| part == OPENS_LINKS.as_bytes())?;
    let call = gio::DBusMessage::from_blob(message, gio::DBusCapabilityFlags::UNIX_FD_PASSING).ok()?;
    let opens = call.message_type() == gio::DBusMessageType::MethodCall
        && call.interface().as_deref() == Some(OPENS_LINKS)
        && call.member().as_deref() == Some("OpenURI");
    let link = call.body().filter(|_| opens)?.try_child_value(1)?.get::<String>()?;
    Some((at, link))
}

/// Passes on to `to` what comes in, once `change` has seen it, until
/// either end hangs up; then both do.
fn pass_on(mut from: Incoming, to: &UnixStream, change: impl Fn(&mut Vec<u8>)) {
    let mut pass = || -> io::Result<()> {
        loop {
            while let Some((mut bytes, fds)) = from.next()? {
                change(&mut bytes);
                send(to, &bytes, &fds)?;
            }
            if !from.fill()? {
                return Ok(());
            }
        }
    };
    let _ = pass();
    let _ = from.socket.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
}

/// What comes from one end, taken apart into messages. Each is passed on by
/// itself, as its descriptors have to come with it and not with the one
/// before.
struct Incoming {
    socket: UnixStream,
    from_bus: bool,
    /// It's still saying who it is, in lines of text.
    lines: bool,
    bytes: Vec<u8>,
    fds: VecDeque<OwnedFd>,
    chunk: Vec<u8>,
}

impl Incoming {
    fn new(socket: UnixStream, from_bus: bool) -> Incoming {
        let (bytes, fds) = (Vec::new(), VecDeque::new());
        Incoming { socket, from_bus, lines: true, bytes, fds, chunk: vec![0; 64 << 10] }
    }

    /// Waits for more. False once the other end has hung up.
    fn fill(&mut self) -> io::Result<bool> {
        let mut space = vec![MaybeUninit::uninit(); cmsg_space!(ScmRights(MAX_FDS))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let chunk = &mut [IoSliceMut::new(&mut self.chunk)];
        let read = match recvmsg(&self.socket, chunk, &mut control, RecvFlags::CMSG_CLOEXEC) {
            Ok(read) => read.bytes,
            Err(Errno::INTR) => return Ok(true),
            Err(e) => return Err(e.into()),
        };
        for message in control.drain() {
            if let RecvAncillaryMessage::ScmRights(fds) = message {
                self.fds.extend(fds);
            }
        }
        self.bytes.extend_from_slice(&self.chunk[..read]);
        Ok(read > 0)
    }

    /// The next whole message, or line before the first, and the
    /// descriptors it has.
    fn next(&mut self) -> io::Result<Option<(Vec<u8>, Vec<OwnedFd>)>> {
        // The first byte of a message is its byte order. Ghostty's come
        // after a line of BEGIN, and the bus's once it has answered that.
        if self.from_bus && matches!(self.bytes.first(), Some(b'l' | b'B')) {
            self.lines = false;
        }
        if self.lines {
            let Some(end) = self.bytes.windows(2).position(|two| two == b"\r\n") else { return Ok(None) };
            let line = self.take(end + 2);
            self.lines = self.from_bus || line != b"BEGIN\r\n";
            return Ok(Some((line, Vec::new())));
        }
        let Some(start) = self.bytes.get(..16) else { return Ok(None) };
        let len = gio::DBusMessage::bytes_needed(start).map_err(io::Error::other)? as usize;
        if self.bytes.len() < len {
            return Ok(None);
        }
        let message = self.take(len);
        let mut fds = Vec::new();
        if !self.fds.is_empty() {
            let parsed = gio::DBusMessage::from_blob(&message, gio::DBusCapabilityFlags::UNIX_FD_PASSING);
            let count = parsed.map_err(io::Error::other)?.num_unix_fds() as usize;
            fds.extend(self.fds.drain(..count.min(self.fds.len())));
        }
        Ok(Some((message, fds)))
    }

    fn take(&mut self, len: usize) -> Vec<u8> {
        let rest = self.bytes.split_off(len);
        std::mem::replace(&mut self.bytes, rest)
    }
}

/// Sends all of `bytes`, with `fds` beside the first.
fn send(to: &UnixStream, bytes: &[u8], fds: &[OwnedFd]) -> io::Result<()> {
    let fds: Vec<BorrowedFd> = fds.iter().map(|fd| fd.as_fd()).collect();
    let mut space = vec![MaybeUninit::uninit(); cmsg_space!(ScmRights(fds.len()))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    if !fds.is_empty() && !control.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(io::Error::other("no room for a message's descriptors"));
    }
    let mut sent = 0;
    while sent < bytes.len() {
        match sendmsg(to, &[IoSlice::new(&bytes[sent..])], &mut control, SendFlags::NOSIGNAL) {
            Ok(more) => {
                sent += more;
                control.clear();
            }
            Err(Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;

    /// The relay between two ends, and those: Ghostty's and the bus's. The
    /// links Insulr opens are those that start with `ours`.
    fn relayed(ours: &'static str) -> (UnixStream, UnixStream) {
        let (ghostty, near) = UnixStream::pair().unwrap();
        let (bus, far) = UnixStream::pair().unwrap();
        let (asks, asked) = async_channel::unbounded::<(String, mpsc::Sender<bool>)>();
        thread::spawn(move || {
            while let Ok((link, answer)) = asked.recv_blocking() {
                answer.send(link.starts_with(ours)).unwrap();
            }
        });
        relay_between(near, far, asks).unwrap();
        for end in [&ghostty, &bus] {
            end.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        }
        (ghostty, bus)
    }

    fn read(from: &mut UnixStream, len: usize) -> Vec<u8> {
        let mut bytes = vec![0; len];
        from.read_exact(&mut bytes).unwrap();
        bytes
    }

    fn signed_in(ghostty: &mut UnixStream, bus: &mut UnixStream) {
        let asks = b"\0AUTH EXTERNAL 31303030\r\nNEGOTIATE_UNIX_FD\r\n";
        ghostty.write_all(asks).unwrap();
        assert_eq!(read(bus, asks.len()), asks);
        let answers = b"OK 1234deadbeef\r\nAGREE_UNIX_FD\r\n";
        bus.write_all(answers).unwrap();
        assert_eq!(read(ghostty, answers.len()), answers);
    }

    fn call(interface: &str, method: &str, body: &glib::Variant) -> Vec<u8> {
        let path = "/org/freedesktop/portal/desktop";
        let call =
            gio::DBusMessage::new_method_call(Some("org.freedesktop.portal.Desktop"), path, Some(interface), method);
        call.set_serial(7);
        call.set_body(body);
        call.to_blob(gio::DBusCapabilityFlags::UNIX_FD_PASSING).unwrap().to_vec()
    }

    fn open(link: &str) -> Vec<u8> {
        call(OPENS_LINKS, "OpenURI", &("", link, glib::VariantDict::new(None).end()).to_variant())
    }

    #[test]
    fn only_a_link_insulr_opens_is_refused() {
        let (mut ghostty, mut bus) = relayed("https://ours");
        signed_in(&mut ghostty, &mut bus);
        let version = call("org.freedesktop.DBus.Properties", "Get", &(OPENS_LINKS, "version").to_variant());
        let (theirs, ours) = (open("https://theirs.test/"), open("https://ours.test/"));
        // together with the line before them, and one in two parts
        let all = [b"BEGIN\r\n".as_slice(), &version, &theirs, &ours, &version].concat();
        let (first, last) = all.split_at(all.len() - 20);
        ghostty.write_all(first).unwrap();
        assert_eq!(read(&mut bus, 7), b"BEGIN\r\n");
        assert_eq!(read(&mut bus, version.len()), version);
        assert_eq!(read(&mut bus, theirs.len()), theirs);
        let refused = read(&mut bus, ours.len());
        let parsed = gio::DBusMessage::from_blob(&refused, gio::DBusCapabilityFlags::NONE).unwrap();
        assert_eq!((parsed.interface().as_deref(), parsed.serial()), (Some(REFUSED), 7));
        assert_eq!(refused.iter().zip(&ours).filter(|(a, b)| a != b).count(), 7);
        ghostty.write_all(last).unwrap();
        assert_eq!(read(&mut bus, version.len()), version);
    }

    #[test]
    fn descriptors_come_with_their_message() {
        let (mut ghostty, mut bus) = relayed("https://ours");
        signed_in(&mut ghostty, &mut bus);
        ghostty.write_all(b"BEGIN\r\n").unwrap();
        assert_eq!(read(&mut bus, 7), b"BEGIN\r\n");
        let plain = call("a.b", "C", &("x",).to_variant());
        let message = gio::DBusMessage::new_method_call(Some("a.b"), "/", Some("a.b"), "D");
        message.set_serial(8);
        let (one, _) = UnixStream::pair().unwrap();
        message.set_unix_fd_list(Some(&gio::UnixFDList::from_array([OwnedFd::from(one)])));
        let with_fd = message.to_blob(gio::DBusCapabilityFlags::UNIX_FD_PASSING).unwrap().to_vec();
        for (from, to) in [(&ghostty, &bus), (&bus, &ghostty)] {
            let (pipe, _other) = UnixStream::pair().unwrap();
            // The descriptor comes beside a message before the one it's of.
            send(from, &[plain.clone(), with_fd.clone()].concat(), &[pipe.into()]).unwrap();
            let mut incoming = Incoming::new(to.try_clone().unwrap(), true);
            // GLib reads no more than the message it's at, and takes the
            // descriptors that come with that for its own.
            for (message, fds) in [(&plain, 0), (&with_fd, 1)] {
                incoming.chunk = vec![0; message.len()];
                assert!(incoming.fill().unwrap());
                assert_eq!((&incoming.bytes, incoming.fds.len()), (message, fds));
                assert!(incoming.next().unwrap().is_some());
            }
        }
    }

    #[test]
    fn one_end_hangs_up_with_the_other() {
        let (ghostty, mut bus) = relayed("");
        drop(ghostty);
        assert_eq!(bus.read(&mut [0; 8]).unwrap(), 0);
        let (mut ghostty, bus) = relayed("");
        drop(bus);
        assert_eq!(ghostty.read(&mut [0; 8]).unwrap(), 0);
    }
}
