//! A keeper: one compositor in a process of its own, which outlives the
//! app that started it. Its programs connect to its Wayland socket; what
//! shows them is its viewer, at first on the connection it was started
//! with, later on one made to its viewer socket (see `wire`). Only one
//! viewer shows it at a time: one that comes while another does is told
//! so and turned away, so one Insulr never takes programs another shows.
//!
//! With no viewer it keeps its programs, their views and their windows.
//! The windows are told they're suspended, nothing is drawn, and frame
//! callbacks come once a second, so a program waiting for one neither
//! waits for good nor draws flat out. It ends once its last program has
//! and nothing is left to show, or when told to close; its record in
//! `insulr_core::apps` goes with it.

use std::cell::{Cell, RefCell};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::rc::Rc;
use std::time::{Duration, Instant};

use insulr_core::signals::{Signal, Signals};
use insulr_core::{apps, fds};
use rustix::io::{FdFlags, fcntl_getfd, fcntl_setfd, ioctl_fionbio};
use tracing::{debug, info, warn};

use crate::proto::{Call, Event, Request, ViewId};
use crate::reactor::{self, Token};
use crate::server::{Options, Server};
use crate::wire::{self, Create, Hello, Inbox, Outbox, ToKeeper, ToViewer};

/// How often frame callbacks come while no viewer draws, and how often the
/// keeper looks whether it's done.
const TRICKLE: Duration = Duration::from_secs(1);
/// How long the programs have to end once it's told to close.
const CLOSE_WITHIN: Duration = Duration::from_secs(3);
/// How long the app that starts a keeper has to say what it's for.
const CREATE_WITHIN: Duration = Duration::from_secs(10);
/// The most frames a viewer can leave unread before it counts as gone.
const UNREAD_FRAMES: usize = 4096;

/// A connection: to the viewer, or one that hasn't said what it's for.
struct Connection {
    socket: Rc<OwnedFd>,
    inbox: Inbox,
    outbox: Outbox,
    read: Token,
    write: Option<Token>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        let reactor = reactor::current();
        reactor.remove(self.read);
        if let Some(write) = self.write.take() {
            reactor.remove(write);
        }
    }
}

struct Keeper {
    server: Rc<Server>,
    record: apps::Info,
    viewer: RefCell<Option<Connection>>,
    /// Connections to the viewer socket that haven't said what they're for.
    pending: RefCell<Vec<Connection>>,
    next_pending: Cell<u64>,
    pending_ids: RefCell<Vec<u64>>,
    /// A program was started, so it ends once none is left.
    started: Cell<bool>,
    /// Since when it has been closing.
    closing: Cell<Option<Instant>>,
    done: Cell<bool>,
    exported: Cell<u64>,
}

/// Runs a keeper, which the app started with `viewer` its end of their
/// connection, until it ends.
pub fn run(viewer: OwnedFd) -> std::io::Result<()> {
    nonblocking(&viewer)?;
    let mut inbox = Inbox::default();
    let create = first_frame(&viewer, &mut inbox)?;
    let ToKeeper::Create(create) = create else {
        return Err(std::io::Error::other("the app didn't say what to keep"));
    };
    let Create { id, socket, argv, meta, keymap, repeat } = create;
    let options =
        Options { keymap, repeat, socket: Some(socket.clone()), files: true, output: Some(apps::output(&id)) };
    let server = Server::new(options)?;
    apps::make_dir().map_err(std::io::Error::other)?;
    let path = apps::socket(&id);
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    let record = apps::Info {
        id: id.clone(),
        pid: std::process::id() as i32,
        argv,
        meta,
        socket: path,
        wayland: socket,
        protocol: wire::PROTOCOL,
    };
    apps::write(&record).map_err(std::io::Error::other)?;
    info!("keeping {id} on {}", record.wayland);

    let keeper = Rc::new(Keeper {
        server,
        record,
        viewer: RefCell::new(None),
        pending: RefCell::new(Vec::new()),
        next_pending: Cell::new(1),
        pending_ids: RefCell::new(Vec::new()),
        started: Cell::new(false),
        closing: Cell::new(None),
        done: Cell::new(false),
        exported: Cell::new(1),
    });
    let weak = Rc::downgrade(&keeper);
    keeper.server.set_sink(move |view, event| {
        if let Some(keeper) = weak.upgrade() {
            keeper.event(view, event);
        }
    });
    let reactor = reactor::current();
    let weak = Rc::downgrade(&keeper);
    reactor.watch(listener, move |listener| {
        let Some(keeper) = weak.upgrade() else { return false };
        loop {
            match listener.accept() {
                Ok((stream, _)) => keeper.accept(stream.into()),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => {
                    warn!("accepting a viewer failed: {e}");
                    break;
                }
            }
        }
        true
    });
    let weak = Rc::downgrade(&keeper);
    reactor.every(TRICKLE, move || {
        let Some(keeper) = weak.upgrade() else { return false };
        if keeper.viewer.borrow().is_none() {
            keeper.server.with_state(|s| s.trickle());
        }
        keeper.check();
        true
    });
    let weak = Rc::downgrade(&keeper);
    // They no longer end the process: it closes as told to.
    if let Ok(signals) = Signals::new(&[Signal::TERM, Signal::INT]) {
        reactor.watch(signals, move |signals| {
            signals.next();
            if let Some(keeper) = weak.upgrade() {
                info!("told to stop");
                keeper.close();
            }
            true
        });
    }
    let viewer = Rc::new(viewer);
    let read = watch_reads(&keeper, &viewer, None);
    keeper.attach(Connection { socket: viewer, inbox, outbox: Outbox::default(), read, write: None });
    keeper.frames_waiting(None);

    while !keeper.done.get() {
        reactor.turn(None);
    }
    info!("{} ends", keeper.record.id);
    // A viewer shows what its programs wrote as they stopped; without one
    // nobody will.
    if keeper.viewer.take().is_none()
        && let Some(path) = keeper.server.output_path()
    {
        let _ = std::fs::remove_file(path);
    }
    keeper.pending.take();
    keeper.server.shutdown();
    apps::remove(&keeper.record.id);
    Ok(())
}

fn nonblocking(fd: &impl AsFd) -> std::io::Result<()> {
    ioctl_fionbio(fd, true)?;
    fcntl_setfd(fd, fcntl_getfd(fd)? | FdFlags::CLOEXEC)?;
    Ok(())
}

/// Waits for the first frame on a connection.
fn first_frame(socket: &OwnedFd, inbox: &mut Inbox) -> std::io::Result<ToKeeper> {
    let until = Instant::now() + CREATE_WITHIN;
    loop {
        if let Some((json, fds)) = inbox.frame()? {
            return wire::decode(&json, fds);
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::other("the app said nothing"));
        }
        let _ = fds::wait_readable(socket, Some(left));
        if !inbox.fill(socket)? {
            if let Some((json, fds)) = inbox.frame()? {
                return wire::decode(&json, fds);
            }
            return Err(std::io::Error::other("the app hung up"));
        }
    }
}

/// Reads a connection as it can be: as the viewer's, or with `pending`
/// its number among those that haven't said what they're for.
fn watch_reads(keeper: &Rc<Keeper>, socket: &Rc<OwnedFd>, pending: Option<u64>) -> Token {
    let weak = Rc::downgrade(keeper);
    reactor::current().watch(socket.clone(), move |_| {
        if let Some(keeper) = weak.upgrade() {
            keeper.frames_waiting(pending);
        }
        true
    })
}

impl Keeper {
    /// A connection to the viewer socket, from this user, which says what
    /// it's for with its first frame.
    fn accept(self: &Rc<Self>, socket: OwnedFd) {
        let you = rustix::process::geteuid().as_raw();
        if !fds::peer(&socket).is_ok_and(|peer| peer.uid == you) {
            warn!("a connection from another user was refused");
            return;
        }
        if let Err(e) = nonblocking(&socket) {
            warn!("can't take a connection: {e}");
            return;
        }
        let n = self.next_pending.replace(self.next_pending.get() + 1);
        let socket = Rc::new(socket);
        let read = watch_reads(self, &socket, Some(n));
        self.pending.borrow_mut().push(Connection {
            socket,
            inbox: Inbox::default(),
            outbox: Outbox::default(),
            read,
            write: None,
        });
        self.pending_ids.borrow_mut().push(n);
    }

    /// Reads what came on a connection and does what it says.
    fn frames_waiting(self: &Rc<Self>, pending: Option<u64>) {
        let Some(n) = pending else {
            self.viewer_frames();
            return;
        };
        let at = self.pending_ids.borrow().iter().position(|p| *p == n);
        let Some(at) = at else { return };
        let first = {
            let mut list = self.pending.borrow_mut();
            let conn = &mut list[at];
            let open = conn.inbox.fill(&conn.socket).unwrap_or(false);
            match conn.inbox.frame() {
                Ok(Some((json, fds))) => Some(wire::decode::<ToKeeper>(&json, fds)),
                Ok(None) if open => return,
                _ => None,
            }
        };
        let mut conn = self.pending.borrow_mut().remove(at);
        self.pending_ids.borrow_mut().remove(at);
        match first {
            Some(Ok(ToKeeper::Attach)) => {
                // One that has gone without its going read yet shows nothing.
                self.viewer_frames();
                if self.viewer.borrow().is_some() {
                    info!("a viewer came while another shows the programs; it was told so");
                    if conn.outbox.push(&ToViewer::Shown).is_ok() {
                        let _ = conn.outbox.flush(&conn.socket);
                    }
                    return;
                }
                info!("a viewer came");
                reactor::current().remove(conn.read);
                conn.read = watch_reads(self, &conn.socket, None);
                self.attach(conn);
                self.viewer_frames();
            }
            Some(Ok(ToKeeper::Close)) => {
                info!("told to close");
                self.close();
            }
            Some(Ok(other)) => debug!("a connection began with {other:?}"),
            Some(Err(e)) => debug!("a connection began with what isn't a message: {e}"),
            None => {}
        }
    }

    /// The viewer is `conn` now. It's told first what it shows.
    fn attach(self: &Rc<Self>, conn: Connection) {
        if self.viewer.borrow().is_some() {
            self.detach();
        }
        let views = self.server.with_state(|s| s.views.iter().map(|v| (v.id, s.view_info(v.id))).collect());
        let hello = Hello {
            socket: self.record.wayland.clone(),
            children: self.server.children(),
            views,
            adopted: self.server.adopted(),
            path: self.record.socket.clone(),
        };
        *self.viewer.borrow_mut() = Some(conn);
        self.send(&ToViewer::Hello(hello));
        self.server.with_state(|s| s.viewer_came());
    }

    /// The viewer went.
    fn detach(self: &Rc<Self>) {
        let Some(viewer) = self.viewer.take() else { return };
        drop(viewer);
        info!("the viewer went; keeping the programs");
        self.server.with_state(|s| s.viewer_gone());
        self.check();
    }

    fn viewer_frames(self: &Rc<Self>) {
        let open = {
            let mut viewer = self.viewer.borrow_mut();
            let Some(conn) = viewer.as_mut() else { return };
            conn.inbox.fill(&conn.socket).unwrap_or_else(|e| {
                debug!("reading the viewer failed: {e}");
                false
            })
        };
        loop {
            let frame = {
                let mut viewer = self.viewer.borrow_mut();
                let Some(conn) = viewer.as_mut() else { return };
                conn.inbox.frame()
            };
            match frame {
                Ok(Some((json, fds))) => match wire::decode::<ToKeeper>(&json, fds) {
                    Ok(message) => self.message(message),
                    Err(e) => warn!("the viewer sent what isn't a message: {e}"),
                },
                Ok(None) => break,
                Err(e) => {
                    warn!("the viewer's messages can't be read: {e}");
                    self.detach();
                    return;
                }
            }
        }
        if !open {
            self.detach();
        }
    }

    fn message(self: &Rc<Self>, message: ToKeeper) {
        match message {
            ToKeeper::Request(request) => self.server.request(request),
            ToKeeper::Call { id, call } => {
                if matches!(call, Call::Spawn { .. }) {
                    self.started.set(true);
                }
                let reply = self.server.call(call);
                self.send(&ToViewer::Reply { id, reply });
            }
            ToKeeper::Close => self.close(),
            ToKeeper::Create(_) | ToKeeper::Attach => debug!("the viewer said again what it's for"),
        }
    }

    /// Tells the viewer, if there is one.
    fn send(self: &Rc<Self>, message: &ToViewer) {
        let mut viewer = self.viewer.borrow_mut();
        let Some(conn) = viewer.as_mut() else { return };
        if let Err(e) = conn.outbox.push(message) {
            warn!("can't tell the viewer: {e}");
            return;
        }
        if conn.write.is_some() {
            if conn.outbox.len() > UNREAD_FRAMES {
                warn!("the viewer reads nothing; counting it as gone");
                drop(viewer);
                let weak = Rc::downgrade(self);
                reactor::current().after(Duration::ZERO, move || {
                    if let Some(keeper) = weak.upgrade() {
                        keeper.detach();
                    }
                });
            }
            return;
        }
        match conn.outbox.flush(&conn.socket) {
            Ok(true) => {}
            Ok(false) => {
                let weak = Rc::downgrade(self);
                conn.write = Some(
                    reactor::current()
                        .watch_writable(&conn.socket, move || weak.upgrade().is_some_and(|keeper| keeper.writable())),
                );
            }
            // It's read as gone once the socket says so.
            Err(e) => debug!("writing to the viewer failed: {e}"),
        }
    }

    /// The viewer's socket takes more. False once all was written.
    fn writable(&self) -> bool {
        let mut viewer = self.viewer.borrow_mut();
        let Some(conn) = viewer.as_mut() else { return false };
        match conn.outbox.flush(&conn.socket) {
            Ok(false) => true,
            _ => {
                conn.write = None;
                false
            }
        }
    }

    /// What the compositor tells its views: the viewer's, while there is
    /// one. Without one, what asks for an answer is answered as a viewer
    /// that can't would.
    fn event(self: &Rc<Self>, view: Option<ViewId>, event: Event) {
        if let Event::Exited { .. } = event {
            self.check_soon();
        }
        if self.viewer.borrow().is_some() {
            self.send(&ToViewer::Event { view, event });
            return;
        }
        match event {
            Event::StartDrag { .. } => self.server.request(Request::DragEnded { finished: false }),
            Event::Export { export } => {
                let n = self.exported.replace(self.exported.get() + 1);
                let handle = format!("insulr-{}-{n}", self.record.id);
                self.server.request(Request::Exported { export, handle });
            }
            // What else wants an answer reads from the host, which ends
            // with nothing read as its descriptor closes here.
            _ => {}
        }
    }

    /// Stop the programs, then end.
    fn close(self: &Rc<Self>) {
        if self.closing.get().is_some() {
            return;
        }
        self.closing.set(Some(Instant::now()));
        self.server.terminate();
        self.server.hang_up();
        self.check_soon();
    }

    fn check_soon(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        reactor::current().after(Duration::ZERO, move || {
            if let Some(keeper) = weak.upgrade() {
                keeper.check();
            }
        });
    }

    /// Whether it's done: closing and its programs have ended, or have had
    /// their time; or its last program ended and nothing is left to show.
    fn check(&self) {
        let programs = !self.server.children().is_empty() || self.server.stopping();
        if let Some(since) = self.closing.get() {
            if !programs || since.elapsed() >= CLOSE_WITHIN {
                self.done.set(true);
            }
            return;
        }
        let windows = self.server.with_state(|s| !s.windows.is_empty());
        let others = self.server.adopted() > 0;
        let had = self.started.get() || self.viewer.borrow().is_none();
        if had && !programs && !windows && !others {
            self.done.set(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::FileExt;
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc;

    use super::*;
    use crate::proto::{Pixels, Source};
    use crate::testing::{self, Do, Done};

    /// Writes the whole of `message`, however little the socket takes at once.
    fn write(socket: &UnixStream, message: &ToKeeper) {
        let mut outbox = Outbox::default();
        outbox.push(message).unwrap();
        while !outbox.flush(socket).unwrap() {
            std::thread::yield_now();
        }
    }

    /// A viewer, on a socket that blocks.
    struct Viewer {
        stream: UnixStream,
        inbox: Inbox,
        frame: u32,
    }

    impl Viewer {
        fn send(&self, message: &ToKeeper) {
            write(&self.stream, message);
        }

        fn request(&self, request: Request) {
            self.send(&ToKeeper::Request(request));
        }

        /// What the keeper says next, within five seconds.
        fn next(&mut self) -> ToViewer {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some((json, fds)) = self.inbox.frame().unwrap() {
                    return wire::decode(&json, fds).unwrap();
                }
                assert!(Instant::now() < until, "the keeper said nothing");
                fds::wait_readable(&self.stream, Some(Duration::from_millis(100))).unwrap();
                assert!(self.inbox.fill(&self.stream).unwrap(), "the keeper hung up");
            }
        }

        /// What it's told until `wanted` is, drawing each frame it's asked
        /// to, as a view's frame clock would.
        fn until(&mut self, view: ViewId, wanted: impl Fn(&Event) -> bool) -> Vec<Event> {
            let mut told = Vec::new();
            loop {
                let ToViewer::Event { event, .. } = self.next() else { continue };
                if matches!(event, Event::Layout(_) | Event::Tree { .. } | Event::Redraw) {
                    self.frame += 1;
                    let (time, frame) = (self.frame * 16, self.frame as i64);
                    self.request(Request::Frame { view, time, frame, frame_time: frame * 16_000 });
                }
                let done = wanted(&event);
                told.push(event);
                if done {
                    return told;
                }
            }
        }
    }

    /// The first pixel of each shared memory buffer told of, by number.
    fn pixels(told: &[Event]) -> Vec<(u64, [u8; 4])> {
        let mut found = Vec::new();
        for event in told {
            let Event::Buffer { id, source: Source::Shm { pixels: Pixels::Mapped { fd, .. }, .. }, .. } = event else {
                continue;
            };
            let mut px = [0u8; 4];
            std::fs::File::from(fd.0.try_clone().unwrap()).read_exact_at(&mut px, 0).unwrap();
            found.push((*id, px));
        }
        found
    }

    fn step(steps: &mpsc::Sender<Do>, done: &mpsc::Receiver<Done>, what: Do) -> Done {
        steps.send(what).unwrap();
        done.recv_timeout(Duration::from_secs(5)).expect("the test client didn't answer")
    }

    // A keeper keeps a window once its viewer goes: the window is told
    // it's suspended and still gets frame callbacks. A viewer that comes
    // to its socket is told what the view shows, the last buffers drawn
    // included, and the window is no longer suspended. Told to close over
    // its socket, the keeper ends and takes its record away.
    #[test]
    fn a_keeper_shows_its_window_again_to_the_next_viewer() {
        let id = format!("test-{}", insulr_core::terminals::new_id());
        let (ours, theirs) = UnixStream::pair().unwrap();
        let keeper = std::thread::spawn(move || run(theirs.into()));
        let mut viewer = Viewer { stream: ours, inbox: Inbox::default(), frame: 0 };
        let create = Create { id: id.clone(), socket: apps::wayland_name(&id), ..Create::default() };
        viewer.send(&ToKeeper::Create(create));
        let ToViewer::Hello(hello) = viewer.next() else { panic!("no hello") };
        assert!(hello.views.is_empty());
        let view = 7;
        viewer.request(Request::AddView { view, width: 300, height: 200, scale: 1.0 });
        viewer.request(Request::Mapped { view, mapped: true });
        let record = apps::get(&id).expect("the keeper's record");
        assert_eq!(record.socket, hello.path);

        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
        let runtime = runtime.unwrap_or_else(|| insulr_core::paths::private_runtime_dir().unwrap());
        let stream = UnixStream::connect(runtime.join(&hello.socket)).unwrap();
        let (steps, rx) = mpsc::channel();
        let done = testing::run(stream, rx);
        assert_eq!(step(&steps, &done, Do::Draw), Done::Drawn);
        let told = viewer.until(view, |e| matches!(e, Event::Layout(l) if !l.windows.is_empty()));
        let mut drawn: Vec<[u8; 4]> = pixels(&told).into_iter().map(|(_, px)| px).collect();
        drawn.sort();
        assert_eq!(drawn, vec![[0, 0, 255, 255], [0, 255, 0, 255]]);

        // Another viewer coming meanwhile is told this one shows it and
        // hung up on, and this one goes on showing it.
        let mut other = UnixStream::connect(&hello.path).unwrap();
        write(&other, &ToKeeper::Attach);
        other.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut said = Vec::new();
        std::io::Read::read_to_end(&mut other, &mut said).unwrap();
        assert!(matches!(wire::decode::<ToViewer>(&said[8..], Vec::new()).unwrap(), ToViewer::Shown));
        assert_eq!(step(&steps, &done, Do::Redraw), Done::Redrawn);
        let told = viewer.until(view, |e| matches!(e, Event::Buffer { .. }));
        assert_eq!(pixels(&told).into_iter().map(|(_, px)| px).collect::<Vec<_>>(), vec![[255, 0, 0, 255]]);

        drop(viewer);
        assert_eq!(step(&steps, &done, Do::AwaitSuspended(true)), Done::Suspended(true));
        assert_eq!(step(&steps, &done, Do::Redraw), Done::Redrawn);
        assert_eq!(step(&steps, &done, Do::AwaitFrame), Done::Framed);

        let stream = UnixStream::connect(&hello.path).unwrap();
        let mut viewer = Viewer { stream, inbox: Inbox::default(), frame: 0 };
        viewer.send(&ToKeeper::Attach);
        let ToViewer::Hello(again) = viewer.next() else { panic!("no hello") };
        assert_eq!(again.views.iter().map(|(v, info)| (*v, info.windows.len())).collect::<Vec<_>>(), vec![(view, 1)]);
        viewer.request(Request::AddView { view, width: 1, height: 1, scale: 1.0 });
        viewer.request(Request::Mapped { view, mapped: true });
        let told = viewer.until(view, |e| matches!(e, Event::Layout(l) if !l.windows.is_empty()));
        let mut drawn: Vec<[u8; 4]> = pixels(&told).into_iter().map(|(_, px)| px).collect();
        drawn.sort();
        // The window's blue, drawn while nobody showed it, and its green
        // subsurface's.
        assert_eq!(drawn, vec![[0, 255, 0, 255], [255, 0, 0, 255]]);
        assert!(told.iter().any(|e| matches!(e, Event::Windows(info) if info.windows.len() == 1)));
        assert_eq!(step(&steps, &done, Do::AwaitSuspended(false)), Done::Suspended(false));
        // The size it had, not the unallocated widget's.
        viewer.request(Request::CloseWindow { window: again_window(&told) });
        assert_eq!(step(&steps, &done, Do::AwaitClose), Done::Closed { size: (300, 200) });

        apps::close(&record).unwrap();
        keeper.join().unwrap().unwrap();
        assert!(apps::get(&id).is_none());
        assert!(!record.socket.exists());
    }

    fn again_window(told: &[Event]) -> u64 {
        told.iter()
            .rev()
            .find_map(|e| match e {
                Event::Windows(info) => info.windows.first().map(|w| w.id),
                _ => None,
            })
            .expect("a window")
    }

    // Nobody else stops what a program leaves behind.
    #[test]
    fn a_keeper_stays_until_a_programs_helpers_have_ended() {
        let id = format!("test-{}", insulr_core::terminals::new_id());
        let (ours, theirs) = UnixStream::pair().unwrap();
        let keeper = std::thread::spawn(move || run(theirs.into()));
        let mut viewer = Viewer { stream: ours, inbox: Inbox::default(), frame: 0 };
        viewer.send(&ToKeeper::Create(Create { id: id.clone(), socket: apps::wayland_name(&id), ..Create::default() }));
        let ToViewer::Hello(_) = viewer.next() else { panic!("no hello") };
        viewer.request(Request::AddView { view: 7, width: 300, height: 200, scale: 1.0 });
        let said = std::env::temp_dir().join(format!("insulr-keeper-{id}"));
        let launch = testing::with_stubborn_helper(&said);
        viewer.send(&ToKeeper::Call { id: 1, call: Call::Spawn { view: 7, launch } });
        let from = Instant::now();
        while !said.exists() {
            assert!(from.elapsed() < Duration::from_secs(10), "the helper didn't start");
            std::thread::sleep(Duration::from_millis(10));
        }
        let helper: i32 = std::fs::read_to_string(&said).unwrap().trim().parse().unwrap();
        let _ = std::fs::remove_file(&said);
        viewer.request(Request::Terminate);
        keeper.join().unwrap().unwrap();
        let from = Instant::now();
        while insulr_core::signals::runs(helper) {
            assert!(from.elapsed() < Duration::from_secs(1), "the helper stays");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    // What a viewer sends to close a keeper is what `insulr_core::apps`
    // writes, which can't use this crate.
    #[test]
    fn close_is_framed_as_the_records_say() {
        let (frame, fds) = wire::encode(&ToKeeper::Close).unwrap();
        assert!(fds.is_empty());
        assert_eq!(&frame[8..], apps::CLOSE);
    }
}
