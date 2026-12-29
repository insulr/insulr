//! An `adw::TabView`'s tabs listed down the side as a tree (see
//! `tabtree`), each tab under the one it was opened from. Browser panes
//! list their tabs this way, and so can a workspace. Each tab keeps its
//! node on its `adw::TabPage`. Dragging a tab moves it and the tabs under
//! it: onto the top or bottom of another tab to go beside it, onto its
//! middle to go under it, or below the last tab to go last. A list can also
//! take tabs dragged from other lists' tab views (see `set_accept`), on
//! their own.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::data::Key;
use crate::i18n::gettext;
use crate::tabrow;
use crate::tabtree::{self, Node, Place};
use crate::usage;
use crate::window::has_own_name as named;

const NODE_KEY: Key<Node> = Key::new("insulr-tab-node");
const ROW_PAGE_KEY: Key<glib::WeakRef<adw::TabPage>> = Key::new("insulr-row-page");
/// On a tab: what its rows show of its panes' usage, for a row made anew,
/// as moving a tab makes them.
const USAGE_KEY: Key<(Option<usage::Badge>, Option<usage::Breakdown>)> = Key::new("insulr-tab-usage");
/// On a tab: its rows, in its own view's list and in its window's mixed one.
const ROWS_KEY: Key<Vec<glib::WeakRef<gtk::Widget>>> = Key::new("insulr-rows-in-lists");
/// On a list of tabs: they're about to be numbered (see `number_rows_soon`).
const NUMBERING: Key<()> = Key::new("insulr-numbering-tabs");
/// How far the list indents each level of the tree.
pub const INDENT: i32 = 14;

/// Given a tab and its row's content.
pub type RowHook = Box<dyn Fn(&adw::TabPage, &gtk::Widget)>;
/// Whether a tab dragged from another list may come.
pub type Accept = Box<dyn Fn(&adw::TabPage) -> bool>;

/// What a tab dragged in a tab list carries. A type of its own, so pane
/// drop targets ignore it.
#[derive(Clone, glib::Boxed)]
#[boxed_type(name = "InsulrTabDrag")]
pub struct TabDrag(glib::WeakRef<adw::TabPage>);

/// What a list of tabs does for the rows `tab_row` makes: one tab view's
/// (`TabList`), or a window's mixed list of every workspace's (see
/// `window::mixed`).
pub trait Rows {
    /// Closes `page`, as its row's close button does.
    fn close(&self, page: &adw::TabPage);
    /// Whether rows show their usage figures on a line of their own.
    fn below(&self) -> bool;
    /// Lets `row`, `page`'s, be dragged, and take dragged tabs.
    fn drag(self: &Rc<Self>, page: &adw::TabPage, row: &gtk::Box);
    /// Called as `page`'s row is made, such as to give it a menu.
    fn setup_row(&self, page: &adw::TabPage, row: &gtk::Widget);
    /// Indents `row` by its tab's depth, and decorates it.
    fn style(&self, row: &gtk::Widget);
}

impl Rows for TabList {
    fn close(&self, page: &adw::TabPage) {
        self.tabs.close_page(page);
    }

    fn below(&self) -> bool {
        self.usage_below.get()
    }

    fn drag(self: &Rc<Self>, page: &adw::TabPage, row: &gtk::Box) {
        self.draggable(page, row);
    }

    fn setup_row(&self, page: &adw::TabPage, row: &gtk::Widget) {
        if let Some(setup) = self.setup.borrow().as_ref() {
            setup(page, row);
        }
    }

    fn style(&self, row: &gtk::Widget) {
        if self.inserting.get() {
            return;
        }
        let Some(page) = row_page(row) else { return };
        let nodes = self.nodes();
        if let Some(i) = nodes.iter().position(|node| node.id == tab_id(&page)) {
            self.style_row(&page, row, tabtree::depth(&nodes, i));
        }
    }
}

const DROP_CLASSES: [&str; 3] = ["drop-before", "drop-after", "drop-into"];

pub struct TabList {
    pub tabs: adw::TabView,
    pub list: gtk::ListBox,
    /// The list, scrolling, and taking dropped tabs below its rows.
    pub view: gtk::ScrolledWindow,
    syncing: Cell<bool>,
    /// Tabs are being reordered to match the tree, not by hand.
    moving: Cell<bool>,
    /// Set while `insert` adds a tab, which then gives it its place.
    inserting: Cell<bool>,
    /// Called as each row is made, such as to give it a menu.
    setup: RefCell<Option<RowHook>>,
    /// Called each time the rows are restyled, such as for a color.
    decorate: RefCell<Option<RowHook>>,
    accept: RefCell<Option<Accept>>,
    /// Rows show their usage figures on a line of their own.
    usage_below: Cell<bool>,
}

impl TabList {
    pub fn new(tabs: &adw::TabView) -> Rc<TabList> {
        // A click selects a tab; a double-click activates its row. The
        // arrows go through the tabs, each shown as they do, and Tab on.
        let list = gtk::ListBox::builder()
            .css_classes(["tab-list"])
            .activate_on_single_click(false)
            .tab_behavior(gtk::ListTabBehavior::Item)
            .accessible_role(gtk::AccessibleRole::TabList)
            .build();
        crate::a11y::name(&list, &gettext("Tabs"));
        crate::a11y::tell_selection(&list);
        let view =
            gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
        Rc::new(TabList {
            tabs: tabs.clone(),
            list,
            view,
            syncing: Cell::new(false),
            moving: Cell::new(false),
            inserting: Cell::new(false),
            setup: RefCell::default(),
            decorate: RefCell::default(),
            accept: RefCell::default(),
            usage_below: Cell::new(false),
        })
    }

    pub fn set_setup(&self, f: RowHook) {
        *self.setup.borrow_mut() = Some(f);
    }

    pub fn set_decorate(&self, f: RowHook) {
        *self.decorate.borrow_mut() = Some(f);
    }

    /// Takes the tabs dragged from other lists that `f` lets come. Without
    /// it, none come.
    pub fn set_accept(&self, f: Accept) {
        *self.accept.borrow_mut() = Some(f);
    }

    /// Lists the tabs and keeps the tree in step as they come, go and move.
    /// Call it once the hooks are set.
    pub fn bind(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.list.bind_model(Some(&self.tabs.pages()), move |obj| {
            let page = obj.downcast_ref::<adw::TabPage>().expect("pages are TabPages");
            tab_row(page, weak.clone())
        });
        let weak = Rc::downgrade(self);
        self.list.connect_row_selected(move |_, row| {
            let (Some(this), Some(page)) = (weak.upgrade(), row.and_then(|r| r.child()).and_then(|c| row_page(&c)))
            else {
                return;
            };
            if !this.syncing.get() && this.is_open(&page) && this.tabs.selected_page().as_ref() != Some(&page) {
                this.tabs.set_selected_page(&page);
            }
        });
        let weak = Rc::downgrade(self);
        self.tabs.connect_selected_page_notify(move |_| {
            if let Some(this) = weak.upgrade() {
                this.sync_selection();
            }
        });
        // Closing a tab moves its children up a level. Tabs also leave when
        // dragged to another view, and arrive from one.
        let weak = Rc::downgrade(self);
        self.tabs.connect_page_detached(move |_, page, _| {
            let Some(this) = weak.upgrade() else { return };
            let mut nodes = this.nodes();
            tabtree::adopt(&mut nodes, node(page));
            this.set_nodes(&nodes);
        });
        let weak = Rc::downgrade(self);
        self.tabs.connect_page_attached(move |_, page, _| {
            // Ours get their node from `insert`; one from another view keeps
            // its own, which may not fit here.
            if let Some(this) = weak.upgrade()
                && !this.inserting.get()
                && has_node(page)
            {
                this.normalize();
            }
        });
        let weak = Rc::downgrade(self);
        self.tabs.connect_page_reordered(move |_, _, _| {
            if let Some(this) = weak.upgrade()
                && !this.moving.get()
            {
                this.normalize();
            }
        });
        // Below the last tab: last, at the top level.
        let end = gtk::DropTarget::new(TabDrag::static_type(), gdk::DragAction::MOVE);
        let weak = Rc::downgrade(self);
        end.connect_drop(move |_, value, _, _| {
            let (Some(this), Some(page)) = (weak.upgrade(), dragged(value)) else { return false };
            if !this.is_open(&page) && !this.accepts(&page) {
                return false;
            }
            this.move_soon(&page, tabtree::Drop::End);
            true
        });
        self.view.add_controller(end);
    }

    /// Moves `page` and the tabs under it to `to`, once the drop that
    /// asked for it is over: reordering remakes the rows, the dropped-on
    /// one included.
    fn move_soon(self: &Rc<Self>, page: &adw::TabPage, to: tabtree::Drop) {
        let (this, page) = (Rc::downgrade(self), page.downgrade());
        glib::idle_add_local_once(move || {
            if let (Some(this), Some(page)) = (this.upgrade(), page.upgrade()) {
                this.move_tab(&page, to);
            }
        });
    }

    fn move_tab(&self, page: &adw::TabPage, to: tabtree::Drop) {
        if !self.is_open(page) && !self.take(page) {
            return;
        }
        let from = self.tabs.page_position(page) as usize;
        if let Some(moved) = tabtree::move_subtree(&self.nodes(), from, to) {
            self.rearrange(&moved);
        }
    }

    /// Moves `page` and the tabs under it a step in the tree. Returns
    /// whether it could.
    pub fn step(&self, page: &adw::TabPage, step: tabtree::Step) -> bool {
        if !self.is_open(page) {
            return false;
        }
        let at = self.tabs.page_position(page) as usize;
        let Some(moved) = tabtree::step(&self.nodes(), at, step) else { return false };
        self.rearrange(&moved);
        true
    }

    /// Puts the tabs in the order of `moved`, with its tree.
    fn rearrange(&self, moved: &[Node]) {
        let pages: HashMap<u64, adw::TabPage> =
            (0..self.tabs.n_pages()).map(|i| self.tabs.nth_page(i)).map(|page| (tab_id(&page), page)).collect();
        self.moving.set(true);
        for (i, n) in moved.iter().enumerate() {
            if let Some(page) = pages.get(&n.id) {
                self.tabs.reorder_page(page, i as i32);
            }
        }
        self.moving.set(false);
        self.set_nodes(moved);
        self.sync_selection();
        crate::events::look_soon();
    }

    /// Puts the tabs in the order of `pages`, each under the one at the
    /// place `parents` has for it, as another Insulr has them.
    pub fn put_in_order(&self, pages: &[adw::TabPage], parents: &[Option<usize>]) {
        let parent = |i: usize| parents.get(i).copied().flatten().and_then(|at| pages.get(at)).map(tab_id);
        let mut nodes: Vec<Node> =
            pages.iter().enumerate().map(|(i, page)| Node { id: tab_id(page), parent: parent(i) }).collect();
        tabtree::normalize(&mut nodes);
        if nodes != self.nodes() {
            self.rearrange(&nodes);
        }
    }

    /// Whether `page`, from another list, may come.
    fn accepts(&self, page: &adw::TabPage) -> bool {
        self.accept.borrow().as_ref().is_some_and(|accept| accept(page))
    }

    /// Takes `page` from the tab view it's in, if it may come, as the last
    /// tab.
    fn take(&self, page: &adw::TabPage) -> bool {
        let from = page.child().ancestor(adw::TabView::static_type()).and_downcast::<adw::TabView>();
        let Some(from) = from.filter(|from| *from != self.tabs && self.accepts(page)) else { return false };
        from.transfer_page(page, &self.tabs, self.tabs.n_pages());
        self.is_open(page)
    }

    /// Where a tab dropped at height `y` of `row` would go, if it can.
    fn drop_at(&self, row: &gtk::Widget, y: f64, value: Option<&glib::Value>) -> Option<tabtree::Drop> {
        let target = row_page(row).filter(|p| self.is_open(p))?;
        let dragged = value.and_then(dragged).filter(|p| self.is_open(p) || self.accepts(p))?;
        let t = self.tabs.page_position(&target) as usize;
        let h = row.height().max(1) as f64;
        let to = if y < h / 4.0 {
            tabtree::Drop::Before(t)
        } else if y > h * 3.0 / 4.0 {
            tabtree::Drop::After(t)
        } else {
            tabtree::Drop::Into(t)
        };
        // From another list, it comes on its own, without the tabs under it.
        if !self.is_open(&dragged) {
            return Some(to);
        }
        let from = self.tabs.page_position(&dragged) as usize;
        tabtree::move_subtree(&self.nodes(), from, to).map(|_| to)
    }

    /// Lets `row` be dragged, and take dragged tabs.
    fn draggable(self: &Rc<Self>, page: &adw::TabPage, row: &gtk::Box) {
        drag_source(page, row);
        let target = gtk::DropTarget::builder().actions(gdk::DragAction::MOVE).preload(true).build();
        target.set_types(&[TabDrag::static_type()]);
        let weak = Rc::downgrade(self);
        target.connect_motion(move |target, _, y| {
            let (Some(this), Some(row)) = (weak.upgrade(), target.widget()) else { return gdk::DragAction::empty() };
            let to = this.drop_at(&row, y, target.value().as_ref());
            show_drop(&row, to);
            if to.is_some() { gdk::DragAction::MOVE } else { gdk::DragAction::empty() }
        });
        target.connect_leave(|target| {
            if let Some(row) = target.widget() {
                show_drop(&row, None);
            }
        });
        let weak = Rc::downgrade(self);
        target.connect_drop(move |target, value, _, y| {
            let (Some(this), Some(row)) = (weak.upgrade(), target.widget()) else { return false };
            show_drop(&row, None);
            let (Some(to), Some(page)) = (this.drop_at(&row, y, Some(value)), dragged(value)) else { return false };
            this.move_soon(&page, to);
            true
        });
        row.add_controller(target);
    }

    fn is_open(&self, page: &adw::TabPage) -> bool {
        (0..self.tabs.n_pages()).any(|i| self.tabs.nth_page(i) == *page)
    }

    /// Adds a tab at `place` in the tree.
    pub fn insert(&self, child: &impl IsA<gtk::Widget>, place: Place) -> adw::TabPage {
        let mut nodes = self.nodes();
        let (position, parent) = tabtree::place(&nodes, place);
        self.inserting.set(true);
        let page = self.tabs.insert(child, position as i32);
        self.inserting.set(false);
        let node = Node { id: next_tab_id(), parent };
        NODE_KEY.set(&page, node);
        nodes.insert(position, node);
        // The others are as deep as they were.
        if let Some(row) = self.row_of(&page) {
            self.style_row(&page, &row, tabtree::depth(&nodes, position));
        }
        number_rows_soon(&self.list);
        page
    }

    /// Where a new child or sibling of `page` goes.
    pub fn child_of(&self, page: &adw::TabPage) -> Place {
        Place::ChildOf(self.tabs.page_position(page) as usize)
    }

    pub fn sibling_of(&self, page: &adw::TabPage) -> Place {
        Place::SiblingOf(self.tabs.page_position(page) as usize)
    }

    /// For each tab in order, the position of the tab it's under in the
    /// tree, if it's under one.
    pub fn parents(&self) -> Vec<Option<usize>> {
        tabtree::parents(&self.nodes())
    }

    /// The tabs' places in the tree, in tab order.
    fn nodes(&self) -> Vec<Node> {
        (0..self.tabs.n_pages()).map(|i| node(&self.tabs.nth_page(i))).collect()
    }

    /// Stores `nodes` (in tab order) and redraws the tree.
    fn set_nodes(&self, nodes: &[Node]) {
        for (i, n) in nodes.iter().enumerate().take(self.tabs.n_pages() as usize) {
            NODE_KEY.set(&self.tabs.nth_page(i as i32), *n);
        }
        self.refresh();
    }

    fn normalize(&self) {
        let mut nodes = self.nodes();
        tabtree::normalize(&mut nodes);
        self.set_nodes(&nodes);
    }

    /// Indents each row by its tab's depth, and decorates it. Rows go by
    /// their own page, not their position: while a tab closes the list
    /// still has its row, and moving a tab recreates the rows it passed.
    pub fn refresh(&self) {
        let nodes = self.nodes();
        let depths: HashMap<u64, usize> = nodes.iter().map(|node| node.id).zip(tabtree::depths(&nodes)).collect();
        for row in self.rows() {
            let Some(page) = row_page(&row) else { continue };
            if let Some(depth) = depths.get(&tab_id(&page)) {
                self.style_row(&page, &row, *depth);
            }
        }
        number_rows_soon(&self.list);
    }

    /// The rows' contents.
    fn rows(&self) -> Vec<gtk::Widget> {
        std::iter::successors(self.list.first_child(), |r| r.next_sibling())
            .filter_map(|r| r.downcast::<gtk::ListBoxRow>().ok())
            .filter_map(|r| r.child())
            .collect()
    }

    /// The row showing `page`.
    pub fn row_of(&self, page: &adw::TabPage) -> Option<gtk::Widget> {
        row_in(&self.list, page)
    }

    fn style_row(&self, page: &adw::TabPage, row: &gtk::Widget, depth: usize) {
        row.set_margin_start(depth as i32 * INDENT);
        if let Some(decorate) = self.decorate.borrow().as_ref() {
            decorate(page, row);
        }
    }

    /// Shows each of the first nine tabs' digit before its title, or hides
    /// them.
    pub fn show_numbers(&self, on: bool) {
        for (i, row) in self.rows().iter().enumerate() {
            let Some(number) = row.first_child().and_downcast::<gtk::Label>() else { continue };
            number.set_label(&(i + 1).to_string());
            number.set_visible(on && i < 9);
        }
    }

    fn sync_selection(&self) {
        self.syncing.set(true);
        let selected = self.tabs.selected_page();
        let row =
            selected.and_then(|page| self.row_of(&page)).and_then(|r| r.parent()).and_downcast::<gtk::ListBoxRow>();
        self.list.select_row(row.as_ref());
        self.syncing.set(false);
    }
}

/// Puts the tab sidebar that starts `split` on the right of the tabs, or
/// back on the left. A right-to-left paned lays its start child out on the
/// right and still measures its position from that child, so the sidebar
/// keeps its width; the children keep their own direction.
pub fn set_side(split: &gtk::Paned, right: bool) {
    split.set_direction(if right { gtk::TextDirection::Rtl } else { gtk::TextDirection::Ltr });
}

/// Lets `row`, `page`'s, be dragged, carrying the tab, from anywhere on it
/// but its buttons.
pub fn drag_source(page: &adw::TabPage, row: &gtk::Box) {
    let source = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
    let page_weak = page.downgrade();
    // Where it was picked up, so it moves with the pointer from there.
    let grab = Rc::new(Cell::new((0, 0)));
    let grabbed = grab.clone();
    source.connect_prepare(move |source, x, y| {
        // Not from the close button.
        let row = source.widget()?;
        let on_button = std::iter::successors(row.pick(x, y, gtk::PickFlags::DEFAULT), |w| w.parent())
            .take_while(|w| *w != row)
            .any(|w| w.is::<gtk::Button>());
        grabbed.set((x as i32, y as i32));
        (!on_button).then(|| gdk::ContentProvider::for_value(&TabDrag(page_weak.clone()).to_value()))
    });
    source.connect_drag_begin(move |source, _| {
        if let Some(row) = source.widget() {
            let (x, y) = grab.get();
            source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row))), x, y);
        }
    });
    row.add_controller(source);
}

/// Marks where a tab dragged over `row` would go.
pub fn show_drop(row: &gtk::Widget, to: Option<tabtree::Drop>) {
    for class in DROP_CLASSES {
        row.remove_css_class(class);
    }
    match to {
        Some(tabtree::Drop::Before(_)) => row.add_css_class("drop-before"),
        Some(tabtree::Drop::After(_)) => row.add_css_class("drop-after"),
        Some(tabtree::Drop::Into(_)) => row.add_css_class("drop-into"),
        _ => {}
    }
}

/// The tab a tab drag carries.
pub fn dragged(value: &glib::Value) -> Option<adw::TabPage> {
    value.get::<TabDrag>().ok()?.0.upgrade()
}

fn next_tab_id() -> u64 {
    // Unique across views, so a tab dragged between them keeps a unique id.
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn has_node(page: &adw::TabPage) -> bool {
    NODE_KEY.is_set(page)
}

/// The number that tells tab `page` apart from every other, in any view,
/// for as long as Insulr runs.
pub fn tab_id(page: &adw::TabPage) -> u64 {
    node(page).id
}

/// A tab's place in the tree; one without (yet) is at the top level.
fn node(page: &adw::TabPage) -> Node {
    if let Some(node) = NODE_KEY.get(page) {
        return node;
    }
    let node = Node { id: next_tab_id(), parent: None };
    NODE_KEY.set(page, node);
    node
}

impl TabList {
    /// Puts each row's usage figures on a line of their own, under its
    /// name, or beside it.
    pub fn set_usage_below(&self, below: bool) {
        if self.usage_below.replace(below) == below {
            return;
        }
        for row in self.rows() {
            if below {
                row.add_css_class(tabrow::BELOW);
            } else {
                row.remove_css_class(tabrow::BELOW);
            }
            row.queue_resize();
        }
    }

    /// Shows what `page`'s panes use in its row, and in its tooltip
    /// `breakdown`, or with `None` stops.
    pub fn set_usage(&self, page: &adw::TabPage, shown: Option<usage::Badge>, breakdown: Option<usage::Breakdown>) {
        show_usage(self.row_of(page).as_ref(), page, shown, breakdown);
    }
}

/// Shows what `page`'s panes use in `row`, its row in a list, and in its
/// tooltip `breakdown`, and keeps them for the rows made for it later.
pub fn show_usage(
    row: Option<&gtk::Widget>,
    page: &adw::TabPage,
    shown: Option<usage::Badge>,
    breakdown: Option<usage::Breakdown>,
) {
    USAGE_KEY.set(page, (shown.clone(), breakdown.clone()));
    let badge = row.and_then(|row| {
        std::iter::successors(row.first_child(), |c| c.next_sibling()).find(|c| c.has_css_class("tab-usage"))
    });
    if let Some(badge) = badge {
        usage::show_badge(&badge, shown, breakdown);
    }
}

/// What `page`'s rows last showed of its panes' usage.
fn kept_usage(page: &adw::TabPage) -> Option<(Option<usage::Badge>, Option<usage::Breakdown>)> {
    USAGE_KEY.get(page)
}

/// The content of the row showing `page` in `list`.
pub fn row_in(list: &gtk::ListBox, page: &adw::TabPage) -> Option<gtk::Widget> {
    let rows = ROWS_KEY.shared(page)?;
    rows.iter().filter_map(|row| row.upgrade()).find(|row| row.is_ancestor(list))
}

/// The tab a row's content shows.
pub fn row_page(row: &gtk::Widget) -> Option<adw::TabPage> {
    ROW_PAGE_KEY.get(row).and_then(|kept| kept.upgrade())
}

/// Whether a tab's root's CSS class `class` is one its row takes too: its
/// color.
fn mirrored(class: &str) -> bool {
    class.starts_with(crate::panes::TAB_COLOR)
}

/// Has a screen reader call each tab in `list` by its number there too, as
/// the shortcuts that go to one do. Without it, one leaves out the name of a
/// tab that's the same as its terminal's title, which it has just been told.
/// Once for all the tabs that come or go together, as Insulr starts or a
/// tab closes with those under it.
pub fn number_rows_soon(list: &gtk::ListBox) {
    if NUMBERING.is_set(list) {
        return;
    }
    NUMBERING.set(list, ());
    let list = list.downgrade();
    glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
        if let Some(list) = list.upgrade() {
            NUMBERING.remove(&list);
            let rows = std::iter::successors(list.first_child(), |row| row.next_sibling());
            for (i, row) in rows.filter(|row| row.is_child_visible()).enumerate() {
                crate::a11y::number(&row, i + 1);
            }
        }
        glib::ControlFlow::Break
    });
}

/// The row of `list` for tab `page`: its title, the tally of its panes'
/// states, its usage figures and a close button, and under its title what
/// its agent said.
pub fn tab_row<L: Rows + 'static>(page: &adw::TabPage, list: Weak<L>) -> gtk::Widget {
    let label = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
    page.bind_property("title", &label, "label").sync_create().build();
    // The indicator, as the tab bar shows it.
    let dot = gtk::Image::new();
    page.bind_property("indicator-icon", &dot, "gicon").sync_create().build();
    page.bind_property("indicator-tooltip", &dot, "tooltip-text").sync_create().build();
    // Not while it's the mark of its panes' state, which the row's tally
    // shows, nor while it restores the panes a maximized one hides: the tab
    // bar's own button for that.
    let show_dot = |dot: &gtk::Image, page: &adw::TabPage| {
        let cue = crate::window::indicator_is_cue(page);
        dot.set_visible(page.indicator_icon().is_some() && !cue && !page.is_indicator_activatable());
    };
    show_dot(&dot, page);
    let dot_handler = page.connect_indicator_icon_notify(glib::clone!(
        #[weak]
        dot,
        move |page| show_dot(&dot, page)
    ));
    let restore_handler = page.connect_indicator_activatable_notify(glib::clone!(
        #[weak]
        dot,
        move |page| show_dot(&dot, page)
    ));
    // The tally of its panes' states, after its name, and on a line under
    // it what the agent that most needs a person said (see
    // `window::marks`).
    let tally = crate::cue::new_tally();
    tally.add_css_class("tab-tally");
    let new = crate::cue::new_tag();
    new.add_css_class("tab-new");
    // Up to three lines of it, then cut short.
    let said = gtk::Label::builder()
        .xalign(0.0)
        .visible(false)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .lines(3)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "tab-said"])
        .build();
    crate::window::attach_tab_row(page, &label, &new, &tally, &said);
    // Its color, as its root's classes say.
    let mirror = |row: &gtk::Box, root: &gtk::Widget| {
        let wanted: Vec<glib::GString> = root.css_classes().into_iter().filter(|c| mirrored(c)).collect();
        for class in row.css_classes().into_iter().filter(|c| mirrored(c) && !wanted.contains(c)) {
            row.remove_css_class(&class);
        }
        for class in wanted {
            row.add_css_class(&class);
        }
    };
    let row = gtk::Box::builder().css_classes(["tab-row"]).build();
    mirror(&row, &page.child());
    let agent_handler = page.child().connect_css_classes_notify(glib::clone!(
        #[weak]
        row,
        move |root| mirror(&row, root)
    ));
    let close = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text(gettext("Close tab"))
        .focus_on_click(false)
        .css_classes(["flat", "circular", "pane-button"])
        .valign(gtk::Align::Center)
        .build();
    let page_weak = page.downgrade();
    let close_list = list.clone();
    close.connect_clicked(move |_| {
        if let (Some(list), Some(page)) = (close_list.upgrade(), page_weak.upgrade()) {
            list.close(&page);
        }
    });
    // The digit that goes to it, while the modifiers for that are held.
    let number = gtk::Label::builder()
        .valign(gtk::Align::Center)
        .visible(false)
        .css_classes(["keycap", "caption", "sidebar-number"])
        .build();
    // What its panes' processes use, and how many there are, while the
    // window shows that.
    let usage = usage::badge("tab-usage", "view-grid-symbolic");
    if let Some((shown, breakdown)) = kept_usage(page) {
        usage::show_badge(usage.upcast_ref(), shown, breakdown);
    }
    row.set_layout_manager(Some(tabrow::TabRowLayout::new(|row| row_page(row).is_some_and(|p| named(&p)))));
    if list.upgrade().is_some_and(|l| l.below()) {
        row.add_css_class(tabrow::BELOW);
    }
    ROW_PAGE_KEY.set(&row, page.downgrade());
    let mut rows = ROWS_KEY.get(page).unwrap_or_default();
    rows.retain(|row| row.upgrade().is_some());
    rows.push(row.upcast_ref::<gtk::Widget>().downgrade());
    ROWS_KEY.set(page, rows);
    // Hovering shows its whole name and each of its panes.
    let hovered = page.downgrade();
    crate::window::hover::rich(&row, move || crate::window::hover::tab(&hovered.upgrade()?));
    row.append(&number);
    row.append(&dot);
    row.append(&label);
    row.append(&new);
    row.append(&tally);
    row.append(&said);
    row.append(&usage);
    row.append(&close);
    // Something new in it since it was last shown, such as a terminal's
    // output, puts its name in bold.
    let handler = page.connect_needs_attention_notify(crate::window::show_tab_rows);
    // Rows are made anew as tabs move, so each one lets go of its page.
    let held = RefCell::new(Some((
        page.downgrade(),
        [handler, dot_handler, restore_handler],
        page.child().downgrade(),
        agent_handler,
    )));
    row.connect_destroy(move |_| {
        if let Some((page, handlers, root, agent_handler)) = held.take() {
            if let Some(page) = page.upgrade() {
                for handler in handlers {
                    page.disconnect(handler);
                }
            }
            if let Some(root) = root.upgrade() {
                root.disconnect(agent_handler);
            }
        }
    });
    // Clicking a tab, or its close button, leaves the keyboard focus in the
    // panes.
    let item =
        gtk::ListBoxRow::builder().child(&row).focus_on_click(false).accessible_role(gtk::AccessibleRole::Tab).build();
    if let Some(list) = list.upgrade() {
        list.drag(page, &row);
        list.setup_row(page, row.upcast_ref());
        list.style(row.upcast_ref());
    }
    crate::a11y::name_by(&item, &[label.upcast_ref(), tally.upcast_ref(), said.upcast_ref()]);
    item.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::closed::{alone, started};

    #[test]
    fn a_tab_has_its_row_in_each_list() {
        alone("tablist::tests::a_tab_has_its_row_in_each_list", || {
            if !started() {
                return;
            }
            let own = TabList::new(&adw::TabView::new());
            own.bind();
            // Another of the same tabs, as the window's Mixed list is.
            let (mixed, list) = (gtk::ListBox::new(), Rc::downgrade(&own));
            mixed.bind_model(Some(&own.tabs.pages()), move |page| tab_row(page.downcast_ref().unwrap(), list.clone()));
            let add = |place| own.insert(&gtk::Box::default(), place);
            let first = add(Place::End);
            let last = add(Place::End);
            let child = add(own.child_of(&first));
            let below = add(own.child_of(&child));
            let second = add(own.child_of(&first));
            for (page, depth) in [(&first, 0), (&child, 1), (&below, 2), (&second, 1), (&last, 0)] {
                let (row, other) = (own.row_of(page).unwrap(), row_in(&mixed, page).unwrap());
                assert_ne!(row, other);
                assert_eq!((row_page(&row).as_ref(), row_page(&other).as_ref()), (Some(page), Some(page)));
                assert_eq!(row.margin_start(), depth * INDENT);
            }
        });
    }
}
