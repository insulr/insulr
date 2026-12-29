//! A window's tabs of every workspace open in it, in one list down its
//! sidebar, mixed in whatever order they're put, each marked with its
//! workspace's icon in its color (`SidebarTabs::Mixed`). They form a tree
//! of their own, as a tab sidebar's do, any tab under any other, apart
//! from each workspace's own tree, which the tab bar and the tab sidebar
//! keep. A tab stays in its workspace wherever it sits in the list. The
//! list keeps up with the tabs whatever the sidebar shows, and makes rows
//! only while it shows them.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use insulr_core::windows::MixedPlace;

use super::App;
use crate::data::Key;
use crate::i18n::gettext;
use crate::panes;
use crate::tablist::{self, Rows};
use crate::tabtree::{self, Node, Place, Step};

/// On a tab: the tab it's under in the mixed list, by its id (see
/// `tablist::tab_id`).
const UNDER: Key<u64> = Key::new("insulr-mixed-under");
/// On a tab put back from a session: where it was in the list, until the
/// list is put back in that order.
const WAS: Key<MixedPlace> = Key::new("insulr-mixed-was");
/// The mark of a row's workspace, among the row's parts.
const MARK: &str = "mixed-mark";

pub(super) struct Mixed {
    pub list: gtk::ListBox,
    /// Its heading and it, under the workspaces in the sidebar.
    pub section: gtk::Box,
    /// The tabs, in the list's order.
    store: gio::ListStore,
    app: RefCell<Weak<App>>,
    /// The rows' selection is being made to match the tab shown.
    syncing: Cell<bool>,
    /// Rows are made for the tabs, while the sidebar shows them.
    bound: Cell<bool>,
    /// Rows show their usage figures on a line of their own.
    below: Cell<bool>,
}

fn under(page: &adw::TabPage) -> Option<u64> {
    UNDER.get(page)
}

fn set_under(page: &adw::TabPage, parent: Option<u64>) {
    match parent {
        Some(id) => UNDER.set(page, id),
        None => UNDER.remove(page),
    }
}

/// The tab view `page` is in.
fn tabs_of(page: &adw::TabPage) -> Option<adw::TabView> {
    page.child().ancestor(adw::TabView::static_type()).and_downcast()
}

impl Mixed {
    pub fn new() -> Rc<Mixed> {
        let list = gtk::ListBox::builder()
            .css_classes(["tab-list", "mixed-tabs"])
            .activate_on_single_click(false)
            .tab_behavior(gtk::ListTabBehavior::Item)
            .accessible_role(gtk::AccessibleRole::TabList)
            .build();
        crate::a11y::name(&list, &gettext("Tabs"));
        crate::a11y::tell_selection(&list);
        let heading = gtk::Label::builder()
            .label(gettext("Tabs"))
            .xalign(0.0)
            .css_classes(["heading", "sidebar-heading"])
            .build();
        let section = gtk::Box::builder().orientation(gtk::Orientation::Vertical).visible(false).build();
        section.append(&heading);
        section.append(&list);
        Rc::new(Mixed {
            list,
            section,
            store: gio::ListStore::new::<adw::TabPage>(),
            app: RefCell::default(),
            syncing: Cell::new(false),
            bound: Cell::new(false),
            below: Cell::new(false),
        })
    }

    /// Ties the list to its window: choosing a row shows its tab, a
    /// double-click renames it, and only the tabs of the profile the
    /// window shows are listed.
    pub fn connect(self: &Rc<Self>, app: &Rc<App>) {
        *self.app.borrow_mut() = Rc::downgrade(app);
        let weak = Rc::downgrade(self);
        self.list.connect_row_selected(move |_, row| {
            let Some(this) = weak.upgrade() else { return };
            let page = row.and_then(|r| r.child()).and_then(|c| tablist::row_page(&c));
            if let (false, Some(page), Some(app)) = (this.syncing.get(), page, this.app()) {
                app.show_page(&page);
            }
        });
        let weak = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, row| {
            let (Some(app), Some(page)) =
                (weak.upgrade().and_then(|this| this.app()), row.child().and_then(|c| tablist::row_page(&c)))
            else {
                return;
            };
            app.activate_tab(&page);
        });
        let weak = Rc::downgrade(self);
        self.list.set_filter_func(move |row| {
            let page = row.child().and_then(|c| tablist::row_page(&c));
            match (weak.upgrade().and_then(|this| this.app()), page) {
                (Some(app), Some(page)) => app.in_profile_shown(&page),
                _ => true,
            }
        });
    }

    fn app(&self) -> Option<Rc<App>> {
        self.app.borrow().upgrade()
    }

    /// Makes rows for the tabs while the sidebar lists them mixed, and none
    /// otherwise.
    pub fn set_shown(self: &Rc<Self>, on: bool) {
        self.section.set_visible(on);
        if self.bound.replace(on) == on {
            return;
        }
        self.syncing.set(true);
        if on {
            let weak = Rc::downgrade(self);
            self.list.bind_model(Some(&self.store), move |obj| {
                let page = obj.downcast_ref::<adw::TabPage>().expect("pages are TabPages");
                tablist::tab_row(page, weak.clone())
            });
        } else {
            self.list.bind_model(None::<&gio::ListStore>, |_| gtk::Box::default().upcast());
        }
        self.syncing.set(false);
        self.sync_selection();
    }

    /// Lists only the tabs of the profile the window shows now.
    pub fn refilter(&self) {
        self.list.invalidate_filter();
        tablist::number_rows_soon(&self.list);
        self.sync_selection();
    }

    fn pages(&self) -> Vec<adw::TabPage> {
        (0..self.store.n_items()).filter_map(|i| self.store.item(i).and_downcast()).collect()
    }

    /// The tabs of the profile the window shows, in the list's order.
    pub fn shown_pages(&self) -> Vec<adw::TabPage> {
        let app = self.app();
        self.pages().into_iter().filter(|page| app.as_ref().is_none_or(|app| app.in_profile_shown(page))).collect()
    }

    fn position(&self, page: &adw::TabPage) -> Option<usize> {
        self.pages().iter().position(|p| p == page)
    }

    /// The tabs' places in the list's tree, in its order.
    fn nodes(&self) -> Vec<Node> {
        self.pages().iter().map(|page| Node { id: tablist::tab_id(page), parent: under(page) }).collect()
    }

    /// Puts the tabs in the order of `nodes`, each under the one it says.
    fn arrange(&self, nodes: &[Node]) {
        let pages = self.pages();
        let by_id: HashMap<u64, &adw::TabPage> = pages.iter().map(|page| (tablist::tab_id(page), page)).collect();
        let ordered: Vec<adw::TabPage> = nodes
            .iter()
            .filter_map(|n| {
                let page = *by_id.get(&n.id)?;
                set_under(page, n.parent);
                Some(page.clone())
            })
            .collect();
        // Each tab that's put in the list again has its row made again.
        let (from, to) = tabtree::changed(&pages, &ordered);
        self.syncing.set(true);
        self.store.splice(from.start as u32, from.len() as u32, &ordered[to]);
        self.syncing.set(false);
        self.refresh();
        self.sync_selection();
        crate::events::look_soon();
    }

    /// Lists `page`, a tab that has just come to one of the window's
    /// views, last, at the top level. It's put where it goes after, if
    /// that's elsewhere (see `place`).
    pub fn add(&self, page: &adw::TabPage) {
        if self.position(page).is_some() {
            return;
        }
        set_under(page, None);
        self.syncing.set(true);
        self.store.append(page);
        self.syncing.set(false);
        self.sync_selection();
    }

    /// Takes `page`, a tab that closed or left the window, out of the list.
    /// The tabs under it go under the one it was under.
    pub fn remove(&self, page: &adw::TabPage) {
        let Some(at) = self.position(page) else { return };
        let (id, parent) = (tablist::tab_id(page), under(page));
        for other in self.pages().iter().filter(|p| under(p) == Some(id)) {
            set_under(other, parent);
        }
        set_under(page, None);
        self.syncing.set(true);
        self.store.remove(at as u32);
        self.syncing.set(false);
        self.refresh();
    }

    /// Puts `page`, a new tab, under `near` with `child`, else beside it,
    /// after the tabs already under it, as its workspace's tree has it.
    pub fn place(&self, page: &adw::TabPage, near: &adw::TabPage, child: bool) {
        let mut nodes = self.nodes();
        let Some(at) = nodes.iter().position(|n| n.id == tablist::tab_id(page)) else { return };
        // New, with none under it yet.
        let node = nodes.remove(at);
        let Some(i) = nodes.iter().position(|n| n.id == tablist::tab_id(near)) else { return };
        let (position, parent) = tabtree::place(&nodes, if child { Place::ChildOf(i) } else { Place::SiblingOf(i) });
        nodes.insert(position, Node { parent, ..node });
        self.arrange(&nodes);
    }

    /// Moves `page` and the tabs under it a step in the tree. Returns
    /// whether it could.
    pub fn step(&self, page: &adw::TabPage, step: Step) -> bool {
        let Some(at) = self.position(page) else { return false };
        let Some(moved) = tabtree::step(&self.nodes(), at, step) else { return false };
        self.arrange(&moved);
        true
    }

    /// Where each tab is in the list, by its id (see `tablist::tab_id`),
    /// for a session to put it back there.
    pub fn places(&self) -> HashMap<u64, MixedPlace> {
        let nodes = self.nodes();
        let under = tabtree::parents(&nodes);
        nodes.iter().zip(under).enumerate().map(|(at, (n, under))| (n.id, MixedPlace { at, under })).collect()
    }

    /// Remembers where `page`, put back from a session, was in the list.
    pub fn was(page: &adw::TabPage, place: Option<MixedPlace>) {
        if let Some(place) = place {
            WAS.set(page, place);
        }
    }

    /// Puts the tabs put back from a session where they were, and the
    /// others after them in the order they came.
    pub fn put_back(&self) {
        let pages = self.pages();
        let was: Vec<Option<MixedPlace>> = pages.iter().map(|page| WAS.take(page)).collect();
        let mut order: Vec<usize> = (0..pages.len()).collect();
        order.sort_by_key(|&i| was[i].map_or(usize::MAX, |place| place.at));
        let mut nodes: Vec<Node> = order
            .iter()
            .map(|&i| {
                let parent = was[i]
                    .and_then(|place| place.under)
                    .and_then(|under| (0..pages.len()).find(|&j| was[j].is_some_and(|place| place.at == under)))
                    .map(|j| tablist::tab_id(&pages[j]));
                Node { id: tablist::tab_id(&pages[i]), parent }
            })
            .collect();
        tabtree::normalize(&mut nodes);
        self.arrange(&nodes);
    }

    /// The row showing `page`, while rows are made.
    fn row_of(&self, page: &adw::TabPage) -> Option<gtk::Widget> {
        tablist::row_in(&self.list, page)
    }

    fn rows(&self) -> Vec<gtk::Widget> {
        std::iter::successors(self.list.first_child(), |r| r.next_sibling())
            .filter_map(|r| r.downcast::<gtk::ListBoxRow>().ok())
            .filter_map(|r| r.child())
            .collect()
    }

    /// Selects the row of the tab the window shows.
    pub fn sync_selection(&self) {
        let shown = self.app().and_then(|app| app.current_tabs()).and_then(|tabs| tabs.selected_page());
        let row = shown.and_then(|page| self.row_of(&page)).and_then(|r| r.parent()).and_downcast::<gtk::ListBoxRow>();
        self.syncing.set(true);
        self.list.select_row(row.as_ref());
        self.syncing.set(false);
    }

    /// Indents each row by its tab's depth, and marks it with its
    /// workspace, as that looks now.
    pub fn refresh(&self) {
        let nodes = self.nodes();
        let depths: HashMap<u64, usize> = nodes.iter().map(|node| node.id).zip(tabtree::depths(&nodes)).collect();
        for row in self.rows() {
            let Some(page) = tablist::row_page(&row) else { continue };
            self.style_row(&page, &row, depths.get(&tablist::tab_id(&page)).copied());
        }
        tablist::number_rows_soon(&self.list);
    }

    fn style_row(&self, page: &adw::TabPage, row: &gtk::Widget, depth: Option<usize>) {
        if let Some(depth) = depth {
            row.set_margin_start(depth as i32 * tablist::INDENT);
        }
        let mark = std::iter::successors(row.first_child(), |c| c.next_sibling())
            .find(|c| c.has_css_class(MARK))
            .and_downcast::<gtk::Box>();
        if let (Some(mark), Some(app), Some(view)) = (mark, self.app(), panes::view_of(&page.child())) {
            app.mark_with_view(&mark, &view);
        }
    }

    /// Shows each of the first nine listed tabs' digit before its title, or
    /// hides them.
    pub fn show_numbers(&self, on: bool) {
        let rows = self.rows().into_iter().filter(|row| row.parent().is_some_and(|r| r.is_child_visible()));
        for (i, row) in rows.enumerate() {
            let Some(number) = row.first_child().and_downcast::<gtk::Label>() else { continue };
            number.set_label(&(i + 1).to_string());
            number.set_visible(on && i < 9);
        }
    }

    /// Puts each row's usage figures on a line of their own, under its
    /// name, or beside it.
    pub fn set_usage_below(&self, below: bool) {
        if self.below.replace(below) == below {
            return;
        }
        for row in self.rows() {
            if below {
                row.add_css_class(crate::tabrow::BELOW);
            } else {
                row.remove_css_class(crate::tabrow::BELOW);
            }
            row.queue_resize();
        }
    }

    /// Shows what `page`'s panes use in its row, as its tab sidebar's row
    /// does.
    pub fn set_usage(
        &self,
        page: &adw::TabPage,
        shown: Option<crate::usage::Badge>,
        breakdown: Option<crate::usage::Breakdown>,
    ) {
        tablist::show_usage(self.row_of(page).as_ref(), page, shown, breakdown);
    }

    /// Where a tab dropped at height `y` of `row` would go, if it can: it
    /// has to be one of the list's.
    fn drop_at(&self, row: &gtk::Widget, y: f64, value: Option<&glib::Value>) -> Option<tabtree::Drop> {
        let target = self.position(&tablist::row_page(row)?)?;
        let from = self.position(&value.and_then(tablist::dragged)?)?;
        let h = row.height().max(1) as f64;
        let to = if y < h / 4.0 {
            tabtree::Drop::Before(target)
        } else if y > h * 3.0 / 4.0 {
            tabtree::Drop::After(target)
        } else {
            tabtree::Drop::Into(target)
        };
        tabtree::move_subtree(&self.nodes(), from, to).map(|_| to)
    }

    /// Moves `page` and the tabs under it to `to`, once the drop that asked
    /// for it is over: moving remakes the rows, the dropped-on one too.
    fn move_soon(self: &Rc<Self>, page: &adw::TabPage, to: tabtree::Drop) {
        let (this, page) = (Rc::downgrade(self), page.downgrade());
        glib::idle_add_local_once(move || {
            let (Some(this), Some(page)) = (this.upgrade(), page.upgrade()) else { return };
            let Some(from) = this.position(&page) else { return };
            if let Some(moved) = tabtree::move_subtree(&this.nodes(), from, to) {
                this.arrange(&moved);
            }
        });
    }
}

impl Rows for Mixed {
    fn close(&self, page: &adw::TabPage) {
        if let Some(tabs) = tabs_of(page) {
            tabs.close_page(page);
        }
    }

    fn below(&self) -> bool {
        self.below.get()
    }

    fn drag(self: &Rc<Self>, page: &adw::TabPage, row: &gtk::Box) {
        tablist::drag_source(page, row);
        let target = gtk::DropTarget::builder().actions(gdk::DragAction::MOVE).preload(true).build();
        target.set_types(&[tablist::TabDrag::static_type()]);
        let weak = Rc::downgrade(self);
        target.connect_motion(move |target, _, y| {
            let (Some(this), Some(row)) = (weak.upgrade(), target.widget()) else { return gdk::DragAction::empty() };
            let to = this.drop_at(&row, y, target.value().as_ref());
            tablist::show_drop(&row, to);
            if to.is_some() { gdk::DragAction::MOVE } else { gdk::DragAction::empty() }
        });
        target.connect_leave(|target| {
            if let Some(row) = target.widget() {
                tablist::show_drop(&row, None);
            }
        });
        let weak = Rc::downgrade(self);
        target.connect_drop(move |target, value, _, y| {
            let (Some(this), Some(row)) = (weak.upgrade(), target.widget()) else { return false };
            tablist::show_drop(&row, None);
            let (Some(to), Some(page)) = (this.drop_at(&row, y, Some(value)), tablist::dragged(value)) else {
                return false;
            };
            this.move_soon(&page, to);
            true
        });
        row.add_controller(target);
    }

    /// A row's menu and pane drops, as a tab sidebar's rows have, with its
    /// workspace's mark after its digit. Any click shows its workspace
    /// first, so its menu acts there.
    fn setup_row(&self, page: &adw::TabPage, row: &gtk::Widget) {
        let Some(app) = self.app() else { return };
        // Its icon, or without one chosen, its initials.
        let mark = gtk::Box::builder().halign(gtk::Align::Center).css_classes([MARK]).build();
        mark.append(&gtk::Image::new());
        mark.append(&gtk::Label::builder().css_classes(["caption-heading"]).build());
        mark.insert_after(row, row.first_child().as_ref());
        let click = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        let (weak, page_weak) = (Rc::downgrade(&app), page.downgrade());
        click.connect_pressed(move |_, _, _, _| {
            let (Some(app), Some(page)) = (weak.upgrade(), page_weak.upgrade()) else { return };
            if let Some(view) = panes::view_of(&page.child())
                && app.current.borrow().as_deref() != Some(view.as_str())
            {
                app.select(&view);
            }
        });
        row.add_controller(click);
        app.setup_tab_row(page, row);
    }

    fn style(&self, row: &gtk::Widget) {
        let Some(page) = tablist::row_page(row) else { return };
        let nodes = self.nodes();
        let at = nodes.iter().position(|node| node.id == tablist::tab_id(&page));
        self.style_row(&page, row, at.map(|at| tabtree::depth(&nodes, at)));
        tablist::number_rows_soon(&self.list);
    }
}
