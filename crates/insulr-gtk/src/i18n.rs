//! What Insulr's windows show, in the user's language, with gettext.
//!
//! A text is marked where it's written, by the call that looks it up:
//!
//! - `gettext("Close")`, or with named parts
//!   `gettext!("Close {name}", name = title)`, where a variable of the
//!   part's own name needs no `= title`. A translator can put the parts in
//!   another order.
//! - `ngettext!("{n} pane", "{n} panes", count)` for a number of things,
//!   which is its part `n`. Languages differ in how many forms they have.
//! - `pgettext("tab", "Previous")` for a word or two that would be
//!   translated differently elsewhere, with what it's about first.
//! - A table that's made before anything can be looked up has `Text`s, of
//!   `gettext_noop("Tabs")` or `pgettext_noop("tab", "Previous")`, and each
//!   is looked up as it's shown, by `get`. A name that's the same in every
//!   language is a `Text::Same("Kitty")`. One that says what something is
//!   and then more is `headed!("Quit|: close every window")`, for where
//!   there's room for the start alone.
//! - `said!("There's no such layout")`, with parts or without, for what
//!   `insulr` prints too: a `Said`, which has the English beside it.
//!
//! A sentence is one text, as its words go in another order elsewhere.
//! `sentences`, `notes` and `list` put whole ones one after the other. A
//! comment before it that starts with `Translators:` goes to whoever
//! translates it. `scripts/translations.sh` collects them all into
//! `po/insulr.pot`, and docs/development/translations.md says how they're
//! translated.
//!
//! Only what the windows, notifications, the tray and the desktop entry
//! show is translated. What `insulr` prints, the app's answers to it
//! included, logs, and what insulrd says are in English for everyone, since
//! scripts and agents read them.

mod figures;
mod joined;

use std::ffi::{CStr, CString, c_char};
use std::fmt::{Display, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use gtk::glib;

pub use figures::{decimal, percent, thousands};
pub use joined::{clauses, facts, labeled, lines, list, noted, notes, quoted, sentences, with_keys};

/// What the files of Insulr's translations are called, `insulr.mo`.
const DOMAIN: &str = "insulr";
const DOMAIN_C: &CStr = c"insulr";

// The C library has gettext, and the libc crate doesn't have these.
unsafe extern "C" {
    fn bindtextdomain(domain: *const c_char, dir: *const c_char) -> *mut c_char;
    fn bind_textdomain_codeset(domain: *const c_char, codeset: *const c_char) -> *mut c_char;
}

/// Finds the translation into the user's language. GTK sets the locale as it
/// starts, and nothing is translated before that. What GLib and GTK say
/// themselves is translated without this.
pub fn init() {
    let dir = dir(&glib::language_names()).and_then(|dir| CString::new(dir.as_os_str().as_bytes()).ok());
    let Some(dir) = dir else { return };
    // SAFETY: each is given strings that end in a nul and outlive the call,
    // which copies what it keeps.
    unsafe {
        bindtextdomain(DOMAIN_C.as_ptr(), dir.as_ptr());
        bind_textdomain_codeset(DOMAIN_C.as_ptr(), c"UTF-8".as_ptr());
    }
}

/// The directory with a translation into the first of `languages` that has
/// one: `share/locale` beside the directory this program is in, as a package,
/// the install script and a copy unpacked anywhere have it;
/// `target/generated/locale`, where `make translations` leaves them for a
/// build in the checkout; or that of a data directory, when the programs were
/// installed apart from it. English has a file as others do, which has
/// gettext stop there, where it would go on to someone's next language.
fn dir(languages: &[impl AsRef<str>]) -> Option<PathBuf> {
    let up = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.parent()?.to_path_buf()));
    let own = up.into_iter().flat_map(|up| [up.join("share/locale"), up.join("generated/locale")]);
    let data = std::iter::once(glib::user_data_dir()).chain(glib::system_data_dirs()).map(|dir| dir.join("locale"));
    first(&own.chain(data).collect::<Vec<_>>(), languages)
}

/// The first of `dirs` with a translation of Insulr into the first of
/// `languages`, each as a locale is named, such as `pt_BR`, that any of them
/// has.
fn first(dirs: &[PathBuf], languages: &[impl AsRef<str>]) -> Option<PathBuf> {
    let has = |dir: &&PathBuf, language: &str| dir.join(language).join("LC_MESSAGES/insulr.mo").is_file();
    languages.iter().find_map(|language| dirs.iter().find(|dir| has(dir, language.as_ref())).cloned())
}

/// `text` in the user's language, or as it is when there's no translation.
pub fn gettext(text: &str) -> String {
    // gettext has the translation's header under an empty text.
    if text.is_empty() { String::new() } else { without_parts(text, glib::dgettext(Some(DOMAIN), text).into()) }
}

/// The header of the translation that's shown, which names its language.
/// Empty when there's none.
pub fn header() -> String {
    glib::dgettext(Some(DOMAIN), "").into()
}

/// `text`, about `context`, in the user's language.
pub fn pgettext(context: &str, text: &str) -> String {
    without_parts(text, glib::dpgettext2(Some(DOMAIN), context, text).into())
}

/// `translated`, unless it names a part and `text` has none, which `text`
/// is then shown for.
fn without_parts(text: &str, translated: String) -> String {
    let has_part = |text: &str| text.contains(['{', '}']);
    if has_part(&translated) && !has_part(text) { text.to_string() } else { translated }
}

/// `one` or `many`, for `n` things, in the user's language: what `ngettext!`
/// fills in.
pub fn plural(one: &str, many: &str, n: usize) -> String {
    glib::dngettext(Some(DOMAIN), one, many, n as _).into()
}

/// A text for a table, marked by what makes it, which shows only once it's
/// looked up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Text {
    /// What `gettext_noop` makes.
    Plain(&'static str),
    /// What `pgettext_noop` makes: what it's about, and the text.
    About(&'static str, &'static str),
    /// A name, the same in every language.
    Same(&'static str),
    /// What `headed!` makes: a text with a `|` where the start of it ends
    /// that says it all in short, and the text without that.
    Headed(&'static str, &'static str),
}

impl Text {
    /// It in the user's language.
    pub fn get(self) -> String {
        match self {
            Text::Plain(text) => gettext(text),
            Text::About(context, text) => pgettext(context, text),
            Text::Same(text) => text.to_string(),
            Text::Headed(marked, _) => gettext(marked).replacen('|', "", 1),
        }
    }

    /// The start of a `headed!`, and of any other text all of it.
    pub fn head(self) -> String {
        self.split().map_or_else(|| self.get(), |(head, _)| head)
    }

    /// The start of a `headed!` and what follows, which then stands by
    /// itself: without the punctuation between them, and with a capital.
    /// None for any other, and for a translation with no mark in it.
    pub fn split(self) -> Option<(String, String)> {
        let Text::Headed(marked, _) = self else { return None };
        split(&gettext(marked))
    }

    /// It in both.
    pub fn said(self) -> Said {
        Said { shown: self.get(), english: self.english().to_string() }
    }

    /// It in English, for what `insulr` prints.
    pub const fn english(self) -> &'static str {
        match self {
            Text::Plain(text) | Text::About(_, text) | Text::Same(text) | Text::Headed(_, text) => text,
        }
    }
}

/// `text`, to be looked up as it's shown.
pub const fn gettext_noop(text: &'static str) -> Text {
    Text::Plain(text)
}

/// `text`, about `context`, to be looked up as it's shown.
pub const fn pgettext_noop(context: &'static str, text: &'static str) -> Text {
    Text::About(context, text)
}

/// `marked` in two at its `|`, as `Text::split` has them.
fn split(marked: &str) -> Option<(String, String)> {
    let (head, rest) = marked.split_once('|')?;
    // The mark is a translator's to place, so the punctuation is only taken
    // off, in the forms that it has in any script.
    let between = |c: char| c.is_whitespace() || ":;,.-\u{2013}\u{2014}：；，、。،؛".contains(c);
    let mut rest = rest.trim_start_matches(between).chars();
    let first = rest.next()?;
    // A script without capitals has lower case where a name starts so, such
    // as tmux.
    let rest = match head.starts_with(char::is_uppercase) {
        true => first.to_uppercase().chain(rest).collect(),
        false => std::iter::once(first).chain(rest).collect(),
    };
    Some((head.trim_end().to_string(), rest))
}

/// `marked` without its one `|`, as `headed!` makes it. It fails to compile
/// with none, or with another.
pub const fn without_mark<const N: usize>(marked: &str) -> [u8; N] {
    let marked = marked.as_bytes();
    let mut out = [0; N];
    let (mut from, mut to) = (0, 0);
    while from < marked.len() {
        if marked[from] != b'|' {
            out[to] = marked[from];
            to += 1;
        }
        from += 1;
    }
    assert!(to == N, "a text that's headed has one | in it");
    out
}

/// A text that a window shows and `insulr` prints too, such as why something
/// didn't work: in the user's language for the one, which `said!` looks up,
/// and in English for the other.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Said {
    pub shown: String,
    pub english: String,
}

impl Said {
    /// It for a window.
    pub fn shown(self) -> String {
        self.shown
    }

    /// It for `insulr` to print.
    pub fn english(self) -> String {
        self.english
    }

    /// Both as `change` makes them.
    pub fn map(self, change: impl Fn(&str) -> String) -> Said {
        Said { shown: change(&self.shown), english: change(&self.english) }
    }

    /// Adds `text`, the same in both.
    pub fn push(&mut self, text: &str) {
        self.shown.push_str(text);
        self.english.push_str(text);
    }

    /// It and then `more`, each a sentence or more.
    pub fn then(self, more: Said) -> Said {
        Said { shown: sentences(&[self.shown, more.shown]), english: format!("{} {}", self.english, more.english) }
    }
}

/// What the system, insulrd or a program said, the same in both.
impl From<String> for Said {
    fn from(text: String) -> Said {
        Said { shown: text.clone(), english: text }
    }
}

/// What `said!` fills a named part with: a name, a number or what a program
/// said, which is the same in both languages, or a `Said` of its own.
pub trait Part {
    fn shown(&self) -> &dyn Display;
    fn english(&self) -> &dyn Display;
}

impl<T: Display> Part for T {
    fn shown(&self) -> &dyn Display {
        self
    }

    fn english(&self) -> &dyn Display {
        self
    }
}

impl Part for Said {
    fn shown(&self) -> &dyn Display {
        &self.shown
    }

    fn english(&self) -> &dyn Display {
        &self.english
    }
}

/// What `said!` makes of `text`, with its named parts filled in.
pub fn said_with(text: &str, parts: &[(&str, &dyn Part)]) -> Said {
    let shown: Vec<_> = parts.iter().map(|(name, part)| (*name, part.shown())).collect();
    let english: Vec<_> = parts.iter().map(|(name, part)| (*name, part.english())).collect();
    Said { shown: fill(text, &gettext(text), &shown), english: fill(text, text, &english) }
}

/// `translated` with its named parts filled in. One that names a part there
/// isn't, or whose braces are wrong, gives way to `text`, which it
/// translates: `scripts/translations.sh --check` finds those, and a window
/// never shows them.
pub fn fill(text: &str, translated: &str, parts: &[(&str, &dyn Display)]) -> String {
    filled(translated, parts).or_else(|| filled(text, parts)).unwrap_or_else(|| text.to_string())
}

/// `text` with each `{name}` in it replaced by the part of that name, and
/// `{{` and `}}` by a brace, unless it has no such part.
fn filled(text: &str, parts: &[(&str, &dyn Display)]) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix("{{") {
            out.push('{');
            rest = after;
        } else if let Some(after) = rest.strip_prefix("}}") {
            out.push('}');
            rest = after;
        } else {
            let (name, after) = rest.strip_prefix('{')?.split_once('}')?;
            let (_, part) = parts.iter().find(|(part, _)| *part == name.trim())?;
            write!(out, "{part}").ok()?;
            rest = after;
        }
    }
    out.push_str(rest);
    Some(out)
}

mod macros {
    /// A text with named parts, in the user's language. That the parts it
    /// names are those it's given is checked as it's compiled.
    macro_rules! gettext {
        ($text:literal, $($name:ident $(= $value:expr)?),+ $(,)?) => {{
            const _: fn() -> String = || format!($text, $($name = ""),+);
            $crate::i18n::fill(
                $text,
                &$crate::i18n::gettext($text),
                &[$((stringify!($name), &$crate::i18n::part!($name $(= $value)?) as &dyn std::fmt::Display)),+],
            )
        }};
    }

    /// A `Said` of a text, with named parts as `gettext!` has them or with
    /// none. A part that's a text of Insulr's own is a `Said` too.
    macro_rules! said {
        ($text:literal $(,)?) => {
            $crate::i18n::Said { shown: $crate::i18n::gettext($text), english: $text.to_string() }
        };
        ($text:literal, $($name:ident $(= $value:expr)?),+ $(,)?) => {{
            const _: fn() -> String = || format!($text, $($name = ""),+);
            $crate::i18n::said_with(
                $text,
                &[$((stringify!($name), &$crate::i18n::part!($name $(= $value)?) as &dyn $crate::i18n::Part)),+],
            )
        }};
    }

    /// A text to look up as it's shown, with a `|` where the start of it
    /// ends that says it all in short.
    macro_rules! headed {
        ($text:literal $(,)?) => {{
            const WHOLE: [u8; $text.len() - 1] = $crate::i18n::without_mark($text);
            const ENGLISH: &str = match std::str::from_utf8(&WHOLE) {
                Ok(text) => text,
                Err(_) => unreachable!(),
            };
            $crate::i18n::Text::Headed($text, ENGLISH)
        }};
    }

    /// The text for one thing or for many, in the user's language, by how
    /// many there are, which is its part `n`. Either can leave that out, as
    /// "One pane" does.
    macro_rules! ngettext {
        ($one:literal, $many:literal, $n:expr $(, $name:ident $(= $value:expr)?)* $(,)?) => {{
            const _: fn() -> String = || format!(concat!($one, "{n:.0}"), n = "" $(, $name = "")*);
            const _: fn() -> String = || format!(concat!($many, "{n:.0}"), n = "" $(, $name = "")*);
            let n: usize = $n;
            $crate::i18n::fill(
                if n == 1 { $one } else { $many },
                &$crate::i18n::plural($one, $many, n),
                &[
                    ("n", &n as &dyn std::fmt::Display)
                    $(, (stringify!($name), &$crate::i18n::part!($name $(= $value)?) as &dyn std::fmt::Display))*
                ],
            )
        }};
    }

    /// A named part's value: what it's given, or the variable of its name.
    macro_rules! part {
        ($name:ident) => {
            $name
        };
        ($name:ident = $value:expr) => {
            $value
        };
    }

    pub(crate) use {gettext, headed, ngettext, part, said};
}

pub(crate) use macros::{gettext, headed, ngettext, part, said};

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    const PARTS: &[(&str, &dyn Display)] = &[("name", &"a {b}"), ("n", &3)];

    #[test]
    fn parts_go_where_the_translation_has_them() {
        assert_eq!(fill("{n} in {name}", "{name}: {n}, {n }", PARTS), "a {b}: 3, 3");
        assert_eq!(fill("{n} in {name}", "{{{n}}}", PARTS), "{3}");
        assert_eq!(fill("{n} in {name}", "One of them", PARTS), "One of them");
    }

    #[test]
    fn a_wrong_translation_gives_way_to_the_text() {
        for wrong in ["{nmae}: {n}", "{}", "{n", "n}", "{n}}", "{n:>3}", "{", "}{"] {
            assert_eq!(fill("{n} in {name}", wrong, PARTS), "3 in a {b}", "{wrong}");
            assert_eq!(without_parts("Panes", wrong.to_string()), "Panes", "{wrong}");
        }
        assert_eq!(without_parts("Panes", "Bereiche".to_string()), "Bereiche");
    }

    #[test]
    fn texts_show_as_theyre_written_without_a_translation() {
        assert_eq!(gettext(""), "");
        assert_eq!(gettext("Close"), "Close");
        assert_eq!(gettext_noop("Tabs").get(), "Tabs");
        assert_eq!(pgettext_noop("tab", "Previous").get(), "Previous");
        assert_eq!(gettext!("Close {name}", name = "zsh"), "Close zsh");
        assert_eq!(ngettext!("One pane", "{n} panes", 1), "One pane");
        let tab = "docs";
        assert_eq!(ngettext!("{n} pane of {tab}", "{n} panes of {tab}", 2, tab), "2 panes of docs");
    }

    #[test]
    fn a_headed_text_is_split_where_its_mark_is() {
        let quit = headed!("Quit|: close every window");
        assert_eq!(quit.get(), "Quit: close every window");
        assert_eq!(quit.english(), "Quit: close every window");
        assert_eq!(quit.head(), "Quit");
        assert_eq!(gettext_noop("Quit: now").head(), "Quit: now");
        let parts = |marked: &str| split(marked).map(|(head, rest)| format!("{head}/{rest}"));
        assert_eq!(parts("Quit|: close every window").as_deref(), Some("Quit/Close every window"));
        assert_eq!(parts("Quitter |: ferme tout").as_deref(), Some("Quitter/Ferme tout"));
        assert_eq!(parts("退出|：关闭所有窗口").as_deref(), Some("退出/关闭所有窗口"));
        assert_eq!(parts("プレフィックス|: tmux と同じ").as_deref(), Some("プレフィックス/tmux と同じ"));
        assert_eq!(
            parts("In einem Tab, der rollt, breiter|, oder „so“").as_deref(),
            Some("In einem Tab, der rollt, breiter/Oder „so“")
        );
        assert_eq!(parts("Quitter : ferme tout"), None);
    }

    #[test]
    fn the_first_language_with_a_translation_is_taken() {
        let root = std::env::temp_dir().join(format!("insulr-i18n-{}", std::process::id()));
        let dirs = [root.join("own"), root.join("data")];
        let add = |dir: &Path, language: &str| {
            std::fs::create_dir_all(dir.join(language).join("LC_MESSAGES")).unwrap();
            std::fs::write(dir.join(language).join("LC_MESSAGES/insulr.mo"), "").unwrap();
        };
        assert_eq!(first(&dirs, &["de"]), None);
        add(&dirs[1], "de");
        assert_eq!(first(&dirs, &["de_AT.UTF-8", "de_AT", "de", "C"]).as_ref(), Some(&dirs[1]));
        assert_eq!(first(&dirs, &["nl", "C"]), None);
        add(&dirs[0], "en");
        assert_eq!(first(&dirs, &["en_US", "en", "de"]).as_ref(), Some(&dirs[0]));
        assert_eq!(first(&dirs, &["de", "en"]).as_ref(), Some(&dirs[1]));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
