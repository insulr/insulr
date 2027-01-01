//! Sets of keys for the shortcuts whose keys some keyboards lack, Page Up,
//! Page Down and the function keys, as the setup and the Shortcuts page
//! offer them. A set gives those shortcuts its keys in place of the ones
//! they had, written to gui.toml as if chosen on the Shortcuts page, and
//! the other shortcuts keep theirs.

use std::collections::BTreeMap;
use std::rc::Rc;

use super::{App, HIDE_TAB_SIDEBAR, PREFIX, SHORTCUTS};
use crate::i18n::{self, Text, gettext, gettext_noop, pgettext_noop};
use crate::settings::Choice;
use crate::shortcuts::{self, Shortcut};

/// A set of keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyPreset {
    /// Insulr's own keys.
    #[default]
    Full,
    /// Arrows and letters for what Page Up, Page Down and the function
    /// keys do in `Full`.
    Compact,
    /// Insulr's own keys, with Ctrl+B as the prefix, as in tmux.
    Prefix,
}

impl Choice for KeyPreset {
    const ALL: &'static [KeyPreset] = &[KeyPreset::Full, KeyPreset::Compact, KeyPreset::Prefix];

    fn name(self) -> &'static str {
        match self {
            KeyPreset::Full => "full",
            KeyPreset::Compact => "compact",
            KeyPreset::Prefix => "prefix",
        }
    }

    fn text(self) -> Text {
        match self {
            KeyPreset::Full => gettext_noop("Full keyboard"),
            KeyPreset::Compact => gettext_noop("Compact keyboard"),
            KeyPreset::Prefix => pgettext_noop("a set of keys", "Prefix"),
        }
    }
}

impl KeyPreset {
    /// Who it's for.
    pub fn about(self) -> String {
        match self {
            // Translators: Page Up and Page Down are keys.
            KeyPreset::Full => gettext("Page Up, Page Down, and the function keys"),
            // Translators: Page Up, Page Down, and Fn are keys.
            KeyPreset::Compact => gettext("Arrows and letters, for a keyboard with Page Up and Page Down behind Fn"),
            // Translators: Ctrl+B are keys, and tmux is a program.
            KeyPreset::Prefix => gettext("Ctrl+B, let go, then a key, as in tmux"),
        }
    }

    /// The shortcuts that show what a set is like, as the setup lists
    /// them, and what it calls each.
    pub const SHOWN: [(&'static str, Text); 5] = [
        ("previous-tab", gettext_noop("Previous tab")),
        ("next-tab", gettext_noop("Next tab")),
        ("next-workspace", gettext_noop("Next workspace")),
        ("sidebar", gettext_noop("Sidebar")),
        ("fullscreen", gettext_noop("Fullscreen")),
    ];
}

/// The compact keys, in GTK's syntax, for the shortcuts with keys some
/// keyboards lack. The rest keep theirs: they're seldom pressed, or have
/// keys on any keyboard to do the same, as Ctrl+Tab goes through stacks.
const COMPACT: &[(&str, &str)] = &[
    ("previous-tab", "<Control><Shift>Left"),
    ("next-tab", "<Control><Shift>Right"),
    ("previous-workspace", "<Control><Alt>k"),
    ("next-workspace", "<Control><Alt>j"),
    ("sidebar", "<Control><Alt>b"),
    (HIDE_TAB_SIDEBAR, "<Control><Alt><Shift>b"),
    ("fullscreen", "<Control><Alt>f"),
];

/// The kinds of pane the compact keys are left to: text in a browser or an
/// editor selects a word at a time with them.
const COMPACT_LEFT: &[(&str, &str)] = &[("previous-tab", "browser app"), ("next-tab", "browser app")];

/// The prefix's keys in `Prefix`.
const PREFIX_KEYS: &str = "<Control>b";

/// Whether `id` has exactly `keys`, however they're written.
fn has(id: &str, keys: &[&str]) -> bool {
    let Some(shortcut) = shortcuts::find(id) else { return false };
    let now = shortcuts::accels(shortcut);
    now.len() == keys.len() && now.iter().zip(keys).all(|(a, b)| shortcuts::same(a, b))
}

/// Whether `id` has its own keys.
fn as_made(id: &str) -> bool {
    shortcuts::find(id).is_some_and(|s| has(id, &s.accels.split_whitespace().collect::<Vec<_>>()))
}

/// The set the shortcuts' keys are now, if they're one.
pub fn current() -> Option<KeyPreset> {
    let full = COMPACT.iter().all(|(id, _)| as_made(id));
    let compact = COMPACT.iter().all(|(id, keys)| has(id, &[keys]));
    match (as_made(PREFIX), has(PREFIX, &[PREFIX_KEYS])) {
        (true, _) if full => Some(KeyPreset::Full),
        (true, _) if compact => Some(KeyPreset::Compact),
        (_, true) if full => Some(KeyPreset::Prefix),
        _ => None,
    }
}

/// A shortcut whose keys a set changed, other than to keys a set gives
/// it: its id, and its keys before and after, in GTK's syntax.
#[derive(Debug, PartialEq)]
pub struct Changed {
    pub id: &'static str,
    pub before: String,
    pub after: String,
}

/// The shortcuts `preset` gives keys, each with its keys, or `None` for
/// its own.
fn given(preset: KeyPreset) -> Vec<(&'static str, Option<&'static str>)> {
    let compact = preset == KeyPreset::Compact;
    let mut given: Vec<_> = COMPACT.iter().map(|(id, keys)| (*id, compact.then_some(*keys))).collect();
    given.push((PREFIX, (preset == KeyPreset::Prefix).then_some(PREFIX_KEYS)));
    given
}

/// The keys chosen in gui.toml, `chosen`, by shortcut id, as `preset`
/// makes them: its shortcuts with its keys or their own, and every other
/// shortcut without those keys. `same` says whether two accelerators are
/// the same keys. Also the shortcuts whose keys changed but for the keys
/// a set gives.
fn with_preset(
    preset: KeyPreset,
    chosen: &BTreeMap<String, String>,
    same: impl Fn(&str, &str) -> bool,
) -> (BTreeMap<String, String>, Vec<Changed>) {
    let keys_of = |map: &BTreeMap<String, String>, s: &Shortcut| -> String {
        map.get(s.id).map_or(s.accels, String::as_str).to_string()
    };
    let from_a_set = |id: &str, keys: &str| {
        COMPACT.iter().any(|(of, given)| *of == id && *given == keys) || (id == PREFIX && keys == PREFIX_KEYS)
    };
    let given = given(preset);
    let mut map = chosen.clone();
    let mut changed = Vec::new();
    for (id, keys) in &given {
        let Some(shortcut) = shortcuts::find(id) else { continue };
        let before = keys_of(&map, shortcut);
        match keys {
            Some(keys) => map.insert(id.to_string(), keys.to_string()),
            None => map.remove(*id),
        };
        let after = keys_of(&map, shortcut);
        if chosen.contains_key(*id) && before != after && !from_a_set(id, &before) {
            changed.push(Changed { id: shortcut.id, before, after });
        }
    }
    let taken: Vec<String> = given
        .iter()
        .filter_map(|(id, _)| shortcuts::find(id))
        .flat_map(|s| keys_of(&map, s).split_whitespace().map(String::from).collect::<Vec<_>>())
        .collect();
    for shortcut in SHORTCUTS.iter().filter(|s| !given.iter().any(|(id, _)| *id == s.id)) {
        let before = keys_of(&map, shortcut);
        let kept: Vec<&str> = before.split_whitespace().filter(|a| !taken.iter().any(|t| same(a, t))).collect();
        if kept.len() < before.split_whitespace().count() {
            let after = kept.join(" ");
            map.insert(shortcut.id.to_string(), after.clone());
            changed.push(Changed { id: shortcut.id, before, after });
        }
    }
    (map, changed)
}

impl App {
    /// Gives the shortcuts the keys of `preset`, in place of those they
    /// had. A key another shortcut had goes to the preset's. Says which
    /// shortcuts' keys changed but for those a set gives, and returns them.
    pub fn set_key_preset(self: &Rc<Self>, preset: KeyPreset) -> Vec<Changed> {
        let (changed, result) = {
            let mut settings = self.shared.settings.borrow_mut();
            let (chosen, changed) = with_preset(preset, &settings.shortcuts, shortcuts::same);
            settings.shortcuts = chosen;
            // Compact leaves its tab keys to browsers and editors; a set
            // without them takes back only what Compact left.
            for (id, kinds) in COMPACT_LEFT {
                if preset == KeyPreset::Compact {
                    settings.shortcuts_left.insert(id.to_string(), kinds.to_string());
                } else if settings.shortcuts_left.get(*id).is_some_and(|left| left == kinds) {
                    settings.shortcuts_left.remove(*id);
                }
            }
            shortcuts::set_chosen(&settings.shortcuts);
            shortcuts::set_left(&settings.shortcuts_left);
            (changed, settings.save())
        };
        if let Err(e) = result {
            self.toast(&e);
        } else if !changed.is_empty() {
            let names: Vec<String> =
                changed.iter().filter_map(|c| shortcuts::find(c.id)).map(Shortcut::short).collect();
            // Translators: {names} are what the keys do, with commas between
            // them.
            self.toast(&gettext!("Keys changed for {names}", names = i18n::list(&names)));
        }
        for app in self.shared.windows() {
            app.fill_shortcuts();
            app.show_pass_shortcuts();
            app.apply_sidebar();
            app.update_profile_menu();
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_name_shortcuts_there_are() {
        let shown = KeyPreset::SHOWN.iter().map(|(id, _)| *id);
        let ids = COMPACT.iter().chain(COMPACT_LEFT).map(|(id, _)| *id).chain(shown).chain([PREFIX]);
        for id in ids {
            assert!(shortcuts::find(id).is_some(), "{id}");
        }
    }

    /// An accelerator's modifiers, in order, and its key, as GTK reads them
    /// without GTK, which tests don't start.
    fn parts(accel: &str) -> (Vec<String>, String) {
        let (mut held, mut rest) = (Vec::new(), accel);
        while let Some((modifier, after)) = rest.strip_prefix('<').and_then(|r| r.split_once('>')) {
            held.push(modifier.to_lowercase().replace("primary", "control"));
            rest = after;
        }
        held.sort();
        (held, rest.to_lowercase())
    }

    fn same(a: &str, b: &str) -> bool {
        parts(a) == parts(b)
    }

    fn chosen(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(id, keys)| (id.to_string(), keys.to_string())).collect()
    }

    #[test]
    fn a_set_takes_its_keys_from_other_shortcuts_and_says_so() {
        let (map, changed) = with_preset(KeyPreset::Compact, &chosen(&[("palette", "<Control><Alt>f")]), same);
        assert_eq!(map.get("palette").map(String::as_str), Some(""));
        assert_eq!(map.get("fullscreen").map(String::as_str), Some("<Control><Alt>f"));
        assert_eq!(changed, [Changed { id: "palette", before: "<Control><Alt>f".into(), after: String::new() }]);
    }

    #[test]
    fn a_set_reads_the_keys_as_chosen_not_as_they_were() {
        // The sidebar had the prefix's keys; Prefix gives it its own back.
        let (map, changed) = with_preset(KeyPreset::Prefix, &chosen(&[("sidebar", "<Control>b")]), same);
        assert_eq!(map.get("sidebar"), None);
        assert_eq!(map.get(PREFIX).map(String::as_str), Some(PREFIX_KEYS));
        assert_eq!(changed.len(), 1);
        // Swapped keys of its own shortcuts aren't taken from each other.
        let swapped = chosen(&[("previous-workspace", "<Control><Alt>j"), ("next-workspace", "<Control><Alt>k")]);
        let (map, _) = with_preset(KeyPreset::Compact, &swapped, same);
        assert_eq!(map.get("previous-workspace").map(String::as_str), Some("<Control><Alt>k"));
        assert_eq!(map.get("next-workspace").map(String::as_str), Some("<Control><Alt>j"));
    }

    #[test]
    fn going_between_sets_says_nothing_changed() {
        let (compact, changed) = with_preset(KeyPreset::Compact, &BTreeMap::new(), same);
        assert!(changed.is_empty());
        let (prefix, changed) = with_preset(KeyPreset::Prefix, &compact, same);
        assert!(changed.is_empty());
        let (full, changed) = with_preset(KeyPreset::Full, &prefix, same);
        assert!(changed.is_empty() && full.is_empty(), "{full:?}");
    }

    #[test]
    fn presets_take_no_keys_from_other_shortcuts() {
        let given = COMPACT.iter().map(|(_, keys)| *keys).chain([PREFIX_KEYS]);
        for keys in given {
            for accel in keys.split_whitespace() {
                let owner = SHORTCUTS.iter().find(|s| s.accels.split_whitespace().any(|a| parts(a) == parts(accel)));
                assert!(owner.is_none(), "{accel} is {}'s", owner.map_or("", |s| s.id));
            }
        }
    }
}
