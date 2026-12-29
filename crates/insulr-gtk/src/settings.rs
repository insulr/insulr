//! The desktop app's settings; the daemon never reads them.
//!
//! * `~/.config/insulr/gui.toml` (`WindowSettings`): the profile Insulr
//!   starts with, and the shortcuts, whatever the profile.
//! * `~/.config/insulr/profiles/<id>/gui.toml` (`Settings`): a profile's
//!   own preferences, its windows' layout among them.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use gtk::glib::translate::{ToGlibPtr, ToGlibPtrMut};
use gtk::prelude::*;
use gtk::{gdk, glib};
use insulr_core::api::ProfileStatus;
use insulr_core::formats::{self, Format, Newer};
pub use insulr_core::windows::{Arrangement, MainSide, StackTabs};
use insulr_core::{DEFAULT_PROFILE, paths};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::i18n::{self, Said, Text, gettext, gettext_noop, ngettext, pgettext, pgettext_noop, said};
use crate::schemes;
pub use insulr_core::connections::FileLinks;

/// Lines of scrollback terminals keep unless Preferences say otherwise.
pub const DEFAULT_SCROLLBACK: u32 = 4096;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    System,
    Light,
    #[default]
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];

    pub fn name(self) -> &'static str {
        match self {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }

    pub fn text(self) -> Text {
        match self {
            Theme::System => pgettext_noop("colors", "System"),
            Theme::Light => pgettext_noop("colors", "Light"),
            Theme::Dark => pgettext_noop("colors", "Dark"),
        }
    }

    /// `text`, in the user's language.
    pub fn label(self) -> String {
        self.text().get()
    }

    pub fn from_name(name: &str) -> Theme {
        Theme::ALL.into_iter().find(|t| t.name() == name).unwrap_or_default()
    }

    pub fn apply(self) {
        adw::StyleManager::default().set_color_scheme(match self {
            Theme::System => adw::ColorScheme::Default,
            Theme::Light => adw::ColorScheme::ForceLight,
            Theme::Dark => adw::ColorScheme::ForceDark,
        });
    }
}

/// A setting that Preferences picks one of by name (see `choice!`).
pub trait Choice: Copy + Default + PartialEq + 'static {
    /// Every choice, in the order Preferences shows them, the default
    /// first.
    const ALL: &'static [Self];

    /// Its name in gui.toml.
    fn name(self) -> &'static str;

    /// What Preferences call it.
    fn text(self) -> Text;

    /// `text`, in the user's language.
    fn label(self) -> String {
        self.text().get()
    }

    fn from_name(name: &str) -> Self {
        Self::ALL.iter().copied().find(|c| c.name() == name).unwrap_or_default()
    }

    /// Their labels, for the rows that offer them.
    fn labels() -> Vec<String> {
        Self::ALL.iter().map(|c| c.label()).collect()
    }
}

/// An enum that's a `Choice`: each variant with its name in gui.toml and
/// its label, and the default: the first, unless `default` names another.
macro_rules! choice {
    ($(#[$meta:meta])* $name:ident {
        default $default:ident;
        $($(#[$doc:meta])* $variant:ident = $key:literal, $label:expr;)+
    }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            $($(#[$doc])* #[serde(rename = $key)] $variant,)+
        }

        impl Default for $name {
            fn default() -> Self {
                Self::$default
            }
        }

        impl Choice for $name {
            const ALL: &'static [$name] = &[$($name::$variant),+];

            fn name(self) -> &'static str {
                match self {
                    $($name::$variant => $key,)+
                }
            }

            fn text(self) -> Text {
                match self {
                    $($name::$variant => $label,)+
                }
            }
        }
    };
    // Without a default, the first.
    ($(#[$meta:meta])* $name:ident {
        $(#[$first_doc:meta])* $first:ident = $first_key:literal, $first_label:expr;
        $($rest:tt)*
    }) => {
        choice! {
            $(#[$meta])* $name {
                default $first;
                $(#[$first_doc])* $first = $first_key, $first_label;
                $($rest)*
            }
        }
    };
}

choice! {
    /// Whether a Manual tab's panes get even shares of it again as one
    /// opens or closes, and whether dividers placed by hand stay put then.
    EvenPanes {
        Off = "off", pgettext_noop("which panes even out", "Off");
        KeepDragged = "keep_dragged", pgettext_noop("which panes even out", "Keep dragged");
        All = "all", pgettext_noop("which panes even out", "All");
    }
}

choice! {
    /// Whether the interface animates: always or never, or as the desktop
    /// says.
    Animations {
        System = "system", pgettext_noop("animations", "System");
        On = "on", pgettext_noop("animations", "On");
        Off = "off", pgettext_noop("animations", "Off");
    }
}

choice! {
    /// Where the background color a full-screen program such as Neovim
    /// paints its text on shows in a built-in terminal, besides behind the
    /// text: in the space around it, and in the pane's header too.
    ProgramBackground {
        Padding = "padding", pgettext_noop("where a program's background shows", "Padding");
        Header = "header", pgettext_noop("where a program's background shows", "Padding and header");
        Off = "off", pgettext_noop("where a program's background shows", "Off");
    }
}

choice! {
    /// The cursor's shape in built-in terminals, until a program asks for
    /// another.
    CursorShape {
        Block = "block", pgettext_noop("cursor shape", "Block");
        Ibeam = "ibeam", pgettext_noop("cursor shape", "I-beam");
        Underline = "underline", pgettext_noop("cursor shape", "Underline");
    }
}

choice! {
    /// Whether the cursor blinks in built-in terminals.
    CursorBlink {
        System = "system", pgettext_noop("cursor blinking", "System");
        On = "on", pgettext_noop("cursor blinking", "On");
        Off = "off", pgettext_noop("cursor blinking", "Off");
    }
}

choice! {
    /// What a built-in terminal does when its program rings the bell, and
    /// an application pane when its program asks for attention.
    Bell {
        Off = "off", pgettext_noop("bell", "Off");
        /// Out of sight, the pane is marked as new output marks it; in
        /// sight, its border flashes.
        // Translators: The bell marks the pane as having something new.
        Mark = "mark", pgettext_noop("bell", "Mark");
        /// The desktop's alert sound, and the mark.
        Sound = "sound", pgettext_noop("bell", "Sound");
    }
}

choice! {
    /// When new output marks a built-in terminal's pane that's out of
    /// sight, in its tab and its workspace's row.
    OutputMark {
        /// As soon as there is some.
        Immediate = "immediate", pgettext_noop("when new output is marked", "At once");
        /// Once it has stopped for `terminal_settle_seconds`. A program
        /// that animates while it works, as AI agents do, then marks its
        /// pane when it stops to wait for input.
        Settled = "settled", pgettext_noop("when new output is marked", "Once it settles");
        /// Never: only agents, bells and triggers mark a pane.
        Off = "off", pgettext_noop("when new output is marked", "Off");
    }
}

choice! {
    /// How the header bar counts the panes in the queue (see `queue`).
    QueueCount {
        /// A tally beside the bell: a mark for each state, with how many
        /// panes are in it.
        Marks = "marks", pgettext_noop("how the queue is counted", "Marks");
        /// How many panes are in the queue, beside the bell.
        Count = "count", pgettext_noop("how the queue is counted", "Count");
        /// Not at all: the queue's shortcut still lists them.
        Hidden = "hidden", pgettext_noop("how the queue is counted", "Hidden");
    }
}

choice! {
    /// What says a notification while one of Insulr's windows is the one in
    /// use (see `notify`). The desktop says it while another app is.
    InUse {
        /// Nothing: the history keeps it, and the marks on its pane show it.
        History = "history", pgettext_noop("where notifications are said", "History only");
        /// A toast in that window, with Go To and Preview.
        Toast = "toast", pgettext_noop("where notifications are said", "Toast");
        /// A desktop notification, as while another app is in use.
        Desktop = "desktop", pgettext_noop("where notifications are said", "Desktop");
    }
}

choice! {
    /// What a program's own notification does (OSC 9, 99 and 777).
    ProgramNotifications {
        /// The notification history keeps it.
        Kept = "kept", pgettext_noop("programs' notifications", "Kept");
        /// It's said as Insulr's own are, while its terminal is out of
        /// sight, and kept.
        // Translators: Programs' notifications are said as Insulr's own are.
        Said = "said", pgettext_noop("programs' notifications", "Said");
        /// Nothing.
        Ignored = "ignored", pgettext_noop("programs' notifications", "Ignored");
    }
}

choice! {
    /// Which terminals share what's typed while their tab synchronizes
    /// input (see `panes::synced_with`).
    SyncScope {
        /// Those of the same tab.
        Tab = "tab", pgettext_noop("which terminals share input", "Tab");
        /// Those of every tab of the same workspace that synchronizes
        /// input, in every window.
        Workspace = "workspace", pgettext_noop("which terminals share input", "Workspace");
        /// Those of every tab of the profile that synchronizes input, in
        /// every window.
        Profile = "profile", pgettext_noop("which terminals share input", "Profile");
    }
}

choice! {
    /// What Escape does in a peek or a preview (see `window::peek`).
    PeekEscape {
        /// Hides a peek and closes a preview.
        Closes = "closes", pgettext_noop("Escape", "Hides a peek, closes a preview");
        /// Goes to the pane, as to a program that Escape interrupts, such
        /// as Claude Code. `peek-close` closes it.
        Pane = "pane", pgettext_noop("Escape", "Goes to the pane");
    }
}

/// What a profile shows of what AI agents in its terminals say they're
/// doing (see `agents`): `[agents]` in its gui.toml.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentSettings {
    /// Off, none of this applies: agents' panes are marked for new output
    /// as any other's, and nothing is said of them.
    pub enabled: bool,
    /// Whether a finished turn nobody has seen, and a working agent, show.
    /// One that doesn't is idle wherever it would: no mark, message, queue
    /// or notification. Needing you and failing always show.
    pub done: bool,
    pub working: bool,
    /// A program out of sight reading a line without showing it, as a
    /// password prompt does, marks its pane as needing you.
    pub password_prompts: bool,
    /// Where a mark shows: in the pane's header, in the tally on its tab in
    /// the tab bar or the tab sidebar and on its workspace's row, and in
    /// the window's title, as words.
    pub pane_header: bool,
    pub tab: bool,
    pub workspace_mark: bool,
    pub window_title: bool,
    /// A band across the pane's header in the state's color, while its
    /// agent needs you or failed.
    pub header_tint: bool,
    /// Each state's color, as `#rrggbb`; empty for the default: amber,
    /// the error color and the accent.
    pub blocked_color: String,
    pub error_color: String,
    pub done_color: String,
    /// Where what an agent said shows: in its pane's header, in its tab
    /// (after its name in the tab bar, on a line under it in the tab
    /// sidebar), on a line under its workspace's name, and in the header
    /// bar while its workspace is shown.
    pub said_in_pane: bool,
    pub said_in_tab: bool,
    pub said_under_workspace: bool,
    pub said_in_header_bar: bool,
    /// What it's doing as it works shows there too, not only what it asks,
    /// what went wrong, or its answer.
    pub said_while_working: bool,
    /// A desktop notification says when an agent waits for you, whether or
    /// not its pane is in sight, and when one finishes a turn, or fails,
    /// while its pane is out of sight; each with the desktop's alert sound
    /// or without.
    pub notify_blocked: bool,
    pub notify_done: bool,
    pub sound_blocked: bool,
    pub sound_done: bool,
}

/// How a profile's windows show the queue of panes that need attention
/// (see `queue`), whether or not agents' status shows: `[queue]` in its
/// gui.toml.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QueueSettings {
    /// How the header bar counts the panes in it.
    pub count: QueueCount,
    /// Panes that showed something out of sight join it, as well as those
    /// whose agents need you.
    pub new_output: bool,
}

/// How a profile's notifications are said while Insulr is in use, and what
/// its notification history keeps (see `history`): `[notifications]` in its
/// gui.toml. Preferences has them on a profile's Notifications page, with
/// when each is said.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationSettings {
    /// What says one while one of Insulr's windows is the one in use.
    pub in_use: InUse,
    /// How long a toast stays, in seconds.
    pub toast_seconds: u32,
    /// What programs' own notifications do.
    pub programs: ProgramNotifications,
    /// The history is written down, so that it's there after Insulr
    /// restarts; off, it's kept in memory only.
    pub keep: bool,
    /// How many days the history keeps them.
    pub days: u32,
    /// The latest of a workspace's not read yet shows under its name, where
    /// an agent's message doesn't.
    pub under_workspace: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        NotificationSettings {
            in_use: InUse::default(),
            toast_seconds: 3,
            programs: ProgramNotifications::default(),
            keep: true,
            days: 7,
            under_workspace: true,
        }
    }
}

impl Default for QueueSettings {
    fn default() -> Self {
        QueueSettings { count: QueueCount::default(), new_output: true }
    }
}

impl Default for AgentSettings {
    fn default() -> Self {
        AgentSettings {
            enabled: true,
            done: true,
            working: true,
            password_prompts: true,
            pane_header: true,
            tab: true,
            workspace_mark: true,
            window_title: false,
            header_tint: true,
            blocked_color: String::new(),
            error_color: String::new(),
            done_color: String::new(),
            said_in_pane: false,
            said_in_tab: false,
            said_under_workspace: true,
            said_in_header_bar: false,
            said_while_working: false,
            notify_blocked: true,
            notify_done: true,
            sound_blocked: false,
            sound_done: false,
        }
    }
}

impl AgentSettings {
    /// Whether an agent in `state` shows as that, not as idle.
    pub fn marks(&self, state: &str) -> bool {
        match state {
            "done" => self.done,
            "working" => self.working,
            _ => true,
        }
    }

    /// The color chosen for `state`, if one was.
    pub fn color(&self, state: &str) -> Option<&str> {
        let color = match state {
            "blocked" => &self.blocked_color,
            "error" => &self.error_color,
            "done" => &self.done_color,
            _ => return None,
        };
        Some(color.as_str()).filter(|c| !c.is_empty())
    }
}

choice! {
    /// Where built-in browser panes show their tabs.
    BrowserTabs {
        Top = "top", pgettext_noop("where browser tabs are", "Top");
        /// In a sidebar on the left of the page.
        Left = "left", pgettext_noop("where browser tabs are", "Left");
        Right = "right", pgettext_noop("where browser tabs are", "Right");
        /// Not shown, though the pane has them.
        Hidden = "hidden", pgettext_noop("where browser tabs are", "Hidden");
        /// None: a pane shows one page, and a tab it would open is a new
        /// pane in a tab of the workspace's.
        Off = "off", pgettext_noop("where browser tabs are", "Off");
        /// None of its own: a tab it would open is a new pane stacked on the
        /// pane, with a tab among those of its stack.
        Stack = "stack", pgettext_noop("where browser tabs are", "Stack");
    }
}

impl BrowserTabs {
    /// Whether a pane holds its pages as tabs of its own.
    pub fn in_pane(self) -> bool {
        !matches!(self, BrowserTabs::Off | BrowserTabs::Stack)
    }

    /// The one after it, as a pane's button steps through them. Those
    /// without tabs in the pane aren't among them.
    pub fn next(self) -> BrowserTabs {
        match self {
            BrowserTabs::Top => BrowserTabs::Left,
            BrowserTabs::Left => BrowserTabs::Right,
            BrowserTabs::Right => BrowserTabs::Hidden,
            BrowserTabs::Hidden => BrowserTabs::Top,
            BrowserTabs::Off => BrowserTabs::Off,
            BrowserTabs::Stack => BrowserTabs::Stack,
        }
    }
}

choice! {
    /// The side of the window or of the panes a sidebar is on.
    Side {
        Left = "left", pgettext_noop("side", "Left");
        Right = "right", pgettext_noop("side", "Right");
    }
}

choice! {
    /// Where a workspace's tabs are listed.
    TabPlacement {
        Top = "top", pgettext_noop("where tabs are", "Top");
        Left = "left", pgettext_noop("where tabs are", "Left");
        Right = "right", pgettext_noop("where tabs are", "Right");
    }
}

/// A `Choice` that every Insulr showing the same windows shares, so that
/// `insulr_core::windows` has it: its choices and their names are there,
/// and what Preferences calls each is here.
macro_rules! shared_choice {
    ($name:ident { $($variant:ident = $label:expr;)+ }) => {
        impl Choice for $name {
            const ALL: &'static [$name] = $name::ALL;

            fn name(self) -> &'static str {
                $name::name(self)
            }

            fn text(self) -> Text {
                match self {
                    $($name::$variant => $label,)+
                }
            }
        }
    };
}

shared_choice! {
    StackTabs {
        Top = pgettext_noop("where a stack's tabs are", "Top");
        Left = pgettext_noop("where a stack's tabs are", "Left");
        Right = pgettext_noop("where a stack's tabs are", "Right");
        Accordion = pgettext_noop("where a stack's tabs are", "Accordion");
    }
}

shared_choice! {
    Arrangement {
        Scroll = pgettext_noop("arrangement", "Scroll sideways");
        MainStack = pgettext_noop("arrangement", "Main and stack");
        Deck = pgettext_noop("arrangement", "Main and deck");
        Grid = pgettext_noop("arrangement", "Grid");
        Monocle = pgettext_noop("arrangement", "Monocle");
        Manual = pgettext_noop("arrangement", "Manual");
    }
}

/// What menus call an arrangement.
pub const fn arrangement_title(arrangement: Arrangement) -> Text {
    match arrangement {
        Arrangement::Scroll => pgettext_noop("arrangement in a menu", "Scroll Sideways"),
        Arrangement::MainStack => pgettext_noop("arrangement in a menu", "Main and Stack"),
        Arrangement::Deck => pgettext_noop("arrangement in a menu", "Main and Deck"),
        Arrangement::Grid => pgettext_noop("arrangement in a menu", "Grid"),
        Arrangement::Monocle => pgettext_noop("arrangement in a menu", "Monocle"),
        Arrangement::Manual => pgettext_noop("arrangement in a menu", "Manual"),
    }
}

/// What an arrangement does with a tab's panes, as menus say under its
/// title.
pub const fn arrangement_about(arrangement: Arrangement) -> Text {
    match arrangement {
        Arrangement::Scroll => gettext_noop("Columns side by side that scroll sideways, each as wide as you make it"),
        Arrangement::MainStack => gettext_noop("A main pane, and the others sharing the rest of the tab"),
        Arrangement::Deck => gettext_noop("A main pane, and the others in one stack beside it, one showing at a time"),
        Arrangement::Grid => gettext_noop("Every pane an equal share, in rows"),
        Arrangement::Monocle => gettext_noop("Every pane in one stack that fills the tab, one showing at a time"),
        Arrangement::Manual => gettext_noop("Where each split puts them, sized by hand"),
    }
}

/// What a sentence calls an arrangement.
pub fn arrangement_called(arrangement: Arrangement) -> String {
    match arrangement {
        Arrangement::Scroll => pgettext("arrangement in a sentence", "scroll sideways"),
        Arrangement::MainStack => pgettext("arrangement in a sentence", "main and stack"),
        Arrangement::Deck => pgettext("arrangement in a sentence", "main and deck"),
        Arrangement::Grid => pgettext("arrangement in a sentence", "grid"),
        Arrangement::Monocle => pgettext("arrangement in a sentence", "monocle"),
        Arrangement::Manual => pgettext("arrangement in a sentence", "manual"),
    }
}

shared_choice! {
    MainSide {
        Left = pgettext_noop("side of the main pane", "Left");
        Top = pgettext_noop("side of the main pane", "Top");
        Right = pgettext_noop("side of the main pane", "Right");
        Bottom = pgettext_noop("side of the main pane", "Bottom");
    }
}

choice! {
    /// When the window's header bar shows. While it doesn't, it shows as
    /// the pointer reaches the window's top edge.
    HeaderBar {
        /// In fullscreen too.
        Always = "always", pgettext_noop("when the header bar shows", "Always");
        /// Except in fullscreen.
        Windowed = "windowed", pgettext_noop("when the header bar shows", "Windowed");
        /// Only at the top edge, as suits a tiling window manager.
        TopEdge = "top_edge", pgettext_noop("when the header bar shows", "Top edge");
    }
}

choice! {
    /// Which panes show their header above what they show. A header that
    /// doesn't shows over the top of its pane while the pointer is at the
    /// pane's top edge.
    PaneHeaders {
        Always = "always", pgettext_noop("which pane headers show", "Always");
        /// Only the pane with the focus in its tab.
        Focused = "focused", pgettext_noop("which pane headers show", "Focused");
        /// None.
        TopEdge = "top_edge", pgettext_noop("which pane headers show", "Top edge");
    }
}

choice! {
    /// How the focused pane's border goes from the pane that had the focus
    /// to the one that has it.
    BorderMotion {
        /// From one to the other, to show where the focus went.
        Glides = "glide", pgettext_noop("the focused pane's border", "Glides");
        /// Out on the one as it comes in on the other.
        Fades = "fade", pgettext_noop("the focused pane's border", "Fades");
        Jumps = "none", pgettext_noop("the focused pane's border", "Moves at once");
    }
}

choice! {
    /// What built-in browsers search with when the address bar's text
    /// isn't an address.
    SearchEngine {
        Google = "google", Text::Same("Google");
        DuckDuckGo = "duckduckgo", Text::Same("DuckDuckGo");
        Kagi = "kagi", Text::Same("Kagi");
        Startpage = "startpage", Text::Same("Startpage");
        Brave = "brave", Text::Same("Brave");
        /// The URL in `custom_search`.
        Custom = "custom", pgettext_noop("search engine", "Other");
    }
}

impl SearchEngine {
    /// The search URL, with `%s` where the words go. Other's, when it has
    /// a `%s`, else Google's.
    pub fn template(self, custom: &str) -> String {
        let url = match self {
            SearchEngine::Google => "https://www.google.com/search?q=%s",
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/?q=%s",
            SearchEngine::Kagi => "https://kagi.com/search?q=%s",
            SearchEngine::Startpage => "https://www.startpage.com/do/search?q=%s",
            SearchEngine::Brave => "https://search.brave.com/search?q=%s",
            SearchEngine::Custom if custom.contains("%s") => custom.trim(),
            SearchEngine::Custom => return SearchEngine::Google.template(""),
        };
        url.to_string()
    }
}

/// The desktop's settings that say whether apps animate, as GTK names them.
/// GNOME's Settings has the second, as Reduced Motion, and GTK has it from
/// 4.22.
const ENABLE: &glib::GStr = glib::gstr!("gtk-enable-animations");
const REDUCED: &glib::GStr = glib::gstr!("gtk-interface-reduced-motion");

thread_local! {
    /// Whether this process's animations are to be the desktop's.
    static AS_DESKTOP: Cell<bool> = const { Cell::new(false) };
}

impl Animations {
    /// Sets this process's animations, with System to what the desktop has
    /// now. Pages in WebKit see it as `prefers-reduced-motion`.
    pub fn apply(self) {
        let Some(display) = gdk::Display::default() else { return };
        AS_DESKTOP.set(self == Animations::System);
        let on = match self {
            Animations::System => desktop_animates(&display),
            Animations::On => true,
            Animations::Off => false,
        };
        let settings = gtk::Settings::for_display(&display);
        settings.set_gtk_enable_animations(on);
        if let Some(value) = reduced_motion(!on) {
            settings.set_property_from_value(REDUCED, &value);
        }
    }
}

/// Has System's animations change as the desktop's do. GTK doesn't by
/// itself: it keeps to what `Animations::apply` set.
pub fn follow_desktop_animations(display: &gdk::Display) {
    connect_desktop_animates(display, |_| {
        if AS_DESKTOP.get() {
            Animations::System.apply();
        }
    });
}

/// Calls `changed` with `desktop_animates` as the desktop changes it.
pub fn connect_desktop_animates(display: &gdk::Display, changed: impl Fn(bool) + 'static) -> glib::SignalHandlerId {
    display.connect_setting_changed(move |display, name| {
        if name == ENABLE || name == REDUCED {
            changed(desktop_animates(display));
        }
    })
}

/// Whether the desktop has apps animate, whatever this process does: its
/// animations are on, and it doesn't ask for reduced motion. They're on
/// where it doesn't say, as GTK has it.
pub fn desktop_animates(display: &gdk::Display) -> bool {
    let on = desktop_setting(display, ENABLE, true.to_value()).is_none_or(|on| on.get().unwrap_or(true));
    let picked = |value: &glib::Value| glib::EnumValue::from_value(value).map(|(_, value)| value.value());
    let reduces = reduced_motion(true).is_some_and(|reduce| {
        desktop_setting(display, REDUCED, reduce.clone()).is_some_and(|value| picked(&value) == picked(&reduce))
    });
    on && !reduces
}

/// GTK's value of [`REDUCED`] for reduced motion, or for no preference.
/// `None` before GTK 4.22.
fn reduced_motion(reduced: bool) -> Option<glib::Value> {
    let property = gtk::Settings::default()?.find_property(REDUCED)?;
    let nick = if reduced { "reduce" } else { "no-preference" };
    glib::EnumClass::with_type(property.value_type())?.to_value_by_nick(nick)
}

/// The desktop's setting `name`, where it has one. `like` is a value of its
/// type.
fn desktop_setting(display: &gdk::Display, name: &glib::GStr, like: glib::Value) -> Option<glib::Value> {
    let mut value = like;
    // SAFETY: GDK writes the setting to `value`, which is of the setting's
    // type, and keeps neither it nor the name.
    let found = unsafe {
        gdk::ffi::gdk_display_get_setting(display.to_glib_none().0, name.as_ptr(), value.to_glib_none_mut().0)
    };
    (found != glib::ffi::GFALSE).then_some(value)
}

/// What browser panes run. Firefox and Chromium run in application panes
/// (see `app`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Browser {
    /// WebKit, inside this app.
    #[default]
    Builtin,
    Firefox,
    /// Chromium, or Google Chrome when Chromium isn't installed.
    Chromium,
    /// The command in `custom_browser`.
    Custom,
}

impl Browser {
    pub const ALL: [Browser; 4] = [Browser::Builtin, Browser::Firefox, Browser::Chromium, Browser::Custom];

    pub fn name(self) -> &'static str {
        match self {
            Browser::Builtin => "builtin",
            Browser::Firefox => "firefox",
            Browser::Chromium => "chromium",
            Browser::Custom => "custom",
        }
    }

    pub fn text(self) -> Text {
        match self {
            Browser::Builtin => pgettext_noop("browser", "Built-in"),
            Browser::Firefox => Text::Same("Firefox"),
            Browser::Chromium => Text::Same("Chromium"),
            Browser::Custom => pgettext_noop("browser", "Other"),
        }
    }

    /// `text`, in the user's language.
    pub fn label(self) -> String {
        self.text().get()
    }

    pub fn from_name(name: &str) -> Browser {
        Browser::ALL.into_iter().find(|b| b.name() == name).unwrap_or_default()
    }
}

/// What terminal panes run. The others run in application panes (see
/// `app`), with their own configuration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Terminal {
    /// VTE, inside this app.
    #[default]
    Builtin,
    Ghostty,
    Kitty,
    Alacritty,
    /// The command in `custom_terminal`.
    Custom,
}

impl Terminal {
    pub const ALL: [Terminal; 5] =
        [Terminal::Builtin, Terminal::Ghostty, Terminal::Kitty, Terminal::Alacritty, Terminal::Custom];

    pub fn name(self) -> &'static str {
        match self {
            Terminal::Builtin => "builtin",
            Terminal::Ghostty => "ghostty",
            Terminal::Kitty => "kitty",
            Terminal::Alacritty => "alacritty",
            Terminal::Custom => "custom",
        }
    }

    pub fn text(self) -> Text {
        match self {
            Terminal::Builtin => pgettext_noop("terminal", "Built-in"),
            Terminal::Ghostty => Text::Same("Ghostty"),
            Terminal::Kitty => Text::Same("Kitty"),
            Terminal::Alacritty => Text::Same("Alacritty"),
            Terminal::Custom => pgettext_noop("terminal", "Other"),
        }
    }

    /// `text`, in the user's language.
    pub fn label(self) -> String {
        self.text().get()
    }

    pub fn from_name(name: &str) -> Terminal {
        Terminal::ALL.into_iter().find(|t| t.name() == name).unwrap_or_default()
    }
}

/// What editor panes run (see `editor`). Neovim to Nano run in a terminal;
/// the others have windows of their own, in application panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Editor {
    Neovim,
    Vim,
    Helix,
    /// In a terminal, as `emacs -nw`.
    Emacs,
    Micro,
    Nano,
    #[serde(rename = "vscode")]
    VsCode,
    #[serde(rename = "vscodium")]
    VsCodium,
    Zed,
    /// GNOME Text Editor.
    #[serde(rename = "gnome_text_editor")]
    GnomeText,
    /// The command in `custom_editor`.
    Custom,
}

impl Editor {
    pub const ALL: [Editor; 11] = [
        Editor::Neovim,
        Editor::Vim,
        Editor::Helix,
        Editor::Emacs,
        Editor::Micro,
        Editor::Nano,
        Editor::VsCode,
        Editor::VsCodium,
        Editor::Zed,
        Editor::GnomeText,
        Editor::Custom,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Editor::Neovim => "neovim",
            Editor::Vim => "vim",
            Editor::Helix => "helix",
            Editor::Emacs => "emacs",
            Editor::Micro => "micro",
            Editor::Nano => "nano",
            Editor::VsCode => "vscode",
            Editor::VsCodium => "vscodium",
            Editor::Zed => "zed",
            Editor::GnomeText => "gnome_text_editor",
            Editor::Custom => "custom",
        }
    }

    pub fn text(self) -> Text {
        match self {
            Editor::Neovim => Text::Same("Neovim"),
            Editor::Vim => Text::Same("Vim"),
            Editor::Helix => Text::Same("Helix"),
            Editor::Emacs => Text::Same("Emacs"),
            Editor::Micro => Text::Same("Micro"),
            Editor::Nano => Text::Same("Nano"),
            Editor::VsCode => Text::Same("VS Code"),
            Editor::VsCodium => Text::Same("VSCodium"),
            Editor::Zed => Text::Same("Zed"),
            Editor::GnomeText => Text::Same("GNOME Text Editor"),
            Editor::Custom => pgettext_noop("editor", "Other"),
        }
    }

    /// `text`, in the user's language.
    pub fn label(self) -> String {
        self.text().get()
    }
}

/// Which profile Firefox and Chromium, and which data folder VS Code,
/// VSCodium and Zed, use in application panes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppProfile {
    /// The program's usual one, which only one instance can have open.
    Default,
    /// One of their own per Insulr profile, shared by its workspaces.
    Profile,
    /// One of their own per workspace, under `~/.local/share/insulr/apps`.
    #[default]
    Workspace,
}

impl AppProfile {
    pub const ALL: [AppProfile; 3] = [AppProfile::Default, AppProfile::Profile, AppProfile::Workspace];

    pub fn name(self) -> &'static str {
        match self {
            AppProfile::Default => "default",
            AppProfile::Profile => "profile",
            AppProfile::Workspace => "workspace",
        }
    }

    pub fn text(self) -> Text {
        match self {
            AppProfile::Default => pgettext_noop("which profile a program uses", "Default"),
            AppProfile::Profile => pgettext_noop("which profile a program uses", "Per profile"),
            AppProfile::Workspace => pgettext_noop("which profile a program uses", "Per workspace"),
        }
    }

    /// `text`, in the user's language.
    pub fn label(self) -> String {
        self.text().get()
    }

    pub fn from_name(name: &str) -> AppProfile {
        AppProfile::ALL.into_iter().find(|p| p.name() == name).unwrap_or_default()
    }
}

/// What viewer panes show files with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Viewer {
    /// WebKit, inside this app (see `viewer`).
    #[default]
    Builtin,
    /// The command in `custom_viewer`, for the files it's set to take.
    Custom,
}

impl Viewer {
    pub const ALL: [Viewer; 2] = [Viewer::Builtin, Viewer::Custom];

    pub fn name(self) -> &'static str {
        match self {
            Viewer::Builtin => "builtin",
            Viewer::Custom => "custom",
        }
    }

    pub fn text(self) -> Text {
        match self {
            Viewer::Builtin => pgettext_noop("viewer", "Built-in"),
            Viewer::Custom => pgettext_noop("viewer", "Other"),
        }
    }

    /// `text`, in the user's language.
    pub fn label(self) -> String {
        self.text().get()
    }

    pub fn from_name(name: &str) -> Viewer {
        Viewer::ALL.into_iter().find(|v| v.name() == name).unwrap_or_default()
    }
}

choice! {
    /// What renders the Markdown files viewers show (see `viewer`).
    MarkdownRenderer {
        /// comrak, on this computer.
        Local = "local", pgettext_noop("what renders Markdown", "Local");
        /// GitHub's Markdown API, which gets each file.
        GitHub = "github", Text::Same("GitHub");
    }
}

choice! {
    /// When a paste into a built-in terminal asks first, showing the text
    /// to change or take back.
    PasteCheck {
        /// Text with sudo in it, as Tilix asks.
        // Translators: sudo is a command.
        Sudo = "sudo", pgettext_noop("pastes that ask first", "With sudo");
        /// Any text with a line break, which would run as it's pasted unless
        /// the program has bracketed paste on, and text with sudo in it.
        Lines = "lines", pgettext_noop("pastes that ask first", "Several lines");
        Never = "never", pgettext_noop("pastes that ask first", "Never");
    }
}

impl Choice for FileLinks {
    const ALL: &'static [FileLinks] = &FileLinks::ALL;

    fn name(self) -> &'static str {
        FileLinks::name(self)
    }

    fn text(self) -> Text {
        match self {
            FileLinks::Ask => pgettext_noop("links to files", "Ask"),
            FileLinks::Fetch => pgettext_noop("links to files", "Fetch a copy"),
            FileLinks::Here => pgettext_noop("links to files", "Open here"),
            FileLinks::Copy => pgettext_noop("links to files", "Copy the path"),
        }
    }
}

choice! {
    /// How a built-in terminal's background image fills it.
    ImageFit {
        /// Covers the terminal, cut to its shape.
        Fill = "fill", pgettext_noop("background image", "Fill");
        /// All of it, inside the terminal.
        Fit = "fit", pgettext_noop("background image", "Fit");
        Stretch = "stretch", pgettext_noop("background image", "Stretch");
        Tile = "tile", pgettext_noop("background image", "Tile");
        /// At its own size, in the middle.
        Center = "center", pgettext_noop("background image", "Center");
        /// One picture behind the whole window, covering it, each terminal
        /// showing the part of it behind the terminal, as the gaps between
        /// panes do.
        Span = "span", pgettext_noop("background image", "Span");
    }
}

choice! {
    /// What a trigger does when a line of a built-in terminal's output
    /// matches its pattern.
    TriggerAction {
        /// A desktop notification saying the parameter.
        Notify = "notify", pgettext_noop("what a trigger does", "Notify");
        /// Gives the pane the parameter as its name.
        Rename = "rename", pgettext_noop("what a trigger does", "Name the pane");
        /// Marks the pane as a bell does: it flashes, or out of sight it's
        /// marked as new output marks it.
        Mark = "mark", pgettext_noop("what a trigger does", "Mark the pane");
        /// Types the parameter into the terminal.
        Send = "send", pgettext_noop("what a trigger does", "Type text");
        /// Runs the parameter with sh on this computer.
        Run = "run", pgettext_noop("what a trigger does", "Run a command");
        /// Opens the list of secrets to type one in.
        Secret = "secret", pgettext_noop("what a trigger does", "Ask for a secret");
    }
}

/// A pattern that makes text in built-in terminals a link, and what
/// opening it runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomLink {
    /// A regular expression, as PCRE2 (and so VTE) reads them.
    pub pattern: String,
    /// A URL to open, or a command line to run with sh: `$0` is what the
    /// pattern matched, and `$1` to `$9` its groups, which a command line
    /// gets as sh's own parameters.
    pub command: String,
}

/// A pattern that's looked for in each line built-in terminals print,
/// and what happens when it's found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Trigger {
    /// A regular expression, as PCRE2 reads them.
    pub pattern: String,
    pub action: TriggerAction,
    /// What the action uses, with `$0` for the matched text and `$1` to
    /// `$9` for its groups. A command gets them as sh's own parameters.
    pub parameter: String,
}

/// A program an application pane's launcher has a button for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launcher {
    /// What the button says.
    pub label: String,
    /// The command line it runs, as typed in the launcher.
    pub command: String,
}

/// A kind of pane the preferences add: a command run in a terminal or an
/// application pane, offered beside the kinds Insulr has in the menus that
/// make panes, the palette, and splits and tabs made from the keyboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PaneType {
    /// What menus and the palette call it, such as `Lazygit`.
    pub name: String,
    /// The letter or digit that picks it while splitting, making tabs or
    /// changing a pane from the keyboard; empty for none.
    pub key: String,
    /// The command line it runs, split as the shell would.
    pub command: String,
    /// It runs in the terminal the preferences pick; otherwise in an
    /// application pane.
    pub terminal: bool,
    /// Closing one in a terminal asks first while it runs something, and so
    /// does quitting when that would end it.
    pub ask_before_closing: bool,
}

impl Default for PaneType {
    fn default() -> Self {
        PaneType {
            name: String::new(),
            key: String::new(),
            command: String::new(),
            terminal: true,
            ask_before_closing: true,
        }
    }
}

impl PaneType {
    /// The words of its command line. One that isn't whole, as with a quote
    /// left open, is given to sh, which says what's wrong with it.
    pub fn words(&self) -> Vec<String> {
        let command = self.command.trim();
        match gtk::glib::shell_parse_argv(command) {
            Ok(words) => words.into_iter().map(|word| word.to_string_lossy().into_owned()).collect(),
            Err(_) if command.is_empty() => Vec::new(),
            Err(_) => ["sh", "-c", command].map(String::from).into(),
        }
    }

    /// The key that picks it, if it has one: a single letter or digit,
    /// lower case.
    pub fn key(&self) -> Option<char> {
        let mut chars = self.key.trim().chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
            _ => None,
        }
    }
}

/// How a workspace's sidebar rows look.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceLook {
    /// An accent color's name (see `profiles::COLORS`) or `#rrggbb`;
    /// empty for none.
    pub color: String,
    /// A symbolic icon's name; empty for the default.
    pub icon: String,
}

/// How much of the main window's sidebar shows. F9 cycles through them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sidebar {
    #[default]
    Full,
    /// A narrow column of icons and initials.
    Compact,
    Hidden,
}

impl Sidebar {
    /// The one after it, as F9 steps through them. With `tabs` listed in
    /// the sidebar, compact isn't among them: it has no room for them.
    pub fn next(self, tabs: bool) -> Sidebar {
        match self {
            Sidebar::Full if tabs => Sidebar::Hidden,
            Sidebar::Full => Sidebar::Compact,
            Sidebar::Compact => Sidebar::Hidden,
            Sidebar::Hidden => Sidebar::Full,
        }
    }
}

choice! {
    /// Whether the sidebar lists the workspaces' tabs too, while it shows.
    SidebarTabs {
        /// No: they're where `Layout::workspace_tabs` puts them.
        Apart = "apart", pgettext_noop("tabs in the sidebar", "Apart");
        /// Under each workspace's row, as its tree.
        Grouped = "grouped", pgettext_noop("tabs in the sidebar", "Grouped");
        /// Every workspace's in one tree, mixed, each marked with its
        /// workspace.
        Mixed = "mixed", pgettext_noop("tabs in the sidebar", "Mixed");
    }
}

/// `gui.toml`: what stays the same when a window changes profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    /// The profile the window used last showed.
    pub profile: String,
    /// The profiles, by id, in the order they're listed everywhere, as
    /// dragged in Preferences' sidebar. Those not in it follow, in the order
    /// insulrd gives: the default profile first, then the rest by name.
    pub profile_order: Vec<String>,
    /// Insulr's shortcuts reach the focused pane instead, all but the one
    /// that turns this off.
    pub pass_shortcuts: bool,
    /// Shortcut id -> the accelerators chosen for it, in GTK syntax and
    /// separated by spaces; empty turns it off. Others keep their defaults.
    pub shortcuts: BTreeMap<String, String>,
    /// Shortcut id -> the kinds of pane (terminal, browser, app) its keys
    /// go to instead of Insulr, separated by spaces. Others keep their
    /// defaults.
    pub shortcuts_left: BTreeMap<String, String>,
    /// Shortcut id -> the keys that do what it does after the prefix, in
    /// GDK's names and separated by spaces (see `shortcuts::AFTER_PREFIX`);
    /// empty for none. Others keep their defaults.
    pub prefix_keys: BTreeMap<String, String>,
    /// What Escape does in a peek or a preview, which goes with the shortcuts.
    pub peek_escape: PeekEscape,
    /// How much of the window a peek takes, in percent of its width and of
    /// its height, as its edges were last dragged; 0 for the default.
    pub peek_width: u32,
    pub peek_height: u32,
    /// GNOME Shell's search in the Activities overview finds panes and
    /// workspaces (see `search_provider`).
    pub shell_search: bool,
    /// Insulr's icon counts the panes that need attention, in docks that
    /// show a count (see `dock`).
    pub icon_count: bool,
    /// Insulr has an icon in the panel's tray, where the desktop has one
    /// (see `tray`).
    pub tray_icon: bool,
    /// The desktop's key that shows the window used last from anywhere,
    /// or hides it, is bound, where it has the portal for one (see
    /// `hotkey`).
    pub show_hide_key: bool,
    /// The tour has been finished or put away, or passed over at the end of
    /// the setup, so it doesn't start again.
    pub toured: bool,
    /// The notes said once about what Insulr did by itself, each by the
    /// name of the setting it's about (see `window::notes`). Emptied, they're
    /// said again.
    pub notes_shown: Vec<String>,
    /// Quitting asks first, even with nothing running that it would stop.
    pub ask_before_quit: bool,
    /// The command palette asks before it changes a preference.
    pub ask_before_palette_changes: bool,
    /// How often what panes and hosts use is read again, in seconds.
    pub usage_seconds: u32,
    /// The size the window closed last had, and whether it was maximized,
    /// which new windows start with; 0 for the default.
    pub window_width: i32,
    pub window_height: i32,
    pub maximized: bool,
}

/// Another machine whose memory, CPU and disk show under Host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OtherHost {
    pub name: String,
    /// Runs sh there, reading what to run from its input, such as `ssh
    /// devbox sh`.
    pub command: String,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self {
            profile: DEFAULT_PROFILE.into(),
            profile_order: Vec::new(),
            pass_shortcuts: false,
            shortcuts: BTreeMap::new(),
            shortcuts_left: BTreeMap::new(),
            prefix_keys: BTreeMap::new(),
            peek_escape: PeekEscape::default(),
            peek_width: 0,
            peek_height: 0,
            shell_search: true,
            icon_count: true,
            tray_icon: true,
            show_hide_key: false,
            toured: false,
            notes_shown: Vec::new(),
            ask_before_quit: true,
            ask_before_palette_changes: true,
            usage_seconds: 2,
            window_width: 0,
            window_height: 0,
            maximized: false,
        }
    }
}

/// What `Layout::split_alike` calls the panes of the pane types of your
/// own.
pub const SPLIT_TYPES: &str = "type";

/// How a profile's windows are laid out: their sidebars, header, tabs and
/// panes, how much of their background is drawn, and where what panes use
/// shows. Each window has a copy of its own, its profile's as it opened or
/// switched to the profile, and a change it makes is saved as the
/// profile's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub sidebar: Sidebar,
    /// Width of the full sidebar in pixels; 0 means the default.
    pub sidebar_width: i32,
    /// The side of the window the sidebar is on.
    pub sidebar_side: Side,
    /// The host's memory and CPU show at the bottom of the sidebar.
    pub sidebar_meter: bool,
    /// The queue shows in the sidebar, above the host's usage.
    pub sidebar_queue: bool,
    /// Insulr's name and logo show at the top of the sidebar, and the logo
    /// at the top of the compact one.
    pub sidebar_brand: bool,
    /// Where a workspace's tabs are listed: along the top, or down a side
    /// of the panes as a tree.
    pub workspace_tabs: TabPlacement,
    /// Whether the sidebar lists the tabs of the workspaces open in the
    /// window, in place of `workspace_tabs`: each workspace's under its row,
    /// or all of them mixed. While it does, it's never compact.
    pub tabs_in_sidebar: SidebarTabs,
    /// The workspace tab list is hidden, and shows over the panes while its
    /// button is hovered.
    pub tab_sidebar_hidden: bool,
    /// Width of the workspace tab list in pixels; 0 means the default.
    pub tab_sidebar_width: i32,
    /// When the header bar shows along the top of the window.
    pub header_bar: HeaderBar,
    /// How new tabs arrange their panes.
    pub arrangement: Arrangement,
    /// Tabs that scroll sideways mark an edge with more columns beyond it,
    /// instead of showing a little of the next column there.
    pub edge_marks: bool,
    /// A click of a mouse's wheel scrolls tabs that scroll sideways a
    /// column along, rather than a short way.
    pub wheel_by_column: bool,
    /// Scrolling sideways, on a touchpad or a tilting wheel, moves along
    /// tabs that scroll sideways without Alt held. Off, it goes to the
    /// pane, and only scrolling with Alt held moves along them.
    pub sideways_scroll: bool,
    /// What each pane's processes use shows in its header, added up in its
    /// tab's row, its workspace's sidebar row and in the header bar.
    pub usage_in_panes: bool,
    pub usage_in_tabs: bool,
    pub usage_in_workspaces: bool,
    pub usage_in_profiles: bool,
    /// A tab's row shows its figures on a line of their own, under its
    /// name, rather than beside it.
    pub usage_tabs_below: bool,
    /// Which figures those show: the CPU and memory, how many processes a
    /// pane has and panes a tab has, and the ports a pane's or tab's
    /// processes listen on.
    pub usage_cpu: bool,
    pub usage_memory: bool,
    pub usage_processes: bool,
    pub usage_ports: bool,
    /// Which panes' headers show above what they show.
    pub pane_headers: PaneHeaders,
    /// While only the focused pane's header shows, the other panes keep an
    /// empty strip where theirs goes, so panes keep their sizes as the
    /// focus moves.
    pub pane_headers_keep_room: bool,
    /// The kinds of pane (by `panes::Kind` name) whose headers show only
    /// at the top edge.
    pub pane_headers_off: Vec<String>,
    /// Where a stack of panes starts with its tabs: along the header of
    /// the pane in front, where its title is, or down a side. Each stack
    /// has a button that moves its own, and the last choice is kept here.
    pub stack_tabs: StackTabs,
    /// How wide they're listed down a side, in pixels; 0 means the default.
    pub stack_tabs_width: i32,
    /// Moving the pointer into a pane gives it the focus.
    pub focus_follows_mouse: bool,
    /// A mouse's back and forward buttons go back and forward through the
    /// panes used, as Back and Forward do, except over browser and
    /// application panes, which go back and forward themselves.
    pub side_buttons: bool,
    /// As a pane opens or closes in a Manual tab, the tab's panes get even
    /// shares of it again (see `panes::even_out_soon`).
    pub even_panes: EvenPanes,
    /// The kinds of pane, by name, a split that doesn't pick a kind makes
    /// another like, where it would make a terminal (see
    /// `window::alike_of`), and `SPLIT_TYPES` for panes of the pane types
    /// of your own.
    pub split_alike: Vec<String>,
    /// A new tab asks for its name as it opens.
    pub name_new_tabs: bool,
    /// How much of their background the panes draw, in percent, behind
    /// terminals' text, the other kinds of pane and their headers: below
    /// 100, the desktop shows through.
    pub opacity: u32,
    /// How much of their background the header bar, the tab bar and the
    /// sidebars draw, in percent, as `opacity` does for the panes.
    pub chrome_opacity: u32,
    /// How far a pane fades while another pane of its tab has the focus, in
    /// percent up to `look::MAX_DIM`; 0 doesn't.
    pub dim: u32,
    /// The desktop compositor blurs what shows through the window while
    /// `opacity` lets it, where it can (see `look::desktop_blurs`).
    pub blur_behind: bool,
    /// The window blurs what's behind the dialogs over it, the palette and
    /// Go To among them, and the panes behind the expo.
    pub blur_dialogs: bool,
    /// The space between panes, and around a tab's panes, in pixels. With
    /// no gaps, a line parts the panes.
    pub gaps: u32,
    /// How round panes' corners are, in pixels, while there are gaps
    /// between them.
    pub corners: u32,
    /// The space around a built-in terminal's text, in pixels; 0 is VTE's
    /// own.
    pub terminal_padding: u32,
    /// How wide the focused pane's border is, in pixels, and the color it
    /// runs into from the accent color, `#rrggbb` or an accent color's
    /// name; empty for none.
    pub border: u32,
    pub border_gradient: String,
    /// How far the focused pane glows around its border, in pixels, while
    /// there's a gap around it to glow into.
    pub glow: u32,
    /// How see-through a pane is while another pane of its tab has the
    /// focus, and how much of its color it loses, in percent.
    pub fade: u32,
    pub desaturate: u32,
    /// How the focused pane's border goes to the pane the focus moves to.
    pub border_motion: BorderMotion,
    /// How fast Insulr's own animations run, in percent of their speed.
    pub animation_speed: u32,
    /// Panes glide to where a change to their tab puts them, one that
    /// opens coming out of the edge of the pane it's split from and one
    /// that closes fading; a stack's panes slide as another comes in
    /// front.
    pub animate_panes: bool,
    pub animate_stacks: bool,
    /// How many columns of a tab that scrolls sideways fit across it, so a
    /// new column's share of it, and the shares Alt+Shift+W steps a column
    /// through, in percent.
    pub scroll_columns: u32,
    pub column_widths: Vec<u32>,
    /// The side a tab's main pane starts on, in an arrangement with one,
    /// and its share of the tab, in percent.
    pub main_side: MainSide,
    pub main_share: u32,
    /// How many columns a grid starts with, rows following; 0 for about as
    /// many as it has rows.
    pub grid_columns: u32,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            sidebar: Sidebar::default(),
            sidebar_width: 0,
            sidebar_side: Side::Left,
            sidebar_meter: true,
            sidebar_queue: false,
            sidebar_brand: true,
            workspace_tabs: TabPlacement::Right,
            tabs_in_sidebar: SidebarTabs::Apart,
            tab_sidebar_hidden: false,
            tab_sidebar_width: 0,
            header_bar: HeaderBar::Windowed,
            arrangement: Arrangement::Scroll,
            edge_marks: true,
            wheel_by_column: true,
            sideways_scroll: true,
            usage_in_panes: false,
            usage_in_tabs: false,
            usage_in_workspaces: false,
            usage_in_profiles: false,
            usage_tabs_below: false,
            usage_cpu: true,
            usage_memory: true,
            usage_processes: true,
            usage_ports: true,
            pane_headers: PaneHeaders::Always,
            pane_headers_keep_room: false,
            pane_headers_off: Vec::new(),
            stack_tabs: StackTabs::Top,
            stack_tabs_width: 0,
            focus_follows_mouse: false,
            side_buttons: false,
            even_panes: EvenPanes::Off,
            split_alike: vec!["connection".into()],
            name_new_tabs: true,
            opacity: 100,
            chrome_opacity: 100,
            dim: 0,
            blur_behind: true,
            blur_dialogs: false,
            gaps: 6,
            corners: 8,
            terminal_padding: 8,
            border: crate::look::BORDER,
            border_gradient: String::new(),
            glow: 0,
            fade: 0,
            desaturate: 0,
            border_motion: BorderMotion::Glides,
            animation_speed: 100,
            animate_panes: true,
            animate_stacks: true,
            scroll_columns: 2,
            column_widths: vec![33, 50, 67, 100],
            main_side: MainSide::Left,
            main_share: 55,
            grid_columns: 0,
        }
    }
}

impl Layout {
    pub fn sidebar_right(&self) -> bool {
        self.sidebar_side == Side::Right
    }

    /// Whether `other` lays out the window's sidebars as this does.
    pub fn same_sidebars(&self, other: &Layout) -> bool {
        let sidebars = |l: &Layout| {
            (
                (l.sidebar, l.sidebar_width, l.sidebar_side, l.sidebar_meter, l.sidebar_queue, l.sidebar_brand),
                (l.workspace_tabs, l.tabs_in_sidebar, l.tab_sidebar_hidden, l.tab_sidebar_width),
            )
        };
        sidebars(self) == sidebars(other)
    }

    /// Whether `other` gives windows the same CSS as this (see
    /// `window::look_css`).
    pub fn same_look(&self, other: &Layout) -> bool {
        let look = |l: &Layout| {
            (
                (l.opacity, l.dim, l.blur_behind, l.blur_dialogs, l.gaps, l.corners, l.terminal_padding),
                (l.border, l.border_gradient.clone(), l.fade, l.desaturate, l.border_motion, l.animation_speed),
                l.chrome_opacity,
            )
        };
        look(self) == look(other)
    }

    /// The sidebar as it shows: full rather than compact while it lists
    /// tabs, which compact has no room for.
    pub fn sidebar_shown(&self) -> Sidebar {
        match self.sidebar {
            Sidebar::Compact if self.tabs_in_sidebar != SidebarTabs::Apart => Sidebar::Full,
            mode => mode,
        }
    }

    /// A workspace's tabs are in a sidebar rather than along the top.
    pub fn tab_sidebar(&self) -> bool {
        self.workspace_tabs != TabPlacement::Top
    }

    pub fn tab_sidebar_right(&self) -> bool {
        self.workspace_tabs == TabPlacement::Right
    }

    /// The header bar shows along the top while the window isn't
    /// fullscreen.
    pub fn has_header_bar(&self) -> bool {
        self.header_bar != HeaderBar::TopEdge
    }

    /// It shows in fullscreen too.
    pub fn fullscreen_header(&self) -> bool {
        self.header_bar == HeaderBar::Always
    }
}

impl WindowSettings {
    fn path() -> PathBuf {
        paths::config_dir().join("gui.toml")
    }

    /// Whether they've been saved: gui.toml is there.
    pub fn saved() -> bool {
        Self::path().exists()
    }

    /// Missing or broken files give the defaults; a broken file shouldn't
    /// stop the app from starting (see `load`).
    pub fn load() -> WindowSettings {
        load(&formats::GUI, &Self::path())
    }

    /// Saves them; that they can't be, as a newer Insulr wrote the file, is
    /// said once (see `save`).
    pub fn save(&self) -> Result<(), String> {
        self.try_save().map_err(Said::shown)
    }

    /// `save`, for what's said elsewhere than in a window.
    pub fn try_save(&self) -> Result<(), Said> {
        save(&formats::GUI, &Self::path(), self, false)
    }

    /// Saves them, saying each time why it can't, as a command must.
    pub fn save_or_say_why(&self) -> Result<(), Said> {
        save(&formats::GUI, &Self::path(), self, true)
    }

    /// Puts `profiles` in `profile_order`, those not in it after in
    /// insulrd's order (see `Status::profiles`), whatever order they were in.
    pub fn order_profiles(&self, profiles: &mut [ProfileStatus]) {
        profiles.sort_by_cached_key(|p| {
            let place = self.profile_order.iter().position(|id| *id == p.id).unwrap_or(usize::MAX);
            (place, p.id != DEFAULT_PROFILE, p.name.to_lowercase())
        });
    }
}

/// A profile's preferences, in its gui.toml.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The profile they belong to.
    #[serde(skip)]
    pub profile: String,
    /// The profile's color, an accent color's name (see
    /// `profiles::COLORS`) or `#rrggbb`, which tints the window's sidebar
    /// and bars; empty for none.
    pub color: String,
    /// The window's accent, for selections, the active pane and suggested
    /// buttons: an accent color's name, `#rrggbb`, or
    /// `profiles::DESKTOP_ACCENT`. Empty is the profile's color, or the
    /// desktop's accent without one.
    pub accent: String,
    /// The color and accent the profile dialog shows while it picks them,
    /// in place of `color` and `accent`; never saved.
    #[serde(skip)]
    pub previewing: Option<(String, String)>,
    /// The profile's symbolic icon; empty is a person.
    pub icon: String,
    pub theme: Theme,
    pub animations: Animations,
    pub browser: Browser,
    /// The profile application panes start Firefox, Chromium and the
    /// browsers like them with, unless the launcher says otherwise.
    pub app_browser_profile: AppProfile,
    /// The data folder they start VS Code, VSCodium and Zed with, unless
    /// the launcher says otherwise.
    pub editor_profile: AppProfile,
    /// Where browser panes start with their tabs.
    pub browser_tabs: BrowserTabs,
    pub search_engine: SearchEngine,
    /// The search URL for Other, with `%s` where the words go.
    pub custom_search: String,
    /// Named shared browser profiles besides the built-in "shared" one.
    pub shared_browser_profiles: Vec<String>,
    /// Workspace name -> default browser profile key (see
    /// `browser_profiles::BrowserProfile`).
    pub workspace_browser_profiles: BTreeMap<String, String>,
    /// Workspace name -> the color and icon its sidebar rows have.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub workspace_looks: BTreeMap<String, WorkspaceLook>,
    /// The profile's workspaces in the order the sidebar lists them, as
    /// dragged there. Those not in it follow, in the order insulrd gives.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub workspace_order: Vec<String>,
    /// The workspaces archived: out of the sidebar and its numbering until
    /// they're opened again, by name, the last archived last.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub archived_workspaces: Vec<String>,
    /// The workspaces whose connection's machine shows under Host, by name
    /// (see `hosts`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub workspace_hosts: Vec<String>,
    /// Other machines whose usage shows with this computer's in its windows
    /// (see `hosts`), as `[[usage_hosts]]`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub usage_hosts: Vec<OtherHost>,
    /// Machines left out of the meters at the foot of the sidebar: hosts
    /// by name, and this computer as "This computer". Resource Usage still
    /// shows them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hidden_hosts: Vec<String>,
    /// How its windows are laid out, as `[layout]`.
    pub layout: Layout,
    pub terminal: Terminal,
    /// What editor panes run; `None` leaves it to `editor::chosen`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub editor: Option<Editor>,
    /// Terminal color scheme id (see `schemes`); empty means the default.
    pub terminal_scheme: String,
    /// Color schemes made in Preferences, listed after the built-in ones.
    pub custom_schemes: Vec<schemes::Custom>,
    /// How much of the profile's color the built-in terminal's background
    /// takes, in percent; 0 keeps the scheme's.
    pub terminal_tint: u32,
    /// Pango font description for terminals; empty means the default.
    pub terminal_font: String,
    /// Lines terminals keep of what has scrolled out of view.
    pub terminal_scrollback: u32,
    /// How long a closed application pane's program has to close its
    /// windows before it's stopped, in seconds.
    pub app_stop_seconds: u32,
    /// Directories the file finder doesn't look in, by name.
    pub finder_skipped: Vec<String>,
    pub terminal_cursor: CursorShape,
    pub terminal_cursor_blink: CursorBlink,
    pub terminal_bell: Bell,
    pub terminal_mark: OutputMark,
    /// How long output stops before it marks the pane, while
    /// `terminal_mark` waits for it to settle.
    pub terminal_settle_seconds: f64,
    /// How long after a pane goes out of sight its output doesn't count,
    /// as the redraw a program does then.
    pub terminal_grace_seconds: f64,
    /// What a built-in terminal's pane is called, with `${title}` for the
    /// title its program sets (see `terminal::expand_title`); empty is
    /// `${title}`.
    pub terminal_title: String,
    /// Built-in terminals draw SIXEL images that programs print.
    pub terminal_sixel: bool,
    /// Where a full-screen program's background color shows besides
    /// behind its text.
    pub terminal_program_background: ProgramBackground,
    /// A picture behind built-in terminals' text; empty for none.
    pub terminal_background_image: String,
    pub terminal_image_fit: ImageFit,
    /// How much of the picture shows through the terminal's background
    /// color, in percent.
    pub terminal_image_opacity: u32,
    /// How far the picture is blurred, in pixels of a copy at most
    /// `terminal::BLURRED_SIZE` across; 0 isn't.
    pub terminal_image_blur: u32,
    /// When a paste asks first.
    pub paste_check: PasteCheck,
    /// What a click on a file's path does in the pane of a connection to
    /// another machine, for a connection whose source, or which itself,
    /// doesn't say.
    pub connection_file_links: FileLinks,
    /// A connection over ssh that drops is made again by itself, while
    /// ssh needs nobody to log in (see `reconnecting`).
    pub reconnect_dropped: bool,
    /// Pasting leaves out a `$` or `#` prompt, with the space after it, at
    /// the start of each line, as copied from instructions.
    pub paste_strip_prompt: bool,
    /// Pasting leaves out the spaces and line breaks the text ends with,
    /// so a copied line waits for Enter.
    pub paste_strip_trailing: bool,
    /// The paste dialog turns each tab into this many spaces; 0 keeps tabs.
    pub paste_tab_spaces: u32,
    /// The paste dialog turns Windows line endings into Unix ones.
    pub paste_unix_endings: bool,
    /// Typing a secret into a terminal presses Enter after it.
    pub secret_enter: bool,
    /// Programs in terminals can copy to the clipboard with OSC 52, as
    /// Neovim and tmux do over ssh, unless their pane says otherwise.
    pub terminal_copy: bool,
    /// The click that makes a terminal pane active reaches the terminal
    /// too, and a program there that reads the mouse acts on it.
    pub terminal_focus_click: bool,
    /// Which terminals share what's typed while their tab synchronizes
    /// input.
    pub sync_scope: SyncScope,
    /// A desktop notification says when a command finishes in a terminal
    /// out of sight, once it has run for `notify_command_seconds`.
    pub notify_command_done: bool,
    pub notify_command_seconds: u32,
    /// A desktop notification says when a program rings the bell in a
    /// terminal out of sight, or asks for attention in an application pane
    /// out of sight.
    pub notify_bell: bool,
    /// A terminal whose pane says to notify when it's quiet does so after
    /// it has shown nothing new for this long.
    pub notify_silence_seconds: u32,
    /// How its notifications are said while Insulr is in use, and what its
    /// notification history keeps.
    pub notifications: NotificationSettings,
    /// What it shows of what AI agents in its terminals say they're doing.
    pub agents: AgentSettings,
    /// How its windows show the panes that need attention.
    pub queue: QueueSettings,
    /// Patterns that make text in terminals a link to something.
    pub custom_links: Vec<CustomLink>,
    /// Patterns looked for in each line terminals print.
    pub triggers: Vec<Trigger>,
    /// Its panes are kept when Insulr closes: what runs in its terminals
    /// carries on under insulrd, and the next Insulr opens its terminals
    /// and viewers again in the tabs and splits they were in.
    pub keep_panes: bool,
    /// Closing one of its terminals ends what outlives the hang-up a
    /// second later: programs that ignore it, such as nohup jobs, and
    /// those that left the terminal's session. Its terminals are opened
    /// to leave them running otherwise.
    pub end_leftovers: bool,
    /// Pango font description for the interface; empty follows the desktop.
    pub interface_font: String,
    /// Width of browser panes' tab lists in pixels; 0 means the default.
    pub browser_tab_width: i32,
    /// New browser and application panes keep a fullscreen page or window
    /// (a video, say) in the pane instead of filling the screen with it.
    pub fullscreen_in_pane: bool,
    /// A program's new window opens in a pane of its own, stacked on the
    /// pane it came to. Off, it shows in that pane, and its windows menu
    /// switches between them.
    pub stack_new_windows: bool,
    /// What new viewers render Markdown with; each pane's menu switches it.
    pub markdown_renderer: MarkdownRenderer,
    /// Viewers scroll smoothly rather than a step at a time.
    pub viewer_smooth_scrolling: bool,
    /// The widest a viewer lays out a page, in CSS pixels, as GitHub's 980.
    pub viewer_page_width: u32,
    /// Viewers' pages fill the pane, however wide; each pane's menu
    /// switches it.
    pub viewer_full_width: bool,
    /// Long lines of code and source wrap in viewers rather than scroll
    /// sideways; each pane's menu switches it.
    pub viewer_wrap_lines: bool,
    /// What Other runs as the terminal: a command line, such as `foot` or
    /// `wezterm start --always-new-process`.
    pub custom_terminal: String,
    /// What goes between that and a command it's to run, such as `-e`;
    /// empty when the command goes straight after, as for foot.
    pub custom_terminal_exec: String,
    /// Panes start your shell as a login shell, which reads `~/.profile`,
    /// for a desktop whose display manager doesn't (see
    /// `terminal::shell_words`).
    pub login_shells: bool,
    /// The built-in terminal's bash and zsh load VTE's shell integration,
    /// vte.sh, and fish Insulr's, so they say when commands start and end
    /// and where they are (see `insulr_core::integration`).
    pub shell_integration: bool,
    /// What `TERM_PROGRAM` holds in built-in terminals, which programs
    /// read to know which terminal they're in; empty to leave it unset.
    /// With Insulr's own name, `TERM_PROGRAM_VERSION` is Insulr's version.
    pub term_program: String,
    /// What Other runs as the browser; a URL to open goes after it.
    pub custom_browser: String,
    /// Programs in a workspace's terminals open web pages in the
    /// workspace's browser: `BROWSER` names `insulr open browser --reuse` (see `opener`).
    pub browse_in_workspace: bool,
    /// So do those that run `xdg-open`: an `xdg-open` first on `PATH`
    /// hands it web addresses and the rest to the real one.
    pub xdg_open_in_workspace: bool,
    /// A workspace whose terminals connect to another machine has its own
    /// browser profile go through that machine, when the connection's
    /// source says how to tunnel there (see `tunnel`).
    pub browse_through_connection: bool,
    /// Agents in a workspace's terminals may use each of its browser
    /// panes, as Let Agents Use This Pane lets them use one. Only a person
    /// changes it, in Preferences (see `window::access`).
    pub agents_use_browser_panes: bool,
    /// Programs in a workspace's terminals edit files in an editor pane
    /// beside them: `EDITOR` and `VISUAL` name `insulr open editor --reuse --wait`.
    pub edit_in_workspace: bool,
    /// Programs that terminals start show their windows in application
    /// panes: the terminals' `WAYLAND_DISPLAY` names the socket Insulr
    /// listens on for them (see `ambient`).
    pub programs_in_panes: bool,
    /// Programs that connect to that socket are offered
    /// `ext_data_control_v1` and `zwlr_data_control_v1`, so `wl-copy` and
    /// `wl-paste` reach the clipboard without a window.
    pub programs_clipboard: bool,
    /// A program in an application pane that asks for every key, as remote
    /// desktops and games do, has Insulr's shortcuts at once; otherwise its
    /// pane's header asks first (see `app::shortcuts_changed`).
    pub programs_take_shortcuts: bool,
    /// X11 programs run in application panes, through an X display of the
    /// pane's own that xwayland-satellite serves, when it's installed.
    pub x11_in_panes: bool,
    /// Agents in a workspace's terminals may take screenshots of each of
    /// its application panes, as Let Agents Use This Pane lets them of
    /// one. Only a person changes it, in Preferences.
    pub agents_use_app_panes: bool,
    /// What Other runs as the editor; the folder goes after it unless it
    /// runs in a terminal, which starts in that folder.
    pub custom_editor: String,
    pub custom_editor_in_terminal: bool,
    /// What viewers show files with.
    pub viewer: Viewer,
    /// What Other runs as the viewer; the file goes after it.
    pub custom_viewer: String,
    pub custom_viewer_in_terminal: bool,
    /// The extensions of the files it takes, separated by spaces or commas;
    /// empty for every file. The built-in viewer shows the others.
    pub custom_viewer_types: String,
    /// The programs application panes' launchers have buttons for, those
    /// installed; `None` leaves it to `app::default_launchers`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launchers: Option<Vec<Launcher>>,
    /// Kinds of pane of the profile's own, as `[[pane_types]]`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pane_types: Vec<PaneType>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            profile: String::new(),
            color: String::new(),
            accent: String::new(),
            previewing: None,
            icon: String::new(),
            theme: Theme::default(),
            animations: Animations::default(),
            browser: Browser::default(),
            app_browser_profile: AppProfile::default(),
            editor_profile: AppProfile::default(),
            browser_tabs: BrowserTabs::default(),
            search_engine: SearchEngine::default(),
            custom_search: String::new(),
            shared_browser_profiles: Vec::new(),
            workspace_browser_profiles: BTreeMap::new(),
            workspace_looks: BTreeMap::new(),
            workspace_order: Vec::new(),
            archived_workspaces: Vec::new(),
            workspace_hosts: Vec::new(),
            usage_hosts: Vec::new(),
            hidden_hosts: Vec::new(),
            layout: Layout::default(),
            terminal: Terminal::default(),
            editor: None,
            terminal_scheme: String::new(),
            custom_schemes: Vec::new(),
            terminal_tint: 10,
            terminal_font: String::new(),
            terminal_scrollback: DEFAULT_SCROLLBACK,
            app_stop_seconds: 5,
            finder_skipped: ["node_modules", "target", "__pycache__", "venv", "dist", "build"]
                .map(String::from)
                .to_vec(),
            terminal_cursor: CursorShape::default(),
            terminal_cursor_blink: CursorBlink::default(),
            terminal_bell: Bell::default(),
            terminal_mark: OutputMark::default(),
            terminal_settle_seconds: 2.0,
            terminal_grace_seconds: 2.0,
            terminal_title: String::new(),
            terminal_sixel: true,
            terminal_program_background: ProgramBackground::default(),
            terminal_background_image: String::new(),
            terminal_image_fit: ImageFit::default(),
            terminal_image_opacity: 30,
            terminal_image_blur: 0,
            paste_check: PasteCheck::default(),
            connection_file_links: FileLinks::default(),
            reconnect_dropped: true,
            paste_strip_prompt: false,
            paste_strip_trailing: false,
            paste_tab_spaces: 0,
            paste_unix_endings: true,
            secret_enter: false,
            terminal_copy: true,
            terminal_focus_click: false,
            sync_scope: SyncScope::default(),
            notify_command_done: true,
            notify_command_seconds: 10,
            notify_bell: false,
            notify_silence_seconds: 10,
            notifications: NotificationSettings::default(),
            agents: AgentSettings::default(),
            queue: QueueSettings::default(),
            custom_links: Vec::new(),
            triggers: Vec::new(),
            keep_panes: true,
            end_leftovers: true,
            interface_font: String::new(),
            browser_tab_width: 0,
            fullscreen_in_pane: false,
            stack_new_windows: true,
            markdown_renderer: MarkdownRenderer::default(),
            viewer_smooth_scrolling: true,
            viewer_page_width: 980,
            viewer_full_width: false,
            viewer_wrap_lines: false,
            custom_terminal: String::new(),
            custom_terminal_exec: String::new(),
            login_shells: false,
            shell_integration: true,
            term_program: crate::terminal::TERM_PROGRAM.into(),
            custom_browser: String::new(),
            browse_in_workspace: true,
            xdg_open_in_workspace: true,
            browse_through_connection: true,
            agents_use_browser_panes: false,
            edit_in_workspace: false,
            programs_in_panes: true,
            programs_clipboard: true,
            programs_take_shortcuts: false,
            x11_in_panes: true,
            agents_use_app_panes: false,
            custom_editor: String::new(),
            custom_editor_in_terminal: false,
            viewer: Viewer::default(),
            custom_viewer: String::new(),
            custom_viewer_in_terminal: false,
            custom_viewer_types: String::new(),
            launchers: None,
            pane_types: Vec::new(),
        }
    }
}

impl Settings {
    fn path(profile: &str) -> PathBuf {
        paths::profile_dir(profile).join("gui.toml")
    }

    /// Missing or broken files give the defaults (see `load`).
    pub fn load(profile: &str) -> Settings {
        Settings { profile: profile.into(), ..load(&formats::PROFILE_GUI, &Self::path(profile)) }
    }

    /// Settings for the new profile `profile` that start as these do,
    /// without what belongs to this one alone: its look, which browser
    /// profiles its workspaces use, and the person's leave for agents to
    /// use every browser or application pane.
    pub fn copied_to(&self, profile: &str) -> Settings {
        Settings {
            profile: profile.into(),
            color: String::new(),
            accent: String::new(),
            previewing: None,
            icon: String::new(),
            shared_browser_profiles: Vec::new(),
            workspace_browser_profiles: BTreeMap::new(),
            workspace_looks: BTreeMap::new(),
            workspace_order: Vec::new(),
            archived_workspaces: Vec::new(),
            workspace_hosts: Vec::new(),
            agents_use_browser_panes: false,
            agents_use_app_panes: false,
            ..self.clone()
        }
    }

    /// `names`, the profile's workspaces, in the sidebar's order.
    pub fn in_workspace_order<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        let mut names: Vec<&str> = names.into_iter().collect();
        // Stable, so those not in the order keep insulrd's.
        names.sort_by_key(|name| self.workspace_order.iter().position(|n| n == name).unwrap_or(usize::MAX));
        names
    }

    /// Saves them; that they can't be, as a newer Insulr wrote the file, is
    /// said once (see `save`).
    pub fn save(&self) -> Result<(), String> {
        self.try_save().map_err(Said::shown)
    }

    /// `save`, for what a command does too.
    pub fn try_save(&self) -> Result<(), Said> {
        self.save_as(false)
    }

    /// Saves them, saying each time why it can't, as a command must.
    pub fn save_or_say_why(&self) -> Result<(), Said> {
        self.save_as(true)
    }

    fn save_as(&self, every_time: bool) -> Result<(), Said> {
        if self.profile.is_empty() {
            // Translators: Why a preference isn't saved. Comes after a colon,
            // in lower case if your language has it so there.
            return Err(said!("these settings belong to no profile"));
        }
        save(&formats::PROFILE_GUI, &Self::path(&self.profile), self, every_time)
    }

    /// Whether the custom viewer takes the file at `path`.
    pub fn custom_viewer_takes(&self, path: &std::path::Path) -> bool {
        if self.viewer != Viewer::Custom || self.custom_viewer.trim().is_empty() || path.is_dir() {
            return false;
        }
        let types: Vec<String> = self
            .custom_viewer_types
            .split([' ', ',', ';'])
            .map(|t| t.trim().trim_start_matches('.').to_lowercase())
            .filter(|t| !t.is_empty())
            .collect();
        let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        types.is_empty() || types.contains(&extension)
    }

    /// `terminal_settle_seconds`, within reason.
    pub fn settle(&self) -> std::time::Duration {
        seconds(self.terminal_settle_seconds, 0.1)
    }

    /// `terminal_grace_seconds`, within reason.
    pub fn grace(&self) -> std::time::Duration {
        seconds(self.terminal_grace_seconds, 0.0)
    }

    /// The color and accent the profile shows: those the profile dialog
    /// picks while it's open, else its own.
    pub fn look_colors(&self) -> (&str, &str) {
        match &self.previewing {
            Some((color, accent)) => (color, accent),
            None => (&self.color, &self.accent),
        }
    }

    /// The built-in terminal's colors in the dark or light style: its
    /// scheme's, with `terminal_tint` percent of the profile's color mixed
    /// into the background.
    pub fn terminal_colors(&self, dark: bool) -> schemes::Variant {
        let mut colors = schemes::variant(&self.terminal_scheme, &self.custom_schemes, dark);
        let tint = crate::profiles::color(self.look_colors().0).filter(|_| self.terminal_tint > 0);
        if let Some(tint) = tint {
            colors.background = schemes::mix(&colors.background, tint, self.terminal_tint);
        }
        colors
    }

    pub fn terminal_font(&self) -> String {
        if self.terminal_font.is_empty() { default_terminal_font() } else { self.terminal_font.clone() }
    }

    /// Sets the interface font for this process, or goes back to the
    /// desktop's when empty.
    pub fn apply_interface_font(&self) {
        let Some(gtk_settings) = gtk::Settings::default() else { return };
        if self.interface_font.is_empty() {
            gtk_settings.reset_property("gtk-font-name");
        } else {
            gtk_settings.set_gtk_font_name(Some(&self.interface_font));
        }
    }
}

/// `value` seconds, at least `least` and at most an hour; 2 when it isn't a
/// number, as a hand-edited file can make it.
fn seconds(value: f64, least: f64) -> std::time::Duration {
    let value = if value.is_finite() { value.clamp(least, 3600.0) } else { 2.0 };
    std::time::Duration::from_secs_f64(value)
}

thread_local! {
    /// What `load` couldn't read, to show once the app can.
    static PROBLEMS: RefCell<Vec<String>> = RefCell::default();
    /// What's been told of each file, so that each thing is told once.
    static TOLD: RefCell<HashSet<(PathBuf, Told)>> = RefCell::default();
    /// What `load` passed over in each file, which `save` writes back.
    static KEPT: RefCell<HashMap<PathBuf, formats::Kept>> = RefCell::default();
}

/// What's told of a settings file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Told {
    /// It isn't TOML, and was copied to `<name>.bad`.
    Broken,
    /// It has keys whose values this Insulr can't read.
    Skipped,
    /// A newer Insulr wrote it.
    Newer,
}

/// Whether `told` of `path` is to be told: the first time.
fn first_time(path: &Path, told: Told) -> bool {
    TOLD.with(|t| t.borrow_mut().insert((path.to_path_buf(), told)))
}

/// Reads `path`, a file of `format`'s kind, or gives the defaults when it's
/// missing. A key whose value this Insulr can't read, such as a choice
/// only a newer one has, is passed over as an unknown key is, and keeps
/// its default; `save` writes both back as they were. A file that isn't
/// TOML is copied beside itself as `<name>.bad` first, so the next save,
/// of the defaults, doesn't lose what was in it. One from a newer Insulr
/// is read for what this one knows of it, and isn't saved over (see
/// `save`). What's wrong waits in `take_problems`, once for each file.
fn load<T: DeserializeOwned + Serialize + Default>(format: &Format, path: &Path) -> T {
    let Ok(text) = fs::read_to_string(path) else {
        KEPT.with(|k| k.borrow_mut().remove(path));
        return T::default();
    };
    let named = PathBuf::from(shown(path));
    let read = match formats::lenient::<T>(format, &named, &text) {
        Ok(read) => read,
        Err(e) => {
            KEPT.with(|k| k.borrow_mut().remove(path));
            if first_time(path, Told::Broken) {
                let bad = path.with_extension("toml.bad");
                let copied = fs::copy(path, &bad);
                let copy = shown(&bad);
                let problem = match copied {
                    Ok(_) => gettext!(
                        // Translators: {error} says what's wrong, with the
                        // file's name before it.
                        "{error}. The defaults are used in its place, and it's kept as {copy}.",
                        error = e,
                        copy,
                    ),
                    Err(copying) => gettext!(
                        "{error}. The defaults are used in its place, and copying it to {copy} failed: {copying}.",
                        error = e,
                        copy,
                        copying,
                    ),
                };
                PROBLEMS.with(|p| p.borrow_mut().push(problem));
            }
            return T::default();
        }
    };
    if let Some(newer) = &read.newer {
        if first_time(path, Told::Newer) {
            let problem = gettext!(
                // Translators: {newer} says that a newer Insulr wrote the
                // file, and to upgrade this one.
                "{newer}. Until then, this one uses what it knows of the file and saves no changes to it.",
                newer,
            );
            PROBLEMS.with(|p| p.borrow_mut().push(problem));
        }
    } else if !read.skipped.is_empty() && first_time(path, Told::Skipped) {
        let problem = ngettext!(
            // Translators: {skipped} is what couldn't be read, each with where
            // it is in the file.
            "{skipped}. This Insulr uses its default in place of what it can't read, which is left in the file as it is.",
            "{skipped}. This Insulr uses their defaults in place of what it can't read, which are left in the file as \
             they are.",
            read.skipped.len(),
            skipped = i18n::clauses(&read.skipped),
        );
        PROBLEMS.with(|p| p.borrow_mut().push(problem));
    }
    KEPT.with(|k| k.borrow_mut().insert(path.to_path_buf(), read.kept));
    read.value
}

/// `path` with the home folder as `~`.
fn shown(path: &Path) -> String {
    match path.strip_prefix(gtk::glib::home_dir()) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// The settings files that couldn't be read since this was last asked.
pub fn take_problems() -> Vec<String> {
    PROBLEMS.with(|p| p.take())
}

/// Writes `value` to `path`, a file of `format`'s kind, with what `load`
/// passed over in it put back. A file a newer Insulr wrote isn't saved
/// over. That's said each time with `every_time`, as a command must say
/// it, and otherwise once for the app: by `load`, or by the first save
/// after it was written.
fn save(format: &Format, path: &Path, value: &impl Serialize, every_time: bool) -> Result<(), Said> {
    let kept = KEPT.with(|k| k.borrow().get(path).cloned()).unwrap_or_default();
    let (text, kept) = formats::text_keeping(format, value, &kept).map_err(|e| Said::from(e.to_string()))?;
    let e = match formats::write(format, path, &text) {
        Ok(()) => {
            KEPT.with(|k| k.borrow_mut().insert(path.to_path_buf(), kept));
            return Ok(());
        }
        Err(e) => e,
    };
    match e.downcast::<Newer>() {
        Ok(newer) if first_time(path, Told::Newer) || every_time => {
            // Translators: {newer} says that a newer Insulr wrote the file,
            // and to upgrade this one.
            Err(said!("{newer}. Changes to it aren't saved.", newer = Newer { path: shown(path).into(), ..newer }))
        }
        Ok(_) => Ok(()),
        Err(e) => Err(format!("{e:#}").into()),
    }
}

/// The desktop's monospace font, as libadwaita reads it from the settings
/// portal or GSettings.
pub fn default_terminal_font() -> String {
    let font = adw::StyleManager::default().monospace_font_name();
    if font.is_empty() { "Monospace 11".into() } else { font.into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn profiles_keep_the_order_they_were_dragged_into() {
        let status = |ids: &[&str]| -> Vec<ProfileStatus> {
            ids.iter().map(|id| ProfileStatus { id: id.to_string(), name: id.to_string() }).collect()
        };
        let ids = |profiles: &[ProfileStatus]| profiles.iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        // Without an order, insulrd's: the default profile first, then by
        // name, whatever order they were in.
        let mut profiles = status(&["d", "b", "default", "c"]);
        WindowSettings::default().order_profiles(&mut profiles);
        assert_eq!(ids(&profiles), ["default", "b", "c", "d"]);
        // Those not in it, a profile created since among them, follow in
        // insulrd's order, not the one they were last put in, and one
        // deleted since is passed over.
        let window = WindowSettings {
            profile_order: vec!["c".into(), "gone".into(), "default".into()],
            ..WindowSettings::default()
        };
        let mut profiles = status(&["d", "default", "c", "b"]);
        window.order_profiles(&mut profiles);
        assert_eq!(ids(&profiles), ["c", "default", "b", "d"]);
        let text = toml::to_string(&window).unwrap();
        assert_eq!(toml::from_str::<WindowSettings>(&text).unwrap().profile_order, window.profile_order);
    }

    #[test]
    fn workspaces_keep_the_order_they_were_dragged_into() {
        let settings = Settings { workspace_order: vec!["c".into(), "a".into()], ..Settings::default() };
        // Those not in it follow, as insulrd lists them.
        assert_eq!(settings.in_workspace_order(["a", "b", "c", "d"]), ["c", "a", "b", "d"]);
        let mut settings = settings;
        settings.workspace_looks.insert("a".into(), WorkspaceLook { color: "teal".into(), icon: String::new() });
        let text = toml::to_string(&settings).unwrap();
        assert_eq!(toml::from_str::<Settings>(&text).unwrap().workspace_looks, settings.workspace_looks);
        // A new profile's copy has neither.
        let copy = settings.copied_to("other");
        assert!(copy.workspace_order.is_empty() && copy.workspace_looks.is_empty());
    }

    #[test]
    fn arrangements_go_by_the_names_commands_and_files_give() {
        assert_eq!(Arrangement::named("main-stack"), Some(Arrangement::MainStack));
        assert_eq!(Arrangement::named("main_stack"), Some(Arrangement::MainStack));
        assert_eq!(Arrangement::named("spiral"), None);
        for way in Arrangement::ALL {
            assert_eq!(Arrangement::named(way.name()), Some(*way));
            assert_eq!(way.places(), !matches!(way, Arrangement::Scroll | Arrangement::Manual));
        }
        // Each has a key of its own on the card that arranges a tab.
        let mut keys: Vec<char> = Arrangement::ALL.iter().map(|way| way.key()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), Arrangement::ALL.len());
        assert_eq!(MainSide::named("up"), Some(MainSide::Top));
        assert_eq!(MainSide::named("bottom"), Some(MainSide::Bottom));
        assert_eq!(MainSide::named("middle"), None);
        let stack_tabs = |text: &str| toml::from_str::<Settings>(text).unwrap().layout.stack_tabs;
        assert_eq!(stack_tabs("[layout]\nstack_tabs = \"right\"\n"), StackTabs::Right);
        assert_eq!(stack_tabs("[layout]\nstack_tabs = \"accordion\"\n"), StackTabs::Accordion);
        // A stack's button steps through every way to show it and back.
        let mut shown = StackTabs::Top;
        for _ in StackTabs::ALL {
            shown = shown.next();
        }
        assert_eq!(shown, StackTabs::Top);
    }

    #[test]
    fn editors_by_name() {
        let profile: Settings = toml::from_str("editor = \"vscode\"").unwrap();
        assert_eq!(profile.editor, Some(Editor::VsCode));
        for editor in Editor::ALL {
            let text = toml::to_string(&Settings { editor: Some(editor), ..Settings::default() }).unwrap();
            assert!(text.contains(&format!("editor = \"{}\"", editor.name())), "{text}");
        }
        // unpicked, it's left out
        assert!(!toml::to_string(&Settings::default()).unwrap().lines().any(|l| l.starts_with("editor ")));
    }

    #[test]
    fn animations_by_name() {
        assert_eq!(Settings::default().animations, Animations::System);
        assert_eq!(toml::from_str::<Settings>("animations = \"off\"").unwrap().animations, Animations::Off);
        for &a in Animations::ALL {
            assert_eq!(Animations::from_name(a.name()), a);
            let text = toml::to_string(&Settings { animations: a, ..Settings::default() }).unwrap();
            assert!(text.contains(&format!("animations = \"{}\"", a.name())), "{text}");
        }
    }

    #[test]
    fn choices_round_trip() {
        let settings = Settings {
            terminal_cursor: CursorShape::Ibeam,
            terminal_cursor_blink: CursorBlink::Off,
            terminal_bell: Bell::Sound,
            terminal_mark: OutputMark::Settled,
            terminal_settle_seconds: 4.5,
            terminal_grace_seconds: 0.0,
            search_engine: SearchEngine::Custom,
            custom_search: "https://s.example/?q=%s".into(),
            markdown_renderer: MarkdownRenderer::GitHub,
            ..Settings::default()
        };
        let text = toml::to_string(&settings).unwrap();
        assert!(text.contains("terminal_cursor = \"ibeam\"") && text.contains("search_engine = \"custom\""), "{text}");
        assert!(
            text.contains("markdown_renderer = \"github\"") && text.contains("terminal_mark = \"settled\""),
            "{text}"
        );
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), settings);
        // files from before them get the defaults
        let old: Settings = toml::from_str("theme = \"dark\"\n").unwrap();
        assert_eq!(
            (old.terminal_cursor, old.terminal_cursor_blink, old.terminal_bell, old.search_engine),
            (CursorShape::Block, CursorBlink::System, Bell::Off, SearchEngine::Google)
        );
        assert_eq!(old.terminal_mark, OutputMark::Immediate);
        assert_eq!((old.settle(), old.grace()), (Duration::from_secs(2), Duration::from_secs(2)));
        let odd = Settings { terminal_settle_seconds: -1.0, terminal_grace_seconds: f64::NAN, ..Settings::default() };
        assert_eq!((odd.settle(), odd.grace()), (Duration::from_millis(100), Duration::from_secs(2)));
        assert_eq!(MarkdownRenderer::from_name("github"), MarkdownRenderer::GitHub);
        assert_eq!(Bell::from_name("nonsense"), Bell::Off);
    }

    #[test]
    fn terminal_extras_round_trip() {
        let settings = Settings {
            terminal_title: "${directory_name}".into(),
            terminal_background_image: "/tmp/sea.png".into(),
            terminal_image_fit: ImageFit::Tile,
            terminal_image_opacity: 50,
            paste_check: PasteCheck::Lines,
            paste_strip_prompt: true,
            custom_links: vec![CustomLink { pattern: r"JIRA-(\d+)".into(), command: "https://jira/$1".into() }],
            triggers: vec![Trigger {
                pattern: "password for".into(),
                action: TriggerAction::Secret,
                parameter: String::new(),
            }],
            ..Settings::default()
        };
        let text = toml::to_string_pretty(&settings).unwrap();
        assert!(text.contains("paste_check = \"lines\"") && text.contains("action = \"secret\""), "{text}");
        assert!(text.contains("terminal_image_fit = \"tile\"") && text.contains("[[custom_links]]"), "{text}");
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), settings);
        // files from before them get the defaults
        let old: Settings = toml::from_str("theme = \"dark\"\n").unwrap();
        assert_eq!((old.terminal_image_opacity, old.terminal_sixel), (30, true));
        assert_eq!((old.layout.opacity, old.layout.dim), (100, 0));
        let layout = Layout { opacity: 85, dim: 40, ..Layout::default() };
        let usage_hosts = vec![OtherHost { name: "devbox".into(), command: "ssh devbox sh".into() }];
        let profile = Settings { layout, usage_hosts, ..Settings::default() };
        assert_eq!(toml::from_str::<Settings>(&toml::to_string(&profile).unwrap()).unwrap(), profile);
        assert_eq!(
            (old.paste_check, old.notify_command_done, old.notify_command_seconds),
            (PasteCheck::Sudo, true, 10)
        );
        assert!(old.custom_links.is_empty() && old.triggers.is_empty());
        assert_eq!(old.agents, AgentSettings::default());
        let quiet =
            toml::from_str::<Settings>("[agents]\nenabled = false\nsound_done = true\nblocked_color = \"#ff0000\"\n")
                .unwrap();
        assert_eq!(
            (quiet.agents.enabled, quiet.agents.working, quiet.agents.sound_blocked, quiet.agents.sound_done),
            (false, true, false, true)
        );
        assert_eq!((quiet.agents.color("blocked"), quiet.agents.color("done")), (Some("#ff0000"), None));
        // Those retired still load, as what they were is drawn otherwise
        // now: the mark's style, the border and the workspace's dot, and
        // new output's color.
        let retired = toml::from_str::<Settings>(
            "[agents]\nshape = \"dots\"\nborder = false\nworkspace_dot = false\nsaid_in_pane = false\n",
        )
        .unwrap();
        assert_eq!(retired.agents, AgentSettings::default());
        let queue =
            toml::from_str::<Settings>("[queue]\ncount = \"count\"\nnew_output = false\nnew_color = \"#00ff00\"\n")
                .unwrap()
                .queue;
        assert_eq!((queue.count, queue.new_output), (QueueCount::Count, false));
        assert_eq!(old.queue, QueueSettings::default());
        assert_eq!((old.queue.count, old.queue.new_output), (QueueCount::Marks, true));
        let said = toml::from_str::<Settings>(
            "[notifications]\nin_use = \"desktop\"\nprograms = \"said\"\nkeep = false\ndays = 30\n",
        )
        .unwrap()
        .notifications;
        assert_eq!(
            (said.in_use, said.programs, said.keep, said.days),
            (InUse::Desktop, ProgramNotifications::Said, false, 30)
        );
        assert_eq!((said.toast_seconds, said.under_workspace), (3, true));
        assert_eq!(
            (old.notifications.in_use, old.notifications.programs, old.notifications.keep, old.notifications.days),
            (InUse::History, ProgramNotifications::Kept, true, 7)
        );
        // What Escape does in a peek or a preview is every profile's, as
        // shortcuts are.
        assert_eq!(toml::from_str::<WindowSettings>("peek_escape = \"pane\"\n").unwrap().peek_escape, PeekEscape::Pane);
        assert_eq!(WindowSettings::default().peek_escape, PeekEscape::Closes);
    }

    #[test]
    fn browser_tabs_by_name() {
        let tabs = |text: &str| toml::from_str::<Settings>(text).unwrap().browser_tabs;
        assert_eq!(tabs("browser_tabs = \"hidden\"\n"), BrowserTabs::Hidden);
        assert_eq!(tabs(""), BrowserTabs::Top);
        let saved = toml::to_string(&Settings { browser_tabs: BrowserTabs::Off, ..Settings::default() }).unwrap();
        assert!(saved.contains("browser_tabs = \"off\""), "{saved}");
        // the pane's button steps through all but Off
        let mut seen = vec![BrowserTabs::Top];
        while seen.len() < 5 && seen.last().unwrap().next() != BrowserTabs::Top {
            seen.push(seen.last().unwrap().next());
        }
        assert_eq!(seen, [BrowserTabs::Top, BrowserTabs::Left, BrowserTabs::Right, BrowserTabs::Hidden]);
    }

    #[test]
    fn terminals_take_a_tint_of_the_color_shown() {
        let scheme = schemes::variant("", &[], true).background;
        let mut settings = Settings { color: "#ffffff".into(), terminal_tint: 0, ..Settings::default() };
        assert_eq!(settings.terminal_colors(true).background, scheme);
        settings.terminal_tint = 100;
        assert_eq!(settings.terminal_colors(true).background, "#ffffff");
        // The profile dialog's pick shows while it's open, and isn't saved.
        settings.previewing = Some(("#000000".into(), String::new()));
        assert_eq!(settings.terminal_colors(true).background, "#000000");
        assert!(!toml::to_string(&settings).unwrap().contains("#000000"));
        settings.previewing = None;
        settings.color.clear();
        assert_eq!(settings.terminal_colors(true).background, scheme);
    }

    #[test]
    fn copies_leave_what_is_the_profiles_own() {
        let from = Settings {
            profile: "work".into(),
            color: "blue".into(),
            accent: "orange".into(),
            icon: "briefcase-symbolic".into(),
            terminal_scrollback: 9000,
            terminal_bell: Bell::Mark,
            shared_browser_profiles: vec!["sso".into()],
            workspace_browser_profiles: BTreeMap::from([("app".into(), "shared:sso".into())]),
            ..Settings::default()
        };
        assert_eq!(
            from.copied_to("home"),
            Settings {
                profile: "home".into(),
                terminal_scrollback: 9000,
                terminal_bell: Bell::Mark,
                ..Settings::default()
            }
        );
    }

    /// A directory of its own for a test, empty.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("insulr-settings-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files_in(dir: &Path) -> Vec<String> {
        let mut files: Vec<String> =
            fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        files.sort();
        files
    }

    #[test]
    fn broken_files_are_kept_and_told_once() {
        let dir = scratch("broken");
        let (path, bad) = (dir.join("gui.toml"), dir.join("gui.toml.bad"));
        let broken = "theme = \"light\"\nterminal_scrollback = \n";
        fs::write(&path, broken).unwrap();
        let load = |path: &Path| load::<Settings>(&formats::PROFILE_GUI, path);
        assert_eq!(load(&path), Settings::default());
        assert_eq!(fs::read_to_string(&bad).unwrap(), broken);
        let problems = take_problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("gui.toml, line 2: ") && problems[0].contains("gui.toml.bad"), "{problems:?}");
        // loaded again, it isn't told again
        assert_eq!(load(&path), Settings::default());
        assert!(take_problems().is_empty());
        // good and missing files say nothing
        fs::write(&path, "theme = \"light\"\n").unwrap();
        assert_eq!(load(&path).theme, Theme::Light);
        assert_eq!(load(&dir.join("missing.toml")), Settings::default());
        assert!(take_problems().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_value_this_insulr_cant_read_leaves_the_rest() {
        let dir = scratch("skipped");
        let path = dir.join("gui.toml");
        let file = "version = 1\ntheme = \"sepia\"\nterminal_scrollback = 9000\nfrom_the_future = true\n\n[layout]\n\
                    sidebar = \"floating\"\ngaps = 3\n";
        fs::write(&path, file).unwrap();
        let mut settings = load::<Settings>(&formats::PROFILE_GUI, &path);
        assert_eq!((settings.theme, settings.terminal_scrollback), (Theme::default(), 9000));
        assert_eq!((settings.layout.sidebar, settings.layout.gaps), (Layout::default().sidebar, 3));
        let problems = take_problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("gui.toml, line 2: theme: unknown variant `sepia`"), "{problems:?}");
        assert!(problems[0].contains("gui.toml, line 7: layout.sidebar: unknown variant `floating`"), "{problems:?}");
        // told once, and with no copy: saving keeps what it couldn't read
        assert_eq!(load::<Settings>(&formats::PROFILE_GUI, &path), settings);
        assert!(take_problems().is_empty());
        settings.terminal_scrollback = 100;
        save(&formats::PROFILE_GUI, &path, &settings, false).unwrap();
        let saved: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["theme"].as_str(), Some("sepia"));
        assert_eq!(saved["from_the_future"].as_bool(), Some(true));
        assert_eq!(saved["layout"]["sidebar"].as_str(), Some("floating"));
        assert_eq!(saved["terminal_scrollback"].as_integer(), Some(100));
        // until it's set here
        settings.theme = Theme::Light;
        save(&formats::PROFILE_GUI, &path, &settings, false).unwrap();
        let saved: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["theme"].as_str(), Some("light"));
        assert_eq!(saved["layout"]["sidebar"].as_str(), Some("floating"));
        assert_eq!(files_in(&dir), ["gui.toml"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_from_a_newer_insulr_are_read_and_left_alone() {
        let dir = scratch("newer");
        let path = dir.join("gui.toml");
        let newer = "version = 99\ntheme = \"light\"\nfrom_the_future = true\nanimations = \"wild\"\n";
        fs::write(&path, newer).unwrap();
        let mut settings = load::<Settings>(&formats::PROFILE_GUI, &path);
        assert_eq!(settings.theme, Theme::Light);
        let problems = take_problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("gui.toml: it's in format 99, from a newer Insulr"), "{problems:?}");
        // told once, it's saved over neither now nor later, and the app says
        // nothing more, while a command says why each time
        settings.theme = Theme::Dark;
        for _ in 0..2 {
            assert_eq!(save(&formats::PROFILE_GUI, &path, &settings, false), Ok(()));
            let said = save(&formats::PROFILE_GUI, &path, &settings, true).unwrap_err().english();
            assert!(said.contains("gui.toml: it's in format 99") && said.ends_with("aren't saved."), "{said}");
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), newer);
        assert!(take_problems().is_empty());
        assert_eq!(files_in(&dir), ["gui.toml"]);
        // one written since it was read is told of, once
        let other = dir.join("other.toml");
        fs::write(&other, "theme = \"light\"\n").unwrap();
        let mut settings = load::<Settings>(&formats::PROFILE_GUI, &other);
        fs::write(&other, newer).unwrap();
        settings.theme = Theme::Dark;
        let said = save(&formats::PROFILE_GUI, &other, &settings, false).unwrap_err().english();
        assert!(
            said.contains("other.toml: it's in format 99") && said.ends_with("Changes to it aren't saved."),
            "{said}"
        );
        assert_eq!(save(&formats::PROFILE_GUI, &other, &settings, false), Ok(()));
        assert_eq!(fs::read_to_string(&other).unwrap(), newer);
        // and one that was broken when it was read, too
        let broken = dir.join("broken.toml");
        fs::write(&broken, "theme = \n").unwrap();
        let settings = load::<Settings>(&formats::PROFILE_GUI, &broken);
        assert_eq!(take_problems().len(), 1);
        fs::write(&broken, newer).unwrap();
        let said = save(&formats::PROFILE_GUI, &broken, &settings, false).unwrap_err().english();
        assert!(said.contains("broken.toml: it's in format 99"), "{said}");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Each released format of each file reads as it did, with nothing in
    /// it passed over: no key renamed or taken away, and no value that no
    /// longer reads. `v1.toml` has every key the first format had, each
    /// with another value than its default, and `v1-empty.toml` none, which
    /// pins the defaults.
    #[test]
    fn every_released_version_loads() {
        let here = env!("CARGO_MANIFEST_DIR");
        formats::fixtures::released_lenient::<WindowSettings>(here, &formats::GUI, &[]);
        // What the state cues no longer draw: the marks' style, the agent's
        // border, the dot on a workspace's icon and new output's color.
        let retired = ["agents.shape", "agents.border", "agents.workspace_dot", "queue.new_color"];
        formats::fixtures::released_lenient::<Settings>(here, &formats::PROFILE_GUI, &retired);
    }

    #[test]
    fn files_from_before_schemes_scrollback_and_launchers_load() {
        let old: Settings = toml::from_str("terminal_scheme = \"nord\"\nterminal_font = \"Monospace 12\"\n").unwrap();
        assert_eq!(old.terminal_scheme, "nord");
        assert_eq!((old.terminal_scrollback, old.custom_schemes.len(), old.launchers.as_ref()), (4096, 0, None));
        assert_eq!(
            old,
            Settings {
                terminal_scheme: old.terminal_scheme.clone(),
                terminal_font: "Monospace 12".into(),
                ..Settings::default()
            }
        );
        // left to the defaults, launchers aren't written
        assert!(!toml::to_string(&Settings::default()).unwrap().contains("launchers"));
    }

    #[test]
    fn pane_types_round_trip() {
        let settings = Settings {
            pane_types: vec![
                PaneType {
                    name: "Lazygit".into(),
                    key: "G".into(),
                    command: "lazygit".into(),
                    ask_before_closing: false,
                    ..PaneType::default()
                },
                PaneType { name: "Files".into(), command: "nautilus".into(), terminal: false, ..PaneType::default() },
            ],
            ..Settings::default()
        };
        let text = toml::to_string_pretty(&settings).unwrap();
        assert!(text.contains("[[pane_types]]"), "{text}");
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), settings);
        // left out, it runs in a terminal
        let typed: Settings = toml::from_str("[[pane_types]]\nname = \"htop\"\ncommand = \"htop\"\n").unwrap();
        assert!(typed.pane_types[0].terminal && typed.pane_types[0].ask_before_closing);
        assert!(!toml::to_string(&Settings::default()).unwrap().contains("pane_types"));
        let words = |command: &str| PaneType { command: command.into(), ..PaneType::default() }.words();
        assert_eq!(words(" htop -d '1 0' "), ["htop", "-d", "1 0"]);
        assert_eq!(words("  "), [""; 0]);
        // sh says what's wrong with one that isn't whole
        assert_eq!(words("tail -f 'my log"), ["sh", "-c", "tail -f 'my log"]);
        let key = |k: &str| PaneType { key: k.into(), ..PaneType::default() }.key();
        assert_eq!(
            (key("G"), key(" 7 "), key(""), key("gg"), key("!"), key("é")),
            (Some('g'), Some('7'), None, None, None, None)
        );
    }

    #[test]
    fn schemes_and_launchers_round_trip() {
        let mut custom = schemes::copy("dracula", &[]);
        custom.set(false, schemes::Slot::Foreground, "#102030".into());
        let settings = Settings {
            terminal_scheme: custom.id.clone(),
            custom_schemes: vec![custom],
            terminal_scrollback: 20_000,
            launchers: Some(vec![
                Launcher { label: "Files".into(), command: "nautilus --new-window".into() },
                Launcher { label: "Firefox".into(), command: "firefox -P work".into() },
            ]),
            ..Settings::default()
        };
        let text = toml::to_string_pretty(&settings).unwrap();
        assert!(text.contains("[[custom_schemes]]") && text.contains("[[launchers]]"), "{text}");
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), settings);
        // an emptied list stays empty rather than going back to the defaults
        let none = Settings { launchers: Some(Vec::new()), ..Settings::default() };
        assert_eq!(toml::from_str::<Settings>(&toml::to_string(&none).unwrap()).unwrap().launchers, Some(Vec::new()));
    }
}
