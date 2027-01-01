//! Main windows: sidebar (host view, workspaces, meters) | per-workspace
//! tabbed pane views. Each shows one profile at a time (see `profiles`):
//! that profile's Host view and workspaces, in its color. Windows keep
//! their own tabs for each view, and share the rest (see `Shared`).

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use insulr_core::api::{Client, Refused, Request, Status, WorkspaceStatus, code};
use insulr_core::{DEFAULT_PROFILE, Workspace, paths, terminals};

use crate::app;
use crate::browser::{self, Listeners};
use crate::cheatsheet::{self, Cheatsheet};
use crate::cli;
use crate::connection::{self, Elsewhere};
use crate::daemon::{self, Event};
use crate::data::{Key, keep};
use crate::expo::{self, Expo};
use crate::hosts;
use crate::i18n::{self, Said, Text, gettext, gettext_noop, headed, ngettext, pgettext, pgettext_noop, said};
use crate::panes::{self, Arranged, Called, Command, Direction, Host, Kind, Shape, Spot, Zone};
use crate::profiles::Profile;
use crate::programs;
use crate::settings::{
    Arrangement, BorderMotion, Choice, Editor, HeaderBar, Layout, MainSide, PaneType, PeekEscape, SPLIT_TYPES, Side,
    Sidebar, SidebarTabs, StackTabs, SyncScope, TabPlacement, Theme, WindowSettings, WorkspaceLook,
};
use crate::shortcuts::{self, Run, Shortcut};
use crate::switcher::{self, Switcher};
use crate::tablist::{self, TabList};
use crate::tabtree::{Place, Step};
use crate::tour::{self, Tour};
use crate::transition::{self, Transition};
use crate::{
    dialogs, editor, glide, look, notify, palette, profiles, settings, sketch, strip, tabtitle, terminal, typing,
    usage, viewer,
};
use leaving::{in_popover, outer_popover, stray};

pub mod access;
mod apps;
pub mod asking;
#[cfg(feature = "capture")]
mod capture;
pub mod closing;
pub mod control;
mod downloads;
mod follow;
mod history;
pub mod hotkey;
pub mod hover;
mod layouts;
mod leaving;
pub mod manage;
mod marks;
mod mixed;
pub mod notes;
mod opening;
mod peek;
mod preferring;
mod prefix;
pub mod presets;
mod queue;
mod screenshot;
pub mod search;
mod sending;
mod shown;
pub mod storybook;
mod trail;
pub mod tray;
mod unused;

pub use apps::{adopt, app_from_command_line, settings_for};
pub use control::browser_from_terminal;
pub use downloads::{file_name as download_name, follow as follow_downloads};
pub use history::{program_failed, record_said, say_aloud, say_in_window, withdraw_toast};
pub use layouts::layout_from_command_line;
pub use marks::{attach_tab_row, indicator_is_cue, show_on_rows as show_tab_rows};
pub use opening::{Answer, Shown, browse_from_terminal, edit_from_terminal, open_link, opens_link};
pub use peek::{AfterPreview, Left};
pub use queue::BELL_ICON;
pub use screenshot::screenshot;
pub use shown::shown;

/// The view for terminals and browsers on this computer; each profile has
/// its own (see `host_key`). Not a valid workspace name, so it can't collide
/// with one.
pub const HOST: &str = browser::HOST_WORKSPACE;

/// A profile's Host view, among the views.
fn host_key(profile: &str) -> String {
    format!("{HOST}:{profile}")
}

fn is_host(view: &str) -> bool {
    view.starts_with(HOST)
}

/// The shortcut that lists the panes in the queue.
const QUEUE: &str = "attention-queue";

/// Leaves out of `status`, which a host's insulrd sent, what its
/// workspaces' connections would run on this computer (see `far::ours`).
fn commands_from_here(status: &mut Status) {
    status.workspaces.iter_mut().filter_map(|w| w.connection.as_mut()).for_each(crate::far::ours);
}
/// The shortcuts that list the notification history, and that go to the
/// pane of the latest notification not read yet.
const HISTORY: &str = "notification-history";
const LATEST_UNREAD: &str = "latest-unread";
/// The shortcuts that have Go To, the queue and the expo list every
/// profile's panes or only this profile's, and in a preview, that go to
/// its pane, and in a preview or a peek, that move it here or close it.
pub const ALL_PROFILES: &str = "all-profiles";
/// What the dialog that asks before quitting says first.
const QUIT_HEADING: &str = "Quit Insulr?";
const PREVIEW_GO_TO: &str = "preview-go-to";
const PEEK_MOVE_HERE: &str = "peek-move-here";
pub const PEEK_CLOSE: &str = "peek-close";
const NEW_PEEK: &str = "new-peek";
const SHOW_KEPT_PEEK: &str = "show-kept-peek";
/// The same for the pane of a kind hidden last, each kind called what
/// `insulr open` calls it.
const SHOW_KEPT_TERMINAL: &str = "show-kept-terminal";
const SHOW_KEPT_LOCAL: &str = "show-kept-local";
const SHOW_KEPT_BROWSER: &str = "show-kept-browser";
const SHOW_KEPT_APP: &str = "show-kept-app";
const SHOW_KEPT_VIEWER: &str = "show-kept-viewer";
const SHOW_KEPT_EDITOR: &str = "show-kept-editor";
const SHOW_KEPT_CONNECTION: &str = "show-kept-connection";

/// The installed app's icon name, for when the debug build has none of its own.
const APP_ICON: &str = "dev.insulr.Insulr";
const SIDEBAR_WIDTH: i32 = 260;

const fn bind(
    id: &'static str,
    section: Text,
    title: Text,
    accels: &'static str,
    action: fn(&Rc<App>, usize) -> bool,
) -> Shortcut {
    Shortcut { id, section, title, accels, digits: false, run: Run::Window(action), left_to: "", called: None }
}

/// A shortcut for window action `win.<name>`.
const fn action(id: &'static str, section: Text, title: Text, accels: &'static str, name: &'static str) -> Shortcut {
    Shortcut { id, section, title, accels, digits: false, run: Run::Action(name), left_to: "", called: None }
}

/// A shortcut for an action of browser panes.
const fn in_browser(id: &'static str, title: Text, accels: &'static str, name: &'static str) -> Shortcut {
    Shortcut { id, section: BROWSERS, title, accels, digits: false, run: Run::Pane(name), left_to: "", called: None }
}

/// A shortcut for an action of viewer panes.
const fn in_viewer(id: &'static str, title: Text, accels: &'static str, name: &'static str) -> Shortcut {
    Shortcut { id, section: VIEWERS, title, accels, digits: false, run: Run::Pane(name), left_to: "", called: None }
}

const PANES: Text = gettext_noop("Panes");
const TABS: Text = gettext_noop("Tabs, workspaces, and profiles");
const WINDOW: Text = gettext_noop("Window");
const TERMINALS: Text = gettext_noop("Terminals");
const TERMINALS_AND_BROWSERS: Text = gettext_noop("Terminals and browsers");
const BROWSERS: Text = gettext_noop("Browsers");
const VIEWERS: Text = gettext_noop("Viewers");
const ALT_DIGITS: &str = "<Alt>1 <Alt>2 <Alt>3 <Alt>4 <Alt>5 <Alt>6 <Alt>7 <Alt>8 <Alt>9";
const CONTROL_DIGITS: &str =
    "<Control>1 <Control>2 <Control>3 <Control>4 <Control>5 <Control>6 <Control>7 <Control>8 <Control>9";
const CONTROL_ALT_DIGITS: &str = "<Control><Alt>1 <Control><Alt>2 <Control><Alt>3 <Control><Alt>4 <Control><Alt>5 \
                                  <Control><Alt>6 <Control><Alt>7 <Control><Alt>8 <Control><Alt>9";
const CONTROL_SHIFT_DIGITS: &str = "<Control><Shift>1 <Control><Shift>2 <Control><Shift>3 <Control><Shift>4 \
                                    <Control><Shift>5 <Control><Shift>6 <Control><Shift>7 <Control><Shift>8 \
                                    <Control><Shift>9";
const SPLIT_IDS: [(&str, Direction); 4] = [
    ("split-right", Direction::Right),
    ("split-down", Direction::Down),
    ("split-left", Direction::Left),
    ("split-up", Direction::Up),
];
/// The split along the pane's longer side.
const SPLIT_AUTO: &str = "split-auto";
const MOVE_IDS: [(&str, Direction); 4] = [
    ("move-pane-right", Direction::Right),
    ("move-pane-down", Direction::Down),
    ("move-pane-left", Direction::Left),
    ("move-pane-up", Direction::Up),
];
/// The switches for showing resource usage in the window: their actions
/// and settings.
const USAGE_IN: [(&str, LayoutSwitch); 4] = [
    ("usage-in-panes", |l| &mut l.usage_in_panes),
    ("usage-in-tabs", |l| &mut l.usage_in_tabs),
    ("usage-in-workspaces", |l| &mut l.usage_in_workspaces),
    ("usage-in-profiles", |l| &mut l.usage_in_profiles),
];
/// The switches for which figures those show, and how.
const USAGE_FIGURES: [(&str, LayoutSwitch); 5] = [
    ("usage-tabs-below", |l| &mut l.usage_tabs_below),
    ("usage-cpu", |l| &mut l.usage_cpu),
    ("usage-memory", |l| &mut l.usage_memory),
    ("usage-processes", |l| &mut l.usage_processes),
    ("usage-ports", |l| &mut l.usage_ports),
];
/// The switches for how tabs that scroll sideways do.
const STRIP_SWITCHES: [(&str, LayoutSwitch); 1] = [("edge-marks", |l| &mut l.edge_marks)];
/// The switches for how panes and tabs behave.
const PANE_SWITCHES: [(&str, LayoutSwitch); 3] = [
    ("pane-headers-keep-room", |l| &mut l.pane_headers_keep_room),
    (FOCUS_FOLLOWS_MOUSE, |l| &mut l.focus_follows_mouse),
    ("name-new-tabs", |l| &mut l.name_new_tabs),
];
/// One of a window's layout settings that's on or off.
type LayoutSwitch = fn(&mut Layout) -> &mut bool;
const FOCUS_FOLLOWS_MOUSE: &str = "focus-follows-mouse";
const PASS_SHORTCUTS: &str = "pass-shortcuts";
const PANE_TAKES_KEYS: &str = "pane-takes-keys";
const PANE_KEEPS_KEYS: &str = "pane-keeps-keys";
const SYNC_INPUT: &str = "sync-input";
const ROTATE_TAB: &str = "rotate-tab";
const ROTATE_TAB_BACK: &str = "rotate-tab-back";
const TAB_COLOR: &str = "tab-color";
const RESIZE: &str = "resize-pane";
const GO_TO_WORKSPACE: &str = "go-to-workspace";
const GO_TO_TAB: &str = "go-to-tab";
const NEW_TAB: &str = "new-terminal-tab";
const SCROLLING_TAB: &str = "scrolling-tab";
/// The shortcut that arranges the tab's panes, and what a tab's menu has
/// under Arrange: the arrangements and the main pane's sides to pick,
/// which stay open as one is picked (see `arrange_menu`).
const ARRANGE: &str = "arrange";
const ARRANGE_MENU: &str = "arrange-choices";
const NEW_CHILD_TAB: &str = "new-child-tab";
const NEW_SIBLING_TAB: &str = "new-sibling-tab";
const HIDE_TAB_SIDEBAR: &str = "hide-tab-sidebar";
const TABS_IN_SIDEBAR: &str = "tabs-in-sidebar";
const UNUSED_WORKSPACES: &str = "unused-workspaces";
const CHANGE_KIND: &str = "change-pane-kind";
/// The keys that have the next key do what a shortcut does, as tmux's
/// prefix does (see `prefix`).
pub const PREFIX: &str = "prefix";
const RESTART_DAEMON: &str = "restart-daemon";
const COPY_DEBUG_INFO: &str = "copy-debug-info";
const ABOUT: &str = "about";
/// The line under the Arrange button's pictures that says what one does.
const ARRANGE_ABOUT: &str = "arrange-about";

/// On a tab whose closing was asked about already, by closing its last
/// pane.
const CLOSE_ASKED: Key<bool> = Key::new("insulr-close-asked");

/// How often where the kept panes are is looked at, to write it down when
/// it has changed. What a crash loses is what changed since.
const SESSION_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// How long an insulrd started for the panes to bring back gets to answer
/// before Insulr opens without them, whether the app or the service's
/// socket started it.
const INSULRD_STARTS_WITHIN: std::time::Duration = std::time::Duration::from_millis(1500);
/// How long an insulrd gets otherwise.
const INSULRD_ANSWERS_WITHIN: std::time::Duration = std::time::Duration::from_millis(500);
/// How long insulrd can't be reached before the banner says so, as one that
/// starts or restarts is there again by then.
const INSULRD_AWAY_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// What a switcher goes back through (see `switcher`), and its shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    Pane,
    Tab,
    Workspace,
    Profile,
}

impl Level {
    const ALL: [Level; 4] = [Level::Pane, Level::Tab, Level::Workspace, Level::Profile];

    fn id(self) -> &'static str {
        match self {
            Level::Pane => "recent-pane",
            Level::Tab => "recent-tab",
            Level::Workspace => "recent-workspace",
            Level::Profile => "recent-profile",
        }
    }

    /// What its switcher's list says first.
    fn heading(self) -> String {
        match self {
            Level::Pane => gettext("Recent panes"),
            Level::Tab => gettext("Recent tabs"),
            Level::Workspace => gettext("Recent workspaces"),
            Level::Profile => gettext("Recent profiles"),
        }
    }

    /// What going back to the one used last, `title`, is called.
    fn back_to(self, title: &str) -> String {
        match self {
            Level::Pane => gettext!("Back to the pane used last: {title}", title),
            Level::Tab => gettext!("Back to the tab used last: {title}", title),
            Level::Workspace => gettext!("Back to the workspace used last: {title}", title),
            Level::Profile => gettext!("Back to the profile used last: {title}", title),
        }
    }
}

/// Everything the keyboard can do, in the order Preferences and the
/// shortcuts dialog list them. The splits open a terminal once their keys
/// are let go, or another kind of pane by its letter meanwhile.
pub const SHORTCUTS: &[Shortcut] = &[
    bind(
        "split-right",
        PANES,
        headed!("Split right|: a terminal, or hold the keys for other kinds and more splits"),
        "<Control><Alt>r",
        |a, i| a.start_split("split-right", i, Direction::Right),
    ),
    bind(
        "split-down",
        PANES,
        headed!("Split down|: a terminal, or hold the keys for other kinds and more splits"),
        "<Control><Alt>d",
        |a, i| a.start_split("split-down", i, Direction::Down),
    ),
    bind("split-left", PANES, headed!("Split left|, picking the kind of pane the same way"), "", |a, i| {
        a.start_split("split-left", i, Direction::Left)
    }),
    bind("split-up", PANES, headed!("Split up|, picking the kind of pane the same way"), "", |a, i| {
        a.start_split("split-up", i, Direction::Up)
    }),
    bind(
        SPLIT_AUTO,
        PANES,
        headed!(
            "Split along the pane's longer side, right when it's wider than it's tall and down otherwise|, picking the kind \
         of pane the same way",
        ),
        "",
        |a, i| a.start_split(SPLIT_AUTO, i, a.active_leaf().map_or(Direction::Right, |leaf| panes::longer_side(&leaf))),
    )
    .called(gettext_noop("Split along the pane's longer side")),
    bind(
        panes::STACK_ID,
        PANES,
        headed!(
            "Stack a new pane on this one, each with a tab in its header|: a terminal, or hold the keys for other kinds",
        ),
        "<Control><Alt>s",
        |a, i| a.start_chord(panes::STACK_ID, i, Spot::Stacked),
    ),
    bind(
        panes::STACK_UNDER_ID,
        PANES,
        headed!(
            // Translators: The new pane's tab is indented under this pane's, as
            // the tab of a page opened from a link is under the tab of the page
            // with the link.
            "Stack a new pane on this one|, its tab under this one's as a link's page is under its opener's: a terminal, or \
         hold the keys for other kinds",
        ),
        "<Control><Alt><Shift>s",
        |a, i| a.start_chord(panes::STACK_UNDER_ID, i, Spot::Under),
    ),
    // Page Up and Down as for tabs and workspaces, with Alt for the tabs
    // of a stack.
    bind(
        "next-stacked-pane",
        PANES,
        headed!("Next pane in the stack|, without leaving it"),
        "<Alt>Page_Down",
        |a, _| a.cycle_stacked(1),
    ),
    bind(
        "previous-stacked-pane",
        PANES,
        headed!("Previous pane in the stack|, without leaving it"),
        "<Alt>Page_Up",
        |a, _| a.cycle_stacked(-1),
    ),
    bind(
        panes::TABS_ID,
        PANES,
        headed!(
            "How the stack shows its panes|: as tabs along the header, down the left, or down the right, or as an accordion",
        ),
        "",
        |a, _| a.active_leaf().is_some_and(|l| panes::step_tabs(&l)),
    ),
    // Firefox and Chromium switch their own tabs with these.
    bind(
        "next-pane",
        PANES,
        headed!("Next pane|, in number order, through each stack's panes on the way"),
        "<Control>Tab",
        |a, _| a.cycle_pane(1),
    )
    .left_to("app"),
    bind(
        "previous-pane",
        PANES,
        gettext_noop("Previous pane"),
        "<Control><Shift>Tab <Control><Shift>ISO_Left_Tab",
        |a, _| a.cycle_pane(-1),
    )
    .left_to("app"),
    Shortcut {
        id: "go-to-pane",
        section: PANES,
        title: gettext_noop("Go to pane 1–9 (the number in its header)"),
        accels: ALT_DIGITS,
        digits: true,
        run: Run::Window(|a, i| a.goto_pane(i)),
        left_to: "",
        called: None,
    },
    // Alt+Space is GNOME's window menu.
    bind(
        "recent-pane",
        PANES,
        headed!("Back to the pane used last|: hold the keys and press them again to go further back"),
        "<Alt><Shift>space",
        |a, i| a.recent(Level::Pane, i),
    ),
    bind(
        "focus-back",
        PANES,
        headed!("Back to the pane the focus was in before|, in whichever tab or workspace"),
        "<Alt>bracketleft",
        |a, _| a.go_along_trail(-1),
    ),
    bind("focus-forward", PANES, gettext_noop("Forward again, after going back"), "<Alt>bracketright", |a, _| {
        a.go_along_trail(1)
    }),
    // None by default: every key a terminal's program may want is its own.
    bind(
        "leave-pane",
        PANES,
        headed!(
            // Translators: Tab is a key.
            "Move the focus out of the pane|: to the sidebar, then the tabs, the header bar, and back, where Tab and the \
         arrows go on",
        ),
        "",
        |a, _| a.leave_pane(),
    ),
    // And with the letters vim moves by. They never go through the panes
    // of a stack, which Ctrl+Tab and Alt+Page Up and Down do.
    bind("focus-left", PANES, gettext_noop("Move to the pane on the left"), "<Alt>Left <Alt>h", |a, _| {
        a.move_focus(Direction::Left)
    }),
    bind("focus-right", PANES, gettext_noop("Move to the pane on the right"), "<Alt>Right <Alt>l", |a, _| {
        a.move_focus(Direction::Right)
    }),
    bind("focus-up", PANES, gettext_noop("Move to the pane above"), "<Alt>Up <Alt>k", |a, _| {
        a.move_focus(Direction::Up)
    }),
    bind("focus-down", PANES, gettext_noop("Move to the pane below"), "<Alt>Down <Alt>j", |a, _| {
        a.move_focus(Direction::Down)
    }),
    bind(
        "move-pane-right",
        PANES,
        headed!(
            "Move the pane right|: swap it, or hold the keys and pick its place with the arrows, as dragging it does",
        ),
        "<Alt><Shift>Right",
        |a, i| a.start_move("move-pane-right", i, Direction::Right),
    ),
    bind(
        "move-pane-left",
        PANES,
        headed!("Move the pane left|, picking its place the same way"),
        "<Alt><Shift>Left",
        |a, i| a.start_move("move-pane-left", i, Direction::Left),
    ),
    bind(
        "move-pane-up",
        PANES,
        headed!("Move the pane up|, picking its place the same way"),
        "<Alt><Shift>Up",
        |a, i| a.start_move("move-pane-up", i, Direction::Up),
    ),
    bind(
        "move-pane-down",
        PANES,
        headed!("Move the pane down|, picking its place the same way"),
        "<Alt><Shift>Down",
        |a, i| a.start_move("move-pane-down", i, Direction::Down),
    ),
    // Not with Ctrl+Alt, whose arrows GNOME takes for its workspaces.
    bind(
        RESIZE,
        PANES,
        headed!(
            "Resize panes|: tapped, the tab's panes get equal shares; held, the arrows move the active pane's dividers",
        ),
        "<Alt><Shift>s",
        |a, i| a.start_resize(i),
    ),
    bind("equalize-panes", PANES, gettext_noop("Give the tab's panes equal shares"), "", |a, _| a.equalize_panes()),
    bind(
        "edit-or-view",
        PANES,
        headed!(
            "Switch a viewer to an editor on the file it shows|, or an editor to a viewer on its file, and back",
        ),
        "<Alt><Shift>e",
        |a, _| a.active_leaf().is_some_and(|l| a.toggle_edit_view(&l)),
    ),
    bind(
        CHANGE_KIND,
        PANES,
        headed!(
            "Change the pane to another kind|, keeping it to change back to: hold the keys and press T, B, A, V, E, or C, \
         or tap them to go back to the kind it was",
        ),
        "<Alt><Shift>c",
        |a, i| a.start_kind_chord(i),
    ),
    bind(
        "column-width",
        PANES,
        headed!(
            "In a tab that scrolls sideways, step the pane's column through a third, half, two thirds, and all of the tab|; \
         in one arranged with a main pane, step that pane's share",
        ),
        "<Alt><Shift>w",
        |a, _| a.active_leaf().is_some_and(|l| panes::step_column_width(&l)),
    ),
    action(
        SYNC_INPUT,
        PANES,
        headed!("Synchronize input|: typing in one of the tab's terminals types in all of them"),
        "",
        SYNC_INPUT,
    ),
    bind(
        ROTATE_TAB,
        PANES,
        headed!(
            "Turn the tab's panes a quarter turn clockwise|: those side by side end up one above the other, and the other \
         way round. In a tab arranged with a main pane, that pane goes to the next side; in a grid or a monocle, \
         each pane moves along one place",
        ),
        "<Alt><Shift>r",
        |a, _| a.tab_root().is_some_and(|root| a.rotate_tab(&root, true)),
    ),
    bind(
        ROTATE_TAB_BACK,
        PANES,
        headed!(
            "Turn the tab's panes a quarter turn anticlockwise|, or in an arranged tab, the other way from clockwise",
        ),
        "",
        |a, _| a.tab_root().is_some_and(|root| a.rotate_tab(&root, false)),
    ),
    bind("maximize-pane", PANES, gettext_noop("Maximize or restore the pane"), "<Control><Shift>x", |a, _| {
        a.tour.happened(tour::ARRANGE);
        a.active_leaf().map(|l| panes::toggle_maximize(&l)).is_some()
    }),
    bind(
        "maximize-pane-row",
        PANES,
        headed!("Maximize the pane across its row|, hiding only the panes beside it, or restore them"),
        "",
        |a, _| a.active_leaf().is_some_and(|l| panes::toggle_maximize_along(&l, Some(gtk::Orientation::Horizontal))),
    ),
    bind(
        "maximize-pane-column",
        PANES,
        headed!("Maximize the pane down its column|, hiding only the panes above and below it, or restore them"),
        "",
        |a, _| a.active_leaf().is_some_and(|l| panes::toggle_maximize_along(&l, Some(gtk::Orientation::Vertical))),
    ),
    action("restore-panes", PANES, headed!("Restore every maximized pane|, in every tab"), "", "restore-panes"),
    bind("close-pane", PANES, gettext_noop("Close the pane"), "<Control><Shift>w", |a, _| {
        a.active_leaf().map(|l| a.close_pane(&l)).is_some()
    }),
    bind("rename-pane", PANES, gettext_noop("Rename the pane"), "<Shift>F2", |a, _| {
        a.active_leaf().map(|l| dialogs::rename_pane(a, &l)).is_some()
    }),
    bind(
        "copy-pane-reference",
        PANES,
        headed!("Copy the pane's ID|, which commands take: the id of its terminal, or else its number"),
        "",
        |a, _| a.active_leaf().map(|l| a.copy_reference(&l)).is_some(),
    ),
    bind(
        "send-selection",
        PANES,
        headed!(
            "Paste the selection|, in a terminal or a viewer, into another terminal of the workspace, picked from a list",
        ),
        "",
        |a, _| a.active_leaf().map(|l| a.send_selection(&l)).is_some(),
    ),
    bind("pane-menu", PANES, gettext_noop("Open the pane's ⋮ menu"), "<Alt><Shift>m", |a, _| {
        a.active_leaf().is_some_and(|l| panes::open_menu(&l))
    }),
    bind(
        "toggle-pane-header",
        PANES,
        headed!("Hide the pane's header|, leaving it to show at the pane's top edge, or show it again"),
        "",
        |a, _| a.active_leaf().map(|l| panes::toggle_header(&l)).is_some(),
    ),
    bind("move-pane-to-new-tab", PANES, gettext_noop("Move the pane to a new tab"), "", |a, _| {
        a.active_leaf().is_some_and(|l| a.move_to_tab(&l, None))
    }),
    bind("move-pane-to-new-window", PANES, gettext_noop("Move the pane to a new window"), "", |a, _| {
        a.active_leaf().is_some_and(|l| a.pane_to_new_window(&l))
    }),
    bind(
        "pop-out-pane",
        PANES,
        headed!("Pop the pane out to a window of its own|, which a screen share can pick by itself"),
        "",
        |a, _| a.active_leaf().map(|l| a.pop_out_pane(&l)).is_some(),
    ),
    bind(
        NEW_TAB,
        TABS,
        headed!("New tab|: a terminal, or hold the keys and press B, A, V, E, or C for another kind"),
        "<Control><Shift>t",
        |a, i| a.start_tab_chord(NEW_TAB, i, TabPlace::End),
    ),
    bind("new-browser-tab", TABS, gettext_noop("New browser tab"), "<Control><Shift>b", |a, _| {
        a.new_tab(Kind::Browser)
    }),
    bind("new-app-tab", TABS, gettext_noop("New application tab"), "", |a, _| a.new_tab(Kind::App)),
    bind("new-viewer-tab", TABS, gettext_noop("New viewer tab"), "", |a, _| a.new_tab(Kind::Viewer)),
    bind("new-editor-tab", TABS, gettext_noop("New editor tab"), "", |a, _| a.new_tab(Kind::Editor)),
    bind("new-connection-tab", TABS, gettext_noop("New connection tab"), "", |a, _| a.new_tab(Kind::Connection)),
    // Ctrl+. and Ctrl+, as in browser panes, with Shift as for the other
    // tabs.
    bind(
        NEW_CHILD_TAB,
        TABS,
        headed!("New tab under this one|, in the tab sidebar: a terminal, or hold the keys to pick its kind"),
        "<Control><Shift>greater",
        |a, i| a.start_tab_chord(NEW_CHILD_TAB, i, TabPlace::Child),
    ),
    bind(
        NEW_SIBLING_TAB,
        TABS,
        headed!("New tab beside this one|: a terminal, or hold the keys to pick its kind"),
        "<Control><Shift>less",
        |a, i| a.start_tab_chord(NEW_SIBLING_TAB, i, TabPlace::Sibling),
    ),
    bind("previous-tab", TABS, gettext_noop("Previous tab"), "<Control>Page_Up", |a, _| a.switch_tab(-1)),
    bind("next-tab", TABS, gettext_noop("Next tab"), "<Control>Page_Down", |a, _| a.switch_tab(1)),
    // Ctrl and a digit switch a browser pane's own tabs. Ctrl+Shift, as
    // for the tab used last, whose switcher also takes a tab's number.
    Shortcut {
        id: GO_TO_TAB,
        section: TABS,
        title: gettext_noop("Go to tab 1–9, numbered in the tab sidebar while the modifiers are held"),
        accels: CONTROL_SHIFT_DIGITS,
        digits: true,
        run: Run::Window(|a, i| a.go_to_tab(i)),
        left_to: "",
        called: Some(gettext_noop("Go to tab 1–9")),
    },
    bind(
        "recent-tab",
        TABS,
        headed!(
            "Back to the tab used last|: hold the keys and press them again to go further back, or a number for that tab",
        ),
        "<Control><Shift>space",
        |a, i| a.recent(Level::Tab, i),
    ),
    bind(
        "move-tab-left",
        TABS,
        headed!("Move the tab left|, or up in the tab sidebar with the tabs under it"),
        "<Alt><Shift>Page_Up",
        |a, _| a.move_tab(Step::Up),
    ),
    bind(
        "move-tab-right",
        TABS,
        headed!("Move the tab right|, or down in the tab sidebar with the tabs under it"),
        "<Alt><Shift>Page_Down",
        |a, _| a.move_tab(Step::Down),
    ),
    // Translators: Indents the tab, as a child of the one above it.
    bind("indent-tab", TABS, headed!("Put the tab under the one above it|, in the tab sidebar"), "", |a, _| {
        a.move_tab(Step::In)
    }),
    bind(
        "outdent-tab",
        TABS,
        // Translators: Undoes "Put the tab under the one above it", so the tab
        // is as far in as the one it was under.
        headed!("Take the tab out from under its parent|, in the tab sidebar"),
        "",
        |a, _| a.move_tab(Step::Out),
    ),
    bind("rename-tab", TABS, gettext_noop("Rename the tab"), "F2", |a, _| a.rename_selected_tab()),
    bind("tab-menu", TABS, gettext_noop("Open the tab's menu"), "<Alt><Shift>t", |a, _| a.open_shown_tab_menu()),
    action(
        SCROLLING_TAB,
        TABS,
        headed!("Scroll the tab's panes sideways in columns|, as niri does, or stop"),
        "",
        SCROLLING_TAB,
    ),
    bind(
        ARRANGE,
        TABS,
        headed!(
            "Arrange the tab's panes|: hold the keys and press a letter for an arrangement, or in a tab with a main pane \
         an arrow for its side, or tap them to go back to the arrangement it had",
        ),
        "<Alt><Shift>a",
        |a, i| a.start_arrange_chord(i),
    ),
    bind(
        "arrange-scroll",
        TABS,
        gettext_noop("Arrange the tab's panes in columns that scroll sideways"),
        "",
        |a, _| a.arrange_shown(Arrangement::Scroll),
    ),
    bind(
        "arrange-main-stack",
        TABS,
        gettext_noop("Arrange the tab's panes with a main pane, the others sharing the rest of the tab"),
        "",
        |a, _| a.arrange_shown(Arrangement::MainStack),
    ),
    bind(
        "arrange-deck",
        TABS,
        gettext_noop("Arrange the tab's panes with a main pane, the others in one stack beside it"),
        "",
        |a, _| a.arrange_shown(Arrangement::Deck),
    ),
    bind("arrange-grid", TABS, gettext_noop("Arrange the tab's panes in a grid of equal shares"), "", |a, _| {
        a.arrange_shown(Arrangement::Grid)
    }),
    bind("arrange-monocle", TABS, gettext_noop("Arrange the tab's panes in one stack"), "", |a, _| {
        a.arrange_shown(Arrangement::Monocle)
    }),
    bind(
        "arrange-manual",
        TABS,
        headed!("Leave the tab's panes where they are|, to lay out by hand"),
        "",
        |a, _| a.arrange_shown(Arrangement::Manual),
    ),
    bind("more-main-panes", TABS, headed!("One more main pane|, in a tab arranged with one"), "", |a, _| {
        a.change_mains(1)
    }),
    bind("fewer-main-panes", TABS, headed!("One main pane fewer|, in a tab arranged with one"), "", |a, _| {
        a.change_mains(-1)
    }),
    bind(
        "promote-pane",
        PANES,
        headed!("Make the pane the main pane of its tab|, in a tab arranged with one"),
        "",
        |a, _| a.promote_pane(),
    ),
    action(
        "pop-out-tab",
        TABS,
        headed!("Pop the tab out to a window of its own|, which a screen share can pick by itself"),
        "",
        "pop-out-tab",
    ),
    action("tab-to-new-window", TABS, gettext_noop("Move the tab to a new window"), "", "tab-to-new-window"),
    action(
        "save-tab-layout",
        TABS,
        headed!("Save the tab as a layout|, its panes and what each runs, to apply to any tab"),
        "",
        "save-tab-layout",
    ),
    action("close-tab", TABS, gettext_noop("Close the tab"), "", "close-tab"),
    bind("previous-workspace", TABS, gettext_noop("Previous workspace"), "<Control><Alt>Page_Up", |a, _| {
        a.switch_workspace(-1)
    }),
    bind("next-workspace", TABS, gettext_noop("Next workspace"), "<Control><Alt>Page_Down", |a, _| {
        a.switch_workspace(1)
    }),
    Shortcut {
        id: GO_TO_WORKSPACE,
        section: TABS,
        title: gettext_noop("Go to workspace 1–9, numbered in the sidebar while the modifiers are held"),
        accels: CONTROL_ALT_DIGITS,
        digits: true,
        run: Run::Window(|a, i| a.go_to_workspace(i)),
        left_to: "",
        called: Some(gettext_noop("Go to workspace 1–9")),
    },
    // Translators: Host is the name of the entry for this computer, which
    // stays as it is.
    bind("go-to-host", TABS, gettext_noop("Go to Host"), "<Control><Alt>0", |a, _| {
        a.select(HOST);
        true
    }),
    bind(
        "recent-workspace",
        TABS,
        headed!("Back to the workspace used last|: hold the keys and press them again to go further back"),
        "<Control><Alt>space",
        |a, i| a.recent(Level::Workspace, i),
    ),
    bind("previous-profile", TABS, gettext_noop("Previous profile"), "<Control><Alt><Shift>Page_Up", |a, _| {
        a.cycle_profile(-1)
    }),
    bind("next-profile", TABS, gettext_noop("Next profile"), "<Control><Alt><Shift>Page_Down", |a, _| {
        a.cycle_profile(1)
    }),
    bind(
        "recent-profile",
        TABS,
        headed!("Back to the profile used last|: hold the keys and press them again to go further back"),
        "<Control><Alt><Shift>space",
        |a, i| a.recent(Level::Profile, i),
    ),
    bind(
        "go-to",
        TABS,
        headed!("Go to a pane, workspace, or profile by name|, those used last first"),
        "<Control><Alt>g",
        |a, _| {
            a.open_go_to();
            true
        },
    )
    .called(gettext_noop("Go to a pane")),
    bind(
        "next-new-output",
        TABS,
        headed!(
            "Go to the next pane in the queue|: those whose agent needs you first, then failed, done, and with new \
         output, the longest waiting first",
        ),
        "<Control><Alt>n",
        |a, _| a.next_in_queue(),
    ),
    bind(
        QUEUE,
        TABS,
        headed!(
            "The queue|: every pane of the profile that needs you, failed, is done, or has new output, to go to or put \
         aside",
        ),
        "<Control><Alt>q",
        |a, _| a.open_queue(),
    ),
    bind(
        HISTORY,
        TABS,
        headed!("The notification history|: what Insulr said this week, newest first, beside the queue"),
        "<Control><Alt>h",
        |a, _| a.open_queue_or_history(true),
    ),
    bind(
        LATEST_UNREAD,
        TABS,
        gettext_noop("Go to the pane of the latest notification not read yet"),
        "<Control><Alt><Shift>n",
        |a, _| a.go_to_latest_unread(false),
    ),
    bind(
        "clear-queue",
        TABS,
        headed!(
            "Clear the queue|: mark every pane in it seen, as Ctrl+Shift+Delete does in its list; every profile's \
         while the lists show them all",
        ),
        "",
        |a, _| a.clear_queue(),
    ),
    bind(
        "expo",
        TABS,
        headed!("Expo|: every pane of the workspaces open in this window, each tab drawn small, to pick one"),
        "<Control><Alt>e",
        |a, _| a.toggle_expo(),
    ),
    bind(
        ALL_PROFILES,
        TABS,
        headed!("In Go To, the queue, and the expo|: every profile's panes, or only this profile's"),
        "<Control><Alt>a",
        |a, _| a.toggle_all_profiles_in_expo(),
    ),
    bind(
        PREVIEW_GO_TO,
        TABS,
        headed!("In a preview|: go to the pane, in its tab"),
        "<Control><Alt>Return",
        // Only in a preview, which handles its keys itself.
        |_, _| false,
    ),
    bind(
        PEEK_MOVE_HERE,
        TABS,
        headed!("In a peek or preview|: move the pane into the tab in use"),
        "<Control><Alt>m",
        |_, _| false,
    ),
    bind(PEEK_CLOSE, TABS, headed!("In a peek or preview|: close it"), "<Control><Alt>w", |_, _| false),
    bind(
        NEW_PEEK,
        TABS,
        headed!(
            "New pane in a peek|, which closes when its program ends: a terminal, or hold the keys to pick its kind. \
         In the peek, they hide it, still running, and tapped again show it; picking a kind shows the one of \
         that kind hidden last, or opens one",
        ),
        "<Control><Alt>p",
        |a, i| a.start_tab_chord(NEW_PEEK, i, TabPlace::Peek),
    ),
    bind(
        SHOW_KEPT_PEEK,
        TABS,
        headed!("Show the peek hidden last from the tab again|, its program still running"),
        "",
        |a, _| a.show_kept_or_say(None),
    ),
    bind(
        SHOW_KEPT_TERMINAL,
        TABS,
        gettext_noop("Show the terminal peek hidden last from the tab again"),
        "",
        |a, _| a.show_kept_or_say(Some(NewPane::Kind(Kind::Terminal))),
    ),
    bind(
        SHOW_KEPT_LOCAL,
        TABS,
        headed!(
            "Show the local terminal peek hidden last from the tab again|, in a workspace whose terminals connect somewhere",
        ),
        "",
        |a, _| a.show_kept_or_say(Some(NewPane::Local)),
    ),
    bind(SHOW_KEPT_BROWSER, TABS, gettext_noop("Show the browser peek hidden last from the tab again"), "", |a, _| {
        a.show_kept_or_say(Some(NewPane::Kind(Kind::Browser)))
    }),
    bind(SHOW_KEPT_APP, TABS, gettext_noop("Show the application peek hidden last from the tab again"), "", |a, _| {
        a.show_kept_or_say(Some(NewPane::Kind(Kind::App)))
    }),
    bind(SHOW_KEPT_VIEWER, TABS, gettext_noop("Show the viewer peek hidden last from the tab again"), "", |a, _| {
        a.show_kept_or_say(Some(NewPane::Kind(Kind::Viewer)))
    }),
    bind(SHOW_KEPT_EDITOR, TABS, gettext_noop("Show the editor peek hidden last from the tab again"), "", |a, _| {
        a.show_kept_or_say(Some(NewPane::Kind(Kind::Editor)))
    }),
    bind(
        SHOW_KEPT_CONNECTION,
        TABS,
        gettext_noop("Show the connection peek hidden last from the tab again"),
        "",
        |a, _| a.show_kept_or_say(Some(NewPane::Kind(Kind::Connection))),
    ),
    action("new-workspace", TABS, gettext_noop("New workspace"), "", "new-workspace"),
    action("workspace-settings", TABS, gettext_noop("Workspace settings"), "", "workspace-settings"),
    action("delete-workspace", TABS, gettext_noop("Delete the workspace"), "", "delete-workspace"),
    action(
        "archive-workspace",
        TABS,
        headed!(
            "Archive the workspace|: take it out of the sidebar, its terminals still running, until it's opened again",
        ),
        "",
        "archive-workspace",
    ),
    action(
        "archived-workspaces",
        TABS,
        headed!("List the archived workspaces|, to open one again"),
        "",
        "archived-workspaces",
    ),
    action(
        "resource-usage",
        TABS,
        headed!("Resource usage of each pane's processes|, added up by tab and workspace"),
        "<Control><Shift>Escape",
        "resource-usage",
    ),
    action(
        "usage-in-panes",
        WINDOW,
        headed!("Resource usage in pane headers|: shown or hidden"),
        "",
        "usage-in-panes",
    ),
    action(
        "usage-in-tabs",
        WINDOW,
        headed!("Resource usage in the tab sidebar|: shown or hidden"),
        "",
        "usage-in-tabs",
    ),
    action(
        "usage-in-workspaces",
        WINDOW,
        headed!("Resource usage in the workspaces' sidebar rows|: shown or hidden"),
        "",
        "usage-in-workspaces",
    ),
    action(
        "usage-in-profiles",
        WINDOW,
        headed!("Resource usage in the header bar|: shown or hidden"),
        "",
        "usage-in-profiles",
    ),
    action(
        "usage-tabs-below",
        WINDOW,
        headed!("Resource usage in the tab sidebar on a line of its own|, under each tab's name, or beside it"),
        "",
        "usage-tabs-below",
    ),
    action("usage-cpu", WINDOW, headed!("CPU in the resource usage figures|: shown or hidden"), "", "usage-cpu"),
    action(
        "usage-memory",
        WINDOW,
        headed!("Memory in the resource usage figures|: shown or hidden"),
        "",
        "usage-memory",
    ),
    action(
        "usage-processes",
        WINDOW,
        headed!("How many processes and panes|, in the resource usage figures: shown or hidden"),
        "",
        "usage-processes",
    ),
    action(
        "usage-ports",
        WINDOW,
        headed!("Listening ports in the resource usage figures|: shown or hidden"),
        "",
        "usage-ports",
    ),
    action("new-profile", TABS, gettext_noop("New profile"), "", "new-profile"),
    action("edit-profile", TABS, gettext_noop("Edit the profile"), "", "edit-profile"),
    action("delete-profile", TABS, gettext_noop("Delete the profile"), "", "delete-profile"),
    bind(
        PREFIX,
        WINDOW,
        headed!(
            // Translators: tmux is a program, and v and c are keys. Prefix is
            // a page of Preferences.
            "Prefix|, as tmux has: the key after it does what a shortcut does, such as v to split the pane or c for a new \
         tab, as the Prefix page sets them",
        ),
        "",
        |a, _| a.start_prefix(),
    ),
    action("new-window", WINDOW, headed!("New window|, on the workspace shown"), "<Control><Shift>n", "new-window"),
    action(
        "quit",
        WINDOW,
        headed!("Quit|: close every window, leaving the terminals insulrd keeps running"),
        "<Control><Shift>q",
        "quit",
    ),
    action("palette", WINDOW, gettext_noop("Command palette"), "<Control><Shift>p", "palette"),
    bind(
        cheatsheet::ID,
        WINDOW,
        headed!(
            "Cheatsheet for moving between panes, tabs, workspaces, and profiles|: hold the keys, or press them a moment \
         to keep it until Esc",
        ),
        "<Control>question",
        |a, i| a.cheatsheet.toggle(i),
    ),
    bind("sidebar", WINDOW, headed!("Sidebar|: full, compact, or hidden"), "F9", |a, _| a.cycle_sidebar()),
    action("sidebar-right", WINDOW, gettext_noop("Sidebar on the left or the right"), "", "sidebar-right"),
    action(
        "sidebar-meter",
        WINDOW,
        headed!("Host usage at the bottom of the sidebar|: shown or hidden"),
        "",
        "sidebar-meter",
    ),
    action(
        "sidebar-queue",
        WINDOW,
        headed!("The queue in the sidebar, above the host usage|: shown or hidden"),
        "",
        "sidebar-queue",
    ),
    action(
        TABS_IN_SIDEBAR,
        WINDOW,
        headed!(
            "Tabs and workspaces|: tabs in a list of their own, under each workspace in the workspace list, or every \
         workspace's mixed there",
        ),
        "",
        TABS_IN_SIDEBAR,
    ),
    bind(
        UNUSED_WORKSPACES,
        WINDOW,
        headed!("Workspaces with no tabs open, while the sidebar lists tabs|: shown or folded away"),
        "",
        |a, _| a.toggle_unused(),
    ),
    action(
        "tab-sidebar",
        WINDOW,
        headed!("Tab list|: along the top, in a sidebar on the left, or on the right"),
        "",
        "tab-sidebar",
    ),
    bind(HIDE_TAB_SIDEBAR, WINDOW, headed!("Workspace tab sidebar|: shown or hidden"), "<Shift>F9", |a, _| {
        a.toggle_tab_sidebar()
    }),
    action(
        "tab-sidebar-right",
        WINDOW,
        gettext_noop("Workspace tab sidebar on the left or the right"),
        "",
        "tab-sidebar-right",
    ),
    action("fullscreen", WINDOW, gettext_noop("Fullscreen"), "F11", "fullscreen"),
    action(
        "fullscreen-header",
        WINDOW,
        headed!("Keep the header bar in fullscreen|, or show it at the top edge"),
        "<Shift>F11",
        "fullscreen-header",
    ),
    action("header-bar", WINDOW, headed!("Header bar|: shown, or only at the window's top edge"), "", "header-bar"),
    action(
        "pane-headers-keep-room",
        WINDOW,
        headed!("While only the focused pane's header shows, keep room for the other panes' headers|, or stop"),
        "",
        "pane-headers-keep-room",
    ),
    action(
        FOCUS_FOLLOWS_MOUSE,
        WINDOW,
        headed!("Focus follows the pointer|: moving it into a pane gives that pane the focus, or stop"),
        "",
        FOCUS_FOLLOWS_MOUSE,
    ),
    action("name-new-tabs", WINDOW, headed!("Ask for a name as each new tab opens|, or stop"), "", "name-new-tabs"),
    bind(
        PANE_TAKES_KEYS,
        WINDOW,
        headed!("Send shortcuts to this pane instead|, or take them back; in a peek or preview, Escape too"),
        "<Control><Alt><Shift>k",
        |a, _| a.active_leaf().map(|l| a.toggle_takes_keys(&l)).is_some(),
    ),
    bind(
        PANE_KEEPS_KEYS,
        WINDOW,
        headed!("Keep every shortcut in this pane|, those usually left to it too, or leave them again"),
        "<Control><Alt><Shift>j",
        |a, _| a.active_leaf().map(|l| a.toggle_keeps_keys(&l)).is_some(),
    ),
    action(
        PASS_SHORTCUTS,
        WINDOW,
        headed!("Send shortcuts to every pane instead|, or take them back"),
        "",
        PASS_SHORTCUTS,
    ),
    action("tour", WINDOW, headed!("The tour|: what Insulr is, and how to work in it"), "", "tour"),
    action("setup", WINDOW, headed!("Set up Insulr|: its look, keys, layout, programs, and agents"), "", "setup"),
    action("preferences", WINDOW, gettext_noop("Preferences"), "", "preferences"),
    action(
        RESTART_DAEMON,
        WINDOW,
        headed!(
            "Restart insulrd|, which reads its configuration files again; with its service, its terminals keep running",
        ),
        "",
        RESTART_DAEMON,
    ),
    action("shortcuts", WINDOW, headed!("Keyboard shortcuts|, in Preferences"), "", "shortcuts"),
    action(
        ABOUT,
        WINDOW,
        headed!("About Insulr|: its version, where to read about it, and where to report a problem"),
        "",
        ABOUT,
    ),
    action(
        COPY_DEBUG_INFO,
        WINDOW,
        headed!(
            "Copy what a bug report needs|: the versions of Insulr, insulrd, and what they run on, and the profile's choices",
        ),
        "",
        COPY_DEBUG_INFO,
    ),
    bind("copy", TERMINALS, pgettext_noop("an action", "Copy"), "<Control><Shift>c", |a, _| {
        a.active_leaf().is_some_and(|l| terminal::copy(&l))
    }),
    bind("paste", TERMINALS, pgettext_noop("an action", "Paste"), "<Control><Shift>v", |a, _| {
        a.active_leaf().is_some_and(|l| terminal::paste(&l))
    }),
    bind(
        "paste-special",
        TERMINALS,
        // Translators: Its tabs are tab characters.
        headed!("Paste special|: change the text first, its tabs and line endings too"),
        "<Control><Alt><Shift>v",
        |a, _| a.active_leaf().is_some_and(|l| terminal::paste_special(&l)),
    ),
    bind(
        "previous-prompt",
        TERMINALS,
        gettext_noop("Scroll back to the prompt before"),
        "<Control><Shift>Up",
        |a, _| a.active_leaf().is_some_and(|l| terminal::go_to_prompt(&l, false)),
    ),
    bind("next-prompt", TERMINALS, gettext_noop("Scroll on to the next prompt"), "<Control><Shift>Down", |a, _| {
        a.active_leaf().is_some_and(|l| terminal::go_to_prompt(&l, true))
    }),
    bind("type-secret", TERMINALS, gettext_noop("Type a secret of the workspace's"), "", |a, _| {
        a.active_leaf().is_some_and(|l| terminal::activate(&l, "type-secret"))
    }),
    bind(
        "save-output",
        TERMINALS,
        gettext_noop("Save the terminal's output to a file"),
        "<Control><Shift>s",
        |a, _| a.active_leaf().is_some_and(|l| terminal::activate(&l, "save-output")),
    ),
    bind("copy-last-output", TERMINALS, gettext_noop("Copy what the last command printed"), "", |a, _| {
        a.active_leaf().is_some_and(|l| a.copy_last_command(&l, false))
    }),
    bind("copy-last-command", TERMINALS, gettext_noop("Copy the last command and what it printed"), "", |a, _| {
        a.active_leaf().is_some_and(|l| a.copy_last_command(&l, true))
    }),
    bind(
        "copy-mode",
        TERMINALS,
        headed!(
            "Copy mode|: move through the output and scrollback with vi's keys to select and copy text, or leave it",
        ),
        "<Control><Shift>m",
        |a, _| a.active_leaf().is_some_and(|l| terminal::activate(&l, "copy-mode")),
    ),
    bind(
        "take-size",
        TERMINALS,
        headed!(
            // Translators: insulr terminal attach is a command.
            "Give the terminal this pane's size|, when another window or insulr terminal attach elsewhere has it",
        ),
        "",
        |a, _| a.active_leaf().is_some_and(|l| terminal::activate(&l, "take-size")),
    ),
    bind(
        "read-only",
        TERMINALS,
        headed!("Read-only|: what's typed doesn't reach the terminal, or does again"),
        "",
        |a, _| a.active_leaf().is_some_and(|l| terminal::activate(&l, "read-only")),
    ),
    bind("watch-quiet", TERMINALS, headed!("Notify when the terminal goes quiet|, or stop"), "", |a, _| {
        a.active_leaf().is_some_and(|l| terminal::activate(&l, "watch-quiet"))
    }),
    bind(
        "log-output",
        TERMINALS,
        headed!("Log the terminal's output|: append what its program writes to a file from now on, or stop"),
        "",
        |a, _| a.active_leaf().is_some_and(|l| terminal::activate(&l, "log-output")),
    ),
    bind(
        "timestamps",
        TERMINALS,
        headed!("Show beside each row the time it was written|, from now on, or stop"),
        "",
        |a, _| a.active_leaf().is_some_and(|l| terminal::activate(&l, "timestamps")),
    ),
    bind(
        "allow-copy",
        TERMINALS,
        // Translators: Allows the programs to copy, or no longer does.
        headed!("Let the terminal's programs copy to the clipboard with OSC 52|, or stop them"),
        "",
        |a, _| a.active_leaf().is_some_and(|l| terminal::activate(&l, "allow-copy")),
    ),
    bind(
        "search-web",
        TERMINALS,
        headed!("Search the web for the selected text|, in a browser pane"),
        "",
        |a, _| a.active_leaf().is_some_and(|l| terminal::activate(&l, "search-web")),
    ),
    bind(
        "report-usage",
        TERMINALS,
        headed!("Report usage from here|: types what has the shell there report what it runs to the pane"),
        "",
        |a, _| a.active_leaf().is_some_and(|l| terminal::activate(&l, "report-usage")),
    ),
    bind("terminal-reset", TERMINALS, gettext_noop("Reset the terminal"), "", |a, _| {
        a.active_leaf().is_some_and(|l| terminal::activate(&l, "reset"))
    }),
    bind("terminal-reset-clear", TERMINALS, gettext_noop("Reset the terminal and clear what it shows"), "", |a, _| {
        a.active_leaf().is_some_and(|l| terminal::activate(&l, "reset-clear"))
    }),
    bind(
        "find",
        TERMINALS_AND_BROWSERS,
        gettext_noop("Find in a terminal's output or a page"),
        "<Control><Shift>f",
        |a, _| a.active_leaf().is_some_and(|l| find_in(&l)),
    ),
    bind(
        "zoom-in",
        TERMINALS_AND_BROWSERS,
        gettext_noop("Larger text (zoom in)"),
        "<Control>equal <Control>plus",
        |a, _| a.zoom(Some(1.1)),
    ),
    bind("zoom-out", TERMINALS_AND_BROWSERS, gettext_noop("Smaller text (zoom out)"), "<Control>minus", |a, _| {
        a.zoom(Some(1.0 / 1.1))
    }),
    bind("zoom-reset", TERMINALS_AND_BROWSERS, gettext_noop("Reset text size (zoom)"), "<Control>0", |a, _| {
        a.zoom(None)
    }),
    in_browser("browser-address", gettext_noop("Address bar"), "<Control>l <Alt>d", "browser.address"),
    in_browser("browser-find", gettext_noop("Find in the page"), "<Control>f", "browser.find"),
    in_browser("browser-find-next", gettext_noop("Next match in the page"), "F3 <Control>g", "browser.find-next"),
    in_browser(
        "browser-find-previous",
        gettext_noop("Previous match in the page"),
        "<Shift>F3 <Control><Shift>g",
        "browser.find-previous",
    ),
    in_browser("browser-new-tab", gettext_noop("New browser tab in this pane"), "<Control>t", "browser.new-tab"),
    // Translators: A child tab is indented under this one in the list of tabs.
    in_browser("browser-new-child", gettext_noop("New child tab"), "<Control>period", "browser.new-child"),
    in_browser("browser-new-sibling", gettext_noop("New sibling tab"), "<Control>comma", "browser.new-sibling"),
    in_browser(
        "browser-new-container",
        gettext_noop("New sibling tab in a temporary container"),
        "<Control>e",
        "browser.new-container",
    ),
    in_browser("browser-close-tab", gettext_noop("Close browser tab"), "<Control>w", "browser.close-tab"),
    in_browser("browser-next-tab", gettext_noop("Next browser tab"), "<Control><Shift>Page_Down", "browser.next-tab"),
    in_browser(
        "browser-previous-tab",
        gettext_noop("Previous browser tab"),
        "<Control><Shift>Page_Up",
        "browser.previous-tab",
    ),
    Shortcut {
        id: "browser-tab",
        section: BROWSERS,
        title: gettext_noop("Browser tab 1–9"),
        accels: CONTROL_DIGITS,
        digits: true,
        run: Run::Pane("browser.select-tab"),
        left_to: "",
        called: None,
    },
    in_browser("browser-inspector", gettext_noop("Web inspector"), "<Control><Shift>i", "browser.inspect"),
    in_viewer("viewer-open", gettext_noop("Open another file in the viewer"), "<Control>o", "viewer.open"),
    in_viewer("viewer-reload", gettext_noop("Reload the file the viewer shows"), "F5 <Control>r", "viewer.reload"),
    in_viewer("viewer-find", gettext_noop("Find in the page the viewer shows"), "<Control>f", "viewer.find"),
    in_viewer("viewer-find-next", gettext_noop("Next match in the viewer's page"), "F3 <Control>g", "viewer.find-next"),
    in_viewer(
        "viewer-find-previous",
        gettext_noop("Previous match in the viewer's page"),
        "<Shift>F3 <Control><Shift>g",
        "viewer.find-previous",
    ),
    in_viewer(
        "viewer-source",
        headed!("Show a Markdown or CSV file's source|, or render it again"),
        "<Alt>u",
        "viewer.source",
    ),
    in_viewer(
        "viewer-external",
        gettext_noop("Open the file shown with another app"),
        "<Control><Shift>o",
        "viewer.external",
    ),
    in_viewer("viewer-wrap", headed!("Wrap long lines|, or scroll them sideways again"), "<Alt>z", "viewer.wrap"),
    in_viewer(
        "viewer-full-width",
        headed!("Fill the pane's width|, or keep to the page width"),
        "<Alt>w",
        "viewer.full-width",
    ),
    in_viewer("viewer-github", headed!("Render Markdown with GitHub|, or locally again"), "", "viewer.github"),
    in_viewer("viewer-export-html", gettext_noop("Export the page as HTML"), "<Control>s", "viewer.export-html"),
    in_viewer("viewer-export-png", gettext_noop("Export the page as PNG"), "", "viewer.export-png"),
];

/// What a tab was named, `${…}` and all, unless it's named after its
/// active pane.
const TAB_NAME: Key<String> = Key::new("insulr-tab-name");
/// The name of a tab named after its active pane.
pub const PANE_TITLE: &str = "${title}";

/// A tab whose panes are in a window of their own (see `App::pop_out_tab`).
struct PopOut {
    window: glib::WeakRef<gtk::Window>,
    /// The tab's root, which stays in its tab view.
    root: glib::WeakRef<gtk::Box>,
    /// Its header bar's title, which the tab's is renamed at.
    title: glib::WeakRef<adw::WindowTitle>,
    /// Holds all it shows, to blur it behind a dialog.
    behind: glib::WeakRef<Transition>,
}

struct View {
    stack: gtk::Stack,
    tabs: adw::TabView,
    bar: adw::TabBar,
    /// Where the last tab menu was opened, in the bar's coordinates.
    menu_at: Rc<Cell<(f64, f64)>>,
    /// The tabs as a tree down the side, instead of the bar.
    tree: Rc<TabList>,
    sidebar: gtk::Box,
    split: gtk::Paned,
    /// Holds the tab sidebar while it's hidden.
    peek: Peek,
    /// The row of the window's sidebar that lists the tabs under the view's
    /// own row while they're there (see `place_tab_lists`), and whether
    /// they're folded away.
    in_sidebar: gtk::ListBoxRow,
    folded: Cell<bool>,
}

/// The sidebars that hide, and show over the panes while their buttons are
/// hovered: the workspaces', and the tabs' of the view shown.
#[derive(Debug, Clone, Copy)]
enum SidebarOf {
    Workspaces,
    Tabs,
}

impl SidebarOf {
    /// Where showing or hiding it waits.
    fn wait_slot(self) -> fn(&App) -> &RefCell<Option<glib::SourceId>> {
        match self {
            SidebarOf::Workspaces => |a| &a.peek_wait,
            SidebarOf::Tabs => |a| &a.tab_peek_wait,
        }
    }
}

/// A sidebar while it's hidden: it waits over what it sits beside, and
/// shows there while the pointer is on it or its button, or it has the
/// keyboard focus (its menus included).
#[derive(Clone)]
struct Peek {
    revealer: gtk::Revealer,
    hover: gtk::EventControllerMotion,
    focus: gtk::EventControllerFocus,
}

impl Peek {
    fn new() -> Peek {
        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::Crossfade)
            .transition_duration(120)
            .visible(false)
            .css_classes(["sidebar-peek"])
            .build();
        // Hidden once faded out, so it doesn't take clicks meant for what's
        // under it.
        revealer.connect_child_revealed_notify(|revealer| {
            if !revealer.reveals_child() && !revealer.is_child_revealed() {
                revealer.set_visible(false);
            }
        });
        let hover = gtk::EventControllerMotion::new();
        revealer.add_controller(hover.clone());
        let focus = gtk::EventControllerFocus::new();
        revealer.add_controller(focus.clone());
        Peek { revealer, hover, focus }
    }

    /// Holds `sidebar` while it's hidden, else puts it back at the start of
    /// `paned`, `width` wide.
    fn hold(&self, sidebar: &impl IsA<gtk::Widget>, paned: &gtk::Paned, hidden: bool, width: i32) {
        let held = sidebar.parent().as_ref() == Some(self.revealer.upcast_ref());
        if hidden && !held {
            paned.set_start_child(gtk::Widget::NONE);
            self.revealer.set_child(Some(sidebar));
        } else if !hidden && held {
            self.revealer.set_child(gtk::Widget::NONE);
            paned.set_start_child(Some(sidebar));
            paned.set_position(width);
        }
    }

    /// Its shadow falls away from the side it's on.
    fn set_right(&self, right: bool) {
        if right {
            self.revealer.add_css_class("right");
        } else {
            self.revealer.remove_css_class("right");
        }
    }

    fn show(&self) {
        self.revealer.set_visible(true);
        self.revealer.set_reveal_child(true);
    }

    /// Hides it unless the pointer is on it or `button`, or the focus is in
    /// it.
    fn hide_unused(&self, button: &gtk::EventControllerMotion) {
        let used = button.contains_pointer() || self.hover.contains_pointer() || self.focus.contains_focus();
        if !used {
            self.revealer.set_reveal_child(false);
        }
    }

    /// Hides it now.
    fn end(&self) {
        self.revealer.set_reveal_child(false);
        self.revealer.set_visible(false);
    }
}

/// Splits from the keyboard, for as long as the modifiers that started
/// them are held. Each split waits for the kind of pane: the letter of one
/// makes it, as does another split's keys or letting go, a terminal. A
/// further split splits the pane the last one made, and splits one after
/// another in one direction share the space equally. The keys that stack
/// a new pane on the active one count as a split's.
struct Chord {
    /// The split waiting for its kind: the pane it splits, and which way,
    /// or the pane the new one is stacked on.
    pending: Option<(glib::WeakRef<gtk::Widget>, Spot)>,
    /// The pane the last split made, which the next one splits.
    last: glib::WeakRef<gtk::Widget>,
    /// The modifiers of the keys that started it.
    mods: gdk::ModifierType,
    /// The key that started it, whose release ends a chord started
    /// without modifiers.
    key: gdk::Key,
    /// The split key held down now, which repeats while held.
    held: Option<gdk::Key>,
    /// The first divider of the splits made one after another in one
    /// direction.
    run: Option<(glib::WeakRef<gtk::Paned>, Direction)>,
}

/// Where a new tab goes, relative to the selected one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabPlace {
    /// After the last.
    End,
    /// Under it, in the tab sidebar's tree.
    Child,
    /// Beside it.
    Sibling,
    /// In no tab: in a peek over the window.
    Peek,
}

/// Changing a pane's kind from the keyboard, for as long as the keys that
/// started it are held: a kind's letter changes it, and letting go without
/// one changes it back to the kind it was changed from last.
struct KindChord {
    leaf: glib::WeakRef<gtk::Widget>,
    key: gdk::Key,
    mods: gdk::ModifierType,
    /// The key held down now, which repeats while held.
    held: Option<gdk::Key>,
}

/// What the header bar's arrange button has under its pictures, for the
/// tab shown alone: its main pane's share and how many panes are main, a
/// grid's columns, and how many columns fit across a tab that scrolls
/// sideways. Each shows while the tab's arrangement has it.
struct ArrangeRows {
    list: gtk::ListBox,
    share: adw::SpinRow,
    mains: adw::SpinRow,
    grid: adw::SpinRow,
    across: adw::SpinRow,
    /// Beside `across`, to go back to its window's number, dimmed while
    /// the tab has none of its own. Always there, so the buttons before it
    /// stay where they are as it lights up.
    as_window: gtk::Button,
    /// While they're set to how the tab is, which changes nothing.
    showing: Cell<bool>,
}

impl ArrangeRows {
    fn new() -> ArrangeRows {
        let row = |title: &str, value: f64, least: f64, most: f64, step: f64| {
            adw::SpinRow::builder()
                .title(title)
                .adjustment(&gtk::Adjustment::new(value, least, most, step, step, 0.0))
                .build()
        };
        let share = row(&gettext("Main pane's share, in percent"), 55.0, 10.0, 90.0, 5.0);
        let mains = row(&gettext("Main panes"), 1.0, 1.0, panes::MAX_MAINS as f64, 1.0);
        let grid = row(&gettext("Columns"), 0.0, 0.0, panes::MAX_COLUMNS as f64, 1.0);
        grid.connect_output(|row| {
            if row.value() >= 1.0 {
                return false;
            }
            row.set_text(&pgettext("how many columns", "Auto"));
            true
        });
        let across = row(&gettext("Columns across"), 2.0, 1.0, f64::from(strip::MOST_COLUMNS), 1.0);
        let as_window = gtk::Button::builder()
            .icon_name("edit-undo-symbolic")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .sensitive(false)
            .build();
        across.add_suffix(&as_window);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        for row in [&share, &mains, &grid, &across] {
            list.append(row);
        }
        ArrangeRows { list, share, mains, grid, across, as_window, showing: Cell::new(false) }
    }

    /// Sets the rows to how the tab whose root is `root` is arranged, and
    /// shows those its arrangement has.
    fn show(&self, root: &gtk::Widget) {
        let how = panes::arranged(root);
        self.showing.set(true);
        self.share.set_value((how.share * 100.0).round());
        self.mains.set_value(how.mains as f64);
        self.grid.set_value(how.columns as f64);
        let own = panes::scroll_columns(root);
        let window = root.root().map_or(2, |window| (1.0 / strip::new_width(&window)).round() as u32);
        self.across.set_value(f64::from(own.unwrap_or(window)));
        self.showing.set(false);
        self.as_window.set_sensitive(own.is_some());
        // Translators: Columns. {window} is how many the window's preference
        // says.
        self.as_window.set_tooltip_text(Some(&gettext!("As many as the window has: {window}", window)));
        let main = how.arrangement.has_main();
        self.share.set_visible(main);
        self.mains.set_visible(main);
        self.grid.set_visible(how.arrangement == Arrangement::Grid);
        self.across.set_visible(how.arrangement == Arrangement::Scroll);
        self.list.set_visible(main || matches!(how.arrangement, Arrangement::Grid | Arrangement::Scroll));
    }
}

/// Arranging a tab's panes from the keyboard, for as long as the keys that
/// started it are held: an arrangement's letter arranges them so, and the
/// arrows put the main pane on a side. Escape puts them back. Tapped, let
/// go of within `TAP` with nothing picked, the keys go back to the
/// arrangement the tab had last; held longer and let go, they leave the
/// tab as it is.
struct ArrangeChord {
    root: glib::WeakRef<gtk::Widget>,
    /// How the tab's panes were laid out, for Escape.
    was: Option<panes::Kept>,
    key: gdk::Key,
    mods: gdk::ModifierType,
    since: std::time::Instant,
    /// The key held down now, which repeats while held.
    held: Option<gdk::Key>,
    /// Whether a key has arranged the tab.
    picked: bool,
}

/// The shortcut that arranges a tab as `to`.
fn arrange_id(to: Arrangement) -> String {
    format!("arrange-{}", to.name().replace('_', "-"))
}

/// New tabs from the keyboard, for as long as the keys that started them
/// are held. The tab they started waits for its kind: a kind's letter makes
/// it, letting go a terminal. Another letter makes another tab of its kind,
/// and the starting keys again another that waits.
struct TabChord {
    place: TabPlace,
    /// The tab they go under or beside.
    page: Option<glib::WeakRef<adw::TabPage>>,
    key: gdk::Key,
    mods: gdk::ModifierType,
    /// A tab waits for its kind.
    pending: bool,
    /// The key held down now, which repeats while held.
    held: Option<gdk::Key>,
}

/// The kinds a keyboard split offers, the one letting go makes first.
const SPLIT_KINDS: [Kind; 6] = Kind::ALL;

/// What a new pane is: one of the kinds Insulr has, or one of the profile's
/// own pane types, which runs its command in a terminal or an application
/// pane.
#[derive(Debug, Clone, PartialEq)]
enum NewPane {
    Kind(Kind),
    Typed(PaneType),
    /// A terminal on this computer, in a workspace whose terminals connect
    /// somewhere else.
    Local,
}

/// Before a pane type's name in the targets of the menus that make panes.
const TYPED: &str = "type/";

impl NewPane {
    fn key(&self) -> Option<char> {
        match self {
            NewPane::Kind(kind) => Some(kind.key()),
            NewPane::Typed(typed) => typed.key(),
            NewPane::Local => Some('l'),
        }
    }

    fn label(&self) -> String {
        match self {
            NewPane::Kind(kind) => kind.label(),
            NewPane::Typed(typed) => typed.name.clone(),
            NewPane::Local => gettext("Local Terminal"),
        }
    }

    /// What a sentence calls it, such as `a terminal`: a pane type by its
    /// name.
    fn called(&self, called: Called) -> String {
        match self {
            NewPane::Kind(kind) => kind.called(called),
            NewPane::Typed(typed) => typed.name.clone(),
            NewPane::Local => match called {
                Called::Bare => pgettext("New {kind} tab", "local terminal"),
                Called::A | Called::Another => pgettext("Split left with {pane}", "a local terminal"),
                Called::The => pgettext("Let go to go back to {pane}", "the local terminal"),
                Called::This => pgettext("Change {pane} to", "this local terminal"),
            },
        }
    }

    /// What a menu calls a new tab with it.
    fn new_tab(&self) -> String {
        let kind = match self {
            NewPane::Kind(kind) => *kind,
            NewPane::Typed(typed) => return gettext!("New {name} Tab", name = typed.name),
            NewPane::Local => return gettext("New Local Terminal Tab"),
        };
        match kind {
            Kind::Terminal => gettext("New Terminal Tab"),
            Kind::Browser => gettext("New Browser Tab"),
            Kind::App => gettext("New Application Tab"),
            Kind::Viewer => gettext("New Viewer Tab"),
            Kind::Editor => gettext("New Editor Tab"),
            Kind::Connection => gettext("New Connection Tab"),
        }
    }

    /// What the menus that make panes name it by.
    fn target(&self) -> String {
        match self {
            NewPane::Kind(kind) => kind.name().to_string(),
            NewPane::Typed(typed) => format!("{TYPED}{}", typed.name),
            NewPane::Local => panes::LOCAL.into(),
        }
    }
}

/// What a split of a pane that doesn't pick a kind makes another of, where
/// it would make a terminal, as Preferences say (see `Layout::split_alike`):
/// one of the pane type it's one of, or one of its kind.
enum Alike {
    Typed(PaneType),
    Kind(Kind),
}

/// What a split of `leaf` that doesn't pick a kind makes another of, if
/// not a terminal. A terminal's split is always another terminal.
fn alike_of(leaf: &gtk::Widget) -> Option<Alike> {
    let settings = settings_of(leaf)?;
    let settings = settings.borrow();
    let wants = |name: &str| settings.layout.split_alike.iter().any(|alike| alike == name);
    if let Some(name) = panes::remembered_type(leaf) {
        let typed = settings.pane_types.iter().find(|typed| typed.name == name);
        return typed.filter(|_| wants(SPLIT_TYPES)).cloned().map(Alike::Typed);
    }
    panes::kind_of(leaf).filter(|kind| *kind != Kind::Terminal && wants(kind.name())).map(Alike::Kind)
}

/// What a keyboard split's card says letting go of its keys makes beside
/// `leaf`, such as `a terminal`.
fn let_go_makes(leaf: &gtk::Widget) -> String {
    match alike_of(leaf) {
        // Translators: Another pane of the type {name}, in "Let go for another
        // {name}".
        Some(Alike::Typed(typed)) => gettext!("another {name}", name = typed.name),
        Some(Alike::Kind(Kind::Connection)) if let Some(launch) = connection::running(leaf) => {
            // Translators: The connection {name} once more, in "Let go for
            // {name} again".
            gettext!("{name} again", name = launch.name)
        }
        Some(Alike::Kind(kind)) => kind.called(Called::Another),
        None => NewPane::Kind(SPLIT_KINDS[0]).called(Called::A),
    }
}

/// What the header's button for the shortcut `id` says it does, which makes
/// `pane` if it makes one, with its keys.
fn tool_tip(id: &str, pane: &str) -> String {
    let tip = match id {
        // Translators: {pane} is what letting go of the keys held makes, such
        // as "a terminal", "another browser", or a pane type's name.
        NEW_TAB => gettext!("New tab: {pane}, or hold for another kind", pane),
        // Translators: {pane} is what letting go of the keys held makes, such
        // as "a terminal", "another browser", or a pane type's name.
        "split-right" => gettext!("Split right: {pane}, or hold for another kind", pane),
        // Translators: {pane} is what letting go of the keys held makes, such
        // as "a terminal", "another browser", or a pane type's name.
        "split-down" => gettext!("Split down: {pane}, or hold for another kind", pane),
        _ => gettext("Find in the terminal's output or the page, or stop"),
    };
    shortcuts::hinted(tip, id)
}

/// A keyboard card's keys: each key in capitals with what it makes.
fn key_card(keyed: &[(char, NewPane)]) -> Vec<(String, String)> {
    keyed.iter().map(|(key, made)| (key.to_ascii_uppercase().to_string(), made.label())).collect()
}

/// A pane moved from the keyboard as it would be dragged by its header:
/// the arrows move where it would go over the panes, as the pointer would,
/// and letting go of the keys that started it puts it there (Enter does,
/// for keys without modifiers).
struct Move {
    pane: glib::WeakRef<gtk::Widget>,
    /// The pane it would go beside or swap with, and where on it. The pane
    /// itself until the arrows pick another.
    target: glib::WeakRef<gtk::Widget>,
    zone: Zone,
    /// The modifiers of the keys that started it.
    mods: gdk::ModifierType,
    /// Only the pane moves: the others of its stack stay, where otherwise
    /// the stack goes with it, as when its header is dragged.
    alone: bool,
    /// Its marks, the pane's header and the card and preview where it would
    /// go, wait for its keys to be held: what shows them once they have
    /// been. `None` once they show.
    unshown: Option<glib::SourceId>,
}

/// How long the keys that move a pane are held before anything shows but
/// the pane moving, unless another key is pressed: a tap only swaps it.
const MOVE_SHOWS: std::time::Duration = std::time::Duration::from_millis(200);

/// Panes resized from the keyboard while the keys that started it are
/// held: the arrows move the active pane's dividers. Let go of a moment
/// after they were pressed, without an arrow, the tab's panes get equal
/// shares.
struct Resize {
    pane: glib::WeakRef<gtk::Widget>,
    /// Where the dividers were, for Escape.
    was: panes::Dividers,
    /// How the tab was arranged, when an arrangement placed its panes: a
    /// divider moved that isn't the main pane's leaves it laid out by
    /// hand, which Escape undoes too.
    arranged: Option<panes::Kept>,
    key: gdk::Key,
    mods: gdk::ModifierType,
    since: std::time::Instant,
    /// Whether an arrow has moved a divider.
    moved: bool,
}

/// Let go of sooner than this without an arrow, the resize keys give
/// equal shares, and without an arrangement picked, the arrange keys go
/// back to the one the tab had last.
const TAP: std::time::Duration = std::time::Duration::from_millis(300);

struct WorkspaceRow {
    name: String,
    row: gtk::ListBoxRow,
    /// Its source folder.
    detail: gtk::Label,
    /// What its panes' processes use, while the window shows that.
    usage: gtk::Label,
    /// Its icon, in its color.
    icon: gtk::Image,
    /// What its panes' states show on it, and what the agent that most
    /// needs a person said, on a line under its name (see `marks`).
    cues: marks::RowCues,
    /// Whether they show anything, which keeps it out of the unused
    /// workspaces (see `unused`).
    marked: Cell<bool>,
    /// Its menu, built as it opens.
    menu: gtk::MenuButton,
    /// The digit that goes to it, shown while its modifiers are held.
    number: gtk::Label,
    /// Folds away the tabs listed under it, while they are.
    fold: gtk::Button,
    /// The same workspace in the compact sidebar: its initials, or the icon
    /// it was given.
    compact: gtk::ListBoxRow,
    initials: gtk::Label,
    compact_icon: gtk::Image,
    compact_number: gtk::Label,
}

/// What a row dragged to another place in its list carries: which list,
/// and the row's key. A type of its own, so pane drop targets ignore it.
#[derive(Clone, glib::Boxed)]
#[boxed_type(name = "InsulrRowDrag")]
struct RowDrag {
    list: &'static str,
    key: String,
}

/// What the windows share: insulrd's status and the events bringing it,
/// the profiles (their settings, cookie jars and terminals), and the
/// settings in gui.toml, all but the layout, which each window has its own
/// of.
struct Shared {
    status: Rc<RefCell<Status>>,
    listeners: Listeners,
    /// The profiles the windows have shown, by id.
    profiles: RefCell<HashMap<String, Rc<Profile>>>,
    settings: RefCell<WindowSettings>,
    /// The open windows, the one used last first.
    windows: RefCell<Vec<Rc<App>>>,
    /// The profile whose style and interface font the app has, as the
    /// window used last shows it.
    styled: RefCell<String>,
    /// Why insulrd isn't reachable, or what of its configuration it can't
    /// read, while that's so, as the banner says it.
    unreachable: RefCell<Option<String>>,
    /// insulrd is there, but couldn't read its configuration.
    unread_config: Cell<bool>,
    /// Why the app can't read what insulrd sent, as it can't a newer
    /// insulrd's, until the connection to that insulrd ends.
    unread_reply: RefCell<Option<String>>,
    /// Which insulrd the app reached last.
    insulrd: RefCell<daemon::Hello>,
    /// Whether insulrd has sent a status yet.
    connected: Cell<bool>,
    /// insulrd went away after its last status.
    lost: Cell<bool>,
    /// Since when insulrd can't be reached and why, while it can't.
    away: RefCell<Option<(std::time::Instant, String)>>,
    started_daemon: Cell<bool>,
    /// This computer's memory and CPU, sampled every couple of seconds.
    host_usage: Cell<Option<usage::HostUsage>>,
    host_prev: Cell<Option<(u64, u64)>>,
    /// The other machines the profiles list, with their commands running.
    hosts: Rc<hosts::Hosts>,
    /// Each profile's, with its workspaces' (see `hosts_of`).
    profile_hosts: RefCell<HashMap<String, Vec<crate::settings::OtherHost>>>,
    /// Reading what panes use, while a window shows it outside the
    /// resource usage dialog (see `sync_usage`).
    usage: RefCell<Option<(Rc<usage::Reader>, glib::SourceId)>>,
    /// What they used when last read, while it's read.
    usage_read: RefCell<Option<Rc<Usage>>>,
    /// Reading this computer's memory, CPU and disk for the meters.
    meter_timer: RefCell<Option<glib::SourceId>>,
    /// Where the panes that are kept are shown, as insulrd keeps it for
    /// every Insulr attached to it (see `follow`).
    kept: follow::Following,
    /// A newer Insulr keeps that in a format this one doesn't know, so
    /// it's left for that Insulr to read.
    newer_session: Cell<bool>,
    /// gui.toml wasn't there as Insulr started: it's the first time it has,
    /// so the setup shows.
    fresh: bool,
    /// Each window's opacity and its panes' dimming (see `apply_look`).
    look: gtk::CssProvider,
    /// How many panes are in each profile's queue, by its id.
    queue_counts: RefCell<HashMap<String, usize>>,
    /// Go To, the queue and the expo list every profile's panes, not only
    /// those of the window's profile.
    all_profiles: Cell<bool>,
    /// Insulr is quitting: where the kept panes are was written down for
    /// every window, before the first closed.
    quitting: Cell<bool>,
}

/// Something about what the windows show changed a moment ago: where
/// they show the panes that are kept is put to insulrd, if that did.
pub fn changed() {
    let shared = Shared::get();
    shared.save_session(false);
    // Its panes have moved, come or gone.
    for app in shared.windows() {
        app.show_equalize();
    }
}

/// What waits for a dragged tab to land (see `after_tab_drag`).
type Waiting = Vec<Box<dyn FnOnce()>>;

thread_local! {
    static SHARED: OnceCell<Rc<Shared>> = const { OnceCell::new() };
    /// While a tab is dragged, what waits for it to land.
    static TAB_DRAG: RefCell<Option<Waiting>> = const { RefCell::new(None) };
    static NEXT_WINDOW: Cell<u64> = const { Cell::new(1) };
}

/// What Copy Debug Info copies, with the choices of the profile the
/// window used last shows.
pub fn debug_info() -> Vec<(&'static str, &'static str, String)> {
    let last = SHARED.with(|cell| cell.get().and_then(|shared| shared.last()));
    let profile = last.map_or_else(|| crate::settings::WindowSettings::load().profile, |app| app.profile_id());
    crate::debug_info::gather(&profile)
}

/// Tells of the panics reported that no Insulr of this build has told of
/// (see `Shared::tell_of_panics`), once there's a window.
pub fn tell_of_panics() {
    if let Some(shared) = SHARED.with(|cell| cell.get().cloned()) {
        shared.tell_of_panics();
    }
}

/// insulrd refused something the app asked as one older than the app (see
/// `daemon::Hello::refused`), which the banner says until it's restarted.
pub fn refused_as_older() {
    let Some(shared) = SHARED.with(|cell| cell.get().cloned()) else { return };
    if !std::mem::replace(&mut shared.insulrd.borrow_mut().refused, true) {
        for app in shared.windows() {
            app.show_banner();
        }
    }
}

/// Says `text` in a toast in the main window that `window` is, or is of.
pub fn toast_over(window: &gtk::Window, text: &str) {
    if let Some(app) = Shared::get().app_of(window.upcast_ref()) {
        app.toast(text);
    }
}

/// Whether Insulr's icon counts the panes that need attention, as
/// Preferences say.
pub fn icon_count() -> bool {
    Shared::get().settings.borrow().icon_count
}

/// Has Insulr's icon count the panes that need attention, or stop.
pub fn set_icon_count(on: bool) -> Result<(), String> {
    let shared = Shared::get();
    let saved = {
        let mut settings = shared.settings.borrow_mut();
        settings.icon_count = on;
        settings.save()
    };
    crate::queue::changed();
    saved
}

impl Shared {
    /// Made as Insulr starts, which also starts following insulrd.
    fn get() -> Rc<Shared> {
        // The storybook's windows are none of Insulr's, and making these
        // would start insulrd.
        if storybook::running() && SHARED.with(|cell| cell.get().is_none()) {
            glib::g_critical!("insulr", "A story reached the windows' shared state, which starts insulrd");
        }
        SHARED.with(|cell| {
            cell.get_or_init(|| {
                let shared = Rc::new(Shared {
                    status: Rc::default(),
                    listeners: Rc::default(),
                    profiles: RefCell::default(),
                    settings: RefCell::new(WindowSettings::load()),
                    windows: RefCell::default(),
                    styled: RefCell::default(),
                    unreachable: RefCell::default(),
                    unread_config: Cell::new(false),
                    unread_reply: RefCell::default(),
                    insulrd: RefCell::default(),
                    connected: Cell::new(false),
                    lost: Cell::new(false),
                    away: RefCell::default(),
                    started_daemon: Cell::new(false),
                    usage: RefCell::default(),
                    usage_read: RefCell::default(),
                    meter_timer: RefCell::default(),
                    newer_session: Cell::new(false),
                    fresh: !WindowSettings::saved(),
                    host_usage: Cell::new(None),
                    host_prev: Cell::new(None),
                    hosts: Rc::default(),
                    profile_hosts: RefCell::default(),
                    kept: follow::Following::default(),
                    look: gtk::CssProvider::new(),
                    queue_counts: RefCell::default(),
                    all_profiles: Cell::new(false),
                    quitting: Cell::new(false),
                });
                if let Some(display) = gdk::Display::default() {
                    gtk::style_context_add_provider_for_display(
                        &display,
                        &shared.look,
                        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
                    );
                }
                shared.apply_look();
                shared.sync_hosts();
                // The marks of tabs in the tab bar are pictures, drawn in the
                // style's colors.
                for colors in ["dark", "accent-color-rgba"] {
                    let weak = Rc::downgrade(&shared);
                    adw::StyleManager::default().connect_notify_local(Some(colors), move |_, _| {
                        let weak = weak.clone();
                        glib::idle_add_local_once(move || {
                            for app in weak.upgrade().map(|shared| shared.windows()).unwrap_or_default() {
                                app.show_tab_indicators();
                            }
                        });
                    });
                }
                let weak = Rc::downgrade(&shared);
                glib::timeout_add_local(SESSION_EVERY, move || {
                    let Some(shared) = weak.upgrade() else { return glib::ControlFlow::Break };
                    shared.save_session(true);
                    // For what changed without saying so.
                    crate::events::look_soon();
                    glib::ControlFlow::Continue
                });
                follow::watch(&shared);
                crate::reconnecting::watch();
                usage::set_every(std::time::Duration::from_secs(shared.settings.borrow().usage_seconds.into()));
                shared.start_meters();
                let (this, events) = (shared.clone(), daemon::subscribe());
                glib::spawn_future_local(async move {
                    while let Ok(event) = events.recv().await {
                        this.on_event(event);
                    }
                });
                queue::follow(&shared);
                // How long each pane in the queue in the sidebar has waited.
                let weak = Rc::downgrade(&shared);
                glib::timeout_add_local(SESSION_EVERY, move || {
                    let Some(shared) = weak.upgrade() else { return glib::ControlFlow::Break };
                    for app in shared.windows() {
                        app.show_sidebar_queue();
                    }
                    glib::ControlFlow::Continue
                });
                history::follow(&shared);
                // Once Insulr has started, in the profile of the window it
                // opened, if it opened one.
                glib::idle_add_local_once(tell_of_panics);
                let (this, changes) = (shared.clone(), crate::agents::follow());
                glib::spawn_future_local(async move {
                    while let Ok(change) = changes.recv().await {
                        this.on_agents(change);
                    }
                });
                shared
            })
            .clone()
        })
    }

    /// The open windows, the one used last first.
    fn windows(&self) -> Vec<Rc<App>> {
        self.windows.borrow().clone()
    }

    /// Shows the workspaces in every window's sidebar as their profiles'
    /// settings now order and color them.
    pub fn show_workspaces(&self) {
        for app in self.windows() {
            app.sync_sidebar();
        }
    }

    /// The window used last.
    fn last(&self) -> Option<Rc<App>> {
        self.windows.borrow().first().cloned()
    }

    fn is_last(&self, app: &App) -> bool {
        self.windows.borrow().first().is_some_and(|a| std::ptr::eq(a.as_ref(), app))
    }

    /// The window `widget` is in: a main window, or one of its own.
    fn app_of(&self, widget: &gtk::Widget) -> Option<Rc<App>> {
        let window = widget.root().and_downcast::<gtk::Window>()?;
        self.windows.borrow().iter().find(|app| app.owns(&window)).cloned()
    }

    /// `app` is the window used last now.
    fn used(&self, app: &Rc<App>) {
        let mut windows = self.windows.borrow_mut();
        windows.retain(|a| !Rc::ptr_eq(a, app));
        windows.insert(0, app.clone());
    }

    fn forget(&self, app: &App) {
        self.windows.borrow_mut().retain(|a| !std::ptr::eq(a.as_ref(), app));
    }

    /// Closes every window, as closing the last one does: the terminals
    /// insulrd keeps stay running, those in peeks too, and where every
    /// window has them is put to insulrd for the next Insulr.
    fn quit(&self) {
        self.save_session_now();
        terminal::leave_running();
        self.quitting.set(true);
        for app in self.windows() {
            app.close_agreed.set(true);
            // A window doesn't close under a dialog, as one asking whether
            // to close it.
            close_dialogs(app.window.upcast_ref());
            app.window.close();
        }
    }

    /// Reads this computer's memory, CPU and disk for the meters, as often
    /// as Preferences say.
    fn start_meters(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local(usage::every(), move || {
            let Some(shared) = weak.upgrade() else { return glib::ControlFlow::Break };
            let mut prev = shared.host_prev.get();
            shared.host_usage.set(usage::host_usage(&mut prev));
            shared.host_prev.set(prev);
            for app in shared.windows() {
                app.update_meters();
            }
            glib::ControlFlow::Continue
        });
        if let Some(old) = self.meter_timer.replace(Some(timer)) {
            old.remove();
        }
    }

    /// Reads what's used every `seconds` from now on.
    pub fn set_usage_seconds(self: &Rc<Self>, seconds: u32) {
        let result = {
            let mut settings = self.settings.borrow_mut();
            settings.usage_seconds = seconds.max(1);
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
        usage::set_every(std::time::Duration::from_secs(seconds.max(1).into()));
        self.start_meters();
        // Started again at the new pace.
        if let Some((_, timer)) = self.usage.borrow_mut().take() {
            timer.remove();
        }
        self.sync_usage();
    }

    /// Reads what panes use as often as Preferences say while a window
    /// shows it, and stops once none does. It's read on another thread
    /// (see `usage::Reader`), and shows once it's read.
    fn sync_usage(self: &Rc<Self>) {
        let wanted = self.windows().iter().any(|app| app.shows_usage());
        let running = self.usage.borrow().is_some();
        if wanted && !running {
            let (asking, taking) = (Rc::downgrade(self), Rc::downgrade(self));
            let reader = usage::Reader::new(
                move || asking.upgrade().map(|shared| shared.usage_asked()).unwrap_or_default(),
                move |read| {
                    if let Some(shared) = taking.upgrade() {
                        shared.take_usage(read);
                    }
                },
            );
            let weak = Rc::downgrade(&reader);
            let timer = glib::timeout_add_local(usage::every(), move || match weak.upgrade() {
                Some(reader) => {
                    reader.read();
                    glib::ControlFlow::Continue
                }
                None => glib::ControlFlow::Break,
            });
            reader.read();
            *self.usage.borrow_mut() = Some((reader, timer));
        } else if !wanted && let Some((_, timer)) = self.usage.borrow_mut().take() {
            timer.remove();
            self.usage_read.take();
        }
    }

    /// What a reading takes: every window's panes with the processes they
    /// started, and the ports if a window shows them.
    fn usage_asked(&self) -> usage::Asked {
        let windows = self.windows();
        usage::Asked {
            panes: windows.iter().flat_map(|app| app.pane_pids()).collect(),
            ports: windows.iter().any(|app| app.shows_ports()),
            own: false,
        }
    }

    /// Takes what every window's panes use, as read, adds it up by view
    /// and profile across the windows, and shows it.
    fn take_usage(&self, read: usage::Read) {
        let mut views = HashMap::new();
        let mut profiles = HashMap::new();
        for app in self.windows() {
            app.add_up_usage(&read.panes, &mut views, &mut profiles);
        }
        *self.usage_read.borrow_mut() = Some(Rc::new(Usage { panes: read.panes, views, profiles }));
        self.show_inline_usage();
    }

    /// Shows what the panes used when last read, in each window as it's
    /// set to.
    fn show_inline_usage(&self) {
        let usage = self.usage_read.borrow().clone();
        for app in self.windows() {
            app.show_inline_usage(usage.as_deref());
        }
    }

    /// After a window's layout changed what it shows of the panes' usage:
    /// shows what was last read as the layout now says, and reads again,
    /// as that reading may have left out the ports.
    fn refresh_usage(self: &Rc<Self>) {
        self.sync_usage();
        self.show_inline_usage();
        let reader = self.usage.borrow().as_ref().map(|(reader, _)| reader.clone());
        if let Some(reader) = reader {
            reader.read();
        }
    }

    /// The key of the workspace `name` names: its key, or its name when only
    /// one profile has a workspace called that, counting those a newer
    /// insulrd sent that this Insulr can't read.
    pub fn key_of(&self, name: &str) -> Option<String> {
        workspace_named(&self.status.borrow(), name).ok()
    }

    /// The key of the workspace `name` names, as `key_of` finds it, for
    /// something asked of it, or what's wrong: there's none, there are
    /// several, or this Insulr can't read it.
    pub fn workspace_key(&self, name: &str) -> Result<String, String> {
        let status = self.status.borrow();
        let key = workspace_named(&status, name)?;
        if status.unreadable.contains(&key) {
            let ours = env!("CARGO_PKG_VERSION");
            return Err(format!("insulrd is newer than this Insulr, {ours}, which can't read workspace {key}"));
        }
        Ok(key)
    }

    /// The other machines whose usage shows with this computer's in
    /// profile `profile`'s windows: those its Preferences list and its
    /// workspaces' (see `hosts_of`), then those that connections in its
    /// views report from inside them, by name.
    pub fn other_hosts(&self, profile: &str) -> Vec<hosts::Shown> {
        let mut shown = self.hosts.shown(&self.hosts_of(profile));
        let mut reported: BTreeMap<String, usage::HostUsage> = BTreeMap::new();
        for app in self.windows() {
            let views = app.views.borrow();
            let of_profile = views.iter().filter(|(name, _)| app.view_profile(name).as_deref() == Some(profile));
            for (_, view) in of_profile {
                for page in (0..view.tabs.n_pages()).map(|i| view.tabs.nth_page(i)) {
                    for leaf in panes::every(&page.child()) {
                        if let Some(reading) = panes::reported(&leaf) {
                            reported.insert(reading.host.clone(), usage::HostUsage::of_reading(&reading));
                        }
                    }
                }
            }
        }
        for (name, usage) in reported {
            if !shown.iter().any(|h| h.name == name) {
                shown.push(hosts::Shown { name, usage: Some(usage), problem: None });
            }
        }
        shown
    }

    /// Profile `profile`'s other hosts: those its Preferences list, then
    /// the machines of its workspaces whose settings show what their
    /// connection reaches, by the workspace's name.
    fn hosts_of(&self, profile: &str) -> Vec<crate::settings::OtherHost> {
        self.profile_hosts.borrow().get(profile).cloned().unwrap_or_default()
    }

    /// Finds every profile's other hosts again (see `hosts_of`), and runs
    /// their commands.
    pub fn sync_hosts(&self) {
        let (profiles, workspaces) = {
            let status = self.status.borrow();
            (profile_ids(&status), status.workspaces.clone())
        };
        let mut of: HashMap<String, Vec<crate::settings::OtherHost>> =
            profiles.iter().map(|id| (id.clone(), self.profile(id).settings.borrow().usage_hosts.clone())).collect();
        for workspace in workspaces {
            let Some(launch) = &workspace.connection else { continue };
            let shown = self.profile(&workspace.profile).settings.borrow().workspace_hosts.contains(&workspace.name);
            let name = Workspace::short(&workspace.name).to_string();
            let hosts = of.entry(workspace.profile.clone()).or_default();
            if !shown || hosts.iter().any(|h| h.name == name) {
                continue;
            }
            if let Some(command) = connection::remote_sh(&workspace.profile, launch) {
                hosts.push(crate::settings::OtherHost { name, command });
            }
        }
        let every: Vec<crate::settings::OtherHost> = of.values().flatten().cloned().collect();
        *self.profile_hosts.borrow_mut() = of;
        self.hosts.sync(&every);
    }

    /// In the window used last.
    fn toast(&self, message: &str) {
        if let Some(app) = self.last() {
            app.toast(message);
        }
    }

    /// The profile `id`, its settings loaded the first time.
    fn profile(&self, id: &str) -> Rc<Profile> {
        self.profiles.borrow_mut().entry(id.to_string()).or_insert_with(|| Profile::load(id)).clone()
    }

    /// Gives the app `profile`'s style, interface font and animations.
    fn style(&self, profile: &Profile) {
        if *self.styled.borrow() != profile.id {
            *self.styled.borrow_mut() = profile.id.clone();
            profile.apply();
        }
    }

    /// Gives each window the opacity, gaps and background and its panes
    /// the corners, borders and dimming that its layout has. Terminals take
    /// their colors from their profile's.
    pub fn apply_look(self: &Rc<Self>) {
        let css: String = self
            .windows()
            .iter()
            .map(|app| {
                let span = app.spanned_image().map(|path| gio::File::for_path(path).uri().to_string());
                look_css(&app.look_class, &app.window_layout.borrow(), span.as_deref())
            })
            .collect();
        self.look.load_from_string(&css);
        for app in self.windows() {
            app.show_see_through();
        }
    }

    fn on_event(self: &Rc<Self>, event: Event) {
        match event {
            Event::Hello(hello) => {
                *self.insulrd.borrow_mut() = hello;
                for app in self.windows() {
                    app.show_banner();
                }
            }
            Event::Status(status) => self.on_status(*status),
            Event::Disconnected(why) => {
                self.lost.set(true);
                self.unread_reply.borrow_mut().take();
                let since = self.away.borrow().as_ref().map(|(since, _)| *since);
                *self.away.borrow_mut() = Some((since.unwrap_or_else(std::time::Instant::now), why));
                if since.is_none() {
                    // Nothing more may come until insulrd is back: the
                    // service's socket takes the next connection without it.
                    // One that's back by then has been connected to first.
                    let weak = Rc::downgrade(self);
                    glib::timeout_add_local_once(INSULRD_AWAY_FOR + daemon::TRIES_AFTER, move || {
                        if let Some(shared) = weak.upgrade() {
                            shared.tell_away();
                        }
                    });
                }
                // What it said of its configuration went with it.
                if self.unread_config.replace(false) {
                    self.unreachable.borrow_mut().take();
                    for app in self.windows() {
                        app.show_banner();
                    }
                }
                if !self.started_daemon.replace(true) {
                    match self.last() {
                        Some(app) => app.start_daemon(),
                        None => drop(daemon::start()),
                    }
                    return;
                }
                self.tell_away();
            }
            // Its terminals carry on; the rest waits for a restart.
            Event::UnreadConfig(why) => {
                self.lost.set(true);
                self.back();
                self.started_daemon.set(true);
                *self.unreachable.borrow_mut() = Some(why);
                self.unread_config.set(true);
                for app in self.windows() {
                    app.show_banner();
                }
            }
            Event::Unreadable(why) => {
                self.back();
                *self.unread_reply.borrow_mut() = Some(why);
                for app in self.windows() {
                    app.show_banner();
                }
            }
        }
    }

    /// Has the banner say that insulrd can't be reached, once it hasn't been
    /// for `INSULRD_AWAY_FOR`, or the one this app started has ended.
    fn tell_away(&self) {
        let Some((since, why)) = self.away.borrow().clone() else { return };
        let ended = daemon::sidecar_ended();
        if ended.is_none() && since.elapsed() < INSULRD_AWAY_FOR {
            return;
        }
        let why = match ended {
            // Translators: {status} is how the program ended, such as
            // "exit status: 1".
            Some(status) => gettext!("{why}; the insulrd this app started stopped ({status})", why, status),
            None => why,
        };
        *self.unreachable.borrow_mut() = Some(gettext!("insulrd isn't reachable: {why}", why));
        for app in self.windows() {
            app.show_banner();
        }
    }

    /// insulrd answers, whatever it says.
    fn back(&self) {
        self.unreachable.borrow_mut().take();
        self.unread_config.set(false);
        if self.away.borrow_mut().take().is_some() {
            daemon::forget_ended_sidecar();
        }
    }

    /// What the banner says of the insulrd the app reached last, when it
    /// doesn't match this app (see `unmatched`).
    fn unmatched(&self) -> Option<(String, bool)> {
        let status = self.status.borrow();
        unmatched(
            &self.insulrd.borrow(),
            self.unread_reply.borrow().as_deref(),
            &status.unreadable,
            crate::far::shown(),
        )
    }

    fn on_status(&self, mut status: Status) {
        self.settings.borrow().order_profiles(&mut status.profiles);
        if crate::far::shown().is_some() {
            commands_from_here(&mut status);
        }
        *self.status.borrow_mut() = status;
        self.connected.set(true);
        self.back();
        // Back after a panic, as an insulrd under the service is, it has
        // written its report.
        if self.lost.replace(false) {
            glib::idle_add_local_once(tell_of_panics);
        }
        self.follow_status();
    }

    /// After `profile_order` changed: the profiles in that order wherever
    /// they're listed.
    pub fn reorder_profiles(&self) {
        self.settings.borrow().order_profiles(&mut self.status.borrow_mut().profiles);
        self.follow_status();
    }

    /// Brings the windows and those waiting on the status up to date with
    /// it.
    fn follow_status(&self) {
        for app in self.windows() {
            app.on_status();
        }
        let ids = profile_ids(&self.status.borrow());
        self.profiles.borrow_mut().retain(|id, _| ids.contains(id));
        self.sync_hosts();

        // listeners may register new listeners; don't hold the borrow
        let status = self.status.borrow().clone();
        let mut listeners = std::mem::take(&mut *self.listeners.borrow_mut());
        listeners.retain(|l| l(&status));
        let mut added = std::mem::take(&mut *self.listeners.borrow_mut());
        listeners.append(&mut added);
        *self.listeners.borrow_mut() = listeners;
    }
}

/// The key of the workspace `name` names in `status`, as `Shared::key_of`
/// finds it, or what's wrong.
fn workspace_named(status: &Status, name: &str) -> Result<String, String> {
    let keys: Vec<&str> =
        status.workspaces.iter().map(|w| w.name.as_str()).chain(status.unreadable.iter().map(String::as_str)).collect();
    if keys.contains(&name) {
        return Ok(name.to_string());
    }
    let called: Vec<&str> = keys.into_iter().filter(|key| Workspace::short(key) == name).collect();
    match called.as_slice() {
        [only] => Ok(only.to_string()),
        [] => Err(format!("there's no workspace called {name}")),
        several => Err(format!("{name} is in several profiles; say which: {}", several.join(", "))),
    }
}

/// The profile `view` belongs to in `status`, when it's known: that of a
/// workspace this Insulr can't read is in its key.
fn profile_in(status: &Status, view: &str) -> Option<String> {
    match view.strip_prefix(HOST).and_then(|rest| rest.strip_prefix(':')) {
        Some(profile) => Some(profile.to_string()),
        None => status.workspaces.iter().find(|p| p.name == view).map(|p| p.profile.clone()).or_else(|| {
            status.unreadable.iter().any(|key| key == view).then(|| Workspace::parse_key(view).0.to_string())
        }),
    }
}

/// What the banner says of `insulrd` when it doesn't match this app: it
/// sent what the app can't read (`unread_reply` says why), it refuses some
/// of what the app and its `insulr` ask, or it has workspaces the app
/// can't show (`unreadable`), until the older of the two is brought up to
/// the other, here or on `far`. With it, whether restarting insulrd does
/// that. A version that differs, with everything read and every request
/// known, isn't worth saying.
fn unmatched(
    insulrd: &daemon::Hello,
    unread_reply: Option<&str>,
    unreadable: &[String],
    far: Option<&insulr_core::hosts::Host>,
) -> Option<(String, bool)> {
    let workspaces: Vec<String> = unreadable.iter().map(|key| Workspace::short(key).to_string()).collect();
    let fails = match (unread_reply.is_some(), workspaces.as_slice()) {
        // Translators: Comes after "so" in the texts that name it {fails}. It's
        // this Insulr that can't, also where insulrd is the older one.
        (true, _) => gettext("it can't read what insulrd says"),
        // Translators: Comes after "so" in the texts that name it {fails}. It's
        // this Insulr that asks, and insulrd that doesn't do it.
        (false, _) if !insulrd.lacking.is_empty() || insulrd.refused => gettext("some of what it asks fails"),
        (false, []) => return None,
        (false, names) => ngettext!(
            // Translators: Comes after "so" in the texts that name it {fails}.
            // It's this Insulr that can't.
            "it can't show workspace {names}",
            "it can't show workspaces {names}",
            names.len(),
            names = crate::dialogs::and_list(names),
        ),
    };
    let (theirs, ours) = (insulrd.version.as_str(), env!("CARGO_PKG_VERSION"));
    let order = match theirs {
        "" => std::cmp::Ordering::Equal,
        theirs => insulr_core::api::compare_versions(theirs, ours),
    };
    // One of the same version that lacks requests is an older build.
    let older = order.is_lt() || (order.is_eq() && unread_reply.is_none() && !insulrd.lacking.is_empty());
    Some(match (far, order.is_gt(), older) {
        (None, true, _) => (
            gettext!(
                // Translators: {theirs} and {ours} are versions, and {fails}
                // is such as "it can't read what insulrd says". If that
                // doesn't fit after your word for so, use a colon.
                "insulrd {theirs} is newer than this Insulr, {ours}, so {fails} until Insulr restarts to match it",
                theirs,
                ours,
                fails,
            ),
            false,
        ),
        (Some(host), true, _) => (
            gettext!(
                // Translators: {theirs} and {ours} are versions, and {fails}
                // is such as "it can't read what insulrd says". If that
                // doesn't fit after your word for so, use a colon.
                "insulrd {theirs} on {host} is newer than this Insulr, {ours}, so {fails} until Insulr here is \
                 upgraded to match it",
                theirs,
                host = host.name,
                ours,
                fails,
            ),
            false,
        ),
        (None, false, true) if theirs != ours => (
            gettext!(
                // Translators: {theirs} and {ours} are versions, and {fails}
                // is such as "it can't read what insulrd says", where it is
                // this Insulr. If that doesn't fit after your word for so, use
                // a colon. It's insulrd that's out of date.
                "insulrd {theirs} is older than this Insulr, {ours}, so {fails} until insulrd restarts",
                theirs,
                ours,
                fails,
            ),
            true,
        ),
        (None, false, true) => {
            // Translators: {fails} is such as "it can't read what insulrd
            // says", where it is this Insulr. If that doesn't fit after your
            // word for so, use a colon. It's insulrd that's out of date.
            (gettext!("insulrd is older than this Insulr, so {fails} until insulrd restarts", fails), true)
        }
        (Some(host), false, true) => {
            let command = format!("insulr host install {}", host.destination);
            let said = match theirs != ours {
                true => gettext!(
                    // Translators: {theirs} and {ours} are versions, and
                    // {fails} is such as "it can't read what insulrd says",
                    // where it is this Insulr. If that doesn't fit after your
                    // word for so, use a colon. It's insulrd on {host} that has
                    // to be upgraded, which {command} does.
                    "insulrd {theirs} on {host} is older than this Insulr, {ours}, so {fails} until it's upgraded: \
                     {command}",
                    theirs,
                    host = host.name,
                    ours,
                    fails,
                    command,
                ),
                false => gettext!(
                    // Translators: {fails} is such as "it can't read what
                    // insulrd says", where it is this Insulr. If that doesn't
                    // fit after your word for so, use a colon. It's insulrd on
                    // {host} that has to be upgraded, which {command} does.
                    "insulrd on {host} is older than this Insulr, so {fails} until it's upgraded: {command}",
                    host = host.name,
                    fails,
                    command,
                ),
            };
            (said, false)
        }
        (far, false, false) => {
            let said = match far {
                Some(host) => gettext!(
                    // Translators: {ours} is a version, and {fails} is such as
                    // "it can't read what insulrd says". If that doesn't fit
                    // after your word for so, use a colon.
                    "insulrd on {host} doesn't match this Insulr, {ours}, so {fails}",
                    host = host.name,
                    ours,
                    fails,
                ),
                // Translators: {ours} is a version, and {fails} is such as "it
                // can't read what insulrd says". If that doesn't fit after
                // your word for so, use a colon.
                None => gettext!("insulrd doesn't match this Insulr, {ours}, so {fails}", ours, fails),
            };
            (unread_reply.map_or(said.clone(), |why| i18n::labeled(&said, why)), false)
        }
    })
}

/// CSS for the windows with CSS class `class`, laid out as `layout`: the
/// space between and around their panes, their panes' corners and the
/// focused one's border, how unfocused panes dim, fade and lose their
/// color, and the space around terminals' text. Of their background, the
/// panes draw `layout.opacity` percent, and the header bar and sidebars
/// `layout.chrome_opacity`: with either below 100, or with an image at
/// `span` behind them all, a window draws no background of its own, and
/// what would show it draws the window's, the sidebars' or the header
/// bar's color at its part's opacity, terminals theirs so (see
/// `terminal`).
/// The roots of tabs draw a border that runs between colors, and the
/// focused pane's glow (see `glide`).
fn look_css(class: &str, layout: &Layout, span: Option<&str>) -> String {
    let opacity = layout.opacity.clamp(terminal::MIN_OPACITY, 100);
    let chrome = layout.chrome_opacity.clamp(terminal::MIN_OPACITY, 100);
    let dim = layout.dim.min(look::MAX_DIM);
    let mut css = String::new();
    if dim > 0 {
        css.push_str(&format!(
            "window.{class} .insulr-pane:not(.active):not(.has-terminal) > overlay > .pane-dim {{ opacity: {}; }}\n",
            f64::from(dim) / 100.0
        ));
    }
    let pane = format!("window.{class} .insulr-pane");
    let border = layout.border.min(look::MAX_BORDER);
    if border != look::BORDER {
        css.push_str(&format!("{pane} {{ border-width: {border}px; }}\n"));
    }
    // The tab draws the focused pane's border (see `Look::draws_border`).
    let gradient = profiles::color(layout.border_gradient.trim()).is_some();
    if border > 0 && (gradient || layout.border_motion != BorderMotion::Jumps) {
        css.push_str(&format!("{pane}.active {{ border-color: transparent; }}\n"));
    }
    let corners = look::corners(layout);
    if corners > 0 {
        css.push_str(&format!("{pane} {{ border-radius: {corners}px; }}\n"));
    }
    // A pane in a corner of the window is as round there as the window,
    // less the gap, so the window's rounding doesn't cut off its border.
    // Maximized or tiled, the window isn't round.
    let gap = layout.gaps.min(look::MAX_GAPS);
    for corner in glide::WINDOW_CORNERS {
        css.push_str(&format!(
            "{pane}.{} {{ border-{corner}-radius: \
             clamp({corners}px, calc(var(--window-radius, 0px) - {gap}px), {}px); }}\n",
            glide::window_corner(corner),
            look::MAX_CORNERS
        ));
    }
    // Faded and gray, all but the band across the header of a pane whose
    // agent needs you or failed, which stays as strong.
    let (fade, gray) = (layout.fade.min(look::MAX_FADE), layout.desaturate.min(100));
    let unbanded = |header: &str| {
        format!(
            "{pane}:not(.active):not(.agent-band) > {header}, \
             {pane}:not(.active):not(.agent-blocked):not(.agent-error) > {header}"
        )
    };
    if fade > 0 || gray > 0 {
        css.push_str(&format!(
            "{pane}:not(.active) > overlay > :not(.pane-header), {}, {} {{ opacity: {}; filter: grayscale({}); }}\n",
            unbanded(".pane-header"),
            unbanded("overlay > .pane-header"),
            f64::from(100 - fade) / 100.0,
            f64::from(gray) / 100.0
        ));
    }
    // One list of what eases, as a second would replace the first, here
    // style.css's slower fade from a header's flash.
    let speed = look::Look::of(layout, gdk::RGBA::BLACK);
    let eases = |property: &str| format!("{property} {}ms ease-out", speed.duration(160));
    let unfocused: Vec<String> = [(fade > 0, "opacity"), (gray > 0, "filter")]
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, p)| eases(p))
        .collect();
    if !unfocused.is_empty() {
        let fresh: Vec<String> = ["background 1s ease-out".into()].into_iter().chain(unfocused.clone()).collect();
        css.push_str(&format!(
            "{pane} > overlay > *, {pane} > .pane-header {{ transition: {}; }}\n",
            unfocused.join(", ")
        ));
        css.push_str(&format!(
            "{pane}.fresh-output-fading > .pane-header, {pane}.fresh-output-fading > overlay > .pane-header \
             {{ transition: {}; }}\n",
            fresh.join(", ")
        ));
    }
    if dim > 0 && layout.animation_speed != 100 {
        css.push_str(&format!("{pane} > overlay > .pane-dim {{ transition-duration: {}ms; }}\n", speed.duration(150)));
    }
    let padding = layout.terminal_padding.min(look::MAX_PADDING);
    if padding > 0 {
        // A terminal a pane lends a preview keeps it there too.
        css.push_str(&format!(
            "{pane} vte-terminal, window.{class} .lent-content vte-terminal {{ padding: {padding}px; }}\n"
        ));
    }
    // The same gap between panes and round them, a strip keeping it at
    // its sides itself.
    let gaps = layout.gaps.min(look::MAX_GAPS);
    if gaps > 0 {
        css.push_str(&format!(
            "window.{class}.background .pane-root paned.pane-split > separator \
             {{ min-width: {gaps}px; min-height: {gaps}px; background: none; box-shadow: none; }}\n\
             window.{class} .pane-root {{ padding: {gaps}px; }}\n\
             window.{class} .pane-root.{} {{ padding-left: 0; padding-right: 0; }}\n",
            strip::HOLDS
        ));
    }
    if layout.blur_dialogs {
        css.push_str(&format!("window.{class} revealer.expo {{ background-color: alpha(@window_bg_color, 0.6); }}\n"));
    }
    if opacity >= 100 && chrome >= 100 && span.is_none() {
        return css;
    }
    // GTK asks the desktop to blur what shows through the window where it
    // draws, its rounded corners left out.
    if span.is_none() && layout.blur_behind && look::desktop_blurs() {
        css.push_str(&format!("window.{class}.see-through.background {{ backdrop-filter: blur(24px); }}\n"));
    }
    if let Some(url) = span {
        css.push_str(&format!(
            "window.{class}.see-through.background {{ background-image: url(\"{url}\"); background-size: cover; \
             background-position: center; background-repeat: no-repeat; }}\n"
        ));
    }
    let part = |color: &str, opacity: u32| format!("color-mix(in srgb, {color} {opacity}%, transparent)");
    let w = format!("window.{class}.see-through.background");
    let window = part("var(--window-bg-color)", opacity);
    let bare = part("var(--window-bg-color)", chrome);
    let sidebar = part("var(--sidebar-bg-color)", chrome);
    let sidebar_backdrop = part("var(--sidebar-backdrop-color)", chrome);
    let header = part("var(--headerbar-bg-color)", chrome);
    css.push_str(&format!(
        "{w} {{ background-color: transparent; }}\n\
         {w} toolbarview:not(.sidebar-pane) > .top-bar, {w} toolbarview:not(.sidebar-pane) > .bottom-bar, \
         {w} tabbar > .box {{ background-color: {header}; }}\n\
         {w} .sidebar-pane, {w} .tab-sidebar, {w} toolbarview.sidebar-pane > .top-bar.raised \
         {{ background-color: {sidebar}; }}\n\
         {w} .sidebar-pane:backdrop, {w} .tab-sidebar:backdrop {{ background-color: {sidebar_backdrop}; }}\n\
         {w} .insulr-pane:not(.has-terminal), {w} .find-bar, {w} paned > separator \
         {{ background-color: {window}; }}\n\
         {w} statuspage {{ background-color: {bare}; }}\n"
    ));
    css
}

/// A terminal insulrd kept running: what it said of its pane, and what
/// insulrd says of it.
type Kept = (terminal::Saved, terminals::Info);

/// What panes use, by pane number, and added up by view and profile.
struct Usage {
    panes: HashMap<u64, usage::Figures>,
    views: HashMap<String, (f64, u64)>,
    profiles: HashMap<String, (f64, u64)>,
}

fn add(sum: &mut (f64, u64), part: (f64, u64)) {
    sum.0 += part.0;
    sum.1 += part.1;
}

/// The profiles insulrd has. Before its first status comes there's only
/// the default one.
fn profile_ids(status: &Status) -> Vec<String> {
    let ids: Vec<String> = status.profiles.iter().map(|p| p.id.clone()).collect();
    if ids.is_empty() { vec![DEFAULT_PROFILE.into()] } else { ids }
}

/// Starts following insulrd before any window opens, which starts the
/// app's own insulrd when there's no service: what `insulr` asks of an
/// Insulr that has no window yet comes through it.
pub fn follow_insulrd() {
    Shared::get();
}

/// Waits up to `within` for insulrd's status numbered `number` or a later
/// one (see `Status::number`), and its first in any case, or for it to say
/// it can't read its configuration. What's asked names workspaces and
/// profiles, which the status has, and it can get here before the status
/// with what the command before it changed does. Says whether it's there.
pub async fn status_heard(number: u64, within: std::time::Duration) -> bool {
    let shared = Shared::get();
    let until = std::time::Instant::now() + within;
    loop {
        if shared.connected.get() && shared.status.borrow().number >= number {
            return true;
        }
        // Nothing more is coming that it can read.
        let unread = shared.unread_config.get() || shared.unread_reply.borrow().is_some();
        if unread || std::time::Instant::now() >= until {
            return false;
        }
        glib::timeout_future(std::time::Duration::from_millis(20)).await;
    }
}

/// Where `insulr open` was run from, as its environment says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum From {
    /// The pane with this number, if it has one.
    Pane(Option<u64>),
    /// The pane showing this terminal, which insulrd keeps.
    Terminal(String),
}

/// Shows `path`, or with `None` the viewer's launcher on `cwd`, in a viewer
/// beside the pane `insulr open viewer --reuse` was run from, in whichever window it's
/// in: in a viewer of its tab, else in a new one. Without that pane, in a
/// new tab of the window used last.
pub fn view_from_terminal(
    application: &adw::Application,
    from: From,
    path: Option<&Path>,
    cwd: &Path,
    shown: opening::Shown,
) -> Result<(), String> {
    if let Some(path) = path.filter(|p| !p.exists()) {
        return Err(format!("there's nothing at {}", path.display()));
    }
    let shared = Shared::get();
    let found = opening::pane_from(&from);
    let dir = || cwd.to_str().map(String::from);
    match found {
        Some((app, leaf)) => {
            let viewer = match path {
                Some(path) => app.view_file(&leaf, path),
                None => {
                    let Some(view) = panes::view_of(&leaf) else { return Err("that pane has gone".into()) };
                    let viewer = app.new_viewer(&view, dir(), None);
                    panes::split(&leaf, &viewer, Direction::Right);
                    Some(viewer)
                }
            };
            if let Some(window) = leaf.root().and_downcast::<gtk::Window>().filter(|_| !panes::keeps_focus()) {
                window.present();
            }
            if let Some(viewer) = viewer {
                shown(&viewer);
            }
        }
        None => {
            let app = match shared.last() {
                Some(app) => app,
                None => {
                    App::start(application, false);
                    shared.last().ok_or("Insulr has no window")?
                }
            };
            let view = app.current_view().unwrap_or_else(|| host_key(&app.profile_id()));
            app.ensure_view(&view);
            let viewer = app.new_viewer(&view, dir(), path);
            app.add_tab(&view, &viewer);
            if !panes::keeps_focus() {
                app.window.present();
            }
            shown(&viewer);
        }
    }
    Ok(())
}

/// Opens a terminal as `insulr open terminal` asks, run from
/// the pane `from` names (which may have gone, or not be Insulr's) in
/// `cwd`: beside that pane, else in the window used last, beside its
/// active pane. It's in the workspace asked for, else that pane's, else
/// the one that window shows, and starts in the directory asked for, else in
/// `cwd`. Calls `opened` with its pane once insulrd has the terminal, if
/// it keeps it, or with why it couldn't open there.
pub fn open_from_command_line(
    application: &adw::Application,
    from: From,
    open: cli::Open,
    cwd: &Path,
    opened: impl FnOnce(Result<gtk::Widget, String>) + 'static,
) -> Result<(), String> {
    let pane = open_terminal(application, from, open, cwd)?;
    once_kept(&pane.clone(), move |kept| opened(kept.map(|_| pane)));
    Ok(())
}

/// `open_from_command_line` with `--wait`: says its pane with `said` once
/// insulrd has the terminal, if it keeps it, then calls `done` once its
/// program has ended, with its exit status as a shell gives it, or with
/// what went wrong.
pub fn open_and_wait(
    application: &adw::Application,
    from: From,
    open: cli::Open,
    cwd: &Path,
    said: opening::Shown,
    done: impl FnOnce(Result<u8, String>) + 'static,
) -> Result<(), String> {
    let pane = open_terminal(application, from, open, cwd)?;
    let done = Rc::new(RefCell::new(Some(done)));
    let finish = move |ended: Result<u8, String>| {
        if let Some(done) = done.borrow_mut().take() {
            done(ended);
        }
    };
    let failed = finish.clone();
    let shown = pane.clone();
    once_kept(&pane, move |kept| match kept {
        Ok(_) => said(&shown),
        Err(e) => failed(Err(e)),
    });
    opening::when_over(&pane, move |status| {
        finish(
            status.map(terminals::shell_status).ok_or_else(|| "the pane closed before its program ended".to_string()),
        )
    });
    Ok(())
}

/// Calls `then` with the id of the terminal insulrd keeps for the terminal
/// pane at `pane` once insulrd has it, which costs a request to insulrd,
/// or with why it couldn't open there. One that another machine keeps, or
/// that nothing keeps, is said at once.
pub(crate) fn once_kept(pane: &gtk::Widget, then: impl FnOnce(Result<Option<String>, String>) + 'static) {
    let Some(id) = terminal::kept(pane) else { return then(Ok(crate::events::terminal_of(pane))) };
    glib::spawn_future_local(async move {
        let asked = Request::Terminal { id: id.clone(), wait_ms: KEPT_WITHIN.as_millis() as u64 };
        let asking = gio::spawn_blocking(move || Client::connect().and_then(|mut client| client.call(&asked)));
        then(match asking.await {
            Ok(Ok(_)) => Ok(Some(id)),
            // It opened, and its program has ended already.
            Ok(Err(e)) if Refused::code_of(&e) == Some(code::ENDED) => Ok(Some(id)),
            Ok(Err(e)) => Err(daemon::said(&e)),
            Err(_) => Err("request thread panicked".into()),
        })
    });
}

/// How long a terminal pane has to open in insulrd, which may be starting
/// as it's asked to.
const KEPT_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

/// The terminal pane `open_from_command_line` opens.
fn open_terminal(
    application: &adw::Application,
    from: From,
    open: cli::Open,
    cwd: &Path,
) -> Result<gtk::Widget, String> {
    let dir = match &open.dir {
        Some(dir) => {
            let dir = cwd.join(dir);
            if !dir.is_dir() {
                return Err(format!("there's no directory {}", dir.display()));
            }
            Some(dir)
        }
        None => None,
    };
    let shared = Shared::get();
    // Its key, or its name when only one profile has a workspace called
    // that.
    let mut open = open;
    if let Some(workspace) = &open.workspace {
        open.workspace = Some(shared.workspace_key(workspace)?);
    }
    let found = opening::pane_from(&from);
    let callers = found.as_ref().and_then(|(_, leaf)| panes::view_of(leaf));
    // Insulr starting for this opens a window already, which a new window
    // would be one too many of.
    let mut started = false;
    let (app, beside) = match found {
        Some((app, leaf)) => (app, Some(leaf)),
        None => {
            let app = match shared.last() {
                Some(app) => app,
                None => {
                    App::start(application, false);
                    started = true;
                    shared.last().ok_or("Insulr has no window")?
                }
            };
            let active = app.active_leaf();
            (app, active)
        }
    };
    let view = open
        .workspace
        .clone()
        .or_else(|| beside.as_ref().and_then(panes::view_of))
        .or_else(|| app.current_view())
        .unwrap_or_else(|| host_key(&app.profile_id()));
    // A pane splits one of its own workspace's.
    let beside = beside.filter(|leaf| panes::view_of(leaf).as_deref() == Some(view.as_str()));
    // Asked from outside the workspace, it starts where the workspace's
    // terminals do, and otherwise where it was asked from.
    let from_outside = open.workspace.is_some() && callers.as_deref() != Some(view.as_str());
    let dir = match dir {
        Some(dir) => Some(dir),
        None if from_outside => None,
        None => Some(cwd.to_path_buf()),
    };
    let dir = dir.and_then(|dir| dir.to_str().map(String::from));
    // Another terminal doesn't pass on how its program ended.
    if open.wait && app.other_terminal(&view).is_some() {
        return Err("--wait needs the built-in terminal, and the profile's preferences pick another".into());
    }
    let made = |app: &Rc<App>| {
        let pane = app.command_pane(&view, dir.clone(), open.command.clone());
        if let Some(title) = &open.title {
            panes::set_name(&pane, Some(title), &app.host());
        }
        pane
    };
    let pane = put_new(application, &app, &view, beside.as_ref(), started, open.place, made)?;
    Ok(pane)
}

/// Puts a new pane, as `made` makes it in a window, where `place` says:
/// beside `beside`, in a new tab, or in a new window unless Insulr has just
/// `started` with one. Without `beside`, it's in a new tab of `app`'s
/// window. It shows the pane, unless it opens to leave the focus where it
/// is (see `panes::Opening`), and gives it.
pub(super) fn put_new(
    application: &adw::Application,
    app: &Rc<App>,
    view: &str,
    beside: Option<&gtk::Widget>,
    started: bool,
    place: cli::PanePlace,
    made: impl Fn(&Rc<App>) -> gtk::Widget,
) -> Result<gtk::Widget, String> {
    // Marked before it's put in place, where it's shown and told of.
    let made = |app: &Rc<App>| {
        let pane = made(app);
        panes::mark_opened(&pane);
        pane
    };
    put(application, app, view, beside, started, place, made)
}

/// `put_new`, but for saying which terminal opened it.
fn put(
    application: &adw::Application,
    app: &Rc<App>,
    view: &str,
    beside: Option<&gtk::Widget>,
    started: bool,
    place: cli::PanePlace,
    made: impl Fn(&Rc<App>) -> gtk::Widget,
) -> Result<gtk::Widget, String> {
    let place = match place {
        cli::PanePlace::Open(place) => cli::PanePlace::Open(panes::sided(place, beside)),
        place => place,
    };
    let pane = match (place, beside) {
        (cli::PanePlace::Peek, _) => {
            app.ensure_view(view);
            app.select(view);
            let pane = made(app);
            app.peek_new(&pane, beside, view);
            app.window.present();
            return Ok(pane);
        }
        (cli::PanePlace::Open(cli::Place::Window), _) if !started => {
            let new = App::new(application, &app.profile_id(), app.layout_for(&app.profile_id()));
            if !new.views.borrow().contains_key(view) {
                new.make_view(view);
            }
            let pane = made(&new);
            new.add_tab(view, &pane);
            new.present_new(view);
            return Ok(pane);
        }
        (cli::PanePlace::Open(cli::Place::Split(dir)), Some(leaf)) => {
            let pane = made(app);
            panes::split(leaf, &pane, dir);
            pane
        }
        (cli::PanePlace::Stack, Some(leaf)) => {
            let pane = made(app);
            panes::stack(leaf, &pane);
            pane
        }
        (place @ (cli::PanePlace::Child | cli::PanePlace::Sibling), Some(leaf)) => {
            let page = manage::page_of(leaf)?;
            let at = {
                let views = app.views.borrow();
                let tree = &views.get(view).ok_or("that workspace isn't open here")?.tree;
                if place == cli::PanePlace::Child { tree.child_of(&page) } else { tree.sibling_of(&page) }
            };
            let pane = made(app);
            app.add_tab_at(view, &pane, at);
            pane
        }
        _ => {
            app.ensure_view_for_tab(view);
            let pane = made(app);
            app.add_tab(view, &pane);
            if !panes::keeps_focus() {
                app.leave_over();
                app.select(view);
                app.window.present();
            }
            return Ok(pane);
        }
    };
    app.show_pane(&pane);
    Ok(pane)
}

/// Goes to the pane numbered `id` (see `panes::id`), in whichever window
/// it's in, as clicking a notification it sent does.
pub fn show_pane_by_id(id: u64) {
    let shared = Shared::get();
    for app in shared.windows() {
        let leaf = access::every_pane(&app).into_iter().find(|leaf| panes::id(leaf) == Some(id));
        if let Some(leaf) = leaf {
            app.show_pane(&leaf);
            return;
        }
    }
    if let Some(app) = shared.last() {
        app.window.present();
    }
}

/// Runs `f` once no tab is being dragged: now, or once the dragged tab has
/// landed. A dragged tab is out of every window meanwhile.
pub fn after_tab_drag(f: impl FnOnce() + 'static) {
    let f: Box<dyn FnOnce()> = Box::new(f);
    let now = TAB_DRAG.with(|drag| match drag.borrow_mut().as_mut() {
        Some(waiting) => {
            waiting.push(f);
            None
        }
        None => Some(f),
    });
    if let Some(f) = now {
        f();
    }
}

/// Follows tab drags through `tabs`, as libadwaita marks every tab view
/// while one is under way.
fn follow_tab_drags(tabs: &adw::TabView) {
    tabs.connect_is_transferring_page_notify(|tabs| {
        if tabs.is_transferring_page() {
            TAB_DRAG.with(|drag| {
                drag.borrow_mut().get_or_insert_with(Vec::new);
            });
        } else if let Some(waiting) = TAB_DRAG.with(|drag| drag.borrow_mut().take()) {
            // Once the drop has put the tab where it goes.
            glib::idle_add_local_once(move || waiting.into_iter().for_each(|f| f()));
        }
    });
}

/// The sidebar's compact form: the host and each workspace as an icon or
/// initials, and the host meter as a bare bar.
struct Compact {
    view: adw::ToolbarView,
    header: adw::HeaderBar,
    nav: gtk::ListBox,
    host_row: gtk::ListBoxRow,
    workspaces: gtk::ListBox,
    /// Opens the list of archived workspaces, while there are some.
    archived: gtk::Button,
    /// Offers a new pane, tab, window, workspace or profile, as the full
    /// sidebar's does.
    add: gtk::MenuButton,
    meters: gtk::Button,
    host_bars: CompactMeter,
    /// The bars of each other host.
    others: gtk::Box,
}

pub struct App {
    pub window: adw::ApplicationWindow,
    /// What `win.` names in it, kept off the session bus.
    actions: gio::SimpleActionGroup,
    shared: Rc<Shared>,
    /// Tells the windows apart, for moving tabs from one to another.
    id: u64,
    /// Tells it from the others in the windows insulrd keeps, in every
    /// Insulr that shows it.
    kept_id: RefCell<String>,
    /// The window's color, its profile's, for windows with the class
    /// `look_class`: this one and its tabs' own.
    look: gtk::CssProvider,
    look_class: String,
    /// The profile shown.
    profile: RefCell<String>,
    /// Its layout: its profile's as it opened or switched to it, with the
    /// changes made in it since (see `set_layout`).
    window_layout: RefCell<Layout>,
    /// The view each profile showed last.
    last_view: RefCell<HashMap<String, String>>,
    pending_profile: RefCell<Option<String>>,
    profile_button: gtk::MenuButton,
    /// What the profile's panes use, beside its button, on a button that
    /// opens the resource usage of that profile.
    profile_usage_label: gtk::Label,
    profile_usage_button: gtk::Button,
    /// Its icon and, with more than one profile, its name.
    profile_icon: gtk::Image,
    profile_name: gtk::Label,
    /// The profiles in the button's menu, and what they were when listed.
    profile_list: gio::Menu,
    profile_list_key: RefCell<String>,
    /// Whether the button shows the profile's name besides its icon, and
    /// which icon.
    profile_shown: RefCell<(bool, String)>,
    profile_action: gio::SimpleAction,
    delete_profile_action: gio::SimpleAction,
    toasts: adw::ToastOverlay,
    banner: adw::Banner,
    nav: gtk::ListBox,
    /// Tab was just pressed in a sidebar (see `take_sidebar_keys`).
    tabbing: Cell<bool>,
    host_row: gtk::ListBoxRow,
    /// Folds away the Host view's tabs listed under its row, while they are.
    host_fold: gtk::Button,
    /// Every view's tabs in one list, which the sidebar shows while it has
    /// them mixed.
    mixed: Rc<mixed::Mixed>,
    /// The New tab button at the foot of the sidebar, while it lists tabs.
    sidebar_new_tab: gtk::Box,
    /// Above the workspaces, unless their tabs are listed under them.
    workspaces_heading: gtk::Label,
    workspaces: gtk::ListBox,
    workspace_rows: RefCell<Vec<WorkspaceRow>>,
    /// Which of them are unused, and the row that folds those away.
    unused: unused::Unused,
    /// Under the workspaces, how many are archived, which opens their list.
    archived_button: gtk::Button,
    archived_label: gtk::Label,
    host_meter: HostMeter,
    /// Under it, the other hosts' (see `Shared::other_hosts`), in both
    /// sidebars.
    other_meters: gtk::Box,
    compact_others: gtk::Box,
    others_shown: RefCell<Vec<(String, HostMeter, CompactMeter)>>,
    /// The host meter at the bottom of the full sidebar.
    meters: gtk::Button,
    sidebar: adw::ToolbarView,
    sidebar_header: adw::HeaderBar,
    /// The full sidebar's button that offers a new pane, tab, window,
    /// workspace or profile, from `add_menu`.
    add: gtk::MenuButton,
    add_menu: gio::Menu,
    /// The keys of the menus' new panes and tabs, by their items' text (see
    /// `show_chords`).
    chords: RefCell<HashMap<String, String>>,
    /// The main menu's button.
    menu_button: gtk::MenuButton,
    compact: Compact,
    paned: gtk::Paned,
    /// The sidebar, full or compact, and the panes.
    layout: gtk::Box,
    /// Holds the full sidebar while it's hidden.
    peek: Peek,
    /// On the sidebar button.
    button_hover: gtk::EventControllerMotion,
    /// Showing or hiding it, once the pointer has stayed or gone a moment.
    peek_wait: RefCell<Option<glib::SourceId>>,
    /// Shows or hides the tab sidebar, and shows it over the panes while
    /// it's hidden, as the sidebar button does the sidebar.
    tab_button: gtk::Button,
    tab_button_hover: gtk::EventControllerMotion,
    tab_peek_wait: RefCell<Option<glib::SourceId>>,
    /// The ends of the header, where the sidebars' buttons go (see
    /// place_sidebar_buttons).
    header_start: gtk::Box,
    header_end: gtk::Box,
    header: adw::HeaderBar,
    /// The panes and the header and banner above them.
    content_view: adw::ToolbarView,
    /// Showing or hiding the top bars in fullscreen, once the pointer has
    /// stayed at the top edge or left them a moment.
    bars_wait: RefCell<Option<glib::SourceId>>,
    /// Whether that's to hide top bars the pointer went past, over the
    /// window's top edge (see `BARS_REACH`).
    bars_passed: Cell<bool>,
    /// Where the pointer last moved in the window, while they're hidden
    /// over the panes.
    bars_pointer: Cell<Option<Moved>>,
    sidebar_button: gtk::Button,
    content: gtk::Stack,
    title: adw::WindowTitle,
    tab_widgets: Vec<gtk::Widget>,
    workspace_actions: Vec<gio::SimpleAction>,
    /// Those that need a view with tabs.
    tab_actions: Vec<gio::SimpleAction>,
    menu: gio::Menu,
    main_menu: gtk::PopoverMenu,
    /// The menu's light and dark switch, for the profile shown.
    theme: adw::ToggleGroup,
    pass_action: gio::SimpleAction,
    sidebar_right_action: gio::SimpleAction,
    sidebar_meter_action: gio::SimpleAction,
    sidebar_queue_action: gio::SimpleAction,
    tab_sidebar_action: gio::SimpleAction,
    tab_sidebar_right_action: gio::SimpleAction,
    header_bar_action: gio::SimpleAction,
    fullscreen_header_action: gio::SimpleAction,
    /// Shown in the header while shortcuts go to the panes.
    pass_indicator: gtk::Button,
    /// In the header, a bell with a badge for how many panes need
    /// attention, which lists them.
    queue: queue::QueueButton,
    /// The queue listed in the sidebar, while the layout has it there.
    sidebar_queue: queue::SidebarQueue,
    /// The notification history's list, while it's open.
    history_list: RefCell<Option<palette::Refill>>,
    /// The preview or peek open over the window, if one is.
    pane_over: RefCell<Option<Rc<peek::Open>>>,
    /// The panes of peeks hidden over the window, to show again.
    kept_peeks: peek::Kept,
    /// The keys that hid a peek or closed a preview, while they're held.
    peek_keys: RefCell<Option<peek::PeekKeys>>,
    /// The toast that says how to take them back.
    pass_toast: RefCell<Option<adw::Toast>>,
    /// The window's shortcuts, refilled when they change.
    window_shortcuts: gio::ListStore,
    chord: RefCell<Option<Chord>>,
    tab_chord: RefCell<Option<TabChord>>,
    /// A tab made during a tab chord asks for its name once the chord ends
    /// (see `name_new_tab`).
    name_after_chord: Cell<bool>,
    /// The tab whose name is being asked for.
    pub tab_asked: RefCell<Option<dialogs::TabAsked>>,
    kind_chord: RefCell<Option<KindChord>>,
    /// Over the panes during a tab chord, with the keys for each kind.
    tab_card: gtk::Box,
    /// Switching workspaces slides the one shown up or down, and switching
    /// profiles fades the whole window into the other's (see `select` and
    /// `set_profile`).
    workspace_transition: Transition,
    profile_transition: Transition,
    /// While a profile's own view is selected, which its fade covers.
    switching_profile: Cell<bool>,
    expo: Expo,
    pub tour: Rc<Tour>,
    moving: RefCell<Option<Move>>,
    resizing: RefCell<Option<Resize>>,
    prefix: RefCell<Option<prefix::Armed>>,
    cheatsheet: Cheatsheet,
    switcher: Switcher,
    /// The panes the focus has been in, for Back and Forward.
    trail: RefCell<trail::Trail>,
    /// When each view and profile was last shown (see `switcher::now`).
    view_seen: RefCell<HashMap<String, u64>>,
    profile_seen: RefCell<HashMap<String, u64>>,
    /// The Host rows' numbers (full and compact), shown with the
    /// workspaces' while the keys that go to them are held, and showing
    /// them once they've been held a moment.
    host_numbers: [gtk::Label; 2],
    /// What the Host view's panes use, while the window shows that.
    host_usage: gtk::Label,
    /// What the profile's panes use, in the header bar, while the
    /// window shows that.
    profile_usage: RefCell<Option<String>>,
    numbers_shown: Cell<bool>,
    /// The menus that make panes offer a local terminal (see
    /// `offers_local`).
    menus_offer_local: Cell<bool>,
    /// The same for the tabs' numbers in the tab sidebar.
    tab_numbers_shown: Cell<bool>,
    popouts: RefCell<Vec<PopOut>>,
    /// Its state is whether the visible tab synchronizes input.
    sync_action: gio::SimpleAction,
    /// The color of the tab whose menu is open, which its Color submenu
    /// marks.
    tab_color_action: gio::SimpleAction,
    /// Its state is whether the tab whose menu is open, else the visible
    /// one, scrolls sideways.
    scrolling_action: gio::SimpleAction,
    /// An arranged tab's active pane is to get the focus once the menu or
    /// the pictures that arranged it have closed: taking it while they're
    /// open would close a menu.
    focus_waits: Cell<bool>,
    /// What had the focus as a key opened the last menu on it (see
    /// `hand_back_focus`).
    menu_opener: RefCell<glib::WeakRef<gtk::Widget>>,
    /// Whether a key was the last thing pressed in one of its windows.
    by_key: Cell<bool>,
    /// The header bar's button that shows how the tab shown is arranged,
    /// its picture, and the arrangements it offers.
    arrange_button: gtk::MenuButton,
    /// The header bar's button that gives the tab shown's panes equal
    /// sizes, shown while they don't have them.
    equalize_button: gtk::Button,
    arrange_glyph: sketch::Glyph,
    arrange_choices: gtk::Box,
    arrange_rows: ArrangeRows,
    /// Where a new pane would go in an arranged tab, over the panes, while
    /// a keyboard split waits.
    landing: gtk::Fixed,
    arrange_chord: RefCell<Option<ArrangeChord>>,
    /// Closing the window was asked about and agreed to, or is being asked,
    /// and whether to quit is being asked here.
    close_agreed: Cell<bool>,
    asking_close: Cell<bool>,
    asking_quit: Cell<bool>,
    /// Views whose terminals have shown output since they were last shown.
    activity: RefCell<HashSet<String>>,
    /// The Host view's rows in the full and compact sidebars, marked while
    /// its terminals have output not seen yet.
    host_rows: [gtk::ListBoxRow; 2],
    /// What they show of its panes' states.
    host_cues: marks::RowCues,
    pub status: Rc<RefCell<Status>>,
    /// By workspace name, and `host_key` for each profile's Host view.
    views: RefCell<HashMap<String, View>>,
    /// Every view's tab menu, and its part that moves the tab to another
    /// window, filled as it opens.
    tab_menu: gio::Menu,
    window_menu: gio::Menu,
    /// Its part that saves the tab as a layout and opens new tabs from
    /// those there are, and the new tab menus' part that does that (see
    /// `fill_layout_menus`), with the layouts they were made with.
    layouts_menu: gio::Menu,
    new_tab_layouts: gio::Menu,
    layout_names: RefCell<Option<Vec<String>>>,
    /// The tab sidebars' new tab menu, shared by every view.
    tab_new_menu: gio::Menu,
    /// The header's buttons for a new tab, splitting right and down and
    /// finding, each with the shortcut that does the same and what it does.
    header_tools: Vec<(gtk::Button, &'static str)>,
    /// What the new tab and split buttons offer when held.
    hold_menus: [gio::Menu; 3],
    /// The part of the profile menu that makes, edits and deletes them.
    manage_profiles: gio::Menu,
    current: RefCell<Option<String>>,
    pending_select: RefCell<Option<String>>,
    menu_page: RefCell<Option<adw::TabPage>>,
    syncing: Cell<bool>,
}

impl App {
    /// Opens the first window, on the profile shown last and laid out as
    /// changed last, in its Host view: that works without insulrd. Opened
    /// by someone, `launched`, rather than for a command, it has the setup
    /// the first time, which offers the tour at its end, and the tour for
    /// someone who hasn't had it.
    pub fn start(app: &adw::Application, launched: bool) {
        install_icons();
        #[cfg(feature = "capture")]
        capture::start();
        let shared = Shared::get();
        if !App::restore(app, &shared) {
            let profile = shared.settings.borrow().profile.clone();
            let this = App::new(app, &profile, None);
            this.select(HOST);
            this.window.present();
        }
        if let Some(this) = shared.last().filter(|_| launched) {
            if shared.fresh {
                dialogs::setup(&this);
            } else if !shared.settings.borrow().toured {
                this.start_tour();
            }
        }
        if shared.newer_session.get()
            && let Some(this) = shared.windows().first()
        {
            this.toast(&gettext(
                "A newer Insulr saved this session, so its windows weren't put back. This Insulr won't save over it",
            ));
        }
    }

    /// Opens the windows the last Insulr had, each with the panes that were
    /// kept in the tabs and splits they were in, or in their peeks, hidden:
    /// the terminals insulrd kept running, the programs keepers kept running
    /// for application panes, and the viewers. Terminals and programs
    /// nothing was written down for get a tab each. False when there's
    /// nothing to bring back, which leaves `start` to open a window as
    /// usual.
    fn restore(application: &adw::Application, shared: &Rc<Shared>) -> bool {
        // What's kept is in views that only insulrd knows of, so while
        // there may be something, an insulrd that isn't running is
        // started and given a moment: the service's socket starts it as
        // this connects, else it's started here. There may be when
        // insulrd wrote this Insulr's windows down, or insulrd is one that
        // was named, which then has them.
        let expected = paths::named_daemon_socket().is_some()
            || paths::machine_state_file(&format!("windows.{}.json", crate::APP_ID)).exists();
        let within = if expected { INSULRD_STARTS_WITHIN } else { INSULRD_ANSWERS_WITHIN };
        let reached = daemon::kept_now(within).or_else(|| {
            if !expected || shared.started_daemon.replace(true) {
                return None;
            }
            daemon::start().ok()?;
            daemon::kept_within(INSULRD_STARTS_WITHIN)
        });
        let Some((status, kept)) = reached else { return false };
        // The windows would otherwise only hear of the views later.
        shared.on_status(status);
        let session = shared.take_at_start(within);
        let (session, mut kept) = shared.showable(session, kept);
        let mut unplaced = shared.unplaced_apps(&session);
        // A terminal or program whose view has gone, with its workspace or
        // profile, goes as that view's panes would have.
        let gone = |running: &follow::Running| running.home().is_some_and(|home| !shared.knows_view(home));
        for (_, running) in kept.extract_if(|_, running| gone(running)) {
            running.end();
        }
        for running in unplaced.extract_if(.., |running| gone(running)) {
            running.end();
        }
        if session.windows.is_empty() && kept.is_empty() && unplaced.is_empty() {
            return false;
        }
        let mut panes = follow::Panes::of(kept);
        let profile = shared.settings.borrow().profile.clone();
        let mut windows = Vec::new();
        // The window used last opens last, in front.
        for saved in session.windows.iter().rev() {
            let this = App::opened_for(application, shared, saved);
            for view in &saved.views {
                this.restore_view(view, &mut panes);
            }
            this.mixed.put_back();
            this.show_opened(saved, true);
            windows.push(this);
        }
        // Once every tab is there for them to belong to.
        for (saved, this) in session.windows.iter().rev().zip(&windows) {
            for view in &saved.views {
                for peek in &view.peeks {
                    this.restored_peek(&view.name, peek, &mut panes);
                }
            }
        }
        // Those nothing was written down for: opened in the last few
        // seconds before a crash, or from outside the app.
        let mut left: Vec<follow::Running> =
            panes.kept.into_values().filter(|running| running.home().is_some()).collect();
        left.sort_by(|a, b| a.since().cmp(&b.since()));
        left.extend(unplaced);
        if !left.is_empty() {
            let this = windows.last().cloned().unwrap_or_else(|| {
                let this = App::new(application, &profile, None);
                windows.push(this.clone());
                this
            });
            for (running, home) in left.iter().filter_map(|running| Some((running, running.home()?))) {
                this.tabs_of(home);
                if let Some(pane) = this.running_pane(home, running) {
                    this.add_tab(home, &pane);
                }
            }
            // One of its own profile's, else its Host view, rather than
            // switching to another profile.
            if this.current.borrow().is_none() {
                let ours = this.profile_id();
                let mut views = left.iter().filter_map(follow::Running::home);
                let view = views.find(|view| this.view_profile(view).as_deref() == Some(ours.as_str()));
                this.present_showing(view.unwrap_or(HOST));
            }
        }
        !windows.is_empty()
    }

    /// Shows the window with `view` in it. A window takes the keyboard
    /// focus as it appears, in its sidebar, where the Host row taking it
    /// would show the Host view instead.
    fn present_showing(self: &Rc<Self>, view: &str) {
        self.show_showing(view, true);
    }

    /// The same, and with `front` false without asking for the window to
    /// be the one in use: nobody here opened it.
    fn show_showing(self: &Rc<Self>, view: &str, front: bool) {
        self.select(view);
        self.syncing.set(true);
        match front {
            true => self.window.present(),
            false => self.window.set_visible(true),
        }
        self.syncing.set(false);
        self.sync_selection();
    }

    /// The pane of a terminal insulrd kept running, in `view`, as `saved`
    /// says it was: a shell's, an editor's or a connection's. It's shown
    /// by the terminal the profile's preferences pick now.
    fn restored_pane(self: &Rc<Self>, view: &str, kept: &terminals::Info, saved: &terminal::Saved) -> gtk::Widget {
        let other = app::terminal_for(&self.view_profile_of(view).settings.borrow());
        let leaf = match (&saved.program, other) {
            // Under the connection's picker, which picks the terminal.
            (Some(terminal::Program { kind: Kind::Connection, launch: Some(launch), .. }), _) => {
                let leaf = connection::restore(&self.connection_env(view), launch.clone(), kept);
                // As `new_terminal` makes them, in a workspace whose
                // terminals connect there.
                if self.terminal_connection(view).as_ref() == Some(launch) {
                    panes::set_kind(&leaf, Kind::Terminal);
                }
                return leaf;
            }
            (program, Some(other)) => {
                let words: Vec<String> =
                    other.words.into_iter().chain(other.exec).chain(terminal::attach_command(&kept.id)).collect();
                // A command run as a terminal's, from `insulr open terminal` and the
                // like, is a terminal's too.
                let shell = program.as_ref().is_none_or(|p| p.kind == Kind::Terminal);
                let kind = if shell { Kind::App } else { Kind::Editor };
                let leaf = app::new(&self.app_env(view), kind, Some(&editor::command_line(&words)), None);
                app::keep(&leaf, &kept.id, kept.ended.is_none().then_some(kept.pid));
                let label = program.as_ref().map(|p| p.label.as_str()).unwrap_or_default();
                app::call(&leaf, if kept.title.is_empty() { label } else { &kept.title });
                app::run(&leaf, None);
                if shell {
                    panes::set_kind(&leaf, Kind::Terminal);
                    if let Some(program) = program {
                        panes::remember_command(&leaf, &program.words);
                    }
                }
                leaf
            }
            (_, None) => terminal::restore(&self.terminal_env(view), kept, saved),
        };
        if let Some(program) = &saved.program {
            panes::remember_directory(&leaf, kept.cwd.as_deref());
            if let Some(name) = &program.pane_type {
                panes::remember_type(&leaf, name);
            }
        }
        // An editor, not a program that shows a file and ends.
        if let Some(program) = saved.program.as_ref().filter(|program| program.kind == Kind::Editor && !program.hold) {
            self.mark_editor(&leaf, program.file.as_deref(), &program.words);
        }
        leaf
    }

    /// A viewer in `view` on what one showed before: the file at `path`,
    /// or the folder it listed. A file that has gone leaves its folder.
    fn restored_viewer(self: &Rc<Self>, view: &str, path: &Path) -> gtk::Widget {
        let folder = |dir: &Path| dir.to_str().filter(|_| dir.is_dir()).map(String::from);
        match path.is_file() {
            true => self.new_viewer(view, path.parent().and_then(folder), Some(path)),
            false => self.new_viewer(view, folder(path).or_else(|| path.parent().and_then(folder)), None),
        }
    }

    /// A window on profile `profile` laid out as `window_layout`, else as
    /// the profile is, showing no view yet.
    fn new(app: &adw::Application, profile: &str, window_layout: Option<Layout>) -> Rc<App> {
        let shared = Shared::get();
        let profile = shared.profile(profile);
        let window_layout = window_layout.unwrap_or_else(|| profile.settings.borrow().layout.clone());
        let id = NEXT_WINDOW.with(|next| next.replace(next.get() + 1));

        // sidebar
        let nav = view_list("Host");
        let host_box = gtk::Box::builder().spacing(10).css_classes(["workspace-row"]).build();
        let host_fold = fold_button();
        let host_name = gtk::Label::builder().label("Host").xalign(0.0).hexpand(true).build();
        let host_cues = marks::RowCues::new(&host_name, None);
        host_box.append(&fold_face(&gtk::Image::from_icon_name("computer-symbolic"), &host_fold));
        let host_text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();
        host_text.append(&name_line(&host_cues));
        let host_detail = gtk::Label::builder()
            .label(crate::far::host_detail())
            .xalign(0.0)
            .css_classes(["caption", "dim-label"])
            .build();
        host_text.append(&host_detail);
        let host_usage = usage_label();
        host_text.append(&host_usage);
        host_box.append(&host_text);
        let host_number = number_badge("0");
        host_box.append(&host_number);
        let host_row = gtk::ListBoxRow::builder()
            .child(&host_box)
            .name(HOST)
            .tooltip_text(gettext("Terminals and browsers on this computer, outside any workspace"))
            .focus_on_click(false)
            .accessible_role(gtk::AccessibleRole::Tab)
            .build();
        crate::a11y::name_by(
            &host_row,
            &[host_name.upcast_ref(), host_cues.tally.upcast_ref(), host_detail.upcast_ref()],
        );
        nav.append(&host_row);
        let workspaces = view_list(&gettext("Workspaces"));
        // Filled with the other menus (see fill_menus).
        let add_menu = gio::Menu::new();
        let add = gtk::MenuButton::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(gettext("New pane, tab, window, workspace, or profile"))
            .menu_model(&add_menu)
            .build();
        let sidebar_header =
            adw::HeaderBar::builder().title_widget(&brand(app, false)).show_end_title_buttons(false).build();
        sidebar_header.pack_start(&add);
        let host_meter = HostMeter::new(&crate::far::meter_name(), hides_meter(&shared, id, usage::THIS_COMPUTER));
        let other_meters = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        let all_meters = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        all_meters.append(&host_meter.root);
        all_meters.append(&other_meters);
        let meters_button = gtk::Button::builder()
            .child(&all_meters)
            .tooltip_text(gettext("Resource usage across all workspaces"))
            .css_classes(["flat", "meters-button"])
            .build();
        let lists = gtk::Box::new(gtk::Orientation::Vertical, 0);
        lists.append(&nav);
        let workspaces_heading = gtk::Label::builder()
            .label(gettext("Workspaces"))
            .xalign(0.0)
            .css_classes(["heading", "sidebar-heading"])
            .build();
        lists.append(&workspaces_heading);
        lists.append(&workspaces);
        let archived_label = gtk::Label::builder().xalign(0.0).css_classes(["dim-label"]).build();
        let archived_box = gtk::Box::builder().spacing(8).build();
        archived_box.append(&gtk::Image::from_icon_name(ARCHIVE_ICON));
        archived_box.append(&archived_label);
        let archived_button = gtk::Button::builder()
            .child(&archived_box)
            .tooltip_text(gettext("Archived workspaces: open one to put it back"))
            .css_classes(["flat", "archived-workspaces"])
            .action_name("win.archived-workspaces")
            .margin_start(6)
            .margin_end(6)
            .visible(false)
            .build();
        lists.append(&archived_button);
        let mixed = mixed::Mixed::new();
        lists.append(&mixed.section);
        let unused = unused::Unused::new(&workspaces, &lists);
        // Filled once the window is made (see `new_tab_button`).
        let sidebar_new_tab = gtk::Box::builder().halign(gtk::Align::Center).visible(false).build();
        let sidebar_body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        // Its rows fit its width, the tabs listed under them too.
        let sidebar_lists = gtk::ScrolledWindow::builder()
            .child(&lists)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();
        sidebar_body.append(&sidebar_lists);
        sidebar_body.append(&sidebar_new_tab);
        let sidebar_queue = queue::SidebarQueue::new();
        sidebar_body.append(&sidebar_queue.root);
        sidebar_body.append(&meters_button);
        let sidebar = adw::ToolbarView::builder().width_request(200).css_classes(["sidebar-pane"]).build();
        sidebar.add_top_bar(&sidebar_header);
        sidebar.set_content(Some(&sidebar_body));
        let compact_host_number = number_badge("0");
        let compact = compact_sidebar(app, &compact_host_number, &host_cues);
        compact.add.set_menu_model(Some(&add_menu));

        // content
        let title = adw::WindowTitle::new("Insulr", "");
        // As Tilix has: a new tab, splitting right and down, and finding.
        let hold_menus = [gio::Menu::new(), gio::Menu::new(), gio::Menu::new()];
        let (new_tab_button, new_tab_popover) = hold_button(NEW_TAB_ICON, &hold_menus[0]);
        let (split_right_button, split_right_popover) = hold_button(SPLIT_RIGHT_ICON, &hold_menus[1]);
        let (split_down_button, split_down_popover) = hold_button(SPLIT_DOWN_ICON, &hold_menus[2]);
        let find_button = gtk::Button::builder().icon_name("edit-find-symbolic").build();
        // How the tab shown is arranged, and the arrangements to pick from.
        let arrange_glyph = sketch::Glyph::new();
        let arrange_choices = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_top(10)
            .margin_bottom(10)
            .margin_start(10)
            .margin_end(10)
            .build();
        let arrange_popover = gtk::Popover::builder().child(&arrange_choices).build();
        let arrange_button = gtk::MenuButton::builder()
            .child(arrange_glyph.widget())
            .popover(&arrange_popover)
            .css_classes(["flat"])
            .build();

        let menu = gio::Menu::new();
        let main_menu = gtk::PopoverMenu::from_model(Some(&menu));
        // The shown profile's style, at the top of the menu (see fill_menu).
        let theme = adw::ToggleGroup::builder().css_classes(["round"]).margin_start(6).margin_end(6).build();
        for t in Theme::ALL {
            theme.add(adw::Toggle::builder().name(t.name()).label(t.label()).build());
        }
        theme.set_active_name(Some(profile.settings.borrow().theme.name()));
        let menu_button = gtk::MenuButton::builder().icon_name("open-menu-symbolic").popover(&main_menu).build();
        crate::a11y::name(&menu_button, &gettext("Main menu"));
        let pass_indicator = gtk::Button::builder()
            .icon_name("input-keyboard-symbolic")
            .css_classes(["pass-indicator"])
            .visible(false)
            .action_name("win.pass-shortcuts")
            .build();

        let profile_list = gio::Menu::new();
        // Filled with the tab menu (see fill_menus).
        let manage_profiles = gio::Menu::new();
        let profile_menu = gio::Menu::new();
        profile_menu.append_section(None, &profile_list);
        profile_menu.append_section(None, &manage_profiles);
        // An image rather than a ButtonContent, as the icon can be a
        // picture from a file.
        let profile_icon = gtk::Image::new();
        let profile_name = gtk::Label::builder().visible(false).build();
        let profile_content = gtk::Box::builder().spacing(6).build();
        profile_content.append(&profile_icon);
        profile_content.append(&profile_name);
        let profile_button = gtk::MenuButton::builder()
            .always_show_arrow(true)
            .menu_model(&profile_menu)
            .child(&profile_content)
            .build();
        profile_button.add_css_class("profile-button");
        // The button shows or hides with what it says.
        let profile_usage_label = usage_label();
        profile_usage_label.set_visible(true);
        let profile_usage_button = gtk::Button::builder()
            .child(&profile_usage_label)
            .valign(gtk::Align::Center)
            .visible(false)
            .css_classes(["flat", "profile-usage-button"])
            .build();

        let sidebar_button = gtk::Button::builder().icon_name("sidebar-show-symbolic").build();
        let tab_button = gtk::Button::new();
        let header_start = gtk::Box::builder().spacing(6).build();
        let header_end = gtk::Box::builder().spacing(6).build();
        // In the middle of the window, where it stays as the sidebar
        // opens and closes.
        let header = adw::HeaderBar::builder().title_widget(&crate::centered::new(&title)).build();
        header.pack_start(&header_start);
        header.pack_end(&header_end);
        header.pack_end(&menu_button);
        header.pack_end(&pass_indicator);
        header.pack_end(&profile_button);
        let queue_button = queue::QueueButton::new();
        header.pack_end(&queue_button.button);
        header.pack_end(&find_button);
        header.pack_end(&arrange_button);
        header.pack_end(&split_down_button);
        header.pack_end(&split_right_button);
        header.pack_end(&new_tab_button);
        // The buttons that come and go, beside what the profile uses, so
        // those that stay don't move.
        let equalize_button = gtk::Button::builder().icon_name(EQUALIZE_ICON).visible(false).build();
        header.pack_end(&equalize_button);
        let kept_peeks = peek::Kept::new();
        header.pack_end(kept_peeks.button());
        header.pack_end(&profile_usage_button);

        let banner = adw::Banner::builder().button_label(pgettext("an action", "Start")).build();
        let content = gtk::Stack::builder().hexpand(true).vexpand(true).build();
        let empty = adw::StatusPage::builder()
            .icon_name("computer-symbolic")
            .title(gettext("No workspace selected"))
            .description(gettext(
                "Create a workspace with the + button. Each one has a directory, environment variables, and a profile.",
            ))
            .build();
        content.add_named(&empty, Some(""));
        // While hidden, the full sidebar waits here, over the panes (see
        // apply_sidebar and connect_peek).
        let peek = Peek::new();
        let workspace_transition = Transition::new(&content);
        let content_overlay = gtk::Overlay::builder().child(&workspace_transition).build();
        content_overlay.add_overlay(kept_peeks.shelf());
        content_overlay.add_overlay(&peek.revealer);
        let cheatsheet = Cheatsheet::new();
        content_overlay.add_overlay(cheatsheet.widget());
        let switcher = Switcher::new();
        content_overlay.add_overlay(switcher.widget());
        let expo = Expo::new();
        content_overlay.add_overlay(expo.widget());
        let tour = Tour::new();
        content_overlay.add_overlay(tour.widget());
        let tab_card = gtk::Box::builder()
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .can_target(false)
            .visible(false)
            .build();
        content_overlay.add_overlay(&tab_card);
        let landing = gtk::Fixed::builder().can_target(false).visible(false).build();
        content_overlay.add_overlay(&landing);
        let button_hover = gtk::EventControllerMotion::new();
        sidebar_button.add_controller(button_hover.clone());
        let tab_button_hover = gtk::EventControllerMotion::new();
        tab_button.add_controller(tab_button_hover.clone());
        let content_view = adw::ToolbarView::new();
        content_view.add_top_bar(&header);
        content_view.add_top_bar(&banner);
        content_view.set_content(Some(&content_overlay));

        // The full sidebar's edge drags to resize it.
        let paned = gtk::Paned::builder()
            .start_child(&sidebar)
            .end_child(&content_view)
            .resize_start_child(false)
            .shrink_start_child(false)
            .shrink_end_child(false)
            .hexpand(true)
            .css_classes(["sidebar-split"])
            .build();
        let layout = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        layout.append(&compact.view);
        layout.append(&paned);
        crate::cue::add_probe(&layout);
        let profile_transition = Transition::new(&layout);
        let toasts = crate::longer::toasts();
        toasts.set_child(Some(&profile_transition));
        // The tour's rings go over everything, sidebars and headers too.
        let marked = gtk::Overlay::builder().child(&toasts).build();
        marked.add_overlay(tour.rings());
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Insulr")
            .default_width(1440)
            .default_height(900)
            .content(&marked)
            .build();
        // As big as the window closed last.
        {
            let settings = shared.settings.borrow();
            if settings.window_width > 200 && settings.window_height > 200 {
                window.set_default_size(settings.window_width, settings.window_height);
            }
            window.set_maximized(settings.maximized);
        }
        insulr_compositor::copies::watch(&window);
        // Added, not set: the builder's list would replace GTK's own.
        window.add_css_class("insulr-main");
        let look_class = format!("insulr-look-{id}");
        window.add_css_class(&look_class);
        let look = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(
            &WidgetExt::display(&window),
            &look,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );

        // The window's actions, as win.NAME. GTK puts what's added to an
        // ApplicationWindow itself on the session bus, where any program could
        // call it, so they're in a group of their own that stays in the app.
        let actions = gio::SimpleActionGroup::new();
        window.insert_action_group("win", Some(&actions));
        let action = |name: &str| {
            let action = gio::SimpleAction::new(name, None);
            actions.add_action(&action);
            action
        };
        let workspace_settings = action("workspace-settings");
        let rename_tab = action("rename-tab");
        let close_tab = action("close-tab");
        let delete_workspace = action("delete-workspace");
        let archive_workspace = action("archive-workspace");
        let archived_workspaces = action("archived-workspaces");
        let preferences = action("preferences");
        let restart_daemon = action(RESTART_DAEMON);
        let copy_debug_info = action(COPY_DEBUG_INFO);
        let about = action(ABOUT);
        let tour_action = action("tour");
        let setup_action = action("setup");
        let shortcuts = action("shortcuts");
        let palette = action("palette");
        let usage_action = action("resource-usage");
        let new_workspace = action("new-workspace");
        let new_child_tab = action("new-child-tab");
        let new_sibling_tab = action("new-sibling-tab");
        let restore_panes = action("restore-panes");
        let equalize_tab = action("equalize-tab");
        let pop_out_tab = action("pop-out-tab");
        let new_window = action("new-window");
        let quit = action("quit");
        let tab_to_new_window = action("tab-to-new-window");
        let save_tab_layout = action("save-tab-layout");
        let rotate_tab = action(ROTATE_TAB);
        let rotate_tab_back = action(ROTATE_TAB_BACK);
        let tab_color_action =
            gio::SimpleAction::new_stateful(TAB_COLOR, Some(glib::VariantTy::STRING), &"".to_variant());
        actions.add_action(&tab_color_action);
        let choose_tab_color = action("choose-tab-color");
        let new_layout_tab = gio::SimpleAction::new("new-layout-tab", Some(glib::VariantTy::STRING));
        actions.add_action(&new_layout_tab);
        let tab_to_window = gio::SimpleAction::new("tab-to-window", Some(glib::VariantTy::UINT64));
        actions.add_action(&tab_to_window);
        let new_tab_of = gio::SimpleAction::new("new-tab", Some(glib::VariantTy::STRING));
        actions.add_action(&new_tab_of);
        // Splits the active pane: "kind:direction", as `pane.split` takes.
        let split_of = gio::SimpleAction::new("split", Some(glib::VariantTy::STRING));
        actions.add_action(&split_of);
        let toggle = |name: &str, on: bool| {
            let action = gio::SimpleAction::new_stateful(name, None, &on.to_variant());
            actions.add_action(&action);
            action
        };
        let fullscreen_action = toggle("fullscreen", false);
        let pass_action = toggle(PASS_SHORTCUTS, shared.settings.borrow().pass_shortcuts);
        let sidebar_right_action = toggle("sidebar-right", window_layout.sidebar_right());
        let sidebar_meter_action = toggle("sidebar-meter", window_layout.sidebar_meter);
        let sidebar_queue_action = toggle("sidebar-queue", window_layout.sidebar_queue);
        let tabs_in_sidebar_action = action(TABS_IN_SIDEBAR);
        let tab_sidebar_action = toggle("tab-sidebar", window_layout.tab_sidebar());
        let tab_sidebar_right_action = toggle("tab-sidebar-right", window_layout.tab_sidebar_right());
        let header_bar_action = toggle("header-bar", window_layout.has_header_bar());
        let fullscreen_header_action = toggle("fullscreen-header", window_layout.fullscreen_header());
        let sync_action = toggle(SYNC_INPUT, false);
        let scrolling_action = toggle(SCROLLING_TAB, false);
        let edge_marks_action = toggle("edge-marks", window_layout.edge_marks);
        strip::set_marks(&window, window_layout.edge_marks);
        let usage_actions: Vec<gio::SimpleAction> = USAGE_IN
            .iter()
            .chain(&USAGE_FIGURES)
            .map(|(name, on)| toggle(name, *on(&mut window_layout.clone())))
            .collect();
        let pane_actions: Vec<gio::SimpleAction> =
            PANE_SWITCHES.iter().map(|(name, on)| toggle(name, *on(&mut window_layout.clone()))).collect();
        // the same, for a workspace named by the target (sidebar row menus)
        let for_workspace = |name: &str| {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            actions.add_action(&action);
            action
        };
        let settings_for = for_workspace("settings-for");
        let delete_for = for_workspace("delete-for");
        let archive_for = for_workspace("archive-for");
        let startup_layout_for = for_workspace("startup-layout-for");
        let startup_layout_tab_for = for_workspace("startup-layout-tab-for");
        let remove_startup_layout_for = for_workspace("remove-startup-layout-for");
        let move_to = gio::SimpleAction::new("move-to", Some(&<(String, String)>::static_variant_type()));
        actions.add_action(&move_to);
        let profile_action =
            gio::SimpleAction::new_stateful("profile", Some(glib::VariantTy::STRING), &profile.id.to_variant());
        actions.add_action(&profile_action);
        let new_profile = action("new-profile");
        let edit_profile = action("edit-profile");
        let delete_profile = action("delete-profile");

        // Every view's tab menu, filled with the shortcuts (see
        // fill_menus). What moves the tab to another window is filled in
        // as it opens (see fill_window_menu).
        let tab_menu = gio::Menu::new();
        let window_menu = gio::Menu::new();

        let host_rows = [host_row.clone(), compact.host_row.clone()];
        let this = Rc::new(App {
            window: window.clone(),
            actions: actions.clone(),
            status: shared.status.clone(),
            shared: shared.clone(),
            id,
            kept_id: RefCell::new(insulr_core::terminals::new_id()),
            look,
            look_class,
            profile: RefCell::new(profile.id.clone()),
            window_layout: RefCell::new(window_layout),
            last_view: RefCell::default(),
            pending_profile: RefCell::default(),
            profile_button,
            profile_usage_label,
            profile_usage_button: profile_usage_button.clone(),
            profile_icon,
            profile_name,
            profile_list,
            profile_list_key: RefCell::default(),
            profile_shown: RefCell::default(),
            profile_action: profile_action.clone(),
            delete_profile_action: delete_profile.clone(),
            toasts,
            banner,
            nav,
            tabbing: Cell::new(false),
            host_row,
            host_fold: host_fold.clone(),
            mixed: mixed.clone(),
            sidebar_new_tab: sidebar_new_tab.clone(),
            workspaces_heading,
            workspaces,
            workspace_rows: RefCell::default(),
            unused,
            archived_button,
            archived_label,
            host_meter,
            other_meters,
            compact_others: compact.others.clone(),
            others_shown: RefCell::default(),
            meters: meters_button.clone(),
            sidebar,
            sidebar_header,
            add: add.clone(),
            add_menu,
            chords: RefCell::default(),
            menu_button,
            compact,
            paned,
            layout,
            peek,
            button_hover,
            peek_wait: RefCell::default(),
            tab_button: tab_button.clone(),
            tab_button_hover,
            tab_peek_wait: RefCell::default(),
            header_start,
            header_end,
            header,
            content_view,
            bars_wait: RefCell::default(),
            bars_passed: Cell::default(),
            bars_pointer: Cell::default(),
            sidebar_button,
            content,
            title,
            tab_widgets: vec![
                new_tab_button.clone().upcast(),
                split_right_button.clone().upcast(),
                split_down_button.clone().upcast(),
                find_button.clone().upcast(),
                arrange_button.clone().upcast(),
                tab_button.clone().upcast(),
            ],
            workspace_actions: vec![workspace_settings.clone(), delete_workspace.clone(), archive_workspace.clone()],
            tab_actions: vec![
                rename_tab.clone(),
                close_tab.clone(),
                new_child_tab.clone(),
                new_sibling_tab.clone(),
                equalize_tab.clone(),
                new_tab_of.clone(),
                split_of.clone(),
                sync_action.clone(),
                scrolling_action.clone(),
                tab_to_new_window.clone(),
                tab_to_window.clone(),
                save_tab_layout.clone(),
                new_layout_tab.clone(),
                rotate_tab.clone(),
                rotate_tab_back.clone(),
                tab_color_action.clone(),
                choose_tab_color.clone(),
            ],
            menu,
            main_menu,
            theme,
            pass_action: pass_action.clone(),
            sidebar_right_action: sidebar_right_action.clone(),
            sidebar_meter_action: sidebar_meter_action.clone(),
            sidebar_queue_action: sidebar_queue_action.clone(),
            tab_sidebar_action: tab_sidebar_action.clone(),
            tab_sidebar_right_action: tab_sidebar_right_action.clone(),
            header_bar_action: header_bar_action.clone(),
            fullscreen_header_action: fullscreen_header_action.clone(),
            pass_indicator,
            queue: queue_button,
            sidebar_queue,
            history_list: RefCell::default(),
            pane_over: RefCell::default(),
            kept_peeks,
            peek_keys: RefCell::default(),
            pass_toast: RefCell::default(),
            window_shortcuts: gio::ListStore::new::<gtk::Shortcut>(),
            chord: RefCell::default(),
            tab_chord: RefCell::default(),
            name_after_chord: Cell::default(),
            tab_asked: RefCell::default(),
            kind_chord: RefCell::default(),
            tab_card,
            workspace_transition,
            profile_transition,
            switching_profile: Cell::new(false),
            expo,
            tour,
            moving: RefCell::default(),
            resizing: RefCell::default(),
            prefix: RefCell::default(),
            cheatsheet,
            switcher,
            trail: RefCell::default(),
            view_seen: RefCell::default(),
            profile_seen: RefCell::default(),
            host_numbers: [host_number, compact_host_number],
            host_usage,
            profile_usage: RefCell::default(),
            numbers_shown: Cell::new(false),
            menus_offer_local: Cell::new(false),
            tab_numbers_shown: Cell::new(false),
            popouts: RefCell::default(),
            sync_action: sync_action.clone(),
            scrolling_action: scrolling_action.clone(),
            focus_waits: Cell::new(false),
            menu_opener: RefCell::default(),
            by_key: Cell::new(false),
            arrange_button: arrange_button.clone(),
            equalize_button: equalize_button.clone(),
            arrange_glyph,
            arrange_choices,
            arrange_rows: ArrangeRows::new(),
            landing,
            arrange_chord: RefCell::default(),
            tab_color_action: tab_color_action.clone(),
            close_agreed: Cell::new(false),
            asking_close: Cell::new(false),
            asking_quit: Cell::new(false),
            activity: RefCell::default(),
            host_rows,
            host_cues,
            views: RefCell::default(),
            tab_menu,
            window_menu,
            layouts_menu: gio::Menu::new(),
            new_tab_layouts: gio::Menu::new(),
            layout_names: RefCell::default(),
            tab_new_menu: gio::Menu::new(),
            header_tools: vec![
                (new_tab_button.clone(), NEW_TAB),
                (split_right_button.clone(), "split-right"),
                (split_down_button.clone(), "split-down"),
                (find_button.clone(), "find"),
            ],
            hold_menus,
            manage_profiles,
            current: RefCell::default(),
            pending_select: RefCell::default(),
            menu_page: RefCell::default(),
            syncing: Cell::new(false),
        });
        shared.windows.borrow_mut().push(this.clone());
        // The split buttons say what they make beside the active pane now.
        for (button, id) in this.header_tools.iter().filter(|(_, id)| id.starts_with("split-")) {
            let (weak, id) = (Rc::downgrade(&this), *id);
            button.connect_query_tooltip(move |_, _, _, _, tooltip| {
                let Some(leaf) = weak.upgrade().and_then(|this| this.active_leaf()) else { return false };
                tooltip.set_text(Some(&tool_tip(id, &let_go_makes(&leaf))));
                true
            });
        }
        this.queue.button.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| {
                this.open_queue();
            }
        ));
        crate::queue::changed();
        let weak = Rc::downgrade(&this);
        this.tour.set_finder(move |name| weak.upgrade().map(|this| this.tour_marks(name)).unwrap_or_default());
        let weak = Rc::downgrade(&this);
        this.tour.set_avoid(move |parent| {
            let this = weak.upgrade()?;
            let leaf = this.active_leaf().filter(|l| l.is_mapped() && !this.expo.is_open())?;
            leaf.compute_bounds(parent)
        });

        this.nav.connect_row_selected(glib::clone!(
            #[weak]
            this,
            move |_, row| {
                if !this.syncing.get() && row.is_some() {
                    if this.tabbing.get() {
                        return this.sync_selection();
                    }
                    this.select(HOST);
                }
            }
        ));
        this.host_fold.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| this.toggle_fold(&host_key(&this.profile_id()))
        ));
        this.mixed.connect(&this);
        this.connect_unused();
        this.take_sidebar_keys(&this.sidebar, [&this.nav, &this.workspaces]);
        this.take_sidebar_keys(&this.compact.view, [&this.compact.nav, &this.compact.workspaces]);
        this.leave_with_escape(&this.header);
        this.sidebar_new_tab.append(&this.new_tab_button(None));
        for list in [&this.workspaces, &this.compact.nav, &this.compact.workspaces] {
            list.connect_row_selected(glib::clone!(
                #[weak]
                this,
                move |_, row| {
                    if let (false, Some(row)) = (this.syncing.get(), row) {
                        if this.tabbing.get() {
                            return this.sync_selection();
                        }
                        this.select(&row.widget_name());
                    }
                }
            ));
        }
        for button in [&meters_button, &this.compact.meters] {
            button.connect_clicked(glib::clone!(
                #[weak]
                this,
                move |_| this.show_usage(None, None)
            ));
        }
        this.profile_usage_button.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| this.show_usage(None, Some(this.profile_id()))
        ));
        this.sidebar_button.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| {
                this.cycle_sidebar();
            }
        ));
        this.tab_button.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| {
                this.toggle_tab_sidebar();
            }
        ));
        this.connect_peek(SidebarOf::Workspaces, &content_overlay, &this.peek);
        this.connect_peek_button(SidebarOf::Workspaces);
        this.connect_peek_button(SidebarOf::Tabs);
        this.connect_top_bars();
        this.show_top_bars();
        this.paned.set_position(this.sidebar_width());
        let weak = Rc::downgrade(&this);
        panes::on_divider_dragged(&this.paned, move |width| {
            if let Some(this) = weak.upgrade() {
                this.set_layout(|l| l.sidebar_width = width);
            }
        });
        this.apply_sidebar();
        this.theme.connect_active_name_notify(glib::clone!(
            #[weak]
            this,
            move |group| {
                let theme = Theme::from_name(&group.active_name().unwrap_or_default());
                this.set_theme(&this.current_profile(), theme);
            }
        ));
        new_tab_button.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| {
                this.new_tab(Kind::Terminal);
            }
        ));
        for (button, dir) in [(&split_right_button, Direction::Right), (&split_down_button, Direction::Down)] {
            button.connect_clicked(glib::clone!(
                #[weak]
                this,
                move |_| this.split_active_default(dir)
            ));
        }
        // Double-clicking the sidebar where nothing is opens a new tab, as
        // the tab sidebar's space does.
        let weak = Rc::downgrade(&this);
        on_empty_double_click(&sidebar_lists, move || {
            if let Some(this) = weak.upgrade() {
                this.new_tab(Kind::Terminal);
            }
        });
        this.equalize_button.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |button| {
                this.equalize_panes();
                button.set_visible(false);
            }
        ));
        find_button.connect_clicked(glib::clone!(
            #[weak]
            this,
            move |_| {
                let toggled = |l| terminal::toggle_find(&l) || browser::toggle_find(&l) || viewer::toggle_find(&l);
                if !this.active_leaf().is_some_and(toggled) {
                    this.toast(&gettext(
                        "Find looks through a terminal's output or a page, and the active pane shows neither",
                    ));
                }
            }
        ));
        // Asks first while terminals are running something, as Tilix does.
        // Programs in application panes get to close their windows (and save
        // their sessions) rather than being stopped with the window.
        this.window.connect_close_request(glib::clone!(
            #[weak]
            this,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |window| {
                let about = format!("closing window {}", this.id);
                // Quitting, once agreed to, closes it whatever it asks.
                if !this.close_agreed.get() && (this.asking_quit.get() || this.asking_close.get()) {
                    asking::again(if this.asking_quit.get() { QUIT_HEADING } else { &about });
                    return glib::Propagation::Stop;
                }
                if this.close_agreed.get() {
                    this.closed();
                    return glib::Propagation::Proceed;
                }
                let mut running = this.running_anywhere();
                // Insulr closes with its last window, and insulrd keeps
                // what those terminals run, and a keeper its programs.
                let last = this.shared.windows().len() == 1;
                if last {
                    running.retain(|busy| !busy.kept);
                }
                let weak = Rc::downgrade(&this);
                let ending = move || -> Vec<gtk::Widget> {
                    let panes = weak.upgrade().map(|this| access::every_pane(&this)).unwrap_or_default();
                    panes.into_iter().filter(|leaf| !last || !outlives_insulr(leaf)).collect()
                };
                let agreed = closing::still_open(&ending());
                let weak = Rc::downgrade(&this);
                let close_now = move || {
                    // Being asked about, it closes once that's answered.
                    let this = weak.upgrade().filter(|this| !this.asking_quit.get() && !this.asking_close.get());
                    if let Some(this) =
                        this.filter(|this| this.shared.windows().iter().any(|app| Rc::ptr_eq(app, this)))
                    {
                        this.close_agreed.set(true);
                        this.window.close();
                    }
                };
                if !running.is_empty() {
                    this.asking_close.set(true);
                    let weak = Rc::downgrade(&this);
                    let over = window.clone().upcast();
                    this.confirm_close(&over, Closing::Window, &about, &running, &[], &[], move |close| {
                        let Some(this) = weak.upgrade() else { return };
                        this.asking_close.set(false);
                        if close {
                            closing::after(ending, agreed, close_now);
                        }
                    });
                    return glib::Propagation::Stop;
                }
                if !closing::to_ask(&ending(), &agreed).is_empty() {
                    closing::after(ending, agreed, close_now);
                    return glib::Propagation::Stop;
                }
                this.closed();
                glib::Propagation::Proceed
            }
        ));
        this.connect_sidebar_queue();
        this.banner.connect_button_clicked(glib::clone!(
            #[weak]
            this,
            move |_| {
                let gone = this.shared.unreachable.borrow().is_some() && !this.shared.unread_config.get();
                match gone {
                    true => this.start_daemon(),
                    false => this.restart_daemon(),
                }
            }
        ));
        shortcuts.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, _| dialogs::preferences(&this, Some(dialogs::SHORTCUTS_PAGE))
        ));
        preferences.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, _| dialogs::preferences(&this, None)
        ));
        restart_daemon.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, _| this.restart_daemon()
        ));
        copy_debug_info.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, _| this.copy_debug_info()
        ));
        about.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, _| this.show_about()
        ));
        let on_current = |action: &gio::SimpleAction, f: fn(&Rc<App>, &str)| {
            action.connect_activate(glib::clone!(
                #[weak]
                this,
                move |_, _| {
                    if let Some(name) = this.current_vm() {
                        f(&this, &name);
                    }
                }
            ));
        };
        on_current(&workspace_settings, dialogs::workspace_settings);
        on_current(&delete_workspace, dialogs::delete_workspace);
        on_current(&archive_workspace, |app, name| app.archive(name));
        archived_workspaces.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, _| this.open_archived()
        ));
        for (action, f) in [
            (&palette, (|app| app.open_palette()) as fn(&Rc<App>)),
            (&usage_action, |app| app.show_usage(None, None)),
            (&tour_action, |app| app.start_tour()),
            (&setup_action, |app| dialogs::setup(app)),
            (&new_workspace, dialogs::new_workspace),
            (&new_child_tab, |app| {
                if let Some(page) = app.menu_target() {
                    app.new_tab_at(Kind::Terminal, TabPlace::Child, Some(&page));
                }
            }),
            (&new_sibling_tab, |app| {
                if let Some(page) = app.menu_target() {
                    app.new_tab_at(Kind::Terminal, TabPlace::Sibling, Some(&page));
                }
            }),
            (&restore_panes, |app| app.restore_panes()),
            (&equalize_tab, |app| {
                if let Some(page) = app.menu_target() {
                    panes::equalize_all(&page.child());
                }
            }),
            (&pop_out_tab, |app| {
                if let Some(page) = app.menu_target() {
                    app.pop_out_tab(&page);
                }
            }),
            (&new_window, |app| app.new_window()),
            (&quit, |app| app.quit()),
            (&tab_to_new_window, |app| {
                if let Some(page) = app.menu_target() {
                    app.send_tab(&page, None);
                }
            }),
            (&save_tab_layout, |app| {
                if let Some(page) = app.menu_target() {
                    app.ask_save_layout(&page);
                }
            }),
            (&rotate_tab, |app| {
                if let Some(page) = app.menu_target() {
                    app.rotate_tab(&page.child(), true);
                }
            }),
            (&rotate_tab_back, |app| {
                if let Some(page) = app.menu_target() {
                    app.rotate_tab(&page.child(), false);
                }
            }),
            (&choose_tab_color, |app| {
                let Some(page) = app.menu_target() else { return };
                let current = panes::tab_color(&page.child());
                let (app, weak) = (Rc::downgrade(app), page.downgrade());
                panes::choose_color(&page.child(), current.as_deref(), move |chosen| {
                    if let (Some(app), Some(page)) = (app.upgrade(), weak.upgrade()) {
                        app.color_tab(&page, Some(&chosen));
                    }
                });
            }),
            (&fullscreen_action, |app| {
                if app.window.is_fullscreen() {
                    app.window.unfullscreen();
                } else {
                    app.window.fullscreen();
                }
            }),
            (&pass_action, |app| {
                let on = app.shared.settings.borrow().pass_shortcuts;
                app.set_pass_shortcuts(!on);
            }),
            (&sidebar_right_action, |app| {
                let side = if app.window_layout.borrow().sidebar_right() { Side::Left } else { Side::Right };
                app.set_sidebar_side(side);
            }),
            (&sidebar_meter_action, |app| app.set_sidebar(|l| l.sidebar_meter = !l.sidebar_meter)),
            (&sidebar_queue_action, |app| app.set_sidebar(|l| l.sidebar_queue = !l.sidebar_queue)),
            // Apart, under each workspace, mixed, and round again.
            (&tabs_in_sidebar_action, |app| {
                app.set_sidebar(|l| {
                    l.tabs_in_sidebar = match l.tabs_in_sidebar {
                        SidebarTabs::Apart => SidebarTabs::Grouped,
                        SidebarTabs::Grouped => SidebarTabs::Mixed,
                        SidebarTabs::Mixed => SidebarTabs::Apart,
                    }
                })
            }),
            // Along the top, on the left, on the right, and round again.
            (&tab_sidebar_action, |app| {
                let tabs = match app.window_layout.borrow().workspace_tabs {
                    TabPlacement::Top => TabPlacement::Left,
                    TabPlacement::Left => TabPlacement::Right,
                    TabPlacement::Right => TabPlacement::Top,
                };
                app.set_workspace_tabs(tabs);
            }),
            (&tab_sidebar_right_action, |app| {
                let tabs = match app.window_layout.borrow().workspace_tabs {
                    TabPlacement::Left => TabPlacement::Right,
                    TabPlacement::Right => TabPlacement::Left,
                    TabPlacement::Top => return,
                };
                app.set_workspace_tabs(tabs);
            }),
            (&header_bar_action, |app| {
                let shown = app.window_layout.borrow().has_header_bar();
                app.set_header(if shown { HeaderBar::TopEdge } else { HeaderBar::Windowed });
            }),
            (&fullscreen_header_action, |app| {
                let kept = app.window_layout.borrow().fullscreen_header();
                app.set_header(if kept { HeaderBar::Windowed } else { HeaderBar::Always });
            }),
            (&sync_action, |app| app.toggle_sync()),
            (&scrolling_action, |app| {
                if let Some(page) = app.menu_target() {
                    let root = page.child();
                    let scrolls = panes::arranged(&root).arrangement == Arrangement::Scroll;
                    app.arrange_root(&root, if scrolls { Arrangement::Manual } else { Arrangement::Scroll });
                }
                app.show_scrolling();
            }),
            (&edge_marks_action, |app| {
                app.set_layout(|l| l.edge_marks = !l.edge_marks);
                let on = app.window_layout.borrow().edge_marks;
                if let Some(action) = app.actions.lookup_action("edge-marks").and_downcast::<gio::SimpleAction>() {
                    action.set_state(&on.to_variant());
                }
                strip::set_marks(&app.window, on);
            }),
        ] {
            action.connect_activate(glib::clone!(
                #[weak]
                this,
                move |_, _| f(&this)
            ));
        }
        new_tab_of.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, target| {
                if let Some(made) = target.and_then(|t| t.get::<String>()).and_then(|k| this.new_pane_named(&k)) {
                    this.new_tab_of(&made);
                }
            }
        ));
        split_of.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, target| {
                let Some(target) = target else { return };
                // A pane type's split is the window's to make; a kind's,
                // the pane's.
                let typed = target.get::<String>().filter(|t| t.starts_with(TYPED)).and_then(|t| {
                    let (name, dir) = t.rsplit_once(':')?;
                    let spot = match dir {
                        panes::STACKED => Spot::Stacked,
                        _ => Spot::Side(Direction::ALL.into_iter().find(|d| d.name() == dir)?),
                    };
                    Some((this.new_pane_named(name)?, spot))
                });
                match (typed, this.active_leaf()) {
                    (Some((made, Spot::Side(dir))), _) => {
                        this.split_as(&made, dir);
                    }
                    (Some((made, spot @ (Spot::Stacked | Spot::Under))), _) => {
                        this.stack_as(&made, spot == Spot::Under);
                    }
                    (None, Some(leaf)) => {
                        let _ = leaf.activate_action("pane.split", Some(target));
                    }
                    (None, None) => {}
                }
            }
        ));
        tab_to_window.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, target| {
                let id = target.and_then(|t| t.get::<u64>());
                let to = this.shared.windows().into_iter().find(|a| Some(a.id) == id);
                if let (Some(to), Some(page)) = (to, this.menu_target()) {
                    this.send_tab(&page, Some(to));
                }
            }
        ));
        this.window.connect_fullscreened_notify(glib::clone!(
            #[weak]
            this,
            move |window| {
                fullscreen_action.set_state(&window.is_fullscreen().to_variant());
                this.show_top_bars();
            }
        ));
        // Which pane is in use, for its events.
        this.window.connect_focus_widget_notify(|_| crate::events::look_soon());
        this.hand_back_focus(this.window.upcast_ref());
        this.hide_numbers_in_menus(this.window.upcast_ref());
        this.follow_use(this.window.upcast_ref());
        let on_target = |action: &gio::SimpleAction, f: fn(&Rc<App>, &str)| {
            action.connect_activate(glib::clone!(
                #[weak]
                this,
                move |_, target| {
                    if let Some(name) = target.and_then(|t| t.get::<String>()) {
                        f(&this, &name);
                    }
                }
            ));
        };
        on_target(&settings_for, dialogs::workspace_settings);
        on_target(&delete_for, dialogs::delete_workspace);
        on_target(&archive_for, |app, name| app.archive(name));
        on_target(&startup_layout_for, |app, name| app.save_startup_layout(name));
        on_target(&remove_startup_layout_for, |app, name| app.remove_startup_layout(name));
        on_target(&new_layout_tab, |app, name| app.apply_named_layout(name));
        on_target(&startup_layout_tab_for, |app, name| app.open_startup_layout(name));
        move_to.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, target| {
                if let Some((name, profile)) = target.and_then(|t| t.get::<(String, String)>()) {
                    this.move_workspace(&name, &profile);
                }
            }
        ));
        profile_action.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, target| {
                if let Some(id) = target.and_then(|t| t.get::<String>()) {
                    this.set_profile(&id, None);
                }
            }
        ));
        for (action, f) in [
            (&new_profile, dialogs::new_profile as fn(&Rc<App>)),
            (&edit_profile, dialogs::edit_profile),
            (&delete_profile, dialogs::delete_profile),
        ] {
            action.connect_activate(glib::clone!(
                #[weak]
                this,
                move |_, _| f(&this)
            ));
        }
        this.fill_arrange_choices();
        tab_color_action.connect_activate(glib::clone!(
            #[weak]
            this,
            move |action, color| {
                let color = color.and_then(|c| c.get::<String>()).unwrap_or_default();
                action.set_state(&color.to_variant());
                if let Some(page) = this.menu_target() {
                    this.color_tab(&page, Some(color.as_str()).filter(|c| !c.is_empty()));
                }
            }
        ));
        rename_tab.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, _| {
                let from_menu = this.menu_page.borrow().is_some();
                if let Some(page) = this.menu_target() {
                    this.rename_popover(&page, None, from_menu);
                }
            }
        ));
        close_tab.connect_activate(glib::clone!(
            #[weak]
            this,
            move |_, _| {
                if let (Some(page), Some(tabs)) = (this.menu_target(), this.current_tabs()) {
                    tabs.close_page(&page);
                }
            }
        ));

        for (action, (_, on)) in usage_actions.iter().zip(USAGE_IN.into_iter().chain(USAGE_FIGURES)) {
            action.connect_activate(glib::clone!(
                #[weak]
                this,
                move |action, _| {
                    this.set_layout(|l| *on(l) = !*on(l));
                    let state = *on(&mut this.window_layout.borrow_mut());
                    action.set_state(&state.to_variant());
                    this.shared.refresh_usage();
                }
            ));
        }
        for (action, (_, on)) in pane_actions.iter().zip(PANE_SWITCHES) {
            action.connect_activate(glib::clone!(
                #[weak]
                this,
                move |action, _| {
                    this.set_layout(|l| *on(l) = !*on(l));
                    let state = *on(&mut this.window_layout.borrow_mut());
                    action.set_state(&state.to_variant());
                    this.apply_panes_layout();
                }
            ));
        }
        this.apply_panes_layout();
        this.shared.apply_look();
        // What's behind a dialog or the expo blurs while the look says.
        this.window.connect_visible_dialog_notify(glib::clone!(
            #[weak]
            this,
            move |_| this.show_frost()
        ));
        this.expo.widget().connect_reveal_child_notify(glib::clone!(
            #[weak]
            this,
            move |_| this.show_frost()
        ));
        // Closed without a pane picked, as by Escape, the active pane has
        // the keys again, not the hidden button that had them.
        this.expo.widget().connect_reveal_child_notify(glib::clone!(
            #[weak]
            this,
            move |expo| {
                if expo.reveals_child() {
                    return;
                }
                let expo = expo.downgrade();
                glib::idle_add_local_once(move || {
                    let Some(expo) = expo.upgrade() else { return };
                    let focus = gtk::prelude::GtkWindowExt::focus(&this.window);
                    if focus.is_none_or(|f| f.is_ancestor(&expo))
                        && let Some(leaf) = this.tab_leaf()
                    {
                        panes::focus(&leaf);
                    }
                });
            }
        ));
        this.shared.sync_usage();
        this.install_shortcuts();
        this.show_pass_shortcuts();
        this.update_profile_menu();
        this.fill_window_menu();
        this.fill_layouts_on_show(&new_tab_popover);
        let adds = [this.add.popover(), this.compact.add.popover()].into_iter().flatten();
        for popover in adds.collect::<Vec<_>>() {
            this.fill_layouts_on_show(&popover);
            this.show_chords(&popover);
        }
        for popover in [&new_tab_popover, &split_right_popover, &split_down_popover] {
            this.show_chords(popover);
        }
        for row in this.host_rows.clone() {
            this.add_row_menu(&row, HOST);
            this.startup_on_double_click(&row, HOST);
            this.hover_view(&row, HOST);
        }
        this.restyle();
        // What insulrd has said so far, for a window opened after the
        // first.
        if this.shared.connected.get() {
            this.on_status();
        }
        this.show_banner();
        this
    }

    /// A window for the profile and view this one shows, the view with a
    /// terminal of its own there.
    fn new_window(self: &Rc<Self>) {
        let Some(application) = self.window.application().and_downcast::<adw::Application>() else { return };
        let new = App::new(&application, &self.profile_id(), self.layout_for(&self.profile_id()));
        new.select(&self.current_view().unwrap_or_else(|| HOST.into()));
        new.window.present();
    }

    /// Whether `window` is this one, or one of its own: a tab's, or a
    /// pane's fullscreen one.
    fn owns(&self, window: &gtk::Window) -> bool {
        window == self.window.upcast_ref::<gtk::Window>()
            || window.transient_for().as_ref() == Some(self.window.upcast_ref())
            || self.popouts.borrow().iter().any(|p| p.window.upgrade().as_ref() == Some(window))
    }

    /// Lets the window go as it closes: the programs in its application
    /// panes get to close their windows, its tabs' own windows close, and
    /// its panes go with it.
    fn closed(&self) {
        // New windows start as big as this one was.
        let (width, height) = self.window.default_size();
        let maximized = self.window.is_maximized();
        let result = {
            let mut settings = self.shared.settings.borrow_mut();
            let changed =
                (settings.window_width, settings.window_height, settings.maximized) != (width, height, maximized);
            settings.window_width = width;
            settings.window_height = height;
            settings.maximized = maximized;
            if changed { settings.save() } else { Ok(()) }
        };
        if let Err(e) = result {
            self.toast(&e);
        }
        // The last window: Insulr closes with it. Where its kept terminals
        // are is written down, and they stay running as their panes go.
        if self.shared.windows().len() == 1 {
            self.shared.save_session_now();
            terminal::leave_running();
        }
        let popouts: Vec<gtk::Window> = self.popouts.borrow().iter().filter_map(|p| p.window.upgrade()).collect();
        let mut windows = vec![self.window.clone().upcast::<gtk::Window>()];
        windows.extend(popouts.iter().cloned());
        self.end_kept_peeks();
        app::close_in(&windows);
        for window in popouts {
            close_dialogs(&window);
            window.destroy();
        }
        gtk::style_context_remove_provider_for_display(&WidgetExt::display(&self.window), &self.look);
        self.shared.forget(self);
        // The workspaces only it had tabs in.
        for app in self.shared.windows() {
            app.show_folds();
        }
        crate::events::look_now();
        self.shared.apply_look();
        self.shared.sync_usage();
        // Once the window has gone, so it doesn't show them going.
        let views: Vec<View> = self.views.borrow_mut().drain().map(|(_, view)| view).collect();
        let content = self.content.clone();
        glib::idle_add_local_once(move || {
            for view in views {
                content.remove(&view.stack);
            }
        });
    }

    /// Shows this window in its profile's color, and gives the app the
    /// profile's style and interface font while it's the window used last.
    fn restyle(&self) {
        let profile = self.current_profile();
        self.look.load_from_string(&profile.look(&self.look_class));
        self.show_see_through();
        self.apply_motion();
        if self.shared.is_last(self) {
            self.shared.style(&profile);
        }
        dialogs::note_settings(self, &profile.settings.borrow());
    }

    /// Lets the desktop show through this window and the windows of its
    /// popped-out tabs while the window settings draw less than all of their
    /// background, or an image behind them all (see `look_css`).
    fn show_see_through(&self) {
        let on = {
            let layout = self.window_layout.borrow();
            layout.opacity < 100 || layout.chrome_opacity < 100
        } || self.spanned_image().is_some();
        let popped = self.popouts.borrow().iter().filter_map(|p| p.window.upgrade()).collect::<Vec<_>>();
        for window in std::iter::once(self.window.clone().upcast::<gtk::Window>()).chain(popped) {
            if on {
                window.add_css_class("see-through");
            } else {
                window.remove_css_class("see-through");
            }
        }
    }

    /// Gives every window the look its layout and background have now.
    pub fn apply_looks(&self) {
        self.shared.apply_look();
    }

    /// The background image that spans this window, as it shows now: its
    /// profile's, when it fits it so, blurred once a copy has been.
    fn spanned_image(&self) -> Option<std::path::PathBuf> {
        let profile = self.current_profile();
        let settings = profile.settings.borrow();
        let path = settings.terminal_background_image.trim();
        if path.is_empty() || settings.terminal_image_fit != crate::settings::ImageFit::Span {
            return None;
        }
        let shared = Rc::downgrade(&self.shared);
        Some(crate::backdrop::shown(path, settings.terminal_image_blur, move || {
            if let Some(shared) = shared.upgrade() {
                shared.apply_look();
            }
        }))
    }

    /// How often what's used is read again, in seconds, for every window.
    pub fn usage_seconds(&self) -> u32 {
        self.shared.settings.borrow().usage_seconds
    }

    pub fn set_usage_seconds(&self, seconds: u32) {
        self.shared.set_usage_seconds(seconds);
    }

    /// What Escape does in a peek or a preview, in every window.
    pub fn peek_escape(&self) -> PeekEscape {
        self.shared.settings.borrow().peek_escape
    }

    /// The size a peek was last dragged to, in percent of the
    /// window's width and height, while one has been.
    fn peek_size(&self) -> Option<(u32, u32)> {
        let settings = self.shared.settings.borrow();
        let (width, height) = (settings.peek_width.min(100), settings.peek_height.min(100));
        (width > 0 && height > 0).then_some((width, height))
    }

    /// Saves `width` and `height`, in pixels, which a peek was
    /// dragged to, as shares of the window, for the next to open at.
    fn set_peek_size(&self, width: i32, height: i32) {
        let share = |n: i32, of: i32| (f64::from(n) * 100.0 / f64::from(of.max(1))).round().clamp(1.0, 100.0) as u32;
        let (width, height) = (share(width, self.window.width()), share(height, self.window.height()));
        let result = {
            let mut settings = self.shared.settings.borrow_mut();
            if (settings.peek_width, settings.peek_height) == (width, height) {
                return;
            }
            settings.peek_width = width;
            settings.peek_height = height;
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
    }

    /// Saves what Escape does in a peek or a preview, for those opened from
    /// now on.
    pub fn set_peek_escape(&self, escape: PeekEscape) {
        let result = {
            let mut settings = self.shared.settings.borrow_mut();
            if settings.peek_escape == escape {
                return;
            }
            settings.peek_escape = escape;
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
    }

    /// Runs the other hosts' commands again, after a profile's list of
    /// them or a workspace's settings changed which machines show, and
    /// shows them.
    pub fn sync_hosts(&self) {
        self.shared.sync_hosts();
        for app in self.shared.windows() {
            app.update_meters();
        }
    }

    /// Says along the top when insulrd isn't reachable, can't read its
    /// configuration, or doesn't match this app, with a button that starts
    /// or restarts insulrd when that puts it right.
    fn show_banner(&self) {
        let unreachable = self.shared.unreachable.borrow().clone();
        let start = unreachable.is_some() && !self.shared.unread_config.get();
        let why = match unreachable {
            Some(why) => Some((why, true)),
            None => self.shared.unmatched(),
        };
        if let Some((why, button)) = &why {
            self.banner.set_title(why);
            let label = if start { pgettext("an action", "Start") } else { pgettext("an action", "Restart") };
            self.banner.set_button_label(button.then_some(label.as_str()));
        }
        self.banner.set_revealed(why.is_some());
    }

    pub fn toast(&self, message: &str) {
        self.toasts.add_toast(message_toast(message));
    }

    /// About Insulr, with what a bug report needs under Troubleshooting.
    fn show_about(&self) {
        const REPO: &str = "https://github.com/insulr/insulr";
        let about = adw::AboutDialog::builder()
            .application_name("Insulr")
            .application_icon("dev.insulr.Insulr")
            .version(env!("CARGO_PKG_VERSION"))
            .comments(gettext("Terminals, browsers, and apps, side by side"))
            .developer_name("ScriptSmith")
            .website(REPO)
            .issue_url(format!("{REPO}/issues"))
            .license_type(gtk::License::Custom)
            .license(gettext("Insulr is available under the MIT license or the Apache License 2.0, as you choose."))
            .debug_info(crate::debug_info::text(&crate::debug_info::gather(&self.profile_id())))
            .build();
        // The title is libadwaita's own, and so is its translation.
        asking::titled(&about, Said { shown: about.title().into(), english: "About".into() });
        about.add_link(&gettext("Documentation"), &format!("{REPO}/tree/main/docs"));
        let notices = crate::notices::markup(REPO);
        about.add_legal_section(&gettext("Third-party software"), None, gtk::License::Custom, Some(&notices));
        about.present(Some(&self.window_in_use()));
    }

    /// Copies what a bug report needs, as `insulr debug info` prints it.
    fn copy_debug_info(&self) {
        let text = crate::debug_info::text(&crate::debug_info::gather(&self.profile_id()));
        self.window.clipboard().set_text(&text);
        let toast = adw::Toast::builder().title(gettext("Copied the debug info, for a bug report")).timeout(3).build();
        self.toasts.add_toast(toast);
    }

    /// Copies what `--pane` takes to name `leaf`: the id of the terminal it
    /// shows, which stays its own when Insulr opens again, or else its
    /// number.
    fn copy_reference(&self, leaf: &gtk::Widget) {
        let (reference, title) = match crate::events::terminal_of(leaf) {
            Some(id) => (id.clone(), gettext!("Copied terminal ID {id}", id)),
            None => {
                let Some(number) = panes::id(leaf) else { return };
                (number.to_string(), gettext!("Copied pane number {number}", number))
            }
        };
        leaf.clipboard().set_text(&reference);
        let toast = crate::dialogs::plain_toast(&title).timeout(3).build();
        self.toasts.add_toast(toast);
    }

    /// Copies what the last command at the prompt of the terminal `leaf`
    /// shows printed, after its command line with `with_line`, as insulrd
    /// followed them by the shell's marks. False when `leaf` shows no
    /// terminal insulrd keeps.
    fn copy_last_command(self: &Rc<Self>, leaf: &gtk::Widget, with_line: bool) -> bool {
        let Some(id) = crate::events::terminal_of(leaf) else { return false };
        let (this, leaf) = (self.clone(), leaf.downgrade());
        glib::spawn_future_local(async move {
            let read = Request::Read { id, history: 0, last_command: true, after: None, wait_ms: 0, colored: false };
            let (text, line) = match daemon::call(read).await {
                Ok(insulr_core::api::Reply::Screen { text, command, .. }) => (text, command),
                // Translators: {reply} is what insulrd said, in English.
                Ok(reply) => return this.toast(&gettext!("insulrd answered {reply}", reply = format!("{reply:?}"))),
                Err(e) => return this.toast(&e),
            };
            let Some(leaf) = leaf.upgrade() else { return };
            let copied = match with_line {
                true => insulr_core::terminals::with_command_line(line.as_deref(), &text),
                false => text,
            };
            let named = line.as_deref().filter(|line| !line.is_empty()).map(|line| {
                let shown: String = line.chars().take(32).collect();
                let more = if shown.len() < line.len() { "…" } else { "" };
                i18n::quoted(&format!("{shown}{more}"))
            });
            let title = match (named, copied.is_empty(), with_line) {
                (_, true, _) => {
                    gettext("Nothing to copy: the shell hasn't marked a command's output, as shell integration does")
                }
                // Translators: {command} is a command line in quotes.
                (Some(command), false, true) => gettext!("Copied {command} and what it printed", command),
                (Some(command), false, false) => gettext!("Copied what {command} printed", command),
                (None, false, _) => gettext("Copied what the last command printed"),
            };
            if !copied.is_empty() {
                leaf.clipboard().set_text(&copied);
            }
            this.toasts.add_toast(crate::dialogs::plain_toast(&title).timeout(3).build());
        });
        true
    }

    /// Fire-and-forget daemon request; errors become toasts.
    pub fn request(self: &Rc<Self>, request: Request) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            if let Err(e) = daemon::call(request).await {
                this.toast(&e);
            }
        });
    }

    /// Shows workspace `name`, just asked for, once insulrd says it's
    /// there, which it may have said already.
    pub fn select_when_created(self: &Rc<Self>, name: String) {
        if self.status.borrow().workspaces.iter().any(|w| w.name == name) {
            self.select(&name);
        } else {
            *self.pending_select.borrow_mut() = Some(name);
        }
    }

    /// The profile shown.
    pub fn profile_id(&self) -> String {
        self.profile.borrow().clone()
    }

    /// The profile `id`, its settings loaded the first time.
    pub fn profile(&self, id: &str) -> Rc<Profile> {
        self.shared.profile(id)
    }

    pub fn current_profile(&self) -> Rc<Profile> {
        self.profile(&self.profile_id())
    }

    /// Shows profile `id`: its Host view and workspaces, in its style.
    /// `view` is one of its views to show, else the one it showed last.
    pub fn set_profile(self: &Rc<Self>, id: &str, view: Option<&str>) {
        crate::events::look_soon();
        let old = self.profile.replace(id.to_string());
        let other = old != id;
        if !other && view.is_none() {
            // Picked again from the menu, whose radio item needs its state back.
            self.profile_action.set_state(&id.to_variant());
            return;
        }
        if other {
            self.profile_transition.begin(transition::Kind::Fade);
            if let Some(current) = self.current.borrow().clone() {
                self.last_view.borrow_mut().insert(old.clone(), current);
            }
            {
                let mut seen = self.profile_seen.borrow_mut();
                // The profile shown since the window opened was never
                // switched to.
                seen.entry(old).or_insert_with(switcher::now);
                seen.insert(id.to_string(), switcher::now());
            }
            self.restyle();
            let theme = self.current_profile().settings.borrow().theme;
            self.show_theme(theme);
            self.show_profile_layout();
            // Its other hosts, before the next reading would show them.
            self.update_meters();
            let result = {
                let mut settings = self.shared.settings.borrow_mut();
                settings.profile = id.to_string();
                settings.save()
            };
            if let Err(e) = result {
                self.toast(&e);
            }
        }
        self.profile_action.set_state(&id.to_variant());
        self.update_profile_menu();
        // The queue the header counts is the profile's.
        crate::queue::changed();
        // Its own pane types are in them.
        self.fill_menus();
        self.sync_sidebar();
        // Its rows' figures, from the last reading, not the last profile's.
        let read = self.shared.usage_read.borrow().clone();
        self.show_inline_usage(read.as_deref());
        let view = view
            .map(String::from)
            .or_else(|| self.last_view.borrow().get(id).cloned())
            .filter(|v| self.view_profile(v).as_deref() == Some(id))
            .unwrap_or_else(|| host_key(id));
        self.switching_profile.set(other);
        self.select(&view);
        self.switching_profile.set(false);
    }

    /// Puts the profile's pane types, as Preferences changed them, in every
    /// window's menus.
    pub fn pane_types_changed(&self) {
        for app in self.shared.windows() {
            app.fill_menus();
        }
    }

    /// Shows the profile once insulrd reports it.
    pub fn show_profile_when_created(self: &Rc<Self>, id: String) {
        if self.status.borrow().profile(&id).is_some() {
            self.set_profile(&id, None);
        } else {
            *self.pending_profile.borrow_mut() = Some(id);
        }
    }

    /// Ctrl+Alt+Shift+PgUp/PgDn: through the profiles, in the menu's order.
    fn cycle_profile(self: &Rc<Self>, delta: i32) -> bool {
        let ids: Vec<String> = self.status.borrow().profiles.iter().map(|p| p.id.clone()).collect();
        if ids.len() < 2 {
            return false;
        }
        let at = ids.iter().position(|id| *id == self.profile_id()).unwrap_or(0);
        let next = (at as i32 + delta).rem_euclid(ids.len() as i32) as usize;
        self.set_profile(&ids[next], None);
        true
    }

    /// The profile a view belongs to, when it's known.
    pub fn view_profile(&self, view: &str) -> Option<String> {
        profile_in(&self.status.borrow(), view)
    }

    /// Follows profiles coming, going and being renamed.
    fn sync_profiles(self: &Rc<Self>) {
        let ids = profile_ids(&self.status.borrow());
        let pending = self.pending_profile.borrow().clone();
        if let Some(id) = pending.filter(|id| ids.contains(id)) {
            *self.pending_profile.borrow_mut() = None;
            self.set_profile(&id, None);
        } else if !ids.contains(&self.profile_id()) {
            self.set_profile(DEFAULT_PROFILE, None);
        }
        let gone: Vec<String> = self
            .views
            .borrow()
            .keys()
            .filter(|view| is_host(view) && self.view_profile(view).is_some_and(|id| !ids.contains(&id)))
            .cloned()
            .collect();
        for view in gone {
            self.close_view(&view);
        }
        self.last_view.borrow_mut().retain(|id, _| ids.contains(id));
        self.update_profile_menu();
    }

    /// The profiles insulrd has, by id and name, or this window's alone
    /// before it has said.
    fn profile_names(&self) -> Vec<(String, String)> {
        let current = self.profile_id();
        let status = self.status.borrow();
        match status.profiles.as_slice() {
            [] if current == DEFAULT_PROFILE => vec![(current.clone(), pgettext("a profile", "Default"))],
            [] => vec![(current.clone(), current.clone())],
            profiles => profiles.iter().map(|p| (p.id.clone(), p.name.clone())).collect(),
        }
    }

    /// Profile `id`'s name, or its id when it has none.
    fn profile_name(&self, id: &str) -> String {
        self.profile_names().into_iter().find(|(of, _)| of == id).map_or_else(|| id.to_string(), |(_, name)| name)
    }

    /// The header's profile menu, and the button showing which is shown: by
    /// its icon, and its name too once there are several.
    pub fn update_profile_menu(&self) {
        let current = self.profile_id();
        let profiles = self.profile_names();
        // Each with how many of its panes are in its queue.
        let listed: Vec<(&String, String)> = profiles
            .iter()
            .map(|(id, name)| match self.shared.queue_count(id) {
                0 => (id, name.clone()),
                // Translators: How many panes of a profile wait for someone.
                n => (id, i18n::facts(&[name, &ngettext!("{n} waiting", "{n} waiting", n)])),
            })
            .collect();
        // Rebuilt only when it changes, so an open menu stays put.
        let key: String = listed.iter().map(|(id, name)| format!("{id}={name}\n")).collect();
        if *self.profile_list_key.borrow() != key {
            self.profile_list.remove_all();
            for (id, name) in &listed {
                // Menus take an underscore as a mnemonic.
                let item = gio::MenuItem::new(Some(&name.replace('_', "__")), None);
                item.set_action_and_target_value(Some("win.profile"), Some(&id.to_variant()));
                self.profile_list.append_item(&item);
            }
            *self.profile_list_key.borrow_mut() = key;
        }
        let name = profiles.iter().find(|(id, _)| *id == current).map_or(current.clone(), |(_, name)| name.clone());
        let named = profiles.len() > 1;
        let shown = (named, self.current_profile().icon());
        if *self.profile_shown.borrow() != shown {
            let icon = crate::profiles::icon(&shown.1)
                .unwrap_or_else(|| gio::ThemedIcon::new(crate::profiles::DEFAULT_ICON).upcast());
            self.profile_icon.set_from_gicon(&icon);
            self.profile_name.set_visible(named);
            *self.profile_shown.borrow_mut() = shown;
        }
        let usage = self.profile_usage.borrow().clone();
        self.profile_name.set_label(&name);
        self.profile_usage_label.set_label(usage.as_deref().unwrap_or_default());
        self.profile_usage_button.set_visible(usage.is_some());
        self.profile_usage_button.set_tooltip_text(Some(&gettext!("Usage of the “{name}” profile", name)));
        let mut tip = match named {
            true => gettext!("Profile: {name}.", name),
            // Translators: A workplace is a job or an employer.
            false => gettext("Profiles: workspaces and preferences kept apart, such as one set for each workplace"),
        };
        if named
            && let Some((previous, next)) = shortcuts::label("previous-profile").zip(shortcuts::label("next-profile"))
        {
            // Translators: {previous} and {next} are keys.
            tip = i18n::sentences(&[tip, gettext!("{previous} and {next} switch profiles.", previous, next)]);
        }
        if let Some(usage) = usage {
            tip.push('\n');
            // Translators: {usage} is figures, such as "1.2 GiB · 3%".
            tip.push_str(&gettext!("Its panes use {usage}.", usage));
        }
        self.profile_button.set_tooltip_text(Some(&tip));
        self.delete_profile_action.set_enabled(current != DEFAULT_PROFILE);
    }

    /// After a profile's color or icon changed, in every window showing it.
    pub fn restyle_profile(&self, id: &str) {
        for app in self.shared.windows().iter().filter(|app| app.profile_id() == id) {
            app.restyle();
            app.update_profile_menu();
        }
    }

    /// Shows profile `id` with `look`, a color and an accent, in its
    /// windows and terminals while the profile dialog picks them, or with
    /// `None` in its own again.
    pub fn preview_profile_look(&self, id: &str, look: Option<(String, String)>) {
        let profile = self.profile(id);
        profile.settings.borrow_mut().previewing = look;
        self.restyle_profile(id);
        profile.terminals.apply_all();
    }

    /// Moves workspace `name` (its key) to `profile`, which gives it the
    /// key it has there, as renaming does; so, as renaming, only while it
    /// has no panes open.
    pub fn move_workspace(self: &Rc<Self>, name: &str, profile: &str) {
        let (this, name, profile) = (self.clone(), name.to_string(), profile.to_string());
        glib::spawn_future_local(async move {
            if let Err(e) = this.workspace_to_profile(&name, &profile).await {
                this.toast(&e);
            }
        });
    }

    /// `move_workspace`, once it's done: the key it has there, or what to
    /// say of why it stays.
    pub async fn workspace_to_profile(self: &Rc<Self>, name: &str, profile: &str) -> Result<String, String> {
        // Just renamed, it can have a name that isn't in the status yet.
        let (from, short) = Workspace::parse_key(name);
        if self.workspace_in_use(name) {
            return Err(gettext!("Close {name}'s panes to move it to another profile", name = short));
        }
        let to = Workspace::key(profile, short);
        if self.status.borrow().workspaces.iter().any(|w| w.name == to) {
            let there = self.status.borrow().profile_name(profile).to_string();
            return Err(gettext!("{profile} already has a workspace called {name}", profile = there, name = short));
        }
        let request = Request::SetWorkspaceProfile { name: name.into(), profile: profile.into(), close: false };
        daemon::call(request).await.map_err(|e| i18n::labeled(short, &e))?;
        // Its color, icon and the rest go with it; its browser profile there
        // may be one the new profile doesn't have.
        self.workspace_moved(name, &to, from, profile);
        let there = self.status.borrow().profile_name(profile).to_string();
        self.toast(&gettext!("Moved {name} to {profile}", name = short, profile = there));
        Ok(to)
    }

    /// Shows the profile's Host in each window that shows workspace `name`,
    /// and gives those windows.
    pub fn leave_workspace(&self, name: &str) -> Vec<Rc<App>> {
        let left: Vec<Rc<App>> =
            self.shared.windows().into_iter().filter(|app| app.current.borrow().as_deref() == Some(name)).collect();
        for app in &left {
            app.select(HOST);
        }
        left
    }

    /// Shows workspace `name` again, which kept its name, in the windows
    /// that `leave_workspace` gave and that show their Host still.
    pub fn back_to_workspace(name: &str, left: &[Rc<App>]) {
        for app in left {
            if app.current_view().is_some_and(|view| is_host(&view)) {
                app.select(name);
            }
        }
    }

    /// Whether a window has panes open in workspace `name`, whose shells
    /// and programs run under its name.
    pub fn workspace_in_use(&self, name: &str) -> bool {
        let has_tabs = |app: &App| app.views.borrow().get(name).is_some_and(|v| v.tabs.n_pages() > 0);
        self.shared.windows().iter().any(|app| has_tabs(app) || app.has_peek_in(name))
    }

    /// Once workspace `from` of `profile` has been renamed `to`: how its
    /// rows look, its place among them, its browser profile and what it
    /// used lately follow it, and each window showing it shows it again by
    /// its new name.
    pub fn workspace_renamed(self: &Rc<Self>, from: &str, to: &str, profile: &str) {
        self.workspace_moved(from, to, profile, profile);
    }

    /// Once workspace `from` of profile `was` is `to` of `profile`, renamed
    /// or moved: what the app keeps for it goes with it, and each window
    /// showing it shows it again by its new key. A browser profile and what
    /// it used lately only go with it within its profile.
    fn workspace_moved(self: &Rc<Self>, from: &str, to: &str, was: &str, profile: &str) {
        let (old, new) = (self.profile(was), self.profile(profile));
        let (look, browser, place, shown, saved) = {
            let mut settings = old.settings.borrow_mut();
            let look = settings.workspace_looks.remove(from);
            let browser = settings.workspace_browser_profiles.remove(from);
            let place = settings.workspace_order.iter().position(|n| n == from);
            settings.workspace_order.retain(|n| n != from);
            let shown = settings.workspace_hosts.iter().any(|n| n == from);
            settings.workspace_hosts.retain(|n| n != from);
            let archived = settings.archived_workspaces.iter().any(|n| n == from);
            settings.archived_workspaces.retain(|n| n != from);
            (look, browser, place, (shown, archived), settings.save())
        };
        let (shown, archived) = shown;
        let saved = saved.and({
            let mut settings = new.settings.borrow_mut();
            if let Some(look) = look {
                settings.workspace_looks.insert(to.to_string(), look);
            }
            if let Some(browser) = browser.filter(|_| was == profile) {
                settings.workspace_browser_profiles.insert(to.to_string(), browser);
            }
            if let Some(at) = place.filter(|_| was == profile) {
                let at = at.min(settings.workspace_order.len());
                settings.workspace_order.insert(at, to.to_string());
            }
            if shown {
                settings.workspace_hosts.push(to.to_string());
            }
            if archived {
                settings.archived_workspaces.push(to.to_string());
            }
            settings.save()
        });
        let kept = if was == profile {
            let mut recents = insulr_core::connections::Recents::load(profile);
            recents.rename_workspace(from, to);
            let mut programs = programs::Recents::load(profile);
            programs.rename_workspace(from, to);
            saved.and(recents.save(profile).map_err(|e| format!("{e:#}"))).and(programs.save(profile))
        } else {
            saved
        };
        if let Err(e) = kept {
            self.toast(&i18n::labeled(to, &e));
        }
        for app in self.shared.windows() {
            let shown = app.current.borrow().as_deref() == Some(from);
            app.close_view(from);
            if shown {
                // Renamed, it shows by its new name; moved away, the profile's
                // Host shows instead.
                if was == profile {
                    app.select_when_created(to.to_string());
                } else {
                    app.select(HOST);
                }
            }
        }
    }

    fn close_view(self: &Rc<Self>, key: &str) {
        self.end_peeks_of(key);
        // Not borrowed while it goes: its tabs' signals look at the views.
        let view = self.views.borrow_mut().remove(key);
        if let Some(view) = view {
            self.content.remove(&view.stack);
            for page in (0..view.tabs.n_pages()).map(|i| view.tabs.nth_page(i)) {
                self.mixed.remove(&page);
            }
            if let Some(list) = view.in_sidebar.parent().and_downcast::<gtk::ListBox>() {
                self.syncing.set(true);
                list.remove(&view.in_sidebar);
                self.syncing.set(false);
            }
            self.show_folds();
        }
    }

    /// Sets a profile's style, applying it when the app has that profile's
    /// style, and showing it in each window's menu that shows the profile.
    pub fn set_theme(&self, profile: &Profile, theme: Theme) {
        let saved = {
            let mut settings = profile.settings.borrow_mut();
            let changed = settings.theme != theme;
            settings.theme = theme;
            if changed { settings.save() } else { Ok(()) }
        };
        if let Err(e) = saved {
            self.toast(&e);
        }
        if *self.shared.styled.borrow() == profile.id {
            theme.apply();
        }
        for app in self.shared.windows().iter().filter(|app| app.profile_id() == profile.id) {
            app.show_theme(theme);
        }
    }

    /// The menu's switch shows the style of the profile shown.
    fn show_theme(&self, theme: Theme) {
        if self.theme.active_name().as_deref() != Some(theme.name()) {
            self.theme.set_active_name(Some(theme.name()));
        }
    }

    /// F9 and the header's sidebar button: full, compact, hidden, full,
    /// without compact while the sidebar lists tabs.
    fn cycle_sidebar(&self) -> bool {
        self.set_sidebar(|l| l.sidebar = l.sidebar_shown().next(l.tabs_in_sidebar != SidebarTabs::Apart));
        true
    }

    /// Changes the window's layout, and saves it as its profile's, which
    /// the profile's windows then open with. Its other windows keep theirs
    /// until they switch to it again.
    fn set_layout(&self, f: impl FnOnce(&mut Layout)) {
        let layout = {
            let mut layout = self.window_layout.borrow_mut();
            f(&mut layout);
            layout.clone()
        };
        let profile = self.current_profile();
        if profile.settings.borrow().layout == layout {
            return;
        }
        let result = {
            let mut settings = profile.settings.borrow_mut();
            settings.layout = layout;
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
    }

    /// The layout a new window on profile `profile` opened from this one
    /// takes: this one's, while it shows that profile too.
    fn layout_for(&self, profile: &str) -> Option<Layout> {
        (self.profile_id() == profile).then(|| self.window_layout.borrow().clone())
    }

    /// Shows profile `id`'s layout, just changed in Preferences, in each
    /// window showing it, and its terminals' opacity and dimming.
    pub fn profile_layout_changed(&self, id: &str) {
        for app in self.shared.windows().iter().filter(|app| app.profile_id() == id) {
            app.show_profile_layout();
        }
        self.profile(id).terminals.apply_all();
    }

    /// Lays the window out as the profile shown has it.
    fn show_profile_layout(&self) {
        let layout = self.current_profile().settings.borrow().layout.clone();
        let old = self.window_layout.replace(layout.clone());
        if old == layout {
            return;
        }
        if !old.same_sidebars(&layout) {
            self.paned.set_position(self.sidebar_width());
            self.apply_sidebar();
            let width = self.tab_sidebar_width();
            for view in self.views.borrow().values() {
                view.split.set_position(width);
            }
            self.show_tab_sidebar();
        }
        self.show_top_bars();
        self.show_layout_switches();
        self.apply_panes_layout();
        if !old.same_look(&layout) {
            self.shared.apply_look();
        }
        self.shared.refresh_usage();
    }

    /// The window's switches for its layout, as it is now.
    fn show_layout_switches(&self) {
        let mut layout = self.window_layout.borrow().clone();
        for (name, on) in STRIP_SWITCHES.iter().chain(&USAGE_IN).chain(&USAGE_FIGURES).chain(&PANE_SWITCHES) {
            if let Some(action) = self.actions.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                action.set_state(&(*on(&mut layout)).to_variant());
            }
        }
    }

    /// Changes how the window's sidebar is.
    fn set_sidebar(&self, f: impl FnOnce(&mut Layout)) {
        self.set_layout(f);
        self.apply_sidebar();
    }

    fn apply_sidebar(&self) {
        let focused = self.focus_in_sidebar();
        let (mode, right, meter, listed, brand) = {
            let layout = self.window_layout.borrow();
            let l = &layout;
            (l.sidebar_shown(), l.sidebar_right(), l.sidebar_meter, l.sidebar_queue, l.sidebar_brand)
        };
        for header in [&self.sidebar_header, &self.compact.header] {
            if let Some(title) = header.title_widget() {
                title.set_visible(brand);
            }
        }
        self.peek.hold(&self.sidebar, &self.paned, mode == Sidebar::Hidden, self.sidebar_width());
        self.end_peek(SidebarOf::Workspaces);
        self.sidebar.set_visible(mode != Sidebar::Compact);
        self.compact.view.set_visible(mode == Sidebar::Compact);
        // On the right, the sidebar and its compact form come after the
        // panes, keeping their width (see tablist::set_side), and draw their
        // edge on their left.
        self.layout.set_direction(if right { gtk::TextDirection::Rtl } else { gtk::TextDirection::Ltr });
        tablist::set_side(&self.paned, right);
        for pane in [&self.sidebar, &self.compact.view] {
            if right {
                pane.add_css_class("end");
            } else {
                pane.remove_css_class("end");
            }
        }
        self.peek.set_right(right);
        // Window buttons belong to the headers at the window's edges: on the
        // sidebar's side the full sidebar's, and the panes' on the other.
        // The compact sidebar is too narrow for them, so the panes' header
        // has them then.
        let edges = |header: &adw::HeaderBar, near: bool, far: bool| {
            header.set_show_start_title_buttons(if right { far } else { near });
            header.set_show_end_title_buttons(if right { near } else { far });
        };
        edges(&self.sidebar_header, mode == Sidebar::Full, false);
        edges(&self.compact.header, false, false);
        edges(&self.header, mode != Sidebar::Full, true);
        self.sidebar_right_action.set_state(&right.to_variant());
        self.show_meters();
        self.sidebar_meter_action.set_state(&meter.to_variant());
        self.sidebar_queue_action.set_state(&listed.to_variant());
        self.show_sidebar_queue();
        let tip = match mode {
            Sidebar::Full if self.tabs_in_sidebar() => gettext("Hide the sidebar"),
            Sidebar::Full => gettext("Make the sidebar compact"),
            Sidebar::Compact => gettext("Hide the sidebar"),
            Sidebar::Hidden => gettext("Show the sidebar"),
        };
        self.sidebar_button.set_tooltip_text(Some(&shortcuts::hinted(tip, "sidebar")));
        // Listed under their workspaces only while the full sidebar shows.
        self.show_tab_sidebar();
        self.leave_hidden(focused);
    }

    /// The full sidebar's width, as last dragged.
    fn sidebar_width(&self) -> i32 {
        let width = self.window_layout.borrow().sidebar_width;
        if width > 0 { width } else { SIDEBAR_WIDTH }
    }

    /// The tab sidebar's width, as last dragged.
    fn tab_sidebar_width(&self) -> i32 {
        let width = self.window_layout.borrow().tab_sidebar_width;
        if width > 0 { width } else { TAB_SIDEBAR_WIDTH }
    }

    /// The sidebars' buttons go at the ends of the header, each on its
    /// sidebar's side, the sidebar's outside the tab sidebar's as the
    /// sidebars themselves are. The tab sidebar's shows while there is one.
    fn place_sidebar_buttons(&self) {
        let under = self.tabs_in_sidebar();
        let (right, tabs, tabs_hidden, tabs_right) = {
            let layout = self.window_layout.borrow();
            let tabs = layout.tab_sidebar() && !under;
            (layout.sidebar_right(), tabs, layout.tab_sidebar_hidden, layout.tab_sidebar_right())
        };
        let put = |button: &gtk::Button, end: &gtk::Box, outside: bool| {
            if button.parent().as_ref() == Some(end.upcast_ref()) {
                return;
            }
            if let Some(parent) = button.parent().and_downcast::<gtk::Box>() {
                parent.remove(button);
            }
            // Each end runs left to right.
            if outside == (end == &self.header_start) {
                end.prepend(button);
            } else {
                end.append(button);
            }
        };
        put(&self.sidebar_button, if right { &self.header_end } else { &self.header_start }, true);
        put(&self.tab_button, if tabs_right { &self.header_end } else { &self.header_start }, false);
        self.tab_button.set_visible(tabs);
        // Hidden while empty, so they don't add to the spacing.
        for end in [&self.header_start, &self.header_end] {
            end.set_visible(std::iter::successors(end.first_child(), |c| c.next_sibling()).any(|c| c.get_visible()));
        }
        let side_icon = |right: bool| if right { "sidebar-show-right-symbolic" } else { "sidebar-show-symbolic" };
        self.sidebar_button.set_icon_name(side_icon(right));
        // Beside the sidebar's button, a list, so they differ.
        self.tab_button.set_icon_name(if tabs_right == right { "view-list-symbolic" } else { side_icon(tabs_right) });
        let tip = if tabs_hidden { gettext("Show the tab sidebar") } else { gettext("Hide the tab sidebar") };
        self.tab_button.set_tooltip_text(Some(&shortcuts::hinted(tip, HIDE_TAB_SIDEBAR)));
    }

    /// Lays `peek` over `overlay` along the side its sidebar is on, as wide
    /// as that sidebar. It goes a moment after the pointer has left it and
    /// its button, and the focus has left it; Escape hides it now, back in
    /// the panes.
    fn connect_peek(self: &Rc<Self>, of: SidebarOf, overlay: &gtk::Overlay, peek: &Peek) {
        let weak = Rc::downgrade(self);
        let revealer = peek.revealer.downgrade();
        overlay.connect_get_child_position(move |overlay, child| {
            let (this, revealer) = (weak.upgrade()?, revealer.upgrade()?);
            if child != revealer.upcast_ref::<gtk::Widget>() {
                return None;
            }
            let (width, right) = {
                let layout = this.window_layout.borrow();
                match of {
                    SidebarOf::Workspaces => (this.sidebar_width(), layout.sidebar_right()),
                    SidebarOf::Tabs => (this.tab_sidebar_width(), layout.tab_sidebar_right()),
                }
            };
            let (min_width, ..) = child.measure(gtk::Orientation::Horizontal, -1);
            let width = width.max(min_width);
            let (min_height, ..) = child.measure(gtk::Orientation::Vertical, width);
            let x = if right { overlay.width() - width } else { 0 };
            Some(gdk::Rectangle::new(x, 0, width, overlay.height().max(min_height)))
        });
        let weak = Rc::downgrade(self);
        let gone = move || {
            if let Some(this) = weak.upgrade() {
                this.peek_soon(of, false);
            }
        };
        let left = gone.clone();
        peek.hover.connect_leave(move |_| left());
        peek.focus.connect_leave(move |_| gone());
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key != gdk::Key::Escape {
                    return glib::Propagation::Proceed;
                }
                this.end_peek(of);
                if let Some(leaf) = this.tab_leaf() {
                    panes::focus(&leaf);
                }
                glib::Propagation::Stop
            }
        ));
        peek.revealer.add_controller(keys);
    }

    /// While a sidebar is hidden, resting the pointer on its button shows
    /// it over the panes, at its usual width, and it stays while the
    /// pointer is on it or the button, or while it has the keyboard focus.
    fn connect_peek_button(self: &Rc<Self>, of: SidebarOf) {
        let hover = match of {
            SidebarOf::Workspaces => &self.button_hover,
            SidebarOf::Tabs => &self.tab_button_hover,
        };
        let weak = Rc::downgrade(self);
        hover.connect_enter(move |_, _, _| {
            if let Some(this) = weak.upgrade() {
                this.peek_soon(of, true);
            }
        });
        let weak = Rc::downgrade(self);
        hover.connect_leave(move |_| {
            if let Some(this) = weak.upgrade() {
                this.peek_soon(of, false);
            }
        });
    }

    /// Runs `f` after `after`, unless something else is waited for in
    /// `slot` first.
    fn wait(
        self: &Rc<Self>,
        slot: fn(&App) -> &RefCell<Option<glib::SourceId>>,
        after: std::time::Duration,
        f: impl FnOnce(&Rc<App>) + 'static,
    ) {
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(after, move || {
            if let Some(this) = weak.upgrade() {
                slot(&this).borrow_mut().take();
                f(&this);
            }
        });
        if let Some(old) = slot(self).replace(Some(id)) {
            old.remove();
        }
    }

    /// The sidebar's peek, while the sidebar is hidden.
    fn peek_of(&self, of: SidebarOf) -> Option<Peek> {
        let layout = self.window_layout.borrow();
        match of {
            SidebarOf::Workspaces => (layout.sidebar_shown() == Sidebar::Hidden).then(|| self.peek.clone()),
            SidebarOf::Tabs => {
                let view = self.current_view().filter(|_| layout.tab_sidebar() && layout.tab_sidebar_hidden)?;
                self.views.borrow().get(&view).map(|v| v.peek.clone())
            }
        }
    }

    /// Shows the hidden sidebar a moment from now, or hides it once unused.
    fn peek_soon(self: &Rc<Self>, of: SidebarOf, show: bool) {
        if show {
            // At once, and no longer going away.
            if let Some(waiting) = (of.wait_slot())(self.as_ref()).borrow_mut().take() {
                waiting.remove();
            }
            if let Some(peek) = self.peek_of(of) {
                peek.show();
            }
        } else {
            self.wait(of.wait_slot(), PEEK_LINGER, move |a| {
                let button = match of {
                    SidebarOf::Workspaces => &a.button_hover,
                    SidebarOf::Tabs => &a.tab_button_hover,
                };
                if let Some(peek) = a.peek_of(of) {
                    peek.hide_unused(button);
                }
            });
        }
    }

    /// Hides it now, and for the tab sidebar, each view's.
    fn end_peek(&self, of: SidebarOf) {
        if let Some(id) = of.wait_slot()(self).take() {
            id.remove();
        }
        match of {
            SidebarOf::Workspaces => self.peek.end(),
            SidebarOf::Tabs => {
                for view in self.views.borrow().values() {
                    view.peek.end();
                }
            }
        }
    }

    /// When the header bar shows.
    pub fn set_header(&self, header: HeaderBar) {
        self.set_layout(|l| l.header_bar = header);
        self.show_top_bars();
    }

    /// Shows the workspaces in every window's sidebar as their profiles'
    /// settings order and color them now.
    pub fn show_workspaces(&self) {
        self.shared.show_workspaces();
    }

    /// Where a stack of panes starts with its tabs. The stacks there are
    /// keep theirs where their own buttons put them.
    pub fn set_stack_tabs(&self, tabs: StackTabs) {
        self.set_layout(|l| l.stack_tabs = tabs);
        self.apply_panes_layout();
    }

    /// How wide stacks list their tabs down a side.
    fn set_stack_tabs_width(&self, width: i32) {
        self.set_layout(|l| l.stack_tabs_width = width);
        self.apply_panes_layout();
    }

    /// Has the window's panes, those in its tabs' own windows too, show
    /// their headers and tabs, and follow the pointer, and its tabs that
    /// scroll sideways mark their edges and size their columns, as its
    /// layout says.
    fn apply_panes_layout(&self) {
        let layout = self.window_layout.borrow().clone();
        let headers = panes::Headers::of(&layout);
        let popouts = self.popouts.borrow().iter().filter_map(|p| p.window.upgrade()).collect::<Vec<_>>();
        for window in std::iter::once(self.window.clone().upcast::<gtk::Window>()).chain(popouts) {
            panes::set_headers(&window, headers.clone());
            panes::set_focus_follows_mouse(&window, layout.focus_follows_mouse);
            panes::set_even_panes(&window, layout.even_panes);
            strip::set_marks(&window, layout.edge_marks);
            strip::set_wheel_by_column(&window, layout.wheel_by_column);
            strip::set_sideways(&window, layout.sideways_scroll);
            strip::set_widths(&window, layout.scroll_columns, &layout.column_widths);
            panes::set_arrange_defaults(&window, layout.main_side, layout.main_share, layout.grid_columns);
        }
        self.apply_motion();
    }

    /// Gives the window's panes, and those in its tabs' own windows, the
    /// gaps between columns, the border, glow and animations its layout
    /// has, in its profile's accent color.
    fn apply_motion(&self) {
        let layout = self.window_layout.borrow().clone();
        let accent = profiles::accent_of(&self.current_profile().settings.borrow());
        let look = look::Look::of(&layout, accent);
        let popouts = self.popouts.borrow().iter().filter_map(|p| p.window.upgrade()).collect::<Vec<_>>();
        for window in std::iter::once(self.window.clone().upcast::<gtk::Window>()).chain(popouts) {
            strip::set_gap(&window, layout.gaps.min(look::MAX_GAPS));
            look::set(&window, look.clone());
            glide::redraw(&window);
        }
        self.show_frost();
    }

    /// Blurs the window, or a tab's own, behind a dialog over it, but
    /// Preferences, which changes how it looks, and the panes behind the
    /// expo, while its layout says.
    fn show_frost(&self) {
        let on = self.window_layout.borrow().blur_dialogs;
        let dialog = self.window.visible_dialog().filter(|d| !d.has_css_class(dialogs::PREFERENCES));
        self.profile_transition.frost(on && dialog.is_some());
        for popout in self.popouts.borrow().iter() {
            if let (Some(window), Some(behind)) = (popout.window.upgrade(), popout.behind.upgrade()) {
                behind.frost(on && dialog_over(&window).is_some());
            }
        }
        self.workspace_transition.frost(on && self.expo.widget().reveals_child());
    }

    /// Which side of the window the sidebar is on.
    pub fn set_sidebar_side(&self, side: Side) {
        self.set_sidebar(|l| l.sidebar_side = side);
    }

    /// Where the workspaces' tabs are listed.
    pub fn set_workspace_tabs(&self, tabs: TabPlacement) {
        self.set_tab_sidebar(|l| l.workspace_tabs = tabs);
    }

    /// Whether the top bars are hidden over the panes: while the window
    /// runs without its header bar, and in fullscreen unless they're kept
    /// there.
    fn top_bars_over(&self) -> bool {
        let layout = self.window_layout.borrow();
        !layout.has_header_bar() || (self.window.is_fullscreen() && !layout.fullscreen_header())
    }

    /// The full and compact sidebars' and the panes', whose top bars line
    /// up and show and hide together.
    fn top_bar_views(&self) -> [&adw::ToolbarView; 3] {
        [&self.sidebar, &self.compact.view, &self.content_view]
    }

    /// Lays the top bars over the panes, hidden, or puts them back above.
    /// Over the panes they need a background of their own.
    fn show_top_bars(&self) {
        self.header_bar_action.set_state(&self.window_layout.borrow().has_header_bar().to_variant());
        self.fullscreen_header_action.set_state(&self.window_layout.borrow().fullscreen_header().to_variant());
        // Without the header bar it shows at the top edge in fullscreen
        // too, whatever this says.
        self.fullscreen_header_action.set_enabled(self.window_layout.borrow().has_header_bar());
        self.stop_bars_wait();
        let over = self.top_bars_over();
        for view in self.top_bar_views() {
            view.set_extend_content_to_top_edge(over);
            view.set_top_bar_style(if over { adw::ToolbarStyle::Raised } else { adw::ToolbarStyle::Flat });
            view.set_reveal_top_bars(!over);
        }
    }

    /// While the top bars are hidden over the panes, the pointer at the
    /// window's top edge shows them a moment later, and so does one that
    /// leaves over it, as the window may not end at the screen's edge. They
    /// go a moment after it has left them, once their menus have closed.
    /// Moving them aside instead would resize every pane.
    fn connect_top_bars(self: &Rc<Self>) {
        // Ahead of the panes, which may keep the motion to themselves.
        let motion = gtk::EventControllerMotion::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let follow = |app: &std::rc::Weak<App>, motion: &gtk::EventControllerMotion, x, y| {
            let Some(this) = app.upgrade() else { return };
            // A popover's motion comes here too, wherever it is.
            let within = motion.current_event().and_then(|e| e.surface()) == this.window.surface();
            if within && this.top_bars_over() {
                this.top_bars_follow(x, y, panes::button_held(motion.current_event_state()));
            }
        };
        let weak = Rc::downgrade(self);
        motion.connect_enter(move |motion, x, y| follow(&weak, motion, x, y));
        let weak = Rc::downgrade(self);
        motion.connect_motion(move |motion, x, y| follow(&weak, motion, x, y));
        let weak = Rc::downgrade(self);
        motion.connect_leave(move |_| {
            if let Some(this) = weak.upgrade().filter(|this| this.top_bars_over()) {
                this.top_bars_left();
            }
        });
        self.window.add_controller(motion);
    }

    /// Shows or hides the top bars for the pointer at `x` and `y`, `held`
    /// while one of its buttons is, as when selecting text.
    fn top_bars_follow(self: &Rc<Self>, x: f64, y: f64, held: bool) {
        self.bars_pointer.set(if held { None } else { Some(Moved::to(x, y, self.bars_pointer.get())) });
        if self.content_view.reveals_top_bars() {
            if y <= f64::from(self.content_view.top_bar_height()) + BARS_LEEWAY {
                self.stop_bars_wait();
            } else if self.bars_wait.borrow().is_none() || self.bars_passed.get() {
                self.hide_top_bars_after(BARS_LINGER);
            }
            return;
        }
        let edge = if self.window.is_fullscreen() { TOP_EDGE_FULLSCREEN } else { TOP_EDGE };
        // Behind a dialog they'd be of no use.
        if held || y > edge || self.window.visible_dialog().is_some() {
            self.stop_bars_wait();
        } else if self.bars_wait.borrow().is_none() {
            self.wait(|a| &a.bars_wait, PEEK_DELAY, |a| a.reveal_top_bars(true));
        }
    }

    /// Shows or hides the top bars once the pointer has left the window.
    /// Past its top edge, they show for as long as it takes to come back to
    /// them.
    fn top_bars_left(self: &Rc<Self>) {
        let over_top =
            self.bars_pointer.take().is_some_and(|last| last.leaves_over_top(f64::from(self.window.width())));
        match (self.content_view.reveals_top_bars(), over_top) {
            (true, true) => self.hide_top_bars_after(BARS_REACH),
            (true, false) if self.bars_wait.borrow().is_none() => self.hide_top_bars_after(BARS_LINGER),
            (true, false) => {}
            (false, true) if self.window.visible_dialog().is_none() => {
                self.wait(
                    |a| &a.bars_wait,
                    PEEK_DELAY,
                    |a| {
                        // Not when it went to a popover or another window
                        // of Insulr's.
                        if !pointer_on_a_surface(&a.window) {
                            a.reveal_top_bars(true);
                            a.hide_top_bars_after(BARS_REACH);
                        }
                    },
                );
            }
            (false, _) => self.stop_bars_wait(),
        }
    }

    fn stop_bars_wait(&self) {
        if let Some(id) = self.bars_wait.take() {
            id.remove();
        }
    }

    fn hide_top_bars_after(self: &Rc<Self>, after: std::time::Duration) {
        self.bars_passed.set(after == BARS_REACH);
        self.wait(|a| &a.bars_wait, after, |a| a.hide_top_bars_unused());
    }

    fn reveal_top_bars(&self, on: bool) {
        if self.top_bars_over() {
            for view in self.top_bar_views() {
                view.set_reveal_top_bars(on);
            }
        }
    }

    /// Hides them unless one of their menus is open.
    fn hide_top_bars_unused(&self) {
        let headers = [&self.sidebar_header, &self.compact.header, &self.header];
        if !headers.iter().any(|h| popover_open(h.upcast_ref())) {
            self.reveal_top_bars(false);
        }
    }

    fn start_daemon(&self) {
        if let Err(e) = daemon::start() {
            self.toast(&gettext!("Couldn't start insulrd: {error}", error = e));
        }
    }

    /// Restarts insulrd, which reads its configuration files again: the
    /// service, as `insulr daemon restart` does, its terminals running on;
    /// else, once the person agrees, the sidecar this app started, whose
    /// terminals end with it.
    pub fn restart_daemon(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        if insulr_core::units::service().is_some() {
            glib::spawn_future_local(async move {
                let ran = gio::spawn_blocking(|| {
                    std::process::Command::new(terminal::insulr_path())
                        .args(["daemon", "restart"])
                        .stdin(std::process::Stdio::null())
                        .output()
                })
                .await;
                let Some(this) = weak.upgrade() else { return };
                match ran {
                    Ok(Ok(out)) if out.status.success() => {
                        this.toast(&gettext("insulrd restarted, and its terminals kept running"))
                    }
                    Ok(Ok(out)) => {
                        let said = String::from_utf8_lossy(&out.stderr);
                        let said = said.trim().trim_start_matches("insulr: ");
                        this.toast(&gettext!("Couldn't restart insulrd: {error}", error = said));
                    }
                    Ok(Err(e)) => this.toast(&gettext!("Couldn't restart insulrd: {error}", error = e)),
                    Err(_) => {}
                }
            });
            return;
        }
        if !daemon::is_sidecar() {
            self.toast(&gettext(
                "insulrd runs without its service here, and this Insulr didn't start it, so it can't restart it. It \
                 exits once Insulr has closed and its terminals have ended",
            ));
            return;
        }
        let restart = move || {
            let weak = weak.clone();
            glib::spawn_future_local(async move {
                let restarted = daemon::restart_sidecar().await;
                if let (Some(this), Err(e)) = (weak.upgrade(), restarted) {
                    this.toast(&gettext!("Couldn't restart insulrd: {error}", error = e));
                }
            });
        };
        crate::picker::confirm(
            &self.window_in_use(),
            said!("Restart insulrd?"),
            said!("insulrd runs without its service here, so restarting it ends every terminal it keeps running."),
            pgettext_noop("an action", "Restart").said(),
            restart,
        );
    }

    /// Follows insulrd's status, which `Shared` has just taken.
    fn on_status(self: &Rc<Self>) {
        self.show_banner();
        // drop views of deleted workspaces, which those this build can't
        // read aren't
        let names: Vec<String> = {
            let status = self.status.borrow();
            status.workspaces.iter().map(|p| p.name.clone()).chain(status.unreadable.iter().cloned()).collect()
        };
        self.activity.borrow_mut().retain(|v| is_host(v) || names.contains(v));
        let gone: Vec<String> =
            self.views.borrow().keys().filter(|k| !is_host(k) && !names.contains(k)).cloned().collect();
        for name in gone {
            self.close_view(&name);
            if self.current.borrow().as_deref() == Some(name.as_str()) {
                *self.current.borrow_mut() = None;
                self.select(HOST);
            }
        }
        self.sync_profiles();
        // A workspace shown here that moved to another profile: back to
        // this profile's Host view.
        let moved = self.current_vm().is_some_and(|name| self.view_profile(&name) != Some(self.profile_id()));
        if moved {
            self.select(HOST);
        }

        self.sync_sidebar();
        self.update_header();
        self.update_meters();

        let pending = self.pending_select.borrow().clone();
        if let Some(name) = pending.filter(|n| names.contains(n)) {
            *self.pending_select.borrow_mut() = None;
            self.select(&name);
        }
    }

    /// Rows are rebuilt only when workspaces come or go, so a row's menu
    /// stays open while its figures update.
    fn sync_sidebar(self: &Rc<Self>) {
        let status = self.status.borrow().clone();
        let profile = self.profile_id();
        let shown: Vec<&WorkspaceStatus> = self
            .sidebar_workspaces(&profile)
            .iter()
            .filter_map(|name| status.workspaces.iter().find(|p| &p.name == name))
            .collect();
        let same =
            self.workspace_rows.borrow().iter().map(|r| r.name.as_str()).eq(shown.iter().map(|p| p.name.as_str()));
        if !same {
            // A row taken out with the keyboard focus (its menu just closed)
            // leaves GTK to give the focus, and with it the selection, to
            // another row, which would open that workspace.
            let focus = gtk::prelude::GtkWindowExt::focus(&self.window);
            let lists = [&self.workspaces, &self.compact.workspaces];
            let focused = focus.is_some_and(|f| lists.iter().any(|list| f.is_ancestor(*list)));
            if focused {
                gtk::prelude::GtkWindowExt::set_focus(&self.window, gtk::Widget::NONE);
            }
            self.syncing.set(true);
            for list in [&self.workspaces, &self.compact.workspaces] {
                while let Some(row) = list.row_at_index(0) {
                    list.remove(&row);
                }
            }
            self.unused.put_back(&self.workspaces);
            self.syncing.set(false);
            let rows: Vec<WorkspaceRow> = shown.iter().map(|p| self.workspace_row(p)).collect();
            for row in &rows {
                self.workspaces.append(&row.row);
                self.compact.workspaces.append(&row.compact);
            }
            *self.workspace_rows.borrow_mut() = rows;
            self.mixed.refilter();
            if let Some(leaf) = self.tab_leaf().filter(|_| focused) {
                panes::focus(&leaf);
            }
        }
        for row in self.workspace_rows.borrow().iter() {
            let Some(p) = status.workspaces.iter().find(|p| p.name == row.name) else { continue };
            let detail = p.directory.as_ref().map(|s| s.display().to_string()).unwrap_or_default();
            let look = self.profile(&profile).settings.borrow().workspace_looks.get(&row.name).cloned();
            Self::show_look(row, &look.unwrap_or_default());
            row.detail.set_label(&panes::tilde(&detail));
            row.detail.set_visible(!detail.is_empty());
        }
        let archived = self.archived_workspaces(&profile).len();
        // Translators: How many workspaces are archived.
        self.archived_label.set_label(&ngettext!("{n} archived", "{n} archived", archived));
        self.archived_button.set_visible(archived > 0);
        self.compact.archived.set_visible(archived > 0);
        let said = ngettext!(
            "{n} archived workspace: open it to put it back",
            "{n} archived workspaces: open one to put it back",
            archived,
        );
        self.compact.archived.set_tooltip_text(Some(&said));
        self.sync_selection();
        self.show_activity();
        for row in self.workspace_rows.borrow().iter() {
            let name = row.name.clone();
            self.mark_workspace(&name);
        }
        if !same {
            self.list_unused(true);
        }
        self.place_tab_lists();
        // Their colors and icons, as the workspaces' rows have them.
        self.mixed.refresh();
        // Workspaces came, went or moved to another profile.
        crate::queue::changed();
    }

    /// Whether the sidebar lists the views' tabs, in place of the tab bar
    /// or the tab sidebar.
    fn tabs_in_sidebar(&self) -> bool {
        self.window_layout.borrow().tabs_in_sidebar != SidebarTabs::Apart
    }

    /// Whether it lists each view's tabs under its row.
    fn grouped_tabs(&self) -> bool {
        self.window_layout.borrow().tabs_in_sidebar == SidebarTabs::Grouped
    }

    /// Whether it lists them all in one tree, mixed.
    fn mixed_tabs(&self) -> bool {
        self.window_layout.borrow().tabs_in_sidebar == SidebarTabs::Mixed
    }

    /// Lists each view's tabs under its row in the sidebar while they go
    /// there, else back in the view's own tab sidebar. Rows already where
    /// they go stay, so a tab's open menu does.
    fn place_tab_lists(&self) {
        let under = self.grouped_tabs();
        // The rows tab lists go under, by view, and the lists they're in.
        let host = host_key(&self.profile_id());
        let rows: Vec<(String, gtk::ListBoxRow, gtk::ListBox)> =
            std::iter::once((host, self.host_row.clone(), self.nav.clone()))
                .chain(
                    self.workspace_rows
                        .borrow()
                        .iter()
                        .map(|r| (r.name.clone(), r.row.clone(), self.workspaces.clone())),
                )
                .collect();
        // Not borrowed while rows move: the lists' selection handlers look
        // at the views, held back by `syncing` meanwhile.
        let views: Vec<(String, gtk::ListBoxRow, Rc<TabList>)> =
            self.views.borrow().iter().map(|(name, v)| (name.clone(), v.in_sidebar.clone(), v.tree.clone())).collect();
        self.syncing.set(true);
        for (name, row, tree) in views {
            let Some(holder) = row.child().and_downcast::<gtk::Box>() else { continue };
            let list = tree.list.upcast_ref::<gtk::Widget>();
            let after = rows.iter().find(|(n, ..)| *n == name).filter(|_| under);
            let Some((_, after, sidebar)) = after else {
                if let Some(old) = row.parent().and_downcast::<gtk::ListBox>() {
                    old.remove(&row);
                }
                if list.parent().as_ref() == Some(holder.upcast_ref()) {
                    holder.remove(list);
                    tree.view.set_child(Some(list));
                }
                continue;
            };
            if list.parent().as_ref() != Some(holder.upcast_ref()) {
                // Out of the scrolled window's viewport, and that viewport
                // out of the scrolled window.
                if let Some(viewport) = list.parent().and_downcast::<gtk::Viewport>() {
                    viewport.set_child(gtk::Widget::NONE);
                }
                tree.view.set_child(gtk::Widget::NONE);
                holder.append(list);
            }
            let at = after.index() + 1;
            let placed = row.parent().as_ref() == Some(sidebar.upcast_ref()) && row.index() == at;
            if !placed {
                if let Some(old) = row.parent().and_downcast::<gtk::ListBox>() {
                    old.remove(&row);
                }
                sidebar.insert(&row, after.index() + 1);
            }
        }
        self.syncing.set(false);
        self.show_folds();
    }

    /// Shows the tabs listed under each row of the sidebar, unless they're
    /// folded away, and the buttons that fold them, over the icons of the
    /// rows with tabs under them while the pointer is on the row. The
    /// workspaces unused fold too (see `unused`).
    fn show_folds(&self) {
        self.list_unused(false);
        let under = self.grouped_tabs();
        self.workspaces_heading.set_visible(!under);
        let host = host_key(&self.profile_id());
        let views = self.views.borrow();
        let rows = self.workspace_rows.borrow();
        let folds =
            std::iter::once((host.as_str(), &self.host_fold)).chain(rows.iter().map(|r| (r.name.as_str(), &r.fold)));
        for (name, fold) in folds {
            let view = views.get(name).filter(|v| v.tabs.n_pages() > 0);
            let foldable = under && view.is_some();
            fold.set_visible(foldable);
            if let Some(face) = fold.parent() {
                match foldable {
                    true => face.add_css_class("foldable"),
                    false => face.remove_css_class("foldable"),
                }
            }
            let folded = view.is_some_and(|v| v.folded.get());
            fold.set_icon_name(if folded { "pan-end-symbolic" } else { "pan-down-symbolic" });
            fold.set_tooltip_text(Some(&if folded {
                // Translators: Its is the workspace's, in the list.
                gettext("Show its tabs")
            } else {
                // Translators: Its is the workspace's, in the list.
                gettext("Fold its tabs away")
            }));
        }
        // One that has just got a tab, still among the unused while the
        // pointer is busy, shows it as it leaves them.
        for (name, view) in views.iter() {
            view.in_sidebar.set_visible(!view.folded.get() && view.tabs.n_pages() > 0 && !self.listed_unused(name));
        }
    }

    /// Folds away the tabs listed under view `name`'s row in the sidebar,
    /// or shows them again.
    fn toggle_fold(&self, name: &str) {
        if let Some(view) = self.views.borrow().get(name) {
            view.folded.set(!view.folded.get());
        }
        self.show_folds();
    }

    /// A terminal in `view` showed something, or the program in an
    /// application pane asks for attention. Out of sight, it's marked in
    /// its tab, its workspace's sidebar row, and itself once shown. One
    /// whose agent says what it's doing is marked with that instead.
    fn on_output(&self, view: &str, leaf: &gtk::Widget) {
        let grace = self.view_profile_of(view).settings.borrow().grace();
        if panes::in_sight(leaf) || panes::just_hidden(leaf, grace) || crate::agents::shown_of(leaf).is_some() {
            return;
        }
        self.mark_activity(view);
        if panes::mark_unseen(leaf)
            && let Some((tabs, page)) = panes::root_of(leaf).and_then(|root| page_of_root(&root))
            && tabs.selected_page().as_ref() != Some(&page)
        {
            page.set_needs_attention(true);
        }
    }

    /// Whether `on_output` for the pane `leaf` in `view`, out of sight,
    /// would change nothing: its agent's state marks it, or it's marked
    /// already, as its workspace's row is.
    fn is_marked(&self, view: &str, leaf: &gtk::Widget) -> bool {
        let row = self.current.borrow().as_deref() == Some(view) || self.activity.borrow().contains(view);
        row && panes::is_unseen(leaf) || crate::agents::shown_of(leaf).is_some()
    }

    /// Marks a view whose terminals showed something while it was out of
    /// sight.
    fn mark_activity(&self, view: &str) {
        let shown = self.current.borrow().as_deref() == Some(view);
        if !shown && !self.activity.borrow().contains(view) {
            self.activity.borrow_mut().insert(view.to_string());
            self.show_activity();
        }
    }

    /// Marks the sidebars' rows of views with output not seen yet, as a
    /// tab with some is marked.
    fn show_activity(&self) {
        let names: Vec<String> = self.workspace_rows.borrow().iter().map(|row| row.name.clone()).collect();
        for name in names.iter().chain([&host_key(&self.profile_id())]) {
            self.mark_workspace(name);
        }
    }

    /// The names of profile `profile`'s workspaces, in the sidebar's order.
    fn workspace_order(&self, profile: &str) -> Vec<String> {
        let status = self.status.borrow();
        let names = status.workspaces.iter().filter(|p| p.profile == profile).map(|p| p.name.as_str());
        self.profile(profile).settings.borrow().in_workspace_order(names).into_iter().map(String::from).collect()
    }

    /// Those the sidebar lists: all but the archived, which its numbers and
    /// stepping through the workspaces leave out too. It may have those
    /// unused after the others (see `numbered_workspaces`).
    fn sidebar_workspaces(&self, profile: &str) -> Vec<String> {
        let archived = self.profile(profile).settings.borrow().archived_workspaces.clone();
        self.workspace_order(profile).into_iter().filter(|name| !archived.contains(name)).collect()
    }

    /// Profile `profile`'s archived workspaces, the last archived last.
    pub fn archived_workspaces(&self, profile: &str) -> Vec<String> {
        let status = self.status.borrow();
        let archived = self.profile(profile).settings.borrow().archived_workspaces.clone();
        archived.into_iter().filter(|name| status.workspaces.iter().any(|p| p.name == *name)).collect()
    }

    fn is_archived(&self, view: &str) -> bool {
        let Some(profile) = self.view_profile(view).filter(|_| !is_host(view)) else { return false };
        self.profile(&profile).settings.borrow().archived_workspaces.iter().any(|name| name == view)
    }

    /// Archives workspace `name`, or puts it back: out of the sidebar, its
    /// numbering and the steps through the workspaces, in every window,
    /// until it's opened again. Its terminals keep running, and Go To, the
    /// palette and the queue still find it. A window showing it shows its
    /// profile's Host instead.
    pub fn set_archived(self: &Rc<Self>, name: &str, archived: bool) -> Result<(), Said> {
        let profile = self
            .view_profile(name)
            .filter(|_| !is_host(name))
            // Translators: Comes after a colon, in lower case if your language
            // has it so there.
            .ok_or_else(|| said!("there's no workspace called {name}", name))?;
        {
            let settings = self.profile(&profile).settings.clone();
            let mut settings = settings.borrow_mut();
            if settings.archived_workspaces.iter().any(|n| n == name) == archived {
                return Ok(());
            }
            settings.archived_workspaces.retain(|n| n != name);
            if archived {
                settings.archived_workspaces.push(name.to_string());
            }
            settings.try_save()?;
        }
        for app in self.shared.windows() {
            if archived && app.current.borrow().as_deref() == Some(name) {
                app.select(&host_key(&profile));
            }
            app.sync_sidebar();
        }
        Ok(())
    }

    /// Archives workspace `name`, saying so with a way to undo it.
    fn archive(self: &Rc<Self>, name: &str) {
        if let Err(e) = self.set_archived(name, true) {
            self.toast(&e.shown());
            return;
        }
        // Translators: {name} is a workspace.
        let toast = crate::dialogs::plain_toast(&gettext!("Archived {name}", name = Workspace::short(name)))
            .button_label(pgettext("an action", "Undo"))
            .timeout(5)
            .build();
        let (app, name) = (Rc::downgrade(self), name.to_string());
        toast.connect_button_clicked(move |_| {
            if let Some(app) = app.upgrade() {
                app.select(&name);
            }
        });
        self.toasts.add_toast(toast);
    }

    /// Lists the profile's archived workspaces, the last archived first:
    /// picking one opens it, which puts it back in the sidebar.
    fn open_archived(self: &Rc<Self>) {
        let archived = self.archived_workspaces(&self.profile_id());
        if archived.is_empty() {
            self.toast(&gettext("No workspace is archived"));
            return;
        }
        let items = archived
            .into_iter()
            .rev()
            .map(|name| {
                let view = name.clone();
                palette::Item {
                    shortcut: None,
                    title: Workspace::short(&name).to_string(),
                    group: String::new(),
                    keys: None,
                    run: Box::new(move |app| app.select(&view)),
                    preview: None,
                    pane: None,
                }
            })
            .collect();
        palette::open(self, said!("Archived Workspaces"), &gettext("Open one to put it back in the sidebar"), items);
    }

    fn workspace_row(self: &Rc<Self>, p: &WorkspaceStatus) -> WorkspaceRow {
        let row = new_workspace_row(&p.name);
        let workspace = p.name.clone();
        row.menu.set_create_popup_func(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |button| button.set_menu_model(Some(&this.row_menu(&workspace)))
        ));
        let folding = p.name.clone();
        row.fold.connect_clicked(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.toggle_fold(&folding)
        ));
        for list_row in [&row.row, &row.compact] {
            self.add_row_menu(list_row, &p.name);
            self.startup_on_double_click(list_row, &p.name);
            self.reorderable(list_row, &p.name);
            self.hover_view(list_row, &p.name);
        }
        row
    }

    /// Has hovering over `row`, view `view`'s row in a sidebar, show what
    /// `view_tooltip` says of it.
    fn hover_view(self: &Rc<Self>, row: &gtk::ListBoxRow, view: &str) {
        let (weak, view) = (Rc::downgrade(self), view.to_string());
        hover::rich(row, move || {
            let this = weak.upgrade()?;
            let view = if view == HOST { host_key(&this.profile_id()) } else { view.clone() };
            this.view_tooltip(&view)
        });
    }

    /// Shows `row`'s workspace with the color and icon `look` gives it.
    fn show_look(row: &WorkspaceRow, look: &WorkspaceLook) {
        let chosen = crate::profiles::icon(&look.icon);
        let icon =
            chosen.clone().unwrap_or_else(|| gio::ThemedIcon::new(crate::profiles::DEFAULT_WORKSPACE_ICON).upcast());
        row.icon.set_from_gicon(&icon);
        row.compact_icon.set_from_gicon(&icon);
        row.compact_icon.set_visible(chosen.is_some());
        row.initials.set_visible(chosen.is_none());
        let class = color_class(&look.color);
        for part in [row.icon.upcast_ref::<gtk::Widget>(), row.compact_icon.upcast_ref(), row.initials.upcast_ref()] {
            for old in part.css_classes().iter().filter(|c| c.starts_with(COLOR_CLASS)) {
                part.remove_css_class(old);
            }
            if let Some(class) = &class {
                part.add_css_class(class);
            }
        }
    }

    /// Lets the workspace `name`'s sidebar row `row` be dragged above or
    /// below another's, and take another dragged there.
    fn reorderable(self: &Rc<Self>, row: &gtk::ListBoxRow, name: &str) {
        let weak = Rc::downgrade(self);
        // Once the drop is done with the row, which the sidebar makes again.
        let (listed, here) = (weak.clone(), name.to_string());
        let takes = move |dragged: &str| listed.upgrade().is_some_and(|this| this.listed_together(dragged, &here));
        reorderable_row(row, "workspaces", name, takes, move |dragged, here, after| {
            if let Some(this) = weak.upgrade() {
                this.reorder_workspace(dragged, here, after);
            }
        });
    }

    /// Puts workspace `name` before workspace `target` in the sidebar, or
    /// with `after`, after it, in every window.
    fn reorder_workspace(&self, name: &str, target: &str, after: bool) {
        let profile = self.profile_id();
        let mut order = self.workspace_order(&profile);
        let Some(from) = order.iter().position(|n| n == name) else { return };
        order.remove(from);
        let Some(to) = order.iter().position(|n| n == target) else { return };
        order.insert(if after { to + 1 } else { to }, name.to_string());
        let result = {
            let settings = self.profile(&profile).settings.clone();
            let mut settings = settings.borrow_mut();
            settings.workspace_order = order;
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
        self.shared.show_workspaces();
    }

    /// Puts profile `id` before profile `target`, or with `after`, after
    /// it, wherever profiles are listed.
    pub fn reorder_profile(&self, id: &str, target: &str, after: bool) {
        let mut order: Vec<String> = self.status.borrow().profiles.iter().map(|p| p.id.clone()).collect();
        let Some(from) = order.iter().position(|p| p == id) else { return };
        order.remove(from);
        let Some(to) = order.iter().position(|p| p == target) else { return };
        order.insert(if after { to + 1 } else { to }, id.to_string());
        let result = {
            let mut settings = self.shared.settings.borrow_mut();
            settings.profile_order = order;
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
        self.shared.reorder_profiles();
    }

    /// Calls `listener` with each status insulrd sends, and as the
    /// profiles' order changes, until it returns false.
    pub fn follow_status(&self, listener: impl Fn(&Status) -> bool + 'static) {
        self.shared.listeners.borrow_mut().push(Box::new(listener));
    }

    /// The row menu on right-click, and the Menu key.
    fn add_row_menu(self: &Rc<Self>, row: &gtk::ListBoxRow, workspace: &str) {
        let popover = gtk::PopoverMenu::from_model(None::<&gio::MenuModel>);
        popover.set_parent(row);
        popover.set_has_arrow(false);
        row.connect_destroy(glib::clone!(
            #[weak]
            popover,
            move |_| popover.unparent()
        ));
        let workspace = workspace.to_string();
        leaving::menu_on(
            row,
            glib::clone!(
                #[weak(rename_to = this)]
                self,
                #[weak]
                popover,
                #[upgrade_or]
                false,
                move |x, y| {
                    let menu = this.row_menu(&workspace);
                    // Host's, with nothing to offer.
                    let sections = (0..menu.n_items()).filter_map(|i| menu.item_link(i, "section"));
                    if sections.map(|section| section.n_items()).sum::<i32>() == 0 {
                        return false;
                    }
                    popover.set_menu_model(Some(&menu));
                    popover.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                    popover.popup();
                    true
                }
            ),
        );
    }

    /// The menu of workspace `name`'s sidebar row, or with `HOST`, Host's,
    /// which has only its startup layout's part.
    fn row_menu(&self, name: &str) -> gio::Menu {
        if name == HOST {
            let menu = gio::Menu::new();
            menu.append_section(None, &self.startup_menu(&self.view_key(HOST)));
            return menu;
        }
        let target = name.to_variant();
        let item = |label: &str, action: &str| {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some(action), Some(&target));
            item
        };
        let menu = gio::Menu::new();
        let top = gio::Menu::new();
        top.append_item(&item(&gettext("Settings…"), "win.settings-for"));
        let status = self.status.borrow();
        let own = status.workspaces.iter().find(|p| p.name == name).map(|p| p.profile.as_str());
        let others: Vec<_> = status.profiles.iter().filter(|p| Some(p.id.as_str()) != own).collect();
        if !others.is_empty() {
            let profiles = gio::Menu::new();
            for profile in others {
                let item = gio::MenuItem::new(Some(&profile.name.replace('_', "__")), None);
                let target = (name.to_string(), profile.id.clone()).to_variant();
                item.set_action_and_target_value(Some("win.move-to"), Some(&target));
                profiles.append_item(&item);
            }
            top.append_submenu(Some(&gettext("Move to Profile")), &profiles);
        }
        top.append_item(&item(&pgettext("an action", "Archive"), "win.archive-for"));
        menu.append_section(None, &top);
        menu.append_section(None, &self.startup_menu(name));
        let bottom = gio::Menu::new();
        bottom.append_item(&item(&gettext("Delete…"), "win.delete-for"));
        menu.append_section(None, &bottom);
        menu
    }

    /// A sidebar row menu's part for the startup layout of `view`, a
    /// workspace or Host: new tabs from it, its tabs here as it opens from
    /// now on, and taking it away.
    fn startup_menu(&self, view: &str) -> gio::Menu {
        let target = view.to_variant();
        let item = |label: &str, action: &str| {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(Some(action), Some(&target));
            item
        };
        let startup = gio::Menu::new();
        let has_one = layouts::startup_path(view).is_file();
        if has_one {
            startup.append_item(&item(&gettext("New Tab from Startup Layout"), "win.startup-layout-tab-for"));
        }
        if self.views.borrow().get(view).is_some_and(|shown| shown.tabs.n_pages() > 0) {
            startup.append_item(&item(&gettext("Save Tabs as Startup Layout"), "win.startup-layout-for"));
        }
        if has_one {
            startup.append_item(&item(&gettext("Remove Startup Layout"), "win.remove-startup-layout-for"));
        }
        startup
    }

    /// Selects the current view's row in both the full and the compact
    /// sidebar.
    fn sync_selection(&self) {
        self.syncing.set(true);
        let current = self.current.borrow().clone();
        // Not borrowed while they're selected: selecting runs the sidebars'
        // handlers, which `syncing` holds back.
        let workspace = self
            .workspace_rows
            .borrow()
            .iter()
            .find(|r| Some(&r.name) == current.as_ref())
            .map(|r| (r.row.clone(), r.compact.clone()));
        let sidebars = [
            (&self.nav, &self.host_row, &self.workspaces, workspace.as_ref().map(|(row, _)| row)),
            (
                &self.compact.nav,
                &self.compact.host_row,
                &self.compact.workspaces,
                workspace.as_ref().map(|(_, row)| row),
            ),
        ];
        // Of the tabs listed under their rows, those of the view shown are
        // marked as its tabs are.
        for (name, view) in self.views.borrow().iter() {
            if current.as_ref() == Some(name) {
                view.in_sidebar.add_css_class("shown");
            } else {
                view.in_sidebar.remove_css_class("shown");
            }
        }
        for (nav, host_row, workspaces, workspace_row) in sidebars {
            if current.as_deref().is_some_and(is_host) {
                workspaces.unselect_all();
                nav.select_row(Some(host_row));
            } else {
                nav.unselect_all();
                match workspace_row {
                    Some(row) => workspaces.select_row(Some(row)),
                    None => workspaces.unselect_all(),
                }
            }
        }
        self.syncing.set(false);
        self.mixed.sync_selection();
    }

    fn update_meters(&self) {
        let Some(host) = self.shared.host_usage.get() else { return };
        let here = hosts::Shown { name: crate::far::meter_name(), usage: Some(host), problem: None };
        self.host_meter.show(&here);
        self.compact.host_bars.show(&here);
        let profile = self.profile_id();
        let hidden = self.profile(&profile).settings.borrow().hidden_hosts.clone();
        let here_shown = !hidden.iter().any(|name| name == usage::THIS_COMPUTER);
        self.host_meter.root.set_visible(here_shown);
        self.compact.host_bars.root.set_visible(here_shown);
        let others: Vec<hosts::Shown> =
            self.shared.other_hosts(&profile).into_iter().filter(|h| !hidden.contains(&h.name)).collect();
        let names: Vec<&str> = others.iter().map(|h| h.name.as_str()).collect();
        let same = self.others_shown.borrow().iter().map(|(n, ..)| n.as_str()).eq(names.iter().copied());
        if !same {
            while let Some(child) = self.other_meters.first_child() {
                self.other_meters.remove(&child);
            }
            while let Some(child) = self.compact_others.first_child() {
                self.compact_others.remove(&child);
            }
            let shown: Vec<(String, HostMeter, CompactMeter)> = others
                .iter()
                .map(|h| {
                    let meter = HostMeter::new(&h.name, hides_meter(&self.shared, self.id, &h.name));
                    self.other_meters.append(&meter.root);
                    let bars = CompactMeter::new();
                    self.compact_others.append(&bars.root);
                    (h.name.clone(), meter, bars)
                })
                .collect();
            *self.others_shown.borrow_mut() = shown;
        }
        let mut tip: Vec<String> = here_shown.then(|| described(&here)).into_iter().collect();
        for ((_, meter, bars), other) in self.others_shown.borrow().iter().zip(&others) {
            meter.show(other);
            bars.show(other);
            tip.push(described(other));
        }
        tip.push(gettext("Opens the resource usage"));
        self.compact.meters.set_tooltip_text(Some(&tip.join("\n")));
        // The figures are drawn in its bars, and its own tooltip says what
        // it does.
        tip.pop();
        for button in [&self.meters, &self.compact.meters] {
            crate::a11y::name(button, &gettext("Resource usage"));
            crate::a11y::describe(button, &i18n::notes(&tip));
        }
        self.show_meters();
    }

    /// Shows the meters at the foot of the sidebar while they're wanted
    /// there and any machine's isn't hidden.
    fn show_meters(&self) {
        let profile = self.profile_id();
        let hidden = self.profile(&profile).settings.borrow().hidden_hosts.clone();
        let any = !hidden.iter().any(|name| name == usage::THIS_COMPUTER)
            || self.shared.other_hosts(&profile).iter().any(|h| !hidden.contains(&h.name));
        let shown = self.window_layout.borrow().sidebar_meter && any;
        self.meters.set_visible(shown);
        self.compact.meters.set_visible(shown);
    }

    /// Leaves host `name`, or this computer as `usage::THIS_COMPUTER`, out
    /// of the meters at the foot of the sidebar in the windows of this
    /// window's profile, or with `hidden` false, puts it back.
    fn hide_host(&self, name: &str, hidden: bool) {
        let profile = self.profile_id();
        let result = {
            let settings = self.profile(&profile).settings.clone();
            let mut settings = settings.borrow_mut();
            settings.hidden_hosts.retain(|n| n != name);
            if hidden {
                settings.hidden_hosts.push(name.to_string());
            }
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
        for app in self.shared.windows().iter().filter(|app| app.profile_id() == profile) {
            app.update_meters();
        }
    }

    fn update_header(&self) {
        if self.menus_offer_local.get() != self.offers_local() {
            self.fill_menus();
        }
        self.show_sync();
        let status = self.status.borrow();
        let current = self.current.borrow().clone();
        let workspace = current.as_ref().and_then(|c| status.workspaces.iter().find(|p| &p.name == c));
        for w in &self.tab_widgets {
            w.set_sensitive(current.is_some());
        }
        for a in &self.workspace_actions {
            a.set_enabled(workspace.is_some());
        }
        for a in &self.tab_actions {
            a.set_enabled(current.is_some());
        }
        // What lists of windows call it, such as a screen share's, with the
        // host it shows, if it shows one.
        let name = crate::far::app_name();
        // What an agent there that needs you said, as the preferences say.
        let marks::AgentInHeader { said, from, words } =
            current.as_deref().map(|view| self.agent_in_header(view)).unwrap_or_default();
        self.title.set_tooltip_text(from.as_deref());
        let title = match (self.shown_label(), words) {
            (Some(shown), Some(words)) => format!("{} - {name}", i18n::list(&[shown, words])),
            (Some(shown), None) => format!("{shown} - {name}"),
            (None, _) => name.clone(),
        };
        if self.window.title().as_deref() != Some(title.as_str()) {
            self.window.set_title(Some(&title));
        }
        let Some(p) = workspace else {
            // The sidebar names the Host view already, but not the machine
            // another Insulr shows, nor that only its terminals run there.
            let host = current.as_deref().is_some_and(is_host);
            let (title, subtitle) = match crate::far::shown() {
                Some(shown) if host => (shown.name.as_str(), crate::far::RUNS_HERE.get()),
                _ if host => ("", String::new()),
                _ => (name.as_str(), String::new()),
            };
            self.title.set_title(title);
            self.title.set_subtitle(&said.unwrap_or(subtitle));
            return;
        };
        // By its name, as the sidebar has it, not its key.
        self.title.set_title(Workspace::short(&p.name));
        let subtitle = p.directory.as_ref().map(|s| s.display().to_string()).unwrap_or_default();
        self.title.set_subtitle(&said.unwrap_or(subtitle));
    }

    /// Opens the expo on the workspaces open in this window, the one shown
    /// first, or closes it.
    fn toggle_expo(self: &Rc<Self>) -> bool {
        if self.expo.is_open() {
            self.expo.close();
            return true;
        }
        self.open_expo()
    }

    /// Shows the expo afresh, on the workspaces of the profile, or of every
    /// profile as `all_profiles` says, that are open in this window.
    fn open_expo(self: &Rc<Self>) -> bool {
        let current = self.current_view();
        let order = self.listed_views();
        let focused = self.active_leaf();
        let views = self.views.borrow();
        let names = current.iter().chain(order.iter().filter(|v| Some(*v) != current.as_ref()));
        let sections: Vec<expo::Section> = names
            .filter_map(|name| Some((name, views.get(name)?)))
            .filter(|(_, v)| v.tabs.n_pages() > 0)
            .map(|(name, v)| {
                let selected = v.tabs.selected_page();
                let tabs = (0..v.tabs.n_pages())
                    .map(|i| v.tabs.nth_page(i))
                    .map(|page| {
                        let root = page.child();
                        let tree = panes::pane_tree(&root);
                        let (w, h) = (tree.width(), tree.height());
                        let aspect = if w > 0 && h > 0 { h as f64 / w as f64 } else { 0.62 };
                        let order = panes::ordered(&root);
                        let panes = panes::places(&root)
                            .into_iter()
                            .map(|(leaf, place)| expo::Pane {
                                number: order.iter().position(|l| *l == leaf).map_or(0, |i| i + 1),
                                title: panes::title(&leaf).shown,
                                image: panes::image(&leaf),
                                focused: Some(&leaf) == focused.as_ref(),
                                behind: panes::stacked(&leaf)
                                    .into_iter()
                                    .filter(|pane| *pane != leaf)
                                    .map(|pane| (panes::title(&pane).shown, pane))
                                    .collect(),
                                leaf,
                                place,
                            })
                            .collect();
                        expo::Tab {
                            title: tabtitle::shown(&page),
                            selected: Some(&page) == selected.as_ref(),
                            aspect,
                            panes,
                        }
                    })
                    .collect();
                expo::Section { title: self.listed_view(name), tabs }
            })
            .collect();
        drop(views);
        // Made afresh while it's open, it may show nothing.
        if sections.is_empty() && !self.expo.is_open() {
            return false;
        }
        self.tour.happened("expo");
        let (weak, previewing) = (Rc::downgrade(self), Rc::downgrade(self));
        let picks = expo::Picks {
            go: Rc::new(move |leaf: &gtk::Widget| {
                if let Some(this) = weak.upgrade() {
                    this.show_pane(leaf);
                }
            }),
            preview: Rc::new(move |leaf: &gtk::Widget, after: AfterPreview| {
                if let Some(this) = previewing.upgrade() {
                    this.preview_pane(leaf, after);
                }
            }),
            look: self.current_profile().terminals.clone(),
            all_profiles: self.has_other_profiles().then(|| {
                let weak = Rc::downgrade(self);
                expo::AllProfiles {
                    on: self.shared.all_profiles.get(),
                    keys: shortcuts::label(ALL_PROFILES),
                    set: Rc::new(move |on| {
                        if let Some(this) = weak.upgrade() {
                            this.set_all_profiles(on);
                        }
                    }),
                }
            }),
        };
        self.expo.open(sections, picks);
        true
    }

    /// After the setup closes: the active pane takes the keys, and the tour
    /// starts, if it was asked for there, and otherwise it's put away, as it
    /// was passed over.
    pub fn setup_closed(self: &Rc<Self>, tour: bool) {
        // The first time, it opens with the window, before a pane has the
        // focus, and gives it back to the first row of the sidebar.
        if self.window.visible_dialog().is_none() {
            self.focus_pane(None);
        }
        if tour {
            return self.start_tour();
        }
        let result = {
            let mut settings = self.shared.settings.borrow_mut();
            (!settings.toured).then(|| {
                settings.toured = true;
                settings.save()
            })
        };
        if let Some(Err(e)) = result {
            self.toast(&e);
        }
    }

    /// Shows the tour from its first step. Once it's finished or put away,
    /// it doesn't start by itself again, and the visible tab's first
    /// terminal takes the keys.
    fn start_tour(self: &Rc<Self>) {
        let (shared, weak) = (self.shared.clone(), Rc::downgrade(self));
        self.tour.start(move || {
            let result = {
                let mut settings = shared.settings.borrow_mut();
                settings.toured = true;
                settings.save()
            };
            if let Err(e) = result {
                shared.toast(&e);
            }
            if let Some(this) = weak.upgrade() {
                this.focus_first_terminal();
            }
        });
    }

    /// Whether Escape, which `keys` on a window has, is for what overlays
    /// the main window's panes, the expo or the tour: it was pressed in the
    /// main window, not in a menu, which has a surface of its own, while no
    /// dialog is open there.
    fn window_takes_escape(&self, keys: &gtk::EventControllerKey) -> bool {
        let main = keys.widget().is_some_and(|widget| widget == *self.window.upcast_ref::<gtk::Widget>());
        let in_window = keys.current_event().and_then(|event| event.surface()) == self.window.surface();
        main && in_window && self.window.visible_dialog().is_none()
    }

    /// Focuses the visible tab's first terminal, in the order its panes are
    /// numbered, else its active pane.
    fn focus_first_terminal(&self) {
        let Some(root) = self.tab_root() else { return };
        let first =
            numbered(&root).into_iter().map(|(_, leaf)| leaf).find(|leaf| leaf.widget_name() == Kind::Terminal.name());
        if let Some(leaf) = first.or_else(|| self.active_leaf()) {
            panes::focus(&leaf);
        }
    }

    /// The widgets on screen that a step of the tour is about, by the name
    /// the tour gives them, for it to draw a ring round each. What's in a
    /// sidebar that's hidden gives the button that shows that sidebar.
    fn tour_marks(&self, name: &str) -> Vec<gtk::Widget> {
        let shown = |w: &gtk::Widget| w.is_mapped();
        // In the full sidebar or the compact one, whichever shows.
        let in_sidebar = |full: &gtk::Widget, compact: &gtk::Widget| {
            let found = [full, compact].into_iter().find(|w| shown(w)).cloned();
            vec![found.unwrap_or_else(|| self.sidebar_button.clone().upcast())]
        };
        // Not through the expo, which covers the panes.
        let active = || self.active_leaf().filter(|_| !self.expo.is_open());
        let in_header = |class: &str| active().and_then(|leaf| panes::header_mark(&leaf, class)).into_iter().collect();
        let marks: Vec<gtk::Widget> = match name {
            tour::HOST => in_sidebar(self.host_row.upcast_ref(), self.compact.host_row.upcast_ref()),
            tour::NEW_WORKSPACE => in_sidebar(self.add.upcast_ref(), self.compact.add.upcast_ref()),
            tour::USAGE => vec![self.meters.clone().upcast(), self.compact.meters.clone().upcast()],
            tour::PROFILE => vec![self.profile_button.clone().upcast()],
            tour::MENU => vec![self.menu_button.clone().upcast()],
            tour::QUEUE => vec![self.queue.button.clone().upcast()],
            tour::PANE => active().into_iter().collect(),
            tour::PANE_HEADER => in_header("pane-header"),
            tour::SPLIT => in_header("pane-split"),
            tour::PANE_NUMBERS => {
                let leaves = active().and_then(|leaf| panes::root_of(&leaf)).map(|root| panes::leaves(&root));
                leaves.unwrap_or_default().iter().filter_map(|leaf| panes::header_mark(leaf, "pane-number")).collect()
            }
            tour::TABS => {
                let views = self.views.borrow();
                let view = self.current.borrow().as_ref().and_then(|name| views.get(name));
                let tabs = view.map(|v| [v.sidebar.clone().upcast::<gtk::Widget>(), v.bar.clone().upcast()]);
                let found = tabs.into_iter().flatten().find(shown);
                vec![found.unwrap_or_else(|| self.tab_button.clone().upcast())]
            }
            _ => Vec::new(),
        };
        marks.into_iter().filter(shown).collect()
    }

    /// Whether the window shows what panes use anywhere.
    fn shows_usage(&self) -> bool {
        let mut layout = self.window_layout.borrow().clone();
        USAGE_IN.iter().any(|(_, on)| *on(&mut layout))
    }

    /// Whether the window shows the ports panes listen on, which only pane
    /// headers and tab rows do.
    fn shows_ports(&self) -> bool {
        let layout = self.window_layout.borrow();
        layout.usage_ports && (layout.usage_in_panes || layout.usage_in_tabs)
    }

    /// Every pane of the window, those behind others too, by its number,
    /// with the processes it started.
    fn pane_pids(&self) -> Vec<(u64, usage::Started)> {
        let views = self.views.borrow();
        let pages = views.values().flat_map(|v| (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i)));
        pages
            .flat_map(|page| panes::every(&page.child()))
            .filter_map(|leaf| Some((panes::id(&leaf)?, pane_processes(leaf))))
            .collect()
    }

    /// Adds what this window's panes use to `views` and `profiles`.
    fn add_up_usage(
        &self,
        figures: &HashMap<u64, usage::Figures>,
        views: &mut HashMap<String, (f64, u64)>,
        profiles: &mut HashMap<String, (f64, u64)>,
    ) {
        for (name, view) in self.views.borrow().iter() {
            let profile = self.view_profile(name).unwrap_or_else(|| self.profile_id());
            for page in (0..view.tabs.n_pages()).map(|i| view.tabs.nth_page(i)) {
                for leaf in panes::every(&page.child()) {
                    let Some(part) = panes::id(&leaf).and_then(|id| figures.get(&id)).map(|f| (f.cpu, f.mem)) else {
                        continue;
                    };
                    add(views.entry(name.clone()).or_default(), part);
                    add(profiles.entry(profile.clone()).or_default(), part);
                }
            }
        }
    }

    /// Shows what panes use where the window is set to: in each pane's
    /// header, each tab's row in the tab sidebar, each workspace's row and
    /// in the header bar. With `None`, or where it isn't set to, nothing.
    fn show_inline_usage(&self, figures: Option<&Usage>) {
        let layout = self.window_layout.borrow().clone();
        // Every pane shows its figures, zeros without processes of its own;
        // a view with no panes in any window shows none.
        let text = |on: bool, part: Option<(f64, u64)>| {
            figures.filter(|_| on).and(part).and_then(|(cpu, mem)| usage::short(cpu, mem, &layout))
        };
        for view in self.views.borrow().values() {
            view.tree.set_usage_below(layout.usage_tabs_below);
            self.mixed.set_usage_below(layout.usage_tabs_below);
            for page in (0..view.tabs.n_pages()).map(|i| view.tabs.nth_page(i)) {
                let mut tab = usage::Figures::default();
                let mut rows = Vec::new();
                // The panes of a stack have its number.
                let leaves = numbered(&page.child());
                // What a script inside its connection reports, in place of
                // the connection's own processes here.
                let parts: Vec<usage::Figures> = leaves
                    .iter()
                    .map(|(_, leaf)| match panes::reported(leaf) {
                        Some(reading) => usage::Figures::reported(&reading),
                        None => figures.and_then(|f| f.panes.get(&panes::id(leaf)?)).cloned().unwrap_or_default(),
                    })
                    .collect();
                for ((i, leaf), part) in leaves.iter().zip(&parts) {
                    tab.cpu += part.cpu;
                    tab.mem += part.mem;
                    tab.ports.extend(part.ports.iter().cloned());
                    let mut row = vec![
                        format!("{i}: {}", panes::title(leaf).shown),
                        usage::percent(part.cpu),
                        glib::format_size(part.mem).to_string(),
                        usage::processes(part.processes),
                    ];
                    if !part.ports.is_empty() {
                        row.push(usage::ports_label(&part.ports));
                    }
                    rows.push(row);
                    let badge = |part: &usage::Figures| {
                        (figures.is_some() && layout.usage_in_panes).then(|| usage::Badge::of_pane(part, &layout))
                    };
                    // An accordion's rows show what each of its panes uses,
                    // and the header the one shown; another stack's header
                    // shows what all its panes use.
                    panes::set_row_usage(leaf, badge(part), part);
                    let stacked = panes::stacked(leaf);
                    let part = match stacked.len() {
                        1 => part.clone(),
                        _ if panes::in_accordion(leaf) => part.clone(),
                        _ => usage::Figures::sum(
                            leaves.iter().zip(&parts).filter(|((_, l), _)| stacked.contains(l)).map(|(_, p)| p),
                        ),
                    };
                    panes::set_usage(leaf, badge(&part), Some(&part));
                }
                let shown = (figures.is_some() && layout.usage_in_tabs)
                    .then(|| usage::Badge::of_tab(&tab, leaves.len(), &layout));
                let heading = ngettext!(
                    "{n} pane, in the order they're numbered",
                    "{n} panes, in the order they're numbered",
                    leaves.len(),
                );
                let breakdown = usage::Breakdown { sections: vec![(heading, rows)], footer: None };
                self.mixed.set_usage(&page, shown.clone(), Some(breakdown.clone()));
                view.tree.set_usage(&page, shown, Some(breakdown));
            }
        }
        let of_view = |view: &str| figures.and_then(|f| f.views.get(view).copied());
        for row in self.workspace_rows.borrow().iter() {
            let shown = text(layout.usage_in_workspaces, of_view(&row.name));
            row.usage.set_label(shown.as_deref().unwrap_or_default());
            row.usage.set_visible(shown.is_some());
        }
        let host = text(layout.usage_in_workspaces, of_view(&host_key(&self.profile_id())));
        self.host_usage.set_label(host.as_deref().unwrap_or_default());
        self.host_usage.set_visible(host.is_some());
        let profile = figures.and_then(|f| f.profiles.get(&self.profile_id()).copied());
        let shown = text(layout.usage_in_profiles, profile);
        if *self.profile_usage.borrow() != shown {
            *self.profile_usage.borrow_mut() = shown;
            self.update_profile_menu();
        }
    }

    /// Opens the resource usage of every pane in every window and of Insulr
    /// itself, or with `profile` only of the panes in its workspaces and
    /// Host, as the header bar adds them up, at the pane `at` if given, and
    /// of the machines this window's profile shows.
    fn show_usage(self: &Rc<Self>, at: Option<&gtk::Widget>, profile: Option<String>) {
        let (shared, machines, go) = (self.shared.clone(), self.shared.clone(), self.shared.clone());
        let shown = Rc::downgrade(self);
        let title = match &profile {
            Some(id) => said!("Usage of the “{name}” Profile", name = self.profile_name(id)),
            None => said!("Resource Usage"),
        };
        usage::open(
            &at.map_or_else(|| self.window_in_use(), |leaf| self.window_with(leaf)),
            title,
            at.and_then(panes::id),
            profile.is_none(),
            move || {
                let windows = shared.windows();
                let many = windows.len() > 1;
                windows.iter().flat_map(|app| app.usage_panes(many, profile.as_deref())).collect()
            },
            move || {
                let here =
                    hosts::Shown { name: usage::THIS_COMPUTER.into(), usage: machines.host_usage.get(), problem: None };
                let Some(app) = shown.upgrade() else {
                    return vec![usage::Machine { name: here.name, usage: here.usage, problem: None, show: None }];
                };
                let profile = app.profile_id();
                let hidden = app.profile(&profile).settings.borrow().hidden_hosts.clone();
                let others = machines.other_hosts(&profile);
                std::iter::once(here)
                    .chain(others)
                    .map(|h| {
                        let show = hidden.contains(&h.name).then(|| {
                            let (app, name) = (Rc::downgrade(&app), h.name.clone());
                            Rc::new(move || {
                                if let Some(app) = app.upgrade() {
                                    app.hide_host(&name, false);
                                }
                            }) as Rc<dyn Fn()>
                        });
                        usage::Machine { name: h.name, usage: h.usage, problem: h.problem, show }
                    })
                    .collect()
            },
            move |leaf| {
                if let Some(app) = go.app_of(leaf) {
                    app.show_pane(leaf);
                }
            },
        );
    }

    /// This window's panes, for the resource usage: where each is, which
    /// window too when there are `many`, and the processes it started. With
    /// `profile`, only those of its views.
    fn usage_panes(&self, many: bool, profile: Option<&str>) -> Vec<usage::PaneRecord> {
        let window = match many {
            true => {
                // Translators: Where panes are, such as "In window 2: docs".
                gettext!("In window {window}: {name}", window = self.id, name = self.shown_label().unwrap_or_default(),)
            }
            false => String::new(),
        };
        let mut panes = Vec::new();
        for (view, v) in self.views.borrow().iter() {
            let of = || self.view_profile(view).unwrap_or_else(|| self.profile_id());
            if profile.is_some_and(|profile| of() != profile) {
                continue;
            }
            let workspace = (view.clone(), self.view_label(view));
            for page in (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i)) {
                let tab = (page.as_ptr() as usize, tabtitle::shown(&page), window.clone());
                for (i, leaf) in numbered(&page.child()) {
                    let Some(id) = panes::id(&leaf) else { continue };
                    panes.push(usage::PaneRecord {
                        workspace: workspace.clone(),
                        tab: tab.clone(),
                        pane: (id, format!("{i}: {}", panes::title(&leaf).shown)),
                        started: pane_processes(leaf.clone()),
                        leaf: leaf.downgrade(),
                    });
                }
            }
        }
        panes
    }

    /// Shows this window, a new one, on `view`. GTK gives a window that has
    /// no focus yet to its first row, the sidebar's Host, and selecting that
    /// one would show Host.
    fn present_new(self: &Rc<Self>, view: &str) {
        self.select(view);
        self.syncing.set(true);
        self.window.present();
        self.sync_selection();
    }

    /// Shows a workspace, or with `HOST` the profile's Host view. A
    /// workspace of another profile, say from the resource usage, shows that
    /// profile.
    pub fn select(self: &Rc<Self>, name: &str) {
        crate::events::look_soon();
        let picked = self.focused_row().is_some_and(|row| row.widget_name() == name);
        let name = if name == HOST { host_key(&self.profile_id()) } else { name.to_string() };
        if let Some(profile) = self.view_profile(&name).filter(|p| *p != self.profile_id()) {
            self.set_profile(&profile, Some(&name));
            return;
        }
        if self.current.borrow().as_deref() == Some(name.as_str()) {
            return;
        }
        // Opening an archived workspace puts it back in the sidebar.
        if self.is_archived(&name)
            && let Err(e) = self.set_archived(&name, false)
        {
            self.toast(&e.shown());
        }
        *self.current.borrow_mut() = Some(name.clone());
        self.view_seen.borrow_mut().insert(name.clone(), switcher::now());
        if self.activity.borrow_mut().remove(&name) {
            self.show_activity();
        }
        let opening = panes::Opening { keeps_focus: picked, ..panes::opening() };
        panes::opening_as(opening, || self.ensure_view(&name));
        // A tab sidebar showing over the last view's panes goes with it.
        self.end_peek(SidebarOf::Tabs);
        if !self.switching_profile.get()
            && let Some(before) = self.content.visible_child_name().filter(|b| !b.is_empty())
        {
            let order = self.view_order();
            let at = |view: &str| order.iter().position(|v| v == view);
            if let (Some(from), Some(to)) = (at(&before), at(&name)) {
                self.workspace_transition.begin(transition::Kind::down(to > from));
            }
        }
        self.content.set_visible_child_name(&name);
        self.show_folds();
        self.sync_selection();
        self.update_header();
        // The window's focus widget still sits in the previous workspace's
        // pane; move it into this one once the page is shown.
        if let Some(leaf) = self.tab_leaf().filter(|_| !picked) {
            glib::idle_add_local_once(move || panes::focus(&leaf));
        }
    }

    /// Makes view `name` the first time it's shown, with its workspace's
    /// startup layout in it (see `layouts`), else a terminal.
    fn ensure_view(self: &Rc<Self>, name: &str) {
        if self.views.borrow().contains_key(name) {
            return;
        }
        self.make_view(name);
        terminal::beside_nothing(|| {
            if self.build_startup(name) {
                return;
            }
            // Default layout: a shell.
            let terminal = self.new_pane(name, Kind::Terminal, None);
            self.add_tab(name, &terminal);
        });
    }

    /// Makes view `name`, as `ensure_view` does, for a pane about to have a
    /// tab of its own there: with its startup layout, but no shell beside
    /// the pane.
    fn ensure_view_for_tab(self: &Rc<Self>, name: &str) {
        if self.views.borrow().contains_key(name) {
            return;
        }
        self.make_view(name);
        terminal::beside_nothing(|| self.build_startup(name));
    }

    /// View `name`'s tabs, the view made without any if there isn't one.
    fn tabs_of(self: &Rc<Self>, name: &str) -> adw::TabView {
        let tabs = self.views.borrow().get(name).map(|v| v.tabs.clone());
        tabs.unwrap_or_else(|| self.make_view(name))
    }

    fn make_view(self: &Rc<Self>, name: &str) -> adw::TabView {
        let tabs = adw::TabView::builder().vexpand(true).build();
        // Our own shortcuts handle tab switching; keep AdwTabView's off so
        // they don't fight over Ctrl+PgUp/PgDn.
        tabs.remove_shortcuts(adw::TabViewShortcuts::all());
        tabs.set_menu_model(Some(&self.tab_menu));
        follow_tab_drags(&tabs);
        // A tab's indicator says a pane in it is maximized; clicking it
        // shows the others again.
        tabs.connect_indicator_activated(|_, page| panes::restore_tab(&page.child()));
        tabs.connect_setup_menu(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |tabs, page| {
                // Called with None when the menu closes, before the action
                // runs; keep the last page.
                if let Some(page) = page {
                    *this.menu_page.borrow_mut() = Some(page.clone());
                    this.fill_window_menu();
                    this.show_scrolling();
                    // Closed, the active pane has the keyboard.
                    this.focus_waits.set(true);
                }
                // The bar makes its menu after this, the first time: once it
                // has, the menu gets the arrangements to pick. Closed, the
                // pane a pick left the focus for gets it.
                let (opened, tabs) = (page.is_some(), tabs.clone());
                glib::idle_add_local_once(move || {
                    if !opened {
                        return this.focus_waiting();
                    }
                    let bar = this.views.borrow().values().find(|view| view.tabs == tabs).map(|view| view.bar.clone());
                    if let Some(bar) = bar {
                        this.fill_bar_menu(&bar);
                    }
                });
            }
        ));
        // A tab dragged out of the tab bar onto no window opens in a new
        // one.
        let view = name.to_string();
        tabs.connect_create_window(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            None,
            move |_| {
                let application = this.window.application().and_downcast::<adw::Application>()?;
                let profile = this.view_profile_of(&view).id.clone();
                let new = App::new(&application, &profile, this.layout_for(&profile));
                let tabs = new.tabs_of(&view);
                new.select(&view);
                new.window.present();
                Some(tabs)
            }
        ));
        // A tab dragged here from another window, which can show another
        // view: it goes to its own view in this window, as its panes run in
        // its workspace.
        let view = name.to_string();
        tabs.connect_page_attached(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |tabs, page, _| {
                this.take_hidden_of(page);
                let Some(own) = panes::view_of(&page.child()).filter(|own| *own != view) else { return };
                let (this, tabs, page) = (this.clone(), tabs.clone(), page.clone());
                glib::idle_add_local_once(move || {
                    if page_of_root(&page.child()).is_some_and(|(t, _)| t == tabs) {
                        let into = this.tabs_of(&own);
                        tabs.transfer_page(&page, &into, into.n_pages());
                        this.show_tab(&own, &page);
                    }
                });
            }
        ));
        // The window's mixed list of every view's tabs follows them.
        let mixed = Rc::downgrade(&self.mixed);
        tabs.connect_page_attached(move |_, page, _| {
            if let Some(mixed) = mixed.upgrade() {
                mixed.add(page);
            }
        });
        let mixed = Rc::downgrade(&self.mixed);
        tabs.connect_page_detached(move |_, page, _| {
            if let Some(mixed) = mixed.upgrade() {
                mixed.remove(page);
            }
        });
        // Shown once there are two tabs; a lone tab's pane header names it.
        let bar = adw::TabBar::builder().view(&tabs).autohide(true).build();
        crate::a11y::name_tab_lists(&bar, &gettext("Tabs"));
        // Double-clicking a tab renames it. The first click has already
        // selected the tab under the pointer.
        let double = gtk::GestureClick::new();
        double.set_propagation_phase(gtk::PropagationPhase::Capture);
        double.connect_pressed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            bar,
            #[weak]
            tabs,
            move |_, presses, x, y| {
                let on_tab = std::iter::successors(bar.pick(x, y, gtk::PickFlags::DEFAULT), |w| w.parent())
                    .any(|w| w.css_name() == "tab");
                if presses == 2
                    && on_tab
                    && let Some(page) = tabs.selected_page()
                {
                    let this = this.clone();
                    glib::idle_add_local_once(move || this.rename_popover(&page, Some((x, y)), false));
                }
            }
        ));
        bar.add_controller(double);
        let menu_at: Rc<Cell<(f64, f64)>> = Rc::default();
        let right = gtk::GestureClick::builder()
            .button(gtk::gdk::BUTTON_SECONDARY)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let at = menu_at.clone();
        right.connect_pressed(move |_, _, x, y| at.set((x, y)));
        bar.add_controller(right);
        // A pane dropped on a tab joins it. Hovering a tab while dragging
        // shows it, so the pane can also go onto one of its panes' edges.
        bar.setup_extra_drop_target(gdk::DragAction::MOVE, &[glib::BoxedAnyObject::static_type()]);
        bar.connect_extra_drag_drop(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            false,
            move |_, page, value| {
                let whole = panes::drags_stack(value);
                panes::dragged(value).is_some_and(|leaf| this.move_to_tab_with(&leaf, Some(page), whole))
            }
        ));

        let tree = TabList::new(&tabs);
        let weak = Rc::downgrade(self);
        tree.set_setup(Box::new(move |page, row| {
            if let Some(this) = weak.upgrade() {
                this.setup_tab_row(page, row);
            }
        }));
        // Tabs from other windows, as the tab bar takes them (see
        // page-attached above), but not a browser pane's.
        tree.set_accept(Box::new(|page| panes::view_of(&page.child()).is_some()));
        tree.bind();
        // Double-clicking a tab renames it. Enter goes to its pane.
        tree.list.connect_row_activated(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_, row| {
                if let Some(page) = row.child().and_then(|c| tablist::row_page(&c)) {
                    this.activate_tab(&page);
                }
            }
        ));
        // Double-clicking below them opens a new tab.
        let weak = Rc::downgrade(self);
        on_empty_double_click(&tree.view, move || {
            if let Some(this) = weak.upgrade() {
                this.new_tab(Kind::Terminal);
            }
        });
        let new_tab = self.new_tab_button(Some(name));
        let sidebar = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .width_request(MIN_TAB_SIDEBAR_WIDTH)
            .css_classes(["tab-sidebar"])
            .build();
        sidebar.append(&tree.view);
        sidebar.append(&new_tab);
        self.leave_with_escape(&sidebar);
        self.leave_with_escape(&bar);
        // Switching tabs slides the one shown off the way the tabs are
        // listed: sideways along the tab bar, up or down a list of them.
        let moving = Transition::new(&tabs);
        let split = gtk::Paned::builder()
            .start_child(&sidebar)
            .end_child(&moving)
            .resize_start_child(false)
            .shrink_start_child(false)
            .shrink_end_child(false)
            .position(self.tab_sidebar_width())
            .css_classes(["tab-split"])
            .build();
        // Its edge drags to resize it, in every workspace at once.
        let weak = Rc::downgrade(self);
        panes::on_divider_dragged(&split, move |width| {
            let Some(this) = weak.upgrade() else { return };
            this.set_layout(|l| l.tab_sidebar_width = width);
            for view in this.views.borrow().values() {
                view.split.set_position(width);
            }
        });
        // While hidden, the tab sidebar waits here, over the tabs (see
        // show_tab_sidebar).
        let peek = Peek::new();
        let split_overlay = gtk::Overlay::builder().child(&split).build();
        split_overlay.add_overlay(&peek.revealer);
        self.connect_peek(SidebarOf::Tabs, &split_overlay, &peek);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.append(&bar);
        body.append(&split_overlay);
        let description = match (shortcuts::label("new-terminal-tab"), shortcuts::label("new-browser-tab")) {
            // It's read as markup.
            (Some(terminal), Some(browser)) => glib::markup_escape_text(&gettext!(
                // Translators: {terminal} and {browser} are keys.
                "{terminal} opens a terminal, {browser} a browser",
                terminal,
                browser
            ))
            .to_string(),
            _ => gettext("The header's buttons open terminals, browsers, and applications"),
        };
        // A workspace with a startup layout can open on it again.
        let startup = gtk::Button::builder()
            .label(gettext("New Tab from Startup Layout"))
            .halign(gtk::Align::Center)
            .visible(false)
            .css_classes(["pill", "suggested-action"])
            .build();
        let view = name.to_string();
        startup.connect_clicked(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.open_startup_layout(&view)
        ));
        let empty = adw::StatusPage::builder()
            .icon_name("utilities-terminal-symbolic")
            .title(gettext("No panes open"))
            .description(description)
            .child(&startup)
            .build();
        let view = name.to_string();
        empty.connect_map(move |_| startup.set_visible(layouts::startup_path(&view).is_file()));
        let stack = gtk::Stack::new();
        stack.add_named(&body, Some("tabs"));
        stack.add_named(&empty, Some("empty"));
        let view = name.to_string();
        tabs.connect_n_pages_notify(glib::clone!(
            #[weak]
            stack,
            #[weak(rename_to = this)]
            self,
            move |tabs| {
                stack.set_visible_child_name(if tabs.n_pages() > 0 { "tabs" } else { "empty" });
                // A mark for output that closed with the last tab would keep
                // the workspace from those unused.
                if tabs.n_pages() == 0 && this.tabs_in_sidebar() && this.activity.borrow_mut().remove(&view) {
                    this.show_activity();
                }
                this.show_folds();
                // A workspace with tabs in one window isn't unused in the
                // others.
                for app in this.shared.windows().iter().filter(|app| app.id != this.id) {
                    app.show_folds();
                }
                if tabs.n_pages() == 0 {
                    this.close_when_empty(tabs);
                }
            }
        ));
        let shown: Rc<RefCell<Option<glib::WeakRef<adw::TabPage>>>> = Rc::default();
        tabs.connect_selected_page_notify(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[weak]
            moving,
            #[weak]
            bar,
            move |tabs| {
                let selected = tabs.selected_page();
                let before = shown.replace(selected.as_ref().map(|p| p.downgrade())).and_then(|p| p.upgrade());
                // Not for a tab that closed or went to another view.
                if let (Some(before), Some(page)) = (before, selected.as_ref())
                    && before != *page
                    && let Some(from) = (0..tabs.n_pages()).find(|i| tabs.nth_page(*i) == before)
                {
                    // The bar shows while the tabs aren't listed down a
                    // sidebar.
                    let forwards = tabs.page_position(page) > from;
                    moving.begin(match bar.is_visible() {
                        true => transition::Kind::along(forwards),
                        false => transition::Kind::down(forwards),
                    });
                }
                if let Some(page) = selected {
                    page.set_needs_attention(false);
                    switcher::mark(&page);
                }
                this.mixed.sync_selection();
                this.show_sync();
                this.settle_focus(tabs);
            }
        ));
        // Asks first while its terminals are running something.
        let view = name.to_string();
        tabs.connect_close_page(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |tabs, page| {
                if CLOSE_ASKED.take(page).is_some() {
                    return glib::Propagation::Proceed;
                }
                let running = running(&view, BusyIn::Tab(page.clone()), None);
                let hidden = this.hidden_from(page);
                let about = closing_tab(page);
                let (weak, closes) = (Rc::downgrade(&this), page.downgrade());
                let ending = move || -> Vec<gtk::Widget> {
                    let (Some(this), Some(page)) = (weak.upgrade(), closes.upgrade()) else { return Vec::new() };
                    let peeks = this.hidden_panes(&page);
                    std::iter::once(page.child()).chain(peeks).flat_map(|root| panes::every(&root)).collect()
                };
                let agreed = closing::still_open(&ending());
                let unasked = running.is_empty() && hidden.is_empty() && !asking::is_up(&about);
                if unasked && closing::to_ask(&ending(), &agreed).is_empty() {
                    return glib::Propagation::Proceed;
                }
                // It isn't closing until it's answered: the tab view takes no
                // notice of a click on the button of a tab that is, and one
                // on a tab asked about shows the window that asks.
                tabs.close_page_finish(page, false);
                if asking::again(&about) {
                    return glib::Propagation::Stop;
                }
                let (weak, closes) = (Rc::downgrade(&this), page.downgrade());
                let close_now = move || {
                    let (Some(this), Some(page)) = (weak.upgrade(), closes.upgrade()) else { return };
                    this.end_hidden_from(&page);
                    if let Some((tabs, page)) = page_of_root(&page.child()) {
                        close_tab_now(&tabs, &page);
                    }
                };
                if unasked {
                    closing::after(ending, agreed, close_now);
                    return glib::Propagation::Stop;
                }
                let over = this.window_with(&panes::pane_tree(&page.child()));
                this.confirm_close(&over, Closing::Tab, &about, &running, &hidden, &[], move |close| {
                    if close {
                        closing::after(ending, agreed, close_now);
                    }
                });
                glib::Propagation::Stop
            }
        ));

        // While its tabs are listed under its row in the window's sidebar,
        // they're in a row of their own there. A click on one shows the
        // view first.
        let in_sidebar = gtk::ListBoxRow::builder()
            .child(&gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["sidebar-tabs"]).build())
            .selectable(false)
            .activatable(false)
            .focusable(false)
            .name(name)
            .css_classes([unused::TABS_ROW])
            .accessible_role(gtk::AccessibleRole::Generic)
            .build();
        let click = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
        let view = name.to_string();
        click.connect_pressed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_, _, _, _| {
                if this.current.borrow().as_deref() != Some(view.as_str()) {
                    this.select(&view);
                }
            }
        ));
        in_sidebar.add_controller(click);

        self.content.add_named(&stack, Some(name));
        self.views.borrow_mut().insert(
            name.to_string(),
            View {
                stack,
                tabs: tabs.clone(),
                bar,
                menu_at,
                tree,
                sidebar,
                split,
                peek,
                in_sidebar,
                folded: Cell::new(false),
            },
        );
        self.show_tab_sidebar();
        tabs
    }

    /// The New tab button at the foot of a list of tabs: a terminal in a
    /// new tab of the view shown, or another kind, or one under or beside
    /// the selected tab, from its menu. A pane dropped on it moves to a new
    /// tab: one of `view`'s, or with `None` one of any view's, in its own.
    fn new_tab_button(self: &Rc<Self>, view: Option<&str>) -> adw::SplitButton {
        let new_tab = adw::SplitButton::builder()
            .child(&adw::ButtonContent::builder().icon_name(NEW_TAB_ICON).label(gettext("New tab")).build())
            .tooltip_text(shortcuts::hinted(gettext("New terminal tab"), "new-terminal-tab"))
            .dropdown_tooltip(gettext("Other kinds of tab"))
            .menu_model(&self.tab_new_menu)
            .halign(gtk::Align::Center)
            .margin_top(4)
            .margin_bottom(4)
            .css_classes(["flat"])
            .build();
        if let Some(popover) = new_tab.popover() {
            self.fill_layouts_on_show(&popover);
            self.show_chords(&popover);
        }
        new_tab.connect_clicked(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| {
                this.new_tab(Kind::Terminal);
            }
        ));
        let drop = gtk::DropTarget::new(glib::BoxedAnyObject::static_type(), gdk::DragAction::MOVE);
        let view = view.map(String::from);
        drop.connect_drop(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            false,
            move |_, value, _, _| {
                let leaf = panes::dragged(value)
                    .filter(|leaf| view.is_none() || panes::view_of(leaf).as_ref() == view.as_ref());
                leaf.is_some_and(|leaf| this.move_to_tab_with(&leaf, None, panes::drags_stack(value)))
            }
        ));
        new_tab.add_controller(drop);
        new_tab
    }

    /// A row of the tab sidebar: right-click or the Menu key opens its tab's
    /// menu, and a pane dropped on it joins that tab. Hovering it while
    /// dragging a pane shows the tab.
    fn setup_tab_row(self: &Rc<Self>, page: &adw::TabPage, row: &gtk::Widget) {
        let page_weak = page.downgrade();
        // The list's row, which is what has the keyboard focus.
        let item = row.parent().unwrap_or_else(|| row.clone());
        leaving::menu_on(
            &item,
            glib::clone!(
                #[weak(rename_to = this)]
                self,
                #[weak(rename_to = row)]
                item,
                #[upgrade_or]
                false,
                move |x, y| {
                    let Some(page) = page_weak.upgrade() else { return false };
                    // On the list's scroller, as the popover that renames it is.
                    let Some(list) = row.ancestor(gtk::ScrolledWindow::static_type()) else { return false };
                    let point = gtk::graphene::Point::new(x as f32, y as f32);
                    let Some(at) = row.compute_point(&list, &point) else { return false };
                    this.open_tab_menu(&page, &list, at.x() as i32, at.y() as i32);
                    true
                }
            ),
        );

        let drop = gtk::DropTarget::new(glib::BoxedAnyObject::static_type(), gdk::DragAction::MOVE);
        let hover: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        let (page_weak, this_weak, shown) = (page.downgrade(), Rc::downgrade(self), hover.clone());
        drop.connect_enter(move |_, _, _| {
            let (page, this, done) = (page_weak.clone(), this_weak.clone(), shown.clone());
            let id = glib::timeout_add_local_once(TAB_HOVER, move || {
                done.take();
                // In its own view, which a list of every view's tabs may
                // not show yet.
                if let (Some(page), Some(this)) = (page.upgrade(), this.upgrade()) {
                    this.show_page(&page);
                }
            });
            if let Some(old) = shown.replace(Some(id)) {
                old.remove();
            }
            gdk::DragAction::MOVE
        });
        let left = hover.clone();
        drop.connect_leave(move |_| {
            if let Some(id) = left.take() {
                id.remove();
            }
        });
        let page_weak = page.downgrade();
        drop.connect_drop(glib::clone!(
            #[weak(rename_to = this)]
            self,
            #[upgrade_or]
            false,
            move |_, value, _, _| {
                if let Some(id) = hover.take() {
                    id.remove();
                }
                let (Some(leaf), Some(page)) = (panes::dragged(value), page_weak.upgrade()) else { return false };
                this.move_to_tab_with(&leaf, Some(&page), panes::drags_stack(value))
            }
        ));
        row.add_controller(drop);
    }

    /// What a pane asks of its window: the one it's in now, as its tab can
    /// move to another.
    /// What panes made elsewhere ask the window that owns them.
    pub fn pane_host(&self) -> Host {
        self.host()
    }

    fn host(&self) -> Host {
        let shared = self.shared.clone();
        Rc::new(move |leaf: &gtk::Widget, command: Command| {
            // A pane of a peek hidden, which is in no tab: it closes, as its
            // program ends; nothing else is for a tab.
            if let Some(this) = shared.windows().into_iter().find(|app| app.keeps_peek(leaf)) {
                match command {
                    Command::Close => this.close_pane(leaf),
                    Command::Ended => this.close_ended(leaf),
                    _ => {}
                }
                return;
            }
            // A pane in a peek is in no window's tabs: its peek sees to
            // what it asks (see `peek_command`).
            if let Some(this) = shared.windows().into_iter().find(|app| app.peeks_new(leaf)) {
                this.peek_command(leaf, command);
                return;
            }
            let Some(this) = shared.app_of(leaf) else { return };
            match command {
                Command::Split(kind, dir) => {
                    if let Some(workspace) = panes::view_of(leaf) {
                        let new = this.split_pane(&workspace, kind, leaf);
                        panes::split(leaf, &new, dir);
                    }
                }
                Command::Maximize => {
                    panes::toggle_maximize(leaf);
                    this.tour.happened(tour::ARRANGE);
                }
                Command::MaximizeRow => {
                    panes::toggle_maximize_along(leaf, Some(gtk::Orientation::Horizontal));
                    this.tour.happened(tour::ARRANGE);
                }
                Command::MaximizeColumn => {
                    panes::toggle_maximize_along(leaf, Some(gtk::Orientation::Vertical));
                    this.tour.happened(tour::ARRANGE);
                }
                Command::EditOrView => {
                    this.toggle_edit_view(leaf);
                }
                Command::Stack(kind) => {
                    if let Some(workspace) = panes::view_of(leaf) {
                        let new = this.split_pane(&workspace, kind, leaf);
                        panes::stack(leaf, &new);
                    }
                }
                Command::SwitchKind(kind) => {
                    this.switch_kind(leaf, &NewPane::Kind(kind));
                }
                Command::SwitchToLocal => {
                    this.switch_kind(leaf, &NewPane::Local);
                }
                Command::MenuOpening => {
                    let view = panes::view_of(leaf);
                    let offered = view.as_deref().is_some_and(|view| this.terminal_connection(view).is_some());
                    let local = view.and_then(|view| this.changes_as(&view, leaf)) == Some(NewPane::Local);
                    panes::offer_local(leaf, offered, local);
                    panes::offer_close_opened(leaf, !control::opened_by_pane(leaf).is_empty());
                }
                Command::Equalize => {
                    if let Some(root) = panes::root_of(leaf) {
                        panes::equalize_all(&root);
                    }
                }
                Command::Rotate(clockwise) => {
                    if let Some(root) = panes::root_of(leaf) {
                        this.rotate_tab(&root, clockwise);
                    }
                }
                Command::Close => this.close_pane(leaf),
                Command::Ended => this.close_ended(leaf),
                Command::CloseStack => this.close_panes(&panes::closed_with(leaf)),
                Command::CloseOpened => this.close_opened(control::opened_by_pane(leaf)),
                Command::ToNewTab => {
                    this.move_to_tab(leaf, None);
                }
                Command::ToNewWindow => {
                    this.pane_to_new_window(leaf);
                }
                Command::StackToNewWindow => {
                    this.to_new_window(leaf, true);
                }
                Command::PopOut => this.pop_out_pane(leaf),
                Command::TakeKeys => this.toggle_takes_keys(leaf),
                Command::KeepKeys => this.toggle_keeps_keys(leaf),
                Command::ShowUsage => this.show_usage(Some(leaf), None),
                Command::OpenPort(port) => {
                    if let Some(view) = panes::view_of(leaf) {
                        this.open_url(&view, &format!("http://localhost:{port}"));
                    }
                }
                Command::Rename => dialogs::rename_pane(&this, leaf),
                Command::CopyReference => this.copy_reference(leaf),
                Command::CopyLastOutput(with_line) => {
                    this.copy_last_command(leaf, with_line);
                }
                Command::SendSelection => this.send_selection(leaf),
                Command::Focused => {
                    notify::withdraw(leaf);
                    this.retitle_tab(leaf);
                    this.went_to(leaf);
                }
                Command::Retitled => this.retitle_tab(leaf),
                Command::TabsWidth(width) => this.set_stack_tabs_width(width),
                Command::TabsAt(tabs) => this.set_stack_tabs(tabs),
            }
        })
    }

    /// A pane of `kind` to split `leaf` with. A terminal starts where
    /// `leaf`'s shell is, when `leaf` is a terminal or shows one, a viewer
    /// offers the files there, and an editor opens that folder.
    fn split_pane(self: &Rc<Self>, view: &str, kind: Kind, leaf: &gtk::Widget) -> gtk::Widget {
        self.tour.happened("split");
        self.pane_like(view, kind, leaf)
    }

    /// What a new pane can be: the kinds, a local terminal in a workspace
    /// whose terminals connect somewhere, then the profile's own pane types.
    fn new_panes(&self) -> Vec<NewPane> {
        let typed = pane_types(&self.current_profile()).into_iter().map(NewPane::Typed);
        let local = self.offers_local().then_some(NewPane::Local);
        SPLIT_KINDS.into_iter().map(NewPane::Kind).chain(local).chain(typed).collect()
    }

    /// The pane type called `name` in the profile of `view`.
    fn pane_type(&self, view: &str, name: &str) -> Option<PaneType> {
        pane_types(&self.view_profile_of(view)).into_iter().find(|typed| typed.name == name)
    }

    /// Whether the workspace shown connects its terminals somewhere, so a
    /// terminal on this computer is a kind of pane of its own.
    fn offers_local(&self) -> bool {
        self.current_view().is_some_and(|view| self.terminal_connection(&view).is_some())
    }

    /// Those of `new_panes` that a key picks, each key once: a pane type
    /// can't take a kind's key, or an earlier type's.
    fn keyed_panes(&self) -> Vec<(char, NewPane)> {
        let mut seen = HashSet::new();
        self.new_panes()
            .into_iter()
            .filter_map(|made| Some((made.key()?, made)))
            .filter(|(k, _)| seen.insert(*k))
            .collect()
    }

    /// The key that picks `made` from the keyboard, if one does.
    fn key_of(&self, made: &NewPane) -> Option<char> {
        self.keyed_panes().into_iter().find(|(_, m)| m == made).map(|(key, _)| key)
    }

    /// Shows in `popover`'s items the keys that make a new pane or tab of
    /// a kind, for those GTK shows none for (see `chords`).
    fn show_chords(self: &Rc<Self>, popover: &impl IsA<gtk::Popover>) {
        let Some(menu) = popover.dynamic_cast_ref::<gtk::PopoverMenu>() else { return };
        let weak = Rc::downgrade(self);
        shortcuts::show_chords(menu, move |text| weak.upgrade()?.chords.borrow().get(text).cloned());
    }

    /// Puts in `chords` the keys of each item in `model` and its sections
    /// and submenus that `chord_keys` has keys for.
    fn chords_of(&self, model: &gio::MenuModel, chords: &mut HashMap<String, String>) {
        for i in 0..model.n_items() {
            let text = |name: &str| model.item_attribute_value(i, name, None);
            let label = text("label").and_then(|v| v.get::<String>());
            let action = text("action").and_then(|v| v.get::<String>());
            if let (Some(label), Some(action)) = (label, action)
                && let Some(keys) = self.chord_keys(&action, text("target").as_ref())
            {
                chords.insert(label, keys);
            }
            for link in ["section", "submenu"] {
                if let Some(inner) = model.item_link(i, link) {
                    self.chords_of(&inner, chords);
                }
            }
        }
    }

    /// The keys that make what menu action `action` makes with `target`,
    /// when that's a split's or a new tab's keys held, then a kind's
    /// letter: "Ctrl+Alt+R+B" for a browser to the right. A new tab with
    /// keys of its own shows those instead (see `shortcuts::menu_accel`).
    fn chord_keys(&self, action: &str, target: Option<&glib::Variant>) -> Option<String> {
        let target = target?.str()?;
        let (id, made) = match action {
            "win.split" => {
                let (made, dir) = target.rsplit_once(':')?;
                let dir = Direction::named(dir)?;
                (SPLIT_IDS.iter().find(|(_, d)| *d == dir)?.0, made)
            }
            "win.new-tab" if shortcuts::menu_accel(action, Some(target)).is_none() => (NEW_TAB, target),
            _ => return None,
        };
        let key = self.key_of(&self.new_pane_named(made)?)?;
        Some(format!("{}+{}", shortcuts::label(id)?, key.to_ascii_uppercase()))
    }

    /// The new pane a menu's target names (see `NewPane::target`).
    fn new_pane_named(&self, target: &str) -> Option<NewPane> {
        match target.strip_prefix(TYPED) {
            Some(name) => self.new_panes().into_iter().find(|m| matches!(m, NewPane::Typed(t) if t.name == name)),
            None if target == panes::LOCAL => Some(NewPane::Local),
            None => Kind::from_name(target).map(NewPane::Kind),
        }
    }

    /// A pane of the pane type `typed` in `view`, starting in `dir`: its
    /// command in a terminal pane, as `insulr open terminal` runs one, or in an
    /// application pane.
    fn typed_pane(self: &Rc<Self>, view: &str, typed: &PaneType, dir: Option<String>) -> gtk::Widget {
        let words = typed.words();
        if words.is_empty() {
            return self.new_terminal(view, dir);
        }
        if typed.terminal {
            return self.command_pane_called(view, dir, words, &typed.name, Some(&typed.name));
        }
        let leaf = app::new(&self.app_env(view), Kind::App, Some(typed.command.trim()), dir);
        // What keeps it is told, as it starts.
        panes::remember_type(&leaf, &typed.name);
        app::run(&leaf, None);
        leaf
    }

    /// A pane of `made` that starts where `leaf` is, as `pane_like` makes
    /// them; a pane type's starts in `leaf`'s directory.
    fn new_pane_like(self: &Rc<Self>, view: &str, made: &NewPane, leaf: &gtk::Widget) -> gtk::Widget {
        match made {
            NewPane::Kind(kind) => self.pane_like(view, *kind, leaf),
            NewPane::Typed(typed) => self.typed_pane(view, typed, directory(leaf)),
            NewPane::Local => self.local_terminal(view, directory(leaf)),
        }
    }

    /// A pane of `made` in `view`, as `new_pane` makes them.
    fn new_pane_as(self: &Rc<Self>, view: &str, made: &NewPane) -> gtk::Widget {
        match made {
            NewPane::Kind(kind) => self.new_pane(view, *kind, None),
            NewPane::Typed(typed) => self.typed_pane(view, typed, None),
            NewPane::Local => self.local_terminal(view, None),
        }
    }

    /// A pane of `kind` that starts where `leaf` is: a terminal in its
    /// shell's folder, a viewer offering the files there, an editor on that
    /// folder, a connection pane with the connection `leaf` runs picked.
    fn pane_like(self: &Rc<Self>, view: &str, kind: Kind, leaf: &gtk::Widget) -> gtk::Widget {
        match kind {
            // On the machine whose terminal `leaf` shows, if another keeps it.
            Kind::Terminal => {
                terminal::beside(leaf, || self.terminal_in(view, directory(leaf), connection::far_from(leaf)))
            }
            Kind::Viewer => self.new_viewer(view, directory(leaf), None),
            Kind::Editor => self.new_editor(view, directory(leaf), None, None),
            Kind::Connection => {
                let (launch, far) = (connection::launch(leaf), connection::far_from(leaf));
                connection::new_beside(&self.connection_env(view), directory(leaf), launch, false, far)
            }
            // Its programs run where `leaf`'s do: on the machine a
            // connection pane reaches, or an application pane's programs
            // run on.
            Kind::App => {
                let pane = self.new_pane(view, kind, None);
                let reached = connection::launch(leaf).filter(|_| panes::kind_of(leaf) == Some(Kind::Connection));
                app::set_there(&pane, reached.or_else(|| app::there(leaf)));
                pane
            }
            _ => self.new_pane(view, kind, None),
        }
    }

    /// A connection pane in `view` whose connections start in `dir`:
    /// running `launch` when `connect`, else on its picker with `launch`
    /// picked.
    fn new_connection(
        self: &Rc<Self>,
        view: &str,
        dir: Option<String>,
        launch: Option<connection::Launch>,
        connect: bool,
    ) -> gtk::Widget {
        connection::new(&self.connection_env(view), dir, launch, connect)
    }

    fn connection_env(self: &Rc<Self>, view: &str) -> connection::Env {
        let (shared, opener, toaster) = (self.shared.clone(), self.shared.clone(), self.shared.clone());
        let programs = self.shared.clone();
        connection::Env {
            workspace: (!is_host(view)).then(|| view.to_string()),
            profile: self.view_profile_of(view).id.clone(),
            host: self.host(),
            terminal: self.terminal_env(view),
            app: self.app_env(view),
            open: Rc::new(move |leaf, launch, elsewhere| {
                if let Some(this) = shared.app_of(leaf) {
                    this.open_connection(leaf, launch, elsewhere);
                }
            }),
            open_many: Rc::new(move |leaf, launches, together, sync| {
                if let Some(this) = opener.app_of(leaf) {
                    this.open_connections(leaf, launches, together, sync);
                }
            }),
            open_programs: Rc::new(move |leaf, launch| {
                if let Some(this) = programs.app_of(leaf) {
                    this.open_programs_there(leaf, launch);
                }
            }),
            toast: Rc::new(move |message: &str| toaster.toast(message)),
        }
    }

    /// Runs `launches`, marked with the one now running in the connection
    /// pane at `leaf`, in connection panes of their own: stacked on `leaf`
    /// after it, or with it in a grid of columns as near square as they
    /// fit, and with `sync`, their tab synchronizing input.
    fn open_connections(
        self: &Rc<Self>,
        leaf: &gtk::Widget,
        launches: &[connection::Launch],
        together: connection::Together,
        sync: bool,
    ) {
        let Some(view) = panes::view_of(leaf) else { return };
        let dir = directory(leaf);
        let made: Vec<gtk::Widget> =
            launches.iter().map(|launch| self.new_connection(&view, dir.clone(), Some(launch.clone()), true)).collect();
        match together {
            connection::Together::Stacked => {
                let mut after = leaf.clone();
                for pane in made {
                    panes::stack_behind(&after, &pane);
                    after = pane;
                }
            }
            connection::Together::Tiled => {
                let all: Vec<gtk::Widget> = std::iter::once(leaf.clone()).chain(made).collect();
                for (beside, new, dir) in panes::grid_splits(all.len()) {
                    panes::split(&all[beside], &all[new], dir);
                }
            }
        }
        if sync && let Some(root) = panes::root_of(leaf) {
            if !panes::syncs(&root) {
                panes::set_sync(&root, true);
            }
            self.show_sync();
        }
        if together == connection::Together::Tiled
            && let Some(root) = panes::root_of(leaf)
        {
            panes::equalize_soon(&root);
        }
        // After the new panes, which each take the focus as they connect.
        let leaf = leaf.clone();
        glib::idle_add_local_once(move || panes::focus(&leaf));
    }

    /// Runs `launch` in a new tab's connection pane, which starts where the
    /// active pane is.
    fn connect_in_new_tab(self: &Rc<Self>, launch: &connection::Launch) -> bool {
        let Some(view) = self.current_view() else { return false };
        let dir = self.active_leaf().and_then(|leaf| directory(&leaf));
        let pane = self.new_connection(&view, dir, Some(launch.clone()), true);
        self.add_tab(&view, &pane);
        true
    }

    /// Runs `launch`, picked in the connection pane at `leaf`, in a new
    /// connection pane: in a tab under `leaf`'s, or beside `leaf`.
    fn open_connection(self: &Rc<Self>, leaf: &gtk::Widget, launch: &connection::Launch, elsewhere: Elsewhere) {
        let Some(view) = panes::view_of(leaf) else { return };
        let pane = self.new_connection(&view, directory(leaf), Some(launch.clone()), true);
        self.put_elsewhere(leaf, &view, pane, elsewhere);
    }

    /// Runs `command`, picked in the application pane at `leaf`, in a new
    /// application pane: in a tab under `leaf`'s, or beside `leaf`.
    fn open_program(self: &Rc<Self>, leaf: &gtk::Widget, command: &str, elsewhere: Elsewhere) {
        let Some(view) = panes::view_of(leaf) else { return };
        let pane = app::new(&self.app_env(&view), Kind::App, Some(command), app::start_dir(leaf));
        app::set_there(&pane, app::there(leaf));
        app::launch(&pane, command);
        self.put_elsewhere(leaf, &view, pane, elsewhere);
    }

    /// Opens an application pane beside the connection pane at `leaf`,
    /// whose programs run on the machine `launch` reaches.
    fn open_programs_there(self: &Rc<Self>, leaf: &gtk::Widget, launch: &connection::Launch) {
        let Some(view) = panes::view_of(leaf) else { return };
        let pane = app::new(&self.app_env(&view), Kind::App, None, None);
        app::set_there(&pane, Some(launch.clone()));
        self.put_elsewhere(leaf, &view, pane, Elsewhere::Right);
    }

    /// Puts `pane`, made for something picked in `leaf`, which is in
    /// `view`, in a tab under `leaf`'s, or beside `leaf`.
    fn put_elsewhere(&self, leaf: &gtk::Widget, view: &str, pane: gtk::Widget, elsewhere: Elsewhere) {
        match elsewhere {
            Elsewhere::Tab => {
                let page = panes::root_of(leaf).and_then(|root| page_of_root(&root)).map(|(_, page)| page);
                let place = {
                    let views = self.views.borrow();
                    match (views.get(view), page) {
                        (Some(shown), Some(page)) => shown.tree.child_of(&page),
                        _ => Place::End,
                    }
                };
                self.add_tab_at(view, &pane, place);
            }
            Elsewhere::Right | Elsewhere::Down => {
                let dir = if elsewhere == Elsewhere::Right { Direction::Right } else { Direction::Down };
                panes::split(leaf, &pane, dir);
                glib::idle_add_local_once(move || panes::focus(&pane));
            }
        }
    }

    /// A terminal pane in `view` whose shell starts in `dir`, else where
    /// the view's shells usually do. In a workspace whose terminals connect
    /// somewhere, it's a connection pane running that connection. Else,
    /// when the profile's preferences pick another terminal, it's an
    /// application pane running that one.
    fn new_terminal(self: &Rc<Self>, view: &str, dir: Option<String>) -> gtk::Widget {
        self.terminal_in(view, dir, None)
    }

    /// The same, with `far` from `connection::far_from` the pane it's split
    /// from: in a workspace whose terminals connect somewhere, the shell at
    /// the other end starts where that pane's is.
    fn terminal_in(self: &Rc<Self>, view: &str, dir: Option<String>, far: Option<(String, String)>) -> gtk::Widget {
        if let Some(launch) = self.terminal_connection(view) {
            let leaf = connection::new_beside(&self.connection_env(view), dir, Some(launch), true, far);
            panes::set_kind(&leaf, Kind::Terminal);
            return leaf;
        }
        self.local_terminal(view, dir)
    }

    /// The terminal the preferences of `view`'s profile pick for its
    /// terminal panes, unless it's the built-in one, or what opens now
    /// opens on another machine, which only the built-in one does (see
    /// `terminal::beside_far`).
    fn other_terminal(&self, view: &str) -> Option<app::TerminalCommand> {
        if terminal::opening_far() {
            return None;
        }
        app::terminal_for(&self.view_profile_of(view).settings.borrow())
    }

    /// A terminal pane in `view` running a shell on this computer, in the
    /// workspace with its variables, whatever its terminals connect to.
    fn local_terminal(self: &Rc<Self>, view: &str, dir: Option<String>) -> gtk::Widget {
        let profile = self.view_profile_of(view);
        let other = self.other_terminal(view);
        if let Some(other) = other {
            // In a profile that keeps its panes, the terminal runs what
            // has insulrd run the shell, as the built-in one does.
            let kept = profile.settings.borrow().keep_panes.then(terminals::new_id);
            let mut words = other.words;
            if let Some(id) = &kept {
                words.extend(other.exec);
                words.extend(terminal::kept_command(&self.terminal_env(view), id, None, &terminal::Vars::default()));
                words.extend(terminal::shell_words(profile.settings.borrow().login_shells));
            }
            let leaf = app::new(&self.app_env(view), Kind::App, Some(&editor::command_line(&words)), dir);
            if let Some(id) = &kept {
                app::keep(&leaf, id, None);
            }
            app::run(&leaf, None);
            panes::set_kind(&leaf, Kind::Terminal);
            return leaf;
        }
        terminal::new(&self.terminal_env(view), Rc::default(), dir)
    }

    /// A terminal pane in `view` running `command` in `dir`, in the
    /// terminal the profile's preferences pick, as `insulr open terminal` and the like
    /// ask; without a command, a terminal as `new_terminal` makes them.
    fn command_pane(self: &Rc<Self>, view: &str, dir: Option<String>, command: Option<Vec<String>>) -> gtk::Widget {
        let Some(words) = command.filter(|w| !w.is_empty()) else { return self.new_terminal(view, dir) };
        let label = words[0].rsplit('/').next().unwrap_or(&words[0]).to_string();
        self.command_pane_called(view, dir, words, &label, None)
    }

    /// A terminal pane in `view` running `words` in `dir`, called `label`
    /// until the program sets a title, and of the pane type called
    /// `pane_type`, if it's its command.
    fn command_pane_called(
        self: &Rc<Self>,
        view: &str,
        dir: Option<String>,
        words: Vec<String>,
        label: &str,
        pane_type: Option<&str>,
    ) -> gtk::Widget {
        let other = self.other_terminal(view);
        let started = dir.clone();
        let leaf = match other {
            Some(other) => {
                let command = words.clone();
                let words: Vec<String> = other.words.into_iter().chain(other.exec).chain(words).collect();
                let leaf = app::new(&self.app_env(view), Kind::App, Some(&editor::command_line(&words)), dir);
                app::call(&leaf, label);
                // What keeps it is told, as it starts.
                panes::remember_command(&leaf, &command);
                if let Some(name) = pane_type {
                    panes::remember_type(&leaf, name);
                }
                app::run(&leaf, None);
                panes::set_kind(&leaf, Kind::Terminal);
                leaf
            }
            None => {
                let label = label.to_string();
                let program = terminal::Program {
                    kind: Kind::Terminal,
                    label,
                    words,
                    hold: false,
                    launch: None,
                    file: None,
                    pane_type: pane_type.map(String::from),
                    reconnects: None,
                };
                terminal::new_program(&self.terminal_env(view), program, dir)
            }
        };
        if let Some(name) = pane_type {
            panes::remember_type(&leaf, name);
        }
        panes::remember_directory(&leaf, started.as_deref().map(Path::new));
        leaf
    }

    /// An editor pane in `view` on the folder `dir`, else the workspace's
    /// source folder (see `editor`), and with `file`, on that, at `line`.
    /// An editor that runs in a terminal gets the built-in one, or the one
    /// the profile's preferences pick. With no editor installed, it's a
    /// launcher that says so.
    fn new_editor(
        self: &Rc<Self>,
        view: &str,
        dir: Option<String>,
        file: Option<&Path>,
        line: Option<u32>,
    ) -> gtk::Widget {
        let profile = self.view_profile_of(view);
        let folder = dir.or_else(|| self.source_folder(view));
        let file = file.and_then(|f| f.to_str());
        let chosen = editor::chosen(&profile.settings.borrow());
        let terminal = app::terminal_for(&profile.settings.borrow());
        // A Neovim's, for `insulr open editor --reuse` to send files to.
        let server = chosen.as_ref().filter(|c| c.editor == Editor::Neovim).and_then(|_| editor::server());
        let server = server.as_deref();
        let (leaf, words) = match chosen {
            None => {
                let leaf = app::new(&self.app_env(view), Kind::Editor, None, folder);
                app::show_note(&leaf, &NO_EDITOR.get());
                (leaf, Vec::new())
            }
            Some(chosen) if chosen.in_terminal && terminal.is_none() => {
                let words = editor::command_at(&chosen, folder.as_deref(), file, line, server, None);
                let editor = terminal::Program {
                    kind: Kind::Editor,
                    label: chosen.label(),
                    words: words.clone(),
                    hold: false,
                    launch: None,
                    file: file.map(PathBuf::from),
                    pane_type: None,
                    reconnects: None,
                };
                (terminal::new_program(&self.terminal_env(view), editor, folder), words)
            }
            // In another terminal, in a profile that keeps its panes: the
            // terminal runs what has insulrd run the editor.
            Some(chosen) if chosen.in_terminal && profile.settings.borrow().keep_panes => {
                let id = terminals::new_id();
                let words = editor::command_at(&chosen, folder.as_deref(), file, line, server, None);
                let editor = terminal::Program {
                    kind: Kind::Editor,
                    label: chosen.label(),
                    words: words.clone(),
                    hold: false,
                    launch: None,
                    file: file.map(PathBuf::from),
                    pane_type: None,
                    reconnects: None,
                };
                let kept = terminal::kept_command(&self.terminal_env(view), &id, Some(&editor), &Default::default());
                let other = terminal.into_iter().flat_map(|other| other.words.into_iter().chain(other.exec));
                let words: Vec<String> = other.chain(kept).chain(words).collect();
                let leaf = app::new(&self.app_env(view), Kind::Editor, Some(&editor::command_line(&words)), folder);
                app::keep(&leaf, &id, None);
                app::run(&leaf, None);
                (leaf, words)
            }
            Some(chosen) => {
                let words = editor::command_at(&chosen, folder.as_deref(), file, line, server, terminal.as_ref());
                let leaf = app::new(&self.app_env(view), Kind::Editor, Some(&editor::command_line(&words)), folder);
                app::run(&leaf, None);
                (leaf, words)
            }
        };
        self.mark_editor(&leaf, file.map(Path::new), &words);
        leaf
    }

    /// Gives the editor pane at `leaf` what's an editor pane's whatever it
    /// runs in: the file it was opened on, the socket a Neovim that `words`
    /// run listens on, and its menu's way to a viewer.
    fn mark_editor(&self, leaf: &gtk::Widget, file: Option<&Path>, words: &[String]) {
        if let Some(file) = file {
            EDITED.set(leaf, file.to_path_buf());
        }
        if let Some(server) = editor::server_in(words) {
            SERVER.set(leaf, server);
        }
        let menu = gio::Menu::new();
        menu.append(Some(&gettext("View in a Viewer")), Some("pane.edit-or-view"));
        panes::add_menu_section(leaf, &menu);
    }

    /// Switches the viewer at `leaf` to an editor on the file it shows, or
    /// the editor at `leaf` to a viewer on the file it edits, and back.
    fn toggle_edit_view(self: &Rc<Self>, leaf: &gtk::Widget) -> bool {
        match panes::kind_of(leaf) {
            Some(Kind::Viewer) => self.switch_kind(leaf, &NewPane::Kind(Kind::Editor)),
            Some(Kind::Editor) => self.switch_kind(leaf, &NewPane::Kind(Kind::Viewer)),
            _ => false,
        }
    }

    /// Changes the pane at `leaf` to `to`, one of the kinds or a local
    /// terminal, keeping it out of sight to change back to: to the pane it
    /// was changed from that's `to`, as it was left, when there is one. A
    /// new one starts where `leaf` is: an editor on the file a viewer
    /// shows, a viewer on the file an editor edits, and a viewer changed
    /// back to shows that file too.
    fn switch_kind(self: &Rc<Self>, leaf: &gtk::Widget, to: &NewPane) -> bool {
        let Some(view) = panes::view_of(leaf) else { return false };
        if self.changes_as(&view, leaf).as_ref() == Some(to) {
            return false;
        }
        let from = panes::kind_of(leaf);
        let edited = (from == Some(Kind::Editor)).then(|| edited_file(leaf)).flatten();
        let other = match panes::partner(leaf, |pane| self.changes_as(&view, pane).as_ref() == Some(to)) {
            Some(other) => {
                if let (NewPane::Kind(Kind::Viewer), Some(file)) = (to, &edited) {
                    viewer::open(&other, file);
                }
                other
            }
            None => {
                let shown = (from == Some(Kind::Viewer)).then(|| viewer::shown_path(leaf)).flatten();
                let other = match (to, shown) {
                    (NewPane::Kind(Kind::Editor), Some(path)) => {
                        let (dir, file) = match path.is_dir() {
                            true => (Some(path), None),
                            false => (path.parent().map(Path::to_owned), Some(path)),
                        };
                        self.new_editor(&view, dir.and_then(|d| d.to_str().map(String::from)), file.as_deref(), None)
                    }
                    (NewPane::Kind(Kind::Viewer), _) if edited.is_some() => {
                        self.new_viewer(&view, directory(leaf), edited.as_deref())
                    }
                    _ => self.new_pane_like(&view, to, leaf),
                };
                if let NewPane::Kind(kind) = to {
                    panes::set_kind(&other, *kind);
                }
                // What opened the pane opened what it changes to, and its
                // labels are for that.
                panes::set_opener(&other, panes::opener(leaf).as_deref());
                panes::set_labels(&other, panes::labels(leaf));
                other
            }
        };
        panes::switch_to(leaf, &other);
        self.retitle_tab(&other);
        true
    }

    /// What changing panes to other kinds and back takes `pane`, in `view`,
    /// for: a local terminal, in a workspace whose terminals connect
    /// somewhere, else its kind.
    fn changes_as(&self, view: &str, pane: &gtk::Widget) -> Option<NewPane> {
        let kind = panes::kind_of(pane)?;
        // There, a terminal pane that's a connection pane is one of the
        // workspace's own terminals.
        let local = kind == Kind::Terminal
            && pane.widget_name() != Kind::Connection.name()
            && self.terminal_connection(view).is_some();
        Some(if local { NewPane::Local } else { NewPane::Kind(kind) })
    }

    /// What a pane in `view` can change to: each kind, and in a workspace
    /// whose terminals connect somewhere, a local terminal.
    fn changes_in(&self, view: &str) -> Vec<NewPane> {
        let local = self.terminal_connection(view).is_some().then_some(NewPane::Local);
        Kind::ALL.into_iter().map(NewPane::Kind).chain(local).collect()
    }

    /// What `leaf`, in `view`, was changed from last, to change it back to:
    /// the pane behind it used last, of those it isn't.
    fn last_change(&self, view: &str, leaf: &gtk::Widget) -> Option<NewPane> {
        let now = self.changes_as(view, leaf);
        panes::behind(leaf).iter().filter_map(|pane| self.changes_as(view, pane)).find(|was| Some(was) != now.as_ref())
    }

    /// Sends the browser of the workspace `view` through the machine its
    /// terminals connect to, when the connection's source says how to
    /// tunnel there and its profile doesn't say otherwise (see `tunnel`),
    /// starting its tunnel `again` or only when it isn't running. False
    /// when it's to go straight out.
    fn route_browser(&self, view: &str, again: bool) -> bool {
        let profile = self.view_profile_of(view);
        if is_host(view) || !profile.settings.borrow().browse_through_connection {
            return false;
        }
        let Some(launch) = self.terminal_connection(view) else { return false };
        let Some(template) = connection::tunnel_command(&profile.id, &launch) else { return false };
        let session = profile.sessions.get(view, &crate::browser_profiles::BrowserProfile::Isolated);
        let shared = self.shared.clone();
        let workspace = view.to_string();
        // Pages that failed while it started load again.
        let settled = move || {
            for app in Shared::get().windows() {
                let roots: Vec<gtk::Widget> = match app.views.borrow().get(&workspace) {
                    Some(v) => (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i).child()).collect(),
                    None => continue,
                };
                roots.iter().flat_map(panes::every).for_each(|leaf| browser::retry_failed(&leaf));
            }
        };
        let toast = Rc::new(move |message: &str| shared.toast(message));
        crate::tunnel::route(&session, view, &template, again, settled, toast);
        true
    }

    /// What the terminal panes of the workspace `view` is run in place of a
    /// shell on this computer, when its settings give a connection.
    fn terminal_connection(&self, view: &str) -> Option<connection::Launch> {
        let status = self.status.borrow();
        status.workspaces.iter().find(|w| w.name == view)?.connection.clone()
    }

    /// The source folder of the workspace `view` is, when it's there.
    fn source_folder(&self, view: &str) -> Option<String> {
        let status = self.status.borrow();
        let workspace = status.workspaces.iter().find(|w| w.name == view)?;
        workspace.directory.as_ref().filter(|s| s.is_dir()).and_then(|s| s.to_str()).map(String::from)
    }

    fn terminal_env(self: &Rc<Self>, view: &str) -> terminal::Env {
        let (shared, opener, toaster) = (self.shared.clone(), self.shared.clone(), self.shared.clone());
        let (browsing, lining) = (self.shared.clone(), self.shared.clone());
        let shown = view.to_string();
        let (marker, marked) = (self.shared.clone(), view.to_string());
        terminal::Env {
            view: view.to_string(),
            workspace: (!is_host(view)).then(|| view.to_string()),
            host: self.host(),
            shared: self.view_profile_of(view).terminals.clone(),
            status: self.status.clone(),
            on_output: Rc::new(move |leaf| {
                if let Some(this) = shared.app_of(leaf) {
                    this.on_output(&shown, leaf);
                }
            }),
            is_marked: Rc::new(move |leaf| marker.app_of(leaf).is_some_and(|this| this.is_marked(&marked, leaf))),
            view_file: Rc::new(move |leaf, path| {
                if let Some(this) = opener.app_of(leaf) {
                    this.view_file(leaf, path);
                }
            }),
            open_url: Rc::new(move |leaf, url| {
                if let Some(this) = browsing.app_of(leaf) {
                    this.open_url_beside(leaf, url, true);
                }
            }),
            open_line: Rc::new(move |leaf, path, line| {
                if let Some(this) = lining.app_of(leaf) {
                    this.show_line(leaf, path, line);
                }
            }),
            toast: Rc::new(move |message: &str| toaster.toast(message)),
        }
    }

    /// A pane in `view`: a workspace's name, or a profile's `host_key`.
    fn new_pane(self: &Rc<Self>, view: &str, kind: Kind, url: Option<&str>) -> gtk::Widget {
        let profile = self.view_profile_of(view);
        match kind {
            Kind::Terminal => self.new_terminal(view, None),
            Kind::Browser if let Some(program) = browser_program(&profile) => {
                let leaf = app::new(&self.app_env(view), Kind::App, Some(&program), None);
                app::run(&leaf, url);
                panes::set_kind(&leaf, Kind::Browser);
                leaf
            }
            Kind::Browser => {
                self.route_browser(view, false);
                let shared = self.shared.clone();
                let windows = self.shared.clone();
                let env = browser::Env {
                    workspace: if is_host(view) { HOST.to_string() } else { view.to_string() },
                    sessions: profile.sessions.clone(),
                    settings: profile.settings.clone(),
                    listeners: self.shared.listeners.clone(),
                    host: self.host(),
                    toast: Rc::new(move |message: &str| shared.toast(message)),
                    open_pane: Rc::new(move |leaf, pane, place, select, stacked| {
                        if let Some(app) = windows.app_of(leaf) {
                            app.tab_for_pane(leaf, pane, place, select, stacked);
                        }
                    }),
                };
                browser::new(&env, url)
            }
            Kind::App => app::new(&self.app_env(view), Kind::App, None, None),
            Kind::Viewer => self.new_viewer(view, None, None),
            Kind::Editor => self.new_editor(view, None, None, None),
            Kind::Connection => self.new_connection(view, None, None, false),
        }
    }

    /// A viewer in `view` offering the files in `dir`, else those in the
    /// workspace's source folder; with `file`, showing it.
    fn new_viewer(self: &Rc<Self>, view: &str, dir: Option<String>, file: Option<&Path>) -> gtk::Widget {
        if let Some(pane) = file.and_then(|file| self.custom_viewer(view, file)) {
            return pane;
        }
        // In the window used last, where the link or button was clicked.
        let (opener, toaster, shown) = (self.shared.clone(), self.shared.clone(), view.to_string());
        let custom = self.shared.clone();
        let env = viewer::Env {
            workspace: (!is_host(view)).then(|| view.to_string()),
            host: self.host(),
            status: self.status.clone(),
            settings: self.view_profile_of(view).settings.clone(),
            open_url: Rc::new(move |url: &str| {
                if let Some(this) = opener.last() {
                    this.open_url(&shown, url);
                }
            }),
            toast: Rc::new(move |message: &str| toaster.toast(message)),
            open_custom: Rc::new(move |leaf: &gtk::Widget, path: &Path, replace: bool| {
                let Some(this) = custom.app_of(leaf) else { return false };
                let Some(pane) = panes::view_of(leaf).and_then(|view| this.custom_viewer(&view, path)) else {
                    return false;
                };
                if replace {
                    panes::replace(leaf, &pane);
                } else {
                    panes::split(leaf, &pane, Direction::Right);
                }
                glib::idle_add_local_once(move || panes::focus(&pane));
                true
            }),
        };
        let leaf = viewer::new(&env, dir, file);
        if let Some(view) = panes::find::<webkit::WebView>(&leaf) {
            usage::follow_web_process(&view);
        }
        leaf
    }

    /// A pane in `view` showing `path` with the viewer the profile's
    /// preferences give for Other, when it takes that file: in an
    /// application pane, or in a terminal, the built-in one or the one the
    /// preferences pick.
    fn custom_viewer(self: &Rc<Self>, view: &str, path: &Path) -> Option<gtk::Widget> {
        let profile = self.view_profile_of(view);
        let (mut words, in_terminal, terminal) = {
            let settings = profile.settings.borrow();
            if !settings.custom_viewer_takes(path) {
                return None;
            }
            let words = app::installed_words(&settings.custom_viewer)?;
            (words, settings.custom_viewer_in_terminal, app::terminal_for(&settings))
        };
        let label = words[0].rsplit('/').next().unwrap_or(&words[0]).to_string();
        words.push(path.display().to_string());
        let dir = path.parent().and_then(|p| p.to_str()).map(String::from);
        if in_terminal && terminal.is_none() {
            let viewer = terminal::Program {
                kind: Kind::Editor,
                label,
                words,
                hold: true,
                launch: None,
                file: None,
                pane_type: None,
                reconnects: None,
            };
            return Some(terminal::new_program(&self.terminal_env(view), viewer, dir));
        }
        let words = match terminal.filter(|_| in_terminal) {
            Some(terminal) => terminal.words.into_iter().chain(terminal.exec).chain(words).collect(),
            None => words,
        };
        let leaf = app::new(&self.app_env(view), Kind::App, Some(&editor::command_line(&words)), dir);
        app::run(&leaf, None);
        Some(leaf)
    }

    /// Shows the file at `path`, which the terminal at `leaf` linked to: in
    /// a viewer of its tab, else in a new one beside it.
    fn view_file(self: &Rc<Self>, leaf: &gtk::Widget, path: &Path) -> Option<gtk::Widget> {
        self.view_file_at(leaf, path, None)
    }

    /// `view_file`, at `line` of the file when that's given. Gives the
    /// viewer.
    fn view_file_at(self: &Rc<Self>, leaf: &gtk::Widget, path: &Path, line: Option<u32>) -> Option<gtk::Widget> {
        let root = panes::holder_of(leaf)?;
        self.tour.happened(tour::VIEWER);
        // The viewer for Other opens beside it, rather than in place of the
        // tab's viewer.
        let custom =
            self.view_profile_of(&panes::view_of(leaf).unwrap_or_default()).settings.borrow().custom_viewer_takes(path);
        // One behind another pane comes forward with it.
        let shown = panes::every(&root).into_iter().filter(|_| !custom).find(|l| viewer::open_at(l, path, line));
        let pane = match shown {
            Some(pane) => pane,
            None => {
                let view = panes::view_of(leaf)?;
                let pane = match line {
                    Some(_) => {
                        let dir = path.parent().and_then(|d| d.to_str()).map(String::from);
                        let pane = self.new_viewer(&view, dir, None);
                        viewer::open_at(&pane, path, line);
                        pane
                    }
                    None => self.new_viewer(&view, None, Some(path)),
                };
                panes::split(leaf, &pane, Direction::Right);
                pane
            }
        };
        panes::focus_new_soon(&pane);
        Some(pane)
    }

    /// Shows line `line` of the file at `path`, which a link in the pane at
    /// `leaf` names: in an editor pane of its tab that takes files (see
    /// `opening::hand_file`), else in a viewer there, as other files a
    /// link names show.
    fn show_line(self: &Rc<Self>, leaf: &gtk::Widget, path: &Path, line: u32) {
        let Some(root) = panes::holder_of(leaf) else { return };
        let editor = panes::every(&root)
            .into_iter()
            .filter(|l| panes::kind_of(l) == Some(Kind::Editor))
            .find(|l| opening::hand_file(l, path, Some(line)));
        match editor {
            Some(pane) => self.show_pane(&pane),
            None => {
                self.view_file_at(leaf, path, Some(line));
            }
        }
    }

    fn app_env(self: &Rc<Self>, view: &str) -> app::Env {
        let profile = self.view_profile_of(view);
        let (shared, opener, marker) = (self.shared.clone(), self.shared.clone(), self.shared.clone());
        let marked = view.to_string();
        app::Env {
            workspace: (!is_host(view)).then(|| view.to_string()),
            profile: profile.id.clone(),
            host: self.host(),
            status: self.status.clone(),
            settings: profile.settings.clone(),
            open: Rc::new(move |leaf, command, elsewhere| {
                if let Some(this) = opener.app_of(leaf) {
                    this.open_program(leaf, command, elsewhere);
                }
            }),
            on_output: Rc::new(move |leaf| {
                if let Some(this) = marker.app_of(leaf) {
                    this.on_output(&marked, leaf);
                }
            }),
            toast: Rc::new(move |message: &str| shared.toast(message)),
        }
    }

    /// The profile `view` belongs to; the one shown when that isn't known.
    fn view_profile_of(&self, view: &str) -> Rc<Profile> {
        self.profile(&self.view_profile(view).unwrap_or_else(|| self.profile_id()))
    }

    fn add_tab(&self, workspace: &str, leaf: &gtk::Widget) {
        self.add_tab_at(workspace, leaf, Place::End);
    }

    fn add_tab_at(&self, workspace: &str, leaf: &gtk::Widget, place: Place) {
        self.add_tab_of(workspace, leaf, leaf, place, false);
    }

    /// A tab in `workspace` holding `panes`: a pane, or several laid out,
    /// of which `leaf` names it. A new tab is shown, with `leaf` focused;
    /// one put `back` as it was isn't, and is laid out as it was.
    fn add_tab_of(
        &self,
        workspace: &str,
        panes: &gtk::Widget,
        leaf: &gtk::Widget,
        place: Place,
        back: bool,
    ) -> adw::TabPage {
        let views = self.views.borrow();
        let view = &views[workspace];
        let root = panes::new_root(panes);
        panes::set_view(&root, workspace);
        crate::events::watch_tab(&root, workspace);
        root.connect_css_classes_notify(marks::show_tab_indicator);
        // The mixed list puts it where its view's tree does.
        let near = match place {
            Place::ChildOf(i) => Some((view.tabs.nth_page(i as i32), true)),
            Place::SiblingOf(i) => Some((view.tabs.nth_page(i as i32), false)),
            Place::End => None,
        };
        let page = view.tree.insert(&root, place);
        if let Some((near, child)) = near {
            self.mixed.place(&page, &near, child);
        }
        // In the window, whose widths its column takes.
        if !back {
            self.arrange_new(root.upcast_ref());
        }
        tabtitle::set(&page, panes::title(leaf));
        if back {
            return page;
        }
        self.tour.happened("tab");
        if !panes::keeps_focus() {
            view.tabs.set_selected_page(&page);
        }
        panes::focus_new_soon(leaf);
        page
    }

    /// A new tab with a pane of `kind`. A viewer offers the files where the
    /// active pane is.
    /// A tab at the end with a new pane of `made`.
    fn new_tab_of(self: &Rc<Self>, made: &NewPane) -> bool {
        if let NewPane::Kind(kind) = made {
            return self.new_tab(*kind);
        }
        let Some(workspace) = self.current_view() else { return false };
        let leaf = self.new_pane_as(&workspace, made);
        self.add_tab(&workspace, &leaf);
        self.name_new_tab();
        true
    }

    fn new_tab(self: &Rc<Self>, kind: Kind) -> bool {
        let Some(workspace) = self.current_view() else { return false };
        let leaf = match (kind, self.active_leaf()) {
            (Kind::Viewer, Some(active)) => self.split_pane(&workspace, kind, &active),
            _ => self.new_pane(&workspace, kind, None),
        };
        self.add_tab(&workspace, &leaf);
        self.name_new_tab();
        true
    }

    /// Asks for the name of the tab just opened, when the window's layout
    /// says to, once its row or tab is in place to point at. The tab's
    /// pane takes the focus in an idle callback (see `add_tab_of`), and a
    /// timeout outranks that, so the prompt waits for an idle callback of
    /// its own, after that one: else, with the window slow to draw the new
    /// tab, the pane would take the focus from the prompt. While the keys
    /// for new tabs are still held, more may follow, and the prompt would
    /// take those keys: it waits for them to be let go, and asks only the
    /// last tab's name (see `end_tab_chord`).
    fn name_new_tab(self: &Rc<Self>) {
        if !self.window_layout.borrow().name_new_tabs {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            glib::idle_add_local_once(move || {
                let Some(this) = weak.upgrade() else { return };
                if this.tab_chord.borrow().is_some() {
                    this.name_after_chord.set(true);
                } else {
                    this.rename_selected_tab();
                }
            });
        });
    }

    /// The keys for a new tab, pressed while a tab's name is asked for:
    /// they make a new tab, as they would anywhere else, rather than reach
    /// the prompt. False for any other key.
    pub fn new_tab_key(self: &Rc<Self>, event: &gdk::Event, key: gdk::Key) -> bool {
        let opens = |id: &str| {
            let shortcut = shortcuts::find(id)?;
            let accels = shortcuts::accels(shortcut);
            let index = accels.iter().position(|accel| {
                let trigger = gtk::ShortcutTrigger::parse_string(accel);
                trigger.is_some_and(|trigger| trigger.trigger(event, false) != gdk::KeyMatch::None)
            })?;
            Some((shortcut, index))
        };
        let Some((shortcut, index)) = [NEW_TAB, NEW_CHILD_TAB, NEW_SIBLING_TAB].into_iter().find_map(opens) else {
            return false;
        };
        if self.tab_chord.borrow().is_some() {
            self.tab_chord_key(key);
            return true;
        }
        self.run_shortcut(shortcut, index)
    }

    /// A tab with a pane of `kind`: at the end, or under or beside `page`.
    /// Under or beside it, a terminal, viewer or editor starts where
    /// `page`'s active pane is, as a split of that pane would.
    fn new_tab_at(self: &Rc<Self>, kind: Kind, place: TabPlace, page: Option<&adw::TabPage>) -> bool {
        self.new_tab_as(&NewPane::Kind(kind), place, page)
    }

    /// A tab with a new pane of `made`, as `new_tab_at` makes them.
    fn new_tab_as(self: &Rc<Self>, made: &NewPane, place: TabPlace, page: Option<&adw::TabPage>) -> bool {
        if place == TabPlace::Peek {
            return self.peek_new_pane(made);
        }
        let Some(page) = page.filter(|_| place != TabPlace::End) else { return self.new_tab_of(made) };
        let Some(workspace) = self.current_view() else { return false };
        let place = {
            let views = self.views.borrow();
            let Some(view) = views.get(&workspace) else { return false };
            if place == TabPlace::Child { view.tree.child_of(page) } else { view.tree.sibling_of(page) }
        };
        let leaf = match active_of(&page.child()) {
            Some(active) => self.new_pane_like(&workspace, made, &active),
            None => self.new_pane_as(&workspace, made),
        };
        self.add_tab_at(&workspace, &leaf, place);
        self.name_new_tab();
        true
    }

    /// Opens a new pane of `made` in a peek over the window, made as a
    /// split of the pane in use would be, in its directory (see
    /// `peek::Fresh`).
    fn peek_new_pane(self: &Rc<Self>, made: &NewPane) -> bool {
        let from = self.active_leaf();
        let Some(view) = from.as_ref().and_then(panes::view_of).or_else(|| self.current_view()) else { return false };
        let leaf = match &from {
            Some(from) => self.new_pane_like(&view, made, from),
            None => self.new_pane_as(&view, made),
        };
        self.peek_new(&leaf, from.as_ref(), &view);
        true
    }

    /// Moves `leaf` into tab `to`, beside that tab's active pane, or with
    /// `None` into a new tab under its own. `to` can be in another window
    /// than `leaf`, but not in another view: a pane runs in its workspace.
    /// A tab left without panes closes.
    pub fn move_to_tab(self: &Rc<Self>, leaf: &gtk::Widget, to: Option<&adw::TabPage>) -> bool {
        self.move_to_tab_with(leaf, to, false)
    }

    /// Moves `leaf` as `move_to_tab` does: with `whole`, with the others of
    /// its stack, which stay a stack there.
    fn move_to_tab_with(self: &Rc<Self>, leaf: &gtk::Widget, to: Option<&adw::TabPage>, whole: bool) -> bool {
        let Some(root) = panes::root_of(leaf) else { return false };
        // The stack an arrangement made of its panes isn't one to move
        // whole.
        let whole = whole && !panes::in_own_stack(leaf);
        // What moves: the pane, or its stack, with the pane in front named.
        let (moved, leaf) = match whole {
            true => (panes::place_of(leaf), &panes::front_of(leaf)),
            false => (leaf.clone(), leaf),
        };
        let (Some(workspace), Some((tabs, from))) = (panes::view_of(leaf), page_of_root(&root)) else {
            return false;
        };
        let into = match to {
            Some(page) => panes::view_of(&page.child()),
            None => self.views.borrow().contains_key(&workspace).then(|| workspace.clone()),
        };
        if into.as_ref() != Some(&workspace) {
            return false;
        }
        let target = to.map(|page| {
            let leaves = panes::leaves(&page.child());
            leaves.iter().find(|l| l.has_css_class("active")).or(leaves.first()).cloned()
        });
        let alone = match whole {
            true => panes::leaves(&root).len() == 1,
            false => panes::every(&root).len() == 1,
        };
        match &target {
            // Its own tab, or an empty one.
            Some(None) => return false,
            Some(Some(_)) if to == Some(&from) => return false,
            None if alone => return false,
            _ => {}
        }
        let place = self.views.borrow().get(&workspace).filter(|v| v.tabs == tabs).map(|v| v.tree.child_of(&from));
        if !panes::remove(&moved) && !panes::take_out(&moved) {
            return false;
        }
        match (target.flatten(), to) {
            (Some(target), Some(page)) => {
                if let Some((into, _)) = page_of_root(&page.child()) {
                    into.set_selected_page(page);
                }
                panes::split(&target, &moved, Direction::Right);
                panes::mark_active(leaf);
                self.retitle_tab(leaf);
            }
            _ => {
                self.add_tab_of(&workspace, &moved, leaf, place.unwrap_or(Place::End), false);
            }
        }
        if alone {
            tabs.close_page(&from);
        } else if let Some(first) = panes::leaves(&root).first() {
            self.retitle_tab(first);
        }
        true
    }

    /// Splits the active pane on its `dir` side, with what a split makes
    /// unless a kind is picked.
    fn split_active_default(self: &Rc<Self>, dir: Direction) {
        let Some(leaf) = self.active_leaf() else { return };
        let Some(view) = panes::view_of(&leaf) else { return };
        self.tour.happened("split");
        let new = self.default_split(&view, &leaf);
        panes::split(&leaf, &new, dir);
    }

    /// What a split of `leaf` makes unless a kind is picked: a terminal,
    /// or another pane like `leaf` where Preferences say (see `alike_of`).
    fn default_split(self: &Rc<Self>, view: &str, leaf: &gtk::Widget) -> gtk::Widget {
        match alike_of(leaf) {
            Some(Alike::Typed(typed)) => self.typed_pane(view, &typed, directory(leaf)),
            Some(Alike::Kind(kind)) => self.pane_alike(view, kind, leaf),
            None => self.new_pane_like(view, &NewPane::Kind(SPLIT_KINDS[0]), leaf),
        }
    }

    /// Another pane of `kind` like `leaf`: a connection pane connected to
    /// the connection `leaf` is, a browser at its page, a viewer showing
    /// its file, an application pane running its program, and otherwise
    /// one that starts where it is (see `pane_like`).
    fn pane_alike(self: &Rc<Self>, view: &str, kind: Kind, leaf: &gtk::Widget) -> gtk::Widget {
        match kind {
            Kind::Connection if let Some(launch) = connection::running(leaf) => {
                let env = self.connection_env(view);
                connection::new_beside(&env, directory(leaf), Some(launch), true, connection::far_from(leaf))
            }
            Kind::Browser => self.new_pane(view, kind, browser::uri(leaf).as_deref()),
            Kind::Viewer => self.new_viewer(view, directory(leaf), viewer::shown_path(leaf).as_deref()),
            Kind::App if let Some(command) = app::command(leaf).filter(|c| !c.trim().is_empty()) => {
                let pane = app::new(&self.app_env(view), Kind::App, Some(&command), app::start_dir(leaf));
                app::set_there(&pane, app::there(leaf));
                app::run(&pane, None);
                pane
            }
            _ => self.pane_like(view, kind, leaf),
        }
    }

    /// Puts `pane`, a new pane, in a new tab of `leaf`'s workspace: under
    /// `leaf`'s tab or beside it, as `place` says, or last. With `stacked`,
    /// it's stacked on `leaf` instead, its tab under `leaf`'s or beside it
    /// the same way. Shown unless `select` is false.
    fn tab_for_pane(&self, leaf: &gtk::Widget, pane: &gtk::Widget, place: Place, select: bool, stacked: bool) {
        if stacked {
            match (place, select) {
                (Place::ChildOf(_), _) => panes::stack_under(leaf, pane, select),
                (_, true) => panes::stack(leaf, pane),
                (_, false) => panes::stack_behind(leaf, pane),
            }
            return;
        }
        let Some(workspace) = panes::view_of(leaf) else { return };
        let place = {
            let views = self.views.borrow();
            let page = panes::root_of(leaf).and_then(|root| page_of_root(&root)).map(|(_, page)| page);
            match (place, page, views.get(&workspace)) {
                (Place::ChildOf(_), Some(page), Some(view)) => view.tree.child_of(&page),
                (Place::SiblingOf(_), Some(page), Some(view)) => view.tree.sibling_of(&page),
                _ => Place::End,
            }
        };
        let page = self.add_tab_of(&workspace, pane, pane, place, !select);
        if !select {
            self.arrange_new(&page.child());
        }
    }

    /// Closes a pane, asking first while it's running something. Given a
    /// tab's root, which has no panes left, closes that tab.
    fn close_pane(self: &Rc<Self>, leaf: &gtk::Widget) {
        self.close_panes(std::slice::from_ref(leaf));
    }

    /// Closes the pane `leaf`, whose program has ended. What asks about
    /// closing it, or the tab it's all of, has nothing to ask any more, and
    /// would keep it there.
    fn close_ended(self: &Rc<Self>, leaf: &gtk::Widget) {
        asking::withdraw(&closing_panes(std::slice::from_ref(leaf)));
        if let Some((_, page)) = panes::root_of(leaf).and_then(|root| page_of_root(&root))
            && panes::every(&page.child()) == [leaf.clone()]
        {
            asking::withdraw(&closing_tab(&page));
        }
        if !closing::hold(leaf) {
            self.close_pane(leaf);
        }
    }

    /// Closes panes of one tab or peek, such as those of a stack, asking
    /// first while any of them is running something. When they're all the tab
    /// has, the tab closes with them, and the peeks hidden from it belong to
    /// the tab shown in its place, which shows the last of them.
    fn close_panes(self: &Rc<Self>, leaves: &[gtk::Widget]) {
        self.close_panes_for(None, leaves);
    }

    /// `close_panes`, for the program that runs in the pane `asker`, which
    /// isn't asked about.
    fn close_panes_for(self: &Rc<Self>, asker: Option<&gtk::Widget>, leaves: &[gtk::Widget]) {
        let Some(first) = leaves.first() else { return };
        let about = closing_panes(leaves);
        if asking::again(&about) {
            return;
        }
        let tab = panes::root_of(first).and_then(|root| Some((panes::view_of(first)?, page_of_root(&root)?.1)));
        let (mut running, again): (_, &[_]) = match tab {
            Some((view, page)) => (running(&view, BusyIn::Tab(page), Some(leaves)), &["close-pane"]),
            None => (self.running_in_peeks(Some(leaves)), &["close-pane", PEEK_CLOSE]),
        };
        running.retain(|busy| asker.is_none_or(|asker| busy.id != panes::id(asker)));
        let agreed = closing::still_open(leaves);
        if running.is_empty() {
            self.close_after_programs(leaves, agreed);
            return;
        }
        let what = if leaves.len() > 1 { Closing::Stack } else { Closing::Pane };
        let (this, leaves) = (Rc::downgrade(self), leaves.iter().map(|l| l.downgrade()).collect::<Vec<_>>());
        let over = self.window_with(first);
        self.confirm_close(&over, what, &about, &running, &[], again, move |close| {
            let Some(this) = this.upgrade().filter(|_| close) else { return };
            this.close_after_programs(&leaves.iter().filter_map(|l| l.upgrade()).collect::<Vec<_>>(), agreed);
        });
    }

    /// Closes panes of one tab or peek once the programs in them have closed
    /// their windows (see `closing`), but for those of `agreed`, which end.
    fn close_after_programs(self: &Rc<Self>, leaves: &[gtk::Widget], agreed: closing::Panes) {
        if closing::to_ask(leaves, &agreed).is_empty() {
            self.close_panes_unasked(leaves);
            return;
        }
        let open = still_there(leaves);
        let ending = open.clone();
        closing::after(
            move || ending().into_iter().map(|(_, leaf)| leaf).collect(),
            agreed,
            move || {
                let open = open();
                let Some((app, _)) = open.first().cloned() else { return };
                let leaves: Vec<_> =
                    open.into_iter().filter(|(at, _)| Rc::ptr_eq(at, &app)).map(|(_, leaf)| leaf).collect();
                app.close_panes_unasked(&leaves);
            },
        );
    }

    /// Closes panes of one tab or peek without asking, as `close_panes` does
    /// once it's answered.
    pub(super) fn close_panes_unasked(self: &Rc<Self>, leaves: &[gtk::Widget]) {
        closing::instead(leaves);
        let hidden = self.hidden_of_emptied(leaves);
        self.close_panes_now(leaves);
        self.show_hidden_soon(hidden);
    }

    /// When `leaves` are all their tab has, so that it closes with them:
    /// the holders of the peeks hidden from it, and its view.
    fn hidden_of_emptied(&self, leaves: &[gtk::Widget]) -> Option<(Vec<gtk::Widget>, String)> {
        let first = leaves.first()?;
        let root = panes::root_of(first)?;
        let (_, page) = page_of_root(&root)?;
        let emptied = panes::every(&root).iter().all(|leaf| leaves.contains(leaf));
        emptied.then(|| Some((self.hidden_panes(&page), panes::view_of(first)?))).flatten()
    }

    /// Once the tab they were hidden from has gone, and another is shown,
    /// hands on the peeks `hidden` (their holders, and the view of that
    /// tab) to it, as `hand_on_hidden` does.
    fn show_hidden_soon(self: &Rc<Self>, hidden: Option<(Vec<gtk::Widget>, String)>) {
        let Some((hidden, view)) = hidden.filter(|(hidden, _)| !hidden.is_empty()) else { return };
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(this) = weak.upgrade() {
                this.hand_on_hidden(&hidden, &view);
            }
        });
    }

    /// Closes the panes a terminal opened, `opened`, each with the window
    /// it's in, which can be in any tab of any window. It asks first, over
    /// the window in use and once for them all, while any of them runs
    /// something. The peeks hidden from a tab they leave empty go to the
    /// tab shown in its place, as `close_panes` has them.
    fn close_opened(self: &Rc<Self>, opened: Vec<(Rc<App>, gtk::Widget)>) {
        if opened.is_empty() {
            return;
        }
        let leaves: Vec<gtk::Widget> = opened.iter().map(|(_, leaf)| leaf.clone()).collect();
        let about = closing_panes(&leaves);
        if asking::again(&about) {
            return;
        }
        let mut busy: Vec<Busy> =
            self.shared.windows().iter().flat_map(|app| app.running_in_peeks(Some(&leaves))).collect();
        let mut hidden: Vec<(std::rc::Weak<App>, Vec<gtk::Widget>, String)> = Vec::new();
        let mut roots: Vec<gtk::Widget> = Vec::new();
        for (app, leaf) in &opened {
            let Some(root) = panes::root_of(leaf).filter(|root| !roots.contains(root)) else { continue };
            roots.push(root.clone());
            let (Some(view), Some((_, page))) = (panes::view_of(leaf), page_of_root(&root)) else { continue };
            busy.extend(running(&view, BusyIn::Tab(page.clone()), Some(&leaves)));
            // Its tab closes with them.
            if panes::every(&root).iter().all(|leaf| leaves.contains(leaf)) {
                hidden.push((Rc::downgrade(app), app.hidden_panes(&page), view));
            }
        }
        let close = move |opened: &[(Rc<App>, gtk::Widget)]| {
            close_now_anywhere(opened);
            for (app, hidden, view) in hidden {
                if let Some(app) = app.upgrade() {
                    app.show_hidden_soon(Some((hidden, view)));
                }
            }
        };
        let agreed = closing::still_open(&leaves);
        let open = still_there(&leaves);
        let ending = open.clone();
        let ending = move || ending().into_iter().map(|(_, leaf)| leaf).collect();
        let close = move || close(&open());
        // Held on to, a pane that closes would go on.
        drop(leaves);
        if busy.is_empty() {
            drop(opened);
            closing::after(ending, agreed, close);
            return;
        }
        // Each view's tabs together, for the tree that lists them.
        busy.sort_by(|a, b| a.view.cmp(&b.view));
        self.confirm_close(&self.window_in_use(), Closing::Panes, &about, &busy, &[], &[], move |answer| {
            if answer {
                closing::after(ending, agreed, close);
            }
        });
    }

    /// Closes panes without asking, those behind others first.
    fn close_panes_now(self: &Rc<Self>, leaves: &[gtk::Widget]) {
        let (front, behind): (Vec<_>, Vec<_>) = leaves.iter().partition(|l| panes::front_of(l) == **l);
        for leaf in behind.into_iter().chain(front) {
            self.close_pane_now(leaf);
        }
    }

    fn close_pane_now(self: &Rc<Self>, leaf: &gtk::Widget) {
        if self.close_peek_pane(leaf) {
            return;
        }
        let root = panes::root_of(leaf);
        if panes::remove(leaf) {
            if let Some(next) = root.as_ref().and_then(|r| panes::leaves(r).into_iter().next()) {
                self.retitle_tab(&next);
            }
            return;
        }
        if let Some((tabs, page)) = root.and_then(|r| page_of_root(&r)) {
            close_tab_now(&tabs, &page);
        }
    }

    /// Closes the window once `tabs`, emptied, leaves no view with a pane.
    /// A view going with its workspace doesn't count, and the check waits
    /// for a pane on its way to another tab to arrive, and a tab dragged
    /// out of the window to land, which can be back here.
    fn close_when_empty(self: &Rc<Self>, tabs: &adw::TabView) {
        if !self.views.borrow().values().any(|v| &v.tabs == tabs) {
            return;
        }
        self.close_if_empty();
    }

    /// Closes the window, as `close_when_empty` does, if no view has a
    /// pane and no peek is open or hidden: those keep it open, and close
    /// it as they go.
    fn close_if_empty(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            after_tab_drag(move || {
                let Some(this) = weak.upgrade() else { return };
                let empty = this.views.borrow().values().all(|v| v.tabs.n_pages() == 0);
                // A dialog up over it would go with it, and what a person
                // has filled in there.
                let asks = this.window.visible_dialog().is_some();
                if this.window.is_visible() && empty && !this.has_peeks() && !asks {
                    this.window.close();
                }
            });
        });
    }

    /// Asks before closing the window, a tab, a pane or a stack, or panes
    /// a terminal opened (`what`) while terminals in it are `running`
    /// something, listing them the same way for each, or while the peeks
    /// `hidden` from its tab, by their titles, would end with it; `done`
    /// gets the answer. Given the shortcuts that ask it, their keys close
    /// it too, once those that asked have been let go of, and so does
    /// Enter, for closing one pane after another. It asks over the window
    /// `over`, which has what closes, and shows that window if it was asked
    /// from this one.
    #[allow(clippy::too_many_arguments)]
    fn confirm_close(
        &self,
        over: &gtk::Window,
        what: Closing,
        about: &str,
        running: &[Busy],
        hidden: &[Said],
        again: &'static [&'static str],
        done: impl FnOnce(bool) + 'static,
    ) {
        let mut body = what.body(!running.is_empty(), !hidden.is_empty());
        if running.iter().any(|busy| busy.open) {
            body = body.then(unsaved());
        }
        let dialog = asking::alert(what.heading(), body, &[("cancel", said!("Cancel")), ("close", what.close())]);
        let listed = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        if !running.is_empty() {
            listed.append(&self.busy_tree(running));
        }
        if !hidden.is_empty() {
            let peeks = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .css_classes(["card", "busy-tree"])
                .build();
            let heading =
                gtk::Label::builder().label(gettext("Hidden peeks")).xalign(0.0).css_classes(["heading"]).build();
            peeks.append(&heading);
            for title in hidden {
                let row = gtk::Box::builder().spacing(8).build();
                row.append(&gtk::Image::from_icon_name("view-reveal-symbolic"));
                row.append(
                    &gtk::Label::builder()
                        .label(&title.shown)
                        .xalign(0.0)
                        .ellipsize(gtk::pango::EllipsizeMode::End)
                        .build(),
                );
                peeks.append(&row);
            }
            listed.append(&peeks);
        }
        dialog.set_extra_child(Some(&listed));
        dialog.set_prefer_wide_layout(true);
        dialog.set_response_appearance("close", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some(if again.is_empty() { "cancel" } else { "close" }));
        dialog.set_close_response("cancel");
        shortcuts::spend_key();
        if !again.is_empty() {
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            keys.connect_key_pressed(move |keys, key, _, state| {
                if !again.iter().any(|id| shortcuts::pressed(id, key, state)) {
                    return glib::Propagation::Proceed;
                }
                // Not for what's behind it, held down.
                shortcuts::spend_key();
                // As a click of its button: the dialog has no other way to
                // give a response.
                let dialog = keys.widget().and_downcast::<adw::AlertDialog>();
                let button = dialog.and_then(|d| button_labeled(d.upcast_ref(), &d.response_label("close")));
                if let Some(button) = button {
                    button.emit_clicked();
                }
                glib::Propagation::Stop
            });
            dialog.add_controller(keys);
        }
        shortcuts::follow_keys(&dialog);
        let mut detail: Vec<String> = running.iter().map(Busy::line).collect();
        detail.extend(hidden.iter().map(|title| format!("hidden peek \"{}\"", title.english)));
        let (asks, open) = (dialog.downgrade(), still_open_of(running));
        asking::choose(&dialog, over, about, "close", detail, move |response| {
            if let Some(dialog) = asks.upgrade().filter(|_| response != "close") {
                closing::refused(&dialog, &open);
            }
            done(response == "close");
        });
        if self.window.is_active() && *over != self.window && !asking::commanded() {
            over.present();
        }
    }

    /// Quits Insulr, asking first unless told not to, and always while
    /// terminals in any window are running something that would stop:
    /// those insulrd doesn't keep.
    fn quit(self: &Rc<Self>) {
        if self.asking_quit.get() {
            asking::again(QUIT_HEADING);
            return;
        }
        let windows = self.shared.windows();
        let running: Vec<Busy> =
            windows.iter().flat_map(|app| app.running_anywhere()).filter(|busy| !busy.kept).collect();
        // A keeper has the other programs, and they go on.
        let ending = || -> Vec<gtk::Widget> {
            let every = Shared::get().windows().into_iter().flat_map(|app| access::every_pane(&app));
            every.filter(|leaf| !outlives_insulr(leaf)).collect()
        };
        let agreed = closing::still_open(&ending());
        // Not with this window, which can close before the rest has.
        let shared = self.shared.clone();
        let quit_now = move || {
            // Being asked about, it quits once that's answered.
            if !shared.windows().iter().any(|app| app.asking_quit.get()) {
                shared.quit();
            }
        };
        if running.is_empty() && !self.shared.settings.borrow().ask_before_quit {
            closing::after(ending, agreed, quit_now);
            return;
        }
        let mut body = match (running.is_empty(), windows.len()) {
            (false, _) if running.iter().any(|busy| busy.open) => {
                said!("Quitting stops what's still running here.").then(unsaved())
            }
            (false, _) => said!("Quitting stops what's still running in these terminals."),
            (true, 1) => {
                said!("The window closes. The terminals insulrd keeps go on running, and come back where they were.")
            }
            (true, _) => {
                said!("Every window closes. The terminals insulrd keeps go on running, and come back where they were.")
            }
        };
        if running.is_empty() && windows.iter().any(|app| app.keeps_terminal_in_peek()) {
            body = body.then(said!("Those in peeks come back hidden."));
        }
        let answers = [("cancel", said!("Cancel")), ("quit", pgettext_noop("an action", "Quit").said())];
        let dialog = asking::alert(said!("Quit Insulr?"), body, &answers);
        // Whatever's said here, it asks while something would stop.
        let again = gtk::CheckButton::builder().label(gettext("Don't ask again")).halign(gtk::Align::Center).build();
        if running.is_empty() {
            dialog.set_extra_child(Some(&again));
        } else {
            dialog.set_extra_child(Some(&self.busy_tree(&running)));
            dialog.set_prefer_wide_layout(true);
        }
        dialog.set_response_appearance("quit", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some(if running.is_empty() { "quit" } else { "cancel" }));
        dialog.set_close_response("cancel");
        self.asking_quit.set(true);
        let weak = Rc::downgrade(self);
        let detail = running.iter().map(Busy::line).collect();
        let (asks, open) = (dialog.downgrade(), still_open_of(&running));
        asking::choose(&dialog, &self.window_in_use(), QUIT_HEADING, "quit", detail, move |response| {
            let Some(this) = weak.upgrade() else { return };
            this.asking_quit.set(false);
            if response != "quit" {
                if let Some(dialog) = asks.upgrade() {
                    closing::refused(&dialog, &open);
                }
                return;
            }
            if again.is_active() {
                this.set_ask_before_quit(false);
            }
            closing::after(ending, agreed, quit_now);
        });
    }

    /// Whether the command palette asks before it changes a preference.
    pub fn asks_before_palette_changes(&self) -> bool {
        self.shared.settings.borrow().ask_before_palette_changes
    }

    /// Saves whether the command palette asks before it changes a
    /// preference.
    pub fn set_ask_before_palette_changes(&self, on: bool) {
        let result = {
            let mut settings = self.shared.settings.borrow_mut();
            settings.ask_before_palette_changes = on;
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
    }

    /// Whether quitting asks first with nothing running that it would stop.
    pub fn asks_before_quit(&self) -> bool {
        self.shared.settings.borrow().ask_before_quit
    }

    /// Saves whether quitting asks first.
    pub fn set_ask_before_quit(&self, on: bool) {
        let result = {
            let mut settings = self.shared.settings.borrow_mut();
            settings.ask_before_quit = on;
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
    }

    /// What's running, as Tilix shows it: each view, its tabs under it, and
    /// their terminals under those.
    fn busy_tree(&self, running: &[Busy]) -> gtk::Widget {
        let row = |icon: gtk::Widget, title: &str, detail: &str| {
            let row = gtk::Box::builder().spacing(8).build();
            icon.set_valign(gtk::Align::Center);
            row.append(&icon);
            row.append(
                &gtk::Label::builder().label(title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build(),
            );
            if !detail.is_empty() {
                let detail = gtk::Label::builder()
                    .label(detail)
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["dim-label"])
                    .build();
                row.append(&detail);
            }
            row
        };
        let icon = |name: &str| gtk::Image::from_icon_name(name).upcast::<gtk::Widget>();
        let children = || {
            gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .spacing(6)
                .css_classes(["busy-tree-children"])
                .build()
        };
        let tree = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .css_classes(["card", "busy-tree"])
            .build();
        for in_view in running.chunk_by(|a, b| a.view == b.view) {
            let view = &in_view[0].view;
            let view_icon = icon("computer-symbolic");
            let view_row = row(view_icon, &self.view_label(view), "");
            view_row.add_css_class("heading");
            tree.append(&view_row);
            let tabs = children();
            for in_tab in in_view.chunk_by(|a, b| a.place == b.place) {
                tabs.append(&match &in_tab[0].place {
                    BusyIn::Tab(page) => row(icon("view-paged-symbolic"), &tabtitle::shown(page), ""),
                    BusyIn::Peek(_) => row(icon("view-reveal-symbolic"), &gettext("In a peek"), ""),
                });
                let panes = children();
                for busy in in_tab {
                    let program = match busy.program.as_str() {
                        "" => gettext("A command"),
                        program => program.to_string(),
                    };
                    panes.append(&row(
                        icon(if busy.open {
                            "application-x-executable-symbolic"
                        } else {
                            "utilities-terminal-symbolic"
                        }),
                        &program,
                        &format!("{}: {}", busy.pane, busy.title.shown),
                    ));
                }
                tabs.append(&panes);
            }
            tree.append(&tabs);
        }
        gtk::ScrolledWindow::builder()
            .child(&tree)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(320)
            .build()
            .upcast()
    }

    /// What's running in every view's terminals, Host views first, those of
    /// its peeks after its tabs'.
    fn running_anywhere(&self) -> Vec<Busy> {
        let views = self.views.borrow();
        let mut names: Vec<&String> = views.keys().collect();
        names.sort_by_key(|name| (!is_host(name), name.to_string()));
        let mut found = Vec::new();
        for name in names {
            let tabs = &views[name].tabs;
            for page in (0..tabs.n_pages()).map(|i| tabs.nth_page(i)) {
                found.extend(running(name, BusyIn::Tab(page), None));
            }
        }
        found.extend(self.running_in_peeks(None));
        found.sort_by_key(|busy| (!is_host(&busy.view), busy.view.clone()));
        found
    }

    /// Whether Go To, the queue and the expo list every profile's panes:
    /// as toggled, while there's a profile other than this window's.
    pub fn all_profiles(&self) -> bool {
        self.shared.all_profiles.get() && self.has_other_profiles()
    }

    /// Whether there's a profile other than this window's, which those
    /// lists can offer to list too.
    pub fn has_other_profiles(&self) -> bool {
        self.status.borrow().profiles.len() > 1
    }

    /// Has Go To, the queue and the expo list every profile's panes, or
    /// only those of each window's profile, and the header count them and
    /// Clear the Queue clear them, and shows that where one is open (Go To
    /// makes itself afresh).
    pub fn set_all_profiles(self: &Rc<Self>, on: bool) {
        if self.shared.all_profiles.replace(on) == on {
            return;
        }
        for app in self.shared.windows() {
            if app.expo.is_open() {
                app.open_expo();
            }
        }
        // The counts, and the queue's list where it's open.
        crate::queue::changed();
    }

    /// The expo's shortcut for every profile's panes. Elsewhere its keys go
    /// on to the pane: Go To and the queue take them themselves.
    fn toggle_all_profiles_in_expo(self: &Rc<Self>) -> bool {
        if !self.expo.is_open() || !self.has_other_profiles() {
            return false;
        }
        self.set_all_profiles(!self.shared.all_profiles.get());
        true
    }

    /// The views Go To, the queue and the expo cover: the profile's Host
    /// and workspaces in sidebar order, and while they list every
    /// profile's, the other profiles' after them.
    fn listed_views(&self) -> Vec<String> {
        if self.all_profiles() {
            return self.view_order();
        }
        let profile = self.profile_id();
        std::iter::once(host_key(&profile)).chain(self.workspace_order(&profile)).collect()
    }

    /// What those lists call `view`: its name, after its profile's while
    /// they list every profile's or it's another profile's.
    fn listed_view(&self, view: &str) -> String {
        let name = if is_host(view) { "Host".to_string() } else { Workspace::short(view).to_string() };
        let profile = self.view_profile(view).unwrap_or_else(|| self.profile_id());
        if !self.has_other_profiles() || (!self.shared.all_profiles.get() && profile == self.profile_id()) {
            return name;
        }
        format!("{} › {name}", self.status.borrow().profile_name(&profile))
    }

    /// A view's name for people: a workspace's name, or a profile's Host
    /// view.
    fn view_label(&self, view: &str) -> String {
        if !is_host(view) {
            return Workspace::short(view).to_string();
        }
        let status = self.status.borrow();
        match self.view_profile(view) {
            Some(profile) if status.profiles.len() > 1 => {
                // Translators: Host is the name of the entry for this
                // computer, which stays as it is, here in a profile.
                gettext!("Host in {profile}", profile = status.profile_name(&profile))
            }
            _ => "Host".into(),
        }
    }

    /// A tab is named after its active pane, or as the user named it with
    /// what that pane fills in, again whenever `leaf` is that pane.
    fn retitle_tab(&self, leaf: &gtk::Widget) {
        let Some(root) = panes::root_of(leaf) else { return };
        let Some((_, page)) = page_of_root(&root) else { return };
        if active_of(&root).is_some_and(|active| active == *leaf) {
            tabtitle::set(&page, tab_title(&page, leaf));
        }
    }

    /// Opens the rename popover on `page`'s tab: the tab under `at` (a
    /// double-click), else the one whose menu was opened, else the selected
    /// tab.
    fn rename_popover(self: &Rc<Self>, page: &adw::TabPage, at: Option<(f64, f64)>, from_menu: bool) {
        let Some((bar, menu_at, in_list)) = self.current_view().and_then(|name| {
            self.views.borrow().get(&name).map(|ws| {
                let row = ws.tree.row_of(page).filter(|_| ws.sidebar.is_mapped());
                let in_list =
                    row.and_then(|row| Some((ws.tree.view.clone(), widget_rect(&row, ws.tree.view.upcast_ref())?)));
                (ws.bar.clone(), ws.menu_at.get(), in_list)
            })
        }) else {
            return;
        };
        // In the tab sidebar, at the tab's row.
        if let Some((list, rect)) = in_list {
            dialogs::rename_tab(self, page, list.upcast_ref(), &rect);
            return;
        }
        // A lone tab, or a hidden tab sidebar, has no tab bar to point at;
        // the title stands in.
        if !bar.is_tabs_revealed() || !bar.is_mapped() {
            let rect = gtk::gdk::Rectangle::new(self.title.width() / 2, self.title.height(), 1, 1);
            dialogs::rename_tab(self, page, self.title.upcast_ref(), &rect);
            return;
        }
        let point = at.or(from_menu.then_some(menu_at));
        let rect = point
            .and_then(|(x, y)| tab_bounds_at(&bar, x, y))
            .or_else(|| selected_tab_bounds(&bar))
            .or_else(|| point.map(|(x, y)| gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)))
            .unwrap_or_else(|| gtk::gdk::Rectangle::new(bar.width() / 2, 0, 1, bar.height()));
        dialogs::rename_tab(self, page, bar.upcast_ref(), &rect);
    }

    /// Renames the selected tab, whichever tab's menu was opened last: at
    /// its own window's title while it's in one that has the focus.
    fn rename_selected_tab(self: &Rc<Self>) -> bool {
        let Some(page) = self.current_tabs().and_then(|tabs| tabs.selected_page()) else { return false };
        let popped = self.active_popout().filter(|(_, root)| page_of_root(root).is_some_and(|(_, of)| of == page));
        let title = popped.and_then(|(window, _)| {
            let popouts = self.popouts.borrow();
            popouts.iter().find(|p| p.window.upgrade().as_ref() == Some(&window))?.title.upgrade()
        });
        if let Some(title) = title {
            let rect = gtk::gdk::Rectangle::new(title.width() / 2, title.height(), 1, 1);
            dialogs::rename_tab(self, &page, title.upcast_ref(), &rect);
            return true;
        }
        self.rename_popover(&page, None, false);
        true
    }

    /// What `page` was named, `${…}` and all, unless it's named after its
    /// active pane.
    pub fn tab_name(&self, page: &adw::TabPage) -> Option<String> {
        tab_name(page)
    }

    /// Names `page` `name`, filled in from its active pane. Nothing, or
    /// `${title}` alone, names it after that pane again.
    pub fn rename_tab(&self, page: &adw::TabPage, name: &str) {
        crate::events::look_soon();
        let name = name.trim();
        if name.is_empty() || name == PANE_TITLE {
            TAB_NAME.remove(page);
        } else {
            TAB_NAME.set(page, name.to_string());
        }
        match active_of(&page.child()) {
            Some(active) => tabtitle::set(page, tab_title(page, &active)),
            None if !name.is_empty() => tabtitle::set(page, name.to_string().into()),
            None => {}
        }
    }

    fn current_tabs(&self) -> Option<adw::TabView> {
        let current = self.current_view()?;
        self.views.borrow().get(&current).map(|ws| ws.tabs.clone())
    }

    /// The tab a context menu was opened on, else the selected tab.
    fn menu_target(&self) -> Option<adw::TabPage> {
        let tabs = self.current_tabs()?;
        let page = self.menu_page.borrow_mut().take();
        page.filter(|p| (0..tabs.n_pages()).any(|i| &tabs.nth_page(i) == p)).or_else(|| tabs.selected_page())
    }

    /// The visible view: a workspace or the host.
    fn current_view(&self) -> Option<String> {
        self.current.borrow().clone()
    }

    /// The visible workspace, if the visible view is one.
    fn current_vm(&self) -> Option<String> {
        self.current_view().filter(|c| !is_host(c))
    }

    /// The pane holding keyboard focus, else the last active pane of the
    /// visible tab.
    fn active_leaf(&self) -> Option<gtk::Widget> {
        let root = self.tab_root()?;
        let focused = self.focus_widget().as_ref().and_then(panes::leaf_of);
        match focused {
            Some(leaf) if panes::root_of(&leaf).as_ref() == Some(&root) => Some(leaf),
            _ => self.tab_leaf(),
        }
    }

    /// What has the keyboard focus: in a tab's own window while that has
    /// it, else in the main window.
    fn focus_widget(&self) -> Option<gtk::Widget> {
        match self.active_popout() {
            Some((window, _)) => gtk::prelude::GtkWindowExt::focus(&window),
            None => gtk::prelude::GtkWindowExt::focus(&self.window),
        }
    }

    /// The tab window that has the keyboard focus, and its tab's root.
    fn active_popout(&self) -> Option<(gtk::Window, gtk::Widget)> {
        let popouts = self.popouts.borrow();
        let window = popouts.iter().find_map(|p| Some((p.window.upgrade().filter(|w| w.is_active())?, p)));
        window.and_then(|(window, p)| Some((window, p.root.upgrade()?.upcast())))
    }

    /// The window in use, for a dialog to open over: a tab's own while it
    /// has the keyboard focus, else the main window.
    pub fn window_in_use(&self) -> gtk::Window {
        self.active_popout().map_or_else(|| self.window.clone().upcast(), |(window, _)| window)
    }

    /// Has `window`, the main one or a tab's own, count as this window
    /// being used while it has the keyboard focus.
    fn follow_use(self: &Rc<Self>, window: &gtk::Window) {
        let weak = Rc::downgrade(self);
        window.connect_is_active_notify(move |window| {
            crate::events::look_soon();
            let Some(this) = weak.upgrade() else { return };
            if window.is_active() {
                // The window used last gives the app its profile's style and
                // points localhost at its workspace.
                this.shared.used(&this);
                this.shared.style(&this.current_profile());
                this.seen_in_sight();
            } else {
                // Keys let go of while another window has the focus never
                // arrive.
                this.end_chord(false);
                this.end_tab_chord(None);
                this.end_kind_chord(false);
                this.peek_keys.take();
                this.end_move(false);
                this.end_resize(true);
                this.cheatsheet.hide();
                this.switcher.close();
                this.hide_numbers();
                this.hide_tab_numbers();
            }
        });
    }

    /// Shows `dialog`, a form about Insulr rather than a tab, over the main
    /// window, where it outlives a tab's own. Asked for in one of those, it
    /// brings the main window to the front, unless a command asked, and
    /// once it closes there the tab's window comes back, if there is one
    /// still.
    pub fn show_form(self: &Rc<Self>, dialog: &impl IsA<adw::Dialog>) {
        let from = self.active_popout().map(|(window, _)| window.downgrade()).filter(|_| !asking::commanded());
        dialog.present(Some(&self.window));
        let Some(from) = from else { return };
        self.window.present();
        let weak = Rc::downgrade(self);
        dialog.connect_closed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.back_to(&from);
            }
        });
    }

    /// Shows `from`, a tab's own window, which the main one came in front of
    /// for what has closed now, if there's one still and the main window is
    /// in use.
    fn back_to(&self, from: &glib::WeakRef<gtk::Window>) {
        let Some(from) = from.upgrade() else { return };
        let there = self.popouts.borrow().iter().any(|p| p.window.upgrade().as_ref() == Some(&from));
        // The setup can start the tour, which shows in the main window.
        if there && self.window.is_active() && !self.tour.is_shown() {
            from.present();
        }
    }

    /// The window `widget`, in a tab's pane tree, is in: the tab's own, or
    /// the main window.
    fn window_with(&self, widget: &gtk::Widget) -> gtk::Window {
        let within = widget.root().and_downcast::<gtk::Window>();
        let popouts = self.popouts.borrow();
        let popout = popouts.iter().filter_map(|p| p.window.upgrade()).find(|w| Some(w) == within.as_ref());
        popout.unwrap_or_else(|| self.window.clone().upcast())
    }

    /// The dialogs up over the main window and its tabs' own, those under
    /// another too.
    pub fn dialogs_up(&self) -> Vec<adw::Dialog> {
        let popouts = self.popouts.borrow();
        let popouts = popouts.iter().filter_map(|p| p.window.upgrade());
        std::iter::once(self.window.clone().upcast()).chain(popouts).flat_map(|window| dialogs_over(&window)).collect()
    }

    /// The visible tab's pane tree: the tab in a window of its own while
    /// that has the focus, else the main window's.
    fn tab_root(&self) -> Option<gtk::Widget> {
        if let Some((_, root)) = self.active_popout() {
            return Some(root);
        }
        let current = self.current_view()?;
        let views = self.views.borrow();
        Some(views.get(&current)?.tabs.selected_page()?.child())
    }

    /// The tab in use: the visible one, as `tab_root` has it.
    fn tab_in_use(&self) -> Option<adw::TabPage> {
        page_of_root(&self.tab_root()?).map(|(_, page)| page)
    }

    /// The visible tab's last active pane, else its first.
    fn tab_leaf(&self) -> Option<gtk::Widget> {
        let leaves = panes::leaves(&self.tab_root()?);
        leaves.iter().find(|l| l.has_css_class("active")).or(leaves.first()).cloned()
    }

    /// Splits the active pane in `dir` with a new pane of `made`.
    fn split_as(self: &Rc<Self>, made: &NewPane, dir: Direction) -> bool {
        let Some(leaf) = self.active_leaf() else { return false };
        let Some(workspace) = panes::view_of(&leaf) else { return false };
        self.tour.happened("split");
        let new = self.new_pane_like(&workspace, made, &leaf);
        panes::split(&leaf, &new, dir);
        true
    }

    /// Ctrl+Tab: through the panes in their numbered order, and through
    /// each stack's in its tabs' order on the way.
    fn cycle_pane(&self, delta: i32) -> bool {
        let Some(root) = self.tab_root() else { return false };
        let order: Vec<gtk::Widget> = panes::ordered(&root).iter().flat_map(panes::stacked).collect();
        if order.len() < 2 {
            return !order.is_empty();
        }
        let at = self.active_leaf().and_then(|l| order.iter().position(|o| *o == l)).unwrap_or(0);
        let next = (at as i32 + delta).rem_euclid(order.len() as i32) as usize;
        panes::focus(&order[next]);
        true
    }

    /// Alt+N: the pane numbered N.
    fn goto_pane(&self, index: usize) -> bool {
        let Some(leaf) = self.tab_root().and_then(|root| panes::ordered(&root).into_iter().nth(index)) else {
            return false;
        };
        panes::focus(&leaf);
        panes::reveal(&leaf);
        true
    }

    /// Alt+Page Down and Up: through the panes of the active pane's stack,
    /// in their tabs' order. In a pane in no stack, the keys go on to it.
    fn cycle_stacked(&self, delta: i32) -> bool {
        let Some(leaf) = self.active_leaf() else { return false };
        let stacked = panes::stacked(&leaf);
        if stacked.len() < 2 {
            return false;
        }
        let at = stacked.iter().position(|pane| *pane == leaf).unwrap_or(0);
        let next = (at as i32 + delta).rem_euclid(stacked.len() as i32) as usize;
        panes::focus(&stacked[next]);
        true
    }

    /// Stacks a new pane of `made` on the active pane, its tab under the
    /// active one's with `under`.
    fn stack_as(self: &Rc<Self>, made: &NewPane, under: bool) -> bool {
        let Some(leaf) = self.active_leaf() else { return false };
        let Some(workspace) = panes::view_of(&leaf) else { return false };
        let new = self.new_pane_like(&workspace, made, &leaf);
        match under {
            true => panes::stack_under(&leaf, &new, true),
            false => panes::stack(&leaf, &new),
        }
        true
    }

    /// Shows `url` in `workspace`: a new tab in one of its browser panes, or a
    /// new browser pane beside the active one. Gives the pane.
    pub fn open_url(self: &Rc<Self>, workspace: &str, url: &str) -> Option<gtk::Widget> {
        self.select(workspace);
        match self.tab_root().and_then(|root| self.show_url_in(&root, workspace, url)) {
            Some(leaf) => {
                if !panes::keeps_focus() {
                    panes::focus(&leaf);
                }
                Some(leaf)
            }
            None => {
                let new = self.new_pane(workspace, Kind::Browser, Some(url));
                match self.active_leaf() {
                    Some(leaf) => panes::split(&leaf, &new, Direction::Right),
                    None => self.add_tab(workspace, &new),
                }
                Some(new)
            }
        }
    }

    /// Shows `url` in the workspace of the pane at `leaf`: in a new tab of
    /// a browser pane of its tab, else in a new browser pane beside it. With
    /// `focus`, that pane takes the focus; without, the focus stays where it
    /// was, as for a page a script opens. Gives the pane.
    pub fn open_url_beside(self: &Rc<Self>, leaf: &gtk::Widget, url: &str, focus: bool) -> Option<gtk::Widget> {
        let (Some(view), Some(root)) = (panes::view_of(leaf), panes::holder_of(leaf)) else { return None };
        let had_focus = self.peek_front().or_else(|| self.active_leaf());
        let pane = match self.show_url_in(&root, &view, url) {
            Some(pane) => pane,
            None => {
                let new = self.new_pane(&view, Kind::Browser, Some(url));
                panes::split(leaf, &new, Direction::Right);
                new
            }
        };
        match had_focus.filter(|_| !focus) {
            Some(had) => panes::focus(&had),
            None => panes::focus(&pane),
        }
        Some(pane)
    }

    /// The pane of the tab `root`, in `view`, that shows `url` now: a
    /// built-in browser pane, in a new tab, or the browser `view`'s profile
    /// picks, running in an application pane.
    fn show_url_in(self: &Rc<Self>, root: &gtk::Widget, view: &str, url: &str) -> Option<gtk::Widget> {
        match browser_program(&self.view_profile_of(view)) {
            Some(command) => self.open_in_app(root, &command, url),
            None => {
                let browser = panes::every(root).into_iter().find(|l| l.widget_name() == "browser");
                browser.filter(|leaf| browser::open_tab(leaf, url))
            }
        }
    }

    /// Hands `url` to Firefox or Chromium, as `command` runs it, shown in
    /// an application pane of the tab `root`, or runs it in one of its
    /// launchers that has it filled in. A browser already running with the
    /// profile the launcher asks for, in this workspace or (with its
    /// default profile) another, opens a window there rather than starting
    /// again.
    fn open_in_app(self: &Rc<Self>, root: &gtk::Widget, command: &str, url: &str) -> Option<gtk::Widget> {
        let leaves = || panes::every(root);
        let here = leaves().into_iter().find(|l| app::shows_browser(l, command));
        if let Some(leaf) = here.filter(|leaf| app::open_url(leaf, url)) {
            return Some(leaf);
        }
        // A browser Insulr doesn't know gets it as it would on the command
        // line, in the pane showing it.
        let unknown = !app::knows_browser(command);
        if let Some(leaf) =
            leaves().into_iter().filter(|_| unknown).find(|leaf| app::run_again_with(leaf, command, url))
        {
            return Some(leaf);
        }
        let leaf = leaves().into_iter().find(|l| app::ready(l, command))?;
        app::run(&leaf, Some(url));
        Some(leaf)
    }

    fn switch_tab(self: &Rc<Self>, delta: i32) -> bool {
        // Through every workspace's, down the sidebar.
        let listed = self.window_layout.borrow().tabs_in_sidebar;
        let pages = match listed {
            SidebarTabs::Mixed => Some(self.mixed.shown_pages()),
            SidebarTabs::Grouped => Some(self.grouped_pages()),
            SidebarTabs::Apart => None,
        };
        if let Some(pages) = pages {
            if pages.is_empty() {
                return false;
            }
            let shown = self.current_tabs().and_then(|tabs| tabs.selected_page());
            let next = match shown.and_then(|page| pages.iter().position(|p| *p == page)) {
                Some(at) => (at as i32 + delta).rem_euclid(pages.len() as i32) as usize,
                // From a view with no tabs, the next of those after where
                // its own would be, or the one before.
                None => {
                    let from = if listed == SidebarTabs::Grouped { self.grouped_before() } else { 0 };
                    match delta > 0 {
                        true => from % pages.len(),
                        false => (from + pages.len() - 1) % pages.len(),
                    }
                }
            };
            self.show_page(&pages[next]);
            return true;
        }
        self.switch_tab_in_view(delta)
    }

    /// The views whose tabs the sidebar lists under their rows, in its
    /// order: the Host view's, then each workspace's, leaving out those
    /// folded away but the shown view's.
    fn grouped_views(&self) -> Vec<(String, adw::TabView)> {
        let current = self.current.borrow().clone();
        let names: Vec<String> = std::iter::once(host_key(&self.profile_id()))
            .chain(self.workspace_rows.borrow().iter().map(|row| row.name.clone()))
            .collect();
        let views = self.views.borrow();
        names
            .into_iter()
            .filter_map(|name| {
                let view = views.get(&name).filter(|v| !v.folded.get() || current.as_ref() == Some(&name))?;
                Some((name, view.tabs.clone()))
            })
            .collect()
    }

    /// The tabs the sidebar lists under the views' rows, in its order.
    fn grouped_pages(&self) -> Vec<adw::TabPage> {
        let views = self.grouped_views();
        views.iter().flat_map(|(_, tabs)| (0..tabs.n_pages()).map(|i| tabs.nth_page(i))).collect()
    }

    /// How many of `grouped_pages` come before the shown view's.
    fn grouped_before(&self) -> usize {
        let current = self.current.borrow().clone();
        let views = self.grouped_views();
        views
            .iter()
            .take_while(|(name, _)| current.as_ref() != Some(name))
            .map(|(_, tabs)| tabs.n_pages() as usize)
            .sum()
    }

    /// Shows the next or previous tab of the view shown.
    fn switch_tab_in_view(&self, delta: i32) -> bool {
        let Some(tabs) = self.current_tabs() else { return false };
        let n = tabs.n_pages();
        let Some(page) = tabs.selected_page() else { return false };
        let next = (tabs.page_position(&page) + delta).rem_euclid(n.max(1));
        tabs.set_selected_page(&tabs.nth_page(next));
        true
    }

    /// Through the host view and the profile's workspaces, in sidebar order,
    /// leaving out those unused while they're folded away.
    fn switch_workspace(self: &Rc<Self>, delta: i32) -> bool {
        let profile = self.profile_id();
        let mut names = vec![host_key(&profile)];
        names.extend(self.sidebar_workspaces(&profile).into_iter().filter(|name| !self.folds_away(name)));
        let at = self.current.borrow().as_ref().and_then(|c| names.iter().position(|n| n == c)).unwrap_or(0);
        let next = (at as i32 + delta).rem_euclid(names.len() as i32) as usize;
        self.select(&names[next]);
        true
    }

    /// The profile's workspace numbered `index + 1` in the sidebar.
    fn go_to_workspace(self: &Rc<Self>, index: usize) -> bool {
        let Some(name) = self.numbered_workspaces().into_iter().nth(index) else { return false };
        self.select(&name);
        true
    }

    /// Moves tab `page`'s panes to a window of their own, which a screen
    /// share can pick by itself. The tab stays in its list and says where
    /// they went; closing the window puts them back. A tab already out has
    /// its window shown.
    fn pop_out_tab(self: &Rc<Self>, page: &adw::TabPage) {
        let Ok(root) = page.child().downcast::<gtk::Box>() else { return };
        let open =
            self.popouts.borrow().iter().find(|p| p.root.upgrade().as_ref() == Some(&root)).map(|p| p.window.upgrade());
        if let Some(window) = open {
            window.inspect(|w| w.present());
            return;
        }
        let Some(view) = panes::view_of(root.upcast_ref()) else { return };
        let label = self.view_label(&view);
        let (width, height) = (root.width(), root.height());
        let window = adw::Window::builder()
            .default_width(if width > 200 { width } else { 1000 })
            .default_height(if height > 200 { height } else { 700 })
            .build();
        if let Some(app) = self.window.application() {
            window.set_application(Some(&app));
        }
        window.add_css_class("insulr-main");
        window.add_css_class(&self.look_class);
        // The main window's actions, which the panes' menus use too.
        window.insert_action_group("win", Some(&self.actions));

        let show =
            gtk::Button::builder().label(gettext("Show the Window")).css_classes(["pill", "suggested-action"]).build();
        let back = gtk::Button::builder().label(pgettext("an action", "Put Back")).css_classes(["pill"]).build();
        let buttons = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).build();
        buttons.append(&show);
        buttons.append(&back);
        let placeholder = adw::StatusPage::builder()
            .hexpand(true)
            .icon_name("window-new-symbolic")
            .title(gettext("In a Window of Its Own"))
            .description(gettext(
                "This tab's panes are in a window of their own, which a screen share can pick by itself.",
            ))
            .child(&buttons)
            .build();
        let holder = panes::pop_out(&root, &placeholder);

        let title = adw::WindowTitle::new(&tabtitle::shown(page), &label);
        page.bind_property("title", &title, "title").sync_create().build();
        // The name a screen share's list of windows shows.
        page.bind_property("title", &window, "title")
            .transform_to(move |_, title: String| Some(i18n::noted(&title, &label)))
            .sync_create()
            .build();
        let header_back = gtk::Button::builder()
            .label(pgettext("an action", "Put Back"))
            .tooltip_text(gettext("Put this tab back in Insulr's window"))
            .build();
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        header.pack_start(&header_back);
        let content = adw::ToolbarView::new();
        content.add_top_bar(&header);
        content.set_content(Some(&holder));
        let behind = Transition::new(&content);
        window.set_content(Some(&behind));
        window.connect_visible_dialog_notify(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |_| this.show_frost()
        ));

        let weak = window.downgrade();
        show.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                window.present();
            }
        });
        for button in [&back, &header_back] {
            let weak = window.downgrade();
            button.connect_clicked(move |_| {
                if let Some(window) = weak.upgrade() {
                    close_dialogs(window.upcast_ref());
                    window.close();
                }
            });
        }
        let (this, weak_root) = (Rc::downgrade(self), root.downgrade());
        window.connect_close_request(move |_| {
            if let (Some(this), Some(root)) = (this.upgrade(), weak_root.upgrade()) {
                this.put_back(&root);
            }
            glib::Propagation::Proceed
        });
        // Its tab closed, its panes go with it.
        let weak = window.downgrade();
        root.connect_destroy(move |_| {
            if let Some(window) = weak.upgrade() {
                close_dialogs(window.upcast_ref());
                window.destroy();
            }
        });
        let this = Rc::downgrade(self);
        window.connect_destroy(move |window| {
            if let Some(this) = this.upgrade() {
                this.popouts
                    .borrow_mut()
                    .retain(|p| p.window.upgrade().is_some_and(|w| w != *window.upcast_ref::<gtk::Window>()));
            }
        });
        self.take_keys(window.upcast_ref());
        // Which pane is in use, for its events.
        window.connect_focus_widget_notify(|_| crate::events::look_soon());
        self.hand_back_focus(window.upcast_ref());
        self.hide_numbers_in_menus(window.upcast_ref());
        self.follow_use(window.upcast_ref());
        self.popouts.borrow_mut().push(PopOut {
            window: window.upcast_ref::<gtk::Window>().downgrade(),
            root: root.downgrade(),
            title: title.downgrade(),
            behind: behind.downgrade(),
        });
        self.show_see_through();
        self.apply_panes_layout();
        window.present();
        let leaves = panes::leaves(root.upcast_ref());
        if let Some(leaf) = leaves.iter().find(|l| l.has_css_class("active")).or(leaves.first()) {
            panes::focus(leaf);
        }
    }

    /// Moves tab `page` to window `to`, else to a new window, which then
    /// shows it. A tab in a window of its own comes back first.
    fn send_tab(self: &Rc<Self>, page: &adw::TabPage, to: Option<Rc<App>>) {
        let root = page.child();
        let (Some(view), Some((tabs, _))) = (panes::view_of(&root), page_of_root(&root)) else { return };
        if to.as_ref().is_some_and(|to| Rc::ptr_eq(to, self)) {
            return;
        }
        let popout = self
            .popouts
            .borrow()
            .iter()
            .find(|p| p.root.upgrade().is_some_and(|r| *r.upcast_ref::<gtk::Widget>() == root))
            .and_then(|p| p.window.upgrade());
        if let (Some(window), Ok(root)) = (popout, root.clone().downcast::<gtk::Box>()) {
            panes::put_back(&root);
            close_dialogs(&window);
            window.destroy();
        }
        let to = match to {
            Some(to) => to,
            None => {
                let Some(application) = self.window.application().and_downcast::<adw::Application>() else { return };
                let profile = self.view_profile_of(&view).id.clone();
                App::new(&application, &profile, self.layout_for(&profile))
            }
        };
        let into = to.tabs_of(&view);
        tabs.transfer_page(page, &into, into.n_pages());
        to.show_tab(&view, page);
    }

    /// Shows tab `page` of view `view`, the window in front, with the tab's
    /// last active pane focused.
    /// Shows tab `page`, in its own view.
    fn show_page(self: &Rc<Self>, page: &adw::TabPage) {
        if let Some(view) = panes::view_of(&page.child()) {
            self.show_tab(&view, page);
        }
    }

    /// Whether tab `page` is in a view of the profile the window shows.
    fn in_profile_shown(&self, page: &adw::TabPage) -> bool {
        let Some(view) = panes::view_of(&page.child()) else { return false };
        self.view_profile(&view).is_some_and(|profile| profile == self.profile_id()) && !self.is_archived(&view)
    }

    /// Marks `mark`, an image and a label, with view `view`, in its color,
    /// as the compact sidebar does: the Host view's icon, or its
    /// workspace's chosen one, else the workspace's initials.
    fn mark_with_view(&self, mark: &gtk::Box, view: &str) {
        let (Some(image), Some(label)) =
            (mark.first_child().and_downcast::<gtk::Image>(), mark.last_child().and_downcast::<gtk::Label>())
        else {
            return;
        };
        let look = (!is_host(view))
            .then(|| self.view_profile(view))
            .flatten()
            .and_then(|profile| self.profile(&profile).settings.borrow().workspace_looks.get(view).cloned())
            .unwrap_or_default();
        let icon = match is_host(view) {
            true => Some(gio::ThemedIcon::new("computer-symbolic").upcast()),
            false => crate::profiles::icon(&look.icon),
        };
        if let Some(icon) = &icon {
            image.set_from_gicon(icon);
        }
        label.set_label(&initials(Workspace::short(view)));
        image.set_visible(icon.is_some());
        label.set_visible(icon.is_none());
        mark.set_tooltip_text(Some(&self.view_label(view)));
        let class = color_class(&look.color);
        for part in [image.upcast_ref::<gtk::Widget>(), label.upcast_ref()] {
            for old in part.css_classes().iter().filter(|c| c.starts_with(COLOR_CLASS)) {
                part.remove_css_class(old);
            }
            if let Some(class) = &class {
                part.add_css_class(class);
            }
        }
    }

    fn show_tab(self: &Rc<Self>, view: &str, page: &adw::TabPage) {
        self.leave_over();
        // In front first, as syncing: a new window's first focus goes to a
        // row of its sidebar, which would show that row's view instead.
        let was = self.syncing.replace(true);
        self.window.present();
        self.syncing.set(was);
        self.select(view);
        if let Some((tabs, _)) = page_of_root(&page.child()) {
            tabs.set_selected_page(page);
        }
        let picked = self.focused_row().and_then(|row| tablist::row_page(&row.child()?));
        let leaves = panes::leaves(&page.child());
        if let Some(leaf) = leaves.iter().find(|l| l.has_css_class("active")).or(leaves.first()).cloned()
            && picked.as_ref() != Some(page)
        {
            glib::idle_add_local_once(move || panes::focus(&leaf));
        }
    }

    /// Moves `leaf` to a new window: with its tab when it's the tab's only
    /// pane, else in a new tab of its own.
    fn pane_to_new_window(self: &Rc<Self>, leaf: &gtk::Widget) -> bool {
        self.to_new_window(leaf, false)
    }

    /// Moves `leaf` to a new window as `pane_to_new_window` does: with
    /// `whole`, with the others of its stack.
    fn to_new_window(self: &Rc<Self>, leaf: &gtk::Widget, whole: bool) -> bool {
        let whole = whole && !panes::in_own_stack(leaf);
        let alone = panes::root_of(leaf).is_some_and(|root| match whole {
            true => panes::leaves(&root).len() == 1,
            false => panes::every(&root).len() == 1,
        });
        if !alone && !self.move_to_tab_with(leaf, None, whole) {
            return false;
        }
        let Some((_, page)) = panes::root_of(leaf).and_then(|root| page_of_root(&root)) else { return false };
        self.send_tab(&page, None);
        true
    }

    /// What the window shows, for people: a view.
    fn shown_label(&self) -> Option<String> {
        self.current.borrow().as_ref().map(|view| self.view_label(view))
    }

    /// The other windows, the one used last first, each named by what it
    /// shows and its selected tab.
    fn other_windows(&self) -> Vec<(Rc<App>, String)> {
        let windows = self.shared.windows().into_iter().filter(|app| app.id != self.id);
        windows
            .map(|app| {
                let shown = app.shown_label().unwrap_or_else(|| "Insulr".into());
                let tab = app.current_tabs().and_then(|tabs| tabs.selected_page()).map(|page| tabtitle::shown(&page));
                let label = match tab {
                    Some(tab) => format!("{shown} › {tab}"),
                    None => shown,
                };
                (app, label)
            })
            .collect()
    }

    /// The tab menu's parts filled as it opens: saving the tab as a layout
    /// and new tabs from those there are, and the ways to move the tab to
    /// another window, a new one or each other one.
    fn fill_window_menu(&self) {
        self.fill_layout_menus();
        self.window_menu.remove_all();
        let item = gio::MenuItem::new(Some(&gettext("Move to New Window")), Some("win.tab-to-new-window"));
        if let Some(accel) = shortcuts::menu_accel("win.tab-to-new-window", None) {
            item.set_attribute_value("accel", Some(&accel.to_variant()));
        }
        self.window_menu.append_item(&item);
        let others = self.other_windows();
        if others.is_empty() {
            return;
        }
        let list = gio::Menu::new();
        for (app, label) in others {
            // Menus take an underscore as a mnemonic.
            let item = gio::MenuItem::new(Some(&label.replace('_', "__")), None);
            item.set_action_and_target_value(Some("win.tab-to-window"), Some(&app.id.to_variant()));
            list.append_item(&item);
        }
        self.window_menu.append_submenu(Some(&gettext("Move to Window")), &list);
    }

    /// Pops `leaf` out to a window of its own: with its tab when it's the
    /// tab's only pane, else from a new tab of its own.
    fn pop_out_pane(self: &Rc<Self>, leaf: &gtk::Widget) {
        let alone = panes::root_of(leaf).is_some_and(|root| panes::every(&root).len() == 1);
        if !alone && !self.move_to_tab(leaf, None) {
            return;
        }
        if let Some((_, page)) = panes::root_of(leaf).and_then(|root| page_of_root(&root)) {
            self.pop_out_tab(&page);
        }
    }

    /// Puts a tab's panes back from their own window, which is closing,
    /// and shows the tab.
    fn put_back(&self, root: &gtk::Box) {
        panes::put_back(root);
        let Some((tabs, page)) = page_of_root(root.upcast_ref()) else { return };
        if panes::view_of(root.upcast_ref()).is_some_and(|v| self.current_view().as_ref() == Some(&v)) {
            tabs.set_selected_page(&page);
            let leaves = panes::leaves(root.upcast_ref());
            if let Some(leaf) = leaves.iter().find(|l| l.has_css_class("active")).or(leaves.first()) {
                panes::focus(leaf);
            }
        }
        self.window.present();
    }

    /// Shows every pane that a maximized pane hides, in every tab.
    fn restore_panes(&self) {
        for view in self.views.borrow().values() {
            for i in 0..view.tabs.n_pages() {
                panes::restore_tab(&view.tabs.nth_page(i).child());
            }
        }
    }

    fn go_to_tab(self: &Rc<Self>, index: usize) -> bool {
        if self.mixed_tabs() {
            let Some(page) = self.mixed.shown_pages().into_iter().nth(index) else { return false };
            self.show_page(&page);
            return true;
        }
        let Some(tabs) = self.current_tabs().filter(|tabs| (index as i32) < tabs.n_pages()) else { return false };
        tabs.set_selected_page(&tabs.nth_page(index as i32));
        true
    }

    /// Every view: this profile's Host and workspaces in sidebar order,
    /// then each other profile's.
    fn view_order(&self) -> Vec<String> {
        let status = self.status.borrow();
        let current = self.profile_id();
        let others = status.profiles.iter().map(|p| p.id.clone()).filter(|id| *id != current);
        std::iter::once(current.clone())
            .chain(others)
            .flat_map(|profile| std::iter::once(host_key(&profile)).chain(self.workspace_order(&profile)))
            .collect()
    }

    /// Makes `leaf` the active pane of this window now, its tab and view
    /// shown, for what acts on the active pane or tab.
    fn make_active(self: &Rc<Self>, leaf: &gtk::Widget) {
        if let Some((tabs, page)) = panes::root_of(leaf).and_then(|root| page_of_root(&root)) {
            tabs.set_selected_page(&page);
        }
        if let Some(view) = panes::view_of(leaf) {
            self.select(&view);
        }
        panes::focus(leaf);
        panes::mark_active(leaf);
    }

    /// Shows `leaf` in its view and tab, and gives it the focus.
    fn show_pane(self: &Rc<Self>, leaf: &gtk::Widget) {
        // One put in place to leave the focus where it is.
        if panes::keeps_focus() {
            return;
        }
        // A pane of a peek, in no tab: in its peek.
        if self.show_peek_pane(leaf) {
            return;
        }
        let Some((tabs, page)) = panes::root_of(leaf).and_then(|root| page_of_root(&root)) else { return };
        let Some(view) = panes::view_of(leaf) else { return };
        self.leave_over();
        tabs.set_selected_page(&page);
        self.select(&view);
        // Its window comes to the front: this one from another, or its
        // tab's own.
        if let Some(window) = leaf.root().and_downcast::<gtk::Window>().filter(|w| !w.is_active()) {
            window.present();
        }
        // After select's own focus, on the tab's last active pane. In a tab
        // that scrolls sideways, its column comes into sight even when it
        // had the focus already.
        let leaf = leaf.clone();
        glib::idle_add_local_once(move || {
            panes::focus(&leaf);
            panes::reveal(&leaf);
        });
    }

    /// Opens the switcher for `level`, from its shortcut's accelerator at
    /// `index`.
    fn recent(self: &Rc<Self>, level: Level, index: usize) -> bool {
        let entries = self.recent_entries(level);
        if entries.is_empty() {
            return false;
        }
        self.switcher.open(level.id(), index, &level.heading(), entries);
        true
    }

    /// Where `level`'s switcher goes: the one in use, then the others, those
    /// used last first.
    fn recent_entries(&self, level: Level) -> Vec<switcher::Entry> {
        use switcher::Entry;
        let number = |n: usize| (n <= 9).then_some(n);
        let mut entries: Vec<(u64, Entry)> = Vec::new();
        match level {
            Level::Pane => {
                let Some(root) = self.tab_root() else { return Vec::new() };
                let active = self.active_leaf();
                // Those behind other panes too, which come forward. Only
                // the one in front has its stack's number to pick it by.
                for (i, leaf) in numbered(&root) {
                    let seen = if Some(&leaf) == active.as_ref() { u64::MAX } else { switcher::seen(&leaf) };
                    let kind = Kind::from_name(&leaf.widget_name()).map_or_else(String::new, Kind::label);
                    let in_front = panes::front_of(&leaf) == leaf;
                    let (title, weak) = (panes::title(&leaf).shown, leaf.downgrade());
                    let go = Box::new(move |_: &Rc<App>| {
                        if let Some(leaf) = weak.upgrade() {
                            panes::focus(&leaf);
                        }
                    });
                    let number = number(i).filter(|_| in_front);
                    entries.push((seen, Entry { number, title, detail: kind, go }));
                }
            }
            Level::Tab => {
                let Some(tabs) = self.current_tabs() else { return Vec::new() };
                let selected = tabs.selected_page();
                for i in 0..tabs.n_pages() {
                    let page = tabs.nth_page(i);
                    let seen = if Some(&page) == selected.as_ref() { u64::MAX } else { switcher::seen(&page) };
                    let count = panes::every(&page.child()).len();
                    let detail = if count > 1 { ngettext!("{n} pane", "{n} panes", count) } else { String::new() };
                    let (title, tabs, page) = (tabtitle::shown(&page), tabs.downgrade(), page.downgrade());
                    let go = Box::new(move |_: &Rc<App>| {
                        if let (Some(tabs), Some(page)) = (tabs.upgrade(), page.upgrade()) {
                            tabs.set_selected_page(&page);
                        }
                    });
                    entries.push((seen, Entry { number: number(i as usize + 1), title, detail, go }));
                }
            }
            Level::Workspace => {
                let (current, profile) = (self.current_view(), self.profile_id());
                let status = self.status.borrow();
                let host = (host_key(&profile), "Host".to_string(), crate::far::host_detail(), Some(0));
                let workspaces = status.workspaces.iter().filter(|p| p.profile == profile).enumerate().map(|(i, p)| {
                    (p.name.clone(), Workspace::short(&p.name).to_string(), String::new(), number(i + 1))
                });
                for (view, title, detail, number) in std::iter::once(host).chain(workspaces) {
                    let seen = match current.as_ref() {
                        Some(current) if *current == view => u64::MAX,
                        _ => self.view_seen.borrow().get(&view).copied().unwrap_or(0),
                    };
                    let go = Box::new(move |app: &Rc<App>| app.select(&view));
                    entries.push((seen, Entry { number, title, detail, go }));
                }
            }
            Level::Profile => {
                let current = self.profile_id();
                let status = self.status.borrow();
                for (i, p) in status.profiles.iter().enumerate() {
                    let seen = if p.id == current {
                        u64::MAX
                    } else {
                        self.profile_seen.borrow().get(&p.id).copied().unwrap_or(0)
                    };
                    let of_it = status.workspaces.iter().filter(|w| w.profile == p.id).count();
                    let mut detail = ngettext!("{n} workspace", "{n} workspaces", of_it);
                    match self.shared.queue_count(&p.id) {
                        0 => {}
                        n => detail = i18n::list(&[detail, ngettext!("{n} waiting", "{n} waiting", n)]),
                    }
                    let id = p.id.clone();
                    let go = Box::new(move |app: &Rc<App>| app.set_profile(&id, None));
                    entries.push((seen, Entry { number: number(i + 1), title: p.name.clone(), detail, go }));
                }
            }
        }
        // Those never used keep their order.
        entries.sort_by_key(|(seen, _)| std::cmp::Reverse(*seen));
        entries.into_iter().map(|(_, entry)| entry).collect()
    }

    fn open_go_to(self: &Rc<Self>) {
        let list = palette::List {
            title: pgettext_noop("an action", "Go To"),
            name: pgettext_noop("an action", "Go To"),
            placeholder: gettext_noop("Panes, workspaces, and profiles"),
            empty: None,
            hint: String::new(),
            fold: None,
            entries: Rc::new(|app: &Rc<App>| app.go_to_items().into_iter().map(palette::Entry::from).collect()),
            in_order: false,
            clears: None,
            row_clear: None,
            detail_lines: 1,
            buttons: Vec::new(),
        };
        palette::open_list(self, list);
    }

    /// Every pane, in every window, and workspace but the one in use, of the
    /// profile or every profile as `all_profiles` says, and the other
    /// profiles, the ones used last first.
    fn go_to_items(self: &Rc<Self>) -> Vec<palette::Item> {
        let mut items: Vec<(u64, palette::Item)> = Vec::new();
        let (active, current_root) = (self.active_leaf(), self.tab_root());
        let pane_keys = shortcuts::find("go-to-pane").map(shortcuts::accels).unwrap_or_default();
        let order = self.listed_views();
        // This window's panes, then the other windows'.
        let others = self.shared.windows().into_iter().filter(|app| app.id != self.id);
        for app in std::iter::once(self.clone()).chain(others) {
            let elsewhere = app.id != self.id;
            for view in &order {
                let pages: Vec<adw::TabPage> = match app.views.borrow().get(view) {
                    Some(v) => (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i)).collect(),
                    None => continue,
                };
                let label = self.listed_view(view);
                for (t, page) in pages.iter().enumerate() {
                    let tab = tab_label(page, t).shown;
                    // Those behind other panes too, with their stack's
                    // number, whose keys go to the one in front.
                    let leaves = numbered(&page.child());
                    for (i, leaf) in leaves.iter().filter(|(_, l)| Some(l) != active.as_ref()) {
                        let title = match leaves.len() {
                            1 => panes::title(leaf).shown,
                            _ => format!("{i}: {}", panes::title(leaf).shown),
                        };
                        let in_front = panes::front_of(leaf) == *leaf;
                        let keys = (in_front && current_root.as_ref() == Some(&page.child()))
                            .then(|| pane_keys.get(i - 1).and_then(|a| shortcuts::accel_label(a)))
                            .flatten();
                        let (weak, shared) = (leaf.downgrade(), self.shared.clone());
                        let run = Box::new(move |_: &Rc<App>| {
                            if let Some(leaf) = weak.upgrade()
                                && let Some(app) = shared.app_of(&leaf)
                            {
                                app.show_pane(&leaf);
                            }
                        });
                        let group = if elsewhere {
                            // Translators: {place} is a workspace and its tab,
                            // such as "docs › README".
                            gettext!("{place}, in another window", place = format!("{label} › {tab}"))
                        } else {
                            format!("{label} › {tab}")
                        };
                        let (preview, pane) = (Some(leaf.downgrade()), Some(leaf.downgrade()));
                        items.push((
                            switcher::seen(leaf),
                            palette::Item { title, group, keys, run, preview, pane, shortcut: None },
                        ));
                    }
                }
            }
        }
        // The panes of the peeks hidden, this window's then the others',
        // which show in their peek again.
        let others = self.shared.windows().into_iter().filter(|app| app.id != self.id);
        for app in std::iter::once(self.clone()).chain(others) {
            let elsewhere = app.id != self.id;
            for (leaf, title, place) in app.kept_peek_panes() {
                let (weak, shared) = (leaf.downgrade(), self.shared.clone());
                let run = Box::new(move |_: &Rc<App>| {
                    if let Some(leaf) = weak.upgrade()
                        && let Some(app) = shared.windows().into_iter().find(|app| app.keeps_peek(&leaf))
                    {
                        app.show_pane(&leaf);
                    }
                });
                let group = match elsewhere {
                    // Translators: {place} is a workspace and its tab, such as
                    // "docs › README".
                    true => gettext!("{place}, hidden in a peek in another window", place),
                    // Translators: {place} is a workspace and its tab, such as
                    // "docs › README".
                    false => gettext!("{place}, hidden in a peek", place),
                };
                let item = palette::Item { title, group, keys: None, run, preview: None, pane: None, shortcut: None };
                items.push((switcher::seen(&leaf), item));
            }
        }
        let status = self.status.borrow().clone();
        let profile = self.profile_id();
        let workspace_keys = shortcuts::find(GO_TO_WORKSPACE).map(shortcuts::accels).unwrap_or_default();
        let ours = self.numbered_workspaces();
        let current = self.current_view();
        for view in order.iter().filter(|v| Some(*v) != current.as_ref()) {
            let keys = match ours.iter().position(|w| w == view) {
                Some(i) => workspace_keys.get(i).and_then(|a| shortcuts::accel_label(a)),
                None if *view == host_key(&profile) => shortcuts::label("go-to-host"),
                None => None,
            };
            let seen = self.view_seen.borrow().get(view).copied().unwrap_or(0);
            let view_name = view.clone();
            let run = Box::new(move |app: &Rc<App>| app.select(&view_name));
            // What the workspace shows in this window: its tab's active pane.
            let preview = self.views.borrow().get(view).and_then(|v| {
                let leaves = panes::leaves(&v.tabs.selected_page()?.child());
                leaves.iter().find(|l| l.has_css_class("active")).or(leaves.first()).map(|l| l.downgrade())
            });
            let title = self.listed_view(view);
            let item =
                palette::Item { title, group: gettext("Workspace"), keys, run, preview, pane: None, shortcut: None };
            items.push((seen, item));
        }
        for p in status.profiles.iter().filter(|p| p.id != profile) {
            let seen = self.profile_seen.borrow().get(&p.id).copied().unwrap_or(0);
            let id = p.id.clone();
            let run = Box::new(move |app: &Rc<App>| app.set_profile(&id, None));
            items.push((
                seen,
                palette::Item {
                    shortcut: None,
                    title: p.name.clone(),
                    group: gettext("Profile"),
                    keys: None,
                    run,
                    preview: None,
                    pane: None,
                },
            ));
        }
        // Those never used keep their order.
        items.sort_by_key(|(seen, _)| std::cmp::Reverse(*seen));
        items.into_iter().map(|(_, item)| item).collect()
    }

    /// Moves the selected tab: a step in the tree in the tab sidebar, else
    /// a place along the tab bar.
    fn move_tab(&self, step: Step) -> bool {
        let Some((tabs, tree)) = self
            .current_view()
            .and_then(|name| self.views.borrow().get(&name).map(|v| (v.tabs.clone(), v.tree.clone())))
        else {
            return false;
        };
        let Some(page) = tabs.selected_page() else { return false };
        if self.mixed_tabs() {
            return self.mixed.step(&page, step);
        }
        if self.window_layout.borrow().tab_sidebar() || self.grouped_tabs() {
            return tree.step(&page, step);
        }
        match step {
            Step::Up => tabs.reorder_backward(&page),
            Step::Down => tabs.reorder_forward(&page),
            Step::In | Step::Out => false,
        }
    }

    /// Shows the sidebar's numbers while the modifiers that go with the
    /// workspaces' digits are held, and the tab sidebar's with the tabs'
    /// digits, and hides them as soon as they aren't.
    /// `state` is from before `key` went down or up.
    fn follow_modifiers(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType, pressed: bool) {
        use gdk::ModifierType as M;
        let mask = M::CONTROL_MASK | M::SHIFT_MASK | M::ALT_MASK | M::SUPER_MASK;
        let held = if pressed { state | shortcuts::modifier_of(key) } else { state - shortcuts::modifier_of(key) };
        let held_for = |id: &str| {
            shortcuts::find(id)
                .and_then(|s| shortcuts::accels(s).into_iter().next())
                .and_then(gtk::accelerator_parse)
                .map(|(_, mods)| mods & mask)
                .is_some_and(|mods| !mods.is_empty() && held & mask == mods)
        };
        if held_for(GO_TO_WORKSPACE) {
            if !self.numbers_shown.get() {
                self.show_numbers(true);
            }
        } else {
            self.hide_numbers();
        }
        if held_for(GO_TO_TAB) {
            if !self.tab_numbers_shown.get() {
                self.show_tab_numbers(true);
            }
        } else {
            self.hide_tab_numbers();
        }
    }

    /// Keys let go of in a menu, which has a surface of its own, never
    /// reach `window`, so the numbers shown while they're held go as soon
    /// as one there has the focus, or a dialog does.
    fn hide_numbers_in_menus(self: &Rc<Self>, window: &gtk::Window) {
        let weak = Rc::downgrade(self);
        window.connect_focus_widget_notify(move |window| {
            let elsewhere = gtk::prelude::GtkWindowExt::focus(window).is_some_and(|f| {
                f.ancestor(gtk::Popover::static_type()).is_some() || f.ancestor(adw::Dialog::static_type()).is_some()
            });
            if let Some(this) = weak.upgrade().filter(|_| elsewhere) {
                this.hide_numbers();
                this.hide_tab_numbers();
            }
        });
    }

    fn hide_tab_numbers(&self) {
        if self.tab_numbers_shown.get() {
            self.show_tab_numbers(false);
        }
    }

    /// The tab sidebar's numbers, the digits that go to its tabs. The tab
    /// bar has none: its tabs go left to right.
    fn show_tab_numbers(&self, on: bool) {
        self.tab_numbers_shown.set(on);
        let current = self.current_view();
        let mixed = self.mixed_tabs();
        for (name, view) in self.views.borrow().iter() {
            view.tree.show_numbers(on && !mixed && current.as_ref() == Some(name));
        }
        self.mixed.show_numbers(on && mixed);
    }

    fn hide_numbers(&self) {
        if self.numbers_shown.get() {
            self.show_numbers(false);
        }
    }

    /// The sidebar rows' numbers: each workspace's digit, and Host's while
    /// its shortcut is the same modifiers with 0.
    fn show_numbers(&self, on: bool) {
        self.numbers_shown.set(on);
        let digits = shortcuts::find(GO_TO_WORKSPACE).map(shortcuts::accels).unwrap_or_default();
        let host_accel = digits.first().map(|first| format!("{}0", first.trim_end_matches('1')));
        let host = shortcuts::find("go-to-host")
            .map(shortcuts::accels)
            .unwrap_or_default()
            .iter()
            .any(|a| host_accel.as_ref().is_some_and(|h| shortcuts::same(a, h)));
        for label in &self.host_numbers {
            label.set_visible(on && host);
        }
        for row in self.workspace_rows.borrow().iter() {
            let numbered = !row.number.label().is_empty();
            row.number.set_visible(on && numbered);
            row.compact_number.set_visible(on && numbered);
        }
    }

    fn install_shortcuts(self: &Rc<Self>) {
        shortcuts::set_chosen(&self.shared.settings.borrow().shortcuts);
        shortcuts::set_left(&self.shared.settings.borrow().shortcuts_left);
        shortcuts::set_after_prefix(&self.shared.settings.borrow().prefix_keys);
        // Capture phase: these must win over VTE and WebKit, which would
        // otherwise swallow every key.
        self.fill_shortcuts();
        self.take_keys(self.window.upcast_ref());
    }

    /// Gives Insulr's shortcuts to `window`: the main window, or a tab's
    /// own window.
    fn take_keys(self: &Rc<Self>, window: &gtk::Window) {
        let controller = gtk::ShortcutController::for_model(&self.window_shortcuts);
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        window.add_controller(controller);

        // While the prefix or a split waits for its key, a pane is being
        // moved or resized, or a switcher is open, every key is for that.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |keys, key, _, state| {
            let Some(this) = weak.upgrade() else { return glib::Propagation::Proceed };
            this.follow_modifiers(key, state, true);
            if this.prefix.borrow().is_some() {
                let event = keys.current_event().and_then(|e| e.downcast::<gdk::KeyEvent>().ok());
                if !this.prefix_key(event.as_ref(), key) {
                    return glib::Propagation::Proceed;
                }
            } else if this.chord.borrow().is_some() {
                this.chord_key(keys, key);
            } else if this.tab_chord.borrow().is_some() {
                this.tab_chord_key(key);
            } else if this.kind_chord.borrow().is_some() {
                this.kind_chord_key(key);
            } else if this.arrange_chord.borrow().is_some() {
                this.arrange_chord_key(key);
            } else if this.moving.borrow().is_some() {
                this.move_key(key);
            } else if this.resizing.borrow().is_some() {
                this.resize_key(key);
            } else if this.switcher.is_open() {
                this.switcher.key(&this, keys.current_event().as_ref(), key);
            } else if this.peek_keys_take(key, state) {
                // Still held, they're for the peek they put away.
            } else if key == gdk::Key::Escape && this.cheatsheet.is_shown() {
                this.cheatsheet.hide();
            } else if key == gdk::Key::Escape && this.expo.is_open() && this.window_takes_escape(keys) {
                // Before the tour, whose step may be the expo, and wherever
                // the focus is.
                this.expo.close();
            } else if key == gdk::Key::Escape && this.tour.is_shown() && this.window_takes_escape(keys) {
                // As its × does, unless Escape is for a dialog or a menu.
                this.tour.put_away();
            } else if !this.run_shifted_digit(keys.current_event()) {
                return glib::Propagation::Proceed;
            }
            glib::Propagation::Stop
        });
        let weak = Rc::downgrade(self);
        keys.connect_key_released(move |_, key, _, state| {
            if let Some(this) = weak.upgrade() {
                this.follow_modifiers(key, state, false);
                this.chord_released(key, state);
                this.tab_chord_released(key, state);
                this.kind_chord_released(key, state);
                this.arrange_chord_released(key, state);
                this.peek_keys_released(key, state);
                this.move_released(key, state);
                this.resize_released(key, state);
                this.cheatsheet.released(key, state);
                this.switcher.released(&this, key, state);
            }
        });
        window.add_controller(keys);
        shortcuts::follow_keys(window);
        // A click leaves a pane being moved where it was, ends a resize,
        // closes a switcher and hides the cheatsheet.
        let clicks = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        clicks.connect_event(move |_, event| {
            if event.event_type() == gdk::EventType::ButtonPress
                && let Some(this) = weak.upgrade()
            {
                this.end_move(false);
                this.end_resize(true);
                this.end_prefix();
                this.end_tab_chord(None);
                this.end_kind_chord(false);
                this.end_arrange_chord(true);
                this.switcher.close();
                this.cheatsheet.hide();
            }
            glib::Propagation::Proceed
        });
        window.add_controller(clicks);
        self.take_side_buttons(window);
    }

    /// The window's shortcuts, as they are now.
    fn fill_shortcuts(self: &Rc<Self>) {
        let mut list = Vec::new();
        for shortcut in SHORTCUTS {
            if !matches!(shortcut.run, Run::Window(_) | Run::Action(_)) {
                continue;
            }
            for (index, accel) in shortcuts::accels(shortcut).iter().enumerate() {
                let this = Rc::downgrade(self);
                list.push(gtk::Shortcut::new(
                    gtk::ShortcutTrigger::parse_string(accel),
                    Some(gtk::CallbackAction::new(move |_, _| match this.upgrade() {
                        Some(this) if this.run_shortcut(shortcut, index) => glib::Propagation::Stop,
                        _ => glib::Propagation::Proceed,
                    })),
                ));
            }
        }
        self.window_shortcuts.splice(0, self.window_shortcuts.n_items(), &list);
        self.fill_menu();
        self.fill_menus();
    }

    /// The tab menu, the tab sidebars' new tab menu and the profile menu,
    /// each item with its keys beside it.
    fn fill_menus(&self) {
        self.menus_offer_local.set(self.offers_local());
        let section = |items: &[(&str, &str, Option<&str>)]| {
            let section = gio::Menu::new();
            for (label, action, target) in items {
                let item = gio::MenuItem::new(Some(label), None);
                item.set_action_and_target_value(Some(action), target.map(|t| t.to_variant()).as_ref());
                section.append_item(&item);
            }
            shortcuts::with_keys(&section)
        };
        // A tab bar keeps the menu it made of the tab menu. A menu told of
        // each item going and coming loses track of its submenus, and GTK
        // warns of each ("duplicate child name in GtkStack"): the bars'
        // have no model while this one is filled again.
        let mut kept = Vec::new();
        for view in self.views.borrow().values() {
            bar_menus(view.bar.upcast_ref(), &self.tab_menu, &mut kept);
        }
        for menu in &kept {
            menu.set_menu_model(None::<&gio::MenuModel>);
        }
        self.tab_menu.remove_all();
        let first = section(&[
            (&gettext("Rename…"), "win.rename-tab", None),
            // Translators: It's indented under the tab, as its child.
            (&gettext("New Tab Under It"), "win.new-child-tab", None),
            (&gettext("New Tab Beside It"), "win.new-sibling-tab", None),
            (&gettext("Equal Pane Sizes"), "win.equalize-tab", None),
            (&gettext("Rotate Panes Clockwise"), "win.rotate-tab", None),
            (&gettext("Rotate Panes Anticlockwise"), "win.rotate-tab-back", None),
        ]);
        // How the tab's panes are arranged, and where its main pane is:
        // radio buttons of our own, for the menu to stay open as one is
        // picked (see `arrange_menu`).
        let arrange = gio::Menu::new();
        let choices = gio::MenuItem::new(None, None);
        choices.set_attribute_value("custom", Some(&ARRANGE_MENU.to_variant()));
        arrange.append_item(&choices);
        first.append_submenu(Some(&pgettext("an action", "Arrange")), &arrange);
        let pop_out = section(&[(&gettext("Pop Out to a Window"), "win.pop-out-tab", None)]);
        first.append_item(&gio::MenuItem::from_model(&pop_out, 0));
        self.tab_menu.append_section(None, &first);
        let colors = gio::Menu::new();
        colors.append_section(None, &panes::color_menu(&format!("win.{TAB_COLOR}"), "win.choose-tab-color"));
        self.tab_menu.append_section(None, &{
            let section = gio::Menu::new();
            section.append_submenu(Some(&gettext("Color")), &colors);
            section
        });
        self.tab_menu.append_section(None, &self.layouts_menu);
        self.tab_menu.append_section(None, &self.window_menu);
        self.tab_menu.append_section(None, &section(&[(&pgettext("an action", "Close"), "win.close-tab", None)]));
        self.fill_window_menu();
        for menu in &kept {
            menu.set_menu_model(Some(&self.tab_menu));
        }

        // What the header's buttons offer when held, and their keys.
        let [new_menu, right_menu, down_menu] = &self.hold_menus;
        let made = self.new_panes();
        let tabs: Vec<(String, String)> = made.iter().map(|m| (m.new_tab(), m.target())).collect();
        let tabs: Vec<(&str, &str, Option<&str>)> =
            tabs.iter().map(|(label, kind)| (label.as_str(), "win.new-tab", Some(kind.as_str()))).collect();
        new_menu.remove_all();
        new_menu.append_section(None, &section(&tabs));
        new_menu.append_section(None, &self.new_tab_layouts);
        for (menu, dir) in [(right_menu, Direction::Right), (down_menu, Direction::Down)] {
            let items: Vec<(String, String)> = made
                .iter()
                .map(|m| (panes::on_side(&m.label(), dir), format!("{}:{}", m.target(), dir.name())))
                .collect();
            let items: Vec<(&str, &str, Option<&str>)> =
                items.iter().map(|(label, target)| (label.as_str(), "win.split", Some(target.as_str()))).collect();
            menu.remove_all();
            menu.append_section(None, &section(&items));
        }
        let first = SPLIT_KINDS[0].called(Called::A);
        for (button, id) in &self.header_tools {
            button.set_tooltip_text(Some(&tool_tip(id, &first)));
        }
        let new_panes = gio::Menu::new();
        new_panes.append_section(None, right_menu);
        new_panes.append_section(None, down_menu);
        let made_here = gio::Menu::new();
        made_here.append_submenu(Some(&gettext("New Pane")), &new_panes);
        made_here.append_submenu(Some(&gettext("New Tab")), new_menu);
        made_here
            .append_item(&gio::MenuItem::from_model(&section(&[(&gettext("New Window"), "win.new-window", None)]), 0));
        // Without their model meanwhile, as the tab bars' menus above.
        let adds: Vec<gtk::PopoverMenu> = [self.add.popover(), self.compact.add.popover()]
            .into_iter()
            .flatten()
            .filter_map(|popover| popover.downcast().ok())
            .collect();
        for popover in &adds {
            popover.set_menu_model(None::<&gio::MenuModel>);
        }
        self.add_menu.remove_all();
        self.add_menu.append_section(None, &made_here);
        self.add_menu.append_section(
            None,
            &section(&[
                (&gettext("New Workspace…"), "win.new-workspace", None),
                (&gettext("New Profile…"), "win.new-profile", None),
            ]),
        );
        for popover in &adds {
            popover.set_menu_model(Some(&self.add_menu));
        }

        self.tab_new_menu.remove_all();
        // Terminals have entries of their own below.
        let kinds: Vec<(String, String)> =
            made.iter().filter(|m| **m != NewPane::Kind(Kind::Terminal)).map(|m| (m.new_tab(), m.target())).collect();
        let kinds: Vec<(&str, &str, Option<&str>)> =
            kinds.iter().map(|(label, target)| (label.as_str(), "win.new-tab", Some(target.as_str()))).collect();
        self.tab_new_menu.append_section(None, &section(&kinds));
        let mut chords = HashMap::new();
        for menu in [new_menu, right_menu, down_menu, &self.tab_new_menu] {
            self.chords_of(menu.upcast_ref(), &mut chords);
        }
        *self.chords.borrow_mut() = chords;
        self.tab_new_menu.append_section(None, &self.new_tab_layouts);
        self.tab_new_menu.append_section(
            None,
            &section(&[
                // Translators: It's indented under this tab, as its child.
                (&gettext("New Terminal Tab Under This One"), "win.new-child-tab", None),
                (&gettext("New Terminal Tab Beside This One"), "win.new-sibling-tab", None),
            ]),
        );

        let profiles = section(&[
            (&gettext("New Profile…"), "win.new-profile", None),
            (&gettext("Edit Profile…"), "win.edit-profile", None),
            (&gettext("Delete Profile…"), "win.delete-profile", None),
        ]);
        self.manage_profiles.remove_all();
        for i in 0..profiles.n_items() {
            self.manage_profiles.append_item(&gio::MenuItem::from_model(&profiles, i));
        }
    }

    /// Runs the digit shortcut that `event` is where GTK's own matching
    /// misses it (see `shortcuts::shifted_digit`), a pane's own too.
    fn run_shifted_digit(self: &Rc<Self>, event: Option<gdk::Event>) -> bool {
        let shortcut =
            event.and_then(|e| e.downcast::<gdk::KeyEvent>().ok()).and_then(|e| shortcuts::shifted_digit(&e));
        let Some((shortcut, index)) = shortcut else { return false };
        let Run::Pane(action) = shortcut.run else { return self.run_shortcut(shortcut, index) };
        let target = shortcut.digits.then(|| (index as i32).to_variant());
        self.focus_widget().is_some_and(|f| f.activate_action(action, target.as_ref()).is_ok())
    }

    /// Whether the shortcut did something; when not, its key goes on to
    /// the pane.
    fn run_shortcut(self: &Rc<Self>, shortcut: &Shortcut, index: usize) -> bool {
        // Keys pressed during a keyboard split pick its kind of pane, and
        // dialogs (the palette, Preferences) keep theirs.
        let focus = self.focus_widget();
        if focus.as_ref().is_some_and(|f| f.ancestor(adw::Dialog::static_type()).is_some())
            || self.chord.borrow().is_some()
            || self.tab_chord.borrow().is_some()
            || self.kind_chord.borrow().is_some()
            || self.arrange_chord.borrow().is_some()
            || self.moving.borrow().is_some()
            || self.resizing.borrow().is_some()
            || self.prefix.borrow().is_some()
            || self.switcher.is_open()
        {
            return false;
        }
        // A line of text of Insulr's own, such as Find's, keeps the keys it
        // moves and deletes with.
        let accel = shortcuts::accels(shortcut).into_iter().nth(index);
        if focus.as_ref().is_some_and(|f| f.is::<gtk::Text>()) && accel.is_some_and(|a| shortcuts::edits_text(&a)) {
            return false;
        }
        // The panes they've been given to, unless they're what takes them
        // back, while the program there has focus. On the pane's header or
        // an application pane's launcher, keys such as Ctrl+Tab would only
        // move focus between their buttons.
        // A pane that keeps them all keeps those too. A program given every
        // key it asked for has them while its window has the keyboard.
        if ![PASS_SHORTCUTS, PANE_TAKES_KEYS, PANE_KEEPS_KEYS].contains(&shortcut.id) {
            let leaf = focus.as_ref().and_then(panes::leaf_of);
            let keeps = leaf.as_ref().is_some_and(panes::keeps_keys);
            let left = leaf.as_ref().zip(focus.as_ref()).is_some_and(|(l, f)| {
                let kind = shortcut_kind(l);
                panes::in_program(l, f)
                    && (panes::takes_keys(l)
                        || shortcuts::left_to(shortcut).contains(&kind)
                        || app::program_has_keys(l))
            });
            if !keeps && (left || self.shared.settings.borrow().pass_shortcuts) {
                return false;
            }
        }
        match shortcut.run {
            Run::Window(f) => f(self, index),
            Run::Action(name) => self.activate(name),
            Run::Pane(_) => false,
        }
    }

    /// Activates window action `name` if it's enabled now.
    fn activate(&self, name: &str) -> bool {
        let enabled = self.actions.lookup_action(name).is_some_and(|a| a.is_enabled());
        enabled && WidgetExt::activate_action(&self.window, &format!("win.{name}"), None).is_ok()
    }

    /// Gives shortcut `id` these accelerators, or with `None` its defaults.
    pub fn set_shortcut(self: &Rc<Self>, id: &str, accels: Option<Vec<String>>) {
        let result = {
            let mut settings = self.shared.settings.borrow_mut();
            let default = shortcuts::find(id).map(|s| s.accels.split_whitespace().collect::<Vec<_>>().join(" "));
            match accels.map(|a| a.join(" ")) {
                Some(accels) if Some(&accels) != default.as_ref() => settings.shortcuts.insert(id.to_string(), accels),
                _ => settings.shortcuts.remove(id),
            };
            shortcuts::set_chosen(&settings.shortcuts);
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
        for app in self.shared.windows() {
            app.fill_shortcuts();
            app.show_pass_shortcuts();
            app.apply_sidebar();
            app.update_profile_menu();
        }
    }

    /// Leaves shortcut `id`'s keys to these kinds of pane, or with `None`
    /// to its default ones.
    /// Gives shortcut `id` these keys after the prefix, or with `None` its
    /// defaults.
    pub fn set_prefix_keys(&self, id: &str, keys: Option<Vec<String>>) {
        let result = {
            let mut settings = self.shared.settings.borrow_mut();
            let default = shortcuts::find(id).map(|s| shortcuts::after_prefix_default(s).to_string());
            match keys.map(|k| k.join(" ")) {
                Some(keys) if Some(&keys) != default.as_ref() => settings.prefix_keys.insert(id.to_string(), keys),
                _ => settings.prefix_keys.remove(id),
            };
            shortcuts::set_after_prefix(&settings.prefix_keys);
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
    }

    pub fn set_shortcut_left(&self, id: &str, kinds: Option<Vec<String>>) {
        let result = {
            let mut settings = self.shared.settings.borrow_mut();
            let default = shortcuts::find(id).map(|s| s.left_to.split_whitespace().collect::<Vec<_>>().join(" "));
            match kinds.map(|k| k.join(" ")) {
                Some(kinds) if Some(&kinds) != default.as_ref() => {
                    settings.shortcuts_left.insert(id.to_string(), kinds)
                }
                _ => settings.shortcuts_left.remove(id),
            };
            shortcuts::set_left(&settings.shortcuts_left);
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
    }

    /// Keeps every Insulr shortcut in `leaf`, those left to its kind of pane
    /// too, or leaves them again.
    fn toggle_keeps_keys(&self, leaf: &gtk::Widget) {
        let on = !panes::keeps_keys(leaf);
        if on && panes::takes_keys(leaf) {
            self.toggle_takes_keys(leaf);
        }
        if on {
            app::take_back_program_keys(leaf);
        }
        let keys = shortcuts::label(PANE_KEEPS_KEYS);
        panes::set_keeps_keys(leaf, on, keys.as_deref());
        if let Some(toast) = self.pass_toast.take() {
            toast.dismiss();
        }
        if on {
            let message = match keys {
                Some(keys) => {
                    gettext!("Every shortcut stays with Insulr in this pane now. {keys} leaves them again.", keys)
                }
                None => gettext(
                    "Every shortcut stays with Insulr in this pane now. The button in its header leaves them again.",
                ),
            };
            let toast = crate::dialogs::plain_toast(&message).timeout(6).build();
            self.toasts.add_toast(toast.clone());
            *self.pass_toast.borrow_mut() = Some(toast);
        }
    }

    /// Gives `leaf` Insulr's shortcuts, or takes them back. In a pane whose
    /// program asks for every key, that's the program's to have.
    fn toggle_takes_keys(&self, leaf: &gtk::Widget) {
        if let Some(on) = app::toggle_program_keys(leaf) {
            if !on && panes::takes_keys(leaf) {
                panes::set_takes_keys(leaf, false, None);
            }
            if on && panes::keeps_keys(leaf) {
                self.toggle_keeps_keys(leaf);
            }
            if let Some(toast) = self.pass_toast.take() {
                toast.dismiss();
            }
            if on {
                let keys = shortcuts::label(PANE_TAKES_KEYS);
                let message = match keys {
                    Some(keys) => gettext!(
                        "The program has every key now, Insulr's shortcuts and the desktop's. {keys} takes them back.",
                        keys,
                    ),
                    None => gettext("The program has every key now, Insulr's shortcuts and the desktop's."),
                };
                let toast = crate::dialogs::plain_toast(&message).timeout(6).build();
                self.toasts.add_toast(toast.clone());
                *self.pass_toast.borrow_mut() = Some(toast);
            }
            return;
        }
        let on = !panes::takes_keys(leaf);
        if on && panes::keeps_keys(leaf) {
            self.toggle_keeps_keys(leaf);
        }
        let keys = shortcuts::label(PANE_TAKES_KEYS);
        panes::set_takes_keys(leaf, on, keys.as_deref());
        if let Some(toast) = self.pass_toast.take() {
            toast.dismiss();
        }
        if on {
            let message = match keys {
                Some(keys) => gettext!("Shortcuts go to this pane now. {keys} takes them back.", keys),
                None => gettext("Shortcuts go to this pane now. The keyboard button in its header takes them back."),
            };
            let toast = crate::dialogs::plain_toast(&message).timeout(6).build();
            self.toasts.add_toast(toast.clone());
            *self.pass_toast.borrow_mut() = Some(toast);
        }
    }

    /// The main menu, each item with its keys beside it.
    fn fill_menu(&self) {
        let section = |items: &[(&str, &str)]| {
            let section = gio::Menu::new();
            for (label, action) in items {
                let item = gio::MenuItem::new(Some(label), Some(&format!("win.{action}")));
                if let Some(keys) = shortcuts::menu_accel(&format!("win.{action}"), None) {
                    item.set_attribute_value("accel", Some(&keys.to_variant()));
                }
                section.append_item(&item);
            }
            section
        };
        self.menu.remove_all();
        let theme = gio::Menu::new();
        let theme_item = gio::MenuItem::new(None, None);
        theme_item.set_attribute_value("custom", Some(&"theme".to_variant()));
        theme.append_item(&theme_item);
        self.menu.append_section(None, &theme);
        // Rebuilding the menu took the switch out with its old place.
        if self.theme.parent().is_some() {
            self.theme.unparent();
        }
        self.main_menu.add_child(&self.theme, "theme");
        self.menu.append_section(None, &section(&[(&gettext("New Window"), "new-window")]));
        self.menu.append_section(
            None,
            &section(&[
                (&gettext("Workspace Settings…"), "workspace-settings"),
                (&gettext("Rename Tab…"), "rename-tab"),
                (&gettext("Delete Workspace…"), "delete-workspace"),
            ]),
        );
        let tools = section(&[
            (&gettext("Command Palette"), "palette"),
            (&gettext("Resource Usage"), "resource-usage"),
            (&gettext("Fullscreen"), "fullscreen"),
            (&gettext("Restore Maximized Panes"), "restore-panes"),
            (&gettext("Synchronize Input"), SYNC_INPUT),
            (&gettext("Send Shortcuts to Every Pane"), PASS_SHORTCUTS),
        ]);
        self.menu.append_section(None, &tools);
        self.menu.append_section(
            None,
            &section(&[
                (&gettext("Preferences"), "preferences"),
                (&gettext("Keyboard Shortcuts"), "shortcuts"),
                // Translators: insulrd is a program.
                (&gettext("Restart insulrd"), RESTART_DAEMON),
                (&gettext("Copy Debug Info"), COPY_DEBUG_INFO),
                (&gettext("Set Up Insulr"), "setup"),
                (&gettext("Tour"), "tour"),
                (&gettext("About Insulr"), ABOUT),
                (&pgettext("an action", "Quit"), "quit"),
            ]),
        );
    }

    /// While on, Insulr's shortcuts reach the focused pane instead, all
    /// but the one that turns this off, in every window.
    fn set_pass_shortcuts(&self, on: bool) {
        let result = {
            let mut settings = self.shared.settings.borrow_mut();
            settings.pass_shortcuts = on;
            settings.save()
        };
        if let Err(e) = result {
            self.toast(&e);
        }
        for app in self.shared.windows() {
            app.show_pass_shortcuts();
        }
        if let Some(toast) = self.pass_toast.take() {
            toast.dismiss();
        }
        if on {
            let message = match shortcuts::label(PASS_SHORTCUTS) {
                Some(keys) => gettext!("Shortcuts go to the pane now. {keys} takes them back.", keys),
                None => gettext("Shortcuts go to the pane now. The keyboard button in the header takes them back."),
            };
            let toast = crate::dialogs::plain_toast(&message).timeout(6).build();
            self.toasts.add_toast(toast.clone());
            *self.pass_toast.borrow_mut() = Some(toast);
        }
    }

    fn show_pass_shortcuts(&self) {
        let on = self.shared.settings.borrow().pass_shortcuts;
        self.pass_action.set_state(&on.to_variant());
        self.pass_indicator.set_visible(on);
        self.pass_indicator.set_tooltip_text(Some(&match shortcuts::label(PASS_SHORTCUTS) {
            Some(keys) => {
                gettext!("Insulr's shortcuts go to the pane. Click or press {keys} to take them back.", keys)
            }
            None => gettext("Insulr's shortcuts go to the pane. Click to take them back."),
        }));
    }

    /// Shift+F9 and the tab sidebar's button: shows or hides it.
    fn toggle_tab_sidebar(&self) -> bool {
        if !self.window_layout.borrow().tab_sidebar() || self.tabs_in_sidebar() {
            return false;
        }
        self.set_tab_sidebar(|l| l.tab_sidebar_hidden = !l.tab_sidebar_hidden);
        true
    }

    /// Changes how the window's tab sidebar is.
    fn set_tab_sidebar(&self, f: impl FnOnce(&mut Layout)) {
        self.set_layout(f);
        self.show_tab_sidebar();
    }

    /// Each workspace's tabs along the top or in a sidebar on either side,
    /// shown or hidden, as chosen.
    fn show_tab_sidebar(&self) {
        let focused = self.focus_in_sidebar();
        // Listed under their workspaces in the sidebar, they're in neither
        // the tab sidebar nor the bar.
        let under = self.tabs_in_sidebar();
        let (placed, hidden, right) = {
            let layout = self.window_layout.borrow();
            (layout.tab_sidebar(), layout.tab_sidebar_hidden, layout.tab_sidebar_right())
        };
        let on = placed && !under;
        self.tab_sidebar_action.set_state(&placed.to_variant());
        self.tab_sidebar_right_action.set_state(&right.to_variant());
        self.tab_sidebar_right_action.set_enabled(placed);
        self.tour.set_side(right || !on);
        self.end_peek(SidebarOf::Tabs);
        let width = self.tab_sidebar_width();
        for view in self.views.borrow().values() {
            view.peek.hold(&view.sidebar, &view.split, on && hidden, width);
            view.peek.set_right(right);
            view.sidebar.set_visible(on);
            view.bar.set_visible(!on && !under);
            tablist::set_side(&view.split, right);
        }
        self.place_tab_lists();
        self.mixed.set_shown(self.mixed_tabs());
        self.sidebar_new_tab.set_visible(under);
        self.place_sidebar_buttons();
        // What agents said is in tabs' titles only in the tab bar.
        let roots: Vec<gtk::Widget> = self
            .views
            .borrow()
            .values()
            .flat_map(|v| (0..v.tabs.n_pages()).map(|i| v.tabs.nth_page(i).child()).collect::<Vec<_>>())
            .collect();
        for root in roots {
            marks::mark_tab(&root);
        }
        self.leave_hidden(focused);
    }

    /// Synchronizes input across the visible tab's terminals, or stops.
    fn toggle_sync(&self) {
        let Some(root) = self.tab_root() else { return };
        let on = !panes::syncs(&root);
        let left_out = panes::left_unsynced(&root);
        if on && !panes::can_sync(&root) {
            self.show_sync();
            self.toast(
                match left_out.is_empty() {
                    true => gettext("This tab has no terminals to synchronize."),
                    false => gettext(
                        "Synchronize Input reaches the built-in terminal, and others that insulrd keeps. This tab has \
                     neither.",
                    ),
                }
                .as_str(),
            );
            return;
        }
        panes::set_sync(&root, on);
        self.show_sync();
        if !on {
            return;
        }
        let profile = self.view_profile_of(&panes::view_of(&root).unwrap_or_default());
        let scope = profile.settings.borrow().sync_scope;
        let tabs = panes::synced_tabs(&root, scope, &|leaf| typing::in_profile(leaf, &profile.settings));
        let reach = match (scope, tabs) {
            (SyncScope::Tab, _) => gettext("Typing in one of this tab's terminals now types in all of them."),
            (SyncScope::Workspace, 1) => gettext(
                "Typing in one of this tab's terminals now types in all of them, and in those of any other tab of \
                 this workspace that synchronizes input.",
            ),
            (_, 1) => gettext(
                "Typing in one of this tab's terminals now types in all of them, and in those of any other tab that \
                 synchronizes input.",
            ),
            (SyncScope::Workspace, n) => ngettext!(
                "Typing in one of this tab's terminals now types in those of the {n} tab of this workspace that \
                 synchronizes input.",
                "Typing in one of this tab's terminals now types in those of the {n} tabs of this workspace that \
                 synchronize input.",
                n,
            ),
            (_, n) => ngettext!(
                "Typing in one of this tab's terminals now types in those of the {n} tab that synchronizes input.",
                "Typing in one of this tab's terminals now types in those of the {n} tabs that synchronize input.",
                n,
            ),
        };
        // Those behind another in a stack have its number.
        let mut numbers: Vec<usize> = left_out.iter().filter_map(panes::number).collect();
        numbers.sort_unstable();
        numbers.dedup();
        let left_out = match &numbers[..] {
            [] => gettext("The SYNC chip in a terminal's header leaves it out."),
            numbers => ngettext!(
                "Pane {numbers} is left out, as insulrd doesn't keep it.",
                "Panes {numbers} are left out, as insulrd doesn't keep them.",
                numbers.len(),
                numbers = crate::dialogs::and_list(&numbers.iter().map(usize::to_string).collect::<Vec<_>>()),
            ),
        };
        self.toast(&i18n::sentences(&[reach, left_out]));
    }

    fn show_sync(&self) {
        let on = self.tab_root().is_some_and(|root| panes::syncs(&root));
        self.sync_action.set_state(&on.to_variant());
        self.show_scrolling();
    }

    /// The tab menu's switches as the tab it's opened on, else the one
    /// shown, has them: how it's arranged, and its color. The header
    /// bar's button shows how the tab shown is arranged.
    fn show_scrolling(&self) {
        let page = self.menu_page.borrow().clone();
        let root = page.map(|p| p.child()).or_else(|| self.tab_root());
        let how = root.as_ref().map(panes::arranged);
        let scrolls = how.is_some_and(|how| how.arrangement == Arrangement::Scroll);
        self.scrolling_action.set_state(&scrolls.to_variant());
        let color = root.as_ref().and_then(panes::tab_color).unwrap_or_default();
        self.tab_color_action.set_state(&color.to_variant());
        let shown = self.tab_root().map(|root| panes::arranged(&root)).unwrap_or_default();
        self.arrange_glyph.set(shown);
        self.show_equalize();
        // Translators: {arrangement} is one of the arrangements by its name,
        // such as "Grid".
        let tip = gettext!("Arrange the tab's panes: now {arrangement}", arrangement = shown.arrangement.label());
        let tip = shortcuts::hinted(tip, ARRANGE);
        if self.arrange_button.tooltip_text().as_deref() != Some(tip.as_str()) {
            self.arrange_button.set_tooltip_text(Some(&tip));
        }
        // The sides a main pane can be on, only while the tab has one.
        if let Some(sides) = self.arrange_choices.first_child().and_then(|c| c.next_sibling()) {
            sides.set_visible(shown.arrangement.has_main());
        }
        if let Some(root) = self.tab_root() {
            self.arrange_rows.show(&root);
        }
        for choice in std::iter::successors(self.arrange_choices.first_child(), |c| c.next_sibling()) {
            if let Some(about) = choice.downcast_ref::<gtk::Label>().filter(|l| l.widget_name() == ARRANGE_ABOUT) {
                about.set_label(&settings::arrangement_about(shown.arrangement).get());
            }
            for card in std::iter::successors(choice.first_child(), |c| c.next_sibling()) {
                let Some(card) = card.downcast_ref::<gtk::ToggleButton>() else { continue };
                let name = card.widget_name();
                let on =
                    name == shown.arrangement.name() || (shown.arrangement.has_main() && name == shown.side.name());
                if card.is_active() != on {
                    card.set_active(on);
                }
            }
        }
    }

    /// Arranges the tab whose root is `root` as `to`, with a main pane as
    /// it had one, else as the profile starts one, and keeps the focus on
    /// its active pane.
    fn arrange_root(&self, root: &gtk::Widget, to: Arrangement) {
        panes::arrange_tab(root, Arranged { arrangement: to, ..panes::arranged(root) });
        self.after_arranging(root);
    }

    /// Shows how the tab whose root is `root` is arranged now, and has its
    /// active pane keep the focus. While a menu or the arrange button's
    /// pictures have the focus, it stays there, as a menu closes when the
    /// focus leaves it: the pane gets it once they close.
    fn after_arranging(&self, root: &gtk::Widget) {
        self.tour.happened(tour::ARRANGE);
        self.show_scrolling();
        if self.focus_in(&[gtk::Popover::static_type()]) {
            self.focus_waits.set(true);
            return;
        }
        if root.is_mapped()
            && let Some(leaf) = active_of(root)
        {
            panes::focus(&leaf);
        }
    }

    /// Whether the keyboard focus is in something of one of `kinds` that's
    /// showing: a menu a bar keeps for its next opening still has the
    /// focus that was in it, hidden.
    fn focus_in(&self, kinds: &[glib::Type]) -> bool {
        self.focus_widget().is_some_and(|focus| {
            kinds.iter().any(|kind| focus.ancestor(*kind).is_some_and(|holder| holder.is_mapped()))
        })
    }

    /// Gives the active pane of the tab shown the focus `after_arranging`
    /// left for it, now that what arranged its tab has closed, unless
    /// something the menu opened as it closed has the focus by now.
    fn focus_waiting(&self) {
        let taken = self.focus_in(&[gtk::Popover::static_type(), adw::Dialog::static_type()]);
        if self.focus_waits.take()
            && !taken
            && let Some(leaf) = self.tab_leaf()
            && !(stray(self.focus_widget().as_ref()) && self.back_to_opener())
        {
            panes::focus(&leaf);
        }
    }

    /// Gives a pane the keyboard focus that a popover or a dialog closing in
    /// `window` leaves nowhere, on a button, or outside the panes: GTK hands
    /// it to the popover's parent, or the first thing above that takes it,
    /// which for a menu over a terminal is the split between panes, and in
    /// a pane's header or the header bar is the button that opened it, so
    /// what was typed next went nowhere. The pane the popover was in gets
    /// it, else the active pane, unless something the popover opened, such
    /// as a dialog or an entry, has it by then. A dialog hands it on the
    /// same way as it closes. What a key opened the popover on, a button or
    /// a row Tab or the arrows went to, has it again instead.
    fn hand_back_focus(self: &Rc<Self>, window: &gtk::Window) {
        type Pane = Option<glib::WeakRef<gtk::Widget>>;
        let held: Rc<RefCell<Pane>> = Rc::default();
        // While a dialog opened from a popover is up, the pane that was in,
        // if it was in one.
        let opener: Rc<RefCell<Option<Pane>>> = Rc::default();
        let presses = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let weak = Rc::downgrade(self);
        presses.connect_event(move |_, event| {
            let Some(this) = weak.upgrade() else { return glib::Propagation::Proceed };
            match event.event_type() {
                gdk::EventType::KeyPress => this.by_key.set(true),
                gdk::EventType::ButtonPress | gdk::EventType::TouchBegin => {
                    this.by_key.set(false);
                    // A key took it to a row, where a click never leaves it.
                    if this.focused_row().is_some() {
                        this.focus_pane(None);
                    }
                }
                _ => {}
            }
            glib::Propagation::Proceed
        });
        window.add_controller(presses);
        // What had the focus last outside popovers.
        let last: RefCell<glib::WeakRef<gtk::Widget>> = RefCell::default();
        let (weak, opened) = (Rc::downgrade(self), opener.clone());
        window.connect_focus_widget_notify(move |window| {
            let focus = gtk::prelude::GtkWindowExt::focus(window);
            let now = focus.as_ref().filter(|f| in_popover(f)).map(|f| f.downgrade());
            let entered = now.is_some() && held.borrow().is_none();
            if let Some(this) = weak.upgrade().filter(|_| entered) {
                let on = focus.as_ref().and_then(outer_popover).and_then(|popover| popover.parent());
                let from = last.borrow().upgrade().filter(|_| this.by_key.get());
                let from = from.zip(on).filter(|(from, on)| from == on || from.is_ancestor(on) || on.is_ancestor(from));
                this.menu_opener.replace(from.map(|(from, _)| from.downgrade()).unwrap_or_default());
            }
            if let Some(focus) = focus.as_ref().filter(|_| now.is_none()) {
                last.replace(focus.downgrade());
            }
            let Some(left) = held.replace(now).and_then(|w| w.upgrade()) else { return };
            if focus.as_ref().is_some_and(in_popover) {
                return;
            }
            let leaf = panes::leaf_of(&left).map(|l| l.downgrade());
            let in_dialog = left.ancestor(adw::Dialog::static_type()).is_some();
            let (weak, window, opened) = (weak.clone(), window.downgrade(), opened.clone());
            glib::idle_add_local_once(move || {
                let (Some(this), Some(window)) = (weak.upgrade(), window.upgrade()) else { return };
                if window.property::<Option<adw::Dialog>>("visible-dialog").is_some() {
                    if !in_dialog {
                        opened.replace(Some(leaf));
                    }
                    return;
                }
                if stray(gtk::prelude::GtkWindowExt::focus(&window).as_ref()) && !this.back_to_opener() {
                    this.focus_pane(leaf);
                }
            });
        });
        // A dialog gives the focus back to what had it before. When that's
        // gone, as a row of a list filled again is, or doesn't take it, as
        // the box a right-click menu is on, the focus is still in the
        // dialog now that it's closing. Left there, GTK would give it to
        // the first thing in the window as the dialog goes, which can be a
        // row of the sidebar, and that would show the row's workspace. A
        // button clicked to open it, as the queue's, doesn't keep the focus
        // the click gave it.
        let weak = Rc::downgrade(self);
        let clicked: Cell<Option<bool>> = Cell::new(None);
        window.connect_notify_local(Some("visible-dialog"), move |window, _| {
            let Some(this) = weak.upgrade() else { return };
            let open = window.property::<gio::ListModel>("dialogs");
            let focus = gtk::prelude::GtkWindowExt::focus(window);
            let closed = focus
                .as_ref()
                .and_then(|f| f.ancestor(adw::Dialog::static_type()))
                .is_some_and(|dialog| !open.iter::<adw::Dialog>().flatten().any(|d| d == dialog));
            if let Some(dialog) = window.property::<Option<adw::Dialog>>("visible-dialog") {
                if closed {
                    this.focus_over(&dialog);
                }
                clicked.set(clicked.get().or(Some(!this.by_key.get())));
                return;
            }
            let opener = opener.take();
            let clicked = clicked.take() == Some(true);
            if closed || focus.is_none() || (opener.is_some() || clicked) && stray(focus.as_ref()) {
                this.focus_pane(opener.flatten());
            }
        });
    }

    /// Gives `leaf` the keyboard focus while it shows, else the active pane.
    fn focus_pane(&self, leaf: Option<glib::WeakRef<gtk::Widget>>) {
        let leaf = leaf.and_then(|l| l.upgrade()).filter(|l| l.is_mapped()).or_else(|| self.tab_leaf());
        if let Some(leaf) = leaf {
            panes::focus(&leaf);
        }
    }

    /// The tab a context menu is open on, else the selected tab, for what
    /// the menu does while it stays open.
    fn menu_tab(&self) -> Option<adw::TabPage> {
        let tabs = self.current_tabs()?;
        let page = self.menu_page.borrow().clone();
        page.filter(|p| (0..tabs.n_pages()).any(|i| &tabs.nth_page(i) == p)).or_else(|| tabs.selected_page())
    }

    /// What a tab's menu has under Arrange: a radio button for each
    /// arrangement, and in a tab with a main pane, one for each side it
    /// can be on. They're the menu's tab's as the menu shows them, and
    /// picking one leaves the menu open, where an item of the menu's own
    /// would close it.
    pub fn arrange_menu(app: &Weak<App>) -> gtk::Widget {
        let radio = |label: &str, group: Option<&gtk::CheckButton>| {
            let radio = gtk::CheckButton::builder().label(label).build();
            radio.set_group(group);
            radio
        };
        let menu = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .name(ARRANGE_MENU)
            .css_classes(["arrange-menu"])
            .build();
        let sides = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        sides.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let mut ways: Vec<(Arrangement, gtk::CheckButton)> = Vec::new();
        for &to in Arrangement::ALL {
            let title = settings::arrangement_title(to).get();
            let radio = radio(&title, ways.first().map(|(_, first)| first));
            // What each does, under its name.
            let named = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
            named.append(&gtk::Label::builder().label(title).xalign(0.0).build());
            named.append(
                &gtk::Label::builder()
                    .label(settings::arrangement_about(to).get())
                    .xalign(0.0)
                    .wrap(true)
                    .max_width_chars(36)
                    .css_classes(["caption", "dim-label"])
                    .build(),
            );
            radio.set_child(Some(&named));
            menu.append(&radio);
            ways.push((to, radio));
        }
        let mut on: Vec<(MainSide, gtk::CheckButton)> = Vec::new();
        for &side in MainSide::ALL {
            let label = match side {
                MainSide::Left => gettext("Main Pane on the Left"),
                MainSide::Top => gettext("Main Pane at the Top"),
                MainSide::Right => gettext("Main Pane on the Right"),
                MainSide::Bottom => gettext("Main Pane at the Bottom"),
            };
            let radio = radio(&label, on.first().map(|(_, first)| first));
            sides.append(&radio);
            on.push((side, radio));
        }
        menu.append(&sides);
        // As the tab is arranged now, without that counting as a pick.
        let showing = Rc::new(Cell::new(false));
        let show = {
            let (weak, showing, sides) = (app.clone(), showing.clone(), sides.downgrade());
            let (ways, on) = (ways.clone(), on.clone());
            Rc::new(move || {
                let Some(how) =
                    weak.upgrade().and_then(|this| this.menu_tab()).map(|page| panes::arranged(&page.child()))
                else {
                    return;
                };
                showing.set(true);
                for (to, radio) in &ways {
                    radio.set_active(*to == how.arrangement);
                }
                for (side, radio) in &on {
                    radio.set_active(*side == how.side);
                }
                if let Some(sides) = sides.upgrade() {
                    sides.set_visible(how.arrangement.has_main());
                }
                showing.set(false);
            })
        };
        let pick = |radio: &gtk::CheckButton, how: Rc<dyn Fn(Arranged) -> Option<Arranged>>| {
            // The menu alone keeps `show`, which has the buttons.
            let (weak, showing, show) = (app.clone(), showing.clone(), Rc::downgrade(&show));
            radio.connect_toggled(move |radio| {
                if !radio.is_active() || showing.get() {
                    return;
                }
                let Some(this) = weak.upgrade() else { return };
                let Some(root) = this.menu_tab().map(|page| page.child()) else { return };
                if let Some(to) = how(panes::arranged(&root)) {
                    panes::arrange_tab(&root, to);
                    this.after_arranging(&root);
                }
                if let Some(show) = show.upgrade() {
                    show();
                }
            });
        };
        for (to, radio) in &ways {
            let to = *to;
            pick(radio, Rc::new(move |now| Some(Arranged { arrangement: to, ..now })));
        }
        for (side, radio) in &on {
            let side = *side;
            pick(radio, Rc::new(move |now| now.arrangement.has_main().then_some(Arranged { side, ..now })));
        }
        // Each time the menu comes to them, as its tab is then.
        menu.connect_map(move |_| show());
        menu.upcast()
    }

    /// Opens `page`'s menu on `on`, which can have the keyboard focus, at
    /// `x`, `y` there. Closed, the active pane has the keyboard, unless
    /// what was picked opened something that has it.
    fn open_tab_menu(self: &Rc<Self>, page: &adw::TabPage, on: &gtk::Widget, x: i32, y: i32) {
        *self.menu_page.borrow_mut() = Some(page.clone());
        self.fill_window_menu();
        self.show_scrolling();
        let menu = gtk::PopoverMenu::from_model(Some(&self.tab_menu));
        menu.add_child(&App::arrange_menu(&Rc::downgrade(self)), ARRANGE_MENU);
        menu.set_parent(on);
        menu.set_has_arrow(false);
        menu.set_pointing_to(Some(&gdk::Rectangle::new(x, y, 1, 1)));
        keep_keys_in(&menu);
        self.focus_waits.set(true);
        // Its action, if any, has run by then.
        menu.connect_closed(glib::clone!(
            #[weak(rename_to = this)]
            self,
            move |menu| {
                let menu = menu.clone();
                glib::idle_add_local_once(move || {
                    menu.unparent();
                    this.menu_page.borrow_mut().take();
                    this.focus_waiting();
                });
            }
        ));
        menu.popup();
    }

    /// Opens the menu of the tab shown from the keyboard: at its row in a
    /// tab sidebar or a workspace sidebar, else on its tab in the tab bar,
    /// else, with neither showing, over its panes.
    fn open_shown_tab_menu(self: &Rc<Self>) -> bool {
        fn row_of(w: &gtk::Widget, page: &adw::TabPage) -> Option<gtk::Widget> {
            if !w.is_mapped() {
                return None;
            }
            if tablist::row_page(w).as_ref() == Some(page) {
                return Some(w.clone());
            }
            std::iter::successors(w.first_child(), |c| c.next_sibling()).find_map(|c| row_of(&c, page))
        }
        fn boxes(w: &gtk::Widget, out: &mut Vec<gtk::Widget>) {
            if w.type_().name() == "AdwTabBox" {
                out.push(w.clone());
            }
            std::iter::successors(w.first_child(), |c| c.next_sibling()).for_each(|c| boxes(&c, out));
        }
        let Some(tabs) = self.current_tabs() else { return false };
        let Some(page) = tabs.selected_page() else { return false };
        let row = row_of(self.window.upcast_ref(), &page);
        if let Some((row, list)) =
            row.and_then(|row| Some((row.clone(), row.ancestor(gtk::ScrolledWindow::static_type())?)))
            && let Some(at) = row.compute_point(&list, &gtk::graphene::Point::new(12.0, row.height() as f32))
        {
            self.open_tab_menu(&page, &list, at.x() as i32, at.y() as i32);
            return true;
        }
        // The tab bar opens its own on its selected tab.
        let bar = self.views.borrow().values().find(|view| view.tabs == tabs).map(|view| view.bar.clone());
        if let Some(bar) = bar.filter(|bar| bar.is_mapped() && bar.is_tabs_revealed()) {
            let mut found = Vec::new();
            boxes(bar.upcast_ref(), &mut found);
            // Both of its rows of tabs are asked: the one with the tab opens it.
            let mut opened = false;
            for tabs in &found {
                opened |= tabs.activate_action("menu.popup", None).is_ok();
            }
            if opened {
                return true;
            }
        }
        self.open_tab_menu(&page, tabs.upcast_ref(), 12, 12);
        true
    }

    /// Puts the arrangements to pick in the menu a tab bar opens on one of
    /// its tabs, which is the bar's own to make, once it has made it.
    fn fill_bar_menu(self: &Rc<Self>, bar: &adw::TabBar) {
        fn has(w: &gtk::Widget) -> bool {
            w.widget_name() == ARRANGE_MENU
                || std::iter::successors(w.first_child(), |c| c.next_sibling()).any(|c| has(&c))
        }
        /// On a bar's menu that takes the arrows already.
        const KEYED: Key<bool> = Key::new("insulr-menu-keys");
        let mut menus = Vec::new();
        bar_menus(bar.upcast_ref(), &self.tab_menu, &mut menus);
        for menu in menus {
            if !has(menu.upcast_ref()) {
                menu.add_child(&App::arrange_menu(&Rc::downgrade(self)), ARRANGE_MENU);
            }
            if !KEYED.is_set(&menu) {
                keep_keys_in(&menu);
                KEYED.set(&menu, true);
            }
        }
    }

    /// Arranges the tab shown as `to`.
    fn arrange_shown(&self, to: Arrangement) -> bool {
        let Some(root) = self.tab_root() else { return false };
        self.arrange_root(&root, to);
        true
    }

    /// Has the tab shown have `by` more main panes, or fewer. False when
    /// it isn't arranged with one.
    fn change_mains(&self, by: i32) -> bool {
        let Some(root) = self.tab_root() else { return false };
        let how = panes::arranged(&root);
        if !how.arrangement.has_main() {
            return false;
        }
        let mains = (how.mains as i32 + by).clamp(1, panes::MAX_MAINS as i32) as usize;
        panes::arrange_tab(&root, Arranged { mains, ..how });
        self.after_arranging(&root);
        true
    }

    /// Makes the active pane the main pane of its tab: it changes places
    /// with the first. False when the tab isn't arranged with one, or the
    /// pane is main already.
    fn promote_pane(self: &Rc<Self>) -> bool {
        let Some(pane) = self.active_leaf() else { return false };
        let Some(root) = panes::root_of(&pane) else { return false };
        if !panes::arranged(&root).arrangement.has_main() {
            return false;
        }
        let Some(main) = panes::main_of(&root).filter(|main| !panes::stacked(main).contains(&pane)) else {
            return false;
        };
        self.drop_pane(&pane, &main, Zone::Center, true);
        true
    }

    /// A new tab's panes arranged as the window's profile has new tabs.
    fn arrange_new(&self, root: &gtk::Widget) {
        let how = {
            let layout = self.window_layout.borrow();
            Arranged {
                arrangement: layout.arrangement,
                side: layout.main_side,
                share: f64::from(layout.main_share) / 100.0,
                mains: 1,
                columns: (layout.grid_columns as usize).min(panes::MAX_COLUMNS),
            }
        };
        if how.arrangement != Arrangement::Manual {
            panes::arrange_in_order(root, how, &[]);
        }
    }

    /// Fills the header bar's arrange button with a picture of each
    /// arrangement to pick, and of each side a main pane can be on, which
    /// show while the tab shown has one.
    fn fill_arrange_choices(self: &Rc<Self>) {
        let row = || gtk::Box::builder().spacing(8).build();
        let card = |name: &str, label: &str, how: Arranged| {
            let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
            let picture = sketch::arranged_picture(how, 0.7);
            picture.set_halign(gtk::Align::Center);
            content.append(&picture);
            content.append(&gtk::Label::builder().label(label).css_classes(["caption"]).build());
            let card = gtk::ToggleButton::builder().child(&content).name(name).css_classes(["sketch-card"]).build();
            crate::a11y::name(&card, label);
            card
        };
        let arrangements = row();
        // What the arrangement shown does, or the one under the pointer.
        let about = gtk::Label::builder()
            .name(ARRANGE_ABOUT)
            .xalign(0.0)
            .wrap(true)
            .max_width_chars(60)
            .css_classes(["caption", "dim-label"])
            .build();
        for &to in Arrangement::ALL {
            let button = card(to.name(), &to.label(), Arranged { arrangement: to, ..Arranged::default() });
            let hover = gtk::EventControllerMotion::new();
            let (weak, said) = (Rc::downgrade(self), about.downgrade());
            hover.connect_enter(glib::clone!(
                #[strong]
                said,
                move |_, _, _| {
                    if let Some(said) = said.upgrade() {
                        said.set_label(&settings::arrangement_about(to).get());
                    }
                }
            ));
            hover.connect_leave(move |_| {
                let shown = weak.upgrade().and_then(|this| this.tab_root()).map(|root| panes::arranged(&root));
                if let (Some(said), Some(shown)) = (said.upgrade(), shown) {
                    said.set_label(&settings::arrangement_about(shown.arrangement).get());
                }
            });
            button.add_controller(hover);
            button.set_tooltip_text(Some(&i18n::labeled(
                &shortcuts::hinted(settings::arrangement_title(to).get(), &arrange_id(to)),
                &settings::arrangement_about(to).get(),
            )));
            let weak = Rc::downgrade(self);
            // The pictures stay open, for the main pane's side to pick next.
            button.connect_clicked(move |_| {
                let Some(this) = weak.upgrade() else { return };
                this.arrange_shown(to);
            });
            arrangements.append(&button);
        }
        let sides = row();
        sides.set_halign(gtk::Align::Center);
        for &side in MainSide::ALL {
            let how = Arranged { arrangement: Arrangement::MainStack, side, ..Arranged::default() };
            let label = match side {
                MainSide::Left => gettext("Main pane: left"),
                MainSide::Top => gettext("Main pane: top"),
                MainSide::Right => gettext("Main pane: right"),
                MainSide::Bottom => gettext("Main pane: bottom"),
            };
            let button = card(side.name(), &label, how);
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                let Some(this) = weak.upgrade() else { return };
                let Some(root) = this.tab_root() else { return };
                let now = panes::arranged(&root);
                if now.arrangement.has_main() {
                    panes::arrange_tab(&root, Arranged { side, ..now });
                    this.after_arranging(&root);
                }
            });
            sides.append(&button);
        }
        self.arrange_choices.append(&arrangements);
        self.arrange_choices.append(&sides);
        self.arrange_choices.append(&about);
        self.arrange_choices.append(&self.arrange_rows.list);
        let rows = &self.arrange_rows;
        // Each a change to how the tab shown is arranged, kept as it is but
        // for what the row says.
        let change = |row: &adw::SpinRow, how: fn(Arranged, f64) -> Option<Arranged>| {
            let weak = Rc::downgrade(self);
            row.connect_value_notify(move |row| {
                let Some(this) = weak.upgrade() else { return };
                let Some(root) = this.tab_root().filter(|_| !this.arrange_rows.showing.get()) else { return };
                if let Some(to) = how(panes::arranged(&root), row.value()) {
                    panes::arrange_tab(&root, to);
                    this.after_arranging(&root);
                }
            });
        };
        change(&rows.share, |now, percent| {
            now.arrangement.has_main().then_some(Arranged { share: percent / 100.0, ..now })
        });
        change(&rows.mains, |now, n| now.arrangement.has_main().then_some(Arranged { mains: n as usize, ..now }));
        change(&rows.grid, |now, n| {
            (now.arrangement == Arrangement::Grid).then_some(Arranged { columns: n as usize, ..now })
        });
        let weak = Rc::downgrade(self);
        rows.across.connect_value_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            let Some(root) = this.tab_root().filter(|_| !this.arrange_rows.showing.get()) else { return };
            if panes::scrolls(&root) {
                panes::set_scroll_columns(&root, Some(row.value() as u32));
            }
        });
        let weak = Rc::downgrade(self);
        rows.as_window.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            if let Some(root) = this.tab_root().filter(panes::scrolls) {
                panes::set_scroll_columns(&root, None);
            }
        });
        let Some(popover) = self.arrange_button.popover() else { return };
        let weak = Rc::downgrade(self);
        popover.connect_show(move |_| {
            if let Some(this) = weak.upgrade() {
                this.menu_page.borrow_mut().take();
                this.show_scrolling();
            }
        });
        // Closed, the pane a pick left the focus for gets it.
        let weak = Rc::downgrade(self);
        popover.connect_closed(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(this) = weak.upgrade() {
                    this.focus_waiting();
                }
            });
        });
    }

    /// Gives the tab `page` one of the accent colors, or with `None` none:
    /// its row in the tab sidebar takes it, and a dot of it goes before
    /// its title in the tab bar.
    fn color_tab(&self, page: &adw::TabPage, color: Option<&str>) {
        crate::events::look_soon();
        panes::set_tab_color(&page.child(), color);
        page.set_icon(color.and_then(color_dot).as_ref());
    }

    /// Turns the panes of the tab whose root is `root` a quarter turn, or as
    /// its arrangement turns them (see `panes::rotate`), and keeps the
    /// focus on its active pane.
    fn rotate_tab(&self, root: &gtk::Widget, clockwise: bool) -> bool {
        if !panes::rotate(root, clockwise) {
            return false;
        }
        self.show_scrolling();
        if root.is_mapped()
            && let Some(leaf) = active_of(root)
        {
            panes::focus(&leaf);
        }
        true
    }

    /// A split from the keyboard: `id`'s accelerator at `index` started
    /// it. It shows where the new pane goes and waits for its kind. In a
    /// workspace with no tabs left, the same keys open one instead.
    fn start_split(self: &Rc<Self>, id: &str, index: usize, dir: Direction) -> bool {
        self.start_chord(id, index, Spot::Side(dir))
    }

    /// A new pane from the keyboard, beside the active one or stacked on it
    /// as `spot` says: `id`'s accelerator at `index` started it.
    fn start_chord(self: &Rc<Self>, id: &str, index: usize, spot: Spot) -> bool {
        let Some(leaf) = self.active_leaf() else {
            let empty = self.current_tabs().is_some_and(|tabs| tabs.n_pages() == 0);
            return empty && self.start_tab_chord(id, index, TabPlace::End);
        };
        let accel = shortcuts::find(id).and_then(|s| shortcuts::accels(s).into_iter().nth(index));
        let (key, mods) =
            accel.and_then(gtk::accelerator_parse).unwrap_or((gdk::Key::VoidSymbol, gdk::ModifierType::empty()));
        self.show_split_spot(&leaf, spot);
        *self.chord.borrow_mut() = Some(Chord {
            pending: Some((leaf.downgrade(), spot)),
            last: leaf.downgrade(),
            mods,
            key,
            held: Some(key.to_lower()),
            run: None,
        });
        true
    }

    /// A key pressed during a keyboard split: a kind's letter, another
    /// split's keys, or Escape.
    fn chord_key(self: &Rc<Self>, keys: &gtk::EventControllerKey, key: gdk::Key) {
        if key == gdk::Key::Escape {
            return self.end_chord(false);
        }
        let event = keys.current_event();
        let spots = SPLIT_IDS.iter().map(|(id, dir)| (*id, Spot::Side(*dir))).chain([
            (SPLIT_AUTO, Spot::Side(self.next_longer_side())),
            (panes::STACK_ID, Spot::Stacked),
            (panes::STACK_UNDER_ID, Spot::Under),
        ]);
        let split = spots.into_iter().find(|(id, _)| {
            let accels = shortcuts::find(id).map(shortcuts::accels).unwrap_or_default();
            accels
                .iter()
                .filter_map(|a| gtk::ShortcutTrigger::parse_string(a))
                .any(|trigger| event.as_ref().is_some_and(|e| trigger.trigger(e, false) != gdk::KeyMatch::None))
        });
        if let Some((_, spot)) = split {
            {
                let mut chord = self.chord.borrow_mut();
                let Some(chord) = chord.as_mut() else { return };
                // Held down, a key repeats.
                if chord.held == Some(key.to_lower()) {
                    return;
                }
                chord.held = Some(key.to_lower());
            }
            self.make_pending(None);
            let leaf = {
                let mut chord = self.chord.borrow_mut();
                let Some(chord) = chord.as_mut() else { return };
                chord.pending = Some((chord.last.clone(), spot));
                chord.last.upgrade()
            };
            if let Some(leaf) = leaf {
                self.show_split_spot(&leaf, spot);
            }
            return;
        }
        let letter = key.to_lower().to_unicode();
        if let Some((_, made)) = self.keyed_panes().into_iter().find(|(k, _)| Some(*k) == letter) {
            self.make_pending(Some(&made));
        }
    }

    /// The longer side of the pane a keyboard split splits next: of the one
    /// the waiting split will make, which isn't laid out yet, else of the
    /// one it made last.
    fn next_longer_side(&self) -> Direction {
        let chord = self.chord.borrow();
        let Some(chord) = chord.as_ref() else { return Direction::Right };
        let pending = chord.pending.as_ref().and_then(|(leaf, spot)| Some((leaf.upgrade()?, *spot)));
        let Some((leaf, spot)) = pending else {
            return chord.last.upgrade().map_or(Direction::Right, |leaf| panes::longer_side(&leaf));
        };
        let place = panes::place_of(&leaf);
        let (width, height) = (place.width(), place.height());
        match spot {
            Spot::Side(Direction::Right | Direction::Left) => panes::side_for(width / 2, height),
            Spot::Side(Direction::Down | Direction::Up) => panes::side_for(width, height / 2),
            Spot::Stacked | Spot::Under => panes::side_for(width, height),
        }
    }

    /// Letting go of the keys that started a split makes it, with what a
    /// split makes unless a kind is picked (see `default_split`).
    fn chord_released(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) {
        let done = {
            let mut chord = self.chord.borrow_mut();
            let Some(chord) = chord.as_mut() else { return };
            if chord.held == Some(key.to_lower()) {
                chord.held = None;
            }
            shortcuts::lets_go(key, state, chord.key, chord.mods)
        };
        if done {
            self.end_chord(true);
        }
    }

    /// Makes the waiting split, if there is one, with a pane of `made`, or
    /// without one, what a split makes unless a kind is picked.
    fn make_pending(self: &Rc<Self>, made: Option<&NewPane>) {
        let Some((leaf, spot)) = self.chord.borrow_mut().as_mut().and_then(|c| c.pending.take()) else { return };
        let Some(leaf) = leaf.upgrade() else { return };
        panes::hide_preview(&leaf);
        self.hide_landing();
        let Some(workspace) = panes::view_of(&leaf) else { return };
        self.tour.happened("split");
        let new = match made {
            Some(made) => self.new_pane_like(&workspace, made, &leaf),
            None => self.default_split(&workspace, &leaf),
        };
        match spot {
            Spot::Side(dir) => panes::split(&leaf, &new, dir),
            Spot::Stacked => panes::stack(&leaf, &new),
            Spot::Under => panes::stack_under(&leaf, &new, true),
        }
        let mut chord = self.chord.borrow_mut();
        let Some(chord) = chord.as_mut() else { return };
        let continues = chord.last.upgrade().as_ref() == Some(&leaf);
        chord.last = new.downgrade();
        // Stacked, it split nothing.
        let Spot::Side(dir) = spot else { return };
        // In an arranged tab, the arrangement gives the panes their shares.
        if panes::root_of(&new).is_some_and(|root| panes::is_arranged(&root)) {
            return;
        }
        // In a tab that scrolls sideways, the new pane is a column with a
        // width of its own.
        let Some(paned) = new.parent().and_downcast::<gtk::Paned>() else { return };
        // Splitting the pane the last split made, the same way: the panes
        // so far share the first one's space.
        match chord.run.as_ref().and_then(|(first, way)| Some((first.upgrade()?, *way))) {
            Some((first, way)) if continues && way == dir => {
                let first = first.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(first) = first.upgrade() {
                        panes::equalize_run(&first);
                    }
                });
            }
            _ => chord.run = Some((paned.downgrade(), dir)),
        }
    }

    /// Ends a keyboard split, making the waiting split if `make` says to,
    /// with what a split makes unless a kind is picked, else dropping it.
    fn end_chord(self: &Rc<Self>, make: bool) {
        match make {
            true => self.make_pending(None),
            false => {
                let pending = self.chord.borrow_mut().as_mut().and_then(|c| c.pending.take());
                if let Some(leaf) = pending.and_then(|(leaf, _)| leaf.upgrade()) {
                    panes::hide_preview(&leaf);
                }
                self.hide_landing();
            }
        }
        self.chord.borrow_mut().take();
    }

    /// Shows where a new pane made from `leaf` goes, and which key makes
    /// which kind: on the side of it `spot` says, or in a tab an
    /// arrangement places the panes of, where that puts it.
    fn show_split_spot(&self, leaf: &gtk::Widget, spot: Spot) {
        let keyed = key_card(&self.keyed_panes());
        let let_go = let_go_makes(leaf);
        self.hide_landing();
        match panes::landing(leaf).filter(|_| matches!(spot, Spot::Side(_))) {
            Some((tree, rect)) => {
                panes::show_arranged_preview(leaf, &keyed, &let_go);
                self.show_landing(&tree, rect);
            }
            None => panes::show_split_preview(leaf, spot, &keyed, &let_go),
        }
    }

    /// Marks the part `rect` of `tree`, a tab's panes, in shares of it:
    /// where an arrangement puts a new pane.
    fn show_landing(&self, tree: &gtk::Widget, rect: panes::Rect) {
        let Some(over) = self.landing.parent() else { return };
        let Some(bounds) = tree.compute_bounds(&over) else { return };
        let (w, h) = (f64::from(bounds.width()), f64::from(bounds.height()));
        let area = gtk::Box::builder().css_classes(["split-preview"]).build();
        area.set_size_request((w * rect.w).round() as i32, (h * rect.h).round() as i32);
        self.landing.put(&area, f64::from(bounds.x()) + w * rect.x, f64::from(bounds.y()) + h * rect.y);
        self.landing.set_visible(true);
    }

    fn hide_landing(&self) {
        while let Some(area) = self.landing.first_child() {
            self.landing.remove(&area);
        }
        self.landing.set_visible(false);
    }

    /// Arranging the tab shown from the keyboard: the arrange shortcut's
    /// accelerator at `index` started it. A card over the panes says which
    /// key arranges them how.
    fn start_arrange_chord(self: &Rc<Self>, index: usize) -> bool {
        let Some(root) = self.tab_root() else { return false };
        let accel = shortcuts::find(ARRANGE).and_then(|s| shortcuts::accels(s).into_iter().nth(index));
        let (key, mods) =
            accel.and_then(gtk::accelerator_parse).unwrap_or((gdk::Key::VoidSymbol, gdk::ModifierType::empty()));
        *self.arrange_chord.borrow_mut() = Some(ArrangeChord {
            root: root.downgrade(),
            was: panes::remember(&root),
            key,
            mods,
            since: std::time::Instant::now(),
            held: Some(key.to_lower()),
            picked: false,
        });
        self.show_arrange_card(&root, false);
        true
    }

    /// The card over the panes while a tab is arranged from the keyboard:
    /// a picture of each arrangement with its key, the one the tab has
    /// marked, and what else the keys do. Once a key has `picked` one,
    /// letting go keeps it. Until then it names the arrangement a tap of
    /// the keys goes back to, for the next time: by the time it's read,
    /// the keys have been held too long for one.
    fn show_arrange_card(&self, root: &gtk::Widget, picked: bool) {
        let now = panes::arranged(root);
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .css_classes(["split-preview-card", "preview-card"])
            .build();
        card.append(
            &gtk::Label::builder().label(gettext("Arrange this tab")).xalign(0.0).css_classes(["heading"]).build(),
        );
        let ways = gtk::Box::builder().spacing(12).build();
        for &to in Arrangement::ALL {
            let way = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
            let picture = sketch::arranged_picture(Arranged { arrangement: to, ..now }, 0.75);
            picture.set_halign(gtk::Align::Center);
            if to == now.arrangement {
                picture.add_css_class("chosen");
            }
            way.append(&picture);
            let named = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).build();
            let key = to.key().to_ascii_uppercase().to_string();
            named.append(&gtk::Label::builder().label(key).css_classes(["keycap"]).build());
            named.append(&gtk::Label::new(Some(&to.label())));
            if to == now.arrangement {
                // For a screen reader, as the card takes no pointer.
                named.set_tooltip_text(Some(&gettext("How this tab is arranged")));
            }
            way.append(&named);
            ways.append(&way);
        }
        card.append(&ways);
        let mut notes = Vec::new();
        if now.arrangement.has_main() {
            notes.push(gettext("← ↑ → ↓ put the main pane on that side"));
        }
        match panes::last_arranged(root).filter(|_| !picked) {
            Some(last) => notes.push(gettext!(
                // Translators: {arrangement} is one of the arrangements, such
                // as "main and stack".
                "Tap the keys to go back to {arrangement}",
                arrangement = settings::arrangement_called(last.arrangement),
            )),
            // Translators: Let go of the keys held, and it is the arrangement
            // picked.
            None if picked => notes.push(gettext("Let go to keep it")),
            None => {}
        }
        // Translators: Esc is a key.
        notes.push(if picked { gettext("Esc puts the panes back") } else { gettext("Esc cancels") });
        for note in notes {
            card.append(&gtk::Label::builder().label(note).xalign(0.0).css_classes(["caption", "dim-label"]).build());
        }
        self.show_tab_card(&card);
    }

    /// Shows `card` over the middle of the tab shown, in place of the last.
    fn show_tab_card(&self, card: &impl IsA<gtk::Widget>) {
        while let Some(child) = self.tab_card.first_child() {
            self.tab_card.remove(&child);
        }
        // Filled while hidden, it would keep the width it last had.
        self.tab_card.set_visible(true);
        self.tab_card.append(card);
        crate::a11y::read_card(card);
    }

    /// A key pressed while arranging a tab: an arrangement's letter, in a
    /// tab with a main pane an arrow for the side it goes on, or Escape.
    fn arrange_chord_key(self: &Rc<Self>, key: gdk::Key) {
        use gdk::Key as K;
        if key == K::Escape {
            return self.end_arrange_chord(false);
        }
        let root = {
            let mut chord = self.arrange_chord.borrow_mut();
            let Some(chord) = chord.as_mut() else { return };
            // Held down, a key repeats.
            if chord.held == Some(key.to_lower()) {
                return;
            }
            chord.held = Some(key.to_lower());
            chord.root.upgrade()
        };
        let Some(root) = root else { return self.end_arrange_chord(true) };
        let now = panes::arranged(&root);
        let side = match key {
            K::Left | K::KP_Left => Some(MainSide::Left),
            K::Up | K::KP_Up => Some(MainSide::Top),
            K::Right | K::KP_Right => Some(MainSide::Right),
            K::Down | K::KP_Down => Some(MainSide::Bottom),
            _ => None,
        };
        let to = match side {
            Some(side) => now.arrangement.has_main().then_some(Arranged { side, ..now }),
            None => {
                let letter = key.to_lower().to_unicode();
                Arrangement::ALL
                    .iter()
                    .find(|to| Some(to.key()) == letter)
                    .map(|to| Arranged { arrangement: *to, ..now })
            }
        };
        let Some(to) = to else { return };
        panes::arrange_tab(&root, to);
        if let Some(chord) = self.arrange_chord.borrow_mut().as_mut() {
            chord.picked = true;
        }
        self.show_scrolling();
        self.show_arrange_card(&root, true);
    }

    /// Letting go of the keys that started arranging a tab keeps what was
    /// picked. With nothing picked, a tap of them goes back to the
    /// arrangement the tab had last, and let go of later they leave the
    /// tab as it is.
    fn arrange_chord_released(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) {
        let back = {
            let mut chord = self.arrange_chord.borrow_mut();
            let Some(chord) = chord.as_mut() else { return };
            if chord.held == Some(key.to_lower()) {
                chord.held = None;
            }
            if !shortcuts::lets_go(key, state, chord.key, chord.mods) {
                return;
            }
            (!chord.picked && chord.since.elapsed() < TAP).then(|| chord.root.upgrade()).flatten()
        };
        self.end_arrange_chord(true);
        if let Some(root) = back
            && let Some(last) = panes::last_arranged(&root)
        {
            panes::arrange_tab(&root, last);
            self.after_arranging(&root);
        }
    }

    /// Ends arranging a tab from the keyboard, keeping how its panes are
    /// now, or with `keep` false putting them back as they were.
    fn end_arrange_chord(self: &Rc<Self>, keep: bool) {
        let Some(chord) = self.arrange_chord.borrow_mut().take() else { return };
        self.tab_card.set_visible(false);
        let Some(root) = chord.root.upgrade() else { return };
        if let Some(was) = chord.was.filter(|_| !keep && chord.picked) {
            panes::put_back_as(&root, was);
        }
        self.after_arranging(&root);
    }

    /// A new tab from the keyboard, `id`'s accelerator at `index` started
    /// it: it shows which key makes which kind of tab and waits for one.
    fn start_tab_chord(self: &Rc<Self>, id: &str, index: usize, place: TabPlace) -> bool {
        let Some(tabs) = self.current_tabs() else { return false };
        let page = tabs.selected_page();
        if matches!(place, TabPlace::Child | TabPlace::Sibling) && page.is_none() {
            return false;
        }
        let accel = shortcuts::find(id).and_then(|s| shortcuts::accels(s).into_iter().nth(index));
        let (key, mods) =
            accel.and_then(gtk::accelerator_parse).unwrap_or((gdk::Key::VoidSymbol, gdk::ModifierType::empty()));
        let title = page.as_ref().map(tabtitle::shown).unwrap_or_default();
        let heading = match place {
            TabPlace::End => gettext("New tab"),
            TabPlace::Child => gettext!("New tab under “{title}”", title),
            TabPlace::Sibling => gettext!("New tab beside “{title}”", title),
            TabPlace::Peek => gettext("New pane in a peek"),
        };
        let keyed = self.keyed_panes();
        let mut keys = key_card(&keyed);
        for ((_, label), (_, made)) in keys.iter_mut().zip(&keyed) {
            if place == TabPlace::Peek && self.has_kept_like(made) {
                // Translators: The key shows a hidden peek, where it would
                // make a new one. {pane} is such as "Browser", or a pane
                // type's name.
                *label = gettext!("{pane}, hidden", pane = panes::shortened(label, 30));
            }
        }
        let keys: Vec<(String, &str)> = keys.iter().map(|(key, label)| (key.clone(), label.as_str())).collect();
        let first = panes::lets_go_for(&SPLIT_KINDS[0].called(Called::A));
        let notes: Vec<String> = match place {
            TabPlace::Peek => match self.kept_peek_title() {
                Some(title) => vec![
                    // Translators: Let go of the keys held.
                    gettext!("Let go to show {title}", title),
                    gettext("Esc cancels"),
                ],
                None => vec![first, gettext("Esc cancels")],
            },
            // Translators: Press the keys again to make another tab.
            _ => vec![first, gettext("Again for another tab"), gettext("Esc cancels")],
        };
        self.show_tab_card(&panes::preview_card(&heading, &keys, &notes));
        *self.tab_chord.borrow_mut() = Some(TabChord {
            place,
            page: page.map(|p| p.downgrade()),
            key,
            mods,
            pending: true,
            held: Some(key.to_lower()),
        });
        true
    }

    /// A key pressed during new tabs from the keyboard: a kind's letter,
    /// the starting keys again, or Escape.
    fn tab_chord_key(self: &Rc<Self>, key: gdk::Key) {
        if key == gdk::Key::Escape {
            return self.end_tab_chord(None);
        }
        let (again, pending, peek) = {
            let mut chord = self.tab_chord.borrow_mut();
            let Some(chord) = chord.as_mut() else { return };
            // Held down, a key repeats.
            if chord.held == Some(key.to_lower()) {
                return;
            }
            chord.held = Some(key.to_lower());
            (key.to_lower() == chord.key.to_lower(), chord.pending, chord.place == TabPlace::Peek)
        };
        // A peek shows one pane: the keys again do nothing more.
        if again && peek {
            return;
        }
        // The starting keys again: the tab waiting is a terminal, and
        // another waits.
        if again {
            if pending {
                self.make_chord_tab(&NewPane::Kind(SPLIT_KINDS[0]));
            }
            if let Some(chord) = self.tab_chord.borrow_mut().as_mut() {
                chord.pending = true;
            }
            return;
        }
        let letter = key.to_lower().to_unicode();
        if let Some((_, made)) = self.keyed_panes().into_iter().find(|(k, _)| Some(*k) == letter) {
            // The peek has the keys from now on, letting go of these too.
            if peek {
                if let Some(chord) = self.tab_chord.borrow_mut().as_mut() {
                    chord.pending = false;
                }
                self.end_tab_chord(None);
                if !self.show_kept_like(&made) {
                    self.peek_new_pane(&made);
                }
                return;
            }
            self.make_chord_tab(&made);
            if let Some(chord) = self.tab_chord.borrow_mut().as_mut() {
                chord.pending = false;
            }
        }
    }

    /// Letting go of the keys that started new tabs makes the one waiting a
    /// terminal.
    fn tab_chord_released(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) {
        let done = {
            let mut chord = self.tab_chord.borrow_mut();
            let Some(chord) = chord.as_mut() else { return };
            if chord.held == Some(key.to_lower()) {
                chord.held = None;
            }
            shortcuts::lets_go(key, state, chord.key, chord.mods)
        };
        if done {
            self.end_tab_chord(Some(SPLIT_KINDS[0]));
        }
    }

    /// A tab with a pane of `kind` where the new tabs go.
    fn make_chord_tab(self: &Rc<Self>, made: &NewPane) {
        let Some((place, page)) = self.tab_chord.borrow().as_ref().map(|c| (c.place, c.page.clone())) else { return };
        let page = page.and_then(|p| p.upgrade());
        self.new_tab_as(made, place, page.as_ref());
    }

    /// Ends new tabs from the keyboard, making the one waiting with a pane
    /// of `kind`, or with `None` dropping it. A tab made meanwhile that
    /// waited to ask for its name asks now, unless one made now asks for
    /// its own, or new tabs were canceled.
    fn end_tab_chord(self: &Rc<Self>, kind: Option<Kind>) {
        let Some(pending) = self.tab_chord.borrow().as_ref().map(|c| c.pending) else { return };
        let waited = self.name_after_chord.take();
        let made = kind.filter(|_| pending);
        // Tapped for a peek, they show the one hidden last, if there's one.
        let peek = self.tab_chord.borrow().as_ref().is_some_and(|c| c.place == TabPlace::Peek);
        if let Some(kind) = made
            && !(peek && self.show_kept_peek(None))
        {
            self.make_chord_tab(&NewPane::Kind(kind));
        }
        self.tab_chord.borrow_mut().take();
        self.tab_card.set_visible(false);
        if waited && kind.is_some() && made.is_none() {
            self.name_new_tab();
        }
    }

    /// Changing the active pane's kind from the keyboard: the change
    /// shortcut's accelerator at `index` started it. A card over the pane
    /// says which key makes which kind.
    fn start_kind_chord(self: &Rc<Self>, index: usize) -> bool {
        let Some(leaf) = self.active_leaf() else { return false };
        let Some(view) = panes::view_of(&leaf) else { return false };
        let accel = shortcuts::find(CHANGE_KIND).and_then(|s| shortcuts::accels(s).into_iter().nth(index));
        let (key, mods) =
            accel.and_then(gtk::accelerator_parse).unwrap_or((gdk::Key::VoidSymbol, gdk::ModifierType::empty()));
        let current = self.changes_as(&view, &leaf);
        let keyed: Vec<(char, NewPane)> = self
            .changes_in(&view)
            .into_iter()
            .filter(|made| Some(made) != current.as_ref())
            .filter_map(|made| Some((made.key()?, made)))
            .collect();
        let keys = key_card(&keyed);
        let keys: Vec<(String, &str)> = keys.iter().map(|(key, label)| (key.clone(), label.as_str())).collect();
        let mut notes = Vec::new();
        if let Some(last) = self.last_change(&view, &leaf) {
            // Translators: Let go of the keys held. {pane} is such as "the
            // browser", or a pane type's name. If it would need another form
            // here, use a colon: "Let go to go back: {pane}".
            notes.push(gettext!("Let go to go back to {pane}", pane = last.called(Called::The)));
        }
        notes.push(gettext("Esc cancels"));
        let heading = match current {
            // Translators: Above a list of the kinds it can become. {pane} is
            // a kind of pane, such as "this terminal", or a pane type's name.
            Some(made) => gettext!("Change {pane} to", pane = made.called(Called::This)),
            None => gettext("Change this pane to"),
        };
        panes::show_card(&leaf, &panes::preview_card(&heading, &keys, &notes));
        *self.kind_chord.borrow_mut() =
            Some(KindChord { leaf: leaf.downgrade(), key, mods, held: Some(key.to_lower()) });
        true
    }

    /// A key pressed while changing a pane's kind: a kind's letter, or
    /// Escape.
    fn kind_chord_key(self: &Rc<Self>, key: gdk::Key) {
        if key == gdk::Key::Escape {
            return self.end_kind_chord(false);
        }
        let leaf = {
            let mut chord = self.kind_chord.borrow_mut();
            let Some(chord) = chord.as_mut() else { return };
            // Held down, a key repeats.
            if chord.held == Some(key.to_lower()) {
                return;
            }
            chord.held = Some(key.to_lower());
            chord.leaf.upgrade()
        };
        let Some((view, leaf)) = leaf.and_then(|leaf| Some((panes::view_of(&leaf)?, leaf))) else {
            return self.end_kind_chord(false);
        };
        let letter = key.to_lower().to_unicode();
        let Some(made) = self.changes_in(&view).into_iter().find(|made| made.key().is_some_and(|k| Some(k) == letter))
        else {
            return;
        };
        self.end_kind_chord(false);
        self.switch_kind(&leaf, &made);
    }

    /// Letting go of the keys that started changing a pane's kind, with no
    /// kind picked, changes it back to the kind it was changed from last.
    fn kind_chord_released(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) {
        let done = {
            let mut chord = self.kind_chord.borrow_mut();
            let Some(chord) = chord.as_mut() else { return };
            if chord.held == Some(key.to_lower()) {
                chord.held = None;
            }
            shortcuts::lets_go(key, state, chord.key, chord.mods)
        };
        if done {
            self.end_kind_chord(true);
        }
    }

    /// Ends changing a pane's kind from the keyboard, with `back` changing
    /// it back to the kind it was changed from last.
    fn end_kind_chord(self: &Rc<Self>, back: bool) {
        let Some(chord) = self.kind_chord.borrow_mut().take() else { return };
        let Some(leaf) = chord.leaf.upgrade() else { return };
        panes::hide_preview(&leaf);
        if back && let Some(made) = panes::view_of(&leaf).and_then(|view| self.last_change(&view, &leaf)) {
            self.switch_kind(&leaf, &made);
        }
    }

    /// Picks up the active pane to move it from the keyboard: `id`'s
    /// accelerator at `index` started it, and it starts toward `dir`.
    fn start_move(self: &Rc<Self>, id: &str, index: usize, dir: Direction) -> bool {
        let Some(pane) = self.active_leaf() else { return false };
        let root = panes::root_of(&pane);
        let only = root.as_ref().is_none_or(|root| panes::every(root).len() < 2);
        if only && self.current_tabs().is_none_or(|tabs| tabs.n_pages() < 2) {
            return false;
        }
        // With nothing in the tab but its stack, it's the pane that has
        // somewhere to go: out of it.
        let alone = root.is_some_and(|root| panes::leaves(&root).len() < 2);
        let accel = shortcuts::find(id).and_then(|s| shortcuts::accels(s).into_iter().nth(index));
        let mods = accel.and_then(gtk::accelerator_parse).map_or(gdk::ModifierType::empty(), |(_, mods)| mods);
        // Without modifiers to let go of, it waits for Enter, and says so.
        let unshown = (!mods.is_empty()).then(|| {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(MOVE_SHOWS, move || {
                let Some(this) = weak.upgrade() else { return };
                // Once run, it can't be removed.
                if let Some(m) = this.moving.borrow_mut().as_mut() {
                    m.unshown = None;
                }
                this.show_move();
            })
        });
        let shown = unshown.is_none();
        *self.moving.borrow_mut() =
            Some(Move { pane: pane.downgrade(), target: pane.downgrade(), zone: Zone::Center, mods, alone, unshown });
        self.step_move(dir);
        if shown {
            self.show_move();
        }
        true
    }

    /// Marks the pane being moved, and shows where it would go.
    fn show_move(&self) {
        let (pane, target, zone) = {
            let mut moving = self.moving.borrow_mut();
            let Some(m) = moving.as_mut() else { return };
            if let Some(waiting) = m.unshown.take() {
                waiting.remove();
            }
            (m.pane.upgrade(), m.target.upgrade(), m.zone)
        };
        if let Some(pane) = pane {
            panes::set_moving(&pane, true);
        }
        if let Some(target) = target {
            self.set_move_target(&target, zone);
        }
    }

    /// A key pressed while moving a pane: arrows move where it would go,
    /// Page Up and Down go to another tab, T gives it a tab of its own, S
    /// stacks it on the pane shown, A has it leave its stack or take it
    /// along, Enter puts it where shown and Escape leaves it.
    fn move_key(self: &Rc<Self>, key: gdk::Key) {
        use gdk::Key as K;
        // A second key is for picking a place, but Escape for leaving it.
        if key != K::Escape && self.moving.borrow().as_ref().is_some_and(|m| m.unshown.is_some()) {
            self.show_move();
        }
        match key {
            K::Escape => self.end_move(false),
            K::Return | K::KP_Enter => self.end_move(true),
            K::Left | K::KP_Left => self.step_move(Direction::Left),
            K::Right | K::KP_Right => self.step_move(Direction::Right),
            K::Up | K::KP_Up => self.step_move(Direction::Up),
            K::Down | K::KP_Down => self.step_move(Direction::Down),
            K::Page_Up | K::KP_Page_Up => self.move_through_tabs(-1),
            K::Page_Down | K::KP_Page_Down => self.move_through_tabs(1),
            _ if key.to_lower() == K::t => {
                let moved = self.moving.borrow().as_ref().and_then(|m| Some((m.pane.upgrade()?, !m.alone)));
                self.end_move(false);
                if let Some((pane, whole)) = moved {
                    self.move_to_tab_with(&pane, None, whole);
                }
            }
            // Stacked on the pane shown.
            _ if key.to_lower() == K::s => {
                if let Some(m) = self.moving.borrow_mut().as_mut() {
                    m.zone = Zone::Stack;
                }
                self.end_move(true);
            }
            // Without the others of its stack, or with them.
            _ if key.to_lower() == K::a => {
                let shown = {
                    let mut moving = self.moving.borrow_mut();
                    let Some(m) = moving.as_mut() else { return };
                    let Some(pane) = m.pane.upgrade().filter(|pane| panes::stacked(pane).len() > 1) else { return };
                    m.alone = !m.alone;
                    // With them, it has nowhere to go on its own stack.
                    let target = m.target.upgrade();
                    let own = target.as_ref() == Some(&pane);
                    target.map(|target| (target, if own && !m.alone { Zone::Center } else { m.zone }))
                };
                if let Some((target, zone)) = shown {
                    self.set_move_target(&target, zone);
                }
            }
            _ => {}
        }
    }

    /// Letting go of the modifiers that started a move puts the pane where
    /// shown.
    fn move_released(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) {
        let done = self
            .moving
            .borrow()
            .as_ref()
            .is_some_and(|m| !m.mods.is_empty() && !(state - shortcuts::modifier_of(key)).contains(m.mods));
        if done {
            self.end_move(true);
        }
    }

    /// Moves where the pane would go one step toward `dir`: within the pane
    /// shown, else on to the next one that way.
    fn step_move(&self, dir: Direction) {
        let Some((pane, target, zone, alone)) = self.moving.borrow().as_ref().and_then(|m| {
            let (pane, target) = (m.pane.upgrade()?, m.target.upgrade()?);
            Some((pane, target, m.zone, m.alone))
        }) else {
            return;
        };
        // Leaving its stack, it can go beside it, and with no pane that
        // way, out of the column (or row) it shares with others.
        let leaves = alone && panes::stacked(&pane).len() > 1;
        let own = |zone: &Zone| match zone {
            Zone::Edge(dir) => panes::neighbor(&pane, *dir).is_none() && panes::can_move_out(&pane, *dir),
            _ => true,
        };
        let next = match panes::next_zone(zone, dir).filter(|zone| target != pane || leaves || own(zone)) {
            Some(zone) => Some((target, zone)),
            // Past the pane being moved, which can't go beside itself.
            None => match panes::neighbor(&target, dir) {
                Some(next) if next == pane => panes::neighbor(&pane, dir),
                next => next,
            }
            .map(|next| (next, Zone::Center)),
        };
        if let Some((target, zone)) = next {
            self.set_move_target(&target, zone);
        }
    }

    /// Shows the next or previous tab, with the pane to move going to its
    /// active pane.
    fn move_through_tabs(&self, delta: i32) {
        if self.current_tabs().is_none_or(|tabs| tabs.n_pages() < 2) || !self.switch_tab_in_view(delta) {
            return;
        }
        if let Some(target) = self.tab_leaf() {
            self.set_move_target(&target, Zone::Center);
        }
    }

    /// Has the pane being moved go to `zone` of `target`, and shows that,
    /// and what the keys do, once it's to show.
    fn set_move_target(&self, target: &gtk::Widget, zone: Zone) {
        let (pane, held, alone) = {
            let mut moving = self.moving.borrow_mut();
            let Some(m) = moving.as_mut() else { return };
            if let Some(old) = m.target.upgrade() {
                panes::hide_preview(&old);
            }
            m.target = target.downgrade();
            m.zone = zone;
            if m.unshown.is_some() {
                return;
            }
            (m.pane.upgrade(), !m.mods.is_empty(), m.alone)
        };
        let n = panes::number(target).unwrap_or_default();
        let own = pane.as_ref() == Some(target);
        // What moves, for a pane in a stack: the stack, as its header
        // dragged takes it, or the pane alone, as its tab does.
        let with = pane.as_ref().map_or(0, |pane| panes::stacked(pane).len());
        let here = match held {
            // Translators: Let go of the keys held, and it is the pane being
            // moved, or its stack.
            true => gettext("Let go to put it here"),
            // Translators: Enter is a key, and it is the pane being moved, or
            // its stack.
            false => gettext("Press Enter to put it here"),
        };
        let there = match held {
            // Translators: Let go of the keys held, and it is the pane being
            // moved, or its stack.
            true => gettext("Let go to put it there"),
            // Translators: Enter is a key, and it is the pane being moved, or
            // its stack.
            false => gettext("Press Enter to put it there"),
        };
        let (heading, put) = match zone {
            Zone::Edge(dir) if own && alone && with > 1 => (
                match dir {
                    // Translators: It is the pane being moved.
                    Direction::Left => gettext("Put it left of its stack"),
                    // Translators: It is the pane being moved.
                    Direction::Right => gettext("Put it right of its stack"),
                    // Translators: It is the pane being moved.
                    Direction::Up => gettext("Put it above its stack"),
                    // Translators: It is the pane being moved.
                    Direction::Down => gettext("Put it below its stack"),
                },
                here,
            ),
            // Translators: It is the pane being moved, or its stack.
            Zone::Edge(Direction::Left | Direction::Right) if own => (gettext("Give it a column of its own"), there),
            // Translators: It is the pane being moved, or its stack.
            Zone::Edge(_) if own => (gettext("Give it a row of its own"), there),
            _ if own => (
                // Translators: Its is the pane's being moved, or its stack's.
                // The arrows are keys.
                gettext("Pick its place with the arrows"),
                match held {
                    // Translators: Let go of the keys held, and it is the pane
                    // being moved, or its stack.
                    true => gettext("Let go to leave it here"),
                    // Translators: Enter is a key, and it is the pane being
                    // moved, or its stack.
                    false => gettext("Press Enter to leave it here"),
                },
            ),
            Zone::Center => (gettext!("Swap with pane {n}", n), here),
            Zone::Edge(dir) => (
                match dir {
                    // Translators: It is the pane being moved, or its stack.
                    Direction::Left => gettext!("Put it left of pane {n}", n),
                    // Translators: It is the pane being moved, or its stack.
                    Direction::Right => gettext!("Put it right of pane {n}", n),
                    // Translators: It is the pane being moved, or its stack.
                    Direction::Up => gettext!("Put it above pane {n}", n),
                    // Translators: It is the pane being moved, or its stack.
                    Direction::Down => gettext!("Put it below pane {n}", n),
                },
                here,
            ),
            // Translators: It is the pane being moved, or its stack.
            Zone::Stack => (gettext!("Stack it on pane {n}", n), here),
        };
        let mut keys = vec![
            // Translators: After the arrow keys. It is the pane being moved,
            // or its stack.
            ("← → ↑ ↓".to_string(), pgettext("an action", "Move it")),
            (
                // Translators: Two keys' names, Page Up and Page Down.
                gettext("Page Up, Down"),
                // Translators: After the keys Page Up and Page Down, which
                // move the pane to the tab before or after.
                gettext("Another tab"),
            ),
            // Translators: After a key, which gives the pane being moved a new
            // tab.
            ("T".to_string(), gettext("A tab of its own")),
            // Translators: After a key. It is the pane being moved, or its
            // stack, and this pane is the one shown as its place.
            ("S".to_string(), gettext("Stack it on this pane")),
        ];
        let mut notes = Vec::new();
        if with > 1 {
            keys.push((
                "A".to_string(),
                if alone {
                    // Translators: After a key, which has the other panes of
                    // its stack move with the pane.
                    gettext("Take its stack along")
                } else {
                    // Translators: After a key, which has the pane move alone,
                    // out of its stack.
                    gettext("Leave its stack")
                },
            ));
            notes.push(match alone {
                true => gettext("Moving this pane alone"),
                false => ngettext!("Moving the stack of {n} pane", "Moving the stack of {n} panes", with),
            });
        }
        // On a side of another pane, which an arrangement has no way to
        // keep it.
        if pane.as_ref().is_some_and(|pane| panes::turns_manual(pane, target, zone, !alone)) {
            // Translators: Its arrangement becomes the one called Manual.
            notes.push(gettext("This turns the tab manual"));
        }
        notes.push(put);
        notes.push(gettext("Esc cancels"));
        let keys: Vec<(String, &str)> = keys.iter().map(|(key, does)| (key.clone(), does.as_str())).collect();
        panes::show_preview(target, zone, &panes::preview_card(&heading, &keys, &notes));
        // In a tab that scrolls sideways, the preview stays in sight.
        if let Some((strip, column)) = strip::column_of(target) {
            strip.reveal(&column);
        }
    }

    /// Ends a keyboard move, putting the pane where shown, or with `put`
    /// false leaving it where it was.
    fn end_move(self: &Rc<Self>, put: bool) {
        let Some(m) = self.moving.borrow_mut().take() else { return };
        if let Some(waiting) = m.unshown {
            waiting.remove();
        }
        let target = m.target.upgrade();
        if let Some(target) = &target {
            panes::hide_preview(target);
        }
        let Some(pane) = m.pane.upgrade() else { return };
        panes::set_moving(&pane, false);
        // On its own stack, only out of it, and with its stack, only out
        // of the column (or row) it shares.
        let leaves = m.alone && matches!(m.zone, Zone::Edge(_));
        let out = match m.zone {
            Zone::Edge(dir) if put && !m.alone && target.as_ref() == Some(&pane) => Some(dir),
            _ => None,
        };
        match target.filter(|target| put && (*target != pane || leaves)) {
            Some(target) => self.drop_pane(&pane, &target, m.zone, !m.alone),
            None if let Some(dir) = out => {
                panes::move_out(&pane, dir);
            }
            None => {
                // Back to its own tab.
                if let Some((tabs, page)) = panes::root_of(&pane).and_then(|root| page_of_root(&root)) {
                    tabs.set_selected_page(&page);
                }
                panes::focus(&pane);
            }
        }
        // The preview may have scrolled a tab that scrolls sideways away
        // from it, and the pane kept the focus, which would bring it back.
        let pane = pane.downgrade();
        glib::idle_add_local_once(move || {
            if let Some((strip, column)) = pane.upgrade().as_ref().and_then(strip::column_of) {
                strip.reveal(&column);
            }
        });
    }

    /// Puts `pane` where a drop on `zone` of `target` would: with `whole`,
    /// with the others of its stack. A tab it leaves without panes
    /// closes.
    fn drop_pane(self: &Rc<Self>, pane: &gtk::Widget, target: &gtk::Widget, zone: Zone, whole: bool) {
        let from = panes::root_of(pane);
        let moved = match whole {
            true => panes::move_stack(pane, target, zone),
            false => panes::move_leaf(pane, target, zone),
        };
        if !moved {
            return;
        }
        self.tour.happened(tour::ARRANGE);
        self.retitle_tab(pane);
        if let Some(from) = from.filter(|from| panes::root_of(pane).as_ref() != Some(from)) {
            match panes::leaves(&from).first() {
                Some(first) => self.retitle_tab(first),
                None => self.close_pane(&from),
            }
        }
    }

    /// Swaps the active pane, with its stack, with the one beside it toward
    /// `dir`.
    fn swap_pane(self: &Rc<Self>, dir: Direction) -> bool {
        let Some(pane) = self.active_leaf() else { return false };
        let Some(other) = panes::neighbor(&pane, dir) else { return false };
        self.drop_pane(&pane, &other, Zone::Center, true);
        true
    }

    /// Resizes panes from the keyboard: `RESIZE`'s accelerator at `index`
    /// started it.
    fn start_resize(&self, index: usize) -> bool {
        let Some(pane) = self.active_leaf() else { return false };
        let Some(root) = panes::root_of(&pane) else { return false };
        if panes::leaves(&root).len() < 2 || panes::is_maximized(&pane) {
            return false;
        }
        let accel = shortcuts::find(RESIZE).and_then(|s| shortcuts::accels(s).into_iter().nth(index));
        let (key, mods) =
            accel.and_then(gtk::accelerator_parse).unwrap_or((gdk::Key::VoidSymbol, gdk::ModifierType::empty()));
        let (dividers, equal) = (
            // Translators: After the arrow keys, which move the lines between
            // the pane and those beside it.
            gettext("Move its dividers"),
            gettext("Equal shares"),
        );
        let keys = [("← → ↑ ↓".to_string(), dividers.as_str()), ("E".to_string(), equal.as_str())];
        let mut notes = Vec::new();
        // The arrows that move a divider an arrangement doesn't keep where
        // it's put: any but the main pane's.
        let arrows = [(Direction::Left, "←"), (Direction::Right, "→"), (Direction::Up, "↑"), (Direction::Down, "↓")];
        let turning: Vec<&str> = arrows
            .iter()
            .filter(|(dir, _)| panes::divider_toward(&pane, *dir).is_some_and(|d| panes::divider_turns_manual(&d)))
            .map(|(_, arrow)| *arrow)
            .collect();
        match turning.as_slice() {
            [] => {}
            arrows => notes.push(ngettext!(
                // Translators: {arrows} is one or more arrow keys, as "← →".
                // The tab's arrangement becomes the one called Manual.
                "{arrows} turns the tab manual",
                "{arrows} turn the tab manual",
                arrows.len(),
                arrows = arrows.join(" "),
            )),
        }
        notes.extend([
            // Translators: Let go of the keys held, and them are the panes'
            // new sizes.
            gettext("Let go to keep them"),
            // Translators: Esc is a key, and them are the panes, at the sizes
            // they had.
            gettext("Esc puts them back"),
        ]);
        panes::show_card(&pane, &panes::preview_card(&pgettext("an action", "Resize"), &keys, &notes));
        *self.resizing.borrow_mut() = Some(Resize {
            pane: pane.downgrade(),
            was: panes::Dividers::of(&root),
            arranged: panes::remember(&root).filter(|kept| kept.arranged()),
            key,
            mods,
            since: std::time::Instant::now(),
            moved: false,
        });
        true
    }

    /// A key pressed while resizing: the arrows move the active pane's
    /// dividers that way, E gives equal shares, Enter keeps them and
    /// Escape puts them back.
    fn resize_key(&self, key: gdk::Key) {
        use gdk::Key as K;
        let dir = match key {
            K::Escape => return self.end_resize(false),
            K::Return | K::KP_Enter => return self.end_resize(true),
            K::Left | K::KP_Left => Direction::Left,
            K::Right | K::KP_Right => Direction::Right,
            K::Up | K::KP_Up => Direction::Up,
            K::Down | K::KP_Down => Direction::Down,
            _ if key.to_lower() == K::e => {
                self.equalize_panes();
                if let Some(r) = self.resizing.borrow_mut().as_mut() {
                    r.moved = true;
                }
                return;
            }
            _ => return,
        };
        let Some(pane) = self.resizing.borrow().as_ref().and_then(|r| r.pane.upgrade()) else { return };
        // In a tab that scrolls sideways, right and left widen the column.
        if !panes::nudge_column(&pane, dir)
            && let Some(paned) = panes::divider_toward(&pane, dir)
        {
            panes::nudge(&paned, dir);
        }
        if let Some(r) = self.resizing.borrow_mut().as_mut() {
            r.moved = true;
        }
    }

    /// Letting go of the keys that started a resize keeps it. Let go of a
    /// moment after they were pressed, with no arrow, the tab's panes get
    /// equal shares. `state` is from before the release.
    fn resize_released(&self, key: gdk::Key, state: gdk::ModifierType) {
        let tapped = {
            let resizing = self.resizing.borrow();
            let Some(r) = resizing.as_ref() else { return };
            if !shortcuts::lets_go(key, state, r.key, r.mods) {
                return;
            }
            !r.moved && r.since.elapsed() < TAP
        };
        self.end_resize(true);
        if tapped {
            self.equalize_panes();
        }
    }

    /// Ends a keyboard resize, keeping the panes' sizes, or with `keep`
    /// false putting them back.
    fn end_resize(&self, keep: bool) {
        let Some(r) = self.resizing.borrow_mut().take() else { return };
        let pane = r.pane.upgrade();
        if !keep {
            // An arranged tab is arranged as it was, its dividers where
            // that has them.
            match (r.arranged, pane.as_ref().and_then(panes::root_of)) {
                (Some(arranged), Some(root)) => panes::put_back_as(&root, arranged),
                _ => r.was.restore(),
            }
        }
        if let Some(pane) = pane {
            panes::hide_preview(&pane);
        }
    }

    /// Gives the visible tab's panes equal shares of their rows and
    /// columns.
    fn equalize_panes(&self) -> bool {
        let Some(root) = self.tab_root() else { return false };
        panes::equalize_all(&root);
        true
    }

    /// Shows the header bar's Equal Sizes button while the tab shown's
    /// panes don't have equal shares.
    fn show_equalize(&self) {
        let button = &self.equalize_button;
        let uneven = self.tab_root().is_some_and(|root| panes::leaves(&root).len() > 1 && !panes::is_equalized(&root));
        if button.is_visible() != uneven {
            button.set_visible(uneven);
        }
        let tip = shortcuts::hinted(gettext("Give the tab's panes equal sizes"), "equalize-panes");
        if button.tooltip_text().as_deref() != Some(tip.as_str()) {
            button.set_tooltip_text(Some(&tip));
        }
    }

    fn open_palette(self: &Rc<Self>) {
        self.tour.happened("palette");
        let items = self.palette_items();
        palette::open(
            self,
            said!("Command Palette"),
            &gettext("Commands, preferences, workspaces, tabs, and panes"),
            items,
        );
    }

    /// The palette's ways to the web servers the panes of the view shown run:
    /// each TCP port their processes listen on, opened as `localhost` in
    /// its browser.
    fn port_items(self: &Rc<Self>) -> Vec<palette::Item> {
        let Some(view) = self.current_view() else { return Vec::new() };
        let shown: Vec<(u64, usage::Started)> = match self.views.borrow().get(&view) {
            Some(v) => (0..v.tabs.n_pages())
                .flat_map(|i| panes::every(&v.tabs.nth_page(i).child()))
                .filter_map(|leaf| Some((panes::id(&leaf)?, pane_processes(leaf))))
                .collect(),
            None => return Vec::new(),
        };
        let figures = usage::measure(shown, true);
        let mut ports: Vec<(u16, String)> = figures
            .values()
            .flat_map(|f| f.ports.iter())
            .filter(|port| !port.udp)
            .map(|port| (port.address.port(), port.process()))
            .collect();
        ports.sort();
        ports.dedup_by_key(|(port, _)| *port);
        ports
            .into_iter()
            .map(|(port, process)| {
                let view = view.clone();
                palette::Item {
                    shortcut: None,
                    preview: None,
                    pane: None,
                    title: gettext!("Open :{port} in the browser, where {process} listens", port, process),
                    group: gettext("Ports"),
                    keys: None,
                    run: Box::new(move |app| {
                        app.open_url(&view, &format!("http://localhost:{port}/"));
                    }),
                }
            })
            .collect()
    }

    /// What the palette offers here: the commands, then splits, panes and
    /// tabs to go to, and the workspaces and profiles.
    fn palette_items(self: &Rc<Self>) -> Vec<palette::Item> {
        let mut items = Vec::new();
        let keys = |s: &Shortcut| shortcuts::accels(s).first().and_then(|a| shortcuts::accel_label(a));
        let leaf = self.active_leaf();
        // Splits are listed with each kind of pane below, moves as swaps
        // with each neighbor, the digits and Host with each pane, tab and
        // workspace, and the switchers as going straight back. The
        // cheatsheet and resizing are for keys held down.
        let listed = |s: &&Shortcut| {
            !s.digits
                && ![
                    "palette",
                    cheatsheet::ID,
                    RESIZE,
                    "go-to-host",
                    NEW_TAB,
                    NEW_CHILD_TAB,
                    NEW_SIBLING_TAB,
                    CHANGE_KIND,
                ]
                .contains(&s.id)
                && s.id != panes::STACK_ID
                && s.id != SPLIT_AUTO
                && !SPLIT_IDS.iter().chain(&MOVE_IDS).any(|(id, _)| *id == s.id)
                && !Level::ALL.iter().any(|level| level.id() == s.id)
        };
        for s in SHORTCUTS.iter().filter(listed) {
            let item = |run: palette::Run| palette::Item {
                shortcut: Some(s.id),
                preview: None,
                pane: None,
                title: s.title.get(),
                group: s.section.get(),
                keys: keys(s),
                run,
            };
            match s.run {
                Run::Window(f) => items.push(item(Box::new(move |app| {
                    f(app, 0);
                }))),
                Run::Action(name) if self.actions.lookup_action(name).is_some_and(|a| a.is_enabled()) => {
                    items.push(item(Box::new(move |app| {
                        app.activate(name);
                    })))
                }
                // The focused pane's own, such as a browser's.
                Run::Pane(name)
                    if leaf.as_ref().is_some_and(|l| name.starts_with(&format!("{}.", l.widget_name()))) =>
                {
                    let leaf = leaf.clone().map(|l| l.downgrade());
                    items.push(item(Box::new(move |_| {
                        if let Some(leaf) = leaf.as_ref().and_then(|l| l.upgrade()) {
                            let _ = leaf.activate_action(name, None);
                        }
                    })))
                }
                _ => {}
            }
        }
        if leaf.is_some() {
            let made = self.new_panes();
            let sides = SPLIT_IDS.iter().map(|(id, dir)| (*id, Some(*dir))).chain([(SPLIT_AUTO, None)]);
            for (id, dir) in sides {
                let split_keys = shortcuts::label(id);
                for (i, made) in made.iter().enumerate() {
                    let keys = split_keys.as_ref().and_then(|k| match (i, self.key_of(made)) {
                        (0, _) => Some(k.clone()),
                        (_, Some(key)) => Some(panes::with_letter(k, key)),
                        (_, None) => None,
                    });
                    let (made, pane) = (made.clone(), made.called(Called::A));
                    items.push(palette::Item {
                        shortcut: None,
                        preview: None,
                        pane: None,
                        title: match dir {
                            // Translators: {pane} is such as "a browser", or a
                            // pane type's name. If it would need another form
                            // here, use a colon: "Split left: {pane}".
                            Some(Direction::Left) => gettext!("Split left with {pane}", pane),
                            // Translators: {pane} is such as "a browser", or a
                            // pane type's name. If it would need another form
                            // here, use a colon: "Split right: {pane}".
                            Some(Direction::Right) => gettext!("Split right with {pane}", pane),
                            // Translators: Splits the pane, with the new one
                            // above it. {pane} is such as "a browser", or a
                            // pane type's name. If it would need another form
                            // here, use a colon: "Split up: {pane}".
                            Some(Direction::Up) => gettext!("Split up with {pane}", pane),
                            // Translators: Splits the pane, with the new one
                            // below it. {pane} is such as "a browser", or a
                            // pane type's name. If it would need another form
                            // here, use a colon: "Split down: {pane}".
                            Some(Direction::Down) => gettext!("Split down with {pane}", pane),
                            // Translators: {pane} is such as "a browser", or a
                            // pane type's name. If it would need another form
                            // here, use a colon: "Split along the longer side:
                            // {pane}".
                            None => gettext!("Split along the longer side with {pane}", pane),
                        },
                        group: PANES.get(),
                        keys,
                        run: Box::new(move |app| {
                            let longer =
                                || app.active_leaf().map_or(Direction::Right, |leaf| panes::longer_side(&leaf));
                            app.split_as(&made, dir.unwrap_or_else(longer));
                        }),
                    });
                }
            }
            // Stacked on the pane, as splits are, with a tab beside its own
            // or under it.
            for (id, under) in [(panes::STACK_ID, false), (panes::STACK_UNDER_ID, true)] {
                let here_keys = shortcuts::label(id);
                for (i, made) in made.iter().enumerate() {
                    let keys = here_keys.as_ref().and_then(|k| match (i, self.key_of(made)) {
                        (0, _) => Some(k.clone()),
                        (_, Some(key)) => Some(panes::with_letter(k, key)),
                        (_, None) => None,
                    });
                    let (made, pane) = (made.clone(), made.called(Called::A));
                    items.push(palette::Item {
                        shortcut: None,
                        preview: None,
                        pane: None,
                        title: match under {
                            // Translators: {pane} is such as "a browser", or a
                            // pane type's name. If it would need another form
                            // here, use a colon: "Stack under this pane's tab:
                            // {pane}".
                            true => gettext!("Stack {pane} under this pane's tab", pane),
                            // Translators: {pane} is such as "a browser", or a
                            // pane type's name. If it would need another form
                            // here, use a colon: "Stack on this pane: {pane}".
                            false => gettext!("Stack {pane} on this pane", pane),
                        },
                        group: PANES.get(),
                        keys,
                        run: Box::new(move |app| {
                            app.stack_as(&made, under);
                        }),
                    });
                }
            }
            // Changes of kind as splits are, each with the keys that pick it.
            let change_keys = shortcuts::label(CHANGE_KIND);
            let in_view = leaf.as_ref().and_then(|leaf| Some((panes::view_of(leaf)?, leaf)));
            let (changes, current, last) = match &in_view {
                Some((view, leaf)) => {
                    (self.changes_in(view), self.changes_as(view, leaf), self.last_change(view, leaf))
                }
                None => (Vec::new(), None, None),
            };
            for made in changes.into_iter().filter(|made| Some(made) != current.as_ref()) {
                let (title, keys) = match last.as_ref() == Some(&made) {
                    true => {
                        let pane = made.called(Called::The);
                        // Translators: {pane} is such as "the browser", or a
                        // pane type's name. If it would need another form
                        // here, use a colon: "Change the pane back: {pane}".
                        (gettext!("Change the pane back to {pane}", pane), change_keys.clone())
                    }
                    false => (
                        // Translators: {pane} is such as "a browser", or a
                        // pane type's name. If it would need another form
                        // here, use a colon: "Change the pane: {pane}".
                        gettext!("Change the pane to {pane}", pane = made.called(Called::A)),
                        change_keys.as_ref().zip(made.key()).map(|(k, key)| panes::with_letter(k, key)),
                    ),
                };
                items.push(palette::Item {
                    shortcut: None,
                    preview: None,
                    pane: None,
                    title,
                    group: PANES.get(),
                    keys,
                    run: Box::new(move |app| {
                        if let Some(leaf) = app.active_leaf() {
                            app.switch_kind(&leaf, &made);
                        }
                    }),
                });
            }
            for (id, dir) in
                MOVE_IDS.iter().filter(|(_, dir)| leaf.as_ref().and_then(|l| panes::neighbor(l, *dir)).is_some())
            {
                let dir = *dir;
                let title = match dir {
                    Direction::Left => gettext("Swap the pane with the one on its left"),
                    Direction::Right => gettext("Swap the pane with the one on its right"),
                    Direction::Up => gettext("Swap the pane with the one above it"),
                    Direction::Down => gettext("Swap the pane with the one below it"),
                };
                items.push(palette::Item {
                    shortcut: None,
                    preview: None,
                    pane: None,
                    title,
                    group: PANES.get(),
                    keys: shortcuts::label(id),
                    run: Box::new(move |app| {
                        app.swap_pane(dir);
                    }),
                });
            }
        }
        items.extend(self.port_items());
        items.extend(self.layout_items());
        // New tabs as splits are, each kind with the keys that pick it.
        if self.current_tabs().is_some() {
            for (id, place) in
                [(NEW_TAB, TabPlace::End), (NEW_CHILD_TAB, TabPlace::Child), (NEW_SIBLING_TAB, TabPlace::Sibling)]
            {
                let tab_keys = shortcuts::label(id);
                // The other kinds at the end have shortcuts of their own;
                // pane types don't.
                let made = self.new_panes().into_iter().enumerate().filter(|(i, made)| {
                    place != TabPlace::End || *i == 0 || matches!(made, NewPane::Typed(_) | NewPane::Local)
                });
                for (i, made) in made {
                    let keys = tab_keys.as_ref().and_then(|k| match (i, self.key_of(&made)) {
                        (0, _) => Some(k.clone()),
                        (_, Some(key)) => Some(panes::with_letter(k, key)),
                        (_, None) => None,
                    });
                    let kind = made.called(Called::Bare);
                    items.push(palette::Item {
                        shortcut: None,
                        preview: None,
                        pane: None,
                        title: match place {
                            // Translators: {kind} is such as "browser", or a
                            // pane type's name. If it would need another form
                            // here, use a colon: "New tab under this one:
                            // {kind}".
                            TabPlace::Child => gettext!("New {kind} tab under this one", kind),
                            // Translators: {kind} is such as "browser", or a
                            // pane type's name. If it would need another form
                            // here, use a colon: "New tab beside this one:
                            // {kind}".
                            TabPlace::Sibling => gettext!("New {kind} tab beside this one", kind),
                            // Translators: {kind} is such as "browser", or a
                            // pane type's name. If it would need another form
                            // here, use a colon: "New tab: {kind}".
                            _ => gettext!("New {kind} tab", kind),
                        },
                        group: TABS.get(),
                        keys,
                        run: Box::new(move |app| {
                            let page = app.current_tabs().and_then(|tabs| tabs.selected_page());
                            app.new_tab_as(&made, place, page.as_ref());
                        }),
                    });
                }
            }
        }
        // New panes in a peek, as new tabs are.
        if self.current_view().is_some() {
            let peek_keys = shortcuts::label(NEW_PEEK);
            // Tapped, they show the one hidden last.
            let hidden = self.kept_peek_title().is_some();
            for (i, made) in self.new_panes().into_iter().enumerate() {
                let keys = peek_keys.as_ref().and_then(|k| match (i, self.key_of(&made)) {
                    // They'd show the one hidden, where this makes another.
                    _ if self.has_kept_like(&made) => None,
                    (0, _) if !hidden => Some(k.clone()),
                    (_, Some(key)) => Some(panes::with_letter(k, key)),
                    (_, None) => None,
                });
                items.push(palette::Item {
                    shortcut: None,
                    preview: None,
                    pane: None,
                    // Translators: {pane} is such as "a browser", or a pane
                    // type's name. If it would need another form here, use a
                    // colon: "Open in a peek: {pane}".
                    title: gettext!("Open {pane} in a peek", pane = made.called(Called::A)),
                    group: PANES.get(),
                    keys,
                    run: Box::new(move |app| {
                        app.peek_new_pane(&made);
                    }),
                });
            }
        }
        // Connections used lately here, and those saved, each in a new tab.
        if let Some(view) = self.current_view() {
            let profile = self.view_profile_of(&view).id.clone();
            let workspace = (!is_host(&view)).then_some(view.as_str());
            for launch in connection::offered(&profile, workspace) {
                items.push(palette::Item {
                    shortcut: None,
                    preview: None,
                    pane: None,
                    title: gettext!("Connect to {name}", name = launch.name),
                    group: gettext("Connections"),
                    keys: None,
                    run: Box::new(move |app| {
                        app.connect_in_new_tab(&launch);
                    }),
                });
            }
        }
        for level in Level::ALL {
            let Some(switcher::Entry { title, go, .. }) = self.recent_entries(level).into_iter().nth(1) else {
                continue;
            };
            items.push(palette::Item {
                shortcut: None,
                preview: None,
                pane: None,
                title: level.back_to(&title),
                group: (if level == Level::Pane { PANES } else { TABS }).get(),
                keys: shortcuts::label(level.id()),
                run: go,
            });
        }
        if let Some(root) = self.tab_root() {
            let goto = shortcuts::find("go-to-pane").map(shortcuts::accels).unwrap_or_default();
            for (i, pane) in panes::ordered(&root).into_iter().enumerate() {
                let pane = pane.downgrade();
                let title = pane.upgrade().map(|p| panes::title(&p).shown).unwrap_or_default();
                items.push(palette::Item {
                    shortcut: None,
                    preview: Some(pane.clone()),
                    pane: Some(pane.clone()),
                    title: gettext!("Go to pane {n}: {title}", n = i + 1, title),
                    group: gettext("Open panes"),
                    keys: goto.get(i).and_then(|a| shortcuts::accel_label(a)),
                    run: Box::new(move |_| {
                        if let Some(pane) = pane.upgrade() {
                            panes::focus(&pane);
                        }
                    }),
                });
            }
        }
        if let Some(tabs) = self.current_tabs() {
            let selected = tabs.selected_page();
            let goto = shortcuts::find("go-to-tab").map(shortcuts::accels).unwrap_or_default();
            for (i, page) in (0..tabs.n_pages()).map(|i| tabs.nth_page(i)).enumerate() {
                let title = tabtitle::shown(&page);
                if Some(&page) != selected.as_ref() {
                    let (tabs_weak, page_weak) = (tabs.downgrade(), page.downgrade());
                    items.push(palette::Item {
                        shortcut: None,
                        preview: None,
                        pane: None,
                        title: gettext!("Go to tab: {title}", title),
                        group: gettext("Open tabs"),
                        keys: goto.get(i).and_then(|a| shortcuts::accel_label(a)),
                        run: Box::new(move |_| {
                            if let (Some(tabs), Some(page)) = (tabs_weak.upgrade(), page_weak.upgrade()) {
                                tabs.set_selected_page(&page);
                            }
                        }),
                    });
                    if leaf.is_some() {
                        let page_weak = page.downgrade();
                        items.push(palette::Item {
                            shortcut: None,
                            preview: None,
                            pane: None,
                            title: gettext!("Move the pane to tab: {title}", title),
                            group: PANES.get(),
                            keys: None,
                            run: Box::new(move |app| {
                                if let (Some(leaf), Some(page)) = (app.active_leaf(), page_weak.upgrade()) {
                                    app.move_to_tab(&leaf, Some(&page));
                                }
                            }),
                        });
                    }
                }
            }
        }
        if let Some(page) = self.current_tabs().and_then(|tabs| tabs.selected_page()) {
            for (app, label) in self.other_windows() {
                let (to, page) = (Rc::downgrade(&app), page.downgrade());
                items.push(palette::Item {
                    shortcut: None,
                    preview: None,
                    pane: None,
                    title: gettext!("Move the tab to window: {title}", title = label),
                    group: TABS.get(),
                    keys: None,
                    run: Box::new(move |this| {
                        if let (Some(to), Some(page)) = (to.upgrade(), page.upgrade()) {
                            this.send_tab(&page, Some(to));
                        }
                    }),
                });
            }
        }
        let status = self.status.borrow().clone();
        let profile = self.profile_id();
        let go = |name: String, title: String, keys: Option<String>| palette::Item {
            shortcut: None,
            preview: None,
            pane: None,
            title,
            group: gettext("Workspaces"),
            keys,
            run: Box::new(move |app| app.select(&name)),
        };
        if !self.current_view().is_some_and(|v| is_host(&v)) {
            // Translators: Host is the name of the entry for this computer,
            // which stays as it is.
            items.push(go(HOST.into(), gettext("Go to Host: this computer"), shortcuts::label("go-to-host")));
        }
        let goto = shortcuts::find(GO_TO_WORKSPACE).map(shortcuts::accels).unwrap_or_default();
        let ours = self.numbered_workspaces();
        for p in &status.workspaces {
            if self.current_view().as_deref() == Some(p.name.as_str()) {
                continue;
            }
            let short = Workspace::short(&p.name);
            let title = if p.profile == profile || status.profiles.len() < 2 {
                gettext!("Go to workspace {name}", name = short)
            } else {
                gettext!("Go to workspace {name} in {profile}", name = short, profile = status.profile_name(&p.profile),)
            };
            let keys = ours.iter().position(|w| *w == p.name).and_then(|i| goto.get(i));
            items.push(go(p.name.clone(), title, keys.and_then(|a| shortcuts::accel_label(a))));
        }
        for p in status.profiles.iter().filter(|p| p.id != profile) {
            let id = p.id.clone();
            items.push(palette::Item {
                shortcut: None,
                preview: None,
                pane: None,
                title: gettext!("Switch to profile {name}", name = p.name),
                group: gettext("Profiles"),
                keys: None,
                run: Box::new(move |app| app.set_profile(&id, None)),
            });
        }
        items.extend(self.preference_items());
        items
    }

    /// Alt+arrows: to the pane that way, within the tab. With none that
    /// way, a terminal doesn't get the keys either, as a shell would print
    /// the end of the sequence they send; other panes do.
    fn move_focus(&self, dir: Direction) -> bool {
        let Some(leaf) = self.active_leaf() else { return false };
        if let Some(next) = panes::neighbor(&leaf, dir) {
            panes::focus(&next);
            return true;
        }
        leaf.widget_name() != Kind::Editor.name() && shortcut_kind(&leaf) == Kind::Terminal.name()
    }

    fn zoom(&self, factor: Option<f64>) -> bool {
        self.active_leaf()
            .is_some_and(|l| terminal::zoom(&l, factor) || browser::zoom(&l, factor) || viewer::zoom(&l, factor))
    }
}

/// Opens the bar that finds text in what the pane at `leaf` shows: a
/// terminal's output or a page. False when it shows neither.
fn find_in(leaf: &gtk::Widget) -> bool {
    terminal::find(leaf) || browser::find(leaf) || viewer::find(leaf)
}

/// What closing ends in programs that have yet to close their windows.
fn unsaved() -> Said {
    said!("What isn't saved in a program that's still open is lost.")
}

/// A terminal running something, or a program that was asked to close its
/// windows and hasn't (see `closing`), for asking before it's closed.
struct Busy {
    /// The view it's in: a workspace's name, or a profile's `host_key`.
    view: String,
    place: BusyIn,
    /// Its number in the tab or peek, its own number, and its title.
    pane: usize,
    id: Option<u64>,
    title: Said,
    /// What it's running; empty when only its shell said it's busy.
    program: String,
    /// insulrd keeps it running when Insulr closes.
    kept: bool,
    /// It's a program with windows still open.
    open: bool,
    leaf: glib::WeakRef<gtk::Widget>,
}

/// Where in its view what runs is: in a tab, or in the peek whose panes
/// this box holds.
#[derive(Clone, PartialEq)]
enum BusyIn {
    Tab(adw::TabPage),
    Peek(gtk::Box),
}

impl Busy {
    /// It as a command prints it: its pane, where that is, and what runs.
    fn line(&self) -> String {
        let place = if is_host(&self.view) { "Host" } else { Workspace::short(&self.view) };
        let pane = match (self.id, &self.place) {
            (Some(id), _) => format!("pane {id}"),
            (None, BusyIn::Tab(page)) => format!("pane {} of tab \"{}\"", self.pane, tabtitle::of(page).english),
            (None, BusyIn::Peek(_)) => format!("pane {} of a peek", self.pane),
        };
        let what = if self.program.is_empty() { "a command" } else { &self.program };
        format!("{pane} in {place}, \"{}\": {what}", self.title.english)
    }
}

/// What a person is asked before closing, while something in it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Closing {
    Window,
    Tab,
    Pane,
    Stack,
    /// Those a terminal opened, in any tab.
    Panes,
}

impl Closing {
    /// The question.
    fn heading(self) -> Said {
        match self {
            Closing::Window => said!("Close Window?"),
            Closing::Tab => said!("Close Tab?"),
            Closing::Pane => said!("Close Pane?"),
            Closing::Stack => said!("Close Stack?"),
            Closing::Panes => said!("Close Panes?"),
        }
    }

    /// The button that says yes.
    fn close(self) -> Said {
        match self {
            Closing::Window => said!("Close Window"),
            Closing::Tab => said!("Close Tab"),
            Closing::Pane => said!("Close Pane"),
            Closing::Stack => said!("Close Stack"),
            Closing::Panes => said!("Close Panes"),
        }
    }

    /// What it ends: what's `running` in it, and the peeks `hidden` from a
    /// tab.
    fn body(self, running: bool, hidden: bool) -> Said {
        match self {
            Closing::Window => said!("Closing the window stops what's still running in it."),
            Closing::Tab if running && hidden => {
                said!("Closing the tab stops what's still running in it, and in its hidden peeks.")
            }
            Closing::Tab if hidden => said!("Closing the tab ends its hidden peeks, and what runs in them."),
            Closing::Tab => said!("Closing the tab stops what's still running in it."),
            Closing::Pane => said!("Closing the pane stops what's still running in it."),
            Closing::Stack => said!("Closing the stack stops what's still running in it."),
            Closing::Panes => said!("Closing the panes stops what's still running in them."),
        }
    }
}

/// Whether closing the pane `leaf` asks first while it runs something, which
/// its pane type can leave out.
fn asks_before_closing(leaf: &gtk::Widget) -> bool {
    let Some((name, settings)) = panes::remembered_type(leaf).zip(settings_of(leaf)) else { return true };
    let settings = settings.borrow();
    settings.pane_types.iter().find(|typed| typed.name == name).is_none_or(|typed| typed.ask_before_closing)
}

/// Whether what the pane `leaf` runs goes on when Insulr closes.
fn outlives_insulr(leaf: &gtk::Widget) -> bool {
    terminal::outlives_insulr(leaf) || app::outlives_insulr(leaf) || follow::stands_in(leaf)
}

/// The panes of the programs in `running` whose windows are still open.
fn still_open_of(running: &[Busy]) -> closing::Panes {
    running.iter().filter(|busy| busy.open).map(|busy| busy.leaf.clone()).collect()
}

/// Gives those of `leaves` that haven't closed by the time it's called, each
/// with the window it's in by then.
fn still_there(leaves: &[gtk::Widget]) -> impl Fn() -> Vec<(Rc<App>, gtk::Widget)> + Clone + 'static {
    let leaves: closing::Panes = leaves.iter().map(|leaf| leaf.downgrade()).collect();
    move || {
        let open = leaves.iter().filter_map(|leaf| leaf.upgrade());
        open.filter_map(|leaf| Some((closing::app_with(&leaf)?, leaf))).collect()
    }
}

/// What the pane `leaf` is running, if closing it ends that: in its terminal,
/// or in the one it stands for, which another Insulr shows.
fn busy(leaf: &gtk::Widget) -> Option<String> {
    terminal::busy(leaf).or_else(|| app::busy(leaf)).or_else(|| follow::busy_elsewhere(leaf))
}

/// What the terminals at `place` in `view` are running (only those of
/// `only`'s panes, given them), and the programs there that were asked to
/// close their windows and haven't, but for those that close unasked.
fn running(view: &str, place: BusyIn, only: Option<&[gtk::Widget]>) -> Vec<Busy> {
    let root = match &place {
        BusyIn::Tab(page) => page.child(),
        BusyIn::Peek(holder) => holder.clone().upcast(),
    };
    // Those behind other panes too.
    numbered(&root)
        .iter()
        .filter(|(_, leaf)| only.is_none_or(|only| only.contains(leaf)))
        .filter_map(|(i, leaf)| {
            let open = closing::is_open(leaf);
            let program = busy(leaf).or_else(|| open.then(|| app::program_in(leaf).unwrap_or_default()));
            let program = program.filter(|_| asks_before_closing(leaf))?;
            Some(Busy {
                view: view.to_string(),
                place: place.clone(),
                pane: *i,
                id: panes::id(leaf),
                title: panes::title(leaf),
                program,
                kept: outlives_insulr(leaf),
                open,
                leaf: leaf.downgrade(),
            })
        })
        .collect()
}

/// Every pane of the tab whose root is `root` with its number there: those
/// of a stack have its number, the one in front first.
fn numbered(root: &gtk::Widget) -> Vec<(usize, gtk::Widget)> {
    let places = panes::ordered(root).into_iter().enumerate();
    places
        .flat_map(|(i, front)| {
            let behind = panes::stacked(&front).into_iter().filter(|pane| *pane != front).collect::<Vec<_>>();
            std::iter::once(front).chain(behind).map(move |pane| (i + 1, pane)).collect::<Vec<_>>()
        })
        .collect()
}

/// Closes `opened`, panes each with the window it's in, without asking:
/// those of each window together, as `App::close_panes_now` closes them.
fn close_now_anywhere(opened: &[(Rc<App>, gtk::Widget)]) {
    let mut by_window: Vec<(Rc<App>, Vec<gtk::Widget>)> = Vec::new();
    for (app, leaf) in opened {
        match by_window.iter_mut().find(|(other, _)| Rc::ptr_eq(other, app)) {
            Some((_, leaves)) => leaves.push(leaf.clone()),
            None => by_window.push((app.clone(), vec![leaf.clone()])),
        }
    }
    for (app, leaves) in by_window {
        app.close_panes_now(&leaves);
    }
}

/// Closes tab `page` of `tabs` without asking. One asked about already
/// stays until that's answered.
fn close_tab_now(tabs: &adw::TabView, page: &adw::TabPage) {
    if !asking::is_up(&closing_tab(page)) {
        CLOSE_ASKED.set(page, true);
        tabs.close_page(page);
    }
}

/// What asking before the panes `leaves` close is about (see
/// `asking::again`).
fn closing_panes(leaves: &[gtk::Widget]) -> String {
    let ids: Vec<String> = leaves.iter().filter_map(panes::id).map(|id| id.to_string()).collect();
    format!("closing panes {}", ids.join(","))
}

/// What asking before tab `page` closes is about (see `asking::again`).
fn closing_tab(page: &adw::TabPage) -> String {
    format!("closing tab {:p}", page.as_ptr())
}

/// The toast that says `message`, as `App::toast` has it.
fn message_toast(message: &str) -> adw::Toast {
    crate::dialogs::plain_toast(message).timeout(6).build()
}

/// The button under `w` labeled `label`.
fn button_labeled(w: &gtk::Widget, label: &str) -> Option<gtk::Button> {
    if let Some(button) = w.downcast_ref::<gtk::Button>().filter(|b| b.label().as_deref() == Some(label)) {
        return Some(button.clone());
    }
    std::iter::successors(w.first_child(), |c| c.next_sibling()).find_map(|c| button_labeled(&c, label))
}

/// The tab whose root is `root`, and the tab view it's in, in whichever
/// window.
fn page_of_root(root: &gtk::Widget) -> Option<(adw::TabView, adw::TabPage)> {
    let tabs = root.ancestor(adw::TabView::static_type()).and_downcast::<adw::TabView>()?;
    let page = (0..tabs.n_pages()).map(|i| tabs.nth_page(i)).find(|p| p.child() == *root)?;
    Some((tabs, page))
}

/// The processes the pane at `leaf` started, and those its web views'
/// pages run in.
fn pane_processes(leaf: gtk::Widget) -> usage::Started {
    let started = app::started(&leaf);
    let mut pids = terminal::pids(&leaf);
    pids.extend(started.pids);
    pids.extend(usage::web_pids(&leaf));
    usage::Started { shared: started.shared, pids }
}

/// The pane of the tab whose root is `root` that it names and returns to:
/// its last active one, else its first.
/// A dot of the accent color `color`, as a tab bar shows before a
/// tab's title.
fn color_dot(color: &str) -> Option<gio::Icon> {
    let rgba = crate::profiles::color(color)?;
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='16' height='16'><circle cx='8' cy='8' r='5' fill='{}'/></svg>",
        crate::profiles::hex(rgba)
    );
    Some(gio::BytesIcon::new(&glib::Bytes::from_owned(svg.into_bytes())).upcast())
}

fn tab_name(page: &adw::TabPage) -> Option<String> {
    TAB_NAME.get(page)
}

/// What a list calls the tab `page`, at `index` among its view's: its
/// title, as its tab shows it, else its place.
fn tab_label(page: &adw::TabPage, index: usize) -> Said {
    match tabtitle::of(page) {
        // Translators: A tab without a title, by its place among the others.
        title if title.shown.is_empty() => said!("tab {n}", n = index + 1),
        title => title,
    }
}

/// What a list calls the tab the pane `leaf` is in, or the one that the
/// peek it's in belongs to.
fn tab_of(leaf: &gtk::Widget) -> Option<Said> {
    let root = match panes::root_of(leaf) {
        Some(root) => root,
        None => Shared::get().app_of(leaf)?.peek_with(leaf)?.tab?.child(),
    };
    let (tabs, page) = page_of_root(&root)?;
    Some(tab_label(&page, usize::try_from(tabs.page_position(&page)).unwrap_or(0)))
}

/// Where the pane `leaf` is, as lists say it: its workspace, or Host, and
/// its tab.
pub fn place_of(leaf: &gtk::Widget) -> Option<String> {
    if storybook::running() {
        return None;
    }
    let app = Shared::get().app_of(leaf)?;
    let view = panes::view_of(leaf)?;
    let (tabs, page) = panes::root_of(leaf).and_then(|root| page_of_root(&root))?;
    let tab = tab_label(&page, usize::try_from(tabs.page_position(&page)).unwrap_or(0));
    Some(format!("{} › {}", app.listed_view(&view), tab.shown))
}

/// Whether Insulr's shortcuts are sent to every pane instead (see
/// `App::set_pass_shortcuts`).
pub fn shortcuts_passed() -> bool {
    SHARED.with(|cell| cell.get().is_some_and(|shared| shared.settings.borrow().pass_shortcuts))
}

/// `profile`'s own pane types, but for those not filled in yet.
fn pane_types(profile: &Profile) -> Vec<PaneType> {
    let filled_in = |typed: &&PaneType| !typed.name.trim().is_empty() && !typed.command.trim().is_empty();
    profile.settings.borrow().pane_types.iter().filter(filled_in).cloned().collect()
}

/// Whether a tab was given a name of its own, rather than being named
/// after its active pane.
pub fn has_own_name(page: &adw::TabPage) -> bool {
    TAB_NAME.is_set(page)
}

/// The title `page` shows with `active` as its active pane, and after it
/// what an agent in it said, when the preferences put that there.
fn tab_title(page: &adw::TabPage, active: &gtk::Widget) -> Said {
    let title = match tab_name(page) {
        Some(name) => panes::fill_in(active, &name),
        None => panes::title(active),
    };
    match marks::said_in_tab_title(page, active) {
        Some(said) => Said { shown: i18n::labeled(&title.shown, &said), english: format!("{}: {said}", title.english) },
        None => title,
    }
}

fn active_of(root: &gtk::Widget) -> Option<gtk::Widget> {
    let leaves = panes::leaves(root);
    leaves.iter().find(|l| l.has_css_class("active")).or(leaves.first()).cloned()
}

/// Marks the tab whose root is `root` with what its panes' agents are
/// doing (see `marks`).
pub fn mark_tab(root: &gtk::Widget) {
    marks::mark_tab(root);
}

thread_local! {
    /// The tabs to mark again once the main loop is idle.
    static TABS_DUE: RefCell<Vec<glib::WeakRef<gtk::Widget>>> = const { RefCell::new(Vec::new()) };
}

/// Marks the tab whose root is `root` again, and its workspace's rows,
/// once the main loop is next idle: what its panes show out of sight has
/// changed.
pub fn mark_tab_soon(root: &gtk::Widget) {
    // The storybook's tabs show what it gives them.
    if storybook::running() {
        return;
    }
    let first = TABS_DUE.with_borrow_mut(|due| {
        let first = due.is_empty();
        if !due.iter().any(|r| r.upgrade().as_ref() == Some(root)) {
            due.push(root.downgrade());
        }
        first
    });
    if !first {
        return;
    }
    glib::idle_add_local_once(|| {
        let roots: Vec<gtk::Widget> =
            TABS_DUE.with_borrow_mut(std::mem::take).iter().filter_map(|r| r.upgrade()).collect();
        let shared = Shared::get();
        let mut views: Vec<(Rc<App>, String)> = Vec::new();
        for root in &roots {
            marks::mark_tab(root);
            if let (Some(app), Some(view)) = (shared.app_of(root), panes::view_of(root))
                && !views.iter().any(|(a, v)| Rc::ptr_eq(a, &app) && *v == view)
            {
                views.push((app, view));
            }
        }
        for (app, view) in views {
            app.mark_workspace(&view);
        }
    });
}

/// Runs `f` as `scroller`'s list is double-clicked where it shows
/// nothing: not on a row or a button, nor on any words.
fn on_empty_double_click(scroller: &gtk::ScrolledWindow, f: impl Fn() + 'static) {
    let double = gtk::GestureClick::builder()
        .button(gdk::BUTTON_PRIMARY)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    double.connect_pressed(move |gesture, presses, x, y| {
        let Some(scroller) = gesture.widget() else { return };
        if presses != 2 {
            return;
        }
        let picked = scroller.pick(x, y, gtk::PickFlags::DEFAULT);
        let container =
            |w: &gtk::Widget| w.is::<gtk::Box>() || w.is::<gtk::ListBox>() || w.is::<gtk::Viewport>() || w == &scroller;
        let empty = picked.is_some_and(|picked| {
            std::iter::successors(Some(picked), |w| w.parent()).take_while(|w| w != &scroller).all(|w| container(&w))
        });
        if empty {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            f();
        }
    });
    scroller.add_controller(double);
}

/// Shows how the tab whose root is `root` is arranged now, where its
/// window says how the tab shown is: an arrangement changed it, or stopped
/// placing its panes.
pub fn arrangement_changed(root: &gtk::Widget) {
    if storybook::running() {
        return;
    }
    if let Some(app) = Shared::get().app_of(root) {
        app.show_scrolling();
    }
}

/// The preferences of the profile whose view `widget` is in, once it's in
/// one.
pub fn settings_of(widget: &gtk::Widget) -> Option<Rc<RefCell<crate::settings::Settings>>> {
    if storybook::running() {
        return None;
    }
    let view = panes::view_of(widget)?;
    let app = Shared::get().app_of(widget)?;
    Some(app.view_profile_of(&view).settings.clone())
}

/// Marks every window's panes, tabs and workspaces again with what their
/// agents are doing, as the preferences for that now say.
pub fn mark_agents_again() {
    if storybook::running() {
        return;
    }
    for app in Shared::get().windows() {
        app.mark_agents();
    }
}

/// Whether the profile of the pane `leaf` has a connection that drops made
/// again by itself.
pub fn reconnects(leaf: &gtk::Widget) -> bool {
    let app = Shared::get().app_of(leaf);
    let profile = app.zip(panes::view_of(leaf)).map(|(app, view)| app.view_profile_of(&view));
    profile.is_none_or(|profile| profile.settings.borrow().reconnect_dropped)
}

/// The connection of the pane `leaf` is back after it dropped. When it's the
/// one its workspace's terminals run, what its browser goes through dropped
/// with it, though it may not have noticed yet, and starts again.
pub fn connection_back(leaf: &gtk::Widget) {
    let Some((app, view)) = Shared::get().app_of(leaf).zip(panes::view_of(leaf)) else { return };
    let command = connection::launch(leaf).map(|launch| launch.command);
    let ours = app.terminal_connection(&view).is_some_and(|launch| Some(&launch.command) == command.as_ref());
    if ours && crate::tunnel::had(&view) && !app.route_browser(&view, true) {
        crate::tunnel::stop(&view);
    }
}

/// Marks the pane `leaf` with what the agent in its terminal is doing, and
/// its tab and workspace, once it's in its tab.
pub fn mark_agent_soon(leaf: &gtk::Widget) {
    if storybook::running() {
        return;
    }
    let leaf = leaf.downgrade();
    glib::idle_add_local_once(move || {
        let Some(leaf) = leaf.upgrade() else { return };
        if Shared::get().app_of(&leaf).is_none() {
            return;
        }
        marks::mark_pane(&leaf);
        // As Insulr starts, every terminal is marked, and a workspace's
        // tally goes through all it has: once for all of them.
        if let Some(root) = panes::root_of(&leaf) {
            mark_tab_soon(&root);
        }
    });
}

/// What a sidebar row's panes use, under its name.
pub const SPLIT_RIGHT_ICON: &str = "insulr-split-right-symbolic";
const SPLIT_DOWN_ICON: &str = "insulr-split-down-symbolic";
/// A new tab: a square with a plus in it, which some icon themes draw as
/// a folder's tab instead.
pub const NEW_TAB_ICON: &str = "insulr-tab-new-symbolic";
/// Archived workspaces: a box with its lid on.
const ARCHIVE_ICON: &str = "insulr-archive-symbolic";
/// A terminal's variables button: a value in braces.
pub const ENV_ICON: &str = "insulr-environment-symbolic";
/// Where a stack's tabs go next, on the button in its header: a pane with
/// its tabs on a strip along the top, down the left or down the right, or
/// a row for each pane's header with the one in front open.
pub const STACK_TOP_ICON: &str = "insulr-stack-tabs-top-symbolic";
pub const STACK_LEFT_ICON: &str = "insulr-stack-tabs-left-symbolic";
pub const STACK_RIGHT_ICON: &str = "insulr-stack-tabs-right-symbolic";
pub const STACK_ACCORDION_ICON: &str = "insulr-stack-accordion-symbolic";
/// Equal sizes for the tab's panes: a pane split in two, both sides
/// pointing the divider to the middle.
const EQUALIZE_ICON: &str = "insulr-equalize-symbolic";

/// Insulr's own icons, those no icon theme has or that themes draw
/// differently: the queue's ring and bell, a pane with a plus beside it or
/// below it, as Tilix's split buttons have, a new tab, a box for the
/// archived workspaces, where a stack's tabs go, equal sizes, and a
/// program's windows.
const ICONS: [(&str, &str); 11] = [
    (
        ARCHIVE_ICON,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><path d="M1 2h14v4H1z"/><path fill-rule="evenodd" d="M2 7h12v6c0 1.105-.895 2-2 2H4c-1.105 0-2-.895-2-2zm4 2v2h4V9z"/></g></svg>"##,
    ),
    (
        ENV_ICON,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><path d="M6 1h-.5C4.1 1 3.5 1.9 3.5 3.2v2.6c0 1.1-.5 1.6-1.5 1.7v1c1 .1 1.5.6 1.5 1.7v2.6c0 1.3.6 2.2 2 2.2H6v-1.5h-.3c-.5 0-.7-.3-.7-.9V10c0-1.1-.4-1.7-1.1-2 .7-.3 1.1-.9 1.1-2V3.4c0-.6.2-.9.7-.9H6z"/><path d="M10 1h.5c1.4 0 2 .9 2 2.2v2.6c0 1.1.5 1.6 1.5 1.7v1c-1 .1-1.5.6-1.5 1.7v2.6c0 1.3-.6 2.2-2 2.2H10v-1.5h.3c.5 0 .7-.3.7-.9V10c0-1.1.4-1.7 1.1-2-.7-.3-1.1-.9-1.1-2V3.4c0-.6-.2-.9-.7-.9H10z"/><path d="M8 6.5a1.5 1.5 0 1 1 0 3 1.5 1.5 0 1 1 0-3z"/></g></svg>"##,
    ),
    (queue::BELL_ICON, queue::BELL_SVG),
    (
        SPLIT_RIGHT_ICON,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><path fill-rule="evenodd" d="M3 1C1.355 1 0 2.355 0 4v8c0 1.645 1.355 3 3 3h3c1.645 0 3-1.355 3-3V4c0-1.645-1.355-3-3-3zm0 2h3c.57 0 1 .43 1 1v8c0 .57-.43 1-1 1H3c-.57 0-1-.43-1-1V4c0-.57.43-1 1-1z"/><path d="M12 5h2v2h2v2h-2v2h-2V9h-2V7h2z"/></g></svg>"##,
    ),
    (
        SPLIT_DOWN_ICON,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><path fill-rule="evenodd" d="M4 0C2.355 0 1 1.355 1 3v3c0 1.645 1.355 3 3 3h8c1.645 0 3-1.355 3-3V3c0-1.645-1.355-3-3-3zm0 2h8c.57 0 1 .43 1 1v3c0 .57-.43 1-1 1H4c-.57 0-1-.43-1-1V3c0-.57.43-1 1-1z"/><path d="M7 10h2v2h2v2H9v2H7v-2H5v-2h2z"/></g></svg>"##,
    ),
    (
        NEW_TAB_ICON,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><path fill-rule="evenodd" d="M3 0C1.355 0 0 1.355 0 3v10c0 1.645 1.355 3 3 3h10c1.645 0 3-1.355 3-3V3c0-1.645-1.355-3-3-3zm0 2h10c.57 0 1 .43 1 1v10c0 .57-.43 1-1 1H3c-.57 0-1-.43-1-1V3c0-.57.43-1 1-1z"/><path d="M7 4h2v3h3v2H9v3H7V9H4V7h3z"/></g></svg>"##,
    ),
    (
        STACK_TOP_ICON,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><path fill-rule="evenodd" d="M3 0h10c1.645 0 3 1.355 3 3v10c0 1.645-1.355 3-3 3H3c-1.645 0-3-1.355-3-3V3c0-1.645 1.355-3 3-3zm0 2c-.57 0-1 .43-1 1v10c0 .57.43 1 1 1h10c.57 0 1-.43 1-1V3c0-.57-.43-1-1-1z"/><path d="M2 6h12v1H2z"/><path d="M3 3h5v3H3z"/><path d="M9 4h4v2H9z" opacity=".4"/></g></svg>"##,
    ),
    (
        STACK_LEFT_ICON,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><path fill-rule="evenodd" d="M3 0h10c1.645 0 3 1.355 3 3v10c0 1.645-1.355 3-3 3H3c-1.645 0-3-1.355-3-3V3c0-1.645 1.355-3 3-3zm0 2c-.57 0-1 .43-1 1v10c0 .57.43 1 1 1h10c.57 0 1-.43 1-1V3c0-.57-.43-1-1-1z"/><path d="M6 2h1v12H6z"/><path d="M3 3h3v5H3z"/><path d="M4 9h2v4H4z" opacity=".4"/></g></svg>"##,
    ),
    (
        STACK_RIGHT_ICON,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><path fill-rule="evenodd" d="M3 0h10c1.645 0 3 1.355 3 3v10c0 1.645-1.355 3-3 3H3c-1.645 0-3-1.355-3-3V3c0-1.645 1.355-3 3-3zm0 2c-.57 0-1 .43-1 1v10c0 .57.43 1 1 1h10c.57 0 1-.43 1-1V3c0-.57-.43-1-1-1z"/><path d="M9 2h1v12H9z"/><path d="M10 3h3v5h-3z"/><path d="M10 9h2v4h-2z" opacity=".4"/></g></svg>"##,
    ),
    (
        STACK_ACCORDION_ICON,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><path fill-rule="evenodd" d="M3 0h10c1.645 0 3 1.355 3 3v10c0 1.645-1.355 3-3 3H3c-1.645 0-3-1.355-3-3V3c0-1.645 1.355-3 3-3zm0 2c-.57 0-1 .43-1 1v10c0 .57.43 1 1 1h10c.57 0 1-.43 1-1V3c0-.57-.43-1-1-1z"/><path d="M3 3h10v2H3z" opacity=".4"/><path d="M2 6h12v2H2z"/><path d="M3 11h10v2H3z" opacity=".4"/></g></svg>"##,
    ),
    (
        EQUALIZE_ICON,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><path fill-rule="evenodd" d="M3 0h10c1.645 0 3 1.355 3 3v10c0 1.645-1.355 3-3 3H3c-1.645 0-3-1.355-3-3V3c0-1.645 1.355-3 3-3zm0 2c-.57 0-1 .43-1 1v10c0 .57.43 1 1 1h10c.57 0 1-.43 1-1V3c0-.57-.43-1-1-1z"/><path d="M7 2h2v12H7z"/><path d="M3 5l3 3-3 3z"/><path d="M13 5l-3 3 3 3z"/></g></svg>"##,
    ),
];

/// Writes `ICONS` where the icon theme finds them, which the runtime
/// directory is. Symbolic, they take the theme's colors as Adwaita's do.
fn install_icons() {
    let dir = match paths::private_runtime_dir() {
        Ok(dir) => dir.join("icons"),
        Err(e) => return eprintln!("insulr: couldn't write icons: {e:#}"),
    };
    // In a theme's directory: GTK 4.18 draws a symbolic icon that sits
    // straight in a search path in the colors its file has.
    let actions = dir.join("hicolor/scalable/actions");
    let written = std::fs::create_dir_all(&actions).is_ok()
        && ICONS.iter().all(|(name, svg)| std::fs::write(actions.join(format!("{name}.svg")), svg).is_ok());
    if !written {
        eprintln!("insulr: couldn't write icons to {}", actions.display());
    }
    // Insulr's own, for About, where it isn't installed.
    let apps = dir.join("hicolor/scalable/apps");
    let icon = include_str!("../data/dev.insulr.Insulr.svg");
    if std::fs::create_dir_all(&apps).and_then(|_| std::fs::write(apps.join("dev.insulr.Insulr.svg"), icon)).is_err() {
        eprintln!("insulr: couldn't write Insulr's icon to {}", apps.display());
    }
    if let Some(display) = gdk::Display::default() {
        gtk::IconTheme::for_display(&display).add_search_path(&dir);
    }
}

/// The button on a sidebar row that folds away the tabs listed under it,
/// while they're listed there.
fn fold_button() -> gtk::Button {
    gtk::Button::builder()
        .icon_name("pan-down-symbolic")
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .visible(false)
        .focus_on_click(false)
        .css_classes(["flat", "circular", "sidebar-fold"])
        .build()
}

/// What a meter's hide button does: hides the machine `name` in the
/// window `id`'s profile (see `App::hide_host`).
fn hides_meter(shared: &Rc<Shared>, id: u64, name: &str) -> Option<Box<dyn Fn()>> {
    let (shared, name) = (Rc::downgrade(shared), name.to_string());
    Some(Box::new(move || {
        let windows = shared.upgrade().map(|shared| shared.windows()).unwrap_or_default();
        if let Some(this) = windows.iter().find(|app| app.id == id) {
            this.hide_host(&name, true);
        }
    }))
}

/// A sidebar row's icon, with `fold` over it, which shows in its place
/// while the pointer is on the row or the keyboard on it (see `show_folds`).
fn fold_face(icon: &gtk::Image, fold: &gtk::Button) -> gtk::Overlay {
    icon.add_css_class("fold-icon");
    let face = gtk::Overlay::builder().child(icon).valign(gtk::Align::Center).css_classes(["fold-face"]).build();
    face.add_overlay(fold);
    face
}

/// The menus under `w` made of `model`: those a tab bar has made of the tab
/// menu, one for each of its two rows of tabs that has opened it.
fn bar_menus(w: &gtk::Widget, model: &gio::Menu, out: &mut Vec<gtk::PopoverMenu>) {
    if let Some(menu) = w.downcast_ref::<gtk::PopoverMenu>()
        && menu.menu_model().as_ref() == Some(model.upcast_ref())
    {
        out.push(menu.clone());
    }
    std::iter::successors(w.first_child(), |c| c.next_sibling()).for_each(|c| bar_menus(&c, model, out));
}

/// Has the arrows and Tab move the focus among the items of `menu`, a
/// tab's or a terminal's. A menu asks its window to move the focus, and the
/// window gets to the menu by way of what the menu is on. A scrolled list,
/// a tab bar and a box don't pass that on to a menu of theirs: they move
/// the focus to something of their own, out of the menu, which then takes
/// no more keys.
pub(crate) fn keep_keys_in(menu: &gtk::PopoverMenu) {
    /// The button that heads the submenu showing under `w`, which goes
    /// back to the menu it's in.
    fn heading(w: &gtk::Widget) -> Option<gtk::Widget> {
        if !w.is_mapped() {
            return None;
        }
        if w.type_().name() == "GtkModelButton" && w.has_css_class("title") {
            return Some(w.clone());
        }
        std::iter::successors(w.first_child(), |c| c.next_sibling()).find_map(|c| heading(&c))
    }
    menu.connect_move_focus(|menu, direction| {
        menu.stop_signal_emission_by_name("move-focus");
        menu.set_mnemonics_visible(true);
        // Left goes back from anywhere in a submenu, not only from its
        // heading.
        if direction == gtk::DirectionType::Left
            && let Some(heading) = heading(menu.upcast_ref())
        {
            heading.activate();
            return;
        }
        menu.child_focus(direction);
    });
    // Up and Down go through the radios of the Arrange submenu one by one
    // without picking them, as they go through a menu's own items. Left to
    // themselves, the radios of a group take the focus only on the one
    // that's picked, and pick the one an arrow goes to: going down past
    // an arrangement without a main pane would take away the sides
    // listed further down. Off either end, the menu has the key.
    let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    keys.connect_key_pressed(|keys, key, _, _| {
        use gdk::Key as K;
        fn radios(w: &gtk::Widget, within: bool, out: &mut Vec<gtk::CheckButton>) {
            if !w.is_mapped() {
                return;
            }
            let within = within || w.widget_name() == ARRANGE_MENU;
            match w.downcast_ref::<gtk::CheckButton>().filter(|_| within) {
                Some(radio) => out.push(radio.clone()),
                None => {
                    std::iter::successors(w.first_child(), |c| c.next_sibling()).for_each(|c| radios(&c, within, out))
                }
            }
        }
        let down = match key {
            K::Up | K::KP_Up => false,
            K::Down | K::KP_Down => true,
            _ => return glib::Propagation::Proceed,
        };
        let mut shown = Vec::new();
        if let Some(menu) = keys.widget() {
            radios(&menu, false, &mut shown);
        }
        // With the focus on none of them, it's on the submenu's heading:
        // on to the first of them, or back to the last.
        let next = match (shown.iter().position(|radio| radio.has_focus()), down) {
            (Some(at), true) => shown.get(at + 1),
            (Some(at), false) => at.checked_sub(1).and_then(|before| shown.get(before)),
            (None, true) => shown.first(),
            (None, false) => shown.last(),
        };
        match next {
            Some(next) => {
                next.grab_focus();
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        }
    });
    menu.add_controller(keys);
}

/// A header button that, held down or right-clicked, or with the Menu key,
/// offers `menu` in place of what clicking it does, and the popover that
/// shows it.
fn hold_button(icon: &str, menu: &gio::Menu) -> (gtk::Button, gtk::PopoverMenu) {
    let button = gtk::Button::builder().icon_name(icon).build();
    let popover = gtk::PopoverMenu::from_model(Some(menu));
    popover.set_parent(&button);
    button.connect_destroy(glib::clone!(
        #[weak]
        popover,
        move |_| popover.unparent()
    ));
    let hold = gtk::GestureLongPress::new();
    hold.connect_pressed(glib::clone!(
        #[weak]
        popover,
        move |gesture, _, _| {
            // Claimed, so letting go isn't a click as well.
            gesture.set_state(gtk::EventSequenceState::Claimed);
            popover.popup();
        }
    ));
    button.add_controller(hold);
    leaving::menu_on(
        &button,
        glib::clone!(
            #[weak]
            popover,
            #[upgrade_or]
            false,
            move |_, _| {
                popover.popup();
                true
            }
        ),
    );
    (button, popover)
}

/// A list of the sidebars' rows, each of which shows a view, called `name`
/// by a screen reader.
fn view_list(name: &str) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .css_classes(["navigation-sidebar"])
        .accessible_role(gtk::AccessibleRole::TabList)
        .build();
    crate::a11y::name(&list, name);
    crate::a11y::tell_selection(&list);
    list
}

/// The rows for workspace `name` in the sidebars, the full and the compact
/// one, with nothing yet that acts on them: the window wires them (see
/// `App::workspace_row`), and the storybook shows them as they are.
fn new_workspace_row(name: &str) -> WorkspaceRow {
    let icon = gtk::Image::from_icon_name(crate::profiles::DEFAULT_WORKSPACE_ICON);
    let title = gtk::Label::builder()
        .label(Workspace::short(name))
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    let detail = gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::Middle)
        .css_classes(["caption", "dim-label"])
        .build();
    let said = gtk::Label::builder()
        .xalign(0.0)
        .visible(false)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["caption", "workspace-said"])
        .build();
    let cues = marks::RowCues::new(&title, Some(&said));
    let usage = usage_label();
    let text =
        gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).valign(gtk::Align::Center).build();
    text.append(&name_line(&cues));
    text.append(&said);
    text.append(&detail);
    text.append(&usage);
    let menu = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(gettext("Workspace menu"))
        .valign(gtk::Align::Center)
        .css_classes(["flat", "circular", "row-menu"])
        .build();
    let number = number_badge("");
    let row_box = gtk::Box::builder().spacing(10).css_classes(["workspace-row"]).build();
    let fold = fold_button();
    row_box.append(&fold_face(&icon, &fold));
    row_box.append(&text);
    row_box.append(&number);
    row_box.append(&menu);
    let row = gtk::ListBoxRow::builder()
        .child(&row_box)
        .name(name)
        .focus_on_click(false)
        .accessible_role(gtk::AccessibleRole::Tab)
        .build();

    let compact_box = gtk::Box::builder().halign(gtk::Align::Center).css_classes(["workspace-row"]).build();
    let initials = gtk::Label::builder().label(initials(Workspace::short(name))).css_classes(["heading"]).build();
    let compact_icon = gtk::Image::builder().icon_name(crate::profiles::DEFAULT_WORKSPACE_ICON).visible(false).build();
    let face = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    face.append(&initials);
    face.append(&compact_icon);
    let compact_number = number_badge("");
    compact_box.append(&with_number(&cues.cornered(&face), &compact_number));
    let compact = gtk::ListBoxRow::builder()
        .child(&compact_box)
        .name(name)
        .focus_on_click(false)
        .accessible_role(gtk::AccessibleRole::Tab)
        .build();
    for row in [&row, &compact] {
        crate::a11y::name_by(
            row,
            &[title.upcast_ref(), cues.tally.upcast_ref(), said.upcast_ref(), detail.upcast_ref()],
        );
    }
    WorkspaceRow {
        name: name.to_string(),
        row,
        detail,
        usage,
        icon,
        cues,
        marked: Cell::new(false),
        menu,
        number,
        fold,
        compact,
        initials,
        compact_icon,
        compact_number,
    }
}

/// The first line of a sidebar row's words: its name, and at the line's
/// end the tally of its panes' states, which leaves the lines under it
/// their whole width.
fn name_line(cues: &marks::RowCues) -> gtk::Box {
    let line = gtk::Box::builder().spacing(6).build();
    // The name as long as it is, shortened first, then what says it has
    // new output, then the tally at the line's end.
    cues.name.set_hexpand(false);
    line.append(&cues.name);
    line.append(&cues.new);
    line.append(&gtk::Box::builder().hexpand(true).build());
    line.append(&cues.tally);
    line
}

fn usage_label() -> gtk::Label {
    gtk::Label::builder().xalign(0.0).visible(false).css_classes(["caption", "dim-label", "numeric"]).build()
}

/// A sidebar row's number, the digit that goes to it, shown while the
/// modifiers that go with the digits are held.
fn number_badge(number: &str) -> gtk::Label {
    gtk::Label::builder()
        .label(number)
        .valign(gtk::Align::Center)
        .visible(false)
        .css_classes(["keycap", "caption", "sidebar-number"])
        .build()
}

/// `face`, the icon or initials of a row in the compact sidebar, with
/// `number` past its bottom corner rather than beside it: the sidebar
/// keeps its width while the numbers show, so holding their modifiers, as
/// a split's keys do, doesn't move the panes.
fn with_number(face: &impl IsA<gtk::Widget>, number: &gtk::Label) -> gtk::Overlay {
    let overlay = gtk::Overlay::builder().child(face).halign(gtk::Align::Center).build();
    number.set_can_target(false);
    overlay.add_overlay(number);
    overlay.connect_get_child_position(|overlay, number| {
        let (_, size) = number.preferred_size();
        let (width, height) = (size.width(), size.height());
        Some(gdk::Rectangle::new(overlay.width() + 1, overlay.height() - height + 4, width, height))
    });
    overlay
}

/// The start of the CSS class a workspace's color gives its icon (see
/// `color_class`).
const COLOR_CLASS: &str = "workspace-color-";

thread_local! {
    /// The CSS for the colors workspaces have been given, and those
    /// colors, as `#rrggbb`.
    static WORKSPACE_COLORS: RefCell<Option<(gtk::CssProvider, std::collections::BTreeSet<String>)>> =
        const { RefCell::new(None) };
}

/// The CSS class that gives a workspace's icon or initials `color`, an
/// accent color's name or `#rrggbb`, as light or dark as it takes to tell
/// them from the sidebar; `None` for none.
fn color_class(color: &str) -> Option<String> {
    let hex = crate::profiles::hex(crate::profiles::color(color)?);
    let class = format!("{COLOR_CLASS}{}", hex.trim_start_matches('#'));
    WORKSPACE_COLORS.with_borrow_mut(|colors| {
        if colors.is_none() {
            let display = gdk::Display::default()?;
            let provider = gtk::CssProvider::new();
            gtk::style_context_add_provider_for_display(&display, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            *colors = Some((provider, Default::default()));
        }
        let (provider, known) = colors.as_mut()?;
        if known.insert(hex) {
            let css: String = known
                .iter()
                .map(|hex| {
                    let class = format!(".{COLOR_CLASS}{}", hex.trim_start_matches('#'));
                    format!(
                        "{class} {{ color: oklab(from {hex} var(--icon-color-oklab)); }}\n\
                         label{class} {{ color: oklab(from {hex} var(--initials-color-oklab)); }}\n"
                    )
                })
                .collect();
            provider.load_from_string(&css);
        }
        Some(())
    })?;
    Some(class)
}

/// Lets row `row`, keyed `key` in the list called `list`, be dragged above
/// or below another row of that list, though not from a button on it, and
/// take another dragged there whose key `takes` lets come. `moved` gets the
/// key dragged, `key`, and whether it goes after it, once the drop is done
/// with the row.
pub(crate) fn reorderable_row(
    row: &gtk::ListBoxRow,
    list: &'static str,
    key: &str,
    takes: impl Fn(&str) -> bool + 'static,
    moved: impl Fn(&str, &str, bool) + 'static,
) {
    let source = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
    let dragged = key.to_string();
    // Where it was picked up, so it moves with the pointer from there.
    let grab = Rc::new(Cell::new((0, 0)));
    let grabbed = grab.clone();
    source.connect_prepare(move |source, x, y| {
        let row = source.widget()?;
        let on_button = std::iter::successors(row.pick(x, y, gtk::PickFlags::DEFAULT), |w| w.parent())
            .take_while(|w| *w != row)
            .any(|w| w.is::<gtk::Button>());
        grabbed.set((x as i32, y as i32));
        (!on_button).then(|| gdk::ContentProvider::for_value(&RowDrag { list, key: dragged.clone() }.to_value()))
    });
    source.connect_drag_begin(move |source, _| {
        if let Some(row) = source.widget() {
            let (x, y) = grab.get();
            row.add_css_class(panes::DRAGGED);
            source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row))), x, y);
        }
    });
    source.connect_drag_end(|source, _, _| {
        if let Some(row) = source.widget() {
            row.remove_css_class(panes::DRAGGED);
        }
    });
    row.add_controller(source);

    let target = gtk::DropTarget::builder().actions(gdk::DragAction::MOVE).preload(true).build();
    target.set_types(&[RowDrag::static_type()]);
    let (here, takes) = (key.to_string(), Rc::new(takes));
    let drop_side = move |target: &gtk::DropTarget, value: Option<&glib::Value>, y: f64| {
        let dragged = value.and_then(|v| v.get::<RowDrag>().ok()).filter(|d| d.list == list)?;
        let row = target.widget()?;
        (dragged.key != here && takes(&dragged.key)).then(|| (dragged.key, y > f64::from(row.height()) / 2.0))
    };
    let side = drop_side.clone();
    target.connect_motion(move |target, _, y| {
        let after = side(target, target.value().as_ref(), y).map(|(_, after)| after);
        if let Some(row) = target.widget() {
            show_row_drop(&row, after);
        }
        if after.is_some() { gdk::DragAction::MOVE } else { gdk::DragAction::empty() }
    });
    target.connect_leave(|target| {
        if let Some(row) = target.widget() {
            show_row_drop(&row, None);
        }
    });
    let (moved, here) = (Rc::new(moved), key.to_string());
    target.connect_drop(move |target, value, _, y| {
        if let Some(row) = target.widget() {
            show_row_drop(&row, None);
        }
        let Some((dragged, after)) = drop_side(target, Some(value), y) else { return false };
        let (moved, here) = (moved.clone(), here.clone());
        glib::idle_add_local_once(move || moved(&dragged, &here, after));
        true
    });
    row.add_controller(target);
}

/// Marks where a workspace or profile dragged over sidebar row `row` would
/// go: above it, below it with `after`, or with `None` nowhere.
pub(crate) fn show_row_drop(row: &gtk::Widget, after: Option<bool>) {
    row.remove_css_class("drop-before");
    row.remove_css_class("drop-after");
    match after {
        Some(false) => row.add_css_class("drop-before"),
        Some(true) => row.add_css_class("drop-after"),
        None => {}
    }
}

const TAB_SIDEBAR_WIDTH: i32 = 200;
const MIN_TAB_SIDEBAR_WIDTH: i32 = 120;
/// How long a pane dragged over a tab in the tab sidebar waits there
/// before that tab shows.
const TAB_HOVER: std::time::Duration = std::time::Duration::from_millis(500);
/// How long the pointer stays at the top edge, or has been gone over it,
/// before the top bars hidden there show, so passing over it doesn't, and
/// how long a hidden sidebar shown by its button stays once the pointer has
/// left it.
const PEEK_DELAY: std::time::Duration = std::time::Duration::from_millis(150);
const PEEK_LINGER: std::time::Duration = std::time::Duration::from_millis(300);
/// How near the window's top edge the pointer shows the top bars hidden
/// there. In fullscreen the screen's edge stops it, while over another
/// window, or a title bar that the compositor draws, it's soon past.
const TOP_EDGE: f64 = 6.0;
const TOP_EDGE_FULLSCREEN: f64 = 2.0;
/// How far below the top bars the pointer can stray while they show, and
/// how long it stays away before they go, as for a pane's hidden header.
const BARS_LEEWAY: f64 = 24.0;
const BARS_LINGER: std::time::Duration = std::time::Duration::from_millis(400);
/// How long they show for a pointer that has gone past them, over the top
/// edge, to come back.
const BARS_REACH: std::time::Duration = std::time::Duration::from_millis(1500);
/// How long after it last moved a pointer that leaves the window is taken
/// to leave by moving on. One at rest leaves as a window opens over it.
const STILL_MOVING: std::time::Duration = std::time::Duration::from_millis(100);

/// Where the pointer moved to in a window, by how much, with some of the
/// moves before it, since a slow one may be a pixel up and then one across,
/// and when.
#[derive(Debug, Clone, Copy)]
struct Moved {
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    at: std::time::Instant,
}

impl Moved {
    fn to(x: f64, y: f64, last: Option<Moved>) -> Moved {
        let at = std::time::Instant::now();
        match last {
            Some(last) if (last.x, last.y) == (x, y) => last,
            Some(last) => Moved { x, y, dx: x - last.x + last.dx / 2.0, dy: y - last.y + last.dy / 2.0, at },
            None => Moved { x, y, dx: 0.0, dy: 0.0, at },
        }
    }

    /// Whether a pointer that left a window `width` wide after this did so
    /// over its top edge: it was near it and going up, and would have come
    /// to it before either side.
    fn leaves_over_top(self, width: f64) -> bool {
        if self.dy >= 0.0 || self.at.elapsed() > STILL_MOVING {
            return false;
        }
        let y = self.y.max(0.0);
        let steps = y / -self.dy;
        (y <= BARS_LEEWAY || steps <= 2.0) && (0.0..=width).contains(&(self.x + self.dx * steps))
    }
}

/// The dialog up over `window`, the main one or a tab's own.
fn dialog_over(window: &gtk::Window) -> Option<adw::Dialog> {
    match window.downcast_ref::<adw::ApplicationWindow>() {
        Some(main) => main.visible_dialog(),
        None => window.downcast_ref::<adw::Window>()?.visible_dialog(),
    }
}

/// Every dialog over `window`, the main one or a tab's own.
fn dialogs_over(window: &gtk::Window) -> Vec<adw::Dialog> {
    let dialogs = match window.downcast_ref::<adw::ApplicationWindow>() {
        Some(main) => Some(main.dialogs()),
        None => window.downcast_ref::<adw::Window>().map(|own| own.dialogs()),
    };
    dialogs.iter().flat_map(|dialogs| dialogs.iter::<adw::Dialog>().flatten()).collect()
}

/// Closes the dialogs up over `window`, which is going, with nobody having
/// answered them.
fn close_dialogs(window: &gtk::Window) {
    let mut shown = dialog_over(window);
    while let Some(dialog) = shown.take() {
        asking::close_unanswered(&dialog);
        shown = dialog_over(window).filter(|next| *next != dialog);
    }
}

/// Whether the pointer is on `window`, or a popover or another window of
/// this app's.
fn pointer_on_a_surface(window: &adw::ApplicationWindow) -> bool {
    let pointer = WidgetExt::display(window).default_seat().and_then(|seat| seat.pointer());
    pointer.is_some_and(|pointer| pointer.surface_at_position().0.is_some())
}

/// Whether a popover in `widget`, such as a menu button's, is open.
fn popover_open(widget: &gtk::Widget) -> bool {
    (widget.is::<gtk::Popover>() && widget.is_visible())
        || std::iter::successors(widget.first_child(), |c| c.next_sibling()).any(|c| popover_open(&c))
}

/// What browser panes run, as a command line, when the profile's
/// preferences pick another browser than the built-in one and it is
/// installed.
fn browser_program(profile: &Profile) -> Option<String> {
    app::browser_for(&profile.settings.borrow())
}

/// Where the shell of the terminal at `leaf` is, built in or in an
/// application pane, the folder of the editor there, or of the file a
/// viewer there shows, or where a connection pane's connections start.
fn directory(leaf: &gtk::Widget) -> Option<String> {
    terminal::directory(leaf)
        .or_else(|| app::directory(leaf))
        .or_else(|| viewer::directory(leaf))
        .or_else(|| connection::directory(leaf))
}

/// On an editor pane: the file it was opened on.
const EDITED: Key<PathBuf> = Key::new("insulr-edited-file");
/// On an editor pane running Neovim: the program, and the socket it
/// listens on (see `editor::server`).
const SERVER: Key<(String, PathBuf)> = Key::new("insulr-editor-server");

/// The file the editor at `leaf` edits: the one it was opened on, else one
/// its title names.
fn edited_file(leaf: &gtk::Widget) -> Option<PathBuf> {
    let opened = EDITED.get(leaf);
    opened.or_else(|| file_in_title(&panes::title(leaf).english, directory(leaf).as_deref()))
}

/// The file an editor's window title names, as `README.md - app - Visual
/// Studio Code`, `README.md (~/src/app) - NVIM` or `● main.rs — app`,
/// relative to the folder in parentheses or to `dir`.
fn file_in_title(title: &str, dir: Option<&str>) -> Option<PathBuf> {
    let home = glib::home_dir();
    let expand = |p: &str| match p.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if p == "~" => home.clone(),
        None => PathBuf::from(p),
    };
    let parts = title.split(" - ").flat_map(|p| p.split(" — ")).flat_map(|p| p.split(" – "));
    parts
        .filter_map(|part| {
            let part = part.trim().trim_start_matches(['●', '*', '+', '•']).trim();
            let (name, folder) = match part.split_once(" (") {
                Some((name, rest)) => (name.trim(), rest.strip_suffix(')').map(expand)),
                None => (part, None),
            };
            let base = folder.or_else(|| dir.map(PathBuf::from));
            let path = if name.starts_with('/') || name.starts_with('~') { expand(name) } else { base?.join(name) };
            path.is_file().then_some(path)
        })
        .next()
}

/// What an editor pane says when no editor it knows is installed.
const NO_EDITOR: Text = gettext_noop(
    "None of the editors Insulr knows is installed: Neovim, Vim, Helix, Emacs, Micro, Nano, VS Code, VSCodium, Zed, or \
     GNOME Text Editor. Type a command to run another.",
);

/// The kind of pane `leaf` is for the shortcuts left to kinds of pane
/// (`panes::Kind::name`): an application pane running a terminal, or an
/// editor running in one, or a connection pane while it's connected, gets
/// those left to terminals, and other editors those left to application
/// panes.
fn shortcut_kind(leaf: &gtk::Widget) -> String {
    let name = leaf.widget_name();
    let editor = name == Kind::Editor.name();
    let in_terminal = editor || name == Kind::Connection.name();
    if app::runs_terminal(leaf) || (in_terminal && panes::find::<vte::Terminal>(leaf).is_some()) {
        Kind::Terminal.name().into()
    } else if editor {
        Kind::App.name().into()
    } else {
        name.into()
    }
}

/// The bounds of the tab under `x`, `y` in the tab bar.
fn tab_bounds_at(bar: &adw::TabBar, x: f64, y: f64) -> Option<gtk::gdk::Rectangle> {
    let tab = std::iter::successors(bar.pick(x, y, gtk::PickFlags::DEFAULT), |w| w.parent())
        .take_while(|w| w != bar.upcast_ref::<gtk::Widget>())
        .find(|w| w.css_name() == "tab")?;
    widget_rect(&tab, bar.upcast_ref())
}

fn selected_tab_bounds(bar: &adw::TabBar) -> Option<gtk::gdk::Rectangle> {
    fn find(w: &gtk::Widget) -> Option<gtk::Widget> {
        if w.css_name() == "tab" && w.state_flags().contains(gtk::StateFlags::SELECTED) && w.is_mapped() {
            return Some(w.clone());
        }
        std::iter::successors(w.first_child(), |c| c.next_sibling()).find_map(|c| find(&c))
    }
    widget_rect(&find(bar.upcast_ref())?, bar.upcast_ref())
}

fn widget_rect(w: &gtk::Widget, relative_to: &gtk::Widget) -> Option<gtk::gdk::Rectangle> {
    let b = w.compute_bounds(relative_to)?;
    Some(gtk::gdk::Rectangle::new(b.x() as i32, b.y() as i32, b.width() as i32, b.height() as i32))
}

/// The app's icon and name for the sidebar header, or just the icon when
/// compact. Without an installed icon, the name stands alone.
fn brand(app: &adw::Application, compact: bool) -> gtk::Widget {
    let icon = gtk::gdk::Display::default().and_then(|display| {
        let theme = gtk::IconTheme::for_display(&display);
        [app.application_id().map(|id| id.to_string()), Some(APP_ICON.to_string())]
            .into_iter()
            .flatten()
            .find(|name| theme.has_icon(name))
    });
    let brand = gtk::Box::builder().spacing(6).halign(gtk::Align::Center).build();
    if let Some(icon) = &icon {
        let icon = gtk::Image::builder().icon_name(icon).pixel_size(24);
        brand.append(&icon.accessible_role(gtk::AccessibleRole::Presentation).build());
    }
    // "heading" rather than "title": header bars pad titles 12px a side.
    // The compact sidebar is too narrow for the name.
    if !compact {
        brand.append(&gtk::Label::builder().label(crate::far::app_name()).css_classes(["heading"]).build());
    }
    brand.upcast()
}

fn compact_sidebar(app: &adw::Application, host_number: &gtk::Label, host_cues: &marks::RowCues) -> Compact {
    let host_face = host_cues.cornered(&gtk::Image::from_icon_name("computer-symbolic"));
    let host_row = gtk::ListBoxRow::builder()
        .child(&with_number(&host_face, host_number))
        .name(HOST)
        // Translators: Host is the name of the entry for this computer, which
        // stays as it is.
        .tooltip_text(gettext("Host: terminals and browsers on this computer"))
        .css_classes(["workspace-row"])
        .focus_on_click(false)
        .accessible_role(gtk::AccessibleRole::Tab)
        .build();
    crate::a11y::name_by(&host_row, &[host_cues.name.upcast_ref(), host_cues.tally.upcast_ref()]);
    let nav = view_list("Host");
    nav.append(&host_row);
    let workspaces = view_list(&gettext("Workspaces"));
    let add = gtk::MenuButton::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(gettext("New pane, tab, window, workspace, or profile"))
        .halign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let lists = gtk::Box::new(gtk::Orientation::Vertical, 0);
    lists.append(&nav);
    lists.append(&gtk::Separator::builder().margin_start(12).margin_end(12).build());
    lists.append(&workspaces);
    let archived = gtk::Button::builder()
        .icon_name(ARCHIVE_ICON)
        .halign(gtk::Align::Center)
        .css_classes(["flat"])
        .action_name("win.archived-workspaces")
        .visible(false)
        .build();
    lists.append(&archived);
    lists.append(&add);

    let host_bars = CompactMeter::new();
    let others = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_top(2).build();
    let meter = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
    meter.append(&gtk::Label::builder().label(crate::far::meter_name()).css_classes(["caption", "dim-label"]).build());
    meter.append(&host_bars.root);
    meter.append(&others);
    let meters = gtk::Button::builder()
        .child(&meter)
        .tooltip_text(gettext("Opens the resource usage and open ports"))
        .css_classes(["flat", "meters-button"])
        .build();

    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(
        &gtk::ScrolledWindow::builder().child(&lists).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build(),
    );
    body.append(&meters);
    let header = adw::HeaderBar::builder()
        .title_widget(&brand(app, true))
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    let view = adw::ToolbarView::builder().width_request(72).css_classes(["sidebar-pane", "compact-sidebar"]).build();
    view.add_top_bar(&header);
    view.set_content(Some(&body));
    Compact { view, header, nav, host_row, workspaces, archived, add, meters, host_bars, others }
}

/// A machine's figures at the bottom of the full sidebar: its name, and a
/// bar each for its CPU, memory and disk with its percentage written in
/// it, and what that is of how much in its tooltip.
struct HostMeter {
    root: gtk::Box,
    note: gtk::Label,
    bars: [UsageBar; 3],
}

impl HostMeter {
    /// A meter headed `name`, with a button that runs `hide` if given.
    fn new(name: &str, hide: Option<Box<dyn Fn()>>) -> HostMeter {
        let heading = gtk::Box::builder().spacing(12).build();
        heading.append(
            &gtk::Label::builder()
                .label(name)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption-heading"])
                .build(),
        );
        // Ellipsized, so what it says never sets the sidebar's minimum width.
        let note = gtk::Label::builder()
            .xalign(1.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["caption", "dim-label"])
            .build();
        heading.append(&note);
        if let Some(hide) = hide {
            let button = gtk::Button::builder()
                .icon_name("window-close-symbolic")
                .tooltip_text(gettext("Hide from the sidebar"))
                .valign(gtk::Align::Center)
                .css_classes(["flat", "circular", "meter-hide"])
                .build();
            // Hidden once the click is over: hiding takes the meter away,
            // and this button with it.
            let hide: Rc<dyn Fn()> = Rc::from(hide);
            let later = move || {
                let hide = hide.clone();
                glib::idle_add_local_once(move || hide());
            };
            // The meters' button around it takes a click on release, before
            // this one would: claimed as it's pressed, it's this one's.
            let press = gtk::GestureClick::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
            press.connect_pressed(|gesture, _, _, _| {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            });
            let (pressed, released) = (button.downgrade(), later.clone());
            press.connect_released(move |_, _, x, y| {
                if pressed.upgrade().is_some_and(|button| button.contains(x, y)) {
                    released();
                }
            });
            button.add_controller(press);
            button.connect_clicked(move |_| later());
            heading.append(&button);
        }
        let bars = [
            // Translators: In a bar 8 characters wide, with a percentage after
            // it: as short as can be.
            pgettext("a bar", "CPU"),
            // Translators: memory, in a bar 8 characters wide, with a
            // percentage after it: as short as can be.
            pgettext("a bar", "MEM"),
            // Translators: In a bar 8 characters wide, with a percentage after
            // it: as short as can be.
            pgettext("a bar", "DISK"),
        ]
        .map(UsageBar::new);
        // On more lines where the figures don't fit on one, as with large
        // text or in a narrow sidebar.
        let row = adw::WrapBox::builder().child_spacing(4).line_spacing(4).build();
        for bar in &bars {
            row.append(&bar.root);
        }
        let root =
            gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).css_classes(["host-meter"]).build();
        root.append(&heading);
        root.append(&row);
        HostMeter { root, note, bars }
    }

    fn show(&self, host: &hosts::Shown) {
        let shares = shares(host);
        for (bar, share) in self.bars.iter().zip(&shares) {
            bar.set(share.as_ref());
        }
        let note = match (&host.usage, &host.problem) {
            (Some(_), _) => String::new(),
            (None, Some(_)) => pgettext("a machine's usage", "not reporting"),
            (None, None) => pgettext("a machine's usage", "waiting"),
        };
        self.note.set_label(&note);
        self.root.set_tooltip_text(host.problem.as_deref().filter(|_| host.usage.is_none()));
    }
}

/// A bar with what it measures and its percentage written across it.
struct UsageBar {
    root: gtk::Overlay,
    bar: gtk::LevelBar,
    label: gtk::Label,
    what: String,
}

impl UsageBar {
    fn new(what: String) -> UsageBar {
        let bar = gtk::LevelBar::builder()
            .min_value(0.0)
            .max_value(1.0)
            .css_classes(["usage-bar"])
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let label = gtk::Label::builder()
            .label(&what)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .width_chars(8)
            .can_target(false)
            .css_classes(["usage-bar-label", "numeric"])
            .build();
        let root = gtk::Overlay::builder().child(&bar).hexpand(true).build();
        root.add_overlay(&label);
        // As wide and as tall as its figure takes.
        root.set_measure_overlay(&label, true);
        UsageBar { root, bar, label, what }
    }

    /// Its share and what that is of how much, or with `None` nothing.
    fn set(&self, share: Option<&(f64, String)>) {
        match share {
            Some((share, said)) => {
                self.bar.set_value(*share);
                self.label.set_label(&format!("{} {}", self.what, i18n::percent(share * 100.0, 0)));
                self.root.set_tooltip_text(Some(said));
            }
            None => {
                self.bar.set_value(0.0);
                self.label.set_label(&self.what);
                self.root.set_tooltip_text(None);
            }
        }
    }
}

/// A machine's CPU, memory and disk in the compact sidebar: three thin bars,
/// too narrow for their figures, which the button's tooltip says.
struct CompactMeter {
    root: gtk::Box,
    bars: [gtk::LevelBar; 3],
}

impl CompactMeter {
    fn new() -> CompactMeter {
        let bar = || {
            gtk::LevelBar::builder()
                .min_value(0.0)
                .max_value(1.0)
                .css_classes(["disk-bar"])
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build()
        };
        let bars = [bar(), bar(), bar()];
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
        for bar in &bars {
            root.append(bar);
        }
        CompactMeter { root, bars }
    }

    fn show(&self, host: &hosts::Shown) {
        for (bar, share) in self.bars.iter().zip(shares(host)) {
            bar.set_value(share.map_or(0.0, |(s, _)| s));
        }
    }
}

/// A machine's CPU, memory and disk, each as a share and as what that is
/// of how much, while it reports.
fn shares(host: &hosts::Shown) -> [Option<(f64, String)>; 3] {
    let Some(u) = host.usage else { return [None, None, None] };
    let gib = |mib: u64| mib as f64 / 1024.0;
    let cpu = if u.cpus == 0 { 0.0 } else { (f64::from(u.cpu_cores) / f64::from(u.cpus)).min(1.0) };
    [
        Some((
            cpu,
            ngettext!(
                "CPU: {busy} of {n} CPU busy",
                "CPU: {busy} of {n} CPUs busy",
                u.cpus as usize,
                busy = i18n::decimal(u.cpu_cores.into(), 1),
            ),
        )),
        Some((
            u.memory_share(),
            gettext!(
                "Memory: {used} of {total} GiB used",
                used = i18n::decimal(gib(u.memory_used_mib), 1),
                total = i18n::decimal(gib(u.memory_total_mib), 1),
            ),
        )),
        Some((
            u.disk_share(),
            gettext!(
                // Translators: "/" is the root directory, whose disk it is.
                "Disk: {used} of {total} GiB of / used",
                used = format!("{:.0}", gib(u.disk_used_mib)),
                total = format!("{:.0}", gib(u.disk_total_mib)),
            ),
        )),
    ]
}

/// What a machine's figures are, in a line, for a tooltip.
fn described(host: &hosts::Shown) -> String {
    match (&host.usage, &host.problem) {
        (Some(u), _) => i18n::labeled(&host.name, &i18n::list(&[u.summary(), u.disk_summary()])),
        (None, Some(problem)) => i18n::labeled(&host.name, problem),
        (None, None) => gettext!("{host}: waiting for it to report", host = host.name),
    }
}

/// "app1" -> "AP", "my-shop" -> "MS".
fn initials(name: &str) -> String {
    let parts: Vec<&str> = name.split([' ', '-', '_']).filter(|p| !p.is_empty()).collect();
    let letters: String = match parts.as_slice() {
        [first, second, ..] => first.chars().take(1).chain(second.chars().take(1)).collect(),
        _ => name.chars().take(2).collect(),
    };
    letters.to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hosts_connections_run_nothing_of_theirs_here() {
        let launch = connection::Launch {
            name: "devbox".into(),
            command: "ssh devbox".into(),
            remote_sh: "ssh devbox sh".into(),
            tunnel: "ssh -D {port} devbox".into(),
            forward: "ssh -L {local}:{remote} devbox".into(),
            waypipe: "--compress lz4".into(),
            sound: true,
            ..Default::default()
        };
        let mut status = Status {
            workspaces: vec![WorkspaceStatus {
                name: "app".into(),
                profile: DEFAULT_PROFILE.into(),
                directory: None,
                environment: Vec::new(),
                connection: Some(launch),
            }],
            ..Default::default()
        };
        commands_from_here(&mut status);
        let launch = status.workspaces[0].connection.as_ref().unwrap();
        assert_eq!((launch.name.as_str(), launch.command.as_str()), ("devbox", "ssh devbox"));
        assert!(launch.remote_sh.is_empty() && launch.tunnel.is_empty() && launch.forward.is_empty());
        assert!(launch.waypipe.is_empty() && !launch.sound);
    }

    #[test]
    fn workspaces_this_insulr_cant_read_are_named_too() {
        let readable = |name: &str| WorkspaceStatus {
            name: name.into(),
            profile: Workspace::parse_key(name).0.into(),
            directory: None,
            environment: Vec::new(),
            connection: None,
        };
        let status = Status {
            workspaces: vec![readable("home/app2"), readable("app1")],
            profiles: Vec::new(),
            unreadable: vec!["work/app2".into(), "app3".into()],
            ..Default::default()
        };
        assert_eq!(
            workspace_named(&status, "app2"),
            Err("app2 is in several profiles; say which: home/app2, work/app2".into())
        );
        assert_eq!(workspace_named(&status, "work/app2").as_deref(), Ok("work/app2"));
        assert_eq!(workspace_named(&status, "app3").as_deref(), Ok("app3"));
        assert_eq!(workspace_named(&status, "app1").as_deref(), Ok("app1"));
        assert_eq!(workspace_named(&status, "app4"), Err("there's no workspace called app4".into()));
        // and they belong to the profile in their keys
        assert_eq!(profile_in(&status, "work/app2").as_deref(), Some("work"));
        assert_eq!(profile_in(&status, "app3").as_deref(), Some(DEFAULT_PROFILE));
        assert_eq!(profile_in(&status, "home/app2").as_deref(), Some("home"));
        assert_eq!(profile_in(&status, "@host:work").as_deref(), Some("work"));
        assert_eq!(profile_in(&status, "app4"), None);
    }

    #[test]
    fn the_banner_says_which_of_insulrd_and_insulr_is_newer() {
        let ours = env!("CARGO_PKG_VERSION");
        let hello = |version: &str, lacking: &[&str]| daemon::Hello {
            version: version.into(),
            lacking: lacking.iter().map(|op| op.to_string()).collect(),
            refused: false,
            panicked: None,
        };
        let devbox = insulr_core::hosts::Host { name: "devbox".into(), destination: "me@devbox".into() };
        assert_eq!(unmatched(&hello("99.0.0", &[]), None, &[], None), None);
        assert_eq!(
            unmatched(&hello("99.0.0", &[]), Some("unknown variant"), &[], None),
            Some((
                format!(
                    "insulrd 99.0.0 is newer than this Insulr, {ours}, so it can't read what insulrd says until \
                     Insulr restarts to match it"
                ),
                false
            ))
        );
        assert_eq!(
            unmatched(&hello("99.0.0", &[]), None, &["work/app2".into(), "app3".into()], None).unwrap().0,
            format!(
                "insulrd 99.0.0 is newer than this Insulr, {ours}, so it can't show workspaces app2 and app3 until \
                 Insulr restarts to match it"
            )
        );
        assert_eq!(
            unmatched(&hello("0.0.1", &["keys"]), None, &[], None),
            Some((
                format!(
                    "insulrd 0.0.1 is older than this Insulr, {ours}, so some of what it asks fails until insulrd \
                     restarts"
                ),
                true
            ))
        );
        assert_eq!(
            unmatched(&hello(ours, &["keys"]), None, &[], None).unwrap().0,
            "insulrd is older than this Insulr, so some of what it asks fails until insulrd restarts"
        );
        // one that knows every request but refused a field or value of one
        // it didn't know, as only an older one does
        assert_eq!(unmatched(&hello("0.0.1", &[]), None, &[], None), None);
        let refused = daemon::Hello { refused: true, ..hello("0.0.1", &[]) };
        assert_eq!(
            unmatched(&refused, None, &[], None),
            Some((
                format!(
                    "insulrd 0.0.1 is older than this Insulr, {ours}, so some of what it asks fails until insulrd \
                     restarts"
                ),
                true
            ))
        );
        assert_eq!(
            unmatched(&hello("0.0.1", &["keys"]), None, &[], Some(&devbox)),
            Some((
                format!(
                    "insulrd 0.0.1 on devbox is older than this Insulr, {ours}, so some of what it asks fails until \
                     it's upgraded: insulr host install me@devbox"
                ),
                false
            ))
        );
        assert!(
            unmatched(&hello("99.0.0", &[]), Some("x"), &[], Some(&devbox))
                .unwrap()
                .0
                .ends_with("until Insulr here is upgraded to match it")
        );
        assert_eq!(
            unmatched(&hello(ours, &[]), Some("unknown variant `x`"), &[], None).unwrap().0,
            format!(
                "insulrd doesn't match this Insulr, {ours}, so it can't read what insulrd says: unknown variant `x`"
            )
        );
    }

    #[test]
    fn files_in_editor_titles() {
        let dir = std::env::temp_dir().join(format!("insulr-title-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("README.md"), "").unwrap();
        std::fs::write(dir.join("src/main.rs"), "").unwrap();
        let d = dir.to_str();
        let found = |title: &str| file_in_title(title, d);
        assert_eq!(found("● README.md - app - Visual Studio Code"), Some(dir.join("README.md")));
        assert_eq!(found(&format!("main.rs ({}) - NVIM", dir.join("src").display())), Some(dir.join("src/main.rs")));
        assert_eq!(found("README.md — app"), Some(dir.join("README.md")));
        assert_eq!(found("app - Zed"), None);
        assert_eq!(file_in_title("README.md", None), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_initials() {
        assert_eq!(initials("app1"), "AP");
        assert_eq!(initials("my-shop-api"), "MS");
        assert_eq!(initials("x"), "X");
        assert_eq!(initials("gui_test"), "GT");
        assert_eq!(initials("My Project"), "MP");
    }

    #[test]
    fn the_default_look_pads_terminals_and_leaves_the_border_to_the_tab() {
        let unrounded = Layout { gaps: 0, ..Layout::default() };
        let in_corners = "\
            window.w .insulr-pane.window-top-left { border-top-left-radius: \
            clamp(0px, calc(var(--window-radius, 0px) - 0px), 32px); }\n\
            window.w .insulr-pane.window-top-right { border-top-right-radius: \
            clamp(0px, calc(var(--window-radius, 0px) - 0px), 32px); }\n\
            window.w .insulr-pane.window-bottom-left { border-bottom-left-radius: \
            clamp(0px, calc(var(--window-radius, 0px) - 0px), 32px); }\n\
            window.w .insulr-pane.window-bottom-right { border-bottom-right-radius: \
            clamp(0px, calc(var(--window-radius, 0px) - 0px), 32px); }\n";
        assert_eq!(
            look_css("w", &unrounded, None),
            format!(
                "window.w .insulr-pane.active {{ border-color: transparent; }}\n\
                 {in_corners}\
                 window.w .insulr-pane vte-terminal, window.w .lent-content vte-terminal {{ padding: 8px; }}\n"
            )
        );
        let plain = Layout { terminal_padding: 0, border_motion: BorderMotion::Jumps, ..unrounded };
        assert_eq!(look_css("w", &plain, None), in_corners);
        // Gaps and rounded corners, to begin with.
        let css = look_css("w", &Layout::default(), None);
        assert!(css.contains(".pane-root { padding: 6px; }") && css.contains("border-radius: 8px"), "{css}");
    }

    #[test]
    fn a_look_gives_gaps_corners_and_unfocused_panes() {
        let layout = Layout {
            gaps: 300,
            corners: 10,
            border: 3,
            border_gradient: "#e66100".into(),
            fade: 20,
            desaturate: 50,
            border_motion: BorderMotion::Fades,
            animation_speed: 200,
            ..Layout::default()
        };
        let css = look_css("w", &layout, None);
        // At most as far as Preferences goes, between the panes and round
        // them, but for a strip's sides, which it keeps itself.
        assert!(css.contains("separator { min-width: 48px; min-height: 48px;"), "{css}");
        assert!(css.contains(".pane-root { padding: 48px; }"), "{css}");
        assert!(css.contains(".pane-root.holds-strip { padding-left: 0; padding-right: 0; }"), "{css}");
        assert!(css.contains("border-radius: 10px") && css.contains("border-width: 3px"), "{css}");
        // In a corner of the window, no less round, and rounder where the
        // window is rounder than the gap leaves room for.
        assert!(
            css.contains(
                ".insulr-pane.window-bottom-left { border-bottom-left-radius: clamp(10px, \
                 calc(var(--window-radius, 0px) - 48px), 32px); }"
            ),
            "{css}"
        );
        assert!(css.contains(".insulr-pane.active { border-color: transparent; }"), "{css}");
        assert!(css.contains("opacity: 0.8; filter: grayscale(0.5)"), "{css}");
        // All but the band of a pane whose agent needs you or failed.
        assert!(
            css.contains(
                "window.w .insulr-pane:not(.active) > overlay > :not(.pane-header), \
                 window.w .insulr-pane:not(.active):not(.agent-band) > .pane-header, \
                 window.w .insulr-pane:not(.active):not(.agent-blocked):not(.agent-error) > .pane-header, "
            ),
            "{css}"
        );
        assert!(
            css.contains(
                "window.w .insulr-pane > overlay > *, window.w .insulr-pane > .pane-header \
                 { transition: opacity 80ms ease-out, filter 80ms ease-out; }"
            ),
            "{css}"
        );
        // A header's flash still fades over a second.
        assert!(
            css.contains(
                ".fresh-output-fading > overlay > .pane-header { transition: background 1s ease-out, opacity 80ms \
                 ease-out, filter 80ms ease-out; }"
            ),
            "{css}"
        );
        assert!(!css.contains("see-through"), "{css}");
        // Round corners would leave notches where panes meet.
        let touching = look_css("w", &Layout { gaps: 0, ..layout.clone() }, None);
        assert!(!touching.contains("border-radius"), "{touching}");
        let dimmed = look_css("w", &Layout { dim: 100, ..layout }, None);
        assert!(
            dimmed.contains("{ opacity: 0.9; }") && dimmed.contains(".pane-dim { transition-duration: 75ms; }"),
            "{dimmed}"
        );
    }

    #[test]
    fn a_spanning_image_draws_the_window_behind_its_parts() {
        let css = look_css("w", &Layout::default(), Some("file:///tmp/a.png"));
        assert!(
            css.contains("window.w.see-through.background { background-image: url(\"file:///tmp/a.png\")"),
            "{css}"
        );
        assert!(css.contains("background-color: transparent"), "{css}");
        assert!(!css.contains("backdrop-filter"), "{css}");
    }

    #[test]
    fn a_pointer_leaves_over_the_top_edge() {
        let leaves = |path: &[(f64, f64)]| {
            let last = path.iter().fold(None, |last, &(x, y)| Some(Moved::to(x, y, last)));
            last.is_some_and(|last| last.leaves_over_top(1000.0))
        };
        assert!(leaves(&[(500.0, 8.0), (500.0, 7.0)]));
        // A slow one, up and then across.
        assert!(leaves(&[(500.0, 2.0), (500.0, 1.0), (501.0, 1.0)]));
        // A fast one, still far from the edge a frame before.
        assert!(leaves(&[(500.0, 300.0), (480.0, 150.0)]));
        assert!(!leaves(&[(500.0, 300.0), (500.0, 290.0)]));
        // On its way down, or across.
        assert!(!leaves(&[(500.0, 2.0), (500.0, 5.0)]));
        assert!(!leaves(&[(490.0, 3.0), (500.0, 3.0)]));
        // Over a side, near the top.
        assert!(!leaves(&[(40.0, 12.0), (10.0, 10.0)]));
        assert!(!leaves(&[(960.0, 12.0), (990.0, 10.0)]));
        // Only just there, or at rest.
        assert!(!leaves(&[(500.0, 1.0)]));
        let rested = Moved { x: 500.0, y: 1.0, dx: 0.0, dy: -1.0, at: std::time::Instant::now() - STILL_MOVING * 2 };
        assert!(!rested.leaves_over_top(1000.0));
    }

    #[test]
    fn panes_and_the_header_bar_have_their_own_opacity() {
        let css = look_css("w", &Layout { opacity: 70, ..Layout::default() }, None);
        assert!(css.contains("tabbar > .box { background-color: color-mix(in srgb, var(--headerbar-bg-color) 100%"));
        assert!(css.contains("paned > separator { background-color: color-mix(in srgb, var(--window-bg-color) 70%"));
        let css = look_css("w", &Layout { chrome_opacity: 60, ..Layout::default() }, None);
        assert!(css.contains("tabbar > .box { background-color: color-mix(in srgb, var(--headerbar-bg-color) 60%"));
        assert!(css.contains(
            ".tab-sidebar:backdrop { background-color: color-mix(in srgb, var(--sidebar-backdrop-color) 60%"
        ));
        assert!(css.contains("paned > separator { background-color: color-mix(in srgb, var(--window-bg-color) 100%"));
    }
}
