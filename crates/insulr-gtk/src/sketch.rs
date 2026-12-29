//! Pictures of what Preferences' layout settings change: small drawings of
//! the window or its panes in the theme's colors, with the part a setting
//! is about in the accent color. A setting with choices shows a picture of
//! each to pick from; a switch shows one of how it is now.

use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{cairo, gdk, glib};

use crate::panes::{Arranged, Plan, Plans};
use crate::settings::{
    Arrangement, BrowserTabs, Choice, HeaderBar, ImageFit, Layout, MainSide, PaneHeaders, Side, Sidebar, SidebarTabs,
    StackTabs, TabPlacement,
};
use crate::treemap::{Rect, rounded};

/// A picture's size on screen, 16:10 as windows often are.
const WIDTH: i32 = 112;
const HEIGHT: i32 = 70;
/// The size pictures are drawn at, scaled to fit.
const W: f64 = 96.0;
const H: f64 = 60.0;
/// How much bigger pictures of panes are drawn than those of the window.
const ZOOM: f64 = 1.5;
/// The most pictures on a line, so every setting's line up.
const PER_LINE: u32 = 3;

/// The window's parts, in pictures of it.
const HEADER_BAR: f64 = 7.0;
const TAB_BAR: f64 = 6.0;
const TAB_TREE: f64 = 15.0;
const SIDEBAR: f64 = 24.0;
const COMPACT: f64 = 8.0;
/// A pane's header, and how far apart the lines of text in it are.
const PANE_HEADER: f64 = 3.0;
const LINE: f64 = 2.6;

/// The pictures of a page, to draw again as its settings change.
#[derive(Clone, Default)]
pub struct Sketches(Rc<RefCell<Vec<glib::WeakRef<gtk::DrawingArea>>>>);

impl Sketches {
    pub fn redraw(&self) {
        self.0.borrow_mut().retain(|area| area.upgrade().inspect(|area| area.queue_draw()).is_some());
    }
}

/// A row that picks one of `T`'s choices by its picture, drawn by `draw`
/// over its label, starting at `current` and calling `chosen` with each one
/// picked. `tips` are the choices' tooltips.
pub fn choice<T: Choice>(
    sketches: &Sketches,
    title: &str,
    subtitle: &str,
    tips: &[(T, &str)],
    current: T,
    chosen: impl Fn(T) + 'static,
    draw: impl Fn(&Pen, T) + 'static,
) -> adw::PreferencesRow {
    let (chosen, draw) = (Rc::new(chosen), Rc::new(draw));
    let cards = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .max_children_per_line(PER_LINE)
        .column_spacing(12)
        .row_spacing(12)
        .halign(gtk::Align::Start)
        .css_classes(["sketch-cards"])
        .build();
    crate::a11y::name(&cards, title);
    let mut group: Option<gtk::ToggleButton> = None;
    for &c in T::ALL {
        let draw = draw.clone();
        let (picture, _) = picture(sketches, move |pen| draw(pen, c));
        // Over the middle of its name, which can be wider.
        picture.set_halign(gtk::Align::Center);
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
        content.append(&picture);
        content.append(&gtk::Label::new(Some(&c.label())));
        let card = gtk::ToggleButton::builder().child(&content).css_classes(["sketch-card"]).build();
        crate::a11y::name(&card, &c.label());
        if let Some((_, tip)) = tips.iter().find(|(of, _)| *of == c) {
            card.set_tooltip_text(Some(tip));
        }
        card.set_group(group.as_ref());
        card.set_active(c == current);
        let chosen = chosen.clone();
        card.connect_toggled(move |card| {
            if card.is_active() {
                chosen(c);
            }
        });
        crate::a11y::put_in(&cards, &card, -1);
        group.get_or_insert(card);
    }
    row(title, subtitle, None, &cards)
}

/// A row with a switch, starting `active` and calling `toggled` as it's
/// flipped, over a picture of how it is, drawn by `draw`.
pub fn switch(
    sketches: &Sketches,
    title: &str,
    subtitle: &str,
    active: bool,
    toggled: impl Fn(bool) + 'static,
    draw: impl Fn(&Pen, bool) + 'static,
) -> adw::PreferencesRow {
    let switch = gtk::Switch::builder().active(active).valign(gtk::Align::Center).build();
    crate::a11y::name(&switch, title);
    let on = switch.downgrade();
    let (picture, area) = picture(sketches, move |pen| draw(pen, on.upgrade().is_some_and(|s| s.is_active())));
    switch.connect_active_notify(move |switch| {
        toggled(switch.is_active());
        area.queue_draw();
    });
    row(title, subtitle, Some(switch.upcast_ref()), &picture)
}

/// A row laid out as an `adw::ActionRow` is, with `suffix` beside its title
/// and `body` under it.
fn row(title: &str, subtitle: &str, suffix: Option<&gtk::Widget>, body: &impl IsA<gtk::Widget>) -> adw::PreferencesRow {
    let label = |text: &str, class: &str| {
        gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .css_classes([class])
            .build()
    };
    // Spaced as libadwaita spaces an ActionRow's.
    let titles = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(3)
        .margin_top(6)
        .margin_bottom(6)
        .valign(gtk::Align::Center)
        .hexpand(true)
        .build();
    titles.append(&label(title, "title"));
    if !subtitle.is_empty() {
        titles.append(&label(subtitle, "subtitle"));
    }
    let header = gtk::Box::builder().spacing(6).height_request(50).build();
    header.append(&titles);
    if let Some(suffix) = suffix {
        header.append(suffix);
    }
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(12)
        .build();
    content.append(&header);
    content.append(body);
    adw::PreferencesRow::builder().title(title).activatable(false).focusable(false).child(&content).build()
}

/// A picture drawn by `draw`, kept in `sketches`, in its frame.
fn picture(sketches: &Sketches, draw: impl Fn(&Pen) + 'static) -> (gtk::Box, gtk::DrawingArea) {
    let area = gtk::DrawingArea::builder()
        .content_width(WIDTH)
        .content_height(HEIGHT)
        .css_classes(["sketch"])
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build();
    area.set_draw_func(move |area, cr, width, height| {
        // Its own color is the accent's; its frame's is the text's.
        let fg = area.parent().map_or_else(|| area.color(), |frame| frame.color());
        cr.scale(f64::from(width) / W, f64::from(height) / H);
        draw(&Pen { cr, fg, accent: area.color() });
    });
    sketches.0.borrow_mut().push(area.downgrade());
    let frame = gtk::Box::builder()
        .css_classes(["sketch-frame"])
        .overflow(gtk::Overflow::Hidden)
        .halign(gtk::Align::Start)
        .build();
    frame.append(&area);
    (frame, area)
}

/// What pictures are drawn with: the text's color and the accent's.
pub struct Pen<'a> {
    cr: &'a cairo::Context,
    fg: gdk::RGBA,
    accent: gdk::RGBA,
}

/// One of a pen's colors, and how strong, 0 to 1.
#[derive(Clone, Copy)]
enum Ink {
    Fg(f64),
    Accent(f64),
}

use Ink::{Accent, Fg};

impl Pen<'_> {
    fn ink(&self, ink: Ink) {
        let (color, strength) = match ink {
            Fg(strength) => (self.fg, strength),
            Accent(strength) => (self.accent, strength),
        };
        let c = f64::from;
        self.cr.set_source_rgba(c(color.red()), c(color.green()), c(color.blue()), c(color.alpha()) * strength);
    }

    fn fill(&self, ink: Ink, x: f64, y: f64, w: f64, h: f64, radius: f64) {
        rounded(self.cr, Rect { x, y, w, h }, radius);
        self.ink(ink);
        let _ = self.cr.fill();
    }

    /// A line round the inside of the rectangle.
    fn border(&self, ink: Ink, Rect { x, y, w, h }: Rect, radius: f64, width: f64) {
        let half = width / 2.0;
        rounded(self.cr, Rect { x: x + half, y: y + half, w: w - width, h: h - width }, (radius - half).max(0.0));
        self.ink(ink);
        self.cr.set_line_width(width);
        let _ = self.cr.stroke();
    }

    /// A dashed line round it: what shows only while the pointer is there.
    fn dashed(&self, ink: Ink, rect: Rect) {
        self.cr.set_dash(&[1.4, 1.0], 0.0);
        self.border(ink, rect, 0.6, 0.6);
        self.cr.set_dash(&[], 0.0);
    }

    /// A line of text, its middle at `y`.
    fn text(&self, ink: Ink, x: f64, y: f64, w: f64) {
        self.fill(ink, x, y - 0.7, w, 1.4, 0.7);
    }

    fn dot(&self, ink: Ink, x: f64, y: f64, radius: f64) {
        self.cr.new_sub_path();
        self.cr.arc(x, y, radius, 0.0, 2.0 * PI);
        self.ink(ink);
        let _ = self.cr.fill();
    }

    /// Takes `amount` of what's drawn in the rectangle away, so what's
    /// behind the picture shows through.
    fn erase(&self, x: f64, y: f64, w: f64, h: f64, amount: f64) {
        let _ = self.cr.save();
        self.cr.set_operator(cairo::Operator::DestOut);
        self.cr.rectangle(x, y, w, h);
        self.cr.set_source_rgba(0.0, 0.0, 0.0, amount);
        let _ = self.cr.fill();
        let _ = self.cr.restore();
    }

    /// Draws `draw` kept inside the rectangle.
    fn within(&self, x: f64, y: f64, w: f64, h: f64, draw: impl FnOnce()) {
        let _ = self.cr.save();
        self.cr.rectangle(x, y, w, h);
        self.cr.clip();
        draw();
        let _ = self.cr.restore();
    }

    /// Draws `draw` `ZOOM` times as big, given the room that leaves.
    fn zoomed(&self, draw: impl FnOnce(f64, f64)) {
        let _ = self.cr.save();
        self.cr.scale(ZOOM, ZOOM);
        draw(W / ZOOM, H / ZOOM);
        let _ = self.cr.restore();
    }

    /// The pointer, its tip at `x`, `y`.
    fn pointer(&self, x: f64, y: f64) {
        self.cr.move_to(x, y);
        for (dx, dy) in [(0.0, 5.2), (1.3, 4.0), (2.3, 6.1), (3.1, 5.7), (2.2, 3.7), (3.8, 3.7)] {
            self.cr.line_to(x + dx, y + dy);
        }
        self.cr.close_path();
        self.ink(Fg(0.85));
        let _ = self.cr.fill();
    }
}

/// The workspace list on `side`.
pub fn workspace_list(pen: &Pen, layout: &Layout, side: Side) {
    let mut layout = layout.clone();
    layout.sidebar_side = side;
    layout.sidebar = Sidebar::Full;
    window(pen, &layout, Some(Part::WorkspaceList));
}

/// A workspace's tabs `placed` so.
pub fn workspace_tabs(pen: &Pen, layout: &Layout, placed: TabPlacement) {
    let mut layout = layout.clone();
    layout.workspace_tabs = placed;
    layout.tabs_in_sidebar = SidebarTabs::Apart;
    window(pen, &layout, Some(Part::Tabs));
}

/// The workspaces' tabs `listed` so in the workspace list.
pub fn sidebar_tabs(pen: &Pen, layout: &Layout, listed: SidebarTabs) {
    let mut layout = layout.clone();
    layout.tabs_in_sidebar = listed;
    if layout.sidebar_shown() != Sidebar::Full {
        layout.sidebar = Sidebar::Full;
    }
    window(pen, &layout, Some(Part::Tabs));
}

/// When the header bar shows: on a screen with a window on it, and on one
/// a window fills.
pub fn header_bar(pen: &Pen, shown: HeaderBar) {
    let (windowed, fullscreen) = match shown {
        HeaderBar::Always => (true, true),
        HeaderBar::Windowed => (true, false),
        HeaderBar::TopEdge => (false, false),
    };
    screen(pen, 3.5, false, windowed);
    screen(pen, 51.5, true, fullscreen);
}

/// Which panes show their headers.
pub fn pane_headers(pen: &Pen, shown: PaneHeaders) {
    pen.zoomed(|w, h| {
        for (i, rect) in tiled(Rect { x: 0.75, y: 0.75, w: w - 1.5, h: h - 1.5 }).into_iter().enumerate() {
            let focused = i == 2;
            let header = match shown {
                PaneHeaders::Always => Header::About,
                PaneHeaders::Focused if focused => Header::About,
                PaneHeaders::TopEdge if focused => Header::Edge,
                _ => Header::None,
            };
            pane(pen, rect, header, if focused { Accent(0.9) } else { Fg(0.16) });
        }
    });
}

/// The focused pane's header above it, and the other pane keeping room
/// for its own, blank, or not.
pub fn header_room(pen: &Pen, keep: bool) {
    pen.zoomed(|w, h| {
        let half = (w - 2.5) / 2.0;
        let other = if keep { Header::Blank } else { Header::None };
        pane(pen, Rect { x: 0.75, y: 0.75, w: half, h: h - 1.5 }, other, Fg(0.16));
        pane(pen, Rect { x: 1.75 + half, y: 0.75, w: half, h: h - 1.5 }, Header::About, Accent(0.9));
    });
}

/// Where a stack of panes lists its tabs.
pub fn stack_tabs(pen: &Pen, placed: StackTabs) {
    pen.zoomed(|w, h| {
        let rect = Rect { x: 0.75, y: 0.75, w: w - 1.5, h: h - 1.5 };
        let Rect { x, y, w, h } = rect;
        let head = 4.5;
        pen.fill(Fg(0.03), x, y, w, h, 0.8);
        // As an accordion, the others' headers are under the one in front
        // and its content, each as wide as the stack.
        if placed == StackTabs::Accordion {
            pen.fill(Accent(0.8), x, y, w, head, 0.8);
            pen.text(Fg(0.5), x + 1.2, y + head / 2.0, 9.0);
            let rows = y + h - 2.0 * head;
            lines(pen, x + 1.5, y + head + 2.2, w - 3.0, rows - 1.0);
            for i in 0..2 {
                let top = rows + head * f64::from(i);
                pen.fill(Accent(0.35), x, top + 0.3, w, head - 0.3, 0.0);
                pen.text(Fg(0.3), x + 1.2, top + head / 2.0, 7.0 + 3.0 * f64::from(i));
            }
            pen.border(Fg(0.25), rect, 0.8, 0.6);
            return;
        }
        pen.fill(Fg(0.09), x, y, w, head, 0.8);
        for i in 1..=3 {
            pen.dot(Fg(0.3), x + w - 2.5 * f64::from(i), y + head / 2.0, 0.55);
        }
        let (mut left, mut across) = (x, w);
        if placed == StackTabs::Top {
            for i in 0..3 {
                chip(pen, x + 1.0 + 12.5 * f64::from(i), y + head / 2.0, 11.5, 3.2, i == 0, true);
            }
        } else {
            pen.text(Fg(0.35), x + 1.2, y + head / 2.0, 9.0);
            across -= 14.0;
            let list = if placed == StackTabs::Left { x } else { x + across };
            side_tabs(pen, list, y + head, 14.0, h - head, 3);
            if placed == StackTabs::Left {
                left += 14.0;
            }
        }
        lines(pen, left + 1.5, y + head + 2.2, across - 3.0, y + h - 1.0);
        pen.border(Fg(0.25), rect, 0.8, 0.6);
    });
}

/// A tab's panes arranged as `how`, with a main pane as `layout` starts
/// one.
pub fn arrangement(pen: &Pen, layout: &Layout, how: Arrangement) {
    let share = f64::from(layout.main_share) / 100.0;
    let columns = layout.grid_columns as usize;
    let how = Arranged { arrangement: how, side: layout.main_side, share, mains: 1, columns };
    arranged(pen, layout.edge_marks, how);
}

/// A tab's main pane on `side`, with the share `layout` starts one with.
pub fn main_side(pen: &Pen, layout: &Layout, side: MainSide) {
    let share = f64::from(layout.main_share) / 100.0;
    arranged(pen, true, Arranged { arrangement: Arrangement::MainStack, side, share, mains: 1, columns: 0 });
}

/// A tab's panes arranged as `how` says: its main pane, or the first, in
/// the accent color.
pub fn arranged(pen: &Pen, marks: bool, how: Arranged) {
    pen.zoomed(|w, h| {
        let area = Rect { x: 0.75, y: 0.75, w: w - 1.5, h: h - 1.5 };
        let panes = match how.arrangement {
            Arrangement::Scroll => return strip(pen, w, h, marks, true),
            Arrangement::Manual => {
                for (i, rect) in tiled(area).into_iter().enumerate() {
                    pane(pen, rect, Header::Plain, Fg(if i == 2 { 0.35 } else { 0.16 }));
                }
                return;
            }
            Arrangement::Grid => 5,
            Arrangement::Monocle => 3,
            Arrangement::MainStack | Arrangement::Deck => 3 + how.mains,
        };
        let Some(plan) = how.plan(panes) else { return };
        let stacked = stacked_in(&plan);
        let gap = 0.5;
        let mut stack_drawn = false;
        for (place, part) in plan.rects() {
            let rect = Rect {
                x: area.x + area.w * part.x + gap,
                y: area.y + area.h * part.y + gap,
                w: area.w * part.w - 2.0 * gap,
                h: area.h * part.h - 2.0 * gap,
            };
            let main = place < how.mains && how.arrangement.has_main();
            if !stacked.contains(&place) {
                pane(pen, rect, if main { Header::About } else { Header::Plain }, Fg(0.16));
                continue;
            }
            // A stack is one pane, with a tab for each of its panes.
            if std::mem::replace(&mut stack_drawn, true) {
                continue;
            }
            pane(pen, rect, Header::None, Fg(0.16));
            pen.fill(Fg(0.09), rect.x, rect.y, rect.w, PANE_HEADER, 0.8);
            let tab = ((rect.w - 2.0) / stacked.len() as f64).min(9.0);
            for i in 0..stacked.len() {
                chip(pen, rect.x + 1.0 + tab * i as f64, rect.y + PANE_HEADER / 2.0, tab - 0.6, 2.2, i == 0, true);
            }
        }
    });
}

/// The places `plan` stacks.
fn stacked_in(plan: &Plan) -> Vec<usize> {
    match plan {
        Plan::Item(_) => Vec::new(),
        Plan::Stack(places) => places.clone(),
        Plan::Split { parts, .. } => parts.iter().flat_map(|(_, part)| stacked_in(part)).collect(),
    }
}

/// A picture of a tab's panes arranged as `how`, `scale` times the size
/// Preferences has them, for a menu or a card to show.
pub fn arranged_picture(how: Arranged, scale: f64) -> gtk::Widget {
    let (frame, area) = picture(&Sketches::default(), move |pen| arranged(pen, true, how));
    area.set_content_width((f64::from(WIDTH) * scale).round() as i32);
    area.set_content_height((f64::from(HEIGHT) * scale).round() as i32);
    frame.upcast()
}

/// A small picture of how a tab is arranged, as a button's icon: its panes
/// as blocks in the button's own color, drawn on whole pixels as symbolic
/// icons are.
#[derive(Clone)]
pub struct Glyph {
    area: gtk::DrawingArea,
    how: Rc<std::cell::Cell<Arranged>>,
}

/// A glyph's size, as a symbolic icon's.
const GLYPH: i32 = 16;

impl Glyph {
    pub fn new() -> Glyph {
        let how = Rc::new(std::cell::Cell::new(Arranged::default()));
        let area = gtk::DrawingArea::builder()
            .content_width(GLYPH)
            .content_height(GLYPH)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let shown = how.clone();
        area.set_draw_func(move |area, cr, _, _| {
            glyph(&Pen { cr, fg: area.color(), accent: area.color() }, shown.get());
        });
        Glyph { area, how }
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    /// Shows the tab arranged as `how`.
    pub fn set(&self, how: Arranged) {
        if self.how.replace(how) != how {
            self.area.queue_draw();
        }
    }
}

/// The blocks of a `Glyph`: each pane's part of a square `GLYPH` across,
/// two pixels apart, a stack with the edge of another behind it.
fn glyph(pen: &Pen, how: Arranged) {
    let (size, top, bottom) = (f64::from(GLYPH), 1.0, f64::from(GLYPH) - 1.0);
    // The part of the square between these shares of it, in whole pixels,
    // a pixel in from each neighbor.
    let block = |x: f64, y: f64, right: f64, below: f64| {
        let across = |share: f64| (size * share).round();
        let down = |share: f64| top + ((bottom - top) * share).round();
        let (mut x0, mut x1, mut y0, mut y1) = (across(x), across(right), down(y), down(below));
        x0 += if x > 0.001 { 1.0 } else { 0.0 };
        x1 -= if right < 0.999 { 1.0 } else { 0.0 };
        y0 += if y > 0.001 { 1.0 } else { 0.0 };
        y1 -= if below < 0.999 { 1.0 } else { 0.0 };
        (x0, y0, x1, y1)
    };
    let fill = |(x0, y0, x1, y1): (f64, f64, f64, f64)| pen.fill(Fg(1.0), x0, y0, x1 - x0, y1 - y0, 1.0);
    // A stack: the edge of a pane behind, over the one in front.
    let stack = |(x0, y0, x1, y1): (f64, f64, f64, f64)| {
        pen.fill(Fg(1.0), x0 + 1.0, y0, x1 - x0 - 2.0, 1.0, 0.0);
        fill((x0, y0 + 2.0, x1, y1));
    };
    match how.arrangement {
        // Columns, the last running off the edge.
        Arrangement::Scroll => {
            for (x0, x1) in [(0.0, 5.0), (7.0, 12.0), (14.0, 16.0)] {
                pen.fill(Fg(1.0), x0, top, x1 - x0, bottom - top, if x1 < size { 1.0 } else { 0.0 });
            }
        }
        // Splits of no pattern.
        Arrangement::Manual => {
            fill(block(0.0, 0.0, 0.4, 0.6));
            fill(block(0.0, 0.6, 0.4, 1.0));
            fill(block(0.4, 0.0, 1.0, 1.0));
        }
        _ => {
            let panes = if how.arrangement == Arrangement::Grid { 4 } else { 2 + how.mains.max(1) };
            let Some(plan) = how.plan(panes) else { return };
            let stacked = stacked_in(&plan);
            let mut stack_drawn = false;
            for (place, rect) in plan.rects() {
                let part = block(rect.x, rect.y, rect.x + rect.w, rect.y + rect.h);
                if !stacked.contains(&place) {
                    fill(part);
                } else if !std::mem::replace(&mut stack_drawn, true) {
                    stack(part);
                }
            }
        }
    }
}

/// The edges of a tab that scrolls sideways with columns beyond them,
/// marked or with a little of the next column there.
pub fn edge_marks(pen: &Pen, on: bool) {
    pen.zoomed(|w, h| strip(pen, w, h, on, false));
}

/// How a background image fills a terminal.
pub fn image_fit(pen: &Pen, fit: ImageFit) {
    pen.fill(Fg(0.06), 0.0, 0.0, W, H, 0.0);
    pen.within(0.0, 0.0, W, H, || match fit {
        ImageFit::Fill => image(pen, 0.0, (H - W) / 2.0, W, W),
        ImageFit::Fit => image(pen, (W - H) / 2.0, 0.0, H, H),
        ImageFit::Stretch => image(pen, 0.0, 0.0, W, H),
        ImageFit::Tile => {
            for column in 0..5 {
                for row in 0..3 {
                    image(pen, 20.0 * f64::from(column), 20.0 * f64::from(row), 20.0, 20.0);
                }
            }
        }
        ImageFit::Center => image(pen, (W - 26.0) / 2.0, (H - 26.0) / 2.0, 26.0, 26.0),
        ImageFit::Span => {
            // Behind the window, each pane over its part of it, and the
            // gap between them.
            image(pen, 0.0, (H - W) / 2.0, W, W);
            for x in [2.0, W / 2.0 + 2.0] {
                pen.fill(Fg(0.08), x, 2.0, W / 2.0 - 4.0, H - 4.0, 2.0);
            }
        }
    });
    // The terminal's text, over it.
    for (i, length) in [24.0, 34.0, 16.0].into_iter().enumerate() {
        pen.text(Fg(0.6), 4.0, 5.0 + 4.0 * i as f64, length);
    }
}

/// Where a browser pane lists its pages, if it does.
pub fn browser_tabs(pen: &Pen, tabs: BrowserTabs) {
    pen.zoomed(|w, h| {
        let mut y = 0.75;
        if tabs == BrowserTabs::Off {
            // Each page in a tab of the workspace's, the new one last.
            pen.fill(Fg(0.05), 0.0, 0.0, w, 5.5, 0.0);
            for i in 0..3 {
                chip(pen, 1.0 + 12.5 * f64::from(i), 2.75, 11.5, 3.6, i == 2, i == 2);
            }
            y = 6.25;
        }
        let rect = Rect { x: 0.75, y, w: w - 1.5, h: h - y - 0.75 };
        let Rect { x, w, h, .. } = rect;
        let head = 4.5;
        pen.fill(Fg(0.03), x, y, w, h, 0.8);
        pen.fill(Fg(0.09), x, y, w, head, 0.8);
        if tabs == BrowserTabs::Stack {
            // Each page a pane of the stack.
            for i in 0..2 {
                chip(pen, x + 1.0 + 12.5 * f64::from(i), y + head / 2.0, 11.5, 3.2, i == 1, true);
            }
        } else {
            pen.text(Fg(0.35), x + 1.2, y + head / 2.0, 9.0);
        }
        let mut top = y + head;
        let (mut left, mut across) = (x, w);
        match tabs {
            BrowserTabs::Top => {
                pen.fill(Accent(0.2), x, top, w, 4.6, 0.0);
                for i in 0..3 {
                    chip(pen, x + 1.0 + 12.5 * f64::from(i), top + 2.3, 11.5, 3.2, i == 0, true);
                }
                top += 4.6;
            }
            BrowserTabs::Left | BrowserTabs::Right => {
                across -= 14.0;
                let list = if tabs == BrowserTabs::Left { x } else { x + across };
                side_tabs(pen, list, top, 14.0, y + h - top, 3);
                if tabs == BrowserTabs::Left {
                    left += 14.0;
                }
            }
            _ => {}
        }
        page(pen, Rect { x: left, y: top, w: across, h: y + h - top }, tabs == BrowserTabs::Hidden);
        pen.border(Fg(0.25), rect, 0.8, 0.6);
    });
}

/// The parts of the window a picture can be about.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    WorkspaceList,
    Tabs,
}

/// The window as `layout` lays it out, with `about` in the accent color.
fn window(pen: &Pen, layout: &Layout, about: Option<Part>) {
    let list = match layout.sidebar_shown() {
        Sidebar::Full => SIDEBAR,
        Sidebar::Compact => COMPACT,
        Sidebar::Hidden => 0.0,
    };
    let left = layout.sidebar_side == Side::Left;
    if list > 0.0 {
        workspace_rows(pen, layout, if left { 0.0 } else { W - list }, list, about);
    }
    let (mut x, mut w) = (if left { list } else { 0.0 }, W - list);
    let mut y = 0.0;
    if layout.has_header_bar() {
        pen.fill(Fg(0.09), x, 0.0, w, HEADER_BAR, 0.0);
        pen.text(Fg(0.3), x + w / 2.0 - 5.0, HEADER_BAR / 2.0, 10.0);
        for i in 1..=3 {
            pen.dot(Fg(0.3), x + w - 3.5 * f64::from(i), HEADER_BAR / 2.0, 0.8);
        }
        y = HEADER_BAR;
    }
    let tabs = about == Some(Part::Tabs);
    if layout.tabs_in_sidebar == SidebarTabs::Apart {
        match layout.workspace_tabs {
            TabPlacement::Top => {
                pen.fill(if tabs { Accent(0.2) } else { Fg(0.04) }, x, y, w, TAB_BAR, 0.0);
                let each = (w - 2.0) / 3.0;
                for i in 0..3 {
                    chip(pen, x + 1.4 + each * f64::from(i), y + TAB_BAR / 2.0, each - 0.8, 4.0, i == 0, tabs);
                }
                y += TAB_BAR;
            }
            placed => {
                w -= TAB_TREE;
                let tree = if placed == TabPlacement::Left { x } else { x + w };
                if tabs {
                    side_tabs(pen, tree, y, TAB_TREE, H - y, 4);
                } else {
                    pen.fill(Fg(0.04), tree, y, TAB_TREE, H - y, 0.0);
                    for i in 0..4 {
                        chip(pen, tree + 1.5, y + 3.5 + 4.2 * f64::from(i), TAB_TREE - 3.0, 3.2, i == 0, false);
                    }
                }
                if placed == TabPlacement::Left {
                    x += TAB_TREE;
                }
            }
        }
    }
    let panes = tiled(Rect { x: x + 1.0, y: y + 1.0, w: w - 2.0, h: H - y - 2.0 });
    for (i, rect) in panes.into_iter().enumerate() {
        let focused = i == 2;
        let header = match layout.pane_headers {
            PaneHeaders::Always => Header::Plain,
            PaneHeaders::Focused if focused => Header::Plain,
            PaneHeaders::Focused if layout.pane_headers_keep_room => Header::Blank,
            _ => Header::None,
        };
        pane(pen, rect, header, Fg(if focused { 0.35 } else { 0.14 }));
    }
}

/// The workspace list, `width` wide at `x`, with the workspaces' tabs as
/// `layout` lists them there.
fn workspace_rows(pen: &Pen, layout: &Layout, x: f64, width: f64, about: Option<Part>) {
    let own = about == Some(Part::WorkspaceList);
    let tabs = about == Some(Part::Tabs);
    pen.fill(if own { Accent(0.26) } else { Fg(0.07) }, x, 0.0, width, H, 0.0);
    let edge = if layout.sidebar_side == Side::Left { x + width - 0.5 } else { x };
    pen.fill(Fg(0.12), edge, 0.0, 0.5, H, 0.0);
    let ink = if own { Accent(0.7) } else { Fg(0.28) };
    if width < SIDEBAR {
        // Compact: an icon for each.
        for i in 0..4 {
            pen.fill(ink, x + width / 2.0 - 1.5, 8.0 + 6.0 * f64::from(i), 3.0, 3.0, 0.8);
        }
        return;
    }
    let row = |y: f64, length: f64, selected: bool| {
        if selected {
            pen.fill(if own { Accent(0.2) } else { Fg(0.08) }, x + 1.0, y - 2.2, width - 2.0, 4.4, 1.0);
        }
        pen.fill(ink, x + 2.5, y - 1.2, 2.4, 2.4, 0.6);
        pen.text(ink, x + 6.5, y, length);
    };
    let heading = |y: f64, length: f64| pen.text(if own { Accent(0.45) } else { Fg(0.18) }, x + 2.5, y, length);
    let tab = |y: f64, indent: f64, selected: bool| {
        chip(pen, x + indent, y, width - indent - 1.5, 3.0, selected, tabs);
    };
    pen.text(ink, x + width / 2.0 - 4.0, HEADER_BAR / 2.0, 8.0);
    row(10.0, 8.0, false);
    heading(15.0, 10.0);
    match layout.tabs_in_sidebar {
        SidebarTabs::Apart => {
            row(19.5, 7.0, false);
            row(25.0, 9.0, true);
        }
        SidebarTabs::Grouped => {
            row(19.5, 7.0, false);
            tab(23.5, 5.0, false);
            row(28.0, 9.0, true);
            for (i, y) in [32.0, 35.8, 39.6].into_iter().enumerate() {
                tab(y, 5.0, i == 0);
            }
        }
        SidebarTabs::Mixed => {
            row(19.5, 7.0, false);
            row(25.0, 9.0, true);
            heading(30.5, 5.0);
            for (i, y) in [34.0, 37.8, 41.6, 45.4].into_iter().enumerate() {
                tab(y, 1.5, i == 1);
                // Its workspace's badge.
                pen.fill(Fg(0.75), x + 2.1, y - 0.8, 1.6, 1.6, 0.3);
            }
        }
    }
    if layout.sidebar_meter {
        heading(52.0, 5.0);
        for i in 0..3 {
            pen.fill(Fg(0.22), x + 1.5 + 7.2 * f64::from(i), 55.0, 6.4, 2.2, 0.8);
        }
    }
}

/// A tab, its middle at `y`: in the accent color when the picture's about
/// tabs, stronger when it's the selected one.
fn chip(pen: &Pen, x: f64, y: f64, w: f64, h: f64, selected: bool, about: bool) {
    let back = match (about, selected) {
        (true, true) => Accent(0.8),
        (true, false) => Accent(0.35),
        (false, true) => Fg(0.16),
        (false, false) => Fg(0.08),
    };
    pen.fill(back, x, y - h / 2.0, w, h, 0.8);
    pen.text(Fg(if selected { 0.5 } else { 0.3 }), x + 1.2, y, (w * 0.6).min(w - 2.4));
}

/// Tabs listed down a side, `count` of them, the first selected.
fn side_tabs(pen: &Pen, x: f64, y: f64, w: f64, h: f64, count: u8) {
    pen.fill(Accent(0.2), x, y, w, h, 0.0);
    for i in 0..count {
        chip(pen, x + 1.0, y + 3.0 + 4.2 * f64::from(i), w - 2.0, 3.2, i == 0, true);
    }
}

/// How a pane's header shows in a picture.
#[derive(Clone, Copy, PartialEq)]
enum Header {
    None,
    Plain,
    /// In the accent color: what the picture is about.
    About,
    /// Only while the pointer is at the pane's top edge.
    Edge,
    /// Its room kept, with nothing in it.
    Blank,
}

/// A pane with lines of text in it, its header as `header` says, and its
/// border in `border`.
fn pane(pen: &Pen, rect: Rect, header: Header, border: Ink) {
    let Rect { x, y, w, h } = rect;
    pen.fill(Fg(0.03), x, y, w, h, 0.8);
    let top = match header {
        Header::Plain | Header::About | Header::Blank => {
            pen.fill(if header == Header::About { Accent(0.6) } else { Fg(0.09) }, x, y, w, PANE_HEADER, 0.8);
            if header != Header::Blank {
                pen.text(Fg(0.35), x + 1.2, y + PANE_HEADER / 2.0, (w * 0.3).min(10.0));
            }
            y + PANE_HEADER
        }
        Header::None | Header::Edge => y,
    };
    lines(pen, x + 1.5, top + 2.2, w - 3.0, y + h - 1.0);
    if header == Header::Edge {
        pen.dashed(Accent(0.9), Rect { x: x + 0.6, y: y + 0.6, w: w - 1.2, h: PANE_HEADER });
    }
    pen.border(border, rect, 0.8, 0.6);
    if header == Header::Edge {
        pen.pointer(x + w * 0.55, y + 0.5);
    }
}

/// Lines of text down from `y`, as many as fit above `bottom`.
fn lines(pen: &Pen, x: f64, y: f64, w: f64, bottom: f64) {
    let mut at = y;
    for share in [0.55, 0.8, 0.4, 0.7, 0.3, 0.6] {
        if at + 0.7 > bottom {
            break;
        }
        pen.text(Fg(0.2), x, at, w * share);
        at += LINE;
    }
}

/// Three panes filling `rect`: one on the left and two on the right, the
/// last having the focus.
fn tiled(Rect { x, y, w, h }: Rect) -> [Rect; 3] {
    let (half, rows) = ((w - 1.0) / 2.0, (h - 1.0) / 2.0);
    [
        Rect { x, y, w: half, h },
        Rect { x: x + half + 1.0, y, w: half, h: rows },
        Rect { x: x + half + 1.0, y: y + rows + 1.0, w: half, h: rows },
    ]
}

/// A screen at `x` with a window on it, filling it when `full`, its header
/// bar `shown` or only while the pointer is at the top edge.
fn screen(pen: &Pen, x: f64, full: bool, shown: bool) {
    let Rect { y, w, h, .. } = Rect { x, y: 14.0, w: 41.0, h: 25.6 };
    // Its stand.
    pen.fill(Fg(0.2), x + w / 2.0 - 2.0, y + h, 4.0, 3.5, 0.0);
    pen.fill(Fg(0.2), x + w / 2.0 - 7.0, y + h + 3.5, 14.0, 1.6, 0.8);
    pen.fill(Fg(0.14), x, y, w, h, 1.5);
    let window = if full {
        Rect { x: x + 0.8, y: y + 0.8, w: w - 1.6, h: h - 1.6 }
    } else {
        Rect { x: x + 5.0, y: y + 4.0, w: w - 10.0, h: h - 7.5 }
    };
    let Rect { x: wx, y: wy, w: ww, h: wh } = window;
    pen.erase(wx, wy, ww, wh, 1.0);
    pen.fill(Fg(0.03), wx, wy, ww, wh, 0.8);
    let bar = 4.5;
    let top = if shown {
        pen.fill(Accent(0.75), wx, wy, ww, bar, 0.8);
        wy + bar
    } else {
        wy
    };
    lines(pen, wx + 1.5, top + 2.2, ww - 3.0, wy + wh - 1.0);
    if !full {
        pen.border(Fg(0.3), window, 0.8, 0.5);
    }
    if !shown {
        pen.dashed(Accent(0.9), Rect { x: wx + 0.4, y: wy + 0.4, w: ww - 0.8, h: bar });
        pen.pointer(wx + ww * 0.6, wy + 0.4);
    }
    pen.border(Fg(0.35), Rect { x, y, w, h }, 1.5, 0.8);
}

/// Columns of a tab that scrolls sideways, two in sight and one beyond each
/// edge, with a mark in the gutter at each edge or a little of the next
/// column, dimmed. `columns` puts the columns in the accent color, else
/// the marks are.
fn strip(pen: &Pen, w: f64, h: f64, marks: bool, columns: bool) {
    let gutter = if marks { 2.5 } else { 5.0 };
    let gap = 1.5;
    let width = (w - 2.0 * gutter - gap) / 2.0;
    // Room under them for the scrollbar.
    let tall = h - 3.5;
    let column = |i: i32| {
        let focused = i == 1;
        let border = match (columns, focused) {
            (true, true) => Accent(0.9),
            (true, false) => Accent(0.5),
            (false, true) => Fg(0.35),
            (false, false) => Fg(0.16),
        };
        let x = gutter + f64::from(i) * (width + gap);
        pane(pen, Rect { x, y: 0.75, w: width, h: tall }, Header::Plain, border);
    };
    column(0);
    column(1);
    for (i, edge) in [(-1, 0.0), (2, w - gutter)] {
        if marks {
            let ink = if columns { Fg(0.3) } else { Accent(0.9) };
            pen.fill(ink, edge + gutter / 2.0 - 0.45, 0.75 + tall * 3.0 / 8.0, 0.9, tall / 4.0, 0.45);
        } else {
            pen.within(edge, 0.0, gutter, h, || column(i));
            pen.erase(edge, 0.0, gutter, h, 0.65);
        }
    }
    // The scrollbar: a column along, of four.
    let track = w - 2.0;
    pen.fill(if columns { Accent(0.6) } else { Fg(0.3) }, 1.0 + track / 4.0, h - 1.6, track / 2.0, 0.9, 0.45);
}

/// A picture of hills under the sun, as a background image, filling the
/// rectangle.
fn image(pen: &Pen, x: f64, y: f64, w: f64, h: f64) {
    let cr = pen.cr;
    let _ = cr.save();
    cr.translate(x, y);
    cr.scale(w / 30.0, h / 30.0);
    pen.fill(Accent(0.22), 0.0, 0.0, 30.0, 30.0, 0.0);
    pen.dot(Accent(0.85), 21.0, 9.0, 4.0);
    cr.move_to(-0.5, 30.0);
    for (px, py) in [(9.0, 15.0), (16.0, 23.0), (22.0, 17.0), (30.5, 30.0)] {
        cr.line_to(px, py);
    }
    cr.close_path();
    pen.ink(Accent(0.6));
    let _ = cr.fill();
    let _ = cr.restore();
}

/// A web page under its address bar. `behind` draws pages behind it, as a
/// pane has while it doesn't list its tabs.
fn page(pen: &Pen, Rect { x, y, w, h }: Rect, behind: bool) {
    pen.fill(Fg(0.1), x + 1.5, y + 1.2, w - 3.0, 3.0, 1.5);
    pen.text(Fg(0.3), x + 3.0, y + 2.7, (w * 0.35).min(14.0));
    let (mut px, mut py, mut pw, mut ph) = (x + 1.5, y + 5.5, w - 3.0, h - 6.5);
    if behind {
        pw -= 2.4;
        ph -= 2.4;
        for offset in [2.4, 1.2] {
            pen.fill(Accent(0.25), px + offset, py + offset, pw, ph, 0.6);
            pen.border(Accent(0.7), Rect { x: px + offset, y: py + offset, w: pw, h: ph }, 0.6, 0.4);
        }
        pen.erase(px, py, pw, ph, 1.0);
        pen.fill(Fg(0.03), px, py, pw, ph, 0.6);
        pen.border(Fg(0.3), Rect { x: px, y: py, w: pw, h: ph }, 0.6, 0.4);
        (px, py, pw, ph) = (px + 1.0, py + 0.5, pw - 2.0, ph - 1.0);
    }
    pen.text(Fg(0.4), px, py + 1.5, pw * 0.45);
    lines(pen, px, py + 4.5, pw, (py + ph).min(py + 10.0));
    if py + 12.0 + 4.0 <= py + ph {
        pen.fill(Fg(0.1), px, py + 12.0, pw * 0.5, (ph - 13.0).min(8.0), 0.6);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pixels `draw` draws.
    fn drawn(draw: impl FnOnce(&Pen)) -> Vec<u8> {
        let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, WIDTH, HEIGHT).unwrap();
        {
            let cr = cairo::Context::new(&surface).unwrap();
            cr.scale(f64::from(WIDTH) / W, f64::from(HEIGHT) / H);
            let (fg, accent) = (gdk::RGBA::new(0.1, 0.1, 0.1, 1.0), gdk::RGBA::new(0.2, 0.4, 0.9, 1.0));
            draw(&Pen { cr: &cr, fg, accent });
        }
        surface.flush();
        surface.data().unwrap().to_vec()
    }

    /// Asserts each of `pictures` shows something, and none looks like
    /// another.
    fn distinct(names: &[&str], pictures: &[Vec<u8>]) {
        for (i, a) in pictures.iter().enumerate() {
            assert!(a.iter().any(|&b| b != 0), "{} draws nothing", names[i]);
            for (j, b) in pictures.iter().enumerate().skip(i + 1) {
                assert!(a != b, "{} and {} look the same", names[i], names[j]);
            }
        }
    }

    fn choices<T: Choice>(draw: impl Fn(&Pen, T)) {
        let names: Vec<&str> = T::ALL.iter().map(|c| c.name()).collect();
        let pictures: Vec<Vec<u8>> = T::ALL.iter().map(|&c| drawn(|pen| draw(pen, c))).collect();
        distinct(&names, &pictures);
    }

    fn switch(draw: impl Fn(&Pen, bool)) {
        distinct(&["off", "on"], &[drawn(|pen| draw(pen, false)), drawn(|pen| draw(pen, true))]);
    }

    #[test]
    fn every_choice_has_a_picture_of_its_own() {
        for sidebar in [Sidebar::Full, Sidebar::Compact, Sidebar::Hidden] {
            for listed in SidebarTabs::ALL {
                let layout = Layout { sidebar, tabs_in_sidebar: *listed, ..Layout::default() };
                choices(|pen, side| workspace_list(pen, &layout, side));
                choices(|pen, placed| workspace_tabs(pen, &layout, placed));
                choices(|pen, listed| sidebar_tabs(pen, &layout, listed));
            }
        }
        choices(header_bar);
        choices(pane_headers);
        choices(stack_tabs);
        for side in MainSide::ALL {
            let layout = Layout { main_side: *side, ..Layout::default() };
            choices(|pen, how| arrangement(pen, &layout, how));
        }
        choices(|pen, side| main_side(pen, &Layout::default(), side));
        choices(image_fit);
        choices(browser_tabs);
    }

    #[test]
    fn switches_look_different_on_and_off() {
        switch(edge_marks);
        switch(header_room);
    }
}
