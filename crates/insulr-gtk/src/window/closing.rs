//! Closing application panes, whose programs may have a question first, such
//! as whether to save. A program is asked to close its windows, as a desktop
//! asks, and its pane stays until it has, for the question to show in. What
//! was to close, such as the tab it's in, closes once every program there
//! has closed its windows. Closing it again meanwhile lists the programs
//! still open, and closes it whatever they ask once the person agrees.
//!
//! No program says that the person chose Cancel in it. So before what waited
//! closes, it's looked at again: it stays open when the person has gone on
//! with something else there.

use std::time::Duration;

use insulr_compositor::Compositor;

use super::*;

/// How long what was to close waits for its programs. After that it stays
/// open, as the person may have chosen in one to go on with it, and closing
/// it asks the programs again.
const WAITS: Duration = Duration::from_secs(60);

/// How long a program has before its pane is shown, and the person told
/// that it's still open.
const SOON: Duration = Duration::from_millis(1500);

pub type Panes = Vec<glib::WeakRef<gtk::Widget>>;

/// What is to close.
struct Goes {
    /// The panes that close with it, as they are when it's called.
    panes: Box<dyn Fn() -> Vec<gtk::Widget>>,
    /// Those whose programs the person agreed to end.
    agreed: Panes,
    /// Closes it.
    then: Box<dyn FnOnce()>,
    /// When it was to close, the panes it had, each with whether something
    /// ran in it that Insulr asks about.
    since: i64,
    had: Vec<(glib::WeakRef<gtk::Widget>, bool)>,
    /// The panes whose programs were asked to close their windows, and what
    /// runs those and the programs of `agreed`.
    asked: Panes,
    programs: Vec<glib::WeakRef<Compositor>>,
}

impl Goes {
    /// Whether the person, or a program for them, has gone on with something
    /// in `panes` since it was to close, in place of answering the programs
    /// asked: has opened a pane, run something in one, or used one.
    fn went_on(&self, panes: &[gtk::Widget]) -> bool {
        panes.iter().filter(|leaf| !has(&self.asked, leaf) && !has(&self.agreed, leaf)).any(|leaf| {
            let Some((_, ran)) = self.had.iter().find(|(had, _)| had.upgrade().as_ref() == Some(leaf)) else {
                // A window that such a program has opened since may have its
                // question.
                let program = app::compositor_of(leaf);
                return !program
                    .is_some_and(|program| self.programs.iter().any(|p| p.upgrade().as_ref() == Some(&program)));
            };
            let runs = || busy(leaf).is_some() && asks_before_closing(leaf);
            (!ran && runs()) || panes::used_at(leaf).is_some_and(|used| used > self.since)
        })
    }
}

/// What waits for programs to close their windows.
struct Wait {
    panes: Panes,
    /// What closes then, until it's called off.
    goes: RefCell<Option<Goes>>,
    /// Those that closed as the last of them did, left to close with the
    /// rest.
    held: RefCell<Panes>,
    /// The person has been told which are still open.
    told: Cell<bool>,
    /// The command that asked for it, if one did.
    asker: asking::Later,
}

impl Wait {
    /// The panes whose programs still have windows there.
    fn open(&self) -> Vec<gtk::Widget> {
        self.panes.iter().filter_map(|pane| pane.upgrade()).filter(app::may_ask).collect()
    }

    /// Calls off what was to close. The programs still count as asked, and
    /// closing one again lists it.
    fn call_off(&self) {
        let goes = self.goes.take();
        if goes.is_some() {
            self.asker.tell(asking::Heard::Open(lines(&self.open())));
        }
    }
}

fn has(panes: &Panes, leaf: &gtk::Widget) -> bool {
    panes.iter().any(|pane| pane.upgrade().as_ref() == Some(leaf))
}

thread_local! {
    static WAITING: RefCell<Vec<Rc<Wait>>> = const { RefCell::new(Vec::new()) };
    /// The toast that says which programs are still open.
    static TOLD: RefCell<Option<adw::Toast>> = const { RefCell::new(None) };
}

fn waiting() -> Vec<Rc<Wait>> {
    WAITING.with(|waiting| waiting.borrow().clone())
}

/// Whether the program in the pane `leaf` was asked to close its windows,
/// a minute ago at most, and hasn't.
pub(super) fn is_open(leaf: &gtk::Widget) -> bool {
    waiting().iter().any(|wait| has(&wait.panes, leaf)) && app::may_ask(leaf)
}

/// Those of `leaves` whose programs were asked to close their windows and
/// haven't. Closing them again ends the programs, once the person agrees.
pub fn still_open(leaves: &[gtk::Widget]) -> Panes {
    leaves.iter().filter(|leaf| is_open(leaf)).map(|leaf| leaf.downgrade()).collect()
}

/// Those of `leaves` whose programs have to be asked to close their windows
/// before the panes close: not those of `agreed`, which the person agreed to
/// end, and none for a command with `--yes`.
pub(super) fn to_ask(leaves: &[gtk::Widget], agreed: &Panes) -> Vec<gtk::Widget> {
    if asking::told_yes() {
        return Vec::new();
    }
    leaves.iter().filter(|leaf| app::may_ask(leaf) && !has(agreed, leaf)).cloned().collect()
}

/// Runs `then`, which closes `panes`, once the programs in them have closed
/// their windows, asked to as `to_ask` says, or at once when there are none
/// to ask. It isn't run when the person goes on with something there.
pub fn after(panes: impl Fn() -> Vec<gtk::Widget> + 'static, agreed: Panes, then: impl FnOnce() + 'static) {
    let leaves = panes();
    instead(&leaves);
    let programs = to_ask(&leaves, &agreed);
    if programs.is_empty() {
        // Held on to, a pane that closes would go on.
        drop(leaves);
        then();
        return;
    }
    let had = leaves.iter().map(|leaf| (leaf.downgrade(), busy(leaf).is_some())).collect();
    let ending = agreed.iter().filter_map(|leaf| leaf.upgrade());
    let ending = ending.filter_map(|leaf| app::compositor_of(&leaf)).map(|program| program.downgrade()).collect();
    let goes = Goes {
        panes: Box::new(panes),
        agreed,
        then: Box::new(then),
        since: glib::monotonic_time(),
        had,
        asked: Vec::new(),
        programs: ending,
    };
    ask(programs, goes, asking::later());
}

/// Asks the programs in `panes` to close their windows, and closes what
/// `goes` once they all have. A program that takes a while has its pane
/// shown, unless a command asked, and a toast says that it's still open.
fn ask(panes: Vec<gtk::Widget>, mut goes: Goes, asker: asking::Later) {
    goes.asked.extend(panes.iter().map(|leaf| leaf.downgrade()));
    goes.programs.extend(panes.iter().filter_map(app::compositor_of).map(|program| program.downgrade()));
    let wait = Rc::new(Wait {
        panes: panes.iter().map(|leaf| leaf.downgrade()).collect(),
        goes: RefCell::new(Some(goes)),
        held: RefCell::default(),
        told: Cell::new(false),
        asker,
    });
    let weak = Rc::downgrade(&wait);
    wait.asker.waits(move || weak.upgrade().map(|wait| lines(&wait.open())).unwrap_or_default());
    WAITING.with(|waiting| waiting.borrow_mut().push(wait.clone()));
    panes.iter().for_each(app::ask_to_close);
    let weak = Rc::downgrade(&wait);
    glib::timeout_add_local_once(SOON, move || {
        if weak.upgrade().is_some_and(|wait| !wait.told.get()) {
            show_open();
        }
    });
    let weak = Rc::downgrade(&wait);
    glib::timeout_add_local_once(WAITS, move || {
        let Some(wait) = weak.upgrade() else { return };
        WAITING.with(|waiting| waiting.borrow_mut().retain(|other| !Rc::ptr_eq(other, &wait)));
        wait.call_off();
    });
}

/// Calls off what waits to close and has more than `leaves`, as a program it
/// waits for is to close with those alone.
pub(super) fn instead(leaves: &[gtk::Widget]) {
    for wait in waiting() {
        let one = wait.open().iter().any(|leaf| leaves.contains(leaf));
        let more = |goes: &Goes| (goes.panes)().iter().any(|leaf| !leaves.contains(leaf));
        if one && wait.goes.borrow().as_ref().is_some_and(more) {
            wait.call_off();
        }
    }
}

/// Calls off what waits for a program in one of the panes `listed`, unless
/// `dialog`, which listed them as still open, closed without an answer: the
/// person said no to closing them.
pub fn refused(dialog: &adw::AlertDialog, listed: &Panes) {
    if asking::unanswered(dialog) {
        return;
    }
    for wait in waiting() {
        if wait.open().iter().any(|leaf| has(listed, leaf)) {
            wait.call_off();
        }
    }
}

/// Leaves the pane `leaf`, whose program has closed its windows, to what
/// waited for that, if it's about to close with it. Whether it is.
pub(super) fn hold(leaf: &gtk::Widget) -> bool {
    let last = |wait: &&Rc<Wait>| wait.goes.borrow().is_some() && has(&wait.panes, leaf) && wait.open().is_empty();
    let waiting = waiting();
    let last = waiting.iter().find(last);
    if let Some(wait) = last {
        wait.held.borrow_mut().push(leaf.downgrade());
    }
    last.is_some()
}

/// Closes what waited for programs that have all closed their windows now,
/// once what tells of the last of them is done.
pub fn look_soon() {
    if WAITING.with(|waiting| waiting.borrow().is_empty()) {
        return;
    }
    glib::idle_add_local_once(|| {
        let done: Vec<_> =
            WAITING.with(|waiting| waiting.borrow_mut().extract_if(.., |wait| wait.open().is_empty()).collect());
        // What it says is over.
        if !waiting().iter().any(|wait| wait.told.get())
            && let Some(toast) = TOLD.take()
        {
            toast.dismiss();
        }
        done.iter().for_each(close);
    });
}

/// Closes what waited, `wait`, unless the person has gone on with something
/// there, or a program there has yet to be asked.
fn close(wait: &Rc<Wait>) {
    let mut next = None;
    if let Some(goes) = wait.goes.take() {
        let leaves = (goes.panes)();
        let programs = to_ask(&leaves, &goes.agreed);
        if goes.went_on(&leaves) {
            wait.asker
                .tell(asking::Heard::Refused("it stays open, as something there was opened or used since".into()));
        } else if !programs.is_empty() {
            next = Some((programs, goes));
        } else {
            drop(leaves);
            (goes.then)();
            wait.asker.tell(asking::Heard::Done);
        }
    }
    // What asks about closing it may have kept it open.
    for leaf in wait.held.take().iter().filter_map(|leaf| leaf.upgrade()) {
        if let Some(app) = app_with(&leaf) {
            app.close_pane(&leaf);
        }
    }
    if let Some((programs, goes)) = next {
        ask(programs, goes, wait.asker.clone());
    }
}

/// Shows the first pane that's still open of what waits, unless a command
/// asked for it all, and says in one toast which programs are.
fn show_open() {
    let untold: Vec<Rc<Wait>> =
        waiting().into_iter().filter(|wait| wait.goes.borrow().is_some() && !wait.told.replace(true)).collect();
    let mut open: Vec<gtk::Widget> = Vec::new();
    for leaf in untold.iter().flat_map(|wait| wait.open()) {
        if !open.contains(&leaf) {
            open.push(leaf);
        }
    }
    let Some(app) = open.first().and_then(app_with) else { return };
    let by_hand = untold.iter().filter(|wait| !wait.asker.commanded()).find_map(|wait| wait.open().into_iter().next());
    if let Some(leaf) = by_hand {
        app_with(&leaf).unwrap_or_else(|| app.clone()).show_pane(&leaf);
    }
    let titles: Vec<String> = open.iter().map(|leaf| panes::title(leaf).shown).collect();
    let titles = i18n::list(&titles.iter().map(String::as_str).collect::<Vec<_>>());
    // Translators: {titles} are the titles of programs' windows. They were
    // asked to close, and may be asking whether to save.
    let toast = message_toast(&ngettext!(
        "{titles} is still open, and may have a question. Closing again ends it.",
        "{titles} are still open, and may have questions. Closing again ends them.",
        open.len(),
        titles
    ));
    app.toasts.add_toast(toast.clone());
    TOLD.set(Some(toast));
}

/// Every pane of the workspace `name`, in any window.
pub fn in_workspace(name: &str) -> Vec<gtk::Widget> {
    let every = Shared::get().windows().into_iter().flat_map(|app| access::every_pane(&app));
    every.filter(|leaf| panes::view_of(leaf).as_deref() == Some(name)).collect()
}

/// Every pane of the Host view of the profile `id`, in any window.
pub fn in_host_of(id: &str) -> Vec<gtk::Widget> {
    in_workspace(&host_key(id))
}

/// The window that has the pane `leaf`, in a tab or a peek.
pub(super) fn app_with(leaf: &gtk::Widget) -> Option<Rc<App>> {
    Shared::get().windows().into_iter().find(|app| access::every_pane(app).contains(leaf))
}

/// The panes `open` as a command prints them, a line each.
fn lines(open: &[gtk::Widget]) -> String {
    let line = |leaf: &gtk::Widget| {
        let pane = panes::id(leaf).map_or_else(|| "a pane".to_string(), |id| format!("pane {id}"));
        let program = app::program_in(leaf).unwrap_or_default();
        format!("  {pane}, \"{}\": {program}\n", panes::title(leaf).english)
    };
    open.iter().map(line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::closed::{alone, run_until, started};
    use crate::settings::Settings;

    /// Set for the program in the pane, which is the test run again.
    const PROGRAM: &str = "INSULR_CLOSING_TEST";
    const NAME: &str = "window::closing::tests::what_closes_waits_until_its_program_has_closed";

    /// A program that asks something as its window is to close, which is
    /// answered a second later, and then closes it.
    fn program() {
        gtk::init().unwrap();
        let window = gtk::Window::builder().title("Notes").build();
        let (answered, done) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
        let closed = done.clone();
        window.connect_close_request(move |window| {
            if answered.replace(true) {
                closed.set(true);
                return glib::Propagation::Proceed;
            }
            let window = window.clone();
            glib::timeout_add_local_once(Duration::from_secs(1), move || window.close());
            glib::Propagation::Stop
        });
        window.present();
        run_until(Duration::ZERO, Duration::from_secs(30), || done.get());
        // SAFETY: nothing is left to do here.
        unsafe { libc::_exit(0) };
    }

    #[test]
    fn what_closes_waits_until_its_program_has_closed() {
        if std::env::var_os(PROGRAM).is_some() {
            program();
        }
        alone(NAME, || {
            if started() {
                close_twice();
            }
        });
    }

    fn close_twice() {
        let env = app::Env {
            workspace: None,
            profile: "test".into(),
            host: Rc::new(|_, _| {}),
            status: Rc::default(),
            settings: Rc::new(RefCell::new(Settings { keep_panes: false, ..Settings::default() })),
            open: Rc::new(|_, _, _| {}),
            on_output: Rc::new(|_| {}),
            toast: Rc::new(|_| {}),
        };
        let test = std::env::current_exe().unwrap();
        let command = format!("env {PROGRAM}=1 {} --exact {NAME} --nocapture", test.display());
        let shown = || {
            let leaf = app::new(&env, Kind::App, Some(&command), None);
            let window = gtk::Window::builder().child(&leaf).default_width(400).default_height(300).build();
            window.present();
            (leaf, window)
        };
        let runs = |leaf: &gtk::Widget| {
            app::run(leaf, None);
            run_until(Duration::ZERO, Duration::from_secs(20), || app::may_ask(leaf));
            assert!(app::may_ask(leaf), "its window shows");
        };
        let (leaf, window) = shown();
        let leaves = [leaf.clone()];
        let closes = |agreed: &Panes| {
            let (closed, leaf) = (Rc::new(Cell::new(false)), leaf.downgrade());
            let done = closed.clone();
            after(move || Vec::from_iter(leaf.upgrade()), agreed.clone(), move || done.set(true));
            closed
        };
        assert!(closes(&Vec::new()).get(), "nothing runs there yet");

        runs(&leaf);
        assert!(still_open(&leaves).is_empty(), "it hasn't been asked");
        let first = closes(&Vec::new());
        run_until(Duration::from_millis(400), Duration::ZERO, || true);
        assert!(!first.get() && app::may_ask(&leaf), "it has a question");
        let agreed = still_open(&leaves);
        assert_eq!(agreed.len(), 1);
        assert!(closes(&agreed).get(), "the person agreed to end it");
        assert!(!first.get());
        run_until(Duration::ZERO, Duration::from_secs(10), || first.get());
        assert!(first.get(), "its question was answered");
        assert!(still_open(&leaves).is_empty());
        window.destroy();

        // Another pane opens beside the program while it asks.
        let (leaf, window) = shown();
        runs(&leaf);
        let (beside, closed) = (Rc::new(RefCell::new(Vec::new())), Rc::new(Cell::new(false)));
        let (all, done, program) = (beside.clone(), closed.clone(), leaf.downgrade());
        let panes = move || program.upgrade().into_iter().chain(all.borrow().clone()).collect();
        after(panes, Vec::new(), move || done.set(true));
        beside.borrow_mut().push(app::new(&env, Kind::App, None, None).upcast::<gtk::Widget>());
        run_until(Duration::ZERO, Duration::from_secs(10), || waiting().is_empty());
        assert!(waiting().is_empty() && !closed.get(), "what was opened there keeps it open");
        window.destroy();
    }
}
