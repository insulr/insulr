//! The keys a shell's line editor has, for the entries Insulr finds things
//! with, which GTK's entries don't have: Ctrl+W takes back the last part of
//! a path, Alt+D the word ahead, and so on, as readline does. Ctrl+A isn't
//! one of them: it selects everything, as in any entry.

use gtk::gdk;
use gtk::prelude::*;

/// What a key does to a line of text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edit {
    /// Ctrl+W: deletes back to the space or slash before the name the
    /// cursor is after, as bash's unix-filename-rubout does.
    NameBack,
    /// Alt+Backspace and Alt+D: delete the word before or after the cursor.
    WordBack,
    WordAhead,
    /// Ctrl+U and Ctrl+K: delete to the start or the end.
    ToStart,
    ToEnd,
    /// Ctrl+H and Ctrl+D: delete a character.
    CharBack,
    CharAhead,
    /// Alt+B, Alt+F and Ctrl+E only move the cursor.
    MoveWordBack,
    MoveWordAhead,
    MoveEnd,
}

fn edit_of(key: gdk::Key, state: gdk::ModifierType) -> Option<Edit> {
    use gdk::ModifierType as M;
    let held = state & (M::CONTROL_MASK | M::ALT_MASK | M::SHIFT_MASK | M::SUPER_MASK);
    let (ctrl, alt) = (held == M::CONTROL_MASK, held == M::ALT_MASK);
    Some(match key.to_lower() {
        gdk::Key::w if ctrl => Edit::NameBack,
        gdk::Key::BackSpace if alt => Edit::WordBack,
        gdk::Key::d if alt => Edit::WordAhead,
        gdk::Key::u if ctrl => Edit::ToStart,
        gdk::Key::k if ctrl => Edit::ToEnd,
        gdk::Key::h if ctrl => Edit::CharBack,
        gdk::Key::d if ctrl => Edit::CharAhead,
        gdk::Key::b if alt => Edit::MoveWordBack,
        gdk::Key::f if alt => Edit::MoveWordAhead,
        gdk::Key::e if ctrl => Edit::MoveEnd,
        _ => return None,
    })
}

/// Where the name before `at` starts: back over spaces and slashes, then to
/// the one before them.
fn name_start(text: &[char], at: usize) -> usize {
    let between = |c: char| c.is_whitespace() || c == '/';
    let mut i = at.min(text.len());
    while i > 0 && between(text[i - 1]) {
        i -= 1;
    }
    while i > 0 && !between(text[i - 1]) {
        i -= 1;
    }
    i
}

/// Where the word before `at` starts: back over what isn't letters or
/// digits, then over those.
fn word_start(text: &[char], at: usize) -> usize {
    let mut i = at.min(text.len());
    while i > 0 && !text[i - 1].is_alphanumeric() {
        i -= 1;
    }
    while i > 0 && text[i - 1].is_alphanumeric() {
        i -= 1;
    }
    i
}

/// Where the word after `at` ends.
fn word_end(text: &[char], at: usize) -> usize {
    let mut i = at.min(text.len());
    while i < text.len() && !text[i].is_alphanumeric() {
        i += 1;
    }
    while i < text.len() && text[i].is_alphanumeric() {
        i += 1;
    }
    i
}

/// What `edit` does to `text` with the cursor at `at`, counted in
/// characters: the range it deletes, if any, and where the cursor goes.
fn apply(edit: Edit, text: &[char], at: usize) -> (Option<(usize, usize)>, usize) {
    let (at, end) = (at.min(text.len()), text.len());
    let cut = |from: usize, to: usize| ((from < to).then_some((from, to)), from);
    match edit {
        Edit::NameBack => cut(name_start(text, at), at),
        Edit::WordBack => cut(word_start(text, at), at),
        Edit::WordAhead => cut(at, word_end(text, at)),
        Edit::ToStart => cut(0, at),
        Edit::ToEnd => cut(at, end),
        Edit::CharBack => cut(at.saturating_sub(1), at),
        Edit::CharAhead => cut(at, (at + 1).min(end)),
        Edit::MoveWordBack => (None, word_start(text, at)),
        Edit::MoveWordAhead => (None, word_end(text, at)),
        Edit::MoveEnd => (None, end),
    }
}

/// Does to `entry` what `key` held with `state` does in a shell, when it's
/// one of the line editor's keys. False for any other key, which is then
/// the entry's own.
pub fn key(entry: &impl IsA<gtk::Editable>, key: gdk::Key, state: gdk::ModifierType) -> bool {
    let Some(edit) = edit_of(key, state) else { return false };
    let text: Vec<char> = entry.text().chars().collect();
    let at = usize::try_from(entry.position()).unwrap_or(text.len());
    let (cut, cursor) = apply(edit, &text, at);
    if let Some((from, to)) = cut {
        entry.delete_text(from as i32, to as i32);
    }
    entry.set_position(cursor as i32);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` after `edit`, with `|` where the cursor is.
    fn after(edit: Edit, text: &str) -> String {
        let at = text.chars().position(|c| c == '|').expect("a cursor");
        let mut chars: Vec<char> = text.chars().filter(|c| *c != '|').collect();
        let (cut, cursor) = apply(edit, &chars, at);
        if let Some((from, to)) = cut {
            chars.drain(from..to);
        }
        chars.insert(cursor, '|');
        chars.into_iter().collect()
    }

    #[test]
    fn ctrl_w_takes_back_a_part_of_a_path() {
        assert_eq!(after(Edit::NameBack, "~/src/insulr/cra|"), "~/src/insulr/|");
        assert_eq!(after(Edit::NameBack, "~/src/insulr/|"), "~/src/|");
        assert_eq!(after(Edit::NameBack, "~/|"), "|");
        assert_eq!(after(Edit::NameBack, "/|"), "|");
        assert_eq!(after(Edit::NameBack, "firefox --new-window |"), "firefox |");
        assert_eq!(after(Edit::NameBack, "src/ma|in.rs"), "src/|in.rs");
        assert_eq!(after(Edit::NameBack, "|src"), "|src");
    }

    #[test]
    fn words_are_letters_and_digits() {
        assert_eq!(after(Edit::WordAhead, "~/src/ins|ulr/crates"), "~/src/ins|/crates");
        assert_eq!(after(Edit::WordAhead, "~/src|/insulr/crates"), "~/src|/crates");
        assert_eq!(after(Edit::WordAhead, "src|"), "src|");
        assert_eq!(after(Edit::WordBack, "docs/README.md|"), "docs/README.|");
        assert_eq!(after(Edit::WordBack, "docs/README.|"), "docs/|");
        assert_eq!(after(Edit::MoveWordBack, "docs/README.md|"), "docs/README.|md");
        assert_eq!(after(Edit::MoveWordAhead, "|docs/README.md"), "docs|/README.md");
    }

    #[test]
    fn lines_and_characters() {
        assert_eq!(after(Edit::ToStart, "src/ma|in.rs"), "|in.rs");
        assert_eq!(after(Edit::ToEnd, "src/ma|in.rs"), "src/ma|");
        assert_eq!(after(Edit::CharBack, "sr|c"), "s|c");
        assert_eq!(after(Edit::CharBack, "|src"), "|src");
        assert_eq!(after(Edit::CharAhead, "sr|c"), "sr|");
        assert_eq!(after(Edit::CharAhead, "src|"), "src|");
        assert_eq!(after(Edit::MoveEnd, "sr|c"), "src|");
        // counted in characters, not bytes
        assert_eq!(after(Edit::NameBack, "~/übung/naïve|"), "~/übung/|");
    }

    #[test]
    fn only_the_line_editors_keys() {
        use gdk::ModifierType as M;
        assert_eq!(edit_of(gdk::Key::w, M::CONTROL_MASK), Some(Edit::NameBack));
        assert_eq!(edit_of(gdk::Key::W, M::CONTROL_MASK | M::LOCK_MASK), Some(Edit::NameBack));
        assert_eq!(edit_of(gdk::Key::d, M::ALT_MASK), Some(Edit::WordAhead));
        assert_eq!(edit_of(gdk::Key::d, M::CONTROL_MASK), Some(Edit::CharAhead));
        assert_eq!(edit_of(gdk::Key::w, M::empty()), None);
        assert_eq!(edit_of(gdk::Key::w, M::CONTROL_MASK | M::SHIFT_MASK), None);
        assert_eq!(edit_of(gdk::Key::d, M::CONTROL_MASK | M::ALT_MASK), None);
        assert_eq!(edit_of(gdk::Key::c, M::CONTROL_MASK), None);
        // selects everything, as in any entry
        assert_eq!(edit_of(gdk::Key::a, M::CONTROL_MASK), None);
    }
}
