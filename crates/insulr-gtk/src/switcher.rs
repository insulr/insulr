//! The switchers, which go back to the pane, tab, workspace or profile
//! used last, as Alt+Tab goes back to the last window. Held, their keys
//! list the others in the order they were used, and pressed again go
//! further back; a number goes straight to the one with it, and letting go
//! goes to the one picked. Also when each pane and tab was last used,
//! which orders them.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, glib};

use crate::data::Key;
use crate::i18n::{self, gettext};
use crate::window::App;
use crate::{a11y, palette, shortcuts};

/// When a pane or tab was last used, on it.
const SEEN: Key<u64> = Key::new("insulr-last-used");

/// A moment after every one before it.
pub fn now() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Marks `object`, a pane or a tab, as used now.
pub fn mark(object: &impl IsA<glib::Object>) {
    SEEN.set(object, now());
}

/// When `object` was last used, or 0 for never.
pub fn seen(object: &impl IsA<glib::Object>) -> u64 {
    SEEN.get(object).unwrap_or(0)
}

/// Somewhere to go back to.
pub struct Entry {
    /// The number key that picks it, as its pane header, tab or sidebar
    /// row numbers it.
    pub number: Option<usize>,
    pub title: String,
    pub detail: String,
    pub go: palette::Run,
}

/// How long the keys are held before the list shows, so a tap that only
/// goes back doesn't flash it.
const SHOW_AFTER: Duration = Duration::from_millis(150);
/// How long one stays picked before a screen reader says it.
const STAYS: Duration = Duration::from_millis(100);
/// How many it lists and goes back through.
const LISTED: usize = 12;

struct Open {
    /// The shortcut that opened it, whose keys go further back.
    id: &'static str,
    entries: Vec<Entry>,
    rows: Vec<gtk::Widget>,
    /// The one picked.
    at: usize,
    /// The keys that opened it, while they're held.
    key: gdk::Key,
    mods: gdk::ModifierType,
}

impl Open {
    /// What a screen reader says of the one picked.
    fn said(&self) -> Option<String> {
        let entry = self.entries.get(self.at)?;
        let number = entry.number.map(|n| n.to_string());
        let said = number.iter().chain([&entry.title, &entry.detail]).filter(|said| !said.is_empty());
        Some(i18n::list(&said.collect::<Vec<_>>()))
    }
}

pub struct Switcher {
    revealer: gtk::Revealer,
    open: Rc<RefCell<Option<Open>>>,
    /// Showing the list, once the keys have been held a moment, and then
    /// saying the one picked, once it has stayed so.
    wait: Rc<RefCell<Option<glib::SourceId>>>,
}

impl Switcher {
    pub fn new() -> Switcher {
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .transition_duration(120)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .can_target(false)
            .build();
        Switcher { revealer, open: Rc::default(), wait: Rc::default() }
    }

    /// For an overlay over the panes.
    pub fn widget(&self) -> &gtk::Revealer {
        &self.revealer
    }

    pub fn is_open(&self) -> bool {
        self.open.borrow().is_some()
    }

    /// Opens it on `entries`, the one in use first, for shortcut `id`'s
    /// accelerator at `index`, with the one before picked. With fewer than
    /// two there's nowhere to go.
    pub fn open(&self, id: &'static str, index: usize, heading: &str, entries: Vec<Entry>) {
        self.close();
        if entries.len() < 2 {
            return;
        }
        let accel = shortcuts::find(id).and_then(|s| shortcuts::accels(s).into_iter().nth(index));
        let (key, mods) =
            accel.and_then(gtk::accelerator_parse).unwrap_or((gdk::Key::VoidSymbol, gdk::ModifierType::empty()));
        let (card, rows) = card(heading, &entries, key);
        self.revealer.set_child(Some(&card));
        *self.open.borrow_mut() = Some(Open { id, entries, rows, at: 0, key, mods });
        self.step(1);
        let (revealer, wait) = (self.revealer.downgrade(), self.wait.clone());
        let (open, heading) = (Rc::downgrade(&self.open), heading.to_string());
        let shown = glib::timeout_add_local_once(SHOW_AFTER, move || {
            wait.borrow_mut().take();
            if let (Some(revealer), Some(open)) = (revealer.upgrade(), open.upgrade()) {
                revealer.set_reveal_child(true);
                let picked = open.borrow().as_ref().and_then(Open::said).unwrap_or_default();
                a11y::say(&revealer, &format!("{heading}\n{picked}\n{}", notes(key).join("\n")));
            }
        });
        *self.wait.borrow_mut() = Some(shown);
    }

    /// A key pressed while it's open: its keys again, or an arrow, move
    /// through the list; a number goes to the one with it, Enter to the
    /// one picked, and Escape stays.
    pub fn key(&self, app: &Rc<App>, event: Option<&gdk::Event>, key: gdk::Key) {
        use gdk::Key as K;
        let again = self.open.borrow().as_ref().is_some_and(|o| {
            let accels = shortcuts::find(o.id).map(shortcuts::accels).unwrap_or_default();
            accels
                .iter()
                .filter_map(|a| gtk::ShortcutTrigger::parse_string(a))
                .any(|trigger| event.is_some_and(|e| trigger.trigger(e, false) != gdk::KeyMatch::None))
        });
        match key {
            K::Escape => self.close(),
            K::Return | K::KP_Enter => self.go(app),
            _ if again => self.step(1),
            K::Down | K::Right | K::KP_Down | K::KP_Right => self.step(1),
            K::Up | K::Left | K::KP_Up | K::KP_Left => self.step(-1),
            _ => {
                let number = event.and_then(|e| e.downcast_ref::<gdk::KeyEvent>()).and_then(shortcuts::digit_of);
                let at = number.and_then(|n| {
                    self.open.borrow().as_ref()?.entries.iter().position(|entry| entry.number == Some(n))
                });
                if let Some(at) = at {
                    if let Some(o) = self.open.borrow_mut().as_mut() {
                        o.at = at;
                    }
                    self.go(app);
                }
            }
        }
    }

    /// Letting go of the keys that opened it goes to the one picked.
    /// `state` is from before the release.
    pub fn released(&self, app: &Rc<App>, key: gdk::Key, state: gdk::ModifierType) {
        let done = self.open.borrow().as_ref().is_some_and(|o| shortcuts::lets_go(key, state, o.key, o.mods));
        if done {
            self.go(app);
        }
    }

    /// Closes it, staying where it was.
    pub fn close(&self) {
        self.take();
    }

    fn step(&self, delta: isize) {
        let mut open = self.open.borrow_mut();
        let Some(o) = open.as_mut() else { return };
        let listed = o.entries.len().min(LISTED) as isize;
        let at = (o.at as isize + delta).rem_euclid(listed.max(1)) as usize;
        if let Some(row) = o.rows.get(o.at) {
            row.remove_css_class("selected");
        }
        if let Some(row) = o.rows.get(at) {
            row.add_css_class("selected");
        }
        o.at = at;
        // Before it shows, what's picked by then is said as it does. The
        // keys repeat while they're held, going past the others unsaid.
        if let Some(said) = o.said().filter(|_| self.revealer.reveals_child()) {
            let (revealer, wait) = (self.revealer.downgrade(), self.wait.clone());
            let stays = glib::timeout_add_local_once(STAYS, move || {
                wait.borrow_mut().take();
                if let Some(revealer) = revealer.upgrade() {
                    a11y::say(&revealer, &said);
                }
            });
            if let Some(before) = self.wait.borrow_mut().replace(stays) {
                before.remove();
            }
        }
    }

    /// Goes to the one picked.
    fn go(&self, app: &Rc<App>) {
        let Some(o) = self.take() else { return };
        if let Some(entry) = o.entries.get(o.at) {
            (entry.go)(app);
        }
    }

    fn take(&self) -> Option<Open> {
        if let Some(shown) = self.wait.borrow_mut().take() {
            shown.remove();
        }
        self.revealer.set_reveal_child(false);
        self.open.borrow_mut().take()
    }
}

/// The list, and its rows to mark the one picked.
pub fn card(heading: &str, entries: &[Entry], key: gdk::Key) -> (gtk::Widget, Vec<gtk::Widget>) {
    let card = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).css_classes(["switcher"]).build();
    card.append(&gtk::Label::builder().label(heading).xalign(0.0).margin_bottom(8).css_classes(["heading"]).build());
    let mut rows = Vec::new();
    for entry in entries.iter().take(LISTED) {
        let row = gtk::Box::builder().spacing(12).css_classes(["switcher-row"]).build();
        let number = gtk::Label::builder()
            .label(entry.number.map(|n| n.to_string()).unwrap_or_default())
            .css_classes(["keycap"])
            .opacity(if entry.number.is_some() { 1.0 } else { 0.0 })
            .build();
        let title = gtk::Label::builder()
            .label(&entry.title)
            .xalign(0.0)
            .hexpand(true)
            .max_width_chars(40)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build();
        row.append(&number);
        row.append(&title);
        row.append(&gtk::Label::builder().label(&entry.detail).css_classes(["caption", "dim-label"]).build());
        card.append(&row);
        rows.push(row.upcast());
    }
    for (i, note) in notes(key).iter().enumerate() {
        card.append(
            &gtk::Label::builder()
                .label(note)
                .xalign(0.0)
                .margin_top(if i == 0 { 10 } else { 0 })
                .css_classes(["caption", "dim-label"])
                .build(),
        );
    }
    (card.upcast(), rows)
}

/// What the keys do while the list shows, `key` opening it.
fn notes(key: gdk::Key) -> Vec<String> {
    let again = crate::shortcuts::keys_label(key, gdk::ModifierType::empty());
    let mut notes = Vec::new();
    if !again.is_empty() {
        // Translators: {keys} is the key pressed, such as Tab.
        notes.push(gettext!("{keys} again goes further back", keys = again));
    }
    notes.push(gettext("A number goes straight there"));
    // Translators: Esc is a key.
    notes.push(gettext("Let go to go there, Esc to stay"));
    notes
}
