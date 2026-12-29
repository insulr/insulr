//! A list to pick from by typing: what's typed on top, and under it rows
//! in groups, one of them picked. Connection panes, the dialog that chooses
//! a connection and application panes' launchers each show one, so they
//! take the same keys, their rows have the same menu, and what they keep
//! by name (a connection saved, a program pinned) is asked for and removed
//! the same way.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};

use crate::i18n::{Said, Text, gettext, pgettext, pgettext_noop, said};
use crate::window::asking;
use crate::{editing, shortcuts};

/// On a row that's marked.
const MARKED: &str = "marked";

/// Where something picked opens instead of in the pane it was picked in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elsewhere {
    Tab,
    Right,
    Down,
}

/// Something a list offers.
pub trait Pick: Clone + 'static {
    /// The command line it runs, which tells it from the others.
    fn command(&self) -> &str;
}

/// A row of a list.
#[derive(Debug, Clone)]
pub enum Row<T> {
    /// A group's heading, or a note under it; neither is picked.
    Heading(String),
    Note(String),
    Item(T),
    /// Runs what's typed.
    Typed(String),
}

impl<T: Pick> Row<T> {
    /// The command it runs, when it's a row to pick.
    pub fn command(&self) -> Option<&str> {
        match self {
            Row::Heading(_) | Row::Note(_) => None,
            Row::Item(item) => Some(item.command()),
            Row::Typed(command) => Some(command),
        }
    }
}

/// How a row to pick shows.
pub struct Line {
    pub icon: gio::Icon,
    /// Larger, as an application's icon is.
    pub large: bool,
    pub name: String,
    pub detail: String,
    /// Shown at its end, such as whether it's running; empty for none.
    pub status: String,
    /// The group it's in, shown beside it; empty for none.
    pub group: String,
    /// A symbolic icon by name at its end, and its tooltip, for what the
    /// row's own icon doesn't say.
    pub mark: Option<(String, String)>,
}

impl Line {
    /// A line with a symbolic icon by name, in no group.
    pub fn new(icon: &str, name: &str, detail: &str) -> Line {
        Line {
            icon: gio::ThemedIcon::new(icon).upcast(),
            large: false,
            name: name.to_string(),
            detail: detail.to_string(),
            status: String::new(),
            group: String::new(),
            mark: None,
        }
    }
}

/// How each row to pick shows, given whether something's typed, and its
/// menu, given its place in the list.
type Lines<T> = dyn Fn(&Row<T>, bool) -> Line;
type Menus<T> = dyn Fn(&Row<T>, usize) -> Option<gio::Menu>;
/// What a list tells its owner: a row was chosen, by its place, and a key
/// was pressed that the list has no use for, which the owner may have.
type Chosen = dyn Fn(Option<usize>);
type Pressed = dyn Fn(gdk::Key, gdk::ModifierType) -> bool;

pub struct List<T: Pick> {
    /// What's typed with the buttons beside it, over the rows.
    pub widget: gtk::Box,
    pub bar: gtk::Box,
    pub entry: gtk::SearchEntry,
    list: gtk::ListBox,
    scroll: gtk::ScrolledWindow,
    /// Shared by the rows: right-click, and the Menu key. Not on the list,
    /// which takes only rows.
    menu: gtk::PopoverMenu,
    /// The place of the row that menu is of, while it's open.
    menu_of: Cell<usize>,
    actions: gio::SimpleActionGroup,
    /// What each row of the list is, in order.
    rows: RefCell<Vec<Row<T>>>,
    /// A row was picked by hand since the list last changed for what's
    /// typed; until then, the first is.
    moved: Cell<bool>,
    /// While nothing's typed, no row is picked until one is by hand (see
    /// `pick_nothing_untyped`).
    untyped_unpicked: Cell<bool>,
    lines: Box<Lines<T>>,
    menus: Box<Menus<T>>,
    on_changed: RefCell<Option<Rc<dyn Fn()>>>,
    on_chosen: RefCell<Option<Rc<Chosen>>>,
    on_pressed: RefCell<Option<Rc<Pressed>>>,
    on_picked: RefCell<Option<Rc<dyn Fn()>>>,
    on_escape: RefCell<Option<Rc<dyn Fn()>>>,
    /// Rows can be marked, to choose several at once (see `allow_marking`).
    marking: Cell<bool>,
    /// What's marked, in the order it was, whether or not what's typed
    /// lists it now.
    marked: RefCell<Vec<T>>,
    on_marked: RefCell<Option<Rc<dyn Fn()>>>,
}

/// Leaves room down the right of `list`, in `scroll`, while it scrolls, so
/// the scrollbar is beside the rows' buttons rather than over them.
pub fn gutter_while_scrolling(scroll: &gtk::ScrolledWindow, list: &impl IsA<gtk::Widget>) {
    let adjustment = scroll.vadjustment();
    let list = list.as_ref().downgrade();
    let mark = move |adjustment: &gtk::Adjustment| {
        let Some(list) = list.upgrade() else { return };
        match adjustment.upper() > adjustment.page_size() + 0.5 {
            true => list.add_css_class("scrolls"),
            false => list.remove_css_class("scrolls"),
        }
    };
    mark(&adjustment);
    adjustment.connect_changed(mark);
}

impl<T: Pick> List<T> {
    /// A list whose rows show as `lines` gives, with the menus `menus`
    /// gives. Its owner fills it with `show`, whenever `on_changed` says
    /// what's typed has changed.
    pub fn new(
        placeholder: &str,
        lines: impl Fn(&Row<T>, bool) -> Line + 'static,
        menus: impl Fn(&Row<T>, usize) -> Option<gio::Menu> + 'static,
    ) -> Rc<List<T>> {
        let entry = gtk::SearchEntry::builder().placeholder_text(placeholder).search_delay(0).hexpand(true).build();
        let bar = gtk::Box::builder().spacing(6).build();
        bar.append(&entry);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .activate_on_single_click(true)
            .css_classes(["picker-list"])
            .build();
        crate::a11y::picks_from(&entry, &list);
        let scroll =
            gtk::ScrolledWindow::builder().child(&list).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
        gutter_while_scrolling(&scroll, &list);
        let widget = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        widget.append(&bar);
        widget.append(&scroll);
        let menu = gtk::PopoverMenu::from_model(None::<&gio::MenuModel>);
        menu.set_has_arrow(false);
        menu.set_halign(gtk::Align::Start);
        menu.set_parent(&widget);
        widget.connect_destroy(glib::clone!(
            #[weak]
            menu,
            move |_| menu.unparent()
        ));
        let actions = gio::SimpleActionGroup::new();
        widget.insert_action_group("pick", Some(&actions));
        let this = Rc::new(List {
            widget,
            bar,
            entry,
            list,
            scroll,
            menu,
            menu_of: Cell::new(0),
            actions,
            rows: RefCell::default(),
            moved: Cell::new(false),
            untyped_unpicked: Cell::new(false),
            lines: Box::new(lines),
            menus: Box::new(menus),
            on_changed: RefCell::default(),
            on_chosen: RefCell::default(),
            on_pressed: RefCell::default(),
            on_picked: RefCell::default(),
            on_escape: RefCell::default(),
            marking: Cell::new(false),
            marked: RefCell::default(),
            on_marked: RefCell::default(),
        });
        this.connect();
        this
    }

    fn connect(self: &Rc<Self>) {
        // At once, rather than on search-changed, which comes a moment
        // later: Enter right after typing picks from what was typed.
        let weak = Rc::downgrade(self);
        self.entry.connect_changed(move |_| {
            let Some(this) = weak.upgrade() else { return };
            this.moved.set(false);
            let changed = this.on_changed.borrow().clone();
            if let Some(changed) = changed {
                changed();
            }
        });
        let weak = Rc::downgrade(self);
        self.entry.connect_activate(move |_| {
            if let Some(this) = weak.upgrade() {
                this.chosen(this.selected());
            }
        });
        let weak = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, row| {
            if let Some(this) = weak.upgrade() {
                this.chosen(usize::try_from(row.index()).ok());
            }
        });
        let weak = Rc::downgrade(self);
        self.list.connect_selected_rows_changed(move |_| {
            let picked = weak.upgrade().and_then(|this| this.on_picked.borrow().clone());
            if let Some(picked) = picked {
                picked();
            }
        });
        // Escape clears what's typed; with nothing typed it's the owner's,
        // else the window's.
        let weak = Rc::downgrade(self);
        self.entry.connect_stop_search(move |entry| {
            if !entry.text().is_empty() {
                return entry.set_text("");
            }
            let escape = weak.upgrade().and_then(|this| this.on_escape.borrow().clone());
            if let Some(escape) = escape {
                escape();
            }
        });

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(this) = weak.upgrade() else { return glib::Propagation::Proceed };
            let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
            let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
            match key {
                gdk::Key::Down | gdk::Key::KP_Down => this.step(1),
                gdk::Key::Up | gdk::Key::KP_Up => this.step(-1),
                gdk::Key::n if ctrl => this.step(1),
                gdk::Key::p if ctrl => this.step(-1),
                gdk::Key::Page_Down | gdk::Key::KP_Page_Down => this.step(10),
                gdk::Key::Page_Up | gdk::Key::KP_Page_Up => this.step(-10),
                gdk::Key::Menu => this.popup_menu(None),
                gdk::Key::F10 if shift => this.popup_menu(None),
                // As fzf marks several: the row picked, then on to the next.
                gdk::Key::Tab | gdk::Key::KP_Tab if this.marking.get() && !ctrl => {
                    this.toggle_mark(this.selected());
                    this.step(1);
                }
                gdk::Key::ISO_Left_Tab if this.marking.get() && !ctrl => {
                    this.toggle_mark(this.selected());
                    this.step(-1);
                }
                _ => {
                    // The owner's keys, such as Ctrl+E, come before the
                    // line editor's.
                    let pressed = this.on_pressed.borrow().clone();
                    let taken = pressed.is_some_and(|pressed| pressed(key, state));
                    if !taken && !editing::key(&this.entry, key, state) {
                        return glib::Propagation::Proceed;
                    }
                }
            }
            glib::Propagation::Stop
        });
        self.entry.add_controller(keys);

        // Ctrl+click marks a row, or unmarks it, while rows can be marked.
        let click = gtk::GestureClick::builder()
            .button(gdk::BUTTON_PRIMARY)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |gesture, _, _, y| {
            let Some(this) = weak.upgrade().filter(|this| this.marking.get()) else { return };
            if !gesture.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                return;
            }
            let Some(row) = this.list.row_at_y(y as i32).filter(|r| r.is_selectable()) else { return };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            this.list.select_row(Some(&row));
            this.moved.set(true);
            this.toggle_mark(usize::try_from(row.index()).ok());
        });
        self.list.add_controller(click);

        // Right-clicking a row opens its menu.
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let weak = Rc::downgrade(self);
        click.connect_pressed(move |gesture, _, x, y| {
            let Some(this) = weak.upgrade() else { return };
            let Some(row) = this.list.row_at_y(y as i32).filter(|r| r.is_selectable()) else { return };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            this.list.select_row(Some(&row));
            this.moved.set(true);
            this.popup_menu(Some((x, y)));
        });
        self.list.add_controller(click);
    }

    fn chosen(&self, index: Option<usize>) {
        let chosen = self.on_chosen.borrow().clone();
        if let Some(chosen) = chosen {
            chosen(index);
        }
    }

    /// Calls `f` when what's typed changes, to fill the list for it.
    pub fn on_changed(&self, f: impl Fn() + 'static) {
        *self.on_changed.borrow_mut() = Some(Rc::new(f));
    }

    /// Calls `f` with a row's place when it's chosen, with Enter or a
    /// click.
    pub fn on_chosen(&self, f: impl Fn(Option<usize>) + 'static) {
        *self.on_chosen.borrow_mut() = Some(Rc::new(f));
    }

    /// Calls `f` with each key pressed that doesn't move through the list;
    /// true from it means the key was its own.
    pub fn on_pressed(&self, f: impl Fn(gdk::Key, gdk::ModifierType) -> bool + 'static) {
        *self.on_pressed.borrow_mut() = Some(Rc::new(f));
    }

    /// Calls `f` whenever another row is picked.
    pub fn on_picked(&self, f: impl Fn() + 'static) {
        *self.on_picked.borrow_mut() = Some(Rc::new(f));
    }

    /// Calls `f` on Escape with nothing typed.
    pub fn on_escape(&self, f: impl Fn() + 'static) {
        *self.on_escape.borrow_mut() = Some(Rc::new(f));
    }

    /// Has a row's menu item for action `name` (see `menu_item`) call `f`
    /// with that row's place.
    pub fn row_action(&self, name: &str, f: impl Fn(Option<usize>) + 'static) {
        let action = gio::SimpleAction::new(name, Some(glib::VariantTy::INT32));
        action.connect_activate(move |_, target| {
            f(target.and_then(|t| t.get::<i32>()).and_then(|i| usize::try_from(i).ok()));
        });
        self.actions.add_action(&action);
    }

    /// Adds `pick.<name>`, for a button or a menu beside what's typed.
    pub fn action(&self, name: &str, f: impl Fn() + 'static) {
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(move |_, _| f());
        self.actions.add_action(&action);
    }

    /// Lets rows be marked, with Tab and Shift+Tab, Ctrl+click or a row's
    /// menu, to choose several at once, and calls `f` whenever what's
    /// marked changes.
    pub fn allow_marking(&self, f: impl Fn() + 'static) {
        self.marking.set(true);
        *self.on_marked.borrow_mut() = Some(Rc::new(f));
    }

    /// What's marked, in the order it was.
    pub fn marked(&self) -> Vec<T> {
        self.marked.borrow().clone()
    }

    /// Whether the row at `index` is marked.
    pub fn is_marked(&self, index: usize) -> bool {
        let Some(Row::Item(item)) = self.row(index) else { return false };
        self.marked.borrow().iter().any(|m| m.command() == item.command())
    }

    /// Marks the row at `index`, or unmarks it.
    pub fn toggle_mark(&self, index: Option<usize>) {
        let Some(index) = index else { return };
        let Some(Row::Item(item)) = self.row(index) else { return };
        {
            let mut marked = self.marked.borrow_mut();
            match marked.iter().position(|m| m.command() == item.command()) {
                Some(at) => drop(marked.remove(at)),
                None => marked.push(item),
            }
        }
        // Each row of it, as a connection can be listed twice, used lately
        // and saved.
        for index in 0..self.rows.borrow().len() {
            self.show_mark(index);
        }
        self.marks_changed();
    }

    /// Unmarks every row.
    pub fn clear_marks(&self) {
        let rows = self.rows.borrow().len();
        self.marked.borrow_mut().clear();
        for index in 0..rows {
            self.show_mark(index);
        }
        self.marks_changed();
    }

    fn marks_changed(&self) {
        let marked = self.on_marked.borrow().clone();
        if let Some(marked) = marked {
            marked();
        }
    }

    /// Shows whether the row at `index` is marked.
    fn show_mark(&self, index: usize) {
        let Some(row) = self.list.row_at_index(index as i32) else { return };
        let on = self.is_marked(index);
        if on {
            row.add_css_class(MARKED);
        } else {
            row.remove_css_class(MARKED);
        }
        let line = row.child();
        if let Some(mark) = line.and_then(|line| line.last_child()).filter(|w| w.has_css_class("picker-mark")) {
            mark.set_visible(on);
            crate::a11y::name_row(&row);
        }
    }

    /// What shows in place of the rows while there are none.
    pub fn set_empty_note(&self, note: &str) {
        self.list.set_placeholder(Some(
            &gtk::Label::builder()
                .label(note)
                .wrap(true)
                .justify(gtk::Justification::Center)
                .margin_top(24)
                .margin_bottom(24)
                .css_classes(["dim-label"])
                .build(),
        ));
    }

    /// What's typed, without the spaces round it.
    pub fn query(&self) -> String {
        self.entry.text().trim().to_string()
    }

    /// The command of the row picked by hand since what's typed changed,
    /// to keep it picked as the list is filled again.
    pub fn kept(&self) -> Option<String> {
        self.picked().filter(|_| self.moved.get()).and_then(|row| row.command().map(String::from))
    }

    /// Picks no row while nothing's typed, until one is picked by hand, so
    /// that Enter alone chooses nothing, rather than the first row, where
    /// choosing one does something that shouldn't happen by accident, such
    /// as connecting to another machine.
    pub fn pick_nothing_untyped(&self) {
        self.untyped_unpicked.set(true);
    }

    /// Fills the list with `rows`, picking the one that runs `pick`, else
    /// the first there is to pick, unless nothing's typed and the list
    /// picks nothing then (see `pick_nothing_untyped`).
    pub fn show(&self, rows: Vec<Row<T>>, pick: Option<&str>) {
        let searching = !self.query().is_empty();
        self.list.remove_all();
        for (i, row) in rows.iter().enumerate() {
            let widget = match row {
                Row::Heading(heading) => heading_row(heading),
                Row::Note(note) => note_row(note),
                Row::Item(_) | Row::Typed(_) => line_row(&(self.lines)(row, searching), (self.menus)(row, i).as_ref()),
            };
            if self.marking.get()
                && let Some(line) = widget.child().and_downcast::<gtk::Box>()
            {
                let mark = gtk::Image::builder()
                    .icon_name("object-select-symbolic")
                    .visible(false)
                    .tooltip_text(gettext("Marked, to open with the others marked"))
                    .css_classes(["picker-mark"])
                    .build();
                line.append(&mark);
            }
            self.list.append(&widget);
        }
        let first = || match searching || !self.untyped_unpicked.get() {
            true => rows.iter().position(|row| row.command().is_some()),
            false => None,
        };
        let at = pick.and_then(|pick| rows.iter().position(|row| row.command() == Some(pick))).or_else(first);
        let count = rows.len();
        let was = self.rows.replace(rows);
        self.close_menu_moved(&was);
        for index in (0..count).filter(|_| self.marking.get()) {
            self.show_mark(index);
        }
        self.list.select_row(at.and_then(|at| self.list.row_at_index(at as i32)).as_ref());
        // The first row, and its heading, from the top.
        if at.is_none_or(|at| at <= 1) {
            self.scroll.vadjustment().set_value(0.0);
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.list.selected_row().and_then(|r| usize::try_from(r.index()).ok())
    }

    pub fn row(&self, index: usize) -> Option<Row<T>> {
        self.rows.borrow().get(index).cloned()
    }

    /// The row picked.
    pub fn picked(&self) -> Option<Row<T>> {
        self.selected().and_then(|index| self.row(index))
    }

    /// Picks the row `delta` on, past headings and notes, and keeps it in
    /// sight.
    pub fn step(&self, delta: i32) {
        let rows = self.rows.borrow();
        let pickable: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].command().is_some()).collect();
        drop(rows);
        if pickable.is_empty() {
            return;
        }
        let at = self.selected().and_then(|s| pickable.iter().position(|&p| p == s));
        let next = match at {
            Some(at) => (at as i32 + delta).clamp(0, pickable.len() as i32 - 1) as usize,
            None if delta > 0 => 0,
            None => pickable.len() - 1,
        };
        let Some(row) = self.list.row_at_index(pickable[next] as i32) else { return };
        self.list.select_row(Some(&row));
        self.moved.set(true);
        // Its heading too, when it's the first under one.
        let shown = if next == 0 { self.list.row_at_index(0).unwrap_or(row.clone()) } else { row.clone() };
        if let (Some(top), Some(bottom)) = (shown.compute_bounds(&self.list), row.compute_bounds(&self.list)) {
            let adj = self.scroll.vadjustment();
            let (top, bottom) = (top.y() as f64, (bottom.y() + bottom.height()) as f64);
            if top < adj.value() {
                adj.set_value(top);
            } else if bottom > adj.value() + adj.page_size() {
                adj.set_value(bottom - adj.page_size());
            }
        }
    }

    /// Opens the menu of the row picked, at `at` in the list, else under
    /// the row.
    pub fn popup_menu(&self, at: Option<(f64, f64)>) {
        let Some(index) = self.selected() else { return };
        let Some(row) = self.row(index) else { return };
        let (x, y) = match at {
            Some(at) => at,
            None => {
                let Some(bounds) = self.list.row_at_index(index as i32).and_then(|r| r.compute_bounds(&self.list))
                else {
                    return;
                };
                (24.0, (bounds.y() + bounds.height()) as f64)
            }
        };
        let Some(point) = self.list.compute_point(&self.widget, &gtk::graphene::Point::new(x as f32, y as f32)) else {
            return;
        };
        let Some(model) = (self.menus)(&row, index) else { return };
        self.menu_of.set(index);
        self.menu.set_menu_model(Some(&model));
        self.menu.set_pointing_to(Some(&gdk::Rectangle::new(point.x() as i32, point.y() as i32, 1, 1)));
        self.menu.popup();
    }

    /// Closes the menu, when it's open, unless its row, which was among
    /// `was` until the list was filled again, is where it was: it would be
    /// beside another row, and look like that one's.
    fn close_menu_moved(&self, was: &[Row<T>]) {
        let at = self.menu_of.get();
        if self.menu.is_visible() && place_now(was, at, &self.rows.borrow()) != Some(at) {
            self.menu.popdown();
        }
    }

    /// Copies the command of the row at `index`.
    pub fn copy(&self, index: Option<usize>) {
        if let Some(command) = index.and_then(|i| self.row(i)).as_ref().and_then(Row::command) {
            self.list.clipboard().set_text(command);
        }
    }
}

/// Where the row at `at` among `was` is among `rows`: the one that runs the
/// same under the same heading.
fn place_now<T: Pick>(was: &[Row<T>], at: usize, rows: &[Row<T>]) -> Option<usize> {
    let row = |rows: &[Row<T>], at: usize| {
        let heading = rows[..at].iter().rev().find_map(|row| match row {
            Row::Heading(heading) => Some(heading.clone()),
            _ => None,
        });
        rows[at].command().map(|command| (command.to_string(), heading))
    };
    let wanted = was.get(at).and_then(|_| row(was, at))?;
    (0..rows.len()).find(|&i| row(rows, i).as_ref() == Some(&wanted))
}

/// A row's menu item that runs the list's action `name` on the row at
/// `index`, with the keys that do the same beside it.
pub fn menu_item(label: &str, name: &str, index: usize, accel: Option<&str>) -> gio::MenuItem {
    let item = gio::MenuItem::new(Some(label), None);
    item.set_action_and_target_value(Some(&format!("pick.{name}")), Some(&(index as i32).to_variant()));
    if let Some(accel) = accel {
        item.set_attribute_value("accel", Some(&accel.to_variant()));
    }
    item
}

/// What a row's menu calls running what the row is of (see `row_menu`).
pub struct Runs {
    pub here: String,
    pub new_tab: String,
    pub right: String,
    pub below: String,
}

/// The menu every row to pick has, with what `runs` calls running it:
/// running it here, in a new tab, to the right or below, then `kept`, the
/// items for keeping it by name, and copying its command. The list's owner
/// gives the actions `go`, `new-tab`, `split-right`, `split-down` and
/// `copy` (see `List::row_action`).
pub fn row_menu(runs: &Runs, index: usize, kept: &[gio::MenuItem]) -> gio::Menu {
    let open = gio::Menu::new();
    open.append_item(&menu_item(&runs.here, "go", index, Some("Return")));
    open.append_item(&menu_item(&runs.new_tab, "new-tab", index, None));
    open.append_item(&menu_item(&runs.right, "split-right", index, None));
    open.append_item(&menu_item(&runs.below, "split-down", index, None));
    let keep = gio::Menu::new();
    for item in kept {
        keep.append_item(item);
    }
    keep.append_item(&menu_item(&gettext("Copy Command"), "copy", index, None));
    let menu = gio::Menu::new();
    menu.append_section(None, &open);
    menu.append_section(None, &keep);
    menu
}

fn heading_row(heading: &str) -> gtk::ListBoxRow {
    let label = gtk::Label::builder().label(heading).xalign(0.0).css_classes(["heading", "dim-label"]).build();
    gtk::ListBoxRow::builder()
        .child(&label)
        .activatable(false)
        .selectable(false)
        .focusable(false)
        .accessible_role(gtk::AccessibleRole::Generic)
        .css_classes(["picker-heading"])
        .build()
}

fn note_row(note: &str) -> gtk::ListBoxRow {
    let label = gtk::Label::builder()
        .label(note)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .css_classes(["caption", "dim-label"])
        .build();
    gtk::ListBoxRow::builder()
        .child(&label)
        .activatable(false)
        .selectable(false)
        .focusable(false)
        .accessible_role(gtk::AccessibleRole::Generic)
        .css_classes(["picker-note"])
        .build()
}

/// The keys a picker takes, each as keycaps followed by what it does,
/// such as Return and "runs". They wrap onto more lines when narrow.
pub fn key_hints(hints: &[(&str, Text)]) -> gtk::FlowBox {
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(16)
        .row_spacing(4)
        .max_children_per_line(hints.len().max(1) as u32)
        .focusable(false)
        .css_classes(["key-hints", "caption"])
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    for (keys, does) in hints {
        let does = does.get();
        // For a screen reader, one label: of keycaps and what they do, it
        // reads only what they do.
        let hint = gtk::Box::builder().spacing(6).accessible_role(gtk::AccessibleRole::Presentation).build();
        hint.append(&shortcuts::Keycaps::new(keys));
        hint.append(&gtk::Label::builder().label(&does).css_classes(["dim-label"]).build());
        let hint = gtk::FlowBoxChild::builder().child(&hint).focusable(false);
        let hint = hint.accessible_role(gtk::AccessibleRole::Label).build();
        let keys = shortcuts::accel_label(keys).unwrap_or_default();
        crate::a11y::name(&hint, &format!("{keys} {does}"));
        flow.append(&hint);
    }
    flow
}

/// A row to pick: its icon, name and detail, the group it's in, and a
/// button for its menu when it has one.
fn line_row(line: &Line, menu: Option<&gio::Menu>) -> gtk::ListBoxRow {
    let image = gtk::Image::from_gicon(&line.icon);
    if line.large {
        image.set_pixel_size(24);
    }
    let name = gtk::Label::builder().label(&line.name).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    let texts =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).valign(gtk::Align::Center).build();
    texts.append(&name);
    if !line.detail.is_empty() {
        let detail = gtk::Label::builder()
            .label(&line.detail)
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        texts.append(&detail);
    }
    let row = gtk::Box::builder().spacing(12).css_classes(["picker-row"]).build();
    row.append(&image);
    row.append(&texts);
    if !line.status.is_empty() {
        let status = gtk::Label::builder()
            .label(&line.status)
            .max_width_chars(24)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        row.append(&status);
    }
    if !line.group.is_empty() {
        row.append(&gtk::Label::builder().label(&line.group).css_classes(["caption", "dim-label"]).build());
    }
    if let Some((icon, tooltip)) = &line.mark {
        let mark = gtk::Image::from_icon_name(icon);
        mark.set_tooltip_text(Some(tooltip));
        mark.add_css_class("dim-label");
        row.append(&mark);
    }
    if let Some(menu) = menu {
        let button = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .valign(gtk::Align::Center)
            .focusable(false)
            .tooltip_text(pgettext("an action", "More"))
            .css_classes(["flat", "picker-more"])
            .build();
        // Shown only as it opens: a list can have hundreds, and GTK 4.24
        // never lets go of the sections of a menu it has shown.
        let menu = menu.clone();
        button.set_create_popup_func(move |button| button.set_menu_model(Some(&menu)));
        row.append(&button);
    }
    // What's typed keeps the focus, and drives the list.
    let row = gtk::ListBoxRow::builder().child(&row).focusable(false).build();
    crate::a11y::name_row(&row);
    row
}

/// What a dialog asks for that keeps something by name.
pub struct Ask {
    pub heading: String,
    pub body: String,
    /// Each field's title and what it starts as: its name, then its
    /// command, which it can't be kept without, then any others.
    pub fields: Vec<(String, String)>,
    /// How many of the last fields fold away under More, which opens when
    /// any has something in it, and what More says they're for.
    pub folded: Option<(usize, String)>,
    /// Each switch's title and whether it starts on, under the fields.
    pub switches: Vec<(String, bool)>,
    /// Each choice's title, what it offers and which it starts on, under
    /// the switches.
    pub choices: Vec<(String, gtk::StringList, usize)>,
    /// What a grid of colors under those is for, and the color it starts
    /// on, `""` for none, when it has one.
    pub color: Option<(String, String)>,
    /// The button that removes it, when it's kept already, such as Delete.
    pub remove: Option<String>,
    /// The button that keeps it, such as Save.
    pub keep: String,
}

/// What such a dialog was closed with.
pub enum Answer {
    /// Keep it, with each field, each switch and each choice as it was
    /// left, and the color picked, `""` for none, when there was a grid
    /// of them.
    Keep(Vec<String>, Vec<bool>, Vec<usize>, Option<String>),
    Remove,
}

/// Asks, over `parent`, for the fields of something to keep by name, and
/// calls `answer` unless it's canceled.
pub fn ask(parent: &impl IsA<gtk::Widget>, ask: Ask, answer: impl Fn(Answer) + 'static) {
    let fields: Vec<adw::EntryRow> = ask
        .fields
        .iter()
        .map(|(title, text)| {
            adw::EntryRow::builder().title(title).text(text).activates_default(true).use_markup(false).build()
        })
        .collect();
    let group = adw::PreferencesGroup::builder().description(ask.body).build();
    let (folded, about) = ask.folded.unwrap_or_default();
    let open = fields.len().saturating_sub(folded);
    for field in &fields[..open] {
        group.add(field);
    }
    if open < fields.len() {
        let more =
            adw::ExpanderRow::builder().title(pgettext("an action", "More")).subtitle(about).use_markup(false).build();
        for field in &fields[open..] {
            more.add_row(field);
        }
        more.set_expanded(fields[open..].iter().any(|f| !f.text().is_empty()));
        group.add(&more);
    }
    let switches: Vec<adw::SwitchRow> = ask
        .switches
        .iter()
        .map(|(title, on)| adw::SwitchRow::builder().title(title).active(*on).use_markup(false).build())
        .collect();
    for switch in &switches {
        group.add(switch);
    }
    let choices: Vec<adw::ComboRow> = ask
        .choices
        .iter()
        .map(|(title, offered, chosen)| {
            adw::ComboRow::builder().title(title).model(offered).selected(*chosen as u32).use_markup(false).build()
        })
        .collect();
    for choice in &choices {
        group.add(choice);
    }
    // Laid out as a preferences page is, as tall as it needs up to a
    // height that leaves the window around it.
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(12)
        .margin_end(12)
        .build();
    content.append(&group);
    let window = parent.as_ref().root().and_downcast::<gtk::Window>();
    let colors = ask.color.zip(window).map(|((title, color), window)| {
        let grid = crate::dialogs::ColorGrid::new(
            &window,
            "color",
            &color,
            &[("", pgettext_noop("a color", "None"), None)],
            &title,
        );
        let group = adw::PreferencesGroup::builder().title(title).build();
        group.add(&grid.grid);
        content.append(&group);
        (grid.chosen, grid.css)
    });
    let remove = ask.remove.map(|remove| {
        let button = gtk::Button::builder()
            .label(remove)
            .halign(gtk::Align::Center)
            .css_classes(["destructive-action", "pill"])
            .build();
        content.append(&button);
        button
    });
    let clamp = adw::Clamp::builder().maximum_size(600).child(&content).build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(640)
        .child(&clamp)
        .build();
    let (dialog, keep, _) = crate::dialogs::form(&ask.heading, &ask.keep, &scrolled);
    dialog.set_content_width(640);
    dialog.set_content_height(-1);
    dialog.set_default_widget(Some(&keep));
    if let Some(command) = fields.get(1) {
        let can_keep = glib::clone!(
            #[weak]
            keep,
            move |command: &adw::EntryRow| keep.set_sensitive(!command.text().trim().is_empty())
        );
        can_keep(command);
        command.connect_changed(can_keep);
    }
    if let Some((_, css)) = &colors {
        let css = css.clone();
        dialog.connect_closed(move |dialog| {
            gtk::style_context_remove_provider_for_display(&WidgetExt::display(dialog), &css);
        });
    }
    let first = fields.first().cloned();
    let answer = Rc::new(answer);
    let answered = answer.clone();
    keep.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |_| {
            answered(Answer::Keep(
                fields.iter().map(|f| f.text().trim().to_string()).collect(),
                switches.iter().map(|s| s.is_active()).collect(),
                choices.iter().map(|c| c.selected() as usize).collect(),
                colors.as_ref().map(|(chosen, _)| chosen.borrow().clone()),
            ));
            dialog.close();
        }
    ));
    if let Some(remove) = remove {
        remove.connect_clicked(glib::clone!(
            #[weak]
            dialog,
            move |_| {
                dialog.close();
                answer(Answer::Remove);
            }
        ));
    }
    dialog.present(Some(parent));
    // Otherwise Cancel has the focus, and takes Enter.
    if let Some(first) = first {
        first.grab_focus();
    }
}

/// Asks, over `parent`, before removing something kept, and calls `yes`
/// when the button labeled `remove` is chosen.
pub fn confirm(parent: &impl IsA<gtk::Widget>, heading: Said, body: Said, remove: Said, yes: impl Fn() + 'static) {
    let about = heading.english.clone();
    let dialog = asking::alert(heading, body, &[("cancel", said!("Cancel")), ("remove", remove)]);
    dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    dialog.set_close_response("cancel");
    asking::choose(&dialog, parent, &about, "remove", Vec::new(), move |response| {
        if response == "remove" {
            yes();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Pick for &'static str {
        fn command(&self) -> &str {
            self
        }
    }

    #[test]
    fn a_menu_finds_its_row_where_it_is_now() {
        let heading = |text: &str| Row::Heading(text.to_string());
        let was =
            [heading("Slow"), Row::Note("Listing…".into()), heading("Quick"), Row::Item("ssh a"), Row::Item("ssh b")];
        let now = [
            heading("Slow"),
            Row::Item("ssh b"),
            Row::Item("ssh c"),
            heading("Quick"),
            Row::Item("ssh a"),
            Row::Item("ssh b"),
        ];
        assert_eq!(place_now(&was, 3, &now), Some(4));
        assert_eq!(place_now(&was, 4, &now), Some(5));
        assert_eq!(place_now(&was, 4, &now[..4]), None);
        assert_eq!(place_now(&was, 4, &was), Some(4));
    }

    #[test]
    fn a_menu_closes_once_its_row_moves() {
        crate::closed::alone("picker::tests::a_menu_closes_once_its_row_moves", || {
            if !crate::closed::started() {
                return;
            }
            let menu = |_: &Row<&'static str>, _: usize| {
                let menu = gio::Menu::new();
                menu.append(Some("Connect"), None);
                Some(menu)
            };
            let list = List::new("", |row, _| Line::new("", row.command().unwrap_or_default(), ""), menu);
            let window = gtk::Window::builder().child(&list.widget).build();
            window.present();
            let rows = |all: &[&'static str]| all.iter().map(|command| Row::Item(*command)).collect::<Vec<_>>();
            let open_over = |shown: &[&'static str]| {
                list.show(rows(shown), Some("ssh b"));
                list.popup_menu(Some((0.0, 0.0)));
                assert!(list.menu.is_visible());
            };
            open_over(&["ssh a", "ssh b"]);
            list.show(rows(&["ssh a", "ssh b", "ssh c"]), None);
            assert!(list.menu.is_visible(), "its row is where it was");
            list.show(rows(&["ssh a", "ssh c", "ssh b"]), None);
            assert!(!list.menu.is_visible(), "its row moved");
            open_over(&["ssh a", "ssh b"]);
            list.show(rows(&["ssh a"]), None);
            assert!(!list.menu.is_visible(), "its row is gone");
            window.destroy();
        });
    }
}
