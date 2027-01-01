//! Connection panes: a terminal somewhere other than the workspace's own
//! shell, such as on another machine over ssh, or in a container or a pod.
//! The pane opens on a picker of connections (see
//! `insulr_core::connections`): those used lately where the pane is, those
//! saved in the profile, and those its sources list, each source's command
//! running in the pane's workspace as the picker shows. Typing finds one,
//! or is a command to run. A connection picked runs in the pane's terminal
//! as an editor pane's editor does (see `terminal::Program`); once it has
//! ended, Enter connects again and Escape goes back to the picker. That
//! terminal is the one Preferences pick: the built-in one, or another shown
//! as an application pane shows it (see `app::start_terminal`), where
//! `insulr terminal attach` says how the connection ended and asks.
//!
//! A connection to a machine a source names (see `model::host_of`) can
//! keep its shell there (`model::Keep::There`): the pane then shows a
//! terminal the insulrd of that machine keeps, through a link (see
//! `far`), which outlives the connection. Panes split from it, or opened
//! from its shell, are terminals there too.
//!
//! `choose` offers the same connections in a dialog, for something other
//! than a pane to keep one: a workspace, whose terminal panes then run it
//! in place of a shell.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
pub use insulr_core::connections::Launch;
pub use insulr_core::connections::Place;
use insulr_core::connections::{self as model, Item, LeftOut, Listing, Recents, ShellStart, Source, Unlisted};
use insulr_core::terminals::{self, Choice};

use crate::app;
use crate::data::{Key, keep};
use crate::i18n::{self, Text, gettext, gettext_noop, ngettext, pgettext, pgettext_noop, said};
use crate::palette;
use crate::panes::{self, Command, Host, Kind};
pub use crate::picker::Elsewhere;
use crate::picker::{self, Answer, Ask, Line, List, Pick};
use crate::terminal;
use crate::window::asking;

const PANE_KEY: Key<Rc<Pane>> = Key::new("insulr-connection-pane");
/// How many of those used lately the picker shows while nothing's typed.
const RECENT_SHOWN: usize = 5;
/// How many of those a source's list left out are said to be.
const LEFT_OUT_SHOWN: usize = 3;
/// The most rows a search shows.
const SHOWN: usize = 200;

/// The icon of a connection, in its row and its pane's header, whose
/// shell is kept on the machine it reaches.
pub const KEPT_ICON: &str = "view-pin-symbolic";
/// The keys a connection pane's picker takes, as its hints show them.
pub const PICKER_KEYS: &[(&str, Text)] = &[
    // Translators: After the arrow keys, which pick a connection in the list.
    ("Down", pgettext_noop("a key", "picks one")),
    // Translators: After the key Enter, which connects to what's picked.
    ("Return", pgettext_noop("a key", "connects")),
    // Translators: After the Tab key, which marks more than one connection in
    // the list.
    ("Tab", pgettext_noop("a key", "marks several")),
    // Translators: After the keys Ctrl+E, which save the connection picked or
    // edit it.
    ("<Control>e", pgettext_noop("a key", "saves or edits")),
    ("<Shift>Delete", pgettext_noop("a key", "removes")),
    ("Menu", pgettext_noop("a key", "for more")),
    // Translators: After the keys Ctrl+R, which list the connections again.
    ("<Control>r", pgettext_noop("a key", "lists again")),
];
/// The keys the dialog that chooses a connection takes (see `choose`).
// Translators: After the key Enter, which chooses the connection picked.
pub const CHOOSER_KEYS: &[(&str, Text)] = &[("Return", pgettext_noop("a key", "chooses"))];

#[derive(Clone)]
pub struct Env {
    /// `None` for this computer (the host view).
    pub workspace: Option<String>,
    /// The profile whose connections it lists.
    pub profile: String,
    pub host: Host,
    /// What its terminal starts connections with.
    pub terminal: terminal::Env,
    /// What runs a terminal other than the built-in one, when Preferences
    /// pick one.
    pub app: app::Env,
    /// Opens a connection pane running a connection, given the pane it
    /// was picked in: in a new tab, or beside that pane.
    pub open: Rc<Open>,
    /// Opens a connection pane for each of several connections picked
    /// together, given the pane they were picked in: stacked on it, or
    /// beside it in its tab, and whether their tab synchronizes input.
    pub open_many: Rc<OpenMany>,
    /// Opens an application pane beside the pane a connection was picked
    /// in, whose programs run on the machine it reaches.
    pub open_programs: Rc<OpenPrograms>,
    pub toast: Rc<dyn Fn(&str)>,
}

/// Opens an application pane for the machine a connection reaches, given
/// the pane the connection was picked in.
pub type OpenPrograms = dyn Fn(&gtk::Widget, &Launch);

/// Opens a connection pane running a connection, given the pane it was
/// picked in.
pub type Open = dyn Fn(&gtk::Widget, &Launch, Elsewhere);

/// Opens connection panes for several connections marked together, given
/// the pane they were marked in, which runs the first of them.
pub type OpenMany = dyn Fn(&gtk::Widget, &[Launch], Together, bool);

/// How several connections marked in a picker open, with the first in the
/// pane they were marked in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Together {
    /// Stacked on that pane, each with a tab in its header.
    Stacked,
    /// Beside it in its tab, as evenly as they fit.
    Tiled,
}

/// What the built-in sources are called, and what one of them says of your
/// own shell. The files and `insulr` have them as they are here. Docker
/// Sandboxes is the name of a program.
const BUILT_IN: &[Text] = &[
    // Translators: Connections are listed under it.
    gettext_noop("SSH hosts"),
    // Translators: Connections are listed under it.
    gettext_noop("Docker containers"),
    // Translators: Connections are listed under it.
    gettext_noop("Podman containers"),
    // Translators: Connections are listed under it.
    gettext_noop("Kubernetes pods"),
    // Translators: Connections are listed under it.
    gettext_noop("Shells on this computer"),
    // Translators: Beside one of the shells on this computer, in a list.
    gettext_noop("your login shell"),
];

/// `text` as it's shown: in the user's language, when it's one of `BUILT_IN`
/// that hasn't been changed.
fn shown_name(text: &str) -> String {
    BUILT_IN.iter().find(|own| own.english() == text).map_or_else(|| text.to_string(), |own| own.get())
}

/// What's kept of `text`, typed where `shown_name` put what was there: the
/// English of one of `BUILT_IN`.
fn kept_name(text: String) -> String {
    BUILT_IN.iter().find(|own| own.get() == text).map_or(text, |own| own.english().to_string())
}

/// Where a connection the picker lists comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Recent,
    Saved,
    Listed,
}

/// A connection a picker lists: where it's from, the heading it's listed
/// under, and the machine it reaches when a source says which (see
/// `model::host_of`), which can keep its shell.
#[derive(Debug, Clone)]
struct Offer {
    item: Item,
    origin: Origin,
    group: String,
    host: Option<String>,
}

impl Offer {
    fn new(item: Item, origin: Origin, group: &str, sources: &[Source]) -> Offer {
        let host = model::host_of(&item.launch(), sources);
        Offer { item, origin, group: group.to_string(), host }
    }

    /// The machine that keeps its shell, when it's kept there.
    fn kept_on(&self) -> Option<&str> {
        self.host.as_deref().filter(|_| self.item.keep == model::Keep::There)
    }
}

impl Pick for Offer {
    fn command(&self) -> &str {
        &self.item.command
    }
}

/// A row of a picker's list.
type Row = picker::Row<Offer>;

/// A source and what it has listed, once it has.
struct Listed {
    source: Source,
    listing: Option<Listing>,
}

/// What a picker offers: a profile's saved connections, what its sources
/// have listed, and the connections used lately.
#[derive(Default)]
struct Offered {
    file: RefCell<model::File>,
    sources: RefCell<Vec<Listed>>,
    recents: RefCell<Recents>,
    /// Counts listings, so one that's slow doesn't land after a newer one.
    listings: Cell<u64>,
}

struct Pane {
    env: Env,
    leaf: glib::WeakRef<gtk::Box>,
    /// The folder its connections, and its sources' commands, start in.
    dir: Option<String>,
    stack: gtk::Stack,
    /// The connections to pick from, under what's typed to find one.
    list: Rc<List<Offer>>,
    /// Says what's wrong with the profile's connections.toml.
    banner: adw::Banner,
    /// Back to the connection, while the picker shows over it.
    back: gtk::Button,
    /// The pane menu's way back.
    back_action: gio::SimpleAction,
    offered: Rc<Offered>,
    /// The connection the pane runs, or ran last.
    launch: RefCell<Option<Launch>>,
    /// A connection, by its command, and the directory at the other end
    /// its shell starts in when the pane runs it: where the shell was in
    /// the pane this one was split from (see `follow`).
    far_dir: RefCell<Option<(String, String)>>,
    /// While connections are marked: how many, and what opens them.
    marks: gtk::Revealer,
    marks_label: gtk::Label,
    /// The marked connections' tab synchronizes input once they open.
    sync: gtk::CheckButton,
    /// The terminal the next connection that keeps its shell there shows
    /// again, as it does once its link has failed, or once it's restored.
    reattach: RefCell<Option<String>>,
    /// The color the saved connection it runs gave the pane's header,
    /// while the header has it still (see `color_for`).
    colored: RefCell<Option<String>>,
}

thread_local! {
    /// The connection panes open, to list again once their profile's
    /// sources change.
    static PANES: RefCell<Vec<std::rc::Weak<Pane>>> = RefCell::default();
}

/// A connection pane in the place `env` gives, starting in `dir`: running
/// `launch` when `connect`, else on its picker with `launch` picked.
pub fn new(env: &Env, dir: Option<String>, launch: Option<Launch>, connect: bool) -> gtk::Widget {
    make(env, dir, launch, connect, None, None)
}

/// The same for a pane split from another, with `far` from `far_from`
/// that pane: when the new one runs the same connection, the shell at the
/// other end starts where the other pane's is.
pub fn new_beside(
    env: &Env,
    dir: Option<String>,
    launch: Option<Launch>,
    connect: bool,
    far: Option<(String, String)>,
) -> gtk::Widget {
    make(env, dir, launch, connect, None, far)
}

/// The pane of the connection `launch` that insulrd kept running, in
/// terminal `kept`.
pub fn restore(env: &Env, launch: Launch, kept: &terminals::Info) -> gtk::Widget {
    make(env, None, Some(launch), true, Some(kept), None)
}

/// The pane of the connection `launch`, whose shell the insulrd of the
/// machine it reaches keeps as terminal `id` (see `far::restore`).
pub fn restore_far(env: &Env, launch: Launch, id: &str) -> gtk::Widget {
    let leaf = make(env, None, Some(launch.clone()), false, None, None);
    if let Some(pane) = pane_of(&leaf) {
        *pane.reattach.borrow_mut() = Some(id.to_string());
        pane.connect_to(launch, None);
    }
    leaf
}

fn make(
    env: &Env,
    dir: Option<String>,
    launch: Option<Launch>,
    connect: bool,
    kept: Option<&terminals::Info>,
    far: Option<(String, String)>,
) -> gtk::Widget {
    let (placeholder, runs) = match &env.workspace {
        Some(workspace) => (
            gettext!("Find a connection, or type a command to run in {workspace}", workspace),
            // Translators: It is the program picked, or the command typed.
            gettext!("Runs it in {workspace}", workspace),
        ),
        None => (
            gettext("Find a connection, or type a command to run on this computer"),
            // Translators: It is the program picked, or the command typed.
            gettext("Runs it on this computer"),
        ),
    };
    let list = List::new(
        &placeholder,
        move |row, searching| line(row, searching, |command| gettext!("Run “{command}”", command), &runs),
        row_menu,
    );
    list.pick_nothing_untyped();
    list.set_empty_note(&gettext(
        // Translators: ssh is a command, and Enter and Ctrl+E are keys.
        "Nothing to connect to here yet. Type a command, such as ssh and a host, and press Enter, or Ctrl+E to save \
         it.",
    ));
    let refresh = gtk::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(gettext("List them again (Ctrl+R)"))
        .action_name("pick.refresh")
        .css_classes(["flat"])
        .build();
    let more = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text(gettext("Connections"))
        .css_classes(["flat"])
        .build();
    // While the picker shows over a connection that's still running, from
    // Connect to Another, this goes back to it, as Escape does.
    let back = gtk::Button::builder()
        .icon_name("go-previous-symbolic")
        .action_name("pick.back")
        .css_classes(["flat"])
        .visible(false)
        .build();
    let more_menu = gio::Menu::new();
    more_menu.append(Some(&gettext("Save a Connection…")), Some("pick.save-new"));
    more_menu.append(Some(&gettext("Sources…")), Some("pick.sources"));
    more.set_menu_model(Some(&more_menu));
    list.bar.prepend(&back);
    list.bar.append(&refresh);
    list.bar.append(&more);
    let banner = adw::Banner::builder().use_markup(false).build();
    let hints = picker::key_hints(PICKER_KEYS);
    // While some are marked: open them all, as tabs of this pane or panes
    // beside it, and their tab synchronizing input, as cssh does.
    let marks_label = gtk::Label::builder().xalign(0.0).hexpand(true).css_classes(["heading"]).build();
    let as_tabs = gtk::Button::builder()
        .label(gettext("Open as Tabs"))
        .tooltip_text(gettext("Stacked in this pane, each with a tab in its header (Enter)"))
        .action_name("pick.open-stacked")
        .css_classes(["suggested-action"])
        .build();
    let as_panes = gtk::Button::builder()
        .label(gettext("Open as Panes"))
        .tooltip_text(gettext("Side by side in this tab (Shift+Enter)"))
        .action_name("pick.open-tiled")
        .build();
    let sync = gtk::CheckButton::builder()
        .label(gettext("Synchronize input"))
        .tooltip_text(gettext("What's typed in one of them goes to all of them, as in cssh"))
        .build();
    let unmark = gtk::Button::builder()
        .icon_name("edit-clear-symbolic")
        .tooltip_text(gettext("Unmark them all"))
        .action_name("pick.unmark")
        .css_classes(["flat"])
        .build();
    let marks_bar = gtk::Box::builder().spacing(8).css_classes(["picker-marks"]).build();
    for part in [
        marks_label.upcast_ref::<gtk::Widget>(),
        sync.upcast_ref(),
        as_panes.upcast_ref(),
        as_tabs.upcast_ref(),
        unmark.upcast_ref(),
    ] {
        marks_bar.append(part);
    }
    // Let narrow panes clip the bar rather than cut off the list, which
    // would be as wide as it, shown or not.
    let marks_bar = gtk::ScrolledWindow::builder()
        .child(&marks_bar)
        .hscrollbar_policy(gtk::PolicyType::External)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .build();
    let marks = gtk::Revealer::builder().child(&marks_bar).reveal_child(false).build();
    // In the list's own box, whose actions its buttons are.
    list.widget.append(&marks);
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    column.append(&list.widget);
    column.append(&hints);
    let clamp = adw::Clamp::builder().maximum_size(760).child(&column).vexpand(true).build();
    let picker = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["picker"]).build();
    picker.append(&banner);
    picker.append(&clamp);

    let stack = gtk::Stack::builder().hexpand(true).vexpand(true).build();
    stack.add_named(&picker, Some("picker"));
    let leaf = panes::new_leaf(Kind::Connection, &stack, &env.host);
    panes::set_title(leaf.upcast_ref(), Kind::Connection.title(), &env.host);
    let pane_menu = gio::Menu::new();
    pane_menu.append(Some(&gettext("Connect to Another…")), Some("connection.pick"));
    pane_menu.append(Some(&gettext("Back to the Connection")), Some("connection.back"));
    pane_menu.append(Some(&gettext("Connection Sources…")), Some("connection.sources"));
    panes::add_menu_section(leaf.upcast_ref(), &pane_menu);

    let pane = Rc::new(Pane {
        env: env.clone(),
        leaf: leaf.downgrade(),
        dir,
        stack,
        list,
        banner,
        back,
        back_action: gio::SimpleAction::new("back", None),
        offered: Rc::default(),
        launch: RefCell::new(launch.clone()),
        far_dir: RefCell::new(far),
        marks,
        marks_label,
        sync,
        reattach: RefCell::default(),
        colored: RefCell::default(),
    });
    // The leaf owns the pane state; everything else holds weak references.
    PANE_KEY.set(&leaf, pane.clone());
    PANES.with(|panes| {
        let mut panes = panes.borrow_mut();
        panes.retain(|p| p.strong_count() > 0);
        panes.push(Rc::downgrade(&pane));
    });
    pane.connect(&leaf);
    match launch.filter(|_| connect) {
        Some(launch) => pane.connect_to(launch, kept),
        None => pane.refresh(),
    }
    leaf.upcast()
}

fn pane_of(leaf: &gtk::Widget) -> Option<Rc<Pane>> {
    PANE_KEY.get(leaf)
}

/// What runs sh on the machine `launch` reaches, for a workspace of
/// `profile` connecting there: its own, or what the profile's sources say
/// for its command (see `insulr_core::connections::remote_sh_of`).
pub fn remote_sh(profile: &str, launch: &Launch) -> Option<String> {
    let sources = model::File::load(profile).unwrap_or_default().sources();
    model::remote_sh_of(launch, &sources).filter(|u| !u.trim().is_empty())
}

/// The machine `launch` reaches that can keep the shells of a workspace of
/// `profile` connecting there, when the profile's sources say which it is
/// (see `insulr_core::connections::host_of`).
pub fn host(profile: &str, launch: &Launch) -> Option<String> {
    let sources = model::File::load(profile).unwrap_or_default().sources();
    model::host_of(launch, &sources)
}

/// What keeps a SOCKS proxy through the machine `launch` reaches, for the
/// browser of a workspace of `profile` connecting there, with `{port}`
/// still to fill in: its own, or what the profile's sources say for its
/// command (see `insulr_core::connections::tunnel_of`).
pub fn tunnel_command(profile: &str, launch: &Launch) -> Option<String> {
    let sources = model::File::load(profile).unwrap_or_default().sources();
    model::tunnel_of(launch, &sources).filter(|t| !t.trim().is_empty())
}

/// What it takes to run a program on the machine a connection reaches,
/// with its windows here (see `insulr_core::remote`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reach {
    /// What runs sh there, when something does: nothing runs there
    /// without it.
    pub remote_sh: Option<String>,
    /// What keeps a socket there connected to one here, with `{remote}`
    /// and `{local}` to fill in; empty to go through `remote_sh`.
    pub forward: String,
    /// Options for waypipe at both ends.
    pub waypipe: String,
    /// The programs' sound plays here.
    pub sound: bool,
}

/// How a program is run on the machine `launch` reaches, for an
/// application pane of `profile`: each as the connection says itself, or
/// as the profile's sources say for its command.
pub fn reach(profile: &str, launch: &Launch) -> Reach {
    let sources = model::File::load(profile).unwrap_or_default().sources();
    Reach {
        remote_sh: model::remote_sh_of(launch, &sources).filter(|u| !u.trim().is_empty()),
        forward: model::forward_of(launch, &sources).unwrap_or_default(),
        waypipe: model::waypipe_of(launch, &sources).unwrap_or_default(),
        sound: model::sound_of(launch, &sources),
    }
}

/// The connection the pane at `leaf` runs, or ran last, if it's a
/// connection pane: what a pane split from it offers first, and what it
/// takes to start it again.
pub fn launch(leaf: &gtk::Widget) -> Option<Launch> {
    pane_of(leaf)?.launch.borrow().clone()
}

/// The connection connection pane `leaf` is connected to, while it is.
pub fn running(leaf: &gtk::Widget) -> Option<Launch> {
    let pane = pane_of(leaf)?;
    pane.stack.child_by_name("session")?;
    pane.launch.borrow().clone()
}

/// The connection connection pane `leaf` runs, by its command, and the
/// directory its shell is in at the other end, when the shell says, or the
/// insulrd there that keeps it does (see `terminal::far_directory`): where
/// a pane split from it starts that connection's shell.
pub fn far_from(leaf: &gtk::Widget) -> Option<(String, String)> {
    Some((launch(leaf)?.command, terminal::far_directory(leaf)?))
}

/// The connections to offer outside a pane, as the palette does: those
/// used lately in `workspace` (`None` for this computer), then those saved
/// in `profile`, each once.
pub fn offered(profile: &str, workspace: Option<&str>) -> Vec<Launch> {
    let (mut offered, saved) = recent_and_saved(profile, workspace);
    offered.extend(saved);
    let mut seen = std::collections::HashSet::new();
    offered.retain(|l| seen.insert(l.command.clone()));
    offered
}

/// The connection called `name`, or else whose command is `name`: one saved
/// in `profile`, or else one used lately in `workspace` (`None` for this
/// computer). `offered` has only one of those with the same command, whose
/// names can differ.
pub fn named(profile: &str, workspace: Option<&str>, name: &str) -> Option<Launch> {
    let (recent, saved) = recent_and_saved(profile, workspace);
    find_named(saved.into_iter().chain(recent).collect(), name)
}

fn find_named(mut known: Vec<Launch>, name: &str) -> Option<Launch> {
    let command = Launch::typed(name).command;
    let runs = |l: &Launch| l.command == command || l.shown() == name;
    let at = known.iter().position(|l| l.name == name).or_else(|| known.iter().position(runs))?;
    Some(known.swap_remove(at))
}

/// The connections used lately in `workspace`, newest first, and those saved
/// in `profile`.
fn recent_and_saved(profile: &str, workspace: Option<&str>) -> (Vec<Launch>, Vec<Launch>) {
    let recent = Recents::load(profile).of(workspace).take(RECENT_SHOWN).cloned().collect();
    let saved = model::File::load(profile).map(|f| f.connections).unwrap_or_default();
    (recent, saved.iter().map(|c| Item::saved(c).launch()).collect())
}

/// The folder the connection pane at `leaf` started in.
pub fn directory(leaf: &gtk::Widget) -> Option<String> {
    pane_of(leaf)?.dir.clone()
}

impl Offered {
    /// Reads `profile`'s connections and lists its sources' again where
    /// `place` is, calling `listed` as each answers. With a connections.toml
    /// that can't be read, what was read before stays, and the error says
    /// what's wrong with the file.
    fn refresh(
        self: &Rc<Self>,
        profile: &str,
        place: &Place,
        listed: impl Fn() + Clone + 'static,
    ) -> Result<(), String> {
        let number = self.listings.get() + 1;
        self.listings.set(number);
        let loaded = model::File::load(profile).map(|file| *self.file.borrow_mut() = file);
        *self.recents.borrow_mut() = Recents::load(profile);
        let sources: Vec<Source> = self.file.borrow().sources().into_iter().filter(|s| s.enabled).collect();
        *self.sources.borrow_mut() = sources.iter().map(|s| Listed { source: s.clone(), listing: None }).collect();
        let ctl = terminal::insulr_path();
        for (i, source) in sources.into_iter().enumerate() {
            let (send, receive) = async_channel::bounded(1);
            let (place, ctl) = (place.clone(), ctl.clone());
            std::thread::spawn(move || {
                let _ = send.send_blocking(model::list(&source, &place, &ctl, source.list_timeout()));
            });
            let (weak, listed) = (Rc::downgrade(self), listed.clone());
            glib::spawn_future_local(async move {
                let Ok(listing) = receive.recv().await else { return };
                let Some(offered) = weak.upgrade().filter(|o| o.listings.get() == number) else { return };
                if let Some(source) = offered.sources.borrow_mut().get_mut(i) {
                    source.listing = Some(listing);
                }
                listed();
            });
        }
        loaded.map_err(|e| format!("{e:#}"))
    }

    /// While nothing's typed: those used lately in `workspace`, those
    /// saved, and each source's, under their headings, with what each
    /// source is doing.
    fn grouped(&self, workspace: Option<&str>) -> Vec<Row> {
        let sources = self.file.borrow().sources();
        let group = |rows: &mut Vec<Row>, heading: &str, origin: Origin, items: Vec<Item>| {
            if !items.is_empty() {
                rows.push(picker::Row::Heading(heading.to_string()));
                rows.extend(
                    items.into_iter().map(|item| picker::Row::Item(Offer::new(item, origin, heading, &sources))),
                );
            }
        };
        let mut rows = Vec::new();
        let recent = self.recent_items(workspace).into_iter().take(RECENT_SHOWN).collect();
        group(&mut rows, &pgettext("connections", "Recent"), Origin::Recent, recent);
        let saved: Vec<Item> = self.file.borrow().connections.iter().map(Item::saved).collect();
        group(&mut rows, &pgettext("connections", "Saved"), Origin::Saved, saved.clone());
        let mut failed = Vec::new();
        for listed in self.sources.borrow().iter() {
            let title = shown_name(&listed.source.title);
            match &listed.listing {
                None => {
                    rows.push(picker::Row::Heading(title));
                    // Translators: Until the connections of a source have
                    // come.
                    rows.push(picker::Row::Note(gettext("Listing…")));
                }
                Some(Listing::Items(items, left_out)) => {
                    failed.extend(left_out.iter().take(LEFT_OUT_SHOWN).map(|out| (title.clone(), why_left_out(out))));
                    // One that's saved is listed once, as the saved one,
                    // which has its settings.
                    let unsaved = items.iter().filter(|item| !saved.iter().any(|s| s.command == item.command));
                    group(&mut rows, &title, Origin::Listed, unsaved.cloned().collect())
                }
                Some(Listing::Missing) => {}
                Some(Listing::Failed(why)) => failed.push((title, why_unlisted(why))),
            }
        }
        // Those that couldn't list, or not all, go last, a line each.
        for (title, why) in failed {
            rows.push(picker::Row::Note(i18n::labeled(&title, &why)));
        }
        rows
    }

    /// Every connection that matches `query`, best first, then what's
    /// typed as a command of its own.
    fn found(&self, workspace: Option<&str>, query: &str) -> Vec<Row> {
        let sources = self.file.borrow().sources();
        let offer = |item: Item, origin: Origin, group: &str| Offer::new(item, origin, group, &sources);
        let mut candidates: Vec<Offer> = self
            .recent_items(workspace)
            .into_iter()
            .map(|i| offer(i, Origin::Recent, &pgettext("connections", "Recent")))
            .collect();
        candidates.extend(
            self.file
                .borrow()
                .connections
                .iter()
                .map(|c| offer(Item::saved(c), Origin::Saved, &pgettext("connections", "Saved"))),
        );
        for listed in self.sources.borrow().iter() {
            if let Some(Listing::Items(items, _)) = &listed.listing {
                let title = shown_name(&listed.source.title);
                candidates.extend(items.iter().map(|i| offer(i.clone(), Origin::Listed, &title)));
            }
        }
        let mut rows = ranked(query, candidates);
        rows.push(picker::Row::Typed(query.to_string()));
        rows
    }

    /// Those used lately in `workspace`, with what their sources list about
    /// them now.
    fn recent_items(&self, workspace: Option<&str>) -> Vec<Item> {
        let recents = self.recents.borrow();
        let sources = self.sources.borrow();
        let file = self.file.borrow();
        recents
            .of(workspace)
            .map(|launch| {
                let listed = sources.iter().find_map(|l| match &l.listing {
                    Some(Listing::Items(items, _)) => items.iter().find(|i| i.command == launch.command),
                    _ => None,
                });
                let saved = file.saved_running(&launch.command);
                // Where its shell is kept, as it's saved, else as it was used.
                let keep = saved.map_or(launch.keep, |saved| saved.keep);
                let mut item = listed.cloned().or(saved.map(Item::saved)).unwrap_or_else(|| Item {
                    name: launch.name.clone(),
                    detail: match launch.source.is_empty() {
                        true => launch.shown(),
                        false => launch.source.clone(),
                    },
                    status: String::new(),
                    command: launch.command.clone(),
                    env: launch.env.clone(),
                    source: launch.source.clone(),
                    icon: String::new(),
                    remote_sh: launch.remote_sh.clone(),
                    tunnel: launch.tunnel.clone(),
                    forward: launch.forward.clone(),
                    waypipe: launch.waypipe.clone(),
                    sound: launch.sound,
                    keep,
                });
                item.keep = keep;
                item.icon = "document-open-recent-symbolic".into();
                item
            })
            .collect()
    }
}

/// Those of `candidates` that match `query`: each command once, as used
/// lately when it was, and the best first, those called what's typed before
/// those that only mention it (see `palette::rank`). Ties keep their order.
fn ranked(query: &str, mut candidates: Vec<Offer>) -> Vec<Row> {
    let mut seen = std::collections::HashSet::new();
    candidates.retain(|offer| seen.insert(offer.item.command.clone()));
    let mut scored: Vec<((u32, i32), usize)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(i, offer)| {
            let mut rest = format!("{} {}", shown_name(&offer.item.detail), offer.group);
            // By its source's English name too, which the docs have.
            if offer.origin == Origin::Listed && offer.item.source != offer.group {
                rest = format!("{rest} {}", offer.item.source);
            }
            palette::rank(query, &offer.item.name, &rest).map(|rank| (rank, i))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(SHOWN).map(|(_, i)| picker::Row::Item(candidates[i].clone())).collect()
}

impl Pane {
    fn connect(self: &Rc<Self>, leaf: &gtk::Box) {
        let weak = Rc::downgrade(self);
        self.list.on_changed(glib::clone!(
            #[strong]
            weak,
            move || {
                if let Some(pane) = weak.upgrade() {
                    pane.fill(None);
                }
            }
        ));
        self.list.on_chosen(glib::clone!(
            #[strong]
            weak,
            move |index| {
                let Some(pane) = weak.upgrade() else { return };
                match pane.list.marked().is_empty() {
                    true => pane.activate(index),
                    false => pane.open_marked(Together::Stacked),
                }
            }
        ));
        self.list.allow_marking(glib::clone!(
            #[strong]
            weak,
            move || {
                if let Some(pane) = weak.upgrade() {
                    pane.show_marks();
                }
            }
        ));
        self.list.on_pressed(glib::clone!(
            #[strong]
            weak,
            move |key, state| {
                let Some(pane) = weak.upgrade() else { return false };
                let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
                let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
                match key {
                    gdk::Key::Return | gdk::Key::KP_Enter if shift && !pane.list.marked().is_empty() => {
                        pane.open_marked(Together::Tiled)
                    }
                    gdk::Key::e if ctrl => pane.keep(pane.list.selected()),
                    gdk::Key::Delete | gdk::Key::KP_Delete if shift => pane.remove(pane.list.selected()),
                    gdk::Key::r if ctrl => pane.refresh(),
                    gdk::Key::F5 => pane.refresh(),
                    _ => return false,
                }
                true
            }
        ));
        // What the rows' menus do, given a row's place, and the buttons
        // beside what's typed.
        let row_action = |name: &str, f: fn(&Rc<Pane>, Option<usize>)| {
            let weak = weak.clone();
            self.list.row_action(name, move |index| {
                if let Some(pane) = weak.upgrade() {
                    f(&pane, index);
                }
            });
        };
        row_action("go", |p, i| p.activate(i));
        row_action("new-tab", |p, i| p.open_elsewhere(i, Elsewhere::Tab));
        row_action("split-right", |p, i| p.open_elsewhere(i, Elsewhere::Right));
        row_action("split-down", |p, i| p.open_elsewhere(i, Elsewhere::Down));
        row_action("keep", |p, i| p.keep(i));
        row_action("keep-there", |p, i| p.keep_there(i));
        row_action("remove", |p, i| p.remove(i));
        row_action("copy", |p, i| p.copy(i));
        row_action("programs", |p, i| p.open_programs(i));
        row_action("mark", |p, i| p.list.toggle_mark(i));
        let with = |f: fn(&Rc<Pane>)| {
            let weak = weak.clone();
            move || {
                if let Some(pane) = weak.upgrade() {
                    f(&pane);
                }
            }
        };
        self.list.action("refresh", with(Pane::refresh));
        self.list.action("open-stacked", with(|p| p.open_marked(Together::Stacked)));
        self.list.action("open-tiled", with(|p| p.open_marked(Together::Tiled)));
        self.list.action("unmark", with(|p| p.list.clear_marks()));
        self.list.action("back", with(Pane::back_to_session));
        self.list.on_escape(with(Pane::back_to_session));
        self.list.action("save-new", with(|p| p.ask(None, model::Connection::default())));
        self.list.action("sources", with(Pane::sources_dialog));

        let pane_actions = gio::SimpleActionGroup::new();
        for (name, f) in [("pick", Pane::pick_another as fn(&Rc<Pane>)), ("sources", Pane::sources_dialog)] {
            let action = gio::SimpleAction::new(name, None);
            let run = with(f);
            action.connect_activate(move |_, _| run());
            pane_actions.add_action(&action);
        }
        let run = with(Pane::back_to_session);
        self.back_action.connect_activate(move |_, _| run());
        self.back_action.set_enabled(false);
        pane_actions.add_action(&self.back_action);
        leaf.insert_action_group("connection", Some(&pane_actions));
    }

    /// Reads the profile's connections and lists its sources' again, saying
    /// what's wrong with its connections.toml when it can't be read.
    fn refresh(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        let listed = move || {
            if let Some(pane) = weak.upgrade() {
                pane.fill(None);
            }
        };
        match self.offered.refresh(&self.env.profile, &self.place(), listed) {
            Ok(()) => self.banner.set_revealed(false),
            Err(e) => {
                self.banner.set_title(&e);
                self.banner.set_revealed(true);
            }
        }
        self.fill(None);
    }

    fn place(&self) -> Place {
        Place { workspace: self.env.workspace.clone(), dir: self.dir.clone() }
    }

    /// Fills the list for what's typed, picking the one running `pick`,
    /// else the one picked by hand, else the best match, or while nothing's
    /// typed, the pane's own connection.
    fn fill(&self, pick: Option<&str>) {
        let query = self.list.query();
        let launched = self.launch.borrow().as_ref().filter(|_| query.is_empty()).map(|l| l.command.clone());
        let wanted = pick.map(String::from).or_else(|| self.list.kept()).or(launched);
        let workspace = self.env.workspace.as_deref();
        let rows =
            if query.is_empty() { self.offered.grouped(workspace) } else { self.offered.found(workspace, &query) };
        self.list.show(rows, wanted.as_deref());
    }

    /// What the row at `index` connects to: its connection, or what's
    /// typed, run as one.
    fn launch_at(&self, index: Option<usize>) -> Option<Launch> {
        match index.and_then(|i| self.list.row(i))? {
            picker::Row::Item(offer) => Some(offer.item.launch()),
            picker::Row::Typed(command) => Some(Launch::typed(&command)),
            _ => None,
        }
    }

    /// Connects to the connection at `index`, or runs what's typed there,
    /// in place of the one the picker shows over, asking first while that
    /// one runs something.
    fn activate(self: &Rc<Self>, index: Option<usize>) {
        let Some(launch) = self.launch_at(index) else { return };
        let weak = Rc::downgrade(self);
        self.confirm_end(move || {
            if let Some(pane) = weak.upgrade() {
                pane.connect_to(launch.clone(), None);
            }
        });
    }

    /// Says how many connections are marked, while any are.
    fn show_marks(&self) {
        let marked = self.list.marked().len();
        self.marks.set_reveal_child(marked > 0);
        // Translators: How many connections are marked.
        self.marks_label.set_label(&ngettext!("{n} marked", "{n} marked", marked));
    }

    /// Opens every connection marked: the first in place of the one the
    /// picker shows over, asking first while that one runs something, and
    /// the others with it, as `together` says.
    fn open_marked(self: &Rc<Self>, together: Together) {
        let launches: Vec<Launch> = self.list.marked().into_iter().map(|offer| offer.item.launch()).collect();
        if launches.is_empty() {
            return;
        }
        let weak = Rc::downgrade(self);
        self.confirm_end(move || {
            let (Some(pane), Some((first, rest))) = (weak.upgrade(), launches.split_first()) else { return };
            let Some(leaf) = pane.leaf.upgrade() else { return };
            let sync = pane.sync.is_active();
            pane.list.clear_marks();
            pane.connect_to(first.clone(), None);
            (pane.env.open_many)(leaf.upcast_ref(), rest, together, sync);
        });
    }

    /// Opens an application pane beside this one for the programs of the
    /// machine the connection at `index` reaches.
    fn open_programs(self: &Rc<Self>, index: Option<usize>) {
        if let (Some(launch), Some(leaf)) = (self.launch_at(index), self.leaf.upgrade()) {
            (self.env.open_programs)(leaf.upcast_ref(), &launch);
        }
    }

    fn open_elsewhere(self: &Rc<Self>, index: Option<usize>, elsewhere: Elsewhere) {
        // The pane it opens in counts it as used.
        if let (Some(launch), Some(leaf)) = (self.launch_at(index), self.leaf.upgrade()) {
            (self.env.open)(leaf.upcast_ref(), &launch, elsewhere);
        }
    }

    /// Puts `launch` first among those used lately here.
    fn used(&self, launch: &Launch) {
        // Read again, as other panes use them too.
        let mut recents = Recents::load(&self.env.profile);
        recents.used(self.env.workspace.as_deref(), launch);
        if let Err(e) = recents.save(&self.env.profile) {
            (self.env.toast)(&gettext!("Couldn't keep the connections used lately: {error}", error = format!("{e:#}")));
        }
        *self.offered.recents.borrow_mut() = recents;
    }

    /// Copies the command of the row at `index`, as it would run here.
    fn copy(&self, index: Option<usize>) {
        let launch = match index.and_then(|i| self.list.row(i)) {
            Some(picker::Row::Item(offer)) => offer.item.launch(),
            _ => return self.list.copy(index),
        };
        let start = ShellStart { login: self.env.app.settings.borrow().login_shells, integration: false };
        let command = launch.command_with(&self.env.terminal.default_env(), start);
        self.stack.clipboard().set_text(&model::by_hand(&command));
    }

    /// Runs `launch` in the pane's terminal, or with `kept`, shows it
    /// running in that terminal, which insulrd kept: in the built-in
    /// terminal, or the one Preferences pick (see `connect_in`). One that
    /// keeps its shell there has the insulrd there keep it, in either.
    fn connect_to(self: &Rc<Self>, launch: Launch, kept: Option<&terminals::Info>) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        if kept.is_none() {
            self.used(&launch);
        }
        *self.launch.borrow_mut() = Some(launch.clone());
        self.color_for(&leaf, Some(&launch));
        self.end_session(&leaf);
        let other = app::terminal_for(&self.env.app.settings.borrow());
        // A shell it starts here is started as the terminals' are: with the
        // shell integration in the built-in terminal, which reads it.
        let start = {
            let settings = self.env.app.settings.borrow();
            ShellStart { login: settings.login_shells, integration: settings.shell_integration && other.is_none() }
        };
        let far_dir =
            self.far_dir.borrow().clone().filter(|(command, _)| *command == launch.command).map(|(_, dir)| dir);
        // One that ssh alone makes can be made again by itself.
        let comes_back = self.env.app.settings.borrow().reconnect_dropped;
        let command = launch.command_anywhere(&self.env.terminal.default_env(), start);
        let reconnects = (comes_back && insulr_core::reconnect::reaches(&command).is_some())
            .then(|| terminal::Reconnects { command, directory: far_dir.clone() });
        let program = terminal::Program {
            kind: Kind::Connection,
            label: launch.name.clone(),
            // The variables its terminal sets, which `{env}` passes on.
            words: launch.words_in(&self.env.terminal.default_env(), start, far_dir.as_deref()),
            hold: false,
            launch: Some(launch.clone()),
            file: None,
            pane_type: None,
            reconnects,
        };
        let there = kept.is_none().then(|| self.there(&launch)).flatten();
        if let Some(other) = other {
            let there = there.map(|there| (there, far_dir));
            let session = self.connect_in(&leaf, other, &program, kept, there);
            return self.show_session(&leaf, &session);
        }
        // Each drops the terminal whose keys asked for it, so once they've
        // been handled.
        let (restart, back) = (Rc::downgrade(self), Rc::downgrade(self));
        let again = terminal::Again {
            restart: Rc::new(move |leaf| {
                let Some(pane) = restart.upgrade() else { return };
                // One kept there starts again as the same terminal, which
                // runs on there when only its link failed.
                if let Some(id) = terminal::let_go(leaf) {
                    *pane.reattach.borrow_mut() = Some(id);
                }
                let launch = pane.launch.borrow().clone();
                if let Some(launch) = launch {
                    glib::idle_add_local_once(move || pane.connect_to(launch, None));
                }
            }),
            back: Some(Rc::new(move |_| {
                if let Some(pane) = back.upgrade() {
                    glib::idle_add_local_once(move || pane.show_picker());
                }
            })),
            keep: self.could_keep(&launch).map(|host| {
                let pane = Rc::downgrade(self);
                let keep: Rc<terminal::WithPane> = Rc::new(move |_| {
                    let Some(pane) = pane.upgrade() else { return };
                    let launch = pane.launch.borrow().clone();
                    if let Some(launch) = launch {
                        glib::idle_add_local_once(move || pane.keep_there_and_connect(launch));
                    }
                });
                (host, keep)
            }),
        };
        // There, its shell starts where the pane it's split from is.
        let dir = match &there {
            Some(_) => far_dir,
            None => self.dir.clone(),
        };
        let terminal = &self.env.terminal;
        let session = terminal::start(&leaf, terminal, &Rc::default(), dir, Some(Rc::new(program)), again, kept, there);
        self.show_session(&leaf, &session);
    }

    /// The machine `launch` reaches, when a source says which and its
    /// shell isn't kept there already.
    fn could_keep(&self, launch: &Launch) -> Option<String> {
        if launch.keep == model::Keep::There {
            return None;
        }
        model::host_of(launch, &self.offered.file.borrow().sources())
    }

    /// Saves `launch` with its shell kept on the machine it reaches, and
    /// connects to it again so.
    fn keep_there_and_connect(self: &Rc<Self>, launch: Launch) {
        let saved = self.offered.file.borrow().saved_running(&launch.command).cloned();
        let keep = model::Keep::There;
        let edited = match &saved {
            Some(saved) => model::Connection { keep, ..saved.clone() },
            None => model::Connection {
                name: launch.name.clone(),
                command: launch.command.clone(),
                detail: launch.source.clone(),
                env: launch.env.clone(),
                remote_sh: launch.remote_sh.clone(),
                tunnel: launch.tunnel.clone(),
                forward: launch.forward.clone(),
                waypipe: launch.waypipe.clone(),
                sound: launch.sound,
                keep,
                ..Default::default()
            }
            .folded(),
        };
        self.save_connection(saved.as_ref(), &self.listed(), Some(edited));
        self.connect_to(Launch { keep, ..launch }, None);
    }

    /// The terminal that keeps `launch`'s shell on the machine it reaches,
    /// when it says to keep it there: on that machine, by what ssh calls
    /// it, showing the terminal to show again, if there's one. Without a
    /// source that says which machine that is, it runs here.
    fn there(&self, launch: &Launch) -> Option<terminal::There> {
        if launch.keep != model::Keep::There {
            return None;
        }
        let sources = model::File::load(&self.env.profile).unwrap_or_default().sources();
        let Some(host) = model::host_of(launch, &sources) else {
            (self.env.toast)(&gettext!(
                "{name} keeps its shell there, but no connection source says which machine that is, so it runs here",
                name = launch.name
            ));
            return None;
        };
        Some(terminal::There { host, id: self.reattach.take() })
    }

    /// Runs `program`, the pane's connection, in `other`, the terminal
    /// Preferences pick, or with `kept`, shows it running in that terminal,
    /// which insulrd kept. With `there`, the insulrd of another machine
    /// keeps its shell, which starts in the directory given there. Once the
    /// terminal's window has gone, the pane connects again or goes back to
    /// the picker when Enter or Escape was pressed there, else closes, as
    /// it does once the connection ends in the built-in terminal. When the
    /// terminal itself fails, the pane goes back to the picker, saying so.
    fn connect_in(
        self: &Rc<Self>,
        leaf: &gtk::Box,
        other: app::TerminalCommand,
        program: &terminal::Program,
        kept: Option<&terminals::Info>,
        there: Option<(terminal::There, Option<String>)>,
    ) -> gtk::Widget {
        let id = match &there {
            Some((there, _)) => there.id.clone().unwrap_or_else(terminals::new_id),
            None => kept.map_or_else(terminals::new_id, |kept| kept.id.clone()),
        };
        let relay = match &there {
            Some((there, dir)) => {
                let (env, again) = (&self.env.terminal, there.id.is_some());
                terminal::far_connection_command(env, &id, program, &there.host, dir.as_deref(), again)
            }
            None => terminal::connection_command(&self.env.terminal, &id, program, kept.is_some()),
        };
        let words: Vec<String> = other.words.into_iter().chain(other.exec).chain(relay).collect();
        let weak = Rc::downgrade(self);
        let asked = id.clone();
        let ended = Rc::new(move |how: app::Ended| {
            let choice = terminals::take_choice(&asked);
            if let Some(leaf) = weak.upgrade().and_then(|pane: Rc<Self>| pane.leaf.upgrade()) {
                crate::reconnecting::ended(leaf.upcast_ref());
            }
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                let Some(pane) = weak.upgrade() else { return };
                match (choice, how) {
                    (Some(Choice::Again), _) => {
                        // One kept there shows the same terminal again,
                        // which runs on there when only its link failed.
                        if let Some(id) = pane.leaf.upgrade().and_then(|leaf| app::let_go(leaf.upcast_ref())) {
                            *pane.reattach.borrow_mut() = Some(id);
                        }
                        let launch = pane.launch.borrow().clone();
                        if let Some(launch) = launch {
                            pane.connect_to(launch, None);
                        }
                    }
                    (Some(Choice::Back), _) => pane.show_picker(),
                    (None, app::Ended::Closed) => {
                        if let Some(leaf) = pane.leaf.upgrade() {
                            (pane.env.host)(leaf.upcast_ref(), Command::Ended);
                        }
                    }
                    (None, app::Ended::Failed(text)) => {
                        pane.show_picker();
                        (pane.env.toast)(&text);
                    }
                }
            });
        });
        let held = match there {
            Some((there, _)) => {
                let far = crate::far::Far::new(&there.host, &id, leaf.upcast_ref());
                let saved = terminal::Saved {
                    app: crate::APP_ID.into(),
                    view: self.env.terminal.view.clone(),
                    program: Some(program.clone()),
                    env: None,
                    dotenv: String::new(),
                };
                Some(app::Held::There(far, Box::new(saved)))
            }
            None => {
                let keeps = kept.is_some() || self.env.terminal.shared.settings.borrow().keep_panes;
                let pid = kept.and_then(|kept| kept.ended.is_none().then_some(kept.pid));
                keeps.then_some(app::Held::Here(&id, pid))
            }
        };
        let session = app::start_terminal(&self.env.app, leaf, &program.label, &words, self.dir.clone(), held, ended);
        crate::reconnecting::follow(leaf.upcast_ref(), &id);
        session
    }

    /// Shows `session`, the terminal the pane's connection runs in, and
    /// gives it the focus.
    fn show_session(&self, leaf: &gtk::Box, session: &gtk::Widget) {
        self.stack.add_named(session, Some("session"));
        self.stack.set_visible_child(session);
        self.picking_over(false);
        let leaf = leaf.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(leaf) = leaf.upgrade() {
                panes::focus(leaf.upcast_ref());
            }
        });
    }

    /// Gives the pane's header the color of the saved connection `launch`
    /// runs, or none without one, in place of the color the connection it
    /// ran gave it. A color of its own, from before that or since, stays.
    fn color_for(&self, leaf: &gtk::Box, launch: Option<&Launch>) {
        let file = launch.map(|_| model::File::load(&self.env.profile).unwrap_or_default());
        let wanted = launch
            .zip(file.as_ref())
            .and_then(|(launch, file)| file.saved_running(&launch.command))
            .map(|saved| saved.color.to_ascii_lowercase())
            .filter(|color| panes::is_color(color));
        let now = panes::color(leaf.upcast_ref());
        let given = self.colored.take();
        if now.is_some() && now != given && now != wanted {
            return;
        }
        if now != wanted {
            panes::set_color(leaf.upcast_ref(), wanted.as_deref());
        }
        *self.colored.borrow_mut() = wanted;
    }

    /// Drops the pane's terminal, ending what it runs.
    fn end_session(&self, leaf: &gtk::Box) {
        if let Some(session) = self.stack.child_by_name("session") {
            terminal::forget(leaf.upcast_ref());
            app::stop_terminal(leaf.upcast_ref());
            self.stack.remove(&session);
        }
    }

    /// Ends the connection, if there's one, and shows the picker, listing
    /// again.
    fn show_picker(self: &Rc<Self>) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        self.end_session(&leaf);
        self.color_for(&leaf, None);
        self.picking_over(false);
        self.stack.set_visible_child_name("picker");
        panes::set_title(leaf.upcast_ref(), Kind::Connection.title(), &self.env.host);
        self.list.entry.set_text("");
        self.refresh();
        self.list.entry.grab_focus();
    }

    /// Connect to Another, in the pane's menu: the picker, over the
    /// connection while it's still there, which Escape goes back to.
    /// Connecting to another ends it.
    fn pick_another(self: &Rc<Self>) {
        if self.stack.child_by_name("session").is_none() {
            return self.show_picker();
        }
        self.picking_over(true);
        self.stack.set_visible_child_name("picker");
        self.list.entry.set_text("");
        self.refresh();
        self.list.entry.grab_focus();
    }

    /// Back to the connection the picker shows over, if it does.
    fn back_to_session(self: &Rc<Self>) {
        let (Some(leaf), Some(session)) = (self.leaf.upgrade(), self.stack.child_by_name("session")) else { return };
        self.picking_over(false);
        self.stack.set_visible_child(&session);
        panes::focus(leaf.upcast_ref());
    }

    /// Shows the ways back to the connection while the picker shows over
    /// it, or hides them.
    fn picking_over(&self, on: bool) {
        let name = self.launch.borrow().as_ref().map(|l| l.name.clone()).unwrap_or_default();
        // Translators: {name} is a connection, and Escape a key.
        self.back.set_tooltip_text(Some(&gettext!("Back to {name} (Escape)", name)));
        self.back.set_visible(on);
        self.back_action.set_enabled(on);
    }

    /// Runs `then` once the connection the picker shows over may end:
    /// at once unless it's running something, else once that's confirmed.
    fn confirm_end(self: &Rc<Self>, then: impl Fn() + 'static) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        let live = self.stack.child_by_name("session").is_some();
        let running = live.then(|| terminal::busy(leaf.upcast_ref()).or_else(|| app::busy(leaf.upcast_ref())));
        let Some(running) = running.flatten() else { return then() };
        let name = self.launch.borrow().as_ref().map(|l| l.name.clone()).unwrap_or_default();
        let body = match running.is_empty() {
            true => gettext("It's running something, which would end with it."),
            false => gettext!("It's running {running}, which would end with it.", running),
        };
        let dialog = adw::AlertDialog::new(Some(&gettext!("End the connection to {name}?", name)), Some(&body));
        dialog.add_responses(&[
            ("cancel", &gettext("Cancel")),
            (
                "end",
                // Translators: It is the connection.
                &gettext("End It"),
            ),
        ]);
        dialog.set_response_appearance("end", adw::ResponseAppearance::Destructive);
        dialog.set_close_response("cancel");
        dialog.connect_response(Some("end"), move |_, _| then());
        dialog.present(Some(&leaf));
    }

    /// Ctrl+E: edits the saved connection at `index`, or saves the one
    /// there, or what's typed, as a connection.
    fn keep(self: &Rc<Self>, index: Option<usize>) {
        let typed = |command: String| model::Connection { name: command.clone(), command, ..Default::default() };
        let new = match index.and_then(|i| self.list.row(i)) {
            Some(picker::Row::Item(offer)) => model::Connection { detail: String::new(), ..offer.item.to_saved() },
            Some(picker::Row::Typed(command)) => typed(command),
            _ => typed(self.list.query()),
        };
        let saved = {
            let file = self.offered.file.borrow();
            match index.and_then(|i| self.list.row(i)) {
                Some(picker::Row::Item(offer)) => file.saved_as(&offer.item).cloned(),
                _ => file.saved_running(&new.command).filter(|_| !new.command.is_empty()).cloned(),
            }
        };
        match saved {
            Some(saved) => self.ask(Some(saved.clone()), saved),
            None => self.ask(None, new),
        }
    }

    /// Keeps the shell of the connection at `index` on the machine it
    /// reaches, or stops, saving that: one that isn't saved is saved as
    /// it's listed, as Ctrl+E then Save does.
    fn keep_there(self: &Rc<Self>, index: Option<usize>) {
        let Some(picker::Row::Item(offer)) = index.and_then(|i| self.list.row(i)) else { return };
        let keep = match offer.kept_on() {
            Some(_) => model::Keep::Here,
            None => model::Keep::There,
        };
        let saved = self.offered.file.borrow().saved_as(&offer.item).cloned();
        match saved {
            Some(saved) => {
                self.save_connection(Some(&saved), &self.listed(), Some(model::Connection { keep, ..saved.clone() }))
            }
            None => self.save_connection(None, &[], Some(model::Connection { keep, ..offer.item.to_saved() })),
        }
    }

    /// Asks for a connection's name, command and detail, starting from
    /// `start`, to save in place of `original`, or as a new one.
    fn ask(self: &Rc<Self>, original: Option<model::Connection>, start: model::Connection) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        // Only a machine a source names can keep its shell.
        let sources = self.offered.file.borrow().sources();
        let reaches = model::host_of(&Item::saved(&start).launch(), &sources);
        let keep_there =
            reaches.map(|host| gettext!("Keep its shell running on {host} when the connection drops", host));
        let mut switches = vec![(gettext("Programs run there play their sound here"), start.sound)];
        if let Some(keep_there) = keep_there {
            switches.push((keep_there, start.keep == model::Keep::There));
        }
        let kept = start.keep;
        let own = model::has_its_own(&start, &sources);
        let links = file_links_offered(&gettext("As its source or Preferences say"));
        let ask = Ask {
            heading: if original.is_some() { gettext("Edit Connection") } else { gettext("Save a Connection") },
            body: gettext("Saved connections are listed in every connection pane of this profile."),
            fields: vec![
                (gettext("Name"), start.name),
                // Translators: sh is a command.
                (gettext("Command, run with sh where the pane is"), start.command),
                // Translators: What shows under the connection's name in a
                // list, instead of its command.
                (gettext("Detail under its name, if not its command"), start.detail),
                // Translators: {env}, -e, and {name} are typed as they are.
                (gettext("Each variable in {env}, such as -e {name}"), start.env),
                // Translators: {shell}, {login-shell}, zsh, and bash are typed
                // as they are.
                (gettext("Shells {shell} and {login-shell} try, such as zsh bash"), start.shells),
                // Translators: Before a command, which runs sh on the other
                // machine. sh is a command too, and is what reads.
                (gettext("Runs sh there with, reading what to run from its input"), start.remote_sh),
                // Translators: Before a command, which browser panes connect
                // through. {port} is typed as it is.
                (gettext("Browses through, a SOCKS proxy it keeps on 127.0.0.1:{port}"), start.tunnel),
                // Translators: Before a command, which has a socket there
                // reachable at one here. {remote} and {local} are typed as
                // they are.
                (gettext("Forwards a socket with, {remote} there to {local} here"), start.forward),
                (gettext("Options for waypipe, for programs run there, such as -c zstd"), start.waypipe),
            ],
            // Translators: sh and waypipe are programs.
            folded: Some((6, gettext("Variables, shells, remote sh, browsing, forwarding, and waypipe"), own)),
            switches,
            choices: vec![(FILE_LINKS_TITLE.get(), links, file_links_index(start.file_links))],
            color: Some((gettext("Color of its panes' headers while they run it"), start.color)),
            remove: original.is_some().then_some(gettext("Delete")),
            keep: gettext("Save"),
        };
        let weak = Rc::downgrade(self);
        let listed = self.listed();
        picker::ask(&leaf, ask, move |answer| {
            let Some(pane) = weak.upgrade() else { return };
            let edited = match answer {
                Answer::Keep(fields, switches, choices, color) => {
                    let mut fields = fields.into_iter();
                    let mut field = || fields.next().unwrap_or_default();
                    Some(model::Connection {
                        name: field(),
                        command: field(),
                        detail: field(),
                        env: field(),
                        shells: field(),
                        remote_sh: field(),
                        tunnel: field(),
                        forward: field(),
                        waypipe: field(),
                        sound: switches.first().copied().unwrap_or_default(),
                        keep: match switches.get(1) {
                            Some(true) => model::Keep::There,
                            Some(false) => model::Keep::Here,
                            None => kept,
                        },
                        color: color.unwrap_or_default(),
                        file_links: file_links_at(choices.first().copied().unwrap_or_default()),
                    })
                }
                Answer::Remove => None,
            };
            pane.save_connection(original.as_ref(), &listed, edited);
        });
    }

    /// The saved connections as they're listed now.
    fn listed(&self) -> Vec<model::Connection> {
        self.offered.file.borrow().connections.clone()
    }

    /// Saves `edited` in place of `original`, or as a new connection
    /// without one; `None` deletes `original`. It was one of `listed` when
    /// the person set out to. The file is read again first, in case it was
    /// changed since, and the profile's other panes list what's in it now.
    fn save_connection(
        self: &Rc<Self>,
        original: Option<&model::Connection>,
        listed: &[model::Connection],
        edited: Option<model::Connection>,
    ) {
        let mut file = match model::File::load(&self.env.profile) {
            Ok(file) => file,
            Err(e) => return (self.env.toast)(&unchangeable(&e)),
        };
        let pick = edited.as_ref().map(|e| Item::saved(e).command);
        put(&mut file.connections, original, listed, edited);
        if let Err(e) = file.save(&self.env.profile) {
            return (self.env.toast)(&gettext!("Couldn't save the connections: {error}", error = format!("{e:#}")));
        }
        let panes: Vec<Rc<Pane>> = PANES.with(|p| p.borrow().iter().filter_map(|p| p.upgrade()).collect());
        for pane in panes.iter().filter(|p| p.env.profile == self.env.profile && !Rc::ptr_eq(p, self)) {
            *pane.offered.file.borrow_mut() = file.clone();
            pane.fill(None);
        }
        *self.offered.file.borrow_mut() = file;
        self.banner.set_revealed(false);
        if pick.is_some() {
            self.list.entry.set_text("");
        }
        self.fill(pick.as_deref());
        self.list.entry.grab_focus();
    }

    /// Shift+Delete: asks to delete the saved connection at `index`, or
    /// forgets that one there was used lately.
    fn remove(self: &Rc<Self>, index: Option<usize>) {
        let Some(picker::Row::Item(offer)) = index.and_then(|i| self.list.row(i)) else { return };
        match offer.origin {
            Origin::Recent => {
                let mut recents = Recents::load(&self.env.profile);
                recents.forget(self.env.workspace.as_deref(), &offer.item.command);
                if let Err(e) = recents.save(&self.env.profile) {
                    (self.env.toast)(&gettext!("Couldn't forget it: {error}", error = format!("{e:#}")));
                }
                *self.offered.recents.borrow_mut() = recents;
                self.fill(None);
            }
            Origin::Saved => {
                let saved = self.offered.file.borrow().saved_as(&offer.item).cloned();
                let (Some(saved), Some(leaf)) = (saved, self.leaf.upgrade()) else { return };
                let weak = Rc::downgrade(self);
                let listed = self.listed();
                let heading = said!("Delete {name}?", name = saved.name);
                picker::confirm(
                    &leaf,
                    heading,
                    // Translators: It is the saved connection, which is taken
                    // out of the panes' lists.
                    said!("It goes from every connection pane of this profile."),
                    said!("Delete"),
                    move || {
                        if let Some(pane) = weak.upgrade() {
                            pane.save_connection(Some(&saved), &listed, None);
                        }
                    },
                );
            }
            Origin::Listed => {}
        }
    }

    /// The profile's sources, to turn on and off, change, order, copy, add
    /// and remove, each with a preview of what it lists where the pane is.
    /// Changes are saved as the dialog closes.
    fn sources_dialog(self: &Rc<Self>) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        let here = Here {
            profile: self.env.profile.clone(),
            place: self.place(),
            env: self.env.terminal.default_env(),
            // Translators: It is the command typed.
            runs: gettext("Runs it where the pane is"),
            toast: self.env.toast.clone(),
        };
        open_sources(leaf.upcast_ref(), here);
    }
}

/// What the Sources dialog works with: the profile whose sources it
/// changes, where it previews them, with the variables their commands pass
/// on, what it says of that, and where it tells of trouble.
struct Here {
    profile: String,
    place: Place,
    env: Vec<String>,
    runs: String,
    toast: Rc<dyn Fn(&str)>,
}

/// Why the profile's connections can't be changed, when reading
/// connections.toml failed with `e`: a mistake in it to fix first, or a
/// newer Insulr wrote it.
fn unchangeable(e: &anyhow::Error) -> String {
    match e.is::<insulr_core::formats::Newer>() {
        true => format!("{e:#}"),
        // Translators: connections.toml is a file.
        false => gettext!("Fix connections.toml first: {error}", error = format!("{e:#}")),
    }
}

/// The sources of `profile` on `page`, a page of Preferences, to change
/// there as in their dialog (see `open_sources`). Gives what saves the
/// changes, for when Preferences close.
pub fn sources_on(page: &adw::PreferencesPage, profile: &str, toast: Rc<dyn Fn(&str)>) -> Rc<dyn Fn()> {
    let here = Here {
        profile: profile.to_string(),
        place: Place::default(),
        env: Vec::new(),
        // Translators: It is the command typed.
        runs: gettext("Runs it on this computer, in your home directory"),
        toast,
    };
    let file = match model::File::load(&here.profile) {
        Ok(file) => file,
        Err(e) => {
            let said = unchangeable(&e);
            page.add(&adw::PreferencesGroup::builder().description(glib::markup_escape_text(&said)).build());
            return Rc::new(|| {});
        }
    };
    let editor = SourcesEditor::new(here, file.sources());
    let add = gtk::Button::builder()
        .child(&adw::ButtonContent::builder().icon_name("list-add-symbolic").label(gettext("Add")).build())
        .css_classes(["flat"])
        .build();
    editor.group.set_header_suffix(Some(&add));
    let weak = Rc::downgrade(&editor);
    add.connect_clicked(move |_| {
        if let Some(editor) = weak.upgrade() {
            editor.add();
        }
    });
    page.add(&editor.group);
    editor.fill(None);
    Rc::new(move || editor.save())
}

/// The profile's sources, to turn on and off, change, order, copy, add and
/// remove, each with a preview of what it lists. Changes are saved as the
/// dialog closes, and the profile's connection panes list them again.
fn open_sources(parent: &gtk::Widget, here: Here) {
    let file = match model::File::load(&here.profile) {
        Ok(file) => file,
        Err(e) => return (here.toast)(&unchangeable(&e)),
    };
    let editor = SourcesEditor::new(here, file.sources());
    let header = adw::HeaderBar::new();
    let add = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text(gettext("Add a source")).build();
    header.pack_start(&add);
    let page = adw::PreferencesPage::new();
    page.add(&editor.intro);
    page.add(&editor.group);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&page));
    let dialog = adw::Dialog::builder().content_width(680).content_height(760).child(&toolbar).build();
    asking::titled(&dialog, said!("Connection Sources"));
    let weak = Rc::downgrade(&editor);
    add.connect_clicked(move |_| {
        if let Some(editor) = weak.upgrade() {
            editor.add();
        }
    });
    editor.fill(None);
    dialog.connect_closed(move |_| editor.save());
    dialog.present(Some(parent));
}

/// What a connection's or a source's row for its file links is called.
const FILE_LINKS_TITLE: Text = gettext_noop("File links, for paths in its output");

/// What that row offers: `unset`, for leaving it to what's above it,
/// then each choice.
fn file_links_offered(unset: &str) -> gtk::StringList {
    std::iter::once(unset.to_string()).chain(<model::FileLinks as crate::settings::Choice>::labels()).collect()
}

/// Where `links` is in what that row offers.
fn file_links_index(links: Option<model::FileLinks>) -> usize {
    links.and_then(|links| model::FileLinks::ALL.iter().position(|l| *l == links)).map_or(0, |at| at + 1)
}

/// What's at `index` in what that row offers.
fn file_links_at(index: usize) -> Option<model::FileLinks> {
    index.checked_sub(1).and_then(|at| model::FileLinks::ALL.get(at).copied())
}

/// A dialog's list of connections to choose one from (see `choose`).
struct Chooser {
    /// `None` for this computer.
    workspace: Option<String>,
    list: Rc<List<Offer>>,
    offered: Rc<Offered>,
    dialog: glib::WeakRef<adw::Dialog>,
    on_pick: Box<dyn Fn(Launch)>,
}

/// Opens a dialog over `parent`'s window to choose a connection from, for
/// something other than a pane to keep: those used lately where `place`
/// is, those saved in `profile`, and those its sources list there, found
/// by typing as in a connection pane, or a command typed out. `on_pick`
/// gets the one chosen.
pub fn choose(
    parent: &impl IsA<gtk::Widget>,
    title: &str,
    profile: &str,
    place: Place,
    on_pick: impl Fn(Launch) + 'static,
) {
    let list = List::new(
        &gettext("Find a connection, or type a command to run"),
        |row, searching| {
            line(row, searching, |command| gettext!("Use “{command}”", command), &gettext("A command of your own"))
        },
        |_, _| None,
    );
    let banner = adw::Banner::builder().use_markup(false).build();
    let keys = picker::key_hints(CHOOSER_KEYS);
    let hints = gtk::Label::builder()
        .label(gettext("Saving connections and changing their sources happen in a connection pane."))
        .wrap(true)
        .xalign(0.0)
        .css_classes(["caption", "dim-label"])
        .build();
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    column.append(&list.widget);
    column.append(&keys);
    column.append(&hints);
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["picker"]).build();
    body.append(&column);
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.add_top_bar(&banner);
    view.set_content(Some(&body));
    let dialog = adw::Dialog::builder().title(title).content_width(620).content_height(560).child(&view).build();
    let chooser = Rc::new(Chooser {
        workspace: place.workspace.clone(),
        list,
        offered: Rc::default(),
        dialog: dialog.downgrade(),
        on_pick: Box::new(on_pick),
    });
    let weak = Rc::downgrade(&chooser);
    let fill = move || {
        if let Some(chooser) = weak.upgrade() {
            chooser.fill();
        }
    };
    chooser.list.on_changed(fill.clone());
    let weak = Rc::downgrade(&chooser);
    chooser.list.on_chosen(move |index| {
        if let Some(chooser) = weak.upgrade() {
            chooser.choose(index);
        }
    });
    // Escape clears what's typed, then closes the dialog.
    let weak = dialog.downgrade();
    chooser.list.on_escape(move || {
        if let Some(dialog) = weak.upgrade() {
            dialog.close();
        }
    });
    if let Err(e) = chooser.offered.refresh(profile, &place, fill) {
        banner.set_title(&e);
        banner.set_revealed(true);
    }
    chooser.fill();
    // The dialog owns the chooser; everything else holds weak references.
    keep(&dialog, "insulr-connection-chooser", chooser.clone());
    dialog.present(Some(parent));
    chooser.list.entry.grab_focus();
}

impl Chooser {
    /// Fills the list for what's typed, keeping the connection picked by
    /// hand picked, else picking the best match.
    fn fill(&self) {
        let query = self.list.query();
        let workspace = self.workspace.as_deref();
        let rows =
            if query.is_empty() { self.offered.grouped(workspace) } else { self.offered.found(workspace, &query) };
        self.list.show(rows, self.list.kept().as_deref());
    }

    /// Chooses the connection at `index`, or what's typed there.
    fn choose(&self, index: Option<usize>) {
        let launch = match index.and_then(|i| self.list.row(i)) {
            Some(picker::Row::Item(offer)) => offer.item.launch(),
            Some(picker::Row::Typed(command)) => Launch::typed(&command),
            _ => return,
        };
        if let Some(dialog) = self.dialog.upgrade() {
            dialog.close();
        }
        (self.on_pick)(launch);
    }
}

/// A connection to save as `item` lists it.
/// The icon of a connection's row.
fn item_icon(item: &Item, origin: Origin) -> &str {
    match (item.icon.as_str(), origin) {
        ("", Origin::Saved) => "starred-symbolic",
        ("", _) => "utilities-terminal-symbolic",
        (icon, _) => icon,
    }
}

/// How a row to pick shows: a connection with its icon, name and detail,
/// and while something's typed, the group it's in; the command typed as
/// `does` says what picking it does, with `typed` under it.
fn line(row: &Row, searching: bool, does: impl Fn(&str) -> String, typed: &str) -> Line {
    match row {
        picker::Row::Item(offer) => Line {
            status: match offer.kept_on() {
                // Translators: Beside a connection whose shell carries on
                // when the connection drops.
                Some(_) if offer.item.status.is_empty() => gettext("Keeps running"),
                _ => shown_name(&offer.item.status),
            },
            group: if searching { offer.group.clone() } else { String::new() },
            mark: offer.kept_on().map(|host| (KEPT_ICON.to_string(), kept_on(host))),
            ..Line::new(item_icon(&offer.item, offer.origin), &offer.item.name, &shown_name(&offer.item.detail))
        },
        picker::Row::Typed(command) => Line::new("system-run-symbolic", &does(command), typed),
        picker::Row::Heading(text) | picker::Row::Note(text) => Line::new("", text, ""),
    }
}

/// What says that a connection's shell is kept on `host`, and what that
/// does for it.
pub fn kept_on(host: &str) -> String {
    // Translators: Its is the connection's.
    gettext!("Its shell runs on {host}, and keeps running when the connection drops", host)
}

/// The menu of the row at `index`, which is `row`: a saved connection's
/// edits and deletes it, and any other's saves it. One that reaches a
/// machine a source names keeps its shell there, or stops.
fn row_menu(row: &Row, index: usize) -> Option<gio::Menu> {
    let origin = match row {
        picker::Row::Item(offer) => Some(offer.origin),
        picker::Row::Typed(_) => None,
        _ => return None,
    };
    let keep = if origin == Some(Origin::Saved) { gettext("Edit…") } else { gettext("Save as a Connection…") };
    let mut kept = vec![
        picker::menu_item(&gettext("Run an Application There"), "programs", index, None),
        picker::menu_item(&keep, "keep", index, Some("<Control>e")),
    ];
    if let picker::Row::Item(offer) = row
        && let Some(host) = &offer.host
    {
        // A menu's label takes _ for the key that picks it.
        let host = host.replace('_', "__");
        let label = match offer.kept_on() {
            Some(_) => gettext!("Stop Keeping Its Shell on {host}", host),
            None => gettext!("Keep Its Shell Running on {host}", host),
        };
        kept.insert(1, picker::menu_item(&label, "keep-there", index, None));
    }
    // Only where several can be picked together, and not what's typed.
    if origin.is_some() {
        let mark = picker::menu_item(&gettext("Mark, to Open With Others"), "mark", index, Some("Tab"));
        mark.set_attribute_value("hidden-when", Some(&"action-missing".to_variant()));
        kept.insert(1, mark);
    }
    match origin {
        Some(Origin::Saved) => {
            kept.push(picker::menu_item(&gettext("Delete…"), "remove", index, Some("<Shift>Delete")))
        }
        Some(Origin::Recent) => {
            kept.push(picker::menu_item(&gettext("Remove from Recent"), "remove", index, Some("<Shift>Delete")));
        }
        _ => {}
    }
    let runs = picker::Runs {
        here: pgettext("an action", "Connect"),
        new_tab: gettext("Connect in a New Tab"),
        right: gettext("Connect to the Right"),
        below: gettext("Connect Below"),
    };
    Some(picker::row_menu(&runs, index, &kept))
}

/// The Connection Sources dialog's state: the sources as they'll be
/// saved, and a row for each whose settings are folded away until opened.
struct SourcesEditor {
    here: Here,
    /// The sources as they were when it opened.
    opened: Vec<Source>,
    sources: RefCell<Vec<Source>>,
    /// Whether each source's settings show, in the same order.
    open: RefCell<Vec<bool>>,
    changed: Cell<bool>,
    /// What sources are, over the group that lists them.
    intro: adw::PreferencesGroup,
    group: adw::PreferencesGroup,
    rows: RefCell<Vec<SourceRow>>,
}

/// A source's row, and the parts of it that take the focus back once the
/// rows are made again.
struct SourceRow {
    row: adw::ExpanderRow,
    up: gtk::Button,
    down: gtk::Button,
    title: adw::EntryRow,
}

/// What has the focus once the rows are made again: a row's own, its
/// buttons that move it, or its title.
#[derive(Debug, Clone, Copy)]
enum Focus {
    Row(usize),
    Up(usize),
    Down(usize),
    Title(usize),
}

impl SourcesEditor {
    fn new(here: Here, sources: Vec<Source>) -> Rc<SourcesEditor> {
        let path = model::File::path(&here.profile);
        let text = [
            gettext(
                // Translators: The tabs are tab characters. {1}, {2..}, {},
                // and {r1} are typed as they are.
                "A source is a command. Each line it prints is a connection, its fields separated by tabs, or by \
                 spaces when a line has no tabs. In the name, detail, status, and command, {1} is a line's first \
                 field, {2..} the second and those after it, and {} the whole line. The command gets each quoted \
                 for the shell, unless written as {r1}.",
            ),
            gettext(
                // Translators: {env}, {name}, -e, docker exec, GH_TOKEN,
                // AcceptEnv, LANG, LC_*, MYTEST, and sshd_config stay as they
                // are.
                "{env} in the command becomes the variable option once for each variable the pane sets, with \
                 {name} for the variable's name: -e {name} gives docker exec -e GH_TOKEN, which passes on the \
                 value from the environment. ssh sends a variable, but the server keeps it only if its sshd_config \
                 accepts it with AcceptEnv. Most accept only LANG and LC_*, and drop the rest without an error, so \
                 a variable called MYTEST needs AcceptEnv MYTEST there.",
            ),
            gettext!(
                // Translators: sh is a command and INSULR_WORKSPACE a
                // variable. {file} is where the sources are kept.
                "Commands run with sh where the pane is: in its workspace, with its default variables, which \
                 INSULR_WORKSPACE names. A source whose command isn't installed there isn't listed. A copy of a \
                 built-in source reads what it reads, such as ~/.ssh/config. They're kept in {file}, with the saved \
                 connections.",
                file = path.display(),
            ),
        ];
        let text = text.join("\n\n");
        let intro = adw::PreferencesGroup::builder().description(glib::markup_escape_text(&text)).build();
        let group = adw::PreferencesGroup::builder().title(gettext("Sources")).build();
        Rc::new(SourcesEditor {
            here,
            open: RefCell::new(vec![false; sources.len()]),
            opened: sources.clone(),
            sources: RefCell::new(sources),
            changed: Cell::new(false),
            intro,
            group,
            rows: RefCell::default(),
        })
    }

    /// Makes a row for each source, then gives `focus` the focus.
    fn fill(self: &Rc<Self>, focus: Option<Focus>) {
        for shown in self.rows.borrow_mut().drain(..) {
            self.group.remove(&shown.row);
        }
        let count = self.sources.borrow().len();
        let rows: Vec<SourceRow> = (0..count).map(|i| self.row(i, count)).collect();
        for shown in &rows {
            self.group.add(&shown.row);
        }
        *self.rows.borrow_mut() = rows;
        let Some(focus) = focus else { return };
        let weak = Rc::downgrade(self);
        // Once the rows are in the dialog.
        glib::idle_add_local_once(move || {
            let Some(editor) = weak.upgrade() else { return };
            let rows = editor.rows.borrow();
            let either = |first: &gtk::Button, second: &gtk::Button| {
                if first.is_sensitive() { first.grab_focus() } else { second.grab_focus() }
            };
            match focus {
                Focus::Row(i) => rows.get(i).map(|r| r.row.grab_focus()),
                Focus::Up(i) => rows.get(i).map(|r| either(&r.up, &r.down)),
                Focus::Down(i) => rows.get(i).map(|r| either(&r.down, &r.up)),
                Focus::Title(i) => rows.get(i).map(|r| r.title.grab_focus()),
            };
        });
    }

    /// Changes the sources and which are open with `f`, and makes the rows
    /// again, giving `focus` the focus.
    fn change(self: &Rc<Self>, focus: Focus, f: impl FnOnce(&mut Vec<Source>, &mut Vec<bool>)) {
        f(&mut self.sources.borrow_mut(), &mut self.open.borrow_mut());
        self.changed.set(true);
        // Not while the button that asked for it handles its click.
        let editor = self.clone();
        glib::idle_add_local_once(move || editor.fill(Some(focus)));
    }

    /// Adds a source of your own at the end, open on its title.
    fn add(self: &Rc<Self>) {
        let at = self.sources.borrow().len();
        self.change(Focus::Title(at), |sources, open| {
            sources.push(Source {
                title: gettext("New source"),
                name: "{1}".into(),
                icon: "utilities-terminal-symbolic".into(),
                ..Source::default()
            });
            open.push(true);
        });
    }

    /// The row for the source at `i`, of `count`: its title, the buttons
    /// that move and copy it, and its switch, over its settings.
    fn row(self: &Rc<Self>, i: usize, count: usize) -> SourceRow {
        let source = self.sources.borrow()[i].clone();
        let base = model::built_in().into_iter().find(|s| s.builtin == source.builtin);
        let subtitle = match &base {
            Some(base) if base.title == source.title => gettext("Built in"),
            // Translators: {title} is a source of connections.
            Some(base) => gettext!("Built in: {title}", title = shown_name(&base.title)),
            None if source.list.trim().is_empty() => gettext("Lists nothing yet"),
            None => source.list.clone(),
        };
        let row = adw::ExpanderRow::builder()
            .title(shown_name(&source.title))
            .subtitle(&subtitle)
            .subtitle_lines(1)
            .use_markup(false)
            .expanded(self.open.borrow()[i])
            .build();
        let button = |icon: &str, tip: &str, sensitive: bool| {
            gtk::Button::builder()
                .icon_name(icon)
                .tooltip_text(tip)
                .sensitive(sensitive)
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build()
        };
        let up = button("go-up-symbolic", &gettext("Move up"), i > 0);
        let down = button("go-down-symbolic", &gettext("Move down"), i + 1 < count);
        let copy = button("edit-copy-symbolic", &gettext("Copy it, to change the copy"), true);
        let enabled = gtk::Switch::builder()
            .active(source.enabled)
            .valign(gtk::Align::Center)
            .tooltip_text(gettext("List its connections"))
            .build();
        let moves = gtk::Box::builder().css_classes(["linked"]).valign(gtk::Align::Center).build();
        moves.append(&up);
        moves.append(&down);
        // Each suffix goes left of those before it: the switch ends up
        // beside the arrow that opens the row.
        for suffix in [enabled.upcast_ref::<gtk::Widget>(), copy.upcast_ref(), moves.upcast_ref()] {
            row.add_suffix(suffix);
        }
        let weak = Rc::downgrade(self);
        up.connect_clicked(move |_| {
            if let Some(editor) = weak.upgrade() {
                editor.change(Focus::Up(i - 1), |sources, open| {
                    sources.swap(i, i - 1);
                    open.swap(i, i - 1);
                });
            }
        });
        let weak = Rc::downgrade(self);
        down.connect_clicked(move |_| {
            if let Some(editor) = weak.upgrade() {
                editor.change(Focus::Down(i + 1), |sources, open| {
                    sources.swap(i, i + 1);
                    open.swap(i, i + 1);
                });
            }
        });
        // A copy of a built-in source keeps its id, and so reads what it
        // reads, with changes of its own.
        let weak = Rc::downgrade(self);
        copy.connect_clicked(move |_| {
            if let Some(editor) = weak.upgrade() {
                editor.change(Focus::Title(i + 1), |sources, open| {
                    let mut copy = sources[i].clone();
                    // Translators: {title} is a source of connections.
                    copy.title = gettext!("Copy of {title}", title = shown_name(&copy.title));
                    sources.insert(i + 1, copy);
                    open.insert(i + 1, true);
                });
            }
        });
        let weak = Rc::downgrade(self);
        enabled.connect_active_notify(move |switch| {
            if let Some(editor) = weak.upgrade() {
                editor.sources.borrow_mut()[i].enabled = switch.is_active();
                editor.changed.set(true);
            }
        });
        let weak = Rc::downgrade(self);
        row.connect_expanded_notify(move |row| {
            if let Some(editor) = weak.upgrade()
                && let Some(open) = editor.open.borrow_mut().get_mut(i)
            {
                *open = row.is_expanded();
            }
        });

        let field = |title: &str, value: &str, set: fn(&mut Source, String)| {
            let entry = adw::EntryRow::builder().title(title).text(value).use_markup(false).build();
            let weak = Rc::downgrade(self);
            let shown = row.downgrade();
            entry.connect_changed(move |entry| {
                let Some(editor) = weak.upgrade() else { return };
                let mut sources = editor.sources.borrow_mut();
                set(&mut sources[i], entry.text().to_string());
                editor.changed.set(true);
                if let Some(row) = shown.upgrade() {
                    row.set_title(&shown_name(&sources[i].title));
                }
            });
            row.add_row(&entry);
            entry
        };
        let title = field(&pgettext("a source of connections", "Title"), &shown_name(&source.title), |s, v| {
            s.title = kept_name(v)
        });
        let list_title = match source.builtin.as_str() {
            // Translators: Before a command.
            model::SSH => gettext("Lists connections with (empty for the hosts in ~/.ssh/config)"),
            model::SBX => gettext("Lists connections with (JSON as sbx ls --json prints it, or lines)"),
            _ => gettext("Lists connections with"),
        };
        field(&list_title, &source.list, |s, v| s.list = v);
        field(&gettext("Name"), &source.name, |s, v| s.name = v);
        field(&pgettext("a connection", "Detail"), &source.detail, |s, v| s.detail = v);
        // Translators: A text that shows at the end of the connection's row in
        // a list.
        field(&gettext("Status, at the end of its row"), &source.status, |s, v| s.status = v);
        // Translators: Before a command.
        field(&gettext("Connects with"), &source.command, |s, v| s.command = v);
        // Translators: {env} is typed as it is.
        field(&gettext("Variable option, for {env}"), &source.env, |s, v| s.env = v);
        // Translators: Before a command, which runs sh on the other machine.
        // sh is a command too, and is what reads.
        field(&gettext("Runs sh there with (it reads what to run from its input)"), &source.remote_sh, |s, v| {
            s.remote_sh = v
        });
        // Translators: Before a command, which browser panes connect through.
        // {port} is typed as it is.
        field(&gettext("Browses through (a SOCKS proxy it keeps on 127.0.0.1:{port})"), &source.tunnel, |s, v| {
            s.tunnel = v
        });
        {
            let forward =
                // Translators: Before a command, which has a socket there
                // reachable at one here. {remote} and {local} are typed as
                // they are.
                field(&gettext("Forwards a socket with ({remote} there to {local} here)"), &source.forward, |s, v| {
                    s.forward = v
                });
            forward.set_tooltip_text(Some(&gettext(
                // Translators: python3 and perl are programs.
                "For the windows of programs an application pane runs there. Empty, they go through the command \
                 that runs sh there, which takes python3 or perl there.",
            )));
            field(
                &gettext("Options for waypipe, for programs run there (such as -c zstd)"),
                &source.waypipe,
                |s, v| s.waypipe = v,
            );
            let sound = adw::SwitchRow::builder()
                .title(gettext("Programs run there play their sound here"))
                .active(source.sound)
                .build();
            sound.set_tooltip_text(Some(&gettext(
                // Translators: They are the programs run on another machine,
                // whose sound plays here.
                "They reach this computer's sound server for that, so they can record from it too",
            )));
            let weak = Rc::downgrade(self);
            sound.connect_active_notify(move |sound| {
                let Some(editor) = weak.upgrade() else { return };
                editor.sources.borrow_mut()[i].sound = sound.is_active();
                editor.changed.set(true);
            });
            row.add_row(&sound);
        }
        {
            let links = adw::ComboRow::builder()
                .title(FILE_LINKS_TITLE.get())
                .model(&file_links_offered(&gettext("As in Preferences")))
                .selected(file_links_index(source.file_links) as u32)
                .build();
            crate::longer::whole_choices(&links);
            links.set_tooltip_text(Some(&gettext(
                "What a Ctrl+click on a file's path does in the panes of its connections",
            )));
            let weak = Rc::downgrade(self);
            links.connect_selected_notify(move |links| {
                let Some(editor) = weak.upgrade() else { return };
                editor.sources.borrow_mut()[i].file_links = file_links_at(links.selected() as usize);
                editor.changed.set(true);
            });
            row.add_row(&links);
        }
        let timeout = match source.list_timeout_seconds {
            0 => String::new(),
            seconds => seconds.to_string(),
        };
        field(&gettext("Seconds its list may take (15 when empty)"), &timeout, |s, v| {
            s.list_timeout_seconds = v.trim().parse().unwrap_or(0)
        });
        {
            let shells =
                // Translators: {shell} and {login-shell} are typed as they
                // are.
                field(&gettext("Shells {shell} and {login-shell} try, the first there is"), &source.shells, |s, v| {
                    s.shells = v
                });
            shells.set_tooltip_text(Some(&gettext!(
                // Translators: login stays as it is. {shells} are the shells
                // it tries with none given.
                "Separated by spaces; login is the account's own shell there. Empty for {shells}",
                shells = model::DEFAULT_SHELLS
            )));
        }
        self.add_preview(&row, i);

        // A built-in source goes back to how it's built; one of your own,
        // or another copy of a built-in one, goes.
        let id = source.builtin.clone();
        let others = self.sources.borrow().iter().enumerate().any(|(j, s)| j != i && !id.is_empty() && s.builtin == id);
        if let Some(base) = base {
            let reset = adw::ButtonRow::builder().title(gettext("Reset to Built In")).build();
            let weak = Rc::downgrade(self);
            reset.connect_activated(move |_| {
                if let Some(editor) = weak.upgrade() {
                    let base = base.clone();
                    editor.change(Focus::Row(i), move |sources, _| sources[i] = base);
                }
            });
            row.add_row(&reset);
        }
        if id.is_empty() || others {
            let delete = adw::ButtonRow::builder().title(gettext("Delete")).css_classes(["destructive-action"]).build();
            let weak = Rc::downgrade(self);
            delete.connect_activated(move |_| {
                if let Some(editor) = weak.upgrade() {
                    let next = i.min(count.saturating_sub(2));
                    editor.change(Focus::Row(next), |sources, open| {
                        sources.remove(i);
                        open.remove(i);
                    });
                }
            });
            row.add_row(&delete);
        }
        SourceRow { row, up, down, title }
    }

    /// A row with a button that runs the source at `i` where the pane is,
    /// and shows what it lists under it.
    fn add_preview(self: &Rc<Self>, row: &adw::ExpanderRow, i: usize) {
        let preview = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .selectable(true)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .css_classes(["caption", "monospace"])
            .build();
        let shown =
            gtk::ListBoxRow::builder().child(&preview).activatable(false).focusable(false).visible(false).build();
        let show = gtk::Button::builder().label(pgettext("an action", "Preview")).valign(gtk::Align::Center).build();
        let action = adw::ActionRow::builder().title(gettext("What it lists here")).subtitle(&self.here.runs).build();
        action.add_suffix(&show);
        row.add_row(&action);
        row.add_row(&shown);
        let weak = Rc::downgrade(self);
        show.connect_clicked(move |button| {
            let Some(editor) = weak.upgrade() else { return };
            let source = editor.sources.borrow()[i].clone();
            button.set_sensitive(false);
            shown.set_visible(true);
            preview.set_label(&gettext("Listing…"));
            let (send, receive) = async_channel::bounded(1);
            let (place, ctl) = (editor.here.place.clone(), terminal::insulr_path());
            let env = editor.here.env.clone();
            std::thread::spawn(move || {
                let _ = send.send_blocking(model::list(&source, &place, &ctl, source.list_timeout()));
            });
            let (button, preview) = (button.downgrade(), preview.downgrade());
            glib::spawn_future_local(async move {
                let Ok(listing) = receive.recv().await else { return };
                if let Some(button) = button.upgrade() {
                    button.set_sensitive(true);
                }
                if let Some(preview) = preview.upgrade() {
                    preview.set_label(&described(&listing, &env));
                }
            });
        });
    }

    /// Saves the sources, when they've changed, and lists them again. The
    /// file is read again first, in case it was changed since.
    fn save(&self) {
        if !self.changed.get() {
            return;
        }
        let here = &self.here;
        let mut file = match model::File::load(&here.profile) {
            Ok(file) => file,
            Err(e) => return (here.toast)(&unchangeable(&e)),
        };
        file.set_sources(&merged(&self.opened, &self.sources.borrow(), &file.sources()));
        if let Err(e) = file.save(&here.profile) {
            return (here.toast)(&gettext!("Couldn't save the sources: {error}", error = format!("{e:#}")));
        }
        let panes: Vec<Rc<Pane>> = PANES.with(|p| p.borrow().iter().filter_map(|p| p.upgrade()).collect());
        for pane in panes.iter().filter(|p| p.env.profile == here.profile) {
            pane.refresh();
        }
    }
}

/// Puts `edited` in place of `original`, one of `listed`, in `connections`,
/// or after them when it's new or `original` isn't there any more; `None`
/// takes `original` out.
fn put(
    connections: &mut Vec<model::Connection>,
    original: Option<&model::Connection>,
    listed: &[model::Connection],
    edited: Option<model::Connection>,
) {
    let at = original.and_then(|original| place_of(original, listed, connections));
    let edited = edited.map(|mut edited| {
        if edited.name.is_empty() {
            edited.name.clone_from(&edited.command);
        }
        edited
    });
    match (at, edited) {
        (Some(at), Some(edited)) => connections[at] = edited,
        (None, Some(edited)) => connections.push(edited),
        (Some(at), None) => drop(connections.remove(at)),
        (None, None) => {}
    }
}

/// Where `original`, one of `listed`, is in `connections`: as it was or,
/// changed since, as the one with its name that wasn't listed, when no
/// other with that name went or came. One that was listed too is another
/// connection, whatever they share.
fn place_of(
    original: &model::Connection,
    listed: &[model::Connection],
    connections: &[model::Connection],
) -> Option<usize> {
    if let Some(at) = connections.iter().position(|c| c == original) {
        return Some(at);
    }
    let named = |c: &model::Connection| c.name == original.name;
    let gone = listed.iter().filter(|c| named(c) && !connections.contains(c)).count();
    let mut come = connections.iter().enumerate().filter(|(_, c)| named(c) && !listed.contains(c));
    come.next().filter(|_| gone == 1 && come.next().is_none()).map(|(at, _)| at)
}

/// The sources to save, `here` as they were changed from `was` while the
/// file came to have `there`: each one changed, added or deleted here as it
/// is here, and the others as they are there, with those added there.
fn merged(was: &[Source], here: &[Source], there: &[Source]) -> Vec<Source> {
    // Each has a number: its place in `was`, or one after those of its own
    // when it was added.
    let numbered = |now: &[Source], added: usize| -> Vec<usize> {
        matched(was, now).into_iter().enumerate().map(|(at, old)| old.unwrap_or(added + at)).collect()
    };
    let (ours, theirs) = (numbered(here, was.len()), numbered(there, was.len() + here.len()));
    // In their order there, unless it was changed here by more than what
    // was added at the end.
    let in_order = ours.iter().take(was.len()).copied().eq(0..was.len());
    let (first, then) = if in_order { (&theirs, &ours) } else { (&ours, &theirs) };
    let mut order = first.clone();
    order.extend(then.iter().filter(|number| !first.contains(number)));
    let kept = |number: usize| {
        let find = |numbers: &[usize], sources: &[Source]| {
            numbers.iter().position(|n| *n == number).map(|at| sources[at].clone())
        };
        let mine = find(&ours, here);
        if mine.as_ref() != was.get(number) { mine } else { find(&theirs, there) }
    };
    order.into_iter().filter_map(kept).collect()
}

/// Where in `was` each of `now` was, changed or not: the very same one
/// first, else the next one built in with its id, or with its title when
/// it's your own. None for one that was added.
fn matched(was: &[Source], now: &[Source]) -> Vec<Option<usize>> {
    let same_name = |a: &Source, b: &Source| a.builtin == b.builtin && (!a.builtin.is_empty() || a.title == b.title);
    let mut found = vec![None; now.len()];
    for changed in [false, true] {
        for (at, source) in now.iter().enumerate() {
            if found[at].is_none() {
                let same = |old: &Source| if changed { same_name(old, source) } else { old == source };
                found[at] = (0..was.len()).find(|i| same(&was[*i]) && !found.contains(&Some(*i)));
            }
        }
    }
    found
}

/// Why a source left a connection out.
fn why_left_out(LeftOut { name, value }: &LeftOut) -> String {
    match value == name {
        true => gettext!(
            "{name} is left out: it starts with a dash, so its command would take it for an option",
            name = format!("{name:?}")
        ),
        false => gettext!(
            // Translators: {value} is part of what's known of the connection
            // {name}, and its command would take {value} for an option.
            "{name} is left out: {value} starts with a dash, so its command would take it for an option",
            name = format!("{name:?}"),
            value = format!("{value:?}")
        ),
    }
}

/// Why a source listed nothing. What its command said of it is as it was.
fn why_unlisted(why: &Unlisted) -> String {
    match why {
        // Translators: It is the command that lists connections.
        Unlisted::Unread(e) => gettext!("Couldn't run it: {error}", error = e),
        // Translators: It is the command that lists connections.
        Unlisted::Slow(seconds) => {
            // Translators: It is a command that lists connections.
            ngettext!("It took longer than {n} second.", "It took longer than {n} seconds.", *seconds as usize)
        }
        // Translators: It is the command that lists connections.
        Unlisted::TooMuch(most) => ngettext!(
            // Translators: It is a command that lists connections.
            "It printed more than {n} MB, which is too much to list.",
            "It printed more than {n} MB, which is too much to list.",
            *most
        ),
        Unlisted::Said(why) => why.clone(),
        // Translators: It is the command that lists connections, and
        // {status} is a number.
        Unlisted::Ended(status) => gettext!("It ended with exit status {status}.", status),
    }
}

/// What a source listed, for its preview, with the commands as they'd run
/// with `env`.
fn described(listing: &Listing, env: &[String]) -> String {
    const PREVIEWED: usize = 6;
    match listing {
        // Translators: What a source of connections listed.
        Listing::Items(items, left_out) if items.is_empty() && left_out.is_empty() => gettext("Nothing."),
        Listing::Items(items, left_out) => {
            let mut lines: Vec<String> = items
                .iter()
                .take(PREVIEWED)
                .map(|i| {
                    let name = if i.detail.is_empty() { i.name.clone() } else { i18n::noted(&i.name, &i.detail) };
                    format!("{name}\n  $ {}", i.launch().command_with(env, Default::default()))
                })
                .collect();
            if items.len() > PREVIEWED {
                // Translators: Under a list of connections, how many it leaves
                // out.
                lines.push(ngettext!("and {n} more", "and {n} more", items.len() - PREVIEWED));
            }
            lines.extend(left_out.iter().take(LEFT_OUT_SHOWN).map(why_left_out));
            lines.join("\n")
        }
        // Translators: Its is a source of connections'.
        Listing::Missing => gettext("Its command isn't installed here."),
        // Translators: It is a source of connections.
        Listing::Failed(why) => gettext!("It listed nothing: {why}", why = why_unlisted(why)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_from_a_newer_insulr_is_no_mistake_to_fix() {
        let path = "/home/me/.config/insulr/connections.toml";
        let newer = insulr_core::formats::Newer { path: path.into(), version: 2, current: 1 };
        assert_eq!(unchangeable(&newer.clone().into()), newer.to_string());
        let mistake = anyhow::anyhow!("{path}, line 2: unknown field `sorces`");
        assert_eq!(unchangeable(&mistake), format!("Fix connections.toml first: {mistake}"));
    }

    #[test]
    fn a_connection_changed_since_is_changed_and_deleted_still() {
        let one = |name: &str, command: &str, detail: &str| model::Connection {
            name: name.into(),
            command: command.into(),
            detail: detail.into(),
            ..Default::default()
        };
        let original = one("db", "ssh db", "");
        let edited = one("db", "ssh -p 22 db", "");
        // Others that share its command or its name.
        let others = [one("db for deploys", "ssh db", ""), one("db", "ssh old", "")];
        let listed = [&[original.clone()][..], &others].concat();
        let after = |file: &[model::Connection], edited: Option<&model::Connection>| {
            let mut file = file.to_vec();
            put(&mut file, Some(&original), &listed, edited.cloned());
            file
        };
        assert_eq!(after(&listed, None), others);
        // What another pane saved in the meantime, with a new detail or
        // command.
        for since in [one("db", "ssh db", "staging"), one("db", "ssh db2", "")] {
            let file = [&[since][..], &others].concat();
            assert_eq!(after(&file, Some(&edited)), [&[edited.clone()][..], &others].concat());
            assert_eq!(after(&file, None), others);
        }
        // Deleted since, it's saved again, and deleted there's nothing to
        // do: the others aren't it. Nor is what could be another, by its
        // name or as another with this one's name changed too.
        let renamed = [&[one("database", "ssh db", "")][..], &others].concat();
        let both = [others[0].clone(), one("db", "ssh new", "")];
        for file in [&others[..], &renamed, &both] {
            assert_eq!(after(file, None), file);
            assert_eq!(after(file, Some(&edited)), [file, std::slice::from_ref(&edited)].concat());
        }
    }

    #[test]
    fn sources_changed_elsewhere_are_kept_as_a_dialog_saves_its_own() {
        let source = |title: &str, list: &str| Source { title: title.into(), list: list.into(), ..Source::default() };
        let builtin = |id: &str, enabled| Source { builtin: id.into(), enabled, ..Source::default() };
        let (a, b, shells) = (source("A", "a"), source("B", "b"), builtin("shells", true));
        let was = [a.clone(), b.clone(), shells.clone()];
        let off = builtin("shells", false);
        // One added, one changed and one deleted there, and one changed here.
        let there = [source("New", "new"), source("A", "a2"), shells.clone()];
        let here = [a.clone(), b.clone(), off.clone()];
        assert_eq!(merged(&was, &here, &there), [source("New", "new"), source("A", "a2"), off.clone()]);
        // Changed in both, it's as it is here, deleted there or not.
        let here = [source("A", "mine"), source("B", "mine"), shells.clone()];
        let kept = merged(&was, &here, &there);
        assert_eq!(kept, [source("New", "new"), source("A", "mine"), shells.clone(), source("B", "mine")]);
        // Deleted, renamed and moved here.
        let here = [shells.clone(), source("C", "a")];
        assert_eq!(merged(&was, &here, &was), here);
        assert_eq!(merged(&was, &here, &there), [shells.clone(), source("C", "a"), source("New", "new")]);
        // Two added here that are called the same, as two just added are,
        // and one of that name added there too.
        let two = [source("New", "1"), source("New", "2"), a.clone()];
        assert_eq!(merged(&was, &two, &was), two);
        let mine = [a.clone(), b.clone(), shells.clone(), source("New", "mine")];
        let theirs = [a.clone(), b.clone(), shells.clone(), source("New", "theirs")];
        assert_eq!(merged(&was, &mine, &theirs), [&theirs[..], &mine[3..]].concat());
        // The first of two called the same deleted here, and the second
        // changed there.
        let was = [source("New", "1"), source("New", "2")];
        let changed = source("New", "2, changed");
        assert_eq!(merged(&was, &was[1..], &[was[0].clone(), changed.clone()]), [changed]);
    }

    #[test]
    fn built_in_names_are_translated() {
        let ours: Vec<&str> = BUILT_IN.iter().map(|own| own.english()).collect();
        for source in model::built_in().iter().filter(|source| source.builtin != model::SBX) {
            assert!(ours.contains(&source.title.as_str()), "{}", source.title);
        }
        let shells = model::built_in().into_iter().find(|source| source.builtin == model::SHELLS).unwrap();
        assert!(shells.list.contains(ours.last().unwrap()), "{}", shells.list);
        for text in ours.into_iter().chain(["Mine"]) {
            assert_eq!(kept_name(shown_name(text)), text);
        }
    }

    #[test]
    fn a_connection_is_found_by_its_name_whatever_else_has_its_command() {
        let launch = |name: &str, command: &str, source: &str| Launch {
            name: name.into(),
            command: command.into(),
            source: source.into(),
            ..Launch::default()
        };
        // Saved, then used lately, as `named` puts them.
        let known = vec![
            launch("build", "ssh -t box", "saved"),
            launch("tests", "ssh -t box", "saved"),
            launch("ssh -t other", "ssh -t third", "saved"),
            launch("tests", "ssh -t old", "recent"),
            launch("other", "ssh -t other", "recent"),
        ];
        let found = |name: &str| find_named(known.clone(), name).map(|l| (l.command, l.source));
        let is = |command: &str, source: &str| Some((command.to_string(), source.to_string()));
        assert_eq!(found("tests"), is("ssh -t box", "saved"));
        assert_eq!(found("other"), is("ssh -t other", "recent"));
        // By its command, when nothing is called that.
        assert_eq!(found("ssh -t box"), is("ssh -t box", "saved"));
        assert_eq!(found("ssh -t other"), is("ssh -t third", "saved"));
        assert_eq!(found("none"), None);
    }
}
