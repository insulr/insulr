//! The cheatsheet: how to move between panes, the panes of a stack, tabs,
//! workspaces and profiles, with the keys each has now. It shows over the
//! panes while the keys that open it are held. Pressed only a moment, they
//! leave it open until Escape, a click or the keys again.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::gdk;

use crate::i18n::{Text, gettext_noop, pgettext_noop};
use crate::{a11y, shortcuts};

/// The shortcut that opens it.
pub const ID: &str = "cheatsheet";

/// A part of it: a heading, and shortcuts by id with shorter titles.
type Part = (Text, &'static [(&'static str, Text)]);

/// What it lists, in two columns of parts. Shortcuts without keys are left
/// out.
const COLUMNS: [&[Part]; 2] = [
    &[
        (
            gettext_noop("Panes"),
            &[
                ("focus-left", pgettext_noop("pane", "Left")),
                ("focus-right", pgettext_noop("pane", "Right")),
                ("focus-up", pgettext_noop("pane", "Above")),
                ("focus-down", pgettext_noop("pane", "Below")),
                ("previous-pane", pgettext_noop("pane", "Previous")),
                ("next-pane", pgettext_noop("pane", "Next")),
                ("go-to-pane", pgettext_noop("pane", "By its number")),
                ("recent-pane", pgettext_noop("pane", "The one used last")),
            ],
        ),
        (
            gettext_noop("Stacks"),
            &[
                ("previous-stacked-pane", pgettext_noop("stacked pane", "Previous")),
                ("next-stacked-pane", pgettext_noop("stacked pane", "Next")),
            ],
        ),
        (
            pgettext_noop("where keys work", "Anywhere"),
            &[
                ("go-to", pgettext_noop("pane", "By name")),
                ("focus-back", pgettext_noop("pane", "Back where the focus was")),
                ("next-new-output", pgettext_noop("pane", "Next that needs attention")),
                ("attention-queue", pgettext_noop("pane", "All that need attention")),
                ("expo", pgettext_noop("pane", "All at once")),
            ],
        ),
    ],
    &[
        (
            gettext_noop("Tabs"),
            &[
                ("previous-tab", pgettext_noop("tab", "Previous")),
                ("next-tab", pgettext_noop("tab", "Next")),
                ("go-to-tab", pgettext_noop("tab", "By its number")),
                ("recent-tab", pgettext_noop("tab", "The one used last")),
            ],
        ),
        (
            gettext_noop("Workspaces"),
            &[
                ("previous-workspace", pgettext_noop("workspace", "Previous")),
                ("next-workspace", pgettext_noop("workspace", "Next")),
                ("go-to-workspace", pgettext_noop("workspace", "By its number")),
                ("go-to-host", Text::Same("Host")),
                ("recent-workspace", pgettext_noop("workspace", "The one used last")),
            ],
        ),
        (
            gettext_noop("Profiles"),
            &[
                ("previous-profile", pgettext_noop("profile", "Previous")),
                ("next-profile", pgettext_noop("profile", "Next")),
                ("recent-profile", pgettext_noop("profile", "The one used last")),
            ],
        ),
    ],
];

/// Let go of sooner than this, the keys leave it open.
const MOMENT: Duration = Duration::from_millis(300);

/// The keys that opened it, while they're held.
struct Held {
    key: gdk::Key,
    mods: gdk::ModifierType,
    since: Instant,
}

pub struct Cheatsheet {
    revealer: gtk::Revealer,
    held: RefCell<Option<Held>>,
}

impl Cheatsheet {
    pub fn new() -> Cheatsheet {
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .transition_duration(120)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .can_target(false)
            .build();
        Cheatsheet { revealer, held: RefCell::default() }
    }

    /// For an overlay over the panes.
    pub fn widget(&self) -> &gtk::Revealer {
        &self.revealer
    }

    pub fn is_shown(&self) -> bool {
        self.revealer.reveals_child()
    }

    /// Shows it while the keys of the shortcut's accelerator at `index`
    /// are held, or hides it when a moment's press left it open.
    pub fn toggle(&self, index: usize) -> bool {
        if self.is_shown() {
            // Held down, the keys repeat.
            if self.held.borrow().is_none() {
                self.hide();
            }
            return true;
        }
        let accel = shortcuts::find(ID).and_then(|s| shortcuts::accels(s).into_iter().nth(index));
        let (key, mods) =
            accel.and_then(gtk::accelerator_parse).unwrap_or((gdk::Key::VoidSymbol, gdk::ModifierType::empty()));
        let card = card();
        self.revealer.set_child(Some(&card));
        self.revealer.set_reveal_child(true);
        a11y::read_card(&card);
        *self.held.borrow_mut() = Some(Held { key, mods, since: Instant::now() });
        true
    }

    /// Letting go of the keys that opened it hides it, unless they were
    /// only pressed a moment. `state` is from before the release.
    pub fn released(&self, key: gdk::Key, state: gdk::ModifierType) {
        let moment = {
            let held = self.held.borrow();
            let Some(held) = held.as_ref() else { return };
            if !shortcuts::lets_go(key, state, held.key, held.mods) {
                return;
            }
            held.since.elapsed() < MOMENT
        };
        self.held.borrow_mut().take();
        if !moment {
            self.hide();
        }
    }

    pub fn hide(&self) {
        self.held.borrow_mut().take();
        self.revealer.set_reveal_child(false);
    }

    /// Shows `card` where it shows, until it's hidden: what the keys after
    /// the prefix do, say (see `window::prefix`).
    pub fn show_card(&self, card: &gtk::Widget) {
        self.held.borrow_mut().take();
        self.revealer.set_child(Some(card));
        self.revealer.set_reveal_child(true);
        a11y::read_card(card);
    }
}

/// The card, with the keys as they are now.
fn card() -> gtk::Widget {
    let card = gtk::Box::builder().spacing(36).css_classes(["cheatsheet"]).build();
    for parts in COLUMNS {
        let grid = gtk::Grid::builder().row_spacing(6).column_spacing(24).valign(gtk::Align::Start).build();
        let mut row = 0;
        for (heading, entries) in parts {
            let entries: Vec<(Text, String)> =
                entries.iter().filter_map(|(id, title)| Some((*title, keys(id)?))).collect();
            if entries.is_empty() {
                continue;
            }
            let heading = gtk::Label::builder()
                .label(heading.get())
                .xalign(0.0)
                .margin_top(if row == 0 { 0 } else { 12 })
                .css_classes(["heading"])
                .build();
            grid.attach(&heading, 0, row, 2, 1);
            row += 1;
            for (title, accel) in entries {
                grid.attach(&gtk::Label::builder().label(title.get()).xalign(0.0).build(), 0, row, 1, 1);
                let keys = shortcuts::Keycaps::new(&accel);
                keys.set_halign(gtk::Align::End);
                grid.attach(&keys, 1, row, 1, 1);
                row += 1;
            }
        }
        if row > 0 {
            card.append(&grid);
        }
    }
    card.upcast()
}

/// Shortcut `id`'s keys for a shortcut label, a set of digits as a range.
fn keys(id: &str) -> Option<String> {
    let shortcut = shortcuts::find(id)?;
    let shown = shortcuts::shown(shortcut)?;
    Some(if shortcut.digits { format!("{shown}...9") } else { shown })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_shortcuts_there_are() {
        assert!(shortcuts::find(ID).is_some());
        for (_, entries) in COLUMNS.iter().flat_map(|parts| parts.iter()) {
            for (id, _) in *entries {
                assert!(shortcuts::find(id).is_some(), "{id}");
            }
        }
    }

    #[test]
    fn digits_are_a_range() {
        assert_eq!(keys("go-to-pane").as_deref(), Some("<Alt>1...9"));
    }
}
