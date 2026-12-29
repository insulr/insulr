//! What a compositor says its views draw, kept as it was last told (see
//! [`Store`]), becomes `GdkTexture`s and goes into the widget's snapshot.
//! Shared memory arrives as a copy and is wrapped in a `GdkMemoryTexture`,
//! passing the damage on as its update region; a dmabuf's planes are
//! wrapped without a copy in a `GdkDmabufTexture`, which keeps their files
//! open until GTK is done. The client gets its buffer back sooner: once a
//! frame has been drawn without it, the compositor is told the view has
//! finished with it (see `Store::take_retired`), and gives it back when
//! the GPU has finished reading it. That is when its release point is
//! signaled, for a client that uses explicit sync.

use std::collections::HashMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::Arc;

use gtk::prelude::*;
use gtk::{gdk, glib, graphene};
use insulr_keeper::BAR_HEIGHT;
use insulr_keeper::proto::{Layout, Node, Pixels, Plane, Rect, ShmFormat, Source, Tree, ViewId};
use rustix::fs::{SealFlags, fcntl_get_seals, fstat};
use tracing::warn;

/// The most a cursor is wide or high.
const LARGEST_CURSOR: i32 = 512;

#[derive(Clone)]
enum Content {
    Texture(gdk::Texture),
    Color(gdk::RGBA),
}

/// A client's dmabuf: its planes' files, and what a texture needs to know
/// of them.
struct Planes {
    width: u32,
    height: u32,
    format: u32,
    modifier: u64,
    planes: Vec<(OwnedFd, u32, u32)>,
}

/// What a compositor last said its views draw.
#[derive(Default)]
pub struct Store {
    planes: HashMap<u64, Arc<Planes>>,
    buffers: HashMap<u64, Content>,
    trees: HashMap<u64, Tree>,
    layouts: HashMap<ViewId, Layout>,
    /// Buffers nothing drawn from now on shows, until a frame has been
    /// drawn without them.
    retired: Vec<u64>,
}

/// A sealed memory file's pages, mapped to read.
struct Mapping {
    ptr: *mut libc::c_void,
    len: usize,
}

// SAFETY: the pages are read only, and the file can't change or shrink, so
// it's the same to any thread, and any can unmap them.
unsafe impl Send for Mapping {}

impl Mapping {
    fn new(fd: &OwnedFd, len: usize) -> Option<Mapping> {
        let sealed = fcntl_get_seals(fd).is_ok_and(|seals| seals.contains(SealFlags::SHRINK | SealFlags::WRITE));
        let sized = fstat(fd).is_ok_and(|stat| usize::try_from(stat.st_size).is_ok_and(|size| size >= len));
        if len == 0 || !sealed || !sized {
            warn!("a buffer's pixels came in a file that isn't sealed, or is too short");
            return None;
        }
        // SAFETY: a new mapping, where nothing else is.
        let ptr =
            unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, fd.as_raw_fd(), 0) };
        (ptr != libc::MAP_FAILED).then_some(Mapping { ptr, len })
    }
}

impl AsRef<[u8]> for Mapping {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: `len` bytes are mapped there until this is dropped, of a
        // file that has as many. Its seals, seen before it was mapped, keep
        // it from being shortened or written to by anything.
        unsafe { std::slice::from_raw_parts(self.ptr.cast(), self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: mapped by `new`, whole, and what borrows it has gone.
        unsafe { libc::munmap(self.ptr, self.len) };
    }
}

fn update_region(damage: &[Rect]) -> gdk::cairo::Region {
    let rects: Vec<gdk::cairo::RectangleInt> =
        damage.iter().map(|r| gdk::cairo::RectangleInt::new(r.x, r.y, r.w, r.h)).collect();
    gdk::cairo::Region::create_rectangles(&rects)
}

fn shm_texture(
    (width, height, stride): (i32, i32, i32),
    format: ShmFormat,
    pixels: Pixels,
    prev: Option<&gdk::Texture>,
    damage: &[Rect],
) -> Option<gdk::Texture> {
    let format = match format {
        ShmFormat::Argb8888 => gdk::MemoryFormat::B8g8r8a8Premultiplied,
        ShmFormat::Xrgb8888 => gdk::MemoryFormat::B8g8r8x8,
        ShmFormat::Abgr8888 => gdk::MemoryFormat::R8g8b8a8Premultiplied,
        ShmFormat::Xbgr8888 => gdk::MemoryFormat::R8g8b8x8,
    };
    let bytes = match pixels {
        Pixels::Bytes(data) => glib::Bytes::from_owned(data),
        Pixels::Mapped { fd, len } => glib::Bytes::from_owned(Mapping::new(&fd.0, len)?),
    };
    if width <= 0 || height <= 0 || stride < width * 4 || bytes.len() < stride as usize * height as usize {
        return None;
    }
    let mut builder = gdk::MemoryTextureBuilder::new()
        .set_bytes(Some(&bytes))
        .set_width(width)
        .set_height(height)
        .set_stride(stride as usize)
        .set_format(format);
    if let Some(prev) = prev.filter(|p| p.width() == width && p.height() == height && !damage.is_empty()) {
        builder = builder.set_update_texture(Some(prev)).set_update_region(Some(&update_region(damage)));
    }
    Some(builder.build())
}

fn dmabuf_texture(planes: &Arc<Planes>, prev: Option<&gdk::Texture>, damage: &[Rect]) -> Option<gdk::Texture> {
    let display = gdk::Display::default()?;
    let mut builder = gdk::DmabufTextureBuilder::new()
        .set_display(&display)
        .set_width(planes.width)
        .set_height(planes.height)
        .set_fourcc(planes.format)
        .set_modifier(planes.modifier)
        .set_premultiplied(true)
        .set_n_planes(planes.planes.len() as u32);
    for (i, (fd, offset, stride)) in planes.planes.iter().enumerate() {
        // SAFETY: open for as long as the texture is there, as `held` has
        // it below.
        builder = unsafe { builder.set_fd(i as u32, fd.as_raw_fd()) }
            .set_offset(i as u32, *offset)
            .set_stride(i as u32, *stride);
    }
    let (w, h) = (planes.width as i32, planes.height as i32);
    if let Some(prev) = prev.filter(|p| p.width() == w && p.height() == h && !damage.is_empty()) {
        builder = builder.set_update_texture(Some(prev)).set_update_region(Some(&update_region(damage)));
    }
    // The texture reads the planes' files for as long as GTK has it, which
    // can be long after the client has the buffer back.
    let held = planes.clone();
    // SAFETY: the planes' files stay open until the texture is released,
    // as `held` has them. GDK checks what else it's told of them.
    let result = unsafe { builder.build_with_release_func(move || drop(held)) };
    match result {
        Ok(texture) => Some(texture),
        Err(e) => {
            warn!("dmabuf import failed ({:#x} {:#x}): {e}", planes.format, planes.modifier);
            None
        }
    }
}

fn append(snap: &gtk::Snapshot, content: &Content, node: &Node, (x, y): (i32, i32)) {
    let (src_x, src_y, src_w, src_h) = node.src;
    let (dst_w, dst_h) = node.dst;
    if src_w <= 0.0 || src_h <= 0.0 || dst_w <= 0 || dst_h <= 0 {
        return;
    }
    let dst = graphene::Rect::new(x as f32, y as f32, dst_w as f32, dst_h as f32);
    let tex = match content {
        Content::Color(color) => {
            snap.append_color(color, &dst);
            return;
        }
        Content::Texture(t) => t,
    };
    let bw = tex.width() as f64 / node.scale as f64;
    let bh = tex.height() as f64 / node.scale as f64;
    let sx = dst_w as f64 / src_w;
    let sy = dst_h as f64 / src_h;
    let full = graphene::Rect::new(
        (x as f64 - src_x * sx) as f32,
        (y as f64 - src_y * sy) as f32,
        (bw * sx) as f32,
        (bh * sy) as f32,
    );
    let cropped = src_x != 0.0 || src_y != 0.0 || (src_w - bw).abs() > 0.01 || (src_h - bh).abs() > 0.01;
    if cropped {
        snap.push_clip(&dst);
        snap.append_texture(tex, &full);
        snap.pop();
    } else {
        snap.append_texture(tex, &full);
    }
}

/// A title bar for a window that asked for server-side decorations: its
/// title and a close button.
fn draw_bar(snap: &gtk::Snapshot, widget: &gtk::Widget, bar: Rect, title: &str, active: bool) {
    let rect = graphene::Rect::new(bar.x as f32, bar.y as f32, bar.w as f32, bar.h as f32);
    let shade = if active { 0.16 } else { 0.24 };
    snap.append_color(&gdk::RGBA::new(shade, shade, shade + 0.02, 1.0), &rect);
    let fg = gdk::RGBA::new(1.0, 1.0, 1.0, if active { 0.95 } else { 0.7 });
    let layout = widget.create_pango_layout(Some(title));
    layout.set_width((bar.w - BAR_HEIGHT - 16).max(1) * gtk::pango::SCALE);
    layout.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let (_, text_h) = layout.pixel_size();
    snap.save();
    snap.translate(&graphene::Point::new(bar.x as f32 + 10.0, bar.y as f32 + (bar.h - text_h) as f32 / 2.0));
    snap.append_layout(&layout, &fg);
    snap.restore();
    let cx = (bar.x + bar.w - BAR_HEIGHT / 2) as f32;
    let cy = (bar.y + bar.h / 2) as f32;
    let path = gtk::gsk::PathBuilder::new();
    path.move_to(cx - 5.0, cy - 5.0);
    path.line_to(cx + 5.0, cy + 5.0);
    path.move_to(cx + 5.0, cy - 5.0);
    path.line_to(cx - 5.0, cy + 5.0);
    snap.append_stroke(&path.to_path(), &gtk::gsk::Stroke::new(1.5), &fg);
}

/// A cursor's size, and its hotspot within it, from its picture's size, its
/// scale and the hotspot its client gives. An X server refuses a cursor
/// whose hotspot is outside it, and GDK ends the process at that. One that's
/// larger than any cursor would cover what's around the pointer.
fn cursor_shape((w, h): (i32, i32), scale: i32, (x, y): (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let (w, h) = ((w / scale.max(1)).max(1), (h / scale.max(1)).max(1));
    (w.max(h) <= LARGEST_CURSOR).then(|| (w, h, x.clamp(0, w - 1), y.clamp(0, h - 1)))
}

impl Store {
    /// A client's dmabuf was announced.
    pub fn planes(&mut self, id: u64, (width, height): (u32, u32), format: u32, modifier: u64, planes: Vec<Plane>) {
        let planes = planes.into_iter().map(|p| (p.fd.0, p.offset, p.stride)).collect();
        self.planes.insert(id, Arc::new(Planes { width, height, format, modifier, planes }));
    }

    pub fn planes_gone(&mut self, id: u64) {
        self.planes.remove(&id);
    }

    /// What a surface shows from now on, in place of `prev`.
    pub fn buffer(&mut self, id: u64, source: Source, damage: &[Rect], prev: Option<u64>) {
        let before = prev.and_then(|prev| match self.buffers.get(&prev) {
            Some(Content::Texture(texture)) => Some(texture.clone()),
            _ => None,
        });
        let content = match source {
            Source::Shm { width, height, stride, format, pixels } => {
                shm_texture((width, height, stride), format, pixels, before.as_ref(), damage).map(Content::Texture)
            }
            Source::Dmabuf { planes } => self
                .planes
                .get(&planes)
                .and_then(|planes| dmabuf_texture(planes, before.as_ref(), damage))
                .map(Content::Texture),
            Source::Color { r, g, b, a } => Some(Content::Color(gdk::RGBA::new(r, g, b, a))),
        };
        if let Some(content) = content {
            self.buffers.insert(id, content);
        }
        if let Some(prev) = prev {
            self.retire(prev);
        }
    }

    fn retire(&mut self, buffer: u64) {
        if !self.retired.contains(&buffer) {
            self.retired.push(buffer);
        }
    }

    /// A root's surfaces changed. The buffers of those it lost are no
    /// longer drawn.
    pub fn tree(&mut self, root: u64, tree: Option<Tree>) {
        let old = match tree {
            Some(tree) => self.trees.insert(root, tree),
            None => self.trees.remove(&root),
        };
        let Some(old) = old else { return };
        let shown = |buffer: u64| self.trees.values().any(|tree| tree.nodes.iter().any(|node| node.buffer == buffer));
        let lost: Vec<u64> = old.nodes.iter().map(|node| node.buffer).filter(|buffer| !shown(*buffer)).collect();
        for buffer in lost {
            self.retire(buffer);
        }
    }

    pub fn layout(&mut self, view: ViewId, layout: Layout) {
        self.layouts.insert(view, layout);
    }

    pub fn forget_view(&mut self, view: ViewId) {
        self.layouts.remove(&view);
    }

    pub fn has_retired(&self) -> bool {
        !self.retired.is_empty()
    }

    /// The buffers a frame has now been drawn without, for the compositor
    /// to have back.
    pub fn take_retired(&mut self) -> Vec<u64> {
        let retired = std::mem::take(&mut self.retired);
        for buffer in &retired {
            self.buffers.remove(buffer);
        }
        retired
    }

    /// Draw a root's surfaces, `origin` being the root surface's position.
    pub fn draw_tree(&self, root: u64, origin: (i32, i32), snap: &gtk::Snapshot) {
        let Some(tree) = self.trees.get(&root) else { return };
        for node in &tree.nodes {
            if let Some(content) = self.buffers.get(&node.buffer) {
                append(snap, content, node, (origin.0 + node.x, origin.1 + node.y));
            }
        }
    }

    /// A view's contents: its shown windows bottom to top, then their
    /// popups.
    pub fn snapshot(&self, view: ViewId, widget: &gtk::Widget, snap: &gtk::Snapshot, w: f32, h: f32) {
        let Some(layout) = self.layouts.get(&view).filter(|layout| !layout.windows.is_empty()) else { return };
        snap.push_clip(&graphene::Rect::new(0.0, 0.0, w, h));
        for placed in &layout.windows {
            if placed.dim {
                snap.append_color(&gdk::RGBA::new(0.0, 0.0, 0.0, 0.3), &graphene::Rect::new(0.0, 0.0, w, h));
            }
            if let Some(bar) = placed.bar {
                draw_bar(snap, widget, bar, &placed.title, placed.active);
            }
            self.draw_tree(placed.root, (placed.x, placed.y), snap);
        }
        for (root, x, y) in &layout.popups {
            self.draw_tree(*root, (*x, *y), snap);
        }
        snap.pop();
    }

    /// A cursor from a client's cursor surface, at the surface's own scale.
    /// None when it's too large for one.
    pub fn cursor(&self, root: u64, hotspot: (i32, i32)) -> Option<gdk::Cursor> {
        let node = self.trees.get(&root)?.nodes.iter().find(|node| node.surface == root)?;
        let Content::Texture(texture) = self.buffers.get(&node.buffer)?.clone() else { return None };
        let (w, h, x, y) = cursor_shape((texture.width(), texture.height()), node.scale, hotspot)?;
        let fallback = gdk::Cursor::from_name("default", None);
        gdk::Cursor::from_callback(
            move |_, _size, _scale, width, height, hx, hy| {
                (*width, *height, *hx, *hy) = (w, h, x, y);
                texture.clone()
            },
            fallback.as_ref(),
        )
    }

    /// The size of a root surface, for drag icons.
    pub fn root_size(&self, root: u64) -> Option<(i32, i32)> {
        self.trees.get(&root)?.size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(surface: u64, buffer: u64) -> Node {
        Node { surface, buffer, x: 0, y: 0, src: (0.0, 0.0, 1.0, 1.0), dst: (1, 1), scale: 1, transform: 0 }
    }

    fn color(store: &mut Store, id: u64, prev: Option<u64>) {
        store.buffer(id, Source::Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 }, &[], prev);
    }

    // A buffer is the client's again once nothing shows it: replaced on
    // its surface, or its surface gone from every tree.
    #[test]
    fn buffers_nothing_shows_are_given_back() {
        let mut store = Store::default();
        color(&mut store, 1, None);
        color(&mut store, 2, None);
        store.tree(10, Some(Tree { nodes: vec![node(10, 1), node(11, 2)], size: Some((1, 1)) }));
        assert!(!store.has_retired());

        // surface 10 shows another buffer: the old one is still drawn
        // until a frame has been drawn without it
        color(&mut store, 3, Some(1));
        assert!(store.buffers.contains_key(&1));
        store.tree(10, Some(Tree { nodes: vec![node(10, 3), node(11, 2)], size: Some((1, 1)) }));
        assert_eq!(store.take_retired(), [1]);
        assert!(!store.buffers.contains_key(&1));

        // the subsurface went, then the whole root
        store.tree(10, Some(Tree { nodes: vec![node(10, 3)], size: Some((1, 1)) }));
        assert_eq!(store.take_retired(), [2]);
        store.tree(10, None);
        assert_eq!(store.take_retired(), [3]);
        assert!(store.buffers.is_empty() && store.trees.is_empty());
    }

    #[test]
    fn a_cursors_hotspot_is_in_it() {
        assert_eq!(cursor_shape((48, 48), 2, (4, 4)), Some((24, 24, 4, 4)));
        assert_eq!(cursor_shape((32, 32), 1, (1000, -5)), Some((32, 32, 31, 0)));
        assert_eq!(cursor_shape((32, 32), 100, (0, 0)), Some((1, 1, 0, 0)));
        assert_eq!(cursor_shape((3000, 16), 1, (0, 0)), None);
    }

    // A root two trees could both name keeps its buffer while either does.
    #[test]
    fn a_buffer_another_tree_shows_stays() {
        let mut store = Store::default();
        color(&mut store, 1, None);
        store.tree(10, Some(Tree { nodes: vec![node(10, 1)], size: None }));
        store.tree(20, Some(Tree { nodes: vec![node(10, 1)], size: None }));
        store.tree(10, None);
        assert!(!store.has_retired());
        store.tree(20, None);
        assert_eq!(store.take_retired(), [1]);
    }
}
