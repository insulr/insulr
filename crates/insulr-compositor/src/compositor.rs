//! [`Compositor`]: the Wayland compositor that one or more [`AppView`]s show.
//! The display and the programs started in it are behind its link (see
//! `link`), which it asks in messages and hears from the same way: in this
//! process, or in a keeper, which keeps the programs and their windows
//! after this process has gone, for another to show again. It keeps
//! what the views draw from, and bridges what its views share to GTK: the
//! clipboard and the primary selection, the keymap and key repeat, idle
//! inhibitors and the window handles xdg-foreign gives out. Each window is
//! shown by one of its views.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

use gtk::glib::subclass::Signal;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib};
use insulr_keeper::proto::{Call, Event, Fd, Launch, Reply, Request, Target, ViewId, ViewInfo};
use insulr_keeper::wire::Hello;
use insulr_keeper::{Options, scarce};
use tracing::{debug, warn};

use crate::clipboard::Bridge;
use crate::files::FileMap;
use crate::keymap;
use crate::link::{Link, Unattached};
use crate::view::AppView;

/// What programs that belong to no view are started for (see
/// `Compositor::spawn`). Views count from 1.
const NO_VIEW: ViewId = 0;

/// How long buffers no frame shows any more wait for a frame to be drawn
/// without them, before the compositor has them back regardless: a view
/// out of sight draws nothing.
const RETIRE_WITHIN: Duration = Duration::from_millis(50);

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Compositor {
        pub link: OnceCell<Rc<Link>>,
        pub clipboard: OnceCell<Rc<Bridge>>,
        pub primary: OnceCell<Rc<Bridge>>,
        pub views: RefCell<Vec<(ViewId, glib::WeakRef<AppView>)>>,
        /// Programs started in it, with the view that started each.
        pub children: RefCell<Vec<(u32, ViewId)>>,
        pub keyboard_settings: RefCell<Option<gio::Settings>>,
        /// Handlers on the display's keyboard, which outlives the compositor.
        pub keyboard_handlers: RefCell<Vec<(gdk::Device, glib::SignalHandlerId)>>,
        pub idle_cookie: Cell<Option<u32>>,
        /// Handles given out for xdg-foreign, with the host window that
        /// exported each.
        pub exported: RefCell<Vec<(String, gdk_wayland::WaylandToplevel)>>,
        pub dmabuf_tried: Cell<bool>,
        /// How many programs that connected by themselves are connected,
        /// as last told.
        pub adopted: Cell<usize>,
        /// Gives back the buffers nothing shows, should no view draw.
        pub retiring: RefCell<Option<glib::SourceId>>,
        /// The views a keeper kept, as it said when this came to show it.
        pub kept_views: RefCell<Vec<(ViewId, ViewInfo)>>,
        /// What its programs wrote, taken in once the last of them ended,
        /// when the file it was kept in went (see `Compositor::output`).
        pub ended_output: RefCell<Option<String>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Compositor {
        const NAME: &'static str = "InsulrCompositor";
        type Type = super::Compositor;
    }

    impl ObjectImpl for Compositor {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPS: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPS.get_or_init(|| {
                vec![
                    glib::ParamSpecBoolean::builder("running").read_only().build(),
                    glib::ParamSpecUInt::builder("adopted").read_only().build(),
                ]
            })
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            match pspec.name() {
                "running" => self.obj().is_running().to_value(),
                "adopted" => (self.obj().adopted() as u32).to_value(),
                _ => unreachable!(),
            }
        }

        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    // pid, wait status
                    Signal::builder("exited").param_types([u32::static_type(), i32::static_type()]).build(),
                    Signal::builder("unshown").build(),
                    Signal::builder("data-control").build(),
                ]
            })
        }

        fn dispose(&self) {
            debug!("compositor disposed");
            for (device, id) in self.keyboard_handlers.take() {
                device.disconnect(id);
            }
            if let Some(timer) = self.retiring.take() {
                timer.remove();
            }
            // A keeper's programs outlive the views of this process, and
            // what they write is kept until the keeper ends.
            if self.obj().keeper().is_none() {
                self.obj().terminate();
                if let Some(output) = self.obj().output_file() {
                    let _ = std::fs::remove_file(output);
                }
            }
            if let Some(link) = self.link.get() {
                link.shutdown();
            }
            self.obj().inhibit_idle(false);
        }
    }
}

glib::wrapper! {
    /// A Wayland compositor for programs it starts, shown by one or more
    /// [`AppView`]s. Each of the programs' windows is shown by one view.
    pub struct Compositor(ObjectSubclass<imp::Compositor>);
}

impl Default for Compositor {
    fn default() -> Self {
        Self::new()
    }
}

/// Where a compositor's display and programs are.
enum Backing {
    /// In this process.
    Here,
    /// In a keeper started for it, which writes a record of itself with
    /// these (see `insulr_core::apps`).
    Keeper { argv: Vec<String>, meta: String },
    /// In a keeper already running, this process its viewer now, with what
    /// the keeper said as it came.
    Kept(Rc<Link>, Hello),
}

impl Compositor {
    /// A compositor in this process, which its programs end with.
    pub fn new() -> Compositor {
        let compositor: Compositor = glib::Object::new();
        compositor.setup(Backing::Here);
        compositor
    }

    /// A compositor in a keeper, a process of its own that keeps its
    /// programs and their windows once no view in this process shows them,
    /// as when Insulr closes or crashes, until a view shows them again (see
    /// [`Compositor::attach`]). Its programs still end as the last view to
    /// show them closes (see [`AppView::close`]). The keeper's record (see
    /// `insulr_core::apps`) has `argv`, what it runs, and `meta`, which the
    /// caller alone reads.
    pub fn kept(argv: &[String], meta: &str) -> Compositor {
        let compositor: Compositor = glib::Object::new();
        compositor.setup(Backing::Keeper { argv: argv.to_vec(), meta: meta.to_string() });
        compositor
    }

    /// The compositor keeper `id` keeps, which this process shows from
    /// now on: [`AppView::showing`] shows each of its views again. Only one
    /// process shows it at a time, so not while another does.
    pub fn attach(id: &str) -> Result<Compositor, Unattached> {
        let (link, hello) = Link::attach(id)?;
        let compositor: Compositor = glib::Object::new();
        compositor.setup(Backing::Kept(link, hello));
        compositor.link().is_some().then_some(compositor).ok_or(Unattached::Unreachable)
    }

    /// What its programs wrote to their standard output and error since
    /// the last was started while none ran, its last `most` bytes from the
    /// start of a line. It's kept in a file while they run (see
    /// `insulr_core::apps::output`) and here once they've ended, until
    /// another starts.
    pub fn output(&self, most: u64) -> String {
        if let Some(text) = self.imp().ended_output.borrow().as_deref() {
            return insulr_core::apps::tail(text, most).to_string();
        }
        self.output_file().map(|path| insulr_core::apps::read_output(&path, most)).unwrap_or_default()
    }

    fn output_file(&self) -> Option<std::path::PathBuf> {
        self.imp().link.get()?.output()
    }

    /// Takes in what its programs wrote, now that none runs, and the file
    /// it was in goes: nothing writes there now but what they left behind.
    fn keep_output(&self) {
        let Some(path) = self.output_file() else { return };
        let text = insulr_core::apps::read_output(&path, insulr_core::apps::OUTPUT_MOST);
        let _ = std::fs::remove_file(&path);
        *self.imp().ended_output.borrow_mut() = Some(text);
    }

    /// The id of the keeper that has it (see `insulr_core::apps`), while
    /// one does.
    pub fn keeper(&self) -> Option<String> {
        self.link()?.keeper().map(String::from)
    }

    /// The views the keeper kept, as it said when this process came to
    /// show it, but for those closed since.
    pub fn kept_views(&self) -> Vec<u64> {
        self.imp().kept_views.borrow().iter().map(|(view, _)| *view).collect()
    }

    /// What kept view `view` showed as this process came to show it.
    pub(crate) fn kept_info(&self, view: ViewId) -> Option<ViewInfo> {
        self.imp().kept_views.borrow().iter().find(|(v, _)| *v == view).map(|(_, info)| info.clone())
    }

    fn setup(&self, backing: Backing) {
        let imp = self.imp();
        let Some(display) = gdk::Display::default() else {
            warn!("no display for the compositor");
            return;
        };
        let settings = keymap::keyboard_settings();
        let repeat = keymap::repeat_info(settings.as_ref());
        let options = Options { keymap: keymap::host_keymap(&display), repeat: Some(repeat), ..Default::default() };
        let attached = matches!(backing, Backing::Kept(..));
        let (keymap, repeat) = (options.keymap.clone(), options.repeat);
        let link = match backing {
            Backing::Here => Link::local(options),
            Backing::Keeper { argv, meta } => Link::keep(options, argv, meta),
            Backing::Kept(link, hello) => {
                *imp.children.borrow_mut() = hello.children;
                imp.adopted.set(hello.adopted);
                *imp.kept_views.borrow_mut() = hello.views;
                Ok(link)
            }
        };
        let link = match link {
            Ok(link) => link,
            Err(e) => {
                warn!("no Wayland socket: {e}");
                return;
            }
        };
        let weak = self.downgrade();
        link.set_sink(move |view, event| {
            if let Some(compositor) = weak.upgrade() {
                compositor.handle(view, event);
            }
        });
        let weak = self.downgrade();
        link.connect_gone(move || {
            if let Some(compositor) = weak.upgrade() {
                compositor.keeper_gone();
            }
        });
        let _ = imp.link.set(link.clone());
        // The keeper was told the last viewer's keyboard.
        if attached {
            if let Some(keymap) = keymap {
                link.request(Request::Keymap(keymap));
            }
            if let Some((delay, rate)) = repeat {
                link.request(Request::Repeat { delay, rate });
            }
        }
        if let Some(host) = crate::host::connect_host() {
            link.request(Request::PointerConstraints { constraints: host.constrains(), relative: host.relative() });
        }

        if let Some(settings) = &settings {
            let weak = self.downgrade();
            settings.connect_changed(None, move |s, _| {
                if let Some(compositor) = weak.upgrade() {
                    let (delay, rate) = keymap::repeat_info(Some(s));
                    compositor.request(Request::Repeat { delay, rate });
                }
            });
        }
        *imp.keyboard_settings.borrow_mut() = settings;
        if let Some(keyboard) = display.default_seat().and_then(|s| s.keyboard()) {
            let weak = self.downgrade();
            let refresh = move |device: &gdk::Device| {
                if let (Some(compositor), Some(map)) = (weak.upgrade(), keymap::host_keymap(&device.display())) {
                    compositor.request(Request::Keymap(map));
                }
            };
            let r = refresh.clone();
            let changed = keyboard.connect_changed(move |d| r(d));
            let layouts = keyboard.connect_notify_local(Some("layout-names"), move |d, _| refresh(d));
            imp.keyboard_handlers.borrow_mut().extend([(keyboard.clone(), changed), (keyboard.clone(), layouts)]);
        }

        let _ = imp.clipboard.set(Bridge::new(&link, display.clipboard(), Target::Clipboard));
        let _ = imp.primary.set(Bridge::new(&link, display.primary_clipboard(), Target::Primary));
    }

    /// What reaches the side that has the display and the programs, while
    /// that hasn't stopped.
    pub(crate) fn link(&self) -> Option<Rc<Link>> {
        self.imp().link.get().filter(|link| !link.stopped()).cloned()
    }

    /// Asks the compositor to do something; what comes of it has been
    /// handled by the time this returns.
    pub(crate) fn request(&self, request: Request) {
        if let Some(link) = self.link() {
            link.request(request);
        }
    }

    /// The Wayland socket's name in `XDG_RUNTIME_DIR`.
    pub fn socket_name(&self) -> Option<String> {
        self.link().map(|link| link.socket_name())
    }

    /// Whether any program it started is still running.
    pub fn is_running(&self) -> bool {
        !self.imp().children.borrow().is_empty()
    }

    /// Take the connection of a program that started by itself and found
    /// the host by a socket of its own (see [`Listener`]). No view started
    /// it, so its windows wait until a view shows the compositor: each
    /// time one waits with no view to go to, `unshown` is emitted, for the
    /// host to give it one. It isn't stopped with the programs started
    /// here; `hang_up` closes its connection. With `data_control`, it's
    /// offered `ext_data_control_v1` and `zwlr_data_control_v1`, which
    /// reach the clipboard without a window, as `wl-copy` and `wl-paste`
    /// want.
    ///
    /// [`Listener`]: crate::Listener
    pub fn adopt(&self, stream: std::os::unix::net::UnixStream, data_control: bool) {
        // A program looks for linux-dmabuf as it starts, and draws without
        // the GPU when it isn't there: no view has offered it yet.
        if let Some(display) = gdk::Display::default() {
            self.enable_dmabuf(&display);
        }
        self.request(Request::Adopt { stream: Fd(stream.into()), data_control });
    }

    /// How many programs that connected by themselves are still connected.
    pub fn adopted(&self) -> usize {
        self.imp().adopted.get()
    }

    /// Close the connections of the programs that connected by themselves,
    /// which most take as their display going and exit.
    pub fn hang_up(&self) {
        self.request(Request::HangUp);
    }

    /// A window waits for a view, as none shows the compositor.
    pub fn connect_unshown<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("unshown", false, move |args| {
            f(&args[0].get::<Compositor>().unwrap());
            None
        })
    }

    /// A client asked for a data control device, which reads or sets the
    /// clipboard without a window, as `wl-copy` and `wl-paste` do.
    pub fn connect_data_control<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("data-control", false, move |args| {
            f(&args[0].get::<Compositor>().unwrap());
            None
        })
    }

    /// The process ids of the programs it started that are still running.
    pub fn pids(&self) -> Vec<u32> {
        self.imp().children.borrow().iter().map(|(p, _)| *p).collect()
    }

    /// The views showing it.
    pub fn views(&self) -> Vec<AppView> {
        self.imp().views.borrow().iter().filter_map(|(_, v)| v.upgrade()).collect()
    }

    fn view(&self, id: ViewId) -> Option<AppView> {
        self.imp().views.borrow().iter().find(|(v, _)| *v == id).and_then(|(_, v)| v.upgrade())
    }

    pub(crate) fn add_view(&self, view: &AppView) {
        let mut views = self.imp().views.borrow_mut();
        views.retain(|(_, v)| v.upgrade().is_some());
        views.push((view.id(), view.downgrade()));
    }

    /// A view stopped showing it. Its windows go to another view; without
    /// one, the programs are stopped. A keeper keeps a view that wasn't
    /// `closing`, with its windows, for this or another process to show
    /// again.
    pub(crate) fn remove_view(&self, id: ViewId, closing: bool) {
        self.imp().views.borrow_mut().retain(|(v, w)| *v != id && w.upgrade().is_some());
        let kept = self.keeper().is_some();
        if !kept || closing {
            self.request(Request::RemoveView { view: id });
            self.imp().kept_views.borrow_mut().retain(|(v, _)| *v != id);
        }
        if let Some(link) = self.link() {
            link.store.borrow_mut().forget_view(id);
        }
        if self.views().is_empty() && !kept {
            self.terminate();
        }
    }

    /// Whether `view` started a program that is still running.
    pub(crate) fn spawned_by(&self, view: ViewId) -> bool {
        self.imp().children.borrow().iter().any(|(_, v)| *v == view)
    }

    /// Stop the programs now: SIGTERM, then SIGKILL two seconds later.
    pub fn terminate(&self) {
        self.request(Request::Terminate);
    }

    pub fn connect_exited<F: Fn(&Self, u32, i32) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("exited", false, move |args| {
            let compositor = args[0].get::<Compositor>().unwrap();
            f(&compositor, args[1].get().unwrap(), args[2].get().unwrap());
            None
        })
    }

    /// Start a program that belongs to none of the views, such as a
    /// terminal's single instance that programs started in the views hand
    /// their windows to. It finds the compositor by `WAYLAND_DISPLAY`, with
    /// the environment `launch` describes, and makes no view count as
    /// running. Its windows go to the views that ask for them (see
    /// `AppView::expect_window_with_app_id`), else to the first view.
    pub fn spawn(
        &self,
        argv: &[impl AsRef<std::ffi::OsStr>],
        env: &[(impl AsRef<std::ffi::OsStr>, impl AsRef<std::ffi::OsStr>)],
        cwd: Option<&std::path::Path>,
    ) -> std::io::Result<u32> {
        let launch = Launch {
            argv: argv.iter().map(|a| a.as_ref().to_owned()).collect(),
            env: env.iter().map(|(k, v)| (k.as_ref().to_owned(), v.as_ref().to_owned())).collect(),
            cwd: cwd.map(|c| c.to_owned()),
            by_name: true,
        };
        self.launch(NO_VIEW, launch)
    }

    /// With `Some`, files given to its programs and files they offer are
    /// mapped (see [`FileMap`]). `None` (the default) leaves everything as
    /// it is.
    pub fn set_file_map(&self, map: Option<FileMap>) {
        let Some(link) = self.link() else { return };
        link.set_file_map(map);
        let imp = self.imp();
        for bridge in [imp.clipboard.get(), imp.primary.get()].into_iter().flatten() {
            bridge.remapped();
        }
    }

    /// Lets the programs it starts from now on use X11, through an X display
    /// of the compositor's own that `satellite` (xwayland-satellite) serves
    /// once the first of them connects; with `None`, they're started
    /// without one, and X11-only programs fail.
    pub fn set_x11(&self, satellite: Option<PathBuf>) {
        self.request(Request::X11 { satellite });
    }

    /// Start a program as a client, for `view`. See `Server::spawn` for
    /// its environment.
    pub(crate) fn launch(&self, view: ViewId, launch: Launch) -> std::io::Result<u32> {
        let link = self.link().ok_or_else(|| std::io::Error::other("no compositor"))?;
        let pid = match link.call(Call::Spawn { view, launch }) {
            Some(Reply::Spawned(Ok(pid))) => pid,
            Some(Reply::Spawned(Err(e))) => return Err(std::io::Error::other(e)),
            _ => return Err(std::io::Error::other("no compositor")),
        };
        let was_running = self.is_running();
        self.imp().children.borrow_mut().push((pid, view));
        if !was_running {
            self.imp().ended_output.take();
            self.notify("running");
        }
        Ok(pid)
    }

    fn exited(&self, pid: u32, status: i32) {
        let view = {
            let mut children = self.imp().children.borrow_mut();
            let at = children.iter().position(|(p, _)| *p == pid);
            at.map(|at| children.remove(at).1)
        };
        if view.is_some() && !self.is_running() {
            self.keep_output();
        }
        if let Some(view) = view.and_then(|v| self.view(v)) {
            view.program_exited(pid, status);
        }
        self.emit_by_name::<()>("exited", &[&pid, &status]);
        if !self.is_running() {
            self.notify("running");
        }
        for view in self.views() {
            view.update_running();
        }
    }

    /// Its keeper went, and what it ran with it.
    fn keeper_gone(&self) {
        let pids = self.pids();
        for pid in pids {
            self.exited(pid, libc::SIGKILL);
        }
        for view in self.views() {
            view.update_running();
        }
        // Nothing plays any more, and nobody is left to say so.
        self.inhibit_idle(false);
    }

    /// Offer linux-dmabuf with the formats GTK can import, on the GPU GTK
    /// renders with.
    pub(crate) fn enable_dmabuf(&self, display: &gdk::Display) {
        if self.imp().dmabuf_tried.replace(true) || std::env::var_os("INSULR_COMPOSITOR_NO_DMABUF").is_some() {
            return;
        }
        let formats = display.dmabuf_formats();
        let list: Vec<(u32, u64)> = (0..formats.n_formats()).map(|i| formats.format(i)).collect();
        if list.is_empty() {
            debug!("GTK imports no dmabufs; clients use shared memory");
            return;
        }
        let Some((path, device)) = render_node(&list) else {
            debug!("no render node; clients use shared memory");
            return;
        };
        self.request(Request::Dmabuf { device, node: Some(path), formats: list });
    }

    /// A frame has been drawn: the buffers that stopped being shown before
    /// it are the compositor's to give back.
    pub(crate) fn release_retired(&self) {
        if let Some(timer) = self.imp().retiring.take() {
            timer.remove();
        }
        let Some(link) = self.link() else { return };
        let buffers = link.store.borrow_mut().take_retired();
        if !buffers.is_empty() {
            link.request(Request::Release { buffers });
        }
    }

    /// Has the buffers nothing shows given back soon, should no view's
    /// frame come first: a drag's icon isn't drawn by one.
    fn retire_soon(&self) {
        let imp = self.imp();
        let waiting = self.link().is_some_and(|link| link.store.borrow().has_retired());
        if !waiting || imp.retiring.borrow().is_some() {
            return;
        }
        let weak = self.downgrade();
        let timer = glib::timeout_add_local_once(RETIRE_WITHIN, move || {
            if let Some(compositor) = weak.upgrade() {
                compositor.imp().retiring.take();
                compositor.release_retired();
            }
        });
        *imp.retiring.borrow_mut() = Some(timer);
    }

    // ---- what the compositor tells its views

    fn handle(&self, dest: Option<ViewId>, event: Event) {
        let imp = self.imp();
        let bridge = |target| match target {
            Target::Clipboard => imp.clipboard.get(),
            Target::Primary => imp.primary.get(),
        };
        let store = |f: &dyn Fn(&mut crate::render::Store)| {
            if let Some(link) = imp.link.get() {
                f(&mut link.store.borrow_mut());
            }
        };
        let views = || match dest {
            Some(id) => self.view(id).into_iter().collect(),
            None => self.views(),
        };
        match event {
            // A client can have as many files kept as it likes (see
            // `scarce`).
            Event::Planes { ref planes, .. } if planes.iter().any(|plane| scarce(&plane.fd.0)) => {
                warn!("too many files are open to keep a client's dmabuf");
            }
            Event::ReadHostSelection { ref fd, .. } | Event::ReadDrop { ref fd, .. } if scarce(&fd.0) => {
                warn!("too many files are open to write to a client");
            }
            Event::Planes { id, width, height, format, modifier, planes } => {
                if let Some(link) = imp.link.get() {
                    link.store.borrow_mut().planes(id, (width, height), format, modifier, planes);
                }
            }
            Event::PlanesGone { id } => store(&|s| s.planes_gone(id)),
            Event::Buffer { id, source, damage, prev } => {
                if let Some(link) = imp.link.get() {
                    link.store.borrow_mut().buffer(id, source, &damage, prev);
                }
                self.retire_soon();
            }
            Event::Tree { root, tree } => {
                if let Some(link) = imp.link.get() {
                    link.store.borrow_mut().tree(root, Some(tree));
                }
                for view in self.views() {
                    view.redraw();
                }
                self.retire_soon();
            }
            Event::TreeGone { root } => {
                store(&|s| s.tree(root, None));
                self.retire_soon();
            }
            Event::Layout(layout) => {
                let Some(view) = dest else { return };
                if let Some(link) = imp.link.get() {
                    link.store.borrow_mut().layout(view, layout);
                }
                if let Some(view) = self.view(view) {
                    view.redraw();
                }
            }
            Event::ClientSelection { target, mimes, again } => {
                if let Some(bridge) = bridge(target) {
                    match again {
                        true => bridge.client_kept(mimes),
                        false => bridge.client_set(mimes),
                    }
                }
            }
            Event::ClientSelectionGone { target } => {
                if let Some(bridge) = bridge(target) {
                    bridge.client_gone();
                }
            }
            Event::ReadHostSelection { target, mime, fd } => {
                if let Some(bridge) = bridge(target) {
                    bridge.read_host(mime, fd.0);
                }
            }
            Event::Unshown => {
                if self.views().is_empty() {
                    self.emit_by_name::<()>("unshown", &[]);
                }
            }
            Event::Adopted(count) => {
                if imp.adopted.replace(count) != count {
                    self.notify("adopted");
                }
            }
            Event::Exited { pid, status, .. } => self.exited(pid, status),
            Event::DataControl => self.emit_by_name::<()>("data-control", &[]),
            Event::Export { export } => self.export(dest, export),
            Event::Unexport(handle) => self.unexport(&handle),
            Event::IdleInhibit(on) => self.inhibit_idle(on),
            Event::ReadDrop { mime, fd } => {
                if let Some(view) = views().into_iter().next() {
                    view.read_drop(mime, fd.0);
                }
            }
            event => {
                for view in views() {
                    view.handle(&event);
                }
            }
        }
    }

    /// Hand out the host window's own handle, so a portal dialog the client
    /// opens is parented to the window the view showing it is in.
    fn export(&self, dest: Option<ViewId>, export: u64) {
        let fallback = Rc::new({
            let weak = self.downgrade();
            move || {
                static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let handle = format!("insulr-{}-{n}", std::process::id());
                if let Some(compositor) = weak.upgrade() {
                    compositor.request(Request::Exported { export, handle });
                }
            }
        });
        let view = dest.and_then(|id| self.view(id)).or_else(|| self.views().into_iter().next());
        let Some(toplevel) = view.and_then(|v| v.wayland_toplevel()) else {
            fallback();
            return;
        };
        let (weak, failed) = (self.downgrade(), fallback.clone());
        let pending = Cell::new(true);
        let ok = toplevel.export_handle(move |toplevel, result| {
            if !pending.replace(false) {
                return;
            }
            match result {
                Ok(handle) => {
                    if let Some(compositor) = weak.upgrade() {
                        compositor.imp().exported.borrow_mut().push((handle.to_string(), toplevel.clone()));
                        compositor.request(Request::Exported { export, handle: handle.to_string() });
                    }
                }
                Err(e) => {
                    debug!("host export failed: {e}");
                    failed();
                }
            }
        });
        if !ok {
            debug!("the host window can't be exported");
            fallback();
        }
    }

    fn unexport(&self, handle: &str) {
        let found = {
            let mut exported = self.imp().exported.borrow_mut();
            let at = exported.iter().position(|(h, _)| h == handle);
            at.map(|at| exported.remove(at))
        };
        if let Some((handle, toplevel)) = found {
            toplevel.drop_exported_handle(&handle);
        }
    }

    fn inhibit_idle(&self, on: bool) {
        let imp = self.imp();
        let Some(app) = gio::Application::default().and_downcast::<gtk::Application>() else { return };
        if on && imp.idle_cookie.get().is_none() {
            let window = self.views().into_iter().find_map(|v| v.root().and_downcast::<gtk::Window>());
            let cookie = app.inhibit(window.as_ref(), gtk::ApplicationInhibitFlags::IDLE, Some("Playing media"));
            if cookie != 0 {
                imp.idle_cookie.set(Some(cookie));
            }
        } else if !on && let Some(cookie) = imp.idle_cookie.take() {
            app.uninhibit(cookie);
        }
    }
}

/// The DRM device GTK renders with, which clients are told to allocate
/// on, by its path and number: a node this process already has open
/// (GTK's GL or Vulkan renderer opened it), else the first render node
/// that isn't NVIDIA's, which GTK picks less often. On a computer with two
/// GPUs GTK can have both open, NVIDIA's first, while it imports only the
/// other's tiled buffers, so a node of the GPU whose tiled layouts are
/// among GTK's `formats` comes before the others.
fn render_node(formats: &[(u32, u64)]) -> Option<(PathBuf, libc::dev_t)> {
    fn rdev(path: &std::path::Path) -> Option<(PathBuf, libc::dev_t)> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some((path.to_owned(), meta.rdev() as libc::dev_t))
    }
    if let Ok(path) = std::env::var("INSULR_COMPOSITOR_RENDER_NODE") {
        return rdev(std::path::Path::new(&path));
    }
    let is_render = |p: &PathBuf| p.to_string_lossy().contains("renderD");
    let open: Vec<PathBuf> = std::fs::read_dir("/proc/self/fd")
        .ok()?
        .filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
        .filter(|p| p.starts_with("/dev/dri/"))
        .collect();
    let mut nodes: Vec<PathBuf> =
        std::fs::read_dir("/dev/dri").ok()?.filter_map(|e| Some(e.ok()?.path())).filter(is_render).collect();
    nodes.sort();
    nodes.sort_by_key(|p| modifier_vendor(p) == Some(NVIDIA));
    let mut candidates: Vec<PathBuf> = Vec::new();
    for node in open.iter().filter(|p| is_render(p)).chain(open.iter().filter(|p| !is_render(p))).chain(&nodes) {
        if !candidates.contains(node) {
            candidates.push(node.clone());
        }
    }
    let vendors: Vec<Option<u8>> = candidates.iter().map(|p| modifier_vendor(p)).collect();
    pick_node(&vendors, formats).and_then(|i| rdev(&candidates[i]))
}

/// The vendor byte (the top one) of NVIDIA's DRM format modifiers.
const NVIDIA: u8 = 0x03;

/// The vendor byte of the DRM format modifiers for tiled buffers of the
/// GPU behind `node`, from its driver's name in sysfs.
fn modifier_vendor(node: &std::path::Path) -> Option<u8> {
    let name = node.file_name()?.to_string_lossy().into_owned();
    let driver = std::fs::read_link(format!("/sys/class/drm/{name}/device/driver")).ok()?;
    match driver.file_name()?.to_str()? {
        "i915" | "xe" => Some(0x01),
        "amdgpu" => Some(0x02),
        "nvidia" | "nouveau" => Some(NVIDIA),
        _ => None,
    }
}

/// Which of the nodes, given in order of preference by the vendor of
/// their modifiers, to tell clients to allocate on: the first whose vendor
/// has tiled formats among `formats`, else the first. Linear and implicit
/// modifiers have no vendor (0).
fn pick_node(vendors: &[Option<u8>], formats: &[(u32, u64)]) -> Option<usize> {
    let tiled = |vendor: u8| formats.iter().any(|&(_, m)| (m >> 56) as u8 == vendor);
    vendors.iter().position(|v| v.is_some_and(tiled)).or((!vendors.is_empty()).then_some(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const XR24: u32 = 0x3432_5258;
    const INVALID: u64 = 0x00ff_ffff_ffff_ffff;
    const INTEL_Y_TILED: u64 = 0x0100_0000_0000_0002;
    const NVIDIA_BLOCK_LINEAR: u64 = 0x0300_0000_0060_6015;

    #[test]
    fn clients_allocate_where_gtk_imports_tiled_buffers() {
        // GTK has NVIDIA's node open first but imports Intel's tiled buffers
        let intel = [(XR24, 0), (XR24, INTEL_Y_TILED), (XR24, INVALID)];
        assert_eq!(pick_node(&[Some(NVIDIA), Some(0x01)], &intel), Some(1));
        let nvidia = [(XR24, 0), (XR24, NVIDIA_BLOCK_LINEAR)];
        assert_eq!(pick_node(&[Some(NVIDIA), Some(0x01)], &nvidia), Some(0));
        // nothing tiled, or no vendor known: the first, as before
        assert_eq!(pick_node(&[Some(NVIDIA), Some(0x01)], &[(XR24, 0), (XR24, INVALID)]), Some(0));
        assert_eq!(pick_node(&[None, None], &intel), Some(0));
        assert_eq!(pick_node(&[], &intel), None);
    }
}
