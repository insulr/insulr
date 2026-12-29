//! What the views ask of the state: each [`Request`] is done here, on the
//! state alone. The few that need more than the state (starting programs,
//! taking connections) are the server's.

use smithay::input::keyboard::ModifiersState;
use smithay::reexports::wayland_server::protocol::wl_data_device_manager::DndAction;
use smithay::utils::{Logical, Point, Rectangle, Size};
use smithay::wayland::shell::xdg::XdgShellHandler;
use tracing::debug;

use crate::proto::{Held, Mods, Request, TouchPhase, button_held};
use crate::state::State;
use crate::{data_device, foreign, text_input};

fn modifiers(mods: Mods) -> ModifiersState {
    ModifiersState {
        caps_lock: mods.caps_lock,
        num_lock: mods.num_lock,
        shift: mods.shift,
        ctrl: mods.ctrl,
        alt: mods.alt,
        logo: mods.logo,
        ..Default::default()
    }
}

impl State {
    /// Where a position is in its view: as given, or with `popup` from
    /// that host popup's surface, when it's shown.
    fn position(&self, popup: Option<u64>, x: f64, y: f64) -> Option<Point<f64, Logical>> {
        let Some(popup) = popup else { return Some(Point::from((x, y))) };
        let surface = self.popup_ids.get(&popup)?.wl_surface().clone();
        let origin = self.surface_origin(&surface)?;
        Some(Point::from((origin.x as f64 + x, origin.y as f64 + y)))
    }

    /// Releases the buttons GDK says are no longer held. It doesn't answer
    /// for those held as the pointer came into `popup`: a Wayland host
    /// doesn't say which buttons are held when the pointer enters a
    /// surface, and GDK then takes it that none are. A context menu opens
    /// under the pointer while the button that opened it is held, so that
    /// button looked released as soon as the menu showed, and GTK3 menus
    /// closed on that release.
    fn release_unheld(&mut self, held: Option<Held>, popup: Option<u64>, time: u32) {
        let Some(held) = held else { return };
        let carried = popup.and_then(|p| self.carried.get(&p)).cloned().unwrap_or_default();
        self.release_unheld_buttons(
            |button| match Some(button) == held.except || carried.contains(&button) {
                true => None,
                false => button_held(held.mask, button, held.wayland),
            },
            time,
        );
    }

    /// Does what a view asks. `Err` gives back a request that isn't the
    /// state's to do.
    pub fn apply(&mut self, request: Request) -> Result<(), Request> {
        match request {
            Request::AddView { view, width, height, scale } => {
                self.add_view(view, Size::from((width, height)), scale, false)
            }
            Request::RemoveView { view } => self.remove_view(view),
            Request::Size { view, width, height, scale } => self.set_size(view, width, height, scale),
            Request::Mapped { view, mapped } => self.set_mapped(view, mapped),
            Request::HostPopups { view, on } => self.set_host_popups(view, on),
            Request::Monitor { width, height, refresh } => self.set_monitor(Size::from((width, height)), refresh),
            Request::Focus { view, focused, mods } => self.set_focused(view, focused, mods.map(modifiers)),
            Request::HoldFocus { hold, focused } => {
                self.hold_focus = hold;
                if !hold && !focused {
                    self.release_focus();
                }
            }

            Request::Frame { view, time, frame, frame_time } => {
                if let Some(v) = self.views.iter_mut().find(|v| v.id == view) {
                    v.awaiting = None;
                }
                self.send_frames(view, time);
                self.take_feedback(view, frame, frame_time);
            }
            Request::Presented { view, frame, timing } => self.presented(view, frame, timing),
            Request::FramesLost { view } => self.frames_lost(view),
            Request::Release { buffers } => self.release(buffers),

            Request::DropClaims { view } => self.drop_claims(view),
            Request::CloseView { view } => self.close_view(view),
            Request::CloseWindow { window } => self.close_window(window),
            Request::ActivateWindow { window } => self.activate_window(window),
            Request::Cycle { view, delta } => self.cycle(view, delta),
            Request::MoveWindow { window, view } => self.move_window(window, view),
            Request::Unfullscreen { view } => {
                if let Some(toplevel) = self.fullscreen_window(view) {
                    XdgShellHandler::unfullscreen_request(self, toplevel);
                }
            }
            Request::AllowShortcuts { view, allow } => self.allow_shortcuts(view, allow),

            Request::Motion { view, popup, x, y, time, held } => {
                let Some(pos) = self.position(popup, x, y) else { return Ok(()) };
                self.release_unheld(held, popup, time);
                self.pointer_motion(view, pos, time);
            }
            Request::PopupEnter { popup } => {
                let pressed = self.pressed.iter().copied().collect();
                self.carried.insert(popup, pressed);
            }
            Request::Leave { view, time, unless_pressed } => {
                if !unless_pressed || self.pressed.is_empty() {
                    self.pointer_leave(view, time);
                }
            }
            Request::Button { view, popup, at, button, pressed, time, held } => {
                let pos = match (popup, at) {
                    (Some(_), None) => return Ok(()),
                    (_, Some((x, y))) => match self.position(popup, x, y) {
                        Some(pos) => Some(pos),
                        None if popup.is_some() => return Ok(()),
                        None => None,
                    },
                    (None, None) => None,
                };
                self.release_unheld(held, popup, time);
                if let Some(carried) = popup.and_then(|p| self.carried.get_mut(&p)) {
                    carried.remove(&button);
                }
                if let Some(pos) = pos {
                    self.pointer_motion(view, pos, time);
                }
                self.used(Some(view));
                self.pointer_button(button, pressed, time);
            }
            Request::Axis { dx, dy, wheel, stop, time } => self.pointer_axis(dx, dy, wheel, stop, time),
            Request::Touch { view, slot, phase, at, time } => {
                self.used(Some(view));
                let pos = at.map(Point::from);
                match (phase, pos) {
                    (TouchPhase::Down, Some(pos)) => self.touch_down(view, slot, pos, time),
                    (TouchPhase::Motion, Some(pos)) => self.touch_motion(view, slot, pos, time),
                    (TouchPhase::Up, _) => self.touch_up(slot, time),
                    (TouchPhase::Cancel, _) => self.touch_cancel(),
                    _ => {}
                }
                self.touch_frame();
            }
            Request::Swipe { phase, fingers, dx, dy, time } => self.swipe(phase, fingers, (dx, dy), time),
            Request::Pinch { phase, fingers, dx, dy, scale, rotation, time } => {
                self.pinch(phase, fingers, (dx, dy), scale, rotation, time)
            }
            Request::HoldGesture { phase, fingers, time } => self.hold(phase, fingers, time),
            Request::Key { keycode, pressed, layout, time, mods } => {
                if let Some(mods) = mods {
                    self.take_modifiers(modifiers(mods));
                }
                let time = time.unwrap_or_else(|| self.now());
                self.used(self.focused_view);
                self.key(keycode, pressed, layout, time);
            }
            Request::Modifiers(mods) => self.take_modifiers(modifiers(mods)),
            Request::Keymap(keymap) => self.set_keymap(keymap),
            Request::Repeat { delay, rate } => self.set_repeat(delay, rate),
            Request::RelativeMotion { view, delta, unaccel, utime } => {
                self.relative_motion(view, Point::from(delta), Point::from(unaccel), utime)
            }
            Request::PointerHeld { surface, active } => {
                if let Some(surface) = self.surface_by_id(surface) {
                    self.pointer_held(&surface, active);
                }
            }
            Request::PointerConstraints { constraints, relative } => {
                self.enable_pointer_constraints(constraints, relative)
            }

            Request::ImCommit(text) => {
                self.used(self.focused_view);
                text_input::commit_string(self, &text)
            }
            Request::ImPreedit { text, cursor } => text_input::preedit(self, &text, cursor),
            Request::ImDelete { offset, chars } => text_input::delete_surrounding(self, offset, chars),

            Request::PopupPlaced { popup, rect, token } => {
                if let Some(popup) = self.popup_ids.get(&popup).cloned() {
                    let geometry = Rectangle::new((rect.x, rect.y).into(), (rect.w, rect.h).into());
                    self.place_popup(&popup, geometry, token);
                }
            }
            Request::PopupLocal { popup, token } => {
                if let Some(popup) = self.popup_ids.get(&popup).cloned() {
                    self.place_popup_locally(&popup, token);
                }
            }
            Request::PopupDone { popup } => self.popup_closed(popup),
            Request::HostGrab(grab) => self.set_host_grab(grab),

            Request::HostSelection { target, mimes } => self.set_host_selection(target, mimes),
            Request::ReadSelection { target, mime, fd } => self.request_client_selection(target, mime, fd.0),
            Request::ReadDrag { mime, fd } => data_device::send_drag_data(self, mime, fd.0),
            Request::DragAction(action) => data_device::drag_action(self, DndAction::from_bits_truncate(action)),
            Request::DragDropped => data_device::drag_dropped(self),
            Request::DragEnded { finished } => data_device::drag_ended(self, finished),
            Request::DropEnter { view, mimes, actions, x, y } => {
                data_device::drop_enter(self, view, mimes, DndAction::from_bits_truncate(actions), (x, y).into())
            }
            Request::DropMotion { x, y } => data_device::drop_motion(self, (x, y).into()),
            Request::DropLeave => data_device::drop_leave(self),
            Request::Drop => {
                let taken = data_device::drop_perform(self);
                debug!("host drop: taken {taken}");
            }

            Request::Exported { export, handle } => foreign::exported(self, export, handle),
            Request::Dmabuf { device, node, formats } => {
                // Timeline points are waited on and signaled through the
                // node. A primary node isn't opened, which could make the
                // compositor its DRM master.
                let node = node
                    .filter(|path| path.to_string_lossy().contains("renderD"))
                    .and_then(|path| std::fs::OpenOptions::new().read(true).write(true).open(path).ok())
                    .map(std::os::fd::OwnedFd::from);
                self.enable_dmabuf(device as libc::dev_t, node, formats);
            }
            other @ (Request::X11 { .. } | Request::Adopt { .. } | Request::HangUp | Request::Terminate) => {
                return Err(other);
            }
        }
        Ok(())
    }
}
