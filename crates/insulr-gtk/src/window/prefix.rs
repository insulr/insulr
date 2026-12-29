//! A prefix, as tmux has: its keys, then one more key that does what one of
//! the window's shortcuts does, such as v to split the pane to the right.
//! It has no keys until they're chosen in Preferences, on the Prefix page,
//! which also changes the keys that follow it (see
//! `shortcuts::after_prefix`). After a moment it shows a card of them.

use std::cell::Cell;
use std::time::Duration;

use super::*;
use crate::i18n::gettext;

/// How long the prefix waits for its key before showing what they are.
const CARD_AFTER: Duration = Duration::from_millis(800);
/// A card with more keys than this lists them in two columns.
const ONE_COLUMN: usize = 12;

/// While the prefix waits for its key: which time it was pressed, and
/// whether the card of keys shows.
pub(super) struct Armed {
    serial: u64,
    card: bool,
}

thread_local! {
    static SERIAL: Cell<u64> = const { Cell::new(0) };
    /// The prefix's keys, pressed while it waited, go on to the pane: the
    /// window's shortcuts, which see them after `prefix_key`, leave them.
    static PASSING: Cell<bool> = const { Cell::new(false) };
}

impl App {
    /// Has the next key do what a shortcut does, unless it's the prefix
    /// pressed again, which goes on to the pane.
    pub(super) fn start_prefix(self: &Rc<Self>) -> bool {
        if PASSING.with(|p| p.replace(false)) {
            return false;
        }
        let serial = SERIAL.with(|s| s.replace(s.get() + 1));
        self.end_prefix();
        *self.prefix.borrow_mut() = Some(Armed { serial, card: false });
        let this = Rc::downgrade(self);
        glib::timeout_add_local_once(CARD_AFTER, move || {
            let Some(this) = this.upgrade() else { return };
            let mut prefix = this.prefix.borrow_mut();
            let Some(armed) = prefix.as_mut().filter(|armed| armed.serial == serial) else { return };
            // Over the panes, as the cheatsheet is: a pane may be too narrow.
            this.cheatsheet.show_card(&card());
            armed.card = true;
        });
        true
    }

    /// Stops waiting for the prefix's key, taking its card away.
    pub(super) fn end_prefix(&self) {
        let Some(armed) = self.prefix.borrow_mut().take() else { return };
        if armed.card {
            self.cheatsheet.hide();
        }
    }

    /// A key pressed while the prefix waits: whether it's taken, which the
    /// prefix's own keys aren't, as tmux sends them on to the pane. Other
    /// keys do what their shortcut does, or nothing, and Escape only stops
    /// it.
    pub(super) fn prefix_key(self: &Rc<Self>, event: Option<&gdk::KeyEvent>, key: gdk::Key) -> bool {
        // Shift, for H, say, waits for the key it's held for.
        if event.is_some_and(shortcuts::is_modifier) {
            return true;
        }
        self.end_prefix();
        let state = event.map_or(gdk::ModifierType::empty(), |e| e.modifier_state());
        if shortcuts::pressed(PREFIX, key, state) {
            // Only while this key is handled.
            PASSING.with(|p| p.set(true));
            glib::idle_add_local_once(|| PASSING.with(|p| p.set(false)));
            return false;
        }
        if key == gdk::Key::Escape {
            return true;
        }
        if let Some((shortcut, index)) = shortcuts::after_prefix_runs(key, state) {
            match shortcut.run {
                Run::Window(f) => {
                    f(self, index);
                }
                Run::Action(name) => {
                    self.activate(name);
                }
                Run::Pane(_) => {}
            }
        }
        true
    }
}

/// The card of what the keys after the prefix do, as they are now, in
/// two columns once there are more than a few.
pub(super) fn card() -> gtk::Widget {
    let mut keys: Vec<(Vec<String>, String)> = Vec::new();
    for shortcut in SHORTCUTS.iter().filter(|s| shortcuts::takes_prefix(s)) {
        let shown = shortcuts::after_prefix_shown(shortcut);
        if !shown.is_empty() {
            keys.push((shown, shortcut.short()));
        }
    }
    let card =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).css_classes(["cheatsheet"]).build();
    card.append(&gtk::Label::builder().label(gettext("After the prefix")).xalign(0.0).css_classes(["heading"]).build());
    let columns = gtk::Box::builder().spacing(36).build();
    let per = if keys.len() > ONE_COLUMN { keys.len().div_ceil(2) } else { keys.len().max(1) };
    for part in keys.chunks(per) {
        let grid = gtk::Grid::builder().row_spacing(6).column_spacing(16).valign(gtk::Align::Start).build();
        for (row, (key, label)) in part.iter().enumerate() {
            let caps = shortcuts::after_prefix_caps(key);
            caps.set_halign(gtk::Align::End);
            grid.attach(&caps, 0, row as i32, 1, 1);
            grid.attach(&gtk::Label::builder().label(label).xalign(0.0).build(), 1, row as i32, 1, 1);
        }
        columns.append(&grid);
    }
    card.append(&columns);
    let notes =
        // Translators: The prefix and Escape are keys. Prefix is a page of
        // Preferences.
        gettext("The prefix again goes to the pane. Escape cancels, and Preferences › Prefix changes these keys.");
    card.append(&gtk::Label::builder().label(notes).xalign(0.0).css_classes(["caption", "dim-label"]).build());
    card.upcast()
}
