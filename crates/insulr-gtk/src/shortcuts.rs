//! Keyboard shortcuts: what each one does (the table is `window::SHORTCUTS`)
//! and the keys it has, its defaults unless changed in Preferences. Window
//! shortcuts run on the window ahead of the panes, except in the kinds of
//! pane they're left to, such as Ctrl+Tab in application panes; pane
//! shortcuts activate an action of the focused pane, such as
//! `browser.close-tab`, so they only work in panes that have it.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gtk::glib::translate::IntoGlib;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::i18n::{self, Text, pgettext_noop};
use crate::window::{App, SHORTCUTS};

/// What a shortcut does.
#[derive(Clone, Copy)]
pub enum Run {
    /// Runs on the window, given the position in its accelerators of the
    /// one that fired. When it returns false the key goes on to the pane.
    Window(fn(&Rc<App>, usize) -> bool),
    /// Activates window action `win.<name>`, which menus also show. When
    /// it's disabled the key goes on to the pane.
    Action(&'static str),
    /// Activates this action of the focused pane; with `digits`, given the
    /// digit's position as an `i32`.
    Pane(&'static str),
}

pub struct Shortcut {
    /// Its name in gui.toml.
    pub id: &'static str,
    pub section: Text,
    pub title: Text,
    /// Default accelerators in GTK syntax, separated by spaces; empty for
    /// none.
    pub accels: &'static str,
    /// One accelerator for each digit from 1 to 9, all with the same
    /// modifiers, which change together.
    pub digits: bool,
    pub run: Run,
    /// The kinds of pane (`panes::Kind::name`) its keys are left to by
    /// default, separated by spaces.
    pub left_to: &'static str,
    /// What it's called where there's room for a few words alone, when the
    /// head of its title is too long for that.
    pub called: Option<Text>,
}

impl Shortcut {
    /// Calls it `short` where there's room for a few words alone.
    pub const fn called(self, short: Text) -> Shortcut {
        Shortcut { called: Some(short), ..self }
    }

    /// What it does in a few words.
    pub fn short(&self) -> String {
        self.called.map_or_else(|| self.title.head(), Text::get)
    }

    /// Leaves its keys to these kinds of pane by default.
    pub const fn left_to(self, kinds: &'static str) -> Shortcut {
        Shortcut { left_to: kinds, ..self }
    }

    /// Whether it can be left to panes: a window shortcut.
    pub fn leavable(&self) -> bool {
        matches!(self.run, Run::Window(_) | Run::Action(_))
    }
}

thread_local! {
    /// The accelerators chosen in gui.toml, by shortcut id.
    static CHOSEN: RefCell<BTreeMap<String, String>> = RefCell::default();
    /// The keys after the prefix chosen in gui.toml, by shortcut id.
    static AFTER_CHOSEN: RefCell<BTreeMap<String, String>> = RefCell::default();
    /// The kinds of pane chosen to have shortcuts' keys, by shortcut id.
    static LEFT: RefCell<BTreeMap<String, String>> = RefCell::default();
    static PANE_SHORTCUTS: gio::ListStore = gio::ListStore::new::<gtk::Shortcut>();
    static AFTER_PAGE_SHORTCUTS: gio::ListStore = gio::ListStore::new::<gtk::Shortcut>();
}

/// The shortcuts of browser panes and viewers whose keys go to the page
/// first, which may have a find of its own, as in other browsers. They work
/// when it does nothing with them.
const AFTER_PAGE: &[&str] = &[
    "browser-find",
    "browser-find-next",
    "browser-find-previous",
    "viewer-find",
    "viewer-find-next",
    "viewer-find-previous",
];

/// Takes the accelerators chosen in gui.toml, for every pane at once.
pub fn set_chosen(chosen: &BTreeMap<String, String>) {
    CHOSEN.with(|c| *c.borrow_mut() = chosen.clone());
    let (mut shortcuts, mut after_page) = (Vec::new(), Vec::new());
    for s in SHORTCUTS {
        let Run::Pane(action) = s.run else { continue };
        for (i, accel) in accels(s).iter().enumerate() {
            let shortcut =
                gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string(accel), Some(gtk::NamedAction::new(action)));
            if s.digits {
                shortcut.set_arguments(Some(&(i as i32).to_variant()));
            }
            match AFTER_PAGE.contains(&s.id) {
                true => after_page.push(shortcut),
                false => shortcuts.push(shortcut),
            }
        }
    }
    PANE_SHORTCUTS.with(|store| store.splice(0, store.n_items(), &shortcuts));
    AFTER_PAGE_SHORTCUTS.with(|store| store.splice(0, store.n_items(), &after_page));
}

/// What gives a browser pane or a viewer every pane shortcut but those of
/// `after_page_shortcuts`, before the page. Those of all the panes share
/// one list, so a change reaches all of them.
pub fn page_keys() -> gtk::ShortcutController {
    let keys = gtk::ShortcutController::for_model(&PANE_SHORTCUTS.with(|store| store.clone()));
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys
}

/// The pane shortcuts a page has first, shared as those of `page_keys` are.
pub fn after_page_shortcuts() -> gio::ListStore {
    AFTER_PAGE_SHORTCUTS.with(|store| store.clone())
}

pub fn find(id: &str) -> Option<&'static Shortcut> {
    SHORTCUTS.iter().find(|s| s.id == id)
}

/// The accelerators `shortcut` has now.
pub fn accels(shortcut: &Shortcut) -> Vec<String> {
    let chosen = CHOSEN.with(|c| c.borrow().get(shortcut.id).cloned());
    chosen.as_deref().unwrap_or(shortcut.accels).split_whitespace().map(String::from).collect()
}

pub fn is_changed(shortcut: &Shortcut) -> bool {
    CHOSEN.with(|c| c.borrow().contains_key(shortcut.id)) || LEFT.with(|l| l.borrow().contains_key(shortcut.id))
}

/// Takes the kinds of pane chosen in gui.toml to have shortcuts' keys.
pub fn set_left(left: &BTreeMap<String, String>) {
    LEFT.with(|l| *l.borrow_mut() = left.clone());
}

/// The kinds of pane `shortcut`'s keys go to instead of Insulr.
pub fn left_to(shortcut: &Shortcut) -> Vec<String> {
    let chosen = LEFT.with(|l| l.borrow().get(shortcut.id).cloned());
    chosen.as_deref().unwrap_or(shortcut.left_to).split_whitespace().map(String::from).collect()
}

/// How an accelerator reads, such as "Ctrl+Shift+W".
pub fn accel_label(accel: &str) -> Option<String> {
    let (key, mods) = gtk::accelerator_parse(accel)?;
    Some(keys_label(key, mods))
}

// Translators: The key that opens a menu, often beside the right Ctrl.
const MENU: Text = pgettext_noop("a key's name", "Menu");

/// How `key` reads with `mods` held, in the user's language. GTK puts a
/// space for the underscore of a name such as Page_Up only where it has no
/// translation of it, and has none of Menu into any language.
pub fn keys_label(key: gdk::Key, mods: gdk::ModifierType) -> String {
    match key {
        gdk::Key::Menu => format!("{}{}", held_label(mods), MENU.get()),
        gdk::Key::underscore => gtk::accelerator_get_label(key, mods).into(),
        _ => gtk::accelerator_get_label(key, mods).replace('_', " "),
    }
}

/// How `mods` read before a key, such as "Ctrl+".
fn held_label(mods: gdk::ModifierType) -> String {
    gtk::accelerator_get_label(gdk::Key::A, mods).trim_end_matches('A').to_string()
}

/// What `shortcut` is found by as its keys are searched for: each of its
/// accelerators as it reads, and as it does in English.
pub fn searched(shortcut: &Shortcut) -> Vec<String> {
    let mut keys: Vec<String> =
        accels(shortcut).iter().flat_map(|accel| [accel_label(accel), english_label(accel)]).flatten().collect();
    keys.dedup();
    keys
}

/// How an accelerator reads in English, for what `insulr` prints: GTK names
/// the keys in the user's language.
pub fn english_label(accel: &str) -> Option<String> {
    let (key, mods) = gtk::accelerator_parse(accel)?;
    let held = [
        (gdk::ModifierType::SHIFT_MASK, "Shift"),
        (gdk::ModifierType::CONTROL_MASK, "Ctrl"),
        (gdk::ModifierType::ALT_MASK, "Alt"),
        (gdk::ModifierType::SUPER_MASK, "Super"),
        (gdk::ModifierType::HYPER_MASK, "Hyper"),
        (gdk::ModifierType::META_MASK, "Meta"),
    ];
    let mut said: Vec<String> =
        held.iter().filter(|(held, _)| mods.contains(*held)).map(|(_, name)| name.to_string()).collect();
    let name = key.name()?;
    said.push(match key.to_unicode() {
        Some(' ') => "Space".into(),
        Some('\\') => "Backslash".into(),
        Some(typed) if typed.is_control() => name.replace('_', " "),
        Some(typed) if name.starts_with("KP_") => format!("KP\u{2009}{typed}"),
        Some(typed) => typed.to_uppercase().to_string(),
        None => name.trim_start_matches("ISO_").replace('_', " "),
    });
    Some(said.join("+"))
}

/// How shortcut `id`'s first accelerator reads.
pub fn label(id: &str) -> Option<String> {
    accels(find(id)?).first().and_then(|a| accel_label(a))
}

/// The menu actions whose shortcuts aren't the window actions of the same
/// name: pane and terminal actions, and window actions that a shortcut
/// does by other means, with their shortcuts' ids. A target, when there
/// is one, follows the action's name after a colon.
const MENU_ACTIONS: &[(&str, &str)] = &[
    ("pane.close", "close-pane"),
    ("pane.maximize", "maximize-pane"),
    ("pane.maximize-row", "maximize-pane-row"),
    ("pane.maximize-column", "maximize-pane-column"),
    ("pane.equalize", "equalize-panes"),
    ("pane.edit-or-view", "edit-or-view"),
    ("pane.to-new-tab", "move-pane-to-new-tab"),
    ("pane.to-new-window", "move-pane-to-new-window"),
    ("pane.pop-out", "pop-out-pane"),
    ("pane.take-keys", "pane-takes-keys"),
    ("pane.keep-keys", "pane-keeps-keys"),
    ("pane.rename", "rename-pane"),
    ("term.copy", "copy"),
    ("term.paste", "paste"),
    ("term.paste-special", "paste-special"),
    ("term.find", "find"),
    ("term.copy-mode", "copy-mode"),
    ("term.type-secret", "type-secret"),
    ("term.save-output", "save-output"),
    ("term.copy-last-output", "copy-last-output"),
    ("term.copy-last-command", "copy-last-command"),
    ("term.read-only", "read-only"),
    ("term.watch-quiet", "watch-quiet"),
    ("term.report-usage", "report-usage"),
    ("term.reset", "terminal-reset"),
    ("term.reset-clear", "terminal-reset-clear"),
    ("win.rename-tab", "rename-tab"),
    ("win.new-child-tab", "new-child-tab"),
    ("win.new-sibling-tab", "new-sibling-tab"),
    ("win.equalize-tab", "equalize-panes"),
    ("win.rotate-tab", "rotate-tab"),
    ("win.rotate-tab-back", "rotate-tab-back"),
    ("pane.rotate-tab", "rotate-tab"),
    ("pane.rotate-tab-back", "rotate-tab-back"),
    ("term.search-web", "search-web"),
    ("term.log-output", "log-output"),
    ("term.timestamps", "timestamps"),
    ("term.allow-copy", "allow-copy"),
    ("win.new-tab:terminal", "new-terminal-tab"),
    ("win.new-tab:browser", "new-browser-tab"),
    ("win.new-tab:app", "new-app-tab"),
    ("win.new-tab:viewer", "new-viewer-tab"),
    ("win.new-tab:editor", "new-editor-tab"),
    ("win.new-tab:connection", "new-connection-tab"),
];

/// The first accelerator of the shortcut that does what menu action
/// `action` does with `target`: the one in `MENU_ACTIONS`, a window
/// action's own, or a pane action's, such as a browser pane's.
pub fn menu_accel(action: &str, target: Option<&str>) -> Option<String> {
    let named = match target {
        Some(target) => format!("{action}:{target}"),
        None => action.to_string(),
    };
    let shortcut = match MENU_ACTIONS.iter().find(|(a, _)| *a == named) {
        Some((_, id)) => find(id),
        None if target.is_some() => None,
        None => SHORTCUTS.iter().find(|s| match s.run {
            Run::Action(name) => action.strip_prefix("win.") == Some(name),
            Run::Pane(name) => !s.digits && name == action,
            Run::Window(_) => false,
        }),
    };
    accels(shortcut?).into_iter().next()
}

/// A copy of `model` whose items show the keys of the shortcuts that do
/// what they do, as those are now.
pub fn with_keys(model: &impl IsA<gio::MenuModel>) -> gio::Menu {
    let menu = gio::Menu::new();
    for i in 0..model.n_items() {
        let item = gio::MenuItem::from_model(model, i);
        let text = |name: &str| model.item_attribute_value(i, name, None).and_then(|v| v.get::<String>());
        if let Some(accel) = text("action").and_then(|action| menu_accel(&action, text("target").as_deref())) {
            item.set_attribute_value("accel", Some(&accel.to_variant()));
        }
        for link in ["section", "submenu"] {
            if let Some(inner) = model.item_link(i, link) {
                item.set_link(link, Some(&with_keys(&inner)));
            }
        }
        menu.append_item(&item);
    }
    menu
}

/// Shows, each time `popover` opens, the keys `keys` gives for an item's
/// text, where GTK shows an item's accelerator: for keys GTK can't show,
/// such as a split's held keys and then a kind's letter. Items that have
/// an accelerator keep it. A menu's items don't say what they do, only
/// what they say, so the text is what `keys` goes by.
pub fn show_chords(popover: &gtk::PopoverMenu, keys: impl Fn(&str) -> Option<String> + 'static) {
    popover.connect_map(move |popover| chords_in(popover.upcast_ref(), &keys));
}

/// The class of the labels `show_chords` adds.
const CHORD: &str = "chord";

fn chords_in(widget: &gtk::Widget, keys: &dyn Fn(&str) -> Option<String>) {
    let mut next = widget.first_child();
    while let Some(child) = next {
        next = child.next_sibling();
        match child.css_name() == "modelbutton" && child.find_property("text").is_some() {
            true => chord_of(&child, keys),
            false => chords_in(&child, keys),
        }
    }
}

/// Shows on menu item `button` the keys `keys` gives for its text, in a
/// label like the one GTK gives an accelerator, or takes that away.
fn chord_of(button: &gtk::Widget, keys: &dyn Fn(&str) -> Option<String>) {
    let labels = std::iter::successors(button.first_child(), |w| w.next_sibling())
        .filter(|w| w.css_name() == "accelerator")
        .collect::<Vec<_>>();
    let ours = labels.iter().find(|w| w.has_css_class(CHORD)).and_then(|w| w.downcast_ref::<gtk::Label>().cloned());
    let theirs = labels.iter().any(|w| !w.has_css_class(CHORD));
    let said = button.property::<Option<String>>("text").filter(|_| !theirs).and_then(|text| keys(&text));
    match (said, ours) {
        (Some(said), Some(label)) => label.set_label(&said),
        (Some(said), None) => {
            let label = glib::Object::builder::<gtk::Label>()
                .property("css-name", "accelerator")
                .property("label", said)
                .property("hexpand", true)
                .property("halign", gtk::Align::End)
                .property("css-classes", vec![CHORD.to_string()])
                .build();
            label.insert_before(button, None::<&gtk::Widget>);
            // The item doesn't know of it, and would go with it still there.
            let weak = label.downgrade();
            button.connect_destroy(move |_| {
                if let Some(label) = weak.upgrade() {
                    label.unparent();
                }
            });
        }
        (None, Some(label)) => label.unparent(),
        (None, None) => {}
    }
}

/// `tip`, for a tooltip, with the keys of shortcut `id` after it when it
/// has any.
pub fn hinted(tip: String, id: &str) -> String {
    match label(id) {
        Some(keys) => i18n::with_keys(&tip, &keys),
        None => tip,
    }
}

/// `hinted`, with the keys of the `n`th of shortcut `id`'s digits, such as
/// Alt+3.
pub fn digit_hinted(tip: String, id: &str, n: usize) -> String {
    let keys = find(id).and_then(|shortcut| accel_label(accels(shortcut).get(n.wrapping_sub(1))?));
    match keys {
        Some(keys) => i18n::with_keys(&tip, &keys),
        None => tip,
    }
}

/// What lists show for `shortcut`, in GTK accelerator syntax: the first
/// of a set of digits, every accelerator otherwise.
pub fn shown(shortcut: &Shortcut) -> Option<String> {
    let accels = accels(shortcut);
    let first = accels.first()?;
    if shortcut.digits {
        return Some(first.clone());
    }
    Some(distinct(accels).join(" "))
}

/// `accels` with each set of keys once: Shift+Tab is there twice, as each
/// key GTK may report.
pub fn distinct(accels: Vec<String>) -> Vec<String> {
    let mut distinct: Vec<String> = Vec::new();
    for accel in accels {
        if !distinct.iter().any(|d| same(d, &accel)) {
            distinct.push(accel);
        }
    }
    distinct
}

/// The accelerators `shortcut` has by default.
pub fn defaults(shortcut: &Shortcut) -> Vec<String> {
    shortcut.accels.split_whitespace().map(String::from).collect()
}

/// The accelerator a key press makes, as GTK matches it against shortcuts.
/// `None` for a lone modifier, and for keys that would get in the way of
/// typing without Ctrl, Alt or Super (function keys need none).
pub fn accel_of(event: &gdk::KeyEvent) -> Option<String> {
    if is_modifier(event) {
        return None;
    }
    let (key, mods) = event.match_()?;
    let mods = mods & gtk::accelerator_get_default_mod_mask();
    bindable(key, mods).then(|| gtk::accelerator_name(key, mods).to_string())
}

/// Whether `key`, pressed with `state`, is one of shortcut `id`'s keys: for
/// what handles them itself, such as a dialog, where window shortcuts
/// don't run.
pub fn pressed(id: &str, key: gdk::Key, state: gdk::ModifierType) -> bool {
    let Some(shortcut) = find(id) else { return false };
    let name = gtk::accelerator_name(key, state & gtk::accelerator_get_default_mod_mask());
    accels(shortcut).iter().any(|accel| same(accel, &name))
}

/// Whether the key pressed is a modifier, which some backends don't say.
pub fn is_modifier(event: &gdk::KeyEvent) -> bool {
    use gdk::Key as K;
    event.is_modifier()
        || matches!(
            event.keyval(),
            K::Control_L
                | K::Control_R
                | K::Shift_L
                | K::Shift_R
                | K::Alt_L
                | K::Alt_R
                | K::Meta_L
                | K::Meta_R
                | K::Super_L
                | K::Super_R
                | K::Hyper_L
                | K::Hyper_R
                | K::ISO_Level3_Shift
                | K::ISO_Level5_Shift
                | K::Caps_Lock
                | K::Num_Lock
        )
}

/// The modifier a modifier key gives.
pub fn modifier_of(key: gdk::Key) -> gdk::ModifierType {
    use gdk::ModifierType as M;
    match key {
        gdk::Key::Control_L | gdk::Key::Control_R => M::CONTROL_MASK,
        gdk::Key::Alt_L | gdk::Key::Alt_R | gdk::Key::Meta_L | gdk::Key::Meta_R => M::ALT_MASK | M::META_MASK,
        gdk::Key::Shift_L | gdk::Key::Shift_R => M::SHIFT_MASK,
        gdk::Key::Super_L | gdk::Key::Super_R => M::SUPER_MASK,
        gdk::Key::Hyper_L | gdk::Key::Hyper_R => M::HYPER_MASK,
        _ => M::empty(),
    }
}

/// The longest a key held down takes to repeat. One that hasn't for longer
/// was let go of where no window was told.
const REPEATS_WITHIN: Duration = Duration::from_secs(3);

/// The key pressed last, while it's held down.
#[derive(Clone, Copy)]
struct Held {
    /// Which key it is, whatever modifiers have it give.
    code: u32,
    /// When it was pressed, or repeated last.
    at: Instant,
    /// It has done all it's to do: see `spend_key`.
    spent: bool,
}

thread_local! {
    static HELD: Cell<Option<Held>> = const { Cell::new(None) };
}

/// Follows the keys pressed in `widget`, for `spend_key`: a window, or a
/// dialog, whose keys don't reach its window. One spent goes no further, to
/// the controllers `widget` had before either.
pub fn follow_keys(widget: &impl IsA<gtk::Widget>) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(|keys, _, code, _| {
        let event = keys.current_event().and_then(|e| e.downcast::<gdk::KeyEvent>().ok());
        // A modifier doesn't repeat, and WebKit gives those pressed for a
        // shortcut back after its key.
        match !event.as_ref().is_some_and(is_modifier) && holds(code, Instant::now()) {
            true => glib::Propagation::Stop,
            false => glib::Propagation::Proceed,
        }
    });
    keys.connect_key_released(|_, _, code, _| let_go(code));
    widget.add_controller(keys);
}

/// Notes that the key `code` was pressed, or repeated. Whether it's spent.
fn holds(code: u32, at: Instant) -> bool {
    let repeats = |held: &Held| held.code == code && at.duration_since(held.at) < REPEATS_WITHIN;
    let spent = HELD.get().filter(repeats).is_some_and(|held| held.spent);
    HELD.set(Some(Held { code, at, spent }));
    spent
}

fn let_go(code: u32) {
    HELD.set(HELD.get().filter(|held| held.code != code));
}

/// Has the key held down, if one is, do nothing more until it's let go of,
/// in any window: it asked something, which it mustn't answer as it
/// repeats, or closed what had the keyboard, and what has it now wasn't
/// what it was pressed for.
pub fn spend_key() {
    HELD.set(HELD.get().map(|held| Held { spent: true, ..held }));
}

/// Whether letting go of `key` lets go of an accelerator held down, `held`
/// with `mods`: of one of its modifiers, or without any, of `held` itself.
/// `state` is from before the release.
pub fn lets_go(key: gdk::Key, state: gdk::ModifierType, held: gdk::Key, mods: gdk::ModifierType) -> bool {
    if mods.is_empty() { key.to_lower() == held.to_lower() } else { !(state - modifier_of(key)).contains(mods) }
}

/// The digit a key press is, whatever modifiers are held with it, and on
/// layouts that have the digits on the shifted level, such as AZERTY.
pub fn digit_of(event: &gdk::KeyEvent) -> Option<usize> {
    use gdk::ModifierType as M;
    [Some(event.keyval()), key_with(event, M::empty()), key_with(event, M::SHIFT_MASK)]
        .into_iter()
        .flatten()
        .find_map(|key| key.to_unicode()?.to_digit(10))
        .map(|d| d as usize)
}

/// What the key pressed gives with `mods` held instead, on the same layout.
fn key_with(event: &gdk::KeyEvent, mods: gdk::ModifierType) -> Option<gdk::Key> {
    event.display()?.translate_key(event.keycode(), mods, event.layout() as i32).map(|(key, ..)| key)
}

/// The key that types `digit`, which the number pad's aren't.
fn digit_key(digit: usize) -> Option<gdk::Key> {
    gdk::Key::from_name(digit.to_string())
}

/// The digit on a key that takes Shift for it, as the digits of AZERTY do,
/// when it was pressed without: the key gave `pressed`, and gives `plain`
/// with nothing held and `shifted` with Shift. AltGr makes another
/// character of it. The number pad's digits don't count: with Num Lock off
/// its End gives 1 with Shift.
fn unshifted_digit(pressed: gdk::Key, plain: gdk::Key, shifted: gdk::Key) -> Option<usize> {
    let digit = |key: gdk::Key| (0..=9).find(|d| digit_key(*d) == Some(key));
    digit(shifted).filter(|_| pressed == plain && digit(plain).is_none())
}

/// The accelerator a digit key press makes, as digit 1 with the modifiers
/// held, Shift included. `accel_of` leaves Shift out where it turns the
/// digit into a symbol, as on most layouts.
pub fn digit_accel_of(event: &gdk::KeyEvent) -> Option<String> {
    digit_of(event)?;
    let mods = event.modifier_state() & gtk::accelerator_get_default_mod_mask();
    bindable(gdk::Key::_1, mods).then(|| gtk::accelerator_name(gdk::Key::_1, mods).to_string())
}

/// The shortcut a key press is by the digit on its key, and the position of
/// that among its accelerators, where GTK doesn't match it itself: with
/// Shift among the keys on layouts where Shift turns the digit into a
/// symbol, such as Ctrl+Shift+1 giving `!`, and without it on those that
/// take Shift for the digit, such as Alt+1 giving Alt+& on AZERTY. There, a
/// key that's another shortcut's as it is stays that one's: Ctrl+- zooms
/// out, though it's on the 6.
pub fn shifted_digit(event: &gdk::KeyEvent) -> Option<(&'static Shortcut, usize)> {
    let accel = by_digit(event)?;
    let found = SHORTCUTS.iter().find_map(|s| Some((s, accels(s).iter().position(|a| same(a, &accel))?)))?;
    let shifted = event.modifier_state().contains(gdk::ModifierType::SHIFT_MASK);
    (shifted || accel_of(event).is_none_or(|own| owner(&own, "").is_none())).then_some(found)
}

/// The accelerator a key press makes by the digit on its key, where that's
/// one GTK doesn't match (see `shifted_digit`).
fn by_digit(event: &gdk::KeyEvent) -> Option<String> {
    use gdk::ModifierType as M;
    let mods = event.modifier_state() & gtk::accelerator_get_default_mod_mask();
    let digit = match mods.contains(M::SHIFT_MASK) {
        true => digit_of(event)?,
        false if mods.is_empty() => return None,
        false => {
            // As GTK matches it, whatever Caps Lock makes of it.
            let (pressed, _) = event.match_()?;
            unshifted_digit(pressed, key_with(event, M::empty())?, key_with(event, M::SHIFT_MASK)?)?
        }
    };
    Some(gtk::accelerator_name(digit_key(digit)?, mods).to_string())
}

/// The other accelerator a key press is, beside the one chosen with it for
/// a shortcut, one with `digits` or not: by the digit on its key, or as
/// the key it gives. A shortcut that has that one would run in place of the
/// one chosen for, or lose its key to it. One with a digit that takes Shift
/// wouldn't, as its key has it without.
pub fn other_accel_of(event: &gdk::KeyEvent, digits: bool) -> Option<String> {
    let digit = by_digit(event)?;
    if digits { accel_of(event).filter(|accel| !accel.ends_with(|c: char| c.is_ascii_digit())) } else { Some(digit) }
}

fn bindable(key: gdk::Key, mods: gdk::ModifierType) -> bool {
    let commanding = gdk::ModifierType::CONTROL_MASK
        | gdk::ModifierType::ALT_MASK
        | gdk::ModifierType::SUPER_MASK
        | gdk::ModifierType::HYPER_MASK
        | gdk::ModifierType::META_MASK;
    let function = (gdk::Key::F1.into_glib()..=gdk::Key::F35.into_glib()).contains(&key.into_glib());
    mods.intersects(commanding) || function
}

/// The accelerators a newly chosen one stands for: with `digits`, its
/// modifiers with each digit; Shift+Tab also as the key GTK reports for it.
pub fn expand(accel: &str, digits: bool) -> Vec<String> {
    let (mods, key) = accel.rsplit_once('>').map_or(("", accel), |(mods, key)| (mods, key));
    let mods = if mods.is_empty() { String::new() } else { format!("{mods}>") };
    if digits {
        return (1..=9).map(|d| format!("{mods}{d}")).collect();
    }
    let mut out = vec![accel.to_string()];
    if mods.contains("<Shift>") {
        match key {
            "Tab" => out.push(format!("{mods}ISO_Left_Tab")),
            "ISO_Left_Tab" => out.push(format!("{mods}Tab")),
            _ => {}
        }
    }
    out
}

/// Whether `accel` is keys a line of text moves or deletes with: an arrow,
/// Home, End, Backspace or Delete, with nothing held but Ctrl and Shift.
pub fn edits_text(accel: &str) -> bool {
    use gdk::Key as K;
    let Some((key, mods)) = gtk::accelerator_parse(accel) else { return false };
    let held = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK;
    held.contains(mods)
        && matches!(
            key,
            K::Left
                | K::Right
                | K::Up
                | K::Down
                | K::Home
                | K::End
                | K::BackSpace
                | K::Delete
                | K::KP_Left
                | K::KP_Right
        )
}

/// Whether two accelerators are the same keys, however they're written.
pub fn same(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        gtk::accelerator_parse(s).map(|(key, mods)| {
            let key = if key == gdk::Key::ISO_Left_Tab { gdk::Key::Tab } else { key.to_lower() };
            (key, mods)
        })
    };
    norm(a).is_some_and(|a| Some(a) == norm(b))
}

/// The shortcut other than `except` that has `accel`.
pub fn owner(accel: &str, except: &str) -> Option<&'static Shortcut> {
    SHORTCUTS.iter().filter(|s| s.id != except).find(|s| accels(s).iter().any(|a| same(a, accel)))
}

/// The keys that do what a shortcut does after the prefix's (see
/// `window::prefix`), by default, by its id: each key's name in GDK,
/// separated by spaces, with any of Ctrl, Alt and Super before it as GTK
/// writes them, and Shift too before a key that types no character. A
/// shortcut with digits has the keys for 1, and 2 to 9 go with it.
const AFTER_PREFIX: &[(&str, &str)] = &[
    ("split-right", "v backslash"),
    ("split-down", "s minus"),
    ("split-auto", "Return"),
    ("focus-left", "h Left"),
    ("focus-right", "l Right"),
    ("focus-up", "k Up"),
    ("focus-down", "j Down"),
    ("move-pane-left", "H <Shift>Left"),
    ("move-pane-right", "L <Shift>Right"),
    ("move-pane-up", "K <Shift>Up"),
    ("move-pane-down", "J <Shift>Down"),
    ("next-pane", "o"),
    ("recent-pane", "semicolon"),
    ("close-pane", "x q"),
    ("maximize-pane", "z"),
    ("move-pane-to-new-tab", "exclam"),
    ("equalize-panes", "equal"),
    ("sync-input", "S"),
    ("new-terminal-tab", "c t"),
    ("next-tab", "n"),
    ("previous-tab", "p"),
    ("go-to-tab", "1"),
    ("rename-tab", "comma"),
    ("close-tab", "ampersand"),
    ("move-tab-left", "less"),
    ("move-tab-right", "greater"),
    ("previous-workspace", "parenleft"),
    ("next-workspace", "parenright"),
    ("previous-profile", "braceleft"),
    ("next-profile", "braceright"),
    ("sidebar", "b"),
    ("hide-tab-sidebar", "B"),
    ("fullscreen", "f"),
    ("go-to", "g w"),
    ("copy-mode", "bracketleft"),
    ("paste", "bracketright"),
    ("find", "slash"),
    ("palette", "colon"),
    ("shortcuts", "question"),
];

/// Takes the keys after the prefix chosen in gui.toml.
pub fn set_after_prefix(chosen: &BTreeMap<String, String>) {
    AFTER_CHOSEN.with(|c| *c.borrow_mut() = chosen.clone());
}

/// The keys after the prefix that do what `shortcut` does, as they are
/// now: for one with digits, each digit's in turn.
pub fn after_prefix(shortcut: &Shortcut) -> Vec<String> {
    let chosen = AFTER_CHOSEN.with(|c| c.borrow().get(shortcut.id).cloned());
    let keys = chosen.as_deref().unwrap_or_else(|| after_prefix_default(shortcut));
    match shortcut.digits {
        true => keys.split_whitespace().next().map(|first| expand(first, true)).unwrap_or_default(),
        false => keys.split_whitespace().map(String::from).collect(),
    }
}

/// The keys after the prefix that `shortcut` has by default.
pub fn after_prefix_default(shortcut: &Shortcut) -> &'static str {
    AFTER_PREFIX.iter().find(|(id, _)| *id == shortcut.id).map_or("", |(_, keys)| keys)
}

pub fn after_prefix_changed(shortcut: &Shortcut) -> bool {
    AFTER_CHOSEN.with(|c| c.borrow().contains_key(shortcut.id))
}

/// Whether a shortcut can have keys after the prefix: a window's, as the
/// prefix is.
pub fn takes_prefix(shortcut: &Shortcut) -> bool {
    shortcut.leavable() && shortcut.id != crate::window::PREFIX
}

/// A key after the prefix, pressed: its key, with the modifiers that tell
/// it from another. Shift does where the key types no character, and
/// otherwise is in the key itself, as % is Shift+5.
fn key_of(key: gdk::Key, state: gdk::ModifierType) -> (gdk::Key, gdk::ModifierType) {
    use gdk::ModifierType as M;
    let mut mods = state & (M::SHIFT_MASK | M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK);
    if key.to_unicode().is_some_and(|c| !c.is_control()) {
        mods.remove(M::SHIFT_MASK);
    }
    (key, mods)
}

/// A key after the prefix as gui.toml has it (see `AFTER_PREFIX`).
fn parse_after(keys: &str) -> Option<(gdk::Key, gdk::ModifierType)> {
    use gdk::ModifierType as M;
    let (mods, name) = keys.rsplit_once('>').map_or(("", keys), |(mods, name)| (mods, name));
    let key = gdk::Key::from_name(name)?;
    let mut held = M::empty();
    for m in mods.split(['<', '>']).filter(|m| !m.is_empty()) {
        held |= match m.to_lowercase().as_str() {
            "shift" => M::SHIFT_MASK,
            "control" | "ctrl" | "primary" => M::CONTROL_MASK,
            "alt" => M::ALT_MASK,
            "super" => M::SUPER_MASK,
            _ => return None,
        };
    }
    Some(key_of(key, held))
}

/// What gui.toml has for `key` pressed with `state` after the prefix, or
/// `None` for a lone modifier.
pub fn after_prefix_of(event: &gdk::KeyEvent) -> Option<String> {
    if is_modifier(event) {
        return None;
    }
    let (key, mods) = key_of(event.keyval(), event.modifier_state());
    let name = key.name()?;
    let mods = gtk::accelerator_name(gdk::Key::a, mods);
    Some(format!("{}{name}", mods.trim_end_matches('a')))
}

/// How a key after the prefix reads: the character it types, as it types
/// it, or its name.
pub fn after_prefix_label(keys: &str) -> String {
    let Some((key, mods)) = parse_after(keys) else { return keys.to_string() };
    let typed = key.to_unicode().filter(|c| !c.is_control() && !c.is_whitespace());
    match typed {
        Some(c) if mods.is_empty() => c.to_string(),
        // Its modifiers as GTK labels them, as in Ctrl+A, before it.
        Some(c) => format!("{}{c}", held_label(mods)),
        None => keys_label(key, mods),
    }
}

/// How `shortcut`'s keys after the prefix read, each: for one with digits,
/// the first of them to 9.
pub fn after_prefix_shown(shortcut: &Shortcut) -> Vec<String> {
    let keys = after_prefix(shortcut);
    match shortcut.digits {
        true => keys.first().map(|first| format!("{}–9", after_prefix_label(first))).into_iter().collect(),
        false => keys.iter().map(|k| after_prefix_label(k)).collect(),
    }
}

/// Keycaps for keys after the prefix as they read, each in its own.
pub fn after_prefix_caps(shown: &[String]) -> gtk::Box {
    let caps = gtk::Box::builder().spacing(4).valign(gtk::Align::Center).build();
    fill_caps(&caps, shown);
    caps
}

/// Puts `shown` in `caps`, in place of what was there.
pub fn fill_caps(caps: &gtk::Box, shown: &[String]) {
    while let Some(child) = caps.first_child() {
        caps.remove(&child);
    }
    for key in shown {
        caps.append(&gtk::Label::builder().label(key).css_classes(["keycap"]).build());
    }
}

/// Whether two keys after the prefix are the same, however they're written.
pub fn same_after(a: &str, b: &str) -> bool {
    parse_after(a).is_some_and(|a| Some(a) == parse_after(b))
}

/// The shortcut other than `except` that has `keys` after the prefix.
pub fn after_prefix_owner(keys: &str, except: &str) -> Option<&'static Shortcut> {
    SHORTCUTS
        .iter()
        .filter(|s| s.id != except && takes_prefix(s))
        .find(|s| after_prefix(s).iter().any(|k| same_after(k, keys)))
}

/// The shortcut `key` pressed with `state` after the prefix runs, and for
/// one with digits, the digit's position. Ctrl or Alt still held from the
/// prefix's own keys count only where a key needs them.
pub fn after_prefix_runs(key: gdk::Key, state: gdk::ModifierType) -> Option<(&'static Shortcut, usize)> {
    let (key, mods) = key_of(key, state);
    let find = |mods: gdk::ModifierType| {
        SHORTCUTS.iter().filter(|s| takes_prefix(s)).find_map(|s| {
            let keys = after_prefix(s);
            let at = keys.iter().position(|k| parse_after(k) == Some((key, mods)))?;
            // Only a digit says which; any other runs as its first keys do.
            Some((s, if s.digits { at } else { 0 }))
        })
    };
    find(mods).or_else(|| find(mods & gdk::ModifierType::SHIFT_MASK))
}

glib::wrapper! {
    /// Keycaps for accelerators in GTK's syntax, as `shown` gives them:
    /// libadwaita's shortcut label from libadwaita 1.8, else GTK's, which
    /// has the same properties. The type is looked up at run time, so one
    /// build runs with Debian 13's libadwaita 1.7 and with later ones.
    pub struct Keycaps(Object<gtk::ffi::GtkWidget, gtk::ffi::GtkWidgetClass>)
        @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;

    match fn {
        type_ => || keycaps_type(),
    }
}

impl Keycaps {
    pub fn new(accelerator: &str) -> Keycaps {
        let caps: Keycaps = glib::Object::builder().property("accelerator", accelerator).build();
        caps.name_keys(accelerator);
        caps
    }

    pub fn set_accelerator(&self, accelerator: &str) {
        self.set_property("accelerator", accelerator);
        self.name_keys(accelerator);
    }

    /// Has the keycaps and what a screen reader is told of them name the keys
    /// of `accelerator` as `keys_label` does. A range of keys has none that
    /// GTK names otherwise.
    fn name_keys(&self, accelerator: &str) {
        space_names(self.upcast_ref());
        let told: Option<Vec<String>> = accelerator.split(' ').map(accel_label).collect();
        if let Some(told) = told {
            self.update_property(&[gtk::accessible::Property::Label(&told.join(" "))]);
        }
    }

    /// What shows while there's no accelerator.
    pub fn set_disabled_text(&self, text: &str) {
        self.set_property("disabled-text", text);
        space_names(self.upcast_ref());
    }
}

/// Writes the names of the keys in `caps` as `keys_label` has them: both
/// labels leave the underscore in Page_Up, and Menu in English, each time a
/// property of theirs changes and they make their keycaps again.
fn space_names(caps: &gtk::Widget) {
    let mut next = caps.first_child();
    while let Some(child) = next {
        next = child.next_sibling();
        match child.downcast_ref::<gtk::Label>().filter(|label| label.has_css_class("keycap")) {
            Some(cap) => {
                if let Some(name) = renamed(&cap.label()) {
                    cap.set_label(&name);
                }
            }
            None => space_names(&child),
        }
    }
}

/// What key name `name` is to read instead, if it isn't right: with spaces,
/// but for the key that types an underscore, or in the user's language.
fn renamed(name: &str) -> Option<String> {
    match name {
        "Menu" => Some(MENU.get()),
        "_" => None,
        _ => name.contains('_').then(|| name.replace('_', " ")),
    }
}

fn keycaps_type() -> glib::ffi::GType {
    static TYPE: OnceLock<glib::ffi::GType> = OnceLock::new();
    *TYPE.get_or_init(|| {
        // SAFETY: only looks the name up among the libraries there are.
        let adw = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"adw_shortcut_label_get_type".as_ptr()) };
        if adw.is_null() {
            // SAFETY: takes nothing, and registers the type if it isn't yet.
            return unsafe { gtk::ffi::gtk_shortcut_label_get_type() };
        }
        // SAFETY: what libadwaita declares that name as, as every type's.
        let get_type: unsafe extern "C" fn() -> glib::ffi::GType = unsafe { std::mem::transmute(adw) };
        // SAFETY: as GTK's above.
        unsafe { get_type() }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_labels() {
        crate::closed::alone("shortcuts::tests::english_labels", || {
            if !crate::closed::started() {
                return;
            }
            for (accel, label) in [
                ("<Control><Shift>w", "Shift+Ctrl+W"),
                ("<Super>space", "Super+Space"),
                ("<Alt>backslash", "Alt+Backslash"),
                ("<Control>Page_Up", "Ctrl+Page Up"),
                ("<Control><Shift>ISO_Left_Tab", "Shift+Ctrl+Left Tab"),
                ("<Alt>Return", "Alt+Return"),
                ("<Alt>odiaeresis", "Alt+Ö"),
                ("<Control>KP_1", "Ctrl+KP\u{2009}1"),
                ("F5", "F5"),
                ("<Control>underscore", "Ctrl+_"),
                ("<Shift>Menu", "Shift+Menu"),
            ] {
                assert_eq!(english_label(accel).as_deref(), Some(label));
                // The tests run in English, where GTK says the same.
                assert_eq!(accel_label(accel).as_deref(), Some(label));
            }
        });
    }

    #[test]
    fn ids_are_unique() {
        for (i, s) in SHORTCUTS.iter().enumerate() {
            assert!(!SHORTCUTS[..i].iter().any(|o| o.id == s.id), "{} twice", s.id);
            assert!(!s.digits || [0, 9].contains(&s.accels.split_whitespace().count()), "{}", s.id);
        }
    }

    #[test]
    fn a_spent_key_does_nothing_until_its_let_go_of() {
        let (w, x) = (25, 53);
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        // It repeats for what it was pressed for.
        assert!(!holds(w, start));
        assert!(!holds(w, after(500)));
        spend_key();
        assert!(holds(w, after(530)));
        assert!(holds(w, after(560)));
        let_go(w);
        assert!(!holds(w, after(600)));
        // Another key takes over from it.
        spend_key();
        assert!(!holds(x, after(700)));
        assert!(!holds(w, after(800)));
        // Let go of where no window was told.
        spend_key();
        assert!(!holds(w, after(800) + REPEATS_WITHIN));
        let_go(w);
        // With none held, there's none to spend.
        spend_key();
        assert!(!holds(w, after(9000)));
    }

    #[test]
    fn defaults_differ() {
        let window = |s: &Shortcut| matches!(s.run, Run::Window(_) | Run::Action(_));
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for s in SHORTCUTS {
            for accel in s.accels.split_whitespace() {
                // A pane's own keys only reach it when the window's don't
                // take them.
                let clash = seen
                    .iter()
                    .find(|(a, id)| a.eq_ignore_ascii_case(accel) && (window(s) || find(id).is_some_and(window)));
                assert!(clash.is_none(), "{accel}: {} and {}", s.id, clash.map_or("", |c| c.1));
                seen.push((accel, s.id));
            }
        }
    }

    #[test]
    fn shortcuts_after_the_page_are_a_browsers_or_a_viewers() {
        for id in AFTER_PAGE {
            let action = find(id).map(|s| s.run);
            let has_page = |a: &str| a.starts_with("browser.") || a.starts_with("viewer.");
            assert!(matches!(action, Some(Run::Pane(a)) if has_page(a)), "{id}");
        }
    }

    #[test]
    fn chosen_keys_expand() {
        let digits = expand("<Control><Alt>5", true);
        assert_eq!(digits.len(), 9);
        assert_eq!(digits[0], "<Control><Alt>1");
        assert_eq!(digits[8], "<Control><Alt>9");
        assert_eq!(expand("F5", true)[1], "2");
        assert_eq!(expand("<Shift><Control>Tab", false), ["<Shift><Control>Tab", "<Shift><Control>ISO_Left_Tab"]);
        assert_eq!(
            expand("<Shift><Control>ISO_Left_Tab", false),
            ["<Shift><Control>ISO_Left_Tab", "<Shift><Control>Tab"]
        );
        assert_eq!(expand("<Control>Tab", false), ["<Control>Tab"]);
        assert_eq!(expand("<Control>k", false), ["<Control>k"]);
    }

    #[test]
    fn keys_after_the_prefix_are_each_once() {
        use gdk::ModifierType as M;
        let mut seen = Vec::new();
        for (id, keys) in AFTER_PREFIX {
            let shortcut = find(id).unwrap_or_else(|| panic!("{id}"));
            assert!(takes_prefix(shortcut), "{id}");
            for k in keys.split_whitespace() {
                let parsed = parse_after(k).unwrap_or_else(|| panic!("{k}"));
                assert!(!seen.contains(&parsed), "{k} twice");
                seen.push(parsed);
            }
        }
        // Shift is in a character it types, and counts for a key that
        // types none.
        assert_eq!(parse_after("<Shift>H"), Some((gdk::Key::H, M::empty())));
        assert_eq!(parse_after("<Shift>Left"), Some((gdk::Key::Left, M::SHIFT_MASK)));
        assert_eq!(parse_after("<Control>n"), Some((gdk::Key::n, M::CONTROL_MASK)));
        assert!(same_after("<Shift>percent", "percent"));
        assert_eq!(parse_after("nonsense"), None);
    }

    #[test]
    fn digits_that_take_shift_are_found_without_it() {
        use gdk::Key as K;
        // AZERTY's 1, 2 and 0.
        assert_eq!(unshifted_digit(K::ampersand, K::ampersand, K::_1), Some(1));
        assert_eq!(unshifted_digit(K::eacute, K::eacute, K::_2), Some(2));
        assert_eq!(unshifted_digit(K::agrave, K::agrave, K::_0), Some(0));
        // Its 2 with AltGr, and the number pad's End and 1.
        assert_eq!(unshifted_digit(K::asciitilde, K::eacute, K::_2), None);
        assert_eq!(unshifted_digit(K::KP_End, K::KP_End, K::KP_1), None);
        assert_eq!(unshifted_digit(K::KP_1, K::KP_End, K::KP_1), None);
        // QWERTY's 1, and a letter.
        assert_eq!(unshifted_digit(K::_1, K::_1, K::exclam), None);
        assert_eq!(unshifted_digit(K::a, K::a, K::A), None);
    }

    #[test]
    fn key_names_have_spaces() {
        assert_eq!(renamed("Page_Up").as_deref(), Some("Page Up"));
        assert_eq!(renamed("KP_Page_Down").as_deref(), Some("KP Page Down"));
        assert_eq!(renamed("Ctrl"), None);
        assert_eq!(renamed("_"), None);
    }

    #[test]
    fn typing_keys_need_a_modifier() {
        use gdk::ModifierType as M;
        assert!(!bindable(gdk::Key::a, M::empty()));
        assert!(!bindable(gdk::Key::A, M::SHIFT_MASK));
        assert!(!bindable(gdk::Key::Tab, M::empty()));
        assert!(bindable(gdk::Key::a, M::CONTROL_MASK));
        assert!(bindable(gdk::Key::F11, M::empty()));
        assert!(bindable(gdk::Key::Right, M::ALT_MASK));
    }
}
