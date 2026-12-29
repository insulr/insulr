//! Stacks: panes that share one place in a tab's layout, as tabs within a
//! pane. One pane of a stack is in front and the others stay behind it,
//! running, at the same size. A pane alone in its place is in no stack, and
//! is as it always was. A pane stacked on it makes one: a holder takes the
//! place in the tab's tree (see `panes`), with the panes as the pages of a
//! `gtk::Stack` in it. The pane in front lists the stack's panes as tabs in
//! its header, where its title is, or the holder lists them down a side:
//! each stack has them where its button put them, as a browser pane has its
//! tabs, and a new stack starts as the last one was set (see `Headers`).
//! As an accordion, the holder lists every pane but the one in front as a
//! row as wide as the stack, those before it above it and those after it
//! below, so each pane's header is in view, in order, and the one in
//! front is open under its own.
//! Its tabs form a tree as a browser pane's do (see `tabtree`): a pane can
//! be stacked under another's tab, and down a side each is indented under
//! the tab it's under. Along a header they're in the same order, flat.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, glib, graphene};

use super::{
    Command, UNSEEN, Zone, drag_source, dragged, drags_stack, drop_on, focus, focus_within, header_of, header_part,
    headers_of, host_of, mark_active, on_divider_dragged, renumber_soon, root_of, set_class, title, view_of,
};
use crate::data::Key;
use crate::i18n::gettext;
use crate::settings::StackTabs;
use crate::tabtree::{self, Node, Place};
use crate::transition::{Kind, Transition};
use crate::{shortcuts, switcher, tablist, window};

/// What holds the panes of a stack.
pub(super) const CLASS: &str = "pane-stack";
/// Its `gtk::Stack`, which the panes are pages of.
const PAGES: &str = "pane-pages";
/// On a holder: its parts.
const PARTS: Key<Rc<Parts>> = Key::new("insulr-stack");
/// A pane's tab, in a header or down a holder's side, and its pane on it.
pub(super) const TAB: &str = "pane-tab";
const TAB_PANE: Key<glib::WeakRef<gtk::Widget>> = Key::new("insulr-tab-pane");
/// On the tab of the pane in front.
const FRONT: &str = "front";
/// On the pane in front while one behind it showed something that hasn't
/// been seen yet.
/// On a tab a dragged pane would go before, and on the last when it would
/// go after them all; on a tab down a side, that it would go after, or
/// under.
const DROP_BEFORE: &str = "drop-before";
const DROP_AFTER: &str = "drop-after";
const DROP_INTO: &str = "drop-into";
/// On a pane of a stack whose tab is under another's: that pane's number
/// (see `super::id`).
const UNDER: Key<u64> = Key::new("insulr-stack-under");
/// What lists the panes of an accordion that aren't in front: those before
/// the one in front, and those after it.
const ROWS: &str = "pane-accordion";
/// On a pane's row there: how far along what it runs is.
const TAB_MARK: &str = "pane-tab-mark";
/// A pane's header's class while it lists the panes of its stack as tabs.
pub(super) const WITH_TABS: &str = "with-tabs";
/// On a pane's row there: what its processes use.
const ROW_USAGE: &str = "pane-row-usage";
/// On a pane: what its row shows it uses, and the figures behind that,
/// for a row made since (see `set_row_usage`).
const USAGE_SHOWN: Key<(Option<crate::usage::Badge>, crate::usage::Figures)> = Key::new("insulr-row-usage");
/// How far the tabs down a side indent each level of the tree.
const INDENT: i32 = 14;
/// How wide the tabs down a holder's side are, unless the window says, and
/// at least.
const LIST_WIDTH: i32 = 160;
const MIN_LIST_WIDTH: i32 = 90;
/// How far a notch of the wheel scrolls a header's tabs.
const WHEEL_STEP: f64 = 60.0;
/// The shortcut that steps where the active pane's stack lists its tabs.
pub const TABS_ID: &str = "stack-tabs";

struct Parts {
    pages: gtk::Stack,
    /// What slides what the panes show as another comes in front.
    moving: Transition,
    /// Where the stack lists its panes as tabs.
    at: Cell<StackTabs>,
    /// The panes' tabs down a side, while the stack has them there.
    list: gtk::Box,
    side: gtk::ScrolledWindow,
    split: gtk::Paned,
    /// The rows of an accordion, above the pane in front and below it.
    above: gtk::Box,
    below: gtk::Box,
    /// How wide the list was last made, as the window had it then.
    width: Cell<i32>,
    /// The panes, in their tabs' order.
    order: RefCell<Vec<gtk::Widget>>,
}

impl Parts {
    fn members(&self) -> Vec<gtk::Widget> {
        let pages = self.pages.upcast_ref::<gtk::Widget>();
        self.order.borrow().iter().filter(|pane| pane.parent().as_ref() == Some(pages)).cloned().collect()
    }

    /// The panes' tabs as a tree, in their order.
    fn nodes(&self) -> Vec<Node> {
        self.members().iter().map(node).collect()
    }

    /// Puts the panes in the order of `nodes`, each under the one it says.
    fn arrange(&self, nodes: &[Node]) {
        let members = self.members();
        let order: Vec<gtk::Widget> = nodes
            .iter()
            .filter_map(|n| {
                let pane = members.iter().find(|pane| super::id(pane) == Some(n.id))?;
                set_under(pane, n.parent);
                Some(pane.clone())
            })
            .collect();
        *self.order.borrow_mut() = order;
    }
}

/// Where a pane stacked on another goes among the stack's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Among {
    /// Beside the other's tab, after those under it.
    Beside,
    /// Under the other's tab, after those under it already.
    Under,
    /// Where it was dropped among them.
    Dropped(tabtree::Drop),
}

/// The pane `pane`'s tab is under, by its number.
fn under(pane: &gtk::Widget) -> Option<u64> {
    UNDER.get(pane)
}

fn set_under(pane: &gtk::Widget, parent: Option<u64>) {
    match parent {
        Some(id) => UNDER.set(pane, id),
        None => UNDER.remove(pane),
    }
}

/// `pane`'s place in its stack's tree.
fn node(pane: &gtk::Widget) -> Node {
    Node { id: super::id(pane).unwrap_or_default(), parent: under(pane) }
}

thread_local! {
    /// Every holder made, to list their tabs again where their windows
    /// have them now.
    static HOLDERS: RefCell<Vec<glib::WeakRef<gtk::Box>>> = RefCell::default();
}

fn parts_of(holder: &gtk::Widget) -> Option<Rc<Parts>> {
    PARTS.get(holder)
}

pub(super) fn is_stack(w: &gtk::Widget) -> bool {
    w.has_css_class(CLASS)
}

/// The holder of the stack `leaf` is in, if it's in one.
pub(super) fn holder_of(leaf: &gtk::Widget) -> Option<gtk::Widget> {
    let pages = leaf.parent().filter(|p| p.has_css_class(PAGES))?;
    std::iter::successors(pages.parent(), |w| w.parent()).find(is_stack)
}

/// The panes of `holder`, in their tabs' order.
pub(super) fn members(holder: &gtk::Widget) -> Vec<gtk::Widget> {
    parts_of(holder).map(|parts| parts.members()).unwrap_or_default()
}

/// The pane of `holder` in front.
pub(super) fn front(holder: &gtk::Widget) -> Option<gtk::Widget> {
    parts_of(holder)?.pages.visible_child()
}

/// A box for a stack's tabs, which a screen reader is told it is.
fn tab_list(orientation: gtk::Orientation, class: &str) -> gtk::Box {
    let list = gtk::Box::builder()
        .orientation(orientation)
        .css_classes([class])
        .accessible_role(gtk::AccessibleRole::TabList)
        .build();
    crate::a11y::name(&list, &gettext("Panes of this stack"));
    list
}

/// A holder that lists its panes' tabs at `at`.
fn new_holder(at: StackTabs) -> gtk::Widget {
    let pages = gtk::Stack::builder().hexpand(true).vexpand(true).css_classes([PAGES]).build();
    let rows = || {
        let rows = tab_list(gtk::Orientation::Vertical, ROWS);
        rows.set_visible(false);
        rows
    };
    let (above, below) = (rows(), rows());
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).vexpand(true).build();
    let moving = Transition::new(&pages);
    column.append(&above);
    column.append(&moving);
    column.append(&below);
    let list = tab_list(gtk::Orientation::Vertical, "pane-tab-list");
    let side = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .width_request(MIN_LIST_WIDTH)
        .visible(false)
        .css_classes(["tab-sidebar", "pane-tab-sidebar"])
        .build();
    let split = gtk::Paned::builder()
        .start_child(&side)
        .end_child(&column)
        .resize_start_child(false)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .position(LIST_WIDTH)
        .hexpand(true)
        .vexpand(true)
        .css_classes(["tab-split"])
        .build();
    let holder = gtk::Box::builder().hexpand(true).vexpand(true).css_classes([CLASS]).build();
    holder.append(&split);
    let parts = Rc::new(Parts {
        pages,
        moving,
        at: Cell::new(at),
        list: list.clone(),
        side: side.clone(),
        split: split.clone(),
        above,
        below,
        width: Cell::new(LIST_WIDTH),
        order: RefCell::default(),
    });
    PARTS.set(&holder, parts);
    // The list's edge drags to resize it, for every stack in the window.
    let weak = holder.downgrade();
    on_divider_dragged(&split, move |width| {
        let Some(front) = weak.upgrade().and_then(|holder| front(holder.upcast_ref())) else { return };
        if let Some(host) = host_of(&front) {
            host(&front, Command::TabsWidth(width));
        }
    });
    // A pane dropped among the tabs down the side goes where it's dropped.
    let drop = gtk::DropTarget::new(glib::BoxedAnyObject::static_type(), gdk::DragAction::MOVE);
    drop.set_preload(true);
    let weak = holder.downgrade();
    drop.connect_motion(glib::clone!(
        #[weak]
        list,
        #[upgrade_or]
        gdk::DragAction::empty(),
        move |drop, x, y| {
            let (Some(holder), Some(side)) = (weak.upgrade(), drop.widget()) else { return gdk::DragAction::empty() };
            let dragged = drop.value().and_then(|value| dragged(&value));
            if dragged.is_some_and(|dragged| view_of(&dragged) != view_of(holder.upcast_ref())) {
                return gdk::DragAction::empty();
            }
            mark_drop(&list, list_drop(&side, &list, x, y));
            gdk::DragAction::MOVE
        }
    ));
    drop.connect_leave(glib::clone!(
        #[weak]
        list,
        move |_| mark_drop(&list, None)
    ));
    let weak = holder.downgrade();
    drop.connect_drop(glib::clone!(
        #[weak]
        list,
        #[upgrade_or]
        false,
        move |drop, value, x, y| {
            mark_drop(&list, None);
            let (Some(holder), Some(side)) = (weak.upgrade(), drop.widget()) else { return false };
            let (Some(target), Some(dragged)) = (front(holder.upcast_ref()), dragged(value)) else { return false };
            if view_of(&dragged) != view_of(&target) {
                return false;
            }
            let Some(host) = host_of(&target) else { return false };
            let among = list_drop(&side, &list, x, y);
            drop_on(&dragged, &target, Zone::Stack, among, drags_stack(value), &host)
        }
    ));
    side.add_controller(drop);
    // Shown in another window than it was made in, as wide as that one
    // has the tabs down a side.
    holder.connect_map(|holder| refresh(holder.upcast_ref()));
    HOLDERS.with_borrow_mut(|holders| {
        holders.retain(|h| h.upgrade().is_some());
        holders.push(holder.downgrade());
    });
    holder.upcast()
}

/// Where among the tabs of `list` a pane dropped at `x`, `y` of `side`,
/// which scrolls it, would go: before a tab, after it or under it, by
/// where on it it's dropped, as in a tab sidebar, else after them all.
fn list_drop(side: &gtk::Widget, list: &gtk::Box, x: f64, y: f64) -> Option<tabtree::Drop> {
    let point = side.compute_point(list, &graphene::Point::new(x as f32, y as f32))?;
    let y = point.y();
    for (i, tab) in children(list).iter().enumerate() {
        let Some(bounds) = tab.compute_bounds(list) else { continue };
        if y >= bounds.y() + bounds.height() {
            continue;
        }
        let h = bounds.height().max(1.0);
        let along = y - bounds.y();
        return Some(if along < h / 4.0 {
            tabtree::Drop::Before(i)
        } else if along > h * 3.0 / 4.0 {
            tabtree::Drop::After(i)
        } else {
            tabtree::Drop::Into(i)
        });
    }
    Some(tabtree::Drop::End)
}

/// Makes a stack of `leaf`, alone in its place till now: a holder there
/// with it in, and its tabs where the last stack's were put.
fn wrap(leaf: &gtk::Widget) -> Option<gtk::Widget> {
    let holder = new_holder(headers_of(leaf).tabs);
    let parts = parts_of(&holder)?;
    let focused = focus_within(leaf);
    // A maximized pane may have hidden it.
    holder.set_visible(leaf.is_visible());
    super::replace(leaf, &holder);
    leaf.set_visible(true);
    parts.order.borrow_mut().push(leaf.clone());
    parts.pages.add_child(leaf);
    if focused {
        focus(leaf);
    }
    Some(holder)
}

/// Gives `holder`'s place to `last`, the one pane left of its stack.
fn dissolve(holder: &gtk::Widget, last: &gtk::Widget) {
    let Some(parts) = parts_of(holder) else { return };
    let focused = focus_within(last);
    parts.order.borrow_mut().clear();
    // Before it leaves the holder, which is about to leave its divider
    // (see `unfocus`).
    super::unfocus(last);
    parts.pages.remove(last);
    last.set_visible(holder.is_visible());
    super::replace(holder, last);
    leave(last);
    if focused {
        focus(last);
    }
}

/// Stacks `new` on `target`, in front of the stack's others with
/// `in_front`, its tab where `among` says.
pub(super) fn add(target: &gtk::Widget, new: &gtk::Widget, among: Among, in_front: bool) {
    let Some(holder) = holder_of(target).or_else(|| wrap(target)) else { return };
    let Some(parts) = parts_of(&holder) else { return };
    let mut nodes = parts.nodes();
    let at = nodes.iter().position(|n| Some(n.id) == super::id(target));
    parts.pages.add_child(new);
    parts.order.borrow_mut().push(new.clone());
    set_under(new, None);
    let place = match (among, at) {
        (Among::Beside, Some(i)) => Some(Place::SiblingOf(i)),
        (Among::Under, Some(i)) => Some(Place::ChildOf(i)),
        _ => None,
    };
    match (among, place) {
        (_, Some(place)) => {
            let (position, parent) = tabtree::place(&nodes, place);
            nodes.insert(position, Node { parent, ..node(new) });
        }
        (Among::Dropped(drop), None) => {
            nodes.push(node(new));
            if let Some(moved) = tabtree::move_subtree(&nodes, nodes.len() - 1, drop) {
                nodes = moved;
            }
        }
        _ => nodes.push(node(new)),
    }
    parts.arrange(&nodes);
    if !in_front || !bring(new) {
        refresh(&holder);
    }
    if let Some(root) = root_of(new) {
        renumber_soon(&root);
    }
}

/// A stack of `panes`, each under the one `under` says by its place, the
/// one at `front` in front and their tabs at `at`, as a tab's layout is
/// put back.
pub(super) fn build(
    panes: &[gtk::Widget],
    under: &[Option<usize>],
    front: usize,
    at: StackTabs,
) -> Option<gtk::Widget> {
    let holder = new_holder(at);
    let parts = parts_of(&holder)?;
    for (i, pane) in panes.iter().enumerate() {
        parts.order.borrow_mut().push(pane.clone());
        parts.pages.add_child(pane);
        let parent = under.get(i).copied().flatten().filter(|&p| p < i).and_then(|p| super::id(&panes[p]));
        set_under(pane, parent);
    }
    let mut nodes = parts.nodes();
    tabtree::normalize(&mut nodes);
    parts.arrange(&nodes);
    if let Some(pane) = panes.get(front) {
        parts.pages.set_visible_child(pane);
    }
    refresh(&holder);
    Some(holder)
}

/// Takes `leaf` out of its stack, the one after it coming forward when it
/// was in front, and the last one left having the place to itself. False
/// when it's in none.
pub(super) fn take(leaf: &gtk::Widget) -> bool {
    let Some(holder) = holder_of(leaf) else { return false };
    let Some(parts) = parts_of(&holder) else { return false };
    let members = parts.members();
    if parts.pages.visible_child().as_ref() == Some(leaf)
        && let Some(at) = members.iter().position(|pane| pane == leaf)
        && let Some(next) = members.get(at + 1).or_else(|| at.checked_sub(1).and_then(|before| members.get(before)))
    {
        let active = leaf.has_css_class("active");
        parts.pages.set_visible_child(next);
        if active {
            mark_active(next);
        }
    }
    // The tabs under its tab go under the one it was under.
    let closed = node(leaf);
    parts.order.borrow_mut().retain(|pane| pane != leaf);
    super::unfocus(leaf);
    parts.pages.remove(leaf);
    leave(leaf);
    let mut nodes = parts.nodes();
    tabtree::adopt(&mut nodes, closed);
    parts.arrange(&nodes);
    match parts.members().as_slice() {
        [last] => dissolve(&holder, last),
        _ => refresh(&holder),
    }
    true
}

/// Has `holder` hold `panes`, in that order as far as their tabs' tree
/// lets them be: those it has stay in it, their tabs under the ones they
/// were under, and the rest, which are in no place, come in with a tab
/// each beside the one before it. The panes it had that aren't among them
/// leave it, for whoever asked to put them somewhere, and are returned.
pub(super) fn fill(holder: &gtk::Widget, panes: &[gtk::Widget]) -> Vec<gtk::Widget> {
    let Some(parts) = parts_of(holder) else { return Vec::new() };
    let front = parts.pages.visible_child();
    let leaving: Vec<gtk::Widget> = parts.members().into_iter().filter(|pane| !panes.contains(pane)).collect();
    for pane in &leaving {
        // The tabs under its tab go under the one it was under.
        let closed = node(pane);
        parts.order.borrow_mut().retain(|other| other != pane);
        parts.pages.remove(pane);
        pane.set_visible(true);
        leave(pane);
        let mut nodes = parts.nodes();
        tabtree::adopt(&mut nodes, closed);
        parts.arrange(&nodes);
    }
    // Those out of turn among the ones that stay have their tabs moved,
    // as the tabs of those that come are placed.
    let mut nodes = parts.nodes();
    let turn = |id: u64| panes.iter().position(|pane| super::id(pane) == Some(id));
    let turns: Vec<Option<usize>> = nodes.iter().map(|n| turn(n.id)).collect();
    let in_turn = super::fit::rising(&turns, &vec![1; turns.len()]);
    for (moved, _) in nodes.clone().into_iter().zip(in_turn).filter(|(_, in_turn)| !in_turn) {
        nodes.retain(|n| n.id != moved.id);
        tabtree::adopt(&mut nodes, moved);
    }
    for (i, pane) in panes.iter().enumerate() {
        let Some(id) = super::id(pane) else { continue };
        if nodes.iter().any(|n| n.id == id) {
            continue;
        }
        if pane.parent().is_none() {
            parts.pages.add_child(pane);
            parts.order.borrow_mut().push(pane.clone());
        }
        let before = panes[..i].iter().rev().find_map(|other| {
            let other = super::id(other)?;
            nodes.iter().position(|n| n.id == other)
        });
        let (position, parent) = match before {
            Some(before) => tabtree::place(&nodes, Place::SiblingOf(before)),
            None => (0, None),
        };
        nodes.insert(position, Node { id, parent });
    }
    parts.arrange(&nodes);
    if let Some(front) = front.filter(|front| panes.contains(front)) {
        parts.pages.set_visible_child(&front);
    }
    refresh(holder);
    leaving
}

/// Takes every pane out of `holder`, which is left with none in the place
/// it had, for whoever asked to put them somewhere. The panes it had.
pub(super) fn disband(holder: &gtk::Widget) -> Vec<gtk::Widget> {
    let Some(parts) = parts_of(holder) else { return Vec::new() };
    let members = parts.members();
    parts.order.borrow_mut().clear();
    for pane in &members {
        parts.pages.remove(pane);
        pane.set_visible(true);
        leave(pane);
    }
    members
}

/// Puts `new` where `old` is among the panes of its stack. False when it's
/// in none.
pub(super) fn swap(old: &gtk::Widget, new: &gtk::Widget) -> bool {
    let Some(holder) = holder_of(old) else { return false };
    let Some(parts) = parts_of(&holder) else { return false };
    let in_front = parts.pages.visible_child().as_ref() == Some(old);
    // Before `old` goes, so none of the others shows meanwhile.
    parts.pages.add_child(new);
    if in_front {
        parts.pages.set_visible_child(new);
    }
    parts.pages.remove(old);
    for pane in parts.order.borrow_mut().iter_mut().filter(|pane| *pane == old) {
        *pane = new.clone();
    }
    // It has `old`'s place in the tree, the tabs under it included.
    set_under(new, under(old));
    let (from, to) = (super::id(old), super::id(new));
    for pane in parts.members().iter().filter(|pane| from.is_some() && under(pane) == from) {
        set_under(pane, to);
    }
    leave(old);
    refresh(&holder);
    true
}

/// Moves `leaf`'s tab, with the tabs under it, to `to` among those of its
/// stack, counted with its own still where it is.
pub(super) fn move_to(leaf: &gtk::Widget, to: tabtree::Drop) {
    let Some(holder) = holder_of(leaf) else { return };
    let Some(parts) = parts_of(&holder) else { return };
    let nodes = parts.nodes();
    let Some(from) = nodes.iter().position(|n| Some(n.id) == super::id(leaf)) else { return };
    if let Some(moved) = tabtree::move_subtree(&nodes, from, to) {
        parts.arrange(&moved);
    }
    refresh(&holder);
    crate::events::look_soon();
}

/// The tree of `holder`'s panes' tabs: for each in their order, the place
/// of the one it's under.
pub(super) fn tree(holder: &gtk::Widget) -> Vec<Option<usize>> {
    let Some(parts) = parts_of(holder) else { return Vec::new() };
    let nodes = parts.nodes();
    nodes.iter().map(|n| n.parent.and_then(|p| nodes.iter().position(|m| m.id == p))).collect()
}

/// Brings `leaf` in front of the others of its stack. False when it was in
/// front already, or is in no stack.
pub(super) fn bring(leaf: &gtk::Widget) -> bool {
    let Some(holder) = holder_of(leaf) else { return false };
    let Some(parts) = parts_of(&holder) else { return false };
    let old = parts.pages.visible_child();
    if old.as_ref() == Some(leaf) {
        return false;
    }
    let active = old.as_ref().is_some_and(|old| old.has_css_class("active"));
    slide(&parts, old.as_ref(), leaf);
    parts.pages.set_visible_child(leaf);
    switcher::mark(leaf);
    refresh(&holder);
    // Its tab names and returns to the one in front.
    if active {
        mark_active(leaf);
    }
    crate::events::look_soon();
    true
}

/// Has what the stack shows slide `leaf`'s in as it comes in front of
/// `old`, from the side its tab is on, while its window's look slides
/// stacks. The header and border stay where they are, its tabs and title
/// the new pane's at once.
fn slide(parts: &Parts, old: Option<&gtk::Widget>, leaf: &gtk::Widget) {
    let look = crate::look::of(&parts.pages);
    let Some(old) = old.filter(|_| look.stacks && parts.pages.is_mapped()) else { return };
    let members = parts.members();
    let after = members.iter().position(|m| m == leaf) > members.iter().position(|m| m == old);
    let across = matches!(parts.at.get(), StackTabs::Top);
    let kind = match (across, after) {
        (true, true) => Kind::Left,
        (true, false) => Kind::Right,
        (false, true) => Kind::Up,
        (false, false) => Kind::Down,
    };
    // What the pane shows, within its border and under its header; with
    // its header too when that's over it.
    let within = super::content_of(old).and_then(|content| content.compute_bounds(&parts.moving));
    parts.moving.begin_within(kind, within);
}

/// Lists the tabs of `leaf`'s stack again, if it's in one.
pub(super) fn refresh_of(leaf: &gtk::Widget) {
    if let Some(holder) = holder_of(leaf) {
        refresh(&holder);
    }
}

/// The row `leaf` has in its stack, while the stack is an accordion and
/// it's behind the pane in front.
fn row_tab(leaf: &gtk::Widget) -> Option<gtk::Widget> {
    let parts = parts_of(&holder_of(leaf)?)?;
    if parts.at.get() != StackTabs::Accordion {
        return None;
    }
    [&parts.above, &parts.below].into_iter().flat_map(children).find(|tab| tab_pane(tab).as_ref() == Some(leaf))
}

fn children_of(w: &gtk::Widget) -> Vec<gtk::Widget> {
    std::iter::successors(w.first_child(), |c| c.next_sibling()).collect()
}

/// Shows on the tab `leaf` has in its stack how far along what it runs
/// says it is. Nothing else of the stack is listed again: a program can
/// say many times a second.
pub(super) fn progress_of(leaf: &gtk::Widget) {
    let Some(holder) = holder_of(leaf) else { return };
    let Some(parts) = parts_of(&holder) else { return };
    let in_header = front(&holder).and_then(|front| strip_of(&front)).map(|(_, strip)| children(&strip));
    let tabs =
        [&parts.above, &parts.below, &parts.list].into_iter().flat_map(children).chain(in_header.unwrap_or_default());
    for tab in tabs.filter(|tab| tab_pane(tab).as_ref() == Some(leaf)) {
        show_mark(&tab, leaf);
    }
}

/// Where `holder` lists its panes as tabs.
pub(super) fn placement(holder: &gtk::Widget) -> StackTabs {
    parts_of(holder).map(|parts| parts.at.get()).unwrap_or_default()
}

/// Has `holder` list its panes' tabs `at`, as another Insulr has them.
pub(super) fn set_placement(holder: &gtk::Widget, at: StackTabs) {
    let Some(parts) = parts_of(holder) else { return };
    parts.at.set(at);
    refresh(holder);
}

/// Moves the tabs of `leaf`'s stack to where they go next: the header, the
/// left, the right, an accordion, and round again. The window hears of it, for new
/// stacks to start that way. False when `leaf` is in no stack.
pub(super) fn step(leaf: &gtk::Widget) -> bool {
    let Some(holder) = holder_of(leaf) else { return false };
    let Some(parts) = parts_of(&holder) else { return false };
    let at = parts.at.get().next();
    parts.at.set(at);
    refresh(&holder);
    crate::events::look_soon();
    if let Some(host) = host_of(leaf) {
        host(leaf, Command::TabsAt(at));
    }
    true
}

/// The button in a pane's header that steps where its stack lists its
/// tabs, hidden while the pane is in none.
pub(super) fn new_button(leaf: &gtk::Box) -> gtk::Button {
    let button = gtk::Button::builder().visible(false).css_classes(["flat", "pane-button", "pane-tabs-button"]).build();
    button.connect_clicked(glib::clone!(
        #[weak]
        leaf,
        move |_| {
            step(leaf.upcast_ref());
        }
    ));
    button
}

/// Shows that button in `pane`'s header, saying what it does next from
/// `at`, or with `None` hides it.
fn show_button(pane: &gtk::Widget, at: Option<StackTabs>) {
    let Some(button) = header_part::<gtk::Button>(pane, "pane-tabs-button") else { return };
    button.set_visible(at.is_some());
    let Some(at) = at else { return };
    let (icon, tip) = match at.next() {
        StackTabs::Top => (window::STACK_TOP_ICON, gettext("Show the stack's tabs along the header")),
        StackTabs::Left => (window::STACK_LEFT_ICON, gettext("Show the stack's tabs down the left")),
        StackTabs::Right => (window::STACK_RIGHT_ICON, gettext("Show the stack's tabs down the right")),
        StackTabs::Accordion => (window::STACK_ACCORDION_ICON, gettext("Show the stack as an accordion")),
    };
    button.set_icon_name(icon);
    button.set_tooltip_text(Some(&shortcuts::hinted(tip, TABS_ID)));
}

/// Has `leaf`'s header as a pane in no stack has it.
fn leave(leaf: &gtk::Widget) {
    set_under(leaf, None);
    show_tabs(leaf, None);
    show_button(leaf, None);
}

/// Lists the tabs of every stack in `window` again, as wide as it has them
/// now.
pub(super) fn refresh_window(window: &gtk::Window) {
    let holders: Vec<gtk::Box> = HOLDERS.with_borrow(|holders| holders.iter().filter_map(|h| h.upgrade()).collect());
    for holder in holders.iter().filter(|h| h.root().and_downcast_ref::<gtk::Window>() == Some(window)) {
        refresh(holder.upcast_ref());
    }
}

/// Lists `holder`'s panes as tabs where its stack has them: in the header
/// of the one in front, down a side, or as the rows of an accordion.
pub(super) fn refresh(holder: &gtk::Widget) {
    let Some(parts) = parts_of(holder) else { return };
    let members = parts.members();
    let front = parts.pages.visible_child();
    let at = parts.at.get();
    let down_side = matches!(at, StackTabs::Left | StackTabs::Right);
    let accordion = at == StackTabs::Accordion;
    parts.side.set_visible(down_side);
    // The panes before the one in front, and those after it.
    let ahead = members.iter().position(|pane| Some(pane) == front.as_ref()).unwrap_or(0);
    let (before, after): (&[gtk::Widget], &[gtk::Widget]) = match accordion {
        true => (&members[..ahead], members.get(ahead + 1..).unwrap_or_default()),
        false => (&[], &[]),
    };
    for (rows, panes) in [(&parts.above, before), (&parts.below, after)] {
        rows.set_visible(!panes.is_empty());
        sync(rows, panes, None);
    }
    if down_side {
        tablist::set_side(&parts.split, at == StackTabs::Right);
        // As wide as the window has them. Not while its edge is dragged,
        // which the window hears of after.
        let chosen = headers_of(holder).tabs_width;
        let width = if chosen > 0 { chosen } else { LIST_WIDTH };
        if parts.width.replace(width) != width {
            parts.split.set_position(width);
        }
        sync(&parts.list, &members, front.as_ref());
        let nodes = parts.nodes();
        for (i, tab) in children(&parts.list).iter().enumerate() {
            let depth = if i < nodes.len() { tabtree::depth(&nodes, i) } else { 0 };
            tab.set_margin_start(INDENT * depth as i32);
        }
    }
    for pane in &members {
        let in_front = Some(pane) == front.as_ref();
        let in_header = at == StackTabs::Top && in_front;
        show_tabs(pane, in_header.then_some((members.as_slice(), front.as_ref())));
        show_button(pane, Some(at));
    }
}

/// What a pane's header lists the panes of its stack in, as tabs: hidden
/// until the pane is in front of others. The tabs scroll when there are
/// more than fit: sideways as any scrolled window does, and with the wheel
/// turned up and down too.
pub(super) fn new_strip() -> gtk::ScrolledWindow {
    let scroller = gtk::ScrolledWindow::builder()
        .child(&tab_list(gtk::Orientation::Horizontal, "pane-tab-strip"))
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .visible(false)
        .css_classes(["pane-tabs"])
        .build();
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    wheel.connect_scroll(|wheel, _, dy| {
        let Some(scroller) = wheel.widget().and_downcast::<gtk::ScrolledWindow>() else {
            return glib::Propagation::Proceed;
        };
        let adjustment = scroller.hadjustment();
        // Nothing beyond either end: the wheel is the pane's.
        if !overflows(&scroller) {
            return glib::Propagation::Proceed;
        }
        let step = if wheel.unit() == gdk::ScrollUnit::Wheel { dy * WHEEL_STEP } else { dy };
        adjustment.set_value(adjustment.value() + step);
        glib::Propagation::Stop
    });
    scroller.add_controller(wheel);
    scroller
}

/// Whether a header's tabs don't all fit in `scroller`.
fn overflows(scroller: &gtk::ScrolledWindow) -> bool {
    let adjustment = scroller.hadjustment();
    adjustment.upper() - adjustment.lower() > adjustment.page_size()
}

/// Whether the pointer is over the tabs in `leaf`'s header while they
/// don't all fit, where scrolling moves along them.
pub(super) fn scrolls(leaf: &gtk::Widget) -> bool {
    strip_of(leaf).is_some_and(|(scroller, _)| {
        scroller.is_mapped() && scroller.state_flags().contains(gtk::StateFlags::PRELIGHT) && overflows(&scroller)
    })
}

/// The strip of tabs in `leaf`'s header, and what scrolls it.
fn strip_of(leaf: &gtk::Widget) -> Option<(gtk::ScrolledWindow, gtk::Box)> {
    let scroller = header_part::<gtk::ScrolledWindow>(leaf, "pane-tabs")?;
    let strip = scroller.child().and_then(|c| c.first_child()).and_downcast::<gtk::Box>()?;
    Some((scroller, strip))
}

/// Has `leaf`'s header list `tabs` where its title is, or with `None` show
/// its title, as a pane in no stack does.
fn show_tabs(leaf: &gtk::Widget, tabs: Option<(&[gtk::Widget], Option<&gtk::Widget>)>) {
    let (Some(label), Some((scroller, strip))) = (header_part::<gtk::Label>(leaf, "pane-title"), strip_of(leaf)) else {
        return;
    };
    label.set_visible(tabs.is_none());
    scroller.set_visible(tabs.is_some());
    // While it lists them, they show each pane's state and what its agent
    // said, its header neither: that would change as they're picked.
    if let Some(message) = header_part::<gtk::Widget>(leaf, super::MESSAGE) {
        message.set_visible(tabs.is_none());
    }
    if let Some(header) = super::header_of(leaf)
        && header.has_css_class(WITH_TABS) != tabs.is_some()
    {
        set_class(&header, WITH_TABS, tabs.is_some());
        if let Some(root) = super::root_of(leaf) {
            crate::window::mark_tab_soon(&root);
        }
    }
    match tabs {
        Some((members, front)) => {
            if sync(&strip, members, front) {
                reveal_front(&scroller, &strip);
            }
        }
        None => {
            while let Some(tab) = strip.first_child() {
                strip.remove(&tab);
            }
        }
    }
}

fn children(tabs: &gtk::Box) -> Vec<gtk::Widget> {
    std::iter::successors(tabs.first_child(), |c| c.next_sibling()).collect()
}

/// Has `tabs` hold a tab for each of `members`, the one for `front`
/// marked. Returns whether the tabs or the one in front changed.
fn sync(tabs: &gtk::Box, members: &[gtk::Widget], front: Option<&gtk::Widget>) -> bool {
    let shown = children(tabs);
    let same = shown.len() == members.len()
        && shown.iter().zip(members).all(|(tab, pane)| tab_pane(tab).as_ref() == Some(pane));
    if !same {
        for tab in shown {
            tabs.remove(&tab);
        }
        let rows = tabs.has_css_class(ROWS);
        for pane in members {
            tabs.append(&new_tab(pane, rows));
        }
    }
    let mut changed = !same;
    for (tab, pane) in children(tabs).iter().zip(members) {
        let name = title(pane).shown;
        let words = tab_words(tab);
        if let Some(label) = words.as_ref().and_then(|w| w.downcast_ref::<gtk::Label>())
            && label.label() != name
        {
            label.set_label(&name);
            tab.set_tooltip_text(Some(&name));
        }
        if let Some(words) = words.filter(|w| w.has_css_class(ROW_WORDS)) {
            tab.set_tooltip_text(Some(&name));
            mirror_message(&words, pane);
        }
        let in_front = Some(pane) == front;
        changed |= tab.has_css_class(FRONT) != in_front;
        set_class(tab, FRONT, in_front);
        tab.update_state(&[gtk::accessible::State::Selected(Some(in_front))]);
        show_color(tab, pane);
        show_mark(tab, pane);
    }
    changed
}

/// What `tab` names its pane with: its title, or a row's words.
fn tab_words(tab: &gtk::Widget) -> Option<gtk::Widget> {
    children_of(tab).into_iter().find(|c| !c.has_css_class(TAB_MARK))
}

/// Shows on `tab` the mark of what `pane` is doing, its new output out of
/// sight too, with its title in bold then: but on the tab in front of a
/// pane's header, whose own mark shows that.
fn show_mark(tab: &gtk::Widget, pane: &gtk::Widget) {
    let cue = crate::cue::of_pane(pane, false);
    if let Some(mark) =
        children_of(tab).into_iter().find(|c| c.has_css_class(TAB_MARK)).and_downcast::<crate::cue::StateMark>()
    {
        mark.set_cue(cue);
    }
    let unseen = pane.has_css_class(UNSEEN);
    let words = tab_words(tab);
    if let Some(words) = &words {
        let title = if words.has_css_class(ROW_WORDS) { words.first_child() } else { Some(words.clone()) };
        if let Some(title) = title {
            set_class(&title, "cue-unseen", unseen);
        }
    }
    let tag = words
        .iter()
        .flat_map(children_of)
        .chain(children_of(tab))
        .find(|c| c.has_css_class("cue-new-tag"))
        .and_downcast::<gtk::Box>();
    if let Some(tag) = tag {
        crate::cue::show_new_tag(&tag, usize::from(unseen));
    }
    // A tab in a header has its pane's state, which the header leaves to
    // the tabs, as they're picked in turn: its color, as a band has, and
    // how long it has waited when the pointer is on it.
    let in_header = tab.parent().is_some_and(|tabs| tabs.has_css_class("pane-tab-strip"));
    set_class(tab, "tab-blocked", in_header && matches!(cue, Some(crate::cue::Cue::Blocked(_))));
    set_class(tab, "tab-error", in_header && cue == Some(crate::cue::Cue::Error));
    let name = title(pane).shown;
    let state = crate::agents::shown_of(pane).filter(|_| cue.is_some_and(|cue| cue != crate::cue::Cue::Idle));
    let now = crate::queue::now();
    let waited = crate::cue::waiting_since(pane).and_then(|since| crate::cue::long_wait(since, now));
    let tooltip = match (state, waited) {
        (Some(state), Some(since)) => {
            let (state, age) = (crate::agents::describe(&state), crate::queue::age(since, now));
            // Translators: {state} is such as "Claude Code needs your
            // permission", and {age} such as "5m".
            format!("{name}\n{}", gettext!("{state}, waiting {age}", state, age))
        }
        (Some(state), None) => format!("{name}\n{}", crate::agents::describe(&state)),
        (None, _) => name,
    };
    tab.set_tooltip_text(Some(&tooltip));
    crate::a11y::name(tab, &tooltip);
}

/// Gives `tab` the color its pane was given, which the row of an
/// accordion shows as the pane's header does.
fn show_color(tab: &gtk::Widget, pane: &gtk::Widget) {
    let color = |w: &gtk::Widget| w.css_classes().into_iter().find(|class| class.starts_with(super::PANE_COLOR));
    let row = tab.parent().is_some_and(|rows| rows.has_css_class(ROWS));
    let (has, wants) = (color(tab), color(pane).filter(|_| row));
    if has == wants {
        return;
    }
    if let Some(old) = has {
        tab.remove_css_class(&old);
    }
    if let Some(new) = wants {
        tab.add_css_class(&new);
    }
}

/// Scrolls a header's `strip` so the tab of the pane in front shows, over
/// the next few frames, as the tabs are laid out.
fn reveal_front(scroller: &gtk::ScrolledWindow, strip: &gtk::Box) {
    let strip = strip.downgrade();
    let frames = Cell::new(0);
    scroller.add_tick_callback(move |scroller, _| {
        let Some(strip) = strip.upgrade() else { return glib::ControlFlow::Break };
        let front = children(&strip).into_iter().find(|tab| tab.has_css_class(FRONT));
        if let Some(bounds) = front.and_then(|tab| tab.compute_bounds(&strip))
            && let Some(scroller) = scroller.downcast_ref::<gtk::ScrolledWindow>()
        {
            let (start, end) = (f64::from(bounds.x()), f64::from(bounds.x() + bounds.width()));
            scroller.hadjustment().clamp_page(start, end);
        }
        frames.set(frames.get() + 1);
        if frames.get() < 3 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
    });
}

/// The pane a tab is for.
fn tab_pane(tab: &gtk::Widget) -> Option<gtk::Widget> {
    TAB_PANE.get(tab).and_then(|kept| kept.upgrade())
}

/// What a row of an accordion shows of its pane, as its header would:
/// what it is, where it runs and what its agent said.
const ROW_WORDS: &str = "pane-row-words";
/// The part of that for what its agent said, and on it how many parts of
/// the header's it shows.
const ROW_MESSAGE: &str = "pane-row-message";
const MIRRORED: Key<usize> = Key::new("insulr-mirrored");

/// The words of a row of an accordion for `pane`: the title, where it
/// runs and what its agent said, as its header shows them, following
/// them as they change there.
fn row_words(pane: &gtk::Widget) -> gtk::Box {
    let words = gtk::Box::builder().spacing(2).hexpand(true).css_classes([ROW_WORDS]).build();
    let title = gtk::Label::builder()
        .xalign(0.0)
        .valign(gtk::Align::BaselineFill)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["pane-tab-title"])
        .build();
    let subtitle = gtk::Label::builder()
        .xalign(0.0)
        .valign(gtk::Align::BaselineFill)
        .ellipsize(gtk::pango::EllipsizeMode::Start)
        .css_classes(["pane-row-subtitle"])
        .build();
    if let Some(shown) = header_part::<gtk::Label>(pane, "pane-title") {
        shown.bind_property("label", &title, "label").sync_create().build();
    }
    if let Some(shown) = header_part::<gtk::Label>(pane, "pane-subtitle") {
        shown.bind_property("label", &subtitle, "label").sync_create().build();
        // Not while what its agent said is there instead (see
        // `panes::set_saying`).
        let show = |shown: &gtk::Label, subtitle: &gtk::Label| {
            subtitle.set_visible(!shown.label().is_empty() && !super::is_saying(shown.upcast_ref()));
        };
        show(&shown, &subtitle);
        shown.connect_label_notify(glib::clone!(
            #[weak]
            subtitle,
            move |shown| show(shown, &subtitle)
        ));
        shown.connect_visible_notify(glib::clone!(
            #[weak]
            subtitle,
            move |shown| show(shown, &subtitle)
        ));
    }
    let message = gtk::Box::builder().spacing(4).valign(gtk::Align::BaselineFill).css_classes([ROW_MESSAGE]).build();
    words.append(&title);
    words.append(&crate::cue::new_tag());
    words.append(&subtitle);
    words.append(&message);
    mirror_message(words.upcast_ref(), pane);
    words
}

/// Has the row's `words` show what `pane`'s header shows its agent said,
/// once more of that is there than it shows.
fn mirror_message(words: &gtk::Widget, pane: &gtk::Widget) {
    let Some(message) =
        children_of(words).into_iter().find(|w| w.has_css_class(ROW_MESSAGE)).and_downcast::<gtk::Box>()
    else {
        return;
    };
    let Some(said) = header_part::<gtk::Box>(pane, super::MESSAGE) else { return };
    let parts = children_of(said.upcast_ref());
    let shown = MIRRORED.get(&message).unwrap_or_default();
    if shown == parts.len() {
        return;
    }
    while let Some(child) = message.first_child() {
        message.remove(&child);
    }
    for part in &parts {
        message.append(&mirror(part));
    }
    MIRRORED.set(&message, parts.len());
}

/// A copy of `original`, a label, an image or a box of them, that follows
/// what it shows and how it looks.
fn mirror(original: &gtk::Widget) -> gtk::Widget {
    let copy: gtk::Widget = if let Some(label) = original.downcast_ref::<gtk::Label>() {
        let copy = gtk::Label::builder()
            .xalign(label.xalign())
            .ellipsize(label.ellipsize())
            .max_width_chars(label.max_width_chars())
            .build();
        label.bind_property("label", &copy, "label").sync_create().build();
        copy.upcast()
    } else if let Some(image) = original.downcast_ref::<gtk::Image>() {
        let copy = gtk::Image::new();
        image.bind_property("icon-name", &copy, "icon-name").sync_create().build();
        copy.upcast()
    } else if let Some(parts) = original.downcast_ref::<gtk::Box>() {
        let copy = gtk::Box::builder().spacing(parts.spacing()).orientation(parts.orientation()).build();
        for part in children_of(original) {
            copy.append(&mirror(&part));
        }
        copy.upcast()
    } else {
        gtk::Box::builder().visible(false).build().upcast()
    };
    copy.set_valign(original.valign());
    for property in ["visible", "css-classes", "tooltip-text"] {
        original.bind_property(property, &copy, property).sync_create().build();
    }
    copy
}

/// The badge on `pane`'s row that shows what its processes use, as it
/// was last told (see `set_row_usage`), and each of them while the
/// pointer is on it.
fn row_usage(pane: &gtk::Widget) -> gtk::Box {
    let badge = crate::usage::badge(ROW_USAGE, "system-run-symbolic");
    crate::details::attach(badge.upcast_ref());
    // The buttons in its popover are the pane's, which the row isn't in.
    badge.insert_action_group("pane", super::ACTIONS.get(pane).as_ref());
    if let Some((shown, figures)) = USAGE_SHOWN.get(pane) {
        show_usage(badge.upcast_ref(), shown, &figures);
    }
    badge
}

fn show_usage(badge: &gtk::Widget, shown: Option<crate::usage::Badge>, figures: &crate::usage::Figures) {
    crate::details::update(badge, shown.is_some().then_some(figures));
    crate::usage::show_badge(badge, shown, None);
}

/// Shows what `leaf`'s own processes use, `shown`, on its row of an
/// accordion, and while the pointer is on it each of them in `figures`,
/// or with `None` stops. A row made later shows it too.
pub(super) fn set_row_usage(leaf: &gtk::Widget, shown: Option<crate::usage::Badge>, figures: &crate::usage::Figures) {
    USAGE_SHOWN.set(leaf, (shown.clone(), figures.clone()));
    let badge = row_tab(leaf).and_then(|tab| children_of(&tab).into_iter().find(|part| part.has_css_class(ROW_USAGE)));
    if let Some(badge) = badge {
        show_usage(&badge, shown, figures);
    }
}

/// Whether `leaf` is in a stack that lists its panes as an accordion's
/// rows.
pub(super) fn in_accordion(leaf: &gtk::Widget) -> bool {
    holder_of(leaf).and_then(|holder| parts_of(&holder)).is_some_and(|parts| parts.at.get() == StackTabs::Accordion)
}

/// Whether `leaf` is listed as a row of its stack's accordion that's in
/// view, which shows what its header would.
pub(super) fn shown_as_row(leaf: &gtk::Widget) -> bool {
    row_tab(leaf).is_some_and(|tab| tab.is_mapped())
}

/// A tab for `pane`: its title and a button that closes it, or as a `row`
/// of an accordion, what its header's title shows. A click brings the
/// pane in front, a double click on the one in front asks for its name, a
/// middle click closes it, and dragging it moves the pane, without the
/// others of its stack.
fn new_tab(pane: &gtk::Widget, row: bool) -> gtk::Widget {
    let label: gtk::Widget = match row {
        true => row_words(pane).upcast(),
        false => gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(24)
            .css_classes(["pane-tab-title"])
            .build()
            .upcast(),
    };
    let close = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(gettext("Close this pane"))
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular", "pane-tab-close"])
        .build();
    let mark = crate::cue::StateMark::new();
    mark.add_css_class(TAB_MARK);
    // As wide as eight characters of a name, at least, as its name could
    // be, but with what follows the name beside it.
    let tab = gtk::Box::builder().spacing(4).css_classes([TAB]).accessible_role(gtk::AccessibleRole::Tab).build();
    if !row {
        tab.set_width_request(120);
    }
    tab.append(&mark);
    tab.append(&label);
    // New output follows the name, as on a tab's row (see `cue::new_tag`).
    if !row {
        tab.append(&crate::cue::new_tag());
        tab.append(&gtk::Box::builder().hexpand(true).build());
    }
    if row {
        let usage = row_usage(pane);
        crate::details::keep_tooltip_off(tab.upcast_ref(), usage.upcast_ref());
        tab.append(&usage);
    }
    tab.append(&close);
    TAB_PANE.set(&tab, pane.downgrade());
    let weak = pane.downgrade();
    close.connect_clicked(move |_| {
        if let Some(pane) = weak.upgrade() {
            let _ = pane.activate_action("pane.close", None);
        }
    });
    let click = gtk::GestureClick::builder().button(0).build();
    click.connect_released(|click, presses, x, y| {
        let Some(tab) = click.widget() else { return };
        let Some(pane) = tab_pane(&tab) else { return };
        // Let go of elsewhere, or on its close button.
        if !tab.contains(x, y) || on_close(&tab, x, y) {
            return;
        }
        let in_front = holder_of(&pane).is_none_or(|holder| front(&holder).as_ref() == Some(&pane));
        match click.current_button() {
            gdk::BUTTON_MIDDLE => {
                let _ = pane.activate_action("pane.close", None);
            }
            gdk::BUTTON_PRIMARY if presses == 2 && in_front => {
                let _ = pane.activate_action("pane.rename", None);
            }
            gdk::BUTTON_PRIMARY => focus(&pane),
            _ => {}
        }
    });
    tab.add_controller(click);
    if let (Some(leaf), Some(host)) = (pane.downcast_ref::<gtk::Box>(), host_of(pane)) {
        tab.add_controller(drag_source(leaf, tab.upcast_ref(), &host, false));
    }
    tab.upcast()
}

fn on_close(tab: &gtk::Widget, x: f64, y: f64) -> bool {
    std::iter::successors(tab.pick(x, y, gtk::PickFlags::DEFAULT), |w| w.parent())
        .take_while(|w| w != tab)
        .any(|w| w.is::<gtk::Button>())
}

/// Where among `tabs` a pane dropped at `x`, `y` would go: before the
/// first tab whose middle it's short of, else after them all.
fn index_at(tabs: &gtk::Box, x: f64, y: f64) -> usize {
    let down = tabs.orientation() == gtk::Orientation::Vertical;
    let at = if down { y } else { x };
    let all = children(tabs);
    let before = all.iter().position(|tab| {
        tab.compute_bounds(tabs).is_some_and(|b| {
            let middle = if down { b.y() + b.height() / 2.0 } else { b.x() + b.width() / 2.0 };
            at < f64::from(middle)
        })
    });
    before.unwrap_or(all.len())
}

/// Marks where among `tabs` a dragged pane would go, or with `None`
/// nowhere.
fn mark_drop(tabs: &gtk::Box, at: Option<tabtree::Drop>) {
    use tabtree::Drop::{After, Before, End, Into};
    let all = children(tabs);
    for (i, tab) in all.iter().enumerate() {
        let last = i + 1 == all.len();
        set_class(tab, DROP_BEFORE, at == Some(Before(i)));
        set_class(tab, DROP_INTO, at == Some(Into(i)));
        set_class(tab, DROP_AFTER, at == Some(After(i)) || (at == Some(End) && last));
    }
}

/// Where among the tabs in `leaf`'s header a pane dropped at `x`, `y` of
/// `leaf` would go: before one, beside it in the tree, or after them all.
/// `None` while its header lists none.
pub(super) fn header_index(leaf: &gtk::Widget, x: f64, y: f64) -> Option<tabtree::Drop> {
    let (scroller, strip) = strip_of(leaf)?;
    if !scroller.is_visible() || !header_of(leaf).is_some_and(|header| header.is_mapped()) {
        return None;
    }
    let point = leaf.compute_point(&strip, &graphene::Point::new(x as f32, y as f32))?;
    let at = index_at(&strip, f64::from(point.x()), f64::from(point.y()));
    Some(if at < children(&strip).len() { tabtree::Drop::Before(at) } else { tabtree::Drop::End })
}

/// `leaf`'s own tab among those its header lists, while it lists any.
pub(super) fn header_tab(leaf: &gtk::Widget) -> Option<gtk::Widget> {
    let (scroller, strip) = strip_of(leaf)?;
    if !scroller.is_visible() {
        return None;
    }
    children(&strip).into_iter().find(|tab| tab_pane(tab).as_ref() == Some(leaf))
}

/// Marks where among the tabs in `leaf`'s header a dragged pane would go.
pub(super) fn mark_header_drop(leaf: &gtk::Widget, at: Option<tabtree::Drop>) {
    if let Some((_, strip)) = strip_of(leaf) {
        mark_drop(&strip, at);
    }
}
