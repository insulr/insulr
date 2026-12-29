//! Client popups (menus, `<select>` lists, tooltips) as GTK popovers. Each
//! `xdg_popup` is shown in a `GtkPopover` of its own, which the host
//! compositor places, so a menu can extend past the widget like any GTK
//! popover, and the screen edge, not the pane, constrains it. GTK draws and
//! grabs for the popover; a small widget inside draws the client's surfaces
//! and passes input back.
//!
//! The client's positioner becomes the popover's position, alignment,
//! pointing-to rectangle and offset. Popovers flip along their main axis and
//! slide along the other, which covers menus, submenus, context menus and
//! dropdowns; the client is then configured with wherever the host put it.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};
use std::sync::OnceLock;

use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use insulr_keeper::proto::{Edges, PopupParent, Positioner, Rect, Request, ViewId, gdk_button_to_evdev};
use tracing::debug;

use crate::link::Link;
use crate::view::{held_buttons, widget_position};

const CSS: &str = "
popover.insulr-client-popup, popover.insulr-client-popup > contents {
  background: none; border: none; box-shadow: none; padding: 0; margin: 0;
  border-radius: 0; min-width: 0; min-height: 0; outline: none;
}";

/// How long a program has to destroy a popup that closed before the keyboard
/// stops waiting for it.
const CLOSING: std::time::Duration = std::time::Duration::from_secs(1);

struct HostPopup {
    /// The number the compositor knows the popup by, which is its tree's.
    id: u64,
    /// The popup it hangs from, when that's one.
    parent: Option<u64>,
    link: Weak<Link>,
    popover: gtk::Popover,
    content: PopupView,
    /// The client surface tree's extent, in its own coordinates.
    bbox: Cell<Rect>,
    /// The window geometry inside that.
    geo: Cell<Rect>,
    /// Where the client parent's window geometry starts in the popover's
    /// parent widget.
    parent_origin: Cell<(i32, i32)>,
    grab: bool,
    /// The geometry last sent to the client.
    placed: Cell<Option<Rect>>,
    /// A reposition request waiting for the host's answer.
    token: Cell<Option<u32>>,
    /// The client was told the popup is done.
    done: Cell<bool>,
}

impl HostPopup {
    fn dismiss(&self) {
        if !self.done.replace(true)
            && let Some(link) = crate::link::live(&self.link)
        {
            link.request(Request::PopupDone { popup: self.id });
        }
    }
}

pub struct Popups {
    link: RefCell<Weak<Link>>,
    pub view: Cell<ViewId>,
    widget: glib::WeakRef<gtk::Widget>,
    list: RefCell<Vec<Rc<HostPopup>>>,
    keys: Rc<RefCell<HashSet<u32>>>,
    cursor: RefCell<Option<gdk::Cursor>>,
}

/// A popover's position and cross-axis alignment, the rectangle it points
/// to and its offset, for a client positioner. `origin` is where the client
/// parent's window geometry starts in the popover's parent widget.
///
/// A popover anchors to one edge of the rectangle (by position) and, along
/// that edge, to its start, end or middle (by alignment). Where the client's
/// anchor point is elsewhere, the rectangle shrinks to a line through it.
fn popover_layout(
    pos: &Positioner,
    origin: (i32, i32),
    geo: Rect,
    bbox: Rect,
) -> (gtk::PositionType, gtk::Align, gdk::Rectangle, (i32, i32)) {
    let a = pos.anchor_rect;
    let r = Rect::new(origin.0 + a.x, origin.1 + a.y, a.w, a.h);
    // the client's own shadow lies outside its window geometry
    let (left, right) = (geo.x - bbox.x, (bbox.x + bbox.w) - (geo.x + geo.w));
    let (top, bottom) = (geo.y - bbox.y, (bbox.y + bbox.h) - (geo.y + geo.h));
    let side = |edges: Edges| match edges {
        Edges::Top => Some((0, -1)),
        Edges::Bottom => Some((0, 1)),
        Edges::Left => Some((-1, 0)),
        Edges::Right => Some((1, 0)),
        Edges::TopLeft => Some((-1, -1)),
        Edges::TopRight => Some((1, -1)),
        Edges::BottomLeft => Some((-1, 1)),
        Edges::BottomRight => Some((1, 1)),
        Edges::None => None,
    };
    // the side of the anchor rectangle the anchor point is on: -1, 0 or 1
    let (sx, sy) = side(pos.anchor).unwrap_or((0, 0));
    // the direction the popup extends from the anchor point
    let (gx, gy) = side(pos.gravity).unwrap_or((0, 1));
    let point = |side: i32, start: i32, len: i32| match side {
        -1 => start,
        1 => start + len,
        _ => start + len / 2,
    };
    let (ax, ay) = (point(sx, r.x, r.w), point(sy, r.y, r.h));
    let align = |g: i32| match g {
        1 => gtk::Align::Start,
        -1 => gtk::Align::End,
        _ => gtk::Align::Center,
    };
    // The span a popover uses along an axis: an edge (`main`) or, across
    // it, the start, middle or end (by the direction `g`). It stays the
    // rectangle's when the anchor point is there already.
    let edge = |main: i32, side: i32, start: i32, len: i32, at: i32| {
        if main == side {
            (start, len.max(1))
        } else if main > 0 {
            (at - 1, 1)
        } else {
            (at, 1)
        }
    };
    let across = |g: i32, side: i32, start: i32, len: i32, at: i32| {
        if g == -side || (g == 0 && side == 0) {
            (start, len.max(1))
        } else if g < 0 {
            (at - 1, 1)
        } else {
            (at, 1)
        }
    };
    let shift = |g: i32, before: i32, after: i32| match g {
        1 => -before,
        -1 => after,
        _ => (after - before) / 2,
    };
    // Beside the rectangle (a submenu) rather than above or below it (a
    // dropdown, a context menu): it should flip sideways.
    let beside = gx != 0 && gx == sx && gy != sy;
    let (position, cross, (x, w), (y, h), (dx, dy)) = if gy != 0 && !beside {
        let main = if gy > 0 { gtk::PositionType::Bottom } else { gtk::PositionType::Top };
        (
            main,
            align(gx),
            across(gx, sx, r.x, r.w, ax),
            edge(gy, sy, r.y, r.h, ay),
            (shift(gx, left, right), shift(gy, top, bottom)),
        )
    } else {
        let main = if gx >= 0 { gtk::PositionType::Right } else { gtk::PositionType::Left };
        let gx = if gx == 0 { 1 } else { gx };
        (
            main,
            align(gy),
            edge(gx, sx, r.x, r.w, ax),
            across(gy, sy, r.y, r.h, ay),
            (shift(gx, left, right), shift(gy, top, bottom)),
        )
    };
    (position, cross, gdk::Rectangle::new(x, y, w, h), (dx + pos.offset.0, dy + pos.offset.1))
}

/// How wide or high the largest screen is, past which nothing of a popup or
/// a drag's icon shows.
pub fn widest_screen(display: &gdk::Display) -> i32 {
    let monitors = display.monitors();
    let screens = monitors.iter::<gdk::Monitor>().flatten().map(|monitor| monitor.geometry());
    screens.map(|screen| screen.width().max(screen.height())).max().unwrap_or(1).max(1)
}

/// Where a widget's origin is in its native surface.
fn origin_in_surface(widget: &gtk::Widget) -> Option<(i32, i32)> {
    let native = widget.native()?;
    let p = widget.compute_point(&native, &graphene::Point::new(0.0, 0.0))?;
    let (tx, ty) = native.surface_transform();
    Some(((p.x() as f64 + tx).round() as i32, (p.y() as f64 + ty).round() as i32))
}

impl Popups {
    pub fn new(widget: &impl IsA<gtk::Widget>, view: ViewId) -> Rc<Popups> {
        static CSS_LOADED: OnceLock<()> = OnceLock::new();
        CSS_LOADED.get_or_init(|| {
            if let Some(display) = gdk::Display::default() {
                let provider = gtk::CssProvider::new();
                provider.load_from_string(CSS);
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
        });
        Rc::new(Popups {
            link: RefCell::new(Weak::new()),
            view: Cell::new(view),
            widget: widget.upcast_ref::<gtk::Widget>().downgrade(),
            list: RefCell::new(Vec::new()),
            keys: Rc::default(),
            cursor: RefCell::new(None),
        })
    }

    /// The compositor the view shows; its popups are dismissed first.
    pub fn set_link(&self, link: Option<&Rc<Link>>) {
        self.dismiss_all();
        *self.link.borrow_mut() = link.map(Rc::downgrade).unwrap_or_default();
    }

    fn link(&self) -> Option<Rc<Link>> {
        crate::link::live(&self.link.borrow())
    }

    fn find(&self, popup: u64) -> Option<Rc<HostPopup>> {
        self.list.borrow().iter().find(|p| p.id == popup).cloned()
    }

    /// The widget to put a popup's popover on, and where the client parent's
    /// window geometry starts in it.
    fn parent_of(&self, parent: PopupParent) -> Option<(gtk::Widget, (i32, i32))> {
        match parent {
            PopupParent::Popup(id) => {
                let host = self.find(id)?;
                let (geo, bbox) = (host.geo.get(), host.bbox.get());
                Some((host.content.clone().upcast(), (geo.x - bbox.x, geo.y - bbox.y)))
            }
            PopupParent::Window { x, y } => Some((self.widget.upgrade()?, (x, y))),
        }
    }

    /// Show a popup that is ready for its first configure. Falls back to
    /// placing it inside the widget when that isn't possible.
    pub fn map(
        self: &Rc<Self>,
        popup: u64,
        parent: Option<PopupParent>,
        positioner: &Positioner,
        geo: Rect,
        bbox: Rect,
        grab: bool,
    ) {
        let Some(link) = self.link() else { return };
        let shown = parent.and_then(|parent| self.parent_of(parent)).filter(|(w, _)| w.is_mapped());
        let Some((parent_widget, parent_origin)) = shown else {
            debug!("popup without a shown parent; placing it in the widget");
            link.request(Request::PopupLocal { popup, token: None });
            return;
        };
        let content = PopupView::new(&link, self.view.get(), popup, self.keys.clone());
        content.set_bbox(bbox);
        let popover = gtk::Popover::builder()
            .has_arrow(false)
            .autohide(grab)
            .cascade_popdown(false)
            .css_classes(["insulr-client-popup"])
            .child(&content)
            .build();
        popover.set_parent(&parent_widget);
        let host = Rc::new(HostPopup {
            id: popup,
            parent: match parent {
                Some(PopupParent::Popup(id)) => Some(id),
                _ => None,
            },
            link: Rc::downgrade(&link),
            popover: popover.clone(),
            content: content.clone(),
            bbox: Cell::new(bbox),
            geo: Cell::new(geo),
            parent_origin: Cell::new(parent_origin),
            grab,
            placed: Cell::new(None),
            token: Cell::new(None),
            done: Cell::new(false),
        });
        if let Some(cursor) = self.cursor.borrow().as_ref() {
            content.set_cursor(Some(cursor));
        }
        self.list.borrow_mut().push(host.clone());
        if grab {
            link.request(Request::HostGrab(true));
        }
        self.connect(&host);
        self.layout(&host, positioner, None);
        popover.popup();
        if grab {
            content.grab_focus();
        }
    }

    /// Lay the popover out for the client's positioner. The client is
    /// configured once the host has placed it (see `placed`).
    fn layout(&self, host: &HostPopup, positioner: &Positioner, token: Option<u32>) {
        let (geo, bbox) = (host.geo.get(), host.bbox.get());
        let (position, cross, rect, (dx, dy)) = popover_layout(positioner, host.parent_origin.get(), geo, bbox);
        host.popover.set_position(position);
        match position {
            gtk::PositionType::Top | gtk::PositionType::Bottom => host.popover.set_halign(cross),
            _ => host.popover.set_valign(cross),
        }
        host.popover.set_pointing_to(Some(&rect));
        host.popover.set_offset(dx, dy);
        if token.is_some() {
            host.token.set(token);
        }
        host.content.set_bbox(bbox);
        host.popover.present();
    }

    /// The host placed or moved the popover: configure the client to match.
    fn placed(&self, host: &HostPopup) {
        let Some(link) = self.link() else { return };
        let Some(placed) = self.placement(host) else { return };
        let token = host.token.take();
        if token.is_some() || host.placed.get() != Some(placed) {
            debug!("popup placed at {placed:?}");
            host.placed.set(Some(placed));
            link.request(Request::PopupPlaced { popup: host.id, rect: placed, token });
        }
    }

    /// Where the host put the popup, as geometry relative to the client
    /// parent's window geometry.
    fn placement(&self, host: &HostPopup) -> Option<Rect> {
        let surface = host.popover.surface()?;
        let popup = surface.downcast_ref::<gdk::Popup>()?;
        let parent = host.popover.parent()?;
        let content = origin_in_surface(host.content.upcast_ref())?;
        let parent_at = origin_in_surface(&parent)?;
        let (geo, bbox) = (host.geo.get(), host.bbox.get());
        let shadow = (geo.x - bbox.x, geo.y - bbox.y);
        let origin = host.parent_origin.get();
        let x = popup.position_x() + content.0 + shadow.0 - parent_at.0 - origin.0;
        let y = popup.position_y() + content.1 + shadow.1 - parent_at.1 - origin.1;
        // the host may have made it smaller
        let w = host.content.width().min(bbox.w) - (bbox.w - geo.w);
        let h = host.content.height().min(bbox.h) - (bbox.h - geo.h);
        if w <= 0 || h <= 0 {
            return None;
        }
        Some(Rect::new(x, y, w, h))
    }

    fn connect(self: &Rc<Self>, host: &Rc<HostPopup>) {
        let (popups, popup) = (Rc::downgrade(self), Rc::downgrade(host));
        host.popover.connect_realize(move |popover| {
            let Some(surface) = popover.surface() else { return };
            let (popups, popup) = (popups.clone(), popup.clone());
            surface.connect_layout(move |_, _, _| {
                if let (Some(popups), Some(host)) = (popups.upgrade(), popup.upgrade()) {
                    popups.placed(&host);
                }
            });
        });
        let (popups, popup) = (Rc::downgrade(self), Rc::downgrade(host));
        host.popover.connect_closed(move |_| {
            // dismissed by GTK: a click outside, or the window lost focus
            let Some(host) = popup.upgrade() else { return };
            host.dismiss();
            if host.grab {
                let popups = popups.clone();
                glib::timeout_add_local_once(CLOSING, move || {
                    if let Some(popups) = popups.upgrade()
                        && popups.list.borrow().iter().any(|p| p.grab)
                    {
                        popups.release_grab();
                    }
                });
            }
        });
    }

    /// The program gives the keyboard back once none of its popups that
    /// grabbed it is open.
    fn release_grab(&self) {
        if self.list.borrow().iter().any(|p| p.grab && !p.done.get()) {
            return;
        }
        self.keys.borrow_mut().clear();
        if let Some(link) = self.link() {
            link.request(Request::HostGrab(false));
        }
    }

    /// A popup committed: follow a change of size.
    pub fn commit(&self, popup: u64, positioner: &Positioner, geo: Rect, bbox: Rect) {
        let Some(host) = self.find(popup) else { return };
        if geo != host.geo.get() || bbox != host.bbox.get() {
            host.geo.set(geo);
            host.bbox.set(bbox);
            self.layout(&host, positioner, None);
        }
        host.content.queue_draw();
    }

    pub fn reposition(&self, popup: u64, positioner: &Positioner, token: u32) {
        let Some(host) = self.find(popup) else {
            if let Some(link) = self.link() {
                link.request(Request::PopupLocal { popup, token: Some(token) });
            }
            return;
        };
        self.layout(&host, positioner, Some(token));
    }

    /// A popup was destroyed; so is its popover, and those of the popups
    /// that hung from it.
    pub fn gone(&self, popup: u64) {
        let removed: Vec<Rc<HostPopup>> = {
            let mut list = self.list.borrow_mut();
            let mut going = vec![popup];
            // A popup comes after the one it hangs from.
            for host in list.iter() {
                if host.parent.is_some_and(|parent| going.contains(&parent)) {
                    going.push(host.id);
                }
            }
            let (removed, kept) = list.drain(..).partition(|p: &Rc<HostPopup>| going.contains(&p.id));
            *list = kept;
            removed
        };
        if removed.is_empty() {
            return;
        }
        for host in removed.iter().rev() {
            host.done.set(true);
            host.popover.popdown();
            host.popover.unparent();
        }
        if removed.iter().any(|p| p.grab) {
            self.release_grab();
        }
    }

    /// Draw every popup again.
    pub fn redraw(&self) {
        for host in self.list.borrow().iter() {
            host.content.queue_draw();
        }
    }

    pub fn set_cursor(&self, cursor: Option<&gdk::Cursor>) {
        *self.cursor.borrow_mut() = cursor.cloned();
        for host in self.list.borrow().iter() {
            host.content.set_cursor(cursor);
        }
    }

    /// Popovers parented to the widget are presented from its allocation.
    pub fn present(&self) {
        // Not borrowed while they're presented, which can hide one.
        let shown: Vec<_> = self
            .list
            .borrow()
            .iter()
            .filter(|host| host.popover.is_visible())
            .map(|host| host.popover.clone())
            .collect();
        for popover in shown {
            popover.present();
        }
    }

    /// The widget went away: close every popup.
    pub fn dismiss_all(&self) {
        let list: Vec<Rc<HostPopup>> = self.list.borrow().clone();
        for host in list.iter().rev() {
            host.dismiss();
            self.gone(host.id);
        }
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct PopupView {
        pub link: RefCell<Weak<Link>>,
        pub view: Cell<ViewId>,
        /// The popup, which is also its tree.
        pub popup: Cell<u64>,
        pub bbox: Cell<Rect>,
        pub keys: RefCell<Rc<RefCell<HashSet<u32>>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PopupView {
        const NAME: &'static str = "InsulrPopupView";
        type Type = super::PopupView;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for PopupView {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for PopupView {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let bbox = self.bbox.get();
            let n = if orientation == gtk::Orientation::Horizontal { bbox.w } else { bbox.h };
            (1, n.clamp(1, widest_screen(&self.obj().display())), -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            // popovers of nested popups hang off this widget
            let mut child = self.obj().first_child();
            while let Some(c) = child {
                if let Some(popover) = c.downcast_ref::<gtk::Popover>() {
                    popover.present();
                }
                child = c.next_sibling();
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let Some(link) = self.obj().link() else { return };
            let bbox = self.bbox.get();
            link.store.borrow().draw_tree(self.popup.get(), (-bbox.x, -bbox.y), snapshot);
        }
    }
}

glib::wrapper! {
    /// Draws a client popup's surfaces and passes its input back.
    pub struct PopupView(ObjectSubclass<imp::PopupView>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PopupView {
    fn new(link: &Rc<Link>, id: ViewId, popup: u64, keys: Rc<RefCell<HashSet<u32>>>) -> PopupView {
        let view: PopupView = glib::Object::builder().property("focusable", true).build();
        *view.imp().link.borrow_mut() = Rc::downgrade(link);
        view.imp().view.set(id);
        view.imp().popup.set(popup);
        *view.imp().keys.borrow_mut() = keys;
        view.setup_input();
        view
    }

    fn set_bbox(&self, bbox: Rect) {
        if self.imp().bbox.replace(bbox) != bbox {
            self.queue_resize();
        }
    }

    fn link(&self) -> Option<Rc<Link>> {
        crate::link::live(&self.imp().link.borrow())
    }

    /// A position in this widget in the coordinates of the popup's
    /// surface, which the compositor places in its view.
    fn in_popup(&self, x: f64, y: f64) -> (f64, f64) {
        let bbox = self.imp().bbox.get();
        (bbox.x as f64 + x, bbox.y as f64 + y)
    }

    fn setup_input(&self) {
        // Which buttons an event says are held isn't answered for those
        // held as the pointer came in, which the compositor keeps (see
        // `Request::PopupEnter`). Their real release comes here, or goes
        // where the client doesn't need it: the popover closes then.
        let motion = gtk::EventControllerMotion::new();
        let weak = self.downgrade();
        let moved = move |c: &gtk::EventControllerMotion, x: f64, y: f64| {
            let Some(view) = weak.upgrade() else { return };
            let Some(link) = view.link() else { return };
            let time = c.current_event_time();
            let (id, popup) = (view.imp().view.get(), view.imp().popup.get());
            let held = c.current_event().map(|e| held_buttons(&e, None));
            let (x, y) = view.in_popup(x, y);
            link.request(Request::Motion { view: id, popup: Some(popup), x, y, time, held });
        };
        let weak = self.downgrade();
        let entered = moved.clone();
        motion.connect_enter(move |c, x, y| {
            if let Some(view) = weak.upgrade()
                && let Some(link) = view.link()
            {
                link.request(Request::PopupEnter { popup: view.imp().popup.get() });
            }
            entered(c, x, y);
        });
        motion.connect_motion(moved);
        let weak = self.downgrade();
        motion.connect_leave(move |c| {
            let Some(view) = weak.upgrade() else { return };
            let Some(link) = view.link() else { return };
            let time = c.current_event_time();
            let id = view.imp().view.get();
            link.request(Request::Leave { view: id, time, unless_pressed: true });
        });
        self.add_controller(motion);

        // Raw, so that a release whose press the view had reaches the
        // client too: a menu opened by the press, with the pointer moved
        // onto it before the release.
        let buttons = gtk::EventControllerLegacy::new();
        let weak = self.downgrade();
        buttons.connect_event(move |_, event| {
            let Some(be) = event.downcast_ref::<gdk::ButtonEvent>() else { return glib::Propagation::Proceed };
            let Some(view) = weak.upgrade() else { return glib::Propagation::Proceed };
            let at = widget_position(view.upcast_ref(), event).map(|(x, y)| view.in_popup(x, y));
            let (Some(link), Some(at)) = (view.link(), at) else { return glib::Propagation::Stop };
            let pressed = event.event_type() == gdk::EventType::ButtonPress;
            let button = gdk_button_to_evdev(be.button());
            let held = held_buttons(event, Some(button));
            let time = event.time();
            let (id, popup) = (view.imp().view.get(), view.imp().popup.get());
            link.request(Request::Button {
                view: id,
                popup: Some(popup),
                at: Some(at),
                button,
                pressed,
                time,
                held: Some(held),
            });
            glib::Propagation::Stop
        });
        self.add_controller(buttons);

        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = self.downgrade();
        scroll.connect_scroll(move |c, dx, dy| {
            let Some(link) = weak.upgrade().and_then(|v| v.link()) else { return glib::Propagation::Proceed };
            let time = c.current_event_time();
            let wheel = c.unit() == gdk::ScrollUnit::Wheel;
            link.request(Request::Axis { dx, dy, wheel, stop: false, time });
            glib::Propagation::Stop
        });
        let weak = self.downgrade();
        scroll.connect_scroll_end(move |c| {
            if let Some(link) = weak.upgrade().and_then(|v| v.link()) {
                let time = c.current_event_time();
                link.request(Request::Axis { dx: 0.0, dy: 0.0, wheel: false, stop: true, time });
            }
        });
        self.add_controller(scroll);

        // Every key goes to the client, Escape included: it closes its own
        // menus, and the popover follows.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = self.downgrade();
        let key = move |c: &gtk::EventControllerKey, keycode: u32, pressed: bool| {
            let Some(view) = weak.upgrade() else { return };
            let Some(link) = view.link() else { return };
            let held = view.imp().keys.borrow().clone();
            // the client repeats keys itself
            let fresh = if pressed { held.borrow_mut().insert(keycode) } else { held.borrow_mut().remove(&keycode) };
            if fresh {
                let time = c.current_event_time();
                let layout = c.group();
                link.request(Request::Key { keycode, pressed, layout: Some(layout), time: Some(time), mods: None });
            }
        };
        let k = key.clone();
        keys.connect_key_pressed(move |c, _, keycode, _| {
            k(c, keycode, true);
            glib::Propagation::Stop
        });
        keys.connect_key_released(move |c, _, keycode, _| key(c, keycode, false));
        self.add_controller(keys);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn positioner(anchor_rect: Rect, anchor: Edges, gravity: Edges) -> Positioner {
        Positioner { size: (100, 200), anchor_rect, anchor, gravity, offset: (0, 0) }
    }

    fn plain(size: (i32, i32)) -> Rect {
        Rect::new(0, 0, size.0, size.1)
    }

    #[test]
    fn menu_under_a_button_is_right_aligned() {
        let pos = positioner(Rect::new(100, 0, 20, 20), Edges::BottomRight, Edges::BottomLeft);
        let (position, align, rect, offset) = popover_layout(&pos, (0, 0), plain((100, 200)), plain((100, 200)));
        assert_eq!(position, gtk::PositionType::Bottom);
        assert_eq!(align, gtk::Align::End);
        assert_eq!((rect.x(), rect.y(), rect.width(), rect.height()), (100, 0, 20, 20));
        assert_eq!(offset, (0, 0));
    }

    #[test]
    fn context_menu_hangs_from_the_pointer() {
        let pos = positioner(Rect::new(50, 60, 1, 1), Edges::TopLeft, Edges::BottomRight);
        let (position, align, rect, _) = popover_layout(&pos, (10, 20), plain((100, 200)), plain((100, 200)));
        assert_eq!(position, gtk::PositionType::Bottom);
        assert_eq!(align, gtk::Align::Start);
        // its top-left corner on the point
        assert_eq!((rect.x(), rect.y() + rect.height()), (60, 80));
    }

    #[test]
    fn submenu_opens_beside_its_item() {
        let pos = positioner(Rect::new(0, 30, 200, 20), Edges::TopRight, Edges::BottomRight);
        let (position, align, rect, _) = popover_layout(&pos, (0, 0), plain((100, 200)), plain((100, 200)));
        assert_eq!(position, gtk::PositionType::Right);
        assert_eq!(align, gtk::Align::Start);
        assert_eq!((rect.x() + rect.width(), rect.y()), (200, 30));
    }

    #[test]
    fn client_shadows_are_left_out() {
        let pos = positioner(Rect::new(0, 0, 20, 20), Edges::BottomLeft, Edges::BottomRight);
        // a 10 px shadow all round
        let geo = Rect::new(10, 10, 100, 200);
        let bbox = Rect::new(0, 0, 120, 220);
        let (_, _, _, offset) = popover_layout(&pos, (0, 0), geo, bbox);
        assert_eq!(offset, (-10, -10));
    }
}
