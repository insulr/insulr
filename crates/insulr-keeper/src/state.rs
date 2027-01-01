//! The compositor state: smithay's protocol state, the windows and the input
//! forwarding. Everything runs on one thread. Handlers never call what
//! shows the compositor; they queue [`Event`]s for it, which the server
//! hands over once the state is no longer borrowed, and it asks in turn
//! with [`Request`]s (see `apply`).
//!
//! Several views can show one compositor. Each has its own size, shown
//! window and keyboard window, and each parentless window belongs to one of
//! them; a dialog shows in its parent's view. Positions are in the
//! coordinates of the view they belong to.

use std::collections::{HashMap, HashSet};
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::drm::DrmDeviceFd;
use smithay::backend::input::{Axis, AxisSource, ButtonState, KeyState, TouchSlot};
use smithay::backend::renderer::utils::{on_commit_buffer_handler, with_renderer_surface_state};
use smithay::desktop::{
    PopupGrab, PopupKeyboardGrab, PopupKind, PopupManager, PopupPointerGrab, PopupUngrabStrategy, Window, WindowSurfaceType,
    find_popup_root_surface, get_popup_toplevel_coords,
};
use smithay::input::keyboard::{
    FilterResult, KeyboardHandle, KeyboardTarget, Layout, ModifiersState, XkbConfig, xkb,
};
use smithay::input::pointer::{
    AxisFrame, ButtonEvent, CursorImageStatus, Focus, GestureHoldBeginEvent, GestureHoldEndEvent,
    GesturePinchBeginEvent, GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent,
    GestureSwipeEndEvent, GestureSwipeUpdateEvent, MotionEvent, PointerHandle, RelativeMotionEvent,
};
use smithay::input::touch::{DownEvent, MotionEvent as TouchMotionEvent, TouchHandle, UpEvent};
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::output::{Mode as OutputMode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::reexports::wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::server::zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1;
use smithay::reexports::wayland_protocols::wp::presentation_time::server::wp_presentation_feedback;
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::{
    Mode as KdeSurfaceMode, OrgKdeKwinServerDecoration,
};
use smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration_manager::Mode as KdeMode;
use smithay::reexports::wayland_server::backend::{ClientData, ClientId, DisconnectReason, ObjectId};
use smithay::reexports::wayland_server::protocol::{
    wl_buffer::WlBuffer, wl_output::WlOutput, wl_seat::WlSeat, wl_shm, wl_surface::WlSurface,
};
use smithay::reexports::wayland_server::{Client, DataInit, DisplayHandle, GlobalDispatch, New, Resource, WEnum};
use smithay::utils::{Logical, Point, Rectangle, SERIAL_COUNTER, Serial, Size, Transform};
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::compositor::{
    BufferAssignment, CompositorClientState, CompositorHandler, CompositorState, SurfaceAttributes, TraversalAction,
    add_blocker, add_pre_commit_hook, get_parent, is_sync_subsurface, send_surface_state, with_states,
    with_surface_tree_downward,
};
use smithay::wayland::cursor_shape::CursorShapeManagerState;
use smithay::wayland::dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier};
use smithay::wayland::drm_syncobj::{DrmSyncobjCachedState, DrmSyncobjHandler, DrmSyncobjState, supports_syncobj_eventfd};
use smithay::wayland::fractional_scale::{FractionalScaleHandler, FractionalScaleManagerState, with_fractional_scale};
use smithay::wayland::idle_inhibit::{IdleInhibitHandler, IdleInhibitManagerState};
use smithay::wayland::keyboard_shortcuts_inhibit::{
    KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor,
    KeyboardShortcutsInhibitorSeat,
};
use smithay::wayland::output::{OutputHandler, OutputManagerState};
use smithay::wayland::relative_pointer::RelativePointerManagerState;
use smithay::wayland::pointer_constraints::{
    PointerConstraint, PointerConstraintsHandler, PointerConstraintsState, with_pointer_constraint,
};
use smithay::wayland::pointer_gestures::PointerGesturesState;
use smithay::wayland::presentation::{PresentationFeedbackCachedState, PresentationFeedbackCallback, PresentationState, Refresh};
use smithay::wayland::selection::primary_selection::{
    PrimarySelectionHandler, PrimarySelectionState, request_primary_client_selection,
    set_primary_selection,
};
use smithay::wayland::selection::{SelectionHandler, SelectionSource, SelectionTarget};
use smithay::wayland::shell::kde::decoration::{KdeDecorationHandler, KdeDecorationState};
use smithay::wayland::shell::xdg::decoration::{XdgDecorationHandler, XdgDecorationState};
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, ToplevelSurface, XdgPopupSurfaceData, XdgShellHandler, XdgShellState, XdgToplevelSurfaceData,
};
use smithay::wayland::shm::{ShmHandler, ShmState};
use smithay::wayland::single_pixel_buffer::SinglePixelBufferState;
use smithay::wayland::tablet_manager::TabletSeatHandler;
use smithay::wayland::viewporter::ViewporterState;
use smithay::wayland::xdg_activation::{
    XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
};
use smithay::{
    delegate_cursor_shape, delegate_dmabuf, delegate_drm_syncobj, delegate_fractional_scale,
    delegate_idle_inhibit, delegate_kde_decoration, delegate_output, delegate_pointer_constraints,
    delegate_pointer_gestures, delegate_presentation, delegate_primary_selection, delegate_relative_pointer,
    delegate_seat, delegate_single_pixel_buffer, delegate_viewporter, delegate_xdg_activation,
    delegate_xdg_decoration,
};
use tracing::{debug, info, warn};

use crate::data_control::{self, DataControlState};
use crate::data_device::{self, DataDeviceState};
use crate::dialog::DialogState;
use crate::foreign::ForeignState;
use crate::limits;
use crate::proto::{self, Event, Fd, Sandbox, Target, Timing, ViewId};
use crate::scene::Scene;
use crate::security::{self, SecurityState};
use crate::text_input::{self, TextInputState};

/// What whoever drives the state does for it, with the descriptors it
/// waits on (see `Server`). None of it leaves the process.
pub enum Work {
    /// A commit waits for its buffer's acquire point, which signals `fd`;
    /// `signal` says it has, and the client's commits go on.
    Acquire { fd: Arc<OwnedFd>, signal: Arc<AtomicBool>, client: Client },
    /// A sandbox engine made a security context: listen on its socket.
    Sandbox(security::Listen),
    /// The viewer has finished with a client's dmabuf, which goes back to
    /// the client once the GPU has read it.
    Retire(smithay::backend::renderer::utils::Buffer),
    /// A picture couldn't be had just now: it's tried again in a while.
    Redraw,
}

/// What a client asks of the pointer: locked or confined to `region`, in
/// its view's coordinates, while the pointer is over `surface`.
#[derive(Debug, Clone, PartialEq)]
pub struct Constrained {
    pub view: ViewId,
    pub surface: WlSurface,
    pub lock: bool,
    /// Rectangles added to the region, or taken out of it.
    pub region: Vec<(bool, Rectangle<i32, Logical>)>,
    /// Where the client would have the pointer once it's unlocked.
    pub hint: Option<Point<f64, Logical>>,
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// The view that started the client, when a view did.
    pub view: Option<ViewId>,
    /// For a client that connected by itself (see `Compositor::adopt`): how
    /// many of those are connected, which it's taken off as it goes.
    pub adopted: Option<Arc<AtomicUsize>>,
    /// It's offered the data control protocols, which reach the clipboard
    /// without a window (see `data_control`).
    pub data_control: bool,
    /// The sandbox it connected from, through a security context.
    pub sandbox: Option<Arc<Sandbox>>,
    /// How many surfaces it has (see `limits`).
    pub surfaces: AtomicUsize,
    /// When it first showed a window.
    pub opened: Mutex<Option<Instant>>,
    /// The log says that a dmabuf of its was refused. It can ask for more
    /// without end.
    pub refused: AtomicBool,
}

impl ClientState {
    /// Whether it connected through a security context (see `security`).
    pub fn sandboxed(&self) -> bool {
        self.sandbox.is_some()
    }
}

impl ClientData for ClientState {
    fn initialized(&self, id: ClientId) {
        debug!("client connected: {id:?}");
    }
    fn disconnected(&self, id: ClientId, reason: DisconnectReason) {
        debug!("client disconnected: {id:?} ({reason:?})");
        if let Some(adopted) = &self.adopted {
            adopted.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Fills the widget; one is shown at a time.
    Main,
    /// Has a parent: centered over it.
    Dialog,
    /// Picture-in-picture and fixed-size windows: float at their own size.
    Floating,
}

pub struct Win {
    pub id: u64,
    pub window: Window,
    /// The view showing it, while it has no parent.
    pub view: ViewId,
    created: Instant,
    /// The same in microseconds of `CLOCK_MONOTONIC`, for the host.
    created_at: u64,
    pub mapped: bool,
    /// When it was last mapped.
    mapped_at: Option<Instant>,
    /// Whether that was for the person (see `asked_for`).
    asked_for: bool,
    /// What it was as its view last placed it (see `State::kind`).
    kind: Kind,
    /// It went to a view that asked for it (see `Claim`), and stays there
    /// rather than going to the next view waiting for a window.
    claimed: bool,
    /// Its first commit came while no view showed it, or before the view
    /// had a size: it's configured once one does, for that view's size.
    held: bool,
    /// Top-left of the window geometry in the widget, once the user moved it.
    pub pos: Option<Point<i32, Logical>>,
    /// The size we asked a dialog or floating window to take.
    pub size: Option<Size<i32, Logical>>,
    /// While resizing from the left or top: the corner that stays put, and
    /// whether it is the right and the bottom one.
    anchor: Option<(Point<i32, Logical>, bool, bool)>,
    /// The (geometry, widget) sizes we last shrank a too-large window for.
    clamped_for: Option<(Size<i32, Logical>, Size<i32, Logical>)>,
    pub fullscreen: bool,
    pub modal: bool,
}

/// A window as drawn: where its geometry's origin sits in the widget.
pub struct Placed {
    pub id: u64,
    pub window: Window,
    pub loc: Point<i32, Logical>,
    pub kind: Kind,
    /// Dim everything below this window.
    pub dim: bool,
    /// The title bar we draw for a floating window that asked for
    /// server-side decorations.
    pub bar: Option<Rectangle<i32, Logical>>,
}

/// Height of the title bar drawn for server-side decorated windows.
pub const BAR_HEIGHT: i32 = 30;

/// What is under the pointer.
pub enum Hit {
    Surface(WlSurface, Point<f64, Logical>),
    /// A title bar we draw; `close` when over its close button.
    Bar {
        id: u64,
        close: bool,
    },
}

/// What one view shows.
pub struct ViewState {
    pub id: ViewId,
    pub size: Size<i32, Logical>,
    pub scale: f64,
    /// The main window being shown.
    active: Option<u64>,
    /// The window that gets the keyboard when the view has focus.
    key_window: Option<u64>,
    /// Popups of its windows are shown as host popups, which can extend
    /// past the view.
    pub host_popups: bool,
    /// The widget is mapped, so what it shows can be seen.
    pub(crate) mapped: bool,
    /// Whether its programs may have every key when they ask, as the host
    /// last said; `None` until it says.
    shortcuts: Option<bool>,
    /// What it was last told of them.
    told: Option<proto::Shortcuts>,
    /// Since when it has had something to draw that it hasn't said it drew
    /// (see `flush_scene`).
    pub(crate) awaiting: Option<Instant>,
    /// Something was committed since it was last told what it draws.
    pub(crate) stale: bool,
    /// When a key or a button was last pressed or let go in it, or it was
    /// touched or dropped on.
    used: Option<Instant>,
    /// When a program was last started for it (see `State::started`).
    started: Option<Instant>,
    /// When a program in it last asked for attention (see
    /// `State::wants_attention`).
    asked: Option<Instant>,
    /// One did while no viewer was there to be told.
    untold: bool,
}

impl ViewState {
    /// It has had a size from its widget: a view added before the widget
    /// was laid out is 1x1 until then.
    fn sized(&self) -> bool {
        self.size.w > 1 && self.size.h > 1
    }
}

/// Presentation feedback for what a view drew, until the view says when
/// the frame it was in was presented (see `State::presented`).
struct Drawn {
    view: ViewId,
    /// The frame clock's counter for the frame.
    frame: i64,
    /// The frame clock's time for it, in microseconds of `CLOCK_MONOTONIC`.
    time: i64,
    feedback: Vec<PresentationFeedbackCallback>,
}

/// A view waiting for a window: the next window activated with `token`, or
/// given `app_id`, goes to it. Failing that, the next new window does,
/// unless the view waits for an app id or `only_token`.
struct Claim {
    token: XdgActivationToken,
    view: ViewId,
    at: Instant,
    app_id: Option<String>,
    only_token: bool,
}

/// Whether `at` was less than `time` ago.
fn within(at: Option<Instant>, time: std::time::Duration) -> bool {
    at.is_some_and(|at| at.elapsed() < time)
}

fn client_of(win: &Win) -> Option<Client> {
    win.window.toplevel()?.wl_surface().client()
}

/// How long a view waits for the window it asked for.
pub const CLAIM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// How long a program can take to open a window or what it's handed, and
/// activates a window of its own as part of that.
const OPENING: std::time::Duration = std::time::Duration::from_secs(10);
/// How long it can take to do what a click or a key asked of it.
const ANSWERING: std::time::Duration = std::time::Duration::from_secs(2);
/// How often a view is told that a program asks for attention, at most.
const ATTENTION_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// A move or resize the client asked for, driven by the pointer.
enum Op {
    Move { id: u64, start: Point<f64, Logical>, origin: Point<i32, Logical> },
    Resize { id: u64, edges: xdg_toplevel::ResizeEdge, start: Point<f64, Logical>, geo: Rectangle<i32, Logical> },
}

pub struct State {
    pub dh: DisplayHandle,
    compositor_state: CompositorState,
    xdg_shell_state: XdgShellState,
    shm_state: ShmState,
    seat_state: SeatState<State>,
    _output_manager_state: OutputManagerState,
    _viewporter_state: ViewporterState,
    _xdg_decoration_state: XdgDecorationState,
    kde_decoration_state: KdeDecorationState,
    dmabuf_state: DmabufState,
    dmabuf_global: Option<DmabufGlobal>,
    dmabuf_formats: Vec<(u32, u64)>,
    _fractional_scale_state: FractionalScaleManagerState,
    _cursor_shape_state: CursorShapeManagerState,
    activation_state: XdgActivationState,
    primary_selection_state: PrimarySelectionState,
    _single_pixel_state: SinglePixelBufferState,
    _idle_inhibit_state: IdleInhibitManagerState,
    _pointer_gestures_state: PointerGesturesState,
    _presentation_state: PresentationState,
    shortcuts_inhibit_state: KeyboardShortcutsInhibitState,
    _security_state: SecurityState,
    syncobj_state: Option<DrmSyncobjState>,
    pointer_constraints_state: Option<PointerConstraintsState>,
    relative_pointer_state: Option<RelativePointerManagerState>,
    /// What was last asked of the host for a client's pointer constraint.
    constrained: Option<Constrained>,
    pub data_device: DataDeviceState,
    pub data_control: DataControlState,
    pub text_input: TextInputState,
    pub foreign: ForeignState,
    pub dialogs: DialogState,

    pub popups: PopupManager,
    pub seat: Seat<State>,
    pub pointer: PointerHandle<State>,
    pub keyboard: KeyboardHandle<State>,
    pub touch: TouchHandle<State>,
    pub output: Output,

    /// Every toplevel, in stacking order (bottom first).
    pub windows: Vec<Win>,
    next_id: u64,
    pub views: Vec<ViewState>,
    /// The view with GTK focus, whose key window has the keyboard.
    pub focused_view: Option<ViewId>,
    claims: Vec<Claim>,
    /// App ids of windows views stopped waiting for, which are closed if
    /// they come after all.
    unwanted: Vec<(String, Instant)>,
    /// The same for the tokens of views that waited only for the window
    /// activated with one.
    unwanted_tokens: Vec<(XdgActivationToken, Instant)>,
    pub cursor: CursorImageStatus,
    /// The view the pointer is in, and where in it.
    pub pointer_view: Option<ViewId>,
    pub pointer_pos: Option<Point<f64, Logical>>,
    op: Option<Op>,
    /// Buttons held, as the client saw them.
    pub pressed: Vec<u32>,
    /// Buttons pressed on a title bar, whose releases the client doesn't get.
    swallowed: HashSet<u32>,
    /// The pointer is over a title bar.
    over_bar: bool,
    /// The focused view lost focus while a client drag or a host popup with
    /// a grab had the keyboard; the client loses it once they are over.
    pub unfocus_pending: bool,
    /// A host popup holding a grab is open.
    host_grab: bool,
    /// The host is moving the widget and keeps the client focused meanwhile.
    pub hold_focus: bool,
    /// Popups that asked for a grab before their first commit.
    grab_requested: HashSet<WlSurface>,
    /// The popups the host closed, which their programs are to destroy.
    closed: HashSet<WlSurface>,
    /// The last grab a popup had, which ends when its popups are gone.
    popup_grab: Option<PopupGrab<State>>,
    /// Popups the host shows; the widget doesn't draw them.
    pub hosted: HashSet<WlSurface>,
    /// The host monitor the widget is on: logical size and refresh (mHz).
    monitor: Option<(Size<i32, Logical>, i32)>,
    /// Decoration modes clients asked for through the KDE protocol, true for
    /// server-side.
    kde_modes: std::collections::HashMap<WlSurface, bool>,
    /// How many rectangles each region was made from (see `limits`).
    pub(crate) regions: HashMap<ObjectId, usize>,
    inhibitors: HashSet<WlSurface>,
    /// Presentation feedback of what views drew, until they know when it
    /// was presented.
    drawn: Vec<Drawn>,
    /// What to tell the views, each for one view or (`None`) for all.
    pub ui: Vec<(Option<ViewId>, Event)>,
    /// What whoever drives the state is to do for it.
    pub work: Vec<Work>,
    /// What the views were told to draw.
    pub(crate) scene: Scene,
    /// Windows came, went or changed: the views hear at the next flush.
    windows_dirty: bool,
    /// The views to tell how their keys stand, and whether that may have
    /// changed for the others.
    shortcuts_told: Vec<Option<ViewId>>,
    keys_dirty: bool,
    /// Host popups, by the number the host knows them by.
    pub(crate) popup_ids: HashMap<u64, PopupSurface>,
    /// The buttons held as the pointer came into each host popup.
    pub(crate) carried: HashMap<u64, HashSet<u32>>,
    /// Nothing shows the windows: a keeper's viewer went (see
    /// `viewer_gone`).
    suspended: bool,
    start: Instant,
    /// The GPU whose timelines clients sync with. A buffer going back to
    /// its client signals its release point there, and keeps no hold on it,
    /// so it's the last field: it closes after all that has buffers.
    pub(crate) gpu: Option<DrmDeviceFd>,
}

/// Gives `seat` a keyboard with the layout `config` names, or with a US one
/// when that can't be loaded, as one that isn't installed can't.
fn add_keyboard(
    seat: &mut Seat<State>,
    config: XkbConfig,
    (delay, rate): (i32, i32),
) -> std::io::Result<KeyboardHandle<State>> {
    // libxkbcommon before 1.13 makes no context when it finds none of its
    // directories, and smithay would use it all the same.
    if xkb::Context::new(xkb::CONTEXT_NO_FLAGS).get_raw_ptr().is_null() {
        return Err(std::io::Error::other("libxkbcommon finds no keyboard layouts"));
    }
    if let Ok(keyboard) = seat.add_keyboard(config, delay, rate) {
        return Ok(keyboard);
    }
    warn!("can't load the default keyboard layout, which XKB_DEFAULT_LAYOUT and the like set; trying a US one");
    // With all of it named, as libxkbcommon takes the rest from the
    // environment.
    let us = XkbConfig { rules: "evdev", model: "pc105", layout: "us", variant: "", options: Some(String::new()) };
    seat.add_keyboard(us, delay, rate)
        .map_err(|e| std::io::Error::other(format!("no keyboard layout can be loaded: {e}")))
}

impl State {
    /// Fails when no keyboard layout can be loaded.
    pub fn new(dh: &DisplayHandle, keymap: Option<String>, repeat: (i32, i32)) -> std::io::Result<State> {
        let compositor_state = CompositorState::new_v6::<State>(dh);
        let xdg_shell_state = XdgShellState::new::<State>(dh);
        let shm_state = ShmState::new::<State>(dh, [wl_shm::Format::Abgr8888, wl_shm::Format::Xbgr8888]);
        let mut seat_state = SeatState::new();
        let output_manager_state = OutputManagerState::new_with_xdg_output::<State>(dh);
        let viewporter_state = ViewporterState::new::<State>(dh);
        let xdg_decoration_state = XdgDecorationState::new::<State>(dh);
        let kde_decoration_state = KdeDecorationState::new::<State>(dh, KdeMode::Server);
        let fractional_scale_state = FractionalScaleManagerState::new::<State>(dh);
        let cursor_shape_state = CursorShapeManagerState::new::<State>(dh);
        let activation_state = XdgActivationState::new::<State>(dh);
        let primary_selection_state = PrimarySelectionState::new::<State>(dh);
        let single_pixel_state = SinglePixelBufferState::new::<State>(dh);
        let idle_inhibit_state = IdleInhibitManagerState::new::<State>(dh);
        let pointer_gestures_state = PointerGesturesState::new::<State>(dh);
        // CLOCK_MONOTONIC, which GTK's frame clock and GDK's own presentation
        // times are in.
        let presentation_state = PresentationState::new::<State>(dh, libc::CLOCK_MONOTONIC as u32);
        let shortcuts_inhibit_state = KeyboardShortcutsInhibitState::new::<State>(dh);
        let security_state = SecurityState::new(dh);
        let data_device = DataDeviceState::new(dh);
        let data_control = DataControlState::new(dh);
        let text_input = TextInputState::new(dh);
        let foreign = ForeignState::new(dh);
        let dialogs = DialogState::new(dh);

        let mut seat = seat_state.new_wl_seat(dh, "seat0");
        let keyboard = add_keyboard(&mut seat, XkbConfig::default(), repeat)?;
        let pointer = seat.add_pointer();
        let touch = seat.add_touch();

        let output = Output::new(
            "INSULR-1".into(),
            PhysicalProperties {
                size: (0, 0).into(),
                subpixel: Subpixel::Unknown,
                make: "Insulr".into(),
                model: "Embedded".into(),
            },
        );
        let mode = OutputMode { size: (800, 600).into(), refresh: 60_000 };
        output.change_current_state(Some(mode), Some(Transform::Normal), Some(Scale::Integer(1)), Some((0, 0).into()));
        output.set_preferred(mode);
        output.create_global::<State>(dh);

        let mut state = State {
            dh: dh.clone(),
            compositor_state,
            xdg_shell_state,
            shm_state,
            seat_state,
            _output_manager_state: output_manager_state,
            _viewporter_state: viewporter_state,
            _xdg_decoration_state: xdg_decoration_state,
            kde_decoration_state,
            dmabuf_state: DmabufState::new(),
            dmabuf_global: None,
            dmabuf_formats: Vec::new(),
            _fractional_scale_state: fractional_scale_state,
            _cursor_shape_state: cursor_shape_state,
            activation_state,
            primary_selection_state,
            _single_pixel_state: single_pixel_state,
            _idle_inhibit_state: idle_inhibit_state,
            _pointer_gestures_state: pointer_gestures_state,
            _presentation_state: presentation_state,
            shortcuts_inhibit_state,
            _security_state: security_state,
            syncobj_state: None,
            pointer_constraints_state: None,
            relative_pointer_state: None,
            constrained: None,
            data_device,
            data_control,
            text_input,
            foreign,
            dialogs,
            popups: PopupManager::default(),
            seat,
            pointer,
            keyboard,
            touch,
            output,
            windows: Vec::new(),
            next_id: 1,
            views: Vec::new(),
            focused_view: None,
            claims: Vec::new(),
            unwanted: Vec::new(),
            unwanted_tokens: Vec::new(),
            cursor: CursorImageStatus::default_named(),
            pointer_view: None,
            pointer_pos: None,
            op: None,
            pressed: Vec::new(),
            swallowed: HashSet::new(),
            over_bar: false,
            unfocus_pending: false,
            host_grab: false,
            hold_focus: false,
            grab_requested: HashSet::new(),
            closed: HashSet::new(),
            popup_grab: None,
            hosted: HashSet::new(),
            monitor: None,
            kde_modes: std::collections::HashMap::new(),
            regions: HashMap::new(),
            inhibitors: HashSet::new(),
            drawn: Vec::new(),
            ui: Vec::new(),
            work: Vec::new(),
            scene: Scene::default(),
            windows_dirty: false,
            shortcuts_told: Vec::new(),
            keys_dirty: false,
            popup_ids: HashMap::new(),
            carried: HashMap::new(),
            suspended: false,
            start: Instant::now(),
            gpu: None,
        };
        if let Some(map) = keymap {
            state.set_keymap(map);
        }
        Ok(state)
    }

    /// Milliseconds since the compositor started, for event timestamps
    /// that have no GDK event behind them.
    pub fn now(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }

    /// Queue an event for every view.
    pub fn push(&mut self, event: Event) {
        self.ui.push((None, event));
    }

    /// Queue an event that says all there is to say: one like it that's
    /// still queued says nothing more, and may be large.
    pub(crate) fn push_last(&mut self, event: Event) {
        let like = |old: &Event| match (old, &event) {
            (Event::ImUpdate(_), Event::ImUpdate(_)) => true,
            (Event::ClientSelection { target: old, .. }, Event::ClientSelection { target, .. }) => old == target,
            _ => false,
        };
        if let Some(at) = self.ui.iter().rposition(|(_, old)| like(old)) {
            self.ui.remove(at);
        }
        self.push(event);
    }

    /// Queue an event for one view; without one, for every view.
    pub fn push_to(&mut self, view: Option<ViewId>, event: Event) {
        self.ui.push((view, event));
    }

    /// What the views draw may have changed: they're told at the next
    /// flush (see `flush_scene`).
    pub fn redraw(&mut self) {
        self.scene.dirty = true;
    }

    /// Windows came, went, moved between views or changed title or state.
    pub(crate) fn windows_changed(&mut self) {
        self.windows_dirty = true;
        self.keys_dirty = true;
    }

    /// The cursor changed.
    pub(crate) fn cursor_changed(&mut self) {
        self.scene.cursor_dirty = true;
    }

    /// Tells a view, or all of them, how the host's keys stand for its
    /// programs.
    fn shortcuts_changed(&mut self, view: Option<ViewId>) {
        self.shortcuts_told.push(view);
    }

    pub fn set_keymap(&mut self, keymap: String) {
        let kb = self.keyboard.clone();
        if let Err(e) = kb.set_keymap_from_string(self, keymap) {
            warn!("host keymap rejected, keeping the default: {e:?}");
        }
    }

    pub fn set_repeat(&mut self, delay: i32, rate: i32) {
        self.keyboard.change_repeat_info(rate, delay);
    }

    /// Advertise linux-dmabuf with the formats GTK can import, allocated on
    /// `device` (the render node GTK draws with), and explicit sync when
    /// `node`, that device opened, has timeline syncobjs.
    pub fn enable_dmabuf(&mut self, device: libc::dev_t, node: Option<OwnedFd>, formats: Vec<(u32, u64)>) {
        use smithay::backend::allocator::{Format, Fourcc, Modifier};
        if self.dmabuf_global.is_some() || formats.is_empty() {
            return;
        }
        let list: Vec<Format> = formats
            .iter()
            .filter_map(|&(code, modifier)| {
                Some(Format { code: Fourcc::try_from(code).ok()?, modifier: Modifier::from(modifier) })
            })
            .collect();
        match DmabufFeedbackBuilder::new(device, list.clone()).build() {
            Ok(feedback) => {
                self.dmabuf_global =
                    Some(self.dmabuf_state.create_global_with_default_feedback::<State>(&self.dh, &feedback));
                self.dmabuf_formats = formats;
                info!("linux-dmabuf with {} formats on device {device:#x}", list.len());
            }
            Err(e) => warn!("no linux-dmabuf: {e}"),
        }
        let node = node.map(|fd| DrmDeviceFd::new(fd.into()));
        match node.filter(supports_syncobj_eventfd) {
            Some(node) if self.dmabuf_global.is_some() => {
                self.syncobj_state = Some(DrmSyncobjState::new::<State>(&self.dh, node.clone()));
                self.gpu = Some(node);
                info!("linux-drm-syncobj on device {device:#x}");
            }
            _ => debug!("no linux-drm-syncobj: the device has no timeline syncobjs"),
        }
    }

    /// Offers locking and confining the pointer, and its relative motion,
    /// which the host passes on to the desktop (see `host`).
    pub fn enable_pointer_constraints(&mut self, constraints: bool, relative: bool) {
        if constraints && self.pointer_constraints_state.is_none() {
            self.pointer_constraints_state = Some(PointerConstraintsState::new::<State>(&self.dh));
        }
        if relative && self.relative_pointer_state.is_none() {
            self.relative_pointer_state = Some(RelativePointerManagerState::new::<State>(&self.dh));
        }
    }

    // ---- windows

    pub fn win(&self, id: u64) -> Option<&Win> {
        self.windows.iter().find(|w| w.id == id)
    }

    /// A client said whether a window of its is modal.
    pub fn set_modal(&mut self, toplevel: &ToplevelSurface, modal: bool) {
        let Some(id) = self.win_for_toplevel(toplevel) else { return };
        if let Some(win) = self.win_mut(id).filter(|win| win.modal != modal) {
            win.modal = modal;
            self.redraw();
        }
    }

    fn win_mut(&mut self, id: u64) -> Option<&mut Win> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    pub fn win_for_surface(&self, surface: &WlSurface) -> Option<&Win> {
        self.windows.iter().find(|w| w.window.toplevel().is_some_and(|t| t.wl_surface() == surface))
    }

    pub fn win_for_toplevel(&self, toplevel: &ToplevelSurface) -> Option<u64> {
        self.windows.iter().find(|w| w.window.toplevel() == Some(toplevel)).map(|w| w.id)
    }

    /// The toplevel a surface belongs to, through subsurfaces and popups.
    pub fn win_owning(&self, surface: &WlSurface) -> Option<&Win> {
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if let Some(popup) = self.popups.find_popup(&root) {
            root = find_popup_root_surface(&popup).ok()?;
        }
        self.win_for_surface(&root)
    }

    fn parent_of(&self, win: &Win) -> Option<u64> {
        let parent = win.window.toplevel()?.parent()?;
        self.win_for_surface(&parent).map(|w| w.id)
    }

    /// The parentless window a dialog ultimately belongs to.
    fn root_of(&self, id: u64) -> u64 {
        let mut cur = id;
        for _ in 0..32 {
            match self.win(cur).and_then(|w| self.parent_of(w)) {
                Some(parent) if parent != cur => cur = parent,
                _ => break,
            }
        }
        cur
    }

    // ---- views

    pub fn view(&self, id: ViewId) -> Option<&ViewState> {
        self.views.iter().find(|v| v.id == id)
    }

    pub(crate) fn view_mut(&mut self, id: ViewId) -> Option<&mut ViewState> {
        self.views.iter_mut().find(|v| v.id == id)
    }

    /// The view showing a window: its own, or for a dialog its parent's.
    pub fn view_of(&self, id: u64) -> Option<ViewId> {
        self.win(self.root_of(id)).map(|w| w.view)
    }

    /// The view showing the window a surface belongs to.
    pub fn view_of_surface(&self, surface: &WlSurface) -> Option<ViewId> {
        self.win_owning(surface).and_then(|w| self.view_of(w.id))
    }

    pub fn add_view(&mut self, id: ViewId, size: Size<i32, Logical>, scale: f64, host_popups: bool) {
        if self.view(id).is_some() {
            // A viewer that came after another went shows it again, with
            // the size it had until this one has its own.
            if size.w > 1 && size.h > 1 {
                self.set_size(id, size.w, size.h, scale);
            }
            let info = self.view_info(id);
            self.push_to(Some(id), Event::Windows(info));
            self.shortcuts_changed(Some(id));
            if self.view_mut(id).is_some_and(|v| std::mem::take(&mut v.untold)) {
                self.push_to(Some(id), Event::Attention);
            }
            return;
        }
        let size = Size::from((size.w.max(1), size.h.max(1)));
        self.views.push(ViewState {
            id,
            size,
            scale,
            active: None,
            key_window: None,
            host_popups,
            mapped: false,
            shortcuts: None,
            told: None,
            awaiting: None,
            stale: true,
            used: None,
            started: None,
            asked: None,
            untold: false,
        });
        // windows left without a view when the last one went
        let orphans: Vec<u64> = self.windows.iter().filter(|w| self.view(w.view).is_none()).map(|w| w.id).collect();
        for win in &orphans {
            if let Some(w) = self.win_mut(*win) {
                w.view = id;
            }
            self.send_scale(*win);
        }
        self.fix_active(id);
        self.update_output();
        if !orphans.is_empty() {
            self.configure_all();
            self.windows_changed();
        } else {
            let info = self.view_info(id);
            self.push_to(Some(id), Event::Windows(info));
        }
        self.shortcuts_changed(Some(id));
        self.redraw();
        self.release_held();
    }

    /// Windows that waited for a view (see `Win::held`) get their first
    /// configure once the view showing them has its size.
    fn release_held(&mut self) {
        let ready: Vec<u64> = self
            .windows
            .iter()
            .filter(|w| w.held && self.view_of(w.id).and_then(|v| self.view(v)).is_some_and(ViewState::sized))
            .map(|w| w.id)
            .collect();
        for id in ready {
            let Some(win) = self.win_mut(id) else { continue };
            win.held = false;
            let toplevel = win.window.toplevel().cloned();
            self.configure(id);
            if let Some(toplevel) = toplevel.filter(|t| !t.is_initial_configure_sent()) {
                toplevel.send_configure();
            }
        }
    }

    /// A view went away. Its windows go to another view, if there is one.
    pub fn remove_view(&mut self, id: ViewId) {
        self.frames_lost(id);
        self.views.retain(|v| v.id != id);
        self.scene.forget_view(id);
        self.claims.retain(|c| c.view != id);
        if self.focused_view == Some(id) {
            self.focused_view = None;
            self.unfocus_pending = false;
        }
        if self.pointer_view == Some(id) {
            self.pointer_view = None;
            self.pointer_pos = None;
        }
        if let Some(to) = self.views.first().map(|v| v.id) {
            let orphans: Vec<(u64, bool)> =
                self.windows.iter().filter(|w| w.view == id).map(|w| (w.id, self.parent_of(w).is_none())).collect();
            for (win, parentless) in orphans {
                if parentless {
                    self.move_window(win, to);
                } else if let Some(w) = self.win_mut(win) {
                    // a dialog shows with its parent wherever that is
                    w.view = to;
                }
            }
        }
        self.update_keyboard_focus();
        self.update_output();
        self.windows_changed();
    }

    /// The view a client's new parentless window goes to: the focused view
    /// when the client's window there has the keyboard (the user opened a
    /// window from it), else the view that started the client, else the
    /// view showing the client's newest window, else the first view.
    fn home_view(&self, client: Option<&Client>) -> Option<ViewId> {
        let client_id = client.map(|c| c.id());
        let of_client =
            |win: &Win| win.window.toplevel().and_then(|t| t.wl_surface().client()).map(|c| c.id()) == client_id;
        if let Some(view) = self.focused_view.and_then(|v| self.view(v))
            && let Some(key) = view.key_window.and_then(|k| self.win(k))
            && of_client(key)
        {
            return Some(view.id);
        }
        let started = client.and_then(|c| c.get_data::<ClientState>()).and_then(|d| d.view);
        if let Some(view) = started.filter(|v| self.view(*v).is_some()) {
            return Some(view);
        }
        let newest = self.windows.iter().filter(|w| of_client(w)).max_by_key(|w| w.created);
        if let Some(view) = newest.and_then(|w| self.view_of(w.id)).filter(|v| self.view(*v).is_some()) {
            return Some(view);
        }
        self.views.first().map(|v| v.id)
    }

    /// Move a parentless window, with its dialogs, to another view. The view
    /// it leaves shows its next main window.
    pub fn move_window(&mut self, id: u64, to: ViewId) {
        let root = self.root_of(id);
        let Some(from) = self.win(root).map(|w| w.view) else { return };
        if from == to || self.view(to).is_none() {
            return;
        }
        let moved: Vec<u64> = self.windows.iter().filter(|w| self.root_of(w.id) == root).map(|w| w.id).collect();
        if let Some(win) = self.win_mut(root) {
            win.view = to;
            win.pos = None;
            win.anchor = None;
        }
        if let Some(view) = self.view_mut(from) {
            if view.active == Some(root) {
                view.active = None;
            }
            if view.key_window.is_some_and(|k| moved.contains(&k)) {
                view.key_window = None;
            }
        }
        self.fix_active(from);
        let main = self.win(root).is_some_and(|w| w.mapped && self.kind(w) == Kind::Main);
        if let Some(view) = self.view_mut(to) {
            if main {
                view.active = Some(root);
            }
            view.key_window = Some(id);
        }
        for win in &moved {
            self.send_scale(*win);
        }
        if let Some(Op::Move { id: op, .. } | Op::Resize { id: op, .. }) = self.op
            && moved.contains(&op)
        {
            self.op = None;
        }
        self.update_keyboard_focus();
        self.configure_all();
        self.sync_inhibitors(to);
        self.shortcuts_changed(Some(from));
        self.windows_changed();
        self.redraw();
    }

    /// A view that lost its main window shows its newest other one.
    fn fix_active(&mut self, view: ViewId) {
        let Some(v) = self.view(view) else { return };
        let still = v
            .active
            .and_then(|id| self.win(id))
            .is_some_and(|w| w.mapped && w.view == view && self.parent_of(w).is_none() && self.kind(w) == Kind::Main);
        if !still {
            let next = self.mains(view).last().copied();
            if let Some(v) = self.view_mut(view) {
                v.active = next;
            }
        }
    }

    /// An activation token for a view waiting for a window, for the window
    /// given `app_id`, or with `only_token` for the window activated with
    /// the token alone (see `Claim`).
    pub fn claim_window(&mut self, view: ViewId, app_id: Option<String>, only_token: bool) -> String {
        self.claims.retain(|c| c.at.elapsed() < CLAIM_TIMEOUT);
        self.activation_state.retain_tokens(|_, data| data.timestamp.elapsed() < CLAIM_TIMEOUT);
        let (token, _) = self.activation_state.create_external_token(None);
        let token = token.clone();
        debug!("view {view} waits for a window with token {} or app id {app_id:?}", token.as_str());
        self.claims.push(Claim { token: token.clone(), view, at: Instant::now(), app_id, only_token });
        token.as_str().to_string()
    }

    /// The view stopped waiting for a window. A token that was all it
    /// waited for stays, so a window activated with it after all can be
    /// told apart and closed.
    pub fn drop_claims(&mut self, view: ViewId) {
        let now = Instant::now();
        self.unwanted.retain(|(_, at)| at.elapsed() < CLAIM_TIMEOUT);
        self.unwanted_tokens.retain(|(_, at)| at.elapsed() < CLAIM_TIMEOUT);
        let (dropped, kept): (Vec<Claim>, Vec<Claim>) =
            std::mem::take(&mut self.claims).into_iter().partition(|c| c.view == view);
        self.claims = kept;
        for claim in dropped {
            match (claim.only_token, claim.app_id) {
                (true, _) => self.unwanted_tokens.push((claim.token, now)),
                (false, app_id) => {
                    self.activation_state.remove_token(&claim.token);
                    self.unwanted.extend(app_id.map(|id| (id, now)));
                }
            }
        }
    }

    /// A parentless window given the app id a view waits for goes to that
    /// view: before it's first configured, when its client set the app id
    /// by then. Kitty, asked for a window by `kitty --single-instance
    /// --class <id>`, sets that app id as it creates the window, and
    /// activates it with the request's token only after it maps.
    fn claim_by_app_id(&mut self, id: u64) {
        let Some(win) = self.win(id) else { return };
        if win.claimed || self.parent_of(win).is_some() {
            return;
        }
        let app_id = Self::app_id(&win.window);
        let (created, mapped, toplevel) = (win.created, win.mapped, win.window.toplevel().cloned());
        // one that comes after its view stopped waiting
        if let Some(at) = self.unwanted.iter().position(|(id, _)| *id == app_id) {
            self.unwanted.remove(at);
            debug!("window {id} with app id {app_id} came too late; closing it");
            if let Some(toplevel) = toplevel {
                toplevel.send_close();
            }
            return;
        }
        self.claims.retain(|c| c.at.elapsed() < CLAIM_TIMEOUT);
        let Some(at) = self.claims.iter().position(|c| {
            c.app_id.as_deref() == Some(app_id.as_str()) && c.at <= created && self.view(c.view).is_some()
        }) else {
            return;
        };
        let claim = self.claims.remove(at);
        self.activation_state.remove_token(&claim.token);
        debug!("window {id} goes to view {}, which waits for app id {app_id}", claim.view);
        if mapped {
            self.move_window(id, claim.view);
        } else if let Some(win) = self.win_mut(id) {
            win.view = claim.view;
            self.configure(id);
        }
        if let Some(win) = self.win_mut(id) {
            win.claimed = true;
        }
        self.send_scale(id);
    }

    /// A new parentless window takes the oldest claim made before it that
    /// waits for no app id and not only for its token, unless it went to a
    /// view that asked for it.
    fn take_claim(&mut self, id: u64) {
        let Some(win) = self.win(id) else { return };
        if win.claimed || self.parent_of(win).is_some() || self.kind(win) == Kind::Dialog {
            return;
        }
        let created = win.created;
        self.claims.retain(|c| c.at.elapsed() < CLAIM_TIMEOUT);
        let Some(at) = self
            .claims
            .iter()
            .position(|c| c.app_id.is_none() && !c.only_token && c.at <= created && self.view(c.view).is_some())
        else {
            return;
        };
        let claim = self.claims.remove(at);
        self.activation_state.remove_token(&claim.token);
        debug!("window {id} goes to view {}, which was waiting for one", claim.view);
        if let Some(win) = self.win_mut(id) {
            win.view = claim.view;
            win.claimed = true;
        }
        self.send_scale(id);
    }

    /// The person did something in `view`: pressed a key or a button there,
    /// touched it or dropped something on it.
    pub fn used(&mut self, view: Option<ViewId>) {
        if let Some(view) = view.and_then(|v| self.view_mut(v)) {
            view.used = Some(Instant::now());
        }
    }

    /// A program was started for `view`, or for none of the views. Unless
    /// `view` waits for a window of its own, it may hand what it was started
    /// with to one already running, as a browser does a link, which opens it
    /// in any of its windows.
    pub fn started(&mut self, view: ViewId) {
        let own = self.view(view).is_some() && self.claims.iter().any(|c| c.view == view);
        for view in self.views.iter_mut().filter(|v| !own || v.id == view) {
            view.started = Some(Instant::now());
        }
    }

    /// Window `id` was activated by its program, with the token `data` is
    /// of. The view showing it is told that the program asks for attention,
    /// as a chat client does when a message comes, unless it's what the
    /// person or the host asked for: programs activate their windows as
    /// they open them too, for a click and for a link they're handed.
    fn wants_attention(&mut self, id: u64, data: &XdgActivationTokenData) {
        let Some(mapped_at) = self.win(id).filter(|w| w.mapped).map(|w| w.mapped_at) else { return };
        let Some(view) = self.view_of(id) else { return };
        // The click may have been in another of its windows.
        let from = data.surface.as_ref().filter(|s| s.is_alive()).and_then(|s| self.view_of_surface(s));
        let used = self.views.iter().any(|v| (v.id == view || Some(v.id) == from) && within(v.used, ANSWERING));
        let suspended = self.suspended;
        let Some(v) = self.view_mut(view) else { return };
        if used || within(mapped_at, OPENING) || within(v.started, OPENING) || within(v.asked, ATTENTION_EVERY) {
            return;
        }
        v.asked = Some(Instant::now());
        match suspended {
            true => v.untold = true,
            false => self.push_to(Some(view), Event::Attention),
        }
    }

    /// Whether the person is using a program: a view with one of its windows
    /// has the keyboard, or they did something in one a moment ago. Only
    /// such a program may take the keyboard.
    pub(crate) fn at_hand(&self, client: Option<&Client>) -> bool {
        self.views
            .iter()
            .filter(|v| self.focused_view == Some(v.id) || within(v.used, ANSWERING))
            .any(|v| self.has_window_in(client, v.id))
    }

    fn has_window_in(&self, client: Option<&Client>, view: ViewId) -> bool {
        self.windows.iter().any(|w| client_of(w).as_ref() == client && self.view_of(w.id) == Some(view))
    }

    /// Whether a program's popups can be the host's, which cover other panes:
    /// one the person is using, or that has the pointer over it, as for a
    /// tooltip.
    fn may_reach_out(&self, client: Option<&Client>) -> bool {
        let pointed = self.pointer_view.filter(|_| self.pointer_pos.is_some());
        self.at_hand(client) || pointed.is_some_and(|view| self.has_window_in(client, view))
    }

    /// Whether what a program does can be what the person asked for: they
    /// are using it, or it was started a moment ago, or handed a link.
    fn asked_for(&self, client: Option<&Client>) -> bool {
        let started = |v: &ViewState| within(v.started, OPENING) && self.has_window_in(client, v.id);
        self.at_hand(client) || self.views.iter().any(started)
    }

    /// Whether a program may fill the screen, which gives it the keyboard
    /// too: one that was asked to, or that opened its first window a moment
    /// ago and may do it as it starts.
    fn may_fill_the_screen(&self, client: Option<&Client>) -> bool {
        let opened = client.and_then(|c| c.get_data::<ClientState>()).and_then(|data| *data.opened.lock().unwrap());
        self.asked_for(client) || opened.is_none_or(|at| at.elapsed() < OPENING)
    }

    /// Mapped windows shown by `view`, and by the other views.
    pub fn window_counts(&self, view: ViewId) -> (usize, usize) {
        let mapped = self.windows.iter().filter(|w| w.mapped);
        mapped.fold(
            (0, 0),
            |(mine, others), w| {
                if self.view_of(w.id) == Some(view) { (mine + 1, others) } else { (mine, others + 1) }
            },
        )
    }

    /// The scale for a surface: its view's, else the focused or first view's.
    fn scale_for(&self, surface: &WlSurface) -> f64 {
        let view = self.view_of_surface(surface).or(self.focused_view).and_then(|v| self.view(v));
        view.or(self.views.first()).map(|v| v.scale).unwrap_or(1.0)
    }

    /// Tell a window's surfaces their view's scale.
    fn send_scale(&self, id: u64) {
        let Some(scale) = self.view_of(id).and_then(|v| self.view(v)).map(|v| v.scale) else { return };
        let Some(win) = self.win(id) else { return };
        win.window.with_surfaces(|surface, data| {
            send_surface_state(surface, data, scale.ceil() as i32, Transform::Normal);
            with_fractional_scale(data, |fs| fs.set_preferred_scale(scale));
        });
    }

    pub fn title(win: &Window) -> String {
        Self::toplevel_data(win, |d| d.title.clone()).flatten().unwrap_or_default()
    }

    pub fn app_id(win: &Window) -> String {
        Self::toplevel_data(win, |d| d.app_id.clone()).flatten().unwrap_or_default()
    }

    fn toplevel_data<T>(
        win: &Window,
        f: impl FnOnce(&smithay::wayland::shell::xdg::XdgToplevelSurfaceRoleAttributes) -> T,
    ) -> Option<T> {
        let toplevel = win.toplevel()?;
        Some(with_states(toplevel.wl_surface(), |states| {
            let data = states.data_map.get::<XdgToplevelSurfaceData>().unwrap().lock().unwrap();
            f(&data)
        }))
    }

    /// The client's minimum and maximum size (0 for none).
    fn size_limits(win: &Window) -> (Size<i32, Logical>, Size<i32, Logical>) {
        use smithay::wayland::shell::xdg::SurfaceCachedState;
        let Some(toplevel) = win.toplevel() else { return Default::default() };
        with_states(toplevel.wl_surface(), |states| {
            let mut cached = states.cached_state.get::<SurfaceCachedState>();
            let current = cached.current();
            (current.min_size, current.max_size)
        })
    }

    pub fn kind(&self, win: &Win) -> Kind {
        if self.parent_of(win).is_some() {
            return Kind::Dialog;
        }
        let title = Self::title(&win.window).to_lowercase();
        // Neither browser marks picture-in-picture windows in the protocol.
        if title.contains("picture-in-picture") || title.contains("picture in picture") {
            return Kind::Floating;
        }
        let (min, max) = Self::size_limits(&win.window);
        let fixed = min.w > 0 && min.h > 0 && min == max;
        if fixed { Kind::Floating } else { Kind::Main }
    }

    /// A view's mapped main windows, oldest first.
    pub fn mains(&self, view: ViewId) -> Vec<u64> {
        self.windows.iter().filter(|w| w.mapped && w.view == view && self.kind(w) == Kind::Main).map(|w| w.id).collect()
    }

    /// The main window a view shows.
    pub fn active(&self, view: ViewId) -> Option<u64> {
        self.view(view)?.active
    }

    /// The window a view is named after: the main one it shows, else the
    /// topmost of its other windows without a parent, as when a program's
    /// only window is one of a fixed size.
    pub fn named(&self, view: ViewId) -> Option<u64> {
        self.active(view).or_else(|| {
            let alone = |w: &&Win| w.mapped && w.view == view && self.parent_of(w).is_none();
            self.windows.iter().rev().find(alone).map(|w| w.id)
        })
    }

    pub fn key_window(&self, view: ViewId) -> Option<u64> {
        self.view(view)?.key_window
    }

    /// Whether the view has focus and `id` is its key window.
    fn is_activated(&self, id: u64) -> bool {
        self.view_of(id).is_some_and(|v| self.focused_view == Some(v) && self.key_window(v) == Some(id))
    }

    /// Whether a window asked us to draw its decorations.
    pub fn server_decorated(&self, win: &Win) -> bool {
        win.window.toplevel().is_some_and(|t| self.kde_modes.get(t.wl_surface()) == Some(&true))
    }

    /// The windows a view draws, bottom first.
    pub fn layout(&self, view: ViewId) -> Vec<Placed> {
        let mut out = Vec::new();
        let Some(v) = self.view(view) else { return out };
        let full = Rectangle::from_size(v.size);
        let active = v.active.filter(|id| self.win(*id).is_some_and(|w| w.mapped && w.view == view));
        if let Some(win) = active.and_then(|id| self.win(id)) {
            out.push(Placed {
                id: win.id,
                window: win.window.clone(),
                loc: (0, 0).into(),
                kind: Kind::Main,
                dim: false,
                bar: None,
            });
        }
        let mut fullscreen = Vec::new();
        for win in self.windows.iter().filter(|w| w.mapped) {
            let kind = self.kind(win);
            if kind == Kind::Main {
                continue;
            }
            let root = self.root_of(win.id);
            if self.win(root).map(|r| r.view) != Some(view) {
                continue;
            }
            let root_kind = self.win(root).map(|r| self.kind(r)).unwrap_or(Kind::Main);
            let shown = match kind {
                Kind::Dialog => Some(root) == active || (root_kind == Kind::Floating && root != win.id),
                _ => true,
            };
            if !shown {
                continue;
            }
            let geo = win.window.geometry();
            let bar_h = if self.server_decorated(win) && !win.fullscreen { BAR_HEIGHT } else { 0 };
            // the frame: the window plus the title bar we draw above it
            let frame: Size<i32, Logical> = Size::from((geo.size.w, geo.size.h + bar_h));
            let loc = if win.fullscreen {
                Point::from((0, 0))
            } else if let Some((corner, right, bottom)) = win.anchor {
                Point::from((
                    if right { corner.x - geo.size.w } else { corner.x },
                    if bottom { corner.y - geo.size.h } else { corner.y },
                ))
            } else if let Some(pos) = win.pos {
                pos
            } else if kind == Kind::Floating && Self::is_pip(&win.window) {
                Point::from(((full.size.w - frame.w - 16).max(0), (full.size.h - frame.h - 16).max(0) + bar_h))
            } else {
                Point::from(((full.size.w - frame.w) / 2, ((full.size.h - frame.h) / 3).max(0) + bar_h))
            };
            let placed = Placed {
                id: win.id,
                window: win.window.clone(),
                loc,
                kind,
                dim: kind == Kind::Dialog && root_kind == Kind::Main,
                bar: (bar_h > 0).then(|| Rectangle::new((loc.x, loc.y - bar_h).into(), (geo.size.w, bar_h).into())),
            };
            if win.fullscreen { fullscreen.push(placed) } else { out.push(placed) }
        }
        out.extend(fullscreen);
        out
    }

    fn is_pip(win: &Window) -> bool {
        let title = Self::title(win).to_lowercase();
        title.contains("picture-in-picture") || title.contains("picture in picture")
    }

    /// Where a window's geometry origin is drawn in its view, if it is
    /// visible.
    pub fn placed_loc(&self, id: u64) -> Option<Point<i32, Logical>> {
        self.layout(self.view_of(id)?).into_iter().find(|p| p.id == id).map(|p| p.loc)
    }

    /// Every root surface a view shows (toplevels, then popups) with the
    /// position of its origin in the view.
    fn root_surfaces(&self, view: ViewId) -> Vec<(WlSurface, Point<i32, Logical>)> {
        let layout = self.layout(view);
        let mut out = Vec::new();
        for placed in &layout {
            if let Some(t) = placed.window.toplevel() {
                out.push((t.wl_surface().clone(), placed.loc - placed.window.geometry().loc));
            }
        }
        for placed in &layout {
            let Some(t) = placed.window.toplevel() else { continue };
            for (popup, loc) in PopupManager::popups_for_surface(t.wl_surface()) {
                out.push((popup.wl_surface().clone(), placed.loc + loc - popup.geometry().loc));
            }
        }
        out
    }

    /// The position of a surface's origin in its view, for surfaces of
    /// visible windows and their popups.
    pub fn surface_origin(&self, surface: &WlSurface) -> Option<Point<i32, Logical>> {
        use smithay::backend::renderer::utils::RendererSurfaceStateUserData;
        for (root, origin) in self.root_surfaces(self.view_of_surface(surface)?) {
            let mut found = None;
            with_surface_tree_downward(
                &root,
                origin,
                |_, states, loc| {
                    let offset = states
                        .data_map
                        .get::<RendererSurfaceStateUserData>()
                        .and_then(|rs| rs.lock().unwrap().view())
                        .map(|v| v.offset)
                        .unwrap_or_default();
                    TraversalAction::DoChildren(*loc + offset)
                },
                |s, states, loc| {
                    if s == surface {
                        let offset = states
                            .data_map
                            .get::<RendererSurfaceStateUserData>()
                            .and_then(|rs| rs.lock().unwrap().view())
                            .map(|v| v.offset)
                            .unwrap_or_default();
                        found = Some(*loc + offset);
                    }
                },
                |_, _, _| true,
            );
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// The topmost surface under a position in a view, with the position of
    /// that surface's origin.
    pub fn surface_under(&self, view: ViewId, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        match self.hit(view, pos)? {
            Hit::Surface(surface, origin) => Some((surface, origin)),
            Hit::Bar { .. } => None,
        }
    }

    /// What is under a position in a view: popups first, then windows and
    /// their title bars from the top.
    pub fn hit(&self, view: ViewId, pos: Point<f64, Logical>) -> Option<Hit> {
        let layout = self.layout(view);
        for placed in layout.iter().rev() {
            let Some(toplevel) = placed.window.toplevel() else { continue };
            for (popup, loc) in PopupManager::popups_for_surface(toplevel.wl_surface()) {
                let origin = placed.loc + loc - popup.geometry().loc;
                if let Some((surface, origin)) = Self::tree_hit(popup.wl_surface(), origin, pos) {
                    return Some(Hit::Surface(surface, origin));
                }
            }
        }
        for placed in layout.iter().rev() {
            if let Some(bar) = placed.bar.filter(|b| b.to_f64().contains(pos)) {
                let close = pos.x >= (bar.loc.x + bar.size.w - BAR_HEIGHT) as f64;
                return Some(Hit::Bar { id: placed.id, close });
            }
            let origin = placed.loc - placed.window.geometry().loc;
            if let Some((surface, loc)) = placed
                .window
                .surface_under(pos - origin.to_f64(), WindowSurfaceType::TOPLEVEL | WindowSurfaceType::SUBSURFACE)
            {
                return Some(Hit::Surface(surface, (origin + loc).to_f64()));
            }
        }
        None
    }

    fn tree_hit(
        root: &WlSurface,
        origin: Point<i32, Logical>,
        pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        use smithay::desktop::utils::under_from_surface_tree;
        under_from_surface_tree(root, pos, origin, WindowSurfaceType::ALL).map(|(s, p)| (s, p.to_f64()))
    }

    fn configure(&self, id: u64) {
        let Some(win) = self.win(id) else { return };
        let Some(toplevel) = win.window.toplevel() else { return };
        let kind = self.kind(win);
        let Some(size) = self.view_of(id).and_then(|v| self.view(v)).map(|v| v.size) else { return };
        let activated = self.is_activated(id);
        let fullscreen = win.fullscreen;
        let asked = win.size;
        toplevel.with_pending_state(|s| {
            s.bounds = Some(size);
            s.capabilities.replace([xdg_toplevel::WmCapabilities::Fullscreen]);
            let tiled = [
                xdg_toplevel::State::Maximized,
                xdg_toplevel::State::TiledLeft,
                xdg_toplevel::State::TiledRight,
                xdg_toplevel::State::TiledTop,
                xdg_toplevel::State::TiledBottom,
            ];
            if fullscreen {
                s.size = Some(size);
                for st in tiled {
                    s.states.unset(st);
                }
                s.states.set(xdg_toplevel::State::Fullscreen);
            } else if kind == Kind::Main {
                s.size = Some(size);
                s.states.unset(xdg_toplevel::State::Fullscreen);
                for st in tiled {
                    s.states.set(st);
                }
            } else {
                s.size = asked;
                s.states.unset(xdg_toplevel::State::Fullscreen);
                for st in tiled {
                    s.states.unset(st);
                }
            }
            if activated {
                s.states.set(xdg_toplevel::State::Activated);
            } else {
                s.states.unset(xdg_toplevel::State::Activated);
            }
            // Clients that don't know the state aren't sent it.
            if self.suspended {
                s.states.set(xdg_toplevel::State::Suspended);
            } else {
                s.states.unset(xdg_toplevel::State::Suspended);
            }
            // Nobody draws decorations for a window that fills the widget;
            // floating ones keep their own title bars to be dragged by.
            s.decoration_mode =
                Some(if kind == Kind::Main { DecorationMode::ServerSide } else { DecorationMode::ClientSide });
        });
        if toplevel.is_initial_configure_sent() {
            toplevel.send_pending_configure();
        }
    }

    fn configure_all(&mut self) {
        let ids: Vec<u64> = self.windows.iter().map(|w| w.id).collect();
        for id in ids {
            self.configure(id);
        }
    }

    pub fn set_size(&mut self, view: ViewId, w: i32, h: i32, scale: f64) {
        let size = Size::from((w.max(1), h.max(1)));
        let Some(v) = self.view_mut(view) else { return };
        let scale_changed = (scale - v.scale).abs() > 1e-6;
        if size == v.size && !scale_changed {
            return;
        }
        debug!("view {view} is {}x{} at scale {scale}", size.w, size.h);
        v.size = size;
        v.scale = scale;
        self.update_output();
        if scale_changed {
            let ids: Vec<u64> =
                self.windows.iter().map(|w| w.id).filter(|id| self.view_of(*id) == Some(view)).collect();
            for id in ids {
                self.send_scale(id);
            }
        }
        self.configure_all();
        self.release_held();
        self.redraw();
    }

    /// The host monitor's refresh rate (mHz) and physical size, so clients
    /// see the real DPI.
    /// The host monitor the widget is on: its logical size and refresh rate
    /// (mHz).
    pub fn set_monitor(&mut self, size: Size<i32, Logical>, refresh: i32) {
        self.monitor = Some((size, if refresh > 0 { refresh } else { 60_000 }));
        self.update_output();
    }

    pub fn set_host_popups(&mut self, view: ViewId, on: bool) {
        if let Some(v) = self.view_mut(view) {
            v.host_popups = on;
        }
        self.update_output();
    }

    /// Whether a surface's popups are host popups: its view's choice.
    fn host_popups_for(&self, surface: &WlSurface) -> bool {
        self.view_of_surface(surface).and_then(|v| self.view(v)).is_some_and(|v| v.host_popups)
    }

    /// The one output clients see. With host popups it is the host monitor,
    /// which clients size menus and `window.screen` by; otherwise the
    /// view, which is all a popup can use then. With several views, the
    /// focused one or the first decides.
    fn update_output(&mut self) {
        let Some(view) = self.focused_view.and_then(|v| self.view(v)).or(self.views.first()) else { return };
        let host_popups = self.views.iter().any(|v| v.host_popups);
        let logical = match self.monitor {
            Some((size, _)) if host_popups => size,
            _ => view.size,
        };
        let scale = view.scale;
        let mode = OutputMode {
            size: ((logical.w as f64 * scale).round() as i32, (logical.h as f64 * scale).round() as i32).into(),
            refresh: self.monitor.map(|(_, r)| r).unwrap_or(60_000),
        };
        if self.output.current_mode() == Some(mode) && self.output.current_scale().fractional_scale() == scale {
            return;
        }
        for m in self.output.modes() {
            if m != mode {
                self.output.delete_mode(m);
            }
        }
        let output_scale = if scale.fract() == 0.0 { Scale::Integer(scale as i32) } else { Scale::Fractional(scale) };
        self.output.change_current_state(Some(mode), None, Some(output_scale), None);
        self.output.set_preferred(mode);
    }

    /// `host` is the host keyboard's modifiers (see `take_modifiers`).
    pub fn set_focused(&mut self, view: ViewId, focused: bool, host: Option<ModifiersState>) {
        debug!("view {view} focus {focused}");
        if (!focused && self.focused_view != Some(view)) || self.view(view).is_none() {
            return;
        }
        // The host takes the keyboard from our window while a drag runs or
        // a popup holds a grab; the client keeps its focus until then.
        if !focused && (self.data_device.client_drag_active() || self.host_grab || self.hold_focus) {
            self.unfocus_pending = true;
            return;
        }
        self.unfocus_pending = false;
        self.focus_view(focused.then_some(view));
        self.keys_dirty = true;
        self.redraw();
        if focused && let Some(host) = host {
            self.take_modifiers(host);
        }
        self.update_keyboard_focus();
        self.configure_all();
    }

    /// The host closed a popup.
    pub(crate) fn popup_closed(&mut self, popup: u64) {
        if let Some(popup) = self.popup_ids.get(&popup).filter(|p| p.alive()) {
            popup.send_popup_done();
            self.closed.insert(popup.wl_surface().clone());
        }
    }

    /// Another view has the keyboard, or none. The host's popups of the
    /// program that had it go, which can cover other panes, and so does its
    /// popups' grab when another program has the keyboard now, or the host
    /// closed the popup: a program that keeps one would get what's typed
    /// elsewhere.
    fn focus_view(&mut self, view: Option<ViewId>) {
        if std::mem::replace(&mut self.focused_view, view) == view {
            return;
        }
        let stays = |state: &State, surface: &WlSurface| {
            view.is_some_and(|view| state.has_window_in(surface.client().as_ref(), view))
        };
        let left: Vec<u64> = self
            .popup_ids
            .iter()
            .filter(|(_, p)| p.alive() && self.hosted.contains(p.wl_surface()) && !stays(self, p.wl_surface()))
            .map(|(id, _)| *id)
            .collect();
        for popup in left {
            self.popup_closed(popup);
            self.push(Event::PopupGone { popup });
        }
        let grabbed = self.popup_grab.as_ref().filter(|grab| !grab.has_ended()).and_then(|grab| grab.current_grab());
        let ends = |surface: WlSurface| match view {
            Some(_) => !stays(self, &surface),
            None => self.closed.contains(&surface),
        };
        if !grabbed.is_some_and(ends) {
            return;
        }
        if let Some(mut grab) = self.popup_grab.take() {
            grab.ungrab(PopupUngrabStrategy::All);
        }
        self.release_menu_grabs();
    }

    /// Lets go of the keyboard and the pointer once the last menu that had
    /// them is gone, and gives the keyboard to the window that's to have it:
    /// what was chosen in the menu may have opened one.
    pub(crate) fn menus_cleaned_up(&mut self) {
        if self.popup_grab.take_if(|grab| grab.has_ended()).is_some() {
            self.release_menu_grabs();
            self.update_keyboard_focus();
        }
    }

    fn release_menu_grabs(&mut self) {
        let (keyboard, pointer) = (self.keyboard.clone(), self.pointer.clone());
        keyboard.unset_grab(self);
        if pointer.with_grab(|_, grab| grab.is::<PopupPointerGrab<State>>()) == Some(true) {
            let time = self.now();
            pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), time);
        }
    }

    /// Gives the client the host keyboard's locks and the modifier keys held
    /// down on it. A view that gets the keyboard didn't see those keys
    /// pressed: Ctrl+D closing the pane that had it leaves Ctrl held for the
    /// next one. The client with the keyboard hears of the change now, and
    /// one getting it hears of it then.
    pub fn take_modifiers(&mut self, host: ModifiersState) {
        let current = self.keyboard.modifier_state();
        let mods = ModifiersState {
            caps_lock: host.caps_lock,
            num_lock: host.num_lock,
            shift: host.shift,
            ctrl: host.ctrl,
            alt: host.alt,
            logo: host.logo,
            ..current
        };
        if mods == current || self.keyboard.set_modifier_state(mods) == 0 {
            return;
        }
        if let Some(focus) = self.keyboard.current_focus() {
            let (seat, mods) = (self.seat.clone(), self.keyboard.modifier_state());
            focus.modifiers(&seat, self, mods, SERIAL_COUNTER.next_serial());
        }
    }

    /// A focus loss held back while a drag, a grab or a move ran happens now.
    pub fn release_focus(&mut self) {
        if std::mem::take(&mut self.unfocus_pending) {
            self.focus_view(None);
            self.redraw();
            self.update_keyboard_focus();
            self.configure_all();
        }
    }

    /// The surface that should have keyboard focus: the focused view's key
    /// window, else its topmost window that isn't floating.
    fn focus_target(&self) -> Option<WlSurface> {
        let view = self.view(self.focused_view?)?;
        let layout = self.layout(view.id);
        let visible = |id: u64| layout.iter().any(|p| p.id == id);
        let id = match view.key_window.filter(|id| visible(*id)) {
            Some(id) => Some(id),
            None => layout.iter().rev().find(|p| p.kind != Kind::Floating).map(|p| p.id),
        }?;
        self.win(id)?.window.toplevel().map(|t| t.wl_surface().clone())
    }

    fn update_keyboard_focus(&mut self) {
        self.keys_dirty = true;
        let kb = self.keyboard.clone();
        if self.focused_view.is_none() {
            if kb.current_focus().is_some() {
                kb.set_focus(self, None, SERIAL_COUNTER.next_serial());
                // smithay only reports focus that moves to a surface
                let seat = self.seat.clone();
                SeatHandler::focus_changed(self, &seat, None);
            }
            return;
        }
        if kb.is_grabbed() {
            return;
        }
        let target = self.focus_target();
        if let Some(surface) = &target {
            let id = self.win_for_surface(surface).map(|w| w.id);
            if let Some(view) = self.focused_view.and_then(|v| self.view_mut(v)) {
                view.key_window = id;
            }
        }
        if kb.current_focus() != target {
            kb.set_focus(self, target, SERIAL_COUNTER.next_serial());
        }
    }

    /// Make a window its view's key window and put it on top.
    fn focus_window(&mut self, id: u64) {
        let Some(idx) = self.windows.iter().position(|w| w.id == id) else { return };
        let win = self.windows.remove(idx);
        self.windows.push(win);
        let Some(view) = self.view_of(id).and_then(|v| self.view_mut(v)) else { return };
        let previous = view.key_window.replace(id);
        if let Some(prev) = previous.filter(|p| *p != id) {
            self.configure(prev);
        }
        self.update_keyboard_focus();
        self.configure(id);
        self.redraw();
    }

    /// Show a main window (or the main window a dialog belongs to) in its
    /// view and focus it there.
    pub fn activate_window(&mut self, id: u64) {
        let Some(win) = self.win(id) else { return };
        let kind = self.kind(win);
        let root = self.root_of(id);
        if kind == Kind::Main || self.win(root).is_some_and(|r| self.kind(r) == Kind::Main) {
            let main = if kind == Kind::Main { id } else { root };
            if let Some(view) = self.view_of(main).and_then(|v| self.view_mut(v))
                && view.active != Some(main)
            {
                view.active = Some(main);
                self.configure(main);
                self.windows_changed();
            }
        }
        self.focus_window(id);
    }

    pub fn cycle(&mut self, view: ViewId, delta: i32) {
        let mains = self.mains(view);
        if mains.is_empty() {
            return;
        }
        let active = self.active(view);
        let at = active.and_then(|a| mains.iter().position(|m| *m == a)).unwrap_or(0) as i32;
        let next = (at + delta).rem_euclid(mains.len() as i32) as usize;
        self.activate_window(mains[next]);
    }

    /// Ask every window a view shows to close, as the window manager's close
    /// button would.
    pub fn close_view(&mut self, view: ViewId) {
        for win in self.windows.iter().filter(|w| self.view_of(w.id) == Some(view)) {
            if let Some(t) = win.window.toplevel() {
                t.send_close();
            }
        }
    }

    pub fn close_window(&mut self, id: u64) {
        if let Some(t) = self.win(id).and_then(|w| w.window.toplevel().cloned()) {
            t.send_close();
        }
    }

    fn on_map(&mut self, id: u64) {
        self.claim_by_app_id(id);
        self.take_claim(id);
        let Some(kind) = self.win(id).map(|w| self.kind(w)) else { return };
        let view = self.view_of(id);
        if let Some(win) = self.win_mut(id) {
            win.kind = kind;
        }
        let Some(win) = self.win(id) else { return };
        info!("window mapped: {:?} ({kind:?}) in view {view:?}", Self::app_id(&win.window));
        // The view it was configured for went before it drew.
        if view.and_then(|v| self.view(v)).is_none() {
            self.push(Event::Unshown);
        }
        match kind {
            Kind::Main => {
                if let Some(v) = view.and_then(|v| self.view_mut(v)) {
                    v.active = Some(id);
                }
                self.focus_window(id);
            }
            Kind::Dialog => {
                let root = self.root_of(id);
                if self.win(root).is_some_and(|r| self.kind(r) == Kind::Main)
                    && let Some(v) = view.and_then(|v| self.view_mut(v))
                {
                    v.active = Some(root);
                }
                self.focus_window(id);
            }
            Kind::Floating => {
                // Picture-in-picture shouldn't take the keyboard from the
                // window it came from.
                if Self::is_pip(&self.win(id).unwrap().window) {
                    self.configure(id);
                } else {
                    self.focus_window(id);
                }
            }
        }
        self.configure_all();
        self.windows_changed();
    }

    fn on_unmap(&mut self, id: u64) {
        if let Some(win) = self.win_mut(id) {
            win.mapped = false;
            win.pos = None;
        }
        self.forget_window(id);
        self.update_keyboard_focus();
        self.configure_all();
        self.windows_changed();
        self.redraw();
    }

    /// A window may be of another kind now, as one of a fixed size, like a
    /// splash screen, that isn't any more, or one whose title turns out to
    /// be a picture-in-picture's. One that's a main window from now on is
    /// what its view shows, as it was in sight before.
    fn check_kind(&mut self, id: u64) {
        let Some(kind) = self.win(id).filter(|w| w.mapped).map(|w| self.kind(w)) else { return };
        let was = self.win_mut(id).map(|w| std::mem::replace(&mut w.kind, kind));
        let Some(view) = self.view_of(id).filter(|_| was != Some(kind)) else { return };
        if kind != Kind::Main {
            self.fix_active(view);
        } else if let Some(v) = self.view_mut(view) {
            v.active = Some(id);
        }
        self.update_keyboard_focus();
        self.configure_all();
        self.windows_changed();
        self.redraw();
    }

    /// A window was unmapped or destroyed: its view shows another and gives
    /// the keyboard to another.
    fn forget_window(&mut self, id: u64) {
        let ids: Vec<ViewId> = self.views.iter().map(|v| v.id).collect();
        for view in ids {
            if let Some(v) = self.view_mut(view)
                && v.key_window == Some(id)
            {
                v.key_window = None;
            }
            self.fix_active(view);
        }
    }

    /// Surfaces a view shows, which get frame callbacks once it has drawn.
    fn visible_roots(&self, view: ViewId) -> Vec<WlSurface> {
        let mut out = Vec::new();
        for placed in self.layout(view) {
            if let Some(t) = placed.window.toplevel() {
                let surface = t.wl_surface().clone();
                for (popup, _) in PopupManager::popups_for_surface(&surface) {
                    out.push(popup.wl_surface().clone());
                }
                out.push(surface);
            }
        }
        if let CursorImageStatus::Surface(s) = &self.cursor {
            out.push(s.clone());
        }
        if let Some(icon) = self.data_device.drag_icon() {
            out.push(icon);
        }
        out
    }

    pub fn send_frames(&mut self, view: ViewId, time_ms: u32) {
        for root in self.visible_roots(view) {
            with_surface_tree_downward(
                &root,
                (),
                |_, _, _| TraversalAction::DoChildren(()),
                |_, states, _| {
                    for callback in states.cached_state.get::<SurfaceAttributes>().current().frame_callbacks.drain(..) {
                        callback.done(time_ms);
                    }
                },
                |_, _, _| true,
            );
        }
    }

    /// Takes the presentation feedback of what `view` showed in the frame it
    /// has just drawn, `frame` by its frame clock's counter, at `time`.
    pub fn take_feedback(&mut self, view: ViewId, frame: i64, time: i64) {
        let mut feedback = Vec::new();
        for root in self.visible_roots(view) {
            with_surface_tree_downward(
                &root,
                (),
                |_, _, _| TraversalAction::DoChildren(()),
                |_, states, _| {
                    let mut cached = states.cached_state.get::<PresentationFeedbackCachedState>();
                    feedback.append(&mut cached.current().callbacks);
                },
                |_, _, _| true,
            );
        }
        if !feedback.is_empty() {
            self.drawn.push(Drawn { view, frame, time, feedback });
            self.push_to(Some(view), Event::Presenting { frame });
        }
    }

    /// Tells clients when what `view` drew in frame `frame` was presented.
    /// With no time known, its frame time stands in.
    pub fn presented(&mut self, view: ViewId, frame: i64, timing: Timing) {
        let (mine, others): (Vec<Drawn>, Vec<Drawn>) =
            std::mem::take(&mut self.drawn).into_iter().partition(|d| d.view == view && d.frame == frame);
        self.drawn = others;
        for drawn in mine {
            self.tell_presented(drawn, timing);
        }
    }

    /// The view won't say when the frames it drew were presented, as when
    /// it won't draw again: each has its frame time.
    pub fn frames_lost(&mut self, view: ViewId) {
        let (mine, others): (Vec<Drawn>, Vec<Drawn>) =
            std::mem::take(&mut self.drawn).into_iter().partition(|d| d.view == view);
        self.drawn = others;
        for drawn in mine {
            self.tell_presented(drawn, Timing::Unknown);
        }
    }

    fn tell_presented(&mut self, drawn: Drawn, timing: Timing) {
        let monitor = self.monitor.map_or(60_000, |(_, refresh)| refresh).max(1);
        let fallback = 1_000_000_000_000 / monitor as i64;
        let (time, refresh, vsync) = match timing {
            Timing::At { time, refresh, vsync } => (time, refresh * 1000, vsync),
            Timing::Unknown => (drawn.time, 0, false),
        };
        let refresh = if refresh > 0 { refresh } else { fallback };
        let time = Duration::from_micros(time.max(0) as u64);
        // Counted in refresh intervals, so it keeps step with the time.
        let seq = (time.as_nanos() / refresh as u128) as u64;
        let kind = if vsync { wp_presentation_feedback::Kind::Vsync } else { wp_presentation_feedback::Kind::empty() };
        let refresh = Refresh::fixed(Duration::from_nanos(refresh as u64));
        for callback in drawn.feedback {
            callback.presented(&self.output, time, refresh, seq, kind);
        }
    }

    /// The view's widget was mapped or unmapped. Nothing it shows can be
    /// seen while it isn't, so their feedback is discarded.
    pub fn set_mapped(&mut self, view: ViewId, mapped: bool) {
        if let Some(v) = self.view_mut(view) {
            v.mapped = mapped;
            v.awaiting = None;
        }
        self.redraw();
        if !mapped {
            self.frames_lost(view);
            for root in self.visible_roots(view) {
                discard_feedback(&root);
            }
        }
    }

    /// A keeper's viewer went, and nothing shows the windows until another
    /// comes. What the viewer held lets go: its popups, a drag, the
    /// pointer and the keyboard. The windows are told they're suspended,
    /// and no buffer is read meanwhile.
    pub fn viewer_gone(&mut self) {
        let time = self.now();
        for popup in self.popup_ids.values().filter(|p| p.alive()) {
            popup.send_popup_done();
        }
        self.host_grab = false;
        self.hold_focus = false;
        if self.data_device.client_drag_active() {
            data_device::drag_ended(self, false);
        }
        data_device::drop_leave(self);
        self.release_unheld_buttons(|_| Some(false), time);
        let views: Vec<ViewId> = self.views.iter().map(|v| v.id).collect();
        for view in views {
            self.pointer_leave(view, time);
            self.set_host_popups(view, false);
            self.set_mapped(view, false);
        }
        self.unfocus_pending = false;
        self.focused_view = None;
        self.update_keyboard_focus();
        self.suspended = true;
        self.configure_all();
        self.set_shown(false);
    }

    /// A viewer came: it's told all it shows, the selections the programs
    /// hold, and whether one keeps the desktop awake. It shows each view
    /// again by adding it.
    pub fn viewer_came(&mut self) {
        self.suspended = false;
        self.constrained = None;
        self.set_shown(true);
        self.configure_all();
        self.windows_changed();
        self.shortcuts_changed(None);
        self.cursor_changed();
        for (target, mimes) in data_control::held(self) {
            self.push(Event::ClientSelection { target, mimes, again: true });
        }
        self.inhibitors.retain(|s| s.is_alive());
        if !self.inhibitors.is_empty() {
            self.push(Event::IdleInhibit(true));
        }
    }

    /// Frame callbacks for what the views would show, while no viewer
    /// draws them: a program waiting for one doesn't wait for good.
    pub fn trickle(&mut self) {
        let time = self.now();
        let views: Vec<ViewId> = self.views.iter().map(|v| v.id).collect();
        for view in views {
            self.send_frames(view, time);
        }
    }

    /// Whether a mapped view shows the surface, or the window or popup it's
    /// part of.
    fn shown(&self, surface: &WlSurface) -> bool {
        let mut root = surface.clone();
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        self.views.iter().filter(|v| v.mapped).any(|v| self.visible_roots(v.id).contains(&root))
    }

    // ---- keyboard shortcuts inhibitors

    /// The inhibitors on the surfaces of the windows a view shows.
    fn inhibitors_of(&self, view: ViewId) -> Vec<KeyboardShortcutsInhibitor> {
        let mut found = Vec::new();
        for win in self.windows.iter().filter(|w| self.view_of(w.id) == Some(view)) {
            win.window.with_surfaces(|surface, _| {
                if let Some(inhibitor) = self.seat.keyboard_shortcuts_inhibitor_for_surface(surface) {
                    found.push(inhibitor);
                }
            });
        }
        found
    }

    /// Whether a program in `view` asks for every key, Insulr's shortcuts
    /// too, whether it has them yet or not.
    pub fn shortcuts_asked(&self, view: ViewId) -> bool {
        !self.inhibitors_of(view).is_empty()
    }

    /// Whether the window that has the keyboard in `view` has every key.
    pub fn shortcuts_inhibited(&self, view: ViewId) -> bool {
        let focused = match self.focused_view == Some(view) {
            true => self.keyboard.current_focus(),
            false => None,
        };
        let key = self.key_window(view).and_then(|id| self.win(id)?.window.toplevel().map(|t| t.wl_surface().clone()));
        let Some(surface) = focused.or(key) else { return false };
        let mut root = surface;
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if let Some(popup) = self.popups.find_popup(&root)
            && let Ok(toplevel) = find_popup_root_surface(&popup)
        {
            root = toplevel;
        }
        self.seat.keyboard_shortcuts_inhibitor_for_surface(&root).is_some_and(|i| i.is_active())
    }

    /// Whether `view` lets its programs have every key when they ask, as
    /// `allow_shortcuts` last said.
    pub fn shortcuts_allowed(&self, view: ViewId) -> Option<bool> {
        self.view(view)?.shortcuts
    }

    /// Lets the programs in `view` have every key, those that ask and those
    /// that will, or takes them back.
    pub fn allow_shortcuts(&mut self, view: ViewId, allow: bool) {
        if let Some(v) = self.view_mut(view) {
            v.shortcuts = Some(allow);
        }
        self.sync_inhibitors(view);
    }

    fn sync_inhibitors(&mut self, view: ViewId) {
        let allow = self.shortcuts_allowed(view) == Some(true);
        for inhibitor in self.inhibitors_of(view) {
            match (allow, inhibitor.is_active()) {
                (true, false) => inhibitor.activate(),
                (false, true) => inhibitor.inactivate(),
                _ => {}
            }
        }
        self.shortcuts_changed(Some(view));
    }

    /// A commit's buffer has an acquire point that has now signaled.
    pub fn acquired(&mut self, client: &Client) {
        let dh = self.dh.clone();
        if let Some(data) = client.get_data::<ClientState>() {
            data.compositor_state.blocker_cleared(self, &dh);
        }
    }

    /// The windows a view shows.
    pub fn window_infos(&self, view: ViewId) -> Vec<proto::Window> {
        let active = self.active(view);
        self.windows
            .iter()
            .filter(|w| w.mapped && self.view_of(w.id) == Some(view))
            .map(|w| proto::Window {
                id: w.id,
                title: Self::title(&w.window),
                app_id: Self::app_id(&w.window),
                main: self.kind(w) == Kind::Main,
                shown: active == Some(w.id),
                sandbox: w
                    .window
                    .toplevel()
                    .and_then(|t| t.wl_surface().client())
                    .and_then(|c| c.get_data::<ClientState>()?.sandbox.as_deref().cloned()),
                created: w.created_at,
                asked_for: w.asked_for,
            })
            .collect()
    }

    /// What a view shows, for the host to name it by.
    pub fn view_info(&self, view: ViewId) -> proto::ViewInfo {
        let (title, app_id) = self
            .named(view)
            .and_then(|w| self.win(w))
            .map(|w| (Self::title(&w.window), Self::app_id(&w.window)))
            .unwrap_or_default();
        proto::ViewInfo {
            windows: self.window_infos(view),
            title,
            app_id,
            fullscreen: self.wants_fullscreen(view),
            others: self.window_counts(view).1,
        }
    }

    /// How the host's keys stand for a view's programs.
    pub fn shortcuts(&self, view: ViewId) -> proto::Shortcuts {
        proto::Shortcuts {
            asked: self.shortcuts_asked(view),
            inhibited: self.shortcuts_inhibited(view),
            allowed: self.shortcuts_allowed(view),
        }
    }

    /// Tells the views what changed since they were last told: their
    /// windows, how their keys stand, and what they draw. Whoever drives
    /// the state calls this before it hands the events over.
    pub fn flush(&mut self) {
        self.check_constraint();
        let views: Vec<ViewId> = self.views.iter().map(|v| v.id).collect();
        if std::mem::take(&mut self.windows_dirty) {
            for view in &views {
                let info = self.view_info(*view);
                self.push_to(Some(*view), Event::Windows(info));
            }
        }
        let told = std::mem::take(&mut self.shortcuts_told);
        if std::mem::take(&mut self.keys_dirty) || !told.is_empty() {
            for view in &views {
                let now = self.shortcuts(*view);
                let asked = told.contains(&None) || told.contains(&Some(*view));
                let Some(v) = self.view_mut(*view) else { continue };
                if asked || v.told != Some(now) {
                    v.told = Some(now);
                    self.push_to(Some(*view), Event::Shortcuts(now));
                }
            }
        }
        self.flush_scene();
    }

    /// Whether a window a view shows asked to be fullscreen.
    pub fn wants_fullscreen(&self, view: ViewId) -> bool {
        let layout = self.layout(view);
        self.windows.iter().any(|w| w.mapped && w.fullscreen && layout.iter().any(|p| p.id == w.id))
    }

    /// The fullscreen window a view shows.
    pub fn fullscreen_window(&self, view: ViewId) -> Option<ToplevelSurface> {
        let layout = self.layout(view);
        let win = self.windows.iter().find(|w| w.mapped && w.fullscreen && layout.iter().any(|p| p.id == w.id))?;
        win.window.toplevel().cloned()
    }

    // ---- input. GTK's event controllers call these, with positions in the
    // view the event came from.

    pub fn pointer_motion(&mut self, view: ViewId, pos: Point<f64, Logical>, time: u32) {
        self.pointer_view = Some(view);
        self.pointer_pos = Some(pos);
        if self.data_device.client_drag_active() {
            return;
        }
        if let Some(op) = &self.op {
            match *op {
                Op::Move { id, start, origin } => {
                    let delta = pos - start;
                    let new = origin + Point::from((delta.x.round() as i32, delta.y.round() as i32));
                    if let Some(win) = self.win_mut(id) {
                        win.pos = Some(new);
                    }
                    self.redraw();
                }
                Op::Resize { id, edges, start, geo } => self.resize_to(id, edges, start, geo, pos),
            }
            return;
        }
        let hit = self.hit(view, pos);
        let on_bar = matches!(hit, Some(Hit::Bar { .. }));
        if on_bar != self.over_bar {
            self.over_bar = on_bar;
            if on_bar {
                self.cursor = CursorImageStatus::default_named();
                self.cursor_changed();
            }
        }
        let under = match hit {
            Some(Hit::Surface(surface, origin)) => Some((surface, origin)),
            _ => None,
        };
        // The host sends no motion while it holds the pointer still, but
        // GTK can make some up.
        if self.pointer_locked() {
            return;
        }
        let pointer = self.pointer.clone();
        pointer.motion(self, under, &MotionEvent { location: pos, serial: SERIAL_COUNTER.next_serial(), time });
        pointer.frame(self);
    }

    pub fn pointer_leave(&mut self, view: ViewId, time: u32) {
        // already in another view
        if self.pointer_view != Some(view) {
            return;
        }
        self.pointer_pos = None;
        if self.op.is_some() {
            return;
        }
        let pointer = self.pointer.clone();
        let location = pointer.current_location();
        pointer.motion(self, None, &MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time });
        pointer.frame(self);
    }

    /// `button` is a Linux input event code.
    pub fn pointer_button(&mut self, button: u32, pressed: bool, time: u32) {
        let serial = SERIAL_COUNTER.next_serial();
        if !pressed && self.swallowed.remove(&button) {
            if self.swallowed.is_empty() && self.pressed.is_empty() {
                self.end_op();
            }
            return;
        }
        let view = self.pointer_view;
        if pressed && self.op.is_none() && !self.pointer.is_grabbed() {
            // our title bars: drag to move, the close button to close
            if let Some(Hit::Bar { id, close }) = view.zip(self.pointer_pos).and_then(|(v, p)| self.hit(v, p)) {
                self.swallowed.insert(button);
                self.focus_window(id);
                if close {
                    self.close_window(id);
                } else if let (Some(start), Some(origin)) = (self.pointer_pos, self.placed_loc(id)) {
                    self.op = Some(Op::Move { id, start, origin });
                }
                return;
            }
        }
        if pressed {
            if !self.pressed.contains(&button) {
                self.pressed.push(button);
            }
        } else {
            self.pressed.retain(|b| *b != button);
        }
        if !pressed && self.op.is_some() && self.pressed.is_empty() {
            self.end_op();
        }
        if pressed && self.op.is_none() && !self.pointer.is_grabbed() {
            // click to focus, and raise floating windows and dialogs
            let hit = view.zip(self.pointer_pos).and_then(|(v, p)| self.surface_under(v, p));
            if let Some(id) = hit.and_then(|(s, _)| self.win_owning(&s).map(|w| w.id))
                && (view.and_then(|v| self.key_window(v)) != Some(id) || self.windows.last().map(|w| w.id) != Some(id))
            {
                self.focus_window(id);
            }
        }
        let pointer = self.pointer.clone();
        let state = if pressed { ButtonState::Pressed } else { ButtonState::Released };
        pointer.button(self, &ButtonEvent { button, state, serial, time });
        pointer.frame(self);
    }

    /// Releases the buttons `held` (see `button_held`) says are no longer
    /// held. A release that went to another widget, or to none, would leave
    /// the pointer grabbed by the surface first clicked, so that no other
    /// window, in this view or another, got pointer input again.
    pub fn release_unheld_buttons(&mut self, held: impl Fn(u32) -> Option<bool>, time: u32) {
        let gone: Vec<u32> =
            self.pressed.iter().chain(&self.swallowed).copied().filter(|b| held(*b) == Some(false)).collect();
        for button in gone {
            debug!("button {button:#x} was released out of sight");
            self.pointer_button(button, false, time);
        }
    }

    /// Wheel: `dx`/`dy` in notches (fractions for high-resolution wheels).
    /// Touchpad: surface pixels, with `stop` at the end of a scroll.
    pub fn pointer_axis(&mut self, dx: f64, dy: f64, wheel: bool, stop: bool, time: u32) {
        let mut frame = AxisFrame::new(time).source(if wheel { AxisSource::Wheel } else { AxisSource::Finger });
        if wheel {
            if dx != 0.0 {
                frame = frame.value(Axis::Horizontal, dx * 15.0).v120(Axis::Horizontal, (dx * 120.0).round() as i32);
            }
            if dy != 0.0 {
                frame = frame.value(Axis::Vertical, dy * 15.0).v120(Axis::Vertical, (dy * 120.0).round() as i32);
            }
        } else if stop {
            frame = frame.stop(Axis::Horizontal).stop(Axis::Vertical);
        } else {
            if dx != 0.0 {
                frame = frame.value(Axis::Horizontal, dx);
            }
            if dy != 0.0 {
                frame = frame.value(Axis::Vertical, dy);
            }
        }
        let pointer = self.pointer.clone();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    pub fn swipe(&mut self, phase: proto::GesturePhase, fingers: u32, delta: (f64, f64), time: u32) {
        let pointer = self.pointer.clone();
        let serial = SERIAL_COUNTER.next_serial();
        match phase {
            proto::GesturePhase::Begin => {
                pointer.gesture_swipe_begin(self, &GestureSwipeBeginEvent { serial, time, fingers })
            }
            proto::GesturePhase::Update => {
                pointer.gesture_swipe_update(self, &GestureSwipeUpdateEvent { time, delta: Point::from(delta) })
            }
            proto::GesturePhase::End | proto::GesturePhase::Cancel => pointer.gesture_swipe_end(
                self,
                &GestureSwipeEndEvent { serial, time, cancelled: phase == proto::GesturePhase::Cancel },
            ),
        }
        pointer.frame(self);
    }

    pub fn pinch(
        &mut self,
        phase: proto::GesturePhase,
        fingers: u32,
        delta: (f64, f64),
        scale: f64,
        rotation: f64,
        time: u32,
    ) {
        let pointer = self.pointer.clone();
        let serial = SERIAL_COUNTER.next_serial();
        match phase {
            proto::GesturePhase::Begin => {
                pointer.gesture_pinch_begin(self, &GesturePinchBeginEvent { serial, time, fingers })
            }
            proto::GesturePhase::Update => pointer.gesture_pinch_update(
                self,
                &GesturePinchUpdateEvent { time, delta: Point::from(delta), scale, rotation },
            ),
            proto::GesturePhase::End | proto::GesturePhase::Cancel => pointer.gesture_pinch_end(
                self,
                &GesturePinchEndEvent { serial, time, cancelled: phase == proto::GesturePhase::Cancel },
            ),
        }
        pointer.frame(self);
    }

    pub fn hold(&mut self, phase: proto::GesturePhase, fingers: u32, time: u32) {
        let pointer = self.pointer.clone();
        let serial = SERIAL_COUNTER.next_serial();
        match phase {
            proto::GesturePhase::Begin => {
                pointer.gesture_hold_begin(self, &GestureHoldBeginEvent { serial, time, fingers })
            }
            proto::GesturePhase::Update => {}
            proto::GesturePhase::End | proto::GesturePhase::Cancel => pointer.gesture_hold_end(
                self,
                &GestureHoldEndEvent { serial, time, cancelled: phase == proto::GesturePhase::Cancel },
            ),
        }
        pointer.frame(self);
    }

    pub fn touch_down(&mut self, view: ViewId, slot: u32, pos: Point<f64, Logical>, time: u32) {
        let under = self.surface_under(view, pos);
        if let Some(id) = under.as_ref().and_then(|(s, _)| self.win_owning(s).map(|w| w.id))
            && self.key_window(view) != Some(id)
        {
            self.focus_window(id);
        }
        let touch = self.touch.clone();
        let serial = SERIAL_COUNTER.next_serial();
        touch.down(self, under, &DownEvent { slot: TouchSlot::from(Some(slot)), location: pos, serial, time });
    }

    pub fn touch_motion(&mut self, view: ViewId, slot: u32, pos: Point<f64, Logical>, time: u32) {
        let under = self.surface_under(view, pos);
        let touch = self.touch.clone();
        touch.motion(self, under, &TouchMotionEvent { slot: TouchSlot::from(Some(slot)), location: pos, time });
    }

    pub fn touch_up(&mut self, slot: u32, time: u32) {
        let touch = self.touch.clone();
        let serial = SERIAL_COUNTER.next_serial();
        touch.up(self, &UpEvent { slot: TouchSlot::from(Some(slot)), serial, time });
    }

    pub fn touch_frame(&mut self) {
        let touch = self.touch.clone();
        touch.frame(self);
    }

    pub fn touch_cancel(&mut self) {
        let touch = self.touch.clone();
        touch.cancel(self);
    }

    /// `keycode` is an xkb keycode (evdev + 8), which is what GDK reports on
    /// Wayland and X11. `layout` is the host's active layout for the key.
    pub fn key(&mut self, keycode: u32, pressed: bool, layout: Option<u32>, time: u32) {
        if self.focused_view.is_some() && self.keyboard.current_focus().is_none() {
            self.update_keyboard_focus();
        }
        let kb = self.keyboard.clone();
        if let Some(layout) = layout {
            let current = kb.with_xkb_state(self, |ctx| ctx.xkb().lock().unwrap().active_layout().0);
            if current != layout {
                kb.with_xkb_state(self, |mut ctx| ctx.set_layout(Layout(layout)));
            }
        }
        let state = if pressed { KeyState::Pressed } else { KeyState::Released };
        let serial = SERIAL_COUNTER.next_serial();
        kb.input::<(), _>(self, keycode.into(), state, serial, time, |_, _, _| FilterResult::Forward);
    }

    // ---- pointer constraints, which the host's do the work of

    /// The lock or confinement a client asks for that applies now: on the
    /// surface under the pointer, in the view that has the keyboard.
    fn wanted_constraint(&self) -> Option<Constrained> {
        use smithay::wayland::compositor::RectangleKind;
        self.pointer_constraints_state.as_ref()?;
        let view = self.focused_view.filter(|v| self.pointer_view == Some(*v))?;
        let surface = self.pointer.current_focus()?;
        let (lock, rects, hint) = with_pointer_constraint(&surface, &self.pointer, |constraint| {
            let constraint = constraint?;
            let (lock, hint) = match &*constraint {
                PointerConstraint::Locked(locked) => (true, locked.cursor_position_hint()),
                PointerConstraint::Confined(_) => (false, None),
            };
            let rects: Option<Vec<_>> = constraint
                .region()
                .map(|r| r.rects.iter().map(|(kind, rect)| (matches!(kind, RectangleKind::Add), *rect)).collect());
            Some((lock, rects, hint))
        })?;
        let origin = self.surface_origin(&surface)?;
        let size = with_renderer_surface_state(&surface, |rs| rs.surface_size()).flatten()?;
        // Only where the surface shows in the view.
        let shown = Rectangle::new(origin, size).intersection(Rectangle::from_size(self.view(view)?.size))?;
        let region = match rects {
            None => vec![(true, shown)],
            Some(rects) if rects.len() > limits::DAMAGE => vec![(true, shown)],
            Some(rects) => {
                let mut region: Vec<_> =
                    rects.into_iter().map(|(add, r)| (add, Rectangle::new(r.loc + origin, r.size))).collect();
                let far = 1 << 20;
                let (x, y, right, bottom) =
                    (shown.loc.x, shown.loc.y, shown.loc.x + shown.size.w, shown.loc.y + shown.size.h);
                region.extend([
                    (false, Rectangle::new((-far, -far).into(), (far + x, 2 * far).into())),
                    (false, Rectangle::new((right, -far).into(), (far, 2 * far).into())),
                    (false, Rectangle::new((-far, -far).into(), (2 * far, far + y).into())),
                    (false, Rectangle::new((-far, bottom).into(), (2 * far, far).into())),
                ]);
                region
            }
        };
        Some(Constrained { view, surface, lock, region, hint: hint.map(|h| h + origin.to_f64()) })
    }

    /// Asks the views for the host's lock or confinement that a client's
    /// constraint needs now, when that changed.
    pub fn check_constraint(&mut self) {
        let wanted = self.wanted_constraint();
        if wanted == self.constrained {
            return;
        }
        let before = std::mem::replace(&mut self.constrained, wanted.clone()).map(|c| c.view);
        let now = wanted.as_ref().map(|c| c.view);
        if let Some(view) = before.filter(|v| Some(*v) != now) {
            self.push_to(Some(view), Event::Constrain(None));
        }
        if let Some(wanted) = wanted {
            let rect = |r: &Rectangle<i32, Logical>| proto::Rect::new(r.loc.x, r.loc.y, r.size.w, r.size.h);
            let told = proto::Constrained {
                view: wanted.view,
                surface: self.surface_id(&wanted.surface),
                lock: wanted.lock,
                region: wanted.region.iter().map(|(add, r)| (*add, rect(r))).collect(),
                hint: wanted.hint.map(|h| (h.x, h.y)),
            };
            self.push_to(Some(wanted.view), Event::Constrain(Some(told)));
        }
    }

    /// The host's lock or confinement for a client's constraint on
    /// `surface` took effect, or stopped. A constraint for once only goes
    /// as it stops.
    pub fn pointer_held(&mut self, surface: &WlSurface, active: bool) {
        let pointer = self.pointer.clone();
        with_pointer_constraint(surface, &pointer, |constraint| {
            if let Some(constraint) = constraint {
                match (active, constraint.is_active()) {
                    (true, false) => constraint.activate(),
                    (false, true) => constraint.deactivate(),
                    _ => {}
                }
            }
        });
    }

    /// Whether the pointer is locked for the client under it, which then
    /// gets only relative motion.
    fn pointer_locked(&self) -> bool {
        let Some(surface) = self.pointer.current_focus() else { return false };
        with_pointer_constraint(&surface, &self.pointer, |c| {
            c.is_some_and(|c| c.is_active() && matches!(&*c, PointerConstraint::Locked(_)))
        })
    }

    /// The host's pointer moved by `delta` (`unaccel` before acceleration),
    /// at `utime` microseconds, while over `view`.
    pub fn relative_motion(
        &mut self,
        view: ViewId,
        delta: Point<f64, Logical>,
        unaccel: Point<f64, Logical>,
        utime: u64,
    ) {
        if self.relative_pointer_state.is_none() || self.pointer_view != Some(view) {
            return;
        }
        let focus = self.pointer_pos.and_then(|pos| self.surface_under(view, pos));
        let pointer = self.pointer.clone();
        pointer.relative_motion(self, focus, &RelativeMotionEvent { delta, delta_unaccel: unaccel, utime });
        pointer.frame(self);
    }

    // ---- client requested moves and resizes of floating windows

    fn start_op(&mut self, toplevel: &ToplevelSurface, serial: Serial, op: impl FnOnce(&Self, u64) -> Option<Op>) {
        let Some(id) = self.win_for_toplevel(toplevel) else { return };
        let Some(win) = self.win(id) else { return };
        debug!("move or resize for {:?}: grab {}", self.kind(win), self.pointer.has_grab(serial));
        if self.kind(win) == Kind::Main || win.fullscreen || !self.pointer.has_grab(serial) {
            return;
        }
        let Some(op) = op(self, id) else { return };
        // The pointer leaves the client for the duration, as with any
        // compositor-driven grab.
        let pointer = self.pointer.clone();
        let time = self.now();
        pointer.unset_grab(self, serial, time);
        let location = pointer.current_location();
        pointer.motion(self, None, &MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time });
        pointer.frame(self);
        self.op = Some(op);
    }

    fn end_op(&mut self) {
        let Some(op) = self.op.take() else { return };
        if let Op::Resize { id, .. } = op {
            let loc = self.placed_loc(id);
            if let Some(win) = self.win_mut(id) {
                win.anchor = None;
                win.pos = loc.or(win.pos);
            }
            if let Some(t) = self.win(id).and_then(|w| w.window.toplevel().cloned()) {
                t.with_pending_state(|s| s.states.unset(xdg_toplevel::State::Resizing));
            }
        }
        self.configure_all();
        self.redraw();
    }

    fn resize_to(
        &mut self,
        id: u64,
        edges: xdg_toplevel::ResizeEdge,
        start: Point<f64, Logical>,
        geo: Rectangle<i32, Logical>,
        pos: Point<f64, Logical>,
    ) {
        use xdg_toplevel::ResizeEdge as E;
        let Some(win) = self.win(id) else { return };
        let (min, max) = Self::size_limits(&win.window);
        let dx = (pos.x - start.x).round() as i32;
        let dy = (pos.y - start.y).round() as i32;
        let left = matches!(edges, E::Left | E::TopLeft | E::BottomLeft);
        let right = matches!(edges, E::Right | E::TopRight | E::BottomRight);
        let top = matches!(edges, E::Top | E::TopLeft | E::TopRight);
        let bottom = matches!(edges, E::Bottom | E::BottomLeft | E::BottomRight);
        let mut w = geo.size.w
            + if right {
                dx
            } else if left {
                -dx
            } else {
                0
            };
        let mut h = geo.size.h
            + if bottom {
                dy
            } else if top {
                -dy
            } else {
                0
            };
        let clamp = |v: i32, lo: i32, hi: i32| {
            let v = v.max(lo.max(1));
            if hi > 0 { v.min(hi) } else { v }
        };
        w = clamp(w, min.w, max.w);
        h = clamp(h, min.h, max.h);
        // The client may not take the size we ask for (picture-in-picture
        // keeps its aspect ratio), so the opposite corner is anchored and
        // the window placed from the size it actually has.
        let corner = Point::from((
            if left { geo.loc.x + geo.size.w } else { geo.loc.x },
            if top { geo.loc.y + geo.size.h } else { geo.loc.y },
        ));
        if let Some(win) = self.win_mut(id) {
            win.size = Some((w, h).into());
            win.anchor = Some((corner, left, top));
        }
        if let Some(t) = self.win(id).and_then(|w| w.window.toplevel().cloned()) {
            t.with_pending_state(|s| s.states.set(xdg_toplevel::State::Resizing));
        }
        self.configure(id);
        self.redraw();
    }

    // ---- selections from GTK

    pub fn set_host_selection(&mut self, target: Target, mimes: Vec<String>) {
        match target {
            Target::Clipboard => data_device::set_host_selection(self, mimes),
            Target::Primary => {
                let seat = self.seat.clone();
                data_control::next_primary(self);
                set_primary_selection(&self.dh, &seat, mimes.clone(), data_control::offered(self));
                data_control::primary_changed(self, true, Some(mimes));
            }
        }
    }

    pub fn request_client_selection(&mut self, target: Target, mime: String, fd: OwnedFd) {
        match target {
            Target::Clipboard => data_device::request_client_selection(self, mime, fd),
            Target::Primary => {
                use std::os::fd::AsFd;
                if let Some(source) = data_control::primary_source(self) {
                    source.send(mime, fd.as_fd());
                } else if let Err(e) = request_primary_client_selection(&self.seat, mime, fd) {
                    debug!("primary selection read failed: {e:?}");
                }
            }
        }
    }

    fn mark_output(&self, surface: &WlSurface) {
        let first = with_states(surface, |states| states.data_map.insert_if_missing(|| OutputEntered));
        if first {
            self.output.enter(surface);
            let scale = self.scale_for(surface);
            with_states(surface, |data| {
                send_surface_state(surface, data, scale.ceil() as i32, Transform::Normal);
                with_fractional_scale(data, |fs| fs.set_preferred_scale(scale));
            });
        }
    }

    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let kind = PopupKind::Xdg(popup.clone());
        let Ok(root) = find_popup_root_surface(&kind) else { return };
        let Some(win) = self.win_for_surface(&root) else { return };
        let geo_origin = self.placed_loc(win.id).unwrap_or_default();
        let Some(size) = self.view_of(win.id).and_then(|v| self.view(v)).map(|v| v.size) else { return };
        let mut target = Rectangle::from_size(size);
        target.loc -= geo_origin;
        target.loc -= get_popup_toplevel_coords(&kind);
        popup.with_pending_state(|s| {
            s.geometry = s.positioner.get_unconstrained_geometry(target);
        });
    }

    /// Configure a popup at the place the host gave it, relative to its
    /// parent's window geometry.
    pub fn place_popup(&mut self, popup: &PopupSurface, geometry: Rectangle<i32, Logical>, token: Option<u32>) {
        self.hosted.insert(popup.wl_surface().clone());
        popup.with_pending_state(|s| s.geometry = geometry);
        match token {
            Some(token) => {
                popup.send_repositioned(token);
            }
            None => {
                let _ = popup.send_configure();
            }
        }
        self.redraw();
    }

    /// Place a popup inside the widget, when the host can't show it.
    pub fn place_popup_locally(&mut self, popup: &PopupSurface, token: Option<u32>) {
        self.hosted.remove(popup.wl_surface());
        self.unconstrain_popup(popup);
        match token {
            Some(token) => {
                popup.send_repositioned(token);
            }
            None => {
                let _ = popup.send_configure();
            }
        }
        self.redraw();
    }

    /// Whether a host popup with a grab is open. The client keeps keyboard
    /// focus while one is.
    pub fn set_host_grab(&mut self, grab: bool) {
        self.host_grab = grab;
        if !grab {
            self.release_focus();
        }
    }

    /// The window geometry origin, in the widget, of a popup's parent
    /// toplevel; `None` when the parent is a popup or isn't shown.
    pub fn toplevel_origin(&self, surface: &WlSurface) -> Option<Point<i32, Logical>> {
        let win = self.win_for_surface(surface)?;
        self.placed_loc(win.id)
    }

    /// What a popup hangs from, for the host to hang its own from: a
    /// window that's shown, or another popup.
    pub(crate) fn popup_parent(&mut self, popup: &PopupSurface) -> Option<proto::PopupParent> {
        let parent = popup.get_parent_surface()?;
        if self.popups.find_popup(&parent).is_some() {
            return Some(proto::PopupParent::Popup(self.surface_id(&parent)));
        }
        let origin = self.toplevel_origin(&parent)?;
        Some(proto::PopupParent::Window { x: origin.x, y: origin.y })
    }

    /// A too-large dialog or floating window is asked to fit its view.
    fn fit(&mut self, id: u64) {
        let Some(size) = self.view_of(id).and_then(|v| self.view(v)).map(|v| v.size) else { return };
        let Some(win) = self.win(id) else { return };
        if self.kind(win) == Kind::Main || win.fullscreen || self.op.is_some() {
            return;
        }
        let geo = win.window.geometry().size;
        if (geo.w <= size.w && geo.h <= size.h) || win.clamped_for == Some((geo, size)) {
            return;
        }
        let fitted = Size::from((geo.w.min(size.w), geo.h.min(size.h)));
        if let Some(win) = self.win_mut(id) {
            win.clamped_for = Some((geo, size));
            win.size = Some(fitted);
        }
        self.configure(id);
    }
}

struct OutputEntered;

/// Tells a surface tree's clients that what they committed won't be seen.
fn discard_feedback(root: &WlSurface) {
    with_surface_tree_downward(
        root,
        (),
        |_, _, _| TraversalAction::DoChildren(()),
        |_, states, _| {
            let mut cached = states.cached_state.get::<PresentationFeedbackCachedState>();
            for callback in cached.current().callbacks.drain(..) {
                callback.discarded();
            }
        },
        |_, _, _| true,
    );
}

/// Holds back a commit until its buffer's acquire point has signaled.
struct Acquire(Arc<AtomicBool>);

impl smithay::wayland::compositor::Blocker for Acquire {
    fn state(&self) -> smithay::wayland::compositor::BlockerState {
        use smithay::wayland::compositor::BlockerState;
        if self.0.load(Ordering::SeqCst) { BlockerState::Released } else { BlockerState::Pending }
    }
}

/// Before a commit with a new buffer and an acquire point takes effect:
/// unless the point has signaled already, the commit waits for it, and
/// whoever drives the state watches for that (see `Work::Acquire`).
fn wait_for_acquire(state: &mut State, _dh: &DisplayHandle, surface: &WlSurface) {
    use smithay::backend::renderer::sync::Fence;
    let acquire = with_states(surface, |states| {
        let new_buffer = matches!(
            states.cached_state.get::<SurfaceAttributes>().pending().buffer,
            Some(BufferAssignment::NewBuffer(_))
        );
        let point = states.cached_state.get::<DrmSyncobjCachedState>().pending().acquire_point.clone();
        point.filter(|_| new_buffer)
    });
    let Some(point) = acquire.filter(|point| !point.is_signaled()) else { return };
    let Some(client) = surface.client() else { return };
    match point.eventfd() {
        Ok(fd) if limits::scarce(&fd) => {
            limits::refuse(&state.dh, Some(client), "too many files are open to wait for another buffer");
        }
        Ok(fd) => {
            tracing::trace!("a commit waits for its acquire point");
            let signal = Arc::new(AtomicBool::new(false));
            add_blocker(surface, Acquire(signal.clone()));
            state.work.push(Work::Acquire { fd, signal, client });
        }
        Err(e) => warn!("can't wait for an acquire point: {e}"),
    }
}

// ---- protocol handlers

impl BufferHandler for State {
    fn buffer_destroyed(&mut self, buffer: &WlBuffer) {
        self.planes_gone(buffer);
    }
}

impl CompositorHandler for State {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn new_surface(&mut self, surface: &WlSurface) {
        limits::add_surface(&self.dh, surface);
        add_pre_commit_hook::<Self, _>(surface, limits::check_buffer);
        add_pre_commit_hook::<Self, _>(surface, wait_for_acquire);
    }

    fn new_subsurface(&mut self, surface: &WlSurface, _parent: &WlSurface) {
        if limits::too_deep(surface) {
            limits::refuse(&self.dh, surface.client(), "subsurfaces lie in each other without end");
        }
    }

    fn destroyed(&mut self, surface: &WlSurface) {
        limits::surface_gone(surface);
        self.surface_gone(surface);
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.mark_output(surface);
        let feedback = with_states(surface, |states| {
            !states.cached_state.get::<PresentationFeedbackCachedState>().current().callbacks.is_empty()
        });
        if feedback && !self.shown(surface) {
            discard_feedback(surface);
        }
        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            if let Some(win) = self.win_for_surface(&root) {
                win.window.on_commit();
            }
        }
        if let Some(id) = self.win_for_surface(surface).map(|w| w.id) {
            let toplevel = self.win(id).and_then(|w| w.window.toplevel().cloned()).unwrap();
            if !toplevel.is_initial_configure_sent() {
                self.claim_by_app_id(id);
                let view = self.view_of(id).and_then(|v| self.view(v)).map(ViewState::sized);
                if view == Some(true) {
                    self.configure(id);
                    toplevel.send_configure();
                } else if view == Some(false) {
                    // Told to fill a view of no size yet, Chromium takes
                    // its window as empty and stops itself: the window
                    // waits for the size the view is about to have.
                    if let Some(win) = self.win_mut(id) {
                        win.held = true;
                    }
                } else {
                    // No view shows the compositor: the window waits for
                    // one, which whoever adopted its client can make.
                    if let Some(win) = self.win_mut(id) {
                        win.held = true;
                    }
                    self.push(Event::Unshown);
                }
            } else {
                let has_buffer = with_renderer_surface_state(surface, |rs| rs.buffer().is_some()).unwrap_or(false);
                let mapped = self.win(id).is_some_and(|w| w.mapped);
                if has_buffer && !mapped {
                    let client = surface.client();
                    let asked_for = self.asked_for(client.as_ref());
                    if let Some(data) = client.as_ref().and_then(|c| c.get_data::<ClientState>()) {
                        data.opened.lock().unwrap().get_or_insert_with(Instant::now);
                    }
                    if let Some(win) = self.win_mut(id) {
                        win.mapped = true;
                        win.asked_for = asked_for;
                        win.mapped_at = Some(Instant::now());
                    }
                    self.on_map(id);
                } else if !has_buffer && mapped {
                    self.on_unmap(id);
                } else if has_buffer {
                    self.check_kind(id);
                    self.fit(id);
                }
            }
        }
        self.popups.commit(surface);
        if let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface) {
            let host_popups = self.host_popups_for(surface);
            if popup.is_initial_configure_sent() {
                if host_popups {
                    let id = self.surface_id(surface);
                    let (positioner, geo, bbox) = crate::scene::popup_shape(&popup);
                    self.push(Event::PopupCommit { popup: id, positioner, geo, bbox });
                }
            } else if host_popups && self.may_reach_out(surface.client().as_ref()) {
                // Configured once the host has placed it.
                let grab = self.grab_requested.remove(surface);
                let view = self.view_of_surface(surface);
                let id = self.surface_id(surface);
                let parent = self.popup_parent(&popup);
                let (positioner, geo, bbox) = crate::scene::popup_shape(&popup);
                self.popup_ids.insert(id, popup);
                self.push_to(view, Event::PopupMap { popup: id, parent, positioner, geo, bbox, grab });
            } else {
                self.unconstrain_popup(&popup);
                let _ = popup.send_configure();
                let id = self.surface_id(surface);
                self.popup_ids.insert(id, popup);
            }
        }
        if matches!(&self.cursor, CursorImageStatus::Surface(s) if s == surface) {
            self.cursor_changed();
        }
        data_device::icon_committed(self, surface);
        self.redraw();
    }
}

impl ShmHandler for State {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl XdgShellHandler for State {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        let client = surface.wl_surface().client();
        let own = |t: &&ToplevelSurface| t.wl_surface().client() == client;
        if self.xdg_shell_state.toplevel_surfaces().iter().filter(own).count() > limits::WINDOWS {
            limits::refuse(&self.dh, client, "it has too many windows");
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        let view = self.home_view(client.as_ref()).unwrap_or_default();
        self.windows.push(Win {
            id,
            window: Window::new_wayland_window(surface),
            view,
            created: Instant::now(),
            created_at: crate::scene::monotonic_micros(),
            mapped: false,
            mapped_at: None,
            kind: Kind::Main,
            asked_for: false,
            claimed: false,
            held: false,
            pos: None,
            size: None,
            anchor: None,
            clamped_for: None,
            fullscreen: false,
            modal: false,
        });
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let Some(id) = self.win_for_toplevel(&surface) else { return };
        let was_mapped = self.win(id).is_some_and(|w| w.mapped);
        self.windows.retain(|w| w.id != id);
        self.forget_window(id);
        if let Some(Op::Move { id: op, .. } | Op::Resize { id: op, .. }) = self.op
            && op == id
        {
            self.op = None;
        }
        self.inhibitors.retain(|s| s.is_alive());
        self.kde_modes.retain(|s, _| s.is_alive());
        if was_mapped {
            self.update_keyboard_focus();
            self.configure_all();
        }
        self.windows_changed();
        self.redraw();
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        let hangs = |popup: &WlSurface| {
            with_states(popup, |s| s.data_map.get::<XdgPopupSurfaceData>()?.lock().unwrap().parent.clone())
        };
        if std::iter::successors(surface.get_parent_surface(), hangs).nth(limits::DEPTH).is_some() {
            // Those that hang from it, or it from itself, now hang from
            // nothing: what looks for a popup's window would go round.
            with_states(surface.wl_surface(), |s| {
                if let Some(data) = s.data_map.get::<XdgPopupSurfaceData>() {
                    data.lock().unwrap().parent = None;
                }
            });
            limits::refuse(&self.dh, surface.wl_surface().client(), "popups hang from each other without end");
            return;
        }
        let client = surface.wl_surface().client();
        let own = |p: &&PopupSurface| p.wl_surface().client() == client;
        if self.xdg_shell_state.popup_surfaces().iter().filter(own).count() > limits::WINDOWS {
            limits::refuse(&self.dh, client, "it has too many popups");
            return;
        }
        let parent = surface.get_parent_surface();
        if parent.is_some_and(|p| self.host_popups_for(&p)) {
            surface.with_pending_state(|s| s.geometry = positioner.get_geometry());
        } else {
            self.unconstrain_popup(&surface);
        }
        if let Err(e) = self.popups.track_popup(PopupKind::Xdg(surface)) {
            warn!("popup not tracked: {e:?}");
        }
    }

    fn popup_destroyed(&mut self, surface: PopupSurface) {
        self.grab_requested.remove(surface.wl_surface());
        self.hosted.remove(surface.wl_surface());
        self.closed.remove(surface.wl_surface());
        let id = self.surface_id(surface.wl_surface());
        self.popup_ids.remove(&id);
        self.carried.remove(&id);
        self.push(Event::PopupGone { popup: id });
        self.redraw();
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        surface.with_pending_state(|s| s.positioner = positioner);
        if self.host_popups_for(surface.wl_surface()) {
            let view = self.view_of_surface(surface.wl_surface());
            let id = self.surface_id(surface.wl_surface());
            let (positioner, _, _) = crate::scene::popup_shape(&surface);
            self.push_to(view, Event::PopupReposition { popup: id, positioner, token });
        } else {
            self.unconstrain_popup(&surface);
            surface.send_repositioned(token);
        }
    }

    fn grab(&mut self, surface: PopupSurface, seat: WlSeat, serial: Serial) {
        if !self.at_hand(surface.wl_surface().client().as_ref()) {
            debug!("popup grab refused: the program isn't being used");
            surface.send_popup_done();
            return;
        }
        if !surface.is_initial_configure_sent() {
            self.grab_requested.insert(surface.wl_surface().clone());
        }
        let Some(seat) = Seat::<State>::from_resource(&seat) else { return };
        // What opened a menu can open one below it too, as the pointer
        // resting there does. smithay tells the grabs of the two apart by
        // their serials, and ends both with the first of one serial.
        let serial = match seat.get_keyboard().is_some_and(|keyboard| keyboard.has_grab(serial)) {
            true => SERIAL_COUNTER.next_serial(),
            false => serial,
        };
        let kind = PopupKind::Xdg(surface);
        let Ok(root) = find_popup_root_surface(&kind) else { return };
        let mut grab = match self.popups.grab_popup(root, kind, &seat, serial) {
            Ok(grab) => grab,
            Err(e) => {
                debug!("popup grab refused: {e:?}");
                return;
            }
        };
        if let Some(keyboard) = seat.get_keyboard() {
            if keyboard.is_grabbed()
                && !(keyboard.has_grab(serial) || keyboard.has_grab(grab.previous_serial().unwrap_or(serial)))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }
        if let Some(pointer) = seat.get_pointer() {
            if pointer.is_grabbed()
                && !(pointer.has_grab(serial)
                    || pointer.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
        self.popup_grab = Some(grab);
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: WlSeat, serial: Serial) {
        let start = self.pointer.current_location();
        self.start_op(&surface, serial, |state, id| {
            let origin = state.placed_loc(id)?;
            Some(Op::Move { id, start, origin })
        });
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        _seat: WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        let start = self.pointer.current_location();
        self.start_op(&surface, serial, |state, id| {
            let loc = state.placed_loc(id)?;
            let size = state.win(id)?.window.geometry().size;
            Some(Op::Resize { id, edges, start, geo: Rectangle::new(loc, size) })
        });
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        // Main windows are always maximized; the others stay as they are.
        if let Some(id) = self.win_for_toplevel(&surface) {
            self.configure(id);
        }
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        self.maximize_request(surface);
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<WlOutput>) {
        let Some(id) = self.win_for_toplevel(&surface) else { return };
        let may = self.may_fill_the_screen(surface.wl_surface().client().as_ref());
        if let Some(win) = self.win_mut(id) {
            win.fullscreen |= may;
        }
        self.windows_changed();
        self.configure(id);
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
        self.redraw();
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        let Some(id) = self.win_for_toplevel(&surface) else { return };
        if let Some(win) = self.win_mut(id) {
            win.fullscreen = false;
        }
        self.windows_changed();
        self.configure(id);
        if surface.is_initial_configure_sent() {
            surface.send_configure();
        }
        self.redraw();
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.win_for_toplevel(&surface) {
            self.check_kind(id);
        }
        self.windows_changed();
        self.redraw();
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        // given after the window's first commit
        if surface.is_initial_configure_sent()
            && let Some(id) = self.win_for_toplevel(&surface)
        {
            self.claim_by_app_id(id);
        }
        self.windows_changed();
    }

    fn parent_changed(&mut self, surface: ToplevelSurface) {
        // GTK often sets the parent after the first commit, so a dialog can
        // start out looking like a main window.
        let Some(id) = self.win_for_toplevel(&surface) else { return };
        // It now shows in its parent's view.
        let own = self.win(id).map(|w| w.view);
        if let Some(own) = own
            && self.active(own) == Some(id)
            && self.win(id).is_some_and(|w| self.kind(w) != Kind::Main)
        {
            if let Some(v) = self.view_mut(own) {
                v.active = None;
            }
            self.fix_active(own);
            let root = self.root_of(id);
            if root != id
                && self.win(root).is_some_and(|w| self.kind(w) == Kind::Main)
                && let Some(v) = self.view_of(root).and_then(|v| self.view_mut(v))
            {
                v.active = Some(root);
            }
        }
        self.check_kind(id);
        self.configure_all();
        self.update_keyboard_focus();
        self.windows_changed();
        self.redraw();
    }
}

impl SeatHandler for State {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<State> {
        &mut self.seat_state
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursor = image;
        self.cursor_changed();
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let client = focused.and_then(|s| self.dh.get_client(s.id()).ok());
        data_control::focus_changed(self, seat, client.clone());
        data_device::focus_changed(self, client);
        text_input::focus_changed(self, focused.cloned());
    }
}

impl TabletSeatHandler for State {}

impl SelectionHandler for State {
    type SelectionUserData = data_control::Offered;

    fn new_selection(&mut self, target: SelectionTarget, source: Option<SelectionSource>, _seat: Seat<Self>) {
        if target != SelectionTarget::Primary {
            return;
        }
        data_control::next_primary(self);
        let mimes = source.map(|source| source.mime_types());
        let mimes = mimes.map(|mimes| mimes.into_iter().take(limits::TYPES).collect::<Vec<_>>());
        data_control::primary_changed(self, false, mimes.clone());
        match mimes {
            Some(mimes) => self.push_last(Event::ClientSelection { target: Target::Primary, mimes, again: false }),
            None => self.push(Event::ClientSelectionGone { target: Target::Primary }),
        }
    }

    fn send_selection(
        &mut self,
        target: SelectionTarget,
        mime: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        offer: &data_control::Offered,
    ) {
        if target != SelectionTarget::Primary {
            return;
        }
        if !data_control::may_read(self, offer) {
            debug!("primary selection refused: it changed since it was offered");
            return;
        }
        // What smithay offers for us is the host's, or a source set through
        // data control.
        use std::os::fd::AsFd;
        match data_control::primary_source(self) {
            Some(source) => source.send(mime, fd.as_fd()),
            None => self.push(Event::ReadHostSelection { target: Target::Primary, mime, fd: Fd(fd) }),
        }
    }
}

impl PrimarySelectionHandler for State {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

impl OutputHandler for State {}

impl XdgDecorationHandler for State {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        if let Some(id) = self.win_for_toplevel(&toplevel) {
            self.configure(id);
        } else {
            toplevel.with_pending_state(|s| s.decoration_mode = Some(DecorationMode::ServerSide));
        }
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: DecorationMode) {
        XdgDecorationHandler::new_decoration(self, toplevel);
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        XdgDecorationHandler::new_decoration(self, toplevel);
    }
}

impl KdeDecorationHandler for State {
    fn kde_decoration_state(&self) -> &KdeDecorationState {
        &self.kde_decoration_state
    }

    fn new_decoration(&mut self, surface: &WlSurface, _decoration: &OrgKdeKwinServerDecoration) {
        // the default mode we announce is server-side
        self.kde_modes.insert(surface.clone(), true);
        self.redraw();
    }

    fn request_mode(
        &mut self,
        surface: &WlSurface,
        decoration: &OrgKdeKwinServerDecoration,
        mode: WEnum<KdeSurfaceMode>,
    ) {
        if let WEnum::Value(mode) = mode {
            decoration.mode(mode);
            self.kde_modes.insert(surface.clone(), mode == KdeSurfaceMode::Server);
            self.redraw();
        }
    }

    fn release(&mut self, _decoration: &OrgKdeKwinServerDecoration, surface: &WlSurface) {
        self.kde_modes.remove(surface);
        self.redraw();
    }
}

impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        use smithay::backend::allocator::Buffer;
        let format = dmabuf.format();
        let size = dmabuf.size();
        let offered = |&(c, m): &(u32, u64)| c == format.code as u32 && m == u64::from(format.modifier);
        // Most clients are disconnected by it, with an error that doesn't
        // say why.
        let refused = if limits::too_large(size.w, size.h, 0) {
            "it's larger than any window needs"
        } else if dmabuf.handles().any(|fd| limits::scarce(&fd)) {
            "too many files are open"
        } else if !self.dmabuf_formats.iter().any(offered) {
            "its format wasn't offered"
        } else {
            let _ = notifier.successful::<State>();
            return;
        };
        let client = notifier.client();
        let data = client.as_ref().and_then(|c| c.get_data::<ClientState>());
        if data.is_some_and(|data| !data.refused.swap(true, Ordering::Relaxed)) {
            warn!("refusing a dmabuf of {}x{}, {:?} {:?}: {refused}", size.w, size.h, format.code, format.modifier);
        }
        notifier.failed();
    }
}

impl FractionalScaleHandler for State {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        let scale = self.scale_for(&surface);
        with_states(&surface, |data| with_fractional_scale(data, |fs| fs.set_preferred_scale(scale)));
    }
}

impl XdgActivationHandler for State {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.activation_state
    }

    fn request_activation(&mut self, token: XdgActivationToken, data: XdgActivationTokenData, surface: WlSurface) {
        let Some(id) = self.win_for_surface(&surface).map(|w| w.id) else { return };
        // One for a view that has stopped waiting for it, which waited only
        // for its token: no other view asked for it either.
        if let Some(at) = self.unwanted_tokens.iter().position(|(t, _)| *t == token) {
            self.unwanted_tokens.remove(at);
            self.activation_state.remove_token(&token);
            debug!("window {id} came too late for its token; closing it");
            return self.close_window(id);
        }
        // A window opened for a view that asked for one (see `claim_window`)
        // goes to it. Browsers pass the token they were started with on to
        // the instance already running, which activates its new window with
        // it before mapping it.
        if let Some(at) = self.claims.iter().position(|c| c.token == token) {
            let claim = self.claims.remove(at);
            self.activation_state.remove_token(&token);
            let new = self.win(id).is_some_and(|w| w.created >= claim.at);
            if new && self.view(claim.view).is_some() {
                debug!("window {id} goes to view {}, which asked for it", claim.view);
                if self.win(id).is_some_and(|w| w.mapped) {
                    self.move_window(id, claim.view);
                } else if let Some(win) = self.win_mut(id) {
                    win.view = claim.view;
                    self.send_scale(id);
                    self.configure(id);
                    // The view it was in till now may have no size, which
                    // it was waiting for.
                    self.release_held();
                }
                if let Some(win) = self.win_mut(id) {
                    win.claimed = true;
                }
            }
            if self.win(id).is_some_and(|w| w.mapped) {
                self.activate_window(id);
            }
            return;
        }
        if data.timestamp.elapsed().as_secs() >= 10 {
            return;
        }
        if self.win(id).is_some_and(|w| w.mapped) {
            self.activate_window(id);
            self.wants_attention(id, &data);
        }
    }
}

impl IdleInhibitHandler for State {
    fn inhibit(&mut self, surface: WlSurface) {
        let was_empty = self.inhibitors.is_empty();
        self.inhibitors.insert(surface);
        if was_empty {
            self.push(Event::IdleInhibit(true));
        }
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.inhibitors.remove(&surface);
        self.inhibitors.retain(|s| s.is_alive());
        if self.inhibitors.is_empty() {
            self.push(Event::IdleInhibit(false));
        }
    }
}

impl KeyboardShortcutsInhibitHandler for State {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.shortcuts_inhibit_state
    }

    // Insulr's shortcuts come first unless the view says a program may
    // have them (see `allow_shortcuts`), as the host asks the person.
    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        let view = self.view_of_surface(inhibitor.wl_surface());
        let app_id = self.win_owning(inhibitor.wl_surface()).map(|w| Self::app_id(&w.window)).unwrap_or_default();
        info!("{app_id:?} asks for every key, in view {view:?}");
        if view.and_then(|v| self.shortcuts_allowed(v)) == Some(true) {
            inhibitor.activate();
        }
        self.shortcuts_changed(view);
    }

    fn inhibitor_destroyed(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        let view = self.view_of_surface(inhibitor.wl_surface());
        self.shortcuts_changed(view);
    }
}

// As smithay's, but not for programs in a sandbox (see
// `security::privileged`).
impl GlobalDispatch<ZwpKeyboardShortcutsInhibitManagerV1, ()> for State {
    fn bind(
        state: &mut State,
        dh: &DisplayHandle,
        client: &Client,
        resource: New<ZwpKeyboardShortcutsInhibitManagerV1>,
        data: &(),
        data_init: &mut DataInit<'_, State>,
    ) {
        <KeyboardShortcutsInhibitState as GlobalDispatch<ZwpKeyboardShortcutsInhibitManagerV1, (), State>>::bind(
            state, dh, client, resource, data, data_init,
        );
    }

    fn can_view(client: Client, _data: &()) -> bool {
        security::privileged(&client)
    }
}

impl PointerConstraintsHandler for State {
    // It applies once the pointer is over the surface in a view with the
    // keyboard (see `check_constraint`), when the host's does.
    fn new_constraint(&mut self, _surface: &WlSurface, _pointer: &PointerHandle<Self>) {}

    // Read as the host's lock is asked for, and passed on with it.
    fn cursor_position_hint(
        &mut self,
        _surface: &WlSurface,
        _pointer: &PointerHandle<Self>,
        _location: Point<f64, Logical>,
    ) {
    }
}

impl DrmSyncobjHandler for State {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.syncobj_state.as_mut()
    }
}

delegate_seat!(State);
delegate_primary_selection!(State);
delegate_output!(State);
delegate_viewporter!(State);
delegate_xdg_decoration!(State);
delegate_kde_decoration!(State);
delegate_dmabuf!(State);
delegate_fractional_scale!(State);
delegate_cursor_shape!(State);
delegate_xdg_activation!(State);
delegate_single_pixel_buffer!(State);
delegate_idle_inhibit!(State);
delegate_pointer_gestures!(State);
delegate_presentation!(State);
delegate_drm_syncobj!(State);
delegate_pointer_constraints!(State);
delegate_relative_pointer!(State);
smithay::reexports::wayland_server::delegate_dispatch!(State: [
    ZwpKeyboardShortcutsInhibitManagerV1: ()
] => KeyboardShortcutsInhibitState);
smithay::reexports::wayland_server::delegate_dispatch!(State: [
    smithay::reexports::wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::server::zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1:
        smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorUserData
] => KeyboardShortcutsInhibitState);

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::os::unix::net::UnixStream;
    use std::rc::Rc;
    use std::sync::{Arc, mpsc};
    use std::time::{Duration, Instant};

    use smithay::reexports::wayland_server::Display;

    use super::{ClientState, Kind, OPENING, State, client_of};
    use crate::proto::{Call, Event, Rect, Reply, Request, Target, ViewId, button_held};
    use crate::testing::{self, Do, Done, Ended};
    use crate::{Options, Server, reactor};

    #[test]
    fn a_release_out_of_sight_ends_the_click_grab() {
        let display = Display::<State>::new().unwrap();
        let mut state = State::new(&display.handle(), None, (500, 25)).unwrap();
        // the right button's release never arrives
        state.pointer_button(0x111, true, 0);
        state.pointer_button(0x110, true, 1);
        state.pointer_button(0x110, false, 2);
        assert!(state.pointer.is_grabbed());
        state.release_unheld_buttons(|b| button_held(0, b, true), 3);
        assert!(!state.pointer.is_grabbed());
        assert!(state.pressed.is_empty());
    }

    // A view added before its widget was laid out has no size yet, and a
    // window that fills it waits for one rather than being told 1x1.
    #[test]
    fn a_window_waits_for_its_views_size() {
        let server = Server::new(Options::default()).unwrap();
        server.set_sink(|_, _| {});
        server.request(Request::AddView { view: 1, width: 0, height: 0, scale: 1.0 });
        server.request(Request::Mapped { view: 1, mapped: true });
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(ours, Some(1));
        let (steps, asked) = mpsc::channel();
        let done = testing::run(theirs, asked);
        steps.send(Do::SayConfigured).unwrap();
        let until = Instant::now() + Duration::from_millis(300);
        while Instant::now() < until {
            reactor::current().turn(Some(Duration::from_millis(5)));
            assert!(done.try_recv().is_err(), "configured before the view had a size");
        }
        server.request(Request::Size { view: 1, width: 300, height: 200, scale: 1.0 });
        assert_eq!(testing::wait(&done, &|| {}), Done::Configured { size: (300, 200) });
        server.shutdown();
    }

    // A program's new window is the first view's until its token says whose
    // it is. When the first view is in a tab that hasn't been shown, that
    // view's having no size mustn't keep the window from the other.
    #[test]
    fn a_window_asked_for_doesnt_wait_for_another_views_size() {
        let server = Server::new(Options::default()).unwrap();
        server.set_sink(|_, _| {});
        server.request(Request::AddView { view: 1, width: 0, height: 0, scale: 1.0 });
        server.request(Request::AddView { view: 2, width: 300, height: 200, scale: 1.0 });
        let Reply::Claimed(token) = server.call(Call::Claim { view: 2, app_id: None, only_token: true }) else {
            panic!("no token");
        };
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(ours, None);
        let (steps, asked) = mpsc::channel();
        let done = testing::run_with(theirs, asked, Some(token));
        steps.send(Do::SayConfigured).unwrap();
        assert_eq!(testing::wait(&done, &|| {}), Done::Configured { size: (300, 200) });
        server.shutdown();
    }

    // A program that activates its own window asks for attention, which its
    // view is told. It isn't when that's how the window opens, when the
    // person has just clicked there or when a program was just started for
    // the view, which may have handed this one a link. While no viewer
    // shows the view, the next one is told.
    #[test]
    fn a_program_that_activates_its_window_asks_for_attention() {
        let server = Server::new(Options::default()).unwrap();
        let told = Rc::new(Cell::new(0));
        let count = told.clone();
        server.set_sink(move |view, event| {
            if matches!(event, Event::Attention) {
                assert_eq!(view, Some(1));
                count.set(count.get() + 1);
            }
        });
        let add = |view| server.request(Request::AddView { view, width: 300, height: 200, scale: 1.0 });
        add(1);
        add(2);
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(ours, Some(1));
        let (steps, asked) = mpsc::channel();
        let done = testing::run(theirs, asked);
        steps.send(Do::Draw).unwrap();
        assert_eq!(testing::wait(&done, &|| {}), Done::Drawn);
        let asks = || {
            steps.send(Do::Activate).unwrap();
            assert_eq!(testing::wait(&done, &|| {}), Done::Activated);
            told.take()
        };
        // As if what happened so far was long ago.
        let later = || {
            server.with_state(|state| {
                for win in &mut state.windows {
                    win.mapped_at = win.mapped_at.and_then(|at| at.checked_sub(OPENING));
                }
                for view in &mut state.views {
                    (view.used, view.started, view.asked) = (None, None, None);
                }
            })
        };

        assert_eq!(asks(), 0, "its window has just opened");
        later();
        assert_eq!(asks(), 1);
        assert_eq!(asks(), 0, "it has just asked");
        later();
        for pressed in [true, false] {
            let click = Request::Button {
                view: 1,
                popup: None,
                at: Some((1.0, 1.0)),
                button: 0x110,
                pressed,
                time: 0,
                held: None,
            };
            server.request(click);
        }
        assert_eq!(asks(), 0, "it was just clicked");
        later();
        server.with_state(|state| state.started(1));
        assert_eq!(asks(), 0, "it may have been handed a link");
        later();
        server.call(Call::Claim { view: 2, app_id: None, only_token: true });
        server.with_state(|state| state.started(2));
        assert_eq!(asks(), 1, "what was started opens a window in the other view");

        later();
        server.with_state(|state| state.viewer_gone());
        assert_eq!(asks(), 0);
        server.with_state(|state| state.viewer_came());
        assert_eq!(told.take(), 0, "the viewer doesn't show the view yet");
        add(1);
        assert_eq!(told.take(), 1);
        add(1);
        assert_eq!(told.take(), 0, "it has been told");
        server.shutdown();
    }

    /// Two views whose popups are the host's, and what they're told.
    fn two_views() -> (Rc<Server>, Rc<RefCell<Vec<Event>>>) {
        let server = Server::new(Options::default()).unwrap();
        let told: Rc<RefCell<Vec<Event>>> = Rc::default();
        let sink = told.clone();
        server.set_sink(move |_, event| sink.borrow_mut().push(event));
        for view in [1, 2] {
            server.request(Request::AddView { view, width: 300, height: 200, scale: 1.0 });
            server.request(Request::Mapped { view, mapped: true });
            server.request(Request::HostPopups { view, on: true });
        }
        (server, told)
    }

    fn focus(server: &Rc<Server>, view: ViewId, focused: bool) {
        server.request(Request::Focus { view, focused, mods: None });
    }

    // A menu takes the keyboard: a program whose pane the person isn't in
    // could have what they type elsewhere.
    #[test]
    fn menus_are_for_the_program_in_use() {
        let (server, told) = two_views();
        let menus = || {
            let told = told.take();
            told.iter()
                .filter_map(|e| match e {
                    Event::PopupMap { popup, grab, .. } => Some((*popup, *grab)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, Some(1));
        let (open, asked) = mpsc::channel::<bool>();
        let (tell, dismissed) = mpsc::channel();
        let program = testing::start(ours, move |r| {
            let (_, window, _) = r.drawn();
            tell.send(0).unwrap();
            for open in asked {
                tell.send(if open { r.menu(&window) } else { r.dismissed() }).unwrap();
            }
        });
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, Some(2));
        let (leave, left) = mpsc::channel::<()>();
        let (tell, drawn) = mpsc::channel();
        let other = testing::start(ours, move |r| {
            r.drawn();
            tell.send(()).unwrap();
            let _ = left.recv();
        });
        testing::wait(&dismissed, &|| ());
        testing::wait(&drawn, &|| ());
        let step = |menu| {
            open.send(menu).unwrap();
            testing::wait(&dismissed, &|| ())
        };
        let typed_in = || server.with_state(|s| s.keyboard.current_focus().and_then(|f| s.view_of_surface(&f)));

        focus(&server, 2, true);
        menus();
        assert_eq!(step(true), 1, "the person is in the other view");
        assert_eq!(menus(), []);
        assert_eq!(typed_in(), Some(2));

        focus(&server, 1, true);
        assert_eq!(step(true), 1);
        let shown = menus();
        assert!(matches!(shown[..], [(_, true)]), "{shown:?}");
        assert_eq!(typed_in(), Some(1));

        // It keeps the menu that was dismissed.
        let rect = Rect::new(0, 0, 10, 10);
        server.request(Request::PopupPlaced { popup: shown[0].0, rect, token: None });
        focus(&server, 1, false);
        assert!(server.with_state(|s| s.keyboard.current_focus()).is_none());
        focus(&server, 2, true);
        assert!(told.borrow().iter().any(|e| matches!(e, Event::PopupGone { popup } if *popup == shown[0].0)));
        assert!(step(false) > 1);
        assert_eq!(typed_in(), Some(2));

        drop((open, leave));
        testing::ended(program);
        testing::ended(other);
        server.shutdown();
    }

    #[test]
    fn the_screen_is_filled_by_the_program_in_use() {
        let (server, _) = two_views();
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, Some(1));
        let (ask, asked) = mpsc::channel::<()>();
        let (tell, done) = mpsc::channel();
        let program = testing::start(ours, move |r| {
            r.drawn();
            tell.send(()).unwrap();
            for () in asked {
                // Another window doesn't make it one that has just started.
                let (_, _, window) = r.drawn();
                window.set_fullscreen(None);
                r.roundtrip();
                tell.send(()).unwrap();
            }
        });
        testing::wait(&done, &|| ());
        let fills = || {
            ask.send(()).unwrap();
            testing::wait(&done, &|| ());
            server.with_state(|s| s.windows.iter().max_by_key(|w| w.id).unwrap().fullscreen)
        };
        assert!(fills(), "it has just started");
        server.with_state(|s| {
            let client = client_of(&s.windows[0]).unwrap();
            let opened = &client.get_data::<ClientState>().unwrap().opened;
            *opened.lock().unwrap() = Instant::now().checked_sub(OPENING);
        });
        assert!(!fills());
        focus(&server, 1, true);
        assert!(fills());
        focus(&server, 1, false);
        assert!(!fills());
        server.with_state(|s| s.started(1));
        assert!(fills(), "it may have been asked to");
        drop(ask);
        testing::ended(program);
        server.shutdown();
    }

    // The host gives a new window a pane of its own, and that pane the
    // focus only when the window was asked for.
    #[test]
    fn a_window_says_whether_it_was_asked_for() {
        let (server, _) = two_views();
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, Some(1));
        let (ask, asked) = mpsc::channel::<()>();
        let (tell, done) = mpsc::channel();
        let program = testing::start(ours, move |r| {
            r.drawn();
            tell.send(()).unwrap();
            for () in asked {
                r.drawn();
                tell.send(()).unwrap();
            }
        });
        testing::wait(&done, &|| ());
        let another = || {
            ask.send(()).unwrap();
            testing::wait(&done, &|| ());
            server.with_state(|s| s.windows.last().is_some_and(|w| w.mapped && w.asked_for))
        };
        focus(&server, 2, true);
        assert!(!another());
        focus(&server, 1, true);
        assert!(another());
        focus(&server, 2, true);
        server.with_state(|s| s.started(1));
        assert!(another(), "it may have been handed a link");
        drop(ask);
        testing::ended(program);
        server.shutdown();
    }

    // What a sandbox puts in the clipboard is pasted into a terminal that
    // isn't in it.
    #[test]
    fn a_sandbox_copies_while_its_program_is_in_use() {
        let (server, told) = two_views();
        let copies = |sandboxed: bool| {
            told.take();
            let (ours, theirs) = UnixStream::pair().unwrap();
            match sandboxed {
                true => server.insert_sandboxed(theirs, &Arc::default(), Some(1), None),
                false => server.insert_client(theirs, Some(1)),
            }
            let ended = testing::ended(testing::start(ours, |r| {
                r.drawn();
                r.copy();
            }));
            assert_eq!(ended, Ended::Not);
            told.borrow().iter().any(|e| matches!(e, Event::ClientSelection { .. }))
        };
        focus(&server, 2, true);
        assert!(copies(false));
        assert!(!copies(true));
        focus(&server, 1, true);
        assert!(copies(true));
        server.shutdown();
    }

    // An offer is of what was there as it was made. What the person copies
    // later, in another pane, isn't for a program that kept one.
    #[test]
    fn an_old_offer_doesnt_read_what_is_copied_later() {
        let (server, told) = two_views();
        let copied = || {
            for target in [Target::Clipboard, Target::Primary] {
                server.request(Request::HostSelection { target, mimes: vec!["text/plain".into()] });
            }
        };
        let read = || {
            let read = told.take().iter().filter(|e| matches!(e, Event::ReadHostSelection { .. })).count();
            told.take();
            read
        };
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, Some(1));
        let ((go, wait), (tell, done)) = (mpsc::channel::<()>(), mpsc::channel());
        let program = testing::start(ours, move |r| {
            r.drawn();
            r.hear_of_selections();
            tell.send(()).unwrap();
            for () in wait {
                r.paste();
                tell.send(()).unwrap();
            }
        });
        testing::wait(&done, &|| {});
        focus(&server, 1, true);
        copied();
        let paste = || {
            go.send(()).unwrap();
            testing::wait(&done, &|| {});
            read()
        };
        assert_eq!(paste(), 2);
        copied();
        assert_eq!(paste(), 2, "it has the focus, and is about to hear of the change");
        focus(&server, 1, false);
        focus(&server, 2, true);
        assert_eq!(paste(), 2, "it was offered this");
        copied();
        assert_eq!(paste(), 0, "it wasn't offered this");
        drop(go);
        assert_eq!(testing::ended(program), Ended::Not);
        server.shutdown();
    }

    // A video plays on while no viewer shows it, and the next one keeps
    // the desktop awake for it.
    #[test]
    fn a_viewer_that_comes_is_told_to_stay_awake() {
        let (server, told) = two_views();
        let awake = || told.take().iter().filter(|e| matches!(e, Event::IdleInhibit(true))).count();
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, Some(1));
        let ((go, wait), (tell, done)) = (mpsc::channel::<()>(), mpsc::channel());
        let program = testing::start(ours, move |r| {
            let (window, ..) = r.window();
            r.stay_awake(&window);
            tell.send(()).unwrap();
            let _ = wait.recv();
        });
        testing::wait(&done, &|| {});
        assert_eq!(awake(), 1);
        server.with_state(|state| state.viewer_gone());
        server.with_state(|state| state.viewer_came());
        assert_eq!(awake(), 1);
        drop(go);
        assert_eq!(testing::ended(program), Ended::Not);
        server.shutdown();
    }

    // A program that closes its own menu, as after a choice in it, has the
    // keyboard in its window, or in one it opens then.
    #[test]
    fn the_keyboard_comes_back_from_a_menu_its_program_closes() {
        let (server, _) = two_views();
        focus(&server, 1, true);
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, Some(1));
        let ((go, wait), (tell, done)) = (mpsc::channel::<()>(), mpsc::channel());
        let program = testing::start(ours, move |r| {
            let (_, window, _) = r.drawn();
            let menu = r.open_menu(&window);
            tell.send(()).unwrap();
            wait.recv().unwrap();
            let below = r.open_submenu(&menu);
            tell.send(()).unwrap();
            wait.recv().unwrap();
            below.close();
            menu.close();
            r.roundtrip();
            tell.send(()).unwrap();
            wait.recv().unwrap();
            let menu = r.open_menu(&window);
            menu.close();
            r.drawn();
            tell.send(()).unwrap();
            let _ = wait.recv();
        });
        testing::wait(&done, &|| ());
        let newest = |s: &mut State| s.windows.iter().max_by_key(|w| w.id).unwrap().window.clone();
        let window = || server.with_state(|s| newest(s).toplevel().map(|t| t.wl_surface().clone()));
        let typed_in = || server.with_state(|s| s.keyboard.current_focus());
        let menu = typed_in();
        assert_ne!(menu, window(), "the menu has it");
        go.send(()).unwrap();
        testing::wait(&done, &|| ());
        assert!(typed_in() != window() && typed_in() != menu, "the menu below it has it");
        go.send(()).unwrap();
        testing::wait(&done, &|| ());
        assert_eq!(typed_in(), window());
        assert!(server.with_state(|s| !s.keyboard.is_grabbed() && !s.pointer.is_grabbed()));
        go.send(()).unwrap();
        testing::wait(&done, &|| ());
        assert_eq!(server.with_state(|s| s.windows.len()), 2);
        assert_eq!(typed_in(), window());
        drop(go);
        testing::ended(program);
        server.shutdown();
    }

    // As one that draws a splash screen first, in the same window.
    #[test]
    fn a_window_that_stops_being_of_a_fixed_size_fills_its_view() {
        let (server, _) = two_views();
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, Some(1));
        let ((go, wait), (tell, done)) = (mpsc::channel::<()>(), mpsc::channel());
        let program = testing::start(ours, move |r| {
            let (surface, _, window) = r.window();
            window.set_min_size(4, 4);
            window.set_max_size(4, 4);
            r.draw(&surface);
            tell.send(()).unwrap();
            wait.recv().unwrap();
            window.set_min_size(0, 0);
            window.set_max_size(0, 0);
            r.draw(&surface);
            tell.send(()).unwrap();
            let _ = wait.recv();
        });
        testing::wait(&done, &|| ());
        let shown = || server.with_state(|s| (s.active(1), s.layout(1).iter().map(|p| p.kind).collect::<Vec<_>>()));
        assert_eq!(shown(), (None, vec![Kind::Floating]));
        go.send(()).unwrap();
        testing::wait(&done, &|| ());
        let id = server.with_state(|s| s.windows[0].id);
        assert_eq!(shown(), (Some(id), vec![Kind::Main]));
        drop(go);
        testing::ended(program);
        server.shutdown();
    }

    // Beside a main window it's in sight, and stays so with its dialog.
    #[test]
    fn a_window_stays_in_sight_as_its_kind_changes() {
        let (server, _) = two_views();
        focus(&server, 1, true);
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, Some(1));
        let ((go, wait), (tell, done)) = (mpsc::channel::<()>(), mpsc::channel());
        let program = testing::start(ours, move |r| {
            r.drawn();
            let (surface, _, window) = r.window();
            window.set_title("Picture-in-picture".into());
            r.draw(&surface);
            let (dialog, _, over) = r.window();
            over.set_parent(Some(&window));
            r.draw(&dialog);
            tell.send(()).unwrap();
            wait.recv().unwrap();
            window.set_title("A video".into());
            for size in [0, 4] {
                window.set_min_size(size, size);
                window.set_max_size(size, size);
                r.draw(&surface);
                tell.send(()).unwrap();
                wait.recv().unwrap();
            }
        });
        let ids = || server.with_state(|s| s.windows.iter().map(|w| w.id).collect::<Vec<_>>());
        let shown = || server.with_state(|s| s.layout(1).iter().map(|p| (p.id, p.kind)).collect::<Vec<_>>());
        testing::wait(&done, &|| ());
        let mut all = ids();
        all.sort();
        let [first, window, dialog] = all[..] else { panic!("{all:?}") };
        assert_eq!(shown(), [(first, Kind::Main), (window, Kind::Floating), (dialog, Kind::Dialog)]);
        go.send(()).unwrap();
        testing::wait(&done, &|| ());
        assert_eq!(shown(), [(window, Kind::Main), (dialog, Kind::Dialog)]);
        go.send(()).unwrap();
        testing::wait(&done, &|| ());
        assert_eq!(shown(), [(first, Kind::Main), (window, Kind::Floating), (dialog, Kind::Dialog)]);
        assert_eq!(server.with_state(|s| s.key_window(1)), Some(dialog));
        go.send(()).unwrap();
        testing::ended(program);
        server.shutdown();
    }
}
