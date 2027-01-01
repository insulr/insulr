//! A Wayland socket of the host's own, for programs it didn't start: its
//! name stays the same from one run of the host to the next, so a program
//! finds it by a `WAYLAND_DISPLAY` set long before. Each connection is
//! handed to the host with the process that made it, which gives it to a
//! compositor (see `Compositor::adopt`).

use std::os::unix::net::UnixStream;
use std::rc::Rc;

use insulr_core::fds;
use insulr_keeper::ListeningSocket;
use insulr_keeper::reactor::{Listens, Reactor, Token};
use tracing::debug;

use crate::link;

/// Calls `f` with each connection to `listener`, which doesn't block, from
/// GLib's main loop, until it returns false. `who` connects, for the log.
pub fn listen(
    listener: impl Listens,
    who: &'static str,
    f: impl FnMut(UnixStream) -> bool + 'static,
) -> std::io::Result<()> {
    link::drive()?.listen(listener, who, f);
    Ok(())
}

pub struct Listener {
    name: String,
    reactor: Rc<Reactor>,
    accept: Token,
}

impl Listener {
    /// Listens on the socket `name` in `XDG_RUNTIME_DIR`, in place of one a
    /// host that has gone left there. `connected` gets each connection, and
    /// the id of the process that made it. Dropping this stops listening and
    /// removes the socket.
    pub fn bind(name: &str, connected: impl Fn(UnixStream, Option<u32>) + 'static) -> std::io::Result<Listener> {
        let listener = ListeningSocket::bind(name).map_err(std::io::Error::other)?;
        debug!("listening on {name} for programs that connect by themselves");
        let reactor = link::drive()?;
        let accept = reactor.listen(listener, "a program that connected by itself", move |stream| {
            // As it was when it connected.
            let pid = fds::peer(&stream).ok().and_then(|peer| peer.pid);
            connected(stream, pid);
            true
        });
        Ok(Listener { name: name.to_string(), reactor, accept })
    }

    /// The socket's name in `XDG_RUNTIME_DIR`, for `WAYLAND_DISPLAY`.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.reactor.remove(self.accept);
    }
}
