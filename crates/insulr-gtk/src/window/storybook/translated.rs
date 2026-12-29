//! Finds what a story shows that isn't marked for translation, with
//! `--check --translated`, which `scripts/check-translated.sh` runs in a
//! made-up language. That has an accent on every letter of a translation
//! (see `scripts/made-up-language.py`), so a word in plain letters is of a
//! text that no one could translate, or of the story's data: a tab's name,
//! say, or what an agent said. The data is what the story's text args are
//! set to, and what goes through `data`.
//!
//! It reads labels, tooltips, and the names and descriptions a screen reader
//! is given, unless accessibility is off. What a widget draws by itself, such
//! as a map's names, it doesn't see, and keycaps it leaves to GTK, which
//! names the keys.
//!
//! In a real language a word in plain letters can be a translation, so there
//! it only names the translations that are cut off, as it does in the
//! made-up one.

use std::cell::RefCell;
use std::collections::HashSet;

use gtk::AccessibleProperty;
use gtk::glib::translate::{IntoGlib, from_glib_full};
use gtk::prelude::*;

use super::{Args, Component, Kind};
use crate::i18n;

thread_local! {
    /// What `data` was given.
    static DATA: RefCell<HashSet<String>> = RefCell::default();
}

/// What's the same in every language: names, and the units and keys of
/// texts that GLib and GTK give, which they have no made-up language for.
const SAME: &[&str] = &[
    "Insulr",
    "Host",
    "TCP",
    "UDP",
    "localhost",
    "bytes",
    "kB",
    "MB",
    "GB",
    "TB",
    "Alt+",
    "Ctrl+",
    "Shift+",
    "Super+",
    "Space",
];

/// What GTK's and libadwaita's own widgets say, whole: a tab's button that
/// closes it, a toast's, and the parts of an entry.
const OF_GTK: &[&str] = &["Close Tab", "Dismiss", "Apply", "Search", "Clear Entry", "Show Password", "Caps Lock is on"];

/// `text`, which a story made up for what isn't Insulr's own to say, and
/// so is the same in every language: a pane's title, a path, what a
/// program printed.
pub(super) fn data(text: &str) -> &str {
    DATA.with_borrow_mut(|data| data.insert(text.to_string()));
    text
}

/// Forgets what the story before was given, as another is built.
pub(super) fn forget() {
    DATA.take();
}

/// What a screen reader is told of keycaps, and of a terminal by VTE.
const TOLD: &[&str] = &[
    "Terminal",
    "Page Up",
    "Page Down",
    "Return",
    "Delete",
    "Escape",
    "Tab",
    "Up",
    "Down",
    "Left",
    "Right",
    "Alt",
    "Ctrl",
    "Shift",
    "Super",
];

/// Whether Insulr shows in any language but English.
pub(super) fn is_translated() -> bool {
    !i18n::header().is_empty()
}

/// Whether Insulr shows in the made-up language.
pub(super) fn is_made_up() -> bool {
    i18n::header().lines().any(|line| line == "Language: en_XA")
}

/// The data of a story of `component` built with `args`, and what's the same
/// in every language.
pub(super) fn known(component: &Component, args: &Args) -> Vec<String> {
    let set = component.args.iter().filter(|arg| matches!(arg.kind, Kind::Text)).map(|arg| args.get(arg.key));
    let mut data = DATA.with_borrow(HashSet::clone);
    data.extend(set.map(str::to_string));
    data.extend(SAME.iter().map(|same| same.to_string()));
    let mut data: Vec<String> = data.into_iter().filter(|text| !text.is_empty()).collect();
    // One can have another in it.
    data.sort_by_key(|text| std::cmp::Reverse(text.len()));
    data
}

/// What's wrong with each text `root` shows that has a plain word in it,
/// unless that's `known`.
pub(super) fn untranslated(root: &gtk::Widget, known: &[String]) -> Vec<String> {
    let known_told: Vec<String> = known.iter().cloned().chain(TOLD.iter().map(|text| text.to_string())).collect();
    let mut found = Vec::new();
    each_widget(root, &mut |widget, label| {
        let label = label.filter(|label| !label.has_css_class("keycap")).map(|label| label.text());
        let plain = label.into_iter().chain(widget.tooltip_text()).filter(|text| is_plain(text, known));
        found.extend(plain.map(|text| format!("{text:?} isn't translated")));
        let plain = told(widget).into_iter().filter(|text| is_plain(text, &known_told));
        found.extend(plain.map(|text| format!("a screen reader is told {text}, which isn't translated")));
    });
    found
}

/// The name and the description a screen reader is given of `widget`, in
/// quotes, where it's given them.
fn told(widget: &gtk::Widget) -> Vec<String> {
    let of = |property: AccessibleProperty| {
        // SAFETY: `widget` is one, and both properties are texts, as what
        // follows is. GTK gives a text of its own when the property is
        // another than that, or null.
        unsafe {
            let widget: *mut gtk::ffi::GtkWidget = widget.as_ptr();
            from_glib_full(gtk::ffi::gtk_test_accessible_check_property(
                widget.cast(),
                property.into_glib(),
                c"".as_ptr(),
            ))
        }
    };
    [AccessibleProperty::Label, AccessibleProperty::Description]
        .into_iter()
        .filter(|property| gtk::test_accessible_has_property(widget, *property))
        .filter_map(of)
        .collect()
}

/// The translations in sight in `root` that show only in part, those with
/// more in them than what's `known`. Some are meant to be cut off when
/// they're long, so it's for whoever runs the check to say.
pub(super) fn cut_off(root: &gtk::Widget, known: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    each_widget(root, &mut |widget, label| {
        let cut = label.filter(|label| widget.is_mapped() && label.layout().is_ellipsized());
        let cut = cut.filter(|label| has_words(&label.text(), known));
        found.extend(cut.map(|label| label.text().to_string()));
    });
    found
}

/// Has `look` look at `widget` and at all those in it, each with itself as
/// a label when it's one.
fn each_widget(widget: &gtk::Widget, look: &mut impl FnMut(&gtk::Widget, Option<&gtk::Label>)) {
    look(widget, widget.downcast_ref());
    let mut child = widget.first_child();
    while let Some(widget) = child {
        each_widget(&widget, look);
        child = widget.next_sibling();
    }
}

/// Whether `text` has two letters in a row without an accent once `data`
/// is taken out of it. One by itself can be a key's.
fn is_plain(text: &str, data: &[String]) -> bool {
    let plain = |text: &str| text.as_bytes().windows(2).any(|two| two.iter().all(u8::is_ascii_alphabetic));
    plain(text) && !OF_GTK.contains(&text) && plain(&without(text, data))
}

/// Whether `text` has a word in any language once `data` is taken out of it.
/// Some have words of one letter, but none of them in ASCII.
fn has_words(text: &str, data: &[String]) -> bool {
    let left = without(text, data);
    let is_word = |word: &str| !word.is_ascii() || word.len() > 1;
    left.split(|c: char| !c.is_alphabetic()).any(is_word)
}

fn without(text: &str, data: &[String]) -> String {
    data.iter().fold(text.to_string(), |text, data| text.replace(data.as_str(), ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_word_is_of_the_data_or_of_no_translation() {
        let data = ["claude, docs", "claude", "Ctrl+", "Alt+"].map(str::to_string);
        assert!(!is_plain("⟦Ĉļöšé claude ~~~⟧", &data));
        assert!(!is_plain("3: claude, docs", &data));
        assert!(!is_plain("⟦Şþļîţ (Ctrl+Alt+R) ~~~⟧", &data));
        assert!(is_plain("⟦Ĉļöšé claude ~~~⟧ now", &data));
        assert!(is_plain("⟦Ĉļöšé 3 panes ~~~⟧", &data));
        assert!(is_plain("Close claude", &data));
        assert!(!is_plain("Dismiss", &data));
        assert!(is_plain("Dismiss claude", &data));
    }

    #[test]
    fn a_text_that_is_all_data_has_no_words() {
        let data = ["claude, docs", "claude"].map(str::to_string);
        assert!(has_words("claude schließen", &data));
        assert!(has_words("关 claude", &data));
        assert!(!has_words("3: claude, docs", &data));
        assert!(!has_words("(7) claude … x", &data));
    }
}
