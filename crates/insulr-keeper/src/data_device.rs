//! `wl_data_device_manager`: the clipboard and drag and drop.
//!
//! smithay has an implementation, but it runs drags inside the compositor
//! and cancels the client's source as soon as the drag leaves its control.
//! Here every drag a client starts is handed to GTK as a real `GdkDrag`, and
//! every GTK drag over the widget is offered to the client under the pointer,
//! so drags work between clients, GTK and other desktop programs alike.

use std::os::fd::OwnedFd;
use std::sync::Mutex;

use smithay::input::pointer::MotionEvent;
use smithay::reexports::wayland_server::backend::{ClientId, GlobalId, ObjectId};
use smithay::reexports::wayland_server::protocol::wl_data_device::{self, WlDataDevice};
use smithay::reexports::wayland_server::protocol::wl_data_device_manager::{self, DndAction, WlDataDeviceManager};
use smithay::reexports::wayland_server::protocol::wl_data_offer::{self, WlDataOffer};
use smithay::reexports::wayland_server::protocol::wl_data_source::{self, WlDataSource};
use smithay::reexports::wayland_server::protocol::wl_seat::WlSeat;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};
use smithay::utils::{Logical, Point, SERIAL_COUNTER, Serial};
use smithay::wayland::compositor::give_role;
use tracing::debug;

use crate::proto::{Event, Fd, Target, ViewId};
use crate::state::{ClientState, State};
use crate::{data_control, limits};

const DND_ICON_ROLE: &str = "dnd_icon";

pub struct DataDeviceState {
    _global: GlobalId,
    devices: Vec<WlDataDevice>,
    selection: Option<Selection>,
    /// How often it has changed.
    changes: u64,
    focus: Option<ClientId>,
    drag: Option<ClientDrag>,
    drop: Option<HostDrop>,
    /// The client drag's drop performed event waits for our own drop.
    drop_performed_pending: bool,
}

enum Selection {
    Client(WlDataSource),
    Host(Vec<String>),
    /// A source set through data control (see `data_control`).
    Control(Box<dyn data_control::Source>),
}

/// A drag a client started, now running as a GTK drag.
struct ClientDrag {
    source: WlDataSource,
    icon: Option<WlSurface>,
    /// Where the icon's top-left is relative to the pointer.
    icon_offset: Point<i32, Logical>,
}

/// A GTK drag over the widget, offered to the client under the pointer.
struct HostDrop {
    /// The view the drag is over.
    view: ViewId,
    mimes: Vec<String>,
    actions: DndAction,
    target: Option<(WlSurface, Vec<WlDataOffer>)>,
    accepted: bool,
    chosen: DndAction,
    dropped: bool,
    received: bool,
    /// The action GTK was last told about.
    reported: DndAction,
    action_sent: bool,
}

#[derive(Default)]
pub struct SourceData {
    inner: Mutex<SourceInner>,
}

struct SourceInner {
    mimes: Vec<String>,
    actions: DndAction,
}

impl Default for SourceInner {
    fn default() -> Self {
        SourceInner { mimes: Vec::new(), actions: DndAction::empty() }
    }
}

pub struct DeviceData {
    _seat: WlSeat,
}

pub enum OfferData {
    /// Of the clipboard as it was at this one of its changes.
    Selection(u64),
    Drop,
}

impl DataDeviceState {
    pub fn new(dh: &DisplayHandle) -> Self {
        let global = dh.create_global::<State, WlDataDeviceManager, _>(3, ());
        DataDeviceState {
            _global: global,
            devices: Vec::new(),
            selection: None,
            changes: 0,
            focus: None,
            drag: None,
            drop: None,
            drop_performed_pending: false,
        }
    }

    pub fn drag_icon(&self) -> Option<WlSurface> {
        self.drag.as_ref().and_then(|d| d.icon.clone())
    }

    pub fn client_drag_active(&self) -> bool {
        self.drag.is_some()
    }

    pub fn icon_offset(&self) -> (i32, i32) {
        self.drag.as_ref().map(|d| (d.icon_offset.x, d.icon_offset.y)).unwrap_or_default()
    }
}

/// The drag icon moves relative to the pointer by its attach offsets.
pub fn icon_committed(state: &mut State, surface: &WlSurface) {
    use smithay::wayland::compositor::{SurfaceAttributes, with_states};
    let Some(drag) = state.data_device.drag.as_mut() else { return };
    if drag.icon.as_ref() != Some(surface) {
        return;
    }
    let delta =
        with_states(surface, |states| states.cached_state.get::<SurfaceAttributes>().current().buffer_delta.take());
    if let Some(delta) = delta {
        drag.icon_offset += delta;
    }
}

fn source_mimes(source: &WlDataSource) -> Vec<String> {
    source.data::<SourceData>().map(|d| d.inner.lock().unwrap().mimes.clone()).unwrap_or_default()
}

fn source_actions(source: &WlDataSource) -> DndAction {
    source.data::<SourceData>().map(|d| d.inner.lock().unwrap().actions).unwrap_or(DndAction::empty())
}

/// Pick the action a drop performs: the target's preference if the source
/// allows it, else copy, move or ask in that order.
pub fn choose_action(available: DndAction, preferred: DndAction) -> DndAction {
    if !preferred.is_empty() && available.contains(preferred) {
        return preferred;
    }
    for action in [DndAction::Copy, DndAction::Move, DndAction::Ask] {
        if available.contains(action) {
            return action;
        }
    }
    DndAction::empty()
}

fn devices_of(state: &State, client: &ClientId) -> Vec<WlDataDevice> {
    state.data_device.devices.iter().filter(|d| d.client().is_some_and(|c| &c.id() == client)).cloned().collect()
}

/// What the clipboard offers, whoever holds it.
pub fn selection_mimes(state: &State) -> Option<Vec<String>> {
    match &state.data_device.selection {
        None => None,
        Some(Selection::Client(source)) => Some(source_mimes(source)),
        Some(Selection::Host(mimes)) => Some(mimes.clone()),
        Some(Selection::Control(source)) => Some(source.mimes()),
    }
}

/// What the clipboard offers while a program holds it.
pub fn client_selection_mimes(state: &State) -> Option<Vec<String>> {
    match &state.data_device.selection {
        Some(Selection::Client(source)) if source.is_alive() => Some(source_mimes(source)),
        Some(Selection::Control(source)) if source.alive() => Some(source.mimes()),
        _ => None,
    }
}

/// Send the current selection to every data device of `client`.
fn offer_selection(state: &State, client: &ClientId) {
    let mimes = selection_mimes(state);
    for device in devices_of(state, client) {
        if let Some(client) = device.client() {
            send_selection_to(state, &client, &device, mimes.as_deref());
        }
    }
}

fn send_selection_to(state: &State, client: &Client, device: &WlDataDevice, mimes: Option<&[String]>) {
    debug!("offering the clipboard to {:?}: {mimes:?}", client.id());
    let Some(mimes) = mimes else {
        device.selection(None);
        return;
    };
    let Ok(offer) = client.create_resource::<WlDataOffer, OfferData, State>(
        &state.dh,
        device.version(),
        OfferData::Selection(state.data_device.changes),
    ) else {
        return;
    };
    device.data_offer(&offer);
    for mime in mimes {
        offer.offer(mime.clone());
    }
    device.selection(Some(&offer));
}

pub fn focus_changed(state: &mut State, client: Option<Client>) {
    let id = client.map(|c| c.id());
    debug!("clipboard focus {id:?} (was {:?})", state.data_device.focus);
    if state.data_device.focus == id {
        return;
    }
    state.data_device.focus = id.clone();
    if let Some(id) = id {
        offer_selection(state, &id);
    }
}

/// A client whose source stops being the selection is told so; until then
/// it pastes its own data without asking for the offer.
fn replace_selection(state: &mut State, new: Option<Selection>) {
    let old = std::mem::replace(&mut state.data_device.selection, new);
    state.data_device.changes += 1;
    match old {
        Some(Selection::Client(old)) => {
            let kept = matches!(&state.data_device.selection, Some(Selection::Client(s)) if *s == old);
            if !kept && old.is_alive() {
                old.cancelled();
            }
        }
        Some(Selection::Control(old)) => {
            let kept =
                matches!(&state.data_device.selection, Some(Selection::Control(s)) if s.object() == old.object());
            if !kept && old.alive() {
                old.cancelled();
            }
        }
        _ => {}
    }
    data_control::changed(state, Target::Clipboard);
}

/// A source set through data control is the clipboard now, or with
/// `None`, nothing is.
pub fn set_control_selection(state: &mut State, source: Option<Box<dyn data_control::Source>>) {
    match source {
        Some(source) => {
            let mimes = source.mimes();
            replace_selection(state, Some(Selection::Control(source)));
            state.push_last(Event::ClientSelection { target: Target::Clipboard, mimes, again: false });
        }
        None => {
            replace_selection(state, None);
            state.push(Event::ClientSelectionGone { target: Target::Clipboard });
        }
    }
    if let Some(focus) = state.data_device.focus.clone() {
        offer_selection(state, &focus);
    }
}

/// A source set through data control went away.
pub fn control_source_gone(state: &mut State, source: &ObjectId) {
    if matches!(&state.data_device.selection, Some(Selection::Control(held)) if held.object() == *source) {
        state.data_device.selection = None;
        state.push(Event::ClientSelectionGone { target: Target::Clipboard });
        if let Some(focus) = state.data_device.focus.clone() {
            offer_selection(state, &focus);
        }
        data_control::changed(state, Target::Clipboard);
    }
}

/// A client reads the clipboard as `mime` into `fd`: from the client that
/// holds it, or from the host.
pub fn read_selection(state: &mut State, mime: String, fd: OwnedFd) {
    use std::os::fd::AsFd;
    match &state.data_device.selection {
        Some(Selection::Client(source)) if source.is_alive() => source.send(mime, fd.as_fd()),
        Some(Selection::Control(source)) if source.alive() => source.send(mime, fd.as_fd()),
        Some(Selection::Host(mimes)) if mimes.contains(&mime) => {
            state.push(Event::ReadHostSelection { target: Target::Clipboard, mime, fd: Fd(fd) })
        }
        _ => {}
    }
}

/// GTK's clipboard changed to something no client of ours owns.
pub fn set_host_selection(state: &mut State, mimes: Vec<String>) {
    debug!("host clipboard: {mimes:?}");
    replace_selection(state, Some(Selection::Host(mimes)));
    if let Some(focus) = state.data_device.focus.clone() {
        offer_selection(state, &focus);
    }
}

/// GTK wants the client's clipboard contents.
pub fn request_client_selection(state: &mut State, mime: String, fd: OwnedFd) {
    use std::os::fd::AsFd;
    match &state.data_device.selection {
        Some(Selection::Client(source)) if source.is_alive() => source.send(mime, fd.as_fd()),
        Some(Selection::Control(source)) if source.alive() => source.send(mime, fd.as_fd()),
        _ => debug!("clipboard read with no client selection"),
    }
}

// ---- client drags handed to GTK

/// The GTK drag picked a different action.
pub fn drag_action(state: &mut State, action: DndAction) {
    debug!("GTK drag action {action:?}");
    if let Some(drag) = &state.data_device.drag {
        if drag.source.version() >= wl_data_source::EVT_ACTION_SINCE {
            drag.source.action(action);
        }
        drag.source.target(if action.is_empty() { None } else { source_mimes(&drag.source).first().cloned() });
    }
}

pub fn send_drag_data(state: &mut State, mime: String, fd: OwnedFd) {
    use std::os::fd::AsFd;
    if let Some(drag) = &state.data_device.drag {
        drag.source.send(mime, fd.as_fd());
    } else {
        debug!("drag data asked for after the drag ended");
    }
}

pub fn drag_dropped(state: &mut State) {
    debug!("GTK drag dropped");
    // When the drop lands on this widget, GTK reports it to the drag source
    // before the drop target hears of it. Clients expect the target's drop
    // first, so wait for it.
    if state.data_device.drop.as_ref().is_some_and(|d| !d.dropped && d.target.is_some()) {
        state.data_device.drop_performed_pending = true;
        return;
    }
    send_drop_performed(state);
}

fn send_drop_performed(state: &mut State) {
    if let Some(drag) = &state.data_device.drag
        && drag.source.version() >= wl_data_source::EVT_DND_DROP_PERFORMED_SINCE
    {
        drag.source.dnd_drop_performed();
    }
}

/// The GTK drag ended. `finished` is false when it was canceled.
pub fn drag_ended(state: &mut State, finished: bool) {
    debug!("GTK drag ended (finished: {finished})");
    if std::mem::take(&mut state.data_device.drop_performed_pending) {
        send_drop_performed(state);
    }
    if let Some(drag) = state.data_device.drag.take() {
        if finished && drag.source.version() >= wl_data_source::EVT_DND_FINISHED_SINCE {
            drag.source.dnd_finished();
        } else if !finished {
            drag.source.cancelled();
        }
    }
    // GTK swallowed the button release; let the seat forget the press.
    let pointer = state.pointer.clone();
    let time = state.now();
    for button in std::mem::take(&mut state.pressed) {
        use smithay::backend::input::ButtonState;
        use smithay::input::pointer::ButtonEvent;
        pointer.button(
            state,
            &ButtonEvent { button, state: ButtonState::Released, serial: SERIAL_COUNTER.next_serial(), time },
        );
    }
    pointer.frame(state);
    state.release_focus();
    state.push(Event::DragEnded);
    state.redraw();
}

// ---- GTK drags over the widget

pub fn drop_enter(state: &mut State, view: ViewId, mimes: Vec<String>, actions: DndAction, pos: Point<f64, Logical>) {
    drop_leave(state);
    state.data_device.drop = Some(HostDrop {
        view,
        mimes,
        actions,
        target: None,
        accepted: false,
        chosen: DndAction::empty(),
        dropped: false,
        received: false,
        reported: DndAction::empty(),
        action_sent: false,
    });
    drop_motion(state, pos);
}

pub fn drop_motion(state: &mut State, pos: Point<f64, Logical>) {
    let Some(view) = state.data_device.drop.as_ref().map(|d| d.view) else { return };
    let under = state.surface_under(view, pos);
    let time = state.now();
    let Some(drop) = state.data_device.drop.as_ref() else { return };
    let current = drop.target.as_ref().map(|(s, _)| s.clone());
    match under {
        Some((surface, origin)) if Some(&surface) == current.as_ref() => {
            let local = pos - origin;
            let client = surface.client().map(|c| c.id());
            if let Some(client) = client {
                for device in devices_of(state, &client) {
                    device.motion(time, local.x, local.y);
                }
            }
        }
        under => {
            leave_target(state);
            if let Some((surface, origin)) = under {
                enter_target(state, surface, pos - origin);
            }
        }
    }
}

fn leave_target(state: &mut State) {
    let Some(drop) = state.data_device.drop.as_mut() else { return };
    let Some((surface, _offers)) = drop.target.take() else { return };
    drop.accepted = false;
    drop.chosen = DndAction::empty();
    drop.action_sent = false;
    if let Some(client) = surface.client() {
        for device in devices_of(state, &client.id()) {
            device.leave();
        }
    }
    report_drop(state);
}

/// Tell GTK what the client would do with the drop, when that changed.
fn report_drop(state: &mut State) {
    let Some(drop) = state.data_device.drop.as_mut() else { return };
    let action = if drop.accepted { drop.chosen } else { DndAction::empty() };
    if action != drop.reported {
        drop.reported = action;
        let view = drop.view;
        state.push_to(Some(view), Event::DropStatus { action: action.bits() });
    }
}

fn enter_target(state: &mut State, surface: WlSurface, local: Point<f64, Logical>) {
    let Some(client) = surface.client() else { return };
    let (mimes, actions) = match &state.data_device.drop {
        Some(d) => (d.mimes.clone(), d.actions),
        None => return,
    };
    let serial = SERIAL_COUNTER.next_serial();
    let mut offers = Vec::new();
    for device in devices_of(state, &client.id()) {
        let Ok(offer) =
            client.create_resource::<WlDataOffer, OfferData, State>(&state.dh, device.version(), OfferData::Drop)
        else {
            continue;
        };
        device.data_offer(&offer);
        for mime in &mimes {
            offer.offer(mime.clone());
        }
        if offer.version() >= wl_data_offer::EVT_SOURCE_ACTIONS_SINCE {
            offer.source_actions(actions);
        }
        device.enter(serial.into(), &surface, local.x, local.y, Some(&offer));
        offers.push(offer);
    }
    if let Some(drop) = state.data_device.drop.as_mut() {
        drop.target = Some((surface, offers));
    }
}

pub fn drop_leave(state: &mut State) {
    if state.data_device.drop.as_ref().is_some_and(|d| d.dropped) {
        return;
    }
    leave_target(state);
    state.data_device.drop = None;
}

/// The user dropped over the widget. Returns whether the client takes it.
pub fn drop_perform(state: &mut State) -> bool {
    state.used(state.data_device.drop.as_ref().map(|drop| drop.view));
    let Some(drop) = state.data_device.drop.as_mut() else { return false };
    let takes = drop.accepted && !drop.chosen.is_empty();
    let target = drop.target.as_ref().map(|(s, _)| s.clone());
    if !takes {
        drop_leave(state);
        if std::mem::take(&mut state.data_device.drop_performed_pending) {
            send_drop_performed(state);
        }
        return false;
    }
    drop.dropped = true;
    if let Some(client) = target.and_then(|s| s.client()) {
        for device in devices_of(state, &client.id()) {
            device.drop();
            // The drag is over for the client, which goes on reading from
            // the offer: compositors say so with a leave after the drop,
            // and Chromium starts no drag of its own until it has had one.
            device.leave();
        }
    }
    if std::mem::take(&mut state.data_device.drop_performed_pending) {
        send_drop_performed(state);
    }
    true
}

fn offer_is_current(state: &State, offer: &WlDataOffer) -> bool {
    state
        .data_device
        .drop
        .as_ref()
        .and_then(|d| d.target.as_ref())
        .is_some_and(|(_, offers)| offers.iter().any(|o| o == offer))
}

// ---- protocol

impl GlobalDispatch<WlDataDeviceManager, ()> for State {
    fn bind(
        _state: &mut State,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<WlDataDeviceManager>,
        _global_data: &(),
        data_init: &mut DataInit<'_, State>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WlDataDeviceManager, ()> for State {
    fn request(
        state: &mut State,
        client: &Client,
        _resource: &WlDataDeviceManager,
        request: wl_data_device_manager::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        match request {
            wl_data_device_manager::Request::CreateDataSource { id } => {
                data_init.init(id, SourceData::default());
            }
            wl_data_device_manager::Request::GetDataDevice { id, seat } => {
                let device = data_init.init(id, DeviceData { _seat: seat });
                state.data_device.devices.push(device);
                if state.data_device.focus.as_ref() == Some(&client.id()) {
                    offer_selection(state, &client.id());
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlDataSource, SourceData> for State {
    fn request(
        _state: &mut State,
        client: &Client,
        _resource: &WlDataSource,
        request: wl_data_source::Request,
        data: &SourceData,
        dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        let mut inner = data.inner.lock().unwrap();
        match request {
            wl_data_source::Request::Offer { mime_type } => match inner.mimes.len() < limits::TYPES {
                true => inner.mimes.push(mime_type),
                false => limits::refuse(dh, Some(client.clone()), limits::TOO_MANY_TYPES),
            },
            wl_data_source::Request::SetActions { dnd_actions } => {
                inner.actions = match dnd_actions {
                    WEnum::Value(a) => a,
                    WEnum::Unknown(bits) => DndAction::from_bits_truncate(bits),
                };
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut State, _client: ClientId, resource: &WlDataSource, _data: &SourceData) {
        if matches!(&state.data_device.selection, Some(Selection::Client(s)) if s == resource) {
            state.data_device.selection = None;
            state.push(Event::ClientSelectionGone { target: Target::Clipboard });
            if let Some(focus) = state.data_device.focus.clone() {
                offer_selection(state, &focus);
            }
            data_control::changed(state, Target::Clipboard);
        }
    }
}

impl Dispatch<WlDataDevice, DeviceData> for State {
    fn request(
        state: &mut State,
        client: &Client,
        resource: &WlDataDevice,
        request: wl_data_device::Request,
        _data: &DeviceData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        match request {
            wl_data_device::Request::StartDrag { source, origin: _, icon, serial } => {
                start_drag(state, resource, source, icon, Serial::from(serial));
            }
            wl_data_device::Request::SetSelection { source, serial: _ } => {
                // Any of our clients may set it: they are all the program
                // the user is running here. One in a sandbox may while it's
                // being used.
                let sandboxed = client.get_data::<ClientState>().is_some_and(ClientState::sandboxed);
                if sandboxed && !state.at_hand(Some(client)) {
                    debug!("selection refused: the sandboxed program isn't being used");
                    if let Some(source) = source {
                        source.cancelled();
                    }
                    return;
                }
                match source {
                    Some(source) => {
                        let mimes = source_mimes(&source);
                        replace_selection(state, Some(Selection::Client(source)));
                        state.push_last(Event::ClientSelection { target: Target::Clipboard, mimes, again: false });
                    }
                    None => {
                        replace_selection(state, None);
                        state.push(Event::ClientSelectionGone { target: Target::Clipboard });
                    }
                }
                if let Some(focus) = state.data_device.focus.clone() {
                    offer_selection(state, &focus);
                }
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut State, _client: ClientId, resource: &WlDataDevice, _data: &DeviceData) {
        state.data_device.devices.retain(|d| d != resource);
    }
}

fn start_drag(
    state: &mut State,
    device: &WlDataDevice,
    source: Option<WlDataSource>,
    icon: Option<WlSurface>,
    serial: Serial,
) {
    let pointer = state.pointer.clone();
    if !pointer.has_grab(serial) {
        debug!("drag refused: no button held for serial {serial:?}");
        if let Some(source) = source {
            source.cancelled();
        }
        return;
    }
    if let Some(icon) = &icon
        && give_role(icon, DND_ICON_ROLE).is_err()
    {
        device.post_error(wl_data_device::Error::Role, "the drag icon already has another role");
        return;
    }
    let Some(source) = source else {
        // A drag inside one client with no data. Browsers and toolkits all
        // send a source; there is nothing to hand to GTK without one.
        debug!("drag without a data source ignored");
        return;
    };
    let mimes = source_mimes(&source);
    let actions = source_actions(&source);
    state.data_device.drag = Some(ClientDrag { source, icon: icon.clone(), icon_offset: (0, 0).into() });
    // During a drag no client has the pointer; GTK delivers the drag's
    // motion to drop targets instead.
    let time = state.now();
    pointer.unset_grab(state, serial, time);
    let location = pointer.current_location();
    pointer.motion(state, None, &MotionEvent { location, serial: SERIAL_COUNTER.next_serial(), time });
    pointer.frame(state);
    let view = state.pointer_view;
    let icon = icon.map(|icon| state.surface_id(&icon));
    let at = state.pointer_pos.map(|at| (at.x, at.y));
    state.redraw();
    let offset = state.data_device.icon_offset();
    state.push_to(view, Event::StartDrag { mimes, actions: actions.bits(), icon, offset, at });
}

impl Dispatch<WlDataOffer, OfferData> for State {
    fn request(
        state: &mut State,
        client: &Client,
        resource: &WlDataOffer,
        request: wl_data_offer::Request,
        data: &OfferData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        match (data, request) {
            (OfferData::Selection(of), wl_data_offer::Request::Receive { mime_type, fd }) => {
                // A program with the focus is offered each change, and may
                // ask by the offer before.
                if *of != state.data_device.changes && state.data_device.focus != Some(client.id()) {
                    debug!("clipboard refused: it changed since it was offered");
                    return;
                }
                debug!("client reads the clipboard as {mime_type}");
                read_selection(state, mime_type, fd);
            }
            (OfferData::Drop, request) => {
                if !offer_is_current(state, resource) {
                    return;
                }
                let v3 = resource.version() >= 3;
                match request {
                    wl_data_offer::Request::Accept { serial: _, mime_type } => {
                        let Some(drop) = state.data_device.drop.as_mut() else { return };
                        drop.accepted = mime_type.is_some();
                        if !v3 && drop.accepted {
                            drop.chosen = choose_action(drop.actions, DndAction::Copy);
                        }
                        report_drop(state);
                    }
                    wl_data_offer::Request::SetActions { dnd_actions, preferred_action } => {
                        let bits = |a: WEnum<DndAction>| match a {
                            WEnum::Value(a) => a,
                            WEnum::Unknown(b) => DndAction::from_bits_truncate(b),
                        };
                        let Some(drop) = state.data_device.drop.as_mut() else { return };
                        let chosen = choose_action(drop.actions & bits(dnd_actions), bits(preferred_action));
                        // the action event goes out only on a change; clients
                        // answer it with set_actions
                        if chosen != drop.chosen || !drop.action_sent {
                            drop.chosen = chosen;
                            drop.action_sent = true;
                            resource.action(chosen);
                        }
                        report_drop(state);
                    }
                    wl_data_offer::Request::Receive { mime_type, fd } => {
                        let Some(drop) = state.data_device.drop.as_mut() else { return };
                        if !drop.mimes.contains(&mime_type) {
                            return;
                        }
                        drop.received = true;
                        let view = drop.view;
                        state.push_to(Some(view), Event::ReadDrop { mime: mime_type, fd: Fd(fd) });
                    }
                    wl_data_offer::Request::Finish => {
                        let drop = state.data_device.drop.take();
                        let action = drop.as_ref().map(|d| d.chosen).unwrap_or(DndAction::empty());
                        state.push_to(drop.map(|d| d.view), Event::FinishDrop { action: action.bits() });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn destroyed(state: &mut State, _client: ClientId, resource: &WlDataOffer, data: &OfferData) {
        if !matches!(data, OfferData::Drop) || !offer_is_current(state, resource) {
            return;
        }
        // Clients before version 3 never call finish; take the end of the
        // offer after a drop as the end of the transfer.
        if let Some(drop) = state.data_device.drop.as_ref().filter(|d| d.dropped) {
            let action = if drop.received { drop.chosen } else { DndAction::empty() };
            let view = drop.view;
            state.data_device.drop = None;
            state.push_to(Some(view), Event::FinishDrop { action: action.bits() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_targets_preference_wins_when_allowed() {
        assert_eq!(choose_action(DndAction::Copy | DndAction::Move, DndAction::Move), DndAction::Move);
        assert_eq!(choose_action(DndAction::Copy, DndAction::Move), DndAction::Copy);
        assert_eq!(choose_action(DndAction::Ask | DndAction::Move, DndAction::empty()), DndAction::Move);
        assert_eq!(choose_action(DndAction::empty(), DndAction::Copy), DndAction::empty());
    }
}
