//! A Wayland client for tests: one window of shared memory buffers, with a
//! subsurface, run on a thread of its own and told what to do in steps.

use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wayland_client::backend::WaylandError;
use wayland_client::globals::{GlobalList, GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source,
    wl_region, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface,
};
use wayland_client::{
    Connection, Dispatch, DispatchError, EventQueue, QueueHandle, delegate_noop, event_created_child,
};
use wayland_protocols::wp::idle_inhibit::zv1::client::{zwp_idle_inhibit_manager_v1, zwp_idle_inhibitor_v1};
use wayland_protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_manager_v1, zwp_primary_selection_device_v1, zwp_primary_selection_offer_v1,
};
use wayland_protocols::xdg::activation::v1::client::{xdg_activation_token_v1, xdg_activation_v1};
use wayland_protocols::xdg::dialog::v1::client::{xdg_dialog_v1, xdg_wm_dialog_v1};
use wayland_protocols::xdg::foreign::zv2::client::{
    zxdg_exported_v2, zxdg_exporter_v2, zxdg_imported_v2, zxdg_importer_v2,
};
use wayland_protocols::xdg::shell::client::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base};

use crate::{Server, reactor};

/// What the test asks the client to do next.
pub enum Do {
    /// Draw its window: a 4x4 buffer, with a 2x2 subsurface at (2, 3).
    Draw,
    /// Draw the window's own surface again, damaging (1, 1, 2, 2).
    Redraw,
    /// Wait until it's asked to close, and say the size it was last given.
    AwaitClose,
    /// Wait until its window is said to be suspended, or not.
    AwaitSuspended(bool),
    /// Ask for a frame callback and wait for it.
    AwaitFrame,
    /// Ask for a token of its own and activate its window with it.
    Activate,
    /// Say the size its window was first given: steps are taken once it
    /// has been configured.
    SayConfigured,
}

/// What the client did.
#[derive(Debug, PartialEq)]
pub enum Done {
    Drawn,
    Redrawn,
    Closed { size: (i32, i32) },
    Suspended(bool),
    Framed,
    Activated,
    Configured { size: (i32, i32) },
}

#[derive(Default)]
pub struct Client {
    configured: bool,
    closed: bool,
    size: (i32, i32),
    suspended: bool,
    framed: bool,
    token: Option<String>,
    handle: Option<String>,
    /// How many of its popups were dismissed.
    dismissed: usize,
    /// What it was last offered as the clipboard and as the primary
    /// selection.
    clipboard: Option<wl_data_offer::WlDataOffer>,
    primary: Option<zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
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

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Client {
    fn event(
        _: &mut Self,
        base: &xdg_wm_base::XdgWmBase,
        event: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, ()> for Client {
    fn event(
        client: &mut Self,
        surface: &xdg_surface::XdgSurface,
        event: xdg_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            surface.ack_configure(serial);
            client.configured = true;
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, ()> for Client {
    fn event(
        client: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        event: xdg_toplevel::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            xdg_toplevel::Event::Configure { width, height, states } => {
                client.size = (width, height);
                let suspended = xdg_toplevel::State::Suspended as u32;
                client.suspended = states.as_chunks::<4>().0.iter().any(|s| u32::from_ne_bytes(*s) == suspended);
            }
            xdg_toplevel::Event::Close => client.closed = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for Client {
    fn event(
        client: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            client.framed = true;
        }
    }
}

impl Dispatch<xdg_activation_token_v1::XdgActivationTokenV1, ()> for Client {
    fn event(
        client: &mut Self,
        _: &xdg_activation_token_v1::XdgActivationTokenV1,
        event: xdg_activation_token_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_activation_token_v1::Event::Done { token } = event {
            client.token = Some(token);
        }
    }
}

impl Dispatch<xdg_popup::XdgPopup, ()> for Client {
    fn event(
        client: &mut Self,
        _: &xdg_popup::XdgPopup,
        event: xdg_popup::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_popup::Event::PopupDone = event {
            client.dismissed += 1;
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for Client {
    fn event(
        client: &mut Self,
        _: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_device::Event::Selection { id } = event {
            client.clipboard = id;
        }
    }

    event_created_child!(Client, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
    ]);
}

impl Dispatch<zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1, ()> for Client {
    fn event(
        client: &mut Self,
        _: &zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
        event: zwp_primary_selection_device_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_primary_selection_device_v1::Event::Selection { id } = event {
            client.primary = id;
        }
    }

    event_created_child!(Client, zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1, [
        zwp_primary_selection_device_v1::EVT_DATA_OFFER_OPCODE =>
            (zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1, ()),
    ]);
}

impl Dispatch<zxdg_exported_v2::ZxdgExportedV2, ()> for Client {
    fn event(
        client: &mut Self,
        _: &zxdg_exported_v2::ZxdgExportedV2,
        event: zxdg_exported_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_exported_v2::Event::Handle { handle } = event {
            client.handle = Some(handle);
        }
    }
}

delegate_noop!(Client: ignore wl_compositor::WlCompositor);
delegate_noop!(Client: ignore wl_surface::WlSurface);
delegate_noop!(Client: ignore wl_region::WlRegion);
delegate_noop!(Client: ignore wl_data_device_manager::WlDataDeviceManager);
delegate_noop!(Client: ignore wl_data_source::WlDataSource);
delegate_noop!(Client: ignore wl_data_offer::WlDataOffer);
delegate_noop!(Client: ignore zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1);
delegate_noop!(Client: ignore zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1);
delegate_noop!(Client: ignore zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1);
delegate_noop!(Client: ignore zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1);
delegate_noop!(Client: ignore wl_seat::WlSeat);
delegate_noop!(Client: ignore xdg_wm_dialog_v1::XdgWmDialogV1);
delegate_noop!(Client: ignore xdg_dialog_v1::XdgDialogV1);
delegate_noop!(Client: ignore wl_shm::WlShm);
delegate_noop!(Client: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Client: ignore wl_buffer::WlBuffer);
delegate_noop!(Client: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(Client: ignore wl_subsurface::WlSubsurface);
delegate_noop!(Client: ignore xdg_positioner::XdgPositioner);
delegate_noop!(Client: ignore zxdg_exporter_v2::ZxdgExporterV2);
delegate_noop!(Client: ignore zxdg_importer_v2::ZxdgImporterV2);
delegate_noop!(Client: ignore zxdg_imported_v2::ZxdgImportedV2);
delegate_noop!(Client: ignore xdg_activation_v1::XdgActivationV1);

/// An ARGB8888 buffer of one color (B, G, R, A bytes).
fn buffer(
    shm: &wl_shm::WlShm,
    qh: &QueueHandle<Client>,
    (w, h): (i32, i32),
    bgra: [u8; 4],
) -> (wl_buffer::WlBuffer, OwnedFd) {
    let fd = rustix::fs::memfd_create("test-buffer", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
    let pixels: Vec<u8> = bgra.iter().copied().cycle().take((w * h * 4) as usize).collect();
    assert_eq!(rustix::io::write(&fd, &pixels).unwrap(), pixels.len());
    let pool = shm.create_pool(fd.as_fd(), w * h * 4, qh, ());
    let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, qh, ());
    pool.destroy();
    (buffer, fd)
}

/// Runs the client on `stream` on a thread of its own, doing what `steps`
/// asks and saying so on the returned receiver.
pub fn run(stream: UnixStream, steps: mpsc::Receiver<Do>) -> mpsc::Receiver<Done> {
    run_with(stream, steps, None)
}

/// The same, its window activated with `token`, when there's one, once it
/// has been committed.
pub fn run_with(stream: UnixStream, steps: mpsc::Receiver<Do>, token: Option<String>) -> mpsc::Receiver<Done> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, mut queue) = registry_queue_init::<Client>(&connection).unwrap();
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 1..=6, ()).unwrap();
        let subcompositor: wl_subcompositor::WlSubcompositor = globals.bind(&qh, 1..=1, ()).unwrap();
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).unwrap();
        let base: xdg_wm_base::XdgWmBase = globals.bind(&qh, 1..=6, ()).unwrap();
        let mut client = Client::default();
        let surface = compositor.create_surface(&qh, ());
        let xdg = base.get_xdg_surface(&surface, &qh, ());
        let toplevel = xdg.get_toplevel(&qh, ());
        toplevel.set_app_id("test.client".into());
        surface.commit();
        if let Some(token) = token {
            let activation: xdg_activation_v1::XdgActivationV1 = globals.bind(&qh, 1..=1, ()).unwrap();
            activation.activate(token, &surface);
        }
        while !client.configured {
            queue.blocking_dispatch(&mut client).unwrap();
        }
        let first = client.size;
        // What the window shows lives as long as the client.
        let (mut buffers, mut files, mut subsurfaces) = (Vec::new(), Vec::new(), Vec::new());
        for step in steps {
            match step {
                Do::Draw => {
                    let sub = compositor.create_surface(&qh, ());
                    let subsurface = subcompositor.get_subsurface(&sub, &surface, &qh, ());
                    subsurface.set_position(2, 3);
                    let (green, fd) = buffer(&shm, &qh, (2, 2), [0, 255, 0, 255]);
                    sub.attach(Some(&green), 0, 0);
                    sub.damage_buffer(0, 0, 2, 2);
                    sub.commit();
                    let (red, fd2) = buffer(&shm, &qh, (4, 4), [0, 0, 255, 255]);
                    surface.attach(Some(&red), 0, 0);
                    surface.damage_buffer(0, 0, 4, 4);
                    surface.commit();
                    queue.roundtrip(&mut client).unwrap();
                    buffers.extend([green, red]);
                    files.extend([fd, fd2]);
                    subsurfaces.push((sub, subsurface));
                    tx.send(Done::Drawn).unwrap();
                }
                Do::Redraw => {
                    let (blue, fd) = buffer(&shm, &qh, (4, 4), [255, 0, 0, 255]);
                    surface.attach(Some(&blue), 0, 0);
                    surface.damage_buffer(1, 1, 2, 2);
                    surface.commit();
                    queue.roundtrip(&mut client).unwrap();
                    buffers.push(blue);
                    files.push(fd);
                    tx.send(Done::Redrawn).unwrap();
                }
                Do::AwaitClose => {
                    while !client.closed {
                        queue.blocking_dispatch(&mut client).unwrap();
                    }
                    tx.send(Done::Closed { size: client.size }).unwrap();
                }
                Do::AwaitSuspended(wanted) => {
                    while client.suspended != wanted {
                        queue.blocking_dispatch(&mut client).unwrap();
                    }
                    tx.send(Done::Suspended(wanted)).unwrap();
                }
                Do::AwaitFrame => {
                    client.framed = false;
                    surface.frame(&qh, ());
                    surface.commit();
                    while !client.framed {
                        queue.blocking_dispatch(&mut client).unwrap();
                    }
                    tx.send(Done::Framed).unwrap();
                }
                Do::Activate => {
                    let activation: xdg_activation_v1::XdgActivationV1 = globals.bind(&qh, 1..=1, ()).unwrap();
                    let token = activation.get_activation_token(&qh, ());
                    token.set_surface(&surface);
                    token.commit();
                    while client.token.is_none() {
                        queue.blocking_dispatch(&mut client).unwrap();
                    }
                    activation.activate(client.token.take().unwrap(), &surface);
                    queue.roundtrip(&mut client).unwrap();
                    tx.send(Done::Activated).unwrap();
                }
                Do::SayConfigured => tx.send(Done::Configured { size: first }).unwrap(),
            }
        }
        drop(toplevel);
    });
    rx
}

/// A client that asks for what no honest one does, and what it asks with.
pub struct Rogue {
    pub globals: GlobalList,
    pub compositor: wl_compositor::WlCompositor,
    pub subcompositor: wl_subcompositor::WlSubcompositor,
    pub shm: wl_shm::WlShm,
    pub base: xdg_wm_base::XdgWmBase,
    pub data: wl_data_device_manager::WlDataDeviceManager,
    pub seat: wl_seat::WlSeat,
    pub qh: QueueHandle<Client>,
    queue: EventQueue<Client>,
    client: Client,
}

impl Rogue {
    /// Waits until all it asked was answered. False once it's disconnected.
    pub fn roundtrip(&mut self) -> bool {
        self.queue.roundtrip(&mut self.client).is_ok()
    }

    /// Asks for the same `count` times, waiting now and then for the
    /// answers: what the socket has no room for ends the connection.
    pub fn times(&mut self, count: usize, mut ask: impl FnMut(&Rogue)) {
        for done in 1..=count {
            ask(self);
            if done % 100 == 0 {
                self.roundtrip();
            }
        }
    }

    /// The handle another client would give a dialog of its own to have
    /// `window` for a parent, once the server has it.
    pub fn exported(&mut self, window: &wl_surface::WlSurface) -> String {
        let exporter: zxdg_exporter_v2::ZxdgExporterV2 = self.globals.bind(&self.qh, 1..=1, ()).unwrap();
        exporter.export_toplevel(window, &self.qh, ());
        while self.client.handle.is_none() {
            self.queue.blocking_dispatch(&mut self.client).unwrap();
        }
        self.client.handle.take().unwrap()
    }

    /// Gives a window the parent a handle stands for.
    pub fn set_parent_of(&self, handle: String, window: &wl_surface::WlSurface) {
        let importer: zxdg_importer_v2::ZxdgImporterV2 = self.globals.bind(&self.qh, 1..=1, ()).unwrap();
        importer.import_toplevel(handle, &self.qh, ()).set_parent_of(window);
    }

    /// Says that a window is a dialog.
    pub fn dialog(&self, window: &xdg_toplevel::XdgToplevel) -> xdg_dialog_v1::XdgDialogV1 {
        let manager: xdg_wm_dialog_v1::XdgWmDialogV1 = self.globals.bind(&self.qh, 1..=1, ()).unwrap();
        manager.get_xdg_dialog(window, &self.qh, ())
    }

    pub fn surface(&self) -> wl_surface::WlSurface {
        self.compositor.create_surface(&self.qh, ())
    }

    pub fn xdg(&self) -> xdg_surface::XdgSurface {
        self.base.get_xdg_surface(&self.surface(), &self.qh, ())
    }

    pub fn popup(&self, xdg: &xdg_surface::XdgSurface, parent: &xdg_surface::XdgSurface) -> xdg_popup::XdgPopup {
        let positioner = self.base.create_positioner(&self.qh, ());
        positioner.set_size(10, 10);
        positioner.set_anchor_rect(0, 0, 1, 1);
        xdg.get_popup(Some(parent), &positioner, &self.qh, ())
    }

    /// A window, once it has been configured.
    pub fn window(&mut self) -> (wl_surface::WlSurface, xdg_surface::XdgSurface, xdg_toplevel::XdgToplevel) {
        let surface = self.surface();
        let xdg = self.base.get_xdg_surface(&surface, &self.qh, ());
        let toplevel = xdg.get_toplevel(&self.qh, ());
        surface.commit();
        self.client.configured = false;
        while !self.client.configured && self.queue.blocking_dispatch(&mut self.client).is_ok() {}
        (surface, xdg, toplevel)
    }

    /// A window that has been drawn.
    pub fn drawn(&mut self) -> (wl_surface::WlSurface, xdg_surface::XdgSurface, xdg_toplevel::XdgToplevel) {
        let window = self.window();
        self.draw(&window.0);
        window
    }

    /// Draws a 4x4 picture in a window.
    pub fn draw(&mut self, window: &wl_surface::WlSurface) {
        window.attach(Some(&self.buffer(&self.pool(64), (4, 4), 16)), 0, 0);
        window.commit();
        self.roundtrip();
    }

    /// Opens a menu of `window` that asks for the keyboard, and says how
    /// many of its popups were dismissed so far.
    pub fn menu(&mut self, window: &xdg_surface::XdgSurface) -> usize {
        self.open_menu(window);
        self.dismissed()
    }

    pub fn open_menu(&mut self, window: &xdg_surface::XdgSurface) -> Menu {
        self.open_menu_by(window, 0)
    }

    /// Opens a menu below `menu`, by the event that opened that one.
    pub fn open_submenu(&mut self, menu: &Menu) -> Menu {
        self.open_menu_by(&menu.xdg, 0)
    }

    fn open_menu_by(&mut self, window: &xdg_surface::XdgSurface, serial: u32) -> Menu {
        let surface = self.surface();
        let xdg = self.base.get_xdg_surface(&surface, &self.qh, ());
        let popup = self.popup(&xdg, window);
        popup.grab(&self.seat, serial);
        surface.commit();
        self.roundtrip();
        Menu { popup, xdg, surface }
    }

    pub fn dismissed(&mut self) -> usize {
        self.roundtrip();
        self.client.dismissed
    }

    /// Offers text as the clipboard.
    pub fn copy(&mut self) {
        let source = self.data.create_data_source(&self.qh, ());
        source.offer("text/plain".into());
        self.data.get_data_device(&self.seat, &self.qh, ()).set_selection(Some(&source), 0);
        self.roundtrip();
    }

    /// Hears of the selections from now on.
    pub fn hear_of_selections(&mut self) {
        self.data.get_data_device(&self.seat, &self.qh, ());
        let manager: zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1 =
            self.globals.bind(&self.qh, 1..=1, ()).unwrap();
        manager.get_device(&self.seat, &self.qh, ());
        self.roundtrip();
    }

    /// Reads both by the offers it had last, once it had some. What comes
    /// isn't waited for.
    pub fn paste(&mut self) {
        while self.client.clipboard.is_none() || self.client.primary.is_none() {
            self.queue.blocking_dispatch(&mut self.client).unwrap();
        }
        let (_, into) = std::io::pipe().unwrap();
        self.client.clipboard.as_ref().unwrap().receive("text/plain".into(), into.as_fd());
        self.client.primary.as_ref().unwrap().receive("text/plain".into(), into.as_fd());
        self.roundtrip();
    }

    /// Keeps the desktop awake for as long as `window` is there.
    pub fn stay_awake(&mut self, window: &wl_surface::WlSurface) {
        let manager: zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1 =
            self.globals.bind(&self.qh, 1..=1, ()).unwrap();
        manager.create_inhibitor(window, &self.qh, ());
        self.roundtrip();
    }

    /// A pool of `size` bytes, none of them written.
    pub fn pool(&self, size: i32) -> wl_shm_pool::WlShmPool {
        let fd = rustix::fs::memfd_create("test-pool", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        rustix::fs::ftruncate(&fd, size as u64).unwrap();
        self.shm.create_pool(fd.as_fd(), size, &self.qh, ())
    }

    pub fn buffer(&self, pool: &wl_shm_pool::WlShmPool, (w, h): (i32, i32), stride: i32) -> wl_buffer::WlBuffer {
        pool.create_buffer(0, w, h, stride, wl_shm::Format::Argb8888, &self.qh, ())
    }
}

/// A menu a rogue opened.
pub struct Menu {
    popup: xdg_popup::XdgPopup,
    xdg: xdg_surface::XdgSurface,
    surface: wl_surface::WlSurface,
}

impl Menu {
    pub fn close(self) {
        self.popup.destroy();
        self.xdg.destroy();
        self.surface.destroy();
    }
}

/// How a rogue's connection ended.
#[derive(Debug, PartialEq)]
pub enum Ended {
    Not,
    Error { interface: String, code: u32 },
    HungUp,
}

/// Connects a rogue, has it do `act` on a thread of its own, and says how
/// the server took it.
pub fn rogue(server: &Rc<Server>, act: impl FnOnce(&mut Rogue) + Send + 'static) -> Ended {
    let (ours, theirs) = UnixStream::pair().unwrap();
    server.insert_client(theirs, None);
    ended(start(ours, act))
}

/// Has a rogue do `act` over `stream` on a thread of its own.
pub fn start(stream: UnixStream, act: impl FnOnce(&mut Rogue) + Send + 'static) -> JoinHandle<Ended> {
    std::thread::spawn(move || {
        let connection = Connection::from_socket(stream).unwrap();
        let (globals, queue) = registry_queue_init::<Client>(&connection).unwrap();
        let qh = queue.handle();
        let mut rogue = Rogue {
            compositor: globals.bind(&qh, 1..=6, ()).unwrap(),
            subcompositor: globals.bind(&qh, 1..=1, ()).unwrap(),
            shm: globals.bind(&qh, 1..=1, ()).unwrap(),
            base: globals.bind(&qh, 1..=6, ()).unwrap(),
            data: globals.bind(&qh, 1..=3, ()).unwrap(),
            seat: globals.bind(&qh, 1..=5, ()).unwrap(),
            globals,
            client: Client::default(),
            qh,
            queue,
        };
        act(&mut rogue);
        let error = rogue.queue.roundtrip(&mut rogue.client).err();
        match (error, connection.protocol_error()) {
            (None, _) => Ended::Not,
            (Some(_), Some(e)) => Ended::Error { interface: e.object_interface, code: e.code },
            // libwayland, which this is over in a build with GTK, has an
            // errno of its own for the display's `no_memory`.
            (Some(DispatchError::Backend(WaylandError::Io(e))), None)
                if e.raw_os_error() == Some(rustix::io::Errno::NOMEM.raw_os_error()) =>
            {
                Ended::Error { interface: "wl_display".into(), code: 2 }
            }
            (Some(_), None) => Ended::HungUp,
        }
    })
}

/// Turns the thread's reactor until a rogue is done, and says how it went.
pub fn ended(rogue: JoinHandle<Ended>) -> Ended {
    let until = Instant::now() + Duration::from_secs(60);
    while !rogue.is_finished() {
        assert!(Instant::now() < until, "the rogue isn't done");
        reactor::current().turn(Some(Duration::from_millis(5)));
    }
    rogue.join().unwrap()
}

/// Turns the thread's reactor until the client says it did something,
/// calling `turned` after each turn, as a view's frame clock would tick.
pub fn wait<T>(done: &mpsc::Receiver<T>, turned: &dyn Fn()) -> T {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(step) = done.try_recv() {
            return step;
        }
        assert!(Instant::now() < until, "the test client didn't answer");
        reactor::current().turn(Some(Duration::from_millis(5)));
        turned();
    }
}

/// Whether `done` is so within a while.
pub fn soon(done: impl Fn() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(10);
    while !done() && Instant::now() < until {
        reactor::current().turn(Some(Duration::from_millis(5)));
    }
    done()
}

/// A program with a helper that doesn't end when it's asked to, and says
/// its process id in the file `said`.
pub fn with_stubborn_helper(said: &std::path::Path) -> crate::proto::Launch {
    let script = format!(
        "(trap '' TERM; echo $BASHPID > {0}.new; mv {0}.new {0}; exec sleep 30) & exec sleep 30",
        said.display()
    );
    let argv = ["bash", "-c", &script].map(Into::into).to_vec();
    crate::proto::Launch { argv, by_name: true, ..Default::default() }
}
