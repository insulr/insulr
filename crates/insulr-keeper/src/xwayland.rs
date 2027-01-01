//! X11 programs, for a compositor that's allowed them (see
//! `Compositor::set_x11`): an X display of its own, whose sockets are bound
//! here and handed to xwayland-satellite when the first X11 program
//! connects. Satellite runs Xwayland and is an ordinary Wayland client of
//! the compositor, which knows nothing of X11. It serves the programs that
//! come after; once it has ended, the next program to connect starts
//! another.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{SocketAddr, UnixListener};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use insulr_core::child::Starts;
use insulr_core::fds::AGAIN;
use insulr_core::signals::{self, Signal};
use tracing::{debug, info, warn};

use crate::reactor::{self, Token};

/// The display numbers tried, kept clear of the desktop's own.
const FIRST: u32 = 32;
const TRIES: u32 = 64;
/// A satellite that ends sooner than this after starting failed, and the
/// connections that wait for it are let go rather than start another.
const FAILED: Duration = Duration::from_secs(2);

pub struct XDisplay {
    number: u32,
    satellite: PathBuf,
    lock: PathBuf,
    path: PathBuf,
    /// The socket in `/tmp/.X11-unix`, then the abstract one of that name.
    sockets: [Rc<UnixListener>; 2],
    /// The compositor's socket, which satellite connects to by name: a
    /// connection handed down in `WAYLAND_SOCKET` would go on to its
    /// Xwayland, which connects to satellite.
    wayland: String,
    /// The watches on the sockets, by the socket's index, until one
    /// connects.
    watches: RefCell<Vec<(usize, Token)>>,
    running: Cell<Option<(u32, Instant)>>,
    /// The last try at starting satellite failed, which the log has said.
    failing: Cell<bool>,
}

thread_local! {
    static SUPPORTED: RefCell<HashMap<PathBuf, bool>> = RefCell::default();
}

/// Whether the satellite at `path` can be handed its sockets, which those
/// before 0.7 can't.
fn takes_listenfd(path: &Path) -> bool {
    SUPPORTED.with(|known| {
        *known.borrow_mut().entry(path.to_owned()).or_insert_with(|| {
            let status = Command::new(path)
                .args([":0", "--test-listenfd-support"])
                .env_remove("DISPLAY")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            status.is_ok_and(|s| s.success())
        })
    })
}

/// The directory X sockets go in, made as an X server would if it's not
/// there.
fn socket_dir() -> std::io::Result<&'static Path> {
    let dir = Path::new("/tmp/.X11-unix");
    match std::fs::symlink_metadata(dir) {
        Ok(there) => {
            // Another user's, or one anyone can empty, could have its
            // sockets taken by someone else.
            let system = std::fs::metadata("/tmp")?.uid();
            let ours = [system, rustix::process::geteuid().as_raw()].contains(&there.uid());
            let open = there.mode() & 0o022 != 0 && there.mode() & 0o1000 == 0;
            if !there.is_dir() || !ours || open {
                return Err(std::io::Error::other(format!("{} is another user's", dir.display())));
            }
        }
        Err(_) => {
            std::fs::create_dir(dir)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o1777))?;
        }
    }
    Ok(dir)
}

/// Takes the lock file of display `number`, in place of one whose process
/// has gone, as an Insulr that was killed leaves behind.
fn lock(number: u32) -> Option<(PathBuf, std::fs::File)> {
    let path = PathBuf::from(format!("/tmp/.X{number}-lock"));
    let create = || OpenOptions::new().write(true).create_new(true).mode(0o444).open(&path);
    if let Ok(file) = create() {
        return Some((path, file));
    }
    // Opening or reading a pipe that someone put there would wait for good.
    let mut there = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&path).ok()?;
    if !there.metadata().ok()?.is_file() {
        return None;
    }
    let mut held = String::new();
    there.read_to_string(&mut held).ok()?;
    let holder: i32 = held.trim().parse().ok()?;
    if holder <= 0 || signals::runs(holder) {
        return None;
    }
    debug!("X display :{number} was left locked by process {holder}, which has gone");
    std::fs::remove_file(&path).ok()?;
    Some((path.clone(), create().ok()?))
}

/// The sockets of display `number`: the abstract one first, which a
/// running X server holds, so one that's running is never unlinked.
fn bind(number: u32) -> std::io::Result<(PathBuf, [UnixListener; 2])> {
    let path = socket_dir()?.join(format!("X{number}"));
    let name = SocketAddr::from_abstract_name(path.as_os_str().as_encoded_bytes())?;
    let abstract_socket = UnixListener::bind_addr(&name)?;
    let _ = std::fs::remove_file(&path);
    let path_socket = UnixListener::bind(&path)?;
    Ok((path, [path_socket, abstract_socket]))
}

impl XDisplay {
    /// Takes a free display, which `satellite` will serve as a client of
    /// the compositor whose socket is `wayland`.
    pub fn open(satellite: &Path, wayland: &str) -> std::io::Result<Rc<XDisplay>> {
        if !takes_listenfd(satellite) {
            return Err(std::io::Error::other(format!("{} doesn't take -listenfd", satellite.display())));
        }
        for number in FIRST..FIRST + TRIES {
            let Some((lock, mut file)) = lock(number) else { continue };
            // The format X servers write.
            let _ = writeln!(file, "{:>10}", std::process::id());
            match bind(number) {
                Ok((path, sockets)) => {
                    let display = Rc::new(XDisplay {
                        number,
                        satellite: satellite.to_owned(),
                        lock,
                        path,
                        sockets: sockets.map(Rc::new),
                        wayland: wayland.to_string(),
                        watches: RefCell::default(),
                        running: Cell::new(None),
                        failing: Cell::new(false),
                    });
                    info!("X display :{number} for X11 programs, served by {} once one connects", satellite.display());
                    display.arm();
                    return Ok(display);
                }
                Err(e) => {
                    debug!("X display :{number} is taken: {e}");
                    let _ = std::fs::remove_file(&lock);
                }
            }
        }
        Err(std::io::Error::other("no X display is free"))
    }

    /// What programs have in `DISPLAY`.
    pub fn name(&self) -> String {
        format!(":{}", self.number)
    }

    /// Starts satellite when a program connects to either socket.
    fn arm(self: &Rc<Self>) {
        let mut watches = self.watches.borrow_mut();
        for (index, socket) in self.sockets.iter().enumerate() {
            let weak = Rc::downgrade(self);
            let watch = reactor::current().watch(socket.clone(), move |_| {
                if let Some(display) = weak.upgrade() {
                    // This one goes as it returns.
                    for (other, watch) in display.watches.take() {
                        if other != index {
                            reactor::current().remove(watch);
                        }
                    }
                    display.start();
                }
                false
            });
            watches.push((index, watch));
        }
    }

    fn start(self: &Rc<Self>) {
        match self.spawn() {
            Ok(pid) => {
                info!("xwayland-satellite serves :{} as pid {pid}", self.number);
                self.failing.set(false);
                self.running.set(Some((pid, Instant::now())));
                let weak = Rc::downgrade(self);
                reactor::current().child(pid, move |status| {
                    let Some(served) = weak.upgrade() else { return };
                    let started = served.running.take().map(|(_, at)| at);
                    info!("xwayland-satellite for :{} exited with status {status}", served.number);
                    if started.is_some_and(|at| at.elapsed() < FAILED) {
                        served.let_go();
                    }
                    served.arm();
                });
            }
            Err(e) => {
                if !self.failing.replace(true) {
                    warn!("starting xwayland-satellite failed: {e}");
                }
                self.let_go();
                // Not at once: a program that couldn't be let go, as no
                // more files can be opened, still waits, and the watch that
                // called this hasn't gone yet.
                let weak = Rc::downgrade(self);
                reactor::current().after(AGAIN, move || {
                    if let Some(display) = weak.upgrade() {
                        display.arm();
                    }
                });
            }
        }
    }

    /// Satellite gets both sockets, which stay with this display too, for
    /// the next one.
    fn spawn(&self) -> std::io::Result<u32> {
        let mut command = Command::new(&self.satellite);
        command.arg(self.name());
        for socket in &self.sockets {
            let socket = OwnedFd::from(socket.try_clone()?);
            command.args(["-listenfd".to_string(), socket.as_raw_fd().to_string()]).passes(socket);
        }
        command
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env("WAYLAND_DISPLAY", &self.wayland)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .process_group(0)
            .ends_with_parent()
            // Which a keeper reads from a descriptor.
            .takes_signals();
        let child = command.spawn()?;
        let pid = child.id();
        // The reactor reaps it.
        std::mem::forget(child);
        Ok(pid)
    }

    /// Lets go of the programs waiting for a satellite that failed, so the
    /// watch doesn't start one after another for them.
    fn let_go(&self) {
        for socket in &self.sockets {
            if socket.set_nonblocking(true).is_err() {
                continue;
            }
            while socket.accept().is_ok() {}
            let _ = socket.set_nonblocking(false);
        }
    }
}

impl Drop for XDisplay {
    fn drop(&mut self) {
        for (_, watch) in self.watches.take() {
            reactor::current().remove(watch);
        }
        if let Some((pid, _)) = self.running.take() {
            signals::send_group(pid as i32, Signal::TERM);
        }
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(&self.lock);
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;

    use super::*;

    // The satellite ends at once, so what connects is let go whether it's
    // there or not, as long as the display still looks.
    #[test]
    fn a_display_outlasts_a_satellite_that_doesnt_start() {
        let dir = std::env::temp_dir().join(format!("insulr-satellite-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let (satellite, away) = (dir.join("satellite"), dir.join("away"));
        // Another process writes it: one that another test starts meanwhile
        // holds what this one has open for writing, which can't be run.
        let write = "echo '#!/bin/sh' > \"$0\" && chmod +x \"$0\"";
        assert!(Command::new("sh").args(["-c", write]).arg(&satellite).status().unwrap().success());
        let display = XDisplay::open(&satellite, "none").unwrap();
        let let_go = |mut program: UnixStream| {
            program.set_nonblocking(true).unwrap();
            let until = Instant::now() + Duration::from_secs(10);
            while program.read(&mut [0]).is_err() {
                assert!(Instant::now() < until, "nothing came of the connection");
                reactor::current().turn(Some(Duration::from_millis(20)));
            }
        };
        let name = SocketAddr::from_abstract_name(display.path.as_os_str().as_encoded_bytes()).unwrap();
        let by_path = || UnixStream::connect(&display.path).unwrap();
        let by_name = || UnixStream::connect_addr(&name).unwrap();
        std::fs::rename(&satellite, &away).unwrap();
        // Each twice in a row, as the one that connected is the one whose
        // watch has to be made again.
        for _ in 0..2 {
            let_go(by_path());
        }
        for _ in 0..2 {
            let_go(by_name());
        }
        std::fs::rename(&away, &satellite).unwrap();
        let_go(by_path());
        let_go(by_name());
        drop(display);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
