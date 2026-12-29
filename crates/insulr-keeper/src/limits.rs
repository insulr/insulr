//! What a client may ask for. Wayland says nothing of how much there may be
//! of anything, and what's here is kept by the process the compositor runs
//! in, which is the app for the programs a terminal starts. No program
//! needs what the limits refuse. One that asks for it is disconnected, with
//! an error that says why.

use std::ffi::CString;
use std::os::fd::AsRawFd;
use std::sync::atomic::Ordering;

use rustix::process::{Resource as Limited, getrlimit};
use smithay::reexports::wayland_protocols::xdg::shell::server::{
    xdg_popup::XdgPopup,
    xdg_positioner::{self, XdgPositioner},
    xdg_surface::{self, XdgSurface},
    xdg_toplevel::{self, XdgToplevel},
    xdg_wm_base::XdgWmBase,
};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::{
    wl_buffer::WlBuffer,
    wl_callback::WlCallback,
    wl_compositor::WlCompositor,
    wl_region::{self, WlRegion},
    wl_shm::{self, WlShm},
    wl_shm_pool::{self, WlShmPool},
    wl_subcompositor::WlSubcompositor,
    wl_subsurface::WlSubsurface,
    wl_surface::{self, WlSurface},
};
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, Resource, delegate_dispatch, delegate_global_dispatch,
};
use smithay::wayland::compositor::{
    BufferAssignment, CompositorState, RegionUserData, SubsurfaceUserData, SurfaceAttributes, SurfaceUserData,
    get_children, get_parent, with_states,
};
use smithay::wayland::shell::xdg::{
    XdgPositionerUserData, XdgShellState, XdgShellSurfaceUserData, XdgSurfaceUserData, XdgWmBaseUserData,
};
use smithay::wayland::shm::{ShmBufferUserData, ShmPoolUserData, ShmState, with_buffer_contents};
use tracing::warn;

use crate::state::{ClientState, State};

/// How deep popups hang from each other, and subsurfaces lie in each other.
/// smithay goes down subsurfaces by recursion, which a chain of some
/// thousands overflows the stack of.
pub const DEPTH: usize = 32;

/// The most a buffer is wide or high, and the most pixels it has: 16384 by
/// 8192, where an 8K screen at 125% has a window drawn at twice its size
/// take 12288 by 6912.
const SIDE: i32 = i16::MAX as i32;
const PIXELS: i64 = 1 << 27;

/// The most memory a buffer takes, which is copied whole when it's shared
/// memory.
const BYTES: i64 = PIXELS * 4;

/// The most memory the copies of a compositor's buffers take, of those the
/// views still have. Past it, what's shown stays as it is.
pub const COPIES: usize = 2 << 30;

/// The most surfaces a client has, and of those the most windows and the
/// most popups. What becomes of a window is worked out from all of them.
const SURFACES: usize = 4000;
pub const WINDOWS: usize = 1000;

/// The most rectangles a commit's damage is told in, before it's told as
/// the one around them.
pub const DAMAGE: usize = 1000;

/// The most rectangles a region is made from.
const RECTANGLES: usize = 10_000;

/// The most types a client offers its data in.
pub const TYPES: usize = 1000;
pub const TOO_MANY_TYPES: &str = "it offers its data in too many types";

/// `no_memory` of `wl_display.error`.
const NO_MEMORY: u32 = 2;

/// Disconnects a client that asked for more than it may.
pub fn refuse(dh: &DisplayHandle, client: Option<Client>, why: &str) {
    let Some(client) = client else { return };
    warn!("disconnecting {:?}: {why}", client.id());
    let backend = dh.backend_handle();
    let mut display = None;
    let _ = backend.with_all_objects_for(client.id(), |object| {
        if object.interface().name == "wl_display" {
            display = Some(object);
        }
    });
    if let Some(display) = display {
        backend.post_error(display, NO_MEMORY, CString::new(why).unwrap_or_default());
    }
}

/// Whether `surface`, just put in its parent, makes subsurfaces lie too
/// deep, by how many it's in and how many are in it.
pub fn too_deep(surface: &WlSurface) -> bool {
    let above = std::iter::successors(get_parent(surface), get_parent).take(DEPTH + 1).count();
    above + height(surface, DEPTH + 1) > DEPTH
}

/// How many subsurfaces lie in each other in `surface`, counted up to
/// `most`.
fn height(surface: &WlSurface, most: usize) -> usize {
    if most == 0 {
        return 0;
    }
    get_children(surface).iter().map(|child| 1 + height(child, most - 1)).max().unwrap_or(0)
}

/// Whether a buffer has more pixels than any window needs, or takes more
/// memory.
pub fn too_large(width: i32, height: i32, stride: i32) -> bool {
    width.max(height) > SIDE
        || i64::from(width) * i64::from(height) > PIXELS
        || i64::from(stride) * i64::from(height) > BYTES
}

/// Refuses a commit of too large a buffer before it takes effect. Those a
/// GPU has aren't copied, and are refused as they're imported.
pub fn check_buffer(_: &mut State, dh: &DisplayHandle, surface: &WlSurface) {
    let too_large =
        with_states(surface, |states| match &states.cached_state.get::<SurfaceAttributes>().pending().buffer {
            Some(BufferAssignment::NewBuffer(buffer)) => {
                with_buffer_contents(buffer, |_, _, d| too_large(d.width, d.height, d.stride)).unwrap_or(false)
            }
            _ => false,
        });
    if too_large {
        refuse(dh, surface.client(), "a buffer is larger than any window needs");
    }
}

/// Counts a client's new surface.
pub fn add_surface(dh: &DisplayHandle, surface: &WlSurface) {
    let client = surface.client();
    let Some(data) = client.as_ref().and_then(|client| client.get_data::<ClientState>()) else { return };
    if data.surfaces.fetch_add(1, Ordering::Relaxed) >= SURFACES {
        refuse(dh, client, "it has too many surfaces");
    }
}

pub fn surface_gone(surface: &WlSurface) {
    if let Some(client) = surface.client()
        && let Some(data) = client.get_data::<ClientState>()
    {
        data.surfaces.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Whether `fd`, the last file the process opened, leaves it few more to
/// open: the kernel numbers each by the lowest number that's free. What a
/// client has it hold is refused then, while there are some for the rest
/// of what it does.
pub fn scarce(fd: &impl AsRawFd) -> bool {
    let limit = getrlimit(Limited::Nofile).current.unwrap_or(u64::MAX);
    u64::try_from(fd.as_raw_fd()).is_ok_and(|fd| fd >= limit - limit / 8)
}

// As smithay's, but for what a client may ask for.

delegate_global_dispatch!(State: [WlShm: ()] => ShmState);
delegate_dispatch!(State: [WlBuffer: ShmBufferUserData] => ShmState);

impl Dispatch<WlShm, ()> for State {
    fn request(
        state: &mut State,
        client: &Client,
        shm: &WlShm,
        request: wl_shm::Request,
        data: &(),
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        if matches!(&request, wl_shm::Request::CreatePool { fd, .. } if scarce(fd)) {
            refuse(dh, Some(client.clone()), "too many files are open to take another pool of memory");
            return;
        }
        <ShmState as Dispatch<WlShm, (), State>>::request(state, client, shm, request, data, dh, data_init);
    }
}

impl Dispatch<WlShmPool, ShmPoolUserData> for State {
    fn request(
        state: &mut State,
        client: &Client,
        pool: &WlShmPool,
        request: wl_shm_pool::Request,
        data: &ShmPoolUserData,
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        // smithay panics, which would disconnect every client.
        if matches!(request, wl_shm_pool::Request::Resize { size } if size <= 0) {
            pool.post_error(wl_shm::Error::InvalidFd, "invalid wl_shm_pool size");
            return;
        }
        <ShmState as Dispatch<WlShmPool, ShmPoolUserData, State>>::request(
            state, client, pool, request, data, dh, data_init,
        );
    }
}

delegate_global_dispatch!(State: [XdgWmBase: ()] => XdgShellState);
delegate_dispatch!(State: [XdgWmBase: XdgWmBaseUserData] => XdgShellState);
delegate_dispatch!(State: [XdgPopup: XdgShellSurfaceUserData] => XdgShellState);

// smithay takes a size that's less than nothing for one, and panics at it in
// a debug build.

impl Dispatch<XdgPositioner, XdgPositionerUserData> for State {
    fn request(
        state: &mut State,
        client: &Client,
        positioner: &XdgPositioner,
        request: xdg_positioner::Request,
        data: &XdgPositionerUserData,
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        if matches!(request, xdg_positioner::Request::SetParentSize { parent_width: w, parent_height: h } if w.min(h) < 0)
        {
            positioner.post_error(xdg_positioner::Error::InvalidInput, "invalid parent size");
            return;
        }
        <XdgShellState as Dispatch<XdgPositioner, XdgPositionerUserData, State>>::request(
            state, client, positioner, request, data, dh, data_init,
        );
    }

    fn destroyed(state: &mut State, client: ClientId, positioner: &XdgPositioner, data: &XdgPositionerUserData) {
        <XdgShellState as Dispatch<XdgPositioner, XdgPositionerUserData, State>>::destroyed(
            state, client, positioner, data,
        );
    }
}

impl Dispatch<XdgSurface, XdgSurfaceUserData> for State {
    fn request(
        state: &mut State,
        client: &Client,
        surface: &XdgSurface,
        request: xdg_surface::Request,
        data: &XdgSurfaceUserData,
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        if matches!(request, xdg_surface::Request::SetWindowGeometry { width, height, .. } if width.min(height) <= 0) {
            surface.post_error(xdg_surface::Error::InvalidSize, "invalid window geometry");
            return;
        }
        <XdgShellState as Dispatch<XdgSurface, XdgSurfaceUserData, State>>::request(
            state, client, surface, request, data, dh, data_init,
        );
    }

    fn destroyed(state: &mut State, client: ClientId, surface: &XdgSurface, data: &XdgSurfaceUserData) {
        <XdgShellState as Dispatch<XdgSurface, XdgSurfaceUserData, State>>::destroyed(state, client, surface, data);
    }
}

impl Dispatch<XdgToplevel, XdgShellSurfaceUserData> for State {
    fn request(
        state: &mut State,
        client: &Client,
        toplevel: &XdgToplevel,
        request: xdg_toplevel::Request,
        data: &XdgShellSurfaceUserData,
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        use xdg_toplevel::Request::{SetMaxSize, SetMinSize};
        if matches!(request, SetMaxSize { width, height } | SetMinSize { width, height } if width.min(height) < 0) {
            toplevel.post_error(xdg_toplevel::Error::InvalidSize, "invalid size limit");
            return;
        }
        <XdgShellState as Dispatch<XdgToplevel, XdgShellSurfaceUserData, State>>::request(
            state, client, toplevel, request, data, dh, data_init,
        );
    }

    fn destroyed(state: &mut State, client: ClientId, toplevel: &XdgToplevel, data: &XdgShellSurfaceUserData) {
        <XdgShellState as Dispatch<XdgToplevel, XdgShellSurfaceUserData, State>>::destroyed(
            state, client, toplevel, data,
        );
    }
}

delegate_global_dispatch!(State: [WlCompositor: ()] => CompositorState);
delegate_global_dispatch!(State: [WlSubcompositor: ()] => CompositorState);
delegate_dispatch!(State: [WlCompositor: ()] => CompositorState);
delegate_dispatch!(State: [WlCallback: ()] => CompositorState);
delegate_dispatch!(State: [WlSubcompositor: ()] => CompositorState);
delegate_dispatch!(State: [WlSubsurface: SubsurfaceUserData] => CompositorState);

// As with xdg-shell's sizes, but the protocol says nothing of a rectangle
// that's less than nothing. It's nothing.

impl Dispatch<WlSurface, SurfaceUserData> for State {
    fn request(
        state: &mut State,
        client: &Client,
        surface: &WlSurface,
        request: wl_surface::Request,
        data: &SurfaceUserData,
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        use wl_surface::Request::{Damage, DamageBuffer};
        if matches!(request, Damage { width, height, .. } | DamageBuffer { width, height, .. } if width.min(height) < 0)
        {
            return;
        }
        <CompositorState as Dispatch<WlSurface, SurfaceUserData, State>>::request(
            state, client, surface, request, data, dh, data_init,
        );
    }

    fn destroyed(state: &mut State, client: ClientId, surface: &WlSurface, data: &SurfaceUserData) {
        <CompositorState as Dispatch<WlSurface, SurfaceUserData, State>>::destroyed(state, client, surface, data);
    }
}

impl Dispatch<WlRegion, RegionUserData> for State {
    fn request(
        state: &mut State,
        client: &Client,
        region: &WlRegion,
        request: wl_region::Request,
        data: &RegionUserData,
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        use wl_region::Request::{Add, Subtract};
        if let Add { width, height, .. } | Subtract { width, height, .. } = request {
            if width.min(height) < 0 {
                return;
            }
            // Each surface it's given to has a copy.
            let rectangles = state.regions.entry(region.id()).or_default();
            *rectangles += 1;
            if *rectangles > RECTANGLES {
                refuse(dh, Some(client.clone()), "a region has too many rectangles");
                return;
            }
        }
        <CompositorState as Dispatch<WlRegion, RegionUserData, State>>::request(
            state, client, region, request, data, dh, data_init,
        );
    }

    fn destroyed(state: &mut State, client: ClientId, region: &WlRegion, data: &RegionUserData) {
        state.regions.remove(&region.id());
        <CompositorState as Dispatch<WlRegion, RegionUserData, State>>::destroyed(state, client, region, data);
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::unix::net::UnixStream;
    use std::rc::Rc;

    use rustix::process::{Resource as Limited, getrlimit};

    use super::{DEPTH, RECTANGLES, SURFACES, TYPES, WINDOWS, scarce};
    use crate::testing::{Ended, rogue};
    use crate::{Options, Server};

    fn refused() -> Ended {
        Ended::Error { interface: "wl_display".into(), code: 2 }
    }

    /// A compositor with a view for windows to show in.
    fn server() -> Rc<Server> {
        let server = Server::new(Options::default()).unwrap();
        server.with_state(|s| {
            s.add_view(1, (800, 600).into(), 1.0, false);
            s.set_mapped(1, true);
        });
        server
    }

    #[test]
    fn popups_that_hang_from_each_other_are_refused() {
        let server = server();
        let of_itself = rogue(&server, |r| {
            let xdg = r.xdg();
            r.popup(&xdg, &xdg);
        });
        assert_eq!(of_itself, refused());
        let of_its_own = rogue(&server, |r| {
            let (_, window, _) = r.window();
            let (one, two) = (r.xdg(), r.xdg());
            let popup = r.popup(&one, &window);
            r.popup(&two, &one);
            popup.destroy();
            r.popup(&one, &two);
        });
        assert_eq!(of_its_own, refused());
    }

    #[test]
    fn menus_are_as_deep_as_the_limit() {
        let chain = |server: &Rc<Server>, depth: usize| {
            rogue(server, move |r| {
                let (_, mut parent, _) = r.window();
                for _ in 0..depth {
                    let xdg = r.xdg();
                    r.popup(&xdg, &parent);
                    parent = xdg;
                }
            })
        };
        let server = server();
        assert_eq!(chain(&server, DEPTH), Ended::Not);
        assert_eq!(chain(&server, DEPTH + 1), refused());
    }

    #[test]
    fn subsurfaces_are_as_deep_as_the_limit() {
        // Each put in the one before, or the one before put in it, which is
        // the same chain made from its other end.
        let chain = |server: &Rc<Server>, depth: usize, down: bool| {
            rogue(server, move |r| {
                let mut last = r.surface();
                r.times(depth, |r| {
                    let next = r.surface();
                    let (child, parent) = if down { (&next, &last) } else { (&last, &next) };
                    r.subcompositor.get_subsurface(child, parent, &r.qh, ());
                    last = next;
                });
                last.commit();
            })
        };
        let server = server();
        for down in [true, false] {
            assert_eq!(chain(&server, DEPTH, down), Ended::Not);
            assert_eq!(chain(&server, DEPTH + 1, down), refused());
            assert_eq!(chain(&server, 5000, down), refused());
        }
    }

    // smithay panics at it, and a panic disconnects every client.
    #[test]
    fn a_pool_shrunk_to_nothing_ends_its_own_client() {
        let server = server();
        let (mut other, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, None);
        let ended = rogue(&server, |r| r.pool(4096).resize(0));
        assert_eq!(ended, Ended::Error { interface: "wl_shm_pool".into(), code: 2 });
        other.set_nonblocking(true).unwrap();
        assert_eq!(other.read(&mut [0]).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[test]
    fn sizes_arent_less_than_nothing() {
        let server = server();
        let invalid = |interface: &str, code| Ended::Error { interface: interface.into(), code };
        let geometry = |w: i32, h: i32| {
            rogue(&server, move |r| {
                let (_, xdg, _) = r.window();
                xdg.set_window_geometry(0, 0, w, h);
            })
        };
        assert_eq!(geometry(1, 1), Ended::Not);
        assert_eq!(geometry(0, 1), invalid("xdg_surface", 5));
        assert_eq!(geometry(1, i32::MIN), invalid("xdg_surface", 5));
        let limits = |least: i32, most: i32| {
            rogue(&server, move |r| {
                let (.., window) = r.window();
                window.set_min_size(least, 0);
                window.set_max_size(0, most);
            })
        };
        assert_eq!(limits(0, 0), Ended::Not);
        assert_eq!(limits(-1, 0), invalid("xdg_toplevel", 2));
        assert_eq!(limits(0, -1), invalid("xdg_toplevel", 2));
        let parent = |w: i32| rogue(&server, move |r| r.base.create_positioner(&r.qh, ()).set_parent_size(w, 0));
        assert_eq!(parent(0), Ended::Not);
        assert_eq!(parent(-1), invalid("xdg_positioner", 0));
        let rectangles = rogue(&server, |r| {
            let (surface, region) = (r.surface(), r.compositor.create_region(&r.qh, ()));
            surface.damage(0, 0, -1, 1);
            surface.damage_buffer(0, 0, 1, -1);
            region.add(0, 0, -1, 1);
            region.subtract(0, 0, 1, -1);
            surface.set_input_region(Some(&region));
            surface.commit();
        });
        assert_eq!(rectangles, Ended::Not);
    }

    // Of files that take no memory, and shown by no window.
    #[test]
    fn buffers_are_as_large_as_a_window_needs() {
        let server = server();
        let shown = |(w, h): (i32, i32), stride: i32| {
            rogue(&server, move |r| {
                let surface = r.surface();
                let buffer = r.buffer(&r.pool(stride * h), (w, h), stride);
                surface.attach(Some(&buffer), 0, 0);
                surface.commit();
            })
        };
        assert_eq!(shown((7680, 4320), 4 * 7680), Ended::Not);
        assert_eq!(shown((12288, 6912), 4 * 12288), Ended::Not);
        assert_eq!(shown((16384, 8192), 4 * 16384), Ended::Not);
        assert_eq!(shown((16384, 8193), 4 * 16384), refused());
        assert_eq!(shown((32768, 1), 4 * 32768), refused());
        assert_eq!(shown((1, 1), 1 << 30), refused());
    }

    #[test]
    fn a_few_files_are_kept_from_clients() {
        let limit = getrlimit(Limited::Nofile).current.unwrap() as i32;
        assert!(!scarce(&(limit / 2)));
        assert!(scarce(&(limit - 1)));
    }

    #[test]
    fn there_are_as_many_as_the_limits() {
        let server = server();
        let surfaces = |count: usize| rogue(&server, move |r| r.times(count, |r| drop(r.surface())));
        assert_eq!(surfaces(SURFACES), Ended::Not);
        assert_eq!(surfaces(SURFACES + 1), refused());
        // Those that went aren't counted.
        assert_eq!(rogue(&server, |r| r.times(SURFACES + 1, |r| r.surface().destroy())), Ended::Not);

        let windows = |count: usize| {
            rogue(&server, move |r| {
                r.times(count, |r| {
                    r.xdg().get_toplevel(&r.qh, ());
                })
            })
        };
        assert_eq!(windows(WINDOWS), Ended::Not);
        assert_eq!(windows(WINDOWS + 1), refused());

        let popups = |count: usize| {
            rogue(&server, move |r| {
                let (_, window, _) = r.window();
                r.times(count, |r| {
                    r.popup(&r.xdg(), &window);
                });
            })
        };
        assert_eq!(popups(WINDOWS), Ended::Not);
        assert_eq!(popups(WINDOWS + 1), refused());

        let rectangles = |count: usize| {
            rogue(&server, move |r| {
                let region = r.compositor.create_region(&r.qh, ());
                r.times(count, |_| region.add(0, 0, 1, 1));
            })
        };
        assert_eq!(rectangles(RECTANGLES), Ended::Not);
        assert_eq!(rectangles(RECTANGLES + 1), refused());

        let types = |count: usize| {
            rogue(&server, move |r| {
                let source = r.data.create_data_source(&r.qh, ());
                r.times(count, |_| source.offer("text/plain".into()));
            })
        };
        assert_eq!(types(TYPES), Ended::Not);
        assert_eq!(types(TYPES + 1), refused());
    }
}
