//! Notes said once per install, the first time Insulr does by itself
//! something a profile's preferences have it do: a program a terminal
//! started opens a pane, Insulr's `xdg-open` hands it a page, or a program
//! a terminal started uses the clipboard without a window. Each is a toast
//! in the window concerned, which stays until it's dismissed, with a
//! button to the profile's Preferences tab with that setting. Those said
//! are kept by name in `WindowSettings::notes_shown`, so emptying it with
//! `insulr preferences --app reset notes_shown` has them said again.

use super::opening::pane_from;
use super::*;
use crate::i18n::gettext;

/// Something Insulr did by itself, which a note says once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Note {
    /// A program a terminal started opened a pane (see `ambient`).
    ProgramsInPanes,
    /// Insulr's `xdg-open` handed a page to the workspace's browser (see
    /// `opener`).
    XdgOpen,
    /// A program a terminal started used the clipboard without a window.
    Clipboard,
}

impl Note {
    /// Its name in `notes_shown`: the setting it's about.
    pub fn name(self) -> &'static str {
        match self {
            Note::ProgramsInPanes => "programs_in_panes",
            Note::XdgOpen => "xdg_open_in_workspace",
            Note::Clipboard => "programs_clipboard",
        }
    }

    /// The profile's Preferences tab that has the setting.
    fn page(self) -> &'static str {
        match self {
            Note::XdgOpen => "browsers",
            Note::ProgramsInPanes | Note::Clipboard => "apps",
        }
    }

    /// Whether the setting is on in `settings`. A note about one that's
    /// off isn't said: it was a command asking, or a terminal from before.
    fn on(self, settings: &crate::settings::Settings) -> bool {
        match self {
            Note::ProgramsInPanes => settings.programs_in_panes,
            Note::XdgOpen => settings.xdg_open_in_workspace,
            Note::Clipboard => settings.programs_clipboard,
        }
    }
}

/// Says `text` as `note`, unless it has been said already: in the window
/// that `leaf` is in, else the window used last, about the profile of
/// `leaf`'s view, else of the profile that window shows.
pub fn tell(note: Note, leaf: Option<&gtk::Widget>, text: &str) {
    let shared = Shared::get();
    if shared.settings.borrow().notes_shown.iter().any(|n| n == note.name()) {
        return;
    }
    let Some(app) = leaf.and_then(|leaf| shared.app_of(leaf)).or_else(|| shared.last()) else { return };
    let profile = match leaf.and_then(panes::view_of) {
        Some(view) => app.view_profile_of(&view),
        None => app.current_profile(),
    };
    if !note.on(&profile.settings.borrow()) {
        return;
    }
    let saved = {
        let mut settings = shared.settings.borrow_mut();
        settings.notes_shown.push(note.name().into());
        settings.try_save()
    };
    if let Err(e) = saved {
        eprintln!("insulr: couldn't keep that a note was said: {}", e.english);
    }
    let toast = note_toast(text);
    let (weak, id) = (Rc::downgrade(&app), profile.id.clone());
    toast.connect_button_clicked(move |_| {
        if let Some(app) = weak.upgrade() {
            dialogs::preferences_of(&app, Some(&id), Some(note.page()));
        }
    });
    app.toasts.add_toast(toast);
}

/// The toast that says `text` as a note, until it's dismissed, with a
/// Preferences button for what opens the setting to be connected to.
pub fn note_toast(text: &str) -> adw::Toast {
    crate::dialogs::plain_toast(text).button_label(gettext("Preferences")).timeout(0).build()
}

/// Says `text` as `note` about the pane `from` names, as `tell` does.
pub fn tell_from(note: Note, from: &From, text: &str) {
    let leaf = pane_from(from).map(|(_, leaf)| leaf);
    tell(note, leaf.as_ref(), text);
}

/// What a note calls the program `command` runs: its first word, without
/// the directory. `None` for an empty command.
fn program(command: &str) -> Option<&str> {
    let first = command.split_whitespace().next()?.trim_matches(['\'', '"']);
    first.rsplit('/').next().filter(|name| !name.is_empty())
}

/// The note for a program, run as `command`, that opened a pane, `beside`
/// its terminal or elsewhere.
pub fn opened_pane(command: &str, beside: bool) -> String {
    match (program(command), beside) {
        (Some(name), true) => gettext!("{name} opened in a pane beside its terminal.", name),
        (Some(name), false) => gettext!("{name} opened in a pane.", name),
        (None, true) => gettext("A program from a terminal opened in a pane beside its terminal."),
        (None, false) => gettext("A program from a terminal opened in a pane."),
    }
}

/// The note for a program, run as `command`, that used the clipboard
/// without a window.
pub fn used_clipboard(command: &str) -> String {
    match program(command) {
        Some(name) => gettext!("{name} used the clipboard without a window.", name),
        None => gettext("A program from a terminal used the clipboard without a window."),
    }
}

/// The note for a page that Insulr's `xdg-open` was given by the program
/// called `caller`, as `/proc/<pid>/comm` has it. A shell names no program
/// of its own: one typed `xdg-open` there.
pub fn browsed(caller: &str) -> String {
    let caller = caller.trim();
    match caller.is_empty() || insulr_core::terminals::SHELLS.contains(&caller) {
        // Translators: xdg-open is a command.
        true => gettext("The page opened in the workspace's browser, through xdg-open."),
        // Translators: xdg-open is a command.
        false => gettext!("{program}'s page opened in the workspace's browser, through xdg-open.", program = caller),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_name_the_program() {
        assert_eq!(
            opened_pane("/usr/bin/xeyes -geometry 200x200", true),
            "xeyes opened in a pane beside its terminal."
        );
        assert_eq!(opened_pane("gitg", false), "gitg opened in a pane.");
        assert_eq!(opened_pane("", true), "A program from a terminal opened in a pane beside its terminal.");
        assert_eq!(used_clipboard("wl-copy"), "wl-copy used the clipboard without a window.");
        assert_eq!(browsed("gh\n"), "gh's page opened in the workspace's browser, through xdg-open.");
        assert_eq!(browsed("bash"), browsed(""));
    }

    #[test]
    fn each_note_is_its_setting() {
        let mut settings = crate::settings::Settings::default();
        for note in [Note::ProgramsInPanes, Note::XdgOpen, Note::Clipboard] {
            assert!(note.on(&settings), "{} is on by default", note.name());
        }
        settings.xdg_open_in_workspace = false;
        assert!(!Note::XdgOpen.on(&settings));
        // the names are the settings' own keys in gui.toml
        let keys = toml::to_string(&settings).unwrap();
        for note in [Note::ProgramsInPanes, Note::XdgOpen, Note::Clipboard] {
            assert!(keys.contains(&format!("\n{} = ", note.name())), "{}", note.name());
        }
    }
}
