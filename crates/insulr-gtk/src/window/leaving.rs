//! The keyboard's way out of a pane. A terminal has every key that isn't a
//! shortcut, Tab too, so one of Insulr's own takes the focus on to the
//! sidebars and the header bar, where Tab and the arrows go on, and Escape
//! goes back.

use super::*;

impl App {
    /// Moves the keyboard focus to the next part of the window: from a pane
    /// to the tour while it shows, then the sidebar, the tabs and the
    /// header bar, of those that show, and from the last back to the pane.
    /// In a tab's own window, it goes on from the pane as Tab would.
    pub(super) fn leave_pane(self: &Rc<Self>) -> bool {
        if let Some((window, _)) = self.active_popout() {
            return window.child_focus(gtk::DirectionType::TabForward);
        }
        let mut parts: Vec<gtk::Widget> = vec![
            self.tour.widget().clone().upcast(),
            self.sidebar.clone().upcast(),
            self.compact.view.clone().upcast(),
        ];
        let shown = self.current_view().unwrap_or_default();
        if let Some(view) = self.views.borrow().get(&shown) {
            parts.extend([view.sidebar.clone().upcast(), view.bar.clone().upcast()]);
        }
        parts.push(self.header.clone().upcast());
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
        let at = parts.iter().position(|part| focus.as_ref().is_some_and(|focus| focus.is_ancestor(part)));
        let next = at.map_or(0, |at| at + 1);
        if !parts[next..].iter().any(|part| part.is_mapped() && enter(part)) {
            self.focus_pane(None);
        }
        true
    }

    /// Has Escape in `part`, one of those `leave_pane` goes to, go back to
    /// the pane. A sidebar over the panes hides then too (see
    /// `connect_peek`).
    pub(super) fn leave_with_escape(self: &Rc<Self>, part: &impl IsA<gtk::Widget>) {
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |keys, key, _, _| {
            let (Some(this), Some(part)) = (weak.upgrade().filter(|_| key == gdk::Key::Escape), keys.widget()) else {
                return glib::Propagation::Proceed;
            };
            let views = this.views.borrow();
            let mut peeks = views.values().map(|view| &view.peek).chain([&this.peek]);
            if peeks.any(|peek| part.is_ancestor(&peek.revealer)) {
                return glib::Propagation::Proceed;
            }
            drop(peeks);
            drop(views);
            this.focus_pane(None);
            glib::Propagation::Stop
        });
        part.add_controller(keys);
    }

    /// Gives the focus back to what a key opened the last menu on, if it's
    /// still there.
    pub(super) fn back_to_opener(&self) -> bool {
        let opener = self.menu_opener.borrow().upgrade();
        opener.is_some_and(|opener| opener.is_mapped() && opener.grab_focus())
    }

    /// The row that has the focus, in a list the arrows go through, each
    /// row showing its view or tab as they pick it: showing that then
    /// leaves the focus there. A click doesn't give a row it.
    pub(super) fn focused_row(&self) -> Option<gtk::ListBoxRow> {
        gtk::prelude::GtkWindowExt::focus(&self.window).and_downcast::<gtk::ListBoxRow>().filter(|row| row.is_mapped())
    }

    /// What has the focus in one of the window's sidebars or the tab bar, if
    /// something there does.
    pub(super) fn focus_in_sidebar(&self) -> Option<gtk::Widget> {
        let focus = gtk::prelude::GtkWindowExt::focus(&self.window)?;
        let views = self.views.borrow();
        let tabs = views.values().flat_map(|view| [view.sidebar.upcast_ref::<gtk::Widget>(), view.bar.upcast_ref()]);
        let mut parts = tabs.chain([self.sidebar.upcast_ref(), self.compact.view.upcast_ref()]);
        parts.any(|part| focus.is_ancestor(part)).then_some(focus)
    }

    /// Goes to the pane when `focused`, which had the focus in a sidebar,
    /// lost it or stopped showing as that was hidden or changed.
    pub(super) fn leave_hidden(&self, focused: Option<gtk::Widget>) {
        let now = gtk::prelude::GtkWindowExt::focus(&self.window);
        if focused.is_some_and(|focused| !focused.is_mapped() || now.as_ref() != Some(&focused)) {
            self.focus_pane(None);
        }
    }

    /// Goes to the pane now that `tabs` shows another tab, when the focus is
    /// on the row of one it doesn't: a shortcut or a command shows a tab
    /// without its row, and Enter would go back to the old one. Or when it's
    /// on a button of the pane's header, the first thing in the tab, where
    /// the tab view puts it in a tab that was left from its row.
    pub(super) fn settle_focus(self: &Rc<Self>, tabs: &adw::TabView) {
        let (this, tabs) = (self.clone(), tabs.clone());
        // Once the arrows have put the focus on the row they pick.
        glib::idle_add_local_once(move || {
            let on = this.focused_row().and_then(|row| tablist::row_page(&row.child()?));
            let other = on.is_some_and(|on| !on.is_selected() && (0..tabs.n_pages()).any(|i| tabs.nth_page(i) == on));
            let focus = gtk::prelude::GtkWindowExt::focus(&this.window).filter(|focus| focus.is_ancestor(&tabs));
            if other || focus.is_some_and(|focus| panes::in_header(&focus)) {
                this.focus_pane(None);
            }
        });
    }

    /// Does what Enter on the row of tab `page` does, which shows it and
    /// goes to its pane, or a double click, which renames it.
    pub(super) fn activate_tab(self: &Rc<Self>, page: &adw::TabPage) {
        if !self.by_key.get() {
            return self.rename_popover(page, None, false);
        }
        self.show_page(page);
        let this = self.clone();
        glib::idle_add_local_once(move || this.focus_pane(None));
    }

    /// Has the sidebar `part`, whose `lists` of views look like one, used
    /// with the keyboard: Up and Down pick the view before or after, past
    /// the tabs listed under it, which Tab goes to. Enter goes to the pane
    /// of the one picked, as a click does.
    pub(super) fn take_sidebar_keys(self: &Rc<Self>, part: &impl IsA<gtk::Widget>, lists: [&gtk::ListBox; 2]) {
        self.leave_with_escape(part);
        for list in lists {
            let weak = Rc::downgrade(self);
            list.connect_row_activated(move |_, row| {
                if let Some(this) = weak.upgrade().filter(|_| row.is_selected()) {
                    glib::idle_add_local_once(move || this.focus_pane(None));
                }
            });
        }
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        let lists = lists.map(|list| list.downgrade());
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(this) = weak.upgrade() else { return glib::Propagation::Proceed };
            let held = state & gtk::accelerator_get_default_mod_mask();
            match key {
                // GTK picks a row of a list that has none picked as Tab
                // comes to it, which would show that view on the way past.
                gdk::Key::Tab | gdk::Key::ISO_Left_Tab => {
                    this.tabbing.set(true);
                    glib::idle_add_local_once(move || this.tabbing.set(false));
                    glib::Propagation::Proceed
                }
                gdk::Key::Up | gdk::Key::Down if held.is_empty() => {
                    let rows: Vec<gtk::ListBoxRow> = lists
                        .iter()
                        .filter_map(|list| list.upgrade())
                        .flat_map(|list| std::iter::successors(list.first_child(), |row| row.next_sibling()))
                        .filter_map(|row| row.downcast().ok())
                        .filter(|row: &gtk::ListBoxRow| row.is_mapped() && row.is_focusable())
                        .collect();
                    let at = this.focused_row().and_then(|row| rows.iter().position(|r| *r == row));
                    let Some(at) = at else { return glib::Propagation::Proceed };
                    let to = if key == gdk::Key::Up { at.checked_sub(1) } else { Some(at + 1) };
                    if let Some(row) = to.and_then(|to| rows.get(to)) {
                        row.grab_focus();
                        if let Some(list) = row.parent().and_downcast::<gtk::ListBox>() {
                            list.select_row(Some(row));
                        }
                    }
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            }
        });
        part.add_controller(keys);
    }
}

pub(super) fn in_popover(widget: &gtk::Widget) -> bool {
    widget.is::<gtk::Popover>() || widget.ancestor(gtk::Popover::static_type()).is_some()
}

/// The popover `widget` is in, or the one that one is a submenu of.
pub(super) fn outer_popover(widget: &gtk::Widget) -> Option<gtk::Widget> {
    std::iter::successors(Some(widget.clone()), |widget| widget.parent()).filter(|w| w.is::<gtk::Popover>()).last()
}

/// Whether the focus on `focus`, or on nothing, is where a popover closing
/// left it rather than somewhere to type.
pub(super) fn stray(focus: Option<&gtk::Widget>) -> bool {
    focus.is_none_or(|focus| {
        !in_popover(focus)
            && focus.ancestor(adw::Dialog::static_type()).is_none()
            && !focus.is::<gtk::Editable>()
            && (focus.is::<gtk::Button>() || panes::leaf_of(focus).is_none())
    })
}

/// Has a right click on `widget` open its menu with `open`, which is given
/// where and says whether there's one, and the Menu key and Shift+F10 too
/// while it has the focus, or something in it.
pub(super) fn menu_on(widget: &impl IsA<gtk::Widget>, open: impl Fn(f64, f64) -> bool + 'static) {
    let open = Rc::new(open);
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
    let opened = open.clone();
    click.connect_pressed(move |click, _, x, y| {
        if opened(x, y) {
            click.set_state(gtk::EventSequenceState::Claimed);
        }
    });
    widget.add_controller(click);
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(move |keys, key, _, state| {
        let asked = key == gdk::Key::Menu || (key == gdk::Key::F10 && state.contains(gdk::ModifierType::SHIFT_MASK));
        let Some(widget) = keys.widget().filter(|_| asked) else { return glib::Propagation::Proceed };
        match open(f64::from(widget.width()) / 2.0, f64::from(widget.height()) / 2.0) {
            true => glib::Propagation::Stop,
            false => glib::Propagation::Proceed,
        }
    });
    widget.add_controller(keys);
}

/// Gives the focus to what's picked in the first list of `part` that has
/// something picked, else to the button that goes on, as the tour has, else
/// to the first thing in it that takes it.
fn enter(part: &gtk::Widget) -> bool {
    fn picked(widget: &gtk::Widget) -> Option<gtk::ListBoxRow> {
        if !widget.is_mapped() {
            return None;
        }
        // Not in a list's rows, which can list the tabs of a view that
        // isn't shown.
        if let Some(list) = widget.downcast_ref::<gtk::ListBox>() {
            return list.selected_row();
        }
        std::iter::successors(widget.first_child(), |child| child.next_sibling()).find_map(|child| picked(&child))
    }
    fn suggested(widget: &gtk::Widget) -> Option<gtk::Widget> {
        if widget.has_css_class("suggested-action") {
            return Some(widget.clone());
        }
        std::iter::successors(widget.first_child(), |child| child.next_sibling()).find_map(|child| suggested(&child))
    }
    picked(part).is_some_and(|row| row.grab_focus())
        || suggested(part).is_some_and(|button| button.is_mapped() && button.grab_focus())
        || part.child_focus(gtk::DirectionType::TabForward)
}
