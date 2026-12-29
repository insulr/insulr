//! The GTK side of drag and drop. A client's drag becomes a `GdkDrag` from
//! the widget's surface, with the client's icon drawn as the drag icon. GTK
//! drags over the widget, including those, arrive at a `GtkDropTargetAsync`
//! and go to the client under the pointer.

use std::cell::{Cell, RefCell};
use std::os::fd::OwnedFd;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use insulr_keeper::proto::{Request, ViewId, action};
use tracing::debug;

use crate::clipboard::{self, ClientProvider, Origin};
use crate::files::{self, HostFiles};
use crate::link::Link;
use crate::popup::widest_screen;

/// GDK's actions for a client's (see `proto::action`).
pub fn to_gdk(actions: u32) -> gdk::DragAction {
    let mut out = gdk::DragAction::empty();
    if actions & action::COPY != 0 {
        out |= gdk::DragAction::COPY;
    }
    if actions & action::MOVE != 0 {
        out |= gdk::DragAction::MOVE;
    }
    if actions & action::ASK != 0 {
        out |= gdk::DragAction::ASK;
    }
    out
}

pub fn from_gdk(actions: gdk::DragAction) -> u32 {
    let mut out = 0;
    if actions.contains(gdk::DragAction::COPY) || actions.contains(gdk::DragAction::LINK) {
        out |= action::COPY;
    }
    if actions.contains(gdk::DragAction::MOVE) {
        out |= action::MOVE;
    }
    if actions.contains(gdk::DragAction::ASK) {
        out |= action::ASK;
    }
    out
}

/// Drag and drop for one view.
pub struct Dnd {
    link: RefCell<Weak<Link>>,
    pub view: Cell<ViewId>,
    widget: glib::WeakRef<gtk::Widget>,
    drag: RefCell<Option<gdk::Drag>>,
    icon: RefCell<Option<IconView>>,
    drop: RefCell<Option<gdk::Drop>>,
    drop_mimes: RefCell<Vec<String>>,
    /// The drop's text, read once for every text type a client asks for:
    /// GDK doesn't run two value reads of one drop at a time. Each drop
    /// has its own, as a read can end once the next is there.
    drop_text: RefCell<Rc<RefCell<TextRead>>>,
    /// Where the programs have the files the drop holds, for a compositor
    /// that maps them (see `FileMap`).
    drop_files: RefCell<HostFiles>,
    /// The action the client last chose for the drop.
    action: Cell<gdk::DragAction>,
    /// The client took the drop and hasn't finished with it.
    dropped: Cell<bool>,
}

#[derive(Default)]
enum TextRead {
    #[default]
    Idle,
    Reading(Vec<OwnedFd>),
    Done(String),
}

fn send_text(text: &str, fd: OwnedFd) {
    let bytes = glib::Bytes::from_owned(text.as_bytes().to_vec());
    clipboard::copy_to_fd(gio::MemoryInputStream::from_bytes(&bytes).upcast(), fd);
}

/// What a client of the compositor behind `link` drags, when `drop` is of
/// its drag: the drag came back to a view of the compositor it began in.
fn own_drag(drop: &gdk::Drop, link: &Rc<Link>) -> Option<ClientProvider> {
    drop.drag()?.content().downcast::<ClientProvider>().ok().filter(|provider| provider.is_from(link))
}

/// The types to offer the clients of the compositor behind `link` for
/// `drop`.
fn offered(drop: &gdk::Drop, link: &Rc<Link>) -> Vec<String> {
    if link.file_map().is_none() {
        return clipboard::host_mimes(&drop.formats());
    }
    match own_drag(drop, link) {
        // Every type its client has: both run on the same computer.
        Some(provider) => clipboard::host_mimes(&provider.client_formats()),
        None => files::without_portal(clipboard::host_mimes(&drop.formats())),
    }
}

/// Write the data of `drop` to `fd` as `mime`, as it is.
fn read_plain(drop: &gdk::Drop, drop_text: &Rc<RefCell<TextRead>>, mime: String, fd: OwnedFd) {
    let formats = drop.formats();
    let wanted = clipboard::host_mime_for(&formats, &mime);
    if wanted == clipboard::TEXT && !formats.contain_mime_type(clipboard::TEXT) {
        let mut text = drop_text.borrow_mut();
        match &mut *text {
            TextRead::Done(done) => send_text(done, fd),
            TextRead::Reading(waiting) => waiting.push(fd),
            TextRead::Idle => {
                *text = TextRead::Reading(vec![fd]);
                let shared = drop_text.clone();
                drop.read_value_async(
                    glib::Type::STRING,
                    glib::Priority::DEFAULT,
                    None::<&gio::Cancellable>,
                    move |res| {
                        let value = res.ok().and_then(|v| v.get::<String>().ok()).unwrap_or_default();
                        let waiting = std::mem::replace(&mut *shared.borrow_mut(), TextRead::Done(value.clone()));
                        if let TextRead::Reading(fds) = waiting {
                            for fd in fds {
                                send_text(&value, fd);
                            }
                        }
                    },
                );
            }
        }
        return;
    }
    drop.read_async(&[wanted.as_str()], glib::Priority::DEFAULT, None::<&gio::Cancellable>, move |res| match res {
        Ok((input, _)) => clipboard::copy_to_fd(input, fd),
        Err(e) => debug!("reading the drop failed: {e}"),
    });
}

impl Dnd {
    pub fn new(widget: &impl IsA<gtk::Widget>, view: ViewId) -> Rc<Dnd> {
        let dnd = Rc::new(Dnd {
            link: RefCell::new(Weak::new()),
            view: Cell::new(view),
            widget: widget.upcast_ref::<gtk::Widget>().downgrade(),
            drag: RefCell::new(None),
            icon: RefCell::new(None),
            drop: RefCell::new(None),
            drop_mimes: RefCell::new(Vec::new()),
            drop_text: RefCell::default(),
            drop_files: RefCell::default(),
            action: Cell::new(gdk::DragAction::empty()),
            dropped: Cell::new(false),
        });
        let all = gdk::DragAction::COPY | gdk::DragAction::MOVE | gdk::DragAction::LINK | gdk::DragAction::ASK;
        let target = gtk::DropTargetAsync::new(None, all);
        let weak = Rc::downgrade(&dnd);
        target.connect_drag_enter(move |_, drop, x, y| {
            weak.upgrade().map(|d| d.enter(drop, x, y)).unwrap_or(gdk::DragAction::empty())
        });
        let weak = Rc::downgrade(&dnd);
        target.connect_drag_motion(move |_, _, x, y| {
            weak.upgrade().map(|d| d.motion(x, y)).unwrap_or(gdk::DragAction::empty())
        });
        let weak = Rc::downgrade(&dnd);
        target.connect_drag_leave(move |_, _| {
            if let Some(d) = weak.upgrade() {
                d.leave();
            }
        });
        let weak = Rc::downgrade(&dnd);
        target.connect_drop(move |_, drop, x, y| weak.upgrade().is_some_and(|d| d.dropped(drop, x, y)));
        widget.add_controller(target);
        dnd
    }

    /// The compositor the view shows.
    pub fn set_link(&self, link: Option<&Rc<Link>>) {
        *self.link.borrow_mut() = link.map(Rc::downgrade).unwrap_or_default();
    }

    fn link(&self) -> Option<Rc<Link>> {
        crate::link::live(&self.link.borrow())
    }

    /// A client started dragging from the pointer's position, `at`. Its
    /// icon is the tree `icon`, whose top-left is `offset` from the
    /// pointer.
    pub fn start(
        &self,
        mimes: Vec<String>,
        actions: u32,
        icon: Option<u64>,
        offset: (i32, i32),
        at: Option<(f64, f64)>,
    ) {
        debug!("client drag {mimes:?} {actions:?} at {at:?}");
        let Some(link) = self.link() else { return };
        let begun = (|| {
            let widget = self.widget.upgrade()?;
            let native = widget.native()?;
            let surface = native.surface()?;
            let device = widget.display().default_seat()?.pointer()?;
            let at = at.unwrap_or_default();
            let point = widget.compute_point(&native, &graphene::Point::new(at.0 as f32, at.1 as f32))?;
            let (tx, ty) = native.surface_transform();
            let provider = ClientProvider::new(&link, Origin::Drag, mimes);
            gdk::Drag::begin(
                &surface,
                &device,
                &provider,
                to_gdk(actions),
                point.x() as f64 + tx,
                point.y() as f64 + ty,
            )
        })();
        let Some(drag) = begun else {
            debug!("GTK refused the drag");
            link.request(Request::DragEnded { finished: false });
            return;
        };
        if let Some(icon) = icon {
            let view = IconView::new(&link, icon);
            let (hx, hy) = offset;
            drag.set_hotspot(-hx, -hy);
            gtk::DragIcon::for_drag(&drag).set_child(Some(&view));
            *self.icon.borrow_mut() = Some(view);
        }
        let weak = self.link.borrow().clone();
        drag.connect_selected_action_notify(move |drag| {
            if let Some(link) = weak.upgrade() {
                link.request(Request::DragAction(from_gdk(drag.selected_action())));
            }
        });
        let weak = self.link.borrow().clone();
        drag.connect_drop_performed(move |_| {
            if let Some(link) = weak.upgrade() {
                link.request(Request::DragDropped);
            }
        });
        let weak = self.link.borrow().clone();
        drag.connect_dnd_finished(move |_| {
            if let Some(link) = weak.upgrade() {
                link.request(Request::DragEnded { finished: true });
            }
        });
        let weak = self.link.borrow().clone();
        drag.connect_cancel(move |_, reason| {
            debug!("drag canceled: {reason:?}");
            if let Some(link) = weak.upgrade() {
                link.request(Request::DragEnded { finished: false });
            }
        });
        *self.drag.borrow_mut() = Some(drag);
    }

    /// The drag icon surface committed.
    pub fn icon_changed(&self) {
        if let Some(icon) = self.icon.borrow().as_ref() {
            icon.queue_resize();
            icon.queue_draw();
        }
    }

    /// The client drag is over (the state already knows).
    pub fn drag_over(&self) {
        self.drag.borrow_mut().take();
        self.icon.borrow_mut().take();
    }

    fn enter(&self, drop: &gdk::Drop, x: f64, y: f64) -> gdk::DragAction {
        let Some(link) = self.link() else { return gdk::DragAction::empty() };
        let mimes = offered(drop, &link);
        debug!("GTK drag entered: {mimes:?} {:?}", drop.actions());
        *self.drop.borrow_mut() = Some(drop.clone());
        *self.drop_mimes.borrow_mut() = mimes.clone();
        self.drop_text.take();
        self.drop_files.take();
        self.action.set(gdk::DragAction::empty());
        self.dropped.set(false);
        let actions = from_gdk(drop.actions());
        let view = self.view.get();
        link.request(Request::DropEnter { view, mimes, actions, x, y });
        self.action.get()
    }

    fn motion(&self, x: f64, y: f64) -> gdk::DragAction {
        if let Some(link) = self.link() {
            link.request(Request::DropMotion { x, y });
        }
        self.action.get()
    }

    fn leave(&self) {
        if let Some(link) = self.link() {
            link.request(Request::DropLeave);
        }
        if !self.dropped.get() {
            self.drop.borrow_mut().take();
        }
    }

    /// The user dropped here. The client takes the drop if it last said it
    /// would (see `status`), which it has said of where the pointer is now
    /// by the time the motion returns.
    fn dropped(&self, drop: &gdk::Drop, x: f64, y: f64) -> bool {
        let Some(link) = self.link() else { return false };
        *self.drop.borrow_mut() = Some(drop.clone());
        link.request(Request::DropMotion { x, y });
        let taken = !self.action.get().is_empty();
        link.request(Request::Drop);
        debug!("GTK drop at {x},{y}: taken {taken}");
        self.dropped.set(taken);
        if !taken {
            self.drop.borrow_mut().take();
        }
        taken
    }

    /// The client changed which action it would take.
    pub fn status(&self, action: u32) {
        debug!("client drop action {action:?}");
        let action = to_gdk(action);
        self.action.set(action);
        if let Some(drop) = self.drop.borrow().as_ref() {
            drop.status(action | drop.actions(), action);
        }
    }

    /// The client reads the drop's data.
    pub fn read(&self, mime: String, fd: OwnedFd) {
        debug!("client reads the drop as {mime}");
        let Some(drop) = self.drop.borrow().clone() else { return };
        let link = self.link();
        if let Some(link) = &link
            && let Some(map) = link.file_map()
        {
            if let Some(provider) = own_drag(&drop, link) {
                // Straight from the client that drags, as a paste between
                // two clients is: its files are where both run.
                provider.send(&mime, fd);
                return;
            }
            if files::holds_files(&drop.formats()) && files::Shape::of(&mime).is_some() {
                let (held, text) = (self.drop_files.borrow().clone(), self.drop_text.borrow().clone());
                let (asked, plain) = (drop.clone(), drop.clone());
                let ask = move || async move {
                    let list = asked.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await;
                    files::give(&map, list, false).await
                };
                held.send(mime, fd, ask, move |mime, fd| read_plain(&plain, &text, mime, fd));
                return;
            }
        }
        read_plain(&drop, &self.drop_text.borrow(), mime, fd);
    }

    /// The client finished with the drop.
    pub fn finish(&self, action: u32) {
        self.dropped.set(false);
        if let Some(drop) = self.drop.borrow_mut().take() {
            drop.finish(to_gdk(action));
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct IconView {
        pub link: RefCell<Weak<Link>>,
        /// The icon's tree.
        pub root: Cell<Option<u64>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for IconView {
        const NAME: &'static str = "InsulrDragIcon";
        type Type = super::IconView;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for IconView {}

    impl WidgetImpl for IconView {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let link = crate::link::live(&self.link.borrow());
            let size = link.zip(self.root.get()).and_then(|(link, root)| link.store.borrow().root_size(root));
            let (w, h) = size.unwrap_or_default();
            let n = if orientation == gtk::Orientation::Horizontal { w } else { h };
            let n = n.clamp(0, widest_screen(&self.obj().display()));
            (n, n, -1, -1)
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(root) = self.root.get() else { return };
            let Some(link) = crate::link::live(&self.link.borrow()) else { return };
            link.store.borrow().draw_tree(root, (0, 0), snapshot);
        }
    }
}

glib::wrapper! {
    /// Draws a client's drag icon surface.
    pub struct IconView(ObjectSubclass<imp::IconView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl IconView {
    fn new(link: &Rc<Link>, root: u64) -> IconView {
        let view: IconView = glib::Object::new();
        *view.imp().link.borrow_mut() = Rc::downgrade(link);
        view.imp().root.set(Some(root));
        view
    }
}
