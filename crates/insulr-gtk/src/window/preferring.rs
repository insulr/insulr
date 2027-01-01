//! The palette's preferences: for each preference that's on or off, or
//! one of a few choices, a row for each value it can be changed to, called
//! as Preferences calls it. Picked, it asks first, unless told not to ask
//! again, and then changes it as `insulr preferences set` does, so the
//! windows show it at once and it's saved, Insulr's own for every profile
//! and the profile's for the window's.

use std::rc::Rc;

use adw::prelude::*;
use serde_json::Value;

use super::App;
use super::manage::{app_settings, at, profile_settings, profile_values};
use crate::cli::SettingsVerb;
use crate::i18n::{self, Text, gettext, gettext_noop, pgettext, pgettext_noop};
use crate::settings::{
    Animations, Arrangement, Bell, BorderMotion, BrowserTabs, Choice, CursorBlink, CursorShape, EvenPanes, FileLinks,
    InUse, MarkdownRenderer, OutputMark, PaneHeaders, PasteCheck, PeekEscape, ProgramBackground, ProgramNotifications,
    QueueCount, SearchEngine, StackTabs, SyncScope, Theme,
};
use crate::{dialogs, palette};

/// Whose a preference is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Whose {
    /// Insulr's, which every profile shares (`insulr preferences --app`).
    Insulr,
    /// The profile's of the window the palette is in.
    Profile,
}

/// A preference's choices, each its name in gui.toml and what Preferences
/// calls it.
type Choices = fn() -> Vec<(&'static str, Text)>;

/// A preference the palette changes.
struct Quick {
    /// Its key, as `insulr preferences` takes it.
    key: &'static str,
    /// What Preferences calls it, with where it is when that alone isn't
    /// clear.
    title: Text,
    whose: Whose,
    /// What it can be: on or off, or one of these.
    choices: Option<Choices>,
    /// Whether it's offered here, as Preferences doesn't offer some
    /// without what they need.
    offered: fn() -> bool,
}

const fn switch(key: &'static str, title: Text) -> Quick {
    Quick { key, title, whose: Whose::Profile, choices: None, offered: always }
}

const fn choice<T: Choice>(key: &'static str, title: Text) -> Quick {
    Quick { key, title, whose: Whose::Profile, choices: Some(choices::<T>), offered: always }
}

const fn insulrs(quick: Quick) -> Quick {
    Quick { whose: Whose::Insulr, ..quick }
}

const fn only_if(quick: Quick, offered: fn() -> bool) -> Quick {
    Quick { offered, ..quick }
}

fn always() -> bool {
    true
}

fn choices<T: Choice>() -> Vec<(&'static str, Text)> {
    T::ALL.iter().map(|c| (c.name(), c.text())).collect()
}

fn themes() -> Vec<(&'static str, Text)> {
    Theme::ALL.iter().map(|t| (t.name(), t.text())).collect()
}

/// Search engines but Other, whose address is typed in Preferences.
fn search_engines() -> Vec<(&'static str, Text)> {
    choices::<SearchEngine>().into_iter().filter(|(name, _)| *name != SearchEngine::Custom.name()).collect()
}

fn sixel() -> bool {
    crate::terminal::draws_sixel()
}

fn desktop_blurs() -> bool {
    crate::look::desktop_blurs()
}

fn desktop_key() -> bool {
    crate::hotkey::available()
}

fn satellite() -> bool {
    gtk::glib::find_program_in_path("xwayland-satellite").is_some()
}

/// The preferences the palette changes, in the order Preferences has them.
/// Those of the window's layout that its shortcuts change already are left
/// to those.
const QUICK: &[Quick] = &[
    insulrs(switch("ask_before_quit", gettext_noop("Ask before quitting"))),
    insulrs(switch("ask_before_palette_changes", gettext_noop("Ask before changing a preference"))),
    insulrs(switch("shell_search", gettext_noop("Find panes and workspaces in the Activities overview"))),
    insulrs(switch("icon_count", gettext_noop("Count panes that need attention on Insulr's icon"))),
    insulrs(switch("tray_icon", gettext_noop("Show Insulr in the tray"))),
    only_if(
        insulrs(switch("show_hide_key", gettext_noop("Show or hide Insulr from anywhere on the desktop"))),
        desktop_key,
    ),
    // Translators: Escape is a key: the setting is what it does.
    insulrs(choice::<PeekEscape>("peek_escape", gettext_noop("In a peek or preview, Escape"))),
    Quick { choices: Some(themes), ..switch("theme", pgettext_noop("a setting", "Style")) },
    choice::<Animations>("animations", gettext_noop("Animations")),
    switch("keep_panes", gettext_noop("Keep panes when Insulr closes")),
    switch("end_leftovers", gettext_noop("End what's left when a terminal closes")),
    switch("layout.sidebar_brand", gettext_noop("Insulr's name and logo in the sidebar")),
    choice::<Arrangement>("layout.arrangement", gettext_noop("Arrangement of new tabs")),
    switch("layout.edge_marks", gettext_noop("Edge markers where more columns are off-screen")),
    switch("layout.wheel_by_column", gettext_noop("Wheel scrolls by column")),
    switch("layout.sideways_scroll", gettext_noop("Scroll sideways without Alt")),
    choice::<PaneHeaders>("layout.pane_headers", gettext_noop("Pane headers")),
    choice::<StackTabs>("layout.stack_tabs", gettext_noop("Stack tabs")),
    choice::<EvenPanes>("layout.even_panes", gettext_noop("Even out panes")),
    only_if(switch("layout.blur_behind", gettext_noop("Blur behind the window")), desktop_blurs),
    switch("layout.blur_dialogs", gettext_noop("Blur behind dialogs")),
    choice::<BorderMotion>("layout.border_motion", gettext_noop("Border as the focus moves")),
    switch("layout.animate_panes", gettext_noop("Panes glide")),
    switch("layout.animate_stacks", gettext_noop("Stacks slide")),
    switch("login_shells", gettext_noop("Login shells")),
    switch("shell_integration", gettext_noop("Shell integration")),
    choice::<ProgramBackground>("terminal_program_background", gettext_noop("Program background")),
    choice::<CursorShape>("terminal_cursor", gettext_noop("Cursor shape")),
    choice::<CursorBlink>("terminal_cursor_blink", gettext_noop("Cursor blinking")),
    choice::<Bell>("terminal_bell", pgettext_noop("a terminal", "Bell")),
    only_if(switch("terminal_sixel", gettext_noop("SIXEL images")), sixel),
    choice::<PasteCheck>("paste_check", gettext_noop("Ask before pasting")),
    choice::<FileLinks>("connection_file_links", gettext_noop("File links in connection panes")),
    switch("reconnect_dropped", gettext_noop("Reconnect dropped connections")),
    switch("paste_strip_prompt", gettext_noop("Strip $ and # prompts")),
    switch("paste_strip_trailing", gettext_noop("Trim trailing whitespace")),
    switch("secret_enter", gettext_noop("Press Enter after a secret")),
    switch("terminal_copy", gettext_noop("Let programs copy to the clipboard")),
    switch("terminal_focus_click", gettext_noop("Pass on the click that activates a pane")),
    choice::<SyncScope>("sync_scope", gettext_noop("Synchronize Input reaches")),
    switch("agents.enabled", gettext_noop("Read agent status")),
    switch("agents.said_while_working", gettext_noop("Agents' messages while working")),
    switch("notify_command_done", gettext_noop("Notify when a command finishes")),
    switch("notify_bell", gettext_noop("Notify when a program rings the bell")),
    choice::<ProgramNotifications>("notifications.programs", gettext_noop("Programs' own notifications")),
    switch("queue.new_output", gettext_noop("New output joins the queue")),
    choice::<OutputMark>("terminal_mark", gettext_noop("Mark new output")),
    choice::<QueueCount>("queue.count", gettext_noop("The queue beside the header bar's bell")),
    choice::<InUse>("notifications.in_use", gettext_noop("Notifications while Insulr is in use")),
    switch("notifications.under_workspace", gettext_noop("Latest unread under workspace names")),
    switch("notifications.keep", gettext_noop("Keep notifications after closing")),
    switch("browse_in_workspace", gettext_noop("Workspace terminals open pages in the workspace's browser")),
    switch("xdg_open_in_workspace", gettext_noop("Workspace terminals have Insulr's xdg-open")),
    switch("browse_through_connection", gettext_noop("Browse through a workspace's connection")),
    Quick { choices: Some(search_engines), ..switch("search_engine", gettext_noop("Search engine")) },
    choice::<BrowserTabs>("browser_tabs", gettext_noop("Built-in browser's tabs")),
    choice::<MarkdownRenderer>("markdown_renderer", gettext_noop("Markdown renderer")),
    switch("viewer_full_width", gettext_noop("Full width in the viewer")),
    switch("viewer_wrap_lines", gettext_noop("Wrap long lines in the viewer")),
    switch("viewer_smooth_scrolling", gettext_noop("Smooth scrolling in the viewer")),
    switch("edit_in_workspace", gettext_noop("Workspace terminals edit files in an editor pane")),
    switch("programs_in_panes", gettext_noop("Terminals show the programs they start in panes")),
    switch("programs_clipboard", gettext_noop("Programs from terminals use the clipboard without a window")),
    switch("programs_take_shortcuts", gettext_noop("Programs can take Insulr's shortcuts")),
    switch("stack_new_windows", gettext_noop("New windows stack on their program's pane")),
    only_if(switch("x11_in_panes", gettext_noop("X11 programs run in panes")), satellite),
];

/// What the palette calls the row that sets `quick` to the value `label`
/// names.
fn title(quick: &Quick, label: Text) -> String {
    i18n::labeled(&quick.title.get(), &label.get())
}

/// The values `quick` can be changed to from `now`, each as `insulr
/// preferences set` takes it and as the palette says it.
fn changes(quick: &Quick, now: &Value) -> Vec<(String, Text)> {
    match quick.choices {
        None => match now.as_bool() {
            Some(on) => vec![((!on).to_string(), if on { OFF } else { ON })],
            None => Vec::new(),
        },
        Some(choices) => choices()
            .into_iter()
            .filter(|(name, _)| now.as_str() != Some(*name))
            .map(|(name, label)| (name.to_string(), label))
            .collect(),
    }
}

const ON: Text = pgettext_noop("a setting", "On");
const OFF: Text = pgettext_noop("a setting", "Off");

/// The palette's rows for preferences that take more than a choice, and
/// what Preferences search for to show them.
const FOUND: &[(Text, Text)] = &[
    (
        gettext_noop("Terminal font…"),
        // Translators: Looked for in the titles of the rows and groups in
        // Preferences, so use the words that those have.
        pgettext_noop("a search in Preferences", "font"),
    ),
    (
        gettext_noop("Interface font…"),
        // Translators: Looked for in the titles of the rows and groups in
        // Preferences, so use the words that those have.
        pgettext_noop("a search in Preferences", "interface font"),
    ),
    (
        gettext_noop("Terminal color scheme…"),
        // Translators: Looked for in the titles of the rows and groups in
        // Preferences, so use the words that those have.
        pgettext_noop("a search in Preferences", "color scheme"),
    ),
    (
        gettext_noop("Terminal scrollback…"),
        // Translators: Looked for in the titles of the rows and groups in
        // Preferences, so use the words that those have.
        pgettext_noop("a search in Preferences", "scrollback"),
    ),
    (
        gettext_noop("Background image…"),
        // Translators: Looked for in the titles of the rows and groups in
        // Preferences, so use the words that those have.
        pgettext_noop("a search in Preferences", "background image"),
    ),
];

impl App {
    /// The palette's rows that change preferences.
    pub(super) fn preference_items(self: &Rc<Self>) -> Vec<palette::Item> {
        let profile = self.profile_id();
        let Ok(mine) = profile_values(&self.profile(&profile)) else { return Vec::new() };
        let Ok(insulrs) = serde_json::to_value(&*self.shared.settings.borrow()) else { return Vec::new() };
        let several = self.status.borrow().profiles.len() > 1;
        let profile_name = self.status.borrow().profile_name(&profile).to_string();
        let profile_group = match several {
            true => gettext!("Preferences of {profile_name}", profile_name),
            false => gettext("Preferences"),
        };
        let mut items = Vec::new();
        for quick in QUICK.iter().filter(|q| (q.offered)()) {
            let (values, group) = match quick.whose {
                Whose::Insulr => (&insulrs, gettext("Preferences")),
                Whose::Profile => (&mine, profile_group.clone()),
            };
            let Some(now) = at(values, quick.key) else { continue };
            // Whose it is, when that isn't plain.
            let whose = match quick.whose {
                Whose::Insulr if several => Some(gettext("For every profile.")),
                Whose::Profile if several => Some(gettext!("For the profile {profile_name}.", profile_name)),
                _ => None,
            };
            for (value, label) in changes(quick, now) {
                let change = Rc::new(Change {
                    key: quick.key,
                    value,
                    whose: quick.whose,
                    profile: profile.clone(),
                    said: [Some(title(quick, label)), whose.clone()]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join("\n"),
                });
                items.push(palette::Item {
                    title: title(quick, label),
                    group: group.clone(),
                    keys: None,
                    shortcut: None,
                    preview: None,
                    pane: None,
                    run: Box::new(move |app| app.change_preference(change.clone())),
                });
            }
        }
        // Those that take more than a choice open where they're set.
        let found = FOUND.iter().map(|&(title, query)| {
            (title, Box::new(move |app: &Rc<App>| dialogs::preferences_finding(app, &query.get())) as palette::Run)
        });
        let profile_look =
            (gettext_noop("Profile color, accent, and icon…"), Box::new(dialogs::edit_profile) as palette::Run);
        for (title, run) in found.chain([profile_look]) {
            items.push(palette::Item {
                title: title.get(),
                group: profile_group.clone(),
                keys: None,
                shortcut: None,
                preview: None,
                pane: None,
                run,
            });
        }
        items
    }

    /// Makes `change`, once asked whether to, unless asking was turned off.
    fn change_preference(self: &Rc<Self>, change: Rc<Change>) {
        if !self.asks_before_palette_changes() {
            change.make(self);
            return;
        }
        let dialog = adw::AlertDialog::new(Some(&gettext("Change a preference?")), Some(&change.said));
        let again = gtk::CheckButton::builder().label(gettext("Don't ask again")).halign(gtk::Align::Center).build();
        dialog.set_extra_child(Some(&again));
        dialog.add_responses(&[("cancel", &gettext("Cancel")), ("change", &pgettext("an action", "Change"))]);
        dialog.set_response_appearance("change", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("change"));
        dialog.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        dialogs::choose(&dialog, Some(&self.window_in_use()), move |response| {
            let Some(app) = weak.upgrade() else { return };
            if response != "change" {
                return;
            }
            if again.is_active() {
                app.set_ask_before_palette_changes(false);
            }
            change.make(&app);
        });
    }
}

/// A preference a palette row changes, and what to.
struct Change {
    key: &'static str,
    /// As `insulr preferences set` takes it.
    value: String,
    whose: Whose,
    /// The profile whose preference it is, when it's a profile's.
    profile: String,
    /// What it changes to, as the question says it.
    said: String,
}

impl Change {
    fn make(&self, app: &Rc<App>) {
        let verb = SettingsVerb::Set(self.key.to_string(), self.value.clone());
        let result = match self.whose {
            Whose::Insulr => app_settings(app, verb),
            Whose::Profile => profile_settings(app, &self.profile, verb),
        };
        if let Err(e) = result {
            app.toast(&e.shown);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{Settings, WindowSettings};

    /// Each is a preference of its kind, which `insulr preferences` reaches,
    /// and called as Preferences calls it.
    #[test]
    fn the_palettes_preferences_are_preferences() {
        let profile = serde_json::to_value(Settings::default()).unwrap();
        let insulrs = serde_json::to_value(WindowSettings::default()).unwrap();
        let dialogs = include_str!("../dialogs.rs");
        for quick in QUICK {
            let values = if quick.whose == Whose::Insulr { &insulrs } else { &profile };
            let now = at(values, quick.key).unwrap_or_else(|| panic!("{} isn't a preference", quick.key));
            match quick.choices {
                None => assert!(now.is_boolean(), "{} isn't on or off", quick.key),
                Some(choices) => {
                    let names: Vec<&str> = choices().iter().map(|(name, _)| *name).collect();
                    assert!(names.contains(&now.as_str().unwrap_or_default()), "{} has no {now}", quick.key);
                }
            }
            if quick.whose == Whose::Insulr {
                assert!(super::super::manage::APP_KEYS.contains(&quick.key), "{}", quick.key);
            }
            // Called as its row is, or as below.
            let title = quick.title.english();
            let row = WRITTEN.iter().find(|(written, _)| *written == title).map_or(title, |(_, row)| *row);
            assert!(dialogs.contains(&format!("\"{row}\"")), "Preferences has no row {row:?}");
        }
    }

    /// The titles that say more than their rows', which say it by where
    /// they are, and those rows' titles.
    const WRITTEN: [(&str, &str); 19] = [
        ("In a peek or preview, Escape", "In a peek or preview: Escape"),
        ("Show or hide Insulr from anywhere on the desktop", "Show or hide Insulr"),
        ("Arrangement of new tabs", "Arrangement"),
        ("Edge markers where more columns are off-screen", "Edge markers"),
        ("Pane headers", "Headers"),
        ("File links in connection panes", "File links"),
        ("Agents' mark style", "Mark style"),
        ("Agents' messages while working", "Messages while working"),
        ("Notify when a command finishes", "When a command finishes"),
        ("Notify when a program rings the bell", "When a program rings the bell"),
        ("New output joins the queue", "Joins the queue"),
        ("The queue beside the header bar's bell", "Beside the bell in the header bar"),
        ("Notifications while Insulr is in use", "Notifications"),
        ("Keep notifications after closing", "Keep after closing"),
        ("Built-in browser's tabs", "Tabs"),
        ("Full width in the viewer", "Full width"),
        ("Wrap long lines in the viewer", "Wrap long lines"),
        ("Smooth scrolling in the viewer", "Smooth scrolling"),
        ("Insulr's name and logo in the sidebar", "Insulr's name and logo"),
    ];

    #[test]
    fn rows_say_what_they_change_to() {
        let bell = QUICK.iter().find(|q| q.key == "terminal_bell").unwrap();
        let to: Vec<String> =
            changes(bell, &Value::from("mark")).into_iter().map(|(_, label)| title(bell, label)).collect();
        assert_eq!(to, ["Bell: Off", "Bell: Sound"]);
        let keep = QUICK.iter().find(|q| q.key == "keep_panes").unwrap();
        assert_eq!(changes(keep, &Value::from(true)), [("false".to_string(), OFF)]);
        assert_eq!(changes(keep, &Value::from(false)), [("true".to_string(), ON)]);
        let engines = QUICK.iter().find(|q| q.key == "search_engine").unwrap();
        assert!(!changes(engines, &Value::from("google")).iter().any(|(name, _)| name == "custom"));
    }
}
