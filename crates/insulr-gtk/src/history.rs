//! The record of what Insulr said: each notification for a pane, on the
//! desktop or as a toast in its window (`notify`), what programs in
//! terminals asked to have said, a program that failed and kept its pane
//! open, and what happened while Insulr was closed, which insulrd tells
//! of. A notification is said once, and the pane's next one takes its
//! place; the record keeps them all, newest first, for as many days as a
//! profile's preferences say, a week by default, and up to 200 a profile.
//! The windows list it beside the queue (`window::history`).
//!
//! It's written to `notifications.jsonl` in this machine's part of the
//! state directory (see `paths::machine_state_file`), which
//! only you can read, so it's there after Insulr restarts, except the
//! entries of a profile whose preferences keep them in memory only. Beside
//! it is how far through insulrd's events Insulr had got, and when, so
//! that the next Insulr can tell what happened while it was closed.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use gtk::glib;
use insulr_core::api::{Client, Next};
use insulr_core::events::{self, Cursor, Event, Follow};
use insulr_core::{paths, terminals, whole};
use serde::{Deserialize, Serialize};

use crate::i18n::gettext;

/// The most entries a profile keeps.
pub const KEPT: usize = 200;
/// How long a profile keeps them, in seconds, unless its preferences say.
pub const KEPT_FOR: u64 = 7 * 86_400;
/// The longest a title or body is, in bytes.
const LONGEST: usize = 1024;
/// How long after a change the record is written.
const SAVED_WITHIN: Duration = Duration::from_millis(500);

/// What an entry is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A command finished at a shell's prompt.
    Finished,
    /// One failed.
    Failed,
    Bell,
    /// A terminal showed nothing new for a while (Notify When Quiet).
    Quiet,
    /// A trigger's Notify.
    Trigger,
    /// An agent waits for you.
    Blocked,
    /// An agent finished a turn.
    Done,
    /// An agent stopped with an error.
    AgentFailed,
    /// What a program asked to have said, with OSC 9, 99 or 777.
    Program,
    /// A program failed and its pane stayed open, or it failed while
    /// Insulr was closed and insulrd kept what it printed.
    Ended,
    /// insulr-app, insulrd or insulr panicked (see `insulr_core::crash`).
    Crashed,
}

impl Kind {
    /// What it is, as a list says it.
    pub fn words(self) -> String {
        match self {
            Kind::Finished => gettext("A command finished"),
            Kind::Failed => gettext("A command failed"),
            Kind::Bell => gettext("A bell or a call for attention"),
            Kind::Quiet => gettext("A terminal went quiet"),
            Kind::Trigger => gettext("A trigger matched"),
            Kind::Blocked => gettext("An agent needs you"),
            Kind::Done => gettext("An agent is done"),
            Kind::AgentFailed => gettext("An agent failed"),
            Kind::Program => gettext("A program's notification"),
            Kind::Ended => gettext("A program failed"),
            Kind::Crashed => gettext("An error in Insulr"),
        }
    }
}

/// Something Insulr said, as the record keeps it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Which it is in the record.
    #[serde(default)]
    pub id: u64,
    /// When, in seconds since 1970.
    pub time: u64,
    pub kind: Kind,
    pub profile: String,
    /// The view its pane was in: a workspace's key, or a profile's Host
    /// view.
    #[serde(default)]
    pub view: String,
    /// What its pane's tab and the pane were called.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tab: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pane_title: String,
    /// The terminal its pane showed, as insulrd names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(default)]
    pub read: bool,
    /// It happened while Insulr was closed, and insulrd told the next one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub while_closed: bool,
    /// The report of the panic it's about, for `Kind::Crashed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<PathBuf>,
    /// Its pane's number, which belongs to this run of Insulr alone.
    #[serde(skip)]
    pub pane: Option<u64>,
}

impl Entry {
    /// Whether it's about the pane numbered `pane`, or one showing
    /// `terminal`.
    pub fn is_of(&self, pane: Option<u64>, terminal: Option<&str>) -> bool {
        (pane.is_some() && self.pane == pane) || (terminal.is_some() && self.terminal.as_deref() == terminal)
    }
}

/// The entries, newest first.
#[derive(Debug, Default)]
pub struct Record {
    entries: Vec<Entry>,
    last_id: u64,
}

impl Record {
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Puts `entry` in its place by time, and forgets what that makes too
    /// many or what's older as of `now` than its profile keeps, as
    /// `kept_for` says in seconds. Gives its id.
    pub fn add(&mut self, mut entry: Entry, now: u64, kept_for: impl Fn(&str) -> u64) -> u64 {
        self.last_id += 1;
        entry.id = self.last_id;
        entry.title = text(&entry.title);
        entry.body = text(&entry.body);
        let at = self.entries.iter().position(|e| e.time <= entry.time).unwrap_or(self.entries.len());
        self.entries.insert(at, entry);
        self.prune(now, kept_for);
        self.last_id
    }

    /// Forgets what's older as of `now` than its profile keeps, as
    /// `kept_for` says in seconds, and each profile's entries past the
    /// newest 200.
    pub fn prune(&mut self, now: u64, kept_for: impl Fn(&str) -> u64) {
        let mut kept: HashMap<String, (usize, u64)> = HashMap::new();
        self.entries.retain(|entry| {
            let (count, kept_for) = kept.entry(entry.profile.clone()).or_insert_with(|| (0, kept_for(&entry.profile)));
            *count += 1;
            *count <= KEPT && now.saturating_sub(entry.time) < *kept_for
        });
    }

    /// Marks those `which` picks read. Says whether any wasn't.
    pub fn mark_read(&mut self, which: impl Fn(&Entry) -> bool) -> bool {
        let mut changed = false;
        for entry in self.entries.iter_mut().filter(|entry| !entry.read && which(entry)) {
            entry.read = true;
            changed = true;
        }
        changed
    }

    /// Changes those `which` picks with `change`. Says whether there were
    /// any.
    pub fn update(&mut self, which: impl Fn(&Entry) -> bool, change: impl Fn(&mut Entry)) -> bool {
        let mut changed = false;
        for entry in self.entries.iter_mut().filter(|entry| which(entry)) {
            change(entry);
            changed = true;
        }
        changed
    }

    /// Forgets those `which` picks. Says whether there were any.
    pub fn remove(&mut self, which: impl Fn(&Entry) -> bool) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| !which(entry));
        self.entries.len() != before
    }

    /// Has the entries about the pane numbered `pane` say it's the one
    /// showing `terminal` now, as when insulrd started keeping it.
    pub fn shows(&mut self, pane: u64, terminal: &str) {
        for entry in self.entries.iter_mut().filter(|entry| entry.pane == Some(pane)) {
            entry.terminal = Some(terminal.to_string());
        }
    }

    /// The entries of the profiles `kept` picks, a line of JSON each.
    pub fn lines(&self, kept: impl Fn(&str) -> bool) -> String {
        let mut lines = String::new();
        for entry in self.entries.iter().filter(|entry| kept(&entry.profile)) {
            if let Ok(line) = serde_json::to_string(entry) {
                lines.push_str(&line);
                lines.push('\n');
            }
        }
        lines
    }

    /// The record `text` has, as `lines` wrote it. A line it can't read is
    /// left out.
    pub fn from_lines(text: &str) -> Record {
        let mut entries: Vec<Entry> = text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
        // Stable, so those of a time keep their order.
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.time));
        let mut last_id = entries.iter().map(|entry| entry.id).max().unwrap_or(0);
        let mut ids = HashSet::new();
        for entry in &mut entries {
            if entry.id == 0 || !ids.insert(entry.id) {
                last_id += 1;
                entry.id = last_id;
            }
        }
        Record { entries, last_id }
    }
}

/// `text` as an entry keeps it: without control characters other than
/// line breaks, and of no great length.
fn text(text: &str) -> String {
    let mut end = text.len().min(LONGEST);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].chars().filter(|c| *c == '\n' || !c.is_control()).collect::<String>().trim().to_string()
}

/// The last `n` lines of `text` that have something on them, as an
/// entry's body keeps what a program printed before it failed.
pub fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).filter(|line| !line.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// What a profile's preferences say the record keeps of its entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keeping {
    /// They're written down, rather than kept in memory only.
    pub written: bool,
    /// For how long, in seconds.
    pub for_secs: u64,
}

impl Default for Keeping {
    fn default() -> Self {
        Keeping { written: true, for_secs: KEPT_FOR }
    }
}

/// How far through insulrd's events Insulr had got, as it's written down.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Place {
    /// The last event it had.
    #[serde(default)]
    after: Option<Cursor>,
    /// When it wrote this down, in seconds since 1970: as it closed, or
    /// shortly before.
    #[serde(default)]
    saved: u64,
}

thread_local! {
    static RECORD: RefCell<Option<Record>> = const { RefCell::new(None) };
    /// Where the last Insulr had got to, as this one started.
    static BEFORE: RefCell<Option<Place>> = const { RefCell::new(None) };
    static CURSOR: RefCell<Option<Cursor>> = const { RefCell::new(None) };
    static STARTED: Cell<u64> = const { Cell::new(0) };
    /// The entries this Insulr was told of as it started, of what happened
    /// while it was closed.
    static ARRIVED: RefCell<HashSet<u64>> = RefCell::default();
    /// What each profile's preferences say the record keeps of its
    /// entries.
    static KEEPS: RefCell<Option<Keeps>> = RefCell::default();
    static ON_CHANGE: RefCell<Option<Box<dyn Fn()>>> = RefCell::default();
    static DUE: Cell<bool> = const { Cell::new(false) };
    static SAVE_DUE: Cell<bool> = const { Cell::new(false) };
    /// What's to be written down: the entries, and where the events had
    /// got to.
    static UNSAVED: Cell<bool> = const { Cell::new(false) };
    static CURSOR_UNSAVED: Cell<bool> = const { Cell::new(false) };
}

/// Says what the record keeps of a profile's entries.
type Keeps = Box<dyn Fn(&str) -> Keeping>;

fn now() -> u64 {
    crate::queue::now()
}

fn path() -> PathBuf {
    // A debug build's panes aren't the installed app's.
    paths::machine_state_file(if cfg!(debug_assertions) { "notifications.devel.jsonl" } else { "notifications.jsonl" })
}

fn place_path() -> PathBuf {
    paths::machine_state_file(if cfg!(debug_assertions) {
        "notifications-cursor.devel.json"
    } else {
        "notifications-cursor.json"
    })
}

/// Does `f` with the record, read from its file the first time.
fn with<T>(f: impl FnOnce(&mut Record) -> T) -> T {
    if RECORD.with_borrow(Option::is_none) {
        let text = if cfg!(test) { String::new() } else { std::fs::read_to_string(path()).unwrap_or_default() };
        let mut record = Record::from_lines(&text);
        // Before what each profile keeps is known, it keeps them all.
        if KEEPS.with_borrow(Option::is_some) {
            record.prune(now(), kept_for);
        }
        RECORD.with_borrow_mut(|loaded| *loaded = Some(record));
    }
    RECORD.with_borrow_mut(|record| f(record.get_or_insert_with(Record::default)))
}

/// What the record keeps of profile `profile`'s entries. What says so
/// doesn't read the record, so it can be asked while the record's in use.
fn keeping(profile: &str) -> Keeping {
    KEEPS.with_borrow(|keeps| keeps.as_ref().map(|keeps| keeps(profile)).unwrap_or_default())
}

/// How long the record keeps profile `profile`'s entries, in seconds.
fn kept_for(profile: &str) -> u64 {
    keeping(profile).for_secs
}

/// Where the last Insulr had got to through insulrd's events, and when it
/// wrote that down.
fn before() -> Place {
    BEFORE.with_borrow_mut(|before| {
        before
            .get_or_insert_with(|| {
                let text =
                    if cfg!(test) { String::new() } else { std::fs::read_to_string(place_path()).unwrap_or_default() };
                serde_json::from_str(&text).unwrap_or_default()
            })
            .clone()
    })
}

/// About when the last Insulr closed, if one wrote that down.
pub fn closed_at() -> Option<u64> {
    Some(before().saved).filter(|saved| *saved > 0)
}

/// When this Insulr started taking in what insulrd tells of, in seconds
/// since 1970.
pub fn started() -> u64 {
    if STARTED.get() == 0 {
        STARTED.set(now());
    }
    STARTED.get()
}

/// Puts `entry` in the record. Gives its id.
pub fn add(entry: Entry) -> u64 {
    let arrived = entry.while_closed;
    let id = with(|record| record.add(entry, now(), kept_for));
    if arrived {
        ARRIVED.with_borrow_mut(|ids| ids.insert(id));
    }
    changed();
    id
}

/// Whether the entry `id` came as this Insulr started, of what happened
/// while it was closed.
pub fn arrived_at_start(id: u64) -> bool {
    ARRIVED.with_borrow(|ids| ids.contains(&id))
}

/// Every entry, newest first.
pub fn entries() -> Vec<Entry> {
    with(|record| record.entries().to_vec())
}

/// Whether any entry is what `which` picks.
pub fn any(which: impl Fn(&Entry) -> bool) -> bool {
    with(|record| record.entries().iter().any(which))
}

/// The newest entry not read yet that `which` picks.
pub fn latest_unread(which: impl Fn(&Entry) -> bool) -> Option<Entry> {
    with(|record| record.entries().iter().find(|entry| !entry.read && which(entry)).cloned())
}

/// Marks those `which` picks read.
pub fn mark_read(which: impl Fn(&Entry) -> bool) {
    if with(|record| record.mark_read(which)) {
        changed();
    }
}

/// Marks what was said for the pane numbered `pane`, which shows
/// `terminal`, read: it has been gone to.
pub fn read_pane(pane: Option<u64>, terminal: Option<&str>) {
    mark_read(|entry| entry.is_of(pane, terminal));
}

/// Changes those `which` picks with `change`.
pub fn update(which: impl Fn(&Entry) -> bool, change: impl Fn(&mut Entry)) {
    if with(|record| record.update(which, change)) {
        changed();
    }
}

/// Forgets those `which` picks.
pub fn remove(which: impl Fn(&Entry) -> bool) {
    if with(|record| record.remove(which)) {
        changed();
    }
}

/// The pane numbered `pane` shows terminal `terminal`, which insulrd
/// keeps, from now on.
pub fn shows(pane: u64, terminal: &str) {
    if RECORD.with_borrow(Option::is_some) {
        with(|record| record.shows(pane, terminal));
    }
}

/// Has `kept` say what the record keeps of each profile's entries.
pub fn keep_profiles(kept: impl Fn(&str) -> Keeping + 'static) {
    KEEPS.with_borrow_mut(|keeps| *keeps = Some(Box::new(kept)));
}

/// What a profile's preferences say the record keeps changed: it forgets
/// what that profile no longer keeps, and is written down again.
pub fn keeping_changed() {
    if RECORD.with_borrow(Option::is_some) {
        with(|record| record.prune(now(), kept_for));
    }
    changed();
}

/// Has `f` run once the record may have changed, as `changed` says.
pub fn on_change(f: impl Fn() + 'static) {
    ON_CHANGE.with_borrow_mut(|on| *on = Some(Box::new(f)));
}

/// Says the record changed, or what decides which of it is written down:
/// what `on_change` gave runs once, when the main loop is next idle, and
/// it's written down shortly after.
pub fn changed() {
    UNSAVED.set(true);
    save_soon();
    if ON_CHANGE.with_borrow(Option::is_none) || DUE.replace(true) {
        return;
    }
    glib::idle_add_local_once(|| {
        DUE.set(false);
        ON_CHANGE.with_borrow(|on| {
            if let Some(on) = on {
                on();
            }
        });
    });
}

/// insulrd's events have got to `cursor`.
pub fn set_cursor(cursor: Cursor) {
    let new = CURSOR.with_borrow_mut(|at| at.replace(cursor.clone()) != Some(cursor));
    if new {
        CURSOR_UNSAVED.set(true);
        save_soon();
    }
}

/// Writes down what's changed, shortly.
fn save_soon() {
    if cfg!(test) || SAVE_DUE.replace(true) {
        return;
    }
    glib::timeout_add_local_once(SAVED_WITHIN, || {
        SAVE_DUE.set(false);
        save_now();
    });
}

/// Writes down what's changed now: as Insulr closes, the record and where
/// its events had got to, with when.
pub fn save_now() {
    if cfg!(test) {
        return;
    }
    if UNSAVED.replace(false) {
        let profiles: HashSet<String> = with(|record| record.entries().iter().map(|e| e.profile.clone()).collect());
        let kept: HashSet<String> = profiles.into_iter().filter(|profile| keeping(profile).written).collect();
        let lines = with(|record| record.lines(|profile| kept.contains(profile)));
        if let Err(e) = whole::write_private(&path(), lines.as_bytes()) {
            eprintln!("insulr: couldn't write the notification history: {e}");
        }
    }
    let cursor = CURSOR.with_borrow(Clone::clone);
    if CURSOR_UNSAVED.replace(false) || cursor.is_some() {
        let place = Place { after: cursor, saved: now() };
        let text = serde_json::to_string(&place).unwrap_or_default();
        if let Err(e) = whole::write_private(&place_path(), text.as_bytes()) {
            eprintln!("insulr: couldn't write where the notification history got to: {e}");
        }
    }
}

/// What insulrd tells the record of.
pub enum Heard {
    /// As following starts: the terminals there are, and the events it
    /// kept from after the last one the last Insulr had, or that it
    /// doesn't keep those (`events::MISSED`).
    Since { terminals: Vec<terminals::Info>, events: Vec<Event> },
    /// One as it happens: what a program asked to have said, that a
    /// command finished, or how far the events have got.
    Event(Event),
}

/// What's asked for of what happened while Insulr was closed, and then of
/// what happens.
const SINCE: [&str; 5] = [
    events::TERMINAL_NOTIFICATION,
    events::TERMINAL_STATE,
    events::TERMINAL_EXITED,
    events::TERMINAL_TITLE,
    events::WORKSPACE_CHANGED,
];
const AS_IT_HAPPENS: [&str; 3] = [events::TERMINAL_NOTIFICATION, events::WORKSPACE_CHANGED, events::COMMAND_FINISHED];

/// Follows insulrd's events for the record on a thread of its own: first
/// what it kept from after the last Insulr's last one, then each
/// notification a program asks for as it comes.
pub fn follow() -> async_channel::Receiver<Heard> {
    started();
    let after = before().after;
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        let mut after = after;
        let mut since_told = false;
        loop {
            if follow_once(&tx, &mut after, &mut since_told).is_err() && tx.is_closed() {
                return;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
    rx
}

fn follow_once(
    tx: &async_channel::Sender<Heard>,
    after: &mut Option<Cursor>,
    since_told: &mut bool,
) -> anyhow::Result<()> {
    if !*since_told {
        let terminals = Client::connect()?.terminals()?;
        let events = match after.clone() {
            Some(cursor) => kept_since(cursor)?,
            None => Vec::new(),
        };
        if let Some(last) = events.last() {
            *after = Some(last.cursor());
        }
        tx.send_blocking(Heard::Since { terminals, events })?;
        *since_told = true;
    }
    let asked = Follow {
        kinds: AS_IT_HAPPENS.map(String::from).to_vec(),
        after: after.clone(),
        follow: true,
        ..Follow::default()
    };
    let mut stream = Client::connect()?.events(asked)?;
    loop {
        let event = match stream.wait()? {
            Next::Event(event) => *event,
            Next::TimedOut => continue,
            Next::Closed => anyhow::bail!("insulrd went away"),
        };
        *after = Some(event.cursor());
        tx.send_blocking(Heard::Event(event))?;
    }
}

/// The events insulrd keeps of those the record takes in from after
/// `cursor`, or that it doesn't keep those.
fn kept_since(cursor: Cursor) -> anyhow::Result<Vec<Event>> {
    let asked = Follow { kinds: SINCE.map(String::from).to_vec(), after: Some(cursor), ..Follow::default() };
    let mut stream = Client::connect()?.events(asked)?;
    let mut kept = Vec::new();
    loop {
        match stream.wait()? {
            Next::Event(event) => kept.push(*event),
            Next::TimedOut => continue,
            Next::Closed => return Ok(kept),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(profile: &str, time: u64, title: &str) -> Entry {
        Entry {
            id: 0,
            time,
            kind: Kind::Bell,
            profile: profile.into(),
            view: "app1".into(),
            tab: String::new(),
            pane_title: String::new(),
            terminal: None,
            title: title.into(),
            body: String::new(),
            read: false,
            while_closed: false,
            report: None,
            pane: None,
        }
    }

    /// A week, as for a profile whose preferences say nothing else.
    fn week(_: &str) -> u64 {
        KEPT_FOR
    }

    fn titles(record: &Record) -> Vec<&str> {
        record.entries().iter().map(|e| e.title.as_str()).collect()
    }

    #[test]
    fn newest_first_whenever_told() {
        let mut record = Record::default();
        let now = 1_000_000;
        record.add(entry("default", now - 10, "b"), now, week);
        record.add(entry("default", now, "c"), now, week);
        // told late, of what happened while Insulr was closed
        record.add(entry("default", now - 500, "a"), now, week);
        record.add(entry("default", now, "d"), now, week);
        assert_eq!(titles(&record), ["d", "c", "b", "a"]);
        let ids: HashSet<u64> = record.entries().iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn as_long_as_each_profile_keeps_them_and_200() {
        let mut record = Record::default();
        let now = 10_000_000;
        record.add(entry("default", now - KEPT_FOR - 1, "too old"), now, week);
        assert!(record.entries().is_empty());
        for i in 0..KEPT as u64 + 5 {
            record.add(entry("default", now - 1000 + i, &i.to_string()), now, week);
        }
        record.add(entry("work", now - 2000, "another profile's"), now, week);
        assert_eq!(record.entries().iter().filter(|e| e.profile == "default").count(), KEPT);
        assert_eq!(record.entries().first().unwrap().title, (KEPT + 4).to_string());
        assert!(!titles(&record).contains(&"4") && titles(&record).contains(&"5"));
        assert_eq!(record.entries().last().unwrap().title, "another profile's");
        // a week on
        record.prune(now + KEPT_FOR, week);
        assert!(record.entries().is_empty());
        // a profile that keeps them a month
        let month = |profile: &str| if profile == "work" { 30 * 86_400 } else { KEPT_FOR };
        let mut record = Record::default();
        record.add(entry("work", now - 20 * 86_400, "kept"), now, month);
        record.add(entry("default", now - 20 * 86_400, "gone"), now, month);
        assert_eq!(titles(&record), ["kept"]);
        record.prune(now, |_| 86_400);
        assert!(record.entries().is_empty());
    }

    #[test]
    fn read_and_forgotten_by_pane() {
        let mut record = Record::default();
        let now = 5_000;
        let mut first = entry("default", now, "first");
        first.pane = Some(3);
        let mut second = entry("default", now, "second");
        second.terminal = Some("t1".into());
        record.add(first, now, week);
        record.add(second, now, week);
        assert!(!record.mark_read(|e| e.is_of(Some(7), None)));
        assert!(record.mark_read(|e| e.is_of(Some(3), None)));
        assert!(!record.mark_read(|e| e.is_of(Some(3), None)));
        assert_eq!(record.entries().iter().filter(|e| e.read).count(), 1);
        // a pane whose terminal insulrd keeps now
        record.shows(3, "t1");
        assert!(record.mark_read(|e| e.is_of(None, Some("t1"))));
        assert!(record.update(|e| e.title == "second", |e| e.body = "more".into()));
        assert!(!record.update(|e| e.title == "third", |e| e.body = "more".into()));
        assert_eq!(record.entries().iter().filter(|e| e.body == "more").count(), 1);
        assert!(record.remove(|e| e.title == "first"));
        assert_eq!(titles(&record), ["second"]);
    }

    #[test]
    fn written_a_line_each_without_memory_only_profiles() {
        let mut record = Record::default();
        let now = 9_000;
        let mut kept = entry("default", now - 5, "cargo test failed (exit status 101)");
        kept.body = "In 2: zsh, after 3m 12s\n\x1b[31merror\x07".into();
        kept.pane = Some(2);
        kept.terminal = Some("9a3f".into());
        record.add(kept, now, week);
        record.add(entry("private", now, "not written"), now, week);
        let lines = record.lines(|profile| profile != "private");
        assert_eq!(lines.lines().count(), 1);
        let read = Record::from_lines(&format!("{lines}not json\n"));
        let entry = &read.entries()[0];
        assert_eq!(entry.title, "cargo test failed (exit status 101)");
        // control characters go, line breaks stay
        assert_eq!(entry.body, "In 2: zsh, after 3m 12s\n[31merror");
        // pane numbers belong to the run that wrote them
        assert_eq!((entry.pane, entry.terminal.as_deref()), (None, Some("9a3f")));
        assert!(!lines.contains("while_closed") && !lines.contains("\"pane\""));
        // a new entry after those read back has an id of its own
        let (again, mut read) = (entry.clone(), read);
        let id = read.add(again, now, week);
        assert_ne!(id, read.entries()[1].id);
    }

    #[test]
    fn ids_read_back_are_unique() {
        let line = serde_json::to_string(&Entry { id: 4, ..entry("default", 1, "a") }).unwrap();
        let record = Record::from_lines(&format!("{line}\n{line}\n"));
        let ids: Vec<u64> = record.entries().iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
    }

    #[test]
    fn last_lines_with_something_on_them() {
        let printed = "$ cargo build\n   Compiling app\nerror[E0425]: cannot find value `x`\n\n   \nerror: could not compile `app`   \n\n";
        assert_eq!(last_lines(printed, 2), "error[E0425]: cannot find value `x`\nerror: could not compile `app`");
        assert_eq!(last_lines("one", 2), "one");
        assert_eq!(last_lines("\n \n", 2), "");
    }

    #[test]
    fn long_text_is_cut() {
        let long = "é".repeat(LONGEST);
        let cut = text(&long);
        assert!(cut.len() <= LONGEST && long.starts_with(&cut));
        assert_eq!(text("  done \n"), "done");
    }
}
