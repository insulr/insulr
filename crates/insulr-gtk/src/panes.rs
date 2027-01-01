//! Tilix-style pane tree. Each tab holds a `.pane-root` box whose single
//! child is either a leaf (`.insulr-pane`) or a `gtk::Paned` of subtrees.
//! Where several panes share one place, as tabs within a pane, they're a
//! stack: a holder sits there with the panes in it, one of them in front
//! (see `stack`).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib, graphene};
pub use insulr_core::windows::Shape;
use insulr_core::windows::{Labels, kept_parents, stacked_shape};
use serde::{Deserialize, Serialize};

use crate::data::{Key, keep};
use crate::details;
use crate::i18n::{self, Said, Text, gettext, ngettext, pgettext, pgettext_noop};
use crate::settings::{EvenPanes, Layout, PaneHeaders, Settings, StackTabs, SyncScope};
use crate::strip::{self, Strip};
use crate::typing::{self, Sharing};
use crate::{a11y, room, shortcuts, switcher, tabtree, usage};

mod arrange;
mod fit;
mod spoken;
mod stack;

pub use arrange::{
    Arranged, Kept, MAX_COLUMNS, MAX_MAINS, Plan, Plans, arrange as arrange_tab, arrange_as_laid_out, arrange_in_order,
    arranged, arranged_places, defaults as arrange_defaults, in_own_stack, landing, last_arranged, main_of,
    places as is_arranged, put_back as put_back_as, remember, set_defaults as set_arrange_defaults,
};
pub use spoken::name as name_aloud;
use stack::Among;
pub use stack::TABS_ID;

pub const PANE_CLASS: &str = "insulr-pane";
pub const ROOT_CLASS: &str = "pane-root";
/// A pane that takes Insulr's shortcuts for itself.
/// A widget the pane's next focus goes to, once (see `focus_first`).
const FIRST_FOCUS: Key<glib::WeakRef<gtk::Widget>> = Key::new("insulr-first-focus");
const TAKES_KEYS: &str = "takes-keys";
const TAKES_KEYS_ACTION: Key<gio::SimpleAction> = Key::new("insulr-takes-keys");
/// A pane where Insulr keeps every shortcut, those usually left to its kind
/// of pane too.
const KEEPS_KEYS: &str = "keeps-keys";
const KEEPS_KEYS_ACTION: Key<gio::SimpleAction> = Key::new("insulr-keeps-keys");
/// A pane whose program asks for every key (see `ProgramKeys`), or has
/// them.
const PROGRAM_ASKS: &str = "program-asks-keys";
const PROGRAM_HAS: &str = "program-has-keys";
const ACTIONS: Key<gio::SimpleActionGroup> = Key::new("insulr-pane-actions");
/// On a tab's root while one of its panes is maximized, and on that pane.
pub const MAXIMIZED: &str = "maximized";
/// On a tab's root while its panes are in a window of their own: the box
/// there that holds them, which has the root's class too.
const POPPED_TO: Key<glib::WeakRef<gtk::Widget>> = Key::new("insulr-popped-to");
/// On that box: the tab's root.
const POPPED_FROM: Key<glib::WeakRef<gtk::Widget>> = Key::new("insulr-popped-from");
/// On what holds a pane's content while a preview shows it (see `lend`): the
/// pane.
const LENT_FROM: Key<glib::WeakRef<gtk::Widget>> = Key::new("insulr-lent-from");
/// On a pane while a preview shows it: the window the preview is over.
const PREVIEWED_IN: Key<glib::WeakRef<gtk::Window>> = Key::new("insulr-previewed-in");
/// On a pane: the action groups put on it besides its own, by name, for
/// what holds its content in a preview.
const GROUPS: Key<Vec<(String, gio::ActionGroup)>> = Key::new("insulr-action-groups");
/// On a tab's root: its view, a workspace or a profile's Host view (see
/// `set_view`).
const VIEW: Key<String> = Key::new("insulr-view");
/// On what holds a peek's panes: the view they run in.
const PEEK_VIEW: Key<String> = Key::new("insulr-peek-view");
/// What a script inside the pane's connection reported last, and when.
const REPORTED: Key<(insulr_core::report::Reading, std::time::Instant)> = Key::new("insulr-reported");
/// How long a report counts for, a few of the script's two seconds.
const REPORT_LASTS: std::time::Duration = std::time::Duration::from_secs(7);
/// A pane that showed something while out of sight, and is highlighted
/// for a moment when next shown.
const UNSEEN: &str = "unseen-output";
/// When it did, in seconds since 1970.
const UNSEEN_SINCE: Key<u64> = Key::new("insulr-unseen-since");
const FRESH: &str = "fresh-output";
const FADING: &str = "fresh-output-fading";
/// A header, a tab or a sidebar's row being dragged, which is the drag's
/// image too.
pub(crate) const DRAGGED: &str = "dragged";
/// When a pane last went out of sight, and what it showed then.
const HIDDEN_AT: Key<std::time::Instant> = Key::new("insulr-hidden-at");
const LAST_IMAGE: Key<gdk::Paintable> = Key::new("insulr-last-image");
/// A tab whose terminals share what's typed in them (on its root), and a
/// terminal left out of that.
const SYNC: &str = "sync-input";
const UNSYNCED: &str = "sync-excluded";
/// The pane a keyboard move picked up.
const MOVING: &str = "moving";
/// A pane's number for programs in it (see `id`).
const ID: Key<u64> = Key::new("insulr-pane-id");
/// On a pane: what it asks of the window that owns it.
const HOST: Key<Host> = Key::new("insulr-pane-host");
/// On a pane: the kind it's for, when that isn't its widget's (see
/// `set_kind`).
const KIND: Key<Kind> = Key::new("insulr-kind");
/// The name a pane was given, the title it has of its own, and what `${…}`
/// in its name stands for.
const NAME: Key<String> = Key::new("insulr-pane-name");
const OWN_TITLE: Key<Said> = Key::new("insulr-own-title");
const VARIABLES: Key<Variables> = Key::new("insulr-title-variables");
/// On a pane: what it's called, its name or its own title (see `title`).
const TITLE: Key<Said> = Key::new("insulr-pane-title");
/// On a terminal pane: what tells its header what runs in it (see
/// `set_running`).
const RUNNING: Key<Runs> = Key::new("insulr-running");
/// The box in a pane's header for what its agent said (see
/// `window::marks::show_in_pane`).
const MESSAGE: &str = "pane-message";
/// What holds the buttons of a pane's header that show only at times, the
/// ones a kind of pane adds among them, and on a pane, what shows or hides
/// them as it should now.
const CONTROLS: &str = "pane-controls";
const ADDED_CONTROLS: &str = "pane-added-controls";
const SHOW_CONTROLS: Key<Rc<dyn Fn()>> = Key::new("insulr-show-controls");
/// On a terminal pane that takes no input.
pub const READ_ONLY: &str = "read-only";
/// On a pane: the color it was given, and before the color's name, its
/// class. On a tab's root, the class before its color's name.
const COLOR: Key<String> = Key::new("insulr-pane-color");
const PANE_COLOR: &str = "pane-color-";
pub const TAB_COLOR: &str = "tab-color-";
/// On a pane: what its program last reported of its progress, and the bar
/// that shows it.
const PROGRESS: Key<Progress> = Key::new("insulr-progress");
const PROGRESS_BAR: Key<glib::WeakRef<gtk::ProgressBar>> = Key::new("insulr-progress-bar");
/// On a divider: the share it's still to be given once it has its size
/// (see `share_soon`).
const SHARE: Key<(f64, u64)> = Key::new("insulr-share");
/// On a divider made from a shape: how many pixels along the paned it was
/// in was, until this one has a size of its own.
const BEFORE: Key<i32> = Key::new("insulr-extent-before");
/// On a pane: the sections its kind adds to the top of its header's menu,
/// and what fills them as it opens.
const SECTIONS: Key<Vec<gio::Menu>> = Key::new("insulr-menu-sections");
/// On a pane: the sections its kind adds to the top of its menu's Move.
const MOVES: Key<Vec<gio::Menu>> = Key::new("insulr-move-sections");
const MENU_OPENING: Key<Vec<Rc<dyn Fn()>>> = Key::new("insulr-menu-opening");
/// On a pane: whether its header's menu offers a local terminal (see
/// `offer_local`).
const OFFERS_LOCAL: Key<bool> = Key::new("insulr-offers-local");
/// On a pane: the id of the terminal that opened it (see `set_opener`).
const OPENER: Key<String> = Key::new("insulr-pane-opener");
/// On a pane whose terminal insulrd doesn't keep: what the panes it opens
/// say opened them (see `opener_id`).
const OPENER_ID: Key<String> = Key::new("insulr-pane-opener-id");
/// On a pane something opened: the person has typed or clicked in it since
/// (see `used`).
const USED: Key<bool> = Key::new("insulr-pane-used");
/// On a pane: when the person last typed or clicked in it (see `used_at`).
const USED_AT: Key<i64> = Key::new("insulr-pane-used-at");
/// On a pane: the labels it was given (see `labels`).
const LABELS: Key<Labels> = Key::new("insulr-pane-labels");
/// On a pane made from a pane type: the type's name.
const PANE_TYPE: Key<String> = Key::new("insulr-pane-type");
/// On a terminal pane shown by another terminal: the command it runs in
/// place of a shell.
const COMMAND: Key<Vec<String>> = Key::new("insulr-layout-command");
/// On a terminal pane running a command: the directory it started in.
const STARTED_IN: Key<PathBuf> = Key::new("insulr-started-in");
/// On a pane: whether its header's menu offers to close the panes it
/// opened (see `offer_close_opened`).
const OFFERS_CLOSE_OPENED: Key<bool> = Key::new("insulr-offers-close-opened");
/// On a pane: its header, and the overlay holding what it shows, which
/// the header goes over while it shows over the pane.
const HEADER: Key<glib::WeakRef<gtk::Box>> = Key::new("insulr-pane-header");
const CONTENT: Key<glib::WeakRef<gtk::Overlay>> = Key::new("insulr-pane-content");
/// On a pane whose header was hidden from its menu, leaving it to show at
/// the pane's top edge.
const HEADER_HIDDEN: &str = "header-hidden";
/// On a pane whose hidden header shows over it for now.
const HEADER_PEEK: &str = "header-peek";
/// On a header while it shows over its pane.
const HEADER_OVER: &str = "over";
/// On a header keeping its room above its pane with nothing in it.
const HEADER_BLANK: &str = "blank";
/// On a pane: where the pointer is in it (see `Peek`).
const PEEK: Key<Rc<Peek>> = Key::new("insulr-pane-peek");
/// On a window: when its panes' headers show, and whether the pointer
/// moving into a pane gives it the focus.
const HEADERS: Key<Headers> = Key::new("insulr-pane-headers");
const FOLLOWS_MOUSE: Key<bool> = Key::new("insulr-focus-follows-mouse");
const EVEN_PANES: Key<EvenPanes> = Key::new("insulr-even-panes");
/// On a divider dragged, or moved from the keyboard: evening out its tab's
/// panes with `EvenPanes::KeepDragged` leaves it where it is.
const PLACED: Key<bool> = Key::new("insulr-divider-placed");
/// The shortest a pane is made by evening out around dividers placed by
/// hand: shorter, they're evened out too.
const SHORTEST_EVEN: i32 = 48;

pub use insulr_core::asked::Direction;

fn icon(dir: Direction) -> &'static str {
    match dir {
        Direction::Left => "go-previous-symbolic",
        Direction::Right => "go-next-symbolic",
        Direction::Up => "go-up-symbolic",
        Direction::Down => "go-down-symbolic",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Terminal,
    Browser,
    /// Any program, shown by a Wayland compositor widget (see `app`).
    App,
    /// A Markdown file as GitHub renders it, or an image, video, audio
    /// file or PDF as a browser shows it (see `viewer`).
    Viewer,
    /// A text editor, in a terminal or an application pane (see `editor`).
    Editor,
    /// A terminal on another machine or in a container, picked from a list
    /// (see `connection`).
    Connection,
}

/// How a sentence names a pane of a kind (see `Kind::called`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Called {
    /// `terminal`
    Bare,
    /// `a terminal`
    A,
    /// `another terminal`
    Another,
    /// `the terminal`
    The,
    /// `this terminal`
    This,
}

impl Kind {
    pub const ALL: [Kind; 6] = [Kind::Terminal, Kind::Browser, Kind::App, Kind::Viewer, Kind::Editor, Kind::Connection];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Terminal => "terminal",
            Kind::Browser => "browser",
            Kind::App => "app",
            Kind::Viewer => "viewer",
            Kind::Editor => "editor",
            Kind::Connection => "connection",
        }
    }

    /// What it's called.
    pub fn text(self) -> Text {
        match self {
            Kind::Terminal => pgettext_noop("a kind of pane", "Terminal"),
            Kind::Browser => pgettext_noop("a kind of pane", "Browser"),
            Kind::App => pgettext_noop("a kind of pane", "Application"),
            Kind::Viewer => pgettext_noop("a kind of pane", "Viewer"),
            Kind::Editor => pgettext_noop("a kind of pane", "Editor"),
            Kind::Connection => pgettext_noop("a kind of pane", "Connection"),
        }
    }

    /// `text`, in the user's language.
    pub fn label(self) -> String {
        self.text().get()
    }

    /// What a pane of it is called that has no title of its own yet.
    pub fn title(self) -> Said {
        self.text().said()
    }

    /// What a sentence that names a pane of it calls that, such as `a
    /// terminal`. The words around it differ by language, and so does each
    /// of these.
    pub fn called(self, how: Called) -> String {
        match how {
            Called::Bare => match self {
                Kind::Terminal => pgettext("New {kind} tab", "terminal"),
                Kind::Browser => pgettext("New {kind} tab", "browser"),
                Kind::App => pgettext("New {kind} tab", "application"),
                Kind::Viewer => pgettext("New {kind} tab", "viewer"),
                Kind::Editor => pgettext("New {kind} tab", "editor"),
                Kind::Connection => pgettext("New {kind} tab", "connection"),
            },
            Called::A => match self {
                Kind::Terminal => pgettext("Split left with {pane}", "a terminal"),
                Kind::Browser => pgettext("Split left with {pane}", "a browser"),
                Kind::App => pgettext("Split left with {pane}", "an application"),
                Kind::Viewer => pgettext("Split left with {pane}", "a viewer"),
                Kind::Editor => pgettext("Split left with {pane}", "an editor"),
                Kind::Connection => pgettext("Split left with {pane}", "a connection"),
            },
            Called::Another => match self {
                Kind::Terminal => pgettext("Let go for {pane}", "another terminal"),
                Kind::Browser => pgettext("Let go for {pane}", "another browser"),
                Kind::App => pgettext("Let go for {pane}", "another application"),
                Kind::Viewer => pgettext("Let go for {pane}", "another viewer"),
                Kind::Editor => pgettext("Let go for {pane}", "another editor"),
                Kind::Connection => pgettext("Let go for {pane}", "another connection"),
            },
            Called::The => match self {
                Kind::Terminal => pgettext("Let go to go back to {pane}", "the terminal"),
                Kind::Browser => pgettext("Let go to go back to {pane}", "the browser"),
                Kind::App => pgettext("Let go to go back to {pane}", "the application"),
                Kind::Viewer => pgettext("Let go to go back to {pane}", "the viewer"),
                Kind::Editor => pgettext("Let go to go back to {pane}", "the editor"),
                Kind::Connection => pgettext("Let go to go back to {pane}", "the connection"),
            },
            Called::This => match self {
                Kind::Terminal => pgettext("Change {pane} to", "this terminal"),
                Kind::Browser => pgettext("Change {pane} to", "this browser"),
                Kind::App => pgettext("Change {pane} to", "this application"),
                Kind::Viewer => pgettext("Change {pane} to", "this viewer"),
                Kind::Editor => pgettext("Change {pane} to", "this editor"),
                Kind::Connection => pgettext("Change {pane} to", "this connection"),
            },
        }
    }

    /// The key that picks it while splitting from the keyboard.
    pub fn key(self) -> char {
        match self {
            Kind::Terminal => 't',
            Kind::Browser => 'b',
            Kind::App => 'a',
            Kind::Viewer => 'v',
            Kind::Editor => 'e',
            Kind::Connection => 'c',
        }
    }

    pub fn from_name(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// What a pane asks of the window that owns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Split(Kind, Direction),
    Maximize,
    /// Maximize it across its row, hiding only the panes beside it.
    MaximizeRow,
    /// Maximize it down its column, hiding only the panes above and below.
    MaximizeColumn,
    /// Give the panes of its tab equal shares.
    Equalize,
    /// Turn the panes of its tab a quarter turn, clockwise or not.
    Rotate(bool),
    /// Switch a viewer to an editor on the file it shows, or an editor to
    /// a viewer, and back.
    EditOrView,
    /// Stack a new pane of this kind on it, in front of it.
    Stack(Kind),
    /// Change the pane to one of another kind, keeping it behind the new
    /// one to change back to.
    SwitchKind(Kind),
    /// Change the pane to a terminal on this computer, in a workspace
    /// whose terminals connect somewhere, as `SwitchKind` changes it.
    SwitchToLocal,
    /// Its header's menu is opening: the window says whether it offers a
    /// local terminal (see `offer_local`), and to close the panes it
    /// opened (see `offer_close_opened`).
    MenuOpening,
    /// Close the panes its terminal opened, wherever they are.
    CloseOpened,
    /// Close the pane; given a tab's root instead, close that tab, which
    /// has no panes left.
    Close,
    /// Close the pane, as what it ran ended by itself, such as a shell
    /// that exited: nobody asked to close it.
    Ended,
    /// Close the pane with the others of its stack (see `closed_with`).
    CloseStack,
    /// Move the pane to a new tab of its own.
    ToNewTab,
    /// Move the pane to a new window, in a tab of its own there.
    ToNewWindow,
    /// Move the pane to a new window with the others of its stack, in a tab
    /// of their own there.
    StackToNewWindow,
    /// Move the pane to a window of its own, with its tab when it's the
    /// tab's only pane.
    PopOut,
    /// Give the pane Insulr's shortcuts, or take them back.
    TakeKeys,
    /// Keep every Insulr shortcut in the pane, those left to its kind too,
    /// or stop.
    KeepKeys,
    /// Open Resource Usage at the pane.
    ShowUsage,
    /// Open `localhost` on this port, which one of its processes listens
    /// on, in a browser pane.
    OpenPort(u16),
    /// Ask for a name for the pane.
    Rename,
    /// Copy what commands name the pane by.
    CopyReference,
    /// Copy what the last command at the prompt of the terminal it shows
    /// printed, after its command line when true.
    CopyLastOutput(bool),
    /// Send what's selected in it to a terminal, quoted with where it's
    /// from.
    SendSelection,
    /// The pane got keyboard focus.
    Focused,
    /// The pane's title changed.
    Retitled,
    /// The tabs down the side of its stack were dragged this wide.
    TabsWidth(i32),
    /// Its stack's tabs were put here, where new stacks start with theirs.
    TabsAt(StackTabs),
}

pub type Host = Rc<dyn Fn(&gtk::Widget, Command)>;

pub fn new_root(child: &impl IsA<gtk::Widget>) -> gtk::Box {
    let root = new_root_box();
    root.append(child);
    renumber_soon(root.upcast_ref());
    root
}

/// What holds a tab's panes (see `glide`).
fn new_root_box() -> gtk::Box {
    let root = crate::glide::Root::default();
    root.add_css_class(ROOT_CLASS);
    root.upcast()
}

/// In the target of a split, in place of a side: stacked on the pane.
pub const STACKED: &str = "stacked";
/// The target of a local terminal in the menus that make panes and change
/// them.
pub const LOCAL: &str = "local";
/// The shortcut that stacks a new pane on the active one, and the one
/// that puts its tab under the active one's.
pub const STACK_ID: &str = "stack-pane";
pub const STACK_UNDER_ID: &str = "stack-pane-under";

/// What a menu calls a new pane, `pane`, on side `dir` of the one it's
/// for, such as `Terminal to the right`.
pub fn on_side(pane: &str, dir: Direction) -> String {
    match dir {
        // Translators: Where a new pane goes. {pane} is such as "Terminal", or
        // a pane type's name.
        Direction::Left => gettext!("{pane} to the left", pane),
        // Translators: Where a new pane goes. {pane} is such as "Terminal", or
        // a pane type's name.
        Direction::Right => gettext!("{pane} to the right", pane),
        // Translators: Where a new pane goes. {pane} is such as "Terminal", or
        // a pane type's name.
        Direction::Up => gettext!("{pane} above", pane),
        // Translators: Where a new pane goes. {pane} is such as "Terminal", or
        // a pane type's name.
        Direction::Down => gettext!("{pane} below", pane),
    }
}

/// `keys` and a letter pressed while they're held, such as "Ctrl+Shift+E,
/// B".
pub fn with_letter(keys: &str, letter: char) -> String {
    i18n::list(&[keys, &letter.to_ascii_uppercase().to_string()])
}

/// The split menu shared by the pane header and the terminal context menu:
/// a row for each kind of pane, with a button for each side and one that
/// stacks it on the pane.
pub fn split_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    for kind in Kind::ALL {
        // A split's keys make a terminal, or with a kind's letter
        // meanwhile, that kind.
        let tip = |label: &str, id: &str| match (shortcuts::label(id), kind) {
            (Some(keys), Kind::Terminal) => i18n::with_keys(label, &keys),
            (Some(keys), _) => i18n::with_keys(label, &with_letter(&keys, kind.key())),
            (None, _) => label.to_string(),
        };
        let row = gio::Menu::new();
        for dir in Direction::ALL {
            let label = on_side(&kind.label(), dir);
            let item = gio::MenuItem::new(Some(&label), None);
            item.set_action_and_target_value(
                Some("pane.split"),
                Some(&format!("{}:{}", kind.name(), dir.name()).to_variant()),
            );
            item.set_attribute_value("verb-icon", Some(&icon(dir).to_variant()));
            item.set_attribute_value("tooltip", Some(&tip(&label, &format!("split-{}", dir.name())).to_variant()));
            row.append_item(&item);
        }
        // On the pane, in its place, with a tab for each.
        // Translators: Where a new pane goes. {pane} is such as "Terminal", or
        // a pane type's name.
        let label = gettext!("{pane} stacked on this pane", pane = kind.label());
        let item = gio::MenuItem::new(Some(&label), None);
        item.set_action_and_target_value(Some("pane.split"), Some(&format!("{}:{STACKED}", kind.name()).to_variant()));
        item.set_attribute_value("verb-icon", Some(&crate::window::NEW_TAB_ICON.to_variant()));
        item.set_attribute_value("tooltip", Some(&tip(&label, STACK_ID).to_variant()));
        row.append_item(&item);
        let section = gio::MenuItem::new_section(Some(&kind.label()), &row);
        section.set_attribute_value("display-hint", Some(&"inline-buttons".to_variant()));
        menu.append_item(&section);
    }
    menu
}

/// The choice of a color: none or an accent color, for `action`, which
/// takes its name, and any other, for `other`, which asks for it.
pub fn color_menu(action: &str, other: &str) -> gio::Menu {
    let named = gio::Menu::new();
    let none = ("", pgettext_noop("a color", "None"));
    let choices = std::iter::once(none).chain(crate::profiles::COLORS.iter().map(|(name, label, _)| (*name, *label)));
    for (name, label) in choices {
        let item = gio::MenuItem::new(Some(&label.get()), None);
        item.set_action_and_target_value(Some(action), Some(&name.to_variant()));
        named.append_item(&item);
    }
    let others = gio::Menu::new();
    others.append(Some(&gettext("Other…")), Some(other));
    let menu = gio::Menu::new();
    menu.append_section(None, &named);
    menu.append_section(None, &others);
    menu
}

/// The pane header's menu of what else can be done with the pane, under
/// the `sections` its kind adds, and with the `moves` it adds at the top
/// of Move. With `local`, it can change to a terminal on this computer as
/// well as to each kind, and with `opened`, close the panes it opened.
fn pane_menu(sections: &[gio::Menu], moves: &[gio::Menu], local: bool, opened: bool) -> gio::Menu {
    let change = gio::Menu::new();
    for kind in Kind::ALL {
        let item = gio::MenuItem::new(Some(&kind.label()), None);
        item.set_action_and_target_value(Some("pane.switch-kind"), Some(&kind.name().to_variant()));
        change.append_item(&item);
    }
    if local {
        let item = gio::MenuItem::new(Some(&gettext("Local Terminal")), None);
        item.set_action_and_target_value(Some("pane.switch-kind"), Some(&LOCAL.to_variant()));
        change.append_item(&item);
    }
    let colors = gio::Menu::new();
    colors.append_section(None, &color_menu("pane.color", "pane.choose-color"));
    let moving = gio::Menu::new();
    let moves: Vec<&gio::Menu> = moves.iter().filter(|m| m.n_items() > 0).collect();
    for section in &moves {
        moving.append_section(None, *section);
    }
    let own = gio::Menu::new();
    own.append(Some(&gettext("To a New Tab")), Some("pane.to-new-tab"));
    own.append(Some(&gettext("To a New Window")), Some("pane.to-new-window"));
    own.append(Some(&gettext("Pop Out to a Window")), Some("pane.pop-out"));
    // Named apart from what the others move.
    // Translators: Over what moves the pane.
    moving.append_section((!moves.is_empty()).then_some(&gettext("This Pane")), &own);
    let keys = gio::Menu::new();
    keys.append(Some(&gettext("Send Shortcuts to This Pane")), Some("pane.take-keys"));
    keys.append(Some(&gettext("Keep Insulr's Shortcuts in This Pane")), Some("pane.keep-keys"));
    let layout = gio::Menu::new();
    layout.append(Some(&gettext("Maximize Across Its Row")), Some("pane.maximize-row"));
    layout.append(Some(&gettext("Maximize Down Its Column")), Some("pane.maximize-column"));
    layout.append(Some(&gettext("Equal Sizes in This Tab")), Some("pane.equalize"));
    layout.append(Some(&gettext("Rotate This Tab Clockwise")), Some("pane.rotate-tab"));
    layout.append(Some(&gettext("Rotate This Tab Anticlockwise")), Some("pane.rotate-tab-back"));
    let pane = gio::Menu::new();
    pane.append(Some(&gettext("Rename…")), Some("pane.rename"));
    pane.append_submenu(Some(&gettext("Color")), &colors);
    // Translators: Over the kinds of pane it can become.
    pane.append_submenu(Some(&gettext("Change To")), &change);
    pane.append_submenu(Some(&pgettext("an action", "Move")), &moving);
    pane.append_submenu(Some(&pgettext("a pane's menu", "Layout")), &layout);
    pane.append_submenu(Some(&gettext("Shortcuts")), &keys);
    let view = gio::Menu::new();
    view.append(Some(&gettext("Hide Header")), Some("pane.hide-header"));
    // Only panes whose pages or programs go fullscreen have the action.
    let fullscreen = gio::MenuItem::new(Some(&gettext("Fullscreen Within the Pane")), Some("pane.fullscreen-in-pane"));
    fullscreen.set_attribute_value("hidden-when", Some(&"action-missing".to_variant()));
    view.append_item(&fullscreen);
    view.append(Some(&gettext("Copy Pane ID")), Some("pane.copy-reference"));
    let menu = gio::Menu::new();
    for section in sections.iter().rev() {
        menu.append_section(None, section);
    }
    menu.append_section(None, &pane);
    menu.append_section(None, &view);
    if opened {
        let closing = gio::Menu::new();
        closing.append(Some(&gettext("Close Panes It Opened")), Some("pane.close-opened"));
        menu.append_section(None, &closing);
    }
    menu
}

thread_local! {
    /// The number the next pane made has (see `id`).
    static NEXT_ID: Cell<u64> = const { Cell::new(1) };
    /// How the panes put in place now open (see `opening_as`).
    static OPENING: RefCell<Opening> = RefCell::default();
}

/// How a pane put in place now opens, as `insulr open` asked for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Opening {
    /// The terminal it was asked from, which opened it.
    pub by: Option<String>,
    /// It leaves the focus where it is: a split doesn't take it, a pane
    /// stacked goes behind the one in front, and a new tab isn't shown.
    pub keeps_focus: bool,
    /// It was asked to take the focus, which what leaves it by default,
    /// such as a page opened beside the pane it was asked from, then does.
    pub takes_focus: bool,
    /// The labels it's given.
    pub labels: Labels,
}

/// Runs `f`, the panes it puts in place opening as `opening` says.
pub fn opening_as<T>(opening: Opening, f: impl FnOnce() -> T) -> T {
    let was = OPENING.replace(opening);
    let done = f();
    OPENING.set(was);
    done
}

/// How the panes put in place now open, for what puts them in place
/// later to open them so too.
pub fn opening() -> Opening {
    OPENING.with_borrow(Clone::clone)
}

/// Whether a pane put in place now leaves the focus where it is.
pub fn keeps_focus() -> bool {
    OPENING.with_borrow(|opening| opening.keeps_focus)
}

/// Whether a pane put in place now was asked to take the focus.
pub fn takes_focus() -> bool {
    OPENING.with_borrow(|opening| opening.takes_focus)
}

/// What has the focus in `leaf`'s window as a pane is put in place beside
/// it, when that leaves the focus where it is, for `focus_new` to give it
/// back to: moving `leaf` can take it away.
fn focus_kept(leaf: &gtk::Widget) -> Option<gtk::Widget> {
    keeps_focus().then(|| leaf.root()?.focus()).flatten()
}

/// Focuses `new`, a pane just put in place, unless it leaves the focus
/// where it is: then `kept` has it, as before.
fn focus_new(new: &gtk::Widget, kept: Option<gtk::Widget>) {
    if !keeps_focus() {
        number_now(new);
        return focus(new);
    }
    if let Some(kept) = kept.filter(|kept| kept.root().is_some() && !kept.has_focus()) {
        kept.grab_focus();
    }
}

/// `focus_new`, once what puts `new` in place has done.
pub fn focus_new_soon(new: &gtk::Widget) {
    if keeps_focus() {
        return;
    }
    let new = new.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(new) = new.upgrade() {
            focus(&new);
        }
    });
}

/// Has `leaf`, a pane put in place now, say which terminal opened it, when
/// one asked for it, and gives it the labels asked for.
pub fn mark_opened(leaf: &gtk::Widget) {
    let Opening { by, labels: asked, .. } = opening();
    if let Some(by) = by
        && opener(leaf).is_none()
    {
        set_opener(leaf, Some(&by));
    }
    if !asked.is_empty() {
        let mut given = labels(leaf);
        given.extend(asked);
        set_labels(leaf, given);
    }
}

/// The number the next pane made has: every pane made from now on has
/// this or a greater one.
pub fn next_id() -> u64 {
    NEXT_ID.with(Cell::get)
}

/// Where the pointer is on a pane's header, for whether that shows the
/// buttons at its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Pointing {
    #[default]
    Away,
    /// On the usage figures, or after them, since it came while the buttons
    /// were away. They stay away, since they would push the figures out
    /// from under it.
    Figures,
    /// On another part, or it has been since it came.
    Header,
}

impl Pointing {
    /// Where it is once it has moved on the header: with `figures`, onto
    /// the figures or after them, while the buttons are `shown` or away.
    fn moved(self, figures: bool, shown: bool) -> Pointing {
        match self {
            Pointing::Away | Pointing::Figures if figures && !shown => Pointing::Figures,
            _ => Pointing::Header,
        }
    }

    /// Whether the buttons show, on a pane that's `active` or not.
    fn shows(self, active: bool) -> bool {
        match self {
            Pointing::Away => active,
            Pointing::Figures => false,
            Pointing::Header => true,
        }
    }
}

/// Whether `x` along `header` is on `figures`, its usage figures, or after
/// them, where only the buttons go.
fn from_figures_on(header: &gtk::Box, figures: &gtk::Box, x: f64) -> bool {
    let Some(bounds) = figures.compute_bounds(header).filter(|_| figures.is_visible()) else { return false };
    match header.direction() {
        gtk::TextDirection::Rtl => x <= f64::from(bounds.x() + bounds.width()),
        _ => x >= f64::from(bounds.x()),
    }
}

/// Keeps where the pointer is on `header` in `pointing`, and calls `show`
/// as that changes. `usage` is the usage figures there, and `controls`
/// shows the buttons after them.
fn follow_on_header(
    header: &gtk::Box,
    usage: &gtk::Box,
    controls: &gtk::Revealer,
    pointing: Rc<Cell<Pointing>>,
    show: Rc<dyn Fn()>,
) {
    let (at, changed) = (pointing.clone(), show.clone());
    let moved = Rc::new(glib::clone!(
        #[weak]
        header,
        #[weak]
        usage,
        #[weak]
        controls,
        move |x: f64| {
            let now = at.get().moved(from_figures_on(&header, &usage, x), controls.reveals_child());
            if at.replace(now) != now {
                changed();
            }
        }
    ));
    let gone = Rc::new(move || {
        pointing.set(Pointing::Away);
        show();
    });
    // While the figures' popover is open the buttons stay as they are, and
    // it stays in place under the figures, wherever the pointer goes.
    // Coming onto it is coming onto the header, to GTK.
    let weak = usage.downgrade();
    let held = move || weak.upgrade().is_some_and(|usage| details::is_open(usage.upcast_ref()));
    let pointer = gtk::EventControllerMotion::new();
    let (entered, holds) = (moved.clone(), held.clone());
    pointer.connect_enter(move |_, x, _| {
        if !holds() {
            entered(x);
        }
    });
    let (on, holds) = (moved.clone(), held.clone());
    pointer.connect_motion(move |pointer, x, _| {
        let surface = pointer.current_event().and_then(|event| event.surface());
        let header = pointer.widget().and_then(|header| header.native()).and_then(|native| native.surface());
        if surface == header && !holds() {
            on(x);
        }
    });
    let left = gone.clone();
    pointer.connect_leave(move |_| {
        if !held() {
            left();
        }
    });
    header.add_controller(pointer);
    // Then they're as the pointer is, which may rest where it went.
    let weak = header.downgrade();
    details::connect_closed(usage.upcast_ref(), move || {
        match weak.upgrade().and_then(|header| details::pointer_at(header.upcast_ref())) {
            Some((x, _)) => moved(x),
            None => gone(),
        }
    });
}

/// Wraps a terminal or browser widget as a leaf with a slim header: pane
/// number, title, pane-specific tools, split and pane menus, maximize and
/// close. The header is also the handle for dragging the pane elsewhere.
pub fn new_leaf(kind: Kind, child: &impl IsA<gtk::Widget>, host: &Host) -> gtk::Box {
    let leaf = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .name(kind.name())
        .css_classes([PANE_CLASS])
        .overflow(gtk::Overflow::Hidden)
        .accessible_role(gtk::AccessibleRole::Group)
        .build();
    ID.set(&leaf, NEXT_ID.with(|n| n.replace(n.get() + 1)));
    HOST.set(&leaf, host.clone());
    spoken::follow(&leaf);
    // When the person last used the pane, and whether they have used one
    // something opened, which closing what that opened leaves open. Seen on the way in, so nothing in the
    // pane can keep it from being seen, and it takes nothing from them.
    let input = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    let weak = leaf.downgrade();
    input.connect_event(move |_, event| {
        let by_hand = matches!(
            event.event_type(),
            gdk::EventType::KeyPress | gdk::EventType::ButtonPress | gdk::EventType::TouchBegin
        );
        if let Some(leaf) = weak.upgrade().filter(|_| by_hand) {
            // A modifier alone may be the start of one of Insulr's shortcuts.
            if event.downcast_ref::<gdk::KeyEvent>().is_none_or(|key| !key.is_modifier()) {
                USED_AT.set(&leaf, glib::monotonic_time());
            }
            if opener(leaf.upcast_ref()).is_some() {
                USED.set(&leaf, true);
            }
        }
        glib::Propagation::Proceed
    });
    leaf.add_controller(input);

    // The number, the title and the subtitle share a baseline, as their
    // sizes differ.
    let number = gtk::Label::builder().css_classes(["pane-number"]).valign(gtk::Align::BaselineFill).build();
    let title = gtk::Label::builder()
        .xalign(0.0)
        .valign(gtk::Align::BaselineFill)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["pane-title"])
        .build();
    // Where what runs in a terminal pane runs, after its name (see
    // `set_running`), keeping the end of the path when it's cut short.
    let subtitle = gtk::Label::builder()
        .xalign(0.0)
        .valign(gtk::Align::BaselineFill)
        .ellipsize(gtk::pango::EllipsizeMode::Start)
        .css_classes(["pane-subtitle"])
        .build();

    // While its agent says something there, that goes in place of where
    // it runs (see `set_saying`).
    let weak = leaf.downgrade();
    title.connect_visible_notify(move |_| {
        if let Some(leaf) = weak.upgrade() {
            show_subtitle(leaf.upcast_ref());
        }
    });
    // The mark for its agent's state, or its program's progress, before
    // its title (see `window::marks`).
    let mark = crate::cue::StateMark::new();
    mark.add_css_class("pane-mark");
    // What an agent in it said, in place of where it runs, and how long it
    // has waited for you, at the header's end.
    let said = gtk::Label::builder()
        .visible(false)
        .valign(gtk::Align::BaselineFill)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .max_width_chars(60)
        .css_classes(["pane-said", "caption"])
        .build();
    let message = gtk::Box::builder().spacing(4).valign(gtk::Align::BaselineFill).css_classes([MESSAGE]).build();
    message.append(&said);
    let age = gtk::Label::builder().visible(false).css_classes(["pane-age", "caption", "numeric"]).build();
    // The space between them and the figures and buttons at the end.
    // While the panes of its stack are listed as tabs in its title's place,
    // those take it.
    let spacer = gtk::Box::builder().hexpand(true).build();
    title.bind_property("visible", &spacer, "visible").sync_create().build();
    // The panes of its stack, as tabs where its title is, while it is in
    // front of others (see `stack`).
    let tabs = stack::new_strip();
    let tabs_at = stack::new_button(&leaf);
    let tools = gtk::Box::builder().spacing(2).css_classes(["pane-tools"]).build();
    // Both menus are built as they open, with the keys their items have
    // then.
    let split = gtk::MenuButton::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text(gettext("Split this pane"))
        .css_classes(["flat", "pane-button", "pane-split"])
        .build();
    split.set_create_popup_func(|button| button.set_menu_model(Some(&shortcuts::with_keys(&split_menu()))));
    let more = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(gettext("Pane actions"))
        .css_classes(["flat", "pane-button", "pane-menu"])
        .build();
    let (weak, opening) = (leaf.downgrade(), host.clone());
    more.set_create_popup_func(move |button| {
        let Some(leaf) = weak.upgrade() else { return };
        opening(leaf.upcast_ref(), Command::MenuOpening);
        let sections = SECTIONS.get(&leaf);
        let moves = MOVES.get(&leaf);
        let local = OFFERS_LOCAL.get(&leaf).unwrap_or(false);
        let opened = OFFERS_CLOSE_OPENED.get(&leaf).unwrap_or(false);
        let fills = MENU_OPENING.get(&leaf);
        for fill in fills.unwrap_or_default() {
            fill();
        }
        if let Some(action) = color_action(leaf.upcast_ref()) {
            action.set_state(&color(leaf.upcast_ref()).unwrap_or_default().to_variant());
        }
        let menu = pane_menu(&sections.unwrap_or_default(), &moves.unwrap_or_default(), local, opened);
        button.set_menu_model(Some(&shortcuts::with_keys(&menu)));
    });
    let maximize = gtk::Button::builder()
        .icon_name("view-fullscreen-symbolic")
        .tooltip_text(shortcuts::hinted(pgettext("an action", "Maximize"), "maximize-pane"))
        .action_name("pane.maximize")
        .css_classes(["flat", "pane-button", "pane-maximize"])
        .build();
    // In a stack someone made, its panes have a tab each to close them by:
    // this closes them all.
    let close = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .has_tooltip(true)
        .action_name("pane.close-stack")
        .css_classes(["flat", "pane-button", "pane-close"])
        .build();
    crate::a11y::name(&close, &gettext("Close pane"));
    close.connect_query_tooltip(glib::clone!(
        #[weak]
        leaf,
        #[upgrade_or]
        false,
        move |_, _, _, _, tooltip| {
            let text = match closed_with(leaf.upcast_ref()).len() {
                1 => shortcuts::hinted(gettext("Close pane"), "close-pane"),
                n => close_stack(n),
            };
            tooltip.set_text(Some(&text));
            true
        }
    ));
    // The modes the pane is in, as chips that undo them (see `add_chip`):
    // while it synchronizes input, while it takes Insulr's shortcuts or
    // Insulr keeps them all here, and while it's maximized, with how many
    // panes that hides and the state among them that most needs a person.
    let chips = gtk::Box::builder().spacing(2).valign(gtk::Align::Center).css_classes([CHIPS]).build();
    let folded = gtk::MenuButton::builder()
        .child(&gtk::Label::new(None))
        .visible(false)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "pane-chip", MORE_CHIPS])
        .build();
    folded.set_create_popup_func(glib::clone!(
        #[weak]
        chips,
        move |folded| folded.set_popover(Some(&folded_chips(&chips, folded)))
    ));
    // Hovering over it lists them, as they say themselves then.
    folded.set_has_tooltip(true);
    folded.connect_query_tooltip(glib::clone!(
        #[weak]
        chips,
        #[upgrade_or]
        false,
        move |_, _, _, _, tooltip| {
            let listed: Vec<String> = shown_chips(&chips)
                .iter()
                .filter(|(revealer, _)| !revealer.reveals_child())
                .filter_map(|(_, chip)| chip.tooltip_text().map(|t| t.to_string()))
                .collect();
            tooltip.set_text(Some(&listed.join("\n")));
            !listed.is_empty()
        }
    ));
    chips.append(&folded);
    if matches!(kind, Kind::Terminal | Kind::Connection | Kind::App) {
        place_chip(&chips, &sync_button(&leaf));
    }
    place_chip(
        &chips,
        // Translators: On a pane whose program gets Insulr's shortcuts. Short,
        // in capitals where your language has them.
        &new_chip("input-keyboard-symbolic", &pgettext("a chip", "KEYS"), "takes-keys-button", "pane.take-keys"),
    );
    place_chip(
        &chips,
        &new_chip(
            "preferences-desktop-keyboard-shortcuts-symbolic",
            // Translators: On a pane where Insulr keeps every shortcut. Short,
            // in capitals where your language has them.
            &pgettext("a chip", "SHORTCUTS"),
            "keeps-keys-button",
            "pane.keep-keys",
        ),
    );
    let maximized = new_chip("view-restore-symbolic", "", MAXIMIZE_CHIP, "pane.maximize");
    if let Some(content) = maximized.child().and_downcast::<gtk::Box>() {
        content.append(&crate::cue::StateMark::small());
    }
    place_chip(&chips, &maximized);
    // At the top while it shows over the pane.
    let header = gtk::Box::builder()
        .spacing(2)
        .valign(gtk::Align::Start)
        .css_classes(["pane-header"])
        .tooltip_text(gettext("Drag to move this pane"))
        .build();
    // Hovering over its title, where it runs or the space after them shows
    // all of them, and what the pane is doing.
    for part in [title.upcast_ref::<gtk::Widget>(), subtitle.upcast_ref(), spacer.upcast_ref()] {
        let weak = leaf.downgrade();
        crate::window::hover::rich(part, move || crate::window::hover::pane(weak.upgrade()?.upcast_ref()));
    }
    // What its processes use, while the window shows that, and each of
    // them while the pointer is on it (see `details`). Clicking it opens
    // Resource Usage there.
    let usage = usage::badge("pane-usage", "system-run-symbolic");
    details::attach(usage.upcast_ref());
    usage.set_cursor_from_name(Some("pointer"));
    let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
    click.connect_released(|click, _, _, _| {
        click.set_state(gtk::EventSequenceState::Claimed);
        let _ = click.widget().map(|w| w.activate_action("pane.show-usage", None));
    });
    usage.add_controller(click);
    details::keep_tooltip_off(header.upcast_ref(), usage.upcast_ref());
    // The header's tooltip says which pane opened it, where one did.
    header.connect_query_tooltip(glib::clone!(
        #[weak]
        leaf,
        #[upgrade_or]
        false,
        move |part, _, _, _, tooltip| {
            let Some(opened) = crate::window::control::opened_from(leaf.upcast_ref()) else { return false };
            tooltip.set_text(Some(&format!("{}\n{opened}", part.tooltip_text().unwrap_or_default())));
            true
        }
    ));
    // Double-clicking the title, or the space after it, asks for a name
    // for the pane.
    for label in [title.upcast_ref::<gtk::Widget>(), subtitle.upcast_ref(), spacer.upcast_ref()] {
        let rename = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
        rename.connect_pressed(glib::clone!(
            #[weak]
            leaf,
            #[strong]
            host,
            move |gesture, presses, _, _| {
                if presses == 2 {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    host(leaf.upcast_ref(), Command::Rename);
                }
            }
        ));
        label.add_controller(rename);
    }
    // The pane's number, what it is and where, and what its agent said,
    // then after a space what it uses, its tools and the buttons that act
    // on it.
    header.append(&number);
    header.append(&mark);
    header.append(&title);
    header.append(&subtitle);
    header.append(&tabs);
    header.append(&message);
    header.append(&spacer);
    header.append(&age);
    // The buttons that act on the pane show while it has the focus, the
    // pointer is on its header, or one of their menus is open: on other
    // panes they leave the title their room. A pointer that comes onto the
    // usage figures doesn't bring them (see `Pointing`).
    let revealer = |child: &gtk::Widget| {
        gtk::Revealer::builder()
            .child(child)
            .transition_type(gtk::RevealerTransitionType::SlideLeft)
            .transition_duration(120)
            .css_classes([CONTROLS])
            .build()
    };
    let controls = gtk::Box::builder().spacing(2).build();
    // Those a kind of pane adds (see `add_control`).
    controls.append(&gtk::Box::builder().spacing(2).css_classes([ADDED_CONTROLS]).build());
    controls.append(&split);
    controls.append(&more);
    controls.append(&maximize);
    controls.append(&close);
    let revealers = [revealer(tabs_at.upcast_ref()), revealer(controls.upcast_ref())];
    header.append(&chips);
    header.append(&tools);
    header.append(&usage);
    header.append(&revealers[0]);
    header.append(&revealers[1]);
    let pointing: Rc<Cell<Pointing>> = Rc::default();
    let at = pointing.clone();
    let controls_shown = revealers[1].clone();
    // The menus in them hold on to this as well, so it holds none of them.
    let shown_by = revealers.each_ref().map(|revealer| revealer.downgrade());
    let show_controls: Rc<dyn Fn()> = Rc::new(glib::clone!(
        #[weak]
        leaf,
        #[weak]
        controls,
        move || {
            let children = |w: &gtk::Widget| std::iter::successors(w.first_child(), |c| c.next_sibling());
            let open = children(controls.upcast_ref())
                .flat_map(|c| match c.has_css_class(ADDED_CONTROLS) {
                    true => children(&c).collect(),
                    false => vec![c],
                })
                .filter_map(|c| c.downcast::<gtk::MenuButton>().ok())
                .any(|menu| menu.is_active());
            let shown = open || at.get().shows(leaf.has_css_class("active"));
            for revealer in shown_by.iter().filter_map(|revealer| revealer.upgrade()) {
                revealer.set_reveal_child(shown);
            }
        }
    ));
    SHOW_CONTROLS.set(&leaf, show_controls.clone());
    let show = show_controls.clone();
    leaf.connect_css_classes_notify(move |_| show());
    follow_on_header(&header, &usage, &controls_shown, pointing, show_controls.clone());
    for menu in [&split, &more] {
        let show = show_controls.clone();
        menu.connect_active_notify(move |_| show());
    }
    show_controls();

    // The drop hint draws over the content while another pane is dragged
    // across this one.
    // How wide the pane is, for its chips to show their words or not.
    let width = gtk::DrawingArea::builder().can_target(false).build();
    width.connect_resize(glib::clone!(
        #[weak]
        chips,
        move |_, width, _| {
            let chips = chips.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(chips) = chips.upgrade() {
                    PANE_WIDTH.set(&chips, width);
                    arrange_chips(&chips);
                }
            });
        }
    ));
    let hint = gtk::DrawingArea::builder().can_target(false).visible(false).build();
    let zone: Rc<Cell<Option<Zone>>> = Rc::default();
    let draw_zone = zone.clone();
    hint.set_draw_func(move |area, cr, w, h| {
        let Some(zone) = draw_zone.get() else { return };
        let (x, y, zw, zh) = zone.rect(w as f64, h as f64);
        let accent = area.color();
        cr.set_source_rgba(accent.red() as f64, accent.green() as f64, accent.blue() as f64, 0.22);
        cr.rectangle(x, y, zw, zh);
        let _ = cr.fill();
        cr.set_source_rgba(accent.red() as f64, accent.green() as f64, accent.blue() as f64, 0.7);
        cr.set_line_width(2.0);
        cr.rectangle(x + 1.0, y + 1.0, zw - 2.0, zh - 2.0);
        let _ = cr.stroke();
    });
    hint.add_css_class("drop-hint");
    let overlay = gtk::Overlay::builder().child(child).hexpand(true).vexpand(true).build();
    // Dims the content while another pane of the tab has the focus.
    overlay.add_overlay(&gtk::Box::builder().can_target(false).css_classes(["pane-dim"]).build());
    overlay.add_overlay(&width);
    overlay.add_overlay(&hint);
    // A split's preview takes the side the new pane would; a keyboard
    // move's, the part a drop there would.
    overlay.connect_get_child_position(|overlay, child| {
        let zone = Zone::ALL.into_iter().find(|z| child.widget_name() == z.name())?;
        let (width, height) = (overlay.width(), overlay.height());
        let (x, y, w, h) = zone.rect(width as f64, height as f64);
        if child.has_css_class(PREVIEW) {
            let (left, top) = (x.round() as i32, y.round() as i32);
            return Some(gdk::Rectangle::new(left, top, (x + w).round() as i32 - left, (y + h).round() as i32 - top));
        }
        if !child.has_css_class(PREVIEW_CARD) {
            return None;
        }
        // The card at its size, over the middle of the part and inside the
        // pane where it fits.
        let (min_width, natural_width, ..) = child.measure(gtk::Orientation::Horizontal, -1);
        let card_width = natural_width.min(width).max(min_width);
        let (min_height, natural_height, ..) = child.measure(gtk::Orientation::Vertical, card_width);
        let card_height = natural_height.min(height).max(min_height);
        let left = ((x + w / 2.0) as i32 - card_width / 2).min(width - card_width).max(0);
        let top = ((y + h / 2.0) as i32 - card_height / 2).min(height - card_height).max(0);
        Some(gdk::Rectangle::new(left, top, card_width, card_height))
    });
    leaf.append(&header);
    leaf.append(&overlay);
    leaf.set_layout_manager(Some(room::PaneLayout::default()));
    // Where a pane shows one thing in place of another, as an application
    // pane's launcher before its program, the one out of sight needs no
    // room.
    if let Some(stack) = child.dynamic_cast_ref::<gtk::Stack>() {
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
    }
    HEADER.set(&leaf, header.downgrade());
    CONTENT.set(&leaf, overlay.downgrade());

    let actions = gio::SimpleActionGroup::new();
    let hide_header = gio::SimpleAction::new_stateful("hide-header", None, &false.to_variant());
    hide_header.connect_activate(glib::clone!(
        #[weak]
        leaf,
        move |_, _| toggle_header(leaf.upcast_ref())
    ));
    actions.add_action(&hide_header);
    let split_action = gio::SimpleAction::new("split", Some(glib::VariantTy::STRING));
    split_action.connect_activate(glib::clone!(
        #[weak]
        leaf,
        #[strong]
        host,
        move |_, target| {
            let target = target.and_then(|t| t.get::<String>()).unwrap_or_default();
            let (kind, dir) = target.split_once(':').unwrap_or_default();
            let kind = Kind::from_name(kind).unwrap_or(Kind::Terminal);
            if dir == STACKED {
                return host(leaf.upcast_ref(), Command::Stack(kind));
            }
            let dir = Direction::ALL.into_iter().find(|d| d.name() == dir).unwrap_or(Direction::Right);
            host(leaf.upcast_ref(), Command::Split(kind, dir));
        }
    ));
    actions.add_action(&split_action);
    let take_keys = gio::SimpleAction::new_stateful("take-keys", None, &false.to_variant());
    take_keys.connect_activate(glib::clone!(
        #[weak]
        leaf,
        #[strong]
        host,
        move |_, _| host(leaf.upcast_ref(), Command::TakeKeys)
    ));
    actions.add_action(&take_keys);
    TAKES_KEYS_ACTION.set(&leaf, take_keys);
    let keep_keys = gio::SimpleAction::new_stateful("keep-keys", None, &false.to_variant());
    keep_keys.connect_activate(glib::clone!(
        #[weak]
        leaf,
        #[strong]
        host,
        move |_, _| host(leaf.upcast_ref(), Command::KeepKeys)
    ));
    actions.add_action(&keep_keys);
    KEEPS_KEYS_ACTION.set(&leaf, keep_keys);
    // Its state is the kind of pane this is, or `LOCAL`, which the menu
    // marks.
    let switch_kind =
        gio::SimpleAction::new_stateful("switch-kind", Some(glib::VariantTy::STRING), &kind.name().to_variant());
    switch_kind.connect_activate(glib::clone!(
        #[weak]
        leaf,
        #[strong]
        host,
        move |action, target| {
            let Some(target) = target.and_then(|t| t.get::<String>()) else { return };
            if action.state().and_then(|s| s.get::<String>()) == Some(target.clone()) {
                return;
            }
            if target == LOCAL {
                host(leaf.upcast_ref(), Command::SwitchToLocal);
            } else if let Some(kind) = Kind::from_name(&target) {
                host(leaf.upcast_ref(), Command::SwitchKind(kind));
            }
        }
    ));
    actions.add_action(&switch_kind);
    let color_choice = gio::SimpleAction::new_stateful("color", Some(glib::VariantTy::STRING), &"".to_variant());
    color_choice.connect_activate(glib::clone!(
        #[weak]
        leaf,
        move |action, chosen| {
            let chosen = chosen.and_then(|c| c.get::<String>()).unwrap_or_default();
            action.set_state(&chosen.to_variant());
            set_color(leaf.upcast_ref(), Some(chosen.as_str()).filter(|c| !c.is_empty()));
        }
    ));
    actions.add_action(&color_choice);
    let choose = gio::SimpleAction::new("choose-color", None);
    choose.connect_activate(glib::clone!(
        #[weak]
        leaf,
        #[weak]
        color_choice,
        move |_, _| {
            let current = color(leaf.upcast_ref());
            choose_color(leaf.upcast_ref(), current.as_deref(), move |chosen| {
                color_choice.activate(Some(&chosen.to_variant()));
            });
        }
    ));
    actions.add_action(&choose);
    for (name, clockwise) in [("rotate-tab", true), ("rotate-tab-back", false)] {
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(glib::clone!(
            #[weak]
            leaf,
            #[strong]
            host,
            move |_, _| host(leaf.upcast_ref(), Command::Rotate(clockwise))
        ));
        actions.add_action(&action);
    }
    ACTIONS.set(&leaf, actions.clone());
    for (name, command) in [
        ("maximize", Command::Maximize),
        ("maximize-row", Command::MaximizeRow),
        ("maximize-column", Command::MaximizeColumn),
        ("equalize", Command::Equalize),
        ("edit-or-view", Command::EditOrView),
        ("close", Command::Close),
        ("close-stack", Command::CloseStack),
        ("close-opened", Command::CloseOpened),
        ("to-new-tab", Command::ToNewTab),
        ("to-new-window", Command::ToNewWindow),
        ("pop-out", Command::PopOut),
        ("show-usage", Command::ShowUsage),
        ("rename", Command::Rename),
        ("copy-reference", Command::CopyReference),
        ("send-selection", Command::SendSelection),
    ] {
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(glib::clone!(
            #[weak]
            leaf,
            #[strong]
            host,
            move |_, _| host(leaf.upcast_ref(), command)
        ));
        actions.add_action(&action);
    }
    let open_port = gio::SimpleAction::new("open-port", Some(glib::VariantTy::INT32));
    open_port.connect_activate(glib::clone!(
        #[weak]
        leaf,
        #[strong]
        host,
        move |_, port| {
            if let Some(port) = port.and_then(|p| p.get::<i32>()).and_then(|p| u16::try_from(p).ok()) {
                host(leaf.upcast_ref(), Command::OpenPort(port));
            }
        }
    ));
    actions.add_action(&open_port);
    leaf.insert_action_group("pane", Some(&actions));

    // A click anywhere in another pane makes this one active before the
    // click reaches what it landed on, which still gets it, but for a left
    // click on a built-in terminal (see `terminal::takes_focus_click`).
    // Not while focus is already inside: that includes this pane's open
    // menus, which moving focus would close.
    let click = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
    click.connect_pressed(glib::clone!(
        #[weak]
        leaf,
        move |click, _, x, y| {
            if focus_within(leaf.upcast_ref()) {
                return;
            }
            focus(leaf.upcast_ref());
            if click.current_button() == gdk::BUTTON_PRIMARY
                && crate::terminal::takes_focus_click(leaf.upcast_ref(), x, y)
            {
                click.set_state(gtk::EventSequenceState::Claimed);
            }
        }
    ));
    leaf.add_controller(click);

    // The header takes the whole stack along; a tab, only its own pane.
    header.add_controller(drag_source(&leaf, header.upcast_ref(), host, true));

    let drop = gtk::DropTarget::new(glib::BoxedAnyObject::static_type(), gdk::DragAction::MOVE);
    // Ahead of WebKit's and VTE's own drop targets, which would otherwise
    // take the drop. Only pane drags have this type, so file and text drops
    // still reach them.
    drop.set_propagation_phase(gtk::PropagationPhase::Capture);
    // Loaded as the drag arrives, to turn away a pane of another view.
    drop.set_preload(true);
    let motion_zone = zone.clone();
    drop.connect_motion(glib::clone!(
        #[weak]
        leaf,
        #[weak]
        hint,
        #[weak]
        overlay,
        #[upgrade_or]
        gdk::DragAction::empty(),
        move |drop, x, y| {
            let dragged = drop.value().and_then(|value| dragged(&value));
            if dragged.is_some_and(|dragged| view_of(&dragged) != view_of(leaf.upcast_ref())) {
                return gdk::DragAction::empty();
            }
            // x, y are relative to the leaf; the zone is computed over the
            // content below the header, and the header is one of its own.
            let Some(zone) = drop_zone(leaf.upcast_ref(), &overlay, x, y) else { return gdk::DragAction::empty() };
            let among = (zone == Zone::Stack).then(|| stack::header_index(leaf.upcast_ref(), x, y)).flatten();
            stack::mark_header_drop(leaf.upcast_ref(), among);
            let changed = motion_zone.replace(Some(zone)) != Some(zone);
            // The tab's root marks where it would land while it animates,
            // gliding the mark there, and else the hint does.
            let (x, y, w, h) = zone.rect(overlay.width() as f64, overlay.height() as f64);
            let part = graphene::Rect::new(x as f32, y as f32, w as f32, h as f32);
            if crate::glide::land(overlay.upcast_ref(), part) {
                hint.set_visible(false);
            } else if changed || !hint.is_visible() {
                hint.set_visible(true);
                hint.queue_draw();
            }
            gdk::DragAction::MOVE
        }
    ));
    let leave_zone = zone.clone();
    drop.connect_leave(glib::clone!(
        #[weak]
        leaf,
        #[weak]
        hint,
        #[weak]
        overlay,
        move |_| {
            leave_zone.set(None);
            hint.set_visible(false);
            crate::glide::unland(overlay.upcast_ref());
            stack::mark_header_drop(leaf.upcast_ref(), None);
        }
    ));
    drop.connect_drop(glib::clone!(
        #[weak]
        leaf,
        #[weak]
        hint,
        #[weak]
        overlay,
        #[strong]
        host,
        #[upgrade_or]
        false,
        move |_, value, x, y| {
            hint.set_visible(false);
            crate::glide::unland(overlay.upcast_ref());
            zone.set(None);
            stack::mark_header_drop(leaf.upcast_ref(), None);
            let Some(dragged) = dragged(value).filter(|d| view_of(d) == view_of(leaf.upcast_ref())) else {
                return false;
            };
            let Some(zone) = drop_zone(leaf.upcast_ref(), &overlay, x, y) else { return false };
            // On the header's tabs, among them where it's dropped.
            let among = (zone == Zone::Stack).then(|| stack::header_index(leaf.upcast_ref(), x, y)).flatten();
            drop_on(&dragged, leaf.upcast_ref(), zone, among, drags_stack(value), &host)
        }
    ));
    leaf.add_controller(drop);

    let focus = gtk::EventControllerFocus::new();
    focus.connect_enter(glib::clone!(
        #[weak]
        leaf,
        #[strong]
        host,
        move |_| {
            // In a scrolling tab, its column comes into sight, unless the
            // focus is only coming back to it.
            if let Some((strip, column)) = strip::column_of(leaf.upcast_ref()) {
                strip.focus_entered(leaf.upcast_ref(), &column);
            }
            mark_active(leaf.upcast_ref());
            switcher::mark(&leaf);
            // An agent's finished turn is seen once its pane is gone to.
            crate::agents::seen_if_done(leaf.upcast_ref());
            host(leaf.upcast_ref(), Command::Focused);
        }
    ));
    leaf.add_controller(focus);

    // Ahead of what the pane shows, which may keep the pointer's motion to
    // itself.
    let peek = Rc::new(Peek::default());
    PEEK.set(&leaf, peek.clone());
    let motion = gtk::EventControllerMotion::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    let moved = peek.clone();
    motion.connect_motion(move |motion, _, y| {
        let Some(leaf) = motion.widget() else { return };
        let state = motion.current_event_state();
        // Selecting along the top doesn't bring a hidden header over it.
        let selecting = button_held(state) && !leaf.has_css_class(HEADER_PEEK);
        moved.at.set((!selecting).then_some(y));
        follow_pointer(&leaf);
        focus_with_pointer(&leaf, state);
    });
    motion.connect_leave(move |motion| {
        let Some(leaf) = motion.widget() else { return };
        peek.at.set(None);
        follow_pointer(&leaf);
    });
    leaf.add_controller(motion);
    LEAVES.with_borrow_mut(|leaves| {
        leaves.retain(|l| l.upgrade().is_some());
        leaves.push(leaf.downgrade());
    });
    crate::events::watch_pane(&leaf);

    // Shown again after something new appeared in it: switching to its tab
    // or workspace, or restoring it from behind a maximized pane.
    leaf.connect_map(|leaf| {
        // As its window has them, which may not be the one it was in.
        show_header(leaf.upcast_ref());
        // An agent's finished turn is seen once its pane is the one in use.
        crate::agents::seen_if_done(leaf.upcast_ref());
        // What it said on the desktop is old news now.
        crate::notify::forget(leaf.upcast_ref());
        if !leaf.has_css_class(UNSEEN) {
            return;
        }
        leaf.remove_css_class(UNSEEN);
        stack::refresh_of(leaf.upcast_ref());
        shown_again(leaf.upcast_ref());
        unseen_changed(leaf.upcast_ref());
    });
    // Closed, it leaves the queue.
    leaf.connect_destroy(|_| crate::queue::changed());
    leaf.connect_unmap(|leaf| HIDDEN_AT.set(leaf, std::time::Instant::now()));
    // What it last showed while in sight, for the expo once it isn't. GTK
    // has dropped what it drew by the time it's out of sight.
    let paintable = gtk::WidgetPaintable::new(Some(&leaf));
    let weak = leaf.downgrade();
    paintable.connect_invalidate_contents(move |paintable| {
        let Some(leaf) = weak.upgrade().filter(|l| l.is_mapped()) else { return };
        let image = paintable.current_image();
        if image.intrinsic_width() > 0 {
            LAST_IMAGE.set(&leaf, image);
        }
    });
    keep(&leaf, "insulr-paintable", paintable);
    leaf
}

/// Asks the window that owns `leaf` to do `command` for it, as its menus
/// do.
pub fn ask(leaf: &gtk::Widget, command: Command) {
    if let Some(host) = host_of(leaf) {
        host(leaf, command);
    }
}

/// What `leaf` asks of the window that owns it.
fn host_of(leaf: &gtk::Widget) -> Option<Host> {
    HOST.get(leaf)
}

/// What a drag of a pane's header or its tab carries.
struct Carried {
    pane: glib::WeakRef<gtk::Box>,
    /// The others of its stack come too.
    stack: bool,
}

/// Lets `handle`, the header of `leaf` or its tab, be dragged to move the
/// pane elsewhere: with `whole`, with the others of its stack.
fn drag_source(leaf: &gtk::Box, handle: &gtk::Widget, host: &Host, whole: bool) -> gtk::DragSource {
    let to_window = if whole { Command::StackToNewWindow } else { Command::ToNewWindow };
    let drag = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
    // Besides the pane, the drag offers what a drop outside every window
    // asks for, as libadwaita's tab drags do (see `RootDrop`).
    let root_drop: Rc<RefCell<Option<RootDrop>>> = Rc::default();
    let offered = root_drop.clone();
    drag.connect_prepare(glib::clone!(
        #[weak]
        leaf,
        #[weak]
        handle,
        #[upgrade_or]
        None,
        move |_, x, y| {
            if on_button(&handle, x, y) {
                return None;
            }
            let dragged = glib::BoxedAnyObject::new(Carried { pane: leaf.downgrade(), stack: whole });
            let root = RootDrop::new();
            *offered.borrow_mut() = Some(root.clone());
            Some(gdk::ContentProvider::new_union(&[
                gdk::ContentProvider::for_value(&dragged.to_value()),
                root.upcast(),
            ]))
        }
    ));
    drag.connect_drag_begin(glib::clone!(
        #[weak]
        handle,
        move |source, _| {
            handle.add_css_class(DRAGGED);
            source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&handle))), 0, 0);
        }
    ));
    // Dropped outside every window, it opens in a new one: on Wayland, the
    // compositor asks for the drop outside and the drag ends as done; on
    // X11, the drag fails for want of a target.
    drag.connect_drag_end(glib::clone!(
        #[weak]
        leaf,
        #[strong]
        host,
        move |source, _, _| {
            if let Some(handle) = source.widget() {
                handle.remove_css_class(DRAGGED);
            }
            if root_drop.take().is_some_and(|root| root.asked()) {
                let (leaf, host) = (leaf.clone(), host.clone());
                glib::idle_add_local_once(move || host(leaf.upcast_ref(), to_window));
            }
        }
    ));
    drag.connect_drag_cancel(glib::clone!(
        #[weak]
        leaf,
        #[strong]
        host,
        #[upgrade_or]
        false,
        move |_, _, reason| {
            if reason != gdk::DragCancelReason::NoTarget {
                return false;
            }
            let (leaf, host) = (leaf.clone(), host.clone());
            glib::idle_add_local_once(move || host(leaf.upcast_ref(), to_window));
            true
        }
    ));
    drag
}

/// Where a pane dropped at `x`, `y` of `leaf` lands: on its header,
/// stacked on it, else by where on `overlay`, what it shows, the drop is.
fn drop_zone(leaf: &gtk::Widget, overlay: &gtk::Overlay, x: f64, y: f64) -> Option<Zone> {
    let on_header = header_of(leaf).filter(|header| header.is_mapped()).is_some_and(|header| {
        header.compute_bounds(leaf).is_some_and(|b| b.contains_point(&graphene::Point::new(x as f32, y as f32)))
    });
    if on_header {
        return Some(Zone::Stack);
    }
    let point = leaf_point_in(overlay, x, y)?;
    Some(zone_at(point.0, point.1, overlay.width() as f64, overlay.height() as f64))
}

/// Puts `dragged` where a drop on `zone` of `target` asks, among the tabs
/// of `target`'s stack at `among` when it's given, and tells the window.
/// With `whole`, the others of its stack go too. Returns whether anything
/// moved.
fn drop_on(
    dragged: &gtk::Widget,
    target: &gtk::Widget,
    zone: Zone,
    among: Option<tabtree::Drop>,
    whole: bool,
    host: &Host,
) -> bool {
    let from = root_of(dragged);
    if !put(dragged, target, zone, among, whole) {
        return false;
    }
    host(dragged, Command::Focused);
    // From another tab, which may now have another title, or no panes
    // left.
    if let Some(from) = from.filter(|from| Some(from) != root_of(target).as_ref()) {
        match leaves(&from).first() {
            Some(first) => host(first, Command::Retitled),
            None => host(&from, Command::Ended),
        }
    }
    true
}

/// How long a pane with something new in it stays highlighted.
const FRESH_FOR: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether `leaf` is in sight: in its tab on screen, or in a peek or a
/// preview.
pub fn in_sight(leaf: &gtk::Widget) -> bool {
    leaf.is_mapped() || previewed_in(leaf).is_some()
}

/// The window `leaf` shows in: its own while it's on screen there, or the
/// one a preview of it is over.
pub fn shown_in_window(leaf: &gtk::Widget) -> Option<gtk::Window> {
    previewed_in(leaf).or_else(|| leaf.is_mapped().then(|| leaf.root().and_downcast::<gtk::Window>()).flatten())
}

/// The window a preview of `leaf` is over, while one is.
pub fn previewed_in(leaf: &gtk::Widget) -> Option<gtk::Window> {
    PREVIEWED_IN.get(leaf).and_then(|kept| kept.upgrade())
}

/// Says a preview over `window` shows `leaf` now, or with `None` no longer.
pub fn set_previewed(leaf: &gtk::Widget, window: Option<&gtk::Window>) {
    match window {
        Some(window) => PREVIEWED_IN.set(leaf, window.downgrade()),
        None => PREVIEWED_IN.remove(leaf),
    }
}

/// Takes what `leaf` shows out of it, for a preview to show, and shows
/// `placeholder` in its place meanwhile. The preview puts it in `holder`,
/// which the pane's actions then reach, and which finding the pane from
/// what's in it finds `leaf`. `take_back` puts it back.
pub fn lend(leaf: &gtk::Widget, placeholder: &impl IsA<gtk::Widget>, holder: &gtk::Box) -> Option<gtk::Widget> {
    let content = content_of(leaf)?;
    let child = content.child()?;
    content.set_child(Some(placeholder));
    for (name, group) in action_groups(leaf) {
        holder.insert_action_group(&name, Some(&group));
    }
    // A browser pane's keys and a viewer's are on the leaf, which what it
    // shows is no longer in.
    if matches!(kind_of(leaf), Some(Kind::Browser | Kind::Viewer)) {
        holder.add_controller(shortcuts::page_keys());
    }
    LENT_FROM.set(holder, leaf.downgrade());
    holder.append(&child);
    Some(child)
}

/// Puts `child`, which `lend` took out of `leaf`, back.
pub fn take_back(leaf: &gtk::Widget, child: &gtk::Widget) {
    let Some(content) = content_of(leaf) else { return };
    if let Some(holder) = child.parent().and_downcast::<gtk::Box>() {
        holder.remove(child);
        LENT_FROM.remove(&holder);
    }
    content.set_child(Some(child));
}

/// Puts `group` on `leaf` as `name`, where what holds its content in a
/// preview can find it too.
pub fn insert_actions(leaf: &gtk::Widget, name: &str, group: &impl IsA<gio::ActionGroup>) {
    let group = group.upcast_ref::<gio::ActionGroup>().clone();
    leaf.insert_action_group(name, Some(&group));
    let mut groups = GROUPS.take(leaf).unwrap_or_default();
    groups.push((name.to_string(), group));
    GROUPS.set(leaf, groups);
}

/// The action groups on `leaf`, by name: its own and those
/// `insert_actions` put there.
fn action_groups(leaf: &gtk::Widget) -> Vec<(String, gio::ActionGroup)> {
    let own = ACTIONS.get(leaf).map(|actions| ("pane".to_string(), actions.upcast()));
    let others = GROUPS.get(leaf);
    own.into_iter().chain(others.unwrap_or_default()).collect()
}

/// What `leaf` shows: itself while it's in sight, else what it showed when
/// it went out of sight, if it has been in sight.
pub fn image(leaf: &gtk::Widget) -> Option<gdk::Paintable> {
    if leaf.is_mapped() {
        return Some(gtk::WidgetPaintable::new(Some(leaf)).upcast());
    }
    LAST_IMAGE.get(leaf)
}

/// Where each of tab `root`'s panes is, in 0..1 coordinates.
pub fn places(root: &gtk::Widget) -> Vec<(gtk::Widget, Rect)> {
    let mut placed = Vec::new();
    layout(&pane_tree(root), Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, &mut placed);
    placed
}

/// How the panes of tab `root` are arranged, for telling when that
/// changes.
pub struct Arrangement {
    /// Their numbers as they're split, put in columns and stacked, with the
    /// pane in front of each stack and the one maximized marked.
    pub shape: String,
    /// Each divider's and column's share, in percent, once GTK has laid
    /// the panes out.
    pub sizes: Option<Vec<u8>>,
}

pub fn arrangement(root: &gtk::Widget) -> Arrangement {
    let (mut shape, mut sizes, mut laid_out) = (String::new(), Vec::new(), true);
    arrange(&pane_tree(root), &mut shape, &mut sizes, &mut laid_out);
    Arrangement { shape, sizes: laid_out.then_some(sizes) }
}

fn arrange(w: &gtk::Widget, shape: &mut String, sizes: &mut Vec<u8>, laid_out: &mut bool) {
    let percent = |share: f64| (share * 100.0).round().clamp(0.0, 100.0) as u8;
    if is_leaf(w) {
        shape.push_str(&id(w).map(|id| id.to_string()).unwrap_or_default());
        if w.has_css_class(MAXIMIZED) {
            shape.push('!');
        }
        return;
    }
    // `open`, then `parts` between commas, the one in front marked, then
    // a bracket.
    fn list(
        open: &str,
        parts: &[gtk::Widget],
        front: Option<&gtk::Widget>,
        at: &mut (&mut String, &mut Vec<u8>, &mut bool),
    ) {
        at.0.push_str(open);
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                at.0.push(',');
            }
            arrange(part, at.0, at.1, at.2);
            if Some(part) == front {
                at.0.push('*');
            }
        }
        at.0.push(')');
    }
    if stack::is_stack(w) {
        list("s(", &stack::members(w), stack::front(w).as_ref(), &mut (shape, sizes, laid_out));
        return;
    }
    if w.is::<Strip>() {
        let places = strip::places(w);
        sizes.extend(places.iter().map(|(_, _, width)| percent(*width)));
        let columns: Vec<gtk::Widget> = places.into_iter().map(|(column, ..)| column).collect();
        list("c(", &columns, None, &mut (shape, sizes, laid_out));
        return;
    }
    if let Some(paned) = w.downcast_ref::<gtk::Paned>() {
        let horizontal = paned.orientation() == gtk::Orientation::Horizontal;
        let size = if horizontal { paned.width() } else { paned.height() };
        match size > 0 {
            true => sizes.push(percent(f64::from(paned.position()) / f64::from(size))),
            false => *laid_out = false,
        }
        let parts: Vec<gtk::Widget> = [paned.start_child(), paned.end_child()].into_iter().flatten().collect();
        list(if horizontal { "h(" } else { "v(" }, &parts, None, &mut (shape, sizes, laid_out));
        return;
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        arrange(&c, shape, sizes, laid_out);
        child = c.next_sibling();
    }
}

/// Whether `leaf` went out of sight less than `grace` ago, too recently
/// for its output to count.
pub fn just_hidden(leaf: &gtk::Widget, grace: std::time::Duration) -> bool {
    HIDDEN_AT.get(leaf).is_some_and(|at| at.elapsed() < grace)
}

/// On a pane: what it does once shown again after new output out of
/// sight, as a terminal marks where that began (see `on_shown_again`).
const SHOWN_AGAIN: Key<Rc<dyn Fn()>> = Key::new("insulr-shown-again");

/// Has `f` run each time `leaf` is shown again after new output out of
/// sight.
pub fn on_shown_again(leaf: &gtk::Widget, f: impl Fn() + 'static) {
    let f: Rc<dyn Fn()> = Rc::new(f);
    SHOWN_AGAIN.set(leaf, f);
}

fn shown_again(leaf: &gtk::Widget) {
    if let Some(f) = SHOWN_AGAIN.get(leaf) {
        f();
    }
}

/// Tints `leaf`'s header for a moment, then fades it, as a bell in sight
/// or a trigger marks it.
pub fn flash(leaf: &gtk::Widget) {
    if leaf.has_css_class(FRESH) {
        return;
    }
    leaf.remove_css_class(FADING);
    leaf.add_css_class(FRESH);
    let leaf = leaf.downgrade();
    glib::timeout_add_local_once(FRESH_FOR, move || {
        let Some(leaf) = leaf.upgrade() else { return };
        leaf.remove_css_class(FRESH);
        leaf.add_css_class(FADING);
        let leaf = leaf.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_secs(1), move || {
            if let Some(leaf) = leaf.upgrade() {
                leaf.remove_css_class(FADING);
            }
        });
    });
}

/// Marks `leaf` as having shown something while out of sight. Returns
/// whether it wasn't marked already.
pub fn mark_unseen(leaf: &gtk::Widget) -> bool {
    if leaf.has_css_class(UNSEEN) {
        return false;
    }
    leaf.add_css_class(UNSEEN);
    UNSEEN_SINCE.set(leaf, crate::queue::now());
    // Behind another pane, its tab says so, and its tab's row.
    stack::refresh_of(leaf);
    unseen_changed(leaf);
    true
}

/// Whether `leaf` showed something while out of sight that hasn't been
/// seen yet.
pub fn is_unseen(leaf: &gtk::Widget) -> bool {
    leaf.has_css_class(UNSEEN)
}

/// Since when `leaf` has had something not seen yet, in seconds since
/// 1970.
pub fn unseen_since(leaf: &gtk::Widget) -> Option<u64> {
    UNSEEN_SINCE.get(leaf).filter(|_| is_unseen(leaf))
}

/// Takes away `leaf`'s mark for something shown out of sight, which marks
/// of another kind say better, or which was put aside.
pub fn mark_seen(leaf: &gtk::Widget) {
    if leaf.has_css_class(UNSEEN) {
        leaf.remove_css_class(UNSEEN);
        stack::refresh_of(leaf);
        unseen_changed(leaf);
    }
}

/// Has the queue, and the tallies of `leaf`'s tab and workspace, say what
/// it showed out of sight, or that it's seen.
fn unseen_changed(leaf: &gtk::Widget) {
    if let Some(root) = root_of(leaf) {
        crate::window::mark_tab_soon(&root);
    }
    crate::queue::changed();
    if let Some(f) = SEEN.get(leaf).filter(|_| !is_unseen(leaf)) {
        f();
    }
}

/// On a leaf: what to do once what it showed out of sight counts as seen,
/// whether it was shown or put aside (see `on_seen`).
const SEEN: Key<Rc<dyn Fn()>> = Key::new("insulr-seen");

/// Has `f` run each time `leaf`'s mark for something shown out of sight
/// goes away.
pub fn on_seen(leaf: &gtk::Widget, f: impl Fn() + 'static) {
    let f: Rc<dyn Fn()> = Rc::new(f);
    SEEN.set(leaf, f);
}

/// Whether `leaf` takes Insulr's shortcuts for itself.
pub fn takes_keys(leaf: &gtk::Widget) -> bool {
    leaf.has_css_class(TAKES_KEYS)
}

pub fn set_takes_keys(leaf: &gtk::Widget, on: bool, keys: Option<&str>) {
    if on {
        leaf.add_css_class(TAKES_KEYS);
    } else {
        leaf.remove_css_class(TAKES_KEYS);
    }
    let program = program_keys(leaf);
    if let Some(action) = TAKES_KEYS_ACTION.get(leaf) {
        action.set_state(&(on || program == ProgramKeys::Has).to_variant());
    }
    // Then the button is the program's.
    if program != ProgramKeys::None {
        return;
    }
    if let Some(button) = header_part::<gtk::Button>(leaf, "takes-keys-button") {
        button.set_visible(on);
        let back = match keys {
            Some(keys) => gettext!("Click or press {keys} to take them back.", keys),
            None => gettext("Click to take them back."),
        };
        button.set_tooltip_text(Some(&i18n::sentences(&[gettext("This pane gets Insulr's shortcuts."), back])));
    }
}

/// What a program in an application pane has asked of Insulr's shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramKeys {
    None,
    /// It asks for every key, and hasn't been given them.
    Asks,
    /// It has them while its window has the keyboard.
    Has,
}

/// Shows on `leaf`'s header what its program, `program` by name, has
/// asked of Insulr's shortcuts, with the button that gives them or takes
/// them back: the one that shows while the pane gets them.
pub fn set_program_keys(leaf: &gtk::Widget, keys: ProgramKeys, program: &str, shortcut: Option<&str>) {
    set_class(leaf, PROGRAM_ASKS, keys == ProgramKeys::Asks);
    set_class(leaf, PROGRAM_HAS, keys == ProgramKeys::Has);
    let on = takes_keys(leaf) || keys == ProgramKeys::Has;
    if let Some(action) = TAKES_KEYS_ACTION.get(leaf) {
        action.set_state(&on.to_variant());
    }
    let Some(button) = header_part::<gtk::Button>(leaf, "takes-keys-button") else { return };
    let give = || match shortcut {
        // Translators: Them are Insulr's shortcuts, which the sentence before
        // this names.
        Some(keys) => gettext!("Click or press {keys} to give them.", keys),
        // Translators: Them are Insulr's shortcuts, which the sentence before
        // this names.
        None => gettext("Click to give them."),
    };
    let take = || match shortcut {
        // Translators: Them are Insulr's shortcuts, which the sentence before
        // this names.
        Some(keys) => gettext!("Click or press {keys} to take them back.", keys),
        // Translators: Them are Insulr's shortcuts, which the sentence before
        // this names.
        None => gettext("Click to take them back."),
    };
    let tip = match keys {
        ProgramKeys::Asks => {
            let asks = match program {
                "" => gettext("The program asks for every key, Insulr's shortcuts too."),
                program => gettext!("{program} asks for every key, Insulr's shortcuts too.", program),
            };
            i18n::sentences(&[asks, give()])
        }
        ProgramKeys::Has => {
            let has = match program {
                "" => gettext("The program has Insulr's shortcuts."),
                program => gettext!("{program} has Insulr's shortcuts.", program),
            };
            i18n::sentences(&[has, take()])
        }
        ProgramKeys::None if takes_keys(leaf) => {
            i18n::sentences(&[gettext("This pane gets Insulr's shortcuts."), take()])
        }
        ProgramKeys::None => String::new(),
    };
    button.set_visible(on || keys == ProgramKeys::Asks);
    button.set_tooltip_text(Some(&tip));
    set_chip_word(
        &button,
        &if keys == ProgramKeys::Asks {
            // Translators: On a pane whose program asks to get Insulr's
            // shortcuts. Short, in capitals where your language has them.
            pgettext("a chip", "ASKS")
        } else {
            pgettext("a chip", "KEYS")
        },
    );
    if keys == ProgramKeys::Asks {
        button.add_css_class("asks");
    } else {
        button.remove_css_class("asks");
    }
}

/// What a program in `leaf` has asked of Insulr's shortcuts, as its header
/// shows.
pub fn program_keys(leaf: &gtk::Widget) -> ProgramKeys {
    if leaf.has_css_class(PROGRAM_HAS) {
        ProgramKeys::Has
    } else if leaf.has_css_class(PROGRAM_ASKS) {
        ProgramKeys::Asks
    } else {
        ProgramKeys::None
    }
}

/// Whether Insulr keeps every shortcut in `leaf`, those left to its kind of
/// pane too.
pub fn keeps_keys(leaf: &gtk::Widget) -> bool {
    leaf.has_css_class(KEEPS_KEYS)
}

pub fn set_keeps_keys(leaf: &gtk::Widget, on: bool, keys: Option<&str>) {
    set_class(leaf, KEEPS_KEYS, on);
    if let Some(action) = KEEPS_KEYS_ACTION.get(leaf) {
        action.set_state(&on.to_variant());
    }
    if let Some(button) = header_part::<gtk::Button>(leaf, "keeps-keys-button") {
        button.set_visible(on);
        button.set_tooltip_text(Some(&match keys {
            Some(keys) => gettext!(
                "Insulr keeps all its shortcuts in this pane, those it usually leaves to it too. Click or press \
                 {keys} to leave them again.",
                keys,
            ),
            None => gettext(
                "Insulr keeps all its shortcuts in this pane, those it usually leaves to it too. Click to leave \
                 them again.",
            ),
        }));
    }
}

/// Shown in a terminal's header while its tab synchronizes input: whether
/// it takes part, which it does until switched off.
fn sync_button(leaf: &gtk::Box) -> gtk::ToggleButton {
    let button = gtk::ToggleButton::builder()
        // Translators: On a pane that synchronizes input. Short, in capitals
        // where your language has them.
        .child(&chip_content("view-mirror-symbolic", &pgettext("a chip", "SYNC")))
        .active(true)
        .visible(false)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "pane-chip", "sync-button"])
        .build();
    crate::a11y::name(&button, &gettext("Synchronize input"));
    button.connect_toggled(glib::clone!(
        #[weak]
        leaf,
        move |button| {
            // One that can't take part stays out, as `show_sync` has it.
            if sharing(leaf.upcast_ref()) == Some(Sharing::Can) && !leaf.has_css_class(READ_ONLY) {
                match button.is_active() {
                    true => leaf.remove_css_class(UNSYNCED),
                    false => leaf.add_css_class(UNSYNCED),
                }
            }
            if let Some(root) = root_of(leaf.upcast_ref()) {
                show_sync(&root);
            }
        }
    ));
    button
}

/// On the box of a pane's header that holds its chips: how wide the pane
/// is, which decides whether they show their words.
const PANE_WIDTH: Key<i32> = Key::new("insulr-pane-width");
const CHIPS: &str = "pane-chips";
/// The chip that lists those that don't fit, and the maximized pane's.
const MORE_CHIPS: &str = "chip-more";
const MAXIMIZE_CHIP: &str = "maximize-chip";
/// The order chips go in, those of the classes first.
const CHIP_ORDER: [&str; 8] = [
    "reconnect-button",
    "sync-button",
    "read-only-button",
    "log-button",
    "takes-keys-button",
    "keeps-keys-button",
    "sized-button",
    MAXIMIZE_CHIP,
];
/// How many chips show before the rest fold into one that lists them,
/// when more than one more would fold.
const CHIPS_SHOWN: usize = 2;
/// What a header leaves its title and buttons, at least, before its chips
/// show only their icons.
const TITLE_ROOM: i32 = 300;

/// A chip's content: an icon, and a short word in capitals, which it
/// shows while there's room.
pub fn chip_content(icon: &str, word: &str) -> gtk::Box {
    let content = gtk::Box::builder().spacing(4).build();
    content.append(&gtk::Image::from_icon_name(icon));
    content.append(&gtk::Label::builder().label(word).css_classes(["chip-word"]).build());
    content
}

/// A chip for a mode a pane is in, of CSS class `class`, which `action`
/// undoes: hidden till the mode is on (see `show_tool`).
pub fn new_chip(icon: &str, word: &str, class: &str, action: &str) -> gtk::Button {
    let chip = gtk::Button::builder()
        .child(&chip_content(icon, word))
        .action_name(action)
        .visible(false)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "pane-chip", class])
        .build();
    if !word.is_empty() {
        crate::a11y::name(&chip, word);
    }
    chip
}

/// Says `word` on `chip`, as `chip_content` made it.
pub fn set_chip_word(chip: &impl IsA<gtk::Widget>, word: &str) {
    let label =
        chip.as_ref().first_child().and_then(|content| content.first_child()).and_then(|image| image.next_sibling());
    if let Some(label) = label.and_downcast::<gtk::Label>() {
        label.set_label(word);
        crate::a11y::name(chip, word);
    }
}

/// Adds `chip` to `leaf`'s header, in its place among the others there.
pub fn add_chip(leaf: &gtk::Widget, chip: &impl IsA<gtk::Widget>) {
    if let Some(chips) = header_part::<gtk::Box>(leaf, CHIPS) {
        place_chip(&chips, chip);
    }
}

fn place_chip(chips: &gtk::Box, chip: &impl IsA<gtk::Widget>) {
    let chip = chip.as_ref();
    let rank = |w: &gtk::Widget| CHIP_ORDER.iter().position(|c| w.has_css_class(c)).unwrap_or(CHIP_ORDER.len());
    let mine = rank(chip);
    let revealer = gtk::Revealer::builder()
        .child(chip)
        .transition_type(gtk::RevealerTransitionType::SlideLeft)
        .transition_duration(120)
        .reveal_child(true)
        .build();
    let before = std::iter::successors(chips.first_child(), |c| c.next_sibling()).find(|c| {
        c.has_css_class(MORE_CHIPS)
            || c.downcast_ref::<gtk::Revealer>().and_then(|r| r.child()).is_some_and(|c| rank(&c) > mine)
    });
    match before {
        Some(before) => revealer.insert_before(chips, Some(&before)),
        None => chips.append(&revealer),
    }
    let weak = chips.downgrade();
    chip.connect_visible_notify(move |_| {
        if let Some(chips) = weak.upgrade() {
            arrange_chips(&chips);
        }
    });
    arrange_chips(chips);
}

/// The chips of `chips` that show, each in the revealer that holds it.
fn shown_chips(chips: &gtk::Box) -> Vec<(gtk::Revealer, gtk::Widget)> {
    std::iter::successors(chips.first_child(), |c| c.next_sibling())
        .filter_map(|c| c.downcast::<gtk::Revealer>().ok())
        .filter_map(|r| Some((r.clone(), r.child()?)))
        .filter(|(_, chip)| chip.is_visible())
        .collect()
}

/// Shows the first `CHIPS_SHOWN` of the chips that apply, and folds the
/// rest into one that lists them, and has them show only their icons
/// while the pane is too narrow for their words.
fn arrange_chips(chips: &gtk::Box) {
    let shown = shown_chips(chips);
    // A chip never stands for a single other.
    let fold = shown.len() > CHIPS_SHOWN + 1;
    let words = |chip: &gtk::Widget| {
        chip.first_child()
            .and_then(|content| content.first_child())
            .and_then(|i| i.next_sibling())
            .and_downcast::<gtk::Label>()
    };
    let wide: i32 = shown
        .iter()
        .take(CHIPS_SHOWN)
        .filter_map(|(_, chip)| words(chip))
        .map(|label| label.layout().pixel_size().0 + 4)
        .sum();
    let width = PANE_WIDTH.get(chips).unwrap_or(i32::MAX);
    let narrow = width < TITLE_ROOM + 2 * wide;
    let animates = crate::look::animates(chips);
    let mut folded = Vec::new();
    for (i, (revealer, chip)) in shown.iter().enumerate() {
        let showing = !fold || i < CHIPS_SHOWN;
        revealer.set_transition_duration(if animates { 120 } else { 0 });
        revealer.set_reveal_child(showing);
        if !showing {
            folded.push(chip.clone());
        }
        if let Some(label) = words(chip) {
            label.set_visible(!narrow && !label.label().is_empty());
        }
    }
    let Some(more) =
        std::iter::successors(chips.first_child(), |c| c.next_sibling()).find(|c| c.has_css_class(MORE_CHIPS))
    else {
        return;
    };
    let Some(more) = more.downcast_ref::<gtk::MenuButton>() else { return };
    more.set_visible(!folded.is_empty());
    if let Some(label) = more.child().and_downcast::<gtk::Label>() {
        label.set_label(&format!("+{}", folded.len()));
    }
    crate::a11y::name(more, &ngettext!("{n} more mode", "{n} more modes", folded.len()));
}

/// A popover listing the chips of `chips` that are folded away, each
/// doing what its chip does.
fn folded_chips(chips: &gtk::Box, more: &gtk::MenuButton) -> gtk::Popover {
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
    let shown = shown_chips(chips);
    for (_, chip) in shown.iter().filter(|(revealer, _)| !revealer.reveals_child()) {
        let image = chip.first_child().and_then(|content| content.first_child()).and_downcast::<gtk::Image>();
        let line = gtk::Box::builder().spacing(8).build();
        line.append(&gtk::Image::builder().icon_name(image.and_then(|i| i.icon_name()).unwrap_or_default()).build());
        line.append(
            &gtk::Label::builder()
                .label(chip.tooltip_text().unwrap_or_default())
                .xalign(0.0)
                .wrap(true)
                .max_width_chars(40)
                .build(),
        );
        let button = gtk::Button::builder().child(&line).css_classes(["flat"]).build();
        let (chip, more) = (chip.downgrade(), more.downgrade());
        button.connect_clicked(move |_| {
            if let Some(more) = more.upgrade() {
                more.popdown();
            }
            if let Some(chip) = chip.upgrade().and_downcast::<gtk::Button>() {
                chip.emit_clicked();
            }
        });
        list.append(&button);
    }
    gtk::Popover::builder().child(&list).build()
}

/// Whether the terminal `leaf` takes part in its tab's synchronized input,
/// while the tab synchronizes it.
fn takes_part(leaf: &gtk::Widget) -> bool {
    sharing(leaf) == Some(Sharing::Can) && !leaf.has_css_class(UNSYNCED) && !leaf.has_css_class(READ_ONLY)
}

/// While the active pane of the tab whose root is `root` takes part in its
/// synchronized input, has the others that do draw its frame at half
/// strength: what's typed there goes to them too.
fn show_sync_follows(root: &gtk::Widget) {
    let leaves = every(root);
    let active = leaves.iter().find(|l| l.has_css_class("active")).filter(|l| syncs(root) && takes_part(l)).cloned();
    for leaf in &leaves {
        let follows = active.as_ref().is_some_and(|active| active != leaf && takes_part(leaf));
        set_class(leaf, SYNC_FOLLOWS, follows);
        spoken::name(leaf);
    }
}

/// A pane's class while it takes what's typed in the active pane of its
/// tab (see `show_sync_follows`).
const SYNC_FOLLOWS: &str = "sync-follows";

/// Whether the tab whose pane tree is `root` synchronizes input.
pub fn syncs(root: &gtk::Widget) -> bool {
    root.has_css_class(SYNC)
}

/// Whether the tab whose pane tree is `root` has a terminal whose input it
/// can synchronize.
pub fn can_sync(root: &gtk::Widget) -> bool {
    every(root).iter().any(|leaf| matches!(sharing(leaf), Some(Sharing::Can | Sharing::Away)))
}

/// The panes of the tab whose pane tree is `root` that synchronizing its
/// input leaves out, as nothing keeps the shell of their terminal.
pub fn left_unsynced(root: &gtk::Widget) -> Vec<gtk::Widget> {
    every(root).into_iter().filter(|leaf| sharing(leaf) == Some(Sharing::Cannot)).collect()
}

/// Leaves the terminal `leaf` out of synchronized input, as its chip does.
pub fn leave_unsynced(leaf: &gtk::Widget) {
    leaf.add_css_class(UNSYNCED);
    if let Some(root) = root_of(leaf) {
        show_sync(&root);
    }
}

/// Whether what's typed in the terminal the pane `leaf` shows can go to
/// others, and theirs to it. `None` when it shows no terminal.
fn sharing(leaf: &gtk::Widget) -> Option<Sharing> {
    match Kind::from_name(&leaf.widget_name())? {
        Kind::Terminal => Some(Sharing::Can),
        // In the built-in terminal, or on its list.
        Kind::Connection => crate::app::sharing(leaf).or(Some(Sharing::Can)),
        Kind::App => crate::app::sharing(leaf),
        _ => None,
    }
}

/// Why a terminal that shares what's typed in it as `sharing` says can't
/// take part in synchronized input, if it can't.
fn cannot_sync(sharing: Option<Sharing>) -> Option<String> {
    match sharing? {
        Sharing::Can => None,
        Sharing::Cannot => Some(gettext(
            "Left out of synchronized input: insulrd doesn't keep what runs here, so what's typed can't be shared.",
        )),
        Sharing::Away => Some(gettext("Left out of synchronized input until its shell is there.")),
    }
}

/// Makes what's typed in one of the tab's terminals go to all of those
/// taking part, or stops it.
pub fn set_sync(root: &gtk::Widget, on: bool) {
    set_class(root, SYNC, on);
    set_class(&pane_tree(root), SYNC, on);
    show_sync(root);
}

/// Each terminal's sync chip shows while its tab synchronizes input, and
/// what's typed in those that aren't built in is followed.
pub fn show_sync(root: &gtk::Widget) {
    let on = syncs(root);
    for leaf in every(root) {
        let sharing = sharing(&leaf);
        let takes_part = takes_part(&leaf);
        typing::share(&leaf, on && takes_part);
        if let Some(button) = header_part::<gtk::ToggleButton>(&leaf, "sync-button") {
            button.set_visible(on && sharing.is_some());
            if sharing.is_some() {
                button.set_active(takes_part);
            }
            button.set_tooltip_text(Some(&match (cannot_sync(sharing), takes_part) {
                (Some(why), _) => why,
                (None, true) => gettext(
                    "Typing here goes to the other terminals that synchronize input, and theirs comes here. Click to \
                     leave it out.",
                ),
                (None, false) if leaf.has_css_class(READ_ONLY) => gettext("Left out of synchronized input"),
                (None, false) => gettext("Left out of synchronized input. Click to add it."),
            }));
        }
    }
    show_sync_follows(root);
}

/// `show_sync` for the tab of the pane `leaf`, once the pane has settled
/// on what it shows.
pub fn sync_soon(leaf: &gtk::Widget) {
    let leaf = leaf.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(root) = leaf.upgrade().and_then(|leaf| root_of(&leaf)).filter(syncs) {
            show_sync(&root);
        }
    });
}

/// The other terminals that get what's typed in `leaf`: those taking part
/// in its tab's synchronized input, when it does too, and as `scope` says,
/// those of the other tabs that synchronize input in its workspace, or in
/// any view `same_profile` says is of its profile, in every window. Those
/// behind other panes take part as well.
pub fn synced_with(
    leaf: &gtk::Widget,
    scope: SyncScope,
    same_profile: &dyn Fn(&gtk::Widget) -> bool,
) -> Vec<gtk::Widget> {
    let Some(root) = root_of(leaf).filter(|root| syncs(root) && takes_part(leaf)) else { return Vec::new() };
    if scope == SyncScope::Tab {
        return every(&root).into_iter().filter(|l| l != leaf && takes_part(l)).collect();
    }
    let view = view_of(&root);
    let leaves: Vec<gtk::Widget> =
        LEAVES.with_borrow(|leaves| leaves.iter().filter_map(|l| l.upgrade()).map(|l| l.upcast()).collect());
    leaves
        .into_iter()
        .filter(|l| l != leaf && takes_part(l))
        .filter(|l| {
            root_of(l).is_some_and(|other| {
                syncs(&other)
                    && match scope {
                        SyncScope::Workspace => view_of(&other) == view,
                        _ => same_profile(l),
                    }
            })
        })
        .collect()
}

/// The tabs whose terminals share what's typed with those of the tab whose
/// root is `root`, as `scope` says, it among them, while it synchronizes
/// input.
pub fn synced_tabs(root: &gtk::Widget, scope: SyncScope, same_profile: &dyn Fn(&gtk::Widget) -> bool) -> usize {
    if !syncs(root) {
        return 0;
    }
    if scope == SyncScope::Tab {
        return 1;
    }
    let view = view_of(root);
    let leaves: Vec<gtk::Widget> =
        LEAVES.with_borrow(|leaves| leaves.iter().filter_map(|l| l.upgrade()).map(|l| l.upcast()).collect());
    let mut roots: Vec<gtk::Widget> = Vec::new();
    for leaf in leaves {
        let Some(other) = root_of(&leaf).filter(syncs) else { continue };
        let joins = match scope {
            SyncScope::Workspace => view_of(&other) == view,
            _ => same_profile(&leaf),
        };
        if joins && !roots.contains(&other) {
            roots.push(other);
        }
    }
    roots.len().max(1)
}

/// What a pane drag offers for a drop outside every window. GNOME Shell
/// asks for `application/x-rootwindow-drop` when a drag that offers it is
/// dropped there, as X11 desktops did for drops on the root window;
/// libadwaita's tab drags offer it to open a window for the tab.
mod root_drop {
    use std::cell::Cell;
    use std::future::Future;
    use std::pin::Pin;

    use gtk::gdk::subclass::prelude::*;
    use gtk::{gdk, gio, glib};

    pub const FORMAT: &str = "application/x-rootwindow-drop";

    #[derive(Default)]
    pub struct RootDrop {
        /// A drop outside every window asked for it.
        pub asked: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RootDrop {
        const NAME: &'static str = "InsulrRootDrop";
        type Type = super::RootDrop;
        type ParentType = gdk::ContentProvider;
    }

    impl ObjectImpl for RootDrop {}

    impl ContentProviderImpl for RootDrop {
        fn formats(&self) -> gdk::ContentFormats {
            gdk::ContentFormats::new(&[FORMAT])
        }

        fn write_mime_type_future(
            &self,
            _mime_type: &str,
            _stream: &gio::OutputStream,
            _io_priority: glib::Priority,
        ) -> Pin<Box<dyn Future<Output = Result<(), glib::Error>> + 'static>> {
            self.asked.set(true);
            Box::pin(std::future::ready(Ok(())))
        }
    }
}

glib::wrapper! {
    pub struct RootDrop(ObjectSubclass<root_drop::RootDrop>) @extends gdk::ContentProvider;
}

impl RootDrop {
    fn new() -> RootDrop {
        glib::Object::new()
    }

    /// Whether a drop outside every window asked for it.
    fn asked(&self) -> bool {
        use gtk::subclass::prelude::ObjectSubclassIsExt;
        self.imp().asked.get()
    }
}

/// The pane a drag of a pane's header or tab carries.
pub fn dragged(value: &glib::Value) -> Option<gtk::Widget> {
    let dragged = value.get::<glib::BoxedAnyObject>().ok()?;
    let leaf = dragged.try_borrow::<Carried>().ok()?.pane.upgrade()?;
    Some(leaf.upcast())
}

/// Whether that drag takes the pane's whole stack along, as a header's
/// does and a tab's doesn't.
pub fn drags_stack(value: &glib::Value) -> bool {
    let dragged = value.get::<glib::BoxedAnyObject>().ok();
    dragged.is_some_and(|dragged| dragged.try_borrow::<Carried>().is_ok_and(|carried| carried.stack))
}

/// Calls `f` with a divider's new position once the user has dragged it,
/// rather than on every layout change that also moves it.
pub fn on_divider_dragged(paned: &gtk::Paned, f: impl Fn(i32) + 'static) {
    let start: Cell<Option<i32>> = Cell::new(None);
    // On the paned itself: presses on the divider never reach a child.
    let events = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    events.connect_event(move |events, event| {
        let Some(paned) = events.widget().and_downcast::<gtk::Paned>() else { return glib::Propagation::Proceed };
        match event.event_type() {
            // One in a pane passes here too, and the divider can move while
            // it's held as another pane opens.
            gdk::EventType::ButtonPress => {
                let pressed = event_point(paned.upcast_ref(), event).is_some_and(|(x, y)| on_divider(&paned, x, y));
                start.set(pressed.then(|| paned.position()));
            }
            // GTK takes a touch from further off.
            gdk::EventType::TouchBegin => start.set(Some(paned.position())),
            gdk::EventType::ButtonRelease | gdk::EventType::TouchEnd
                if start.take().is_some_and(|was| was != paned.position()) =>
            {
                f(paned.position())
            }
            _ => {}
        }
        glib::Propagation::Proceed
    });
    paned.add_controller(events);
}

/// Whether keyboard focus is in `widget` or below it.
fn focus_within(widget: &gtk::Widget) -> bool {
    widget.root().and_then(|r| r.focus()).is_some_and(|f| &f == widget || f.is_ancestor(widget))
}

/// Takes the keyboard focus from what's under `w`, before it's taken out
/// of what holds it. Taken out with the focus, it stays the window's
/// focus widget while the dividers above where it was go on pointing its
/// way, and GTK warns of the first of those to go ("Error finding last
/// focus widget of GtkPaned"). Whoever moves it gives the focus back.
fn unfocus(w: &gtk::Widget) {
    if focus_within(w)
        && let Some(window) = w.root().and_downcast::<gtk::Window>()
    {
        gtk::prelude::GtkWindowExt::set_focus(&window, gtk::Widget::NONE);
    }
}

/// Whether `x`, `y` of `handle`, a pane's header or its tab, is on one of
/// its buttons, or on a tab in a header, which drags its own pane.
fn on_button(handle: &gtk::Widget, x: f64, y: f64) -> bool {
    std::iter::successors(handle.pick(x, y, gtk::PickFlags::DEFAULT), |w| w.parent())
        .take_while(|w| w != handle)
        .any(|w| w.is::<gtk::Button>() || w.is::<gtk::MenuButton>() || w.has_css_class(stack::TAB))
}

/// Translates a point in the leaf's coordinates into `overlay`'s.
fn leaf_point_in(overlay: &gtk::Overlay, x: f64, y: f64) -> Option<(f64, f64)> {
    let leaf = overlay.parent()?;
    let point = leaf.compute_point(overlay, &graphene::Point::new(x as f32, y as f32))?;
    Some((point.x() as f64, point.y() as f64))
}

/// Where a dragged pane lands relative to the pane under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Edge(Direction),
    /// Swap the two panes.
    Center,
    /// Stack on the pane, in front of it: a drop on its header.
    Stack,
}

impl Zone {
    const ALL: [Zone; 6] = [
        Zone::Edge(Direction::Left),
        Zone::Edge(Direction::Right),
        Zone::Edge(Direction::Up),
        Zone::Edge(Direction::Down),
        Zone::Center,
        Zone::Stack,
    ];

    fn name(self) -> &'static str {
        match self {
            Zone::Edge(dir) => dir.name(),
            Zone::Center => "center",
            Zone::Stack => "stack",
        }
    }

    /// The part of a pane `w` by `h` it covers: the half on its side, the
    /// middle, or all of it.
    fn rect(self, w: f64, h: f64) -> (f64, f64, f64, f64) {
        match self {
            Zone::Edge(Direction::Left) => (0.0, 0.0, w / 2.0, h),
            Zone::Edge(Direction::Right) => (w / 2.0, 0.0, w / 2.0, h),
            Zone::Edge(Direction::Up) => (0.0, 0.0, w, h / 2.0),
            Zone::Edge(Direction::Down) => (0.0, h / 2.0, w, h / 2.0),
            Zone::Center => (w / 4.0, h / 4.0, w / 2.0, h / 2.0),
            Zone::Stack => (0.0, 0.0, w, h),
        }
    }
}

/// Where an arrow key moves a keyboard move's drop zone, as the pointer
/// would go: from the middle to the edge that way, and from the opposite
/// edge back to the middle. `None` past that edge, which goes on to the
/// next pane that way.
pub fn next_zone(zone: Zone, dir: Direction) -> Option<Zone> {
    match zone {
        Zone::Edge(edge) if edge == dir => None,
        Zone::Edge(edge) if edge == dir.opposite() => Some(Zone::Center),
        _ => Some(Zone::Edge(dir)),
    }
}

/// Marks the pane a keyboard move picked up.
pub fn set_moving(leaf: &gtk::Widget, on: bool) {
    if on {
        leaf.add_css_class(MOVING);
    } else {
        leaf.remove_css_class(MOVING);
    }
}

/// The middle half (both axes) swaps; elsewhere the nearest edge wins.
pub fn zone_at(x: f64, y: f64, w: f64, h: f64) -> Zone {
    if w <= 0.0 || h <= 0.0 {
        return Zone::Center;
    }
    let (fx, fy) = (x / w, y / h);
    if (0.25..=0.75).contains(&fx) && (0.25..=0.75).contains(&fy) {
        return Zone::Center;
    }
    let edges = [(fx, Direction::Left), (1.0 - fx, Direction::Right), (fy, Direction::Up), (1.0 - fy, Direction::Down)];
    let nearest = edges.iter().min_by(|a, b| a.0.total_cmp(&b.0)).expect("four edges");
    Zone::Edge(nearest.1)
}

/// Moves `dragged` next to `target`, which may be in another tab, swaps
/// it with `target` for the center, or stacks it on `target` for its
/// header. The others of its stack stay where they are. Returns whether
/// anything moved; a tab left without panes is for the caller to close.
pub fn move_leaf(dragged: &gtk::Widget, target: &gtk::Widget, zone: Zone) -> bool {
    put(dragged, target, zone, None, false)
}

/// Moves `dragged` as `move_leaf` does, with the others of its stack: the
/// stack goes next to `target`, swaps places with `target`'s, or its panes
/// join `target`'s.
pub fn move_stack(dragged: &gtk::Widget, target: &gtk::Widget, zone: Zone) -> bool {
    put(dragged, target, zone, None, true)
}

/// Moves `dragged` as `move_leaf` does, or with `whole` as `move_stack`
/// does. Given `among`, what's stacked on `target` goes there among its
/// stack's tabs, and a pane of that stack already moves its tab there.
fn put(dragged: &gtk::Widget, target: &gtk::Widget, zone: Zone, among: Option<tabtree::Drop>, whole: bool) -> bool {
    let (Some(from), Some(to)) = (root_of(dragged), root_of(target)) else { return false };
    // The stack an arrangement made of its panes isn't one to move whole.
    let whole = whole && !arrange::in_own_stack(dragged);
    // Out of a stack someone made, in an arranged tab, it has a place of
    // its own beside the stack's: the tab stays arranged.
    if let Some(before) = leaves_stack(dragged, target, zone, whole) {
        if !arrange::unstack(&to, dragged, before) {
            return false;
        }
        focus(dragged);
        crate::glide::lift(dragged);
        renumber_soon(&to);
        return true;
    }
    // An arrangement has no other way to put a pane on a side of another:
    // the tab it goes to is laid out by hand from here.
    let held = matches!(zone, Zone::Edge(_)).then(|| arrange::suspend(&to)).flatten();
    // In no stack, the pane is all there is to move.
    let moved = match whole && stacked(dragged).len() > 1 {
        true => put_stack(dragged, target, zone, among, from == to),
        false => put_pane(dragged, target, zone, among, from == to),
    };
    if !moved {
        if let Some(how) = held {
            arrange::resume(&to, how);
        }
        return false;
    }
    if let Some(how) = held {
        arrange::overruled(&to, how);
    }
    crate::glide::lift(dragged);
    // An arranged tab takes its order from where its panes are now.
    arrange::adopt(&from);
    if from != to {
        arrange::adopt(&to);
    }
    // A pane maximized in the tab it left had hidden the others there.
    if from != to {
        restore(&from);
        mark_active(dragged);
    }
    renumber_soon(&from);
    renumber_soon(&to);
    true
}

/// Whether putting `dragged` on `zone` of `target` takes it out of a stack
/// someone made in an arranged tab, to a place of its own beside the
/// stack's: `Some` then, of whether that's before the stack.
fn leaves_stack(dragged: &gtk::Widget, target: &gtk::Widget, zone: Zone, whole: bool) -> Option<bool> {
    let Zone::Edge(dir) = zone else { return None };
    let together = dragged == target || stacked(target).contains(dragged);
    let arranged = root_of(dragged).is_some_and(|root| arrange::places(&root));
    let made = stacked(dragged).len() > 1 && !arrange::in_own_stack(dragged);
    (!whole && together && arranged && made).then_some(matches!(dir, Direction::Left | Direction::Up))
}

/// Whether putting `dragged` on `zone` of `target`, with `whole` with the
/// others of its stack, leaves `target`'s tab laid out by hand where an
/// arrangement placed its panes.
pub fn turns_manual(dragged: &gtk::Widget, target: &gtk::Widget, zone: Zone, whole: bool) -> bool {
    let whole = whole && !arrange::in_own_stack(dragged);
    matches!(zone, Zone::Edge(_))
        && root_of(target).is_some_and(|root| arrange::places(&root))
        && leaves_stack(dragged, target, zone, whole).is_none()
}

/// Whether `leaf`, with the others of its stack, can leave the panes it
/// shares a column with for a column of its own beside them toward `dir`,
/// or moving up or down, a row of its own (see `move_out`).
pub fn can_move_out(leaf: &gtk::Widget, dir: Direction) -> bool {
    !root_of(leaf).is_some_and(|root| arrange::places(&root)) && beside_out(&place_of(leaf), dir).is_some()
}

/// Moves `leaf`, with the others of its stack, out of the column it shares
/// with other panes to a column of its own beside them toward `dir`, or
/// moving up or down, out of its row. In a tab that scrolls sideways, that
/// column is one of the tab's. Returns whether it moved.
pub fn move_out(leaf: &gtk::Widget, dir: Direction) -> bool {
    if root_of(leaf).is_some_and(|root| arrange::places(&root)) {
        return false;
    }
    let place = place_of(leaf);
    let Some(beside) = beside_out(&place, dir) else { return false };
    let size = extent_without(&beside, &place, dir);
    if !detach(&place) {
        return false;
    }
    split_sized(&beside, &place, dir, size);
    focus(leaf);
    true
}

/// What `place` goes beside to leave the panes it shares a column with,
/// toward `dir`: the rest of them, as they are once it's out. `None` when
/// it has the column to itself, or has panes beyond it that way.
fn beside_out(place: &gtk::Widget, dir: Direction) -> Option<gtk::Widget> {
    let grows = matches!(dir, Direction::Right | Direction::Down);
    let mut w = place.clone();
    while let Some(paned) = w.parent().and_downcast::<gtk::Paned>() {
        let first = paned.start_child().as_ref() == Some(&w);
        if paned.orientation() != orientation_of(dir) {
            // Its own split goes as it leaves, the other side taking its
            // place.
            if w == *place {
                return if first { paned.end_child() } else { paned.start_child() };
            }
            return Some(paned.upcast());
        }
        if first == grows {
            return None;
        }
        w = paned.upcast();
    }
    None
}

/// Whether moving `paned`'s divider leaves its tab laid out by hand where
/// an arrangement placed its panes: all but the main pane's do.
pub fn divider_turns_manual(paned: &gtk::Paned) -> bool {
    root_of(paned.upcast_ref()).is_some_and(|root| arrange::places(&root) && !arrange::is_main_divider(&root, paned))
}

/// Moves the pane `dragged` alone, for `put`, within one tab with
/// `same_tab`.
fn put_pane(
    dragged: &gtk::Widget,
    target: &gtk::Widget,
    zone: Zone,
    among: Option<tabtree::Drop>,
    same_tab: bool,
) -> bool {
    let together = dragged == target || stacked(target).contains(dragged);
    match zone {
        // Two panes of one stack have nothing to swap.
        Zone::Center if together => return false,
        Zone::Center => {
            let placeholder = gtk::Box::new(gtk::Orientation::Vertical, 0);
            replace(dragged, placeholder.upcast_ref());
            replace(target, dragged);
            replace(placeholder.upcast_ref(), target);
            focus(dragged);
        }
        Zone::Stack if together => {
            let Some(at) = among else { return false };
            stack::move_to(dragged, at);
            focus(dragged);
        }
        Zone::Stack => {
            if !detach(dragged) && (same_tab || !take_out(dragged)) {
                return false;
            }
            stack::add(target, dragged, among.map_or(Among::Beside, Among::Dropped), true);
            focus(dragged);
        }
        Zone::Edge(dir) => {
            // Out of its own stack, it goes beside the pane that comes
            // forward there.
            let other = stacked(dragged).into_iter().find(|pane| pane != dragged);
            let beside = if dragged == target { other.clone() } else { Some(target.clone()) };
            let Some(beside) = beside else { return false };
            let size = extent_without(&place_of(&beside), dragged, dir);
            // A tab's only pane can only move to another tab.
            if !detach(dragged) && (same_tab || !take_out(dragged)) {
                return false;
            }
            let beside = if dragged == target { other.map_or(beside, |other| front_of(&other)) } else { beside };
            split_sized(&beside, dragged, dir, size);
        }
    }
    true
}

/// Moves the stack `dragged` is in, for `put`, within one tab with
/// `same_tab`.
fn put_stack(
    dragged: &gtk::Widget,
    target: &gtk::Widget,
    zone: Zone,
    among: Option<tabtree::Drop>,
    same_tab: bool,
) -> bool {
    let panes = stacked(dragged);
    // A stack has nowhere to go on itself.
    if panes.contains(target) {
        return false;
    }
    let place = place_of(dragged);
    match zone {
        Zone::Center => {
            let other = place_of(target);
            let placeholder = gtk::Box::new(gtk::Orientation::Vertical, 0);
            replace(&place, placeholder.upcast_ref());
            replace(&other, &place);
            replace(placeholder.upcast_ref(), &other);
        }
        Zone::Stack => {
            // Its panes join the others there in their order: the first
            // where it's dropped, else beside `target`'s tab, and each of
            // the rest beside the one before it.
            let mut after = target.clone();
            for (i, pane) in panes.iter().enumerate() {
                if !detach(pane) && (same_tab || !take_out(pane)) {
                    return i > 0;
                }
                let at = match among {
                    Some(drop) if i == 0 => Among::Dropped(drop),
                    _ => Among::Beside,
                };
                stack::add(&after, pane, at, false);
                after = pane.clone();
            }
        }
        Zone::Edge(dir) => {
            let size = extent_without(&place_of(target), &place, dir);
            if !detach(&place) && (same_tab || !take_out(&place)) {
                return false;
            }
            split_sized(target, &place, dir, size);
        }
    }
    focus(dragged);
    true
}

/// Takes a tab's only pane out of it, leaving the tab empty.
pub fn take_out(leaf: &gtk::Widget) -> bool {
    if leaf.parent().is_some_and(|p| p.is::<Strip>()) {
        unfocus(leaf);
        leaf.unparent();
        return true;
    }
    match leaf.parent().and_downcast::<gtk::Box>().filter(|root| root.has_css_class(ROOT_CLASS)) {
        Some(root) => {
            unfocus(leaf);
            root.remove(leaf);
            true
        }
        None => false,
    }
}

/// Takes a leaf out of the tree, letting its sibling take the space.
/// Returns false when it's the tab's only pane.
fn detach(leaf: &gtk::Widget) -> bool {
    // One pane of a stack, which the others stay in.
    if stack::take(leaf) {
        return true;
    }
    // A column of a scrolling tab, while it has others.
    if let Some(strip) = leaf.parent().and_downcast::<Strip>() {
        if strip::children(strip.upcast_ref()).len() < 2 {
            return false;
        }
        unfocus(leaf);
        leaf.unparent();
        return true;
    }
    let Some(paned) = leaf.parent().and_downcast::<gtk::Paned>() else { return false };
    let sibling = if paned.start_child().as_ref() == Some(leaf) { paned.end_child() } else { paned.start_child() };
    let Some(sibling) = sibling else { return false };
    // Whichever of the two has the focus: both leave the divider.
    unfocus(paned.upcast_ref());
    paned.set_start_child(gtk::Widget::NONE);
    paned.set_end_child(gtk::Widget::NONE);
    replace(paned.upcast_ref(), &sibling);
    true
}

fn header_of(leaf: &gtk::Widget) -> Option<gtk::Widget> {
    HEADER.get(leaf).and_then(|kept| kept.upgrade()).map(|h| h.upcast())
}

/// What holds what `leaf` shows, under its header or with its header over
/// it.
pub fn content_of(leaf: &gtk::Widget) -> Option<gtk::Overlay> {
    CONTENT.get(leaf).and_then(|kept| kept.upgrade())
}

/// When a window's pane headers show, and how its stacks of panes have
/// their tabs (see `set_headers`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Headers {
    pub shown: PaneHeaders,
    /// While only the focused pane's header shows, the other panes keep
    /// room for theirs, blank.
    pub keep_room: bool,
    /// Kinds of pane whose headers show only at the top edge.
    pub off: Vec<Kind>,
    /// Where a stack starts with its panes' tabs: in the header of the one
    /// in front, where its title is, or down a side. Each stack then has
    /// them where its button puts them.
    pub tabs: StackTabs,
    /// How wide they're listed down a side, in pixels; 0 for the default.
    pub tabs_width: i32,
}

impl Headers {
    pub fn of(layout: &Layout) -> Headers {
        Headers {
            shown: layout.pane_headers,
            keep_room: layout.pane_headers_keep_room,
            off: layout.pane_headers_off.iter().filter_map(|k| Kind::from_name(k)).collect(),
            tabs: layout.stack_tabs,
            tabs_width: layout.stack_tabs_width,
        }
    }
}

/// Where a pane's header is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderAt {
    /// Above what the pane shows.
    Above,
    /// Above it with nothing in it, keeping its room.
    Blank,
    /// Over the top of it.
    Over,
    Hidden,
}

thread_local! {
    /// Every pane made, for `set_headers` to reach those of a window.
    static LEAVES: RefCell<Vec<glib::WeakRef<gtk::Box>>> = RefCell::default();
}

/// Has the panes in `window` show their headers as `headers` says, with
/// the tabs of its stacks as wide as it says where they're down a side. A pane that moves to another window takes on that
/// window's.
pub fn set_headers(window: &impl IsA<gtk::Window>, headers: Headers) {
    let window = window.upcast_ref::<gtk::Window>();
    HEADERS.set(window, headers);
    let leaves: Vec<gtk::Box> = LEAVES.with_borrow(|leaves| leaves.iter().filter_map(|l| l.upgrade()).collect());
    for leaf in leaves.iter().filter(|l| l.root().and_downcast_ref::<gtk::Window>() == Some(window)) {
        show_header(leaf.upcast_ref());
    }
    stack::refresh_window(window);
}

/// Has moving the pointer into one of `window`'s panes give it the focus,
/// or stops.
pub fn set_focus_follows_mouse(window: &impl IsA<gtk::Window>, on: bool) {
    FOLLOWS_MOUSE.set(window.upcast_ref::<gtk::Window>(), on);
}

/// Has `window`'s Manual tabs give their panes even shares again as one
/// opens or closes, as `even` says (see `even_out_soon`).
pub fn set_even_panes(window: &impl IsA<gtk::Window>, even: EvenPanes) {
    EVEN_PANES.set(window.upcast_ref::<gtk::Window>(), even);
}

fn even_panes_of(w: &gtk::Widget) -> EvenPanes {
    w.root().and_then(|root| EVEN_PANES.get(&root)).unwrap_or_default()
}

/// How the window `w` is in has its panes' headers and tabs.
fn headers_of(w: &gtk::Widget) -> Headers {
    w.root().and_then(|root| HEADERS.get(&root)).unwrap_or_default()
}

/// Where `leaf`'s header goes while the pointer isn't bringing it: above
/// the pane, else blank or hidden, to show only at the pane's top edge.
fn header_place(leaf: &gtk::Widget) -> HeaderAt {
    let headers = headers_of(leaf);
    if leaf.has_css_class(HEADER_HIDDEN) || kind_of(leaf).is_some_and(|kind| headers.off.contains(&kind)) {
        return HeaderAt::Hidden;
    }
    match headers.shown {
        PaneHeaders::Always => HeaderAt::Above,
        PaneHeaders::Focused if leaf.has_css_class("active") => HeaderAt::Above,
        PaneHeaders::Focused if headers.keep_room => HeaderAt::Blank,
        PaneHeaders::Focused | PaneHeaders::TopEdge => HeaderAt::Hidden,
    }
}

/// Puts `leaf`'s header where it goes now: above the pane, blank there,
/// over it, or out of sight. One the pointer brings shows in its room
/// while it has one, else over the pane.
fn show_header(leaf: &gtk::Widget) {
    let (Some(header), Some(content), Some(pane)) =
        (header_of(leaf), content_of(leaf), leaf.downcast_ref::<gtk::Box>())
    else {
        return;
    };
    let at = match header_place(leaf) {
        HeaderAt::Blank if leaf.has_css_class(HEADER_PEEK) => HeaderAt::Above,
        HeaderAt::Hidden if leaf.has_css_class(HEADER_PEEK) => HeaderAt::Over,
        at => at,
    };
    let over = header.parent().as_ref() == Some(content.upcast_ref());
    if matches!(at, HeaderAt::Above | HeaderAt::Blank) && over {
        content.remove_overlay(&header);
        pane.prepend(&header);
    } else if at == HeaderAt::Over && !over {
        pane.remove(&header);
        content.add_overlay(&header);
    }
    header.set_visible(at != HeaderAt::Hidden);
    set_class(&header, HEADER_OVER, at == HeaderAt::Over);
    // A blank one still takes the pointer, to move the pane by, but
    // nothing unseen in it does.
    let blank = at == HeaderAt::Blank;
    set_class(&header, HEADER_BLANK, blank);
    for part in std::iter::successors(header.first_child(), |p| p.next_sibling()) {
        part.set_can_target(!blank);
    }
}

/// Hides the pane's header, leaving it to show at the pane's top edge, or
/// shows it again.
pub fn toggle_header(leaf: &gtk::Widget) {
    let hidden = !leaf.has_css_class(HEADER_HIDDEN);
    set_class(leaf, HEADER_HIDDEN, hidden);
    if let Some(actions) = ACTIONS.get(leaf)
        && let Some(action) = actions.lookup_action("hide-header").and_downcast::<gio::SimpleAction>()
    {
        action.set_state(&hidden.to_variant());
    }
    show_header(leaf);
}

/// How near the top of a pane the pointer shows a header that's hidden.
const TOP_EDGE: f64 = 24.0;
/// How long the pointer stays there before it shows, and away before it
/// goes again.
const PEEK_AFTER: std::time::Duration = std::time::Duration::from_millis(50);
const UNPEEK_AFTER: std::time::Duration = std::time::Duration::from_millis(400);

/// Where the pointer is in a pane, for showing its hidden header.
#[derive(Default)]
struct Peek {
    /// How far down the pane it is, while it's in it.
    at: Cell<Option<f64>>,
    /// Showing or hiding the header, once the pointer has stayed or gone.
    wait: RefCell<Option<glib::SourceId>>,
}

fn peek_of(leaf: &gtk::Widget) -> Option<Rc<Peek>> {
    PEEK.get(leaf)
}

/// Whether `leaf`'s hidden header is to show over it: while the pointer is
/// at its top edge or over the header, or a popover is open at the header.
fn wants_peek(leaf: &gtk::Widget, peek: &Peek) -> bool {
    let Some(header) = header_of(leaf) else { return false };
    if popover_at_header(leaf) {
        return true;
    }
    let reach = if leaf.has_css_class(HEADER_PEEK) { f64::from(header.height()) + TOP_EDGE } else { TOP_EDGE };
    peek.at.get().is_some_and(|y| y <= reach)
}

/// Follows the pointer in `leaf`, showing its hidden header when it stays
/// at the top edge and hiding it once it has gone.
fn follow_pointer(leaf: &gtk::Widget) {
    let Some(peek) = peek_of(leaf) else { return };
    let peeking = leaf.has_css_class(HEADER_PEEK);
    if header_place(leaf) == HeaderAt::Above && !peeking {
        return;
    }
    if wants_peek(leaf, &peek) == peeking {
        if let Some(wait) = peek.wait.take() {
            wait.remove();
        }
    } else if peek.wait.borrow().is_none() {
        peek_soon(leaf, if peeking { UNPEEK_AFTER } else { PEEK_AFTER });
    }
}

/// Shows or hides `leaf`'s hidden header in `after`, as `wants_peek` says
/// then. While one of its popovers is open, it looks again later.
fn peek_soon(leaf: &gtk::Widget, after: std::time::Duration) {
    let Some(peek) = peek_of(leaf) else { return };
    let weak = leaf.downgrade();
    let id = glib::timeout_add_local_once(after, move || {
        let Some(leaf) = weak.upgrade() else { return };
        let Some(peek) = peek_of(&leaf) else { return };
        peek.wait.take();
        let wants = wants_peek(&leaf, &peek);
        set_class(&leaf, HEADER_PEEK, wants);
        show_header(&leaf);
        if popover_at_header(&leaf) {
            peek_soon(&leaf, UNPEEK_AFTER);
        }
    });
    if let Some(old) = peek.wait.replace(Some(id)) {
        old.remove();
    }
}

/// Shows `leaf`'s header for now if it's hidden or blank, as for a popover
/// under its title. It goes again once the pointer is away and the
/// popover has closed.
pub fn peek_header(leaf: &gtk::Widget) -> bool {
    if header_place(leaf) == HeaderAt::Above || leaf.has_css_class(HEADER_PEEK) {
        return false;
    }
    leaf.add_css_class(HEADER_PEEK);
    show_header(leaf);
    peek_soon(leaf, UNPEEK_AFTER);
    true
}

/// Opens `leaf`'s ⋮ menu, as its button does. A header that's hidden or
/// blank shows meanwhile, once it's in place to point at.
pub fn open_menu(leaf: &gtk::Widget) -> bool {
    let Some(button) = header_part::<gtk::MenuButton>(leaf, "pane-menu") else { return false };
    if peek_header(leaf) {
        let button = button.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || {
            if let Some(button) = button.upgrade() {
                button.popup();
            }
        });
    } else {
        button.popup();
    }
    true
}

/// Whether a popover of `leaf`'s header is open, or one that points at the
/// header from the pane itself, as the one that renames it does.
fn popover_at_header(leaf: &gtk::Widget) -> bool {
    header_of(leaf).is_some_and(|header| popover_open(&header))
        || std::iter::successors(leaf.first_child(), |c| c.next_sibling())
            .any(|c| c.is::<gtk::Popover>() && c.is_visible())
}

/// Whether a popover of `widget`, or of something in it, is open.
fn popover_open(widget: &gtk::Widget) -> bool {
    (widget.is::<gtk::Popover>() && widget.is_visible())
        || std::iter::successors(widget.first_child(), |c| c.next_sibling()).any(|c| popover_open(&c))
}

/// With the window's focus following the pointer, the pointer moving in
/// `leaf` gives it the focus: not while a button is held, as when
/// selecting, nor from a popover, which would close.
fn focus_with_pointer(leaf: &gtk::Widget, state: gdk::ModifierType) {
    let Some(window) = leaf.root().and_downcast::<gtk::Window>() else { return };
    let on = FOLLOWS_MOUSE.get(&window).unwrap_or(false);
    if !on || !window.is_active() || button_held(state) || focus_within(leaf) {
        return;
    }
    if gtk::prelude::GtkWindowExt::focus(&window).is_some_and(|f| f.ancestor(gtk::Popover::static_type()).is_some()) {
        return;
    }
    focus(leaf);
}

/// Whether a mouse button is held, as while selecting or dragging.
pub fn button_held(state: gdk::ModifierType) -> bool {
    state
        .intersects(gdk::ModifierType::BUTTON1_MASK | gdk::ModifierType::BUTTON2_MASK | gdk::ModifierType::BUTTON3_MASK)
}

/// Shows or hides the pane's tool with CSS class `class`, such as a
/// terminal's lock while it takes no input.
pub fn show_tool(leaf: &gtk::Widget, class: &str, shown: bool) {
    if let Some(chips) = header_part::<gtk::Box>(leaf, CHIPS)
        && let Some(chip) = part_in::<gtk::Widget>(chips.upcast_ref(), class, true)
    {
        chip.set_visible(shown);
    }
    let Some(tools) = header_part::<gtk::Box>(leaf, "pane-tools") else { return };
    for tool in std::iter::successors(tools.first_child(), |t| t.next_sibling()).filter(|t| t.has_css_class(class)) {
        tool.set_visible(shown);
    }
}

/// Whether `w`, in `leaf`, is with the program the pane shows: not on the
/// pane's header, nor on an application pane's launcher.
pub fn in_program(leaf: &gtk::Widget, w: &gtk::Widget) -> bool {
    if header_of(leaf).is_some_and(|header| w == &header || w.is_ancestor(&header)) {
        return false;
    }
    find::<insulr_compositor::AppView>(leaf).is_none()
        || w.ancestor(insulr_compositor::AppView::static_type()).is_some()
}

fn header_part<T: IsA<gtk::Widget>>(leaf: &gtk::Widget, class: &str) -> Option<T> {
    part_in(&header_of(leaf)?, class, false)
}

/// The child of `parent` with the CSS class `class`, or one in what shows
/// a header's buttons only at times; with `deep`, any widget in it.
fn part_in<T: IsA<gtk::Widget>>(parent: &gtk::Widget, class: &str, deep: bool) -> Option<T> {
    let mut child = parent.first_child();
    while let Some(c) = child {
        if c.has_css_class(class) {
            return c.downcast().ok();
        }
        if (deep || c.has_css_class(CONTROLS) || c.has_css_class(CHIPS))
            && let Some(found) = part_in(&c, class, true)
        {
            return Some(found);
        }
        child = c.next_sibling();
    }
    None
}

/// A part of `leaf`'s header by its CSS class, for the tour to point at:
/// the header itself (`pane-header`), the pane's number (`pane-number`) or
/// its split button (`pane-split`).
pub fn header_mark(leaf: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    let header = header_of(leaf)?;
    if header.has_css_class(class) { Some(header) } else { header_part(leaf, class) }
}

/// Where `leaf`'s header names it, for a popover to point at: its title,
/// or while the header lists the panes of its stack, its tab there.
pub fn title_mark(leaf: &gtk::Widget) -> Option<gtk::Widget> {
    let title = header_part::<gtk::Widget>(leaf, "pane-title")?;
    if title.is_visible() {
        return Some(title);
    }
    stack::header_tab(leaf).or_else(|| header_of(leaf))
}

/// The pane's choice of color, which its menu marks.
fn color_action(leaf: &gtk::Widget) -> Option<gio::SimpleAction> {
    ACTIONS.get(leaf)?.lookup_action("color").and_downcast()
}

/// Adds `action` to the pane's own, which its header's menu uses.
fn add_action(leaf: &gtk::Widget, action: &impl IsA<gio::Action>) {
    if let Some(actions) = ACTIONS.get(leaf) {
        actions.add_action(action);
    }
}

/// Adds the choice of whether the pane keeps its fullscreen pages or
/// windows, or they fill the screen. The action's state is on while the
/// pane keeps them. It starts as the profile's preferences say, and the
/// last choice becomes their default for new panes.
pub fn add_fullscreen_choice(
    leaf: &gtk::Widget,
    settings: &Rc<RefCell<Settings>>,
    toast: Rc<dyn Fn(&str)>,
) -> gio::SimpleAction {
    let in_pane = settings.borrow().fullscreen_in_pane;
    let action = gio::SimpleAction::new_stateful("fullscreen-in-pane", None, &in_pane.to_variant());
    let settings = settings.clone();
    action.connect_activate(move |action, _| {
        let in_pane = !action.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
        action.set_state(&in_pane.to_variant());
        let mut settings = settings.borrow_mut();
        settings.fullscreen_in_pane = in_pane;
        if let Err(e) = settings.save() {
            drop(settings);
            toast(&e);
        }
    });
    add_action(leaf, &action);
    action
}

/// Adds pane-specific items to the top of the header's pane menu.
pub fn add_menu_section(leaf: &gtk::Widget, section: &gio::Menu) {
    let mut sections = SECTIONS.take(leaf).unwrap_or_default();
    sections.push(section.clone());
    SECTIONS.set(leaf, sections);
}

/// Adds `section` to the top of the header's pane menu's Move, for what
/// else of the pane moves, such as a program's window. Shown with items.
pub fn add_move_section(leaf: &gtk::Widget, section: &gio::Menu) {
    let mut sections = MOVES.take(leaf).unwrap_or_default();
    sections.push(section.clone());
    MOVES.set(leaf, sections);
}

/// Has `fill` called each time the header's pane menu opens, before it's
/// made, such as to fill a section `add_menu_section` added.
pub fn on_menu_opening(leaf: &gtk::Widget, fill: impl Fn() + 'static) {
    let fill: Rc<dyn Fn()> = Rc::new(fill);
    let mut fills = MENU_OPENING.take(leaf).unwrap_or_default();
    fills.push(fill);
    MENU_OPENING.set(leaf, fills);
}

/// The part of `leaf`'s header with the CSS class `class`: the header
/// itself (`pane-header`), its mark (`pane-mark`), what its agent said
/// (`pane-said`) or how long that has waited (`pane-age`).
pub fn header_widget<T: IsA<gtk::Widget>>(leaf: &gtk::Widget, class: &str) -> Option<T> {
    let header = header_of(leaf)?;
    if header.has_css_class(class) {
        return header.downcast().ok();
    }
    part_in(&header, class, true)
}

/// Whether `widget` is in a pane's header.
pub fn in_header(widget: &gtk::Widget) -> bool {
    std::iter::successors(widget.parent(), |up| up.parent()).any(|up| up.has_css_class("pane-header"))
}

/// Whether `leaf`'s header lists the panes of its stack as tabs, which
/// show each one's state in place of the header.
pub fn tabs_in_header(leaf: &gtk::Widget) -> bool {
    header_of(leaf).is_some_and(|header| header.has_css_class(stack::WITH_TABS))
}

/// On a pane: what its agent said shows in its header, in place of where
/// it runs.
const SAYING: Key<bool> = Key::new("insulr-saying");

/// Has `leaf`'s header show what its agent said in place of where it runs,
/// or where it runs again.
pub fn set_saying(leaf: &gtk::Widget, on: bool) {
    SAYING.set(leaf, on);
    show_subtitle(leaf);
}

/// Whether the pane whose header has `part` shows what its agent said in
/// place of where it runs.
pub(super) fn is_saying(part: &gtk::Widget) -> bool {
    leaf_of(part).is_some_and(|leaf| SAYING.get(&leaf).unwrap_or(false))
}

/// Shows where what runs in `leaf` runs, after its title, unless the title
/// is hidden or its agent's words are there instead.
fn show_subtitle(leaf: &gtk::Widget) {
    let saying = SAYING.get(leaf).unwrap_or(false);
    let title = header_part::<gtk::Widget>(leaf, "pane-title");
    if let Some(subtitle) = header_part::<gtk::Widget>(leaf, "pane-subtitle") {
        subtitle.set_visible(title.is_some_and(|title| title.is_visible()) && !saying);
    }
}

/// Shows on the panes of the tab whose root is `root` the states of those
/// out of sight: on the tabs of stacks, and on the pill of a maximized
/// pane.
pub fn show_hidden_cues(root: &gtk::Widget) {
    let mut holders: Vec<gtk::Widget> = Vec::new();
    for leaf in every(root) {
        if let Some(holder) = stack::holder_of(&leaf).filter(|h| !holders.contains(h)) {
            holders.push(holder);
        }
    }
    for holder in &holders {
        stack::refresh(holder);
    }
    if root.has_css_class(MAXIMIZED) {
        mark_maximized(root);
    }
}

/// Adds a pane-specific widget to the header, before what its processes
/// use.
pub fn add_tool(leaf: &gtk::Widget, tool: &impl IsA<gtk::Widget>) {
    if let Some(tools) = header_part::<gtk::Box>(leaf, "pane-tools") {
        tools.append(tool);
    }
}

/// Adds a pane-specific button to those acting on the pane, before the
/// split menu, which show only while the pane has the focus or the pointer
/// is on its header (see `new_leaf`), or its menu is open.
pub fn add_control(leaf: &gtk::Widget, control: &impl IsA<gtk::Widget>) {
    let Some(added) = header_part::<gtk::Box>(leaf, ADDED_CONTROLS) else { return };
    added.append(control);
    if let Some(menu) = control.dynamic_cast_ref::<gtk::MenuButton>() {
        let leaf = leaf.downgrade();
        menu.connect_active_notify(move |_| {
            let Some(leaf) = leaf.upgrade() else { return };
            if let Some(show) = SHOW_CONTROLS.get(&leaf) {
                show();
            }
        });
    }
}

/// Shows what `leaf`'s processes use, `shown`, in its header, and while
/// the pointer is on it each of them in `figures`, or with `None` stops.
pub fn set_usage(leaf: &gtk::Widget, shown: Option<usage::Badge>, figures: Option<&usage::Figures>) {
    if let Some(badge) = header_part::<gtk::Widget>(leaf, "pane-usage") {
        details::update(&badge, figures.filter(|_| shown.is_some()));
        usage::show_badge(&badge, shown, None);
    }
}

/// Shows what `leaf`'s own processes use, `shown`, on its row while it's
/// one of an accordion's (see `stack::set_row_usage`).
pub fn set_row_usage(leaf: &gtk::Widget, shown: Option<usage::Badge>, figures: &usage::Figures) {
    stack::set_row_usage(leaf, shown, figures);
}

/// Whether `leaf` is in a stack whose panes are an accordion's rows, each
/// showing what it uses.
pub fn in_accordion(leaf: &gtk::Widget) -> bool {
    stack::in_accordion(leaf)
}

/// Takes what a script inside the pane's connection reports.
pub fn set_reported(leaf: &gtk::Widget, reading: insulr_core::report::Reading) {
    REPORTED.set(leaf, (reading, std::time::Instant::now()));
}

/// What a script inside the pane's connection reported, while it still
/// reports.
pub fn reported(leaf: &gtk::Widget) -> Option<insulr_core::report::Reading> {
    let (reading, at) = REPORTED.get(leaf)?;
    (at.elapsed() < REPORT_LASTS).then_some(reading)
}

/// The tool in `leaf`'s header with CSS class `class`, as `add_tool` put
/// it there.
pub fn tool(leaf: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    if let Some(chip) = header_part::<gtk::Box>(leaf, CHIPS).and_then(|chips| part_in(chips.upcast_ref(), class, true))
    {
        return Some(chip);
    }
    let tools = header_part::<gtk::Box>(leaf, "pane-tools")?;
    std::iter::successors(tools.first_child(), |t| t.next_sibling()).find(|t| t.has_css_class(class))
}

/// Whether `name` is a color a pane or a tab can have: one of the accent
/// colors (see `profiles::COLORS`), or any other as `#rrggbb`.
pub fn is_color(name: &str) -> bool {
    insulr_core::windows::is_color(name)
}

/// The six hex digits of a color written `#rrggbb`, in lowercase.
fn custom_hex(color: &str) -> Option<String> {
    let digits = color.strip_prefix('#')?;
    (digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit())).then(|| digits.to_ascii_lowercase())
}

/// What follows `pane-color-` and `tab-color-` in the class of a pane or
/// tab given `color`: an accent color's name, or another's hex digits.
fn color_class(color: &str) -> String {
    custom_hex(color).unwrap_or_else(|| color.to_string())
}

/// The rules of colors that a widget is given by a class ending in their
/// digits. A color's are made as the first widget is given it, and go once
/// a new one comes and none has it: a program can go through any number.
#[derive(Default)]
struct ColorRules {
    provider: Option<gtk::CssProvider>,
    /// The digits, and the widgets that were given them.
    made: Vec<(String, Vec<glib::WeakRef<gtk::Widget>>)>,
}

impl ColorRules {
    fn give(&mut self, widget: &gtk::Widget, digits: &str, rules: impl Fn(&str) -> String) {
        if let Some((_, given)) = self.made.iter_mut().find(|(made, _)| made == digits) {
            given.retain(|w| w.upgrade().is_some_and(|w| w != *widget));
            given.push(widget.downgrade());
            return;
        }
        let has = |w: &gtk::Widget, digits: &str| w.css_classes().iter().any(|class| class.ends_with(digits));
        self.made.retain(|(digits, given)| given.iter().any(|w| w.upgrade().is_some_and(|w| has(&w, digits))));
        self.made.push((digits.to_string(), vec![widget.downgrade()]));
        let provider = self.provider.get_or_insert_with(|| {
            let provider = gtk::CssProvider::new();
            if let Some(display) = gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            provider
        });
        provider.load_from_string(&self.made.iter().map(|(digits, _)| rules(digits)).collect::<String>());
    }
}

thread_local! {
    static GIVEN: RefCell<ColorRules> = RefCell::default();
    static BACKGROUNDS: RefCell<ColorRules> = RefCell::default();
}

/// Gives `widget` the color a class of `prefix` stands for.
fn add_color(widget: &gtk::Widget, prefix: &str, color: &str) {
    let class = color_class(color);
    widget.add_css_class(&format!("{prefix}{class}"));
    if custom_hex(color).is_some() {
        let rules = |digits: &str| crate::profiles::color_rules(digits, &format!("#{digits}"));
        GIVEN.with_borrow_mut(|given| given.give(widget, &class, rules));
    }
}

/// What starts the class of a pane whose header has its terminal's
/// background, before the color's hex digits and its opacity's.
const BACKGROUND: &str = "pane-background-";

/// Paints `leaf`'s header with `color`, the background of the terminal
/// in it, the scheme's or a full-screen program's, so the header is the
/// top of what the terminal shows, with text that can be read on it,
/// under the tints of the pane's state. `None` takes it off.
pub fn set_background(leaf: &gtk::Widget, color: Option<&gdk::RGBA>) {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let digits = color
        .map(|c| format!("{:02x}{:02x}{:02x}{:02x}", byte(c.red()), byte(c.green()), byte(c.blue()), byte(c.alpha())));
    let class = digits.as_ref().map(|digits| format!("{BACKGROUND}{digits}"));
    for old in leaf.css_classes() {
        if old.starts_with(BACKGROUND) && Some(old.as_str()) != class.as_deref() {
            leaf.remove_css_class(&old);
        }
    }
    let (Some(digits), Some(class)) = (digits, class) else { return };
    BACKGROUNDS.with_borrow_mut(|made| made.give(leaf, &digits, background_rules));
    leaf.add_css_class(&class);
}

/// The rules for a pane on the background `#digits`, its last two digits
/// the opacity: its header is painted with it, under its tints, which are
/// images (see style.css), with text dark or light to be read on it. A
/// header over the pane has it opaque in place of the window's color, and
/// so has a tab in the header while it's dragged.
fn background_rules(digits: &str) -> String {
    let class = format!(".insulr-pane.{BACKGROUND}{digits}");
    let byte = |at: usize| digits.get(at..at + 2).and_then(|d| u8::from_str_radix(d, 16).ok()).unwrap_or(0);
    let (r, g, b, a) = (byte(0), byte(2), byte(4), byte(6));
    let light = (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b)) / 255.0 > 0.5;
    let text = if light { "rgba(0, 0, 0, 0.8)" } else { "#ffffff" };
    let opaque = &digits[..6];
    let fill = format!("rgba({r}, {g}, {b}, {:.3})", f64::from(a) / 255.0);
    format!(
        "{class} > .pane-header {{ background-color: {fill}; color: {text}; }}\n\
         {class} > overlay > .pane-header.over {{ background-color: #{opaque}; color: {text}; }}\n\
         {class} > .pane-header.dragged, {class} .pane-header .pane-tab.dragged {{ background-color: #{opaque}; }}\n"
    )
}

/// The color a class that follows `pane-color-` or `tab-color-` stands
/// for (see `color_class`).
fn color_of_class(class: &str) -> String {
    match crate::profiles::COLORS.iter().any(|(n, _, _)| *n == class) {
        true => class.to_string(),
        false => format!("#{class}"),
    }
}

/// The color `leaf` was given, its header's.
pub fn color(leaf: &gtk::Widget) -> Option<String> {
    COLOR.get(leaf)
}

/// Gives `leaf`'s header one of the accent colors, or with `None` its own
/// again.
pub fn set_color(leaf: &gtk::Widget, chosen: Option<&str>) {
    if let Some(old) = color(leaf) {
        leaf.remove_css_class(&format!("{PANE_COLOR}{}", color_class(&old)));
    }
    match chosen.filter(|c| is_color(c)) {
        Some(color) => {
            add_color(leaf, PANE_COLOR, color);
            COLOR.set(leaf, color_of_class(&color_class(color)));
        }
        None => COLOR.remove(leaf),
    }
    stack::refresh_of(leaf);
    crate::events::look_soon();
}

/// The color the tab whose root is `root` was given.
pub fn tab_color(root: &gtk::Widget) -> Option<String> {
    root.css_classes().iter().find_map(|class| class.strip_prefix(TAB_COLOR).map(color_of_class))
}

/// Gives the tab whose root is `root` one of the accent colors, or any
/// other, which its row in the tab sidebar and the tab bar show, or with
/// `None` none.
pub fn set_tab_color(root: &gtk::Widget, chosen: Option<&str>) {
    if let Some(old) = tab_color(root) {
        root.remove_css_class(&format!("{TAB_COLOR}{}", color_class(&old)));
    }
    if let Some(color) = chosen.filter(|c| is_color(c)) {
        add_color(root, TAB_COLOR, color);
    }
}

/// Asks for a color of any kind, over `widget`'s window, starting at
/// `current`, and calls `chosen` with it as `#rrggbb`.
pub fn choose_color(widget: &gtk::Widget, current: Option<&str>, chosen: impl Fn(String) + 'static) {
    let initial = current.and_then(crate::profiles::color).unwrap_or(gdk::RGBA::BLUE);
    let window = widget.root().and_downcast::<gtk::Window>();
    gtk::ColorDialog::builder().title(gettext("Color")).with_alpha(false).build().choose_rgba(
        window.as_ref(),
        Some(&initial),
        None::<&gio::Cancellable>,
        move |result| {
            if let Ok(rgba) = result {
                chosen(crate::profiles::hex(rgba));
            }
        },
    );
}

/// What a program in a pane reports of its progress, with OSC 9;4.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    /// How far it is, from 0 to 1, when it says.
    pub fraction: Option<f64>,
    pub state: ProgressState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressState {
    Going,
    Failed,
    Paused,
}

/// What the program in `leaf` last reported of its progress, while it
/// reports any.
pub fn progress(leaf: &gtk::Widget) -> Option<Progress> {
    PROGRESS.get(leaf)
}

/// Shows `progress` in a thin bar along the top of what `leaf` shows,
/// under its header, or with `None` takes the bar away. Progress that
/// doesn't say how far it is pulses, or fills the bar faintly while
/// animations are off.
pub fn set_progress(leaf: &gtk::Widget, reported: Option<Progress>) {
    let Some(overlay) = content_of(leaf) else { return };
    let bar = PROGRESS_BAR.get(leaf).and_then(|kept| kept.upgrade());
    let Some(reported) = reported else {
        PROGRESS.remove(leaf);
        if let Some(bar) = bar {
            overlay.remove_overlay(&bar);
        }
        stack::progress_of(leaf);
        return;
    };
    PROGRESS.set(leaf, reported);
    // Its row in an accordion shows it too.
    stack::progress_of(leaf);
    let bar = bar.unwrap_or_else(|| {
        let bar = gtk::ProgressBar::builder().valign(gtk::Align::Start).can_target(false).build();
        // Added, not set: the builder's list would replace GTK's own, which
        // Adwaita sizes it by.
        bar.add_css_class("osd");
        bar.add_css_class("pane-progress");
        overlay.add_overlay(&bar);
        PROGRESS_BAR.set(leaf, bar.downgrade());
        bar
    });
    set_class(bar.upcast_ref(), "failed", reported.state == ProgressState::Failed);
    set_class(bar.upcast_ref(), "paused", reported.state == ProgressState::Paused);
    match reported.fraction {
        Some(fraction) => bar.set_fraction(fraction.clamp(0.0, 1.0)),
        None if !bar.has_css_class("pulsing") => {
            bar.add_css_class("pulsing");
            let (leaf, weak) = (leaf.downgrade(), bar.downgrade());
            glib::timeout_add_local(std::time::Duration::from_millis(120), move || {
                let (Some(leaf), Some(bar)) = (leaf.upgrade(), weak.upgrade()) else { return glib::ControlFlow::Break };
                if progress(&leaf).is_none_or(|p| p.fraction.is_some()) {
                    bar.remove_css_class("pulsing");
                    bar.remove_css_class("still");
                    return glib::ControlFlow::Break;
                }
                let still = !crate::look::animates(&bar);
                if still && !bar.has_css_class("still") {
                    bar.set_fraction(1.0);
                    // It isn't done, as a screen reader would say.
                    bar.reset_property(gtk::AccessibleProperty::ValueNow);
                } else if !still && bar.is_mapped() {
                    bar.pulse();
                }
                set_class(bar.upcast_ref(), "still", still);
                glib::ControlFlow::Continue
            });
        }
        None => {}
    }
}

/// What the pane is called: its name, when it was given one, else its own
/// title. Its header shows what runs in a terminal pane in place of its own
/// title (see `set_running`). A window shows it, and `insulr` prints it in
/// English, which differs while the title is one of Insulr's own, such as
/// "Viewer".
pub fn title(leaf: &gtk::Widget) -> Said {
    TITLE.get(leaf).unwrap_or_default()
}

/// Sets the title the pane has of its own, from its program or page,
/// which its header shows unless it was given a name.
pub fn set_title(leaf: &gtk::Widget, title: Said, host: &Host) {
    OWN_TITLE.set(leaf, title);
    show_title(leaf, host);
    // A shell names the command it runs as it starts it, before it's
    // what runs.
    if running(leaf).is_some() {
        let weak = leaf.downgrade();
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
            if let Some(leaf) = weak.upgrade() {
                relabel_and_tell(&leaf);
            }
        });
    }
}

/// What runs in a terminal pane: the program in the foreground, or none
/// while its shell waits for a command, and the directory it's in, as
/// shells show it.
pub struct Running {
    pub program: Option<String>,
    pub directory: String,
}

/// What says what runs in a terminal pane, or nothing when its header is
/// to show its own title.
pub type Runs = Rc<dyn Fn() -> Option<Running>>;

thread_local! {
    /// The panes `set_running` was given, whose headers it asks about again.
    static RUNNING_IN: RefCell<Vec<glib::WeakRef<gtk::Widget>>> = RefCell::default();
}

/// Has the terminal pane's header, while it has no name, show what `runs`
/// says runs in it in place of its own title, which its tooltip shows: the
/// program's name and its directory, or the directory alone while its
/// shell waits. It's asked again every few seconds while the pane shows,
/// as a program can start without its title changing.
pub fn set_running(leaf: &gtk::Widget, runs: Runs) {
    let first = !RUNNING.is_set(leaf);
    RUNNING.set(leaf, runs);
    relabel(leaf);
    if !first {
        return;
    }
    // One timer for them all, as GLib goes over every source each time
    // something happens, and there can be hundreds of panes out of sight.
    let first = RUNNING_IN.with_borrow_mut(|leaves| {
        leaves.push(leaf.downgrade());
        leaves.len() == 1
    });
    if !first {
        return;
    }
    glib::timeout_add_seconds_local(2, || {
        let leaves: Vec<gtk::Widget> = RUNNING_IN.with_borrow_mut(|leaves| {
            leaves.retain(|leaf| leaf.upgrade().is_some());
            leaves.iter().filter_map(|leaf| leaf.upgrade()).collect()
        });
        for leaf in leaves.iter().filter(|leaf| leaf.is_mapped() || stack::shown_as_row(leaf)) {
            relabel_and_tell(leaf);
        }
        match leaves.is_empty() {
            true => glib::ControlFlow::Break,
            false => glib::ControlFlow::Continue,
        }
    });
}

/// What runs in the pane, as `set_running` has it say.
fn running(leaf: &gtk::Widget) -> Option<Running> {
    let runs = RUNNING.get(leaf)?;
    runs()
}

/// `dir` as shells show it, with ~ for the home directory.
pub fn tilde(dir: &str) -> String {
    let home = glib::home_dir();
    match std::path::Path::new(dir).strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => dir.to_string(),
    }
}

/// The name the pane was given, as it was typed, `${…}` and all.
pub fn name(leaf: &gtk::Widget) -> Option<String> {
    NAME.get(leaf)
}

/// Gives the pane a name, which its header shows in place of its own
/// title, or with `None` takes it away. `${title}` in it is the title its
/// program sets; a terminal fills in more (see `set_variables`).
pub fn set_name(leaf: &gtk::Widget, name: Option<&str>, host: &Host) {
    crate::events::look_soon();
    match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => NAME.set(leaf, name.to_string()),
        None => NAME.remove(leaf),
    }
    show_title(leaf, host);
}

/// The id of the terminal that opened the pane, as `insulr open` run there
/// or a program started there does (see `set_opener`).
pub fn opener(leaf: &gtk::Widget) -> Option<String> {
    OPENER.get(leaf)
}

/// Has the pane say it was opened from the terminal with the id `by`, or
/// with `None` from none. It's kept with the pane, as its name is. It
/// hasn't been used since (see `used`).
pub fn set_opener(leaf: &gtk::Widget, by: Option<&str>) {
    mark_opener(leaf, by);
    USED.remove(leaf);
    crate::events::look_soon();
}

/// `set_opener`, as `build` gives a pane what its shape says: the window
/// isn't told.
fn mark_opener(leaf: &gtk::Widget, by: Option<&str>) {
    match by {
        Some(by) => OPENER.set(leaf, by.to_string()),
        None => OPENER.remove(leaf),
    }
}

/// The labels `leaf` was given (see `windows::label`).
pub fn labels(leaf: &gtk::Widget) -> Labels {
    LABELS.get(leaf).unwrap_or_default()
}

/// Gives `leaf` `labels` in place of those it had. They're kept with the
/// pane, as its name is.
pub fn set_labels(leaf: &gtk::Widget, labels: Labels) {
    mark_labels(leaf, labels);
    crate::events::look_soon();
}

/// `set_labels`, as `build` gives a pane what its shape says: the window
/// isn't told.
fn mark_labels(leaf: &gtk::Widget, labels: Labels) {
    match labels.is_empty() {
        true => LABELS.remove(leaf),
        false => LABELS.set(leaf, labels),
    }
}

/// Says the pane at `leaf` was made from the pane type called `name`.
pub fn remember_type(leaf: &gtk::Widget, name: &str) {
    PANE_TYPE.set(leaf, name.to_string());
}

/// The name of the pane type `leaf` was made from, if it was.
pub fn remembered_type(leaf: &gtk::Widget) -> Option<String> {
    PANE_TYPE.get(leaf)
}

/// Says the terminal pane at `leaf`, shown by the terminal the preferences
/// pick, runs `words` in place of a shell.
pub fn remember_command(leaf: &gtk::Widget, words: &[String]) {
    COMMAND.set(leaf, words.to_vec());
}

/// The command `remember_command` was told of.
pub fn remembered_command(leaf: &gtk::Widget) -> Option<Vec<String>> {
    COMMAND.get(leaf)
}

/// Says the terminal pane at `leaf` started its command in `dir`, for
/// saving it in a layout once the command has ended.
pub fn remember_directory(leaf: &gtk::Widget, dir: Option<&Path>) {
    if let Some(dir) = dir {
        STARTED_IN.set(leaf, dir.to_path_buf());
    }
}

/// Where the command of the terminal pane at `leaf` started, if it was
/// asked to run one.
pub fn started_in(leaf: &gtk::Widget) -> Option<PathBuf> {
    STARTED_IN.get(leaf)
}

/// Puts `new` where `old` is, to run the same again: it has the name, the
/// color and the labels that was given, what opened it, its pane type and
/// where its command started.
pub fn replace_again(old: &gtk::Widget, new: &gtk::Widget, host: &Host) {
    if let Some(color) = color(old) {
        set_color(new, Some(&color));
    }
    mark_opener(new, opener(old).as_deref());
    if used(old) {
        USED.set(new, true);
    }
    mark_labels(new, labels(old));
    if let Some(name) = remembered_type(old) {
        remember_type(new, &name);
    }
    remember_directory(new, started_in(old).as_deref());
    replace(old, new);
    if let Some(name) = name(old) {
        set_name(new, Some(&name), host);
    }
}

/// What the panes that pane `leaf`'s terminal opens say opened them (see
/// `opener`): the id of the terminal insulrd keeps for it, else an id the
/// pane has for that, which nothing else has and which goes with it. With
/// `make`, a pane without one is given one now.
pub fn opener_id(leaf: &gtk::Widget, make: bool) -> Option<String> {
    if let Some(terminal) = crate::events::terminal_of(leaf) {
        return Some(terminal);
    }
    if let Some(id) = OPENER_ID.get(leaf) {
        return Some(id);
    }
    make.then(|| {
        let id = insulr_core::terminals::new_id();
        OPENER_ID.set(leaf, id.clone());
        id
    })
}

/// Whether the person has typed or clicked in `leaf`, which something
/// opened, since then or since what opened it last named it (see
/// `named_by_opener`).
pub fn used(leaf: &gtk::Widget) -> bool {
    USED.get(leaf).unwrap_or(false)
}

/// When the person last typed or clicked in `leaf`, on the clock of
/// `glib::monotonic_time`.
pub fn used_at(leaf: &gtk::Widget) -> Option<i64> {
    USED_AT.get(leaf)
}

/// What asks for something now named `leaf`: when what opened it is what
/// asks (see `opening_as`), the pane is that terminal's again, and closing
/// what that opened closes it whether or not the person used it before.
pub fn named_by_opener(leaf: &gtk::Widget) {
    let by = OPENING.with_borrow(|opening| opening.by.clone());
    if by.is_some() && by == opener(leaf) {
        USED.remove(leaf);
    }
}

/// Has `leaf`'s menu offer to close the panes it opened, while some of
/// them are open.
pub fn offer_close_opened(leaf: &gtk::Widget, offered: bool) {
    OFFERS_CLOSE_OPENED.set(leaf, offered);
}

/// What `${…}` in the pane's name stands for, besides `${title}`.
pub type Variables = Rc<dyn Fn(&str) -> Option<Said>>;

/// Says what `${…}` in the pane's name stands for. Its header shows the
/// name again, with them as they are now, each time its title is set.
pub fn set_variables(leaf: &gtk::Widget, variables: Variables) {
    VARIABLES.set(leaf, variables);
}

/// `template` with each `${name}` that `lookup` knows as it says; others
/// stay as they are.
pub fn expand(template: &str, lookup: &dyn Fn(&str) -> Option<Said>) -> Said {
    let mut out = Said::default();
    let mut rest = template;
    while let Some(start) = rest.find("${") {
        let after = &rest[start + 2..];
        let found = after.find('}').and_then(|end| Some((lookup(&after[..end])?, &after[end + 1..])));
        let (value, after) = found.unwrap_or_else(|| ("${".to_string().into(), after));
        out.push(&rest[..start]);
        out.shown.push_str(&value.shown);
        out.english.push_str(&value.english);
        rest = after;
    }
    out.push(rest);
    out
}

/// Shows the pane's name, else its own title, in its header. Its tab is
/// named again even when that stays the same, as a tab's name can use what
/// the pane's doesn't.
fn show_title(leaf: &gtk::Widget, host: &Host) {
    relabel(leaf);
    host(leaf, Command::Retitled);
}

/// `template`, a tab's name, with what `leaf`, its active pane, fills in:
/// `${title}` is the title its header shows, and a terminal fills in more
/// (see `set_variables`).
pub fn fill_in(leaf: &gtk::Widget, template: &str) -> Said {
    let variables = VARIABLES.get(leaf);
    let shown = title(leaf);
    expand(template, &|var| match var {
        "title" => Some(shown.clone()),
        _ => variables.as_ref().and_then(|v| v(var)).or_else(|| crate::agents::variable(leaf, var)),
    })
}

/// Shows the pane's title again, with what its name's `${…}` stand for
/// now, and has its tab's title follow.
pub fn retitle(leaf: &gtk::Widget) {
    if let Some(host) = host_of(leaf) {
        show_title(leaf, &host);
    }
}

/// Shows the pane's name in its header, else what runs in it, else its own
/// title. Returns whether what the pane is called (see `title`) changed.
fn relabel(leaf: &gtk::Widget) -> bool {
    let Some(label) = header_part::<gtk::Label>(leaf, "pane-title") else { return false };
    let own = OWN_TITLE.get(leaf).unwrap_or_default();
    let named = name(leaf);
    let title = match &named {
        Some(name) => {
            let variables = VARIABLES.get(leaf);
            let lookup = |var: &str| match variables.as_ref().and_then(|v| v(var)) {
                Some(value) => Some(value),
                None if var == "title" => Some(own.clone()),
                None => crate::agents::variable(leaf, var),
            };
            expand(name, &lookup)
        }
        None => own,
    };
    let (shown, subtitle) = match running(leaf).filter(|_| named.is_none()) {
        Some(Running { program: Some(program), directory }) if !program.is_empty() => (program, directory),
        Some(Running { directory, .. }) if !directory.is_empty() => (directory, String::new()),
        _ => (title.shown.clone(), String::new()),
    };
    if label.label() != shown {
        label.set_label(&shown);
    }
    if let Some(label) = header_part::<gtk::Label>(leaf, "pane-subtitle")
        && label.label() != subtitle
    {
        label.set_label(&subtitle);
    }
    spoken::name(leaf);
    let changed = self::title(leaf) != title;
    if changed {
        TITLE.set(leaf, title);
        // Its tab, among those of its stack.
        stack::refresh_of(leaf);
    }
    changed
}

/// Shows the pane's title again, and tells its window when that changed,
/// for its tab's name.
fn relabel_and_tell(leaf: &gtk::Widget) {
    if relabel(leaf)
        && let Some(host) = host_of(leaf)
    {
        host(leaf, Command::Retitled);
    }
}

/// The kind of pane `leaf` is for: the one it was made as (see
/// `set_kind`), else its widget's, so an application pane running the
/// terminal Preferences pick is a terminal.
pub fn kind_of(leaf: &gtk::Widget) -> Option<Kind> {
    KIND.get(leaf).or_else(|| Kind::from_name(&leaf.widget_name()))
}

/// Makes `leaf` count as a pane of `kind`, which its menu then marks.
pub fn set_kind(leaf: &gtk::Widget, kind: Kind) {
    KIND.set(leaf, kind);
    mark_change(leaf, kind.name());
}

/// Has `leaf`'s menu offer to change it to a terminal on this computer, as
/// in a workspace whose terminals connect somewhere, or stop. With `local`
/// it's one already, which the menu marks rather than its kind.
pub fn offer_local(leaf: &gtk::Widget, offered: bool, local: bool) {
    OFFERS_LOCAL.set(leaf, offered);
    match (local, kind_of(leaf)) {
        (true, _) => mark_change(leaf, LOCAL),
        (false, Some(kind)) => mark_change(leaf, kind.name()),
        (false, None) => {}
    }
}

/// Marks `target` in `leaf`'s Change To menu: a kind's name, or `LOCAL`.
fn mark_change(leaf: &gtk::Widget, target: &str) {
    if let Some(actions) = ACTIONS.get(leaf)
        && let Some(action) = actions.lookup_action("switch-kind").and_downcast::<gio::SimpleAction>()
    {
        action.set_state(&target.to_variant());
    }
}

/// The panes of `leaf`'s stack, itself among them, in their tabs' order:
/// one in front, the others behind it, running. Itself alone when it's in
/// none.
pub fn stacked(leaf: &gtk::Widget) -> Vec<gtk::Widget> {
    stack::holder_of(leaf).map_or_else(|| vec![leaf.clone()], |holder| stack::members(&holder))
}

/// The pane in front of `leaf`'s stack: itself, unless it's behind one.
pub fn front_of(leaf: &gtk::Widget) -> gtk::Widget {
    stack::holder_of(leaf).and_then(|holder| stack::front(&holder)).unwrap_or_else(|| leaf.clone())
}

/// What a header's close button says while it closes the `n` panes of a
/// stack.
fn close_stack(n: usize) -> String {
    ngettext!("Close the {n} pane of this stack", "Close the {n} panes of this stack", n)
}

/// The panes its header's close button closes with `leaf`: the others of
/// its stack, unless it's one an arrangement made of the panes it places.
pub fn closed_with(leaf: &gtk::Widget) -> Vec<gtk::Widget> {
    match arrange::in_own_stack(leaf) {
        true => vec![leaf.clone()],
        false => stacked(leaf),
    }
}

/// What sits in the tab's layout for `leaf`: the holder of its stack, else
/// itself.
pub fn place_of(leaf: &gtk::Widget) -> gtk::Widget {
    stack::holder_of(leaf).unwrap_or_else(|| leaf.clone())
}

/// Stacks `new` on `leaf`: in its place, in front of it and with the
/// focus. `leaf` stays behind it, running, and both have a tab there.
pub fn stack(leaf: &gtk::Widget, new: &gtk::Widget) {
    if keeps_focus() {
        let kept = focus_kept(leaf);
        stack_behind(leaf, new);
        return focus_new(new, kept);
    }
    stack::add(leaf, new, Among::Beside, true);
    focus_new(new, None);
}

/// Stacks `new` on `leaf`, in front of it, and leaves the focus where it is.
pub fn stack_unfocused(leaf: &gtk::Widget, new: &gtk::Widget) {
    let kept = leaf.root().and_then(|root| root.focus());
    stack::add(leaf, new, Among::Beside, true);
    if let Some(kept) = kept.filter(|kept| kept.root().is_some() && !kept.has_focus()) {
        kept.grab_focus();
    }
}

/// Has the stack `leaf` is in list its panes' tabs `at`, as another Insulr
/// has them, and the storybook shows them.
pub fn set_stack_tabs(leaf: &gtk::Widget, at: StackTabs) {
    if let Some(holder) = stack::holder_of(leaf) {
        stack::set_placement(&holder, at);
    }
}

/// Stacks `new` with `leaf`, behind the pane in front there, with a tab
/// after `leaf`'s.
pub fn stack_behind(leaf: &gtk::Widget, new: &gtk::Widget) {
    stack::add(leaf, new, Among::Beside, false);
}

/// Stacks `new` on `leaf` as `stack` does, or behind the pane in front
/// without `in_front`, with its tab under `leaf`'s.
pub fn stack_under(leaf: &gtk::Widget, new: &gtk::Widget, in_front: bool) {
    stack::add(leaf, new, Among::Under, in_front);
    if in_front {
        focus(new);
    }
}

/// Moves the tabs of `leaf`'s stack to where they go next: along the
/// header, down the left, down the right, as the rows of an accordion,
/// and round again. False when `leaf` is in no stack.
pub fn step_tabs(leaf: &gtk::Widget) -> bool {
    stack::step(leaf)
}

/// The panes under `within`, those in front of their stacks.
pub fn in_front_within(within: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut front = Vec::new();
    collect_leaves(within, false, &mut front);
    front
}

/// Whether the pointer is over the tabs in the header of a pane under
/// `within` while they don't all fit: a scroll there moves along them.
pub fn scrolls_tabs(within: &gtk::Widget) -> bool {
    let mut front = Vec::new();
    collect_leaves(within, false, &mut front);
    front.iter().any(stack::scrolls)
}

/// The other panes of `leaf`'s stack, the one used last first.
pub fn behind(leaf: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut others: Vec<gtk::Widget> = stacked(leaf).into_iter().filter(|pane| pane != leaf).collect();
    others.sort_by_key(|pane| std::cmp::Reverse(switcher::seen(pane)));
    others
}

/// The pane behind `leaf` in its stack that `is` picks, the one used last,
/// if any: what changing `leaf` to that kind changes it to.
pub fn partner(leaf: &gtk::Widget, is: impl Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    behind(leaf).into_iter().find(|pane| is(pane))
}

/// Brings `other` in front of `leaf`'s stack and gives it the focus,
/// stacking it on `leaf` first when it's new. `leaf` stays behind it, running,
/// to change back to.
pub fn switch_to(leaf: &gtk::Widget, other: &gtk::Widget) {
    if !stacked(leaf).contains(other) {
        stack::add(leaf, other, Among::Beside, true);
    }
    focus(other);
}

/// The number that tells `leaf` apart from every other pane for as long as
/// Insulr runs. Its programs get it as `INSULR_PANE`, so `insulr open`
/// knows which pane it was run from.
pub fn id(leaf: &gtk::Widget) -> Option<u64> {
    ID.get(leaf)
}

/// What programs started in `leaf` get in their environment: the pane's
/// number, and Insulr's application id, which `insulr` talks to.
pub fn program_env(leaf: &gtk::Widget) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if let Some(id) = id(leaf) {
        env.push(("INSULR_PANE".into(), id.to_string()));
    }
    env.push(("INSULR_APP_ID".into(), crate::APP_ID.to_string()));
    env
}

pub fn is_leaf(w: &gtk::Widget) -> bool {
    w.has_css_class(PANE_CLASS)
}

/// The leaf containing `w` (or `w` itself), wherever its content is.
pub fn leaf_of(w: &gtk::Widget) -> Option<gtk::Widget> {
    std::iter::successors(Some(w.clone()), |w| w.parent())
        .find_map(|w| if is_leaf(&w) { Some(w) } else { linked(&w, &LENT_FROM) })
}

/// The root of the tab `w` is in, wherever its panes are.
pub fn root_of(w: &gtk::Widget) -> Option<gtk::Widget> {
    for w in std::iter::successors(Some(w.clone()), |w| w.parent()) {
        if w.has_css_class(ROOT_CLASS) {
            return Some(linked(&w, &POPPED_FROM).unwrap_or(w));
        }
        if let Some(leaf) = linked(&w, &LENT_FROM) {
            return root_of(&leaf);
        }
    }
    None
}

/// Puts the tab whose root is `root` in view `view`. Its panes run there,
/// so they only move to that view's tabs, in whichever window.
pub fn set_view(root: &gtk::Box, view: &str) {
    VIEW.set(root, view.to_string());
}

/// The view of the tab `w` is in, or of the peek it's in,
/// which is in no tab (see `set_peek_view`).
pub fn view_of(w: &gtk::Widget) -> Option<String> {
    let Some(root) = root_of(w) else { return peek_view_of(w) };
    VIEW.get(&root)
}

/// Has the panes `holder` holds, a peek's panes, in no tab, run in
/// view `view`, as a tab's would.
pub fn set_peek_view(holder: &gtk::Box, view: &str) {
    PEEK_VIEW.set(holder, view.to_string());
}

/// The view of the peek `w` is in, if it's in one.
fn peek_view_of(w: &gtk::Widget) -> Option<String> {
    let holder = peek_holder_of(w)?;
    PEEK_VIEW.get(&holder)
}

/// What holds the panes of the peek `w` is in, if it's in one.
fn peek_holder_of(w: &gtk::Widget) -> Option<gtk::Widget> {
    std::iter::successors(Some(w.clone()), |w| w.parent()).find(|w| PEEK_VIEW.is_set(w))
}

/// What holds the panes that `w` is among: the root of its tab, or what
/// holds those of the peek it's in, which is in no tab.
pub fn holder_of(w: &gtk::Widget) -> Option<gtk::Widget> {
    root_of(w).or_else(|| peek_holder_of(w))
}

/// What holds the panes of the tab whose root is `root`: the root, or
/// while they're in a window of their own (`pop_out`), the box there.
pub fn pane_tree(root: &gtk::Widget) -> gtk::Widget {
    linked(root, &POPPED_TO).unwrap_or_else(|| root.clone())
}

/// Whether the panes of the tab whose root is `root` are in a window of
/// their own.
pub fn is_popped_out(root: &gtk::Widget) -> bool {
    linked(root, &POPPED_TO).is_some()
}

fn linked(w: &gtk::Widget, key: &Key<glib::WeakRef<gtk::Widget>>) -> Option<gtk::Widget> {
    key.get(w).and_then(|kept| kept.upgrade())
}

/// Moves the panes of the tab whose root is `root` to a new box, for a
/// window of their own, and shows `placeholder` in the tab meanwhile. The
/// box stands in for the root: `root_of` a pane in it is still `root`.
pub fn pop_out(root: &gtk::Box, placeholder: &impl IsA<gtk::Widget>) -> gtk::Box {
    let holder = new_root_box();
    while let Some(child) = root.first_child() {
        root.remove(&child);
        holder.append(&child);
    }
    root.append(placeholder);
    set_class(holder.upcast_ref(), SYNC, syncs(root.upcast_ref()));
    POPPED_TO.set(root, holder.upcast_ref::<gtk::Widget>().downgrade());
    POPPED_FROM.set(&holder, root.upcast_ref::<gtk::Widget>().downgrade());
    holder
}

/// Puts the panes `pop_out` moved back in their tab, in place of its
/// placeholder.
pub fn put_back(root: &gtk::Box) {
    let Some(holder) = linked(root.upcast_ref(), &POPPED_TO).and_downcast::<gtk::Box>() else { return };
    POPPED_TO.remove(root);
    POPPED_FROM.remove(&holder);
    while let Some(child) = root.first_child() {
        root.remove(&child);
    }
    while let Some(child) = holder.first_child() {
        holder.remove(&child);
        root.append(&child);
    }
    renumber_soon(root.upcast_ref());
}

/// The panes laid out in the tab whose root is `root`: of a stack's, the
/// one in front.
pub fn leaves(root: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut out = Vec::new();
    collect_leaves(&pane_tree(root), false, &mut out);
    out
}

/// Every pane of the tab whose root is `root`, those behind others too:
/// the panes of each stack together, in their tabs' order.
pub fn every(root: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut out = Vec::new();
    collect_leaves(&pane_tree(root), true, &mut out);
    out
}

fn collect_leaves(w: &gtk::Widget, behind: bool, out: &mut Vec<gtk::Widget>) {
    if is_leaf(w) {
        out.push(w.clone());
        return;
    }
    if stack::is_stack(w) {
        match behind {
            true => out.extend(stack::members(w)),
            false => out.extend(stack::front(w)),
        }
        return;
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        collect_leaves(&c, behind, out);
        child = c.next_sibling();
    }
}

/// The panes drawn under `w`, those of a stack behind the one in front
/// while it slides in among them.
pub fn drawn_leaves(w: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut out = Vec::new();
    collect_leaves(w, true, &mut out);
    out.retain(|leaf| leaf.is_drawable());
    out
}

/// Whether `a` and `b` are panes of one stack.
pub fn same_stack(a: &gtk::Widget, b: &gtk::Widget) -> bool {
    stack::holder_of(a).is_some_and(|holder| stack::holder_of(b).as_ref() == Some(&holder))
}

/// First descendant of type `T`.
pub fn find<T: IsA<gtk::Widget>>(w: &gtk::Widget) -> Option<T> {
    if let Some(t) = w.downcast_ref::<T>() {
        return Some(t.clone());
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        if let Some(t) = find::<T>(&c) {
            return Some(t);
        }
        child = c.next_sibling();
    }
    None
}

/// Makes `leaf` the one its tab names and returns to.
pub fn mark_active(leaf: &gtk::Widget) {
    let Some(root) = holder_of(leaf) else { return };
    let leaves = every(&root);
    for other in &leaves {
        other.remove_css_class("active");
    }
    leaf.add_css_class("active");
    // Only the focused pane's header may show.
    for leaf in &leaves {
        show_header(leaf);
    }
    show_sync_follows(&root);
    // Where it draws the focus's border.
    pane_tree(&root).queue_draw();
}

/// In a tab that scrolls sideways, scrolls `leaf`'s column into sight.
pub fn reveal(leaf: &gtk::Widget) {
    if let Some((strip, column)) = strip::column_of(leaf) {
        strip.reveal(&column);
    }
}

/// Moves keyboard focus into a leaf's content, bringing it in front of
/// the others of its stack first.
pub fn focus(leaf: &gtk::Widget) {
    // Given a stack's holder: the pane in front there.
    if stack::is_stack(leaf) {
        if let Some(front) = stack::front(leaf) {
            focus(&front);
        }
        return;
    }
    stack::bring(leaf);
    let first = FIRST_FOCUS.take(leaf).and_then(|w| w.upgrade());
    if first.is_some_and(|w| shown_in(&w, leaf) && w.grab_focus()) {
        return;
    }
    if let Some(term) = find::<vte::Terminal>(leaf) {
        term.grab_focus();
    } else if let Some(view) = find::<adw::TabView>(leaf)
        .and_then(|tabs| tabs.selected_page())
        .and_then(|page| find::<webkit::WebView>(&page.child()))
    {
        view.grab_focus();
    } else if let Some(view) = find::<insulr_compositor::AppView>(leaf).filter(|v| v.is_mapped()) {
        view.grab_focus();
    } else if let Some(view) = find::<webkit::WebView>(leaf).filter(|v| v.is_mapped()) {
        view.grab_focus();
    } else if let Some(entry) = content_of(leaf).and_then(|c| entry_shown(c.upcast_ref(), leaf)) {
        // A launcher's or picker's: what's typed goes there, not to the
        // buttons beside it.
        entry.grab_focus();
    } else if !content_of(leaf).is_some_and(|content| content.child_focus(gtk::DirectionType::TabForward)) {
        // only the header's buttons take focus
        leaf.child_focus(gtk::DirectionType::TabForward);
    }
}

/// Moves keyboard focus into what `w` holds, as `focus` does into a pane's
/// content: what a peek shows.
pub fn focus_in(w: &gtk::Widget) {
    if let Some(term) = find::<vte::Terminal>(w) {
        term.grab_focus();
    } else if let Some(view) = find::<adw::TabView>(w)
        .and_then(|tabs| tabs.selected_page())
        .and_then(|page| find::<webkit::WebView>(&page.child()))
    {
        view.grab_focus();
    } else if let Some(view) = find::<insulr_compositor::AppView>(w) {
        view.grab_focus();
    } else if let Some(view) = find::<webkit::WebView>(w) {
        view.grab_focus();
    } else {
        w.child_focus(gtk::DirectionType::TabForward);
    }
}

/// Has the next `focus` of `leaf` give `widget` the focus, once, as a new
/// browser pane's address bar on its blank page.
pub fn focus_first(leaf: &gtk::Widget, widget: &impl IsA<gtk::Widget>) {
    FIRST_FOCUS.set(leaf, widget.upcast_ref::<gtk::Widget>().downgrade());
}

/// Whether `w` shows within `leaf`: it and what holds it are visible, and
/// none is a stack's page out of sight.
fn shown_in(w: &gtk::Widget, leaf: &gtk::Widget) -> bool {
    std::iter::successors(Some(w.clone()), |w| w.parent())
        .take_while(|w| w != leaf)
        .all(|w| w.is_visible() && w.is_child_visible() && w.is_sensitive())
}

/// The first text entry under `w` that shows within `leaf`.
fn entry_shown(w: &gtk::Widget, leaf: &gtk::Widget) -> Option<gtk::Widget> {
    if w.is::<gtk::Entry>() || w.is::<gtk::SearchEntry>() {
        return shown_in(w, leaf).then(|| w.clone());
    }
    std::iter::successors(w.first_child(), |c| c.next_sibling()).find_map(|c| entry_shown(&c, leaf))
}

/// Puts `new` where `old` sits in the tree, or among the panes of its
/// stack.
pub fn replace(old: &gtk::Widget, new: &gtk::Widget) {
    let Some(parent) = old.parent() else { return };
    unfocus(old);
    if stack::swap(old, new) {
        // Among the panes of its stack, where `old` was.
    } else if let Some(strip) = parent.downcast_ref::<Strip>() {
        strip::replace(strip, old, new);
    } else if let Some(paned) = parent.downcast_ref::<gtk::Paned>() {
        if paned.start_child().as_ref() == Some(old) {
            paned.set_start_child(Some(new));
        } else {
            paned.set_end_child(Some(new));
        }
    } else if let Some(bx) = parent.downcast_ref::<gtk::Box>() {
        bx.insert_child_after(new, Some(old));
        bx.remove(old);
    }
    if let Some(root) = root_of(new) {
        renumber_soon(&root);
    }
}

/// The orientation of the dividers that moving toward `dir` crosses.
fn orientation_of(dir: Direction) -> gtk::Orientation {
    match dir {
        Direction::Left | Direction::Right => gtk::Orientation::Horizontal,
        Direction::Up | Direction::Down => gtk::Orientation::Vertical,
    }
}

/// A divider between panes.
fn new_paned(orientation: gtk::Orientation) -> gtk::Paned {
    let paned = gtk::Paned::builder()
        .orientation(orientation)
        .shrink_start_child(false)
        .shrink_end_child(false)
        .css_classes(["pane-split"])
        .build();
    // Its left pane is on the left in every language, as the keys, the
    // commands and saved layouts have it. What's in the panes keeps the
    // language's own direction.
    paned.set_direction(gtk::TextDirection::Ltr);
    paned.connect_position_notify(|paned| {
        if let Some(root) = root_of(paned.upcast_ref()) {
            renumber_soon(&root);
        }
    });
    // In an arranged tab, one dragged that isn't the main pane's is the
    // tab laid out by hand: which it is, is seen when it's dragged.
    let weak = paned.downgrade();
    on_divider_dragged(&paned, move |_| {
        if let Some(paned) = weak.upgrade() {
            placed_by_hand(&paned, true);
            arrange::dragged(&paned);
        }
    });
    equalize_on_double_click(&paned);
    paned
}

/// Splits `leaf`, putting `new` on the `dir` side of it. In a scrolling
/// tab, splitting right or left puts `new` in a column of its own beside
/// `leaf`'s. A peek is one place, so there it's stacked on `leaf`.
pub fn split(leaf: &gtk::Widget, new: &gtk::Widget, dir: Direction) {
    if root_of(leaf).is_none() && peek_holder_of(leaf).is_some() {
        return stack(leaf, new);
    }
    split_sized(leaf, new, dir, extent_along(&place_of(leaf), orientation_of(dir)));
}

/// The splits that put `n` panes, the first of them in place, in a grid of
/// columns as near square as they fit: for each, the pane that's split, the
/// new one and the side that goes on. Every column is made before the rows
/// in any, since one made later would be in the first row of the column
/// before it.
pub fn grid_splits(n: usize) -> Vec<(usize, usize, Direction)> {
    let columns = (n as f64).sqrt().ceil() as usize;
    let rows = n.div_ceil(columns.max(1)).max(1);
    let tops = (rows..n).step_by(rows).map(|top| (top - rows, top, Direction::Right));
    let below = (1..n).filter(|at| at % rows != 0).map(|at| (at - 1, at, Direction::Down));
    tops.chain(below).collect()
}

/// How long `w` is along `orientation`.
fn extent_along(w: &gtk::Widget, orientation: gtk::Orientation) -> i32 {
    if orientation == gtk::Orientation::Horizontal { w.width() } else { w.height() }
}

/// How long `w` will be toward `dir` once `place` is out of the tree, which
/// GTK says only after it has laid out what's left: what shares a split
/// with `place` gets all of it, and `w`, in there, its share of that.
fn extent_without(w: &gtk::Widget, place: &gtk::Widget, dir: Direction) -> i32 {
    let orientation = orientation_of(dir);
    let size = extent_along(w, orientation);
    let Some(paned) = place.parent().and_downcast::<gtk::Paned>().filter(|p| p.orientation() == orientation) else {
        return size;
    };
    let sibling = [paned.start_child(), paned.end_child()].into_iter().flatten().find(|child| child != place);
    let Some(sibling) = sibling.filter(|sibling| w == sibling || w.is_ancestor(sibling)) else { return size };
    match extent_along(&sibling, orientation) {
        0 => size,
        before => (f64::from(size) * f64::from(extent(&paned)) / f64::from(before)).round() as i32,
    }
}

/// Splits `leaf` as `split` does, half and half, where it's `size` long, or
/// about to be: 0 when that isn't known yet, as in a tab that has yet to be
/// shown.
fn split_sized(leaf: &gtk::Widget, new: &gtk::Widget, dir: Direction, size: i32) {
    crate::glide::opened(new, leaf, dir);
    let kept = focus_kept(leaf);
    // In an arranged tab, the arrangement places it: after `leaf`.
    if let Some(root) = root_of(leaf).filter(arrange::places) {
        // Of a stack that comes whole, the pane in front: an arrangement
        // that stacks its panes itself takes them out of it.
        let front = stack::front(new).filter(|_| stack::is_stack(new)).unwrap_or_else(|| new.clone());
        arrange::add(&root, leaf, new);
        focus_new(&front, kept);
        return;
    }
    let orientation = orientation_of(dir);
    // The whole stack, when `leaf` is in one.
    let place = place_of(leaf);
    let leaf = &place;
    if orientation == gtk::Orientation::Horizontal
        && let Some((strip, column)) = strip::column_of(leaf)
    {
        let after = match dir {
            Direction::Right => Some(column.clone()),
            _ => column.prev_sibling(),
        };
        strip::insert(&strip, new, after.as_ref(), strip::new_width(&strip));
        if let Some(root) = root_of(leaf) {
            renumber_soon(&root);
        }
        focus_new(new, kept);
        return;
    }
    let paned = new_paned(orientation);
    replace(leaf, paned.upcast_ref());
    let (start, end) = match dir {
        Direction::Right | Direction::Down => (leaf, new),
        Direction::Left | Direction::Up => (new, leaf),
    };
    paned.set_start_child(Some(start));
    paned.set_end_child(Some(end));
    if size > 0 {
        paned.set_position(size / 2);
    }
    let root = root_of(leaf);
    // Without a position, GTK would divide it by the least each side takes,
    // and a tab out of sight may be of another size once it's shown.
    if size == 0 || !root.as_ref().is_some_and(|root| root.is_mapped()) {
        share_soon(&paned, 0.5, 0);
    }
    if let Some(root) = root {
        renumber_soon(&root);
        even_out_soon(&root);
    }
    focus_new(new, kept);
}

/// Removes a leaf, letting its sibling take the space. Returns false when
/// it's the tab's last pane (the caller should close the tab instead).
pub fn remove(leaf: &gtk::Widget) -> bool {
    // What's left of an arranged tab is laid out again, the focus staying
    // where it is unless `leaf` had it.
    if let Some(root) = root_of(leaf).filter(arrange::places) {
        return arrange::remove(&root, leaf);
    }
    remove_from_tree(leaf)
}

fn remove_from_tree(leaf: &gtk::Widget) -> bool {
    let root = root_of(leaf);
    // One pane of a stack: the one after it comes forward when it was in
    // front, with the focus if it had it.
    let others: Vec<gtk::Widget> = stacked(leaf).into_iter().filter(|pane| pane != leaf).collect();
    if let Some(other) = others.first() {
        let focused = focus_within(leaf) || (front_of(leaf) == *leaf && leaf.has_css_class("active"));
        stack::take(leaf);
        if focused {
            focus(&front_of(other));
        }
        if let Some(root) = root {
            renumber_soon(&root);
        }
        return true;
    }
    // A column of a scrolling tab: the one beside it gets the focus.
    if let Some(strip) = leaf.parent().and_downcast::<Strip>() {
        // Among the columns: the strip's scrollbar is a child of it too.
        let columns = strip::children(strip.upcast_ref());
        let at = columns.iter().position(|c| c == leaf).unwrap_or_default();
        let next = columns.get(at + 1).or_else(|| columns.get(at.checked_sub(1)?));
        let Some(next) = next.cloned() else { return false };
        unfocus(leaf);
        leaf.unparent();
        restore(strip.upcast_ref());
        if let Some(first) = leaves(&next).into_iter().next() {
            focus(&first);
        }
        if let Some(root) = root {
            renumber_soon(&root);
        }
        return true;
    }
    let Some(paned) = leaf.parent().and_downcast::<gtk::Paned>() else { return false };
    let sibling = if paned.start_child().as_ref() == Some(leaf) { paned.end_child() } else { paned.start_child() };
    let Some(sibling) = sibling else { return false };
    // Whichever of the two has the focus: both leave the divider.
    unfocus(paned.upcast_ref());
    paned.set_start_child(gtk::Widget::NONE);
    paned.set_end_child(gtk::Widget::NONE);
    replace(paned.upcast_ref(), &sibling);
    restore(&sibling);
    if let Some(next) = leaves(&sibling).into_iter().next() {
        focus(&next);
    }
    if let Some(root) = root {
        renumber_soon(&root);
        even_out_soon(&root);
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Each leaf's share of the tab in 0..1 coordinates, from the tree itself
/// (see `share_of`), so the order doesn't depend on whether GTK has
/// allocated the panes yet. A divider still to be given its share counts
/// as there already: in a window that's covered or minimized, which draws
/// no frames, a new tab isn't laid out until the window is seen again.
fn layout(w: &gtk::Widget, rect: Rect, out: &mut Vec<(gtk::Widget, Rect)>) {
    if is_leaf(w) {
        out.push((w.clone(), rect));
        return;
    }
    if stack::is_stack(w) {
        out.extend(stack::front(w).map(|front| (front, rect)));
        return;
    }
    if w.is::<Strip>() {
        for (column, x, width) in strip::places(w) {
            layout(&column, Rect { x: rect.x + rect.w * x, w: rect.w * width, ..rect }, out);
        }
        return;
    }
    if let Some(paned) = w.downcast_ref::<gtk::Paned>() {
        let horizontal = paned.orientation() == gtk::Orientation::Horizontal;
        let ratio = share_of(paned).clamp(0.05, 0.95);
        let (a, b) = if horizontal {
            (Rect { w: rect.w * ratio, ..rect }, Rect { x: rect.x + rect.w * ratio, w: rect.w * (1.0 - ratio), ..rect })
        } else {
            (Rect { h: rect.h * ratio, ..rect }, Rect { y: rect.y + rect.h * ratio, h: rect.h * (1.0 - ratio), ..rect })
        };
        if let Some(c) = paned.start_child() {
            layout(&c, a, out);
        }
        if let Some(c) = paned.end_child() {
            layout(&c, b, out);
        }
        return;
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        layout(&c, rect, out);
        child = c.next_sibling();
    }
}

/// The side a split along `leaf`'s longer side opens on: the right when
/// it's wider than it's tall, by its size on screen, else below.
pub fn longer_side(leaf: &gtk::Widget) -> Direction {
    let place = place_of(leaf);
    side_for(place.width(), place.height())
}

/// The longer side of a pane `width` by `height`, as [`longer_side`].
pub fn side_for(width: i32, height: i32) -> Direction {
    if width > height { Direction::Right } else { Direction::Down }
}

/// `place`, with a split along the longer side made a split to that side
/// of `beside`, or to the right of nothing.
pub fn sided(place: insulr_core::asked::Place, beside: Option<&gtk::Widget>) -> insulr_core::asked::Place {
    use insulr_core::asked::Place;
    match place {
        Place::SplitAuto => Place::Split(beside.map_or(Direction::Right, longer_side)),
        place => place,
    }
}

/// The one of `rects` beside `rects[i]` on side `dir`, as [`neighbor`]
/// picks it on screen, for rects in shares of their tab.
pub fn beside_in(rects: &[Rect], i: usize, dir: Direction) -> Option<usize> {
    // In whole ten-thousandths, so that panes meeting at a corner don't
    // overlap by a rounding error, and pick_neighbor's slack is one of them.
    let scaled = |r: &Rect| {
        let (x, y) = ((r.x * 1e4).round(), (r.y * 1e4).round());
        Rect { x, y, w: ((r.x + r.w) * 1e4).round() - x, h: ((r.y + r.h) * 1e4).round() - y }
    };
    let others: Vec<usize> = (0..rects.len()).filter(|&j| j != i).collect();
    let candidates: Vec<Rect> = others.iter().map(|&j| scaled(&rects[j])).collect();
    pick_neighbor(scaled(&rects[i]), &candidates, dir).map(|k| others[k])
}

/// Leaves of a tab in pane-number order (see [`reading_order`]).
pub fn ordered(root: &gtk::Widget) -> Vec<gtk::Widget> {
    let mut placed = Vec::new();
    layout(&pane_tree(root), Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, &mut placed);
    let rects: Vec<Rect> = placed.iter().map(|(_, r)| *r).collect();
    reading_order(&rects).into_iter().map(|i| placed[i].0.clone()).collect()
}

/// Indices of `rects` in reading order by their top-left corners: rows
/// from the top, each from the left. Tops within [`ROW_SLACK`] of a row's
/// first count as that row, so dividers dragged slightly out of line don't
/// reorder a grid: a 2x2 grid is 1 2 over 3 4, and a left pane beside two
/// stacked ones is 1, then 2 over 3.
pub fn reading_order(rects: &[Rect]) -> Vec<usize> {
    let mut by_top: Vec<usize> = (0..rects.len()).collect();
    by_top.sort_by(|&a, &b| rects[a].y.total_cmp(&rects[b].y).then(rects[a].x.total_cmp(&rects[b].x)));
    let mut row = vec![0; rects.len()];
    let mut row_top = f64::NEG_INFINITY;
    let mut current = 0;
    for &i in &by_top {
        if rects[i].y - row_top > ROW_SLACK {
            if row_top.is_finite() {
                current += 1;
            }
            row_top = rects[i].y;
        }
        row[i] = current;
    }
    let mut order = by_top;
    order.sort_by(|&a, &b| row[a].cmp(&row[b]).then(rects[a].x.total_cmp(&rects[b].x)));
    order
}

/// How far apart (as a share of the tab's height) two panes' tops can be
/// and still be numbered as one row.
const ROW_SLACK: f64 = 0.05;

/// Updates the pane numbers once GTK has had a chance to lay the tab out,
/// and the sync buttons of panes that came from another tab.
pub fn renumber_soon(root: &gtk::Widget) {
    let root = root.downgrade();
    glib::idle_add_local_once(move || {
        let Some(root) = root.upgrade() else { return };
        // An arranged tab whose panes have come or gone is laid out again.
        arrange::keep(&root);
        for (i, leaf) in ordered(&root).iter().enumerate() {
            // Those behind it have its number, for when they come forward.
            for pane in stacked(leaf) {
                if let Some(label) = header_part::<gtk::Label>(&pane, "pane-number") {
                    label.set_label(&format!("{}:", i + 1));
                    spoken::set_number(&pane, i + 1);
                    let place = gettext!("Pane {n} of this tab", n = i + 1);
                    let place = shortcuts::digit_hinted(place, "go-to-pane", i + 1);
                    // Translators: {id} is a number, by which `insulr` knows
                    // the pane.
                    let known = id(&pane).map(|id| gettext!("To insulr commands it's pane {id}", id));
                    let tip: Vec<String> = std::iter::once(place).chain(known).collect();
                    label.set_tooltip_text(Some(&i18n::notes(&tip)));
                }
            }
        }
        show_sync(&root);
        mark_maximized(&root);
        // What its panes' agents are doing, as its panes come and go.
        crate::window::mark_tab(&root);
        crate::events::look_soon();
    });
}

/// Has a screen reader know the number of `leaf`, a pane just put in place,
/// before `renumber_soon` does: it reads that as the focus comes.
fn number_now(leaf: &gtk::Widget) {
    if let Some(n) = number(leaf) {
        spoken::set_number(leaf, n);
    }
}

/// `leaf`'s number in its tab, as its header shows it: its stack's, which
/// the panes of a stack have alike.
pub fn number(leaf: &gtk::Widget) -> Option<usize> {
    let front = front_of(leaf);
    ordered(&root_of(leaf)?).iter().position(|l| *l == front).map(|i| i + 1)
}

/// The nearest leaf in `dir` from `leaf`, by on-screen geometry.
pub fn neighbor(leaf: &gtk::Widget, dir: Direction) -> Option<gtk::Widget> {
    let root = root_of(leaf)?;
    let tree = pane_tree(&root);
    let bounds = |w: &gtk::Widget| {
        let b = w.compute_bounds(&tree).unwrap_or_else(graphene::Rect::zero);
        Rect { x: b.x() as f64, y: b.y() as f64, w: b.width() as f64, h: b.height() as f64 }
    };
    let candidates: Vec<gtk::Widget> = leaves(&root).into_iter().filter(|w| w != leaf && w.is_visible()).collect();
    let rects: Vec<Rect> = candidates.iter().map(bounds).collect();
    pick_neighbor(bounds(leaf), &rects, dir).map(|i| candidates[i].clone())
}

/// Among `candidates` beyond `here`'s edge in `dir` and overlapping it on
/// the other axis: the closest along `dir`, then the top-most (moving
/// left/right) or left-most (moving up/down).
pub fn pick_neighbor(here: Rect, candidates: &[Rect], dir: Direction) -> Option<usize> {
    const SLACK: f64 = 1.0;
    candidates
        .iter()
        .enumerate()
        .filter_map(|(i, b)| {
            let (gap, overlap, cross) = match dir {
                Direction::Left => (here.x - (b.x + b.w), overlaps(b.y, b.h, here.y, here.h), b.y),
                Direction::Right => (b.x - (here.x + here.w), overlaps(b.y, b.h, here.y, here.h), b.y),
                Direction::Up => (here.y - (b.y + b.h), overlaps(b.x, b.w, here.x, here.w), b.x),
                Direction::Down => (b.y - (here.y + here.h), overlaps(b.x, b.w, here.x, here.w), b.x),
            };
            (gap >= -SLACK && overlap).then_some((gap.max(0.0), cross, i))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)))
        .map(|(_, _, i)| i)
}

fn overlaps(a: f64, alen: f64, b: f64, blen: f64) -> bool {
    a < b + blen && b < a + alen
}

/// The divider that moving `leaf`'s edge toward `dir` moves: the one on
/// that side of it, else the one on the other side; the nearest first.
pub fn divider_toward(leaf: &gtk::Widget, dir: Direction) -> Option<gtk::Paned> {
    let grows = matches!(dir, Direction::Right | Direction::Down);
    let mut other = None;
    let mut w = place_of(leaf);
    while let Some(paned) = w.parent().and_downcast::<gtk::Paned>() {
        if paned.orientation() == orientation_of(dir) {
            if (paned.start_child().as_ref() == Some(&w)) == grows {
                return Some(paned);
            }
            other.get_or_insert_with(|| paned.clone());
        }
        w = paned.upcast();
    }
    other
}

/// Has `columns` fit across the tab whose root is `root` while it scrolls
/// sideways, or with `None`, as many as its window has: each column it has
/// now takes that share of it, and each new one does.
pub fn set_scroll_columns(root: &gtk::Widget, columns: Option<u32>) {
    strip::set_across(root, columns);
    if let Some(strip) = pane_tree(root).first_child().and_downcast::<Strip>() {
        strip::widen_all(&strip, strip::new_width(root));
    }
    crate::window::arrangement_changed(root);
}

/// How many columns fit across the tab whose root is `root` while it
/// scrolls sideways, where it has a number of its own.
pub fn scroll_columns(root: &gtk::Widget) -> Option<u32> {
    strip::across(root)
}

/// Whether the tab whose root is `root` scrolls sideways (see `strip`).
pub fn scrolls(root: &gtk::Widget) -> bool {
    pane_tree(root).first_child().is_some_and(|c| c.is::<Strip>())
}

/// Makes the tab whose root is `root` scroll sideways, its panes side by
/// side becoming columns as wide as they are, or stop, its columns side by
/// side again in equal shares.
pub fn set_scrolling(root: &gtk::Widget, on: bool) {
    // An arrangement places its panes no more.
    if arrange::places(root) {
        let to = if on { crate::settings::Arrangement::Scroll } else { crate::settings::Arrangement::Manual };
        arrange::arrange(root, Arranged::of(to, arranged(root)));
        return;
    }
    let Some(tree) = pane_tree(root).downcast::<gtk::Box>().ok() else { return };
    let Some(top) = tree.first_child() else { return };
    if top.is::<Strip>() == on {
        return;
    }
    restore(root);
    let typing = tree.root().and_then(|window| window.focus()).filter(|focus| focus.is_ancestor(&tree));
    let active = every(root).into_iter().find(|leaf| leaf.has_css_class("active"));
    unfocus(tree.upcast_ref());
    let width = tree.width().max(1) as f64;
    tree.remove(&top);
    if on {
        let strip = Strip::new();
        let columns = side_by_side(top);
        let n = columns.len();
        let mut after: Option<gtk::Widget> = None;
        for column in columns {
            let share = match n {
                1 => strip::new_width(root),
                _ if column.width() > 0 => column.width() as f64 / width,
                _ => 1.0 / n as f64,
            };
            strip::insert(&strip, &column, after.as_ref(), share);
            after = Some(column);
        }
        tree.append(&strip);
    } else {
        let columns = strip::children(&top);
        for column in &columns {
            column.unparent();
        }
        let mut columns = columns.into_iter().rev();
        let Some(mut joined) = columns.next() else { return };
        for column in columns {
            let paned = new_paned(gtk::Orientation::Horizontal);
            paned.set_start_child(Some(&column));
            paned.set_end_child(Some(&joined));
            joined = paned.upcast();
        }
        tree.append(&joined);
        let root = root.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(root) = root.upgrade() {
                equalize_all(&root);
            }
        });
    }
    // What had the focus has it again: a pane's terminal, or the entry
    // someone was typing in.
    if let Some(typing) = typing
        && !(typing.is_ancestor(&tree) && typing.grab_focus())
        && let Some(active) = &active
    {
        focus(active);
    }
    mark_maximized(root);
    renumber_soon(root);
}

/// The panes or stacks that dividers side by side separate in `w`, taken
/// out of them, left to right.
fn side_by_side(w: gtk::Widget) -> Vec<gtk::Widget> {
    let Some(paned) = w.downcast_ref::<gtk::Paned>().filter(|p| p.orientation() == gtk::Orientation::Horizontal) else {
        return vec![w];
    };
    let (start, end) = (paned.start_child(), paned.end_child());
    paned.set_start_child(gtk::Widget::NONE);
    paned.set_end_child(gtk::Widget::NONE);
    start.into_iter().chain(end).flat_map(side_by_side).collect()
}

/// Steps the width of the column `leaf` is in, in a scrolling tab, through
/// a third, half, two thirds and all of the tab. False when it isn't in
/// one.
pub fn step_column_width(leaf: &gtk::Widget) -> bool {
    // In a tab arranged with a main pane, that pane's share of the tab,
    // through the widths short of all of it.
    if let Some(root) = root_of(leaf).filter(|root| arranged(root).arrangement.has_main() && arrange::places(root)) {
        let now = arranged(&root).share;
        let mut next = strip::next_width(leaf, now);
        if next > *arrange::SHARES.end() {
            next = strip::next_width(leaf, 0.0);
        }
        return arrange::set_share(&root, next);
    }
    let Some((strip, column)) = strip::column_of(leaf) else { return false };
    strip::settle(&strip);
    strip::set_width(&column, strip::next_width(&strip, strip::width(&column)));
    strip.reveal(&column);
    true
}

/// Moves the edge of the column `leaf` is in toward `dir`, in a scrolling
/// tab. False when it isn't in one, or `dir` is up or down.
pub fn nudge_column(leaf: &gtk::Widget, dir: Direction) -> bool {
    let Some((strip, column)) = strip::column_of(leaf) else { return false };
    let step = match dir {
        Direction::Right => NUDGE,
        Direction::Left => -NUDGE,
        Direction::Up | Direction::Down => return false,
    };
    strip::settle(&strip);
    strip::set_width(&column, strip::width(&column) + step);
    strip.reveal(&column);
    true
}

/// How far a keyboard resize moves a divider, as a share of its paned.
const NUDGE: f64 = 0.04;

/// Moves `paned`'s divider a step toward `dir`.
pub fn nudge(paned: &gtk::Paned, dir: Direction) {
    // In an arranged tab, only the main pane's divider is the
    // arrangement's to move.
    if let Some(root) = root_of(paned.upcast_ref()).filter(|root| !arrange::is_main_divider(root, paned)) {
        arrange::overrule(&root);
    }
    let toward = if matches!(dir, Direction::Right | Direction::Down) { 1.0 } else { -1.0 };
    placed_by_hand(paned, true);
    // Still to be given its share, as in a tab out of sight.
    if let Some((share, _)) = pending_share(paned) {
        share_soon(paned, (share + toward * NUDGE).clamp(0.0, 1.0), 0);
        return;
    }
    let extent = extent(paned);
    let step = (f64::from(extent) * NUDGE).round().max(8.0) * toward;
    paned.set_position((paned.position() + step as i32).clamp(0, extent));
}

fn extent(paned: &gtk::Paned) -> i32 {
    extent_along(paned.upcast_ref(), paned.orientation())
}

/// How wide the divider between the two sides of `paned` is, as GTK works
/// it out. What the sides leave of the paned is more: a widget's own size
/// is without its border, which a pane has.
fn divider_width(paned: &gtk::Paned) -> i32 {
    let mut child = paned.first_child();
    while let Some(c) = child {
        if c.css_name() == "separator" {
            return c.measure(paned.orientation(), -1).0;
        }
        child = c.next_sibling();
    }
    0
}

/// The dividers under `w`, each before those inside it.
fn dividers(w: &gtk::Widget, out: &mut Vec<gtk::Paned>) {
    if is_leaf(w) || stack::is_stack(w) {
        return;
    }
    if let Some(paned) = w.downcast_ref::<gtk::Paned>() {
        out.push(paned.clone());
    }
    let mut child = w.first_child();
    while let Some(c) = child {
        dividers(&c, out);
        child = c.next_sibling();
    }
}

/// Whether the panes of the tab whose root is `root` have the shares
/// `equalize_all` would give them, near enough to look it. A tab not laid
/// out yet, or with a pane maximized, counts as having them.
pub fn is_equalized(root: &gtk::Widget) -> bool {
    if arrange::places(root) {
        let (now, then) = (arrange::arranged(root), arrange::defaults(root));
        return !now.arrangement.has_main() || (now.share - then.share).abs() < 0.01;
    }
    // A scrolling tab's columns as wide as each other, whether or not
    // they all fit.
    if let Some(strip) = pane_tree(root).first_child().and_downcast::<Strip>() {
        let widths: Vec<f64> = strip::children(strip.upcast_ref()).iter().map(strip::width).collect();
        if widths.iter().any(|width| (width - widths[0]).abs() > 0.01) {
            return false;
        }
    }
    let mut all = Vec::new();
    dividers(&pane_tree(root), &mut all);
    all.iter()
        .filter(|paned| {
            !paned.parent().and_downcast::<gtk::Paned>().is_some_and(|p| p.orientation() == paned.orientation())
        })
        .all(run_is_even)
}

/// Whether the dividers of the run `top` heads are where `equalize_run`
/// would put them, give or take a pixel or two.
fn run_is_even(top: &gtk::Paned) -> bool {
    let orientation = top.orientation();
    let (Some(start), Some(end)) = (top.start_child(), top.end_child()) else { return true };
    if !start.is_visible() || !end.is_visible() || !laid_out(top) {
        return true;
    }
    positions_even(top, orientation, extent(top), run_length(top.upcast_ref(), orientation), divider_width(top))
}

/// As `set_positions` puts them: each divider of the run from `paned`,
/// `total` long with `items` panes or stacks, at its share, and those
/// inside it at theirs of what it has.
fn positions_even(paned: &gtk::Paned, orientation: gtk::Orientation, total: i32, items: usize, divider: i32) -> bool {
    let Some(start) = paned.start_child() else { return true };
    let wanted = divider_position(run_length(&start, orientation), total, items, divider);
    if (paned.position() - wanted).abs() > 2 {
        return false;
    }
    [paned.start_child(), paned.end_child()].into_iter().flatten().all(|child| {
        match child.downcast::<gtk::Paned>().ok().filter(|p| p.orientation() == orientation) {
            Some(inner) => {
                let items = run_length(inner.upcast_ref(), orientation);
                positions_even(&inner, orientation, extent(&inner), items, divider)
            }
            None => true,
        }
    })
}

/// Gives every pane in the tab the same share of its row, or its column.
pub fn equalize_all(root: &gtk::Widget) {
    // An arranged tab's panes have equal shares but for its main pane,
    // which has the share it starts with again.
    if arrange::places(root) {
        arrange::set_share(root, arrange::defaults(root).share);
        return;
    }
    // A scrolling tab's columns fit in it, side by side.
    if let Some(strip) = pane_tree(root).first_child().and_downcast::<Strip>() {
        strip::equalize(&strip);
    }
    let mut all = Vec::new();
    dividers(&pane_tree(root), &mut all);
    for paned in all {
        let in_run =
            paned.parent().and_downcast::<gtk::Paned>().is_some_and(|p| p.orientation() == paned.orientation());
        if !in_run {
            equalize_run(&paned);
        }
    }
}

/// Does what `equalize_all` does once GTK has laid out the dividers that
/// are new in the tab: their panes have no sizes to share before that.
pub fn equalize_soon(root: &gtk::Widget) {
    let weak = root.downgrade();
    let frames = Cell::new(0);
    pane_tree(root).add_tick_callback(move |tree, _| {
        frames.set(frames.get() + 1);
        let mut all = Vec::new();
        dividers(tree, &mut all);
        if !all.iter().all(settled) && frames.get() < 10 {
            return glib::ControlFlow::Continue;
        }
        if let Some(root) = weak.upgrade() {
            equalize_all(&root);
        }
        glib::ControlFlow::Break
    });
}

/// Turns the panes of the tab whose root is `root` a quarter turn,
/// clockwise or the other way, as Terminator does: panes side by side end
/// up one above the other, and those one above the other side by side,
/// each keeping its share. A tab that scrolls sideways stops, its columns
/// becoming rows, as columns only stand side by side. A tab whose
/// arrangement places its panes keeps it: its main pane goes to the next
/// side, or without one, each pane moves along one place. False when it
/// has no panes.
pub fn rotate(root: &gtk::Widget, clockwise: bool) -> bool {
    // In a tab arranged with a main pane, that pane goes to the next side,
    // and in a grid or a monocle each pane moves along one place.
    if arrange::places(root) {
        return arrange::turn(root, clockwise) || arrange::shift(root, clockwise);
    }
    let Some(tree) = pane_tree(root).downcast::<gtk::Box>().ok() else { return false };
    let Some(top) = tree.first_child() else { return false };
    restore(root);
    if top.is::<Strip>() {
        let columns = strip::children(&top);
        let widths: Vec<f64> = columns.iter().map(strip::width).collect();
        for column in &columns {
            column.unparent();
            turn(column, clockwise);
        }
        tree.remove(&top);
        let mut rows: Vec<(f64, gtk::Widget)> = widths.into_iter().zip(columns).collect();
        // Clockwise, the first column is the top row.
        if !clockwise {
            rows.reverse();
        }
        if let Some(joined) = chain(rows, gtk::Orientation::Vertical) {
            tree.append(&joined);
        }
    } else {
        turn(&top, clockwise);
    }
    mark_maximized(root);
    renumber_soon(root);
    true
}

/// Turns `w` and what's in it a quarter turn (see `rotate`).
fn turn(w: &gtk::Widget, clockwise: bool) {
    let Some(paned) = w.downcast_ref::<gtk::Paned>() else { return };
    for child in [paned.start_child(), paned.end_child()].into_iter().flatten() {
        turn(&child, clockwise);
    }
    let share = share_of(paned);
    let across = paned.orientation() == gtk::Orientation::Horizontal;
    // Clockwise the left goes to the top and the top to the right: the
    // parts of those one above the other change places.
    let swap = across != clockwise;
    if swap {
        let (start, end) = (paned.start_child(), paned.end_child());
        paned.set_start_child(gtk::Widget::NONE);
        paned.set_end_child(gtk::Widget::NONE);
        paned.set_start_child(end.as_ref());
        paned.set_end_child(start.as_ref());
    }
    paned.set_orientation(if across { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
    // Once it has its size the other way: until then GTK scales where the
    // divider is by the new size over the old, which was along the other
    // side.
    share_soon(paned, if swap { 1.0 - share } else { share }, 1);
}

/// `parts` one after another along `orientation`, each with its share of
/// all of them: each but the last the start of a divider, whose end has
/// the rest.
fn chain(parts: Vec<(f64, gtk::Widget)>, orientation: gtk::Orientation) -> Option<gtk::Widget> {
    let mut parts = parts.into_iter().rev();
    let (mut rest, mut joined) = {
        let (share, last) = parts.next()?;
        (share.max(0.01), last)
    };
    for (share, part) in parts {
        let share = share.max(0.01);
        rest += share;
        let paned = new_paned(orientation);
        paned.set_start_child(Some(&part));
        paned.set_end_child(Some(&joined));
        share_soon(&paned, share / rest, 0);
        joined = paned.upcast();
    }
    Some(joined)
}

/// `paned`'s divider's share of it: the one it's still to be given, when
/// there's one, else where it is. Until it's given its share, where it is
/// is somewhere on the way, as when a held key turns a tab again and
/// again faster than the frames come.
fn share_of(paned: &gtk::Paned) -> f64 {
    if let Some((share, _)) = pending_share(paned) {
        return share;
    }
    let size = extent(paned);
    if size > 0 { (f64::from(paned.position()) / f64::from(size)).clamp(0.05, 0.95) } else { 0.5 }
}

/// How many pixels along the paned `paned` was made from was, when it was
/// made from one (see `build`), else 0.
fn extent_before(paned: &gtk::Paned) -> i32 {
    BEFORE.get(paned).unwrap_or(0)
}

/// The share `paned`'s divider is still to be given, and the number of
/// what's to give it.
fn pending_share(paned: &gtk::Paned) -> Option<(f64, u64)> {
    SHARE.get(paned)
}

/// Puts `paned`'s divider `share` of the way along once it has a size,
/// and `frames` frames have passed, unless it's to have another share by
/// then.
fn share_soon(paned: &gtk::Paned, share: f64, frames: u32) {
    thread_local! {
        static NEXT: Cell<u64> = const { Cell::new(1) };
    }
    let number = NEXT.with(|next| next.replace(next.get() + 1));
    SHARE.set(paned, (share, number));
    let frames = Cell::new(frames);
    paned.add_tick_callback(move |paned, _| {
        if pending_share(paned).is_none_or(|(_, latest)| latest != number) {
            return glib::ControlFlow::Break;
        }
        if frames.get() > 0 {
            frames.set(frames.get() - 1);
            return glib::ControlFlow::Continue;
        }
        let size = extent(paned);
        if size <= 1 {
            return glib::ControlFlow::Continue;
        }
        paned.set_position((f64::from(size) * share).round() as i32);
        SHARE.remove(paned);
        glib::ControlFlow::Break
    });
}

/// Where a tab's dividers were, to put them back.
pub struct Dividers(Vec<(glib::WeakRef<gtk::Paned>, i32, i32)>);

impl Dividers {
    pub fn of(root: &gtk::Widget) -> Dividers {
        let mut all = Vec::new();
        dividers(&pane_tree(root), &mut all);
        Dividers(all.iter().map(|p| (p.downgrade(), p.position(), extent(p))).collect())
    }

    /// Puts them back, outer ones first. GTK scales a divider's position
    /// as its paned changes size, so an inner one is put back once its
    /// paned has its old size again.
    pub fn restore(&self) {
        for (paned, position, size) in &self.0 {
            let Some(paned) = paned.upgrade() else { continue };
            let (position, size) = (*position, *size);
            if extent(&paned) == size {
                paned.set_position(position);
                continue;
            }
            let frames = Cell::new(0);
            paned.add_tick_callback(move |paned, _| {
                frames.set(frames.get() + 1);
                if (extent(paned) - size).abs() > 1 && frames.get() < 10 {
                    return glib::ControlFlow::Continue;
                }
                paned.set_position(position);
                glib::ControlFlow::Break
            });
        }
    }
}

/// The shape of the tab whose root is `root`, where `pane` says what a
/// pane is when it's one to bring back.
pub fn shape(root: &gtk::Widget, pane: &dyn Fn(&gtk::Widget) -> Option<Shape>) -> Option<Shape> {
    shape_of(&pane_tree(root).first_child()?, pane)
}

fn shape_of(w: &gtk::Widget, pane: &dyn Fn(&gtk::Widget) -> Option<Shape>) -> Option<Shape> {
    if is_leaf(w) {
        let mut shape = pane(w)?;
        let labels = labels(w);
        if !labels.is_empty() {
            shape = Shape::Labeled { labels, pane: Box::new(shape) };
        }
        if let Some(by) = opener(w) {
            shape = Shape::Opened { by, pane: Box::new(shape) };
        }
        if let Some(color) = color(w) {
            shape = Shape::Colored { color, pane: Box::new(shape) };
        }
        return Some(match name(w) {
            Some(name) => Shape::Named { name, pane: Box::new(shape) },
            None => shape,
        });
    }
    if w.is::<Strip>() {
        let columns: Vec<(f64, Shape)> = strip::children(w)
            .iter()
            .filter_map(|column| Some((strip::width(column), shape_of(column, pane)?)))
            .collect();
        return (!columns.is_empty()).then_some(Shape::Columns(columns));
    }
    if stack::is_stack(w) {
        let front = stack::front(w);
        let kept: Vec<(usize, bool, Shape)> = stack::members(w)
            .iter()
            .enumerate()
            .filter_map(|(i, member)| Some((i, Some(member) == front.as_ref(), shape_of(member, pane)?)))
            .collect();
        let front = kept.iter().position(|(_, in_front, _)| *in_front).unwrap_or(0);
        let places: Vec<usize> = kept.iter().map(|(i, ..)| *i).collect();
        let under = kept_parents(&stack::tree(w), &places);
        return stacked_shape(front, stack::placement(w), under, kept.into_iter().map(|(.., shape)| shape).collect());
    }
    let paned = w.downcast_ref::<gtk::Paned>()?;
    let first = paned.start_child().and_then(|c| shape_of(&c, pane));
    let second = paned.end_child().and_then(|c| shape_of(&c, pane));
    let (first, second) = match (first, second) {
        (Some(first), Some(second)) => (first, second),
        (one, other) => return one.or(other),
    };
    // One that hasn't been given its share yet, as in a tab that was never
    // shown, is as it was made: where it is says nothing yet.
    let (share, size) = match (pending_share(paned), extent(paned)) {
        (Some((share, _)), size) => (share, if size > 0 { size } else { extent_before(paned) }),
        (None, size) if size > 0 => ((f64::from(paned.position()) / f64::from(size)).clamp(0.05, 0.95), size),
        (None, _) => (0.5, 0),
    };
    Some(Shape::Split {
        down: paned.orientation() == gtk::Orientation::Vertical,
        share,
        extent: size,
        first: Box::new(first),
        second: Box::new(second),
    })
}

/// The panes of `shape` laid out as it says, for a tab's root to hold,
/// where `pane` makes each pane. `None` when it makes none.
pub fn build(shape: &Shape, pane: &mut dyn FnMut(&Shape) -> Option<gtk::Widget>) -> Option<gtk::Widget> {
    match shape {
        Shape::Terminal(_)
        | Shape::Viewer(_)
        | Shape::Planned(_)
        | Shape::App { .. }
        | Shape::Far { .. }
        | Shape::Other(_) => pane(shape),
        Shape::Named { name, pane: inner } => {
            let leaf = build(inner, pane)?;
            // Shown at once, for its tab to take.
            if is_leaf(&leaf) {
                NAME.set(&leaf, name.clone());
                relabel(&leaf);
            }
            Some(leaf)
        }
        Shape::Colored { color, pane: inner } => {
            let leaf = build(inner, pane)?;
            if is_leaf(&leaf) {
                set_color(&leaf, Some(color));
            }
            Some(leaf)
        }
        Shape::Opened { by, pane: inner } => {
            let leaf = build(inner, pane)?;
            if is_leaf(&leaf) {
                mark_opener(&leaf, Some(by));
            }
            Some(leaf)
        }
        Shape::Labeled { labels, pane: inner } => {
            let leaf = build(inner, pane)?;
            if is_leaf(&leaf) {
                mark_labels(&leaf, labels.clone());
            }
            Some(leaf)
        }
        Shape::Split { down, share, extent: before, first, second } => {
            let (first, second) = match (build(first, pane), build(second, pane)) {
                (Some(first), Some(second)) => (first, second),
                (one, other) => return one.or(other),
            };
            let paned = new_paned(if *down { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
            paned.set_start_child(Some(&first));
            paned.set_end_child(Some(&second));
            // Its divider goes where it was once the paned has a size.
            // Until then it's where it was in a paned of the size it had,
            // which is right from the first frame in a window the same
            // size, so the panes aren't laid out twice.
            if *before > 0 {
                paned.set_position((f64::from(*before) * share).round() as i32);
                BEFORE.set(&paned, *before);
            }
            share_soon(&paned, *share, 0);
            Some(paned.upcast())
        }
        Shape::Columns(columns) => {
            let strip = Strip::new();
            let mut after: Option<gtk::Widget> = None;
            for (share, column) in columns {
                let Some(column) = build(column, pane) else { continue };
                strip::insert(&strip, &column, after.as_ref(), *share);
                after = Some(column);
            }
            after.is_some().then(|| strip.upcast())
        }
        Shape::Stack { front, tabs, under, panes } => {
            // The one in front, else the one made after it, else the last.
            let made: Vec<(usize, gtk::Widget)> = panes
                .iter()
                .enumerate()
                .filter_map(|(i, inner)| Some((i, build(inner, pane)?)))
                .filter(|(_, leaf)| is_leaf(leaf))
                .collect();
            let front = made.iter().position(|(i, _)| i >= front).unwrap_or(made.len().saturating_sub(1));
            let places: Vec<usize> = made.iter().map(|(i, _)| *i).collect();
            let under = kept_parents(under, &places);
            let mut made: Vec<gtk::Widget> = made.into_iter().map(|(_, leaf)| leaf).collect();
            match made.len() {
                0 => None,
                1 => made.pop(),
                _ => stack::build(&made, &under, front, *tabs),
            }
        }
    }
}

/// Brings the panes of the tab whose root is `root` in line with `shape`
/// where that takes no pane from its place: a divider's share, a pane's
/// name and color and the terminal that opened it, a column's width, and
/// which pane of a stack is in front. `pane` says what a pane is, as for
/// `shape`. False when `shape` lays other panes out, or the same ones
/// another way, which takes `dismantle` and `plant`: nothing is changed
/// then.
pub fn patch(root: &gtk::Widget, shape: &Shape, pane: &dyn Fn(&gtk::Widget) -> Option<Shape>) -> bool {
    let Some(tree) = pane_tree(root).first_child() else { return false };
    let mut changes: Vec<Box<dyn FnOnce()>> = Vec::new();
    if !patched(&tree, shape, pane, &mut changes) {
        return false;
    }
    if !changes.is_empty() {
        crate::glide::still(root);
    }
    for change in changes {
        change();
    }
    true
}

/// Whether what's under `w` is laid out as `shape` says, as `shape_of`
/// reads it, with in `changes` what brings the rest in line.
fn patched(
    w: &gtk::Widget,
    shape: &Shape,
    pane: &dyn Fn(&gtk::Widget) -> Option<Shape>,
    changes: &mut Vec<Box<dyn FnOnce()>>,
) -> bool {
    if is_leaf(w) {
        if pane(w).is_none_or(|own| own.identity() != shape.identity()) {
            return false;
        }
        if name(w).as_deref() != shape.name() {
            let (leaf, named) = (w.clone(), shape.name().map(String::from));
            changes.push(Box::new(move || rename(&leaf, named.as_deref())));
        }
        if color(w).as_deref() != shape.color() {
            let (leaf, chosen) = (w.clone(), shape.color().map(String::from));
            changes.push(Box::new(move || set_color(&leaf, chosen.as_deref())));
        }
        if opener(w).as_deref() != shape.opener() {
            let (leaf, by) = (w.clone(), shape.opener().map(String::from));
            changes.push(Box::new(move || mark_opener(&leaf, by.as_deref())));
        }
        let given = shape.labels().cloned().unwrap_or_default();
        if labels(w) != given {
            let leaf = w.clone();
            changes.push(Box::new(move || mark_labels(&leaf, given)));
        }
        return true;
    }
    if w.is::<Strip>() {
        let Shape::Columns(columns) = shape else { return false };
        let own: Vec<gtk::Widget> =
            strip::children(w).into_iter().filter(|column| shape_of(column, pane).is_some()).collect();
        if own.len() != columns.len() {
            return false;
        }
        for (column, (share, inner)) in own.iter().zip(columns) {
            if !patched(column, inner, pane, changes) {
                return false;
            }
            if (strip::width(column) - share).abs() > 0.0005 {
                let (column, share) = (column.clone(), *share);
                changes.push(Box::new(move || strip::set_width(&column, share)));
            }
        }
        return true;
    }
    if stack::is_stack(w) {
        let members = stack::members(w);
        let kept: Vec<(usize, &gtk::Widget)> =
            members.iter().enumerate().filter(|(_, member)| shape_of(member, pane).is_some()).collect();
        if let [(_, only)] = kept[..] {
            return patched(only, shape, pane, changes);
        }
        let Shape::Stack { front, tabs, under, panes } = shape else { return false };
        let places: Vec<usize> = kept.iter().map(|(i, _)| *i).collect();
        let own_under = kept_parents(&stack::tree(w), &places);
        let same_tree = match under.is_empty() {
            true => own_under.iter().all(Option::is_none),
            false => *under == own_under,
        };
        if kept.len() != panes.len() || !same_tree {
            return false;
        }
        for ((_, member), inner) in kept.iter().zip(panes) {
            if !patched(member, inner, pane, changes) {
                return false;
            }
        }
        if *tabs != stack::placement(w) {
            let (holder, tabs) = (w.clone(), *tabs);
            changes.push(Box::new(move || stack::set_placement(&holder, tabs)));
        }
        let in_front = stack::front(w);
        if let Some((_, wanted)) = kept.get(*front).filter(|(_, member)| Some(*member) != in_front.as_ref()) {
            let wanted = (*wanted).clone();
            changes.push(Box::new(move || {
                stack::bring(&wanted);
            }));
        }
        return true;
    }
    let Some(paned) = w.downcast_ref::<gtk::Paned>() else { return false };
    let kept = |child: Option<gtk::Widget>| child.filter(|child| shape_of(child, pane).is_some());
    let (first, second) = match (kept(paned.start_child()), kept(paned.end_child())) {
        (Some(first), Some(second)) => (first, second),
        (Some(one), None) | (None, Some(one)) => return patched(&one, shape, pane, changes),
        (None, None) => return false,
    };
    let Shape::Split { down, share, first: first_shape, second: second_shape, .. } = shape else { return false };
    if *down != (paned.orientation() == gtk::Orientation::Vertical)
        || !patched(&first, first_shape, pane, changes)
        || !patched(&second, second_shape, pane, changes)
    {
        return false;
    }
    if (share_of(paned) - share).abs() > 0.0005 {
        let (paned, share) = (paned.clone(), *share);
        changes.push(Box::new(move || share_soon(&paned, share, 0)));
    }
    true
}

/// Gives the pane the name `named`, or none, as `build` does: the window
/// isn't told, which is for a name someone here gave it.
fn rename(leaf: &gtk::Widget, named: Option<&str>) {
    match named {
        Some(named) => NAME.set(leaf, named.to_string()),
        None => NAME.remove(leaf),
    }
    relabel_and_tell(leaf);
}

/// Takes the name and the color `leaf` was given away, and the terminal
/// that opened it and its labels, for `build` to give it those a shape
/// says.
pub fn unmark(leaf: &gtk::Widget) {
    if name(leaf).is_some() {
        rename(leaf, None);
    }
    if color(leaf).is_some() {
        set_color(leaf, None);
    }
    mark_opener(leaf, None);
    mark_labels(leaf, Labels::new());
}

/// Takes every pane of the tab whose root is `root` out of it, for
/// `build` to lay out again and `plant` to put back, and returns them.
/// The tab is left with none, arranged by nothing, and nothing in it
/// maximized.
pub fn dismantle(root: &gtk::Widget) -> Vec<gtk::Widget> {
    crate::glide::still(root);
    arrange::forget(root);
    restore_tab(root);
    let leaves = every(root);
    let tree = pane_tree(root);
    unfocus(&tree);
    for leaf in &leaves {
        if stack::take(leaf) {
            continue;
        }
        match leaf.parent() {
            Some(parent) if parent.is::<gtk::Paned>() => {
                let paned = parent.downcast_ref::<gtk::Paned>().expect("checked");
                if paned.start_child().as_ref() == Some(leaf) {
                    paned.set_start_child(gtk::Widget::NONE);
                } else {
                    paned.set_end_child(gtk::Widget::NONE);
                }
            }
            Some(_) => leaf.unparent(),
            None => {}
        }
    }
    // The dividers and strips they were in.
    while let Some(child) = tree.first_child() {
        child.unparent();
    }
    leaves
}

/// Puts `panes`, a pane or several laid out, in the tab whose root is
/// `root`, which has none.
pub fn plant(root: &gtk::Widget, panes: &gtk::Widget) {
    if let Some(tree) = pane_tree(root).downcast_ref::<gtk::Box>() {
        tree.append(panes);
    }
    crate::glide::still(root);
    renumber_soon(root);
}

/// Puts `leaf` beside the panes the tab whose root is `root` has, on
/// their right, or in it alone when it has none.
pub fn put_beside(root: &gtk::Widget, leaf: &gtk::Widget) {
    let Some(tree) = pane_tree(root).first_child() else { return plant(root, leaf) };
    if let Some(strip) = tree.downcast_ref::<Strip>() {
        let last = strip::children(&tree).last().cloned();
        strip::insert(strip, leaf, last.as_ref(), strip::new_width(strip));
    } else {
        let paned = new_paned(gtk::Orientation::Horizontal);
        tree.unparent();
        paned.set_start_child(Some(&tree));
        paned.set_end_child(Some(leaf));
        share_soon(&paned, 0.7, 0);
        plant(root, paned.upcast_ref());
    }
    renumber_soon(root);
}

/// Takes `leaf` out of the tab or the peek it's in, for another to have:
/// what's left there closes over where it was. False when it's in neither.
pub fn lift(leaf: &gtk::Widget) -> bool {
    let Some(root) = root_of(leaf) else { return take_out_of_peek(leaf) };
    crate::glide::still(&root);
    remove(leaf) || take_out(leaf)
}

fn take_out_of_peek(leaf: &gtk::Widget) -> bool {
    let Some(holder) = peek_holder_of(leaf).and_downcast::<gtk::Box>() else { return false };
    if !stack::take(leaf) {
        unfocus(leaf);
        holder.remove(leaf);
    }
    true
}

/// Whether a pane of this tab is maximized, hiding the others.
pub fn is_maximized(leaf: &gtk::Widget) -> bool {
    let Some(root) = root_of(leaf) else { return false };
    leaves(&root).iter().any(|l| hidden_in(&root, l))
}

/// Whether a maximized pane hides `leaf`.
fn hidden_in(root: &gtk::Widget, leaf: &gtk::Widget) -> bool {
    let tree = pane_tree(root);
    std::iter::successors(Some(leaf.clone()), |w| w.parent()).take_while(|w| w != &tree).any(|w| !w.is_visible())
}

/// Maximizes `leaf` within its tab by hiding every sibling subtree on the
/// way up; calling again restores them.
pub fn toggle_maximize(leaf: &gtk::Widget) {
    toggle_maximize_along(leaf, None);
}

/// Maximizes `leaf` along `orientation` only, by hiding the sibling
/// subtrees on the way up that dividers of that orientation separate it
/// from: across its row for `Horizontal`, down its column for `Vertical`;
/// with `None`, all of them. While a pane of its tab is maximized either
/// way, this restores them instead. Returns whether anything changed.
pub fn toggle_maximize_along(leaf: &gtk::Widget, orientation: Option<gtk::Orientation>) -> bool {
    let Some(root) = root_of(leaf) else { return false };
    crate::glide::lift(leaf);
    if is_maximized(leaf) {
        restore(&root);
        mark_maximized(&root);
        return true;
    }
    let mut hid = false;
    let mut w = place_of(leaf);
    while let Some(paned) = w.parent().and_downcast::<gtk::Paned>() {
        let sibling = if paned.start_child().as_ref() == Some(&w) { paned.end_child() } else { paned.start_child() };
        if let Some(sibling) = sibling.filter(|_| orientation.is_none_or(|o| o == paned.orientation())) {
            sibling.set_visible(false);
            hid = true;
        }
        w = paned.upcast();
    }
    // A scrolling tab's other columns, as the panes beside it. Where it
    // was scrolled to comes back with them.
    if let Some(strip) = w.parent().and_downcast::<Strip>()
        && orientation.is_none_or(|o| o == gtk::Orientation::Horizontal)
    {
        let others: Vec<gtk::Widget> = strip::children(strip.upcast_ref()).into_iter().filter(|c| *c != w).collect();
        if !others.is_empty() {
            strip.keep_offset();
        }
        for column in others {
            column.set_visible(false);
            hid = true;
        }
    }
    mark_maximized(&root);
    hid
}

/// Shows the panes of the tab whose root is `root` that a maximized pane
/// hides, if any.
pub fn restore_tab(root: &gtk::Widget) {
    if leaves(root).iter().any(|l| hidden_in(root, l)) {
        restore(root);
        mark_maximized(root);
    }
}

/// Shows every subtree again (never touches widgets inside a leaf).
fn restore(w: &gtk::Widget) {
    w.set_visible(true);
    if let Some(strip) = w.downcast_ref::<Strip>() {
        for column in strip::children(w) {
            restore(&column);
        }
        strip.return_to_kept();
    } else if let Some(paned) = w.downcast_ref::<gtk::Paned>() {
        for child in [paned.start_child(), paned.end_child()].into_iter().flatten() {
            restore(&child);
        }
    } else if w.has_css_class(ROOT_CLASS)
        && let Some(child) = pane_tree(w).first_child()
    {
        restore(&child);
    } else if stack::is_stack(w) {
        for pane in stack::members(w) {
            show_maximized(&pane, 0, None);
        }
    } else if is_leaf(w) {
        show_maximized(w, 0, None);
    }
}

/// Marks the tab's root while one of its panes is maximized, and that
/// pane, whose maximize button then says how many panes it hides.
fn mark_maximized(root: &gtk::Widget) {
    crate::events::look_soon();
    let hiding: Vec<gtk::Widget> = leaves(root).into_iter().filter(|l| hidden_in(root, l)).collect();
    let hidden = hiding.len();
    set_class(root, MAXIMIZED, hidden > 0);
    // The state among those it hides, and those behind them, that most
    // needs a person.
    let behind: Vec<gtk::Widget> = hiding
        .iter()
        .flat_map(|l| stack::holder_of(l).map(|h| stack::members(&h)).unwrap_or_else(|| vec![l.clone()]))
        .collect();
    let most = crate::cue::Summary::of(&behind, true).most_urgent();
    // Those behind a pane are marked as it is, for when they come forward.
    for leaf in &every(root) {
        let shown = hidden > 0 && !hidden_in(root, leaf);
        set_class(leaf, MAXIMIZED, shown);
        show_maximized(leaf, if shown { hidden } else { 0 }, most.filter(|_| shown));
    }
}

fn set_class(w: &gtk::Widget, class: &str, on: bool) {
    if on {
        w.add_css_class(class);
    } else {
        w.remove_css_class(class);
    }
}

/// `show_maximized`, for the storybook.
pub fn show_maximized_chip(leaf: &gtk::Widget, hidden: usize, most: Option<crate::cue::Cue>) {
    show_maximized(leaf, hidden, most);
}

/// The maximize button, or while its pane is maximized, in its place a
/// chip that says how many panes that hides, `hidden`, with the mark of
/// the state among them that most needs a person, `most`, and restores
/// them.
fn show_maximized(leaf: &gtk::Widget, hidden: usize, most: Option<crate::cue::Cue>) {
    if let Some(button) = header_part::<gtk::Button>(leaf, "pane-maximize") {
        button.set_visible(hidden == 0);
    }
    let Some(chip) = header_part::<gtk::Button>(leaf, MAXIMIZE_CHIP) else { return };
    chip.set_visible(hidden > 0);
    if hidden == 0 {
        return;
    }
    // Translators: How many panes the one maximized hides, on a small button
    // whose words are in capitals.
    set_chip_word(&chip, &ngettext!("{n} HIDDEN", "{n} HIDDEN", hidden));
    let mark = chip.child().and_then(|content| content.last_child()).and_downcast::<crate::cue::StateMark>();
    if let Some(mark) = mark {
        mark.set_cue(most);
    }
    let hides = match most {
        Some(cue) => ngettext!(
            // Translators: {one} is such as "one that needs you".
            "Maximized, hiding {n} other pane in this tab, {one}.",
            "Maximized, hiding {n} other panes in this tab, {one}.",
            hidden,
            one = cue.one(),
        ),
        None => ngettext!(
            "Maximized, hiding {n} other pane in this tab.",
            "Maximized, hiding {n} other panes in this tab.",
            hidden,
        ),
    };
    // Translators: Them are the panes that a maximized pane hides.
    let restore = shortcuts::hinted(gettext("Restore them"), "maximize-pane");
    chip.set_tooltip_text(Some(&i18n::sentences(&[hides, restore])));
}

/// Double-clicking a divider gives every pane in its row, or its column,
/// the same share of it, as in Tilix.
fn equalize_on_double_click(paned: &gtk::Paned) {
    // (time, x, y) of the last press on the divider
    let last: Cell<Option<(u32, f64, f64)>> = Cell::new(None);
    let double = Cell::new(false);
    // A controller rather than a gesture: the divider's own drag gesture
    // claims its presses.
    let events = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    events.connect_event(move |events, event| {
        let Some(paned) = events.widget().and_downcast::<gtk::Paned>() else { return glib::Propagation::Proceed };
        let primary = event.downcast_ref::<gdk::ButtonEvent>().is_some_and(|b| b.button() == gdk::BUTTON_PRIMARY);
        match event.event_type() {
            // The second press also started the divider's own drag, which
            // would put it back under the pointer; once that's over.
            gdk::EventType::ButtonRelease if primary && double.take() => {
                let paned = paned.downgrade();
                glib::idle_add_local_once(move || {
                    if let Some(paned) = paned.upgrade() {
                        equalize(&paned);
                    }
                });
            }
            gdk::EventType::ButtonPress if primary => {
                let Some((x, y)) = event_point(paned.upcast_ref(), event).filter(|&(x, y)| on_divider(&paned, x, y))
                else {
                    last.set(None);
                    return glib::Propagation::Proceed;
                };
                let settings = paned.settings();
                let (time, distance) =
                    (settings.gtk_double_click_time() as u32, settings.gtk_double_click_distance() as f64);
                let second = last.take().is_some_and(|(t, lx, ly)| {
                    event.time().wrapping_sub(t) <= time && (x - lx).abs() <= distance && (y - ly).abs() <= distance
                });
                if second {
                    double.set(true);
                } else {
                    last.set(Some((event.time(), x, y)));
                }
            }
            _ => {}
        }
        glib::Propagation::Proceed
    });
    paned.add_controller(events);
}

/// Where `event` happened, in `widget`'s coordinates.
fn event_point(widget: &gtk::Widget, event: &gdk::Event) -> Option<(f64, f64)> {
    let (x, y) = event.position()?;
    let native = widget.native()?;
    let (nx, ny) = native.surface_transform();
    let point = native.compute_point(widget, &graphene::Point::new((x - nx) as f32, (y - ny) as f32))?;
    Some((point.x() as f64, point.y() as f64))
}

/// Whether `x`, `y` is on `paned`'s own divider, or as near it as GTK
/// lets a drag start.
fn on_divider(paned: &gtk::Paned, x: f64, y: f64) -> bool {
    const SLACK: f32 = 6.0;
    let children = [paned.start_child(), paned.end_child()];
    std::iter::successors(paned.first_child(), |c| c.next_sibling())
        .filter(|c| !children.contains(&Some(c.clone())))
        .filter_map(|divider| divider.compute_bounds(paned))
        .any(|b| b.inset_r(-SLACK, -SLACK).contains_point(&graphene::Point::new(x as f32, y as f32)))
}

/// Gives every pane in `paned`'s row (or column) the same share: the
/// panes, or stacks of panes, that the dividers of this orientation above
/// and below it separate.
pub fn equalize(paned: &gtk::Paned) {
    let orientation = paned.orientation();
    let along = |p: &gtk::Paned| p.orientation() == orientation;
    let mut top = paned.clone();
    while let Some(parent) = top.parent().and_downcast::<gtk::Paned>().filter(along) {
        top = parent;
    }
    equalize_run(&top);
}

/// Gives the panes or stacks that `top` and the dividers of its
/// orientation below it separate the same share of it.
pub fn equalize_run(top: &gtk::Paned) {
    let orientation = top.orientation();
    let (Some(start), Some(end)) = (top.start_child(), top.end_child()) else { return };
    // A maximized pane has hidden the others.
    if !start.is_visible() || !end.is_visible() {
        return;
    }
    let items = run_length(top.upcast_ref(), orientation);
    set_positions(top, orientation, extent(top), items, divider_width(top));
    // Equal shares are what evening out gives, so none is placed now.
    let mut run = Vec::new();
    run_dividers(top, orientation, &mut run);
    for paned in run {
        placed_by_hand(&paned, false);
    }
}

/// `top` and the dividers of its orientation below it, in its run.
fn run_dividers(top: &gtk::Paned, orientation: gtk::Orientation, out: &mut Vec<gtk::Paned>) {
    out.push(top.clone());
    for child in [top.start_child(), top.end_child()].into_iter().flatten() {
        if let Some(inner) = child.downcast::<gtk::Paned>().ok().filter(|p| p.orientation() == orientation) {
            run_dividers(&inner, orientation, out);
        }
    }
}

/// Marks `paned`'s divider as put where it is by hand, or not.
fn placed_by_hand(paned: &gtk::Paned, placed: bool) {
    if placed {
        PLACED.set(paned, true);
    } else {
        PLACED.remove(paned);
    }
}

fn is_placed(paned: &gtk::Paned) -> bool {
    PLACED.is_set(paned)
}

/// Once a pane has opened or closed in the tab `root`, and GTK has given
/// its dividers their sizes, gives its panes even shares of each row and
/// column again, as the window's `EvenPanes` says: every pane, or with
/// `KeepDragged` the panes between the dividers placed by hand, which
/// stay where they are. Not in an arranged tab, whose arrangement places
/// its panes, nor between a scrolling tab's columns, which keep their
/// widths.
fn even_out_soon(root: &gtk::Widget) {
    let even = even_panes_of(root);
    if even == EvenPanes::Off || arrange::places(root) {
        return;
    }
    let keep = even == EvenPanes::KeepDragged;
    let frames = Cell::new(0);
    root.add_tick_callback(move |root, _| {
        frames.set(frames.get() + 1);
        let mut all = Vec::new();
        dividers(&pane_tree(root), &mut all);
        if !all.iter().all(settled) && frames.get() < 10 {
            return glib::ControlFlow::Continue;
        }
        for paned in all {
            let in_run =
                paned.parent().and_downcast::<gtk::Paned>().is_some_and(|p| p.orientation() == paned.orientation());
            if !in_run {
                even_run(&paned, keep);
            }
        }
        glib::ControlFlow::Break
    });
}

/// Whether `paned` has been laid out with its divider where it's to be.
fn settled(paned: &gtk::Paned) -> bool {
    laid_out(paned) && pending_share(paned).is_none()
}

/// Whether GTK has given `paned` and the two sides of its divider their
/// sizes. A pane moved into it, as the one left beside a pane that
/// closed is, has none until then.
fn laid_out(paned: &gtk::Paned) -> bool {
    let (Some(start), Some(end)) = (paned.start_child(), paned.end_child()) else { return extent(paned) > 1 };
    let side = |w: &gtk::Widget| match paned.orientation() {
        gtk::Orientation::Horizontal => w.width(),
        _ => w.height(),
    };
    // A maximized pane has hidden the others, which keep no size.
    let hidden = !start.is_visible() || !end.is_visible();
    extent(paned) > 1 && (hidden || (side(&start) > 0 && side(&end) > 0))
}

/// Gives the panes or stacks that `top` and the dividers of its
/// orientation below it separate even shares of it, but with `keep` for
/// the dividers placed by hand, which stay, the panes between them sharing
/// what's there.
fn even_run(top: &gtk::Paned, keep: bool) {
    let orientation = top.orientation();
    let (Some(start), Some(end)) = (top.start_child(), top.end_child()) else { return };
    // A maximized pane has hidden the others, and one not laid out yet
    // has no room to share.
    if !start.is_visible() || !end.is_visible() || !laid_out(top) {
        return;
    }
    let (total, divider) = (extent(top), divider_width(top));
    let items = run_length(top.upcast_ref(), orientation);
    let mut placed = Vec::new();
    if keep {
        placed_in_run(top, orientation, 0, 0, divider, &mut placed);
    }
    let lengths = even_lengths(items, total, divider, &placed).or_else(|| even_lengths(items, total, divider, &[]));
    if let Some(lengths) = lengths {
        set_lengths(top, orientation, lengths, divider);
    }
}

/// The dividers placed by hand in the run from `paned` down, each with how
/// many panes or stacks of the run are before it and where along the run
/// it is: the end of the one before it. The run from `paned` starts with
/// its `first` pane, `at` along it.
fn placed_in_run(
    paned: &gtk::Paned,
    orientation: gtk::Orientation,
    first: usize,
    at: i32,
    divider: i32,
    out: &mut Vec<(usize, i32)>,
) {
    let (Some(start), Some(end)) = (paned.start_child(), paned.end_child()) else { return };
    let same = |w: gtk::Widget| w.downcast::<gtk::Paned>().ok().filter(|p| p.orientation() == orientation);
    let before = first + run_length(&start, orientation);
    let ends_at = at + paned.position();
    if let Some(inner) = same(start) {
        placed_in_run(&inner, orientation, first, at, divider, out);
    }
    if is_placed(paned) {
        out.push((before, ends_at));
    }
    if let Some(inner) = same(end) {
        placed_in_run(&inner, orientation, before, ends_at + divider, divider, out);
    }
}

/// How long each of `items` panes or stacks is along a run `total` long,
/// with dividers `divider` wide between them, sharing it evenly but for
/// the dividers `placed` (see `placed_in_run`), which stay where they are.
/// `None` when that leaves a pane shorter than `SHORTEST_EVEN`.
fn even_lengths(items: usize, total: i32, divider: i32, placed: &[(usize, i32)]) -> Option<Vec<i32>> {
    // Where each part starts, after the divider before it, and ends.
    let mut bounds = vec![(0, -divider)];
    bounds.extend(placed.iter().copied());
    bounds.push((items, total));
    let mut lengths = Vec::with_capacity(items);
    for pair in bounds.windows(2) {
        let ((from, at), (to, until)) = (pair[0], pair[1]);
        let count = i32::try_from(to.checked_sub(from).filter(|n| *n > 0)?).ok()?;
        let room = until - (at + divider) - divider * (count - 1);
        if room < SHORTEST_EVEN * count {
            return None;
        }
        lengths.extend((0..count).map(|i| room * (i + 1) / count - room * i / count));
    }
    Some(lengths)
}

/// Puts the dividers of the run `paned` heads where the panes or stacks
/// it separates are `lengths` long, in turn.
fn set_lengths(paned: &gtk::Paned, orientation: gtk::Orientation, lengths: Vec<i32>, divider: i32) {
    let Some(start) = paned.start_child() else { return };
    let before = run_length(&start, orientation).min(lengths.len());
    let span = |part: &[i32]| part.iter().sum::<i32>() + divider * (part.len() as i32 - 1).max(0);
    paned.set_position(span(&lengths[..before]));
    let parts = [(paned.start_child(), lengths[..before].to_vec()), (paned.end_child(), lengths[before..].to_vec())];
    for (child, part) in parts {
        let Some(inner) =
            child.and_then(|c| c.downcast::<gtk::Paned>().ok()).filter(|p| p.orientation() == orientation)
        else {
            continue;
        };
        let wanted = span(&part);
        // As in `set_positions`: once the inner one has its new size.
        let frames = Cell::new(0);
        inner.add_tick_callback(move |inner, _| {
            frames.set(frames.get() + 1);
            let extent = if orientation == gtk::Orientation::Horizontal { inner.width() } else { inner.height() };
            if (extent - wanted).abs() > 1 && frames.get() < 10 {
                return glib::ControlFlow::Continue;
            }
            let mut part = part.clone();
            if let Some(last) = part.last_mut() {
                *last += extent - wanted;
            }
            if let Some(inner) = inner.downcast_ref::<gtk::Paned>() {
                set_lengths(inner, orientation, part, divider);
            }
            glib::ControlFlow::Break
        });
    }
}

/// How many panes or stacks a run of dividers of `orientation` separates.
fn run_length(w: &gtk::Widget, orientation: gtk::Orientation) -> usize {
    match w.downcast_ref::<gtk::Paned>().filter(|p| p.orientation() == orientation) {
        Some(p) => [p.start_child(), p.end_child()].iter().flatten().map(|c| run_length(c, orientation)).sum(),
        None => 1,
    }
}

fn set_positions(paned: &gtk::Paned, orientation: gtk::Orientation, total: i32, items: usize, divider: i32) {
    let Some(start) = paned.start_child() else { return };
    SHARE.remove(paned);
    paned.set_position(divider_position(run_length(&start, orientation), total, items, divider));
    for child in [paned.start_child(), paned.end_child()].into_iter().flatten() {
        let Some(inner) = child.downcast::<gtk::Paned>().ok().filter(|p| p.orientation() == orientation) else {
            continue;
        };
        let inner_items = run_length(inner.upcast_ref(), orientation);
        let inner_total = divider_position(inner_items, total, items, divider);
        // GTK scales a divider's position as its paned changes size, so
        // the inner ones are set once their paned has its new size.
        let frames = Cell::new(0);
        inner.add_tick_callback(move |inner, _| {
            frames.set(frames.get() + 1);
            let extent = if orientation == gtk::Orientation::Horizontal { inner.width() } else { inner.height() };
            if (extent - inner_total).abs() > 1 && frames.get() < 10 {
                return glib::ControlFlow::Continue;
            }
            if let Some(inner) = inner.downcast_ref::<gtk::Paned>() {
                set_positions(inner, orientation, extent, inner_items, divider);
            }
            glib::ControlFlow::Break
        });
    }
}

/// Where a divider goes with `before` of `items` equal shares before it,
/// in a run `total` long with dividers `divider` wide between the shares.
fn divider_position(before: usize, total: i32, items: usize, divider: i32) -> i32 {
    let share = (total - divider * (items as i32 - 1)) as f64 / items.max(1) as f64;
    (share * before as f64 + (divider * (before as i32 - 1)) as f64).round() as i32
}

/// The part of a pane a keyboard split or move would give the pane, and
/// the card over it that says which keys do what.
const PREVIEW: &str = "split-preview";
const PREVIEW_CARD: &str = "preview-card";

/// Where a new pane goes: on a side of another, or stacked on it, its tab
/// beside the other's or under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Side(Direction),
    Stacked,
    Under,
}

/// Shows, over the part of `leaf` that a new pane at `spot` takes, which
/// key makes which kind of pane, as keys and what they make, and what
/// letting go of the keys makes, such as `a terminal`.
pub fn show_split_preview(leaf: &gtk::Widget, spot: Spot, keyed: &[(String, String)], let_go: &str) {
    let keys: Vec<(String, &str)> = keyed.iter().map(|(key, label)| (key.clone(), label.as_str())).collect();
    let (zone, heading, again) = match spot {
        Spot::Side(dir) => (
            Zone::Edge(dir),
            gettext("New pane"),
            // Translators: Pressing the same keys again splits the pane once
            // more.
            gettext("Again to split once more"),
        ),
        Spot::Stacked => (Zone::Stack, gettext("New pane stacked here"), again_for_another()),
        // Translators: The new pane's tab is indented under the tab of the pane
        // that's here.
        Spot::Under => (Zone::Stack, gettext("New pane stacked here, its tab under this one's"), again_for_another()),
    };
    // Translators: Esc is a key.
    let notes = [lets_go_for(let_go), again, gettext("Esc cancels")];
    show_preview(leaf, zone, &preview_card(&heading, &keys, &notes));
}

/// Shows over `leaf`, in a tab whose arrangement places a new pane, which
/// key makes which kind of pane, and what letting go makes. The window
/// marks where it goes.
pub fn show_arranged_preview(leaf: &gtk::Widget, keyed: &[(String, String)], let_go: &str) {
    let keys: Vec<(String, &str)> = keyed.iter().map(|(key, label)| (key.clone(), label.as_str())).collect();
    let notes =
        [gettext("The tab's arrangement places it"), lets_go_for(let_go), again_for_another(), gettext("Esc cancels")];
    show_card(leaf, &preview_card(&gettext("New pane"), &keys, &notes));
}

/// That letting go of the keys makes `pane`, such as `a terminal`.
pub fn lets_go_for(pane: &str) -> String {
    // Translators: Let go of the keys held. {pane} is what that makes, such as
    // "a terminal", "another browser", or a pane type's name. If it would need
    // another form here, use a colon: "Let go: {pane}".
    gettext!("Let go for {pane}", pane)
}

fn again_for_another() -> String {
    // Translators: Pressing the keys again makes another pane.
    gettext("Again for another")
}

/// The most characters across a card, whatever the panes it names are
/// called.
const CARD_CHARS: i32 = 40;

/// `text`, cut to `most` characters, for a line of a card that says more
/// after it.
pub fn shortened(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some(_) => format!("{}…", text.chars().take(most - 1).collect::<String>().trim_end()),
        None => text.to_string(),
    }
}

/// A card for a preview: a heading, keys with what they do, and notes. One
/// too long for `CARD_CHARS` is cut short.
pub fn preview_card(heading: &str, keys: &[(String, &str)], notes: &[String]) -> gtk::Widget {
    let card = gtk::Grid::builder()
        .row_spacing(8)
        .column_spacing(12)
        .hexpand(false)
        .css_classes(["split-preview-card"])
        .build();
    let label = |text: &str| {
        gtk::Label::builder()
            .label(text)
            .xalign(0.0)
            .max_width_chars(CARD_CHARS)
            .ellipsize(gtk::pango::EllipsizeMode::End)
    };
    let heading = label(heading).css_classes(["heading"]).build();
    card.attach(&heading, 0, 0, 2, 1);
    let mut row = 1;
    for (key, does) in keys {
        card.attach(&gtk::Label::builder().label(key).css_classes(["keycap"]).build(), 0, row, 1, 1);
        card.attach(&label(does).hexpand(true).build(), 1, row, 1, 1);
        row += 1;
    }
    for note in notes {
        let note = label(note).css_classes(["caption", "dim-label"]).build();
        card.attach(&note, 0, row, 2, 1);
        row += 1;
    }
    card.upcast()
}

/// Shows `zone` of `leaf` marked, with `card` over it. In a tab that
/// scrolls sideways, a pane put to the left or right of `leaf` gets a
/// column of its own beside `leaf`'s (see `split`), so the strip marks
/// where that column would show instead.
pub fn show_preview(leaf: &gtk::Widget, zone: Zone, card: &gtk::Widget) {
    hide_preview(leaf);
    if let Zone::Edge(dir @ (Direction::Left | Direction::Right)) = zone
        && let Some((strip, column)) = strip::column_of(leaf)
    {
        let area = gtk::Box::builder().css_classes([PREVIEW]).build();
        strip.show_preview(leaf, &column, dir == Direction::Right, area.upcast_ref(), card);
        a11y::read_card(card);
        return;
    }
    let Some(overlay) = content_of(leaf) else { return };
    let area = gtk::Box::builder().name(zone.name()).can_target(false).css_classes([PREVIEW]).build();
    overlay.add_overlay(&area);
    add_card(&overlay, zone, card);
}

/// Shows `card` over the middle of `leaf`, with no part of it marked.
pub fn show_card(leaf: &gtk::Widget, card: &gtk::Widget) {
    hide_preview(leaf);
    if let Some(overlay) = content_of(leaf) {
        add_card(&overlay, Zone::Center, card);
    }
}

fn add_card(overlay: &gtk::Overlay, zone: Zone, card: &gtk::Widget) {
    card.set_widget_name(zone.name());
    card.set_can_target(false);
    card.add_css_class(PREVIEW_CARD);
    overlay.add_overlay(card);
    a11y::read_card(card);
}

pub fn hide_preview(leaf: &gtk::Widget) {
    if let Some((strip, _)) = strip::column_of(leaf) {
        strip.hide_preview(leaf);
    }
    let Some(overlay) = content_of(leaf) else { return };
    let previews: Vec<gtk::Widget> = std::iter::successors(overlay.first_child(), |c| c.next_sibling())
        .filter(|c| c.has_css_class(PREVIEW) || c.has_css_class(PREVIEW_CARD))
        .collect();
    for preview in previews {
        overlay.remove_overlay(&preview);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn long_names_are_cut() {
        assert_eq!(shortened("Lazygit", 7), "Lazygit");
        assert_eq!(shortened("Lazygit", 6), "Lazyg…");
        assert_eq!(shortened("a né w", 5), "a né…");
        assert_eq!(shortened("", 5), "");
    }

    // A program that fades its background, say, goes through any number.
    #[test]
    fn colors_that_nothing_has_leave_no_rules() {
        crate::closed::alone("panes::tests::colors_that_nothing_has_leave_no_rules", || {
            if !crate::closed::started() {
                return;
            }
            let [pane, other]: [gtk::Widget; 2] = std::array::from_fn(|_| gtk::Label::new(None).upcast());
            set_background(&other, Some(&gdk::RGBA::RED));
            set_color(&other, Some("#123456"));
            set_tab_color(&other, Some("#ABCDEF"));
            for n in 0..100 {
                set_background(&pane, Some(&gdk::RGBA::new(n as f32 / 100.0, 0.0, 1.0, 1.0)));
                set_color(&pane, Some(&format!("#0000{n:02x}")));
            }
            let made = |rules: &RefCell<ColorRules>| {
                rules.borrow().made.iter().map(|(digits, _)| digits.clone()).collect::<Vec<_>>()
            };
            assert_eq!(BACKGROUNDS.with(made), ["ff0000ff", "fc00ffff"]);
            assert_eq!(GIVEN.with(made), ["123456", "abcdef", "000063"]);
            let css = GIVEN.with_borrow(|given| given.provider.as_ref().unwrap().to_str());
            assert!(css.contains("pane-color-123456") && !css.contains("pane-color-000062"), "{css}");
        });
    }

    #[test]
    fn a_tab_keeps_its_focus_as_it_starts_and_stops_scrolling() {
        crate::closed::alone("panes::tests::a_tab_keeps_its_focus_as_it_starts_and_stops_scrolling", || {
            if !crate::closed::started() {
                return;
            }
            let host: Host = Rc::new(|_, _| {});
            let entries: [gtk::Entry; 3] = std::array::from_fn(|_| gtk::Entry::new());
            let leaves = entries.each_ref().map(|entry| new_leaf(Kind::Terminal, entry, &host).upcast::<gtk::Widget>());
            let root: gtk::Widget = new_root(&leaves[0]).upcast();
            let window = gtk::Window::builder().child(&root).default_width(900).default_height(600).build();
            split(&leaves[0], &leaves[1], Direction::Right);
            split(&leaves[1], &leaves[2], Direction::Down);
            window.present();
            let settle = || {
                let until = std::time::Instant::now() + std::time::Duration::from_millis(300);
                while std::time::Instant::now() < until {
                    glib::MainContext::default().iteration(false);
                }
            };
            settle();
            for scrolls in [true, false] {
                assert!(entries[2].grab_focus());
                mark_active(&leaves[2]);
                set_scrolling(&root, scrolls);
                settle();
                assert_eq!(strip::column_of(&leaves[2]).is_some(), scrolls);
                assert!(focus_within(&leaves[2]), "scrolls: {scrolls}");
            }
            window.destroy();
        });
    }

    #[test]
    fn a_pane_split_in_a_peek_is_stacked_there() {
        crate::closed::alone("panes::tests::a_pane_split_in_a_peek_is_stacked_there", || {
            if !crate::closed::started() {
                return;
            }
            let host: Host = Rc::new(|_, _| {});
            let leaves: [gtk::Widget; 2] =
                std::array::from_fn(|_| new_leaf(Kind::Terminal, &gtk::Label::new(None), &host).upcast());
            let peek = gtk::Box::new(gtk::Orientation::Vertical, 0);
            set_peek_view(&peek, "recipes");
            peek.append(&leaves[0]);
            split(&leaves[0], &leaves[1], Direction::Right);
            assert_eq!(stacked(&leaves[0]), leaves);
            assert_eq!(front_of(&leaves[0]), leaves[1]);
            assert_eq!(view_of(&leaves[1]).as_deref(), Some("recipes"));
        });
    }

    #[test]
    fn colors_are_named_or_hex() {
        assert!(is_color("teal") && is_color("#1A2b3c"));
        assert!(!is_color("mauve") && !is_color("#12345") && !is_color("1a2b3c") && !is_color("#12345g"));
        assert_eq!(custom_hex("#1A2b3c").as_deref(), Some("1a2b3c"));
        // A class says which it was.
        assert_eq!((color_of_class("teal"), color_of_class("1a2b3c")), ("teal".into(), "#1a2b3c".into()));
    }

    #[test]
    fn a_header_on_a_terminals_background_can_be_read() {
        let dark = background_rules("262427e6");
        assert!(dark.contains(".insulr-pane.pane-background-262427e6 > .pane-header"));
        assert!(dark.contains("background-color: rgba(38, 36, 39, 0.902); color: #ffffff;"));
        // Over the pane, it's opaque.
        assert!(dark.contains("background-color: #262427; color: #ffffff;"));
        // So is a tab in it that's dragged away from it.
        assert!(dark.contains(".pane-header .pane-tab.dragged { background-color: #262427; }"));
        assert!(background_rules("fafafaff").contains("color: rgba(0, 0, 0, 0.8);"));
    }

    #[test]
    fn directories_are_shown_as_shells_show_them() {
        let home = glib::home_dir().display().to_string();
        assert_eq!(tilde(&home), "~");
        assert_eq!(tilde(&format!("{home}/src/app")), "~/src/app");
        assert_eq!(tilde("/etc"), "/etc");
    }

    #[test]
    fn numbered_in_reading_order() {
        // one pane left, two right: left, top right, bottom right
        let rects = [r(0.5, 0.0, 0.5, 0.5), r(0.0, 0.0, 0.5, 1.0), r(0.5, 0.5, 0.5, 0.5)];
        assert_eq!(reading_order(&rects), [1, 0, 2]);
        // top and bottom
        assert_eq!(reading_order(&[r(0.0, 0.5, 1.0, 0.5), r(0.0, 0.0, 1.0, 0.5)]), [1, 0]);
        // a 2x2 grid: 1 2 over 3 4
        let grid = [r(0.5, 0.5, 0.5, 0.5), r(0.0, 0.5, 0.5, 0.5), r(0.5, 0.0, 0.5, 0.5), r(0.0, 0.0, 0.5, 0.5)];
        assert_eq!(reading_order(&grid), [3, 2, 1, 0]);
        // the right column's divider a little higher than the left's
        let skewed = [r(0.0, 0.0, 0.5, 0.5), r(0.5, 0.0, 0.5, 0.48), r(0.0, 0.5, 0.5, 0.5), r(0.5, 0.48, 0.5, 0.52)];
        assert_eq!(reading_order(&skewed), [0, 1, 2, 3]);
        // three rows: a full-width top, two side by side, a full-width bottom
        let rows = [r(0.0, 0.7, 1.0, 0.3), r(0.5, 0.3, 0.5, 0.4), r(0.0, 0.0, 1.0, 0.3), r(0.0, 0.3, 0.5, 0.4)];
        assert_eq!(reading_order(&rows), [2, 3, 1, 0]);
        assert_eq!(reading_order(&[r(0.0, 0.0, 1.0, 1.0)]), [0]);
        assert!(reading_order(&[]).is_empty());
    }

    #[test]
    fn neighbors_prefer_top_and_left() {
        let left = r(0.0, 0.0, 500.0, 800.0);
        let right = [r(500.0, 0.0, 500.0, 400.0), r(500.0, 400.0, 500.0, 400.0)];
        // alt-right from a full-height left pane goes to the top right
        assert_eq!(pick_neighbor(left, &right, Direction::Right), Some(0));
        // and back left from the bottom right
        assert_eq!(pick_neighbor(right[1], &[left], Direction::Left), Some(0));

        let top = r(0.0, 0.0, 1000.0, 400.0);
        let below = [r(500.0, 400.0, 500.0, 400.0), r(0.0, 400.0, 500.0, 400.0)];
        // alt-down from a full-width top pane goes to the bottom left
        assert_eq!(pick_neighbor(top, &below, Direction::Down), Some(1));
        assert_eq!(pick_neighbor(top, &below, Direction::Up), None);

        // the adjacent column wins over a further one
        let far = [r(1000.0, 0.0, 200.0, 800.0), r(500.0, 300.0, 500.0, 100.0)];
        assert_eq!(pick_neighbor(left, &far, Direction::Right), Some(1));
    }

    #[test]
    fn the_buttons_stay_away_from_a_pointer_on_the_figures() {
        use Pointing::{Away, Figures, Header};
        // Onto the figures of a pane without the focus, and the focus
        // coming to it there, as with a click.
        let on = Away.moved(true, false);
        assert_eq!(on, Figures);
        assert!(!on.shows(false) && !on.shows(true));
        assert_eq!(on.moved(true, false), Figures);
        // Then onto the title: the buttons come, and stay on the way back.
        let title = on.moved(false, false);
        assert_eq!(title, Header);
        assert!(title.shows(false));
        assert_eq!(title.moved(true, false), Header);
        assert_eq!(title.moved(true, true), Header);
        // Where the buttons show already, as with the focus, they stay as
        // the focus goes elsewhere.
        assert!(Away.moved(true, true).shows(false));
        assert!(Away.shows(true) && !Away.shows(false));
    }

    #[test]
    fn a_grid_is_columns_of_rows() {
        /// Panes split as `split` does it.
        enum Tree {
            Pane(usize),
            Split(Direction, Box<Tree>, Box<Tree>),
        }
        use Tree::{Pane, Split};
        fn split(tree: Tree, beside: usize, new: usize, dir: Direction) -> Tree {
            match tree {
                Pane(at) if at == beside => Split(dir, Box::new(Pane(at)), Box::new(Pane(new))),
                Pane(at) => Pane(at),
                Split(way, a, b) => {
                    Split(way, Box::new(split(*a, beside, new, dir)), Box::new(split(*b, beside, new, dir)))
                }
            }
        }
        /// The parts of `tree` along `dir`, which evening out gives the
        /// same share each.
        fn run(tree: &Tree, dir: Direction) -> Vec<&Tree> {
            match tree {
                Split(way, a, b) if *way == dir => [run(a, dir), run(b, dir)].concat(),
                _ => vec![tree],
            }
        }
        let columns = |n: usize| -> Vec<Vec<usize>> {
            let tree =
                grid_splits(n).into_iter().fold(Pane(0), |tree, (beside, new, dir)| split(tree, beside, new, dir));
            let rows = |column| {
                run(column, Direction::Down).into_iter().map(|part| match part {
                    Pane(at) => *at,
                    Split(..) => panic!("{n} panes have a column in a row"),
                })
            };
            run(&tree, Direction::Right).into_iter().map(|column| rows(column).collect()).collect()
        };
        assert_eq!(columns(1), [[0]]);
        assert_eq!(columns(2), [[0], [1]]);
        assert_eq!(columns(3), [vec![0, 1], vec![2]]);
        assert_eq!(columns(5), [vec![0, 1], vec![2, 3], vec![4]]);
        assert_eq!(columns(7), [vec![0, 1, 2], vec![3, 4, 5], vec![6]]);
        assert_eq!(columns(9), [[0, 1, 2], [3, 4, 5], [6, 7, 8]]);
        assert!(grid_splits(0).is_empty());
    }

    #[test]
    fn splits_go_along_the_longer_side() {
        assert_eq!(side_for(1200, 800), Direction::Right);
        assert_eq!(side_for(600, 800), Direction::Down);
        // a square, or one not laid out yet
        assert_eq!(side_for(500, 500), Direction::Down);
        assert_eq!(side_for(0, 0), Direction::Down);
    }

    #[test]
    fn neighbors_in_shares_of_the_tab() {
        use Direction::{Down, Left, Right, Up};
        // a 2x2 grid whose right column is split a rounding error lower
        // than its left, so the top right pane meets the bottom left only
        // at a corner
        let rects =
            [r(0.0, 0.0, 0.5, 0.3), r(0.5, 0.0, 0.5, 0.1 + 0.2), r(0.5, 0.1 + 0.2, 0.5, 0.7), r(0.0, 0.3, 0.5, 0.7)];
        assert_eq!(beside_in(&rects, 3, Right), Some(2));
        assert_eq!(beside_in(&rects, 0, Right), Some(1));
        assert_eq!(beside_in(&rects, 0, Down), Some(3));
        assert_eq!(beside_in(&rects, 0, Left), None);
        assert_eq!(beside_in(&rects, 2, Up), Some(1));
        assert_eq!(beside_in(&rects, 2, Left), Some(3));
        assert_eq!(beside_in(&rects, 1, Down), Some(2));
        assert_eq!(beside_in(&[r(0.0, 0.0, 1.0, 1.0)], 0, Up), None);
    }

    #[test]
    fn equal_shares() {
        // three panes in 302 pixels with 1-pixel dividers: 100 each
        assert_eq!(divider_position(1, 302, 3, 1), 100);
        assert_eq!(divider_position(2, 302, 3, 1), 201);
        // the inner divider of the last two, which take 201 pixels
        assert_eq!(divider_position(1, 201, 2, 1), 100);
        assert_eq!(divider_position(1, 100, 2, 0), 50);
    }

    #[test]
    fn evening_out_keeps_dividers_placed_by_hand() {
        // four panes in 403 pixels with 1-pixel dividers: 100 each
        assert_eq!(even_lengths(4, 403, 1, &[]), Some(vec![100, 100, 100, 100]));
        // a divider placed after the first pane, at 250: the other three
        // share what's after it
        assert_eq!(even_lengths(4, 403, 1, &[(1, 250)]), Some(vec![250, 50, 50, 50]));
        // and one after the third, at 352: the two between share 101
        assert_eq!(even_lengths(4, 403, 1, &[(1, 250), (3, 352)]), Some(vec![250, 50, 50, 50]));
        assert_eq!(even_lengths(4, 403, 1, &[(1, 100), (3, 352)]), Some(vec![100, 125, 125, 50]));
        // what's left is too little for a pane: None, so all are evened
        assert_eq!(even_lengths(4, 403, 1, &[(1, 380)]), None);
        // the room's left over pixels spread
        assert_eq!(even_lengths(3, 302, 0, &[]), Some(vec![100, 101, 101]));
    }

    #[test]
    fn keyboard_moves_step_as_the_pointer_would() {
        use Direction::{Left, Right, Up};
        assert_eq!(next_zone(Zone::Center, Right), Some(Zone::Edge(Right)));
        // past the far edge: on to the next pane
        assert_eq!(next_zone(Zone::Edge(Right), Right), None);
        assert_eq!(next_zone(Zone::Edge(Left), Right), Some(Zone::Center));
        assert_eq!(next_zone(Zone::Edge(Up), Right), Some(Zone::Edge(Right)));
    }

    #[test]
    fn zones() {
        assert_eq!(zone_at(50.0, 50.0, 100.0, 100.0), Zone::Center);
        assert_eq!(zone_at(5.0, 50.0, 100.0, 100.0), Zone::Edge(Direction::Left));
        assert_eq!(zone_at(95.0, 40.0, 100.0, 100.0), Zone::Edge(Direction::Right));
        assert_eq!(zone_at(50.0, 10.0, 100.0, 100.0), Zone::Edge(Direction::Up));
        assert_eq!(zone_at(40.0, 95.0, 100.0, 100.0), Zone::Edge(Direction::Down));
    }
}
