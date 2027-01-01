//! Owns the Wayland display and compositor state, the listening socket and
//! the programs started in it. What it waits on is the thread's reactor's
//! (see `reactor`), so the compositor wakes when a client writes and
//! nothing polls. What shows the compositor asks with [`Request`]s and
//! [`Call`]s and is told with [`Event`]s, through the sink.

use std::cell::{Cell, RefCell};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;

use insulr_core::child::{self, Starts};
use insulr_core::signals::{self, Signal};
use insulr_core::wrapped;
use smithay::reexports::wayland_server::backend::{ClientId, DisconnectReason};
use smithay::reexports::wayland_server::{Client, Display, ListeningSocket};
use tracing::{debug, error, info, warn};

use crate::output::Output;
use crate::proto::{Call, Event, Launch, Reply, Request, ViewId};
use crate::reactor::{self, Token};
use crate::security::{Listen, Sandbox};
use crate::state::{ClientState, State, Work};
use crate::xwayland::XDisplay;

/// How long after a picture couldn't be had it's tried again.
const TRY_AGAIN: Duration = Duration::from_millis(500);

/// Receives what the compositor tells its views, with the view each is for
/// (`None` for every view).
type Sink = Rc<dyn Fn(Option<ViewId>, Event)>;

/// How a server starts.
#[derive(Default)]
pub struct Options {
    /// The host's keymap, as xkb text; xkbcommon's default without one.
    pub keymap: Option<String>,
    /// Key repeat delay (ms) and rate (keys per second).
    pub repeat: Option<(i32, i32)>,
    /// The socket's name in `XDG_RUNTIME_DIR`. Without one it's named
    /// after this process, and no other server has the same.
    pub socket: Option<String>,
    /// The viewer is another process: shared memory buffers reach it as
    /// sealed memory files.
    pub files: bool,
    /// Where what its programs write to their standard output and error is
    /// kept, the last of it (see `insulr_core::apps::output`). Without one
    /// they write where this process does.
    pub output: Option<PathBuf>,
}

/// A commit that waits for its buffer.
struct Acquire {
    client: ClientId,
    signaled: Arc<AtomicBool>,
    source: Token,
}

pub struct Server {
    display: RefCell<Display<State>>,
    state: RefCell<State>,
    socket_path: PathBuf,
    socket_name: String,
    sink: RefCell<Option<Sink>>,
    in_after: Cell<bool>,
    sources: RefCell<Vec<Token>>,
    /// How many clients that connected by themselves (see `adopt`) are
    /// connected, and how many the sink was last told of.
    adopted: Arc<AtomicUsize>,
    adopted_told: Cell<usize>,
    adopted_ids: RefCell<Vec<ClientId>>,
    /// The commits that wait for a buffer (see `wait_acquire`), with their
    /// client.
    acquires: RefCell<Vec<Acquire>>,
    /// A second panic stopped it (see `disconnect_all`).
    stopped: Cell<bool>,
    /// The sockets sandbox engines listen on for their programs (see
    /// `listen_sandbox`).
    sandboxes: RefCell<Vec<Sandboxed>>,
    next_sandbox: Cell<u64>,
    /// Programs started in it, with the view that started each.
    children: RefCell<Vec<(u32, ViewId)>>,
    /// The programs told to stop that run, or whose helpers do.
    stopping: RefCell<Vec<u32>>,
    output: Option<Rc<Output>>,
    /// The xwayland-satellite that serves X11 programs, while they're
    /// allowed (see `Request::X11`), and the display it serves once one
    /// has been started.
    satellite: RefCell<Option<PathBuf>>,
    x11: RefCell<Option<Rc<XDisplay>>>,
}

/// A socket a sandbox engine listens on, while it does.
struct Sandboxed {
    id: u64,
    accept: Option<Token>,
    hang_up: Option<Token>,
    adopted: Option<Arc<AtomicUsize>>,
}

static NEXT_SOCKET: AtomicU32 = AtomicU32::new(0);

impl Server {
    pub fn new(options: Options) -> std::io::Result<Rc<Server>> {
        let reactor = reactor::start()?;
        let mut display: Display<State> = Display::new().map_err(std::io::Error::other)?;
        let poll_fd = display.backend().poll_fd().try_clone_to_owned()?;
        let mut state = State::new(&display.handle(), options.keymap, options.repeat.unwrap_or((500, 33)))?;
        state.scene.files = options.files;
        let runtime = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(runtime) => PathBuf::from(runtime),
            // Not the temporary directory itself, which everyone has.
            None => insulr_core::paths::private_runtime_dir().map_err(std::io::Error::other)?,
        };
        let socket_name = options.socket.unwrap_or_else(|| {
            format!("insulr-wayland-{}-{}", std::process::id(), NEXT_SOCKET.fetch_add(1, Ordering::Relaxed))
        });
        let socket_path = runtime.join(&socket_name);
        let _ = std::fs::remove_file(&socket_path);
        let listener = ListeningSocket::bind_absolute(socket_path.clone()).map_err(std::io::Error::other)?;
        debug!("listening on {}", socket_path.display());

        let server = Rc::new(Server {
            display: RefCell::new(display),
            state: RefCell::new(state),
            socket_path,
            socket_name,
            sink: RefCell::new(None),
            in_after: Cell::new(false),
            sources: RefCell::new(Vec::new()),
            adopted: Arc::default(),
            adopted_told: Cell::new(0),
            adopted_ids: RefCell::new(Vec::new()),
            acquires: RefCell::default(),
            stopped: Cell::new(false),
            sandboxes: RefCell::new(Vec::new()),
            next_sandbox: Cell::new(1),
            children: RefCell::new(Vec::new()),
            stopping: RefCell::default(),
            output: options.output.map(|path| Output::new(path, true)),
            satellite: RefCell::new(None),
            x11: RefCell::new(None),
        });

        let weak = Rc::downgrade(&server);
        let accept = reactor.watch(listener, move |listener| {
            let Some(server) = weak.upgrade() else { return false };
            loop {
                match listener.accept() {
                    Ok(Some(stream)) => server.insert_client(stream, None),
                    Ok(None) => break,
                    Err(e) => {
                        warn!("accepting a client failed: {e}");
                        break;
                    }
                }
            }
            true
        });

        let weak = Rc::downgrade(&server);
        let dispatch = reactor.watch(poll_fd, move |_| {
            let Some(server) = weak.upgrade() else { return false };
            server.dispatch();
            true
        });
        server.sources.borrow_mut().extend([accept, dispatch]);
        Ok(server)
    }

    /// Whether a second panic stopped it (see `disconnect_all`).
    pub fn stopped(&self) -> bool {
        self.stopped.get()
    }

    /// The socket's name in `XDG_RUNTIME_DIR`, for `WAYLAND_DISPLAY`.
    pub fn socket_name(&self) -> &str {
        &self.socket_name
    }

    /// Where what its programs write is kept (see `Options::output`).
    pub fn output_path(&self) -> Option<&Path> {
        self.output.as_ref().map(|output| output.path())
    }

    /// Where what the views are told goes.
    pub fn set_sink(&self, sink: impl Fn(Option<ViewId>, Event) + 'static) {
        *self.sink.borrow_mut() = Some(Rc::new(sink));
    }

    /// The programs it started that are still running, with the view each
    /// was started for.
    pub fn children(&self) -> Vec<(u32, ViewId)> {
        self.children.borrow().clone()
    }

    /// Whether a program that was told to stop runs, or one of its helpers.
    pub fn stopping(&self) -> bool {
        let children = self.children.borrow();
        let mut stopping = self.stopping.borrow_mut();
        stopping.retain(|pid| children.iter().any(|(p, _)| p == pid) || signals::group_runs(*pid as i32));
        !stopping.is_empty()
    }

    /// Does what a view asks, then tells the views what came of it.
    pub fn request(self: &Rc<Self>, request: Request) {
        if self.stopped() {
            return;
        }
        let rest = self.state.borrow_mut().apply(request);
        match rest {
            Ok(()) => {}
            Err(Request::X11 { satellite }) => *self.satellite.borrow_mut() = satellite,
            Err(Request::Adopt { stream, data_control }) => self.adopt(UnixStream::from(stream.0), data_control),
            Err(Request::HangUp) => self.hang_up(),
            Err(Request::Terminate) => self.terminate(),
            Err(other) => debug!("nothing does {other:?}"),
        }
        self.after();
    }

    /// Answers what a view asks.
    pub fn call(self: &Rc<Self>, call: Call) -> Reply {
        match call {
            Call::Spawn { view, launch } => {
                let spawned = match self.stopped() {
                    true => Err("no compositor".to_string()),
                    false => self.spawn(view, launch).map_err(|e| e.to_string()),
                };
                self.after();
                Reply::Spawned(spawned)
            }
            Call::Claim { view, app_id, only_token } => {
                let token = match self.stopped() {
                    true => String::new(),
                    false => self.with_state(|s| s.claim_window(view, app_id, only_token)),
                };
                Reply::Claimed(token)
            }
        }
    }

    /// Add a client, started by `view` when a view started it.
    pub fn insert_client(&self, stream: UnixStream, view: Option<ViewId>) {
        let display = self.display.borrow();
        let data = ClientState { view, ..Default::default() };
        if let Err(e) = display.handle().insert_client(stream, Arc::new(data)) {
            warn!("adding a client failed: {e}");
        }
    }

    /// Add a client that connected by itself, to a socket of the host's
    /// (see `Listener`), which no view started: its windows wait for a
    /// view to show them. With `data_control`, it's offered the data control
    /// protocols.
    pub fn adopt(self: &Rc<Self>, stream: UnixStream, data_control: bool) {
        let data = ClientState { adopted: Some(self.adopted.clone()), data_control, ..Default::default() };
        self.adopted.fetch_add(1, Ordering::Relaxed);
        match self.display.borrow().handle().insert_client(stream, Arc::new(data)) {
            Ok(client) => self.adopted_ids.borrow_mut().push(client.id()),
            Err(e) => {
                self.adopted.fetch_sub(1, Ordering::Relaxed);
                warn!("adding a client failed: {e}");
            }
        }
        self.after();
    }

    /// Takes the programs that connect to a socket a sandbox engine made a
    /// security context for, until the engine hangs up. They are clients
    /// as the one that made it is, started by its view, or connected by
    /// themselves when it did; the socket counts as one of those meanwhile,
    /// so a compositor kept for such a client is kept for its sandbox too.
    fn listen_sandbox(self: &Rc<Self>, listen: Listen) {
        let Listen { socket, close, sandbox, view, adopted } = listen;
        if let Err(e) = socket.set_nonblocking(true) {
            warn!("can't listen for the programs of the {sandbox}: {e}");
            return;
        }
        if let Some(count) = &adopted {
            count.fetch_add(1, Ordering::Relaxed);
        }
        let id = self.next_sandbox.replace(self.next_sandbox.get() + 1);
        let weak = Rc::downgrade(self);
        let joined = adopted.clone();
        let reactor = reactor::current();
        let accept = reactor.watch(socket, move |socket| {
            let Some(server) = weak.upgrade() else { return false };
            loop {
                match socket.accept() {
                    Ok((stream, _)) => server.insert_sandboxed(stream, &sandbox, view, joined.clone()),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) => {
                        warn!("accepting a sandboxed client failed: {e}");
                        break;
                    }
                }
            }
            server.after();
            true
        });
        let weak = Rc::downgrade(self);
        let hang_up = reactor.watch(close, move |_| {
            if let Some(server) = weak.upgrade() {
                server.stop_sandbox(id);
            }
            false
        });
        self.sandboxes.borrow_mut().push(Sandboxed { id, accept: Some(accept), hang_up: Some(hang_up), adopted });
    }

    pub(crate) fn insert_sandboxed(
        &self,
        stream: UnixStream,
        sandbox: &Arc<Sandbox>,
        view: Option<ViewId>,
        adopted: Option<Arc<AtomicUsize>>,
    ) {
        let data = ClientState { view, adopted: adopted.clone(), sandbox: Some(sandbox.clone()), ..Default::default() };
        if let Some(count) = &adopted {
            count.fetch_add(1, Ordering::Relaxed);
        }
        match self.display.borrow().handle().insert_client(stream, Arc::new(data)) {
            Ok(client) => {
                info!("a program of the {sandbox} connected");
                if adopted.is_some() {
                    self.adopted_ids.borrow_mut().push(client.id());
                }
            }
            Err(e) => {
                if let Some(count) = &adopted {
                    count.fetch_sub(1, Ordering::Relaxed);
                }
                warn!("adding a sandboxed client failed: {e}");
            }
        }
    }

    /// The sandbox engine hung up: no more of its programs are taken.
    fn stop_sandbox(self: &Rc<Self>, id: u64) {
        let gone = {
            let mut sandboxes = self.sandboxes.borrow_mut();
            let at = sandboxes.iter().position(|s| s.id == id);
            at.map(|at| sandboxes.remove(at))
        };
        let Some(mut gone) = gone else { return };
        // It removes itself as it returns.
        gone.hang_up = None;
        if let Some(accept) = gone.accept.take() {
            reactor::current().remove(accept);
        }
        if let Some(count) = &gone.adopted {
            count.fetch_sub(1, Ordering::Relaxed);
        }
        debug!("a sandbox engine stopped listening");
        self.after();
    }

    /// A commit waits until `fd` says its buffer's acquire point has
    /// signaled, when `signal` lets it go on.
    fn wait_acquire(self: &Rc<Self>, fd: Arc<OwnedFd>, signal: Arc<AtomicBool>, client: Client) {
        let weak = Rc::downgrade(self);
        let (id, signaled) = (client.id(), signal.clone());
        let source = reactor::current().watch(fd, move |_| {
            signal.store(true, Ordering::SeqCst);
            if let Some(server) = weak.upgrade().filter(|s| !s.stopped()) {
                server.with_state(|s| s.acquired(&client));
            }
            false
        });
        self.acquires.borrow_mut().push(Acquire { client: id, signaled, source });
    }

    /// Forgets the waits that are over, and those of clients that went,
    /// whose points may never signal.
    fn forget_acquires(&self) {
        let mut acquires = self.acquires.borrow_mut();
        if acquires.is_empty() {
            return;
        }
        let handle = self.display.borrow().handle().backend_handle();
        acquires.retain(|wait| {
            let gone = handle.get_client_data(wait.client.clone()).is_err();
            if gone {
                reactor::current().remove(wait.source);
            }
            !gone && !wait.signaled.load(Ordering::SeqCst)
        });
    }

    /// Gives a client back a dmabuf the viewer has finished with. The
    /// frame that stopped showing it has been drawn, and may still be
    /// reading it on the GPU: a buffer whose reads haven't finished goes
    /// back once they have. GTK can keep the texture long after it last
    /// drew it, and while the buffer stayed with the texture the client
    /// waited as long. Chromium draws nothing more while a buffer it sent
    /// earlier is still out: with Insulr on X11 it stopped for 25 to 30 s
    /// at a time.
    fn retire(self: &Rc<Self>, buffer: smithay::backend::renderer::utils::Buffer) {
        let Some(reads) = crate::scene::reads_of(&buffer) else { return };
        tracing::trace!("a buffer goes back once the GPU has read it");
        let weak = Rc::downgrade(self);
        // The compositor can go first, and the buffer needs the GPU to go
        // back (see `State::gpu`).
        let gpu = self.state.borrow().gpu.clone();
        let mut held = Some((buffer, gpu));
        reactor::current().watch(reads, move |_| {
            if let (Some(server), Some((buffer, _gpu))) = (weak.upgrade(), held.take()) {
                // Another of its planes may still be read.
                server.retire(buffer);
                if let Ok(mut display) = server.display.try_borrow_mut() {
                    let _ = display.flush_clients();
                }
            }
            false
        });
    }

    /// How many clients that connected by themselves are still connected.
    pub fn adopted(&self) -> usize {
        self.adopted.load(Ordering::Relaxed)
    }

    /// Close the connections of the clients that connected by themselves.
    pub fn hang_up(self: &Rc<Self>) {
        let ids = self.adopted_ids.take();
        if ids.is_empty() {
            return;
        }
        self.disconnect(ids);
        self.after();
    }

    /// Closes the connections of `ids`, and destroys what they had.
    fn disconnect(&self, ids: Vec<ClientId>) {
        let mut display = self.display.borrow_mut();
        let mut state = self.state.borrow_mut();
        let handle = display.handle().backend_handle();
        for id in ids {
            handle.kill_client(id.clone(), DisconnectReason::ConnectionClosed);
            // What it had is destroyed as it's next dispatched, which
            // nothing it sends will bring about now.
            let _ = display.backend().dispatch_single_client(&mut *state, id);
        }
        state.popups.cleanup();
        state.menus_cleaned_up();
    }

    /// The clients that are connected.
    fn clients(&self) -> Vec<ClientId> {
        let mut ids = Vec::new();
        self.display.borrow().handle().backend_handle().with_all_clients(|id| ids.push(id));
        ids
    }

    fn dispatch(self: &Rc<Self>) {
        // A panic answering a client would end the whole process, and
        // inside the app GLib can't unwind. Caught here, where every
        // request comes in, it ends this compositor's connections instead.
        let dispatched = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let mut display = self.display.borrow_mut();
            let mut state = self.state.borrow_mut();
            if let Err(e) = display.dispatch_clients(&mut *state) {
                warn!("dispatching clients failed: {e}");
            }
            state.popups.cleanup();
            state.menus_cleaned_up();
        }));
        if dispatched.is_err() {
            self.disconnect_all();
        }
        self.after();
    }

    /// Closes every client's connection, after a panic answering one left
    /// what they share in doubt. Each program sees its display go, which
    /// most exit at, and the compositor carries on for those that connect
    /// later. A second panic on the way stops it: then the lock of a
    /// surface may be poisoned, and nothing is asked of its state again.
    fn disconnect_all(&self) {
        error!("{}: a panic answering a client; disconnecting them all", self.socket_name);
        self.adopted_ids.borrow_mut().clear();
        let cleaned = std::panic::catch_unwind(AssertUnwindSafe(|| self.disconnect(self.clients())));
        if cleaned.is_err() {
            error!("{}: a panic disconnecting its clients; stopping", self.socket_name);
            self.stopped.set(true);
            self.shutdown();
        }
    }

    /// Run `f` on the compositor state, then tell the views what it queued
    /// and flush the clients.
    pub fn with_state<R>(self: &Rc<Self>, f: impl FnOnce(&mut State) -> R) -> R {
        let result = {
            let mut state = self.state.borrow_mut();
            f(&mut state)
        };
        self.after();
        result
    }

    fn after(self: &Rc<Self>) {
        if self.in_after.replace(true) {
            return;
        }
        loop {
            let (mut events, work) = {
                let mut state = self.state.borrow_mut();
                state.flush();
                (std::mem::take(&mut state.ui), std::mem::take(&mut state.work))
            };
            for work in work {
                match work {
                    Work::Acquire { fd, signal, client } => self.wait_acquire(fd, signal, client),
                    Work::Sandbox(listen) => self.listen_sandbox(listen),
                    Work::Retire(buffer) => self.retire(buffer),
                    Work::Redraw => {
                        let weak = Rc::downgrade(self);
                        reactor::current().after(TRY_AGAIN, move || {
                            if let Some(server) = weak.upgrade() {
                                server.with_state(|s| s.draw_again());
                            }
                        });
                    }
                }
            }
            let adopted = self.adopted();
            if self.adopted_told.replace(adopted) != adopted {
                events.push((None, Event::Adopted(adopted)));
            }
            if events.is_empty() {
                break;
            }
            // Not borrowed while it runs: what it does can drop the last
            // hold on the compositor, whose shutdown takes the sink away.
            for (view, event) in events {
                let Some(sink) = self.sink.borrow().clone() else { break };
                sink(view, event);
            }
        }
        let _ = self.display.borrow_mut().flush_clients();
        self.forget_acquires();
        self.in_after.set(false);
    }

    /// The X display for the programs it starts, taken when the first
    /// needs it. Satellite connects by name, so its windows show in the
    /// first view.
    fn x_display(&self) -> Option<String> {
        let satellite = self.satellite.borrow().clone()?;
        if let Some(display) = self.x11.borrow().as_ref() {
            return Some(display.name());
        }
        match XDisplay::open(&satellite, &self.socket_name) {
            Ok(display) => {
                let name = display.name();
                *self.x11.borrow_mut() = Some(display);
                Some(name)
            }
            Err(e) => {
                warn!("X11 programs can't run: {e}");
                self.satellite.take();
                None
            }
        }
    }

    /// Start a program as a client, for `view`. It gets a connection to the
    /// compositor in `WAYLAND_SOCKET`, unless it's to find it by name,
    /// `WAYLAND_DISPLAY` naming the socket and the toolkit variables that
    /// make GTK, Qt, SDL, Firefox and Electron choose Wayland. `DISPLAY` is
    /// the compositor's own while X11 programs are allowed (see
    /// `Request::X11`), and otherwise removed, so X11-only programs fail
    /// rather than appear on the desktop.
    pub fn spawn(self: &Rc<Self>, view: ViewId, launch: Launch) -> std::io::Result<u32> {
        let Some((program, args)) = launch.argv.split_first() else {
            return Err(std::io::Error::other("empty command"));
        };
        let mut cmd = Command::new(program);
        wrapped::undo(&mut cmd).args(args);
        for var in ["DISPLAY", "XAUTHORITY", "DESKTOP_STARTUP_ID", "XDG_ACTIVATION_TOKEN"] {
            cmd.env_remove(var);
        }
        if let Some(display) = self.x_display() {
            cmd.env("DISPLAY", display);
        }
        cmd.env("WAYLAND_DISPLAY", self.socket_name())
            .env("XDG_SESSION_TYPE", "wayland")
            .env("GDK_BACKEND", "wayland")
            .env("QT_QPA_PLATFORM", "wayland")
            .env("SDL_VIDEODRIVER", "wayland")
            .env("CLUTTER_BACKEND", "wayland")
            .env("MOZ_ENABLE_WAYLAND", "1")
            .env("ELECTRON_OZONE_PLATFORM_HINT", "wayland");
        for (k, v) in &launch.env {
            cmd.env(k, v);
        }
        if let Some(cwd) = &launch.cwd {
            cmd.current_dir(cwd);
        }
        // A connection made here and inherited as WAYLAND_SOCKET reaches the
        // compositor even from namespaces where the socket file isn't
        // visible, and says which view the program was started for;
        // WAYLAND_DISPLAY is still there for helper processes, and for a
        // program that's to find the compositor by it. So does one whose
        // connection would have a number past its own limit on open files,
        // which `select` takes none of.
        let pair = (!launch.by_name).then(UnixStream::pair).transpose()?;
        let ours = match pair.filter(|(_, theirs)| child::within_starting_limit(theirs)) {
            None => {
                cmd.env_remove("WAYLAND_SOCKET");
                None
            }
            Some((ours, theirs)) => {
                let theirs = OwnedFd::from(theirs);
                cmd.env("WAYLAND_SOCKET", theirs.as_raw_fd().to_string()).passes(theirs);
                Some(ours)
            }
        };
        // A program started with none running begins its output afresh.
        if let Some(output) = &self.output {
            if self.children.borrow().is_empty() {
                output.restart();
            }
            match output.pipe().and_then(|end| Ok((end.try_clone()?, end))) {
                Ok((out, err)) => {
                    cmd.stdout(out).stderr(err);
                }
                Err(e) => warn!("{program:?} writes where this process does: {e}"),
            }
        }
        // In its own process group, so stopping it stops its helpers, and
        // gone with this process if that dies. A keeper reads the signals
        // it blocks from a descriptor.
        cmd.process_group(0).ends_with_parent().takes_signals().lowers_file_limit();
        // In its own scope before it runs anything.
        crate::scope::starting(&launch.argv, &mut cmd);
        let child = cmd.spawn()?;
        // And with it its end of the connection, which is the program's.
        drop(cmd);
        if let Some(ours) = ours {
            self.insert_client(ours, Some(view));
        }
        let pid = child.id();
        info!("started {:?} as pid {pid} for view {view}", program);
        self.state.borrow_mut().started(view);
        // The reactor reaps it; std's handle must not.
        std::mem::forget(child);
        self.children.borrow_mut().push((pid, view));
        let weak = Rc::downgrade(self);
        reactor::current().child(pid, move |status| {
            if let Some(server) = weak.upgrade() {
                server.exited(pid, status);
            }
        });
        Ok(pid)
    }

    fn exited(self: &Rc<Self>, pid: u32, status: i32) {
        info!("pid {pid} exited with status {status}");
        let view = {
            let mut children = self.children.borrow_mut();
            let at = children.iter().position(|(p, _)| *p == pid);
            at.map(|at| children.remove(at).1)
        };
        let Some(view) = view else { return };
        // Its number can be another's once its helpers have gone too.
        if !signals::group_runs(pid as i32) {
            self.stopping.borrow_mut().retain(|p| *p != pid);
        }
        if self.stopped() {
            return;
        }
        // What it wrote last is in the file before its pane looks.
        if let Some(output) = &self.output {
            output.drain_all();
        }
        self.with_state(|s| s.push(Event::Exited { pid, status, view }));
    }

    /// Stop the programs now: SIGTERM, then SIGKILL two seconds later.
    pub fn terminate(self: &Rc<Self>) {
        let pids: Vec<u32> = self.children.borrow().iter().map(|(p, _)| *p).collect();
        if pids.is_empty() {
            return;
        }
        for pid in &pids {
            signals::send_group(*pid as i32, Signal::TERM);
        }
        self.stopping.borrow_mut().extend(&pids);
        let weak = Rc::downgrade(self);
        reactor::current().after(Duration::from_secs(2), move || {
            let server = weak.upgrade();
            for pid in pids {
                let stays = server.as_ref().is_none_or(|server| {
                    let mut stopping = server.stopping.borrow_mut();
                    let stays = stopping.contains(&pid);
                    stopping.retain(|p| *p != pid);
                    stays
                });
                if stays {
                    signals::send_group(pid as i32, Signal::KILL);
                }
            }
        });
    }

    /// Stop listening and watching the display.
    pub fn shutdown(&self) {
        let reactor = reactor::current();
        for source in self.sources.borrow_mut().drain(..) {
            reactor.remove(source);
        }
        for wait in self.acquires.take() {
            reactor.remove(wait.source);
        }
        for mut sandbox in self.sandboxes.take() {
            for source in [sandbox.accept.take(), sandbox.hang_up.take()].into_iter().flatten() {
                reactor.remove(source);
            }
        }
        *self.sink.borrow_mut() = None;
        drop(self.x11.take());
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
        // A surface is among its own children until its client is
        // disconnected, and keeps its buffers' files open.
        let cleaned =
            !self.stopped() && std::panic::catch_unwind(AssertUnwindSafe(|| self.disconnect(self.clients()))).is_ok();
        // The keyboard and a menu's hold on it keep each other, and with
        // them all it knows of its keys.
        if cleaned {
            let state = self.state.get_mut();
            let keyboard = state.keyboard.clone();
            keyboard.unset_grab(state);
            // smithay 0.7 has a seat keep each device for the primary selection
            // that a client leaves behind, and the device its seat. Neither
            // goes, so they're left without the rest: the keyboard alone has
            // a file open, its keymap's.
            state.seat.remove_keyboard();
            state.seat.remove_pointer();
            state.seat.remove_touch();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd;

    use super::*;
    use crate::testing::{self, Ended, rogue};

    // The last hold on a compositor can go while it handles what its
    // server queued, and its dispose shuts the server down.
    #[test]
    fn sink_can_shut_the_server_down() {
        let server = Server::new(Options::default()).unwrap();
        let weak = Rc::downgrade(&server);
        let calls = Rc::new(Cell::new(0));
        let counted = calls.clone();
        server.set_sink(move |_, _| {
            counted.set(counted.get() + 1);
            if let Some(server) = weak.upgrade() {
                server.shutdown();
            }
        });
        server.with_state(|s| {
            s.scene.cursor_dirty = false;
            s.push(Event::Unshown);
            s.push(Event::Unshown);
        });
        assert_eq!(calls.get(), 1);
    }

    /// How many files in memory of this name the process has open.
    fn open(name: &str) -> usize {
        let files = std::fs::read_dir("/proc/self/fd").unwrap().flatten();
        let named = files.filter_map(|file| std::fs::read_link(file.path()).ok());
        named.filter(|file| file.to_string_lossy().contains(name)).count()
    }

    // A browser asks for the primary selection's device, and is gone without
    // having destroyed it. No other test here gives a server a keymap, which
    // is what's in a file of this name.
    #[test]
    fn a_keymap_goes_with_its_server() {
        let keymaps = || open("smithay-keymap-file");
        let keymap = r#"xkb_keymap {
            xkb_keycodes { include "evdev+aliases(qwerty)" };
            xkb_types { include "complete" };
            xkb_compat { include "complete" };
            xkb_symbols { include "pc+us+inet(evdev)" };
        };"#;
        let server = Server::new(Options { keymap: Some(keymap.into()), ..Options::default() }).unwrap();
        assert_eq!(keymaps(), 1);
        assert_eq!(rogue(&server, |r| r.hear_of_selections()), Ended::Not);
        server.shutdown();
        drop(server);
        assert_eq!(keymaps(), 0);
    }

    #[test]
    fn buffers_go_with_a_server_that_has_clients() {
        let server = Server::new(Options::default()).unwrap();
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, None);
        let ((tell, drawn), (go, wait)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
        let client = testing::start(ours, move |r| {
            let file = rustix::fs::memfd_create("drawn-and-left", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
            rustix::fs::ftruncate(&file, 64).unwrap();
            let pool = r.shm.create_pool(file.as_fd(), 64, &r.qh, ());
            drop(file);
            let surface = r.surface();
            surface.attach(Some(&r.buffer(&pool, (4, 4), 16)), 0, 0);
            surface.commit();
            r.roundtrip();
            tell.send(()).unwrap();
            let _ = wait.recv();
        });
        testing::wait(&drawn, &|| ());
        // The server's alone.
        assert_eq!(open("drawn-and-left"), 1);
        server.shutdown();
        drop(server);
        // smithay closes it in a thread of its own.
        assert!(testing::soon(|| open("drawn-and-left") == 0));
        drop(go);
        testing::ended(client);
    }

    // A keeper blocks the signals that end it, to read them, and what it
    // starts is still ended by them.
    #[test]
    fn a_program_takes_the_signals_its_starter_blocks() {
        let server = Server::new(Options::default()).unwrap();
        signals::block(&[Signal::TERM]);
        let blocked = says(&server, "signals", "grep SigBlk /proc/self/status");
        assert_eq!(blocked.split_whitespace().last(), Some("0000000000000000"));
    }

    // In a process of its own, as how many files there can be is for all
    // of one.
    #[test]
    fn a_program_gets_no_connection_past_its_file_limit() {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        if std::env::var_os("INSULR_TEST_FILES").is_none() {
            let mut own = std::process::Command::new(std::env::current_exe().unwrap());
            own.args(["server::tests::a_program_gets_no_connection_past_its_file_limit", "--exact"]);
            assert!(own.env("INSULR_TEST_FILES", "1").status().unwrap().success());
            return;
        }
        let was = getrlimit(Resource::Nofile);
        setrlimit(Resource::Nofile, Rlimit { current: Some(100), ..was }).unwrap();
        child::raise_file_limit(400);
        let server = Server::new(Options::default()).unwrap();
        let limit = "echo $(ulimit -Sn) ${WAYLAND_SOCKET:+connected}";
        assert_eq!(says(&server, "files", limit), "100 connected\n");
        let file = std::fs::File::open("/dev/null").unwrap();
        let _many: Vec<_> = (0..100).map(|_| file.try_clone().unwrap()).collect();
        assert_eq!(says(&server, "files", limit), "100\n");
    }

    // In a process of its own too. It's tried with more files left each
    // time, until it's made, and then once more: the first also makes the
    // thread's reactor.
    #[test]
    fn a_server_isnt_made_without_the_files_it_needs() {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        if std::env::var_os("INSULR_TEST_FILES").is_none() {
            // What it leaves of the sockets it couldn't make goes with its
            // runtime directory.
            let runtime = std::env::temp_dir().join(format!("insulr-files-{}", std::process::id()));
            std::fs::create_dir(&runtime).unwrap();
            let mut own = std::process::Command::new(std::env::current_exe().unwrap());
            own.args(["server::tests::a_server_isnt_made_without_the_files_it_needs", "--exact"]);
            let ended = own.env("INSULR_TEST_FILES", "1").env("XDG_RUNTIME_DIR", &runtime).status().unwrap();
            std::fs::remove_dir_all(&runtime).unwrap();
            assert!(ended.success());
            return;
        }
        let was = getrlimit(Resource::Nofile);
        let sockets = open("socket:");
        for _ in 0..2 {
            let needs = (0..100).find(|left| {
                let next = std::fs::File::open("/dev/null").unwrap().as_raw_fd() as u64;
                setrlimit(Resource::Nofile, Rlimit { current: Some(next + left), ..was }).unwrap();
                let server = Server::new(Options::default()).inspect(|server| server.shutdown());
                setrlimit(Resource::Nofile, was).unwrap();
                assert_eq!(open("socket:"), sockets, "it still listens");
                server.is_ok()
            });
            assert!(needs.is_some_and(|needs| needs > 0), "{needs:?}");
        }
    }

    // In processes of their own, as libxkbcommon reads the environment.
    #[test]
    fn a_server_does_without_the_default_keyboard_layout() {
        use smithay::input::keyboard::{Keysym, Layout};
        const CAPS_LOCK: u32 = 66;
        if let Some(layout) = std::env::var_os("INSULR_TEST_LAYOUT") {
            let server = Server::new(Options::default());
            if layout.is_empty() {
                assert!(server.is_err());
                return;
            }
            server.unwrap().with_state(|s| {
                let keyboard = s.keyboard.clone();
                keyboard.with_xkb_state(s, |context| {
                    let xkb = context.xkb().lock().unwrap();
                    assert_eq!(xkb.layout_name(Layout(0)), layout);
                    assert_eq!(xkb.raw_syms_for_key_in_layout(CAPS_LOCK.into(), Layout(0)), [Keysym::Caps_Lock]);
                });
            });
            return;
        }
        let gets = |layout: &str, env: &[(&str, &str)]| {
            let mut own = std::process::Command::new(std::env::current_exe().unwrap());
            own.args(["server::tests::a_server_does_without_the_default_keyboard_layout", "--exact"]);
            // Those of whoever runs the tests would change the layout too.
            for name in ["RULES", "MODEL", "LAYOUT", "VARIANT", "OPTIONS"] {
                own.env_remove(format!("XKB_DEFAULT_{name}"));
            }
            own.env("INSULR_TEST_LAYOUT", layout).envs(env.iter().copied());
            assert!(own.status().unwrap().success(), "{env:?}");
        };
        gets("German", &[("XKB_DEFAULT_LAYOUT", "de")]);
        // None of what else the environment says is in the one it falls
        // back to.
        gets("English (US)", &[("XKB_DEFAULT_LAYOUT", "bogus"), ("XKB_DEFAULT_OPTIONS", "ctrl:nocaps")]);
        gets("English (US)", &[("XKB_DEFAULT_LAYOUT", "de"), ("XKB_DEFAULT_VARIANT", "bogus")]);
        gets("English (US)", &[("XKB_DEFAULT_RULES", "bogus"), ("XKB_DEFAULT_MODEL", "bogus")]);
        let empty = std::env::temp_dir().join(format!("insulr-no-layouts-{}", std::process::id()));
        std::fs::create_dir(&empty).unwrap();
        let home = empty.to_str().unwrap();
        // Without a root there's no directory at all, when libxkbcommon
        // before 1.13 makes no context.
        for root in [home, ""] {
            gets(
                "",
                &[("XKB_CONFIG_ROOT", root), ("XKB_CONFIG_EXTRA_PATH", ""), ("XDG_CONFIG_HOME", home), ("HOME", home)],
            );
        }
        std::fs::remove_dir(&empty).unwrap();
    }

    /// What a program `server` starts to run the shell's `script` writes.
    fn says(server: &Rc<Server>, test: &str, script: &str) -> String {
        let said = std::env::temp_dir().join(format!("insulr-{test}-test-{}", std::process::id()));
        let script = format!("({script}) > \"$0.new\" && mv \"$0.new\" \"$0\"");
        let argv = ["sh", "-c", &script].map(Into::into).into_iter().chain([said.clone().into_os_string()]).collect();
        server.spawn(1, Launch { argv, ..Launch::default() }).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(written) = std::fs::read_to_string(&said) {
                std::fs::remove_file(&said).unwrap();
                return written;
            }
            assert!(std::time::Instant::now() < until, "it said nothing");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    // A client that went leaves nothing open.
    #[test]
    fn a_wait_for_a_buffer_goes_with_its_client() {
        use smithay::reexports::wayland_server::Resource;
        let server = Server::new(Options::default()).unwrap();
        server.request(Request::AddView { view: 1, width: 300, height: 200, scale: 1.0 });
        server.request(Request::Mapped { view: 1, mapped: true });
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, Some(1));
        let (leave, left) = std::sync::mpsc::channel::<()>();
        let (tell, drawn) = std::sync::mpsc::channel();
        let program = crate::testing::start(ours, move |r| {
            r.drawn();
            tell.send(()).unwrap();
            let _ = left.recv();
        });
        crate::testing::wait(&drawn, &|| ());
        let client =
            server.with_state(|s| s.windows[0].window.toplevel().and_then(|t| t.wl_surface().client()).unwrap());
        let (never, _writer) = std::io::pipe().unwrap();
        let never = Arc::new(OwnedFd::from(never));
        server.wait_acquire(never.clone(), Arc::default(), client);
        reactor::current().turn(Some(Duration::ZERO));
        assert_eq!(Arc::strong_count(&never), 2);
        drop(leave);
        crate::testing::ended(program);
        // A program another test starts has a copy of the connection until
        // it runs.
        assert!(testing::soon(|| Arc::strong_count(&never) == 1));
        server.shutdown();
    }

    // A program can end its pane from a menu that has the keyboard.
    #[test]
    fn a_menu_does_not_keep_the_keyboard_of_a_server_that_is_gone() {
        let server = Server::new(Options::default()).unwrap();
        server.request(Request::AddView { view: 1, width: 300, height: 200, scale: 1.0 });
        server.request(Request::Mapped { view: 1, mapped: true });
        server.request(Request::Focus { view: 1, focused: true, mods: None });
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, Some(1));
        let (tell, opened) = std::sync::mpsc::channel();
        let program = crate::testing::start(ours, move |r| {
            let (_, window, _) = r.drawn();
            r.menu(&window);
            tell.send(()).unwrap();
        });
        crate::testing::wait(&opened, &|| ());
        let keyboard = server.with_state(|s| s.keyboard.clone());
        assert!(keyboard.is_grabbed());
        crate::testing::ended(program);
        server.shutdown();
        drop(server);
        assert!(!keyboard.is_grabbed());
    }

    // After a panic answering a client, every client's connection closes,
    // and one that connects later is answered.
    #[test]
    fn a_panic_disconnects_every_client() {
        use std::io::Read;
        let server = Server::new(Options::default()).unwrap();
        let connect = || {
            let (ours, theirs) = UnixStream::pair().unwrap();
            server.insert_client(theirs, None);
            ours.set_read_timeout(Some(std::time::Duration::from_millis(200))).unwrap();
            ours
        };
        let (mut one, mut two) = (connect(), connect());
        server.disconnect_all();
        let mut buffer = [0u8; 64];
        assert_eq!(one.read(&mut buffer).unwrap(), 0);
        assert_eq!(two.read(&mut buffer).unwrap(), 0);

        let mut later = connect();
        server.dispatch();
        let waited = later.read(&mut buffer).unwrap_err();
        assert_eq!(waited.kind(), std::io::ErrorKind::WouldBlock);
    }

    // A helper that stays when it's asked to end, and its program doesn't.
    // What's started meanwhile is no part of it.
    #[test]
    fn a_programs_helpers_are_stopped_with_it() {
        let server = Server::new(Options::default()).unwrap();
        server.set_sink(|_, _| {});
        server.request(Request::AddView { view: 1, width: 300, height: 200, scale: 1.0 });
        let said = std::env::temp_dir().join(format!("insulr-keeper-helper-{}", std::process::id()));
        server.call(Call::Spawn { view: 1, launch: crate::testing::with_stubborn_helper(&said) });
        let until = |what: &str, done: &dyn Fn() -> bool| {
            let from = std::time::Instant::now();
            while !done() {
                assert!(from.elapsed() < Duration::from_secs(10), "{what}");
                reactor::current().turn(Some(Duration::from_millis(10)));
            }
        };
        until("the helper didn't start", &|| said.exists());
        let helper: i32 = std::fs::read_to_string(&said).unwrap().trim().parse().unwrap();
        let _ = std::fs::remove_file(&said);
        server.terminate();
        until("the program stays", &|| server.children.borrow().is_empty());
        assert!(signals::runs(helper) && server.stopping());
        let launch = Launch { argv: ["sleep", "30"].map(Into::into).to_vec(), by_name: true, ..Launch::default() };
        let next = server.spawn(1, launch).unwrap();
        until("the helper stays", &|| !signals::runs(helper));
        assert!(!server.stopping());
        let from = std::time::Instant::now();
        while from.elapsed() < Duration::from_millis(200) {
            reactor::current().turn(Some(Duration::from_millis(10)));
        }
        assert_eq!(server.children(), [(next, 1)]);
        server.terminate();
        until("the next program stays", &|| server.children.borrow().is_empty());
        server.shutdown();
    }
}
