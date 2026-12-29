//! A tab's root, which holds the tree of its panes (see `panes`). It draws
//! what the window's look adds around the pane with the focus that CSS
//! can't: a border running between two colors that follows the pane's
//! rounded corners, and a glow under it that dividers would cut off.
//!
//! While the look moves panes, a change that moves them, such as a split,
//! a close, a move or maximizing, has each glide from where it was to where
//! it is now, as a spring takes it (see `spring`): another change on the
//! way bends its path. The panes get their new places at once, so a
//! terminal's program hears of its new size once; the root draws pictures
//! of them in between, each at its own size and cut off at the edges of
//! where it has got to, what it showed fading into what it shows now.
//!
//! What makes a change says what it is (see `opened`, `lift`), rather than
//! the root telling from where the panes are. A new pane comes out of the
//! edge of the one it was split from, pushing what's in its way. A closed
//! one fades where it was as the others close over it. Those a maximized
//! pane hides stay where they were under it, and are there as it goes
//! back. A strip scrolling to a pane leaves its panes to the root to glide
//! along (see `Strip::scroll_to`). A stack's panes coming in front are left
//! to the stack (see `panes::stack`), and its tabs down a side or rows of
//! an accordion glide with the pane in front.
//!
//! It also marks where a pane dragged over one of its panes would land
//! (see `land`), the mark gliding from part to part.

use std::cell::{Cell, RefCell};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};

use crate::look::{self, Look};
use crate::panes::{self, Direction};
use crate::settings::BorderMotion;
use crate::spring::{self, Spring};
use crate::strip::Strip;

/// How long the focus's border takes to fade, and to glide from the pane
/// that had the focus to the one that has it, at full speed.
const RING_MS: u32 = 160;
const RING_GLIDE_MS: u32 = 200;
/// A pane that comes with no edge to come out of grows from this much of
/// its size.
const GROW_FROM: f32 = 0.92;
/// A closed pane has faded by this much of the time the others take to
/// settle.
const FADED_BY: f64 = 0.6;
/// Places nearer than this are the same.
const SLACK: f32 = 0.5;
/// How far from the place of a pane that opens the edge it comes out of
/// may be: the widest gap there is between panes, and a divider.
const REACH: f32 = look::MAX_GAPS as f32 + 4.0;
/// How far the shadow under the pane a change was to spreads, and how dark
/// it is as the pane sets off.
const SHADOW: f32 = 18.0;
const SHADOW_ALPHA: f32 = 0.45;
/// How long the mark of where a pane would land takes to get from one part
/// to another, and to show, at full speed.
const LAND_MS: u32 = 110;
const LAND_SHOWS_MS: u32 = 90;
/// The most a frame moves the panes on, in microseconds. One that takes
/// longer, as the first to draw them on their way may, leaves them no
/// further along.
pub const LONGEST_STEP: i64 = 40_000;
/// The most times the run of an edge of a pane's picture shows along
/// another's (see `edges`).
const MOST_REPEATS: f32 = 24.0;
/// How many frames what's told of a pane waits for it to be in the tab.
const TOLD_FOR: u8 = 8;
/// The most that's kept of what a tab out of sight is told.
const MOST_TOLD: usize = 16;
/// A window's corners, as CSS names them.
pub const WINDOW_CORNERS: [&str; 4] = ["top-left", "top-right", "bottom-left", "bottom-right"];

/// The CSS class of a pane in `corner` of its window (see
/// `Root::mark_window_corners`).
pub fn window_corner(corner: &str) -> String {
    format!("window-{corner}")
}

/// A pane where the root drew it last.
struct Seen {
    leaf: glib::WeakRef<gtk::Widget>,
    at: graphene::Rect,
}

/// What the root drew last: its panes' tree, all it drew in then (see
/// `Root::border_box`), and where the panes were.
pub struct Frame {
    node: gsk::RenderNode,
    bounds: graphene::Rect,
    panes: Vec<Seen>,
}

impl Frame {
    /// Puts it in the coordinates of a root whose `border_box` is `bounds`:
    /// they start inside its padding, and a tab that scrolls sideways has
    /// none at its sides. How far that moved it, or none when the root has
    /// another size now.
    fn put_in(&mut self, bounds: &graphene::Rect) -> Option<(f32, f32)> {
        if resized(&self.bounds, bounds) {
            return None;
        }
        let by = (bounds.x() - self.bounds.x(), bounds.y() - self.bounds.y());
        if by != (0.0, 0.0) {
            self.node = moved_by(&self.node, by);
            self.bounds = *bounds;
            for seen in &mut self.panes {
                seen.at = seen.at.offset_r(by.0, by.1);
            }
        }
        Some(by)
    }
}

/// `node`, drawn that far from where it was.
fn moved_by(node: &gsk::RenderNode, (x, y): (f32, f32)) -> gsk::RenderNode {
    gsk::TransformNode::new(node, Some(&gsk::Transform::new().translate(&graphene::Point::new(x, y)))).upcast()
}

/// What a change to the tab is, from what makes it.
pub enum Told {
    /// `new`, a pane or a stack of them, is split from `from`, to its
    /// `side`. It waits `waits` more frames for `new` to be in the tab.
    Opened { new: glib::WeakRef<gtk::Widget>, from: glib::WeakRef<gtk::Widget>, side: Direction, waits: u8 },
    /// The change is to this pane: it moves, or is maximized or put back.
    Lifted(glib::WeakRef<gtk::Widget>),
}

/// The side of where a pane coming out of an edge has got to that what it
/// shows keeps to: its left or top, or its right or bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ride {
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Motion {
    /// It was in the tab and still is, elsewhere.
    Stays,
    /// It came, out of an edge, or growing where it is.
    Comes(Option<Ride>),
    /// It went: closed, or to another tab.
    Goes,
    /// It's in the tab still, out of sight: under a maximized pane, or
    /// behind another of its stack.
    Hidden,
}

/// What a pane showed as it set off: the part of the tree it was.
struct Picture {
    node: gsk::RenderNode,
    part: graphene::Rect,
}

impl Picture {
    fn of(last: &Frame, part: &graphene::Rect) -> Picture {
        Picture { node: last.node.clone(), part: *part }
    }
}

/// A pane on its way.
pub struct Moving {
    leaf: glib::WeakRef<gtk::Widget>,
    motion: Motion,
    /// Where it has got to: its left, top, width and height.
    at: [Spring; 4],
    /// Where it's headed: its place when it was drawn last.
    to: graphene::Rect,
    picture: Option<Picture>,
    /// When it set off, by the root's clock.
    since: i64,
}

impl Moving {
    fn new(
        leaf: Option<&gtk::Widget>,
        motion: Motion,
        from: &graphene::Rect,
        to: &graphene::Rect,
        picture: Option<Picture>,
        since: i64,
    ) -> Moving {
        let leaf = leaf.map_or_else(glib::WeakRef::new, |leaf| leaf.downgrade());
        Moving { leaf, motion, at: sides(from).map(Spring::at), to: *to, picture, since }
    }

    /// Puts it that far from where it was, as `Frame::put_in` does.
    fn put_by(&mut self, by: (f32, f32)) {
        self.at[0].at += f64::from(by.0);
        self.at[1].at += f64::from(by.1);
        self.to = self.to.offset_r(by.0, by.1);
        if let Some(picture) = &mut self.picture {
            picture.node = moved_by(&picture.node, by);
            picture.part = picture.part.offset_r(by.0, by.1);
        }
    }

    fn rect(&self) -> graphene::Rect {
        let [x, y, width, height] = self.at.map(|side| side.at as f32);
        graphene::Rect::new(x, y, width.max(0.0), height.max(0.0))
    }

    fn glides(&self) -> bool {
        matches!(self.motion, Motion::Stays | Motion::Comes(_))
    }

    fn is(&self, leaf: &gtk::Widget) -> bool {
        self.leaf.upgrade().as_ref() == Some(leaf)
    }

    fn step(&mut self, rate: f64, seconds: f64) {
        if !self.glides() {
            return;
        }
        for (side, to) in self.at.iter_mut().zip(sides(&self.to)) {
            side.step(to, rate, seconds);
        }
    }

    /// Whether it's where it was going at `now`: one that glides, still in
    /// its place, and one that went, faded.
    fn there(&self, rate: f64, settle: f64, now: i64) -> bool {
        let gone = seconds(now - self.since);
        match self.motion {
            Motion::Stays | Motion::Comes(_) => {
                spring::progress(rate, gone) > 0.99
                    && self.at.iter().zip(sides(&self.to)).all(|(side, to)| side.rests(to))
            }
            Motion::Goes => gone >= settle * FADED_BY,
            Motion::Hidden => false,
        }
    }
}

/// Where a pane dragged over the tab would land, which the root marks.
pub struct Landing {
    /// The content of the pane it's over, and the part of that marked.
    over: glib::WeakRef<gtk::Widget>,
    part: graphene::Rect,
    /// Where in the root the mark is headed, and where it was drawn last.
    to: Option<graphene::Rect>,
    drawn: Option<graphene::Rect>,
    /// Where it set off from and when, and when it showed first.
    from: graphene::Rect,
    since: i64,
    shown: Option<i64>,
    /// How long it takes to get there, and to show, in microseconds.
    takes: i64,
    shows: i64,
    /// The drag has left `over`: gone with the next frame, unless it's
    /// over another pane by then.
    left: bool,
}

impl Landing {
    /// Whether it's drawn somewhere else, or not at all, a frame on from
    /// `now`.
    fn moves(&self, now: i64) -> bool {
        self.left
            || self.to.is_none()
            || now - self.since < self.takes
            || self.shown.is_none_or(|shown| now - shown < self.shows)
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Root {
        pub last: RefCell<Option<Frame>>,
        pub moving: RefCell<Vec<Moving>>,
        /// What the changes since the last frame are.
        pub told: RefCell<Vec<Told>>,
        /// The pane the change was to, drawn over the others on their way.
        pub lifted: RefCell<Option<glib::WeakRef<gtk::Widget>>>,
        /// The rate of the panes' springs, and how long they take to
        /// settle, in seconds.
        pub rate: Cell<f64>,
        pub settle: Cell<f64>,
        /// How long what's on its way has been moved on for, in all, in
        /// microseconds: the root's clock, which runs while anything
        /// moves. And when it ran last, by the frame clock.
        pub clock: Cell<i64>,
        pub stepped: Cell<i64>,
        /// Moves them on with each frame, while anything is on its way.
        pub tick: RefCell<Option<gtk::TickCallbackId>>,
        /// The pane the focus's border was drawn around last, and where.
        pub ring: RefCell<Option<(glib::WeakRef<gtk::Widget>, graphene::Rect)>>,
        /// Where the border was before the focus moved, while it fades out
        /// there, and how far it has.
        pub ring_from: RefCell<Option<(glib::WeakRef<gtk::Widget>, graphene::Rect)>>,
        pub ring_progress: Cell<f64>,
        pub ring_animation: RefCell<Option<adw::TimedAnimation>>,
        pub landing: RefCell<Option<Landing>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Root {
        const NAME: &'static str = "InsulrPaneRoot";
        type Type = super::Root;
        type ParentType = gtk::Box;
    }

    impl ObjectImpl for Root {
        fn dispose(&self) {
            self.stop();
        }
    }

    impl WidgetImpl for Root {
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let look = look::of(&*obj);
            obj.mark_window_corners(&look);
            let glides = look.panes && look::animates(&*obj);
            // Taken whether or not it glides, so that neither waits for a
            // frame that does.
            let scrolled = obj.strip().is_some_and(|strip| strip.take_jumped());
            let told = self.told.take();
            if !glides && !look.rings() && self.landing.borrow().is_none() {
                self.stop();
                self.parent_snapshot(snapshot);
                return;
            }
            let own = gtk::Snapshot::new();
            self.parent_snapshot(&own);
            let Some(node) = own.to_node() else {
                self.last.take();
                return;
            };
            let bounds = obj.border_box();
            let time = self.clock.get();
            let panes = obj.panes_now();
            let focused = panes.iter().find(|(leaf, _)| leaf.has_css_class("active")).map(|(leaf, _)| leaf.clone());
            let sight = obj.sight(focused.as_ref().or(panes.first().map(|(leaf, _)| leaf)));
            if glides {
                obj.notice(&look, &bounds, &panes, told, scrolled, time);
            } else {
                self.halt();
            }
            snapshot.push_clip(&bounds);
            // The panes first, for where the one with the focus is drawn.
            let still = self.moving.borrow().is_empty();
            let content = if still {
                Some(node.clone())
            } else {
                let moving = gtk::Snapshot::new();
                obj.draw_moving(&moving, &node, &panes, &look, &sight, focused.as_ref(), time);
                moving.to_node()
            };
            let active = panes.iter().find(|(leaf, _)| Some(leaf) == focused.as_ref()).map(|(leaf, at)| {
                let drawn = self.drawn_at(leaf).unwrap_or(*at);
                (leaf.clone(), obj.pane_within(leaf, &drawn))
            });
            if look.glow > 0
                && let Some((_, at)) = &active
            {
                in_sight(snapshot, &sight, |snapshot| glow(snapshot, at, &look));
            }
            if let Some(content) = content {
                snapshot.append_node(&content);
            }
            obj.draw_ring(snapshot, &look, active, &panes, &sight);
            obj.draw_landing(snapshot, &look, time);
            snapshot.pop();
            *self.last.borrow_mut() = glides.then(|| Frame {
                node,
                bounds,
                panes: panes.into_iter().map(|(leaf, at)| Seen { leaf: leaf.downgrade(), at }).collect(),
            });
        }

        fn unmap(&self) {
            // What it showed before is no place to glide from once it's
            // back.
            self.stop();
            self.parent_unmap();
        }
    }

    impl BoxImpl for Root {}

    impl Root {
        pub fn stop(&self) {
            for animation in [self.ring_animation.take()].into_iter().flatten() {
                animation.pause();
            }
            if let Some(tick) = self.tick.take() {
                tick.remove();
            }
            self.halt();
            self.last.take();
            self.ring.take();
            self.ring_from.take();
            self.landing.take();
        }

        /// Has the panes on their way be where they're going.
        pub fn halt(&self) {
            self.moving.borrow_mut().clear();
            self.lifted.take();
        }

        /// Where `leaf` has got to, while it's on its way.
        pub fn drawn_at(&self, leaf: &gtk::Widget) -> Option<graphene::Rect> {
            let moving = self.moving.borrow();
            moving.iter().find(|m| m.glides() && m.is(leaf)).map(Moving::rect)
        }
    }
}

glib::wrapper! {
    pub struct Root(ObjectSubclass<imp::Root>)
        @extends gtk::Box, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget, gtk::Orientable;
}

impl Default for Root {
    fn default() -> Self {
        glib::Object::builder()
            .property("hexpand", true)
            .property("vexpand", true)
            .property("layout-manager", crate::room::TabLayout::default())
            .build()
    }
}

/// Draws the roots of `window`'s tabs again, for a look it has now.
pub fn redraw(window: &impl IsA<gtk::Window>) {
    fn walk(w: &gtk::Widget) {
        if w.is::<Root>() {
            w.queue_draw();
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            walk(&c);
            child = c.next_sibling();
        }
    }
    walk(window.as_ref().upcast_ref::<gtk::Widget>());
}

/// The root that holds `widget`.
fn holding(widget: &gtk::Widget) -> Option<Root> {
    widget.ancestor(Root::static_type()).and_downcast()
}

/// Whether the tab `widget` is in glides its panes to where they are, as it
/// does those its strip scrolls along (see `Strip::scroll_to`).
pub fn glides(widget: &impl IsA<gtk::Widget>) -> bool {
    let widget = widget.as_ref();
    widget.is_mapped() && holding(widget).is_some() && look::of(widget).panes && look::animates(widget)
}

/// Whether panes are on their way in a tab of `window` that shows.
#[cfg(feature = "capture")]
pub fn moving(window: &impl IsA<gtk::Window>) -> bool {
    fn walk(widget: &gtk::Widget) -> bool {
        if widget.downcast_ref::<Root>().is_some_and(|root| root.is_mapped() && root.imp().tick.borrow().is_some()) {
            return true;
        }
        std::iter::successors(widget.first_child(), |w| w.next_sibling()).any(|w| walk(&w))
    }
    walk(window.as_ref().upcast_ref::<gtk::Widget>())
}

/// Has the tab whose root is `root` show its panes where the next frame
/// finds them, none gliding there, opening or fading: they moved to
/// where another Insulr has them, which nobody here did.
pub fn still(root: &gtk::Widget) {
    if let Some(root) = root.downcast_ref::<Root>() {
        root.imp().stop();
    }
}

/// Says that `new`, a pane or a stack of them, is being split from `from`,
/// to its `side`: it comes out of that edge of `from`.
pub fn opened(new: &gtk::Widget, from: &gtk::Widget, side: Direction) {
    tell(from, Told::Opened { new: new.downgrade(), from: from.downgrade(), side, waits: TOLD_FOR });
}

/// Says that the change being made to `leaf`'s tab is to `leaf`: it's drawn
/// over the others on their way.
pub fn lift(leaf: &gtk::Widget) {
    tell(leaf, Told::Lifted(leaf.downgrade()));
}

fn tell(pane: &gtk::Widget, told: Told) {
    let Some(root) = holding(pane) else { return };
    let mut all = root.imp().told.borrow_mut();
    if all.len() >= MOST_TOLD {
        all.remove(0);
    }
    all.push(told);
}

/// Marks `part` of `over`, a pane's content, as where the pane dragged
/// over it would land. The mark glides there from where it was, in this
/// pane or another of the tab. False while the tab doesn't animate, and
/// the pane marks it itself.
pub fn land(over: &gtk::Widget, part: graphene::Rect) -> bool {
    let Some(root) = holding(over).filter(look::animates) else { return false };
    let look = look::of(&root);
    {
        let mut landing = root.imp().landing.borrow_mut();
        let was = landing.take();
        let there = was.as_ref().is_some_and(|was| was.over.upgrade().as_ref() == Some(over) && same(&was.part, &part));
        *landing = Some(match was {
            Some(was) if there => Landing { left: false, ..was },
            was => Landing {
                over: over.downgrade(),
                part,
                to: None,
                drawn: was.as_ref().and_then(|was| was.drawn),
                from: part,
                since: 0,
                shown: was.and_then(|was| was.shown),
                takes: i64::from(look.duration(LAND_MS)) * 1000,
                shows: i64::from(look.duration(LAND_SHOWS_MS)) * 1000,
                left: false,
            },
        });
    }
    root.run();
    root.queue_draw();
    true
}

/// Takes away the mark `land` put over `over`.
pub fn unland(over: &gtk::Widget) {
    let Some(root) = holding(over) else { return };
    if let Some(landing) = root.imp().landing.borrow_mut().as_mut()
        && landing.over.upgrade().as_ref() == Some(over)
    {
        landing.left = true;
    }
    root.queue_draw();
}

impl Root {
    /// All it draws in, its padding too: the gap around its panes, which
    /// the focus's glow goes into. Its own coordinates start inside that.
    fn border_box(&self) -> graphene::Rect {
        self.compute_bounds(self)
            .unwrap_or_else(|| graphene::Rect::new(0.0, 0.0, self.width() as f32, self.height() as f32))
    }

    /// Marks each pane it shows that's in a corner of its window, as near
    /// as the gap around the panes lets it be, with that corner (see
    /// `WINDOW_CORNERS`), for it to be as round there as the window, whose
    /// rounding would cut off its border otherwise.
    fn mark_window_corners(&self, look: &Look) {
        let Some(window) = self.root().and_downcast::<gtk::Window>() else { return };
        let (width, height) = (window.width() as f32, window.height() as f32);
        let near = look.gaps as f32 + 1.0;
        let starts = |at: f32| (-1.0..=near).contains(&at);
        let ends = |at: f32, extent: f32| (extent - near..=extent + 1.0).contains(&at);
        for leaf in panes::drawn_leaves(self.upcast_ref()) {
            let corners = leaf.compute_bounds(&window).map_or([false; 4], |at| {
                let (left, top) = (starts(at.x()), starts(at.y()));
                let (right, bottom) = (ends(at.x() + at.width(), width), ends(at.y() + at.height(), height));
                [top && left, top && right, bottom && left, bottom && right]
            });
            for (corner, at) in WINDOW_CORNERS.into_iter().zip(corners) {
                let class = window_corner(corner);
                if leaf.has_css_class(&class) != at {
                    if at { leaf.add_css_class(&class) } else { leaf.remove_css_class(&class) }
                }
            }
        }
    }

    /// The panes in sight, and where they are in it: of a pane in a stack,
    /// the whole stack, whose tabs down a side or rows of an accordion go
    /// where the pane in front goes.
    fn panes_now(&self) -> Vec<(gtk::Widget, graphene::Rect)> {
        panes::drawn_leaves(self.upcast_ref())
            .into_iter()
            .filter_map(|leaf| {
                let at = panes::place_of(&leaf).compute_bounds(self)?;
                Some((leaf, at))
            })
            .collect()
    }

    /// Where the pane `leaf` is while its place (see `panes_now`) is at
    /// `place`: as far in from each of its edges as it is now, as a stack's
    /// tabs keep their size.
    fn pane_within(&self, leaf: &gtk::Widget, place: &graphene::Rect) -> graphene::Rect {
        let (Some(outer), Some(inner)) = (panes::place_of(leaf).compute_bounds(self), leaf.compute_bounds(self)) else {
            return *place;
        };
        let (left, top) = (inner.x() - outer.x(), inner.y() - outer.y());
        let right = outer.x() + outer.width() - inner.x() - inner.width();
        let bottom = outer.y() + outer.height() - inner.y() - inner.height();
        graphene::Rect::new(
            place.x() + left,
            place.y() + top,
            (place.width() - left - right).max(0.0),
            (place.height() - top - bottom).max(0.0),
        )
    }

    /// Whether the pane `leaf` is all of where it's drawn, its border round
    /// the edges of that: not in a stack with tabs down a side or the rows
    /// of an accordion.
    fn fills_place(&self, leaf: &gtk::Widget) -> bool {
        let place = panes::place_of(leaf);
        place == *leaf
            || place
                .compute_bounds(self)
                .zip(leaf.compute_bounds(self))
                .is_some_and(|(outer, inner)| same(&outer, &inner))
    }

    /// The strip its panes are on, in a tab that scrolls sideways.
    fn strip(&self) -> Option<Strip> {
        self.first_child().and_downcast()
    }

    /// Sets the panes off from where they were drawn last, when they're
    /// somewhere else now and nothing being dragged has moved them there:
    /// as `told` says of those it's told of, with `scrolled` those a strip
    /// scrolled along too, and at `time` by the root's clock.
    fn notice(
        &self,
        look: &Look,
        bounds: &graphene::Rect,
        now: &[(gtk::Widget, graphene::Rect)],
        told: Vec<Told>,
        scrolled: bool,
        time: i64,
    ) {
        let imp = self.imp();
        let by = match imp.last.borrow_mut().as_mut() {
            Some(last) => last.put_in(bounds),
            None => return,
        };
        // The window or its sidebars changed size: the panes follow.
        let Some(by) = by else {
            imp.halt();
            return;
        };
        if by != (0.0, 0.0) {
            imp.moving.borrow_mut().iter_mut().for_each(|m| m.put_by(by));
        }
        let kept = imp.last.borrow();
        let Some(last) = kept.as_ref() else { return };
        let before: Vec<(gtk::Widget, graphene::Rect)> =
            last.panes.iter().filter_map(|seen| Some((seen.leaf.upgrade()?, seen.at))).collect();
        // Closed panes, gone with their widgets.
        let closed: Vec<graphene::Rect> =
            last.panes.iter().filter(|seen| seen.leaf.upgrade().is_none()).map(|seen| seen.at).collect();
        if (closed.is_empty() && !moved(&before, now, scrolled)) || button_held(self.upcast_ref()) {
            drop(kept);
            self.wait(told, now);
            return;
        }
        let opened = |leaf: &gtk::Widget| {
            told.iter().find_map(|told| match told {
                Told::Opened { new, from, side, .. } if new.upgrade().is_some_and(|new| is_of(leaf, &new)) => {
                    Some((from.upgrade(), *side))
                }
                _ => None,
            })
        };
        let was = |leaf: &gtk::Widget| before.iter().find(|(b, _)| b == leaf).map(|(_, at)| *at);
        let here = |leaf: &gtk::Widget| now.iter().any(|(n, _)| n == leaf);
        let mut on_their_way = std::mem::take(&mut *imp.moving.borrow_mut());
        let mut carried = |leaf: &gtk::Widget| {
            let at = on_their_way.iter().position(|m| m.is(leaf))?;
            Some(on_their_way.swap_remove(at))
        };
        let mut moving = Vec::new();
        for (leaf, at) in now {
            match (was(leaf), carried(leaf).filter(Moving::glides)) {
                // On its way already: on from where it has got to, as fast
                // as it was going.
                (Some(was), Some(mut m)) => {
                    if m.motion == Motion::Stays && resized(&was, at) {
                        m.picture = Some(Picture::of(last, &was));
                        m.since = time;
                    }
                    m.to = *at;
                    moving.push(m);
                }
                (Some(was), None) => {
                    if !same(&was, at) {
                        let picture = Some(Picture::of(last, &was));
                        moving.push(Moving::new(Some(leaf), Motion::Stays, &was, at, picture, time));
                    }
                }
                // One that opens comes out of the edge of the pane it was
                // split from. Any other was hidden, and is where it is at
                // once, under what's on its way.
                (None, _) => {
                    let Some((from, side)) = opened(leaf) else { continue };
                    let source = from.and_then(|from| {
                        before.iter().find(|(b, _)| *b == from || panes::same_stack(b, &from)).map(|(_, at)| *at)
                    });
                    let (set_off, ride) = match source.and_then(|source| sliver(&source, at, side)) {
                        Some((set_off, ride)) => (set_off, Some(ride)),
                        None => (*at, None),
                    };
                    moving.push(Moving::new(Some(leaf), Motion::Comes(ride), &set_off, at, None, time));
                }
            }
        }
        for (leaf, was) in &before {
            if here(leaf) {
                continue;
            }
            let from = carried(leaf).map_or(*was, |m| m.rect());
            // Hidden by another pane, it stays where it was under what
            // moves over it. Gone to a tab out of sight, it fades as one
            // closed. One lent to a preview shows there.
            let motion = match leaf.is_ancestor(self) {
                true => Motion::Hidden,
                false if !leaf.is_drawable() => Motion::Goes,
                false => continue,
            };
            moving.push(Moving::new(Some(leaf), motion, &from, &from, Some(Picture::of(last, was)), time));
        }
        for was in &closed {
            moving.push(Moving::new(None, Motion::Goes, was, was, Some(Picture::of(last, was)), time));
        }
        // What went before and hasn't faded, and what's hidden still.
        moving.extend(on_their_way.into_iter().filter(|m| match m.motion {
            Motion::Goes => true,
            Motion::Hidden => m.leaf.upgrade().is_some_and(|leaf| !here(&leaf)),
            Motion::Stays | Motion::Comes(_) => false,
        }));
        drop(kept);
        // Nothing moves over what's hidden.
        if !moving.iter().any(Moving::glides) {
            moving.retain(|m| m.motion != Motion::Hidden);
        }
        let lifted = told.iter().rev().find_map(|told| match told {
            Told::Lifted(leaf) => leaf.upgrade(),
            Told::Opened { new, .. } => new.upgrade(),
        });
        *imp.lifted.borrow_mut() = lifted.map(|leaf| leaf.downgrade());
        let moves = !moving.is_empty();
        *imp.moving.borrow_mut() = moving;
        self.wait(told, now);
        if moves {
            let settle = look.duration(spring::SETTLE_MS);
            imp.rate.set(spring::rate(settle));
            imp.settle.set(f64::from(settle) / 1000.0);
            self.run();
        }
    }

    /// Keeps what's told of a pane that isn't among `now` yet for the frame
    /// it is.
    fn wait(&self, told: Vec<Told>, now: &[(gtk::Widget, graphene::Rect)]) {
        let waiting = told.into_iter().filter_map(|told| match told {
            Told::Opened { new, from, side, waits } if waits > 0 => {
                let pane = new.upgrade()?;
                let shown = now.iter().any(|(leaf, _)| is_of(leaf, &pane));
                (!shown).then_some(Told::Opened { new, from, side, waits: waits - 1 })
            }
            _ => None,
        });
        self.imp().told.borrow_mut().extend(waiting);
    }

    /// Moves what's on its way on with each frame, until nothing is.
    fn run(&self) {
        let imp = self.imp();
        if imp.tick.borrow().is_some() {
            return;
        }
        imp.stepped.set(self.frame_clock().map_or(0, |clock| clock.frame_time()));
        let tick = self.add_tick_callback(|root, clock| {
            if root.step(clock.frame_time()) {
                return glib::ControlFlow::Continue;
            }
            root.imp().tick.take();
            glib::ControlFlow::Break
        });
        *imp.tick.borrow_mut() = Some(tick);
    }

    /// Moves what's on its way on to `frame`, by the frame clock. False
    /// once nothing has further to go.
    fn step(&self, frame: i64) -> bool {
        let imp = self.imp();
        let gone = (frame - imp.stepped.replace(frame)).clamp(0, LONGEST_STEP);
        let now = imp.clock.get() + gone;
        imp.clock.set(now);
        let gone = seconds(gone);
        let (rate, settle) = (imp.rate.get(), imp.settle.get());
        let moves = {
            let mut moving = imp.moving.borrow_mut();
            for m in moving.iter_mut() {
                m.step(rate, gone);
            }
            moving.retain(|m| !m.there(rate, settle, now));
            if !moving.iter().any(Moving::glides) {
                moving.retain(|m| m.motion != Motion::Hidden);
            }
            !moving.is_empty()
        };
        if !moves {
            imp.lifted.take();
        }
        let lands = imp.landing.borrow().as_ref().is_some_and(|landing| landing.moves(now));
        self.queue_draw();
        moves || lands
    }

    /// The tree `node` with the panes on their way drawn where they've got
    /// to rather than where they are: under it what went and what's hidden,
    /// and over it those that glide, the one the change was to last, or
    /// else the one with the focus. Each hides what's under it, as it does
    /// in its place: a pane's header and its background may be
    /// see-through, and what's behind the tab shows through them, not
    /// another pane.
    #[allow(clippy::too_many_arguments)]
    fn draw_moving(
        &self,
        snapshot: &gtk::Snapshot,
        node: &gsk::RenderNode,
        now: &[(gtk::Widget, graphene::Rect)],
        look: &Look,
        sight: &[(graphene::Rect, f32)],
        focused: Option<&gtk::Widget>,
        time: i64,
    ) {
        let imp = self.imp();
        let (rate, settle) = (imp.rate.get(), imp.settle.get().max(0.001));
        let lifted = imp.lifted.borrow().as_ref().and_then(|leaf| leaf.upgrade());
        let pixels = Pixels::of(self.upcast_ref());
        let mut moving = imp.moving.borrow_mut();
        let place = |m: &Moving| {
            let leaf = m.leaf.upgrade().filter(|_| m.glides())?;
            now.iter().find(|(n, _)| *n == leaf).map(|(_, at)| *at)
        };
        for m in moving.iter_mut() {
            if let Some(to) = place(m) {
                m.to = to;
            }
        }
        let over = |m: &Moving| {
            let Some(leaf) = m.leaf.upgrade() else { return 0 };
            match &lifted {
                Some(lifted) if is_of(&leaf, lifted) => 2,
                _ if focused == Some(&leaf) => 1,
                _ => 0,
            }
        };
        let mut gliding: Vec<&Moving> = moving.iter().filter(|m| place(m).is_some()).collect();
        gliding.sort_by_key(|m| over(m));
        let ats: Vec<graphene::Rect> = gliding.iter().map(|m| m.rect()).collect();
        let full = sight.first().map_or_else(graphene::Rect::zero, |(area, _)| *area);
        // What went and what's hidden, where nothing on its way is over
        // it yet.
        without(snapshot, &ats, |snapshot| {
            in_sight(snapshot, sight, |snapshot| {
                for m in moving.iter().filter(|m| !m.glides()) {
                    let Some(picture) = &m.picture else { continue };
                    let at = m.rect();
                    let faded = match m.motion {
                        Motion::Goes => (seconds(time - m.since) / (settle * FADED_BY)).clamp(0.0, 1.0),
                        _ => 0.0,
                    };
                    snapshot.push_opacity(1.0 - faded);
                    snapshot.push_clip(&at);
                    part_at(snapshot, &picture.node, &picture.part, at.x(), at.y());
                    snapshot.pop();
                    snapshot.pop();
                }
            });
        });
        // The tree, but for where the panes on their way are and will be.
        let theirs: Vec<graphene::Rect> = gliding.iter().map(|m| m.to).chain(ats.iter().copied()).collect();
        without(snapshot, &theirs, |snapshot| snapshot.append_node(node));
        for (i, m) in gliding.iter().enumerate() {
            let (at, to) = (ats[i], m.to);
            let p = spring::progress(rate, seconds(time - m.since)) as f32;
            // Those drawn after it that are over it.
            let above: Vec<graphene::Rect> = ats[i + 1..].iter().filter(|other| overlap(&at, other)).copied().collect();
            let draw = |snapshot: &gtk::Snapshot| {
                if m.motion == Motion::Comes(None) {
                    snapshot.push_opacity(f64::from(p));
                    draw_part(snapshot, node, &to, &scaled(&to, GROW_FROM + (1.0 - GROW_FROM) * p));
                    snapshot.pop();
                    return;
                }
                if at.width() < 0.5 || at.height() < 0.5 {
                    return;
                }
                if over(m) == 2 {
                    shadow(snapshot, &at, look, 1.0 - p);
                }
                snapshot.push_clip(&at);
                match (m.motion, &m.picture) {
                    // What it shows comes along with the side that moves.
                    (Motion::Comes(Some(Ride::End)), _) => {
                        let (x, y) = (at.x() + at.width() - to.width(), at.y() + at.height() - to.height());
                        part_at(snapshot, node, &to, x, y);
                    }
                    (Motion::Stays, Some(picture)) if resized(&picture.part, &to) => {
                        let edged = m.leaf.upgrade().is_some_and(|leaf| self.fills_place(&leaf));
                        fade(snapshot, picture, node, &to, &at, p, look, edged, &pixels);
                    }
                    // Headed where not all of it is in sight, as off the
                    // end of a strip: the rest of it as it showed where it
                    // was.
                    (Motion::Stays, Some(picture)) if shown(&to, &full) < 0.999 => {
                        let seen: Vec<graphene::Rect> = to
                            .intersection(&full)
                            .map(|seen| pixels.whole(&seen.offset_r(at.x() - to.x(), at.y() - to.y())))
                            .into_iter()
                            .collect();
                        without(snapshot, &seen, |snapshot| {
                            part_at(snapshot, &picture.node, &picture.part, at.x(), at.y());
                        });
                        for seen in &seen {
                            snapshot.push_clip(seen);
                            part_at(snapshot, node, &to, at.x(), at.y());
                            snapshot.pop();
                        }
                    }
                    _ => part_at(snapshot, node, &to, at.x(), at.y()),
                }
                snapshot.pop();
            };
            without(snapshot, &above, |snapshot| in_sight(snapshot, sight, draw));
        }
    }

    /// The focus's border, around `active` where it's drawn, while it runs
    /// between colors or the look moves it. As the focus moves it glides
    /// from where it was to `active`, or fades out there as it fades in
    /// on `active`, as the look has it, but not while panes come or go: a
    /// pane opening or closing shows where the focus went by itself. A
    /// pane whose output or agent colors its border keeps its own.
    fn draw_ring(
        &self,
        snapshot: &gtk::Snapshot,
        look: &Look,
        active: Option<(gtk::Widget, graphene::Rect)>,
        now: &[(gtk::Widget, graphene::Rect)],
        sight: &[(graphene::Rect, f32)],
    ) {
        let imp = self.imp();
        if !look.draws_border() {
            imp.ring.take();
            return;
        }
        // The pane's own border's color, as style.css has it, without a
        // gradient.
        let (start, end) = look.gradient.unwrap_or_else(|| {
            let mut accent = look.accent;
            accent.set_alpha(0.92);
            (accent, accent)
        });
        let before = imp.ring.replace(active.as_ref().map(|(leaf, at)| (leaf.downgrade(), *at)));
        let moved = match (&before, &active) {
            (Some((was, _)), Some((leaf, _))) => was.upgrade().as_ref() != Some(leaf),
            _ => false,
        };
        if moved {
            if let Some(animation) = imp.ring_animation.take() {
                animation.pause();
            }
            imp.ring_from.take();
            let coming_or_going =
                imp.moving.borrow().iter().any(|m| matches!(m.motion, Motion::Comes(_) | Motion::Goes));
            if look.motion != BorderMotion::Jumps && look::animates(self) && !coming_or_going {
                *imp.ring_from.borrow_mut() = before;
                imp.ring_progress.set(0.0);
                let takes = if look.motion == BorderMotion::Glides { RING_GLIDE_MS } else { RING_MS };
                let (weak, duration) = (self.downgrade(), look.duration(takes));
                glib::idle_add_local_once(move || {
                    if let Some(root) = weak.upgrade() {
                        root.fade_ring(duration);
                    }
                });
            }
        }
        let p = imp.ring_progress.get();
        // Out where the pane that had the focus is now, as a strip
        // scrolling to the one that has it moves it along.
        let from = imp.ring_from.borrow_mut().as_mut().map(|(leaf, at)| {
            if let Some((leaf, now_at)) = leaf.upgrade().and_then(|leaf| now.iter().find(|(n, _)| *n == leaf)) {
                *at = self.pane_within(leaf, &imp.drawn_at(leaf).unwrap_or(*now_at));
            }
            *at
        });
        let to = active.as_ref();
        in_sight(snapshot, sight, |snapshot| match (&from, &active) {
            (Some(from), Some((_, at))) if look.motion == BorderMotion::Glides => {
                ring(snapshot, &lerp(from, at, p as f32), look, start, end, 1.0);
            }
            _ => {
                if let Some(from) = &from {
                    ring(snapshot, from, look, start, end, 1.0 - p);
                }
                if let Some((_, at)) = to {
                    ring(snapshot, at, look, start, end, if from.is_some() { p } else { 1.0 });
                }
            }
        });
    }

    /// The mark of where a dragged pane would land (see `land`), on its
    /// way from where it was drawn last to where it is now, at `time` by
    /// the root's clock.
    fn draw_landing(&self, snapshot: &gtk::Snapshot, look: &Look, time: i64) {
        let mut kept = self.imp().landing.borrow_mut();
        let place = kept.as_ref().filter(|landing| !landing.left).and_then(|landing| {
            // By how it's drawn, which can be smaller (see `room`).
            Some(landing.over.upgrade()?.compute_transform(self)?.transform_bounds(&landing.part))
        });
        let (Some(landing), Some(to)) = (kept.as_mut(), place) else {
            kept.take();
            return;
        };
        if landing.to.is_none_or(|was| !same(&was, &to)) {
            landing.from = landing.drawn.unwrap_or(to);
            landing.to = Some(to);
            landing.since = time;
        }
        let shown = *landing.shown.get_or_insert(time);
        let part = |since: i64, takes: i64| ((time - since) as f32 / takes.max(1) as f32).clamp(0.0, 1.0);
        let along = 1.0 - (1.0 - part(landing.since, landing.takes)).powi(3);
        let at = lerp(&landing.from, &to, along);
        landing.drawn = Some(at);
        let strength = part(shown, landing.shows);
        let color =
            |alpha: f32| gdk::RGBA::new(look.accent.red(), look.accent.green(), look.accent.blue(), alpha * strength);
        snapshot.append_color(&color(0.18), &at);
        snapshot.append_border(&gsk::RoundedRect::from_rect(at, 0.0), &[2.0; 4], &[color(0.7); 4]);
    }

    /// Where the tab's panes show, and how strongly: across the strip that
    /// `leaf` is in, as it keeps its columns out of its gutters or dims
    /// them there, and otherwise all of the root, its padding too.
    fn sight(&self, leaf: Option<&gtk::Widget>) -> Vec<(graphene::Rect, f32)> {
        let whole = self.border_box();
        let strip = leaf.and_then(|leaf| leaf.ancestor(Strip::static_type())).and_downcast::<Strip>();
        let Some(origin) = strip.as_ref().and_then(|strip| strip.compute_point(self, &graphene::Point::zero())) else {
            return vec![(whole, 1.0)];
        };
        let shown = strip.map(|strip| strip.shown()).unwrap_or_default();
        // From the root's top to its bottom: the strip keeps only its
        // sides.
        shown
            .into_iter()
            .map(|(area, strength)| {
                let at = graphene::Rect::new(area.x() + origin.x(), whole.y(), area.width(), whole.height());
                (at, strength)
            })
            .collect()
    }

    fn fade_ring(&self, duration: u32) {
        let imp = self.imp();
        if imp.ring_from.borrow().is_none() || imp.ring_animation.borrow().is_some() {
            return;
        }
        let weak = self.downgrade();
        let target = adw::CallbackAnimationTarget::new(move |value| {
            if let Some(root) = weak.upgrade() {
                root.imp().ring_progress.set(value);
                root.queue_draw();
            }
        });
        let animation = crate::look::animation(self, 0.0, 1.0, duration, &target);
        let weak = self.downgrade();
        animation.connect_done(move |_| {
            if let Some(root) = weak.upgrade() {
                root.imp().ring_animation.take();
                root.imp().ring_from.take();
                root.queue_draw();
            }
        });
        *imp.ring_animation.borrow_mut() = Some(animation.clone());
        animation.play();
    }
}

/// Whether the panes are anywhere but where they were, other than all
/// along by as much, as scrolling a strip by hand moves them. With
/// `scrolled`, the strip went along at once for them to glide there, and
/// that counts.
fn moved(before: &[(gtk::Widget, graphene::Rect)], now: &[(gtk::Widget, graphene::Rect)], scrolled: bool) -> bool {
    let mut shift: Option<(f32, f32)> = None;
    let mut all_there = before.len() == now.len();
    for (leaf, at) in now {
        let Some((_, was)) = before.iter().find(|(b, _)| b == leaf) else {
            all_there = false;
            continue;
        };
        if resized(was, at) {
            return true;
        }
        let by = (at.x() - was.x(), at.y() - was.y());
        match shift {
            None => shift = Some(by),
            Some(s) if (s.0 - by.0).abs() > SLACK || (s.1 - by.1).abs() > SLACK => return true,
            Some(_) => {}
        }
    }
    let along = scrolled && shift.is_some_and(|by| by.0.abs() > SLACK || by.1.abs() > SLACK);
    along || !all_there || before.iter().any(|(b, _)| !now.iter().any(|(n, _)| n == b))
}

fn same(a: &graphene::Rect, b: &graphene::Rect) -> bool {
    (a.x() - b.x()).abs() <= SLACK && (a.y() - b.y()).abs() <= SLACK && !resized(a, b)
}

fn resized(a: &graphene::Rect, b: &graphene::Rect) -> bool {
    (a.width() - b.width()).abs() > SLACK || (a.height() - b.height()).abs() > SLACK
}

/// Whether `leaf` is `pane`, or one of the stack `pane` is.
fn is_of(leaf: &gtk::Widget, pane: &gtk::Widget) -> bool {
    leaf == pane || panes::place_of(leaf) == *pane
}

fn sides(rect: &graphene::Rect) -> [f64; 4] {
    [rect.x(), rect.y(), rect.width(), rect.height()].map(f64::from)
}

fn seconds(microseconds: i64) -> f64 {
    microseconds.max(0) as f64 / 1e6
}

/// How much of `rect` is in `sight`, from 0 to 1.
fn shown(rect: &graphene::Rect, sight: &graphene::Rect) -> f32 {
    let all = rect.width() * rect.height();
    if all <= 0.0 {
        return 0.0;
    }
    rect.intersection(sight).map_or(0.0, |within| within.width() * within.height() / all)
}

/// Where a pane that opens at `to`, split from one that was at `source` to
/// its `side`, sets off from: with no width, or no height, at the edge of
/// `source` on that side, and the side of it that what it shows comes
/// along with, which is the one with further to go. None when that edge
/// doesn't run along `to`, as when an arrangement puts the pane elsewhere.
fn sliver(source: &graphene::Rect, to: &graphene::Rect, side: Direction) -> Option<(graphene::Rect, Ride)> {
    let across = matches!(side, Direction::Left | Direction::Right);
    let lengths = |rect: &graphene::Rect| match across {
        true => ((rect.x(), rect.width()), (rect.y(), rect.height())),
        false => ((rect.y(), rect.height()), (rect.x(), rect.width())),
    };
    let ((from, length), (beside, breadth)) = lengths(source);
    let ((start, extent), (to_beside, to_breadth)) = lengths(to);
    let edge = if matches!(side, Direction::Right | Direction::Down) { from + length } else { from };
    let together = (beside + breadth).min(to_beside + to_breadth) - beside.max(to_beside);
    if edge < start - REACH || edge > start + extent + REACH || together <= 1.0 {
        return None;
    }
    let at = edge.clamp(start, start + extent);
    let ride = if at - start > start + extent - at { Ride::Start } else { Ride::End };
    let set_off = match across {
        true => graphene::Rect::new(at, to.y(), 0.0, to.height()),
        false => graphene::Rect::new(to.x(), at, to.width(), 0.0),
    };
    Some((set_off, ride))
}

fn lerp(a: &graphene::Rect, b: &graphene::Rect, p: f32) -> graphene::Rect {
    let mix = |x: f32, y: f32| x + (y - x) * p;
    graphene::Rect::new(mix(a.x(), b.x()), mix(a.y(), b.y()), mix(a.width(), b.width()), mix(a.height(), b.height()))
}

/// `at` at `by` of its size, about its middle.
fn scaled(at: &graphene::Rect, by: f32) -> graphene::Rect {
    let (w, h) = (at.width() * by, at.height() * by);
    graphene::Rect::new(at.x() + (at.width() - w) / 2.0, at.y() + (at.height() - h) / 2.0, w, h)
}

/// The part of `node` at `part`, drawn at `at`, as large as that is.
fn draw_part(snapshot: &gtk::Snapshot, node: &gsk::RenderNode, part: &graphene::Rect, at: &graphene::Rect) {
    if part.width() < 1.0 || part.height() < 1.0 || at.width() < 0.5 || at.height() < 0.5 {
        return;
    }
    snapshot.save();
    snapshot.translate(&graphene::Point::new(at.x(), at.y()));
    snapshot.scale(at.width() / part.width(), at.height() / part.height());
    snapshot.translate(&graphene::Point::new(-part.x(), -part.y()));
    snapshot.push_clip(part);
    snapshot.append_node(node);
    snapshot.pop();
    snapshot.restore();
}

/// Where the pixels of a widget's window are, along and down, in the
/// widget's own coordinates: they can be larger or smaller than its units,
/// and begin between them.
///
/// Two parts drawn side by side meet at the edge of a pixel. Where they
/// met inside one, each would cover some of it, and what's behind them
/// would show through as a line.
#[derive(Debug, Clone, Copy)]
struct Pixels {
    along: Axis,
    down: Axis,
}

/// Pixels in one direction: the one a widget begins in, with how far into
/// it, and how many there are to a unit.
#[derive(Debug, Clone, Copy)]
struct Axis {
    from: f64,
    per: f64,
}

impl Axis {
    /// The last edge of a pixel up to `v`.
    fn before(&self, v: f32) -> f32 {
        (((self.from + f64::from(v) * self.per).floor() - self.from) / self.per) as f32
    }

    /// The first one from `v` on.
    fn after(&self, v: f32) -> f32 {
        (((self.from + f64::from(v) * self.per).ceil() - self.from) / self.per) as f32
    }
}

impl Pixels {
    fn of(widget: &gtk::Widget) -> Pixels {
        let axis = |from: f64, per: f64| Axis { from, per: if per > 0.0 { per } else { 1.0 } };
        let found = widget.native().and_then(|native| {
            let scale = native.surface()?.scale();
            let (x, y) = native.surface_transform();
            let at = |v: f32| widget.compute_point(&native, &graphene::Point::new(v, v));
            // A tab with many panes is drawn smaller than it is (see
            // `room`).
            let (start, end) = (at(0.0)?, at(1024.0)?);
            let along = |start: f32, end: f32, moved: f64| {
                axis((f64::from(start) + moved) * scale, f64::from(end - start) / 1024.0 * scale)
            };
            Some(Pixels { along: along(start.x(), end.x(), x), down: along(start.y(), end.y(), y) })
        });
        found.unwrap_or(Pixels { along: axis(0.0, 1.0), down: axis(0.0, 1.0) })
    }

    /// What of `rect` is whole pixels.
    fn whole(&self, rect: &graphene::Rect) -> graphene::Rect {
        let (x, y) = (self.along.after(rect.x()), self.down.after(rect.y()));
        let (right, bottom) = (self.along.before(rect.x() + rect.width()), self.down.before(rect.y() + rect.height()));
        graphene::Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
    }
}

/// Whether `a` and `b` have more than an edge in common.
fn overlap(a: &graphene::Rect, b: &graphene::Rect) -> bool {
    a.intersection(b).is_some_and(|both| both.width() > SLACK && both.height() > SLACK)
}

/// Draws with `draw`, but for in `holes`.
fn without(snapshot: &gtk::Snapshot, holes: &[graphene::Rect], draw: impl FnOnce(&gtk::Snapshot)) {
    let holes: Vec<&graphene::Rect> =
        holes.iter().filter(|hole| hole.width() > SLACK && hole.height() > SLACK).collect();
    if holes.is_empty() {
        draw(snapshot);
        return;
    }
    snapshot.push_mask(gsk::MaskMode::InvertedAlpha);
    for hole in holes {
        snapshot.append_color(&gdk::RGBA::BLACK, hole);
    }
    snapshot.pop();
    draw(snapshot);
    snapshot.pop();
}

/// What a pane showed fading into the part of `node` at `to` that it
/// shows, `p` of the way, each at its own size from the top left corner of
/// `at`. Where only one of them has anything, that one shows as it is: so
/// the pane is cut off, or shows more, at the edge of where it has got to.
///
/// The smaller one's right or bottom edge is inside the larger one, where
/// its border and the see-through outside its rounded corners would show
/// as a line across the pane, at the place it's headed for, before it gets
/// there. The larger one shows there instead. With `edged`, the pane's
/// border runs round the edges of both, and where only the larger one has
/// anything, its border fades as it does where both have something: else,
/// as when the focus moves to the pane split from it, a piece of the
/// border it had would stay as it was, and shrink along its edge.
#[allow(clippy::too_many_arguments)]
fn fade(
    snapshot: &gtk::Snapshot,
    picture: &Picture,
    node: &gsk::RenderNode,
    to: &graphene::Rect,
    at: &graphene::Rect,
    p: f32,
    look: &Look,
    edged: bool,
    pixels: &Pixels,
) {
    let (x, y) = (at.x(), at.y());
    let (was, now) = (&picture.part, to);
    let (width, height) = (was.width().min(now.width()), was.height().min(now.height()));
    let border = look.border as f32;
    // How long what both have is, up to where the larger one goes on alone.
    let shared = |a: f32, b: f32, from: f32, pixels: &Axis| match (a - b).abs() > SLACK {
        true => (pixels.before(from + a.min(b) - border) - from).max(0.0),
        false => a.min(b),
    };
    let both = graphene::Rect::new(
        x,
        y,
        shared(was.width(), now.width(), x, &pixels.along),
        shared(was.height(), now.height(), y, &pixels.down),
    );
    // Under the smaller one's corners, the larger one where the smaller
    // has nothing: but for its border, with `edged`, which fades with the
    // rest of it where both have something.
    let bands = |large: &graphene::Rect| {
        let mut bands = Vec::new();
        if edged && border >= 1.0 {
            bands.push(graphene::Rect::new(x, y, both.width(), border));
            bands.push(graphene::Rect::new(x, y, border, both.height()));
            if large.width() <= both.width() + SLACK {
                bands.push(graphene::Rect::new(x + large.width() - border, y, border, both.height()));
            }
            if large.height() <= both.height() + SLACK {
                bands.push(graphene::Rect::new(x, y + large.height() - border, both.width(), border));
            }
        }
        bands
    };
    let corner = look.corners as f32;
    let narrower = |a: &graphene::Rect, b: &graphene::Rect| a.width() + SLACK < b.width();
    let shorter = |a: &graphene::Rect, b: &graphene::Rect| a.height() + SLACK < b.height();
    for ((small, small_part), (large, large_part)) in
        [((&picture.node, was), (node, now)), ((node, now), (&picture.node, was))]
    {
        let (right, bottom) = (x + small_part.width(), y + small_part.height());
        let (thinner, lower) = (narrower(small_part, large_part), shorter(small_part, large_part));
        let mut corners = Vec::new();
        if thinner {
            corners.push(graphene::Rect::new(right - corner, y, corner, corner));
        }
        if lower {
            corners.push(graphene::Rect::new(x, bottom - corner, corner, corner));
        }
        if thinner || lower {
            corners.push(graphene::Rect::new(right - corner, bottom - corner, corner, corner));
        }
        for area in corners.iter().filter_map(|c| c.intersection(&both)) {
            if area.width() <= SLACK || area.height() <= SLACK {
                continue;
            }
            snapshot.push_clip(&area);
            snapshot.push_mask(gsk::MaskMode::InvertedAlpha);
            part_at(snapshot, small, small_part, x, y);
            snapshot.pop();
            without(snapshot, &bands(large_part), |snapshot| part_at(snapshot, large, large_part, x, y));
            snapshot.pop();
            snapshot.pop();
        }
    }
    snapshot.push_clip(&both);
    snapshot.push_cross_fade(f64::from(p));
    part_at(snapshot, &picture.node, was, x, y);
    snapshot.pop();
    part_at(snapshot, node, now, x, y);
    snapshot.pop();
    snapshot.pop();
    let pictures = [(&picture.node, was), (node, now)];
    for (i, &(source, part)) in pictures.iter().enumerate() {
        let other = pictures[1 - i];
        // Beside what both have, and below it, from the larger one.
        let alone = [
            (part.width() > width + SLACK)
                .then(|| graphene::Rect::new(x + both.width(), y, part.width() - both.width(), part.height())),
            (part.height() > height + SLACK)
                .then(|| graphene::Rect::new(x, y + both.height(), both.width(), part.height() - both.height())),
        ];
        for (beside, area) in [true, false].into_iter().zip(alone) {
            let Some(area) = area.filter(|area| area.width() > SLACK && area.height() > SLACK) else { continue };
            let strips = if edged { edges(part, other.1, &area, (x, y), beside, look) } else { Vec::new() };
            // The border's strips in place of the larger one's, not over
            // it: a see-through border drawn twice is brighter.
            let holes: Vec<graphene::Rect> = strips.iter().map(|(strip, _)| *strip).collect();
            snapshot.push_clip(&area);
            without(snapshot, &holes, |snapshot| part_at(snapshot, source, part, x, y));
            snapshot.pop();
            for (strip, run) in strips {
                snapshot.push_clip(&strip);
                snapshot.push_cross_fade(f64::from(p));
                // What the pane showed, then what it shows now.
                for was in [true, false] {
                    if was == (i == 0) {
                        part_at(snapshot, source, part, x, y);
                    } else {
                        repeat(snapshot, other.0, &run, &strip, !beside);
                    }
                    snapshot.pop();
                }
                snapshot.pop();
            }
        }
    }
}

/// Where a pane's border runs through `area`, which only the picture of it
/// at `part` has anything in, drawn from `x`, `y`: along its top and bottom
/// `beside` what both pictures have, or down its sides below that, short
/// of the corners at its far end. Each with the straight run of the same
/// edge of the other picture, at `other`, to show there again and again;
/// none where that would take too many.
fn edges(
    part: &graphene::Rect,
    other: &graphene::Rect,
    area: &graphene::Rect,
    (x, y): (f32, f32),
    beside: bool,
    look: &Look,
) -> Vec<(graphene::Rect, graphene::Rect)> {
    let border = look.border as f32;
    let corner = (look.corners as f32).max(border);
    let (right, bottom) = (x + part.width(), y + part.height());
    let mut strips = Vec::new();
    if border < 1.0 {
        return strips;
    }
    if beside {
        let (long, run) = (right - corner - area.x(), other.width() - 2.0 * corner);
        if long > SLACK && run >= 1.0 && long <= run * MOST_REPEATS {
            for (at, from) in [(y, other.y()), (bottom - border, other.y() + other.height() - border)] {
                strips.push((
                    graphene::Rect::new(area.x(), at, long, border),
                    graphene::Rect::new(other.x() + corner, from, run, border),
                ));
            }
        }
    } else {
        let (long, run) = (bottom - corner - area.y(), other.height() - 2.0 * corner);
        let sides = [
            Some((x, other.x())),
            (area.x() + area.width() >= right - SLACK).then(|| (right - border, other.x() + other.width() - border)),
        ];
        if long > SLACK && run >= 1.0 && long <= run * MOST_REPEATS {
            for (at, from) in sides.into_iter().flatten() {
                strips.push((
                    graphene::Rect::new(at, area.y(), border, long),
                    graphene::Rect::new(from, other.y() + corner, border, run),
                ));
            }
        }
    }
    strips
}

/// `run` of `node`, at its own size, again and again along `strip`: down
/// it, or across.
fn repeat(snapshot: &gtk::Snapshot, node: &gsk::RenderNode, run: &graphene::Rect, strip: &graphene::Rect, down: bool) {
    let (step, length) = if down { (run.height(), strip.height()) } else { (run.width(), strip.width()) };
    let mut along = 0.0;
    while along < length && step >= 1.0 {
        let (to_x, to_y) = if down { (strip.x(), strip.y() + along) } else { (strip.x() + along, strip.y()) };
        part_at(snapshot, node, run, to_x, to_y);
        along += step;
    }
}

/// The part of `node` at `part`, at its own size, with its top left corner
/// at `x`, `y`.
fn part_at(snapshot: &gtk::Snapshot, node: &gsk::RenderNode, part: &graphene::Rect, x: f32, y: f32) {
    if part.width() < 1.0 || part.height() < 1.0 {
        return;
    }
    snapshot.save();
    snapshot.translate(&graphene::Point::new(x - part.x(), y - part.y()));
    snapshot.push_clip(part);
    snapshot.append_node(node);
    snapshot.pop();
    snapshot.restore();
}

fn outline(at: &graphene::Rect, look: &Look) -> gsk::RoundedRect {
    gsk::RoundedRect::from_rect(*at, look.corners as f32)
}

/// Draws with `draw` in each part of `sight`, as strongly as the panes
/// show there.
fn in_sight(snapshot: &gtk::Snapshot, sight: &[(graphene::Rect, f32)], draw: impl Fn(&gtk::Snapshot)) {
    for (area, strength) in sight {
        snapshot.push_clip(area);
        snapshot.push_opacity(f64::from(*strength));
        draw(snapshot);
        snapshot.pop();
        snapshot.pop();
    }
}

/// The glow around the pane at `at`, which shows only outside it.
fn glow(snapshot: &gtk::Snapshot, at: &graphene::Rect, look: &Look) {
    let glow = look.glow as f32;
    snapshot.append_outset_shadow(&outline(at, look), &look.glow_color, 0.0, 0.0, glow / 4.0, glow);
}

/// The shadow under the pane at `at` that a change was to, as it goes over
/// the others: `strength` of what it is as the pane sets off.
fn shadow(snapshot: &gtk::Snapshot, at: &graphene::Rect, look: &Look, strength: f32) {
    if strength <= 0.02 {
        return;
    }
    let color = gdk::RGBA::new(0.0, 0.0, 0.0, SHADOW_ALPHA * strength);
    snapshot.append_outset_shadow(&outline(at, look), &color, 0.0, SHADOW / 4.0, 0.0, SHADOW);
}

/// A border around `at`, running from `start` at its top left to `end`
/// at its bottom right, at `alpha`.
fn ring(snapshot: &gtk::Snapshot, at: &graphene::Rect, look: &Look, start: gdk::RGBA, end: gdk::RGBA, alpha: f64) {
    if alpha <= 0.0 {
        return;
    }
    let width = look.border as f32;
    snapshot.push_opacity(alpha.min(1.0));
    snapshot.push_mask(gsk::MaskMode::Alpha);
    snapshot.append_border(&outline(at, look), &[width; 4], &[gdk::RGBA::WHITE; 4]);
    snapshot.pop();
    snapshot.append_linear_gradient(
        at,
        &graphene::Point::new(at.x(), at.y()),
        &graphene::Point::new(at.x() + at.width(), at.y() + at.height()),
        &[gsk::ColorStop::new(0.0, start), gsk::ColorStop::new(1.0, end)],
    );
    snapshot.pop();
    snapshot.pop();
}

/// Whether a pointer button is held, as while a divider is dragged, though
/// that has the pointer outside `widget`'s window. The pointer's own modifier
/// state has only the keyboard's: the buttons are in what the window's
/// surface says of it.
pub fn button_held(widget: &gtk::Widget) -> bool {
    let Some(pointer) = widget.display().default_seat().and_then(|seat| seat.pointer()) else { return false };
    let Some(surface) = widget.native().and_then(|native| native.surface()) else { return false };
    // Taken off Insulr's windows, as while something is dragged and dropped,
    // it's not told of the button let go.
    if pointer.surface_at_position().0.is_none() {
        return false;
    }
    let mut state = 0;
    // `Surface::device_position` has no buttons to give for a pointer outside
    // the surface, though GDK says them.
    // SAFETY: the surface and the pointer are GDK's and outlive the call,
    // which takes null for a position nobody wants and only writes `state`.
    unsafe {
        let (x, y) = (std::ptr::null_mut(), std::ptr::null_mut());
        gdk::ffi::gdk_surface_get_device_position(surface.as_ptr(), pointer.as_ptr(), x, y, &mut state);
    }
    let buttons = gdk::ModifierType::BUTTON1_MASK | gdk::ModifierType::BUTTON2_MASK | gdk::ModifierType::BUTTON3_MASK;
    gdk::ModifierType::from_bits_truncate(state).intersects(buttons)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: f32, y: f32, w: f32, h: f32) -> graphene::Rect {
        graphene::Rect::new(x, y, w, h)
    }

    fn set_off(source: graphene::Rect, to: graphene::Rect, side: Direction) -> Option<((f32, f32, f32, f32), Ride)> {
        sliver(&source, &to, side).map(|(at, ride)| ((at.x(), at.y(), at.width(), at.height()), ride))
    }

    #[test]
    fn parts_of_a_pane_meet_between_pixels() {
        for (from, per) in [(0.0, 1.0), (274.0, 1.0), (548.0, 2.0), (342.5, 1.25), (411.3, 1.5 * 0.8)] {
            let axis = Axis { from, per };
            for v in [0.0, 0.3, 117.0, 233.71, 1024.99] {
                let (before, after) = (axis.before(v), axis.after(v));
                for edge in [before, after] {
                    let pixel = from + f64::from(edge) * per;
                    assert!((pixel - pixel.round()).abs() < 0.001, "{v} at {from}, {per}: {pixel}");
                }
                let pixel = (1.0 / per) as f32 + 0.001;
                assert!(before <= v + 0.001 && v - before < pixel, "{v} at {from}, {per}: {before}");
                assert!(after >= v - 0.001 && after - v < pixel, "{v} at {from}, {per}: {after}");
            }
        }
        let pixels = Pixels { along: Axis { from: 0.0, per: 1.0 }, down: Axis { from: 0.5, per: 2.0 } };
        assert_eq!(pixels.whole(&r(10.4, 10.0, 20.0, 5.0)), r(11.0, 10.25, 19.0, 4.5));
    }

    #[test]
    fn a_tab_that_stops_scrolling_sideways_is_as_large_as_it_was() {
        crate::closed::alone("glide::tests::a_tab_that_stops_scrolling_sideways_is_as_large_as_it_was", || {
            // Older GTKs have no nodes until it has started.
            if !crate::closed::started() {
                return;
            }
            let at = r(18.0, 0.0, 625.0, 742.0);
            let drew = || Frame {
                node: gsk::ColorNode::new(&gdk::RGBA::BLACK, &at).upcast(),
                bounds: r(0.0, 0.0, 1280.0, 742.0),
                panes: vec![Seen { leaf: glib::WeakRef::new(), at }],
            };
            // The gap at its sides is outside its coordinates.
            let mut last = drew();
            assert_eq!(last.put_in(&r(-6.0, 0.0, 1280.0, 742.0)), Some((-6.0, 0.0)));
            assert_eq!(last.panes[0].at, r(12.0, 0.0, 625.0, 742.0));
            assert_eq!(last.node.bounds(), r(12.0, 0.0, 625.0, 742.0));
            assert_eq!(last.put_in(&r(-6.0, 0.0, 1280.0, 742.0)), Some((0.0, 0.0)));
            assert_eq!(drew().put_in(&r(0.0, 0.0, 1000.0, 742.0)), None);
        });
    }

    #[test]
    fn a_pane_comes_out_of_the_edge_it_was_split_to() {
        let whole = r(0.0, 0.0, 1000.0, 600.0);
        // Split right, the new pane takes the right half: out of the right
        // edge, its left side leading.
        assert_eq!(
            set_off(whole, r(501.0, 0.0, 499.0, 600.0), Direction::Right),
            Some(((1000.0, 0.0, 0.0, 600.0), Ride::Start))
        );
        // Split left: out of the left edge, its right side leading.
        assert_eq!(
            set_off(whole, r(0.0, 0.0, 499.0, 600.0), Direction::Left),
            Some(((0.0, 0.0, 0.0, 600.0), Ride::End))
        );
        // Split down and up.
        assert_eq!(
            set_off(whole, r(0.0, 301.0, 1000.0, 299.0), Direction::Down),
            Some(((0.0, 600.0, 1000.0, 0.0), Ride::Start))
        );
        assert_eq!(
            set_off(whole, r(0.0, 0.0, 1000.0, 299.0), Direction::Up),
            Some(((0.0, 0.0, 1000.0, 0.0), Ride::End))
        );
    }

    #[test]
    fn a_column_comes_out_from_beside_the_one_it_was_split_from() {
        let column = r(0.0, 0.0, 498.0, 600.0);
        // Beside it on a strip that doesn't scroll, pushing the next
        // along: its right side leading.
        assert_eq!(
            set_off(column, r(500.0, 0.0, 498.0, 600.0), Direction::Right),
            Some(((500.0, 0.0, 0.0, 600.0), Ride::End))
        );
        // The strip scrolled it into sight from the tab's right side: out
        // of there, its left side leading.
        let last = r(500.0, 0.0, 498.0, 600.0);
        assert_eq!(
            set_off(last, r(530.0, 0.0, 470.0, 600.0), Direction::Right),
            Some(((998.0, 0.0, 0.0, 600.0), Ride::Start))
        );
    }

    #[test]
    fn a_pane_put_elsewhere_has_no_edge_to_come_out_of() {
        let pane = r(0.0, 0.0, 498.0, 298.0);
        // An arrangement put it a row down, though it was split right.
        assert_eq!(set_off(pane, r(0.0, 300.0, 498.0, 298.0), Direction::Right), None);
        // And far along, with others between.
        assert_eq!(set_off(r(0.0, 0.0, 200.0, 600.0), r(700.0, 0.0, 300.0, 600.0), Direction::Right), None);
    }

    #[test]
    fn how_much_of_a_pane_is_in_sight() {
        let sight = r(0.0, 0.0, 1000.0, 600.0);
        assert_eq!(shown(&r(0.0, 0.0, 500.0, 600.0), &sight), 1.0);
        assert_eq!(shown(&r(750.0, 0.0, 500.0, 600.0), &sight), 0.5);
        assert_eq!(shown(&r(1200.0, 0.0, 500.0, 600.0), &sight), 0.0);
        assert_eq!(shown(&r(0.0, 0.0, 0.0, 600.0), &sight), 0.0);
    }
}
