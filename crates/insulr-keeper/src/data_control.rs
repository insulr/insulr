//! Data control (`ext_data_control_v1`, and `zwlr_data_control_v1` before
//! it): a client takes and reads the clipboard and the primary selection
//! without a window or the keyboard, as `wl-copy` and `wl-paste` do. Where
//! a compositor lacks it they open a window to be given the keyboard, and
//! one that connected by itself (see `Compositor::adopt`) would wait for a
//! view that nothing shows.
//!
//! A source set this way is the selection as a client's own would be: GTK
//! offers it to the desktop and reads it from the client when something
//! pastes. Both protocols are the same but for their names, so one macro
//! writes each.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::Mutex;

use smithay::input::Seat;
use smithay::reexports::wayland_server::backend::{ClientId, GlobalId, ObjectId};
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};
use smithay::wayland::selection::primary_selection::{
    clear_primary_selection, request_primary_client_selection, set_primary_focus, set_primary_selection,
};
use tracing::debug;

use crate::proto::{Event, Fd, Target};
use crate::state::{ClientState, State};
use crate::{data_device, limits};

/// A source of either protocol.
pub trait Source {
    fn mimes(&self) -> Vec<String>;
    fn send(&self, mime: String, fd: BorrowedFd<'_>);
    fn cancelled(&self);
    fn object(&self) -> ObjectId;
    fn alive(&self) -> bool;
}

/// A device of either protocol.
trait Device {
    /// Tells it what a selection offers now; `None` for nothing.
    fn offer(&self, dh: &DisplayHandle, target: Target, mimes: Option<&[String]>);
    fn object(&self) -> ObjectId;
}

/// The types a source offers.
#[derive(Default)]
pub struct SourceData {
    mimes: Mutex<Vec<String>>,
}

/// What holds the primary selection, which smithay keeps for the clients
/// with windows.
enum Primary {
    Host(Vec<String>),
    Client(Vec<String>),
    Control(Box<dyn Source>),
}

pub struct DataControlState {
    _globals: [GlobalId; 2],
    devices: Vec<Box<dyn Device>>,
    primary: Option<Primary>,
    primary_changes: u64,
    /// The program that is offered the primary selection.
    focus: Option<ClientId>,
}

/// An offer of the primary selection, when we make it for the host or a
/// source set here.
#[derive(Debug, Clone)]
pub struct Offered {
    change: u64,
    /// Who it was made to.
    to: Option<ClientId>,
}

impl DataControlState {
    pub fn new(dh: &DisplayHandle) -> Self {
        DataControlState {
            _globals: [ext::global(dh), wlr::global(dh)],
            devices: Vec::new(),
            primary: None,
            primary_changes: 0,
            focus: None,
        }
    }
}

/// What a selection offers, whoever holds it.
fn mimes(state: &State, target: Target) -> Option<Vec<String>> {
    match target {
        Target::Clipboard => data_device::selection_mimes(state),
        Target::Primary => match state.data_control.primary.as_ref()? {
            Primary::Host(mimes) | Primary::Client(mimes) => Some(mimes.clone()),
            Primary::Control(source) => Some(source.mimes()),
        },
    }
}

/// A selection changed: every device hears what it offers now.
pub fn changed(state: &State, target: Target) {
    let mimes = mimes(state, target);
    for device in &state.data_control.devices {
        device.offer(&state.dh, target, mimes.as_deref());
    }
}

/// The primary selection changes: what was offered before isn't what's
/// there from now on.
pub fn next_primary(state: &mut State) {
    state.data_control.primary_changes += 1;
}

/// An offer of what the primary selection is now, to the program with the
/// focus.
pub fn offered(state: &State) -> Offered {
    Offered { change: state.data_control.primary_changes, to: state.data_control.focus.clone() }
}

/// Whether the program that has `offer` may read the selection there is
/// now: one with the focus is offered each change, and may ask by the
/// offer before.
pub fn may_read(state: &State, offer: &Offered) -> bool {
    let DataControlState { primary_changes, focus, .. } = &state.data_control;
    offer.change == *primary_changes || (offer.to.is_some() && offer.to == *focus)
}

/// `client` has the focus from now on and is offered the primary selection,
/// by an offer that says it was made to it.
pub fn focus_changed(state: &mut State, seat: &Seat<State>, client: Option<Client>) {
    let focus = client.as_ref().map(|client| client.id());
    if state.data_control.focus == focus {
        return;
    }
    state.data_control.focus = focus;
    let dh = state.dh.clone();
    let mimes = match &state.data_control.primary {
        Some(Primary::Host(mimes)) => Some(mimes.clone()),
        Some(Primary::Control(source)) if source.alive() => Some(source.mimes()),
        _ => None,
    };
    if let Some(mimes) = mimes {
        set_primary_focus(&dh, seat, None);
        set_primary_selection(&dh, seat, mimes, offered(state));
    }
    set_primary_focus(&dh, seat, client);
}

/// The primary selection is the host's now, or a client's with a window,
/// offering `mimes`; or with `None`, nothing's.
pub fn primary_changed(state: &mut State, host: bool, mimes: Option<Vec<String>>) {
    let new = mimes.map(|mimes| if host { Primary::Host(mimes) } else { Primary::Client(mimes) });
    if let Some(Primary::Control(old)) = std::mem::replace(&mut state.data_control.primary, new)
        && old.alive()
    {
        old.cancelled();
    }
    changed(state, Target::Primary);
}

/// The selections that programs hold, rather than the host, with what
/// each offers.
pub fn held(state: &State) -> Vec<(Target, Vec<String>)> {
    let mut held: Vec<(Target, Vec<String>)> =
        data_device::client_selection_mimes(state).map(|mimes| (Target::Clipboard, mimes)).into_iter().collect();
    match state.data_control.primary.as_ref() {
        Some(Primary::Client(mimes)) => held.push((Target::Primary, mimes.clone())),
        Some(Primary::Control(source)) if source.alive() => held.push((Target::Primary, source.mimes())),
        _ => {}
    }
    held
}

/// The source that is the primary selection, when one set here is.
pub fn primary_source(state: &State) -> Option<&dyn Source> {
    match state.data_control.primary.as_ref()? {
        Primary::Control(source) if source.alive() => Some(source.as_ref()),
        _ => None,
    }
}

fn device_added(state: &mut State, device: Box<dyn Device>) {
    for target in [Target::Clipboard, Target::Primary] {
        device.offer(&state.dh, target, mimes(state, target).as_deref());
    }
    state.data_control.devices.push(device);
}

fn set(state: &mut State, target: Target, source: Option<Box<dyn Source>>) {
    debug!("data control sets the {target:?} selection: {:?}", source.as_ref().map(|s| s.mimes()));
    match target {
        Target::Clipboard => data_device::set_control_selection(state, source),
        Target::Primary => {
            let mimes = source.as_ref().map(|source| source.mimes());
            let old = std::mem::replace(&mut state.data_control.primary, source.map(Primary::Control));
            if let Some(Primary::Control(old)) = old
                && old.alive()
            {
                old.cancelled();
            }
            // Clients with windows hear of it from smithay, which asks for
            // its data as it does for the host's.
            let seat = state.seat.clone();
            match mimes {
                Some(mimes) => {
                    next_primary(state);
                    set_primary_selection(&state.dh, &seat, mimes.clone(), offered(state));
                    state.push_last(Event::ClientSelection { target, mimes, again: false });
                }
                None => {
                    clear_primary_selection(&state.dh, &seat);
                    state.push(Event::ClientSelectionGone { target });
                }
            }
            changed(state, target);
        }
    }
}

fn source_gone(state: &mut State, source: &ObjectId) {
    data_device::control_source_gone(state, source);
    if matches!(&state.data_control.primary, Some(Primary::Control(held)) if held.object() == *source) {
        state.data_control.primary = None;
        let seat = state.seat.clone();
        clear_primary_selection(&state.dh, &seat);
        state.push(Event::ClientSelectionGone { target: Target::Primary });
        changed(state, Target::Primary);
    }
}

fn receive(state: &mut State, target: Target, mime: String, fd: OwnedFd) {
    debug!("data control reads the {target:?} selection as {mime}");
    match target {
        Target::Clipboard => data_device::read_selection(state, mime, fd),
        Target::Primary => match &state.data_control.primary {
            Some(Primary::Control(source)) if source.alive() => source.send(mime, fd.as_fd()),
            Some(Primary::Client(_)) => {
                if let Err(e) = request_primary_client_selection(&state.seat, mime, fd) {
                    debug!("primary selection read failed: {e:?}");
                }
            }
            Some(Primary::Host(mimes)) if mimes.contains(&mime) => {
                state.push(Event::ReadHostSelection { target, mime, fd: Fd(fd) })
            }
            _ => {}
        },
    }
}

/// One of the two protocols: its global at `$version`, whose devices have
/// the primary selection from version `$primary`.
macro_rules! protocol {
    (
        $name:ident, $version:expr, $primary:expr, $($path:ident)::+,
        $manager:ident :: $Manager:ident, $device:ident :: $Device:ident,
        $source:ident :: $Source:ident, $offer:ident :: $Offer:ident
    ) => {
        mod $name {
            use $($path)::+::{$device, $manager, $offer, $source};
            use $device::$Device;
            use $manager::$Manager;
            use $offer::$Offer;
            use $source::$Source;

            use super::*;

            pub fn global(dh: &DisplayHandle) -> GlobalId {
                dh.create_global::<State, $Manager, _>($version, ())
            }

            impl super::Source for $Source {
                fn mimes(&self) -> Vec<String> {
                    self.data::<SourceData>().map(|data| data.mimes.lock().unwrap().clone()).unwrap_or_default()
                }

                fn send(&self, mime: String, fd: BorrowedFd<'_>) {
                    $Source::send(self, mime, fd);
                }

                fn cancelled(&self) {
                    $Source::cancelled(self);
                }

                fn object(&self) -> ObjectId {
                    self.id()
                }

                fn alive(&self) -> bool {
                    self.is_alive()
                }
            }

            impl super::Device for $Device {
                fn offer(&self, dh: &DisplayHandle, target: Target, mimes: Option<&[String]>) {
                    if target == Target::Primary && self.version() < $primary {
                        return;
                    }
                    let offer = mimes.and_then(|mimes| {
                        let offer =
                            self.client()?.create_resource::<$Offer, Target, State>(dh, self.version(), target).ok()?;
                        self.data_offer(&offer);
                        for mime in mimes {
                            offer.offer(mime.clone());
                        }
                        Some(offer)
                    });
                    match target {
                        Target::Clipboard => self.selection(offer.as_ref()),
                        Target::Primary => self.primary_selection(offer.as_ref()),
                    }
                }

                fn object(&self) -> ObjectId {
                    self.id()
                }
            }

            impl GlobalDispatch<$Manager, ()> for State {
                fn bind(
                    _state: &mut State,
                    _dh: &DisplayHandle,
                    _client: &Client,
                    resource: New<$Manager>,
                    _data: &(),
                    data_init: &mut DataInit<'_, State>,
                ) {
                    data_init.init(resource, ());
                }

                // Only for programs that connected by themselves, as tools
                // run in a terminal do, when the host says: what a pane
                // starts has a window to copy and paste in, and isn't let
                // read the clipboard without one. Never for one in a sandbox.
                fn can_view(client: Client, _data: &()) -> bool {
                    client
                        .get_data::<ClientState>()
                        .is_some_and(|data| data.adopted.is_some() && data.data_control && !data.sandboxed())
                }
            }

            impl Dispatch<$Manager, ()> for State {
                fn request(
                    state: &mut State,
                    _client: &Client,
                    _resource: &$Manager,
                    request: $manager::Request,
                    _data: &(),
                    _dh: &DisplayHandle,
                    data_init: &mut DataInit<'_, State>,
                ) {
                    match request {
                        $manager::Request::CreateDataSource { id } => {
                            data_init.init(id, SourceData::default());
                        }
                        $manager::Request::GetDataDevice { id, seat: _ } => {
                            let device = data_init.init(id, ());
                            device_added(state, Box::new(device));
                            // For the host to say, the first time, that a
                            // program uses the clipboard this way.
                            state.push(Event::DataControl);
                        }
                        _ => {}
                    }
                }
            }

            impl Dispatch<$Device, ()> for State {
                fn request(
                    state: &mut State,
                    _client: &Client,
                    _resource: &$Device,
                    request: $device::Request,
                    _data: &(),
                    _dh: &DisplayHandle,
                    _data_init: &mut DataInit<'_, State>,
                ) {
                    let boxed = |source: Option<$Source>| source.map(|source| Box::new(source) as Box<dyn super::Source>);
                    match request {
                        $device::Request::SetSelection { source } => set(state, Target::Clipboard, boxed(source)),
                        $device::Request::SetPrimarySelection { source } => set(state, Target::Primary, boxed(source)),
                        _ => {}
                    }
                }

                fn destroyed(state: &mut State, _client: ClientId, resource: &$Device, _data: &()) {
                    let gone = resource.id();
                    state.data_control.devices.retain(|device| device.object() != gone);
                }
            }

            impl Dispatch<$Source, SourceData> for State {
                fn request(
                    _state: &mut State,
                    client: &Client,
                    _resource: &$Source,
                    request: $source::Request,
                    data: &SourceData,
                    dh: &DisplayHandle,
                    _data_init: &mut DataInit<'_, State>,
                ) {
                    if let $source::Request::Offer { mime_type } = request {
                        let mut mimes = data.mimes.lock().unwrap();
                        match mimes.len() < limits::TYPES {
                            true => mimes.push(mime_type),
                            false => limits::refuse(dh, Some(client.clone()), limits::TOO_MANY_TYPES),
                        }
                    }
                }

                fn destroyed(state: &mut State, _client: ClientId, resource: &$Source, _data: &SourceData) {
                    source_gone(state, &resource.id());
                }
            }

            impl Dispatch<$Offer, Target> for State {
                fn request(
                    state: &mut State,
                    _client: &Client,
                    _resource: &$Offer,
                    request: $offer::Request,
                    target: &Target,
                    _dh: &DisplayHandle,
                    _data_init: &mut DataInit<'_, State>,
                ) {
                    if let $offer::Request::Receive { mime_type, fd } = request {
                        receive(state, *target, mime_type, fd);
                    }
                }
            }
        }
    };
}

protocol!(
    ext,
    1,
    1,
    smithay::reexports::wayland_protocols::ext::data_control::v1::server,
    ext_data_control_manager_v1::ExtDataControlManagerV1,
    ext_data_control_device_v1::ExtDataControlDeviceV1,
    ext_data_control_source_v1::ExtDataControlSourceV1,
    ext_data_control_offer_v1::ExtDataControlOfferV1
);
protocol!(
    wlr,
    2,
    2,
    smithay::reexports::wayland_protocols_wlr::data_control::v1::server,
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
    zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
    zwlr_data_control_source_v1::ZwlrDataControlSourceV1,
    zwlr_data_control_offer_v1::ZwlrDataControlOfferV1
);
