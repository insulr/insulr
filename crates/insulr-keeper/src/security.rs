//! Security contexts (`wp_security_context_v1`), as Flatpak makes them: a
//! sandbox engine hands the compositor a socket it listens on, and the
//! programs that connect there are the sandbox's. They don't see the
//! globals that reach past their own windows (see `privileged`), and say
//! which sandbox they're in (see `Sandbox`).
//!
//! The socket is listened on by the server until the engine hangs
//! up its end of the close fd (see `Server::listen_sandbox`). Its programs
//! join the compositor of the client that made the context, as if that
//! client had started them.

use std::os::fd::OwnedFd;
use std::os::unix::net::UnixListener;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use smithay::reexports::wayland_protocols::wp::security_context::v1::server::{
    wp_security_context_manager_v1::{self, WpSecurityContextManagerV1},
    wp_security_context_v1::{self, WpSecurityContextV1},
};
use smithay::reexports::wayland_server::backend::GlobalId;
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};
use tracing::info;

pub use crate::proto::Sandbox;
use crate::proto::ViewId;
use crate::state::{ClientState, State, Work};

/// A socket a sandbox engine listens on for its programs, until it hangs
/// up `close`.
pub struct Listen {
    pub socket: UnixListener,
    pub close: OwnedFd,
    pub sandbox: Arc<Sandbox>,
    /// The view that started the client that made it, if one did.
    pub view: Option<ViewId>,
    /// For a client that connected by itself, the count it's in, which the
    /// socket and its programs join.
    pub adopted: Option<Arc<AtomicUsize>>,
}

pub struct SecurityState {
    _global: GlobalId,
}

impl SecurityState {
    pub fn new(dh: &DisplayHandle) -> Self {
        SecurityState { _global: dh.create_global::<State, WpSecurityContextManagerV1, ()>(1, ()) }
    }
}

/// Whether a client may see the globals that reach past its own windows,
/// which one in a sandbox may not: data control, which reads the clipboard
/// with no window; keyboard shortcuts inhibition, which would take the
/// desktop's shortcuts in Insulr's name; and security contexts, so it
/// can't make a sandbox with other metadata.
pub fn privileged(client: &Client) -> bool {
    client.get_data::<ClientState>().is_some_and(|data| !data.sandboxed())
}

/// Whether `fd` is a socket that listens.
fn listens(fd: &OwnedFd) -> bool {
    rustix::net::sockopt::socket_acceptconn(fd).unwrap_or(false)
}

/// A context until it's committed.
pub struct Pending(Mutex<Option<(UnixListener, OwnedFd, Sandbox)>>);

impl GlobalDispatch<WpSecurityContextManagerV1, ()> for State {
    fn bind(
        _state: &mut State,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<WpSecurityContextManagerV1>,
        _data: &(),
        data_init: &mut DataInit<'_, State>,
    ) {
        data_init.init(resource, ());
    }

    fn can_view(client: Client, _data: &()) -> bool {
        privileged(&client)
    }
}

impl Dispatch<WpSecurityContextManagerV1, ()> for State {
    fn request(
        _state: &mut State,
        client: &Client,
        manager: &WpSecurityContextManagerV1,
        request: wp_security_context_manager_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        use wp_security_context_manager_v1::Error;
        let wp_security_context_manager_v1::Request::CreateListener { id, listen_fd, close_fd } = request else {
            return;
        };
        if !privileged(client) {
            manager.post_error(Error::Nested, "a sandboxed client can't make a security context");
        } else if !listens(&listen_fd) {
            manager.post_error(Error::InvalidListenFd, "listen_fd isn't a socket that listens");
        } else {
            let pending = Some((UnixListener::from(listen_fd), close_fd, Sandbox::default()));
            data_init.init(id, Pending(Mutex::new(pending)));
        }
    }
}

impl Dispatch<WpSecurityContextV1, Pending> for State {
    fn request(
        state: &mut State,
        client: &Client,
        context: &WpSecurityContextV1,
        request: wp_security_context_v1::Request,
        data: &Pending,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        use wp_security_context_v1::{Error, Request};
        if matches!(request, Request::Destroy) {
            return;
        }
        let mut pending = data.0.lock().unwrap();
        let Some((_, _, sandbox)) = pending.as_mut() else {
            context.post_error(Error::AlreadyUsed, "the security context was committed already");
            return;
        };
        let (slot, value) = match request {
            Request::SetSandboxEngine { name } => (&mut sandbox.engine, name),
            Request::SetAppId { app_id } => (&mut sandbox.app_id, app_id),
            Request::SetInstanceId { instance_id } => (&mut sandbox.instance_id, instance_id),
            Request::Commit => {
                let Some((socket, close, sandbox)) = pending.take() else { return };
                let creator = client.get_data::<ClientState>();
                info!("{sandbox} listens for its programs");
                state.work.push(Work::Sandbox(Listen {
                    socket,
                    close,
                    sandbox: Arc::new(sandbox),
                    view: creator.and_then(|c| c.view),
                    adopted: creator.and_then(|c| c.adopted.clone()),
                }));
                return;
            }
            _ => return,
        };
        if slot.is_some() {
            context.post_error(Error::AlreadySet, "that was set already");
        } else {
            *slot = Some(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::Arc;

    use smithay::reexports::wayland_server::Display;
    use wayland_client::globals::{GlobalListContents, registry_queue_init};
    use wayland_client::protocol::wl_registry;

    use super::Sandbox;
    use crate::state::{ClientState, State};

    struct Listing;

    impl wayland_client::Dispatch<wl_registry::WlRegistry, GlobalListContents> for Listing {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &wayland_client::Connection,
            _: &wayland_client::QueueHandle<Self>,
        ) {
        }
    }

    /// The globals a client sees, connected as `data` says.
    fn globals(data: ClientState) -> Vec<String> {
        let mut display = Display::<State>::new().unwrap();
        let mut state = State::new(&display.handle(), None, (500, 25)).unwrap();
        let (ours, theirs) = UnixStream::pair().unwrap();
        display.handle().insert_client(ours, Arc::new(data)).unwrap();
        let client = std::thread::spawn(move || {
            let connection = wayland_client::Connection::from_socket(theirs).unwrap();
            let (globals, _queue) = registry_queue_init::<Listing>(&connection).unwrap();
            globals.contents().with_list(|list| list.iter().map(|g| g.interface.clone()).collect::<Vec<_>>())
        });
        while !client.is_finished() {
            display.dispatch_clients(&mut state).unwrap();
            display.flush_clients().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        client.join().unwrap()
    }

    #[test]
    fn a_sandbox_sees_nothing_past_its_windows() {
        let sandbox = Arc::new(Sandbox { engine: Some("org.flatpak".into()), ..Default::default() });
        let adopted = Some(Arc::default());
        let own = globals(ClientState { adopted: adopted.clone(), data_control: true, ..Default::default() });
        let sandboxed =
            globals(ClientState { adopted, data_control: true, sandbox: Some(sandbox), ..Default::default() });
        for name in [
            "ext_data_control_manager_v1",
            "zwlr_data_control_manager_v1",
            "zwp_keyboard_shortcuts_inhibit_manager_v1",
            "wp_security_context_manager_v1",
        ] {
            assert!(own.iter().any(|g| g == name), "{name} for a program of its own");
            assert!(!sandboxed.iter().any(|g| g == name), "{name} in a sandbox");
        }
        for name in ["wl_compositor", "xdg_wm_base", "wp_presentation", "zwp_text_input_manager_v3"] {
            assert!(sandboxed.iter().any(|g| g == name), "{name} in a sandbox");
        }
    }
}
