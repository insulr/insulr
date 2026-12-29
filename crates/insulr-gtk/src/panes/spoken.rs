//! What a screen reader calls a pane, as the focus comes to it: its number
//! in its tab and what its header says it is, and what its header and its
//! border show of it only as marks, chips and colors.

use super::*;
use crate::a11y;
use crate::cue::Cue;
use crate::i18n::{gettext, pgettext};

/// On a pane: its number in its tab, as its header last showed it.
const NUMBER: Key<usize> = Key::new("insulr-pane-numbered");
/// On a pane: the modes it was last said to be in.
const MODES: Key<Vec<Mode>> = Key::new("insulr-pane-modes");

/// What a pane can be in that changes what its keys do or what shows
/// beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    ReadOnly,
    Synced,
    TakesKeys,
    KeepsKeys,
    Maximized,
}

impl Mode {
    const ALL: [Mode; 5] = [Mode::ReadOnly, Mode::Synced, Mode::TakesKeys, Mode::KeepsKeys, Mode::Maximized];

    fn is_on(self, leaf: &gtk::Widget) -> bool {
        match self {
            Mode::ReadOnly => leaf.has_css_class(READ_ONLY),
            Mode::Synced => root_of(leaf).is_some_and(|root| syncs(&root)) && takes_part(leaf),
            Mode::TakesKeys => takes_keys(leaf) || program_keys(leaf) == ProgramKeys::Has,
            Mode::KeepsKeys => keeps_keys(leaf),
            Mode::Maximized => leaf.has_css_class(MAXIMIZED),
        }
    }

    fn words(self, on: bool) -> String {
        match (self, on) {
            // Translators: A screen reader says it, as in "Pane 2: zsh. Read-only".
            (Mode::ReadOnly, true) => pgettext("said after a pane's name", "Read-only"),
            (Mode::ReadOnly, false) => pgettext("said after a pane's name", "No longer read-only"),
            (Mode::Synced, true) => pgettext("said after a pane's name", "Synchronizes input"),
            (Mode::Synced, false) => pgettext("said after a pane's name", "No longer synchronizes input"),
            (Mode::TakesKeys, true) => pgettext("said after a pane's name", "Gets Insulr's shortcuts"),
            (Mode::TakesKeys, false) => pgettext("said after a pane's name", "Insulr has its shortcuts back"),
            (Mode::KeepsKeys, true) => pgettext("said after a pane's name", "Insulr keeps all its shortcuts"),
            (Mode::KeepsKeys, false) => pgettext("said after a pane's name", "Insulr leaves it some shortcuts again"),
            (Mode::Maximized, true) => pgettext("said after a pane's name", "Maximized"),
            (Mode::Maximized, false) => pgettext("said after a pane's name", "No longer maximized"),
        }
    }
}

/// Has the pane `leaf` be called afresh whenever a class of its own says
/// its state changed.
pub(super) fn follow(leaf: &gtk::Box) {
    leaf.connect_css_classes_notify(|leaf| name(leaf.upcast_ref()));
}

/// Says that `leaf` has number `n` in its tab, and what its header's close
/// button closes now.
pub(super) fn set_number(leaf: &gtk::Widget, n: usize) {
    NUMBER.set(leaf, n);
    name(leaf);
    if let Some(close) = header_part::<gtk::Button>(leaf, "pane-close") {
        match closed_with(leaf).len() {
            1 => a11y::name(&close, &gettext("Close pane")),
            n => a11y::name(&close, &close_stack(n)),
        }
    }
}

/// What the chip in the header of the terminal `leaf` shows by being dim
/// while its tab synchronizes input: that it's left out, and why if it can't
/// take part.
fn left_out(leaf: &gtk::Widget) -> Option<String> {
    root_of(leaf).filter(syncs)?;
    let sharing = sharing(leaf)?;
    let by_choice = || leaf.has_css_class(UNSYNCED).then(|| gettext("Left out of synchronized input"));
    cannot_sync(Some(sharing)).or_else(by_choice)
}

/// Calls the pane `leaf` what its header does, with what its agent or
/// program is doing and the modes it's in, and says which of those changed
/// while someone is at it.
pub fn name(leaf: &gtk::Widget) {
    let modes: Vec<Mode> = Mode::ALL.into_iter().filter(|mode| mode.is_on(leaf)).collect();
    let was = MODES.get(leaf).unwrap_or_default();
    if modes != was {
        MODES.set(leaf, modes.clone());
        if crate::agents::attended(leaf) {
            let changed = Mode::ALL.into_iter().filter(|mode| modes.contains(mode) != was.contains(mode));
            let said: Vec<String> = changed.map(|mode| mode.words(modes.contains(&mode))).collect();
            a11y::say(leaf, &said.join("\n"));
        }
    }
    let shown = |class: &str| header_part::<gtk::Label>(leaf, class).map(|label| label.label()).unwrap_or_default();
    let state = crate::agents::shown_of(leaf).map(|state| crate::agents::describe(&state));
    let progress = match crate::cue::of_pane(leaf, false) {
        Some(cue @ Cue::Progress(..)) if state.is_none() => Some(cue.words()),
        _ => None,
    };
    let said: Vec<String> = std::iter::once(called(NUMBER.get(leaf), &shown("pane-title"), &shown("pane-subtitle")))
        .chain(state)
        .chain(progress)
        .chain(modes.iter().map(|mode| mode.words(true)))
        .chain(left_out(leaf).map(|why| why.trim_end_matches(['.', '。']).to_string()))
        .collect();
    a11y::name(leaf, &i18n::notes(&said));
}

fn called(number: Option<usize>, title: &str, directory: &str) -> String {
    match (number, directory.is_empty()) {
        // Translators: What a screen reader calls a pane: its number in its
        // tab, its title, and the directory it's in.
        (Some(n), true) => gettext!("Pane {n}: {title}", n, title),
        (Some(n), false) => gettext!("Pane {n}: {title} in {directory}", n, title, directory),
        (None, true) => title.to_string(),
        (None, false) => gettext!("{title} in {directory}", title, directory),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_is_called_what_its_header_says() {
        assert_eq!(called(Some(2), "~/src", ""), "Pane 2: ~/src");
        assert_eq!(called(Some(1), "claude", "~/src"), "Pane 1: claude in ~/src");
        assert_eq!(called(None, "Viewer", ""), "Viewer");
    }
}
