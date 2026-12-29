//! Tells insulrd of what happens in the app that only the app knows:
//! windows, panes and tabs opening, closing, being named, colored and
//! arranged, the pane in use, triggers matching and the notifications it
//! sends. insulrd numbers them and sends them on with
//! its own (see `insulr_core::events`), so `insulr event list` has one
//! stream.
//!
//! Telling never waits: events queue for a thread that hands them to
//! insulrd, and with no insulrd to take them they're dropped. One too old
//! to know a kind gets the others.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;
use insulr_core::api::{Client, Refused, Request, code};
use insulr_core::events::Told;
pub use insulr_core::events::{
    CONNECTION_BACK, CONNECTION_DROPPED, CONNECTION_STOPPED, NOTIFICATION_SENT, PANE_ATTENTION, PANE_CLOSED,
    PANE_COLORED, PANE_FOCUSED, PANE_OPENED, PANE_RENAMED, TAB_ARRANGED, TAB_CLOSED, TAB_COLORED, TAB_OPENED,
    TAB_RENAMED, TRIGGER_MATCHED, WINDOW_CHANGED, WINDOW_CLOSED, WINDOW_OPENED,
};
use serde_json::{Map, Value, json};

use crate::data::Key;
use crate::{browser, panes};

/// The most events that wait to be handed to insulrd, and that are handed
/// to it at once. What happens past the first is dropped.
const WAITING: usize = 1024;
const AT_ONCE: usize = 128;
/// How long insulrd gets to take them.
const TAKEN_WITHIN: Duration = Duration::from_secs(2);
/// How long an insulrd that didn't take them is left alone: one that
/// isn't there.
const LEFT_ALONE: Duration = Duration::from_secs(5);
/// How long what the windows show has to stay the same to be told of, so
/// that dragging a divider tells of where it ends up.
const SETTLES: Duration = Duration::from_millis(250);
/// What keeps changing is told of after this long anyway.
const SETTLES_WITHIN: Duration = Duration::from_secs(1);
/// The most events of a kind a pane tells of in a second: a trigger can
/// match as fast as a program writes.
const A_SECOND: u32 = 8;
/// The longest a line of text in an event is, in bytes.
const LONGEST_TEXT: usize = 2048;
/// On a pane: what its events say of it (see `About`).
const ABOUT: Key<Rc<RefCell<About>>> = Key::new("insulr-events-about");
/// On a tab's root: its number.
const TAB: Key<u64> = Key::new("insulr-events-tab");

enum Message {
    Told(Told),
    /// Answered once what was told before it has been handed over.
    Flush(mpsc::Sender<()>),
}

static TELLER: OnceLock<SyncSender<Message>> = OnceLock::new();

fn teller() -> &'static SyncSender<Message> {
    TELLER.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel(WAITING);
        std::thread::spawn(move || hand_over(receiver));
        sender
    })
}

/// Hands insulrd the events as they come, those waiting together.
fn hand_over(receiver: Receiver<Message>) {
    let mut client: Option<Client> = None;
    let mut alone_until: Option<Instant> = None;
    // The kinds the insulrd connected to doesn't know, being older.
    let mut unknown: HashSet<String> = HashSet::new();
    while let Ok(first) = receiver.recv() {
        let (mut events, mut flushes) = (Vec::new(), Vec::new());
        for message in std::iter::once(first).chain(receiver.try_iter()) {
            match message {
                Message::Told(told) => events.push(told),
                Message::Flush(done) => flushes.push(done),
            }
            if events.len() >= AT_ONCE {
                break;
            }
        }
        events.retain(|event| !unknown.contains(&event.kind));
        if !events.is_empty() && alone_until.is_none_or(|until| Instant::now() >= until) {
            // A connection insulrd closed, by restarting, is made again,
            // and the insulrd there may know more.
            let mut taken = emit(&mut client, &events, &mut unknown);
            if taken.is_none() {
                client = connect();
                unknown.clear();
                taken = emit(&mut client, &events, &mut unknown);
            }
            alone_until = taken.is_none().then(|| Instant::now() + LEFT_ALONE);
            if taken.is_none() {
                client = None;
            }
        }
        for done in flushes {
            let _ = done.send(());
        }
    }
}

/// Hands `events` to insulrd over `client`. An insulrd that refuses them
/// all for a kind it doesn't know is handed each on its own, and the kinds
/// it refuses go in `unknown`. `None` when it can't be reached.
fn emit(client: &mut Option<Client>, events: &[Told], unknown: &mut HashSet<String>) -> Option<()> {
    let client = client.as_mut()?;
    let call = |client: &mut Client, events: Vec<Told>| -> Option<bool> {
        match client.call(&Request::Emit { events }) {
            Ok(_) => Some(true),
            Err(e) if Refused::code_of(&e) == Some(code::BAD_REQUEST) => Some(false),
            Err(_) => None,
        }
    };
    if call(client, events.to_vec())? {
        return Some(());
    }
    for event in events {
        if !unknown.contains(&event.kind) && !call(client, vec![event.clone()])? {
            unknown.insert(event.kind.clone());
        }
    }
    Some(())
}

fn connect() -> Option<Client> {
    let client = Client::connect().ok()?;
    client.set_timeout(TAKEN_WITHIN).ok()?;
    Some(client)
}

/// Tells of an event of `kind`, with the `fields` of a JSON object.
fn tell(kind: &str, terminal: Option<String>, workspace: Option<String>, fields: Value) {
    let fields = match fields {
        Value::Object(fields) => fields,
        _ => Map::new(),
    };
    let _ = teller().try_send(Message::Told(Told { kind: kind.to_string(), terminal, workspace, fields }));
}

/// Waits for what was told so far to reach insulrd, at most `within`: as
/// Insulr closes, which is when its panes say they closed.
pub fn flush(within: Duration) {
    let Some(teller) = TELLER.get() else { return };
    let (done, flushed) = mpsc::channel();
    if teller.try_send(Message::Flush(done)).is_ok() {
        let _ = flushed.recv_timeout(within);
    }
}

/// `text` as an event carries it: on one line, and of no great length.
fn text(text: &str) -> String {
    let mut end = text.len().min(LONGEST_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].chars().filter(|c| !c.is_control()).collect()
}

/// The workspace `view` is, unless it's a profile's Host view.
fn workspace_of(view: &str) -> Option<String> {
    (!view.starts_with(browser::HOST_WORKSPACE)).then(|| view.to_string())
}

/// What a pane's events say of it besides its number and kind, kept on it
/// for when it closes, by when it's in no tab to ask.
#[derive(Default)]
struct About {
    /// `pane.opened` told of it.
    opened: bool,
    workspace: Option<String>,
    /// The terminal insulrd keeps that it shows, or showed last.
    terminal: Option<String>,
}

fn about(leaf: &gtk::Widget) -> Option<Rc<RefCell<About>>> {
    ABOUT.get(leaf)
}

/// Tells of an event of `kind` about the pane `leaf`, with `more` to say
/// of it.
fn tell_of_pane(kind: &str, leaf: &gtk::Widget, more: Value) {
    let (Some(about), Some(pane)) = (about(leaf), panes::id(leaf)) else { return };
    let about = about.borrow();
    let mut fields = json!({ "pane": pane });
    if let Some(kind) = panes::kind_of(leaf) {
        fields["pane_kind"] = kind.name().into();
    }
    if let (Value::Object(fields), Value::Object(more)) = (&mut fields, more) {
        fields.extend(more);
    }
    tell(kind, about.terminal.clone(), about.workspace.clone(), fields);
}

/// Has the new pane `leaf` tell that it opened, once it's in a tab, and
/// that it closed.
pub fn watch_pane(leaf: &gtk::Box) {
    ABOUT.set(leaf, Rc::default());
    // Once whoever made it has put it in its tab.
    let weak = leaf.downgrade();
    glib::idle_add_local_once(move || {
        if let Some(leaf) = weak.upgrade() {
            opened(leaf.upcast_ref());
        }
    });
    // One that took longer to get there. Told of once what put it there
    // has done, as for one shown as it's put in place, which what asked for
    // it has yet to say opened it (see `panes::mark_opened`).
    leaf.connect_map(|leaf| {
        let weak = leaf.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(leaf) = weak.upgrade() {
                opened(leaf.upcast_ref());
            }
        });
    });
    leaf.connect_destroy(|leaf| {
        let leaf = leaf.upcast_ref();
        if about(leaf).is_some_and(|about| about.borrow().opened) {
            tell_of_pane(PANE_CLOSED, leaf, opened_by(leaf));
        }
        if let Some(pane) = panes::id(leaf) {
            TOLD.with_borrow_mut(|told| told.retain(|(of, _), _| *of != pane));
        }
    });
}

/// Tells that the pane `leaf` opened, the first time it's asked once the
/// pane is in a tab.
fn opened(leaf: &gtk::Widget) {
    let Some(about) = about(leaf).filter(|about| !about.borrow().opened) else { return };
    let Some(view) = panes::view_of(leaf) else { return };
    {
        let mut about = about.borrow_mut();
        about.opened = true;
        about.workspace = workspace_of(&view);
    }
    tell_of_pane(PANE_OPENED, leaf, opened_by(leaf));
}

/// What a pane's `pane.opened` and `pane.closed` say of the terminal that
/// opened it, when one did (see `panes::opener`), and of its labels, when
/// it has some.
fn opened_by(leaf: &gtk::Widget) -> Value {
    let mut said = serde_json::Map::new();
    if let Some(by) = panes::opener(leaf) {
        said.insert("opened_by".into(), by.into());
    }
    let labels = panes::labels(leaf);
    if !labels.is_empty() {
        said.insert("labels".into(), json!(labels));
    }
    match said.is_empty() {
        true => Value::Null,
        false => Value::Object(said),
    }
}

/// The terminal insulrd keeps that the pane `leaf` shows, or showed last.
pub fn terminal_of(leaf: &gtk::Widget) -> Option<String> {
    about(leaf)?.borrow().terminal.clone()
}

/// The pane `leaf` shows terminal `id`, which insulrd keeps, from now on:
/// its events name it.
pub fn shows(leaf: &gtk::Widget, id: &str) {
    if let Some(about) = about(leaf) {
        about.borrow_mut().terminal = Some(id.to_string());
    }
    // What was said for it before it had one.
    if let Some(pane) = panes::id(leaf) {
        crate::history::shows(pane, id);
    }
    // What an agent there is doing, once the pane is in its tab.
    crate::window::mark_agent_soon(leaf);
}

/// When a pane first told of an event of a kind lately, and of how many
/// since.
type Lately = HashMap<(u64, &'static str), (Instant, u32)>;

thread_local! {
    static TOLD: RefCell<Lately> = RefCell::default();
}

/// Whether the pane `leaf` may tell of another event of `kind` this second.
fn allowed(leaf: &gtk::Widget, kind: &'static str) -> bool {
    let Some(pane) = panes::id(leaf) else { return false };
    TOLD.with_borrow_mut(|told| {
        let now = Instant::now();
        let (since, count) = told.entry((pane, kind)).or_insert((now, 0));
        if now.duration_since(*since) >= Duration::from_secs(1) {
            (*since, *count) = (now, 0);
        }
        *count += 1;
        *count <= A_SECOND
    })
}

/// A trigger with `pattern` matched a line the terminal in the pane `leaf`
/// showed, and does `action`. The line stays out of the event, as what
/// terminals show does.
pub fn trigger_matched(leaf: &gtk::Widget, pattern: &str, action: &str) {
    if allowed(leaf, TRIGGER_MATCHED) {
        tell_of_pane(TRIGGER_MATCHED, leaf, json!({ "pattern": text(pattern), "action": action }));
    }
}

/// The program in the application pane `leaf` asks for attention, which a
/// view is told of once a second at most.
pub fn attention(leaf: &gtk::Widget) {
    tell_of_pane(PANE_ATTENTION, leaf, Value::Null);
}

/// The connection of the pane `leaf` dropped, is back or isn't made again,
/// as `kind` has it, with what's `said` of that.
pub fn connection(kind: &'static str, leaf: &gtk::Widget, said: Value) {
    if allowed(leaf, kind) {
        tell_of_pane(kind, leaf, said);
    }
}

/// The pane `leaf` said `title` and `body` on the desktop.
pub fn notification_sent(leaf: &gtk::Widget, title: &str, body: &str) {
    if allowed(leaf, NOTIFICATION_SENT) {
        tell_of_pane(NOTIFICATION_SENT, leaf, json!({ "title": text(title), "body": text(body) }));
    }
}

/// The number tab events give the tab whose root is `root`.
pub fn tab_number(root: &gtk::Widget) -> Option<u64> {
    TAB.get(root)
}

/// Has the new tab whose root is `root`, in view `view`, tell that it
/// opened, and that it closed.
pub fn watch_tab(root: &gtk::Box, view: &str) {
    thread_local! {
        static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
    }
    let tab = NEXT.with(|next| next.replace(next.get() + 1));
    TAB.set(root, tab);
    let workspace = workspace_of(view);
    tell(TAB_OPENED, None, workspace.clone(), json!({ "tab": tab }));
    root.connect_destroy(move |_| tell(TAB_CLOSED, None, workspace.clone(), json!({ "tab": tab })));
}

/// What the windows show, as their events tell of it: each window's
/// profile and view, the pane in use, each tab's and pane's name and
/// color, and where its panes are. It's looked at again as it may have changed
/// (`look_soon`), and what differs from what was told is told of.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Shown {
    pub windows: BTreeMap<u64, ShownWindow>,
    /// The active pane of the window in use, while one is.
    pub focused: Option<u64>,
    /// By their numbers in tab events.
    pub tabs: BTreeMap<u64, ShownTab>,
    pub panes: BTreeMap<u64, ShownPane>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ShownWindow {
    pub profile: String,
    /// The workspace it shows, or its profile's Host view.
    pub view: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ShownTab {
    pub view: String,
    pub name: Option<String>,
    pub color: Option<String>,
    /// Its panes in reading order.
    pub panes: Vec<u64>,
    /// How they're split, stacked and maximized (see `panes::arrangement`).
    pub shape: String,
    /// Where its dividers and columns are, once they've been laid out.
    pub sizes: Option<Vec<u8>>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ShownPane {
    pub name: Option<String>,
    pub color: Option<String>,
    pub window: u64,
    pub tab: u64,
}

/// Something `Shown` says that changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    WindowOpened(u64),
    WindowChanged(u64),
    WindowClosed(u64),
    Focused(u64),
    PaneRenamed(u64),
    PaneColored(u64),
    TabRenamed(u64),
    TabColored(u64),
    TabArranged(u64),
}

/// What changed from `told` to `now`. Tabs and panes come and go with
/// events of their own, so only those in both count, and so does a pane
/// coming into use again only once another was.
fn changes(told: &Shown, now: &Shown) -> Vec<Change> {
    let mut changes = Vec::new();
    for (id, window) in &now.windows {
        match told.windows.get(id) {
            None => changes.push(Change::WindowOpened(*id)),
            Some(was) if was != window => changes.push(Change::WindowChanged(*id)),
            Some(_) => {}
        }
    }
    changes.extend(told.windows.keys().filter(|id| !now.windows.contains_key(id)).map(|id| Change::WindowClosed(*id)));
    for (id, tab) in &now.tabs {
        let Some(was) = told.tabs.get(id) else { continue };
        if was.name != tab.name {
            changes.push(Change::TabRenamed(*id));
        }
        if was.color != tab.color {
            changes.push(Change::TabColored(*id));
        }
        let resized = matches!((&was.sizes, &tab.sizes), (Some(was), Some(now)) if was != now);
        if was.shape != tab.shape || resized {
            changes.push(Change::TabArranged(*id));
        }
    }
    for (id, pane) in &now.panes {
        let Some(was) = told.panes.get(id) else { continue };
        if was.name != pane.name {
            changes.push(Change::PaneRenamed(*id));
        }
        if was.color != pane.color {
            changes.push(Change::PaneColored(*id));
        }
    }
    if let Some(focused) = now.focused.filter(|focused| Some(*focused) != told.focused) {
        changes.push(Change::Focused(focused));
    }
    changes
}

/// What's been told once `now` has: the pane last in use stays so while
/// none is, and a tab out of sight keeps the sizes it last had.
fn told_after(told: &Shown, mut now: Shown) -> Shown {
    now.focused = now.focused.or(told.focused);
    for (id, tab) in &mut now.tabs {
        if tab.sizes.is_none() {
            tab.sizes = told.tabs.get(id).and_then(|was| was.sizes.clone());
        }
    }
    now
}

#[derive(Default)]
struct Looking {
    told: Shown,
    /// What was seen last, while it differs from what was told, and since
    /// when it has.
    seen: Option<Shown>,
    since: Option<Instant>,
    due: bool,
}

thread_local! {
    static LOOKING: RefCell<Looking> = RefCell::default();
}

/// What the windows show may have changed: it's looked at in a moment,
/// and told of once it has stayed the same for that long.
pub fn look_soon() {
    // The storybook's panes are in no window insulrd hears of.
    if crate::window::storybook::running() {
        return;
    }
    if LOOKING.with_borrow_mut(|looking| std::mem::replace(&mut looking.due, true)) {
        return;
    }
    glib::timeout_add_local_once(SETTLES, || look(false));
}

/// Tells of what changed in what the windows show now: as a window
/// closes, which can be Insulr closing.
pub fn look_now() {
    look(true);
}

fn look(now_or_never: bool) {
    // insulrd has what changed for the other Insulrs attached to it.
    crate::window::changed();
    let (now, leaves) = crate::window::shown();
    let told = LOOKING.with_borrow_mut(|looking| {
        looking.due = false;
        let next = told_after(&looking.told, now.clone());
        if next == looking.told {
            looking.seen = None;
            looking.since = None;
            return Ok(None);
        }
        let since = *looking.since.get_or_insert_with(Instant::now);
        let settled = looking.seen.as_ref() == Some(&next) || since.elapsed() >= SETTLES_WITHIN;
        if !settled && !now_or_never {
            looking.seen = Some(next);
            return Err(());
        }
        looking.seen = None;
        looking.since = None;
        Ok(Some(std::mem::replace(&mut looking.told, next)))
    });
    match told {
        Ok(Some(told)) => {
            for change in changes(&told, &now) {
                tell_change(change, &told, &now, &leaves);
            }
        }
        Ok(None) => {}
        Err(()) => look_soon(),
    }
}

fn tell_change(change: Change, told: &Shown, now: &Shown, leaves: &HashMap<u64, gtk::Widget>) {
    let window = |kind: &str, id: u64, window: &ShownWindow| {
        let workspace = window.view.as_deref().and_then(workspace_of);
        tell(kind, None, workspace, json!({ "window": id, "profile": window.profile }));
    };
    let tab = |kind: &str, id: u64, more: Value| {
        let Some(tab) = now.tabs.get(&id) else { return };
        let mut fields = json!({ "tab": id });
        if let (Value::Object(fields), Value::Object(more)) = (&mut fields, more) {
            fields.extend(more);
        }
        tell(kind, None, workspace_of(&tab.view), fields);
    };
    let named = |name: &Option<String>| match name {
        Some(name) => json!({ "name": text(name) }),
        None => json!({}),
    };
    let colored = |color: &Option<String>| match color {
        Some(color) => json!({ "color": text(color) }),
        None => json!({}),
    };
    match change {
        Change::WindowOpened(id) => window(WINDOW_OPENED, id, &now.windows[&id]),
        Change::WindowChanged(id) => window(WINDOW_CHANGED, id, &now.windows[&id]),
        Change::WindowClosed(id) => window(WINDOW_CLOSED, id, &told.windows[&id]),
        Change::TabRenamed(id) => tab(TAB_RENAMED, id, named(&now.tabs[&id].name)),
        Change::TabColored(id) => tab(TAB_COLORED, id, colored(&now.tabs[&id].color)),
        Change::TabArranged(id) => tab(TAB_ARRANGED, id, json!({ "panes": now.tabs[&id].panes })),
        Change::PaneRenamed(id) => {
            if let Some(leaf) = leaves.get(&id) {
                tell_of_pane(PANE_RENAMED, leaf, named(&now.panes[&id].name));
            }
        }
        Change::PaneColored(id) => {
            if let Some(leaf) = leaves.get(&id) {
                tell_of_pane(PANE_COLORED, leaf, colored(&now.panes[&id].color));
            }
        }
        Change::Focused(id) => {
            if let (Some(leaf), Some(pane)) = (leaves.get(&id), now.panes.get(&id)) {
                tell_of_pane(PANE_FOCUSED, leaf, json!({ "window": pane.window, "tab": pane.tab }));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown() -> Shown {
        let mut shown = Shown::default();
        shown.windows.insert(1, ShownWindow { profile: "default".into(), view: Some("app1".into()) });
        let tab = ShownTab {
            view: "app1".into(),
            name: None,
            color: None,
            panes: vec![3, 4],
            shape: "h(3,4)".into(),
            sizes: Some(vec![50]),
        };
        shown.tabs.insert(2, tab);
        for pane in [3, 4] {
            shown.panes.insert(pane, ShownPane { name: None, color: None, window: 1, tab: 2 });
        }
        shown.focused = Some(3);
        shown
    }

    #[test]
    fn what_changed_is_told() {
        let was = shown();
        assert_eq!(changes(&was, &was), []);
        assert_eq!(changes(&Shown::default(), &was), [Change::WindowOpened(1), Change::Focused(3)]);
        let mut now = was.clone();
        now.windows.get_mut(&1).unwrap().view = Some("@host:default".into());
        now.windows.insert(5, ShownWindow { profile: "work".into(), view: None });
        now.focused = Some(4);
        now.panes.get_mut(&4).unwrap().name = Some("server".into());
        now.tabs.get_mut(&2).unwrap().name = Some("build".into());
        assert_eq!(
            changes(&was, &now),
            [
                Change::WindowChanged(1),
                Change::WindowOpened(5),
                Change::TabRenamed(2),
                Change::PaneRenamed(4),
                Change::Focused(4)
            ]
        );
        assert_eq!(
            changes(&now, &was),
            [
                Change::WindowChanged(1),
                Change::WindowClosed(5),
                Change::TabRenamed(2),
                Change::PaneRenamed(4),
                Change::Focused(3)
            ]
        );
    }

    #[test]
    fn colors_are_told_as_they_change() {
        let was = shown();
        let mut now = was.clone();
        now.tabs.get_mut(&2).unwrap().color = Some("teal".into());
        now.panes.get_mut(&3).unwrap().color = Some("#ff8800".into());
        assert_eq!(changes(&was, &now), [Change::TabColored(2), Change::PaneColored(3)]);
        // and as they go
        assert_eq!(changes(&now, &was), [Change::TabColored(2), Change::PaneColored(3)]);
        // a new pane's color comes with it, not in an event of its own
        now.panes.insert(8, ShownPane { color: Some("red".into()), ..ShownPane::default() });
        assert_eq!(changes(&was, &now), [Change::TabColored(2), Change::PaneColored(3)]);
    }

    #[test]
    fn arrangements_count_once_laid_out() {
        let was = shown();
        let mut now = was.clone();
        now.tabs.get_mut(&2).unwrap().sizes = Some(vec![70]);
        assert_eq!(changes(&was, &now), [Change::TabArranged(2)]);
        // out of sight, its sizes aren't known, and what they were stays
        now.tabs.get_mut(&2).unwrap().sizes = None;
        assert_eq!(changes(&was, &now), []);
        assert_eq!(told_after(&was, now.clone()).tabs[&2].sizes, Some(vec![50]));
        now.tabs.get_mut(&2).unwrap().shape = "v(3,4)".into();
        assert_eq!(changes(&was, &now), [Change::TabArranged(2)]);
        // a tab that's new, or a pane, has its own events
        now.tabs.insert(9, ShownTab::default());
        now.panes.insert(8, ShownPane::default());
        assert_eq!(changes(&was, &now), [Change::TabArranged(2)]);
    }

    #[test]
    fn the_pane_in_use_is_told_once() {
        let was = shown();
        let mut away = was.clone();
        away.focused = None;
        assert_eq!(changes(&was, &away), []);
        let told = told_after(&was, away);
        assert_eq!(told.focused, Some(3));
        assert_eq!(changes(&told, &was), []);
    }

    #[test]
    fn host_views_are_no_workspace() {
        assert_eq!(workspace_of("app1").as_deref(), Some("app1"));
        assert_eq!(workspace_of("work/app1").as_deref(), Some("work/app1"));
        assert_eq!(workspace_of("@host:default"), None);
    }

    #[test]
    fn text_is_a_line_of_no_great_length() {
        assert_eq!(text("make\x1b[1m\n all"), "make[1m all");
        let cut = text(&"é".repeat(LONGEST_TEXT));
        assert_eq!(cut.len(), LONGEST_TEXT);
    }
}
