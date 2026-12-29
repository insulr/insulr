//! The windows as insulrd keeps them (see `insulr_core::windows`): where
//! the panes that are kept are shown, in which window, view and tab, and
//! how each tab's are split, with the peeks beside the tabs. Insulr takes
//! them from insulrd as it starts, puts its own there as they change, and
//! follows what another Insulr attached to the same insulrd puts, so that
//! they all show the same windows and the next one started puts them back
//! where they were.
//!
//! insulrd numbers what's put (its revision) and takes a put only from
//! the revision it has. `mine` is what this Insulr last put, or showed
//! once it had followed another's, and what its windows are compared with
//! to see whether they changed here; `base` and `theirs` are the revision
//! and the windows insulrd had then. Another Insulr's windows that differ
//! from these only in what each has its own of (see `Windows::differs`)
//! change nothing here and are answered with nothing, which is what lets
//! two Insulrs showing different tabs come to rest.
//!
//! Whether a peek is open is each Insulr's own too: one that another
//! Insulr opened is hidden here.

use std::collections::HashSet;

use insulr_core::terminals::Info;
use insulr_core::windows::{
    MixedPlace, Peek, Seen, Shape, Tab, Unshown, VERSION, View as KeptView, Window, Windows, mixed_order,
};

use super::*;

use crate::data::Key;
use crate::i18n::{Said, gettext, said};

/// On a tab's root, or what holds a peek's panes: what tells it from every
/// other in the windows insulrd keeps, in every Insulr that shows it.
const KEPT_ID: Key<String> = Key::new("insulr-kept-id");
/// On a pane standing for one this Insulr can't show: what it is, as it
/// was read, which is written back as it was.
const UNSHOWN: Key<Shape> = Key::new("insulr-unshown");
/// On one standing for a program that another Insulr shows: its keeper.
const ELSEWHERE: Key<String> = Key::new("insulr-elsewhere");

/// What a pane this Insulr can't show is, for a window.
fn unshown(what: Unshown) -> Said {
    match what {
        // Translators: A program that keeps running without Insulr.
        Unshown::Program(Some(machine)) => said!("A program kept running on {machine}", machine),
        Unshown::Program(None) => said!("A program kept running for an application pane"),
        // Translators: {id} is the terminal's, such as t9.
        Unshown::Terminal(id, machine) => said!("Terminal {id} on {machine}", id, machine),
        // Translators: {kind} is the kind's name in a file, in English.
        Unshown::Unknown(Some(kind)) => said!("A pane of a kind this Insulr doesn't know ({kind})", kind),
        Unshown::Unknown(None) => said!("A pane of a kind this Insulr doesn't know"),
    }
}

/// What this Insulr knows of the windows insulrd keeps.
#[derive(Default)]
pub(super) struct Following {
    /// The revision of insulrd's windows this Insulr's were last brought
    /// in line with.
    base: Cell<u64>,
    /// insulrd's windows at `base`: what tells a change another Insulr
    /// made from one made here that it hasn't heard of yet.
    theirs: RefCell<Windows>,
    /// This Insulr's windows as it last put them, or as they were once
    /// another's had been followed. Different from the windows now, they
    /// changed here and are put.
    mine: RefCell<Option<Windows>>,
    /// The windows on their way to insulrd, while a put is.
    putting: RefCell<Option<Windows>>,
    /// What another Insulr put meanwhile, to follow once the put is over.
    held: RefCell<Option<daemon::Windows>>,
    /// The windows as the last Insulr left them, with the panes that have
    /// ended since.
    at_start: RefCell<Option<Windows>>,
    /// The last put failed, which was said: the next that does isn't,
    /// until one goes through.
    failing: Cell<bool>,
}

/// What a pane in the windows shows, kept running, as this Insulr finds
/// it before a pane here shows it: a tab of the windows takes it, or as
/// Insulr starts, one with none gets a tab of its own (see `home`).
pub(super) enum Running {
    /// A terminal insulrd keeps.
    Terminal(Box<Kept>),
    /// View `view` of keeper `keeper`, on this machine, whose pane was in
    /// view `home`.
    App { keeper: String, view: u64, home: String },
    /// A program on this machine that another Insulr shows, for a pane here
    /// to stand in for.
    Elsewhere(Box<app::KeptApp>),
    /// A program on this machine whose keeper this Insulr can't show.
    Unreachable,
    /// Terminal `terminal` of the insulrd of `host`, a host this machine
    /// has linked to, with what `far::restore` makes its pane again from.
    /// Whether it still runs there is for its pane to find out, through
    /// the link.
    Far { host: String, terminal: String, saved: serde_json::Value },
}

impl Running {
    /// The view whose tab it goes in, where the windows have no place
    /// for it; none for one this Insulr can't show.
    pub fn home(&self) -> Option<&str> {
        match self {
            Running::Terminal(kept) => Some(&kept.0.view),
            Running::App { home, .. } => Some(home),
            Running::Elsewhere(_) | Running::Unreachable | Running::Far { .. } => None,
        }
    }

    /// When it started, for those given tabs of their own to be in that
    /// order: a terminal by when insulrd started it, and a program after
    /// the terminals.
    pub fn since(&self) -> (u64, &str) {
        match self {
            Running::Terminal(kept) => (kept.1.created, &kept.1.id),
            Running::App { keeper, .. } => (u64::MAX, keeper),
            Running::Far { terminal, .. } => (u64::MAX, terminal),
            Running::Elsewhere(_) | Running::Unreachable => (u64::MAX, ""),
        }
    }

    /// Ends it, as closing its pane would.
    pub fn end(self) {
        match self {
            Running::Terminal(kept) => {
                let (_, info) = *kept;
                glib::spawn_future_local(async move {
                    let _ = daemon::call(Request::CloseTerminal { id: info.id }).await;
                });
            }
            Running::App { keeper, .. } => app::close_kept(&keeper),
            // Its pane ends it there, through the link.
            Running::Elsewhere(_) | Running::Unreachable | Running::Far { .. } => {}
        }
    }
}

/// The panes a tab is made of as the windows are brought in line with
/// what's kept: those kept running that no pane shows yet, and the panes
/// this Insulr shows already, which go where they're shown now rather
/// than being made again.
#[derive(Default)]
pub(super) struct Panes {
    /// What's kept running that no pane shows yet, by what tells the pane
    /// that shows it from every other (see `Shape::identity`).
    pub kept: HashMap<String, Running>,
    /// The panes shown, by what tells each from every other (see
    /// `Shape::identity`). Each is held here until a tab takes it, so one
    /// taken out of its tab meanwhile isn't closed.
    shown: HashMap<String, Vec<gtk::Widget>>,
    /// The panes shown where the windows have them already.
    placed: HashSet<gtk::Widget>,
    /// The tabs panes were taken from, which close when that leaves them
    /// empty.
    left: Vec<gtk::Widget>,
    /// Where each pane taken out of its tab or peek was.
    homes: Vec<Home>,
    /// The window's widget that had the keyboard focus before a pane was
    /// taken from its place, which gets it back.
    focused: Vec<(Rc<App>, gtk::Widget)>,
}

/// Where a pane was: the view it runs in, and whether in a peek there.
struct Home {
    leaf: gtk::Widget,
    view: String,
    peek: bool,
}

impl Panes {
    /// With what's `kept` running, and no pane shown yet.
    pub fn of(kept: HashMap<String, Running>) -> Panes {
        Panes { kept, ..Panes::default() }
    }

    /// The pane shown already that `pane` says, held for a tab or a peek of
    /// `view`: one of that view's, which is where what it shows runs. One
    /// taken from its place already goes first. A viewer that's where it
    /// belongs stays there, as another can show its file.
    fn take_shown(&mut self, pane: &Shape, view: &str) -> Option<gtk::Widget> {
        let (homes, placed) = (&self.homes, &self.placed);
        let leaves = self.shown.get_mut(&pane.identity())?;
        let home = |leaf: &gtk::Widget| homes.iter().find(|home| home.leaf == *leaf);
        let taken = leaves
            .iter()
            .rposition(|leaf| panes::view_of(leaf).is_none() && home(leaf).is_some_and(|home| home.view == view));
        let viewer = matches!(pane.bare(), Shape::Viewer(_));
        let shown = || {
            let free = |leaf: &gtk::Widget| !(viewer && placed.contains(leaf));
            leaves.iter().rposition(|leaf| free(leaf) && panes::view_of(leaf).as_deref() == Some(view))
        };
        let at = taken.or_else(shown)?;
        Some(leaves.remove(at))
    }
}

/// When insulrd was known to have the terminal the pane `leaf` shows.
fn held_since(leaf: &gtk::Widget) -> Option<std::time::Instant> {
    terminal::held_since(leaf).or_else(|| app::held_since(leaf))
}

/// The terminals insulrd kept running when it was `asked` for them.
struct Listed {
    terminals: HashSet<String>,
    asked: std::time::Instant,
}

impl Listed {
    /// Whether terminal `id` still runs, which insulrd was known to have
    /// `since`: it's among them, or it started after insulrd was asked.
    fn runs(&self, id: &str, since: Option<std::time::Instant>) -> bool {
        self.terminals.contains(id) || since.is_some_and(|since| since > self.asked)
    }
}

/// A tab this Insulr shows, as the windows are brought in line.
struct Live {
    app: Rc<App>,
    view: String,
    tabs: adw::TabView,
    page: adw::TabPage,
    root: gtk::Widget,
    id: String,
    /// Its panes that are kept, by what tells each from every other.
    panes: Vec<(String, gtk::Widget)>,
}

/// A peek this Insulr has, open or hidden, as the windows are brought in
/// line.
struct LivePeek {
    app: Rc<App>,
    view: String,
    /// What holds its panes.
    holder: gtk::Widget,
    id: String,
    /// Its panes that are kept, by what tells each from every other.
    panes: Vec<(String, gtk::Widget)>,
}

/// Which of the tabs or peeks shown, `count` of them, each of the document's
/// is: the one with its id, else of those left the one that has the most of
/// its panes. `wanted` has the document's, each with its id. `is` says
/// whether the one at a place is the wanted one by its id, and `shares` how
/// many of the wanted one's panes it has.
fn matched<'a, T: Copy>(
    wanted: &[(&'a str, T)],
    count: usize,
    is: impl Fn(&str, T, usize) -> bool,
    shares: impl Fn(T, usize) -> usize,
) -> HashMap<&'a str, usize> {
    let mut found: HashMap<&str, usize> = HashMap::new();
    let mut taken: HashSet<usize> = HashSet::new();
    for (id, one) in wanted {
        if let Some(at) = (0..count).find(|at| is(id, *one, *at)) {
            found.insert(id, at);
            taken.insert(at);
        }
    }
    for (id, one) in wanted {
        if found.contains_key(id) {
            continue;
        }
        let free = (0..count).filter(|at| !taken.contains(at) && shares(*one, *at) > 0);
        if let Some(at) = free.max_by_key(|at| shares(*one, *at)) {
            found.insert(id, at);
            taken.insert(at);
        }
    }
    found
}

/// What tells the tab whose root is `root`, or the peek whose panes it
/// holds, from every other, given one if it has none yet.
fn kept_id(root: &gtk::Widget) -> String {
    if let Some(id) = KEPT_ID.get(root) {
        return id;
    }
    let id = insulr_core::terminals::new_id();
    set_kept_id(root, &id);
    id
}

fn set_kept_id(root: &gtk::Widget, id: &str) {
    KEPT_ID.set(root, id.to_string());
}

/// What the pane `leaf` is, when it's one that's kept: a terminal insulrd
/// keeps, in whichever terminal shows it, a terminal the insulrd of
/// another machine keeps, which outlives Insulr whatever the profile says,
/// an application pane whose program a keeper here keeps or a viewer, of a
/// profile that keeps its panes (`keeps`), or one standing for a pane this
/// Insulr can't show. A terminal insulrd has still to start isn't one yet:
/// another Insulr would find it missing, and take it to have ended.
fn kept_pane(leaf: &gtk::Widget, keeps: bool) -> Option<Shape> {
    if let Some(shape) = UNSHOWN.get(leaf) {
        return Some(shape);
    }
    if let Some(id) = terminal::kept_running(leaf).or_else(|| app::kept_running(leaf)) {
        return Some(Shape::Terminal(id));
    }
    if let Some((host, terminal, saved)) = crate::far::far_of(leaf) {
        return Some(Shape::Far { host, terminal, saved });
    }
    if !keeps {
        return None;
    }
    if let Some((app, view)) = app::kept_view(leaf) {
        return Some(Shape::App { app, view, machine: Some(paths::machine()) });
    }
    let viewer = panes::kind_of(leaf) == Some(Kind::Viewer);
    viewer.then(|| viewer::shown_path(leaf)).flatten().map(Shape::Viewer)
}

/// The name of the pane type the pane of `peek` with this identity was
/// opened as, if it was.
fn type_in<'a>(peek: &'a Peek, identity: &str) -> Option<&'a str> {
    let at = peek.shape.panes().iter().position(|pane| pane.identity() == identity)?;
    peek.types.get(at)?.as_deref()
}

/// Whether the pane `leaf` stands for one this Insulr can't show.
pub(super) fn stands_in(leaf: &gtk::Widget) -> bool {
    UNSHOWN.is_set(leaf)
}

/// What the program that the pane `leaf` stands for is running, when another
/// Insulr shows it: closing the pane here ends that too.
pub(super) fn busy_elsewhere(leaf: &gtk::Widget) -> Option<String> {
    app::busy_elsewhere(&ELSEWHERE.get(leaf)?, &super::settings_of(leaf)?.borrow())
}

/// Whether two tabs are arranged the same way, a main pane's share to
/// within what a divider shows.
fn same_arranged(a: Option<Arranged>, b: Option<Arranged>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            (a.arrangement, a.side, a.mains, a.columns) == (b.arrangement, b.side, b.mains, b.columns)
                && (a.share - b.share).abs() <= 0.002
        }
        (None, None) => true,
        _ => false,
    }
}

/// Follows the windows insulrd keeps, for as long as Insulr runs.
pub(super) fn watch(shared: &Rc<Shared>) {
    let (this, put) = (shared.clone(), daemon::watch_windows());
    glib::spawn_future_local(async move {
        while let Ok(mut theirs) = put.recv().await {
            // Only the latest is of use.
            while let Ok(later) = put.try_recv() {
                theirs = later;
            }
            this.follow(theirs);
        }
    });
}

impl Shared {
    /// Where every window shows the panes that are kept.
    fn snapshot(&self) -> Windows {
        let windows = self.windows().iter().filter_map(|app| app.snapshot()).collect();
        let mut windows = Windows { windows, rest: Default::default() };
        // What a newer Insulr says there that this one doesn't know.
        windows.keep_rest_of(&self.kept.theirs.borrow());
        windows
    }

    /// Whether the windows are neither closing nor ones that mustn't be
    /// put in place of what's kept: an insulrd that couldn't read its
    /// configuration has its terminals, but the windows can't show them
    /// where they were.
    fn keeps_windows(&self) -> bool {
        !(self.windows().is_empty() || self.quitting.get() || self.unread_config.get() || self.newer_session.get())
    }

    /// The windows as the last Insulr left them, for saying where a
    /// terminal that ended while Insulr was closed was shown.
    pub(super) fn windows_at_start(&self) -> Windows {
        let at_start = self.kept.at_start.borrow().clone();
        at_start.unwrap_or_default()
    }

    /// Takes the windows the last Insulr left, as Insulr starts: insulrd's.
    /// The first look at the windows puts them.
    pub(super) fn take_at_start(&self, within: std::time::Duration) -> Windows {
        let newer = |version: u32| {
            eprintln!("insulr: the windows were kept in format {version}, newer than {VERSION}; leaving them");
            self.newer_session.set(true);
            Windows::default()
        };
        let kept = &self.kept;
        kept.mine.take();
        kept.held.take();
        let windows = match daemon::windows_now(within) {
            Ok((revision, windows)) => {
                kept.base.set(revision);
                let theirs = Windows::of(windows).unwrap_or_else(newer);
                *kept.theirs.borrow_mut() = theirs.clone();
                // Put back as they are, they're put again only when that
                // leaves something out.
                *kept.mine.borrow_mut() = Some(theirs.clone());
                theirs
            }
            // They're taken when it answers: the first put is refused
            // while it has some.
            Err(_) => {
                kept.base.set(0);
                kept.theirs.take();
                Windows::default()
            }
        };
        *kept.at_start.borrow_mut() = Some(windows.clone());
        windows
    }

    /// The windows of `document` as this Insulr can show them, with what's
    /// kept running that's its own to show them with, by the pane that
    /// shows each (see `Running`): the terminals of `listed`, and the
    /// programs kept on this machine and the terminals of linked hosts that
    /// `document` has. Views and terminals are by the keys their workspaces
    /// have now; the views that have gone, the terminals that have ended
    /// and this machine's programs that have are left out. A far terminal
    /// is never taken for ended here: only its pane can tell, through the
    /// link.
    pub(super) fn showable(&self, mut document: Windows, listed: Vec<Info>) -> (Windows, HashMap<String, Running>) {
        let mut terminals: Vec<Kept> =
            listed.into_iter().filter_map(|info| Some((terminal::Saved::of(&info)?, info))).collect();
        // Views and terminals written down by the name of a workspace whose
        // key now has its profile in it.
        for window in &mut document.windows {
            if let Some(key) = window.view.as_deref().and_then(|view| self.rekeyed(view)) {
                window.view = Some(key);
            }
            for view in &mut window.views {
                if let Some(key) = self.rekeyed(&view.name) {
                    view.name = key;
                }
            }
        }
        for (saved, _) in &mut terminals {
            if let Some(key) = self.rekeyed(&saved.view) {
                saved.view = key;
            }
        }
        let mut kept: HashMap<String, Running> = terminals
            .into_iter()
            .map(|(saved, info)| {
                (Shape::Terminal(info.id.clone()).identity(), Running::Terminal(Box::new((saved, info))))
            })
            .collect();
        let here = paths::machine();
        for pane in document.panes() {
            let Shape::App { app, view, machine: Some(machine) } = pane else { continue };
            if *machine != here || kept.contains_key(&pane.identity()) {
                continue;
            }
            let running = match app::keeping(app, *view) {
                app::Keeping::Shows(info) => {
                    Running::App { keeper: app.clone(), view: *view, home: self.home_of(&info) }
                }
                app::Keeping::Elsewhere(info) => Running::Elsewhere(Box::new(info)),
                app::Keeping::Unreachable => Running::Unreachable,
                app::Keeping::Ended => continue,
            };
            kept.insert(pane.identity(), running);
        }
        // The windows of an Insulr that shows a host are that host's, whose
        // far terminals are of the hosts it links to, not this machine.
        if crate::far::shown().is_none() {
            for pane in document.panes() {
                let Shape::Far { host, terminal, saved } = pane else { continue };
                if insulr_core::hosts::is_known(host) {
                    let running = Running::Far { host: host.clone(), terminal: terminal.clone(), saved: saved.clone() };
                    kept.insert(pane.identity(), running);
                }
            }
        }
        let document = document.pruned(&|view| self.knows_view(view), &|pane| match pane {
            Shape::Terminal(_) => kept.contains_key(&pane.identity()),
            Shape::App { machine: Some(machine), .. } if *machine == here => kept.contains_key(&pane.identity()),
            _ => true,
        });
        (document, kept)
    }

    /// The key a view written down by the name of a workspace has now that
    /// it has its profile in it, when that's another.
    fn rekeyed(&self, view: &str) -> Option<String> {
        (!is_host(view)).then(|| self.key_of(view)).flatten().filter(|key| key != view)
    }

    /// The view the application pane a keeper's record says was in.
    fn home_of(&self, kept: &app::KeptApp) -> String {
        match &kept.workspace {
            Some(workspace) => self.rekeyed(workspace).unwrap_or_else(|| workspace.clone()),
            None => host_key(&kept.profile),
        }
    }

    /// The programs this app's keepers here keep that no pane of `document`
    /// shows, each for a tab of its own, those started first first; none
    /// that another Insulr shows.
    pub(super) fn unplaced_apps(&self, document: &Windows) -> Vec<Running> {
        let placed: HashSet<(&str, u64)> = document
            .panes()
            .filter_map(|pane| match pane {
                Shape::App { app, view, .. } => Some((app.as_str(), *view)),
                _ => None,
            })
            .collect();
        let mut unplaced = Vec::new();
        for (info, kept) in app::kept_apps() {
            for view in app::kept_views(&info.id) {
                if !placed.contains(&(info.id.as_str(), view)) {
                    unplaced.push(Running::App { keeper: info.id.clone(), view, home: self.home_of(&kept) });
                }
            }
        }
        unplaced
    }

    /// Whether `view` is one insulrd has: a workspace, one a newer insulrd
    /// sent that this build can't read included, or the Host view of a
    /// profile.
    pub(super) fn knows_view(&self, view: &str) -> bool {
        let status = self.status.borrow();
        match view.strip_prefix(HOST).and_then(|rest| rest.strip_prefix(':')) {
            Some(profile) => status.profile(profile).is_some(),
            None => status.workspaces.iter().any(|w| w.name == view) || status.unreadable.iter().any(|w| w == view),
        }
    }

    /// Puts where the windows show the panes that are kept, when that has
    /// changed here, for every Insulr attached to insulrd to show the
    /// same and the next one to put them back. With `all` false, what
    /// only this Insulr has its own of, such as the tab it shows, waits
    /// for a call with it true: nobody else is waiting for that.
    pub(super) fn save_session(self: &Rc<Self>, all: bool) {
        if !self.keeps_windows() || self.kept.putting.borrow().is_some() {
            return;
        }
        let windows = self.snapshot();
        let unchanged = match &*self.kept.mine.borrow() {
            Some(mine) if all => mine.same(&windows),
            Some(mine) => !mine.differs(&windows),
            None => false,
        };
        if unchanged {
            return;
        }
        self.put(windows);
    }

    /// Puts `windows` to insulrd without waiting for it. Refused because
    /// another Insulr put its own first, those are taken and followed,
    /// and what's still different here is put again.
    fn put(self: &Rc<Self>, windows: Windows) {
        let (this, base) = (self.clone(), self.kept.base.get());
        *self.kept.putting.borrow_mut() = Some(windows.clone());
        glib::spawn_future_local(async move {
            let put = daemon::put_windows(base, windows.value()).await;
            let kept = &this.kept;
            match put {
                Ok(revision) => {
                    kept.putting.take();
                    kept.failing.set(false);
                    kept.base.set(revision);
                    *kept.theirs.borrow_mut() = windows.clone();
                    *kept.mine.borrow_mut() = Some(windows);
                    // What another Insulr put since, if it did.
                    if let Some(theirs) = kept.held.take() {
                        this.follow(theirs);
                    }
                    this.save_session(false);
                }
                Err(daemon::Unput::Conflict) => {
                    let asked = daemon::windows().await;
                    kept.putting.take();
                    match newest(asked, kept.held.take()) {
                        Ok(theirs) => this.take(theirs, true),
                        Err(e) => eprintln!("insulr: couldn't take the windows insulrd keeps: {e}"),
                    }
                }
                // It keeps what it has until it's restarted.
                Err(daemon::Unput::UnreadConfig) => drop(kept.putting.take()),
                Err(daemon::Unput::Failed(e)) => {
                    kept.putting.take();
                    if !kept.failing.replace(true) {
                        eprintln!("insulr: couldn't put the windows to insulrd: {e}");
                    }
                }
            }
        });
    }

    /// Puts where the windows show the panes that are kept before Insulr
    /// closes, waiting a moment for insulrd to have them.
    pub(super) fn save_session_now(&self) {
        if !self.keeps_windows() {
            return;
        }
        let windows = self.snapshot();
        let kept = &self.kept;
        // To the pixel, for the next Insulr's first frame.
        if kept.putting.borrow().is_none() && kept.mine.borrow().as_ref() == Some(&windows) {
            return;
        }
        let put = |base: u64| daemon::put_windows_now(base, windows.value(), INSULRD_ANSWERS_WITHIN);
        let put = match put(kept.base.get()) {
            Err(daemon::Unput::Conflict) => {
                // The put on its way got there first, or another Insulr's
                // did, whose windows stay as they are.
                let Ok((revision, theirs)) = daemon::windows_now(INSULRD_ANSWERS_WITHIN) else { return };
                let Ok(theirs) = Windows::of(theirs) else { return };
                let ours = |known: &Option<Windows>| known.as_ref().is_some_and(|known| !known.differs(&theirs));
                kept.base.set(revision);
                if !(ours(&kept.putting.borrow()) || ours(&kept.mine.borrow())) || !theirs.differs(&windows) {
                    return;
                }
                put(revision)
            }
            put => put,
        };
        match put {
            Ok(revision) => {
                kept.base.set(revision);
                *kept.theirs.borrow_mut() = windows.clone();
                *kept.mine.borrow_mut() = Some(windows);
            }
            Err(daemon::Unput::Failed(e)) => eprintln!("insulr: couldn't put the windows to insulrd: {e}"),
            Err(_) => {}
        }
    }

    /// What another Insulr put, or this one: followed unless it's what
    /// the windows were brought in line with already.
    fn follow(self: &Rc<Self>, theirs: daemon::Windows) {
        let kept = &self.kept;
        if !self.keeps_windows() || theirs.revision <= kept.base.get() {
            return;
        }
        // This Insulr's own put comes back this way too: once insulrd has
        // answered it, what it has from before then is known.
        if kept.putting.borrow().is_some() {
            *kept.held.borrow_mut() = Some(theirs);
            return;
        }
        self.take(theirs, false);
    }

    /// Brings the windows in line with `theirs`, the windows insulrd keeps
    /// now. Those that differ from this Insulr's only in what each has
    /// its own of change nothing but the revision known. `refused` says
    /// they were taken because a put was refused, which is tried again
    /// from them.
    fn take(self: &Rc<Self>, theirs: daemon::Windows, refused: bool) {
        if !self.keeps_windows() {
            return;
        }
        let kept = &self.kept;
        let document = match Windows::of(theirs.windows) {
            Ok(document) => document,
            Err(version) => {
                eprintln!("insulr: a newer Insulr keeps the windows in format {version}; leaving them");
                self.newer_session.set(true);
                return;
            }
        };
        let before = self.snapshot();
        // Changed here since they were last put: those changes stay, where
        // the other Insulr changed something else.
        let changed = refused || !kept.mine.borrow().as_ref().is_some_and(|mine| mine.same(&before));
        let mut own = false;
        if before.differs(&document) {
            let listed = theirs.terminals.iter().map(|info| info.id.clone()).collect();
            let listed = Listed { terminals: listed, asked: theirs.asked };
            let (showable, running) = self.showable(document.clone(), theirs.terminals);
            let was = kept.theirs.borrow().clone();
            own = self.bring_in_line(&showable, &was, changed, running, &listed);
        }
        kept.base.set(theirs.revision);
        // What's still different here is put: what changed here and
        // stayed, and the panes kept that they had no place for.
        if changed || own {
            *kept.mine.borrow_mut() = Some(document.clone());
        } else if before.differs(&document) {
            *kept.mine.borrow_mut() = Some(self.snapshot());
        }
        *kept.theirs.borrow_mut() = document;
        if changed || own {
            self.save_session(true);
        }
    }

    /// Every tab the windows have.
    fn live(&self) -> Vec<Live> {
        let mut live = Vec::new();
        for app in self.windows() {
            let views: Vec<(String, adw::TabView)> =
                app.views.borrow().iter().map(|(name, view)| (name.clone(), view.tabs.clone())).collect();
            for (view, tabs) in views {
                let keeps = app.keeps_panes(&view);
                for page in (0..tabs.n_pages()).map(|i| tabs.nth_page(i)) {
                    let root = page.child();
                    let panes = panes::every(&root)
                        .into_iter()
                        .filter_map(|leaf| Some((kept_pane(&leaf, keeps)?.identity(), leaf)))
                        .collect();
                    live.push(Live {
                        app: app.clone(),
                        view: view.clone(),
                        tabs: tabs.clone(),
                        id: kept_id(&root),
                        page,
                        root,
                        panes,
                    });
                }
            }
        }
        live
    }

    /// Every peek the windows have, open or hidden.
    fn live_peeks(&self) -> Vec<LivePeek> {
        let mut live = Vec::new();
        for app in self.windows() {
            for peek in app.peeks() {
                let keeps = app.keeps_panes(&peek.view);
                let panes = panes::every(&peek.holder)
                    .into_iter()
                    .filter_map(|leaf| Some((kept_pane(&leaf, keeps)?.identity(), leaf)))
                    .collect();
                live.push(LivePeek {
                    app: app.clone(),
                    view: peek.view,
                    id: kept_id(&peek.holder),
                    holder: peek.holder,
                    panes,
                });
            }
        }
        live
    }

    /// The tab with id `id` in the windows insulrd keeps, if it's open here.
    fn tab_kept_as(&self, id: &str) -> Option<adw::TabPage> {
        self.windows().iter().find_map(|app| {
            let views = app.views.borrow();
            let mut pages = views.values().flat_map(|view| (0..view.tabs.n_pages()).map(|i| view.tabs.nth_page(i)));
            pages.find(|page| KEPT_ID.get(&page.child()).as_deref() == Some(id))
        })
    }

    /// Brings the windows in line with `document`, which another Insulr
    /// put: its windows and tabs open here, those it no longer has close,
    /// and names, colors, the tabs' order and tree, and each tab's panes
    /// go where it has them. Its peeks are hidden here, unless they're
    /// open, and those it no longer has go. A pane it has that's shown here
    /// moves there rather than being made again, so its program never
    /// notices.
    ///
    /// `was` is what insulrd kept before, which tells what the other
    /// Insulr changed: with `changed`, the windows changed here too since
    /// then, and what of a tab it left as it was, its panes, its name or
    /// its color, stays as it is here. What each
    /// Insulr has its own of, the view and tab shown and each tab's active
    /// pane, is taken only for the windows and tabs opened here now.
    ///
    /// `running` is what's kept running that the document's panes show
    /// (see `showable`). A kept pane the document has no place for goes
    /// when its terminal has ended, as `listed` says, or it's a viewer or an
    /// application pane the other Insulr closed. A terminal still running
    /// stays, in a tab of its own if its tab was laid out again, or in a
    /// peek of its own if its peek was, and true is returned for the windows
    /// to be put again with it.
    fn bring_in_line(
        self: &Rc<Self>,
        document: &Windows,
        was: &Windows,
        changed: bool,
        running: HashMap<String, Running>,
        listed: &Listed,
    ) -> bool {
        let Some(application) = self.last().and_then(|app| app.window.application()).and_downcast::<adw::Application>()
        else {
            return false;
        };
        let (live, peeks) = (self.live(), self.live_peeks());
        let mut panes = Panes::of(running);
        // What has the keyboard focus in each window keeps it.
        panes.focused = self
            .windows()
            .into_iter()
            .filter_map(|app| Some((app.clone(), gtk::prelude::GtkWindowExt::focus(&app.window)?)))
            .collect();
        for (identity, leaf) in live.iter().flat_map(|tab| &tab.panes).chain(peeks.iter().flat_map(|peek| &peek.panes))
        {
            panes.shown.entry(identity.clone()).or_default().push(leaf.clone());
            // Shown already.
            panes.kept.remove(identity);
        }
        let was_tabs: HashMap<&str, &Tab> =
            was.tabs().filter_map(|(_, _, tab)| Some((tab.id.as_deref()?, tab))).collect();
        let was_peeks: HashMap<&str, &Peek> = was.peeks().map(|(_, _, peek)| (peek.id.as_str(), peek)).collect();
        let was_panes: HashSet<String> = was.panes().map(Shape::identity).collect();
        let now_panes: HashSet<String> = document.panes().map(Shape::identity).collect();
        // A pane opened here since the windows were last put, which the
        // other Insulr can't have closed.
        let mine: HashSet<String> =
            self.kept.mine.borrow().iter().flat_map(|mine| mine.panes().map(Shape::identity)).collect();
        let new_here = |identity: &str| !was_panes.contains(identity) && !mine.contains(identity);

        // Which of the tabs shown each of the document's is, and which of
        // the peeks, each in its own view: its panes run there.
        let shares = |shape: &Shape, shown: &[(String, gtk::Widget)]| {
            let wanted: HashSet<String> = shape.panes().into_iter().map(Shape::identity).collect();
            shown.iter().filter(|(identity, _)| wanted.contains(identity)).count()
        };
        let wanted: Vec<(&str, (&str, &Shape))> = document
            .tabs()
            .filter_map(|(_, view, tab)| Some((tab.id.as_deref()?, (view.name.as_str(), &tab.shape))))
            .collect();
        let is = matched(
            &wanted,
            live.len(),
            |id, (view, _), at| live[at].id == id && live[at].view == view,
            |(view, shape), at| if live[at].view == view { shares(shape, &live[at].panes) } else { 0 },
        );
        let wanted_peeks: Vec<(&str, (&str, &Shape))> =
            document.peeks().map(|(_, view, peek)| (peek.id.as_str(), (view.name.as_str(), &peek.shape))).collect();
        let is_peek = matched(
            &wanted_peeks,
            peeks.len(),
            |id, (view, _), at| peeks[at].id == id && peeks[at].view == view,
            |(view, shape), at| if peeks[at].view == view { shares(shape, &peeks[at].panes) } else { 0 },
        );
        // The panes that are where the document has them.
        let mut place = |shape: &Shape, root: &gtk::Widget, id: &str, shown: &[(String, gtk::Widget)]| {
            set_kept_id(root, id);
            let theirs: HashSet<String> = shape.panes().into_iter().map(Shape::identity).collect();
            let there = shown.iter().filter(|(identity, _)| theirs.contains(identity));
            panes.placed.extend(there.map(|(_, leaf)| leaf.clone()));
        };
        for (id, (_, shape)) in &wanted {
            if let Some(at) = is.get(id) {
                place(shape, &live[*at].root, id, &live[*at].panes);
            }
        }
        for (id, (_, shape)) in &wanted_peeks {
            if let Some(at) = is_peek.get(id) {
                place(shape, &peeks[*at].holder, id, &peeks[*at].panes);
            }
        }

        // Which window each of the document's is: the one with its id,
        // else the one with the most of its tabs, else a new one.
        let mut windows = self.windows();
        let mut opened: Vec<Rc<App>> = Vec::new();
        let ids: HashSet<&str> = document.windows.iter().map(|window| window.id.as_str()).collect();
        for window in &document.windows {
            let with_id = windows.iter().find(|app| *app.kept_id.borrow() == window.id).cloned();
            let app = with_id.or_else(|| {
                let tabs_of = |app: &Rc<App>| {
                    let tabs =
                        window.views.iter().flat_map(|view| &view.tabs).filter_map(|tab| is.get(tab.id.as_deref()?));
                    tabs.filter(|at| Rc::ptr_eq(&live[**at].app, app)).count()
                };
                let free =
                    windows.iter().filter(|app| !ids.contains(app.kept_id.borrow().as_str()) && tabs_of(app) > 0);
                let app = free.max_by_key(|app| tabs_of(app)).cloned()?;
                app.kept_id.replace(window.id.clone());
                Some(app)
            });
            let (app, new) = match app {
                Some(app) => (app, false),
                None => {
                    let app = App::opened_for(&application, self, window);
                    windows.push(app.clone());
                    opened.push(app.clone());
                    (app, true)
                }
            };
            let was_window = was.windows.iter().find(|w| w.id == window.id);
            for view in &window.views {
                let was_view = was_window.and_then(|w| w.views.iter().find(|v| v.name == view.name));
                app.bring_view_in_line(view, was_view, changed, new, &live, &is, &was_tabs, &mut panes);
            }
            // Their places in the list of every view's tabs, when the
            // other Insulr moved them.
            let places = |window: &Window| -> Vec<(Option<String>, Option<MixedPlace>)> {
                window.views.iter().flat_map(|view| &view.tabs).map(|tab| (tab.id.clone(), tab.mixed)).collect()
            };
            if new || !changed || was_window.is_none_or(|was| places(was) != places(window)) {
                app.put_mixed_back(window);
            }
            if new {
                app.show_opened(window, false);
            }
        }

        // The peeks, once every tab is there for them to belong to.
        for window in &document.windows {
            let Some(app) = windows.iter().find(|app| *app.kept_id.borrow() == window.id) else { continue };
            for (view, peek) in window.views.iter().flat_map(|view| view.peeks.iter().map(move |peek| (view, peek))) {
                let was = was_peeks.get(peek.id.as_str()).copied().filter(|_| changed);
                match is_peek.get(peek.id.as_str()).map(|at| &peeks[*at]) {
                    Some(shown) => app.bring_peek_in_line(shown, peek, was, &mut panes),
                    // Gone from here since, when the other Insulr had it.
                    None if was.is_some() => {}
                    None => app.restored_peek(&view.name, peek, &mut panes),
                }
            }
        }

        // A tab that gave its last pane to another closes.
        for root in std::mem::take(&mut panes.left) {
            let Some((tabs, page)) = page_of_root(&root) else { continue };
            match panes::leaves(&root).first() {
                Some(first) => {
                    if let Some(app) = self.app_of(first) {
                        app.retitle_tab(first);
                    }
                }
                None => {
                    close_tab_now(&tabs, &page);
                }
            }
        }

        // What the document has no place for, in the tabs and peeks it
        // hasn't: `closed` is one the other Insulr no longer has, rather
        // than one opened here that it hasn't heard of.
        let mut own = false;
        let mut close_left = |app: &Rc<App>, shown: &[(String, gtk::Widget)], root: &gtk::Widget, closed: bool| {
            let there = |leaf: &gtk::Widget| panes::root_of(leaf).as_ref() == Some(root) || leaf.is_ancestor(root);
            for (identity, leaf) in shown.iter().filter(|(_, leaf)| there(leaf)) {
                // Another viewer can have its file where the document has it.
                let viewer = panes::kind_of(leaf) == Some(Kind::Viewer);
                if now_panes.contains(identity) && !viewer {
                    continue;
                }
                match kept_pane(leaf, false) {
                    Some(Shape::Terminal(id)) if !listed.runs(&id, held_since(leaf)) => app.close_pane_now(leaf),
                    // Still running: it stays, and the others hear of it.
                    Some(Shape::Terminal(_)) => own |= closed,
                    _ if closed && !new_here(identity) => app.close_pane_now(leaf),
                    _ => {}
                }
            }
        };
        // One the document has is as it has it, or was left as it is here,
        // with what's in it.
        let placed: HashSet<usize> = is.values().copied().collect();
        for (_, tab) in live.iter().enumerate().filter(|(at, _)| !placed.contains(at)) {
            let closed = !changed || was_tabs.contains_key(tab.id.as_str());
            close_left(&tab.app, &tab.panes, &tab.root, closed);
        }
        let placed: HashSet<usize> = is_peek.values().copied().collect();
        for (_, peek) in peeks.iter().enumerate().filter(|(at, _)| !placed.contains(at)) {
            let closed = !changed || was_peeks.contains_key(peek.id.as_str());
            close_left(&peek.app, &peek.panes, &peek.holder, closed);
        }
        // The panes taken out of a tab or a peek that was laid out again,
        // which neither took.
        let homes = std::mem::take(&mut panes.homes);
        for (identity, leaves) in std::mem::take(&mut panes.shown) {
            for leaf in leaves.into_iter().filter(|leaf| leaf.parent().is_none()) {
                let running = match kept_pane(&leaf, false) {
                    Some(Shape::Terminal(id)) => listed.runs(&id, held_since(&leaf)),
                    _ => new_here(&identity),
                };
                let Some(home) = homes.iter().find(|home| home.leaf == leaf).filter(|_| running) else {
                    // It goes as the last of it does, here.
                    continue;
                };
                // In a window that shows its view, else any.
                let app = windows.iter().find(|app| app.views.borrow().contains_key(&home.view));
                let Some(app) = app.or(windows.first()) else { continue };
                if home.peek {
                    app.hide_new(&leaf, &home.view, None);
                } else {
                    app.tabs_of(&home.view);
                    app.add_tab_of(&home.view, &leaf, &leaf, Place::End, true);
                }
                own = true;
            }
        }
        for app in &windows {
            app.drop_emptied_peeks();
        }

        for (app, had) in std::mem::take(&mut panes.focused) {
            let has = gtk::prelude::GtkWindowExt::focus(&app.window);
            let here = had.root().is_some_and(|root| root == *app.window.upcast_ref::<gtk::Root>());
            // Behind another pane now, its own doesn't show what's typed.
            let in_front = panes::leaf_of(&had).map(|leaf| (panes::front_of(&leaf), leaf));
            match in_front.filter(|(front, leaf)| here && front != leaf) {
                Some((front, _)) => panes::focus(&front),
                None if here && has.as_ref() != Some(&had) => {
                    had.grab_focus();
                }
                None => {}
            }
        }
        for app in &windows {
            app.show_scrolling();
        }
        own
    }
}

impl App {
    /// Whether the profile of `view` keeps its panes as Insulr closes:
    /// its viewers, and its application panes' programs.
    fn keeps_panes(&self, view: &str) -> bool {
        self.view_profile_of(view).settings.borrow().keep_panes
    }

    /// Where this window shows the panes that are kept: its views' tabs
    /// that have one, how their panes are split, and its peeks. `None` when
    /// it shows none.
    pub(super) fn snapshot(&self) -> Option<Window> {
        let views = self.views.borrow();
        let peeks = self.peeks();
        let mixed = self.mixed.places();
        // A peek can run in a view with no tabs yet.
        let mut names: Vec<&String> = views.keys().chain(peeks.iter().map(|peek| &peek.view)).collect();
        names.sort();
        names.dedup();
        let views: Vec<KeptView> = names
            .into_iter()
            .filter_map(|name| {
                let keeps = self.keeps_panes(name);
                let kept = |leaf: &gtk::Widget| kept_pane(leaf, keeps);
                let peeks: Vec<Peek> =
                    peeks.iter().filter(|peek| peek.view == *name).filter_map(|peek| self.peek_kept(peek)).collect();
                let Some(view) = views.get(name) else { return KeptView::new(name, Vec::new(), 0, peeks) };
                let pages: Vec<adw::TabPage> = (0..view.tabs.n_pages()).map(|i| view.tabs.nth_page(i)).collect();
                let seen = pages
                    .iter()
                    .zip(view.tree.parents())
                    .map(|(page, parent)| {
                        let root = page.child();
                        let panes: Vec<gtk::Widget> =
                            panes::every(&root).into_iter().filter(|leaf| kept(leaf).is_some()).collect();
                        let shape = panes::shape(&root, &kept);
                        Seen {
                            // One with no pane that's kept needs none.
                            id: shape.is_some().then(|| kept_id(&root)),
                            shape,
                            title: tab_name(page),
                            color: panes::tab_color(&root),
                            parent,
                            active: active_of(&root).and_then(|active| panes.iter().position(|leaf| *leaf == active)),
                            mixed: mixed.get(&tablist::tab_id(page)).copied(),
                            arranged: panes::is_arranged(&root).then(|| panes::arranged(&root)),
                            scroll_columns: panes::scroll_columns(&root),
                            rest: Default::default(),
                        }
                    })
                    .collect();
                let selected = view.tabs.selected_page().map_or(0, |page| view.tabs.page_position(&page) as usize);
                KeptView::new(name, seen, selected, peeks)
            })
            .collect();
        (!views.is_empty()).then(|| Window {
            id: self.kept_id.borrow().clone(),
            profile: self.profile_id(),
            view: self.current.borrow().clone(),
            views,
            rest: Default::default(),
        })
    }

    /// The peek `peek` of this window as it's kept: its panes that are, and
    /// the tab it belongs to when that has one that is too. `None` when it
    /// has none.
    fn peek_kept(&self, peek: &peek::Known) -> Option<Peek> {
        let keeps = self.keeps_panes(&peek.view);
        let kept = |leaf: &gtk::Widget| kept_pane(leaf, keeps);
        let shape = panes::shape(&peek.holder, &kept)?;
        let panes = panes::every(&peek.holder);
        let types = panes.iter().filter(|leaf| kept(leaf).is_some()).map(panes::remembered_type).collect();
        let tab = peek.tab.as_ref().map(|page| page.child()).filter(|root| {
            let keeps = panes::view_of(root).is_some_and(|view| self.keeps_panes(&view));
            panes::shape(root, &|leaf| kept_pane(leaf, keeps)).is_some()
        });
        Some(Peek::new(kept_id(&peek.holder), tab.as_ref().map(kept_id), shape, types))
    }

    /// A window for `saved`, one of the windows that are kept, on the
    /// profile it showed while there's still such a profile. It has no
    /// tabs yet, and isn't shown (see `show_opened`).
    pub(super) fn opened_for(application: &adw::Application, shared: &Rc<Shared>, saved: &Window) -> Rc<App> {
        let profile = match shared.status.borrow().profile(&saved.profile) {
            Some(_) => saved.profile.clone(),
            None => shared.settings.borrow().profile.clone(),
        };
        let this = App::new(application, &profile, None);
        this.kept_id.replace(saved.id.clone());
        this
    }

    /// Shows a window made for `saved` with its tabs in it: on the view it
    /// showed, even with nothing kept in it, else one of its profile's
    /// that was brought back: showing another profile's would switch to
    /// that profile. With `front` false, it doesn't ask to be the window in
    /// use.
    pub(super) fn show_opened(self: &Rc<Self>, saved: &Window, front: bool) {
        let shown = self.profile_id();
        let ours = |view: &String| self.view_profile(view).as_deref() == Some(shown.as_str());
        let known = |view: &String| self.views.borrow().contains_key(view) || self.shared.knows_view(view);
        let view = saved.view.clone().filter(known);
        let view = view.filter(ours).or_else(|| saved.views.iter().map(|view| view.name.clone()).find(ours));
        self.show_showing(&view.unwrap_or_else(|| HOST.into()), front);
    }

    /// Puts this window's tabs where `saved` has them in the list of
    /// every view's tabs, unless they're in that order already.
    fn put_mixed_back(&self, saved: &Window) {
        let pages: Vec<adw::TabPage> = {
            let views = self.views.borrow();
            views.values().flat_map(|view| (0..view.tabs.n_pages()).map(|i| view.tabs.nth_page(i))).collect()
        };
        let placed: Vec<(&adw::TabPage, Option<MixedPlace>)> = saved
            .views
            .iter()
            .flat_map(|view| &view.tabs)
            .filter_map(|tab| {
                let page = pages.iter().find(|page| tab.id.as_deref() == Some(kept_id(&page.child()).as_str()))?;
                Some((page, tab.mixed))
            })
            .collect();
        let theirs: Vec<Option<MixedPlace>> = placed.iter().map(|(_, place)| *place).collect();
        let places = self.mixed.places();
        let here: Vec<Option<MixedPlace>> =
            placed.iter().map(|(page, _)| places.get(&tablist::tab_id(page)).copied()).collect();
        if theirs.iter().all(Option::is_none) || mixed_order(&theirs) == mixed_order(&here) {
            return;
        }
        for (page, place) in placed {
            mixed::Mixed::was(page, place);
        }
        self.mixed.put_back();
    }

    /// Puts the tabs of `view` back in this window as they were written
    /// down, with what `panes` has running that they showed. A view with
    /// only peeks is made when it's shown, as one with nothing is.
    pub(super) fn restore_view(self: &Rc<Self>, view: &KeptView, panes: &mut Panes) {
        if view.tabs.is_empty() {
            return;
        }
        let tabs = self.tabs_of(&view.name);
        // With a place for one that has nothing left to show, as the tabs
        // are written down by their places.
        let mut pages: Vec<Option<adw::TabPage>> = Vec::new();
        for tab in &view.tabs {
            let parent = tab.parent.and_then(|parent| pages.get(parent)?.as_ref());
            let place = parent.map_or(Place::End, |parent| Place::ChildOf(tabs.page_position(parent) as usize));
            pages.push(self.restored_tab(&view.name, tab, place, panes));
        }
        if let Some(page) = pages.get(view.selected).and_then(Option::as_ref).or(pages.iter().flatten().next()) {
            tabs.set_selected_page(page);
        }
    }

    /// A tab of view `view` as `tab` has it, at `place` among its view's,
    /// made of `panes`. `None` when none of its panes is left to show.
    fn restored_tab(self: &Rc<Self>, view: &str, tab: &Tab, place: Place, panes: &mut Panes) -> Option<adw::TabPage> {
        let mut made = Vec::new();
        let tree = panes::build(&tab.shape, &mut |pane| {
            let pane = self.pane_from(view, pane, panes)?;
            made.push(pane.clone());
            Some(pane)
        });
        // The pane the tab is named after and returns to: the one that
        // was active, else its first, or the one in front of that.
        let leaf = tab.active.and_then(|at| made.get(at)).or(made.first()).map(panes::front_of);
        let (Some(tree), Some(leaf)) = (tree, leaf) else { return None };
        let page = self.add_tab_of(view, &tree, &leaf, place, true);
        if let Some(id) = &tab.id {
            set_kept_id(&page.child(), id);
        }
        mixed::Mixed::was(&page, tab.mixed);
        panes::mark_active(&leaf);
        if let Some(how) = tab.arranged {
            panes::arrange_as_laid_out(&page.child(), how);
        }
        crate::strip::set_across(&page.child(), tab.scroll_columns);
        if let Some(title) = &tab.title {
            self.rename_tab(&page, title);
        }
        if tab.color.is_some() {
            self.color_tab(&page, tab.color.as_deref());
        }
        Some(page)
    }

    /// Puts the peek `peek` of `view` back, hidden, as it was written down,
    /// made of `panes`, once the tabs are there. It's over the window its
    /// tab is in, else this one.
    pub(super) fn restored_peek(self: &Rc<Self>, view: &str, peek: &Peek, panes: &mut Panes) {
        let Some(place) = self.peek_place(view, peek, panes) else { return };
        let page = peek.tab.as_deref().and_then(|id| self.shared.tab_kept_as(id));
        let holder = self.window_of(page.as_ref()).hide_new(&place, view, page.as_ref());
        set_kept_id(&holder, &peek.id);
    }

    /// The panes of `peek`, of `view`, made of `panes`: the pane, or a stack
    /// of them. `None` when none is left to show.
    fn peek_place(self: &Rc<Self>, view: &str, peek: &Peek, panes: &mut Panes) -> Option<gtk::Widget> {
        panes::build(&peek.shape, &mut |pane| {
            let leaf = self.pane_from(view, pane, panes)?;
            if let Some(name) = type_in(peek, &pane.identity()) {
                panes::remember_type(&leaf, name);
            }
            Some(leaf)
        })
    }

    /// The pane `pane` says, for a tab or a peek of `view`: the one shown
    /// already, taken from where it is, else a new one on what's kept
    /// running for it (see `Running`), on the file a viewer showed, or
    /// standing for a pane this Insulr can't show. `None` for one whose
    /// terminal or program has ended.
    fn pane_from(self: &Rc<Self>, view: &str, pane: &Shape, panes: &mut Panes) -> Option<gtk::Widget> {
        if let Some(leaf) = panes.take_shown(pane, view) {
            let root = panes::root_of(&leaf);
            panes::lift(&leaf);
            panes.left.extend(root);
            panes::unmark(&leaf);
            return Some(leaf);
        }
        if let Some(running) = panes.kept.remove(&pane.identity()) {
            return match running {
                Running::Elsewhere(kept) => Some(self.elsewhere_pane(pane, &kept)),
                Running::Unreachable => Some(self.unshown_pane(pane)),
                running => self.running_pane(view, &running),
            };
        }
        match pane {
            Shape::Viewer(path) => Some(self.restored_viewer(view, path)),
            Shape::Terminal(_)
            | Shape::Planned(_)
            | Shape::Named { .. }
            | Shape::Colored { .. }
            | Shape::Opened { .. }
            | Shape::Labeled { .. } => None,
            Shape::Split { .. } | Shape::Columns(_) | Shape::Stack { .. } => None,
            Shape::Far { host, terminal, .. }
                if crate::far::shown().is_none() && !insulr_core::hosts::is_known(host) =>
            {
                Some(self.unlinked_pane(pane, host, terminal))
            }
            Shape::App { .. } | Shape::Far { .. } | Shape::Other(_) => Some(self.unshown_pane(pane)),
        }
    }

    /// A new pane in `view` on `running`, a terminal or a program kept
    /// running that no pane shows. `None` for one that has ended
    /// meanwhile, or that this Insulr can't show.
    pub(super) fn running_pane(self: &Rc<Self>, view: &str, running: &Running) -> Option<gtk::Widget> {
        match running {
            Running::Terminal(kept) => Some(self.restored_pane(view, &kept.1, &kept.0)),
            Running::App { keeper, view: shown, .. } => app::restore(&self.app_env(view), keeper, *shown),
            Running::Far { host, terminal, saved } => {
                Some(crate::far::restore(&self.connection_env(view), host, terminal, saved))
            }
            Running::Elsewhere(_) | Running::Unreachable => None,
        }
    }

    /// A pane in the place of one this Insulr can't show, saying what it
    /// is.
    fn unshown_pane(self: &Rc<Self>, pane: &Shape) -> gtk::Widget {
        let what = pane.unshown().map_or_else(|| said!("A pane"), unshown);
        let description = gettext!(
            // Translators: {what} is such as "A program kept running on
            // devbox".
            "{what}. It keeps its place for an Insulr that can show it. Closing it here takes it out of the windows.",
            what = what.shown
        );
        self.placeholder(pane, &gettext("This Insulr can't show this pane"), what, &description)
    }

    /// A pane in the place of a program on this machine that another
    /// Insulr shows, which `kept` says of it: one Insulr shows
    /// a kept program at a time. Closed, it ends the program, as closing
    /// the pane that shows it would, unless an Insulr shows it then: that
    /// one's pane goes from the windows with this, and ends it as it goes.
    fn elsewhere_pane(self: &Rc<Self>, pane: &Shape, kept: &app::KeptApp) -> gtk::Widget {
        let description = gettext!(
            "{command} runs on this computer, and another Insulr shows it: one shows it at a time. Closing it here takes it \
             out of the windows of both.",
            command = kept.command
        );
        let leaf = self.placeholder(pane, &gettext("Shown in another Insulr"), kept.title().into(), &description);
        if let Some(name) = &kept.pane_type {
            panes::remember_type(&leaf, name);
        }
        if let Shape::App { app: keeper, .. } = pane.bare() {
            let keeper = keeper.clone();
            ELSEWHERE.set(&leaf, keeper.clone());
            leaf.connect_destroy(move |_| {
                if !terminal::leaving() {
                    app::close_unless_shown(&keeper);
                }
            });
        }
        leaf
    }

    /// A pane in the place of terminal `terminal` of `host`, a host this
    /// machine has never linked to, so knows no way to.
    fn unlinked_pane(self: &Rc<Self>, pane: &Shape, host: &str, terminal: &str) -> gtk::Widget {
        let description = gettext!(
            // Translators: insulr host connect is a command.
            "Terminal {terminal} runs on {host}, which this computer has never linked to. It keeps its place, and \
             once insulr host connect has linked to {host}, Insulr shows it as it starts. Closing it here takes it \
             out of the windows.",
            terminal,
            host
        );
        let what = pane.unshown().map(unshown).unwrap_or_default();
        self.placeholder(pane, &gettext!("No link to {host}", host), what, &description)
    }

    /// A pane standing for `pane`, called `name`, that says `title` and
    /// `description` in its place. It's written back as it was read;
    /// closed, it's gone from the windows of every Insulr.
    fn placeholder(self: &Rc<Self>, pane: &Shape, title: &str, name: Said, description: &str) -> gtk::Widget {
        let page = adw::StatusPage::builder()
            .icon_name("dialog-question-symbolic")
            .title(title)
            .description(description)
            .css_classes(["compact"])
            .build();
        let host = self.host();
        let leaf = panes::new_leaf(Kind::Viewer, &page, &host);
        panes::set_title(leaf.upcast_ref(), name, &host);
        UNSHOWN.set(&leaf, pane.clone());
        leaf.upcast()
    }

    /// Brings the tabs of `view` in this window in line with what another
    /// Insulr has there (see `Shared::bring_in_line`): `was_view` is what
    /// it had before, and `new` says the window was opened for it.
    #[allow(clippy::too_many_arguments)]
    fn bring_view_in_line(
        self: &Rc<Self>,
        view: &KeptView,
        was_view: Option<&KeptView>,
        changed: bool,
        new: bool,
        live: &[Live],
        is: &HashMap<&str, usize>,
        was_tabs: &HashMap<&str, &Tab>,
        panes: &mut Panes,
    ) {
        // One with only peeks has no tabs to show here.
        if view.tabs.is_empty() && !new && !self.views.borrow().contains_key(&view.name) {
            return;
        }
        let tabs = self.tabs_of(&view.name);
        let mut pages: Vec<adw::TabPage> = Vec::new();
        let mut parents: Vec<Option<usize>> = Vec::new();
        for tab in &view.tabs {
            let shown = tab.id.as_deref().and_then(|id| is.get(id)).map(|at| &live[*at]);
            let page = match shown {
                Some(shown) => {
                    if shown.tabs != tabs {
                        // From another window.
                        shown.tabs.transfer_page(&shown.page, &tabs, tabs.n_pages());
                    }
                    // Unless it changed here alone.
                    let was = tab.id.as_deref().and_then(|id| was_tabs.get(id)).copied().filter(|_| changed);
                    if was.is_none_or(|was| was.differs(tab)) {
                        self.bring_tab_in_line(&shown.page, tab, was, panes);
                    }
                    Some(shown.page.clone())
                }
                None => self.restored_tab(&view.name, tab, Place::End, panes),
            };
            // One with no pane left to show has no place.
            let parent = tab.parent.and_then(|parent| view.tabs.get(parent)).and_then(|parent| {
                let id = parent.id.as_deref()?;
                pages.iter().position(|page| kept_id(&page.child()) == id)
            });
            if let Some(page) =
                page.filter(|page| page_of_root(&page.child()).is_some_and(|(in_tabs, _)| in_tabs == tabs))
            {
                pages.push(page);
                parents.push(parent);
            }
        }
        // Their order and tree, when the other Insulr changed them: the
        // tabs it doesn't have stay where they are among the rest.
        let order = |view: &KeptView| -> Vec<(Option<String>, Option<usize>)> {
            view.tabs.iter().map(|tab| (tab.id.clone(), tab.parent)).collect()
        };
        if new || !changed || was_view.is_none_or(|was| order(was) != order(view)) {
            let (tree, all) = {
                let views = self.views.borrow();
                let Some(shown) = views.get(&view.name) else { return };
                let all: Vec<adw::TabPage> = (0..tabs.n_pages()).map(|i| tabs.nth_page(i)).collect();
                (shown.tree.clone(), all)
            };
            let under = tree.parents();
            let mut theirs = pages.iter();
            let ordered: Vec<adw::TabPage> = all
                .iter()
                .map(|page| if pages.contains(page) { theirs.next().unwrap_or(page).clone() } else { page.clone() })
                .collect();
            let place = |page: &adw::TabPage| ordered.iter().position(|other| other == page);
            let under: Vec<Option<usize>> = ordered
                .iter()
                .map(|page| match pages.iter().position(|theirs| theirs == page) {
                    Some(at) => parents[at].and_then(|parent| place(&pages[parent])),
                    None => {
                        let at = all.iter().position(|other| other == page)?;
                        under.get(at).copied().flatten().and_then(|parent| place(&all[parent]))
                    }
                })
                .collect();
            tree.put_in_order(&ordered, &under);
        }
        if new && let Some(page) = pages.get(view.selected).or(pages.first()) {
            tabs.set_selected_page(page);
        }
    }

    /// Brings the tab `page` in line with `tab`, as another Insulr has it:
    /// its panes where they are there, how it's arranged, its name and
    /// its color. With `was`, what it had before when the tab changed
    /// here too, only what changed there is brought in line.
    fn bring_tab_in_line(self: &Rc<Self>, page: &adw::TabPage, tab: &Tab, was: Option<&Tab>, panes: &mut Panes) {
        let root = page.child();
        let Some(view) = panes::view_of(&root) else { return };
        let there = |changed: fn(&Tab, &Tab) -> bool| was.is_none_or(|was| changed(was, tab));
        if there(|was, tab| was.shape.differs(&tab.shape) || !same_arranged(was.arranged, tab.arranged)) {
            self.lay_tab_out(page, tab, &view, panes);
        }
        // Its columns are as wide as they are there already.
        if there(|was, tab| was.scroll_columns != tab.scroll_columns)
            && panes::scroll_columns(&root) != tab.scroll_columns
        {
            crate::strip::set_across(&root, tab.scroll_columns);
        }
        if there(|was, tab| was.title != tab.title) && tab_name(page) != tab.title {
            self.rename_tab(page, tab.title.as_deref().unwrap_or_default());
        }
        if there(|was, tab| was.color != tab.color) && panes::tab_color(&root) != tab.color {
            self.color_tab(page, tab.color.as_deref());
        }
    }

    /// Brings the peek `shown`, open or hidden here, in line with `peek`, as
    /// another Insulr has it: its panes, which of a stack is in front, and
    /// the tab it belongs to. With `was`, as for `bring_tab_in_line`, only
    /// what changed there is brought in line.
    fn bring_peek_in_line(self: &Rc<Self>, shown: &LivePeek, peek: &Peek, was: Option<&Peek>, panes: &mut Panes) {
        let there = |changed: fn(&Peek, &Peek) -> bool| was.is_none_or(|was| changed(was, peek));
        if there(|was, peek| was.shape.differs(&peek.shape)) {
            self.lay_peek_out(shown, peek, panes);
        }
        if there(|was, peek| was.types != peek.types) {
            for (identity, leaf) in &shown.panes {
                if let Some(name) = type_in(peek, identity) {
                    panes::remember_type(leaf, name);
                }
            }
        }
        // None may be a tab only the other Insulr has.
        let page = peek.tab.as_deref().and_then(|id| self.shared.tab_kept_as(id));
        if there(|was, peek| was.tab != peek.tab)
            && let Some(page) = &page
        {
            shown.app.set_peek_tab(&shown.holder, page);
        }
        // One that's open goes there once it's hidden.
        self.window_of(page.as_ref()).take_hidden_peek(&shown.holder);
    }

    /// Has the peek `shown` stack its panes as `peek` has them. Those that
    /// aren't kept stay in it, behind the rest, and those that are and that
    /// `peek` has no place for are left in `panes`, as `lay_out_again` does.
    fn lay_peek_out(self: &Rc<Self>, shown: &LivePeek, peek: &Peek, panes: &mut Panes) {
        let (view, holder) = (shown.view.as_str(), &shown.holder);
        let keeps = self.keeps_panes(view);
        let kept = |leaf: &gtk::Widget| kept_pane(leaf, keeps);
        let mut lift = |leaf: gtk::Widget| {
            if panes::lift(&leaf) {
                panes.homes.push(Home { leaf, view: view.to_string(), peek: true });
            }
        };
        let theirs: HashSet<String> = peek.shape.panes().into_iter().map(Shape::identity).collect();
        for leaf in panes::every(holder) {
            if kept(&leaf).is_some_and(|pane| !theirs.contains(&pane.identity())) {
                lift(leaf);
            }
        }
        if panes::shape(holder, &kept).is_some_and(|shape| !shape.differs(&peek.shape))
            || panes::patch(holder, &peek.shape, &kept)
        {
            return;
        }
        let (known, others): (Vec<gtk::Widget>, Vec<gtk::Widget>) =
            panes::every(holder).into_iter().partition(|leaf| kept(leaf).is_some());
        known.into_iter().for_each(&mut lift);
        for other in &others {
            panes::lift(other);
        }
        let place = self.peek_place(view, peek, panes);
        let Some(first) = place.or_else(|| others.first().cloned()) else { return };
        if let Some(holder) = holder.downcast_ref::<gtk::Box>() {
            holder.append(&first);
        }
        let front = panes::leaves(holder).into_iter().next();
        for other in others.iter().filter(|other| **other != first) {
            if let Some(front) = &front {
                panes::stack_behind(front, other);
            }
        }
    }

    /// Has the tab `page` of `view` lay its panes out as `tab` has them,
    /// arranged the same way.
    fn lay_tab_out(self: &Rc<Self>, page: &adw::TabPage, tab: &Tab, view: &str, panes: &mut Panes) {
        let root = page.child();
        let keeps = self.keeps_panes(view);
        let kept = |leaf: &gtk::Widget| kept_pane(leaf, keeps);
        // The panes it no longer has there leave first, as one closed or
        // moved here does, which often leaves the rest as it has them.
        let theirs: HashSet<String> = tab.shape.panes().into_iter().map(Shape::identity).collect();
        let mut left = false;
        for leaf in panes::every(&root) {
            let stays = kept(&leaf).is_none_or(|pane| theirs.contains(&pane.identity()));
            // Gone from here elsewhere, it neither fades nor glides away.
            if !stays {
                crate::glide::still(&root);
            }
            if !stays && panes::remove(&leaf) {
                panes.homes.push(Home { leaf, view: view.to_string(), peek: false });
                left = true;
            }
        }
        if let Some(next) = active_of(&root).or_else(|| panes::leaves(&root).into_iter().next()).filter(|_| left) {
            self.retitle_tab(&next);
        }
        let laid_out = panes::shape(&root, &kept).is_some_and(|shape| !shape.differs(&tab.shape))
            || panes::patch(&root, &tab.shape, &kept);
        if !laid_out {
            self.lay_out_again(page, tab, view, panes);
        }
        let arranged = panes::is_arranged(&root).then(|| panes::arranged(&root));
        if laid_out && !same_arranged(arranged, tab.arranged) {
            let how = tab.arranged.unwrap_or_else(|| {
                let arrangement = if panes::scrolls(&root) { Arrangement::Scroll } else { Arrangement::Manual };
                Arranged { arrangement, ..panes::arranged(&root) }
            });
            panes::arrange_tab(&root, how);
        }
    }

    /// Lays the panes of the tab `page` out as `tab` has them: each taken
    /// from where it's shown, in this tab or another, or made when it's
    /// shown nowhere. The panes that aren't kept stay in the tab, beside
    /// the rest. Those that are and that `tab` has no place for are left
    /// in `panes`, for whoever asked to see to.
    fn lay_out_again(self: &Rc<Self>, page: &adw::TabPage, tab: &Tab, view: &str, panes: &mut Panes) {
        let root = page.child();
        let keeps = self.keeps_panes(view);
        let active = active_of(&root);
        let (kept, others): (Vec<gtk::Widget>, Vec<gtk::Widget>) =
            panes::dismantle(&root).into_iter().partition(|leaf| kept_pane(leaf, keeps).is_some());
        panes.homes.extend(kept.into_iter().map(|leaf| Home { leaf, view: view.to_string(), peek: false }));
        let mut made = Vec::new();
        let tree = panes::build(&tab.shape, &mut |pane| {
            let pane = self.pane_from(view, pane, panes)?;
            made.push(pane.clone());
            Some(pane)
        });
        if let Some(tree) = &tree {
            panes::plant(&root, tree);
        }
        for other in &others {
            panes::put_beside(&root, other);
        }
        if let Some(how) = tab.arranged {
            panes::arrange_as_laid_out(&root, how);
        }
        // The pane that was active stays so, while it's still here.
        let here = |leaf: &gtk::Widget| panes::root_of(leaf).as_ref() == Some(&root);
        let leaf = active.filter(here).or_else(|| tab.active.and_then(|at| made.get(at)).or(made.first()).cloned());
        match leaf.or_else(|| others.first().cloned()) {
            Some(leaf) => {
                let leaf = panes::front_of(&leaf);
                panes::mark_active(&leaf);
                self.retitle_tab(&leaf);
            }
            // Nothing of it is left to show here.
            None => panes.left.push(root),
        }
    }
}

/// The windows to follow of those insulrd was `asked` for and those that
/// came by themselves meanwhile, `held`, which come only once.
fn newest(asked: Result<daemon::Windows, String>, held: Option<daemon::Windows>) -> Result<daemon::Windows, String> {
    match (asked, held) {
        (Ok(asked), Some(held)) if asked.revision >= held.revision => Ok(asked),
        (_, Some(held)) => Ok(held),
        (asked, None) => asked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_that_came_while_insulrd_was_asked_are_not_lost() {
        let windows = |revision| daemon::Windows {
            revision,
            windows: serde_json::Value::Null,
            terminals: Vec::new(),
            asked: std::time::Instant::now(),
        };
        let newest = |asked: Option<u64>, held: Option<u64>| {
            newest(asked.map(windows).ok_or("no answer".to_string()), held.map(windows)).map(|w| w.revision).ok()
        };
        assert_eq!(newest(Some(7), Some(8)), Some(8));
        assert_eq!(newest(Some(8), Some(7)), Some(8));
        assert_eq!(newest(Some(8), None), Some(8));
        assert_eq!(newest(None, Some(8)), Some(8));
        assert_eq!(newest(None, None), None);
    }

    /// Which of `shown`, each an id and its panes, `matched` gives each of
    /// `wanted`.
    fn matches(wanted: &[(&'static str, &str)], shown: &[(&str, &str)]) -> Vec<(&'static str, usize)> {
        let found = matched(
            wanted,
            shown.len(),
            |id, _, at| shown[at].0 == id,
            |panes, at| panes.chars().filter(|pane| shown[at].1.contains(*pane)).count(),
        );
        let mut found: Vec<_> = found.into_iter().collect();
        found.sort();
        found
    }

    #[test]
    fn a_terminal_that_started_after_insulrd_was_asked_has_not_ended() {
        let asked = std::time::Instant::now();
        let later = asked + std::time::Duration::from_millis(1);
        let listed = Listed { terminals: HashSet::from(["a".to_string()]), asked: later };
        assert!(listed.runs("a", Some(asked)));
        assert!(!listed.runs("b", Some(asked)));
        assert!(!listed.runs("b", None));
        let listed = Listed { asked, ..listed };
        assert!(listed.runs("b", Some(later)));
    }

    #[test]
    fn one_shown_is_the_one_with_its_id_before_one_with_its_panes() {
        assert_eq!(matches(&[("p1", "ab"), ("p2", "c")], &[("p2", "ab"), ("p1", "c")]), [("p1", 1), ("p2", 0)]);
        // One whose id is another's stays that one's, whatever is in it.
        assert_eq!(matches(&[("p1", "ab"), ("p2", "c")], &[("p2", "ab")]), [("p2", 0)]);
    }

    #[test]
    fn one_with_no_id_in_common_is_the_one_that_has_most_of_its_panes() {
        assert_eq!(matches(&[("p1", "abc")], &[("x", "a"), ("y", "bc"), ("z", "d")]), [("p1", 1)]);
        // Each is matched once.
        assert_eq!(matches(&[("p1", "ab"), ("p2", "ab")], &[("x", "ab")]), [("p1", 0)]);
        assert_eq!(matches(&[("p1", "ab")], &[("x", "cd")]), []);
        assert_eq!(matches(&[], &[("x", "ab")]), []);
    }

    #[test]
    fn a_pane_of_a_peek_has_the_type_written_beside_it() {
        let peek: Peek = serde_json::from_value(serde_json::json!({
            "id": "p1",
            "shape": {"stack": {"front": 1, "panes": [
                {"terminal": "a"}, {"named": {"name": "logs", "pane": {"terminal": "b"}}}, {"viewer": "/doc.md"}]}},
            "types": [null, "Logs"],
        }))
        .unwrap();
        let of = |shape: Shape| type_in(&peek, &shape.identity());
        assert_eq!(of(Shape::Terminal("a".into())), None);
        assert_eq!(of(Shape::Terminal("b".into())), Some("Logs"));
        // One with no type written for it, and one the peek hasn't.
        assert_eq!(of(Shape::Viewer("/doc.md".into())), None);
        assert_eq!(of(Shape::Terminal("c".into())), None);
    }
}
