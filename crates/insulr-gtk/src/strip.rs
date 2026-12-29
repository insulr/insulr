//! A tab whose panes scroll sideways, as windows do in niri: columns side
//! by side on a strip as long as they need, each a share of the tab's width
//! and holding panes stacked in it, the strip scrolling to show the column
//! with the focus. Splitting right or left adds a column; splitting up or
//! down splits within one (see `panes`).

use std::cell::{Cell, OnceCell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use crate::data::Key;
use crate::room;

/// A column's share of the tab's width, on the column.
const WIDTH: Key<f64> = Key::new("insulr-column-width");
/// The share a new column takes, the first one included, which fills the
/// tab while it's alone, unless its window says otherwise (see
/// `set_widths`).
const NEW_WIDTH: f64 = 0.5;
/// The shares a column's width steps through, unless its window says
/// otherwise.
const WIDTHS: [f64; 4] = [1.0 / 3.0, 0.5, 2.0 / 3.0, 1.0];
/// The most columns a window can have fit across a tab.
pub const MOST_COLUMNS: u32 = 6;
/// The space between columns, unless its window says otherwise (see
/// `set_gap`).
const GAP: i32 = 2;
/// While the columns are longer than the tab, a gutter runs down each edge
/// that has more columns beyond it, outside the columns, and the next
/// column shows there, dimmed, as much of it as fits. An edge with nothing
/// beyond it has only the gap around the tab's panes: the other edge's
/// gutter is wider by what that one lacks then (see `lead`).
const PEEK: i32 = 28;
const PEEK_OPACITY: f64 = 0.35;
/// The gutters with marks in them instead (see `set_marks`): narrower, with
/// a short bar in each, and on it the marks of the states of the columns
/// beyond it (see `cue`). As wide whether marks show or not, so that one
/// coming doesn't resize the tab.
const GUTTER: i32 = 12;
/// How tall the marks drawn in a gutter are, and the gap between them.
const GUTTER_MARK: f32 = 12.0;
const GUTTER_GAP: f32 = 4.0;
/// How far either side of the gap after a column a press starts dragging
/// its width, beyond the gap itself.
const GRAB: i32 = 4;
/// On a window: its strips mark their edges rather than show the next
/// columns there.
const MARKS: Key<bool> = Key::new("insulr-strip-marks");
/// On a window: whether a click of a mouse's wheel scrolls its strips a
/// column along, rather than `WHEEL_STEP` (see `set_wheel_by_column`).
const BY_COLUMN: Key<bool> = Key::new("insulr-strip-wheel-by-column");
/// On a window: whether scrolling sideways moves along its strips without
/// Alt held (see `set_sideways`).
const SIDEWAYS: Key<bool> = Key::new("insulr-strip-sideways");
/// How far a click of a mouse's wheel scrolls a strip when it doesn't go a
/// column along.
const WHEEL_STEP: f64 = 80.0;
/// On a window: the share a new column takes in its strips, and those a
/// column steps through (see `set_widths`).
const CHOSEN: Key<(f64, Vec<f64>)> = Key::new("insulr-strip-widths");
/// On a tab's root: how many columns fit across the tab, where it has a
/// number of its own rather than its window's (see `set_across`).
const ACROSS: Key<u32> = Key::new("insulr-strip-across");
/// On a window: the space between its strips' columns, and between them
/// and the strips' sides.
const GAPS: Key<i32> = Key::new("insulr-strip-gap");
const EDGES: Key<i32> = Key::new("insulr-strip-edge");
/// On a window: that it follows the pointer for its strips' scrollbars
/// (see `follow_bottom`).
const FOLLOWED: Key<bool> = Key::new("insulr-strip-followed");
/// How long a strip's scrollbar stays once the pointer has left it.
const LEFT_FOR: std::time::Duration = std::time::Duration::from_millis(600);
/// On the scrollbar while it shows.
const SHOWN: &str = "shown";
/// On the scrollbar while it shows, wide enough to drag, as libadwaita
/// styles a scrolled window's while the pointer is on it.
const HOVERING: &str = "hovering";
/// A click of a mouse's wheel scrolls to the next column's start that is
/// at least this far, rather than one barely along from where it is.
const NEAR_START: f64 = 24.0;
/// How long scrolling to a column takes.
const SCROLL_MS: u32 = 220;
/// On what shows over the columns and isn't one: a new column's preview.
const OVER: &str = "over-columns";
/// On what holds a strip: the strip keeps the gap at its sides itself (see
/// `set_gap`), where its edge marks go.
pub const HOLDS: &str = "holds-strip";

thread_local! {
    /// Every strip made, to lay out again when their windows switch marks.
    static STRIPS: RefCell<Vec<glib::WeakRef<Strip>>> = RefCell::default();
}

/// Gives the strips in `window` the width a new column has, so that
/// `columns` of them fit across the tab, and those Alt+Shift+W steps
/// through, in percent of the tab.
pub fn set_widths(window: &impl IsA<gtk::Window>, columns: u32, steps: &[u32]) {
    let share = |percent: u32| f64::from(percent.clamp(10, 100)) / 100.0;
    let new = 1.0 / f64::from(columns.clamp(1, MOST_COLUMNS));
    let mut steps: Vec<f64> = steps.iter().map(|p| share(*p)).collect();
    steps.sort_by(f64::total_cmp);
    steps.dedup();
    if steps.is_empty() {
        steps = WIDTHS.to_vec();
    }
    CHOSEN.set(window.upcast_ref::<gtk::Window>(), (new, steps));
}

/// The widths of `widget`'s window (see `set_widths`), till it's in one
/// the defaults.
fn chosen<T>(widget: &impl IsA<gtk::Widget>, f: impl FnOnce(Option<&(f64, Vec<f64>)>) -> T) -> T {
    let chosen = widget.as_ref().root().and_then(|root| CHOSEN.shared(&root));
    f(chosen.as_deref())
}

/// The share a new column takes in `widget`'s tab, else its window.
pub fn new_width(widget: &impl IsA<gtk::Widget>) -> f64 {
    let root = std::iter::successors(Some(widget.as_ref().clone()), |w| w.parent())
        .find(|w| w.has_css_class(crate::panes::ROOT_CLASS));
    if let Some(columns) = root.as_ref().and_then(across) {
        return 1.0 / f64::from(columns);
    }
    chosen(widget, |c| c.map_or(NEW_WIDTH, |(new, _)| *new))
}

/// Has `columns` fit across the tab whose root is `root` while it scrolls
/// sideways, rather than as many as its window has, or with `None`, as
/// many as its window has again.
pub fn set_across(root: &gtk::Widget, columns: Option<u32>) {
    match columns {
        Some(columns) => ACROSS.set(root, columns.clamp(1, MOST_COLUMNS)),
        None => ACROSS.remove(root),
    }
}

/// How many columns fit across the tab whose root is `root`, where it has
/// a number of its own (see `set_across`).
pub fn across(root: &gtk::Widget) -> Option<u32> {
    ACROSS.get(root)
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Strip {
        /// How far along the strip the tab shows, in pixels.
        pub offset: Cell<f64>,
        /// Where each column was put last, along the strip. A column that
        /// closes in a tab that isn't shown, which isn't laid out again
        /// until it is, isn't kept by this: its programs end with it.
        pub placed: RefCell<Vec<(glib::WeakRef<gtk::Widget>, i32, i32)>>,
        /// How long the strip was then, a gutter's width (or none), how
        /// wide the one at the start was, and whether they had marks.
        pub length: Cell<i32>,
        pub gutter: Cell<i32>,
        pub lead: Cell<i32>,
        pub marks: Cell<bool>,
        /// The width the columns' shares are of, the gutters left out.
        pub span: Cell<i32>,
        pub animation: RefCell<Option<adw::TimedAnimation>>,
        /// It went along at once, for the tab's root to glide its panes to
        /// where they are (see `scroll_to`).
        pub jumped: Cell<bool>,
        /// The gap being dragged (see `move_gap`).
        pub resizing: RefCell<Option<super::Resizing>>,
        /// When a gap was pressed last, and the column it's after, to tell
        /// a double-click.
        pub last_press: RefCell<Option<(u32, glib::WeakRef<gtk::Widget>)>>,
        /// Along the bottom, over the columns (see `show_scrollbar`).
        pub scrollbar: OnceCell<gtk::Scrollbar>,
        /// Whether the pointer is at the window's bottom edge under the
        /// strip or on the scrollbar, or dragging the scrollbar from there.
        pub near_bottom: Cell<bool>,
        /// Hiding the scrollbar, once it has been left for long enough.
        pub hide: RefCell<Option<glib::SourceId>>,
        /// How far a high-resolution wheel has turned towards its next
        /// click, in clicks.
        pub wheel: Cell<f64>,
        /// How far along it was before a maximized pane hid the other
        /// columns, which leaves it nowhere to scroll, for when they're
        /// back.
        pub kept: Cell<Option<f64>>,
        /// The pane the focus went into last (see `focus_entered`).
        pub focused: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
        /// A column to bring into sight once it's laid out (see `reveal`).
        pub revealing: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
        /// Where a new column would go, marked (see `show_preview`).
        pub preview: RefCell<Option<super::Preview>>,
        /// What holds it, marked as holding it.
        pub holder: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
        /// Where the pointer is on it, while it is, as scrolling doesn't
        /// say.
        pub pointer: Cell<Option<(f64, f64)>>,
    }

    impl Strip {
        /// The columns as they're laid out, without the scrollbar.
        fn snapshot_columns(&self, snapshot: &gtk::Snapshot) {
            let strip = self.obj();
            for column in super::children(strip.upcast_ref()) {
                strip.snapshot_child(&column, snapshot);
            }
        }

        /// The columns, kept out of the gutters, and in the gutter at each
        /// edge that has one, the next column dimmed or a mark.
        fn snapshot_gutters(&self, snapshot: &gtk::Snapshot) {
            let strip = self.obj();
            if self.gutter.get() == 0 {
                self.snapshot_columns(snapshot);
                return;
            }
            for (area, strength) in strip.shown() {
                snapshot.push_clip(&area);
                snapshot.push_opacity(f64::from(strength));
                self.snapshot_columns(snapshot);
                snapshot.pop();
                snapshot.pop();
            }
            let color = strip.color();
            let mark = gdk::RGBA::new(color.red(), color.green(), color.blue(), 0.3);
            let (width, height) = (strip.width() as f32, strip.height() as f32);
            let (before, after) = strip.columns_beyond();
            for (x, across) in strip.gutters() {
                let beyond = if x < width / 2.0 { &before } else { &after };
                let leaves: Vec<gtk::Widget> = beyond.iter().flat_map(crate::panes::every).collect();
                let summary = crate::cue::Summary::of(&leaves, true);
                let block = super::marks_height(&summary);
                let (w, h) = (2.0, (height / 4.0).clamp(24.0, 96.0).max(block + 2.0 * GUTTER_GAP + 12.0));
                let top = (height - h) / 2.0;
                // How many panes are out of sight that way, small and dim,
                // above where the bar is.
                crate::cue::draw_text(
                    snapshot,
                    strip.upcast_ref::<gtk::Widget>(),
                    &leaves.len().to_string(),
                    (x + across / 2.0, top - GUTTER_GAP - GUTTER_MARK / 2.0),
                    GUTTER_MARK * 1.1,
                    0.55,
                );
                // The bar runs on above and below the marks.
                if self.marks.get() {
                    let gap = if block > 0.0 { block + 2.0 * GUTTER_GAP } else { 0.0 };
                    let part = (h - gap) / 2.0;
                    for y in [top, top + part + gap] {
                        let rect = graphene::Rect::new(x + (across - w) / 2.0, y, w, part);
                        snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(rect, w / 2.0));
                        snapshot.append_color(&mark, &rect);
                        snapshot.pop();
                    }
                }
                super::draw_marks(snapshot, strip.upcast_ref(), &summary, x + across / 2.0, (height - block) / 2.0);
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Strip {
        const NAME: &'static str = "InsulrStrip";
        type Type = super::Strip;
        type ParentType = gtk::Widget;

        fn class_init(class: &mut Self::Class) {
            class.set_css_name("strip");
        }
    }

    impl ObjectImpl for Strip {
        fn dispose(&self) {
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Strip {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let (mut min, mut natural) = (0, 0);
            for child in super::children(self.obj().upcast_ref()).iter().filter(|c| c.is_visible()) {
                let (child_min, child_natural, _, _) = child.measure(orientation, -1);
                min = min.max(child_min);
                natural = natural.max(child_natural);
            }
            // Its width is the tab's, whatever the columns'. A column with
            // more panes than fit is drawn smaller.
            match orientation {
                gtk::Orientation::Horizontal => natural = min,
                _ => min = min.min(room::PANES),
            }
            (min, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            let shown: Vec<gtk::Widget> =
                super::children(self.obj().upcast_ref()).into_iter().filter(|c| c.is_visible()).collect();
            let columns: Vec<(f64, i32)> = shown
                .iter()
                .map(|child| {
                    let (min, ..) = child.measure(gtk::Orientation::Horizontal, -1);
                    (super::width(child), min)
                })
                .collect();
            let marks = self.obj().marks();
            let edge = self.obj().edge();
            let (spots, length, gutter) =
                super::arrange(&columns, width, self.obj().gutter_width(), self.obj().gap(), edge);
            let placed: Vec<(gtk::Widget, i32, i32)> =
                shown.into_iter().zip(spots).map(|(child, (x, w))| (child, x, w)).collect();
            self.span.set(width - 2 * gutter);
            let furthest = (length - (width - 2 * gutter)).max(0) as f64;
            let mut offset = self.offset.get().clamp(0.0, furthest);
            // A column asked to come into sight before it had a place:
            // there with this, when the tab's root glides its panes to
            // where they are (see `scroll_to`).
            let waiting = self.revealing.borrow().as_ref().and_then(|column| column.upgrade());
            let asked = waiting.and_then(|column| placed.iter().find(|(c, ..)| *c == column).map(|(_, x, w)| (*x, *w)));
            if let Some((x, w)) = asked
                && crate::glide::glides(&*self.obj())
            {
                self.revealing.take();
                let span = f64::from(width - 2 * gutter);
                let target = super::revealing(offset, f64::from(x), f64::from(w), span).clamp(0.0, furthest);
                if target != offset {
                    self.obj().stop_animation();
                    offset = target;
                    self.jumped.set(true);
                }
            }
            self.offset.set(offset);
            let lead = super::lead(offset, furthest, f64::from(gutter), f64::from(edge)).round() as i32;
            for (child, x, w) in &placed {
                let at = lead + *x - offset.round() as i32;
                room::give(child, &gtk::Allocation::new(at, 0, *w, height));
            }
            self.placed.replace(placed.into_iter().map(|(child, x, w)| (child.downgrade(), x, w)).collect());
            self.length.set(length);
            self.gutter.set(gutter);
            self.lead.set(lead);
            self.marks.set(marks);
            // A column asked to come into sight before it had a place.
            let waiting = self.revealing.borrow().as_ref().and_then(|column| column.upgrade());
            if let Some(column) = waiting.filter(|column| self.placed.borrow().iter().any(|(c, ..)| c == column)) {
                self.revealing.take();
                let (strip, column) = (self.obj().downgrade(), column.downgrade());
                glib::idle_add_local_once(move || {
                    if let (Some(strip), Some(column)) = (strip.upgrade(), column.upgrade()) {
                        strip.reveal(&column);
                    }
                });
            }
            // Along the bottom, across the whole tab, while there's
            // somewhere to scroll.
            if let Some(bar) = self.scrollbar.get() {
                let span = f64::from(width - 2 * gutter);
                let upper = f64::from(length).max(span);
                bar.adjustment().configure(offset, 0.0, upper, span / 10.0, span * 0.9, span);
                bar.set_child_visible(furthest > 0.0);
                let (bar_height, ..) = bar.measure(gtk::Orientation::Vertical, width);
                let (bar_width, ..) = bar.measure(gtk::Orientation::Horizontal, bar_height);
                bar.size_allocate(&gtk::Allocation::new(0, height - bar_height, width.max(bar_width), bar_height), -1);
            }
            // Where a new column would go, with its card over the middle of
            // that, inside the tab.
            let place = self.obj().preview_place(width);
            if let Some(preview) = self.preview.borrow().as_ref() {
                preview.area.set_child_visible(place.is_some());
                preview.card.set_child_visible(place.is_some());
                if let Some((x, w)) = place {
                    preview.area.size_allocate(&gtk::Allocation::new(x, 0, w, height), -1);
                    let card = &preview.card;
                    let (min_width, natural_width, ..) = card.measure(gtk::Orientation::Horizontal, -1);
                    let card_width = natural_width.min(width).max(min_width);
                    let (min_height, natural_height, ..) = card.measure(gtk::Orientation::Vertical, card_width);
                    let card_height = natural_height.min(height).max(min_height);
                    let left = (x + w / 2 - card_width / 2).min(width - card_width).max(0);
                    let top = ((height - card_height) / 2).max(0);
                    card.size_allocate(&gtk::Allocation::new(left, top, card_width, card_height), -1);
                }
            }
            // What's in the gutters follows.
            self.obj().queue_draw();
        }

        /// The columns and their gutters, and over them a new column's
        /// preview and the scrollbar.
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.snapshot_gutters(snapshot);
            if let Some(preview) = self.preview.borrow().as_ref() {
                self.obj().snapshot_child(&preview.area, snapshot);
                self.obj().snapshot_child(&preview.card, snapshot);
            }
            if let Some(bar) = self.scrollbar.get() {
                self.obj().snapshot_child(bar, snapshot);
            }
        }
    }
}

/// A drag of the gap after a column, as it started: the column, the one
/// after the gap if there is one, their widths, and the span then.
#[derive(Clone)]
pub struct Resizing {
    column: glib::WeakRef<gtk::Widget>,
    width: i32,
    next: Option<(glib::WeakRef<gtk::Widget>, i32)>,
    span: i32,
}

/// A new column's place, marked before it's made: for the split or move
/// of `leaf`, beside `column`, after it or before it.
pub struct Preview {
    leaf: glib::WeakRef<gtk::Widget>,
    column: glib::WeakRef<gtk::Widget>,
    after: bool,
    area: gtk::Widget,
    card: gtk::Widget,
}

glib::wrapper! {
    pub struct Strip(ObjectSubclass<imp::Strip>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Strip {
    pub fn new() -> Strip {
        let strip: Strip = glib::Object::builder().property("hexpand", true).property("vexpand", true).build();
        strip.set_overflow(gtk::Overflow::Hidden);
        strip.add_css_class("pane-strip");
        strip.connect_parent_notify(|strip| {
            let parent = strip.parent();
            let was = strip.imp().holder.replace(parent.as_ref().map(|p| p.downgrade()));
            if let Some(was) = was.and_then(|w| w.upgrade()).filter(|w| Some(w) != parent.as_ref()) {
                was.remove_css_class(HOLDS);
            }
            if let Some(parent) = parent {
                parent.add_css_class(HOLDS);
            }
        });
        // Scrolling sideways, on a touchpad or a tilting wheel, moves along
        // it, and so does scrolling up and down with Alt held;
        // scrolling up and down without them stays with the panes. Shift
        // turns scrolling up and down into scrolling sideways, as it does
        // in GTK's scrolled views. Scrolling sideways without Alt goes to
        // the pane instead while its window says so, or over a pane that
        // shortcuts are sent to. Each click of a mouse's wheel goes a column
        // along, unless its window has it go a short way.
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = strip.downgrade();
        scroll.connect_scroll(move |scroll, dx, dy| {
            let Some(strip) = weak.upgrade() else { return glib::Propagation::Proceed };
            let state = scroll.current_event_state() & gtk::accelerator_get_default_mod_mask();
            let alt = state.contains(gdk::ModifierType::ALT_MASK);
            // Shift turns a wheel's scroll sideways; a sideways one stays so.
            let (dx, dy) = match state == gdk::ModifierType::SHIFT_MASK && dx == 0.0 {
                true => (dy, dx),
                false => (dx, dy),
            };
            let plain = !alt && strip.sideways() && !strip.pane_takes_scroll();
            // Without Alt, a touchpad's scroll counts only when it's more
            // sideways than up or down.
            let along = match (alt, dx.abs() > dy.abs()) {
                (true, true) => dx,
                (true, false) => dy,
                (false, true) if plain => dx,
                (false, _) => 0.0,
            };
            // Over a stack's tabs that don't all fit, it moves along those.
            if along == 0.0 || (!alt && crate::panes::scrolls_tabs(strip.upcast_ref())) {
                return glib::Propagation::Proceed;
            }
            let wheel = scroll.unit() == gdk::ScrollUnit::Wheel;
            // X11 gives a touchpad's scrolling in wheel clicks too.
            let touchpad = scroll.current_event_device().is_some_and(|d| d.source() == gdk::InputSource::Touchpad);
            if wheel && !touchpad && strip.wheel_by_column() {
                strip.turn_wheel(along);
            } else {
                strip.imp().wheel.set(0.0);
                strip.stop_animation();
                strip.imp().offset.set(strip.imp().offset.get() + if wheel { along * WHEEL_STEP } else { along });
                strip.queue_allocate();
            }
            glib::Propagation::Stop
        });
        strip.add_controller(scroll);
        // A key typed into a pane scrolled out of sight brings its column
        // back first, so nothing is typed where it can't be seen. The
        // window's shortcuts are taken before keys come here, and a
        // modifier pressed for one brings nothing back.
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = strip.downgrade();
        keys.connect_key_pressed(move |keys, _, _, _| {
            let modifier = keys.current_event().and_then(|e| e.downcast::<gdk::KeyEvent>().ok());
            let modifier = modifier.is_none_or(|e| crate::shortcuts::is_modifier(&e));
            if let Some(strip) = weak.upgrade().filter(|_| !modifier)
                && let Some(column) = strip.focus_child()
            {
                strip.reveal_typed(&column);
            }
            glib::Propagation::Proceed
        });
        strip.add_controller(keys);
        let pointer = gtk::EventControllerMotion::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = strip.downgrade();
        let at = move |x: f64, y: f64| {
            if let Some(strip) = weak.upgrade() {
                strip.imp().pointer.set(Some((x, y)));
            }
        };
        let entered = at.clone();
        pointer.connect_enter(move |_, x, y| entered(x, y));
        pointer.connect_motion(move |_, x, y| at(x, y));
        let weak = strip.downgrade();
        pointer.connect_leave(move |_| {
            if let Some(strip) = weak.upgrade() {
                strip.imp().pointer.set(None);
            }
        });
        strip.add_controller(pointer);
        // Along the bottom, while the pointer is there.
        let bar = gtk::Scrollbar::new(gtk::Orientation::Horizontal, None::<&gtk::Adjustment>);
        bar.add_css_class("overlay-indicator");
        bar.add_css_class("strip-scrollbar");
        bar.set_can_target(false);
        bar.set_parent(&strip);
        let weak = strip.downgrade();
        bar.adjustment().connect_value_changed(move |adjustment| {
            let Some(strip) = weak.upgrade() else { return };
            // Laying it out puts it where the strip is already.
            if (adjustment.value() - strip.imp().offset.get()).abs() < 0.5 {
                return;
            }
            strip.stop_animation();
            strip.imp().offset.set(adjustment.value());
            strip.queue_allocate();
        });
        let _ = strip.imp().scrollbar.set(bar);
        // The window it's in, or moves to, follows the pointer to its
        // bottom edge.
        strip.connect_realize(|strip| {
            if let Some(window) = strip.root().and_downcast::<gtk::Window>() {
                follow_bottom(&window);
            }
        });
        // The gap after a column drags its width, and a double-click there
        // gives it a new column's width again. Capture phase, so a press just
        // beside the gap starts a drag rather than reaching the pane.
        let drag = gtk::GestureDrag::new();
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = strip.downgrade();
        drag.connect_drag_begin(move |drag, x, y| {
            let Some(strip) = weak.upgrade() else { return };
            let imp = strip.imp();
            let Some(resizing) = strip.gap_at(x, y) else {
                drag.set_state(gtk::EventSequenceState::Denied);
                return;
            };
            drag.set_state(gtk::EventSequenceState::Claimed);
            // A second press on the same gap soon after the first gives the
            // column a new column's width again. The drag takes every press
            // on a gap, so it counts them itself.
            let time = drag.current_event_time();
            let within = gtk::Settings::default().map_or(400, |s| s.gtk_double_click_time()).max(0) as u32;
            let again = imp.last_press.replace(Some((time, resizing.column.clone())));
            if let Some((then, pressed)) = again
                && time.wrapping_sub(then) <= within
                && pressed.upgrade().is_some_and(|pressed| resizing.column.upgrade() == Some(pressed))
            {
                imp.last_press.take();
                imp.resizing.take();
                let to = new_width(&strip) * f64::from(resizing.span);
                strip.move_gap(&resizing, to - f64::from(resizing.width + strip.gap()));
                return;
            }
            strip.stop_animation();
            *imp.resizing.borrow_mut() = Some(resizing);
        });
        let weak = strip.downgrade();
        drag.connect_drag_update(move |_, dx, _| {
            let Some(strip) = weak.upgrade() else { return };
            let resizing = strip.imp().resizing.borrow().clone();
            if let Some(resizing) = resizing {
                strip.move_gap(&resizing, dx);
            }
        });
        let weak = strip.downgrade();
        drag.connect_drag_end(move |_, _, _| {
            if let Some(strip) = weak.upgrade() {
                strip.imp().resizing.take();
            }
        });
        strip.add_controller(drag);
        // The pointer on a gap says it drags.
        let motion = gtk::EventControllerMotion::new();
        let weak = strip.downgrade();
        let follow = move |x: f64, y: f64| {
            let Some(strip) = weak.upgrade() else { return };
            let on = strip.imp().resizing.borrow().is_some() || strip.gap_at(x, y).is_some();
            strip.set_cursor_from_name(on.then_some("col-resize"));
        };
        let enter = follow.clone();
        motion.connect_enter(move |_, x, y| enter(x, y));
        motion.connect_motion(move |_, x, y| follow(x, y));
        strip.add_controller(motion);
        STRIPS.with_borrow_mut(|strips| {
            strips.retain(|s| s.upgrade().is_some());
            strips.push(strip.downgrade());
        });
        strip
    }

    /// Whether its window marks the edges (see `set_marks`).
    /// The space between columns in its window (see `set_gap`).
    fn gap(&self) -> i32 {
        self.root().and_then(|root| GAPS.get(&root)).unwrap_or(GAP)
    }

    /// The space between its columns and its sides in its window: the
    /// gap around a tab's panes, which the tab leaves to it (see `set_gap`).
    fn edge(&self) -> i32 {
        self.root().and_then(|root| EDGES.get(&root)).unwrap_or(0)
    }

    fn marks(&self) -> bool {
        self.root().and_then(|root| MARKS.get(&root)).unwrap_or(false)
    }

    /// Whether scrolling sideways moves along it without Alt held, in its
    /// window (see `set_sideways`).
    fn sideways(&self) -> bool {
        self.root().and_then(|root| SIDEWAYS.get(&root)).unwrap_or(true)
    }

    /// Whether the pane under the pointer takes scrolling sideways itself:
    /// it, or every pane, has shortcuts sent to it.
    fn pane_takes_scroll(&self) -> bool {
        if crate::window::shortcuts_passed() {
            return true;
        }
        let Some((x, y)) = self.imp().pointer.get() else { return false };
        let under = self.pick(x, y, gtk::PickFlags::DEFAULT);
        under.and_then(|w| crate::panes::leaf_of(&w)).is_some_and(|leaf| crate::panes::takes_keys(&leaf))
    }

    /// Whether a click of a mouse's wheel goes a column along in its window
    /// (see `set_wheel_by_column`).
    fn wheel_by_column(&self) -> bool {
        self.root().and_then(|root| BY_COLUMN.get(&root)).unwrap_or(true)
    }

    /// The gap at `x` across the strip, just after a column, as a drag of
    /// it would start: not at `y` down it, where the scrollbar is while it
    /// shows.
    fn gap_at(&self, x: f64, y: f64) -> Option<Resizing> {
        let imp = self.imp();
        let placed = imp.placed.borrow();
        if placed.len() < 2 || self.on_scrollbar(y) {
            return None;
        }
        let (lead, offset) = (imp.lead.get(), imp.offset.get().round() as i32);
        let shown = lead..=lead + imp.span.get();
        let at = placed.iter().position(|(column, at, w)| {
            let edge = lead + at - offset + w;
            let near = f64::from(edge - GRAB) <= x && x <= f64::from(edge + self.gap() + GRAB);
            near && shown.contains(&edge) && column.upgrade().is_some_and(|column| column.is_visible())
        })?;
        let (column, _, width) = &placed[at];
        Some(Resizing {
            column: column.clone(),
            width: *width,
            next: placed.get(at + 1).map(|(next, _, width)| (next.clone(), *width)),
            span: imp.span.get() + self.gap(),
        })
    }

    /// Moves the gap `resizing` drags `dx` along from where it started.
    /// The column before it widens as much as the one after it narrows,
    /// so the rest of the strip stays where it is; after the last column,
    /// only that column's width changes, and it narrows no further than
    /// the columns fill the tab. Neither goes below a tenth of the tab or
    /// what it needs, or above all of it.
    fn move_gap(&self, resizing: &Resizing, dx: f64) {
        let Some(column) = resizing.column.upgrade() else { return };
        let span = f64::from(resizing.span);
        if span <= 0.0 {
            return;
        }
        settle(self);
        let least = |w: &gtk::Widget| {
            let (min, ..) = w.measure(gtk::Orientation::Horizontal, -1);
            (span * 0.1).max(f64::from(min + self.gap()))
        };
        let gap = self.gap();
        let before = f64::from(resizing.width + gap);
        let next = resizing.next.as_ref().and_then(|(next, width)| Some((next.upgrade()?, f64::from(width + gap))));
        let after = next.as_ref().map(|(next, after)| (*after, least(next)));
        let dx = gap_shift(dx, (before, least(&column)), after, span);
        let mut share = (before + dx) / span;
        if next.is_none() {
            let others: f64 = children(self.upcast_ref()).iter().filter(|c| **c != column).map(width).sum();
            share = share.max(1.0 - others);
        }
        set_width(&column, share);
        if let Some((next, after)) = next {
            set_width(&next, (after - dx) / span);
        }
    }

    /// The width of the gutters while the columns don't all fit.
    fn gutter_width(&self) -> i32 {
        if self.marks() { GUTTER } else { PEEK }
    }

    /// Marks where a new column beside `column`, after it or before it,
    /// would show once the strip had scrolled to it, with `area`, and
    /// `card` over the middle of that, for `leaf`'s split or move.
    pub fn show_preview(
        &self,
        leaf: &gtk::Widget,
        column: &gtk::Widget,
        after: bool,
        area: &gtk::Widget,
        card: &gtk::Widget,
    ) {
        self.take_preview();
        for part in [area, card] {
            part.add_css_class(OVER);
            part.set_can_target(false);
            part.set_parent(self);
        }
        let (leaf, column, area, card) = (leaf.downgrade(), column.downgrade(), area.clone(), card.clone());
        *self.imp().preview.borrow_mut() = Some(Preview { leaf, column, after, area, card });
        self.queue_allocate();
    }

    /// Takes away the preview of `leaf`'s split or move, if it shows one.
    pub fn hide_preview(&self, leaf: &gtk::Widget) {
        let theirs = self.imp().preview.borrow().as_ref().is_some_and(|p| p.leaf.upgrade().is_none_or(|l| l == *leaf));
        if theirs {
            self.take_preview();
        }
    }

    fn take_preview(&self) {
        let Some(preview) = self.imp().preview.take() else { return };
        preview.area.unparent();
        preview.card.unparent();
        self.queue_allocate();
    }

    /// Where the preview's column would show on the strip, `extent` wide:
    /// from how far across, and how wide. It goes where `show_preview`
    /// says, a new column's width, with the strip scrolled from where it
    /// is to show it, as the focus going there would (see `reveal`).
    fn preview_place(&self, extent: i32) -> Option<(i32, i32)> {
        let preview = self.imp().preview.borrow();
        let preview = preview.as_ref()?;
        let beside = preview.column.upgrade()?;
        let shown: Vec<gtk::Widget> = children(self.upcast_ref()).into_iter().filter(|c| c.is_visible()).collect();
        let at = shown.iter().position(|c| *c == beside)? + usize::from(preview.after);
        let mut columns: Vec<(f64, i32)> = shown
            .iter()
            .map(|column| {
                let (min, ..) = column.measure(gtk::Orientation::Horizontal, -1);
                (width(column), min)
            })
            .collect();
        columns.insert(at, (new_width(self), 0));
        let (gutter, gap, edge) = (self.gutter_width(), self.gap(), self.edge());
        Some(landing(&columns, at, extent, gutter, gap, edge, self.imp().offset.get()))
    }

    /// Whether `y` down the strip is on its scrollbar, while it shows.
    fn on_scrollbar(&self, y: f64) -> bool {
        let bar = self.imp().scrollbar.get();
        bar.is_some_and(|bar| {
            bar.can_target() && bar.is_child_visible() && y >= f64::from(self.height() - bar.height())
        })
    }

    /// Shows the scrollbar while the columns are longer than the tab, wide
    /// enough to drag. It fades once it has been left for a moment.
    fn show_scrollbar(&self) {
        let imp = self.imp();
        let Some(bar) = imp.scrollbar.get() else { return };
        if let Some(hide) = imp.hide.take() {
            hide.remove();
        }
        if imp.length.get() <= imp.span.get() {
            return;
        }
        bar.add_css_class(SHOWN);
        bar.add_css_class(HOVERING);
        bar.set_can_target(true);
    }

    /// Hides the scrollbar in `after`, unless the pointer is near the
    /// bottom then.
    fn hide_scrollbar_after(&self, after: std::time::Duration) {
        let weak = self.downgrade();
        let id = glib::timeout_add_local_once(after, move || {
            let Some(strip) = weak.upgrade() else { return };
            let imp = strip.imp();
            imp.hide.take();
            if let Some(bar) = imp.scrollbar.get()
                && !imp.near_bottom.get()
            {
                bar.remove_css_class(SHOWN);
                bar.remove_css_class(HOVERING);
                bar.set_can_target(false);
            }
        });
        if let Some(old) = self.imp().hide.replace(Some(id)) {
            old.remove();
        }
    }

    /// Follows the pointer coming to the window's bottom edge under the
    /// strip, which shows the scrollbar, or leaving that and the
    /// scrollbar.
    fn set_near_bottom(&self, near: bool) {
        if self.imp().near_bottom.replace(near) == near {
            return;
        }
        if near {
            self.show_scrollbar();
        } else {
            self.hide_scrollbar_after(LEFT_FOR);
        }
    }

    fn stop_animation(&self) {
        if let Some(animation) = self.imp().animation.take() {
            animation.pause();
        }
    }

    /// Where its columns show, and how strongly: in full between its
    /// gutters, and dimmed in a gutter that peeks at the next column.
    pub fn shown(&self) -> Vec<(graphene::Rect, f32)> {
        let imp = self.imp();
        let (width, height) = (self.width() as f32, self.height() as f32);
        let (gutter, lead) = (imp.gutter.get() as f32, imp.lead.get() as f32);
        // Out to an edge with nothing beyond it, for the focus's glow.
        let (before, after) = self.beyond();
        let start = if before { lead } else { 0.0 };
        let end = if after { lead + width - 2.0 * gutter } else { width };
        let mut shown = vec![(graphene::Rect::new(start, 0.0, end - start, height), 1.0)];
        if !imp.marks.get() {
            let peek = PEEK_OPACITY as f32;
            shown.extend(
                self.gutters().into_iter().map(|(x, across)| (graphene::Rect::new(x, 0.0, across, height), peek)),
            );
        }
        shown
    }

    /// The gutters at its edges with more columns beyond them, each where
    /// it starts and how wide it is, leaving out one too narrow for
    /// anything to show in it.
    fn gutters(&self) -> Vec<(f32, f32)> {
        let imp = self.imp();
        let (width, gutter, lead) = (self.width() as f32, imp.gutter.get() as f32, imp.lead.get() as f32);
        let shown = width - 2.0 * gutter;
        let (before, after) = self.beyond();
        [(before, 0.0, lead), (after, lead + shown, width - lead - shown)]
            .into_iter()
            .filter(|(beyond, _, across)| *beyond && *across >= 3.0)
            .map(|(_, x, across)| (x, across))
            .collect()
    }

    /// The columns out of sight, or partly, before what it shows, and
    /// those after it.
    fn columns_beyond(&self) -> (Vec<gtk::Widget>, Vec<gtk::Widget>) {
        let imp = self.imp();
        let (offset, span) = (imp.offset.get(), f64::from(imp.span.get()));
        let placed = imp.placed.borrow();
        let before =
            placed.iter().filter(|(_, x, _)| f64::from(*x) < offset - 0.5).filter_map(|(c, ..)| c.upgrade()).collect();
        let after = placed
            .iter()
            .filter(|(_, x, w)| f64::from(*x + *w) > offset + span + 0.5)
            .filter_map(|(c, ..)| c.upgrade())
            .collect();
        (before, after)
    }

    /// Whether there are columns out of sight before what it shows, and
    /// after it.
    fn beyond(&self) -> (bool, bool) {
        let imp = self.imp();
        let (offset, furthest) = (imp.offset.get(), f64::from((imp.length.get() - imp.span.get()).max(0)));
        (offset > 0.5, offset < furthest - 0.5)
    }

    /// Remembers how far along it's scrolled, as a maximized pane hides
    /// the other columns.
    pub fn keep_offset(&self) {
        self.imp().kept.set(Some(self.imp().offset.get()));
    }

    /// Scrolls back to where it was before a maximized pane hid the other
    /// columns, as they show again.
    pub fn return_to_kept(&self) {
        if let Some(offset) = self.imp().kept.take() {
            self.stop_animation();
            self.imp().offset.set(offset);
            self.queue_allocate();
        }
    }

    /// Follows the focus into `leaf`, in `column`, unless it's coming back
    /// to the pane it was in last, as it does on going back to the tab, its
    /// workspace or its window: the strip stays where it was left then. If
    /// that pane was scrolled out of sight meanwhile, the focus goes on to
    /// the pane in sight used last, unless something brings it back into
    /// sight first.
    pub fn focus_entered(&self, leaf: &gtk::Widget, column: &gtk::Widget) {
        let last = self.imp().focused.replace(Some(leaf.downgrade()));
        if last.and_then(|last| last.upgrade()).as_ref() != Some(leaf) {
            self.reveal(column);
            return;
        }
        let (strip, leaf, column) = (self.downgrade(), leaf.downgrade(), column.downgrade());
        glib::idle_add_local_once(move || {
            let (Some(strip), Some(leaf), Some(column)) = (strip.upgrade(), leaf.upgrade(), column.upgrade()) else {
                return;
            };
            let still = strip.imp().focused.borrow().as_ref().and_then(|f| f.upgrade()).as_ref() == Some(&leaf);
            if !still || !strip.is_mapped() || strip.imp().revealing.borrow().is_some() || strip.in_sight(&column) {
                return;
            }
            let seen = strip.columns_in_sight().into_iter().flat_map(|c| crate::panes::in_front_within(&c));
            if let Some(other) = seen.max_by_key(crate::switcher::seen) {
                crate::panes::focus(&other);
            }
        });
    }

    /// Whether at least half of `column` shows where the strip is going, or
    /// is.
    fn in_sight(&self, column: &gtk::Widget) -> bool {
        let imp = self.imp();
        let placed = imp.placed.borrow();
        let Some((_, x, w)) = placed.iter().find(|(c, ..)| c == column) else { return true };
        let playing = imp.animation.borrow().as_ref().filter(|a| a.state() == adw::AnimationState::Playing).cloned();
        let offset = playing.map_or(imp.offset.get(), |a| a.value_to());
        let (start, end) = (f64::from(*x), f64::from(x + w));
        let shown = end.min(offset + f64::from(imp.span.get())) - start.max(offset);
        *w <= 0 || shown >= f64::from(*w) / 2.0
    }

    /// Its columns that are at least half in sight.
    fn columns_in_sight(&self) -> Vec<gtk::Widget> {
        let columns: Vec<gtk::Widget> = self.imp().placed.borrow().iter().filter_map(|(c, ..)| c.upgrade()).collect();
        columns.into_iter().filter(|column| self.in_sight(column)).collect()
    }

    /// Scrolls so all of `column` shows, as little as that takes.
    pub fn reveal(&self, column: &gtk::Widget) {
        let reveal = {
            let placed = self.imp().placed.borrow();
            placed.iter().find(|(c, ..)| c == column).map(|(_, x, w)| (*x as f64, *w as f64))
        };
        // Not laid out yet: once it is (see `size_allocate`), however many
        // idle callbacks run before the frame that lays it out.
        let Some((x, w)) = reveal else {
            *self.imp().revealing.borrow_mut() = Some(column.downgrade());
            self.queue_allocate();
            return;
        };
        self.imp().revealing.take();
        let (offset, width) = (self.imp().offset.get(), (self.width() - 2 * self.imp().gutter.get()) as f64);
        let target = revealing(offset, x, w, width);
        if target != offset {
            self.scroll_to(target);
        }
    }

    /// Brings `column`, which keys are typed into, back into sight, unless
    /// all of it shows, or will once the strip stops where it's going.
    fn reveal_typed(&self, column: &gtk::Widget) {
        let imp = self.imp();
        let placed = imp.placed.borrow().iter().find(|(c, ..)| c == column).map(|(_, x, w)| (*x, *w));
        let Some((x, w)) = placed else { return };
        let playing = imp.animation.borrow().as_ref().filter(|a| a.state() == adw::AnimationState::Playing).cloned();
        let offset = playing.map_or(imp.offset.get(), |a| a.value_to());
        let width = f64::from(self.width() - 2 * imp.gutter.get());
        if revealing(offset, f64::from(x), f64::from(w), width) != offset {
            self.reveal(column);
        }
    }

    /// Turns the wheel `clicks` more, forwards while above none, and
    /// scrolls a column along for each whole click it has turned.
    fn turn_wheel(&self, clicks: f64) {
        let imp = self.imp();
        let mut turned = imp.wheel.get();
        // Turning back starts over.
        if turned * clicks < 0.0 {
            turned = 0.0;
        }
        turned += clicks;
        // A high-resolution wheel's eighths of a click may not add up to
        // one exactly.
        let whole = (turned + turned.signum() * 1e-6).trunc();
        imp.wheel.set(turned - whole);
        if whole == 0.0 {
            return;
        }
        // Clicks one after another go on from where the last was going.
        let playing = imp.animation.borrow().as_ref().filter(|a| a.state() == adw::AnimationState::Playing).cloned();
        let mut target = playing.map_or(imp.offset.get(), |a| a.value_to());
        let starts: Vec<f64> = imp.placed.borrow().iter().map(|(_, x, _)| f64::from(*x)).collect();
        let furthest = f64::from((imp.length.get() - imp.span.get()).max(0));
        for _ in 0..whole.abs() as u32 {
            target = column_start(&starts, target, furthest, whole > 0.0);
        }
        if (target - imp.offset.get()).abs() >= 0.5 {
            self.scroll_to(target);
        }
    }

    /// Whether it went along at once since this was asked last, leaving
    /// its panes for the tab's root to glide there.
    pub fn take_jumped(&self) -> bool {
        self.imp().jumped.take()
    }

    /// Scrolls to `target` along the strip. While the tab's root glides its
    /// panes to where they are (see `glide`), it goes there at once and the
    /// root glides them along, as it does whatever else moved them. Else
    /// it scrolls there itself, smoothly.
    fn scroll_to(&self, target: f64) {
        let offset = self.imp().offset.get();
        self.stop_animation();
        if crate::glide::glides(self) {
            self.imp().offset.set(target);
            self.imp().jumped.set(true);
            self.queue_allocate();
            return;
        }
        let weak = self.downgrade();
        let target_fn = adw::CallbackAnimationTarget::new(move |value| {
            if let Some(strip) = weak.upgrade() {
                strip.imp().offset.set(value);
                strip.queue_allocate();
            }
        });
        let duration = crate::look::duration(self, SCROLL_MS);
        let animation = crate::look::animation(self, offset, target, duration, &target_fn);
        animation.play();
        *self.imp().animation.borrow_mut() = Some(animation);
    }
}

/// The shares of the tab that columns with `shares` show at: their own,
/// or while they add up to less than all of it, widened alike till they
/// fill it, as one column alone does.
fn filling(shares: impl Iterator<Item = f64> + Clone) -> impl Iterator<Item = f64> {
    let total: f64 = shares.clone().sum();
    let by = if total > 0.0 && total < 1.0 { 1.0 / total } else { 1.0 };
    shares.map(move |share| share * by)
}

/// Where columns go along a strip `width` wide, each given as its share of
/// the tab and the least it can be: each one's start and width, the
/// strip's length, and its gutters' width. Shares that add up to less
/// than the tab widen to fill it (see `filling`). While the columns are
/// longer than the tab they leave room for a gutter `gutter` wide at each
/// edge, which goes to the edges with more columns beyond them (see
/// `lead`).
fn arrange(columns: &[(f64, i32)], width: i32, gutter: i32, gap: i32, edge: i32) -> (Vec<(i32, i32)>, i32, i32) {
    let shares: Vec<f64> = filling(columns.iter().map(|(share, _)| *share)).collect();
    // Each column's place along the strip, its share of `span` and a gap
    // wide, less the gap after it. Where each ends is rounded, not each
    // width, so shares that add up to all of it fill `span` exactly, never
    // a pixel more.
    let place = |span: i32| {
        let mut placed = Vec::with_capacity(columns.len());
        let (mut x, mut ends) = (0, 0.0);
        let along = |shares: f64| (shares * f64::from(span + gap)).round() as i32;
        for (share, (_, min)) in shares.iter().zip(columns) {
            let w = (along(ends + share) - along(ends) - gap).max(*min);
            ends += share;
            placed.push((x, w));
            x += w + gap;
        }
        (placed, (x - gap).max(0))
    };
    let inner = width - 2 * edge;
    let (placed, length) = place(inner);
    let gutter = gutter.max(edge);
    if length > inner && width > 4 * gutter {
        let (placed, length) = place(width - 2 * gutter);
        return (placed, length, gutter);
    }
    (placed, length, edge)
}

/// Where column `at` of `columns` (as `arrange` takes them) shows on a
/// strip `extent` wide with gutters `gutter` wide, scrolled from `offset`
/// along to show it as `reveal` would: from how far across the strip, and
/// how wide.
fn landing(
    columns: &[(f64, i32)],
    at: usize,
    extent: i32,
    gutter: i32,
    gap: i32,
    edge: i32,
    offset: f64,
) -> (i32, i32) {
    let (spots, length, gutter) = arrange(columns, extent, gutter, gap, edge);
    let span = extent - 2 * gutter;
    let furthest = f64::from((length - span).max(0));
    let offset = offset.clamp(0.0, furthest);
    let (x, w) = spots[at];
    let target = revealing(offset, f64::from(x), f64::from(w), f64::from(span));
    let lead = lead(target, furthest, f64::from(gutter), f64::from(edge));
    ((lead + f64::from(x) - target).round() as i32, w)
}

/// How far a gap dragged `dx` moves, after a column `before` wide that
/// can be no narrower than its least, and before one `after` wide with
/// its least, if there is one: what one gains the other gives up, and the
/// first is never wider than all of `span`.
fn gap_shift(dx: f64, before: (f64, f64), after: Option<(f64, f64)>, span: f64) -> f64 {
    let (width, least) = before;
    let mut most = span - width;
    if let Some((after, least)) = after {
        most = most.min(after - least);
    }
    let fewest = least - width;
    if fewest <= most { dx.clamp(fewest, most) } else { 0.0 }
}

/// How far along a strip scrolled `offset` along and showing `span` of
/// it scrolls to show all of a column at `x` along it and `w` wide, as
/// little as that takes.
fn revealing(offset: f64, x: f64, w: f64, span: f64) -> f64 {
    if x < offset {
        x
    } else if x + w > offset + span {
        (x + w - span).min(x)
    } else {
        offset
    }
}

/// Where a wheel's click scrolls a strip `offset` along, as far as
/// `furthest`, whose columns start at `starts`: to the next start after it,
/// or before it, that's more than `NEAR_START` away. A start that near the
/// end of the strip, or past it, is its end.
fn column_start(starts: &[f64], offset: f64, furthest: f64, forwards: bool) -> f64 {
    let mut stops = starts.iter().map(|s| if furthest - s < NEAR_START { furthest } else { s.max(0.0) });
    match forwards {
        true => stops.find(|s| *s > offset + NEAR_START).unwrap_or(furthest),
        false => stops.rev().find(|s| *s < offset - NEAR_START).unwrap_or(0.0),
    }
}

/// Shows the scrollbar of a strip in `window` while the pointer is on the
/// window's last row of pixels, under the strip, or on the scrollbar
/// itself. Nothing goes below a tab but borders. Capture phase, to follow
/// the pointer over the panes too.
fn follow_bottom(window: &gtk::Window) {
    if FOLLOWED.is_set(window) {
        return;
    }
    FOLLOWED.set(window, true);
    let shown = |window: &gtk::Window| -> Vec<Strip> {
        STRIPS.with_borrow(|strips| {
            let strips = strips.iter().filter_map(|s| s.upgrade());
            strips.filter(|s| s.is_drawable() && s.root().and_downcast_ref::<gtk::Window>() == Some(window)).collect()
        })
    };
    let motion = gtk::EventControllerMotion::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    motion.connect_motion(move |motion, x, y| {
        let Some(window) = motion.widget().and_downcast::<gtk::Window>() else { return };
        // Dragging the scrollbar keeps it, wherever the pointer goes;
        // selecting along the bottom doesn't bring it.
        if crate::panes::button_held(motion.current_event_state()) {
            return;
        }
        let edge = y >= f64::from(window.height()) - 1.0;
        for strip in shown(&window) {
            let Some(at) = window.compute_point(&strip, &graphene::Point::new(x as f32, y as f32)) else { continue };
            let under = (0.0..=f64::from(strip.width())).contains(&f64::from(at.x()));
            strip.set_near_bottom(under && (edge || strip.on_scrollbar(f64::from(at.y()))));
        }
    });
    motion.connect_leave(move |motion| {
        let Some(window) = motion.widget().and_downcast::<gtk::Window>() else { return };
        if !crate::panes::button_held(motion.current_event_state()) {
            for strip in shown(&window) {
                strip.set_near_bottom(false);
            }
        }
    });
    window.add_controller(motion);
}

/// Has a click of a mouse's wheel scroll the strips in `window` a column
/// along, or `WHEEL_STEP`.
pub fn set_wheel_by_column(window: &impl IsA<gtk::Window>, on: bool) {
    BY_COLUMN.set(window.upcast_ref::<gtk::Window>(), on);
}

/// Has scrolling sideways move along the strips in `window` without Alt
/// held, or go to the pane under the pointer.
pub fn set_sideways(window: &impl IsA<gtk::Window>, on: bool) {
    SIDEWAYS.set(window.upcast_ref::<gtk::Window>(), on);
}

/// Makes the strips in `window` mark the edges with more columns beyond
/// them, or show the next columns there.
/// Puts `gap` pixels between the columns of the strips in `window`, and
/// between them and the strips' sides, or the usual space between them and
/// none at the sides with none.
pub fn set_gap(window: &impl IsA<gtk::Window>, gap: u32) {
    let window = window.upcast_ref::<gtk::Window>();
    let (between, edge) = if gap == 0 { (GAP, 0) } else { (gap as i32, gap as i32) };
    if (GAPS.get(window), EDGES.get(window)) == (Some(between), Some(edge)) {
        return;
    }
    GAPS.set(window, between);
    EDGES.set(window, edge);
    STRIPS.with_borrow(|strips| {
        for strip in strips.iter().filter_map(|s| s.upgrade()) {
            if strip.root().and_downcast_ref::<gtk::Window>() == Some(window) {
                strip.queue_allocate();
            }
        }
    });
}

pub fn set_marks(window: &impl IsA<gtk::Window>, on: bool) {
    let window = window.upcast_ref::<gtk::Window>();
    MARKS.set(window, on);
    STRIPS.with_borrow(|strips| {
        for strip in strips.iter().filter_map(|s| s.upgrade()) {
            if strip.root().and_downcast_ref::<gtk::Window>() == Some(window) {
                strip.queue_allocate();
            }
        }
    });
}

/// How wide the gutter at the start of a strip is, scrolled `offset` of
/// the `furthest` it goes, where a gutter is `gutter` wide and an edge
/// with nothing beyond it `edge`. The two gutters are two wide between
/// them, so the columns keep their widths as the strip scrolls: an edge at
/// the start and the rest at the end while the strip is at its start, the
/// other way round at its end, and one each in between. Near either end
/// the width changes as the strip scrolls, rather than at once.
fn lead(offset: f64, furthest: f64, gutter: f64, edge: f64) -> f64 {
    // What a gutter has beyond an edge.
    let extra = gutter - edge;
    if furthest <= 0.0 || extra <= 0.0 {
        return edge;
    }
    // How far from an end the gutters are one wide each.
    let ramp = (2.0 * extra).min(furthest / 2.0);
    let from_start = (offset / ramp).clamp(0.0, 1.0);
    let from_end = ((furthest - offset) / ramp).clamp(0.0, 1.0);
    edge + extra * (from_start + 1.0 - from_end)
}

/// The columns on the strip `w`, without its scrollbar or a new column's
/// preview.
pub fn children(w: &gtk::Widget) -> Vec<gtk::Widget> {
    std::iter::successors(w.first_child(), |c| c.next_sibling())
        .filter(|c| !c.is::<gtk::Scrollbar>() && !c.has_css_class(OVER))
        .collect()
}

/// A column's share of the tab's width.
pub fn width(column: &gtk::Widget) -> f64 {
    WIDTH.get(column).unwrap_or_else(|| new_width(column))
}

/// Has each column of `strip` keep the share of the tab it shows at,
/// wider than its own while the columns are too narrow to fill the tab
/// (see `filling`), so that a change to one column's width leaves the
/// others as they look.
pub fn settle(strip: &Strip) {
    let columns = children(strip.upcast_ref());
    let shares: Vec<f64> = filling(columns.iter().map(width)).collect();
    for (column, share) in columns.iter().zip(shares) {
        if width(column) != share {
            WIDTH.set(column, share.clamp(0.1, 1.0));
        }
    }
}

pub fn set_width(column: &gtk::Widget, share: f64) {
    crate::events::look_soon();
    WIDTH.set(column, share.clamp(0.1, 1.0));
    if let Some(strip) = column.parent() {
        strip.queue_allocate();
    }
}

/// Puts `column` on `strip`, after `after` or first, `share` of the tab
/// wide.
pub fn insert(strip: &Strip, column: &gtk::Widget, after: Option<&gtk::Widget>, share: f64) {
    WIDTH.set(column, share.clamp(0.1, 1.0));
    column.insert_after(strip, after);
    strip.queue_allocate();
}

/// Puts `new` in place of `old` on its strip, as wide.
pub fn replace(strip: &Strip, old: &gtk::Widget, new: &gtk::Widget) {
    let share = width(old);
    insert(strip, new, Some(old), share);
    old.unparent();
}

/// The strip `w` is on and its column there, if it's in a scrolling tab.
/// How tall the marks of `summary` are, drawn down a gutter.
fn marks_height(summary: &crate::cue::Summary) -> f32 {
    let (items, more) = crate::cue::items(summary, crate::cue::Style::Gutter, crate::queue::now());
    let shown = items.len() + usize::from(more > 0);
    let counts = items.iter().filter(|item| item.count.is_some()).count();
    if shown == 0 {
        return 0.0;
    }
    shown as f32 * GUTTER_MARK + counts as f32 * (GUTTER_MARK - 2.0) + (shown - 1) as f32 * GUTTER_GAP
}

/// Draws the marks of `summary` down a gutter, centered on `cx`, from `y`:
/// at most two, most urgent first, each with how many columns' panes are
/// in its state under it, and the rest as "+N".
fn draw_marks(snapshot: &gtk::Snapshot, widget: &gtk::Widget, summary: &crate::cue::Summary, cx: f32, y: f32) {
    let (items, more) = crate::cue::items(summary, crate::cue::Style::Gutter, crate::queue::now());
    let mut y = y;
    let pill = |snapshot: &gtk::Snapshot, text: &str, y: f32| {
        let measure = gtk::Snapshot::new();
        let width = crate::cue::draw_pill(&measure, widget, text, 0.0, 0.0, GUTTER_MARK);
        crate::cue::draw_pill(snapshot, widget, text, cx - width / 2.0, y, GUTTER_MARK);
    };
    for item in &items {
        crate::cue::draw(snapshot, widget, item.cue, cx - GUTTER_MARK / 2.0, y, GUTTER_MARK);
        y += GUTTER_MARK;
        if let Some(count) = item.count {
            crate::cue::draw_text(
                snapshot,
                widget,
                &count.to_string(),
                (cx, y + (GUTTER_MARK - 2.0) / 2.0),
                GUTTER_MARK,
                1.0,
            );
            y += GUTTER_MARK - 2.0;
        }
        y += GUTTER_GAP;
    }
    if more > 0 {
        pill(snapshot, &format!("+{more}"), y);
    }
}

/// Draws again the marks in the gutters of the strip in the tab whose root
/// is `root`, if it has one, as its panes' states change.
pub fn redraw_marks(root: &gtk::Widget) {
    let mut found = Vec::new();
    find_strips(root, &mut found);
    for strip in found {
        strip.queue_draw();
    }
}

fn find_strips(w: &gtk::Widget, found: &mut Vec<Strip>) {
    if let Some(strip) = w.downcast_ref::<Strip>() {
        found.push(strip.clone());
        return;
    }
    if crate::panes::is_leaf(w) {
        return;
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        find_strips(&c, found);
        child = c.next_sibling();
    }
}

pub fn column_of(w: &gtk::Widget) -> Option<(Strip, gtk::Widget)> {
    let mut column = w.clone();
    loop {
        let parent = column.parent()?;
        if let Ok(strip) = parent.clone().downcast::<Strip>() {
            return Some((strip, column));
        }
        if parent.has_css_class(crate::panes::ROOT_CLASS) {
            return None;
        }
        column = parent;
    }
}

/// Each column of `strip` and where it is along it, in shares of the
/// whole strip, whether or not it has been laid out.
pub fn places(strip: &gtk::Widget) -> Vec<(gtk::Widget, f64, f64)> {
    let columns = children(strip);
    let shares: Vec<f64> = filling(columns.iter().map(width)).collect();
    let total: f64 = shares.iter().sum::<f64>().max(f64::EPSILON);
    let mut at = 0.0;
    columns
        .into_iter()
        .zip(shares)
        .map(|(column, share)| {
            let place = (column, at / total, share / total);
            at += share;
            place
        })
        .collect()
}

/// The next share `widget`'s window steps a column through after `share`,
/// back to the first after the last.
pub fn next_width(widget: &impl IsA<gtk::Widget>, share: f64) -> f64 {
    chosen(widget, |c| next_of(c.map_or(&WIDTHS[..], |(_, steps)| steps), share))
}

/// The next of `steps` after `share`, back to the first after the last.
fn next_of(steps: &[f64], share: f64) -> f64 {
    steps.iter().copied().find(|w| *w > share + 0.01).unwrap_or(steps[0])
}

/// Gives every column of `strip` the same share, so they fit in the tab.
pub fn equalize(strip: &Strip) {
    let n = children(strip.upcast_ref()).len().max(1);
    widen_all(strip, 1.0 / n as f64);
}

/// Gives every column of `strip` `share` of the tab.
pub fn widen_all(strip: &Strip, share: f64) {
    for column in children(strip.upcast_ref()) {
        WIDTH.set(&column, share.clamp(0.1, 1.0));
    }
    crate::events::look_soon();
    strip.queue_allocate();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_step_round() {
        assert_eq!(next_of(&WIDTHS, 1.0 / 3.0), 0.5);
        assert_eq!(next_of(&WIDTHS, 0.5), 2.0 / 3.0);
        assert_eq!(next_of(&WIDTHS, 1.0), 1.0 / 3.0);
        // a width dragged between the steps goes to the next one up
        assert_eq!(next_of(&WIDTHS, 0.4), 0.5);
    }

    #[test]
    fn wheel_clicks_go_a_column_along() {
        // four half-width columns, the last two showing at the end
        let (starts, furthest) = ([0.0, 500.0, 1000.0, 1500.0], 998.0);
        assert_eq!(column_start(&starts, 0.0, furthest, true), 500.0);
        assert_eq!(column_start(&starts, 500.0, furthest, true), 998.0);
        assert_eq!(column_start(&starts, 998.0, furthest, true), 998.0);
        assert_eq!(column_start(&starts, 998.0, furthest, false), 500.0);
        assert_eq!(column_start(&starts, 500.0, furthest, false), 0.0);
        assert_eq!(column_start(&starts, 0.0, furthest, false), 0.0);
        // scrolled to between them some other way, a click goes to the
        // next start in its direction, but not one it's almost at
        assert_eq!(column_start(&starts, 700.0, furthest, false), 500.0);
        assert_eq!(column_start(&starts, 490.0, furthest, true), 998.0);
        assert_eq!(column_start(&starts, 510.0, furthest, false), 0.0);
        // a start just short of the end is the end
        assert_eq!(column_start(&[0.0, 500.0, 990.0], 500.0, 1000.0, true), 1000.0);
        assert_eq!(column_start(&[0.0, 500.0, 990.0], 1000.0, 1000.0, false), 500.0);
        // nowhere to scroll
        assert_eq!(column_start(&[0.0], 0.0, 0.0, true), 0.0);
        assert_eq!(column_start(&[], 0.0, 0.0, false), 0.0);
    }

    #[test]
    fn columns_are_their_shares_wide() {
        // two halves fit with a gap between them, and no gutters
        assert_eq!(arrange(&[(0.5, 0), (0.5, 0)], 1000, PEEK, GAP, 0), (vec![(0, 499), (501, 499)], 1000, 0));
        // one alone fills the tab
        assert_eq!(arrange(&[(1.0, 0)], 1000, PEEK, 12, 0), (vec![(0, 1000)], 1000, 0));
        // two halves of a tab an odd number of pixels wide, with or without
        // the gap, fill it and no more, so it doesn't scroll
        for (width, gap) in [(1001, GAP), (1000, 3), (999, 4), (977, 12)] {
            let (spots, length, gutter) = arrange(&[(0.5, 0), (0.5, 0)], width, PEEK, gap, 0);
            assert_eq!((length, gutter), (width, 0), "{width} {gap}: {spots:?}");
        }
        let thirds = [(1.0 / 3.0, 0); 3];
        assert_eq!(arrange(&thirds, 1000, GUTTER, 4, 4).1, 992);
        // a third half doesn't, so the shares are of the tab without them
        let (spots, length, gutter) = arrange(&[(0.5, 0), (0.5, 0), (0.5, 0)], 1000, PEEK, GAP, 0);
        assert_eq!((spots, length, gutter), (vec![(0, 471), (473, 471), (946, 471)], 1417, PEEK));
        // a column narrower than it can be is as wide as it needs
        assert_eq!(arrange(&[(0.1, 300), (0.9, 0)], 1000, PEEK, GAP, 0).0[0], (0, 300));
        // with a gap around the panes, its sides have it too, and the
        // gutters are at least as wide
        assert_eq!(arrange(&[(0.5, 0), (0.5, 0)], 1000, GUTTER, 12, 12), (vec![(0, 482), (494, 482)], 976, 12));
        let (spots, length, gutter) = arrange(&[(0.5, 0), (0.5, 0), (0.5, 0)], 1000, GUTTER, 12, 12);
        assert_eq!((spots, length, gutter), (vec![(0, 482), (494, 482), (988, 482)], 1470, GUTTER));
        let (_, _, gutter) = arrange(&[(0.5, 0), (0.5, 0), (0.5, 0)], 1000, GUTTER, 24, 24);
        assert_eq!(gutter, 24);
    }

    #[test]
    fn a_gutters_marks_are_as_tall_as_what_they_show() {
        use crate::cue::{Cue, Need, Summary};
        let mut summary = Summary::default();
        assert_eq!(marks_height(&summary), 0.0);
        summary.add(Cue::Done, None);
        assert_eq!(marks_height(&summary), GUTTER_MARK);
        // a count under the second, and a "+1" for the rest
        summary.add(Cue::Blocked(Need::Question), None);
        summary.add(Cue::Done, None);
        summary.add(Cue::Working, None);
        assert_eq!(marks_height(&summary), 3.0 * GUTTER_MARK + (GUTTER_MARK - 2.0) + 2.0 * GUTTER_GAP);
    }

    #[test]
    fn columns_too_narrow_for_the_tab_widen_to_fill_it() {
        let (third, halves) = ((1.0 / 3.0, 0), [(0.5, 0), (0.5, 0)]);
        let filled = arrange(&halves, 1000, PEEK, GAP, 0);
        // one alone, or two of three across, fill it in halves
        assert_eq!(arrange(&[third], 1000, PEEK, 12, 0), (vec![(0, 1000)], 1000, 0));
        assert_eq!(arrange(&[third, third], 1000, PEEK, GAP, 0), filled);
        // three in thirds, and a fourth goes beyond
        assert_eq!(arrange(&[third; 3], 999, PEEK, 0, 0), (vec![(0, 333), (333, 333), (666, 333)], 999, 0));
        let (_, length, gutter) = arrange(&[third; 4], 1000, PEEK, GAP, 0);
        assert!(length > 1000 && gutter == PEEK, "{length} {gutter}");
        // each keeps its part of them
        assert_eq!(arrange(&[(0.25, 0), (0.5, 0)], 999, PEEK, 0, 0).0, vec![(0, 333), (333, 666)]);
        assert_eq!(filling([0.25, 0.5].into_iter()).collect::<Vec<_>>(), vec![1.0 / 3.0, 2.0 / 3.0]);
        assert_eq!(filling([0.5, 0.75].into_iter()).collect::<Vec<_>>(), vec![0.5, 0.75]);
    }

    #[test]
    fn new_columns_show_where_they_will_be() {
        let half = (0.5, 0);
        // beside a column alone: the tab's right half
        assert_eq!(landing(&[half, half], 1, 1000, PEEK, GAP, 0, 0.0), (501, 499));
        let third = (1.0 / 3.0, 0);
        assert_eq!(landing(&[third, third], 1, 1000, PEEK, GAP, 0, 0.0), (501, 499));
        // between two halves: where the second is now, which moves along
        assert_eq!(landing(&[half, half, half], 1, 1000, PEEK, GAP, 0, 0.0), (473, 471));
        // after the last: against the tab's right side, the strip scrolled
        assert_eq!(landing(&[half, half, half], 2, 1000, PEEK, GAP, 0, 0.0), (529, 471));
        // before the first, with the strip scrolled to its end
        assert_eq!(landing(&[half, half, half], 0, 1000, PEEK, GAP, 0, 471.0), (0, 471));
    }

    #[test]
    fn gaps_move_between_their_columns() {
        let (left, right) = ((500.0, 100.0), Some((500.0, 100.0)));
        assert_eq!(gap_shift(-100.0, left, right, 1000.0), -100.0);
        assert_eq!(gap_shift(120.0, left, right, 1000.0), 120.0);
        // neither column goes below its least
        assert_eq!(gap_shift(-450.0, left, right, 1000.0), -400.0);
        assert_eq!(gap_shift(450.0, left, right, 1000.0), 400.0);
        // after the last column, only it changes, up to all of the tab
        assert_eq!(gap_shift(600.0, left, None, 1000.0), 500.0);
        assert_eq!(gap_shift(-450.0, left, None, 1000.0), -400.0);
        // already below its least: it stays
        assert_eq!(gap_shift(50.0, (50.0, 100.0), Some((40.0, 100.0)), 1000.0), 0.0);
    }

    #[test]
    fn gutters_only_where_there_are_more_columns() {
        let (furthest, gutter) = (600.0, 28.0);
        // none at the start of the strip, where nothing's before it: the
        // one after is both
        assert_eq!(lead(0.0, furthest, gutter, 0.0), 0.0);
        // one each in between
        assert_eq!(lead(300.0, furthest, gutter, 0.0), gutter);
        assert_eq!(lead(2.0 * gutter, furthest, gutter, 0.0), gutter);
        // both before at its end
        assert_eq!(lead(furthest, furthest, gutter, 0.0), 2.0 * gutter);
        // with a gap around the panes, an edge keeps it
        assert_eq!(lead(0.0, furthest, gutter, 8.0), 8.0);
        assert_eq!(lead(300.0, furthest, gutter, 8.0), gutter);
        assert_eq!(lead(furthest, furthest, gutter, 8.0), 2.0 * gutter - 8.0);
        assert_eq!(lead(300.0, furthest, 12.0, 12.0), 12.0);
        assert_eq!(lead(0.0, 0.0, 12.0, 12.0), 12.0);
        // it grows as the strip scrolls, and what's on the strip never
        // goes the other way meanwhile
        let mut last = (0.0, 0.0);
        for step in 0..=600 {
            let offset = f64::from(step);
            let now = lead(offset, furthest, gutter, 0.0);
            assert!(now >= last.0 && now - last.0 <= 1.0, "{offset}: {now}");
            assert!(offset - now >= last.1, "{offset}");
            last = (now, offset - now);
        }
        // a strip that hardly scrolls, or doesn't, or has no gutters
        assert_eq!(lead(0.0, 10.0, gutter, 0.0), 0.0);
        assert_eq!(lead(10.0, 10.0, gutter, 0.0), 2.0 * gutter);
        assert_eq!(lead(0.0, 0.0, gutter, 0.0), 0.0);
        assert_eq!(lead(5.0, 100.0, 0.0, 0.0), 0.0);
    }
}
