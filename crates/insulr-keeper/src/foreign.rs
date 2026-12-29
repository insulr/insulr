//! xdg-foreign (v1 and v2). A client exports its window to get a handle it
//! can give to another process, usually the desktop portal, so the portal's
//! dialog is parented to it. The portal runs against the host compositor, so
//! the handle we hand out is the host's handle for the window the view is
//! in, which the view finds. Importing a handle we handed out parents to the client's window.

use std::sync::Mutex;

use smithay::reexports::wayland_protocols::xdg::foreign::zv1::server::{
    zxdg_exported_v1::{self, ZxdgExportedV1},
    zxdg_exporter_v1::{self, ZxdgExporterV1},
    zxdg_imported_v1::{self, ZxdgImportedV1},
    zxdg_importer_v1::{self, ZxdgImporterV1},
};
use smithay::reexports::wayland_protocols::xdg::foreign::zv2::server::{
    zxdg_exported_v2::{self, ZxdgExportedV2},
    zxdg_exporter_v2::{self, ZxdgExporterV2},
    zxdg_imported_v2::{self, ZxdgImportedV2},
    zxdg_importer_v2::{self, ZxdgImporterV2},
};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource};
use smithay::wayland::compositor::with_states;
use smithay::wayland::shell::is_valid_parent;
use smithay::wayland::shell::xdg::{XdgShellHandler, XdgToplevelSurfaceData};
use tracing::debug;

use crate::proto::Event;
use crate::state::State;

pub struct ForeignState {
    /// Handles we gave out, and the client window each stands for.
    handles: Vec<(String, WlSurface)>,
    /// Exports the host is finding a handle for, by the number it knows
    /// each by.
    pending: Vec<(u64, Exported)>,
    next: u64,
}

#[derive(Clone)]
pub enum Exported {
    V1(ZxdgExportedV1),
    V2(ZxdgExportedV2),
}

impl Exported {
    pub fn is_alive(&self) -> bool {
        match self {
            Exported::V1(e) => e.is_alive(),
            Exported::V2(e) => e.is_alive(),
        }
    }

    fn data(&self) -> &ExportData {
        match self {
            Exported::V1(e) => e.data::<ExportData>().unwrap(),
            Exported::V2(e) => e.data::<ExportData>().unwrap(),
        }
    }
}

pub struct ExportData {
    surface: WlSurface,
    handle: Mutex<Option<String>>,
}

pub struct ImportData {
    handle: String,
}

impl ForeignState {
    pub fn new(dh: &DisplayHandle) -> Self {
        dh.create_global::<State, ZxdgExporterV1, _>(1, ());
        dh.create_global::<State, ZxdgImporterV1, _>(1, ());
        dh.create_global::<State, ZxdgExporterV2, _>(1, ());
        dh.create_global::<State, ZxdgImporterV2, _>(1, ());
        ForeignState { handles: Vec::new(), pending: Vec::new(), next: 1 }
    }
}

/// The host found a handle for export `export`.
pub fn exported(state: &mut State, export: u64, handle: String) {
    let Some(at) = state.foreign.pending.iter().position(|(id, _)| *id == export) else { return };
    let (_, exported) = state.foreign.pending.remove(at);
    if !exported.is_alive() {
        return;
    }
    let data = exported.data();
    *data.handle.lock().unwrap() = Some(handle.clone());
    state.foreign.handles.push((handle.clone(), data.surface.clone()));
    match &exported {
        Exported::V1(e) => e.handle(handle),
        Exported::V2(e) => e.handle(handle),
    }
}

fn unexported(state: &mut State, data: &ExportData) {
    if let Some(handle) = data.handle.lock().unwrap().take() {
        if let Some(i) = state.foreign.handles.iter().position(|(h, s)| *h == handle && *s == data.surface) {
            state.foreign.handles.remove(i);
        }
        state.push(Event::Unexport(handle));
    }
}

fn set_parent_of(state: &mut State, handle: &str, child: &WlSurface) -> bool {
    let Some(parent) = state.foreign.handles.iter().rev().find(|(h, _)| h == handle).map(|(_, s)| s.clone()) else {
        return false;
    };
    let Some(toplevel) = state.win_for_surface(child).and_then(|w| w.window.toplevel().cloned()) else {
        return true;
    };
    // Not one that has the child for a parent, which would go round.
    if !is_valid_parent(child, &parent) {
        return true;
    }
    with_states(child, |states| {
        if let Some(data) = states.data_map.get::<XdgToplevelSurfaceData>() {
            data.lock().unwrap().parent = Some(parent.clone());
        }
    });
    XdgShellHandler::parent_changed(state, toplevel);
    true
}

fn start_export(state: &mut State, exported: Exported) {
    debug!("client exported a window");
    // the handle names the host window of the view showing it
    let view = state.view_of_surface(&exported.data().surface);
    state.foreign.pending.retain(|(_, exported)| exported.is_alive());
    let export = state.foreign.next;
    state.foreign.next += 1;
    state.foreign.pending.push((export, exported));
    state.push_to(view, Event::Export { export });
}

macro_rules! globals {
    ($($iface:ty),*) => {$(
        impl GlobalDispatch<$iface, ()> for State {
            fn bind(
                _state: &mut State,
                _dh: &DisplayHandle,
                _client: &Client,
                resource: New<$iface>,
                _global_data: &(),
                data_init: &mut DataInit<'_, State>,
            ) {
                data_init.init(resource, ());
            }
        }
    )*};
}

globals!(ZxdgExporterV1, ZxdgImporterV1, ZxdgExporterV2, ZxdgImporterV2);

impl Dispatch<ZxdgExporterV1, ()> for State {
    fn request(
        state: &mut State,
        _client: &Client,
        _resource: &ZxdgExporterV1,
        request: zxdg_exporter_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        if let zxdg_exporter_v1::Request::Export { id, surface } = request {
            let exported = data_init.init(id, ExportData { surface, handle: Mutex::new(None) });
            start_export(state, Exported::V1(exported));
        }
    }
}

impl Dispatch<ZxdgExporterV2, ()> for State {
    fn request(
        state: &mut State,
        _client: &Client,
        _resource: &ZxdgExporterV2,
        request: zxdg_exporter_v2::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        if let zxdg_exporter_v2::Request::ExportToplevel { id, surface } = request {
            let exported = data_init.init(id, ExportData { surface, handle: Mutex::new(None) });
            start_export(state, Exported::V2(exported));
        }
    }
}

impl Dispatch<ZxdgExportedV1, ExportData> for State {
    fn request(
        _state: &mut State,
        _client: &Client,
        _resource: &ZxdgExportedV1,
        _request: zxdg_exported_v1::Request,
        _data: &ExportData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
    }

    fn destroyed(state: &mut State, _client: ClientId, _resource: &ZxdgExportedV1, data: &ExportData) {
        unexported(state, data);
    }
}

impl Dispatch<ZxdgExportedV2, ExportData> for State {
    fn request(
        _state: &mut State,
        _client: &Client,
        _resource: &ZxdgExportedV2,
        _request: zxdg_exported_v2::Request,
        _data: &ExportData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
    }

    fn destroyed(state: &mut State, _client: ClientId, _resource: &ZxdgExportedV2, data: &ExportData) {
        unexported(state, data);
    }
}

impl Dispatch<ZxdgImporterV1, ()> for State {
    fn request(
        _state: &mut State,
        _client: &Client,
        _resource: &ZxdgImporterV1,
        request: zxdg_importer_v1::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        if let zxdg_importer_v1::Request::Import { id, handle } = request {
            data_init.init(id, ImportData { handle });
        }
    }
}

impl Dispatch<ZxdgImporterV2, ()> for State {
    fn request(
        _state: &mut State,
        _client: &Client,
        _resource: &ZxdgImporterV2,
        request: zxdg_importer_v2::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, State>,
    ) {
        if let zxdg_importer_v2::Request::ImportToplevel { id, handle } = request {
            data_init.init(id, ImportData { handle });
        }
    }
}

impl Dispatch<ZxdgImportedV1, ImportData> for State {
    fn request(
        state: &mut State,
        _client: &Client,
        resource: &ZxdgImportedV1,
        request: zxdg_imported_v1::Request,
        data: &ImportData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        if let zxdg_imported_v1::Request::SetParentOf { surface } = request
            && !set_parent_of(state, &data.handle, &surface)
        {
            resource.destroyed();
        }
    }
}

impl Dispatch<ZxdgImportedV2, ImportData> for State {
    fn request(
        state: &mut State,
        _client: &Client,
        resource: &ZxdgImportedV2,
        request: zxdg_imported_v2::Request,
        data: &ImportData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, State>,
    ) {
        if let zxdg_imported_v2::Request::SetParentOf { surface } = request
            && !set_parent_of(state, &data.handle, &surface)
        {
            resource.destroyed();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use crate::proto::{Event, Request};
    use crate::testing::{Ended, rogue};
    use crate::{Options, Server};

    // What looks for the window a dialog belongs to went round for good.
    #[test]
    fn windows_arent_each_others_parents() {
        let server = Server::new(Options::default()).unwrap();
        let weak = Rc::downgrade(&server);
        server.set_sink(move |_, event| {
            if let Event::Export { export } = event {
                let request = Request::Exported { export, handle: "handle".into() };
                weak.upgrade().unwrap().request(request);
            }
        });
        server.with_state(|s| s.add_view(1, (800, 600).into(), 1.0, false));
        let ended = rogue(&server, |r| {
            let ((one, _, dialog), (two, _, window), (_, _, other)) = (r.window(), r.window(), r.window());
            dialog.set_parent(Some(&window));
            let handle = r.exported(&one);
            r.set_parent_of(handle, &two);
            other.set_parent(Some(&dialog));
        });
        assert_eq!(ended, Ended::Not);
    }
}
