//! What the views are told to draw. Each window, popup, cursor surface and
//! drag icon a view shows is a root: its surfaces are read as they were
//! last committed and told as a [`Tree`], when it changed. A buffer a
//! surface shows is announced once, with what a texture is made from:
//! shared memory is copied here, into memory or a sealed memory file, and
//! a dmabuf's planes are handed over as they are. The client's dmabuf is
//! kept from it until the viewer has finished with it (see `release`).
//!
//! Nothing is read for a view that isn't mapped, or that hasn't yet said
//! it drew what it was last told: a client that commits faster than its
//! view draws costs one copy for each frame drawn, as it would if the
//! view read the surfaces itself.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::{Duration, Instant};

use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use rustix::time::{ClockId, clock_gettime};
use smithay::backend::renderer::utils::{Buffer, CommitCounter, RendererSurfaceStateUserData};
use smithay::backend::renderer::{BufferType, buffer_type};
use smithay::desktop::PopupManager;
use smithay::desktop::utils::bbox_from_surface_tree;
use smithay::input::pointer::{CursorImageStatus, CursorImageSurfaceData};
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_positioner::{Anchor, Gravity};
use smithay::reexports::wayland_server::Resource;
use smithay::reexports::wayland_server::protocol::{wl_buffer::WlBuffer, wl_shm, wl_surface::WlSurface};
use smithay::utils::{Logical, Point, Rectangle, Transform};
use smithay::wayland::compositor::{TraversalAction, with_states, with_surface_tree_upward};
use smithay::wayland::shell::xdg::{PopupSurface, SurfaceCachedState};
use tracing::warn;

use crate::limits;
use crate::proto::{
    self, Edges, Event, Fd, Layout, Node, Pixels, Placed, Positioner, Rect, ShmFormat, Source, Tree, ViewId,
};
use crate::state::{State, Work};

/// How long a view has to say it drew what it was told before it's told
/// more regardless: one that can't be seen draws nothing.
const DRAWS_WITHIN: Duration = Duration::from_millis(250);

/// What the views were last told.
pub struct Scene {
    /// What a view draws may have changed.
    pub dirty: bool,
    pub cursor_dirty: bool,
    /// Something shows the compositor. With nothing to, no buffer is read.
    pub shown: bool,
    /// Shared memory is copied into sealed memory files, for a viewer in
    /// another process.
    pub files: bool,
    /// Told apart from what an earlier viewer was told (see `forget`).
    epoch: u64,
    next_surface: Cell<u64>,
    next_buffer: u64,
    next_planes: u64,
    surfaces: HashMap<u64, WlSurface>,
    /// The roots the viewer knows, as last told.
    trees: HashMap<u64, Tree>,
    /// What each view was last told to draw, and the roots that takes.
    layouts: HashMap<ViewId, (Layout, Vec<u64>)>,
    /// Clients' dmabufs the viewer shows, until it has finished with them.
    holds: HashMap<u64, Buffer>,
    /// The dmabufs announced.
    planes: HashMap<WlBuffer, u64>,
    /// The buffers announced that the viewer hasn't finished with, and how
    /// much memory the copy of each takes.
    live: HashMap<u64, usize>,
    /// How much they take together.
    copied: usize,
    /// A picture couldn't be had, and is to be tried again in a while.
    again: bool,
}

impl Default for Scene {
    fn default() -> Self {
        Scene {
            dirty: false,
            cursor_dirty: true,
            shown: true,
            files: false,
            epoch: 0,
            next_surface: Cell::new(1),
            next_buffer: 1,
            next_planes: 1,
            surfaces: HashMap::new(),
            trees: HashMap::new(),
            layouts: HashMap::new(),
            holds: HashMap::new(),
            planes: HashMap::new(),
            live: HashMap::new(),
            copied: 0,
            again: false,
        }
    }
}

impl Scene {
    pub(crate) fn forget_view(&mut self, view: ViewId) {
        self.layouts.remove(&view);
        self.dirty = true;
    }

    /// The viewer went, or another comes: nothing it was told stands, and
    /// the clients have their dmabufs back.
    pub fn forget(&mut self) {
        self.epoch += 1;
        self.trees.clear();
        self.layouts.clear();
        self.holds.clear();
        self.planes.clear();
        self.live.clear();
        self.copied = 0;
        self.dirty = true;
        self.cursor_dirty = true;
    }
}

/// What the scene keeps with a surface.
struct Tag {
    id: u64,
    sent: RefCell<Sent>,
}

/// What the viewer was last told a surface shows.
#[derive(Default)]
struct Sent {
    epoch: u64,
    commit: Option<CommitCounter>,
    buffer: Option<u64>,
    warned: bool,
}

/// Microseconds of `CLOCK_MONOTONIC`.
pub fn monotonic_micros() -> u64 {
    let now = clock_gettime(ClockId::Monotonic);
    now.tv_sec as u64 * 1_000_000 + now.tv_nsec as u64 / 1000
}

fn rect(r: Rectangle<i32, Logical>) -> Rect {
    Rect::new(r.loc.x, r.loc.y, r.size.w, r.size.h)
}

fn edges_of_anchor(anchor: Anchor) -> Edges {
    match anchor {
        Anchor::Top => Edges::Top,
        Anchor::Bottom => Edges::Bottom,
        Anchor::Left => Edges::Left,
        Anchor::Right => Edges::Right,
        Anchor::TopLeft => Edges::TopLeft,
        Anchor::TopRight => Edges::TopRight,
        Anchor::BottomLeft => Edges::BottomLeft,
        Anchor::BottomRight => Edges::BottomRight,
        _ => Edges::None,
    }
}

fn edges_of_gravity(gravity: Gravity) -> Edges {
    match gravity {
        Gravity::Top => Edges::Top,
        Gravity::Bottom => Edges::Bottom,
        Gravity::Left => Edges::Left,
        Gravity::Right => Edges::Right,
        Gravity::TopLeft => Edges::TopLeft,
        Gravity::TopRight => Edges::TopRight,
        Gravity::BottomLeft => Edges::BottomLeft,
        Gravity::BottomRight => Edges::BottomRight,
        _ => Edges::None,
    }
}

/// A popup's positioner, its window geometry and the extent of its
/// surfaces, in its own coordinates. Before the first buffer both are the
/// positioner's size.
pub(crate) fn popup_shape(popup: &PopupSurface) -> (Positioner, Rect, Rect) {
    let pos = popup.with_pending_state(|s| s.positioner);
    let positioner = Positioner {
        size: (pos.rect_size.w, pos.rect_size.h),
        anchor_rect: rect(pos.anchor_rect),
        anchor: edges_of_anchor(pos.anchor_edges),
        gravity: edges_of_gravity(pos.gravity),
        offset: (pos.offset.x, pos.offset.y),
    };
    let surface = popup.wl_surface();
    let geo = with_states(surface, |states| states.cached_state.get::<SurfaceCachedState>().current().geometry);
    let bbox = bbox_from_surface_tree(surface, (0, 0));
    let has_buffer = bbox.size.w > 0 && bbox.size.h > 0;
    let geo = geo.unwrap_or(if has_buffer { bbox } else { Rectangle::from_size(pos.rect_size) });
    let bbox = if has_buffer { bbox.merge(geo) } else { geo };
    (positioner, rect(geo), rect(bbox))
}

/// A sealed memory file holding a copy of the `len` bytes at `data`.
///
/// # Safety
///
/// They're there to read for as long as this runs. What they are may
/// change meanwhile.
unsafe fn sealed(data: *const u8, len: usize) -> std::io::Result<OwnedFd> {
    let fd = memfd_create("insulr-pixels", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?;
    let mut done = 0;
    while done < len {
        // SAFETY: what's left of them, which the kernel copies.
        let wrote = unsafe { libc::write(fd.as_raw_fd(), data.add(done).cast(), len - done) };
        if wrote <= 0 {
            return Err(std::io::Error::last_os_error());
        }
        done += wrote as usize;
    }
    fcntl_add_seals(&fd, SealFlags::SHRINK | SealFlags::GROW | SealFlags::WRITE | SealFlags::SEAL)?;
    Ok(fd)
}

/// A copy of the pixels in `buffer`, or `None` when there's no making sense
/// of it. An error is one that may be over in a while.
fn shm_source(buffer: &WlBuffer, files: bool) -> std::io::Result<Option<Source>> {
    smithay::wayland::shm::with_buffer_contents(buffer, |ptr, len, d| {
        let format = match d.format {
            wl_shm::Format::Argb8888 => ShmFormat::Argb8888,
            wl_shm::Format::Xrgb8888 => ShmFormat::Xrgb8888,
            wl_shm::Format::Abgr8888 => ShmFormat::Abgr8888,
            wl_shm::Format::Xbgr8888 => ShmFormat::Xbgr8888,
            other => {
                warn!("unsupported shm format {other:?}");
                return Ok(None);
            }
        };
        let place = || {
            let start = usize::try_from(d.offset).ok()?;
            let size = usize::try_from(d.stride).ok()?.checked_mul(usize::try_from(d.height).ok()?)?;
            (start.checked_add(size)? <= len).then_some((start, size))
        };
        let Some((start, size)) =
            place().filter(|_| d.width > 0 && d.height > 0 && !limits::too_large(d.width, d.height, d.stride))
        else {
            return Ok(None);
        };
        // SAFETY: within the `len` bytes at `ptr`, by the check above.
        let start = unsafe { ptr.add(start) };
        let pixels = match files {
            // SAFETY: `size` of those bytes are there from `start`, by the
            // same check. smithay has them mapped until this returns, as
            // zeros should the client shorten its file. The client can
            // write there while they're copied, which tears its picture
            // and nothing else.
            true => Pixels::Mapped { fd: Fd(unsafe { sealed(start, size) }?), len: size },
            false => {
                let mut bytes = Vec::new();
                bytes.try_reserve_exact(size)?;
                // SAFETY: as above.
                bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(start, size) });
                Pixels::Bytes(bytes)
            }
        };
        Ok(Some(Source::Shm { width: d.width, height: d.height, stride: d.stride, format, pixels }))
    })
    .unwrap_or(Ok(None))
}

fn single_pixel(buffer: &WlBuffer) -> Option<Source> {
    let px = smithay::wayland::single_pixel_buffer::get_single_pixel_buffer(buffer).ok()?;
    let c = |v: u32| v as f64 / u32::MAX as f64;
    let a = c(px.a);
    if a <= 0.0 {
        return Some(Source::Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 });
    }
    // the protocol's values are premultiplied
    Some(Source::Color { r: (c(px.r) / a) as f32, g: (c(px.g) / a) as f32, b: (c(px.b) / a) as f32, a: a as f32 })
}

fn transform_number(transform: Transform) -> u8 {
    match transform {
        Transform::Normal => 0,
        Transform::_90 => 1,
        Transform::_180 => 2,
        Transform::_270 => 3,
        Transform::Flipped => 4,
        Transform::Flipped90 => 5,
        Transform::Flipped180 => 6,
        Transform::Flipped270 => 7,
    }
}

impl State {
    /// The number the views know a surface by.
    pub fn surface_id(&mut self, surface: &WlSurface) -> u64 {
        let next = &self.scene.next_surface;
        let (id, new) = with_states(surface, |states| {
            let new = states
                .data_map
                .insert_if_missing(|| Tag { id: next.replace(next.get() + 1), sent: RefCell::default() });
            (states.data_map.get::<Tag>().map_or(0, |tag| tag.id), new)
        });
        if new {
            self.scene.surfaces.insert(id, surface.clone());
        }
        id
    }

    /// The surface the views know by `id`, while it lives.
    pub fn surface_by_id(&self, id: u64) -> Option<WlSurface> {
        self.scene.surfaces.get(&id).filter(|s| s.is_alive()).cloned()
    }

    pub(crate) fn surface_gone(&mut self, surface: &WlSurface) {
        let id = with_states(surface, |states| states.data_map.get::<Tag>().map(|tag| tag.id));
        if let Some(id) = id {
            self.scene.surfaces.remove(&id);
        }
        self.redraw();
    }

    pub(crate) fn planes_gone(&mut self, buffer: &WlBuffer) {
        if let Some(id) = self.scene.planes.remove(buffer) {
            self.push(Event::PlanesGone { id });
        }
    }

    /// The viewer has finished with these buffers. A client's dmabuf goes
    /// back to it once the GPU has read it (see `Work::Retire`).
    pub fn release(&mut self, buffers: Vec<u64>) {
        for id in buffers {
            if let Some(buffer) = self.scene.holds.remove(&id) {
                self.work.push(Work::Retire(buffer));
            }
            // A surface that still shows it, as one shown again after its
            // root went, announces what it shows anew.
            if let Some(copy) = self.scene.live.remove(&id) {
                self.scene.copied -= copy;
                self.redraw();
            }
        }
    }

    /// Whether something shows the compositor: with nothing to, the views
    /// are told nothing to draw, and what they were told is forgotten.
    pub fn set_shown(&mut self, shown: bool) {
        self.scene.shown = shown;
        self.scene.forget();
        for view in &mut self.views {
            view.awaiting = None;
        }
    }

    /// Tries again what couldn't be had (see `Work::Redraw`).
    pub fn draw_again(&mut self) {
        self.scene.again = false;
        self.redraw();
    }

    /// Tells the views what they draw, where that changed since they were
    /// last told.
    pub(crate) fn flush_scene(&mut self) {
        if !self.scene.shown {
            return;
        }
        let dirty = std::mem::take(&mut self.scene.dirty);
        if dirty {
            for view in &mut self.views {
                view.stale = true;
            }
        }
        if !dirty && !self.scene.cursor_dirty && !self.views.iter().any(|v| v.stale && v.mapped) {
            return;
        }
        let mut live: HashSet<u64> = HashSet::new();
        let views: Vec<ViewId> = self.views.iter().map(|v| v.id).collect();
        for view in views {
            let Some(v) = self.view_mut(view) else { continue };
            let awaiting = v.awaiting.is_some_and(|since| since.elapsed() < DRAWS_WITHIN);
            if !v.stale || !v.mapped || awaiting {
                // What it was told last stands.
                live.extend(self.scene.layouts.get(&view).into_iter().flat_map(|(_, roots)| roots.iter().copied()));
                continue;
            }
            v.stale = false;
            let told = self.ui.len();
            let focused = self.focused_view == Some(view);
            let key_window = self.key_window(view);
            let placed = self.layout(view);
            let mut layout = Layout::default();
            let mut roots = Vec::new();
            for p in &placed {
                let Some(toplevel) = p.window.toplevel() else { continue };
                let root = self.snapshot(toplevel.wl_surface());
                let at = p.loc - p.window.geometry().loc;
                roots.push(root);
                layout.windows.push(Placed {
                    window: p.id,
                    root,
                    x: at.x,
                    y: at.y,
                    dim: p.dim,
                    bar: p.bar.map(rect),
                    title: if p.bar.is_some() { State::title(&p.window) } else { String::new() },
                    active: p.bar.is_some() && focused && key_window == Some(p.id),
                });
            }
            for p in &placed {
                let Some(toplevel) = p.window.toplevel() else { continue };
                for (popup, loc) in PopupManager::popups_for_surface(toplevel.wl_surface()) {
                    let root = self.snapshot(popup.wl_surface());
                    roots.push(root);
                    if !self.hosted.contains(popup.wl_surface()) {
                        let at = p.loc + loc - popup.geometry().loc;
                        layout.popups.push((root, at.x, at.y));
                    }
                }
            }
            if self.scene.layouts.get(&view).map(|(layout, _)| layout) != Some(&layout) {
                self.push_to(Some(view), Event::Layout(layout.clone()));
            }
            live.extend(roots.iter().copied());
            self.scene.layouts.insert(view, (layout, roots));
            if self.ui.len() == told {
                self.push_to(Some(view), Event::Redraw);
            }
            if let Some(v) = self.view_mut(view) {
                v.awaiting = Some(Instant::now());
            }
        }
        let cursor = match &self.cursor {
            CursorImageStatus::Hidden => proto::Cursor::Hidden,
            CursorImageStatus::Named(icon) => proto::Cursor::Named(icon.name().to_string()),
            CursorImageStatus::Surface(surface) => {
                let surface = surface.clone();
                let root = self.snapshot(&surface);
                live.insert(root);
                let hotspot = with_states(&surface, |states| {
                    states.data_map.get::<CursorImageSurfaceData>().map(|a| a.lock().unwrap().hotspot)
                })
                .unwrap_or_default();
                proto::Cursor::Surface { root, hotspot: (hotspot.x, hotspot.y) }
            }
        };
        if std::mem::take(&mut self.scene.cursor_dirty) {
            self.push(Event::Cursor(cursor));
        }
        if let Some(icon) = self.data_device.drag_icon() {
            let root = self.snapshot(&icon);
            live.insert(root);
        }
        let gone: Vec<u64> = self.scene.trees.keys().copied().filter(|root| !live.contains(root)).collect();
        for root in gone {
            self.scene.trees.remove(&root);
            self.push(Event::TreeGone { root });
        }
    }

    /// Reads a root's surfaces as they are now, and tells the views of
    /// the buffers that are new and of the tree if it changed. The root's
    /// number.
    fn snapshot(&mut self, root: &WlSurface) -> u64 {
        let root_id = self.surface_id(root);
        let mut found: Vec<(WlSurface, Point<i32, Logical>)> = Vec::new();
        with_surface_tree_upward(
            root,
            Point::<i32, Logical>::from((0, 0)),
            |_, states, loc| {
                let offset = states
                    .data_map
                    .get::<RendererSurfaceStateUserData>()
                    .and_then(|rs| rs.lock().unwrap().view())
                    .map(|v| v.offset);
                match offset {
                    Some(offset) => TraversalAction::DoChildren(*loc + offset),
                    None => TraversalAction::SkipChildren,
                }
            },
            |surface, _, loc| found.push((surface.clone(), *loc)),
            |_, _, _| true,
        );
        let mut nodes = Vec::new();
        for (surface, loc) in found {
            let id = self.surface_id(&surface);
            if let Some(node) = self.node(&surface, id, loc) {
                nodes.push(node);
            }
        }
        let size = with_states(root, |states| {
            states.data_map.get::<RendererSurfaceStateUserData>()?.lock().unwrap().surface_size()
        });
        let tree = Tree { nodes, size: size.map(|s| (s.w, s.h)) };
        if self.scene.trees.get(&root_id) != Some(&tree) {
            self.scene.trees.insert(root_id, tree.clone());
            self.push(Event::Tree { root: root_id, tree });
        }
        root_id
    }

    /// A surface as it's drawn, `loc` being where its parent put it. Its
    /// buffer is announced if the viewer hasn't seen what it shows now.
    fn node(&mut self, surface: &WlSurface, id: u64, loc: Point<i32, Logical>) -> Option<Node> {
        let scene = &mut self.scene;
        let (ui, work) = (&mut self.ui, &mut self.work);
        with_states(surface, |states| {
            let rs = states.data_map.get::<RendererSurfaceStateUserData>()?.lock().unwrap();
            let buffer = rs.buffer()?.clone();
            let view = rs.view()?;
            let tag = states.data_map.get::<Tag>()?;
            let mut sent = tag.sent.borrow_mut();
            if sent.epoch != scene.epoch || sent.buffer.is_some_and(|buffer| !scene.live.contains_key(&buffer)) {
                *sent = Sent { epoch: scene.epoch, ..Default::default() };
            }
            let commit = rs.current_commit();
            if sent.commit != Some(commit) && scene.copied > limits::COPIES {
                // It's looked at again once the viewer has finished with
                // some of them.
                if !sent.warned {
                    warn!("a surface isn't drawn again: the copies of buffers take {} bytes", scene.copied);
                    sent.warned = true;
                }
            } else if sent.commit != Some(commit) {
                let mut damage = rs.damage_since(sent.commit).to_vec();
                if damage.len() > limits::DAMAGE {
                    damage = damage.into_iter().reduce(|a, b| a.merge(b)).into_iter().collect();
                }
                let damage = damage.iter().map(|r| Rect::new(r.loc.x, r.loc.y, r.size.w, r.size.h)).collect();
                let kind = buffer_type(&buffer);
                let source = match &kind {
                    Some(BufferType::Shm) => shm_source(&buffer, scene.files),
                    Some(BufferType::Dma) => dmabuf_planes(scene, ui, &buffer),
                    Some(BufferType::SinglePixel) => Ok(single_pixel(&buffer)),
                    other => {
                        if !sent.warned {
                            warn!("unsupported buffer type {other:?}");
                            sent.warned = true;
                        }
                        Ok(None)
                    }
                };
                // One that can't be had is tried again, as when no file is
                // to be had for its pixels just now.
                let source = source.unwrap_or_else(|e| {
                    if !sent.warned {
                        warn!("a surface isn't drawn again for now: {e}");
                        sent.warned = true;
                    }
                    if !std::mem::replace(&mut scene.again, true) {
                        work.push(Work::Redraw);
                    }
                    None
                });
                if let Some(source) = source {
                    let prev = sent.buffer.take();
                    sent.commit = Some(commit);
                    let new = scene.next_buffer;
                    scene.next_buffer += 1;
                    if matches!(kind, Some(BufferType::Dma)) {
                        scene.holds.insert(new, buffer.clone());
                    }
                    let copy = match &source {
                        Source::Shm { stride, height, .. } => *stride as usize * *height as usize,
                        _ => 0,
                    };
                    scene.live.insert(new, copy);
                    scene.copied += copy;
                    ui.push((None, Event::Buffer { id: new, source, damage, prev }));
                    sent.buffer = Some(new);
                }
            }
            let at = loc + view.offset;
            Some(Node {
                surface: id,
                buffer: sent.buffer?,
                x: at.x,
                y: at.y,
                src: (view.src.loc.x, view.src.loc.y, view.src.size.w, view.src.size.h),
                dst: (view.dst.w, view.dst.h),
                scale: rs.buffer_scale().max(1),
                transform: transform_number(rs.buffer_transform()),
            })
        })
    }
}

/// The number a client's dmabuf was announced by, announcing it now if it
/// wasn't: its planes, which the viewer makes a texture from for each
/// commit that shows it.
fn dmabuf_planes(
    scene: &mut Scene,
    ui: &mut Vec<(Option<ViewId>, Event)>,
    buffer: &Buffer,
) -> std::io::Result<Option<Source>> {
    use smithay::backend::allocator::Buffer as _;
    if let Some(id) = scene.planes.get(&**buffer) {
        return Ok(Some(Source::Dmabuf { planes: *id }));
    }
    let Ok(dmabuf) = smithay::wayland::dmabuf::get_dmabuf(buffer) else { return Ok(None) };
    let size = dmabuf.size();
    let format = dmabuf.format();
    let mut planes = Vec::new();
    for ((fd, offset), stride) in dmabuf.handles().zip(dmabuf.offsets()).zip(dmabuf.strides()) {
        planes.push(proto::Plane { fd: Fd(fd.try_clone_to_owned()?), offset, stride });
    }
    let id = scene.next_planes;
    scene.next_planes += 1;
    scene.planes.insert((**buffer).clone(), id);
    ui.push((
        None,
        Event::Planes {
            id,
            width: size.w as u32,
            height: size.h as u32,
            format: format.code as u32,
            modifier: u64::from(format.modifier),
            planes,
        },
    ));
    Ok(Some(Source::Dmabuf { planes: id }))
}

/// A sync file that signals once the GPU work using a dmabuf, the
/// viewer's reads of it among them, has finished with one of its planes;
/// `None` when none is left to wait for, or the kernel can't say
/// (`DMA_BUF_IOCTL_EXPORT_SYNC_FILE`, Linux 6.0).
pub(crate) fn reads_of(buffer: &Buffer) -> Option<OwnedFd> {
    #[repr(C)]
    struct Export {
        flags: u32,
        fd: i32,
    }
    // _IOWR('b', 2, struct dma_buf_export_sync_file); DMA_BUF_SYNC_WRITE
    // asks for what a writer waits for, which is every reader.
    const EXPORT_SYNC_FILE: libc::c_ulong = 0xc008_6202;
    const SYNC_WRITE: u32 = 2;
    let dmabuf = smithay::wayland::dmabuf::get_dmabuf(buffer).ok()?;
    dmabuf.handles().find_map(|plane| {
        let mut export = Export { flags: SYNC_WRITE, fd: -1 };
        // SAFETY: the kernel reads and writes an `Export` for this ioctl,
        // and it's there through the call.
        let done = unsafe { libc::ioctl(plane.as_raw_fd(), EXPORT_SYNC_FILE, &raw mut export) };
        if done != 0 || export.fd < 0 {
            tracing::trace!("no sync file for a dmabuf: {}", std::io::Error::last_os_error());
            return None;
        }
        // SAFETY: the ioctl made it, and nothing else has it.
        let fence = unsafe { OwnedFd::from_raw_fd(export.fd) };
        let signaled = insulr_core::fds::wait_readable(&fence, Some(Duration::ZERO)).unwrap_or(false);
        (!signaled).then_some(fence)
    })
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::os::unix::net::UnixStream;
    use std::rc::Rc;
    use std::sync::mpsc;

    use crate::limits;
    use crate::proto::{Event, Layout, Pixels, Rect, Request, Source, Tree, ViewId};
    use crate::reactor;
    use crate::testing::{self, Do, Done, Ended};
    use crate::{Options, Server};

    type Told = Rc<RefCell<Vec<(Option<ViewId>, Event)>>>;

    fn buffers(told: &Told) -> Vec<(u64, Source, Vec<Rect>, Option<u64>)> {
        let events = std::mem::take(&mut *told.borrow_mut());
        let mut out = Vec::new();
        for (view, event) in events {
            match event {
                Event::Buffer { id, source, damage, prev } => out.push((id, source, damage, prev)),
                other => told.borrow_mut().push((view, other)),
            }
        }
        out
    }

    fn last_tree(told: &Told) -> Option<(u64, Tree)> {
        told.borrow().iter().rev().find_map(|(_, e)| match e {
            Event::Tree { root, tree } => Some((*root, tree.clone())),
            _ => None,
        })
    }

    fn last_layout(told: &Told, view: ViewId) -> Option<Layout> {
        told.borrow().iter().rev().find_map(|(v, e)| match e {
            Event::Layout(layout) if *v == Some(view) => Some(layout.clone()),
            _ => None,
        })
    }

    /// The first four bytes of a buffer's pixels.
    fn first_pixel(source: &Source, files: bool) -> [u8; 4] {
        let Source::Shm { pixels, .. } = source else { panic!("not shared memory") };
        let mut px = [0u8; 4];
        match pixels {
            Pixels::Bytes(bytes) => {
                assert!(!files);
                px.copy_from_slice(&bytes[..4]);
            }
            Pixels::Mapped { fd, len } => {
                assert!(files);
                let seals = rustix::fs::fcntl_get_seals(&fd.0).unwrap();
                assert!(seals.contains(rustix::fs::SealFlags::WRITE), "a memory file the viewer maps is sealed");
                assert!(*len >= 4);
                assert_eq!(rustix::io::pread(&fd.0, &mut px, 0).unwrap(), 4);
            }
        }
        px
    }

    // A window's surfaces reach the view as a tree with each surface's
    // buffer by number, announced once with its pixels; a later commit
    // announces only the buffer that changed, with its damage and the
    // buffer it replaces. What the view asks reaches the client.
    fn a_window_reaches_the_view_as_a_scene(files: bool) {
        let server = Server::new(Options { files, ..Default::default() }).unwrap();
        let told: Told = Rc::default();
        // The view draws a frame for each time it's told what to draw.
        let to_draw = Rc::new(Cell::new(false));
        let (sink, drawing) = (told.clone(), to_draw.clone());
        server.set_sink(move |view, event| {
            if matches!(event, Event::Layout(_) | Event::Tree { .. } | Event::Redraw) {
                drawing.set(true);
            }
            sink.borrow_mut().push((view, event));
        });
        let frames = Cell::new(0);
        let draw = || {
            if to_draw.replace(false) {
                frames.set(frames.get() + 1);
                let n = frames.get();
                server.request(Request::Frame { view: 1, time: n as u32 * 16, frame: n, frame_time: n * 16_000 });
            }
        };
        server.request(Request::AddView { view: 1, width: 100, height: 80, scale: 1.0 });
        server.request(Request::Mapped { view: 1, mapped: true });

        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(ours, Some(1));
        let (steps, asked) = mpsc::channel();
        let done = testing::run(theirs, asked);

        steps.send(Do::Draw).unwrap();
        assert_eq!(testing::wait(&done, &draw), Done::Drawn);
        let announced = buffers(&told);
        assert_eq!(announced.len(), 2, "a buffer for each surface");
        let (root, tree) = last_tree(&told).expect("a tree");
        assert_eq!(tree.size, Some((4, 4)));
        assert_eq!(tree.nodes.len(), 2);
        let (top, sub) = (&tree.nodes[0], &tree.nodes[1]);
        assert_eq!((top.surface, top.x, top.y, top.dst), (root, 0, 0, (4, 4)));
        assert_eq!((sub.x, sub.y, sub.dst), (2, 3, (2, 2)));
        let red = announced.iter().find(|b| b.0 == top.buffer).expect("the window's buffer");
        let green = announced.iter().find(|b| b.0 == sub.buffer).expect("the subsurface's buffer");
        assert_eq!(first_pixel(&red.1, files), [0, 0, 255, 255]);
        assert_eq!(first_pixel(&green.1, files), [0, 255, 0, 255]);
        assert!(matches!(red.1, Source::Shm { width: 4, height: 4, stride: 16, .. }));
        let layout = last_layout(&told, 1).expect("a layout for the view");
        assert_eq!(layout.windows.len(), 1);
        assert_eq!(layout.windows[0].root, root);
        let window = layout.windows[0].window;

        // the client draws its own surface again
        draw();
        told.borrow_mut().clear();
        steps.send(Do::Redraw).unwrap();
        assert_eq!(testing::wait(&done, &draw), Done::Redrawn);
        let announced = buffers(&told);
        assert_eq!(announced.len(), 1, "only the buffer that changed");
        let (blue, source, damage, prev) = &announced[0];
        assert_eq!(*prev, Some(red.0));
        assert_eq!(damage, &[Rect::new(1, 1, 2, 2)]);
        assert_eq!(first_pixel(source, files), [255, 0, 0, 255]);
        let (_, tree) = last_tree(&told).expect("the tree again");
        assert_eq!(tree.nodes[0].buffer, *blue);
        assert_eq!(tree.nodes[1].buffer, sub.buffer);

        // the view has finished with the first buffer: nothing shows it,
        // so nothing is announced again
        draw();
        told.borrow_mut().clear();
        server.request(Request::Release { buffers: vec![red.0] });
        assert!(buffers(&told).is_empty());

        // what the view asks reaches the client
        steps.send(Do::AwaitClose).unwrap();
        server.request(Request::Size { view: 1, width: 300, height: 200, scale: 1.0 });
        server.request(Request::CloseWindow { window });
        assert_eq!(testing::wait(&done, &draw), Done::Closed { size: (300, 200) });
        server.shutdown();
    }

    #[test]
    fn a_window_reaches_the_view_as_a_scene_in_memory() {
        a_window_reaches_the_view_as_a_scene(false);
    }

    #[test]
    fn a_window_reaches_another_process_in_sealed_files() {
        a_window_reaches_the_view_as_a_scene(true);
    }

    /// A compositor with a view that draws what it's told to at once, and
    /// what it's told.
    fn shown() -> (Rc<Server>, Told) {
        let server = Server::new(Options::default()).unwrap();
        let told: Told = Told::default();
        let (sink, weak) = (told.clone(), Rc::downgrade(&server));
        server.set_sink(move |view, event| {
            let drawn = matches!(event, Event::Layout(_) | Event::Tree { .. } | Event::Redraw);
            if let Some(server) = weak.upgrade().filter(|_| drawn) {
                server.request(Request::Frame { view: 1, time: 0, frame: 0, frame_time: 0 });
            }
            sink.borrow_mut().push((view, event));
        });
        server.with_state(|s| {
            s.add_view(1, (800, 600).into(), 1.0, false);
            s.set_mapped(1, true);
        });
        (server, told)
    }

    // A list as long as a client likes would make a message too long for a
    // viewer in another process to read.
    #[test]
    fn a_long_list_of_damage_is_told_as_one() {
        let (server, told) = shown();
        let ended = testing::rogue(&server, |r| {
            let (surface, ..) = r.window();
            let buffer = r.buffer(&r.pool(400 * 100), (100, 100), 400);
            surface.attach(Some(&buffer), 0, 0);
            surface.commit();
            r.roundtrip();
            surface.attach(Some(&buffer), 0, 0);
            let mut at = 0..;
            r.times(5000, |_| {
                let at = at.next().unwrap();
                surface.damage_buffer(at % 70, at / 70, 1, 1);
            });
            surface.commit();
        });
        assert_eq!(ended, Ended::Not);
        let damage = buffers(&told).pop().map(|(_, _, damage, _)| damage).unwrap();
        assert_eq!(damage, [Rect::new(0, 0, 70, 72)]);
    }

    // With no memory left for copies, a window goes on showing what it did
    // until the viewer has finished with some.
    #[test]
    fn copies_wait_for_memory() {
        let (server, told) = shown();
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, None);
        let (steps, asked) = mpsc::channel();
        let done = testing::run(ours, asked);
        steps.send(Do::Draw).unwrap();
        assert_eq!(testing::wait(&done, &|| ()), Done::Drawn);
        let window = buffers(&told)[0].0;
        let (_, tree) = last_tree(&told).unwrap();

        server.with_state(|s| {
            s.scene.live.insert(0, 1000);
            s.scene.copied = limits::COPIES + 1;
        });
        steps.send(Do::Redraw).unwrap();
        assert_eq!(testing::wait(&done, &|| ()), Done::Redrawn);
        assert!(buffers(&told).is_empty());
        assert_eq!(last_tree(&told).unwrap().1, tree);

        server.request(Request::Release { buffers: vec![0] });
        let again: Vec<Option<u64>> = buffers(&told).into_iter().map(|(_, _, _, prev)| prev).collect();
        assert_eq!(again, [Some(window)]);
        server.shutdown();
    }

    // In a process of its own, as how many files there can be is for all
    // of one.
    #[test]
    fn a_picture_that_couldnt_be_had_comes_later() {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        if std::env::var_os("INSULR_TEST_FILES").is_none() {
            let mut own = std::process::Command::new(std::env::current_exe().unwrap());
            own.args(["scene::tests::a_picture_that_couldnt_be_had_comes_later", "--exact"]);
            assert!(own.env("INSULR_TEST_FILES", "1").status().unwrap().success());
            return;
        }
        let (server, told) = shown();
        server.with_state(|s| s.scene.files = true);
        let (ours, theirs) = UnixStream::pair().unwrap();
        server.insert_client(theirs, None);
        let ((go, wait), (tell, done)) = (mpsc::channel::<()>(), mpsc::channel());
        let program = testing::start(ours, move |r| {
            let (surface, ..) = r.window();
            let buffer = r.buffer(&r.pool(64), (4, 4), 16);
            r.roundtrip();
            tell.send(()).unwrap();
            wait.recv().unwrap();
            surface.attach(Some(&buffer), 0, 0);
            surface.commit();
            r.roundtrip();
            tell.send(()).unwrap();
            let _ = wait.recv();
        });
        testing::wait(&done, &|| ());
        let was = getrlimit(Resource::Nofile);
        setrlimit(Resource::Nofile, Rlimit { current: Some(3), maximum: was.maximum }).unwrap();
        go.send(()).unwrap();
        testing::wait(&done, &|| ());
        assert!(buffers(&told).is_empty());
        setrlimit(Resource::Nofile, was).unwrap();
        let from = std::time::Instant::now();
        while buffers(&told).is_empty() {
            assert!(from.elapsed() < std::time::Duration::from_secs(5), "it was never drawn");
            reactor::current().turn(Some(std::time::Duration::from_millis(10)));
        }
        drop(go);
        testing::ended(program);
        server.shutdown();
    }
}
