//! [`AppView`]: the widget that shows the clients' windows and forwards GTK
//! input, focus, clipboards and drags to them.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gtk::glib::subclass::Signal;
use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use insulr_keeper::CLAIM_TIMEOUT;
use insulr_keeper::proto::{
    self, Call, Constrained, Event, GesturePhase, Held, ImState, Launch, Rect, Reply, Request, Shortcuts, Timing,
    TouchPhase, ViewId, ViewInfo, button_held, gdk_button_to_evdev, hint, purpose,
};
use tracing::{debug, warn};

use crate::compositor::Compositor;
use crate::dnd::Dnd;
use crate::popup::Popups;
use crate::type_ahead::TypeAhead;
use crate::{host, keymap};

/// How long a frame's presentation time is waited for before its frame
/// time stands in for it.
const PRESENT_WAIT: Duration = Duration::from_millis(100);

/// A window a client has open.
#[derive(Debug, Clone)]
pub struct WindowInfo {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    /// A parentless window that fills the widget when shown.
    pub main: bool,
    /// The main window being shown.
    pub shown: bool,
    /// The sandbox its program connected from (see `Sandbox`).
    pub sandbox: Option<crate::Sandbox>,
    /// When its program made it.
    pub created: std::time::Instant,
    /// It opened while the person was using its program, or had just
    /// started it.
    pub asked_for: bool,
}

impl WindowInfo {
    fn of(window: &proto::Window) -> WindowInfo {
        // `created` is in the clock an `Instant` is read from.
        let age = Duration::from_micros(insulr_keeper::monotonic_micros().saturating_sub(window.created));
        WindowInfo {
            id: window.id,
            title: window.title.clone(),
            app_id: window.app_id.clone(),
            main: window.main,
            shown: window.shown,
            sandbox: window.sandbox.clone(),
            created: Instant::now().checked_sub(age).unwrap_or_else(Instant::now),
            asked_for: window.asked_for,
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct AppView {
        pub id: Cell<ViewId>,
        /// The compositor it shows, made when first needed.
        pub compositor: RefCell<Option<Compositor>>,
        pub dnd: OnceCell<Rc<Dnd>>,
        pub popups: OnceCell<Rc<Popups>>,
        pub im: OnceCell<gtk::IMMulticontext>,
        /// The focused client has text input on.
        pub im_wanted: Cell<bool>,
        pub im_focused: Cell<bool>,
        pub pressed_keys: RefCell<HashSet<u32>>,
        /// What's typed before the window it's for came (see `keep_keys`).
        pub type_ahead: RefCell<TypeAhead>,
        /// Keys the input method took, whose releases it gets too.
        pub im_keys: RefCell<HashSet<u32>>,
        pub pressed_buttons: RefCell<HashSet<u32>>,
        /// When a key or a button was last pressed here, or it was touched.
        pub last_input: Cell<Option<Instant>>,
        /// When a link was last clicked here (see `link_clicked`).
        pub link_clicked: Cell<Option<Instant>>,
        pub touches: RefCell<HashMap<usize, u32>>,
        pub next_touch: Cell<u32>,
        pub after_paint: RefCell<Option<(gdk::FrameClock, glib::SignalHandlerId)>>,
        pub surface_scale: RefCell<Option<(gdk::Surface, glib::SignalHandlerId)>>,
        pub surface_monitor: RefCell<Option<(gdk::Surface, glib::SignalHandlerId)>>,
        pub title: RefCell<String>,
        pub fullscreen: Cell<bool>,
        pub(crate) queued: RefCell<Vec<Launch>>,
        /// Programs taken from `queued` whose start hasn't been answered:
        /// what the compositor says while it's asked can't stop it running.
        pub(crate) launching: Cell<usize>,
        pub closing: Cell<bool>,
        /// Stops what's left of what was closed, after its time to end.
        pub close_timer: RefCell<Option<glib::SourceId>>,
        /// Waiting for the window it asked for (see `expect_window`), until
        /// the timer runs out.
        pub waiting: RefCell<Option<glib::SourceId>>,
        /// `running` as last notified.
        pub running: Cell<bool>,
        /// Disposed: it keeps its compositor but is no longer one of its
        /// views.
        pub disposed: Cell<bool>,
        /// Checks again for frames whose presentation time isn't known yet.
        pub presenting: RefCell<Option<glib::SourceId>>,
        /// Frames it drew whose clients want to know when they were
        /// presented, with when each was drawn.
        pub drawn: RefCell<Vec<(i64, Instant)>>,
        /// What the compositor last said it shows, and how its keys stand.
        pub info: RefCell<ViewInfo>,
        pub shortcuts: Cell<Shortcuts>,
        /// The text around the focused text field's cursor, as last told.
        pub surrounding: RefCell<Option<(String, i32, i32)>>,
        /// The host window whose desktop shortcuts it inhibits for a
        /// program that has every key (see `sync_system_shortcuts`).
        pub inhibiting: RefCell<Option<gdk::Toplevel>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for AppView {
        const NAME: &'static str = "InsulrAppView";
        type Type = super::AppView;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for AppView {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPS: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPS.get_or_init(|| {
                vec![
                    glib::ParamSpecString::builder("title").read_only().build(),
                    glib::ParamSpecBoolean::builder("fullscreen").read_only().build(),
                    glib::ParamSpecBoolean::builder("running").read_only().build(),
                ]
            })
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            match pspec.name() {
                "title" => self.title.borrow().to_value(),
                "fullscreen" => self.fullscreen.get().to_value(),
                "running" => self.obj().is_running().to_value(),
                _ => unreachable!(),
            }
        }

        fn signals() -> &'static [Signal] {
            static SIGNALS: OnceLock<Vec<Signal>> = OnceLock::new();
            SIGNALS.get_or_init(|| {
                vec![
                    // pid, wait status
                    Signal::builder("exited").param_types([u32::static_type(), i32::static_type()]).build(),
                    Signal::builder("windows-changed").build(),
                    Signal::builder("shortcuts-changed").build(),
                    Signal::builder("attention").build(),
                ]
            })
        }

        fn constructed(&self) {
            self.parent_constructed();
            self.id.set(next_view());
            let obj = self.obj();
            obj.set_focusable(true);
            obj.set_focus_on_click(true);
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.setup();
        }

        fn dispose(&self) {
            debug!("app view disposed");
            self.disposed.set(true);
            self.obj().detach();
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for AppView {
        fn measure(&self, _orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            (32, 400, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            let obj = self.obj();
            let (id, scale) = (obj.id(), obj.surface_scale());
            if let Some(compositor) = obj.attached() {
                compositor.request(Request::Size { view: id, width, height, scale });
            }
            if let Some(popups) = self.popups.get() {
                popups.present();
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let Some(link) = obj.attached().and_then(|c| c.link()) else { return };
            let Ok(store) = link.store.try_borrow() else { return };
            // Put the widget's origin on a device pixel, so buffers drawn at
            // their own size stay sharp at fractional scales.
            let (dx, dy) = obj.pixel_offset();
            snapshot.save();
            snapshot.translate(&graphene::Point::new(dx, dy));
            let (w, h) = (obj.width() as f32, obj.height() as f32);
            store.snapshot(obj.id(), obj.upcast_ref(), snapshot, w, h);
            snapshot.restore();
        }

        fn realize(&self) {
            self.parent_realize();
            let obj = self.obj();
            if let Some(clock) = obj.frame_clock() {
                let weak = obj.downgrade();
                let id = clock.connect_after_paint(move |clock| {
                    let Some(view) = weak.upgrade() else { return };
                    if let Some(compositor) = view.attached() {
                        // What stopped being shown before this frame was
                        // drawn without it.
                        compositor.release_retired();
                        let (id, time) = (view.id(), clock.frame_time());
                        let frame = clock.frame_counter();
                        compositor.request(Request::Frame {
                            view: id,
                            time: (time / 1000) as u32,
                            frame,
                            frame_time: time,
                        });
                        view.present(clock);
                    }
                });
                *self.after_paint.borrow_mut() = Some((clock, id));
            }
            if let Some(surface) = obj.native().and_then(|n| n.surface()) {
                let weak = obj.downgrade();
                let id = surface.connect_notify_local(Some("scale"), move |_, _| {
                    if let Some(view) = weak.upgrade() {
                        view.queue_resize();
                    }
                });
                *self.surface_scale.borrow_mut() = Some((surface.clone(), id));
                let weak = obj.downgrade();
                let id = surface.connect_enter_monitor(move |surface, _| {
                    if let Some(view) = weak.upgrade() {
                        view.update_monitor(surface);
                    }
                });
                self.surface_monitor.borrow_mut().replace((surface.clone(), id));
            }
            obj.realize_attached();
            // The context holds its client widget, so it only has one while
            // the widget is realized, as GTK's own text widgets do.
            if let Some(im) = self.im.get() {
                im.set_client_widget(Some(&*obj));
            }
        }

        fn unrealize(&self) {
            let obj = self.obj();
            if let Some(popups) = self.popups.get() {
                popups.dismiss_all();
            }
            if let Some(timer) = self.presenting.take() {
                timer.remove();
            }
            obj.restore_system_shortcuts();
            if let Some(host) = host::host() {
                host.constrain(obj.id(), None);
                host.pointer_out(obj.id());
            }
            if let Some(compositor) = obj.attached() {
                let id = obj.id();
                compositor.request(Request::HostPopups { view: id, on: false });
                // Its frame clock goes, and with it the times of the
                // frames it drew.
                compositor.request(Request::FramesLost { view: id });
            }
            self.drawn.borrow_mut().clear();
            if let Some(im) = self.im.get() {
                im.focus_out();
                im.set_client_widget(gtk::Widget::NONE);
            }
            self.im_focused.set(false);
            if let Some((clock, id)) = self.after_paint.borrow_mut().take() {
                clock.disconnect(id);
            }
            for (surface, id) in
                [self.surface_scale.borrow_mut().take(), self.surface_monitor.borrow_mut().take()].into_iter().flatten()
            {
                surface.disconnect(id);
            }
            self.parent_unrealize();
        }

        fn unmap(&self) {
            // popups of a pane that is no longer shown would float on alone
            if let Some(popups) = self.popups.get() {
                popups.dismiss_all();
            }
            // Touches that began here end where the widget no longer sees
            // them, and the client would keep the touch grabbed.
            let touched = !self.touches.borrow().is_empty();
            self.touches.borrow_mut().clear();
            let id = self.obj().id();
            if let Some(compositor) = self.obj().attached() {
                if touched {
                    compositor.request(Request::Touch {
                        view: id,
                        slot: 0,
                        phase: TouchPhase::Cancel,
                        at: None,
                        time: 0,
                    });
                }
                compositor.request(Request::Mapped { view: id, mapped: false });
            }
            self.parent_unmap();
        }

        fn map(&self) {
            self.parent_map();
            let id = self.obj().id();
            if let Some(compositor) = self.obj().attached() {
                compositor.request(Request::Mapped { view: id, mapped: true });
            }
            // Start queued programs once the widget has its size, so their
            // first window is already the right size.
            let weak = self.obj().downgrade();
            glib::idle_add_local_once(move || {
                if let Some(view) = weak.upgrade() {
                    view.launch_queued();
                }
            });
        }
    }
}

glib::wrapper! {
    /// A GTK widget that shows a Wayland compositor's windows: those of the
    /// programs it starts, and those moved to it from other views of the
    /// same compositor.
    pub struct AppView(ObjectSubclass<imp::AppView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for AppView {
    fn default() -> Self {
        Self::new()
    }
}

static NEXT_VIEW: AtomicU64 = AtomicU64::new(0);

/// A number for a new view. Each process counts from one of its own, made
/// of when it started and its pid, so the views of a keeper that several
/// processes show in turn never have the same; below 2^52, which a JSON
/// reader that reads numbers as doubles keeps exactly.
fn next_view() -> ViewId {
    if NEXT_VIEW.load(Ordering::Relaxed) == 0 {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let base = ((secs & 0xfff_ffff) << 24) | ((std::process::id() as u64 & 0xff) << 16) | 1;
        let _ = NEXT_VIEW.compare_exchange(0, base, Ordering::Relaxed, Ordering::Relaxed);
    }
    NEXT_VIEW.fetch_add(1, Ordering::Relaxed)
}

impl AppView {
    /// A view of a compositor of its own, made when first needed. Another
    /// can be given with [`AppView::set_compositor`].
    pub fn new() -> AppView {
        glib::Object::new()
    }

    /// A view that shows again view `view` of `compositor`, which a keeper
    /// kept (see [`Compositor::kept_views`]): the windows it had show here.
    pub fn showing(compositor: &Compositor, view: u64) -> AppView {
        let shown = AppView::new();
        let imp = shown.imp();
        imp.id.set(view);
        if let (Some(dnd), Some(popups)) = (imp.dnd.get(), imp.popups.get()) {
            dnd.view.set(view);
            popups.view.set(view);
        }
        shown.set_compositor(compositor);
        shown
    }

    /// The number its compositor knows it by, which a keeper keeps it by
    /// (see [`AppView::showing`]).
    pub fn id(&self) -> ViewId {
        self.imp().id.get()
    }

    /// The compositor it shows, if it has one yet.
    fn attached(&self) -> Option<Compositor> {
        self.imp().compositor.borrow().clone()
    }

    /// The compositor it shows.
    pub fn compositor(&self) -> Compositor {
        if let Some(compositor) = self.attached() {
            return compositor;
        }
        let compositor = Compositor::new();
        if self.imp().disposed.get() {
            *self.imp().compositor.borrow_mut() = Some(compositor.clone());
        } else {
            self.attach(&compositor);
        }
        compositor
    }

    /// Show `compositor` instead of the one it shows now. Only a view that
    /// isn't running anything can change.
    pub fn set_compositor(&self, compositor: &Compositor) -> bool {
        if self.attached().as_ref() == Some(compositor) {
            return true;
        }
        if self.is_running() || self.imp().disposed.get() {
            return false;
        }
        // What was closed in the one it leaves won't have another view to
        // be stopped by.
        if let Some(timer) = self.imp().close_timer.take() {
            timer.remove();
            if let Some(left) = self.attached() {
                self.stop_closed(&left);
            }
        }
        self.detach();
        self.attach(compositor);
        true
    }

    fn attach(&self, compositor: &Compositor) {
        let imp = self.imp();
        *imp.compositor.borrow_mut() = Some(compositor.clone());
        compositor.add_view(self);
        self.forget();
        let id = self.id();
        // Shown again, it has its windows before the keeper says so.
        if let Some(info) = compositor.kept_info(id) {
            *imp.info.borrow_mut() = info;
        }
        let (width, height) = (self.width(), self.height());
        let scale = self.surface_scale();
        let focused = self.has_focus().then(|| keymap::host_modifiers(&self.display(), None));
        let mapped = self.is_mapped();
        let link = compositor.link();
        if let Some(dnd) = imp.dnd.get() {
            dnd.set_link(link.as_ref());
        }
        if let Some(popups) = imp.popups.get() {
            popups.set_link(link.as_ref());
        }
        compositor.request(Request::AddView { view: id, width, height, scale });
        compositor.request(Request::Mapped { view: id, mapped });
        if let Some(mods) = focused {
            compositor.request(Request::Focus { view: id, focused: true, mods });
        }
        if self.is_realized() {
            self.realize_attached();
        }
        self.windows_changed();
    }

    /// Stop being one of the compositor's views. Its windows here go to
    /// another of them; without one, its programs are stopped.
    fn detach(&self) {
        let imp = self.imp();
        let Some(compositor) = self.attached() else { return };
        if let Some(timer) = imp.waiting.borrow_mut().take() {
            timer.remove();
        }
        if let Some(popups) = imp.popups.get() {
            popups.set_link(None);
        }
        if let Some(dnd) = imp.dnd.get() {
            dnd.set_link(None);
        }
        compositor.remove_view(self.id(), imp.closing.get());
        self.forget();
    }

    /// What it was told of a compositor it no longer shows doesn't stand.
    fn forget(&self) {
        let imp = self.imp();
        imp.info.take();
        imp.shortcuts.take();
        imp.surrounding.take();
        imp.drawn.borrow_mut().clear();
    }

    /// What a realized widget tells its compositor.
    fn realize_attached(&self) {
        let Some(compositor) = self.attached() else { return };
        compositor.enable_dmabuf(&self.display());
        if let Some(surface) = self.native().and_then(|n| n.surface()) {
            self.update_monitor(&surface);
        }
        let host_popups = std::env::var_os("INSULR_COMPOSITOR_LOCAL_POPUPS").is_none();
        let id = self.id();
        compositor.request(Request::HostPopups { view: id, on: host_popups });
    }

    fn surface_scale(&self) -> f64 {
        self.native().and_then(|n| n.surface()).map(|s| s.scale()).unwrap_or(self.scale_factor() as f64)
    }

    /// Asks its compositor, making one if it has none yet.
    fn request(&self, request: Request) {
        self.compositor().request(request);
    }

    /// With `keep`, what's typed here is kept for the next window that
    /// comes while none shows, until the keyboard goes elsewhere, rather
    /// than lost. That's for terminals, where people type ahead: kept for
    /// another program, a key could press a button of a window its person
    /// hasn't seen yet.
    pub fn keep_keys(&self, keep: bool) {
        self.imp().type_ahead.borrow_mut().set(keep && self.imp().info.borrow().windows.is_empty());
    }

    /// Passes on what the keyboard did, unless it's kept.
    fn typed(&self, request: Request) {
        let now = self.imp().type_ahead.borrow_mut().keep(request);
        if let Some(request) = now {
            self.request(request);
        }
    }

    /// When a key or a button was last pressed here, or it was touched.
    pub fn last_input(&self) -> Option<Instant> {
        self.imp().last_input.get()
    }

    /// When the main button was last pressed or let go here with the
    /// pointer a hand, which a program makes it over a link.
    pub fn link_clicked(&self) -> Option<Instant> {
        self.imp().link_clicked.get()
    }

    /// Start a program as a client. It starts once the widget is shown, and
    /// its windows show here. See [`Compositor`] for its environment.
    pub fn spawn(
        &self,
        argv: &[impl AsRef<std::ffi::OsStr>],
        env: &[(impl AsRef<std::ffi::OsStr>, impl AsRef<std::ffi::OsStr>)],
        cwd: Option<&std::path::Path>,
    ) {
        self.start(argv, env, cwd, false);
    }

    /// As `spawn`, for a program that can't be handed its connection in
    /// `WAYLAND_SOCKET`: it connects to the compositor's socket by name.
    /// The compositor then doesn't know which view it was started for, and
    /// its windows show in the compositor's first view, which is this one
    /// unless other views share the compositor.
    pub fn spawn_by_name(
        &self,
        argv: &[impl AsRef<std::ffi::OsStr>],
        env: &[(impl AsRef<std::ffi::OsStr>, impl AsRef<std::ffi::OsStr>)],
        cwd: Option<&std::path::Path>,
    ) {
        self.start(argv, env, cwd, true);
    }

    fn start(
        &self,
        argv: &[impl AsRef<std::ffi::OsStr>],
        env: &[(impl AsRef<std::ffi::OsStr>, impl AsRef<std::ffi::OsStr>)],
        cwd: Option<&std::path::Path>,
        by_name: bool,
    ) {
        let launch = Launch {
            argv: argv.iter().map(|a| a.as_ref().to_owned()).collect(),
            env: env.iter().map(|(k, v)| (k.as_ref().to_owned(), v.as_ref().to_owned())).collect(),
            cwd: cwd.map(|c| c.to_owned()),
            by_name,
        };
        self.stop_closing();
        self.imp().queued.borrow_mut().push(launch);
        self.update_running();
        if self.is_mapped() {
            self.launch_queued();
        }
    }

    fn launch_queued(&self) {
        let queued = std::mem::take(&mut *self.imp().queued.borrow_mut());
        if queued.is_empty() {
            return;
        }
        let compositor = self.compositor();
        let launching = &self.imp().launching;
        launching.set(launching.get() + queued.len());
        for launch in queued {
            let launched = compositor.launch(self.id(), launch);
            launching.set(launching.get() - 1);
            if let Err(e) = launched {
                warn!("starting a program failed: {e}");
                self.program_exited(0, 127 << 8);
            }
        }
        self.update_running();
    }

    /// Ask for a window from a program already running in the compositor.
    /// Returns an activation token to start the program's own "new window"
    /// command with (in `XDG_ACTIVATION_TOKEN`): the window the running
    /// program opens in response, activated with the token, comes to this
    /// view. Firefox and Chromium both pass the token on. Should it not
    /// come, the next new window does, for a while.
    pub fn expect_window(&self) -> String {
        self.claim(None, false)
    }

    /// As `expect_window`, for the window the program gives `app_id`, which
    /// comes to this view before it's first configured if the program sets
    /// the app id by then. A window without it never comes instead.
    pub fn expect_window_with_app_id(&self, app_id: &str) -> String {
        self.claim(Some(app_id.to_string()), false)
    }

    /// As `expect_window`, for the window activated with the token alone,
    /// for a program that activates each window it opens on request before
    /// mapping it, as GTK does with a request's `activation-token`. No
    /// other window comes instead, and one activated with the token after
    /// the view stopped waiting is closed.
    pub fn expect_activated_window(&self) -> String {
        self.claim(None, true)
    }

    /// Stop waiting for the window asked for with `expect_window`, as when
    /// the running program refused to open it.
    pub fn stop_expecting(&self) {
        self.stop_waiting();
    }

    fn claim(&self, app_id: Option<String>, only_token: bool) -> String {
        let id = self.id();
        let claimed = self.compositor().link().and_then(|link| link.call(Call::Claim { view: id, app_id, only_token }));
        let token = match claimed {
            Some(Reply::Claimed(token)) => token,
            _ => String::new(),
        };
        let weak = self.downgrade();
        let timer = glib::timeout_add_local_once(CLAIM_TIMEOUT, move || {
            if let Some(view) = weak.upgrade() {
                view.imp().waiting.borrow_mut().take();
                view.stop_waiting();
            }
        });
        if let Some(old) = self.imp().waiting.borrow_mut().replace(timer) {
            old.remove();
        }
        self.stop_closing();
        self.update_running();
        token
    }

    fn stop_waiting(&self) {
        if let Some(timer) = self.imp().waiting.borrow_mut().take() {
            timer.remove();
        }
        let id = self.id();
        if let Some(compositor) = self.attached() {
            compositor.request(Request::DropClaims { view: id });
        }
        self.update_running();
    }

    /// Whether it shows windows, waits for one, or started a program that
    /// is still running and has no windows in other views.
    pub fn is_running(&self) -> bool {
        let imp = self.imp();
        if imp.disposed.get() {
            return false;
        }
        if imp.waiting.borrow().is_some() || !imp.queued.borrow().is_empty() || imp.launching.get() > 0 {
            return true;
        }
        let Some(compositor) = self.attached() else { return false };
        if compositor.link().is_none() {
            return false;
        }
        let info = imp.info.borrow();
        !info.windows.is_empty() || (info.others == 0 && compositor.spawned_by(self.id()))
    }

    pub(crate) fn update_running(&self) {
        let running = self.is_running();
        if self.imp().running.replace(running) != running {
            self.notify("running");
        }
    }

    /// A program it started exited.
    pub(crate) fn program_exited(&self, pid: u32, status: i32) {
        self.emit_by_name::<()>("exited", &[&pid, &status]);
        // what it started to ask for a window failed
        if status != 0 && self.imp().waiting.borrow().is_some() {
            self.stop_waiting();
        }
        self.update_running();
    }

    /// Until the widget has a size of its own, its windows are sized for
    /// this one: for a view out of sight, such as in a tab that isn't
    /// shown, whose windows would wait for it otherwise.
    pub fn assume_size(&self, width: i32, height: i32) {
        if self.width() > 1 && self.height() > 1 {
            return;
        }
        let (id, scale) = (self.id(), self.surface_scale());
        self.request(Request::Size { view: id, width, height, scale });
    }

    /// Ask its windows to close, as a window's close button would, and leave
    /// it to the programs whether they do: one may ask whether to save first.
    pub fn ask_to_close(&self) {
        let id = self.id();
        self.request(Request::CloseView { view: id });
    }

    /// Ask its windows to close, as a window's close button would. When no
    /// other view of the compositor is left `grace` later, its programs are
    /// stopped, and those that connected by themselves are hung up on.
    pub fn close(&self, grace: Duration) {
        if self.imp().closing.replace(true) {
            return;
        }
        self.stop_waiting();
        let id = self.id();
        self.request(Request::CloseView { view: id });
        let (weak, compositor) = (self.downgrade(), self.attached().map(|c| c.downgrade()));
        let timer = glib::timeout_add_local_once(grace, move || {
            let Some(view) = weak.upgrade() else { return };
            view.imp().close_timer.take();
            if let Some(compositor) = compositor.and_then(|c| c.upgrade()) {
                view.stop_closed(&compositor);
            }
        });
        self.imp().close_timer.replace(Some(timer));
    }

    /// Stops what's left in `compositor` of what was closed here, unless
    /// another view shows it.
    fn stop_closed(&self, compositor: &Compositor) {
        let others = compositor.views().iter().any(|v| v != self && !v.imp().closing.get());
        if !others {
            compositor.terminate();
            compositor.hang_up();
        }
    }

    /// Something is started in it, or moved to it: what was closed there
    /// isn't stopped any more, as that would stop this too.
    fn stop_closing(&self) {
        self.imp().closing.set(false);
        if let Some(timer) = self.imp().close_timer.take() {
            timer.remove();
        }
    }

    pub fn title(&self) -> String {
        self.imp().title.borrow().clone()
    }

    /// Keep the client focused while the widget moves to another window (for
    /// fullscreen, say). Moving it unrealizes it, and a client that lost focus
    /// halfway would cancel what it was doing.
    pub fn hold_focus(&self, hold: bool) {
        let focused = self.has_focus();
        self.request(Request::HoldFocus { hold, focused });
    }

    /// Whether the shown window asked to be fullscreen. Hosts can make the
    /// widget fill the screen while this is true.
    pub fn is_fullscreen(&self) -> bool {
        self.imp().fullscreen.get()
    }

    /// Leave fullscreen, as if the window had asked.
    pub fn unfullscreen(&self) {
        let id = self.id();
        self.request(Request::Unfullscreen { view: id });
    }

    /// The windows it shows.
    pub fn windows(&self) -> Vec<WindowInfo> {
        if self.attached().and_then(|c| c.link()).is_none() {
            return Vec::new();
        }
        self.imp().info.borrow().windows.iter().map(WindowInfo::of).collect()
    }

    /// Show one of its windows and give it the keyboard.
    pub fn show_window(&self, id: u64) {
        self.request(Request::ActivateWindow { window: id });
    }

    /// Show the next (`1`) or previous (`-1`) main window.
    pub fn cycle_windows(&self, delta: i32) {
        let id = self.id();
        self.request(Request::Cycle { view: id, delta });
    }

    pub fn close_window(&self, id: u64) {
        self.request(Request::CloseWindow { window: id });
    }

    /// Move one of its windows, with its dialogs, to another view. A view of
    /// another compositor takes this one's first, which only one that isn't
    /// running anything can.
    pub fn move_window(&self, id: u64, to: &AppView) -> bool {
        let compositor = self.compositor();
        if to == self || !to.set_compositor(&compositor) {
            return false;
        }
        let dest = to.id();
        to.stop_closing();
        compositor.request(Request::MoveWindow { window: id, view: dest });
        true
    }

    pub fn connect_exited<F: Fn(&Self, u32, i32) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("exited", false, move |args| {
            let view = args[0].get::<AppView>().unwrap();
            f(&view, args[1].get().unwrap(), args[2].get().unwrap());
            None
        })
    }

    pub fn connect_windows_changed<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("windows-changed", false, move |args| {
            f(&args[0].get::<AppView>().unwrap());
            None
        })
    }

    /// A program here asked for every key, Insulr's shortcuts and the
    /// desktop's too, or stopped asking; or it was given them, or had them
    /// taken back; or the window with the keyboard changed.
    pub fn connect_shortcuts_changed<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("shortcuts-changed", false, move |args| {
            f(&args[0].get::<AppView>().unwrap());
            None
        })
    }

    /// A program here asks for attention, as a chat client does when a
    /// message comes (see `Event::Attention`).
    pub fn connect_attention<F: Fn(&Self) + 'static>(&self, f: F) -> glib::SignalHandlerId {
        self.connect_local("attention", false, move |args| {
            f(&args[0].get::<AppView>().unwrap());
            None
        })
    }

    /// Whether a program here asks for every key
    /// (`zwp_keyboard_shortcuts_inhibitor_v1`), whether it has them yet or
    /// not.
    pub fn asks_for_shortcuts(&self) -> bool {
        self.imp().shortcuts.get().asked
    }

    /// Whether the window that has the keyboard here has every key: the
    /// host should pass its shortcuts on to it while the view has focus.
    /// While the view has focus, the desktop's are inhibited for it too.
    pub fn has_shortcuts(&self) -> bool {
        self.imp().shortcuts.get().inhibited
    }

    /// Whether programs here may have every key when they ask, as
    /// `allow_shortcuts` last said; `None` before it has.
    pub fn shortcuts_allowed(&self) -> Option<bool> {
        self.imp().shortcuts.get().allowed
    }

    /// Gives the programs here every key when they ask, those asking now
    /// too, or takes them back from them.
    pub fn allow_shortcuts(&self, allow: bool) {
        let id = self.id();
        self.request(Request::AllowShortcuts { view: id, allow });
    }

    /// While it has focus and a program here has every key, the desktop's
    /// shortcuts are inhibited for Insulr's window too, as the program
    /// asked; they're restored when either ends.
    fn sync_system_shortcuts(&self) {
        let want = self.has_focus() && self.has_shortcuts();
        let toplevel = self.native().and_then(|n| n.surface()).and_downcast::<gdk::Toplevel>();
        let imp = self.imp();
        if want && imp.inhibiting.borrow().as_ref() == toplevel.as_ref() {
            return;
        }
        self.restore_system_shortcuts();
        if let Some(toplevel) = toplevel.filter(|_| want) {
            toplevel.inhibit_system_shortcuts(None::<&gdk::Event>);
            *imp.inhibiting.borrow_mut() = Some(toplevel);
        }
    }

    fn restore_system_shortcuts(&self) {
        if let Some(toplevel) = self.imp().inhibiting.take() {
            toplevel.restore_system_shortcuts();
        }
    }

    fn shortcuts_changed(&self) {
        self.sync_system_shortcuts();
        self.emit_by_name::<()>("shortcuts-changed", &[]);
    }

    /// Asks the desktop to lock or confine the pointer for a client, or to
    /// stop, with its region moved from the view's coordinates to those of
    /// the window it's in.
    fn constrain(&self, wanted: Option<&Constrained>) {
        let Some(host) = host::host() else { return };
        let request = wanted.and_then(|wanted| {
            let native = self.native()?;
            let window = native.surface()?;
            let (tx, ty) = native.surface_transform();
            let at = self.compute_point(&native, &graphene::Point::new(0.0, 0.0))?;
            let (ox, oy) = ((at.x() as f64 + tx).round() as i32, (at.y() as f64 + ty).round() as i32);
            let link = Rc::downgrade(&self.attached()?.link()?);
            let region = wanted.region.iter().map(|(add, r)| (*add, Rect::new(r.x + ox, r.y + oy, r.w, r.h))).collect();
            let hint = wanted.hint.map(|(x, y)| (x + ox as f64, y + oy as f64));
            Some(host::Request {
                link,
                view: wanted.view,
                surface: wanted.surface,
                lock: wanted.lock,
                region,
                hint,
                window,
            })
        });
        host.constrain(self.id(), request);
    }

    /// Tells clients when the frames it drew were presented, for those the
    /// frame clock knows of, and checks again soon for the others.
    fn present(&self, clock: &gdk::FrameClock) {
        let Some(compositor) = self.attached() else { return };
        let imp = self.imp();
        let id = self.id();
        // GDK gives the desktop's presentation times as they come, in its
        // clock, and its frame times in CLOCK_MONOTONIC.
        let offset = host::host().map_or(0, |host| host.clock_offset());
        let drawn = std::mem::take(&mut *imp.drawn.borrow_mut());
        let mut waiting = Vec::new();
        for (frame, at) in drawn {
            let timing = match clock.timings(frame) {
                None => Timing::Unknown,
                Some(t) if !t.is_complete() => {
                    if at.elapsed() < PRESENT_WAIT {
                        waiting.push((frame, at));
                        continue;
                    }
                    Timing::Unknown
                }
                Some(t) => {
                    let shown = t.presentation_time();
                    let time = if shown > 0 { shown - offset } else { t.frame_time() };
                    Timing::At { time, refresh: t.refresh_interval(), vsync: shown > 0 }
                }
            };
            compositor.request(Request::Presented { view: id, frame, timing });
        }
        // Those told of while the others were answered are kept too.
        let again = !waiting.is_empty();
        imp.drawn.borrow_mut().splice(0..0, waiting);
        if !again || imp.presenting.borrow().is_some() {
            return;
        }
        let weak = self.downgrade();
        let timer = glib::timeout_add_local(std::time::Duration::from_millis(4), move || {
            let Some(view) = weak.upgrade() else { return glib::ControlFlow::Break };
            let Some(clock) = view.frame_clock() else { return glib::ControlFlow::Break };
            view.imp().presenting.take();
            view.present(&clock);
            glib::ControlFlow::Break
        });
        *imp.presenting.borrow_mut() = Some(timer);
    }

    // ---- setup

    fn setup(&self) {
        let imp = self.imp();
        let _ = imp.dnd.set(Dnd::new(self, self.id()));
        let _ = imp.popups.set(Popups::new(self, self.id()));
        self.setup_im();
        self.setup_pointer();
        self.setup_keyboard();
    }

    fn setup_pointer(&self) {
        let motion = gtk::EventControllerMotion::new();
        let weak = self.downgrade();
        let moved = move |c: &gtk::EventControllerMotion, x: f64, y: f64| {
            if let Some(view) = weak.upgrade() {
                let (id, time) = (view.id(), c.current_event_time());
                let held = c.current_event().map(|e| held_buttons(&e, None));
                if let Some(held) = held {
                    view.imp().pressed_buttons.borrow_mut().retain(|b| is_held(&held, *b) != Some(false));
                }
                if let (Some(host), Some(link)) = (host::host(), view.attached().and_then(|c| c.link())) {
                    host.pointer_in(&link, id);
                }
                view.request(Request::Motion { view: id, popup: None, x, y, time, held });
            }
        };
        motion.connect_enter(moved.clone());
        motion.connect_motion(moved);
        let weak = self.downgrade();
        motion.connect_leave(move |c| {
            let Some(view) = weak.upgrade() else { return };
            // a held button keeps the pointer with the client
            if !view.imp().pressed_buttons.borrow().is_empty() {
                return;
            }
            let (id, time) = (view.id(), c.current_event_time());
            if let Some(host) = host::host() {
                host.pointer_out(id);
            }
            view.request(Request::Leave { view: id, time, unless_pressed: false });
        });
        self.add_controller(motion);

        // Buttons, touch and touchpad gestures arrive raw, so every button
        // and every touch point reaches the client.
        let legacy = gtk::EventControllerLegacy::new();
        let weak = self.downgrade();
        legacy.connect_event(move |_, event| {
            let Some(view) = weak.upgrade() else { return glib::Propagation::Proceed };
            if view.raw_event(event) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
        });
        self.add_controller(legacy);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = self.downgrade();
        scroll.connect_scroll(move |c, dx, dy| {
            let Some(view) = weak.upgrade() else { return glib::Propagation::Proceed };
            let time = c.current_event_time();
            let wheel = c.unit() == gdk::ScrollUnit::Wheel;
            view.request(Request::Axis { dx, dy, wheel, stop: false, time });
            glib::Propagation::Stop
        });
        let weak = self.downgrade();
        scroll.connect_scroll_end(move |c| {
            if let Some(view) = weak.upgrade() {
                let time = c.current_event_time();
                view.request(Request::Axis { dx: 0.0, dy: 0.0, wheel: false, stop: true, time });
            }
        });
        self.add_controller(scroll);
    }

    /// An event's position in widget coordinates.
    fn event_position(&self, event: &gdk::Event) -> Option<(f64, f64)> {
        widget_position(self.upcast_ref(), event)
    }

    fn raw_event(&self, event: &gdk::Event) -> bool {
        let time = event.time();
        match event.event_type() {
            gdk::EventType::ButtonPress | gdk::EventType::ButtonRelease => {
                let Some(be) = event.downcast_ref::<gdk::ButtonEvent>() else { return false };
                let pressed = event.event_type() == gdk::EventType::ButtonPress;
                let button = gdk_button_to_evdev(be.button());
                let held = held_buttons(event, Some(button));
                self.imp().pressed_buttons.borrow_mut().retain(|b| is_held(&held, *b) != Some(false));
                if pressed {
                    self.grab_focus();
                    self.imp().pressed_buttons.borrow_mut().insert(button);
                    self.imp().last_input.set(Some(Instant::now()));
                } else {
                    self.imp().pressed_buttons.borrow_mut().remove(&button);
                }
                if be.button() == gdk::BUTTON_PRIMARY
                    && self.cursor().and_then(|c| c.name()).as_deref() == Some("pointer")
                {
                    self.imp().link_clicked.set(Some(Instant::now()));
                }
                let (id, at) = (self.id(), self.event_position(event));
                self.request(Request::Button { view: id, popup: None, at, button, pressed, time, held: Some(held) });
                true
            }
            gdk::EventType::TouchBegin
            | gdk::EventType::TouchUpdate
            | gdk::EventType::TouchEnd
            | gdk::EventType::TouchCancel => {
                let sequence = event.event_sequence();
                let ptr: *mut gdk::ffi::GdkEventSequence = sequence.to_glib_none().0;
                let key = ptr as usize;
                let imp = self.imp();
                let ty = event.event_type();
                if ty == gdk::EventType::TouchBegin {
                    self.grab_focus();
                    imp.last_input.set(Some(Instant::now()));
                    let slot = imp.next_touch.get();
                    imp.next_touch.set(slot.wrapping_add(1));
                    imp.touches.borrow_mut().insert(key, slot);
                }
                let Some(slot) = imp.touches.borrow().get(&key).copied() else { return true };
                let (id, at) = (self.id(), self.event_position(event));
                let phase = match ty {
                    gdk::EventType::TouchBegin => TouchPhase::Down,
                    gdk::EventType::TouchUpdate => TouchPhase::Motion,
                    gdk::EventType::TouchEnd => TouchPhase::Up,
                    _ => TouchPhase::Cancel,
                };
                self.request(Request::Touch { view: id, slot, phase, at, time });
                if matches!(ty, gdk::EventType::TouchEnd | gdk::EventType::TouchCancel) {
                    imp.touches.borrow_mut().remove(&key);
                }
                true
            }
            gdk::EventType::TouchpadSwipe | gdk::EventType::TouchpadPinch | gdk::EventType::TouchpadHold => {
                let Some(te) = event.downcast_ref::<gdk::TouchpadEvent>() else { return false };
                let phase = match te.gesture_phase() {
                    gdk::TouchpadGesturePhase::Begin => GesturePhase::Begin,
                    gdk::TouchpadGesturePhase::Update => GesturePhase::Update,
                    gdk::TouchpadGesturePhase::End => GesturePhase::End,
                    _ => GesturePhase::Cancel,
                };
                let fingers = te.n_fingers();
                match event.event_type() {
                    gdk::EventType::TouchpadSwipe => {
                        let (dx, dy) = te.deltas();
                        self.request(Request::Swipe { phase, fingers, dx, dy, time });
                    }
                    gdk::EventType::TouchpadPinch => {
                        let (dx, dy) = te.deltas();
                        let (scale, rotation) = (te.pinch_scale(), te.pinch_angle_delta().to_degrees());
                        self.request(Request::Pinch { phase, fingers, dx, dy, scale, rotation, time });
                    }
                    _ => {
                        self.request(Request::HoldGesture { phase, fingers, time });
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn setup_keyboard(&self) {
        let keys = gtk::EventControllerKey::new();
        let weak = self.downgrade();
        keys.connect_key_pressed(move |c, _keyval, keycode, _state| {
            let Some(view) = weak.upgrade() else { return glib::Propagation::Proceed };
            let imp = view.imp();
            imp.last_input.set(Some(Instant::now()));
            // the client repeats keys itself, from wl_keyboard.repeat_info
            if !imp.pressed_keys.borrow_mut().insert(keycode) {
                return glib::Propagation::Stop;
            }
            if view.im_filters()
                && let Some(event) = c.current_event()
                && imp.im.get().is_some_and(|im| im.filter_keypress(&event))
            {
                imp.im_keys.borrow_mut().insert(keycode);
                return glib::Propagation::Stop;
            }
            let time = c.current_event_time();
            let layout = c.group();
            // in case one held down before the view had the keyboard was
            // let go without its release reaching the view
            let mods = keymap::host_modifiers(&view.display(), None);
            view.typed(Request::Key { keycode, pressed: true, layout: Some(layout), time: Some(time), mods });
            glib::Propagation::Stop
        });
        let weak = self.downgrade();
        keys.connect_key_released(move |c, keyval, keycode, _state| {
            let Some(view) = weak.upgrade() else { return };
            let imp = view.imp();
            if imp.im_keys.borrow_mut().remove(&keycode) {
                imp.pressed_keys.borrow_mut().remove(&keycode);
                if let (Some(im), Some(event)) = (imp.im.get(), c.current_event()) {
                    im.filter_keypress(&event);
                }
                return;
            }
            // not pressed here, such as Ctrl held down before the view had
            // the keyboard, which the client only knows of as a modifier
            if !imp.pressed_keys.borrow_mut().remove(&keycode) {
                if let Some(host) = keymap::host_modifiers(&view.display(), Some(keyval)) {
                    view.typed(Request::Modifiers(host));
                }
                return;
            }
            let time = c.current_event_time();
            let layout = c.group();
            view.typed(Request::Key { keycode, pressed: false, layout: Some(layout), time: Some(time), mods: None });
        });
        self.add_controller(keys);

        let focus = gtk::EventControllerFocus::new();
        let weak = self.downgrade();
        focus.connect_enter(move |_| {
            let Some(view) = weak.upgrade() else { return };
            let mods = keymap::host_modifiers(&view.display(), None);
            let id = view.id();
            view.request(Request::Focus { view: id, focused: true, mods });
            view.sync_im_focus();
            view.shortcuts_changed();
        });
        let weak = self.downgrade();
        focus.connect_leave(move |_| {
            let Some(view) = weak.upgrade() else { return };
            let keys: Vec<u32> = view.imp().pressed_keys.borrow_mut().drain().collect();
            view.imp().im_keys.borrow_mut().clear();
            let id = view.id();
            for keycode in keys {
                view.typed(Request::Key { keycode, pressed: false, layout: None, time: None, mods: None });
            }
            view.imp().type_ahead.borrow_mut().forget();
            view.request(Request::Focus { view: id, focused: false, mods: None });
            view.sync_im_focus();
            view.shortcuts_changed();
        });
        self.add_controller(focus);
    }

    // ---- input method

    fn setup_im(&self) {
        let im = gtk::IMMulticontext::new();
        let weak = self.downgrade();
        im.connect_commit(move |_, text| {
            // Not what: it may be a password.
            debug!("input method commit of {} bytes", text.len());
            if let Some(view) = weak.upgrade() {
                view.request(Request::ImCommit(text.to_string()));
            }
        });
        let weak = self.downgrade();
        im.connect_preedit_changed(move |im| {
            let Some(view) = weak.upgrade() else { return };
            let (text, _attrs, cursor) = im.preedit_string();
            debug!("input method preedit of {} bytes at {cursor}", text.len());
            let byte = text.char_indices().nth(cursor.max(0) as usize).map(|(i, _)| i).unwrap_or(text.len());
            view.request(Request::ImPreedit { text: text.to_string(), cursor: byte as i32 });
        });
        let weak = self.downgrade();
        im.connect_preedit_end(move |_| {
            if let Some(view) = weak.upgrade() {
                view.request(Request::ImPreedit { text: String::new(), cursor: 0 });
            }
        });
        let weak = self.downgrade();
        im.connect_delete_surrounding(move |_, offset, chars| {
            let Some(view) = weak.upgrade() else { return false };
            view.request(Request::ImDelete { offset, chars });
            true
        });
        let weak = self.downgrade();
        im.connect_retrieve_surrounding(move |im| {
            let Some(view) = weak.upgrade() else { return false };
            match &*view.imp().surrounding.borrow() {
                Some((text, cursor, anchor)) => {
                    im.set_surrounding_with_selection(text, *cursor, *anchor);
                    true
                }
                None => false,
            }
        });
        let _ = self.imp().im.set(im);
    }

    /// Whether key presses go through the input method before the client.
    /// On a Wayland host the compositor runs the input method and GTK only
    /// sees keys it passed on, and GTK's built-in context would turn every
    /// key into text; clients handle dead keys and compose themselves.
    fn im_filters(&self) -> bool {
        let imp = self.imp();
        if !imp.im_focused.get() {
            return false;
        }
        let Some(im) = imp.im.get() else { return false };
        !matches!(im.context_id().as_str(), "" | "simple" | "gtk-im-context-simple" | "wayland")
    }

    /// The input method has focus while the widget does and the focused
    /// client has text input on.
    fn sync_im_focus(&self) {
        let imp = self.imp();
        let Some(im) = imp.im.get() else { return };
        let want = imp.im_wanted.get() && self.has_focus();
        debug!("input method wanted {} focus {} -> {want}", imp.im_wanted.get(), self.has_focus());
        if want != imp.im_focused.get() {
            imp.im_focused.set(want);
            if want {
                im.focus_in();
            } else {
                im.focus_out();
                im.reset();
            }
        }
    }

    fn update_im(&self, state: &ImState) {
        *self.imp().surrounding.borrow_mut() = state.surrounding.clone();
        let Some(im) = self.imp().im.get() else { return };
        if let Some(r) = state.cursor {
            im.set_cursor_location(&gdk::Rectangle::new(r.x, r.y, r.w.max(1), r.h.max(1)));
        }
        if let Some((text, cursor, anchor)) = &state.surrounding {
            im.set_surrounding_with_selection(text, *cursor, *anchor);
        }
        let purpose = match state.purpose {
            Some(purpose::ALPHA) => gtk::InputPurpose::Alpha,
            Some(purpose::DIGITS) => gtk::InputPurpose::Digits,
            Some(purpose::NUMBER) => gtk::InputPurpose::Number,
            Some(purpose::PHONE) => gtk::InputPurpose::Phone,
            Some(purpose::URL) => gtk::InputPurpose::Url,
            Some(purpose::EMAIL) => gtk::InputPurpose::Email,
            Some(purpose::NAME) => gtk::InputPurpose::Name,
            Some(purpose::PASSWORD) => gtk::InputPurpose::Password,
            Some(purpose::PIN) => gtk::InputPurpose::Pin,
            Some(purpose::TERMINAL) => gtk::InputPurpose::Terminal,
            _ => gtk::InputPurpose::FreeForm,
        };
        let mut hints = gtk::InputHints::empty();
        for (from, to) in [
            (hint::COMPLETION, gtk::InputHints::WORD_COMPLETION),
            (hint::SPELLCHECK, gtk::InputHints::SPELLCHECK),
            (hint::AUTO_CAPITALIZATION, gtk::InputHints::UPPERCASE_SENTENCES),
            (hint::LOWERCASE, gtk::InputHints::LOWERCASE),
            (hint::UPPERCASE, gtk::InputHints::UPPERCASE_CHARS),
            (hint::TITLECASE, gtk::InputHints::UPPERCASE_WORDS),
            (hint::SENSITIVE_DATA, gtk::InputHints::PRIVATE),
        ] {
            if state.hint & from != 0 {
                hints |= to;
            }
        }
        im.set_input_purpose(purpose);
        im.set_input_hints(hints);
    }

    // ---- what the compositor tells the view

    /// What it draws changed, or its clients wait for a frame.
    pub(crate) fn redraw(&self) {
        let imp = self.imp();
        self.queue_draw();
        if let Some(dnd) = imp.dnd.get() {
            dnd.icon_changed();
        }
        if let Some(popups) = imp.popups.get() {
            popups.redraw();
        }
    }

    /// The client reads what a host drag dropped here.
    pub(crate) fn read_drop(&self, mime: String, fd: std::os::fd::OwnedFd) {
        if let Some(dnd) = self.imp().dnd.get() {
            dnd.read(mime, fd);
        }
    }

    pub(crate) fn handle(&self, event: &Event) {
        let imp = self.imp();
        match event {
            Event::Redraw => self.redraw(),
            Event::PopupMap { popup, parent, positioner, geo, bbox, grab } => {
                if let Some(popups) = imp.popups.get() {
                    popups.map(*popup, *parent, positioner, *geo, *bbox, *grab);
                }
            }
            Event::PopupCommit { popup, positioner, geo, bbox } => {
                if let Some(popups) = imp.popups.get() {
                    popups.commit(*popup, positioner, *geo, *bbox);
                }
            }
            Event::PopupReposition { popup, positioner, token } => {
                if let Some(popups) = imp.popups.get() {
                    popups.reposition(*popup, positioner, *token);
                }
            }
            Event::PopupGone { popup } => {
                if let Some(popups) = imp.popups.get() {
                    popups.gone(*popup);
                }
            }
            Event::Cursor(cursor) => self.update_cursor(cursor),
            Event::Windows(info) => {
                *imp.info.borrow_mut() = info.clone();
                self.windows_changed();
            }
            Event::StartDrag { mimes, actions, icon, offset, at } => {
                if let Some(dnd) = imp.dnd.get() {
                    dnd.start(mimes.clone(), *actions, *icon, *offset, *at);
                }
            }
            Event::DragEnded => {
                if let Some(dnd) = imp.dnd.get() {
                    dnd.drag_over();
                }
            }
            Event::DropStatus { action } => {
                if let Some(dnd) = imp.dnd.get() {
                    dnd.status(*action);
                }
            }
            Event::FinishDrop { action } => {
                if let Some(dnd) = imp.dnd.get() {
                    dnd.finish(*action);
                }
            }
            Event::ImEnable(on) => {
                imp.im_wanted.set(*on);
                if !on {
                    imp.surrounding.take();
                }
                self.sync_im_focus();
            }
            Event::ImUpdate(state) => self.update_im(state),
            Event::Shortcuts(shortcuts) => {
                imp.shortcuts.set(*shortcuts);
                self.shortcuts_changed();
            }
            Event::Constrain(wanted) => self.constrain(wanted.as_ref()),
            Event::Presenting { frame } => {
                imp.drawn.borrow_mut().push((*frame, Instant::now()));
                if let Some(clock) = self.frame_clock() {
                    self.present(&clock);
                }
            }
            Event::Attention => self.emit_by_name::<()>("attention", &[]),
            // the compositor's own
            _ => {}
        }
    }

    fn update_cursor(&self, cursor: &proto::Cursor) {
        let cursor = match cursor {
            proto::Cursor::Hidden => gdk::Cursor::from_name("none", None),
            proto::Cursor::Named(name) => {
                debug!("cursor {name}");
                gdk::Cursor::from_name(name, gdk::Cursor::from_name("default", None).as_ref())
            }
            proto::Cursor::Surface { root, hotspot } => {
                debug!("cursor from a surface");
                let link = self.attached().and_then(|c| c.link());
                link.and_then(|link| link.store.borrow().cursor(*root, *hotspot))
            }
        };
        if cursor.is_some() {
            self.set_cursor(cursor.as_ref());
            if let Some(popups) = self.imp().popups.get() {
                popups.set_cursor(cursor.as_ref());
            }
        }
    }

    fn windows_changed(&self) {
        let imp = self.imp();
        let (title, fullscreen, mine) = {
            let info = imp.info.borrow();
            (info.title.clone(), info.fullscreen, info.windows.len())
        };
        if *imp.title.borrow() != title {
            *imp.title.borrow_mut() = title;
            self.notify("title");
        }
        if imp.fullscreen.replace(fullscreen) != fullscreen {
            self.notify("fullscreen");
        }
        // the window it waited for came
        if mine > 0
            && let Some(timer) = imp.waiting.borrow_mut().take()
        {
            timer.remove();
        }
        if mine > 0 {
            let typed = imp.type_ahead.borrow_mut().end();
            for request in typed {
                self.request(request);
            }
        }
        self.queue_draw();
        self.emit_by_name::<()>("windows-changed", &[]);
        self.shortcuts_changed();
        self.update_running();
    }

    pub(crate) fn wayland_toplevel(&self) -> Option<gdk_wayland::WaylandToplevel> {
        self.native()?.surface()?.downcast::<gdk_wayland::WaylandToplevel>().ok()
    }

    /// The fraction of a device pixel the widget's origin sits off the
    /// pixel grid, as a logical offset that undoes it.
    fn pixel_offset(&self) -> (f32, f32) {
        let Some(native) = self.native() else { return (0.0, 0.0) };
        let Some(surface) = native.surface() else { return (0.0, 0.0) };
        let scale = surface.scale();
        let Some(p) = self.compute_point(&native, &graphene::Point::new(0.0, 0.0)) else { return (0.0, 0.0) };
        let (tx, ty) = native.surface_transform();
        let fix = |v: f64| {
            let device = v * scale;
            ((device.round() - device) / scale) as f32
        };
        (fix(p.x() as f64 + tx), fix(p.y() as f64 + ty))
    }

    fn update_monitor(&self, surface: &gdk::Surface) {
        let Some(monitor) = self.display().monitor_at_surface(surface) else { return };
        let geometry = monitor.geometry();
        let (width, height) = (geometry.width(), geometry.height());
        let refresh = monitor.refresh_rate();
        if let Some(compositor) = self.attached() {
            compositor.request(Request::Monitor { width, height, refresh });
        }
    }
}

/// An event's position in `widget`'s coordinates.
pub(crate) fn widget_position(widget: &gtk::Widget, event: &gdk::Event) -> Option<(f64, f64)> {
    let (x, y) = event.position()?;
    let native = widget.native()?;
    let (tx, ty) = native.surface_transform();
    let p = native.compute_point(widget, &graphene::Point::new((x - tx) as f32, (y - ty) as f32))?;
    Some((p.x() as f64, p.y() as f64))
}

/// GDK's modifier state during `event`, which says the buttons held (see
/// `is_held`), with no answer for `except`, the button the event presses
/// or releases. gtk-rs drops the bits GDK sets for buttons past the fifth,
/// so the state is read raw.
pub(crate) fn held_buttons(event: &gdk::Event, except: Option<u32>) -> Held {
    // SAFETY: it only reads the event, which is there through the call.
    let mask = unsafe { gdk::ffi::gdk_event_get_modifier_state(event.to_glib_none().0) };
    let wayland = event.display().is_some_and(|d| d.is::<gdk_wayland::WaylandDisplay>());
    Held { mask, wayland, except }
}

/// Whether `button` is held as `held` has it, as `button_held` says.
pub(crate) fn is_held(held: &Held, button: u32) -> Option<bool> {
    if Some(button) == held.except { None } else { button_held(held.mask, button, held.wayland) }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib};
    use insulr_keeper::proto::Target;

    use super::AppView;
    use crate::Compositor;
    use crate::clipboard::Bridge;
    use crate::link::Link;

    /// Runs the main loop for `time`, or until `done`.
    fn run(time: Duration, done: impl Fn() -> bool) {
        let from = Instant::now();
        while from.elapsed() < time && !done() {
            glib::MainContext::default().iteration(false);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    // One test in a process of its own, as GTK stays with the thread that
    // starts it, whose main loop the other tests would use too.
    #[test]
    fn views() {
        if std::env::var_os("INSULR_TEST_VIEWS").is_none() {
            let mut own = std::process::Command::new(std::env::current_exe().unwrap());
            own.args(["view::tests::views", "--exact", "--nocapture"]).env("INSULR_TEST_VIEWS", "1");
            assert!(own.status().unwrap().success());
            return;
        }
        // Its windows would open on the desktop of whoever runs it.
        if std::env::var_os("INSULR_TEST_DISPLAY").is_none() {
            eprintln!("skipped, as INSULR_TEST_DISPLAY isn't set");
            return;
        }
        if let Err(e) = gtk::init() {
            panic!("no display: {e}");
        }
        a_program_started_after_a_close_stays();
        a_view_shown_again_is_the_same_to_its_menus_and_drops();
        a_kept_selection_gives_way_to_a_newer_one();
    }

    // A program that was kept has what it copied before still, and what's
    // been copied elsewhere since is on the clipboard.
    fn a_kept_selection_gives_way_to_a_newer_one() {
        let display = gdk::Display::default().unwrap();
        if display.type_().name() != "GdkX11Display" {
            eprintln!("skipped: another program's copy needs a window with the keyboard here");
            return;
        }
        let elsewhere = gdk::Display::open(Some(display.name().as_str())).unwrap().clipboard();
        let here = display.clipboard();
        let link = Link::local(insulr_keeper::Options::default()).unwrap();
        let bridge = Bridge::new(&link, here.clone(), Target::Clipboard);
        elsewhere.set_text("newer");
        bridge.client_kept(vec!["text/plain".into()]);
        run(Duration::from_millis(1500), || here.is_local());
        assert!(!here.is_local() && elsewhere.is_local());
        elsewhere.set_content(None::<&gdk::ContentProvider>).unwrap();
        run(Duration::from_secs(5), || here.formats().mime_types().is_empty());
        bridge.client_kept(vec!["text/plain".into()]);
        run(Duration::from_secs(5), || here.is_local());
        assert!(here.is_local(), "nothing was copied since");
        here.set_content(None::<&gdk::ContentProvider>).unwrap();
    }

    fn a_program_started_after_a_close_stays() {
        let view = AppView::new();
        let window = gtk::Window::builder().child(&view).default_width(300).default_height(200).build();
        window.present();
        let ended = Rc::new(Cell::new(0));
        let count = ended.clone();
        view.connect_local("exited", false, move |_| {
            count.set(count.get() + 1);
            None
        });
        let none: [(&str, &str); 0] = [];
        view.spawn(&["sleep", "0.1"], &none, None);
        view.close(Duration::from_millis(500));
        run(Duration::from_secs(5), || ended.get() == 1);
        view.spawn(&["sleep", "30"], &none, None);
        run(Duration::from_millis(1000), || ended.get() == 2);
        assert_eq!(ended.get(), 1, "it was stopped with what was closed before");
        // Asked to close, a program may take as long as it likes.
        view.ask_to_close();
        run(Duration::from_millis(300), || ended.get() == 2);
        assert_eq!(ended.get(), 1, "it was only asked");
        // One that's closed itself is.
        view.close(Duration::from_millis(50));
        run(Duration::from_secs(5), || ended.get() == 2);
        assert_eq!(ended.get(), 2);
        window.destroy();
    }

    fn a_view_shown_again_is_the_same_to_its_menus_and_drops() {
        let view = AppView::showing(&Compositor::new(), 7);
        let imp = view.imp();
        let ids = [view.id(), imp.popups.get().unwrap().view.get(), imp.dnd.get().unwrap().view.get()];
        assert_eq!(ids, [7; 3]);
    }
}
