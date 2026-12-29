//! The dialogs a command opens that wait for a person, as `insulr action
//! run quit` opens "Quit Insulr?": the `insulr` that asked hears that one
//! waits, and how the person answered, rather than returning as though it
//! were done. With `--yes` the dialog isn't shown, and yes is its answer.

use std::time::Duration;

use super::*;
use crate::i18n::Said;

/// What the `insulr` that waits on a command hears of the dialog it opened.
#[derive(Clone)]
pub enum Heard {
    /// It's done: it asked nothing, or the person said yes.
    Done,
    /// The person said no, as this says.
    Refused(String),
    /// Nobody answered in time. What the dialog says, as it still waits.
    Waiting(String),
    /// Programs asked to close their windows haven't in time: each pane
    /// that's still open, a line each.
    Open(String),
}

/// Tells the `insulr` that waits what it heard, which lets it go.
pub type Reply = Box<dyn FnOnce(Heard)>;

/// A command being answered, for the dialogs it opens.
struct Caller {
    /// Its `--yes`.
    yes: bool,
    /// How long a person has to answer.
    within: Duration,
    /// What it waits for now has been heard of.
    asked: Cell<bool>,
    /// A dialog it opened has been answered.
    answered: Cell<bool>,
    /// What it hears of what it waits for now, once its time is up.
    late: RefCell<Option<Box<dyn FnOnce() -> Heard>>>,
    /// Its time runs, from the first it waits for.
    timed: Cell<bool>,
    reply: RefCell<Option<Reply>>,
}

impl Caller {
    fn tell(&self, heard: Heard) {
        let reply = self.reply.borrow_mut().take();
        if let Some(reply) = reply {
            reply(heard);
        }
    }

    /// Has it wait until `tell`, or for as long as it waits for a person,
    /// when it hears what `late` says then.
    fn wait(self: &Rc<Self>, late: impl FnOnce() -> Heard + 'static) {
        self.asked.set(true);
        self.late.replace(Some(Box::new(late)));
        if !self.timed.replace(true) {
            let caller = self.clone();
            glib::timeout_add_local_once(self.within, move || {
                let late = caller.late.take();
                if let Some(late) = late {
                    caller.tell(late());
                }
            });
        }
    }
}

impl Drop for Caller {
    fn drop(&mut self) {
        self.tell(Heard::Done);
    }
}

/// A dialog `choose` showed, while it's up: what it asks about, what says
/// yes to it, the lines it lists, and the commands that wait on it.
struct Shown {
    dialog: glib::WeakRef<adw::AlertDialog>,
    callers: Callers,
    about: String,
    yes: String,
    detail: Vec<String>,
}

type Callers = Rc<RefCell<Vec<Rc<Caller>>>>;

/// On a dialog that closed with the window it was over, which is no answer
/// of a person's.
const UNANSWERED: Key<bool> = Key::new("insulr-unanswered");

/// What a dialog says in English, on it, for the command that opened it.
const ENGLISH: Key<English> = Key::new("insulr-english");

#[derive(Clone, Default)]
struct English {
    heading: String,
    body: String,
    /// What it can be answered, by name.
    answers: Vec<(String, String)>,
}

thread_local! {
    /// The command whose dialogs are heard of, while it runs, or all that
    /// waited on a dialog, while what its answer does runs.
    static CALLERS: RefCell<Vec<Rc<Caller>>> = const { RefCell::new(Vec::new()) };
    static SHOWN: RefCell<Vec<Shown>> = const { RefCell::new(Vec::new()) };
}

fn callers() -> Vec<Rc<Caller>> {
    CALLERS.with(|callers| callers.borrow().clone())
}

fn run_for<T>(callers: Vec<Rc<Caller>>, run: impl FnOnce() -> T) -> T {
    let outer = CALLERS.replace(callers);
    let done = run();
    CALLERS.set(outer);
    done
}

/// Whether a command is among `callers` that no person has answered.
fn unattended(callers: &[Rc<Caller>]) -> bool {
    callers.iter().any(|caller| !caller.answered.get())
}

/// Runs `run` for a command that waits on what it does, and that hears
/// through `reply` of a dialog it opens. With `yes`, `choose` answers the
/// dialog yes. Otherwise the command waits up to `within` for a person's
/// answer. A dialog `choose` didn't present, such as a form to fill in, is
/// waited on until it closes.
pub fn on_behalf<T>(yes: bool, within: Duration, reply: Reply, run: impl FnOnce() -> T) -> T {
    let caller = Rc::new(Caller {
        yes,
        within,
        asked: Cell::new(false),
        answered: Cell::new(false),
        late: RefCell::default(),
        timed: Cell::new(false),
        reply: RefCell::new(Some(reply)),
    });
    let before = dialogs_up();
    let done = run_for(vec![caller.clone()], run);
    if !caller.asked.get()
        && let Some(dialog) = dialogs_up().into_iter().find(|dialog| !before.contains(dialog))
    {
        wait_until_closed(&dialog, caller);
    }
    done
}

/// The command being answered, kept by what shows its dialog only once
/// something it waits for has come, as pasting waits for the clipboard.
/// The command hears of that dialog as of one shown at once, and that
/// it's done once nothing keeps it and no dialog waits.
#[derive(Clone)]
pub struct Later(Vec<Rc<Caller>>);

/// The command being answered, kept for a dialog shown later.
pub fn later() -> Later {
    Later(callers())
}

impl Later {
    /// Runs `run` as for the command kept, whose dialogs it hears of.
    pub fn run<T>(self, run: impl FnOnce() -> T) -> T {
        run_for(self.0, run)
    }

    /// Has the command kept wait until `tell`, or for as long as it waits
    /// for a person, when it hears what `open` says then.
    pub fn waits(&self, open: impl Fn() -> String + Clone + 'static) {
        for caller in &self.0 {
            let open = open.clone();
            caller.wait(move || Heard::Open(open()));
        }
    }

    /// Tells the command kept, if one is, what it waited for.
    pub fn tell(&self, heard: Heard) {
        self.0.iter().for_each(|caller| caller.tell(heard.clone()));
    }

    /// Whether a command is kept, which no person at a window may have run,
    /// nor answered a dialog of.
    pub fn commanded(&self) -> bool {
        unattended(&self.0)
    }
}

/// Has the command being answered, if one is, wait until `dialog`, one to
/// fill in that was shown later than `on_behalf` looks, closes.
pub fn waits_on(dialog: &impl IsA<adw::Dialog>) {
    for caller in callers().into_iter().filter(|caller| !caller.asked.get()) {
        wait_until_closed(dialog.upcast_ref(), caller);
    }
}

/// The dialogs up in every window, those of the tabs in windows of their
/// own too, but for peeks and previews, which show panes and ask nothing.
fn dialogs_up() -> Vec<adw::Dialog> {
    let up = Shared::get().windows().into_iter().flat_map(|app| app.dialogs_up());
    up.filter(|dialog| !peek::is_over(dialog)).collect()
}

/// Whether what runs now does so for a command with `--yes`.
pub fn told_yes() -> bool {
    callers().iter().any(|caller| caller.yes)
}

/// Whether what runs now does so for a command, which no person at a
/// window may have run, nor answered a dialog of.
pub fn commanded() -> bool {
    unattended(&callers())
}

/// Has the command `caller` wait until `dialog` closes, or for as long as
/// it waits for a person.
fn wait_until_closed(dialog: &adw::Dialog, caller: Rc<Caller>) {
    let said = said_by(dialog, &[]);
    caller.wait(move || Heard::Waiting(said));
    dialog.connect_closed(move |_| caller.tell(Heard::Done));
}

/// A dialog that asks a person `heading`, with `body` under it, and what it
/// can be answered, each by its name. A command that opens it hears what it
/// says in English.
pub fn alert(heading: Said, body: Said, answers: &[(&str, Said)]) -> adw::AlertDialog {
    let dialog = adw::AlertDialog::new(Some(&heading.shown), Some(body.shown.as_str()).filter(|body| !body.is_empty()));
    for (name, answer) in answers {
        dialog.add_response(name, &answer.shown);
    }
    let answers = answers.iter().map(|(name, answer)| (name.to_string(), answer.english.clone())).collect();
    in_english(&dialog, English { heading: heading.english, body: body.english, answers });
    dialog
}

/// Has `dialog`, which `alert` made, say `body` in place of what it said.
pub fn say(dialog: &adw::AlertDialog, body: Said) {
    dialog.set_body(&body.shown);
    in_english(dialog, English { body: body.english, ..english(dialog.upcast_ref()) });
}

/// Titles `dialog`. A command that opens it hears of it by its title in
/// English.
pub fn titled(dialog: &impl IsA<adw::Dialog>, title: Said) {
    dialog.as_ref().set_title(&title.shown);
    in_english(dialog, English { heading: title.english, ..English::default() });
}

fn in_english(dialog: &impl IsA<adw::Dialog>, english: English) {
    ENGLISH.set(dialog.upcast_ref::<adw::Dialog>(), english);
}

/// Presents `dialog`, which asks a person about `about`, over `parent`,
/// and gives `done` the response. A command waiting on what opened it
/// hears of it (see `on_behalf`): with `--yes` it isn't presented, and
/// `done` has `yes` at once. Otherwise the command waits for the person's
/// answer, and for what `done` waits for in turn. `detail` is what the dialog lists, a line each, for the command
/// to print. While it's up, `again` with the same `about` finds it.
pub fn choose(
    dialog: &adw::AlertDialog,
    parent: &impl IsA<gtk::Widget>,
    about: &str,
    yes: &str,
    detail: Vec<String>,
    done: impl FnOnce(String) + 'static,
) {
    let callers = callers();
    callers.iter().for_each(|caller| caller.asked.set(true));
    if callers.iter().any(|caller| caller.yes) {
        done(yes.to_string());
        return;
    }
    callers.iter().for_each(|caller| hear(dialog, caller, &detail));
    let callers: Callers = Rc::new(RefCell::new(callers));
    SHOWN.with(|shown| {
        let mut shown = shown.borrow_mut();
        shown.retain(|shown| shown.dialog.upgrade().is_some());
        shown.push(Shown {
            dialog: dialog.downgrade(),
            callers: callers.clone(),
            about: about.to_string(),
            yes: yes.to_string(),
            detail,
        });
    });
    let shown = dialog.downgrade();
    crate::dialogs::choose(dialog, Some(parent), move |response| {
        let answered = shown.upgrade();
        SHOWN.with(|up| {
            up.borrow_mut().retain(|up| up.dialog.upgrade().is_some_and(|up| Some(&up) != answered.as_ref()))
        });
        let callers = callers.take();
        match answered.filter(|dialog| response == dialog.close_response()) {
            Some(dialog) => {
                let said = refused(&dialog, &response);
                callers.iter().for_each(|caller| caller.tell(Heard::Refused(said.clone())));
                done(response);
            }
            None => go_on(callers, || done(response)),
        }
    });
}

/// Runs `done`, what a dialog's yes does, for the `waited` on it: they hear
/// of what it waits for in turn, or that it's done.
fn go_on(waited: Vec<Rc<Caller>>, done: impl FnOnce()) {
    for caller in &waited {
        caller.asked.set(false);
        caller.answered.set(true);
    }
    // And for the command whose `--yes` says it, if one does.
    let all = waited.iter().cloned().chain(callers()).collect();
    run_for(all, done);
    for caller in waited.iter().filter(|caller| !caller.asked.get()) {
        caller.tell(Heard::Done);
    }
}

/// For what asks about `about` again while `choose` shows the dialog that
/// asks it: a command with `--yes` answers it yes, and one without waits
/// on it as on a new one. A person who asks again sees the window it's
/// over. Whether it was up.
pub fn again(about: &str) -> bool {
    let up = SHOWN.with(|shown| {
        shown.borrow().iter().find_map(|shown| {
            let dialog = shown.dialog.upgrade().filter(|_| shown.about == about)?;
            Some((dialog, shown.callers.clone(), shown.yes.clone(), shown.detail.clone()))
        })
    });
    let Some((dialog, waiting, yes, detail)) = up else { return false };
    let callers = callers();
    callers.iter().for_each(|caller| caller.asked.set(true));
    if callers.iter().any(|caller| caller.yes) {
        let label = dialog.response_label(&yes);
        if let Some(button) = button_labeled(dialog.upcast_ref(), &label) {
            button.emit_clicked();
        }
    } else if !callers.is_empty() {
        callers.iter().for_each(|caller| hear(&dialog, caller, &detail));
        waiting.borrow_mut().extend(callers);
    } else if let Some(window) = dialog.root().and_downcast::<gtk::Window>().filter(|window| !window.is_active()) {
        window.present();
    }
    true
}

/// Whether a dialog that asks about `about` is up.
pub fn is_up(about: &str) -> bool {
    SHOWN.with(|shown| shown.borrow().iter().any(|shown| shown.about == about && shown.dialog.upgrade().is_some()))
}

/// Closes the dialog that asks about `about`, if one is up, before anyone
/// has answered it, as what it asks about ends by itself.
pub fn withdraw(about: &str) {
    let asked = SHOWN.with(|shown| shown.borrow_mut().extract_if(.., |shown| shown.about == about).collect::<Vec<_>>());
    for dialog in asked.into_iter().filter_map(|shown| shown.dialog.upgrade()) {
        close_unanswered(dialog.upcast_ref());
    }
}

/// Closes `dialog` before anyone has answered it, as the window it's over
/// goes. What asked has the answer that closing it gives.
pub fn close_unanswered(dialog: &adw::Dialog) {
    UNANSWERED.set(dialog, true);
    dialog.force_close();
}

/// What a command hears of `response` to `dialog`, which is no.
pub fn refused(dialog: &adw::AlertDialog, response: &str) -> String {
    let English { heading, answers, .. } = english(dialog.upcast_ref());
    match UNANSWERED.is_set(dialog) {
        true => format!("the dialog {heading} closed before anyone answered"),
        false => {
            let answer = answers.into_iter().find(|(name, _)| name == response).map(|(_, answer)| answer);
            let answer = answer.unwrap_or_else(|| dialog.response_label(response).to_string());
            format!("the person answered {answer} to {heading}")
        }
    }
}

/// Has the command `caller`, which `choose` tells how `dialog` is answered,
/// hear that it still waits once its time is up. Closing the dialog is no,
/// and all its other answers are yes.
fn hear(dialog: &adw::AlertDialog, caller: &Rc<Caller>, detail: &[String]) {
    let said = said_by(dialog.upcast_ref(), detail);
    caller.wait(move || Heard::Waiting(said));
}

/// Whether `dialog` closed before anyone answered it.
pub fn unanswered(dialog: &adw::AlertDialog) -> bool {
    UNANSWERED.is_set(dialog)
}

/// What `dialog` says in English, or as it shows it when nothing gave that.
fn english(dialog: &adw::Dialog) -> English {
    ENGLISH.get(dialog).unwrap_or_else(|| match dialog.downcast_ref::<adw::AlertDialog>() {
        Some(alert) => English {
            heading: alert.heading().unwrap_or_default().to_string(),
            body: alert.body().to_string(),
            answers: Vec::new(),
        },
        None => English { heading: dialog.title().to_string(), ..English::default() },
    })
}

/// What `dialog` says: its heading, its body, and `detail` under them.
pub(super) fn said_by(dialog: &adw::Dialog, detail: &[String]) -> String {
    let English { heading: mut said, body, .. } = english(dialog);
    if !body.is_empty() {
        said.push('\n');
        said.push_str(&body);
    }
    for line in detail {
        said.push_str("\n  ");
        said.push_str(line);
    }
    said
}
