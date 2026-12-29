//! `zwp_text_input_v3`, bridged to the host's input method. smithay's
//! version forwards to an input method client; here the input method is
//! the host's, which the view reaches through a `GtkIMMulticontext`.

use std::sync::Mutex;

use smithay::reexports::wayland_protocols::wp::text_input::zv3::server::zwp_text_input_manager_v3::{
    self, ZwpTextInputManagerV3,
};
use smithay::reexports::wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3::{
    self, ContentHint, ContentPurpose, ZwpTextInputV3,
};
use smithay::reexports::wayland_server::backend::{ClientId, GlobalId};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, WEnum,
};
use smithay::utils::{Logical, Rectangle};

use crate::proto::{Event, ImState, Rect};
use crate::state::State;

pub struct TextInputState {
    _global: GlobalId,
    inputs: Vec<ZwpTextInputV3>,
    focus: Option<WlSurface>,
    /// What GTK was last told.
    enabled: bool,
}

#[derive(Default)]
pub struct InputData {
    inner: Mutex<Inner>,
}

#[derive(Clone)]
struct Fields {
    enabled: bool,
    surrounding: Option<(String, i32, i32)>,
    hint: ContentHint,
    purpose: Option<ContentPurpose>,
    cursor: Option<Rectangle<i32, Logical>>,
}

impl Default for Fields {
    fn default() -> Self {
        Fields { enabled: false, surrounding: None, hint: ContentHint::empty(), purpose: None, cursor: None }
    }
}

#[derive(Default)]
struct Inner {
    pending: Fields,
    /// Set when enable or disable arrived since the last commit.
    pending_enable: Option<bool>,
    current: Fields,
    commits: u32,
    entered: Option<WlSurface>,
}

impl TextInputState {
    pub fn new(dh: &DisplayHandle) -> Self {
        let global = dh.create_global::<State, ZwpTextInputManagerV3, _>(1, ());
        TextInputState { _global: global, inputs: Vec::new(), focus: None, enabled: false }
    }
}

fn inner(input: &ZwpTextInputV3) -> std::sync::MutexGuard<'_, Inner> {
    input.data::<InputData>().unwrap().inner.lock().unwrap()
}

fn same_client(input: &ZwpTextInputV3, surface: &WlSurface) -> bool {
    input.client().zip(surface.client()).is_some_and(|(a, b)| a.id() == b.id())
}

/// The text input of the focused surface that has text input turned on.
fn active(state: &State) -> Option<ZwpTextInputV3> {
    let focus = state.text_input.focus.as_ref()?;
    state.text_input.inputs.iter().find(|i| same_client(i, focus) && inner(i).current.enabled).cloned()
}

fn im_state(state: &State, input: &ZwpTextInputV3) -> ImState {
    let inner = inner(input);
    let origin = inner.entered.as_ref().and_then(|s| state.surface_origin(s));
    let cursor = inner.current.cursor.zip(origin).map(|(mut r, o)| {
        r.loc += o;
        r
    });
    ImState {
        surrounding: inner.current.surrounding.clone(),
        hint: inner.current.hint.bits(),
        purpose: inner.current.purpose.map(|purpose| purpose as u32),
        cursor: cursor.map(|r| Rect::new(r.loc.x, r.loc.y, r.size.w, r.size.h)),
    }
}

/// Keyboard focus moved: text inputs follow it.
pub fn focus_changed(state: &mut State, surface: Option<WlSurface>) {
    if state.text_input.focus == surface {
        return;
    }
    if let Some(old) = state.text_input.focus.take() {
        for input in state.text_input.inputs.iter().filter(|i| same_client(i, &old)) {
            let mut inner = inner(input);
            if inner.entered.take().is_some() && old.is_alive() {
                input.leave(&old);
            }
        }
    }
    if let Some(new) = &surface {
        for input in state.text_input.inputs.iter().filter(|i| same_client(i, new)) {
            inner(input).entered = Some(new.clone());
            input.enter(new);
        }
    }
    state.text_input.focus = surface;
    sync_gtk(state);
}

/// Tell GTK whether the focused client wants the input method now.
fn sync_gtk(state: &mut State) {
    match active(state) {
        Some(input) => {
            let im = im_state(state, &input);
            if !state.text_input.enabled {
                state.text_input.enabled = true;
                state.push(Event::ImEnable(true));
            }
            state.push_last(Event::ImUpdate(im));
        }
        None => {
            if state.text_input.enabled {
                state.text_input.enabled = false;
                state.push(Event::ImEnable(false));
            }
        }
    }
}

fn done(input: &ZwpTextInputV3) {
    let serial = inner(input).commits;
    input.done(serial);
}

/// The input method committed text.
pub fn commit_string(state: &mut State, text: &str) {
    if let Some(input) = active(state) {
        input.preedit_string(None, 0, 0);
        input.commit_string(Some(text.to_owned()));
        done(&input);
    }
}

/// The input method's preedit changed. `cursor` is a byte offset into
/// `text`.
pub fn preedit(state: &mut State, text: &str, cursor: i32) {
    if let Some(input) = active(state) {
        if text.is_empty() {
            input.preedit_string(None, 0, 0);
        } else {
            input.preedit_string(Some(text.to_owned()), cursor, cursor);
        }
        done(&input);
    }
}

/// The input method wants text around the cursor deleted.
pub fn delete_surrounding(state: &mut State, offset: i32, chars: i32) {
    let Some(input) = active(state) else { return };
    let Some((text, cursor, _)) = inner(&input).current.surrounding.clone() else { return };
    let Some((before, after)) = byte_lengths(&text, cursor.max(0) as usize, offset, chars) else { return };
    input.delete_surrounding_text(before as u32, after as u32);
    done(&input);
}

/// GTK counts what to delete in characters from the cursor; the protocol
/// counts bytes either side of it, and has no way to say text apart from it.
fn byte_lengths(text: &str, cursor: usize, offset: i32, chars: i32) -> Option<(usize, usize)> {
    let cursor = cursor.min(text.len());
    let end = offset.saturating_add(chars);
    if offset > 0 || end < 0 {
        return None;
    }
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let (before, after) = text.split_at(cursor);
    let back = offset.unsigned_abs() as usize;
    let before_len = before.chars().rev().take(back).map(char::len_utf8).sum();
    let forward = end as usize;
    let after_len = after.chars().take(forward).map(char::len_utf8).sum();
    Some((before_len, after_len))
}

/// The text around the cursor as a client gives it, unless the cursor or the
/// other end of the selection isn't in it: an input method takes both for
/// offsets into the text.
fn surrounding(text: String, cursor: i32, anchor: i32) -> Option<(String, i32, i32)> {
    let inside = |at: i32| usize::try_from(at).is_ok_and(|at| text.is_char_boundary(at));
    (inside(cursor) && inside(anchor)).then_some((text, cursor, anchor))
}

impl GlobalDispatch<ZwpTextInputManagerV3, ()> for State {
    fn bind(
        _state: &mut State,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwpTextInputManagerV3>,
        _global_data: &(),
        data_init: &mut DataInit<'_, State>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwpTextInputManagerV3, ()> for State {
    fn request(
        state: &mut State,
        _client: &Client,
        _resource: &ZwpTextInputManagerV3,
        request: zwp_text_input_manager_v3::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        if let zwp_text_input_manager_v3::Request::GetTextInput { id, seat: _ } = request {
            let input = data_init.init(id, InputData::default());
            if let Some(focus) = state.text_input.focus.clone().filter(|f| same_client(&input, f)) {
                inner(&input).entered = Some(focus.clone());
                input.enter(&focus);
            }
            state.text_input.inputs.push(input);
        }
    }
}

impl Dispatch<ZwpTextInputV3, InputData> for State {
    fn request(
        state: &mut State,
        _client: &Client,
        resource: &ZwpTextInputV3,
        request: zwp_text_input_v3::Request,
        data: &InputData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        let mut inner = data.inner.lock().unwrap();
        match request {
            zwp_text_input_v3::Request::Enable => {
                // Enabling resets the text field's state.
                inner.pending = Fields { enabled: true, ..Fields::default() };
                inner.pending_enable = Some(true);
            }
            zwp_text_input_v3::Request::Disable => {
                inner.pending.enabled = false;
                inner.pending_enable = Some(false);
            }
            zwp_text_input_v3::Request::SetSurroundingText { text, cursor, anchor } => {
                inner.pending.surrounding = surrounding(text, cursor, anchor);
            }
            zwp_text_input_v3::Request::SetContentType { hint, purpose } => {
                inner.pending.hint = match hint {
                    WEnum::Value(h) => h,
                    WEnum::Unknown(b) => ContentHint::from_bits_truncate(b),
                };
                inner.pending.purpose = match purpose {
                    WEnum::Value(p) => Some(p),
                    WEnum::Unknown(_) => None,
                };
            }
            zwp_text_input_v3::Request::SetCursorRectangle { x, y, width, height } => {
                inner.pending.cursor = Some(Rectangle::new((x, y).into(), (width.max(0), height.max(0)).into()));
            }
            zwp_text_input_v3::Request::Commit => {
                inner.commits = inner.commits.wrapping_add(1);
                if inner.pending_enable.take().is_none() {
                    inner.pending.enabled = inner.current.enabled;
                }
                inner.current = inner.pending.clone();
                let focused = inner.entered.is_some();
                drop(inner);
                if focused {
                    sync_gtk(state);
                }
                return;
            }
            _ => {}
        }
        let _ = resource;
    }

    fn destroyed(state: &mut State, _client: ClientId, resource: &ZwpTextInputV3, _data: &InputData) {
        state.text_input.inputs.retain(|i| i != resource);
        sync_gtk(state);
    }
}

#[cfg(test)]
mod tests {
    use super::{byte_lengths, surrounding};

    #[test]
    fn a_cursor_outside_the_text_says_nothing() {
        let text = || "héllo".to_string();
        assert_eq!(surrounding(text(), 3, 6), Some((text(), 3, 6)));
        for (cursor, anchor) in [(7, 0), (0, 7), (-1, 0), (0, i32::MIN), (2, 0)] {
            assert_eq!(surrounding(text(), cursor, anchor), None);
        }
    }

    #[test]
    fn deletes_whole_characters_before_the_cursor() {
        // "hé|llo": two characters back are three bytes
        assert_eq!(byte_lengths("héllo", 3, -2, 2), Some((3, 0)));
    }

    #[test]
    fn deletes_around_the_cursor() {
        // "a你|好b": one character each side
        assert_eq!(byte_lengths("a你好b", 4, -1, 2), Some((3, 3)));
    }

    // The protocol has just what touches the cursor.
    #[test]
    fn leaves_text_apart_from_the_cursor() {
        assert_eq!(byte_lengths("hello", 2, 1, 1), None);
        assert_eq!(byte_lengths("hello", 3, -3, 1), None);
        assert_eq!(byte_lengths("hello", 2, 0, 1), Some((0, 1)));
        assert_eq!(byte_lengths("hello", 2, -1, 1), Some((1, 0)));
    }

    #[test]
    fn refuses_a_cursor_inside_a_character() {
        assert_eq!(byte_lengths("é", 1, -1, 1), None);
    }
}
