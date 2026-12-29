//! A treemap: each item a rectangle as big as its share of the whole, with
//! the items under it inside it, under a strip that names it where there's
//! room. Hovering one says what it is; double-clicking one that's a pane
//! goes to it.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{cairo, gdk, glib, graphene, pango};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// What the map shows, as a tree.
pub struct Item {
    pub label: String,
    pub tooltip: String,
    /// What its area is a share of the whole of, such as its memory.
    pub size: f64,
    /// How busy it is, 0..=1, which strengthens its color.
    pub heat: f64,
    pub color: (f64, f64, f64),
    /// The pane it is, to go to.
    pub leaf: Option<glib::WeakRef<gtk::Widget>>,
    pub children: Vec<Item>,
}

/// An item where it's drawn.
struct Placed {
    rect: Rect,
    label: String,
    tooltip: String,
    heat: f64,
    color: (f64, f64, f64),
    leaf: Option<glib::WeakRef<gtk::Widget>>,
    /// Whether items under it are drawn inside it, below its name.
    parent: bool,
}

/// The height of the strip naming an item with items inside it, at the
/// desktop's usual text size.
const HEADER: f64 = 18.0;
/// The space between an item's edge and the items inside it.
const PAD: f64 = 3.0;

pub struct Map {
    pub area: gtk::DrawingArea,
    items: RefCell<Vec<Item>>,
    /// Parents before the items inside them.
    placed: RefCell<Vec<Placed>>,
}

impl Map {
    /// A map of nothing yet. Double-clicking a pane's rectangle calls
    /// `go` with it.
    pub fn new(go: impl Fn(&gtk::Widget) + 'static) -> Rc<Map> {
        let area = gtk::DrawingArea::builder().content_height(220).hexpand(true).has_tooltip(true).build();
        let map = Rc::new(Map { area: area.clone(), items: RefCell::default(), placed: RefCell::default() });
        let weak = Rc::downgrade(&map);
        area.set_draw_func(move |area, cr, _, _| {
            if let Some(map) = weak.upgrade() {
                draw(cr, &area.create_pango_layout(None), &map.placed.borrow(), map.text_scale());
            }
        });
        let weak = Rc::downgrade(&map);
        area.connect_query_tooltip(move |_, x, y, _, tooltip| {
            let Some(map) = weak.upgrade() else { return false };
            let placed = map.placed.borrow();
            let Some(item) = placed.iter().rev().find(|p| contains(p.rect, x as f64, y as f64)) else { return false };
            tooltip.set_text(Some(&item.tooltip));
            true
        });
        let weak = Rc::downgrade(&map);
        area.connect_resize(move |_, _, _| {
            if let Some(map) = weak.upgrade() {
                map.relayout();
            }
        });
        let click = gtk::GestureClick::new();
        let weak = Rc::downgrade(&map);
        click.connect_pressed(move |_, presses, x, y| {
            let Some(map) = weak.upgrade().filter(|_| presses == 2) else { return };
            let leaf = map
                .placed
                .borrow()
                .iter()
                .rev()
                .find(|p| contains(p.rect, x, y))
                .and_then(|p| p.leaf.as_ref())
                .and_then(|l| l.upgrade());
            if let Some(leaf) = leaf {
                go(&leaf);
            }
        });
        area.add_controller(click);
        map
    }

    /// How many times as large as usual the desktop has text.
    fn text_scale(&self) -> f64 {
        (f64::from(self.area.settings().gtk_xft_dpi()) / 1024.0 / 96.0).max(0.5)
    }

    pub fn set_items(&self, items: Vec<Item>) {
        *self.items.borrow_mut() = items;
        self.relayout();
    }

    fn relayout(&self) {
        let (w, h) = (self.area.width() as f64, self.area.height() as f64);
        let mut placed = Vec::new();
        if w > 0.0 && h > 0.0 {
            place(&self.items.borrow(), Rect { x: 0.0, y: 0.0, w, h }, HEADER * self.text_scale(), &mut placed);
        }
        *self.placed.borrow_mut() = placed;
        self.area.queue_draw();
    }
}

/// Lays `items` out in `rect`, each parent before the items inside it, under
/// a strip `strip` high.
fn place(items: &[Item], rect: Rect, strip: f64, out: &mut Vec<Placed>) {
    let mut sorted: Vec<&Item> = items.iter().filter(|i| i.size > 0.0).collect();
    sorted.sort_by(|a, b| b.size.total_cmp(&a.size));
    let sizes: Vec<f64> = sorted.iter().map(|i| i.size).collect();
    for (item, r) in sorted.into_iter().zip(squarify(&sizes, rect)) {
        let inside = item.children.iter().any(|c| c.size > 0.0) && r.w > 4.0 * PAD + 8.0 && r.h > 4.0 * PAD + 8.0;
        let header = inside && r.h > strip * 2.5 && r.w > 48.0;
        out.push(Placed {
            rect: r,
            label: item.label.clone(),
            tooltip: item.tooltip.clone(),
            heat: item.heat,
            color: item.color,
            leaf: item.leaf.clone(),
            parent: inside,
        });
        if inside {
            let top = if header { strip } else { PAD };
            let inner = Rect { x: r.x + PAD, y: r.y + top, w: r.w - 2.0 * PAD, h: r.h - top - PAD };
            place(&item.children, inner, strip, out);
        }
    }
}

/// Squarified treemap (Bruls, Huizing, van Wijk). `sizes` must be sorted
/// in descending order and positive.
pub fn squarify(sizes: &[f64], rect: Rect) -> Vec<Rect> {
    let total: f64 = sizes.iter().sum();
    let mut out = vec![Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 }; sizes.len()];
    if total <= 0.0 {
        return out;
    }
    let scale = rect.w * rect.h / total;
    let areas: Vec<f64> = sizes.iter().map(|s| s * scale).collect();
    let Rect { mut x, mut y, mut w, mut h } = rect;
    let mut i = 0;
    while i < areas.len() {
        let side = w.min(h);
        let mut j = i + 1;
        while j < areas.len() && worst(&areas[i..=j], side) <= worst(&areas[i..j], side) {
            j += 1;
        }
        let sum: f64 = areas[i..j].iter().sum();
        if w >= h {
            let strip = if h > 0.0 { sum / h } else { 0.0 };
            let mut cy = y;
            for k in i..j {
                let hk = if strip > 0.0 { areas[k] / strip } else { 0.0 };
                out[k] = Rect { x, y: cy, w: strip, h: hk };
                cy += hk;
            }
            x += strip;
            w -= strip;
        } else {
            let strip = if w > 0.0 { sum / w } else { 0.0 };
            let mut cx = x;
            for k in i..j {
                let wk = if strip > 0.0 { areas[k] / strip } else { 0.0 };
                out[k] = Rect { x: cx, y, w: wk, h: strip };
                cx += wk;
            }
            y += strip;
            h -= strip;
        }
        i = j;
    }
    out
}

/// Worst aspect ratio of a strip of `row` laid along `side`.
fn worst(row: &[f64], side: f64) -> f64 {
    let sum: f64 = row.iter().sum();
    let max = row.iter().cloned().fold(f64::MIN, f64::max);
    let min = row.iter().cloned().fold(f64::MAX, f64::min);
    let (s2, side2) = (sum * sum, side * side);
    (side2 * max / s2).max(s2 / (side2 * min))
}

fn contains(r: Rect, x: f64, y: f64) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

/// A stable color for each name, such as a workspace's.
pub fn color_for(name: &str) -> (f64, f64, f64) {
    const PALETTE: [(f64, f64, f64); 8] = [
        (0.21, 0.52, 0.89),
        (0.15, 0.64, 0.41),
        (0.90, 0.38, 0.0),
        (0.57, 0.25, 0.67),
        (0.11, 0.63, 0.67),
        (0.88, 0.11, 0.14),
        (0.77, 0.63, 0.0),
        (0.39, 0.27, 0.73),
    ];
    let hash = name.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
    PALETTE[hash as usize % PALETTE.len()]
}

pub fn rounded(cr: &cairo::Context, r: Rect, radius: f64) {
    let radius = radius.min(r.w / 2.0).min(r.h / 2.0);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(r.x + r.w - radius, r.y + radius, radius, -pi / 2.0, 0.0);
    cr.arc(r.x + r.w - radius, r.y + r.h - radius, radius, 0.0, pi / 2.0);
    cr.arc(r.x + radius, r.y + r.h - radius, radius, pi / 2.0, pi);
    cr.arc(r.x + radius, r.y + radius, radius, pi, 1.5 * pi);
    cr.close_path();
}

/// The gray of text on `fill`: black or white, whichever stands out more,
/// which is by 4.5:1 or more on any color.
fn text_on(fill: (f64, f64, f64)) -> f64 {
    let linear = |c: f64| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let luminance = 0.2126 * linear(fill.0) + 0.7152 * linear(fill.1) + 0.0722 * linear(fill.2);
    if luminance > 0.179 { 0.0 } else { 1.0 }
}

/// Draws `placed`, with the names laid out by `layout`, `scale` times as
/// large as usual.
fn draw(cr: &cairo::Context, layout: &pango::Layout, placed: &[Placed], scale: f64) {
    let mut font = pango::FontDescription::from_string("Sans");
    font.set_absolute_size(12.0 * scale * f64::from(pango::SCALE));
    layout.set_single_paragraph_mode(true);
    let dark = adw::StyleManager::default().is_dark();
    let background = if dark { (0.14, 0.14, 0.16) } else { (1.0, 1.0, 1.0) };
    for item in placed {
        let r = Rect { x: item.rect.x + 1.0, y: item.rect.y + 1.0, w: item.rect.w - 2.0, h: item.rect.h - 2.0 };
        if r.w <= 0.0 || r.h <= 0.0 {
            continue;
        }
        // The item's color mixed into the background: parents pale behind
        // what's inside them, idle items pale, busy ones fully saturated.
        let strength =
            if item.parent { if dark { 0.22 } else { 0.14 } } else { 0.35 + 0.65 * item.heat.clamp(0.0, 1.0) };
        let mix = |c: f64, bg: f64| bg + (c - bg) * strength;
        let fill = (mix(item.color.0, background.0), mix(item.color.1, background.1), mix(item.color.2, background.2));
        rounded(cr, r, if item.parent { 6.0 } else { 4.0 });
        cr.set_source_rgb(fill.0, fill.1, fill.2);
        let _ = cr.fill();

        let baseline = r.y + if item.parent { HEADER - 5.0 } else { 16.0 } * scale;
        if baseline >= r.y + r.h - 3.0 {
            continue;
        }
        font.set_weight(if item.parent { pango::Weight::Bold } else { pango::Weight::Normal });
        layout.set_font_description(Some(&font));
        layout.set_text(&item.label);
        let units = f64::from(pango::SCALE);
        if f64::from(layout.extents().0.width()) / units < r.w - 12.0 {
            let text = text_on(fill) as f32;
            let top = baseline - f64::from(layout.baseline()) / units;
            draw_layout(cr, layout, (r.x + 6.0, top), &gdk::RGBA::new(text, text, text, 1.0));
        }
    }
}

/// Draws `layout` with its top left at `at`. Text that cairo draws by
/// itself has one font, and an empty box for each letter it lacks.
fn draw_layout(cr: &cairo::Context, layout: &pango::Layout, (x, y): (f64, f64), color: &gdk::RGBA) {
    let snapshot = gtk::Snapshot::new();
    snapshot.translate(&graphene::Point::new(x as f32, y as f32));
    snapshot.append_layout(layout, color);
    if let Some(text) = snapshot.to_node() {
        text.draw(cr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarify_fills_the_rectangle() {
        let rect = Rect { x: 0.0, y: 0.0, w: 600.0, h: 280.0 };
        let sizes = [3000.0, 1500.0, 800.0, 400.0, 100.0];
        let rects = squarify(&sizes, rect);
        let area: f64 = rects.iter().map(|r| r.w * r.h).sum();
        assert!((area - rect.w * rect.h).abs() < 1e-6);
        for (r, s) in rects.iter().zip(sizes) {
            assert!((r.w * r.h - s * rect.w * rect.h / 5800.0).abs() < 1e-6);
            assert!(r.x >= -1e-9 && r.y >= -1e-9 && r.x + r.w <= rect.w + 1e-6 && r.y + r.h <= rect.h + 1e-6);
        }
    }

    #[test]
    fn text_takes_the_gray_that_stands_out() {
        assert_eq!(text_on((1.0, 1.0, 1.0)), 0.0);
        assert_eq!(text_on((0.0, 0.0, 0.0)), 1.0);
        // Where white looked the better, and had 3.2:1.
        assert_eq!(text_on((0.21, 0.6, 0.62)), 0.0);
    }

    #[test]
    fn squarify_single_and_empty() {
        let rect = Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        assert_eq!(squarify(&[42.0], rect), vec![rect]);
        assert!(squarify(&[], rect).is_empty());
    }

    fn item(label: &str, size: f64, children: Vec<Item>) -> Item {
        Item {
            label: label.into(),
            tooltip: String::new(),
            size,
            heat: 0.0,
            color: (0.0, 0.0, 0.0),
            leaf: None,
            children,
        }
    }

    #[test]
    fn children_go_inside_their_parents() {
        let items = vec![
            item("app1", 300.0, vec![item("1", 200.0, vec![]), item("2", 100.0, vec![])]),
            item("app2", 100.0, vec![]),
            item("idle", 0.0, vec![]),
        ];
        let mut placed = Vec::new();
        place(&items, Rect { x: 0.0, y: 0.0, w: 400.0, h: 200.0 }, HEADER, &mut placed);
        let labels: Vec<&str> = placed.iter().map(|p| p.label.as_str()).collect();
        // Nothing for what has no size; parents before what's inside them.
        assert_eq!(labels, ["app1", "1", "2", "app2"]);
        let parent = placed[0].rect;
        for child in &placed[1..3] {
            let r = child.rect;
            assert!(r.x >= parent.x && r.y >= parent.y + PAD);
            assert!(r.x + r.w <= parent.x + parent.w + 1e-6 && r.y + r.h <= parent.y + parent.h + 1e-6);
        }
        assert!(placed[0].parent && !placed[3].parent);
    }
}
