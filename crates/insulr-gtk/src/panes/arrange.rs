//! Arrangements: a tab that places its panes itself rather than leaving
//! them where each split put them. The first takes a share of the tab with
//! the rest dividing what's left, or they share a grid, or all but the
//! first are one stack beside it, or all are one stack. The panes are in
//! the tab's ordinary tree (see `panes`) and in real stacks (see `stack`):
//! an arrangement is the tree fitted to the panes' order whenever one
//! comes or goes, only what has another place in it moving (see `fit`), so
//! a tab that stops being arranged has its panes where they were, laid out
//! by hand from there. A pane dropped on a side of another, or a divider
//! dragged that isn't the main pane's, does that (see `overrule`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;
pub use insulr_core::windows::Arranged;

use super::fit::{self, New, Old, Want};
use super::{
    Rect, Shape, every, extent, focus, focus_within, hidden_in, is_leaf, mark_maximized, new_paned, pane_tree,
    pending_share, place_of, renumber_soon, restore, root_of, scrolls, set_scrolling, share_of, share_soon, stack,
    unfocus,
};
use crate::data::Key;
use crate::settings::{Arrangement, MainSide};
use crate::strip::{self, Strip};

/// On a tab's root: how it's arranged.
const STATE: Key<Rc<State>> = Key::new("insulr-arranged");
/// On a window: the side a main pane starts on and its share, as its
/// profile has them (see `set_defaults`).
const DEFAULTS: Key<(MainSide, f64, usize)> = Key::new("insulr-arrange-defaults");
/// On the stack an arrangement made of the panes it places one by one.
const OWN: &str = "arranged-stack";
/// The shares a main pane can have of its tab.
pub const SHARES: std::ops::RangeInclusive<f64> = 0.1..=0.9;
/// The most panes that can be main.
pub const MAX_MAINS: usize = 4;
/// The most columns a grid can be given.
pub const MAX_COLUMNS: usize = 8;

/// How an arrangement lays out the panes of a tab, each by its place in
/// the tab's order.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// The pane at this place, or the stack someone made there.
    Item(usize),
    /// The panes at these places in one stack, which the arrangement makes.
    Stack(Vec<usize>),
    /// Parts side by side or, with `down`, one above another, each with its
    /// share of them all.
    Split { down: bool, parts: Vec<(f64, Plan)> },
}

/// `parts` in equal shares, or the one there is.
fn join(mut parts: Vec<Plan>, down: bool) -> Option<Plan> {
    match parts.len() {
        0 => None,
        1 => parts.pop(),
        n => Some(Plan::Split { down, parts: parts.into_iter().map(|part| (1.0 / n as f64, part)).collect() }),
    }
}

/// What an `Arranged` makes of a tab's panes.
pub trait Plans {
    /// How many of `n` panes are main.
    fn mains_of(&self, n: usize) -> usize;

    /// How it lays out `n` panes. `None` for none, and for a tab that
    /// isn't arranged.
    fn plan(&self, n: usize) -> Option<Plan>;
}

impl Plans for Arranged {
    fn mains_of(&self, n: usize) -> usize {
        match self.arrangement {
            Arrangement::MainStack | Arrangement::Deck => self.mains.clamp(1, MAX_MAINS).min(n),
            _ => 0,
        }
    }

    fn plan(&self, n: usize) -> Option<Plan> {
        if n == 0 {
            return None;
        }
        let items = |places: std::ops::Range<usize>| places.map(Plan::Item).collect::<Vec<_>>();
        match self.arrangement {
            Arrangement::Scroll | Arrangement::Manual => None,
            Arrangement::Monocle if n == 1 => Some(Plan::Item(0)),
            Arrangement::Monocle => Some(Plan::Stack((0..n).collect())),
            Arrangement::Grid => {
                let mut columns = 1;
                while columns * columns < n {
                    columns += 1;
                }
                // As many as it's given, with rows enough for the rest.
                if self.columns > 0 {
                    columns = self.columns.min(n);
                }
                // A short last row has the width of the others.
                let rows: Option<Vec<Plan>> =
                    (0..n).step_by(columns).map(|at| join(items(at..n.min(at + columns)), false)).collect();
                join(rows?, true)
            }
            Arrangement::MainStack | Arrangement::Deck => {
                let mains = self.mains_of(n);
                let beside = self.side.beside();
                let main = join(items(0..mains), beside)?;
                if mains == n {
                    return Some(main);
                }
                let rest = match self.arrangement {
                    Arrangement::Deck if n - mains > 1 => Plan::Stack((mains..n).collect()),
                    _ => join(items(mains..n), beside)?,
                };
                let share = self.share.clamp(*SHARES.start(), *SHARES.end());
                let parts = match self.side.after() {
                    true => vec![(1.0 - share, rest), (share, main)],
                    false => vec![(share, main), (1.0 - share, rest)],
                };
                Some(Plan::Split { down: !beside, parts })
            }
        }
    }
}

impl Plan {
    /// Where the pane at each place goes, in shares of the tab: the panes
    /// of a stack all where the stack is.
    pub fn rects(&self) -> Vec<(usize, Rect)> {
        let mut out = Vec::new();
        self.lay(Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, &mut out);
        out
    }

    fn lay(&self, rect: Rect, out: &mut Vec<(usize, Rect)>) {
        match self {
            Plan::Item(place) => out.push((*place, rect)),
            Plan::Stack(places) => out.extend(places.iter().map(|place| (*place, rect))),
            Plan::Split { down, parts } => {
                let all: f64 = parts.iter().map(|(share, _)| share).sum();
                let mut before = 0.0;
                for (share, part) in parts {
                    let share = if all > 0.0 { share / all } else { 1.0 / parts.len() as f64 };
                    let part_rect = match down {
                        true => Rect { y: rect.y + rect.h * before, h: rect.h * share, ..rect },
                        false => Rect { x: rect.x + rect.w * before, w: rect.w * share, ..rect },
                    };
                    part.lay(part_rect, out);
                    before += share;
                }
            }
        }
    }

    /// Whether `other` lays the same panes out the same way, whatever the
    /// shares.
    fn same(&self, other: &Plan) -> bool {
        match (self, other) {
            (Plan::Item(a), Plan::Item(b)) => a == b,
            (Plan::Stack(a), Plan::Stack(b)) => a == b,
            (Plan::Split { down: a, parts: these }, Plan::Split { down: b, parts: those }) => {
                a == b && these.len() == those.len() && these.iter().zip(those).all(|((_, x), (_, y))| x.same(y))
            }
            _ => false,
        }
    }

    /// The places it puts in a stack of its own.
    fn stacked(&self) -> Vec<usize> {
        match self {
            Plan::Item(_) => Vec::new(),
            Plan::Stack(places) => places.clone(),
            Plan::Split { parts, .. } => parts.iter().flat_map(|(_, part)| part.stacked()).collect(),
        }
    }
}

struct State {
    /// How the tab is arranged, while an arrangement places its panes.
    how: Cell<Option<Arranged>>,
    /// How it was before, to go back to.
    last: Cell<Option<Arranged>>,
    /// Its panes in the arrangement's order, those behind others too.
    order: RefCell<Vec<glib::WeakRef<gtk::Widget>>>,
    /// New panes the order has that the tree is still to get.
    pending: RefCell<Vec<gtk::Widget>>,
    /// Newly arranged: the tree is built again even where it's laid out
    /// as the arrangement would, for the shares to be the arrangement's.
    fresh: Cell<bool>,
    /// While the tree is built again.
    busy: Cell<bool>,
}

fn state_of(root: &gtk::Widget) -> Option<Rc<State>> {
    STATE.get(root)
}

fn state(root: &gtk::Widget) -> Rc<State> {
    state_of(root).unwrap_or_else(|| {
        let state = Rc::new(State {
            how: Cell::new(None),
            last: Cell::new(None),
            order: RefCell::default(),
            pending: RefCell::default(),
            fresh: Cell::new(false),
            busy: Cell::new(false),
        });
        STATE.set(root, state.clone());
        state
    })
}

/// Has tabs newly arranged in `window` start with their main pane on
/// `side`, with `share` percent of the tab, and a grid with `columns`
/// columns, or 0 for about as many as it has rows.
pub fn set_defaults(window: &impl IsA<gtk::Window>, side: MainSide, share: u32, columns: u32) {
    let share = (f64::from(share) / 100.0).clamp(*SHARES.start(), *SHARES.end());
    let columns = (columns as usize).min(MAX_COLUMNS);
    DEFAULTS.set(window.upcast_ref::<gtk::Window>(), (side, share, columns));
}

/// The settings a tab newly arranged in `w`'s window starts with.
pub fn defaults(w: &gtk::Widget) -> Arranged {
    let chosen = w.root().and_then(|root| DEFAULTS.get(&root));
    match chosen {
        Some((side, share, columns)) => Arranged { side, share, columns, ..Arranged::default() },
        None => Arranged::default(),
    }
}

/// How the tab whose root is `root` is arranged. One that no arrangement
/// places the panes of has the main pane's side, share and count it had
/// while one did, to be arranged with again, else those its window starts
/// a tab with.
pub fn arranged(root: &gtk::Widget) -> Arranged {
    let state = state_of(root);
    if let Some(how) = state.as_ref().and_then(|state| state.how.get()) {
        return how;
    }
    let arrangement = if scrolls(root) { Arrangement::Scroll } else { Arrangement::Manual };
    Arranged::of(arrangement, state.and_then(|state| state.last.get()).unwrap_or_else(|| defaults(root)))
}

/// Whether an arrangement places the panes of the tab whose root is
/// `root`.
pub fn places(root: &gtk::Widget) -> bool {
    state_of(root).is_some_and(|state| state.how.get().is_some())
}

/// How the tab whose root is `root` was arranged before it was as it is,
/// to go back to.
pub fn last_arranged(root: &gtk::Widget) -> Option<Arranged> {
    state_of(root).and_then(|state| state.last.get())
}

/// Tells the window that how the tab is arranged changed.
fn changed(root: &gtk::Widget) {
    crate::window::arrangement_changed(root);
    crate::events::look_soon();
}

/// Arranges the tab whose root is `root` as `how` says, its panes in the
/// order they have: the arrangement's, else the tree's. Turned manual, its
/// panes stay where they are.
pub fn arrange(root: &gtk::Widget, how: Arranged) {
    let how = Arranged {
        share: how.share.clamp(*SHARES.start(), *SHARES.end()),
        mains: how.mains.clamp(1, MAX_MAINS),
        columns: how.columns.min(MAX_COLUMNS),
        ..how
    };
    let state = state(root);
    let was = arranged(root);
    if was.arrangement != how.arrangement {
        state.last.set(Some(was));
    }
    if !how.arrangement.places() {
        release(root, &state);
        set_scrolling(root, how.arrangement == Arrangement::Scroll);
        changed(root);
        return;
    }
    if state.how.get().is_none() {
        // Where its panes are, as the arrangement reads them: what's on
        // the main pane's side is main.
        let order: Vec<glib::WeakRef<gtk::Widget>> = laid_out(root, &how).iter().map(|leaf| leaf.downgrade()).collect();
        *state.order.borrow_mut() = order;
        state.fresh.set(true);
    } else if (was.arrangement, was.side, was.mains, was.columns) != (how.arrangement, how.side, how.mains, how.columns)
    {
        // Even where another arrangement laid the same panes out the same
        // way, as two panes side by side: the shares are this one's.
        state.fresh.set(true);
    }
    if state.fresh.get() {
        // What a maximized pane hides is shown, for the arrangement to
        // be seen.
        restore(root);
    } else if let Some(divider) = main_divider(root, &was) {
        // Its divider stays, and moves to the share asked for.
        share_soon(&divider, if how.side.after() { 1.0 - how.share } else { how.share }, 0);
    }
    state.how.set(Some(how));
    keep(root);
    changed(root);
}

/// Arranges the tab whose root is `root` as `how` says with its panes in
/// `order`, as a layout lists them or as they were kept.
pub fn arrange_in_order(root: &gtk::Widget, how: Arranged, order: &[gtk::Widget]) {
    if how.arrangement.places() {
        let state = state(root);
        *state.order.borrow_mut() = order.iter().map(|leaf| leaf.downgrade()).collect();
        // As `arrange` would take the tree's order otherwise.
        state.how.set(Some(how));
        state.fresh.set(true);
    }
    arrange(root, how);
    if let Some(state) = state_of(root) {
        state.last.set(None);
    }
}

/// Has the tab whose root is `root` arranged as `how` again, its panes in
/// the order they're laid out in, as that arrangement had them when the
/// tab was kept.
pub fn arrange_as_laid_out(root: &gtk::Widget, how: Arranged) {
    arrange_in_order(root, how, &laid_out(root, &how));
}

/// Stops arranging the tab, its panes staying where they are.
fn release(root: &gtk::Widget, state: &State) {
    state.how.set(None);
    state.fresh.set(false);
    state.order.borrow_mut().clear();
    state.pending.borrow_mut().clear();
    for holder in own_stacks(&pane_tree(root)) {
        holder.remove_css_class(OWN);
    }
}

/// Has no arrangement place the panes of the tab whose root is `root`,
/// nor remember one that did: they're about to be laid out again from a
/// shape, which says how it's arranged itself.
pub(super) fn forget(root: &gtk::Widget) {
    if let Some(state) = state_of(root) {
        release(root, &state);
        state.last.set(None);
    }
}

/// Leaves the panes of the tab whose root is `root` where they are and has
/// its arrangement place them no more, for something an arrangement has no
/// way to do: the tab is laid out by hand from there. False when it wasn't
/// arranged.
pub fn overrule(root: &gtk::Widget) -> bool {
    let Some(state) = state_of(root) else { return false };
    let Some(was) = state.how.get() else { return false };
    state.last.set(Some(was));
    release(root, &state);
    changed(root);
    true
}

/// Takes how the tab whose root is `root` is arranged, for something that
/// may leave it laid out by hand: `resume` gives it back, and `overruled`
/// has the tab laid out by hand.
pub(super) fn suspend(root: &gtk::Widget) -> Option<Arranged> {
    state_of(root).and_then(|state| state.how.take())
}

pub(super) fn resume(root: &gtk::Widget, how: Arranged) {
    state(root).how.set(Some(how));
}

pub(super) fn overruled(root: &gtk::Widget, was: Arranged) {
    let state = state(root);
    state.last.set(Some(was));
    release(root, &state);
    changed(root);
}

/// The stacks under `w` that an arrangement made.
fn own_stacks(w: &gtk::Widget) -> Vec<gtk::Widget> {
    if is_leaf(w) {
        return Vec::new();
    }
    if stack::is_stack(w) {
        return if w.has_css_class(OWN) { vec![w.clone()] } else { Vec::new() };
    }
    std::iter::successors(w.first_child(), |c| c.next_sibling()).flat_map(|c| own_stacks(&c)).collect()
}

/// The stack `leaf` is in, when it's one someone made rather than the
/// arrangement's own.
fn made_stack(leaf: &gtk::Widget) -> Option<gtk::Widget> {
    stack::holder_of(leaf).filter(|holder| !holder.has_css_class(OWN))
}

/// Whether `leaf` is in a stack an arrangement made of the panes it places
/// one by one, which isn't a stack to move whole or to swap as one.
pub fn in_own_stack(leaf: &gtk::Widget) -> bool {
    stack::holder_of(leaf).is_some_and(|holder| holder.has_css_class(OWN))
}

/// The panes of the tab whose root is `root` as its tree has them, read
/// as an arrangement like `how` lays them out (see `in_order`).
fn laid_out(root: &gtk::Widget, how: &Arranged) -> Vec<gtk::Widget> {
    pane_tree(root).first_child().map(|top| in_order(&top, how)).unwrap_or_default()
}

/// The tab's panes in the arrangement's order: those it had without the
/// ones gone since, a new one beside the pane it's beside in the tree, and
/// the panes of a stack someone made together, in their tabs' order.
fn in_turn(root: &gtk::Widget, state: &State, how: &Arranged) -> Vec<gtk::Widget> {
    let all = laid_out(root, how);
    let pending = state.pending.borrow().clone();
    let mut order: Vec<gtk::Widget> = state
        .order
        .borrow()
        .iter()
        .filter_map(|leaf| leaf.upgrade())
        .filter(|leaf| all.contains(leaf) || pending.contains(leaf))
        .collect();
    for (i, leaf) in all.iter().enumerate() {
        if order.contains(leaf) {
            continue;
        }
        let before = i.checked_sub(1).and_then(|b| order.iter().position(|other| *other == all[b]));
        let at = match before {
            Some(before) => before + 1,
            None => all.get(i + 1).and_then(|next| order.iter().position(|other| other == next)).unwrap_or(order.len()),
        };
        order.insert(at, leaf.clone());
    }
    let mut together: Vec<gtk::Widget> = Vec::new();
    for leaf in &order {
        if together.contains(leaf) {
            continue;
        }
        match made_stack(leaf) {
            Some(holder) => {
                let members: Vec<gtk::Widget> =
                    stack::members(&holder).into_iter().filter(|m| !together.contains(m)).collect();
                together.extend(members);
            }
            None => together.push(leaf.clone()),
        }
    }
    together
}

/// Has the tab keep its panes in the order `in_turn` gives, and gives it.
/// With one come or gone, the tab is to be laid out again, its panes'
/// shares the arrangement's.
fn reconcile(root: &gtk::Widget, state: &State, how: &Arranged) -> Vec<gtk::Widget> {
    let order = in_turn(root, state, how);
    let had: Vec<Option<gtk::Widget>> = state.order.borrow().iter().map(|leaf| leaf.upgrade()).collect();
    let same =
        had.len() == order.len() && had.iter().all(|leaf| leaf.as_ref().is_some_and(|leaf| order.contains(leaf)));
    if !same {
        state.fresh.set(true);
    }
    *state.order.borrow_mut() = order.iter().map(|leaf| leaf.downgrade()).collect();
    order
}

/// The panes of `order` as the arrangement places them: each with the
/// others of a stack someone made, but for those it stacks itself, which
/// it places one by one.
fn units(order: &[gtk::Widget], how: &Arranged) -> Vec<Vec<gtk::Widget>> {
    let mut groups: Vec<Vec<gtk::Widget>> = Vec::new();
    for leaf in order {
        let holder = made_stack(leaf);
        match groups.last_mut() {
            Some(last) if holder.is_some() && made_stack(&last[0]) == holder => last.push(leaf.clone()),
            _ => groups.push(vec![leaf.clone()]),
        }
    }
    let one_by_one = match how.arrangement {
        Arrangement::Monocle => 0,
        Arrangement::Deck => how.mains_of(groups.len()),
        _ => return groups,
    };
    let rest = groups.split_off(one_by_one);
    groups.extend(rest.into_iter().flatten().map(|leaf| vec![leaf]));
    groups
}

/// What the tree under `w` lays out, by the places of `units`. `None` when
/// it holds something that isn't one of them.
fn read(w: &gtk::Widget, units: &[Vec<gtk::Widget>]) -> Option<Plan> {
    let alone = |leaf: &gtk::Widget| units.iter().position(|unit| unit.len() == 1 && unit[0] == *leaf);
    if is_leaf(w) {
        return alone(w).map(Plan::Item);
    }
    if stack::is_stack(w) {
        let members = stack::members(w);
        if w.has_css_class(OWN) {
            return members.iter().map(alone).collect::<Option<Vec<usize>>>().map(Plan::Stack);
        }
        return units.iter().position(|unit| *unit == members).map(Plan::Item);
    }
    // Dividers going one way are one run, whichever side of another
    // each is on.
    let paned = w.downcast_ref::<gtk::Paned>()?;
    let down = paned.orientation() == gtk::Orientation::Vertical;
    let mut parts = Vec::new();
    for side in [paned.start_child()?, paned.end_child()?] {
        match read(&side, units)? {
            Plan::Split { down: inner, parts: more } if inner == down => parts.extend(more),
            other => parts.push((0.0, other)),
        }
    }
    Some(Plan::Split { down, parts })
}

/// Has the tab whose root is `root` laid out as its arrangement says, if
/// it's arranged: the tree is fitted to its panes when one has come or
/// gone, and otherwise the main pane's share is taken from where its
/// divider is.
pub fn keep(root: &gtk::Widget) {
    let Some(state) = state_of(root) else { return };
    let Some(how) = state.how.get() else { return };
    if state.busy.get() {
        return;
    }
    let Some(tree) = pane_tree(root).downcast::<gtk::Box>().ok() else { return };
    let order = reconcile(root, &state, &how);
    if order.is_empty() {
        return;
    }
    let units = units(&order, &how);
    let Some(wanted) = how.plan(units.len()) else { return };
    let waiting = !state.pending.borrow().is_empty() || state.fresh.take();
    let now = tree.first_child().and_then(|top| read(&top, &units));
    if !waiting && now.is_some_and(|now| now.same(&wanted)) {
        capture(root, &state, &how);
        return;
    }
    reflow(root, &tree, &state, &units, &wanted);
}

/// The divider between the main panes and the rest of the tab whose root
/// is `root`, laid out as `how` arranges it: the one over all its panes,
/// when they're on either side of it the way the main pane's side says.
fn main_divider(root: &gtk::Widget, how: &Arranged) -> Option<gtk::Paned> {
    let along = if how.side.beside() { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical };
    let top = pane_tree(root).first_child().and_downcast::<gtk::Paned>()?;
    (how.arrangement.has_main() && top.orientation() == along).then_some(top)
}

/// Takes the main pane's share from where its divider is, as it was
/// dragged or moved from the keyboard.
fn capture(root: &gtk::Widget, state: &State, how: &Arranged) {
    if root.has_css_class(super::MAXIMIZED) {
        return;
    }
    let Some(divider) = main_divider(root, how) else { return };
    let size = extent(&divider);
    if size <= 1 && pending_share(&divider).is_none() {
        return;
    }
    let first = share_of(&divider);
    let share = if how.side.after() { 1.0 - first } else { first };
    // Not for the pixel a share rounds to.
    if pending_share(&divider).is_none() && (share - how.share).abs() * f64::from(size) < 1.5 {
        return;
    }
    let share = ((share * 1000.0).round() / 1000.0).clamp(*SHARES.start(), *SHARES.end());
    if (share - how.share).abs() > f64::EPSILON {
        state.how.set(Some(Arranged { share, ..*how }));
    }
}

/// A divider of a tab was dragged. In a tab an arrangement places the
/// panes of, the one beside its main pane gives that pane its share, and
/// any other is the tab laid out by hand from there.
pub(super) fn dragged(paned: &gtk::Paned) {
    if let Some(root) = root_of(paned.upcast_ref()).filter(|root| places(root) && !is_main_divider(root, paned)) {
        overrule(&root);
    }
}

/// Takes `w` out of what holds it in a tab's tree, which is left with
/// nothing in its place.
fn lift(w: &gtk::Widget) {
    let Some(parent) = w.parent() else { return };
    if let Some(paned) = parent.downcast_ref::<gtk::Paned>() {
        if paned.start_child().as_ref() == Some(w) {
            paned.set_start_child(gtk::Widget::NONE);
        } else {
            paned.set_end_child(gtk::Widget::NONE);
        }
    } else if parent.is::<Strip>() {
        w.unparent();
    } else if let Some(holder) = parent.downcast_ref::<gtk::Box>() {
        holder.remove(w);
    }
}

/// Where something is in a tab's tree: the top of it, or a side of a
/// divider.
#[derive(PartialEq)]
enum Slot {
    Top,
    Start(gtk::Paned),
    End(gtk::Paned),
}

fn slot_of(w: &gtk::Widget, tree: &gtk::Box) -> Option<Slot> {
    let parent = w.parent()?;
    if parent == *tree.upcast_ref::<gtk::Widget>() {
        return Some(Slot::Top);
    }
    let paned = parent.downcast::<gtk::Paned>().ok()?;
    Some(if paned.start_child().as_ref() == Some(w) { Slot::Start(paned) } else { Slot::End(paned) })
}

/// The tree under `w` as it is, for `fit`.
fn old_of(w: Option<gtk::Widget>) -> Old<gtk::Widget, gtk::Paned> {
    let Some(w) = w else { return Old::Empty };
    match w.downcast_ref::<gtk::Paned>() {
        Some(paned) => Old::Pair {
            paned: paned.clone(),
            down: paned.orientation() == gtk::Orientation::Vertical,
            start: Box::new(old_of(paned.start_child())),
            end: Box::new(old_of(paned.end_child())),
        },
        None => Old::Leaf(w),
    }
}

/// What `plan` wants of `units`, for `fit`: each pane, or the stack it's
/// in, and for the panes the plan stacks, `own`.
fn want_of(plan: &Plan, units: &[Vec<gtk::Widget>], own: Option<&gtk::Widget>) -> Option<Want<gtk::Widget>> {
    match plan {
        Plan::Item(place) => units.get(*place)?.first().map(|leaf| Want::Leaf(place_of(leaf))),
        Plan::Stack(_) => own.cloned().map(Want::Leaf),
        Plan::Split { down, parts } => {
            let parts: Vec<(f64, Want<gtk::Widget>)> =
                parts.iter().filter_map(|(share, part)| Some((*share, want_of(part, units, own)?))).collect();
            (!parts.is_empty()).then_some(Want::Run { down: *down, parts })
        }
    }
}

/// The dividers `new` is to have that the tree has none for, made.
fn made(new: New<gtk::Widget, gtk::Paned>) -> New<gtk::Widget, gtk::Paned> {
    match new {
        New::Pair { paned, down, share, start, end } => {
            let orientation = if down { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal };
            New::Pair {
                paned: Some(paned.unwrap_or_else(|| new_paned(orientation))),
                down,
                share,
                start: Box::new(made(*start)),
                end: Box::new(made(*end)),
            }
        }
        leaf => leaf,
    }
}

/// What's at the top of `new`: a pane or stack, or a divider.
fn top_of(new: &New<gtk::Widget, gtk::Paned>) -> Option<gtk::Widget> {
    match new {
        New::Leaf(w) => Some(w.clone()),
        New::Pair { paned, .. } => paned.clone().map(|paned| paned.upcast()),
    }
}

/// Where everything in `new` is to be, `new` itself at `slot`.
fn slots(new: &New<gtk::Widget, gtk::Paned>, slot: Slot, out: &mut Vec<(gtk::Widget, Slot)>) {
    let Some(top) = top_of(new) else { return };
    out.push((top, slot));
    if let New::Pair { paned: Some(paned), start, end, .. } = new {
        slots(start, Slot::Start(paned.clone()), out);
        slots(end, Slot::End(paned.clone()), out);
    }
}

/// Has the dividers of `new` hold what they're to hold, everything that
/// moves being out of where it was, and their sides share them as it
/// says. A divider already where its share has it is left there.
fn attach(new: &New<gtk::Widget, gtk::Paned>) -> Option<gtk::Widget> {
    let New::Pair { paned: Some(paned), share, start, end, .. } = new else { return top_of(new) };
    let (start, end) = (attach(start)?, attach(end)?);
    if paned.start_child().as_ref() != Some(&start) {
        paned.set_start_child(Some(&start));
    }
    if paned.end_child().as_ref() != Some(&end) {
        paned.set_end_child(Some(&end));
    }
    let size = f64::from(extent(paned));
    let there =
        size > 1.0 && pending_share(paned).is_none() && (f64::from(paned.position()) - size * share).abs() < 1.5;
    if !there {
        share_soon(paned, *share, 0);
    }
    Some(paned.clone().upcast())
}

/// Shows of what's under `w` only what has one of `shown` in it, as a
/// maximized pane hides the rest. Whether it has one.
fn show_only(w: &gtk::Widget, shown: &[gtk::Widget]) -> bool {
    let has = if is_leaf(w) {
        shown.contains(w)
    } else if stack::is_stack(w) {
        stack::members(w).iter().any(|pane| shown.contains(pane))
    } else {
        // Each of them, whatever the ones before it have.
        let mut has = false;
        for child in std::iter::successors(w.first_child(), |c| c.next_sibling()).collect::<Vec<_>>() {
            has |= show_only(&child, shown);
        }
        has
    };
    if w.is_visible() != has {
        w.set_visible(has);
    }
    has
}

/// The panes of the tab whose root is `root` that a maximized pane
/// doesn't hide, while one hides others.
fn shown_of(root: &gtk::Widget) -> Option<Vec<gtk::Widget>> {
    let all = every(root);
    let shown: Vec<gtk::Widget> = all.iter().filter(|leaf| !hidden_in(root, leaf)).cloned().collect();
    (shown.len() < all.len()).then_some(shown)
}

/// The stack that stays the arrangement's own for it to stack `panes`
/// in, and the stacks that come apart for that. Its own is the one it
/// made before, or one someone made of some of `panes`; the others it
/// made come apart, and those of panes it now stacks itself. Without
/// `panes` it has none.
fn stacks_for(tree: &gtk::Box, panes: &[gtk::Widget]) -> (Option<gtk::Widget>, Vec<gtk::Widget>) {
    let mut holders = own_stacks(tree.upcast_ref());
    for holder in panes.iter().filter_map(stack::holder_of) {
        if !holders.contains(&holder) {
            holders.push(holder);
        }
    }
    let kept = match panes.is_empty() {
        true => None,
        false => holders.iter().find(|holder| holder.has_css_class(OWN)).or(holders.first()).cloned(),
    };
    holders.retain(|holder| Some(holder) != kept.as_ref());
    (kept, holders)
}

/// Has the stack the arrangement makes hold `panes`, and gives it: `kept`
/// with what was in it staying in it, else a new one, once the stacks of
/// `apart` have come apart (see `stacks_for`).
fn stack_of(
    root: &gtk::Widget,
    panes: &[gtk::Widget],
    kept: Option<gtk::Widget>,
    apart: &[gtk::Widget],
    active: Option<&gtk::Widget>,
) -> Option<gtk::Widget> {
    // Where the first of them had its tabs, and the pane in front there,
    // a stack made new has them too.
    let tabs = apart.first().map_or_else(|| super::headers_of(root).tabs, stack::placement);
    let front = apart.first().and_then(stack::front);
    for holder in apart {
        stack::disband(holder);
    }
    if panes.is_empty() {
        return None;
    }
    for pane in panes.iter().filter(|pane| stack::holder_of(pane).is_none()) {
        lift(pane);
    }
    let stacked = |pane: &&gtk::Widget| panes.contains(pane);
    let holder = match kept {
        Some(holder) => {
            stack::fill(&holder, panes);
            holder
        }
        None => {
            let front = active.filter(stacked).or(front.as_ref().filter(stacked));
            let at = front.and_then(|front| panes.iter().position(|pane| pane == front)).unwrap_or(0);
            stack::build(panes, &[], at, tabs)?
        }
    };
    holder.add_css_class(OWN);
    Some(holder)
}

/// Lays the tree of the tab whose root is `root` out as `plan` says of
/// `units`, moving only what has another place in it: the rest stays
/// under the dividers it's under, on screen and with the focus if it had
/// it. A pane that's maximized stays so.
fn reflow(root: &gtk::Widget, tree: &gtk::Box, state: &State, units: &[Vec<gtk::Widget>], plan: &Plan) {
    state.busy.set(true);
    let typing = tree.root().and_then(|window| window.focus()).filter(|focus| focus.is_ancestor(tree));
    let holds_focus = |w: &gtk::Widget| typing.as_ref().is_some_and(|focus| focus == w || focus.is_ancestor(w));
    let active = units.iter().flatten().find(|leaf| leaf.has_css_class("active")).cloned();
    let shown = shown_of(root);
    let mut blurred = false;
    // The panes it stacks itself: those that come to its stack or leave
    // it lose the focus on the way.
    let stacked: Vec<gtk::Widget> =
        plan.stacked().iter().filter_map(|place| units.get(*place)?.first().cloned()).collect();
    let (kept, apart) = stacks_for(tree, &stacked);
    let stays = |pane: &gtk::Widget| match stack::holder_of(pane) {
        Some(holder) => !apart.contains(&holder) && stacked.contains(pane) == (Some(&holder) == kept.as_ref()),
        None => !stacked.contains(pane),
    };
    if units.iter().flatten().any(|pane| holds_focus(pane) && !stays(pane)) {
        unfocus(tree.upcast_ref());
        blurred = true;
    }
    let own = stack_of(root, &stacked, kept, &apart, active.as_ref());
    // Its stack has its panes in their tabs' order, which a pane's tab
    // under another's can have differ from the one asked for.
    if let Some(holder) = &own {
        let members = stack::members(holder);
        let mut order: Vec<gtk::Widget> = state.order.borrow().iter().filter_map(|leaf| leaf.upgrade()).collect();
        if let Some(first) = order.iter().position(|leaf| members.contains(leaf)) {
            order.retain(|leaf| !members.contains(leaf));
            order.splice(first.min(order.len())..first.min(order.len()), members);
            *state.order.borrow_mut() = order.iter().map(|leaf| leaf.downgrade()).collect();
        }
    }
    state.pending.borrow_mut().clear();
    // Of two things that could stay, the one with the focus does, then
    // one that shows a program's windows, which are slow to come back.
    let weight = |w: &gtk::Widget| {
        let panes = if stack::is_stack(w) { stack::members(w) } else { vec![w.clone()] };
        let apps = panes.iter().filter(|pane| super::find::<insulr_compositor::AppView>(pane).is_some()).count();
        panes.len().max(1) + 20 * apps + if holds_focus(w) { 1000 } else { 0 }
    };
    let new = want_of(plan, units, own.as_ref())
        .and_then(|want| fit::fit(&old_of(tree.first_child()), &want, &weight))
        .map(made);
    if let Some(new) = new {
        let mut all = Vec::new();
        slots(&new, Slot::Top, &mut all);
        let moved: Vec<&gtk::Widget> = all
            .iter()
            .filter(|(w, slot)| w.parent().is_some() && slot_of(w, tree).as_ref() != Some(slot))
            .map(|(w, _)| w)
            .collect();
        if !blurred && moved.iter().any(|w| holds_focus(w)) {
            unfocus(tree.upcast_ref());
            blurred = true;
        }
        for w in &moved {
            lift(w);
        }
        if let Some(top) = attach(&new)
            && tree.first_child().as_ref() != Some(&top)
        {
            while let Some(child) = tree.first_child() {
                tree.remove(&child);
            }
            tree.append(&top);
        }
    }
    // What a maximized pane hid stays hidden, and what comes behind it.
    if let (Some(shown), Some(top)) = (shown, tree.first_child())
        && !show_only(&top, &shown)
    {
        restore(root);
    }
    state.busy.set(false);
    if let Some(active) = active {
        stack::bring(&active);
        // What had the focus has it again: a pane's terminal, or the
        // entry someone was typing in.
        let back = blurred && typing.is_some_and(|typing| typing.is_ancestor(tree) && typing.grab_focus());
        if blurred && !back {
            focus(&active);
        }
    }
    mark_maximized(root);
    renumber_soon(root);
}

/// Puts `new`, a pane in no tab yet or a stack of them, in the arranged
/// tab whose root is `root`, after `anchor` in its order: after the last
/// pane of `anchor`'s stack, when that's one someone made.
pub(super) fn add(root: &gtk::Widget, anchor: &gtk::Widget, new: &gtk::Widget) {
    let state = state(root);
    let Some(how) = state.how.get() else { return };
    let mut order = reconcile(root, &state, &how);
    let comes = if stack::is_stack(new) { stack::members(new) } else { vec![new.clone()] };
    let after = made_stack(anchor).and_then(|holder| stack::members(&holder).pop()).unwrap_or_else(|| anchor.clone());
    order.retain(|leaf| !comes.contains(leaf));
    let at = order.iter().position(|leaf| *leaf == after).map_or(order.len(), |at| at + 1);
    order.splice(at..at, comes.iter().cloned());
    *state.order.borrow_mut() = order.iter().map(|leaf| leaf.downgrade()).collect();
    state.pending.borrow_mut().extend(comes);
    // Made from the pane that's maximized, it would come out of sight.
    if shown_of(root).is_some_and(|shown| shown.contains(anchor)) {
        restore(root);
    }
    keep(root);
}

/// Takes `leaf`, a pane or a stack someone made, out of the arranged tab
/// whose root is `root`, which is laid out again without it. The focus
/// stays where it is unless `leaf` had it: then the pane that takes its
/// place has it. False when it's all the tab has.
pub(super) fn remove(root: &gtk::Widget, leaf: &gtk::Widget) -> bool {
    let Some(state) = state_of(root) else { return false };
    let Some(how) = state.how.get() else { return false };
    let Some(tree) = pane_tree(root).downcast::<gtk::Box>().ok() else { return false };
    let goes = if stack::is_stack(leaf) { stack::members(leaf) } else { vec![leaf.clone()] };
    let order = reconcile(root, &state, &how);
    let Some(at) = order.iter().position(|pane| goes.contains(pane)) else { return false };
    let stay: Vec<gtk::Widget> = order.iter().filter(|pane| !goes.contains(pane)).cloned().collect();
    if stay.is_empty() {
        return false;
    }
    let focused = focus_within(leaf);
    let active = goes.iter().any(|pane| pane.has_css_class("active"));
    let others: Vec<gtk::Widget> = super::stacked(leaf).into_iter().filter(|pane| pane != leaf).collect();
    let next = match others.first() {
        // One pane of a stack: the one after it comes forward there.
        Some(other) => {
            stack::take(leaf);
            super::front_of(other)
        }
        None => {
            if focused {
                unfocus(tree.upcast_ref());
            }
            lift(leaf);
            super::front_of(stay.get(at).or(stay.last()).expect("a pane stays"))
        }
    };
    keep(root);
    if focused {
        focus(&next);
    } else if active && !every(root).iter().any(|pane| pane.has_css_class("active")) {
        super::mark_active(&next);
    }
    true
}

/// Takes `leaf` out of the stack someone made that it's in, in the
/// arranged tab whose root is `root`, which keeps its arrangement: the
/// pane has a place of its own beside the stack's, after it or with
/// `before` before it. False when it's in none, or in the arrangement's
/// own, which has no way to leave a pane out.
pub(super) fn unstack(root: &gtk::Widget, leaf: &gtk::Widget, before: bool) -> bool {
    let Some(state) = state_of(root) else { return false };
    let Some(how) = state.how.get() else { return false };
    let Some(holder) = made_stack(leaf) else { return false };
    let others: Vec<gtk::Widget> = stack::members(&holder).into_iter().filter(|pane| pane != leaf).collect();
    if others.is_empty() {
        return false;
    }
    let Some(tree) = pane_tree(root).downcast::<gtk::Box>().ok() else { return false };
    let mut order = reconcile(root, &state, &how);
    // Before a pane with the focus leaves what holds it: a divider keeps
    // track of where the focus was.
    if focus_within(&holder) {
        unfocus(tree.upcast_ref());
    }
    match others.as_slice() {
        // The stack is no more: each of the two has a place of its own,
        // and is put there once.
        [other] => {
            stack::disband(&holder);
            state.pending.borrow_mut().push(other.clone());
        }
        _ => {
            stack::take(leaf);
        }
    }
    order.retain(|pane| pane != leaf);
    let at = match before {
        true => order.iter().position(|pane| others.contains(pane)),
        false => order.iter().rposition(|pane| others.contains(pane)).map(|at| at + 1),
    };
    order.insert(at.unwrap_or(order.len()).min(order.len()), leaf.clone());
    *state.order.borrow_mut() = order.iter().map(|pane| pane.downgrade()).collect();
    state.pending.borrow_mut().push(leaf.clone());
    keep(root);
    true
}

/// What's under `w` split in two along the way a main pane on `how`'s
/// side lies: what comes first there, and what's last, across the divider
/// that goes that way or, in a tab that scrolls sideways, in its last
/// column. `None` when nothing divides it that way.
fn ends(w: &gtk::Widget, how: &Arranged) -> Option<(Vec<gtk::Widget>, gtk::Widget)> {
    let along = if how.side.beside() { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical };
    if let Some(paned) = w.downcast_ref::<gtk::Paned>().filter(|paned| paned.orientation() == along) {
        return Some((paned.start_child().into_iter().collect(), paned.end_child()?));
    }
    if w.is::<Strip>() {
        let mut columns = strip::children(w);
        let last = columns.pop()?;
        return match columns.is_empty() {
            // Its one column may be divided the way a strip isn't.
            true => ends(&last, how),
            false => how.side.beside().then_some((columns, last)),
        };
    }
    None
}

/// The panes under `w` in the arrangement's order, read off where they
/// are: the main panes first, then the rest. With the main pane on the
/// right or the bottom, those are the ones last that way.
fn in_order(w: &gtk::Widget, how: &Arranged) -> Vec<gtk::Widget> {
    let leaves = |w: &gtk::Widget| {
        let mut out = Vec::new();
        super::collect_leaves(w, true, &mut out);
        out
    };
    match ends(w, how).filter(|_| how.arrangement.has_main() && how.side.after()) {
        Some((first, last)) => leaves(&last).into_iter().chain(first.iter().flat_map(leaves)).collect(),
        None => leaves(w),
    }
}

/// Takes the order of the arranged tab whose root is `root` from where its
/// panes are, after two changed places or one moved among the tabs of a
/// stack, and has it laid out again.
pub fn adopt(root: &gtk::Widget) {
    let Some(state) = state_of(root) else { return };
    let Some(how) = state.how.get() else { return };
    *state.order.borrow_mut() = laid_out(root, &how).iter().map(|leaf| leaf.downgrade()).collect();
    keep(root);
}

/// Where a new pane made from `leaf` would go in its tab, in shares of
/// the tab, when an arrangement places its panes.
pub fn landing(leaf: &gtk::Widget) -> Option<(gtk::Widget, Rect)> {
    let root = root_of(leaf)?;
    let state = state_of(&root)?;
    let how = state.how.get()?;
    let units = units(&in_turn(&root, &state, &how), &how);
    // Among the panes it stacks, the place after its own; else the one
    // after its stack's.
    let mine = units.iter().position(|unit| unit.contains(leaf))?;
    let plan = how.plan(units.len() + 1)?;
    let rect = plan.rects().into_iter().find(|(place, _)| *place == mine + 1).map(|(_, rect)| rect)?;
    Some((pane_tree(&root), rect))
}

/// The first pane of the arranged tab whose root is `root`, which is its
/// main pane where its arrangement has one: of a stack someone made
/// there, the one in front.
pub fn main_of(root: &gtk::Widget) -> Option<gtk::Widget> {
    let state = state_of(root)?;
    let how = state.how.get()?;
    in_turn(root, &state, &how).first().map(super::front_of)
}

/// The panes of the arranged tab whose root is `root` in its order, each
/// with the others of a stack someone made there.
pub fn arranged_places(root: &gtk::Widget) -> Vec<Vec<gtk::Widget>> {
    let Some(state) = state_of(root) else { return Vec::new() };
    let Some(how) = state.how.get() else { return Vec::new() };
    units(&in_turn(root, &state, &how), &how)
}

/// How the panes of a tab were laid out and arranged, to put them back
/// (see `remember`).
pub struct Kept {
    shape: Shape,
    panes: Vec<glib::WeakRef<gtk::Widget>>,
    how: Option<Arranged>,
    last: Option<Arranged>,
    order: Vec<glib::WeakRef<gtk::Widget>>,
}

impl Kept {
    /// Whether an arrangement placed the tab's panes then.
    pub fn arranged(&self) -> bool {
        self.how.is_some()
    }
}

/// How the panes of the tab whose root is `root` are laid out and
/// arranged now. `None` when it has none.
pub fn remember(root: &gtk::Widget) -> Option<Kept> {
    let panes = RefCell::new(Vec::new());
    let shape = super::shape(root, &|leaf| {
        let mut panes = panes.borrow_mut();
        panes.push(leaf.downgrade());
        Some(Shape::Planned(panes.len() - 1))
    })?;
    let state = state_of(root);
    Some(Kept {
        shape,
        panes: panes.into_inner(),
        how: state.as_ref().and_then(|state| state.how.get()),
        last: state.as_ref().and_then(|state| state.last.get()),
        order: state.map(|state| state.order.borrow().clone()).unwrap_or_default(),
    })
}

/// Lays the panes of the tab whose root is `root` out as `kept` has them,
/// arranged as they were then. A pane gone since is left out, and one
/// come since stays: where its arrangement puts it, or last in a tab
/// laid out by hand.
pub fn put_back(root: &gtk::Widget, kept: Kept) {
    let Some(tree) = pane_tree(root).downcast::<gtk::Box>().ok() else { return };
    let state = state(root);
    // An arrangement lays them out as it did, from their order then.
    if let Some(how) = kept.how {
        restore(root);
        state.how.set(Some(how));
        state.last.set(kept.last);
        *state.order.borrow_mut() = kept.order;
        state.fresh.set(true);
        keep(root);
        changed(root);
        return;
    }
    let now = every(root);
    let panes: Vec<Option<gtk::Widget>> =
        kept.panes.iter().map(|leaf| leaf.upgrade().filter(|leaf| now.contains(leaf))).collect();
    let come: Vec<gtk::Widget> = now.iter().filter(|leaf| !panes.contains(&Some((*leaf).clone()))).cloned().collect();
    state.busy.set(true);
    let focused = focus_within(tree.upcast_ref());
    let active = now.iter().find(|leaf| leaf.has_css_class("active")).cloned();
    unfocus(tree.upcast_ref());
    release(root, &state);
    restore(root);
    for leaf in &now {
        if let Some(holder) = stack::holder_of(leaf) {
            stack::disband(&holder);
        }
        lift(leaf);
    }
    while let Some(child) = tree.first_child() {
        tree.remove(&child);
    }
    let built = super::build(&kept.shape, &mut |pane| match pane {
        Shape::Planned(at) => panes.get(*at).cloned().flatten(),
        _ => None,
    });
    match built {
        Some(top) => tree.append(&top),
        None => come.first().into_iter().for_each(|first| tree.append(first)),
    }
    state.last.set(kept.last);
    state.busy.set(false);
    // Those come since, beside the last of the others.
    for leaf in come.iter().filter(|leaf| leaf.parent().is_none()) {
        if let Some(last) = every(root).last() {
            super::split(last, leaf, super::Direction::Right);
        }
    }
    if let Some(active) = active {
        match focused {
            true => focus(&active),
            false => {
                stack::bring(&active);
            }
        }
    }
    mark_maximized(root);
    renumber_soon(root);
    changed(root);
}

/// Moves the main pane of the tab whose root is `root` to the next side,
/// clockwise or not. False when its arrangement has none.
pub fn turn(root: &gtk::Widget, clockwise: bool) -> bool {
    let Some(how) = state_of(root).and_then(|state| state.how.get()).filter(|how| how.arrangement.has_main()) else {
        return false;
    };
    arrange(root, Arranged { side: how.side.turned(clockwise), ..how });
    true
}

/// `items` each moved along one place, the last to the first, or with
/// `along` false the other way, the first to the last.
fn shifted<T: Clone>(items: &[T], along: bool) -> Vec<T> {
    let mut moved = items.to_vec();
    if moved.len() > 1 {
        match along {
            true => moved.rotate_right(1),
            false => moved.rotate_left(1),
        }
    }
    moved
}

/// Moves each pane of the arranged tab whose root is `root` along one
/// place in its order, clockwise or back: the first to the second and the
/// last to the first. A stack someone made moves as one, where the
/// arrangement keeps it. False when the tab isn't arranged.
pub fn shift(root: &gtk::Widget, clockwise: bool) -> bool {
    let Some(state) = state_of(root) else { return false };
    let Some(how) = state.how.get() else { return false };
    let order = reconcile(root, &state, &how);
    let moved: Vec<gtk::Widget> = shifted(&units(&order, &how), clockwise).into_iter().flatten().collect();
    *state.order.borrow_mut() = moved.iter().map(|leaf| leaf.downgrade()).collect();
    // What a maximized pane hides is shown, for the panes to be seen
    // moving along.
    restore(root);
    keep(root);
    true
}

/// Gives the main pane of the tab whose root is `root` `share` of it.
/// False when its arrangement has none.
pub fn set_share(root: &gtk::Widget, share: f64) -> bool {
    let Some(how) = state_of(root).and_then(|state| state.how.get()).filter(|how| how.arrangement.has_main()) else {
        return false;
    };
    arrange(root, Arranged { share, ..how });
    true
}

/// Whether `paned` is the divider between the main panes and the rest of
/// an arranged tab.
pub(super) fn is_main_divider(root: &gtk::Widget, paned: &gtk::Paned) -> bool {
    let how = state_of(root).and_then(|state| state.how.get());
    how.is_some_and(|how| main_divider(root, &how).as_ref() == Some(paned))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn how(arrangement: Arrangement) -> Arranged {
        Arranged { arrangement, ..Arranged::default() }
    }

    /// The rects of `plan` by place, which tile the tab unless it stacks
    /// some.
    fn tiles(plan: &Plan, n: usize) -> Vec<Rect> {
        let mut rects = plan.rects();
        rects.sort_by_key(|(place, _)| *place);
        assert_eq!(rects.iter().map(|(place, _)| *place).collect::<Vec<_>>(), (0..n).collect::<Vec<_>>());
        let rects: Vec<Rect> = rects.into_iter().map(|(_, rect)| rect).collect();
        if plan.stacked().is_empty() {
            let area: f64 = rects.iter().map(|r| r.w * r.h).sum();
            assert!((area - 1.0).abs() < 1e-9, "{n} panes cover {area}");
            for (i, a) in rects.iter().enumerate() {
                for b in &rects[i + 1..] {
                    let across = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                    let down = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
                    assert!(across < 1e-9 || down < 1e-9, "{a:?} and {b:?} overlap");
                }
            }
        }
        rects
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_tab_that_is_not_arranged_has_no_plan() {
        assert_eq!(how(Arrangement::Manual).plan(3), None);
        assert_eq!(how(Arrangement::Scroll).plan(3), None);
        for arrangement in [Arrangement::MainStack, Arrangement::Grid, Arrangement::Deck, Arrangement::Monocle] {
            assert_eq!(how(arrangement).plan(0), None);
            assert_eq!(how(arrangement).plan(1), Some(Plan::Item(0)));
        }
    }

    #[test]
    fn the_main_pane_keeps_its_share_however_many_share_the_rest() {
        let main = how(Arrangement::MainStack);
        for n in 2..=9 {
            let rects = tiles(&main.plan(n).unwrap(), n);
            assert!(close(rects[0].w, 0.55) && close(rects[0].h, 1.0) && close(rects[0].x, 0.0), "{:?}", rects[0]);
            for rest in &rects[1..] {
                assert!(close(rest.x, 0.55) && close(rest.w, 0.45) && close(rest.h, 1.0 / (n - 1) as f64));
            }
        }
    }

    #[test]
    fn the_main_pane_goes_on_any_side() {
        let on = |side| Arranged { side, share: 0.6, ..how(Arrangement::MainStack) };
        let right = tiles(&on(MainSide::Right).plan(3).unwrap(), 3);
        assert!(close(right[0].x, 0.4) && close(right[0].w, 0.6) && close(right[1].x, 0.0));
        let top = tiles(&on(MainSide::Top).plan(3).unwrap(), 3);
        assert!(close(top[0].y, 0.0) && close(top[0].h, 0.6) && close(top[0].w, 1.0));
        // Under it, the rest are side by side.
        assert!(close(top[1].y, 0.6) && close(top[1].w, 0.5) && close(top[2].x, 0.5));
        let bottom = tiles(&on(MainSide::Bottom).plan(3).unwrap(), 3);
        assert!(close(bottom[0].y, 0.4) && close(bottom[0].h, 0.6) && close(bottom[1].y, 0.0));
        // Clockwise from the left: the top, the right, the bottom.
        assert_eq!(MainSide::Left.turned(true), MainSide::Top);
        assert_eq!(MainSide::Top.turned(true), MainSide::Right);
        assert_eq!(MainSide::Left.turned(false), MainSide::Bottom);
    }

    #[test]
    fn several_panes_can_be_main() {
        let two = Arranged { mains: 2, ..how(Arrangement::MainStack) };
        let rects = tiles(&two.plan(5).unwrap(), 5);
        assert!(close(rects[0].h, 0.5) && close(rects[1].y, 0.5) && close(rects[1].w, 0.55));
        assert!(close(rects[2].h, 1.0 / 3.0) && close(rects[4].x, 0.55));
        // With no more panes than are main, they have the tab between them.
        let rects = tiles(&two.plan(2).unwrap(), 2);
        assert!(close(rects[0].w, 1.0) && close(rects[0].h, 0.5));
    }

    #[test]
    fn a_grid_has_equal_shares_and_stretches_a_short_last_row() {
        let grid = how(Arrangement::Grid);
        let shape = |n: usize| -> Vec<usize> {
            match grid.plan(n).unwrap() {
                Plan::Split { down: true, parts } => parts
                    .iter()
                    .map(|(_, row)| match row {
                        Plan::Split { down: false, parts } => parts.len(),
                        _ => 1,
                    })
                    .collect(),
                Plan::Split { down: false, parts } => vec![parts.len()],
                Plan::Item(_) => vec![1],
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(shape(2), [2]);
        assert_eq!(shape(3), [2, 1]);
        assert_eq!(shape(4), [2, 2]);
        assert_eq!(shape(5), [3, 2]);
        assert_eq!(shape(7), [3, 3, 1]);
        assert_eq!(shape(9), [3, 3, 3]);
        assert_eq!(shape(10), [4, 4, 2]);
        for n in 1..=12 {
            tiles(&grid.plan(n).unwrap(), n);
        }
        let five = tiles(&grid.plan(5).unwrap(), 5);
        assert!(close(five[0].w, 1.0 / 3.0) && close(five[3].w, 0.5) && close(five[3].h, 0.5));
    }

    #[test]
    fn a_grid_given_columns_adds_rows() {
        let rows = |columns: usize, n: usize| -> Vec<usize> {
            match (Arranged { columns, ..how(Arrangement::Grid) }).plan(n).unwrap() {
                Plan::Split { down: true, parts } => parts
                    .iter()
                    .map(|(_, row)| match row {
                        Plan::Split { down: false, parts } => parts.len(),
                        _ => 1,
                    })
                    .collect(),
                Plan::Split { down: false, parts } => vec![parts.len()],
                Plan::Item(_) => vec![1],
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(rows(3, 2), [2]);
        assert_eq!(rows(3, 5), [3, 2]);
        assert_eq!(rows(3, 7), [3, 3, 1]);
        assert_eq!(rows(1, 3), [1, 1, 1]);
        assert_eq!(rows(2, 5), [2, 2, 1]);
        let tall = tiles(&(Arranged { columns: 1, ..how(Arrangement::Grid) }).plan(3).unwrap(), 3);
        assert!(close(tall[0].w, 1.0) && close(tall[2].y, 2.0 / 3.0));
    }

    #[test]
    fn a_deck_stacks_all_but_the_main_pane() {
        let deck = how(Arrangement::Deck);
        let beside = |rest: Plan| Plan::Split { down: false, parts: vec![(0.55, Plan::Item(0)), (0.45, rest)] };
        assert!(deck.plan(4).unwrap().same(&beside(Plan::Stack(vec![1, 2, 3]))));
        // One pane beside the main one is no stack.
        assert!(deck.plan(2).unwrap().same(&beside(Plan::Item(1))));
        let rects = tiles(&deck.plan(4).unwrap(), 4);
        assert!(rects[1..].iter().all(|r| close(r.x, 0.55) && close(r.h, 1.0)));
        assert_eq!(how(Arrangement::Monocle).plan(3), Some(Plan::Stack(vec![0, 1, 2])));
    }

    #[test]
    fn plans_are_the_same_whatever_the_shares() {
        let a = how(Arrangement::MainStack).plan(4).unwrap();
        let b = Arranged { share: 0.7, ..how(Arrangement::MainStack) }.plan(4).unwrap();
        assert!(a.same(&b));
        assert!(!a.same(&how(Arrangement::MainStack).plan(5).unwrap()));
        assert!(!a.same(&Arranged { side: MainSide::Right, ..how(Arrangement::MainStack) }.plan(4).unwrap()));
        assert!(!a.same(&how(Arrangement::Deck).plan(4).unwrap()));
    }

    #[test]
    fn rotating_moves_each_pane_along_one_place() {
        assert_eq!(shifted(&["a", "b", "c", "d"], true), ["d", "a", "b", "c"]);
        assert_eq!(shifted(&["a", "b", "c", "d"], false), ["b", "c", "d", "a"]);
        // There and back, and all the way round, they're where they were.
        let panes = ["a", "b", "c"];
        assert_eq!(shifted(&shifted(&panes, true), false), panes);
        assert_eq!(shifted(&shifted(&shifted(&panes, true), true), true), panes);
        assert_eq!(shifted(&["a", "b"], true), ["b", "a"]);
        assert_eq!(shifted(&["a"], true), ["a"]);
        assert_eq!(shifted::<&str>(&[], false), Vec::<&str>::new());
        // A stack someone made is one of them, and moves whole.
        let places = [vec!["a"], vec!["b", "c"], vec!["d"]];
        let moved: Vec<&str> = shifted(&places, true).into_iter().flatten().collect();
        assert_eq!(moved, ["d", "a", "b", "c"]);
        let back: Vec<&str> = shifted(&places, false).into_iter().flatten().collect();
        assert_eq!(back, ["b", "c", "d", "a"]);
    }

    #[test]
    fn shares_and_main_panes_stay_within_what_a_tab_can_show() {
        let wide = Arranged { share: 2.0, mains: 99, ..how(Arrangement::MainStack) };
        let rects = tiles(&wide.plan(6).unwrap(), 6);
        assert!(close(rects[0].w, 0.9) && close(rects[0].h, 0.25));
        assert!(close(rects[4].w, 0.1));
    }
}
