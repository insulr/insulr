//! What passes between a compositor and what shows it: [`Request`]s and
//! [`Call`]s in, [`Event`]s and [`Reply`]s out. Every one is plain data:
//! numbers that name views, windows, surfaces, popups and buffers, geometry,
//! text, and file descriptors where data crosses ([`Fd`]). In one process
//! they're handed over as they are; to a keeper they cross a socket (see
//! `wire`).
//!
//! What draws works from a scene. Each window, popup, cursor surface and
//! drag icon is a root, whose [`Tree`] is its surfaces as they were when
//! last committed. A [`Layout`] says where a view's roots go. A buffer is
//! announced once ([`Event::Buffer`]) and then named by its number, until
//! the viewer says it has finished with it ([`Request::Release`]).

use std::cell::RefCell;
use std::ffi::OsString;
use std::os::fd::OwnedFd;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Identifies a view of a compositor. No two views have the same one,
/// whichever process made them (see `AppView`).
pub type ViewId = u64;

/// A file descriptor in a message. Across a socket it travels beside the
/// message, which holds its place among those sent with it.
#[derive(Debug)]
pub struct Fd(pub OwnedFd);

thread_local! {
    /// Copies of the descriptors of the message being written, in the
    /// order met.
    static WRITING: RefCell<Option<Vec<OwnedFd>>> = const { RefCell::new(None) };
    /// Those that came with the message being read.
    static READING: RefCell<Option<Vec<Option<OwnedFd>>>> = const { RefCell::new(None) };
}

/// Runs `f`, which serializes a message, and returns with it copies of the
/// descriptors the message holds.
pub(crate) fn collecting<R>(f: impl FnOnce() -> R) -> (R, Vec<OwnedFd>) {
    WRITING.with(|w| *w.borrow_mut() = Some(Vec::new()));
    let result = f();
    let fds = WRITING.with(|w| w.borrow_mut().take()).unwrap_or_default();
    (result, fds)
}

/// Runs `f`, which deserializes a message that came with `fds`.
pub(crate) fn supplying<R>(fds: Vec<OwnedFd>, f: impl FnOnce() -> R) -> R {
    READING.with(|r| *r.borrow_mut() = Some(fds.into_iter().map(Some).collect()));
    let result = f();
    READING.with(|r| r.borrow_mut().take());
    result
}

impl Serialize for Fd {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let index = WRITING.with(|w| {
            let mut writing = w.borrow_mut();
            let fds = writing.as_mut().ok_or_else(|| "a descriptor can't be written here".to_string())?;
            fds.push(self.0.try_clone().map_err(|e| format!("a descriptor can't be copied: {e}"))?);
            Ok::<_, String>(fds.len() - 1)
        });
        serializer.serialize_u32(index.map_err(serde::ser::Error::custom)? as u32)
    }
}

impl<'de> Deserialize<'de> for Fd {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Fd, D::Error> {
        let index = u32::deserialize(deserializer)? as usize;
        let fd = READING.with(|r| r.borrow_mut().as_mut()?.get_mut(index)?.take());
        fd.map(Fd).ok_or_else(|| serde::de::Error::custom("a descriptor didn't come with the message"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }
}

/// Which host clipboard a selection belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    Clipboard,
    Primary,
}

/// The host keyboard's locks and the modifier keys held down on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Mods {
    pub caps_lock: bool,
    pub num_lock: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
}

/// GDK's modifier state during a pointer event, which says the buttons
/// held (see `button_held`), on a Wayland desktop or not. `except` is the
/// button the event itself presses or releases, which it doesn't answer
/// for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub mask: u32,
    pub wayland: bool,
    pub except: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GesturePhase {
    Begin,
    Update,
    End,
    Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TouchPhase {
    Down,
    Motion,
    Up,
    Cancel,
}

/// When a frame was presented, as the view's frame clock tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Timing {
    /// Not known, and it won't be: its frame time stands in.
    Unknown,
    /// At `time` (microseconds of `CLOCK_MONOTONIC`); `refresh` is the
    /// monitor's refresh interval in microseconds, 0 when not known, and
    /// `vsync` says the host reported the time.
    At { time: i64, refresh: i64, vsync: bool },
}

/// Drag and drop actions, as `wl_data_device_manager.dnd_action` has them.
pub mod action {
    pub const COPY: u32 = 1;
    pub const MOVE: u32 = 2;
    pub const ASK: u32 = 4;
}

/// What a security context says of the programs that connect through it.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sandbox {
    /// Such as `org.flatpak`.
    pub engine: Option<String>,
    /// The sandbox's own name for the program, such as Flatpak's app id.
    pub app_id: Option<String>,
    pub instance_id: Option<String>,
}

impl std::fmt::Display for Sandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let engine = self.engine.as_deref().unwrap_or("an unnamed engine");
        match &self.app_id {
            Some(app_id) => write!(f, "{engine} sandbox of {app_id}"),
            None => write!(f, "{engine} sandbox"),
        }
    }
}

/// A program to start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launch {
    pub argv: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
    pub cwd: Option<PathBuf>,
    /// It finds the compositor by `WAYLAND_DISPLAY` instead of being handed
    /// a connection.
    pub by_name: bool,
}

/// What a compositor is asked to do.
#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    // ---- views
    /// A view shows the compositor from now on.
    AddView {
        view: ViewId,
        width: i32,
        height: i32,
        scale: f64,
    },
    /// It stopped. Its windows go to another view, if there is one.
    RemoveView {
        view: ViewId,
    },
    Size {
        view: ViewId,
        width: i32,
        height: i32,
        scale: f64,
    },
    /// The view's widget was mapped or unmapped: what it shows can be seen
    /// or can't.
    Mapped {
        view: ViewId,
        mapped: bool,
    },
    /// Popups of the view's windows are shown as host popups, which can
    /// extend past it.
    HostPopups {
        view: ViewId,
        on: bool,
    },
    /// The host monitor the views are on: its logical size and refresh
    /// rate (mHz).
    Monitor {
        width: i32,
        height: i32,
        refresh: i32,
    },
    /// The view got or lost the host's keyboard focus.
    Focus {
        view: ViewId,
        focused: bool,
        mods: Option<Mods>,
    },
    /// The host is moving a view's widget and keeps the client focused
    /// meanwhile; `focused` is whether the view has focus as that ends.
    HoldFocus {
        hold: bool,
        focused: bool,
    },

    // ---- frames and buffers
    /// The view drew a frame, `frame` by its frame clock's counter, at
    /// `frame_time` (microseconds of `CLOCK_MONOTONIC`): frame callbacks
    /// go out with `time` (milliseconds).
    Frame {
        view: ViewId,
        time: u32,
        frame: i64,
        frame_time: i64,
    },
    /// When frame `frame` of the view was presented (see
    /// `Event::Presenting`).
    Presented {
        view: ViewId,
        frame: i64,
        timing: Timing,
    },
    /// The view's frame clock went, and with it the times of the frames
    /// it drew.
    FramesLost {
        view: ViewId,
    },
    /// The viewer has finished with these buffers: no frame it draws from
    /// now on shows them.
    Release {
        buffers: Vec<u64>,
    },

    // ---- windows
    DropClaims {
        view: ViewId,
    },
    /// Ask every window the view shows to close.
    CloseView {
        view: ViewId,
    },
    CloseWindow {
        window: u64,
    },
    /// Show a window in its view and give it the keyboard there.
    ActivateWindow {
        window: u64,
    },
    /// Show the view's next (`1`) or previous (`-1`) main window.
    Cycle {
        view: ViewId,
        delta: i32,
    },
    MoveWindow {
        window: u64,
        view: ViewId,
    },
    /// Leave fullscreen, as if the view's fullscreen window had asked.
    Unfullscreen {
        view: ViewId,
    },
    /// Lets the programs in the view have every key when they ask.
    AllowShortcuts {
        view: ViewId,
        allow: bool,
    },

    // ---- input. Positions are in the view's coordinates, or with `popup`
    // in those of that host popup's surface.
    Motion {
        view: ViewId,
        popup: Option<u64>,
        x: f64,
        y: f64,
        time: u32,
        held: Option<Held>,
    },
    /// The pointer came into a host popup: the buttons held now were
    /// pressed elsewhere, and GDK doesn't answer for them there.
    PopupEnter {
        popup: u64,
    },
    /// The pointer left the view. With `unless_pressed`, only when no
    /// button is held, as the client saw them.
    Leave {
        view: ViewId,
        time: u32,
        unless_pressed: bool,
    },
    /// `button` is a Linux input event code.
    Button {
        view: ViewId,
        popup: Option<u64>,
        at: Option<(f64, f64)>,
        button: u32,
        pressed: bool,
        time: u32,
        held: Option<Held>,
    },
    /// Wheel: `dx`/`dy` in notches. Touchpad: surface pixels, with `stop`
    /// at the end of a scroll.
    Axis {
        dx: f64,
        dy: f64,
        wheel: bool,
        stop: bool,
        time: u32,
    },
    Touch {
        view: ViewId,
        slot: u32,
        phase: TouchPhase,
        at: Option<(f64, f64)>,
        time: u32,
    },
    Swipe {
        phase: GesturePhase,
        fingers: u32,
        dx: f64,
        dy: f64,
        time: u32,
    },
    Pinch {
        phase: GesturePhase,
        fingers: u32,
        dx: f64,
        dy: f64,
        scale: f64,
        rotation: f64,
        time: u32,
    },
    HoldGesture {
        phase: GesturePhase,
        fingers: u32,
        time: u32,
    },
    /// `keycode` is an xkb keycode (evdev + 8); `layout` the host's active
    /// layout for the key. Without `time`, it's now by the compositor's
    /// clock. `mods` are taken first (see `Modifiers`).
    Key {
        keycode: u32,
        pressed: bool,
        layout: Option<u32>,
        time: Option<u32>,
        mods: Option<Mods>,
    },
    /// The host keyboard's modifiers, for keys the view didn't see pressed
    /// or released.
    Modifiers(Mods),
    /// The host's keymap, as xkb text.
    Keymap(String),
    /// Key repeat delay (ms) and rate (keys per second, 0 for none).
    Repeat {
        delay: i32,
        rate: i32,
    },
    /// The host's pointer moved by `delta` (`unaccel` before acceleration)
    /// at `utime` microseconds, while over the view.
    RelativeMotion {
        view: ViewId,
        delta: (f64, f64),
        unaccel: (f64, f64),
        utime: u64,
    },
    /// The host's lock or confinement for the constraint on `surface` took
    /// effect, or stopped (see `Event::Constrain`).
    PointerHeld {
        surface: u64,
        active: bool,
    },
    /// The host can lock and confine the pointer, and give its relative
    /// motion: clients are offered those.
    PointerConstraints {
        constraints: bool,
        relative: bool,
    },

    // ---- the host's input method
    ImCommit(String),
    /// `cursor` is a byte offset into `text`.
    ImPreedit {
        text: String,
        cursor: i32,
    },
    ImDelete {
        offset: i32,
        chars: i32,
    },

    // ---- popups
    /// The host placed a popup, at `rect` relative to its parent's window
    /// geometry; `token` answers a reposition request.
    PopupPlaced {
        popup: u64,
        rect: Rect,
        token: Option<u32>,
    },
    /// The host can't show the popup: it's placed inside the view.
    PopupLocal {
        popup: u64,
        token: Option<u32>,
    },
    /// The host dismissed the popup.
    PopupDone {
        popup: u64,
    },
    /// Whether a host popup holding a grab is open.
    HostGrab(bool),

    // ---- selections and drags
    /// The host's selection, offered to clients with these types.
    HostSelection {
        target: Target,
        mimes: Vec<String>,
    },
    /// The host reads a client's selection as `mime`, written to `fd`.
    ReadSelection {
        target: Target,
        mime: String,
        fd: Fd,
    },
    /// The same of the data a client drags.
    ReadDrag {
        mime: String,
        fd: Fd,
    },
    /// The host's drag of a client's data picked an action.
    DragAction(u32),
    DragDropped,
    /// It ended; `finished` is false when it was canceled.
    DragEnded {
        finished: bool,
    },
    /// A host drag came over the view.
    DropEnter {
        view: ViewId,
        mimes: Vec<String>,
        actions: u32,
        x: f64,
        y: f64,
    },
    DropMotion {
        x: f64,
        y: f64,
    },
    DropLeave,
    /// The user dropped over the view. The client takes it if it last
    /// said so (see `Event::DropStatus`).
    Drop,

    // ---- the rest
    /// The host found a handle for an export (see `Event::Export`).
    Exported {
        export: u64,
        handle: String,
    },
    /// Offer linux-dmabuf with the formats the viewer imports, allocated
    /// on `device` (a `dev_t`), with explicit sync through `node`, that
    /// device's render node, when it has timeline syncobjs.
    Dmabuf {
        device: u64,
        node: Option<PathBuf>,
        formats: Vec<(u32, u64)>,
    },
    /// Lets programs started from now on use X11, through `satellite`
    /// (xwayland-satellite), or not.
    X11 {
        satellite: Option<PathBuf>,
    },
    /// Take the connection of a program that started by itself.
    Adopt {
        stream: Fd,
        data_control: bool,
    },
    /// Close the connections of the programs that connected by themselves.
    HangUp,
    /// Stop the programs it started: SIGTERM, then SIGKILL two seconds
    /// later.
    Terminate,
}

/// What a compositor is asked that has an answer.
#[derive(Debug, Serialize, Deserialize)]
pub enum Call {
    /// Start a program as a client, for `view` (0 for none).
    Spawn { view: ViewId, launch: Launch },
    /// An activation token for a view waiting for a window (see
    /// `AppView::expect_window`).
    Claim { view: ViewId, app_id: Option<String>, only_token: bool },
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Reply {
    /// The program's process id, or why it didn't start.
    Spawned(Result<u32, String>),
    Claimed(String),
}

/// A window a client has open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    /// A parentless window that fills the view when shown.
    pub main: bool,
    /// The main window being shown.
    pub shown: bool,
    pub sandbox: Option<Sandbox>,
    /// When its program made it, in microseconds of `CLOCK_MONOTONIC`.
    pub created: u64,
    /// It opened while the person was using its program, or had just
    /// started it.
    pub asked_for: bool,
}

/// What a view shows, for the host to name it and list its windows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewInfo {
    /// The mapped windows it shows.
    pub windows: Vec<Window>,
    /// The title and app id of the window it's named after.
    pub title: String,
    pub app_id: String,
    /// A window it shows asked to be fullscreen.
    pub fullscreen: bool,
    /// How many mapped windows the other views show.
    pub others: usize,
}

/// How the host's keys stand for a view's programs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortcuts {
    /// A program asks for every key, whether it has them or not.
    pub asked: bool,
    /// The window with the keyboard has every key.
    pub inhibited: bool,
    /// What the host last allowed, `None` before it has.
    pub allowed: Option<bool>,
}

/// One surface of a tree, as last committed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub surface: u64,
    /// The buffer it shows (see `Event::Buffer`).
    pub buffer: u64,
    /// Where its top-left corner is from the root surface's origin.
    pub x: i32,
    pub y: i32,
    /// The part of the buffer shown, in surface coordinates: x, y, width,
    /// height.
    pub src: (f64, f64, f64, f64),
    /// The size it's drawn at.
    pub dst: (i32, i32),
    pub scale: i32,
    /// The buffer's transform, as `wl_output.transform` numbers them.
    pub transform: u8,
}

/// A root surface and its subsurfaces, bottom first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tree {
    pub nodes: Vec<Node>,
    /// The root surface's own size.
    pub size: Option<(i32, i32)>,
}

/// A window as a view draws it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed {
    pub window: u64,
    /// Its tree.
    pub root: u64,
    /// Where the root surface's origin goes in the view.
    pub x: i32,
    pub y: i32,
    /// Dim everything below it.
    pub dim: bool,
    /// The title bar to draw for it, when it asked for server-side
    /// decorations.
    pub bar: Option<Rect>,
    pub title: String,
    /// It has the keyboard, in the view that has focus.
    pub active: bool,
}

/// What a view draws: its windows bottom first, then the popups the host
/// doesn't show, each a tree and where its origin goes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layout {
    pub windows: Vec<Placed>,
    pub popups: Vec<(u64, i32, i32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShmFormat {
    Argb8888,
    Xrgb8888,
    Abgr8888,
    Xbgr8888,
}

/// A copy of a shared memory buffer's pixels.
#[derive(Debug, Serialize, Deserialize)]
pub enum Pixels {
    /// In memory, for a viewer in the same process.
    #[serde(skip)]
    Bytes(Vec<u8>),
    /// In a sealed memory file of `len` bytes, to map.
    Mapped { fd: Fd, len: usize },
}

/// What a texture is made from.
#[derive(Debug, Serialize, Deserialize)]
pub enum Source {
    Shm {
        width: i32,
        height: i32,
        stride: i32,
        format: ShmFormat,
        pixels: Pixels,
    },
    /// A dmabuf announced by `Event::Planes`.
    Dmabuf {
        planes: u64,
    },
    /// One color, not premultiplied.
    Color {
        r: f32,
        g: f32,
        b: f32,
        a: f32,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Plane {
    pub fd: Fd,
    pub offset: u32,
    pub stride: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cursor {
    Hidden,
    Named(String),
    /// A client's cursor surface, by its tree.
    Surface {
        root: u64,
        hotspot: (i32, i32),
    },
}

/// A side or corner, for a popup's anchor and gravity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Edges {
    #[default]
    None,
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    BottomLeft,
    TopRight,
    BottomRight,
}

/// Where a client wants a popup, as `xdg_positioner` says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Positioner {
    pub size: (i32, i32),
    pub anchor_rect: Rect,
    pub anchor: Edges,
    pub gravity: Edges,
    pub offset: (i32, i32),
}

/// What a popup hangs from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PopupParent {
    /// A window, whose geometry starts here in the view.
    Window {
        x: i32,
        y: i32,
    },
    Popup(u64),
}

/// What the host's input method needs to know about the focused text field.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImState {
    /// Text around the cursor, with the cursor and selection anchor as byte
    /// offsets into it.
    pub surrounding: Option<(String, i32, i32)>,
    /// As `zwp_text_input_v3.content_hint` has them.
    pub hint: u32,
    /// As `zwp_text_input_v3.content_purpose` numbers them.
    pub purpose: Option<u32>,
    /// The cursor, in the view's coordinates.
    pub cursor: Option<Rect>,
}

/// `zwp_text_input_v3.content_hint` bits.
pub mod hint {
    pub const COMPLETION: u32 = 0x1;
    pub const SPELLCHECK: u32 = 0x2;
    pub const AUTO_CAPITALIZATION: u32 = 0x4;
    pub const LOWERCASE: u32 = 0x8;
    pub const UPPERCASE: u32 = 0x10;
    pub const TITLECASE: u32 = 0x20;
    pub const SENSITIVE_DATA: u32 = 0x80;
}

/// `zwp_text_input_v3.content_purpose` values.
pub mod purpose {
    pub const ALPHA: u32 = 1;
    pub const DIGITS: u32 = 2;
    pub const NUMBER: u32 = 3;
    pub const PHONE: u32 = 4;
    pub const URL: u32 = 5;
    pub const EMAIL: u32 = 6;
    pub const NAME: u32 = 7;
    pub const PASSWORD: u32 = 8;
    pub const PIN: u32 = 9;
    pub const TERMINAL: u32 = 13;
}

/// What a client asks of the pointer: locked or confined to `region`, in
/// its view's coordinates, while the pointer is over `surface`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Constrained {
    pub view: ViewId,
    pub surface: u64,
    pub lock: bool,
    /// Rectangles added to the region, or taken out of it.
    pub region: Vec<(bool, Rect)>,
    /// Where the client would have the pointer once it's unlocked.
    pub hint: Option<(f64, f64)>,
}

/// What a compositor tells what shows it. Each is for one view or for all
/// of them.
#[derive(Debug, Serialize, Deserialize)]
pub enum Event {
    // ---- the scene
    /// A client's dmabuf, which buffers are made from until it's gone.
    Planes {
        id: u64,
        width: u32,
        height: u32,
        format: u32,
        modifier: u64,
        planes: Vec<Plane>,
    },
    PlanesGone {
        id: u64,
    },
    /// What a surface shows from a commit on. `damage` is what changed, in
    /// buffer coordinates, since `prev`, the buffer the surface showed
    /// before.
    Buffer {
        id: u64,
        source: Source,
        damage: Vec<Rect>,
        prev: Option<u64>,
    },
    /// A root's surfaces changed.
    Tree {
        root: u64,
        tree: Tree,
    },
    /// Nothing shows the root any more.
    TreeGone {
        root: u64,
    },
    /// What the view draws changed.
    Layout(Layout),
    /// A client of the view committed and nothing the view draws changed:
    /// it draws a frame all the same, which the client's frame callbacks
    /// wait for.
    Redraw,
    Cursor(Cursor),

    // ---- windows
    /// Windows came, went, moved between views or changed title or state.
    Windows(ViewInfo),
    /// A program in the view asks for attention, as a chat client does when
    /// a message comes: it activated a window of its own, and neither as
    /// that opened nor for what a person or the host just did.
    Attention,
    /// A program in the view asked for every key, or stopped asking, or
    /// was given them or had them taken back, or the window with the
    /// keyboard changed.
    Shortcuts(Shortcuts),
    /// A window waits for a view to show it, as no view shows its
    /// compositor.
    Unshown,
    /// How many clients that connected by themselves are connected.
    Adopted(usize),
    /// A program the compositor started exited, with its wait status and
    /// the view it was started for.
    Exited {
        pid: u32,
        status: i32,
        view: ViewId,
    },
    /// The frame the view drew showed something whose client wants to know
    /// when it was presented (see `Request::Presented`).
    Presenting {
        frame: i64,
    },

    // ---- selections and drags
    /// A client took a selection; the host should offer these types. With
    /// `again` it took it before this viewer came, and what was copied
    /// elsewhere since is newer.
    ClientSelection {
        target: Target,
        mimes: Vec<String>,
        #[serde(default)]
        again: bool,
    },
    ClientSelectionGone {
        target: Target,
    },
    /// A client wants the host's selection in `mime`, written to `fd`.
    ReadHostSelection {
        target: Target,
        mime: String,
        fd: Fd,
    },
    /// A client started a drag, from the pointer at `at`: start a host
    /// drag with its data. `icon` is the tree of its icon, whose top-left
    /// is `offset` from the pointer.
    StartDrag {
        mimes: Vec<String>,
        actions: u32,
        icon: Option<u64>,
        offset: (i32, i32),
        at: Option<(f64, f64)>,
    },
    /// The client's drag is over.
    DragEnded,
    /// During a host drag over the view, the client changed what it
    /// accepts.
    DropStatus {
        action: u32,
    },
    /// The client wants the host drop's data in `mime`, written to `fd`.
    ReadDrop {
        mime: String,
        fd: Fd,
    },
    FinishDrop {
        action: u32,
    },
    /// A client asked for a data control device, to read or set the
    /// clipboard without a window.
    DataControl,

    // ---- the host's input method
    /// The focused client turned text input on or off.
    ImEnable(bool),
    ImUpdate(ImState),

    // ---- popups
    /// A popup is ready for its first configure: show it as a host popup.
    /// `geo` is its window geometry and `bbox` the extent of its surfaces,
    /// in its own coordinates. Without a parent the host can show, it's
    /// to be placed in the view (see `Request::PopupLocal`).
    PopupMap {
        popup: u64,
        parent: Option<PopupParent>,
        positioner: Positioner,
        geo: Rect,
        bbox: Rect,
        grab: bool,
    },
    /// A popup committed; its size may have changed.
    PopupCommit {
        popup: u64,
        positioner: Positioner,
        geo: Rect,
        bbox: Rect,
    },
    /// A popup asked to be placed again.
    PopupReposition {
        popup: u64,
        positioner: Positioner,
        token: u32,
    },
    PopupGone {
        popup: u64,
    },

    // ---- the rest
    /// A client asked for a handle to its window for xdg-foreign (see
    /// `Request::Exported`).
    Export {
        export: u64,
    },
    /// A handle given out for xdg-foreign is no longer used.
    Unexport(String),
    IdleInhibit(bool),
    /// A client of the view wants the pointer locked or confined, as this
    /// says, or no longer does.
    Constrain(Option<Constrained>),
}

/// Linux input event codes for the pointer buttons GDK numbers 1 to 9.
pub fn gdk_button_to_evdev(button: u32) -> u32 {
    const BTN_LEFT: u32 = 0x110;
    match button {
        1 => BTN_LEFT,
        2 => 0x112, // BTN_MIDDLE
        3 => 0x111, // BTN_RIGHT
        8 => 0x113, // BTN_SIDE (back)
        9 => 0x114, // BTN_EXTRA (forward)
        n => BTN_LEFT + n.saturating_sub(1),
    }
}

/// Whether GDK's modifier state `mask` has `button` (a Linux input event
/// code) held, or None when GDK doesn't say. GDK sets bit `7 + n` while
/// button n is held; on Wayland it numbers the buttons after the right one
/// from 8, and on X11 it reports only the first three.
pub fn button_held(mask: u32, button: u32, wayland: bool) -> Option<bool> {
    let n = match button {
        0x110 => 1,
        0x112 => 2,
        0x111 => 3,
        0x113..=0x117 if wayland => button - 0x10f + 4,
        _ => return None,
    };
    Some(mask & (1 << (7 + n)) != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_buttons_become_input_event_codes() {
        // left, middle, right, back, forward
        let codes: Vec<u32> = [1, 2, 3, 8, 9].into_iter().map(gdk_button_to_evdev).collect();
        assert_eq!(codes, [0x110, 0x112, 0x111, 0x113, 0x114]);
    }

    #[test]
    fn held_buttons_come_from_the_modifier_state() {
        const BUTTON1: u32 = 1 << 8;
        const BUTTON3: u32 = 1 << 10;
        assert_eq!(button_held(BUTTON1, 0x110, false), Some(true));
        assert_eq!(button_held(BUTTON1, 0x111, false), Some(false));
        assert_eq!(button_held(BUTTON3, 0x111, false), Some(true));
        // back: GDK's button 8 on Wayland, unknown on X11
        assert_eq!(button_held(1 << 15, 0x113, true), Some(true));
        assert_eq!(button_held(0, 0x113, true), Some(false));
        assert_eq!(button_held(0, 0x113, false), None);
    }
}
