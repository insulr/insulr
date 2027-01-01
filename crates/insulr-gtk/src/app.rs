//! Application panes: any Wayland program, Firefox in particular, shown in
//! the pane by an `AppView`, the widget in `insulr-compositor` that shows a
//! Wayland compositor of its own. The pane opens on a launcher, which lists
//! programs to run (see `programs`); the program's windows replace it while
//! it runs.
//!
//! In a workspace the program runs through `insulr workspace shell`, so it gets
//! the workspace's variables and source directory. In the host view it runs
//! on this computer, as browser panes do. Either way it's in a scope of its
//! own in the user's service manager (see `scope_of`). Firefox
//! and Chromium get a profile of their own per
//! workspace or per Insulr profile, or their default one (see
//! `with_profile`), and run one instance per profile: a pane asking for a
//! profile already open in a pane gets a new window of that instance, shown
//! by the same compositor (see `Instance`). VS Code, VSCodium and Zed get a
//! data folder the same way, and share an instance per data folder the same
//! way. When the preferences pick one of them as the browser, browser panes
//! are application panes running it, and when they pick Ghostty, Kitty or
//! Alacritty as the terminal, so are terminal panes. Editor panes that don't
//! run in the built-in terminal are application panes too (see `editor`).
//! A profile's Kitty panes share one Kitty, and its Ghostty panes one
//! Ghostty, each showing a window of it (see `Shared`); other terminals
//! run one instance per pane. Shells in a
//! pane's terminals are found in `/proc`, for asking before the pane closes
//! and for where panes split from it start. A connection pane runs its
//! connection in such a terminal too, without a launcher, in a pane it made
//! itself (see `start_terminal`).
//!
//! A pane can also show a program it didn't start: one a terminal started,
//! which found Insulr by itself (see `ambient` and `adopted`). Its pane
//! opens when its first window does and closes with its last.
//!
//! In a profile that keeps its panes as Insulr closes, a program runs under
//! a keeper, a process of its own that keeps it and its windows once no
//! pane shows them, as when Insulr closes or crashes (see
//! `Compositor::kept`). Its record says what the pane was (see `KeptApp`),
//! and the next Insulr shows its windows again with `restore`, where the
//! windows insulrd keeps have the pane (see `kept_view`), else in a tab of
//! its own. One Insulr shows a keeper's programs at a time. The shared
//! Kitty and Ghostty, terminals that show shells insulrd keeps, terminals
//! run for connection panes and programs that connected by themselves stay
//! in Insulr's process.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use insulr_compositor::{AppView, Compositor, FileMap, Mapped, Unattached};
use insulr_core::agents::disarmed;
use insulr_core::api::Status;
use insulr_core::connections::shell_quote;
use insulr_core::{apps, paths, remote, signals};
use serde::{Deserialize, Serialize};

use crate::connection::{self, Launch};
use crate::data::Key;
use crate::editor;
use crate::ghostty_bus::Relay;
use crate::i18n::{self, Said, Text, gettext, gettext_noop, pgettext, pgettext_noop};
use crate::panes::{self, Command, Direction, Host, Kind};
use crate::picker::Elsewhere;
use crate::programs::{Far, Picker};
use crate::settings::{AppProfile, Bell, Browser, Editor, Launcher, Settings, Terminal};
use crate::typing::{self, Sharing};
use crate::{history, notify, usage};

/// How long a program has to close its windows before it is stopped,
/// unless its profile's Preferences say otherwise.
const GRACE: Duration = Duration::from_secs(5);
/// How long a pane made out of sight, as in a tab that isn't shown, waits
/// to be shown before the windows waiting for it are sized by guess.
const UNSEEN: Duration = Duration::from_millis(400);
/// What a window is sized for out of sight, with no pane to go by.
pub const UNSEEN_SIZE: (i32, i32) = (1024, 768);
/// How long a program's new window stays open before it gets a pane of its
/// own, so a splash screen doesn't flash one (see `stack_new_windows`).
const STACK_AFTER: Duration = Duration::from_millis(500);
/// How new a window has to be, when a pane first shows it, to count as
/// one its program just opened rather than one moved here.
const NEW_WINDOW: Duration = Duration::from_secs(3);
/// How long a program that connected by itself has to open another window
/// once its last has closed, before its pane closes: a splash screen can
/// close before the window it gives way to opens.
const ADOPTED_SETTLE: Duration = Duration::from_millis(300);
const PANE_KEY: Key<Rc<Pane>> = Key::new("insulr-app-pane");
/// What's said of a pane whose program asks for attention.
const ATTENTION: Text = gettext_noop("Asks for attention");
/// How many connections the launcher's menu of where programs run offers
/// before the rest, which its last item finds.
const PLACES_SHOWN: usize = 8;
/// The keys an application pane's launcher takes, as its hints show
/// them.
pub const LAUNCHER_KEYS: &[(&str, Text)] = &[
    // Translators: After the key Enter, which runs the program picked.
    ("Return", pgettext_noop("a key", "runs")),
    // Translators: After the keys Ctrl+E, which pin the program picked or edit
    // its pin.
    ("<Control>e", pgettext_noop("a key", "pins or edits")),
    // Translators: After the keys Shift+Delete, which take what's picked out
    // of the list.
    ("<Shift>Delete", pgettext_noop("a key", "removes")),
    // Translators: After the Menu key, which opens a menu of what else can be
    // done.
    ("Menu", pgettext_noop("a key", "for more")),
];
/// Stands in a command's words for where Insulr keeps a program's profiles
/// on another machine, which only a shell there can say (see `line_there`).
const THERE_DATA: &str = "\u{e000}insulr-apps";

#[derive(Clone)]
pub struct Env {
    /// `None` for the host view.
    pub workspace: Option<String>,
    /// The Insulr profile the pane belongs to.
    pub profile: String,
    pub host: Host,
    pub status: Rc<RefCell<Status>>,
    pub settings: Rc<RefCell<Settings>>,
    /// Opens an application pane running a command, given the pane it was
    /// picked in: in a new tab, or beside that pane.
    pub open: Rc<Open>,
    /// Marks a pane out of sight, as `terminal::Env::on_output` does.
    pub on_output: Rc<dyn Fn(&gtk::Widget)>,
    pub toast: Rc<dyn Fn(&str)>,
}

/// Opens an application pane running a command, given the pane it was
/// picked in.
pub type Open = dyn Fn(&gtk::Widget, &str, Elsewhere);

impl Env {
    /// Where a program picked runs: on the machine `there` reaches, else
    /// where the pane is.
    fn where_text(&self, there: Option<&Launch>) -> String {
        match (there, workspace_here(self.workspace.as_deref())) {
            // Translators: It is a program in an application pane.
            (Some(there), _) => gettext!("It runs on {machine}, through its connection.", machine = there.name),
            // Translators: It is a program in an application pane.
            (None, None) => gettext("It runs on this computer."),
            (None, Some(workspace)) => {
                // Translators: It is a program in an application pane.
                gettext!("It runs in {workspace}, with its variables and directory.", workspace)
            }
        }
    }

    /// What the launcher's entry says while it's empty.
    fn placeholder(&self, kind: Kind, there: Option<&Launch>) -> String {
        match (kind, there, workspace_here(self.workspace.as_deref())) {
            (Kind::Editor, _, _) => gettext("Find an editor, or type its command"),
            (_, Some(there), _) => {
                gettext!("Find a program, or type a command to run on {machine}", machine = there.name)
            }
            (_, None, Some(workspace)) => {
                gettext!("Find a program, or type a command to run in {workspace}", workspace)
            }
            (_, None, None) => gettext("Find a program, or type a command to run on this computer"),
        }
    }

    /// The variables the workspace gives its programs unless they choose.
    fn default_vars(&self) -> Vec<String> {
        let Some(workspace) = &self.workspace else { return Vec::new() };
        let status = self.status.borrow();
        let Some(found) = status.workspaces.iter().find(|w| &w.name == workspace) else { return Vec::new() };
        found.environment.iter().filter(|s| s.def.default).map(|s| s.def.name.clone()).collect()
    }
}

/// A program that keeps one instance per profile: Firefox and Chromium, and
/// VS Code, VSCodium and Zed, whose profile is their data folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profiled {
    Browser(Browser),
    Editor(Editor),
}

impl Profiled {
    /// Which of them `program` (a name or a path) is.
    fn of(program: &str) -> Option<Profiled> {
        browser_of(program)
            .map(Profiled::Browser)
            .or_else(|| editor::of(program).filter(|e| editor::has_profiles(*e)).map(Profiled::Editor))
    }

    fn label(self) -> String {
        match self {
            Profiled::Browser(browser) => browser.label(),
            Profiled::Editor(editor) => editor.label(),
        }
    }

    /// The argument that asks a running instance for a new window.
    fn new_window(self) -> &'static str {
        match self {
            Profiled::Editor(Editor::Zed) => "--new",
            _ => "--new-window",
        }
    }
}

/// A browser or editor running in application panes. Only one instance can
/// have a profile open, so panes asking for the same program and profile
/// get windows of this one, which their views show from its compositor. One
/// with the program's default profile serves every workspace; one with an
/// Insulr profile's, that profile's workspaces; one with a workspace's,
/// that workspace.
struct Instance {
    program: Profiled,
    /// Which of the browsers like Firefox or Chromium it is (see `kin`).
    kin: String,
    /// The arguments that pick its profile (empty for the default one).
    profile: Vec<String>,
    compositor: Compositor,
    /// The workspace it runs in; `None` for this computer.
    place: Option<String>,
    /// The connection whose machine it runs on, when not here.
    there: Option<Launch>,
    /// The browser and the arguments that pick its profile: run with more
    /// arguments, these reach this instance (Firefox listens even with
    /// `--new-instance`, Chromium has its singleton socket).
    handoff: Vec<String>,
}

impl Instance {
    /// Whether it still runs: a program it started does, or windows still
    /// show, as when VS Code and Zed start their main process in a session
    /// of its own and the command that started it has exited.
    fn alive(&self) -> bool {
        self.compositor.is_running() || self.compositor.views().iter().any(|v| !v.windows().is_empty())
    }
}

struct Pane {
    env: Env,
    /// An application pane, or an editor pane running an editor here.
    kind: Kind,
    /// Where programs start, if it's there; else the workspace's source
    /// folder, or your home folder.
    dir: Option<String>,
    leaf: glib::WeakRef<gtk::Box>,
    stack: gtk::Stack,
    view: AppView,
    /// The launcher's list of programs, and what's typed to find one; none
    /// for a terminal run for another kind of pane.
    picker: Option<Rc<Picker>>,
    /// The command it was made to run, or ran last.
    command: RefCell<String>,
    /// What it's called until a window it shows has a title, when that's
    /// not its program's name (see `call`).
    called: RefCell<String>,
    profile: adw::ToggleGroup,
    note: gtk::Label,
    /// Under the note, what the program wrote last, when it stopped or
    /// opened no window.
    tail: Tail,
    /// The section of its header's menu for the program's windows, to show
    /// or close, and of its Move for where the one shown can move to, those
    /// other panes kept for their items (see `fill_windows`).
    windows: gio::Menu,
    window_moves: gio::Menu,
    window_actions: gio::SimpleActionGroup,
    moves_to: RefCell<Vec<Weak<Pane>>>,
    /// Where the browser shown here runs, when that isn't where this pane's
    /// programs would.
    place: gtk::Label,
    /// The window the program is moved to while it is fullscreen.
    fullscreen: RefCell<Option<gtk::Window>>,
    /// On while the pane keeps the program's fullscreen windows, which then
    /// fill the pane instead of the screen.
    fullscreen_in_pane: gio::SimpleAction,
    /// The browser or editor shown here, if it is one of those with
    /// profiles.
    running: RefCell<Option<Running>>,
    /// How the last program started here exited.
    status: Cell<Option<i32>>,
    /// A window showed here since the pane left its launcher.
    had_window: Cell<bool>,
    /// The main windows it shows, for telling the program's new ones (see
    /// `stack_new_windows`).
    seen_windows: RefCell<HashSet<u64>>,
    /// The terminal insulrd keeps running that the terminal run here
    /// shows (see `keep`).
    kept: RefCell<Option<Rc<Kept>>>,
    /// The Kitty or Ghostty shared by the profile's terminal panes, when
    /// this one shows a window of it or asks for one.
    shared: RefCell<Option<Rc<Shared>>>,
    /// It waits for that terminal to listen before asking.
    asking: Cell<bool>,
    /// For a terminal run for another kind of pane, what that pane needs.
    session: Option<Session>,
    /// The compositor of the program shown here that connected by itself
    /// (see `adopted`), which a terminal runs, not this pane.
    adopted: RefCell<Option<Compositor>>,
    /// The connection whose machine the pane's programs run on, in place
    /// of where the pane is (see `insulr_core::remote`).
    there: RefCell<Option<Launch>>,
    /// The launcher's button that says where programs run, and chooses.
    runs: gtk::MenuButton,
    /// What the launcher says under its list.
    hints: gtk::Label,
    /// The file a program on another machine was to say in why it couldn't
    /// be run there (see `remote::Spec::note`).
    said: RefCell<Option<PathBuf>>,
    /// Checked while agents in the workspace's terminals may take
    /// screenshots of an application or browser pane: while the person
    /// lets them here, or in every such pane of the profile, from
    /// Preferences, which leaves it checked and turns it off. Other kinds
    /// of pane need no leave.
    agents: gio::SimpleAction,
    /// The person lets them here, from its menu or a prompt.
    agents_here: Cell<bool>,
    /// In the header while they may.
    agents_mark: gtk::Button,
    /// The section of its header's menu that lets them, filled for the
    /// kinds that need it (see `add_agents_action`).
    agents_menu: gio::Menu,
}

/// Where `Pane::move_to_new_pane` puts a window's new pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NewPlace {
    /// Beside the pane it leaves, on its right.
    Beside,
    /// In a new tab under that pane's.
    Tab,
    /// Stacked on that pane, in front, and with the focus or without.
    Stacked { focus: bool },
}

/// A terminal an application pane's parts run for a connection pane, which
/// made the pane itself (see `start_terminal`).
struct Session {
    /// What the pane is called until the terminal sets a title.
    label: String,
    /// Says why nothing shows there any more.
    ended: Rc<dyn Fn(Ended)>,
    /// The terminal of another machine's insulrd that the terminal shows,
    /// with what makes the pane again (see `far_saved`), until it's let go.
    far: RefCell<Option<(Rc<crate::far::Far>, crate::terminal::Saved)>>,
}

/// What keeps the program a terminal that `start_terminal` runs shows,
/// when the terminal doesn't.
pub enum Held<'a> {
    /// The insulrd here, as terminal `id`, with its process when that's
    /// known (see `keep`).
    Here(&'a str, Option<i32>),
    /// The insulrd of another machine, which `far` asks, with `saved`,
    /// what makes the pane again.
    There(Rc<crate::far::Far>, Box<crate::terminal::Saved>),
}

/// Why a terminal that `start_terminal` ran shows nothing any more.
pub enum Ended {
    /// Its windows closed, as they do once what it runs has ended.
    Closed,
    /// It didn't open a window, or it stopped, as this says.
    Failed(String),
}

/// A terminal insulrd keeps running, shown by a terminal in a pane.
struct Kept {
    id: String,
    /// The process insulrd started in it, once insulrd has said, and when
    /// that was.
    pid: Cell<Option<i32>>,
    held: Cell<Option<Instant>>,
}

/// What the record of a keeper this app started says of the pane it was
/// started for (see `insulr_core::apps`): what it takes to make the pane
/// again, and to find its browser or editor as `INSTANCES` would.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptApp {
    /// The app the pane was in. A debug build's panes aren't the installed
    /// app's to bring back.
    pub app: String,
    /// The Insulr profile the pane belonged to.
    pub profile: String,
    /// Its workspace, or `None` for the host view.
    pub workspace: Option<String>,
    pub kind: Kind,
    /// The command line it ran, as its launcher had it.
    pub command: String,
    /// Where its programs started.
    pub dir: Option<String>,
    /// The connection whose machine it runs on, when not here.
    pub there: Option<Launch>,
    /// For a browser or editor with profiles, what its instance is matched
    /// by: the program and the arguments that pick its profile, and which
    /// of the browsers like Firefox or Chromium it is (see `Instance`).
    pub handoff: Vec<String>,
    pub kin: String,
    /// For a terminal opened for a command, that command.
    #[serde(default)]
    pub opened_for: Option<Vec<String>>,
    /// The name of the pane type the pane was one of, if it was.
    #[serde(default)]
    pub pane_type: Option<String>,
}

impl KeptApp {
    /// What keeper `info`'s record says, if this app started it.
    pub fn of(info: &apps::Info) -> Option<KeptApp> {
        serde_json::from_str::<KeptApp>(&info.meta).ok().filter(|kept| kept.app == crate::APP_ID)
    }

    /// What the program it runs is called, as a pane's header would say.
    pub fn title(&self) -> String {
        let program = program_of(&self.command);
        Some(label(program)).filter(|label| !label.is_empty()).unwrap_or_else(|| base_name(program).to_string())
    }

    /// The browser or editor instance it is, shown by `compositor`, which
    /// panes asking for its program and profile join.
    fn instance(&self, compositor: &Compositor) -> Option<Rc<Instance>> {
        let program = Profiled::of(self.handoff.first()?)?;
        if let Some(found) = instance_of(compositor) {
            return Some(found);
        }
        Some(register(Instance {
            program,
            kin: self.kin.clone(),
            profile: self.handoff[1..].to_vec(),
            compositor: compositor.clone(),
            place: self.workspace.clone(),
            there: self.there.clone(),
            handoff: self.handoff.clone(),
        }))
    }
}

/// A browser or editor shown in a pane.
#[derive(Clone)]
pub struct Running {
    pub program: Profiled,
    instance: Rc<Instance>,
}

thread_local! {
    /// Every app view, so quitting can close their programs.
    static VIEWS: RefCell<Vec<glib::WeakRef<AppView>>> = const { RefCell::new(Vec::new()) };
    /// Views whose pane went away while their program closes its windows,
    /// and the hold that keeps the application running until they have.
    static CLOSING: RefCell<(Vec<AppView>, Option<gio::ApplicationHoldGuard>)> = const { RefCell::new((Vec::new(), None)) };
    static INSTANCES: RefCell<Vec<Rc<Instance>>> = const { RefCell::new(Vec::new()) };
    /// The terminal each profile's terminal panes share, while it runs.
    static SHARED: RefCell<Vec<Rc<Shared>>> = const { RefCell::new(Vec::new()) };
    /// Shutting the application down drops them (see `shared_for`).
    static SHARED_GO_AT_SHUTDOWN: Cell<bool> = const { Cell::new(false) };
    /// The Ghostty programs that turned out to open no window when asked
    /// over D-Bus, which then run one instance per pane (see `Shared`).
    static GHOSTTY_ALONE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    /// Every launcher's list of programs, while its pane is open.
    static LAUNCHERS: RefCell<Vec<std::rc::Weak<Picker>>> = const { RefCell::new(Vec::new()) };
    /// The compositors keepers have, as this process shows them.
    static KEPT: RefCell<Vec<glib::WeakRef<Compositor>>> = const { RefCell::new(Vec::new()) };
}

/// The compositor that keeper `app` has, as this process shows it: one
/// shown here already, else one shown from now on. Not while another
/// process shows it, and not once the keeper has gone.
fn kept_compositor(app: &str) -> Result<Compositor, Unattached> {
    let shown = KEPT.with(|k| {
        let mut k = k.borrow_mut();
        k.retain(|c| c.upgrade().is_some());
        k.iter().filter_map(|c| c.upgrade()).find(|c| c.keeper().as_deref() == Some(app))
    });
    if let Some(shown) = shown {
        return Ok(shown);
    }
    let compositor = Compositor::attach(app)?;
    KEPT.with(|k| k.borrow_mut().push(compositor.downgrade()));
    // Held until the loop is idle, so asking for its views and then
    // showing each attaches once.
    let held = compositor.clone();
    glib::idle_add_local_once(move || drop(held));
    Ok(compositor)
}

/// The keepers this app started for panes, oldest first, with what each
/// pane was: for showing those that no layout says where to.
pub fn kept_apps() -> Vec<(apps::Info, KeptApp)> {
    apps::list().into_iter().filter_map(|info| KeptApp::of(&info).map(|kept| (info, kept))).collect()
}

/// The views keeper `app` keeps, which `restore` shows one each; none once
/// it has gone, or while another process shows it.
pub fn kept_views(app: &str) -> Vec<u64> {
    kept_compositor(app).map(|compositor| compositor.kept_views()).unwrap_or_default()
}

/// Which keeper and which of its views the application pane `leaf` shows,
/// as `(app, view)` for a layout to write down and `restore` to take;
/// `None` for a pane whose program runs in Insulr's process, or that shows
/// nothing.
pub fn kept_view(leaf: &gtk::Widget) -> Option<(String, u64)> {
    let pane = pane_of(leaf)?;
    if !pane.view.is_running() {
        return None;
    }
    Some((pane.view.compositor().keeper()?, pane.view.id()))
}

/// What this process can do for the application pane whose program keeper
/// `app` on this machine keeps as view `view` (see `kept_view`).
pub enum Keeping {
    /// Show it, made again with `restore`, or shown here already. The pane
    /// was as `KeptApp` says.
    Shows(KeptApp),
    /// Nothing while another process shows it, which only one does at a
    /// time.
    Elsewhere(KeptApp),
    /// Nothing: its keeper can't be shown here, as one that speaks another
    /// version of its messages.
    Unreachable,
    /// Nothing: its program has ended, with its keeper or that view.
    Ended,
}

/// What this process can do for the pane that showed view `view` of
/// keeper `app`.
pub fn keeping(app: &str, view: u64) -> Keeping {
    let Some(info) = apps::get(app) else { return Keeping::Ended };
    let Some(kept) = KeptApp::of(&info) else { return Keeping::Unreachable };
    match kept_compositor(app) {
        Ok(compositor) => {
            let shown = compositor.views().iter().any(|shown| shown.id() == view);
            match shown || compositor.kept_views().contains(&view) {
                true => Keeping::Shows(kept),
                false => Keeping::Ended,
            }
        }
        Err(Unattached::Shown) => Keeping::Elsewhere(kept),
        Err(Unattached::Unreachable) => Keeping::Unreachable,
    }
}

/// Has keeper `app` stop its programs and end, as closing the panes that
/// show them would.
pub fn close_kept(app: &str) {
    if let Some(info) = apps::get(app)
        && let Err(e) = apps::close(&info)
    {
        eprintln!("insulr: couldn't close what {app} keeps: {e:#}");
    }
}

/// `close_kept`, unless another process shows what keeper `app` keeps.
pub fn close_unless_shown(app: &str) {
    if !matches!(kept_compositor(app), Err(Unattached::Shown)) {
        close_kept(app);
    }
}

/// The application pane that showed view `view` of keeper `app`, made again
/// in `env`'s view (which should be the workspace its `KeptApp` names):
/// it shows that view's windows again, from the keeper, and closes them
/// as it closes. `None` when the keeper has gone, isn't this app's, no
/// longer has that view, or another process shows it.
pub fn restore(env: &Env, app: &str, view: u64) -> Option<gtk::Widget> {
    let kept = KeptApp::of(&apps::get(app)?)?;
    let compositor = kept_compositor(app).ok()?;
    if !compositor.kept_views().contains(&view) {
        return None;
    }
    let shown = AppView::showing(&compositor, view);
    let leaf = made(env, kept.kind, Some(&kept.command), kept.dir.clone(), shown);
    let pane = pane_of(&leaf)?;
    pane.put_there(kept.there.clone());
    if let Some(instance) = kept.instance(&compositor) {
        *pane.running.borrow_mut() = Some(Running { program: instance.program, instance });
    }
    pane.starting();
    if let Some(command) = &kept.opened_for {
        panes::set_kind(&leaf, Kind::Terminal);
        panes::remember_command(&leaf, command);
    }
    if let Some(name) = &kept.pane_type {
        panes::remember_type(&leaf, name);
    }
    Some(leaf)
}

/// The record of the keeper that has the instance of `program` with
/// `profile` open, as `find_instance` finds those this process shows: on
/// the machine the connection with the command `there` reaches, or without
/// one, on this computer.
fn kept_record(program: Profiled, kin: &str, profile: &[String], there: Option<&str>) -> Option<(apps::Info, KeptApp)> {
    kept_apps().into_iter().find(|(_, kept)| {
        kept.handoff.first().and_then(|p| Profiled::of(p)) == Some(program)
            && kept.kin == kin
            && kept.handoff.get(1..) == Some(profile)
            && kept.there.as_ref().map(|there| there.command.as_str()) == there
    })
}

/// That kept instance, shown in this process from now on.
fn kept_instance(program: Profiled, kin: &str, profile: &[String], there: Option<&str>) -> Option<Rc<Instance>> {
    let (info, kept) = kept_record(program, kin, profile, there)?;
    let compositor = kept_compositor(&info.id).ok()?;
    kept.instance(&compositor).filter(|instance| instance.alive())
}

/// The instance of `program` with `profile` open: on the machine the
/// connection with the command `there` reaches, or without one, on this
/// computer.
fn find_instance(program: Profiled, kin: &str, profile: &[String], there: Option<&str>) -> Option<Rc<Instance>> {
    INSTANCES.with(|i| {
        let same = |i: &&Rc<Instance>| {
            i.program == program
                && i.kin == kin
                && i.profile == profile
                && i.there.as_ref().map(|there| there.command.as_str()) == there
                && i.alive()
        };
        i.borrow().iter().find(same).cloned()
    })
}

fn instance_of(compositor: &Compositor) -> Option<Rc<Instance>> {
    INSTANCES.with(|i| i.borrow().iter().find(|i| &i.compositor == compositor).cloned())
}

/// Keep `instance` until its programs have all exited.
fn register(instance: Instance) -> Rc<Instance> {
    let instance = Rc::new(instance);
    let weak = Rc::downgrade(&instance);
    instance.compositor.connect_notify_local(Some("running"), move |_, _| {
        if let Some(instance) = weak.upgrade()
            && !instance.alive()
        {
            forget_instance(&instance);
        }
    });
    INSTANCES.with(|i| i.borrow_mut().push(instance.clone()));
    instance
}

fn forget_instance(instance: &Rc<Instance>) {
    INSTANCES.with(|i| i.borrow_mut().retain(|x| !Rc::ptr_eq(x, instance)));
}

/// How long a shared terminal that's starting gets to listen for windows
/// to open.
const SHARED_START: Duration = Duration::from_secs(10);
/// A shared terminal that ran this long before it stopped gets its panes'
/// kept terminals shown again by the next one; one that stopped sooner may
/// stop again at once.
const SHARED_RAN: Duration = Duration::from_secs(10);
/// How long a pane whose window went waits to see whether its shared
/// terminal stopped, since its windows can go before its exit is seen.
const SHARED_SETTLE: Duration = Duration::from_millis(150);
/// How often a Ghostty that's starting is asked whether it listens.
const GHOSTTY_POLL: Duration = Duration::from_millis(50);
/// The action of Ghostty's that opens a window running a command, given
/// what its command line would be.
const GHOSTTY_NEW_WINDOW: &str = "new-window-command";

/// The terminal an Insulr profile's terminal panes share, while Kitty or
/// Ghostty is the profile's terminal: one process for all of them, in a
/// compositor they all show, so a new pane gets a window of a terminal
/// already running instead of starting one, which takes Ghostty about
/// 200 ms. It runs on this computer with Insulr's environment.
///
/// Kitty has a hidden window of its own, and each pane asks it for a
/// window with `kitty --single-instance`, from where the pane's programs
/// run: Kitty gives a window its own environment overlaid with the
/// asker's, so it must have none of a workspace's or a pane's itself. Each
/// window has an app id of its own (`--class`), which the compositor puts
/// in the pane that asked before the window is first drawn.
///
/// Ghostty starts with no window, as a GTK application with an id of its
/// own (`--class`), and each pane asks it for a window over D-Bus, with
/// its `new-window-command` action and an activation token, which Ghostty
/// passes on as it creates the window, so the compositor puts it in the
/// pane that asked before it's first configured. Its windows' programs get
/// Ghostty's environment, so a pane's command runs through `env` with what
/// the pane's programs get, and in a workspace through `insulr workspace shell`
/// (see `Pane::ghostty_window`). A Ghostty without the action (it answers
/// that it has no such action) is stopped, and its program runs one
/// instance per pane from then on (`GHOSTTY_ALONE`).
struct Shared {
    /// Kitty or Ghostty.
    terminal: Terminal,
    profile: String,
    /// The program, `kitty` or `ghostty` or a path to it.
    program: String,
    compositor: Compositor,
    /// Kitty's `--instance-group`, the compositor's socket name, or
    /// Ghostty's application id, made from that name: unique to the
    /// compositor, so no request reaches a terminal in another.
    group: String,
    pid: Cell<Option<u32>>,
    started: Cell<Option<Instant>>,
    /// It listens for requests.
    ready: Cell<bool>,
    /// How it exited.
    ended: Cell<Option<i32>>,
    waiting: RefCell<Vec<Asking>>,
    /// Its stopping has been reported.
    told: Cell<bool>,
    /// How Ghostty gets to the session bus.
    bus: RefCell<Option<Relay>>,
}

/// A pane waiting for its shared terminal to listen, told whether it does.
type Asking = Box<dyn FnOnce(bool)>;

impl Shared {
    fn new(terminal: Terminal, profile: &str, program: &str) -> Rc<Shared> {
        // Without a socket it can't start, which `start` finds.
        let compositor = Compositor::new();
        let socket = compositor.socket_name().unwrap_or_default();
        let group = match terminal {
            Terminal::Ghostty => ghostty_id(&socket),
            _ => socket,
        };
        let shared = Rc::new(Shared {
            terminal,
            profile: profile.to_string(),
            program: program.to_string(),
            compositor: compositor.clone(),
            group,
            pid: Cell::default(),
            started: Cell::default(),
            ready: Cell::default(),
            ended: Cell::default(),
            waiting: RefCell::default(),
            told: Cell::default(),
            bus: RefCell::default(),
        });
        let weak = Rc::downgrade(&shared);
        compositor.connect_exited(move |_, pid, status| {
            if let Some(shared) = weak.upgrade()
                && shared.pid.get() == Some(pid)
            {
                shared.ended.set(Some(status));
                shared.bus.take();
                forget_shared(&shared);
                shared.wake(false);
            }
        });
        shared
    }

    /// It has exited, or is exiting.
    fn gone(&self) -> bool {
        self.ended.get().is_some() || self.pid.get().is_some_and(|pid| !signals::runs(pid as i32))
    }

    /// How long it ran, once it has stopped.
    fn ran(&self) -> Duration {
        self.started.get().map(|at| at.elapsed()).unwrap_or_default()
    }

    /// Calls `then` once it listens, with true, or once it's clear it
    /// won't, with false. It starts if it hasn't. The pane asking shows by
    /// then, so the compositor already offers buffers on the GPU GTK draws
    /// with.
    fn when_ready(self: &Rc<Self>, then: impl FnOnce(bool) + 'static) {
        if self.gone() {
            return then(false);
        }
        if self.ready.get() {
            return then(true);
        }
        self.waiting.borrow_mut().push(Box::new(then));
        if self.pid.get().is_none() {
            self.start();
        }
    }

    fn start(self: &Rc<Self>) {
        // Kitty's hidden window, and Ghostty's staying when it has none,
        // keep it running while no pane shows a window of it; the
        // compositor stops it once no pane shows the compositor. A window
        // whose pane closes has to close when asked, or it would move to
        // another pane of the compositor; the pane asks first itself while
        // a program runs there.
        let class = format!("--class={}", self.group);
        // The links clicked in it come to Insulr's `xdg-open`, which is on
        // its `PATH` and not on that of what it runs.
        let paths = crate::opener::terminal_paths();
        let mut own = match (&paths, self.terminal) {
            (Some(_), terminal) if sets_path(terminal) => Vec::new(),
            (Some((_, own)), Terminal::Ghostty) => {
                vec![format!("--env=PATH={}", with_directory_of(&self.program, own))]
            }
            (Some((_, own)), _) => vec!["-o".to_string(), format!("env=PATH={own}")],
            (None, _) => Vec::new(),
        };
        let mut env: Vec<(&str, String)> = paths.into_iter().map(|(path, _)| ("PATH", path)).collect();
        // Ghostty's web links come to it only when the portal refuses them.
        if self.terminal == Terminal::Ghostty && !env.is_empty() {
            let weak = Rc::downgrade(self);
            let opens = move |link: &str| {
                let pid = weak.upgrade().and_then(|ghostty| ghostty.pid.get());
                pid.is_some_and(|pid| crate::window::opens_link(link, pid))
            };
            match Relay::start(&self.compositor.socket_name().unwrap_or_default(), opens) {
                Ok(relay) => {
                    env.push(("DBUS_SESSION_BUS_ADDRESS", relay.address()));
                    own.push(format!("--env=DBUS_SESSION_BUS_ADDRESS={}", relay.bus));
                    self.bus.replace(Some(relay));
                }
                Err(e) => eprintln!("insulr: web links clicked in Ghostty open on the desktop: {e}"),
            }
        }
        let mut argv: Vec<&str> = match self.terminal {
            Terminal::Ghostty => vec![
                &self.program,
                &class,
                "--gtk-single-instance=true",
                "--initial-window=false",
                "--quit-after-last-window-closed=false",
                "--confirm-close-surface=false",
                "--linux-cgroup=never",
            ],
            _ => vec![
                &self.program,
                "--single-instance",
                "--instance-group",
                &self.group,
                "--start-as=hidden",
                "-o",
                "confirm_os_window_close=0",
                "cat",
            ],
        };
        argv.splice(1..1, own.iter().map(String::as_str));
        match self.compositor.spawn(&argv, &env, Some(glib::home_dir().as_path())) {
            Ok(pid) => {
                self.pid.set(Some(pid));
                self.started.set(Some(Instant::now()));
            }
            Err(e) => {
                eprintln!("insulr: couldn't start {}: {e}", self.program);
                self.ended.set(Some(127 << 8));
                forget_shared(self);
                self.wake(false);
                return;
            }
        }
        if self.terminal == Terminal::Ghostty {
            return self.ask_ghostty_ready(Instant::now());
        }
        let weak = Rc::downgrade(self);
        let since = Instant::now();
        glib::timeout_add_local(Duration::from_millis(50), move || {
            let Some(kitty) = weak.upgrade() else { return glib::ControlFlow::Break };
            if kitty.gone() {
                kitty.wake(false);
            } else if listening(&std::fs::read_to_string("/proc/net/unix").unwrap_or_default(), &kitty.socket()) {
                kitty.ready.set(true);
                kitty.wake(true);
            } else if since.elapsed() < SHARED_START {
                return glib::ControlFlow::Continue;
            } else {
                eprintln!("insulr: {} didn't listen on {}", kitty.program, kitty.socket());
                kitty.didnt_listen();
            }
            glib::ControlFlow::Break
        });
    }

    /// Asks the Ghostty that's starting whether it opens windows when asked,
    /// every `GHOSTTY_POLL` until it answers, it stops, or `SHARED_START` has
    /// passed since `since`. A Ghostty without the action is stopped, and its
    /// program runs one instance per pane from then on.
    fn ask_ghostty_ready(self: &Rc<Self>, since: Instant) {
        let bus = match gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) {
            Ok(bus) => bus,
            Err(e) => {
                eprintln!("insulr: no session bus to ask {} for windows: {e}", self.program);
                return self.cant_share();
            }
        };
        let weak = Rc::downgrade(self);
        bus.call(
            Some(&self.group),
            &object_path(&self.group),
            "org.gtk.Actions",
            "Describe",
            Some(&(GHOSTTY_NEW_WINDOW,).to_variant()),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            SHARED_START.as_millis() as i32,
            None::<&gio::Cancellable>,
            move |reply| {
                let Some(ghostty) = weak.upgrade() else { return };
                if ghostty.gone() {
                    return ghostty.wake(false);
                }
                let Err(e) = reply else {
                    ghostty.ready.set(true);
                    return ghostty.wake(true);
                };
                let remote = gio::DBusError::remote_error(&e).map(|name| name.to_string());
                if remote.as_deref() == Some("org.freedesktop.DBus.Error.InvalidArgs") {
                    eprintln!(
                        "insulr: {} has no {GHOSTTY_NEW_WINDOW} action, so it runs once per pane",
                        ghostty.program
                    );
                    return ghostty.cant_share();
                }
                if since.elapsed() >= SHARED_START {
                    eprintln!("insulr: {} didn't take requests as {}: {e}", ghostty.program, ghostty.group);
                    return ghostty.didnt_listen();
                }
                let weak = Rc::downgrade(&ghostty);
                glib::timeout_add_local_once(GHOSTTY_POLL, move || {
                    if let Some(ghostty) = weak.upgrade().filter(|g| !g.gone()) {
                        ghostty.ask_ghostty_ready(since);
                    }
                });
            },
        );
    }

    /// It didn't listen in time: it's stopped, and the panes waiting for it
    /// told.
    fn didnt_listen(&self) {
        self.compositor.terminate();
        forget_shared(self);
        self.wake(false);
    }

    /// It's a Ghostty that won't open windows when asked: its program runs
    /// once per pane from now on, starting with the panes waiting for it.
    fn cant_share(&self) {
        GHOSTTY_ALONE.with(|alone| alone.borrow_mut().push(self.program.clone()));
        self.didnt_listen();
    }

    /// The abstract socket Kitty listens on for windows to open.
    fn socket(&self) -> String {
        format!("@kitty-ipc-{}-{}", rustix::process::getuid().as_raw(), self.group)
    }

    fn wake(&self, ready: bool) {
        let waiting = std::mem::take(&mut *self.waiting.borrow_mut());
        for then in waiting {
            then(ready);
        }
    }
}

fn shared_for(terminal: Terminal, profile: &str, program: &str) -> Rc<Shared> {
    let found = SHARED
        .with(|s| s.borrow().iter().find(|s| s.terminal == terminal && s.profile == profile && !s.gone()).cloned());
    found.unwrap_or_else(|| {
        let shared = Shared::new(terminal, profile, program);
        SHARED.with(|s| s.borrow_mut().push(shared.clone()));
        // Insulr can quit before a shared terminal's compositor has stopped
        // it; the compositor then goes while GTK is still there, which
        // stops it.
        if !SHARED_GO_AT_SHUTDOWN.replace(true)
            && let Some(app) = gio::Application::default()
        {
            app.connect_shutdown(|_| drop(SHARED.with(|s| s.take())));
        }
        shared
    })
}

fn shared_of(compositor: &Compositor) -> Option<Rc<Shared>> {
    SHARED.with(|s| s.borrow().iter().find(|s| &s.compositor == compositor).cloned())
}

/// How long a terminal can take to open a link after the click: Kitty waits
/// to see that it isn't a double click.
const LINK_WAIT: Duration = Duration::from_secs(2);

/// The pane whose terminal opened a link just now, when that terminal is
/// the Kitty or Ghostty running as `pid` that terminal panes share: the one
/// a link was just clicked in, else, for a link picked with the keyboard,
/// the one used last. The focus doesn't say, as it can move on before the
/// terminal opens the link.
pub fn clicked_in(pid: u32) -> Option<gtk::Widget> {
    let shared = SHARED.with(|s| s.borrow().iter().find(|s| s.pid.get() == Some(pid)).cloned())?;
    let views = shared.compositor.views().into_iter();
    let view = views.max_by_key(|view| used(view.link_clicked(), view.last_input()))?;
    panes::leaf_of(view.upcast_ref())
}

/// What ranks the pane a link was last clicked in at `clicked`, and that a
/// key or a button was last pressed in at `input`, among those the link a
/// terminal opens now can be from.
fn used(clicked: Option<Instant>, input: Option<Instant>) -> (Option<Instant>, Option<Instant>) {
    (clicked.filter(|at| at.elapsed() < LINK_WAIT), input)
}

/// Whether a link was just clicked in the terminal shown in the application
/// pane at `leaf`, in what a program on this computer printed: a terminal
/// run for a connection pane shows another machine's.
pub fn link_clicked_here(leaf: &gtk::Widget) -> bool {
    let pane = pane_of(leaf).filter(|pane| pane.session.is_none());
    pane.and_then(|pane| pane.view.link_clicked()).is_some_and(|at| at.elapsed() < LINK_WAIT)
}

/// Whether the settings of `terminal`, Kitty or Ghostty, give the programs
/// it runs a `PATH` of their own, which one on its command line would
/// replace.
fn sets_path(terminal: Terminal) -> bool {
    let name = if terminal == Terminal::Ghostty { "ghostty" } else { "kitty" };
    let files = std::fs::read_dir(glib::user_config_dir().join(name)).into_iter().flatten().flatten();
    files.filter_map(|file| std::fs::read_to_string(file.path()).ok()).any(|text| text.lines().any(gives_path))
}

/// Whether `line` of Kitty's or Ghostty's settings gives a `PATH`: `env
/// PATH=...` in the one and `env = PATH=...` in the other.
fn gives_path(line: &str) -> bool {
    let value = line.trim_start().strip_prefix("env").map(|rest| rest.trim_start_matches([' ', '\t', '=', '"']));
    value.is_some_and(|value| value.starts_with("PATH="))
}

fn forget_shared(shared: &Shared) {
    SHARED.with(|s| s.borrow_mut().retain(|x| !std::ptr::eq(x.as_ref(), shared)));
}

/// What a pane runs in the terminal its profile's terminal panes share,
/// when it runs Kitty or Ghostty as the profile's terminal, and which of
/// them that is. For Kitty, the command after `kitty`, if it gives Kitty no
/// options of its own (empty for Kitty's shell). For Ghostty, the command
/// after `ghostty -e`: a shell Ghostty starts itself gets Ghostty's shell
/// integration and the environment of the pane that started it, which a
/// window of a running Ghostty wouldn't, so plain `ghostty` isn't shared.
/// That's a pane of a profile that doesn't keep its panes: one that does
/// has insulrd run the shell (see `terminal::kept_command`).
fn shared_terminal(words: &[String], settings: &Settings) -> Option<(Terminal, Vec<String>)> {
    let (program, rest) = words.split_first()?;
    match (settings.terminal, base_name(program)) {
        (Terminal::Kitty, "kitty") if rest.first().is_none_or(|w| !w.starts_with('-')) => {
            Some((Terminal::Kitty, rest.to_vec()))
        }
        (Terminal::Ghostty, "ghostty") if rest.len() > 1 && rest[0] == "-e" => {
            Some((Terminal::Ghostty, rest[1..].to_vec()))
        }
        _ => None,
    }
}

/// Whether the Ghostty `program` runs once per pane, as it opened no window
/// when asked over D-Bus.
fn ghostty_alone(program: &str) -> bool {
    GHOSTTY_ALONE.with(|alone| alone.borrow().iter().any(|p| p == program))
}

/// The application id of the Ghostty shared by the panes of the compositor
/// with socket `socket`, which is also its name on the session bus: under
/// Insulr's own, with the socket's name in the last part, whose characters
/// may only be letters, digits and `_`.
fn ghostty_id(socket: &str) -> String {
    let last: String = socket.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    format!("{}.ghostty_{last}", crate::APP_ID)
}

/// The object path a GTK application with id `id` has its actions at.
fn object_path(id: &str) -> String {
    format!("/{}", id.replace('.', "/").replace('-', "_"))
}

/// Whether `/proc/net/unix` (`table`) lists a socket called `name`.
fn listening(table: &str, name: &str) -> bool {
    table.lines().any(|line| line.split_whitespace().nth(7) == Some(name))
}

/// Calls `f` once `view` is mapped.
fn when_mapped(view: &AppView, f: impl FnOnce() + 'static) {
    if view.is_mapped() {
        return f();
    }
    let f = RefCell::new(Some(f));
    let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
    let own = handler.clone();
    *handler.borrow_mut() = Some(view.connect_map(move |view| {
        let once = f.borrow_mut().take();
        if let Some(f) = once {
            f();
        }
        if let Some(id) = own.borrow_mut().take() {
            view.disconnect(id);
        }
    }));
}

/// Runs `f` once `view` has its size, with true, or after a moment out of
/// sight, where it gets none, with false.
fn when_sized(view: &AppView, f: impl FnOnce(&AppView, bool) + 'static) {
    let f = Rc::new(Cell::new(Some(f)));
    let sized = f.clone();
    view.add_tick_callback(move |view, _| {
        if view.width() <= 1 {
            return glib::ControlFlow::Continue;
        }
        if let Some(f) = sized.take() {
            f(view, true);
        }
        glib::ControlFlow::Break
    });
    let weak = view.downgrade();
    glib::timeout_add_local_once(UNSEEN, move || {
        if let (Some(view), Some(f)) = (weak.upgrade(), f.take()) {
            f(&view, false);
        }
    });
}

/// Chromium under its names, then Google Chrome.
const CHROMIUMS: &[&str] = &["chromium", "chromium-browser", "google-chrome-stable", "google-chrome"];

/// The program to run for `browser`, if it is installed.
pub fn program(browser: Browser) -> Option<&'static str> {
    let names: &[&'static str] = match browser {
        Browser::Builtin | Browser::Custom => &[],
        Browser::Firefox => &["firefox"],
        Browser::Chromium => CHROMIUMS,
    };
    names.iter().copied().find(|name| glib::find_program_in_path(name).is_some())
}

/// Browsers built on Chromium, which Insulr runs as it runs Chromium, by
/// the names their programs go by: what they're called, and where they
/// keep their default profile in your config folder.
const CHROMIUM_LIKE: &[(&str, &str, &str)] = &[
    ("chromium", "Chromium", "chromium"),
    ("chromium-browser", "Chromium", "chromium"),
    ("ungoogled-chromium", "Chromium", "chromium"),
    ("google-chrome-stable", "Chrome", "google-chrome"),
    ("google-chrome", "Chrome", "google-chrome"),
    ("google-chrome-beta", "Chrome Beta", "google-chrome-beta"),
    ("google-chrome-unstable", "Chrome Dev", "google-chrome-unstable"),
    ("brave", "Brave", "BraveSoftware/Brave-Browser"),
    ("brave-browser", "Brave", "BraveSoftware/Brave-Browser"),
    ("brave-browser-stable", "Brave", "BraveSoftware/Brave-Browser"),
    ("brave-browser-beta", "Brave Beta", "BraveSoftware/Brave-Browser-Beta"),
    ("brave-browser-nightly", "Brave Nightly", "BraveSoftware/Brave-Browser-Nightly"),
    ("vivaldi", "Vivaldi", "vivaldi"),
    ("vivaldi-stable", "Vivaldi", "vivaldi"),
    ("vivaldi-snapshot", "Vivaldi Snapshot", "vivaldi-snapshot"),
    ("microsoft-edge", "Edge", "microsoft-edge"),
    ("microsoft-edge-stable", "Edge", "microsoft-edge"),
    ("microsoft-edge-beta", "Edge Beta", "microsoft-edge-beta"),
    ("microsoft-edge-dev", "Edge Dev", "microsoft-edge-dev"),
    ("opera", "Opera", "opera"),
    ("thorium-browser", "Thorium", "thorium"),
];

/// Browsers built on Firefox, which Insulr runs as it runs Firefox: what
/// they're called, and where they keep their profiles in your home folder.
const FIREFOX_LIKE: &[(&str, &str, &str)] = &[
    ("firefox", "Firefox", ".mozilla/firefox"),
    ("firefox-esr", "Firefox", ".mozilla/firefox"),
    ("firefox-developer-edition", "Firefox", ".mozilla/firefox"),
    ("firefox-nightly", "Firefox", ".mozilla/firefox"),
    ("librewolf", "LibreWolf", ".librewolf"),
    ("floorp", "Floorp", ".floorp"),
    ("zen-browser", "Zen", ".zen"),
    ("waterfox", "Waterfox", ".waterfox"),
];

/// `program`'s name, without its folder.
fn base_name(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}

/// The scope that the program `argv` runs goes in, and what that says it
/// is, by the program's name: past `insulr workspace shell` in a workspace.
pub fn scope_of(argv: &[std::ffi::OsString], pid: u32) -> Option<(String, String)> {
    let words: Vec<String> = argv.iter().map(|word| word.to_string_lossy().into_owned()).collect();
    let program = match words.as_slice() {
        [insulr, workspace, shell, rest @ ..]
            if base_name(insulr) == "insulr" && workspace == "workspace" && shell == "shell" =>
        {
            let first = rest.iter().position(|word| word == "--").and_then(|at| rest.get(at + 1))?;
            glib::shell_unquote(first).map_or_else(|_| first.clone(), |word| word.to_string_lossy().into_owned())
        }
        [program, ..] => program.clone(),
        [] => return None,
    };
    let name = base_name(&program);
    Some((insulr_core::units::app_scope(name, pid), format!("{name} launched by Insulr")))
}

/// What `program` (a name or a path) is in `CHROMIUM_LIKE` or
/// `FIREFOX_LIKE`, and which of them.
fn known_browser(program: &str) -> Option<(Browser, &'static (&'static str, &'static str, &'static str))> {
    let name = base_name(program);
    FIREFOX_LIKE
        .iter()
        .find(|b| b.0 == name)
        .map(|b| (Browser::Firefox, b))
        .or_else(|| CHROMIUM_LIKE.iter().find(|b| b.0 == name).map(|b| (Browser::Chromium, b)))
}

/// Whether Insulr runs the browser `command` runs as it runs Firefox or
/// Chromium, with profiles of its own and an instance for each.
pub fn knows_browser(command: &str) -> bool {
    browser_of(program_of(command)).is_some()
}

/// Which browser `program` (a name or a path) is, or is built on.
fn browser_of(program: &str) -> Option<Browser> {
    match known_browser(program) {
        Some((browser, _)) => Some(browser),
        None if base_name(program).starts_with("firefox") => Some(Browser::Firefox),
        None => None,
    }
}

/// Which of the browsers like it `program` is, for keeping their profiles
/// and instances apart: `firefox` for Firefox in each of its editions,
/// `chromium` for Chromium and Chrome, else its name.
fn kin(program: &str) -> String {
    let name = base_name(program);
    match known_browser(program) {
        Some((_, b)) if b.2 == ".mozilla/firefox" => "firefox".into(),
        Some(_) if CHROMIUMS.contains(&name) || name == "ungoogled-chromium" => "chromium".into(),
        None if name.starts_with("firefox") => "firefox".into(),
        _ => name.into(),
    }
}

fn label(program: &str) -> String {
    if let Some((_, b)) = known_browser(program) {
        return b.1.into();
    }
    match Profiled::of(program) {
        Some(program) => program.label(),
        None => String::new(),
    }
}

/// The program `terminal` is, unless it's the built-in one or another
/// named in the preferences.
fn terminal_command(terminal: Terminal) -> Option<&'static str> {
    match terminal {
        Terminal::Builtin | Terminal::Custom => None,
        Terminal::Ghostty => Some("ghostty"),
        Terminal::Kitty => Some("kitty"),
        Terminal::Alacritty => Some("alacritty"),
    }
}

/// The program to run for `terminal`, if it is installed.
pub fn terminal_program(terminal: Terminal) -> Option<&'static str> {
    terminal_command(terminal).filter(|name| glib::find_program_in_path(name).is_some())
}

/// How to run a terminal in an application pane, and a command in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalCommand {
    pub words: Vec<String>,
    /// What goes between those and a command it's to run.
    pub exec: Vec<String>,
}

/// The terminal the preferences pick, unless it's the built-in one, while
/// it's installed: one Insulr knows, or the command given for Other.
pub fn terminal_for(settings: &Settings) -> Option<TerminalCommand> {
    match settings.terminal {
        Terminal::Builtin => None,
        Terminal::Custom => {
            let words = installed_words(&settings.custom_terminal)?;
            Some(TerminalCommand { words, exec: split_words(&settings.custom_terminal_exec) })
        }
        known => {
            let program = terminal_program(known)?;
            let exec = if known == Terminal::Kitty { Vec::new() } else { vec!["-e".into()] };
            Some(TerminalCommand { words: vec![program.into()], exec })
        }
    }
}

/// The browser the preferences pick, unless it's the built-in one, while
/// it's installed, as a command line that a URL can follow.
pub fn browser_for(settings: &Settings) -> Option<String> {
    match settings.browser {
        Browser::Builtin => None,
        Browser::Custom => installed_words(&settings.custom_browser).map(|w| crate::editor::command_line(&w)),
        known => program(known).map(String::from),
    }
}

/// `line` split as the shell would, when its program is installed.
pub fn installed_words(line: &str) -> Option<Vec<String>> {
    let words = split_words(line);
    let program = words.first()?;
    let found = if program.contains('/') {
        Path::new(program).is_file()
    } else {
        glib::find_program_in_path(program).is_some()
    };
    found.then_some(words)
}

fn split_words(line: &str) -> Vec<String> {
    if line.trim().is_empty() {
        return Vec::new();
    }
    glib::shell_parse_argv(line)
        .map(|w| w.into_iter().map(|w| w.to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

/// Whether `program` (a name or a path) is one of the terminals the
/// preferences offer, or the one given for Other in `settings`.
fn is_terminal(program: &str, settings: &Settings) -> bool {
    let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    let custom = split_words(&settings.custom_terminal).first().map(|p| name(p));
    let program = name(program);
    !program.is_empty()
        && (Terminal::ALL.into_iter().filter_map(terminal_command).any(|t| t == program)
            || custom.as_deref() == Some(program.as_str()))
}

/// The programs launchers pin until Preferences change them: Firefox and
/// Chromium, or Chrome when Chromium isn't installed.
pub fn default_launchers() -> Vec<Launcher> {
    [Browser::Firefox, Browser::Chromium]
        .into_iter()
        .map(|browser| {
            let program = program(browser).unwrap_or(browser.name());
            Launcher { label: label(program), command: program.into() }
        })
        .collect()
}

/// The programs launchers pin, installed or not.
pub fn launchers(settings: &Settings) -> Vec<Launcher> {
    settings.launchers.clone().unwrap_or_else(default_launchers)
}

/// What a launcher calls `command` when it's given no name: the browser's
/// or editor's name, else the program's.
pub fn launcher_label(command: &str) -> String {
    let program = program_of(command);
    let known = label(program);
    if known.is_empty() { base_name(program).to_string() } else { known }
}

/// What a pane of `kind` running `command` is called while its program has
/// no window, or none with a title: the program's name, but for an editor's
/// pane when that's only the terminal the editor runs in.
fn untitled(kind: Kind, command: &str, settings: &Settings) -> Said {
    let name = launcher_label(command);
    match name.is_empty() || (kind != Kind::App && is_terminal(program_of(command), settings)) {
        true => kind.title(),
        false => name.into(),
    }
}

/// Lists the programs of the launchers open again, after Preferences change
/// those they pin.
pub fn refresh_launchers() {
    let pickers: Vec<Rc<Picker>> = LAUNCHERS.with(|l| {
        let mut l = l.borrow_mut();
        l.retain(|picker| picker.strong_count() > 0);
        l.iter().filter_map(|picker| picker.upgrade()).collect()
    });
    for picker in pickers {
        picker.refill();
    }
}

/// A pane of `kind` on its launcher, with `command` typed in, whose
/// programs start in `dir`. The launcher lists the programs run lately
/// where the pane is, those pinned (see `launchers`) and the applications
/// installed, to find by typing (see `programs`); Enter runs the one
/// picked, or what's typed, and Ctrl+E pins it. Firefox and Chromium run one instance
/// per profile (see `Instance`); most GNOME apps would hand their window to
/// an instance already running on the desktop instead.
pub fn new(env: &Env, kind: Kind, command: Option<&str>, dir: Option<String>) -> gtk::Widget {
    made(env, kind, command, dir, AppView::new())
}

/// As `new`, with `view` its view.
fn made(env: &Env, kind: Kind, command: Option<&str>, dir: Option<String>, view: AppView) -> gtk::Widget {
    keep_grace(&view, &env.settings);
    let placeholder = env.placeholder(kind, None);
    let picker = Picker::new(&env.profile, env.workspace.as_deref(), &env.settings, &env.toast, &placeholder);
    if let Some(command) = command {
        picker.entry.set_text(command);
    }
    LAUNCHERS.with_borrow_mut(|l| {
        l.retain(|picker| picker.strong_count() > 0);
        l.push(Rc::downgrade(&picker));
    });
    let profile = adw::ToggleGroup::builder().build();
    let kept_for = env.status.borrow().profile_name(&env.profile).to_string();
    for (mode, tooltip) in [
        // Translators: The browser's or editor's profile.
        (AppProfile::Default, gettext("The program's own profile, as outside Insulr")),
        (
            AppProfile::Profile,
            // Translators: One is a browser's or editor's own profile, and
            // {profile} a profile of Insulr's.
            gettext!("One kept for {profile}, shared by its workspaces", profile = kept_for),
        ),
        // Translators: One is a browser's or editor's own profile.
        (AppProfile::Workspace, gettext("One kept for this workspace")),
    ] {
        profile.add(adw::Toggle::builder().name(mode.name()).label(mode.label()).tooltip(tooltip).build());
    }
    let profile_row = adw::WrapBox::builder().child_spacing(12).line_spacing(6).visible(false).build();
    profile_row.append(&gtk::Label::builder().label(gettext("Profile")).css_classes(["dim-label"]).build());
    profile_row.append(&profile);
    let note = gtk::Label::builder().css_classes(["dim-label"]).wrap(true).xalign(0.0).visible(false).build();
    let keys = crate::picker::key_hints(LAUNCHER_KEYS);
    let hints = gtk::Label::builder().wrap(true).xalign(0.0).css_classes(["caption", "dim-label"]).build();
    // Where its programs run, which an application pane chooses: here, or
    // on the machine a connection reaches.
    let runs = gtk::MenuButton::builder()
        .tooltip_text(gettext("Where the program runs: here, or on the machine a connection reaches"))
        .always_show_arrow(true)
        .build();
    let runs_row = gtk::Box::builder().spacing(12).visible(kind == Kind::App).build();
    runs_row.append(
        // Translators: Before a button that says where programs run, such as
        // "On this computer".
        &gtk::Label::builder().label(pgettext("where programs run", "Runs")).css_classes(["dim-label"]).build(),
    );
    runs_row.append(&runs);
    // The note goes between what's typed and the list, with what the
    // program wrote under it.
    picker.widget.insert_child_after(&note, Some(&picker.bar));
    let tail = Tail::new();
    picker.widget.insert_child_after(&tail.scroller, Some(&note));
    let column = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    column.append(&picker.widget);
    column.append(&runs_row);
    column.append(&profile_row);
    column.append(&keys);
    column.append(&hints);
    let clamp = adw::Clamp::builder().maximum_size(760).child(&column).vexpand(true).build();
    let launcher = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["picker"]).build();
    launcher.append(&clamp);

    let stack = gtk::Stack::builder().hexpand(true).vexpand(true).build();
    stack.add_named(&launcher, Some("launcher"));
    stack.add_named(&view, Some("view"));
    stack.set_visible_child_name("launcher");

    let leaf = panes::new_leaf(kind, &stack, &env.host);
    let place = gtk::Label::builder().css_classes(["dim-label", "caption"]).visible(false).build();
    panes::add_tool(leaf.upcast_ref(), &place);
    let windows = gio::Menu::new();
    panes::add_menu_section(leaf.upcast_ref(), &windows);
    let window_moves = gio::Menu::new();
    panes::add_move_section(leaf.upcast_ref(), &window_moves);
    panes::set_title(leaf.upcast_ref(), kind.title(), &env.host);
    let fullscreen_in_pane = panes::add_fullscreen_choice(leaf.upcast_ref(), &env.settings, env.toast.clone());
    let agents_menu = gio::Menu::new();
    panes::add_menu_section(leaf.upcast_ref(), &agents_menu);
    let agents_mark = agents_mark();
    panes::add_tool(leaf.upcast_ref(), &agents_mark);

    let pane = Rc::new(Pane {
        env: env.clone(),
        kind,
        dir,
        leaf: leaf.downgrade(),
        stack,
        view: view.clone(),
        picker: Some(picker.clone()),
        command: RefCell::new(command.unwrap_or_default().to_string()),
        called: RefCell::default(),
        profile,
        note,
        tail,
        windows,
        window_moves,
        window_actions: gio::SimpleActionGroup::new(),
        moves_to: RefCell::default(),
        place,
        fullscreen: RefCell::new(None),
        fullscreen_in_pane,
        running: RefCell::new(None),
        status: Cell::new(None),
        had_window: Cell::new(false),
        seen_windows: RefCell::default(),
        kept: RefCell::new(None),
        shared: RefCell::new(None),
        asking: Cell::new(false),
        session: None,
        adopted: RefCell::new(None),
        there: RefCell::new(None),
        runs,
        hints,
        said: RefCell::new(None),
        agents: gio::SimpleAction::new_stateful("agents", None, &false.to_variant()),
        agents_here: Cell::new(false),
        agents_mark,
        agents_menu,
    });
    // The leaf owns the pane state; everything else holds weak references.
    PANE_KEY.set(&leaf, pane.clone());
    add_view(&view);
    pane.add_windows_actions(&leaf);
    pane.add_agents_action(&leaf);
    pane.choose_place(&launcher);
    pane.show_there();

    // The profile choice shows for the browsers and editors that have
    // profiles. It starts as Preferences say for browsers, or for editors,
    // and so does each time the program picked is of the other sort.
    let editing: Cell<Option<bool>> = Cell::default();
    let weak = Rc::downgrade(&pane);
    let show_profile = move || {
        let Some(pane) = weak.upgrade() else { return };
        let program = Profiled::of(program_of(&pane.filled()));
        profile_row.set_visible(program.is_some());
        let editor = matches!(program, Some(Profiled::Editor(_)));
        if editing.replace(Some(editor)) != Some(editor) {
            let settings = pane.env.settings.borrow();
            let mode = if editor { settings.editor_profile } else { settings.app_browser_profile };
            pane.profile.set_active_name(Some(mode.name()));
        }
    };
    show_profile();
    picker.on_picked(show_profile);
    let weak = Rc::downgrade(&pane);
    picker.on_run(move |command| {
        if let Some(pane) = weak.upgrade() {
            pane.launch(command);
        }
    });
    let (shown, open) = (leaf.downgrade(), env.open.clone());
    picker.on_open(move |command, elsewhere| {
        if let Some(leaf) = shown.upgrade() {
            open(leaf.upcast_ref(), command, elsewhere);
        }
    });
    pane.connect();
    leaf.upcast()
}

/// A pane for the windows of a program that started by itself, in a
/// terminal, and connected to Insulr (see `ambient`): `compositor` has its
/// connection, and `command` is what it was started as. The pane shows the
/// compositor once it has its size, which the windows waiting for a view
/// are then sized for; out of sight, where it gets none, they're sized for
/// `size`. With `focus` it takes the focus as it does. It closes once its
/// windows have, or the program goes without opening one.
pub fn adopted(env: &Env, compositor: &Compositor, command: &str, size: (i32, i32), focus: bool) -> gtk::Widget {
    let leaf = new(env, Kind::App, Some(command).filter(|command| !command.is_empty()), None);
    if let Some(pane) = pane_of(&leaf) {
        pane.adopt(compositor, size, focus);
    }
    leaf
}

/// Runs the terminal `words` start for the connection pane `leaf`, which
/// shows what this returns while it runs, as an application pane would: in
/// a workspace through `insulr workspace shell`, starting in `dir`, the pane
/// called `label` until the terminal sets a title. With `held`, it shows a
/// terminal that insulrd keeps running, here or on another machine. Once
/// nothing shows any more, `ended` says why, unless `stop_terminal`
/// stopped it first.
pub fn start_terminal(
    env: &Env,
    leaf: &gtk::Box,
    label: &str,
    words: &[String],
    dir: Option<String>,
    held: Option<Held>,
    ended: Rc<dyn Fn(Ended)>,
) -> gtk::Widget {
    let view = AppView::new();
    keep_grace(&view, &env.settings);
    let stack = gtk::Stack::builder().hexpand(true).vexpand(true).build();
    stack.add_named(&view, Some("view"));
    let in_pane = env.settings.borrow().fullscreen_in_pane;
    let pane = Rc::new(Pane {
        env: env.clone(),
        kind: Kind::Connection,
        dir,
        leaf: leaf.downgrade(),
        stack: stack.clone(),
        view: view.clone(),
        picker: None,
        command: RefCell::new(editor::command_line(words)),
        called: RefCell::default(),
        profile: adw::ToggleGroup::new(),
        note: gtk::Label::new(None),
        tail: Tail::new(),
        windows: gio::Menu::new(),
        window_moves: gio::Menu::new(),
        window_actions: gio::SimpleActionGroup::new(),
        moves_to: RefCell::default(),
        place: gtk::Label::new(None),
        fullscreen: RefCell::new(None),
        fullscreen_in_pane: gio::SimpleAction::new_stateful("fullscreen-in-pane", None, &in_pane.to_variant()),
        running: RefCell::new(None),
        status: Cell::new(None),
        had_window: Cell::new(false),
        seen_windows: RefCell::default(),
        kept: RefCell::new(None),
        shared: RefCell::new(None),
        asking: Cell::new(false),
        session: Some(Session { label: label.to_string(), ended, far: RefCell::default() }),
        adopted: RefCell::new(None),
        there: RefCell::new(None),
        runs: gtk::MenuButton::new(),
        hints: gtk::Label::new(None),
        said: RefCell::new(None),
        agents: gio::SimpleAction::new_stateful("agents", None, &false.to_variant()),
        agents_here: Cell::new(false),
        agents_mark: agents_mark(),
        agents_menu: gio::Menu::new(),
    });
    PANE_KEY.set(leaf, pane.clone());
    add_view(&view);
    panes::set_title(leaf.upcast_ref(), label.to_string().into(), &env.host);
    pane.connect();
    match held {
        Some(Held::Here(id, pid)) => {
            // The pane closing hangs up on it, as for `keep`, unless the
            // terminal has gone already.
            let kept = Rc::downgrade(&pane.keep(id, pid));
            leaf.connect_destroy(move |_| {
                if let Some(kept) = kept.upgrade() {
                    crate::terminal::hang_up(kept.id.clone());
                }
            });
        }
        Some(Held::There(far, saved)) => {
            crate::events::shows(leaf.upcast_ref(), &far.id);
            // The pane closing ends it there, as the built-in terminal's
            // does, unless it was let go, or Insulr is closing.
            let shown = Rc::downgrade(&far);
            leaf.connect_destroy(move |_| {
                if let Some(far) = shown.upgrade().filter(|_| !crate::terminal::leaving()) {
                    far.close();
                }
            });
            if let Some(session) = &pane.session {
                *session.far.borrow_mut() = Some((far, *saved));
            }
        }
        None => {}
    }
    let command = pane.command.borrow().clone();
    pane.run(&command, None);
    panes::sync_soon(leaf.upcast_ref());
    stack.upcast()
}

/// Stops the terminal `start_terminal` runs for the pane at `leaf`, which
/// goes on to show something else: hangs up on what insulrd keeps for it,
/// and closes its windows.
pub fn stop_terminal(leaf: &gtk::Widget) {
    if pane_of(leaf).is_none_or(|pane| pane.session.is_none()) {
        return;
    }
    let Some(pane) = PANE_KEY.take(leaf) else { return };
    if let Some(kept) = pane.kept.take() {
        crate::terminal::hang_up(kept.id.clone());
    }
    if let Some((far, _)) = pane.far_taken()
        && !crate::terminal::leaving()
    {
        far.close();
    }
    pane.set_fullscreen(false);
    close(&pane.view);
    panes::sync_soon(leaf);
}

/// Counts `view` among those whose programs quitting closes.
fn add_view(view: &AppView) {
    VIEWS.with(|v| {
        let mut v = v.borrow_mut();
        v.retain(|w| w.upgrade().is_some());
        v.push(view.downgrade());
    });
}

fn pane_of(leaf: &gtk::Widget) -> Option<Rc<Pane>> {
    PANE_KEY.get(leaf)
}

/// The mark in an application pane's header while agents may take
/// screenshots of it.
fn agents_mark() -> gtk::Button {
    gtk::Button::builder()
        .icon_name("preferences-desktop-remote-desktop-symbolic")
        .visible(false)
        .css_classes(["flat", "pane-button", "agents-allowed"])
        .build()
}

/// Whether the application pane at `leaf`, or a browser pane that runs a
/// browser in one, lets agents take screenshots of it: the person lets
/// them there, or in every such pane of its profile.
pub fn lets_agents(leaf: &gtk::Widget) -> bool {
    pane_of(leaf).is_some_and(|pane| pane.lets_agents())
}

/// Lets agents take screenshots of the pane at `leaf`, as its menu does,
/// once the person has said they may.
pub fn let_agents_in(leaf: &gtk::Widget) {
    if let Some(pane) = pane_of(leaf).filter(|pane| pane.needs_leave()) {
        pane.let_agents(true);
    }
}

/// Shows again whether agents may take screenshots of the pane at `leaf`,
/// as its profile's Preferences or its kind have changed.
pub fn show_agents(leaf: &gtk::Widget) {
    if let Some(pane) = pane_of(leaf) {
        pane.show_agents();
    }
}

/// The most of a program's output the launcher shows, in bytes and lines.
const TAIL_BYTES: u64 = 16 * 1024;
const TAIL_LINES: usize = 60;

/// What a program wrote last, which the launcher shows under the note that
/// says how it stopped, scrolled to its end.
struct Tail {
    scroller: gtk::ScrolledWindow,
    text: gtk::Label,
}

impl Tail {
    fn new() -> Tail {
        let text = gtk::Label::builder()
            .selectable(true)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            .yalign(0.0)
            .margin_start(8)
            .margin_end(8)
            .margin_top(6)
            .margin_bottom(6)
            .css_classes(["monospace", "caption"])
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .child(&text)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(180)
            .has_frame(true)
            .visible(false)
            .build();
        // Its end in sight, as each new text is laid out: once that's done,
        // since the view doesn't move while it's laid out.
        let adjustment = scroller.vadjustment();
        let to_end = |adjustment: &gtk::Adjustment| {
            let adjustment = adjustment.downgrade();
            glib::idle_add_local_once(move || {
                if let Some(adjustment) = adjustment.upgrade() {
                    adjustment.set_value(adjustment.upper() - adjustment.page_size());
                }
            });
        };
        adjustment.connect_upper_notify(to_end);
        adjustment.connect_page_size_notify(to_end);
        Tail { scroller, text }
    }

    /// Shows the end of `output`, unless it's empty.
    fn show(&self, output: &str) {
        let lines: Vec<&str> = output.trim_end().lines().collect();
        let shown = lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n");
        self.text.set_text(&shown);
        self.scroller.set_visible(!shown.trim().is_empty());
    }

    fn hide(&self) {
        self.scroller.set_visible(false);
        self.text.set_text("");
    }
}

/// What Kitty prints of its background as its settings make it, in the
/// words Ghostty's `+show-config` uses.
const KITTY_BACKGROUND: &str = "from kitty.cli import create_default_opts\n\
     o = create_default_opts()\n\
     c = o.background\n\
     print('background = #%02x%02x%02x' % (c.red, c.green, c.blue))\n\
     print('background-opacity = %s' % o.background_opacity)";

/// Gives `then` the background of the terminal `program` is, Ghostty or
/// Kitty, as its own settings make it, opacity and all: asked of it the
/// first time. None for another program, or one that doesn't say.
fn terminal_background(program: &str, then: impl FnOnce(Option<gdk::RGBA>) + 'static) {
    thread_local! {
        static KNOWN: RefCell<std::collections::HashMap<String, Option<gdk::RGBA>>> = RefCell::default();
    }
    let args: &[&str] = match base_name(program) {
        // defaults too, which it leaves out otherwise
        "ghostty" => &["+show-config", "--changes-only=false"],
        "kitty" => &["+runpy", KITTY_BACKGROUND],
        _ => return then(None),
    };
    if let Some(known) = KNOWN.with_borrow(|known| known.get(program).copied()) {
        return then(known);
    }
    let words: Vec<&std::ffi::OsStr> =
        std::iter::once(program).chain(args.iter().copied()).map(|w| w.as_ref()).collect();
    let flags = gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE;
    let program = program.to_string();
    let Ok(child) = crate::launch::launcher(flags).spawn(&words) else {
        KNOWN.with_borrow_mut(|known| known.insert(program, None));
        return then(None);
    };
    child.communicate_utf8_async(None, gio::Cancellable::NONE, move |result| {
        let color = result.ok().and_then(|(out, _)| out).and_then(|out| background_in(&out));
        KNOWN.with_borrow_mut(|known| known.insert(program, color));
        then(color);
    });
}

/// The background a terminal's settings, as Ghostty's `+show-config`
/// prints them, give it.
fn background_in(config: &str) -> Option<gdk::RGBA> {
    let value = |key: &str| {
        config.lines().find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then(|| value.trim())
        })
    };
    let mut color = gdk::RGBA::parse(value("background")?).ok()?;
    if let Some(opacity) = value("background-opacity").and_then(|o| o.parse::<f32>().ok()) {
        color.set_alpha(opacity.clamp(0.0, 1.0));
    }
    Some(color)
}

/// The program `command` starts.
fn program_of(command: &str) -> &str {
    command.split_whitespace().next().unwrap_or_default()
}

/// Says `text` on the launcher of the pane at `leaf`.
pub fn show_note(leaf: &gtk::Widget, text: &str) {
    if let Some(pane) = pane_of(leaf) {
        pane.show_note(text);
    }
}

/// Runs what the launcher of the pane at `leaf` has filled in, with `url`
/// added.
pub fn run(leaf: &gtk::Widget, url: Option<&str>) {
    if let Some(pane) = pane_of(leaf) {
        pane.run(&pane.filled(), url);
    }
}

/// Runs `command` in the pane at `leaf` as picked in its launcher, which
/// counts it among those run lately there.
pub fn launch(leaf: &gtk::Widget, command: &str) {
    if let Some(pane) = pane_of(leaf) {
        pane.launch(command);
    }
}

/// The command line the application pane at `leaf` was made to run, or
/// ran last.
pub fn command(leaf: &gtk::Widget) -> Option<String> {
    pane_of(leaf).map(|pane| pane.command.borrow().clone())
}

/// What the program of the application pane at `leaf` wrote to its
/// standard output and error, the last of it (see `Compositor::output`).
pub fn output(leaf: &gtk::Widget) -> Result<String, String> {
    let pane = pane_of(leaf).filter(|pane| pane.session.is_none());
    let Some(pane) = pane else {
        return Err("that isn't an application pane, whose program's output this prints".into());
    };
    Ok(pane.view.compositor().output(apps::OUTPUT_MOST))
}

/// Where the programs of the pane at `leaf` start, when it was given a
/// folder.
pub fn start_dir(leaf: &gtk::Widget) -> Option<String> {
    pane_of(leaf)?.dir.clone()
}

/// The connection whose machine the programs of the application pane at
/// `leaf` run on, when that isn't where the pane is.
pub fn there(leaf: &gtk::Widget) -> Option<Launch> {
    pane_of(leaf)?.there.borrow().clone()
}

/// The programs of the application pane at `leaf` run on the machine
/// `launch` reaches from now, with their windows still here (see
/// `insulr_core::remote`), or with `None`, where the pane is. One that
/// runs stays where it is.
pub fn set_there(leaf: &gtk::Widget, launch: Option<Launch>) {
    if let Some(pane) = pane_of(leaf).filter(|pane| pane.kind == Kind::App && pane.session.is_none()) {
        *pane.there.borrow_mut() = launch;
        pane.show_there();
    }
}

/// The processes the program shown in the pane at `leaf` started, while it
/// runs; an instance other panes show too is counted with each. For a
/// terminal showing one insulrd keeps, what runs there too. In the Kitty
/// or Ghostty a profile's terminal panes share, only what runs in this
/// pane's window, which a reading finds among the terminal's shells: the
/// terminal itself is counted with Insulr.
pub fn started(leaf: &gtk::Widget) -> usage::Started {
    let Some(pane) = pane_of(leaf).filter(|pane| pane.view.is_running()) else { return usage::Started::default() };
    let terminal = pane.terminal_pids();
    let kept = pane.kept_pid();
    match pane.shared.borrow().is_some() {
        true => usage::Started { shared: terminal, pids: kept.into_iter().collect() },
        false => usage::Started { shared: Vec::new(), pids: terminal.into_iter().chain(kept).collect() },
    }
}

/// Says that the command the pane at `leaf` is made to run shows terminal
/// `id`, which insulrd keeps running (see `terminal::kept_command`), with
/// `pid` its process there when that's known. Closing the pane then hangs
/// up on it, as closing a built-in terminal's pane does.
pub fn keep(leaf: &gtk::Widget, id: &str, pid: Option<i32>) {
    let Some(pane) = pane_of(leaf) else { return };
    pane.keep(id, pid);
    crate::events::shows(leaf, id);
    let id = id.to_string();
    leaf.connect_destroy(move |_| crate::terminal::hang_up(id.clone()));
}

/// Has the pane at `leaf` be called `title` while the command it's made to
/// run has no window with a title of its own: in a tab that hasn't been
/// shown, its terminal waits to be before it opens one.
pub fn call(leaf: &gtk::Widget, title: &str) {
    if let Some(pane) = pane_of(leaf) {
        *pane.called.borrow_mut() = title.to_string();
    }
}

/// What the terminal shown in the application pane at `leaf` is called, as
/// its command names it.
pub fn terminal_name(leaf: &gtk::Widget) -> Option<String> {
    Some(base_name(program_of(&pane_of(leaf)?.command.borrow())).to_string())
}

/// The id of the terminal insulrd is to keep running for the pane at
/// `leaf`, if the terminal it runs shows one.
pub fn kept(leaf: &gtk::Widget) -> Option<String> {
    pane_of(leaf)?.kept.borrow().as_ref().map(|kept| kept.id.clone())
}

/// `kept`, once insulrd has the terminal (see `terminal::kept_running`).
pub fn kept_running(leaf: &gtk::Widget) -> Option<String> {
    kept(leaf).filter(|_| pane_of(leaf).is_some_and(|pane| pane.kept_pid().is_some()))
}

/// When insulrd was known to have the terminal shown at `leaf`.
pub fn held_since(leaf: &gtk::Widget) -> Option<Instant> {
    pane_of(leaf)?.kept.borrow().as_ref()?.held.get()
}

/// Whether the terminal shown in the pane at `leaf` can take part in
/// Synchronize Input, for one that isn't the built-in one. `None` when it
/// shows none.
pub fn sharing(leaf: &gtk::Widget) -> Option<Sharing> {
    let pane = pane_of(leaf).filter(|pane| pane.kind != Kind::Editor)?;
    if pane.session.is_none() && !(pane.runs() && runs_terminal(leaf)) {
        return None;
    }
    Some(match typing::sharing(leaf) {
        // It waits for the terminal its profile's panes share.
        Sharing::Cannot if pane.asking.get() && pane.shows_kept() => Sharing::Away,
        sharing => sharing,
    })
}

/// The settings of the profile of the application pane `leaf`.
pub fn settings_of(leaf: &gtk::Widget) -> Option<Rc<RefCell<Settings>>> {
    pane_of(leaf).map(|pane| pane.env.settings.clone())
}

/// Says `text` in a toast, about the application pane `leaf`.
pub fn toast(leaf: &gtk::Widget, text: &str) {
    if let Some(pane) = pane_of(leaf) {
        (pane.env.toast)(text);
    }
}

/// Whether what runs in the terminal shown in the pane at `leaf` carries
/// on when its window closes with Insulr: insulrd has it, here or on
/// another machine, or a keeper has the terminal.
pub fn outlives_insulr(leaf: &gtk::Widget) -> bool {
    let insulrd_has = pane_of(leaf).is_some_and(|pane| pane.kept_pid().is_some() || pane.far().is_some());
    insulrd_has || kept_view(leaf).is_some()
}

/// The terminal of another machine's insulrd that the terminal run for
/// the connection pane `leaf` shows, if it shows one.
pub fn far(leaf: &gtk::Widget) -> Option<Rc<crate::far::Far>> {
    pane_of(leaf)?.far()
}

/// For the connection pane `leaf`, when the terminal it runs shows one
/// that another machine keeps: that machine's host, the terminal's id
/// there, and what makes the pane again (see `far::far_of`). An Insulr
/// that shows a host has that host's insulrd for its own.
pub fn far_saved(leaf: &gtk::Widget) -> Option<(String, String, crate::terminal::Saved)> {
    let pane = pane_of(leaf).filter(|_| crate::far::shown().is_none())?;
    let (far, saved) = pane.session.as_ref()?.far.borrow().clone()?;
    Some((far.host.clone(), far.id.clone(), saved))
}

/// Leaves the terminal of another machine that the connection pane `leaf`
/// shows running as its terminal here goes, and says which it is: for
/// what takes its place to show it again.
pub fn let_go(leaf: &gtk::Widget) -> Option<String> {
    pane_of(leaf)?.far_taken().map(|(far, _)| far.id.clone())
}

/// The browser shown in the pane at `leaf`, if it is an application pane
/// showing one.
pub fn running(leaf: &gtk::Widget) -> Option<Running> {
    pane_of(leaf).and_then(|p| p.running.borrow().clone())
}

/// The editor shown in the pane at `leaf`, when it's VS Code, VSCodium or
/// Zed, whose instance takes files to open (see `hand_to_editor`).
pub fn editor_shown(leaf: &gtk::Widget) -> Option<Editor> {
    match running(leaf)? {
        Running { program: Profiled::Editor(editor), instance } if instance.alive() => Some(editor),
        _ => None,
    }
}

/// Runs the editor shown in the pane at `leaf` again with `args`, which
/// its instance takes from it: a file to open, as `code --goto FILE:LINE`.
/// With `ended`, that's told how the run ended, as `code --wait` ends once
/// the file is closed. False when the pane shows no such editor.
pub fn hand_to_editor(leaf: &gtk::Widget, args: &[String], ended: Option<Box<dyn FnOnce(i32)>>) -> bool {
    let Some(running) = running(leaf).filter(|_| editor_shown(leaf).is_some()) else { return false };
    let mut words = running.instance.handoff.clone();
    words.extend(args.iter().cloned());
    let compositor = &running.instance.compositor;
    let pid = match compositor.spawn(&words, &[] as &[(&str, &str)], Some(glib::home_dir().as_path())) {
        Ok(pid) => pid,
        Err(e) => {
            eprintln!("insulr: couldn't run {}: {e}", words[0]);
            return false;
        }
    };
    if let Some(ended) = ended {
        let ended = RefCell::new(Some(ended));
        let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
        let (weak, own) = (compositor.downgrade(), handler.clone());
        let id = compositor.connect_exited(move |_, exited, status| {
            if exited != pid {
                return;
            }
            let once = ended.borrow_mut().take();
            if let Some(ended) = once {
                ended(status);
            }
            // After this handler has returned.
            let (weak, own) = (weak.clone(), own.clone());
            glib::idle_add_local_once(move || {
                if let (Some(compositor), Some(id)) = (weak.upgrade(), own.borrow_mut().take()) {
                    compositor.disconnect(id);
                }
            });
        });
        *handler.borrow_mut() = Some(id);
    }
    true
}

/// The xwayland-satellite that runs X11 programs in panes, while the
/// profile lets them run there and it's installed.
pub fn x11_satellite(settings: &Settings) -> Option<PathBuf> {
    settings.x11_in_panes.then(|| glib::find_program_in_path("xwayland-satellite")).flatten()
}

/// Whether the program in `leaf` has every key, Insulr's shortcuts too,
/// while its window has the keyboard.
pub fn program_has_keys(leaf: &gtk::Widget) -> bool {
    pane_of(leaf).is_some_and(|pane| pane.view.has_shortcuts())
}

/// For a pane whose program asks for every key: gives them to it, or takes
/// them back, and says which. `None` for the others.
pub fn toggle_program_keys(leaf: &gtk::Widget) -> Option<bool> {
    let pane = pane_of(leaf)?;
    if !pane.view.asks_for_shortcuts() {
        return None;
    }
    let on = pane.view.shortcuts_allowed() != Some(true);
    pane.view.allow_shortcuts(on);
    Some(on)
}

/// The sandbox the window `leaf` shows came from, through a security
/// context, as Flatpak's do.
pub fn sandbox(leaf: &gtk::Widget) -> Option<insulr_compositor::Sandbox> {
    sandbox_of(&pane_of(leaf)?.view)
}

fn sandbox_of(view: &AppView) -> Option<insulr_compositor::Sandbox> {
    let windows = view.windows();
    let shown = windows.iter().find(|w| w.shown).or(windows.first())?;
    shown.sandbox.clone()
}

/// Takes every key back from the program in `leaf`, when it has them.
pub fn take_back_program_keys(leaf: &gtk::Widget) {
    if let Some(pane) = pane_of(leaf).filter(|pane| pane.view.shortcuts_allowed() == Some(true)) {
        pane.view.allow_shortcuts(false);
    }
}

/// Whether the pane at `leaf` runs a program, or is about to.
pub fn runs(leaf: &gtk::Widget) -> bool {
    pane_of(leaf).is_some_and(|pane| pane.runs())
}

/// Whether a window of the program the pane at `leaf` runs shows there.
pub fn shows_window(leaf: &gtk::Widget) -> bool {
    pane_of(leaf).is_some_and(|pane| !pane.view.windows().is_empty())
}

/// Calls `then` with how the program the pane at `leaf` runs ended, once
/// nothing it started runs any more. False when it's no application pane,
/// or runs nothing.
pub fn when_stopped(leaf: &gtk::Widget, then: impl FnOnce(i32) + 'static) -> bool {
    let Some(pane) = pane_of(leaf).filter(|pane| pane.runs()) else { return false };
    let status = Rc::new(Cell::new(0));
    let last = status.clone();
    pane.view.connect_exited(move |_, _, exited| last.set(exited));
    let then = RefCell::new(Some(then));
    let weak = Rc::downgrade(&pane);
    pane.view.connect_notify_local(Some("running"), move |view, _| {
        if view.is_running() || weak.upgrade().is_some_and(|pane| pane.asking.get()) {
            return;
        }
        let once = then.borrow_mut().take();
        if let Some(then) = once {
            then(status.get());
        }
    });
    true
}

/// Whether the pane at `leaf` runs Ghostty, Kitty or Alacritty, or has
/// one filled in. Insulr's shortcuts treat it as a terminal pane.
pub fn runs_terminal(leaf: &gtk::Widget) -> bool {
    pane_of(leaf).is_some_and(|pane| is_terminal(program_of(&pane.current()), &pane.env.settings.borrow()))
}

/// Whether the pane at `leaf` is on its launcher with the program `command`
/// runs filled in.
pub fn ready(leaf: &gtk::Widget, command: &str) -> bool {
    pane_of(leaf).is_some_and(|pane| {
        !pane.view.is_running() && base_name(program_of(&pane.filled())) == base_name(program_of(command))
    })
}

/// Whether the pane at `leaf` shows the browser `command` runs, as an
/// instance Insulr started, which takes URLs (see `open_url`).
pub fn shows_browser(leaf: &gtk::Widget, command: &str) -> bool {
    running(leaf)
        .is_some_and(|r| matches!(r.program, Profiled::Browser(_)) && r.instance.kin == kin(program_of(command)))
}

/// Hands `url` to the program running in the pane at `leaf` when it's the
/// one `command` runs, by running `command` again with it in the pane: a
/// browser already running opens it in a tab or a window of its own.
pub fn run_again_with(leaf: &gtk::Widget, command: &str, url: &str) -> bool {
    let Some(pane) = pane_of(leaf) else { return false };
    if !pane.view.is_running() || program_of(&pane.command.borrow()) != program_of(command) {
        return false;
    }
    let mut words = split_words(command);
    words.push(url.into());
    let there = pane.there.borrow().clone();
    pane.spawn(words, pane.env.workspace.as_deref(), pane.dir.as_deref(), Vec::new(), there.as_ref());
    true
}

/// Opens `url` in the browser shown in the pane at `leaf`, as a new tab.
pub fn open_url(leaf: &gtk::Widget, url: &str) -> bool {
    let Some(pane) = pane_of(leaf) else { return false };
    let Some(running) = pane.running.borrow().clone() else { return false };
    if !pane.view.is_running() {
        return false;
    }
    let mut words = running.instance.handoff.clone();
    words.push(url.into());
    pane.spawn(words, running.instance.place.as_deref(), None, Vec::new(), running.instance.there.as_ref());
    true
}

/// What a terminal shown in the pane at `leaf` is running, when one of its
/// shells has started a program: that program's name. As with the built-in
/// terminal, it's busy while something other than the shell has the
/// terminal, and one opened for a program while that runs. An editor pane's
/// terminal is busy while its editor runs, as closing the terminal would
/// stop the editor without saving.
pub fn busy(leaf: &gtk::Widget) -> Option<String> {
    running_in(leaf, true)
}

/// `busy`, but for the program the pane was opened for.
pub fn busy_beside(leaf: &gtk::Widget) -> Option<String> {
    running_in(leaf, false)
}

/// `busy`, for the pane of what keeper `app` keeps, which another process
/// shows.
pub fn busy_elsewhere(app: &str, settings: &Settings) -> Option<String> {
    let info = apps::get(app)?;
    let kept = KeptApp::of(&info)?;
    if kept.kind == Kind::Editor && is_terminal(program_of(&kept.command), settings) {
        return Some(editor_in(&kept.command));
    }
    busy_shell(&usage::shells(&[info.pid], None), kept.opened_for.as_deref())
}

fn running_in(leaf: &gtk::Widget, own: bool) -> Option<String> {
    let pane = pane_of(leaf).filter(|pane| pane.view.is_running())?;
    let opened_for = panes::remembered_command(leaf).filter(|_| own);
    // As the insulrd there last said.
    if let Some(far) = pane.far() {
        return far.busy().or_else(|| far.opened_program(&opened_for?));
    }
    if pane.kind == Kind::Editor && runs_terminal(leaf) {
        // The editor insulrd runs, which the command here needn't name.
        if let Some(pid) = pane.kept_pid() {
            return Some(crate::terminal::program_name(pid).unwrap_or_default());
        }
        return Some(editor_in(&pane.command.borrow()));
    }
    // insulrd runs its shell, which isn't under the terminal here.
    if let Some(pid) = pane.kept_pid() {
        let opened = || crate::terminal::opened_program(pid, &opened_for?);
        return crate::terminal::foreground_program(pid).or_else(opened);
    }
    busy_shell(&pane.shells(), opened_for.as_deref())
}

/// The name of the editor that `command` has a terminal run, or an empty
/// one when there's none Insulr knows.
fn editor_in(command: &str) -> String {
    let words = glib::shell_parse_argv(command).unwrap_or_default();
    let editor = words.iter().map(|w| w.to_string_lossy()).find(|w| editor::of(w).is_some());
    editor.map(|w| w.rsplit('/').next().unwrap_or(&w).to_string()).unwrap_or_default()
}

/// What `shells`, a terminal's, run: the name of the first program one has
/// started, else of the command `opened_for` the terminal was opened for.
fn busy_shell(shells: &[usage::Shell], opened_for: Option<&[String]>) -> Option<String> {
    if let Some(shell) = shells.iter().find(|s| s.foreground > 0 && s.foreground != s.pid) {
        return Some(crate::terminal::program_name(shell.foreground).unwrap_or_default());
    }
    let opened_for = opened_for?;
    shells.iter().find_map(|shell| crate::terminal::opened_program(shell.pid, opened_for))
}

/// Where a pane split from the pane at `leaf` starts, when a terminal shows
/// there: the directory of the shell that last read what was typed, as each
/// of the terminal's tabs and splits has a shell of its own. From an editor
/// pane, else the folder the editor started on.
pub fn directory(leaf: &gtk::Widget) -> Option<String> {
    let pane = pane_of(leaf)?;
    if let Some(pid) = pane.kept_pid() {
        let dir = match pane.kind {
            Kind::Editor => crate::terminal::editor_directory(pid),
            _ => std::fs::read_link(format!("/proc/{pid}/cwd")).ok().and_then(|dir| dir.to_str().map(String::from)),
        };
        return dir.or_else(|| (pane.kind == Kind::Editor).then(|| pane.dir.clone()).flatten());
    }
    let shells = if pane.view.is_running() { pane.shells() } else { Vec::new() };
    let last_input = |pid: i32| std::fs::metadata(format!("/proc/{pid}/fd/0")).and_then(|m| m.accessed()).ok();
    let shell = shells.iter().max_by_key(|s| last_input(s.pid));
    let dir = shell.and_then(|shell| match pane.kind {
        // the editor, in place of a shell
        Kind::Editor => crate::terminal::editor_directory(shell.pid),
        _ => std::fs::read_link(format!("/proc/{}/cwd", shell.pid)).ok()?.to_str().map(String::from),
    });
    dir.or_else(|| (pane.kind == Kind::Editor).then(|| pane.dir.clone()).flatten())
}

/// Ask every program shown in `windows`, or in a window of one of theirs
/// (a pane's fullscreen one), to close its windows, keeping the application
/// alive until they have or the grace period is over. For closing windows.
pub fn close_in(windows: &[gtk::Window]) {
    let views: Vec<AppView> = VIEWS.with(|v| v.borrow().iter().filter_map(|w| w.upgrade()).collect());
    for view in views {
        let Some(root) = view.root().and_downcast::<gtk::Window>() else { continue };
        if windows.iter().any(|w| *w == root || root.transient_for().as_ref() == Some(w)) {
            close(&view);
        }
    }
}

/// Closes the windows the application pane `leaf` shows, as closing the
/// pane would, if it is one.
pub fn close_program(leaf: &gtk::Widget) {
    if let Some(pane) = pane_of(leaf) {
        close(&pane.view);
    }
}

/// Whether the application pane `leaf` shows windows of a program that
/// closing the pane asks to close them first, as it may have a question of
/// its own, such as whether to save. A terminal's shells are asked about by
/// Insulr (see `busy`), and a pane closed already has nothing left to ask.
pub fn may_ask(leaf: &gtk::Widget) -> bool {
    pane_of(leaf).is_some_and(|pane| {
        let terminal = pane.session.is_some() || pane.kind == Kind::Terminal || runs_terminal(leaf);
        !terminal && !pane.view.windows().is_empty() && !CLOSING.with(|c| c.borrow().0.contains(&pane.view))
    })
}

/// Asks the program shown in the application pane `leaf` to close its
/// windows there, and leaves it to the program whether it does.
pub fn ask_to_close(leaf: &gtk::Widget) {
    if let Some(pane) = pane_of(leaf) {
        pane.view.ask_to_close();
    }
}

/// What runs the program in the application pane `leaf`, the same for every
/// pane with windows of that program.
pub fn compositor_of(leaf: &gtk::Widget) -> Option<Compositor> {
    Some(pane_of(leaf)?.view.compositor())
}

/// What the program in the application pane `leaf` is called.
pub fn program_in(leaf: &gtk::Widget) -> Option<String> {
    Some(launcher_label(&pane_of(leaf)?.current()))
}

/// Close a view's windows, keeping the view (and the application) alive
/// meanwhile. The programs are stopped when no other view shows them.
fn close(view: &AppView) {
    if !view.is_running() || CLOSING.with(|c| c.borrow().0.contains(view)) {
        return;
    }
    // Insulr is closing: the keeper keeps the program for the next one.
    if crate::terminal::leaving() && view.compositor().keeper().is_some() {
        return;
    }
    CLOSING.with(|c| {
        let mut c = c.borrow_mut();
        c.0.push(view.clone());
        if c.1.is_none() {
            c.1 = gio::Application::default().map(|app| app.hold());
        }
    });
    view.connect_notify_local(Some("running"), |view, _| {
        if !view.is_running() {
            forget(view);
        }
    });
    let grace = grace_of(view);
    view.close(grace);
    // Give up waiting a little after the program is stopped.
    let weak = view.downgrade();
    glib::timeout_add_local_once(grace + Duration::from_secs(3), move || {
        if let Some(view) = weak.upgrade() {
            forget(&view);
        }
    });
}

/// On a view: the settings of the profile its pane belongs to, which say
/// how long its program has to close once the pane has gone.
const GRACE_FROM: Key<std::rc::Weak<RefCell<Settings>>> = Key::new("insulr-app-settings");

fn keep_grace(view: &AppView, settings: &Rc<RefCell<Settings>>) {
    GRACE_FROM.set(view, Rc::downgrade(settings));
}

/// How long `view`'s program has to close its windows before it's stopped.
fn grace_of(view: &AppView) -> Duration {
    let settings = GRACE_FROM.get(view).and_then(|kept| kept.upgrade());
    settings.map_or(GRACE, |s| Duration::from_secs(s.borrow().app_stop_seconds.clamp(1, 600).into()))
}

fn forget(view: &AppView) {
    CLOSING.with(|c| {
        let mut c = c.borrow_mut();
        c.0.retain(|v| v != view);
        if c.0.is_empty() {
            c.1 = None;
        }
    });
}

/// `workspace`, when what's started in it is started through `insulr workspace
/// shell`, which gives it the workspace's directory and variables. Those of a
/// host this Insulr shows are on that machine, while its applications run
/// here, as they do in its Host view.
pub fn workspace_here(workspace: Option<&str>) -> Option<&str> {
    workspace.filter(|_| crate::far::shown().is_none())
}

impl Pane {
    /// Says that the command it runs shows terminal `id`, which insulrd
    /// keeps running, with `pid` its process there, else asks insulrd for
    /// that.
    fn keep(&self, id: &str, pid: Option<i32>) -> Rc<Kept> {
        let held = Cell::new(pid.map(|_| Instant::now()));
        let kept = Rc::new(Kept { id: id.to_string(), pid: Cell::new(pid), held });
        *self.kept.borrow_mut() = Some(kept.clone());
        if pid.is_none() {
            // The terminal takes a moment to start what asks insulrd for it,
            // and in a tab that isn't shown, it waits until that is.
            let (kept, leaf) = (kept.clone(), self.leaf.clone());
            glib::spawn_future_local(async move {
                loop {
                    kept.pid.set(crate::terminal::held_pid(kept.id.clone()).await);
                    let pane = leaf.upgrade().and_then(|leaf| pane_of(leaf.upcast_ref()));
                    let Some(pane) = pane.filter(|_| Rc::strong_count(&kept) > 1) else { break };
                    if kept.pid.get().is_some() {
                        kept.held.set(Some(Instant::now()));
                        // The windows insulrd keeps have the pane from now on.
                        crate::events::look_soon();
                        break;
                    }
                    if !pane.may_attach(&kept.id) {
                        break;
                    }
                }
            });
        }
        kept
    }

    /// Whether insulrd may still be asked for terminal `id` by what the
    /// terminal here runs, which it may have yet to start (see
    /// `terminal::held_pid_from`).
    fn may_attach(&self, id: &str) -> bool {
        if !self.runs() {
            return false;
        }
        let shells = if self.view.is_mapped() { self.shells() } else { Vec::new() };
        shells.is_empty() || shells.iter().any(|shell| crate::terminal::attaches(shell.pid, id))
    }

    /// Whether a program it starts runs under a keeper (see `KeptApp`): in
    /// a profile that keeps its panes, but for a terminal that shows a
    /// shell insulrd keeps, or runs for a connection pane, which the next
    /// Insulr runs again to show insulrd's shells.
    fn keeps(&self) -> bool {
        self.session.is_none() && self.kept.borrow().is_none() && self.env.settings.borrow().keep_panes
    }

    /// Its program runs, or it waits for the terminal its profile's panes
    /// share to listen, which it asks for a window once it does.
    fn runs(&self) -> bool {
        self.view.is_running() || self.asking.get()
    }

    /// The process insulrd runs for the terminal shown here, when it keeps
    /// one and has said which.
    fn kept_pid(&self) -> Option<i32> {
        self.kept.borrow().as_ref().and_then(|kept| kept.pid.get())
    }

    /// The terminal of another machine that the terminal run here shows.
    fn far(&self) -> Option<Rc<crate::far::Far>> {
        self.session.as_ref()?.far.borrow().as_ref().map(|(far, _)| far.clone())
    }

    /// The same, which it no longer shows from now on.
    fn far_taken(&self) -> Option<(Rc<crate::far::Far>, crate::terminal::Saved)> {
        self.session.as_ref()?.far.take()
    }

    /// The processes of the programs its compositor started that still
    /// run: the terminal shown here, when one is.
    fn terminal_pids(&self) -> Vec<i32> {
        self.view.compositor().pids().into_iter().map(|pid| pid as i32).collect()
    }

    /// The shells of the terminal shown here (see `usage::shells`). The
    /// Kitty or Ghostty the profile's terminal panes share has every
    /// one's: this pane's are those started with its number as
    /// `INSULR_PANE`.
    fn shells(&self) -> Vec<usage::Shell> {
        let terminal = self.terminal_pids();
        if self.shared.borrow().is_none() {
            return usage::shells(&terminal, None);
        }
        match self.leaf.upgrade().and_then(|leaf| panes::id(leaf.upcast_ref())) {
            Some(id) => usage::shells(&terminal, Some(id)),
            None => Vec::new(),
        }
    }

    fn connect(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.view.connect_notify_local(Some("title"), move |_, _| {
            if let Some(pane) = weak.upgrade() {
                pane.retitle();
            }
        });
        if let Some(leaf) = self.leaf.upgrade() {
            let weak = Rc::downgrade(self);
            panes::set_running(leaf.upcast_ref(), Rc::new(move || weak.upgrade()?.running()));
        }
        let weak = Rc::downgrade(self);
        self.view.connect_windows_changed(move |view| {
            if let Some(pane) = weak.upgrade() {
                if !view.windows().is_empty() {
                    pane.had_window.set(true);
                }
                pane.stack_new_windows();
                pane.update_windows();
            }
            crate::window::closing::look_soon();
        });
        let weak = Rc::downgrade(self);
        self.view.connect_notify_local(Some("fullscreen"), move |view, _| {
            if let Some(pane) = weak.upgrade() {
                pane.set_fullscreen(view.is_fullscreen());
            }
        });
        let weak = Rc::downgrade(self);
        self.view.connect_shortcuts_changed(move |_| {
            if let Some(pane) = weak.upgrade() {
                pane.shortcuts_changed();
            }
        });
        // A pane shown again is told as it's made, before it has its place.
        let weak = Rc::downgrade(self);
        self.view.connect_attention(move |_| {
            let weak = weak.clone();
            glib::idle_add_local_once(move || {
                if let Some(pane) = weak.upgrade() {
                    pane.wants_attention();
                }
            });
        });
        // Changed while a window is fullscreen, it moves there at once.
        let weak = Rc::downgrade(self);
        self.fullscreen_in_pane.connect_state_notify(move |_| {
            if let Some(pane) = weak.upgrade() {
                pane.set_fullscreen(pane.view.is_fullscreen());
            }
        });
        let weak = Rc::downgrade(self);
        self.view.connect_exited(move |_, _pid, status| {
            if let Some(pane) = weak.upgrade() {
                pane.status.set(Some(status));
            }
        });
        let weak = Rc::downgrade(self);
        self.view.connect_notify_local(Some("running"), move |view, _| {
            let Some(pane) = weak.upgrade() else { return };
            if let Some(leaf) = pane.leaf.upgrade() {
                panes::sync_soon(leaf.upcast_ref());
            }
            if !view.is_running() {
                pane.stopped();
                crate::window::closing::look_soon();
            } else if !view.windows().is_empty() {
                // windows moved here from another pane
                pane.showing();
            }
        });
        // A pane that leaves the window for good (closed, its tab or
        // workspace closed) lets its program close its windows first. Moving
        // a pane takes it out and puts it back at once; dragging its tab to
        // another window, once the tab lands.
        let weak = Rc::downgrade(self);
        let leaf = self.leaf.clone();
        self.view.connect_unrealize(move |view| {
            // The pane state goes with the leaf, so hold the view itself.
            let view = view.clone();
            let (weak, leaf) = (weak.clone(), leaf.clone());
            glib::idle_add_local_once(move || {
                crate::window::after_tab_drag(move || {
                    let fullscreen = weak.upgrade().is_some_and(|p| p.fullscreen.borrow().is_some());
                    let gone = leaf.upgrade().is_none_or(|leaf| leaf.root().is_none());
                    if gone && !fullscreen {
                        close(&view);
                    }
                });
            });
        });
        // One in a tab that was never shown was never realized.
        if let Some(leaf) = self.leaf.upgrade() {
            let view = self.view.clone();
            leaf.connect_destroy(move |_| {
                close(&view);
                crate::window::closing::look_soon();
            });
        }
    }

    /// Its program asks for attention, which does what a bell does in a
    /// built-in terminal, by the same settings: marks the pane, or flashes
    /// it in sight, and out of sight can say so on the desktop. Nothing for
    /// the pane in use.
    fn wants_attention(&self) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        let leaf: &gtk::Widget = leaf.upcast_ref();
        crate::events::attention(leaf);
        let in_use = match &*self.fullscreen.borrow() {
            Some(window) => window.is_active(),
            None => crate::agents::attended(leaf),
        };
        if in_use {
            return;
        }
        let (bell, tell) = {
            let settings = self.env.settings.borrow();
            (settings.terminal_bell, settings.notify_bell)
        };
        let told = tell && notify::out_of_sight(leaf);
        if told {
            notify::send(leaf, history::Kind::Bell, &ATTENTION.get(), &notify::pane_label(leaf));
        }
        if bell == Bell::Off {
            return;
        }
        if panes::in_sight(leaf) {
            panes::flash(leaf);
        } else {
            notify::note(leaf, &ATTENTION.get());
            (self.env.on_output)(leaf);
        }
        if !told {
            notify::say_marked(leaf, &ATTENTION.get());
        }
        if bell == Bell::Sound
            && let Some(display) = gdk::Display::default()
        {
            display.beep();
        }
    }

    /// Shows the program that connected by itself, whose connection
    /// `compositor` has, in place of the launcher (see `adopted`).
    fn adopt(self: &Rc<Self>, compositor: &Compositor, size: (i32, i32), focus: bool) {
        *self.adopted.borrow_mut() = Some(compositor.clone());
        self.status.set(None);
        self.had_window.set(false);
        self.note.set_visible(false);
        self.tail.hide();
        self.stack.set_visible_child_name("view");
        // The program going without a window here closes the pane; with
        // one, the pane closes as the window does.
        let weak = Rc::downgrade(self);
        compositor.connect_notify_local(Some("adopted"), move |compositor, _| {
            let Some(pane) = weak.upgrade() else { return };
            let shown = pane.adopted.borrow().as_ref() == Some(compositor);
            if shown && compositor.adopted() == 0 && !pane.view.is_running() {
                pane.adopted.take();
                pane.close_soon();
            }
        });
        // The view shows the compositor once the pane has its size, which
        // the windows waiting are then sized for; or after a moment out of
        // sight, where it gets none, when they're sized for `size`.
        let attached = Rc::new(Cell::new(false));
        let (done, waiting) = (attached.clone(), compositor.clone());
        when_sized(&self.view, move |view, shown| {
            done.set(true);
            match view.set_compositor(&waiting) {
                true if !shown => view.assume_size(size.0, size.1),
                true if focus => _ = view.grab_focus(),
                _ => {}
            }
        });
        // A pane closed before then leaves those windows waiting for a
        // view for good, so the program is hung up on, as one that won't
        // close its windows is.
        if let Some(leaf) = self.leaf.upgrade() {
            let compositor = compositor.clone();
            leaf.connect_destroy(move |_| {
                if !attached.get() {
                    compositor.hang_up();
                }
            });
        }
    }

    /// What the launcher has filled in, which Enter there would run: the
    /// command the pane was made to run or ran last, while that's still
    /// what's typed there, else the program picked in its list, or what's
    /// typed.
    fn filled(&self) -> String {
        let command = self.command.borrow().clone();
        let Some(picker) = &self.picker else { return command };
        if !command.is_empty() && picker.entry.text().trim() == command.trim() {
            return command;
        }
        picker.command().unwrap_or(command)
    }

    /// The command the pane runs, or on its launcher, would.
    fn current(&self) -> String {
        if self.view.is_running() { self.command.borrow().clone() } else { self.filled() }
    }

    /// Runs `command`, picked in the launcher, and counts it among those
    /// run lately where the pane is.
    fn launch(self: &Rc<Self>, command: &str) {
        if !self.view.is_running()
            && let Some(picker) = &self.picker
        {
            picker.used(command);
        }
        self.run(command, None);
    }

    /// Runs the command line `text`, with `url` added.
    fn run(self: &Rc<Self>, text: &str, url: Option<&str>) {
        if self.view.is_running() || self.asking.get() {
            self.stack.set_visible_child_name("view");
            return;
        }
        if text.trim().is_empty() {
            return;
        }
        if self.command.replace(text.to_string()) != text {
            self.called.take();
        }
        // Another command than the one that shows the terminal insulrd
        // keeps: the pane is for something else now.
        if self.kept.borrow().as_ref().is_some_and(|kept| !text.contains(&kept.id)) {
            self.kept.take();
        }
        let words = match glib::shell_parse_argv(text) {
            Ok(words) => words.into_iter().map(|w| w.to_string_lossy().into_owned()).collect::<Vec<_>>(),
            Err(e) => {
                self.show_note(&e.to_string());
                return;
            }
        };
        let program = words.first().and_then(|w| Profiled::of(w));
        let mode = AppProfile::from_name(&self.profile.active_name().unwrap_or_default());
        // On another machine there's no terminal of the profile's to share,
        // none of insulrd's to show, and no telling what runs outside
        // Insulr.
        let there = self.there.borrow().clone();
        let words = match &there {
            Some(_) => with_profile_there(words, self.env.workspace.as_deref(), &self.env.profile, mode),
            None => with_profile(words, self.env.workspace.as_deref(), &self.env.profile, mode),
        };
        let shared = shared_terminal(&words, &self.env.settings.borrow())
            .filter(|(terminal, _)| *terminal != Terminal::Ghostty || !ghostty_alone(&words[0]))
            .filter(|_| there.is_none());
        if let Some((terminal, command)) = shared {
            self.ask_shared(terminal, &words[0], command);
            return;
        }
        let mut words = match &there {
            Some(_) => words,
            None => with_terminal(words, self.kept.borrow().is_some(), &self.started_env()),
        };
        let handoff = handoff(&words);
        let kin = kin(&words[0]);
        if let Some(program) = program {
            let far = there.as_ref().map(|there| there.command.as_str());
            let found = find_instance(program, &kin, &handoff[1..], far)
                .or_else(|| kept_instance(program, &kin, &handoff[1..], far));
            if let Some(instance) = found {
                self.join(&instance, &words, url);
                return;
            }
            if there.is_none() && handoff.len() == 1 && in_use(&words[0]) {
                self.show_note(&gettext!(
                    // Translators: {program} stands for a program's name.
                    "{program} is already open with its default profile outside Insulr. Close it, or use a profile \
                     of Insulr's.",
                    program = label(&words[0]),
                ));
                return;
            }
        }
        // A new instance gets a compositor of its own, in a keeper when it's
        // to outlive Insulr.
        if self.keeps() {
            let kept = KeptApp {
                app: crate::APP_ID.to_string(),
                profile: self.env.profile.clone(),
                workspace: self.env.workspace.clone(),
                kind: self.kind,
                command: text.to_string(),
                dir: self.dir.clone(),
                there: there.clone(),
                handoff: if program.is_some() { handoff.clone() } else { Vec::new() },
                kin: kin.clone(),
                opened_for: self.leaf.upgrade().and_then(|leaf| panes::remembered_command(leaf.upcast_ref())),
                pane_type: self.leaf.upgrade().and_then(|leaf| panes::remembered_type(leaf.upcast_ref())),
            };
            let compositor = Compositor::kept(&words, &serde_json::to_string(&kept).unwrap_or_default());
            let compositor = match compositor.keeper() {
                Some(_) => {
                    KEPT.with(|k| k.borrow_mut().push(compositor.downgrade()));
                    compositor
                }
                None => Compositor::new(),
            };
            if !self.view.set_compositor(&compositor) {
                return;
            }
        } else {
            // Not the one it has while that runs something, nor when that
            // has no socket: it stopped, or couldn't be made, as while
            // Insulr can open no more files.
            let compositor = self.view.compositor();
            let usable = !compositor.is_running() && compositor.socket_name().is_some();
            if !usable && !self.view.set_compositor(&Compositor::new()) {
                return;
            }
        }
        if there.is_none() {
            prepare_profile(&words);
        }
        let place = self.env.workspace.clone();
        let instance = program.map(|program| {
            register(Instance {
                program,
                kin: kin.clone(),
                profile: handoff[1..].to_vec(),
                compositor: self.view.compositor(),
                place: place.clone(),
                there: there.clone(),
                handoff,
            })
        });
        *self.running.borrow_mut() = instance.map(|instance| Running { program: instance.program, instance });
        words.extend(url.map(String::from));
        self.starting();
        // VS Code and Zed start their main process in a session of its own
        // and exit; until its window shows, the pane waits for it.
        if matches!(program, Some(Profiled::Editor(_))) {
            self.view.expect_window();
        }
        let ticket = self.ticket().into_iter().collect();
        self.spawn(words, place.as_deref(), self.dir.as_deref(), ticket, there.as_ref());
    }

    /// A new window of a browser or editor already running, in this pane:
    /// a browser's opening the pages `words` name and `url`, an editor's
    /// opening what `words` would. An editor's window opening a folder
    /// another pane's window has open would only bring that one forward, so
    /// it opens nothing instead.
    fn join(self: &Rc<Self>, instance: &Rc<Instance>, words: &[String], url: Option<&str>) {
        let open = match instance.program {
            Profiled::Browser(_) => pages(words).into_iter().chain(url.map(String::from)).collect(),
            Profiled::Editor(_) => {
                let elsewhere: Vec<String> = instance
                    .compositor
                    .views()
                    .iter()
                    .filter(|v| *v != &self.view && !v.windows().is_empty())
                    .filter_map(|v| panes::leaf_of(v.upcast_ref()).and_then(|l| pane_of(&l)))
                    .flat_map(|p| opened(&glib::shell_parse_argv(p.command.borrow().as_str()).unwrap_or_default()))
                    .collect();
                opened(words).into_iter().filter(|w| !elsewhere.contains(w)).collect::<Vec<_>>()
            }
        };
        if !self.view.set_compositor(&instance.compositor) {
            return;
        }
        let token = self.view.expect_window();
        let mut words = instance.handoff.clone();
        words.push(instance.program.new_window().into());
        words.extend(open);
        *self.running.borrow_mut() = Some(Running { program: instance.program, instance: instance.clone() });
        self.starting();
        let token = vec![("XDG_ACTIVATION_TOKEN".into(), token)];
        self.spawn(words, instance.place.as_deref(), None, token, instance.there.as_ref());
    }

    /// A window of the Kitty or Ghostty the profile's terminal panes share
    /// (see `Shared`), running `command`, or Kitty's shell for none. It's
    /// asked for once the pane shows and that terminal listens; the first
    /// pane to ask starts it.
    fn ask_shared(self: &Rc<Self>, terminal: Terminal, program: &str, command: Vec<String>) {
        let shared = shared_for(terminal, &self.env.profile, program);
        if !self.view.set_compositor(&shared.compositor) {
            return;
        }
        if terminal == Terminal::Ghostty {
            // Ghostty's windows' programs get its environment, DISPLAY too.
            shared.compositor.set_x11(x11_satellite(&self.env.settings.borrow()));
        }
        self.running.take();
        *self.shared.borrow_mut() = Some(shared.clone());
        self.asking.set(true);
        self.starting();
        let weak = Rc::downgrade(self);
        when_mapped(&self.view, move || {
            let Some(pane) = weak.upgrade() else { return };
            if shared.gone() {
                // it stopped before this pane showed: the next one, then
                pane.asking.set(false);
                pane.shared.take();
                let command = pane.command.borrow().clone();
                return pane.run(&command, None);
            }
            let asked = Rc::downgrade(&shared);
            shared.when_ready(move |ready| {
                let (Some(pane), Some(shared)) = (weak.upgrade(), asked.upgrade()) else { return };
                pane.asking.set(false);
                match (ready, shared.terminal) {
                    (true, Terminal::Ghostty) => pane.ask_ghostty(&shared, command),
                    (true, _) => pane.ask_kitty(&shared, command),
                    (false, _) => pane.shared_failed(&shared),
                }
            });
        });
    }

    /// Asks `ghostty`, which listens, for a window running `command`, with
    /// the activation token that brings the window here, which Ghostty
    /// passes on as it creates the window. Should Ghostty refuse, the pane
    /// stops waiting for it, and says it didn't open a window.
    fn ask_ghostty(&self, ghostty: &Shared, command: Vec<String>) {
        // Every window of the shared Ghostty is new and parentless, so only
        // the token tells them apart.
        let token = self.view.expect_activated_window();
        let bus = match gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) {
            Ok(bus) => bus,
            Err(e) => {
                eprintln!("insulr: no session bus to ask {} for a window: {e}", ghostty.program);
                return self.view.stop_expecting();
            }
        };
        let args = self.ghostty_window(command);
        let platform = glib::VariantDict::new(None);
        platform.insert_value("activation-token", &token.to_variant());
        let parameters = glib::Variant::tuple_from_iter([
            GHOSTTY_NEW_WINDOW.to_variant(),
            vec![args.to_variant()].to_variant(),
            platform.end(),
        ]);
        let view = self.view.downgrade();
        let program = ghostty.program.clone();
        bus.call(
            Some(&ghostty.group),
            &object_path(&ghostty.group),
            "org.gtk.Actions",
            "Activate",
            Some(&parameters),
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            SHARED_START.as_millis() as i32,
            None::<&gio::Cancellable>,
            move |reply| {
                if let Err(e) = reply {
                    eprintln!("insulr: {program} didn't open a window: {e}");
                    if let Some(view) = view.upgrade() {
                        view.stop_expecting();
                    }
                }
            },
        );
    }

    /// What a pane asks the shared Ghostty for to run `command` (see
    /// `ghostty_args`): with what the programs this pane starts get, as
    /// `spawn` gives them, and in a workspace through `insulr workspace shell`.
    fn ghostty_window(&self, command: Vec<String>) -> Vec<String> {
        let mut env = self.leaf.upgrade().map(|leaf| panes::program_env(leaf.upcast_ref())).unwrap_or_default();
        let workspace = self.env.workspace.as_deref();
        env.extend(crate::opener::env(&self.env.settings.borrow(), workspace.is_some()));
        env.extend(self.started_env().into_iter().chain(self.ticket()));
        let mut cwd = glib::home_dir();
        let command = match workspace_here(workspace) {
            Some(workspace) => {
                let mut words =
                    vec![crate::terminal::insulr_path(), "workspace".into(), "shell".into(), workspace.to_string()];
                if let Some(dir) = &self.dir {
                    words.extend(["--directory".into(), dir.clone()]);
                }
                words.push("--".into());
                words.extend(command);
                words
            }
            None => {
                env.extend(workspace.map(|name| ("INSULR_WORKSPACE".into(), name.into())));
                if let Some(dir) = self.dir.as_deref().filter(|d| Path::new(d).is_dir()) {
                    cwd = dir.into();
                    // so shells keep the path as it was given, through symlinks
                    env.push(("PWD".into(), dir.into()));
                }
                command
            }
        };
        ghostty_args(&cwd, &env, command)
    }

    /// Asks `kitty`, which listens, for a window running `command`. Its app
    /// id says which pane asked, and the activation token does too should
    /// Kitty not set it.
    fn ask_kitty(&self, kitty: &Shared, command: Vec<String>) {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let class = format!("insulr-kitty-{}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let token = self.view.expect_window_with_app_id(&class);
        let mut words = vec![kitty.program.clone(), "--single-instance".into(), "--instance-group".into()];
        words.extend([kitty.group.clone(), "--class".into(), class]);
        words.extend(command);
        // Kitty lays the environment of what asks over its own for the
        // window's program, so that program gets what this has, and what
        // asks only talks to the Kitty that runs.
        let mut env = vec![("XDG_ACTIVATION_TOKEN".into(), token)];
        env.extend(self.started_env().into_iter().chain(self.ticket()));
        self.spawn(words, self.env.workspace.as_deref(), self.dir.as_deref(), env, None);
    }

    /// What a terminal run here gives the programs it starts, in a profile
    /// whose terminals show the programs they start in panes: the display
    /// those connect to, in place of this pane's (see
    /// `ambient::pane_terminal_env`).
    fn started_env(&self) -> Vec<(String, String)> {
        match self.env.settings.borrow().programs_in_panes {
            true => crate::ambient::pane_terminal_env(),
            false => Vec::new(),
        }
    }

    /// Whether the terminal it runs shows one that insulrd keeps, here or on
    /// another machine.
    fn shows_kept(&self) -> bool {
        self.kept.borrow().is_some() || self.far().is_some()
    }

    /// What such a terminal's environment has more, for its attach to share
    /// what's typed there (see `typing`). It's made anew each time one is
    /// run.
    fn ticket(&self) -> Option<(String, String)> {
        let leaf = self.leaf.upgrade().filter(|_| self.shows_kept())?;
        typing::ticket(leaf.upcast_ref())
    }

    /// The shared terminal this pane asked for a window didn't start, or
    /// stopped before it listened. A Ghostty that turned out to open no
    /// windows when asked gives way to one of the pane's own.
    fn shared_failed(self: &Rc<Self>, shared: &Shared) {
        self.shared.take();
        if shared.terminal == Terminal::Ghostty && ghostty_alone(&shared.program) {
            let command = self.command.borrow().clone();
            return self.run(&command, None);
        }
        let name = base_name(&shared.program);
        let text = match shared.ended.get() {
            Some(status) if !succeeded(status) => status_text(name, status),
            _ => gettext!("{program} didn't start.", program = name),
        };
        if let Some(session) = &self.session {
            return (session.ended)(Ended::Failed(text));
        }
        self.stack.set_visible_child_name("launcher");
        self.show_note(&text);
        self.retitle();
    }

    /// The launcher gives way to the program.
    fn starting(&self) {
        self.status.set(None);
        self.had_window.set(false);
        self.note.set_visible(false);
        self.tail.hide();
        self.stack.set_visible_child_name("view");
        let terminal = is_terminal(program_of(&self.command.borrow()), &self.env.settings.borrow());
        self.view.keep_keys(terminal);
        self.view.grab_focus();
        self.retitle();
        self.update_place();
    }

    /// Starts `words` in the view, inside `workspace` when there is one, in
    /// `dir` when it's there. With `there`, they run on the machine that
    /// connection reaches, in `dir` there: what starts here is `insulr
    /// connection run`, which carries their windows to the view and ends
    /// as they do.
    fn spawn(
        &self,
        words: Vec<String>,
        workspace: Option<&str>,
        dir: Option<&str>,
        mut env: Vec<(String, String)>,
        there: Option<&Launch>,
    ) {
        let mut cwd = glib::home_dir();
        if let Some(leaf) = self.leaf.upgrade() {
            env.extend(panes::program_env(leaf.upcast_ref()));
        }
        // Ghostty 1.4 crashes when it's handed its connection: it copies
        // its environment as it starts and reads the copy after libwayland
        // has taken WAYLAND_SOCKET out of it, which leaves a hole there.
        // Kitty hands that copy to its shells, so Wayland programs started
        // from them fail, and one asking the profile's Kitty for a window
        // hands the window its own. So both find the compositor by name. A
        // lone Ghostty's or Kitty's compositor is its own, so their windows
        // still show there; the shared ones' go where they're asked for.
        // So does waypipe, which connects once for each program there.
        let by_name =
            there.is_some() || words.first().is_some_and(|program| matches!(base_name(program), "ghostty" | "kitty"));
        let compositor = self.view.compositor();
        // X11 programs on another machine get their display there.
        compositor.set_x11(x11_satellite(&self.env.settings.borrow()).filter(|_| there.is_none()));
        self.said.take();
        let reach = there.map(|there| connection::reach(&self.env.profile, there));
        // Files given to a program on another machine are copied there,
        // and those it offers are copied here.
        compositor.set_file_map(there.zip(reach.as_ref()).and_then(|(there, reach)| self.file_map(there, reach)));
        let (words, dir) = match there.zip(reach) {
            Some((there, reach)) => {
                let passed: Vec<String> = env.iter().map(|(name, _)| name.clone()).collect();
                (self.words_there(there, reach, &words, dir, &passed), None)
            }
            None => (words, dir),
        };
        env.extend(crate::opener::env(&self.env.settings.borrow(), workspace.is_some()));
        let argv = match workspace_here(workspace) {
            Some(workspace) => {
                let mut argv =
                    vec![crate::terminal::insulr_path(), "workspace".into(), "shell".into(), workspace.to_string()];
                if let Some(dir) = dir {
                    argv.extend(["--directory".into(), dir.into()]);
                }
                argv.push("--".into());
                argv.extend(words);
                argv
            }
            None => {
                env.extend(workspace.map(|name| ("INSULR_WORKSPACE".into(), name.into())));
                if let Some(dir) = dir.filter(|d| Path::new(d).is_dir()) {
                    cwd = dir.into();
                    // so shells keep the path as it was given, through symlinks
                    env.push(("PWD".into(), dir.into()));
                }
                words
            }
        };
        match by_name {
            true => self.view.spawn_by_name(&argv, &env, Some(cwd.as_path())),
            false => self.view.spawn(&argv, &env, Some(cwd.as_path())),
        }
    }

    /// What runs here for `words` to run on the machine `there` reaches,
    /// in `dir` there, with the variables called `passed` as they are
    /// here: `insulr connection run`, told how the connection's source
    /// says programs are run there, and where to say why one couldn't be.
    fn words_there(
        &self,
        there: &Launch,
        reach: connection::Reach,
        words: &[String],
        dir: Option<&str>,
        passed: &[String],
    ) -> Vec<String> {
        let said = glib::user_runtime_dir().join(format!("insulr-app-said-{}", glib::uuid_string_random()));
        // A connection that gives its terminals the workspace's variables
        // gives its programs them too.
        let variables = if there.env.trim().is_empty() { Vec::new() } else { self.env.default_vars() };
        let spec = remote::Spec {
            name: there.name.clone(),
            remote_sh: reach.remote_sh.unwrap_or_default(),
            forward: reach.forward,
            waypipe: reach.waypipe,
            sound: reach.sound,
            x11: self.env.settings.borrow().x11_in_panes,
            env: variables
                .into_iter()
                .chain(passed.iter().filter(|name| *name == "XDG_ACTIVATION_TOKEN").cloned())
                .collect(),
            dir: dir.map(String::from),
            line: line_there(words),
            note: Some(said.to_string_lossy().into_owned()),
        };
        *self.said.borrow_mut() = Some(said);
        let spec = serde_json::to_string(&spec).unwrap_or_default();
        vec![crate::terminal::insulr_path(), "connection".into(), "run".into(), "--spec".into(), spec]
    }

    /// How files cross between this computer and the machine `there`
    /// reaches, for the programs it runs there: through the command that
    /// runs sh there, as files dropped on a connection's terminal go (see
    /// `dropped`).
    fn file_map(&self, there: &Launch, reach: &connection::Reach) -> Option<FileMap> {
        let sh = reach.remote_sh.clone()?;
        let (name, toast) = (there.name.clone(), self.env.toast.clone());
        let give = {
            let (name, sh, toast) = (name.clone(), sh.clone(), toast.clone());
            move |files: Vec<PathBuf>| -> Mapped<String> {
                let (name, sh, toast) = (name.clone(), sh.clone(), toast.clone());
                Box::pin(async move { crate::dropped::give(&name, &sh, files).await.map_err(|why| toast(&why)).ok() })
            }
        };
        let take = move |paths: Vec<String>| -> Mapped<PathBuf> {
            let (name, sh, toast) = (name.clone(), sh.clone(), toast.clone());
            Box::pin(async move { crate::dropped::take(&name, &sh, paths).await.map_err(|why| toast(&why)).ok() })
        };
        Some(FileMap { give: Box::new(give), take: Box::new(take) })
    }

    /// Why the program last run on another machine couldn't be run there,
    /// if `insulr connection run` said.
    fn said(&self) -> Option<String> {
        let file = self.said.take()?;
        let said = std::fs::read_to_string(&file).ok();
        let _ = std::fs::remove_file(&file);
        said.map(|said| said.trim().to_string()).filter(|said| !said.is_empty())
    }

    /// Shows where the pane's programs run, on its launcher and in what it
    /// lists there.
    fn show_there(&self) {
        let there = self.there.borrow().clone();
        self.runs.set_label(&match (&there, workspace_here(self.env.workspace.as_deref())) {
            // Translators: Where the programs run that a pane starts, on a
            // button after "Runs" and in its menu.
            (Some(there), _) => gettext!("On {machine}", machine = there.name),
            // Translators: Where the programs run that a pane starts, on a
            // button after "Runs" and in its menu.
            (None, Some(workspace)) => gettext!("In {workspace}", workspace),
            // Translators: Where the programs run that a pane starts, on a
            // button after "Runs".
            (None, None) => gettext("On this computer"),
        });
        // Translators: Its is a program's, in an application pane.
        let shown = gettext("Its windows show in this pane.");
        self.hints.set_label(&i18n::sentences(&[shown, self.env.where_text(there.as_ref())]));
        let Some(picker) = &self.picker else { return };
        picker.entry.set_placeholder_text(Some(&self.env.placeholder(self.kind, there.as_ref())));
        picker.set_far(there.map(|there| Far {
            remote_sh: connection::reach(&self.env.profile, &there).remote_sh,
            name: there.name,
            key: there.command,
        }));
    }

    /// Gives the launcher's button its menu of where programs can run:
    /// where the pane is, the workspace's connection and those used lately
    /// or saved, and any other, chosen as a connection pane's is.
    fn choose_place(self: &Rc<Self>, launcher: &gtk::Box) {
        let offered: Rc<RefCell<Vec<Launch>>> = Rc::default();
        let actions = gio::SimpleActionGroup::new();
        let weak = Rc::downgrade(self);
        let here = gio::SimpleAction::new("here", None);
        here.connect_activate(move |_, _| {
            if let Some(pane) = weak.upgrade() {
                pane.put_there(None);
            }
        });
        actions.add_action(&here);
        let (weak, listed) = (Rc::downgrade(self), offered.clone());
        let there = gio::SimpleAction::new("there", Some(glib::VariantTy::UINT32));
        there.connect_activate(move |_, index| {
            let index = index.and_then(|index| index.get::<u32>()).unwrap_or(u32::MAX) as usize;
            let launch = listed.borrow().get(index).cloned();
            if let (Some(pane), Some(launch)) = (weak.upgrade(), launch) {
                pane.put_there(Some(launch));
            }
        });
        actions.add_action(&there);
        let weak = Rc::downgrade(self);
        let other = gio::SimpleAction::new("other", None);
        other.connect_activate(move |_, _| {
            let Some(pane) = weak.upgrade() else { return };
            let place = connection::Place { workspace: pane.env.workspace.clone(), dir: None };
            let chosen = Rc::downgrade(&pane);
            connection::choose(&pane.runs, &gettext("Run Programs On"), &pane.env.profile, place, move |launch| {
                if let Some(pane) = chosen.upgrade() {
                    pane.put_there(Some(launch));
                }
            });
        });
        actions.add_action(&other);
        launcher.insert_action_group("place", Some(&actions));
        let weak = Rc::downgrade(self);
        self.runs.set_create_popup_func(move |button| {
            let Some(pane) = weak.upgrade() else { return };
            let menu = gio::Menu::new();
            let here = gio::Menu::new();
            here.append(
                Some(&match workspace_here(pane.env.workspace.as_deref()) {
                    Some(workspace) => gettext!("In {workspace}", workspace),
                    // Translators: Where the programs run that a pane starts,
                    // in the button's menu.
                    None => gettext("On This Computer"),
                }),
                Some("place.here"),
            );
            menu.append_section(None, &here);
            let workspace = pane.env.workspace.as_deref();
            let status = pane.env.status.borrow();
            let own = status
                .workspaces
                .iter()
                .find(|w| Some(w.name.as_str()) == workspace)
                .and_then(|w| w.connection.clone());
            drop(status);
            let mut launches: Vec<Launch> = own.into_iter().chain(pane.there.borrow().clone()).collect();
            launches.extend(connection::offered(&pane.env.profile, workspace));
            let mut seen = std::collections::HashSet::new();
            launches.retain(|launch| seen.insert(launch.command.clone()));
            launches.truncate(PLACES_SHOWN);
            let there = gio::Menu::new();
            for (index, launch) in launches.iter().enumerate() {
                let item = gio::MenuItem::new(Some(&gettext!("On {machine}", machine = launch.name)), None);
                item.set_action_and_target_value(Some("place.there"), Some(&(index as u32).to_variant()));
                there.append_item(&item);
            }
            *offered.borrow_mut() = launches;
            menu.append_section(None, &there);
            let other = gio::Menu::new();
            other.append(Some(&gettext("On Another Connection…")), Some("place.other"));
            menu.append_section(None, &other);
            button.set_menu_model(Some(&menu));
        });
    }

    /// The launcher's choice of where programs run.
    fn put_there(&self, launch: Option<Launch>) {
        *self.there.borrow_mut() = launch;
        self.note.set_visible(false);
        self.tail.hide();
        self.show_there();
        if let Some(picker) = &self.picker {
            picker.entry.grab_focus();
        }
    }

    /// Windows came here from another pane while it was on its launcher.
    fn showing(&self) {
        if self.running.borrow().is_none() {
            let instance = instance_of(&self.view.compositor());
            *self.running.borrow_mut() = instance.map(|instance| Running { program: instance.program, instance });
        }
        if self.shared.borrow().is_none() {
            *self.shared.borrow_mut() = shared_of(&self.view.compositor());
        }
        // A window of a program that connected by itself, moved here from
        // the pane made for it: this pane waits between its windows too
        // (see `stopped`).
        if self.adopted.borrow().is_none() {
            let compositor = self.view.compositor();
            if compositor.adopted() > 0 {
                *self.adopted.borrow_mut() = Some(compositor);
            }
        }
        self.note.set_visible(false);
        self.tail.hide();
        self.stack.set_visible_child_name("view");
        self.retitle();
        self.update_place();
    }

    /// Nothing shows here any more. A window of the profile's shared
    /// terminal goes when its shell ends, and every one does when the
    /// terminal stops, which can be seen a moment after its windows go; so a
    /// pane showing one waits that moment to tell which happened (see
    /// `shared_stopped`). It waits
    /// at least until the compositor has finished telling it, as the pane
    /// may move to another compositor and drop this one.
    fn stopped(self: &Rc<Self>) {
        // A program that connected by itself and still is may be between
        // windows.
        if self.adopted.borrow().as_ref().is_some_and(|compositor| compositor.adopted() > 0) {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(ADOPTED_SETTLE, move || {
                if let Some(pane) = weak.upgrade().filter(|pane| !pane.view.is_running()) {
                    pane.stopped_here();
                }
            });
            return;
        }
        let Some(shared) = self.shared.borrow().clone() else { return self.stopped_here() };
        let wait = if shared.gone() { Duration::ZERO } else { SHARED_SETTLE };
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(wait, move || {
            let Some(pane) = weak.upgrade() else { return };
            let same = pane.shared.borrow().as_ref().is_some_and(|s| Rc::ptr_eq(s, &shared));
            if !same || pane.view.is_running() || pane.asking.get() {
                return;
            }
            match shared.gone() {
                true => pane.shared_stopped(&shared),
                false => pane.stopped_here(),
            }
        });
    }

    /// The profile's shared terminal stopped while this pane showed a window
    /// of it. A kept terminal insulrd still runs comes back in a window of
    /// the next one, unless that one stopped soon after it started; else the
    /// pane goes back to its launcher, saying so. Either way it stays.
    fn shared_stopped(self: &Rc<Self>, shared: &Rc<Shared>) {
        self.shared.take();
        forget_shared(shared);
        let had_window = self.had_window.replace(false);
        let name = base_name(&shared.program).to_string();
        let how = match shared.ended.get() {
            Some(status) => status_text(&name, status),
            None => gettext!("{program} stopped.", program = name),
        };
        let shown = self.leaf.upgrade().is_some_and(|leaf| leaf.root().is_some());
        if shown && had_window && self.kept_pid().is_some() && shared.ran() >= SHARED_RAN {
            if !shared.told.replace(true) {
                // Translators: The program's, which has started again. The
                // sentence before this says how it ended.
                (self.env.toast)(&i18n::sentences(&[how, gettext("Its terminals came back in a new one.")]));
            }
            let command = self.command.borrow().clone();
            self.status.set(None);
            self.run(&command, None);
            return;
        }
        self.set_fullscreen(false);
        if let Some(session) = &self.session {
            return (session.ended)(Ended::Failed(how));
        }
        self.stack.set_visible_child_name("launcher");
        self.show_note(&how);
        self.retitle();
        self.update_windows();
    }

    /// Nothing shows here any more: back to the launcher, saying why. A pane
    /// whose windows all closed or moved to other panes then closes, as a
    /// terminal does when its shell exits cleanly. A terminal run for
    /// another kind of pane tells that pane instead.
    fn stopped_here(self: &Rc<Self>) {
        self.shared.take();
        self.adopted.take();
        let running = self.running.borrow_mut().take();
        self.set_fullscreen(false);
        if self.session.is_none() {
            self.stack.set_visible_child_name("launcher");
        }
        let program = program_of(&self.command.borrow()).to_string();
        let name = running.as_ref().map(|r| label(&r.instance.handoff[0])).unwrap_or_else(|| program.clone());
        // the program still runs, with windows elsewhere or none
        let still = running.as_ref().map_or_else(|| self.view.compositor().is_running(), |r| r.instance.alive());
        let status = self.status.take();
        let had_window = self.had_window.replace(false);
        let said = self.said();
        let text = match status {
            // what couldn't be run on another machine, and why
            Some(_) if said.is_some() => said.unwrap_or_default(),
            Some(status) if !succeeded(status) => status_text(&program, status),
            _ if still && !had_window => gettext!("{program} didn't open a window here.", program = name),
            _ if still => gettext!("{program} has no windows here.", program = name),
            // what it started handed what to open to an instance elsewhere
            Some(_) if running.is_some() && !had_window => {
                gettext!("{program} didn't open a window here.", program = name)
            }
            Some(status) => status_text(&program, status),
            None => gettext!("{program} closed.", program),
        };
        if !still && let Some(running) = &running {
            forget_instance(&running.instance);
        }
        let closes = had_window && status.is_none_or(succeeded);
        if let Some(session) = &self.session {
            match closes {
                true => self.close_soon(),
                false => (session.ended)(Ended::Failed(text)),
            }
            return;
        }
        self.show_note(&text);
        if !closes {
            self.tail.show(&self.view.compositor().output(TAIL_BYTES));
        }
        self.retitle();
        self.update_windows();
        self.update_place();
        if closes {
            self.close_soon();
        }
    }

    /// Closes the pane once the view has finished reporting its windows
    /// gone, unless something shows here again by then or the pane has left
    /// the window (closed, or Insulr quitting). For a terminal run for
    /// another kind of pane, tells that pane its windows closed.
    fn close_soon(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        // before the next frame, so the launcher doesn't flash
        glib::idle_add_local_full(glib::Priority::HIGH_IDLE, move || {
            if let Some(pane) = weak.upgrade()
                && !pane.view.is_running()
                && let Some(leaf) = pane.leaf.upgrade().filter(|leaf| leaf.root().is_some())
            {
                match &pane.session {
                    Some(session) => (session.ended)(Ended::Closed),
                    None => (pane.env.host)(leaf.upcast_ref(), Command::Ended),
                }
            }
            glib::ControlFlow::Break
        });
    }

    fn show_note(&self, text: &str) {
        self.tail.hide();
        self.note.set_text(text);
        // Not what the list under it says already.
        self.note.set_visible(!self.picker.as_ref().is_some_and(|picker| picker.says(text)));
    }

    fn retitle(&self) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        // keeps the background it had while it waits to ask its shared
        // terminal for a window
        if !self.asking.get() || self.view.is_running() {
            self.paint_header();
        }
        // A terminal's is what its own program says.
        let title = disarmed(&self.view.title());
        let title = match &self.session {
            _ if !title.is_empty() && self.view.is_running() => {
                // which its terminal has again in its next window
                if self.kept.borrow().is_some() {
                    self.called.replace(title.clone());
                }
                title.into()
            }
            Some(session) => session.label.clone().into(),
            None if self.stack.visible_child_name().as_deref() == Some("launcher") => self.kind.title(),
            None => Some(self.called.borrow().clone())
                .filter(|called| !called.is_empty())
                .map(Said::from)
                .unwrap_or_else(|| untitled(self.kind, &self.command.borrow(), &self.env.settings.borrow())),
        };
        panes::set_title(leaf.upcast_ref(), title, &self.env.host);
    }

    /// What runs in the terminal shown here, when it's Ghostty, Kitty or
    /// another terminal Insulr knows, for the pane's header.
    fn running(&self) -> Option<panes::Running> {
        let leaf = self.leaf.upgrade()?;
        let leaf: &gtk::Widget = leaf.upcast_ref();
        if self.kind != Kind::App || !self.view.is_running() || !runs_terminal(leaf) {
            return None;
        }
        Some(panes::Running {
            program: busy(leaf),
            directory: directory(leaf).map(|dir| panes::tilde(&dir)).unwrap_or_default(),
        })
    }

    /// Paints the pane's header with the background of the Ghostty or
    /// Kitty shown here, as its own settings make it, or takes that off
    /// while neither is.
    fn paint_header(&self) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        let program = match self.shared.borrow().as_ref() {
            Some(shared) => shared.program.clone(),
            None => program_of(&self.command.borrow()).to_string(),
        };
        let program = if self.kind == Kind::App && self.view.is_running() { program } else { String::new() };
        let weak = leaf.downgrade();
        terminal_background(&program, move |color| {
            if let Some(leaf) = weak.upgrade() {
                panes::set_background(leaf.upcast_ref(), color.as_ref());
            }
        });
    }

    /// A program here asks for every key, has them, or no longer does. A
    /// profile that lets programs take Insulr's shortcuts gives them at
    /// once; otherwise the header asks, and its keyboard button, or the
    /// keys that send shortcuts to the pane, give them.
    fn shortcuts_changed(&self) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        let asks = self.view.asks_for_shortcuts();
        let allowed = self.view.shortcuts_allowed();
        if asks && allowed.is_none() && self.env.settings.borrow().programs_take_shortcuts {
            // which comes back here
            self.view.allow_shortcuts(true);
            return;
        }
        let keys = match (asks, allowed) {
            (false, _) => panes::ProgramKeys::None,
            (true, Some(true)) => panes::ProgramKeys::Has,
            (true, _) => panes::ProgramKeys::Asks,
        };
        let shortcut = crate::shortcuts::label("pane-takes-keys");
        panes::set_program_keys(leaf.upcast_ref(), keys, &self.view.title(), shortcut.as_deref());
    }

    /// Says where the browser shown here runs, when another pane started it
    /// somewhere this pane's programs wouldn't run, and the sandbox the
    /// window shown here came from.
    fn update_place(&self) {
        if let Some(sandbox) = sandbox_of(&self.view) {
            // Translators: In a pane's header, where its program runs.
            self.place.set_label(&match sandbox.engine.as_deref() {
                Some("org.flatpak") => gettext!("in {sandbox}", sandbox = "Flatpak"),
                Some(engine) => gettext!("in {sandbox}", sandbox = engine),
                None => gettext("in a sandbox"),
            });
            self.place.set_tooltip_text(Some(&match &sandbox.app_id {
                Some(app_id) => {
                    gettext!(
                        // Translators: A program that takes shortcuts gets the
                        // keys in place of Insulr.
                        "{program}, in a sandbox: it can't read the clipboard without a window or take shortcuts",
                        program = app_id,
                    )
                }
                // Translators: A program that takes shortcuts gets the keys in
                // place of Insulr.
                None => gettext("In a sandbox: it can't read the clipboard without a window or take shortcuts"),
            }));
            self.place.set_visible(true);
            return;
        }
        // On the machine a connection reaches, while the program runs.
        let far = self.running.borrow().as_ref().map(|r| r.instance.there.clone());
        let far = far
            .unwrap_or_else(|| self.there.borrow().clone())
            .filter(|_| self.stack.visible_child_name().as_deref() == Some("view"));
        if let Some(there) = far {
            // Translators: In a pane's header, where its program runs.
            self.place.set_label(&gettext!("on {machine}", machine = there.name));
            self.place.set_tooltip_text(Some(&gettext!(
                "Runs on {machine}, through its connection, with its windows carried here",
                machine = there.name,
            )));
            self.place.set_visible(true);
            return;
        }
        let theirs = self.running.borrow().as_ref().map(|r| r.instance.place.clone());
        let text = theirs.filter(|t| *t != self.env.workspace).map(|t| match t {
            Some(workspace) => (
                // Translators: In a pane's header, where its program runs.
                gettext!("in {workspace}", workspace),
                gettext!(
                    "Runs in {workspace}, where another pane opened this profile, which only one instance can have open",
                    workspace,
                ),
            ),
            None => (
                gettext("on this computer"),
                gettext(
                    "Runs on this computer, where another pane opened this profile, which only one instance can have \
                     open",
                ),
            ),
        });
        self.place.set_visible(text.is_some());
        if let Some((text, tip)) = text {
            self.place.set_label(&text);
            self.place.set_tooltip_text(Some(&tip));
        }
    }

    /// The windows section of the header's menu, while the pane shows a
    /// window: the program's other main windows, each of which it can show
    /// or close, and where this one can move to.
    fn update_windows(self: &Rc<Self>) {
        self.update_place();
        self.fill_windows();
    }

    fn fill_windows(self: &Rc<Self>) {
        let windows: Vec<_> = self.view.windows().into_iter().filter(|w| w.main).collect();
        let named = |w: &insulr_compositor::WindowInfo| match w.title.is_empty() {
            true => w.app_id.clone(),
            false => w.title.clone(),
        };
        let section = gio::Menu::new();
        if windows.len() > 1 {
            let shown = gio::Menu::new();
            let close = gio::Menu::new();
            for w in &windows {
                let item = gio::MenuItem::new(Some(&named(w)), None);
                item.set_action_and_target_value(Some("windows.show"), Some(&w.id.to_variant()));
                shown.append_item(&item);
                let item = gio::MenuItem::new(Some(&named(w)), None);
                item.set_action_and_target_value(Some("windows.close"), Some(&w.id.to_variant()));
                close.append_item(&item);
            }
            let menu = gio::Menu::new();
            menu.append_section(None, &shown);
            menu.append_submenu(Some(&pgettext("an action", "Close")), &close);
            section.append_submenu(Some(&pgettext("a program's", "Windows")), &menu);
        }
        let mut moves_to = Vec::new();
        let moves = gio::Menu::new();
        if let Some(window) = windows.iter().find(|w| w.shown) {
            let to = gio::Menu::new();
            // Translators: Where a program's window can move to, under a
            // heading that names the window.
            to.append(Some(&gettext("To a New Pane Beside This One")), Some("windows.move-beside"));
            to.append(Some(&gettext("To a New Tab")), Some("windows.move-to-tab"));
            for other in self.other_panes() {
                let Some(leaf) = other.leaf.upgrade() else { continue };
                let leaf = leaf.upcast::<gtk::Widget>();
                let number = panes::number(&leaf).map(|n| format!("{n}: ")).unwrap_or_default();
                let pane = format!("{number}{}", panes::title(&leaf).shown);
                let place = crate::window::place_of(&leaf);
                let pane = i18n::list(&[Some(pane), place].into_iter().flatten().collect::<Vec<_>>());
                // Translators: {pane} is a pane, such as "2: zsh, docs".
                let item = gio::MenuItem::new(Some(&gettext!("To {pane}", pane)), None);
                item.set_action_and_target_value(
                    Some("windows.move-to-pane"),
                    Some(&(moves_to.len() as u32).to_variant()),
                );
                to.append_item(&item);
                moves_to.push(Rc::downgrade(&other));
            }
            let header = gettext!("Window “{title}”", title = named(window));
            moves.append_item(&gio::MenuItem::new_section(Some(&header), &to));
        }
        *self.moves_to.borrow_mut() = moves_to;
        if let Some(shown) = self.windows_action("show") {
            let id = windows.iter().find(|w| w.shown).map_or(0, |w| w.id);
            shown.set_state(&id.to_variant());
        }
        // In place, so a menu that's open shows the change.
        self.windows.remove_all();
        if section.n_items() > 0 {
            self.windows.append_section(None, &section);
        }
        self.window_moves.remove_all();
        if moves.n_items() > 0 {
            self.window_moves.append_section(None, &moves);
        }
    }

    /// The pane's action called `name` among those for its windows.
    fn windows_action(&self, name: &str) -> Option<gio::SimpleAction> {
        self.window_actions.lookup_action(name).and_downcast()
    }

    /// The actions its windows' section of the header's menu uses.
    fn add_windows_actions(self: &Rc<Self>, leaf: &gtk::Box) {
        let actions = &self.window_actions;
        let weak = Rc::downgrade(self);
        let show = gio::SimpleAction::new_stateful("show", Some(glib::VariantTy::UINT64), &0u64.to_variant());
        show.connect_activate(move |action, id| {
            let (Some(pane), Some(id)) = (weak.upgrade(), id.and_then(|id| id.get::<u64>())) else { return };
            action.set_state(&id.to_variant());
            pane.view.show_window(id);
            pane.view.grab_focus();
        });
        actions.add_action(&show);
        let weak = Rc::downgrade(self);
        let close = gio::SimpleAction::new("close", Some(glib::VariantTy::UINT64));
        close.connect_activate(move |_, id| {
            if let (Some(pane), Some(id)) = (weak.upgrade(), id.and_then(|id| id.get::<u64>())) {
                pane.view.close_window(id);
            }
        });
        actions.add_action(&close);
        for (name, to) in [("move-beside", NewPlace::Beside), ("move-to-tab", NewPlace::Tab)] {
            let weak = Rc::downgrade(self);
            let action = gio::SimpleAction::new(name, None);
            action.connect_activate(move |_, _| {
                let Some(pane) = weak.upgrade() else { return };
                if let Some(shown) = pane.view.windows().into_iter().find(|w| w.main && w.shown) {
                    pane.move_to_new_pane(shown.id, to);
                }
            });
            actions.add_action(&action);
        }
        let weak = Rc::downgrade(self);
        let to_pane = gio::SimpleAction::new("move-to-pane", Some(glib::VariantTy::UINT32));
        to_pane.connect_activate(move |_, index| {
            let Some(pane) = weak.upgrade() else { return };
            let index = index.and_then(|i| i.get::<u32>()).unwrap_or(u32::MAX) as usize;
            let other = pane.moves_to.borrow().get(index).and_then(Weak::upgrade);
            let shown = pane.view.windows().into_iter().find(|w| w.main && w.shown);
            if let (Some(other), Some(shown)) = (other, shown) {
                other.seen_windows.borrow_mut().insert(shown.id);
                pane.view.move_window(shown.id, &other.view);
                other.view.grab_focus();
            }
        });
        actions.add_action(&to_pane);
        panes::insert_actions(leaf.upcast_ref(), "windows", actions);
        let weak = Rc::downgrade(self);
        panes::on_menu_opening(leaf.upcast_ref(), move || {
            if let Some(pane) = weak.upgrade() {
                pane.fill_windows();
            }
        });
    }

    /// Adds Let Agents Use This Pane to the header's menu, for the kinds of
    /// pane that need the person's leave, and its mark to the header. The
    /// mark shows once the pane has its kind, which can be set just after
    /// it's made.
    fn add_agents_action(self: &Rc<Self>, leaf: &gtk::Box) {
        let weak = Rc::downgrade(self);
        self.agents.connect_activate(move |action, _| {
            let on = !action.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
            if let Some(pane) = weak.upgrade() {
                pane.let_agents(on);
            }
        });
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&self.agents);
        panes::insert_actions(leaf.upcast_ref(), "app-pane", &actions);
        let weak = Rc::downgrade(self);
        panes::on_menu_opening(leaf.upcast_ref(), move || {
            let Some(pane) = weak.upgrade() else { return };
            pane.agents_menu.remove_all();
            if pane.needs_leave() {
                pane.agents_menu.append(Some(&gettext("Let Agents Use This Pane")), Some("app-pane.agents"));
            }
        });
        // The mark stops them, or while Preferences let them use every such
        // pane, opens Preferences there.
        let weak = Rc::downgrade(self);
        self.agents_mark.connect_clicked(move |mark| {
            let Some(pane) = weak.upgrade() else { return };
            match pane.agents_everywhere() {
                true => crate::window::access::show_preferences(mark.upcast_ref(), pane.preferences_page()),
                false => pane.let_agents(false),
            }
        });
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(pane) = weak.upgrade() {
                pane.show_agents();
            }
        });
    }

    /// Whether agents need the person's leave to take screenshots of it:
    /// it's an application pane, or a browser pane, as it is now.
    fn needs_leave(&self) -> bool {
        let leaf = self.leaf.upgrade();
        matches!(leaf.and_then(|leaf| panes::kind_of(leaf.upcast_ref())), Some(Kind::App | Kind::Browser))
    }

    /// The tab of Preferences with the setting that lets agents use every
    /// pane of its kind.
    fn preferences_page(&self) -> &'static str {
        match self.leaf.upgrade().and_then(|leaf| panes::kind_of(leaf.upcast_ref())) {
            Some(Kind::Browser) => "browsers",
            _ => "apps",
        }
    }

    /// Whether the profile's Preferences let agents use every pane of its
    /// kind.
    fn agents_everywhere(&self) -> bool {
        let settings = self.env.settings.borrow();
        match self.leaf.upgrade().and_then(|leaf| panes::kind_of(leaf.upcast_ref())) {
            Some(Kind::Browser) => settings.agents_use_browser_panes,
            Some(Kind::App) => settings.agents_use_app_panes,
            _ => false,
        }
    }

    fn lets_agents(&self) -> bool {
        self.needs_leave() && (self.agents_here.get() || self.agents_everywhere())
    }

    /// Lets agents take screenshots of the pane, or stops them, here; a
    /// prompt asking for it is answered.
    fn let_agents(&self, on: bool) {
        self.agents_here.set(on);
        self.show_agents();
        if let Some(leaf) = self.leaf.upgrade().filter(|_| on) {
            crate::window::access::let_in(leaf.upcast_ref());
        }
    }

    /// Shows whether agents may take screenshots of the pane, in its menu
    /// and its header.
    fn show_agents(&self) {
        let (on, everywhere) = (self.lets_agents(), self.agents_everywhere());
        self.agents.set_state(&on.to_variant());
        self.agents.set_enabled(!everywhere);
        self.agents_mark.set_visible(on);
        self.agents_mark.set_tooltip_text(Some(&match everywhere {
            true => gettext(
                "Agents in this workspace's terminals can take screenshots of this pane, as Preferences let them of \
                 every pane like it. Click to change that.",
            ),
            false => {
                gettext("Agents in this workspace's terminals can take screenshots of this pane. Click to stop them.")
            }
        }));
    }

    /// Other panes showing windows of the compositor this one shows. Not
    /// the other panes of the Kitty or Ghostty the profile's terminal panes
    /// share, which show a terminal each, as panes with a terminal of their
    /// own did.
    fn other_panes(&self) -> Vec<Rc<Pane>> {
        if self.shared.borrow().is_some() {
            return Vec::new();
        }
        let views = self.view.compositor().views();
        let leaves = views.iter().filter(|v| *v != &self.view).filter_map(|v| panes::leaf_of(v.upcast_ref()));
        leaves.filter_map(|leaf| pane_of(&leaf)).filter(|p| p.view.is_running()).collect()
    }

    /// A program's new main window, beside the one this pane shows, gets a
    /// pane of its own stacked on this one, once it has stayed open for
    /// `STACK_AFTER`, unless the profile's preferences keep new windows in
    /// the pane. It takes the focus unless its program opened it by itself
    /// while the person was in another pane. Not a window moved here from
    /// another pane, nor one of a terminal the profile's panes share or one
    /// run for another kind of pane, which have panes of their own already.
    fn stack_new_windows(self: &Rc<Self>) {
        let mains: Vec<u64> = self.view.windows().into_iter().filter(|w| w.main).map(|w| w.id).collect();
        let new: Vec<u64> = {
            let mut seen = self.seen_windows.borrow_mut();
            // The first it shows is its own.
            let first = seen.is_empty();
            let fresh = self.view.windows().into_iter().filter(|w| w.main && w.created.elapsed() < NEW_WINDOW);
            let new: Vec<u64> = fresh.map(|w| w.id).filter(|id| !seen.contains(id)).skip(usize::from(first)).collect();
            seen.retain(|id| mains.contains(id));
            seen.extend(mains.iter().copied());
            new
        };
        let stacks = self.env.settings.borrow().stack_new_windows;
        if !stacks || self.shared.borrow().is_some() || self.session.is_some() || self.kept.borrow().is_some() {
            return;
        }
        for id in new {
            let weak = Rc::downgrade(self);
            glib::timeout_add_local_once(STACK_AFTER, move || {
                let Some(pane) = weak.upgrade() else { return };
                let mains: Vec<_> = pane.view.windows().into_iter().filter(|w| w.main).collect();
                let Some(window) = mains.iter().find(|w| w.id == id) else { return };
                let placed = pane.leaf.upgrade().is_some_and(|leaf| panes::root_of(leaf.upcast_ref()).is_some());
                if mains.len() > 1 && placed && pane.fullscreen.borrow().is_none() {
                    let focus = window.asked_for || pane.view.has_focus();
                    pane.move_to_new_pane(id, NewPlace::Stacked { focus });
                }
            });
        }
    }

    /// Moves a window to a new pane where `to` says, once that pane has its
    /// size, or after a moment out of sight, sized as it is here.
    fn move_to_new_pane(self: &Rc<Self>, id: u64, to: NewPlace) {
        let Some(leaf) = self.leaf.upgrade() else { return };
        let command = self.command.borrow().clone();
        let new = new(&self.env, self.kind, Some(&command), self.dir.clone());
        let Some(pane) = pane_of(&new) else { return };
        match to {
            NewPlace::Stacked { focus: true } => panes::stack(leaf.upcast_ref(), &new),
            NewPlace::Stacked { focus: false } => panes::stack_unfocused(leaf.upcast_ref(), &new),
            NewPlace::Beside | NewPlace::Tab => panes::split(leaf.upcast_ref(), &new, Direction::Right),
        }
        // On to its own tab before anything draws the split.
        if to == NewPlace::Tab {
            (self.env.host)(&new, panes::Command::ToNewTab);
        }
        pane.seen_windows.borrow_mut().insert(id);
        *pane.running.borrow_mut() = self.running.borrow().clone();
        pane.stack.set_visible_child_name("view");
        pane.retitle();
        let from = self.view.clone();
        when_sized(&pane.view, move |view, shown| {
            if !shown {
                // closed already
                if view.root().is_none() || !view.set_compositor(&from.compositor()) {
                    return;
                }
                let size = Some((from.width(), from.height())).filter(|(w, h)| *w > 1 && *h > 1);
                let (width, height) = size.unwrap_or(UNSEEN_SIZE);
                view.assume_size(width, height);
            }
            if from.move_window(id, view) && shown && to != (NewPlace::Stacked { focus: false }) {
                view.grab_focus();
            }
        });
    }

    /// A fullscreen window (video, presentation) fills the screen: the view
    /// moves to a fullscreen window of its own and comes back after. While
    /// the pane keeps it, the window fills the view where it is.
    fn set_fullscreen(self: &Rc<Self>, on: bool) {
        let on = on && !self.fullscreen_in_pane.state().and_then(|s| s.get::<bool>()).unwrap_or(false);
        if on == self.fullscreen.borrow().is_some() {
            return;
        }
        let Some(main) = self
            .leaf
            .upgrade()
            .and_then(|l| l.root())
            .and_downcast::<gtk::Window>()
            .or_else(|| self.fullscreen.borrow().as_ref().and_then(|w| w.transient_for()))
        else {
            return;
        };
        // The client keeps the keyboard while the view changes windows.
        self.view.hold_focus(true);
        let view = self.view.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || view.hold_focus(false));
        if on {
            let window = gtk::Window::builder().transient_for(&main).decorated(false).build();
            insulr_compositor::copies::watch(&window);
            if let Some(app) = main.application() {
                window.set_application(Some(&app));
            }
            unfocus_in(&main, &self.view);
            self.stack.remove(&self.view);
            window.set_child(Some(&self.view));
            *self.fullscreen.borrow_mut() = Some(window.clone());
            let weak = Rc::downgrade(self);
            window.connect_close_request(move |_| {
                // closed from outside: leave fullscreen the way the program would
                if let Some(pane) = weak.upgrade() {
                    pane.view.unfullscreen();
                    pane.set_fullscreen(false);
                }
                glib::Propagation::Stop
            });
            window.fullscreen();
            window.present();
            self.view.grab_focus();
        } else {
            let Some(window) = self.fullscreen.borrow_mut().take() else { return };
            unfocus_in(&window, &self.view);
            window.set_child(gtk::Widget::NONE);
            self.stack.add_named(&self.view, Some("view"));
            if self.view.is_running() {
                self.stack.set_visible_child_name("view");
            }
            window.destroy();
            main.present();
            self.view.grab_focus();
        }
    }
}

/// Takes `window`'s focus off `view`, which is about to leave it for
/// another window. GTK moves a window's focus off a widget that left it
/// only once the window has painted again, and tells the widget then that
/// it lost the focus, wherever the widget is by then: a view that had the
/// focus in its new window already lost the keyboard for its program, as
/// Chromium did a moment after going fullscreen, and Escape didn't leave.
fn unfocus_in(window: &gtk::Window, view: &AppView) {
    let view: &gtk::Widget = view.upcast_ref();
    let on_view = GtkWindowExt::focus(window).is_some_and(|focus| &focus == view || focus.is_ancestor(view));
    if on_view {
        GtkWindowExt::set_focus(window, gtk::Widget::NONE);
    }
}

/// Firefox and Chromium get a profile of their own per workspace or per
/// Insulr profile, or their default one, unless the command names one,
/// and VS Code, VSCodium and Zed a data folder the same way. Insulr's
/// profiles are skipped for the next (`<name>-2`) only while an instance
/// outside Insulr holds them; one in a pane is joined instead. Either way
/// the browsers start a new instance rather than handing the window to one
/// running on the desktop; the editors do while their data folder isn't
/// open there.
fn with_profile(mut words: Vec<String>, workspace: Option<&str>, profile: &str, mode: AppProfile) -> Vec<String> {
    let Some(program) = words.first().and_then(|w| Profiled::of(w)) else { return words };
    let has = |words: &[String], flag: &str| words.iter().any(|w| w == flag || w.starts_with(&format!("{flag}=")));
    let named = names_profile(&words);
    // Where the profile Insulr keeps for it lives, under `apps/<browser>`
    // in its profile's data: a workspace's under its name, and the Host
    // view's and the Insulr profile's own beside them.
    // Each browser like Firefox or Chromium has profiles of its own.
    let kin = kin(&words[0]);
    let ours = match (mode, workspace) {
        _ if named => None,
        (AppProfile::Default, _) => None,
        (AppProfile::Profile, _) => Some((paths::profile_data_dir(profile), PROFILE_DIR)),
        (AppProfile::Workspace, Some(workspace)) => Some(paths::workspace_data(workspace)),
        (AppProfile::Workspace, None) => Some((paths::profile_data_dir(profile), "host")),
    };
    match program {
        Profiled::Browser(Browser::Firefox) => {
            if let Some((base, name)) = &ours {
                let dir = free_profile(&base.join("apps").join(&kin), name, |d| {
                    locked(&d.join("lock"))
                        && !held_by_pane(program, &kin, &["--profile".into(), d.display().to_string()])
                });
                words.splice(1..1, ["--profile".to_string(), dir.display().to_string()]);
            }
            if !named {
                words.insert(1, "--new-instance".into());
            }
        }
        Profiled::Browser(Browser::Chromium) => {
            if let Some((base, name)) = &ours {
                let dir = free_profile(&base.join("apps").join(&kin), name, |d| {
                    locked(&d.join("SingletonLock"))
                        && !held_by_pane(program, &kin, &[format!("--user-data-dir={}", d.display())])
                });
                words.insert(1, format!("--user-data-dir={}", dir.display()));
            }
            // its input method support needs these
            if !has(&words, "--enable-wayland-ime") {
                words.insert(1, "--enable-wayland-ime".into());
            }
            if !has(&words, "--wayland-text-input-version") {
                words.insert(1, "--wayland-text-input-version=3".into());
            }
        }
        Profiled::Browser(Browser::Builtin | Browser::Custom) => {}
        Profiled::Editor(editor) => {
            if let Some((base, name)) = &ours {
                let dir = free_profile(&base.join("apps").join(editor.name()), name, |d| {
                    editor::locked(editor, Some(d))
                        && !held_by_pane(program, &kin, &["--user-data-dir".into(), d.display().to_string()])
                });
                words.splice(1..1, ["--user-data-dir".to_string(), dir.display().to_string()]);
            }
        }
    }
    words
}

/// As `with_profile`, for a program run on another machine: a profile of
/// Insulr's is kept there, under `THERE_DATA`, by the Insulr profile, the
/// program and then the workspace. Whether something outside Insulr holds
/// it there is for the program to say.
fn with_profile_there(mut words: Vec<String>, workspace: Option<&str>, profile: &str, mode: AppProfile) -> Vec<String> {
    let Some(program) = words.first().and_then(|w| Profiled::of(w)) else { return words };
    let has = |words: &[String], flag: &str| words.iter().any(|w| w == flag || w.starts_with(&format!("{flag}=")));
    let named = names_profile(&words);
    let kin = match program {
        Profiled::Editor(editor) => editor.name().to_string(),
        Profiled::Browser(_) => kin(&words[0]),
    };
    let name = match (mode, workspace) {
        _ if named => None,
        (AppProfile::Default, _) => None,
        (AppProfile::Profile, _) => Some(PROFILE_DIR),
        (AppProfile::Workspace, Some(workspace)) => Some(insulr_core::Workspace::short(workspace)),
        (AppProfile::Workspace, None) => Some("host"),
    };
    let dir = name.map(|name| format!("{THERE_DATA}/{profile}/{kin}/{name}"));
    match program {
        Profiled::Browser(Browser::Firefox) => {
            if let Some(dir) = dir {
                words.splice(1..1, ["--profile".to_string(), dir]);
            }
            if !named {
                words.insert(1, "--new-instance".into());
            }
        }
        Profiled::Browser(Browser::Chromium) => {
            if let Some(dir) = dir {
                words.insert(1, format!("--user-data-dir={dir}"));
            }
            if !has(&words, "--enable-wayland-ime") {
                words.insert(1, "--enable-wayland-ime".into());
            }
            if !has(&words, "--wayland-text-input-version") {
                words.insert(1, "--wayland-text-input-version=3".into());
            }
        }
        Profiled::Browser(Browser::Builtin | Browser::Custom) => {}
        Profiled::Editor(_) => {
            if let Some(dir) = dir {
                words.splice(1..1, ["--user-data-dir".to_string(), dir]);
            }
        }
    }
    words
}

/// The command line sh runs on another machine for `words`: each quoted,
/// with `THERE_DATA` as `insulr/apps` in that account's data directory,
/// which is closed to the other accounts there when this makes it, as here.
/// A Firefox profile there is made first, as Firefox takes none that's
/// missing, without its question about the default browser.
fn line_there(words: &[String]) -> String {
    let mut before = String::new();
    let quoted: Vec<String> = words
        .iter()
        .map(|word| match word.split_once(THERE_DATA) {
            Some((start, end)) => {
                let quote = |part: &str| if part.is_empty() { String::new() } else { shell_quote(part) };
                format!("{}\"$p\"{}", quote(start), quote(end))
            }
            None => shell_quote(word),
        })
        .collect();
    if words.iter().any(|word| word.contains(THERE_DATA)) {
        before.push_str("p=\"${XDG_DATA_HOME:-$HOME/.local/share}/insulr/apps\"; (umask 077; mkdir -p \"$p\"); ");
    }
    if let Some(at) = words.iter().position(|word| word == "--profile")
        && words.get(at + 1).is_some_and(|dir| dir.starts_with(THERE_DATA))
    {
        let dir = &quoted[at + 1];
        before.push_str(&format!(
            "[ -d {dir} ] || {{ mkdir -p {dir} && echo 'user_pref(\"browser.shell.checkDefaultBrowser\", false);' > \
             {dir}/user.js; }}; "
        ));
    }
    format!("{before}exec {}", quoted.join(" "))
}

/// An Insulr profile's own browser profile, beside the Host view's. No
/// workspace can be called this.
const PROFILE_DIR: &str = "@profile";

/// Whether a Firefox, Chromium, VS Code, VSCodium or Zed command picks its
/// profile or data folder itself.
fn names_profile(words: &[String]) -> bool {
    let flags: &[&str] = match words.first().and_then(|w| Profiled::of(w)) {
        Some(Profiled::Browser(Browser::Firefox)) => &["--profile", "-profile", "-P", "--ProfileManager"],
        Some(Profiled::Browser(Browser::Chromium) | Profiled::Editor(_)) => &["--user-data-dir"],
        _ => return false,
    };
    words.iter().any(|w| flags.iter().any(|f| w == f || w.starts_with(&format!("{f}="))))
}

/// Ghostty, unless the command says otherwise, starts an instance of its
/// own instead of giving its window to one on the desktop, starts in the
/// directory it's started in instead of your home folder when it thinks
/// the desktop started it, and keeps its shells where it runs, such as a
/// workspace's slice, instead of moving them to scopes of their own.
/// Alacritty needs nothing, nor does a Kitty given options of its own: each
/// start is an instance of its own in the directory it's started in. (The
/// Kitty or Ghostty that is the profile's terminal is shared, see `Shared`
/// and `ghostty_args`.) With
/// `kept`, what the terminal runs is kept running by insulrd, so Ghostty
/// and Kitty don't ask before their window closes: closing it stops
/// nothing.
///
/// `env` is what the programs the terminal starts get in place of its own
/// (see `ambient::pane_terminal_env`), which each of the three has an
/// option for: Ghostty's `env`, Kitty's `env` and Alacritty's `[env]`
/// reach what they run and leave the terminal's own environment alone, so
/// the terminal still shows in this pane. A variable the command sets that
/// way itself is left as it set it.
fn with_terminal(mut words: Vec<String>, kept: bool, env: &[(String, String)]) -> Vec<String> {
    let program = words.first().map(|w| w.rsplit('/').next().unwrap_or(w).to_string());
    let second = words.get(1).cloned().unwrap_or_default();
    match program.as_deref() {
        // `kitty +kitten` and `kitty @` run one of its commands instead
        Some("kitty") if !second.starts_with(['+', '@']) => {
            for (name, value) in env.iter().rev() {
                if !words.iter().any(|w| w.starts_with(&format!("env={name}="))) {
                    words.splice(1..1, ["-o".to_string(), format!("env={name}={value}")]);
                }
            }
            if kept && !words.iter().any(|w| w.contains("confirm_os_window_close")) {
                words.splice(1..1, ["-o".to_string(), "confirm_os_window_close=0".to_string()]);
            }
        }
        // as do `alacritty msg` and `alacritty migrate`
        Some("alacritty") if !matches!(second.as_str(), "msg" | "migrate") => {
            for (name, value) in env.iter().rev() {
                if !words.iter().any(|w| w.starts_with(&format!("env.{name}="))) {
                    words.splice(1..1, ["-o".to_string(), format!("env.{name}={}", toml_string(value))]);
                }
            }
        }
        // and `ghostty +action`
        Some("ghostty") if !second.starts_with('+') => {
            for (name, value) in env.iter().rev() {
                if !words.iter().any(|w| w.starts_with(&format!("--env={name}="))) {
                    words.insert(1, format!("--env={name}={value}"));
                }
            }
            let mut flags = vec!["--gtk-single-instance=false", "--working-directory=inherit", "--linux-cgroup=never"];
            if kept {
                flags.push("--confirm-close-surface=false");
            }
            for flag in flags {
                let name = flag.split('=').next().unwrap_or(flag);
                if !words.iter().any(|w| w == name || w.starts_with(&format!("{name}="))) {
                    words.insert(1, flag.into());
                }
            }
        }
        _ => {}
    }
    words
}

/// What the Ghostty a profile's terminal panes share is asked for, as its
/// command line would say it, to open a window running `command` in `cwd`
/// with `env` added to its own environment. Ghostty takes a window's
/// options, but not its `env`, so `command` runs through `env`.
fn ghostty_args(cwd: &Path, env: &[(String, String)], command: Vec<String>) -> Vec<String> {
    let mut args = vec![format!("--working-directory={}", cwd.display()), "-e".into()];
    if !env.is_empty() {
        args.push("env".into());
        args.extend(env.iter().map(|(name, value)| format!("{name}={value}")));
    }
    args.extend(command);
    args
}

/// `path`, a `PATH`, as Ghostty gives it to what it runs: with the
/// directory `program` is in last, unless it's there.
fn with_directory_of(program: &str, path: &str) -> String {
    let real = glib::find_program_in_path(program).and_then(|program| program.canonicalize().ok());
    match real.as_deref().and_then(Path::parent).and_then(Path::to_str) {
        Some(dir) if !path.split(':').any(|d| d == dir) => format!("{path}:{dir}"),
        _ => path.to_string(),
    }
}

/// `value` as a string in TOML, which Alacritty's `-o` takes.
fn toml_string(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn succeeded(status: i32) -> bool {
    libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0
}

/// How `program` ended, from its wait status.
fn status_text(program: &str, status: i32) -> String {
    if libc::WIFEXITED(status) {
        match libc::WEXITSTATUS(status) {
            0 => gettext!("{program} closed.", program),
            127 => gettext!("{program} couldn't be started.", program),
            status => gettext!("{program} exited with status {status}.", program, status),
        }
    } else {
        gettext!("{program} stopped (signal {signal}).", program, signal = libc::WTERMSIG(status))
    }
}

/// Whether a pane's instance has this profile open.
fn held_by_pane(program: Profiled, kin: &str, profile: &[String]) -> bool {
    find_instance(program, kin, profile, None).is_some() || kept_record(program, kin, profile, None).is_some()
}

/// The program and the arguments that pick its profile: run with more
/// arguments added, they reach the instance `words` started (see
/// `Instance`).
fn handoff(words: &[String]) -> Vec<String> {
    let program = words.first().and_then(|w| Profiled::of(w));
    let mut out = words[..1].to_vec();
    let mut rest = words[1..].iter();
    while let Some(w) = rest.next() {
        match program {
            Some(Profiled::Browser(Browser::Firefox)) if ["--profile", "-profile", "-P"].contains(&w.as_str()) => {
                out.push(w.clone());
                out.extend(rest.next().cloned());
            }
            Some(Profiled::Editor(_)) if w == "--user-data-dir" => {
                out.push(w.clone());
                out.extend(rest.next().cloned());
            }
            Some(Profiled::Browser(Browser::Chromium) | Profiled::Editor(_)) if w.starts_with("--user-data-dir=") => {
                out.push(w.clone())
            }
            _ => {}
        }
    }
    out
}

/// The paths an editor's command opens: its words other than the program,
/// its flags and its data folder.
fn opened(words: &[impl AsRef<std::ffi::OsStr>]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = words.iter().skip(1).map(|w| w.as_ref().to_string_lossy().into_owned());
    while let Some(w) = rest.next() {
        if w == "--user-data-dir" {
            rest.next();
        } else if !w.starts_with('-') {
            out.push(w);
        }
    }
    out
}

/// The pages a browser's command opens: its words other than the program,
/// its flags and its profile.
fn pages(words: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = words.iter().skip(1);
    while let Some(w) = rest.next() {
        if ["--profile", "-profile", "-P"].contains(&w.as_str()) {
            rest.next();
        } else if !w.starts_with('-') {
            out.push(w.clone());
        }
    }
    out
}

/// Whether a running instance, on the desktop or in another pane, has the
/// default profile of `program` open.
fn in_use(program: &str) -> bool {
    let config = glib::user_config_dir();
    if let Some(Profiled::Editor(editor)) = Profiled::of(program) {
        return editor::locked(editor, None);
    }
    let Some((browser, (_, _, dir))) = known_browser(program) else { return false };
    match browser {
        Browser::Firefox => {
            let mut roots = vec![glib::home_dir().join(dir)];
            if *dir == ".mozilla/firefox" {
                roots.push(config.join("mozilla/firefox"));
            }
            roots.iter().any(|root| {
                let ini = std::fs::read_to_string(root.join("profiles.ini")).unwrap_or_default();
                firefox_defaults(root, &ini).iter().any(|dir| locked(&dir.join("lock")))
            })
        }
        _ => locked(&config.join(dir).join("SingletonLock")),
    }
}

/// The profiles `profiles.ini` makes the default: one per installation
/// (`[Install...]` sections), and the older `Default=1` one.
fn firefox_defaults(root: &Path, ini: &str) -> Vec<PathBuf> {
    let mut sections: Vec<(&str, Vec<(&str, &str)>)> = Vec::new();
    for line in ini.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push((name, Vec::new()));
        } else if let (Some((key, value)), Some(section)) = (line.split_once('='), sections.last_mut()) {
            section.1.push((key.trim(), value.trim()));
        }
    }
    let get = |keys: &[(&str, &str)], key: &str| keys.iter().find(|(k, _)| *k == key).map(|(_, v)| v.to_string());
    let mut out = Vec::new();
    for (name, keys) in &sections {
        let path = if name.starts_with("Install") {
            get(keys, "Default")
        } else if name.starts_with("Profile") && get(keys, "Default").as_deref() == Some("1") {
            get(keys, "Path")
        } else {
            None
        };
        let Some(path) = path else { continue };
        let relative = get(keys, "IsRelative").as_deref() != Some("0") && !path.starts_with('/');
        out.push(if relative { root.join(path) } else { PathBuf::from(path) });
    }
    out
}

/// A new Firefox profile skips the default browser question and, when
/// `certutil` is installed, trusts Insulr's CA as browser panes do. A new
/// data folder for an editor gets links to your settings (see
/// `editor::prepare`).
fn prepare_profile(words: &[String]) {
    if let Some(Profiled::Editor(editor)) = words.first().and_then(|w| Profiled::of(w)) {
        let Some(at) = words.iter().position(|w| w == "--user-data-dir") else { return };
        let Some(dir) = words.get(at + 1).map(PathBuf::from) else { return };
        if dir.starts_with(paths::data_dir()) && !dir.exists() {
            editor::prepare(editor, &dir);
        }
        return;
    }
    let Some(at) = words.iter().position(|w| w == "--profile") else { return };
    let Some(dir) = words.get(at + 1).map(PathBuf::from) else { return };
    if !dir.starts_with(paths::data_dir()) || dir.exists() {
        return;
    }
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let _ = std::fs::write(dir.join("user.js"), "user_pref(\"browser.shell.checkDefaultBrowser\", false);\n");
}

fn free_profile(root: &Path, name: &str, in_use: impl Fn(&PathBuf) -> bool) -> PathBuf {
    (1..)
        .map(|n| root.join(if n == 1 { name.to_string() } else { format!("{name}-{n}") }))
        .find(|dir| !in_use(dir))
        .unwrap()
}

/// Both browsers lock a profile with a symlink naming the host and the pid
/// that holds it ("host:+pid" for Firefox, "host-pid" for Chromium).
fn locked(lock: &Path) -> bool {
    let Ok(target) = std::fs::read_link(lock) else { return false };
    let target = target.to_string_lossy();
    let pid = target.rsplit(['+', '-']).next().and_then(|p| p.parse::<i32>().ok());
    pid.is_some_and(signals::runs_as_you)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminals_settings_give_its_background() {
        let ghostty = "font-size = 11\nbackground = #262427\nbackground-opacity = 0.9\nforeground = #fcfcfa\n";
        let color = background_in(ghostty).unwrap();
        assert_eq!(color.to_str(), "rgba(38,36,39,0.9)");
        assert_eq!(background_in("background = #000000\n").unwrap().to_str(), "rgb(0,0,0)");
        // Not the color of something else's background.
        assert!(background_in("selection-background = #ffffff\n").is_none());
        assert!(background_in("").is_none());
    }

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn firefox_gets_a_profile() {
        let words = with_profile(words("firefox https://example.org"), Some("app1"), "work", AppProfile::Workspace);
        assert_eq!(words[1], "--new-instance");
        assert_eq!(words[2], "--profile");
        assert!(words[3].ends_with("apps/firefox/app1") || words[3].contains("apps/firefox/app1-"));
        assert_eq!(words[4], "https://example.org");
    }

    #[test]
    fn firefox_keeps_its_default_profile() {
        let got = with_profile(words("firefox https://example.org"), Some("app1"), "default", AppProfile::Default);
        assert_eq!(got, words("firefox --new-instance https://example.org"));
    }

    #[test]
    fn named_profiles_are_kept() {
        for mode in AppProfile::ALL {
            assert_eq!(with_profile(words("firefox -P work"), None, "default", mode), words("firefox -P work"));
        }
    }

    #[test]
    fn browsers_built_on_chromium_and_firefox() {
        assert_eq!(browser_of("/usr/bin/brave"), Some(Browser::Chromium));
        assert_eq!(browser_of("librewolf"), Some(Browser::Firefox));
        assert_eq!(browser_of("firefox-beta"), Some(Browser::Firefox));
        assert_eq!(browser_of("epiphany"), None);
        // Chrome shares Chromium's profiles, as before; the others have their own
        assert_eq!(kin("google-chrome-stable"), "chromium");
        assert_eq!(kin("/usr/bin/brave"), "brave");
        assert_eq!(kin("firefox-developer-edition"), "firefox");
        assert_eq!(label("vivaldi-stable"), "Vivaldi");
        let got = with_profile(words("brave"), Some("app1"), "default", AppProfile::Workspace);
        assert!(got.iter().any(|w| w.starts_with("--user-data-dir=") && w.contains("/apps/brave/")), "{got:?}");
        assert!(got.iter().any(|w| w == "--enable-wayland-ime"), "{got:?}");
        assert!(knows_browser("vivaldi --incognito") && !knows_browser("epiphany"));
    }

    #[test]
    fn chromium_gets_its_input_method_flags() {
        let words = with_profile(words("/usr/bin/chromium"), None, "default", AppProfile::Workspace);
        assert!(words.iter().any(|w| w == "--enable-wayland-ime"));
        assert!(words.iter().any(|w| w == "--wayland-text-input-version=3"));
        assert!(words.iter().any(|w| w.starts_with("--user-data-dir=") && w.contains("apps/chromium/host")));
    }

    #[test]
    fn insulr_profiles_have_their_own() {
        let profile = |workspace, profile| {
            let words = with_profile(words("firefox"), workspace, profile, AppProfile::Profile);
            words[words.iter().position(|w| w == "--profile").unwrap() + 1].clone()
        };
        let dir = |d: &str| d.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches('-').to_string();
        // the default profile's, where Insulr kept everything before profiles
        assert!(dir(&profile(Some("app1"), "default")).ends_with("insulr/apps/firefox/@profile"));
        assert!(dir(&profile(Some("app1"), "work")).ends_with("insulr/profiles/work/apps/firefox/@profile"));
        assert_eq!(profile(Some("app1"), "work"), profile(None, "work"));
        // the Host view's own, per Insulr profile
        let host = with_profile(words("chromium"), None, "work", AppProfile::Workspace);
        assert!(
            host.iter().any(|w| w.starts_with("--user-data-dir=") && w.contains("profiles/work/apps/chromium/host"))
        );
    }

    #[test]
    fn chromium_keeps_its_default_profile() {
        let words = with_profile(words("google-chrome-stable"), None, "default", AppProfile::Default);
        assert_eq!(words.len(), 3);
        assert!(words.iter().all(|w| !w.starts_with("--user-data-dir")));
    }

    #[test]
    fn profiles_on_another_machine_are_kept_there() {
        let firefox =
            with_profile_there(words("firefox https://example.org"), Some("work/app1"), "work", AppProfile::Workspace);
        assert_eq!(
            firefox[1..4],
            ["--new-instance".to_string(), "--profile".into(), format!("{THERE_DATA}/work/firefox/app1")]
        );
        let line = line_there(&firefox);
        assert!(line.starts_with(
            "p=\"${XDG_DATA_HOME:-$HOME/.local/share}/insulr/apps\"; (umask 077; mkdir -p \"$p\"); \
             [ -d \"$p\"/work/firefox/app1 ] || { mkdir -p "
        ));
        assert!(line.ends_with("exec firefox --new-instance --profile \"$p\"/work/firefox/app1 https://example.org"));
        let chromium = with_profile_there(words("chromium"), None, "default", AppProfile::Profile);
        assert!(line_there(&chromium).ends_with(&format!("--user-data-dir=\"$p\"/default/chromium/{PROFILE_DIR}")));
        let host = with_profile_there(words("code /srv/app"), None, "default", AppProfile::Workspace);
        let name = Editor::VsCode.name();
        assert!(line_there(&host).ends_with(&format!("exec code --user-data-dir \"$p\"/default/{name}/host /srv/app")));
        // the program's own profile, and what isn't a browser or an editor, as typed
        let default = with_profile_there(words("firefox"), Some("app1"), "default", AppProfile::Default);
        assert_eq!(line_there(&default), "exec firefox --new-instance");
        let named = with_profile_there(words("firefox -P work"), None, "default", AppProfile::Workspace);
        assert_eq!(line_there(&named), "exec firefox -P work");
        let quoted = ["gitg".to_string(), "--all".into(), "it's here".into()];
        assert_eq!(line_there(&quoted), r"exec gitg --all 'it'\''s here'");
        // sh takes each as it is
        for words in [&firefox, &chromium, &host] {
            let checked = std::process::Command::new("sh").args(["-n", "-c", &line_there(words)]).status().unwrap();
            assert!(checked.success());
        }
    }

    #[test]
    fn other_programs_are_untouched() {
        for mode in AppProfile::ALL {
            assert_eq!(
                with_profile(words("gnome-text-editor notes.txt"), Some("app1"), "default", mode),
                words("gnome-text-editor notes.txt")
            );
        }
    }

    #[test]
    fn editors_get_a_data_folder() {
        let got = with_profile(words("code /src/app"), Some("app1"), "default", AppProfile::Workspace);
        assert_eq!(got[1], "--user-data-dir");
        assert!(got[2].ends_with("apps/vscode/app1") || got[2].contains("apps/vscode/app1-"));
        assert_eq!(got[3], "/src/app");
        // new windows reach the instance with the same data folder
        assert_eq!(handoff(&got), got[..3]);
        assert_eq!(opened(&got), words("/src/app"));
        let zed = with_profile(words("zeditor"), None, "work", AppProfile::Profile);
        assert!(zed[2].contains("profiles/work/apps/zed/@profile"));
        assert_eq!(Profiled::of("zeditor").map(Profiled::new_window), Some("--new"));
        // their own, as outside Insulr, and the one the command picks
        assert_eq!(with_profile(words("zeditor /src"), None, "default", AppProfile::Default), words("zeditor /src"));
        let named = words("codium --user-data-dir /d /src");
        assert_eq!(with_profile(named.clone(), None, "default", AppProfile::Workspace), named);
        assert_eq!(opened(&named), words("/src"));
        // the others keep one instance per data folder no one picks
        for other in ["nvim", "gnome-text-editor --standalone", "kitty nvim"] {
            assert_eq!(with_profile(words(other), Some("app1"), "default", AppProfile::Workspace), words(other));
        }
    }

    #[test]
    fn programs_have_scopes_named_for_them() {
        let argv = |words: &[&str]| words.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
        let (name, description) = scope_of(&argv(&["/usr/bin/firefox", "--new-instance"]), 42).unwrap();
        assert_eq!(
            (name.as_str(), description.as_str()),
            ("app-insulr-firefox-42.scope", "firefox launched by Insulr")
        );
        let shell = argv(&[
            "/x/insulr",
            "workspace",
            "shell",
            "app1",
            "--directory",
            "/src",
            "--",
            "'gnome-text-editor'",
            "'a b'",
        ]);
        assert_eq!(scope_of(&shell, 7).unwrap().0, "app-insulr-gnome\\x2dtext\\x2deditor-7.scope");
        assert_eq!(scope_of(&argv(&["insulr", "workspace", "shell", "app1"]), 7), None);
    }

    #[test]
    fn ghostty_gets_an_instance_of_its_own() {
        let got = with_terminal(words("/usr/bin/ghostty -e htop"), false, &[]);
        for flag in ["--gtk-single-instance=false", "--working-directory=inherit", "--linux-cgroup=never"] {
            assert!(got.contains(&flag.to_string()), "{flag}");
        }
        assert!(!got.iter().any(|w| w.contains("confirm")));
        assert_eq!(got[got.len() - 2..], words("-e htop"));
        // what the command picks itself stays
        let got = with_terminal(words("ghostty --working-directory=/srv --gtk-single-instance=true"), false, &[]);
        assert!(!got.iter().any(|w| w == "--working-directory=inherit" || w == "--gtk-single-instance=false"));
        assert_eq!(with_terminal(words("ghostty +list-fonts"), false, &[]), words("ghostty +list-fonts"));
        for other in ["kitty", "alacritty --working-directory /srv", "firefox"] {
            assert_eq!(with_terminal(words(other), false, &[]), words(other));
        }
    }

    #[test]
    fn terminals_showing_a_kept_one_close_without_asking() {
        let got = with_terminal(words("ghostty -e insulr terminal attach a1 --in-pane"), true, &[]);
        assert!(got.contains(&"--confirm-close-surface=false".to_string()));
        assert_eq!(got[got.len() - 6..], words("-e insulr terminal attach a1 --in-pane"));
        let got = with_terminal(words("kitty insulr terminal attach a1 --in-pane"), true, &[]);
        assert_eq!(got, words("kitty -o confirm_os_window_close=0 insulr terminal attach a1 --in-pane"));
        // one that sets it keeps what it set
        let own = words("kitty -o confirm_os_window_close=2 insulr terminal attach a1");
        assert_eq!(with_terminal(own.clone(), true, &[]), own);
        assert_eq!(
            with_terminal(words("alacritty -e insulr terminal attach a1"), true, &[]),
            words("alacritty -e insulr terminal attach a1")
        );
    }

    #[test]
    fn terminals_give_what_they_start_another_display() {
        let env =
            [("WAYLAND_DISPLAY".to_string(), "insulr-apps-x".to_string()), ("DISPLAY".to_string(), ":0".to_string())];
        let got = with_terminal(words("ghostty -e htop"), false, &env);
        let at = |got: &[String], word: &str| got.iter().position(|w| w == word).unwrap_or_else(|| panic!("{word}"));
        assert!(at(&got, "--env=WAYLAND_DISPLAY=insulr-apps-x") < at(&got, "-e"), "{got:?}");
        assert!(at(&got, "--env=DISPLAY=:0") < at(&got, "-e"), "{got:?}");
        assert_eq!(
            with_terminal(words("/usr/bin/alacritty -e htop"), false, &env),
            [
                "/usr/bin/alacritty",
                "-o",
                "env.WAYLAND_DISPLAY=\"insulr-apps-x\"",
                "-o",
                "env.DISPLAY=\":0\"",
                "-e",
                "htop"
            ]
        );
        assert_eq!(
            with_terminal(words("kitty --class mine htop"), true, &env),
            words(
                "kitty -o confirm_os_window_close=0 -o env=WAYLAND_DISPLAY=insulr-apps-x -o env=DISPLAY=:0 --class \
                 mine htop"
            )
        );
        // what the command sets itself stays as it set it
        let got = with_terminal(words("ghostty --env=DISPLAY=:7"), false, &env);
        assert!(got.contains(&"--env=DISPLAY=:7".to_string()) && !got.contains(&"--env=DISPLAY=:0".to_string()));
        assert!(got.contains(&"--env=WAYLAND_DISPLAY=insulr-apps-x".to_string()));
        // their own commands, and other programs, get none of it
        for other in ["kitty +kitten icat a.png", "kitty @ ls", "alacritty msg create-window", "ghostty +list-fonts"] {
            assert_eq!(with_terminal(words(other), false, &env), words(other));
        }
        assert_eq!(with_terminal(words("firefox"), false, &env), words("firefox"));
        assert_eq!(toml_string(r#"a\b"c"#), r#""a\\b\"c""#);
    }

    #[test]
    fn kitty_as_the_terminal_is_shared() {
        let kitty = Settings { terminal: Terminal::Kitty, ..Settings::default() };
        let shared = |line: &str, settings: &Settings| shared_terminal(&words(line), settings);
        assert_eq!(shared("kitty", &kitty), Some((Terminal::Kitty, Vec::new())));
        assert_eq!(shared("/usr/bin/kitty nvim notes.md", &kitty), Some((Terminal::Kitty, words("nvim notes.md"))));
        assert_eq!(
            shared("kitty insulr terminal attach a1 --in-pane -- zsh", &kitty),
            Some((Terminal::Kitty, words("insulr terminal attach a1 --in-pane -- zsh")))
        );
        // options of its own, another terminal, or Kitty not the terminal
        assert_eq!(shared("kitty --class mine", &kitty), None);
        assert_eq!(shared("alacritty -e zsh", &kitty), None);
        assert_eq!(shared("ghostty -e zsh", &kitty), None);
        assert_eq!(shared("kitty", &Settings::default()), None);
    }

    #[test]
    fn ghostty_as_the_terminal_is_shared_for_a_command() {
        let ghostty = Settings { terminal: Terminal::Ghostty, ..Settings::default() };
        let shared = |line: &str, settings: &Settings| shared_terminal(&words(line), settings);
        assert_eq!(
            shared("ghostty -e insulr terminal attach a1 --in-pane -- zsh", &ghostty),
            Some((Terminal::Ghostty, words("insulr terminal attach a1 --in-pane -- zsh")))
        );
        assert_eq!(shared("/usr/bin/ghostty -e htop", &ghostty), Some((Terminal::Ghostty, words("htop"))));
        // its own shell, options of its own, or Ghostty not the terminal
        assert_eq!(shared("ghostty", &ghostty), None);
        assert_eq!(shared("ghostty -e", &ghostty), None);
        assert_eq!(shared("ghostty --font-size=14 -e htop", &ghostty), None);
        assert_eq!(shared("kitty htop", &ghostty), None);
        assert_eq!(shared("ghostty -e htop", &Settings::default()), None);
    }

    #[test]
    fn a_shared_ghostty_window_carries_the_panes_environment() {
        let env = vec![("INSULR_PANE".to_string(), "7".to_string()), ("PWD".to_string(), "/srv/a b".to_string())];
        assert_eq!(
            ghostty_args(Path::new("/srv/a b"), &env, words("insulr terminal attach a1 --in-pane -- zsh")),
            vec![
                "--working-directory=/srv/a b",
                "-e",
                "env",
                "INSULR_PANE=7",
                "PWD=/srv/a b",
                "insulr",
                "terminal",
                "attach",
                "a1",
                "--in-pane",
                "--",
                "zsh",
            ]
        );
        assert_eq!(ghostty_args(Path::new("/h"), &[], words("htop")), words("--working-directory=/h -e htop"));
    }

    #[test]
    fn a_link_is_from_the_pane_it_was_clicked_in() {
        let now = Instant::now();
        let ago = |secs| now.checked_sub(Duration::from_secs(secs));
        // though another pane was used since, before the terminal opened it
        assert!(used(ago(1), ago(1)) > used(None, ago(0)));
        assert!(used(ago(0), ago(0)) > used(ago(1), ago(1)));
        // One clicked long ago says nothing of a link picked with the keyboard.
        assert!(used(ago(60), ago(60)) < used(None, ago(0)));
        assert!(used(None, None) < used(None, ago(60)));
    }

    #[test]
    fn a_path_of_the_terminals_own_settings_is_found() {
        for line in
            ["env PATH=/opt/bin:${PATH}", "env = PATH=/opt/bin", "  env=PATH=/opt/bin", "env = \"PATH=/opt/bin\""]
        {
            assert!(gives_path(line), "{line}");
        }
        for line in ["# env PATH=/opt/bin", "env MANPATH=/opt/man", "env = FOO=PATH=1", "font-family = PATH"] {
            assert!(!gives_path(line), "{line}");
        }
    }

    #[test]
    fn a_shared_ghostty_has_an_id_of_its_own() {
        let id = ghostty_id("insulr-wayland-3885874-10");
        assert_eq!(id, format!("{}.ghostty_insulr_wayland_3885874_10", crate::APP_ID));
        assert!(gio::Application::id_is_valid(&id), "{id}");
        assert_eq!(object_path("dev.insulr.Insulr.ghostty_x_1"), "/dev/insulr/Insulr/ghostty_x_1");
        assert_eq!(object_path("org.my-app.Term"), "/org/my_app/Term");
        assert!(glib::Variant::is_object_path(&object_path(&id)));
    }

    #[test]
    fn kitty_listens_and_its_windows_are_told_apart() {
        let table = "Num       RefCount Protocol Flags    Type St Inode Path\n\
                     0000000000000000: 00000002 00000000 00010000 0001 01 4242 @kitty-ipc-1000-insulr-wayland-7-1\n\
                     0000000000000000: 00000003 00000000 00000000 0001 03 4243\n\
                     0000000000000000: 00000002 00000000 00010000 0001 01 4244 /run/user/1000/wl-0\n";
        assert!(listening(table, "@kitty-ipc-1000-insulr-wayland-7-1"));
        assert!(!listening(table, "@kitty-ipc-1000-insulr-wayland-7"));
        assert!(!listening("", "@kitty-ipc-1000-x"));
    }

    #[test]
    fn terminals_by_name_or_path() {
        let settings = Settings { custom_terminal: "wezterm start --always-new-process".into(), ..Settings::default() };
        for program in ["ghostty", "/usr/bin/kitty", "alacritty", "wezterm"] {
            assert!(is_terminal(program, &settings), "{program}");
        }
        for program in ["firefox", "builtin", "kitty-wrapper", "start", ""] {
            assert!(!is_terminal(program, &settings), "{program}");
        }
        assert!(!is_terminal("wezterm", &Settings::default()));
    }

    #[test]
    fn launchers_offer_the_browsers_until_changed() {
        let defaults = launchers(&Settings::default());
        assert_eq!(defaults.len(), 2);
        assert_eq!((defaults[0].label.as_str(), defaults[0].command.as_str()), ("Firefox", "firefox"));
        assert!(["Chromium", "Chrome"].contains(&defaults[1].label.as_str()), "{:?}", defaults[1]);
        let mine = vec![Launcher { label: "Files".into(), command: "nautilus --new-window".into() }];
        assert_eq!(launchers(&Settings { launchers: Some(mine.clone()), ..Settings::default() }), mine);
        assert!(launchers(&Settings { launchers: Some(Vec::new()), ..Settings::default() }).is_empty());
        assert_eq!(launcher_label("firefox -P work"), "Firefox");
        assert_eq!(launcher_label("/usr/bin/codium --new-window"), "VSCodium");
        assert_eq!(launcher_label("/usr/bin/nautilus --new-window"), "nautilus");
    }

    #[test]
    fn a_program_without_a_window_names_its_pane() {
        let called = |kind, command| untitled(kind, command, &Settings::default()).english;
        assert_eq!(called(Kind::App, "/usr/bin/nautilus --gapplication-service"), "nautilus");
        assert_eq!(called(Kind::App, "firefox -P work"), "Firefox");
        assert_eq!(called(Kind::App, "ghostty"), "ghostty");
        assert_eq!(called(Kind::Editor, "code /src"), "VS Code");
        assert_eq!(called(Kind::Editor, "ghostty -e vim /src"), "Editor");
        // One whose program came without saying what started it.
        assert_eq!(called(Kind::App, ""), "Application");
    }

    #[test]
    fn urls_go_to_the_instance_with_the_same_profile() {
        assert_eq!(handoff(&words("firefox --new-instance --profile /p https://a")), words("firefox --profile /p"));
        assert_eq!(handoff(&words("firefox --new-instance")), words("firefox"));
        assert_eq!(
            handoff(&words("chromium --wayland-text-input-version=3 --user-data-dir=/p https://a")),
            words("chromium --user-data-dir=/p")
        );
    }

    #[test]
    fn a_window_of_a_running_browser_opens_the_pages_asked_for() {
        assert_eq!(
            pages(&words("firefox --new-instance --profile /p https://a file.html")),
            words("https://a file.html")
        );
        assert_eq!(
            pages(&words("chromium --wayland-text-input-version=3 --user-data-dir=/p https://a")),
            words("https://a")
        );
        assert!(pages(&words("firefox -P work --private-window")).is_empty());
    }

    #[test]
    fn firefox_default_profiles_come_from_profiles_ini() {
        let ini = "[Profile1]\nName=old\nIsRelative=1\nPath=abc.default\nDefault=1\n\n\
                   [Profile0]\nName=work\nIsRelative=0\nPath=/srv/work\n\n\
                   [Install4F96D1932A9F858E]\nDefault=xyz.default-release\nLocked=1\n\n\
                   [General]\nStartWithLastProfile=1\nVersion=2\n";
        let root = Path::new("/home/u/.config/mozilla/firefox");
        assert_eq!(firefox_defaults(root, ini), vec![root.join("abc.default"), root.join("xyz.default-release")]);
        assert!(firefox_defaults(root, "").is_empty());
    }
}
