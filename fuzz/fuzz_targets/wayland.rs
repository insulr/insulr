#![no_main]

//! The compositor of a pane, asked by two programs for whatever the
//! protocols it offers have requests for, as they'd be made or not at all
//! as they'd be, while the person uses the panes and drags things. A
//! program that asks for what the protocol forbids loses its connection,
//! and the compositor goes on answering the others.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::CString;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arbitrary::Arbitrary;
use insulr_keeper::proto::{Event, Fd, Rect, Request, Target, TouchPhase, ViewId};
use insulr_keeper::{Options, Server, reactor};
use libfuzzer_sys::fuzz_target;
use wayland_backend::client::{Backend, ObjectData, ObjectId, WaylandError};
use wayland_backend::protocol::{AllowNull, Argument, ArgumentType, Interface, Message};
use wayland_client::Proxy;
use wayland_client::protocol::{wl_compositor, wl_data_device_manager, wl_output, wl_seat, wl_shm, wl_subcompositor};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1;
use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_manager_v1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1;
use wayland_protocols::wp::idle_inhibit::zv1::client::zwp_idle_inhibit_manager_v1;
use wayland_protocols::wp::keyboard_shortcuts_inhibit::zv1::client::zwp_keyboard_shortcuts_inhibit_manager_v1;
use wayland_protocols::wp::pointer_constraints::zv1::client::zwp_pointer_constraints_v1;
use wayland_protocols::wp::pointer_gestures::zv1::client::zwp_pointer_gestures_v1;
use wayland_protocols::wp::presentation_time::client::wp_presentation;
use wayland_protocols::wp::primary_selection::zv1::client::zwp_primary_selection_device_manager_v1;
use wayland_protocols::wp::relative_pointer::zv1::client::zwp_relative_pointer_manager_v1;
use wayland_protocols::wp::security_context::v1::client::wp_security_context_manager_v1;
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_manager_v3;
use wayland_protocols::wp::viewporter::client::wp_viewporter;
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1;
use wayland_protocols::xdg::decoration::zv1::client::zxdg_decoration_manager_v1;
use wayland_protocols::xdg::dialog::v1::client::xdg_wm_dialog_v1;
use wayland_protocols::xdg::foreign::zv1::client::{zxdg_exporter_v1, zxdg_importer_v1};
use wayland_protocols::xdg::foreign::zv2::client::{zxdg_exporter_v2, zxdg_importer_v2};
use wayland_protocols::xdg::shell::client::xdg_wm_base;
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_manager_v1;
use wayland_protocols_misc::server_decoration::client::org_kde_kwin_server_decoration_manager;
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_manager_v1;

/// What a program can ask the registry for.
fn offered(name: &str) -> Option<&'static Interface> {
    [
        ext_data_control_manager_v1::ExtDataControlManagerV1::interface(),
        org_kde_kwin_server_decoration_manager::OrgKdeKwinServerDecorationManager::interface(),
        wl_compositor::WlCompositor::interface(),
        wl_data_device_manager::WlDataDeviceManager::interface(),
        wl_output::WlOutput::interface(),
        wl_seat::WlSeat::interface(),
        wl_shm::WlShm::interface(),
        wl_subcompositor::WlSubcompositor::interface(),
        wp_cursor_shape_manager_v1::WpCursorShapeManagerV1::interface(),
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1::interface(),
        wp_presentation::WpPresentation::interface(),
        wp_security_context_manager_v1::WpSecurityContextManagerV1::interface(),
        wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1::interface(),
        wp_viewporter::WpViewporter::interface(),
        xdg_activation_v1::XdgActivationV1::interface(),
        xdg_wm_base::XdgWmBase::interface(),
        xdg_wm_dialog_v1::XdgWmDialogV1::interface(),
        zwlr_data_control_manager_v1::ZwlrDataControlManagerV1::interface(),
        zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1::interface(),
        zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1::interface(),
        zwp_pointer_constraints_v1::ZwpPointerConstraintsV1::interface(),
        zwp_pointer_gestures_v1::ZwpPointerGesturesV1::interface(),
        zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1::interface(),
        zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1::interface(),
        zwp_text_input_manager_v3::ZwpTextInputManagerV3::interface(),
        zxdg_decoration_manager_v1::ZxdgDecorationManagerV1::interface(),
        zxdg_exporter_v1::ZxdgExporterV1::interface(),
        zxdg_exporter_v2::ZxdgExporterV2::interface(),
        zxdg_importer_v1::ZxdgImporterV1::interface(),
        zxdg_importer_v2::ZxdgImporterV2::interface(),
        zxdg_output_manager_v1::ZxdgOutputManagerV1::interface(),
    ]
    .into_iter()
    .find(|interface| interface.name == name)
}

/// The most programs of a run, and the most requests a program makes before
/// the compositor gets to them: what its socket has no room for would end
/// the connection.
const PROGRAMS: usize = 8;
const AT_ONCE: usize = 50;

/// The most of a file behind a pool that's there, to keep each run quick.
const FILE: u32 = 1 << 16;

/// How often the compositor may find something to do with nothing more
/// asked of it.
const RESTLESS: usize = 10_000;

const VIEWS: [ViewId; 2] = [1, 2];

#[derive(Arbitrary, Debug)]
struct Run {
    /// The host shows menus in windows of their own.
    host_popups: bool,
    /// The host can lock the pointer.
    constraints: bool,
    /// The programs are offered the data control protocols.
    data_control: bool,
    steps: Vec<Step>,
}

/// `by` is which of two programs does it, and a number that names one of
/// its things counts round those it has.
#[derive(Arbitrary, Debug)]
enum Step {
    /// The compositor gets to what was asked, and the answers arrive.
    Answer,
    /// Any request of a thing it has, the `nth` of the `kind`th kind.
    Ask {
        by: bool,
        kind: u8,
        nth: u8,
        request: u8,
        with: Vec<Value>,
    },
    /// Any request of its newest thing.
    AskLast {
        by: bool,
        back: u8,
        request: u8,
        with: Vec<Value>,
    },
    /// Every request of a thing it has but those that end it, all with the
    /// same value.
    AskAll {
        by: bool,
        kind: u8,
        nth: u8,
        with: Value,
    },
    /// A window, drawn.
    Window {
        by: bool,
        size: (u8, u8),
    },
    Popup {
        by: bool,
        of: Parent,
        grab: bool,
    },
    /// So many surfaces, each in the one before, or the one before in it.
    Subsurfaces {
        by: bool,
        count: u16,
        down: bool,
    },
    /// Draws a surface again.
    Draw {
        by: bool,
        surface: u8,
        size: (u8, u8),
        frame: bool,
    },
    /// One window's parent is another, over the shell or, with `handle`, by
    /// a handle such as another program would be given.
    Parent {
        by: bool,
        child: u8,
        parent: u8,
        handle: bool,
    },
    /// Memory of `claimed` bytes over a file of `file`, then said to have
    /// another size.
    Pool {
        by: bool,
        claimed: i32,
        file: u32,
        resize: Option<i32>,
    },
    /// The file behind a pool gets another size.
    Truncate {
        file: u8,
        size: u32,
    },
    Copy {
        by: bool,
        types: u8,
    },
    Drag {
        by: bool,
        types: u8,
        icon: bool,
    },
    /// It takes what's offered to it, of the `mime`th type.
    Take {
        by: bool,
        mime: u8,
        finish: bool,
    },
    Leave {
        by: bool,
    },
    /// The person, or the host.
    Host(Host),
}

#[derive(Arbitrary, Debug, Clone, Copy)]
enum Parent {
    Itself,
    Window(u8),
    Popup(u8),
}

#[derive(Arbitrary, Debug)]
enum Value {
    Small(i8),
    Any(i32),
    /// One the compositor gave the program, counted from the last.
    Serial(u8),
    Nothing,
    /// One of `TEXTS`, or that the compositor gave the program.
    Known(u8),
    Text(String),
}

const TEXTS: [&str; 4] = ["text/plain", "text/plain;charset=utf-8", "", "xdg_toplevel"];

#[derive(Arbitrary, Debug)]
enum Host {
    AddView { second: bool },
    RemoveView { second: bool },
    Size { second: bool, size: (i16, i16), scale: u8 },
    Mapped { second: bool, mapped: bool },
    Focus { second: bool, focused: bool },
    HoldFocus { hold: bool, focused: bool },
    Frame { second: bool },
    CloseView { second: bool },
    CloseWindow(u8),
    ActivateWindow(u8),
    MoveWindow { window: u8, second: bool },
    Cycle { second: bool, delta: i8 },
    Unfullscreen { second: bool },
    AllowShortcuts { second: bool, allow: bool },
    Motion { second: bool, popup: Option<u8>, at: (i16, i16) },
    PopupEnter(u8),
    PointerLeave { second: bool },
    Button { second: bool, popup: Option<u8>, right: bool, pressed: bool },
    Axis { by: (i8, i8), wheel: bool, stop: bool },
    Touch { second: bool, slot: u8, phase: u8, at: Option<(i16, i16)> },
    Key { code: u8, pressed: bool },
    ImCommit(String),
    ImPreedit { text: String, cursor: i32 },
    ImDelete { offset: i32, chars: i32 },
    PopupPlaced { popup: u8, at: (i16, i16), size: (u8, u8), token: Option<u8> },
    PopupLocal(u8),
    PopupDone(u8),
    GrabKeyboard(bool),
    PointerHeld { surface: u8, active: bool },
    Selection { primary: bool, types: u8 },
    ReadSelection { primary: bool },
    ReadDrag,
    DragAction(u8),
    DragDropped,
    DragEnded { finished: bool },
    DropEnter { second: bool, types: u8, actions: u8, at: (i16, i16) },
    DropMotion { at: (i16, i16) },
    DropLeave,
    Drop,
}

/// What a program was told: every object of its own tells it here.
#[derive(Default)]
struct Told(Mutex<Vec<Message<ObjectId, OwnedFd>>>);

impl ObjectData for Told {
    fn event(self: Arc<Self>, _: &Backend, message: Message<ObjectId, OwnedFd>) -> Option<Arc<dyn ObjectData>> {
        let child = message.args.iter().any(|arg| matches!(arg, Argument::NewId(_)));
        self.0.lock().unwrap().push(message);
        child.then_some(self as Arc<dyn ObjectData>)
    }

    fn destroyed(&self, _: ObjectId) {}
}

type Arg = Argument<ObjectId, RawFd>;
/// What the compositor told its host, with the view it's about.
type Events = Rc<RefCell<Vec<(Option<ViewId>, Event)>>>;

/// A program, over a socket pair and on the compositor's thread.
struct Program {
    backend: Backend,
    told: Arc<Told>,
    registry: ObjectId,
    /// What it has and hasn't destroyed.
    objects: Vec<ObjectId>,
    /// The last serials and texts it was given, and the serial of the last
    /// button pressed.
    serials: VecDeque<u32>,
    pressed: u32,
    texts: VecDeque<CString>,
    /// How many requests the compositor hasn't got to.
    asked: usize,
}

impl Program {
    /// Connects a program and has it take one of all it's offered, and what
    /// the seat has, as any toolkit does.
    fn new(pane: &Pane, view: ViewId) -> Option<Program> {
        let (ours, theirs) = UnixStream::pair().ok()?;
        match pane.data_control {
            true => pane.server.adopt(theirs, true),
            false => pane.server.insert_client(theirs, Some(view)),
        }
        let backend = Backend::connect(ours).ok()?;
        let told = Arc::new(Told::default());
        let mut program = Program {
            registry: ObjectId::null(),
            backend,
            told,
            objects: Vec::new(),
            serials: VecDeque::new(),
            pressed: 0,
            texts: VecDeque::new(),
            asked: 0,
        };
        let display = program.backend.display_id();
        program.registry = program.send(display, 1, vec![new_id()], None)?;
        program.answer(pane);
        let seat = program.nth("wl_seat", 0)?;
        for device in ["get_pointer", "get_keyboard", "get_touch"] {
            program.ask(&seat, device, vec![new_id()]);
        }
        let args = vec![new_id(), Argument::Object(seat)];
        program.ask(&program.global("wl_data_device_manager")?, "get_data_device", args);
        Some(program)
    }

    /// Makes a request. What it creates, if anything.
    fn send(
        &mut self,
        of: ObjectId,
        opcode: u16,
        args: Vec<Arg>,
        child: Option<(&'static Interface, u32)>,
    ) -> Option<ObjectId> {
        let message = Message { sender_id: of, opcode, args: args.into_iter().collect() };
        self.asked += 1;
        let made = self.backend.send_request(message, Some(self.told.clone()), child).ok()?;
        (!made.is_null()).then_some(made)
    }

    /// The same, by the request's name, and it keeps what's created.
    fn ask(&mut self, of: &ObjectId, request: &str, args: Vec<Arg>) -> Option<ObjectId> {
        let requests = of.interface().requests;
        let opcode = requests.iter().position(|r| r.name == request).expect(request);
        let made = self.send(of.clone(), opcode as u16, args, None);
        if requests[opcode].is_destructor {
            self.objects.retain(|object| object != of);
        }
        self.objects.extend(made.clone());
        made
    }

    /// Lets the compositor get to what was asked, and takes its answers.
    /// False once it's disconnected.
    fn answer(&mut self, pane: &Pane) -> bool {
        self.asked = 0;
        loop {
            let sent = self.backend.flush();
            pane.turn();
            match sent {
                Ok(()) => break,
                Err(e) if would_block(&e) => {}
                Err(_) => return false,
            }
        }
        if let Some(read) = self.backend.prepare_read()
            && let Err(e) = read.read()
            && !would_block(&e)
        {
            return false;
        }
        let told = std::mem::take(&mut *self.told.0.lock().unwrap());
        for message in told {
            self.told(message);
        }
        true
    }

    fn told(&mut self, message: Message<ObjectId, OwnedFd>) {
        let from = message.sender_id;
        let event = from.interface().events[message.opcode as usize].name;
        match (from.interface().name, event, &message.args[..]) {
            (
                "wl_registry",
                "global",
                [Argument::Uint(name), Argument::Str(Some(interface)), Argument::Uint(version)],
            ) => {
                let text = interface.to_str().unwrap();
                let interface = offered(text).unwrap_or_else(|| panic!("{text} isn't known here"));
                let version = interface.version.min(*version);
                let args = vec![
                    Argument::Uint(*name),
                    Argument::Str(Some(Box::new(CString::new(text).unwrap()))),
                    Argument::Uint(version),
                    new_id(),
                ];
                let made = self.send(from, 0, args, Some((interface, version)));
                self.objects.extend(made);
            }
            ("xdg_surface", "configure", [Argument::Uint(serial)]) => {
                self.serial(*serial);
                self.ask(&from, "ack_configure", vec![Argument::Uint(*serial)]);
            }
            ("xdg_wm_base", "ping", [Argument::Uint(serial)]) => {
                self.ask(&from, "pong", vec![Argument::Uint(*serial)]);
            }
            ("wl_pointer", "button", [Argument::Uint(serial), ..]) => {
                self.pressed = *serial;
                self.serial(*serial);
            }
            ("wl_pointer" | "wl_keyboard" | "wl_touch", _, [Argument::Uint(serial), ..]) => self.serial(*serial),
            ("zxdg_exported_v1" | "zxdg_exported_v2" | "xdg_activation_token_v1", _, [Argument::Str(Some(text))]) => {
                self.texts.push_front((**text).clone());
                self.texts.truncate(4);
            }
            _ => {}
        }
        for arg in &message.args {
            if let Argument::NewId(made) = arg {
                self.objects.push(made.clone());
            }
        }
    }

    fn serial(&mut self, serial: u32) {
        self.serials.push_front(serial);
        self.serials.truncate(8);
    }

    /// Its `n`th object of an interface, counted round.
    fn nth(&self, interface: &str, n: usize) -> Option<ObjectId> {
        let count = self.objects.iter().filter(|o| o.interface().name == interface).count();
        self.objects.iter().filter(|o| o.interface().name == interface).nth(n.checked_rem(count)?).cloned()
    }

    /// Its one of a global, or none once it has destroyed that.
    fn global(&self, interface: &str) -> Option<ObjectId> {
        self.nth(interface, 0)
    }

    /// Where in what it has the `nth` thing of the `kind`th kind is, both
    /// counted round.
    fn find(&self, kind: u8, nth: u8) -> Option<usize> {
        let mut kinds: Vec<&str> = Vec::new();
        for object in &self.objects {
            let name = object.interface().name;
            if !kinds.contains(&name) {
                kinds.push(name);
            }
        }
        let kind = kinds[usize::from(kind).checked_rem(kinds.len())?];
        let of = self.objects.iter().enumerate().filter(|(_, o)| o.interface().name == kind).map(|(i, _)| i);
        let of: Vec<usize> = of.collect();
        Some(of[usize::from(nth) % of.len()])
    }

    /// Any request of the object at `of`, its arguments made from `with`.
    fn any(&mut self, pane: &Pane, of: usize, request: u8, with: &[&Value]) {
        let object = self.objects[of].clone();
        let Ok(info) = self.backend.info(object.clone()) else {
            self.objects.remove(of);
            return;
        };
        let requests = info.interface.requests;
        let Some(opcode) = usize::from(request).checked_rem(requests.len()) else { return };
        let request = requests[opcode];
        if request.since > info.version {
            return;
        }
        let mut with = with.iter().copied();
        let mut interfaces = request.arg_interfaces.iter();
        let mut files = Vec::new();
        let mut args = Vec::new();
        for kind in request.signature {
            let value = match kind {
                ArgumentType::NewId => &Value::Nothing,
                _ => with.next().unwrap_or(&Value::Small(0)),
            };
            args.push(match kind {
                ArgumentType::Int => Argument::Int(self.number(value)),
                ArgumentType::Uint => Argument::Uint(self.number(value) as u32),
                ArgumentType::Fixed => Argument::Fixed(match value {
                    Value::Small(n) => i32::from(*n) * 256,
                    value => self.number(value),
                }),
                ArgumentType::Str(null) => match (null, value) {
                    (AllowNull::Yes, Value::Nothing) => Argument::Str(None),
                    _ => Argument::Str(Some(Box::new(self.text(value)))),
                },
                ArgumentType::Object(null) => {
                    let interface = interfaces.next().unwrap();
                    let object = match (null, value) {
                        (AllowNull::Yes, Value::Nothing) => ObjectId::null(),
                        _ => {
                            self.nth(interface.name, self.number(value) as u32 as usize).unwrap_or_else(ObjectId::null)
                        }
                    };
                    if object.is_null() && *null == AllowNull::No {
                        return;
                    }
                    Argument::Object(object)
                }
                ArgumentType::NewId => new_id(),
                ArgumentType::Array => Argument::Array(Box::new(self.text(value).into_bytes())),
                ArgumentType::Fd => {
                    let Some(file) = pane.file(self.number(value) as u32 % FILE) else { return };
                    let fd = file.as_raw_fd();
                    files.push(file);
                    Argument::Fd(fd)
                }
            });
        }
        let made = self.send(object, opcode as u16, args, None);
        if request.is_destructor {
            self.objects.remove(of);
        }
        self.objects.extend(made);
    }

    fn number(&self, value: &Value) -> i32 {
        match value {
            Value::Small(n) => i32::from(*n),
            Value::Any(n) => *n,
            Value::Serial(back) => self.serials.get(usize::from(*back)).map_or(0, |serial| *serial as i32),
            Value::Nothing | Value::Known(_) | Value::Text(_) => 0,
        }
    }

    fn text(&self, value: &Value) -> CString {
        let text = match value {
            Value::Known(n) => {
                let n = usize::from(*n) % (TEXTS.len() + self.texts.len().max(1));
                match TEXTS.get(n) {
                    Some(text) => text.to_string(),
                    None => return self.texts.get(n - TEXTS.len()).cloned().unwrap_or_default(),
                }
            }
            // One longer than a message can be isn't sent.
            Value::Text(text) => text.chars().filter(|c| *c != '\0').take(500).collect(),
            _ => String::new(),
        };
        CString::new(text).unwrap()
    }

    fn surface(&mut self) -> Option<ObjectId> {
        self.ask(&self.global("wl_compositor")?, "create_surface", vec![new_id()])
    }

    /// Shared memory with what a buffer of that size takes.
    fn draw(&mut self, pane: &Pane, surface: &ObjectId, (w, h): (u8, u8), frame: bool) -> Option<()> {
        let (w, h) = (i32::from(w % 64 + 1), i32::from(h % 64 + 1));
        let pool = self.pool(pane, w * h * 4, (w * h * 4) as u32)?;
        let format = Argument::Uint(0);
        let args = vec![new_id(), Argument::Int(0), Argument::Int(w), Argument::Int(h), Argument::Int(w * 4), format];
        let buffer = self.ask(&pool, "create_buffer", args)?;
        self.ask(&pool, "destroy", vec![]);
        self.ask(surface, "attach", vec![Argument::Object(buffer), Argument::Int(0), Argument::Int(0)]);
        self.ask(surface, "damage", [0, 0, w, h].map(Argument::Int).to_vec());
        if frame {
            self.ask(surface, "frame", vec![new_id()]);
        }
        self.ask(surface, "commit", vec![]);
        Some(())
    }

    fn pool(&mut self, pane: &Pane, claimed: i32, file: u32) -> Option<ObjectId> {
        let file = pane.file(file)?;
        let args = vec![new_id(), Argument::Fd(file.as_raw_fd()), Argument::Int(claimed)];
        let pool = self.ask(&self.global("wl_shm")?, "create_pool", args);
        pane.files.borrow_mut().push(file);
        pool
    }

    fn xdg(&mut self) -> Option<(ObjectId, ObjectId)> {
        let surface = self.surface()?;
        let args = vec![new_id(), Argument::Object(surface.clone())];
        let xdg = self.ask(&self.global("xdg_wm_base")?, "get_xdg_surface", args)?;
        Some((surface, xdg))
    }

    fn window(&mut self, pane: &Pane, size: (u8, u8)) -> Option<()> {
        let (surface, xdg) = self.xdg()?;
        self.ask(&xdg, "get_toplevel", vec![new_id()])?;
        self.ask(&surface, "commit", vec![]);
        self.answer(pane);
        self.draw(pane, &surface, size, true)
    }

    fn popup(&mut self, pane: &Pane, of: Parent, grab: bool) -> Option<()> {
        // The surfaces windows and popups are made of, in the order made.
        let parent = match of {
            Parent::Itself => None,
            Parent::Window(n) | Parent::Popup(n) => Some(self.nth("xdg_surface", usize::from(n))?),
        };
        let (surface, xdg) = self.xdg()?;
        let positioner = self.ask(&self.global("xdg_wm_base")?, "create_positioner", vec![new_id()])?;
        self.ask(&positioner, "set_size", vec![Argument::Int(10), Argument::Int(10)]);
        self.ask(&positioner, "set_anchor_rect", [0, 0, 1, 1].map(Argument::Int).to_vec());
        let parent = Argument::Object(parent.unwrap_or_else(|| xdg.clone()));
        let popup = self.ask(&xdg, "get_popup", vec![new_id(), parent, Argument::Object(positioner)])?;
        if grab {
            let seat = Argument::Object(self.nth("wl_seat", 0)?);
            self.ask(&popup, "grab", vec![seat, Argument::Uint(self.pressed)]);
        }
        self.ask(&surface, "commit", vec![]);
        self.answer(pane);
        self.draw(pane, &surface, (10, 10), true)
    }

    fn subsurfaces(&mut self, pane: &Pane, count: u16, down: bool) -> Option<()> {
        let mut last = self.surface()?;
        for _ in 0..count {
            let next = self.surface()?;
            let (child, parent) = if down { (&next, &last) } else { (&last, &next) };
            let args = vec![new_id(), Argument::Object(child.clone()), Argument::Object(parent.clone())];
            self.ask(&self.global("wl_subcompositor")?, "get_subsurface", args)?;
            if self.asked > AT_ONCE && !self.answer(pane) {
                return None;
            }
            last = next;
        }
        self.ask(&last, "commit", vec![]);
        Some(())
    }

    fn parent(&mut self, pane: &Pane, child: u8, parent: u8, handle: bool) -> Option<()> {
        if !handle {
            let child = self.nth("xdg_toplevel", usize::from(child))?;
            let parent = self.nth("xdg_toplevel", usize::from(parent))?;
            self.ask(&child, "set_parent", vec![Argument::Object(parent)]);
            return Some(());
        }
        let windows = self.objects.iter().filter(|o| o.interface().name == "wl_surface").cloned();
        let windows: Vec<ObjectId> = windows.collect();
        let nth = |n: u8| windows.get(usize::from(n) % windows.len().max(1)).cloned();
        let args = vec![new_id(), Argument::Object(nth(parent)?)];
        self.ask(&self.global("zxdg_exporter_v2")?, "export_toplevel", args)?;
        self.answer(pane);
        let text = Argument::Str(Some(Box::new(self.texts.front()?.clone())));
        let imported = self.ask(&self.global("zxdg_importer_v2")?, "import_toplevel", vec![new_id(), text])?;
        self.ask(&imported, "set_parent_of", vec![Argument::Object(nth(child)?)]);
        Some(())
    }

    /// Something to copy or drag, and what takes it.
    fn source(&mut self, types: u8) -> Option<(ObjectId, ObjectId)> {
        let manager = self.global("wl_data_device_manager")?;
        let source = self.ask(&manager, "create_data_source", vec![new_id()])?;
        for mime in mimes(types) {
            let mime = Argument::Str(Some(Box::new(CString::new(mime).unwrap())));
            self.ask(&source, "offer", vec![mime]);
        }
        let seat = Argument::Object(self.nth("wl_seat", 0)?);
        let device = match self.nth("wl_data_device", 0) {
            Some(device) => device,
            None => self.ask(&manager, "get_data_device", vec![new_id(), seat])?,
        };
        Some((source, device))
    }

    fn copy(&mut self, types: u8) -> Option<()> {
        let (source, device) = self.source(types)?;
        let serial = self.serials.front().copied().unwrap_or(0);
        self.ask(&device, "set_selection", vec![Argument::Object(source), Argument::Uint(serial)]);
        Some(())
    }

    fn drag(&mut self, types: u8, icon: bool) -> Option<()> {
        let (source, device) = self.source(types)?;
        self.ask(&source, "set_actions", vec![Argument::Uint(3)]);
        let origin = self.nth("wl_surface", 0)?;
        let icon = if icon { self.surface()? } else { ObjectId::null() };
        let mut args: Vec<Arg> = [source, origin, icon].map(Argument::Object).to_vec();
        args.push(Argument::Uint(self.pressed));
        self.ask(&device, "start_drag", args);
        Some(())
    }

    fn take(&mut self, pane: &Pane, mime: u8, finish: bool) -> Option<()> {
        let offers = self.objects.iter().filter(|o| o.interface().name == "wl_data_offer").count();
        let offer = self.nth("wl_data_offer", offers.checked_sub(1)?)?;
        let mime = || Argument::Str(Some(Box::new(CString::new(TEXTS[usize::from(mime) % TEXTS.len()]).unwrap())));
        let serial = self.serials.front().copied().unwrap_or(0);
        self.ask(&offer, "accept", vec![Argument::Uint(serial), mime()]);
        self.ask(&offer, "set_actions", vec![Argument::Uint(3), Argument::Uint(1)]);
        let file = pane.file(0)?;
        self.ask(&offer, "receive", vec![mime(), Argument::Fd(file.as_raw_fd())]);
        if finish {
            self.ask(&offer, "finish", vec![]);
            self.ask(&offer, "destroy", vec![]);
        }
        Some(())
    }
}

fn new_id() -> Arg {
    Argument::NewId(ObjectId::null())
}

fn would_block(error: &WaylandError) -> bool {
    matches!(error, WaylandError::Io(e) if e.kind() == std::io::ErrorKind::WouldBlock)
}

fn mimes(types: u8) -> Vec<String> {
    (0..types % 4).map(|n| TEXTS[usize::from(n) % 2].to_string()).collect()
}

/// The compositor, and what its host was told.
struct Pane {
    server: Rc<Server>,
    data_control: bool,
    events: Events,
    windows: RefCell<Vec<u64>>,
    popups: RefCell<Vec<u64>>,
    roots: RefCell<Vec<u64>>,
    /// Those behind the programs' pools.
    files: RefCell<Vec<OwnedFd>>,
    frames: RefCell<i64>,
}

impl Pane {
    fn new(run: &Run) -> Pane {
        let server = Server::new(Options::default()).unwrap();
        let events: Events = Rc::default();
        let sink = events.clone();
        server.set_sink(move |view, event| sink.borrow_mut().push((view, event)));
        let constraints = run.constraints;
        server.request(Request::PointerConstraints { constraints, relative: constraints });
        for view in VIEWS {
            add_view(&server, view);
            server.request(Request::HostPopups { view, on: run.host_popups });
        }
        server.request(Request::Focus { view: VIEWS[0], focused: true, mods: None });
        Pane {
            server,
            data_control: run.data_control,
            events,
            windows: RefCell::default(),
            popups: RefCell::default(),
            roots: RefCell::default(),
            files: RefCell::default(),
            frames: RefCell::default(),
        }
    }

    /// A file of `size` bytes, none of them written.
    fn file(&self, size: u32) -> Option<OwnedFd> {
        let file = rustix::fs::memfd_create("pool", rustix::fs::MemfdFlags::CLOEXEC).ok()?;
        rustix::fs::ftruncate(&file, u64::from(size % (FILE * 4 + 1))).ok()?;
        Some(file)
    }

    /// The compositor does what there is to do, and the host what it's told.
    fn turn(&self) {
        let reactor = reactor::current();
        let mut turns = 0;
        loop {
            let did = reactor.turn(Some(Duration::ZERO));
            if did == 0 && !self.host() {
                break;
            }
            turns += 1;
            assert!(turns < RESTLESS, "the compositor always has something to do");
        }
        assert!(!self.server.stopped());
    }

    /// Whether there was something for the host to do.
    fn host(&self) -> bool {
        let events = self.events.take();
        let any = !events.is_empty();
        let mut drawn: Vec<ViewId> = Vec::new();
        for (view, event) in events {
            match event {
                Event::Layout(layout) => {
                    drawn.extend(view);
                    for window in layout.windows {
                        remember(&self.windows, window.window);
                        remember(&self.roots, window.root);
                    }
                }
                Event::Tree { .. } | Event::Redraw => drawn.extend(VIEWS),
                Event::Buffer { prev: Some(prev), .. } => self.ask(Request::Release { buffers: vec![prev] }),
                Event::Export { export } => self.ask(Request::Exported { export, handle: format!("host-{export}") }),
                Event::PopupMap { popup, geo, .. } => {
                    remember(&self.popups, popup);
                    self.ask(Request::PopupPlaced { popup, rect: geo, token: None });
                }
                _ => {}
            }
        }
        drawn.sort_unstable();
        drawn.dedup();
        for view in drawn {
            self.frame(view);
        }
        any
    }

    fn ask(&self, request: Request) {
        self.server.request(request);
    }

    fn frame(&self, view: ViewId) {
        let frame = *self.frames.borrow() + 1;
        self.frames.replace(frame);
        self.ask(Request::Frame { view, time: frame as u32 * 16, frame, frame_time: frame * 16_000 });
    }

    fn step(&self, step: &Host) {
        let view = |second: bool| VIEWS[usize::from(second)];
        let point = |(x, y): (i16, i16)| (f64::from(x), f64::from(y));
        let nth = |of: &RefCell<Vec<u64>>, n: u8| {
            let of = of.borrow();
            of.get(usize::from(n) % of.len().max(1)).copied().unwrap_or(u64::from(n))
        };
        let popup = |n: Option<u8>| n.map(|n| nth(&self.popups, n));
        let target = |primary: bool| if primary { Target::Primary } else { Target::Clipboard };
        let request = match step {
            Host::AddView { second } => return add_view(&self.server, view(*second)),
            Host::RemoveView { second } => Request::RemoveView { view: view(*second) },
            Host::Size { second, size, scale } => Request::Size {
                view: view(*second),
                width: size.0.into(),
                height: size.1.into(),
                scale: f64::from(*scale) / 4.0,
            },
            Host::Mapped { second, mapped } => Request::Mapped { view: view(*second), mapped: *mapped },
            Host::Focus { second, focused } => Request::Focus { view: view(*second), focused: *focused, mods: None },
            Host::HoldFocus { hold, focused } => Request::HoldFocus { hold: *hold, focused: *focused },
            Host::Frame { second } => return self.frame(view(*second)),
            Host::CloseView { second } => Request::CloseView { view: view(*second) },
            Host::CloseWindow(n) => Request::CloseWindow { window: nth(&self.windows, *n) },
            Host::ActivateWindow(n) => Request::ActivateWindow { window: nth(&self.windows, *n) },
            Host::MoveWindow { window, second } => {
                Request::MoveWindow { window: nth(&self.windows, *window), view: view(*second) }
            }
            Host::Cycle { second, delta } => Request::Cycle { view: view(*second), delta: (*delta).into() },
            Host::Unfullscreen { second } => Request::Unfullscreen { view: view(*second) },
            Host::AllowShortcuts { second, allow } => Request::AllowShortcuts { view: view(*second), allow: *allow },
            Host::Motion { second, popup: n, at } => {
                let (x, y) = point(*at);
                Request::Motion { view: view(*second), popup: popup(*n), x, y, time: 0, held: None }
            }
            Host::PopupEnter(n) => Request::PopupEnter { popup: nth(&self.popups, *n) },
            Host::PointerLeave { second } => Request::Leave { view: view(*second), time: 0, unless_pressed: false },
            Host::Button { second, popup: n, right, pressed } => Request::Button {
                view: view(*second),
                popup: popup(*n),
                at: None,
                button: if *right { 0x111 } else { 0x110 },
                pressed: *pressed,
                time: 0,
                held: None,
            },
            Host::Axis { by, wheel, stop } => {
                Request::Axis { dx: by.0.into(), dy: by.1.into(), wheel: *wheel, stop: *stop, time: 0 }
            }
            Host::Touch { second, slot, phase, at } => {
                let phases = [TouchPhase::Down, TouchPhase::Motion, TouchPhase::Up, TouchPhase::Cancel];
                let phase = phases[usize::from(*phase) % phases.len()];
                Request::Touch { view: view(*second), slot: (*slot).into(), phase, at: at.map(point), time: 0 }
            }
            Host::Key { code, pressed } => {
                Request::Key {
                    // The lowest is 8.
                    keycode: u32::from(*code) + 8,
                    pressed: *pressed,
                    layout: None,
                    time: None,
                    mods: None,
                }
            }
            Host::ImCommit(text) => Request::ImCommit(text.clone()),
            Host::ImPreedit { text, cursor } => Request::ImPreedit { text: text.clone(), cursor: *cursor },
            Host::ImDelete { offset, chars } => Request::ImDelete { offset: *offset, chars: *chars },
            Host::PopupPlaced { popup, at, size, token } => Request::PopupPlaced {
                popup: nth(&self.popups, *popup),
                rect: Rect::new(at.0.into(), at.1.into(), size.0.into(), size.1.into()),
                token: token.map(u32::from),
            },
            Host::PopupLocal(n) => Request::PopupLocal { popup: nth(&self.popups, *n), token: None },
            Host::PopupDone(n) => Request::PopupDone { popup: nth(&self.popups, *n) },
            Host::GrabKeyboard(on) => Request::HostGrab(*on),
            Host::PointerHeld { surface, active } => {
                Request::PointerHeld { surface: nth(&self.roots, *surface), active: *active }
            }
            Host::Selection { primary, types } => {
                Request::HostSelection { target: target(*primary), mimes: mimes(*types) }
            }
            Host::ReadSelection { primary } => {
                let Some(file) = self.file(0) else { return };
                Request::ReadSelection { target: target(*primary), mime: TEXTS[0].into(), fd: Fd(file) }
            }
            Host::ReadDrag => {
                let Some(file) = self.file(0) else { return };
                Request::ReadDrag { mime: TEXTS[0].into(), fd: Fd(file) }
            }
            Host::DragAction(action) => Request::DragAction((*action).into()),
            Host::DragDropped => Request::DragDropped,
            Host::DragEnded { finished } => Request::DragEnded { finished: *finished },
            Host::DropEnter { second, types, actions, at } => {
                let (x, y) = point(*at);
                Request::DropEnter { view: view(*second), mimes: mimes(*types), actions: (*actions).into(), x, y }
            }
            Host::DropMotion { at } => {
                let (x, y) = point(*at);
                Request::DropMotion { x, y }
            }
            Host::DropLeave => Request::DropLeave,
            Host::Drop => Request::Drop,
        };
        self.ask(request);
    }
}

fn add_view(server: &Rc<Server>, view: ViewId) {
    server.request(Request::AddView { view, width: 300, height: 200, scale: 1.0 });
    server.request(Request::Mapped { view, mapped: true });
}

/// Keeps the newest few.
fn remember(of: &RefCell<Vec<u64>>, id: u64) {
    let mut of = of.borrow_mut();
    if !of.contains(&id) {
        of.push(id);
        if of.len() > 32 {
            of.remove(0);
        }
    }
}

fn play(pane: &Pane, programs: &mut [Option<Program>; 2], left: &mut usize, step: &Step) {
    let by = match step {
        Step::Answer => {
            for program in programs {
                if program.as_mut().is_some_and(|p| !p.answer(pane)) {
                    *program = None;
                }
            }
            return;
        }
        Step::Host(host) => {
            pane.step(host);
            pane.turn();
            return;
        }
        Step::Truncate { file, size } => {
            let files = pane.files.borrow();
            if let Some(file) = files.get(usize::from(*file) % files.len().max(1)) {
                let _ = rustix::fs::ftruncate(file, u64::from(size % (FILE * 4 + 1)));
            }
            return;
        }
        Step::Ask { by, .. }
        | Step::AskLast { by, .. }
        | Step::AskAll { by, .. }
        | Step::Window { by, .. }
        | Step::Popup { by, .. }
        | Step::Subsurfaces { by, .. }
        | Step::Draw { by, .. }
        | Step::Parent { by, .. }
        | Step::Pool { by, .. }
        | Step::Copy { by, .. }
        | Step::Drag { by, .. }
        | Step::Take { by, .. }
        | Step::Leave { by } => usize::from(*by),
    };
    if programs[by].is_none() && *left > 0 {
        *left -= 1;
        programs[by] = Program::new(pane, VIEWS[by]);
    }
    let Some(program) = &mut programs[by] else { return };
    match step {
        Step::Ask { kind, nth, request, with, .. } => {
            if let Some(of) = program.find(*kind, *nth) {
                program.any(pane, of, *request, &with.iter().collect::<Vec<_>>());
            }
        }
        Step::AskLast { back, request, with, .. } if !program.objects.is_empty() => {
            let last = program.objects.len() - 1;
            let with: Vec<&Value> = with.iter().collect();
            program.any(pane, last - usize::from(*back) % 8.min(last + 1), *request, &with);
        }
        Step::AskAll { kind, nth, with, .. } => {
            if let Some(of) = program.find(*kind, *nth) {
                let requests = program.objects[of].interface().requests;
                for (n, request) in requests.iter().enumerate().filter(|(_, r)| !r.is_destructor) {
                    let with: Vec<&Value> = request.signature.iter().map(|_| with).collect();
                    program.any(pane, of, n as u8, &with);
                }
            }
        }
        Step::Window { size, .. } => drop(program.window(pane, *size)),
        Step::Popup { of, grab, .. } => drop(program.popup(pane, *of, *grab)),
        Step::Subsurfaces { count, down, .. } => drop(program.subsurfaces(pane, *count, *down)),
        Step::Draw { surface, size, frame, .. } => {
            if let Some(surface) = program.nth("wl_surface", usize::from(*surface)) {
                program.draw(pane, &surface, *size, *frame);
            }
        }
        Step::Parent { child, parent, handle, .. } => drop(program.parent(pane, *child, *parent, *handle)),
        Step::Pool { claimed, file, resize, .. } => {
            let pool = program.pool(pane, *claimed, *file);
            if let (Some(pool), Some(size)) = (pool, resize) {
                program.ask(&pool, "resize", vec![Argument::Int(*size)]);
            }
        }
        Step::Copy { types, .. } => drop(program.copy(*types)),
        Step::Drag { types, icon, .. } => drop(program.drag(*types, *icon)),
        Step::Take { mime, finish, .. } => drop(program.take(pane, *mime, *finish)),
        Step::Leave { .. } => {
            programs[by] = None;
            pane.turn();
            return;
        }
        _ => {}
    }
    if program.asked > AT_ONCE && !program.answer(pane) {
        programs[by] = None;
    }
}

fuzz_target!(|run: Run| {
    let pane = Pane::new(&run);
    let mut programs = [None, None];
    let mut left = PROGRAMS;
    for step in &run.steps {
        play(&pane, &mut programs, &mut left, step);
    }
    play(&pane, &mut programs, &mut left, &Step::Answer);
    drop(programs);
    pane.turn();
    // One that comes later is answered.
    let mut later = Program::new(&pane, 1).expect("a program can connect");
    assert!(!later.objects.is_empty(), "a program that comes later isn't answered");
    assert!(later.answer(&pane));
    drop(later);
    pane.turn();
    pane.server.shutdown();
});
