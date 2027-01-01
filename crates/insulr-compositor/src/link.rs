//! How the GTK side of a compositor reaches the side that has the Wayland
//! display and the programs, in the messages of `insulr_keeper::proto`:
//! a server in this process, or a keeper, a process of its own that
//! outlives this one (see `insulr_keeper::keeper`). What an in-process
//! server waits on is behind the thread's reactor, which GLib's main loop
//! polls here; a keeper's messages come on a socket GLib watches.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk::glib;
use insulr_core::child::Starts;
use insulr_core::{apps, fds, wrapped};
use insulr_keeper::proto::{Call, Event, Reply, Request, ViewId};
use insulr_keeper::reactor::{self, Reactor};
use insulr_keeper::wire::{self, Create, Hello, Inbox, Outbox, ToKeeper, ToViewer};
use insulr_keeper::{Options, Server};
use rustix::event::PollFlags;
use rustix::io::ioctl_fionbio;
use rustix::net::{Shutdown, shutdown};
use tracing::{debug, info, warn};

use crate::files::FileMap;
use crate::render::Store;

/// How long a call waits for a keeper's answer.
const ANSWERED_WITHIN: Duration = Duration::from_secs(10);
/// How long a viewer coming to a keeper waits to be told what it shows.
const HELLO_WITHIN: Duration = Duration::from_secs(2);

type Sink = Rc<dyn Fn(Option<ViewId>, Event)>;

/// Why the compositor a keeper keeps can't be shown here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unattached {
    /// Another viewer shows it, which only one does at a time: another
    /// Insulr, on this machine.
    Shown,
    /// It isn't there, or doesn't answer as one this can show does.
    Unreachable,
}

pub struct Link {
    backend: Backend,
    /// What the compositor last said its views draw.
    pub store: RefCell<Store>,
    /// Maps the files that pass between the host and programs on another
    /// computer (see `FileMap`).
    file_map: RefCell<Option<Rc<FileMap>>>,
}

enum Backend {
    Local(Rc<Server>),
    Kept(Rc<Keeper>),
}

/// A keeper, as its viewer sees it.
pub struct Keeper {
    id: String,
    socket: OwnedFd,
    /// The Wayland socket's name.
    wayland: String,
    inbox: RefCell<Inbox>,
    outbox: RefCell<Outbox>,
    sink: RefCell<Option<Sink>>,
    /// Whether the sink has all the keeper said before there was one, and
    /// what it said till then.
    heard: Cell<bool>,
    early: RefCell<VecDeque<(Option<ViewId>, Event)>>,
    /// Called once, as the keeper goes.
    on_gone: RefCell<Option<Box<dyn FnOnce()>>>,
    gone: Cell<bool>,
    next_call: Cell<u64>,
    replies: RefCell<HashMap<u64, Reply>>,
    /// What it said as this viewer came.
    hello: RefCell<Option<Hello>>,
    /// It said another viewer shows it, as this one came.
    shown: Cell<bool>,
    read: RefCell<Option<glib::SourceId>>,
    write: RefCell<Option<glib::SourceId>>,
}

thread_local! {
    static DRIVEN: Cell<bool> = const { Cell::new(false) };
}

/// Has GLib's main loop run the thread's reactor when something waits
/// there, from now on.
pub fn drive() -> std::io::Result<Rc<Reactor>> {
    let reactor = reactor::start()?;
    if !DRIVEN.replace(true) {
        let driven = reactor.clone();
        glib_unix::unix_fd_add_local(reactor.fd(), glib::IOCondition::IN, move |_, _| {
            driven.turn(Some(Duration::ZERO));
            glib::ControlFlow::Continue
        });
    }
    Ok(reactor)
}

/// The link `weak` holds, while it's there and its compositor hasn't
/// stopped.
pub fn live(weak: &Weak<Link>) -> Option<Rc<Link>> {
    weak.upgrade().filter(|link| !link.stopped())
}

impl Link {
    /// A compositor in this process, whose programs' output is kept under
    /// an id of its own.
    pub fn local(mut options: Options) -> std::io::Result<Rc<Link>> {
        options.output.get_or_insert_with(|| apps::output(&insulr_core::terminals::new_id()));
        let server = Server::new(options)?;
        drive()?;
        Ok(Rc::new(Link { backend: Backend::Local(server), store: RefCell::default(), file_map: RefCell::new(None) }))
    }

    /// A compositor in a keeper started for it now, which writes a record
    /// of itself with `argv` and `meta` (see `insulr_core::apps`).
    pub fn keep(options: Options, argv: Vec<String>, meta: String) -> std::io::Result<Rc<Link>> {
        let id = insulr_core::terminals::new_id();
        let (ours, theirs) = UnixStream::pair()?;
        let create = Create {
            id: id.clone(),
            socket: apps::wayland_name(&id),
            argv: argv.clone(),
            meta,
            keymap: options.keymap,
            repeat: options.repeat,
        };
        start_keeper(theirs.into(), &argv)?;
        let keeper = Keeper::new(id, ours.into(), create.socket.clone())?;
        keeper.send(&ToKeeper::Create(create));
        Ok(Rc::new(Link { backend: Backend::Kept(keeper), store: RefCell::default(), file_map: RefCell::new(None) }))
    }

    /// The compositor keeper `id` keeps, which this becomes the viewer of,
    /// with what the keeper said as it came; why not when it can't.
    pub fn attach(id: &str) -> Result<(Rc<Link>, Hello), Unattached> {
        let record = apps::get(id).ok_or(Unattached::Unreachable)?;
        if record.protocol != wire::PROTOCOL {
            warn!("keeper {id} speaks version {} of its messages, not {}", record.protocol, wire::PROTOCOL);
            return Err(Unattached::Unreachable);
        }
        let stream = match UnixStream::connect(&record.socket) {
            Ok(stream) => stream,
            Err(e) => {
                debug!("no keeper {id}: {e}");
                return Err(Unattached::Unreachable);
            }
        };
        let keeper = Keeper::new(id.to_string(), stream.into(), String::new()).map_err(|_| Unattached::Unreachable)?;
        keeper.send(&ToKeeper::Attach);
        let until = Instant::now() + HELLO_WITHIN;
        while keeper.hello.borrow().is_none() && !keeper.shown.get() && !keeper.gone.get() && Instant::now() < until {
            keeper.wait_readable(until);
            keeper.read();
        }
        let hello = keeper.hello.borrow().clone();
        let Some(hello) = hello else {
            keeper.shutdown();
            if keeper.shown.get() {
                debug!("another viewer shows keeper {id}");
                return Err(Unattached::Shown);
            }
            warn!("keeper {id} didn't say what it shows");
            return Err(Unattached::Unreachable);
        };
        let link =
            Rc::new(Link { backend: Backend::Kept(keeper), store: RefCell::default(), file_map: RefCell::new(None) });
        Ok((link, hello))
    }

    /// Where what the compositor tells its views goes.
    pub fn set_sink(&self, sink: impl Fn(Option<ViewId>, Event) + 'static) {
        match &self.backend {
            Backend::Local(server) => server.set_sink(sink),
            Backend::Kept(keeper) => {
                *keeper.sink.borrow_mut() = Some(Rc::new(sink));
                keeper.hand_on_early();
            }
        }
    }

    /// Calls `f` once, if the keeper goes before the link does.
    pub fn connect_gone(&self, f: impl FnOnce() + 'static) {
        if let Backend::Kept(keeper) = &self.backend {
            *keeper.on_gone.borrow_mut() = Some(Box::new(f));
        }
    }

    /// Whether the compositor stopped for good (see `Server::stopped`), or
    /// its keeper has gone.
    pub fn stopped(&self) -> bool {
        match &self.backend {
            Backend::Local(server) => server.stopped(),
            Backend::Kept(keeper) => keeper.gone.get(),
        }
    }

    /// The keeper's id, when a keeper has the compositor.
    pub fn keeper(&self) -> Option<&str> {
        match &self.backend {
            Backend::Local(_) => None,
            Backend::Kept(keeper) => Some(&keeper.id),
        }
    }

    pub fn request(&self, request: Request) {
        match &self.backend {
            Backend::Local(server) => server.request(request),
            Backend::Kept(keeper) => {
                if !keeper.gone.get() {
                    keeper.send(&ToKeeper::Request(request));
                }
            }
        }
    }

    pub fn call(&self, call: Call) -> Option<Reply> {
        match &self.backend {
            Backend::Local(server) => Some(server.call(call)),
            Backend::Kept(keeper) => keeper.call(call),
        }
    }

    /// The Wayland socket's name in `XDG_RUNTIME_DIR`.
    pub fn socket_name(&self) -> String {
        match &self.backend {
            Backend::Local(server) => server.socket_name().to_string(),
            Backend::Kept(keeper) => keeper.wayland.clone(),
        }
    }

    /// Where what its programs write to their standard output and error is
    /// kept (see `insulr_core::apps::output`).
    pub fn output(&self) -> Option<PathBuf> {
        match &self.backend {
            Backend::Local(server) => server.output_path().map(PathBuf::from),
            Backend::Kept(keeper) => Some(apps::output(&keeper.id)),
        }
    }

    /// With `Some`, the files that pass between the host and the programs
    /// are mapped, for programs running on another computer (see
    /// `FileMap`).
    pub fn set_file_map(&self, map: Option<FileMap>) {
        // Dropped once nothing is borrowed: it may hold what holds this.
        drop(self.file_map.replace(map.map(Rc::new)));
    }

    pub fn file_map(&self) -> Option<Rc<FileMap>> {
        self.file_map.borrow().clone()
    }

    /// Stop listening and watching the display; for a keeper, stop being
    /// its viewer, which leaves it running.
    pub fn shutdown(&self) {
        match &self.backend {
            Backend::Local(server) => server.shutdown(),
            Backend::Kept(keeper) => keeper.shutdown(),
        }
        drop(self.file_map.take());
    }
}

/// The keeper's program: beside this one's, or for one run from cargo's
/// `deps` or `examples`, a directory up.
fn keeper_program() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let here = exe.with_file_name("insulr-keeper");
    if here.exists() {
        return here;
    }
    exe.parent().and_then(|dir| dir.parent()).map(|up| up.join("insulr-keeper")).filter(|p| p.exists()).unwrap_or(here)
}

/// Starts a keeper with `viewer` its end of the connection to this
/// process, in a session of its own, so it outlives this one, and in the
/// scope that the program it will run would have had (see `scope`).
fn start_keeper(viewer: OwnedFd, argv: &[String]) -> std::io::Result<()> {
    let program = keeper_program();
    let mut cmd = std::process::Command::new(&program);
    cmd.args(["--viewer-fd", &viewer.as_raw_fd().to_string()]);
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null());
    // Programs it starts look for this one's display, not the desktop's.
    for var in ["DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"] {
        cmd.env_remove(var);
    }
    wrapped::undo(&mut cmd).own_session().passes(viewer).lowers_file_limit();
    let words: Vec<OsString> = argv.iter().map(OsString::from).collect();
    insulr_keeper::scope::starting(&words, &mut cmd);
    let child = cmd.spawn().map_err(|e| std::io::Error::other(format!("{}: {e}", program.display())))?;
    let pid = child.id();
    info!("started keeper {pid}");
    // Reaped as it ends; it may well outlive this process.
    glib::child_watch_add_local(glib::Pid(pid as i32), move |_, status| {
        debug!("keeper {pid} ended with status {status}");
    });
    std::mem::forget(child);
    Ok(())
}

impl Keeper {
    fn new(id: String, socket: OwnedFd, wayland: String) -> std::io::Result<Rc<Keeper>> {
        ioctl_fionbio(&socket, true)?;
        let keeper = Rc::new(Keeper {
            id,
            socket,
            wayland,
            inbox: RefCell::default(),
            outbox: RefCell::default(),
            sink: RefCell::new(None),
            heard: Cell::new(false),
            early: RefCell::default(),
            on_gone: RefCell::new(None),
            gone: Cell::new(false),
            next_call: Cell::new(1),
            replies: RefCell::default(),
            hello: RefCell::new(None),
            shown: Cell::new(false),
            read: RefCell::new(None),
            write: RefCell::new(None),
        });
        let weak = Rc::downgrade(&keeper);
        let condition = glib::IOCondition::IN | glib::IOCondition::HUP | glib::IOCondition::ERR;
        let read =
            glib_unix::unix_fd_add_local(keeper.socket.as_raw_fd(), condition, move |_, _| match weak.upgrade() {
                Some(keeper) => {
                    keeper.read();
                    if !keeper.gone.get() {
                        return glib::ControlFlow::Continue;
                    }
                    keeper.read.take();
                    glib::ControlFlow::Break
                }
                None => glib::ControlFlow::Break,
            });
        *keeper.read.borrow_mut() = Some(read);
        Ok(keeper)
    }

    fn send(self: &Rc<Self>, message: &ToKeeper) {
        if let Err(e) = self.outbox.borrow_mut().push(message) {
            warn!("can't tell keeper {}: {e}", self.id);
            return;
        }
        if self.write.borrow().is_none() {
            self.flush();
        }
    }

    /// Writes what the socket takes, and the rest once it takes more.
    fn flush(self: &Rc<Self>) {
        let written = self.outbox.borrow_mut().flush(&self.socket);
        match written {
            Ok(true) => {
                if let Some(source) = self.write.take() {
                    source.remove();
                }
            }
            Ok(false) => {
                if self.write.borrow().is_some() {
                    return;
                }
                let weak = Rc::downgrade(self);
                let source =
                    glib_unix::unix_fd_add_local(self.socket.as_raw_fd(), glib::IOCondition::OUT, move |_, _| {
                        let Some(keeper) = weak.upgrade() else { return glib::ControlFlow::Break };
                        let done = keeper.outbox.borrow_mut().flush(&keeper.socket);
                        match done {
                            Ok(false) => glib::ControlFlow::Continue,
                            _ => {
                                keeper.write.take();
                                glib::ControlFlow::Break
                            }
                        }
                    });
                *self.write.borrow_mut() = Some(source);
            }
            // It's read as gone once the socket says so.
            Err(e) => debug!("writing to keeper {} failed: {e}", self.id),
        }
    }

    /// Reads what the keeper said and hands it on.
    fn read(self: &Rc<Self>) {
        if self.gone.get() {
            return;
        }
        let open = self.inbox.borrow_mut().fill(&self.socket).unwrap_or_else(|e| {
            warn!("reading keeper {} failed: {e}", self.id);
            false
        });
        loop {
            let frame = self.inbox.borrow_mut().frame();
            match frame {
                Ok(Some((json, fds))) => match wire::decode::<ToViewer>(&json, fds) {
                    Ok(message) => self.told(message),
                    Err(e) => warn!("keeper {} sent what isn't a message: {e}", self.id),
                },
                Ok(None) => break,
                Err(e) => {
                    warn!("keeper {}'s messages can't be read: {e}", self.id);
                    break;
                }
            }
        }
        if !open {
            self.went();
        }
    }

    fn told(self: &Rc<Self>, message: ToViewer) {
        match message {
            ToViewer::Hello(hello) => *self.hello.borrow_mut() = Some(hello),
            ToViewer::Shown => self.shown.set(true),
            ToViewer::Event { view, event } => {
                // Not borrowed while it runs: what it does can ask again.
                let sink = self.sink.borrow().clone();
                match sink {
                    Some(sink) if self.heard.get() => sink(view, event),
                    _ => self.early.borrow_mut().push_back((view, event)),
                }
            }
            ToViewer::Reply { id, reply } => {
                self.replies.borrow_mut().insert(id, reply);
            }
        }
    }

    /// Hands on what the keeper said before anyone heard it, once the
    /// compositor that's being made is there.
    fn hand_on_early(self: &Rc<Self>) {
        if self.early.borrow().is_empty() && !self.gone.get() {
            self.heard.set(true);
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_full(glib::Priority::DEFAULT, move || {
            let Some(keeper) = weak.upgrade() else { return glib::ControlFlow::Break };
            let Some(sink) = keeper.sink.borrow().clone() else { return glib::ControlFlow::Break };
            loop {
                let next = keeper.early.borrow_mut().pop_front();
                let Some((view, event)) = next else { break };
                sink(view, event);
            }
            keeper.heard.set(true);
            if keeper.gone.get() {
                keeper.tell_gone();
            }
            glib::ControlFlow::Break
        });
    }

    /// The keeper has gone, as when it crashed.
    fn went(self: &Rc<Self>) {
        if self.gone.replace(true) {
            return;
        }
        info!("keeper {} has gone", self.id);
        if let Some(source) = self.write.take() {
            source.remove();
        }
        // What it said before that is heard first.
        if self.heard.get() {
            self.tell_gone();
        }
    }

    fn tell_gone(&self) {
        let on_gone = self.on_gone.take();
        if let Some(f) = on_gone {
            f();
        }
    }

    fn wait_readable(&self, until: Instant) {
        let left = until.saturating_duration_since(Instant::now());
        let _ = fds::wait_readable(&self.socket, Some(left));
    }

    /// Asks and waits for the answer, handing on what the keeper says
    /// meanwhile as it comes, as an in-process server's would be.
    fn call(self: &Rc<Self>, call: Call) -> Option<Reply> {
        if self.gone.get() {
            return None;
        }
        let id = self.next_call.replace(self.next_call.get() + 1);
        self.send(&ToKeeper::Call { id, call });
        let until = Instant::now() + ANSWERED_WITHIN;
        loop {
            if let Some(reply) = self.replies.borrow_mut().remove(&id) {
                return Some(reply);
            }
            if self.gone.get() || Instant::now() >= until {
                warn!("keeper {} didn't answer", self.id);
                return None;
            }
            if !self.outbox.borrow().is_empty() {
                let written = self.outbox.borrow_mut().flush(&self.socket);
                if written.is_err() {
                    self.went();
                    return None;
                }
                let either = PollFlags::IN | PollFlags::OUT;
                let _ = fds::wait_for(&self.socket, either, Some(Duration::from_millis(100)));
            } else {
                self.wait_readable(until);
            }
            self.read();
        }
    }

    fn shutdown(&self) {
        self.gone.set(true);
        self.on_gone.take();
        self.sink.take();
        for source in [self.read.take(), self.write.take()].into_iter().flatten() {
            source.remove();
        }
        let _ = shutdown(&self.socket, Shutdown::Both);
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        for source in [self.read.take(), self.write.take()].into_iter().flatten() {
            source.remove();
        }
    }
}

#[cfg(test)]
mod tests {
    use insulr_keeper::proto::Target;

    use super::*;

    // One after the other, as both use the main loop.
    #[test]
    fn keepers_are_heard() {
        what_a_keeper_says_first_is_heard();
        a_keeper_is_heard_before_it_has_gone();
    }

    // What the keeper says with its hello comes before there's a compositor
    // to tell, and is told once there is, before what it says next.
    fn what_a_keeper_says_first_is_heard() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let context = glib::MainContext::default();
        let keeper = Keeper::new("test".into(), ours.into(), String::new()).unwrap();
        let says = |message: ToViewer| {
            let mut outbox = Outbox::default();
            outbox.push(&message).unwrap();
            assert!(outbox.flush(&theirs).unwrap());
        };
        let copied = |mime: &str| {
            let event = Event::ClientSelection { target: Target::Clipboard, mimes: vec![mime.into()], again: true };
            ToViewer::Event { view: None, event }
        };
        says(ToViewer::Hello(Hello::default()));
        says(copied("first"));
        keeper.read();
        assert!(keeper.hello.borrow().is_some());
        let link =
            Link { backend: Backend::Kept(keeper.clone()), store: RefCell::default(), file_map: RefCell::new(None) };
        let heard: Rc<RefCell<Vec<String>>> = Rc::default();
        let hears = heard.clone();
        link.set_sink(move |_, event| {
            if let Event::ClientSelection { mimes, .. } = event {
                hears.borrow_mut().extend(mimes);
            }
        });
        says(copied("second"));
        keeper.read();
        assert!(heard.borrow().is_empty(), "the compositor is still being made");
        while context.iteration(false) {}
        assert_eq!(*heard.borrow(), ["first", "second"]);
        says(copied("third"));
        keeper.read();
        assert_eq!(*heard.borrow(), ["first", "second", "third"]);
    }

    // Its program ended by itself, and wasn't stopped with the keeper.
    fn a_keeper_is_heard_before_it_has_gone() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let keeper = Keeper::new("test".into(), ours.into(), String::new()).unwrap();
        let mut outbox = Outbox::default();
        outbox.push(&ToViewer::Event { view: None, event: Event::IdleInhibit(false) }).unwrap();
        outbox.push(&ToViewer::Event { view: None, event: Event::Exited { pid: 7, view: 1, status: 0 } }).unwrap();
        assert!(outbox.flush(&theirs).unwrap());
        theirs.shutdown(std::net::Shutdown::Both).unwrap();
        keeper.read();
        assert!(keeper.gone.get());
        let link = Link { backend: Backend::Kept(keeper), store: RefCell::default(), file_map: RefCell::new(None) };
        let heard: Rc<RefCell<Vec<&str>>> = Rc::default();
        let hears = heard.clone();
        link.set_sink(move |_, event| {
            hears.borrow_mut().push(if matches!(event, Event::Exited { .. }) { "ended" } else { "said" });
        });
        let hears = heard.clone();
        link.connect_gone(move || hears.borrow_mut().push("gone"));
        while glib::MainContext::default().iteration(false) {}
        assert_eq!(*heard.borrow(), ["said", "ended", "gone"]);
    }
}
