//! What AI agents running in terminals say they're doing (see
//! `insulr_core::agents`), as insulrd tells it: kept here for each
//! terminal, for the window to mark the panes that show them, their tabs
//! and workspaces, and to say on the desktop when one needs you.
//!
//! insulrd keeps the state and whether it has been seen, so every window
//! agrees. A thread follows its `terminal.state` events and hands each
//! change to the main loop.
//!
//! A terminal whose program reads a line without showing it, as a password
//! prompt does, needs you too, and its pane is marked as a blocked agent's
//! is, when that began out of sight. insulrd tells of it with
//! `terminal.hidden_input`, apart from the agent's state.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gtk::prelude::*;

use insulr_core::agents::{self, AgentState};
use insulr_core::api::{Client, Next, Request};
use insulr_core::events::{self, Follow};
use serde_json::Value;

use crate::daemon;
use crate::i18n::{self, Said, Text, gettext, pgettext_noop};
use crate::settings::AgentSettings;

/// The CSS class a pane has while its agent is in `state`.
pub fn class(state: &str) -> String {
    format!("agent-{state}")
}

/// The states whose colors a profile can choose.
const COLORED: [&str; 3] = [agents::BLOCKED, agents::ERROR, agents::DONE];

/// What insulrd says changed.
pub enum Change {
    /// What every terminal's agent is doing, and the terminals whose
    /// programs read a hidden line, with since when: on connecting, and
    /// after events were missed.
    All(Vec<(String, AgentState)>, Vec<(String, u64)>),
    /// Terminal `0`'s agent, or none.
    One(String, Option<AgentState>),
    /// Terminal `0`'s program reads a line without showing it, since `1`
    /// in seconds since 1970, or has stopped.
    Hidden(String, Option<u64>),
    /// Terminal `0` has ended.
    Ended(String),
}

/// A line a terminal's program reads without showing it.
#[derive(Debug, Clone, Copy)]
struct Hidden {
    /// Since when, in seconds since 1970.
    since: u64,
    /// It marks the pane: it began while the pane was out of sight.
    marks: bool,
}

thread_local! {
    static STATES: RefCell<HashMap<String, AgentState>> = RefCell::default();
    static HIDDEN: RefCell<HashMap<String, Hidden>> = RefCell::default();
    /// The terminals an agent has said something in, since Insulr started
    /// or the terminal did, until the terminal ends.
    static REPORTED: RefCell<HashSet<String>> = RefCell::default();
}

/// Whether an agent has said what it's doing in terminal `id`, now or
/// earlier: a program that has is an agent, whatever it's called.
pub fn has_reported(id: &str) -> bool {
    REPORTED.with_borrow(|reported| reported.contains(id))
}

/// What the agent in terminal `id` last said, if one says.
pub fn state_of(id: &str) -> Option<AgentState> {
    STATES.with_borrow(|states| states.get(id).cloned())
}

/// What a blocked state waits for, here, while a terminal's program reads
/// a line without showing it. No agent says it (see `agents::KINDS`).
pub const HIDDEN_INPUT: &str = "hidden-input";

/// The state that marks the pane of terminal `id` while its program reads
/// a line without showing it, when that began out of sight: it needs you,
/// as a blocked agent does.
fn hidden_state(id: &str) -> Option<AgentState> {
    let hidden = HIDDEN.with_borrow(|hidden| hidden.get(id).copied())?;
    hidden.marks.then(|| AgentState {
        state: agents::BLOCKED.into(),
        waiting_for: Some(HIDDEN_INPUT.into()),
        app: None,
        title: None,
        message: None,
        progress: None,
        since: hidden.since,
    })
}

/// Whether `state` is a hidden line's, not an agent's.
pub fn is_hidden_input(state: &AgentState) -> bool {
    state.waiting_for.as_deref() == Some(HIDDEN_INPUT)
}

/// Has the line terminal `id`'s program reads without showing it mark
/// nothing: it began in front of you.
pub fn hidden_seen(id: &str) {
    HIDDEN.with_borrow_mut(|hidden| {
        if let Some(hidden) = hidden.get_mut(id) {
            hidden.marks = false;
        }
    });
}

/// What marks a terminal's pane, as `look` says: what its agent said,
/// `agent`, or the hidden line its program reads, `hidden`, whichever
/// needs you more, and the agent's when both need you as much.
pub fn marked(agent: Option<AgentState>, hidden: Option<AgentState>, look: &AgentSettings) -> Option<AgentState> {
    match (agent, hidden.filter(|_| look.password_prompts)) {
        (Some(agent), Some(hidden)) if agents::rank(&agent.state) > agents::rank(agents::BLOCKED) => Some(hidden),
        (agent, hidden) => agent.or(hidden),
    }
}

/// `marked`, for terminal `id` now.
pub fn marked_now(id: &str, look: &AgentSettings) -> Option<AgentState> {
    marked(state_of(id), hidden_state(id), look)
}

/// What a terminal's pane showed before a change (see `take`).
pub struct Was {
    pub agent: Option<AgentState>,
    pub hidden: Option<AgentState>,
    /// Its program read a hidden line, marked or not.
    pub reading: bool,
}

impl Was {
    fn of(id: &str) -> Was {
        let reading = HIDDEN.with_borrow(|hidden| hidden.contains_key(id));
        Was { agent: state_of(id), hidden: hidden_state(id), reading }
    }
}

/// What the agent in the terminal the pane `leaf` shows last said.
pub fn of_pane(leaf: &gtk::Widget) -> Option<AgentState> {
    state_of(&crate::events::terminal_of(leaf)?)
}

/// What the preferences of the profile `widget` is in say to show of
/// agents.
pub fn look_of(widget: &gtk::Widget) -> AgentSettings {
    crate::window::settings_of(widget).map(|settings| settings.borrow().agents.clone()).unwrap_or_default()
}

/// What the pane `leaf` shows of its agent, or of a hidden line its
/// program reads (see `marked`), as its profile's preferences say: nothing
/// while that's off, and a state they don't mark as idle.
pub fn shown_of(leaf: &gtk::Widget) -> Option<AgentState> {
    let look = look_of(leaf);
    shown(marked_now(&crate::events::terminal_of(leaf)?, &look)?, &look)
}

/// `state` as `look` shows it.
pub fn shown(mut state: AgentState, look: &AgentSettings) -> Option<AgentState> {
    if !look.enabled {
        return None;
    }
    if !look.marks(&state.state) {
        state.state = agents::IDLE.into();
    }
    Some(state)
}

/// What an agent in `state` said, where `look` shows it: while it needs
/// you, and as it works too when `look` says so.
pub fn said(state: &AgentState, look: &AgentSettings) -> Option<String> {
    let needs_you = matches!(state.state.as_str(), agents::BLOCKED | agents::ERROR | agents::DONE);
    let working = look.said_while_working && state.state == agents::WORKING;
    state.message.clone().filter(|_| needs_you || working)
}

/// `state` in a word or two, as a title says it.
pub fn words(state: &str) -> Text {
    match state {
        agents::BLOCKED => pgettext_noop("an agent", "needs you"),
        agents::ERROR => pgettext_noop("an agent", "failed"),
        agents::DONE => pgettext_noop("an agent", "done"),
        agents::WORKING => pgettext_noop("an agent", "working"),
        _ => pgettext_noop("an agent", "idle"),
    }
}

/// What `${agent_state}` and `${agent_said}` stand for in the name of the
/// pane `leaf`, or of a tab whose active pane it is: what its agent is
/// doing, and what it said. Empty while none says.
pub fn variable(leaf: &gtk::Widget, var: &str) -> Option<Said> {
    let state = || shown_of(leaf);
    match var {
        "agent_state" => Some(state().map(|state| words(&state.state).said()).unwrap_or_default()),
        "agent_said" => Some(state().and_then(|state| state.message).unwrap_or_default().into()),
        _ => None,
    }
}

/// The colors `look` gives the marks, for the windows with CSS class
/// `class`: those it chose, the default for the rest.
pub fn colors_css(look: &AgentSettings, class: &str) -> String {
    let chosen: Vec<String> =
        COLORED.iter().filter_map(|state| Some(color_vars(&format!("agent-{state}"), look.color(state)?))).collect();
    if chosen.is_empty() { String::new() } else { format!("window.{class} {{ {} }}\n", chosen.join(" ")) }
}

/// The CSS custom properties that give marks the color `color` chosen
/// as `--{name}` and `--{name}-plate`, and the queue's badge the same as its
/// fill, `--{name}-fill`, with text that reads on it, `--{name}-ink`.
pub fn color_vars(name: &str, color: &str) -> String {
    let ink = gtk::gdk::RGBA::parse(color).map_or("#ffffff", crate::profiles::text_on);
    format!("--{name}: {color}; --{name}-plate: {color}; --{name}-fill: {color}; --{name}-ink: {ink};")
}

/// Takes in `change`. Says, for each terminal it's about, what its pane
/// showed before.
pub fn take(change: Change) -> Vec<(String, Was)> {
    match change {
        Change::All(all, reading) => {
            let mut ids: Vec<String> = STATES.with_borrow(|states| states.keys().cloned().collect());
            ids.extend(HIDDEN.with_borrow(|hidden| hidden.keys().cloned().collect::<Vec<_>>()));
            ids.extend(all.iter().map(|(id, _)| id.clone()).chain(reading.iter().map(|(id, _)| id.clone())));
            ids.sort();
            ids.dedup();
            let said = ids.into_iter().map(|id| (id.clone(), Was::of(&id))).collect();
            // Those of terminals another machine keeps aren't this insulrd's
            // to say.
            let far = |id: &String| crate::far::shown().is_none() && crate::far::terminal(id).is_some();
            let kept: Vec<(String, AgentState)> = STATES.with_borrow(|states| {
                states.iter().filter(|(id, _)| far(id)).map(|(i, s)| (i.clone(), s.clone())).collect()
            });
            REPORTED.with_borrow_mut(|reported| reported.extend(all.iter().map(|(id, _)| id.clone())));
            STATES.set(all.into_iter().chain(kept).collect());
            HIDDEN.with_borrow_mut(|hidden| {
                let before = std::mem::take(hidden);
                hidden.extend(before.iter().filter(|(id, _)| far(id)).map(|(id, h)| (id.clone(), *h)));
                for (id, since) in reading {
                    let kept = before.get(&id).copied().unwrap_or(Hidden { since, marks: true });
                    hidden.insert(id, kept);
                }
            });
            said
        }
        Change::One(id, state) => {
            let was = Was::of(&id);
            if state.is_some() {
                REPORTED.with_borrow_mut(|reported| reported.insert(id.clone()));
            }
            STATES.with_borrow_mut(|states| match state {
                Some(state) => states.insert(id.clone(), state),
                None => states.remove(&id),
            });
            vec![(id, was)]
        }
        Change::Hidden(id, since) => {
            let was = Was::of(&id);
            HIDDEN.with_borrow_mut(|hidden| match since {
                Some(since) => {
                    hidden.entry(id.clone()).or_insert(Hidden { since, marks: true });
                }
                None => {
                    hidden.remove(&id);
                }
            });
            vec![(id, was)]
        }
        Change::Ended(id) => {
            let was = Was::of(&id);
            STATES.with_borrow_mut(|states| states.remove(&id));
            HIDDEN.with_borrow_mut(|hidden| hidden.remove(&id));
            REPORTED.with_borrow_mut(|reported| reported.remove(&id));
            vec![(id, was)]
        }
    }
}

/// Where what the agents of far terminals say goes (see `follow_at`):
/// with what `follow` hears.
static FOLLOWED: std::sync::OnceLock<async_channel::Sender<Change>> = std::sync::OnceLock::new();

/// Follows insulrd's `terminal.state` and `terminal.hidden_input` events
/// on a thread of its own, starting afresh from what every terminal's
/// agent is doing whenever it connects or missed some.
pub fn follow() -> async_channel::Receiver<Change> {
    let (tx, rx) = async_channel::unbounded();
    let _ = FOLLOWED.set(tx.clone());
    std::thread::spawn(move || {
        loop {
            if follow_once(&tx, None).is_err() && tx.is_closed() {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    rx
}

/// Follows the same events of the insulrd of another machine, whose
/// socket here is `socket`, on a thread of its own until `stop`, handing
/// them to the main loop with those `follow` hears. Its terminals aren't
/// all of them, so what each one's agent is doing comes on its own.
pub fn follow_at(socket: std::path::PathBuf, stop: crate::far::Stop) {
    let Some(tx) = FOLLOWED.get().cloned() else { return };
    std::thread::spawn(move || {
        while !stop.is_set() && !tx.is_closed() {
            let _ = follow_once(&tx, Some((&socket, &stop)));
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

/// How long a far insulrd's events are waited for before `follow_at`
/// looks whether to stop.
const STOP_LOOKS: Duration = Duration::from_secs(1);

fn follow_once(
    tx: &async_channel::Sender<Change>,
    far: Option<(&std::path::Path, &crate::far::Stop)>,
) -> anyhow::Result<()> {
    let kinds =
        vec![events::TERMINAL_STATE.into(), events::TERMINAL_EXITED.into(), events::TERMINAL_HIDDEN_INPUT.into()];
    let connect = || match far {
        Some((socket, _)) => Client::connect_at(socket),
        None => Client::connect(),
    };
    let mut stream = connect()?.events(Follow { kinds, follow: true, ..Follow::default() })?;
    if far.is_some() {
        stream.wait_at_most(Some(STOP_LOOKS))?;
    }
    let all = || match far {
        Some((socket, _)) => each(Client::connect_at(socket)?),
        None => all(),
    };
    // Asked once following has started, so that nothing meanwhile is lost.
    for change in all()? {
        tx.send_blocking(change)?;
    }
    loop {
        if far.is_some_and(|(_, stop)| stop.is_set()) {
            return Ok(());
        }
        let event = match stream.wait()? {
            Next::Event(event) => event,
            Next::TimedOut => continue,
            Next::Closed => anyhow::bail!("insulrd went away"),
        };
        let terminal = event.terminal.clone().unwrap_or_default();
        let change = match event.kind.as_str() {
            events::MISSED => {
                for change in all()? {
                    tx.send_blocking(change)?;
                }
                continue;
            }
            events::TERMINAL_EXITED => Change::Ended(terminal),
            events::TERMINAL_STATE => {
                let state = serde_json::from_value::<AgentState>(Value::Object(event.fields.clone()))
                    .ok()
                    .filter(|state| state.state != "none");
                Change::One(terminal, state)
            }
            events::TERMINAL_HIDDEN_INPUT => {
                let since = events::seconds(&event.time).unwrap_or_else(crate::queue::now);
                let reading = event.fields.get("hidden_input").and_then(Value::as_bool).unwrap_or(false);
                Change::Hidden(terminal, reading.then_some(since))
            }
            _ => continue,
        };
        tx.send_blocking(change)?;
    }
}

/// What every terminal's agent is doing now, and which terminals'
/// programs read a hidden line.
fn all() -> anyhow::Result<Vec<Change>> {
    let terminals = Client::connect()?.terminals()?;
    let now = crate::queue::now();
    let hidden = terminals.iter().filter(|t| t.hidden_input).map(|t| (t.id.clone(), now)).collect();
    Ok(vec![Change::All(terminals.into_iter().filter_map(|t| Some((t.id, t.state?))).collect(), hidden)])
}

/// The same of the terminals of the insulrd `client` reaches, each by
/// itself.
fn each(mut client: Client) -> anyhow::Result<Vec<Change>> {
    let now = crate::queue::now();
    let mut changes = Vec::new();
    for terminal in client.terminals()? {
        changes.push(Change::Hidden(terminal.id.clone(), terminal.hidden_input.then_some(now)));
        changes.push(Change::One(terminal.id, terminal.state));
    }
    Ok(changes)
}

/// Tells insulrd that someone has seen terminal `id`: its agent, if done,
/// is idle from now. The insulrd of another machine, when it keeps it.
pub fn seen(id: String) {
    if let Some(far) = crate::far::terminal(&id).filter(|_| crate::far::shown().is_none()) {
        return far.seen();
    }
    gtk::glib::spawn_future_local(async move {
        let _ = daemon::call(Request::Seen { id }).await;
    });
}

/// Whether a person has seen the pane `leaf` now: it's shown in the
/// window in use.
pub fn in_sight(leaf: &gtk::Widget) -> bool {
    !crate::notify::out_of_sight(leaf)
}

/// Whether a person is at the pane `leaf` now: it's the pane in use in the
/// window in use, or in a preview or a peek over that window. A pane only in sight, beside
/// it, isn't: an agent done there stays in the queue until it's gone to.
pub fn attended(leaf: &gtk::Widget) -> bool {
    if crate::panes::previewed_in(leaf).is_some_and(|window| window.is_active()) {
        return true;
    }
    let window = leaf.root().and_downcast::<gtk::Window>();
    leaf.is_mapped() && leaf.has_css_class("active") && window.is_some_and(|window| window.is_active())
}

/// Tells insulrd the pane `leaf` was seen, when its agent was done or
/// failed and a person is at it, and takes it out of the queue when its
/// agent failed: someone has seen it.
pub fn seen_if_done(leaf: &gtk::Widget) {
    let Some(id) = crate::events::terminal_of(leaf).filter(|_| attended(leaf)) else { return };
    let Some(state) = state_of(&id) else { return };
    match state.state.as_str() {
        agents::DONE => seen(id),
        agents::ERROR => seen_failed(&id, &state),
        _ => return,
    }
    // What was said of it has been read too.
    crate::notify::withdraw(leaf);
}

/// Takes the pane showing terminal `id`, whose agent failed as `state`
/// says, out of the queue, and tells insulrd: someone has seen it. While
/// the agent runs, insulrd keeps the state, so its mark stays until the
/// agent says something else. Once it has gone, the mark goes with it.
pub fn seen_failed(id: &str, state: &AgentState) {
    if let Some(place) = crate::queue::agent_place(id, state) {
        crate::queue::put_aside(&place);
    }
    seen(id.to_string());
}

/// What a mark for `state` says when the pointer is on it.
pub fn describe(state: &AgentState) -> String {
    if is_hidden_input(state) {
        return gettext("A program asks for a password");
    }
    // Translators: In place of an agent's name in the texts that name it
    // {app}, such as "{app} is done".
    let app = state.app.as_deref().map(app_name).unwrap_or_else(|| gettext("The agent"));
    let what = match state.state.as_str() {
        agents::BLOCKED => match state.waiting_for.as_deref() {
            // Translators: {app} is an agent's name, such as Claude Code, or
            // "The agent".
            Some("permission") => gettext!("{app} needs your permission", app),
            // Translators: {app} is an agent's name, such as Claude Code, or
            // "The agent".
            Some("question") => gettext!("{app} has a question", app),
            // Translators: {app} is an agent's name, such as Claude Code, or
            // "The agent".
            Some("auth") => gettext!("{app} needs you to sign in", app),
            // Translators: {app} is an agent's name, such as Claude Code, or
            // "The agent".
            _ => gettext!("{app} needs you", app),
        },
        // Translators: {app} is an agent's name, such as Claude Code, or "The
        // agent".
        agents::ERROR => gettext!("{app} stopped with an error", app),
        // Translators: {app} is an agent's name, such as Claude Code, or "The
        // agent".
        agents::DONE => gettext!("{app} is done", app),
        // Translators: {app} is an agent's name, such as Claude Code, or "The
        // agent".
        agents::WORKING => gettext!("{app} is working", app),
        // Translators: {app} is an agent's name, such as Claude Code, or "The
        // agent".
        _ => gettext!("{app} is waiting", app),
    };
    match state.message.as_deref() {
        Some(message) => i18n::labeled(&what, message),
        None => what,
    }
}

/// An agent's name as a person reads it.
fn app_name(app: &str) -> String {
    match app {
        "claude-code" => "Claude Code".into(),
        "codex" => "Codex".into(),
        "copilot" | "copilot-cli" => "Copilot".into(),
        "opencode" => "OpenCode".into(),
        other => other.to_string(),
    }
}

/// `title` without the spinner agents put at its start while they work,
/// such as Claude Code's braille dots and ✳, so that rows showing it don't
/// flicker as it turns.
pub fn clean_title(title: &str) -> &str {
    let trimmed = title.trim_start();
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(c) if is_spinner(c) => chars.as_str().trim_start(),
        _ => title,
    }
}

fn is_spinner(c: char) -> bool {
    // Braille patterns, the stars and asterisks agents turn, and the dots
    // some use.
    matches!(
        c,
        '\u{2800}'
            ..='\u{28ff}'
                | '✳'
                | '✶'
                | '✻'
                | '✽'
                | '✢'
                | '✦'
                | '✧'
                | '⏺'
                | '◐'
                | '◓'
                | '◑'
                | '◒'
                | '·'
                | '•'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(state: &str) -> AgentState {
        AgentState {
            state: state.into(),
            waiting_for: None,
            app: None,
            title: None,
            message: None,
            progress: None,
            since: 0,
        }
    }

    #[test]
    fn spinners_come_off_titles() {
        assert_eq!(clean_title("⠂ Fix the build"), "Fix the build");
        assert_eq!(clean_title("✳ Claude Code"), "Claude Code");
        assert_eq!(clean_title("vim notes.md"), "vim notes.md");
        assert_eq!(clean_title("⠂"), "");
        // only at the start
        assert_eq!(clean_title("a ✳ b"), "a ✳ b");
    }

    #[test]
    fn changes_say_what_was() {
        assert!(
            take(Change::All(vec![("a1".into(), state("working"))], vec![]))
                .iter()
                .any(|(id, was)| id == "a1" && was.agent.is_none())
        );
        let said = take(Change::One("a1".into(), Some(state("blocked"))));
        assert_eq!(said[0].1.agent.as_ref().map(|s| s.state.as_str()), Some("working"));
        assert_eq!(state_of("a1").map(|s| s.state), Some("blocked".into()));
        // all again: one that's gone is said too
        let said = take(Change::All(vec![("a2".into(), state("done"))], vec![]));
        assert_eq!(said.len(), 2);
        assert!(state_of("a1").is_none());
        take(Change::One("a2".into(), None));
        assert!(state_of("a2").is_none());
    }

    #[test]
    fn a_hidden_line_marks_as_a_blocked_agent_does() {
        let look = AgentSettings::default();
        let said = take(Change::Hidden("h1".into(), Some(100)));
        assert!(!said[0].1.reading && said[0].1.hidden.is_none());
        let marked = marked_now("h1", &look).unwrap();
        assert_eq!((marked.state.as_str(), marked.since), (agents::BLOCKED, 100));
        assert!(is_hidden_input(&marked));
        assert_eq!(describe(&marked), "A program asks for a password");
        // the same line again keeps when it began
        take(Change::Hidden("h1".into(), Some(200)));
        assert_eq!(marked_now("h1", &look).map(|s| s.since), Some(100));
        // a working agent there needs you less, a blocked one as much
        take(Change::One("h1".into(), Some(state("working"))));
        assert!(marked_now("h1", &look).is_some_and(|s| is_hidden_input(&s)));
        take(Change::One("h1".into(), Some(state("blocked"))));
        assert!(marked_now("h1", &look).is_some_and(|s| !is_hidden_input(&s)));
        take(Change::One("h1".into(), None));
        // off in the preferences, it marks nothing
        let off = AgentSettings { password_prompts: false, ..AgentSettings::default() };
        assert!(marked_now("h1", &off).is_none());
        // reconnecting keeps what was seen of it
        hidden_seen("h1");
        assert!(marked_now("h1", &look).is_none());
        let said = take(Change::All(vec![], vec![("h1".into(), 300)]));
        assert!(said[0].1.reading && said[0].1.hidden.is_none());
        assert!(marked_now("h1", &look).is_none());
        // it ends, and the next begins out of sight
        take(Change::Hidden("h1".into(), None));
        take(Change::Hidden("h1".into(), Some(400)));
        assert_eq!(marked_now("h1", &look).map(|s| s.since), Some(400));
        take(Change::Ended("h1".into()));
        assert!(marked_now("h1", &look).is_none());
    }

    #[test]
    fn preferences_choose_what_shows() {
        let mut done = state("done");
        done.message = Some("All 42 tests pass".into());
        let look = AgentSettings::default();
        assert_eq!(shown(done.clone(), &look).map(|s| s.state), Some("done".into()));
        assert_eq!(said(&done, &look).as_deref(), Some("All 42 tests pass"));
        // a state it doesn't mark is idle, and says nothing
        let quiet = AgentSettings { done: false, ..AgentSettings::default() };
        let shown_done = shown(done.clone(), &quiet).unwrap();
        assert_eq!((shown_done.state.as_str(), said(&shown_done, &quiet)), ("idle", None));
        assert!(shown(done, &AgentSettings { enabled: false, ..AgentSettings::default() }).is_none());
        // what it's doing as it works, only when asked for
        let mut working = state("working");
        working.message = Some("Reading files".into());
        assert_eq!(said(&working, &look), None);
        let always = AgentSettings { said_while_working: true, ..AgentSettings::default() };
        assert_eq!(said(&working, &always).as_deref(), Some("Reading files"));
        // colors only where chosen
        assert_eq!(colors_css(&look, "w1"), "");
        let red = AgentSettings { error_color: "#ff0000".into(), ..AgentSettings::default() };
        assert_eq!(
            colors_css(&red, "w1"),
            "window.w1 { --agent-error: #ff0000; --agent-error-plate: #ff0000; --agent-error-fill: #ff0000; \
             --agent-error-ink: #ffffff; }\n"
        );
    }

    #[test]
    fn marks_say_what_the_agent_does() {
        let mut blocked = state("blocked");
        blocked.app = Some("claude-code".into());
        blocked.waiting_for = Some("permission".into());
        blocked.message = Some("Bash(rm -rf build)".into());
        assert_eq!(describe(&blocked), "Claude Code needs your permission: Bash(rm -rf build)");
        assert_eq!(describe(&state("done")), "The agent is done");
    }
}
