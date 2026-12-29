//! The workspaces nobody uses now, folded away while the sidebar lists
//! tabs too (see `SidebarTabs`): those with no tab open go under one row,
//! "3 unused", after the others, which shows them and folds them away
//! again. A workspace leaves them as it gets a tab and goes back as its
//! last one closes, but never under the pointer: while that's pressed, has
//! just clicked or drags something in the sidebar, the rows stay.

use super::*;
use crate::i18n::{gettext, ngettext};

/// What keeps a workspace among those in use.
#[derive(Debug, Clone, Copy, Default)]
struct Uses {
    /// A window has a tab open in it.
    tabs: bool,
    /// This window shows it.
    shown: bool,
    /// Its row has something to say: the tally of its panes' states, or a
    /// line under its name (see `marks`).
    marked: bool,
    /// A peek is hidden there, its programs running.
    peek: bool,
}

impl Uses {
    fn any(self) -> bool {
        self.tabs || self.shown || self.marked || self.peek
    }
}

/// The workspaces as the sidebar lists them, each part in the sidebar's
/// order.
#[derive(Debug, Default, PartialEq)]
struct Listed {
    used: Vec<String>,
    /// Those under the fold's row.
    unused: Vec<String>,
}

impl Listed {
    /// `workspaces`, in the sidebar's order. One unused on its own takes no
    /// more room than the fold's row would, so it stays in its place.
    fn of(workspaces: Vec<(String, Uses)>) -> Listed {
        let name = |(name, _): (String, Uses)| name;
        if workspaces.iter().filter(|(_, uses)| !uses.any()).count() < 2 {
            return Listed { used: workspaces.into_iter().map(name).collect(), unused: Vec::new() };
        }
        let (used, unused): (Vec<_>, Vec<_>) = workspaces.into_iter().partition(|(_, uses)| uses.any());
        Listed { used: used.into_iter().map(name).collect(), unused: unused.into_iter().map(name).collect() }
    }

    /// Top to bottom with the fold open, as the digits that go to them
    /// count them whether it is or not.
    fn numbered(&self) -> impl Iterator<Item = &String> {
        self.used.iter().chain(&self.unused)
    }

    /// Where the row of `name` goes, or with `None` the fold's.
    fn place(&self, name: Option<&str>) -> usize {
        let Some(name) = name else { return self.used.len() };
        let at = |names: &[String]| names.iter().position(|n| n == name);
        at(&self.used).or_else(|| Some(self.used.len() + 1 + at(&self.unused)?)).unwrap_or(usize::MAX)
    }

    /// Whether `a` and `b` are on the same side of the fold's row.
    fn together(&self, a: &str, b: &str) -> bool {
        [&self.used, &self.unused].iter().any(|names| [a, b].iter().all(|name| names.iter().any(|n| n == name)))
    }
}

/// The class of the rows that hold a view's tabs, under its own.
pub(super) const TABS_ROW: &str = "sidebar-tabs-row";

pub(super) struct Unused {
    /// As the rows are now.
    listed: Rc<RefCell<Listed>>,
    row: gtk::ListBoxRow,
    icon: gtk::Image,
    label: gtk::Label,
    /// The profiles whose unused workspaces this window shows.
    open: RefCell<HashSet<String>>,
    /// Follow a press and a drag over the sidebar's rows, and a drop there,
    /// which the drag's own controller doesn't tell of.
    press: gtk::GestureClick,
    drag: gtk::DropControllerMotion,
    drops: gtk::EventControllerLegacy,
    /// Something is dragged over them.
    dragged_over: Cell<bool>,
    /// Listing them as they are now, once a press or a drag is over.
    settling: RefCell<Option<glib::SourceId>>,
}

impl Unused {
    /// The fold's row in `workspaces`, which it keeps in order, following
    /// the pointer over `lists`, what the sidebar scrolls.
    pub fn new(workspaces: &gtk::ListBox, lists: &gtk::Box) -> Unused {
        let icon = gtk::Image::new();
        let label = gtk::Label::builder().xalign(0.0).css_classes(["dim-label"]).build();
        let line = gtk::Box::builder().spacing(10).css_classes(["workspace-row"]).build();
        line.append(&icon);
        line.append(&label);
        let row = gtk::ListBoxRow::builder()
            .child(&line)
            .selectable(false)
            .visible(false)
            .accessible_role(gtk::AccessibleRole::Button)
            .build();
        workspaces.append(&row);
        let listed: Rc<RefCell<Listed>> = Rc::default();
        let (sorted, fold) = (listed.clone(), row.clone());
        workspaces.set_sort_func(move |a, b| {
            let place = |row: &gtk::ListBoxRow| {
                let name = row.widget_name();
                let at = sorted.borrow().place((*row != fold).then_some(name.as_str()));
                (at, row.has_css_class(TABS_ROW))
            };
            place(a).cmp(&place(b)).into()
        });
        let press = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        lists.add_controller(press.clone());
        let drag = gtk::DropControllerMotion::new();
        lists.add_controller(drag.clone());
        let drops = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        lists.add_controller(drops.clone());
        Unused {
            listed,
            row,
            icon,
            label,
            open: RefCell::default(),
            press,
            drag,
            drops,
            dragged_over: Cell::new(false),
            settling: RefCell::default(),
        }
    }

    /// Puts the fold's row back in `workspaces`, emptied for new rows.
    pub fn put_back(&self, workspaces: &gtk::ListBox) {
        workspaces.append(&self.row);
    }

    /// Whether the pointer is pressed, has just clicked, as a double-click
    /// may follow, or drags something over the sidebar's rows.
    fn busy(&self) -> bool {
        self.settling.borrow().is_some() || self.press.is_active() || self.dragged_over.get()
    }
}

impl App {
    pub(super) fn connect_unused(self: &Rc<Self>) {
        self.workspaces.connect_row_activated(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_, row| {
                if *row != this.unused.row {
                    return;
                }
                this.toggle_unused();
                // A click leaves the keyboard in the panes, as one on a
                // workspace does.
                if let Some(leaf) = this.tab_leaf().filter(|_| this.unused.settling.borrow().is_some()) {
                    glib::idle_add_local_once(move || panes::focus(&leaf));
                }
            }
        ));
        let weak = Rc::downgrade(self);
        self.unused.press.connect_end(move |_, _| {
            if let Some(this) = weak.upgrade() {
                this.settle_unused();
            }
        });
        let over = Rc::downgrade(self);
        self.unused.drag.connect_motion(move |_, _, _| {
            // The drag took the press over, whose gesture isn't told.
            if let Some(this) = over.upgrade()
                && !this.unused.dragged_over.replace(true)
            {
                this.unused.press.reset();
            }
        });
        let weak = Rc::downgrade(self);
        let gone = move || {
            if let Some(this) = weak.upgrade() {
                this.unused.dragged_over.set(false);
                this.settle_unused();
            }
        };
        let left = gone.clone();
        self.unused.drag.connect_leave(move |_| left());
        self.unused.drops.connect_event(move |_, event| {
            if event.event_type() == gdk::EventType::DropStart {
                gone();
            }
            glib::Propagation::Proceed
        });
    }

    /// Lists the unused workspaces as they are now once a second click
    /// can't follow the one just over.
    fn settle_unused(self: &Rc<Self>) {
        let within = gtk::Settings::default().map_or(400, |s| s.gtk_double_click_time()).max(0) as u64;
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(within), move || {
            if let Some(this) = weak.upgrade() {
                this.unused.settling.take();
                this.show_folds();
            }
        });
        if let Some(old) = self.unused.settling.replace(Some(id)) {
            old.remove();
        }
    }

    /// Lists the workspaces in use and those that aren't, as they are now,
    /// and numbers them. While the pointer is busy there they stay as they
    /// were, unless their rows are new, with `anew`.
    pub(super) fn list_unused(&self, anew: bool) {
        if anew || !self.unused.busy() {
            let listed = self.listed_now();
            if anew || *self.unused.listed.borrow() != listed {
                self.unused.listed.replace(listed);
                self.workspaces.invalidate_sort();
                let numbered = self.numbered_workspaces();
                for row in self.workspace_rows.borrow().iter() {
                    let at = numbered.iter().position(|name| *name == row.name).filter(|at| *at < 9);
                    let digit = at.map(|at| (at + 1).to_string()).unwrap_or_default();
                    row.number.set_label(&digit);
                    row.compact_number.set_label(&digit);
                }
                self.show_numbers(self.numbers_shown.get());
            }
        }
        self.show_unused();
    }

    fn listed_now(&self) -> Listed {
        let rows: Vec<(String, bool)> =
            self.workspace_rows.borrow().iter().map(|row| (row.name.clone(), row.marked.get())).collect();
        let folds = self.tabs_in_sidebar();
        let current = self.current_view();
        let uses = |name: &str, marked: bool| Uses {
            tabs: self.workspace_in_use(name),
            shown: current.as_deref() == Some(name),
            marked,
            peek: self.hides_peek_in(name),
        };
        match folds {
            true => Listed::of(rows.into_iter().map(|(name, marked)| (name.clone(), uses(&name, marked))).collect()),
            false => Listed { used: rows.into_iter().map(|(name, _)| name).collect(), unused: Vec::new() },
        }
    }

    /// Shows the fold's row while workspaces are under it, and those unless
    /// they're folded away.
    fn show_unused(&self) {
        let count = self.unused.listed.borrow().unused.len();
        let open = self.unused.open.borrow().contains(&self.profile_id());
        let mut rows: Vec<(gtk::ListBoxRow, bool)> =
            self.workspace_rows.borrow().iter().map(|row| (row.row.clone(), !self.folds_away(&row.name))).collect();
        rows.push((self.unused.row.clone(), count > 0));
        // Hidden with the keyboard focus, a row would leave it to another,
        // which that would select, and so open its workspace.
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let focused =
            focus.is_some_and(|f| rows.iter().any(|(row, shown)| !shown && (f == *row || f.is_ancestor(row))));
        if focused {
            gtk::prelude::GtkWindowExt::set_focus(&self.window, gtk::Widget::NONE);
        }
        for (row, shown) in rows {
            row.set_visible(shown);
        }
        if let Some(leaf) = self.tab_leaf().filter(|_| focused) {
            panes::focus(&leaf);
        }
        let unused = &self.unused;
        unused.icon.set_icon_name(Some(if open { "pan-down-symbolic" } else { "pan-end-symbolic" }));
        // Translators: How many workspaces have no tabs open, over the list of
        // them.
        unused.label.set_label(&ngettext!("{n} unused", "{n} unused", count));
        unused.row.set_tooltip_text(Some(&if open {
            // Translators: Them are the workspaces with no tabs open, in the
            // list.
            gettext("Fold them away")
        } else {
            // Translators: In the list, where they're folded away.
            gettext("Show the workspaces with no tabs open")
        }));
        crate::a11y::name(&unused.row, &ngettext!("{n} unused workspace", "{n} unused workspaces", count));
        unused.row.update_state(&[gtk::accessible::State::Expanded(Some(open))]);
    }

    /// Shows the unused workspaces in this window's sidebar, or folds them
    /// away again. Returns whether there were any to.
    pub(super) fn toggle_unused(&self) -> bool {
        if self.unused.listed.borrow().unused.is_empty() {
            return false;
        }
        let profile = self.profile_id();
        {
            let mut open = self.unused.open.borrow_mut();
            if !open.remove(&profile) {
                open.insert(profile);
            }
        }
        self.show_folds();
        true
    }

    /// Whether workspace `name` is folded away among those unused.
    pub(super) fn folds_away(&self, name: &str) -> bool {
        self.listed_unused(name) && !self.unused.open.borrow().contains(&self.profile_id())
    }

    /// Whether workspace `name` is among those unused, folded away or not,
    /// and isn't the one shown.
    pub(super) fn listed_unused(&self, name: &str) -> bool {
        self.unused.listed.borrow().unused.iter().any(|n| n == name) && self.current.borrow().as_deref() != Some(name)
    }

    /// The profile's workspaces as the sidebar lists them top to bottom,
    /// those folded away last, which the digits that go to them follow.
    pub(super) fn numbered_workspaces(&self) -> Vec<String> {
        self.unused.listed.borrow().numbered().cloned().collect()
    }

    /// Whether the rows of workspaces `a` and `b` can be put beside each
    /// other: not with one in use and the other unused.
    pub(super) fn listed_together(&self, a: &str, b: &str) -> bool {
        self.unused.listed.borrow().together(a, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO: Uses = Uses { tabs: false, shown: false, marked: false, peek: false };
    const TABS: Uses = Uses { tabs: true, ..NO };

    fn listed(workspaces: &[(&str, Uses)]) -> (Vec<String>, Vec<String>) {
        let listed = Listed::of(workspaces.iter().map(|(name, uses)| (name.to_string(), *uses)).collect());
        (listed.used, listed.unused)
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn workspaces_with_no_tabs_fold_in_their_order() {
        let shown = listed(&[("api", NO), ("web", TABS), ("infra", NO), ("notes", TABS), ("site", NO)]);
        assert_eq!(shown, (names(&["web", "notes"]), names(&["api", "infra", "site"])));
        assert_eq!(listed(&[("api", NO), ("web", NO)]), (names(&[]), names(&["api", "web"])));
        assert_eq!(listed(&[]), (names(&[]), names(&[])));
    }

    #[test]
    fn one_unused_alone_stays_in_its_place() {
        assert_eq!(
            listed(&[("api", TABS), ("web", NO), ("infra", TABS)]),
            (names(&["api", "web", "infra"]), names(&[]))
        );
        assert_eq!(listed(&[("api", NO)]), (names(&["api"]), names(&[])));
    }

    #[test]
    fn those_shown_or_with_something_to_say_never_fold() {
        for uses in [Uses { shown: true, ..NO }, Uses { marked: true, ..NO }, Uses { peek: true, ..NO }] {
            let shown = listed(&[("api", NO), ("web", uses), ("infra", NO)]);
            assert_eq!(shown, (names(&["web"]), names(&["api", "infra"])), "{uses:?}");
        }
    }

    #[test]
    fn rows_go_by_whats_in_use_with_the_fold_between() {
        let listed = Listed { used: names(&["web", "notes"]), unused: names(&["api", "infra"]) };
        let places = [Some("web"), Some("notes"), None, Some("api"), Some("infra")].map(|name| listed.place(name));
        assert_eq!(places, [0, 1, 2, 3, 4]);
        assert_eq!(listed.place(Some("gone")), usize::MAX);
        assert!(listed.numbered().eq(&names(&["web", "notes", "api", "infra"])));
        assert!(listed.together("web", "notes") && listed.together("infra", "api"));
        assert!(!listed.together("web", "api") && !listed.together("web", "gone"));
    }
}
