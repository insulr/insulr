//! Texts that are whole by themselves, one after the other, and those round
//! a name or a value. What goes between two is a text too: Chinese and
//! Japanese have no space after a sentence, and commas of their own, French
//! has a space before a colon, and languages differ in their quotes.

use super::{Text, fill, pgettext_noop};

/// `sentences` one after the other, with what a language has between two:
/// some have no space there.
pub fn sentences(sentences: &[impl AsRef<str>]) -> String {
    // Translators: Two sentences, each with its full stop. A language that has
    // no space between them leaves it out.
    joined(sentences, pgettext_noop("sentences", "{first} {next}"))
}

/// `notes`, which end without a full stop, one after the other.
pub fn notes(notes: &[impl AsRef<str>]) -> String {
    // Translators: Two sentences without a full stop of their own.
    joined(notes, pgettext_noop("sentences", "{first}. {next}"))
}

/// `notes` as `notes` has them, a line each.
pub fn lines(notes: &[impl AsRef<str>]) -> String {
    // Translators: Two sentences without a full stop of their own, on a line
    // each.
    joined(notes, pgettext_noop("sentences", "{first}.\n{next}"))
}

/// `items` with commas between them.
pub fn list(items: &[impl AsRef<str>]) -> String {
    // Translators: Two things in a list, such as names.
    joined(items, pgettext_noop("a list", "{first}, {next}"))
}

/// `clauses`, which can have commas of their own, one after the other.
pub fn clauses(clauses: &[impl AsRef<str>]) -> String {
    // Translators: Two things in a list whose parts can have commas in them.
    joined(clauses, pgettext_noop("a list", "{first}; {next}"))
}

/// `facts`, a word or a few each, in one line.
pub fn facts(facts: &[impl AsRef<str>]) -> String {
    // Translators: Two short facts about something, in one line, such as
    // "docs · 3 panes".
    joined(facts, pgettext_noop("short facts", "{first} · {next}"))
}

/// `name`, and after it what it is or says.
pub fn labeled(name: &str, value: &str) -> String {
    // Translators: {name} is the name of something, such as a preference,
    // and {value} what it is or says.
    of_two(pgettext_noop("a name and its value", "{name}: {value}"), ("name", name), ("value", value))
}

/// `name`, and after it a `note` that tells it from others.
pub fn noted(name: &str, note: &str) -> String {
    // Translators: {name} is the name of something, such as a tab or a
    // connection, and {note} more about it.
    of_two(pgettext_noop("a name and a note", "{name} ({note})"), ("name", name), ("note", note))
}

/// `text`, which says what a button does, and after it the `keys` that do
/// it too.
pub fn with_keys(text: &str, keys: &str) -> String {
    // Translators: {text} says what something does, and {keys} are the keys
    // that do it too, as in "New tab (Ctrl+Shift+T)".
    of_two(pgettext_noop("a tooltip", "{text} ({keys})"), ("text", text), ("keys", keys))
}

/// `name` in quotes.
pub fn quoted(name: &str) -> String {
    // Translators: {name} is what something is called, or a command line. Use
    // the quotes of your language.
    let quotes = pgettext_noop("quotes", "“{name}”");
    fill(quotes.english(), &quotes.get(), &[("name", &name)])
}

fn of_two(text: Text, (one, first): (&str, &str), (other, second): (&str, &str)) -> String {
    fill(text.english(), &text.get(), &[(one, &first), (other, &second)])
}

fn joined(all: &[impl AsRef<str>], between: Text) -> String {
    let mut all = all.iter().map(|one| one.as_ref().to_string());
    let Some(first) = all.next() else { return String::new() };
    let mut translated = None;
    all.fold(first, |first, next| {
        let translated = translated.get_or_insert_with(|| between.get());
        fill(between.english(), translated, &[("first", &first), ("next", &next)])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_joined() {
        assert_eq!(sentences(&["It ran.", "It {ended}.", "Again."]), "It ran. It {ended}. Again.");
        assert_eq!(notes(&["Left to it", "Off"]), "Left to it. Off");
        assert_eq!(lines(&["Left to it", "Off"]), "Left to it.\nOff");
        assert_eq!(facts(&["docs", "3 panes"]), "docs · 3 panes");
        assert_eq!(labeled("Bell", "Off"), "Bell: Off");
        assert_eq!(with_keys("New {tab}", "Ctrl+T"), "New {tab} (Ctrl+T)");
        assert_eq!(noted("review", "Host"), "review (Host)");
        assert_eq!(quoted("{a}"), "“{a}”");
        assert_eq!(list(&["a", "b", "c"]), "a, b, c");
        assert_eq!(clauses(&["a, b", "c"]), "a, b; c");
        assert_eq!(list(&["a"]), "a");
        assert_eq!(list(&[""; 0]), "");
    }
}
