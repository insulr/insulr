//! A Wayland socket of the host's own, for programs it didn't start: its
//! name stays the same from one run of the host to the next, so a program
//! finds it by a `WAYLAND_DISPLAY` set long before. Each connection is
//! handed to the host with the process that made it, which gives it to a
//! compositor (see `Compositor::adopt`).

use std::cell::RefCell;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

use gtk::glib;
use insulr_core::fds;
use insulr_keeper::ListeningSocket;
use tracing::{debug, warn};

pub struct Listener {
    name: String,
    source: RefCell<Option<glib::SourceId>>,
}

impl Listener {
    /// Listens on the socket `name` in `XDG_RUNTIME_DIR`, in place of one a
    /// host that has gone left there. `connected` gets each connection, and
    /// the id of the process that made it. Dropping this stops listening and
    /// removes the socket.
    pub fn bind(name: &str, connected: impl Fn(UnixStream, Option<u32>) + 'static) -> std::io::Result<Listener> {
        let listener = ListeningSocket::bind(name).map_err(std::io::Error::other)?;
        debug!("listening on {name} for programs that connect by themselves");
        let source = glib_unix::unix_fd_add_local(listener.as_raw_fd(), glib::IOCondition::IN, move |_, _| {
            loop {
                match listener.accept() {
                    Ok(Some(stream)) => {
                        // As it was when it connected.
                        let pid = fds::peer(&stream).ok().and_then(|peer| peer.pid);
                        connected(stream, pid);
                    }
                    Ok(None) => break,
                    Err(e) => {
                        warn!("accepting a client failed: {e}");
                        break;
                    }
                }
            }
            glib::ControlFlow::Continue
        });
        Ok(Listener { name: name.to_string(), source: RefCell::new(Some(source)) })
    }

    /// The socket's name in `XDG_RUNTIME_DIR`, for `WAYLAND_DISPLAY`.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(source) = self.source.take() {
            source.remove();
        }
    }
}
