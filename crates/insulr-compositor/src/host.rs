//! Insulr's own objects on the desktop compositor's connection, the one
//! GDK has open, for what GTK has no API for: the clock it gives
//! presentation times in (`wp_presentation`), locking or confining the
//! pointer and its relative motion (`zwp_pointer_constraints_v1`,
//! `zwp_relative_pointer_manager_v1`), which clients' requests for those
//! are handed on to, and whether the desktop blurs what shows through a
//! window (`ext_background_effect_manager_v1`), which GTK asks of it for a
//! window whose CSS has a `backdrop-filter`. Only on a Wayland desktop.
//!
//! The objects have an event queue of their own. GDK reads the connection,
//! which puts their events in that queue, and a watch on the connection's
//! fd at GDK's priority dispatches it after GDK has read.

use std::cell::{Cell, RefCell};
use std::os::fd::AsRawFd;
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, glib};
use insulr_keeper::proto::{self, Rect, ViewId};
use rustix::time::{ClockId, clock_gettime};
use tracing::{debug, info, warn};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_compositor, wl_pointer, wl_region, wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1;
use wayland_protocols::wp::pointer_constraints::zv1::client::{
    zwp_confined_pointer_v1, zwp_locked_pointer_v1, zwp_pointer_constraints_v1,
};
use wayland_protocols::wp::presentation_time::client::wp_presentation;
use wayland_protocols::wp::relative_pointer::zv1::client::{zwp_relative_pointer_manager_v1, zwp_relative_pointer_v1};

use crate::link::{Link, live};

/// What the host's events ask of the compositors, done once the queue has
/// been dispatched and nothing is borrowed.
enum Action {
    Relative {
        delta: (f64, f64),
        unaccel: (f64, f64),
        utime: u64,
    },
    /// The lock or confinement we hold took effect, or stopped.
    Held(bool),
}

#[derive(Default)]
struct Events {
    clock: Option<u32>,
    actions: Vec<Action>,
    /// What the desktop can do behind a surface, as it says.
    effects: Option<ext_background_effect_manager_v1::Capability>,
}

/// A view's client asks for the pointer to be locked or confined, with
/// the region it may be in, in the host window's surface coordinates.
pub struct Request {
    pub link: Weak<Link>,
    pub view: ViewId,
    /// The client's surface, by the number its compositor knows it by.
    pub surface: u64,
    pub lock: bool,
    pub region: Vec<(bool, Rect)>,
    pub hint: Option<(f64, f64)>,
    pub window: gdk::Surface,
}

enum Constraint {
    Lock(zwp_locked_pointer_v1::ZwpLockedPointerV1),
    Confine(zwp_confined_pointer_v1::ZwpConfinedPointerV1),
}

impl Constraint {
    fn destroy(&self) {
        match self {
            Constraint::Lock(lock) => lock.destroy(),
            Constraint::Confine(confine) => confine.destroy(),
        }
    }
}

/// The lock or confinement asked of the host for a client.
struct Held {
    link: Weak<Link>,
    view: ViewId,
    surface: u64,
    lock: bool,
    window: gdk::Surface,
    region: Vec<(bool, Rect)>,
    hint: Option<(f64, f64)>,
    constraint: Constraint,
    active: bool,
}

pub struct Host {
    connection: Connection,
    queue: RefCell<EventQueue<Events>>,
    events: RefCell<Events>,
    compositor: Option<wl_compositor::WlCompositor>,
    constraints: Option<zwp_pointer_constraints_v1::ZwpPointerConstraintsV1>,
    relative: Option<zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1>,
    relative_pointer: RefCell<Option<zwp_relative_pointer_v1::ZwpRelativePointerV1>>,
    held: RefCell<Option<Held>>,
    /// The view the pointer is in, which gets its relative motion.
    under: RefCell<Option<(Weak<Link>, ViewId)>>,
    watch: Cell<Option<glib::SourceId>>,
    effects: Option<ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1>,
}

thread_local! {
    static HOST: RefCell<Option<Rc<Host>>> = const { RefCell::new(None) };
}

/// The host's objects, on a Wayland desktop that has them, once a
/// compositor has made them (see `connect_host`).
pub fn host() -> Option<Rc<Host>> {
    HOST.with(|host| host.borrow().clone())
}

/// The host's objects, made now if they haven't been, as a compositor
/// starts: the next compositor tries again when it fails.
pub fn connect_host() -> Option<Rc<Host>> {
    if let Some(host) = host() {
        return Some(host);
    }
    let host = connect()?;
    HOST.with(|slot| *slot.borrow_mut() = Some(host.clone()));
    Some(host)
}

fn connect() -> Option<Rc<Host>> {
    let display = gdk::Display::default()?.downcast::<gdk_wayland::WaylandDisplay>().ok()?;
    let Some(backend) = display.wl_display().and_then(|d| d.backend().upgrade()) else {
        warn!("GDK's Wayland connection can't be shared");
        return None;
    };
    let connection = Connection::from_backend(backend);
    let (globals, mut queue) = match registry_queue_init::<Events>(&connection) {
        Ok(registry) => registry,
        Err(e) => {
            warn!("the desktop's globals can't be listed: {e}");
            return None;
        }
    };
    let qh = queue.handle();
    let mut events = Events::default();
    let presentation = globals.bind::<wp_presentation::WpPresentation, _, _>(&qh, 1..=1, ()).ok();
    let compositor = globals.bind::<wl_compositor::WlCompositor, _, _>(&qh, 1..=4, ()).ok();
    let constraints = globals.bind(&qh, 1..=1, ()).ok();
    let relative = globals.bind(&qh, 1..=1, ()).ok();
    let effects =
        globals.bind::<ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1, _, _>(&qh, 1..=1, ()).ok();
    if presentation.is_some() || effects.is_some() {
        let _ = queue.roundtrip(&mut events);
    }
    if let Some(presentation) = presentation {
        presentation.destroy();
    }
    info!(
        "the desktop gives presentation times in clock {:?}, pointer constraints {}, relative pointer {}, \
         background effects {:?}",
        events.clock,
        constraints.is_some(),
        relative.is_some(),
        events.effects
    );
    let host = Rc::new(Host {
        connection,
        queue: RefCell::new(queue),
        events: RefCell::new(events),
        compositor,
        constraints,
        relative,
        relative_pointer: RefCell::new(None),
        held: RefCell::new(None),
        under: RefCell::new(None),
        watch: Cell::new(None),
        effects,
    });
    let weak = Rc::downgrade(&host);
    let fd = host.connection.backend().poll_fd().as_raw_fd();
    let watch = glib_unix::unix_fd_add_local(fd, glib::IOCondition::IN, move |_, _| match weak.upgrade() {
        Some(host) => {
            host.dispatch();
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });
    host.watch.set(Some(watch));
    Some(host)
}

impl Host {
    /// How far ahead of `CLOCK_MONOTONIC` the clock is that the desktop
    /// gives presentation times in, which GDK passes on as they are, in
    /// microseconds. Weston's is `CLOCK_MONOTONIC_RAW`.
    pub fn clock_offset(&self) -> i64 {
        let clock = self.events.borrow().clock.and_then(|clock| ClockId::try_from(clock as i32).ok());
        let Some(clock) = clock.filter(|clock| *clock != ClockId::Monotonic) else { return 0 };
        let now = |clock| {
            let now = clock_gettime(clock);
            now.tv_sec * 1_000_000 + now.tv_nsec / 1000
        };
        now(clock) - now(ClockId::Monotonic)
    }

    /// Whether clients can be offered locking and confining the pointer.
    pub fn constrains(&self) -> bool {
        self.constraints.is_some() && self.compositor.is_some()
    }

    /// Whether clients can be offered the pointer's relative motion.
    pub fn relative(&self) -> bool {
        self.relative.is_some()
    }

    /// GDK's pointer, once the desktop's seat has one.
    fn pointer(&self) -> Option<wl_pointer::WlPointer> {
        gdk::Display::default()?.default_seat()?.pointer()?.downcast::<gdk_wayland::WaylandDevice>().ok()?.wl_pointer()
    }

    fn handle(&self) -> QueueHandle<Events> {
        self.queue.borrow().handle()
    }

    /// The pointer is in `view` of the compositor behind `link`, which gets
    /// its relative motion from now on.
    pub fn pointer_in(&self, link: &Rc<Link>, view: ViewId) {
        *self.under.borrow_mut() = Some((Rc::downgrade(link), view));
        if self.relative_pointer.borrow().is_none()
            && let (Some(manager), Some(pointer)) = (&self.relative, self.pointer())
        {
            let relative = manager.get_relative_pointer(&pointer, &self.handle(), ());
            *self.relative_pointer.borrow_mut() = Some(relative);
            let _ = self.connection.flush();
        }
    }

    /// The pointer left `view`.
    pub fn pointer_out(&self, view: ViewId) {
        let mut under = self.under.borrow_mut();
        if under.as_ref().is_some_and(|(_, v)| *v == view) {
            *under = None;
        }
    }

    /// Asks the host to lock or confine the pointer for a client, in place
    /// of what it was asked before; with `None`, or with a request for
    /// another view, the view `view` no longer wants one.
    pub fn constrain(&self, view: ViewId, request: Option<Request>) {
        let same = |held: &Held, r: &Request| {
            held.view == r.view
                && held.surface == r.surface
                && held.lock == r.lock
                && held.window == r.window
                && held.link.ptr_eq(&r.link)
        };
        let keep = matches!((&*self.held.borrow(), &request), (Some(held), Some(r)) if same(held, r));
        match request {
            Some(request) if keep => {
                let mut held = self.held.borrow_mut();
                let Some(current) = held.as_mut() else { return };
                if current.region != request.region {
                    current.region = request.region;
                    let region = self.region(&current.region);
                    match &current.constraint {
                        Constraint::Lock(lock) => lock.set_region(region.as_ref()),
                        Constraint::Confine(confine) => confine.set_region(region.as_ref()),
                    }
                    if let Some(region) = region {
                        region.destroy();
                    }
                }
                if current.hint != request.hint
                    && let (Constraint::Lock(lock), Some(hint)) = (&current.constraint, request.hint)
                {
                    lock.set_cursor_position_hint(hint.0, hint.1);
                }
                current.hint = request.hint;
            }
            request => {
                let asked = request.is_some();
                let old = self.held.borrow_mut().take_if(|held| asked || held.view == view);
                if let Some(old) = old {
                    debug!("the pointer is no longer held for view {}", old.view);
                    old.constraint.destroy();
                    if old.active {
                        Self::tell(&old, false);
                    }
                }
                if let Some(new) = request.and_then(|request| self.hold(request)) {
                    *self.held.borrow_mut() = Some(new);
                }
            }
        }
        let _ = self.connection.flush();
    }

    fn hold(&self, request: Request) -> Option<Held> {
        let constraints = self.constraints.as_ref()?;
        let pointer = &self.pointer()?;
        let surface = wayland_surface(&request.window)?;
        let region = self.region(&request.region);
        let qh = self.handle();
        let lifetime = zwp_pointer_constraints_v1::Lifetime::Persistent;
        let constraint = match request.lock {
            true => {
                let lock = constraints.lock_pointer(&surface, pointer, region.as_ref(), lifetime, &qh, ());
                if let Some(hint) = request.hint {
                    lock.set_cursor_position_hint(hint.0, hint.1);
                }
                Constraint::Lock(lock)
            }
            false => {
                Constraint::Confine(constraints.confine_pointer(&surface, pointer, region.as_ref(), lifetime, &qh, ()))
            }
        };
        if let Some(region) = region {
            region.destroy();
        }
        debug!("the pointer is {} for view {}", if request.lock { "locked" } else { "confined" }, request.view);
        Some(Held {
            link: request.link,
            view: request.view,
            surface: request.surface,
            lock: request.lock,
            window: request.window,
            region: request.region,
            hint: request.hint,
            constraint,
            active: false,
        })
    }

    fn region(&self, rects: &[(bool, Rect)]) -> Option<wl_region::WlRegion> {
        if rects.is_empty() {
            return None;
        }
        let region = self.compositor.as_ref()?.create_region(&self.handle(), ());
        for (add, r) in rects {
            match add {
                true => region.add(r.x, r.y, r.w, r.h),
                false => region.subtract(r.x, r.y, r.w, r.h),
            }
        }
        Some(region)
    }

    /// Tells the client whose lock or confinement it is that it took
    /// effect, or stopped.
    fn tell(held: &Held, active: bool) {
        if let Some(link) = live(&held.link) {
            link.request(proto::Request::PointerHeld { surface: held.surface, active });
        }
    }

    fn dispatch(&self) {
        let actions = {
            let mut events = self.events.borrow_mut();
            let _ = self.queue.borrow_mut().dispatch_pending(&mut events);
            std::mem::take(&mut events.actions)
        };
        for action in actions {
            match action {
                Action::Held(active) => {
                    let mut held = self.held.borrow_mut();
                    let Some(current) = held.as_mut().filter(|h| h.active != active) else { continue };
                    current.active = active;
                    debug!("the pointer {} for view {}", if active { "is held" } else { "is let go" }, current.view);
                    // Not borrowed while the client hears of it: that can
                    // ask for another.
                    let (link, surface) = (current.link.clone(), current.surface);
                    drop(held);
                    if let Some(link) = live(&link) {
                        link.request(proto::Request::PointerHeld { surface, active });
                    }
                }
                Action::Relative { delta, unaccel, utime } => {
                    let target = match &*self.held.borrow() {
                        Some(held) if held.active => Some((held.link.clone(), held.view)),
                        _ => self.under.borrow().clone(),
                    };
                    if let Some((link, view)) = target
                        && let Some(link) = live(&link)
                    {
                        link.request(proto::Request::RelativeMotion { view, delta, unaccel, utime });
                    }
                }
            }
        }
    }
}

impl Host {
    /// Whether the desktop blurs what shows through a surface where asked.
    pub fn blurs(&self) -> bool {
        self.effects.is_some()
            && self
                .events
                .borrow()
                .effects
                .is_some_and(|c| c.contains(ext_background_effect_manager_v1::Capability::Blur))
    }
}

/// Whether the desktop blurs what shows through Insulr's windows where
/// they ask it to.
pub fn blurs() -> bool {
    connect_host().is_some_and(|host| host.blurs())
}

impl Drop for Host {
    fn drop(&mut self) {
        if let Some(watch) = self.watch.take() {
            watch.remove();
        }
    }
}

/// The host's `wl_surface` for a GDK surface.
fn wayland_surface(surface: &gdk::Surface) -> Option<wl_surface::WlSurface> {
    use gdk_wayland::prelude::WaylandSurfaceExtManual;
    surface.downcast_ref::<gdk_wayland::WaylandSurface>()?.wl_surface()
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Events {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wp_presentation::WpPresentation, ()> for Events {
    fn event(
        events: &mut Self,
        _: &wp_presentation::WpPresentation,
        event: wp_presentation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            events.clock = Some(clk_id);
        }
    }
}

impl Dispatch<zwp_locked_pointer_v1::ZwpLockedPointerV1, ()> for Events {
    fn event(
        events: &mut Self,
        _: &zwp_locked_pointer_v1::ZwpLockedPointerV1,
        event: zwp_locked_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_locked_pointer_v1::Event::Locked => events.actions.push(Action::Held(true)),
            zwp_locked_pointer_v1::Event::Unlocked => events.actions.push(Action::Held(false)),
            _ => {}
        }
    }
}

impl Dispatch<zwp_confined_pointer_v1::ZwpConfinedPointerV1, ()> for Events {
    fn event(
        events: &mut Self,
        _: &zwp_confined_pointer_v1::ZwpConfinedPointerV1,
        event: zwp_confined_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwp_confined_pointer_v1::Event::Confined => events.actions.push(Action::Held(true)),
            zwp_confined_pointer_v1::Event::Unconfined => events.actions.push(Action::Held(false)),
            _ => {}
        }
    }
}

impl Dispatch<zwp_relative_pointer_v1::ZwpRelativePointerV1, ()> for Events {
    fn event(
        events: &mut Self,
        _: &zwp_relative_pointer_v1::ZwpRelativePointerV1,
        event: zwp_relative_pointer_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_relative_pointer_v1::Event::RelativeMotion { utime_hi, utime_lo, dx, dy, dx_unaccel, dy_unaccel } =
            event
        {
            let utime = ((utime_hi as u64) << 32) | utime_lo as u64;
            events.actions.push(Action::Relative { delta: (dx, dy), unaccel: (dx_unaccel, dy_unaccel), utime });
        }
    }
}

delegate_noop!(Events: ignore wl_compositor::WlCompositor);

impl Dispatch<ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1, ()> for Events {
    fn event(
        events: &mut Self,
        _: &ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
        event: ext_background_effect_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_background_effect_manager_v1::Event::Capabilities { flags } = event {
            events.effects = flags.into_result().ok();
        }
    }
}
delegate_noop!(Events: ignore wl_region::WlRegion);
delegate_noop!(Events: ignore zwp_pointer_constraints_v1::ZwpPointerConstraintsV1);
delegate_noop!(Events: ignore zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1);
