//! What `insulr` asks of the window, wherever it runs, which comes through
//! insulrd (see `insulr_core::api::Request::Answer`): Insulr answers for
//! its application id on a connection of its own, made again whenever
//! insulrd restarts, and answers each thing asked as a command line would,
//! printing as it goes and ending with an exit status.

use std::cell::{Cell, RefCell};
use std::io::{BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use adw::prelude::*;
use gtk::{gio, glib};
use insulr_core::api::{self, Answered, Client, Reply, Said};
use insulr_core::printed::Stdout;
use serde_json::Value;

use crate::cli;
use crate::debug_info;
use crate::far;
use crate::window;

/// How soon a connection that couldn't be made is tried again.
const AGAIN: Duration = Duration::from_millis(250);
/// How soon it's tried again for a while after one that worked has gone,
/// as insulrd restarts, so that what's asked meanwhile waits the least.
const AGAIN_SOON: Duration = Duration::from_millis(20);
const SOON_FOR: u32 = 100;
/// How long what's said may take to write before it's given up on, as
/// it's written on the main loop.
const WRITES_WITHIN: Duration = Duration::from_secs(1);
/// The most printed in one line to insulrd, in bytes, which takes none
/// longer than 16 MiB: JSON can make six bytes of one. More, such as a long
/// page's text, goes in several.
const PRINTED_AT_ONCE: usize = 1 << 20;
/// How long what's asked waits for insulrd's status: for the first, of an
/// Insulr that has only just started, and for the one with what the command
/// before it changed.
const STATUS_WITHIN: Duration = Duration::from_secs(3);

type Writer = Arc<Mutex<UnixStream>>;

/// The connection that answers, while there is one.
static CONNECTION: Mutex<Option<UnixStream>> = Mutex::new(None);
/// Insulr is quitting, and answers no more.
static LEAVING: AtomicBool = AtomicBool::new(false);

/// How long an Insulr started with no window waits for `insulr` to ask it
/// something before it quits.
const ASKED_WITHIN: u32 = 60;

thread_local! {
    /// What keeps an Insulr started with no window running until it has
    /// been asked something (see `wait_to_be_asked`).
    static WAITING: RefCell<Option<gio::ApplicationHoldGuard>> = const { RefCell::new(None) };
}

/// Keeps an Insulr started with no window running until its first window
/// opens, or it has answered what it was started for, or for
/// [`ASKED_WITHIN`] seconds. From then on it quits with its last window,
/// as one started with a window does, so one started for what then
/// failed doesn't stay. `insulr` starts one only for what opens something
/// (`Asked::opens_insulr`), so the lists a script asks for while it waits
/// for Insulr to answer don't end the wait.
pub fn wait_to_be_asked(app: &adw::Application) {
    WAITING.with(|waiting| *waiting.borrow_mut() = Some(app.hold()));
    app.connect_window_added(|_, _| stop_waiting());
    glib::timeout_add_seconds_local_once(ASKED_WITHIN, stop_waiting);
}

fn stop_waiting() {
    drop(WAITING.with(|waiting| waiting.borrow_mut().take()));
}

/// Something asked, as insulrd sent it, with where to answer.
struct Incoming {
    number: u64,
    asked: Value,
    caller: Value,
    to: Writer,
    /// The number of the status insulrd had then (see `Reply::Asked`).
    status: u64,
}

/// Starts answering what's asked of the Insulr with `application`'s id,
/// for as long as it runs. An Insulr that shows a host (see `far::shown`)
/// answers there, with the id of the Insulr asked for there, as it does
/// at another host's insulrd for its panes (see `listen_at`).
pub fn listen(application: &adw::Application) {
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || follow(crate::APP_ID, &tx));
    application.connect_shutdown(|_| leave());
    let application = application.downgrade();
    glib::spawn_future_local(async move {
        // One status that doesn't come holds up the first thing asked, and
        // not each one after it too.
        let mut heard = true;
        while let Ok(Incoming { number, asked, caller, to, status }) = rx.recv().await {
            let within = if heard { STATUS_WITHIN } else { Duration::ZERO };
            heard = window::status_heard(status, within).await;
            let Some(application) = application.upgrade() else { return };
            if let Some(host) = far::shown() {
                answer_far(&application, &host.name, true, number, asked, caller, to);
                continue;
            }
            if let Some(id) = caller.get("terminal").and_then(Value::as_str)
                && another_insulrs(id).await
            {
                pass(number, &to);
                continue;
            }
            answer(&application, asked, caller, Line::new(number, to));
        }
    });
}

/// Whether terminal `id` of this Insulr's insulrd is one that the Insulr of
/// another machine shows (see `terminal::far_options`), and no pane here
/// does: what's asked from it is that Insulr's to answer, which answers
/// here too while it shows it.
async fn another_insulrs(id: &str) -> bool {
    if window::control::from_pane(id).is_ok() {
        return false;
    }
    let asked = insulr_core::api::Request::Terminal { id: id.to_string(), wait_ms: 0 };
    let Ok(Reply::Terminals { terminals }) = crate::daemon::call(asked).await else { return false };
    let meta = terminals.first().and_then(|terminal| serde_json::from_str::<Value>(&terminal.meta).ok());
    let app = meta.as_ref().and_then(|meta| meta.get("app")).and_then(Value::as_str).unwrap_or_default();
    app.strip_prefix(crate::APP_ID).is_some_and(|rest| rest.starts_with('@'))
}

/// Starts answering what's asked of this Insulr at the insulrd of `host`,
/// whose socket here is `socket`, until `stop`: from the terminals there
/// that panes here show (see `far`).
pub fn listen_at(host: &str, socket: PathBuf, stop: far::Stop) {
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        while !stop.is_set() && !LEAVING.load(Ordering::SeqCst) {
            if let Ok((reader, writer)) = Client::connect_at(&socket).and_then(|client| client.answer(crate::APP_ID)) {
                let _ = writer.set_write_timeout(Some(WRITES_WITHIN));
                stop.keep("answers", &writer);
                let to: Writer = Arc::new(Mutex::new(writer));
                for line in lines(reader) {
                    let Ok(asked) = serde_json::from_str(&line) else { continue };
                    let Reply::Asked { number, asked, caller, status } = asked else { continue };
                    if tx.send_blocking(Incoming { number, asked, caller, to: to.clone(), status }).is_err() {
                        return;
                    }
                }
            }
            if tx.is_closed() {
                return;
            }
            std::thread::sleep(FAR_AGAIN);
        }
    });
    let host = host.to_string();
    glib::spawn_future_local(async move {
        // Its status isn't the one this Insulr follows, so there's none to
        // wait for.
        while let Ok(Incoming { number, asked, caller, to, .. }) = rx.recv().await {
            let Some(application) = gio::Application::default().and_downcast::<adw::Application>() else { return };
            answer_far(&application, &host, false, number, asked, caller, to);
        }
    });
}

/// The lines that come from insulrd, until it closes the connection or
/// sends one that's too long.
fn lines(mut reader: BufReader<UnixStream>) -> impl Iterator<Item = String> {
    std::iter::from_fn(move || {
        let mut line = String::new();
        api::read_line(&mut reader, &mut line).is_ok_and(|read| read > 0).then_some(line)
    })
}

/// How soon a connection to another machine's insulrd that couldn't be
/// made, as while its link is down, is tried again.
const FAR_AGAIN: Duration = Duration::from_secs(1);

/// Hands what's asked back to insulrd for the next window that answers
/// there (see `insulr_core::api::Said::pass`).
fn pass(number: u64, to: &Writer) {
    let said = Said { pass: true, ..Said::default() };
    let Ok(mut line) = serde_json::to_vec(&Answered { number, said }) else { return };
    line.push(b'\n');
    if let Ok(mut to) = to.lock()
        && to.write_all(&line).is_err()
    {
        let _ = to.shutdown(Shutdown::Both);
    }
}

/// Answers `asked`, which `caller` asked at the insulrd of `host`: from a
/// terminal there that a pane here shows, else, when that insulrd is this
/// Insulr's `own`, from where no pane shows. Anything else is another
/// Insulr's to answer. What runs there may do what keeps to its own panes
/// and to that machine (see `far_allows`).
#[allow(clippy::too_many_arguments)]
fn answer_far(app: &adw::Application, host: &str, own: bool, number: u64, asked: Value, caller: Value, to: Writer) {
    let caller: cli::Caller = serde_json::from_value(caller).unwrap_or_default();
    let pane = caller.terminal.as_deref().and_then(|id| far::pane_of(host, id));
    if pane.is_none() && (caller.terminal.is_some() || !own) {
        return pass(number, &to);
    }
    let line = Line::new(number, to);
    let asked: cli::Asked = match serde_json::from_value(asked) {
        Ok(asked) => asked,
        Err(e) => {
            return line.fail(&format!("Insulr can't read what insulr asked, so they're from different builds: {e}"));
        }
    };
    let from = window::From::Pane(pane.as_ref().and_then(crate::panes::id));
    if let Err(e) = far_allows(&asked, &from, host) {
        return line.fail(&e);
    }
    // Where the command ran there, which is where a terminal it opens
    // starts.
    let there = caller.cwd.as_ref().map(|cwd| cwd.path.clone());
    line.asked_from(pane.as_ref().and_then(|pane| crate::panes::opener_id(pane, true)), &caller);
    let home = glib::home_dir();
    if let Err(e) = run_far(app, asked, from, host, there, (caller.stdout, caller.json), &home, &line) {
        line.fail(&e);
    }
}

/// Whether a program on `host` may have this Insulr do `asked`, from the
/// pane `from` names: open terminals there, and list, show, name and close
/// the panes of that host that it shows, with the tabs they're in. The
/// windows are that host's too in an Insulr that shows it. Nothing that
/// runs a program here, reads a file here or changes what's set here, which
/// only what runs on this machine may do.
fn far_allows(asked: &cli::Asked, from: &window::From, host: &str) -> Result<(), String> {
    // The same for a pane that isn't there, which it isn't told.
    let not_theirs = |pane: &str| format!("{host} has no pane {pane} here, and a program there can name no other's");
    let pane_ok = |pane: Option<&str>| -> Result<(), String> {
        let Some(pane) = pane else { return Ok(()) };
        match window::control::from_pane(pane) {
            Ok(window::From::Pane(Some(number))) if far::shows_number(number, host) => Ok(()),
            _ => Err(not_theirs(pane)),
        }
    };
    // For what acts on the active pane, whosever it is, when it's asked from
    // none, and with `whole` on those stacked with it.
    let acts_ok = |pane: Option<&str>, whole: bool| -> Result<(), String> {
        pane_ok(pane)?;
        let from = match pane {
            Some(pane) => &window::control::from_pane(pane)?,
            None => from,
        };
        match window::control::acted_on(from, whole)?.into_iter().find(|number| !far::shows_number(*number, host)) {
            Some(_) if whole => Err(format!("not every pane of that stack is {host}'s, so close it from this machine")),
            Some(_) => Err(format!("the active pane isn't {host}'s, so say which pane with --pane")),
            None => Ok(()),
        }
    };
    match asked {
        cli::Asked::Activate | cli::Asked::Panes { .. } | cli::Asked::Tabs { .. } | cli::Asked::Actions { .. } => {
            Ok(())
        }
        cli::Asked::Windows { .. } | cli::Asked::InWorkspace(_) if far::shown().is_some() => Ok(()),
        cli::Asked::Windows { .. } => Err(format!(
            "a program on {host} can list its panes here and the tabs they're in, but not this machine's windows: \
             run it here"
        )),
        cli::Asked::Open(open) if open.workspace.is_none() || far::shown().is_some() => pane_ok(open.pane.as_deref()),
        cli::Asked::OpenPane(open)
            if open.kind == "terminal" && (open.workspace.is_none() || far::shown().is_some()) =>
        {
            pane_ok(open.pane.as_deref())
        }
        cli::Asked::Close { pane, whole, .. } => acts_ok(pane.as_deref(), *whole),
        cli::Asked::Focus(pane) | cli::Asked::Resize { pane, .. } | cli::Asked::Label { pane, .. } => {
            acts_ok(pane.as_deref(), false)
        }
        cli::Asked::CloseOpened { opener, .. } => pane_ok(opener.as_deref()),
        cli::Asked::Rename(naming) | cli::Asked::Color(naming) if !naming.tab => acts_ok(naming.pane.as_deref(), false),
        _ => Err(format!(
            "a program on {host} can open terminals there, and list and arrange their panes, but not this, which \
             would act on this machine: run it here"
        )),
    }
}

/// Does what `far_allows` lets a program on `host` do, which ran in the
/// directory `there` on that machine: as `run` does, with the terminals it
/// opens kept there.
#[allow(clippy::too_many_arguments)]
fn run_far(
    app: &adw::Application,
    asked: cli::Asked,
    from: window::From,
    host: &str,
    there: Option<PathBuf>,
    (stdout, json): (Stdout, bool),
    home: &Path,
    line: &Line,
) -> Result<(), String> {
    let at = |dir: Option<String>| -> Option<String> {
        let dir = match (&there, dir) {
            (Some(there), Some(dir)) => there.join(dir),
            (None, Some(dir)) => PathBuf::from(dir),
            (Some(there), None) => there.clone(),
            (None, None) => return None,
        };
        dir.to_str().map(String::from)
    };
    match asked {
        cli::Asked::Open(mut open) => {
            let dir = at(open.dir.take());
            let from = match open.pane.take() {
                Some(pane) => window::control::from_pane(&pane)?,
                None => from,
            };
            crate::terminal::beside_far(host, dir, || {
                run(app, cli::Asked::Open(open), from, home, (stdout, json), line)
            })
        }
        cli::Asked::OpenPane(mut open) => {
            let dir = at(open.dir.take());
            crate::terminal::beside_far(host, dir, || {
                run(app, cli::Asked::OpenPane(open), from, home, (stdout, json), line)
            })
        }
        // Only the panes of terminals there, and the tabs that hold them.
        cli::Asked::Panes { json, cursor, .. } => {
            let (theirs, _) = far_lists(host);
            line.print(&match json {
                true => stdout.json(&insulr_core::events::listed_after(cursor.as_deref(), "panes", theirs.into())),
                false => window::control::listed_text(&theirs, false, stdout),
            });
            Ok(())
        }
        cli::Asked::Tabs { json } => {
            let (_, tabs) = far_lists(host);
            line.print(&match json {
                true => stdout.json(&tabs),
                false => window::manage::listed_tabs_text(&tabs, stdout),
            });
            Ok(())
        }
        asked => run(app, asked, from, home, (stdout, json), line),
    }
}

/// The panes and tabs a program on `host` sees, as `insulr pane list
/// --json` and `insulr tab list --json` have them: the panes whose
/// terminals its insulrd keeps, and the tabs with one. `--usage` adds
/// nothing, as usage is measured on this machine.
fn far_lists(host: &str) -> (Vec<Value>, Vec<Value>) {
    let theirs = |pane: &Value| match far::shown() {
        Some(_) => !pane["terminal"].is_null(),
        None => pane["host"].as_str() == Some(host),
    };
    only(theirs, window::control::panes(), window::manage::tabs())
}

/// Those of `panes` that are `theirs`, and of `tabs` with one, without what
/// they say of the other panes: the numbers of those, and the title of a
/// tab while it's named after one of them, which its active pane then is.
fn only(theirs: impl Fn(&Value) -> bool, panes: Vec<Value>, tabs: Vec<Value>) -> (Vec<Value>, Vec<Value>) {
    let mut panes: Vec<Value> = panes.into_iter().filter(theirs).collect();
    let numbers: Vec<Value> = panes.iter().map(|pane| pane["pane"].clone()).collect();
    let mut kept = Vec::new();
    for mut tab in tabs {
        let held = tab["panes"].as_array().into_iter().flatten();
        let own: Vec<Value> = held.filter(|number| numbers.contains(number)).cloned().collect();
        if own.is_empty() {
            continue;
        }
        if !own.contains(&tab["active"]) {
            tab["active"] = Value::Null;
            tab["title"] = Value::Null;
            for pane in panes.iter_mut().filter(|pane| own.contains(&pane["pane"])) {
                pane["tab_title"] = Value::Null;
            }
        }
        tab["panes"] = own.into();
        kept.push(tab);
    }
    for beside in panes.iter_mut().filter_map(|pane| pane["neighbors"].as_object_mut()) {
        beside.values_mut().filter(|number| !numbers.contains(number)).for_each(|number| *number = Value::Null);
    }
    (panes, kept)
}

/// Stops answering, as Insulr quits: insulrd hears at once, and from then
/// on what's asked goes to the next Insulr rather than wait on this one.
fn leave() {
    LEAVING.store(true, Ordering::SeqCst);
    if let Some(connection) = CONNECTION.lock().unwrap_or_else(PoisonError::into_inner).take() {
        let _ = connection.shutdown(Shutdown::Both);
    }
}

/// Keeps a connection that answers for application id `app` open, sending
/// what comes on it to `tx`, until the app has gone.
fn follow(app: &str, tx: &async_channel::Sender<Incoming>) {
    let mut soon = 0;
    loop {
        match Client::connect().and_then(|client| client.answer(app)) {
            Ok((reader, writer)) => {
                let _ = writer.set_write_timeout(Some(WRITES_WITHIN));
                *CONNECTION.lock().unwrap_or_else(PoisonError::into_inner) = writer.try_clone().ok();
                if LEAVING.load(Ordering::SeqCst) {
                    leave();
                    return;
                }
                let to: Writer = Arc::new(Mutex::new(writer));
                for line in lines(reader) {
                    let Ok(asked) = serde_json::from_str(&line) else { continue };
                    let Reply::Asked { number, asked, caller, status } = asked else { continue };
                    if tx.send_blocking(Incoming { number, asked, caller, to: to.clone(), status }).is_err() {
                        return;
                    }
                }
                soon = SOON_FOR;
            }
            Err(_) => soon = soon.saturating_sub(1),
        }
        if tx.is_closed() || LEAVING.load(Ordering::SeqCst) {
            return;
        }
        std::thread::sleep(if soon > 0 { AGAIN_SOON } else { AGAIN });
    }
}

/// Something asked, being answered. As with a command line, what's
/// printed goes to the `insulr` that asked as it's printed, and it's done,
/// with the exit status set last, once nothing holds it.
#[derive(Clone)]
pub struct Line(Rc<Pending>);

struct Pending {
    number: u64,
    to: Writer,
    code: Cell<u8>,
    /// Answering it ends the wait of an Insulr started with no window
    /// (see `wait_to_be_asked`).
    ends_wait: Cell<bool>,
    /// How the panes it opens open (see `panes::Opening`): which terminal
    /// opened them and what labels they're given.
    opening: RefCell<crate::panes::Opening>,
    /// The number of the first pane made after it was asked: a pane it
    /// shows with a lower one was there already.
    first: Cell<u64>,
    /// Whether what it opens takes the focus, when `insulr open` said.
    focus: Cell<Option<bool>>,
    /// What it opens leaves the focus where it is unless it said: a
    /// program in a pane's terminal asked, or an agent working there.
    by_program: Cell<bool>,
}

impl Pending {
    fn say(&self, said: Said) {
        let Ok(mut line) = serde_json::to_vec(&Answered { number: self.number, said }) else { return };
        line.push(b'\n');
        let Ok(mut to) = self.to.lock() else { return };
        // A line written in part would spoil the next, so a connection that
        // can't take one goes, and another is made.
        if to.write_all(&line).is_err() {
            let _ = to.shutdown(Shutdown::Both);
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.say(Said { code: Some(self.code.get()), ..Said::default() });
        // Once idle, so the hold isn't let go of while this is dropped.
        if self.ends_wait.get() {
            glib::idle_add_local_once(stop_waiting);
        }
    }
}

impl Line {
    /// Takes up what's asked, which the `insulr` that asked hears at once,
    /// and again every few seconds until it's done, so it can tell a window
    /// that waits for a person from one that's stuck (see
    /// `insulr_core::api::Request::Ask`).
    fn new(number: u64, to: Writer) -> Line {
        let line = Line(Rc::new(Pending {
            number,
            to,
            code: Cell::new(0),
            ends_wait: Cell::new(true),
            opening: RefCell::default(),
            first: Cell::new(u64::MAX),
            focus: Cell::new(None),
            by_program: Cell::new(false),
        }));
        line.0.say(Said::default());
        let pending = Rc::downgrade(&line.0);
        glib::timeout_add_seconds_local(api::ALIVE_EVERY.as_secs() as u32, move || match pending.upgrade() {
            Some(pending) => {
                pending.say(Said::default());
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        line
    }

    /// Has the panes it opens from now on say that terminal `terminal`,
    /// which it was asked from, opened them, and take the focus as
    /// `caller` says. A pane opened by a program run in a pane's terminal,
    /// rather than typed there, or by an agent there while it works,
    /// leaves the focus where it is unless `caller` says otherwise.
    fn asked_from(&self, terminal: Option<String>, caller: &cli::Caller) {
        let in_pane = terminal.is_some() || caller.pane.is_some();
        let working = terminal
            .as_deref()
            .and_then(crate::agents::state_of)
            .is_some_and(|state| state.state == insulr_core::agents::WORKING);
        self.0.focus.set(caller.focus);
        self.0.by_program.set(in_pane && (caller.by_program || working));
        let labels = caller.labels.clone();
        *self.0.opening.borrow_mut() = crate::panes::Opening { by: terminal, labels, ..Default::default() };
        self.0.first.set(crate::panes::next_id());
    }

    /// How the panes it opens open (see `panes::Opening`), when it `opens`
    /// some: one that waits for the person, as an editor's `--wait` does,
    /// takes the focus as one a person asked for does. What doesn't open
    /// panes, such as `insulr pane focus`, moves the focus as it says.
    fn opening(&self, opens: bool, waits_for_you: bool) -> crate::panes::Opening {
        let keeps_focus = match self.0.focus.get() {
            Some(focus) => !focus,
            None => opens && self.0.by_program.get() && !waits_for_you,
        };
        let mut opening = self.0.opening.borrow_mut();
        opening.keeps_focus = keeps_focus;
        opening.takes_focus = self.0.focus.get() == Some(true);
        opening.clone()
    }

    /// Has `leaf`, a pane it showed what it was asked to in, say which
    /// terminal opened it, with the labels asked for, when it opened it
    /// rather than found it there.
    fn opened(&self, leaf: &gtk::Widget) {
        if crate::panes::id(leaf).is_some_and(|id| id >= self.0.first.get()) {
            let opening = self.0.opening.borrow().clone();
            crate::panes::opening_as(opening, || crate::panes::mark_opened(leaf));
        }
    }

    pub fn print(&self, text: &str) {
        for text in pieces(text, PRINTED_AT_ONCE) {
            self.0.say(Said { text: text.into(), ..Said::default() });
        }
    }

    pub fn printerr(&self, text: &str) {
        self.0.say(Said { text: text.into(), err: true, ..Said::default() });
    }

    pub fn set_exit_code(&self, code: u8) {
        self.0.code.set(code);
    }

    fn fail(&self, e: &str) {
        self.printerr(&format!("insulr: {e}\n"));
        self.set_exit_code(1);
    }
}

/// `text` in pieces of `most` bytes at most, with no character split.
fn pieces(text: &str, most: usize) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let (piece, after) = rest.split_at(rest.floor_char_boundary(most));
        rest = after;
        (!piece.is_empty()).then_some(piece)
    })
}

/// Lets what's asked be answered once it has happened, as `insulr open
/// editor --wait` is once its file is closed: the `insulr` that asked
/// waits until then (see `window::Answer`).
fn answer_later(line: &Line) -> window::Answer {
    let line = line.clone();
    Box::new(move |answer| match answer {
        Ok(text) => line.print(&text),
        Err(e) => line.fail(&e),
    })
}

/// Lets the dialog what's asked opens be answered by a person first (see
/// `window::asking`): the `insulr` that asked waits for their answer,
/// and exits with 1 when they say no, or with `ASKED_A_PERSON` when they
/// haven't answered in time, saying what the dialog asks, or which programs
/// may be asking them something.
fn answer_asked(line: &Line) -> window::asking::Reply {
    let line = line.clone();
    Box::new(move |heard| match heard {
        window::asking::Heard::Done => {}
        window::asking::Heard::Refused(said) => line.fail(&said),
        window::asking::Heard::Waiting(said) => {
            line.printerr(&format!("insulr: Insulr asked a person: {said}\n"));
            line.set_exit_code(insulr_core::asked::ASKED_A_PERSON);
        }
        window::asking::Heard::Open(said) => {
            line.printerr(&format!(
                "insulr: still open, as the program there may be asking a person something:\n{said}"
            ));
            line.set_exit_code(insulr_core::asked::ASKED_A_PERSON);
        }
    })
}

/// What `insulr open` prints of the pane it opened, or showed what it was
/// given in: with `json`, its number and the id of the terminal it shows,
/// or `null`, and otherwise what `text` makes of it, if anything. A pane
/// it opened says which terminal opened it.
fn shown(line: &Line, json: bool, stdout: Stdout, text: Option<fn(&gtk::Widget) -> Option<String>>) -> window::Shown {
    let line = line.clone();
    Box::new(move |leaf| {
        line.opened(leaf);
        let said = match json {
            true => Some(stdout.json(&serde_json::json!({
                "pane": crate::panes::id(leaf),
                "terminal": crate::events::terminal_of(leaf),
            }))),
            false => text.and_then(|text| text(leaf)).map(|said| format!("{said}\n")),
        };
        if let Some(said) = said {
            line.print(&said);
        }
    })
}

/// A pane's number, as `insulr open` prints it.
fn number(leaf: &gtk::Widget) -> Option<String> {
    crate::panes::id(leaf).map(|number| number.to_string())
}

/// The id of the terminal a pane shows, as `insulr open terminal` prints
/// it.
fn terminal(leaf: &gtk::Widget) -> Option<String> {
    crate::events::terminal_of(leaf)
}

/// How long the person has to answer a dialog, from `within_ms`, up to the
/// longest wait GLib counts.
fn within(within_ms: Option<u64>) -> Duration {
    const LONGEST: Duration = Duration::from_secs(24 * 86_400);
    within_ms.map_or(insulr_core::asked::ASKS_WITHIN, Duration::from_millis).min(LONGEST)
}

/// Answers `asked`, which `caller` asked, on `line`.
fn answer(app: &adw::Application, asked: Value, caller: Value, line: Line) {
    let asked: cli::Asked = match serde_json::from_value(asked) {
        Ok(asked) => asked,
        Err(e) => {
            return line.fail(&format!("Insulr can't read what insulr asked, so they're from different builds: {e}"));
        }
    };
    line.0.ends_wait.set(asked.opens_insulr());
    let caller: cli::Caller = serde_json::from_value(caller).unwrap_or_default();
    // Files named from a directory this finds elsewhere, or not at all, are
    // another computer's or a container's.
    let cwd = caller.cwd.as_ref().filter(|cwd| cwd.is_here());
    if cwd.is_none()
        && let Some(path) = asked.paths().first()
    {
        return line.fail(&match &caller.cwd {
            Some(cwd) => format!(
                "Insulr can't open {path}: insulr ran in {}, which isn't a directory Insulr sees, as on another computer",
                cwd.path.display()
            ),
            None => format!("Insulr can't open {path}: insulr couldn't find the directory it ran in"),
        });
    }
    let cwd = cwd.map(|cwd| cwd.path.clone()).unwrap_or_else(glib::home_dir);
    // A terminal insulrd doesn't keep has no id of its own to say: its pane
    // has one for the panes it opens.
    let opener = caller.terminal.clone().or_else(|| caller.pane.and_then(window::control::opener_of_pane));
    line.asked_from(opener, &caller);
    // A terminal insulrd keeps says which it is, and its pane's number is
    // from the Insulr that opened it.
    let from = match caller.terminal.clone() {
        Some(terminal) => window::From::Terminal(terminal),
        None => window::From::Pane(caller.pane),
    };
    // The window it brings forward has the focus with the caller's token,
    // and one it hides has nothing to do with it.
    if asked == cli::Asked::ToggleWindow {
        return window::hotkey::toggle(caller.activation);
    }
    if let Err(e) = run(app, asked, from, &cwd, (caller.stdout, caller.json), &line) {
        line.fail(&e);
    }
    // What a desktop's launcher asked brings Insulr forward with the focus.
    if let Some(token) = &caller.activation
        && let Some(window) = app.active_window()
    {
        window.set_startup_id(token);
    }
}

/// `file` as given, from `cwd`: a path, or a URI.
fn file_of(file: Option<String>, cwd: &Path) -> Option<PathBuf> {
    file.and_then(|file| gio::File::for_commandline_arg_and_cwd(file, cwd).path())
}

/// Does what's asked, run from `from` in `cwd`, printing on `line` for
/// where `stdout` goes, and with `json` what `insulr open` prints as JSON.
fn run(
    app: &adw::Application,
    asked: cli::Asked,
    from: window::From,
    cwd: &Path,
    (stdout, json): (Stdout, bool),
    line: &Line,
) -> Result<(), String> {
    // `--pane PANE` opens beside that pane as if run there.
    let pane = match &asked {
        cli::Asked::Open(open) => open.pane.clone(),
        cli::Asked::App(asked) => asked.pane.clone(),
        cli::Asked::View { pane, .. } | cli::Asked::Browse { pane, .. } => pane.clone(),
        cli::Asked::Edit(edit) => edit.pane.clone(),
        _ => None,
    };
    let from = match pane.map(|pane| window::control::from_pane(&pane)) {
        Some(from) => from?,
        None => from,
    };
    let opens = matches!(
        &asked,
        cli::Asked::Open(_)
            | cli::Asked::OpenPane(_)
            | cli::Asked::View { .. }
            | cli::Asked::Browse { .. }
            | cli::Asked::Edit(_)
            | cli::Asked::App(_)
            | cli::Asked::Layout(_)
    );
    let waits_for_you = matches!(&asked, cli::Asked::Edit(edit) if edit.wait);
    let opening = line.opening(opens, waits_for_you);
    crate::panes::opening_as(opening, || answer_now(app, asked, from, cwd, (stdout, json), line))
}

/// `run`, once it knows how the panes it opens open.
fn answer_now(
    app: &adw::Application,
    asked: cli::Asked,
    from: window::From,
    cwd: &Path,
    (stdout, json): (Stdout, bool),
    line: &Line,
) -> Result<(), String> {
    match asked {
        cli::Asked::Activate => {
            app.activate();
            Ok(())
        }
        cli::Asked::ToggleWindow => {
            window::hotkey::toggle(None);
            Ok(())
        }
        cli::Asked::View { file, into: Some(into), .. } => match file_of(file, cwd) {
            Some(path) => window::manage::show_in(&into, &path).map(|leaf| shown(line, json, stdout, None)(&leaf)),
            None => Err("--reuse=PANE takes a file to show there".into()),
        },
        cli::Asked::View { file, into: None, .. } => {
            let shown = shown(line, json, stdout, None);
            window::view_from_terminal(app, from, file_of(file, cwd).as_deref(), cwd, shown)
        }
        cli::Asked::Browse { url, into: Some(into), replace, .. } => {
            window::manage::browse_in(&into, &url, replace, cwd).map(|leaf| shown(line, json, stdout, None)(&leaf))
        }
        cli::Asked::Browse { url, into: None, replace, xdg_open, .. } => {
            let shown = shown(line, json, stdout, None);
            window::browse_from_terminal(app, from, &url, cwd, replace, xdg_open.as_deref(), shown)
        }
        cli::Asked::Link { link, clicked_in } => window::open_link(&from, &link, clicked_in),
        cli::Asked::OpenPane(open) => {
            let shown = shown(line, json, stdout, Some(number));
            window::manage::open_pane(app, &from, open, cwd, shown, answer_later(line))
        }
        cli::Asked::Edit(edit) => {
            window::edit_from_terminal(app, from, edit, cwd, shown(line, json, stdout, None), answer_later(line))
        }
        cli::Asked::App(asked) if asked.here || asked.env => {
            Err("--here and --env are for insulr to do where it runs, not the window".into())
        }
        cli::Asked::App(asked) => {
            let shown = shown(line, json, stdout, (!asked.wait).then_some(number));
            window::app_from_command_line(app, from, asked, cwd, shown, answer_later(line))
        }
        cli::Asked::Browser(asked) => window::browser_from_terminal(from, asked, cwd, answer_later(line)),
        cli::Asked::RequestAccess { pane, timeout_ms } => {
            window::access::request(&from, pane.as_deref(), within(timeout_ms), answer_asked(line))
        }
        cli::Asked::Screenshot(asked) => window::screenshot(&from, asked, cwd, answer_later(line)),
        cli::Asked::Open(open) if open.wait => {
            let done = line.clone();
            let said = shown(line, json, stdout, Some(terminal));
            window::open_and_wait(app, from, open, cwd, said, move |ended| match ended {
                Ok(status) => done.set_exit_code(status),
                Err(e) => done.fail(&e),
            })
        }
        cli::Asked::Open(open) => {
            let (said, failed) = (shown(line, json, stdout, Some(terminal)), line.clone());
            window::open_from_command_line(app, from, open, cwd, move |opened| match opened {
                // For a script to read and type into, or wait on.
                Ok(leaf) => said(&leaf),
                Err(e) => failed.fail(&e),
            })
        }
        cli::Asked::Panes { json, usage: true, cursor } => {
            window::control::panes_with_usage(json, cursor, stdout, answer_later(line));
            Ok(())
        }
        cli::Asked::Panes { json, usage: false, cursor } => {
            line.print(&match json {
                true => stdout.json(&insulr_core::events::listed_after(
                    cursor.as_deref(),
                    "panes",
                    window::control::panes().into(),
                )),
                false => window::control::panes_text(stdout),
            });
            Ok(())
        }
        cli::Asked::Tabs { json } => {
            line.print(&match json {
                true => stdout.json(&window::manage::tabs()),
                false => window::manage::tabs_text(stdout),
            });
            Ok(())
        }
        cli::Asked::InWorkspace(name) => {
            line.print(&serde_json::to_string(&window::control::in_workspace(&name)).unwrap_or_default());
            Ok(())
        }
        cli::Asked::Windows { json } => {
            line.print(&match json {
                true => stdout.json(&window::manage::windows()),
                false => window::manage::windows_text(stdout),
            });
            Ok(())
        }
        cli::Asked::Rename(naming) => window::manage::rename(&from, naming),
        cli::Asked::Label { pane, set, remove } => {
            window::manage::label(&from, pane.as_deref(), set, remove).map(|said| line.print(&said))
        }
        cli::Asked::Color(naming) => window::manage::color(&from, naming),
        cli::Asked::Move(moving) => window::manage::move_pane(&from, moving),
        cli::Asked::Arrange(arranging) => window::manage::arrange(&from, arranging).map(|said| line.print(&said)),
        cli::Asked::Change { pane, kind } => window::manage::change_kind(&from, pane.as_deref(), &kind),
        cli::Asked::Resize { pane, side, steps } => window::manage::resize(&from, pane.as_deref(), side, steps),
        cli::Asked::Show { view, profile } => window::manage::show(app, view, profile),
        cli::Asked::Archive(workspace) => window::manage::archive(app, &workspace, true),
        cli::Asked::Unarchive(workspace) => window::manage::archive(app, &workspace, false),
        cli::Asked::Paste { pane, files } => {
            window::manage::paste(&from, pane.as_deref(), files, cwd, answer_later(line))
        }
        cli::Asked::Queue(asked) => window::manage::queue(&from, asked, stdout).map(|said| line.print(&said)),
        cli::Asked::History(asked) => window::manage::history(asked, stdout).map(|said| line.print(&said)),
        cli::Asked::Settings(asked) => window::manage::settings(app, asked).map(|said| line.print(&said)),
        cli::Asked::Layout(asked) => window::layout_from_command_line(app, from, asked).map(|said| line.print(&said)),
        cli::Asked::Focus(pane) => window::control::focus(&from, pane.as_deref()),
        cli::Asked::Reconnect { pane, stop } => window::control::reconnect(&from, pane.as_deref(), stop),
        cli::Asked::Output(pane) => window::control::output(&from, pane.as_deref()).map(|said| line.print(&said)),
        cli::Asked::Close { pane, yes, whole, within_ms } => {
            window::control::close(&from, pane.as_deref(), yes, whole, within(within_ms), answer_asked(line))
        }
        cli::Asked::CloseOpened { opener, all, yes, within_ms } => {
            let closing = window::control::Closing { all, yes, within: within(within_ms) };
            window::control::close_opened(&from, opener.as_deref(), closing, answer_asked(line))
                .map(|said| line.print(&said))
        }
        cli::Asked::Actions { json, all } => {
            line.print(&window::control::actions(json, all, stdout));
            Ok(())
        }
        cli::Asked::Run { action, n, pane, yes, within_ms } => {
            window::control::run(&action, n, pane.as_deref(), yes, within(within_ms), answer_asked(line))
        }
        cli::Asked::RestartDaemon => {
            window::asking::on_behalf(false, within(None), answer_asked(line), || window::manage::restart_daemon(app))
        }
        cli::Asked::DebugInfo { json } => {
            let lines = window::debug_info();
            line.print(&if json { debug_info::json(&lines, stdout) } else { debug_info::text(&lines) });
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_printed_goes_in_pieces_that_make_it_whole() {
        let split = |text, most| pieces(text, most).collect::<Vec<_>>();
        assert_eq!(split("", 4), [""; 0]);
        assert_eq!(split("four", 4), ["four"]);
        assert_eq!(split("fives", 4), ["five", "s"]);
        // A character that wouldn't fit whole goes with the next.
        assert_eq!(split("abcé🙂d", 4), ["abc", "é", "🙂", "d"]);
    }

    #[test]
    fn a_program_elsewhere_is_told_of_its_own_panes_alone() {
        let pane = |number: u64, host: Option<&str>, tab: &str, left: Option<u64>| {
            serde_json::json!({
                "pane": number, "host": host, "tab_title": tab,
                "neighbors": { "left": left, "right": null },
            })
        };
        let tab = |title: &str, panes: &[u64], active: u64| serde_json::json!({ "title": title, "panes": panes, "active": active });
        let panes = vec![
            pane(1, None, "a plan here", None),
            pane(2, Some("devbox"), "a plan here", Some(1)),
            pane(3, Some("devbox"), "make", None),
            pane(4, Some("devbox"), "make", Some(3)),
            pane(5, None, "a tab here", None),
            pane(6, Some("other"), "another's", None),
        ];
        let tabs = vec![
            tab("a plan here", &[1, 2], 1),
            tab("make", &[3, 4], 4),
            tab("a tab here", &[5], 5),
            tab("x", &[6], 6),
        ];
        let (panes, tabs) = only(|pane| pane["host"] == "devbox", panes, tabs);
        let mut unnamed = pane(2, Some("devbox"), "", None);
        unnamed["tab_title"] = Value::Null;
        assert_eq!(panes, [unnamed, pane(3, Some("devbox"), "make", None), pane(4, Some("devbox"), "make", Some(3))]);
        let mut first = tab("", &[2], 0);
        (first["title"], first["active"]) = (Value::Null, Value::Null);
        assert_eq!(tabs, [first, tab("make", &[3, 4], 4)]);
    }
}
