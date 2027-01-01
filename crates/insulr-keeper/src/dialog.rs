//! xdg-dialog. A client says that a window of its is a dialog, and whether
//! that's modal. smithay's own keeps the window of a client that goes
//! without destroying the dialog first, as most do.

use smithay::reexports::wayland_protocols::xdg::dialog::v1::server::{
    xdg_dialog_v1::{self, XdgDialogV1},
    xdg_wm_dialog_v1::{self, XdgWmDialogV1},
};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::XdgToplevel;
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource, Weak,
};
use smithay::wayland::shell::xdg::XdgShellHandler;

use crate::state::State;

pub struct DialogState {
    /// The windows that are dialogs, until they say they aren't.
    windows: Vec<Weak<XdgToplevel>>,
}

impl DialogState {
    pub fn new(dh: &DisplayHandle) -> Self {
        dh.create_global::<State, XdgWmDialogV1, _>(1, ());
        DialogState { windows: Vec::new() }
    }
}

fn set_modal(state: &mut State, window: &Weak<XdgToplevel>, modal: bool) {
    let Ok(window) = window.upgrade() else { return };
    let Some(toplevel) = state.xdg_shell_state().get_toplevel(&window) else { return };
    state.set_modal(&toplevel, modal);
}

impl GlobalDispatch<XdgWmDialogV1, ()> for State {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<XdgWmDialogV1>,
        _: &(),
        init: &mut DataInit<'_, Self>,
    ) {
        init.init(resource, ());
    }
}

impl Dispatch<XdgWmDialogV1, ()> for State {
    fn request(
        state: &mut Self,
        _: &Client,
        resource: &XdgWmDialogV1,
        request: xdg_wm_dialog_v1::Request,
        _: &(),
        _: &DisplayHandle,
        init: &mut DataInit<'_, Self>,
    ) {
        if let xdg_wm_dialog_v1::Request::GetXdgDialog { id, toplevel } = request {
            let window = toplevel.downgrade();
            init.init(id, window.clone());
            if state.dialogs.windows.contains(&window) {
                resource.post_error(xdg_wm_dialog_v1::Error::AlreadyUsed, "the window has an xdg_dialog_v1");
                return;
            }
            state.dialogs.windows.push(window);
        }
    }
}

impl Dispatch<XdgDialogV1, Weak<XdgToplevel>> for State {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &XdgDialogV1,
        request: xdg_dialog_v1::Request,
        window: &Weak<XdgToplevel>,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            xdg_dialog_v1::Request::SetModal => set_modal(state, window, true),
            xdg_dialog_v1::Request::UnsetModal => set_modal(state, window, false),
            _ => {}
        }
    }

    fn destroyed(state: &mut Self, _: ClientId, _: &XdgDialogV1, window: &Weak<XdgToplevel>) {
        set_modal(state, window, false);
        state.dialogs.windows.retain(|dialog| dialog != window);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};

    use smithay::wayland::compositor::with_states;

    use crate::testing::{self, Ended, rogue};
    use crate::{Options, Server};

    #[test]
    fn a_dialog_goes_with_its_client() {
        let server = Server::new(Options::default()).unwrap();
        server.with_state(|s| s.add_view(1, (800, 600).into(), 1.0, false));
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        server.insert_client(theirs, None);
        let ((tell, said), (go, wait)) = (mpsc::channel(), mpsc::channel::<()>());
        let client = testing::start(ours, move |r| {
            let (_, _, window) = r.drawn();
            let dialog = r.dialog(&window);
            for modal in [true, false, true] {
                if modal {
                    dialog.set_modal()
                } else {
                    dialog.unset_modal()
                }
                r.roundtrip();
                tell.send(modal).unwrap();
                wait.recv().unwrap();
            }
        });
        let held = Arc::new(());
        for _ in 0..3 {
            let modal = testing::wait(&said, &|| ());
            server.with_state(|s| {
                assert_eq!(s.windows[0].modal, modal);
                let surface = s.windows[0].window.toplevel().unwrap().wl_surface().clone();
                with_states(&surface, |states| states.data_map.insert_if_missing_threadsafe(|| held.clone()));
            });
            assert_eq!(Arc::strong_count(&held), 2);
            go.send(()).unwrap();
        }
        assert_eq!(testing::ended(client), Ended::Not);
        assert!(testing::soon(|| Arc::strong_count(&held) == 1), "the window is still there");
    }

    #[test]
    fn a_window_is_one_dialog_at_a_time() {
        let server = Server::new(Options::default()).unwrap();
        server.with_state(|s| s.add_view(1, (800, 600).into(), 1.0, false));
        let ended = rogue(&server, |r| {
            let (_, _, window) = r.window();
            r.dialog(&window).destroy();
            r.dialog(&window);
            r.roundtrip();
        });
        assert_eq!(ended, Ended::Not);
        let ended = rogue(&server, |r| {
            let (_, _, window) = r.window();
            r.dialog(&window);
            r.dialog(&window);
            r.roundtrip();
        });
        assert_eq!(ended, Ended::Error { interface: "xdg_wm_dialog_v1".into(), code: 0 });
    }
}
