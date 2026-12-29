//! Which panes agents may use, and asking the person to let them. Browser
//! panes are signed in as the person, and application panes show their
//! programs, so agents need the person's leave for those: pane by pane,
//! with Let Agents Use This Pane in the pane's menu, or for every one of a
//! profile's, in its Preferences. Only a person gives it: `insulr
//! preferences` can't change those preferences, and `insulr pane
//! request-access` asks the person in the pane's window, with a prompt no
//! command answers. Other kinds of pane show what `insulr terminal read`
//! and the files they show give agents anyway.

use std::time::Duration;

use super::asking::{self, Heard};
use super::*;
use crate::events;
use crate::i18n::said;

/// The preferences only a person changes, in Preferences, and the tab of a
/// profile's Preferences they're on: `insulr preferences set` and `reset`
/// refuse them.
const PERSON_ONLY: [(&str, &str); 2] = [("agents_use_browser_panes", "Browsers"), ("agents_use_app_panes", "Apps")];

/// An error unless `verb` reads a preference, or changes one a command may
/// change.
pub(super) fn refuse_person_only(verb: &cli::SettingsVerb) -> Result<(), String> {
    let (cli::SettingsVerb::Set(key, _) | cli::SettingsVerb::Reset(key)) = verb else { return Ok(()) };
    let top = key.split('.').next().unwrap_or_default();
    match PERSON_ONLY.iter().find(|(only, _)| *only == top) {
        Some((_, page)) => Err(format!(
            "{top} is a person's to change: they change it in Preferences, on the {page} page of a profile's, as only \
             they can let agents use those panes"
        )),
        None => Ok(()),
    }
}

/// Whether agents need the person's leave to use the pane at `leaf`: it's
/// a browser or an application pane.
pub fn needs_leave(leaf: &gtk::Widget) -> bool {
    matches!(panes::kind_of(leaf), Some(Kind::Browser | Kind::App))
}

/// Whether the browser or application pane at `leaf` lets agents use it,
/// as the person let them there or in every such pane of its profile.
pub fn lets_agents(leaf: &gtk::Widget) -> bool {
    browser::lets_agents(leaf) || app::lets_agents(leaf)
}

/// Whether agents may see what the pane at `leaf` shows: one that needs no
/// leave, or one that lets them.
pub fn agents_may_see(leaf: &gtk::Widget) -> bool {
    !needs_leave(leaf) || lets_agents(leaf)
}

/// Every pane of `app`: those of its tabs, and the panes of its peeks,
/// in no tab.
pub(super) fn every_pane(app: &App) -> Vec<gtk::Widget> {
    let views = app.views.borrow();
    views
        .values()
        .flat_map(|v| (0..v.tabs.n_pages()).flat_map(|i| panes::every(&v.tabs.nth_page(i).child())))
        .chain(app.peek_panes())
        .collect()
}

/// The pane `from` names, the one a command ran in, and the panes of its
/// workspace, or of its Host view, in `app`'s window: what a command an
/// agent runs there may look at. `what` names the command, for the error
/// when it's run anywhere else.
pub(super) fn workspace_of(from: &From, what: &str) -> Result<(Rc<App>, gtk::Widget, Vec<gtk::Widget>), String> {
    let (app, caller) = opening::pane_from(from)
        .ok_or_else(|| format!("{what} works from a terminal of Insulr's, on its workspace's panes"))?;
    let view = panes::view_of(&caller).ok_or("that pane has gone")?;
    let leaves = every_pane(&app).into_iter().filter(|leaf| panes::view_of(leaf).as_deref() == Some(&view)).collect();
    Ok((app, caller, leaves))
}

/// The pane of `leaves` that `target` names, by its number or the id of
/// the terminal it shows.
pub(super) fn named(leaves: &[gtk::Widget], target: &str) -> Result<gtk::Widget, String> {
    let number = target.parse::<u64>().ok();
    leaves
        .iter()
        .find(|leaf| events::terminal_of(leaf).as_deref() == Some(target))
        .or_else(|| leaves.iter().find(|leaf| number.is_some() && panes::id(leaf) == number))
        .cloned()
        .ok_or_else(|| format!("there's no pane {target} in this workspace; insulr pane list shows them"))
}

/// The number of the pane at `leaf`, as `--pane` takes it.
pub(super) fn number(leaf: &gtk::Widget) -> String {
    panes::id(leaf).map_or_else(|| "?".into(), |n| n.to_string())
}

/// Shows again which panes let agents in, in every window, as a profile's
/// Preferences have changed whether agents may use every browser or
/// application pane. A prompt waiting for a pane that now lets them is
/// answered.
pub fn refresh() {
    for app in Shared::get().windows() {
        for leaf in every_pane(&app) {
            browser::show_agents(&leaf);
            app::show_agents(&leaf);
            if lets_agents(&leaf) {
                let_in(&leaf);
            }
        }
    }
}

/// Opens Preferences on tab `page` of the profile of the pane `widget` is
/// in.
pub fn show_preferences(widget: &gtk::Widget, page: &str) {
    let Some(leaf) = panes::leaf_of(widget) else { return };
    let Some(app) = Shared::get().windows().into_iter().find(|app| every_pane(app).contains(&leaf)) else { return };
    let profile = panes::view_of(&leaf).and_then(|view| app.view_profile(&view));
    dialogs::preferences_of(&app, profile.as_deref(), Some(page));
}

type Waiter = Rc<RefCell<Option<Box<dyn FnOnce(Heard)>>>>;

/// A prompt asking the person to let agents use a pane, and the commands
/// waiting for their answer.
struct Prompt {
    dialog: adw::AlertDialog,
    waiting: Vec<Waiter>,
}

thread_local! {
    /// The prompts up, by the number of the pane they ask about.
    static PROMPTS: RefCell<HashMap<u64, Prompt>> = RefCell::default();
}

/// Tells each command waiting for the prompt about pane `id` what
/// `heard` says, and takes the prompt down.
fn settle(id: u64, heard: impl Fn() -> Heard) {
    let Some(prompt) = PROMPTS.with(|prompts| prompts.borrow_mut().remove(&id)) else { return };
    for waiter in prompt.waiting {
        if let Some(answered) = waiter.borrow_mut().take() {
            answered(heard());
        }
    }
    prompt.dialog.force_close();
}

/// As the person has let agents use the pane at `leaf`, from its menu: a
/// prompt asking for it is answered.
pub fn let_in(leaf: &gtk::Widget) {
    if let Some(id) = panes::id(leaf) {
        settle(id, || Heard::Done);
    }
}

/// `insulr pane request-access`: asks the person to let agents use the
/// browser or application pane `target` names, or else of those that don't
/// let them in yet, the one in the caller's tab, or the workspace's only
/// one, and has `answered` hear once they do or say no, or once `within`
/// has passed, that the prompt still waits. A pane that lets agents in already is answered at once,
/// as is a workspace whose every such pane does, and a second request for
/// a pane joins the prompt up for it.
pub fn request(
    from: &From,
    target: Option<&str>,
    within: Duration,
    answered: impl FnOnce(Heard) + 'static,
) -> Result<(), String> {
    let (_, caller, leaves) = workspace_of(from, "insulr pane request-access")?;
    let leaf = match target {
        Some(target) => named(&leaves, target)?,
        // Of those that don't let agents in yet.
        None => {
            let own = panes::root_of(&caller);
            let all: Vec<gtk::Widget> =
                leaves.iter().filter(|leaf| needs_leave(leaf) && !lets_agents(leaf)).cloned().collect();
            let here: Vec<gtk::Widget> =
                all.iter().filter(|leaf| own.is_some() && panes::root_of(leaf) == own).cloned().collect();
            match (here.as_slice(), all.as_slice()) {
                ([leaf], _) | ([], [leaf]) => leaf.clone(),
                (_, []) if leaves.iter().any(needs_leave) => {
                    answered(Heard::Done);
                    return Ok(());
                }
                (_, []) => return Err("there's no browser or application pane in this workspace".into()),
                ([], several) | (several, _) => {
                    let mut numbers: Vec<u64> = several.iter().filter_map(panes::id).collect();
                    numbers.sort_unstable();
                    let numbers: Vec<String> = numbers.iter().map(u64::to_string).collect();
                    return Err(format!(
                        "panes {} are browser or application panes that don't let agents in; pick one with --pane",
                        numbers.join(", ")
                    ));
                }
            }
        }
    };
    let n = number(&leaf);
    if !needs_leave(&leaf) {
        let kind = panes::kind_of(&leaf).map_or("", Kind::name);
        return Err(format!("pane {n} is a {kind} pane, which agents can use without asking"));
    }
    if lets_agents(&leaf) {
        answered(Heard::Done);
        return Ok(());
    }
    let id = panes::id(&leaf).ok_or("that pane has gone")?;
    let waiter: Waiter = Rc::new(RefCell::new(Some(Box::new(answered))));
    let joined = PROMPTS.with(|prompts| match prompts.borrow_mut().get_mut(&id) {
        Some(prompt) => {
            prompt.waiting.push(waiter.clone());
            Some(asking::said_by(prompt.dialog.upcast_ref(), &[]))
        }
        None => None,
    });
    let said = match joined {
        Some(said) => said,
        None => ask(&leaf, &caller, id, waiter.clone())?,
    };
    let unanswered = move || {
        if let Some(answered) = waiter.borrow_mut().take() {
            answered(Heard::Waiting(said));
        }
    };
    match within.is_zero() {
        true => unanswered(),
        false => {
            glib::timeout_add_local_once(within, unanswered);
        }
    }
    Ok(())
}

/// Puts up the prompt asking the person to let agents use pane `id`, at
/// `leaf`, for the terminal at `caller`, in the pane's window, with
/// `waiter` the first to wait for it: what it says.
fn ask(leaf: &gtk::Widget, caller: &gtk::Widget, id: u64, waiter: Waiter) -> Result<String, String> {
    let window = leaf.root().and_downcast::<gtk::Window>().ok_or("that pane isn't in a window")?;
    let (number, title) = (number(caller), panes::title(caller));
    let pane = match panes::title(leaf) {
        title if title.shown.is_empty() => id.to_string().into(),
        // Translators: A pane's number and title, after the word pane.
        title => said!("{number}, “{title}”", number = id, title),
    };
    let pane = match panes::root_of(leaf).and_then(|root| page_of_root(&root)) {
        // Translators: {pane} is a pane's number and title, after the word pane.
        Some((_, page)) => said!("{pane}, in tab “{tab}”", pane, tab = tabtitle::of(&page)),
        None => pane,
    };
    let named = !title.shown.is_empty();
    let body = match (panes::kind_of(leaf), browser::is_pane(leaf), named) {
        (_, true, false) => said!(
            // Translators: {terminal} is a pane's number, and {pane} a pane's
            // number and title. Let Agents Use This Pane is an item of the
            // pane's menu.
            "The terminal in pane {terminal} asks to let agents read and use browser pane {pane}. It's signed in as \
             you. If you allow it, every agent in this workspace's terminals can use it until you turn off Let Agents \
             Use This Pane in its menu.",
            terminal = number,
            pane
        ),
        (_, true, true) => said!(
            // Translators: {number} and {title} are a pane's, and {pane} is a
            // pane's number and title. Let Agents Use This Pane is an item of
            // the pane's menu.
            "The terminal in pane {number}, “{title}”, asks to let agents read and use browser pane {pane}. It's \
             signed in as you. If you allow it, every agent in this workspace's terminals can use it until you turn \
             off Let Agents Use This Pane in its menu.",
            number,
            title,
            pane
        ),
        (Some(Kind::Browser), false, false) => said!(
            // Translators: {terminal} is a pane's number, and {pane} a pane's
            // number and title. Let Agents Use This Pane is an item of the
            // pane's menu.
            "The terminal in pane {terminal} asks to let agents take screenshots of browser pane {pane}. If you allow \
             it, every agent in this workspace's terminals can until you turn off Let Agents Use This Pane in its \
             menu.",
            terminal = number,
            pane
        ),
        (Some(Kind::Browser), false, true) => said!(
            // Translators: {number} and {title} are a pane's, and {pane} is a
            // pane's number and title. Let Agents Use This Pane is an item of
            // the pane's menu.
            "The terminal in pane {number}, “{title}”, asks to let agents take screenshots of browser pane {pane}. If \
             you allow it, every agent in this workspace's terminals can until you turn off Let Agents Use This Pane \
             in its menu.",
            number,
            title,
            pane
        ),
        (_, false, false) => said!(
            // Translators: {terminal} is a pane's number, and {pane} a pane's
            // number and title. Let Agents Use This Pane is an item of the
            // pane's menu.
            "The terminal in pane {terminal} asks to let agents take screenshots of application pane {pane}. If you \
             allow it, every agent in this workspace's terminals can until you turn off Let Agents Use This Pane in \
             its menu.",
            terminal = number,
            pane
        ),
        (_, false, true) => said!(
            // Translators: {number} and {title} are a pane's, and {pane} is a
            // pane's number and title. Let Agents Use This Pane is an item of
            // the pane's menu.
            "The terminal in pane {number}, “{title}”, asks to let agents take screenshots of application pane \
             {pane}. If you allow it, every agent in this workspace's terminals can until you turn off Let Agents Use \
             This Pane in its menu.",
            number,
            title,
            pane
        ),
    };
    let heading = said!("Let Agents Use Pane {number}?", number = id);
    let unanswered = format!("nobody answered {}", heading.english);
    let dialog = asking::alert(heading, body, &[("deny", said!("Deny")), ("allow", said!("Allow"))]);
    dialog.set_default_response(Some("deny"));
    dialog.set_close_response("deny");
    PROMPTS.with(|prompts| prompts.borrow_mut().insert(id, Prompt { dialog: dialog.clone(), waiting: vec![waiter] }));
    // A pane that closes takes its prompt with it.
    leaf.connect_destroy(move |_| settle(id, || Heard::Refused(format!("pane {id} has closed"))));
    let weak = leaf.downgrade();
    let shown = dialog.downgrade();
    dialogs::choose(&dialog, Some(&window), move |response| {
        // Taken down by `settle`, or answered already.
        let Some(prompt) = PROMPTS.with(|prompts| prompts.borrow_mut().remove(&id)) else { return };
        let leaf = weak.upgrade();
        if let Some(leaf) = leaf.as_ref().filter(|_| response == "allow") {
            browser::let_agents_in(leaf);
            app::let_agents_in(leaf);
        }
        let refused = shown.upgrade().map_or(unanswered, |dialog| asking::refused(&dialog, &response));
        let heard = || match (&leaf, response.as_str()) {
            (None, _) => Heard::Refused(format!("pane {id} has closed")),
            (Some(_), "allow") => Heard::Done,
            (Some(_), _) => Heard::Refused(refused.clone()),
        };
        for waiter in prompt.waiting {
            if let Some(answered) = waiter.borrow_mut().take() {
                answered(heard());
            }
        }
    });
    Ok(asking::said_by(dialog.upcast_ref(), &[]))
}
